//! 仅供本机验证。使用独立的内存配置和回环房间，截图只读取 Bork 的渲染目标。
use super::{App, Settings};
use crate::lobby::Page;
use bork_engine::{Command, Engine, Language, NetworkConfig, PROTOCOL_VERSION, Preferences, Theme};
use eframe::egui::{Context, ViewportCommand};
use std::time::{Duration, Instant};

#[derive(Default)]
pub(crate) struct Preview {
    peers: Vec<Engine>,
    protocol: bool,
    #[cfg(windows)]
    window: Option<std::sync::mpsc::Sender<()>>,
    at: Option<Instant>,
    pending: Option<Instant>,
}

impl App {
    pub(super) fn preview_room(&mut self) {
        use bork_engine::{ChatMessage, FileStatus, Transfer, TransferId};
        if !self.room.preview_files && !self.preview.protocol {
            return;
        }
        let Some(room) = std::sync::Arc::make_mut(&mut self.state).room.as_mut() else {
            return;
        };
        if self.preview.protocol {
            room.members
                .sort_by(|a, b| a.state.nickname().cmp(b.state.nickname()));
            for member in &mut room.members {
                member.client.protocol = match member.state.nickname() {
                    "Maya" | "北岛" => PROTOCOL_VERSION + 1,
                    "Noah" => PROTOCOL_VERSION - 1,
                    _ => continue,
                };
                member.rtt = None;
            }
            return;
        }
        let files = [
            ("团建计划书.pdf", FileStatus::Completed, 2036787, 2036787),
            ("Preview.png", FileStatus::Transferring, 2036787, 1321023),
            ("周五活动安排.pdf", FileStatus::Offered, 80201, 0),
            ("海报.png", FileStatus::Offered, 1852360, 0),
            (
                "周五游戏厅 - 玩家配置信息备份与迁移.zip",
                FileStatus::Offered,
                13678523,
                0,
            ),
        ];
        for (i, (file, peer)) in files
            .into_iter()
            .zip(room.members.iter().cycle())
            .enumerate()
        {
            let (name, status, size, transferred) = file;
            let id = TransferId([i as u8; 16]);
            if status == FileStatus::Completed {
                // 示例收件使用临时目录，不读取用户的下载记录。
                self.room
                    .file_paths
                    .insert(id, std::env::temp_dir().join(name));
            }
            let outgoing = status == FileStatus::Transferring;
            let shared = i % 2 == 0;
            std::sync::Arc::make_mut(&mut room.chat).push(ChatMessage {
                sequence: i as u64 + 1,
                author: if outgoing { room.id } else { peer.id },
                peer: (!shared).then_some(peer.id),
                nickname: if outgoing {
                    "Lake"
                } else {
                    peer.state.nickname()
                }
                .into(),
                sent_at: 1_800_000_000_000 + i as i64 * 60_000,
                file: Some(id),
                text: "".into(),
                image: None,
            });
            room.transfers.push(Transfer {
                id,
                peer: peer.id,
                outgoing,
                shared,
                sharing: shared && status == FileStatus::Completed,
                name: name.into(),
                status,
                size,
                transferred,
                digest: [2; 32],
            });
        }
    }

