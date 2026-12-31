use crate::{
    icons::Icon,
    lobby::Lobby,
    room::{RoomUi, RoomView, SIDEBAR_WIDTH},
    settings::Settings,
    style::{self, Text, colors},
    update::Updates,
};
use bork_engine::{Command, Engine, Error, Event, Locale, RoomError, Snapshot, Subscription};
use eframe::egui::{
    self, Align, Context, Layout, Rect, RichText, Ui, UiBuilder, ViewportCommand, vec2,
};
use std::sync::Arc;

#[cfg(test)]
mod interaction_test;
mod invite;
#[cfg(feature = "screenshots")]
mod preview;
mod warnings;
use warnings::Warning;

pub struct App {
    pub engine: Engine,
    subscription: Subscription,
    pub state: Arc<Snapshot>,
    pub lobby: Lobby,
    pub room: RoomUi,
    pub updates: Updates,
    settings: Option<Settings>,
    focused: bool,
    native_fullscreen: bool,
    invite: Option<invite::InviteDialog>,
    notices: Vec<Warning>,
    dismissed: Vec<Warning>,
    #[cfg(feature = "screenshots")]
    pub(crate) preview: preview::Preview,
}

impl App {
    pub fn new(cc: &eframe::CreationContext<'_>, engine: Engine) -> Self {
        let ctx = cc.egui_ctx.clone();
        if let Some(render) = cc.wgpu_render_state.as_ref() {
            tracing::info!(backend=?render.adapter.get_info().backend, "初始化桌面渲染");
        }
        style::install(&ctx);
        Self::from_engine(ctx, engine)
    }

    pub fn from_engine(ctx: Context, engine: Engine) -> Self {
        let state = engine.snapshot();
        style::set_theme(&ctx, state.preferences.theme);
        let wake = ctx.clone();
        let subscription = engine.subscribe(move || crate::window::repaint_once(&wake));
        let app = Self {
            engine,
            state,
            subscription,
            notices: vec![],
            focused: true,
            native_fullscreen: false,
            dismissed: vec![],
            lobby: Lobby::default(),
            room: RoomUi::default(),
            updates: Updates::new(&ctx),
            settings: None,
            invite: None,
            #[cfg(feature = "screenshots")]
            preview: preview::Preview::default(),
        };
        #[cfg(feature = "screenshots")]
        let app = app.preview(&ctx);
        app
    }

    pub fn lang(&self) -> Text {
        Text(self.state.locale)
    }

    pub fn error(&self, error: &Error) -> String {
        use bork_engine::InviteError;
        match error {
            Error::File(problem) => crate::room::file_failure(*problem, self.lang()),
            Error::Chat(problem) => crate::room::chat_failure(*problem, self.lang()),
            _ if self.state.locale == Locale::Chinese => return error.to_string(),
            Error::Room(RoomError::Invite(InviteError::InvalidInvite)) => "Invalid room invite",
            Error::Room(RoomError::Invite(InviteError::InvalidName)) => {
                "Enter a room name of 1–64 characters"
            }
            Error::InvalidNickname => "Nicknames can contain up to 32 characters",
            Error::ScreenUnavailable => "This screen is unavailable",
            Error::Sharing => "Already sharing a screen",
            Error::Io(_) => "Could not start the room or access the device",
            Error::NotJoined => "Join a room first",
            Error::AlreadyJoined => "Leave the current room first",
            Error::UnknownRoom => "This room has been removed",
            Error::Stopped => "The engine has stopped",
            Error::Room(_) => "Could not create a secure room identity",
        }
        .into()
    }

    pub fn execute(&mut self, command: Command) -> bool {
        match self.engine.execute(command) {
            Ok(()) => true,
            Err(e) => {
                self.warn(self.error(&e));
                false
            }
        }
    }

    fn sync(&mut self, ctx: &Context) {
        while let Some(event) = self.subscription.try_recv() {
            if let Event::PreferencesNotSaved = event {
                self.warn(self.lang().t(
                    "无法保存本机偏好和最近房间",
                    "Could not save preferences and recent rooms",
                ))
            }
        }
        let next = self.subscription.snapshot();
        if next.preferences.theme != self.state.preferences.theme {
            style::set_theme(ctx, next.preferences.theme);
        }
        if let Some(old) = &self.state.room
            && next.room.as_ref().is_none_or(|room| room.id != old.id)
        {
            self.room.forget_draft(ctx);
            self.room = RoomUi::default();
            self.invite = None;
        }
        self.state = next;
        #[cfg(feature = "screenshots")]
        self.preview_room();
        let focused = ctx.input(|i| i.focused);
        if focused && !self.focused {
            self.execute(Command::SystemLanguage(bork_engine::system_language()));
        }
        self.focused = focused;
        self.room.sync(&self.engine, &self.state, ctx);
    }

