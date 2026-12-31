use super::*;
use bork_media::{FRAME_SAMPLES, PcmFrame, SILENCE, STEREO_SILENCE, StereoFrame, downmix};
use rtrb::{Consumer, Producer, RingBuffer};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

/// 偶数代允许采集，奇数代静音。快速松开再按下 PTT 也会使上一次的缓冲失效。
#[derive(Default)]
pub(super) struct Gates {
    capture: AtomicU64,
    #[cfg(not(target_os = "ios"))]
    capture_alive: AtomicBool, // 静音时没有录音帧，仍需判断驱动是否继续回调。
    playback_muted: AtomicBool,
    pub underruns: AtomicU64,
    pub dropped: AtomicU64,
}

impl Gates {
    pub fn set(&self, capture: bool, playback: bool) {
        if capture {
            self.mute_capture();
        } else if self.generation() & 1 != 0 {
            self.capture.fetch_add(1, Ordering::Release);
        }
        self.playback_muted.store(playback, Ordering::Release);
    }

    pub fn generation(&self) -> u64 {
        self.capture.load(Ordering::Acquire)
    }

    // 低位只表示静音。重开设备或收听者清空后，之前排队的录音和编码帧都不能再发。
    pub fn invalidate_capture(&self) {
        self.capture.fetch_add(2, Ordering::Release);
    }

    pub fn mute_capture(&self) {
        self.capture.fetch_or(1, Ordering::Release);
    }

    #[cfg(not(target_os = "ios"))]
    pub fn take_capture_activity(&self) -> bool {
        self.capture_alive.swap(false, Ordering::Relaxed)
    }
    pub fn playback_muted(&self) -> bool {
        self.playback_muted.load(Ordering::Acquire)
    }

    pub fn drop_frame(&self) {
        self.dropped.fetch_add(1, Ordering::Relaxed);
    }
}

pub(super) struct Cycle {
    pub refill: bool,
    pub reference: PcmFrame,
    pub at: Instant,
}

pub(super) struct Playback {
    pub local_only: bool, // 已清空远端声音，只包含本机操作提示音。
    pub frame: StereoFrame,
    pub deadline: Instant,
}

pub(super) struct ProcessorPort {
    pub played: Consumer<Cycle>,
    pub last_play: Instant,
    pub recorded: Consumer<Recording>,
    pub render: Producer<Playback>,
}

pub(super) struct Recording {
    pub generation: u64,
    pub at: Instant,
    pub timestamp: u32,
    pub samples: PcmFrame,
}

pub(super) struct Capture {
    tx: Producer<Recording>,
    wake: thread::Thread,
    gates: Arc<Gates>,
    samples: PcmFrame,
    generation: u64,
    clock: u32,
    at: usize,
}

impl Capture {
    // 时间戳只跟录音的采样位置走。播放比录音快一个周期时，不在语音流中制造空洞。
    pub fn transfer(&mut self, mut input: &[f32]) {
        #[cfg(not(target_os = "ios"))]
        self.gates.capture_alive.store(true, Ordering::Relaxed);
        while !input.is_empty() {
            if self.at == 0 {
                self.generation = self.gates.generation();
            }
            let n = input.len().min(FRAME_SAMPLES - self.at);
            if self.generation & 1 == 0 && self.generation == self.gates.generation() {
                self.samples[self.at..self.at + n].copy_from_slice(&input[..n]);
            }
            self.at += n;
            input = &input[n..];
            if self.at == FRAME_SAMPLES {
                self.complete();
            }
        }
    }

    fn complete(&mut self) {
        if self.generation & 1 == 0 && self.generation == self.gates.generation() {
            let frame = Recording {
                generation: self.generation,
                at: Instant::now(),
                timestamp: self.clock,
                samples: self.samples,
            };
            if self.tx.push(frame).is_ok() {
                self.wake.unpark();
            } else {
                self.gates.drop_frame();
            }
        }
        self.clock = self.clock.wrapping_add(FRAME_SAMPLES as u32);
        self.at = 0;
    }
}

