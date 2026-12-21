use crate::{Error, PeerId, Screen, VideoChunk, VideoFormat};
use bork_core::room::{AudioKind, Input};
use std::{
    sync::mpsc,
    time::{Duration, Instant},
};
use tokio::sync::oneshot;

#[cfg(windows)]
mod quality;
#[cfg(windows)]
pub(crate) use quality::{Feedback, Observation, budget_for};
#[cfg(windows)]
mod sources;
#[cfg(windows)]
mod windows;

#[cfg(windows)]
pub use sources::list as screen_sources;
#[cfg(not(windows))]
pub fn screen_sources() -> Vec<ScreenSource> {
    vec![]
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SourceKind {
    Monitor,
    Window,
}

#[derive(Debug, Clone)]
pub struct ScreenSource {
    pub kind: SourceKind,
    pub name: String,
    pub width: u32,
    pub height: u32,
    pub primary: bool,
    #[cfg(windows)]
    pub(crate) handle: usize,
}

#[derive(Clone, Debug, Default)]
pub struct ShareStatus {
    pub starting: bool,
    pub screen: Option<Screen>,
    pub system_audio: bool,
    pub video_error: Option<String>,
    pub audio_error: Option<String>,
}

#[derive(Debug)]
pub struct EncodedVideo {
    pub screen: Screen,
    pub unit: u32,
    pub chunk: VideoChunk,
}

// 大关键帧之后的小帧可能在同一次唤醒中到达。容量覆盖发送端 750 ms 内的 30 fps 突发。
// 队列只存压缩数据，解码持续落后时按实际等待时间丢弃，播放器在序号中断后等待关键帧。
const VIDEO_BURST: usize = 24;
const DECODE_WAIT: Duration = Duration::from_millis(150);

/// UI 可销毁并重新挂接。关闭阅读端只取消预览与对应系统声音。
pub struct VideoReader {
    frames: mpsc::Receiver<(Instant, EncodedVideo)>,
    _lease: oneshot::Sender<()>,
}

impl VideoReader {
    pub fn recv_timeout(&self, timeout: Duration) -> Result<EncodedVideo, mpsc::RecvTimeoutError> {
        let start = Instant::now();
        loop {
            let (queued, frame) = self
                .frames
                .recv_timeout(timeout.saturating_sub(start.elapsed()))?;
            if queued.elapsed() < DECODE_WAIT {
                return Ok(frame);
            }
        }
    }
}

struct Viewer {
    peer: PeerId,
    sender: mpsc::SyncSender<(Instant, EncodedVideo)>,
    lease: oneshot::Receiver<()>,
    key_needed: bool,
    stream: [u8; 16],
}

#[cfg_attr(
    not(windows),
    expect(dead_code, reason = "只有 Windows 提供本机屏幕采集")
)]
pub(crate) enum Signal {
    Ready(VideoFormat),
    Frame(VideoChunk),
    AudioReady,
    AudioFailed(String),
    Audio {
        timestamp: u32,
        data: bytes::Bytes,
        deadline: std::time::Instant,
    },
    Ended(Option<String>),
    Detached,
}

#[derive(Default)]
pub(crate) struct Screens {
    #[cfg(windows)]
    capture: Option<windows::Capture>,
    pub status: ShareStatus,
    viewer: Option<Viewer>,
    unit: u32,
}

impl Screens {
    #[cfg(windows)]
    pub fn start(&mut self, source: ScreenSource, system_audio: bool) -> Result<(), Error> {
        if self.capture.is_some() {
            return Err(Error::Sharing);
        }
        self.capture = Some(windows::Capture::start(source, system_audio)?);
        self.status = ShareStatus {
            starting: true,
            ..Default::default()
        };
        Ok(())
    }

    #[cfg(not(windows))]
    pub fn start(&mut self, _source: ScreenSource, _system_audio: bool) -> Result<(), Error> {
        Err(Error::ScreenUnavailable)
    }

    pub fn stop(&mut self, error: Option<String>) {
        #[cfg(windows)]
        {
            self.capture = None;
        }
        self.status = ShareStatus {
            video_error: error,
            ..Default::default()
        };
    }

    pub fn sync_screen(&mut self, screen: Option<Screen>) {
        if self.status.screen == screen {
            return;
        }
        if self.status.screen.map(|s| s.stream) != screen.map(|s| s.stream) {
            self.unit = 0;
        } else if let Some(s) = screen.filter(|s| !s.paused) {
            tracing::info!(format = ?s.format, system_audio = self.status.system_audio, "恢复共享发送，等待确认后请求关键帧");
        }
        self.status.starting = false;
        self.status.screen = screen;
    }

