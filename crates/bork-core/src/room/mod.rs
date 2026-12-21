//! 一个 Room 对应一次入房。宿主提供单调时间和随机种子，并按输出执行 I/O。
mod client;
mod discovery;
mod file;
mod link;
mod reliable;
mod routing;
mod sessions;
mod streams;
mod topology;
mod video;

use crate::{
    Invite,
    protocol::{self, PeerId, RoomKeys},
};
use bytes::Bytes;
use chacha20::ChaCha20Rng;
use rand_core::SeedableRng;
use std::collections::{BTreeMap, BTreeSet};
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::{Duration, Instant};

pub use client::{Capability, ClientInfo};
pub use discovery::{Candidate, Hint, Source, public_endpoint};
use discovery::{PROBE_INTERVAL, normalize, valid_address};
pub use file::{
    BLOCK, FileCommand, FileError, FileIo, FileResult, FileStatus, MAX_FILE_BYTES, Transfer,
    TransferId,
};
pub use link::UploadProbe;
use link::{Link, Outbound, PING_INTERVAL};
use reliable::{Channel, Reliable};
pub use streams::{AudioKind, AudioPacket, ScreenPaths};
pub use video::MAX_AGE as VIDEO_MAX_AGE;
pub use video::{MAX_CHUNK, Profile, Screen, VideoChunk, VideoCodecs, VideoFormat, VideoMeta};

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct MemberState {
    nickname: String,
    pub muted: bool,
    pub playback_muted: bool,
}

impl MemberState {
    pub fn new(name: &str, muted: bool, playback_muted: bool) -> Option<Self> {
        let name = name.trim();
        if name.chars().count() > 32 || name.chars().any(char::is_control) {
            return None;
        }
        Some(Self {
            nickname: name.into(),
            muted,
            playback_muted,
        })
    }

    pub fn nickname(&self) -> &str {
        &self.nickname
    }

    fn encode(&self) -> Bytes {
        let mut body = Vec::with_capacity(1 + self.nickname.len());
        body.push(u8::from(self.muted) | u8::from(self.playback_muted) << 1);
        body.extend_from_slice(self.nickname.as_bytes());
        body.into()
    }

