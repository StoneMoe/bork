use super::{FRAME_SAMPLES, PcmFrame, SAMPLE_RATE, SILENCE, rms};
use bork_core::{
    protocol::PeerId,
    room::{AudioKind, AudioPacket},
};
use opus::{Channels, Decoder};
use std::{
    collections::{BTreeMap, VecDeque},
    time::{Duration, Instant},
};

const STEP: u32 = FRAME_SAMPLES as u32;
const MAX_AGE: Duration = Duration::from_millis(100);
const MAX_JITTER: u32 = 16 * STEP;

struct Normalizer {
    gain: f32,
    level: f32,
    hold: u8,
}

impl Normalizer {
    fn new() -> Self {
        Self {
            gain: 1.,
            level: 0.,
            hold: 0,
        }
    }

    fn apply(&mut self, pcm: &mut PcmFrame, rms: f32, enabled: bool) {
        if rms > 0.01 {
            let frames = if self.level == 0. {
                1.
            } else if rms > self.level {
                5.
            } else {
                50.
            };
            self.level += (rms - self.level) / frames;
            self.hold = 30;
        } else {
            self.hold = self.hold.saturating_sub(1);
        }
        let target = if enabled && self.hold > 0 {
            (0.10 / self.level).clamp(0.25, 4.)
        } else {
            1.
        };
        // 帧内线性过渡，避免响度改变时出现点击声。
        let step = (target - self.gain) / (10 * FRAME_SAMPLES) as f32;
        for v in pcm {
            self.gain += step;
            *v *= self.gain;
        }
    }
}

struct Stream {
    id: [u8; 16],
    frames: VecDeque<AudioPacket>,
    decoder: Decoder,
    expected: Option<u32>,
    newest: Option<(u64, u32)>,
    last_seen: Instant,
    losses: u8,
    speaking: u8,
    normalizer: Normalizer,
}

impl Stream {
    fn new(packet: &AudioPacket) -> Result<Self, opus::Error> {
        Ok(Self {
            id: packet.stream,
            frames: VecDeque::with_capacity(16),
            decoder: Decoder::new(SAMPLE_RATE as u32, Channels::Mono)?,
            expected: None,
            newest: None,
            last_seen: packet.received,
            losses: 0,
            speaking: 0,
            normalizer: Normalizer::new(),
        })
    }

    fn reset(&mut self) {
        self.frames.clear();
        self.expected = None;
        self.newest = None;
        self.losses = 0;
        self.normalizer = Normalizer::new();
        let _ = self.decoder.reset_state();
    }

    fn discontinuous(&self, packet: &AudioPacket) -> bool {
        let Some((sequence, time)) = self.newest else {
            return false;
        };
        if packet.sequence <= sequence {
            return false;
        }
        let delta = packet.timestamp.wrapping_sub(time);
        let late = self
            .expected
            .is_some_and(|at| packet.timestamp.wrapping_sub(at) > MAX_JITTER);
        delta == 0 || delta > MAX_JITTER || !delta.is_multiple_of(STEP) || late
    }

    fn enqueue(&mut self, packet: AudioPacket) {
        if self.id != packet.stream || self.discontinuous(&packet) {
            self.reset();
            self.id = packet.stream;
        }
        let t = packet.timestamp;
        if let Some(next) = self.expected
            && (t.wrapping_sub(next) as i32) < 0
        {
            return;
        }
        if let Some((seq, latest)) = self.newest
            && packet.sequence < seq
            && latest.wrapping_sub(t) > MAX_JITTER
        {
            return;
        }
        let at = self
            .frames
            .partition_point(|p| (p.timestamp.wrapping_sub(t) as i32) < 0);
        if self.frames.get(at).is_some_and(|p| p.timestamp == t) {
            return;
        }
        if self.newest.is_none_or(|(seq, _)| packet.sequence > seq) {
            self.newest = Some((packet.sequence, t));
        }
        self.last_seen = self.last_seen.max(packet.received);
        self.frames.insert(at, packet);
        if self.frames.len() > 16 {
            self.frames.pop_front();
            self.expected = None;
        }
    }