pub(super) struct Callback {
    gates: Arc<Gates>,
    wake: thread::Thread,
    record: Producer<Cycle>,
    rendered: Consumer<Playback>,
    spare: u16,  // 取完仍有余量的连续帧数。
    surplus: u8, // 规律取声且仍有至少两帧余量的连续帧数。
    last_cycle: Option<Instant>,
    at: usize,
    reference: StereoFrame,
    local_only: bool,
    deadline: Option<Instant>, // 设备分次取同一帧时，后面的采样也受原截止时刻限制。
}

pub(super) fn pair(gates: Arc<Gates>) -> (Callback, Capture, ProcessorPort) {
    pair_for(gates, thread::current())
}

pub(super) fn pair_for(
    gates: Arc<Gates>,
    wake: thread::Thread,
) -> (Callback, Capture, ProcessorPort) {
    let (record, played) = RingBuffer::new(MAX_BATCH);
    let (render, rendered) = RingBuffer::new(MAX_BATCH);
    let (tx, recorded) = RingBuffer::new(MAX_BATCH);
    (
        Callback {
            gates: gates.clone(),
            wake: wake.clone(),
            record,
            rendered,
            spare: 0,
            surplus: 0,
            last_cycle: None,
            at: 0,
            reference: STEREO_SILENCE,
            local_only: false,
            deadline: None,
        },
        Capture {
            tx,
            wake,
            gates,
            samples: SILENCE,
            generation: 0,
            clock: 0,
            at: 0,
        },
        ProcessorPort {
            played,
            last_play: Instant::now(),
            recorded,
            render,
        },
    )
}

impl Callback {
    // 取走时检查余量。设备可能分两次取一帧，等到后半帧时处理线程已补回数据。
    fn pulled(&mut self, now: Instant) {
        // 刚交给处理线程就再次取声时，线程可能还没来得及补帧，不能快速回收。
        let regular = self
            .last_cycle
            .is_some_and(|last| now.duration_since(last) >= Duration::from_millis(2));
        let remaining = self.rendered.slots();
        self.spare = if remaining > 0 { self.spare + 1 } else { 0 };
        self.surplus = if regular && remaining > 1 {
            self.surplus + 1
        } else {
            0
        };
    }

    fn begin(&mut self) {
        let now = Instant::now();
        while let Ok(frame) = self.rendered.pop() {
            if now < frame.deadline {
                self.pulled(now);
                self.reference = frame.frame;
                self.local_only = frame.local_only;
                self.deadline = Some(frame.deadline);
                return;
            }
            self.gates.drop_frame();
        }
        self.surplus = 0;
        self.spare = 0;
        self.reference = STEREO_SILENCE;
        self.local_only = false;
        self.deadline = None;
        if self.last_cycle.is_some() {
            self.gates.underruns.fetch_add(1, Ordering::Relaxed);
        }
    }

    fn complete(&mut self) {
        // 有些设备隔几秒才会连取两帧。多出的帧每 600 ms 回收一帧，
        // 最后一帧余量连续 20 秒都没用到才回收。正常单帧设备无需预缓冲。
        let refill = self.surplus < 60 && self.spare < 2000;
        if !refill {
            self.surplus = 0;
            self.spare = 0;
        }
        let now = Instant::now();
        self.last_cycle = Some(now);
        let cycle = Cycle {
            refill,
            // AEC 只接收设备实际取走的声音，单声道参考保留居中语音的原幅度。
            reference: downmix(&self.reference),
            at: now,
        };
        if self.record.push(cycle).is_ok() {
            self.wake.unpark();
        } else {
            self.gates.drop_frame();
        }
        self.at = 0;
    }

