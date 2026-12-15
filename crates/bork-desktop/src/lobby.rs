use crate::{
    app::App,
    icons::{Icon, accessible},
    style::{self, Text, bold, colors},
};
use bork_engine::{Command, RecentRoom};
use eframe::egui::{
    self, Align, Align2, Color32, FontId, Key, Layout, Rect, RichText, Sense, StrokeKind, TextEdit,
    Ui, UiBuilder, vec2,
};

#[derive(Default, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Page {
    #[default]
    Home,
    Create,
    Join,
}

#[derive(Default)]
pub struct Lobby {
    pub page: Page,
    name: String,
    invite: String,
    focus_input: bool,
    gradient: Option<egui::TextureHandle>,
    focus_button: Option<Page>,
}

impl App {
    pub fn show_lobby(&mut self, ui: &mut Ui, active: bool) {
        let state = self.state.clone();
        let lang = self.lang();
        let action = if self.lobby.page == Page::Home {
            self.lobby.home(ui, lang, &state.recent)
        } else {
            self.lobby.form(ui, lang, active)
        };
        if let Some(command) = action
            && self.execute(command)
            && self.host.engine.snapshot().room.is_some()
        {
            self.lobby = Lobby::default();
        }
    }
}

impl Lobby {
    pub fn open(&mut self, page: Page) {
        self.page = page;
        self.focus_input = true;
    }

    fn home(&mut self, ui: &mut Ui, lang: Text, history: &[RecentRoom]) -> Option<Command> {
        let p = colors(ui);
        let mut tags = Vec::with_capacity(history.len());
        let mut cursor = egui::Vec2::ZERO;
        for room in history {
            let name = style::truncated(ui, &room.name, bold(11.), p.muted, 113.);
            let width = name.size().x + 66.;
            if cursor.x + width > 418. {
                cursor = vec2(0., cursor.y + 41.);
            }
            tags.push((room, name, cursor, width));
            cursor.x += width + 8.;
        }
        let height = if tags.is_empty() {
            118.
        } else {
            214. + cursor.y
        };
        let bounds = Rect::from_center_size(ui.max_rect().center(), vec2(418., height));
        let mut panel = ui.new_child(
            UiBuilder::new()
                .max_rect(bounds)
                .layout(Layout::top_down(Align::Min)),
        );
        panel.spacing_mut().item_spacing.y = 10.;
        let gradient = self
            .gradient
            .get_or_insert_with(|| {
                ui.ctx().load_texture(
                    "entry-gradient",
                    egui::ColorImage::new(
                        [2, 1],
                        vec![Color32::from_white_alpha(36), Color32::from_white_alpha(17)],
                    ),
                    egui::TextureOptions::LINEAR,
                )
            })
            .id();
        for (page, icon, label) in [
            (Page::Create, Icon::Add, lang.t("创建房间", "Create room")),
            (Page::Join, Icon::Join, lang.t("加入房间", "Join room")),
        ] {
            let button = entry(
                &mut panel,
                icon,
                label,
                (page == Page::Create).then_some(gradient),
            );
            if self.focus_button == Some(page) {
                button.request_focus();
                self.focus_button = None;
            }
            if button.clicked() {
                self.open(page);
            }
        }
        if tags.is_empty() {
            return None;
        }
        ui.painter().hline(
            bounds.x_range(),
            bounds.top() + 140.5,
            p.hairline(p.contrast.gamma_multiply(0.07)),
        );
        let title = RichText::new(lang.t("最近房间", "Recent rooms"))
            .font(bold(10.))
            .extra_letter_spacing(0.8)
            .color(p.faint);
        let label = Rect::from_min_size(bounds.min + vec2(0., 158.), vec2(418., 12.));
        ui.new_child(
            UiBuilder::new()
                .max_rect(label)
                .layout(Layout::left_to_right(Align::Center)),
        )
        .add(egui::Label::new(title).selectable(false));
        for (room, name, offset, width) in tags {
            let rect = Rect::from_min_size(bounds.min + vec2(0., 181.) + offset, vec2(width, 33.));
            if let Some(action) = recent(ui, room, lang, rect, name) {
                return Some(action);
            }
        }
        None
    }

