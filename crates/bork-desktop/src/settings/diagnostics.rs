use super::Settings;
use crate::{
    app::App,
    icons::{Icon, accessible},
    style::{Text, bold, colors},
};
use bork_engine::{Diagnostics, DiscoverySource, Engine, StunProbe, TrackerError, TrackerStatus};
use eframe::egui::{self, RichText, Ui, vec2};
use std::{
    io::{self, Write},
    path::Path,
    time::{Duration, Instant},
};

impl Settings {
    pub(super) fn diagnostics(&mut self, ui: &mut Ui, app: &mut App) {
        let lang = app.lang();
        let second = Duration::from_secs(1);
        if self.refreshed.is_none() {
            self.via_tunnel = bork_engine::public_route_uses_tunnel();
        }
        if self.refreshed.is_none_or(|last| last.elapsed() >= second) {
            self.report = app.engine.diagnostic_snapshot().unwrap_or_default();
            self.refreshed = Some(Instant::now());
        }
        ui.ctx().request_repaint_after(second);
        title_row(ui, lang.t("版本", "Version"), |ui| {
            code(ui, crate::VERSION);
            app.updates.diagnostics(ui, lang, app.state.room.is_some());
        });

        ui.add_space(12.);
        self.diagnostic_report(ui, lang, &app.engine);

        let d = &self.report;
        ui.add_space(14.);
        ui.separator();
        ui.add_space(14.);
        title_row(ui, lang.t("公网出口", "Internet route"), |ui| {
            note(
                ui,
                match self.via_tunnel {
                    Some(true) => lang.t("检测到隧道", "Tunnel detected"),
                    Some(false) => lang.t("未检测到隧道", "No tunnel detected"),
                    None => lang.t("无法判断", "Unknown"),
                },
            );
        });
        title_row(ui, lang.t("本机端点", "Local endpoint"), |ui| {
            if let Some(listen) = d.listen {
                code(ui, format!("{listen}  ·  UDP"));
            } else if app.state.room.is_some() {
                note(ui, lang.t("正在打开 UDP 端点", "Opening UDP endpoint"));
            } else {
                note(ui, lang.t("未加入房间", "Not in a room"));
            }
        });
        failures(ui, d, lang);
        network_sections(ui, d, lang);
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
    columns(ui, 0.38, |ui| title(ui, label), trailing);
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

fn section_title(ui: &mut Ui, label: &str, trailing: impl FnOnce(&mut Ui)) {
    ui.add_space(12.);
    title_row(ui, label, trailing);
}

fn port_prediction(ui: &mut Ui, d: &Diagnostics, lang: Text) {
    section_title(ui, lang.t("UDP 端口预测", "UDP port prediction"), |ui| {
        let rounds = d.prediction_rounds;
        let packets = d.prediction_packets;
        status(
            ui,
            lang.t(
                &format!("{rounds} 轮  ·  已排队 {packets} 个探测包"),
                &format!("Rounds: {rounds}  ·  Probes queued: {packets}"),
            ),
            colors(ui).accent,
        );
    });
}

fn port_mapping(ui: &mut Ui, d: &Diagnostics, lang: Text) {
    let palette = colors(ui);
    let protocols = d.gateway_protocols.as_deref();
    let (label, ink) = if d.mapping.is_some() {
        (lang.t("已映射", "Mapped"), palette.green)
    } else if !d.mapping_enabled {
        (lang.t("已关闭", "Off"), palette.muted)
    } else if protocols == Some(&[]) {
        (
            lang.t("无可用协议", "No protocol available"),
            palette.warning,
        )
    } else if protocols.is_none() && d.failures.contains(&"gateway") {
        (lang.t("探测失败", "Probe failed"), palette.warning)
    } else if protocols.is_some() {
        (lang.t("尚未映射", "Not mapped"), palette.muted)
    } else {
        (lang.t("等待网关响应", "Waiting for gateway"), palette.muted)
    };
    section_title(ui, lang.t("网关端口映射", "Port mapping"), |ui| {
        status(ui, label, ink)
    });
    if let Some(addr) = d.mapping {
        code(ui, addr.to_string());
    }
    if let Some(protocols) = protocols {
        if !protocols.is_empty() {
            note(
                ui,
                &format!(
                    "{}  {}",
                    lang.t("可用协议", "Available protocols"),
                    protocols.join("  ·  ")
                ),
            );
        } else if d.mapping.is_none() {
            note(ui, mapping_impact(lang));
        }
    }
}

fn mapping_impact(lang: Text) -> &'static str {
    lang.t(
        "没有端口映射时，部分成员可能无法与你直连。Bork 会继续尝试其他连接方式。通话正常就无需处理。",
        "Without port mapping, some members may not be able to connect to you directly. Bork will try other ways to connect. If calls work, no action is needed.",
    )
}

fn failures(ui: &mut Ui, d: &Diagnostics, lang: Text) {
    // Tracker 按地址记录公告结果。在页面顶部汇总失败次数。
    let failed = d
        .trackers
        .values()
        .filter(|result| result.peers.is_err())
        .count();
    let stun = d.dns_errors.len()
        + d.probes
            .values()
            .filter(|p| matches!(p, StunProbe::Timeout))
            .count();
    if d.failures.is_empty() && failed == 0 && stun == 0 {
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
        for &error in &d.failures {
            if error == "gateway" {
                warn(lang.t("自动端口映射探测失败", "Port mapping discovery failed"));
                if d.mapping.is_none() && d.gateway_protocols.is_none() {
                    warn(mapping_impact(lang));
                }
            } else {
                warn(match error {
                    "local" => lang.t("同机发现不可用", "Local discovery unavailable"),
                    "mDNS" => lang.t("mDNS 发现不可用", "mDNS unavailable"),
                    other => other,
                });
            }
        }
        if stun > 0 {
            warn(lang.t(
                &format!("{stun} 项 STUN 探测失败"),
                &format!("Failed STUN probes: {stun}"),
            ));
        }
        if failed > 0 {
            warn(lang.t(
                &format!("{failed} 项 Tracker 公告失败"),
                &format!("Failed Tracker announcements: {failed}"),
            ));
        }
    });
}

