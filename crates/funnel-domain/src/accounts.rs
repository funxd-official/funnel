//! Git hosting accounts (screens 21.1–21.9) and what a remote URL says about
//! where a repository lives. Tokens are not here: they stay in the OS
//! keychain, keyed by [`Account::key`].

use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Provider {
    GitHub,
    GitLab,
    Bitbucket,
}

impl Provider {
    pub const ALL: [Provider; 3] = [Provider::GitHub, Provider::GitLab, Provider::Bitbucket];

    pub fn name(self) -> &'static str {
        match self {
            Provider::GitHub => "GitHub",
            Provider::GitLab => "GitLab",
            Provider::Bitbucket => "Bitbucket",
        }
    }

    /// The cloud server, e.g. `github.com`.
    pub fn cloud_host(self) -> &'static str {
        match self {
            Provider::GitHub => "github.com",
            Provider::GitLab => "gitlab.com",
            Provider::Bitbucket => "bitbucket.org",
        }
    }

    /// GitLab calls them merge requests.
    pub fn pr_label(self) -> &'static str {
        match self {
            Provider::GitLab => "Merge request",
            _ => "Pull request",
        }
    }

    /// Short id used in keychain keys.
    pub fn id(self) -> &'static str {
        match self {
            Provider::GitHub => "github",
            Provider::GitLab => "gitlab",
            Provider::Bitbucket => "bitbucket",
        }
    }

    /// Scopes a personal access token needs.
    pub fn token_scopes(self) -> &'static str {
        match self {
            Provider::GitHub => "repo, read:user",
            Provider::GitLab => "read_repository, write_repository",
            Provider::Bitbucket => "repository:write, account",
        }
    }

    /// What a token is called on the provider's site.
    pub fn token_name(self) -> &'static str {
        match self {
            Provider::Bitbucket => "API token",
            _ => "personal access token",
        }
    }

    /// Where tokens are created.
    pub fn token_page(self, server: &str) -> String {
        let base = server.trim_end_matches('/');
        match self {
            Provider::GitHub => format!("{base}/settings/tokens"),
            Provider::GitLab => format!("{base}/-/user_settings/personal_access_tokens"),
            Provider::Bitbucket => "https://bitbucket.org/account/settings/".into(),
        }
    }

    /// The user name Git sends with a token over HTTPS.
    pub fn token_user(self) -> &'static str {
        match self {
            Provider::GitHub => "x-access-token",
            Provider::GitLab => "oauth2",
            Provider::Bitbucket => "x-token-auth",
        }
    }

    /// Which provider a host belongs to, from its name alone.
    pub fn guess(host: &str) -> Option<Provider> {
        let host = host.to_lowercase();
        if host == "github.com" || host.starts_with("github.") {
            Some(Provider::GitHub)
        } else if host == "bitbucket.org" || host.contains("bitbucket") {
            Some(Provider::Bitbucket)
        } else if host.contains("gitlab") {
            Some(Provider::GitLab)
        } else {
            None
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum SignInMethod {
    Browser,
    Token,
}

impl SignInMethod {
    pub fn label(self) -> &'static str {
        match self {
            SignInMethod::Browser => "Browser",
            SignInMethod::Token => "Token",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum AccountStatus {
    Connected,
    Expired,
    SignedOut,
}

/// A signed-in (or once signed-in) account. The record stays after sign
/// out; only Remove deletes it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Account {
    pub provider: Provider,
    /// `https://github.com`, or a self-hosted server's URL.
    pub server: String,
    /// `imamhidayat`
    pub user: String,
    /// `Imam Hidayat`
    #[serde(default)]
    pub name: String,
    pub method: SignInMethod,
    pub status: AccountStatus,
    /// When the token stopped working, e.g. `20 Oct`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expired_on: Option<String>,
    /// Workspaces that pushed or pulled with this account: `(name, remote)`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub workspaces: Vec<(String, String)>,
}

impl Account {
    /// `gitlab:git.company.id:imam` — the keychain entry of its token.
    /// `bitbucket-dc:bitbucket.company.id:imam` for Bitbucket Data Center.
    pub fn key(&self) -> String {
        let id = if self.data_center() {
            "bitbucket-dc"
        } else {
            self.provider.id()
        };
        format!("{id}:{}:{}", self.host(), self.user)
    }

    /// Bitbucket Server / Data Center: Bitbucket anywhere but bitbucket.org.
    pub fn data_center(&self) -> bool {
        self.provider == Provider::Bitbucket && self.self_hosted()
    }

    /// `Data Center`, `self-hosted`, or nothing for the cloud.
    pub fn server_kind(&self) -> Option<&'static str> {
        match () {
            _ if self.data_center() => Some("Data Center"),
            _ if self.self_hosted() => Some("self-hosted"),
            _ => None,
        }
    }

    /// `https://bitbucket.company.id/scm/PROJ/repo.git` on Data Center,
    /// `https://github.com/acme/api.git` elsewhere.
    pub fn clone_url(&self, path: &str) -> String {
        let path = path.trim_matches('/');
        if self.data_center() && !path.starts_with("scm/") {
            format!("{}/scm/{path}.git", server_url(&self.server))
        } else {
            https_clone_url(&self.server, path)
        }
    }

    /// `github.com`, `git.company.id`, `127.0.0.1:8080`.
    pub fn host(&self) -> String {
        host_of(&self.server)
    }

    pub fn self_hosted(&self) -> bool {
        self.host() != self.provider.cloud_host()
    }

    pub fn initials(&self) -> String {
        initials(if self.name.is_empty() { &self.user } else { &self.name })
    }

    pub fn active(&self) -> bool {
        self.status == AccountStatus::Connected
    }

    /// Remember that a workspace uses this account (newest first, no repeats).
    pub fn note_workspace(&mut self, name: &str, remote: &str) {
        self.workspaces.retain(|(_, r)| r != remote);
        self.workspaces.insert(0, (name.to_string(), remote.to_string()));
        self.workspaces.truncate(20);
    }
}

/// `IH` for "Imam Hidayat", `IM` for "imam".
pub fn initials(name: &str) -> String {
    let words: Vec<&str> = name.split([' ', '.', '-', '_']).filter(|w| !w.is_empty()).collect();
    let s: String = match words.as_slice() {
        [] => String::new(),
        [one] => one.chars().take(2).collect(),
        [first, .., last] => first.chars().take(1).chain(last.chars().take(1)).collect(),
    };
    s.to_uppercase()
}

/// The host (and port) of a server URL: `https://git.company.id/` → `git.company.id`.
pub fn host_of(server: &str) -> String {
    let s = server.trim();
    let s = s.split_once("://").map_or(s, |(_, rest)| rest);
    s.split('/').next().unwrap_or("").to_lowercase()
}

/// `git.company.id` → `https://git.company.id`; keeps a given scheme.
pub fn server_url(input: &str) -> String {
    let mut s = input.trim().trim_end_matches('/');
    // The API path people copy along from the docs or another tool's
    // settings: Funnel adds it itself. With `…/api/v4` typed it asked
    // `/api/v4/api/v4/user`, and "didn't say who the token belongs to".
    for api in ["/api/v4", "/api/v3", "/rest/api/1.0", "/rest/api/latest"] {
        let at = s.len().saturating_sub(api.len());
        if at > 0 && s.is_char_boundary(at) && s[at..].eq_ignore_ascii_case(api) {
            s = s[..at].trim_end_matches('/');
            break;
        }
    }
    without_sign_in(&if s.contains("://") {
        s.to_string()
    } else {
        format!("https://{s}")
    })
}

/// `https://user:token@host/path` without the `user:token@`: an address that
/// is saved or shown never carries a password.
pub fn without_sign_in(url: &str) -> String {
    let Some((scheme, rest)) = url.split_once("://") else {
        return url.to_string();
    };
    let authority = rest.split(['/', '?', '#']).next().unwrap_or(rest);
    match authority.rfind('@') {
        Some(at) => format!("{scheme}://{}", &rest[at + 1..]),
        None => url.to_string(),
    }
}

/// Where a remote URL points: `git@github.com:acme/api.git`,
/// `https://gitlab.com/group/sub/api.git`, `ssh://git@host:22/a/b.git`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RemoteRepo {
    pub host: String,
    /// `acme/shop-backend-api` (GitLab subgroups included).
    pub path: String,
    /// `https` / `http`, or `None` for SSH and local remotes.
    pub scheme: Option<String>,
}

impl RemoteRepo {
    pub fn parse(url: &str) -> Option<RemoteRepo> {
        let url = url.trim();
        let (scheme, rest) = match url.split_once("://") {
            Some((s, rest)) => (Some(s.to_lowercase()), rest),
            // scp-like: git@github.com:acme/api.git
            None => {
                let (user_host, path) = url.split_once(':')?;
                if user_host.contains('/') || path.starts_with('/') && user_host.len() == 1 {
                    return None;
                }
                let host = user_host.rsplit('@').next()?.to_lowercase();
                return Some(RemoteRepo {
                    host,
                    path: clean_path(path)?,
                    scheme: None,
                });
            }
        };
        if scheme.as_deref() == Some("file") {
            return None;
        }
        let (authority, path) = rest.split_once('/')?;
        let host = authority.rsplit('@').next()?.to_lowercase();
        let host = match scheme.as_deref() {
            // ssh://git@host:22/… — the port isn't part of the web address.
            Some("ssh") => host.split(':').next().unwrap_or(&host).to_string(),
            _ => host,
        };
        if host.is_empty() {
            return None;
        }
        Some(RemoteRepo {
            host,
            path: clean_path(path)?,
            scheme: scheme.filter(|s| s == "http" || s == "https"),
        })
    }

    pub fn is_https(&self) -> bool {
        self.scheme.is_some()
    }

    /// The repository's page, e.g. `https://github.com/acme/api`.
    pub fn web_url(&self) -> String {
        let scheme = self.scheme.as_deref().unwrap_or("https");
        format!("{scheme}://{}/{}", self.host, self.path)
    }

    /// Bitbucket Server / Data Center: `PROJ/repo` → `projects/PROJ/repos/repo`.
    fn data_center(&self, provider: Provider) -> Option<(String, String)> {
        if provider != Provider::Bitbucket || self.host == Provider::Bitbucket.cloud_host() {
            return None;
        }
        let path = self.path.strip_prefix("scm/").unwrap_or(&self.path);
        let (project, repo) = path.split_once('/')?;
        Some((project.to_string(), repo.to_string()))
    }

    /// `acme/api`, or `psw/1-0old` on Bitbucket Data Center (no `scm/`).
    pub fn display_path(&self, provider: Provider) -> String {
        match self.data_center(provider) {
            Some((project, repo)) => format!("{project}/{repo}"),
            None => self.path.clone(),
        }
    }

    /// The repository's page for this provider (Data Center has its own layout).
    pub fn page_url(&self, provider: Provider) -> String {
        match self.data_center(provider) {
            Some((project, repo)) => {
                let scheme = self.scheme.as_deref().unwrap_or("https");
                format!("{scheme}://{}/projects/{project}/repos/{repo}", self.host)
            }
            None => self.web_url(),
        }
    }

    /// The page that opens a pull (merge) request from `branch`.
    pub fn pr_url(&self, provider: Provider, branch: &str) -> String {
        if self.data_center(provider).is_some() {
            return format!(
                "{}/pull-requests?create&sourceBranch=refs/heads/{branch}",
                self.page_url(provider)
            );
        }
        let web = self.web_url();
        match provider {
            Provider::GitHub => format!("{web}/compare/{branch}?expand=1"),
            Provider::GitLab => format!("{web}/-/merge_requests/new?merge_request%5Bsource_branch%5D={branch}"),
            Provider::Bitbucket => format!("{web}/pull-requests/new?source={branch}"),
        }
    }
}

fn clean_path(path: &str) -> Option<String> {
    let p = path.trim_matches('/');
    let p = p.strip_suffix(".git").unwrap_or(p).trim_end_matches('/');
    (p.contains('/')).then(|| p.to_string())
}

/// `https://github.com/acme/api.git` for a repository path on a server.
pub fn https_clone_url(server: &str, path: &str) -> String {
    format!("{}/{}.git", server_url(server), path.trim_matches('/'))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn remote_urls() {
        let r = RemoteRepo::parse("git@github.com:acme/shop-backend-api.git").unwrap();
        assert_eq!(
            (r.host.as_str(), r.path.as_str(), r.is_https()),
            ("github.com", "acme/shop-backend-api", false)
        );
        let r = RemoteRepo::parse("https://user@gitlab.com/imam.h/group/sandbox.git").unwrap();
        assert_eq!(r.host, "gitlab.com");
        assert_eq!(r.path, "imam.h/group/sandbox");
        assert_eq!(r.web_url(), "https://gitlab.com/imam.h/group/sandbox");
        let r = RemoteRepo::parse("ssh://git@git.company.id:2222/qa/tools.git").unwrap();
        assert_eq!((r.host.as_str(), r.path.as_str()), ("git.company.id", "qa/tools"));
        let r = RemoteRepo::parse("http://127.0.0.1:8080/team/api").unwrap();
        assert_eq!(r.host, "127.0.0.1:8080");
        assert!(RemoteRepo::parse("/tmp/remote.git").is_none());
        assert!(RemoteRepo::parse("file:///tmp/remote.git").is_none());
        assert!(RemoteRepo::parse("C:\\repos\\x.git").is_none());
    }

    #[test]
    fn pull_request_links_follow_the_provider() {
        let r = RemoteRepo::parse("https://github.com/acme/api.git").unwrap();
        assert_eq!(
            r.pr_url(Provider::GitHub, "feature/x"),
            "https://github.com/acme/api/compare/feature/x?expand=1"
        );
        assert!(r.pr_url(Provider::GitLab, "x").contains("/-/merge_requests/new"));
        assert_eq!(Provider::GitLab.pr_label(), "Merge request");
    }

    #[test]
    fn bitbucket_data_center() {
        let r = RemoteRepo::parse("https://bitbucket.company.id/scm/shop/api.git").unwrap();
        assert_eq!(
            r.page_url(Provider::Bitbucket),
            "https://bitbucket.company.id/projects/shop/repos/api"
        );
        assert_eq!(
            r.pr_url(Provider::Bitbucket, "feature/x"),
            "https://bitbucket.company.id/projects/shop/repos/api/pull-requests?create&sourceBranch=refs/heads/feature/x"
        );
        assert_eq!(r.display_path(Provider::Bitbucket), "shop/api");
        let r = RemoteRepo::parse("ssh://git@bitbucket.company.id:7999/shop/api.git").unwrap();
        assert_eq!(
            r.page_url(Provider::Bitbucket),
            "https://bitbucket.company.id/projects/shop/repos/api"
        );
        let cloud = RemoteRepo::parse("git@bitbucket.org:acme/api.git").unwrap();
        assert_eq!(cloud.page_url(Provider::Bitbucket), "https://bitbucket.org/acme/api");
        let a = Account {
            provider: Provider::Bitbucket,
            server: "https://bitbucket.company.id".into(),
            user: "imam.hidayat".into(),
            name: String::new(),
            method: SignInMethod::Token,
            status: AccountStatus::Connected,
            expired_on: None,
            workspaces: Vec::new(),
        };
        assert_eq!(a.key(), "bitbucket-dc:bitbucket.company.id:imam.hidayat");
        assert_eq!(a.server_kind(), Some("Data Center"));
        assert_eq!(a.clone_url("SHOP/api"), "https://bitbucket.company.id/scm/SHOP/api.git");
    }

    #[test]
    fn hosts_and_keys() {
        assert_eq!(host_of("https://git.company.id/"), "git.company.id");
        assert_eq!(server_url("git.company.id/"), "https://git.company.id");
        // A token pasted into the address is not part of the server.
        assert_eq!(
            server_url("http://oauth2:glpat-x@127.0.0.1:8080/gitlab"),
            "http://127.0.0.1:8080/gitlab"
        );
        assert_eq!(server_url("imam:pw@git.company.id"), "https://git.company.id");
        assert_eq!(
            without_sign_in("https://oauth2:glpat-x@gitlab.com/a/b.git?x=@"),
            "https://gitlab.com/a/b.git?x=@"
        );
        assert_eq!(
            without_sign_in("git@github.com:acme/api.git"),
            "git@github.com:acme/api.git"
        );
        // Pasted with the API path from the docs: the server is the part before it.
        assert_eq!(server_url("https://gitlab.acme.dev/api/v4"), "https://gitlab.acme.dev");
        assert_eq!(
            server_url("http://127.0.0.1:8080/gitlab/API/V4/"),
            "http://127.0.0.1:8080/gitlab"
        );
        assert_eq!(
            server_url("bitbucket.acme.dev/rest/api/1.0"),
            "https://bitbucket.acme.dev"
        );
        assert_eq!(server_url("ghe.acme.dev/api/v3"), "https://ghe.acme.dev");
        assert_eq!(server_url("https://acme.dev/api/v44"), "https://acme.dev/api/v44");
        assert_eq!(
            server_url("/api/v4"),
            "https:///api/v4",
            "nothing before it: left as typed"
        );
        let a = Account {
            provider: Provider::GitLab,
            server: "https://git.company.id".into(),
            user: "imam".into(),
            name: "Imam Hidayat".into(),
            method: SignInMethod::Token,
            status: AccountStatus::Expired,
            expired_on: None,
            workspaces: Vec::new(),
        };
        assert_eq!(a.key(), "gitlab:git.company.id:imam");
        assert!(a.self_hosted());
        assert_eq!(a.initials(), "IH");
        assert_eq!(initials("imam.h"), "IH");
        assert_eq!(Provider::guess("gitlab.example.org"), Some(Provider::GitLab));
    }
}
