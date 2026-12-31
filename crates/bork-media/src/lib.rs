//! 麦克风为单声道，共享系统声音和播放为立体声。设备和网络由引擎管理。

mod echo;
mod mixer;
mod playout;
mod voice;
pub use mixer::Mixer;
pub use opus::Error;
pub use playout::PlayoutStats;
pub use voice::{Encoder, Processing, SystemEncoder, pack_voice};

pub const SAMPLE_RATE: usize = 48_000;
pub const FRAME_MS: usize = 10;
pub const MAX_VOICE_FRAMES: usize = 4; // 一个 Opus 语音包可携带的新帧和副本总数。
pub const FRAME_SAMPLES: usize = SAMPLE_RATE * FRAME_MS / 1_000;
pub type PcmFrame = [f32; FRAME_SAMPLES];
pub const SILENCE: PcmFrame = [0.; FRAME_SAMPLES];

pub type StereoFrame = [[f32; 2]; FRAME_SAMPLES];
pub const STEREO_SILENCE: StereoFrame = [[0.; 2]; FRAME_SAMPLES];

pub fn downmix(frame: &StereoFrame) -> PcmFrame {
    frame.map(|[left, right]| (left + right) * 0.5)
}

pub fn rms(samples: &[f32]) -> f32 {
    (samples.iter().map(|value| value * value).sum::<f32>() / samples.len() as f32).sqrt()
}

pub struct Gain {
    previous: Option<f32>,
    limit: f32,
}

impl Default for Gain {
    fn default() -> Self {
        Self {
            previous: None,
            limit: 1.,
        }
    }
}

impl Gain {
    /// 使用已经混好的 10 ms 做峰值限制，不额外缓冲。返回本帧是否有超过上限的峰值。
    pub fn playback(&mut self, frame: &mut StereoFrame, percent: u16) -> bool {
        // 延续桌面版的平方曲线，让低音量区间容易微调，100% 保持原幅度。
        let ratio = percent.min(200) as f32 * 0.01;
        self.apply(frame, ratio * ratio, 0.95)
    }

    fn apply<const N: usize>(&mut self, frame: &mut [[f32; N]], scale: f32, ceiling: f32) -> bool {
        self.ramp(frame, scale);
        // 左右声道共用同一条增益曲线，单侧的响声不能改变声像。
        let peak = frame
            .as_flattened()
            .iter()
            .fold(0.0f32, |p, v| p.max(v.abs()));
        if peak <= ceiling && self.limit == 1. {
            return false;
        }
        // 利用当前帧预先找出最早会削波的样本，在该样本前衰减。释放约需 150 ms。
        let target = ceiling / peak.max(ceiling);
        let end = target.min(self.limit + (1. - self.limit) / 15.);
        let ramp = if end < self.limit {
            frame
                .iter()
                .take(FRAME_SAMPLES / 5)
                .position(|pair| pair.iter().any(|v| v.abs() * self.limit > ceiling))
                .unwrap_or(FRAME_SAMPLES / 5)
        } else {
            FRAME_SAMPLES
        };
        let step = (end - self.limit) / ramp.max(1) as f32;
        for (i, samples) in frame[..ramp].iter_mut().enumerate() {
            let gain = self.limit + step * i as f32;
            for v in samples {
                *v *= gain;
            }
        }
        for v in frame[ramp..].as_flattened_mut() {
            *v *= end;
        }
        self.limit = end;
        peak > ceiling
    }

    fn ramp<const N: usize>(&mut self, frame: &mut [[f32; N]], target: f32) {
        let mut scale = self.previous.replace(target).unwrap_or(target);
        let step = (target - scale) / FRAME_SAMPLES as f32;
        for samples in frame {
            scale += step;
            for sample in samples {
                *sample *= scale;
                if !sample.is_finite() {
                    *sample = 0.;
                }
            }
        }
    }
}
