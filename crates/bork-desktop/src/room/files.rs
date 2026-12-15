use super::{card, display_name, members::connection_status};
use crate::{
    app::App,
    style::{Text, bold, colors, truncated},
};
use bork_engine::{Command, FileError, FileStatus, Member, RoomSnapshot, Transfer};
use eframe::egui::{
    self, Align, Align2, FontId, Layout, Rect, RichText, Sense, Ui, UiBuilder, vec2,
};
use rfd::FileDialog;

impl App {
    pub(super) fn files(&mut self, r: &egui::Response, room: &RoomSnapshot) {
        let lang = self.lang();
        let width = card::width(&r.ctx);
        let popup = egui::Popup::from_toggle_button_response(r)
            .align(egui::RectAlign::TOP_START)
            .gap(10.)
            .width(width)
            .frame(card::frame(&r.ctx))
            .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside);
        #[cfg(feature = "screenshots")]
        let popup = if self.room.preview_files {
            popup.open(true)
        } else {
            popup
        };
        popup.show(|ui| {
            ui.set_width(width);
            card::header(
                ui,
                lang,
                lang.t("发送文件", "Send file"),
                lang.t(
                    "选择一个已认证成员，然后选择本机文件。",
                    "Choose a connected member, then select a local file.",
                ),
            );
            let height = (ui.ctx().content_rect().height() - 204.).max(146.);
            let have_files = !room.transfers.is_empty();
            let cap = if have_files { height * 0.4 } else { height };
            let top = ui.cursor().top();
            self.recipients(ui, room, cap);
            if have_files {
                let remaining = (height - (ui.cursor().top() - top) - 39.).max(66.);
                self.transfers(ui, room, remaining);
            }
        });
    }

    fn recipients(&mut self, ui: &mut Ui, room: &RoomSnapshot, cap: f32) {
        let lang = self.lang();
        egui::ScrollArea::vertical()
            .id_salt("recipients")
            .max_height(cap)
            .min_scrolled_height(cap)
            .show(ui, |ui| {
                let margin = egui::Margin::symmetric(11, 10);
                egui::Frame::NONE.inner_margin(margin).show(ui, |ui| {
                    if room.members.is_empty() {
                        ui.add_space(12.);
                        ui.weak(lang.t(
                            "正在等待可发送文件的房间成员。",
                            "Waiting for another member to join.",
                        ));
                        ui.add_space(12.);
                    }
                    ui.spacing_mut().item_spacing = vec2(7., 7.);
                    let width = (ui.available_width() - 7.) * 0.5;
                    for pair in room.members.chunks(2) {
                        ui.horizontal(|ui| {
                            for peer in pair {
                                self.recipient(ui, room, peer, width);
                            }
                        });
                    }
                });
            });
    }

    fn recipient(&mut self, ui: &mut Ui, room: &RoomSnapshot, peer: &Member, width: f32) {
        let lang = self.lang();
        let name = display_name(room, peer.id, lang);
        let detail = connection_status(peer, lang);
        let ready = peer.rtt.is_some();
        let action = if ready {
            lang.t("选择文件", "Choose file")
        } else {
            lang.t("暂不可用", "Unavailable")
        };
        let clicked = ui
            .add_enabled_ui(ready, |ui| {
                card::choice(ui, width, &name, Some(&detail), action).clicked()
            })
            .inner;
        if clicked
            && let Some(path) = FileDialog::new()
                .set_title(lang.t("选择要发送的文件", "Choose file to send"))
                .pick_file()
            && let Err(error) = self.host.engine.offer_file(peer.id, path)
        {
            self.warn(self.error(&error));
        }
    }

    fn transfers(&mut self, ui: &mut Ui, room: &RoomSnapshot, height: f32) {
        let lang = self.lang();
        let p = colors(ui);
        let (header, _) = ui.allocate_exact_size(vec2(ui.available_width(), 38.), Sense::hover());
        ui.painter().hline(header.x_range(), header.top(), p.border);
        ui.painter().text(
            header.left_center() + vec2(12., 0.),
            Align2::LEFT_CENTER,
            lang.t("文件传输", "Transfers"),
            bold(11.),
            p.text,
        );
        ui.painter().text(
            header.right_center() - vec2(13., 0.),
            Align2::RIGHT_CENTER,
            room.transfers.len(),
            FontId::monospace(11.),
            p.accent,
        );
        egui::ScrollArea::vertical()
            .id_salt("transfers")
            .max_height(height)
            // 弹层会保留上一帧的高度。允许列表扩到预算上限，ScrollArea 再按实际内容收缩。
            .min_scrolled_height(height)
            .show(ui, |ui| {
                for item in room.transfers.iter().rev() {
                    ui.push_id(item.id, |ui| self.transfer(ui, room, item));
                }
            });
    }

    fn transfer(&mut self, ui: &mut Ui, room: &RoomSnapshot, item: &Transfer) {
        let lang = self.lang();
        let p = colors(ui);
        let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 66.), Sense::hover());
        let rect = rect.shrink2(vec2(12., 0.));
        ui.painter().hline(rect.x_range(), rect.top(), p.border);
        let dir = display_name(room, item.peer, lang);
        let me = lang.t("你", "You");
        let path = if item.outgoing {
            format!("{me} → {dir}")
        } else {
            format!("{dir} → {me}")
        };
        let w = rect.width();
        let (main, rest) = rect.split_left_right_at_x(rect.left() + w * 0.34);
        let (progress, actions) = rest.split_left_right_at_x(rest.left() + w * 0.33);
        let summary = main.shrink2(vec2(6., 8.));
        let origin = summary.left_center();
        let name = truncated(ui, &item.name, bold(12.), p.strong, summary.width());
        ui.painter().galley(origin - vec2(0., 16.), name, p.strong);
        let direction = truncated(
            ui,
            &path,
            FontId::proportional(10.),
            p.muted,
            summary.width(),
        );
        ui.painter()
            .galley(origin + vec2(0., 3.), direction, p.muted);
        let mut info = format!("{}\n{path}", item.name);
        if item.status != FileStatus::Preparing {
            use std::fmt::Write;
            info.push_str("\nSHA-256 ");
            for b in item.digest {
                let _ = write!(info, "{b:02x}");
            }
        }
        ui.interact(summary, ui.scope_id().with("name"), Sense::hover())
            .on_hover_text(info);
        progress_bar(ui, progress.shrink2(vec2(9., 8.)), item);
        self.transfer_actions(ui, actions, item);
    }

    fn transfer_actions(&mut self, ui: &mut Ui, rect: Rect, item: &Transfer) {
        let lang = self.lang();
        let p = colors(ui);
        let mut actions = ui.new_child(
            UiBuilder::new()
                .max_rect(rect.shrink2(vec2(6., 6.)))
                .layout(Layout::top_down(Align::Min)),
        );
        let ui = &mut actions;
        ui.spacing_mut().item_spacing = vec2(5., 3.);
        let label = status(item, lang);
        let failed = matches!(item.status, FileStatus::Failed(_));
        let color = if failed { p.danger } else { p.soft };
        ui.add_space(if item.status.terminal() { 8. } else { 1. });
        ui.add(egui::Label::new(RichText::new(label).font(bold(11.)).color(color)).truncate())
            .on_hover_text(label);
        if item.status.terminal() {
            if item.status == FileStatus::Completed
                && let Some(path) = self.room.saved_to.get(&item.id)
            {
                let full = path.display().to_string();
                ui.add(egui::Label::new(RichText::new(&full).size(10.).color(p.faint)).truncate())
                    .on_hover_text(full);
            }
            return;
        }
        ui.horizontal(|ui| {
            if !item.outgoing && item.status == FileStatus::Offered {
                if transfer_button(ui, lang.t("接收", "Accept")).clicked()
                    && let Some(path) = FileDialog::new()
                        .set_file_name(&item.name)
                        .set_title(lang.t("保存接收的文件", "Save received file"))
                        .save_file()
                    && self.execute(Command::AcceptFile {
                        id: item.id,
                        path: path.clone(),
                    })
                {
                    self.room.saved_to.insert(item.id, path);
                }
                if transfer_button(ui, lang.t("拒绝", "Reject")).clicked() {
                    self.execute(Command::RejectFile(item.id));
                }
            } else if transfer_button(ui, lang.t("取消", "Cancel")).clicked() {
                self.execute(Command::CancelFile(item.id));
            }
        });
    }
}

