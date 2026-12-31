use super::{card, folder, private_issue};
use crate::{
    app::App,
    icons::{Icon, accessible},
    style::{self, Text, bold, colors, truncated},
};
use bork_engine::{Command, FileError, FileStatus, PeerId, RoomSnapshot, SaveMode, Transfer};
use eframe::egui::{self, Align, FontId, Layout, Rect, Sense, Ui, UiBuilder, vec2};
use rfd::FileDialog;
use std::{
    path::{Path, PathBuf},
    sync::Arc,
};

const ICON_SPACE: f32 = 34.;

pub(super) struct FileBubble<'a> {
    item: &'a Transfer,
    title: Arc<egui::Galley>,
    detail: Arc<egui::Galley>,
    pub(super) size: egui::Vec2,
}

#[derive(Clone, Copy, Debug, Hash)]
enum FileAction {
    Save,
    Reveal,
    Menu,
}

impl App {
    pub(super) fn file_notice(&mut self, ui: &mut Ui, content: &mut Rect) {
        if let Some(error) = &self.room.chat.active.file_error {
            let (history, area) = content.split_top_bottom_at_y(content.bottom() - 40.);
            *content = history;
            let mut notice = ui.new_child(UiBuilder::new().id_salt("file-error").max_rect(area));
            if show_notice(&mut notice, error, self.lang()) {
                self.room.chat.active.file_error = None;
            }
        }
    }

    pub(super) fn send_files(&mut self, room: PeerId, peer: Option<PeerId>, title: &str) -> bool {
        let Some(paths) = FileDialog::new().set_title(title).pick_files() else {
            return false;
        };
        let count = paths.len();
        let mut failed = 0;
        let mut first_error = None;
        for path in paths {
            match self.engine.share_file(room, peer, path.clone()) {
                Ok(id) => {
                    self.room.file_paths.insert(id, path);
                }
                Err(error) => {
                    failed += 1;
                    first_error.get_or_insert_with(|| {
                        let name = path.file_name().unwrap_or_default().to_string_lossy();
                        format!("{} · {name}", self.error(&error))
                    });
                }
            }
        }
        self.room.chat.active.file_error = first_error.map(|detail| {
            if failed == 1 {
                return detail;
            }
            let summary = self.lang().t("个文件未发出", "files not sent");
            format!("{failed} {summary} · {detail}")
        });
        failed < count
    }

