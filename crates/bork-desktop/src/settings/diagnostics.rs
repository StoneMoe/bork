use super::{Settings, open_folder};
use crate::{
    app::App,
    icons::{Icon, accessible},
    style::{Text, bold, colors},
};
use bork_engine::{Diagnostics, DiscoverySource};
use eframe::egui::{self, Align, Layout, RichText, Ui, vec2};
use std::time::{Duration, Instant};

impl Settings {
    pub(super) fn diagnostics(&mut self, ui: &mut Ui, app: &mut App) {
        let lang = app.lang();
        let second = Duration::from_secs(1);
        if self.refreshed.is_none_or(|last| last.elapsed() >= second) {
            self.report = app.host.engine.diagnostic_snapshot().unwrap_or_default();
            self.refreshed = Some(Instant::now());
        }
        ui.ctx().request_repaint_after(second);
        self.diagnostic_report(ui, lang);
        file_logging(ui, app);
        heading(ui, lang.t("版本", "Version"), None);
        ui.horizontal(|ui| {
            code(ui, crate::VERSION);
            app.updates.diagnostics(ui, lang, app.state.room.is_some());
        });
        let d = &self.report;
        heading(ui, lang.t("本机端点", "Local endpoint"), None);
        if let Some(listen) = d.listen {
            code(ui, format!("{listen} (UDP)"));
        } else {
            note(
                ui,
                lang.t(
                    "加入房间后打开 UDP 端点。",
                    "The UDP endpoint opens when you join a room.",
                ),
            );
        }
        addresses(ui, d, lang);
        mapping(ui, d, lang);
        services(ui, d, lang);
    }

    fn diagnostic_report(&mut self, ui: &mut Ui, lang: Text) {
        let copied = self
            .copied
            .is_some_and(|at| at.elapsed() < Duration::from_secs(2));
        title_row(ui, lang.t("诊断报告", "Diagnostic report"), |ui| {
            let (icon, label, ink) = if copied {
                (Icon::Check, lang.t("已复制", "Copied"), colors(ui).green)
            } else {
                (
                    Icon::Copy,
                    lang.t("复制报告", "Copy report"),
                    colors(ui).accent,
                )
            };
            if action(ui, icon, label, ink).clicked() {
                let report = format!(
                    "Bork {}\n{} {}\n{}",
                    crate::VERSION,
                    std::env::consts::OS,
                    std::env::consts::ARCH,
                    self.report.report()
                );
                ui.ctx().copy_text(report);
                self.copied = Some(Instant::now());
            }
        });
        note(
            ui,
            lang.t(
                "报告包含本机和其他成员的 IP 地址，请仅与可信的人分享。",
                "The report includes your IP addresses and those of other members. Share it only with people you trust.",
            ),
        );
    }
}

fn file_logging(ui: &mut Ui, app: &mut App) {
    let lang = app.lang();
    title_row(ui, lang.t("文件日志", "File logging"), |ui| {
        let Some(path) = &app.host.logs else {
            ui.label(
                RichText::new(lang.t("未启用", "Off"))
                    .size(11.)
                    .color(colors(ui).faint),
            );
            return;
        };
        let label = lang.t("打开目录", "Open folder");
        if action(ui, Icon::Folder, label, colors(ui).accent).clicked()
            && open_folder(path).is_err()
        {
            app.warn(lang.t("无法打开日志目录", "Could not open log folder"));
        }
    });
    if let Some(path) = &app.host.logs {
        code(ui, path.join("bork.log").display().to_string());
    } else {
        note(
            ui,
            lang.t(
                "使用 --log-file 启动 Bork，可将本次运行的日志写入文件。",
                "Start Bork with --log-file to save logs for this session.",
            ),
        );
    }
}

fn action(ui: &mut Ui, icon: Icon, label: &str, ink: egui::Color32) -> egui::Response {
    let text = ui.painter().layout_no_wrap(label.into(), bold(11.), ink);
    let (rect, response) =
        ui.allocate_exact_size(vec2(text.size().x + 21., 26.), egui::Sense::click());
    accessible(ui, &response, label);
    if response.hovered() || response.has_focus() {
        ui.painter()
            .rect_filled(rect.expand2(vec2(6., 0.)), 6, ink.gamma_multiply(0.09));
    }
    icon.paint(ui.painter(), rect.left_center() + vec2(8., 0.), 16., ink);
    ui.painter().galley(
        rect.right_center() - vec2(text.size().x, text.size().y / 2.),
        text,
        ink,
    );
    response.on_hover_cursor(egui::CursorIcon::PointingHand)
}

fn heading(ui: &mut Ui, label: &str, count: Option<usize>) {
    title_row(ui, label, |ui| {
        if let Some(count) = count {
            ui.label(
                RichText::new(count.to_string())
                    .monospace()
                    .size(10.)
                    .color(colors(ui).accent),
            );
        }
    });
}

