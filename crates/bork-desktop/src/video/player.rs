use super::{Decoder, gpu::Surface};
use bork_engine::{EncodedVideo, VideoReader};
use eframe::{egui, egui_wgpu::RenderState};
use std::{
    sync::{Arc, Mutex, Weak, mpsc::RecvTimeoutError},
    thread,
    time::Duration,
};

#[derive(Default)]
struct Picture {
    size: (u32, u32),
    pixels: Vec<u8>,
    ready: bool,
    failed: bool,
}

pub struct Player {
    latest: Arc<Mutex<Picture>>,
    staging: Picture,
    surface: Option<Surface>,
}

impl Player {
    pub fn new(reader: VideoReader, ctx: egui::Context) -> std::io::Result<Self> {
        let latest = Arc::new(Mutex::new(Picture::default()));
        let output = Arc::downgrade(&latest);
        thread::Builder::new()
            .name("bork-decoder".into())
            .spawn(move || run(reader, output, ctx))?;
        Ok(Self {
            latest,
            staging: Picture::default(),
            surface: None,
        })
    }

    pub fn update(&mut self, render: &RenderState) -> Result<Option<&Surface>, ()> {
        {
            let mut latest = self.latest.lock().unwrap();
            if latest.failed {
                return Err(());
            }
            if latest.ready {
                std::mem::swap(&mut *latest, &mut self.staging);
            }
        }
        if self.staging.ready {
            let (w, h) = self.staging.size;
            if self.surface.as_ref().is_some_and(|s| s.size() != (w, h)) {
                self.surface = None;
            }
            self.surface
                .get_or_insert_with(|| Surface::new(render, w, h))
                .update(&self.staging.pixels);
            self.staging.ready = false;
        }
        Ok(self.surface.as_ref())
    }
}

#[derive(Default)]
struct Stream {
    decoder: Option<Decoder>,
    expected: Option<([u8; 16], u32)>,
}

impl Stream {
    fn decode(&mut self, packet: EncodedVideo, frame: &mut Picture) -> Result<bool, String> {
        let meta = packet.chunk.meta;
        if self.expected != Some((packet.screen.stream, packet.unit)) {
            self.decoder = None;
        }
        if self.decoder.is_none() && meta.key {
            self.decoder = Some(Decoder::open(packet.screen.format).map_err(|e| e.to_string())?);
        }
        let Some(decoder) = &mut self.decoder else {
            return Ok(false);
        };
        self.expected = Some((packet.screen.stream, packet.unit.wrapping_add(1)));
        let ready = decoder
            .decode(&packet.chunk, &mut frame.pixels)
            .map_err(|e| e.to_string())?;
        frame.size = (meta.width.into(), meta.height.into());
        frame.failed = false;
        frame.ready = ready;
        Ok(ready)
    }
}

fn run(reader: VideoReader, output: Weak<Mutex<Picture>>, ctx: egui::Context) {
    let mut stream = Stream::default();
    let mut picture = Picture::default();
    while output.strong_count() > 0 {
        let packet = match reader.recv_timeout(Duration::from_millis(50)) {
            Ok(packet) => packet,
            Err(RecvTimeoutError::Timeout) => continue,
            Err(RecvTimeoutError::Disconnected) => break,
        };
        if crate::app::hidden(&ctx) {
            // 继续消耗压缩帧以保留所选共享的声音。窗口恢复后从下一张关键帧开始。
            stream = Stream::default();
            continue;
        }
        match stream.decode(packet, &mut picture) {
            Ok(false) => continue,
            Ok(true) => (),
            Err(error) => {
                tracing::warn!(%error, "共享解码失败，等待关键帧");
                stream = Stream::default();
                picture.failed = true;
                picture.ready = false;
            }
        }
        let Some(latest) = output.upgrade() else {
            break;
        };
        // 保留最新的完整画面。UI 上传纹理时不占用解码锁。
        std::mem::swap(&mut *latest.lock().unwrap(), &mut picture);
        // egui 会为立即刷新补画一帧。视频已经就绪，短延迟只安排一次绘制。
        ctx.request_repaint_after(Duration::from_millis(1));
    }
}
