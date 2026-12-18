use super::{
    card::{self, action},
    display_name, folder,
    members::{avatar, connection_status},
};
use crate::{
    app::App,
    icons::{Icon, accessible},
    style::{self, Text, bold, colors, truncated},
};
use bork_engine::{Command, FileError, FileStatus, Member, RoomSnapshot, Transfer};
use eframe::egui::{
    self, Align, Align2, FontId, Layout, Rect, RichText, Sense, Ui, UiBuilder, vec2,
};
use rfd::FileDialog;

impl App {
    pub(super) fn files(&mut self, r: &egui::Response, room: &RoomSnapshot) {
        let width = card::width(&r.ctx, 464.);
        let popup = egui::Popup::from_toggle_button_response(r)
            .align(egui::RectAlign::TOP_START)
            .gap(10.)
            .width(width)
            .frame(style::popup_frame(&r.ctx))
            .accessible_name(self.lang().t("文件分享", "Files"))
            .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside);
        #[cfg(feature = "screenshots")]
        let popup = if self.room.preview_files {
            popup.open(true)
        } else {
            popup
        };
        popup.show(|ui| {
            let height = (ui.ctx().content_rect().height() - 210.).clamp(146., 400.);
            let mut list = egui::ScrollArea::vertical()
                .max_height(height)
                .min_scrolled_height(height);
            // 重新打开时从待接收文件开始看，不沿用上次浏览历史记录的位置。
            if r.clicked() {
                self.room.choosing_recipient = false;
                list = list.vertical_scroll_offset(0.);
            }
            ui.set_width(width);
            ui.spacing_mut().item_spacing.y = 0.;
            let picking = room.transfers.is_empty() || self.room.choosing_recipient;
            ui.add_space(6.);
            if picking && !room.transfers.is_empty() {
                self.recipient_header(ui);
            }
            list.id_salt(("files", picking)).show(ui, |ui| {
                if picking {
                    self.recipients(ui, room);
                } else {
                    self.transfers(ui, room);
                }
            });
            if !picking && !room.members.is_empty() && send_button(ui, self.lang()).clicked() {
                self.room.choosing_recipient = true;
            }
            ui.add_space(6.);
        });
    }

    fn recipient_header(&mut self, ui: &mut Ui) {
        let lang = self.lang();
        let ink = colors(ui).muted;
        ui.horizontal(|ui| {
            ui.add_space(8.);
            if Icon::Back
                .sized(ui, lang.t("返回", "Back"), ink, 30., 18.)
                .clicked()
            {
                self.room.choosing_recipient = false;
            }
            ui.label(
                RichText::new(lang.t("发送给", "Send to"))
                    .size(12.)
                    .color(ink),
            );
        });
    }

    fn recipients(&mut self, ui: &mut Ui, room: &RoomSnapshot) {
        let lang = self.lang();
        if room.members.is_empty() {
            let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 92.), Sense::hover());
            ui.painter().text(
                rect.center(),
                Align2::CENTER_CENTER,
                lang.t("等待成员加入", "Waiting for members"),
                FontId::proportional(12.),
                colors(ui).muted,
            );
            return;
        }
        for peer in &room.members {
            let name = display_name(room, peer.id, lang);
            let clicked = ui
                .push_id(peer.id, |ui| recipient(ui, peer, &name, lang))
                .inner;
            if clicked {
                self.send_file(peer, &name);
            }
        }
    }

    fn send_file(&mut self, peer: &Member, name: &str) {
        let title = format!("{} {name}", self.lang().t("发送给", "Send to"));
        let Some(path) = FileDialog::new().set_title(title).pick_file() else {
            return;
        };
        match self.engine.offer_file(peer.id, path.clone()) {
            Ok(id) => {
                self.room.file_paths.insert(id, path);
                self.room.choosing_recipient = false;
            }
            Err(error) => self.warn(self.error(&error)),
        }
    }

    fn transfers(&mut self, ui: &mut Ui, room: &RoomSnapshot) {
        // 先处理收到的提议，再看进行中和已结束的传输。组内按时间倒序。
        let mut rows: Vec<_> = room.transfers.iter().rev().collect();
        rows.sort_by_key(|item| (item.status.terminal(), !incoming(item)));
        for item in rows {
            ui.push_id(item.id, |ui| self.transfer(ui, room, item));
        }
    }

    fn transfer(&mut self, ui: &mut Ui, room: &RoomSnapshot, item: &Transfer) {
        let p = colors(ui);
        let lang = self.lang();
        let (row, _) = ui.allocate_exact_size(vec2(ui.available_width(), 64.), Sense::hover());
        if transferring(item) {
            progress_background(ui, row, item);
        }
        let row = row.shrink2(vec2(18., 0.));
        file_icon(ui, row, &item.name);
        let mut actions = ui.new_child(
            UiBuilder::new()
                .max_rect(row)
                .layout(Layout::right_to_left(Align::Center)),
        );
        actions.spacing_mut().item_spacing.x = 6.;
        self.transfer_actions(&mut actions, item);
        let (summary, _) = row.split_left_right_at_x(actions.min_rect().left() - 12.);
        let (_, text) = summary.split_left_right_at_x(row.left() + 46.);
        let peer = display_name(room, item.peer, lang);
        let direction = if item.outgoing {
            lang.t("发给", "To")
        } else {
            lang.t("来自", "From")
        };
        let mut detail = format!("{direction} {peer}");
        if transferring(item) {
            detail.push_str(&format!(
                "  ·  {} / {}",
                size(item.transferred),
                size(item.size)
            ));
        } else if has_metadata(item) {
            detail.push_str(&format!("  ·  {}", size(item.size)));
        }
        let mut labels = ui.new_child(
            UiBuilder::new()
                .max_rect(text)
                .layout(Layout::top_down(Align::Min)),
        );
        labels.add_space(14.);
        labels.spacing_mut().item_spacing.y = 4.;
        let name = RichText::new(&item.name).font(bold(13.)).color(p.strong);
        let meta = RichText::new(detail).size(11.).color(p.muted);
        for label in [name, meta] {
            labels.add(egui::Label::new(label).truncate().selectable(false));
        }
    }

    fn transfer_actions(&mut self, ui: &mut Ui, item: &Transfer) {
        let lang = self.lang();
        let p = colors(ui);
        if incoming(item) {
            if action(ui, lang.t("接收", "Accept"), true).clicked() {
                self.accept_file(item);
            }
            if action(ui, lang.t("拒绝", "Decline"), false).clicked() {
                self.execute(Command::RejectFile(item.id));
            }
            return;
        }
        if !item.status.terminal()
            && Icon::Close
                .sized(ui, lang.t("取消传输", "Cancel transfer"), p.muted, 28., 17.)
                .clicked()
        {
            self.execute(Command::CancelFile(item.id));
        }
        if transferring(item) {
            let percent = item.transferred * 100 / item.size;
            ui.label(
                RichText::new(format!("{percent}%"))
                    .font(FontId::monospace(11.))
                    .color(p.accent),
            );
            return;
        }
        self.transfer_status(ui, item);
    }

    fn transfer_status(&self, ui: &mut Ui, item: &Transfer) {
        let lang = self.lang();
        let p = colors(ui);
        let label = transfer_label(item, lang);
        match item.status {
            FileStatus::Completed => {
                if let Some(path) = self.room.file_paths.get(&item.id)
                    && Icon::Folder.sized(ui, label, p.muted, 28., 19.).clicked()
                {
                    folder::show_file(path, lang);
                }
            }
            FileStatus::Failed(error) => {
                ui.label(RichText::new(label).size(11.).color(p.danger))
                    .on_hover_text(failure(error, lang));
            }
            _ => {
                ui.label(RichText::new(label).size(11.).color(p.muted));
            }
        }
    }

    fn accept_file(&mut self, item: &Transfer) {
        let dialog = FileDialog::new()
            .set_file_name(&item.name)
            .set_title(self.lang().t("保存接收的文件", "Save received file"));
        if let Some(path) = dialog.save_file()
            && self.execute(Command::AcceptFile {
                id: item.id,
                path: path.clone(),
            })
        {
            self.room.file_paths.insert(item.id, path);
        }
    }
}

