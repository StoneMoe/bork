use crate::{icons::Icon, style::colors};
use eframe::egui::{self, Align2, Context, FontId, Sense, Ui, vec2};

pub(super) fn width(ctx: &Context, max: f32) -> f32 {
    (ctx.content_rect().width() - 44.).min(max)
}

pub(super) fn option(ui: &mut Ui, icon: Icon, label: &str, enabled: bool) -> bool {
    let p = colors(ui);
    let sense = if enabled {
        Sense::click()
    } else {
        Sense::hover()
    };
    let (row, r) = ui.allocate_exact_size(vec2(ui.available_width(), 42.), sense);
    r.widget_info(|| {
        egui::WidgetInfo::labeled(egui::Role::Button, enabled && ui.is_enabled(), label)
    });
    if enabled && (r.hovered() || r.has_focus()) {
        ui.painter()
            .rect_filled(row.shrink2(vec2(8., 1.)), 8, p.accent.gamma_multiply(0.09));
    }
    icon.paint(
        ui.painter(),
        row.left_center() + vec2(33., 0.),
        21.,
        if enabled { p.accent } else { p.faint },
    );
    ui.painter().text(
        row.left_center() + vec2(60., 0.),
        Align2::LEFT_CENTER,
        label,
        FontId::proportional(13.),
        if enabled { p.strong } else { p.muted },
    );
    enabled && r.on_hover_cursor(egui::CursorIcon::PointingHand).clicked()
}