fn results(ui: &mut Ui, label: &str, is_empty: bool, empty: &str, contents: impl FnOnce(&mut Ui)) {
    ui.add_space(12.);
    title(ui, label);
    ui.add_space(4.);
    if is_empty {
        note(ui, empty);
    } else {
        ui.scope(|ui| {
            ui.spacing_mut().item_spacing.y = 5.;
            ui.spacing_mut().interact_size.y = 18.;
            contents(ui);
        });
    }
}

fn row(ui: &mut Ui, left: impl FnOnce(&mut Ui), right: impl FnOnce(&mut Ui)) {
    columns(ui, 0.53, left, right);
}

fn columns(ui: &mut Ui, split: f32, left: impl FnOnce(&mut Ui), right: impl FnOnce(&mut Ui)) {
    let width = ui.available_width();
    ui.horizontal_top(|ui| {
        ui.spacing_mut().item_spacing.x = 16.;
        ui.vertical(|ui| {
            ui.set_width(width * split - 16.);
            ui.horizontal_wrapped(left);
        });
        ui.vertical(|ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.x = 10.;
            ui.horizontal_wrapped(right);
        });
    });
}

fn status(ui: &mut Ui, label: &str, color: egui::Color32) {
    ui.add(egui::Label::new(RichText::new(label).font(bold(11.)).color(color)).wrap());
}

