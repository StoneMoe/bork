use super::*;
use bytes::{Buf, BufMut};

pub const MAX_CHUNK: usize = 256 * 1024;
const MAX_BUFFERED: usize = 4 * 1024 * 1024;
pub const MAX_AGE: Duration = Duration::from_millis(750);
const HEADER: usize = 23;
const FRAGMENT: usize = protocol::MEDIA_PAYLOAD - HEADER;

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

// 旧版快照从档次开始。扩展快照使用独立标记，允许两条有序通道先后到达。
const CODEC_STATE: u8 = 0x80;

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

#[derive(Default)]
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
    codecs: Option<VideoCodecs>,
) -> Bytes {
    let mut out = Vec::with_capacity(43 + targets.len() * 16);
    if let Some(codecs) = codecs {
        out.put_u8(CODEC_STATE | codecs.available | codecs.failed << 2);
    }
    if let Some(Screen {
        stream,
        format,
        paused,
    }) = screen
    {
        // 旧端需要能列出共享并发起观看。实际发包前还会检查观看能力。
        let profile = if codecs.is_none() && !format.profile.is_h264() {
            Profile::Main
        } else {
            format.profile
        };
        out.put_u8(profile as u8);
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
    let (codecs, body) = match body.split_first()? {
        (&tag, rest) if tag & CODEC_STATE != 0 => (VideoCodecs::decode(tag ^ CODEC_STATE)?, rest),
        (&(0..=2), _) => (VideoCodecs::default(), body),
        _ => return None,
    };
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

    pub(super) fn fragments(&self) -> impl Iterator<Item = Bytes> + '_ {
        let m = self.meta;
        self.data
            .chunks(FRAGMENT)
            .enumerate()
            .map(move |(index, data)| {
                let mut out = Vec::with_capacity(HEADER + data.len());
                out.put_u8(u8::from(m.key));
                out.put_u16(index as u16);
                out.put_u64(m.timestamp);
                out.put_u32(m.duration);
                out.put_u32(self.data.len() as u32);
                out.put_u16(m.width);
                out.put_u16(m.height);
                out.extend_from_slice(data);
                Bytes::from(out)
            })
    }
}

pub(super) struct Fragment<'a> {
    meta: VideoMeta,
    total: usize,
    index: usize,
    data: &'a [u8],
}

impl<'a> Fragment<'a> {
    pub(super) fn parse(format: VideoFormat, mut body: &'a [u8]) -> Option<Self> {
        if body.len() <= HEADER || body[0] > 1 {
            return None;
        }
        let key = body.get_u8() == 1;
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
        if !meta.valid(format)
            || !(1..=MAX_CHUNK).contains(&total)
            || body.len() != total.checked_sub(index * FRAGMENT)?.min(FRAGMENT)
        {
            return None;
        }
        Some(Self {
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
}

impl PartialFrame {
    fn new(now: Instant, frag: &Fragment<'_>) -> Self {
        let count = frag.total.div_ceil(FRAGMENT);
        Self {
            meta: frag.meta,
            data: vec![0; frag.total],
            expires: now + MAX_AGE,
            seen: vec![false; count],
            left: count,
        }
    }

    fn insert(&mut self, frag: Fragment<'_>) -> bool {
        if self.data.len() != frag.total || self.meta != frag.meta || self.seen[frag.index] {
            return false;
        }
        let start = frag.index * FRAGMENT;
        self.data[start..start + frag.data.len()].copy_from_slice(frag.data);
        self.seen[frag.index] = true;
        self.left -= 1;
        self.left == 0
    }
}

#[derive(Default)]
pub(super) struct Assembly {
    pending: BTreeMap<(PeerId, u32), PartialFrame>,
    last: BTreeMap<PeerId, u32>,
}

impl Assembly {
    pub fn forget(&mut self, id: PeerId) {
        self.pending.retain(|(owner, _), _| *owner != id);
        self.last.remove(&id);
    }

    pub fn expire(&mut self, now: Instant) {
        self.pending.retain(|_, f| f.expires > now);
    }

    fn allocate(&mut self, id: PeerId, unit: u32, now: Instant, frag: &Fragment<'_>) -> bool {
        self.expire(now);
        let mut frames = self.pending.range((id, 0)..=(id, u32::MAX));
        if let Some((&first, _)) = frames.next()
            && frames.next().is_some()
        {
            if first.1 >= unit {
                return false;
            }
            self.pending.remove(&first);
        }
        let retained = self.pending.values().map(|f| f.data.len()).sum::<usize>();
        if retained + frag.total > MAX_BUFFERED {
            return false;
        }
        self.pending
            .insert((id, unit), PartialFrame::new(now, frag));
        true
    }

    pub fn insert(
        &mut self,
        id: PeerId,
        unit: u32,
        now: Instant,
        frag: Fragment<'_>,
    ) -> Option<VideoChunk> {
        let last = self.last.get(&id).copied().unwrap_or(0);
        if unit <= last || (!frag.meta.key && last == 0) {
            return None;
        }
        let key = (id, unit);
        if !self.pending.contains_key(&key) && !self.allocate(id, unit, now, &frag) {
            return None;
        }
        let frame = self.pending.get_mut(&key)?;
        if frame.expires <= now || !frame.insert(frag) {
            return None;
        }
        let frame = self.pending.remove(&key)?;
        // 缺帧后 P 帧所依赖的参考图像不完整。下一帧 IDR 自带恢复解码需要的参数。
        if !frame.meta.key && unit != last + 1 {
            return None;
        }
        self.last.insert(id, unit);
        self.pending
            .retain(|&(owner, n), _| owner != id || n > unit);
        Some(VideoChunk {
            meta: frame.meta,
            data: frame.data.into(),
        })
    }
}
