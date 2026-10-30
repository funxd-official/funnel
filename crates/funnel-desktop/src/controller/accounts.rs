//! Git accounts (screens 21.1–21.9): sign in with a token or in the
//! browser, sign out, remove, and Undo for both.

use super::Controller;
use crate::runtime::AppEvent;
use crate::state::{AfterSignIn, AppState, Dialog, GitOp, SignInDialog, SignInStage, Toast, Undo};
use funnel_application::ports::HostError;
use funnel_domain::accounts::{host_of, Account, Provider, SignInMethod};
use std::time::{Duration, Instant};

impl Controller {
    pub(super) fn refresh_accounts(&mut self, state: &mut AppState) {
        state.git.accounts = self.services.accounts.list();
    }

    /// Ask the providers whether saved tokens still work (start-up).
    pub(super) fn validate_accounts(&mut self) {
        if self.services.accounts.list().iter().all(|a| !a.active()) {
            return;
        }
        let accounts = self.services.accounts.clone();
        let emit = self.runtime.emitter();
        self.runtime.spawn(async move {
            let expired = accounts.validate().await;
            emit.emit(AppEvent::AccountsChecked(expired));
        });
    }

    pub(super) fn on_accounts_checked(&mut self, state: &mut AppState, expired: Vec<String>) {
        self.refresh_accounts(state);
        if let Some(a) = expired
            .first()
            .and_then(|k| state.git.accounts.iter().find(|a| a.key() == *k))
        {
            let host = a.host();
            state.toast_error(format!(
                "The token for {host} expired. Reconnect it in Settings › Accounts to push and pull."
            ));
        }
    }

    pub(super) fn load_repos(&mut self, key: String, query: String) {
        let accounts = self.services.accounts.clone();
        let emit = self.runtime.emitter();
        self.runtime.spawn(async move {
            let result = accounts.repos(&key, &query).await;
            emit.emit(AppEvent::Repos { key, result });
        });
    }

    pub(super) fn on_repos(
        &mut self,
        state: &mut AppState,
        key: String,
        result: Result<Vec<funnel_application::ports::HostRepo>, HostError>,
    ) {
        if matches!(result, Err(HostError::Unauthorized)) {
            self.refresh_accounts(state);
        }
        let Some(Dialog::GitConnect(d)) = &mut state.dialog else {
            return;
        };
        if d.repos.key != key {
            return;
        }
        d.repos.loading = false;
        match result {
            Ok(items) => {
                // The clone tab starts on the first Funnel repository.
                if d.clone_pick.is_none() {
                    if let Some(r) = items.first().filter(|r| r.funnel == Some(true)) {
                        d.clone_pick = Some((r.path.clone(), r.clone_url.clone(), r.default_branch.clone()));
                        d.clone_branch = r.default_branch.clone();
                        if let Some(parent) = d.clone_folder.parent() {
                            d.clone_folder = parent.join(r.path.rsplit('/').next().unwrap_or("repository"));
                        }
                    }
                }
                d.repos.items = items;
                d.repos.error = None;
            }
            Err(HostError::Unauthorized) => {
                d.repos.error = Some("The token stopped working. Sign in again.".into());
            }
            Err(e) => d.repos.error = Some(e.to_string()),
        }
    }

    /// 21.1, preset for a provider and server (Reconnect, 22.2).
    pub(super) fn open_sign_in(
        &mut self,
        state: &mut AppState,
        provider: Option<Provider>,
        server: Option<String>,
        then: AfterSignIn,
    ) {
        let provider = provider.unwrap_or(Provider::GitHub);
        let server = server.unwrap_or_default();
        let self_hosted = !server.is_empty() && host_of(&server) != provider.cloud_host();
        let mut d = SignInDialog {
            provider,
            self_hosted,
            server: if self_hosted { server } else { String::new() },
            method: SignInMethod::Browser,
            token: String::new(),
            stage: SignInStage::Choose,
            server_status: Default::default(),
            server_edited: None,
            then,
            browser: Provider::ALL
                .into_iter()
                .filter(|p| {
                    self.services
                        .accounts
                        .browser_sign_in(*p, &format!("https://{}", p.cloud_host()))
                })
                .collect(),
            job: state.next_job_id(),
        };
        if !d.browser_ok() {
            d.method = SignInMethod::Token;
        }
        self.cancel_sign_in(state);
        // A preset server (Reconnect) is checked right away.
        if self_hosted {
            d.server_edited = Some(Instant::now() - Duration::from_secs(1));
        }
        state.dialog = Some(Dialog::SignIn(d));
    }

