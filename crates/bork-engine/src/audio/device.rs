use super::callback::{self, Gates, ProcessorPort};
use super::{AudioSettings, DeviceList};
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

    fn start(
        &self,
        settings: &AudioSettings,
        gates: Arc<Gates>,
        capture: bool,
    ) -> MaResult<Running> {
        let input = self.inputs.iter().find(|(n, _)| *n == settings.input);
        let output = self.outputs.iter().find(|(n, _)| *n == settings.output);
        let (mut cb, port) = callback::pair(gates);
        let mut device = if capture {
            let mut b = DeviceBuilder::duplex().new::<f32, f32>();
            b.context(&self.context)
                .capture_channels(1)
                .playback_channels(1)
                .sample_rate(SampleRate::Sr48000)
                .period_size_frames(480);
            if let Some((_, id)) = input {
                b.capture_device_id(id);
            }
            if let Some((_, id)) = output {
                b.playback_device_id(id);
            }
            b.with_callback(move |_, out, mic| cb.transfer(out, mic))?
        } else {
            let mut b = DeviceBuilder::playback().f32();
            b.context(&self.context)
                .playback_channels(1)
                .sample_rate(SampleRate::Sr48000)
                .period_size_frames(480);
            if let Some((_, id)) = output {
                b.playback_device_id(id);
            }
            b.with_callback(move |_, out| cb.transfer(out, &[]))?
        };
        device.device_start()?;
        Ok(Running {
            device,
            port,
            capture,
            devices: self.devices(),
        })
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
    pub port: ProcessorPort,
    pub capture: bool,
    pub devices: DeviceList,
}

impl Running {
    pub fn open(settings: &AudioSettings, gates: Arc<Gates>) -> MaResult<Self> {
        let catalog = Catalog::load(native_context()?)?;
        if settings.allow_capture
            && let Ok(duplex) = catalog.start(settings, gates.clone(), true)
        {
            return Ok(duplex);
        }
        catalog.start(settings, gates, false)
    }

    pub fn active(&self) -> bool {
        self.device.is_started()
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
        for capture in [true, false, true] {
            let mut run = catalog
                .start(&AudioSettings::default(), Arc::default(), capture)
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
