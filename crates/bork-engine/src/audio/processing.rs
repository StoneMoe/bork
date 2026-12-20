use super::*;
use bork_media::{Encoder, FRAME_SAMPLES, Gain, Mixer, Processing, rms};
use callback::{Cycle, Playback, ProcessorPort};
use device::Running;

pub(super) struct Worker {
    inbox: Arc<Mutex<Inbox>>,
    gates: Arc<Gates>,
    settings: AudioSettings,
    frames: mpsc::Sender<Encoded>,
    reports: watch::Sender<AudioStatus>,
    status: AudioStatus,
    mixer: Mixer,
    tone: Option<tone::Tone>,
    gain: Gain,
    processing: Processing,
    generation: u64,
    speaking: u8,
    clipped: u8,
    next_report: Instant,
}

impl Worker {
    pub fn new(
        inbox: Arc<Mutex<Inbox>>,
        gates: Arc<Gates>,
        settings: AudioSettings,
        frames: mpsc::Sender<Encoded>,
        reports: watch::Sender<AudioStatus>,
    ) -> Self {
        Self {
            inbox,
            gates,
            settings,
            frames,
            reports,
            status: AudioStatus::default(),
            mixer: Mixer::default(),
            tone: None,
            gain: Gain::default(),
            processing: Processing::default(),
            generation: 0,
            speaking: 0,
            clipped: 0,
            next_report: Instant::now(),
        }
    }

    pub fn run(mut self, mode: Mode) {
        let mut encoder = match Encoder::voice() {
            Ok(encoder) => encoder,
            Err(e) => {
                self.fail(e.to_string());
                return;
            }
        };
        #[cfg(test)]
        if mode == Mode::Generated {
            return self.generated(&mut encoder);
        }
        debug_assert!(mode == Mode::Native);
        let mut device: Option<Running> = None;
        while let Some(reopen) = self.update() {
            if reopen || device.as_ref().is_none_or(|d| !d.active()) {
                drop(device.take());
                device = self.open();
            }
            if let Some(device) = &mut device {
                self.process_device(&mut device.port, &mut encoder);
                thread::park_timeout(Duration::from_secs(1));
            } else if self.settings.suspended {
                // 宿主暂停了音频会话，等恢复命令或离房通知。
                thread::park();
            } else {
                // 没有可播放设备时收不到回调，给用户留出插入耳机的时间再试。
                thread::park_timeout(Duration::from_secs(2));
            }
        }
    }

    fn open(&mut self) -> Option<Running> {
        self.processing = Processing::default();
        self.tone = None;
        self.gain = Gain::default();
        if self.settings.suspended {
            self.status = AudioStatus::default();
            self.report();
            return None;
        }
        let run = match Running::open(&self.settings, self.gates.clone()) {
            Ok(run) => run,
            Err(e) => {
                self.fail(e.to_string());
                return None;
            }
        };
        self.status = AudioStatus {
            running: true,
            capture: run.capture,
            devices: run.devices.clone(),
            error: (self.settings.allow_capture && !run.capture)
                .then(|| "麦克风不可用，仍可收听房间语音。".into()),
            ..Default::default()
        };
        self.report();
        Some(run)
    }

    fn fail(&mut self, message: String) {
        self.status = AudioStatus {
            error: Some(message),
            ..Default::default()
        };
        self.report();
    }

    fn update(&mut self) -> Option<bool> {
        let now = Instant::now();
        let (settings, reopen, screen, forgotten, packets) = {
            let mut inbox = self.inbox.lock().unwrap();
            if self.tone.as_ref().is_none_or(tone::Tone::finished) {
                self.tone = inbox.cue.take().map(tone::Tone::new);
            }
            if inbox.stop {
                return None;
            }
            (
                inbox.settings.take(),
                std::mem::take(&mut inbox.reopen),
                inbox.screen,
                std::mem::take(&mut inbox.forget),
                std::mem::take(&mut inbox.packets),
            )
        };
        self.mixer.select_screen(screen);
        for id in forgotten {
            self.mixer.forget(id);
        }
        for p in packets.into_values().flatten().flatten() {
            let _ = self.mixer.add(now, p);
        }
        let Some(new) = settings else {
            return Some(false);
        };
        let restart = reopen
            || new.suspended != self.settings.suspended
            || new.input != self.settings.input
            || new.output != self.settings.output
            || new.allow_capture != self.settings.allow_capture
            || !self.status.running;
        self.settings = new;
        Some(restart)
    }

    fn process_device(&mut self, port: &mut ProcessorPort, encoder: &mut Encoder) {
        // 只取末帧会让 20 ms 一批的设备永久缺少相邻的两个语音帧，接收端无法开始播放。
        for cycle in std::iter::from_fn(|| port.recorded.pop().ok()).take(MAX_BATCH) {
            if cycle.at.elapsed() < BUFFER_TIME {
                let _ = port.render.push(self.process(cycle, encoder));
            }
        }
    }

