use super::{RoomView, card};
use crate::{
    app::App,
    icons::Icon,
    style::{self, colors},
};
use bork_engine::{Command, PeerId, RoomSnapshot};
use eframe::egui::{self, Align, Align2, Layout, Rect, Sense, Ui, UiBuilder, vec2};

pub(crate) const SIDEBAR_WIDTH: f32 = 264.;
pub(crate) const MIN_TABS_WIDTH: f32 = 265.;
const FOOTER: f32 = 74.;
const PREVIEW_WIDTH: f32 = SIDEBAR_WIDTH - 26.;

impl App {
    pub(crate) fn leave_button(&mut self, ui: &mut Ui, room: &RoomSnapshot) {
        let lang = self.lang();
        let label = lang.t("离开房间", "Leave room");
        let leave = Icon::Back.button(ui, label);
        let confirm = self.room.chat.has_draft() || !room.chat.is_empty();
        if !confirm {
            if leave.clicked() {
                self.execute(Command::Leave);
            }
            return;
        }
        egui::Popup::from_toggle_button_response(&leave)
            .frame(style::popup_frame(ui.ctx()))
            .gap(6.)
            .show(|ui| {
                ui.set_width(246.);
                ui.vertical_centered(|ui| {
                    ui.add_space(14.);
                    ui.label(lang.t(
                        "离开后会清空本机聊天记录和草稿。",
                        "Leaving clears your local chat history and drafts.",
                    ));
                    ui.add_space(4.);
                });
                if card::option(ui, Icon::Back, label, true) {
                    ui.close();
                    self.execute(Command::Leave);
                }
                ui.add_space(6.);
            });
    }

