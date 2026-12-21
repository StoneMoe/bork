//! Core Media 在打开 AV1 解码器时需要 av1C。只解析共享使用的 Main、8 位 4:2:0 视频。

/// 从 low-overhead OBU 关键帧构造 AV1CodecConfigurationRecord，保留完整的序列头。
pub fn av1_config(data: &[u8]) -> Option<Vec<u8>> {
    let (obu, payload) = sequence_header(data)?;
    let mut bits = Bits {
        data: payload,
        offset: 0,
    };
    if bits.read(5)? != 0 {
        // Main profile，排除静态图片及其精简序列头。
        return None;
    }
    let (level, tier, delay) = bits.operating_point()?;
    let position = bits.chroma_position()?;
    let mut config = Vec::with_capacity(4 + obu.len());
    config.extend_from_slice(&[0x81, level, (tier << 7) | 0x0c | position, delay]);
    config.extend_from_slice(obu);
    Some(config)
}

fn sequence_header(mut data: &[u8]) -> Option<(&[u8], &[u8])> {
    loop {
        let header = *data.first()?;
        if header & 0x83 != 2 {
            // 必须有大小字段，禁止位和保留位都为零。
            return None;
        }
        let mut start = 1 + usize::from(header & 4 != 0);
        let size = obu_size(data, &mut start)?;
        let (obu, rest) = data.split_at_checked(start.checked_add(size)?)?;
        match (header >> 3) & 15 {
            1 => return Some((obu, &obu[start..])),
            3 | 6 => return None, // 序列头必须在帧头前面。
            _ => data = rest,
        }
    }
}

fn obu_size(data: &[u8], start: &mut usize) -> Option<usize> {
    let mut size = 0u64;
    for shift in (0..56).step_by(7) {
        let byte = *data.get(*start)?;
        *start += 1;
        size |= u64::from(byte & 0x7f) << shift;
        if byte < 128 {
            return usize::try_from(size).ok();
        }
    }
    None
}

struct Bits<'a> {
    data: &'a [u8],
    offset: usize,
}

impl Bits<'_> {
    fn read(&mut self, width: usize) -> Option<u8> {
        let mut value = 0;
        for bit in self.offset..self.offset + width {
            value = (value << 1) | ((self.data.get(bit / 8)? >> (7 - bit % 8)) & 1);
        }
        self.offset += width;
        Some(value)
    }

    // 有些驱动写入 timing_info 与解码缓冲模型，后续操作点字段的起始位置随之改变。
    fn delay_bits(&mut self) -> Option<usize> {
        if self.read(1)? == 0 {
            return Some(0);
        }
        self.offset += 64;
        if self.read(1)? == 1 {
            // 跳过 UVLC 编码的 num_ticks_per_picture_minus_1。
            let mut zeros = 0;
            while zeros < 32 && self.read(1)? == 0 {
                zeros += 1;
            }
            if zeros < 32 {
                self.offset += zeros;
            }
        }
        if self.read(1)? == 0 {
            return Some(0);
        }
        let delay = self.read(5)? + 1;
        self.offset += 32 + 5 + 5;
        Some(usize::from(delay))
    }

    fn operating_point(&mut self) -> Option<(u8, u8, u8)> {
        let delay_bits = self.delay_bits()?;
        let display_delay = self.read(1)? != 0;
        let mut first = None;
        for _ in 0..=self.read(5)? {
            self.offset += 12;
            let level = self.read(5)?;
            let tier = if level > 7 { self.read(1)? } else { 0 };
            if delay_bits > 0 && self.read(1)? != 0 {
                self.offset += 2 * delay_bits + 1;
            }
            let delay = if display_delay && self.read(1)? != 0 {
                0x10 | self.read(4)?
            } else {
                0
            };
            first.get_or_insert((level, tier, delay));
        }
        first
    }

    // AV1 5.5.1。尺寸、帧标识、预测工具和屏幕内容工具都有可选字段。
    fn skip_coding_tools(&mut self) -> Option<()> {
        let size_bits = self.read(4)? + self.read(4)? + 2;
        self.offset += usize::from(size_bits);
        if self.read(1)? != 0 {
            self.offset += 7; // frame_id 长度。
        }
        self.offset += 7;
        let order_hint = self.read(1)? != 0;
        if order_hint {
            self.offset += 2;
        }
        // 只有编码器未自行选择时，序列头才包含强制开关。
        let choose_screen_tools = self.read(1)? != 0;
        let screen_tools = choose_screen_tools || self.read(1)? != 0;
        if screen_tools && self.read(1)? == 0 {
            self.offset += 1; // 强制整数运动矢量。
        }
        if order_hint {
            self.offset += 3;
        }
        self.offset += 3;
        Some(())
    }

    fn chroma_position(&mut self) -> Option<u8> {
        self.skip_coding_tools()?;
        if self.read(2)? != 0 {
            // 排除高位深和单色。
            return None;
        }
        if self.read(1)? != 0 {
            self.offset += 24; // 色彩描述。
        }
        self.offset += 1;
        self.read(2)
    }
}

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
