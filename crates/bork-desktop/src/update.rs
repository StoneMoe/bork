mod install;

use crate::{
    icons::{Icon, accessible},
    style::{Text, bold, colors, popup_frame, progress_ring},
};
use bork_engine::{RoomSnapshot, UpdateRequired};
use bork_update::{Phase, State, Updater};
use eframe::egui::{self, Align, Context, Layout, Response, RichText, Ui, vec2};
use install::{Installation, Prepared};
use std::{
    io,
    sync::{Arc, mpsc},
};

#[derive(Default)]
pub struct Updates {
    live: Option<(Updater, Arc<Installation>)>,
    preparing: Option<PendingInstall>,
    install_error: Option<(String, io::ErrorKind)>, // 安装错误只属于用户确认过的目标版本。
    #[cfg(feature = "screenshots")]
    sample: Option<State>,
    #[cfg(feature = "screenshots")]
    preview_header: bool,
    #[cfg(feature = "screenshots")]
    preview_preparing: bool,
}

struct PendingInstall {
    result: mpsc::Receiver<io::Result<Prepared>>,
    popup: egui::Id, // 安装失败时回到发起操作的标题栏或诊断页。
}

fn header_popup() -> egui::Id {
    egui::Id::unique("header-update")
}

impl Updates {
    pub fn new(ctx: &Context) -> Self {
        let mut updates = Self::default();
        if !cfg!(any(test, feature = "screenshots"))
            && let Some((installation, target)) = Installation::current()
        {
            let wake = ctx.clone();
            updates.live = Updater::new(target, move || wake.request_repaint())
                .map(|updater| (updater, Arc::new(installation)));
        }
        updates
    }

    fn state(&mut self) -> Option<State> {
        if self.preparing.is_some() {
            return None;
        }
        #[cfg(feature = "screenshots")]
        if let Some(sample) = &self.sample {
            return Some(sample.clone());
        }
        let state = self.live.as_ref()?.0.state();
        if let Some((version, _)) = &self.install_error
            && *version != state.version
        {
            self.install_error = None;
        }
        Some(state)
    }

    fn check(&self) {
        if let Some((updater, _)) = &self.live {
            updater.check();
        }
    }

    pub fn header(&mut self, ui: &mut Ui, lang: Text, room: Option<&RoomSnapshot>) {
        // 成员只决定入口是否可见。已经打开的更新界面不随成员离开而消失。
        let open = egui::Popup::is_id_open(ui.ctx(), header_popup());
        let show_check = open
            || room.is_some_and(|r| {
                r.members
                    .iter()
                    .any(|m| m.update_required() == Some(UpdateRequired::Local))
            });
        let Some(mut state) = self.state() else {
            if show_check && self.live.is_none() {
                manual_update(ui, lang);
            }
            return;
        };
        #[cfg(feature = "screenshots")]
        let show_check = show_check || self.preview_header;
        let response = match state.phase {
            Phase::Checking | Phase::Current | Phase::CheckFailed => {
                if !show_check {
                    return;
                }
                self.check_button(ui, lang, open, &mut state)
            }
            _ => self.download_button(ui, lang, &state),
        };
        self.popup(ui, response, lang, room.is_some(), &state, true);
    }

    fn check_button(&self, ui: &mut Ui, lang: Text, open: bool, state: &mut State) -> Response {
        let label = if state.phase == Phase::Checking {
            self.title(lang, state.phase)
        } else {
            lang.t("检查更新", "Check for updates")
        };
        let response = Icon::Update.tinted(ui, label, colors(ui).accent);
        if response.clicked()
            && !open
            && state.phase != Phase::Checking
            && let Some((updater, _)) = &self.live
        {
            updater.check();
            *state = updater.state();
        }
        response
    }

    fn download_button(&self, ui: &mut Ui, lang: Text, state: &State) -> Response {
        let p = colors(ui);
        let tint = match state.phase {
            phase if self.failed(phase) => p.warning,
            Phase::Ready => p.green,
            _ => p.accent,
        };
        let response = Icon::Download.tinted(ui, self.title(lang, state.phase), tint);
        if state.phase == Phase::Downloading {
            progress_ring(ui, response.rect.center(), 13., fraction(state));
        }
        response
    }

