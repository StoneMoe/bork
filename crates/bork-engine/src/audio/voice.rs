//! 各第一跳共用一份麦克风编码。个别下行紧张时先节约包头，共同上行拥塞时再降到窄带。
use bork_core::room::{VoiceFeedback, VoicePressure};
use bork_media::Encoder;
use std::time::{Duration, Instant};

const NORMAL: u8 = Encoder::DEFAULT_KBPS;
const FIRST_PAIR: u8 = 18; // 入房时的双帧预算，给首批反馈和成员同步留出上行。
const FIRST_SINGLE: u8 = 16; // 由双帧改为单帧时，先用较小的载荷抵消增加的包头。
const SINGLE_STEP: u8 = 24;
const MIN_KBPS: u8 = 12;
const REDUCED: u8 = 36;
const PAIR_TARGET: u8 = 21; // 合包时给受限的听众多留一些余量。共同拥塞时还可以继续降。
const START_STEP: Duration = Duration::from_millis(750);
const HOLD: Duration = Duration::from_secs(20);
const STEP: Duration = Duration::from_secs(2);

#[derive(Clone, Copy, Default)]
pub(super) enum Rate {
    #[default]
    Full,
    Redundant(u8), // 每包附带的前帧数。
    Starting {
        kbps: u8,
        next: Instant,
    },
    Delayed {
        at: Instant, // 开始减小载荷的时刻，等下一轮确认是否仍在排队。
        copies: u8,
    },
    Limited {
        kbps: u8,
        paired: bool,
        copies: u8,
        retry: Instant,
    },
}

impl Rate {
    pub fn start(now: Instant) -> Self {
        Self::Starting {
            kbps: FIRST_PAIR,
            next: now + START_STEP,
        }
    }

    // 可用码率包括副本。升降档只根据这个预算，不能把减少单帧大小误当成出口降速。
    fn kbps(self) -> u8 {
        match self {
            Self::Limited { kbps, .. } | Self::Starting { kbps, .. } => kbps,
            Self::Delayed { .. } => REDUCED,
            Self::Full | Self::Redundant(_) => NORMAL,
        }
    }

    pub fn copies(self) -> usize {
        match self {
            Self::Redundant(n)
            | Self::Delayed { copies: n, .. }
            | Self::Limited { copies: n, .. } => n.into(),
            _ => 0,
        }
    }

    pub fn encoder_kbps(self) -> u8 {
        let new_frames = if self.paired() { 2 } else { 1 };
        self.kbps() * new_frames / (new_frames + self.copies() as u8)
    }

    pub fn muted(mut self) -> Self {
        match &mut self {
            Self::Delayed { .. } | Self::Redundant(_) => return Self::Full,
            Self::Limited { copies, .. } => *copies = 0,
            _ => {}
        }
        self
    }

    pub fn paired(self) -> bool {
        // 成员信息和第一批语音共用出口。先给控制包留出上行，否则拥塞时
        // 连第一份反馈都可能送不到，通话也就无法及时降速。
        matches!(
            self,
            Self::Starting {
                kbps: FIRST_PAIR,
                ..
            } | Self::Limited { paired: true, .. }
        )
    }

    fn limited(now: Instant, kbps: u8, paired: bool) -> Self {
        Self::limited_until(now + HOLD, kbps, paired)
    }

    fn limited_until(retry: Instant, kbps: u8, paired: bool) -> Self {
        Self::Limited {
            kbps,
            paired,
            copies: 0,
            retry,
        }
    }

    pub fn next(self, now: Instant, feedback: VoiceFeedback, bulk_constrained: bool) -> Self {
        let VoiceFeedback {
            best,
            worst,
            missing,
            bursts,
        } = feedback;
        let next = match self {
            Self::Starting { next, .. } => self.startup(now, feedback, next),
            Self::Limited { retry, .. } => self.adjust(now, best, worst, retry),
            _ if bulk_constrained || worst >= VoicePressure::Queued => self.congested(now, best),
            _ => self.normal(now, best, missing),
        };
        // 连续丢掉几个包时，总缺包数可能很低。减速后也按当前预算计算能保留多少副本。
        let protect = !bulk_constrained && (bursts || self.needs_copies(missing, next.paired()));
        if protect && bursts && matches!(next, Self::Full | Self::Redundant(_)) {
            return Self::Redundant(3);
        }
        next.protect_limited(protect)
    }