fn send_button(ui: &mut Ui, lang: Text) -> egui::Response {
    let p = colors(ui);
    let label = lang.t("发送文件", "Send file");
    let (row, _) = ui.allocate_exact_size(vec2(ui.available_width(), 44.), Sense::hover());
    let area = row.shrink2(vec2(8., 3.));
    let r = ui.interact(area, ui.scope_id().with("send-file"), Sense::click());
    accessible(ui, &r, label);
    let over = r.hovered() || r.has_focus();
    let ink = if over { p.emphasized } else { p.accent };
    let fill = p.accent.gamma_multiply(if over { 0.15 } else { 0.07 });
    ui.painter().rect_filled(area, 7, fill);
    let text = ui.painter().layout_no_wrap(label.into(), bold(12.), ink);
    let start = area.center() - vec2(text.size().x / 2. + 11., 0.);
    Icon::Add.paint(ui.painter(), start + vec2(8., 0.), 17., ink);
    ui.painter()
        .galley(start + vec2(22., -text.size().y / 2.), text, ink);
    r.on_hover_cursor(egui::CursorIcon::PointingHand)
}

fn has_metadata(item: &Transfer) -> bool {
    // 发送端在读完文件后才填入大小和摘要。准备期间也可能失败或取消。
    !item.outgoing || item.digest != [0; 32]
}

