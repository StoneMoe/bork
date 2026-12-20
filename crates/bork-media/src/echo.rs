//! 300 ms 分块线性回声消除。参考信号取实际交给扬声器的样本，包含播放静音和欠载补零。
use super::{FRAME_SAMPLES as N, PcmFrame, SILENCE};
use realfft::{ComplexToReal, RealFftPlanner, RealToComplex, num_complex::Complex32};
use std::sync::Arc;

const PARTS: usize = 30;
const FFT: usize = 1024;
const BINS: usize = FFT / 2 + 1;
const COARSE_STEP: usize = 8;
const FINE_RANGE: usize = COARSE_STEP - 1;
type Spectrum = [Complex32; BINS];
const ZERO: Spectrum = [Complex32::ZERO; BINS];

struct Transform {
    forward: Arc<dyn RealToComplex<f32>>,
    inverse: Arc<dyn ComplexToReal<f32>>,
    scratch: Vec<Complex32>,
    time: [f32; FFT],
}

impl Transform {
    fn new() -> Self {
        let mut plan = RealFftPlanner::new();
        let forward = plan.plan_fft_forward(FFT);
        let inverse = plan.plan_fft_inverse(FFT);
        let size = forward.get_scratch_len().max(inverse.get_scratch_len());
        Self {
            forward,
            inverse,
            scratch: vec![Complex32::ZERO; size],
            time: [0.; FFT],
        }
    }

    fn forward(&mut self, previous: &[f32], current: &PcmFrame, spectrum: &mut Spectrum) {
        self.time[..N].copy_from_slice(previous);
        self.time[N..2 * N].copy_from_slice(current);
        self.time[2 * N..].fill(0.);
        self.forward
            .process_with_scratch(&mut self.time, spectrum, &mut self.scratch)
            .unwrap();
    }

    fn inverse(&mut self, spectrum: &mut Spectrum) {
        self.inverse
            .process_with_scratch(spectrum, &mut self.time, &mut self.scratch)
            .unwrap();
        for v in &mut self.time {
            *v /= FFT as f32;
        }
    }

    fn constrain(&mut self, spectrum: &mut Spectrum) {
        self.inverse(spectrum);
        self.time[N..].fill(0.);
        self.forward
            .process_with_scratch(&mut self.time, spectrum, &mut self.scratch)
            .unwrap();
    }
}

struct Reference {
    samples: Vec<f32>,
    delay: usize,
    trusted: u8,
    scan: u8,
}

fn energy(samples: &[f32]) -> f32 {
    samples.iter().map(|v| v * v).sum()
}

fn correlation(capture: &[f32], reference: &[f32], power: f32) -> f32 {
    let dot: f32 = capture.iter().zip(reference).map(|(a, b)| a * b).sum();
    dot.abs() / (power * energy(reference)).max(1e-16).sqrt()
}

fn coarse(samples: &[f32], out: &mut [f32]) {
    for (block, slot) in samples.as_chunks::<COARSE_STEP>().0.iter().zip(out) {
        *slot = block.iter().sum();
    }
}

impl Reference {
    fn new() -> Self {
        Self {
            samples: vec![0.; N * PARTS],
            delay: 0,
            trusted: 0,
            scan: 0,
        }
    }

    fn frame(&self, delay: usize) -> &[f32] {
        let end = self.samples.len() - delay;
        &self.samples[end - N..end]
    }

    fn find_delay(&self, capture: &PcmFrame, power: f32) -> usize {
        // 每 100 ms 先以 6 kHz 搜索，再以 48 kHz 在候选位置附近细调。
        let mut reference = [0.; N * PARTS / COARSE_STEP];
        let mut reduced = [0.; N / COARSE_STEP];
        coarse(&self.samples, &mut reference);
        coarse(capture, &mut reduced);
        let low_power = energy(&reduced);
        let best = reference
            .windows(reduced.len())
            .rev()
            .enumerate()
            .map(|(delay, frame)| (delay * COARSE_STEP, correlation(&reduced, frame, low_power)))
            .max_by(|a, b| a.1.total_cmp(&b.1))
            .unwrap()
            .0;
        // 采集和播放的时钟可能有偏差，同时在上次估计的延迟附近搜索。
        let nearby =
            |at: usize| at.saturating_sub(FINE_RANGE)..=(at + FINE_RANGE).min(N * (PARTS - 1));
        nearby(best)
            .chain(nearby(self.delay))
            .map(|d| (d, correlation(capture, self.frame(d), power)))
            .max_by(|a, b| a.1.total_cmp(&b.1))
            .unwrap()
            .0
    }

