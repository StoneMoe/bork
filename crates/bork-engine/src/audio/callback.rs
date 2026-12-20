use super::*;
use bork_media::{FRAME_SAMPLES, PcmFrame, SILENCE};
use rtrb::{Consumer, Producer, RingBuffer};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

/// 偶数代允许采集，奇数代静音。快速松开再按下 PTT 也会使上一次的缓冲失效。
#[derive(Default)]
pub(super) struct Gates {
    capture: AtomicU64,
    playback_muted: AtomicBool,
    pub underruns: AtomicU64,
}

impl Gates {
    pub fn set(&self, capture: bool, playback: bool) {
        if (self.generation() & 1 != 0) != capture {
            self.capture.fetch_add(1, Ordering::Release);
        }
        self.playback_muted.store(playback, Ordering::Release);
    }

    pub fn generation(&self) -> u64 {
        self.capture.load(Ordering::Acquire)
    }
    pub fn playback_muted(&self) -> bool {
        self.playback_muted.load(Ordering::Acquire)
    }
}

pub(super) struct Cycle {
    pub mic: PcmFrame,
    pub reference: PcmFrame,
    pub timestamp: u32,
    pub generation: u64,
    pub at: Instant,
}

pub(super) struct Playback {
    pub local_only: bool, // 已清空远端声音，只包含本机操作提示音。
    pub frame: PcmFrame,
    pub at: Instant,
}

pub(super) struct ProcessorPort {
    pub recorded: Consumer<Cycle>,
    pub render: Producer<Playback>,
}

struct Recording {
    generation: u64,
    at: Instant,
    samples: PcmFrame,
}

pub(super) struct Callback {
    gates: Arc<Gates>,
    wake: thread::Thread,
    record: Producer<Cycle>,
    rendered: Consumer<Playback>,
    microphone: Option<Consumer<Recording>>,
    at: usize,
    clock: u32,
    mic: PcmFrame,
    reference: PcmFrame,
    local_only: bool,
    generation: u64,
}

pub(super) fn pair(gates: Arc<Gates>) -> (Callback, ProcessorPort) {
    let (record, recorded) = RingBuffer::new(MAX_BATCH);
    let (render, rendered) = RingBuffer::new(MAX_BATCH);
    (
        Callback {
            gates,
            wake: thread::current(),
            record,
            rendered,
            microphone: None,
            at: 0,
            clock: 0,
            mic: SILENCE,
            reference: SILENCE,
            local_only: false,
            generation: 0,
        },
        ProcessorPort { recorded, render },
    )
}

impl Callback {
    // miniaudio 默认启用固定长度回调。即使 AAudio 分块大小可变，
    // 单声道录音也会先拼满 period_size_frames 指定的一帧才交给这里。
    // 播放不等录音，断流时仍按时混音。
    pub fn separate_capture(&mut self) -> impl FnMut(&[f32]) + use<> {
        let (mut tx, rx) = RingBuffer::new(MAX_BATCH);
        self.microphone = Some(rx);
        let gates = self.gates.clone();
        move |input| {
            let generation = gates.generation();
            if generation & 1 == 0
                && let Ok(samples) = input.try_into()
            {
                let _ = tx.push(Recording {
                    generation,
                    at: Instant::now(),
                    samples,
                });
            }
        }
    }

    fn recorded_frame(&mut self) -> PcmFrame {
        let Some(rx) = &mut self.microphone else {
            return self.mic;
        };
        while let Ok(frame) = rx.pop() {
            if frame.generation == self.generation && frame.at.elapsed() < BUFFER_TIME {
                return frame.samples;
            }
        }
        SILENCE
    }

    fn begin(&mut self) {
        self.generation = self.gates.generation();
        while let Ok(frame) = self.rendered.pop() {
            if frame.at.elapsed() < BUFFER_TIME {
                self.reference = frame.frame;
                self.local_only = frame.local_only;
                return;
            }
        }
        self.reference = SILENCE;
        self.local_only = false;
        if self.clock > 0 {
            self.gates.underruns.fetch_add(1, Ordering::Relaxed);
        }
    }

    fn complete(&mut self) {
        let cycle = Cycle {
            mic: self.recorded_frame(),
            reference: self.reference,
            timestamp: self.clock,
            generation: self.generation,
            at: Instant::now(),
        };
        if self.record.push(cycle).is_ok() {
            self.wake.unpark();
        }
        self.clock = self.clock.wrapping_add(FRAME_SAMPLES as u32);
        self.at = 0;
    }

    // miniaudio 的回调长度由驱动决定。这里只拼接固定帧，不分配内存或获取互斥锁。
    pub fn transfer(&mut self, mut output: &mut [f32], mut input: &[f32]) {
        while !output.is_empty() {
            if self.at == 0 {
                self.begin();
            }
            let n = output.len().min(FRAME_SAMPLES - self.at);
            let range = self.at..self.at + n;
            if !self.local_only && self.gates.playback_muted() {
                self.reference[range.clone()].fill(0.);
            }
            output[..n].copy_from_slice(&self.reference[range.clone()]);
            if input.len() >= n
                && self.generation & 1 == 0
                && self.gates.generation() == self.generation
            {
                self.mic[range].copy_from_slice(&input[..n]);
            } else {
                self.mic[range].fill(0.);
            }
            input = &input[n.min(input.len())..];
            output = &mut output[n..];
            self.at += n;
            if self.at == FRAME_SAMPLES {
                self.complete();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn actual_reference_and_capture_epoch_span_variable_callbacks() {
        let gates = Arc::new(Gates::default());
        let (mut callback, mut port) = pair(gates.clone());
        assert!(
            port.render
                .push(Playback {
                    frame: [0.25; FRAME_SAMPLES],
                    local_only: false,
                    at: Instant::now()
                })
                .is_ok()
        );
        let mut output = SILENCE;
        callback.transfer(&mut output[..127], &[0.5; 127]);
        gates.set(true, true);
        gates.set(false, true);
        callback.transfer(&mut output[127..], &[0.5; 353]);
        let before = port.recorded.pop().unwrap();
        assert_ne!(before.generation, gates.generation());
        assert_eq!(before.reference, output);
        assert_eq!(&output[..127], &[0.25; 127]);
        assert_eq!(&output[127..], &[0.; 353]);
        callback.transfer(&mut output, &[0.5; FRAME_SAMPLES]);
        let after = port.recorded.pop().unwrap();
        assert_eq!(after.mic, [0.5; FRAME_SAMPLES]);
        assert_eq!(after.generation, gates.generation());
        assert_eq!(after.reference, SILENCE);
    }
}