fn recipient(ui: &mut Ui, peer: &Member, name: &str, lang: Text) -> bool {
    let p = colors(ui);
    let ready = peer.rtt.is_some();
    let (row, _) = ui.allocate_exact_size(vec2(ui.available_width(), 48.), Sense::hover());
    let row = row.shrink2(vec2(8., 1.));
    let sense = if ready {
        Sense::click()
    } else {
        Sense::hover()
    };
    let r = ui.interact(row, ui.scope_id().with("peer"), sense);
    let hover = r.hovered() || r.has_focus();
    if ready && hover {
        ui.painter()
            .rect_filled(row, 8, p.accent.gamma_multiply(0.09));
    }
    let at = row.left_center() + vec2(25., 0.);
    let ink = if ready { p.strong } else { p.faint };
    avatar(ui, at, name, 15.);
    let text = truncated(ui, name, bold(12.), ink, row.width() - 150.);
    ui.painter()
        .galley(at + vec2(27., -text.size().y / 2.), text, ink);
    let end = row.right_center() - vec2(18., 0.);
    if !ready {
        ui.painter().text(
            end,
            Align2::RIGHT_CENTER,
            connection_status(peer, lang),
            FontId::proportional(11.),
            p.muted,
        );
        return false;
    }
    Icon::Forward.paint(
        ui.painter(),
        end,
        16.,
        if hover { p.accent } else { p.faint },
    );
    let hint = format!("{} {name}", lang.t("发送给", "Send to"));
    accessible(ui, &r, &hint);
    r.on_hover_cursor(egui::CursorIcon::PointingHand)
        .on_hover_text(format!("{hint}\n{}", connection_status(peer, lang)))
        .clicked()
}

pub(super) fn incoming(item: &Transfer) -> bool {
    !item.outgoing && item.status == FileStatus::Offered
}

fn transferring(item: &Transfer) -> bool {
    // 发送端每发出一块就进入 Waiting。等待分块确认时保持同一条进度。
    matches!(item.status, FileStatus::Transferring | FileStatus::Waiting)
        && item.transferred < item.size
}

