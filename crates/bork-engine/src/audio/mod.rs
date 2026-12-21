mod callback;
#[cfg_attr(target_os = "ios", path = "ios.rs")]
mod device;
mod processing;
mod tone;
pub(crate) use tone::Cue;

use crate::{MemberState, PeerId};
use bork_core::room::{AudioKind, AudioPacket, Input};
use bytes::Bytes;
use callback::Gates;
pub use device::enumerate;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};
use tokio::sync::{mpsc, watch};

// 设备可能将多个 10 ms 帧一起交付。各段只保留一次短突发，过期帧仍按时限丢弃。
const MAX_BATCH: usize = 4;
const DEVICE_TIMEOUT: Duration = Duration::from_millis(250); // 覆盖正常的分批回调和短暂调度停顿。
const MAX_RECEIVED: usize = 8;
// 整批要等到下次设备回调才播放，过期判断给回调抖动留一帧余量。
const BUFFER_TIME: Duration =
    Duration::from_millis(((MAX_BATCH + 1) * bork_media::FRAME_MS) as u64);
// 分两次取一帧的驱动还会交替出现 10 ms 和 20 ms 的回调间隔。
// 只给已混好的播放帧多留一个周期，不增加队列容量，也不延长收包时限。
const PLAYBACK_TIME: Duration =
    Duration::from_millis(((MAX_BATCH + 2) * bork_media::FRAME_MS) as u64);

// 偏好文件只保存名称。加载后首次匹配确定原生 ID，菜单和重连线程共用这个选择。
#[derive(Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(transparent)]
pub struct AudioDevice {
    name: String,
    #[serde(skip)]
    id: Arc<std::sync::OnceLock<maudio::device::device_id::DeviceId>>,
}

impl AudioDevice {
    pub fn name(&self) -> &str {
        &self.name
    }
    pub fn is_empty(&self) -> bool {
        self.name.is_empty()
    }

    pub fn matches(&self, candidate: &Self) -> bool {
        match self.id.get() {
            Some(id) => candidate.id.get() == Some(id),
            None => self.name == candidate.name,
        }
    }
}

impl From<&str> for AudioDevice {
    fn from(name: &str) -> Self {
        Self {
            name: name.into(),
            ..Default::default()
        }
    }
}

impl std::fmt::Debug for AudioDevice {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_tuple("AudioDevice").field(&self.name).finish()
    }
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct AudioSettings {
    #[serde(skip)]
    pub allow_capture: bool, // 平台授予录音权限后才能开启麦克风。
    #[serde(skip)]
    pub suspended: bool, // 系统中断或宿主暂时失去音频会话。
    pub input: AudioDevice, // 空名称表示跟随系统默认设备。
    pub output: AudioDevice,
    pub capture_gain: u16,
    pub playback_gain: u16,
    pub echo: bool,
    pub noise: bool,
    pub normalize: bool,
}

