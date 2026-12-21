use super::{Crop, Frame, gpu::Target};
use bork_engine::{VideoChunk, VideoFormat};
use openh264::formats::YUVSource;

pub(super) struct Decoder {
    decoder: openh264::decoder::Decoder,
    format: VideoFormat,
}

impl Decoder {
    pub(super) fn codecs(_format: VideoFormat, _target: &Target) -> (bool, bool) {
        (false, false)
    }

    pub fn open(format: VideoFormat, _target: Option<&Target>) -> Result<Self, openh264::Error> {
        Ok(Self {
            decoder: openh264::decoder::Decoder::new()?,
            format,
        })
    }

    pub fn decode(&mut self, chunk: &VideoChunk, output: &mut Frame) -> Result<bool, String> {
        let buffer = &mut output.pixels;
        let Some(frame) = self
            .decoder
            .decode(&chunk.data)
            .map_err(|e| e.to_string())?
        else {
            return Ok(false);
        };
        if frame.dimensions() != (self.format.width.into(), self.format.height.into()) {
            return Err("解码后的画面尺寸与共享声明不符".into());
        }
        let Crop {
            left,
            top,
            width,
            height,
        } = Crop::new(self.format, chunk.meta);
        let (ys, us, vs) = frame.strides();
        buffer.resize(width * height * 3 / 2, 0);
        let (luma, chroma) = buffer.split_at_mut(width * height);
        for (row, dst) in luma.chunks_exact_mut(width).enumerate() {
            let start = (top + row) * ys + left;
            dst.copy_from_slice(&frame.y()[start..start + width]);
        }
        // OpenH264 输出 I420，按各平面的实际行距交错写入 NV12。
        for (row, dst) in chroma.chunks_exact_mut(width).enumerate() {
            let row = top / 2 + row;
            let u = &frame.u()[row * us + left / 2..][..width / 2];
            let v = &frame.v()[row * vs + left / 2..][..width / 2];
            for (pair, (&u, &v)) in dst.as_chunks_mut::<2>().0.iter_mut().zip(u.iter().zip(v)) {
                pair.copy_from_slice(&[u, v]);
            }
        }
        Ok(true)
    }
}
