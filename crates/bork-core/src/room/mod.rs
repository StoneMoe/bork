//! 一个 Room 对应一次入房。宿主提供单调时间和随机种子，并按输出执行 I/O。
mod chat;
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

pub use chat::{
    ChatError, ChatImage, ChatMessage, MAX_CHAT_CHARS, MAX_CHAT_IMAGE_BYTES, MAX_CHAT_IMAGE_SIDE,
};
pub use client::{ClientInfo, PROTOCOL_VERSION, UpdateRequired};
pub use discovery::{Candidate, Hint, Source, public_endpoint};
use discovery::{PROBE_INTERVAL, normalize, valid_address};
pub use file::{
    BLOCK, FileCommand, FileError, FileIo, FileResult, FileStatus, MAX_FILE_BYTES, PIECE, Transfer,
    TransferId,
};
use link::{Link, Outbound, PING_INTERVAL};
pub use link::{UploadProbe, VoiceFeedback, VoicePressure};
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
        self.append_to(&mut body);
        body.into()
    }

    fn append_to(&self, body: &mut Vec<u8>) {
        body.push(u8::from(self.muted) | u8::from(self.playback_muted) << 1);
        body.extend_from_slice(self.nickname.as_bytes());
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
    Voice(Instant), // 代转的通话语音不随本机静音清除。
    Microphone(Instant),
    SystemAudio(Instant),
    Video(Instant),
    VideoParity(Instant), // 可舍弃，丢失不影响已发送画面的参考关系。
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
        parity: bool,
    },
    Changed,
    VoiceTargets(bool), // 语音扇出从空变为非空或反向变化时通知宿主。
    VoiceFeedback(VoiceFeedback),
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
    pub client: ClientInfo,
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
    chat: chat::PeerChat,
}

impl Peer {
    // 只有成员通道和心跳可直接使用认证后的链路。业务通道还要等双方确认协议。
    fn transport(&self) -> Option<&Link> {
        self.active.as_ref().filter(|link| link.rtt().is_some())
    }

    // 同一会话暂时失联时仍保留待发消息和撤销通知。实际发送、转发必须再检查路径。
    fn ready(&self) -> bool {
        self.active.is_some()
            && self
                .client
                .as_ref()
                .is_some_and(|c| c.update_required().is_none())
            && self.reliable.introduction_acked()
    }

    fn link(&self) -> Option<&Link> {
        self.transport().filter(|_| self.ready())
    }

    fn path(&self) -> Option<Path> {
        self.link().map(Link::path)
    }

    fn direct(&self) -> Option<SocketAddr> {
        match self.path()? {
            Path::Direct(addr) => Some(addr),
            _ => None,
        }
    }

    fn take_bulk_delay(&mut self, now: Instant) -> Option<(Duration, Duration)> {
        let sample = self.reliable.take_bulk_rtt(now)?;
        let base = self.active.as_ref()?.min_rtt()?;
        Some((base, sample.saturating_sub(base)))
    }

    fn claims(&self, target: PeerId, now: Instant) -> bool {
        self.expires.is_some_and(|until| until > now) && self.neighbors.contains(&target)
    }
}

