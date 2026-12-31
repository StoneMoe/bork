mod bubbles;
mod composer;
mod conversations;
mod photos;

use super::{RoomUi, private_issue};
use crate::{
    app::App,
    icons::{Icon, accessible},
    style::{Text, bold, colors},
};
use bork_engine::{ChatError, ChatMessage, PeerId, RoomSnapshot};
use eframe::egui::{
    self, Align2, Context, FontId, Id, Rect, Sense, StrokeKind, Ui, UiBuilder, vec2,
};
use std::collections::BTreeMap;

type MessageId = (u64, PeerId);

fn message_id(message: &ChatMessage) -> MessageId {
    (message.sequence, message.author)
}

fn editor() -> Id {
    Id::unique("chat-draft")
}

#[derive(Default)]
pub(super) struct Chat {
    pub peer: Option<PeerId>,
    pub active: Conversation,
    others: BTreeMap<Option<PeerId>, Conversation>,
    photos: photos::Photos,
    heights: egui::cache::FramePublisher<(MessageId, bool, u32, u32), f32>,
}

#[derive(Default)]
pub(super) struct Conversation {
    nickname: String, // 对方离开后，自己发出的消息里没有对方昵称。
    last_read: Option<MessageId>,
    anchor: Option<(MessageId, f32)>, // 上翻时首条可见消息及其距列表起点的高度。
    text: String,
    composing: bool,
    attachment: Option<photos::Attachment>,
    pub file_error: Option<String>,
}

impl Conversation {
    fn has_draft(&self) -> bool {
        !self.text.trim().is_empty() || self.attachment.is_some()
    }
}

impl RoomUi {
    pub(crate) fn forget_draft(&self, ctx: &Context) {
        // TextEdit 的撤销历史由 egui 单独持有，切换对话或离房时必须清除。
        ctx.data_mut(|d| d.remove::<egui::text_edit::TextEditState>(editor()));
        ctx.memory_mut(|m| m.surrender_focus(editor()));
    }
}

impl App {
    pub(super) fn chat(
        &mut self,
        ui: &mut Ui,
        mut content: Rect,
        tabs: Rect,
        room: &RoomSnapshot,
        recipient: Option<PeerId>,
    ) {
        let lang = self.lang();
        let picked = recipient.is_some_and(|id| self.room.chat.select(room, Some(id)));
        let changed = self
            .room
            .chat
            .tabs(ui, tabs, room, self.state.local.nickname(), lang)
            || picked;
        let peer = self.room.chat.peer;
        let mut panel = ui.new_child(
            UiBuilder::new()
                .id_salt(("chat", room.id, peer))
                .max_rect(content),
        );
        if changed {
            // 选择成员时按下的回车不能同时发送新对话里的草稿。
            self.room.forget_draft(ui.ctx());
            panel.disable();
        }
        content.max.y -= 15.;
        let issue = peer.and_then(|id| private_issue(room, id, lang));
        let sent = panel
            .add_enabled_ui(issue.is_none(), |ui| {
                self.compose(ui, &mut content, room, lang)
            })
            .inner;
        if let Some(issue) = issue {
            let (history, row) = content.split_top_bottom_at_y(content.bottom() - 31.);
            content = history;
            panel.painter().text(
                row.center(),
                Align2::CENTER_CENTER,
                issue,
                FontId::proportional(12.),
                colors(&panel).muted,
            );
        }
        self.file_notice(&mut panel, &mut content);
        let scroll = self.history(&mut panel, content, room, lang);
        self.room.chat.photos.finish(ui.ctx(), lang);
        if sent {
            self.room.chat.latest(ui.ctx(), scroll);
        }
        if changed && issue.is_none() {
            ui.memory_mut(|m| m.request_focus(editor()));
            ui.ctx().request_repaint();
        }
    }

