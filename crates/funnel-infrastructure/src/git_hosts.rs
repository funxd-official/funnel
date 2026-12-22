//! GitHub, GitLab and Bitbucket web APIs: who a token belongs to, which
//! repositories it can reach, and the OAuth device flow.

use crate::oauth_apps;
use async_trait::async_trait;
use funnel_application::ports::{DeviceCode, DevicePoll, GitHostApi, HostError, HostRepo, HostUser};
use funnel_domain::accounts::{host_of, Provider};
use reqwest::{Client, RequestBuilder, StatusCode};
use serde_json::Value;
use std::time::Duration;

/// How many repositories get the "has Funnel files" check.
const CHECKED: usize = 15;

/// Pages of 100 repositories read at most.
const PAGES: usize = 10;

pub struct HttpGitHosts {
    client: Client,
}

impl Default for HttpGitHosts {
    fn default() -> Self {
        Self {
            // Company servers often use the company's own certificate authority.
            client: crate::tls::http_client(|| {
                Client::builder()
                    .timeout(Duration::from_secs(15))
                    .user_agent(concat!("Funnel/", env!("CARGO_PKG_VERSION")))
            }),
        }
    }
}

fn api_base(provider: Provider, server: &str) -> String {
    let server = server.trim_end_matches('/');
    match provider {
        Provider::GitHub if host_of(server) == "github.com" => "https://api.github.com".into(),
        Provider::GitHub => format!("{server}/api/v3"),
        Provider::GitLab => format!("{server}/api/v4"),
        Provider::Bitbucket if host_of(server) == "bitbucket.org" => "https://api.bitbucket.org/2.0".into(),
        // Bitbucket Server / Data Center.
        Provider::Bitbucket => format!("{server}/rest/api/1.0"),
    }
}

/// Bitbucket anywhere but bitbucket.org is Server / Data Center.
fn data_center(provider: Provider, server: &str) -> bool {
    provider == Provider::Bitbucket && host_of(server) != "bitbucket.org"
}

/// Bitbucket API tokens go with the account's email (`email:token`);
/// everything else is a bearer token.
fn auth(req: RequestBuilder, provider: Provider, token: &str) -> RequestBuilder {
    match token.split_once(':') {
        Some((user, secret)) if provider == Provider::Bitbucket => req.basic_auth(user, Some(secret)),
        _ => req.bearer_auth(token),
    }
}

fn unreachable(server: &str, e: &reqwest::Error) -> HostError {
    if e.is_timeout() || e.is_connect() || e.is_request() {
        HostError::Unreachable(host_of(server))
    } else {
        HostError::Other(e.to_string())
    }
}

impl HttpGitHosts {
    /// Bitbucket Data Center: who the token belongs to. Any authenticated
    /// call answers with `X-AUSERNAME`; the user's page has the display name.
    async fn dc_user(&self, server: &str, token: &str) -> Result<HostUser, HostError> {
        let base = api_base(Provider::Bitbucket, server);
        let resp = self
            .client
            .get(format!("{base}/application-properties"))
            .bearer_auth(token)
            .send()
            .await
            .map_err(|e| unreachable(server, &e))?;
        if matches!(resp.status(), StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN) {
            return Err(HostError::Unauthorized);
        }
        let mut login = resp
            .headers()
            .get("X-AUSERNAME")
            .and_then(|v| v.to_str().ok())
            .unwrap_or("")
            .to_string();
        if login.is_empty() {
            let who = self
                .client
                .get(format!(
                    "{}/plugins/servlet/applinks/whoami",
                    server.trim_end_matches('/')
                ))
                .bearer_auth(token)
                .send()
                .await
                .map_err(|e| unreachable(server, &e))?;
            if who.status().is_success() {
                login = who.text().await.unwrap_or_default().trim().to_string();
            }
            // A sign-in page (a proxy, a session that ended) answers 200 too.
            if !is_user_name(&login) {
                return Err(HostError::Other(format!(
                    "{} sent an answer Funnel can't read.",
                    host_of(server)
                )));
            }
        }
        if login.is_empty() {
            return Err(HostError::Unauthorized);
        }
        let name = self
            .get_json(Provider::Bitbucket, server, &format!("{base}/users/{login}"), token)
            .await
            .map(|v| s(&v, "displayName"))
            .unwrap_or_default();
        Ok(HostUser { login, name })
    }

