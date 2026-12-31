use super::*;

#[tokio::test]
async fn file_backoff_leaves_voice_live_and_does_not_restart_on_each_probe() {
    let mut endpoint = Endpoint::bind(([127, 0, 0, 1], 0).into()).unwrap();
    endpoint.socket.writable().await.unwrap();
    let now = Instant::now();
    endpoint.upload.last_audio = Some(now);
    endpoint
        .upload
        .sample_call_file(now, Duration::from_millis(70), Duration::from_millis(50));
    for _ in 0..2 {
        endpoint.enqueue(endpoint.addr, Bytes::from_static(b"file"), Delivery::Low);
    }
    let other = ([127, 0, 0, 1], 1).into();
    endpoint.enqueue(other, Bytes::from_static(b"forwarded"), Delivery::Low);
    assert_eq!(endpoint.dropped, 1);
    assert_eq!(endpoint.upload.recent.unwrap().addr, endpoint.addr);
    endpoint.enqueue(
        endpoint.addr,
        Bytes::from_static(b"control"),
        Delivery::Control,
    );
    endpoint.enqueue(
        endpoint.addr,
        Bytes::from_static(b"voice"),
        Delivery::Microphone(now + Duration::from_secs(1)),
    );
    endpoint.flush();
    assert!(endpoint.queues[VOICE].packets.is_empty());
    assert!(endpoint.queues[CONTROL].packets.is_empty());
    assert_eq!(endpoint.queues[BULK].packets.len(), 2);
    let resume = endpoint.paced_until(now).unwrap();
    endpoint.upload.sample_call_file(
        now + Duration::from_millis(50),
        Duration::from_millis(80),
        Duration::from_millis(50),
    );
    assert_eq!(
        endpoint.paced_until(now + Duration::from_millis(50)),
        Some(resume)
    );
    endpoint.upload.last_audio = Some(resume);
    assert!(endpoint.paced_until(resume).is_none());
    endpoint.upload.rate = Upload::MIN_RATE;
    endpoint.upload.back_off_file(
        now + Duration::from_secs(1),
        Duration::from_millis(80),
        false,
    );
    assert_eq!(endpoint.upload.rate, Upload::MIN_FILE_RATE);

    // 距离上次文件入队已超过近期窗口，仍在等下一片的发送额度。
    endpoint.upload.recent.as_mut().unwrap().at = now - Duration::from_millis(150);
    assert!(endpoint.bulk_constrained());
    endpoint.enqueue(other, Bytes::from_static(b"probe"), Delivery::Prediction);
    assert_eq!(endpoint.queues[BULK].packets.len(), 2);
    assert_eq!(endpoint.predictions, 0);

    // 退让后一直没发出文件数据，即使排队消退也应留在原速。
    endpoint.upload.sample_call_file(
        now + Duration::from_millis(1500),
        Duration::ZERO,
        Duration::from_millis(50),
    );
    assert_eq!(endpoint.upload.rate, Upload::MIN_FILE_RATE);
}

#[test]
fn clearing_a_short_queue_restores_the_previous_video_budget() {
    let start = Instant::now();
    let mut upload = Upload {
        next_probe: Some(start),
        rate: 900_000,
        ..Upload::default()
    };
    // 5 Mbps 复测中一次短时排队的尾部。清空后应在画面发送时限内恢复正常发送。
    let delays = [25, 31, 32, 44, 26, 33]
        .into_iter()
        .chain(std::iter::repeat_n(1, 20));
    for (n, delay) in delays.enumerate() {
        upload.sample(
            start + Duration::from_millis(n as u64 * 20),
            Duration::from_millis(delay),
            VIDEO_RATE,
            true,
        );
    }
    assert_eq!(upload.rate, VIDEO_RATE);
}

#[test]
fn isolated_delays_after_a_window_switch_do_not_collapse_the_rate() {
    let start = Instant::now();
    let mut upload = Upload {
        next_probe: Some(start),
        rate: 160_000,
        ..Upload::default()
    };
    // 2 Mbps 切窗实测。画面基本静止，个别空闲探测延迟比发送期间还高。
    for (n, delay) in [24, 3, 27, 3, 22, 5, 23, 2, 26, 3].into_iter().enumerate() {
        upload.sample(
            start + Duration::from_millis(n as u64 * 40),
            Duration::from_millis(delay),
            VIDEO_RATE,
            n % 2 == 1,
        );
    }
    assert!(upload.rate >= 160_000);
}

