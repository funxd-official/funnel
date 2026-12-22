//! Bridge between async work (tokio) and the immediate-mode UI: tasks run on
//! a tokio runtime and report back through a channel, then ask egui to repaint.

use crate::state::TabId;
use funnel_application::ports::{Phase, WsConnection, WsEvent};
use funnel_domain::{RequestError, Response};
use std::future::Future;
use std::sync::mpsc;

pub enum AppEvent {
    Progress {
        tab: TabId,
        job: u64,
        phase: Phase,
    },
    Finished {
        tab: TabId,
        job: u64,
        result: Result<Response, RequestError>,
    },
    WsConnected {
        tab: TabId,
        attempt: u64,
        result: Result<Box<dyn WsConnection>, RequestError>,
    },
    Ws {
        tab: TabId,
        attempt: u64,
        event: WsEvent,
    },
    /// A test run after each step, and once more when it ends.
    TestProgress {
        job: u64,
        run: funnel_domain::TestRun,
        done: bool,
        /// What the steps' scripts set, to save once the run is done.
        writes: funnel_application::services::tests::ScriptWrites,
    },
    /// The repository was read again (job id of the refresh).
    GitSnapshot {
        job: u64,
        result: Result<Option<Box<funnel_application::services::git::GitSnapshot>>, String>,
    },
    /// A Git operation finished: a message for the user, or Git's error.
    GitDone {
        op: crate::state::GitOp,
        result: Result<String, funnel_application::ports::GitError>,
    },
    /// Browser sign-in started: the code to type (21.2).
    DeviceCode {
        job: u64,
        result: Result<funnel_application::ports::DeviceCode, funnel_application::ports::HostError>,
    },
    /// Sign-in finished (21.3 / 21.4).
    SignedIn {
        job: u64,
        result: Result<funnel_domain::accounts::Account, funnel_application::ports::HostError>,
    },
    /// An account's repositories (21, 21.10).
    Repos {
        key: String,
        result: Result<Vec<funnel_application::ports::HostRepo>, funnel_application::ports::HostError>,
    },
    /// What runs at a self-hosted URL (21.1b).
    ServerChecked {
        url: String,
        result: Result<String, funnel_application::ports::HostError>,
    },
    /// Saved tokens were checked on start-up; these expired.
    AccountsChecked(Vec<String>),
    /// A load test's numbers so far, and once more when it ends.
    LoadProgress {
        job: u64,
        run: Box<funnel_domain::loadtest::LoadRun>,
        done: bool,
    },
    Update(UpdateEvent),
    Tool(crate::controller::ToolEvent),
    /// A report export finished (or failed).
    ReportSaved(Box<crate::controller::ReportSaved>),
    /// Branches of a repository to open (Open from Git).
    CloneBranches {
        url: String,
        result: Result<funnel_application::ports::RemoteBranches, String>,
    },
    /// Reload from server: the schema read again for `file`.
    SchemaReloaded {
        file: std::path::PathBuf,
        address: String,
        result: Result<Vec<u8>, RequestError>,
    },
    /// Descriptors read from a server through reflection.
    Reflected {
        job: u64,
        address: String,
        tls: bool,
        result: Result<Vec<u8>, RequestError>,
    },
}

/// App updates (37.x).
pub enum UpdateEvent {
    Checked {
        job: u64,
        result: Result<funnel_domain::update::Checked, funnel_application::ports::UpdateCheckError>,
    },
    Progress {
        job: u64,
        done: u64,
        total: u64,
    },
    Downloaded {
        job: u64,
        result: Result<funnel_application::ports::StagedUpdate, funnel_application::ports::UpdateDownloadError>,
    },
}

#[derive(Clone)]
pub struct Emitter {
    tx: mpsc::Sender<AppEvent>,
    ctx: egui::Context,
}

impl Emitter {
    pub fn emit(&self, event: AppEvent) {
        let _ = self.tx.send(event);
        self.ctx.request_repaint();
    }
}

pub struct Runtime {
    rt: tokio::runtime::Runtime,
    tx: mpsc::Sender<AppEvent>,
    rx: mpsc::Receiver<AppEvent>,
    ctx: egui::Context,
}

impl Runtime {
    pub fn ctx(&self) -> &egui::Context {
        &self.ctx
    }

    pub fn new(ctx: egui::Context) -> Self {
        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .thread_name("funnel-io")
            .build()
            .expect("tokio runtime");
        let (tx, rx) = mpsc::channel();
        Self { rt, tx, rx, ctx }
    }

    pub fn emitter(&self) -> Emitter {
        Emitter {
            tx: self.tx.clone(),
            ctx: self.ctx.clone(),
        }
    }

    pub fn spawn<F>(&self, fut: F) -> tokio::task::JoinHandle<()>
    where
        F: Future<Output = ()> + Send + 'static,
    {
        self.rt.spawn(fut)
    }

    /// Blocking work (Git, files) on the runtime's blocking pool.
    pub fn spawn_blocking<F>(&self, f: F)
    where
        F: FnOnce() + Send + 'static,
    {
        self.rt.spawn_blocking(f);
    }

    pub fn drain(&self) -> Vec<AppEvent> {
        self.rx.try_iter().collect()
    }
}
