//! 低延迟 Media Foundation 解码。COM 对象的创建、使用和释放都在观看线程完成。
use super::Crop;
use bork_engine::{VideoChunk, VideoFormat};
use std::{mem::ManuallyDrop, ptr};
use windows::{
    Win32::{
        Foundation::HMODULE,
        Graphics::{Direct3D::D3D_DRIVER_TYPE_HARDWARE, Direct3D11::*},
        Media::MediaFoundation::*,
        System::Com::*,
    },
    core::{Interface, Result},
};

struct MediaFoundation;

impl MediaFoundation {
    fn open() -> Result<Self> {
        unsafe {
            CoInitializeEx(None, COINIT_MULTITHREADED).ok()?;
            if let Err(error) = MFStartup(MF_VERSION, MFSTARTUP_FULL) {
                CoUninitialize();
                return Err(error);
            }
        }
        Ok(Self)
    }
}

impl Drop for MediaFoundation {
    fn drop(&mut self) {
        unsafe {
            let _ = MFShutdown();
            CoUninitialize();
        }
    }
}

struct Layout {
    stride: usize,
    lines: usize,
    buffer: Option<u32>,
}

impl Layout {
    fn select(decoder: &IMFTransform) -> Result<Self> {
        unsafe {
            for i in 0..32 {
                let ty = decoder.GetOutputAvailableType(0, i)?;
                if ty.GetGUID(&MF_MT_SUBTYPE)? != MFVideoFormat_NV12 {
                    continue;
                }
                decoder.SetOutputType(0, &ty, 0)?;
                let dimensions = ty.GetUINT64(&MF_MT_FRAME_SIZE)?;
                let stride = ty
                    .GetUINT32(&MF_MT_DEFAULT_STRIDE)
                    .unwrap_or((dimensions >> 32) as u32);
                let lines = dimensions as u32;
                let info = decoder.GetOutputStreamInfo(0)?;
                if stride > 4096 || lines > 1440 || info.cbSize > 16 << 20 {
                    return Err(MF_E_INVALIDMEDIATYPE.into());
                }
                let provides = info.dwFlags & MFT_OUTPUT_STREAM_PROVIDES_SAMPLES.0 as u32 != 0;
                let size = info.cbSize.max(stride * lines * 3 / 2);
                return Ok(Self {
                    stride: stride as usize,
                    lines: lines as usize,
                    buffer: (!provides).then_some(size),
                });
            }
        }
        Err(MF_E_INVALIDMEDIATYPE.into())
    }

    fn read_surface(&self, surface: &IMF2DBuffer2, out: &mut Vec<u8>, crop: Crop) -> Result<()> {
        // 只读映射不需要在解锁时把帧写回显存。NV12 从左上角开始，行距由本次映射决定。
        unsafe {
            let (mut scan, mut start) = (ptr::null_mut(), ptr::null_mut());
            let (mut pitch, mut len) = (0, 0);
            surface.Lock2DSize(
                MF2DBuffer_LockFlags_Read,
                &mut scan,
                &mut pitch,
                &mut start,
                &mut len,
            )?;
            let result = if pitch > 0 && scan == start {
                let layout = Layout {
                    stride: pitch as usize,
                    ..*self
                };
                let src = std::slice::from_raw_parts(scan, len as usize);
                layout.copy(src, out, crop)
            } else {
                Err(MF_E_BUFFERTOOSMALL.into())
            };
            surface.Unlock2D()?;
            result
        }
    }

    fn copy(&self, src: &[u8], out: &mut Vec<u8>, crop: Crop) -> Result<()> {
        let Crop {
            left,
            top,
            width,
            height,
        } = crop;
        // 某些驱动将 1080 行填充到 1088 行。UV 平面在填充行之后。
        let luma = self.stride * self.lines;
        let bottom = top + height;
        if left + width > self.stride
            || bottom > self.lines
            || src.len() < luma + self.stride * bottom / 2
        {
            return Err(MF_E_BUFFERTOOSMALL.into());
        }
        out.clear();
        out.reserve(width * height * 3 / 2);
        let y = &src[self.stride * top..luma];
        let uv = &src[luma + self.stride * (top / 2)..];
        for (plane, n) in [(y, height), (uv, height / 2)] {
            if width == self.stride {
                out.extend_from_slice(&plane[..width * n]);
            } else {
                for row in plane.chunks_exact(self.stride).take(n) {
                    out.extend_from_slice(&row[left..left + width]);
                }
            }
        }
        Ok(())
    }
}

pub(super) struct Decoder {
    transform: IMFTransform,
    layout: Layout,
    manager: Option<IMFDXGIDeviceManager>,
    format: VideoFormat,
    _mf: MediaFoundation,
}

impl Decoder {
    // Media Foundation 只有在设置 DXGI 管理器后才可用 D3D11 解码。设备由解码线程和系统工作线程共用。
    fn accelerate(decoder: &IMFTransform) -> Result<IMFDXGIDeviceManager> {
        unsafe {
            let mut device = None;
            D3D11CreateDevice(
                None,
                D3D_DRIVER_TYPE_HARDWARE,
                HMODULE::default(),
                D3D11_CREATE_DEVICE_VIDEO_SUPPORT | D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                None,
                D3D11_SDK_VERSION,
                Some(&mut device),
                None,
                None,
            )?;
            let device =
                device.ok_or_else(|| windows::core::Error::from(MF_E_UNSUPPORTED_D3D_TYPE))?;
            let threads = device.cast::<ID3D11Multithread>()?;
            let _ = threads.SetMultithreadProtected(true);
            let mut token = 0;
            let mut manager = None;
            MFCreateDXGIDeviceManager(&mut token, &mut manager)?;
            let manager =
                manager.ok_or_else(|| windows::core::Error::from(MF_E_UNSUPPORTED_D3D_TYPE))?;
            manager.ResetDevice(&device, token)?;
            decoder.ProcessMessage(MFT_MESSAGE_SET_D3D_MANAGER, manager.as_raw() as usize)?;
            Ok(manager)
        }
    }