    pub fn diagnostics(&mut self, ui: &mut Ui, lang: Text, in_room: bool) {
        let state = self.state();
        let p = colors(ui);
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let Some(state) = state else {
                if self.live.is_none() {
                    website_link(ui, lang);
                }
                return;
            };
            match state.phase {
                Phase::Checking => {
                    ui.add(egui::Spinner::new().size(13.).color(p.accent));
                    ui.colored_label(p.muted, lang.t("正在检查更新", "Checking for updates"));
                }
                Phase::Current | Phase::CheckFailed => {
                    if ui.link(lang.t("检查更新", "Check for updates")).clicked() {
                        self.check();
                    }
                    let (color, text) = if state.phase == Phase::Current {
                        (p.muted, lang.t("已是最新版本", "Up to date"))
                    } else {
                        (p.warning, lang.t("检查失败", "Check failed"))
                    };
                    ui.colored_label(color, text);
                }
                _ => {
                    let r = ui.link(self.title(lang, state.phase));
                    self.popup(ui, r, lang, in_room, &state, false);
                }
            }
        });
    }

    fn failed(&self, phase: Phase) -> bool {
        phase == Phase::DownloadFailed
            || (matches!(phase, Phase::Available | Phase::Ready) && self.install_error.is_some())
    }

    fn title(&self, lang: Text, phase: Phase) -> &'static str {
        match phase {
            Phase::Checking => lang.t("正在检查更新", "Checking for updates"),
            Phase::Current => lang.t("暂无可用更新", "No update available"),
            Phase::CheckFailed => lang.t("检查更新失败", "Could not check for updates"),
            Phase::Available | Phase::Ready if self.install_error.is_some() => {
                lang.t("更新未安装", "Update not installed")
            }
            Phase::Downloading => lang.t("正在下载更新", "Downloading update"),
            Phase::Ready => lang.t("更新已就绪", "Update ready"),
            Phase::DownloadFailed => lang.t("下载未完成", "Download incomplete"),
            Phase::Available => lang.t("发现新版本", "Update available"),
        }
    }

    fn popup(
        &mut self,
        ui: &Ui,
        r: Response,
        lang: Text,
        in_room: bool,
        state: &State,
        header: bool,
    ) {
        let p = colors(ui);
        let frame = popup_frame(ui.ctx()).inner_margin(15);
        let id = if header {
            header_popup()
        } else {
            ui.scope_id().with("update")
        };
        let popup = egui::Popup::from_toggle_button_response(&r)
            .id(id)
            .align(egui::RectAlign::BOTTOM_END)
            .gap(7.)
            .frame(frame)
            .accessible_name(self.title(lang, state.phase))
            .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside);
        #[cfg(feature = "screenshots")]
        let popup = if self.sample.is_some() && self.preview_header == header {
            popup.open(true)
        } else {
            popup
        };
        popup.show(|ui| {
            ui.set_width(256.);
            ui.spacing_mut().item_spacing = vec2(8., 8.);
            ui.horizontal(|ui| {
                if state.phase == Phase::Checking {
                    ui.add(egui::Spinner::new().size(15.).color(p.accent));
                } else if self.failed(state.phase) {
                    let (rect, _) = ui.allocate_exact_size(vec2(18., 18.), egui::Sense::hover());
                    Icon::Warning.paint(ui.painter(), rect.center(), 18., p.warning);
                }
                let title = self.title(lang, state.phase);
                ui.label(RichText::new(title).font(bold(14.)).color(p.strong));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if Icon::Close
                        .sized(ui, lang.t("关闭", "Close"), p.muted, 24., 17.)
                        .clicked()
                    {
                        ui.close();
                    }
                });
            });
            match state.phase {
                Phase::Checking => {}
                Phase::Current => {
                    ui.colored_label(
                        p.muted,
                        lang.t(
                            "当前发布渠道还没有新版本，请稍后再试。",
                            "No newer version is available on this channel yet. Try again later.",
                        ),
                    );
                }
                Phase::CheckFailed => {
                    if ui.link(lang.t("重新检查", "Try again")).clicked() {
                        self.check();
                    }
                }
                _ => self.release(ui, lang, in_room, state, id),
            }
        });
    }

    fn release(&mut self, ui: &mut Ui, lang: Text, in_room: bool, state: &State, id: egui::Id) {
        let version = format!("Bork {}  →  {}", crate::VERSION, state.version);
        ui.label(
            RichText::new(version)
                .monospace()
                .size(12.)
                .color(colors(ui).emphasized),
        );
        ui.add_space(4.);
        if state.phase == Phase::Downloading {
            progress(ui, state);
        } else {
            self.action(ui, lang, in_room, state, id);
        }
    }

    fn hint(&self, lang: Text, phase: Phase, blocked: bool) -> &'static str {
        match phase {
            Phase::Ready if blocked => lang.t(
                "校验通过。离房后点右上角的更新图标安装。",
                "Verified. Leave the room and use the update icon at the top right to install.",
            ),
            Phase::Ready if self.install_error.is_some() => lang.t(
                "未能开始安装，请重试。",
                "Installation could not start. Try again.",
            ),
            Phase::Ready => lang.t(
                "签名和文件校验通过。重启后使用新版本。",
                "Signature and download verified. Restart Bork to update.",
            ),
            Phase::DownloadFailed => lang.t(
                "下载或校验失败。当前版本未更改。",
                "Download or verification failed. Bork is unchanged.",
            ),
            _ => self.download_hint(lang),
        }
    }

    fn download_hint(&self, lang: Text) -> &'static str {
        match &self.install_error {
            Some((_, io::ErrorKind::PermissionDenied)) => lang.t(
                "访问被拒绝。请检查应用目录的写入权限。",
                "Access denied. Check write access to the app folder.",
            ),
            Some((_, io::ErrorKind::StorageFull)) => lang.t(
                "磁盘空间不足，请清理后再试。",
                "Free up disk space and try again.",
            ),
            Some(_) => lang.t(
                "请重新下载更新后再试。",
                "Download the update again to retry.",
            ),
            None => lang.t(
                "下载后自动校验，由你决定何时安装。",
                "Bork will verify the download and ask before installing.",
            ),
        }
    }

    fn action_label(&self, lang: Text, state: &State) -> String {
        if state.phase == Phase::Ready {
            return lang.t("重启并更新", "Restart and update").to_owned();
        }
        let action = if self.failed(state.phase) {
            lang.t("重新下载", "Retry download")
        } else {
            lang.t("下载更新", "Download")
        };
        format!("{action}   ·   {:.1} MB", state.size as f64 / 1e6)
    }

    fn action(&mut self, ui: &mut Ui, lang: Text, in_room: bool, state: &State, popup: egui::Id) {
        let p = colors(ui);
        let ready = state.phase == Phase::Ready;
        let blocked = ready && in_room;
        let hint = self.hint(lang, state.phase, blocked);
        ui.add(egui::Label::new(RichText::new(hint).size(12.).color(p.muted)).wrap());
        if blocked {
            return;
        }
        ui.add_space(6.);
        let label = self.action_label(lang, state);
        if primary_button(ui, &label)
            && let Some((updater, installation)) = &self.live
        {
            self.install_error = None;
            if ready {
                self.preparing = Some(PendingInstall {
                    result: stage(updater.clone(), installation.clone(), ui.ctx().clone()),
                    popup,
                });
                ui.close();
            } else {
                updater.download();
            }
        }
    }

    pub fn installing(&mut self, ctx: &Context, lang: Text, in_room: bool) {
        #[cfg(feature = "screenshots")]
        if self.preview_preparing {
            return preparing(ctx, lang);
        }
        let Some(pending) = &self.preparing else {
            return;
        };
        let result = match pending.result.try_recv() {
            Err(mpsc::TryRecvError::Empty) => return preparing(ctx, lang),
            Err(mpsc::TryRecvError::Disconnected) => Err(io::Error::other("更新准备中断")),
            Ok(result) => result,
        };
        let popup = pending.popup;
        self.preparing = None;
        let Some((updater, installation)) = &self.live else {
            return;
        };
        if in_room {
            return;
        }
        // 用户若在准备阶段关闭程序，后台任务不能自行替换应用。
        match result.and_then(|ready| installation.restart(ready)) {
            Ok(()) => ctx.send_viewport_cmd(egui::ViewportCommand::Close),
            Err(err) => {
                // 临时目录的错误文本可能包含本机路径，诊断报告只保留错误分类和系统码。
                tracing::warn!(kind = ?err.kind(), os_code = err.raw_os_error(), "无法安装更新");
                self.install_error = Some((updater.state().version, err.kind()));
                egui::Popup::open_id(ctx, popup);
                ctx.request_repaint();
            }
        }
    }

    #[cfg(feature = "screenshots")]
    pub fn preview(&mut self, scene: &str) {
        if scene.contains("preparing") {
            self.preview_preparing = true;
            return;
        }
        self.preview_header = !scene.contains("settings") && !scene.contains("closed");
        let version = String::from("2026.1230.1");
        self.sample = Some(State {
            phase: if scene.contains("checking") {
                Phase::Checking
            } else if scene.contains("current") {
                Phase::Current
            } else if scene.contains("check-failed") {
                Phase::CheckFailed
            } else if scene.contains("progress") {
                Phase::Downloading
            } else if scene.contains("ready") {
                Phase::Ready
            } else if scene.contains("install-failed") {
                self.install_error = Some((version.clone(), io::ErrorKind::PermissionDenied));
                Phase::Available
            } else if scene.contains("failed") {
                Phase::DownloadFailed
            } else {
                Phase::Available
            },
            version,
            received: 18_230_000,
            size: 29_312_512,
        });
    }
}

