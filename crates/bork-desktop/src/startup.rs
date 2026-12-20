use crate::{
    app::App,
    icons::Icon,
    style::{self, Text},
};
use bork_engine::{ConfigFile, ConfigParseError, Error, Language, config_dir};
use eframe::egui::{self, Align, Layout, RichText, Ui, ViewportCommand, vec2};

pub enum Recovery {
    Failed(Error),
    Ready(Box<App>),
}

impl eframe::App for Recovery {
    fn logic(&mut self, ctx: &egui::Context, frame: &mut eframe::Frame) {
        if let Self::Ready(app) = self {
            app.logic(ctx, frame);
        }
    }

    fn ui(&mut self, ui: &mut Ui, frame: &mut eframe::Frame) {
        match self {
            Self::Ready(app) => app.ui(ui, frame),
            Self::Failed(error) => {
                if let Some(file) = prompt(ui, error) {
                    *self = restart(ui.ctx(), file).unwrap_or_else(Self::Failed);
                    ui.ctx().request_repaint();
                }
            }
        }
    }
}

fn restart(ctx: &egui::Context, file: ConfigFile) -> Result<Recovery, Error> {
    let dir = config_dir()?;
    file.reset(&dir).map_err(|e| {
        std::io::Error::new(
            e.kind(),
            format!("{}\n{e}", dir.join(file.name()).display()),
        )
    })?;
    let engine = crate::open_engine()?;
    if cfg!(windows) {
        ctx.send_viewport_cmd(ViewportCommand::Decorations(false));
    }
    Ok(Recovery::Ready(Box::new(App::from_engine(
        ctx.clone(),
        engine,
    ))))
}

fn prompt(ui: &mut Ui, error: &Error) -> Option<ConfigFile> {
    let lang = Text(Language::System.current());
    let parsed = match error {
        Error::Io(e) => e
            .get_ref()
            .and_then(|e| e.downcast_ref::<ConfigParseError>()),
        _ => None,
    };
    let p = style::colors(ui);
    style::paint_background(ui);
    egui::Area::new(egui::Id::unique("startup"))
        .anchor(egui::Align2::CENTER_CENTER, vec2(0., 0.))
        .show(ui.ctx(), |ui| {
            egui::Frame::new()
                .fill(p.panel)
                .stroke(p.border)
                .corner_radius(18)
                .shadow(ui.visuals().window_shadow)
                .inner_margin(32)
                .show(ui, |ui| {
                    ui.set_width(466.);
                    let file = parsed.map(|e| e.file);
                    heading(ui, lang, file);
                    ui.add_space(10.);
                    details(ui, lang, error, parsed);
                    ui.add_space(6.);
                    if let Some(file) = file {
                        let note = reset_note(lang, file);
                        ui.label(RichText::new(note).size(14.).color(p.text));
                    }
                    ui.add_space(14.);
                    actions(ui, lang, file)
                })
                .inner
        })
        .inner
}

fn heading(ui: &mut Ui, lang: Text, file: Option<ConfigFile>) {
    let p = style::colors(ui);
    ui.horizontal(|ui| {
        let (rect, _) = ui.allocate_exact_size(vec2(42., 42.), egui::Sense::hover());
        ui.painter()
            .circle_filled(rect.center(), 21., p.warning.gamma_multiply(0.14));
        Icon::Warning.paint(ui.painter(), rect.center(), 23., p.warning);
        ui.add_space(4.);
        let title = match file {
            Some(ConfigFile::Network) => {
                lang.t("无法解析网络配置", "Cannot parse network settings")
            }
            Some(ConfigFile::Preferences) => lang.t("无法解析偏好设置", "Cannot parse preferences"),
            None => lang.t("无法启动 Bork", "Could not start Bork"),
        };
        ui.label(RichText::new(title).font(style::bold(22.)).color(p.strong));
    });
}

