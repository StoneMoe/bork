use super::{files::file_note, members::slash};
use crate::{
    app::App,
    icons::{Icon, accessible},
    settings::key_label,
    style::{bold, colors, pixel_stroke},
};
use bork_engine::{Command, RoomSnapshot};
use eframe::egui::{
    self, Align, Align2, FontId, Layout, Rect, Sense, StrokeKind, Ui, UiBuilder, vec2,
};

pub(super) struct Gain {
    capture: bool,
    draft: u16,
}

impl App {
    pub(super) fn controls(&mut self, ui: &mut Ui, room: &RoomSnapshot) {
        let lang = self.lang();
        let width = 136.5;
        ui.spacing_mut().item_spacing.x = 7.;
        #[cfg(windows)]
        {
            let sharing = room.share.screen.is_some() || room.share.starting;
            let (icon, title, note) = if sharing {
                (
                    Icon::Share,
                    lang.t("停止分享", "Stop sharing"),
                    if room.share.starting {
                        lang.t("正在启动…", "Starting…")
                    } else if room.share.screen.is_some_and(|s| s.paused) {
                        lang.t("等待网络恢复", "Auto-paused")
                    } else {
                        lang.t("正在分享画面", "Sharing now")
                    },
                )
            } else {
                (
                    Icon::Share,
                    lang.t("屏幕分享", "Share screen"),
                    lang.t("选择窗口或屏幕", "Pick a source"),
                )
            };
            if feature(ui, icon, title, note, sharing, width).clicked() {
                if sharing {
                    self.execute(Command::StopScreen);
                } else {
                    self.room.picker = Some(super::picker::SourcePicker::open(ui.ctx()));
                }
            }
        }
        let (note, has_incoming) = file_note(&room.transfers, lang);
        let file = feature(
            ui,
            Icon::File,
            lang.t("文件分享", "Files"),
            &note,
            has_incoming,
            width,
        );
        self.files(&file, room);
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            self.voice(ui, false);
            self.voice(ui, true);
        });
    }

    fn voice(&mut self, ui: &mut Ui, capture: bool) {
        let state = self.state.clone();
        let lang = self.lang();
        let settings = &state.settings;
        let ptt = capture && state.preferences.ptt;
        let (label, icon, muted, gain) = if capture {
            (
                lang.t("麦克风", "Microphone"),
                Icon::Mic,
                state.local.muted,
                settings.capture_gain,
            )
        } else {
            let muted = state.local.playback_muted;
            (
                lang.t("扬声器", "Speaker"),
                if muted { Icon::Silent } else { Icon::Speaker },
                muted,
                settings.playback_gain,
            )
        };
        let hint = if ptt {
            format!(
                "{}  {} · {}",
                lang.t("按住", "Hold"),
                key_label(&state.preferences.ptt_key),
                lang.t("点击切换到开放麦克风", "Click for open mic")
            )
        } else if muted {
            format!("{} · {}", label, lang.t("取消静音", "Unmute"))
        } else {
            format!("{} · {}", label, lang.t("静音", "Mute"))
        };
        let enabled = state.audio.running && (!capture || state.audio.capture);
        let unavailable = state.audio.running
            && if capture {
                !state.audio.capture
            } else {
                !state.audio.playback
            };
        let retry = !state.audio.running && state.audio.error.is_some();
        let hint = if unavailable && capture {
            lang.t(
                "麦克风不可用，恢复后将保持静音",
                "Microphone unavailable. It will stay muted when available again",
            )
        } else if retry {
            lang.t("启用音频设备", "Start audio devices")
        } else {
            &hint
        };
        let r = ui
            .add_enabled_ui(enabled || retry, |ui| {
                audio_button(
                    ui,
                    icon,
                    hint,
                    muted,
                    capture && state.audio.clipped,
                    capture.then_some(state.audio.capture_level),
                    ptt,
                )
            })
            .inner;
        if unavailable {
            let at = r.rect.right_bottom() - vec2(3., 3.);
            ui.painter().circle_filled(at, 5., colors(ui).bg);
            ui.painter().circle_filled(at, 3.5, colors(ui).warning);
        }
        if !enabled {
            if r.clicked() {
                self.execute(Command::AudioSession {
                    active: true,
                    capture_allowed: settings.allow_capture,
                });
            }
            r.on_disabled_hover_text(hint);
            return;
        }
        if r.clicked() {
            self.toggle(capture, muted);
        }
        let active = r.hovered() || r.has_focus();
        if active && self.room.gain.as_ref().is_none_or(|g| g.capture != capture) {
            self.room.gain = Some(Gain {
                capture,
                draft: gain,
            });
        }
        let Some(editor) = self.room.gain.as_mut().filter(|g| g.capture == capture) else {
            return;
        };
        let popup = Rect::from_min_size(r.rect.right_top() - vec2(178., 46.), vec2(178., 38.));
        let slider = gain_slider(ui, popup, label, &mut editor.draft);
        let mut corridor = popup;
        corridor.max.y = r.rect.top();
        let inside = ui.rect_contains_pointer(corridor);
        if slider.drag_stopped() || (slider.changed() && !slider.dragged()) {
            let mut audio = settings.clone();
            if capture {
                audio.capture_gain = editor.draft;
            } else {
                audio.playback_gain = editor.draft;
            }
            self.execute(Command::SetAudio(audio));
        }
        if !active && !inside && !slider.dragged() && !slider.has_focus() {
            self.room.gain = None;
            ui.ctx().request_repaint();
        }
    }

    fn toggle(&mut self, capture: bool, muted: bool) {
        let command = if !capture {
            Command::SetPlaybackMuted(!muted)
        } else if self.state.preferences.ptt {
            let mut prefs = self.state.preferences.clone();
            prefs.ptt = false;
            Command::SetPreferences(prefs)
        } else {
            Command::SetCaptureMuted(!muted)
        };
        self.execute(command);
    }
}

