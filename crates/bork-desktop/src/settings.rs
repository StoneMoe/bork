mod diagnostics;
mod widgets;
use crate::{
    app::App,
    icons::Icon,
    style::{bold, colors, pixel_stroke},
};
use bork_engine::{Command, DeviceList, Language, Preferences, Snapshot};
use eframe::egui::{self, Align2, Context, Key, Sense, StrokeKind, Ui, vec2};
use std::{
    path::Path,
    sync::mpsc,
    time::{Duration, Instant},
};
use widgets::{device, key_button, select, themes, toggle};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tab {
    Audio,
    Preferences,
    Diagnostics,
}

pub struct Settings {
    tab: Tab,
    focus_tab: bool,
    show_tab_focus: bool,
    nickname: String,
    devices: DeviceList,
    scan: Option<mpsc::Receiver<Result<DeviceList, String>>>,
    next_scan: Option<Instant>,
    capturing: bool,
    report: bork_engine::Diagnostics,
    refreshed: Option<Instant>,
    copied: Option<Instant>,
}

impl Settings {
    pub fn new(state: &Snapshot) -> Self {
        Self {
            tab: Tab::Audio,
            focus_tab: true,
            show_tab_focus: false,
            nickname: state.local.nickname().into(),
            devices: state.audio.devices.clone(),
            scan: None,
            next_scan: None,
            capturing: false,
            report: Default::default(),
            refreshed: None,
            copied: None,
        }
    }

    #[cfg(feature = "screenshots")]
    pub fn preview(&mut self, scene: &str) {
        if scene.contains("prefs") {
            self.tab = Tab::Preferences;
        }
        if scene.contains("diag") {
            self.tab = Tab::Diagnostics;
        }
    }