    fn history(&mut self, ui: &mut Ui, rect: Rect, room: &RoomSnapshot, lang: Text) -> Id {
        let mut body = ui.new_child(UiBuilder::new().id_salt("history").max_rect(rect));
        let peer = self.room.chat.peer;
        let last = conversation(room, peer).next_back().map(message_id);
        let output = egui::ScrollArea::vertical()
            .stick_to_bottom(true)
            .animated(false)
            .auto_shrink([false, false])
            .show_viewport(&mut body, |ui, viewport| {
                let first = last.and_then(|_| self.messages(ui, viewport.height(), room, lang));
                (first, viewport.top())
            });
        let (first, offset) = output.inner;
        let remaining =
            output.content_size.y - output.inner_rect.height() - output.state.clamped_offset().y;
        let chat = &mut self.room.chat;
        chat.active.anchor = None;
        if last.is_none() {
            empty(ui, rect, peer.is_some(), lang);
        } else if remaining > 2. {
            chat.active.anchor = first;
            if jump_button(ui, rect, chat.unread_in(room, peer), lang) {
                chat.latest(ui.ctx(), output.id);
            }
        } else {
            // egui 排完消息才更新贴底偏移。发送或跳转后不要先显示旧位置。
            if (offset - output.state.unclamped_offset().y).abs() > 0.5 {
                ui.ctx().request_discard("聊天贴底位置变化");
            }
            if ui.input(|i| i.focused) && ui.memory(|m| m.top_modal_layer().is_none()) {
                chat.active.last_read = last;
            }
        }
        output.id
    }

    fn messages(
        &mut self,
        ui: &mut Ui,
        viewport_height: f32,
        room: &RoomSnapshot,
        lang: Text,
    ) -> Option<(MessageId, f32)> {
        ui.spacing_mut().item_spacing.y = 0.;
        // 按固定视口计算留白。滚动内容的边缘会对齐像素，用它的高度会在非整数缩放下反复偏移。
        let id = ui.scope_id().with("messages");
        let gap = |height: f32| (viewport_height - height).max(0.);
        let before = ui
            .ctx()
            .read_response(id)
            .map_or(0., |r| gap(r.rect.height()));
        // 上一帧的留白只用于定位，不能和新消息一起撑大滚动范围。
        let mut rect = ui.max_rect();
        rect.min.y += before;
        let mut list = ui.new_child(UiBuilder::new().scope_id(id).max_rect(rect));
        let first = self.rows(&mut list, room, lang);
        ui.set_min_size(list.min_size());
        if (gap(list.min_size().y) - before).abs() > 0.5 {
            ui.ctx().request_discard("聊天高度变化后对齐输入框");
        }
        first
    }

    fn rows(&mut self, ui: &mut Ui, room: &RoomSnapshot, lang: Text) -> Option<(MessageId, f32)> {
        let start = ui.cursor().top();
        let mut first = None;
        ui.add_space(9.);
        let peer = self.room.chat.peer;
        if peer.is_none() {
            let note = history_note(ui, lang, false, ui.cursor().top());
            ui.add_space(note + 8.);
        }
        let mut previous = None;
        for message in conversation(room, peer) {
            let grouped = previous.is_some_and(|prev| same_group(prev, message));
            previous = Some(message);
            ui.add_space(if grouped { 3. } else { 9. });
            let offset = ui.cursor().top() - start;
            let id = message_id(message);
            // 补齐或淘汰上方历史会改变消息在列表中的位置。只抵消布局变化，不抵消滚轮移动。
            if let Some((anchor, old)) = self.room.chat.active.anchor
                && anchor == id
                && (old - offset).abs() > 0.5
            {
                ui.scroll_with_delta(vec2(0., old - offset));
                ui.ctx().request_discard("聊天记录变化后保持阅读位置");
            }
            self.bubble(ui, room, message, grouped, lang);
            if first.is_none() && ui.cursor().top() > ui.clip_rect().top() {
                first = Some((id, offset));
            }
        }
        self.room.chat.heights.evict_cache();
        ui.add_space(10.);
        first
    }
}