    pub fn open(format: VideoFormat) -> Result<Self> {
        Self::create(format, true).or_else(|error| {
            tracing::debug!(%error, "无法启用硬件解码，使用系统软件解码器");
            Self::create(format, false)
        })
    }

    pub(super) fn create(format: VideoFormat, hardware: bool) -> Result<Self> {
        let mf = MediaFoundation::open()?;
        unsafe {
            let transform: IMFTransform =
                CoCreateInstance(&CLSID_MSH264DecoderMFT, None, CLSCTX_INPROC_SERVER)?;
            if let Ok(attrs) = transform.GetAttributes() {
                let _ = attrs.SetUINT32(&MF_LOW_LATENCY, 1);
            }
            let manager = hardware.then(|| Self::accelerate(&transform)).transpose()?;
            let input = MFCreateMediaType()?;
            input.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
            input.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_H264)?;
            input.SetUINT64(
                &MF_MT_FRAME_SIZE,
                (u64::from(format.width) << 32) | u64::from(format.height),
            )?;
            input.SetUINT64(&MF_MT_FRAME_RATE, (30 << 32) | 1)?;
            input.SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)?;
            transform.SetInputType(0, &input, 0)?;
            let layout = Layout::select(&transform)?;
            transform.ProcessMessage(MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, 0)?;
            transform.ProcessMessage(MFT_MESSAGE_NOTIFY_START_OF_STREAM, 0)?;
            Ok(Self {
                transform,
                layout,
                manager,
                format,
                _mf: mf,
            })
        }
    }

    fn input(&self, chunk: &VideoChunk) -> Result<()> {
        unsafe {
            let sample = MFCreateSample()?;
            let len = chunk.data.len();
            let buffer = MFCreateMemoryBuffer(len as u32)?;
            let mut raw = ptr::null_mut();
            buffer.Lock(&mut raw, None, None)?;
            ptr::copy_nonoverlapping(chunk.data.as_ptr(), raw, len);
            buffer.Unlock()?;
            buffer.SetCurrentLength(len as u32)?;
            sample.AddBuffer(&buffer)?;
            sample.SetSampleTime(chunk.meta.timestamp as i64 * 10)?;
            sample.SetSampleDuration(i64::from(chunk.meta.duration) * 10)?;
            if chunk.meta.key {
                sample.SetUINT32(&MFSampleExtension_CleanPoint, 1)?;
            }
            self.transform.ProcessInput(0, &sample, 0)
        }
    }

    fn output(&self) -> Result<IMFSample> {
        unsafe {
            let mut data = MFT_OUTPUT_DATA_BUFFER::default();
            if let Some(size) = self.layout.buffer {
                let sample = MFCreateSample()?;
                sample.AddBuffer(&MFCreateMemoryBuffer(size)?)?;
                data.pSample = ManuallyDrop::new(Some(sample));
            }
            let mut status = 0;
            let result =
                self.transform
                    .ProcessOutput(0, std::slice::from_mut(&mut data), &mut status);
            let sample = ManuallyDrop::into_inner(data.pSample);
            drop(ManuallyDrop::into_inner(data.pEvents));
            result?;
            sample.ok_or_else(|| MF_E_TRANSFORM_NEED_MORE_INPUT.into())
        }
    }

    pub fn decode(&mut self, chunk: &VideoChunk, buffer: &mut Vec<u8>) -> Result<bool> {
        // 某些设备在读取首个 SPS 后才能确定是否支持这路 H.264。此时可用同一关键帧重试。
        let result = self.decode_frame(chunk, buffer);
        if result.is_err() && self.manager.is_some() && chunk.meta.key {
            *self = Self::create(self.format, false)?;
            return self.decode_frame(chunk, buffer);
        }
        result
    }

    fn decode_frame(&mut self, chunk: &VideoChunk, buffer: &mut Vec<u8>) -> Result<bool> {
        self.input(chunk)?;
        let mut sample = self.output();
        if sample
            .as_ref()
            .is_err_and(|e| e.code() == MF_E_TRANSFORM_STREAM_CHANGE)
        {
            self.layout = Layout::select(&self.transform)?;
            sample = self.output();
        }
        if sample
            .as_ref()
            .is_err_and(|e| e.code() == MF_E_TRANSFORM_NEED_MORE_INPUT)
        {
            return Ok(false);
        }
        unsafe {
            let bytes = sample?.ConvertToContiguousBuffer()?;
            let crop = Crop::new(self.format, chunk.meta);
            if let Ok(surface) = bytes.cast::<IMF2DBuffer2>() {
                return self
                    .layout
                    .read_surface(&surface, buffer, crop)
                    .map(|_| true);
            }
            let mut ptr = ptr::null_mut();
            let mut len = 0;
            bytes.Lock(&mut ptr, None, Some(&mut len))?;
            let slice = std::slice::from_raw_parts(ptr, len as usize);
            let result = self.layout.copy(slice, buffer, crop);
            bytes.Unlock()?;
            result.map(|_| true)
        }
    }
}

#[test]
fn centered_nv12_skips_padding_and_aligns_chroma() {
    use bork_engine::{Profile, VideoMeta};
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