    pub fn show(&mut self, ctx: &Context, app: &mut App) -> bool {
        let state = app.state.clone();
        let mut prefs = state.preferences.clone();
        if self.capturing {
            self.capture_key(ctx, &mut prefs);
        }
        let style = ctx.global_style();
        let p = crate::style::palette(&style.visuals);
        let frame = egui::Frame::window(&style)
            .inner_margin(0)
            .corner_radius(12)
            .fill(p.bg);
        let bounds = ctx.content_rect().shrink(32.);
        let width = bounds.width().min(500.);
        let height = bounds.height().min(536.);
        let id = egui::Id::unique("settings");
        let modal = egui::Modal::new(id)
            .area(egui::Modal::default_area(id).default_size(vec2(width, height)))
            .frame(frame)
            .backdrop_color(p.shadow.gamma_multiply(0.56))
            .show(ctx, |ui| {
                ui.set_width(width);
                ui.set_height(height);
                ui.spacing_mut().item_spacing.y = 0.;
                self.tabs(ui, app);
                egui::ScrollArea::vertical()
                    .id_salt(("settings", self.tab as u8))
                    .max_height(height - 45.)
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        egui::Frame::NONE.inner_margin(24).show(ui, |ui| {
                            ui.set_width(width - 56.);
                            ui.spacing_mut().item_spacing.y = 0.;
                            match self.tab {
                                Tab::Audio => self.audio(ui, app, &mut prefs),
                                Tab::Preferences => self.preferences(ui, app, &mut prefs),
                                Tab::Diagnostics => self.diagnostics(ui, app),
                            }
                        });
                    });
            });
        if prefs != state.preferences {
            app.execute(Command::SetPreferences(prefs));
        }
        let close = modal.should_close();
        if close {
            self.save_name(app);
        }
        close
    }

    fn tabs(&mut self, ui: &mut Ui, app: &mut App) {
        let lang = app.lang();
        let labels = [
            (Tab::Audio, lang.t("语音", "Voice")),
            (Tab::Preferences, lang.t("偏好", "Preferences")),
            (Tab::Diagnostics, lang.t("诊断", "Diagnostics")),
        ];
        let p = colors(ui);
        let width = (ui.available_width() - 46.) / 3.;
        let mut next = None;
        let focus = std::mem::take(&mut self.focus_tab);
        // 鼠标点击后仍接收方向键，焦点框只在键盘导航时显示。
        self.show_tab_focus = ui.input(|input| {
            use Key::*;
            let navigation = [
                Tab, Enter, Space, ArrowLeft, ArrowRight, ArrowUp, ArrowDown, Home, End,
            ];
            !input.pointer.any_pressed()
                && (self.show_tab_focus || navigation.into_iter().any(|key| input.key_pressed(key)))
        });
        let bar = ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 0.;
            for (i, (tab, label)) in labels.iter().enumerate() {
                let selected = self.tab == *tab;
                let (rect, r) = ui.allocate_exact_size(vec2(width, 44.), Sense::click());
                let r = r.on_hover_cursor(egui::CursorIcon::PointingHand);
                r.widget_info(|| {
                    egui::WidgetInfo::selected(egui::Role::Tab, true, selected, *label)
                });
                if focus && selected {
                    r.request_focus();
                }
                if selected {
                    ui.painter()
                        .rect_filled(rect, 8, p.accent.gamma_multiply(0.035));
                    ui.painter().hline(
                        rect.x_range(),
                        rect.bottom() - 1.,
                        pixel_stroke(ui.painter(), 2., p.accent),
                    );
                }
                let ink = if r.hovered() || selected {
                    p.strong
                } else {
                    p.faint
                };
                ui.painter()
                    .text(rect.center(), Align2::CENTER_CENTER, *label, bold(11.), ink);
                if r.clicked() {
                    next = Some(*tab);
                }
                if r.has_focus() {
                    if let Some(index) = tab_key(ui, i) {
                        next = Some(labels[index].0);
                    }
                    if self.show_tab_focus {
                        ui.painter().rect_stroke(
                            rect.shrink(2.),
                            6,
                            pixel_stroke(ui.painter(), 1.5, p.emphasized),
                            StrokeKind::Inside,
                        );
                    }
                }
            }
            ui.add_space(4.);
            if Icon::Close
                .sized(ui, lang.t("关闭设置", "Close settings"), p.muted, 36., 19.)
                .clicked()
            {
                ui.close();
            }
        });
        let rect = bar.response.rect;
        ui.painter()
            .hline(rect.x_range(), rect.bottom() + 0.5, p.border);
        ui.add_space(1.);
        if let Some(tab) = next {
            if tab != self.tab {
                self.save_name(app);
                self.tab = tab;
                self.capturing = false;
            }
            self.focus_tab = true;
            ui.ctx().request_repaint();
        }
    }

    fn refresh_devices(&mut self, ctx: &Context) -> bool {
        if let Some(scan) = &self.scan {
            let Ok(result) = scan.try_recv() else {
                return false;
            };
            self.scan = None;
            let interval = Duration::from_secs(2);
            self.next_scan = Some(Instant::now() + interval);
            ctx.request_repaint_after(interval);
            return result.is_ok_and(|devices| self.replace_devices(devices));
        }
        if let Some(delay) = self
            .next_scan
            .and_then(|t| t.checked_duration_since(Instant::now()))
        {
            ctx.request_repaint_after(delay);
            return false;
        }

        // 驱动枚举可能阻塞。只在语音页可见时发起查询，关闭弹窗即丢弃晚到的结果。
        let (tx, rx) = mpsc::channel();
        self.scan = Some(rx);
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            if tx.send(bork_engine::audio_devices()).is_ok() {
                ctx.request_repaint();
            }
        });
        false
    }

    fn replace_devices(&mut self, devices: DeviceList) -> bool {
        let added = devices
            .inputs
            .iter()
            .any(|d| !self.devices.inputs.contains(d));
        self.devices = devices;
        added
    }

    fn audio(&mut self, ui: &mut Ui, app: &mut App, prefs: &mut Preferences) {
        let lang = app.lang();
        let state = app.state.clone();
        let mut audio = state.settings.clone();
        if self.refresh_devices(ui.ctx())
            && state.audio.running
            && !state.audio.capture
            && audio.allow_capture
        {
            // 仅播放模式下新接入了麦克风。重开双工设备，保留用户的静音状态。
            app.execute(Command::AudioSession {
                active: !audio.suspended,
                capture_allowed: audio.allow_capture,
            });
        }
        device(
            ui,
            Icon::Speaker,
            lang.t("扬声器", "Speaker"),
            &self.devices.outputs,
            &mut audio.output,
            lang,
        );
        device(
            ui,
            Icon::Mic,
            lang.t("麦克风", "Microphone"),
            &self.devices.inputs,
            &mut audio.input,
            lang,
        );
        if self.next_scan.is_some()
            && (self.devices.inputs.is_empty() || self.devices.outputs.is_empty())
        {
            ui.add_space(7.);
            ui.horizontal(|ui| {
                ui.add_space(30.);
                ui.weak(lang.t(
                    "没有可用的麦克风或扬声器。",
                    "No microphone or speaker is available.",
                ));
            });
        }
        ui.add_space(18.);
        toggle(
            ui,
            lang.t("按键说话", "Push to talk"),
            lang.t(
                "按下指定的快捷键才启用麦克风",
                "Use the microphone only while holding the shortcut",
            ),
            &mut prefs.ptt,
            true,
        );
        if prefs.ptt {
            key_button(ui, key_label(&prefs.ptt_key), &mut self.capturing, lang);
        } else {
            self.capturing = false;
        }
        toggle(
            ui,
            lang.t("回声消除", "Echo cancellation"),
            lang.t(
                "减少扬声器声音被麦克风再次收录的可能性",
                "Reduce speaker audio picked up by the microphone",
            ),
            &mut audio.echo,
            false,
        );
        toggle(
            ui,
            lang.t("智能降噪", "Noise suppression"),
            lang.t(
                "抑制键盘、风扇等常见背景噪声",
                "Suppress keyboard, fan and other background noise",
            ),
            &mut audio.noise,
            false,
        );
        toggle(
            ui,
            lang.t("响度平衡", "Volume normalization"),
            lang.t(
                "自动平衡不同成员的音量大小",
                "Balance the volume of different members",
            ),
            &mut audio.normalize,
            false,
        );
        if audio != state.settings {
            app.execute(Command::SetAudio(audio));
        }
    }

    fn capture_key(&mut self, ctx: &Context, prefs: &mut Preferences) {
        let key = ctx.input(|i| {
            i.events.iter().find_map(|e| match e {
                egui::Event::Key {
                    key,
                    physical_key,
                    pressed: true,
                    repeat: false,
                    ..
                } => Some(physical_key.unwrap_or(*key)),
                _ => None,
            })
        });
        let Some(key) = key else { return };
        if key == Key::Escape {
            ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, Key::Escape));
        } else if let Some(code) = key_code(key) {
            prefs.ptt_key = code;
        } else {
            return;
        }
        self.capturing = false;
    }

    fn save_name(&mut self, app: &mut App) {
        if self.nickname.trim() != app.state.local.nickname() {
            app.execute(Command::SetNickname(self.nickname.clone()));
        }
        self.nickname = self.nickname.trim().into();
    }

    fn preferences(&mut self, ui: &mut Ui, app: &mut App, prefs: &mut Preferences) {
        let lang = app.lang();
        let p = colors(ui);
        ui.colored_label(p.muted, lang.t("昵称", "Nickname"));
        ui.add_space(8.);
        let field = ui.add(
            egui::TextEdit::singleline(&mut self.nickname)
                .char_limit(32)
                .desired_width(f32::INFINITY)
                .min_size(vec2(0., 38.))
                .align(Align2::LEFT_CENTER)
                .margin(egui::Margin::symmetric(10, 4))
                .font(egui::FontId::proportional(12.))
                .hint_text(lang.t("未设置", "Not set")),
        );
        if field.lost_focus() {
            self.save_name(app);
        }
        ui.add_space(18.);
        ui.colored_label(p.muted, lang.t("界面主题", "Theme"));
        ui.add_space(7.);
        themes(ui, &mut prefs.theme, lang);
        ui.add_space(14.);
        let label = lang.t("界面语言", "Language");
        ui.colored_label(p.muted, label);
        ui.add_space(7.);
        select(
            ui,
            label,
            &mut prefs.language,
            &[
                (Language::System, lang.t("自动", "Automatic")),
                (Language::Chinese, "简体中文"),
                (Language::English, "English"),
            ],
        );
    }
}

