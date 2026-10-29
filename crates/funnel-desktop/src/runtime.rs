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
        result: Result<Box<dyn WsConnection>, RequestError>,
    },
    Ws {
        tab: TabId,
        event: WsEvent,
    },
    /// A test run after each step, and once more when it ends.
    TestProgress {
        job: u64,
        run: funnel_domain::TestRun,
        done: bool,
    },
    /// The repository was read again (job id of the refresh).
    GitSnapshot {
        job: u64,
        result: Result<Option<funnel_application::services::git::GitSnapshot>, String>,
    },
    /// A Git operation finished: a message for the user, or Git's error.
    GitDone {
        op: crate::state::GitOp,
        result: Result<String, String>,
    },
    /// A load test's numbers so far, and once more when it ends.
    LoadProgress {
        job: u64,
        run: Box<funnel_domain::loadtest::LoadRun>,
        done: bool,
    },
    /// Descriptors read from a server through reflection.
    Reflected {
        address: String,
        tls: bool,
        result: Result<Vec<u8>, RequestError>,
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
