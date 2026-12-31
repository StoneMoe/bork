use super::*;
use protocol::{Datagram, ReplayWindow, SCREEN_AUDIO, VIDEO, VOICE, VoiceLoss};
use rand_core::Rng;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum AudioKind {
    Microphone,
    System,
}

#[derive(Debug)]
pub struct AudioPacket {
    pub source: PeerId,
    pub kind: AudioKind,
    pub stream: [u8; 16],
    pub sequence: u64,
    pub timestamp: u32, // 48 kHz 采样位置。
    pub data: Bytes,
    pub received: Instant,
}

type ReplayKey = (PeerId, [u8; 16], u8);

#[derive(Clone, Copy, Default)]
pub struct ScreenPaths {
    pub copies: usize,
    pub max_extra_rtt: Option<Duration>, // 还有第一跳未确认共享参数或缺少延迟样本时为空。
}

impl ScreenPaths {
    pub fn stable(self) -> bool {
        self.max_extra_rtt
            .is_some_and(|d| d <= Duration::from_millis(20))
    }
}

#[derive(Default)]
pub(super) struct Streams {
    pub screen: Option<Screen>,
    resume_at: Option<Instant>, // 本次共享预计或最近一次恢复的时刻。
    pub video: video::Assembly,
    watching: Option<(PeerId, [u8; 16])>,
    decoders: VideoCodecs,
    pub viewers: BTreeMap<PeerId, Vec<PeerId>>, // 本机共享的直发对象及各自的转发目标。
    voice_seq: u64,
    screen_seq: u64,
    chunk_id: u32,
    // DTX 静音期间也要保留窗口，否则旧语音包会被当成新流。
    seen: BTreeMap<ReplayKey, (ReplayWindow, Instant)>,
}

impl Streams {
    // 暂停时仍有常规心跳和文件发送反馈。只观察实际分发共享的第一跳。
    pub fn observe_screen_path(&mut self, id: PeerId, link: &Link, now: Instant) {
        if self.screen.is_some_and(|s| s.paused)
            && self.viewers.contains_key(&id)
            && link
                .extra_rtt()
                .is_some_and(|delay| delay > Duration::from_millis(20))
            && let Some(at) = &mut self.resume_at
        {
            *at = (*at).max(now + Duration::from_secs(3));
        }
    }

    pub fn state_for(&self, id: PeerId) -> Bytes {
        let (watch, codecs) = self
            .watching
            .filter(|(owner, _)| id == *owner)
            .map(|(_, stream)| (stream, self.decoders))
            .unwrap_or_default();
        let targets = self.viewers.get(&id).map_or(&[][..], Vec::as_slice);
        video::state(self.screen, watch, targets, codecs)
    }

    fn needs_keyframe(
        &self,
        id: PeerId,
        peer: &Peer,
        screen: Option<Screen>,
        viewing: &video::Viewing,
    ) -> bool {
        if self.screen.is_none_or(|s| {
            s.stream != viewing.stream || s.paused || !viewing.codecs.supports(s.format.profile)
        }) {
            return false;
        }
        let first_hop = self.viewers.contains_key(&id);
        if first_hop && peer.reliable.pending(Channel::Screen) {
            return false; // 首跳确认共享参数后才发送关键帧。
        }
        // 中转者开始观看时，原有分配可能不变。仅观看者失联时，恢复后会重发同一份订阅。
        // 比较完整快照，避免对端换流或调整转发名单也触发关键帧。分片重传已由可靠通道过滤。
        (first_hop && peer.viewing.stream != viewing.stream)
            || (peer.screen == screen && peer.viewing == *viewing)
    }

    pub(super) fn voice_loss(&self, source: PeerId, now: Instant) -> VoiceLoss {
        let key = (source, *source.as_bytes(), VOICE);
        let Some((window, seen)) = self.seen.get(&key) else {
            return VoiceLoss::default();
        };
        if now - *seen > Duration::from_millis(240) {
            return VoiceLoss::default();
        }
        // 最近 8 包留给乱序。首轮还没收满时，只数已收到的序号之间的空缺。
        let samples = window.seen >> 8;
        let span = (u64::BITS - samples.leading_zeros()).min(48);
        let gaps = !samples & ((1u64 << span) - 1);
        // 只要还有孤立的空缺，就按普通丢包处理，避免偶然相邻的两个包长期拉低音质。
        let neighbors = (gaps << 1) | (gaps >> 1);
        VoiceLoss {
            missing: gaps.count_ones() as u8,
            clustered: gaps != 0 && gaps & neighbors == gaps,
        }
    }