#[test]
fn batched_feedback_allows_progress_but_a_stalled_uplink_backs_off() {
    let mut upload = Upload::default();
    let start = Instant::now();
    // 每 20 ms 成批交付，既可能扫过各个位置，也可能一直在批次开始时发出。
    let delays = [0, 17, 12, 8, 4]
        .into_iter()
        .cycle()
        .take(20)
        .chain(std::iter::repeat_n(13, 60));
    for (n, delay) in delays.enumerate() {
        upload.sample(
            start + Duration::from_millis(n as u64 * 20),
            Duration::from_millis(delay),
            VIDEO_RATE,
            true,
        );
    }
    let clear = upload.rate;
    assert_eq!(clear, VIDEO_RATE);
    for n in 1..=4 {
        upload.sample(
            start + Duration::from_millis(1600 + n * 50),
            Duration::from_millis(n * 50),
            VIDEO_RATE,
            true,
        );
    }
    let congested = upload.rate;
    assert!(congested < 32_000);
    for n in 1..=10 {
        upload.sample(
            start + Duration::from_millis(1800 + n * 100),
            Duration::ZERO,
            VIDEO_RATE,
            true,
        );
    }
    assert!(upload.rate > congested);
}

#[cfg(windows)]
#[tokio::test]
async fn expired_static_frame_requests_one_key_after_drain() {
    let mut endpoint = Endpoint::bind(([127, 0, 0, 1], 0).into()).unwrap();
    endpoint.enqueue_video(
        vec![endpoint.addr].into(),
        Bytes::from_static(&[7; 100]),
        Instant::now(),
        true,
    );
    endpoint.send(VIDEO).unwrap();
    assert_eq!(endpoint.take_drained_video_loss(), None);
    for _ in 0..2 {
        endpoint.enqueue_video(
            vec![endpoint.addr].into(),
            Bytes::from_static(&[7; 100]),
            Instant::now(),
            false,
        );
    }
    endpoint.send(VIDEO).unwrap();
    assert_eq!(endpoint.take_drained_video_loss(), None);
    endpoint.send(VIDEO).unwrap();
    assert_eq!(endpoint.take_drained_video_loss(), Some([7; 16]));
    assert_eq!(endpoint.take_drained_video_loss(), None);
}

#[tokio::test]
async fn video_pacing_never_holds_audio_or_expands_the_queue_per_viewer() {
    let mut endpoint = Endpoint::bind(([127, 0, 0, 1], 0).into()).unwrap();
    endpoint.socket.writable().await.unwrap();
    let now = Instant::now();
    let later = now + Duration::from_secs(1);
    let targets: Arc<[_]> = vec![endpoint.addr; 49].into();
    for _ in 0..233 {
        endpoint.enqueue_video(
            targets.clone(),
            Bytes::from_static(&[1; 1200]),
            later,
            false,
        );
    }
    endpoint.upload.due = Some(later);
    endpoint.enqueue(endpoint.addr, Bytes::from_static(&[2; 1100]), Delivery::Low);
    endpoint.enqueue(
        endpoint.addr,
        Bytes::from_static(b"mic"),
        Delivery::Microphone(later),
    );
    endpoint.enqueue(
        endpoint.addr,
        Bytes::from_static(b"old"),
        Delivery::Voice(now),
    );
    endpoint.enqueue(
        endpoint.addr,
        Bytes::from_static(b"system"),
        Delivery::SystemAudio(later),
    );
    endpoint.enqueue(
        endpoint.addr,
        Bytes::from_static(b"relay"),
        Delivery::Voice(later),
    );
    endpoint.mute();
    endpoint.flush();
    assert_eq!(endpoint.expired_media(), (1, 0));
    assert_eq!(endpoint.dropped, 1);
    assert_eq!(endpoint.queues[VIDEO].packets.len(), 233);
    assert_eq!(endpoint.queues[BULK].packets.len(), 1);
    assert!(endpoint.queues[VOICE].packets.is_empty());
    let mut buf = [0; 8];
    for expected in [b"relay".as_slice(), b"system"] {
        let (n, _) =
            tokio::time::timeout(Duration::from_secs(1), endpoint.socket.recv_from(&mut buf))
                .await
                .expect("代转语音应先于系统声音发出")
                .unwrap();
        assert_eq!(&buf[..n], expected);
    }
}