    // miniaudio 的回调长度由驱动决定。这里只拼接固定帧，不分配内存或获取互斥锁。
    pub fn transfer(&mut self, mut output: &mut [[f32; 2]]) {
        if self.at != 0 && self.deadline.is_some_and(|end| Instant::now() >= end) {
            // 保留设备已经取走的部分，回声参考和实际输出一起截断。
            self.reference[self.at..].fill([0.; 2]);
            self.deadline = None;
            self.gates.drop_frame();
        }
        while !output.is_empty() {
            if self.at == 0 {
                self.begin();
            }
            let n = output.len().min(FRAME_SAMPLES - self.at);
            let range = self.at..self.at + n;
            if !self.local_only && self.gates.playback_muted() {
                self.reference[range.clone()].fill([0.; 2]);
            }
            output[..n].copy_from_slice(&self.reference[range.clone()]);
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
    fn recurring_device_bursts_keep_the_required_reserve() {
        let gates = Arc::new(Gates::default());
        let (mut output, _, mut port) = pair(gates.clone());
        let frame = || Playback {
            local_only: false,
            frame: [[0.25, 0.5]; FRAME_SAMPLES],
            deadline: Instant::now() + Duration::from_secs(1),
        };
        for _ in 0..2 {
            assert!(port.render.push(frame()).is_ok());
        }
        let mut half = [[0.; 2]; FRAME_SAMPLES / 2];
        for tick in 0..2100 {
            // 规律拉取几秒后，驱动偶尔一次取 20 ms，或分两次取 15 ms 和 5 ms。
            // 同一次拉取期间，处理线程来不及补帧。
            output.last_cycle = Some(Instant::now() - Duration::from_millis(10));
            let pulls = match tick % 300 {
                0 => 4,
                1 => 0,
                60 => 3,
                61 => 1,
                _ => 2,
            };
            for _ in 0..pulls {
                output.transfer(&mut half);
                assert_eq!(half, [[0.25, 0.5]; FRAME_SAMPLES / 2]);
            }
            while let Ok(cycle) = port.played.pop() {
                if cycle.refill {
                    assert!(port.render.push(frame()).is_ok());
                }
            }
        }
        assert_eq!(gates.underruns.load(Ordering::Relaxed), 0);
    }

    #[test]
    fn actual_reference_and_capture_epoch_span_variable_callbacks() {
        let gates = Arc::new(Gates::default());
        let (mut callback, mut capture, mut port) = pair(gates.clone());
        assert!(
            port.render
                .push(Playback {
                    frame: [[0.25, 0.5]; FRAME_SAMPLES],
                    local_only: false,
                    deadline: Instant::now() + BUFFER_TIME
                })
                .is_ok()
        );
        let mut output = STEREO_SILENCE;
        capture.transfer(&[0.5; 127]);
        callback.transfer(&mut output[..127]);
        gates.set(true, true);
        gates.set(false, true);
        capture.transfer(&[0.5; 353]);
        callback.transfer(&mut output[127..]);
        let before = port.played.pop().unwrap();
        assert!(port.recorded.is_empty());
        assert_eq!(&before.reference[..127], &[0.375; 127]);
        assert_eq!(&before.reference[127..], &[0.; 353]);
        assert_eq!(&output[..127], &[[0.25, 0.5]; 127]);
        assert_eq!(&output[127..], &[[0.; 2]; 353]);
        capture.transfer(&[0.5; FRAME_SAMPLES]);
        callback.transfer(&mut output);
        let after = port.played.pop().unwrap();
        let mic = port.recorded.pop().unwrap();
        assert_eq!(mic.samples, [0.5; FRAME_SAMPLES]);
        assert_eq!(mic.generation, gates.generation());
        assert_eq!(mic.timestamp, FRAME_SAMPLES as u32);
        assert_eq!(after.reference, SILENCE);

        // 解除静音后，设备在两次拉取之间暂停到过期。
        gates.set(false, false);
        assert!(
            port.render
                .push(Playback {
                    frame: [[0.5, 0.5]; FRAME_SAMPLES],
                    local_only: false,
                    deadline: Instant::now() + BUFFER_TIME,
                })
                .is_ok()
        );
        callback.transfer(&mut output[..127]);
        callback.deadline = Some(Instant::now());
        callback.transfer(&mut output[127..]);
        let expired = port.played.pop().unwrap();
        assert_eq!(&output[..127], &[[0.5, 0.5]; 127]);
        assert_eq!(&output[127..], &[[0.; 2]; 353]);
        assert_eq!(expired.reference, downmix(&output));
    }
}