    fn push(&mut self, output: &PcmFrame) {
        self.samples.copy_within(N.., 0);
        self.samples[N * (PARTS - 1)..].copy_from_slice(output);
    }

    // 延迟连续三帧可信后返回当前相关系数，否则返回 0，暂停学习。
    fn update(&mut self, capture: &PcmFrame, power: f32) -> f32 {
        if !power.is_finite() || power < 1e-8 {
            self.trusted = 0;
            return 0.;
        }
        if self.scan == 0 {
            let delay = self.find_delay(capture, power);
            if delay.abs_diff(self.delay) > FINE_RANGE {
                self.trusted = 0;
            }
            self.delay = delay;
        }
        self.scan = (self.scan + 1) % 10;
        let score = correlation(capture, self.frame(self.delay), power);
        if score < 0.15 {
            self.trusted = 0;
            return 0.;
        }
        self.trusted = (self.trusted + 1).min(3);
        if self.trusted == 3 { score } else { 0. }
    }
}

pub(super) struct Echo {
    fft: Transform,
    reference: Reference,
    history: Vec<Spectrum>,
    filter: Vec<Spectrum>,
    head: usize,
}

impl Echo {
    pub fn new() -> Self {
        Self {
            fft: Transform::new(),
            reference: Reference::new(),
            history: vec![ZERO; PARTS],
            filter: vec![ZERO; PARTS],
            head: 0,
        }
    }

    fn remember(&mut self, output: &PcmFrame) {
        self.reference.push(output);
        self.head = (self.head + PARTS - 1) % PARTS;
        // 用 overlap-save 保留上一帧。延迟接近整帧时，当前回声几乎全来自上一帧。
        self.fft.forward(
            self.reference.frame(N),
            output,
            &mut self.history[self.head],
        );
    }

    pub fn playback_only(&mut self, output: &PcmFrame) {
        self.remember(output);
        self.reference.trusted = 0;
        self.reference.scan = 0;
    }

    fn estimate(&mut self) -> PcmFrame {
        let mut sum = ZERO;
        for (n, filter) in self.filter.iter().enumerate() {
            let input = &self.history[(self.head + n) % PARTS];
            for i in 0..BINS {
                sum[i] += filter[i] * input[i];
            }
        }
        self.fft.inverse(&mut sum);
        std::array::from_fn(|i| self.fft.time[N + i])
    }

    // 刚开麦时优先按实测延迟和幅度消除直达声。分块滤波器继续学习房间反射。
    fn seed_direct_echo(&mut self, residual: &mut PcmFrame, capture_power: f32) {
        let delay = self.reference.delay;
        let reference = self.reference.frame(delay);
        let played_power = energy(reference);
        // 双方说出相似音节也会高度相关。弱参考无法用这个直达声模型解释更强的采集信号，
        // 此时只让自适应滤波器逐步学习，避免一次错误更新影响后面的整段通话。
        if played_power <= capture_power {
            return;
        }
        let dot: f32 = residual.iter().zip(reference).map(|(x, y)| x * y).sum();
        let gain = (dot / played_power).clamp(-1., 1.);
        for (sample, played) in residual.iter_mut().zip(reference) {
            *sample -= gain * played;
        }
        // 把直达声写进对应分块的冲激响应，下一帧沿用这次估计。
        let mut impulse = SILENCE;
        impulse[delay % N] = gain;
        let mut response = ZERO;
        self.fft.forward(&impulse, &SILENCE, &mut response);
        for (bin, value) in self.filter[delay / N].iter_mut().zip(response) {
            *bin += value;
        }
    }

