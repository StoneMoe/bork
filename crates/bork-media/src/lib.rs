//! 语音处理以单声道 PCM 帧为单位。设备和网络由引擎管理。

mod echo;
mod mixer;
mod voice;
pub use mixer::Mixer;
pub use opus::Error;
pub use voice::{Encoder, Processing};

pub const SAMPLE_RATE: usize = 48_000;
pub const FRAME_MS: usize = 10;
pub const FRAME_SAMPLES: usize = SAMPLE_RATE * FRAME_MS / 1_000;
pub type PcmFrame = [f32; FRAME_SAMPLES];
pub const SILENCE: PcmFrame = [0.; FRAME_SAMPLES];

pub fn rms(samples: &PcmFrame) -> f32 {
    (samples.iter().map(|value| value * value).sum::<f32>() / FRAME_SAMPLES as f32).sqrt()
}

#[derive(Default)]
pub struct Gain(Option<f32>);

impl Gain {
    pub fn playback(&mut self, frame: &mut PcmFrame, percent: u16) {
        // 延续桌面版的平方曲线，让低音量区间容易微调，100% 保持原幅度。
        let ratio = percent.min(200) as f32 * 0.01;
        self.apply(frame, ratio * ratio);
    }

    fn apply(&mut self, frame: &mut PcmFrame, target: f32) {
        let mut scale = self.0.replace(target).unwrap_or(target);
        let step = (target - scale) / FRAME_SAMPLES as f32;
        for sample in frame {
            scale += step;
            *sample = if sample.is_finite() {
                (*sample * scale).clamp(-1., 1.)
            } else {
                0.
            };
        }
    }
}