fn manual_update(ui: &mut Ui, lang: Text) {
    let label = lang.t("获取最新版", "Get the latest version");
    let response = Icon::Update.tinted(ui, label, colors(ui).accent);
    egui::Popup::from_toggle_button_response(&response)
        .id(header_popup())
        .align(egui::RectAlign::BOTTOM_END)
        .frame(popup_frame(ui.ctx()).inner_margin(15))
        .accessible_name(label)
        .show(|ui| website_link(ui, lang));
}

fn website_link(ui: &mut Ui, lang: Text) {
    ui.hyperlink_to(
        lang.t("前往官网下载最新版", "Download from Bork’s website"),
        "https://bork.iii.moe/",
    );
}

fn preparing(ctx: &Context, lang: Text) {
    let p = crate::style::palette(&ctx.global_style().visuals);
    egui::Modal::new(egui::Id::unique("install-update"))
        .frame(popup_frame(ctx).inner_margin(18))
        .backdrop_color(p.shadow.gamma_multiply(0.44))
        .show(ctx, |ui| {
            ui.set_width(230.);
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 13.;
                egui::Frame::NONE
                    .fill(p.accent.gamma_multiply(0.12))
                    .corner_radius(10)
                    .inner_margin(10)
                    .show(ui, |ui| {
                        ui.add(egui::Spinner::new().size(20.).color(p.accent));
                    });
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 5.;
                    let title = lang.t("正在准备更新", "Preparing update");
                    ui.label(RichText::new(title).font(bold(14.)).color(p.strong));
                    ui.colored_label(
                        p.muted,
                        lang.t(
                            "准备完成后，Bork 将自动重启。",
                            "Bork will restart when ready.",
                        ),
                    );
                });
            });
        });
}