fn title_row(ui: &mut Ui, label: &str, trailing: impl FnOnce(&mut Ui)) {
    if ui.min_rect().height() > 0. {
        ui.add_space(20.);
    }
    ui.horizontal(|ui| {
        ui.spacing_mut().interact_size.y = 13.;
        ui.label(
            RichText::new(label)
                .font(bold(10.))
                .color(colors(ui).muted)
                .extra_letter_spacing(0.4),
        );
        ui.with_layout(Layout::right_to_left(Align::Center), trailing);
    });
    ui.add_space(2.);
}

fn note(ui: &mut Ui, label: &str) {
    ui.add(egui::Label::new(RichText::new(label).size(11.).color(colors(ui).faint)).wrap());
}

fn code(ui: &mut Ui, value: impl Into<String>) {
    ui.add(
        egui::Label::new(RichText::new(value).monospace().size(11.))
            .wrap()
            .selectable(true),
    );
}

fn addresses(ui: &mut Ui, d: &Diagnostics, lang: Text) {
    heading(
        ui,
        lang.t("本机候选地址", "Local candidates"),
        Some(d.local.len()),
    );
    if d.local.is_empty() {
        note(
            ui,
            lang.t(
                "加入房间后开始收集本机候选地址。",
                "Local candidates are collected when you join.",
            ),
        );
    }
    for addr in &d.local {
        code(ui, addr.to_string());
    }
    heading(
        ui,
        lang.t("远端候选地址", "Remote candidates"),
        Some(d.remote.len()),
    );
    if d.remote.is_empty() {
        let hint = if d.listen.is_none() {
            lang.t(
                "加入房间后开始收集远端候选地址。",
                "Remote candidates are collected when you join.",
            )
        } else {
            lang.t("尚未收到其他成员的候选地址。", "No remote candidates yet.")
        };
        note(ui, hint);
    }
    for (addr, hint) in &d.remote {
        let source = match hint.source {
            DiscoverySource::Mdns => "mDNS",
            DiscoverySource::Local => lang.t("同机", "Local"),
            DiscoverySource::Tracker => "Tracker",
            DiscoverySource::Topology => lang.t("拓扑", "Topology"),
            DiscoverySource::Recent => lang.t("最近连接", "Recent"),
        };
        let ttl = hint
            .expires
            .saturating_duration_since(Instant::now())
            .as_secs();
        code(ui, format!("{addr}   {source} · {ttl}s"));
    }
}

fn mapping(ui: &mut Ui, d: &Diagnostics, lang: Text) {
    if let Some(protocols) = &d.gateway_protocols {
        heading(ui, lang.t("网关端口映射", "Gateway port mapping"), None);
        if protocols.is_empty() {
            note(
                ui,
                lang.t(
                    "网关未提供可用的映射协议。",
                    "No port mapping protocol available.",
                ),
            );
        } else {
            code(ui, protocols.join(" · "));
        }
        if let Some(addr) = d.mapping {
            code(ui, addr.to_string());
        }
    }
    if !d.failures.is_empty() {
        heading(ui, lang.t("发现服务异常", "Discovery errors"), None);
        code(ui, d.failures.join(" · "));
    }
    heading(ui, lang.t("UDP 打洞探测", "UDP hole punching"), None);
    let (rounds, packets) = (d.prediction_rounds, d.prediction_packets);
    code(
        ui,
        lang.t(
            &format!("已尝试 {rounds} 轮端口预测，{packets} 个探测包已进入发送队列"),
            &format!("{rounds} port prediction rounds, {packets} probes queued"),
        ),
    );
}

fn services(ui: &mut Ui, d: &Diagnostics, lang: Text) {
    heading(ui, lang.t("STUN 探测", "STUN probes"), None);
    if d.stun.is_empty() {
        let status = if !d.stun_enabled {
            lang.t("已禁用 STUN 探测。", "STUN is off.")
        } else if d.listen.is_none() {
            lang.t("加入房间后开始 STUN 探测。", "STUN starts when you join.")
        } else {
            lang.t("尚未获得 STUN 探测结果。", "No STUN results yet.")
        };
        note(ui, status);
    }
    for (server, mapped) in &d.stun {
        code(ui, format!("{server} → {mapped}"));
    }
    heading(ui, lang.t("Tracker 公告", "Tracker announcements"), None);
    if d.trackers.is_empty() {
        let status = if !d.tracker_enabled {
            lang.t("已禁用 Tracker 公告。", "Tracker announcements are off.")
        } else if d.listen.is_none() {
            lang.t(
                "加入房间后开始 Tracker 公告。",
                "Announcements start when you join.",
            )
        } else {
            lang.t("等待 Tracker 响应。", "Waiting for a tracker response.")
        };
        note(ui, status);
    }
    for ((server, addr), count) in &d.trackers {
        code(ui, format!("{server} · {addr}"));
        let status = count
            .map(|n| format!("{} {n}", lang.t("返回地址数", "Addresses received")))
            .unwrap_or_else(|| lang.t("公告失败", "Announcement failed").into());
        note(ui, &status);
    }
}
