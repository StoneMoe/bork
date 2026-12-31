use super::App;
use crate::{
    icons::Icon,
    style::{Text, bold, colors, popup_frame},
};
use bork_engine::{AudioStatus, PttError};
use eframe::egui::{self, Rect, RichText, Ui, UiBuilder, vec2};

#[derive(Clone, PartialEq, Eq)]
pub(super) struct Warning {
    tunnel: bool,
    icon: Icon,
    title: String,
    detail: String,
}

impl Warning {
    fn new(icon: Icon, title: impl Into<String>, detail: impl Into<String>) -> Self {
        Self {
            tunnel: false,
            icon,
            title: title.into(),
            detail: detail.into(),
        }
    }

    fn audio(lang: Text, audio: &AudioStatus) -> Option<Self> {
        let error = audio.error.as_ref()?;
        let (icon, title, detail) = match (audio.running, audio.capture, audio.playback) {
            (true, true, false) => (
                Icon::Speaker,
                lang.t("所选扬声器不可用", "Selected speaker unavailable"),
                lang.t("仍可发言", "You can still talk"),
            ),
            (true, false, false) => (
                Icon::Speaker,
                lang.t("麦克风和扬声器不可用", "Microphone and speaker unavailable"),
                lang.t(
                    "麦克风恢复后将保持静音",
                    "Your mic will stay muted when available again",
                ),
            ),
            (true, false, true) => (
                Icon::Mic,
                lang.t("麦克风不可用", "Microphone unavailable"),
                lang.t(
                    "仍可收听。麦克风恢复后将保持静音",
                    "You can still listen. Your mic will stay muted when available again",
                ),
            ),
            _ => (
                Icon::Speaker,
                lang.t(
                    "音频异常，请检查设备",
                    "Audio unavailable. Check your devices",
                ),
                error.as_str(),
            ),
        };
        Some(Self::new(icon, title, detail))
    }

    fn ptt(lang: Text, error: PttError) -> Self {
        let (title, detail) = match error {
            PttError::InvalidKey => (
                lang.t("按键说话快捷键无效", "Invalid push-to-talk key"),
                lang.t("请换一个按键", "Choose a different key"),
            ),
            PttError::InputMonitoring => (
                lang.t("按键说话需要权限", "Push to talk needs permission"),
                lang.t(
                    "请在系统设置的输入监控中允许 Bork",
                    "Allow Bork in System Settings › Privacy & Security › Input Monitoring",
                ),
            ),
            PttError::Unavailable => (
                lang.t("全局按键说话不可用", "Global push to talk unavailable"),
                lang.t(
                    "请检查桌面快捷键权限",
                    "Check permission to use global shortcuts",
                ),
            ),
            PttError::Disconnected => (
                lang.t("按键说话已断开", "Push to talk disconnected"),
                lang.t("麦克风已静音", "Your microphone is muted"),
            ),
        };
        Self::new(Icon::Keyboard, title, detail)
    }

    fn row(&self, ui: &mut Ui, lang: Text) -> bool {
        let p = colors(ui);
        let row = egui::Frame::NONE
            .inner_margin(egui::Margin {
                left: 55,
                right: 48,
                top: 12,
                bottom: 12,
            })
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.spacing_mut().item_spacing.y = 3.;
                ui.add(
                    egui::Label::new(RichText::new(&self.title).font(bold(12.)).color(p.strong))
                        .wrap(),
                );
                if !self.detail.is_empty() {
                    ui.add(
                        egui::Label::new(RichText::new(&self.detail).size(11.).color(p.muted))
                            .wrap(),
                    );
                }
            })
            .response
            .rect;
        let center = row.left_center() + vec2(29., 0.);
        ui.painter().rect_filled(
            Rect::from_center_size(center, vec2(30., 30.)),
            9,
            p.warning.gamma_multiply(0.1),
        );
        self.icon.paint(ui.painter(), center, 17., p.warning);
        let close = Rect::from_center_size(row.right_center() - vec2(24., 0.), vec2(28., 28.));
        let mut actions = ui.new_child(UiBuilder::new().max_rect(close));
        Icon::Close
            .sized(
                &mut actions,
                lang.t("忽略此条", "Dismiss"),
                p.muted,
                28.,
                16.,
            )
            .clicked()
    }
}

