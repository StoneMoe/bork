use eframe::{UserEvent, egui};
use std::{
    cell::OnceCell,
    time::{Duration, Instant},
};
use winit::{
    application::ApplicationHandler,
    event::{DeviceEvent, DeviceId, StartCause, WindowEvent},
    event_loop::{ActiveEventLoop, EventLoop},
    window::WindowId,
};

pub fn repaint_once(ctx: &egui::Context) {
    // egui 会为立即刷新补画一帧。引擎快照和视频画面已经就绪，只需绘制一次。
    ctx.request_repaint_after(Duration::from_millis(1));
}

#[derive(Clone, Default)]
struct RemoteVideo;

pub fn mark_remote_video_visible(ctx: &egui::Context) {
    ctx.data_mut(|data| data.insert_temp(egui::Id::NULL, RemoteVideo));
}

fn next_interval(ctx: &egui::Context) -> Duration {
    // 每帧取走标记，关闭共享或切回本机预览后自然恢复后台上限。
    let watching = ctx.data_mut(|data| data.remove_temp::<RemoteVideo>(egui::Id::NULL).is_some());
    ctx.input(|i| {
        if i.is_scrolling() {
            // 一次滚轮输入可以产生多帧平滑滚动。
            Duration::ZERO
        } else if i.focused || watching {
            Duration::from_secs(1) / 30
        } else {
            Duration::from_secs(1) / 10
        }
    })
}

pub fn run(
    options: eframe::NativeOptions,
    create: impl FnOnce(&eframe::CreationContext<'_>) -> Box<dyn eframe::App>,
) -> eframe::Result {
    let event_loop = EventLoop::with_user_event().build()?;
    let ctx = OnceCell::new();
    let app = eframe::create_native(
        "Bork",
        options,
        Box::new(|cc| {
            #[cfg(windows)]
            if let Some(window) = cc.winit_window() {
                set_icons(window)?;
            }
            ctx.set(cc.egui_ctx.clone()).unwrap();
            Ok(create(cc))
        }),
        &event_loop,
    );
    event_loop.run_app(&mut Window {
        app,
        ctx: &ctx,
        last_frame: Instant::now(),
        interval: Duration::ZERO,
    })?;
    // 使用独立事件循环时，eframe 在创建窗口或图形设备失败后会直接退出循环。
    if ctx.get().is_none() {
        return Err(eframe::Error::AppCreation(
            "无法初始化桌面窗口或图形设备".into(),
        ));
    }
    Ok(())
}

#[cfg(windows)]
fn set_icons(window: &winit::window::Window) -> Result<(), winit::window::BadIcon> {
    use winit::platform::windows::{IconExtWindows, WindowExtWindows};
    // build.rs 中的 set_icon 将多尺寸 ICO 嵌入资源 1。由 Windows 选择最接近的尺寸。
    let icon = |points: f64| {
        let size = (points * window.scale_factor()).round() as u32;
        winit::window::Icon::from_resource(1, Some(winit::dpi::PhysicalSize::new(size, size)))
    };
    window.set_window_icon(Some(icon(16.)?));
    window.set_taskbar_icon(Some(icon(32.)?));
    Ok(())
}

struct Window<'a> {
    app: eframe::EframeWinitApplication<'a>,
    ctx: &'a OnceCell<egui::Context>,
    last_frame: Instant,
    interval: Duration,
}

impl Window<'_> {
    fn redraw(&mut self, events: &ActiveEventLoop, id: WindowId, ctx: &egui::Context) {
        let now = Instant::now();
        let when = self.last_frame + self.interval;
        if now < when {
            // 输入和系统事件能绕过 egui 直接请求重绘。交给 eframe 合并到同一时刻，
            // 保留已收到的输入，等待期间不阻塞事件循环。
            self.app.user_event(
                events,
                UserEvent::RequestRepaint {
                    viewport_id: egui::ViewportId::ROOT,
                    when,
                    cumulative_pass_nr: ctx.cumulative_pass_nr(),
                },
            );
            return;
        }
        self.app
            .window_event(events, id, WindowEvent::RedrawRequested);
        self.last_frame = now;
        self.interval = next_interval(ctx);
    }
}

impl ApplicationHandler<UserEvent> for Window<'_> {
    fn window_event(&mut self, events: &ActiveEventLoop, id: WindowId, event: WindowEvent) {
        use WindowEvent::*;
        // 交互帧直接交给垂直同步，窗口跨屏时由系统选择同步的显示器。
        match &event {
            RedrawRequested if let Some(ctx) = self.ctx.get() => {
                return self.redraw(events, id, ctx);
            }
            Focused(_)
            | Resized(_)
            | MouseInput { .. }
            | Ime(_)
            | CloseRequested
            | CursorMoved { .. }
            | CursorLeft { .. }
            | MouseWheel { .. }
            | Touch(_) => {
                self.interval = Duration::ZERO;
            }
            KeyboardInput { event, .. } if !event.repeat => self.interval = Duration::ZERO,
            _ => {}
        }
        self.app.window_event(events, id, event);
    }

    fn user_event(&mut self, events: &ActiveEventLoop, mut event: UserEvent) {
        if let UserEvent::RequestRepaint { when, .. } = &mut event {
            *when = (*when).max(self.last_frame + self.interval);
        }
        self.app.user_event(events, event);
    }

    fn new_events(&mut self, events: &ActiveEventLoop, cause: StartCause) {
        self.app.new_events(events, cause);
    }

    fn resumed(&mut self, events: &ActiveEventLoop) {
        self.app.resumed(events);
    }

    fn suspended(&mut self, events: &ActiveEventLoop) {
        self.app.suspended(events);
    }

    fn device_event(&mut self, events: &ActiveEventLoop, id: DeviceId, event: DeviceEvent) {
        self.app.device_event(events, id, event);
    }

    fn exiting(&mut self, events: &ActiveEventLoop) {
        self.app.exiting(events);
    }
}
