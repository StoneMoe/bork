use super::*;

#[test]
fn oversized_frame_and_its_dependents_are_skipped() {
    let (tx, mut rx) = channel(1);
    let data = vec![1u8; MAX_CHUNK + 1];
    let mut frame = Frame {
        data: data.as_ptr(),
        length: data.len() as u32,
        ..Default::default()
    };
    assert!(!frame.try_send(&tx, false));
    frame.length = 10;
    assert!(!frame.try_send(&tx, true));
    frame.key = 1;
    assert!(frame.try_send(&tx, true));
    assert!(matches!(rx.try_recv(), Ok(Signal::Frame(chunk)) if chunk.meta.key));
}

#[test]
fn only_consecutive_oversized_keys_trigger_reduction() {
    let mut frame = Frame {
        width: 1600,
        height: 900,
        key: 1,
        length: MAX_CHUNK as u32 + 1,
        ..Default::default()
    };
    let mut previous = false;
    assert!(!frame.repeated_oversize(&mut previous));
    frame.key = 0;
    assert!(!frame.repeated_oversize(&mut previous));
    frame.key = 1;
    assert!(frame.repeated_oversize(&mut previous));
    frame.length = MAX_CHUNK as u32;
    assert!(!frame.repeated_oversize(&mut previous));
    frame.length += 1;
    assert!(!frame.repeated_oversize(&mut previous));
    assert!(frame.repeated_oversize(&mut previous));
}
