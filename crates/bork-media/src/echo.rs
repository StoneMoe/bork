//! 300 ms 分块线性回声消除。参考信号取实际交给扬声器的样本，包含播放静音和欠载补零。
use super::{FRAME_SAMPLES as N, PcmFrame, SILENCE};
use realfft::{ComplexToReal, RealFftPlanner, RealToComplex, num_complex::Complex32};
use std::sync::Arc;

const PARTS: usize = 30;
const FFT: usize = 1024;
const BINS: usize = FFT / 2 + 1;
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

    fn forward(&mut self, input: &PcmFrame, spectrum: &mut Spectrum) {
        self.time[..N].copy_from_slice(input);
        self.time[N..].fill(0.);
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
    for (block, slot) in samples.as_chunks::<8>().0.iter().zip(out) {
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
        let mut reference = [0.; N * PARTS / 8];
        let mut reduced = [0.; N / 8];
        coarse(&self.samples, &mut reference);
        coarse(capture, &mut reduced);
        let low_power = energy(&reduced);
        let best = reference
            .windows(N / 8)
            .rev()
            .enumerate()
            .map(|(delay, frame)| (delay * 8, correlation(&reduced, frame, low_power)))
            .max_by(|a, b| a.1.total_cmp(&b.1))
            .unwrap()
            .0;
        (best.saturating_sub(7)..=(best + 7).min(N * (PARTS - 1)))
            .chain([self.delay])
            .map(|d| (d, correlation(capture, self.frame(d), power)))
            .max_by(|a, b| a.1.total_cmp(&b.1))
            .unwrap()
            .0
    }

    fn update(&mut self, capture: &PcmFrame, output: &PcmFrame, power: f32) -> bool {
        self.samples.copy_within(N.., 0);
        self.samples[N * (PARTS - 1)..].copy_from_slice(output);
        if power < 1e-8 {
            self.trusted = 0;
            return false;
        }
        if self.scan == 0 {
            let delay = self.find_delay(capture, power);
            if delay != self.delay {
                self.delay = delay;
                self.trusted = 0;
            }
        }
        self.scan = (self.scan + 1) % 10;
        if correlation(capture, self.frame(self.delay), power) < 0.15 {
            self.trusted = 0;
            return false;
        }
        self.trusted = (self.trusted + 1).min(3);
        self.trusted == 3
    }
}

pub(super) struct Echo {
    fft: Transform,
    reference: Reference,
    history: Vec<Spectrum>,
    filter: Vec<Spectrum>,
    head: usize,
    overlap: PcmFrame,
}

impl Echo {
    pub fn new() -> Self {
        Self {
            fft: Transform::new(),
            reference: Reference::new(),
            history: vec![ZERO; PARTS],
            filter: vec![ZERO; PARTS],
            head: 0,
            overlap: SILENCE,
        }
    }

    fn estimate(&mut self, output: &PcmFrame) -> PcmFrame {
        self.head = (self.head + PARTS - 1) % PARTS;
        self.fft.forward(output, &mut self.history[self.head]);
        let mut sum = ZERO;
        for (n, filter) in self.filter.iter().enumerate() {
            let input = &self.history[(self.head + n) % PARTS];
            for i in 0..BINS {
                sum[i] += filter[i] * input[i];
            }
        }
        self.fft.inverse(&mut sum);
        let prediction = std::array::from_fn(|i| self.fft.time[i] + self.overlap[i]);
        self.overlap.copy_from_slice(&self.fft.time[N..2 * N]);
        prediction
    }

    fn adapt(&mut self, residual: &PcmFrame) {
        let mut error = ZERO;
        self.fft.forward(residual, &mut error);
        let mut power = [0_f32; BINS];
        for part in &self.history {
            for i in 0..BINS {
                power[i] += part[i].norm_sqr();
            }
        }
        let floor = (power.iter().copied().fold(0., f32::max) * 0.01).max(1e-4);
        let mut filter_power = [0_f32; BINS];
        for (n, filter) in self.filter.iter_mut().enumerate() {
            let input = &self.history[(self.head + n) % PARTS];
            for i in 0..BINS {
                let step = 0.1 / power[i].max(floor);
                filter[i] = filter[i] * 0.9999 + input[i].conj() * error[i] * step;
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
        let trusted = self.reference.update(capture, output, power);
        let predicted = self.estimate(output);
        if !trusted || capture.iter().any(|v| v.abs() >= 0.99) {
            return;
        }
        let residual = std::array::from_fn(|i| capture[i] - predicted[i]);
        if energy(&residual) < power * 0.95 {
            *capture = residual;
        }
        self.adapt(&residual);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn removes_delayed_echo_without_suppressing_unrelated_speech() {
        let mut echo = Echo::new();
        let mut seed = 21_u32;
        let mut noise = || {
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            (seed as i32) as f32 * 1e-10
        };
        let reference = (0..420 * N).map(|_| noise()).collect::<Vec<_>>();
        let mut ratio = 0.;
        let delay = 7 * N + 113;
        for i in 8..420 {
            let start = i * N;
            let output = reference[start..start + N].try_into().unwrap();
            let mut capture = std::array::from_fn(|j| reference[start - delay + j] * 0.4);
            let before = energy(&capture);
            echo.process(&mut capture, output);
            if i >= 400 {
                ratio += energy(&capture) / before / 20.;
            }
        }
        assert!(ratio < 0.2, "残余回声功率占比 {ratio}");
        let mut capture = std::array::from_fn(|_| noise());
        let original = capture;
        echo.process(&mut capture, &SILENCE);
        assert_eq!(capture, original);
    }
}
