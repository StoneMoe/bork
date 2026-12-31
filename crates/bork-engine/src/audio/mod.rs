mod callback;
#[cfg_attr(target_os = "ios", path = "ios.rs")]
mod device;
mod processing;
#[cfg(test)]
mod simulated;
mod tone;
mod voice;
#[cfg(test)]
pub(crate) use simulated::Speaker;
pub(crate) use tone::Cue;

use crate::{MemberState, PeerId};
use bork_core::room::{AudioKind, AudioPacket, Input, VoiceFeedback};
use bork_media::MAX_VOICE_FRAMES;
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

const SEND_MARGIN: Duration = Duration::from_millis(5);

#[derive(Clone)]
struct Encoded {
    generation: u64,
    timestamp: u32,
    deadline: Instant,
    copy_until: Instant, // 仅在组包时检查，不能延长当前帧的发送期限。
    data: Bytes,
}

impl Encoded {
    fn new(mic: &callback::Recording, data: Bytes) -> Self {
        let now = crate::now();
        let expires = mic.at + BUFFER_TIME;
        Self {
            generation: mic.generation,
            timestamp: mic.timestamp,
            data,
            deadline: expires.min(now + Duration::from_millis(20)),
            copy_until: expires.min(now + Duration::from_millis(40)),
        }
    }

    fn precedes(&self, next: &Self) -> bool {
        self.generation == next.generation
            && self
                .timestamp
                .wrapping_add(bork_media::FRAME_SAMPLES as u32)
                == next.timestamp
    }

    fn pack(&self, second: Option<&Self>, previous: &[Option<Self>]) -> Option<(u32, Bytes)> {
        // 从包尾向前放，优先保留所有新帧。历史从最近的一帧开始。
        let mut frames = [self; MAX_VOICE_FRAMES];
        let mut start = frames.len() - 1;
        if let Some(next) = second {
            if !self.precedes(next) {
                return None;
            }
            frames[start] = next;
            start -= 1;
        }
        let now = crate::now();
        for frame in previous.iter().map_while(Option::as_ref) {
            if now >= frame.copy_until || !frame.precedes(frames[start]) {
                break;
            }
            start -= 1;
            frames[start] = frame;
        }
        // Opus 模式切换时，较早的副本可能不能与当前帧合并。
        let payload = frames.map(|f| f.data.as_ref());
        (start..frames.len() - 1).find_map(|i| {
            let data = bork_media::pack_voice(&payload[i..])?;
            Some((frames[i].timestamp, data))
        })
    }
}

type ScreenSource = Option<(PeerId, [u8; 16])>;

#[derive(Default)]
struct Inbox {
    cue: Option<Cue>,
    voice_targets: bool,
    voice_kbps: Option<u8>,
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
    held: Option<Encoded>, // 窄带时等待下一个麦克风帧的待发帧。
    previous: [Option<Encoded>; MAX_VOICE_FRAMES - 1], // 从新到旧，仅保留单独编码的原帧。
    rate: voice::Rate,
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
            held: None,
            previous: Default::default(),
            rate: voice::Rate::default(),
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

    pub fn set_muted(&mut self, state: &MemberState) {
        self.gates.set(state.muted, state.playback_muted);
        if state.muted {
            self.held = None;
            // 静音期间没有连续的语音反馈。清掉副本和待确认的判断，保留已确认的限速。
            self.set_rate(self.rate.muted());
        }
    }

    pub fn set_voice_targets(&mut self, available: bool) {
        if available {
            self.set_rate(voice::Rate::start(crate::now()));
        } else {
            self.held = None;
            self.set_rate(voice::Rate::default());
        }
        // 只有首位收听者加入或最后一位离开才会调用，切换时不要发送上一段的语音。
        let mut inbox = self.inbox.lock().unwrap();
        self.gates.invalidate_capture();
        inbox.voice_targets = available;
    }

    pub fn voice_feedback(&mut self, feedback: VoiceFeedback, bulk_constrained: bool) {
        self.set_rate(self.rate.next(crate::now(), feedback, bulk_constrained));
    }

