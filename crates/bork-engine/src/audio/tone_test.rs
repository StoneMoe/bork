use super::*;
use bork_media::{FRAME_SAMPLES, STEREO_SILENCE};

#[test]
fn muted_output_contains_only_the_manual_cue() {
    let mut frame = [[0.8, -0.3]; FRAME_SAMPLES];
    let mut reference = STEREO_SILENCE;
    assert!(Tone::new(Cue::Muted).mix(&mut frame, true));
    Tone::new(Cue::Muted).mix(&mut reference, true);
    assert_ne!(frame, STEREO_SILENCE);
    assert_eq!(frame, reference);
    assert!(!Tone::new(Cue::Joined).mix(&mut frame, true));
    assert_eq!(frame, STEREO_SILENCE);
}
