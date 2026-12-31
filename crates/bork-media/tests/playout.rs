use bork_core::{
    protocol::PeerId,
    room::{AudioKind, AudioPacket},
};
use bork_media::*;
use std::time::{Duration, Instant};

fn peer() -> PeerId {
    PeerId::from_bytes([42; 16]).unwrap()
}
fn tone() -> PcmFrame {
    std::array::from_fn(|i| (i as f32 * std::f32::consts::TAU / 48.).sin() * 0.25)
}

fn speech(encoder: &mut Encoder, at: Instant, n: u64) -> AudioPacket {
    // 持续纯音会被语音检测器当成背景，测试连续讲话时要有音高和响度变化。
    let pitch = 2. + ((n / 11) % 4) as f32;
    let gain = 0.25 + 0.015 * (n % 10) as f32;
    let samples = std::array::from_fn(|i| {
        (i as f32 * std::f32::consts::TAU * pitch / FRAME_SAMPLES as f32).sin() * gain
    });
    AudioPacket {
        source: peer(),
        stream: [42; 16],
        kind: AudioKind::Microphone,
        sequence: n + 1,
        timestamp: (n as u32 * FRAME_SAMPLES as u32).wrapping_sub(480),
        data: encoder.encode(&samples).unwrap().unwrap(),
        received: at,
    }
}

#[test]
fn wrap_reorder_and_late_playout() {
    let mut encoder = Encoder::voice().unwrap();
    let mut mixer = Mixer::default();
    let now = Instant::now();
    let frames: Vec<_> = (0..5).map(|n| speech(&mut encoder, now, n)).collect();
    for packet in frames.into_iter().rev() {
        mixer.add(now, packet).unwrap();
    }
    assert!(rms(mixer.mix(now, true).as_flattened()) > 0.01);
    assert_eq!(mixer.speaking().collect::<Vec<_>>(), [peer()]);
    let after = now + Duration::from_millis(120);
    assert_eq!(mixer.mix(after, true), STEREO_SILENCE);
    for n in 12..16 {
        mixer.add(after, speech(&mut encoder, after, n)).unwrap();
    }
    let mut frame = mixer.mix(after, true);
    Gain::default().playback(&mut frame, 0);
    assert_eq!(frame, STEREO_SILENCE);
    assert!(rms(mixer.mix(after, true).as_flattened()) > 0.01);
    mixer.forget(peer());
    assert_eq!(mixer.mix(after, true), STEREO_SILENCE);
    assert!(mixer.speaking().next().is_none());
}

#[test]
fn paired_voice_handles_timestamp_wrap_and_one_playback_deadline() {
    let mut encoder = Encoder::voice().unwrap();
    encoder.set_voice_rate(21).unwrap();
    let start = Instant::now();
    let mut mixer = Mixer::default();
    for i in [0, 2] {
        let mut first = speech(&mut encoder, start, i);
        let second = speech(&mut encoder, start, i + 1);
        first.data = pack_voice(&[&first.data, &second.data]).unwrap();
        mixer.add(start, first).unwrap();
        if i == 0 {
            // 设备交给混音器的是预计播放时刻，通常比实际混音晚一个周期。
            let next = start + Duration::from_millis(10);
            assert_eq!(mixer.mix(next, false), STEREO_SILENCE);
            assert_eq!(mixer.stats().decoded, 0);
        }
    }
    // 首包的第二帧跨过时间戳回绕。下一包的两帧都不能以拆包时刻延长播放寿命。
    for ms in [20, 30] {
        let _ = mixer.mix(start + Duration::from_millis(ms), false);
    }
    assert_eq!(mixer.stats().decoded, 2);
    assert_eq!(
        mixer.mix(start + Duration::from_millis(120), false),
        STEREO_SILENCE
    );
    assert_eq!(mixer.stats().expired, 2);
}

