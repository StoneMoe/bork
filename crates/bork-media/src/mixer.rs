use super::{
    FRAME_SAMPLES, PcmFrame, PlayoutStats, SILENCE, STEREO_SILENCE, StereoFrame,
    playout::{MAX_AGE, Playout},
    rms,
};
use bork_core::{
    protocol::PeerId,
    room::{AudioKind, AudioPacket},
};
use std::{
    collections::BTreeMap,
    time::{Duration, Instant},
};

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
    playout: Playout,
    last_seen: Instant,
    speaking: u8,
    normalizer: Normalizer,
}

impl Stream {
    fn new(packet: &AudioPacket) -> Result<Self, opus::Error> {
        Ok(Self {
            id: packet.stream,
            playout: Playout::new(packet.kind)?,
            last_seen: packet.received,
            speaking: 0,
            normalizer: Normalizer::new(),
        })
    }

    fn enqueue(&mut self, packet: AudioPacket, stats: &mut PlayoutStats) {
        if self.id != packet.stream {
            self.playout.clear();
            self.id = packet.stream;
            self.normalizer = Normalizer::new();
            self.speaking = 0;
        }
        self.last_seen = self.last_seen.max(packet.received);
        self.playout.enqueue(packet, stats);
    }

    fn mix_voice(
        &mut self,
        now: Instant,
        normalize: bool,
        output: &mut PcmFrame,
        stats: &mut PlayoutStats,
    ) -> Option<Instant> {
        self.speaking = self.speaking.saturating_sub(1);
        let mut pcm = SILENCE;
        let (received, deadline) = self
            .playout
            .decode(now, pcm.as_chunks_mut::<1>().0, stats)?;
        let level = rms(&pcm);
        if received && level > 0.01 {
            self.speaking = 30;
        }
        self.normalizer
            .apply(&mut pcm, if received { level } else { 0. }, normalize);
        for (dest, sample) in output.iter_mut().zip(pcm) {
            *dest += sample;
        }
        Some(deadline)
    }
}

#[derive(Default)]
pub struct Mixer {
    streams: BTreeMap<(PeerId, AudioKind), Stream>,
    screen: Option<(PeerId, [u8; 16])>,
    stats: PlayoutStats,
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
            self.stats.expired += 1;
            return Ok(());
        }
        let stream = match self.streams.entry((packet.source, packet.kind)) {
            std::collections::btree_map::Entry::Occupied(entry) => entry.into_mut(),
            std::collections::btree_map::Entry::Vacant(entry) => {
                entry.insert(Stream::new(&packet)?)
            }
        };
        stream.enqueue(packet, &mut self.stats);
        Ok(())
    }

    /// 叠加各路声音，提示音和播放增益也加入后，由 Gain::playback 统一限幅。
    pub fn mix(&mut self, now: Instant, normalize: bool) -> StereoFrame {
        self.mix_with_deadline(now, normalize).0
    }

    /// 已混合的声音沿用最早收包的播放时限，设备排队不会重新起算。
    pub fn mix_with_deadline(&mut self, now: Instant, normalize: bool) -> (StereoFrame, Instant) {
        let mut voices = SILENCE;
        let mut output = STEREO_SILENCE;
        let mut deadline = now + MAX_AGE;
        self.streams.retain(|(_, kind), stream| {
            if now.saturating_duration_since(stream.last_seen) >= Duration::from_secs(1) {
                return false;
            }
            let until = match kind {
                AudioKind::Microphone => {
                    stream.mix_voice(now, normalize, &mut voices, &mut self.stats)
                }
                // 只解码正在观看的一路共享，直接写入立体声输出。
                AudioKind::System => stream
                    .playout
                    .decode(now, &mut output, &mut self.stats)
                    .map(|(_, until)| until),
            };
            if let Some(until) = until {
                deadline = deadline.min(until);
            }
            true
        });
        for ([left, right], voice) in output.iter_mut().zip(voices) {
            *left += voice;
            *right += voice;
        }
        (output, deadline)
    }

    pub fn stats(&self) -> PlayoutStats {
        self.stats
    }

    pub fn speaking(&self) -> impl Iterator<Item = PeerId> + '_ {
        self.streams
            .iter()
            .filter(|(_, s)| s.speaking > 0)
            .map(|((id, _), _)| *id)
    }
}
