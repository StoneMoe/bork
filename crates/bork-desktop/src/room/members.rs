use super::member_name;
use crate::{
    app::App,
    icons::{Icon, accessible},
    style::{self, Text, bold, colors},
};
use bork_engine::{ConnectionPath, Member, MemberState, PeerId, RoomSnapshot, Stage};
use eframe::egui::{self, Align2, FontId, Rect, RichText, Sense, Ui, vec2};

impl App {
    pub(super) fn members(&self, ui: &mut Ui, room: &RoomSnapshot) {
        let lang = self.lang();
        let state = &self.state;
        let list = egui::ScrollArea::vertical()
            .auto_shrink([false, true])
            .max_height(ui.available_height().min(420.) - 1.)
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 0.;
                let local = Person {
                    id: room.id,
                    state: &state.local,
                    remote: None,
                    speaking: state.audio.speaking,
                    sharing: room.share.screen.is_some(),
                };
                local.row(ui, lang, room);
                for peer in &room.members {
                    let remote = Person {
                        id: peer.id,
                        state: &peer.state,
                        remote: Some(peer),
                        sharing: peer.screen.is_some(),
                        speaking: state.audio.speakers.contains(&peer.id),
                    };
                    ui.push_id(peer.id, |ui| remote.row(ui, lang, room));
                }
            });
        ui.painter().hline(
            list.inner_rect.x_range(),
            list.inner_rect.top() + list.content_size.y.min(list.inner_rect.height()) + 0.5,
            colors(ui).border,
        );
        if room.members.is_empty() {
            waiting(ui, lang, room.stage);
        }
    }
}

struct Person<'a> {
    id: PeerId,
    state: &'a MemberState,
    remote: Option<&'a Member>,
    speaking: bool,
    sharing: bool,
}

impl Person<'_> {
    fn row(&self, ui: &mut Ui, lang: Text, room: &RoomSnapshot) {
        let name = member_name(self.id, self.state);
        let speaking = self.speaking && !self.state.muted;
        let p = colors(ui);
        let (rect, row) = ui.allocate_exact_size(vec2(ui.available_width(), 58.), Sense::hover());
        let galley = style::truncated(ui, &name, bold(13.), p.strong, rect.width() - 180.);
        let at = rect.left_center() + vec2(11., 0.);
        let bounds = Rect::from_min_size(at - vec2(0., galley.size().y / 2.), galley.size());
        let r = ui.interact(
            bounds.expand2(vec2(2., 3.)),
            row.id.with("member"),
            Sense::click(),
        );
        let status = if speaking {
            lang.t("正在说话", "Speaking").into()
        } else {
            self.status(lang)
        };
        accessible(ui, &r, &format!("{name}, {status}"));
        let over = row.contains_pointer() || r.has_focus();
        let alpha = if over {
            0.055
        } else if self.remote.is_none() {
            0.025
        } else {
            0.
        };
        ui.painter()
            .rect_filled(rect, 0, p.accent.gamma_multiply(alpha));
        ui.painter().hline(
            rect.x_range(),
            rect.top() + 0.5,
            p.hairline(p.contrast.gamma_multiply(0.055)),
        );
        let t = ui
            .ctx()
            .animate_bool_with_time(row.id.with("speaking"), speaking, 0.14);
        if t > 0. {
            let strip = Rect::from_min_size(rect.min, vec2(64. * (0.8 + t * 0.2), 58.));
            let (left, right) = strip.split_left_right_at_fraction(0.42);
            let middle = p.green.gamma_multiply(0.08 * t);
            style::fade(
                ui.painter(),
                left,
                p.green.gamma_multiply(0.25 * t),
                middle,
                false,
            );
            style::fade(
                ui.painter(),
                right,
                middle,
                egui::Color32::TRANSPARENT,
                false,
            );
            ui.painter().vline(
                rect.left() + 1.,
                rect.y_range(),
                style::pixel_stroke(ui.painter(), 2., p.green.gamma_multiply(t)),
            );
        }
        ui.painter().galley(bounds.min, galley, p.strong);
        self.icons(ui, bounds.right_center() + vec2(13., 0.));
        self.connection(ui, rect.right_center() - vec2(11., 0.), lang);
        let r = r.on_hover_cursor(egui::CursorIcon::PointingHand);
        let popup = egui::Popup::from_toggle_button_response(&r);
        if r.hovered() || r.has_focus() || popup.is_open() {
            ui.painter()
                .hline(bounds.x_range(), bounds.bottom(), p.hairline(p.accent));
        }
        popup.show(|ui| self.details(ui, room, lang, &name));
    }

    fn icons(&self, ui: &Ui, mut at: egui::Pos2) {
        for (icon, visible) in [
            (Icon::Mic, self.state.muted),
            (Icon::Silent, self.state.playback_muted),
        ] {
            if visible {
                icon.paint(ui.painter(), at, 14., colors(ui).danger);
                slash(ui, at, 14.);
                at.x += 20.;
            }
        }
        if self.sharing {
            Icon::Share.paint(ui.painter(), at, 14., colors(ui).accent);
        }
    }

    fn connection(&self, ui: &Ui, at: egui::Pos2, lang: Text) {
        let p = colors(ui);
        let rtt = self.remote.and_then(|m| m.rtt);
        let (label, color) = match self.remote {
            None => (lang.t("你", "You"), p.muted),
            Some(_) if rtt.is_none() => (lang.t("恢复连接中", "Reconnecting"), p.soft),
            Some(peer) if peer.path.direct() => (lang.t("直连", "Direct"), p.soft),
            Some(_) => (lang.t("桥接", "Bridged"), p.emphasized),
        };
        let dy = if rtt.is_some() { 8. } else { 0. };
        ui.painter().text(
            at - vec2(0., dy),
            Align2::RIGHT_CENTER,
            label,
            bold(11.),
            color,
        );
        if let Some(delay) = rtt {
            let time = format!("{} ms", delay.as_millis().max(1));
            ui.painter().text(
                at + vec2(0., 9.),
                Align2::RIGHT_CENTER,
                time,
                FontId::monospace(10.),
                p.faint,
            );
        }
    }

    fn status(&self, lang: Text) -> String {
        let Some(peer) = self.remote else {
            return lang.t("你", "You").into();
        };
        connection_status(peer, lang)
    }

    fn details(&self, ui: &mut Ui, room: &RoomSnapshot, lang: Text, name: &str) {
        ui.set_width(330.);
        ui.strong(name);
        ui.label(self.status(lang));
        ui.separator();
        info(ui, "Peer ID", &self.id.to_string());
        if let Some(remote) = self.remote {
            let session = remote
                .session_id
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect::<String>();
            info(ui, "Session", &session);
            match remote.path {
                ConnectionPath::Direct(address) => info(
                    ui,
                    lang.t("远端地址", "Remote address"),
                    &address.to_string(),
                ),
                ConnectionPath::Bridge { via, .. } => {
                    info(ui, lang.t("下一跳", "Next hop"), &via.to_string())
                }
            }
        } else {
            info(
                ui,
                lang.t("监听地址", "Listening address"),
                &room.listen.to_string(),
            );
        }
        if self.state.muted {
            ui.weak(lang.t("麦克风已静音", "Microphone muted"));
        }
        if self.state.playback_muted {
            ui.weak(lang.t("扬声器已静音", "Speaker muted"));
        }
        if self.sharing {
            ui.weak(lang.t("正在分享屏幕", "Sharing screen"));
        }
    }
}

