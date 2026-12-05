//! Tests section (screen 17): suites, their run reports, and the run in progress.

use funnel_domain::loadtest::{LoadRun, LoadRunId, LoadTest, LoadTestId};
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
    /// Load tests (screens 19–20).
    pub load: LoadState,
}

/// Load tests: the saved ones, their reports and the run in progress.
#[derive(Default)]
pub struct LoadState {
    pub tests: Vec<LoadTest>,
    /// Newest first.
    pub runs: Vec<LoadRun>,
    /// Shown instead of a functional test when set.
    pub selected: Option<LoadTestId>,
    /// The report shown instead of the config.
    pub report: Option<LoadRunId>,
    pub running: Option<RunningLoad>,
    /// "Paste a command" box.
    pub paste: String,
    /// The selected test resolved in the active environment (computed each frame).
    pub preview: Option<LoadPreview>,
    /// The Terminal under a run or its report is open.
    pub terminal_open: bool,
}

pub struct RunningLoad {
    pub test: LoadTestId,
    pub job: u64,
    pub cancel: Arc<AtomicBool>,
    /// The numbers so far, updated twice a second.
    pub live: Option<LoadRun>,
}

/// What the config page shows about where the load goes.
#[derive(Clone, Debug, Default)]
pub struct LoadPreview {
    pub test: Option<LoadTestId>,
    /// `POST /v1/sessions`.
    pub target: String,
    pub host: String,
    /// The equivalent ghz / oha command.
    pub command: String,
    /// Headers / metadata the calls carry.
    pub headers: usize,
    /// Why it can't run yet (missing variable…).
    pub problem: Option<String>,
    pub grpc: bool,
    /// Over gRPC-Web: ghz, the command shown, can't send that.
    pub grpc_web: bool,
}

impl LoadState {
    pub fn test(&self, id: LoadTestId) -> Option<&LoadTest> {
        self.tests.iter().find(|t| t.id == id)
    }

    pub fn test_mut(&mut self, id: LoadTestId) -> Option<&mut LoadTest> {
        self.tests.iter_mut().find(|t| t.id == id)
    }

    pub fn run(&self, id: LoadRunId) -> Option<&LoadRun> {
        self.runs.iter().find(|r| r.id == id)
    }

    pub fn last_run(&self, test: LoadTestId) -> Option<&LoadRun> {
        self.runs.iter().find(|r| r.test == test)
    }

    pub fn next_number(&self, test: LoadTestId) -> u32 {
        self.runs
            .iter()
            .filter(|r| r.test == test)
            .map(|r| r.number)
            .max()
            .unwrap_or(0)
            + 1
    }

    pub fn is_running(&self, test: LoadTestId) -> bool {
        self.running.as_ref().is_some_and(|r| r.test == test)
    }
}

pub struct RunningTest {
    pub suite: SuiteId,
    pub job: u64,
    pub cancel: Arc<AtomicBool>,
    /// Steps × iterations, for the progress bar.
    pub total: usize,
    /// The run so far, updated after every step.
    pub partial: Option<TestRun>,
    /// The environment it runs with: where its scripts' values are saved.
    pub env: Option<funnel_domain::EnvironmentId>,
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
