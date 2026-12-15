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

#[derive(Default)]
pub(super) struct Streams {
    pub screen: Option<Screen>,
    pub video: video::Assembly,
    voice_seq: u64,
    screen_seq: u64,
    chunk_id: u32,
    // DTX 静音期间也要保留窗口，否则旧语音包会被当成新流。
    seen: BTreeMap<ReplayKey, (ReplayWindow, Instant)>,
}

impl Streams {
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
        self.streams.screen = format.map(|format| {
            let mut stream = [0; 16];
            self.rng.fill_bytes(&mut stream);
            Screen { format, stream }
        });
        self.streams.screen_seq = 0;
        self.streams.chunk_id = 0;
        let body = video::state(self.streams.screen);
        for peer in self.peers.values_mut().filter(|p| p.path().is_some()) {
            peer.reliable.queue(Channel::Screen, body.clone());
        }
        self.next_reliable = Some(self.now);
        out.push(Action::Changed);
    }

    pub(super) fn receive_screen(&mut self, id: PeerId, payload: &[u8], out: &mut Actions) {
        let Ok(screen) = video::parse(payload) else {
            return;
        };
        let peer = self.peers.get_mut(&id).unwrap();
        if screen != peer.screen {
            peer.screen = screen;
            self.streams.video.forget(id);
            out.push(Action::Changed);
        }
    }

    fn destinations(&self, screen: bool) -> Vec<SocketAddr> {
        let ready = self.now >= self.fanout_at
            && self.fanout.keys().all(|id| {
                self.peers
                    .get(id)
                    .is_some_and(|p| p.direct().is_some() && !p.reliable.pending(Channel::Fanout))
            });
        self.peers
            .iter()
            .filter(|(id, _)| !ready || self.fanout.contains_key(*id))
            .filter(|(_, p)| !screen || !p.reliable.pending(Channel::Screen))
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
        let delivery = Delivery::Video(self.now + video::MAX_AGE);
        for part in frame.fragments() {
            let Some(packet) = self.streams.seal(&self.keys, self.local, VIDEO, unit, part) else {
                return;
            };
            deliver(&targets, packet, delivery, out);
        }
    }

    fn origin_stream(&self, kind: u8, stream: [u8; 16]) -> Option<PeerId> {
        if kind == VOICE {
            return PeerId::from_bytes(stream);
        }
        self.peers
            .iter()
            .find_map(|(id, p)| (p.screen?.stream == stream).then_some(*id))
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
        } else {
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
        if sender == source && !peer.forward_to.is_empty() {
            let targets: Vec<_> = self.peers[&sender]
                .forward_to
                .iter()
                .filter_map(|id| self.peers.get(id)?.direct())
                .collect();
            let delivery = match kind {
                VIDEO => Delivery::Video(self.now + video::MAX_AGE),
                _ => Delivery::Voice(self.now + Duration::from_millis(10)),
            };
            deliver(&targets, Bytes::copy_from_slice(raw), delivery, out);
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
