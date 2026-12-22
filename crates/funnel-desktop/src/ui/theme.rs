//! Design tokens from the handoff (sRGB hex) and the egui style built on them.

use egui::{Color32, FontData, FontDefinitions, FontFamily, FontId, Stroke};
use std::sync::Arc;

pub mod c {
    use egui::Color32 as C;

    pub const CHROME: C = C::from_rgb(0x10, 0x11, 0x12);
    pub const MAIN: C = C::from_rgb(0x14, 0x15, 0x16);
    pub const PANEL: C = C::from_rgb(0x18, 0x19, 0x1b);
    pub const INPUT: C = C::from_rgb(0x23, 0x24, 0x27);
    pub const LINE: C = C::from_rgb(0x2e, 0x30, 0x34);
    pub const LINE_STRONG: C = C::from_rgb(0x3a, 0x3c, 0x40);
    pub const TEXT: C = C::from_rgb(0xd6, 0xd7, 0xd9);
    pub const SOFT: C = C::from_rgb(0xa9, 0xab, 0xaf);
    pub const MUTED: C = C::from_rgb(0x8a, 0x8d, 0x92);
    pub const DIM: C = C::from_rgb(0x5d, 0x60, 0x66);
    pub const ACCENT: C = C::from_rgb(0xe4, 0xac, 0x59);
    pub const ACCENT_HOVER: C = C::from_rgb(0xff, 0xc5, 0x73);
    pub const OK: C = C::from_rgb(0x7c, 0xcd, 0x8e);
    pub const ERR: C = C::from_rgb(0xf0, 0x7f, 0x77);
    pub const INFO: C = C::from_rgb(0x3e, 0xcc, 0xe2);
    pub const RPC: C = C::from_rgb(0xc3, 0xa5, 0xf9);
}

/// `Stroke` with an explicit `f32` width (avoids float-literal fallback).
pub fn stroke(width: f32, color: Color32) -> Stroke {
    Stroke::new(width, color)
}

/// Status colour at 8% (fills) or 45% (borders), as in the banner pattern.
/// Blends in gamma space, like the CSS in the mockups (egui's
/// `from_rgba_unmultiplied` works in linear space and comes out far stronger).
pub fn tint(color: Color32, alpha: u8) -> Color32 {
    color.gamma_multiply(alpha as f32 / 255.0)
}

pub const FILL_8: u8 = 20;

/// Height of every single-line control (inputs, buttons, segmented, chips in bars).
pub const CONTROL_H: f32 = 28.0;
pub const BORDER_45: u8 = 115;

pub const SANS_STRONG: &str = "sans-semibold";
pub const MONO_STRONG: &str = "mono-semibold";

pub mod font {
    use super::{FontFamily, FontId, MONO_STRONG, SANS_STRONG};

    pub fn sans(size: f32) -> FontId {
        FontId::proportional(size)
    }

    pub fn strong(size: f32) -> FontId {
        FontId::new(size, FontFamily::Name(SANS_STRONG.into()))
    }

    pub fn mono(size: f32) -> FontId {
        FontId::monospace(size)
    }

    pub fn mono_strong(size: f32) -> FontId {
        FontId::new(size, FontFamily::Name(MONO_STRONG.into()))
    }

    pub const BODY: f32 = 12.5;
    pub const SMALL: f32 = 11.0;
    pub const CAPTION: f32 = 10.0;
}

/// An environment's own colour (the New environment dialog): green, cyan,
/// amber (the default) or red.
pub fn env_color(name: &str) -> Color32 {
    match name {
        "green" => c::OK,
        "cyan" => c::INFO,
        "red" => c::ERR,
        _ => c::ACCENT,
    }
}

/// The dot before an environment's name: red while protected, its colour
/// while active, grey otherwise (state is also said in words next to it).
pub fn env_dot(env: &funnel_domain::Environment, active: bool) -> Color32 {
    if env.protected {
        c::ERR
    } else if active {
        env_color(&env.color)
    } else {
        c::MUTED
    }
}

/// Protocol / kind badge colour (rule 4).
pub fn badge_color(badge: &str) -> Color32 {
    match badge {
        "GET" | "TEST" | "REST" => c::OK,
        "POST" | "SCN" | "PUT" | "PATCH" => c::ACCENT,
        "DEL" | "DELETE" => c::ERR,
        "RPC" | "gRPC" | "PROTO" => c::RPC,
        "WS" | "LOAD" => c::INFO,
        _ => c::MUTED,
    }
}