fn transfer_button(ui: &mut Ui, label: &str) -> egui::Response {
    let p = colors(ui);
    let button = egui::Button::new(RichText::new(label).font(bold(10.)).color(p.soft))
        .corner_radius(6.)
        .fill(p.accent.gamma_multiply(0.05))
        .stroke(p.hairline(p.accent.gamma_multiply(0.24)))
        .min_size(vec2(42., 24.));
    ui.add(button)
}

fn progress_bar(ui: &Ui, rect: Rect, item: &Transfer) {
    let p = colors(ui);
    let value = if item.status == FileStatus::Completed {
        1.
    } else {
        item.transferred as f32 / item.size.max(1) as f32
    };
    let bar = Rect::from_min_size(rect.left_center() - vec2(0., 10.), vec2(rect.width(), 5.));
    ui.painter().rect_filled(bar, 3, p.border.color);
    let tint = if matches!(item.status, FileStatus::Failed(_)) {
        p.danger
    } else {
        p.accent
    };
    ui.painter().rect_filled(
        Rect::from_min_size(bar.min, vec2(value * bar.width(), 5.)),
        3,
        tint,
    );
    let amount = format!("{} / {}", size(item.transferred), size(item.size));
    let text = truncated(ui, &amount, FontId::monospace(10.), p.faint, rect.width());
    ui.painter()
        .galley(rect.left_center() + vec2(0., 3.), text, p.faint);
    ui.interact(rect, ui.scope_id().with("progress"), Sense::hover())
        .on_hover_text(amount);
}

fn status(item: &Transfer, lang: Text) -> &'static str {
    match item.status {
        FileStatus::Preparing => lang.t("正在计算摘要", "Preparing"),
        FileStatus::Offered if item.outgoing => lang.t("等待对方接收", "Awaiting acceptance"),
        FileStatus::Offered => lang.t("待接收", "Incoming"),
        FileStatus::Accepting => lang.t("正在准备保存", "Opening destination"),
        FileStatus::Transferring => lang.t("传输中", "Transferring"),
        FileStatus::Waiting => lang.t("等待确认", "Awaiting confirmation"),
        FileStatus::Completed => lang.t("已完成", "Completed"),
        FileStatus::Rejected => lang.t("已拒绝", "Rejected"),
        FileStatus::Canceled => lang.t("已取消", "Cancelled"),
        FileStatus::Failed(e) => failure(e, lang),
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