    fn room_title(&mut self, ui: &mut Ui, bar: Rect, room: &bork_engine::RoomSnapshot) {
        let lang = self.lang();
        let p = colors(ui);
        let mut title = ui.new_child(
            UiBuilder::new()
                .max_rect(bar.shrink2(vec2(10., 0.)))
                .layout(Layout::left_to_right(Align::Center)),
        );
        self.leave_button(&mut title, room);
        title.add_space(5.);
        Self::brand(&mut title, "/");
        let label = RichText::new(&room.name)
            .font(style::bold(15.))
            .variation("wght", 550.)
            .line_height(Some(15.))
            .extra_letter_spacing(1.2)
            .color(p.strong);
        // 给邀请按钮留位。Label 截断长房名时，悬停可见完整名称。
        const INVITE_GAP: f32 = 10.;
        let width = (title.available_width() - 36. - INVITE_GAP).max(0.);
        title.scope(|ui| {
            ui.set_max_width(width);
            ui.add(egui::Label::new(label).selectable(false).truncate());
        });
        title.add_space(INVITE_GAP);
        if Icon::Invite
            .button(&mut title, lang.t("分享房间邀请", "Share room invite"))
            .clicked()
        {
            self.open_invite(ui.ctx());
        }
    }

    fn brand(ui: &mut Ui, tail: &str) {
        let p = colors(ui);
        // egui 只在同一个标签的字符之间加字距，分段着色时需保留段间的字距。
        let spacing = 2.7;
        let brand = RichText::new("BORK")
            .font(style::wordmark())
            .line_height(Some(15.))
            .extra_letter_spacing(spacing)
            .color(p.text);
        ui.add(egui::Label::new(brand).selectable(false).extend());
        ui.add_space(spacing);

        ui.add(
            egui::Label::new(
                RichText::new(tail)
                    .monospace()
                    .size(15.)
                    .line_height(Some(15.))
                    .extra_letter_spacing(spacing)
                    .color(p.accent),
            )
            .selectable(false)
            .extend(),
        );
        ui.add_space(spacing);
    }

    fn header(&mut self, ui: &mut Ui) -> Rect {
        let p = colors(ui);
        let lang = self.lang();
        let state = self.state.clone();
        let bar = ui.max_rect();
        ui.painter()
            .hline(bar.x_range(), bar.bottom() - 0.5, p.border);
        if cfg!(windows) {
            let drag = ui.interact(
                bar,
                ui.scope_id().with("drag"),
                egui::Sense::CLICK | egui::Sense::DRAG,
            );
            if drag.drag_started() {
                ui.ctx().send_viewport_cmd(ViewportCommand::StartDrag);
            }
            if drag.double_clicked() {
                maximize(ui);
            }
        }
        ui.spacing_mut().item_spacing.x = 0.;
        if state.room.is_none() {
            ui.add_space(24.);
            Self::brand(ui, "/VOICE");
        }
        let space = ui
            .with_layout(Layout::right_to_left(Align::Center), |ui| {
                if cfg!(windows) {
                    window_controls(ui, lang);
                } else {
                    ui.add_space(24.);
                }
                let settings = Icon::Settings.button(ui, lang.t("设置", "Settings"));
                if settings.clicked() {
                    self.settings = Some(Settings::new(&state));
                }
                self.warnings(ui);
                self.updates.header(ui, lang, state.room.as_ref());
                if let Some(room) = &state.room
                    && self.room.view != RoomView::Members
                {
                    self.chat_toggle(ui, room);
                }
                ui.available_rect_before_wrap()
            })
            .inner;
        let Some(room) = &state.room else {
            return space;
        };
        // 更新和告警随时会出现。先预留右侧按钮，再把空闲的标签区让给长房名。
        let width = if self.room.view == RoomView::Members {
            SIDEBAR_WIDTH.min(space.width())
        } else {
            space.width()
        };
        let (title, tabs) = space.split_left_right_at_x(space.left() + width);
        self.room_title(ui, title, room);
        tabs
    }

    fn show_settings(&mut self, ctx: &Context) {
        if let Some(mut settings) = self.settings.take()
            && !settings.show(ctx, self)
        {
            self.settings = Some(settings)
        }
    }
}

pub(crate) fn hidden(ctx: &Context) -> bool {
    ctx.input(|input| input.viewport().visible() == Some(false))
}

impl eframe::App for App {
    fn logic(&mut self, ctx: &Context, _: &mut eframe::Frame) {
        if hidden(ctx) {
            // 保留订阅里的一个未读提醒，后续状态变化便不会持续唤醒隐藏窗口。
            self.focused = false;
            return;
        }
        style::sync_strokes(ctx);
        self.sync(ctx);
    }

