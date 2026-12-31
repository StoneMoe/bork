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