    pub fn watch(&mut self, peer: PeerId, screen: Screen, local: bool) -> VideoReader {
        let (sender, frames) = mpsc::sync_channel(VIDEO_BURST);
        let (lease, rx) = oneshot::channel();
        self.viewer = Some(Viewer {
            peer,
            sender,
            lease: rx,
            key_needed: true,
            stream: screen.stream,
        });
        if local {
            self.request_key();
        }
        VideoReader {
            frames,
            _lease: lease,
        }
    }

    #[cfg(windows)]
    pub fn adjust(&self, sample: Observation) -> Option<Duration> {
        self.capture.as_ref()?.adjust(sample)
    }

    pub fn request_key(&self) {
        #[cfg(windows)]
        if let Some(capture) = &self.capture {
            capture.request_key();
        }
    }

    pub fn selected(&self) -> Option<(PeerId, [u8; 16])> {
        self.viewer.as_ref().map(|v| (v.peer, v.stream))
    }

    pub fn follow(&mut self, screen: Screen) {
        if let Some(viewer) = &mut self.viewer {
            viewer.stream = screen.stream;
            viewer.key_needed = true;
        }
    }

    pub fn detach(&mut self) {
        self.viewer = None;
    }

    pub fn preview(&mut self, peer: PeerId, chunk: VideoChunk) {
        self.unit = self.unit.wrapping_add(1);
        if let Some(screen) = self.status.screen {
            self.deliver(peer, screen, self.unit, chunk);
        }
    }

    pub fn deliver(&mut self, peer: PeerId, screen: Screen, unit: u32, chunk: VideoChunk) {
        let Some(viewer) = self
            .viewer
            .as_mut()
            .filter(|v| v.peer == peer && v.stream == screen.stream)
        else {
            return;
        };
        if viewer.key_needed && !chunk.meta.key {
            return;
        }
        // 解码端落后时不能让网络线程等待。丢掉压缩数据后必须从新关键帧恢复。
        viewer.key_needed = viewer
            .sender
            .try_send((
                Instant::now(),
                EncodedVideo {
                    screen,
                    unit,
                    chunk,
                },
            ))
            .is_err();
    }

    pub async fn next(&mut self) -> Signal {
        #[cfg(windows)]
        let capture = async {
            if let Some(capture) = &mut self.capture {
                return capture.next().await;
            }
            std::future::pending().await
        };
        #[cfg(not(windows))]
        let capture = std::future::pending::<Signal>();
        let detached = async {
            if let Some(viewer) = &mut self.viewer {
                let _ = (&mut viewer.lease).await;
                return Signal::Detached;
            }
            std::future::pending().await
        };
        tokio::select! {
            event = capture => event,
            event = detached => event,
        }
    }

    pub fn receive(&mut self, local: PeerId, signal: Signal) -> Option<Input<'static>> {
        match signal {
            Signal::AudioReady => self.status.system_audio = true,
            Signal::AudioFailed(message) => {
                self.status.system_audio = false;
                self.status.audio_error = Some(message);
            }
            Signal::Audio {
                timestamp,
                data,
                deadline,
            } => {
                return Some(Input::Audio {
                    kind: AudioKind::System,
                    timestamp,
                    data,
                    deadline,
                });
            }
            Signal::Frame(chunk) => {
                self.preview(local, chunk.clone());
                return Some(Input::Video(chunk));
            }
            Signal::Ready(format) => return Some(Input::Screen(Some(format))),
            Signal::Ended(err) => {
                self.stop(err);
                return Some(Input::Screen(None));
            }
            Signal::Detached => self.detach(),
        }
        None
    }
}

#[test]
fn a_burst_after_a_large_key_frame_does_not_break_the_reference_chain() {
    let mut screens = Screens::default();
    let peer = PeerId::from_bytes([1; 16]).unwrap();
    let screen = Screen {
        stream: [2; 16],
        paused: false,
        format: VideoFormat {
            profile: crate::Profile::Baseline,
            width: 2560,
            height: 1440,
        },
    };
    let reader = screens.watch(peer, screen, false);
    // 发送关键帧约用了半秒。解码器刚开始读，就同时收到了后面的预测帧。
    for unit in 1..=16 {
        let meta = crate::VideoMeta {
            key: unit == 1,
            timestamp: u64::from(unit) * 33_333,
            duration: 33_333,
            width: screen.format.width,
            height: screen.format.height,
        };
        screens.deliver(
            peer,
            screen,
            unit,
            VideoChunk {
                meta,
                data: bytes::Bytes::from_static(b"video"),
            },
        );
    }
    for unit in 1..=16 {
        assert_eq!(reader.recv_timeout(Duration::ZERO).unwrap().unit, unit);
    }
}