    fn form(&mut self, ui: &mut Ui, lang: Text, active: bool) -> Option<Command> {
        let create = self.page == Page::Create;
        let p = colors(ui);
        let size = ui.max_rect().size();
        let width = (size.x - (ui.ctx().viewport_rect().width() * 0.18).clamp(88., 280.)).min(700.);
        let bounds = Rect::from_center_size(
            ui.max_rect().center(),
            vec2(width, if create { 112. } else { 168. }),
        );
        let mut header = ui.new_child(
            UiBuilder::new()
                .max_rect(Rect::from_min_size(bounds.min, vec2(width, 34.)))
                .layout(Layout::left_to_right(Align::Center)),
        );
        header.spacing_mut().item_spacing.x = 10.;
        let back = Icon::Back.sized(&mut header, lang.t("返回", "Back"), p.muted, 34., 16.);
        let title = if create {
            lang.t("创建房间", "Create room")
        } else {
            lang.t("加入房间", "Join room")
        };
        header.label(RichText::new(title).font(bold(19.)).color(p.strong));
        if back.clicked() || (active && ui.input(|i| i.key_pressed(Key::Escape))) {
            self.focus_button = Some(self.page);
            self.page = Page::Home;
            return None;
        }
        let origin = bounds.center_top() + vec2(-280., 58.);
        let label = lang.t("进入", "Enter");
        let submit_width = measure(ui, label, 12., 0.6) + 35.;
        let input = Rect::from_min_size(
            origin,
            vec2(560. - submit_width - 12., if create { 54. } else { 88. }),
        );
        let response = self.input(ui, lang, input);
        if !create {
            let start = input.left_bottom() + vec2(12., 15.);
            let prefix = ui.painter().text(
                start,
                Align2::LEFT_CENTER,
                lang.t("链接格式：", "Link format: "),
                FontId::proportional(10.),
                p.faint,
            );
            ui.painter().text(
                prefix.right_center(),
                Align2::LEFT_CENTER,
                "bork://join/…",
                FontId::monospace(10.),
                p.soft,
            );
        }
        let at = if create {
            input.center().y
        } else {
            input.bottom() - 21.
        };
        let area = Rect::from_center_size(
            egui::pos2(input.right() + 12. + submit_width / 2., at),
            vec2(submit_width, 42.),
        );
        let enter =
            active && create && response.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
        if !submit(ui, area, label, title).clicked() && !enter {
            return None;
        }
        if create {
            Some(Command::Create(self.name.trim().into()))
        } else {
            Some(Command::Join(self.invite.clone()))
        }
    }

    fn input(&mut self, ui: &mut Ui, lang: Text, rect: Rect) -> egui::Response {
        let p = colors(ui);
        let create = self.page == Page::Create;
        let id = ui.scope_id().with(if create { "name" } else { "invite" });
        if std::mem::take(&mut self.focus_input) {
            ui.memory_mut(|m| m.request_focus(id));
        }
        let focused = ui.memory(|m| m.has_focus(id));
        if focused {
            style::fade(
                ui.painter(),
                rect,
                Color32::TRANSPARENT,
                p.accent.gamma_multiply(0.035),
                true,
            );
        }
        let (edit, hint) = if create {
            (
                TextEdit::singleline(&mut self.name).align(Align2::LEFT_CENTER),
                lang.t("输入房间名称", "Enter a room name"),
            )
        } else {
            (
                TextEdit::multiline(&mut self.invite)
                    .desired_rows(2)
                    .char_limit(512),
                lang.t(
                    "粘贴房间成员发送的邀请链接",
                    "Paste the invite link from a room member",
                ),
            )
        };
        let font = FontId::proportional(15.);
        let edit = edit
            .id(id)
            .hint_text(RichText::new(hint).font(font.clone()).color(p.faint))
            .frame(egui::Frame::NONE.inner_margin(egui::Margin::symmetric(12, 14)))
            .font(font)
            .min_size(rect.size())
            .desired_width(rect.width());
        let r = ui.place(rect, edit);
        let alpha = if focused {
            0.72
        } else if r.hovered() {
            0.38
        } else {
            0.2
        };
        ui.painter().hline(
            rect.x_range(),
            rect.bottom() - 0.5,
            p.hairline(p.accent.gamma_multiply(alpha)),
        );
        r
    }
}

fn measure(ui: &Ui, label: &str, size: f32, spacing: f32) -> f32 {
    ui.painter()
        .layout_no_wrap(label.to_string(), bold(size), Color32::WHITE)
        .size()
        .x
        + label.chars().count() as f32 * spacing
}

fn submit(ui: &mut Ui, rect: Rect, label: &str, title: &str) -> egui::Response {
    let p = colors(ui);
    let r = ui.interact(rect, ui.scope_id().with("enter"), Sense::click());
    accessible(ui, &r, title);
    let over = r.hovered() || r.has_focus();
    let color = if over { p.strong } else { p.emphasized };
    let text = RichText::new(label)
        .font(bold(12.))
        .extra_letter_spacing(0.6)
        .color(color);
    let mut line = ui.new_child(
        UiBuilder::new()
            .max_rect(rect)
            .layout(Layout::left_to_right(Align::Center)),
    );
    line.add_space(8.);
    line.add(egui::Label::new(text).selectable(false).extend());
    let dx = ui.ctx().animate_bool(r.id, over) * 2.;
    Icon::Forward.paint(
        ui.painter(),
        rect.right_center() + vec2(dx - 11., 0.),
        14.,
        color,
    );
    r.on_hover_cursor(egui::CursorIcon::PointingHand)
}

