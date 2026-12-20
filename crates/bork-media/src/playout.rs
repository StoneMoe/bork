//! 每路语音独立解码。语音时间戳以采样计，允许回绕，包序号用于区分乱序和设备重开。
use super::{FRAME_SAMPLES, SAMPLE_RATE};
use bork_core::room::{AudioKind, AudioPacket};
use opus::{Channels, Decoder};
use std::collections::VecDeque;
use std::time::{Duration, Instant};

const STEP: u32 = FRAME_SAMPLES as u32;
const MAX_LOSSES: u8 = 10;
const CAPACITY: usize = 16;
const SPAN: u32 = STEP * CAPACITY as u32;
pub const MAX_AGE: Duration = Duration::from_millis(100);

#[derive(Default, Clone, Copy, Debug)]
pub struct PlayoutStats {
    pub decoded: u64,
    pub late: u64,
    pub expired: u64,
    pub concealed: u64,    // 下一包不可用，含说话停顿后的短时补偿。
    pub fec_attempts: u64, // 有下一包时尝试纠错，包内不一定有冗余。
    pub expanded: u64,
    pub accelerated: u64,
    pub decode_errors: u64,
}

pub(super) struct Playout {
    frames: VecDeque<AudioPacket>,
    decoder: Decoder,
    expected: Option<u32>,
    newest: Option<(u64, u32)>,
    losses: u8,
    extend: bool,
    excess: u8,
    protected_until: Option<Instant>,
}

impl Playout {
    pub fn new(kind: AudioKind) -> Result<Self, opus::Error> {
        let channels = match kind {
            AudioKind::Microphone => Channels::Mono,
            AudioKind::System => Channels::Stereo,
        };
        Ok(Self {
            frames: VecDeque::with_capacity(CAPACITY),
            decoder: Decoder::new(SAMPLE_RATE as u32, channels)?,
            expected: None,
            newest: None,
            losses: 0,
            extend: false,
            excess: 0,
            protected_until: None,
        })
    }

    pub fn clear(&mut self) {
        self.frames.clear();
        self.expected = None;
        self.newest = None;
        self.restart();
    }

    fn restart(&mut self) {
        // 保留已播放的截止时间。即使在补偿结束后才收到旧包，也不能重复播放。
        self.losses = MAX_LOSSES;
        self.extend = false;
        self.excess = 0;
        self.protected_until = None;
        let _ = self.decoder.reset_state();
    }

    fn discontinuous(&self, packet: &AudioPacket) -> bool {
        let Some((seq, previous)) = self.newest else {
            return false;
        };
        if packet.sequence <= seq {
            return false;
        }
        let delta = packet.timestamp.wrapping_sub(previous);
        delta == 0
            || delta > SPAN
            || !delta.is_multiple_of(STEP)
            || self
                .expected
                .is_some_and(|t| packet.timestamp.wrapping_sub(t) as i32 > SPAN as i32)
    }

    fn late(&mut self, packet: &AudioPacket) -> bool {
        let Some(next) = self.expected else {
            return false;
        };
        if packet.timestamp.wrapping_sub(next) as i32 >= 0 {
            return false;
        }
        // 只有确实补过且后续声音尚未到达时才临时增加一个播放周期。
        // 单纯乱序或真正丢失的包不需要增加日常延迟。
        if (1..MAX_LOSSES).contains(&self.losses) && self.frames.is_empty() {
            self.extend = true;
            self.protected_until = Some(packet.received + Duration::from_secs(1));
        }
        true
    }

    pub fn enqueue(&mut self, packet: AudioPacket, stats: &mut PlayoutStats) {
        if self.discontinuous(&packet) {
            self.clear();
        }
        if self.late(&packet) {
            stats.late += 1;
            return;
        }
        let t = packet.timestamp;
        if let Some((seq, latest)) = self.newest
            && packet.sequence < seq
            && latest.wrapping_sub(t) > SPAN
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
        self.frames.insert(at, packet);
        if self.frames.len() > CAPACITY {
            self.frames.pop_front();
            self.restart();
        }
    }

    fn start(&mut self) -> Option<u32> {
        // 等到可以起播再跳过孤立包。乱序的中间帧仍可能在下一次播放前补齐。
        let at = self
            .frames
            .iter()
            .zip(self.frames.iter().skip(1))
            .position(|(a, b)| a.timestamp.wrapping_add(STEP) == b.timestamp)?;
        self.frames.drain(..at);
        Some(self.frames[0].timestamp)
    }

    fn expire(&mut self, now: Instant, stats: &mut PlayoutStats) {
        let fresh = |p: &AudioPacket| now.saturating_duration_since(p.received) < MAX_AGE;
        // 乱序时后面的包可能更早收到。重新起播也可能跳过队首的孤立包。
        if self.frames.iter().any(|p| !fresh(p)) {
            let count = self.frames.len();
            self.frames.retain(fresh);
            stats.expired += (count - self.frames.len()) as u64;
            self.restart();
        }
    }