impl App {
    pub fn warn(&mut self, text: impl Into<String>) {
        let message = Warning::new(Icon::Warning, text, "");
        if !self.notices.contains(&message) {
            if self.notices.len() >= 8 {
                self.notices.remove(0);
            }
            self.notices.push(message);
        }
    }

    fn ongoing_warnings(&self) -> Vec<Warning> {
        let lang = self.lang();
        let state = &self.state;
        let share = state.room.as_ref().map(|r| &r.share);
        [
            state.network_error.as_ref().map(|e| {
                Warning::new(
                    Icon::Warning,
                    lang.t("网络连接已断开", "Network connection lost"),
                    e,
                )
            }),
            state
                .room
                .as_ref()
                .filter(|room| room.via_tunnel && !self.room.tunnel_dismissed)
                .map(|_| {
                    let mut warning = Warning::new(
                        Icon::Warning,
                        lang.t("入房时检测到公网隧道", "Tunnel detected when joining"),
                        lang.t(
                            "VPN 或代理可能影响直连、增加延迟。可将 Bork 设为直连。",
                            "A VPN or proxy can block direct connections or add delay. Try excluding Bork.",
                        ),
                    );
                    warning.tunnel = true;
                    warning
                }),
            state.ptt_error.map(|e| Warning::ptt(lang, e)),
            Warning::audio(lang, &state.audio),
            share.and_then(|s| s.video_error.as_ref()).map(|e| {
                Warning::new(
                    Icon::Share,
                    lang.t("无法共享画面", "Could not share the screen"),
                    e,
                )
            }),
            share.and_then(|s| s.audio_error.as_ref()).map(|e| {
                Warning::new(
                    Icon::Speaker,
                    lang.t("无法共享系统声音", "Could not share system audio"),
                    e,
                )
            }),
        ]
        .into_iter()
        .flatten()
        .collect()
    }

    pub(super) fn warnings(&mut self, ui: &mut Ui) {
        let mut ongoing = self.ongoing_warnings();
        // 持续故障恢复后清除忽略记录，下次发生时重新提示。
        self.dismissed.retain(|msg| ongoing.contains(msg));
        ongoing.retain(|msg| !self.dismissed.contains(msg));
        if ongoing.is_empty() && self.notices.is_empty() {
            return;
        }

        let lang = self.lang();
        let label = lang.t("需要关注", "Notifications");
        let r = Icon::Warning.tinted(ui, label, colors(ui).danger);
        egui::Popup::from_toggle_button_response(&r)
            .align(egui::RectAlign::BOTTOM_END)
            .gap(7.)
            .frame(popup_frame(ui.ctx()))
            .accessible_name(label)
            .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
            .show(|ui| {
                let count = ongoing.len() + self.notices.len();
                let messages = ongoing.iter().chain(&self.notices);
                if let Some(msg) = list(ui, lang, messages, r.clicked()) {
                    if msg.tunnel {
                        self.room.tunnel_dismissed = true;
                    } else if ongoing.contains(&msg) {
                        self.dismissed.push(msg);
                    } else {
                        self.notices.retain(|n| n != &msg);
                    }
                    if count == 1 {
                        ui.close();
                    }
                }
            });
    }
}

fn list<'a>(
    ui: &mut Ui,
    lang: Text,
    messages: impl Iterator<Item = &'a Warning>,
    opened: bool,
) -> Option<Warning> {
    let p = colors(ui);
    ui.set_width(338.);
    ui.spacing_mut().item_spacing.y = 0.;
    ui.spacing_mut().scroll.dormant_handle_opacity = 0.28;
    let mut list = egui::ScrollArea::vertical()
        .max_height((ui.ctx().content_rect().height() - 130.).min(380.));
    if opened {
        list = list.vertical_scroll_offset(0.);
    }
    list.show(ui, |ui| {
        let mut dismissed = None;
        ui.add_space(3.);
        for (index, msg) in messages.enumerate() {
            if index > 0 {
                let area = ui.max_rect();
                ui.painter().hline(
                    area.left() + 55. ..=area.right() - 16.,
                    ui.cursor().top(),
                    p.border,
                );
            }
            if msg.row(ui, lang) {
                dismissed = Some(msg.clone());
            }
        }
        ui.add_space(3.);
        dismissed
    })
    .inner
}