    pub(crate) fn show_room(&mut self, ui: &mut Ui, frame: &eframe::Frame, tabs: Rect) {
        let state = self.state.clone();
        let Some(room) = state.room.as_ref() else {
            return;
        };
        // 弹出菜单会在处理按键的这一帧关闭。先判断 Esc 属于哪一层。
        let exit_on_escape = self.room.fullscreen
            && !egui::Popup::is_any_open(ui.ctx())
            && ui.memory(|m| m.top_modal_layer().is_none());
        let viewer = if self.room.fullscreen {
            self.fullscreen_panes(ui, room)
        } else if self.room.view != RoomView::Members {
            self.expanded_panes(ui, room)
        } else {
            self.room_panes(ui, room, tabs)
        };
        if self.room.selected.is_some() {
            self.viewer(&mut pane(ui, viewer), frame, room);
        }
        if exit_on_escape
            && ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape))
        {
            self.room.set_fullscreen(ui.ctx(), false);
        }
        #[cfg(windows)]
        self.source_picker(ui.ctx());
    }

    fn room_panes(&mut self, ui: &mut Ui, room: &RoomSnapshot, tabs: Rect) -> Rect {
        let area = ui.max_rect();
        let p = colors(ui);
        let (side, main) = area.split_left_right_at_x(area.left() + SIDEBAR_WIDTH);
        ui.painter().rect_filled(side, 0, p.surface);
        // macOS 的长房名和邀请按钮可以跨过侧栏右缘。
        let top = if cfg!(target_os = "macos") {
            side.top()
        } else {
            tabs.top()
        };
        ui.painter()
            .vline(side.right(), top..=side.bottom(), p.border);
        let mut list = self.call_bar(ui, side, room);
        list.min.y += 10.;
        let mut preview = Rect::NOTHING;
        if self.room.selected.is_some() {
            let height = (PREVIEW_WIDTH * 9. / 16.).min(list.height() * 0.45);
            preview = Rect::from_center_size(
                list.center_bottom() - vec2(0., height / 2.),
                vec2(PREVIEW_WIDTH, height),
            );
            list.max.y = preview.top() - 8.;
        }
        let recipient = self.members(&mut pane(ui, list), room);
        self.chat_pane(ui, main, Some(tabs), room, recipient);
        preview
    }

    fn chat_pane(
        &mut self,
        ui: &mut Ui,
        area: Rect,
        header: Option<Rect>,
        room: &RoomSnapshot,
        recipient: Option<PeerId>,
    ) {
        // 并排观看或放大界面时，标签随聊天栏下移，避免与标题栏的更新和窗口按钮重叠。
        let (mut tabs, body) = if let Some(row) = header.filter(|row| row.width() >= MIN_TABS_WIDTH)
        {
            (row, area)
        } else {
            let (tabs, body) = area.split_top_bottom_at_y(area.top() + 44.);
            ui.painter()
                .hline(tabs.x_range(), tabs.bottom() - 0.5, colors(ui).border);
            (tabs, body)
        };
        tabs.min.x += 7.;
        if self.room.fullscreen {
            let mut icons = ui.new_child(
                UiBuilder::new()
                    .max_rect(tabs)
                    .layout(Layout::right_to_left(Align::Center)),
            );
            icons.add_space(6.);
            if Icon::HideChat
                .button(&mut icons, self.lang().t("收起聊天", "Hide chat"))
                .clicked()
            {
                self.room.toggle_fullscreen_chat(ui.ctx());
                return;
            }
            tabs.max.x = icons.available_rect_before_wrap().right();
        }
        let margin = if area.width() < 440. { 12. } else { 18. };
        let width = (body.width() - margin * 2.).min(800.);
        let content = Rect::from_center_size(body.center(), vec2(width, body.height()));
        self.chat(ui, content, tabs, room, recipient);
    }

    fn call_bar(&mut self, ui: &mut Ui, area: Rect, room: &RoomSnapshot) -> Rect {
        let (rest, bar) = area.split_top_bottom_at_y(area.bottom() - FOOTER);
        self.controls(&mut pane(ui, bar), room);
        rest
    }

    fn fullscreen_panes(&mut self, ui: &mut Ui, room: &RoomSnapshot) -> Rect {
        let area = ui.max_rect();
        if !self.room.fullscreen_chat {
            return area;
        }
        let (watch, chat) = split_chat(area);
        let p = colors(ui);
        ui.painter().rect_filled(chat, 0, p.bg);
        ui.painter().vline(chat.left(), chat.y_range(), p.border);
        self.chat_pane(ui, chat, None, room, None);
        watch
    }

    fn expanded_panes(&mut self, ui: &mut Ui, room: &RoomSnapshot) -> Rect {
        let area = ui.max_rect();
        let collapsed = self.room.view == RoomView::VideoOnly;
        let (watch, chat) = if collapsed {
            (area, Rect::NOTHING)
        } else {
            split_chat(area)
        };
        let p = colors(ui);
        ui.painter().rect_filled(watch, 0, p.surface);
        if !collapsed {
            ui.painter().vline(chat.left(), chat.y_range(), p.border);
        }
        let (bar, screen) = self
            .call_bar(ui, watch, room)
            .split_top_bottom_at_y(area.top() + 44.);
        let target = self.watch_toolbar(ui, bar, room);
        if !collapsed {
            self.chat_pane(ui, chat, None, room, target);
        } else if let Some(id) = target {
            self.room.forget_draft(ui.ctx());
            self.room.chat.select(room, Some(id));
            self.room.toggle_video_chat(ui.ctx());
            ui.ctx().request_discard("展开选中的私聊");
        }
        screen.shrink2(vec2(14., 4.))
    }

    fn watch_toolbar(&mut self, ui: &mut Ui, bar: Rect, room: &RoomSnapshot) -> Option<PeerId> {
        let lang = self.lang();
        let mut row = ui.new_child(
            UiBuilder::new()
                .max_rect(bar.shrink2(vec2(12., 0.)))
                .layout(Layout::left_to_right(Align::Center)),
        );
        if toolbar_button(&mut row, Icon::Reduce, lang.t("收起画面", "Collapse video")).clicked()
        {
            self.room.view = RoomView::Members;
            self.room.members_open = false;
            ui.ctx().request_discard("将共享画面放回成员侧栏");
        }
        let count = room.members.len() + 1;
        let people = row
            .with_layout(Layout::right_to_left(Align::Center), |ui| {
                if self
                    .room
                    .selected
                    .is_some_and(|(owner, _)| owner != room.id)
                    && Icon::Expand
                        .sized(ui, lang.t("全屏", "Fullscreen"), colors(ui).muted, 34., 18.)
                        .clicked()
                {
                    self.room.set_fullscreen(ui.ctx(), true);
                }
                toolbar_button(ui, Icon::Members, &count.to_string())
            })
            .inner;
        let label = lang.t("成员", "Members");
        let people = people.on_hover_text(label);
        let mut open = self.room.members_open != people.clicked();
        // 列表用自己的开关，成员资料仍使用 egui 的菜单槽。选中私聊后立即把焦点还给输入框。
        let target = egui::Popup::from_response(&people)
            .open_bool(&mut open)
            .align(egui::RectAlign::BOTTOM_END)
            .gap(5.)
            .accessible_name(label)
            .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
            .frame(style::popup_frame(ui.ctx()).inner_margin(egui::Margin::symmetric(0, 10)))
            .show(|ui| {
                ui.set_width(SIDEBAR_WIDTH);
                ui.set_max_height((ui.ctx().content_rect().height() - 120.).min(480.));
                self.members(ui, room)
            })
            .and_then(|r| r.inner);
        self.room.members_open = open && target.is_none();
        target
    }
}

fn split_chat(area: Rect) -> (Rect, Rect) {
    let width = (area.width() * 0.37)
        .clamp(320., 390.)
        .min(area.width() - SIDEBAR_WIDTH);
    area.split_left_right_at_x(area.right() - width)
}

fn pane(ui: &mut Ui, rect: Rect) -> Ui {
    ui.new_child(
        UiBuilder::new()
            .max_rect(rect)
            .layout(Layout::top_down(Align::Min)),
    )
}

fn toolbar_button(ui: &mut Ui, icon: Icon, label: &str) -> egui::Response {
    let p = colors(ui);
    let text = ui
        .painter()
        .layout_no_wrap(label.into(), egui::FontId::proportional(13.), p.muted);
    let (rect, r) = ui.allocate_exact_size(vec2(42. + text.size().x, 34.), Sense::click());
    crate::icons::accessible(ui, &r, label);
    if r.hovered() || r.has_focus() {
        ui.painter().rect_filled(rect, 8., p.hover);
    }
    icon.paint(
        ui.painter(),
        rect.left_center() + vec2(16., 0.),
        17.,
        p.muted,
    );
    let at = Align2::RIGHT_CENTER
        .anchor_size(rect.right_center() - vec2(8., 0.), text.size())
        .min;
    ui.painter().galley(at, text, p.muted);
    r.on_hover_cursor(egui::CursorIcon::PointingHand)
}