    // 只在缺包明显时牺牲单帧码率。合包丢一次就会缺两帧，需要更早保护。
    fn needs_copies(self, missing: u8, paired: bool) -> bool {
        let threshold = match (paired, self.copies() > 0) {
            (false, false) => 7,
            (true, true) => 1,
            _ => 3,
        };
        missing >= threshold
    }

    // 合包后丢一包会连续丢两帧。减速后也尽量留一到两个副本。
    // 拥塞控制可能保持原档位，仍须根据最新的缺包和文件退让情况重新计算。
    fn protect_limited(mut self, enabled: bool) -> Self {
        let kbps = self.kbps();
        let fresh = if self.paired() { 2 } else { 1 };
        if let Self::Limited { copies, .. } | Self::Delayed { copies, .. } = &mut self {
            *copies = if enabled {
                (kbps * fresh / MIN_KBPS).saturating_sub(fresh).min(2)
            } else {
                0
            };
        }
        self
    }

    fn redundant(self, missing: u8) -> Self {
        // 连续丢包时多带一个副本，代价是每帧可用的码率从 16 降到 12 kbps。
        // 降低保护级别时用更低的门槛，避免小幅波动触发频繁切换。
        let threshold = if matches!(self, Self::Redundant(3)) {
            6
        } else {
            12
        };
        Self::Redundant(if missing >= threshold { 3 } else { 2 })
    }

    // 队列刚消退时，新的缺包反馈不能把码率立即抬回满速。
    fn settle(at: Instant) -> Self {
        Self::limited_until(at + STEP, REDUCED, false)
    }

    fn normal(self, now: Instant, best: VoicePressure, missing: u8) -> Self {
        if best == VoicePressure::Hold {
            return Self::settle(now);
        }
        if let Self::Delayed { at, .. } = self {
            return Self::settle(at);
        }
        if self.needs_copies(missing, false) {
            return self.redundant(missing);
        }
        Self::Full
    }

    fn congested(self, now: Instant, best: VoicePressure) -> Self {
        if best == VoicePressure::Saturated {
            return Self::limited(now, PAIR_TARGET, true);
        }
        // 同一批心跳的回复可能陆续到达。仅部分路径异常时，多观察一轮，避免一次抖动触发合包。
        let wait = if best < VoicePressure::Queued {
            1300
        } else {
            600
        };
        match self {
            Self::Full | Self::Redundant(_) => Self::Delayed { at: now, copies: 0 },
            Self::Delayed { at, .. } if now - at < Duration::from_millis(wait) => self,
            // 各条路径都轻微排队时，减少包头已经能腾出较多上行。先保留语音细节。
            _ if best == VoicePressure::Queued => Self::limited(now, 42, true),
            _ => Self::limited(now, SINGLE_STEP, true),
        }
    }

    fn startup(self, now: Instant, feedback: VoiceFeedback, next: Instant) -> Self {
        let VoiceFeedback {
            best,
            worst,
            missing,
            ..
        } = feedback;
        // 刚切到单帧后，增加的包头已经占满出口时，先退回双帧。
        let probing = !self.paired() && self.kbps() <= SINGLE_STEP;
        if probing && best >= VoicePressure::Hold && worst >= VoicePressure::Queued {
            return Self::limited(now, PAIR_TARGET, true);
        }
        let crowded = self.paired() && best >= VoicePressure::Queued && missing >= 3;
        if best >= VoicePressure::Heavy || crowded {
            return Self::limited(now, FIRST_PAIR, true);
        }
        if now < next {
            return self;
        }
        self.start_step(now, feedback)
    }

    fn start_step(self, now: Instant, feedback: VoiceFeedback) -> Self {
        // 一名听众的下行会同时收到多路语音。其他路径畅通时，也要控制包头开销。
        if feedback.worst >= VoicePressure::Queued {
            return if self.paired() {
                self
            } else {
                Self::limited(now, PAIR_TARGET, true)
            };
        }
        if feedback.best >= VoicePressure::Hold {
            return self;
        }
        if self.kbps() >= SINGLE_STEP && self.needs_copies(feedback.missing, false) {
            return self.redundant(feedback.missing);
        }
        let kbps = match self.kbps() {
            FIRST_PAIR => FIRST_SINGLE,
            FIRST_SINGLE => SINGLE_STEP,
            SINGLE_STEP => REDUCED,
            REDUCED => 42,
            _ => return Self::Full,
        };
        Self::Starting {
            kbps,
            next: now + START_STEP,
        }
    }