fn feature(
    ui: &mut Ui,
    icon: Icon,
    title: &str,
    note: &str,
    active: bool,
    width: f32,
) -> egui::Response {
    let p = colors(ui);
    let (rect, r) = ui.allocate_exact_size(vec2(width, 42.), Sense::click());
    accessible(ui, &r, &format!("{title}  {note}"));
    let hover = r.hovered() || r.has_focus();
    let (ink, stroke, fill) = match (active, icon, hover) {
        (true, Icon::Share, _) => (
            p.green,
            p.green.gamma_multiply(0.34),
            p.green.gamma_multiply(0.045),
        ),
        (true, _, _) => (
            p.warning,
            p.warning.gamma_multiply(0.50),
            p.contrast.gamma_multiply(0.025),
        ),
        (_, _, true) => (
            p.strong,
            p.accent.gamma_multiply(0.52),
            p.accent.gamma_multiply(0.045),
        ),
        _ => (
            p.text,
            p.contrast.gamma_multiply(0.11),
            p.contrast.gamma_multiply(0.025),
        ),
    };
    ui.painter()
        .rect(rect, 8, fill, p.hairline(stroke), StrokeKind::Inside);
    if active && matches!(icon, Icon::File) {
        ui.painter()
            .circle_filled(rect.right_top() + vec2(-9., 9.), 3., p.warning);
    }
    icon.paint(ui.painter(), rect.left_center() + vec2(19.5, 0.), 19., ink);
    let text = rect.left_center() + vec2(37., 0.);
    let painter = ui.painter().with_clip_rect(rect.shrink(5.));
    painter.text(
        text - vec2(0., 6.),
        Align2::LEFT_CENTER,
        title,
        bold(11.),
        ink,
    );
    let note = crate::style::truncated(
        ui,
        egui::RichText::new(note).variation("wght", 400.),
        FontId::monospace(9.),
        p.faint,
        rect.width() - 44.,
    );
    painter.galley(text + vec2(0., 7. - note.size().y / 2.), note, p.faint);
    r.on_hover_cursor(egui::CursorIcon::PointingHand)
}

