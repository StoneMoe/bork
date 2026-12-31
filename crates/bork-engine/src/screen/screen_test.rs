use super::*;

#[test]
fn a_burst_after_a_large_key_frame_does_not_break_the_reference_chain() {
    let mut screens = Screens::default();
    let peer = PeerId::from_bytes([1; 16]).unwrap();
    let screen = Screen {
        stream: [2; 16],
        paused: false,
        format: VideoFormat {
            profile: crate::Profile::Baseline,
            width: 2560,
            height: 1440,
        },
    };
    let reader = screens.watch(peer, screen, false);
    // 发送关键帧约用了半秒。解码器刚开始读，就同时收到了后面的预测帧。
    for unit in 1..=16 {
        let meta = crate::VideoMeta {
            key: unit == 1,
            timestamp: u64::from(unit) * 33_333,
            duration: 33_333,
            width: screen.format.width,
            height: screen.format.height,
        };
        screens.deliver(
            peer,
            screen,
            unit,
            VideoChunk {
                meta,
                data: bytes::Bytes::from_static(b"video"),
            },
        );
    }
    for unit in 1..=16 {
        assert_eq!(reader.recv_timeout(Duration::ZERO).unwrap().unit, unit);
    }
}
