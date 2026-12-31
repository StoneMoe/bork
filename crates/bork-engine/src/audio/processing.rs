use super::*;
use bork_media::{
    Encoder, FRAME_SAMPLES, Gain, Mixer, PcmFrame, Processing, SILENCE, STEREO_SILENCE, rms,
};
use callback::{Cycle, Playback, ProcessorPort, Recording};
use device::Running;
use std::collections::VecDeque;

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
    references: VecDeque<PcmFrame>,
    generation: u64,
    voice_targets: bool,
    speaking: u8,
    clipped: u8,
    next_report: Instant,
    next_mix: Instant, // 没有播放回调时按语音帧长推进混音。
    limited: u64,
    missing_capture: u64,
    dtx: u64,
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
            references: VecDeque::with_capacity(MAX_BATCH),
            generation: 0,
            voice_targets: false,
            speaking: 0,
            clipped: 0,
            next_report: Instant::now(),
            next_mix: Instant::now(),
            limited: 0,
            missing_capture: 0,
            dtx: 0,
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
        while let Some(reopen) = self.update(&mut encoder) {
            if reopen || device.as_mut().is_none_or(|d| !self.maintain(d)) {
                self.gates.invalidate_capture();
                drop(device.take());
                device = self.open();
            }
            if let Some(device) = &mut device {
                self.process_device(&mut device.port, &mut encoder);
                thread::park_timeout(self.next_wake());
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
        self.clear_meter();
        self.references.clear();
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
        self.status = AudioStatus::default();
        self.device_status(&run);
        Some(run)
    }

    pub(super) fn maintain(&mut self, run: &mut Running) -> bool {
        #[cfg(not(target_os = "ios"))]
        run.maintain(&self.settings, &self.gates);
        #[cfg(target_os = "ios")]
        if !run.active() {
            return false;
        }
        self.device_status(run);
        true
    }

    fn device_status(&mut self, run: &Running) {
        let capture = run.capturing();
        let playback = run.active();
        if self.status.running && self.status.capture == capture && self.status.playback == playback
        {
            return;
        }
        if !capture {
            // 房间线程收到状态后再同步成员静音。先让回调和待发帧立即失效。
            self.gates.mute_capture();
            self.clear_meter();
        }
        if !playback {
            self.status.playback_level = 0;
            self.tone = None;
            self.next_mix = Instant::now();
        }
        self.references.clear();
        self.status.running = true;
        self.status.capture = capture;
        self.status.playback = playback;
        self.status.devices.clone_from(&run.devices);
        self.status.error = match (self.settings.allow_capture && !capture, playback) {
            (true, false) => Some("麦克风和扬声器不可用。".into()),
            (false, false) => Some("所选扬声器不可用。".into()),
            (true, true) => Some("麦克风不可用，仍可收听房间语音。".into()),
            (false, true) => None,
        };
        self.report();
    }

    fn next_wake(&mut self) -> Duration {
        if self.status.playback {
            return DEVICE_TIMEOUT;
        }
        // 麦克风静音时也没有录音唤醒。按时消费远端语音，保留发言检测，不生成回声参考。
        let now = Instant::now();
        if now >= self.next_mix {
            self.mixer.mix(now, self.settings.normalize);
            if now >= self.next_report {
                self.report();
            }
            let frame = Duration::from_millis(bork_media::FRAME_MS as u64);
            self.next_mix += frame;
            if self.next_mix <= now {
                self.next_mix = now + frame;
            }
        }
        self.next_mix.saturating_duration_since(Instant::now())
    }

    fn fail(&mut self, message: String) {
        self.status = AudioStatus {
            error: Some(message),
            ..Default::default()
        };
        self.report();
    }

    fn update(&mut self, encoder: &mut Encoder) -> Option<bool> {
        let (settings, reopen, screen, voice_targets, voice_kbps, forgotten, packets) = {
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
                inbox.voice_targets,
                inbox.voice_kbps.take(),
                std::mem::take(&mut inbox.forget),
                std::mem::take(&mut inbox.packets),
            )
        };
        if let Some(kbps) = voice_kbps
            && let Err(e) = encoder.set_voice_rate(kbps)
        {
            self.status.error = Some(e.to_string());
        }
        self.voice_targets = voice_targets;
        self.mixer.select_screen(screen);
        for id in forgotten {
            self.mixer.forget(id);
        }
        let now = Instant::now();
        for p in packets.into_values().flatten() {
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
        self.configure_capture(encoder);
        // 两个设备分别唤醒。录音无需等播放，播放也不依赖本批是否有录音。
        let count = port.played.slots().max(port.recorded.slots());
        for _ in 0..count {
            if let Ok(cycle) = port.played.pop()
                && self.status.playback
            {
                self.play(cycle, port);
            }
            if let Ok(mic) = port.recorded.pop() {
                self.capture(mic, encoder);
            }
        }
    }

    fn play(&mut self, cycle: Cycle, port: &mut ProcessorPort) {
        port.last_play = cycle.at;
        if cycle.at.elapsed() >= BUFFER_TIME {
            self.gates.drop_frame();
            return;
        }
        self.reference(cycle.reference);
        if cycle.refill {
            let queued = MAX_BATCH - port.render.slots();
            let next =
                cycle.at + Duration::from_millis(((queued + 1) * bork_media::FRAME_MS) as u64);
            if port.render.push(self.render(next)).is_err() {
                self.gates.drop_frame();
            }
        }
    }

    fn render(&mut self, next: Instant) -> Playback {
        let now = Instant::now();
        // 预计轮到这帧时已经过期的那一路先单独丢弃，避免连同其他人的新语音一起过期。
        let (mut frame, deadline) = self
            .mixer
            .mix_with_deadline(next.max(now), self.settings.normalize);
        let muted = self.gates.playback_muted();
        if muted {
            frame = STEREO_SILENCE;
        }
        let local_only = self.tone.as_mut().is_some_and(|t| t.mix(&mut frame, muted));
        self.limited += u64::from(self.gain.playback(&mut frame, self.settings.playback_gain));
        if now >= self.next_report {
            self.status.playback_level = if muted {
                0
            } else {
                level(rms(frame.as_flattened()))
            };
            self.report();
        }
        Playback {
            frame,
            deadline: if muted {
                now + PLAYBACK_TIME
            } else {
                deadline.min(now + PLAYBACK_TIME)
            },
            local_only,
        }
    }

    fn configure_capture(&mut self, encoder: &mut Encoder) {
        let generation = self.gates.generation();
        if self.generation != generation {
            self.generation = generation;
            for reference in self.references.drain(..) {
                self.processing.playback_only(&reference);
            }
            self.processing.reset_capture();
            let _ = encoder.reset();
            self.clear_meter();
        }
        let enabled = self.status.capture && generation & 1 == 0;
        self.processing.configure(
            self.settings.echo && self.status.capture,
            self.settings.noise && enabled,
        );
    }

    fn reference(&mut self, frame: PcmFrame) {
        if !self.status.capture || self.generation & 1 != 0 {
            self.processing.playback_only(&frame);
            return;
        }
        // 成批录音时只等参考信号配对，不缓存待发麦克风。录音短缺也让回声历史继续前进。
        if self.references.len() >= MAX_BATCH {
            self.missing_capture += 1;
            self.clear_meter();
            self.processing
                .playback_only(&self.references.pop_front().unwrap());
        }
        self.references.push_back(frame);
    }

    fn capture(&mut self, mut mic: Recording, encoder: &mut Encoder) {
        if !self.status.capture
            || mic.generation != self.generation
            || mic.generation != self.gates.generation()
        {
            return;
        }
        let reference = self.references.pop_front().unwrap_or(SILENCE);
        if mic.at.elapsed() >= BUFFER_TIME {
            self.gates.drop_frame();
            self.processing.playback_only(&reference);
            return;
        }
        let clipped =
            self.processing
                .process(&mut mic.samples, &reference, self.settings.capture_gain);
        self.meter(&mic.samples, clipped);
        if !self.voice_targets {
            return;
        }
        match encoder.encode(&mic.samples) {
            Ok(Some(data)) => {
                let now = Instant::now();
                let expires = mic.at + BUFFER_TIME;
                let frame = Encoded {
                    generation: mic.generation,
                    timestamp: mic.timestamp,
                    data,
                    deadline: expires.min(now + Duration::from_millis(20)),
                    copy_until: expires.min(now + Duration::from_millis(40)),
                };
                if self.frames.try_send(frame).is_err() {
                    self.gates.drop_frame();
                }
            }
            Ok(None) => self.dtx += 1,
            Err(e) => self.status.error = Some(e.to_string()),
        }
    }

    fn clear_meter(&mut self) {
        self.speaking = 0;
        self.clipped = 0;
        self.status.speaking = false;
        self.status.capture_level = 0;
        self.status.clipped = false;
    }

    fn meter(&mut self, mic: &[f32; FRAME_SAMPLES], clipped: bool) {
        let power = rms(mic);
        self.speaking = if power > 0.01 {
            30
        } else {
            self.speaking.saturating_sub(1)
        };
        self.clipped = if clipped || mic.iter().any(|x| x.abs() >= 0.999) {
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
        if self.status.running {
            self.status.speakers = self.mixer.speaking().collect();
        }
        {
            let mut inbox = self.inbox.lock().unwrap();
            inbox.playout = self.mixer.stats();
            inbox.limited = self.limited;
            inbox.missing_capture = self.missing_capture;
            inbox.dtx = self.dtx;
        }
        self.reports.send_if_modified(|status| {
            // 播放电平只供观测。下次发布快照时带上最新值，避免仅因它变化就唤醒界面。
            status.playback_level = self.status.playback_level;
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
        self.status.playback = true;
        while self.update(encoder).is_some() {
            // 恒定纯音会被 Opus 的 DTX 当作背景声。周期性改变音高和音量，覆盖握手较慢的场景。
            let frame = timestamp / FRAME_SAMPLES as u32;
            let pitch = 2. + ((frame / 11) % 4) as f32;
            let gain = 0.11 + 0.015 * (frame % 10) as f32;
            let mic = std::array::from_fn(|i| {
                let phase = std::f32::consts::TAU * i as f32 / FRAME_SAMPLES as f32;
                gain * ((phase * pitch).sin() + 0.4 * (phase * 7.).sin())
            });
            let generation = self.gates.generation();
            let at = Instant::now();
            self.configure_capture(encoder);
            self.reference(reference);
            if generation & 1 == 0 {
                self.capture(
                    Recording {
                        samples: mic,
                        timestamp,
                        generation,
                        at,
                    },
                    encoder,
                );
            }
            let output = self.render(Instant::now() + Duration::from_millis(10));
            reference = if !output.local_only && self.gates.playback_muted() {
                bork_media::SILENCE
            } else {
                bork_media::downmix(&output.frame)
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
    fn missing_output_keeps_sending_and_tracks_speakers_even_when_muted() {
        let gates = Arc::new(Gates::default());
        let (_, mut input, mut port) = callback::pair(gates.clone());
        let (frames, mut encoded) = mpsc::channel(MAX_BATCH);
        let (reports, status) = watch::channel(Default::default());
        let mut worker = Worker::new(
            Default::default(),
            gates.clone(),
            AudioSettings {
                echo: false,
                noise: false,
                ..Default::default()
            },
            frames,
            reports,
        );
        worker.status.running = true;
        worker.status.capture = true;
        worker.voice_targets = true;
        let mut encoder = Encoder::voice().unwrap();
        let mic: PcmFrame = std::array::from_fn(|i| 0.2 * (i as f32 * 0.04).sin());
        let source = PeerId::from_bytes([1; 16]).unwrap();
        for sequence in 0..3 {
            input.transfer(&mic);
            worker.process_device(&mut port, &mut encoder);
            let frame = encoded.try_recv().unwrap();
            let now = Instant::now();
            worker
                .mixer
                .add(
                    now,
                    AudioPacket {
                        source,
                        kind: AudioKind::Microphone,
                        stream: [2; 16],
                        sequence,
                        timestamp: frame.timestamp,
                        data: frame.data,
                        received: now,
                    },
                )
                .unwrap();
        }
        gates.set(true, false);
        worker.process_device(&mut port, &mut encoder);
        for tick in 0..35 {
            worker.next_mix = Instant::now();
            worker.next_report = worker.next_mix;
            let wait = worker.next_wake();
            assert!(wait <= Duration::from_millis(10));
            if tick == 2 {
                assert_eq!(status.borrow().speakers, [source]);
                assert_eq!(status.borrow().playback_level, 0);
                assert!(worker.references.is_empty());
            }
        }
        assert!(status.borrow().speakers.is_empty());
    }

    #[test]
    fn one_wake_processes_two_frames_in_both_directions() {
        let gates = Arc::new(Gates::default());
        let (mut callback, mut record, mut port) = callback::pair(gates.clone());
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
        worker.status.playback = true;
        worker.voice_targets = true;
        worker.tone = Some(tone::Tone::new(Cue::Joined));
        let mut encoder = Encoder::voice().unwrap();
        let mic: bork_media::PcmFrame = std::array::from_fn(|i| 0.2 * (i as f32 * 0.04).sin());
        record.transfer(&mic);
        record.transfer(&mic);
        let mut output = [[0.; 2]; 2 * FRAME_SAMPLES];
        callback.transfer(&mut output);
        worker.process_device(&mut port, &mut encoder);
        assert_eq!(encoded.try_recv().unwrap().timestamp, 0);
        assert_eq!(encoded.try_recv().unwrap().timestamp, FRAME_SAMPLES as u32);
        callback.transfer(&mut output);
        for frame in output.as_chunks::<FRAME_SAMPLES>().0 {
            assert!(rms(frame.as_flattened()) > 0.);
        }
    }

    #[test]
    fn variable_callbacks_keep_playing_without_microphone_data_or_losing_mute_cue() {
        let mut encoder = Encoder::voice().unwrap();
        for batch in [1, 2, 4, 6, 8] {
            let gates = Arc::new(Gates::default());
            let (mut cb, _, mut port) = callback::pair(gates.clone());
            let mut worker = Worker::new(
                Default::default(),
                gates.clone(),
                AudioSettings::default(),
                mpsc::channel(1).0,
                watch::channel(Default::default()).0,
            );
            worker.status.capture = true;
            worker.status.playback = true;
            worker.inbox.lock().unwrap().cue = Some(Cue::Muted);
            worker.update(&mut encoder);
            gates.set(true, false);
            // 同一线程连续请求多个 5 ms 块，然后唤醒一次处理线程。
            let mut chunk = [[0.; 2]; FRAME_SAMPLES / 2];
            for tick in 0..(24 / batch) {
                for _ in 0..batch {
                    cb.transfer(&mut chunk);
                    if tick >= 2 {
                        assert!(
                            chunk.as_flattened().iter().any(|v| *v != 0.),
                            "batch={batch}, tick={tick}"
                        );
                    }
                }
                worker.process_device(&mut port, &mut encoder);
            }
        }
    }

    #[test]
    fn recording_does_not_wait_for_output_and_playback_backlog_drains() {
        let gates = Arc::new(Gates::default());
        let (mut output, mut input, mut port) = callback::pair(gates.clone());
        let (frames, mut encoded) = mpsc::channel(MAX_BATCH);
        let mut worker = Worker::new(
            Default::default(),
            gates.clone(),
            AudioSettings {
                echo: false,
                noise: false,
                ..Default::default()
            },
            frames,
            watch::channel(Default::default()).0,
        );
        worker.status.capture = true;
        worker.status.playback = true;
        worker.voice_targets = true;
        let mut encoder = Encoder::voice().unwrap();
        input.transfer(&[0.2; FRAME_SAMPLES * MAX_BATCH]);
        worker.process_device(&mut port, &mut encoder);
        for i in 0..MAX_BATCH {
            assert_eq!(
                encoded.try_recv().unwrap().timestamp,
                (i * FRAME_SAMPLES) as u32
            );
        }
        // 只发生一次 40 ms 突发。之后设备每次只取 10 ms，排队深度也应回到一帧。
        output.transfer(&mut [[0.; 2]; FRAME_SAMPLES * MAX_BATCH]);
        worker.process_device(&mut port, &mut encoder);
        let underruns = gates.underruns.load(std::sync::atomic::Ordering::Relaxed);
        // 测试中连续调用，不等待硬件时钟，走成批取声的回收路径。
        for _ in 0..6100 {
            output.transfer(&mut [[0.; 2]; FRAME_SAMPLES]);
            worker.process_device(&mut port, &mut encoder);
        }
        assert_eq!(port.render.slots(), MAX_BATCH - 1);
        assert_eq!(
            gates.underruns.load(std::sync::atomic::Ordering::Relaxed),
            underruns
        );
    }
}
