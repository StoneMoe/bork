use super::{MemberName, RoomView, members::avatar, owners, short_id};
use crate::{
    app::App,
    icons::{Icon, accessible},
    style,
};
use bork_engine::{PeerId, RoomSnapshot, Screen};
use eframe::egui::{self, Color32, Rect, Response, Sense, Ui, vec2};
use std::{sync::Arc, time::Duration};

fn shared_screen(room: &RoomSnapshot, owner: PeerId) -> Option<Screen> {
    if owner == room.id {
        room.share.screen
    } else {
        room.members.iter().find(|m| m.id == owner)?.screen
    }
}

impl App {
    pub(super) fn viewer(&mut self, ui: &mut Ui, frame: &eframe::Frame, room: &RoomSnapshot) {
        let Some((owner, _)) = self.room.selected else {
            return;
        };
        let full = self.room.fullscreen;
        let (_, bounds) = ui.allocate_space(ui.available_size());
        let rect = if full || self.room.view == RoomView::Members {
            bounds
        } else {
            expanded_rect(bounds, shared_screen(room, owner))
        };
        let radius = if full { 0 } else { VIEWER_RADIUS };
        ui.painter().rect_filled(rect, radius, BLACK);
        if let Some(text) = self.paint_video(ui, frame, room, owner, rect, radius) {
            video_notice(ui, rect, text);
        } else if owner != room.id && ui.is_rect_visible(rect) {
            crate::window::mark_remote_video_visible(ui.ctx());
        }
        self.video_controls(ui, room, owner, rect);
    }

