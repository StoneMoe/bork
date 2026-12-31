use super::*;

#[test]
fn av1_config_from_windows_keyframe() {
    // 2560×1440 硬编的分隔符和完整序列头，后面是帧 OBU 的开头。
    let data = [
        0x12, 0, 0x0a, 15, 0, 0, 0, 0x66, 0xea, 0x7f, 0xec, 0xff, 0, 8, 0x66, 0x40, 0x40, 0x40,
        0x41, 0x32,
    ];
    let config = av1_config(&data).unwrap();
    assert_eq!(config[..4], [0x81, 12, 0x8c, 0]);
    assert_eq!(config[4..], data[2..19]);
    assert_eq!(av1_config(&data[..18]), None);
}