    fn record(&mut self, key: ReplayKey, sequence: u64, now: Instant) {
        if self.seen.len() >= 4096
            && !self.seen.contains_key(&key)
            && let Some((&oldest, _)) = self.seen.iter().min_by_key(|(_, (_, t))| *t)
        {
            self.seen.remove(&oldest);
        }
        let entry = self
            .seen
            .entry(key)
            .or_insert_with(|| (ReplayWindow::default(), now));
        entry.0.accept(sequence);
        entry.1 = now;
    }

    fn seal(
        &mut self,
        keys: &RoomKeys,
        local: PeerId,
        kind: u8,
        unit: u32,
        data: Bytes,
    ) -> Option<Bytes> {
        // v3 的 nonce 只含流标识和序号。系统声音和视频必须共用一份计数器。
        let (stream, sequence) = if kind == VOICE {
            (*local.as_bytes(), &mut self.voice_seq)
        } else {
            (self.screen?.stream, &mut self.screen_seq)
        };
        *sequence = sequence.checked_add(1)?;
        Datagram {
            kind,
            stream,
            sequence: *sequence,
            unit,
            data,
        }
        .seal(keys)
    }
}

impl Room {
    pub(super) fn voice_feedback(&self) -> Option<VoiceFeedback> {
        if self.state.muted {
            return None;
        }
        let paths = self.fanout.keys().filter_map(|&id| self.link(id));
        Link::voice_feedback(self.now, paths)
    }

    pub fn screen(&self) -> Option<Screen> {
        self.streams.screen
    }

    /// 按实际的观看请求求交集。换流后等待对端跟随期间，沿用上次请求，避免短暂误判为无人观看。
    pub fn viewer_codecs(&self) -> Option<VideoCodecs> {
        self.peers
            .values()
            .filter(|p| p.viewing.stream != [0; 16] && p.path().is_some())
            .map(|peer| peer.viewing.codecs)
            .reduce(VideoCodecs::common)
    }

    /// 只有实际观看所需的每条第一跳都已就绪，才按出口副本数估算升档余量。
    pub fn stable_screen_targets(&self) -> usize {
        let paths = self.screen_paths();
        if paths.stable() { paths.copies } else { 0 }
    }

    pub fn screen_paths(&self) -> ScreenPaths {
        if self.screen().is_none_or(|s| s.paused) {
            return ScreenPaths::default();
        }
        let targets = &self.streams.viewers;
        let max_extra_rtt = targets.keys().try_fold(Duration::ZERO, |max, id| {
            let peer = self.peers.get(id)?;
            if peer.reliable.pending(Channel::Screen) {
                return None;
            }
            Some(max.max(peer.link()?.extra_rtt()?))
        });
        ScreenPaths {
            copies: targets.len(),
            max_extra_rtt,
        }
    }

    pub fn screen_retry_in(&self) -> Option<Duration> {
        self.screen().filter(|s| s.paused)?;
        Some(self.streams.resume_at?.saturating_duration_since(self.now))
    }

    pub fn screen_of(&self, id: PeerId) -> Option<Screen> {
        if id == self.local {
            return self.screen();
        }
        // 临时失联时保留观看选择。收发媒体仍须等路径重新确认。
        self.peers.get(&id).filter(|peer| peer.ready())?.screen
    }

    pub(super) fn set_screen(&mut self, format: Option<VideoFormat>, out: &mut Actions) {
        if format.is_some_and(|f| !f.valid()) {
            return;
        }
        // 同一来源的编码器可能因窗口变大而重建。换流不能提前结束拥塞暂停。
        let paused = self.screen().is_some_and(|s| s.paused);
        if format.is_none() {
            self.streams.resume_at = None;
            for peer in self.peers.values_mut() {
                peer.viewing.stream = [0; 16];
            }
        }
        self.streams.screen = format.map(|format| {
            let mut stream = [0; 16];
            self.rng.fill_bytes(&mut stream);
            Screen {
                format,
                stream,
                paused,
            }
        });
        self.streams.screen_seq = 0;
        self.streams.chunk_id = 0;
        self.streams.viewers.clear();
        self.publish_screen(out);
    }

