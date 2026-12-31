use super::*;

#[test]
fn canceled_and_duplicate_file_fragments_do_not_keep_a_download_alive() {
    let now = Instant::now();
    let old = TransferId([1; 16]);
    let next = TransferId([2; 16]);
    let packet = |id: TransferId, first: u64, index: u16| {
        let part = Fragment {
            seq: first + u64::from(index),
            index,
            count: 3,
            bytes: Bytes::copy_from_slice(&id.0),
        };
        Bytes::from(Frame::encode(
            Channel::FileData,
            ReplayWindow::default(),
            Some(&part),
        ))
    };
    let mut rx = Reliable::default();
    rx.expect_file(old);
    rx.receive(packet(old, 1, 0), now, Duration::ZERO);
    rx.receive(
        packet(old, 1, 0),
        now + Duration::from_secs(20),
        Duration::ZERO,
    );
    assert_eq!(rx.file_progress(false), Some(now));

    rx.discard_file(false);
    rx.expect_file(next);
    rx.receive(
        packet(old, 1, 1),
        now + Duration::from_secs(21),
        Duration::ZERO,
    );
    assert_eq!(rx.buffered.parts, 0);
    let (_, ack) = rx.poll(now + Duration::from_secs(21), 0).unwrap();
    assert_eq!(Frame::decode(ack.into()).unwrap().ack.highest, 2);
    assert_eq!(rx.file_progress(false), None);

    // 尚未见过的旧块乱序抵达，不能为新下载续期。
    let start = now + Duration::from_secs(22);
    rx.receive(packet(next, 7, 0), start, Duration::ZERO);
    rx.receive(
        packet(old, 4, 1),
        start + Duration::from_secs(1),
        Duration::ZERO,
    );
    rx.receive(
        packet(old, 4, 0),
        start + Duration::from_secs(2),
        Duration::ZERO,
    );
    assert_eq!(rx.file_progress(false), Some(start));
    assert_eq!(rx.buffered.parts, 1);
    rx.discard_file(false);
    assert_eq!(rx.buffered.bytes, 0);
}

#[test]
fn a_full_file_window_still_allows_control_during_a_pause() {
    let now = Instant::now();
    let mut tx = Reliable::default();
    let data = Bytes::from(vec![1; tx.congestion.window]);
    assert!(tx.queue_bulk(Channel::FileData, data, MSS));
    while tx.poll(now, usize::MAX).is_some() {}

    // 旧分片还没获得确认，出口已暂停发送文件。静音状态仍须立即发出。
    assert!(tx.queue(Channel::Member, Bytes::from_static(&[1])));
    assert_eq!(tx.next_send(now, 0), Some(now));
    let (low, packet) = tx.poll(now, 0).unwrap();
    assert!(!low && Reliable::is_member_frame(&packet));
    assert!(tx.poll(now, 0).is_none());
}

#[test]
fn a_lost_file_ack_does_not_let_later_groups_overwrite_it() {
    let now = Instant::now();
    let ms = Duration::from_millis;
    let mut tx = Reliable::default();
    let mut rx = Reliable::default();
    let body = Bytes::from(vec![1; (MAX_IN_FLIGHT + 1) * 16]);
    rx.expect_file(TransferId([1; 16]));
    assert!(tx.queue_bulk(Channel::FileData, body.clone(), 16));
    for seq in 1..=MAX_IN_FLIGHT {
        let (_, data) = tx.poll(now, usize::MAX).unwrap();
        rx.receive(data.into(), now, ms(70));
        if seq == 1 {
            assert_eq!(rx.next_send(now, 0), Some(now + ms(5)));
        }
        if let Some((_, ack)) = rx.poll(now, 0)
            && seq != 64
        {
            tx.receive(ack.into(), now, ms(70));
        }
    }
    // 第一组最后一次确认丢失。即使后面各组都已确认，也不能复用它的槽位。
    assert!(tx.poll(now, usize::MAX).is_none());
    let retry = now + ms(500);
    let (_, data) = tx.poll(retry, usize::MAX).unwrap();
    rx.receive(data.into(), retry, ms(70));
    let (_, ack) = rx.poll(retry + ms(5), 0).unwrap();
    tx.receive(ack.into(), retry + ms(5), ms(70));
    let (_, last) = tx.poll(retry + ms(5), usize::MAX).unwrap();
    let (_, messages) = rx.receive(last.into(), retry + ms(5), ms(70)).unwrap();
    assert_eq!(messages, [body]);
}
