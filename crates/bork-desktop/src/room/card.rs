use crate::{
    icons::{Icon, accessible},
    style::{Text, bold, colors, palette, truncated},
};
use eframe::egui::{self, Align2, Context, FontId, Rect, Response, Sense, StrokeKind, Ui, vec2};

pub(super) fn width(ctx: &Context) -> f32 {
    (ctx.content_rect().width() - 44.).min(540.)
}

pub(super) fn frame(ctx: &Context) -> egui::Frame {
    let p = palette(&ctx.global_style().visuals);
    egui::Frame::NONE
        .fill(p.panel)
        .stroke(p.hairline(p.accent.gamma_multiply(0.25)))
        .corner_radius(11)
        .shadow(egui::epaint::Shadow {
            offset: [0, 8],
            blur: 24,
            spread: 0,
            color: p.shadow.gamma_multiply(0.22),
        })
}

pub(super) fn header(ui: &mut Ui, lang: Text, title: &str, hint: &str) {
    let p = colors(ui);
    ui.spacing_mut().item_spacing.y = 0.;
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 60.), Sense::hover());
    let at = rect.left_center() + vec2(16., 0.);
    ui.painter().text(
        at - vec2(0., 8.),
        Align2::LEFT_CENTER,
        title,
        bold(14.),
        p.strong,
    );
    let note = truncated(
        ui,
        hint,
        FontId::proportional(10.),
        p.muted,
        rect.width() - 76.,
    );
    ui.painter().galley(at + vec2(0., 5.), note, p.muted);
    ui.painter().hline(rect.x_range(), rect.bottom(), p.border);
    let close = Rect::from_center_size(rect.right_center() - vec2(28., 0.), vec2(36., 36.));
    let r = ui.interact(close, ui.scope_id().with("close"), Sense::click());
    accessible(ui, &r, lang.t("关闭", "Close"));
    if r.hovered() || r.has_focus() {
        ui.painter().rect_filled(close, 7, p.hover);
    }
    Icon::Close.paint(ui.painter(), close.center(), 18., p.muted);
    if r.clicked() {
        ui.close();
    }
}

pub(super) fn choice(
    ui: &mut Ui,
    width: f32,
    title: &str,
    detail: Option<&str>,
    action: &str,
) -> Response {
    let p = colors(ui);
    let height = if detail.is_some() { 50. } else { 44. };
    let (rect, r) = ui.allocate_exact_size(vec2(width, height), Sense::click());
    accessible(
        ui,
        &r,
        &format!("{title} {} {action}", detail.unwrap_or("")),
    );
    let hover = r.hovered() || r.has_focus();
    let border = if hover {
        p.accent.gamma_multiply(0.42)
    } else {
        p.border.color
    };
    ui.painter().rect(
        rect,
        8,
        if hover { p.hover } else { p.surface },
        p.hairline(border),
        StrokeKind::Inside,
    );
    let color = if detail.is_some() { p.accent } else { p.faint };
    let action_rect = ui.painter().text(
        rect.right_center() - vec2(11., 0.),
        Align2::RIGHT_CENTER,
        action,
        FontId::monospace(10.),
        color,
    );
    let available = action_rect.left() - rect.left() - 20.;
    let offset = if detail.is_some() { 8. } else { 0. };
    let name = truncated(ui, title, bold(11.), p.strong, available);
    let origin = rect.left_center() + vec2(11., 0.);
    let clipped = name.elided;
    ui.painter().galley(
        origin - vec2(0., offset + name.size().y * 0.5),
        name,
        p.strong,
    );
    if let Some(detail) = detail {
        let text = truncated(ui, detail, FontId::monospace(10.), p.faint, available);
        ui.painter().galley(origin + vec2(0., 2.), text, p.faint);
    }
    if clipped { r.on_hover_text(title) } else { r }
}
