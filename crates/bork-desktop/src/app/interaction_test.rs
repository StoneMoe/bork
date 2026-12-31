//! 只向本地 egui 上下文发送事件，不使用系统键盘、剪贴板或音频设备。
use super::*;
use bork_engine::NetworkConfig;
use eframe::App as _;
use egui::{Event, ImeEvent, Key, Modifiers, PointerButton, RawInput, Rect, pos2};

struct Window {
    ctx: Context,
    app: App,
    time: f64,
    copied: Option<String>,
}

impl Window {
    fn new() -> Self {
        let ctx = Context::default();
        let cc = eframe::CreationContext::_new_kittest(ctx.clone());
        let engine = Engine::new(NetworkConfig::loopback()).unwrap();
        let app = App::new(&cc, engine);
        let mut window = Self {
            ctx,
            app,
            time: 0.,
            copied: None,
        };
        window.idle();
        window
    }

    fn step(&mut self, events: Vec<Event>) -> Vec<egui::epaint::ClippedShape> {
        self.time += 0.05;
        let input = RawInput {
            screen_rect: Some(Rect::from_min_size(pos2(0., 0.), vec2(900., 620.))),
            events,
            time: Some(self.time),
            focused: true,
            ..Default::default()
        };
        let mut frame = eframe::Frame::_new_kittest();
        let mut out = self.ctx.run_ui(input, |ui| {
            self.app.logic(&self.ctx, &mut frame);
            if self.app.state.room.is_some() {
                let state = Arc::make_mut(&mut self.app.state);
                state.audio.running = true;
                state.audio.capture = true;
            }
            self.app.ui(ui, &mut frame);
        });
        out.textures_delta.clear();
        for command in out.platform_output.commands {
            if let egui::OutputCommand::CopyText(text) = command {
                self.copied = Some(text);
            }
        }
        out.shapes
    }

    fn idle(&mut self) {
        for _ in 0..4 {
            self.step(vec![]);
        }
    }

    fn key(&mut self, key: Key) {
        for pressed in [true, false] {
            self.step(vec![Event::Key {
                key,
                physical_key: Some(key),
                pressed,
                repeat: false,
                modifiers: Modifiers::NONE,
            }]);
        }
    }

    fn hover(&mut self, x: f32, y: f32) {
        self.step(vec![Event::PointerMoved(pos2(x, y))]);
        self.idle();
    }

    fn click(&mut self, x: f32, y: f32) {
        self.hover(x, y);
        for pressed in [true, false] {
            self.step(vec![Event::PointerButton {
                pos: pos2(x, y),
                button: PointerButton::Primary,
                pressed,
                modifiers: Modifiers::NONE,
            }]);
        }
        self.idle();
    }
}

#[test]
fn compose_name_then_enter_and_leave() {
    let mut w = Window::new();
    w.click(300., 313.);
    assert!(w.app.lobby.page == crate::lobby::Page::Create);
    w.step(vec![Event::Ime(ImeEvent::Preedit {
        text: "fangjian".into(),
        active_range_chars: None,
    })]);
    w.step(vec![Event::Ime(ImeEvent::Commit("房间".into()))]);
    w.key(Key::Enter);
    w.idle();
    let room = w.app.state.room.as_ref().expect("提交中文房间名");
    assert_eq!(room.name, "房间");
    w.click(if cfg!(target_os = "macos") { 100. } else { 28. }, 28.);
    assert!(w.app.state.room.is_none());
    w.click(285., 435.);
    assert_eq!(
        w.app.state.room.as_ref().expect("点击最近房间").name,
        "房间"
    );
}

#[test]
fn invite_qr_copies_only_on_request_and_escape_keeps_the_room() {
    let mut w = Window::new();
    w.app.execute(Command::Create("周五游戏厅".into()));
    w.idle();
    let id = w.app.state.room.as_ref().unwrap().id;
    let link = w.app.engine.share_invite().unwrap();
    w.app.open_invite(&w.ctx);
    let first = w.step(vec![]);
    // 空房间里只有二维码使用独立纹理。首次测量不能留下空白帧。
    assert!(
        first
            .iter()
            .any(|s| s.shape.texture_id() != egui::TextureId::default())
    );
    assert!(w.app.invite.is_some());
    assert!(w.copied.is_none());
    w.click(450., 480.);
    assert!(w.copied == Some(link));
    w.key(Key::Escape);
    assert!(w.app.invite.is_none());
    assert_eq!(w.app.state.room.as_ref().unwrap().id, id);
}

