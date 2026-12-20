use crate::{
    icons::Icon,
    lobby::Lobby,
    room::RoomUi,
    settings::Settings,
    style::{self, Text, colors},
    update::Updates,
};
use bork_engine::{Command, Engine, Error, Event, Locale, RoomError, Snapshot, Subscription};
use eframe::egui::{self, Align, Context, Layout, RichText, Ui, UiBuilder, ViewportCommand, vec2};
use std::{
    sync::Arc,
    time::{Duration, Instant},
};

#[cfg(test)]
mod interaction_test;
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
    invite_copied: Option<Instant>,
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
        let subscription = engine.subscribe(move || wake.request_repaint());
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
            invite_copied: None,
            #[cfg(feature = "screenshots")]
            preview: preview::Preview::default(),
        };
        #[cfg(feature = "screenshots")]
        let app = app.preview();
        app
    }

    pub fn lang(&self) -> Text {
        Text(self.state.locale)
    }

    pub fn error(&self, error: &Error) -> String {
        use bork_engine::InviteError;
        match error {
            Error::File(problem) => crate::room::file_failure(*problem, self.lang()),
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
        if next.room.is_none() && self.state.room.is_some() {
            self.room = RoomUi::default();
            self.invite_copied = None;
        }
        self.state = next;
        #[cfg(feature = "screenshots")]
        self.preview_transfers();
        let focused = ctx.input(|i| i.focused);
        if focused && !self.focused {
            self.updates.check_if_due();
            self.execute(Command::SystemLanguage(bork_engine::system_language()));
        }
        self.focused = focused;
        self.room.sync(&self.engine, &self.state, ctx);
    }

    fn invite(&mut self, ui: &mut Ui) {
        let lang = self.lang();
        let success = self
            .invite_copied
            .is_some_and(|until| until > Instant::now());
        let response = if success {
            Icon::Check.sized(
                ui,
                lang.t("邀请已复制", "Invite copied"),
                colors(ui).green,
                30.,
                19.,
            )
        } else {
            Icon::Copy.sized(
                ui,
                lang.t("复制房间邀请", "Copy room invite"),
                colors(ui).faint,
                30.,
                19.,
            )
        };
        if response.clicked() {
            match self.engine.share_invite() {
                Ok(link) => {
                    ui.ctx().copy_text(link);
                    let delay = Duration::from_secs(2);
                    self.invite_copied = Some(Instant::now() + delay);
                    ui.ctx().request_repaint_after(delay);
                }
                Err(e) => self.warn(self.error(&e)),
            }
        }
    }

    fn header(&mut self, ui: &mut Ui) {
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
                egui::Sense::click_and_drag(),
            );
            if drag.drag_started() {
                ui.ctx().send_viewport_cmd(ViewportCommand::StartDrag);
            }
            if drag.double_clicked() {
                maximize(ui);
            }
        }
        ui.spacing_mut().item_spacing.x = 0.;
        if state.room.is_some() {
            ui.add_space(16.);
            if Icon::Back
                .button(ui, lang.t("离开房间", "Leave room"))
                .clicked()
            {
                self.execute(Command::Leave);
            }
            ui.add_space(10.);
        } else {
            ui.add_space(24.);
        }
        // egui 只在同一个标签的字符之间加字距，分段着色时需保留段间的字距。
        let spacing = 2.7;
        let brand = RichText::new("BORK")
            .font(style::wordmark())
            .line_height(Some(15.))
            .extra_letter_spacing(spacing)
            .color(p.text);
        ui.add(egui::Label::new(brand).selectable(false).extend());
        ui.add_space(spacing);
        let tail = if state.room.is_some() { "/" } else { "/VOICE" };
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
        if let Some(room) = &state.room {
            ui.add_space(spacing);
            let label = RichText::new(&room.name)
                .font(style::bold(15.))
                .variation("wght", 550.)
                .line_height(Some(15.))
                .extra_letter_spacing(1.2)
                .color(p.strong);
            ui.scope(|ui| {
                ui.set_max_width((bar.width() * 0.4).min(360.));
                ui.add(egui::Label::new(label).selectable(false).truncate());
            });
            ui.add_space(3.);
            self.invite(ui);
        }
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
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
            self.updates.header(ui, lang, state.room.is_some());
        });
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
        let shell = style::shell(ui);
        let (header, body) = shell.split_top_bottom_at_y(shell.top() + 70.);
        if !self.room.fullscreen {
            self.header(
                &mut ui.new_child(
                    UiBuilder::new()
                        .max_rect(header)
                        .layout(Layout::left_to_right(Align::Center)),
                ),
            );
        }
        let content = if self.room.fullscreen {
            ui.max_rect()
        } else {
            body
        };
        let mut main = ui.new_child(UiBuilder::new().max_rect(content));
        if self.state.room.is_some() {
            self.show_room(&mut main, frame);
        } else {
            self.show_lobby(&mut main, self.settings.is_none());
        }
        if self.native_fullscreen != self.room.fullscreen {
            self.native_fullscreen = self.room.fullscreen;
            ui.ctx()
                .send_viewport_cmd(ViewportCommand::Fullscreen(self.native_fullscreen));
            ui.ctx().request_repaint();
        }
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
