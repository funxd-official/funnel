//! Support Funnel: the QRIS code to scan with a bank or e-wallet app.
//! Nothing is paid in Funnel; the dialog only shows the code.

use crate::actions::Action;
use crate::ui::kit::{primary_button, secondary_button};
use crate::ui::theme::{c, font, stroke};
use egui::{vec2, Frame, Margin, RichText, Ui};

/// The QRIS print as issued: its logo, merchant name and NMID stay on it.
pub const QRIS: &[u8] = include_bytes!("../../../assets/brand/qris.jpg");
/// What the payer's app shows for this code.
const MERCHANT: &str = "FUN MARKET";
const NMID: &str = "ID1025457278287";
const QR_WIDTH: f32 = 264.0;

pub fn show(ctx: &egui::Context, out: &mut Vec<Action>) -> bool {
    let mut done = false;
    let close = super::modal(ctx, "donate", 660.0, "Support Funnel", None, |ui| {
        Frame::new()
            .inner_margin(Margin {
                left: 20,
                right: 20,
                top: 4,
                bottom: 18,
            })
            .show(ui, |ui| {
                ui.horizontal_top(|ui| {
                    ui.spacing_mut().item_spacing.x = 24.0;
                    if let Some(qr) = texture(ctx) {
                        let size = vec2(QR_WIDTH, QR_WIDTH / qr.aspect_ratio());
                        ui.add(egui::Image::new(&qr).fit_to_exact_size(size).corner_radius(6));
                    }
                    ui.vertical(how_to);
                });
            });
        super::footer(
            ui,
            |_| {},
            |ui| {
                if primary_button(ui, "Done").clicked() {
                    done = true;
                }
                if secondary_button(ui, "Save QR image…").clicked() {
                    out.push(Action::SaveDonateQr);
                }
            },
        );
    });
    close || done
}

fn how_to(ui: &mut Ui) {
    ui.spacing_mut().item_spacing.y = 14.0;
    let text = |ui: &mut Ui, s: &str, size: f32, color| {
        ui.add(egui::Label::new(RichText::new(s).font(font::sans(size)).color(color)).wrap());
    };
    text(
        ui,
        "Funnel is free. If it saves you time, you can support its development with any amount.",
        12.5,
        c::SOFT,
    );
    ui.vertical(|ui| {
        ui.spacing_mut().item_spacing.y = 6.0;
        for step in [
            "1.  Open your bank or e-wallet app",
            "2.  Scan this QRIS code",
            "3.  Enter any amount and confirm",
        ] {
            text(ui, step, 13.0, c::TEXT);
        }
    });
    Frame::new()
        .stroke(stroke(1.0, c::LINE))
        .corner_radius(6)
        .inner_margin(Margin::same(12))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            egui::Grid::new("donate_to")
                .num_columns(2)
                .spacing([16.0, 6.0])
                .show(ui, |ui| {
                    ui.label(RichText::new("Paid to").font(font::sans(12.5)).color(c::MUTED));
                    ui.label(RichText::new(MERCHANT).font(font::strong(12.5)).color(c::TEXT));
                    ui.end_row();
                    ui.label(RichText::new("NMID").font(font::sans(12.5)).color(c::MUTED));
                    ui.label(RichText::new(NMID).font(font::mono(12.0)).color(c::TEXT));
                    ui.end_row();
                });
        });
    text(
        ui,
        &format!(
            "Check that your app shows {MERCHANT} before you pay. The payment happens in your app; Funnel never sees it."
        ),
        font::SMALL,
        c::MUTED,
    );
}

/// The code at the size it is shown, decoded once: a phone reads a code that
/// was scaled down well, not one the GPU squeezed.
fn texture(ctx: &egui::Context) -> Option<egui::TextureHandle> {
    // Per width: moved to a sharper screen, it is scaled again.
    let width = (QR_WIDTH * ctx.pixels_per_point()).round() as u32;
    let id = egui::Id::new(("donate_qris", width));
    if let Some(t) = ctx.data(|d| d.get_temp::<egui::TextureHandle>(id)) {
        return Some(t);
    }
    let texture = ctx.load_texture("donate_qris", scaled(width)?, egui::TextureOptions::LINEAR);
    ctx.data_mut(|d| d.insert_temp(id, texture.clone()));
    Some(texture)
}

fn scaled(width: u32) -> Option<egui::ColorImage> {
    let rgba = image::load_from_memory(QRIS)
        .ok()?
        .thumbnail(width, u32::MAX)
        .to_rgba8();
    Some(egui::ColorImage::from_rgba_unmultiplied(
        [rgba.width() as usize, rgba.height() as usize],
        rgba.as_raw(),
    ))
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_qr_image_ships_and_decodes() {
        let image = super::scaled(528).expect("assets/brand/qris.jpg decodes");
        assert_eq!(image.size[0], 528);
        assert!(image.size[1] > image.size[0], "the print is taller than wide");
    }
}
