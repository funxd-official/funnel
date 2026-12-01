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
    /// Bytes of text in `log`.
    log_bytes: usize,
}

/// The text a log keeps: 10,000 messages of 1 MB would fill the memory.
const LOG_LIMIT: usize = 100 * 1024 * 1024;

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
        self.log_bytes += text.len();
        self.log.push(WsEntry {
            id: self.next_id,
            dir,
            text,
            at,
        });
        self.trim(keep, LOG_LIMIT);
    }

    /// Drop the oldest entries over either limit, never the newest.
    fn trim(&mut self, keep: usize, bytes: usize) {
        let mut drop = 0;
        while drop + 1 < self.log.len() && (self.log.len() - drop > keep || self.log_bytes > bytes) {
            self.log_bytes -= self.log[drop].text.len();
            drop += 1;
        }
        self.log.drain(..drop);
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_log_is_limited_by_count_and_by_size() {
        let mut ws = WsSession::default();
        let text = |ws: &WsSession| ws.log.iter().map(|e| e.text.clone()).collect::<Vec<_>>();
        for i in 0..5 {
            ws.push(WsDir::Received, format!("{i}"), Local::now(), 3);
        }
        assert_eq!(text(&ws), ["2", "3", "4"]);
        ws.push(WsDir::Received, "x".repeat(10), Local::now(), 100);
        ws.trim(100, 11);
        assert_eq!(text(&ws), ["4".to_string(), "x".repeat(10)]);
        ws.trim(100, 1);
        assert_eq!(ws.log.len(), 1, "the newest stays, however big");
    }
}