    // 固定 10 ms 输出。持续多出一帧时才追赶，避免把 20/30 ms 成批交付当作积压。
    fn accelerate(&mut self, now: Instant, time: u32) -> bool {
        // 再次用完余量说明突发仍在继续。只有一段时间没用到余量才撤掉它。
        if self.frames.len() == 1 {
            self.protected_until = Some(now + Duration::from_secs(1));
        }
        if self.frames.len() < 3 || self.frames[1].timestamp != time.wrapping_add(STEP) {
            self.excess = 0;
            return false;
        }
        self.excess = self.excess.saturating_add(1);
        let urgent = self.frames.len() >= 8;
        if !urgent && (self.excess < 15 || self.protected_until.is_some_and(|until| now < until)) {
            return false;
        }
        self.excess = 0;
        true
    }

    fn packet(&mut self, pcm: &mut [f32], stats: &mut PlayoutStats) -> Option<Instant> {
        let packet = self.frames.pop_front()?;
        self.expected = Some(packet.timestamp.wrapping_add(STEP));
        if self.decoder.decode_float(&packet.data, pcm, false).ok() != Some(FRAME_SAMPLES) {
            return None;
        }
        self.losses = 0;
        stats.decoded += 1;
        Some(packet.received)
    }

    fn missing(
        &mut self,
        now: Instant,
        time: u32,
        pcm: &mut [f32],
        stats: &mut PlayoutStats,
    ) -> Option<Instant> {
        let next = time.wrapping_add(STEP);
        self.expected = Some(next);
        self.excess = 0;
        self.losses += 1;
        let fec = self
            .frames
            .front()
            .filter(|p| p.kind == AudioKind::Microphone && p.timestamp == next);
        if fec.is_some() {
            stats.fec_attempts += 1;
        } else {
            stats.concealed += 1;
        }
        let size = self
            .decoder
            .decode_float(fec.map_or(&[], |p| &p.data), pcm, fec.is_some())
            .ok()?;
        (size == FRAME_SAMPLES).then(|| fec.map_or(now, |p| p.received))
    }

    pub fn decode<const N: usize>(
        &mut self,
        now: Instant,
        pcm: &mut [[f32; N]],
        stats: &mut PlayoutStats,
    ) -> Option<(bool, Instant)> {
        self.expire(now, stats);
        let time = self
            .expected
            .filter(|_| self.losses < MAX_LOSSES)
            .or_else(|| self.start())?;
        let present = self.frames.front().is_some_and(|p| p.timestamp == time);
        let extend = std::mem::take(&mut self.extend) && self.frames.len() < 7;
        // 只有实际参与解码的包能缩短这次混音的时限。补偿时队首可能是很早收到的未来帧。
        let oldest = if extend {
            stats.expanded += 1;
            (self
                .decoder
                .decode_float(&[], pcm.as_flattened_mut(), false)
                .ok()
                == Some(FRAME_SAMPLES))
            .then_some(now)
        } else if present {
            let merge = self.accelerate(now, time);
            self.decode_ready(merge, pcm, stats)
        } else {
            self.missing(now, time, pcm.as_flattened_mut(), stats)
        };
        let Some(oldest) = oldest else {
            stats.decode_errors += 1;
            // 错误帧可能只写入了一部分采样，不能把它混进播放输出。
            pcm.fill([0.; N]);
            self.restart();
            return None;
        };
        if self.losses >= MAX_LOSSES {
            self.restart();
        }
        Some((present && !extend, oldest + MAX_AGE))
    }

    fn decode_ready<const N: usize>(
        &mut self,
        merge: bool,
        pcm: &mut [[f32; N]],
        stats: &mut PlayoutStats,
    ) -> Option<Instant> {
        let first = self.packet(pcm.as_flattened_mut(), stats)?;
        if !merge {
            return Some(first);
        }
        // 两帧都交给 Opus，保留预测状态。用短交叉淡化连接前一帧开头与后一帧结尾。
        let mut second = [[0.; N]; FRAME_SAMPLES];
        let received = self.packet(second.as_flattened_mut(), stats)?;
        let width = FRAME_SAMPLES / 5;
        let start = (FRAME_SAMPLES - width) / 2;
        for i in start..start + width {
            let fraction = (i - start) as f32 / width as f32;
            for (sample, next) in pcm[i].iter_mut().zip(second[i]) {
                *sample += (next - *sample) * fraction;
            }
        }
        pcm[start + width..].copy_from_slice(&second[start + width..]);
        stats.accelerated += 1;
        Some(first.min(received))
    }
}
