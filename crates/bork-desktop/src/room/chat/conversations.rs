use super::{Chat, Conversation, conversation, message_id};
use crate::{
    icons::Icon,
    room::{MemberName, member_name, members::avatar, private_issue},
    style::{self, Text, bold, colors},
};
use bork_engine::{ChatMessage, PeerId, RoomSnapshot};
use eframe::egui::{
    self, Align2, Color32, FontId, Rect, Response, Sense, Ui, text::LayoutJob, vec2,
};
use std::collections::BTreeSet;

impl Chat {
    fn state(&self, peer: Option<PeerId>) -> Option<&Conversation> {
        if peer == self.peer {
            Some(&self.active)
        } else {
            self.others.get(&peer)
        }
    }

    fn is_unread(&self, room: &RoomSnapshot, message: &ChatMessage) -> bool {
        message.author != room.id
            && Some(message_id(message)) > self.state(message.peer).and_then(|c| c.last_read)
    }

    pub(in crate::room) fn unread(&self, room: &RoomSnapshot) -> usize {
        room.chat.iter().filter(|m| self.is_unread(room, m)).count()
    }

    pub(super) fn unread_in(&self, room: &RoomSnapshot, peer: Option<PeerId>) -> usize {
        conversation(room, peer)
            .filter(|m| self.is_unread(room, m))
            .count()
    }

    pub(in crate::room) fn has_draft(&self) -> bool {
        self.active.has_draft() || self.others.values().any(Conversation::has_draft)
    }

    pub(in crate::room) fn select(&mut self, room: &RoomSnapshot, peer: Option<PeerId>) -> bool {
        if self.peer == peer {
            return false;
        }
        let next = self.others.remove(&peer).unwrap_or_default();
        let previous = std::mem::replace(&mut self.active, next);
        if previous.has_draft() || previous.last_read.is_some() || previous.anchor.is_some() {
            self.others.insert(self.peer, previous);
        }
        self.peer = peer;
        if let Some(member) = room.members.iter().find(|m| Some(m.id) == peer) {
            self.active.nickname = member.state.nickname().into();
        }
        self.active.composing = false;
        true
    }

    pub(super) fn name(&self, room: &RoomSnapshot, local: &str, id: PeerId) -> MemberName {
        let nickname = room
            .members
            .iter()
            .find(|m| m.id == id)
            .map(|m| m.state.nickname())
            .or_else(|| {
                conversation(room, Some(id))
                    .rev()
                    .find(|m| m.author == id)
                    .map(|m| &*m.nickname)
            })
            .or_else(|| self.state(Some(id)).map(|c| c.nickname.as_str()))
            .unwrap_or_default();
        member_name(room, local, id, nickname)
    }

    pub(super) fn tabs(
        &mut self,
        ui: &mut Ui,
        row: Rect,
        room: &RoomSnapshot,
        local: &str,
        lang: Text,
    ) -> bool {
        let mut unread = room
            .chat
            .iter()
            .filter(|m| m.peer != self.peer && self.is_unread(room, m));
        let room_unread = unread.clone().any(|m| m.peer.is_none());
        let private_unread = unread.any(|m| m.peer.is_some());
        let p = colors(ui);
        // 悬停时只替换主文字的颜色，编号保留次要色。
        let mut format = egui::TextFormat::simple(FontId::proportional(14.), Color32::PLACEHOLDER);
        format.coords.push("wght", 500.);
        format.extra_letter_spacing = 0.6;
        let room_tab = tab(
            ui,
            row,
            LayoutJob::simple_format(lang.t("房间聊天", "Room chat").into(), format.clone()),
            self.peer.is_none(),
            room_unread,
            false,
        );
        let title = lang.t("私聊", "Private");
        let (_, right) = row.split_left_right_at_x(room_tab.rect.right() + 4.);
        let mut label = LayoutJob::simple_format(title.into(), format.clone());
        if let Some(id) = self.peer {
            let name = self.name(room, local, id);
            // 窄栏用锁表示私聊。等宽编号避免宽字母把末尾几位挤掉。
            if !name.suffix.is_empty() && right.width() < 288. {
                label = LayoutJob::simple_format(format!("{:.3}", name.nickname), format);
                let suffix = egui::TextFormat::simple(FontId::monospace(12.), p.muted);
                label.append(&name.suffix, 0., suffix);
            } else {
                label.append(" · ", 0., format.clone());
                name.append_to(&mut label, format, p.muted);
            }
        }
        let private = tab(ui, right, label, self.peer.is_some(), private_unread, true);
        let chosen = egui::Popup::from_toggle_button_response(&private)
            .align(egui::RectAlign::BOTTOM_START)
            .gap(6.)
            .width(266.)
            .frame(style::popup_frame(ui.ctx()))
            .accessible_name(title)
            .show(|ui| self.picker(ui, room, local, lang))
            .and_then(|r| r.inner);
        if room_tab.clicked() {
            self.select(room, None)
        } else {
            chosen.is_some_and(|id| self.select(room, Some(id)))
        }
    }

