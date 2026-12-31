//! 每片有独立的校验依据，网络仍按较小的块传输。
use super::*;
use sha2::{Digest, Sha256};

pub(super) const MANIFEST: u16 = u16::MAX;
pub(super) const HAVE_BATCH: usize = 16;
pub(super) const MAX_LANES: usize = 3;

pub(super) fn piece_count(size: u64) -> usize {
    size.div_ceil(PIECE as u64) as usize
}

// 清单一次收齐后才能校验，按它占用的数据块数预留时间。
pub(super) fn manifest_limit(size: u64) -> u64 {
    let blocks = (piece_count(size) * 32).div_ceil(BLOCK);
    BLOCK_LIMIT * blocks.max(1) as u64
}

// 只用一次入房的成员标识分散起点。其他人不下载或中途离开时，仍可继续遍历全部分片。
fn first_piece(count: usize, local: PeerId, others: impl Iterator<Item = PeerId>) -> u16 {
    let mut rank = 0;
    let mut total = 1;
    for peer in others {
        rank += usize::from(peer < local);
        total += 1;
    }
    // 人数多于片数时仍均匀分配起点，避免大家碰巧从同一片开始。
    if total > 1 {
        return (rank * count / total) as u16;
    }
    let id = local.as_bytes();
    u16::from_be_bytes([id[0], id[1]])
}

// 首选片不可用时，各自按不同步长继续找片。步长和片数互质，绕一圈能检查所有片。
fn piece_stride(count: usize, seed: u16) -> u16 {
    let mut step = (usize::from(seed) * 2 + 1) % count.max(1);
    loop {
        let (mut a, mut b) = (count, step);
        while b != 0 {
            (a, b) = (b, a % b);
        }
        if a <= 1 {
            return step as u16;
        }
        step += 1;
    }
}

pub(super) fn piece_offset(index: u16) -> u64 {
    u64::from(index) * PIECE as u64
}
pub(super) fn contains(bits: &[u8], index: u16) -> bool {
    bits.get(usize::from(index / 8))
        .is_some_and(|b| b & (1 << (index % 8)) != 0)
}
pub(super) fn set_piece(bits: &mut [u8], index: u16) -> bool {
    let byte = &mut bits[usize::from(index / 8)];
    let bit = 1 << (index % 8);
    let changed = *byte & bit == 0;
    *byte |= bit;
    changed
}

pub(super) enum Pieces {
    All,
    Partial(Vec<u8>),
}
impl Pieces {
    fn has(&self, index: u16) -> bool {
        match self {
            Self::All => true,
            Self::Partial(bits) => contains(bits, index),
        }
    }
}

pub(super) struct Download {
    pub manifest: Option<Bytes>,
    pub verified: Vec<u8>,
    pub requests: Vec<Request>,
    pub excluded: BTreeMap<PeerId, FileError>, // 仅本轮下载跳过出错的来源。
    pub cursor: u16,
    pub stride: u16,
    pub advertised: bool,
    pub pending: Vec<u16>,
    pub announced: Instant,
}
impl Download {
    pub fn can_assign(&self, info: &Transfer) -> bool {
        if self.manifest.is_none() {
            return self.requests.is_empty();
        }
        // 只有末片可以短于 PIECE，即使它最先完成也能由已写字节数得到片数。
        let remaining = piece_count(info.size) - piece_count(info.transferred);
        self.requests.len() < MAX_LANES.min(remaining)
    }

    pub fn new(
        size: u64,
        local: PeerId,
        others: impl Iterator<Item = PeerId>,
        now: Instant,
    ) -> Box<Self> {
        let id = local.as_bytes();
        let count = piece_count(size);
        Box::new(Self {
            manifest: None,
            verified: vec![0; count.div_ceil(8)],
            requests: vec![],
            excluded: BTreeMap::new(),
            cursor: first_piece(count, local, others),
            stride: piece_stride(count, u16::from_be_bytes([id[2], id[3]])),
            advertised: false,
            pending: vec![],
            announced: now,
        })
    }
    pub fn accept_manifest(&mut self, size: u64, root: [u8; 32], bytes: Bytes) -> bool {
        if bytes.len() != piece_count(size) * 32 || Sha256::digest(&bytes)[..] != root {
            return false;
        }
        self.manifest = Some(bytes);
        true
    }
    pub fn ready_write(&mut self) -> Option<FileIo> {
        let manifest = self.manifest.as_ref()?;
        let r = self
            .requests
            .iter_mut()
            .find(|r| matches!(r.state, State::Ready(_)))?;
        let State::Ready(data) = std::mem::replace(&mut r.state, State::Writing) else {
            unreachable!()
        };
        let start = usize::from(r.index) * 32;
        Some(FileIo::WritePiece {
            offset: piece_offset(r.index),
            data,
            expected: manifest[start..start + 32].try_into().unwrap(),
        })
    }
    pub fn take_writer(&mut self) -> Option<Request> {
        let at = self
            .requests
            .iter()
            .position(|r| matches!(r.state, State::Writing))?;
        Some(self.requests.swap_remove(at))
    }
    pub fn request_from(&self, peer: PeerId) -> bool {
        self.requests
            .iter()
            .any(|r| r.peer == peer && r.wire.is_some())
    }
}