    pub(super) fn pause_screen(&mut self, out: &mut Actions) {
        let Some(screen) = self.streams.screen.as_mut().filter(|s| !s.paused) else {
            return;
        };
        screen.paused = true;
        // 没有其他流量时，短 RTT 也可能只是因为暂停了传输。刚恢复就再次饱和时延后重试。
        let recent = self
            .streams
            .resume_at
            .is_some_and(|at| self.now - at < Duration::from_secs(10));
        let wait = if recent { 15 } else { 5 };
        self.streams.resume_at = Some(self.now + Duration::from_secs(wait));
        self.publish_screen(out);
    }

    pub(super) fn resume_screen(&mut self, out: &mut Actions) {
        if self.streams.resume_at.is_none_or(|at| self.now < at) {
            return;
        }
        if let Some(screen) = self.streams.screen.as_mut().filter(|s| s.paused) {
            screen.paused = false;
            self.streams.resume_at = Some(self.now);
            // 仍是同一条流，保留包序号。收到共享状态确认后再请求新关键帧。
            self.publish_screen(out);
        }
    }

    fn publish_screen(&mut self, out: &mut Actions) {
        for (&id, peer) in self.peers.iter_mut().filter(|(_, p)| p.path().is_some()) {
            peer.reliable
                .queue(Channel::Screen, self.streams.state_for(id));
        }
        self.next_reliable = Some(self.now);
        out.push(Action::Changed);
    }

    pub(super) fn watch(&mut self, owner: Option<PeerId>, codecs: VideoCodecs) {
        let next = owner
            .filter(|&id| id != self.local)
            .and_then(|id| Some((id, self.screen_of(id)?.stream)));
        if self.streams.watching == next && self.streams.decoders == codecs {
            return;
        }
        self.streams.decoders = codecs;
        let previous = std::mem::replace(&mut self.streams.watching, next);
        let changed = previous != next;
        let previous = previous.filter(|(id, _)| next.is_none_or(|(owner, _)| owner != *id));
        for (id, _) in previous.into_iter().chain(next) {
            if changed {
                self.streams.video.forget(id);
            }
            if let Some(peer) = self.peers.get_mut(&id).filter(|p| p.path().is_some()) {
                peer.reliable
                    .queue(Channel::Screen, self.streams.state_for(id));
                self.next_reliable = Some(self.now);
            }
        }
    }

    pub(super) fn receive_screen(&mut self, id: PeerId, payload: &[u8], out: &mut Actions) {
        let Some((screen, mut viewing)) = video::parse_state(payload, self.local) else {
            return;
        };
        let peer = self.peers.get_mut(&id).unwrap();
        if self.streams.needs_keyframe(id, peer, screen, &viewing) {
            out.push(Action::RequestKeyFrame);
        }
        if screen != peer.screen {
            peer.screen = screen;
            self.streams.video.forget(id);
            out.push(Action::Changed);
        }
        if self
            .streams
            .screen
            .is_none_or(|s| s.stream != viewing.stream)
        {
            viewing.stream = [0; 16];
            viewing.codecs = VideoCodecs::default();
        }
        let changed =
            peer.viewing.stream != viewing.stream || peer.viewing.codecs != viewing.codecs;
        peer.viewing = viewing;
        if changed {
            self.refresh_viewers(out);
            out.push(Action::Changed);
        }
    }

    fn viewer_plan(&self) -> BTreeMap<PeerId, Vec<PeerId>> {
        self.screen().map_or_else(BTreeMap::new, |s| {
            topology::screen_fanout(&self.peers, s, self.now)
        })
    }

    pub(super) fn refresh_viewers(&mut self, out: &mut Actions) {
        if self.screen().is_none() {
            return;
        }
        let next = self.viewer_plan();
        if next == self.streams.viewers {
            return;
        }
        let old = std::mem::replace(&mut self.streams.viewers, next);
        let mut need_key = false;
        for (&id, peer) in &mut self.peers {
            if peer.direct().is_none() {
                continue;
            }
            let before = old.get(&id);
            let after = self.streams.viewers.get(&id);
            if before.map(Vec::as_slice).unwrap_or_default()
                != after.map(Vec::as_slice).unwrap_or_default()
            {
                // 分配经可靠通道确认后才向此节点恢复发送，并由确认触发关键帧。
                peer.reliable
                    .queue(Channel::Screen, self.streams.state_for(id));
                self.next_reliable = Some(self.now);
            }
            need_key |=
                before.is_none() && after.is_some() && !peer.reliable.pending(Channel::Screen);
        }
        if need_key {
            out.push(Action::RequestKeyFrame);
        }
    }