fn tab_key(ui: &Ui, i: usize) -> Option<usize> {
    ui.input_mut(|input| {
        [
            (Key::ArrowLeft, (i + 2) % 3),
            (Key::ArrowRight, (i + 1) % 3),
            (Key::Home, 0),
            (Key::End, 2),
        ]
        .into_iter()
        .find_map(|(key, to)| input.consume_key(egui::Modifiers::NONE, key).then_some(to))
    })
}

fn open_folder(path: &Path) -> std::io::Result<()> {
    let program = if cfg!(windows) {
        "explorer.exe"
    } else if cfg!(target_os = "macos") {
        "open"
    } else {
        "xdg-open"
    };
    std::process::Command::new(program)
        .arg(path)
        .spawn()
        .map(|_| ())
}

pub fn key_label(code: &str) -> &str {
    match code {
        "Backquote" => "\u{60}",
        "BracketLeft" => "[",
        "BracketRight" => "]",
        other => other
            .strip_prefix("Key")
            .or_else(|| other.strip_prefix("Digit"))
            .unwrap_or(other),
    }
}

fn key_code(key: Key) -> Option<String> {
    let name = key.name();
    if name.len() == 1 && name.as_bytes()[0].is_ascii_uppercase() {
        return Some(format!("Key{name}"));
    }
    if name.len() == 1 && name.as_bytes()[0].is_ascii_digit() {
        return Some(format!("Digit{name}"));
    }
    let code = match key {
        Key::Backtick => "Backquote",
        Key::OpenBracket => "BracketLeft",
        Key::CloseBracket => "BracketRight",
        Key::Equals => "Equal",
        Key::Space
        | Key::Tab
        | Key::Enter
        | Key::Backspace
        | Key::Delete
        | Key::Insert
        | Key::Home
        | Key::End
        | Key::PageUp
        | Key::PageDown
        | Key::ArrowUp
        | Key::ArrowDown
        | Key::ArrowLeft
        | Key::ArrowRight
        | Key::Minus
        | Key::Backslash
        | Key::Slash
        | Key::Semicolon
        | Key::Quote
        | Key::Comma
        | Key::Period => name,
        _ if name.starts_with('F') && name[1..].parse::<u8>().is_ok_and(|n| n <= 12) => name,
        _ => return None,
    };
    Some(code.into())
}
