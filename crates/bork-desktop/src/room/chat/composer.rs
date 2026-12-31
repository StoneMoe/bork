use super::{
    Conversation, editor,
    photos::{self, Photos},
};
use crate::{
    app::App,
    icons::{Icon, accessible},
    room::card,
    style::{self, Text, colors},
};
use bork_engine::{ChatImage, Command, MAX_CHAT_CHARS, RoomSnapshot};
use eframe::egui::{
    self, Align2, Event, FontId, ImeEvent, Key, KeyboardShortcut, Modifiers, Rect, Sense,
    StrokeKind, Ui, UiBuilder, vec2,
};

impl App {
    pub(super) fn compose(
        &mut self,
        ui: &mut Ui,
        content: &mut Rect,
        room: &RoomSnapshot,
        lang: Text,
    ) -> bool {
        let target = self.room.chat.peer.map(|id| {
            let mut name = self.room.chat.name(room, self.state.local.nickname(), id);
            if !name.suffix.is_empty() && content.width() < 370. {
                name.nickname = format!("{:.3}", name.nickname);
                format!("{}{name}", lang.t("仅发给", "To "))
            } else {
                format!("{}{name}", lang.t("仅发送给", "Message only "))
            }
        });
        let chat = &mut self.room.chat.active;
        chat.cancel_photo(ui);
        let job = chat.attachment.clone();
        let result = job.as_ref().and_then(|a| a.get());
        let ready = result.and_then(|image| image.as_ref().ok());
        let (left, padding) = if ready.is_some() {
            (85., 17.)
        } else {
            (46., 12.)
        };
        let input = chat.input_rect(ui, content, left, padding);
        let status = job.is_some() && ready.is_none();
        let hint = if job.is_some() {
            lang.t("添加说明…", "Add a caption…")
        } else {
            target
                .as_deref()
                .unwrap_or(lang.t("发送到房间", "Message the room"))
        };
        let (frame, enter) = chat.draft_frame(ui, content, input, padding, status, hint);
        let bottom = frame.bottom() - padding - 10.;
        if let Some((photo, texture)) = ready {
            let thumb =
                Rect::from_center_size(egui::pos2(frame.left() + 40., bottom), vec2(60., 38.));
            if photos::preview(ui, thumb, texture, lang) {
                self.room.chat.photos.expand(ui.ctx(), photo.clone());
            }
            chat.remove_button(ui, thumb.right_top() + vec2(0., 3.), lang);
        } else {
            if status {
                chat.photo_status(ui, frame, lang, result.is_none());
            }
            if self.attach(ui, egui::pos2(frame.left() + 22., bottom), room, lang) {
                return true;
            }
        }
        let at = egui::pos2(frame.right() - 23., bottom);
        let image = ready.map(|(photo, _)| photo);
        self.submit(ui, at, enter, room, image, lang)
    }

    fn submit(
        &mut self,
        ui: &mut Ui,
        at: egui::Pos2,
        enter: bool,
        room: &RoomSnapshot,
        image: Option<&ChatImage>,
        lang: Text,
    ) -> bool {
        let peer = self.room.chat.peer;
        let chat = &self.room.chat.active;
        let image = chat.attachment.as_ref().and(image);
        let valid = match image {
            Some(_) => true,
            None => chat.attachment.is_none() && !chat.text.trim().is_empty(),
        };
        let enabled = ui.is_enabled()
            && valid
            && !chat.composing
            && chat.text.trim().chars().count() <= MAX_CHAT_CHARS;
        let clicked = send(ui, at, enabled, lang);
        if !enabled || !(enter || clicked) {
            return false;
        }
        let command = Command::SendChat {
            room: room.id,
            peer,
            text: chat.text.trim().to_owned(),
            image: image.cloned(),
        };
        if !self.execute(command) {
            return false;
        }
        self.room.chat.active.text.clear();
        self.room.chat.active.attachment = None;
        self.room.forget_draft(ui.ctx());
        ui.memory_mut(|m| m.request_focus(editor()));
        true
    }

