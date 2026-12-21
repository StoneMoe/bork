use bork_media::SystemEncoder;
use std::time::{Duration, Instant};

type Size = (u32, u32);

const SIZES: [Size; 5] = [
    (2560, 1440),
    (1920, 1080),
    (1280, 720),
    (960, 540),
    (640, 360),
];
const LOWEST: usize = SIZES.len() - 1;
const LOW_AUDIO: i32 = 64_000;

#[derive(Debug, Clone, Copy)]
pub(crate) enum Feedback {
    Hold(&'static str),
    Backlog {
        budget: usize,
        saturated: Duration,
        expired: bool, // 队列已排空，但本次发送有过期分片。
        audio: bool,
    },
    Stable(usize), // 每份画面的发送预算，单位为字节每秒。
}

// 与决策一起跨线程传递采样值。下一帧到达时，网络队列可能已经排空。
#[derive(Clone, Copy)]
pub(crate) struct Observation {
    pub feedback: Feedback,
    pub copies: usize,
    pub queued: Duration,
    pub extra_rtt: Duration,
    pub expired: u64,
}

impl Observation {
    pub fn log_pause(self, pressure: Duration, retry: Option<Duration>) {
        let Feedback::Backlog {
            saturated, expired, ..
        } = self.feedback
        else {
            return;
        };
        tracing::warn!(
            expired,
            insufficient_ms = pressure.as_millis(),
            saturated_ms = saturated.as_millis(),
            retry_ms = retry.map(|d| d.as_millis()),
            copies = self.copies,
            budget_bps = self.budget_bps(),
            queue_ms = self.queued.as_millis(),
            extra_rtt_ms = self.extra_rtt.as_millis(),
            expired_packets = self.expired,
            "最低档仍拥塞，暂停共享发送，首跳延迟偏高时延后恢复"
        );
    }

    pub fn budget_bps(self) -> Option<usize> {
        match self.feedback {
            Feedback::Stable(budget) | Feedback::Backlog { budget, .. } => Some(budget * 8),
            Feedback::Hold(_) => None,
        }
    }
}

pub(super) struct Quality {
    level: usize,
    ceiling: usize, // 只记录编码器无法打开的档位。
    pub bitrate: i32,
    pub video_limit: Option<u32>, // 积压时的临时视频码率上限，单位 bit/s。
    last: Option<Instant>,
    pressure: Duration,
    stable: Duration,
    raised_at: Option<Instant>,
    retry_at: Option<Instant>,
    next_report: Option<Instant>, // 只限制无动作时的说明，不参与调节。
}

impl Default for Quality {
    fn default() -> Self {
        Self {
            level: 0,
            ceiling: 0,
            bitrate: SystemEncoder::BITRATE,
            video_limit: None,
            last: None,
            pressure: Duration::ZERO,
            stable: Duration::ZERO,
            raised_at: None,
            retry_at: None,
            next_report: None,
        }
    }
}

fn video_bitrate((w, h): Size) -> u32 {
    unsafe { super::windows::bork_screen_video_bitrate(w, h, w) }
}

// 按编码器的目标码率预留 25% 的余量。
pub(crate) fn budget_for(size: Size) -> usize {
    video_bitrate(size) as usize * 5 / 32
}

impl Quality {
    pub fn size(&self) -> Size {
        SIZES[self.level]
    }

    pub fn take_pause(&mut self, feedback: &Feedback) -> Option<Duration> {
        let Feedback::Backlog {
            saturated, expired, ..
        } = feedback
        else {
            return None;
        };
        if self.level == LOWEST
            && ((*expired && self.video_limit.is_some())
                || self.pressure.max(*saturated) >= Duration::from_secs(2))
        {
            return Some(std::mem::take(&mut self.pressure));
        }
        None
    }

    pub fn limit_encoder(&mut self, max_width: u32, changed: bool) {
        // 上一种编码器的尺寸限制不适用于新编码器。保留当前档位，仍按网络反馈逐步升档。
        if changed {
            self.ceiling = 0;
        }
        while self.level < LOWEST && self.size().0 > max_width {
            self.level += 1;
            self.ceiling = self.level;
        }
    }

