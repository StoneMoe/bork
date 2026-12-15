use super::{card, display_name, owners};
use crate::{
    app::App,
    icons::{Icon, accessible},
    style::{self, Text, colors},
};
use bork_engine::{Command, RoomSnapshot, ScreenSource, SourceKind};
use eframe::egui::{self, Color32, Context, Rect, Sense, Ui, vec2};

impl App {
    pub(super) fn source_picker(&mut self, ctx: &Context) {
        let Some(sources) = self.room.sources.take() else {
            return;
        };
        let lang = self.lang();
        let modal = egui::Modal::new(egui::Id::unique("share-source")).frame(card::frame(ctx))
            .show(ctx, |ui| {
                ui.set_width(card::width(ctx));
                card::header(ui, lang, lang.t("选择分享内容","Choose what to share"),
                    lang.t("选择显示器或窗口。系统支持时，同时共享 Bork 之外的系统声音。",
                        "Choose a display or window. When supported, include system audio except Bork."));
                let height = (ctx.content_rect().height() - 148.).min(430.);
                egui::ScrollArea::vertical().max_height(height).show(ui, |ui| {
                    egui::Frame::NONE.inner_margin(16).show(ui, |ui| {
                        if sources.is_empty() {
                            ui.weak(lang.t("没有可共享的画面", "No screens available"));
                        }
                        let selected = source_group(ui, &sources, SourceKind::Monitor, lang)
                            .or_else(|| source_group(ui, &sources, SourceKind::Window, lang));
                        if let Some(source) = selected && self.execute(Command::StartScreen {source, system_audio:true}) {
                            ui.close();
                        }
                    });
                });
            });
        if !modal.should_close() {
            self.room.sources = Some(sources);
        }
    }

