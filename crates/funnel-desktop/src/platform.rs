//! Everything that differs between macOS and Windows (handoff
//! `design_handoff_funnel_windows/WINDOWS.md`): window chrome, shortcut
//! labels, wording, and opening files. Views ask here instead of checking
//! the OS themselves, so the shared UI stays one code path.

/// The look and wording to use.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Os {
    Mac,
    Windows,
    Linux,
}

/// The OS Funnel runs on. Screenshot builds (never released) can render the
/// Windows look on a Mac with `FUNNEL_PLATFORM=windows`, to check it.
pub fn os() -> Os {
    #[cfg(feature = "screenshot")]
    {
        static FORCED: std::sync::OnceLock<Option<Os>> = std::sync::OnceLock::new();
        let forced = FORCED.get_or_init(|| match std::env::var("FUNNEL_PLATFORM").as_deref() {
            Ok("windows") => Some(Os::Windows),
            Ok("macos") => Some(Os::Mac),
            _ => None,
        });
        if let Some(os) = forced {
            return *os;
        }
    }
    if cfg!(target_os = "macos") {
        Os::Mac
    } else if cfg!(target_os = "windows") {
        Os::Windows
    } else {
        Os::Linux
    }
}

pub fn is_mac() -> bool {
    os() == Os::Mac
}

pub fn is_windows() -> bool {
    os() == Os::Windows
}

/// macOS keeps its native traffic lights; elsewhere Funnel draws the whole
/// title bar, caption buttons included (decorations off).
pub fn draws_window_controls() -> bool {
    !is_mac()
}

// ---------------------------------------------------------------- shortcuts

/// Shortcut label in the platform's style: `⌘K` on macOS, `Ctrl+K`
/// elsewhere. Every label goes through here, so Windows never shows ⌘ ⌥ ⇧.
/// Bindings themselves use `Modifiers::COMMAND`, which egui maps to ⌘ / Ctrl.
pub fn shortcut(keys: &str) -> String {
    if is_mac() {
        format!("⌘{keys}")
    } else {
        format!("Ctrl+{}", keys.trim_start())
    }
}

/// With Shift too: `⇧⌘E` on macOS, `Ctrl+Shift+E` elsewhere.
pub fn shift_shortcut(key: &str) -> String {
    if is_mac() {
        format!("⇧⌘{key}")
    } else {
        format!("Ctrl+Shift+{key}")
    }
}

/// The delete key as printed on the keyboard: `⌫` on macOS, `Del` elsewhere.
pub fn delete_key() -> &'static str {
    if is_mac() {
        "⌫"
    } else {
        "Del"
    }
}

/// Quit: "Quit Funnel ⌘Q" on macOS, "Exit Alt+F4" on Windows.
pub fn quit_item() -> (&'static str, String) {
    if is_mac() {
        ("Quit Funnel", shortcut("Q"))
    } else {
        ("Exit", "Alt+F4".into())
    }
}

/// File › Settings: an ellipsis on Windows, where it opens a page of options.
pub fn settings_item() -> &'static str {
    if is_mac() {
        "Settings"
    } else {
        "Settings…"
    }
}

// ---------------------------------------------------------------- wording

/// `imam@imam-macbook` on macOS; Windows keeps the computer name as it is
/// (`imam@IMAM-PC`).
pub fn user_at_host() -> String {
    let host = whoami::fallible::hostname().unwrap_or_else(|_| "localhost".into());
    let host = if is_mac() {
        host.trim_end_matches(".local").to_lowercase()
    } else {
        host
    };
    format!("{}@{}", whoami::username(), host)
}

/// Where secret values live, for sentences: "stored in the OS keychain".
pub fn secret_store() -> &'static str {
    if is_windows() {
        "Windows Credential Manager"
    } else {
        "the OS keychain"
    }
}

/// Its product name, for sentences such as "Token is stored in macOS Keychain."
pub fn keychain_name() -> &'static str {
    if is_windows() {
        "Windows Credential Manager"
    } else if cfg!(target_os = "macos") {
        "macOS Keychain"
    } else {
        "the system keyring"
    }
}

/// The same, short: "(secrets in the keychain)".
pub fn secret_store_short() -> &'static str {
    if is_windows() {
        "Windows Credential Manager"
    } else {
        "the keychain"
    }
}

/// Link that opens a folder in the file manager.
pub fn open_folder_label() -> &'static str {
    if is_windows() {
        "Show in Explorer"
    } else {
        "Open folder"
    }
}

