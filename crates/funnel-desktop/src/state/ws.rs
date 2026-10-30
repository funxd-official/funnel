use chrono::{DateTime, Local};
use funnel_application::ports::WsConnection;
use std::time::Instant;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WsDir {
    Sent,
    Received,
    Error,
    Ping,
    Info,
}

pub struct WsEntry {
    pub id: u64,
    pub dir: WsDir,
    pub text: String,
    pub at: DateTime<Local>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum WsFilter {
    #[default]
    All,
    Sent,
    Received,
    Errors,
}

impl WsFilter {
    pub fn accepts(self, dir: WsDir) -> bool {
        match self {
            WsFilter::All => true,
            WsFilter::Sent => dir == WsDir::Sent,
            WsFilter::Received => dir == WsDir::Received,
            WsFilter::Errors => dir == WsDir::Error,
        }
    }
}

#[derive(Default)]
pub enum WsStatus {
    #[default]
    Idle,
    Connecting,
    Open {
        since: Instant,
    },
    Closed {
        reason: String,
    },
}

#[derive(Default)]
pub struct WsSession {
    pub conn: Option<Box<dyn WsConnection>>,
    pub status: WsStatus,
    pub log: Vec<WsEntry>,
    pub filter: WsFilter,
    pub query: String,
    pub paused: bool,
    pub selected: Option<u64>,
    pub inspector_raw: bool,
    pub sent: usize,
    pub received: usize,
    /// Which connection attempt the events belong to; events of an older
    /// one (cancelled, or replaced by a reconnect) are ignored.
    pub attempt: u64,
    next_id: u64,
}

impl WsSession {
    pub fn is_live(&self) -> bool {
        matches!(self.status, WsStatus::Open { .. } | WsStatus::Connecting)
    }

    pub fn push(&mut self, dir: WsDir, text: String, at: DateTime<Local>, keep: usize) {
        self.next_id += 1;
        match dir {
            WsDir::Sent => self.sent += 1,
            WsDir::Received => self.received += 1,
            _ => {}
        }
        self.log.push(WsEntry {
            id: self.next_id,
            dir,
            text,
            at,
        });
        if self.log.len() > keep {
            let drop = self.log.len() - keep;
            self.log.drain(..drop);
        }
    }

    pub fn selected_entry(&self) -> Option<&WsEntry> {
        let id = self.selected?;
        self.log.iter().find(|e| e.id == id)
    }

    /// The previous received message, for "Diff with previous" highlights.
    pub fn previous_received(&self, id: u64) -> Option<&WsEntry> {
        self.log.iter().rev().find(|e| e.id < id && e.dir == WsDir::Received)
    }
}