fn stage(
    updater: Updater,
    installation: Arc<Installation>,
    ctx: Context,
) -> mpsc::Receiver<io::Result<Prepared>> {
    let (sender, receiver) = mpsc::channel();
    let _ = std::thread::Builder::new()
        .name("bork-stage".into())
        .spawn(move || {
            let result = updater
                .take_verified()
                .ok_or(io::ErrorKind::InvalidData.into())
                .and_then(|file| installation.stage(file));
            let _ = sender.send(result);
            ctx.request_repaint();
        });
    receiver
}

fn primary_button(ui: &mut Ui, label: &str) -> bool {
    let (rect, response) =
        ui.allocate_exact_size(vec2(ui.available_width(), 35.), egui::Sense::click());
    accessible(ui, &response, label);
    let p = colors(ui);
    let fill = if response.hovered() || response.has_focus() {
        p.emphasized
    } else {
        p.accent
    };
    let ink = if ui.visuals().dark_mode {
        p.bg
    } else {
        egui::Color32::WHITE
    };
    ui.painter().rect_filled(rect, 7, fill);
    ui.painter().text(
        rect.center(),
        egui::Align2::CENTER_CENTER,
        label,
        bold(12.),
        ink,
    );
    response
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .clicked()
}

fn fraction(state: &State) -> f32 {
    state.received as f32 / state.size as f32
}

fn progress(ui: &mut Ui, state: &State) {
    let p = colors(ui);
    let value = fraction(state);
    ui.add(
        egui::ProgressBar::new(value)
            .desired_height(5.)
            .fill(p.accent),
    );
    let amount = format!(
        "{:.1} / {:.1} MB",
        state.received as f64 / 1e6,
        state.size as f64 / 1e6
    );
    ui.horizontal(|ui| {
        ui.label(RichText::new(amount).monospace().size(11.).color(p.muted));
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.label(
                RichText::new(format!("{:.0}%", 100. * value))
                    .font(bold(12.))
                    .color(p.emphasized),
            );
        });
    });
}
