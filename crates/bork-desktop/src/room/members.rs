use super::{MemberName, card, member_name, private_issue};
use crate::{
    app::App,
    icons::{Icon, accessible},
    style::{self, Text, bold, colors},
};
use bork_engine::{
    ConnectionPath, Member, MemberState, PeerId, RoomSnapshot, Stage, UpdateRequired,
};
use eframe::egui::{self, Align2, Color32, FontId, Galley, Pos2, Rect, RichText, Sense, Ui, vec2};
use std::sync::Arc;

const ROW_HEIGHT: f32 = 46.;
const ROW_INSET: f32 = 16.;
const ICON_STEP: f32 = 19.;

impl App {
    pub(super) fn members(&self, ui: &mut Ui, room: &RoomSnapshot) -> Option<PeerId> {
        let lang = self.lang();
        let count = room.members.len() + 1;
        ui.spacing_mut().item_spacing.y = 0.;
        ui.horizontal(|ui| {
            ui.add_space(ROW_INSET);
            let title = format!("{}  {count}", lang.t("成员", "Members"));
            ui.label(RichText::new(title).size(12.).color(colors(ui).muted));
        });
        egui::ScrollArea::vertical()
            .id_salt(("members", room.id))
            .auto_shrink([false, true])
            .show(ui, |ui| {
                let size = vec2(ui.available_width(), ROW_HEIGHT);
                let mut chat = None;
                for person in self.people(room) {
                    let (_, row) = ui.allocate_space(size);
                    if person.row(ui, row, lang, room, self.state.local.nickname()) {
                        chat = Some(person.id);
                    }
                }
                if room.members.is_empty() {
                    waiting(ui, lang, room.stage);
                }
                chat
            })
            .inner
    }

