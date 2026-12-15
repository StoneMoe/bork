mod install;

use crate::{
    icons::{Icon, accessible},
    style::{Text, bold, colors},
};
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
    preparing: Option<mpsc::Receiver<io::Result<Prepared>>>,
    install_failed: bool,
    #[cfg(feature = "screenshots")]
    sample: Option<State>,
    #[cfg(feature = "screenshots")]
    preview_header: bool,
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

    pub fn check_if_due(&self) {
        if let Some((updater, _)) = &self.live {
            updater.check_if_due();
        }
    }

    fn state(&self) -> Option<State> {
        if self.preparing.is_some() {
            return None;
        }
        #[cfg(feature = "screenshots")]
        if let Some(sample) = &self.sample {
            return Some(sample.clone());
        }
        self.live.as_ref().map(|(updater, _)| updater.state())
    }

    pub fn header(&mut self, ui: &mut Ui, lang: Text, in_room: bool) {
        let Some(state) = self.state() else { return };
        let p = colors(ui);
        let tint = match state.phase {
            Phase::Available if self.install_failed => p.warning,
            Phase::Available | Phase::Downloading => p.accent,
            Phase::Ready => p.green,
            Phase::DownloadFailed => p.warning,
            _ => return,
        };
        let label = self.title(lang, state.phase);
        let response = Icon::Download.tinted(ui, label, tint);
        if state.phase == Phase::Downloading {
            let rect = response.rect.shrink(7.);
            let end = rect.left() + rect.width() * fraction(&state);
            ui.painter()
                .hline(rect.left()..=end, rect.bottom() + 2., p.hairline(tint));
        }
        self.popup(ui, response, lang, in_room, &state, true);
    }

    pub fn diagnostics(&mut self, ui: &mut Ui, lang: Text, in_room: bool) {
        let Some(state) = self.state() else { return };
        let p = colors(ui);
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            match state.phase {
                Phase::Checking => {
                    ui.add(egui::Spinner::new().size(13.).color(p.accent));
                    ui.colored_label(p.muted, lang.t("正在检查更新", "Checking for updates"));
                }
                Phase::Current | Phase::CheckFailed => {
                    if ui.link(lang.t("检查更新", "Check for updates")).clicked()
                        && let Some((updater, _)) = &self.live
                    {
                        updater.check();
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

    fn title(&self, lang: Text, phase: Phase) -> &'static str {
        match phase {
            Phase::Available if self.install_failed => lang.t("更新未安装", "Update not installed"),
            Phase::Downloading => lang.t("正在下载更新", "Downloading update"),
            Phase::Ready => lang.t("更新已就绪", "Update ready"),
            Phase::DownloadFailed => lang.t("下载未完成", "Download incomplete"),
            _ => lang.t("发现新版本", "Update available"),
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
        let frame = egui::Frame::popup(ui.style())
            .inner_margin(15)
            .corner_radius(11)
            .stroke(p.hairline(p.accent.gamma_multiply(0.25)));
        let popup = egui::Popup::from_toggle_button_response(&r)
            .id(ui.scope_id().with(("update", header)))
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
            let version = format!("Bork {}  →  {}", crate::VERSION, state.version);
            ui.label(
                RichText::new(version)
                    .monospace()
                    .size(12.)
                    .color(p.emphasized),
            );
            ui.add_space(4.);
            if state.phase == Phase::Downloading {
                progress(ui, state);
            } else {
                self.action(ui, lang, in_room, state);
            }
        });
    }

    fn hint(&self, lang: Text, phase: Phase, blocked: bool) -> &'static str {
        match phase {
            Phase::Ready if blocked => lang.t(
                "校验通过。离开房间后即可安装。",
                "Verified. Leave the room to install.",
            ),
            Phase::Ready => lang.t(
                "签名和文件校验通过。重启后使用新版本。",
                "Signature and download verified. Restart Bork to update.",
            ),
            Phase::DownloadFailed => lang.t(
                "下载或校验失败。当前版本未更改。",
                "Download or verification failed. Bork is unchanged.",
            ),
            _ if self.install_failed => lang.t(
                "请确认应用目录可写，然后再试。",
                "Check that the app folder is writable, then retry.",
            ),
            _ => lang.t(
                "下载后自动校验，由你决定何时安装。",
                "Bork will verify the download and ask before installing.",
            ),
        }
    }

    fn action_label(&self, lang: Text, state: &State) -> String {
        if state.phase == Phase::Ready {
            return lang.t("重启并更新", "Restart and update").to_owned();
        }
        let action = if state.phase == Phase::DownloadFailed || self.install_failed {
            lang.t("重新下载", "Retry download")
        } else {
            lang.t("下载更新", "Download")
        };
        format!("{action}   ·   {:.1} MB", state.size as f64 / 1e6)
    }

    fn action(&mut self, ui: &mut Ui, lang: Text, in_room: bool, state: &State) {
        let p = colors(ui);
        let ready = state.phase == Phase::Ready;
        let blocked = ready && in_room;
        let hint = self.hint(lang, state.phase, blocked);
        ui.add(egui::Label::new(RichText::new(hint).size(12.).color(p.muted)).wrap());
        ui.add_space(6.);
        let label = self.action_label(lang, state);
        let pressed = ui.add_enabled_ui(!blocked, |ui| primary_button(ui, &label));
        if pressed.inner
            && !blocked
            && let Some((updater, installation)) = &self.live
        {
            self.install_failed = false;
            if ready {
                self.preparing = Some(stage(
                    updater.clone(),
                    installation.clone(),
                    ui.ctx().clone(),
                ));
                ui.close();
            } else {
                updater.download();
            }
        }
    }

    pub fn installing(&mut self, ctx: &Context, lang: Text, in_room: bool) {
        let Some(rx) = &self.preparing else { return };
        let result = match rx.try_recv() {
            Err(mpsc::TryRecvError::Empty) => {
                egui::Modal::new(egui::Id::unique("install-update")).show(ctx, |ui| {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label(lang.t("正在准备更新…", "Preparing update…"));
                    });
                });
                return;
            }
            Err(mpsc::TryRecvError::Disconnected) => Err(io::Error::other("更新准备中断")),
            Ok(result) => result,
        };
        self.preparing = None;
        let Some((_, installation)) = &self.live else {
            return;
        };
        if in_room {
            return;
        }
        // 用户若在准备阶段关闭程序，后台任务不能自行替换应用。
        match result.and_then(|ready| installation.restart(ready)) {
            Ok(()) => ctx.send_viewport_cmd(egui::ViewportCommand::Close),
            Err(err) => {
                tracing::warn!(%err, "无法安装更新");
                self.install_failed = true;
                ctx.request_repaint();
            }
        }
    }

    #[cfg(feature = "screenshots")]
    pub fn preview(&mut self, scene: &str) {
        self.preview_header = !scene.contains("settings");
        self.sample = Some(State {
            phase: if scene.contains("progress") {
                Phase::Downloading
            } else if scene.contains("ready") {
                Phase::Ready
            } else if scene.contains("failed") {
                Phase::DownloadFailed
            } else {
                Phase::Available
            },
            version: "1.4.0".into(),
            received: 18_230_000,
            size: 29_312_512,
        });
    }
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
