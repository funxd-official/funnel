# Handoff: Funnel — Windows port

The macOS build of Funnel (Rust + egui/eframe) **already exists**. This task adds **Windows support** to the same codebase. It must not change any shared UI.

Reference design: `Funnel 7 - Windows.dc.html`. Open it in a browser with `support.js` next to it. Screens W03, W04, W17, W19 and W36 show the expected result. Everything except the title bar and the platform strings is **identical to macOS**.

## Rules
- One codebase. Put platform differences behind `#[cfg(target_os = "windows")]` / `#[cfg(target_os = "macos")]` or a small `platform` module.
- Do **not** fork views. The nav rail, sidebar, tabs, work area and status bar stay shared.
- macOS behaviour must stay exactly as it is now.

## 1. Window / viewport
```rust
// main.rs
let mut vp = egui::ViewportBuilder::default()
    .with_inner_size([1280.0, 800.0])
    .with_min_inner_size([1024.0, 640.0])
    .with_icon(platform::app_icon());          // see §6

#[cfg(target_os = "macos")]
{ vp = vp.with_fullsize_content_view(true).with_titlebar_shown(false)
         .with_title_shown(false).with_titlebar_buttons_shown(true); } // existing

#[cfg(not(target_os = "macos"))]
{ vp = vp.with_decorations(false).with_transparent(false); }   // we draw the title bar
```
Windows 11 draws the rounded corners and the shadow itself. Do not paint them.

## 2. Title bar (40 px, Windows)
The layout runs left to right. The left padding is 12 px and the right padding is 0.
```
[logo 16px] 8 [Funnel 600] 12 [File Edit View Run Help] | [breadcrumb] … [Environment ● Staging ▾] 8 [— 46][☐ 46][✕ 46]
```
- macOS reserves about 72 px for the traffic lights. On Windows, skip that space and draw the **logo** instead (§6, 16 × 16).
- **Drag:** a primary press on an empty title-bar area sends `ViewportCommand::StartDrag`.
- **Double-click** on an empty area sends `ViewportCommand::Maximized(!maximized)`. Read the current state from `ctx.input(|i| i.viewport().maximized)`.
- **Caption buttons:** each is 46 × 40 with a 10 × 10 glyph and a 1 px stroke in `#a9abaf`.
  - Minimize: a horizontal line. Sends `ViewportCommand::Minimized(true)`.
  - Maximize: a square, or two offset squares when maximized (restore glyph). Sends `ViewportCommand::Maximized(..)`.
  - Close: an ✕. Sends `ViewportCommand::Close`.
  - Hover: background `#232427`. On Close, hover is background `#c42b1c` with a `#ffffff` glyph. Pressed: Close `#b22a1c`, the others `#2e3034`.
  - Tooltips: "Minimize", "Maximize" / "Restore down", "Close".
- **Resize:** with decorations off there are no native borders. Add a 5 px invisible edge and corners that send `ViewportCommand::BeginResize(ResizeDirection::…)` on press, with matching cursor icons.
- When maximized, remove the 1 px outer window border.
```rust
fn caption_button(ui: &mut egui::Ui, kind: Caption, maximized: bool) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(46.0, 40.0), egui::Sense::click());
    let close = matches!(kind, Caption::Close);
    let bg = match (resp.is_pointer_button_down_on(), resp.hovered(), close) {
        (true, _, true) => hex(0xb22a1c), (_, true, true) => hex(0xc42b1c),
        (true, _, false) => hex(0x2e3034), (_, true, false) => hex(0x232427),
        _ => egui::Color32::TRANSPARENT };
    let fg = if close && resp.hovered() { egui::Color32::WHITE } else { hex(0xa9abaf) };
    let p = ui.painter(); p.rect_filled(rect, 0.0, bg);
    let c = rect.center(); let s = egui::Stroke::new(1.0, fg); let h = 5.0;
    match kind {
        Caption::Min => { p.line_segment([c + egui::vec2(-h, 0.5), c + egui::vec2(h, 0.5)], s); }
        Caption::Max if !maximized => { p.rect_stroke(egui::Rect::from_center_size(c, egui::vec2(9.0, 9.0)), 0.0, s); }
        Caption::Max => { p.rect_stroke(egui::Rect::from_center_size(c + egui::vec2(-1.0, 1.0), egui::vec2(7.0, 7.0)), 0.0, s);
                          p.line_segment([c + egui::vec2(-2.5, -3.5), c + egui::vec2(4.5, -3.5)], s);
                          p.line_segment([c + egui::vec2(4.5, -3.5), c + egui::vec2(4.5, 3.5)], s); }
        Caption::Close => { p.line_segment([c + egui::vec2(-h, -h), c + egui::vec2(h, h)], s);
                            p.line_segment([c + egui::vec2(h, -h), c + egui::vec2(-h, h)], s); }
    }
    resp
}
```

