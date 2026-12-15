use bork_engine::{VideoChunk, VideoFormat};
use openh264::formats::YUVSource;

pub(super) struct Decoder(openh264::decoder::Decoder);

impl Decoder {
    pub fn open(_: VideoFormat) -> Result<Self, openh264::Error> {
        openh264::decoder::Decoder::new().map(Self)
    }

    pub fn decode(&mut self, chunk: &VideoChunk, buffer: &mut Vec<u8>) -> Result<bool, String> {
        let Some(frame) = self.0.decode(&chunk.data).map_err(|e| e.to_string())? else {
            return Ok(false);
        };
        let (w, h) = frame.dimensions();
        if (w, h) != (chunk.meta.width as usize, chunk.meta.height as usize) {
            return Err("解码后的画面尺寸与共享声明不符".into());
        }
        let (ys, us, vs) = frame.strides();
        buffer.resize(w * h * 3 / 2, 0);
        let (luma, chroma) = buffer.split_at_mut(w * h);
        for (dst, src) in luma.chunks_exact_mut(w).zip(frame.y().chunks_exact(ys)) {
            dst.copy_from_slice(&src[..w]);
        }
        // OpenH264 输出 I420，按各平面的实际行距交错写入 NV12。
        for (row, dst) in chroma.chunks_exact_mut(w).enumerate() {
            let u = &frame.u()[row * us..][..w / 2];
            let v = &frame.v()[row * vs..][..w / 2];
            for (pair, (&u, &v)) in dst.as_chunks_mut::<2>().0.iter_mut().zip(u.iter().zip(v)) {
                pair.copy_from_slice(&[u, v]);
            }
        }
        Ok(true)
    }
}