fn progress_background(ui: &Ui, row: Rect, item: &Transfer) {
    let p = colors(ui);
    let area = row.shrink2(vec2(8., 2.));
    let fraction = item.transferred as f32 / item.size as f32;
    let (done, _) = area.split_left_right_at_fraction(fraction);
    ui.painter()
        .rect_filled(area, 8, p.accent.gamma_multiply(0.045));
    ui.painter()
        .with_clip_rect(done)
        .rect_filled(area, 8, p.accent.gamma_multiply(0.14));
}

fn file_icon(ui: &Ui, row: Rect, name: &str) {
    let p = colors(ui);
    let center = row.left_center() + vec2(16., 0.);
    let at = |x, y| center + vec2(x, y);
    let page = vec![
        at(-13., -17.),
        at(4., -17.),
        at(13., -8.),
        at(13., 17.),
        at(-13., 17.),
    ];
    let outline = p.hairline(p.accent.gamma_multiply(0.48));
    ui.painter().add(egui::Shape::convex_polygon(
        page,
        p.accent.gamma_multiply(0.10),
        outline,
    ));
    ui.painter()
        .line(vec![at(4., -17.), at(4., -8.), at(13., -8.)], outline);
    let ext = std::path::Path::new(name)
        .extension()
        .and_then(|s| s.to_str());
    if let Some(ext) =
        ext.filter(|s| (1..=4).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_alphanumeric()))
    {
        ui.painter().text(
            at(0., 5.),
            Align2::CENTER_CENTER,
            ext.to_ascii_uppercase(),
            FontId::monospace(9.),
            p.soft,
        );
    } else {
        ui.painter()
            .line_segment([at(-6., 1.), at(6., 1.)], p.hairline(p.soft));
        ui.painter()
            .line_segment([at(-6., 7.), at(3., 7.)], p.hairline(p.soft));
    }
}

fn transfer_label(item: &Transfer, lang: Text) -> &'static str {
    match item.status {
        FileStatus::Preparing => lang.t("准备中", "Preparing"),
        FileStatus::Offered if item.outgoing => lang.t("等待接收", "Pending"),
        FileStatus::Offered => lang.t("待接收", "Incoming"),
        FileStatus::Accepting => lang.t("准备保存", "Saving"),
        FileStatus::Transferring if !item.outgoing && item.transferred == item.size => {
            lang.t("校验中", "Verifying")
        }
        FileStatus::Transferring | FileStatus::Waiting => lang.t("传输中", "Transferring"),
        FileStatus::Completed => lang.t("在文件夹中显示", "Show in folder"),
        FileStatus::Rejected => lang.t("已拒绝", "Declined"),
        FileStatus::Canceled => lang.t("已取消", "Cancelled"),
        FileStatus::Failed(_) => lang.t("失败", "Failed"),
    }
}

pub(crate) fn failure(e: FileError, lang: Text) -> &'static str {
    match e {
        FileError::Exists => lang.t(
            "文件已存在，请选择新文件名",
            "File already exists. Choose a different name.",
        ),
        FileError::Integrity => lang.t("文件校验失败", "Integrity check failed"),
        FileError::TooLarge => lang.t("单个文件不能超过 1 GiB", "Files must be 1 GiB or smaller"),
        FileError::Timeout => lang.t("传输超时", "Transfer timed out"),
        FileError::Disconnected => lang.t("连接已断开", "Disconnected"),
        FileError::Busy => lang.t("已有传输正在进行", "Another transfer is active"),
        FileError::InvalidName => {
            lang.t("文件名不可用，请换个名称", "Choose a different file name")
        }
        FileError::Missing => lang.t("这条传输记录已失效", "This transfer is no longer available"),
        FileError::Io => lang.t("无法读取或保存文件", "Could not read or save the file"),
    }
}

fn size(bytes: u64) -> String {
    if bytes < 1024 {
        return format!("{bytes} B");
    }
    if bytes < 1 << 20 {
        return format!("{:.1} KiB", bytes as f64 / 1024.);
    }
    format!("{:.1} MiB", bytes as f64 / 1048576.)
}