    fn start(&mut self) -> Option<u32> {
        while self.frames.len() >= 2 {
            let first = self.frames[0].timestamp;
            if self.frames[1].timestamp == first.wrapping_add(STEP) {
                return Some(first);
            }
            self.frames.pop_front();
        }
        None
    }

    fn decode(&mut self, now: Instant, pcm: &mut PcmFrame) -> Option<bool> {
        if self
            .frames
            .front()
            .is_some_and(|p| now.saturating_duration_since(p.received) >= MAX_AGE)
        {
            self.frames
                .retain(|p| now.saturating_duration_since(p.received) < MAX_AGE);
            self.expected = None;
            let _ = self.decoder.reset_state();
        }
        let time = self.expected.or_else(|| self.start())?;
        let next = time.wrapping_add(STEP);
        self.expected = Some(next);
        let present = self.frames.front().is_some_and(|p| p.timestamp == time);
        let size = if present {
            self.losses = 0;
            self.decoder
                .decode_float(&self.frames.pop_front()?.data, pcm, false)
        } else {
            self.losses += 1;
            if self.losses > 10 {
                self.reset();
                return None;
            }
            let fec = self.frames.front().filter(|p| p.timestamp == next);
            self.decoder
                .decode_float(fec.map_or(&[], |p| &p.data), pcm, fec.is_some())
        };
        if size.ok() != Some(FRAME_SAMPLES) {
            self.reset();
            return None;
        }
        Some(present)
    }

    fn mix(&mut self, now: Instant, voice: bool, normalize: bool, output: &mut PcmFrame) -> bool {
        self.speaking = self.speaking.saturating_sub(1);
        let mut pcm = SILENCE;
        let Some(received) = self.decode(now, &mut pcm) else {
            return false;
        };
        let level = rms(&pcm);
        if voice {
            if received && level > 0.01 {
                self.speaking = 30;
            }
            self.normalizer
                .apply(&mut pcm, if received { level } else { 0. }, normalize);
        }
        if level <= 0.0001 {
            return false;
        }
        for (dest, sample) in output.iter_mut().zip(pcm) {
            *dest += sample;
        }
        true
    }
}

#[derive(Default)]
pub struct Mixer {
    streams: BTreeMap<(PeerId, AudioKind), Stream>,
    screen: Option<(PeerId, [u8; 16])>,
}

impl Mixer {
    pub fn select_screen(&mut self, owner: Option<(PeerId, [u8; 16])>) {
        if self.screen != owner {
            self.streams
                .retain(|(_, kind), _| *kind == AudioKind::Microphone);
            self.screen = owner;
        }
    }

    pub fn forget(&mut self, id: PeerId) {
        self.streams.retain(|(peer, _), _| id != *peer);
    }

    pub fn add(&mut self, now: Instant, packet: AudioPacket) -> Result<(), opus::Error> {
        if packet.kind == AudioKind::System && self.screen != Some((packet.source, packet.stream)) {
            return Ok(());
        }
        if now.saturating_duration_since(packet.received) >= MAX_AGE {
            return Ok(());
        }
        let stream = match self.streams.entry((packet.source, packet.kind)) {
            std::collections::btree_map::Entry::Occupied(entry) => entry.into_mut(),
            std::collections::btree_map::Entry::Vacant(entry) => {
                entry.insert(Stream::new(&packet)?)
            }
        };
        stream.enqueue(packet);
        Ok(())
    }

    pub fn mix(&mut self, now: Instant, normalize: bool) -> PcmFrame {
        let mut output = SILENCE;
        let mut active = 0;
        self.streams.retain(|(_, kind), stream| {
            if now.saturating_duration_since(stream.last_seen) >= Duration::from_secs(1) {
                return false;
            }
            if stream.mix(now, *kind == AudioKind::Microphone, normalize, &mut output) {
                active += 1;
            }
            true
        });
        if active > 1 {
            for sample in &mut output {
                *sample /= active as f32;
            }
        }
        output
    }

    pub fn speaking(&self) -> impl Iterator<Item = PeerId> + '_ {
        self.streams
            .iter()
            .filter(|(_, s)| s.speaking > 0)
            .map(|((id, _), _)| *id)
    }
}
