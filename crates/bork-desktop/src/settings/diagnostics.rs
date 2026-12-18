use super::Settings;
use crate::{
    app::App,
    icons::{Icon, accessible},
    style::{Text, bold, colors},
};
use bork_engine::{Diagnostics, DiscoverySource, Engine};
use eframe::egui::{self, Align, Layout, RichText, Ui, vec2};
use std::{
    io::{self, Write},
    path::Path,
    time::{Duration, Instant},
};

impl Settings {
    pub(super) fn diagnostics(&mut self, ui: &mut Ui, app: &mut App) {
        let lang = app.lang();
        let second = Duration::from_secs(1);
        if self.refreshed.is_none_or(|last| last.elapsed() >= second) {
            self.report = app.engine.diagnostic_snapshot().unwrap_or_default();
            self.refreshed = Some(Instant::now());
        }
        ui.ctx().request_repaint_after(second);
        self.diagnostic_report(ui, lang, &app.engine);
        ui.add_space(18.);
        ui.horizontal(|ui| {
            title(ui, lang.t("版本", "Version"));
            code(ui, crate::VERSION);
            app.updates.diagnostics(ui, lang, app.state.room.is_some());
        });

        let d = &self.report;
        ui.add_space(14.);
        ui.separator();
        ui.add_space(14.);
        title_row(ui, lang.t("网络连接", "Network"), |ui| {
            if let Some(listen) = d.listen {
                code(ui, format!("{}  {listen}", lang.t("本机 UDP", "Local UDP")));
            } else {
                note(ui, lang.t("未加入房间", "Not in a room"));
            }
        });
        if d.listen.is_none() {
            note(
                ui,
                lang.t(
                    "加入房间后可查看候选地址和网络探测结果。",
                    "Join a room to view candidate addresses and network checks.",
                ),
            );
            return;
        }
        mapping(ui, d, lang);
        failures(ui, d, lang);
        services(ui, d, lang);
        addresses(ui, d, lang);
    }

    fn diagnostic_report(&mut self, ui: &mut Ui, lang: Text, engine: &Engine) {
        let saved = self
            .report_saved
            .is_some_and(|at| at.elapsed() < Duration::from_secs(2));
        title_row(ui, lang.t("诊断报告", "Diagnostic report"), |ui| {
            let (icon, label, ink) = if saved {
                (Icon::Check, lang.t("已保存", "Saved"), colors(ui).green)
            } else {
                (
                    Icon::Download,
                    lang.t("另存为…", "Save as…"),
                    colors(ui).accent,
                )
            };
            if action(ui, icon, label, ink).clicked()
                && let Some(path) = rfd::FileDialog::new()
                    .set_title(lang.t("保存诊断报告", "Save diagnostic report"))
                    .set_file_name("Bork-diagnostics.txt")
                    .add_filter(lang.t("文本文件", "Text files"), &["txt"])
                    .save_file()
            {
                if save_report(engine, &path).is_ok() {
                    self.report_saved = Some(Instant::now());
                } else {
                    self.report_saved = None;
                    let _ = rfd::MessageDialog::new()
                        .set_title("Bork")
                        .set_description(lang.t(
                            "无法保存诊断报告。",
                            "Could not save the diagnostic report.",
                        ))
                        .set_level(rfd::MessageLevel::Error)
                        .show();
                }
            }
        });
        note(
            ui,
            lang.t(
                "报告包含近期日志、本机和其他成员的 IP 地址。请仅与可信的人分享。",
                "The report includes recent logs and IP addresses for you and other members. Share it only with people you trust.",
            ),
        );
    }
}

fn save_report(engine: &Engine, path: &Path) -> io::Result<()> {
    let report = engine.diagnostics().map_err(io::Error::other)?;
    let dir = path.parent().ok_or(io::ErrorKind::InvalidInput)?;
    // 用户在系统对话框确认覆盖后，仍要避免写入中途失败时截断原文件。
    let mut file = tempfile::NamedTempFile::new_in(dir)?;
    write!(file, "Bork {}\n{report}", crate::VERSION)?;
    file.persist(path)?;
    Ok(())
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

fn title(ui: &mut Ui, label: &str) {
    ui.label(
        RichText::new(label)
            .font(bold(13.))
            .color(colors(ui).strong),
    );
}

fn title_row(ui: &mut Ui, label: &str, trailing: impl FnOnce(&mut Ui)) {
    ui.horizontal(|ui| {
        title(ui, label);
        ui.with_layout(Layout::right_to_left(Align::Center), trailing);
    });
    ui.add_space(4.);
}

fn note(ui: &mut Ui, label: &str) {
    ui.add(
        egui::Label::new(
            RichText::new(label)
                .size(11.)
                .line_height(Some(17.))
                .color(colors(ui).muted),
        )
        .wrap(),
    );
}

fn code(ui: &mut Ui, value: impl Into<String>) {
    ui.add(
        egui::Label::new(
            RichText::new(value)
                .monospace()
                .size(11.)
                .line_height(Some(17.))
                .color(colors(ui).text),
        )
        .wrap()
        .selectable(true),
    );
}

fn field(ui: &mut Ui, label: &str, contents: impl FnOnce(&mut Ui)) {
    ui.add_space(8.);
    ui.horizontal_top(|ui| {
        ui.vertical(|ui| {
            ui.set_width(115.);
            note(ui, label);
        });
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 3.;
            contents(ui);
        });
    });
}

