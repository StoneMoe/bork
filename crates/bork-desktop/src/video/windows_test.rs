use super::{Crop, Layout, VideoFormat};
use bork_engine::{Profile, VideoMeta};

#[test]
fn centered_nv12_skips_padding_and_aligns_chroma() {
    let layout = Layout {
        stride: 12,
        lines: 12,
        buffer: None,
    };
    let format = VideoFormat {
        profile: Profile::Baseline,
        width: 10,
        height: 8,
    };
    let meta = VideoMeta {
        key: true,
        timestamp: 0,
        duration: 33333,
        width: 4,
        height: 2,
    };
    // 横纵各留 6 像素黑边。起点从 (3, 3) 向下对齐到 (2, 2)，UV 行号为 1。
    let mut src = [0; 12 * 12 * 3 / 2];
    src[2 * 12 + 2..][..4].fill(80);
    src[3 * 12 + 2..][..4].fill(90);
    src[12 * 12 + 12 + 2..][..4].copy_from_slice(&[100, 140, 110, 150]);
    let mut out = vec![];
    layout
        .copy(&src, &mut out, Crop::new(format, meta))
        .unwrap();
    assert_eq!(out, [80, 80, 80, 80, 90, 90, 90, 90, 100, 140, 110, 150]);
}