    /// 21.1b: what runs at the typed URL, checked as it's typed.
    pub(super) fn check_sign_in_server(&mut self, state: &mut AppState) {
        let Some(Dialog::SignIn(d)) = &mut state.dialog else {
            return;
        };
        if !d.self_hosted || d.server.trim().is_empty() {
            return;
        }
        d.server_status = crate::state::ServerStatus::Checking;
        let (provider, url) = (d.provider, d.server_url());
        let accounts = self.services.accounts.clone();
        let emit = self.runtime.emitter();
        self.runtime.spawn(async move {
            let result = accounts.check_server(provider, &url).await;
            emit.emit(AppEvent::ServerChecked { url, result });
        });
    }

    pub(super) fn on_server_checked(&mut self, state: &mut AppState, url: String, result: Result<String, HostError>) {
        let Some(Dialog::SignIn(d)) = &mut state.dialog else {
            return;
        };
        // An older answer for a URL that was typed over.
        if d.server_url() != url || d.server_edited.is_some() {
            return;
        }
        d.server_status = match result {
            Ok(what) => crate::state::ServerStatus::Ok(what),
            Err(HostError::Unreachable(h)) => crate::state::ServerStatus::Failed(format!("Can't reach {h} (VPN?)")),
            Err(e) => crate::state::ServerStatus::Failed(e.to_string()),
        };
    }

    /// Stop a browser sign-in that is still polling.
    pub(super) fn cancel_sign_in(&mut self, state: &mut AppState) {
        let job = state.next_job_id();
        if let Some(Dialog::SignIn(d)) = &mut state.dialog {
            d.job = job;
        }
        self.device_cancel.store(true, std::sync::atomic::Ordering::Relaxed);
    }

    /// Continue in browser / Sign in with the token.
    pub(super) fn start_sign_in(&mut self, state: &mut AppState) {
        let job = state.next_job_id();
        let Some(Dialog::SignIn(d)) = &mut state.dialog else {
            return;
        };
        if d.self_hosted && d.server.trim().is_empty() {
            state.toast_error("Enter the server's address first, e.g. https://git.company.id.");
            return;
        }
        d.job = job;
        let (provider, server) = (d.provider, d.server_url());
        let accounts = self.services.accounts.clone();
        let emit = self.runtime.emitter();
        match d.method {
            SignInMethod::Token => {
                if d.token.trim().is_empty() {
                    let what = d.provider.token_name();
                    state.toast_error(format!("Paste a {what} first."));
                    return;
                }
                d.stage = SignInStage::Checking;
                let token = d.token.trim().to_string();
                self.runtime.spawn(async move {
                    let result = accounts
                        .sign_in_with_token(provider, &server, &token, SignInMethod::Token)
                        .await;
                    emit.emit(AppEvent::SignedIn { job, result });
                });
            }
            SignInMethod::Browser => {
                if !d.browser_ok() {
                    return;
                }
                d.stage = SignInStage::Checking;
                // A new flag per sign-in: cancelling this one doesn't stop the next.
                let cancel = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
                self.device_cancel = cancel.clone();
                let cancelled = move || cancel.load(std::sync::atomic::Ordering::Relaxed);
                self.runtime.spawn(async move {
                    let code = match accounts.start_device(provider, &server).await {
                        Ok(code) => code,
                        Err(e) => {
                            emit.emit(AppEvent::DeviceCode { job, result: Err(e) });
                            return;
                        }
                    };
                    emit.emit(AppEvent::DeviceCode {
                        job,
                        result: Ok(code.clone()),
                    });
                    let until = Instant::now() + Duration::from_secs(code.expires_in_secs);
                    let every = Duration::from_secs(code.interval_secs.max(1));
                    loop {
                        tokio::time::sleep(every).await;
                        if cancelled() {
                            return;
                        }
                        if Instant::now() > until {
                            emit.emit(AppEvent::SignedIn {
                                job,
                                result: Err(HostError::Expired),
                            });
                            return;
                        }
                        match accounts.poll_device(provider, &server, &code).await {
                            Ok(Some(account)) => {
                                emit.emit(AppEvent::SignedIn {
                                    job,
                                    result: Ok(account),
                                });
                                return;
                            }
                            Ok(None) => {}
                            Err(e) => {
                                emit.emit(AppEvent::SignedIn { job, result: Err(e) });
                                return;
                            }
                        }
                    }
                });
            }
        }
    }

    pub(super) fn on_device_code(
        &mut self,
        state: &mut AppState,
        job: u64,
        result: Result<funnel_application::ports::DeviceCode, HostError>,
    ) {
        let Some(Dialog::SignIn(d)) = &mut state.dialog else {
            return;
        };
        if d.job != job {
            return;
        }
        match result {
            Ok(code) => {
                // Copied and opened, so approving is one paste away.
                let ctx = self.runtime.ctx();
                ctx.copy_text(code.user_code.clone());
                ctx.open_url(egui::OpenUrl::new_tab(code.verification_uri.clone()));
                d.stage = SignInStage::Waiting {
                    until: Instant::now() + Duration::from_secs(code.expires_in_secs),
                    code,
                };
            }
            Err(e) => d.stage = failure(d, e),
        }
    }