#[test]
fn escape_during_key_capture_keeps_settings_open() {
    let mut w = Window::new();
    w.click(if cfg!(windows) { 729. } else { 846. }, 38.);
    assert!(w.app.settings.is_some());
    // 设备刷新失败时上方多一行提示。点击两种布局都落在按钮内的位置。
    w.click(623., 272.);
    assert!(w.app.state.preferences.ptt);
    w.click(620., 327.);
    w.key(Key::Escape);
    assert!(w.app.settings.is_some());
    w.key(Key::Escape);
    assert!(w.app.settings.is_none());
}

#[test]
fn volume_popup_survives_pointer_crossing() {
    let mut w = Window::new();
    w.app.execute(Command::Create("Audio".into()));
    w.idle();
    let mic = if cfg!(windows) { 44. } else { 110. };
    w.hover(mic, 583.);
    w.hover(mic, 560.);
    w.click(107., 536.);
    assert_ne!(w.app.state.settings.capture_gain, 100);
    assert_eq!(w.app.state.settings.playback_gain, 100);
    w.click(mic, 583.);
    assert!(w.app.state.local.muted);
}

#[test]
fn minimize_coalesces_updates_until_restore() {
    let mut w = Window::new();
    w.app.execute(Command::Create("后台通话".into()));
    w.idle();
    let mut input = RawInput::default();
    input
        .viewports
        .get_mut(&egui::ViewportId::ROOT)
        .unwrap()
        .minimized = Some(true);
    let mut frame = eframe::Frame::_new_kittest();
    for name in ["甲", "乙"] {
        w.app.execute(Command::SetNickname(name.into()));
        let _ = w.ctx.run_logic(&input, |ctx| w.app.logic(ctx, &mut frame));
    }
    assert_eq!(w.app.state.local.nickname(), "");
    w.idle();
    assert_eq!(w.app.state.local.nickname(), "乙");
    assert!(w.app.state.room.is_some());
}

#[test]
fn short_chat_stays_still_at_fractional_scale() {
    let mut w = Window::new();
    w.ctx.set_pixels_per_point(1.5);
    w.app.execute(Command::Create("聊天".into()));
    w.idle();
    let room = w.app.state.room.as_ref().unwrap().id;
    for text in ["第一条", "第二条"] {
        assert!(w.app.execute(Command::SendChat {
            room,
            peer: None,
            text: text.into(),
            image: None,
        }));
        // 贴底偏移在布局结束后才更新，需要比较连续几帧的实际绘制位置。
        let mut positions = (0..6).map(|_| {
            w.step(vec![])
                .into_iter()
                .find_map(|s| match s.shape {
                    egui::Shape::Text(t) if t.galley.text() == text => Some(t.pos.y),
                    _ => None,
                })
                .expect("最新消息可见")
        });
        let first = positions.next().unwrap();
        assert!(positions.all(|y| y == first));
    }
}

#[test]
fn opening_chat_with_enter_does_not_send_the_draft() {
    let mut w = Window::new();
    w.app.execute(Command::Create("聊天".into()));
    w.app.room.view = RoomView::VideoWithChat;
    w.idle();
    w.click(715., 583.);
    w.step(vec![Event::Text("留在输入框".into())]);
    w.click(if cfg!(windows) { 705. } else { 822. }, 28.);
    // Windows 标题栏的拖动区和按钮可同时处于悬停状态。
    let toggle = w
        .ctx
        .interaction_snapshot(|i| i.hovered.clone())
        .into_iter()
        .find(|&id| {
            w.ctx
                .read_response(id)
                .is_some_and(|r| r.sense == egui::Sense::click())
        })
        .unwrap();
    w.ctx.memory_mut(|m| m.request_focus(toggle));
    w.key(Key::Enter);
    w.idle();
    assert!(w.app.state.room.as_ref().unwrap().chat.is_empty());
    w.key(Key::Enter);
    w.idle();
    let chat = &w.app.state.room.as_ref().unwrap().chat;
    assert_eq!(chat.len(), 1);
    assert_eq!(&*chat[0].text, "留在输入框");
}
