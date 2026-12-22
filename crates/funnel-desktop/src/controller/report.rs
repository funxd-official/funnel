//! Export a test report (screens 20.1–20.2): PDF, HTML, JSON, CSV or a summary
//! for chat. The file is written in the background; the UI never waits.

use super::Controller;
use crate::actions::{Action, ReportFormat, ReportRun};
use crate::runtime::AppEvent;
use crate::state::{AppState, StatusKind, Toast};
use funnel_domain::report::{test_csv_rows, to_csv, Report};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// What a finished export says.
pub struct ReportSaved {
    pub run: ReportRun,
    pub format: ReportFormat,
    pub path: PathBuf,
    /// `(pages, bytes)` or why it failed.
    pub result: Result<(usize, u64), String>,
}

impl Controller {
    pub(super) fn export_report(&mut self, state: &mut AppState, run: ReportRun, format: ReportFormat) {
        let Some(report) = self.build_report(state, run) else {
            state.toast_error("That run isn't there any more.");
            return;
        };
        let copied = match format {
            ReportFormat::Summary => Some((
                Some(report.summary_text()),
                "summary.txt",
                "Summary copied: paste it into a chat or a ticket.",
            )),
            ReportFormat::Terminal => Some((report.terminal_text(), "terminal.txt", "Terminal output copied.")),
            _ => None,
        };
        if let Some((text, file, done)) = copied {
            let Some(text) = text else {
                state.toast_error("This run has no calls to show.");
                return;
            };
            // Scripted runs (e2e) can't read the clipboard: keep a copy too.
            if let Some(dir) = scripted_report_dir() {
                let _ = std::fs::write(dir.join(file), &text);
            }
            self.runtime.ctx().copy_text(text);
            state.toast(done);
            return;
        }
        let name = report.file_name(format.extension());
        let folder = state
            .settings
            .report_folder
            .clone()
            .filter(|f| f.is_dir())
            .or_else(funnel_infrastructure::paths::downloads_dir);
        let path = match scripted_report_dir() {
            // No dialog to ask before replacing: keep both, as a person would.
            Some(dir) => free_path(&dir, &name),
            None => {
                let mut dialog = rfd::FileDialog::new().set_file_name(&name);
                if let Some(f) = &folder {
                    dialog = dialog.set_directory(f);
                }
                match dialog.save_file() {
                    Some(p) => p,
                    None => return, // cancelled
                }
            }
        };
        if let Some(parent) = path.parent() {
            if state.settings.report_folder.as_deref() != Some(parent) {
                state.settings.report_folder = Some(parent.to_path_buf());
                state.mark_settings_dirty();
            }
        }
        self.write_report(state, run, format, path);
    }

    /// Generate and write in the background ("Generating report…").
    pub(super) fn write_report(&mut self, state: &mut AppState, run: ReportRun, format: ReportFormat, path: PathBuf) {
        // Two writers on one file would leave it broken.
        if self.reports_saving.contains(&path) {
            state.toast("That report is still being saved.");
            return;
        }
        let Some(report) = self.build_report(state, run) else {
            state.toast_error("That run isn't there any more.");
            return;
        };
        let csv = match (format, run) {
            (ReportFormat::Csv, ReportRun::Load(id)) => Some(self.services.load.calls_csv(id).ok_or_else(|| {
                "This run was made before Funnel kept every call. Run the test again to export a CSV.".to_string()
            })),
            (ReportFormat::Csv, ReportRun::Test(id)) => state
                .tests
                .runs
                .iter()
                .find(|r| r.id == id)
                .map(|r| Ok(to_csv(&test_csv_rows(r)))),
            _ => None,
        };
        state.set_status("Generating report…", StatusKind::Busy);
        self.reports_saving.insert(path.clone());
        let pdf = self.services.reports.clone();
        let emit = self.runtime.emitter();
        let version = crate::build_info::version().to_string();
        self.runtime.spawn_blocking(move || {
            let bytes: Result<(Vec<u8>, usize), String> = match format {
                ReportFormat::Pdf => pdf.pdf(&report),
                ReportFormat::Html => Ok((funnel_domain::report_html::render(&report, &version).into_bytes(), 0)),
                ReportFormat::Json => serde_json::to_vec_pretty(&report.to_json(&version))
                    .map(|b| (b, 0))
                    .map_err(|e| e.to_string()),
                ReportFormat::Csv => match csv {
                    Some(Ok(text)) => Ok((text.into_bytes(), 0)),
                    Some(Err(e)) => Err(e),
                    None => Err("That run isn't there any more.".into()),
                },
                ReportFormat::Summary => Ok((report.summary_text().into_bytes(), 0)),
                ReportFormat::Terminal => Ok((report.terminal_text().unwrap_or_default().into_bytes(), 0)),
            };
            let result = bytes.and_then(|(b, pages)| {
                std::fs::write(&path, &b)
                    .map(|()| (pages, b.len() as u64))
                    .map_err(|e| plain_io_error(&e))
            });
            emit.emit(AppEvent::ReportSaved(Box::new(ReportSaved {
                run,
                format,
                path,
                result,
            })));
        });
    }

