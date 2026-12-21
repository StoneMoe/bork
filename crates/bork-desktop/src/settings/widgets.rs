use crate::{
    icons::{Icon, accessible},
    style::{Text, bold, colors, truncated},
};
use bork_engine::{AudioDevice, Theme};
use eframe::egui::text::LayoutJob;
use eframe::egui::{
    self, Align, Align2, FontId, Layout, Rect, Response, Sense, StrokeKind, TextFormat, Ui, vec2,
};

pub(super) struct DeviceHeader {
    icon: Icon,
    warning: Option<&'static str>,
}

pub fn device(
    ui: &mut Ui,
    icon: Icon,
    options: &[AudioDevice],
    selected: &mut AudioDevice,
    scanned: bool,
    unavailable: bool,
    lang: Text,
) {
    let label = if icon == Icon::Mic {
        lang.t("麦克风", "Microphone")
    } else {
        lang.t("扬声器", "Speaker")
    };
    let system = lang.t("系统默认", "System default");
    let current = options.iter().position(|device| selected.matches(device));
    let missing = !selected.is_empty() && current.is_none();
    let warning = match (scanned, missing || options.is_empty(), unavailable) {
        (true, true, _) => Some(lang.t("未检测到设备", "Not detected")),
        (true, false, true) => Some(lang.t("启动失败", "Could not start")),
        (false, _, true) => Some(lang.t("设备不可用", "Device unavailable")),
        _ => None,
    };
    // 下拉列表用本次扫描的索引，确认选择时把设备身份一起交给引擎。
    let mut entries = vec![(0, system)];
    entries.extend(options.iter().enumerate().map(|(i, d)| (i + 1, d.name())));
    let missing_label;
    if missing {
        missing_label = format!("{} ({})", selected.name(), lang.t("未连接", "Disconnected"));
        entries.push((entries.len(), &missing_label));
    }
    let initial = current.map_or(if missing { entries.len() - 1 } else { 0 }, |i| i + 1);
    let mut index = initial;
    select(
        ui,
        label,
        &mut index,
        &entries,
        Some(DeviceHeader { icon, warning }),
    );
    if index != initial {
        *selected = if index == 0 {
            AudioDevice::default()
        } else {
            options[index - 1].clone()
        };
    }
}

fn device_header(ui: &Ui, rect: Rect, label: &str, header: &DeviceHeader) {
    let p = colors(ui);
    let ink = if header.warning.is_some() {
        p.warning
    } else {
        p.soft
    };
    let painter = ui.painter();
    header
        .icon
        .paint(painter, rect.left_center() + vec2(22., 0.), 19., ink);
    let top = rect.left_top() + vec2(43., 14.);
    painter.text(
        top,
        Align2::LEFT_CENTER,
        label,
        FontId::proportional(11.),
        p.muted,
    );
    if let Some(warning) = header.warning {
        let text = painter.text(
            egui::pos2(rect.right() - 36., top.y),
            Align2::RIGHT_CENTER,
            warning,
            FontId::proportional(11.),
            p.warning,
        );
        painter.circle_filled(text.left_center() - vec2(7., 0.), 2.5, p.warning);
    }
}

