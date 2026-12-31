//! 用本机的往返时延确认连通性。对方能反馈收包时间时，单独估计去程的排队。
use crate::protocol::{Reception, VoiceLoss};
use std::time::{Duration, Instant};

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug, Default)]
pub enum VoicePressure {
    #[default]
    Clear, // 可以逐步恢复音质。
    Hold,      // 暂不提速。
    Queued,    // 持续排队时减少发包次数。
    Heavy,     // 明显排队。各条路径都达到这一档时更快降低码率。
    Saturated, // 共同上行严重拥塞时立即合包。
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct VoiceFeedback {
    pub best: VoicePressure,  // 最畅通的第一跳也在排队时，才认为共用出口拥塞。
    pub worst: VoicePressure, // 个别听众的下行也可能受限。
    pub missing: u8,          // 第一跳中最多的缺包数，每条路径最多统计 48 个包。
    pub bursts: bool,         // 至少一条路径有反复或较长的连续丢包。
}

#[derive(Clone, Copy)]
struct Minimum {
    rtt: Duration,
    offset: Option<i32>, // 对端收包时刻减去本机发包时刻，单位为毫秒。
}

impl Minimum {
    fn combine(self, other: Self) -> Self {
        Self {
            rtt: self.rtt.min(other.rtt),
            offset: self.offset.into_iter().chain(other.offset).min(),
        }
    }
}

#[derive(Default)]
pub(super) struct Delays {
    current: Option<(Instant, Minimum)>,
    previous: Option<Minimum>,
    pub queued: Duration,
    variation: Duration, // 相邻测量差值的移动平均。
    pub pressure: VoicePressure,
    missing: Option<u8>,            // 没有去程反馈的路径不能作为收包正常的对照。
    burst: Option<(Instant, bool)>, // 上次连续缺包的时刻与是否需要加强纠错。
}

impl Delays {
    fn minimum(&self) -> Option<Minimum> {
        let current = self.current?.1;
        Some(self.previous.map_or(current, |old| current.combine(old)))
    }

    pub fn min_rtt(&self) -> Option<Duration> {
        Some(self.minimum()?.rtt)
    }

    pub fn jitter(&self) -> Duration {
        self.variation * 2
    }

    fn include(&mut self, now: Instant, sample: Minimum) -> Minimum {
        // 保留前一个时间窗，避免刚切换时把持续排队当成正常传播延迟。
        const WINDOW: Duration = Duration::from_secs(20);
        let (start, current) = self.current.get_or_insert((now, sample));
        let age = now - *start;
        if age >= WINDOW {
            self.previous = (age < WINDOW * 2).then_some(*current);
            *start = now;
            *current = sample;
        } else {
            *current = current.combine(sample);
        }
        self.previous.map_or(*current, |old| current.combine(old))
    }

    // 第一份 Pong 可能在拥塞后才到。握手往返只参与估计基准，不确认路径。
    pub fn handshake(&mut self, sent: Instant, now: Instant) {
        self.include(
            now,
            Minimum {
                rtt: (now - sent).max(Duration::from_millis(1)),
                offset: None,
            },
        );
    }