    pub fn reject_upgrade(&mut self) {
        self.level += 1;
        self.ceiling = self.level;
        self.raised_at = None;
    }

    pub fn oversized(&mut self, now: Instant, visible: Size) {
        // 复杂桌面可能只出现几秒。单帧大小无法说明编码器的分辨率上限。
        self.lower(now, visible, true);
        self.retry_at = Some(now + Duration::from_secs(15));
    }

    pub fn retry_in(&self, now: Instant) -> Duration {
        self.retry_at
            .map_or(Duration::ZERO, |at| at.saturating_duration_since(now))
    }

    pub fn should_report(&mut self, now: Instant, changed: bool, copies: usize) -> bool {
        if !changed && (copies == 0 || self.next_report.is_some_and(|at| now < at)) {
            return false;
        }
        self.next_report = Some(now + Duration::from_secs(10));
        true
    }

    // 计时值取自触发该次判断的分支，降档或恢复后原计时器会清零。
    pub fn observe(
        &mut self,
        now: Instant,
        visible: Size,
        feedback: Feedback,
    ) -> (&'static str, Duration) {
        let elapsed = now - self.last.replace(now).unwrap_or(now);
        // 只累计有反馈的时间。设备停帧和恢复后的第一帧不能代表中间的网络状况。
        if elapsed > Duration::from_secs(1) {
            self.stable = Duration::ZERO;
            self.pressure = Duration::ZERO;
        }
        let dt = elapsed.min(Duration::from_millis(200));
        match feedback {
            // 静止窗口只有补帧时才会再采样。限码后仍发不完一帧，逐档降低分辨率。
            Feedback::Backlog { expired: true, .. } if self.video_limit.is_some() => {
                self.lower(now, visible, false);
                (
                    "限码后分片仍过期，降低分辨率",
                    bork_core::room::VIDEO_MAX_AGE,
                )
            }
            Feedback::Backlog { budget, audio, .. } => {
                self.backlog(now, visible, dt, budget, audio)
            }
            Feedback::Stable(budget) => {
                self.pressure = self.pressure.saturating_sub(dt * 2);
                self.stable += dt;
                let stable = self.stable;
                (self.recover(now, visible, budget), stable)
            }
            Feedback::Hold(reason) => {
                self.pressure = self.pressure.saturating_sub(dt);
                self.stable = self.stable.saturating_sub(dt);
                (reason, self.stable)
            }
        }
    }

    fn backlog(
        &mut self,
        now: Instant,
        visible: Size,
        dt: Duration,
        budget: usize,
        audio: bool,
    ) -> (&'static str, Duration) {
        self.stable = self.stable.saturating_sub(dt * 3);
        // 用每份发送预算的 5/8 编码，剩余带宽排空旧帧。避免瞬时低速直接抹掉文字细节。
        let target = video_bitrate(self.size());
        let minimum = target * 2 / 5;
        let limit = (budget as u32 * 5).clamp(minimum, target * 4 / 5);
        let Some(old) = self.video_limit else {
            self.video_limit = Some(limit);
            self.stable = Duration::ZERO;
            return ("首次积压，先限码率和采样帧率", self.pressure);
        };
        let tighten = limit < old * 3 / 4;
        if tighten {
            self.video_limit = Some(limit);
        }
        if self.level == LOWEST {
            self.minimum_backlog(dt, budget * 8 < minimum as usize, audio);
            let reason = if tighten {
                "最低档仍积压，进一步限码"
            } else {
                "最低档，检查预算和持续拥塞时间"
            };
            return (reason, self.pressure);
        }
        // 单张大帧可能触发多次排队反馈。等降低码率后仍持续积压才缩小画面。
        let starved = budget < budget_for(SIZES[LOWEST]);
        self.pressure += if starved { dt * 2 } else { dt };
        if self.pressure < Duration::from_millis(600) {
            let reason = if tighten {
                "发送预算下降，进一步限码并保留分辨率"
            } else {
                "积压尚短，保留分辨率"
            };
            return (reason, self.pressure);
        }
        if audio && starved {
            self.bitrate = LOW_AUDIO;
        }
        let pressure = self.pressure;
        self.lower(now, visible, false);
        let reason = if starved {
            "预算低于最低档所需，加快降档"
        } else {
            "限码后持续积压，降低分辨率"
        };
        (reason, pressure)
    }