    /// Bitbucket Data Center: repositories the token can read.
    async fn dc_repos(&self, server: &str, token: &str) -> Result<Vec<HostRepo>, HostError> {
        let base = api_base(Provider::Bitbucket, server);
        let items = self
            .pages(Provider::Bitbucket, server, &format!("{base}/repos?limit=100"), token)
            .await?;
        let mut repos: Vec<HostRepo> = items
            .iter()
            .map(|r| {
                let project = r.pointer("/project/key").and_then(Value::as_str).unwrap_or("");
                HostRepo {
                    path: format!("{project}/{}", s(r, "slug")),
                    clone_url: r
                        .pointer("/links/clone")
                        .and_then(Value::as_array)
                        .and_then(|l| l.iter().find(|c| s(c, "name") == "http"))
                        .map(|c| s(c, "href"))
                        .unwrap_or_default(),
                    default_branch: String::new(),
                    updated: None,
                    funnel: None,
                }
            })
            .collect();
        let checks = repos.iter().take(CHECKED).map(|r| {
            let (project, slug) = r.path.split_once('/').unwrap_or_default();
            let url = format!("{base}/projects/{project}/repos/{slug}/browse/environments.yaml");
            async move { self.exists(Provider::Bitbucket, &url, token).await }
        });
        let found = futures_util::future::join_all(checks).await;
        for (repo, funnel) in repos.iter_mut().zip(found) {
            repo.funnel = Some(funnel);
        }
        Ok(repos)
    }

    async fn get_json(&self, provider: Provider, server: &str, url: &str, token: &str) -> Result<Value, HostError> {
        let req = auth(self.client.get(url), provider, token).header("Accept", "application/json");
        let resp = req.send().await.map_err(|e| unreachable(server, &e))?;
        match resp.status() {
            StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => Err(HostError::Unauthorized),
            s if s.is_success() => read_json(resp)
                .await
                .map_err(|_| HostError::Other(format!("{} sent an answer Funnel can't read.", host_of(server)))),
            s => Err(HostError::Other(format!(
                "{} answered {} {}.",
                host_of(server),
                s.as_u16(),
                s.canonical_reason().unwrap_or("")
            ))),
        }
    }

    /// Every item of a list that comes in pages of 100.
    async fn pages(&self, provider: Provider, server: &str, url: &str, token: &str) -> Result<Vec<Value>, HostError> {
        let mut items = Vec::new();
        let mut at = String::new();
        for page in 2..=PAGES + 1 {
            let mut v = self.get_json(provider, server, &format!("{url}{at}"), token).await?;
            let list = match provider {
                Provider::Bitbucket => v["values"].take(),
                _ => v.take(),
            };
            let Value::Array(list) = list else { break };
            let full = list.len() == 100;
            items.extend(list);
            // Data Center counts items, the others pages. It, like Bitbucket's
            // cloud, can send short pages before the last.
            at = match v.get("nextPageStart").and_then(Value::as_u64) {
                Some(start) => format!("&start={start}"),
                None if full || v.get("next").is_some() => format!("&page={page}"),
                None => break,
            };
            if v.get("isLastPage") == Some(&Value::Bool(true)) {
                break;
            }
        }
        Ok(items)
    }

    async fn exists(&self, provider: Provider, url: &str, token: &str) -> bool {
        let req = auth(self.client.get(url), provider, token);
        matches!(req.send().await, Ok(r) if r.status().is_success())
    }

    async fn post_form(&self, server: &str, url: &str, form: &[(&str, &str)]) -> Result<Value, HostError> {
        let resp = self
            .client
            .post(url)
            .header("Accept", "application/json")
            .form(form)
            .send()
            .await
            .map_err(|e| unreachable(server, &e))?;
        // OAuth errors come back as JSON with 400 as well.
        read_json(resp)
            .await
            .map_err(|_| HostError::Other(format!("{} sent an answer Funnel can't read.", host_of(server))))
    }

    /// `(device endpoint, token endpoint, client id)` for the device flow.
    fn device_endpoints(&self, provider: Provider, server: &str) -> Option<(String, String, String)> {
        let server = server.trim_end_matches('/');
        match provider {
            Provider::GitHub if host_of(server) == "github.com" => Some((
                "https://github.com/login/device/code".into(),
                "https://github.com/login/oauth/access_token".into(),
                oauth_apps::github_client_id()?,
            )),
            Provider::GitLab if host_of(server) == "gitlab.com" => Some((
                format!("{server}/oauth/authorize_device"),
                format!("{server}/oauth/token"),
                oauth_apps::gitlab_client_id()?,
            )),
            _ => None,
        }
    }
}

/// What Bitbucket's who-am-I answers with: one name, not a page.
fn is_user_name(text: &str) -> bool {
    text.len() <= 255 && !text.contains(['<', '>']) && !text.chars().any(char::is_control)
}

