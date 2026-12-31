//! 每路语音独立解码。语音时间戳以采样计，允许回绕，包序号用于区分乱序和设备重开。
use super::{FRAME_MS, FRAME_SAMPLES, SAMPLE_RATE};
use bork_core::protocol::MEDIA_PAYLOAD;
use bork_core::room::{AudioKind, AudioPacket};
use bytes::Bytes;
use opus::{Channels, Decoder};
use std::collections::VecDeque;
use std::time::{Duration, Instant};

const STEP: u32 = FRAME_SAMPLES as u32;
const MAX_LOSSES: u8 = 10;
const CAPACITY: usize = 16;
const SPAN: u32 = STEP * CAPACITY as u32;
// 大幅乱序时，队尾可能比队首早到约 100 ms。再留出两个播放周期，稳定链路不等满。
pub const MAX_AGE: Duration = Duration::from_millis(120);

#[derive(Default, Clone, Copy, Debug)]
pub struct PlayoutStats {
    #[cfg(feature = "playout-trace")]
    pub last_timestamp: u32, // 仅供弱网测试匹配采集和混音。合并播放时取较早一帧。
    pub decoded: u64,
    pub late: u64,
    pub expired: u64,
    pub concealed: u64,    // 已发现缺帧，且没有紧邻的后包可用于带内纠错。
    pub fec_attempts: u64, // 有下一包时尝试纠错，包内不一定有冗余。
    pub expanded: u64,
    pub accelerated: u64,
    pub decode_errors: u64,
}

#[derive(Clone, Copy)]
enum Recovery {
    Playing,
    Expand,      // 已补偿的包迟到或需要等纠错，给后续声音多留一个周期。
    Waiting(u8), // 缓冲耗尽后已等过的周期数。
}

// 两个 5 ms 帧组成的普通 10 ms 包仍须整包解码。
fn voice_batch(packet: &AudioPacket) -> Option<usize> {
    if packet.kind != AudioKind::Microphone {
        return None;
    }
    let count = opus::packet::get_nb_frames(&packet.data).ok()?;
    if !(2..=crate::MAX_VOICE_FRAMES).contains(&count) {
        return None;
    }
    let samples = opus::packet::get_samples_per_frame(&packet.data, SAMPLE_RATE as u32).ok()?;
    (samples == FRAME_SAMPLES).then_some(count)
}

