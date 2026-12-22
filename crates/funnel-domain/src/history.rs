use crate::ids::{HistoryId, RequestId};
use crate::request::Protocol;
use crate::response::{RequestError, Response};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::sync::Arc;

/// What was actually sent, with secrets already masked.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct SentRequest {
    pub target: String,
    pub headers: Vec<(String, String)>,
    pub body: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum HistoryOutcome {
    Response(Response),
    Failed(RequestError),
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct HistoryEntry {
    pub id: HistoryId,
    pub at: DateTime<Utc>,
    pub request_id: Option<RequestId>,
    pub name: String,
    pub protocol: Protocol,
    pub badge: String,
    pub environment: Option<String>,
    pub sent: SentRequest,
    pub outcome: HistoryOutcome,
    pub duration_ms: f64,
}

impl HistoryEntry {
    pub fn succeeded(&self) -> bool {
        matches!(&self.outcome, HistoryOutcome::Response(r) if r.status.is_success())
    }

    pub fn status_short(&self) -> String {
        match &self.outcome {
            HistoryOutcome::Response(r) => r.status.short(),
            HistoryOutcome::Failed(RequestError::Unreachable { .. }) => "UNAVAILABLE".into(),
            HistoryOutcome::Failed(RequestError::Timeout { .. }) => "DEADLINE_EXCEEDED".into(),
            HistoryOutcome::Failed(e) => e.label().to_uppercase(),
        }
    }

    pub fn size_bytes(&self) -> usize {
        match &self.outcome {
            HistoryOutcome::Response(r) => r.size_bytes,
            HistoryOutcome::Failed(_) => 0,
        }
    }

    /// The closest later-or-earlier successful attempt of the same request,
    /// used to explain a failure by comparison.
    pub fn find_successful_sibling<'a>(&self, all: &'a [Arc<HistoryEntry>]) -> Option<&'a Arc<HistoryEntry>> {
        if self.succeeded() {
            return None;
        }
        all.iter()
            .filter(|e| e.id != self.id && e.succeeded())
            .filter(|e| match (e.request_id, self.request_id) {
                (Some(a), Some(b)) => a == b,
                _ => e.name == self.name,
            })
            .min_by_key(|e| (e.at - self.at).num_milliseconds().abs())
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DiffLine {
    Removed(String),
    Added(String),
}

/// Header differences between two sent requests: lines only in `failed`
/// are Removed, lines only in `ok` are Added. Missing headers show as
/// `(missing)` on the failed side so the cause reads clearly.
pub fn diff_headers(failed: &SentRequest, ok: &SentRequest) -> Vec<DiffLine> {
    let mut out = Vec::new();
    let find = |list: &[(String, String)], key: &str| {
        list.iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(key))
            .map(|(_, v)| v.clone())
    };
    for (k, v) in &ok.headers {
        match find(&failed.headers, k) {
            Some(fv) if &fv == v => {}
            Some(fv) => {
                out.push(DiffLine::Removed(format!("{k}: {fv}")));
                out.push(DiffLine::Added(format!("{k}: {v}")));
            }
            None => {
                out.push(DiffLine::Removed(format!("{k}: (missing)")));
                out.push(DiffLine::Added(format!("{k}: {v}")));
            }
        }
    }
    for (k, v) in &failed.headers {
        if find(&ok.headers, k).is_none() {
            out.push(DiffLine::Removed(format!("{k}: {v}")));
            out.push(DiffLine::Added(format!("{k}: (missing)")));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn diff_reports_missing_header() {
        let failed = SentRequest {
            headers: vec![("Content-Type".into(), "application/json".into())],
            ..Default::default()
        };
        let ok = SentRequest {
            headers: vec![
                ("Content-Type".into(), "application/json".into()),
                ("Authorization".into(), "Basic ••••3f1a".into()),
            ],
            ..Default::default()
        };
        let diff = diff_headers(&failed, &ok);
        assert_eq!(
            diff,
            [
                DiffLine::Removed("Authorization: (missing)".into()),
                DiffLine::Added("Authorization: Basic ••••3f1a".into()),
            ]
        );
    }
}
