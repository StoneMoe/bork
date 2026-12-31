use super::*;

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
