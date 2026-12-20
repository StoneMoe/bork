use super::{display_name, members::avatar, owners, short_id};
use crate::{
    app::App,
    icons::{Icon, accessible},
    style,
};
use bork_engine::{PeerId, RoomSnapshot, Screen};
use eframe::egui::{self, Color32, Rect, Sense, Ui, vec2};

fn shared_screen(room: &RoomSnapshot, owner: PeerId) -> Option<Screen> {
    if owner == room.id {
        room.share.screen
    } else {
        room.members.iter().find(|m| m.id == owner)?.screen
    }
}

impl App {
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
                .and_then(|(id, _)| shared_screen(room, id))
                .map_or(16. / 9., |s| s.format.width as f32 / s.format.height as f32);
            let height = (380. / aspect).min(rect.height() - 132.);
            let size = vec2(height * aspect, height);
            // 初始位置避开右下角的语音按钮。拖动和调整大小交给原生 egui 窗口。
            let default = rect.right_bottom() - size - vec2(24., 104.);
            let panel = egui::Frame::NONE
                .fill(BLACK)
                .corner_radius(VIEWER_RADIUS)
                .stroke(ui.visuals().window_stroke)
                .shadow(ui.visuals().window_shadow);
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
        let (_, rect) = ui.allocate_space(ui.available_size());
        let radius = if full { 0 } else { VIEWER_RADIUS };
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
        let message = if shared_screen(room, owner).is_some_and(|s| s.paused) {
            Some(lang.t(
                "带宽不足，分享将在网络恢复后继续",
                "Sharing paused. It will resume automatically.",
            ))
        } else {
            message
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

    fn fullscreen_button(&mut self, ui: &mut Ui, rect: Rect) -> egui::Response {
        let picture = ui.interact(rect, ui.scope_id().with("picture"), Sense::click());
        let toggle = Rect::from_min_size(rect.right_bottom() - vec2(40., 32.), vec2(24., 24.));
        let button = ui.interact(toggle, ui.scope_id().with("full"), Sense::click());
        if button.clicked() || picture.double_clicked() {
            self.room.fullscreen = !self.room.fullscreen;
        }
        let lang = self.lang();
        let label = if self.room.fullscreen {
            lang.t("退出全屏", "Exit fullscreen")
        } else {
            lang.t("全屏显示", "Fullscreen")
        };
        accessible(ui, &button, label);
        button.on_hover_cursor(egui::CursorIcon::PointingHand)
    }

    fn overlay(&mut self, ui: &mut Ui, room: &RoomSnapshot, owner: PeerId, rect: Rect) {
        let lang = self.lang();
        let shown = display_name(room, owner, lang);
        let button = (owner != room.id).then(|| self.fullscreen_button(ui, rect));
        let sharers = owners(room);
        let width = rect.width() - if button.is_some() { 66. } else { 24. };
        let area = Rect::from_min_size(rect.left_bottom() + vec2(12., -35.), vec2(width, 30.));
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
            || button.as_ref().is_some_and(egui::Response::has_focus)
            || pick.has_focus()
            || popup.is_open();
        let opacity = ui.ctx().animate_bool_with_time(pick.id, visible, 0.14);
        if opacity == 0. {
            return;
        }
        let mut shade = rect;
        shade.min.y = shade.max.y - 55.;
        let shadow = Color32::from_black_alpha(194).gamma_multiply(opacity);
        if !self.room.fullscreen {
            // egui 将圆角半径限制在矩形高度的一半。底边留出完整直径，避免遮罩越过画面。
            let corners = egui::CornerRadius {
                sw: VIEWER_RADIUS,
                se: VIEWER_RADIUS,
                ..Default::default()
            };
            let bottom = shade.bottom() - 2. * f32::from(VIEWER_RADIUS);
            let (top, edge) = shade.split_top_bottom_at_y(bottom);
            ui.painter().rect_filled(edge, corners, shadow);
            shade = top;
        }
        style::fade(ui.painter(), shade, Color32::TRANSPARENT, shadow, true);
        let white = Color32::WHITE.gamma_multiply(opacity);
        if let Some(button) = button {
            if button.hovered() || button.has_focus() {
                ui.painter()
                    .rect_filled(button.rect, 6, Color32::from_black_alpha(158));
            }
            let icon = if self.room.fullscreen {
                Icon::Shrink
            } else {
                Icon::Expand
            };
            icon.paint(ui.painter(), button.rect.center(), 16., white);
        }
        let name = style::truncated(ui, &shown, style::bold(12.), white, area.width() - 18.);
        let at = area.left_center() + vec2(0., -name.size().y / 2.);
        let arrow = area.left_center() + vec2(name.size().x + 12., 0.);
        ui.painter().galley(at, name, white);
        if sharers.len() < 2 {
            return;
        }
        let label = lang.t("选择要观看的屏幕分享者", "Choose a screen");
        accessible(ui, &pick, label);
        let opened = pick.clicked();
        pick.on_hover_cursor(egui::CursorIcon::PointingHand);
        ui.painter().line(
            vec![
                arrow + vec2(-4., -2.),
                arrow + vec2(0., 2.),
                arrow + vec2(4., -2.),
            ],
            (1., white),
        );
        popup
            .align(egui::RectAlign::TOP_START)
            .gap(5.)
            .frame(style::popup_frame(ui.ctx()).inner_margin(5))
            .accessible_name(label)
            .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
            .show(|ui| self.sharer_menu(ui, room, sharers, owner, opened));
    }

    fn sharer_menu(
        &mut self,
        ui: &mut Ui,
        room: &RoomSnapshot,
        sharers: Vec<(PeerId, [u8; 16])>,
        owner: PeerId,
        opened: bool,
    ) {
        let entries: Vec<_> = sharers
            .into_iter()
            .map(|(id, stream)| (id, stream, display_name(room, id, self.lang())))
            .collect();
        ui.set_width(224.);
        ui.spacing_mut().item_spacing.y = 0.;
        egui::ScrollArea::vertical()
            .max_height(6. * ROW_HEIGHT)
            .show(ui, |ui| {
                for &(id, stream, ref name) in &entries {
                    let duplicate = id != room.id
                        && entries
                            .iter()
                            .any(|(other, _, n)| *other != id && n == name);
                    let selected = id == owner;
                    let row = sharer_row(ui, id, name, duplicate, selected);
                    if opened && selected {
                        row.scroll_to_me(Some(egui::Align::Center));
                    }
                    if row.clicked() {
                        ui.close();
                        if !selected {
                            self.room
                                .select(&self.engine, room.id, Some((id, stream)), ui.ctx());
                        }
                    }
                }
            });
    }
}

const VIEWER_RADIUS: u8 = 12;
const BLACK: Color32 = Color32::from_rgb(8, 9, 13);
const ROW_HEIGHT: f32 = 42.;

fn sharer_row(
    ui: &mut Ui,
    id: PeerId,
    name: &str,
    duplicate: bool,
    selected: bool,
) -> egui::Response {
    let p = style::colors(ui);
    let (row, _) = ui.allocate_exact_size(vec2(ui.available_width(), ROW_HEIGHT), Sense::hover());
    let r = ui.interact(row, ui.scope_id().with(id), Sense::click());
    let hover = r.hovered() || r.has_focus();
    if hover || selected {
        let fill = p.accent.gamma_multiply(if hover { 0.14 } else { 0.08 });
        ui.painter().rect_filled(row.shrink(1.), 7, fill);
    }
    avatar(ui, row.left_center() + vec2(22., 0.), name, 14.);
    if selected {
        Icon::Check.paint(
            ui.painter(),
            row.right_center() - vec2(19., 0.),
            16.,
            p.accent,
        );
    }
    let at = row.left_center() + vec2(45., 0.);
    let label = if duplicate {
        let hint = short_id(id);
        ui.painter().text(
            at + vec2(0., 8.),
            egui::Align2::LEFT_CENTER,
            &hint,
            egui::FontId::monospace(10.),
            p.muted,
        );
        format!("{name}, {hint}")
    } else {
        name.to_owned()
    };
    let title = style::truncated(ui, name, style::bold(12.), p.strong, row.width() - 80.);
    let elided = title.elided;
    let center = at - vec2(0., if duplicate { 7. } else { 0. });
    ui.painter()
        .galley(center - vec2(0., title.size().y / 2.), title, p.strong);
    r.widget_info(|| {
        egui::WidgetInfo::selected(egui::Role::RadioButton, ui.is_enabled(), selected, &label)
    });
    let r = r.on_hover_cursor(egui::CursorIcon::PointingHand);
    if elided { r.on_hover_text(name) } else { r }
}