    pub(super) fn file_bubble<'a>(
        &self,
        ui: &Ui,
        room: &RoomSnapshot,
        item: &'a Transfer,
        max_width: f32,
        time_space: f32,
        lang: Text,
    ) -> FileBubble<'a> {
        let p = colors(ui);
        let available = max_width.min(304.) - ICON_SPACE;
        let title = truncated(ui, self.file_name(item), bold(13.), p.strong, available);
        let ink = match item.status {
            FileStatus::Failed(FileError::Disconnected) if item.shared => p.muted,
            FileStatus::Failed(_) => p.danger,
            _ if incoming(item) => p.accent,
            _ => p.muted,
        };
        let detail = truncated(
            ui,
            file_detail(room, item, lang),
            FontId::proportional(11.),
            ink,
            available - time_space,
        );
        // 标题用满整行。只有第二行需要在状态和时间之间留空。
        let width = title.size().x.max(detail.size().x + time_space);
        FileBubble {
            item,
            title,
            detail,
            size: vec2(ICON_SPACE + width.ceil(), 38.),
        }
    }

    pub(super) fn chat_file(
        &mut self,
        ui: &mut Ui,
        rect: Rect,
        at: egui::Pos2,
        room: &RoomSnapshot,
        file: FileBubble<'_>,
        lang: Text,
    ) {
        let item = file.item;
        let action = self.file_action(item);
        let response = file.interact(ui, rect, action, lang);
        file.paint(ui, at, &response);
        match action {
            Some(FileAction::Save) if response.clicked() => self.accept_file(room.id, item),
            Some(FileAction::Reveal) if response.clicked() => self.reveal_file(item, lang),
            Some(FileAction::Menu) => self.file_menu(&response, room, item, lang),
            _ => {}
        }
    }

    fn file_action(&self, item: &Transfer) -> Option<FileAction> {
        match item.status {
            _ if (incoming(item) && item.shared) || item.can_retry() => Some(FileAction::Save),
            FileStatus::Completed => self.file_path(item).map(|_| FileAction::Reveal),
            status if status.terminal() => None,
            _ => Some(FileAction::Menu),
        }
    }

    fn file_menu(
        &mut self,
        response: &egui::Response,
        room: &RoomSnapshot,
        item: &Transfer,
        lang: Text,
    ) {
        let align = if item.outgoing {
            egui::RectAlign::BOTTOM_END
        } else {
            egui::RectAlign::BOTTOM_START
        };
        egui::Popup::from_toggle_button_response(response)
            .align(align)
            .gap(5.)
            .width(176.)
            .frame(style::popup_frame(&response.ctx))
            .accessible_name(&item.name)
            .show(|ui| {
                ui.set_width(176.);
                ui.spacing_mut().item_spacing.y = 0.;
                ui.add_space(5.);
                if incoming(item) {
                    let accept = lang.t("接收…", "Accept…");
                    let enabled = private_issue(room, item.peer, lang).is_none();
                    if card::option(ui, Icon::Download, accept, enabled) {
                        ui.close();
                        self.accept_file(room.id, item);
                    }
                    if card::option(ui, Icon::Close, lang.t("拒绝", "Decline"), true) {
                        ui.close();
                        self.execute(Command::RejectFile(item.id));
                    }
                } else {
                    let cancel = if item.outgoing {
                        lang.t("取消发送", "Cancel sending")
                    } else {
                        lang.t("取消下载", "Cancel download")
                    };
                    if card::option(ui, Icon::Close, cancel, true) {
                        ui.close();
                        self.execute(Command::CancelFile(item.id));
                    }
                }
                ui.add_space(5.);
            });
    }

    fn reveal_file(&self, item: &Transfer, lang: Text) {
        if let Some(path) = self.file_path(item) {
            folder::show_file(path, lang);
        }
    }

    fn file_name(&self, item: &Transfer) -> String {
        if !item.outgoing
            && item.status == FileStatus::Completed
            && let Some(name) = self.file_path(item).and_then(Path::file_name)
        {
            return name.to_string_lossy().into_owned();
        }
        item.name.clone()
    }

    fn file_path(&self, item: &Transfer) -> Option<&Path> {
        self.room.file_paths.get(&item.id).map(PathBuf::as_path)
    }

    fn accept_file(&mut self, room: PeerId, item: &Transfer) {
        let title = self.lang().t("保存接收的文件", "Save received file");
        let dialog = FileDialog::new().set_file_name(&item.name).set_title(title);
        let Some(path) = dialog.save_file() else {
            return;
        };
        let mode = match SaveMode::from_dialog(&path) {
            Ok(mode) => mode,
            Err(error) => {
                self.room.chat.active.file_error =
                    Some(format!("{} · {}", failure(error, self.lang()), item.name));
                return;
            }
        };
        self.room.chat.active.file_error = None;
        if let Err(e) = self.engine.execute(Command::AcceptFile {
            room,
            id: item.id,
            path: path.clone(),
            mode,
        }) {
            self.room.chat.active.file_error = Some(format!("{} · {}", self.error(&e), item.name));
        } else {
            self.room.file_paths.insert(item.id, path);
        }
    }
}

