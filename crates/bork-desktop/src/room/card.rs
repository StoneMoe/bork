use crate::style::colors;
use eframe::egui::{self, Color32, Context, RichText, Ui, vec2};

pub(super) fn width(ctx: &Context, max: f32) -> f32 {
    (ctx.content_rect().width() - 44.).min(max)
}

pub(super) fn action(ui: &mut Ui, label: &str, primary: bool) -> egui::Response {
    let p = colors(ui);
    let ink = match (primary, ui.visuals().dark_mode) {
        (true, true) => p.bg,
        (true, false) => Color32::WHITE,
        (false, _) => p.text,
    };
    let (fill, hover) = if primary {
        (p.accent, p.emphasized)
    } else {
        (
            p.contrast.gamma_multiply(0.05),
            p.accent.gamma_multiply(0.14),
        )
    };
    ui.scope(|ui| {
        let widgets = &mut ui.visuals_mut().widgets;
        widgets.inactive.weak_bg_fill = fill;
        widgets.hovered.weak_bg_fill = hover;
        widgets.active.weak_bg_fill = hover;
        ui.add(
            egui::Button::new(RichText::new(label).size(12.).color(ink))
                .stroke(egui::Stroke::NONE)
                .min_size(vec2(56., 29.)),
        )
        .on_hover_cursor(egui::CursorIcon::PointingHand)
    })
    .inner
}
