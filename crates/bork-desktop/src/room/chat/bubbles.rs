use super::message_id;
use crate::{
    app::App,
    room::{member_name, members},
    style::{self, Text, bold, colors},
};
use bork_engine::{ChatImage, ChatMessage, RoomSnapshot};
use chrono::{DateTime, Local};
use eframe::egui::{
    self, Align2, Color32, CornerRadius, FontId, Galley, Rect, Sense, Ui, UiBuilder, Vec2, vec2,
};

const PHOTO_WIDTH: f32 = 248.;
const TIME_SPACE: f32 = 40.;

impl App {
    pub(super) fn bubble(
        &mut self,
        ui: &mut Ui,
        room: &RoomSnapshot,
        message: &ChatMessage,
        grouped: bool,
        lang: Text,
    ) {
        let mine = message.author == room.id;
        let p = colors(ui);
        let width = ui.available_width();
        // 并排观看时优先给文件状态和时间留空间，左侧仍留出头像和间距。
        let max_width = (width * 0.79).floor().max(264.).min(width - 44.) - 22.;
        // 文本和图片尺寸在同一条消息中不变。屏外只复用行高，避免 egui 每帧保留整段历史的字形网格。
        let key = (
            message_id(message),
            grouped,
            max_width as u32,
            ui.painter().pixels_per_point().to_bits(),
        );
        if let Some(height) = self.room.chat.heights.get(&key).copied()
            && !ui.is_rect_visible(Rect::from_min_size(ui.cursor().min, vec2(width, height)))
        {
            self.room.chat.heights.set(key, height);
            ui.add_space(height);
            return;
        }
        let body = (!message.text.is_empty()).then(|| {
            ui.painter().layout(
                message.text.to_string(),
                FontId::proportional(14.),
                p.strong,
                max_width,
            )
        });
        let file = message
            .file
            .and_then(|id| room.transfers.iter().find(|t| t.id == id))
            .map(|item| self.file_bubble(ui, room, item, max_width, TIME_SPACE, lang));
        let attachment = if let Some(file) = &file {
            file.size
        } else {
            message
                .image
                .as_ref()
                .map_or(Vec2::ZERO, |photo| photo_size(photo, max_width))
        };
        let ink = members::member_color(ui, message.author);
        let name = (!mine && !grouped && message.peer.is_none()).then(|| {
            // 单独发图时，时间贴在图片上。长昵称不能把时间挤到图外。
            let limit = if attachment.x > 0. {
                attachment.x
            } else {
                max_width
            };
            let sender = member_name(
                room,
                self.state.local.nickname(),
                message.author,
                &message.nickname,
            );
            style::truncate_job(ui, sender.job(bold(12.), ink, p.muted), limit)
        });
        let size = bubble_size(name.as_deref(), body.as_deref(), attachment, max_width);
        self.room.chat.heights.set(key, size.y);
        let (row, _) = ui.allocate_exact_size(vec2(width, size.y), Sense::hover());
        if !ui.is_rect_visible(row) {
            return;
        }
        let mut bubble = ui.new_child(UiBuilder::new().id_salt(message_id(message)).max_rect(row));
        let ui = &mut bubble;
        let x = if mine {
            row.right() - size.x - 9.
        } else if message.peer.is_some() {
            row.left() + 9.
        } else {
            row.left() + 36.
        };
        let rect = Rect::from_min_size(egui::pos2(x, row.top()), size);
        background(ui, rect, mine, grouped);
        let mut at = rect.min + vec2(11., 7.);
        if let Some(name) = name {
            let avatar = row.left_top() + vec2(14., 15.);
            members::avatar(ui, avatar, message.author, name.text(), 14.);
            let height = name.size().y;
            ui.painter().galley(at, name, ink);
            at.y += height + 3.;
        }
        if let Some(file) = file {
            self.chat_file(ui, rect, at, room, file, lang);
        } else if let Some(photo) = &message.image {
            let area = Rect::from_min_size(at, vec2(rect.width() - 22., attachment.y));
            if ui.is_rect_visible(area) {
                self.room
                    .chat
                    .photos
                    .thumbnail(ui, message_id(message), photo, area, lang);
            }
            at.y += attachment.y + 6.;
        }
        if let Some(body) = body {
            let bounds = Rect::from_min_size(at, body.size());
            ui.place(bounds, egui::Label::new(body).selectable(true))
                .context_menu(|ui| {
                    if ui.button(lang.t("复制消息", "Copy message")).clicked() {
                        ui.ctx().copy_text(message.text.to_string());
                        ui.close();
                    }
                });
        }
        clock(ui, rect, message, mine);
    }
}