    pub(super) fn on_report_saved(&mut self, state: &mut AppState, saved: ReportSaved) {
        self.reports_saving.remove(&saved.path);
        match saved.result {
            Ok((pages, bytes)) => {
                // Another export still running keeps "Generating report…".
                if self.reports_saving.is_empty() {
                    state.set_status("Report saved", StatusKind::Normal);
                }

                state.toasts.push(saved_toast("Report saved", saved.path, pages, bytes));
            }
            Err(reason) => {
                if self.reports_saving.is_empty() {
                    state.set_status("Couldn't save the report", StatusKind::Error);
                }
                state.toasts.push(Toast {
                    title: "FAILED · Couldn't save the report".into(),
                    detail: Some(reason),
                    undo: None,
                    action: None,
                    created: Instant::now(),
                    ttl: Duration::from_secs(12),
                    error: true,
                    links: vec![(
                        "Try again".into(),
                        Action::ExportReportTo(saved.run, saved.format, saved.path),
                    )],
                    note: None,
                });
            }
        }
    }

    fn build_report(&self, state: &AppState, run: ReportRun) -> Option<Report> {
        match run {
            ReportRun::Load(id) => state.tests.load.run(id).map(Report::from_load),
            ReportRun::Test(id) => {
                let r = state.tests.runs.iter().find(|r| r.id == id)?;
                Some(Report::from_test(r, test_variables(state, r)))
            }
        }
    }
}

/// Variable names the run's steps use (from their requests), never values.
fn test_variables(state: &AppState, run: &funnel_domain::TestRun) -> Vec<String> {
    let Some(suite) = state.tests.suites.iter().find(|s| s.id == run.suite) else {
        return Vec::new();
    };
    let mut names: Vec<String> = Vec::new();
    for step in &suite.steps {
        let request = state
            .collections
            .iter()
            .find(|c| c.id == step.collection)
            .and_then(|c| c.find_request(step.request));
        let Some(request) = request else { continue };
        let text = serde_json::to_string(&request.kind).unwrap_or_default();
        for seg in funnel_domain::variables::segments(&text) {
            if let funnel_domain::Segment::Var { name, .. } = seg {
                let made_up = funnel_domain::variables::is_dynamic(name);
                if !name.is_empty() && !made_up && !names.iter().any(|n| n == name) {
                    names.push(name.to_string());
                }
            }
        }
    }
    names
}

/// Scripted runs save reports and decoded files here without a dialog (`FUNNEL_REPORT_DIR`).
pub(super) fn scripted_report_dir() -> Option<PathBuf> {
    if !cfg!(feature = "screenshot") {
        return None;
    }
    std::env::var_os("FUNNEL_REPORT_DIR").map(PathBuf::from)
}