#[test]
fn overlapping_voice_recovers_lost_packets_without_restarting_playout() {
    let mut encoder = Encoder::voice().unwrap();
    encoder.set_voice_rate(16).unwrap();
    let mut mixer = Mixer::default();
    let start = Instant::now();
    let frames = [0, 1, 2, 3, 4, 5, 6, 7, 8, 9].map(|n| speech(&mut encoder, start, n));
    let batch = |start: usize, end: usize| {
        let data = frames[start..=end]
            .iter()
            .map(|p| p.data.as_ref())
            .collect::<Vec<_>>();
        AudioPacket {
            sequence: frames[end].sequence,
            data: pack_voice(&data).unwrap(),
            ..frames[start]
        }
    };
    // 三帧包和四帧包交替。连续丢失三包后，用最新一包补齐缺口。
    for (first, last) in [(0, 2), (1, 3), (1, 4), (5, 8)] {
        mixer.add(start, batch(first, last)).unwrap();
    }
    for i in 0..9 {
        mixer.mix(start + Duration::from_millis(i * 10), false);
    }
    assert_eq!(mixer.stats().decoded, 9);
    // 重叠的帧已播放，不应重新起播。
    let now = start + Duration::from_millis(90);
    mixer.add(now, batch(6, 9)).unwrap();
    mixer.mix(now, false);
    assert_eq!(mixer.stats().decoded, 10);
    assert_eq!(mixer.stats().late, 0);
}

#[test]
fn out_of_order_start_keeps_the_first_frame_until_playback_can_start() {
    let mut mixer = Mixer::default();
    let mut encoder = Encoder::voice().unwrap();
    let now = Instant::now();
    let [first, middle, last] = [0, 1, 2].map(|n| speech(&mut encoder, now, n));
    mixer.add(now, first).unwrap();
    mixer.add(now, last).unwrap();
    assert_eq!(mixer.mix(now, false), STEREO_SILENCE);
    mixer.add(now, middle).unwrap();
    for i in 1..=3 {
        let _ = mixer.mix(now + Duration::from_millis(i * 10), false);
    }
    assert_eq!(mixer.stats().decoded, 3);
    assert_eq!(mixer.stats().concealed, 0);
}

fn screen_sound(encoder: &mut SystemEncoder, at: Instant, n: u64) -> AudioPacket {
    let left_only = tone().map(|v| [v, 0.]);
    AudioPacket {
        source: peer(),
        stream: [42; 16],
        kind: AudioKind::System,
        sequence: n + 1,
        timestamp: n as u32 * FRAME_SAMPLES as u32,
        data: encoder.encode(&left_only).unwrap().unwrap(),
        received: at,
    }
}

#[test]
fn screen_sound_follows_selection_and_never_marks_speaking() {
    let mut mixer = Mixer::default();
    let mut encoder = SystemEncoder::new().unwrap();
    let now = Instant::now();
    for n in 0..3 {
        mixer.add(now, screen_sound(&mut encoder, now, n)).unwrap();
    }
    assert_eq!(mixer.mix(now, true), STEREO_SILENCE);
    mixer.select_screen(Some((peer(), [42; 16])));
    for n in 3..6 {
        mixer.add(now, screen_sound(&mut encoder, now, n)).unwrap();
    }
    assert!(rms(mixer.mix(now, true).as_flattened()) > 0.01);
    assert!(mixer.speaking().next().is_none());
    mixer.select_screen(None);
    assert_eq!(mixer.mix(now, true), STEREO_SILENCE);
}

#[test]
fn screen_audio_keeps_stereo_during_catch_up() {
    let mut encoder = SystemEncoder::new().unwrap();
    let mut mixer = Mixer::default();
    mixer.select_screen(Some((peer(), [42; 16])));
    let now = Instant::now();
    for n in 0..8 {
        mixer.add(now, screen_sound(&mut encoder, now, n)).unwrap();
    }
    for _ in 0..7 {
        let frame = mixer.mix(now, true);
        assert!(rms(&frame.map(|[left, _]| left)) > 0.10);
        assert!(rms(&frame.map(|[_, right]| right)) < 0.01);
    }
    assert_eq!(mixer.stats().accelerated, 1);
    assert_eq!(mixer.stats().decoded, 8);
    assert_eq!(mixer.stats().concealed, 0);
}

