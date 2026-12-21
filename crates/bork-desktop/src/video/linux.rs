//! 运行时按需加载 GStreamer。没有插件的单文件安装仍可直接使用 OpenH264。
//! 只使用 1.x 的公开函数，Rust 不依赖 GStreamer 对象内部布局。
use super::Crop;
use bork_engine::{Profile, VideoChunk, VideoFormat};
use libloading::Library;
use std::{
    ffi::{CString, c_char, c_void},
    ptr,
    sync::OnceLock,
};

type Ptr = *mut c_void;

macro_rules! gst_api {
    ($($name:ident($($arg:ty),*) $(-> $ret:ty)?;)+) => {
        struct Api {
            _library: Library,
            $($name: unsafe extern "C" fn($($arg),*) $(-> $ret)?,)+
        }

        impl Api {
            fn load() -> Option<Self> {
                // libgstapp 依赖 libgstreamer，句柄可解析两者的符号。进程内只初始化一次。
                unsafe {
                    let lib = Library::new("libgstapp-1.0.so.0").ok()?;
                    let api = Self {
                        $($name: *lib.get(concat!(stringify!($name), "\0").as_bytes()).ok()?,)+
                        _library: lib,
                    };
                    ((api.gst_init_check)(ptr::null_mut(), ptr::null_mut(), ptr::null_mut()) != 0)
                        .then_some(api)
                }
            }
        }
    }
}

gst_api! {
    gst_init_check(Ptr, Ptr, Ptr) -> i32;
    gst_parse_launch_full(*const c_char, Ptr, i32, Ptr) -> Ptr;
    gst_bin_get_by_name(Ptr, *const c_char) -> Ptr;
    gst_element_set_state(Ptr, i32) -> i32;
    gst_object_unref(Ptr);
    gst_buffer_new_allocate(Ptr, usize, Ptr) -> Ptr;
    gst_buffer_fill(Ptr, usize, *const u8, usize) -> usize;
    gst_app_src_push_buffer(Ptr, Ptr) -> i32;
    gst_app_sink_try_pull_sample(Ptr, u64) -> Ptr;
    gst_sample_get_buffer(Ptr) -> Ptr;
    gst_buffer_get_size(Ptr) -> usize;
    gst_buffer_extract(Ptr, usize, *mut u8, usize) -> usize;
    gst_mini_object_unref(Ptr);
}

static API: OnceLock<Option<Api>> = OnceLock::new();

pub(super) struct Hardware {
    gst: &'static Api,
    pipeline: Ptr,
    input: Ptr,
    output: Ptr,
    format: VideoFormat,
    scratch: Vec<u8>,
}

impl Hardware {
    pub(super) fn codecs(format: VideoFormat) -> (bool, bool) {
        if API.get_or_init(Api::load).is_none() {
            tracing::debug!("GStreamer 不可用，仅通告 H.264");
            return (false, false);
        }
        let available = |profile| {
            let supported = Self::pipeline(VideoFormat { profile, ..format }).is_some();
            if !supported {
                tracing::debug!(?profile, "未能启动匹配的 GStreamer 硬件解码器");
            }
            supported
        };
        (available(Profile::Hevc), available(Profile::Av1))
    }

    pub(super) fn open(format: VideoFormat, _key: &VideoChunk) -> Option<Self> {
        Self::pipeline(format)
    }

    fn pipeline(format: VideoFormat) -> Option<Self> {
        let gst = API.get_or_init(Api::load).as_ref()?;
        let (stream, names): (_, &[&str]) = match format.profile {
            Profile::Baseline | Profile::Main => (
                "video/x-h264,stream-format=byte-stream,alignment=au ! h264parse",
                &["vah264dec", "nvh264dec max-display-delay=0", "vaapih264dec"],
            ),
            Profile::Hevc => (
                "video/x-h265,stream-format=byte-stream,alignment=au ! h265parse",
                &["vah265dec", "nvh265dec max-display-delay=0", "vaapih265dec"],
            ),
            Profile::Av1 => (
                "video/x-av1,stream-format=obu-stream,alignment=tu ! av1parse",
                &["vaav1dec", "nvav1dec max-display-delay=0"],
            ),
        };
        names
            .iter()
            .find_map(|name| Self::start(gst, format, stream, name))
    }