    fn process(&mut self, cycle: Cycle, encoder: &mut Encoder) -> Playback {
        let now = Instant::now();
        self.capture(cycle, encoder);
        let mut frame = self.mixer.mix(now, self.settings.normalize);
        let muted = self.gates.playback_muted();
        let local_only = self.tone.as_mut().is_some_and(|t| t.mix(&mut frame, muted));
        self.gain.playback(&mut frame, self.settings.playback_gain);
        if now >= self.next_report {
            self.status.speakers = self.mixer.speaking().collect();
            self.status.playback_level = if muted { 0 } else { level(rms(&frame)) };
            self.report();
        }
        Playback {
            frame,
            at: now,
            local_only,
        }
    }

    fn capture(&mut self, mut cycle: Cycle, encoder: &mut Encoder) {
        let generation = self.gates.generation();
        if self.generation != generation {
            self.generation = generation;
            self.processing = Processing::default();
            self.tone = None;
            self.gain = Gain::default();
            let _ = encoder.reset();
            self.status.speaking = false;
            self.status.capture_level = 0;
            self.status.clipped = false;
            self.speaking = 0;
            self.clipped = 0;
        }
        if !self.status.capture
            || generation & 1 != 0
            || cycle.generation != generation
            || cycle.at.elapsed() > Duration::from_millis(20)
        {
            return;
        }
        self.processing
            .configure(self.settings.echo, self.settings.noise);
        self.processing
            .process(&mut cycle.mic, &cycle.reference, self.settings.capture_gain);
        self.meter(&cycle.mic);
        match encoder.encode(&cycle.mic) {
            Ok(Some(data)) => {
                let _ = self.frames.try_send(Encoded {
                    generation,
                    timestamp: cycle.timestamp,
                    data,
                    deadline: Instant::now() + Duration::from_millis(20),
                });
            }
            Ok(None) => {}
            Err(e) => self.status.error = Some(e.to_string()),
        }
    }

    fn meter(&mut self, mic: &[f32; FRAME_SAMPLES]) {
        let power = rms(mic);
        self.speaking = if power > 0.01 {
            30
        } else {
            self.speaking.saturating_sub(1)
        };
        self.clipped = if mic.iter().any(|x| x.abs() >= 0.999) {
            100
        } else {
            self.clipped.saturating_sub(1)
        };
        self.status.capture_level = level(power);
        self.status.speaking = self.speaking > 0;
        self.status.clipped = self.clipped > 0;
    }

    fn report(&mut self) {
        self.next_report = Instant::now() + Duration::from_millis(50);
        self.reports.send_if_modified(|status| {
            if status == &self.status {
                return false;
            }
            status.clone_from(&self.status);
            true
        });
    }

    #[cfg(test)]
    fn generated(&mut self, encoder: &mut Encoder) {
        let mut timestamp = 0;
        let mut reference = bork_media::SILENCE;
        self.status.running = true;
        self.status.capture = true;
        while self.update().is_some() {
            // 恒定纯音会被 Opus 的 DTX 当作背景声。周期性改变音高和音量，覆盖握手较慢的场景。
            let frame = timestamp / FRAME_SAMPLES as u32;
            let pitch = 2. + ((frame / 11) % 4) as f32;
            let gain = 0.11 + 0.015 * (frame % 10) as f32;
            let mic = std::array::from_fn(|i| {
                let phase = std::f32::consts::TAU * i as f32 / FRAME_SAMPLES as f32;
                gain * ((phase * pitch).sin() + 0.4 * (phase * 7.).sin())
            });
            let generation = self.gates.generation();
            let cycle = Cycle {
                mic,
                reference,
                timestamp,
                generation,
                at: Instant::now(),
            };
            let output = self.process(cycle, encoder);
            reference = if !output.local_only && self.gates.playback_muted() {
                bork_media::SILENCE
            } else {
                output.frame
            };
            timestamp = timestamp.wrapping_add(FRAME_SAMPLES as u32);
            thread::park_timeout(Duration::from_millis(10));
        }
    }
}

fn level(rms: f32) -> u8 {
    (rms * 100.).round().clamp(0., 100.) as u8
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_wake_processes_two_frames_in_both_directions() {
        let gates = Arc::new(Gates::default());
        let (mut callback, mut port) = callback::pair(gates.clone());
        let mut record = callback.separate_capture();
        let (frames, mut encoded) = mpsc::channel(MAX_BATCH);
        let settings = AudioSettings {
            echo: false,
            noise: false,
            ..Default::default()
        };
        let mut worker = Worker::new(
            Default::default(),
            gates,
            settings,
            frames,
            watch::channel(Default::default()).0,
        );
        worker.status.capture = true;
        worker.tone = Some(tone::Tone::new(Cue::Joined));
        let mut encoder = Encoder::voice().unwrap();
        let mic: bork_media::PcmFrame = std::array::from_fn(|i| 0.2 * (i as f32 * 0.04).sin());
        record(&mic);
        record(&mic);
        let mut output = [0.; 2 * FRAME_SAMPLES];
        callback.transfer(&mut output, &[]);
        worker.process_device(&mut port, &mut encoder);
        assert_eq!(encoded.try_recv().unwrap().timestamp, 0);
        assert_eq!(encoded.try_recv().unwrap().timestamp, FRAME_SAMPLES as u32);
        callback.transfer(&mut output, &[]);
        for frame in output.as_chunks::<FRAME_SAMPLES>().0 {
            assert!(rms(frame) > 0.);
        }
    }
}
