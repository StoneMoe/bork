use super::{
    Decoder, Frame,
    gpu::{Surface, Target},
};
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
    data: Frame,
    ready: bool,
    failed: bool,
}

pub struct Player {
    pending: Option<(VideoReader, egui::Context)>, // 第一次绘制时才能取得窗口实际使用的渲染设备。
    latest: Arc<Mutex<Picture>>,
    staging: Picture,
    surface: Option<Arc<Surface>>,
}

impl Player {
    pub fn new(reader: VideoReader, ctx: egui::Context) -> Self {
        Self {
            pending: Some((reader, ctx)),
            latest: Arc::default(),
            staging: Picture::default(),
            surface: None,
        }
    }

    pub fn update(&mut self, render: &RenderState) -> Result<Option<&Arc<Surface>>, ()> {
        if let Some((reader, ctx)) = self.pending.take() {
            let output = Arc::downgrade(&self.latest);
            let target = render.into();
            if thread::Builder::new()
                .name("bork-decoder".into())
                .spawn(move || run(reader, output, ctx, target))
                .is_err()
            {
                self.latest.lock().unwrap().failed = true;
            }
        }
        {
            let mut latest = self.latest.lock().unwrap();
            if latest.failed {
                return Err(());
            }
            if !latest.ready {
                return Ok(self.surface.as_ref());
            }
            std::mem::swap(&mut *latest, &mut self.staging);
        }
        self.staging.ready = false;
        if let Some(surface) = self.staging.data.surface.take() {
            self.surface = Some(surface);
        } else {
            self.upload(render);
        }
        Ok(self.surface.as_ref())
    }

    fn upload(&mut self, render: &RenderState) {
        let (w, h) = self.staging.size;
        if self
            .surface
            .as_ref()
            .is_some_and(|s| !s.accepts_upload(w, h))
        {
            self.surface = None;
        }
        self.surface
            .get_or_insert_with(|| Arc::new(Surface::new(&render.into(), w, h)))
            .update(&self.staging.data.pixels);
    }
}

#[derive(Default)]
struct Stream {
    decoder: Option<Decoder>,
    expected: Option<([u8; 16], u32)>,
}

impl Stream {
    fn decode(
        &mut self,
        packet: EncodedVideo,
        frame: &mut Picture,
        target: &Target,
    ) -> Result<bool, String> {
        let meta = packet.chunk.meta;
        if self.expected != Some((packet.screen.stream, packet.unit)) {
            if self.decoder.is_some()
                && self
                    .expected
                    .is_some_and(|(id, _)| id == packet.screen.stream)
            {
                tracing::debug!(
                    unit = packet.unit,
                    key = meta.key,
                    "共享帧序号中断，重新同步"
                );
            }
            self.decoder = None;
        }
        if self.decoder.is_none() && meta.key {
            tracing::info!(format = ?packet.screen.format, unit = packet.unit, "收到共享关键帧，启动解码");
            self.decoder =
                Some(Decoder::open(packet.screen.format, Some(target)).map_err(|e| e.to_string())?);
        }
        let Some(decoder) = &mut self.decoder else {
            return Ok(false);
        };
        self.expected = Some((packet.screen.stream, packet.unit.wrapping_add(1)));
        let ready = decoder
            .decode(&packet.chunk, &mut frame.data)
            .map_err(|e| e.to_string())?;
        frame.size = (meta.width.into(), meta.height.into());
        frame.failed = false;
        frame.ready = ready;
        Ok(ready)
    }
}

#[cfg(all(test, windows))]
pub(super) fn test_decoder(target: &Target) -> impl FnMut(EncodedVideo) -> Option<Frame> {
    let mut stream = Stream::default();
    let mut picture = Picture::default();
    move |packet| {
        stream
            .decode(packet, &mut picture, target)
            .unwrap()
            .then(|| std::mem::take(&mut picture.data))
    }
}

fn run(reader: VideoReader, output: Weak<Mutex<Picture>>, ctx: egui::Context, target: Target) {
    let format = reader.initial_format();
    let (hevc, av1) = Decoder::codecs(format, &target);
    tracing::info!(
        width = format.width,
        height = format.height,
        hevc,
        av1,
        "已探测共享解码能力"
    );
    reader.set_codecs(hevc, av1);
    let mut stream = Stream::default();
    let mut picture = Picture::default();
    let mut rejected = None;
    while output.strong_count() > 0 {
        let packet = match reader.recv_timeout(Duration::from_millis(50)) {
            Ok(packet) => packet,
            Err(RecvTimeoutError::Timeout) => continue,
            Err(RecvTimeoutError::Disconnected) => break,
        };
        let screen = packet.screen;
        if rejected == Some(screen.stream) {
            continue;
        }
        if crate::app::hidden(&ctx) {
            // 继续消耗压缩帧以保留所选共享的声音。窗口恢复后从下一张关键帧开始。
            stream = Stream::default();
            continue;
        }
        match stream.decode(packet, &mut picture, &target) {
            Ok(false) => continue,
            Ok(true) => (),
            Err(error) if !screen.format.profile.is_h264() => {
                tracing::warn!(%error, profile = ?screen.format.profile, "共享解码失败，等待兼容格式");
                rejected = Some(screen.stream);
                stream = Stream::default();
                reader.reject_codec(screen);
                continue;
            }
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
        crate::window::repaint_once(&ctx);
    }
}
