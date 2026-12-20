use super::callback::{self, Gates, ProcessorPort};
use super::{AudioSettings, DeviceList};
use bork_media::FRAME_SAMPLES;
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

enum Streams {
    Playback,
    Duplex,
    Separate,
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

    fn start(
        &self,
        settings: &AudioSettings,
        gates: Arc<Gates>,
        streams: Streams,
    ) -> MaResult<Running> {
        let input = self.inputs.iter().find(|(n, _)| *n == settings.input);
        let output = self.outputs.iter().find(|(n, _)| *n == settings.output);
        let (mut cb, port) = callback::pair(gates);
        let mut microphone = None;
        let mut device = if matches!(streams, Streams::Duplex) {
            let mut b = DeviceBuilder::duplex().new::<f32, f32>();
            b.context(&self.context)
                .capture_channels(1)
                .playback_channels(1)
                .sample_rate(SampleRate::Sr48000)
                .period_size_frames(FRAME_SAMPLES as u32);
            if let Some((_, id)) = input {
                b.capture_device_id(id);
            }
            if let Some((_, id)) = output {
                b.playback_device_id(id);
            }
            b.with_callback(move |_, out, mic| cb.transfer(out, mic))?
        } else {
            if matches!(streams, Streams::Separate) {
                microphone = Some(self.start_microphone(&mut cb, input.map(|(_, id)| id))?);
            }
            let mut b = DeviceBuilder::playback().f32();
            b.context(&self.context)
                .playback_channels(1)
                .sample_rate(SampleRate::Sr48000)
                .period_size_frames(FRAME_SAMPLES as u32);
            if let Some((_, id)) = output {
                b.playback_device_id(id);
            }
            b.with_callback(move |_, out| cb.transfer(out, &[]))?
        };
        device.device_start()?;
        Ok(Running {
            device,
            microphone,
            port,
            capture: !matches!(streams, Streams::Playback),
            devices: self.devices(),
        })
    }

    fn start_microphone(
        &self,
        cb: &mut callback::Callback,
        input: Option<&DeviceId>,
    ) -> MaResult<Device<f32>> {
        let mut b = DeviceBuilder::capture().f32();
        b.context(&self.context)
            .capture_channels(1)
            .sample_rate(SampleRate::Sr48000)
            .period_size_frames(FRAME_SAMPLES as u32);
        if let Some(id) = input {
            b.capture_device_id(id);
        }
        let mut record = cb.separate_capture();
        let mut device = b.with_callback(move |_, mic| record(mic))?;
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
    pub capture: bool,
    pub devices: DeviceList,
}

impl Running {
    pub fn open(settings: &AudioSettings, gates: Arc<Gates>) -> MaResult<Self> {
        let catalog = Catalog::load(native_context()?)?;
        // AAudio 回调帧数可变时，miniaudio 双工会按整个缓冲容量预取，
        // 把几十毫秒的语音挤进一次回调。录音环为空时还会跳过播放。
        let streams = if cfg!(target_os = "android") {
            Streams::Separate
        } else {
            Streams::Duplex
        };
        if settings.allow_capture
            && let Ok(duplex) = catalog.start(settings, gates.clone(), streams)
        {
            return Ok(duplex);
        }
        catalog.start(settings, gates, Streams::Playback)
    }

    pub fn active(&self) -> bool {
        self.device.is_started() && self.microphone.as_ref().is_none_or(DeviceOps::is_started)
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
        for streams in [Streams::Duplex, Streams::Playback, Streams::Separate] {
            let mut run = catalog
                .start(&AudioSettings::default(), Arc::default(), streams)
                .unwrap();
            let start = std::time::Instant::now();
            while run.port.recorded.is_empty() && start.elapsed().as_secs() < 2 {
                std::thread::park_timeout(std::time::Duration::from_millis(10));
            }
            assert!(run.active());
            assert!(run.port.recorded.pop().is_ok());
        }
    }
}