    pub fn observe(
        &mut self,
        now: Instant,
        sent_ms: u32,
        rtt: Duration,
        report: Option<Reception>,
    ) {
        self.observe_loss(now, report.map(|r| r.loss));
        let missing = self.missing.unwrap_or(0);
        // 首轮语音包可能还不够统计缺包。此时若比握手明显慢，先参考 RTT，
        // 避免把入房积压当作去程基准。一旦有基准，就能排除回程的影响。
        let margin = Duration::from_millis(if missing == 0 { 44 } else { 22 });
        let recent = self.minimum();
        let known = recent.is_some_and(|m| m.offset.is_some() || rtt <= m.rtt + margin);
        // 两端的计时起点不同。只比较相对偏移的变化，双方的计数器均可回绕。
        let offset = report
            .filter(|_| known)
            .map(|r| r.elapsed_ms.wrapping_sub(sent_ms) as i32);
        let previous = recent.and_then(|m| m.offset);
        if offset.is_some() && previous.is_none() {
            // 首次有去程基准后，回程和握手期间的波动不应继续影响去程判断。
            self.variation = Duration::ZERO;
            self.queued = Duration::ZERO;
        }
        let best = self.include(now, Minimum { rtt, offset });
        let queued = offset
            .zip(best.offset)
            .map(|(sample, low)| Duration::from_millis(sample.abs_diff(low).into()))
            .filter(|delay| *delay <= rtt)
            .unwrap_or_else(|| rtt.saturating_sub(best.rtt));

        // 样本比原先的最低值还快时，排队为零，缩短的那部分也属于路径波动。
        let gain = previous
            .zip(offset)
            .map(|(low, sample)| Duration::from_millis(low.saturating_sub(sample).max(0) as u64))
            .unwrap_or_default();
        // 限制单次跳变的权重，避免把带宽骤降后的排队全部扣作抖动。
        let delta = (gain + queued.abs_diff(self.queued)).min(Duration::from_millis(50));
        // 初次收集样本时尽快学到正常波动，避免抖动大的宽带一开口就降档。
        // 少量丢包时也需要估计正常波动，避免直接把抖动算成排队。
        let learning = self.previous.is_none()
            && self
                .current
                .is_some_and(|(start, _)| now - start < Duration::from_secs(5))
            && (missing == 0 || (missing <= 8 && queued <= Duration::from_millis(40)))
            && queued < Duration::from_millis(100);
        let weight = if learning { 3 } else { 8 };
        self.variation = (self.variation * (weight - 1) + delta) / weight;
        self.pressure = self.voice_pressure(queued, missing);
        self.queued = queued;
    }

    fn observe_loss(&mut self, now: Instant, loss: Option<VoiceLoss>) {
        self.missing = loss.map(|r| r.missing);
        // 多名听众可能同时报告一次上行中断。逐条路径确认，确认后允许较长的安静期。
        self.burst = self
            .burst
            .filter(|(at, active)| now - *at < Duration::from_secs(if *active { 7 } else { 4 }));
        let Some(loss) = loss.filter(|r| r.clustered) else {
            return;
        };
        // 上传探测比常规心跳频繁，可能在一个窗口内反复报告相同的空缺。
        let repeated = self
            .burst
            .is_some_and(|(at, active)| active || now - at >= Duration::from_millis(800));
        if loss.missing >= 4 || repeated {
            self.burst = Some((now, true));
        } else if self.burst.is_none() {
            self.burst = Some((now, false));
        }
    }

    fn voice_pressure(&self, queued: Duration, missing: u8) -> VoicePressure {
        // 浅队列很快开始丢包，等不到几十毫秒的延迟增长。至少两次排队才采用这条信号。
        let repeated = queued.min(self.queued);
        if missing >= 18 && repeated >= Duration::from_millis(10).max(self.jitter()) {
            return VoicePressure::Saturated;
        }
        // 新出现的延迟尖峰先按一半计。只在排队超过正常抖动时参考缺包。
        let sustained = repeated.max(queued / 2);
        // 收包完整时给正常抖动留出更多余量，避免误用双帧包放大偶发丢包。
        let factor = if missing < 3 { 4 } else { 3 };
        let noise = self.variation.min(Duration::from_millis(25)) * factor;
        let delay = sustained.saturating_sub(noise).as_millis();
        // 正常波动也可能伴随随机丢包。刚到暂停提速的程度时，仍以纠错为主。
        let loss = if delay >= 13 { missing } else { 0 };
        match (delay, loss) {
            (70.., _) | (_, 18..) => VoicePressure::Saturated,
            (30.., _) | (_, 5..) => VoicePressure::Heavy,
            (18.., _) | (_, 4..) => VoicePressure::Queued,
            // 缓慢堆积也会抬高波动估计。连续两次明显高于近期波动时，先节约包头。
            _ if self.variation <= Duration::from_millis(16)
                && repeated >= Duration::from_millis(16) + self.variation * 3 =>
            {
                VoicePressure::Queued
            }
            (11.., _) => VoicePressure::Hold,
            // 突然积压也会推高抖动估计。明显超过近期波动时，至少先别提速。
            _ if queued >= Duration::from_millis(8).max(self.variation * 5 / 2) => {
                VoicePressure::Hold
            }
            _ => VoicePressure::Clear,
        }
    }

