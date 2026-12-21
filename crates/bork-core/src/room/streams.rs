use super::*;
use protocol::{Datagram, ReplayWindow, SCREEN_AUDIO, VIDEO, VOICE};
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

    pub fn state_for(&self, id: PeerId, peer: &Peer) -> Bytes {
        let watch = self
            .watching
            .filter(|(owner, _)| id == *owner)
            .map_or([0; 16], |(_, stream)| stream);
        let targets = self.viewers.get(&id).map_or(&[][..], Vec::as_slice);
        let codecs = peer.supports(Capability::ScreenCodecs).then(|| {
            if watch == [0; 16] {
                VideoCodecs::default()
            } else {
                self.decoders
            }
        });
        video::state(self.screen, watch, targets, codecs)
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
    pub fn screen(&self) -> Option<Screen> {
        self.streams.screen
    }

    /// 按实际的观看请求求交集。换流后等待对端跟随期间，沿用上次请求，避免短暂误判为无人观看。
    pub fn viewer_codecs(&self) -> Option<VideoCodecs> {
        self.peers
            .values()
            .filter(|p| p.viewing.stream != [0; 16] && p.path().is_some())
            .map(Peer::decoders)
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
            Some(max.max(peer.active.as_ref()?.extra_rtt()?))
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
        let peer = self.peers.get(&id)?;
        peer.path()?;
        peer.screen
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
                .queue(Channel::Screen, self.streams.state_for(id, peer));
        }
        self.next_reliable = Some(self.now);
        out.push(Action::Changed);
    }

    pub(super) fn sync_screen_codecs(&mut self, id: PeerId, out: &mut Actions) {
        // 共享通道可能先送达观看请求。现在才能使用其中的扩展能力。
        if self.screen().is_some() {
            self.refresh_viewers(out);
        } else if self.streams.watching.is_none_or(|(owner, _)| owner != id) {
            return;
        }
        let peer = self.peers.get_mut(&id).unwrap();
        peer.reliable
            .queue(Channel::Screen, self.streams.state_for(id, peer));
        self.next_reliable = Some(self.now);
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
            if let Some(peer) = self.peers.get_mut(&id) {
                peer.reliable
                    .queue(Channel::Screen, self.streams.state_for(id, peer));
                self.next_reliable = Some(self.now);
            }
        }
    }

    pub(super) fn receive_screen(&mut self, id: PeerId, payload: &[u8], out: &mut Actions) {
        let Some((screen, mut viewing)) = video::parse_state(payload, self.local) else {
            return;
        };
        let peer = self.peers.get_mut(&id).unwrap();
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
        // 中转者开始观看时，第一跳和转发名单都可能不变，不能只靠分配变更触发关键帧。
        let relay_started = peer.viewing.stream != viewing.stream
            && viewing.stream != [0; 16]
            && self.streams.viewers.contains_key(&id)
            && !peer.reliable.pending(Channel::Screen);
        let changed =
            peer.viewing.stream != viewing.stream || peer.viewing.codecs != viewing.codecs;
        peer.viewing = viewing;
        if relay_started
            && self
                .streams
                .screen
                .is_some_and(|s| !s.paused && peer.decoders().supports(s.format.profile))
        {
            out.push(Action::RequestKeyFrame);
        }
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
                    .queue(Channel::Screen, self.streams.state_for(id, peer));
                self.next_reliable = Some(self.now);
            }
            need_key |=
                before.is_none() && after.is_some() && !peer.reliable.pending(Channel::Screen);
        }
        if need_key {
            out.push(Action::RequestKeyFrame);
        }
    }

    fn destinations(&self, screen: bool) -> Vec<SocketAddr> {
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
        let ready = self.now >= self.fanout_at
            && self.fanout.keys().all(|id| {
                self.peers
                    .get(id)
                    .is_some_and(|p| p.direct().is_some() && !p.reliable.pending(Channel::Fanout))
            });
        self.peers
            .iter()
            .filter(|(id, _)| !ready || self.fanout.contains_key(*id))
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
            AudioKind::System => (SCREEN_AUDIO, Delivery::Voice(deadline)),
        };
        let targets = self.destinations(tag == SCREEN_AUDIO);
        if targets.is_empty() {
            return;
        }
        if let Some(packet) = self
            .streams
            .seal(&self.keys, self.local, tag, timestamp, data)
        {
            deliver(&targets, packet, delivery, out);
        }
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
        for part in frame.fragments() {
            let Some(packet) = self.streams.seal(&self.keys, self.local, VIDEO, unit, part) else {
                return;
            };
            out.push(Action::SendVideo {
                targets: targets.clone(),
                packet,
                deadline,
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
        self.peers.get(&id)?.path()?;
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
        if kind == VIDEO {
            if !self.receive_video(source, &packet, out) {
                return;
            }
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
            self.forward_media(sender, kind, raw, out);
        }
    }

    fn forward_media(&self, source: PeerId, kind: u8, raw: &[u8], out: &mut Actions) {
        let peer = &self.peers[&source];
        let forward = match kind {
            VOICE => &peer.forward_to,
            _ => &peer.viewing.forward,
        };
        let targets: Vec<_> = forward
            .iter()
            .filter_map(|id| self.peers.get(id)?.direct())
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
            });
        } else {
            deliver(
                &targets,
                packet,
                Delivery::Voice(self.now + Duration::from_millis(10)),
                out,
            );
        }
    }

    fn receive_video(&mut self, source: PeerId, packet: &Datagram, out: &mut Actions) -> bool {
        let screen = self.peers[&source].screen.unwrap();
        let Some(part) = video::Fragment::parse(screen.format, &packet.data) else {
            return false;
        };
        let unit = packet.unit;
        if unit == 0 {
            return false;
        }
        // 中转节点验证分片后直接转发，只有当前观看的画面需要分配重组缓冲。
        if self.streams.watching != Some((source, screen.stream))
            || !self.streams.decoders.supports(screen.format.profile)
        {
            return true;
        }
        if let Some(chunk) = self.streams.video.insert(source, unit, self.now, part) {
            out.push(Action::Video {
                source,
                screen,
                unit,
                chunk,
            });
        }
        true
    }
}

fn deliver(targets: &[SocketAddr], packet: Bytes, delivery: Delivery, out: &mut Actions) {
    out.extend(targets.iter().map(|&to| Action::Send {
        to,
        packet: packet.clone(),
        delivery,
    }));
}
