use super::*;

#[test]
fn a_voice_pair_cannot_cross_capture_sessions() {
    let mut state = MemberState::new("voice", false, false).unwrap();
    let mut audio = Audio::open(Mode::Off, &AudioSettings::default(), &state).unwrap();
    let mic = |generation, timestamp| Encoded {
        generation,
        timestamp,
        deadline: Instant::now() + Duration::from_secs(1),
        copy_until: Instant::now() + Duration::from_secs(1),
        data: Bytes::from_static(&[0, 1]),
    };
    assert!(
        audio
            .packet(mic(audio.gates.generation(), 0), true)
            .is_none()
    );
    // 静音切断未确认的拥塞判断。再次开麦要重新取得连续反馈。
    use bork_core::room::VoicePressure;
    let pressure = |value| VoiceFeedback {
        best: value,
        worst: value,
        ..Default::default()
    };
    audio.voice_feedback(pressure(VoicePressure::Queued), false);
    assert!(matches!(audio.rate, voice::Rate::Delayed { .. }));
    state.muted = true;
    audio.set_muted(&state);
    assert!(audio.held.is_none());
    assert!(matches!(audio.rate, voice::Rate::Full));
    state.muted = false;
    audio.set_muted(&state);
    let generation = audio.gates.generation();
    assert!(audio.packet(mic(generation, 480), true).is_none());
    // 设备重开时没有静音切换。旧录音仍须失效，已暂存的一帧也不能合并。
    audio.gates.invalidate_capture();
    assert!(!audio.valid(&mic(generation, 480)));
    let generation = audio.gates.generation();
    assert_eq!(generation & 1, 0);
    assert!(audio.packet(mic(generation, 960), true).is_none());
    // 设备失效由回调线程先行静音，状态通知可能晚于下一次录音。
    audio.gates.mute_capture();
    audio.gates.set(false, false);
    assert!(
        audio
            .packet(mic(audio.gates.generation(), 1440), true)
            .is_none()
    );
    audio.voice_feedback(pressure(VoicePressure::Saturated), false);
    state.muted = true;
    audio.set_muted(&state);
    assert!(audio.rate.paired());
    let before = mic(audio.gates.generation(), 1920);
    audio.set_voice_targets(false);
    assert!(!audio.valid(&before));
    assert_eq!(audio.gates.generation() & 1, 1);
    assert!(audio.held.is_none());
    assert!(!audio.rate.paired());

    state.muted = false;
    audio.set_muted(&state);
    audio.voice_feedback(
        VoiceFeedback {
            missing: 9,
            ..Default::default()
        },
        false,
    );
    assert_eq!(audio.rate.copies(), 2);
    let generation = audio.gates.generation();
    audio.bundle(mic(generation, 0), None);
    let second = mic(generation, 480);
    let deadline = second.deadline;
    let combined = audio.bundle(second, None);
    assert_eq!(combined.timestamp, 0);
    assert_eq!(combined.deadline, deadline);
    assert_eq!(audio.bundle(mic(generation, 960), None).timestamp, 0);
    audio.voice_feedback(
        VoiceFeedback {
            missing: 14,
            ..Default::default()
        },
        false,
    );
    assert_eq!(audio.bundle(mic(generation, 1440), None).timestamp, 0);
    audio.previous[2].as_mut().unwrap().copy_until = Instant::now();
    assert_eq!(audio.bundle(mic(generation, 1920), None).timestamp, 960);
    assert_eq!(
        audio.bundle(mic(generation + 1, 2400), None).timestamp,
        2400
    );
    state.muted = true;
    audio.set_muted(&state);
    assert!(audio.previous.iter().all(Option::is_none));
    assert!(matches!(audio.rate, voice::Rate::Full));

    // 进入窄带后两个新帧共用包头，只保留预算容许的副本。
    state.muted = false;
    audio.set_muted(&state);
    let generation = audio.gates.generation();
    audio.voice_feedback(
        VoiceFeedback {
            missing: 6,
            ..pressure(VoicePressure::Saturated)
        },
        false,
    );
    assert_eq!(audio.rate.encoder_kbps(), 14);
    assert!(audio.packet(mic(generation, 0), true).is_none());
    assert_eq!(
        audio.packet(mic(generation, 480), true).unwrap().timestamp,
        0
    );
    let primary = mic(generation, 960);
    let deadline = primary.deadline;
    assert!(audio.packet(primary, true).is_none());
    let packet = audio.packet(mic(generation, 1440), true).unwrap();
    assert_eq!(packet.timestamp, 480);
    assert_eq!(packet.deadline, deadline);
    audio.voice_feedback(VoiceFeedback::default(), false);
    assert!(audio.rate.paired());
    assert_eq!(audio.rate.copies(), 0);
    assert!(audio.previous.iter().all(Option::is_none));
    audio.voice_feedback(
        VoiceFeedback {
            missing: 6,
            ..Default::default()
        },
        false,
    );
    assert_eq!(audio.rate.copies(), 1);
    state.muted = true;
    audio.set_muted(&state);
    assert!(audio.previous.iter().all(Option::is_none));
    assert!(audio.rate.paired());
    assert_eq!(audio.rate.copies(), 0);
}
