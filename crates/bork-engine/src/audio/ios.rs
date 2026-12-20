//! iOS 的 AVAudioSession 由 Swift 配置和激活。maudio 的 ContextBuilder 未暴露这三个选项，
//! 仅在这里使用同一版本的原生绑定，防止重开设备时覆盖语音路由或关闭宿主的新会话。
use super::callback::{self, Callback, Capture, Gates, ProcessorPort};
use super::{AudioSettings, DeviceList};
use bork_media::{FRAME_SAMPLES, SAMPLE_RATE};
use maudio::maudio_sys::ffi as sys;
use std::{ffi::c_void, mem::MaybeUninit, slice, sync::Arc};

pub fn enumerate() -> Result<DeviceList, String> {
    // 路由由系统选择，枚举不应修改 AVAudioSession。
    Ok(DeviceList::default())
}

struct Callbacks {
    output: Callback,
    input: Option<Capture>,
}

unsafe extern "C" fn transfer(
    device: *mut sys::ma_device,
    output: *mut c_void,
    input: *const c_void,
    frames: u32,
) {
    // 同一台设备串行回调。录音为单声道 f32，播放为交错双声道 f32，缓冲区仅在回调期间有效。
    let cb = unsafe { &mut *(*device).pUserData.cast::<Callbacks>() };
    if let Some(capture) = &mut cb.input
        && !input.is_null()
    {
        capture.transfer(unsafe { slice::from_raw_parts(input.cast(), frames as usize) });
    }
    if !output.is_null() {
        cb.output.transfer(unsafe {
            slice::from_raw_parts_mut(output.cast::<[f32; 2]>(), frames as usize)
        });
    }
}

pub(super) struct Running {
    device: *mut MaybeUninit<sys::ma_device>,
    callbacks: *mut Callbacks,
    capture: bool,
    pub port: ProcessorPort,
    pub devices: DeviceList,
}

impl Running {
    pub fn open(settings: &AudioSettings, gates: Arc<Gates>) -> Result<Self, String> {
        // iOS 用同一个 RemoteIO 对齐录放。麦克风不可用时只打开输出。
        if settings.allow_capture
            && settings.input.is_empty()
            && let Ok(run) = Self::start(gates.clone(), true)
        {
            return Ok(run);
        }
        Self::start(gates, false)
    }

    fn start(gates: Arc<Gates>, capture: bool) -> Result<Self, String> {
        let (output, input, port) = callback::pair(gates);
        let input = capture.then_some(input);
        let callbacks = Box::into_raw(Box::new(Callbacks { output, input }));
        let mut context = unsafe { sys::ma_context_config_init() };
        context.coreaudio.sessionCategory =
            sys::ma_ios_session_category_ma_ios_session_category_none;
        context.coreaudio.noAudioSessionActivate = 1;
        context.coreaudio.noAudioSessionDeactivate = 1;
        let kind = if capture {
            sys::ma_device_type_ma_device_type_duplex
        } else {
            sys::ma_device_type_ma_device_type_playback
        };
        let mut config = unsafe { sys::ma_device_config_init(kind) };
        config.sampleRate = SAMPLE_RATE as u32;
        config.periodSizeInFrames = FRAME_SAMPLES as u32;
        config.noFixedSizedCallback = 1; // 交给 Bork 按实际回调长度拼帧。
        config.playback.format = sys::ma_format_ma_format_f32;
        config.playback.channels = 2;
        config.capture.format = sys::ma_format_ma_format_f32;
        config.capture.channels = 1;
        config.dataCallback = Some(transfer);
        config.pUserData = callbacks.cast();

        // miniaudio 在设备内部保存指针。设备与回调状态必须从初始化到销毁都在同一地址。
        let device = Box::into_raw(Box::<sys::ma_device>::new_uninit());
        let backend = sys::ma_backend_ma_backend_coreaudio;
        let result =
            unsafe { sys::ma_device_init_ex(&backend, 1, &context, &config, device.cast()) };
        if result != sys::ma_result_MA_SUCCESS {
            unsafe {
                drop(Box::from_raw(device));
                drop(Box::from_raw(callbacks));
            }
            return Err(format!("CoreAudio init {result}"));
        }
        let run = Self {
            device,
            callbacks,
            capture,
            port,
            devices: DeviceList::default(),
        };
        let result = unsafe { sys::ma_device_start(device.cast()) };
        if result != sys::ma_result_MA_SUCCESS {
            return Err(format!("CoreAudio start {result}"));
        }
        Ok(run)
    }

    pub fn active(&self) -> bool {
        unsafe { sys::ma_device_is_started(self.device.cast()) != 0 }
    }

    pub fn capturing(&self) -> bool {
        self.capture
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        // uninit 等待设备停止回调，同时释放由 init_ex 创建的上下文。
        unsafe {
            sys::ma_device_uninit(self.device.cast());
            drop(Box::from_raw(self.device));
            drop(Box::from_raw(self.callbacks));
        }
    }
}
