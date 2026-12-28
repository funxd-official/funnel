//! Pre-request and post-response scripts (the Scripts tab), written in Go.
//! This is what they are and what a run of one gives back; running them is
//! the infrastructure's job.

use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Scripts {
    /// Runs before the request is resolved and sent; may change it.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub pre_request: String,
    /// Runs after a response (whatever its status), e.g. to test it.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub post_response: String,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum ScriptStage {
    #[default]
    PreRequest,
    PostResponse,
}

impl ScriptStage {
    pub const ALL: [ScriptStage; 2] = [ScriptStage::PreRequest, ScriptStage::PostResponse];

    pub fn label(self) -> &'static str {
        match self {
            ScriptStage::PreRequest => "Pre-request",
            ScriptStage::PostResponse => "Post-response",
        }
    }
}

impl Scripts {
    pub fn get(&self, stage: ScriptStage) -> &str {
        match stage {
            ScriptStage::PreRequest => &self.pre_request,
            ScriptStage::PostResponse => &self.post_response,
        }
    }

    pub fn get_mut(&mut self, stage: ScriptStage) -> &mut String {
        match stage {
            ScriptStage::PreRequest => &mut self.pre_request,
            ScriptStage::PostResponse => &mut self.post_response,
        }
    }

    /// The script of a stage, when there is one to run.
    pub fn active(&self, stage: ScriptStage) -> Option<&str> {
        Some(self.get(stage)).filter(|s| !s.trim().is_empty())
    }

    /// Scripts that run on a send, for the tab's count.
    pub fn count(&self) -> usize {
        ScriptStage::ALL.iter().filter(|s| self.active(**s).is_some()).count()
    }
}

/// One `pm.Test(...)`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScriptTest {
    pub name: String,
    /// Why it failed; `None` when it passed.
    #[serde(default)]
    pub error: Option<String>,
}

/// What one script did.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ScriptRun {
    /// Why it didn't finish: a compile error, a panic, a timeout.
    pub error: Option<String>,
    /// What it printed.
    pub console: String,
    pub tests: Vec<ScriptTest>,
    pub duration_ms: f64,
}

/// Both scripts of one send.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ScriptReport {
    pub pre_request: Option<ScriptRun>,
    pub post_response: Option<ScriptRun>,
    /// `pm.Environment.Set` / `Unset`, in order (an unset value is empty).
    pub environment: Vec<(String, String)>,
}

impl ScriptReport {
    pub fn runs(&self) -> impl Iterator<Item = (ScriptStage, &ScriptRun)> {
        [
            (ScriptStage::PreRequest, &self.pre_request),
            (ScriptStage::PostResponse, &self.post_response),
        ]
        .into_iter()
        .filter_map(|(stage, run)| Some((stage, run.as_ref()?)))
    }

    pub fn is_empty(&self) -> bool {
        self.runs().next().is_none()
    }

    pub fn tests(&self) -> impl Iterator<Item = &ScriptTest> {
        self.runs().flat_map(|(_, r)| &r.tests)
    }

    /// `(passed, all)`.
    pub fn score(&self) -> (usize, usize) {
        (self.tests().filter(|t| t.error.is_none()).count(), self.tests().count())
    }

    /// A script broke or one of its tests failed.
    pub fn failed(&self) -> bool {
        self.runs().any(|(_, r)| r.error.is_some()) || self.tests().any(|t| t.error.is_some())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blank_scripts_do_not_run_and_are_not_written() {
        let s = Scripts {
            pre_request: " \n".into(),
            post_response: "pm.Test()".into(),
        };
        assert_eq!(s.count(), 1);
        assert_eq!(s.active(ScriptStage::PreRequest), None);
        assert_eq!(serde_json::to_string(&Scripts::default()).unwrap(), "{}");
    }

    #[test]
    fn a_report_counts_tests_of_both_scripts() {
        let test = |error: Option<&str>| ScriptTest {
            name: "t".into(),
            error: error.map(Into::into),
        };
        let run = |tests| {
            Some(ScriptRun {
                tests,
                ..Default::default()
            })
        };
        let mut report = ScriptReport {
            pre_request: run(vec![test(None)]),
            post_response: run(vec![test(None), test(Some("no"))]),
            ..Default::default()
        };
        assert_eq!(report.score(), (2, 3));
        assert!(report.failed());
        report.post_response = None;
        assert!(!report.failed());
    }
}
