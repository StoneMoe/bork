use crate::{Error, PeerId, Screen, VideoChunk, VideoFormat};
use bork_core::room::{AudioKind, Input};
use std::{sync::mpsc, time::Duration};
use tokio::sync::oneshot;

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

/// UI 可销毁并重新挂接。关闭阅读端只取消预览与对应系统声音。
pub struct VideoReader {
    frames: mpsc::Receiver<EncodedVideo>,
    _lease: oneshot::Sender<()>,
}

impl VideoReader {
    pub fn recv_timeout(&self, timeout: Duration) -> Result<EncodedVideo, mpsc::RecvTimeoutError> {
        self.frames.recv_timeout(timeout)
    }
}

struct Viewer {
    peer: PeerId,
    sender: mpsc::SyncSender<EncodedVideo>,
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

    pub fn ready(&mut self, screen: Option<Screen>) {
        self.status.starting = false;
        self.status.screen = screen;
        self.unit = 0;
    }

    pub fn watch(&mut self, peer: PeerId, screen: Screen, local: bool) -> VideoReader {
        let (sender, frames) = mpsc::sync_channel(4);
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

    pub fn request_key(&self) {
        #[cfg(windows)]
        if let Some(capture) = &self.capture {
            capture.request_key();
        }
    }

    pub fn selected(&self) -> Option<(PeerId, [u8; 16])> {
        self.viewer.as_ref().map(|v| (v.peer, v.stream))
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
            .try_send(EncodedVideo {
                screen,
                unit,
                chunk,
            })
            .is_err();
    }

    pub async fn next(&mut self) -> Signal {
        #[cfg(windows)]
        let capture = async {
            if let Some(capture) = &mut self.capture {
                return capture.events.recv().await.unwrap_or(Signal::Ended(None));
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