    fn set_rate(&mut self, rate: voice::Rate) {
        if self.rate.encoder_kbps() != rate.encoder_kbps() {
            self.inbox.lock().unwrap().voice_kbps = Some(rate.encoder_kbps());
        }
        if rate.copies() == 0 || rate.paired() != self.rate.paired() {
            self.previous = Default::default();
        }
        self.rate = rate;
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

    fn valid(&self, frame: &Encoded) -> bool {
        if self.gates.generation() != frame.generation {
            return false;
        }
        if frame.deadline <= crate::now() {
            self.gates.drop_frame();
            return false;
        }
        true
    }

    fn packet(&mut self, frame: Encoded, pair: bool) -> Option<Encoded> {
        if !pair {
            return Some(frame);
        }
        if !self.valid(&frame) {
            return None;
        }
        let Some(first) = self.held.take().filter(|f| self.valid(f)) else {
            self.held = Some(frame);
            return None;
        };
        Some(self.bundle(first, Some(frame)))
    }

    fn remember(&mut self, frame: Encoded) {
        self.previous.rotate_right(1);
        self.previous[0] = Some(frame);
    }

    fn bundle(&mut self, mut first: Encoded, second: Option<Encoded>) -> Encoded {
        let copies = self.rate.copies();
        let packed = first.pack(second.as_ref(), &self.previous[..copies]);
        if packed.is_none() && second.is_some() {
            // 两个新帧不能合并。先发原帧，下一帧仍可参与后续合包。
            self.held = second;
            return first;
        }
        if copies > 0 {
            self.remember(first.clone());
            if let Some(next) = second {
                self.remember(next);
            }
        }
        // 时间戳指向最早的副本，发送时限仍取第一个新帧。
        if let Some((timestamp, data)) = packed {
            first.timestamp = timestamp;
            first.data = data;
        }
        first
    }

    // 说话结束时可能不会再收到下一帧。给房间线程和网络发送留出余量，及时单发尾帧。
    async fn tail(held: Option<&Encoded>) {
        let Some(frame) = held else {
            return std::future::pending().await;
        };
        tokio::time::sleep_until((frame.deadline - SEND_MARGIN).into()).await;
    }

    fn input(&mut self, mut frame: Encoded) -> Option<Input<'static>> {
        if !self.valid(&frame) {
            return None;
        }
        if !self.rate.paired() && self.rate.copies() > 0 {
            frame = self.bundle(frame, None);
        }
        Some(Input::Audio {
            kind: AudioKind::Microphone,
            timestamp: frame.timestamp,
            deadline: frame.deadline,
            data: frame.data,
        })
    }