    fn people<'a>(&'a self, room: &'a RoomSnapshot) -> impl Iterator<Item = Person<'a>> {
        let state = &self.state;
        let local = Person {
            id: room.id,
            state: &state.local,
            remote: None,
            speaking: state.audio.speaking,
            sharing: room.share.screen.is_some(),
        };
        std::iter::once(local).chain(room.members.iter().map(move |peer| Person {
            id: peer.id,
            state: &peer.state,
            remote: Some(peer),
            sharing: peer.screen.is_some(),
            speaking: state.audio.speakers.contains(&peer.id),
        }))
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
    fn row(&self, ui: &Ui, rect: Rect, lang: Text, room: &RoomSnapshot, local: &str) -> bool {
        let update = self.remote.and_then(Member::update_required);
        let sense = if update.is_none() {
            Sense::click()
        } else {
            Sense::focusable_noninteractive()
        };
        let r = ui.interact(rect, ui.scope_id().with(("member", self.id)), sense);
        if r.gained_focus() {
            r.scroll_to_me(None);
        }
        if !ui.is_rect_visible(rect) {
            return false;
        }
        let mut name = member_name(room, local, self.id, self.state.nickname());
        let connection = self.connection(ui, lang, update);
        self.paint(ui, &r, &name, lang, &connection, update.is_none());
        if !name.suffix.is_empty() {
            name.nickname = self.state.nickname().to_owned();
        }
        if update.is_some() {
            version_hint(&r, &name, connection.text(), lang);
            return false;
        }
        accessible(ui, &r, &self.description(&name, lang));
        let r = r.on_hover_cursor(egui::CursorIcon::PointingHand);
        egui::Popup::from_toggle_button_response(&r)
            .gap(7.)
            .frame(style::popup_frame(ui.ctx()).inner_margin(egui::Margin::symmetric(16, 11)))
            .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
            .show(|ui| self.details(ui, room, lang, &name))
            .is_some_and(|result| result.inner)
    }

    fn description(&self, name: &MemberName, lang: Text) -> String {
        let mut description = format!("{name}, {}", self.status(lang));
        for (_, label) in self.icons(lang) {
            description.push_str(", ");
            description.push_str(label);
        }
        if self.speaking && !self.state.muted {
            description.push_str(lang.t(", 正在说话", ", Speaking"));
        }
        description
    }

    fn paint(
        &self,
        ui: &Ui,
        r: &egui::Response,
        name: &MemberName,
        lang: Text,
        connection: &Arc<Galley>,
        compatible: bool,
    ) {
        let p = colors(ui);
        row_background(ui, r, compatible && self.speaking && !self.state.muted);
        let mut labels = r.rect.shrink2(vec2(ROW_INSET, 0.));
        avatar(
            ui,
            labels.left_center() + vec2(15., 0.),
            self.id,
            &name.nickname,
            15.,
        );
        labels.min.x += 40.;
        let title = style::truncate_job(ui, name.job(bold(13.), p.strong, p.muted), labels.width());
        let icons = if compatible {
            self.icons(lang).count() as f32 * ICON_STEP
        } else {
            0.
        };
        let (at, flags, status) =
            label_positions(labels, title.size().x, icons, connection.size().x);
        let pos = at - vec2(0., title.size().y * 0.5);
        // 版本提示已经包含完整昵称，避免在同一行叠加两个提示。
        if compatible
            && (title.elided || !name.suffix.is_empty() && name.nickname != self.state.nickname())
        {
            ui.interact(
                Rect::from_min_size(pos, title.size()),
                r.id.with("name"),
                Sense::hover(),
            )
            .on_hover_text(format!("{}{}", self.state.nickname(), name.suffix));
        }
        ui.painter().galley(pos, title, p.strong);
        let bounds = Rect::from_min_size(
            status - vec2(0., connection.size().y * 0.5),
            connection.size(),
        );
        ui.painter().galley(bounds.min, connection.clone(), p.text);
        if compatible {
            self.paint_icons(ui, flags, lang);
        } else {
            ui.painter().extend(egui::Shape::dashed_line(
                &[bounds.left_bottom(), bounds.right_bottom()],
                p.hairline(p.muted.gamma_multiply(0.55)),
                1.,
                2.,
            ));
        }
    }

    fn icons(&self, lang: Text) -> impl Iterator<Item = (Icon, &'static str)> {
        [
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
        ]
        .into_iter()
        .filter_map(|(icon, visible, hint)| visible.then_some((icon, hint)))
    }

    fn paint_icons(&self, ui: &Ui, start: Pos2, lang: Text) {
        let p = colors(ui);
        let mut at = start + vec2(ICON_STEP * 0.5, 0.);
        for (icon, hint) in self.icons(lang) {
            if matches!(icon, Icon::Share) {
                icon.paint(ui.painter(), at, 14., p.accent);
            } else {
                icon.paint(ui.painter(), at, 14., p.danger);
                slash(ui, at, 14.);
            }
            let bounds = Rect::from_center_size(at, vec2(18., 18.));
            ui.interact(bounds, ui.scope_id().with((self.id, hint)), Sense::hover())
                .on_hover_text(hint);
            at.x += ICON_STEP;
        }
    }

    fn connection(&self, ui: &Ui, lang: Text, update: Option<UpdateRequired>) -> Arc<Galley> {
        let p = colors(ui);
        let (label, font, color) = match (update, self.remote) {
            (Some(UpdateRequired::Peer), _) => (
                lang.t("对方版本过低", "Their version is too old").into(),
                FontId::proportional(11.),
                p.muted,
            ),
            (Some(UpdateRequired::Local), _) => (
                lang.t("本机版本过低", "Your version is too old").into(),
                FontId::proportional(11.),
                p.warning,
            ),
            (_, Some(peer)) if let Some(delay) = peer.rtt => {
                let time = format!("{} ms", delay.as_millis().max(1));
                let color = if peer.path.direct() {
                    p.text
                } else {
                    p.warning
                };
                (time, FontId::monospace(11.), color)
            }
            (_, Some(_)) => (self.status(lang), bold(11.), p.soft),
            (_, None) => (self.status(lang), bold(11.), p.muted),
        };
        ui.painter().layout_no_wrap(label, font, color)
    }

    fn status(&self, lang: Text) -> String {
        let Some(peer) = self.remote else {
            return lang.t("你", "You").into();
        };
        connection_status(peer, lang)
    }

    fn details(&self, ui: &mut Ui, room: &RoomSnapshot, lang: Text, name: &MemberName) -> bool {
        let p = colors(ui);
        ui.set_width(320.);
        ui.spacing_mut().item_spacing.y = 0.;
        ui.horizontal(|ui| {
            let (_, portrait) = ui.allocate_space(vec2(42., 42.));
            avatar(ui, portrait.center(), self.id, &name.nickname, 19.);
            ui.vertical(|ui| {
                let title = name.job(bold(14.), p.strong, p.muted);
                ui.add(egui::Label::new(title).wrap().selectable(true));
                ui.horizontal(|ui| {
                    ui.label(RichText::new(self.status(lang)).size(11.).color(p.muted));
                    let (_, flags) =
                        ui.allocate_space(vec2(self.icons(lang).count() as f32 * ICON_STEP, 18.));
                    self.paint_icons(ui, flags.left_center(), lang);
                });
            });
        });
        ui.add_space(8.);
        ui.painter()
            .hline(ui.max_rect().x_range(), ui.cursor().top(), p.border);
        ui.add_space(7.);
        egui::Grid::new("member-details")
            .num_columns(2)
            .min_row_height(29.)
            .max_col_width(224.)
            .spacing(vec2(14., 0.))
            .show(ui, |ui| self.connection_details(ui, room, lang));
        if self.remote.is_none() || private_issue(room, self.id, lang).is_some() {
            return false;
        }
        ui.add_space(7.);
        ui.painter()
            .hline(ui.max_rect().x_range(), ui.cursor().top(), p.border);
        ui.add_space(4.);
        if card::option(ui, Icon::Chat, lang.t("私聊", "Private chat"), true) {
            ui.close();
            return true;
        }
        false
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

fn version_hint(r: &egui::Response, name: &MemberName, reason: &str, lang: Text) {
    let message = || match lang.0 {
        bork_engine::Locale::Chinese => format!(
            "你和 {name} 的版本不兼容，无法互相通话、聊天、传文件或共享屏幕。与其他成员的交流不受影响。"
        ),
        bork_engine::Locale::English => format!(
            "Your version and {name}’s are incompatible. You can’t talk, chat, send files or share screens with each other. Other connections are unaffected."
        ),
    };
    r.widget_info(|| {
        egui::WidgetInfo::labeled(egui::Role::Label, true, format!("{reason} · {}", message()))
    });
    let mut tip = if r.has_focus() {
        egui::Tooltip::for_widget(r)
    } else {
        egui::Tooltip::for_enabled(r)
    };
    // 让提示避开成员列表，不遮住其他成员的状态。
    tip.popup = tip
        .popup
        .align(egui::RectAlign::RIGHT)
        .frame(style::popup_frame(&r.ctx).inner_margin(egui::Margin::symmetric(12, 9)));
    tip.width(286.).gap(8.).show(|ui| ui.label(message()));
}

fn row_background(ui: &Ui, r: &egui::Response, speaking: bool) {
    let p = colors(ui);
    if r.hovered()
        || r.has_focus()
        || egui::Popup::is_id_open(ui.ctx(), egui::Popup::default_response_id(r))
    {
        ui.painter()
            .rect_filled(r.rect, 0, p.accent.gamma_multiply(0.10));
    }
    let t = ui
        .ctx()
        .animate_bool_with_time(r.id.with("speaking"), speaking, 0.14);
    if t <= 0. {
        return;
    }
    let strip = Rect::from_min_size(r.rect.min, vec2(64. * (0.8 + t * 0.2), r.rect.height()));
    let (left, right) = strip.split_left_right_at_fraction(0.42);
    let middle = p.green.gamma_multiply(0.08 * t);
    style::fade(
        ui.painter(),
        left,
        p.green.gamma_multiply(0.25 * t),
        middle,
        false,
    );
    style::fade(ui.painter(), right, middle, Color32::TRANSPARENT, false);
    ui.painter().vline(
        r.rect.left() + 1.,
        r.rect.y_range(),
        style::pixel_stroke(ui.painter(), 2., p.green.gamma_multiply(t)),
    );
}

// 返回昵称、状态图标、连接信息的左侧中心。长名字和较长的英文状态可用第二行，行高不变。
fn label_positions(rect: Rect, title: f32, icons: f32, status: f32) -> (Pos2, Pos2, Pos2) {
    let left = rect.left_center();
    // 给三位数延迟预留宽度，避免网络波动导致昵称反复上下跳动。
    if title + 8. + icons + status.max(40.) <= rect.width() {
        let flags = left + vec2(title + 4., 0.);
        return (left, flags, rect.right_center() - vec2(status, 0.));
    }
    let flags = left + vec2(0., 9.);
    (left - vec2(0., 9.), flags, flags + vec2(icons, 0.))
}

pub(super) fn member_color(ui: &Ui, id: PeerId) -> Color32 {
    let p = colors(ui);
    [p.accent, p.green, p.warning, p.emphasized][id.as_bytes()[0] as usize % 4]
}

pub(super) fn avatar(ui: &Ui, at: Pos2, id: PeerId, name: &str, radius: f32) {
    let color = member_color(ui, id);
    ui.painter()
        .circle_filled(at, radius, color.gamma_multiply(0.14));
    ui.painter().text(
        at,
        Align2::CENTER_CENTER,
        name.chars().next().unwrap_or_default(),
        bold(radius - 2.),
        color,
    );
}

pub(super) fn connection_status(peer: &bork_engine::Member, lang: Text) -> String {
    let Some(rtt) = peer.rtt else {
        return lang.t("重连中", "Reconnecting").into();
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

fn connection_hint(lang: Text, stage: Stage) -> (&'static str, Option<&'static str>) {
    match stage {
        Stage::Stun => (lang.t("正在检测公网地址", "Checking public IP"), None),
        Stage::ContactingTracker => (lang.t("正在连接 Tracker", "Contacting tracker"), None),
        Stage::TrackerFailed => (
            lang.t("Tracker 不可用", "Tracker unavailable"),
            Some(lang.t(
                "仍在搜索局域网　打开设置查看诊断",
                "Searching LAN   See Diagnostics in Settings",
            )),
        ),
        Stage::Tracker => (
            lang.t("正在等待成员加入", "Waiting for members"),
            Some(lang.t("核对房间邀请", "Check room invite")),
        ),
        Stage::Punching => (
            lang.t("正在尝试直连", "Connecting directly"),
            Some(lang.t("确认双方防火墙放行 Bork", "Check both firewalls")),
        ),
        _ => (
            lang.t("正在搜索局域网成员", "Searching local network"),
            None,
        ),
    }
}

fn waiting(ui: &mut Ui, lang: Text, stage: Stage) {
    let (status, hint) = connection_hint(lang, stage);
    ui.vertical_centered(|ui| {
        ui.add_space(16.);
        ui.spacing_mut().item_spacing.y = 5.;
        let animate = ui.input(|i| i.focused) && !crate::app::hidden(ui.ctx());
        let p = colors(ui);
        let color = if animate {
            let phase = ui.input(|i| i.time) * std::f64::consts::TAU / 2.4;
            // 深浅主题下，主状态在呼吸低点也要比下方提示醒目。
            p.muted
                .lerp_to_gamma(p.text, 0.6 + 0.4 * phase.cos() as f32)
        } else {
            p.text
        };
        let heading = ui.add(
            egui::Label::new(
                RichText::new(status)
                    .font(bold(12.))
                    .variation("wght", 580.)
                    .color(color),
            )
            .selectable(false),
        );
        if animate && ui.is_rect_visible(heading.rect) {
            ui.ctx().request_repaint_after_secs(0.1);
        }
        if let Some(hint) = hint {
            ui.add(
                egui::Label::new(RichText::new(hint).size(11.).color(p.muted)).selectable(false),
            );
        }
    });
}