pub(super) fn connection_status(peer: &bork_engine::Member, lang: Text) -> String {
    let Some(rtt) = peer.rtt else {
        return lang.t("恢复连接中", "Reconnecting").into();
    };
    let path = if peer.path.direct() {
        lang.t("直连", "Direct")
    } else {
        lang.t("桥接", "Bridged")
    };
    format!("{path}  ·  {} ms", rtt.as_millis().max(1))
}

fn info(ui: &mut Ui, label: &str, value: &str) {
    ui.small(label);
    ui.add(
        egui::Label::new(RichText::new(value).monospace())
            .selectable(true)
            .wrap(),
    );
}

pub(super) fn slash(ui: &Ui, center: egui::Pos2, size: f32) {
    let d = vec2(1., 1.) * (size / 3.);
    ui.painter().line_segment(
        [center - d, center + d],
        (2.2 * size / 24., colors(ui).danger),
    );
}

fn waiting(ui: &mut Ui, lang: Text, stage: Stage) {
    let (title, detail) = match stage {
        Stage::Stun => (
            lang.t("正在检测公网地址", "Checking public address"),
            lang.t(
                "正在通过 STUN 检查公网连通性。",
                "Bork is checking network connectivity with STUN.",
            ),
        ),
        Stage::ContactingTracker => (
            lang.t("正在连接 Tracker", "Contacting the tracker"),
            lang.t(
                "同时搜索局域网中的成员。",
                "Bork is also searching the local network.",
            ),
        ),
        Stage::TrackerFailed => (
            lang.t("Tracker 连接失败", "Tracker unavailable"),
            lang.t(
                "仍在搜索局域网。可在设置的诊断页查看详情。",
                "Local discovery continues. See Settings → Diagnostics for details.",
            ),
        ),
        Stage::Tracker => (
            lang.t("等待成员加入", "Waiting for members"),
            lang.t(
                "请确认双方使用同一条房间邀请。",
                "Make sure everyone is using the same room invite.",
            ),
        ),
        Stage::Punching => (
            lang.t("正在尝试直连", "Trying a direct connection"),
            lang.t(
                "若长时间无响应，请检查双方防火墙是否允许 Bork。",
                "If this takes too long, check that both firewalls allow Bork.",
            ),
        ),
        _ => (
            lang.t("正在寻找房间成员", "Looking for members"),
            lang.t(
                "正在搜索局域网成员。",
                "Searching for members on the local network.",
            ),
        ),
    };
    ui.horizontal_wrapped(|ui| {
        ui.add_space(11.);
        ui.label(RichText::new(title).font(bold(12.)).color(colors(ui).text));
        ui.label(RichText::new(detail).size(11.).color(colors(ui).muted));
    });
}