fn show_notice(ui: &mut Ui, error: &str, lang: Text) -> bool {
    let p = colors(ui);
    let (row, response) = ui.allocate_exact_size(ui.available_size(), Sense::hover());
    let area = row.shrink2(vec2(0., 3.));
    ui.painter()
        .rect_filled(area, 8, p.warning.gamma_multiply(0.10));
    let left = area.left_center();
    Icon::Warning.paint(ui.painter(), left + vec2(15., 0.), 15., p.warning);
    let message = truncated(
        ui,
        error,
        FontId::proportional(12.),
        p.text,
        area.width() - 68.,
    );
    ui.painter()
        .galley(left + vec2(30., -message.size().y / 2.), message, p.text);
    response.on_hover_text(error);
    let mut actions = ui.new_child(
        UiBuilder::new()
            .max_rect(area.shrink(3.))
            .layout(Layout::right_to_left(Align::Center)),
    );
    Icon::Close
        .sized(
            &mut actions,
            lang.t("关闭提示", "Dismiss notice"),
            p.muted,
            28.,
            17.,
        )
        .clicked()
}

fn has_metadata(item: &Transfer) -> bool {
    // 发送端在读完文件后才填入大小和摘要。准备期间也可能失败或取消。
    !item.outgoing || item.digest != [0; 32]
}

fn incoming(item: &Transfer) -> bool {
    !item.outgoing && item.status == FileStatus::Offered
}

fn show_progress(item: &Transfer) -> bool {
    item.transferred < item.size
        && (item.status == FileStatus::Transferring
            || (item.transferred > 0
                && matches!(
                    item.status,
                    FileStatus::WaitingForSource | FileStatus::Queued
                )))
}

fn reveal_label(lang: Text) -> &'static str {
    lang.t("在文件夹中显示", "Show in folder")
}

impl FileBubble<'_> {
    fn interact(
        &self,
        ui: &Ui,
        rect: Rect,
        action: Option<FileAction>,
        lang: Text,
    ) -> egui::Response {
        let item = self.item;
        let sense = if action.is_some() {
            Sense::click()
        } else {
            Sense::hover()
        };
        // 状态改变后，原先的菜单和按下手势不能作用于新的操作。
        let id = ui.scope_id().with((item.id, action));
        let mut r = ui.interact(rect, id, sense);
        let name = self.title.text();
        let detail = self.detail.text();
        if let Some(action) = action {
            let hint = match action {
                FileAction::Save => lang.t("下载并另存为…", "Download and save as…"),
                FileAction::Menu => lang.t("文件操作", "File actions"),
                FileAction::Reveal => reveal_label(lang),
            };
            accessible(ui, &r, &format!("{name} · {detail} · {hint}"));
            r = r.on_hover_cursor(egui::CursorIcon::PointingHand);
        }
        if self.title.elided || self.detail.elided {
            r.on_hover_text(format!("{name}\n{detail}"))
        } else if matches!(action, Some(FileAction::Reveal)) {
            r.on_hover_text(reveal_label(lang))
        } else {
            r
        }
    }

    fn paint(self, ui: &Ui, at: egui::Pos2, response: &egui::Response) {
        let item = self.item;
        let p = colors(ui);
        let highlighted = response.sense.senses_click()
            && (response.hovered()
                || response.has_focus()
                || egui::Popup::is_id_open(ui.ctx(), egui::Popup::default_response_id(response)));
        let center = at + vec2(12., self.size.y * 0.5);
        if show_progress(item) {
            let progress = item.transferred as f32 / item.size as f32;
            style::progress_ring(ui, center, 8., progress);
        } else {
            Icon::Document.paint(
                ui.painter(),
                center,
                27.,
                if highlighted { p.emphasized } else { p.accent },
            );
        }
        let text = at + vec2(ICON_SPACE, self.size.y * 0.5);
        let ink = if highlighted { p.emphasized } else { p.strong };
        file_title(
            ui,
            text - vec2(0., 18.),
            self.title,
            self.size.x - ICON_SPACE,
            ink,
        );
        ui.painter()
            .galley(text + vec2(0., 5.), self.detail, p.muted);
    }
}