/// `name` in `dir`, or `name (2)`, `name (3)`… when it's taken.
fn free_path(dir: &Path, name: &str) -> PathBuf {
    let (stem, ext) = name.rsplit_once('.').unwrap_or((name, ""));
    (1..)
        .map(|n| match (n, ext) {
            (1, _) => dir.join(name),
            (_, "") => dir.join(format!("{stem} ({n})")),
            _ => dir.join(format!("{stem} ({n}).{ext}")),
        })
        .find(|p| !p.exists())
        .unwrap_or_else(|| dir.join(name))
}

/// The toast after a file was written: its name, then folder · pages · size
/// on a line of their own (never the whole path as one long title), and
/// Open · Show in Finder.
pub(super) fn saved_toast(title: &str, path: PathBuf, pages: usize, bytes: u64) -> Toast {
    let file = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let mut facts = vec![short_folder(&path)];
    if pages > 0 {
        facts.push(crate::ui::kit::plural(pages, "page"));
    }
    facts.push(size_label(bytes));
    Toast {
        title: title.into(),
        detail: Some(format!("{file}\n{}", facts.join(" · "))),
        undo: None,
        action: None,
        created: Instant::now(),
        ttl: Duration::from_secs(8),
        error: false,
        links: vec![
            ("Open".into(), Action::OpenPath(path.clone())),
            (show_label().into(), Action::RevealPath(path)),
        ],
        note: None,
    }
}

/// `Show in Finder`, `Show in folder` (Windows).
fn show_label() -> &'static str {
    if crate::platform::is_windows() {
        "Show in folder"
    } else {
        "Show in Finder"
    }
}

/// `~/Downloads` for a file in the home folder, otherwise the full folder.
/// A long one keeps its start and its end, so it stays on one line.
fn short_folder(path: &Path) -> String {
    let folder = path.parent().unwrap_or(path);
    let home = std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(PathBuf::from);
    let text = match home.and_then(|h| folder.strip_prefix(&h).ok().map(Path::to_path_buf)) {
        Some(rest) if rest.as_os_str().is_empty() => "~".into(),
        Some(rest) => format!("~/{}", rest.display()),
        None => folder.display().to_string(),
    };
    let chars: Vec<char> = text.chars().collect();
    if chars.len() <= 44 {
        return text;
    }
    let (head, tail) = (&chars[..14], &chars[chars.len() - 28..]);
    format!(
        "{}…{}",
        head.iter().collect::<String>(),
        tail.iter().collect::<String>()
    )
}

/// `184 KB`, `1.2 MB`: whole KB for a saved file (never `0 KB` or bytes).
fn size_label(bytes: u64) -> String {
    if bytes < 1024 * 1024 {
        format!("{} KB", bytes.div_ceil(1024).max(1))
    } else {
        funnel_domain::response::format_bytes(bytes as usize)
    }
}

fn plain_io_error(e: &std::io::Error) -> String {
    match e.kind() {
        std::io::ErrorKind::PermissionDenied => "Funnel isn't allowed to write there. Choose another folder.".into(),
        std::io::ErrorKind::NotFound => "That folder doesn't exist any more.".into(),
        _ => e.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes_and_folders_read_short() {
        assert_eq!(size_label(500), "1 KB");
        assert_eq!(size_label(188_416), "184 KB");
        assert_eq!(size_label(1_258_291), "1.2 MB");
        if let Some(home) = std::env::var_os("HOME") {
            let p = PathBuf::from(home).join("Downloads").join("r.pdf");
            assert_eq!(short_folder(&p), "~/Downloads");
        }
        // A temp folder: its start and its end, on one line.
        let long = Path::new("/var/folders/tv/wj2hhmvj0pj7kb_ls3dkbcvc0000gn/T/funnel/tools/saved/f-xlsx/decoded.xlsx");
        assert_eq!(short_folder(long), "/var/folders/t…/T/funnel/tools/saved/f-xlsx");
        let toast = saved_toast("File saved", long.to_path_buf(), 0, 257);
        assert_eq!(
            toast.detail.as_deref(),
            Some("decoded.xlsx\n/var/folders/t…/T/funnel/tools/saved/f-xlsx · 1 KB")
        );
        assert_eq!(toast.links.len(), 2);
    }
}