    fn destinations(&mut self, screen: bool) -> Vec<SocketAddr> {
        if screen {
            if self.screen().is_none_or(|s| s.paused) {
                return Vec::new();
            }
            return self
                .streams
                .viewers
                .keys()
                .filter_map(|id| self.peers.get(id))
                .filter(|p| !p.reliable.pending(Channel::Screen))
                .filter_map(Peer::direct)
                .collect();
        }
        self.finish_fanout();
        self.peers
            .iter()
            .filter(|(id, _)| {
                self.fanout.contains_key(*id) || self.temporary_direct.contains_key(*id)
            })
            .filter_map(|(_, p)| p.direct())
            .collect()
    }

    pub(super) fn send_audio(
        &mut self,
        kind: AudioKind,
        timestamp: u32,
        data: Bytes,
        deadline: Instant,
        out: &mut Actions,
    ) {
        if deadline <= self.now {
            return;
        }
        let (tag, delivery) = match kind {
            AudioKind::Microphone if self.state.muted => return,
            AudioKind::Microphone => (VOICE, Delivery::Microphone(deadline)),
            AudioKind::System => (SCREEN_AUDIO, Delivery::SystemAudio(deadline)),
        };
        let targets = self.destinations(tag == SCREEN_AUDIO);
        if targets.is_empty() {
            return;
        }
        if let Some(packet) = self
            .streams
            .seal(&self.keys, self.local, tag, timestamp, data)
        {
            deliver(targets, packet, delivery, self.streams.voice_seq, out);
        }
    }

    fn protect_video(&self, key: bool) -> bool {
        // 纠错包有独立标记。丢弃它不影响原始分片，所有观看者可以共用同一份画面。
        key || self
            .streams
            .viewers
            .keys()
            .filter_map(|&id| self.link(id))
            .any(|link| link.recent_probe_loss(self.now))
    }

    pub(super) fn send_video(&mut self, frame: VideoChunk, out: &mut Actions) {
        let Some(screen) = self.screen() else {
            return;
        };
        if !frame.valid(screen.format) {
            return;
        }
        let Some(unit) = self.streams.chunk_id.checked_add(1) else {
            return;
        };
        self.streams.chunk_id = unit;
        let targets = self.destinations(true);
        if targets.is_empty() {
            return;
        }
        let targets: Arc<[SocketAddr]> = targets.into();
        let deadline = self.now + video::MAX_AGE;
        for (part, parity) in frame.fragments(self.protect_video(frame.meta.key)) {
            let Some(packet) = self.streams.seal(&self.keys, self.local, VIDEO, unit, part) else {
                return;
            };
            out.push(Action::SendVideo {
                targets: targets.clone(),
                packet,
                deadline,
                parity,
            });
        }
    }

    fn origin_stream(&self, kind: u8, stream: [u8; 16]) -> Option<PeerId> {
        if kind == VOICE {
            return PeerId::from_bytes(stream);
        }
        self.peers.iter().find_map(|(id, p)| {
            let screen = p.screen?;
            (!screen.paused && screen.stream == stream).then_some(*id)
        })
    }

    fn media_packet(&self, from: SocketAddr, raw: &[u8]) -> Option<(PeerId, ReplayKey, Datagram)> {
        let sender = self.peers.iter().find(|(_, p)| p.direct() == Some(from))?.0;
        let kind = raw[4];
        let stream = raw[5..21].try_into().ok()?;
        let id = self.origin_stream(kind, stream)?;
        let source = self.peers.get(&id)?;
        let path = source.path()?;
        // 接手转发时，旧转发者的副本可能先到。为直发包留出重放窗口，
        // 否则只能通过本机桥接的听众会断音。已经转发过的包不能再转发。
        if kind == VOICE && *sender != id && path.direct() && !source.forward_to.is_empty() {
            return None;
        }
        let key = (id, stream, kind);
        let seq = u64::from_be_bytes(raw[21..29].try_into().ok()?);
        if seq == 0
            || self
                .streams
                .seen
                .get(&key)
                .is_some_and(|(w, _)| !w.permits(seq))
        {
            return None;
        }
        Some((*sender, key, Datagram::open(raw, &self.keys)?))
    }