fn audio_button(
    ui: &mut Ui,
    icon: Icon,
    hint: &str,
    muted: bool,
    clipped: bool,
    capture: Option<u8>,
    ptt: bool,
) -> egui::Response {
    let p = colors(ui);
    let (rect, r) = ui.allocate_exact_size(vec2(40., 40.), Sense::click());
    accessible(ui, &r, hint);
    let over = r.hovered() || r.has_focus();
    let (ink, border) = if clipped {
        (p.danger, p.danger)
    } else if muted {
        (
            p.danger,
            p.danger.gamma_multiply(if over { 0.52 } else { 0.34 }),
        )
    } else if over {
        (p.strong, p.accent.gamma_multiply(0.58))
    } else {
        (p.text, p.contrast.gamma_multiply(0.13))
    };
    let fill = if over {
        p.accent.gamma_multiply(0.06)
    } else {
        p.contrast.gamma_multiply(0.025)
    };
    ui.painter()
        .rect(rect, 10, fill, p.hairline(border), StrokeKind::Inside);
    icon.paint(ui.painter(), rect.center(), 22., ink);
    if muted {
        slash(ui, rect.center(), 22.);
    }
    if let Some(level) = capture {
        let meter = Rect::from_min_size(rect.left_bottom() + vec2(6., -5.), vec2(28., 2.));
        ui.painter()
            .rect_filled(meter, 1, p.contrast.gamma_multiply(0.1));
        if level > 0 && !muted {
            let t = 1. + (level as f32 / 100.).log10() / 3.;
            ui.painter().rect_filled(
                meter.split_left_right_at_fraction(t).0,
                1,
                if clipped { p.danger } else { p.accent },
            );
        }
    }
    if ptt {
        let badge = Rect::from_center_size(rect.right_top() + vec2(-5., 1.), vec2(20., 12.));
        ui.painter().rect_filled(badge, 4, p.hover);
        ui.painter().text(
            badge.center(),
            Align2::CENTER_CENTER,
            "PTT",
            FontId::monospace(7.),
            ink,
        );
    }
    r.on_hover_cursor(egui::CursorIcon::PointingHand)
        .on_hover_text(hint)
}

fn gain_slider(ui: &mut Ui, rect: Rect, label: &str, value: &mut u16) -> egui::Response {
    let p = colors(ui);
    ui.painter()
        .add(ui.visuals().popup_shadow.as_shape(rect, 8));
    ui.painter().rect(
        rect,
        8,
        p.panel,
        p.hairline(p.accent.gamma_multiply(0.22)),
        StrokeKind::Inside,
    );
    let mut line = ui.new_child(
        UiBuilder::new()
            .id_salt(label)
            .max_rect(rect.shrink(11.))
            .layout(Layout::left_to_right(Align::Center)),
    );
    line.spacing_mut().slider_width = 110.;
    line.spacing_mut().interact_size.y = 16.;
    // egui 的轨道和常态滑块共用底色。单独绘制轨道，先在滑块下层占位，再按交互状态填色。
    line.spacing_mut().slider_rail_height = 0.;
    let rail_index = ui.painter().add(egui::Shape::Noop);
    let widgets = &mut line.visuals_mut().widgets;
    widgets.inactive.bg_fill = p.accent;
    widgets.inactive.fg_stroke = pixel_stroke(ui.painter(), 2., p.hover);
    widgets.hovered = widgets.inactive;
    widgets.hovered.bg_fill = p.emphasized;
    widgets.active = widgets.hovered;
    let r = line.add(
        egui::Slider::new(value, 0..=200)
            .handle_shape(egui::style::HandleShape::Circle)
            .show_value(false)
            .step_by(5.),
    );
    r.widget_info(|| egui::WidgetInfo::slider(true, *value as f64, label));
    let fill = if r.hovered() || r.has_focus() || r.dragged() {
        p.accent.gamma_multiply(0.28)
    } else {
        p.contrast.gamma_multiply(0.14)
    };
    let rail = Rect::from_center_size(r.rect.center(), vec2(r.rect.width(), 4.));
    ui.painter()
        .set(rail_index, egui::Shape::rect_filled(rail, 2, fill));
    ui.painter().text(
        rect.right_center() - vec2(11., 0.),
        Align2::RIGHT_CENTER,
        format!("{value}%"),
        FontId::monospace(10.),
        p.muted,
    );
    r
}
