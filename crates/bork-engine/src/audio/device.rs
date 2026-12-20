use super::callback::{self, Gates, ProcessorPort};
use super::{AudioSettings, DeviceList};
use bork_media::{FRAME_SAMPLES, SAMPLE_RATE};
use maudio::{
    MaResult,
    audio::sample_rate::SampleRate,
    backend::Backend,
    context::{Context, ContextBuilder, ContextOps, EnumerateControl},
    device::{
        Device, DeviceOps,
        device_builder::{DeviceBuilder, DeviceBuilderOps},
        device_id::DeviceId,
        device_type::DeviceType,
    },
};
use std::sync::Arc;

struct Catalog {
    context: Context,
    inputs: Vec<(String, DeviceId)>,
    outputs: Vec<(String, DeviceId)>,
}

fn native_context() -> MaResult<Context> {
    #[cfg(windows)]
    let backends = [Backend::Wasapi, Backend::DSound, Backend::WinMm];
    #[cfg(target_vendor = "apple")]
    let backends = [Backend::CoreAudio];
    #[cfg(target_os = "linux")]
    let backends = [Backend::PulseAudio, Backend::Alsa, Backend::Jack];
    #[cfg(target_os = "android")]
    let backends = [Backend::Aaudio, Backend::Opensl];
    ContextBuilder::new().preferred_backends(backends).build()
}

impl Catalog {
    fn load(context: Context) -> MaResult<Self> {
        let mut inputs = vec![];
        let mut outputs = vec![];
        context.enumerate_devices(|kind, info| {
            let list = if kind == DeviceType::Capture {
                &mut inputs
            } else {
                &mut outputs
            };
            let mut label = info.name().to_string();
            let mut n = 1;
            while list.iter().any(|(name, _)| name == &label) {
                n += 1;
                label = format!("{} ({n})", info.name());
            }
            list.push((label, info.id()));
            EnumerateControl::Continue
        })?;
        Ok(Self {
            context,
            inputs,
            outputs,
        })
    }

    fn devices(&self) -> DeviceList {
        DeviceList {
            inputs: self.inputs.iter().map(|(s, _)| s.clone()).collect(),
            outputs: self.outputs.iter().map(|(s, _)| s.clone()).collect(),
        }
    }

    fn start(&self, settings: &AudioSettings, gates: Arc<Gates>) -> MaResult<Running> {
        let (mut cb, capture, port) = callback::pair(gates);
        // 双工设备可能等录音缓冲填满才交付播放。分开启动，录音失败也保留收听。
        let microphone = self.microphone(settings, capture);
        // maudio 0.1.16 的 fixed_callback_size(true) 设置 noFixedSizedCallback。
        // 由 Bork 统一拼帧，避免设备库额外缓存半帧，也让静音在每次设备回调生效。
        let mut b = DeviceBuilder::playback().f32();
        b.context(&self.context)
            .playback_channels(2)
            .sample_rate(SampleRate::try_from(SAMPLE_RATE as u32)?)
            .fixed_callback_size(true)
            .period_size_frames(FRAME_SAMPLES as u32);
        if let Some((_, id)) = self.outputs.iter().find(|(n, _)| *n == settings.output) {
            b.playback_device_id(id);
        }
        let mut device = b.with_callback(move |_, out| cb.transfer(out.as_chunks_mut::<2>().0))?;
        device.device_start()?;
        Ok(Running {
            device,
            microphone,
            port,
            devices: self.devices(),
        })
    }

    fn microphone(
        &self,
        settings: &AudioSettings,
        capture: callback::Capture,
    ) -> Option<Device<f32>> {
        if !settings.allow_capture {
            return None;
        }
        // 只有选择“跟随系统”才允许用默认输入，不能把别的麦克风送进房间。
        let input = if settings.input.is_empty() {
            None
        } else {
            Some(
                &self
                    .inputs
                    .iter()
                    .find(|(name, _)| name == &settings.input)?
                    .1,
            )
        };
        self.start_microphone(capture, input).ok()
    }

    fn start_microphone(
        &self,
        capture: callback::Capture,
        input: Option<&DeviceId>,
    ) -> MaResult<Device<f32>> {
        let mut b = DeviceBuilder::capture().f32();
        b.context(&self.context)
            .capture_channels(1)
            .sample_rate(SampleRate::try_from(SAMPLE_RATE as u32)?)
            .fixed_callback_size(true)
            .period_size_frames(FRAME_SAMPLES as u32);
        if let Some(id) = input {
            b.capture_device_id(id);
        }
        let mut record = capture;
        let mut device = b.with_callback(move |_, mic| record.transfer(mic))?;
        device.device_start()?;
        Ok(device)
    }
}

pub fn enumerate() -> Result<DeviceList, String> {
    native_context()
        .and_then(Catalog::load)
        .map(|c| c.devices())
        .map_err(|e| e.to_string())
}

pub(super) struct Running {
    device: Device<f32>,
    microphone: Option<Device<f32>>,
    pub port: ProcessorPort,
    pub devices: DeviceList,
}

impl Running {
    pub fn open(settings: &AudioSettings, gates: Arc<Gates>) -> MaResult<Self> {
        Catalog::load(native_context()?)?.start(settings, gates)
    }

    pub fn active(&self) -> bool {
        self.device.is_started()
    }

    pub fn capturing(&self) -> bool {
        self.microphone.as_ref().is_some_and(DeviceOps::is_started)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn opens_and_switches_native_device_modes_without_recording() {
        let ctx = ContextBuilder::new()
            .preferred_backends([Backend::Null])
            .build()
            .unwrap();
        let catalog = Catalog::load(ctx).unwrap();
        for (allow_capture, input, expected) in [
            (true, "", true),
            (false, "", false),
            (true, "missing", false),
        ] {
            let settings = AudioSettings {
                allow_capture,
                input: input.into(),
                ..Default::default()
            };
            let mut run = catalog.start(&settings, Arc::default()).unwrap();
            assert_eq!(run.capturing(), expected);
            let start = std::time::Instant::now();
            while run.port.played.is_empty() && start.elapsed().as_secs() < 2 {
                std::thread::park_timeout(std::time::Duration::from_millis(10));
            }
            assert!(run.active());
            assert!(run.port.played.pop().is_ok());
        }
    }
}