async fn read_json(resp: reqwest::Response) -> Result<Value, ()> {
    let bytes = resp.bytes().await.map_err(drop)?;
    serde_json::from_slice(&bytes).map_err(drop)
}

/// The code to type, as the server's answer to starting a browser sign-in gives it.
fn device_code(v: &Value) -> DeviceCode {
    DeviceCode {
        user_code: s(v, "user_code"),
        verification_uri: v
            .get("verification_uri_complete")
            .or(v.get("verification_uri"))
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string(),
        device_code: s(v, "device_code"),
        interval_secs: v.get("interval").and_then(Value::as_u64).unwrap_or(5),
        // A day at most: a huge number would overflow the clock it is added to.
        expires_in_secs: v.get("expires_in").and_then(Value::as_u64).unwrap_or(900).min(86_400),
    }
}

fn s(v: &Value, key: &str) -> String {
    v.get(key).and_then(Value::as_str).unwrap_or("").to_string()
}

fn when(v: &Value, key: &str) -> Option<chrono::DateTime<chrono::Utc>> {
    v.get(key)?.as_str()?.parse().ok()
}

#[async_trait]
impl GitHostApi for HttpGitHosts {
    async fn user(&self, provider: Provider, server: &str, token: &str) -> Result<HostUser, HostError> {
        if data_center(provider, server) {
            return self.dc_user(server, token).await;
        }
        let base = api_base(provider, server);
        let v = self.get_json(provider, server, &format!("{base}/user"), token).await?;
        let (login, name) = match provider {
            Provider::GitHub => (s(&v, "login"), s(&v, "name")),
            Provider::GitLab => (s(&v, "username"), s(&v, "name")),
            Provider::Bitbucket => (s(&v, "username"), s(&v, "display_name")),
        };
        if login.is_empty() {
            return Err(HostError::Other(format!(
                "{} didn't say who the token belongs to.",
                host_of(server)
            )));
        }
        Ok(HostUser { login, name })
    }

    async fn repos(&self, provider: Provider, server: &str, token: &str) -> Result<Vec<HostRepo>, HostError> {
        let base = api_base(provider, server);
        if data_center(provider, server) {
            return self.dc_repos(server, token).await;
        }
        let url = match provider {
            Provider::GitHub => format!("{base}/user/repos?per_page=100&sort=updated"),
            Provider::GitLab => {
                format!("{base}/projects?membership=true&order_by=last_activity_at&per_page=100&simple=true")
            }
            Provider::Bitbucket => format!("{base}/repositories?role=member&sort=-updated_on&pagelen=100"),
        };
        let items = self.pages(provider, server, &url, token).await?;
        let mut repos: Vec<HostRepo> = items
            .iter()
            .map(|r| match provider {
                Provider::GitHub => HostRepo {
                    path: s(r, "full_name"),
                    clone_url: s(r, "clone_url"),
                    default_branch: s(r, "default_branch"),
                    updated: when(r, "pushed_at").or_else(|| when(r, "updated_at")),
                    funnel: None,
                },
                Provider::GitLab => HostRepo {
                    path: s(r, "path_with_namespace"),
                    clone_url: s(r, "http_url_to_repo"),
                    default_branch: s(r, "default_branch"),
                    updated: when(r, "last_activity_at"),
                    funnel: None,
                },
                Provider::Bitbucket => HostRepo {
                    path: s(r, "full_name"),
                    clone_url: r
                        .pointer("/links/clone")
                        .and_then(Value::as_array)
                        .and_then(|l| l.iter().find(|c| s(c, "name") == "https"))
                        .map(|c| s(c, "href"))
                        .unwrap_or_default(),
                    default_branch: r
                        .pointer("/mainbranch/name")
                        .and_then(Value::as_str)
                        .unwrap_or("main")
                        .to_string(),
                    updated: when(r, "updated_on"),
                    funnel: None,
                },
            })
            .filter(|r| !r.path.is_empty())
            .collect();

        // Does it hold a Funnel workspace? Only the most recent few are asked.
        let checks = repos.iter().take(CHECKED).map(|r| {
            let branch = if r.default_branch.is_empty() {
                "HEAD"
            } else {
                &r.default_branch
            };
            let urls: Vec<String> = ["environments.yaml", "collections"]
                .iter()
                .map(|file| match provider {
                    Provider::GitHub => format!("{base}/repos/{}/contents/{file}", r.path),
                    Provider::GitLab if *file == "collections" => format!(
                        "{base}/projects/{}/repository/tree?path=collections&ref={branch}&per_page=1",
                        urlencode(&r.path)
                    ),
                    Provider::GitLab => format!(
                        "{base}/projects/{}/repository/files/{file}?ref={branch}",
                        urlencode(&r.path)
                    ),
                    Provider::Bitbucket => format!("{base}/repositories/{}/src/{branch}/{file}", r.path),
                })
                .collect();
            async move {
                for url in &urls {
                    if self.exists(provider, url, token).await {
                        return true;
                    }
                }
                false
            }
        });
        let found = futures_util::future::join_all(checks).await;
        for (repo, funnel) in repos.iter_mut().zip(found) {
            repo.funnel = Some(funnel);
        }
        Ok(repos)
    }