    pub(super) fn receive_media(&mut self, from: SocketAddr, raw: &[u8], out: &mut Actions) {
        let Some((sender, key, packet)) = self.media_packet(from, raw) else {
            return;
        };
        let (source, stream, kind) = key;
        let mut parity = false;
        if kind == VIDEO {
            let Some(is_parity) = self.receive_video(source, packet.unit, packet.data, out) else {
                return;
            };
            parity = is_parity;
        } else if kind == VOICE || self.streams.watching == Some((source, stream)) {
            out.push(Action::Audio(AudioPacket {
                source,
                stream,
                received: self.now,
                sequence: packet.sequence,
                kind: if kind == VOICE {
                    AudioKind::Microphone
                } else {
                    AudioKind::System
                },
                timestamp: packet.unit,
                data: packet.data,
            }));
        }
        self.streams.record(key, packet.sequence, self.now);
        // 转发只刷新上一跳的活跃时间。已转发过的媒体包不再继续转发。
        let peer = self.peers.get_mut(&sender).unwrap();
        peer.active.as_mut().unwrap().last_rx = self.now;
        if sender == source {
            self.forward_media(sender, kind, packet.sequence, parity, raw, out);
        }
    }

    fn forward_media(
        &self,
        source: PeerId,
        kind: u8,
        sequence: u64,
        parity: bool,
        raw: &[u8],
        out: &mut Actions,
    ) {
        let peer = &self.peers[&source];
        let forward = match kind {
            VOICE => &peer.forward_to,
            _ => &peer.viewing.forward,
        };
        let targets: Vec<_> = forward
            .iter()
            .filter_map(|id| self.peers.get(id))
            .filter_map(Peer::direct)
            .collect();
        if targets.is_empty() {
            return;
        }
        let packet = Bytes::copy_from_slice(raw);
        if kind == VIDEO {
            out.push(Action::SendVideo {
                targets: targets.into(),
                packet,
                deadline: self.now + video::MAX_AGE,
                parity,
            });
        } else {
            let deadline = self.now + Duration::from_millis(10);
            let delivery = if kind == VOICE {
                Delivery::Voice(deadline)
            } else {
                Delivery::SystemAudio(deadline)
            };
            deliver(targets, packet, delivery, sequence, out);
        }
    }

    // 有效分片返回是否为纠错包。转发时保留可舍弃的属性。
    fn receive_video(
        &mut self,
        source: PeerId,
        unit: u32,
        data: Bytes,
        out: &mut Actions,
    ) -> Option<bool> {
        let screen = self.peers[&source].screen?;
        let part = video::Fragment::parse(screen.format, data)?;
        let parity = part.parity;
        if unit == 0 {
            return None;
        }
        // 中转节点验证分片后直接转发，只有当前观看的画面需要分配重组缓冲。
        if self.streams.watching != Some((source, screen.stream))
            || !self.streams.decoders.supports(screen.format.profile)
        {
            return Some(parity);
        }
        self.streams
            .video
            .insert(source, screen, unit, self.now, part, out);
        Some(parity)
    }
}

fn deliver(
    mut targets: Vec<SocketAddr>,
    packet: Bytes,
    delivery: Delivery,
    sequence: u64,
    out: &mut Actions,
) {
    // 出口满时，固定的队尾会连续丢失同一位成员的语音。按包轮换，无需延后任何副本。
    let count = targets.len();
    if count > 1 && matches!(delivery, Delivery::Microphone(_) | Delivery::Voice(_)) {
        targets.rotate_left(sequence as usize % count);
    }
    out.extend(targets.into_iter().map(|to| Action::Send {
        to,
        packet: packet.clone(),
        delivery,
    }));
}

#[test]
fn early_voice_feedback_counts_only_observed_gaps_and_allows_reordering() {
    let mut streams = Streams::default();
    let source = PeerId::from_bytes([1; 16]).unwrap();
    let key = (source, *source.as_bytes(), VOICE);
    let now = Instant::now();
    // 半途入房。收齐第一轮之前也要报告空缺，最近八包仍有乱序余量。
    streams.record(key, 31, now);
    streams.record(key, 42, now);
    let first = streams.voice_loss(source, now);
    assert_eq!(first.missing, 3);
    assert!(first.clustered);
    streams.record(key, 32, now);
    streams.record(key, 40, now);
    let pair = streams.voice_loss(source, now);
    assert_eq!(pair.missing, 2);
    assert!(pair.clustered);
    // 补齐中间的包。缺包数相同，但两个空缺已不相邻。
    streams.record(key, 34, now);
    streams.record(key, 43, now);
    let separate = streams.voice_loss(source, now);
    assert_eq!(separate.missing, 2);
    assert!(!separate.clustered);
    assert_eq!(
        streams.voice_loss(source, now + Duration::from_secs(1)),
        VoiceLoss::default()
    );
}