fn file_title(
    ui: &Ui,
    at: egui::Pos2,
    mut title: Arc<egui::Galley>,
    width: f32,
    ink: egui::Color32,
) {
    if title.elided {
        // 把末尾编号和扩展名留在一起，便于区分同一文件的多个版本。
        let name = title.text();
        let stem = name
            .rsplit_once('.')
            .filter(|(_, ext)| (1..=10).contains(&ext.len()))
            .map_or(name, |(stem, _)| stem);
        let split = stem
            .char_indices()
            .nth_back(2)
            .map_or(stem.len(), |(i, _)| i);
        let (start, end) = name.split_at(split);
        let suffix = ui.painter().layout_no_wrap(end.to_owned(), bold(13.), ink);
        if suffix.size().x + 30. < width {
            title = truncated(ui, start, bold(13.), ink, width - suffix.size().x);
            ui.painter()
                .galley(at + vec2(title.size().x, 0.), suffix, ink);
        }
    }
    ui.painter().galley_with_override_text_color(at, title, ink);
}

fn file_detail(room: &RoomSnapshot, item: &Transfer, lang: Text) -> String {
    let status = transfer_label(room, item, lang);
    if item.can_retry() {
        return format!("{status} · {}", lang.t("重试", "Retry"));
    }
    if matches!(item.status, FileStatus::Failed(_)) || !has_metadata(item) {
        return status.into();
    }
    format!("{} · {status}", size(item.size))
}

fn transfer_label(room: &RoomSnapshot, item: &Transfer, lang: Text) -> &'static str {
    match item.status {
        FileStatus::Failed(FileError::Disconnected) if item.shared => {
            lang.t("暂无来源", "No source available")
        }
        FileStatus::Preparing => lang.t("准备中", "Preparing"),
        FileStatus::Offered if item.outgoing => lang.t("等待确认", "Waiting"),
        FileStatus::Offered if item.shared => lang.t("点击下载", "Download"),
        FileStatus::Offered => {
            private_issue(room, item.peer, lang).unwrap_or(lang.t("待接收", "Incoming"))
        }
        FileStatus::Queued => lang.t("排队中", "Queued"),
        FileStatus::WaitingForSource => lang.t("等待来源", "Waiting for source"),
        FileStatus::Accepting => lang.t("准备保存", "Saving"),
        FileStatus::Transferring if !item.outgoing && item.transferred == item.size => {
            lang.t("校验中", "Verifying")
        }
        FileStatus::Transferring if item.outgoing => lang.t("发送中", "Sending"),
        FileStatus::Transferring => lang.t("下载中", "Downloading"),
        FileStatus::Completed if item.outgoing => lang.t("已发送", "Sent"),
        FileStatus::Completed => lang.t("已保存", "Saved"),
        FileStatus::Rejected => lang.t("已拒绝", "Declined"),
        FileStatus::Canceled => lang.t("已取消", "Cancelled"),
        FileStatus::Failed(FileError::Io) if item.outgoing => lang.t("读取失败", "Read failed"),
        FileStatus::Failed(error) => failure(error, lang),
    }
}

pub(crate) fn failure(e: FileError, lang: Text) -> &'static str {
    match e {
        FileError::Exists => lang.t("目标冲突，未覆盖", "Target conflict"),
        FileError::Integrity => lang.t("文件校验失败", "Integrity check failed"),
        FileError::TooLarge => lang.t("文件超过 1 GiB", "Exceeds 1 GiB"),
        FileError::Timeout => lang.t("传输超时", "Transfer timed out"),
        FileError::Disconnected => lang.t("连接已断开", "Disconnected"),
        FileError::Busy => lang.t("传输繁忙", "Transfers busy"),
        FileError::InvalidName => lang.t("文件名无效", "Invalid file name"),
        FileError::Missing => lang.t("传输已失效", "Transfer expired"),
        FileError::Io => lang.t("保存失败", "Save failed"),
    }
}

fn size(bytes: u64) -> String {
    if bytes < 1024 {
        return format!("{bytes} B");
    }
    if bytes < 1 << 20 {
        return format!("{:.1} KiB", bytes as f64 / 1024.);
    }
    if bytes < 1 << 30 {
        return format!("{:.1} MiB", bytes as f64 / 1048576.);
    }
    format!("{:.1} GiB", bytes as f64 / 1073741824.)
}
