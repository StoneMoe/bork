#[cfg(target_os = "linux")]
use super::linux::Hardware;
#[cfg(target_os = "macos")]
use super::macos::Hardware;
use super::{Crop, Frame, gpu::Target};
use bork_engine::{VideoChunk, VideoFormat};
use openh264::formats::YUVSource;

enum Backend {
    Pending,
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    WaitingForKey,
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    Hardware(Hardware),
    Software(openh264::decoder::Decoder),
}

pub(super) struct Decoder {
    backend: Backend,
    format: VideoFormat,
}

impl Decoder {
    pub(super) fn codecs(_format: VideoFormat, _target: &Target) -> (bool, bool) {
        #[cfg(target_os = "linux")]
        return Hardware::codecs(_format);
        #[cfg(target_os = "macos")]
        return Hardware::codecs();
        #[cfg(not(any(target_os = "linux", target_os = "macos")))]
        (false, false)
    }

    pub fn open(format: VideoFormat, _target: Option<&Target>) -> Result<Self, openh264::Error> {
        Ok(Self {
            backend: Backend::Pending,
            format,
        })
    }

    pub fn decode(&mut self, chunk: &VideoChunk, output: &mut Frame) -> Result<bool, String> {
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        {
            if matches!(self.backend, Backend::Pending)
                && let Some(hw) = Hardware::open(self.format, chunk)
            {
                self.backend = Backend::Hardware(hw);
            }
            if let Backend::Hardware(hw) = &mut self.backend {
                match hw.decode(chunk, &mut output.pixels) {
                    Ok(ready) => return Ok(ready),
                    Err(()) if !self.format.profile.is_h264() => {
                        return Err("共享硬解未能交付画面".into());
                    }
                    Err(()) => {
                        tracing::warn!("硬解未能交付画面，从关键帧改用 OpenH264");
                        self.backend = Backend::WaitingForKey;
                    }
                }
            }
        }
        if !matches!(self.backend, Backend::Software(_)) {
            if !self.format.profile.is_h264() {
                return Err("当前格式的硬件解码器不可用".into());
            }
            if !chunk.meta.key {
                return Ok(false);
            }
            self.use_software()?;
        }
        self.decode_software(chunk, output)
    }

    fn decode_software(&mut self, chunk: &VideoChunk, output: &mut Frame) -> Result<bool, String> {
        let Backend::Software(decoder) = &mut self.backend else {
            unreachable!()
        };
        let buffer = &mut output.pixels;
        let Some(frame) = decoder.decode(&chunk.data).map_err(|e| e.to_string())? else {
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

    fn use_software(&mut self) -> Result<(), String> {
        self.backend =
            Backend::Software(openh264::decoder::Decoder::new().map_err(|e| e.to_string())?);
        tracing::info!("使用 OpenH264 软件解码");
        Ok(())
    }
}