    pub(super) fn viewer(&mut self, ui: &mut Ui, frame: &eframe::Frame, room: &RoomSnapshot) {
        if self.room.fullscreen {
            if ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape)) {
                self.room.fullscreen = false;
            }
            self.picture(ui, frame, room);
        } else {
            let rect = ui.ctx().content_rect();
            let aspect = self
                .room
                .selected
                .and_then(|(id, _)| {
                    if id == room.id {
                        room.share.screen
                    } else {
                        room.members.iter().find(|m| m.id == id)?.screen
                    }
                })
                .map_or(16. / 9., |s| s.format.width as f32 / s.format.height as f32);
            let height = (380. / aspect).min(rect.height() - 132.);
            let size = vec2(height * aspect, height);
            // 初始位置避开右下角的语音按钮。拖动和调整大小交给原生 egui 窗口。
            let default = rect.right_bottom() - size - vec2(24., 104.);
            let panel =
                egui::Frame::NONE
                    .fill(BLACK)
                    .corner_radius(12)
                    .shadow(egui::epaint::Shadow {
                        offset: [0, 10],
                        blur: 28,
                        spread: 0,
                        color: Color32::from_black_alpha(71),
                    });
            egui::Window::new(self.lang().t("共享画面", "Screen share"))
                .id(egui::Id::unique("screen-viewer"))
                .frame(panel)
                .title_bar(false)
                .collapsible(false)
                .default_pos(default)
                .default_size(size)
                .min_size([220., 124.])
                .max_size(rect.size() - vec2(16., 16.))
                .resizable(true)
                .show(ui.ctx(), |ui| self.picture(ui, frame, room));
        }
    }

    fn picture(&mut self, ui: &mut Ui, frame: &eframe::Frame, room: &RoomSnapshot) {
        let Some((owner, _)) = self.room.selected else {
            return;
        };
        let lang = self.lang();
        let full = self.room.fullscreen;
        let (rect, r) = ui.allocate_exact_size(ui.available_size(), Sense::click());
        if r.double_clicked() {
            self.room.fullscreen = !full;
        }
        let radius = if full { 0 } else { 12 };
        ui.painter().rect_filled(rect, radius, BLACK);
        let output = match (&mut self.room.player, frame.wgpu_render_state()) {
            (Some(player), Some(render)) => player.update(render),
            _ => Err(()),
        };
        let message = match output {
            Ok(Some(surface)) => {
                surface.paint(ui, rect, radius);
                #[cfg(feature = "screenshots")]
                self.preview.video_ready();
                room.members
                    .iter()
                    .any(|m| m.id == owner && m.rtt.is_none())
                    .then(|| lang.t("画面中断，正在恢复…", "Video interrupted. Reconnecting…"))
            }
            Ok(None) if owner == room.id => {
                Some(lang.t("正在准备本机预览…", "Preparing a local preview…"))
            }
            Ok(None) => Some(lang.t("正在接收画面…", "Waiting for video…")),
            Err(()) => Some(lang.t(
                "无法解码画面，语音通话仍可用",
                "Cannot decode video. Voice remains connected.",
            )),
        };
        if let Some(text) = message {
            let note = style::truncated(
                ui,
                text,
                egui::FontId::proportional(12.),
                Color32::WHITE,
                rect.width() - 20.,
            );
            let area = Rect::from_center_size(rect.center(), note.size());
            ui.painter()
                .rect_filled(area.expand(7.), 6, Color32::from_black_alpha(158));
            ui.painter().galley(area.min, note, Color32::WHITE);
        }
        self.overlay(ui, room, owner, rect);
    }

    fn overlay(
        &mut self,
        ui: &mut Ui,
        room: &RoomSnapshot,
        owner: bork_engine::PeerId,
        rect: Rect,
    ) {
        let lang = self.lang();
        let shown = display_name(room, owner, lang);
        let full = self.room.fullscreen;
        let toggle = Rect::from_min_size(rect.right_bottom() - vec2(40., 32.), vec2(24., 24.));
        let button = ui.interact(toggle, ui.scope_id().with("full"), Sense::click());
        let (icon, label) = if full {
            (Icon::Shrink, lang.t("退出全屏", "Exit fullscreen"))
        } else {
            (Icon::Expand, lang.t("全屏显示", "Fullscreen"))
        };
        accessible(ui, &button, label);
        let button = button.on_hover_cursor(egui::CursorIcon::PointingHand);
        if button.clicked() {
            self.room.fullscreen = !full;
        }
        let sharers = owners(room);
        let area = Rect::from_min_size(
            rect.left_bottom() + vec2(12., -35.),
            vec2(rect.width() - 66., 30.),
        );
        let pick = ui.interact(
            area,
            ui.scope_id().with("sharer"),
            if sharers.len() > 1 {
                Sense::click()
            } else {
                Sense::hover()
            },
        );
        let popup = egui::Popup::from_toggle_button_response(&pick);
        let visible = ui.rect_contains_pointer(rect)
            || button.has_focus()
            || pick.has_focus()
            || popup.is_open();
        let opacity = ui.ctx().animate_bool_with_time(button.id, visible, 0.14);
        if opacity == 0. {
            return;
        }
        let mut shade = rect;
        shade.min.y = shade.max.y - 55.;
        style::fade(
            ui.painter(),
            shade,
            Color32::TRANSPARENT,
            Color32::from_black_alpha(194).gamma_multiply(opacity),
            true,
        );
        let white = Color32::WHITE.gamma_multiply(opacity);
        if button.hovered() || button.has_focus() {
            ui.painter()
                .rect_filled(toggle, 6, Color32::from_black_alpha(158));
        }
        icon.paint(ui.painter(), toggle.center(), 16., white);
        let name = style::truncated(ui, &shown, style::bold(12.), white, area.width() - 18.);
        let at = area.left_center() + vec2(0., -name.size().y / 2.);
        let arrow = area.left_center() + vec2(name.size().x + 12., 0.);
        ui.painter().galley(at, name, white);
        if sharers.len() < 2 {
            return;
        }
        accessible(
            ui,
            &pick,
            lang.t("选择要观看的屏幕分享者", "Choose a screen"),
        );
        pick.on_hover_cursor(egui::CursorIcon::PointingHand);
        ui.painter().line(
            vec![
                arrow + vec2(-4., -2.),
                arrow + vec2(0., 2.),
                arrow + vec2(4., -2.),
            ],
            (1., white),
        );
        popup.align(egui::RectAlign::TOP_START).show(|ui| {
            for (peer, stream) in sharers {
                if ui
                    .selectable_label(peer == owner, display_name(room, peer, lang))
                    .clicked()
                    && peer != owner
                {
                    self.room
                        .select(&self.host.engine, Some((peer, stream)), ui.ctx());
                    ui.close();
                }
            }
        });
    }
}

const BLACK: Color32 = Color32::from_rgb(8, 9, 13);

fn source_group(
    ui: &mut Ui,
    sources: &[ScreenSource],
    kind: SourceKind,
    lang: Text,
) -> Option<ScreenSource> {
    let title = match kind {
        SourceKind::Monitor => lang.t("显示器", "Displays"),
        SourceKind::Window => lang.t("窗口", "Windows"),
    };
    let mut entries = sources.iter().filter(|src| src.kind == kind).peekable();
    entries.peek()?;
    ui.label(
        egui::RichText::new(title)
            .font(style::bold(10.))
            .color(colors(ui).faint),
    );
    ui.add_space(7.);
    for source in entries {
        let name = if source.primary {
            format!("{}{}", source.name, lang.t("（主显示器）", " (Primary)"))
        } else {
            source.name.clone()
        };
        let size = format!("{} × {}", source.width, source.height);
        if card::choice(ui, ui.available_width(), &name, None, &size).clicked() {
            return Some(source.clone());
        }
        ui.add_space(6.);
    }
    ui.add_space(10.);
    None
}