    fn picker(&self, ui: &mut Ui, room: &RoomSnapshot, local: &str, lang: Text) -> Option<PeerId> {
        ui.set_width(266.);
        ui.spacing_mut().item_spacing.y = 0.;
        ui.add_space(6.);
        // 已离开的会话仍可阅读。两次入房即使昵称相同，也用不同的 PeerID 选择。
        let mut former: BTreeSet<_> = room
            .chat
            .iter()
            .filter_map(|m| m.peer)
            .chain(
                self.others
                    .iter()
                    .filter(|(_, state)| state.has_draft())
                    .filter_map(|(&id, _)| id),
            )
            .chain(self.peer)
            .collect();
        let connected = room.members.iter().filter(|m| m.rtt.is_some());
        for member in connected.clone() {
            former.remove(&member.id);
        }
        let mut choices = connected
            .map(|m| (m.id, None))
            .chain(
                former
                    .into_iter()
                    .map(|id| (id, private_issue(room, id, lang))),
            )
            .peekable();
        if choices.peek().is_none() {
            let (row, _) = ui.allocate_exact_size(vec2(ui.available_width(), 38.), Sense::hover());
            ui.painter().text(
                row.center(),
                Align2::CENTER_CENTER,
                lang.t("暂无可私聊的成员", "No one available to chat"),
                FontId::proportional(12.),
                colors(ui).muted,
            );
            ui.add_space(6.);
            return None;
        }
        let selected = egui::ScrollArea::vertical()
            .max_height(230.)
            .show(ui, |ui| {
                for (id, note) in choices {
                    let name = self.name(room, local, id);
                    let unread = self.unread_in(room, Some(id));
                    let active = self.peer == Some(id);
                    if contact(ui, id, &name, note, unread, active) {
                        ui.close();
                        return Some(id);
                    }
                }
                None
            })
            .inner;
        ui.add_space(6.);
        selected
    }
}

fn tab(
    ui: &mut Ui,
    row: Rect,
    label: LayoutJob,
    selected: bool,
    unread: bool,
    menu: bool,
) -> Response {
    let p = colors(ui);
    let ink = if selected { p.accent } else { p.muted };
    let lock = menu && selected;
    let extra = if lock {
        39.
    } else if menu {
        19.
    } else {
        0.
    };
    let text = style::truncate_job(ui, label, row.width() - 24. - extra);
    let width = text.size().x + 24. + extra;
    let rect = Rect::from_min_size(row.min, vec2(width, row.height()));
    let r = ui.interact(rect, ui.scope_id().with(("chat-tab", menu)), Sense::click());
    r.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, true, selected, text.text()));
    let mut start = rect.left_center() + vec2(12., 0.);
    let hover = r.hovered() || r.has_focus();
    let ink = if hover { p.emphasized } else { ink };
    if lock {
        Icon::Lock.paint(ui.painter(), start + vec2(7., 0.), 15., ink);
        start.x += 20.;
    }
    let r = if text.elided {
        r.on_hover_text(text.job.clone())
    } else {
        r
    };
    ui.painter()
        .galley(start - vec2(0., text.size().y / 2.), text, ink);
    if menu {
        Icon::Down.paint(ui.painter(), rect.right_center() - vec2(19., 0.), 16., ink);
    }
    if unread {
        ui.painter()
            .circle_filled(rect.right_center() - vec2(5., 5.), 3., p.accent);
    }
    if selected {
        let mark = Rect::from_min_max(
            rect.left_bottom() + vec2(9., -2.),
            rect.right_bottom() - vec2(9., 0.),
        );
        ui.painter().rect_filled(mark, 1., p.accent);
    }
    r.on_hover_cursor(egui::CursorIcon::PointingHand)
}

fn contact(
    ui: &mut Ui,
    id: PeerId,
    name: &MemberName,
    note: Option<&str>,
    unread: usize,
    active: bool,
) -> bool {
    let p = colors(ui);
    let (row, _) = ui.allocate_exact_size(vec2(ui.available_width(), 44.), Sense::hover());
    let rect = row.shrink2(vec2(7., 1.));
    let r = ui.interact(rect, ui.scope_id().with(id), Sense::click());
    if r.hovered() || r.has_focus() {
        ui.painter()
            .rect_filled(rect, 8, p.accent.gamma_multiply(0.10));
    }
    let center = rect.left_center() + vec2(22., 0.);
    avatar(ui, center, id, &name.nickname, 14.);
    let mut end = rect.right_center() - vec2(18., 0.);
    if active {
        Icon::Check.paint(ui.painter(), end, 17., p.accent);
    } else if unread > 0 {
        ui.painter().circle_filled(end, 3.5, p.accent);
    }
    if let Some(label) = note {
        end.x = ui
            .painter()
            .text(
                end - vec2(14., 0.),
                Align2::RIGHT_CENTER,
                label,
                FontId::proportional(11.),
                p.muted,
            )
            .left();
    }
    let start = center + vec2(24., 0.);
    let ink = if active { p.accent } else { p.strong };
    let text = style::truncate_job(ui, name.job(bold(13.), ink, p.muted), end.x - start.x - 12.);
    r.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, true, active, text.text()));
    let r = if text.elided {
        r.on_hover_text(text.job.clone())
    } else {
        r
    };
    ui.painter()
        .galley(start - vec2(0., text.size().y / 2.), text, ink);
    r.on_hover_cursor(egui::CursorIcon::PointingHand).clicked()
}