## 3. Shortcut labels
- Bindings: keep `egui::Modifiers::COMMAND`. egui maps it to ⌘ on macOS and Ctrl on Windows.
- Labels: replace every hard-coded "⌘", "⌥" and "⇧" string with a helper.
```rust
pub fn sc(s: &egui::KeyboardShortcut) -> String {
    #[cfg(target_os = "macos")] { /* existing: "⌘K" */ }
    #[cfg(not(target_os = "macos"))] {
        let m = s.modifiers; let mut out = String::new();
        if m.command || m.ctrl { out += "Ctrl+"; } if m.alt { out += "Alt+"; } if m.shift { out += "Shift+"; }
        out + &key_name(s.logical_key)   // Enter shows as "↵", like on Mac
    }
}
```
Expected Windows text: `Ctrl+↵ send`, `Ctrl+K commands`, `Ctrl+E switch env`, `? shortcuts`, and `Esc` to cancel. Menus put the shortcut on the right, for example "Save  Ctrl+S".
- Search the code for `"⌘`, `⌥` and `⇧` and route all of them through `sc()`.

## 4. Platform strings
| Where | macOS (now) | Windows |
|---|---|---|
| Status bar user@host | `imam@imam-macbook` | `imam@IMAM-PC` (from `whoami`) |
| Settings › Secrets | "Stored in macOS Keychain" | "Stored in Windows Credential Manager" |
| Reveal file | "Show in Finder" | "Show in Explorer" (`explorer /select,"<path>"`) |
| Default workspace | `~/funnel-workspace` | `%USERPROFILE%\funnel-workspace` (use `dirs::home_dir()`; show it with backslashes) |
| App data / history DB | `~/Library/Application Support/Funnel` | `%APPDATA%\Funnel` (`dirs::data_dir()`) |
| Menu "Funnel › Settings…" | app menu | **File › Settings…** (`Ctrl+,`), and **Help › About Funnel** |
| Quit | "Quit Funnel ⌘Q" | "Exit" (`Alt+F4`); `Ctrl+Q` is optional |

Keep all of these in one `platform.rs`:
```rust
pub fn secret_store_name() -> &'static str { if cfg!(windows) { "Windows Credential Manager" } else if cfg!(target_os="macos") { "macOS Keychain" } else { "Secret Service" } }
pub fn reveal_label() -> &'static str { if cfg!(windows) { "Show in Explorer" } else { "Show in Finder" } }
```
The `keyring` crate already supports Credential Manager. Only the label changes.

## 5. Fonts and rendering
- Fonts are bundled (IBM Plex Sans, JetBrains Mono), so nothing changes there.
- Check `ctx.pixels_per_point()` at 125%, 150% and 175% Windows scaling. Text and 1 px lines must stay crisp: round line positions to physical pixels and use `egui::Stroke` widths of 1.0 / ppp where needed.
- Use the `wgpu` or `glow` renderer. `glow` is fine as long as it starts on older GPUs. Test in a VM.

## 6. Logo and icons
- Mark: `logo-funnel.svg` (F-funnel). App icon: `app-icon-funnel.svg` (the mark on a `#141516` rounded square).
- **Window/taskbar icon:** `ViewportBuilder::with_icon(Arc<IconData>)` with RGBA from a 256 px PNG, loaded via `eframe::icon_data::from_png_bytes`.
- **.exe icon:** embed `funnel.ico` (16, 24, 32, 48, 64 and 256 px) with `winresource` in `build.rs`.
```rust
// build.rs
#[cfg(windows)] fn main() { let mut r = winresource::WindowsResource::new(); r.set_icon("assets/funnel.ico"); r.compile().unwrap(); }
#[cfg(not(windows))] fn main() {}
```
- Title bar: draw the mark at 16 px with `egui::Image` from the SVG (egui_extras `svg` feature) or from a pre-rendered 32 px PNG.

## 7. Packaging
- Add `#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]` so no console window opens.
- Installer: `cargo-wix` (MSI) or `cargo-packager` (MSI/NSIS). Per-user install into `%LOCALAPPDATA%\Programs\Funnel`.
- Code signing: optional for the first release. Without it SmartScreen shows "unknown publisher".
- Register `.funnel.yaml` / `funnel://` only if the Mac build already does.

## 8. Acceptance checklist
- [ ] Title bar matches W03: logo, then menu, breadcrumb and env chip, then — ☐ ✕ at the far right.
- [ ] Drag, double-click maximize/restore, Aero Snap (Win+←/→) and edge resize all work.
- [ ] Caption hover and pressed colours are correct, and Close turns red.
- [ ] No ⌘ ⌥ ⇧ glyphs appear anywhere on Windows (menus, tooltips, status bar, ⌘K palette, Settings › Shortcuts).
- [ ] The status bar shows `user@HOSTNAME`.
- [ ] Settings shows "Windows Credential Manager", and secrets survive a restart.
- [ ] "Show in Explorer" opens the file.
- [ ] Rendering is crisp at 100%, 125% and 150% scaling.
- [ ] The .exe, taskbar and Alt-Tab all show the Funnel icon.
- [ ] macOS build: no visual or behavioural change (compare against the current build).

## Prompt for Claude Code
> Read `design_handoff_funnel_windows/WINDOWS.md` and open `Funnel 7 - Windows.dc.html` as a reference. The macOS version already exists in this repo. Add Windows support following the document: put differences in `platform.rs` and the title bar. Do not change shared UI or macOS behaviour. Finish by checking against the acceptance checklist.