fn reset_note(lang: Text, file: ConfigFile) -> &'static str {
    match file {
        ConfigFile::Network => lang.t(
            "重置只会恢复默认网络配置。昵称、音频设置和最近房间都会保留。",
            "Reset network settings only. Your nickname, audio settings and recent rooms will be kept.",
        ),
        ConfigFile::Preferences => lang.t(
            "重置将清空昵称和最近房间，恢复默认偏好与音频设置。网络配置不变。",
            "Reset preferences and audio settings, clearing your nickname and recent rooms. Network settings will be kept.",
        ),
    }
}

fn details(ui: &mut Ui, lang: Text, error: &Error, parsed: Option<&ConfigParseError>) {
    let p = style::colors(ui);
    egui::Frame::new()
        .fill(p.surface)
        .corner_radius(10)
        .inner_margin(16)
        .show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            egui::ScrollArea::vertical()
                .max_height(150.)
                .show(ui, |ui| {
                    if let Some(err) = parsed {
                        if let Ok(dir) = config_dir() {
                            ui.label(
                                RichText::new(dir.join(err.file.name()).display().to_string())
                                    .size(14.)
                                    .color(p.emphasized),
                            );
                        }
                        if let Some(at) = err.source.location() {
                            let (line, col) = (at.line(), at.column());
                            ui.label(
                                RichText::new(lang.t(
                                    &format!("第 {line} 行，第 {col} 列"),
                                    &format!("Line {line}, column {col}"),
                                ))
                                .size(13.)
                                .color(p.warning),
                            );
                        }
                        ui.label(
                            RichText::new(explanation(lang, err))
                                .size(14.)
                                .color(p.text),
                        );
                    } else {
                        let message = match error {
                            Error::Io(e) => e.to_string(),
                            e => e.to_string(),
                        };
                        ui.label(RichText::new(message).size(14.).color(p.text));
                    }
                });
        });
}

fn explanation(lang: Text, err: &ConfigParseError) -> String {
    let raw = err.source.to_string();
    // 解析器在类型错误前附加字段路径。这里只用路径补充可操作的提示。
    let field = raw.split_once(": ").map(|(key, _)| key);
    let hint = match field {
        Some("network.port_mapping") => lang.t(
            "port_mapping 只能填写 true 或 false。",
            "Set port_mapping to true or false.",
        ),
        Some("network.udp_listen") => lang.t(
            "udp_listen 需要地址和端口，例如 '[::]:0'。",
            "Use an address and port for udp_listen, such as '[::]:0'.",
        ),
        Some("network.tracker_urls" | "network.stun_servers") => lang.t(
            "服务器地址应写成列表。要禁用此服务，请填写 []。",
            "Use a list of servers, or [] to disable the service.",
        ),
        Some("preferences.language") => lang.t(
            "language 只能填写 auto、zh-CN 或 en。",
            "Set language to auto, zh-CN or en.",
        ),
        // 偏好文件可能含入房凭证，不展示解析器引用的原文。
        _ if err.file == ConfigFile::Preferences => lang.t(
            "偏好文件的 YAML 格式或字段类型有误。",
            "Invalid YAML syntax or field type in preferences.",
        ),
        _ => raw
            .rsplit_once(" at line ")
            .map_or(raw.as_str(), |(reason, _)| reason),
    };
    hint.to_owned()
}

fn actions(ui: &mut Ui, lang: Text, file: Option<ConfigFile>) -> Option<ConfigFile> {
    let p = style::colors(ui);
    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
        if let Some(file) = file {
            let label = lang.t("重置并启动", "Reset and start");
            let button = egui::Button::new(RichText::new(label).font(style::bold(14.)).color(p.bg))
                .fill(p.accent)
                .corner_radius(9)
                .min_size(vec2(144., 40.));
            if ui.add(button).clicked() {
                return Some(file);
            }
        }
        let exit = egui::Button::new(
            RichText::new(lang.t("退出", "Exit"))
                .size(14.)
                .color(p.text),
        )
        .fill(p.surface)
        .stroke(p.border)
        .corner_radius(9)
        .min_size(vec2(90., 40.));
        if ui.add(exit).clicked() {
            ui.ctx().send_viewport_cmd(ViewportCommand::Close);
        }
        None
    })
    .inner
}
