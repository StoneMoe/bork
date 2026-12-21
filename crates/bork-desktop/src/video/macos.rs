use super::Crop;
use bork_engine::{Profile, VideoChunk, VideoFormat};
use objc2_core_foundation::{
    CFBoolean, CFData, CFDictionary, CFNumber, CFRetained, CFString, Type,
};
use objc2_core_media::{
    CMBlockBuffer, CMFormatDescription, CMSampleBuffer, CMTime, CMVideoFormatDescriptionCreate,
    CMVideoFormatDescriptionCreateFromH264ParameterSets,
    CMVideoFormatDescriptionCreateFromHEVCParameterSets, CMVideoFormatDescriptionGetDimensions,
    kCMBlockBufferAssureMemoryNowFlag,
    kCMFormatDescriptionExtension_SampleDescriptionExtensionAtoms, kCMVideoCodecType_AV1,
    kCMVideoCodecType_HEVC,
};
use objc2_core_video::{
    CVPixelBuffer, CVPixelBufferGetBaseAddressOfPlane, CVPixelBufferGetBytesPerRowOfPlane,
    CVPixelBufferGetHeight, CVPixelBufferGetHeightOfPlane, CVPixelBufferGetPixelFormatType,
    CVPixelBufferGetPlaneCount, CVPixelBufferGetWidth, CVPixelBufferGetWidthOfPlane,
    CVPixelBufferLockBaseAddress, CVPixelBufferLockFlags, CVPixelBufferUnlockBaseAddress,
    kCVPixelBufferPixelFormatTypeKey, kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange as NV12,
};
use objc2_video_toolbox::{
    VTDecodeFrameFlags, VTDecodeInfoFlags, VTDecompressionOutputCallbackRecord,
    VTDecompressionSession, VTIsHardwareDecodeSupported,
    kVTVideoDecoderSpecification_RequireHardwareAcceleratedVideoDecoder as REQUIRE_HARDWARE,
};
use std::{
    ffi::c_void,
    ptr::{self, NonNull},
};

pub(super) struct Hardware {
    session: CFRetained<VTDecompressionSession>,
    description: CFRetained<CMFormatDescription>,
    format: VideoFormat,
    data: Vec<u8>,
}

impl Hardware {
    pub(super) fn codecs() -> (bool, bool) {
        unsafe {
            (
                VTIsHardwareDecodeSupported(kCMVideoCodecType_HEVC),
                VTIsHardwareDecodeSupported(kCMVideoCodecType_AV1),
            )
        }
    }

    pub(super) fn open(format: VideoFormat, key: &VideoChunk) -> Option<Self> {
        let description = match format.profile {
            Profile::Hevc => hevc_description(key)?,
            Profile::Av1 => av1_description(format, key)?,
            Profile::Baseline | Profile::Main => h264_description(key)?,
        };
        let size = unsafe { CMVideoFormatDescriptionGetDimensions(&description) };
        if !format.valid()
            || (size.width, size.height) != (format.width.into(), format.height.into())
        {
            return None;
        }
        let decoder =
            CFDictionary::from_slices(&[unsafe { REQUIRE_HARDWARE }], &[CFBoolean::new(true)]);
        let pixel_type = CFNumber::new_i32(NV12 as i32);
        let attributes = CFDictionary::from_slices(
            &[unsafe { kCVPixelBufferPixelFormatTypeKey }],
            &[&*pixel_type],
        );
        let callback = VTDecompressionOutputCallbackRecord {
            decompressionOutputCallback: Some(output),
            decompressionOutputRefCon: ptr::null_mut(),
        };
        let mut raw = ptr::null_mut();
        // 会话复制回调记录。每次解码单独提供输出位置，不持有 Rust 对象地址。
        let session = unsafe {
            let status = VTDecompressionSession::create(
                None,
                &description,
                Some(decoder.as_opaque()),
                Some(attributes.as_opaque()),
                &callback,
                NonNull::from(&mut raw),
            );
            created(status, raw)?
        };
        tracing::info!(
            width = format.width,
            height = format.height,
            "使用 VideoToolbox 硬件解码"
        );
        Some(Self {
            session,
            description,
            format,
            data: Vec::new(),
        })
    }