    fn minimum_backlog(&mut self, dt: Duration, insufficient: bool, audio: bool) {
        // 最低档若连压低后的目标码率也发不完，持续积压会让预测帧整段失效。
        // 此时网络可能已经排空，但本机仍在反复发送过期画面。
        if insufficient {
            self.pressure += dt;
        } else {
            self.pressure = self.pressure.saturating_sub(dt);
        }
        if audio && self.pressure >= Duration::from_millis(600) {
            self.bitrate = LOW_AUDIO;
        }
    }

    fn lower(&mut self, now: Instant, (width, height): Size, oversized: bool) {
        self.stable = Duration::ZERO;
        self.pressure = Duration::ZERO;
        // 只退一档，跳过不会改变小窗口画面和码率的档位。
        let next = (self.level + 1..=LOWEST).find(|&i| {
            let (w, h) = SIZES[i];
            width > w || height > h || (!oversized && w <= 960)
        });
        if let Some(i) = next {
            self.level = i;
        }
        if self
            .raised_at
            .take()
            .is_some_and(|t| now - t < Duration::from_secs(5))
        {
            self.retry_at = Some(now + Duration::from_secs(12));
        }
    }

    fn recover(&mut self, now: Instant, visible: Size, budget: usize) -> &'static str {
        if self.stable < Duration::from_secs(2) {
            return "等待稳定反馈";
        }
        if self.bitrate < SystemEncoder::BITRATE {
            self.bitrate = if self.bitrate == LOW_AUDIO {
                96_000
            } else {
                SystemEncoder::BITRATE
            };
            self.stable = Duration::ZERO;
            return "先恢复共享系统声音";
        }
        if let Some(reason) = self.hold_size(now, visible) {
            return self.recover_bitrate(budget, reason);
        }
        let enough = budget >= budget_for(SIZES[self.level - 1]);
        if !enough && self.stable < Duration::from_secs(6) {
            return self.recover_bitrate(budget, "预算不足以升档，等待稳定后试升");
        }
        self.level -= 1;
        self.raised_at = Some(now);
        self.stable = Duration::ZERO;
        if enough {
            "预算充足，升一档"
        } else {
            "长时间稳定，试升一档"
        }
    }