    fn attach(&mut self, ui: &mut Ui, at: egui::Pos2, room: &RoomSnapshot, lang: Text) -> bool {
        let rect = Rect::from_center_size(at, vec2(34., 34.));
        let mut button = ui.new_child(UiBuilder::new().id_salt("attach").max_rect(rect));
        let label = lang.t("发送图片或文件", "Send a photo or files");
        if self.room.chat.active.busy() {
            button.disable();
        }
        let r = Icon::Attach.sized(&mut button, label, colors(ui).muted, 34., 21.);
        if !r.enabled() {
            return false;
        }
        let peer = self.room.chat.peer;
        let width = card::width(ui.ctx(), 188.);
        egui::Popup::from_toggle_button_response(&r)
            .align(egui::RectAlign::TOP_START)
            .gap(9.)
            .width(width)
            .frame(style::popup_frame(ui.ctx()))
            .accessible_name(label)
            .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
            .show(|ui| {
                ui.set_width(width);
                ui.spacing_mut().item_spacing.y = 0.;
                ui.add_space(6.);
                if card::option(ui, Icon::Photo, lang.t("发送图片", "Send a photo"), true) {
                    ui.close();
                    self.room.chat.active.pick(ui, lang);
                }
                let sent =
                    if card::option(ui, Icon::Document, lang.t("发送文件", "Send files"), true)
                    {
                        ui.close();
                        let target = peer.map_or_else(
                            || lang.t("所有人", "everyone").to_owned(),
                            |id| self.display_name(room, id).to_string(),
                        );
                        let title = format!("{} {target}", lang.t("发送文件给", "Send files to"));
                        self.send_files(room.id, peer, &title)
                    } else {
                        false
                    };
                ui.add_space(6.);
                sent
            })
            .is_some_and(|out| out.inner)
    }
}

impl Conversation {
    fn draft_frame(
        &mut self,
        ui: &mut Ui,
        content: &mut Rect,
        input: Rect,
        padding: f32,
        status: bool,
        hint: &str,
    ) -> (Rect, bool) {
        let p = colors(ui);
        let counter = if self.text.trim().chars().count() >= MAX_CHAT_CHARS - 100 {
            16.
        } else {
            0.
        };
        let mut frame = *content;
        frame.min.y = input.top() - padding - counter - if status { 26. } else { 0. };
        content.max.y = frame.top();
        let focused = ui.memory(|m| m.has_focus(editor()));
        let stroke = if focused {
            p.hairline(p.accent.gamma_multiply(0.56))
        } else {
            p.border
        };
        let fill = if ui.visuals().dark_mode {
            p.panel
        } else {
            egui::Color32::WHITE
        };
        ui.painter()
            .rect(frame, 13, fill, stroke, StrokeKind::Inside);
        let enter = self.edit(ui, input, hint);
        if counter > 0. {
            let count = self.text.trim().chars().count();
            let ink = if count > MAX_CHAT_CHARS {
                p.danger
            } else {
                p.faint
            };
            ui.painter().text(
                input.right_top() - vec2(0., 3.),
                Align2::RIGHT_BOTTOM,
                format!("{count} / {MAX_CHAT_CHARS}"),
                FontId::monospace(10.),
                ink,
            );
        }
        (frame, enter)
    }

    fn input_rect(&self, ui: &Ui, bounds: &Rect, left: f32, padding: f32) -> Rect {
        let width = bounds.width() - left - 50.;
        let galley = ui.painter().layout(
            self.text.clone(),
            FontId::proportional(14.),
            colors(ui).text,
            width,
        );
        let height = galley
            .rows
            .get(4)
            .map_or(galley.size().y, |row| row.rect().bottom())
            .max(20.);
        Rect::from_min_size(
            bounds.left_bottom() + vec2(left, -padding - height),
            vec2(width, height),
        )
    }

    fn edit(&mut self, ui: &mut Ui, rect: Rect, hint: &str) -> bool {
        // 单行时扩大可点击区域。提示、光标和正文使用同一行的中心。
        let field_rect = if rect.height() <= 20. {
            rect.expand2(vec2(0., 10.))
        } else {
            rect
        };
        let mut field = ui.new_child(UiBuilder::new().id_salt("composer").max_rect(field_rect));
        field.spacing_mut().item_spacing.y = 0.;
        let input = egui::ScrollArea::vertical()
            .min_scrolled_height(field_rect.height())
            .auto_shrink([false, false])
            .show(&mut field, |ui| {
                let font = FontId::proportional(14.);
                ui.add(
                    egui::TextEdit::multiline(&mut self.text)
                        .id(editor())
                        .hint_text(style::truncated(
                            ui,
                            hint,
                            font.clone(),
                            colors(ui).muted,
                            rect.width(),
                        ))
                        .font(font)
                        .frame(egui::Frame::NONE)
                        .min_size(field_rect.size())
                        .align(Align2::LEFT_CENTER)
                        .desired_rows(1)
                        .return_key(KeyboardShortcut::new(Modifiers::SHIFT, Key::Enter)),
                )
            })
            .inner;
        if !input.has_focus() {
            self.composing = false;
            return false;
        }
        let (send, pasted) = ui.input(|i| {
            let mut enter = false;
            let mut pasted = None;
            // 有些输入法会在候选词确认和回车按下时提交同一帧的事件。
            let mut ime = self.composing;
            for event in &i.events {
                match event {
                    Event::Ime(ImeEvent::Preedit { text, .. }) => {
                        self.composing = !text.is_empty();
                        ime |= self.composing;
                    }
                    Event::Ime(ImeEvent::Commit(_)) => {
                        self.composing = false;
                        ime = true;
                    }
                    Event::Key {
                        key: Key::Enter,
                        pressed: true,
                        repeat: false,
                        modifiers,
                        ..
                    } if modifiers.is_none() => enter = true,
                    Event::PasteImage(image) => pasted = Some(image.clone()),
                    _ => {}
                }
            }
            (enter && !ime, pasted)
        });
        if let Some(image) = pasted {
            if !self.busy() {
                self.attachment = Some(Photos::pasted(ui.ctx(), image));
            }
            return false;
        }
        send
    }

