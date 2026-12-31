use super::*;
use bytes::{Buf, BufMut};

pub const MAX_CHUNK: usize = 256 * 1024;
const MAX_BUFFERED: usize = 4 * 1024 * 1024;
// 大帧末片在弱网下可能晚于后面几张小帧。收齐即可交付，不等窗口填满。
const MAX_FRAMES_PER_PEER: usize = 4;
pub const MAX_AGE: Duration = Duration::from_millis(750);
const HEADER: usize = 23;
const FRAGMENT: usize = protocol::MEDIA_PAYLOAD - HEADER;
const PARITY: u8 = 2;

// 静止窗口的关键帧可能只有一片，丢失后很久才有新画面。单片预测帧不逐帧复制。
fn parity_groups(count: usize, key: bool) -> usize {
    if key || count >= 2 {
        count.div_ceil(12)
    } else {
        0
    }
}

fn xor(dst: &mut [u8], src: &[u8]) {
    // 末片不足一个分片的部分按零计算。
    for (byte, other) in dst.iter_mut().zip(src) {
        *byte ^= other;
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Profile {
    Baseline = 1,
    Main = 2,
    Hevc = 3, // HEVC Main，8 位 4:2:0，Annex B。
    Av1 = 4,  // AV1 Main，8 位 4:2:0，带长度的 OBU。
}

impl Profile {
    pub fn is_h264(self) -> bool {
        matches!(self, Self::Baseline | Self::Main)
    }

    fn bit(self) -> u8 {
        match self {
            Self::Hevc => 1,
            Self::Av1 => 2,
            _ => 0,
        }
    }
}

/// H.264 始终作为兼容格式。区分缺少能力和实际失败，后者不在同一次共享内重试。
#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub struct VideoCodecs {
    available: u8,
    failed: u8,
}

impl std::fmt::Debug for VideoCodecs {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("H.264")?;
        for (profile, name) in [(Profile::Hevc, "H.265"), (Profile::Av1, "AV1")] {
            if self.supports(profile) {
                write!(f, "+{name}")?;
            } else if self.failed(profile) {
                write!(f, " ({name} 失败)")?;
            }
        }
        Ok(())
    }
}

impl VideoCodecs {
    pub fn new(hevc: bool, av1: bool) -> Self {
        Self {
            available: u8::from(hevc) | u8::from(av1) << 1,
            failed: 0,
        }
    }

    pub fn supports(self, profile: Profile) -> bool {
        profile.is_h264() || self.available & profile.bit() != 0
    }

    pub fn failed(self, profile: Profile) -> bool {
        self.failed & profile.bit() != 0
    }

    pub fn reject(&mut self, profile: Profile) {
        self.failed |= profile.bit();
        self.available &= !self.failed;
    }

    pub fn remember_failures(&mut self, other: Self) {
        self.failed |= other.failed;
        self.available &= !self.failed;
    }

    pub fn common(self, other: Self) -> Self {
        Self {
            available: self.available & other.available,
            failed: self.failed | other.failed,
        }
    }