pub fn install(ctx: &egui::Context) {
    install_fonts(ctx);
    let mut style = (*ctx.style()).clone();
    let v = &mut style.visuals;
    *v = egui::Visuals::dark();
    v.panel_fill = c::MAIN;
    // Scrolled content stops exactly at its area's edge; egui's default
    // 3 px margin let it show over header lines and boxes next to lists.
    v.clip_rect_margin = 0.0;
    v.window_fill = c::PANEL;
    v.window_stroke = stroke(1.0, c::LINE);
    v.window_corner_radius = 8.into();
    v.window_shadow = egui::Shadow {
        offset: [0, 20],
        blur: 60,
        spread: 0,
        color: Color32::from_black_alpha(128),
    };
    v.popup_shadow = egui::Shadow {
        offset: [0, 8],
        blur: 24,
        spread: 0,
        color: Color32::from_black_alpha(110),
    };
    v.menu_corner_radius = 6.into();
    v.extreme_bg_color = c::INPUT;
    v.faint_bg_color = c::PANEL;
    v.code_bg_color = c::CHROME;
    v.override_text_color = Some(c::TEXT);
    v.hyperlink_color = c::ACCENT;
    v.selection.bg_fill = tint(c::ACCENT, 70);
    v.selection.stroke = stroke(1.0, c::ACCENT);
    v.text_cursor.stroke = stroke(1.5, c::ACCENT);

    let w = &mut v.widgets;
    w.noninteractive.bg_stroke = stroke(1.0, c::LINE);
    w.noninteractive.bg_fill = c::PANEL;
    w.noninteractive.fg_stroke = stroke(1.0, c::TEXT);
    for (state, fill, border) in [
        (&mut w.inactive, c::INPUT, c::INPUT),
        (&mut w.hovered, c::INPUT, c::LINE_STRONG),
        (&mut w.active, c::INPUT, c::ACCENT),
        (&mut w.open, c::INPUT, c::LINE_STRONG),
    ] {
        state.bg_fill = fill;
        state.weak_bg_fill = fill;
        state.bg_stroke = stroke(1.0, border);
        state.corner_radius = 3.into();
        state.expansion = 0.0;
    }
    w.inactive.fg_stroke = stroke(1.0, c::TEXT);
    w.hovered.fg_stroke = stroke(1.0, c::TEXT);
    w.active.fg_stroke = stroke(1.0, c::TEXT);

    let s = &mut style.spacing;
    s.item_spacing = egui::vec2(8.0, 6.0);
    s.button_padding = egui::vec2(12.0, 6.0);
    s.interact_size = egui::vec2(24.0, 28.0);
    s.menu_margin = egui::Margin::same(6);
    s.window_margin = egui::Margin::same(0);
    s.scroll = egui::style::ScrollStyle::thin();

    use egui::TextStyle as T;
    style.text_styles = [
        (T::Small, font::sans(font::SMALL)),
        (T::Body, font::sans(font::BODY)),
        (T::Button, font::sans(font::BODY)),
        (T::Heading, font::strong(20.0)),
        (T::Monospace, font::mono(font::BODY)),
    ]
    .into();
    style.interaction.selectable_labels = false;
    // Funnel has one dark theme. Use it whatever the OS is set to: in Light
    // Mode egui would otherwise switch built-in widgets (text fields) to its
    // light style — white boxes inside the dark app.
    ctx.set_style_of(egui::Theme::Dark, style.clone());
    ctx.set_style_of(egui::Theme::Light, style);
    ctx.set_theme(egui::ThemePreference::Dark);
}

/// The bundled fonts (also embedded in PDF reports).
pub const PLEX: &[u8] = include_bytes!("../../assets/fonts/IBMPlexSans-Regular.ttf");
pub const PLEX_SEMIBOLD: &[u8] = include_bytes!("../../assets/fonts/IBMPlexSans-SemiBold.ttf");
pub const MONO: &[u8] = include_bytes!("../../assets/fonts/JetBrainsMono-Regular.ttf");
pub const MONO_SEMIBOLD: &[u8] = include_bytes!("../../assets/fonts/JetBrainsMono-SemiBold.ttf");

fn install_fonts(ctx: &egui::Context) {
    let mut fonts = FontDefinitions::default();
    let add = |fonts: &mut FontDefinitions, name: &str, bytes: &'static [u8]| {
        fonts
            .font_data
            .insert(name.to_owned(), Arc::new(FontData::from_static(bytes)));
    };
    add(&mut fonts, "plex", PLEX);
    add(&mut fonts, "plex-sb", PLEX_SEMIBOLD);
    add(&mut fonts, "jb", MONO);
    add(&mut fonts, "jb-sb", MONO_SEMIBOLD);

    let mut fallbacks: Vec<String> = Vec::new();
    for (name, path) in [
        ("sys-symbols", "/System/Library/Fonts/Apple Symbols.ttf"),
        ("sys-symbols", r"C:\Windows\Fonts\seguisym.ttf"),
        ("sys-symbols", "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf"),
    ] {
        if fallbacks.is_empty() {
            if let Ok(bytes) = std::fs::read(path) {
                fonts
                    .font_data
                    .insert(name.to_owned(), Arc::new(FontData::from_owned(bytes)));
                fallbacks.push(name.to_owned());
            }
        }
    }

    let defaults_prop = fonts
        .families
        .get(&FontFamily::Proportional)
        .cloned()
        .unwrap_or_default();
    let defaults_mono = fonts.families.get(&FontFamily::Monospace).cloned().unwrap_or_default();
    let chain = |first: &[&str], rest: &[String]| -> Vec<String> {
        first
            .iter()
            .map(|s| s.to_string())
            .chain(rest.iter().cloned())
            .chain(fallbacks.iter().cloned())
            .collect()
    };
    fonts
        .families
        .insert(FontFamily::Proportional, chain(&["plex", "jb"], &defaults_prop));
    fonts
        .families
        .insert(FontFamily::Monospace, chain(&["jb"], &defaults_mono));
    fonts.families.insert(
        FontFamily::Name(SANS_STRONG.into()),
        chain(&["plex-sb", "plex"], &defaults_prop),
    );
    fonts.families.insert(
        FontFamily::Name(MONO_STRONG.into()),
        chain(&["jb-sb", "jb"], &defaults_mono),
    );
    ctx.set_fonts(fonts);
}

pub use crate::platform::{delete_key, shortcut};