    pub(super) fn on_signed_in(&mut self, state: &mut AppState, job: u64, result: Result<Account, HostError>) {
        let Some(Dialog::SignIn(d)) = &mut state.dialog else {
            return;
        };
        if d.job != job {
            return;
        }
        match result {
            Ok(account) => {
                d.token.clear();
                d.stage = SignInStage::Done(account.clone());
                let push = matches!(d.then, AfterSignIn::Push);
                self.refresh_accounts(state);
                // 22.2: the queued commits go out right after signing in.
                let same_host = state.git.remote_repo().is_some_and(|r| r.host == account.host());
                if (push || state.git.push_queued) && same_host {
                    state.dialog = None;
                    state.toast(format!("Signed in to {} as @{}", account.provider.name(), account.user));
                    self.git_start_op(state, GitOp::Push);
                }
            }
            Err(e) => d.stage = failure(d, e),
        }
    }

    /// "Try again" / "Use a token instead" (21.4).
    pub(super) fn sign_in_again(&mut self, state: &mut AppState, token: bool) {
        let job = state.next_job_id();
        if let Some(Dialog::SignIn(d)) = &mut state.dialog {
            d.job = job;
            d.stage = SignInStage::Choose;
            if token {
                d.method = SignInMethod::Token;
            }
        }
    }

    /// 21.3: back to Connect repository, or just close.
    pub(super) fn sign_in_done(&mut self, state: &mut AppState) {
        let Some(Dialog::SignIn(d)) = state.dialog.take() else {
            return;
        };
        if let AfterSignIn::Connect(mut connect) = d.then {
            if let SignInStage::Done(a) = &d.stage {
                match connect.mode {
                    crate::state::ConnectMode::Connect => {
                        connect.remote = crate::state::RemoteChoice::Provider(a.provider)
                    }
                    crate::state::ConnectMode::Clone => connect.clone_from = Some(a.provider),
                }
                connect.repos = Default::default();
            }
            state.dialog = Some(Dialog::GitConnect(*connect));
            self.load_repos_for_dialog(state);
        }
    }

    pub(super) fn ask_account(&mut self, state: &mut AppState, key: String, remove: bool) {
        if state.git.accounts.iter().any(|a| a.key() == key) {
            state.dialog = Some(Dialog::AccountConfirm { key, remove });
        }
    }

    pub(super) fn confirm_account(&mut self, state: &mut AppState) {
        let Some(Dialog::AccountConfirm { key, remove }) = state.dialog.take() else {
            return;
        };
        let done = if remove {
            self.services.accounts.remove(&key)
        } else {
            self.services.accounts.sign_out(&key)
        };
        let Some((account, token)) = done else {
            return;
        };
        self.refresh_accounts(state);
        let who = format!("@{} · {}", account.user, account.host());
        let (title, detail) = if remove {
            (
                format!("Removed {who}"),
                "The account and its token are off this computer.".to_string(),
            )
        } else {
            (
                format!("Signed out of {}", account.provider.name()),
                format!("{who}. Push and pull to {} are paused.", account.host()),
            )
        };
        state.toasts.push(Toast {
            title,
            detail: Some(detail),
            undo: Some(Undo::Account(account, token)),
            action: None,
            created: Instant::now(),
            ttl: super::UNDO_WINDOW,
            error: false,
        });
    }

    /// Undo of sign out / remove: the account and its token come back.
    pub(super) fn restore_account(&mut self, state: &mut AppState, account: Account, token: Option<String>) {
        self.services.accounts.restore(account, token);
        self.refresh_accounts(state);
    }
}

/// 21.4: a label and a plain sentence for what went wrong.
fn failure(d: &SignInDialog, e: HostError) -> SignInStage {
    let host = host_of(&d.server_url());
    let (label, sentence) = match e {
        HostError::Unauthorized => (
            "REFUSED",
            format!(
                "{host} didn't accept this token. Check that it's complete and has the scopes {}.",
                d.provider.token_scopes()
            ),
        ),
        HostError::Expired => {
            let code = match &d.stage {
                SignInStage::Waiting { code, .. } => format!(" {}", code.user_code),
                _ => String::new(),
            };
            (
                "EXPIRED",
                format!("The code{code} expired after 15 minutes without approval."),
            )
        }
        HostError::Denied => (
            "DENIED",
            format!("“Cancel” was clicked on the {} page.", d.provider.name()),
        ),
        HostError::Unreachable(h) => (
            "UNREACHABLE",
            format!("Can't reach {h}. Check the URL or your VPN for self-hosted servers."),
        ),
        HostError::Other(m) => ("FAILED", m),
    };
    SignInStage::Failed(label.into(), sentence)
}