    async fn server_info(&self, provider: Provider, server: &str) -> Result<String, HostError> {
        let host = host_of(server);
        let (url, product) = match provider {
            Provider::Bitbucket => (
                format!("{}/application-properties", api_base(provider, server)),
                "Bitbucket",
            ),
            Provider::GitLab => (format!("{}/version", api_base(provider, server)), "GitLab"),
            Provider::GitHub => (format!("{}/meta", api_base(provider, server)), "GitHub Enterprise"),
        };
        let resp = self
            .client
            .get(url)
            .header("Accept", "application/json")
            .send()
            .await
            .map_err(|e| unreachable(server, &e))?;
        let status = resp.status();
        let v = read_json(resp).await.unwrap_or(Value::Null);
        match provider {
            Provider::Bitbucket => {
                let version = s(&v, "version");
                if !status.is_success() || version.is_empty() {
                    return Err(HostError::Other(format!(
                        "{host} doesn't look like a Bitbucket server."
                    )));
                }
                // 8.19.0 → 8.19
                let short: Vec<&str> = version.split('.').take(2).collect();
                Ok(format!("Bitbucket Data Center {}", short.join(".")))
            }
            // GitLab answers /version only with a token; any API answer will do.
            _ if status.is_success() || status == StatusCode::UNAUTHORIZED => Ok(product.to_string()),
            _ => Err(HostError::Other(format!(
                "{host} doesn't look like a {product} server."
            ))),
        }
    }

    fn browser_sign_in(&self, provider: Provider, server: &str) -> bool {
        self.device_endpoints(provider, server).is_some()
    }

    async fn start_device(&self, provider: Provider, server: &str) -> Result<DeviceCode, HostError> {
        let (device, _, client) = self.device_endpoints(provider, server).ok_or_else(|| {
            HostError::Other("Browser sign-in isn't set up in this build. Use a personal access token.".into())
        })?;
        let scope = match provider {
            Provider::GitHub => "repo read:user",
            _ => "read_repository write_repository read_user",
        };
        let v = self
            .post_form(server, &device, &[("client_id", &client), ("scope", scope)])
            .await?;
        let code = device_code(&v);
        if code.device_code.is_empty() {
            return Err(HostError::Other(match s(&v, "error_description") {
                d if d.is_empty() => format!("{} didn't start the sign-in.", host_of(server)),
                d => d,
            }));
        }
        Ok(code)
    }

    async fn poll_device(&self, provider: Provider, server: &str, code: &DeviceCode) -> Result<DevicePoll, HostError> {
        let (_, token_url, client) = self
            .device_endpoints(provider, server)
            .ok_or_else(|| HostError::Other("Browser sign-in isn't set up in this build.".into()))?;
        let v = self
            .post_form(
                server,
                &token_url,
                &[
                    ("client_id", &client),
                    ("device_code", &code.device_code),
                    ("grant_type", "urn:ietf:params:oauth:grant-type:device_code"),
                ],
            )
            .await?;
        let token = s(&v, "access_token");
        if !token.is_empty() {
            return Ok(DevicePoll::Token(token));
        }
        match s(&v, "error").as_str() {
            "authorization_pending" => Ok(DevicePoll::Pending),
            "slow_down" => Ok(DevicePoll::SlowDown),
            "expired_token" => Err(HostError::Expired),
            "access_denied" => Err(HostError::Denied),
            other => Err(HostError::Other(format!("Sign-in stopped: {other}."))),
        }
    }
}