fn network_sections(ui: &mut Ui, d: &Diagnostics, lang: Text) {
    let offline = lang.t(
        "加入房间后开始收集地址。",
        "Address discovery starts when you join a room.",
    );
    results(
        ui,
        lang.t("本机候选地址", "Local candidates"),
        d.local.is_empty(),
        if d.listen.is_some() {
            lang.t("尚未发现可用的本机地址。", "No local addresses found yet.")
        } else {
            offline
        },
        |ui| {
            for addr in &d.local {
                row(
                    ui,
                    |ui| code(ui, addr.to_string()),
                    |ui| {
                        if let Some(name) = d.interfaces.get(addr) {
                            status(
                                ui,
                                if name.is_empty() {
                                    lang.t("本机端点", "Local endpoint")
                                } else {
                                    lang.t("网卡", "Interface")
                                },
                                colors(ui).accent,
                            );
                            if !name.is_empty() {
                                note(ui, name);
                            }
                        }
                        if Some(*addr) == d.mapping {
                            status(ui, lang.t("端口映射", "Port mapping"), colors(ui).accent);
                        }
                        for (server, mapped) in &d.stun {
                            if mapped == addr {
                                status(ui, lang.t("STUN 响应", "STUN response"), colors(ui).accent);
                                note(ui, &server.to_string());
                            }
                        }
                    },
                );
            }
        },
    );
    if d.listen.is_some() {
        port_prediction(ui, d, lang);
        port_mapping(ui, d, lang);
    }
    services(ui, d, lang);
    results(
        ui,
        lang.t("远端候选地址", "Remote candidates"),
        d.remote.is_empty(),
        if d.listen.is_some() {
            lang.t(
                "尚未收到其他成员的地址。",
                "No remote addresses received yet.",
            )
        } else {
            offline
        },
        |ui| {
            for (addr, hint) in &d.remote {
                let source = match hint.source {
                    DiscoverySource::Mdns => "mDNS",
                    DiscoverySource::Local => lang.t("同机", "Local"),
                    DiscoverySource::Tracker => "Tracker",
                    DiscoverySource::Topology => lang.t("拓扑", "Topology"),
                    DiscoverySource::Recent => lang.t("最近连接", "Recent"),
                };
                let ttl = remaining(hint.expires);
                row(
                    ui,
                    |ui| code(ui, addr.to_string()),
                    |ui| {
                        status(ui, source, colors(ui).accent);
                        note(
                            ui,
                            lang.t(&format!("{ttl} 秒后过期"), &format!("Expires in {ttl}s")),
                        );
                    },
                );
            }
        },
    );
}

fn remaining(deadline: Instant) -> u64 {
    deadline
        .saturating_duration_since(Instant::now())
        .as_secs_f64()
        .ceil() as u64
}

fn services(ui: &mut Ui, d: &Diagnostics, lang: Text) {
    let empty = |enabled: bool| {
        if !enabled {
            lang.t("已关闭", "Off")
        } else if d.listen.is_none() {
            lang.t("加入房间后启动。", "Starts when you join a room.")
        } else {
            lang.t("等待响应", "Waiting for a response")
        }
    };
    results(
        ui,
        lang.t("STUN 探测", "STUN probes"),
        d.probes.is_empty() && d.dns_errors.is_empty(),
        empty(d.stun_enabled),
        |ui| {
            for server in &d.dns_errors {
                row(
                    ui,
                    |ui| code(ui, server),
                    |ui| {
                        status(
                            ui,
                            lang.t("未解析到可用地址", "No usable DNS result"),
                            colors(ui).warning,
                        )
                    },
                );
            }
            for (index, (server, probe)) in d.probes.iter().enumerate() {
                if index > 0 {
                    ui.add_space(6.);
                }
                row(
                    ui,
                    |ui| {
                        code(
                            ui,
                            format!(
                                "{server}  ·  {}",
                                if server.is_ipv4() { "IPv4" } else { "IPv6" }
                            ),
                        );
                    },
                    |ui| match probe {
                        StunProbe::Waiting => note(ui, lang.t("探测中", "Probing")),
                        StunProbe::Timeout => status(
                            ui,
                            lang.t("未收到有效响应", "No valid response"),
                            colors(ui).warning,
                        ),
                        StunProbe::Success(elapsed) => {
                            let ms = elapsed.as_millis().max(1);
                            status(
                                ui,
                                lang.t(&format!("耗时 {ms} ms"), &format!("{ms} ms")),
                                colors(ui).green,
                            );
                        }
                    },
                );
                if let Some(mapped) = d.stun.get(server) {
                    let label = if matches!(probe, StunProbe::Timeout) {
                        lang.t("上次映射", "Last mapping")
                    } else {
                        lang.t("映射地址", "Mapped address")
                    };
                    note(ui, &format!("{label}  {mapped}"));
                }
            }
        },
    );
    results(
        ui,
        lang.t("Tracker 公告", "Tracker announcements"),
        d.trackers.is_empty(),
        empty(d.tracker_enabled),
        |ui| {
            let mut items = d.trackers.iter().peekable();
            while let Some(((provider, _), _)) = items.peek().copied() {
                let palette = colors(ui);
                egui::Frame::new()
                    .fill(palette.surface)
                    .stroke(palette.border)
                    .corner_radius(7)
                    .inner_margin(10)
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        code(ui, provider);
                        ui.separator();
                        while let Some(((_, addr), announcement)) =
                            items.next_if(|((site, _), _)| site == provider)
                        {
                            ui.push_id((provider, addr), |ui| {
                                tracker_row(ui, lang, *addr, announcement)
                            });
                            if items.peek().is_some_and(|((site, _), _)| site == provider) {
                                ui.add_space(6.);
                            }
                        }
                    });
            }
        },
    );
}