#[test]
fn screen_silence_keeps_the_tail_and_quiet_effects() {
    let mut encoder = SystemEncoder::new().unwrap();
    let quiet = tone().map(|v| [0., v * 0.001]);
    for rate in [
        SystemEncoder::BITRATE,
        64_000,
        96_000,
        SystemEncoder::BITRATE,
    ] {
        encoder.set_bitrate(rate).unwrap();
        assert!(encoder.encode(&STEREO_SILENCE).unwrap().is_none());
        let packet = encoder.encode(&quiet).unwrap().unwrap();
        assert_eq!(
            opus::packet::get_nb_channels(&packet).unwrap(),
            opus::Channels::Stereo
        );
        assert!(encoder.encode(&STEREO_SILENCE).unwrap().is_some());
        assert!(encoder.encode(&STEREO_SILENCE).unwrap().is_none());
    }
}

#[test]
fn processing_switches_independently_and_opus_stops_in_silence() {
    let mut processor = Processing::default();
    let mut encoder = Encoder::voice().unwrap();
    for flags in [(true, true), (false, true), (true, false), (false, false)] {
        processor.configure(flags.0, flags.1);
        let mut samples = tone();
        processor.process(&mut samples, &SILENCE, 100);
        assert!(samples.iter().all(|v| v.is_finite() && v.abs() <= 1.));
        if !flags.1 {
            assert_eq!(samples, tone());
        }
    }
    let silent = (0..100)
        .filter(|_| encoder.encode(&SILENCE).unwrap().is_none())
        .count();
    assert!(silent > 50, "静音期间还有 {} 帧待发", 100 - silent);
}

#[test]
fn late_burst_preserves_delayed_frames_and_delay_returns_to_normal() {
    let mut encoder = Encoder::voice().unwrap();
    let mut mixer = Mixer::default();
    let start = Instant::now();
    let mut pending = Vec::new();
    pending.push(speech(&mut encoder, start, 0));
    // 连续说话两秒。一次网络停顿，另一次单包丢失，没有停顿供缓冲重置。
    for tick in 0..200 {
        let now = start + Duration::from_millis(tick * 10);
        let packet = speech(&mut encoder, now, tick + 1);
        if tick != 150 {
            pending.push(packet);
        }
        if !(6..=10).contains(&tick) {
            for mut packet in pending.drain(..) {
                packet.received = now;
                mixer.add(now, packet).unwrap();
            }
        }
        let _ = mixer.mix(now, false);
    }
    let stats = mixer.stats();
    // 停顿持续五个周期，原有余量够播一帧。其余四个周期等待，不丢弃稍后赶到的原帧。
    assert_eq!(stats.concealed, 0);
    assert_eq!(stats.late, 0);
    assert_eq!(stats.fec_attempts, 1);
    assert_eq!(stats.expanded, 4);
    assert_eq!(stats.accelerated, stats.expanded);
    assert_eq!(stats.decoded, 199);
    assert_eq!(stats.decode_errors, 0);
}

#[test]
fn repeated_device_batches_do_not_trigger_periodic_skips() {
    for batch in 2..=4 {
        let mut encoder = Encoder::voice().unwrap();
        let mut mixer = Mixer::default();
        let start = Instant::now();
        for chunk in 0..50 {
            let first = batch * chunk;
            let now = start + Duration::from_millis(first * 10);
            for n in first..first + batch {
                mixer.add(now, speech(&mut encoder, now, n)).unwrap();
            }
            for _ in 0..batch {
                assert!(rms(mixer.mix(now, false).as_flattened()) > 0.01);
            }
        }
        assert_eq!(mixer.stats().decoded, batch * 50);
        assert_eq!(mixer.stats().concealed, 0);
        assert_eq!(mixer.stats().accelerated, 0);
    }
}