    pub(super) fn decode(&mut self, chunk: &VideoChunk, pixels: &mut Vec<u8>) -> Result<bool, ()> {
        let meta = chunk.meta;
        let visible = VideoFormat {
            width: meta.width,
            height: meta.height,
            ..self.format
        };
        if !visible.valid() || meta.width > self.format.width || meta.height > self.format.height {
            return Err(());
        }
        let data = sample_data(self.format.profile, chunk, &mut self.data);
        let sample = sample(&self.description, data).ok_or(())?;
        let mut frame: Output = None;
        // 不启用异步解码或帧重排，VideoToolbox 保证回调在本次调用返回前结束。
        let status = unsafe {
            self.session.decode_frame(
                &sample,
                VTDecodeFrameFlags::empty(),
                ptr::from_mut(&mut frame).cast(),
                ptr::null_mut(),
            )
        };
        if status != 0 {
            tracing::debug!(status, "VideoToolbox 解码失败");
            return Err(());
        }
        let frame = frame.ok_or(())?;
        let locked = LockedFrame::new(&frame, self.format).ok_or(())?;
        let crop = Crop::new(self.format, meta);
        let luma_len = crop.width * crop.height;
        pixels.resize(luma_len * 3 / 2, 0);
        let (y, uv) = pixels.split_at_mut(luma_len);
        locked.copy_plane(0, &crop, y)?;
        locked.copy_plane(1, &crop, uv)?;
        Ok(true)
    }
}

impl Drop for Hardware {
    fn drop(&mut self) {
        unsafe { self.session.invalidate() }
    }
}

type Output = Option<CFRetained<CVPixelBuffer>>;

unsafe extern "C-unwind" fn output(
    _: *mut c_void,
    slot: *mut c_void,
    status: i32,
    _: VTDecodeInfoFlags,
    image: *mut CVPixelBuffer,
    _: CMTime,
    _: CMTime,
) {
    if status == 0
        && let Some(image) = NonNull::new(image)
    {
        // 一个样本对应一个输出位置。回调只借用像素缓存，保留引用供返回后读取。
        unsafe { *slot.cast::<Output>() = Some(CFRetained::retain(image)) };
    }
}

fn units(chunk: &VideoChunk) -> impl Iterator<Item = &[u8]> {
    openh264::nal_units(&chunk.data).filter_map(|nal| {
        // nal_units 保留 00 00 01。四字节起始码多出的零在前一段末尾。
        let mut unit = nal.strip_prefix(&[0, 0, 1])?;
        while let Some(shorter) = unit.strip_suffix(&[0]) {
            unit = shorter;
        }
        (!unit.is_empty()).then_some(unit)
    })
}

// 仅接收 Core Foundation Create 系列函数返回的自有引用。
unsafe fn created<T: Type>(status: i32, raw: *mut T) -> Option<CFRetained<T>> {
    if status != 0 {
        tracing::debug!(status, "创建 macOS 视频对象失败");
        return None;
    }
    Some(unsafe { CFRetained::from_raw(NonNull::new(raw)?) })
}

fn sample_data<'a>(profile: Profile, chunk: &'a VideoChunk, data: &'a mut Vec<u8>) -> &'a [u8] {
    if profile == Profile::Av1 {
        // 一个 sample 已是一帧，跳过 OBU 时间分隔符，保留各 OBU 自带的长度。
        return chunk.data.strip_prefix(&[0x12, 0]).unwrap_or(&chunk.data);
    }
    data.clear();
    // H.264 和 HEVC 共用 Annex B 起始码。参数集已交给 Core Media，帧内改用四字节大端长度。
    let parameter_set = |unit: &&[u8]| {
        if profile == Profile::Hevc {
            matches!(unit[0] >> 1 & 63, 32..=34)
        } else {
            matches!(unit[0] & 31, 7 | 8)
        }
    };
    for unit in units(chunk).filter(|u| !parameter_set(u)) {
        data.extend_from_slice(&(unit.len() as u32).to_be_bytes());
        data.extend_from_slice(unit);
    }
    data
}

fn h264_description(key: &VideoChunk) -> Option<CFRetained<CMFormatDescription>> {
    let sps = units(key).find(|nal| nal[0] & 31 == 7)?;
    let pps = units(key).find(|nal| nal[0] & 31 == 8)?;
    let pointers: [NonNull<u8>; 2] = [NonNull::from(sps).cast(), NonNull::from(pps).cast()];
    let lengths = [sps.len(), pps.len()];
    let mut raw = ptr::null();
    // 两个参数集均来自仍在借用的关键帧，Core Media 在调用期间读取它们。
    unsafe {
        let status = CMVideoFormatDescriptionCreateFromH264ParameterSets(
            None,
            2,
            NonNull::from(&pointers).cast(),
            NonNull::from(&lengths).cast(),
            4,
            NonNull::from(&mut raw),
        );
        created(status, raw.cast_mut())
    }
}

