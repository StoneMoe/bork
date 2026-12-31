use super::*;

impl Worker {
    pub(super) fn generated(&mut self, encoder: &mut Encoder) {
        let mut timestamp = 0;
        let mut reference = bork_media::SILENCE;
        self.status.running = true;
        self.status.capture = true;
        self.status.playback = true;
        while self.update(encoder).is_some() {
            let mic = simulated::recording(timestamp, &self.gates);
            self.configure_capture(encoder);
            self.reference(reference);
            if mic.generation & 1 == 0 {
                self.capture(mic, encoder);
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
