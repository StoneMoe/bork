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
