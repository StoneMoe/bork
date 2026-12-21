//! 低延迟 Media Foundation 解码。COM 对象的创建、使用和释放都在观看线程完成。
mod dx12;
use super::{Crop, Frame, gpu::Target};
use bork_engine::{Profile, VideoChunk, VideoFormat};
use std::{cell::LazyCell, mem::ManuallyDrop, ptr};
use windows::{
    Win32::{
        Foundation::HMODULE,
        Graphics::{
            Direct3D::{D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_UNKNOWN},
            Direct3D11::*,
            Dxgi::Common::DXGI_FORMAT_NV12,
        },
        Media::MediaFoundation::*,
        System::Com::*,
    },
    core::{GUID, Interface, Result},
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

fn subtype(profile: Profile) -> GUID {
    match profile {
        Profile::Hevc => MFVideoFormat_HEVC,
        Profile::Av1 => MFVideoFormat_AV1,
        Profile::Baseline | Profile::Main => MFVideoFormat_H264,
    }
}

fn transform(profile: Profile) -> Result<IMFTransform> {
    if profile.is_h264() {
        return unsafe { CoCreateInstance(&CLSID_MSH264DecoderMFT, None, CLSCTX_INPROC_SERVER) };
    }
    // 系统 HEVC 和 AV1 扩展通过同步解码器使用 DXVA。只枚举硬件 MFT 会漏掉这条路径。
    let media = |guid| MFT_REGISTER_TYPE_INFO {
        guidMajorType: MFMediaType_Video,
        guidSubtype: guid,
    };
    let mut list = ptr::null_mut();
    let mut count = 0;
    unsafe {
        MFTEnumEx(
            MFT_CATEGORY_VIDEO_DECODER,
            MFT_ENUM_FLAG_SYNCMFT | MFT_ENUM_FLAG_SORTANDFILTER,
            Some(&media(subtype(profile))),
            Some(&media(MFVideoFormat_NV12)),
            &mut list,
            &mut count,
        )?;
        if list.is_null() {
            return Err(MF_E_TOPO_CODEC_NOT_FOUND.into());
        }
        let decoders = std::slice::from_raw_parts_mut(list, count as usize);
        let result = decoders.iter().flatten().find_map(|candidate| {
            let decoder = candidate.ActivateObject::<IMFTransform>().ok()?;
            candidate.DetachObject().ok()?;
            let attrs = decoder.GetAttributes().ok()?;
            (attrs.GetUINT32(&MF_SA_D3D11_AWARE).ok()? != 0).then_some(decoder)
        });
        // MFTEnumEx 分别交付每个 COM 引用和存放它们的任务分配器数组。
        ptr::drop_in_place(decoders);
        CoTaskMemFree(Some(list.cast()));
        result.ok_or_else(|| MF_E_TOPO_CODEC_NOT_FOUND.into())
    }
}

fn require_hardware(device: &ID3D11Device, format: VideoFormat) -> Result<()> {
    // 原生 D3D11 与 D3D11On12 支持的格式可能不同。即使能拿到共享纹理，
    // 系统解码器也可能先在 CPU 解码再上传，必须用实际解码设备核对 DXVA 配置。
    let profile = match format.profile {
        Profile::Hevc => D3D11_DECODER_PROFILE_HEVC_VLD_MAIN,
        Profile::Av1 => D3D11_DECODER_PROFILE_AV1_VLD_PROFILE0,
        Profile::Baseline | Profile::Main => return Ok(()),
    };
    let desc = D3D11_VIDEO_DECODER_DESC {
        Guid: profile,
        SampleWidth: format.width.into(),
        SampleHeight: format.height.into(),
        OutputFormat: DXGI_FORMAT_NV12,
    };
    let video = device.cast::<ID3D11VideoDevice>()?;
    if unsafe { video.GetVideoDecoderConfigCount(&desc)? } == 0 {
        return Err(MF_E_UNSUPPORTED_D3D_TYPE.into());
    }
    Ok(())
}

fn probe_dxva(device: &ID3D11Device, format: VideoFormat, path: &str) -> bool {
    match require_hardware(device, format) {
        Ok(()) => {
            tracing::debug!(?format, path, "找到可用的 DXVA 解码配置");
            true
        }
        Err(error) => {
            tracing::debug!(?format, path, hr = ?error.code(), "当前尺寸没有可用的 DXVA 解码配置");
            false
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

pub(super) enum Mode<'a> {
    Shared(&'a Target),
    Hardware(Option<&'a Target>),
    Software,
}

pub(super) struct Decoder {
    transform: IMFTransform,
    shared: Option<dx12::Output>,
    waiting_for_key: bool,
    pending: u8, // 新格式解码器连续接收输入却没有返回画面的次数。
    layout: Layout,
    manager: Option<IMFDXGIDeviceManager>,
    format: VideoFormat,
    _mf: MediaFoundation,
}

impl Decoder {
    fn can_share(target: &Target) -> bool {
        target
            .device
            .features()
            .contains(eframe::wgpu::Features::TEXTURE_FORMAT_NV12)
    }

    fn probe_shared(target: &Target) -> Option<ID3D11Device> {
        if !Self::can_share(target) {
            tracing::debug!("渲染设备未启用 NV12 纹理，改用 D3D11 探测");
            return None;
        }
        match dx12::Output::open(target) {
            Ok((device, _)) => Some(device),
            Err(error) => {
                tracing::debug!(hr = ?error.code(), "无法建立 DX12 共享路径，改用 D3D11 探测");
                None
            }
        }
    }

    pub(super) fn codecs(format: VideoFormat, target: &Target) -> (bool, bool) {
        let _mf = match MediaFoundation::open() {
            Ok(mf) => mf,
            Err(error) => {
                tracing::warn!(hr = ?error.code(), "无法初始化 Media Foundation，跳过硬解探测");
                return (false, false);
            }
        };
        // 同一显卡的两种接口也可能支持不同格式。双显卡机器还需保留默认设备的能力。
        let shared = Self::probe_shared(target);
        let native = LazyCell::new(|| Self::hardware_device(Some(target)).ok());
        let default = LazyCell::new(|| {
            Self::hardware_device(None)
                .inspect_err(|e| {
                    tracing::debug!(hr = ?e.code(), "无法建立 D3D11 硬件解码设备");
                })
                .ok()
        });
        let supports = |profile| {
            let candidate = VideoFormat { profile, ..format };
            let hardware = shared
                .as_ref()
                .is_some_and(|d| probe_dxva(d, candidate, "D3D11On12"))
                || (Self::can_share(target)
                    && native
                        .as_ref()
                        .is_some_and(|d| probe_dxva(d, candidate, "D3D11/DX12")))
                || default
                    .as_ref()
                    .is_some_and(|d| probe_dxva(d, candidate, "D3D11"));
            if !hardware {
                return false;
            }
            transform(profile).inspect_err(|e| {
                tracing::debug!(?profile, hr = ?e.code(), "找不到可用的 Media Foundation 解码器");
            }).is_ok()
        };
        (supports(Profile::Hevc), supports(Profile::Av1))
    }

    // Media Foundation 只有在设置 DXGI 管理器后才可用 D3D11 解码。设备由解码线程和系统工作线程共用。
    fn hardware_device(target: Option<&Target>) -> Result<ID3D11Device> {
        let adapter = target.map(dx12::adapter).transpose()?;
        unsafe {
            let mut device = None;
            D3D11CreateDevice(
                adapter.as_ref(),
                if adapter.is_some() {
                    D3D_DRIVER_TYPE_UNKNOWN
                } else {
                    D3D_DRIVER_TYPE_HARDWARE
                },
                HMODULE::default(),
                D3D11_CREATE_DEVICE_VIDEO_SUPPORT | D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                None,
                D3D11_SDK_VERSION,
                Some(&mut device),
                None,
                None,
            )?;
            device.ok_or_else(|| MF_E_UNSUPPORTED_D3D_TYPE.into())
        }
    }

    fn accelerate(
        decoder: &IMFTransform,
        device: &ID3D11Device,
        format: VideoFormat,
    ) -> Result<IMFDXGIDeviceManager> {
        require_hardware(device, format)?;
        unsafe {
            let threads = device.cast::<ID3D11Multithread>()?;
            let _ = threads.SetMultithreadProtected(true);
            let mut token = 0;
            let mut manager = None;
            MFCreateDXGIDeviceManager(&mut token, &mut manager)?;
            let manager =
                manager.ok_or_else(|| windows::core::Error::from(MF_E_UNSUPPORTED_D3D_TYPE))?;
            manager.ResetDevice(device, token)?;
            decoder.ProcessMessage(MFT_MESSAGE_SET_D3D_MANAGER, manager.as_raw() as usize)?;
            Ok(manager)
        }
    }

    pub fn open(format: VideoFormat, target: Option<&Target>) -> Result<Self> {
        if let Some(target) = target.filter(|t| Self::can_share(t)) {
            match Self::create(format, Mode::Shared(target)) {
                Ok(decoder) => return Ok(decoder),
                Err(error) => {
                    tracing::debug!(hr = ?error.code(), profile = ?format.profile, "D3D11On12 不可用，尝试同一显卡的原生 D3D11 硬解")
                }
            }
            match Self::create(format, Mode::Hardware(Some(target))) {
                Ok(decoder) => return Ok(decoder),
                Err(error) => {
                    tracing::debug!(hr = ?error.code(), profile = ?format.profile, "渲染显卡硬解不可用，尝试默认 D3D11 设备")
                }
            }
        }
        Self::create(format, Mode::Hardware(None)).or_else(|error| {
            if !format.profile.is_h264() {
                return Err(error);
            }
            tracing::debug!(hr = ?error.code(), "无法启用硬件解码，使用系统 H.264 软件解码器");
            Self::create(format, Mode::Software)
        })
    }

    pub(super) fn create(format: VideoFormat, mode: Mode<'_>) -> Result<Self> {
        let mf = MediaFoundation::open()?;
        unsafe {
            let transform = transform(format.profile)?;
            if let Ok(attrs) = transform.GetAttributes() {
                let _ = attrs.SetUINT32(&MF_LOW_LATENCY, 1);
            }
            let (manager, shared, path) = match mode {
                Mode::Shared(target) => {
                    let (device, output) = dx12::Output::open(target)?;
                    (
                        Some(Self::accelerate(&transform, &device, format)?),
                        Some(output),
                        "D3D11On12",
                    )
                }
                Mode::Hardware(target) => {
                    let device = Self::hardware_device(target)?;
                    let manager = Self::accelerate(&transform, &device, format)?;
                    let output = target.and_then(|target| {
                        dx12::Output::native(target, &device)
                            .inspect_err(|e| tracing::debug!(hr = ?e.code(), "D3D11 与 DX12 无法同步，改用像素上传"))
                            .ok()
                    });
                    (Some(manager), output, "D3D11")
                }
                Mode::Software => (None, None, "software"),
            };
            let input = MFCreateMediaType()?;
            input.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
            input.SetGUID(&MF_MT_SUBTYPE, &subtype(format.profile))?;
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
            tracing::info!(
                profile = ?format.profile,
                path,
                shared = shared.is_some(),
                "启用 Windows 共享解码器"
            );
            Ok(Self {
                transform,
                shared,
                waiting_for_key: false,
                pending: 0,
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

    pub fn decode(&mut self, chunk: &VideoChunk, frame: &mut Frame) -> Result<bool> {
        // 某些设备在读取首个 SPS 后才能确定是否支持这路 H.264。此时可用同一关键帧重试。
        frame.surface = None;
        if self.waiting_for_key && !chunk.meta.key {
            return Ok(false);
        }
        self.waiting_for_key = false;
        let mut result = self.decode_frame(chunk, frame);
        if let Err(error) = &result
            && self.shared.is_some()
            && chunk.meta.key
        {
            tracing::warn!(hr = ?error.code(), "共享纹理解码失败，尝试常规解码");
            *self = Self::open(self.format, None)?;
            result = self.decode_frame(chunk, frame);
        }
        if let Err(error) = &result
            && self.manager.is_some()
            && self.format.profile.is_h264()
        {
            tracing::warn!(hr = ?error.code(), "硬解失败，从关键帧改用系统软解");
            *self = Self::create(self.format, Mode::Software)?;
            if !chunk.meta.key {
                self.waiting_for_key = true;
                return Ok(false);
            }
            return self.decode_frame(chunk, frame);
        }
        result
    }

    fn current_output(&mut self, chunk: &VideoChunk) -> Result<IMFSample> {
        let mut sample = self.output();
        if sample
            .as_ref()
            .is_err_and(|e| e.code() == MF_E_TRANSFORM_STREAM_CHANGE)
        {
            self.layout = Layout::select(&self.transform)?;
            sample = self.output();
        }
        let sample = sample?;
        // AV1 扩展偶尔要等下一次输入才交付上一帧。此时如果新帧也已就绪，
        // 直接显示新帧，避免之后一直慢一帧。仅交付一帧的设备仍正常显示。
        if self.format.profile == Profile::Av1
            && unsafe { sample.GetSampleTime() }
                .is_ok_and(|time| time < chunk.meta.timestamp as i64 * 10)
        {
            return match self.output() {
                Err(e) if e.code() == MF_E_TRANSFORM_NEED_MORE_INPUT => Ok(sample),
                newer => newer,
            };
        }
        Ok(sample)
    }

    fn decode_frame(&mut self, chunk: &VideoChunk, frame: &mut Frame) -> Result<bool> {
        self.input(chunk)?;
        let sample = match self.current_output(chunk) {
            Err(e) if e.code() == MF_E_TRANSFORM_NEED_MORE_INPUT => {
                // 低延迟码流没有 B 帧，允许短时预缓冲。持续不出帧时通知发送端换回兼容格式。
                if !self.format.profile.is_h264() {
                    self.pending += 1;
                    if self.pending >= 8 {
                        return Err(e);
                    }
                }
                return Ok(false);
            }
            sample => sample?,
        };
        self.pending = 0;
        let crop = Crop::new(self.format, chunk.meta);
        if let Some(shared) = &mut self.shared {
            match shared.copy(&sample, &crop) {
                Ok(surface) => {
                    frame.surface = Some(surface);
                    return Ok(true);
                }
                Err(error) => {
                    // 有的设备能创建硬解器，但输出的是系统内存。直接读取本帧，保留后续预测帧。
                    tracing::debug!(hr = ?error.code(), profile = ?self.format.profile, "解码画面无法共享，改用像素上传");
                    self.shared = None;
                }
            }
        }
        self.read_pixels(&sample, crop, &mut frame.pixels)?;
        Ok(true)
    }

    fn read_pixels(&self, sample: &IMFSample, crop: Crop, buffer: &mut Vec<u8>) -> Result<()> {
        unsafe {
            let bytes = sample.ConvertToContiguousBuffer()?;
            if let Ok(surface) = bytes.cast::<IMF2DBuffer2>() {
                return self.layout.read_surface(&surface, buffer, crop);
            }
            let mut ptr = ptr::null_mut();
            let mut len = 0;
            bytes.Lock(&mut ptr, None, Some(&mut len))?;
            let slice = std::slice::from_raw_parts(ptr, len as usize);
            let result = self.layout.copy(slice, buffer, crop);
            bytes.Unlock()?;
            result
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
