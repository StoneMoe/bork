use super::{RoomView, members::slash};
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

const GAIN_POPUP_SIZE: egui::Vec2 = vec2(178., 46.);

pub(super) struct Gain {
    capture: bool,
    draft: u16,
}

impl App {
    pub(super) fn controls(&mut self, ui: &mut Ui, room: &RoomSnapshot) {
        let row = Rect::from_center_size(ui.max_rect().center(), vec2(216., 40.));
        let mut bar = ui.new_child(
            UiBuilder::new()
                .max_rect(row)
                .layout(Layout::left_to_right(Align::Center)),
        );
        bar.spacing_mut().item_spacing.x = 4.;
        #[cfg(not(windows))]
        {
            let _ = room;
            bar.add_space((row.width() - 84.) / 2.);
        }
        self.voice(&mut bar, true);
        self.voice(&mut bar, false);
        #[cfg(windows)]
        {
            let (divider, _) = bar.allocate_exact_size(vec2(8., 20.), Sense::hover());
            bar.painter()
                .vline(divider.center().x, divider.y_range(), colors(&bar).border);
            self.share_control(&mut bar, room);
        }
    }

    #[cfg(windows)]
    fn share_control(&mut self, ui: &mut Ui, room: &RoomSnapshot) {
        let lang = self.lang();
        let sharing = room.share.screen.is_some() || room.share.starting;
        let title = if sharing {
            lang.t("停止分享", "Stop sharing")
        } else {
            lang.t("分享屏幕", "Share screen")
        };
        let status = if room.share.starting {
            Some(lang.t("正在启动…", "Starting…"))
        } else if room.share.screen.is_some_and(|s| s.paused) {
            Some(lang.t("等待网络恢复", "Auto-paused"))
        } else {
            None
        };
        let hint = status.unwrap_or(if sharing {
            lang.t("正在分享画面", "Sharing now")
        } else {
            lang.t("选择窗口或屏幕", "Pick a source")
        });
        let r = share_button(ui, title, hint, status, sharing);
        if r.clicked() {
            if sharing {
                self.execute(Command::StopScreen);
            } else {
                self.room.picker = Some(super::picker::SourcePicker::open(ui.ctx()));
            }
        }
    }

    pub(crate) fn chat_toggle(&mut self, ui: &mut Ui, room: &RoomSnapshot) {
        let lang = self.lang();
        let p = colors(ui);
        let collapsed = self.room.view == RoomView::VideoOnly;
        let chat = &self.room.chat;
        // 打开聊天时由回到底部按钮显示未读，避免两个入口重复提醒。
        let unread = if collapsed { chat.unread(room) } else { 0 };
        let draft = unread == 0 && collapsed && chat.has_draft();
        let open = lang.t("展开聊天", "Open chat");
        let hint = if unread > 0 {
            format!("{open} · {unread} {}", lang.t("条未读消息", "unread"))
        } else if draft {
            format!("{open} · {}", lang.t("有未发送的草稿", "Unsent draft"))
        } else if collapsed {
            open.into()
        } else {
            lang.t("收起聊天", "Hide chat").into()
        };
        let icon = if collapsed {
            Icon::Chat
        } else {
            Icon::HideChat
        };
        let toggle = icon.button(ui, &hint);
        if unread > 0 {
            let count = ui
                .painter()
                .layout_no_wrap(unread.to_string(), bold(9.), p.bg);
            let width = (count.size().x + 6.).max(14.);
            let badge =
                Rect::from_min_size(toggle.rect.right_top() - vec2(width, 0.), vec2(width, 14.));
            ui.painter().rect_filled(badge, 7, p.accent);
            ui.painter()
                .galley(badge.center() - count.size() / 2., count, p.bg);
        } else if draft {
            ui.painter()
                .circle_filled(toggle.rect.right_top() + vec2(-7., 7.), 3., p.muted);
        }
        if toggle.clicked() {
            self.room.toggle_video_chat(ui.ctx());
        }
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
            r.on_hover_text(hint).on_disabled_hover_text(hint);
            return;
        }
        // 靠近窗口底部时，egui 会将提示放到按钮上方。给音量条留出空间。
        egui::Tooltip::for_enabled(&r)
            .gap(GAIN_POPUP_SIZE.y + 4.)
            .show(|ui| ui.label(hint));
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
        let popup = editor.popup(ui, r.rect, label);
        let slider = popup.inner;
        if slider.drag_stopped() || (slider.changed() && !slider.dragged()) {
            let mut audio = settings.clone();
            if capture {
                audio.capture_gain = editor.draft;
            } else {
                audio.playback_gain = editor.draft;
            }
            self.execute(Command::SetAudio(audio));
        }
        if !active && !popup.response.contains_pointer() && !slider.dragged() && !slider.has_focus()
        {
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

#[cfg(windows)]
fn share_button(
    ui: &mut Ui,
    title: &str,
    hint: &str,
    status: Option<&str>,
    sharing: bool,
) -> egui::Response {
    let p = colors(ui);
    let (rect, r) = ui.allocate_exact_size(vec2(ui.available_width(), 40.), Sense::click());
    accessible(ui, &r, &format!("{title} · {hint}"));
    let hover = r.hovered() || r.has_focus();
    let ink = if sharing {
        p.danger
    } else if hover {
        p.strong
    } else {
        p.text
    };
    if hover {
        ui.painter().rect_filled(rect, 8, ink.gamma_multiply(0.08));
    }
    let title = ui.painter().layout_no_wrap(title.into(), bold(12.), ink);
    let center = rect.center() - vec2(0., if status.is_some() { 7. } else { 0. });
    let icon = center - vec2((title.size().x + 6.) / 2., 0.);
    Icon::Share.paint(ui.painter(), icon, 20., ink);
    ui.painter()
        .galley(icon + vec2(16., -title.size().y / 2.), title, ink);
    if let Some(status) = status {
        ui.painter().text(
            rect.center() + vec2(0., 9.),
            Align2::CENTER_CENTER,
            status,
            FontId::proportional(10.),
            p.muted,
        );
    }
    r.on_hover_cursor(egui::CursorIcon::PointingHand)
        .on_hover_text(hint)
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
    let ink = if clipped || muted {
        p.danger
    } else if over {
        p.strong
    } else {
        p.text
    };
    if over {
        ui.painter().rect_filled(rect, 8, ink.gamma_multiply(0.08));
    }
    if clipped {
        ui.painter()
            .rect_stroke(rect, 8, p.hairline(p.danger), StrokeKind::Inside);
    }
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
}

impl Gain {
    fn popup(&mut self, ui: &Ui, button: Rect, label: &str) -> egui::InnerResponse<egui::Response> {
        // 浮层连同按钮上方的间隙一起接管鼠标，避免误触下方的成员或分享预览。
        let size = GAIN_POPUP_SIZE;
        let left = if self.capture {
            ui.max_rect().left()
        } else {
            ui.max_rect().right() - size.x
        };
        egui::Area::new(ui.make_persistent_id(("gain", self.capture)))
            .order(egui::Order::Foreground)
            .fixed_pos(egui::pos2(left, button.top() - size.y))
            .default_size(size)
            .show(ui.ctx(), |ui| {
                let (mut rect, _) = ui.allocate_exact_size(size, Sense::hover());
                rect.max.y -= 8.;
                gain_slider(ui, rect, label, &mut self.draft)
            })
    }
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