fn photo_size(photo: &ChatImage, width: f32) -> Vec2 {
    let size = vec2(photo.width as f32, photo.height as f32);
    let ratio = (vec2(width.min(PHOTO_WIDTH), 170.) / size)
        .min_elem()
        .min(1.);
    (size * ratio).max(vec2(82., 54.)).ceil()
}

fn bubble_size(
    name: Option<&Galley>,
    body: Option<&Galley>,
    attachment: Vec2,
    max_width: f32,
) -> Vec2 {
    let mut size = attachment;
    if let Some(name) = name {
        size.x = size.x.max(name.size().x);
        size.y += name.size().y + 3.;
    }
    if let Some(text) = body {
        size.x = size.x.max(text.size().x);
        size.y += text.size().y;
        if attachment.y > 0. {
            size.y += 6.;
        }
        // 时间尽量跟在最后一行的右侧。长句占满气泡时，给时间单独留一行。
        let with_time = text.rows.last().map_or(0., |line| line.rect().width()) + TIME_SPACE;
        if with_time > max_width {
            size.y += 13.;
        } else {
            size.x = size.x.max(with_time);
        }
    }
    size.ceil() + vec2(22., 14.)
}

fn background(ui: &Ui, rect: Rect, mine: bool, grouped: bool) {
    let fill = match (mine, ui.visuals().dark_mode) {
        (true, true) => Color32::from_rgb(39, 56, 89),
        (true, false) => Color32::from_rgb(208, 225, 255),
        (false, true) => Color32::from_rgb(30, 34, 42),
        (false, false) => Color32::WHITE,
    };
    let mut rounding = CornerRadius::same(13);
    if mine {
        rounding.se = 4;
        if grouped {
            rounding.ne = 4;
        }
    } else {
        rounding.sw = 4;
        if grouped {
            rounding.nw = 4;
        }
    }
    ui.painter().rect_filled(rect, rounding, fill);
}

fn clock(ui: &Ui, rect: Rect, message: &ChatMessage, mine: bool) {
    let p = colors(ui);
    let time =
        DateTime::from_timestamp_millis(message.sent_at).map(|utc| utc.with_timezone(&Local));
    let stamp = time.map_or_else(|| "–:–".into(), |time| time.format("%H:%M").to_string());
    let mut at = rect.right_bottom() - vec2(10., 6.);
    let mut ink = if mine { p.emphasized } else { p.muted };
    if message.image.is_some() && message.text.is_empty() {
        at -= vec2(10., 8.);
        let tag = Rect::from_center_size(at - vec2(14., 6.), vec2(39., 17.));
        ui.painter()
            .rect_filled(tag, 9, Color32::from_black_alpha(140));
        ink = Color32::WHITE;
    }
    let bounds = ui
        .painter()
        .text(at, Align2::RIGHT_BOTTOM, stamp, FontId::monospace(10.), ink);
    ui.interact(bounds, ui.scope_id().with("time"), Sense::hover())
        .on_hover_ui(|ui| {
            if let Some(time) = time {
                ui.label(time.format("%Y-%m-%d %H:%M:%S").to_string());
            }
            if !message.nickname.is_empty() {
                ui.label(&*message.nickname);
            }
            ui.monospace(message.author.to_string());
        });
}
