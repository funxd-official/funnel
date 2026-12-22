use crate::ports::{
    AccountRepository, DeviceCode, DevicePoll, GitCredentials, GitHostApi, HostError, HostRepo, SecretStore,
};
use funnel_domain::accounts::{host_of, server_url, Account, AccountStatus, Provider, SignInMethod};
use std::sync::{Arc, Mutex};

/// Use case: Git hosting accounts (screens 21.1–21.9). The list is saved as
/// a file; each token lives in the OS keychain under [`Account::key`].
/// Signing out keeps the account; only Remove deletes it.
pub struct AccountService {
    repo: Arc<dyn AccountRepository>,
    api: Arc<dyn GitHostApi>,
    tokens: Arc<dyn SecretStore>,
    accounts: Mutex<Vec<Account>>,
}

impl AccountService {
    pub fn new(repo: Arc<dyn AccountRepository>, api: Arc<dyn GitHostApi>, tokens: Arc<dyn SecretStore>) -> Self {
        let accounts = repo.load().unwrap_or_default();
        Self {
            repo,
            api,
            tokens,
            accounts: Mutex::new(accounts),
        }
    }

    pub fn list(&self) -> Vec<Account> {
        self.accounts.lock().expect("accounts").clone()
    }

    fn save(&self, accounts: &[Account]) {
        let _ = self.repo.save(accounts);
    }

    fn update(&self, f: impl FnOnce(&mut Vec<Account>)) {
        let mut accounts = self.accounts.lock().expect("accounts");
        f(&mut accounts);
        self.save(&accounts);
    }

    /// Browser sign-in is set up for this provider (it needs an OAuth app).
    pub fn browser_sign_in(&self, provider: Provider, server: &str) -> bool {
        self.api.browser_sign_in(provider, &server_url(server))
    }

    /// Check a token with the provider, then keep it.
    pub async fn sign_in_with_token(
        &self,
        provider: Provider,
        server: &str,
        token: &str,
        method: SignInMethod,
    ) -> Result<Account, HostError> {
        let token = token.trim();
        if token.is_empty() {
            return Err(HostError::Other(format!("Paste a {} first.", provider.token_name())));
        }
        let server = server_url(server);
        let user = self.api.user(provider, &server, token).await?;
        let mut account = Account {
            provider,
            server,
            user: user.login,
            name: user.name,
            method,
            status: AccountStatus::Connected,
            expired_on: None,
            workspaces: Vec::new(),
        };
        self.tokens
            .set(&account.key(), token)
            .map_err(|e| HostError::Other(e.to_string()))?;
        let mut accounts = self.accounts.lock().expect("accounts");
        let mut list = accounts.clone();
        if let Some(old) = list.iter().position(|a| a.key() == account.key()) {
            account.workspaces = list[old].workspaces.clone();
            list[old] = account.clone();
        } else {
            list.push(account.clone());
        }
        // Not saved: it would be gone after a restart, so it isn't signed in.
        self.repo.save(&list).map_err(|e| HostError::Other(e.to_string()))?;
        *accounts = list;
        Ok(account)
    }

    /// What runs at a self-hosted URL (21.1b), e.g. `Bitbucket Data Center 8.19`.
    pub async fn check_server(&self, provider: Provider, server: &str) -> Result<String, HostError> {
        self.api.server_info(provider, &server_url(server)).await
    }

    pub async fn start_device(&self, provider: Provider, server: &str) -> Result<DeviceCode, HostError> {
        self.api.start_device(provider, &server_url(server)).await
    }

    /// One poll. On approval the account is saved and returned.
    pub async fn poll_device(
        &self,
        provider: Provider,
        server: &str,
        code: &DeviceCode,
    ) -> Result<Option<Account>, HostError> {
        match self.api.poll_device(provider, &server_url(server), code).await? {
            DevicePoll::Pending | DevicePoll::SlowDown => Ok(None),
            DevicePoll::Token(token) => self
                .sign_in_with_token(provider, server, &token, SignInMethod::Browser)
                .await
                .map(Some),
        }
    }

    /// Stop push and pull with this account; it stays in the list. Returns
    /// the account and its token, so Undo can bring them back.
    pub fn sign_out(&self, key: &str) -> Option<Account> {
        let before = self.list().into_iter().find(|a| a.key() == key)?;
        self.tokens.delete(key);
        self.update(|list| {
            if let Some(a) = list.iter_mut().find(|a| a.key() == key) {
                a.status = AccountStatus::SignedOut;
            }
        });
        Some(before)
    }

    /// Take an account and its token off this computer.
    pub fn remove(&self, key: &str) -> Option<Account> {
        let before = self.list().into_iter().find(|a| a.key() == key)?;
        self.tokens.delete(key);
        self.update(|list| list.retain(|a| a.key() != key));
        Some(before)
    }

    /// The server refused `token`: expire the account only if it still uses
    /// that token (it may have been reconnected meanwhile).
    pub fn mark_expired_if(&self, key: &str, token: &str) {
        if self.tokens.get(key).as_deref() == Some(token) {
            self.mark_expired(key);
        }
    }