pub(super) struct Playout {
    frames: VecDeque<AudioPacket>,
    decoder: Decoder,
    expected: Option<u32>,
    newest: Option<(u64, u32)>,
    losses: u8,
    recovery: Recovery,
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
            recovery: Recovery::Playing,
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
        self.reset_timing();
        let _ = self.decoder.reset_state();
    }

    fn reset_timing(&mut self) {
        self.recovery = Recovery::Playing;
        self.excess = 0;
        self.protected_until = None;
    }

    fn protect(&mut self, until: Instant) {
        self.protected_until = self.protected_until.max(Some(until));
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
        // 乱序时即使还有几帧更晚的声音，也可能来不及播放当前帧。
        if (1..MAX_LOSSES).contains(&self.losses) && self.frames.len() < 6 {
            if matches!(self.recovery, Recovery::Playing) {
                self.recovery = Recovery::Expand;
            }
            self.protect(packet.received + Duration::from_millis(500));
        }
        true
    }

    pub fn enqueue(&mut self, packet: AudioPacket, stats: &mut PlayoutStats) {
        if let Some(count) = voice_batch(&packet) {
            if self.enqueue_batch(&packet, count, stats).is_err() {
                stats.decode_errors += 1;
            }
        } else {
            self.enqueue_frame(packet, stats);
        }
    }

    // 新包一定有新帧。跳过开头与上一包重叠的部分，避免误判为采集重启。
    // 整包乱序时仍交给原有的队列按采样位置补齐缺口。
    fn overlap(&self, packet: &AudioPacket, count: usize) -> usize {
        let Some((seq, time)) = self.newest else {
            return 0;
        };
        if seq >= packet.sequence {
            return 0;
        }
        let delta = time.wrapping_sub(packet.timestamp);
        if delta.is_multiple_of(STEP) && delta / STEP < count as u32 - 1 {
            return (delta / STEP + 1) as usize;
        }
        0
    }

    fn allow_recovery(&mut self, packet: &AudioPacket, count: usize, skip: usize) {
        if count >= 3 || skip > 0 {
            self.protect(packet.received + Duration::from_millis(500));
        }
        // 缺包后的第一包可能恰好补齐了缺口。只根据连续两包的重叠调整播放余量，
        // 避免每次补回原帧时又插入一段等待。四帧包中最早的副本还要多等一轮。
        let consecutive = self
            .newest
            .is_some_and(|(seq, _)| seq.checked_add(1) == Some(packet.sequence));
        let reserve = if count == 4 { 2 } else { 1 };
        if skip > 0 && consecutive && self.losses == 0 && (1..=reserve).contains(&self.frames.len())
        {
            self.recovery = Recovery::Expand;
        }
    }

    fn enqueue_batch(
        &mut self,
        packet: &AudioPacket,
        count: usize,
        stats: &mut PlayoutStats,
    ) -> Result<(), opus::Error> {
        let mut rp = opus::Repacketizer::new()?;
        let mut batch = rp.begin();
        batch.cat(&packet.data)?;
        let skip = self.overlap(packet, count);
        self.allow_recovery(packet, count, skip);
        let mut out = [0; MEDIA_PAYLOAD];
        for i in skip..count {
            let n = batch.out_range(i, i + 1, &mut out)?;
            self.enqueue_frame(
                AudioPacket {
                    timestamp: packet.timestamp.wrapping_add(i as u32 * STEP),
                    data: Bytes::copy_from_slice(&out[..n]),
                    ..*packet
                },
                stats,
            );
        }
        Ok(())
    }

    fn enqueue_frame(&mut self, packet: AudioPacket, stats: &mut PlayoutStats) {
        if self.discontinuous(&packet) {
            self.clear();
        }
        let t = packet.timestamp;
        if let Some((seq, latest)) = self.newest
            && packet.sequence < seq
        {
            // 持续乱序时，后到的帧仍会用到播放余量。带宽恢复后的顺序到达不需要等这么久。
            match latest.wrapping_sub(t) {
                delta if delta > SPAN => return,
                delta if delta >= 2 * STEP => {
                    self.protect(packet.received + Duration::from_secs(1))
                }
                _ => {}
            }
        }
        if self.late(&packet) {
            stats.late += 1;
            return;
        }
        let at = self
            .frames
            .partition_point(|p| (p.timestamp.wrapping_sub(t) as i32) < 0);
        if self.frames.get(at).is_some_and(|p| p.timestamp == t) {
            return;
        }
        if self.newest.is_none_or(|(seq, _)| packet.sequence >= seq) {
            self.newest = Some((packet.sequence, t));
        }
        self.frames.insert(at, packet);
        if self.frames.len() > CAPACITY {
            self.frames.pop_front();
            self.restart();
        }
    }

    fn start(&mut self, now: Instant) -> Option<u32> {
        // 已经播放过且补偿用尽，尽快接上仍然有效的声音。late 已经丢弃补偿过的帧。
        if self.expected.is_some() {
            return self.frames.front().map(|p| p.timestamp);
        }
        // 首次起播时等待连续帧。乱序的中间帧仍可能在下一次播放前补齐。
        let at = self
            .frames
            .iter()
            .zip(self.frames.iter().skip(1))
            .position(|(a, b)| a.timestamp.wrapping_add(STEP) == b.timestamp)?;
        self.frames.drain(..at);
        let time = self.frames[0].timestamp;
        // 两帧同包抵达时，立即起播会使丢包后的带内纠错晚一个周期。
        // now 是设备预计播放的时刻，不能用它推算已经混音过几次。
        // 仅为孤立的首个双帧包预定起点，下一轮混音就按这个时间戳播放。
        if self.frames.len() == 2
            && self.frames[0].sequence == self.frames[1].sequence
            && self.can_wait(now, time)
        {
            self.expected = Some(time);
            return None;
        }
        Some(time)
    }

    fn expire(&mut self, now: Instant, stats: &mut PlayoutStats) {
        let fresh = |p: &AudioPacket| now.saturating_duration_since(p.received) < MAX_AGE;
        if self.frames.iter().all(fresh) {
            return;
        }
        // 乱序时，较晚播放的包可能更早收到。孤立过期仍按缺帧处理，保留预测状态和下一包的纠错机会。
        let count = self.frames.len();
        self.frames.retain(fresh);
        let expired = count - self.frames.len();
        stats.expired += expired as u64;
        if self.frames.is_empty() || expired > 1 {
            self.restart();
        } else {
            self.reset_timing();
        }
    }

    fn can_wait(&self, now: Instant, time: u32) -> bool {
        // 乱序时最早过期的可能是队尾。额外等待一帧后，仍为设备播放留一个周期。
        self.frames.iter().all(|packet| {
            let ahead = packet.timestamp.wrapping_sub(time) / STEP;
            let remaining = Duration::from_millis((u64::from(ahead) + 2) * FRAME_MS as u64);
            now.saturating_duration_since(packet.received) + remaining < MAX_AGE
        })
    }

    fn timing(&mut self, now: Instant, time: u32) -> (u32, bool) {
        let recovery = std::mem::replace(&mut self.recovery, Recovery::Playing);
        // 还没有后续包，无法区分丢失和迟到。先延长输出，收到下一包再决定跳过多少帧。
        let Some(first) = self.frames.front() else {
            let held = match recovery {
                Recovery::Waiting(n) => n + 1,
                _ => 1,
            };
            self.recovery = Recovery::Waiting(held);
            return (time, true);
        };
        match recovery {
            Recovery::Playing => (time, false),
            Recovery::Expand => (time, self.frames.len() < 7 && self.can_wait(now, time)),
            Recovery::Waiting(held) => {
                // 如果期间确实丢了包，等待已经填过这段空白。不重复补偿，也不跳过收到的帧。
                let missing = first.timestamp.wrapping_sub(time) / STEP;
                (
                    time.wrapping_add(missing.min(u32::from(held)) * STEP),
                    false,
                )
            }
        }
    }

    // 固定 10 ms 输出。持续多出一帧时才追赶，避免把 20/30 ms 成批交付当作积压。
    fn accelerate(&mut self, now: Instant, time: u32) -> bool {
        // 只剩一个包时给迟到留余量。两个独立到达的单帧不应反复延长
        // 保护时间，否则普通抖动也可能让整通电话多等一个播放周期。
        let one_pair = self.frames.len() == 2 && self.frames[0].sequence == self.frames[1].sequence;
        if self.frames.len() == 1 || one_pair {
            self.protect(now + Duration::from_millis(500));
        }
        // 只计算从播放位置起连续可用的帧。保护期间保留普通批次所需的余量，
        // 如果仍有持续积压，先消化多出的部分，避免整秒维持过高的延迟。
        let protected = self.protected_until.is_some_and(|until| now < until);
        let needed = if protected { 5 } else { 3 };
        let ready = self
            .frames
            .iter()
            .take(needed)
            .enumerate()
            .all(|(i, p)| p.timestamp == time.wrapping_add(STEP * i as u32));
        if self.frames.len() < needed || !ready {
            self.excess = 0;
            return false;
        }
        self.excess += 1;
        let urgent = self.frames.len() >= if protected { 10 } else { 8 };
        if !urgent && self.excess < 8 {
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
            .or_else(|| self.start(now))?;
        let (time, extend) = self.timing(now, time);
        let present = self.frames.front().is_some_and(|p| p.timestamp == time);
        // 只有实际参与解码的包能缩短这次混音的时限。补偿时队首可能是很早收到的未来帧。
        let oldest = if extend {
            // 等待期间不推进播放位置，避免不断丢弃正在赶来的声音。与丢包补偿共用时限。
            self.losses += 1;
            stats.expanded += 1;
            (self
                .decoder
                .decode_float(&[], pcm.as_flattened_mut(), false)
                .ok()
                == Some(FRAME_SAMPLES))
            .then_some(now)
        } else if present {
            #[cfg(feature = "playout-trace")]
            {
                stats.last_timestamp = time;
            }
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
