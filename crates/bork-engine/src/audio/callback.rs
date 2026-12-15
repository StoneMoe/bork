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

pub(super) struct Callback {
    gates: Arc<Gates>,
    wake: thread::Thread,
    record: Producer<Cycle>,
    rendered: Consumer<Playback>,
    at: usize,
    clock: u32,
    mic: PcmFrame,
    reference: PcmFrame,
    local_only: bool,
    generation: u64,
}

pub(super) fn pair(gates: Arc<Gates>) -> (Callback, ProcessorPort) {
    let (record, recorded) = RingBuffer::new(3);
    let (render, rendered) = RingBuffer::new(3);
    (
        Callback {
            gates,
            wake: thread::current(),
            record,
            rendered,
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
    fn begin(&mut self) {
        self.generation = self.gates.generation();
        while let Ok(frame) = self.rendered.pop() {
            if frame.at.elapsed() < Duration::from_millis(30) {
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
            mic: self.mic,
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