impl Default for AudioSettings {
    fn default() -> Self {
        Self {
            allow_capture: true,
            suspended: false,
            input: AudioDevice::default(),
            output: AudioDevice::default(),
            capture_gain: 100,
            playback_gain: 100,
            echo: true,
            noise: true,
            normalize: true,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DeviceList {
    pub inputs: Vec<AudioDevice>,
    pub outputs: Vec<AudioDevice>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AudioStatus {
    pub devices: DeviceList,
    pub running: bool,
    pub capture: bool,
    pub playback: bool, // 指定输出断开时音频线程仍在运行。
    pub capture_level: u8,
    pub clipped: bool,
    pub playback_level: u8,
    pub speaking: bool,
    pub speakers: Vec<PeerId>,
    pub error: Option<String>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Mode {
    Off,
    Native,
    #[cfg(test)]
    Generated,
}

struct Encoded {
    generation: u64,
    timestamp: u32,
    deadline: Instant,
    data: Bytes,
}

type ScreenSource = Option<(PeerId, [u8; 16])>;

#[derive(Default)]
struct Inbox {
    cue: Option<Cue>,
    voice_targets: bool,
    packets: BTreeMap<(PeerId, AudioKind), std::collections::VecDeque<AudioPacket>>,
    playout: bork_media::PlayoutStats,
    limited: u64,
    missing_capture: u64,
    dtx: u64,
    dropped: u64,
    forget: BTreeSet<PeerId>,
    screen: ScreenSource,
    settings: Option<AudioSettings>,
    reopen: bool,
    stop: bool,
}

pub(crate) struct Audio {
    inbox: Arc<Mutex<Inbox>>,
    gates: Arc<Gates>,
    handle: Option<thread::JoinHandle<()>>,
    encoded: mpsc::Receiver<Encoded>,
    status: watch::Receiver<AudioStatus>,
}

pub(crate) enum Change {
    Frame(Input<'static>),
    Status,
}

impl Audio {
    pub fn open(
        mode: Mode,
        settings: &AudioSettings,
        state: &MemberState,
    ) -> std::io::Result<Self> {
        let gates = Arc::new(Gates::default());
        gates.set(state.muted, state.playback_muted);
        let inbox = Arc::new(Mutex::new(Inbox::default()));
        let (frames, encoded) = mpsc::channel(MAX_BATCH);
        let (reports, status) = watch::channel(AudioStatus::default());
        let handle = if mode == Mode::Off {
            None
        } else {
            let worker = processing::Worker::new(
                inbox.clone(),
                gates.clone(),
                settings.clone(),
                frames,
                reports,
            );
            Some(
                thread::Builder::new()
                    .name("bork-audio".into())
                    .spawn(move || worker.run(mode))?,
            )
        };
        Ok(Self {
            inbox,
            gates,
            handle,
            encoded,
            status,
        })
    }

    pub fn status(&self) -> AudioStatus {
        self.status.borrow().clone()
    }
    pub fn describe(&self, report: &mut crate::Diagnostics) {
        use std::sync::atomic::Ordering::Relaxed;
        let inbox = self.inbox.lock().unwrap();
        report.audio_underruns = self.gates.underruns.load(Relaxed);
        report.audio_dropped = inbox.dropped + self.gates.dropped.load(Relaxed);
        report.audio_limited = inbox.limited;
        report.audio_missing_capture = inbox.missing_capture;
        report.audio_dtx = inbox.dtx;
        report.playout = inbox.playout;
    }

    pub fn set_muted(&self, state: &MemberState) {
        self.gates.set(state.muted, state.playback_muted);
    }

    pub fn set_voice_targets(&self, available: bool) {
        self.inbox.lock().unwrap().voice_targets = available;
    }

    pub fn notify(&self, cue: Cue) {
        if !self.status.borrow().playback {
            return;
        }
        // 合并连续的成员变化，优先保留用户手动操作的反馈。
        let mut inbox = self.inbox.lock().unwrap();
        if matches!(cue, Cue::Muted | Cue::Unmuted)
            || !matches!(inbox.cue, Some(Cue::Muted | Cue::Unmuted))
        {
            inbox.cue = Some(cue);
        }
    }

    pub fn configure(&self, settings: AudioSettings, reopen: bool) {
        let mut inbox = self.inbox.lock().unwrap();
        inbox.settings = Some(settings);
        inbox.reopen |= reopen;
        drop(inbox);
        if let Some(handle) = &self.handle {
            handle.thread().unpark();
        }
    }

    pub fn receive(&self, packet: AudioPacket) {
        if self.handle.is_none() {
            return;
        }
        let mut inbox = self.inbox.lock().unwrap();
        if packet.kind == AudioKind::System && inbox.screen != Some((packet.source, packet.stream))
        {
            return;
        }
        let entry = inbox
            .packets
            .entry((packet.source, packet.kind))
            .or_default();
        let full = entry.len() == MAX_RECEIVED;
        if full {
            entry.pop_front();
        }
        entry.push_back(packet);
        inbox.dropped += u64::from(full);
    }

    pub fn select_screen(&self, source: ScreenSource) {
        let mut inbox = self.inbox.lock().unwrap();
        inbox.screen = source;
        inbox
            .packets
            .retain(|(_, kind), _| *kind != AudioKind::System);
    }

    pub fn forget(&self, id: PeerId) {
        if self.handle.is_none() {
            return;
        }
        let mut inbox = self.inbox.lock().unwrap();
        inbox.packets.retain(|(owner, _), _| *owner != id);
        inbox.forget.insert(id);
    }

    pub async fn next(&mut self) -> Change {
        if self.handle.is_none() {
            return std::future::pending().await;
        }
        loop {
            tokio::select! {
                Some(frame) = self.encoded.recv() => {
                    if frame.generation == self.gates.generation() {
                        if Instant::now() >= frame.deadline {
                            self.gates.drop_frame();
                            continue;
                        }
                        return Change::Frame(Input::Audio {
                            kind: AudioKind::Microphone,
                            timestamp: frame.timestamp,
                            deadline: frame.deadline,
                            data: frame.data,
                        });
                    }
                }
                Ok(()) = self.status.changed() => return Change::Status,
                else => return std::future::pending().await,
            }
        }
    }

    pub fn stop(&mut self) -> Option<thread::JoinHandle<()>> {
        self.gates.set(true, true);
        let handle = self.handle.take()?;
        self.inbox.lock().unwrap().stop = true;
        handle.thread().unpark();
        Some(handle)
    }
}

impl Drop for Audio {
    fn drop(&mut self) {
        self.stop();
    }
}