    fn decode(body: &[u8]) -> Option<Self> {
        let (&flags, name) = body.split_first()?;
        let name = str::from_utf8(name).ok()?;
        if flags > 3 || name.trim() != name {
            return None;
        }
        Self::new(name, flags & 1 != 0, flags & 2 != 0)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Path {
    Direct(SocketAddr),
    Bridge { via: PeerId, target: PeerId },
}

impl Path {
    pub fn direct(self) -> bool {
        matches!(self, Self::Direct(_))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Delivery {
    Control,
    Low,
    Prediction,
    Voice(Instant),
    Microphone(Instant),
    Video(Instant),
}

pub enum Input<'a> {
    Packet {
        from: SocketAddr,
        data: &'a [u8],
    },
    Hint(Hint),
    Tracker(Vec<SocketAddr>),
    Addresses(Vec<SocketAddr>),
    Member(MemberState),
    Audio {
        kind: AudioKind,
        timestamp: u32,
        data: Bytes,
        deadline: Instant,
    },
    Screen(Option<VideoFormat>),
    PauseScreen,
    Watch(Option<PeerId>),
    WatchWithCodecs(PeerId, VideoCodecs),
    Video(VideoChunk),
    File(TransferId, Result<FileResult, FileError>),
    Tick,
    Leave,
}

#[derive(Debug)]
pub enum Action {
    Send {
        to: SocketAddr,
        packet: Bytes,
        delivery: Delivery,
    },
    SendVideo {
        targets: Arc<[SocketAddr]>,
        packet: Bytes,
        deadline: Instant,
    },
    Changed,
    VoiceTargets(bool), // 语音扇出从空变为非空或反向变化时通知宿主。
    RequestKeyFrame,
    Forget(PeerId),
    FileIo(TransferId, FileIo),
    Audio(AudioPacket),
    Video {
        source: PeerId,
        screen: Screen,
        unit: u32,
        chunk: VideoChunk,
    },
}

type Actions = Vec<Action>;

#[derive(Clone, Debug)]
pub struct Member {
    pub id: PeerId,
    pub session_id: [u8; 16],
    pub state: MemberState,
    pub client: Option<ClientInfo>,
    pub screen: Option<Screen>,
    pub path: Path,
    pub rtt: Option<Duration>,
}

#[derive(Default)]
struct Peer {
    active: Option<Link>,
    pending: Option<Link>,
    member: MemberState,
    screen: Option<Screen>,
    viewing: video::Viewing,
    client: Option<ClientInfo>,
    neighbors: BTreeSet<PeerId>,
    expires: Option<Instant>,
    forward_to: Vec<PeerId>,
    reliable: Reliable,
}

impl Peer {
    fn supports(&self, capability: Capability) -> bool {
        self.client
            .as_ref()
            .is_some_and(|client| client.supports(capability))
    }

    fn decoders(&self) -> VideoCodecs {
        if self.supports(Capability::ScreenCodecs) {
            self.viewing.codecs
        } else {
            VideoCodecs::default()
        }
    }

    fn path(&self) -> Option<Path> {
        self.active
            .as_ref()
            .filter(|link| link.rtt.is_some())
            .map(Link::path)
    }

    fn direct(&self) -> Option<SocketAddr> {
        match self.path()? {
            Path::Direct(addr) => Some(addr),
            _ => None,
        }
    }

    fn claims(&self, target: PeerId, now: Instant) -> bool {
        self.expires.is_some_and(|until| until > now) && self.neighbors.contains(&target)
    }

    fn reset_session(&mut self) {
        self.reliable = Reliable::default();
        self.member = MemberState::default();
        self.screen = None;
        self.viewing = video::Viewing::default();
        self.client = None;
        self.forward_to.clear();
        self.neighbors.clear();
        self.expires = None;
    }
}

pub struct Room {
    local: PeerId,
    state: MemberState,
    streams: streams::Streams,
    files: Vec<file::Entry>,
    keys: RoomKeys,
    rng: ChaCha20Rng,
    now: Instant,
    peers: BTreeMap<PeerId, Peer>,
    local_addresses: BTreeSet<SocketAddr>,
    hints: BTreeMap<SocketAddr, Candidate>,
    predictions: u64,
    probe_packet: [u8; protocol::PROBE_SIZE],
    next_probe: Instant,
    next_hint: Option<Instant>,
    next_ping: Instant,
    next_topology: Instant,
    next_reliable: Option<Instant>,
    reliable_cursor: usize,
    fanout: BTreeMap<PeerId, Vec<PeerId>>,
    fanout_at: Instant,
    fanout_dirty: bool,
    outbound: Vec<Outbound>,
}

impl Room {
    pub fn new(invite: &Invite, local: PeerId, random_seed: [u8; 32], now: Instant) -> Self {
        let keys = RoomKeys::derive(invite);
        Self {
            local,
            state: MemberState::default(),
            streams: streams::Streams::default(),
            files: Vec::new(),
            probe_packet: keys.probe(local),
            keys,
            rng: ChaCha20Rng::from_seed(random_seed),
            now,
            peers: BTreeMap::new(),
            local_addresses: BTreeSet::new(),
            hints: BTreeMap::new(),
            predictions: 0,
            next_probe: now + PROBE_INTERVAL,
            next_hint: None,
            next_ping: now + PING_INTERVAL,
            next_topology: now + topology::REFRESH,
            next_reliable: None,
            reliable_cursor: 0,
            fanout: BTreeMap::new(),
            fanout_at: now,
            fanout_dirty: false,
            outbound: vec![],
        }
    }

    pub fn members(&self) -> impl Iterator<Item = Member> + '_ {
        self.peers.iter().filter_map(|(&id, peer)| {
            let link = peer.active.as_ref()?;
            Some(Member {
                id,
                session_id: *link.hello().session_id(),
                state: peer.member.clone(),
                client: peer.client.clone(),
                screen: peer.screen,
                path: link.path(),
                rtt: link.rtt,
            })
        })
    }

    /// 用已有 Ping 格式测量下一跳的额外往返延迟，同一路径只保留一个发送采样。
    pub fn upload_probe(&mut self, now: Instant, to: SocketAddr) -> Option<UploadProbe> {
        let peer = self.peers.values_mut().find(|p| p.direct() == Some(to))?;
        peer.active.as_mut()?.upload_probe(now)
    }

    pub fn hints(&self) -> &BTreeMap<SocketAddr, Candidate> {
        &self.hints
    }
    pub fn prediction_rounds(&self) -> u64 {
        self.predictions
    }

    pub fn handle(&mut self, now: Instant, input: Input<'_>, out: &mut Vec<Action>) {
        self.now = now;
        match input {
            Input::Packet { from, data } => self.packet(Path::Direct(normalize(from)), data, out),
            Input::Hint(hint) => self.add_hint(hint, out),
            Input::Tracker(addrs) => self.tracker_hints(addrs),
            Input::Addresses(addrs) => self.set_addresses(addrs),
            Input::Member(state) => self.update_member(state),
            Input::Audio {
                kind,
                timestamp,
                data,
                deadline,
            } => self.send_audio(kind, timestamp, data, deadline, out),
            Input::Screen(format) => self.set_screen(format, out),
            Input::PauseScreen => self.pause_screen(out),
            Input::Watch(owner) => self.watch(owner, VideoCodecs::default()),
            Input::WatchWithCodecs(owner, codecs) => self.watch(Some(owner), codecs),
            Input::Video(frame) => self.send_video(frame, out),
            Input::File(id, result) => self.file_result(id, result, out),
            Input::Tick => self.tick(out),
            Input::Leave => return self.leave(out),
        }
        self.flush_outbound(out);
        if self.next_topology <= now {
            self.publish_topology();
        }
        if self.fanout_dirty {
            self.publish_fanout(out);
            self.refresh_viewers(out);
        }
        if self.next_reliable.is_some_and(|when| now >= when) {
            self.poll_reliable(out);
        }
    }

    pub fn next_deadline(&self) -> Instant {
        let due = self.next_ping.min(self.next_probe).min(self.next_topology);
        let due = self.next_hint.map_or(due, |when| when.min(due));
        self.next_reliable.map_or(due, |when| when.min(due))
    }

    fn tick(&mut self, out: &mut Actions) {
        if self.now >= self.next_ping {
            self.expire(out);
            self.expire_files(out);
            self.streams.video.expire(self.now);
            self.resume_screen(out);
            for peer in self.peers.values_mut() {
                for link in peer.active.iter_mut().chain(&mut peer.pending) {
                    link.ping(self.now, &mut self.outbound);
                }
            }
            self.next_ping = self.now + PING_INTERVAL;
        }
        if self.next_hint.is_some_and(|when| self.now >= when) {
            self.probe_hints(out);
        }
        if self.now >= self.next_probe {
            self.predict(out);
            self.probe_bridges(out);
            for peer in self.peers.values_mut() {
                if let Some(link) = &mut peer.pending {
                    link.retry(self.now, &mut self.outbound);
                }
            }
            self.next_probe = self.now + PROBE_INTERVAL;
        }
    }

    fn set_addresses(&mut self, addrs: Vec<SocketAddr>) {
        let addresses = addrs
            .into_iter()
            .map(normalize)
            .filter(|a| valid_address(*a))
            .collect();
        if self.local_addresses == addresses {
            return;
        }
        self.local_addresses = addresses;
        self.hints.retain(|a, _| !self.local_addresses.contains(a));
        self.next_topology = self.now;
    }

    fn update_member(&mut self, state: MemberState) {
        if self.state == state {
            return;
        }
        let encoded = state.encode();
        self.state = state;
        for peer in self.peers.values_mut().filter(|p| p.path().is_some()) {
            peer.reliable.queue(Channel::Member, encoded.clone());
        }
        self.next_reliable = Some(self.now);
    }

    fn changed(&mut self, out: &mut Actions) {
        self.next_topology = self.now;
        self.fanout_dirty = true;
        out.push(Action::Changed);
    }
}