    /// The server refused the token: push and pull wait for Reconnect.
    pub fn mark_expired(&self, key: &str) {
        let today = chrono::Local::now().format("%-d %b").to_string();
        self.update(|list| {
            if let Some(a) = list
                .iter_mut()
                .find(|a| a.key() == key && a.status == AccountStatus::Connected)
            {
                a.status = AccountStatus::Expired;
                a.expired_on = Some(today);
            }
        });
    }

    /// Ask each provider whether the saved tokens still work (on start-up).
    /// Returns the accounts that expired.
    pub async fn validate(&self) -> Vec<String> {
        let mut expired = Vec::new();
        for account in self.list().into_iter().filter(Account::active) {
            let key = account.key();
            let Some(token) = self.tokens.get(&key) else {
                continue;
            };
            if let Err(HostError::Unauthorized) = self.api.user(account.provider, &account.server, &token).await {
                if self.tokens.get(&key).as_deref() == Some(token.as_str()) {
                    self.mark_expired(&key);
                    expired.push(key);
                }
            }
        }
        expired
    }

    /// The account for a host: a connected one first.
    pub fn for_server(&self, host: &str) -> Option<Account> {
        let host = host_of(host);
        let list = self.list();
        let on_host = |a: &&Account| a.host() == host;
        // The newest sign-in wins when a server has two accounts.
        list.iter()
            .filter(on_host)
            .rev()
            .find(|a| a.active())
            .or_else(|| list.iter().find(on_host))
            .cloned()
    }

    /// Remember that a workspace pushes or pulls with this host's account.
    pub fn note_workspace(&self, host: &str, workspace: &str, remote: &str) {
        let host = host_of(host);
        self.update(|list| {
            // The same one as `for_server`.
            if let Some(a) = list.iter_mut().rev().find(|a| a.host() == host && a.active()) {
                a.note_workspace(workspace, remote);
            }
        });
    }

    /// The account's repositories, Funnel ones first.
    pub async fn repos(&self, key: &str) -> Result<Vec<HostRepo>, HostError> {
        let account = self
            .list()
            .into_iter()
            .find(|a| a.key() == key)
            .ok_or_else(|| HostError::Other("That account isn't on this computer any more.".into()))?;
        let token = self.tokens.get(key).ok_or(HostError::Unauthorized)?;
        let mut repos = self.api.repos(account.provider, &account.server, &token).await;
        if let Err(HostError::Unauthorized) = repos {
            self.mark_expired_if(key, &token);
        }
        if let Ok(list) = &mut repos {
            // Stable: the provider's order (most recently updated) within each group.
            list.sort_by_key(|r| r.funnel != Some(true));
        }
        repos
    }
}

impl GitCredentials for AccountService {
    fn blocked(&self, host: &str) -> bool {
        match self.for_server(host) {
            None => false,
            Some(a) => !a.active() || self.tokens.get(&a.key()).is_none(),
        }
    }