pub struct Room {
    local: PeerId,
    state: MemberState,
    streams: streams::Streams,
    files: Vec<file::Entry>,
    file_sources: BTreeMap<file::TransferId, file::SharedFile>,
    chat: chat::Chat,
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
    next_recheck: Option<(Instant, bool)>, // 下次复查时刻，以及本轮是否分批发心跳。
    topology: topology::Refresh,
    next_reliable: Option<Instant>,
    reliable_cursor: usize,
    bulk_budget: routing::BulkBudget,
    fanout: BTreeMap<PeerId, Vec<PeerId>>,
    temporary_direct: BTreeMap<PeerId, PeerId>, // 暂时直发的听众及其待确认的转发者。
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
            file_sources: BTreeMap::new(),
            chat: chat::Chat::default(),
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
            next_recheck: None,
            topology: topology::Refresh::new(now),
            next_reliable: None,
            reliable_cursor: 0,
            bulk_budget: routing::BulkBudget::default(),
            fanout: BTreeMap::new(),
            temporary_direct: BTreeMap::new(),
            fanout_dirty: false,
            outbound: vec![],
        }
    }

    fn link(&self, id: PeerId) -> Option<&Link> {
        self.peers.get(&id)?.link()
    }

    pub fn members(&self) -> impl Iterator<Item = Member> + '_ {
        self.peers.iter().filter_map(|(&id, peer)| {
            let link = peer.active.as_ref()?;
            let client = peer.client.as_ref()?;
            let ready = peer.ready();
            if !ready && client.update_required().is_none() {
                return None;
            }
            Some(Member {
                id,
                session_id: *link.hello().session_id(),
                state: peer.member.clone(),
                client: client.clone(),
                screen: peer.screen,
                path: link.path(),
                rtt: link.rtt().filter(|_| ready),
            })
        })
    }

    /// 用已有 Ping 格式测量下一跳的额外往返延迟，同一路径只保留一个发送采样。
    pub fn upload_probe(
        &mut self,
        now: Instant,
        to: SocketAddr,
        call_file: bool,
    ) -> Option<UploadProbe> {
        let peer = self.peers.values_mut().find(|p| p.direct() == Some(to))?;
        let backlog = peer.reliable.bulk_backlog();
        let link = peer.active.as_mut()?;
        let mut probe = link.upload_probe(now, backlog, call_file)?;
        // 等待探测回复时，正文确认可以纠正回程造成的高估。已测得的去程排队不再被旧确认掩盖。
        let threshold = if call_file {
            Duration::from_millis(20)
        } else {
            link::PROBE_GRACE
        };
        if (!call_file || probe.packet.is_none())
            && probe.delay >= threshold
            && let Some(rtt) = peer.reliable.take_bulk_rtt(now)
        {
            probe.delay = probe.delay.min(rtt.saturating_sub(probe.base_rtt));
        }
        if call_file {
            let limit = if probe.base_rtt <= UploadProbe::SHORT_RTT {
                4
            } else {
                14
            };
            let jitter = link.jitter().min(Duration::from_millis(limit));
            probe.delay = probe.delay.saturating_sub(jitter);
        }
        Some(probe)
    }

    /// 返回直连路径的基础 RTT 和低优先级分片确认多用的时间。跨桥确认来自终点，不能估算第一跳。
    pub fn take_bulk_delay(
        &mut self,
        now: Instant,
        to: SocketAddr,
    ) -> Option<(Duration, Duration)> {
        let peer = self.peers.values_mut().find(|p| p.direct() == Some(to))?;
        peer.take_bulk_delay(now)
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
        if self.topology.at <= now {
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
        let due = self.next_ping.min(self.next_probe).min(self.topology.at);
        let due = self.next_recheck.map_or(due, |(when, _)| when.min(due));
        let due = self.next_hint.map_or(due, |when| when.min(due));
        self.next_reliable.map_or(due, |when| when.min(due))
    }

    fn heartbeat(&mut self, from: Instant, spread: bool, overdue_from: Option<Duration>) {
        let step = PING_INTERVAL / 4;
        let start = self.next_ping - PING_INTERVAL;
        // 定时唤醒也可能迟到。一次处理已经到期的组，下一组仍按本轮起点计时。
        let mut next = from + step;
        while next <= self.now {
            next += step;
        }
        let mut check_again = spread;
        for (&id, peer) in &mut self.peers {
            // 同时用两端的标识分组，分散每个成员发出的请求和收到的回复。
            let slot = id.as_bytes()[0].wrapping_sub(self.local.as_bytes()[0]) % 4;
            let delay = step * u32::from(slot);
            let due = if spread { start + delay } else { start };
            let ping = (from..next).contains(&due) || overdue_from.is_some_and(|at| delay >= at);
            for link in peer.active.iter_mut().chain(&mut peer.pending) {
                if ping {
                    link.ping(self.now, &mut self.outbound);
                }
                if link.needs_recheck(self.now) {
                    check_again = true;
                    if !ping {
                        link.recheck(self.now, &mut self.outbound);
                    }
                }
            }
        }
        self.next_recheck = (check_again && next < self.next_ping).then_some((next, spread));
    }

    fn tick(&mut self, out: &mut Actions) {
        if self.now >= self.next_ping {
            self.expire(out);
            self.expire_files(out);
            self.streams.video.expire(self.now);
            self.resume_screen(out);
            // 唤醒可能跨过周期边界。把上一轮未发的组并入新一轮首批，每条路径只探测一次。
            let overdue_from = self
                .next_recheck
                .and_then(|(at, spread)| spread.then_some(at - (self.next_ping - PING_INTERVAL)));
            self.next_ping = self.now + PING_INTERVAL;
            // 本轮中途有人离开也要发完剩余批次。只在周期开始时决定是否分批。
            self.heartbeat(
                self.now,
                self.peers.len() > topology::SMALL_ROOM_PEERS,
                overdue_from,
            );
        } else if let Some((at, spread)) = self.next_recheck.filter(|&(at, _)| at <= self.now) {
            self.heartbeat(at, spread, None);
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
        self.topology.changed(self.now);
    }

    fn update_member(&mut self, state: MemberState) {
        if self.state == state {
            return;
        }
        let encoded = state.encode();
        self.state = state;
        for peer in self.peers.values_mut().filter(|p| {
            p.active.is_some()
                && p.client
                    .as_ref()
                    .is_none_or(|client| client.update_required().is_none())
        }) {
            peer.reliable.queue(Channel::Member, encoded.clone());
        }
        self.next_reliable = Some(self.now);
    }

    fn changed(&mut self, out: &mut Actions) {
        self.topology.changed(self.now);
        self.fanout_dirty = true;
        out.push(Action::Changed);
    }
}