    fn busy(&self) -> bool {
        self.attachment
            .as_ref()
            .is_some_and(|job| job.get().is_none())
    }

    fn cancel_photo(&mut self, ui: &Ui) {
        if self.attachment.is_none() || self.composing || egui::Popup::is_any_open(ui.ctx()) {
            return;
        }
        // egui 在布局前处理 Esc 并清除焦点。预览和其他弹窗要先处理自己的关闭操作。
        if ui.memory(|m| m.had_focus_last_frame(editor()) && m.top_modal_layer().is_none())
            && ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape))
        {
            self.attachment = None;
            ui.memory_mut(|m| m.request_focus(editor()));
        }
    }

    fn pick(&mut self, ui: &mut Ui, lang: Text) {
        if let Some(path) = rfd::FileDialog::new()
            .set_title(lang.t("选择图片", "Choose image"))
            .add_filter("JPEG / PNG", &["jpg", "jpeg", "png"])
            .pick_file()
        {
            self.attachment = Some(Photos::picking(ui.ctx(), path));
            ui.memory_mut(|m| m.request_focus(editor()));
        }
    }

    fn photo_status(&mut self, ui: &mut Ui, rect: Rect, lang: Text, busy: bool) {
        let p = colors(ui);
        let at = rect.left_top() + vec2(13., 17.);
        let (note, color) = if busy {
            (lang.t("正在处理图片…", "Preparing image…"), p.muted)
        } else {
            (
                lang.t(
                    "图片过大或无法读取，请选择 JPEG 或 PNG",
                    "Image too large or unreadable. Try JPEG or PNG",
                ),
                p.danger,
            )
        };
        let label = crate::style::truncated(
            ui,
            note,
            FontId::proportional(11.),
            color,
            rect.right() - at.x - 32.,
        );
        ui.painter()
            .galley(at - vec2(0., label.size().y / 2.), label, color);
        self.remove_button(ui, rect.right_top() + vec2(-20., 17.), lang);
    }

    fn remove_button(&mut self, ui: &Ui, at: egui::Pos2, lang: Text) {
        let p = colors(ui);
        let label = lang.t("移除图片", "Remove image");
        let rect = Rect::from_center_size(at, vec2(22., 22.));
        let r = ui.interact(rect, editor().with("remove"), Sense::click());
        accessible(ui, &r, label);
        let fill = if r.hovered() || r.has_focus() {
            p.danger
        } else {
            p.muted
        };
        ui.painter().circle_filled(at, 9., fill);
        Icon::Close.paint(ui.painter(), at, 16., p.bg);
        if r.on_hover_text(format!("{label} · Esc"))
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .clicked()
        {
            self.attachment = None;
            ui.memory_mut(|m| m.request_focus(editor()));
        }
    }
}

fn send(ui: &mut Ui, center: egui::Pos2, enabled: bool, lang: Text) -> bool {
    let p = colors(ui);
    let hint = lang.t(
        "Enter 发送 · Shift+Enter 换行",
        "Enter to send · Shift+Enter for a new line",
    );
    let rect = Rect::from_center_size(center, vec2(34., 34.));
    let sense = if enabled {
        Sense::click()
    } else {
        Sense::hover()
    };
    let r = ui.interact(rect, editor().with("send"), sense);
    accessible(ui, &r, hint);
    let (fill, ink) = if enabled {
        (if r.hovered() { p.emphasized } else { p.accent }, p.bg)
    } else {
        (p.contrast.gamma_multiply(0.055), p.faint)
    };
    ui.painter().circle_filled(rect.center(), 16., fill);
    Icon::Send.paint(ui.painter(), center - vec2(0.5, -0.5), 17., ink);
    let r = r.on_hover_text(hint);
    enabled && r.on_hover_cursor(egui::CursorIcon::PointingHand).clicked()
}