fn entry(
    ui: &mut Ui,
    icon: Icon,
    label: &str,
    gradient: Option<egui::TextureId>,
) -> egui::Response {
    let primary = gradient.is_some();
    let p = colors(ui);
    let (rect, r) = ui.allocate_exact_size(vec2(ui.available_width(), 54.), Sense::click());
    accessible(ui, &r, label);
    let over = r.hovered() || r.has_focus();
    let t = ui.ctx().animate_bool(r.id, over);
    let rect = rect.translate(vec2(
        0.,
        if r.is_pointer_button_down_on() {
            1.
        } else {
            0.
        },
    ));
    if let Some(texture) = gradient {
        let shadow = egui::epaint::Shadow {
            offset: [0, 7],
            blur: 24,
            spread: 0,
            color: p.shadow.gamma_multiply(0.1),
        };
        // 半透明按钮只在轮廓外投影，避免阴影把渐变底色染灰。
        let (above, rest) = rect.expand(28.).split_top_bottom_at_y(rect.top());
        let (band, below) = rest.split_top_bottom_at_y(rect.bottom());
        let (left, rest) = band.split_left_right_at_x(rect.left());
        let (_, right) = rest.split_left_right_at_x(rect.right());
        for clip in [above, below, left, right] {
            ui.painter()
                .with_clip_rect(clip)
                .add(shadow.as_shape(rect, 10));
        }
        let uv = Rect::from_min_max(egui::pos2(0.25, 0.), egui::pos2(0.75, 1.));
        ui.painter()
            .add(egui::epaint::RectShape::filled(rect, 10, p.accent).with_texture(texture, uv));
    }
    let opacity = if primary { 0.1 * t } else { 0.045 + 0.055 * t };
    let border = if primary {
        0.26 + 0.10 * t
    } else {
        0.14 + 0.22 * t
    };
    ui.painter().rect(
        rect,
        10,
        p.accent.gamma_multiply(opacity),
        p.hairline(p.accent.gamma_multiply(border)),
        StrokeKind::Inside,
    );
    icon.paint(
        ui.painter(),
        rect.left_center() + vec2(25., 0.),
        18.,
        p.soft,
    );
    let color = if primary || over { p.strong } else { p.text };
    let mut text = ui.new_child(
        UiBuilder::new()
            .max_rect(rect)
            .layout(Layout::left_to_right(Align::Center)),
    );
    text.add_space(47.);
    text.add(
        egui::Label::new(
            RichText::new(label)
                .color(color)
                .font(bold(13.))
                .extra_letter_spacing(0.45),
        )
        .selectable(false),
    );
    Icon::Forward.paint(
        ui.painter(),
        rect.right_center() - vec2(23., 0.),
        14.,
        p.subtle,
    );
    r.on_hover_cursor(egui::CursorIcon::PointingHand)
}

fn recent(
    ui: &mut Ui,
    room: &RecentRoom,
    lang: Text,
    rect: Rect,
    name: std::sync::Arc<egui::Galley>,
) -> Option<Command> {
    let p = colors(ui);
    let (area, close) = rect.split_left_right_at_x(rect.right() - 28.);
    let id = ui.scope_id().with(room.id);
    let join = ui.interact(area, id.with("join"), Sense::click());
    let remove = ui.interact(close, id.with("forget"), Sense::click());
    let forget = lang.t("移除记录", "Remove from history");
    accessible(ui, &join, &room.name);
    accessible(ui, &remove, &format!("{} {}", forget, room.name));
    let highlight = join.hovered() || join.has_focus();
    let dismiss = remove.hovered() || remove.has_focus();
    let t = ui.ctx().animate_bool(id, highlight || dismiss);
    ui.painter().rect(
        rect,
        17,
        p.accent.gamma_multiply(0.045 + t * 0.04),
        p.hairline(p.accent.gamma_multiply(0.14 + t * 0.16)),
        StrokeKind::Inside,
    );
    Icon::History.paint(
        ui.painter(),
        rect.left_center() + vec2(19., 0.),
        14.,
        p.soft,
    );
    let origin = rect.left_center() + vec2(33., -name.size().y / 2.);
    ui.painter().galley_with_override_text_color(
        origin,
        name,
        if highlight { p.strong } else { p.muted },
    );
    let center = close.center() - vec2(2., 0.);
    if dismiss {
        ui.painter()
            .circle_filled(center, 12., p.danger.gamma_multiply(0.10));
    }
    Icon::Close.paint(
        ui.painter(),
        center,
        10.,
        if dismiss {
            p.danger
        } else {
            p.faint.gamma_multiply(0.55 + t * 0.3)
        },
    );
    let pointer = egui::CursorIcon::PointingHand;
    if join
        .on_hover_cursor(pointer)
        .on_hover_text(&room.name)
        .clicked()
    {
        return Some(Command::Rejoin(room.id));
    }
    remove
        .on_hover_cursor(pointer)
        .on_hover_text(forget)
        .clicked()
        .then_some(Command::ForgetRoom(room.id))
}