    fn decode(bits: u8) -> Option<Self> {
        let available = bits & 3;
        let failed = bits >> 2;
        (failed <= 3 && available & failed == 0).then_some(Self { available, failed })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct VideoFormat {
    pub profile: Profile,
    pub width: u16,
    pub height: u16,
}

fn valid_size(width: u16, height: u16) -> bool {
    (2..=2560).contains(&width)
        && (2..=1440).contains(&height)
        && width.is_multiple_of(2)
        && height.is_multiple_of(2)
}

impl VideoFormat {
    pub fn valid(self) -> bool {
        valid_size(self.width, self.height)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Screen {
    pub stream: [u8; 16],
    pub format: VideoFormat,
    pub paused: bool, // 上行持续拥塞时保留共享和观看选择，暂停发送画面和系统声音。
}

#[derive(Default, PartialEq, Eq)]
pub(super) struct Viewing {
    pub stream: [u8; 16],     // 对方想从本机收看的共享。全零表示不看。
    pub forward: Vec<PeerId>, // 对方要求本机转发其画面和系统声音的目标。
    pub codecs: VideoCodecs,
}

// 共享状态、观看需求和转发分配共用一份全量快照，可靠通道合并更新时不会丢掉其中一项。
pub(super) fn state(
    screen: Option<Screen>,
    watching: [u8; 16],
    targets: &[PeerId],
    codecs: VideoCodecs,
) -> Bytes {
    let mut out = Vec::with_capacity(43 + targets.len() * 16);
    out.put_u8(codecs.available | codecs.failed << 2);
    if let Some(Screen {
        stream,
        format,
        paused,
    }) = screen
    {
        out.put_u8(format.profile as u8);
        out.put_u16(format.width);
        out.put_u16(format.height);
        out.extend_from_slice(&stream);
        out.put_u8(u8::from(paused));
    } else {
        out.extend_from_slice(&[0; 22]);
    }
    out.extend_from_slice(&watching);
    topology::put_assignment(&mut out, targets);
    out.into()
}

pub(super) fn parse_state(body: &[u8], local: PeerId) -> Option<(Option<Screen>, Viewing)> {
    let (&bits, body) = body.split_first()?;
    let codecs = VideoCodecs::decode(bits)?;
    let (base, rest) = body.split_first_chunk::<22>()?;
    let screen = parse_screen(base).ok()?;
    let (&stream, assignment) = rest.split_first_chunk::<16>()?;
    let forward = topology::decode_assignment(assignment, local)?;
    Some((
        screen,
        Viewing {
            stream,
            forward,
            codecs,
        },
    ))
}

fn parse_screen(raw: &[u8; 22]) -> Result<Option<Screen>, ()> {
    if raw == &[0; 22] {
        return Ok(None);
    }
    let mut body = &raw[..21];
    let profile = match body.get_u8() {
        1 => Profile::Baseline,
        2 => Profile::Main,
        3 => Profile::Hevc,
        4 => Profile::Av1,
        _ => return Err(()),
    };
    let format = VideoFormat {
        profile,
        width: body.get_u16(),
        height: body.get_u16(),
    };
    if !format.valid() || body == [0; 16] || raw[21] > 1 {
        return Err(());
    }
    Ok(Some(Screen {
        stream: body.try_into().unwrap(),
        format,
        paused: raw[21] != 0,
    }))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct VideoMeta {
    pub key: bool,
    pub timestamp: u64, // 采集端的微秒时间戳。
    pub duration: u32,  // 微秒。
    pub width: u16,
    pub height: u16,
}

impl VideoMeta {
    fn valid(self, format: VideoFormat) -> bool {
        valid_size(self.width, self.height)
            && self.width <= format.width
            && self.height <= format.height
            && (1..=1_000_000).contains(&self.duration)
            && self.timestamp < (1 << 53) - u64::from(self.duration)
    }
}

#[derive(Clone, Debug)]
pub struct VideoChunk {
    pub meta: VideoMeta,
    pub data: Bytes, // 按当前共享格式编码的一帧，关键帧自带解码配置。
}

impl VideoChunk {
    pub(super) fn valid(&self, format: VideoFormat) -> bool {
        self.meta.valid(format) && (1..=MAX_CHUNK).contains(&self.data.len())
    }

    fn fragment(&self, index: usize, parity: bool, data: &[u8]) -> Bytes {
        let m = self.meta;
        let mut out = Vec::with_capacity(HEADER + data.len());
        out.put_u8(u8::from(m.key) | if parity { PARITY } else { 0 });
        out.put_u16(index as u16);
        out.put_u64(m.timestamp);
        out.put_u32(m.duration);
        out.put_u32(self.data.len() as u32);
        out.put_u16(m.width);
        out.put_u16(m.height);
        out.extend_from_slice(data);
        Bytes::from(out)
    }

    pub(super) fn fragments(&self, protect: bool) -> impl Iterator<Item = (Bytes, bool)> + '_ {
        let data = self.data.chunks(FRAGMENT);
        let groups = if protect {
            parity_groups(data.len(), self.meta.key)
        } else {
            0
        };
        let originals = data
            .enumerate()
            .map(|(i, bytes)| (self.fragment(i, false, bytes), false));
        // 先发原始分片。正常到达时，接收端可在第一个纠错包之前交付整帧。
        // 交错分组，让连续丢失的分片有机会由不同的纠错包恢复。
        let parity = (0..groups).map(move |group| {
            let mut bytes = [0; FRAGMENT];
            for part in self.data.chunks(FRAGMENT).skip(group).step_by(groups) {
                xor(&mut bytes, part);
            }
            let len = self.data.len().min(FRAGMENT);
            (self.fragment(group, true, &bytes[..len]), true)
        });
        originals.chain(parity)
    }
}

pub(super) struct Fragment {
    pub parity: bool,
    meta: VideoMeta,
    total: usize,
    index: usize,
    data: Bytes,
}

impl Fragment {
    pub(super) fn parse(format: VideoFormat, mut body: Bytes) -> Option<Self> {
        if body.len() <= HEADER || body[0] > 3 {
            return None;
        }
        let flags = body.get_u8();
        let key = flags & 1 != 0;
        let parity = flags & PARITY != 0;
        let index = body.get_u16() as usize;
        let timestamp = body.get_u64();
        let duration = body.get_u32();
        let total = body.get_u32() as usize;
        let meta = VideoMeta {
            key,
            timestamp,
            duration,
            width: body.get_u16(),
            height: body.get_u16(),
        };
        if !meta.valid(format) || !(1..=MAX_CHUNK).contains(&total) {
            return None;
        }
        if parity {
            if index >= parity_groups(total.div_ceil(FRAGMENT), key)
                || body.len() != total.min(FRAGMENT)
            {
                return None;
            }
        } else if body.len() != total.checked_sub(index * FRAGMENT)?.min(FRAGMENT) {
            return None;
        }
        Some(Self {
            parity,
            meta,
            total,
            index,
            data: body,
        })
    }
}

struct PartialFrame {
    meta: VideoMeta,
    data: Vec<u8>,
    expires: Instant,
    seen: Vec<bool>,
    left: usize,
    early: Option<(usize, Bytes)>, // 纠错包先于同组原始分片到达时，每帧最多保留一个。
}

impl PartialFrame {
    fn new(now: Instant, frag: &Fragment) -> Self {
        let count = frag.total.div_ceil(FRAGMENT);
        Self {
            meta: frag.meta,
            data: vec![0; frag.total],
            expires: now + MAX_AGE,
            seen: vec![false; count],
            left: count,
            early: None,
        }
    }

    fn insert(&mut self, frag: Fragment) -> bool {
        if self.data.len() != frag.total || self.meta != frag.meta {
            return false;
        }
        if frag.parity {
            return self.repair(frag.index, frag.data);
        }
        if self.seen[frag.index] {
            return false;
        }
        self.write(frag.index, &frag.data)
            || self
                .early
                .take()
                .is_some_and(|(group, data)| self.repair(group, data))
    }

    fn write(&mut self, index: usize, data: &[u8]) -> bool {
        let start = index * FRAGMENT;
        self.data[start..start + data.len()].copy_from_slice(data);
        self.seen[index] = true;
        self.left -= 1;
        self.left == 0
    }

    fn repair(&mut self, group: usize, parity: Bytes) -> bool {
        let groups = parity_groups(self.seen.len(), self.meta.key);
        let mut missing = (group..self.seen.len())
            .step_by(groups)
            .filter(|&i| !self.seen[i]);
        let Some(index) = missing.next() else {
            return false;
        };
        if missing.next().is_some() {
            self.early.get_or_insert((group, parity));
            return false;
        }
        let mut bytes = [0; FRAGMENT];
        bytes[..parity.len()].copy_from_slice(&parity);
        // 未收到的分片在重组缓冲内仍是零，可以一起异或。
        for data in self.data.chunks(FRAGMENT).skip(group).step_by(groups) {
            xor(&mut bytes, data);
        }
        let len = (self.data.len() - index * FRAGMENT).min(FRAGMENT);
        self.write(index, &bytes[..len])
    }
}

#[derive(Default)]
pub(super) struct Assembly {
    pending: BTreeMap<(PeerId, u32), Option<PartialFrame>>,
    last: BTreeMap<PeerId, u32>,
}

impl Assembly {
    pub fn forget(&mut self, id: PeerId) {
        self.pending.retain(|(owner, _), _| *owner != id);
        self.last.remove(&id);
    }

    pub fn expire(&mut self, now: Instant) {
        // 释放数据后把帧号留在原来的窗口中，避免迟到的分片和纠错包重新拼出过期画面。
        for frame in self.pending.values_mut() {
            frame.take_if(|f| f.expires <= now);
        }
    }

    fn allocate(&mut self, id: PeerId, unit: u32, now: Instant, frag: &Fragment) -> bool {
        self.expire(now);
        let mut frames = self.pending.range((id, 0)..=(id, u32::MAX));
        if let Some((&first, _)) = frames.next()
            && frames.count() >= MAX_FRAMES_PER_PEER - 1
        {
            if first.1 >= unit {
                return false;
            }
            self.pending.remove(&first);
        }
        // 为每张重组中的画面计入一个可能提前到达的纠错包。
        let retained = self
            .pending
            .values()
            .flatten()
            .map(|f| f.data.len() + protocol::MAX_DATAGRAM)
            .sum::<usize>();
        if retained + frag.total + protocol::MAX_DATAGRAM > MAX_BUFFERED {
            return false;
        }
        self.pending
            .insert((id, unit), Some(PartialFrame::new(now, frag)));
        true
    }

    pub fn insert(
        &mut self,
        id: PeerId,
        screen: Screen,
        unit: u32,
        now: Instant,
        frag: Fragment,
        out: &mut Actions,
    ) {
        let last = self.last.get(&id).copied().unwrap_or(0);
        if unit <= last {
            return;
        }
        let key = (id, unit);
        if !self.pending.contains_key(&key) && !self.allocate(id, unit, now, &frag) {
            return;
        }
        let Some(Some(frame)) = self.pending.get_mut(&key) else {
            return;
        };
        if frame.expires <= now || !frame.insert(frag) {
            return;
        }
        // 关键帧自带解码配置，可以直接跨过缺口。
        if frame.meta.key || (last != 0 && unit == last + 1) {
            self.deliver(id, screen, unit, now, out);
        }
    }

    fn deliver(&mut self, id: PeerId, screen: Screen, first: u32, now: Instant, out: &mut Actions) {
        self.pending
            .retain(|&(owner, n), _| owner != id || n >= first);
        for unit in first..=u32::MAX {
            let Some(Some(frame)) = self.pending.get(&(id, unit)) else {
                break;
            };
            if frame.left != 0 || frame.expires <= now {
                break;
            }
            let frame = self.pending.remove(&(id, unit)).flatten().unwrap();
            self.last.insert(id, unit);
            out.push(Action::Video {
                source: id,
                screen,
                unit,
                chunk: VideoChunk {
                    meta: frame.meta,
                    data: frame.data.into(),
                },
            });
        }
    }
}
