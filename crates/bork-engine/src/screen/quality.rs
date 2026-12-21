use bork_media::SystemEncoder;
use std::time::{Duration, Instant};

type Size = (u32, u32);

// 顺序按编码器的尺寸上限。实际画面可能是小窗口或带黑边的竖屏。
const SIZES: [Size; 6] = [
    (2560, 1440),
    (1920, 1080),
    (1280, 720),
    (960, 540),
    (640, 360),
    (320, 180),
];
const LOWEST: usize = SIZES.len() - 1;
const LOW_AUDIO: i32 = 64_000;

pub(crate) enum Feedback {
    Hold,
    Backlog {
        budget: usize,
        saturated: Duration,
        audio: bool,
    },
    Stable(usize), // 当前每份画面的发送预算，单位为字节每秒。
}

pub(super) struct Quality {
    level: usize,
    ceiling: usize, // 网络改善不能解除关键帧大小和硬件编码器的限制。
    pub bitrate: i32,
    stable: Option<(Instant, Instant)>, // 连续稳定样本的起止时刻。
    raised_at: Option<Instant>,
    retry_at: Option<Instant>,
}

impl Default for Quality {
    fn default() -> Self {
        Self {
            level: 0,
            ceiling: 0,
            bitrate: SystemEncoder::BITRATE,
            stable: None,
            raised_at: None,
            retry_at: None,
        }
    }
}

// 低档编码约需 3.3 bit/像素，按 4 bit 估算，顶档按 8 Mbps 编码上限留 25% 余量。
pub(crate) fn budget_for((w, h): Size) -> usize {
    (w * h / 2).min(1_250_000) as usize
}

impl Quality {
    pub fn size(&self) -> Size {
        SIZES[self.level]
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

    pub fn should_pause(&self, feedback: &Feedback) -> bool {
        self.level == LOWEST
            && matches!(feedback, Feedback::Backlog { saturated, .. }
            if *saturated >= Duration::from_secs(2))
    }

    pub fn oversized(&mut self, visible: Size) {
        self.lower(visible, None);
        self.ceiling = self.level;
        self.stable = None;
    }

    // 只回到刚才仍可工作的档位。当前来源不再尝试打开失败的编码尺寸。
    pub fn reject_upgrade(&mut self) {
        self.level += 1;
        self.ceiling = self.level;
        self.raised_at = None;
    }

    pub fn observe(&mut self, now: Instant, visible: Size, feedback: Feedback) {
        match feedback {
            Feedback::Backlog { budget, audio, .. } => {
                if audio && budget < budget_for(SIZES[LOWEST]) {
                    self.bitrate = LOW_AUDIO;
                }
                self.lower(visible, Some(budget));
                self.back_off(now);
            }
            Feedback::Stable(budget) => self.recover(now, visible, budget),
            Feedback::Hold => self.stable = None,
        }
    }

    fn lower(&mut self, (width, height): Size, budget: Option<usize>) {
        // 小窗口也可能在用高码率。最低三档即使没有改变尺寸，也会降低编码码率。
        let next = (self.level + 1..=LOWEST).find(|&i| {
            let (w, h) = SIZES[i];
            let smaller = width > w || height > h;
            match budget {
                None => smaller,
                Some(b) => i == LOWEST || (smaller || w <= 960) && budget_for((w, h)) <= b,
            }
        });
        if let Some(i) = next {
            self.level = i;
        }
    }

    fn back_off(&mut self, now: Instant) {
        self.stable = None;
        if self
            .raised_at
            .take()
            .is_some_and(|t| now - t < Duration::from_secs(15))
        {
            self.retry_at = Some(now + Duration::from_secs(60));
        }
    }

    fn recover(&mut self, now: Instant, visible: Size, budget: usize) {
        if self.retry_at.is_some_and(|at| now < at) {
            return;
        }
        let elapsed = self.stable_time(now);
        if self.bitrate < SystemEncoder::BITRATE {
            if elapsed < Duration::from_secs(5) {
                return;
            }
            self.bitrate = if self.bitrate == LOW_AUDIO {
                96_000
            } else {
                SystemEncoder::BITRATE
            };
        } else if self.can_enlarge(visible, budget, elapsed) {
            self.level -= 1;
        } else {
            return;
        }
        self.raised_at = Some(now);
        self.stable = None;
    }

    fn stable_time(&mut self, now: Instant) -> Duration {
        // 设备可能成批交帧。没有新样本时不计时，长时间没出帧则重新观察。
        let (start, last) = self.stable.get_or_insert((now, now));
        if now - *last > Duration::from_secs(1) {
            *start = now;
        }
        *last = now;
        now - *start
    }

    fn can_enlarge(&self, (w, h): Size, budget: usize, elapsed: Duration) -> bool {
        if self.level <= self.ceiling {
            return false;
        }
        let (max_w, max_h) = self.size();
        // 从 720p 起，原生小窗口在更大画布上不会获得更高码率。
        if max_w >= 1280 && w < max_w && h < max_h {
            return false;
        }
        // 画面很静时，调度器可能没有足够的数据来探测更高速率。延长观察后再试一档。
        let seconds = if budget >= budget_for(SIZES[self.level - 1]) {
            10
        } else {
            30
        };
        elapsed >= Duration::from_secs(seconds)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn backlog(budget: usize, audio: bool) -> Feedback {
        Feedback::Backlog {
            budget,
            audio,
            saturated: Duration::ZERO,
        }
    }

    fn stable(q: &mut Quality, start: Instant, seconds: std::ops::RangeInclusive<u64>) {
        for s in seconds {
            q.observe(
                start + Duration::from_secs(s),
                q.size(),
                Feedback::Stable(1_500_000),
            );
        }
    }

    #[test]
    fn recovery_needs_active_samples_and_restores_sound_first() {
        let start = Instant::now();
        let mut q = Quality::default();
        q.observe(start, q.size(), backlog(6_000, true));
        stable(&mut q, start, 1..=4);
        q.observe(start + Duration::from_secs(5), q.size(), Feedback::Hold);
        stable(&mut q, start, 6..=9);
        stable(&mut q, start, 30..=34);
        assert_eq!(q.bitrate, LOW_AUDIO);
        stable(&mut q, start, 35..=40);
        assert_eq!(q.bitrate, 96_000);
        stable(&mut q, start, 41..=51);
        assert_eq!(q.bitrate, SystemEncoder::BITRATE);
        assert_eq!(q.size(), (320, 180));
        stable(&mut q, start, 52..=55);
        assert_eq!(q.size(), (640, 360));
    }

    #[test]
    fn failed_trial_waits_and_recovery_respects_the_keyframe_limit() {
        let start = Instant::now();
        let mut q = Quality::default();
        q.oversized((1600, 900));
        assert_eq!(q.size(), (1280, 720));
        q.observe(start, q.size(), backlog(6_000, false));
        stable(&mut q, start, 1..=11);
        assert_eq!(q.size(), (640, 360));
        q.observe(
            start + Duration::from_secs(12),
            q.size(),
            backlog(40_000, false),
        );
        stable(&mut q, start, 13..=71);
        assert_eq!(q.size(), (320, 180));
        stable(&mut q, start, 72..=150);
        assert_eq!(q.size(), (1280, 720));
    }
}