fn hevc_description(key: &VideoChunk) -> Option<CFRetained<CMFormatDescription>> {
    let parameter = |kind| units(key).find(|nal| nal[0] >> 1 & 63 == kind);
    let sets = [parameter(32)?, parameter(33)?, parameter(34)?];
    let pointers = sets.map(|nal| NonNull::from(nal).cast::<u8>());
    let lengths = sets.map(<[u8]>::len);
    let mut raw = ptr::null();
    unsafe {
        let status = CMVideoFormatDescriptionCreateFromHEVCParameterSets(
            None,
            sets.len(),
            NonNull::from(&pointers).cast(),
            NonNull::from(&lengths).cast(),
            4,
            None,
            NonNull::from(&mut raw),
        );
        created(status, raw.cast_mut())
    }
}

fn av1_description(
    format: VideoFormat,
    key: &VideoChunk,
) -> Option<CFRetained<CMFormatDescription>> {
    let record = CFData::from_bytes(&bork_engine::av1_config(&key.data)?);
    let atoms = CFDictionary::from_slices(&[&*CFString::from_str("av1C")], &[&*record]);
    let extensions = CFDictionary::from_slices(
        &[unsafe { kCMFormatDescriptionExtension_SampleDescriptionExtensionAtoms }],
        &[&*atoms],
    );
    let mut raw = ptr::null();
    unsafe {
        let status = CMVideoFormatDescriptionCreate(
            None,
            kCMVideoCodecType_AV1,
            format.width.into(),
            format.height.into(),
            Some(extensions.as_opaque()),
            NonNull::from(&mut raw),
        );
        created(status, raw.cast_mut())
    }
}

fn sample(format: &CMFormatDescription, data: &[u8]) -> Option<CFRetained<CMSampleBuffer>> {
    let size = data.len();
    if size == 0 {
        return None;
    }
    // 由 Core Media 持有压缩数据，避免解码器仍在使用样本时复用 Rust 缓冲区。
    let mut block = ptr::null_mut();
    unsafe {
        let status = CMBlockBuffer::create_with_memory_block(
            None,
            ptr::null_mut(),
            size,
            None,
            ptr::null(),
            0,
            size,
            kCMBlockBufferAssureMemoryNowFlag,
            NonNull::from(&mut block),
        );
        let block = created(status, block)?;
        if CMBlockBuffer::replace_data_bytes(NonNull::from(data).cast(), &block, 0, size) != 0 {
            return None;
        }
        let mut raw = ptr::null_mut();
        let status = CMSampleBuffer::create_ready(
            None,
            Some(&block),
            Some(format),
            1,
            0,
            ptr::null(),
            1,
            &size,
            NonNull::from(&mut raw),
        );
        created(status, raw)
    }
}

struct LockedFrame<'a>(&'a CVPixelBuffer);

impl<'a> LockedFrame<'a> {
    fn new(frame: &'a CVPixelBuffer, format: VideoFormat) -> Option<Self> {
        if CVPixelBufferGetPixelFormatType(frame) != NV12
            || CVPixelBufferGetPlaneCount(frame) != 2
            || CVPixelBufferGetWidth(frame) != usize::from(format.width)
            || CVPixelBufferGetHeight(frame) != usize::from(format.height)
        {
            return None;
        }
        let status =
            unsafe { CVPixelBufferLockBaseAddress(frame, CVPixelBufferLockFlags::ReadOnly) };
        (status == 0).then(|| Self(frame))
    }

    fn copy_plane(&self, plane: usize, crop: &Crop, dst: &mut [u8]) -> Result<(), ()> {
        let base = CVPixelBufferGetBaseAddressOfPlane(self.0, plane).cast::<u8>();
        let stride = CVPixelBufferGetBytesPerRowOfPlane(self.0, plane);
        // UV 平面每个采样占两个字节，行数减半。两个平面按字节计算的左边距相同。
        let top = crop.top >> plane;
        let end = crop.left + crop.width;
        if base.is_null()
            || end > stride
            || end > (CVPixelBufferGetWidthOfPlane(self.0, plane) << plane)
            || top + dst.len() / crop.width > CVPixelBufferGetHeightOfPlane(self.0, plane)
        {
            return Err(());
        }
        for (row, line) in dst.chunks_exact_mut(crop.width).enumerate() {
            // 只读锁覆盖整个复制过程，每一行只读取已校验的有效区域，跳过行尾填充。
            unsafe {
                let start = base.add((top + row) * stride + crop.left);
                ptr::copy_nonoverlapping(start, line.as_mut_ptr(), line.len());
            }
        }
        Ok(())
    }
}

impl Drop for LockedFrame<'_> {
    fn drop(&mut self) {
        unsafe { CVPixelBufferUnlockBaseAddress(self.0, CVPixelBufferLockFlags::ReadOnly) };
    }
}