    fn paint_video(
        &mut self,
        ui: &Ui,
        frame: &eframe::Frame,
        room: &RoomSnapshot,
        owner: PeerId,
        rect: Rect,
        radius: u8,
    ) -> Option<&'static str> {
        let lang = self.lang();
        let output = match (&mut self.room.player, frame.wgpu_render_state()) {
            (Some(player), Some(render)) => player.update(render),
            _ => Err(()),
        };
        let message = match output {
            Ok(Some(surface)) => {
                surface.paint(ui, rect, radius);
                #[cfg(feature = "screenshots")]
                self.preview.video_ready();
                room.members
                    .iter()
                    .any(|m| m.id == owner && m.rtt.is_none())
                    .then(|| lang.t("正在恢复画面…", "Reconnecting video…"))
            }
            Ok(None) if owner == room.id => Some(lang.t("准备预览…", "Preparing preview…")),
            Ok(None) => Some(lang.t("接收画面…", "Waiting for video…")),
            Err(()) => Some(lang.t(
                "无法解码画面，语音通话仍可用",
                "Cannot decode video. Voice remains connected.",
            )),
        };
        if shared_screen(room, owner).is_some_and(|s| s.paused) {
            Some(lang.t(
                "带宽不足，稍后自动恢复",
                "Low bandwidth · Resumes automatically.",
            ))
        } else {
            message
        }
    }

    fn video_controls(&mut self, ui: &mut Ui, room: &RoomSnapshot, owner: PeerId, rect: Rect) {
        let lang = self.lang();
        let full = self.room.fullscreen;
        let preview = !full && self.room.view == RoomView::Members;
        let remote = owner != room.id;
        // 先注册画面，再注册底栏控件。点分享者或全屏按钮不能同时触发放大。
        let picture = ui.interact(rect, ui.scope_id().with("picture"), Sense::CLICK);
        let mut left = control_bar(rect, full);
        let buttons = self.video_buttons(ui, &mut left, preview, remote);
        // 放大后也只让左下角的分享者按钮响应点击，避免空白区域挡住双击全屏。
        left.max.x = left.right().min(left.left() + 224.);
        let sharers = owners(room);
        let menu = sharers.len() > 1;
        let sense = if menu { Sense::click() } else { Sense::hover() };
        let pick = ui.interact(left, ui.scope_id().with("sharer"), sense);
        let popup = egui::Popup::from_toggle_button_response(&pick);
        let pinned = preview || pick.has_focus() || popup.is_open();
        let opacity = bar_opacity(ui, rect, full, pinned, &buttons);
        if opacity > 0. {
            ui.multiply_opacity(opacity);
            shade(ui, rect, full);
            for button in buttons.iter().flatten() {
                button.paint(ui);
            }
            owner_label(ui, self.display_name(room, owner), &pick, menu, lang);
        }
        if menu {
            let label = lang.t("选择要观看的屏幕分享者", "Choose a screen");
            let opened = pick.clicked();
            pick.on_hover_cursor(egui::CursorIcon::PointingHand);
            popup
                .align(egui::RectAlign::TOP_START)
                .gap(5.)
                .frame(style::popup_frame(ui.ctx()).inner_margin(5))
                .accessible_name(label)
                .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
                .show(|ui| self.sharer_menu(ui, room, sharers, owner, opened));
        }
        let [full_clicked, other_clicked] =
            buttons.map(|b| b.is_some_and(|b| b.response.clicked()));
        if full_clicked || (remote && !preview && picture.double_clicked()) {
            self.room.set_fullscreen(ui.ctx(), !full);
        } else if preview {
            self.preview_action(ui, picture, other_clicked);
        } else if other_clicked {
            self.room.toggle_fullscreen_chat(ui.ctx());
        }
    }

    fn video_buttons(
        &self,
        ui: &Ui,
        left: &mut Rect,
        preview: bool,
        remote: bool,
    ) -> [Option<VideoButton>; 2] {
        let lang = self.lang();
        let mut button = |icon, label| Some(VideoButton::new(ui, left, icon, label));
        if preview {
            let full = if remote {
                button(Icon::Expand, lang.t("全屏", "Fullscreen"))
            } else {
                None
            };
            let expand = button(Icon::Enlarge, lang.t("放大", "Expand"));
            return [full, expand];
        }
        if !self.room.fullscreen {
            return [None, None];
        }
        let exit = button(
            Icon::Shrink,
            lang.t("退出全屏  Esc", "Exit fullscreen  Esc"),
        );
        let chat = if self.room.fullscreen_chat {
            None
        } else {
            button(Icon::Chat, lang.t("聊天", "Chat"))
        };
        [exit, chat]
    }

    fn preview_action(&mut self, ui: &Ui, picture: Response, expand: bool) {
        if expand || picture.clicked() {
            self.room.view = RoomView::VideoWithChat;
            ui.ctx().request_discard("在房间窗口内放大共享画面");
        }
        if picture.hovered() {
            ui.painter().rect_stroke(
                picture.rect,
                VIEWER_RADIUS,
                (1., style::colors(ui).accent),
                egui::StrokeKind::Inside,
            );
        }
        picture
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .on_hover_text(self.lang().t("在窗口内放大", "Expand in window"));
    }

    fn sharer_menu(
        &mut self,
        ui: &mut Ui,
        room: &RoomSnapshot,
        sharers: Vec<(PeerId, [u8; 16])>,
        owner: PeerId,
        opened: bool,
    ) {
        let p = style::colors(ui);
        let entries: Vec<_> = sharers
            .into_iter()
            .map(|(id, stream)| {
                let name = self.display_name(room, id);
                (id, stream, name.job(style::bold(12.), p.strong, p.muted))
            })
            .collect();
        ui.set_width(224.);
        ui.spacing_mut().item_spacing.y = 0.;
        egui::ScrollArea::vertical()
            .max_height(6. * ROW_HEIGHT)
            .show(ui, |ui| {
                for &(id, stream, ref name) in &entries {
                    let duplicate = id != room.id
                        && entries
                            .iter()
                            .any(|(other, _, n)| *other != id && n.text == name.text);
                    let selected = id == owner;
                    let row = sharer_row(ui, id, name, duplicate, selected);
                    if opened && selected {
                        row.scroll_to_me(Some(egui::Align::Center));
                    }
                    if row.clicked() {
                        ui.close();
                        if !selected {
                            self.room
                                .select(&self.engine, room.id, Some((id, stream)), ui.ctx());
                        }
                    }
                }
            });
    }
}

const VIEWER_RADIUS: u8 = 12;
const MIN_VIEWER_SIZE: egui::Vec2 = vec2(220., 124.);
const BLACK: Color32 = Color32::from_rgb(8, 9, 13);
const ROW_HEIGHT: f32 = 42.;