#[test]
fn quiet_sources_do_not_duck_speech_and_boosted_mix_is_peak_limited() {
    let now = Instant::now();
    let mut mixer = Mixer::default();
    let mut voice = Encoder::voice().unwrap();
    let mut quiet = Encoder::voice().unwrap();
    for n in 0..5 {
        let packet = speech(&mut voice, now, n);
        let data = quiet.encode(&tone().map(|x| x * 0.01)).unwrap().unwrap();
        for id in 1..=8 {
            mixer
                .add(
                    now,
                    AudioPacket {
                        source: PeerId::from_bytes([id; 16]).unwrap(),
                        data: data.clone(),
                        ..packet
                    },
                )
                .unwrap();
        }
        mixer.add(now, packet).unwrap();
    }
    let _ = mixer.mix(now, false);
    let mut frame = mixer.mix(now, false);
    assert!(rms(frame.as_flattened()) > 0.15);
    let mut gain = Gain::default();
    frame[0] = [-12., 3.];
    frame[1][0] = f32::NAN;
    frame[2][1] = f32::INFINITY;
    assert!(gain.playback(&mut frame, 200));
    assert!(frame.as_flattened().iter().all(|v| v.abs() <= 0.951));
    assert_eq!(frame[0][0], -4. * frame[0][1]);
    let mut last = 0.;
    for _ in 0..100 {
        let mut frame = [[0.1; 2]; FRAME_SAMPLES];
        gain.playback(&mut frame, 200);
        assert!(frame[0][0] >= last);
        last = frame[FRAME_SAMPLES - 1][0];
    }
    assert!((last - 0.4).abs() < 0.001);
}

#[test]
fn persistent_network_delay_step_does_not_cause_a_run_of_losses() {
    let mut mixer = Mixer::default();
    let mut encoder = Encoder::voice().unwrap();
    let start = Instant::now();
    let mut sent = 0;
    for tick in 0..50 {
        let now = start + Duration::from_millis(tick * 10);
        // 从第十个周期起网络整体多 20 ms，之后每个周期仍到达一帧。
        let target = if tick < 10 { tick + 2 } else { tick };
        while sent < target {
            mixer.add(now, speech(&mut encoder, now, sent)).unwrap();
            sent += 1;
        }
        let _ = mixer.mix(now, false);
    }
    let stats = mixer.stats();
    assert_eq!(stats.late, 0);
    assert_eq!(stats.concealed, 0);
    assert_eq!(stats.expanded, 1);
    assert_eq!(stats.decoded, sent);
}

#[test]
fn recurring_bursts_keep_headroom_only_until_delivery_stabilizes() {
    let mut mixer = Mixer::default();
    let mut encoder = Encoder::voice().unwrap();
    let start = Instant::now();
    let mut sent = 0;
    let mut late = 0;
    for tick in 0..800 {
        let now = start + Duration::from_millis(tick * 10);
        // 每隔半秒有三帧一起迟到，五秒后网络恢复。连续发言，不靠静音重启。
        if !(50..500).contains(&tick) || tick % 50 >= 3 {
            while sent <= tick {
                mixer.add(now, speech(&mut encoder, now, sent)).unwrap();
                sent += 1;
            }
        }
        let _ = mixer.mix(now, false);
        if tick == 200 {
            late = mixer.stats().late;
        }
    }
    let stats = mixer.stats();
    assert_eq!(stats.late, late);
    assert!(stats.expanded > 0);
    assert_eq!(stats.expanded, stats.accelerated);
    assert_eq!(sent - stats.decoded - stats.late, 1);
}

#[test]
fn expired_speaker_does_not_silence_fresh_speech_in_the_same_mix() {
    let mut mixer = Mixer::default();
    let mut encoder = Encoder::voice().unwrap();
    let first = Instant::now();
    let now = first + Duration::from_millis(115);
    for n in 0..2 {
        let p = speech(&mut encoder, first, n);
        mixer
            .add(
                now,
                AudioPacket {
                    source: PeerId::from_bytes([2; 16]).unwrap(),
                    received: now,
                    data: p.data.clone(),
                    ..p
                },
            )
            .unwrap();
        mixer.add(now, p).unwrap();
    }
    let (frame, deadline) = mixer.mix_with_deadline(now + Duration::from_millis(10), false);
    assert!(rms(frame.as_flattened()) > 0.01);
    assert_eq!(deadline, now + Duration::from_millis(120));
    assert_eq!(mixer.stats().expired, 2);
}

#[test]
fn input_boost_preserves_the_waveform_and_reports_overload() {
    let mut processor = Processing::default();
    let mut frame = tone().map(|x| x * 3.);
    assert!(processor.process(&mut frame, &SILENCE, 200));
    assert!(frame.iter().all(|v| v.abs() < 1.));
    // 限幅完成后，峰值附近的样本仍能区分。
    assert!(frame[60] > frame[59] && frame[59] > frame[58]);
}