    fn start(gst: &'static Api, format: VideoFormat, stream: &str, name: &str) -> Option<Self> {
        // 不让自动选择器装入其他软件解码器。固定尺寸和格式，拒绝与共享声明不符的输出。
        let description = CString::new(format!(
            "appsrc name=src is-live=true format=time do-timestamp=true \
             caps={stream} ! {name} ! \
             video/x-raw,format=NV12,width={},height={} ! \
             appsink name=sink sync=false max-buffers=1 enable-last-sample=false",
            format.width, format.height
        ))
        .ok()?;
        unsafe {
            // GST_PARSE_FLAG_FATAL_ERRORS 禁止保留缺少解码器的残缺管道。
            let pipeline = (gst.gst_parse_launch_full)(
                description.as_ptr(),
                ptr::null_mut(),
                1,
                ptr::null_mut(),
            );
            if pipeline.is_null() {
                return None;
            }
            let hw = Self {
                gst,
                pipeline,
                input: (gst.gst_bin_get_by_name)(pipeline, c"src".as_ptr()),
                output: (gst.gst_bin_get_by_name)(pipeline, c"sink".as_ptr()),
                format,
                scratch: Vec::new(),
            };
            if hw.input.is_null()
                || hw.output.is_null()
                || (gst.gst_element_set_state)(pipeline, 4) == 0
            {
                return None;
            }
            tracing::debug!(name, "启动 GStreamer 硬件解码");
            Some(hw)
        }
    }

    pub(super) fn decode(&mut self, chunk: &VideoChunk, pixels: &mut Vec<u8>) -> Result<bool, ()> {
        let gst = self.gst;
        unsafe {
            let n = chunk.data.len();
            let buf = (gst.gst_buffer_new_allocate)(ptr::null_mut(), n, ptr::null_mut());
            if buf.is_null() {
                return Err(());
            }
            if (gst.gst_buffer_fill)(buf, 0, chunk.data.as_ptr(), n) != n {
                (gst.gst_mini_object_unref)(buf);
                return Err(());
            }
            // push 接管输入。共享没有 B 帧，要求一进一出，避免跨帧套用窗口裁切尺寸。
            if (gst.gst_app_src_push_buffer)(self.input, buf) != 0 {
                return Err(());
            }
            let timeout = if chunk.meta.key {
                120_000_000
            } else {
                50_000_000
            };
            let sample = (gst.gst_app_sink_try_pull_sample)(self.output, timeout);
            if sample.is_null() {
                return Err(());
            }
            let buf = (gst.gst_sample_get_buffer)(sample);
            let result = self.copy(buf, Crop::new(self.format, chunk.meta), pixels);
            (gst.gst_mini_object_unref)(sample);
            result
        }
    }

    fn copy(&mut self, buf: Ptr, crop: Crop, pixels: &mut Vec<u8>) -> Result<bool, ()> {
        // appsink 未请求 GstVideoMeta，按标准系统内存 NV12 布局读取，行距对齐到 4 字节。
        let stride = usize::from(self.format.width).next_multiple_of(4);
        let rows = usize::from(self.format.height);
        let len = stride * rows * 3 / 2;
        if buf.is_null() || unsafe { (self.gst.gst_buffer_get_size)(buf) } != len {
            return Err(());
        }
        let direct = stride == crop.width && rows == crop.height;
        let dst = if direct {
            &mut *pixels
        } else {
            &mut self.scratch
        };
        dst.resize(len, 0);
        if unsafe { (self.gst.gst_buffer_extract)(buf, 0, dst.as_mut_ptr(), len) } != len {
            return Err(());
        }
        if !direct {
            pixels.clear();
            pixels.reserve(crop.width * crop.height * 3 / 2);
            for (top, height) in [
                (crop.top, crop.height),
                (rows + crop.top / 2, crop.height / 2),
            ] {
                for line in self.scratch.chunks_exact(stride).skip(top).take(height) {
                    pixels.extend_from_slice(&line[crop.left..crop.left + crop.width]);
                }
            }
        }
        Ok(true)
    }
}

impl Drop for Hardware {
    fn drop(&mut self) {
        unsafe {
            (self.gst.gst_element_set_state)(self.pipeline, 1); // GST_STATE_NULL
            for object in [self.input, self.output, self.pipeline] {
                if !object.is_null() {
                    (self.gst.gst_object_unref)(object);
                }
            }
        }
    }
}