fn video_notice(ui: &Ui, rect: Rect, text: &str) {
    let mut job = egui::text::LayoutJob::simple(
        text.to_owned(),
        egui::FontId::proportional(12.),
        Color32::WHITE,
        rect.width() - 24.,
    );
    job.halign = egui::Align::Center;
    let note = ui.painter().layout_job(job);
    let mut area = Rect::from_center_size(rect.center(), note.size());
    // 缩略图上的两行提示不能挡住底部的分享者名称。
    let overlap = (area.bottom() - (rect.bottom() - 50.)).max(0.);
    area = area.translate(vec2(0., -overlap));
    ui.painter()
        .rect_filled(area.expand(7.), 6, Color32::from_black_alpha(158));
    ui.painter().galley(area.center_top(), note, Color32::WHITE);
}

fn expanded_rect(bounds: Rect, screen: Option<Screen>) -> Rect {
    let aspect = screen.map_or(16. / 9., |s| s.format.width as f32 / s.format.height as f32);
    let height = (bounds.width() / aspect).min(bounds.height());
    // 给竖屏和超宽屏的分享者菜单留出空间。视频始终按实际比例居中。
    let size = vec2(height * aspect, height)
        .max(MIN_VIEWER_SIZE)
        .min(bounds.size());
    Rect::from_center_size(bounds.center(), size)
}

fn control_bar(rect: Rect, full: bool) -> Rect {
    let inset = if full { 14. } else { 5. };
    let height = if full { 38. } else { 30. };
    Rect::from_min_max(
        rect.left_bottom() + vec2(inset, -inset - height),
        rect.right_bottom() - vec2(inset, inset),
    )
}

fn bar_opacity(
    ui: &Ui,
    rect: Rect,
    full: bool,
    pinned: bool,
    buttons: &[Option<VideoButton>],
) -> f32 {
    let focused = buttons.iter().flatten().any(|b| b.response.has_focus());
    let visible = pinned || focused || controls_visible(ui, rect, control_bar(rect, full));
    ui.ctx()
        .animate_bool_with_time(ui.scope_id().with("video-bar"), visible, 0.14)
}

fn controls_visible(ui: &Ui, rect: Rect, bar: Rect) -> bool {
    if ui.rect_contains_pointer(bar) {
        return true;
    }
    if !ui.rect_contains_pointer(rect) {
        return false;
    }
    let idle = ui.input(|i| {
        i.pointer
            .time_since_last_movement()
            .min(i.pointer.time_since_last_click())
    });
    let remaining = 2. - idle;
    if remaining <= 0. {
        return false;
    }
    // 静止画面不一定有下一帧，只在底栏需要隐藏时唤醒界面。
    ui.ctx()
        .request_repaint_after(Duration::from_secs_f32(remaining));
    true
}

struct VideoButton {
    icon: Option<Icon>,
    text: Arc<egui::Galley>,
    response: Response,
}

impl VideoButton {
    fn new(ui: &Ui, left: &mut Rect, icon: Icon, label: &str) -> Self {
        let large = left.height() > 30.;
        let font = egui::FontId::proportional(if large { 14. } else { 12. });
        let text = ui
            .painter()
            .layout_no_wrap(label.into(), font, Color32::WHITE);
        // 英文按钮在窄预览中只显示文字，给分享者名称和切换箭头留出位置。
        let icon = (large || text.size().x <= 32.).then_some(icon);
        let padding = match (large, icon.is_some()) {
            (true, _) => 42.,
            (false, true) => 30.,
            (false, false) => 14.,
        };
        let width = text.size().x + padding;
        let (rest, target) = left.split_left_right_at_x(left.right() - width);
        *left = rest;
        let response = ui.interact(target, ui.scope_id().with(label), Sense::click());
        accessible(ui, &response, label);
        Self {
            icon,
            text,
            response: response.on_hover_cursor(egui::CursorIcon::PointingHand),
        }
    }

    fn paint(&self, ui: &Ui) {
        let rect = self.response.rect;
        if self.response.hovered() || self.response.has_focus() {
            ui.painter()
                .rect_filled(rect, 6, Color32::from_white_alpha(48));
        }
        let mut at = rect.center() - self.text.size() / 2.;
        if let Some(icon) = self.icon {
            let large = rect.height() > 30.;
            let (pad, size) = if large { (10., 18.) } else { (5., 16.) };
            let center = rect.left_center() + vec2(pad + size / 2., 0.);
            icon.paint(ui.painter(), center, size, Color32::WHITE);
            at.x = rect.right() - pad - self.text.size().x;
        }
        ui.painter().galley(at, self.text.clone(), Color32::WHITE);
    }
}