    fn normalize_error(&self, error: &mut Spectrum, weights: &[f32; PARTS], score: f32) {
        let mut power = [0_f32; BINS];
        for (n, weight) in weights.iter().enumerate() {
            let input = &self.history[(self.head + n) % PARTS];
            for i in 0..BINS {
                power[i] += weight * input[i].norm_sqr();
            }
        }
        let floor = (power.iter().copied().fold(0., f32::max) * 0.01).max(1e-4);
        // 双方同时说话时，采集和播放的相关性下降。此时进一步减小残差大的频段的更新幅度，
        // 避免把本机语音学进滤波器。相关性不足的帧不会进入这里。
        let penalty = 10. / score.powi(4);
        for i in 0..BINS {
            let scale = power[i].max(floor) + penalty * error[i].norm_sqr();
            error[i] /= scale;
        }
    }

    fn adapt(&mut self, residual: &PcmFrame, score: f32) {
        // 误差和预测都只取当前帧。优先学习测得的延迟附近的回声，保留远处的反射。
        let mut error = ZERO;
        self.fft.forward(&SILENCE, residual, &mut error);
        let weights = std::array::from_fn(|n| {
            let distance = n.abs_diff(self.reference.delay / N) as f32;
            1. / (1. + distance * distance)
        });
        self.normalize_error(&mut error, &weights, score);
        let mut filter_power = [0_f32; BINS];
        for (n, filter) in self.filter.iter_mut().enumerate() {
            let input = &self.history[(self.head + n) % PARTS];
            for i in 0..BINS {
                filter[i] = filter[i] * 0.9999 + input[i].conj() * error[i] * weights[n];
                filter_power[i] += filter[i].norm_sqr();
            }
        }
        let limit = filter_power.map(|v| 1. / v.max(1.).sqrt());
        for filter in &mut self.filter {
            for i in 0..BINS {
                filter[i] *= limit[i];
            }
            self.fft.constrain(filter);
        }
    }

    pub fn process(&mut self, capture: &mut PcmFrame, output: &PcmFrame) {
        let power = energy(capture);
        self.remember(output);
        let score = self.reference.update(capture, power);
        let predicted = self.estimate();
        if capture.iter().any(|v| v.abs() >= 0.99) {
            return;
        }
        let mut residual = std::array::from_fn(|i| capture[i] - predicted[i]);
        // 只在回声与参考信号高度相关、已有预测还很弱时估计直达声。
        if score >= 0.8 && energy(&predicted) < power * 0.04 {
            self.seed_direct_echo(&mut residual, power);
        }
        if energy(&residual) < power * 0.95 {
            *capture = residual;
        }
        // 说话停顿或重新估计延迟时，仍可用已有的滤波器消除回声，只暂停更新。
        if score > 0. {
            self.adapt(&residual, score);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_louder_near_voice_does_not_seed_a_new_echo_path() {
        let mut echo = Echo::new();
        let near = std::array::from_fn(|i| 0.2 * (i as f32 * 0.041).sin());
        let played = near.map(|v| v * 0.5);
        // 相关性持续到达学习门槛时，也不应突然减去半个近端信号。
        for _ in 0..3 {
            let mut capture = near;
            echo.process(&mut capture, &played);
            assert_eq!(capture, near);
        }
    }

    #[test]
    fn removes_delayed_echo_without_suppressing_unrelated_speech() {
        let mut seed = 21_u32;
        let mut noise = || {
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            (seed as i32) as f32 * 1e-10
        };
        let reference = (0..100 * N).map(|_| noise()).collect::<Vec<_>>();
        // 第二个延迟只差一个采样就满 80 ms，反射声还会跨到下一个分块。
        for delay in [7 * N + 113, 8 * N - 1] {
            let mut echo = Echo::new();
            let mut ratio = 0.;
            for i in 9..100 {
                let start = i * N;
                let output = reference[start..start + N].try_into().unwrap();
                let mut capture = std::array::from_fn(|j| {
                    let at = start - delay + j;
                    reference[at] * 0.4 - reference[at - 165] * 0.2
                });
                let before = energy(&capture);
                echo.process(&mut capture, output);
                if i >= 80 {
                    ratio += energy(&capture) / before / 20.;
                }
            }
            assert!(
                ratio < 0.02,
                "延迟 {delay} 个采样，残余回声功率占比 {ratio}"
            );
            let mut capture = std::array::from_fn(|_| noise());
            let original = capture;
            echo.process(&mut capture, &SILENCE);
            assert_eq!(capture, original);
        }
    }
}
