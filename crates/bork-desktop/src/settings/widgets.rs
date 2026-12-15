use crate::{
    icons::{Icon, accessible},
    style::{Text, bold, colors, truncated},
};
use bork_engine::Theme;
use eframe::egui::{
    self, Align, Align2, FontId, Layout, Rect, Response, Sense, StrokeKind, Ui, vec2,
};

pub fn device(
    ui: &mut Ui,
    icon: Icon,
    label: &str,
    options: &[String],
    selected: &mut String,
    lang: Text,
) {
    let system = lang.t("系统默认", "System default");
    ui.add_space(14.);
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 10.;
        let (rect, _) = ui.allocate_exact_size(vec2(20., 38.), Sense::hover());
        icon.paint(ui.painter(), rect.center(), 18., colors(ui).muted);
        let mut entries = vec![(String::new(), system)];
        entries.extend(options.iter().map(|s| (s.clone(), s.as_str())));
        if !selected.is_empty() && !options.contains(selected) {
            entries.push((selected.clone(), lang.t("设备不可用", "Device unavailable")));
        }
        select(ui, label, selected, &entries);
    });
}

pub fn select<T: Clone + PartialEq>(ui: &mut Ui, label: &str, value: &mut T, items: &[(T, &str)]) {
    let name = items
        .iter()
        .find(|(key, _)| key == value)
        .map_or("", |(_, name)| *name);
    let p = colors(ui);
    let (rect, r) = ui.allocate_exact_size(vec2(ui.available_width(), 38.), Sense::click());
    r.widget_info(|| {
        egui::WidgetInfo::labeled(egui::Role::ComboBox, true, format!("{label} {name}"))
    });
    let r = r.on_hover_cursor(egui::CursorIcon::PointingHand);
    let popup = egui::Popup::from_toggle_button_response(&r);
    let over = r.hovered() || r.has_focus() || popup.is_open();
    let (fill, stroke) = if over {
        (p.hover, p.accent.gamma_multiply(0.48))
    } else {
        (p.surface, p.contrast.gamma_multiply(0.1))
    };
    ui.painter()
        .rect(rect, 7, fill, p.hairline(stroke), StrokeKind::Inside);
    let text = truncated(
        ui,
        name,
        FontId::proportional(12.),
        p.text,
        rect.width() - 44.,
    );
    ui.painter().galley(
        rect.left_center() + vec2(11., -text.size().y / 2.),
        text,
        p.text,
    );
    let at = rect.right_center() - vec2(17., 0.);
    let dy = if popup.is_open() { -2. } else { 2. };
    ui.painter().line(
        vec![
            at + vec2(-5., -dy),
            at + vec2(0., dy + dy.signum()),
            at + vec2(5., -dy),
        ],
        (1.2, p.muted),
    );
    let frame = egui::Frame::popup(ui.style())
        .corner_radius(7)
        .inner_margin(4)
        .stroke(p.hairline(p.accent.gamma_multiply(0.24)));
    popup.gap(5.).frame(frame).width(rect.width()).show(|ui| {
        ui.set_width(rect.width() - 10.);
        ui.spacing_mut().item_spacing.y = 0.;
        ui.spacing_mut().interact_size.y = 34.;
        egui::ScrollArea::vertical()
            .max_height(230.)
            .show(ui, |ui| {
                ui.with_layout(Layout::top_down_justified(Align::Min), |ui| {
                    for (key, name) in items {
                        if ui.selectable_label(value == key, *name).clicked() {
                            *value = key.clone();
                            r.request_focus();
                            ui.close();
                        }
                    }
                });
            });
    });
}

pub fn themes(ui: &mut Ui, value: &mut Theme, lang: Text) {
    let p = colors(ui);
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 38.), Sense::hover());
    ui.painter().rect(
        rect,
        7,
        p.surface,
        p.hairline(p.contrast.gamma_multiply(0.10)),
        StrokeKind::Inside,
    );
    for (i, (theme, label)) in [
        (Theme::System, lang.t("跟随系统", "System")),
        (Theme::Dark, lang.t("深黑", "Dark")),
        (Theme::Light, lang.t("浅灰", "Light")),
    ]
    .into_iter()
    .enumerate()
    {
        let width = rect.width() / 3.;
        let part = Rect::from_min_size(rect.min + vec2(i as f32 * width, 0.), vec2(width, 38.));
        let r = ui
            .interact(part, ui.scope_id().with(("theme", i)), Sense::click())
            .on_hover_cursor(egui::CursorIcon::PointingHand);
        let selected = theme == *value;
        r.widget_info(|| {
            egui::WidgetInfo::selected(egui::Role::RadioButton, true, selected, label)
        });
        if i > 0 {
            ui.painter().vline(
                part.left(),
                part.y_range(),
                p.hairline(p.contrast.gamma_multiply(0.1)),
            );
        }
        if selected || r.hovered() || r.has_focus() {
            ui.painter().with_clip_rect(part).rect_filled(
                rect,
                7,
                p.accent.gamma_multiply(if selected { 0.12 } else { 0.06 }),
            );
        }
        let ink = if selected { p.emphasized } else { p.muted };
        ui.painter().text(
            part.center(),
            Align2::CENTER_CENTER,
            label,
            FontId::proportional(12.),
            ink,
        );
        if r.has_focus() {
            ui.painter()
                .rect_stroke(part.shrink(2.), 5, p.hairline(p.accent), StrokeKind::Inside);
        }
        if r.clicked() {
            *value = theme;
        }
    }
}

