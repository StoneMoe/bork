use bork_media::{SAMPLE_RATE, StereoFrame};
use std::f32::consts::TAU;

const DURATION: usize = SAMPLE_RATE * 140 / 1000;
const ATTACK: usize = SAMPLE_RATE * 5 / 1000;
const RELEASE: usize = SAMPLE_RATE * 30 / 1000;

pub(crate) enum Cue {
    Joined,
    Left,
    Muted,
    Unmuted,
}

pub(super) struct Tone {
    cue: Cue,
    elapsed: usize,
    phase: f32,
}

impl Tone {
    pub fn new(cue: Cue) -> Self {
        Self {
            cue,
            elapsed: 0,
            phase: 0.,
        }
    }

    fn frequency(&self) -> f32 {
        match self.cue {
            Cue::Muted => 440.,
            Cue::Unmuted => 880.,
            Cue::Joined | Cue::Left if self.elapsed < DURATION / 2 => 520.,
            Cue::Joined => 760.,
            Cue::Left => 340.,
        }
    }

    pub fn finished(&self) -> bool {
        self.elapsed >= DURATION
    }

    // 静音时仅允许手动开关的提示音通过设备回调。先清空本帧中的房间语音和系统声。
    pub fn mix(&mut self, frame: &mut StereoFrame, muted: bool) -> bool {
        if muted {
            frame.fill([0.; 2]);
            if matches!(self.cue, Cue::Joined | Cue::Left) {
                self.elapsed = DURATION;
                return false;
            }
        }
        let step = TAU * self.frequency() / SAMPLE_RATE as f32;
        for pair in frame.iter_mut().take(DURATION - self.elapsed) {
            let attack = self.elapsed as f32 / ATTACK as f32;
            let release = (DURATION - self.elapsed) as f32 / RELEASE as f32;
            let level = 0.15 * attack.min(release).min(1.);
            let value = self.phase.sin();
            for sample in pair {
                *sample += (value - *sample) * level;
            }
            self.phase += step;
            self.elapsed += 1;
        }
        muted
    }
}

#[cfg(test)]
mod tests {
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
}
