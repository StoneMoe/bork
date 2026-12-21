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
        let label = RichText::new(&name).variation("wght", 620.);
        let galley = style::truncated(ui, label, bold(13.), p.strong, rect.width() - 180.);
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
        self.icons(ui, bounds.right_center() + vec2(13., 0.), lang);
        self.connection(ui, rect.right_center() - vec2(11., 0.), lang);
        let r = r.on_hover_cursor(egui::CursorIcon::PointingHand);
        let popup = egui::Popup::from_toggle_button_response(&r)
            .gap(7.)
            .frame(style::popup_frame(ui.ctx()).inner_margin(egui::Margin::symmetric(16, 11)))
            .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside);
        if r.hovered() || r.has_focus() || popup.is_open() {
            ui.painter()
                .hline(bounds.x_range(), bounds.bottom(), p.hairline(p.accent));
        }
        popup.show(|ui| self.details(ui, room, lang, &name));
    }

    fn icons(&self, ui: &Ui, mut at: egui::Pos2, lang: Text) {
        let p = colors(ui);
        for (icon, visible, hint) in [
            (
                Icon::Mic,
                self.state.muted,
                lang.t("麦克风已静音", "Microphone muted"),
            ),
            (
                Icon::Silent,
                self.state.playback_muted,
                lang.t("扬声器已静音", "Speaker muted"),
            ),
            (
                Icon::Share,
                self.sharing,
                lang.t("正在分享屏幕", "Sharing screen"),
            ),
        ] {
            if !visible {
                continue;
            }
            if matches!(icon, Icon::Share) {
                icon.paint(ui.painter(), at, 14., p.accent);
            } else {
                icon.paint(ui.painter(), at, 14., p.danger);
                slash(ui, at, 14.);
            }
            let bounds = Rect::from_center_size(at, vec2(18., 18.));
            ui.interact(bounds, ui.scope_id().with(hint), Sense::hover())
                .on_hover_text(hint);
            at.x += 20.;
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
        let p = colors(ui);
        ui.set_width(320.);
        ui.spacing_mut().item_spacing.y = 0.;
        let (header, _) = ui.allocate_exact_size(vec2(ui.available_width(), 48.), Sense::hover());
        avatar(ui, header.left_center() + vec2(19., 0.), name, 19.);
        let at = header.left_center() + vec2(50., 0.);
        let title = style::truncated(ui, name, bold(14.), p.strong, header.width() - 110.);
        let bounds = Rect::from_min_size(at - vec2(0., 19.), title.size());
        ui.place(bounds, egui::Label::new(title).selectable(true));
        self.icons(ui, bounds.right_center() + vec2(13., 0.), lang);
        ui.painter().text(
            at + vec2(0., 10.),
            Align2::LEFT_CENTER,
            self.status(lang),
            FontId::proportional(11.),
            p.muted,
        );
        ui.add_space(8.);
        ui.painter()
            .hline(header.x_range(), ui.cursor().top(), p.border);
        ui.add_space(7.);
        egui::Grid::new("member-details")
            .num_columns(2)
            .min_row_height(29.)
            .max_col_width(224.)
            .spacing(vec2(14., 0.))
            .show(ui, |ui| self.connection_details(ui, room, lang));
    }

    fn connection_details(&self, ui: &mut Ui, room: &RoomSnapshot, lang: Text) {
        match self.remote.map(|m| m.path) {
            None => info(
                ui,
                lang.t("监听地址", "Listening address"),
                &room.listen.to_string(),
            ),
            Some(ConnectionPath::Direct(address)) => info(
                ui,
                lang.t("远端地址", "Remote address"),
                &address.to_string(),
            ),
            Some(ConnectionPath::Bridge { via, .. }) => {
                info(ui, lang.t("下一跳", "Next hop"), &via.to_string())
            }
        }
        info(ui, "Peer ID", &self.id.to_string());
        if let Some(remote) = self.remote {
            let session = remote
                .session_id
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect::<String>();
            info(ui, "Session ID", &session);
        }
    }
}

pub(super) fn avatar(ui: &Ui, at: egui::Pos2, name: &str, radius: f32) {
    let p = colors(ui);
    ui.painter()
        .circle_filled(at, radius, p.accent.gamma_multiply(0.12));
    ui.painter().text(
        at,
        Align2::CENTER_CENTER,
        name.chars().next().unwrap_or_default(),
        bold(radius - 2.),
        p.soft,
    );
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
    let p = colors(ui);
    ui.label(RichText::new(label).size(11.).color(p.muted));
    ui.add(
        egui::Label::new(
            RichText::new(value)
                .monospace()
                .size(11.)
                .variation("wght", 400.)
                .color(p.text),
        )
        .selectable(true)
        .wrap(),
    );
    ui.end_row();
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
        ui.spacing_mut().item_spacing.x = 10.;
        ui.add_space(11.);
        let animate = ui.input(|i| i.focused) && !crate::app::hidden(ui.ctx());
        let opacity = if animate {
            let phase = ui.input(|i| i.time) * std::f64::consts::TAU / 2.4;
            egui::lerp(0.58..=1., (1. + phase.cos() as f32) * 0.5)
        } else {
            1.
        };
        let heading = ui.label(
            RichText::new(title)
                .font(bold(12.))
                .variation("wght", 580.)
                .color(colors(ui).text.gamma_multiply(opacity)),
        );
        if animate && ui.is_rect_visible(heading.rect) {
            ui.ctx().request_repaint_after_secs(0.1);
        }
        ui.label(
            RichText::new(detail)
                .size(11.)
                .line_height(Some(16.))
                .color(colors(ui).muted),
        );
    });
}