    fn ui(&mut self, ui: &mut Ui, frame: &mut eframe::Frame) {
        if !self.room.fullscreen {
            style::paint_background(ui);
        }
        let (shell, height) = if self.state.room.is_some() {
            (ui.max_rect(), 56.)
        } else {
            (style::shell(ui), 70.)
        };
        let (header, body) = shell.split_top_bottom_at_y(shell.top() + height);
        let tabs = if self.room.fullscreen {
            Rect::NOTHING
        } else {
            self.header(
                &mut ui.new_child(
                    UiBuilder::new()
                        .max_rect(header)
                        .layout(Layout::left_to_right(Align::Center)),
                ),
            )
        };
        let content = if self.room.fullscreen {
            ui.max_rect()
        } else {
            body
        };
        let mut main = ui.new_child(UiBuilder::new().max_rect(content));
        if self.state.room.is_some() {
            self.show_room(&mut main, frame, tabs);
        } else {
            self.show_lobby(&mut main, self.settings.is_none());
        }
        if self.native_fullscreen != self.room.fullscreen {
            self.native_fullscreen = self.room.fullscreen;
            ui.ctx()
                .send_viewport_cmd(ViewportCommand::Fullscreen(self.native_fullscreen));
            ui.ctx().request_repaint();
        }
        self.show_invite(ui.ctx());
        self.show_settings(ui.ctx());
        self.updates
            .installing(ui.ctx(), self.lang(), self.state.room.is_some());
        #[cfg(feature = "screenshots")]
        self.preview.capture(ui.ctx());
        if cfg!(windows) && !self.room.fullscreen {
            resize_border(ui.ctx());
        }
    }
}

fn maximize(ui: &Ui) {
    let max = ui.input(|i| i.viewport().maximized.unwrap_or(false));
    ui.ctx().send_viewport_cmd(ViewportCommand::Maximized(!max));
}

fn window_controls(ui: &mut Ui, lang: Text) {
    let p = colors(ui);
    ui.add_space(16.);
    if Icon::CloseWindow
        .sized(ui, lang.t("关闭窗口", "Close"), p.muted, 36., 16.)
        .clicked()
    {
        ui.ctx().send_viewport_cmd(ViewportCommand::Close);
    }
    let max = ui.input(|i| i.viewport().maximized.unwrap_or(false));
    let restore = if max {
        Icon::Restore.sized(ui, lang.t("还原", "Restore"), p.muted, 36., 16.)
    } else {
        Icon::Maximize.sized(ui, lang.t("最大化", "Maximize"), p.muted, 36., 16.)
    };
    if restore.clicked() {
        maximize(ui)
    }
    if Icon::Minimize
        .sized(ui, lang.t("最小化", "Minimize"), p.muted, 36., 16.)
        .clicked()
    {
        ui.ctx().send_viewport_cmd(ViewportCommand::Minimized(true));
    }
    ui.add_space(8.);
    let (line, _) = ui.allocate_exact_size(vec2(1., 36.), egui::Sense::hover());
    ui.painter().vline(
        line.center().x,
        line.y_range(),
        p.hairline(p.contrast.gamma_multiply(0.08)),
    );
    ui.add_space(8.);
}

fn resize_border(ctx: &Context) {
    use egui::{CursorIcon as C, ResizeDirection::*};
    let Some(pos) = ctx.pointer_latest_pos() else {
        return;
    };
    if ctx.input(|i| i.viewport().maximized == Some(true)) {
        return;
    }
    let inner = ctx.viewport_rect().shrink(5.);
    let x = if pos.x < inner.left() {
        -1
    } else if pos.x > inner.right() {
        1
    } else {
        0
    };
    let y = if pos.y < inner.top() {
        -1
    } else if pos.y > inner.bottom() {
        1
    } else {
        0
    };
    let (direction, cursor) = match (x, y) {
        (-1, 0) => (West, C::ResizeHorizontal),
        (1, 0) => (East, C::ResizeHorizontal),
        (0, -1) => (North, C::ResizeVertical),
        (0, 1) => (South, C::ResizeVertical),
        (-1, -1) => (NorthWest, C::ResizeNwSe),
        (1, 1) => (SouthEast, C::ResizeNwSe),
        (-1, 1) => (SouthWest, C::ResizeNeSw),
        (1, -1) => (NorthEast, C::ResizeNeSw),
        _ => return,
    };
    ctx.set_cursor_icon(cursor);
    if ctx.input(|i| i.pointer.primary_pressed()) {
        ctx.send_viewport_cmd(ViewportCommand::BeginResize(direction));
    }
}