fn option_row(ui: &mut Ui, title: &str, description: &str, first: bool, indent: f32) -> Response {
    let p = colors(ui);
    let width = ui.available_width();
    let note = ui.painter().layout(
        description.into(),
        FontId::proportional(12.),
        p.muted,
        width - 106. - indent,
    );
    let h = (note.size().y + 37.).max(55.);
    let (rect, r) = ui.allocate_exact_size(vec2(width, h), Sense::click());
    let row = rect.expand2(vec2(8., 0.));
    if !first {
        ui.painter().hline(
            row.x_range(),
            row.top() + 0.5,
            p.hairline(p.contrast.gamma_multiply(0.055)),
        );
    }
    if r.hovered() || r.has_focus() {
        ui.painter()
            .rect_filled(row, 7, p.accent.gamma_multiply(0.035));
    }
    let start = rect.left_top() + vec2(indent, 8.);
    ui.painter()
        .text(start, Align2::LEFT_TOP, title, bold(12.), p.text);
    ui.painter().galley(start + vec2(0., 21.), note, p.muted);
    r.on_hover_cursor(egui::CursorIcon::PointingHand)
}

fn button_area(r: &Response) -> Rect {
    Rect::from_center_size(r.rect.right_center() - vec2(44., 0.), vec2(88., 38.))
}

pub fn toggle(ui: &mut Ui, title: &str, description: &str, value: &mut bool, first: bool) {
    let p = colors(ui);
    let r = option_row(ui, title, description, first, 0.);
    if r.clicked() {
        *value = !*value;
    }
    r.widget_info(|| egui::WidgetInfo::selected(egui::Role::CheckBox, true, *value, title));
    let over = r.hovered() || r.has_focus();
    let (fill, stroke, icon, ink) = if *value {
        let accent = if over { p.emphasized } else { p.accent };
        let ink = if ui.visuals().dark_mode {
            egui::Color32::from_rgb(23, 27, 42)
        } else {
            egui::Color32::WHITE
        };
        (accent, accent, Icon::Check, ink)
    } else {
        let border = if over {
            p.accent.gamma_multiply(0.62)
        } else {
            p.contrast.gamma_multiply(0.18)
        };
        (
            if over { p.hover } else { p.surface },
            border,
            Icon::Cross,
            p.muted,
        )
    };
    let rect = button_area(&r);
    ui.painter()
        .rect(rect, 6, fill, p.hairline(stroke), StrokeKind::Inside);
    icon.paint(
        ui.painter(),
        rect.center(),
        if *value { 20. } else { 22. },
        ink,
    );
    if r.has_focus() {
        ui.painter().rect_stroke(
            rect.expand(2.),
            7,
            p.hairline(p.emphasized),
            StrokeKind::Outside,
        );
    }
}

pub fn key_button(ui: &mut Ui, key: &str, capturing: &mut bool, lang: Text) {
    let p = colors(ui);
    let title = lang.t("说话键", "Talk key");
    let r = option_row(
        ui,
        title,
        lang.t(
            "为按键说话设置一个快捷键",
            "Choose a key to hold while speaking",
        ),
        false,
        16.,
    );
    accessible(ui, &r, &format!("{title} {key}"));
    if r.clicked() {
        *capturing = true;
        r.request_focus();
    }
    if r.lost_focus() {
        *capturing = false;
    }
    let label = if *capturing {
        lang.t("请按键…", "Press a key…")
    } else {
        key
    };
    let rect = button_area(&r);
    let alpha = if r.hovered() || r.has_focus() {
        0.52
    } else {
        0.25
    };
    ui.painter().rect(
        rect,
        6,
        p.accent.gamma_multiply(0.06),
        p.hairline(p.accent.gamma_multiply(alpha)),
        StrokeKind::Inside,
    );
    ui.painter().text(
        rect.center(),
        Align2::CENTER_CENTER,
        label,
        FontId::monospace(11.),
        p.soft,
    );
}