pub(crate) fn failure(error: ChatError, lang: Text) -> &'static str {
    match error {
        ChatError::Invalid => lang.t(
            "请检查消息长度或图片格式",
            "Check the message length or photo format",
        ),
        ChatError::Busy => lang.t(
            "消息发送繁忙，请稍后再试",
            "Chat is busy. Try again shortly.",
        ),
        ChatError::Disconnected => lang.t("连接已断开", "Disconnected"),
    }
}

impl Chat {
    pub(super) fn visibility_changed(&mut self, ctx: &Context, visible: bool) {
        if !visible {
            self.photos = photos::Photos::default();
            ctx.memory_mut(|m| m.surrender_focus(editor()));
        } else {
            // 用于展开聊天的回车不能同时发送草稿。
            ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Enter));
            ctx.memory_mut(|m| m.request_focus(editor()));
        }
        ctx.request_repaint();
    }

    fn latest(&mut self, ctx: &Context, scroll: Id) {
        self.active.anchor = None;
        // 重新打开自动跟随。向上滚动会由 ScrollArea 暂停跟随。
        ctx.data_mut(|d| d.remove::<egui::scroll_area::State>(scroll));
        ctx.request_repaint();
    }
}

fn conversation(
    room: &RoomSnapshot,
    peer: Option<PeerId>,
) -> impl DoubleEndedIterator<Item = &ChatMessage> {
    room.chat.iter().filter(move |m| m.peer == peer)
}

fn same_group(previous: &ChatMessage, next: &ChatMessage) -> bool {
    previous.author == next.author
        && previous.nickname == next.nickname
        && previous.sent_at.abs_diff(next.sent_at) < 5 * 60 * 1000
}

fn empty(ui: &Ui, rect: Rect, private: bool, lang: Text) {
    let p = colors(ui);
    let at = rect.center() - vec2(0., 5.);
    ui.painter()
        .circle_filled(at - vec2(0., 26.), 23., p.accent.gamma_multiply(0.085));
    Icon::Chat.paint(ui.painter(), at - vec2(0., 26.), 24., p.accent);
    ui.painter().text(
        at + vec2(0., 17.),
        Align2::CENTER_CENTER,
        lang.t("还没有消息", "No messages yet"),
        bold(14.),
        p.text,
    );
    history_note(ui, lang, private, at.y + 32.);
}

fn history_note(ui: &Ui, lang: Text, private: bool, y: f32) -> f32 {
    let text = if private {
        lang.t(
            "仅双方可见 · 离房后清空本机记录",
            "Only you two can see this chat · Your history clears when you leave",
        )
    } else {
        lang.t(
            "新成员可见近期消息 · 全员离开后清空",
            "New members see recent messages · Chat clears when everyone leaves",
        )
    };
    let mut job = egui::text::LayoutJob::simple(
        text.into(),
        FontId::proportional(11.),
        colors(ui).muted,
        ui.available_width() - 8.,
    );
    job.halign = egui::Align::Center;
    let label = ui.painter().layout_job(job);
    let at = egui::pos2(ui.max_rect().center().x, y);
    let height = label.size().y;
    if y >= ui.clip_rect().top() {
        ui.painter().galley(at, label, colors(ui).muted);
    }
    height
}

fn jump_button(ui: &mut Ui, rect: Rect, count: usize, lang: Text) -> bool {
    let p = colors(ui);
    let hint = lang.t("回到最新消息", "Jump to latest");
    let button = Rect::from_center_size(rect.right_bottom() + vec2(9., -31.), vec2(28., 28.));
    let response = ui.interact(button, ui.scope_id().with("latest"), Sense::click());
    accessible(ui, &response, hint);
    ui.painter()
        .rect(button, 16, p.panel, p.border, StrokeKind::Inside);
    Icon::Down.paint(ui.painter(), button.center(), 18., p.accent);
    if count > 0 {
        let badge = Rect::from_center_size(button.center_top(), vec2(26., 16.));
        ui.painter().rect_filled(badge, 8, p.accent);
        ui.painter().text(
            badge.center(),
            Align2::CENTER_CENTER,
            count,
            bold(10.),
            p.bg,
        );
    }
    response
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .on_hover_text(hint)
        .clicked()
}