fn tracker_row(ui: &mut Ui, lang: Text, addr: std::net::SocketAddr, announcement: &TrackerStatus) {
    let secs = remaining(announcement.next);
    let row = ui
        .scope_builder(
            egui::UiBuilder::new().sense(egui::Sense::focusable_noninteractive()),
            |ui| {
                ui.set_width(ui.available_width());
                row(
                    ui,
                    |ui| {
                        note(ui, lang.t("请求地址", "Request address"));
                        code(ui, addr.to_string());
                    },
                    |ui| {
                        if announcement.peers.is_err() {
                            status(
                                ui,
                                lang.t("公告失败", "Announcement failed"),
                                colors(ui).warning,
                            );
                        }
                        if secs == 0 {
                            note(ui, lang.t("公告中", "Announcing"));
                        } else {
                            note(
                                ui,
                                lang.t(
                                    &format!("{secs} 秒后再次公告"),
                                    &format!("Next announcement in {secs}s"),
                                ),
                            );
                        }
                    },
                )
            },
        )
        .response;
    let dismissed = row.id.with("dismissed");
    let active = row.has_focus() || egui::Tooltip::should_show_tooltip(&row, true);
    if !active {
        ui.data_mut(|d| d.remove::<bool>(dismissed));
        return;
    }
    if ui.data(|d| d.get_temp::<bool>(dismissed).unwrap_or_default()) {
        return;
    }
    if ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape)) {
        ui.data_mut(|d| d.insert_temp(dismissed, true));
        return;
    }
    let wide = announcement
        .peers
        .as_ref()
        .is_ok_and(|peers| peers.iter().any(std::net::SocketAddr::is_ipv6));
    let width = if wide { 340.0_f32 } else { 194.0_f32 }
        .min((ui.ctx().content_rect().width() - 40.).max(0.));
    let mut tip = egui::Tooltip::for_widget(&row).gap(2.).width(width);
    tip.popup = tip.popup.align(egui::RectAlign::BOTTOM_END).frame(
        crate::style::popup_frame(ui.ctx())
            .inner_margin(12)
            .corner_radius(8),
    );
    tip.show(|ui| {
        ui.set_width(width);
        ui.spacing_mut().item_spacing.y = 4.;
        ui.spacing_mut().interact_size.y = 16.;
        tracker_details(ui, lang, announcement);
    });
}

fn tracker_details(ui: &mut Ui, lang: Text, announcement: &TrackerStatus) {
    let palette = colors(ui);
    if announcement.peers.is_err() {
        status(ui, lang.t("Tracker 错误", "Tracker error"), palette.warning);
    } else {
        status(
            ui,
            lang.t("本次返回的地址", "Addresses received"),
            palette.strong,
        );
    }
    match &announcement.peers {
        Err(error) => {
            let label = match error {
                TrackerError::Http(code) => &format!("HTTP {code}"),
                TrackerError::Timeout => lang.t("请求超时", "Timeout"),
                TrackerError::Connection => lang.t("无法连接 Tracker", "Connection failed"),
                TrackerError::Read => lang.t("读取响应失败", "Incomplete response"),
                TrackerError::TooLarge => lang.t("响应超过大小限制", "Response too large"),
                TrackerError::Redirect => lang.t("重定向地址不可用", "Invalid redirect"),
                TrackerError::RedirectLimit => lang.t("重定向次数过多", "Too many redirects"),
                TrackerError::Request => lang.t("请求地址无效", "Invalid request"),
                TrackerError::Closed => lang.t("公告已停止", "Closed"),
                TrackerError::Response => lang.t("Tracker 响应无效", "Invalid response"),
            };
            note(ui, label);
        }
        Ok(peers) if peers.is_empty() => note(
            ui,
            lang.t("本次公告未返回可用地址。", "No usable addresses returned."),
        ),
        Ok(peers) => {
            ui.separator();
            egui::ScrollArea::vertical()
                .max_height(160.)
                .show(ui, |ui| {
                    for addr in peers.iter() {
                        ui.add(
                            egui::Label::new(
                                RichText::new(addr.to_string())
                                    .monospace()
                                    .size(11.)
                                    .color(colors(ui).accent),
                            )
                            .wrap()
                            .selectable(true),
                        );
                    }
                });
        }
    }
}
