use super::*;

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