    fn recover_bitrate(&mut self, budget: usize, reason: &'static str) -> &'static str {
        if self.video_limit.is_some() {
            if budget < budget_for(self.size()) && self.stable < Duration::from_secs(6) {
                return "当前档预算不足，保留限码";
            }
            self.video_limit = None;
            return "解除临时限码和限帧";
        }
        reason
    }

    fn hold_size(&self, now: Instant, (w, h): Size) -> Option<&'static str> {
        if self.level <= self.ceiling {
            return Some(if self.ceiling == 0 {
                "已在最高档"
            } else {
                "已到当前编码器的分辨率上限"
            });
        }
        if self.retry_at.is_some_and(|at| now < at) {
            return Some("等待升档冷却结束");
        }
        let (max_w, max_h) = self.size();
        (max_w >= 1280 && w < max_w && h < max_h).then_some("当前档已容纳整个窗口")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const BACKLOG: Feedback = Feedback::Backlog {
        expired: false,
        budget: 6_000,
        audio: true,
        saturated: Duration::ZERO,
    };
    const CLEAR: Feedback = Feedback::Stable(1_500_000);

    fn feed(q: &mut Quality, now: &mut Instant, samples: usize, feedback: Feedback) {
        for _ in 0..samples {
            *now += Duration::from_millis(100);
            q.observe(*now, q.size(), feedback);
        }
    }

    #[test]
    fn repeated_static_frame_expiry_limits_then_lowers_then_pauses() {
        let mut q = Quality::default();
        let mut now = Instant::now();
        let expiry = Feedback::Backlog {
            expired: true,
            budget: 48_000,
            audio: false,
            saturated: Duration::ZERO,
        };
        for &size in &SIZES {
            assert!(q.take_pause(&expiry).is_none());
            now += Duration::from_secs(2);
            q.observe(now, q.size(), expiry);
            assert!(q.video_limit.is_some());
            assert_eq!(q.size(), size);
        }
        assert!(q.take_pause(&expiry).is_some());
    }

    #[test]
    fn repeated_feedback_does_not_crowd_out_decisions() {
        let mut q = Quality::default();
        let mut now = Instant::now();
        assert!(!q.should_report(now, false, 0));
        assert!(q.should_report(now, false, 1));
        for _ in 0..90 {
            now += Duration::from_millis(100);
            assert!(!q.should_report(now, false, 1));
        }
        assert!(q.should_report(now, true, 1));
        assert!(!q.should_report(now + Duration::from_secs(1), false, 1));
        assert!(q.should_report(now + Duration::from_secs(10), false, 1));
    }

    #[test]
    fn desktop_switches_slow_capture_without_losing_detail() {
        let mut q = Quality::default();
        let mut now = Instant::now();
        for _ in 0..20 {
            feed(&mut q, &mut now, 2, BACKLOG);
            assert!(q.video_limit.is_some());
            feed(&mut q, &mut now, 10, CLEAR);
        }
        assert_eq!(q.size(), (2560, 1440));
        assert_eq!(q.bitrate, SystemEncoder::BITRATE);
        feed(&mut q, &mut now, 10, CLEAR);
        assert!(q.video_limit.is_none());
    }

    #[test]
    fn sustained_pressure_steps_down_then_restores_sound_and_detail() {
        let mut q = Quality::default();
        let mut now = Instant::now();
        feed(&mut q, &mut now, 4, BACKLOG);
        assert_eq!(q.size(), (1920, 1080));
        assert_eq!(q.bitrate, LOW_AUDIO);
        feed(&mut q, &mut now, 12, BACKLOG);
        assert_eq!(q.size(), (640, 360));
        assert!(q.take_pause(&BACKLOG).is_none());
        feed(&mut q, &mut now, 20, BACKLOG);
        assert!(q.take_pause(&BACKLOG).unwrap() >= Duration::from_secs(2));
        assert!(q.take_pause(&BACKLOG).is_none());
        assert!(
            q.take_pause(&Feedback::Backlog {
                budget: 6_000,
                audio: true,
                expired: false,
                saturated: Duration::from_secs(2)
            })
            .is_some()
        );
        now += Duration::from_secs(30);
        feed(&mut q, &mut now, 1, CLEAR);
        assert_eq!(q.bitrate, LOW_AUDIO);
        feed(&mut q, &mut now, 40, CLEAR);
        assert_eq!(q.bitrate, SystemEncoder::BITRATE);
        assert_eq!(q.size(), (640, 360));
        feed(&mut q, &mut now, 100, CLEAR);
        assert_eq!(q.size(), (2560, 1440));
        feed(&mut q, &mut now, 4, BACKLOG);
        feed(&mut q, &mut now, 60, CLEAR);
        assert_eq!(q.size(), (1920, 1080));
    }

    #[test]
    fn transient_oversize_recovers_but_encoder_limit_remains() {
        let mut q = Quality::default();
        let mut now = Instant::now();
        q.limit_encoder(1920, false);
        q.oversized(now, (1600, 900));
        feed(&mut q, &mut now, 100, CLEAR);
        assert_eq!(q.size(), (1280, 720));
        feed(&mut q, &mut now, 100, CLEAR);
        assert_eq!(q.size(), (1920, 1080));
    }
}