    pub async fn next(&mut self) -> Change {
        if self.handle.is_none() {
            return std::future::pending().await;
        }
        loop {
            let pair = self.rate.paired();
            let next = if !pair && self.held.is_some() {
                self.held.take()
            } else {
                tokio::select! {
                    Some(frame) = self.encoded.recv() => self.packet(frame, pair),
                    () = Self::tail(self.held.as_ref()) => self.held.take(),
                    Ok(()) = self.status.changed() => return Change::Status,
                }
            };
            if let Some(input) = next.and_then(|frame| self.input(frame)) {
                return Change::Frame(input);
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

#[test]
fn a_voice_pair_cannot_cross_capture_sessions() {
    let mut state = MemberState::new("voice", false, false).unwrap();
    let mut audio = Audio::open(Mode::Off, &AudioSettings::default(), &state).unwrap();
    let mic = |generation, timestamp| Encoded {
        generation,
        timestamp,
        deadline: Instant::now() + Duration::from_secs(1),
        copy_until: Instant::now() + Duration::from_secs(1),
        data: Bytes::from_static(&[0, 1]),
    };
    assert!(
        audio
            .packet(mic(audio.gates.generation(), 0), true)
            .is_none()
    );
    // 静音切断未确认的拥塞判断。再次开麦要重新取得连续反馈。
    use bork_core::room::VoicePressure;
    let pressure = |value| VoiceFeedback {
        best: value,
        worst: value,
        ..Default::default()
    };
    audio.voice_feedback(pressure(VoicePressure::Queued), false);
    assert!(matches!(audio.rate, voice::Rate::Delayed { .. }));
    state.muted = true;
    audio.set_muted(&state);
    assert!(audio.held.is_none());
    assert!(matches!(audio.rate, voice::Rate::Full));
    state.muted = false;
    audio.set_muted(&state);
    let generation = audio.gates.generation();
    assert!(audio.packet(mic(generation, 480), true).is_none());
    // 设备重开时没有静音切换。旧录音仍须失效，已暂存的一帧也不能合并。
    audio.gates.invalidate_capture();
    assert!(!audio.valid(&mic(generation, 480)));
    let generation = audio.gates.generation();
    assert_eq!(generation & 1, 0);
    assert!(audio.packet(mic(generation, 960), true).is_none());
    // 设备失效由回调线程先行静音，状态通知可能晚于下一次录音。
    audio.gates.mute_capture();
    audio.gates.set(false, false);
    assert!(
        audio
            .packet(mic(audio.gates.generation(), 1440), true)
            .is_none()
    );
    audio.voice_feedback(pressure(VoicePressure::Saturated), false);
    state.muted = true;
    audio.set_muted(&state);
    assert!(audio.rate.paired());
    let before = mic(audio.gates.generation(), 1920);
    audio.set_voice_targets(false);
    assert!(!audio.valid(&before));
    assert_eq!(audio.gates.generation() & 1, 1);
    assert!(audio.held.is_none());
    assert!(!audio.rate.paired());

    state.muted = false;
    audio.set_muted(&state);
    audio.voice_feedback(
        VoiceFeedback {
            missing: 9,
            ..Default::default()
        },
        false,
    );
    assert_eq!(audio.rate.copies(), 2);
    let generation = audio.gates.generation();
    audio.bundle(mic(generation, 0), None);
    let second = mic(generation, 480);
    let deadline = second.deadline;
    let combined = audio.bundle(second, None);
    assert_eq!(combined.timestamp, 0);
    assert_eq!(combined.deadline, deadline);
    assert_eq!(audio.bundle(mic(generation, 960), None).timestamp, 0);
    audio.voice_feedback(
        VoiceFeedback {
            missing: 14,
            ..Default::default()
        },
        false,
    );
    assert_eq!(audio.bundle(mic(generation, 1440), None).timestamp, 0);
    audio.previous[2].as_mut().unwrap().copy_until = Instant::now();
    assert_eq!(audio.bundle(mic(generation, 1920), None).timestamp, 960);
    assert_eq!(
        audio.bundle(mic(generation + 1, 2400), None).timestamp,
        2400
    );
    state.muted = true;
    audio.set_muted(&state);
    assert!(audio.previous.iter().all(Option::is_none));
    assert!(matches!(audio.rate, voice::Rate::Full));

    // 进入窄带后两个新帧共用包头，只保留预算容许的副本。
    state.muted = false;
    audio.set_muted(&state);
    let generation = audio.gates.generation();
    audio.voice_feedback(
        VoiceFeedback {
            missing: 6,
            ..pressure(VoicePressure::Saturated)
        },
        false,
    );
    assert_eq!(audio.rate.encoder_kbps(), 14);
    assert!(audio.packet(mic(generation, 0), true).is_none());
    assert_eq!(
        audio.packet(mic(generation, 480), true).unwrap().timestamp,
        0
    );
    let primary = mic(generation, 960);
    let deadline = primary.deadline;
    assert!(audio.packet(primary, true).is_none());
    let packet = audio.packet(mic(generation, 1440), true).unwrap();
    assert_eq!(packet.timestamp, 480);
    assert_eq!(packet.deadline, deadline);
    audio.voice_feedback(VoiceFeedback::default(), false);
    assert!(audio.rate.paired());
    assert_eq!(audio.rate.copies(), 0);
    assert!(audio.previous.iter().all(Option::is_none));
    audio.voice_feedback(
        VoiceFeedback {
            missing: 6,
            ..Default::default()
        },
        false,
    );
    assert_eq!(audio.rate.copies(), 1);
    state.muted = true;
    audio.set_muted(&state);
    assert!(audio.previous.iter().all(Option::is_none));
    assert!(audio.rate.paired());
    assert_eq!(audio.rate.copies(), 0);
}