pub(super) struct Request {
    pub peer: PeerId,
    pub wire: Option<TransferId>, // 来源离开后，已收齐的片仍可在本机校验和写入。
    pub index: u16,
    pub updated: Instant,
    pub state: State,
}
pub(super) enum State {
    Manifest,
    Receiving { data: Vec<u8>, received: u8 },
    Ready(Bytes),
    Writing,
}
impl Request {
    pub fn new(peer: PeerId, id: TransferId, index: u16, now: Instant) -> Self {
        let state = if index == MANIFEST {
            State::Manifest
        } else {
            State::Receiving {
                data: vec![],
                received: 0,
            }
        };
        Self {
            peer,
            wire: Some(id),
            index,
            updated: now,
            state,
        }
    }
    pub fn pending(&self) -> bool {
        matches!(self.state, State::Manifest | State::Receiving { .. })
    }

    pub fn stalled(&self, now: Instant, size: u64, progress: Option<Instant>) -> bool {
        let (idle, limit) = match self.state {
            State::Manifest => (BLOCK_TIMEOUT, manifest_limit(size)),
            State::Receiving { .. } if progress.is_some() => (BLOCK_TIMEOUT, BLOCK_LIMIT),
            State::Receiving { .. } => (30, BLOCK_LIMIT),
            _ => return false,
        };
        stalled(now, self.updated, progress, idle, limit)
    }

    pub fn receive(&mut self, size: u64, mut msg: Bytes, now: Instant) -> bool {
        let State::Receiving { data, received } = &mut self.state else {
            return false;
        };
        let Ok(offset) = msg.try_get_u32() else {
            return false;
        };
        let start = piece_offset(self.index);
        let len = (size - start).min(PIECE as u64) as usize;
        let Some(at) = u64::from(offset).checked_sub(start).map(|n| n as usize) else {
            return false;
        };
        if at >= len || !at.is_multiple_of(BLOCK) || msg.len() != (len - at).min(BLOCK) {
            return false;
        }
        let bit = 1 << (at / BLOCK);
        if *received & bit != 0 {
            return false;
        }
        self.updated = now;
        *received |= bit;
        data.resize(len, 0);
        data[at..at + msg.len()].copy_from_slice(&msg);
        if received.count_ones() as usize == len.div_ceil(BLOCK) {
            self.state = State::Ready(std::mem::take(data).into());
        }
        true
    }
}

impl Entry {
    pub(super) fn covered(&self) -> bool {
        if self.sources.values().any(|s| matches!(s, Pieces::All)) {
            return true;
        }
        let count = piece_count(self.info.size);
        if count == 0 || self.sources.is_empty() {
            return false;
        }
        let mut union = vec![0u8; count.div_ceil(8)];
        for source in self.sources.values() {
            if let Pieces::Partial(bits) = source {
                for (a, b) in union.iter_mut().zip(bits) {
                    *a |= *b;
                }
            }
        }
        (0..count as u16).all(|n| contains(&union, n))
    }

    // 完整来源对每一片的可用数贡献相同，只需比较其他下载者已经持有的片。
    pub(super) fn pick_piece(&self, peer: PeerId) -> Option<u16> {
        let d = self.download.as_ref()?;
        if !d.can_assign(&self.info) {
            return None;
        }
        if d.manifest.is_none() {
            return Some(MANIFEST);
        }
        let count = piece_count(self.info.size);
        let available = self.sources.get(&peer)?;
        let mut best = None;
        for n in 0..count {
            let index = ((usize::from(d.cursor) + n * usize::from(d.stride)) % count) as u16;
            if !available.has(index)
                || contains(&d.verified, index)
                || d.requests.iter().any(|r| r.index == index)
            {
                continue;
            }
            let copies = self
                .sources
                .iter()
                .filter(|(id, source)| {
                    matches!(source, Pieces::Partial(bits) if contains(bits, index))
                        && !d.excluded.contains_key(*id)
                })
                .count();
            if copies == usize::from(matches!(available, Pieces::Partial(_))) {
                return Some(index);
            }
            if best.is_none_or(|(fewest, _)| copies < fewest) {
                best = Some((copies, index));
            }
        }
        let (copies, index) = best?;
        // 所有候选片都已有多个接力者时，给原发送者留出上行。
        // 剩下最后一路或仍有稀缺片时继续取片，慢速接力者不会成为必经来源。
        if copies >= 2 && !d.requests.is_empty() && self.card()?.author == peer {
            return None;
        }
        Some(index)
    }
}