fn owner_label(ui: &Ui, mut shown: MemberName, pick: &Response, menu: bool, lang: style::Text) {
    let mut area = pick.rect;
    let title = shown.to_string();
    if menu {
        accessible(
            ui,
            pick,
            &format!("{} · {title}", lang.t("切换分享者", "Choose a screen")),
        );
        if pick.hovered() || pick.has_focus() {
            ui.painter()
                .rect_filled(area, 6, Color32::from_white_alpha(48));
        }
        area.max.x -= 20.;
    }
    if area.width() > 140. || (area.width() > 80. && shown.suffix.is_empty()) {
        Icon::Display.paint(
            ui.painter(),
            area.left_center() + vec2(13., 0.),
            16.,
            Color32::WHITE,
        );
        area.min.x += 21.;
    }
    area = area.shrink2(vec2(5., 0.));
    let white = Color32::WHITE;
    let layout = |label: &MemberName| {
        let job = label.job(style::bold(12.), white, white.gamma_multiply(0.7));
        style::truncate_job(ui, job, area.width())
    };
    let mut name = layout(&shown);
    if name.elided {
        pick.clone().on_hover_text(title);
        // 只有完整显示名放不下时才缩短昵称，优先保留短编号。
        if !shown.suffix.is_empty() {
            shown.nickname = format!("{:.2}", shown.nickname);
            name = layout(&shown);
        }
    }
    let at = area.left_center() - vec2(0., name.size().y / 2.);
    if menu {
        Icon::Down.paint(
            ui.painter(),
            area.left_center() + vec2(name.size().x + 11., 0.),
            15.,
            white,
        );
    }
    ui.painter().galley(at, name, white);
}

fn shade(ui: &Ui, rect: Rect, full: bool) {
    let mut fade = rect;
    fade.min.y = fade.max.y - if full { 86. } else { 60. };
    let shadow = Color32::from_black_alpha(196);
    if !full {
        // egui 将圆角半径限制在矩形高度的一半。底边留出完整直径，避免遮罩越过画面。
        let corners = egui::CornerRadius {
            sw: VIEWER_RADIUS,
            se: VIEWER_RADIUS,
            ..Default::default()
        };
        let bottom = fade.bottom() - 2. * f32::from(VIEWER_RADIUS);
        let (top, edge) = fade.split_top_bottom_at_y(bottom);
        ui.painter().rect_filled(edge, corners, shadow);
        fade = top;
    }
    style::fade(ui.painter(), fade, Color32::TRANSPARENT, shadow, true);
}

fn sharer_row(
    ui: &mut Ui,
    id: PeerId,
    name: &egui::text::LayoutJob,
    duplicate: bool,
    selected: bool,
) -> egui::Response {
    let p = style::colors(ui);
    let (row, _) = ui.allocate_exact_size(vec2(ui.available_width(), ROW_HEIGHT), Sense::hover());
    let r = ui.interact(row, ui.scope_id().with(id), Sense::click());
    let hover = r.hovered() || r.has_focus();
    if hover || selected {
        let fill = p.accent.gamma_multiply(if hover { 0.14 } else { 0.08 });
        ui.painter().rect_filled(row.shrink(1.), 7, fill);
    }
    avatar(ui, row.left_center() + vec2(22., 0.), id, &name.text, 14.);
    if selected {
        Icon::Check.paint(
            ui.painter(),
            row.right_center() - vec2(19., 0.),
            16.,
            p.accent,
        );
    }
    let at = row.left_center() + vec2(45., 0.);
    let label = if duplicate {
        let hint = short_id(id);
        ui.painter().text(
            at + vec2(0., 8.),
            egui::Align2::LEFT_CENTER,
            &hint,
            egui::FontId::monospace(10.),
            p.muted,
        );
        format!("{}, {hint}", name.text)
    } else {
        name.text.clone()
    };
    let title = style::truncate_job(ui, name.clone(), row.width() - 80.);
    let elided = title.elided;
    let center = at - vec2(0., if duplicate { 7. } else { 0. });
    ui.painter()
        .galley(center - vec2(0., title.size().y / 2.), title, p.strong);
    r.widget_info(|| {
        egui::WidgetInfo::selected(egui::Role::RadioButton, ui.is_enabled(), selected, &label)
    });
    let r = r.on_hover_cursor(egui::CursorIcon::PointingHand);
    if elided {
        r.on_hover_text(name.clone())
    } else {
        r
    }
}
