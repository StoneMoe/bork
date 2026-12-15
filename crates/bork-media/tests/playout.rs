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

fn sound(encoder: &mut Encoder, at: Instant, kind: AudioKind, n: u64) -> AudioPacket {
    AudioPacket {
        source: peer(),
        stream: [42; 16],
        kind,
        sequence: n + 1,
        timestamp: (n as u32 * FRAME_SAMPLES as u32).wrapping_sub(480),
        data: encoder.encode(&tone()).unwrap().unwrap(),
        received: at,
    }
}

#[test]
fn wrap_reorder_and_late_playout() {
    let mut encoder = Encoder::voice().unwrap();
    let mut mixer = Mixer::default();
    let now = Instant::now();
    let frames: Vec<_> = (0..5)
        .map(|n| sound(&mut encoder, now, AudioKind::Microphone, n))
        .collect();
    for packet in frames.into_iter().rev() {
        mixer.add(now, packet).unwrap();
    }
    assert!(rms(&mixer.mix(now, true)) > 0.01);
    assert_eq!(mixer.speaking().collect::<Vec<_>>(), [peer()]);
    let after = now + Duration::from_millis(120);
    assert_eq!(mixer.mix(after, true), SILENCE);
    for n in 12..16 {
        mixer
            .add(after, sound(&mut encoder, after, AudioKind::Microphone, n))
            .unwrap();
    }
    let mut frame = mixer.mix(after, true);
    Gain::default().playback(&mut frame, 0);
    assert_eq!(frame, SILENCE);
    assert!(rms(&mixer.mix(after, true)) > 0.01);
    mixer.forget(peer());
    assert_eq!(mixer.mix(after, true), SILENCE);
    assert!(mixer.speaking().next().is_none());
}

#[test]
fn screen_sound_follows_selection_and_never_marks_speaking() {
    let mut mixer = Mixer::default();
    let mut encoder = Encoder::system().unwrap();
    let now = Instant::now();
    for n in 0..3 {
        mixer
            .add(now, sound(&mut encoder, now, AudioKind::System, n))
            .unwrap();
    }
    assert_eq!(mixer.mix(now, true), SILENCE);
    mixer.select_screen(Some((peer(), [42; 16])));
    for n in 3..6 {
        mixer
            .add(now, sound(&mut encoder, now, AudioKind::System, n))
            .unwrap();
    }
    assert!(rms(&mixer.mix(now, true)) > 0.01);
    assert!(mixer.speaking().next().is_none());
    mixer.select_screen(None);
    assert_eq!(mixer.mix(now, true), SILENCE);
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