    pub fn feedback<'a>(samples: impl Iterator<Item = &'a Self>) -> Option<VoiceFeedback> {
        let mut samples = samples.peekable();
        let mut best = samples.peek()?.pressure;
        let mut worst = best;
        let mut least = u8::MAX;
        let mut missing = 0;
        let mut bursts = false;
        for sample in samples {
            best = best.min(sample.pressure);
            worst = worst.max(sample.pressure);
            if let Some(n) = sample.missing {
                bursts |= sample.burst.is_some_and(|(_, active)| active);
                least = least.min(n);
                missing = missing.max(n);
            }
        }
        // 若首次确认时某位听众的下行已经堵满，测出的额外延迟可能接近零。
        // 有其他听众收包正常且这一路缺了至少半个窗口，才单凭缺包减少发包次数。
        if least <= 3 && missing >= 24 {
            worst = worst.max(VoicePressure::Heavy);
        }
        Some(VoiceFeedback {
            best,
            worst,
            missing,
            bursts,
        })
    }
}

#[test]
fn one_slow_listener_cannot_saturate_the_common_uplink() {
    let clear = Delays {
        missing: Some(0),
        ..Default::default()
    };
    let feedback = |a, b| Delays::feedback([a, b].into_iter()).unwrap();
    let variable = Delays {
        missing: Some(12),
        queued: Duration::from_millis(6),
        ..Default::default()
    };
    let mixed = feedback(&variable, &clear);
    assert_eq!(mixed.worst, VoicePressure::Clear);
    assert_eq!(mixed.missing, 12);

    let slow = Delays {
        missing: Some(24),
        ..Default::default()
    };
    let isolated = feedback(&slow, &clear);
    assert_eq!(isolated.best, VoicePressure::Clear);
    assert_eq!(isolated.worst, VoicePressure::Heavy);
    assert_eq!(isolated.missing, 24);
    // 各路都在丢包或缺少对照时，不能只凭缺包认定拥塞。
    let losses = VoiceFeedback {
        missing: 24,
        ..Default::default()
    };
    assert_eq!(feedback(&slow, &slow), losses);
    assert_eq!(feedback(&slow, &Delays::default()), losses);
}

#[test]
fn short_bursts_need_distinct_reports_on_the_same_path() {
    let start = Instant::now();
    let loss = Some(VoiceLoss {
        missing: 2,
        clustered: true,
    });
    let mut a = Delays::default();
    let mut b = Delays::default();
    let feedback = |a: &Delays, b: &Delays| Delays::feedback([a, b].into_iter()).unwrap();
    a.observe_loss(start, loss);
    a.observe_loss(start + Duration::from_millis(80), loss);
    b.observe_loss(start + Duration::from_secs(1), loss);
    assert!(!feedback(&a, &b).bursts);

    a.observe_loss(start + Duration::from_secs(2), loss);
    let repeated = feedback(&a, &b);
    assert!(repeated.bursts);
    assert_eq!(repeated.missing, 2);
    a.observe_loss(start + Duration::from_secs(12), Some(VoiceLoss::default()));
    assert!(!feedback(&a, &b).bursts);
}

#[test]
fn voice_loss_needs_forward_queueing_even_across_a_clock_wrap() {
    let mut delays = Delays::default();
    let now = Instant::now();
    let ms = Duration::from_millis;
    delays.observe(now, 0, ms(70), None);
    let feedback = |elapsed_ms| {
        Some(Reception {
            elapsed_ms,
            loss: VoiceLoss {
                missing: 18,
                clustered: false,
            },
        })
    };
    // 两个相对时钟差 50 ms。本地时钟随后回绕，回程比平时慢 100 ms。
    delays.observe(now, u32::MAX - 29, ms(70), feedback(20));
    delays.observe(now + ms(1100), 970, ms(170), feedback(1020));
    assert_eq!(delays.pressure, VoicePressure::Clear);

    // 相同的缺包数，只有去程也在排队时才应让语音合包。
    delays.observe(now + ms(2035), 1970, ms(105), feedback(2050));
    assert_eq!(delays.pressure, VoicePressure::Hold);
    // 仅一次突增也可能是随机抖动。下一轮仍然排队和缺包时，再按持续拥塞处理。
    delays.observe(now + ms(3035), 2970, ms(105), feedback(3050));
    assert_eq!(delays.pressure, VoicePressure::Saturated);
}