fn mapping(ui: &mut Ui, d: &Diagnostics, lang: Text) {
    let (rounds, packets) = (d.prediction_rounds, d.prediction_packets);
    field(ui, lang.t("UDP 端口预测", "UDP port prediction"), |ui| {
        code(
            ui,
            lang.t(
                &format!("已尝试 {rounds} 轮 · 已排队 {packets} 个探测包"),
                &format!("Rounds: {rounds} · Probes queued: {packets}"),
            ),
        );
    });
    if let Some(protocols) = &d.gateway_protocols {
        field(ui, lang.t("网关端口映射", "Port mapping"), |ui| {
            if protocols.is_empty() {
                note(
                    ui,
                    lang.t(
                        "网关未提供可用协议",
                        "No protocol available on this gateway",
                    ),
                );
            } else {
                code(ui, protocols.join(" · "));
            }
            if let Some(addr) = d.mapping {
                code(ui, addr.to_string());
            }
        });
    }
}

fn failures(ui: &mut Ui, d: &Diagnostics, lang: Text) {
    // Tracker 按地址记录公告结果。即使详情折叠，也要让用户看见失败的公告。
    let failed = d
        .trackers
        .values()
        .filter(|result| result.is_none())
        .count();
    if d.failures.is_empty() && failed == 0 {
        return;
    }
    field(ui, lang.t("发现服务异常", "Discovery errors"), |ui| {
        let mut warn = |message: &str| {
            ui.add(
                egui::Label::new(RichText::new(message).size(11.).color(colors(ui).warning))
                    .wrap()
                    .selectable(true),
            );
        };
        for error in &d.failures {
            warn(error);
        }
        if failed > 0 {
            warn(lang.t(
                &format!("{failed} 项 Tracker 公告失败"),
                &format!("Failed Tracker announcements: {failed}"),
            ));
        }
    });
}

fn results(ui: &mut Ui, label: &str, count: usize, empty: &str, contents: impl FnOnce(&mut Ui)) {
    ui.add_space(6.);
    if count == 0 {
        ui.horizontal(|ui| {
            ui.add_space(ui.spacing().indent);
            ui.label(RichText::new(label).size(12.).color(colors(ui).text));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| note(ui, empty));
        });
        return;
    }
    egui::CollapsingHeader::new(
        RichText::new(format!("{label}  ·  {count}"))
            .size(12.)
            .color(colors(ui).text),
    )
    .id_salt(label)
    .show(ui, |ui| {
        ui.spacing_mut().item_spacing.y = 4.;
        contents(ui);
    });
}

fn services(ui: &mut Ui, d: &Diagnostics, lang: Text) {
    ui.add_space(10.);
    let off = lang.t("已关闭", "Off");
    let pending = lang.t("等待响应", "Waiting for a response");
    results(
        ui,
        lang.t("STUN 探测", "STUN probes"),
        d.stun.len(),
        if d.stun_enabled { pending } else { off },
        |ui| {
            for (server, mapped) in &d.stun {
                code(ui, format!("{server} → {mapped}"));
            }
        },
    );
    results(
        ui,
        lang.t("Tracker 公告", "Tracker announcements"),
        d.trackers.len(),
        if d.tracker_enabled { pending } else { off },
        |ui| {
            for ((server, addr), count) in &d.trackers {
                code(ui, server.as_str());
                if let Some(n) = count {
                    code(
                        ui,
                        format!(
                            "{addr}   ·   {} {n}",
                            lang.t("返回地址数", "Addresses received")
                        ),
                    );
                } else {
                    code(
                        ui,
                        format!("{addr}   ·   {}", lang.t("公告失败", "Announcement failed")),
                    );
                }
            }
        },
    );
}

fn addresses(ui: &mut Ui, d: &Diagnostics, lang: Text) {
    results(
        ui,
        lang.t("本机候选地址", "Local candidates"),
        d.local.len(),
        lang.t("正在收集", "Collecting"),
        |ui| {
            for addr in &d.local {
                code(ui, addr.to_string());
            }
        },
    );
    results(
        ui,
        lang.t("远端候选地址", "Remote candidates"),
        d.remote.len(),
        lang.t("尚未收到", "None received yet"),
        |ui| {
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
        },
    );
}