    pub(super) fn preview(mut self, ctx: &Context) -> Self {
        let Ok(scene) = std::env::var("BORK_PREVIEW") else {
            return self;
        };
        let engine = &self.engine;
        self.preview.protocol = scene.contains("protocol");
        if scene.contains("update") {
            self.updates.preview(&scene);
        }
        let lang = if scene.contains("en-") {
            Language::English
        } else {
            Language::Chinese
        };
        let theme = if scene.contains("light") {
            Theme::Light
        } else {
            Theme::Dark
        };
        engine
            .execute(Command::SetPreferences(Preferences {
                language: lang,
                theme,
                ..Default::default()
            }))
            .unwrap();
        engine.execute(Command::SetNickname("Lake".into())).unwrap();
        for name in ["Bork 语音", "周五游戏厅", "Voice room"] {
            if !scene.contains("history") {
                break;
            }
            engine.execute(Command::Create(name.into())).unwrap();
            engine.execute(Command::Leave).unwrap();
        }
        if scene.contains("room") || scene.contains("alone") {
            let name = if scene.contains("invite-long") {
                "🎮".repeat(64)
            } else {
                "周五游戏厅".into()
            };
            engine.execute(Command::Create(name)).unwrap();
        }
        if scene.contains("room") {
            for (i, name) in ["阿橙", "Maya", "Noah", "北岛"].iter().enumerate() {
                let peer = Engine::new(NetworkConfig::loopback()).unwrap();
                peer.execute(Command::SetNickname(name.to_string()))
                    .unwrap();
                peer.execute(Command::SetCaptureMuted(i == 0)).unwrap();
                peer.execute(Command::SetPlaybackMuted(i == 3)).unwrap();
                peer.execute(Command::Join(engine.share_invite().unwrap()))
                    .unwrap();
                self.preview.peers.push(peer);
            }
        }
        #[cfg(windows)]
        if scene.contains("room-video") {
            let (source, guard) = crate::video::fixture::test_source();
            self.preview.window = Some(guard);
            self.preview.peers[0]
                .execute(Command::StartScreen {
                    source,
                    system_audio: false,
                })
                .unwrap();
        }
        self.room.preview_files = scene.contains("room-files");
        #[cfg(windows)]
        if scene.contains("room-sources") {
            use bork_engine::SourceKind;
            let (mut source, guard) = crate::video::fixture::test_source();
            self.preview.window = Some(guard);
            source.name = "DISPLAY1".into();
            source.kind = SourceKind::Monitor;
            source.primary = true;
            let mut window = source.clone();
            window.primary = false;
            window.kind = SourceKind::Window;
            window.name = "Bork · 周五游戏厅 — 窗口预览".into();
            window.width = 1024;
            window.height = 680;
            self.room.preview_sources(source, window);
        }
        if scene.contains("create") {
            self.lobby.open(Page::Create);
        }
        if scene.contains("join") {
            self.lobby.open(Page::Join);
        }
        if scene.contains("settings") {
            let mut settings = Settings::new(&engine.snapshot());
            settings.preview(&scene);
            self.settings = Some(settings);
        }
        if scene.contains("invite") {
            self.open_invite(ctx);
        }
        if std::env::var_os("BORK_PREVIEW_PATH").is_some() {
            self.preview.at = Some(
                Instant::now()
                    + Duration::from_millis(if scene.contains("room-video") {
                        8000
                    } else {
                        1100
                    }),
            );
        }
        self
    }
}

impl Preview {
    // 硬件编码器和驱动的首次初始化耗时不固定。优先截取实际绘制的首帧，超时才保留等待界面。
    pub(crate) fn video_ready(&mut self) {
        if self.at.is_some() {
            self.at = Some(Instant::now());
        }
    }

    pub(super) fn capture(&mut self, ctx: &Context) {
        if let Some(requested) = self.pending {
            // wgpu 在绘制时轮询异步回读。静止页面需继续驱动，直到回调执行。
            if requested.elapsed() < Duration::from_secs(8) {
                ctx.request_repaint_after(Duration::from_millis(16));
            } else {
                ctx.send_viewport_cmd(ViewportCommand::Close);
            }
            return;
        }
        let Some(deadline) = self.at else { return };
        if let Some(delay) = deadline.checked_duration_since(Instant::now()) {
            ctx.request_repaint_after(delay);
            return;
        }
        self.at = None;
        self.pending = Some(Instant::now());
        ctx.request_repaint();
        let exit = ctx.clone();
        ctx.request_screenshot(move |image| {
            let bytes: Vec<_> = image.pixels().iter().flat_map(|p| p.to_array()).collect();
            image::save_buffer(
                std::env::var_os("BORK_PREVIEW_PATH").unwrap(),
                &bytes,
                image.width() as u32,
                image.height() as u32,
                image::ColorType::Rgba8,
            )
            .unwrap();
            exit.send_viewport_cmd(ViewportCommand::Close);
            exit.request_repaint();
        });
    }
}