    fn adjust(
        self,
        now: Instant,
        best: VoicePressure,
        worst: VoicePressure,
        retry: Instant,
    ) -> Self {
        // 刚退让后，给已交给系统的包留出排空时间。
        if retry.saturating_duration_since(now) > HOLD - Duration::from_millis(1600) {
            return self;
        }
        if best >= VoicePressure::Queued {
            return Self::limited(now, self.lower(best), true);
        }
        if let Some(rate) = self.limit_single(now, best, worst) {
            return rate;
        }
        // 多人争用同一位听众的下行时各自节约包头。仅个别路径排队时保留音质下限。
        if worst >= VoicePressure::Queued && self.kbps() >= 15 {
            return Self::limited(now, (self.kbps() - 3).clamp(15, PAIR_TARGET), true);
        }
        self.recover(now, retry, best, worst)
    }

    fn limit_single(self, now: Instant, best: VoicePressure, worst: VoicePressure) -> Option<Self> {
        if self.paired() || self.kbps() < REDUCED {
            return None;
        }
        if worst >= VoicePressure::Queued {
            return Some(Self::Delayed { at: now, copies: 0 });
        }
        (best == VoicePressure::Hold).then(|| Self::settle(now))
    }

    fn recover(
        self,
        now: Instant,
        retry: Instant,
        best: VoicePressure,
        worst: VoicePressure,
    ) -> Self {
        // 部分路径仍在排队时延后升档。仅有轻微波动时，最多多等一步。
        if self.paired() && (best == VoicePressure::Hold || worst >= VoicePressure::Queued) {
            return Self::limited_until(retry.max(now + Duration::from_secs(3)), self.kbps(), true);
        }
        let wait = worst >= VoicePressure::Hold && now < retry + STEP;
        if now < retry || best != VoicePressure::Clear || wait {
            return self;
        }
        let (kbps, paired) = self.raise();
        if !paired && kbps >= NORMAL {
            return Self::Full;
        }
        Self::limited_until(now + STEP, kbps, paired)
    }

    fn lower(self, pressure: VoicePressure) -> u8 {
        let severe = pressure == VoicePressure::Saturated;
        // 恢复单帧发包后再次排队，先退回双帧。只降几 kbps 可能无法及时排空队列。
        if !self.paired() {
            return if severe { SINGLE_STEP } else { REDUCED };
        }
        match self.kbps() {
            n if n > SINGLE_STEP => (n - 8).min(if severe { SINGLE_STEP } else { NORMAL }),
            n => (n - 6).max(MIN_KBPS),
        }
    }

    fn raise(self) -> (u8, bool) {
        // 恢复单帧发包后，每秒多约 30 kb 的 IPv4、UDP 和房间包头。先降低载荷，避免上行突增。
        if self.paired() && self.kbps() >= 45 {
            return (FIRST_SINGLE, false);
        }
        // 窄带恢复时，增加相同的码率会占用更大比例的上行。
        let step = match (self.paired(), self.kbps()) {
            (true, ..27) => 1,
            (true, ..30) => 2,
            _ => 3,
        };
        ((self.kbps() + step).min(NORMAL), self.paired())
    }
}

#[test]
fn one_slow_listener_reduces_packet_rate_without_using_the_lowest_budget() {
    let weak = VoiceFeedback {
        worst: VoicePressure::Queued,
        ..VoiceFeedback::default()
    };
    let mut now = Instant::now();
    let mut rate = Rate::Full.next(now, weak, false);
    assert!(!rate.paired());

    // 其他路径始终畅通。不能因其中任意一人收包正常就把包头开销加回来。
    for _ in 0..30 {
        now += STEP;
        rate = rate.next(now, weak, false);
        assert!(rate.paired());
        assert!(rate.kbps() > MIN_KBPS);
    }
    for _ in 0..60 {
        now += STEP;
        rate = rate.next(now, VoiceFeedback::default(), false);
    }
    assert!(!rate.paired());
    assert_eq!(rate.encoder_kbps(), NORMAL);
}