fn urlencode(s: &str) -> String {
    s.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => (b as char).to_string(),
            _ => format!("%{b:02X}"),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The browser sign-in only talks to github.com and gitlab.com, so no
    /// e2e case can send this answer: it is checked here.
    #[test]
    fn a_sign_in_code_lasts_a_day_at_most() {
        let code = |expires: Value| {
            device_code(&serde_json::json!({"device_code": "d", "user_code": "ABCD-1234", "expires_in": expires}))
        };
        assert_eq!(code(Value::from(u64::MAX)).expires_in_secs, 86_400);
        assert_eq!(code(Value::from(600)).expires_in_secs, 600);
        assert_eq!(code(Value::Null).expires_in_secs, 900);
        // What the app does with it: before the cap this addition panicked.
        let _ = std::time::Instant::now() + std::time::Duration::from_secs(code(Value::from(u64::MAX)).expires_in_secs);
        assert_eq!(code(Value::from(1)).user_code, "ABCD-1234");
    }

    #[test]
    fn api_addresses() {
        assert_eq!(
            api_base(Provider::GitHub, "https://github.com"),
            "https://api.github.com"
        );
        assert_eq!(
            api_base(Provider::GitHub, "https://ghe.acme.id/"),
            "https://ghe.acme.id/api/v3"
        );
        assert_eq!(
            api_base(Provider::GitLab, "https://git.company.id"),
            "https://git.company.id/api/v4"
        );
        assert_eq!(
            api_base(Provider::Bitbucket, "https://bitbucket.org"),
            "https://api.bitbucket.org/2.0"
        );
        assert_eq!(
            api_base(Provider::Bitbucket, "https://bitbucket.company.id"),
            "https://bitbucket.company.id/rest/api/1.0"
        );
        assert!(data_center(Provider::Bitbucket, "https://bitbucket.company.id"));
        assert!(!data_center(Provider::Bitbucket, "https://bitbucket.org"));
        assert_eq!(urlencode("imam.h/sandbox"), "imam.h%2Fsandbox");
    }

    /// Bitbucket Data Center behind a sign-in page: the page is not a user.
    #[tokio::test]
    async fn a_sign_in_page_is_not_a_user() {
        use std::io::{Read, Write};
        assert!(is_user_name("imam.hidayat@company.id"));
        assert!(!is_user_name(
            "<html><body><form>Sign in to continue</form></body></html>"
        ));
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let server = format!("http://{}", listener.local_addr().unwrap());
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let mut s = stream.unwrap();
                let mut buf = [0; 4096];
                let n = s.read(&mut buf).unwrap();
                let head = String::from_utf8_lossy(&buf[..n]).into_owned();
                let body = match head.contains("application-properties") {
                    true => r#"{"version":"8.19.0"}"#,
                    false => "<html><body><form>Sign in to continue</form></body></html>",
                };
                let reply = format!(
                    "HTTP/1.1 200 OK\r\nconnection: close\r\ncontent-length: {}\r\n\r\n{body}",
                    body.len()
                );
                s.write_all(reply.as_bytes()).unwrap();
            }
        });
        let user = HttpGitHosts::default().user(Provider::Bitbucket, &server, "t").await;
        assert!(matches!(user, Err(HostError::Other(_))), "{user:?}");
    }

    /// 250 repositories: GitHub and GitLab say nothing, a full page means more.
    #[tokio::test]
    async fn repositories_past_the_first_page_are_listed() {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let server = format!("http://{}", listener.local_addr().unwrap());
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let mut s = stream.unwrap();
                let mut buf = [0; 4096];
                let n = s.read(&mut buf).unwrap();
                let head = String::from_utf8_lossy(&buf[..n]).into_owned();
                let path = head.split(' ').nth(1).unwrap();
                let number = |key: &str| path.split(key).nth(1).and_then(|p| p.parse::<usize>().ok());
                let repos = |from: usize| -> Vec<Value> {
                    (from..250.min(from + 100))
                        .map(|i| serde_json::json!({"full_name": format!("a/r{i}"), "slug": format!("r{i}")}))
                        .collect()
                };
                let body = if path.contains("/rest/") {
                    let from = number("&start=").unwrap_or(0);
                    let last = from + 100 >= 250;
                    let next = (!last).then_some(from + 100);
                    serde_json::json!({"values": repos(from), "isLastPage": last, "nextPageStart": next})
                } else {
                    Value::Array(repos((number("&page=").unwrap_or(1) - 1) * 100))
                }
                .to_string();
                let (status, body) = match path.contains("/repos?") {
                    true => ("200 OK", body),
                    false => ("404 Not Found", String::new()),
                };
                let reply = format!(
                    "HTTP/1.1 {status}\r\nconnection: close\r\ncontent-length: {}\r\n\r\n{body}",
                    body.len()
                );
                s.write_all(reply.as_bytes()).unwrap();
            }
        });
        for provider in [Provider::GitHub, Provider::Bitbucket] {
            let repos = HttpGitHosts::default().repos(provider, &server, "t").await.unwrap();
            assert_eq!(repos.len(), 250, "{provider:?}");
            assert!(repos[249].path.ends_with("/r249"));
        }
    }
}