/// Link that shows a saved file in the file manager.
pub fn show_file_label() -> &'static str {
    if is_windows() {
        "Show in Explorer"
    } else {
        "Show in Finder"
    }
}

/// Control-click is a right-click on macOS; the window reports it as a plain
/// click. `held` is kept from the press to its release.
pub fn control_click(raw: &mut egui::RawInput, held: &mut bool) {
    for event in &mut raw.events {
        if let egui::Event::PointerButton {
            button: button @ egui::PointerButton::Primary,
            pressed,
            modifiers,
            ..
        } = event
        {
            if *pressed {
                *held = modifiers.ctrl;
            }
            if *held {
                *button = egui::PointerButton::Secondary;
            }
        }
    }
}

// ---------------------------------------------------------------- files

/// Open a file with the app the system uses for it (Preview for a PDF…).
pub fn open_file(path: &std::path::Path) {
    use std::process::Command;
    let result = if cfg!(target_os = "windows") {
        explorer(path, false)
    } else if cfg!(target_os = "macos") {
        Command::new("open").arg(path).spawn()
    } else {
        Command::new("xdg-open").arg(path).spawn()
    };
    drop(result);
}

/// Explorer opens a file with its usual app or shows a folder, and, unlike
/// `cmd /C start`, doesn't read `&` in a name as a second command. It wants
/// backslashes, and with `/select,` only the path in quotes: Rust would quote
/// the whole argument, and a path with a space would open Documents instead.
#[cfg(windows)]
fn explorer(path: &std::path::Path, select: bool) -> std::io::Result<std::process::Child> {
    use std::os::windows::process::CommandExt;
    let path = path.display().to_string().replace('/', "\\");
    let mut c = std::process::Command::new("explorer");
    if select {
        c.raw_arg(format!("/select,\"{path}\""));
    } else {
        c.arg(path);
    }
    c.spawn()
}

#[cfg(not(windows))]
fn explorer(_: &std::path::Path, _: bool) -> std::io::Result<std::process::Child> {
    Err(std::io::ErrorKind::Unsupported.into())
}

/// Show a folder in the file manager, or a file selected in its folder
/// (Explorer `/select,`, Finder `-R`).
pub fn reveal(path: &std::path::Path) {
    use std::process::Command;
    if path.is_dir() || !path.exists() {
        let _ = std::fs::create_dir_all(path);
    }
    let is_file = path.is_file();
    let result = if cfg!(target_os = "windows") {
        explorer(path, is_file)
    } else if cfg!(target_os = "macos") {
        let mut c = Command::new("open");
        if is_file {
            c.arg("-R");
        }
        c.arg(path).spawn()
    } else {
        let target = if is_file { path.parent().unwrap_or(path) } else { path };
        Command::new("xdg-open").arg(target).spawn()
    };
    drop(result);
}

/// The window and taskbar icon (the F-funnel mark on its tile).
pub fn app_icon() -> egui::IconData {
    crate::ui::brand::window_icon()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_control_click_is_a_right_click_until_released() {
        use egui::{Event, Modifiers, PointerButton};
        let click = |pressed, modifiers| egui::RawInput {
            events: vec![Event::PointerButton {
                pos: egui::Pos2::ZERO,
                button: PointerButton::Primary,
                pressed,
                modifiers,
            }],
            ..Default::default()
        };
        let mut held = false;
        let mut button = |mut raw: egui::RawInput| {
            control_click(&mut raw, &mut held);
            match raw.events[0] {
                Event::PointerButton { button, .. } => button,
                _ => unreachable!(),
            }
        };
        // Control may be let go before the button is.
        assert_eq!(button(click(true, Modifiers::CTRL)), PointerButton::Secondary);
        assert_eq!(button(click(false, Modifiers::NONE)), PointerButton::Secondary);
        assert_eq!(button(click(true, Modifiers::NONE)), PointerButton::Primary);
        assert_eq!(button(click(false, Modifiers::CTRL)), PointerButton::Primary);
    }

    #[test]
    fn labels_match_the_platform() {
        let k = shortcut("K");
        if is_mac() {
            assert_eq!(k, "⌘K");
        } else {
            assert_eq!(k, "Ctrl+K");
            assert_eq!(shortcut(" Enter"), "Ctrl+Enter");
            assert!(!format!("{}{}", shortcut("↵"), quit_item().1).contains(['⌘', '⌥', '⇧']));
        }
    }
}