pub fn select<T: Clone + PartialEq>(
    ui: &mut Ui,
    label: &str,
    value: &mut T,
    items: &[(T, &str)],
    device: Option<DeviceHeader>,
) {
    let name = items
        .iter()
        .find(|(key, _)| key == value)
        .map_or("", |(_, name)| *name);
    let p = colors(ui);
    let warning = device.as_ref().and_then(|d| d.warning);
    let height = if device.is_some() { 48. } else { 38. };
    let (rect, r) = ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::click());
    r.widget_info(|| {
        let title = match warning {
            Some(message) => format!("{label} {name} · {message}"),
            None => format!("{label} {name}"),
        };
        egui::WidgetInfo::labeled(egui::Role::ComboBox, true, title)
    });
    let r = r.on_hover_cursor(egui::CursorIcon::PointingHand);
    let popup = egui::Popup::from_toggle_button_response(&r);
    let over = r.hovered() || r.has_focus() || popup.is_open();
    let (fill, stroke) = if over {
        (p.hover, p.accent.gamma_multiply(0.48))
    } else if warning.is_some() {
        (p.surface, p.warning.gamma_multiply(0.42))
    } else {
        (p.surface, p.contrast.gamma_multiply(0.1))
    };
    ui.painter()
        .rect(rect, 7, fill, p.hairline(stroke), StrokeKind::Inside);
    let start = if let Some(header) = device {
        device_header(ui, rect, label, &header);
        rect.left_center() + vec2(43., 8.)
    } else {
        rect.left_center() + vec2(11., 0.)
    };
    let width = rect.right() - start.x - 34.;
    let text = truncated(ui, name, FontId::proportional(12.), p.text, width);
    if text.elided && !popup.is_open() {
        r.clone().on_hover_text(name);
    }
    ui.painter()
        .galley(start - vec2(0., text.size().y / 2.), text, p.text);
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
                    option_colors(ui);
                    for (key, name) in items {
                        let selected = value == key;
                        let mut option = egui::Button::selectable(selected, *name)
                            .corner_radius(5)
                            .stroke(egui::Stroke::NONE);
                        if selected {
                            option = option.right_text(egui::RichText::new("✓").color(p.accent));
                        }
                        if ui.add(option).clicked() {
                            *value = key.clone();
                            r.request_focus();
                            ui.close();
                        }
                    }
                });
            });
    });
}

fn option_colors(ui: &mut Ui) {
    let p = colors(ui);
    let highlight = p.accent.gamma_multiply(0.10);
    // egui 默认让选中项沿用文本选区配色。这里只调整下拉列表，保留输入框的选区对比度。
    let v = ui.visuals_mut();
    v.selection.bg_fill = highlight;
    v.selection.stroke.color = p.strong;
    v.widgets.inactive.fg_stroke.color = p.muted;
    for state in [&mut v.widgets.hovered, &mut v.widgets.active] {
        state.weak_bg_fill = highlight;
        state.fg_stroke.color = p.strong;
    }
}

pub fn nickname(ui: &mut Ui, name: &mut String, lang: Text) -> Response {
    let p = colors(ui);
    let id = ui.make_persistent_id("nickname");
    let focused = ui.memory(|m| m.has_focus(id));
    ui.colored_label(
        if focused { p.soft } else { p.muted },
        lang.t("昵称", "Nickname"),
    );
    ui.add_space(8.);
    ui.scope(|ui| {
        let v = ui.visuals_mut();
        v.widgets.inactive.bg_stroke = p.hairline(p.contrast.gamma_multiply(0.10));
        v.widgets.hovered.bg_stroke = p.hairline(p.accent.gamma_multiply(0.34));
        v.selection.stroke = p.hairline(p.accent.gamma_multiply(0.62));
        ui.add(
            egui::TextEdit::singleline(name)
                .id(id)
                .background_color(if focused { p.hover } else { p.surface })
                .char_limit(32)
                .desired_width(f32::INFINITY)
                .min_size(vec2(0., 38.))
                .align(Align2::LEFT_CENTER)
                .margin(egui::Margin::symmetric(10, 4))
                .font(FontId::proportional(12.))
                .hint_text(lang.t("未设置", "Not set")),
        )
    })
    .inner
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
    let mut heading = TextFormat::simple(bold(12.), p.text);
    heading.coords.push("wght", 600.);
    heading.line_height = Some(16.);
    let title = ui
        .painter()
        .layout_job(LayoutJob::single_section(title.into(), heading));
    let mut body = TextFormat::simple(FontId::proportional(12.), p.muted);
    body.line_height = Some(18.);
    let mut note = LayoutJob::single_section(description.into(), body);
    note.wrap.max_width = width - 106. - indent;
    let note = ui.painter().layout_job(note);
    let note_offset = title.size().y + 5.;
    let h = 8. + note_offset + note.size().y + 8.;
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
    ui.painter().galley(start, title, p.text);
    ui.painter()
        .galley(start + vec2(0., note_offset), note, p.muted);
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
