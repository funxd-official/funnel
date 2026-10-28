//! Tests section (screen 17): suites, their run reports, and the run in progress.

use funnel_domain::testing::{CaseOutcome, RunId, SuiteId};
use funnel_domain::{TestRun, TestSuite};
use std::collections::HashSet;
use std::sync::atomic::AtomicBool;
use std::sync::Arc;

#[derive(Default)]
pub struct TestsState {
    pub suites: Vec<TestSuite>,
    /// Newest first.
    pub runs: Vec<TestRun>,
    pub selected: Option<SuiteId>,
    /// The report shown instead of the editor.
    pub report: Option<RunId>,
    pub running: Option<RunningTest>,
    pub filter: CaseFilter,
    /// Expanded report rows, by `(step, iteration)`.
    pub expanded: HashSet<(usize, u32)>,
    pub search: String,
    /// "+ Add step" picker filter.
    pub step_query: String,
}

pub struct RunningTest {
    pub suite: SuiteId,
    pub job: u64,
    pub cancel: Arc<AtomicBool>,
    /// Steps × iterations, for the progress bar.
    pub total: usize,
    /// The run so far, updated after every step.
    pub partial: Option<TestRun>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CaseFilter {
    #[default]
    All,
    Passed,
    Failed,
}

impl CaseFilter {
    pub fn accepts(self, outcome: CaseOutcome) -> bool {
        match self {
            CaseFilter::All => true,
            CaseFilter::Passed => outcome == CaseOutcome::Passed,
            CaseFilter::Failed => outcome != CaseOutcome::Passed,
        }
    }
}

impl TestsState {
    pub fn suite(&self, id: SuiteId) -> Option<&TestSuite> {
        self.suites.iter().find(|s| s.id == id)
    }

    pub fn suite_mut(&mut self, id: SuiteId) -> Option<&mut TestSuite> {
        self.suites.iter_mut().find(|s| s.id == id)
    }

    pub fn run(&self, id: RunId) -> Option<&TestRun> {
        self.runs.iter().find(|r| r.id == id)
    }

    pub fn last_run(&self, suite: SuiteId) -> Option<&TestRun> {
        self.runs.iter().find(|r| r.suite == suite)
    }

    pub fn next_number(&self, suite: SuiteId) -> u32 {
        self.runs
            .iter()
            .filter(|r| r.suite == suite)
            .map(|r| r.number)
            .max()
            .unwrap_or(0)
            + 1
    }

    pub fn is_running(&self, suite: SuiteId) -> bool {
        self.running.as_ref().is_some_and(|r| r.suite == suite)
    }
}