    fn for_host(&self, host: &str) -> Option<(String, String)> {
        let account = self.for_server(host).filter(Account::active)?;
        let token = self.tokens.get(&account.key())?;
        // Data Center takes the HTTP access token as a bearer token.
        let user = if account.data_center() {
            ""
        } else {
            account.provider.token_user()
        };
        Some((user.to_string(), token))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ports::{HostUser, StorageResult};
    use async_trait::async_trait;
    use std::collections::HashMap;

    #[derive(Default)]
    struct Repo(Mutex<Vec<Account>>);
    impl AccountRepository for Repo {
        fn load(&self) -> StorageResult<Vec<Account>> {
            Ok(self.0.lock().unwrap().clone())
        }
        fn save(&self, accounts: &[Account]) -> StorageResult<()> {
            *self.0.lock().unwrap() = accounts.to_vec();
            Ok(())
        }
    }

    #[test]
    fn a_sign_in_that_cant_be_saved_fails() {
        struct Full;
        impl AccountRepository for Full {
            fn load(&self) -> StorageResult<Vec<Account>> {
                Ok(Vec::new())
            }
            fn save(&self, _: &[Account]) -> StorageResult<()> {
                Err(crate::ports::StorageError("disk full".into()))
            }
        }
        let s = AccountService::new(Arc::new(Full), Arc::new(Api), Arc::new(Tokens::default()));
        assert_eq!(
            block(s.sign_in_with_token(Provider::GitLab, "git.company.id", "good", SignInMethod::Token)),
            Err(HostError::Other("disk full".into()))
        );
        assert!(s.list().is_empty(), "not shown as signed in either");
    }

    #[derive(Default)]
    struct Tokens(Mutex<HashMap<String, String>>);
    impl SecretStore for Tokens {
        fn get(&self, key: &str) -> Option<String> {
            self.0.lock().unwrap().get(key).cloned()
        }
        fn set(&self, key: &str, value: &str) -> StorageResult<()> {
            self.0.lock().unwrap().insert(key.into(), value.into());
            Ok(())
        }
        fn delete(&self, key: &str) {
            self.0.lock().unwrap().remove(key);
        }
    }

    struct Api;
    #[async_trait]
    impl GitHostApi for Api {
        async fn user(&self, _: Provider, _: &str, token: &str) -> Result<HostUser, HostError> {
            match token {
                "good" => Ok(HostUser {
                    login: "imam".into(),
                    name: "Imam Hidayat".into(),
                }),
                _ => Err(HostError::Unauthorized),
            }
        }
        async fn repos(&self, _: Provider, _: &str, _: &str) -> Result<Vec<HostRepo>, HostError> {
            let repo = |p: &str, f| HostRepo {
                path: p.into(),
                clone_url: String::new(),
                default_branch: "main".into(),
                updated: None,
                funnel: f,
            };
            Ok(vec![repo("a/plain", Some(false)), repo("a/funnel", Some(true))])
        }
        fn browser_sign_in(&self, _: Provider, _: &str) -> bool {
            false
        }
        async fn server_info(&self, _: Provider, _: &str) -> Result<String, HostError> {
            Ok("Bitbucket Data Center 8.19".into())
        }
        async fn start_device(&self, _: Provider, _: &str) -> Result<DeviceCode, HostError> {
            Err(HostError::Other("no".into()))
        }
        async fn poll_device(&self, _: Provider, _: &str, _: &DeviceCode) -> Result<DevicePoll, HostError> {
            Ok(DevicePoll::Pending)
        }
    }

    fn service() -> AccountService {
        AccountService::new(Arc::new(Repo::default()), Arc::new(Api), Arc::new(Tokens::default()))
    }

    fn block<F: std::future::Future>(f: F) -> F::Output {
        tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap()
            .block_on(f)
    }

    #[test]
    fn sign_in_out_and_remove() {
        let s = service();
        assert_eq!(
            block(s.sign_in_with_token(Provider::GitLab, "git.company.id", "bad", SignInMethod::Token)),
            Err(HostError::Unauthorized)
        );
        let a = block(s.sign_in_with_token(Provider::GitLab, "git.company.id", "good", SignInMethod::Token)).unwrap();
        assert_eq!(a.key(), "gitlab:git.company.id:imam");
        assert_eq!(s.for_host("git.company.id"), Some(("oauth2".into(), "good".into())));

        assert!(!s.blocked("git.company.id"));
        assert!(!s.blocked("github.com"), "no account: the computer's sign-in");
        s.sign_out(&a.key()).unwrap();
        assert_eq!(s.list()[0].status, AccountStatus::SignedOut);
        assert_eq!(s.for_host("git.company.id"), None);
        assert!(s.blocked("git.company.id"), "signed out: no saved passwords either");
        let a = block(s.sign_in_with_token(Provider::GitLab, "git.company.id", "good", SignInMethod::Token)).unwrap();
        assert_eq!(s.for_host("git.company.id").unwrap().1, "good", "sign in again");

        s.mark_expired(&a.key());
        assert_eq!(s.list()[0].status, AccountStatus::Expired);
        assert!(s.list()[0].expired_on.is_some());
        s.remove(&a.key()).unwrap();
        assert!(s.list().is_empty());
        assert_eq!(s.for_host("git.company.id"), None, "the token is gone too");
    }

    #[test]
    fn an_old_token_refused_late_doesnt_expire_a_new_sign_in() {
        let s = service();
        let a = block(s.sign_in_with_token(Provider::GitLab, "git.company.id", "good", SignInMethod::Token)).unwrap();
        // A check of "old-token" comes back refused after a new sign-in.
        s.mark_expired_if(&a.key(), "old-token");
        assert_eq!(s.list()[0].status, AccountStatus::Connected);
        s.mark_expired_if(&a.key(), "good");
        assert_eq!(s.list()[0].status, AccountStatus::Expired);
    }

    #[test]
    fn a_workspace_is_noted_on_the_account_that_pushes() {
        let s = service();
        let a = block(s.sign_in_with_token(Provider::GitHub, "github.com", "good", SignInMethod::Token)).unwrap();
        let newer = Account {
            user: "work".into(),
            ..a
        };
        s.update(|list| list.push(newer));
        s.note_workspace("github.com", "api", "github.com/acme/api");
        assert_eq!(s.for_server("github.com").unwrap().user, "work");
        let noted: Vec<bool> = s.list().iter().map(|a| !a.workspaces.is_empty()).collect();
        assert_eq!(noted, [false, true]);
    }

    #[test]
    fn funnel_repositories_come_first() {
        let s = service();
        let a = block(s.sign_in_with_token(Provider::GitHub, "github.com", "good", SignInMethod::Token)).unwrap();
        let repos = block(s.repos(&a.key())).unwrap();
        assert_eq!(repos[0].path, "a/funnel");
    }
}
