use super::callback::{self, Gates, ProcessorPort};
use super::{AudioDevice, AudioSettings, DEVICE_TIMEOUT, DeviceList};
use bork_media::{FRAME_SAMPLES, SAMPLE_RATE};
use maudio::{
    MaResult, MaudioError,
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
use std::{
    sync::Arc,
    thread,
    time::{Duration, Instant},
};
use tokio::sync::oneshot;

struct Catalog {
    context: Context,
    inputs: Vec<AudioDevice>,
    outputs: Vec<AudioDevice>,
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
        let mut inputs: Vec<AudioDevice> = vec![];
        let mut outputs = vec![];
        context.enumerate_devices(|kind, info| {
            let list = if kind == DeviceType::Capture {
                &mut inputs
            } else {
                &mut outputs
            };
            let mut label = info.name().to_string();
            let mut n = 1;
            while list.iter().any(|device| device.name == label) {
                n += 1;
                label = format!("{} ({n})", info.name());
            }
            list.push(AudioDevice {
                name: label,
                id: Arc::new(info.id().into()),
            });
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
            inputs: self.inputs.clone(),
            outputs: self.outputs.clone(),
        }
    }

    fn start(&self, settings: &AudioSettings, gates: Arc<Gates>) -> Running {
        let (cb, capture, mut port) = callback::pair(gates.clone());
        // 双工设备可能等录音缓冲填满才交付播放。分开启动，录音失败也保留收听。
        let microphone = if settings.allow_capture {
            Endpoint::start(self.microphone(&settings.input, capture))
        } else {
            Endpoint::Off
        };
        let output = Endpoint::start(self.speaker(&settings.output, cb));
        port.last_play = Instant::now();
        let mut run = Running {
            output,
            microphone,
            port,
            devices: self.devices(),
            context: self.context.clone(),
            last_capture: Instant::now(),
        };
        run.maintain(settings, &gates);
        run
    }

    // 省略设备 ID 会启用系统默认设备。明确指定的设备缺失时不能切换到其他麦克风或扬声器。
    fn selected<'a>(
        devices: &[AudioDevice],
        choice: &'a AudioDevice,
    ) -> MaResult<Option<&'a DeviceId>> {
        if choice.is_empty() {
            return Ok(None);
        }
        let id = devices
            .iter()
            .find(|item| choice.matches(item))
            .and_then(|item| item.id.get())
            .ok_or_else(|| MaudioError::other("所选设备不可用"))?;
        Ok(Some(choice.id.get_or_init(|| id.clone())))
    }

    fn speaker(&self, choice: &AudioDevice, mut cb: callback::Callback) -> MaResult<Device<f32>> {
        // maudio 0.1.16 的 fixed_callback_size(true) 设置 noFixedSizedCallback。
        // 由 Bork 统一拼帧，避免设备库额外缓存半帧，也让静音在每次设备回调生效。
        let mut b = DeviceBuilder::playback().f32();
        b.context(&self.context)
            .playback_channels(2)
            .sample_rate(SampleRate::try_from(SAMPLE_RATE as u32)?)
            .fixed_callback_size(true)
            .period_size_frames(FRAME_SAMPLES as u32);
        if let Some(id) = Self::selected(&self.outputs, choice)? {
            b.playback_device_id(id);
        }
        let mut device = b.with_callback(move |_, out| cb.transfer(out.as_chunks_mut::<2>().0))?;
        device.device_start()?;
        Ok(device)
    }

    fn microphone(
        &self,
        choice: &AudioDevice,
        mut record: callback::Capture,
    ) -> MaResult<Device<f32>> {
        let mut b = DeviceBuilder::capture().f32();
        b.context(&self.context)
            .capture_channels(1)
            .sample_rate(SampleRate::try_from(SAMPLE_RATE as u32)?)
            .fixed_callback_size(true)
            .period_size_frames(FRAME_SAMPLES as u32);
        if let Some(id) = Self::selected(&self.inputs, choice)? {
            b.capture_device_id(id);
        }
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

struct Restored {
    device: Device<f32>,
    port: ProcessorPort,
    devices: DeviceList,
}

enum Endpoint {
    Off,
    Active(Device<f32>),
    Recovering(oneshot::Receiver<Restored>),
}

impl Endpoint {
    fn start(result: MaResult<Device<f32>>) -> Self {
        result.map_or(Self::Off, Self::Active)
    }

    fn active(&self) -> bool {
        matches!(self, Self::Active(device) if device.is_started())
    }

    fn poll(&mut self, devices: &mut DeviceList) -> Option<ProcessorPort> {
        let Self::Recovering(rx) = self else {
            return None;
        };
        let restored = rx.try_recv().ok()?;
        *self = Self::Active(restored.device);
        *devices = restored.devices;
        Some(restored.port)
    }

    fn retry(
        &mut self,
        context: &Context,
        gates: &Arc<Gates>,
        kind: DeviceType,
        choice: &AudioDevice,
    ) {
        if matches!(self, Self::Recovering(_)) {
            return;
        }
        let context = context.clone();
        let gates = gates.clone();
        let choice = choice.clone();
        let (tx, rx) = oneshot::channel();
        let worker = thread::current();
        // 枚举和启动驱动可能阻塞录音处理。离房或切换设备后接收端随旧会话释放。
        thread::spawn(move || {
            loop {
                thread::sleep(Duration::from_secs(2));
                if tx.is_closed() {
                    return;
                }
                let Ok(catalog) = Catalog::load(context.clone()) else {
                    continue;
                };
                // 用户可能在等待驱动枚举时离房或撤销录音权限。
                if tx.is_closed() {
                    return;
                }
                let (cb, capture, port) = callback::pair_for(gates.clone(), worker.clone());
                let result = match kind {
                    DeviceType::Capture => catalog.microphone(&choice, capture),
                    _ => catalog.speaker(&choice, cb),
                };
                if let Ok(device) = result {
                    let _ = tx.send(Restored {
                        device,
                        port,
                        devices: catalog.devices(),
                    });
                    worker.unpark();
                    return;
                }
            }
        });
        *self = Self::Recovering(rx);
    }
}

pub(super) struct Running {
    output: Endpoint,
    microphone: Endpoint,
    context: Context,
    last_capture: Instant,
    pub port: ProcessorPort,
    pub devices: DeviceList,
}

impl Running {
    pub fn open(settings: &AudioSettings, gates: Arc<Gates>) -> MaResult<Self> {
        Ok(Catalog::load(native_context()?)?.start(settings, gates))
    }

    pub fn active(&self) -> bool {
        self.output.active()
    }

    pub fn maintain(&mut self, settings: &AudioSettings, gates: &Arc<Gates>) {
        if settings.allow_capture {
            self.maintain_input(&settings.input, gates);
        }
        if let Some(port) = self.output.poll(&mut self.devices) {
            self.port.played = port.played;
            self.port.render = port.render;
            self.port.last_play = Instant::now();
        }
        // 部分驱动拔线后先停回调，设备状态仍显示已启动。
        if !self.active()
            || (self.port.played.is_empty() && self.port.last_play.elapsed() >= DEVICE_TIMEOUT)
        {
            self.output
                .retry(&self.context, gates, DeviceType::Playback, &settings.output);
        }
    }

    fn maintain_input(&mut self, choice: &AudioDevice, gates: &Arc<Gates>) {
        if let Some(port) = self.microphone.poll(&mut self.devices) {
            self.port.recorded = port.recorded;
            self.last_capture = Instant::now();
        }
        if gates.take_capture_activity() {
            self.last_capture = Instant::now();
        }
        if !self.capturing() || self.last_capture.elapsed() >= DEVICE_TIMEOUT {
            self.microphone
                .retry(&self.context, gates, DeviceType::Capture, choice);
        }
    }

    pub fn capturing(&self) -> bool {
        self.microphone.active()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn virtual_devices() -> Catalog {
        let ctx = ContextBuilder::new()
            .preferred_backends([Backend::Null])
            .build()
            .unwrap();
        Catalog::load(ctx).unwrap()
    }

    #[test]
    fn selecting_a_renumbered_device_changes_the_reconnect_target() {
        let device = |name: &str, id| AudioDevice {
            name: name.into(),
            id: Arc::new(DeviceId::custom_from_id(id).into()),
        };
        let mut choice = AudioDevice::from("USB");
        let original = [device("USB", 1), device("USB (2)", 2)];
        Catalog::selected(&original, &choice).unwrap();
        let mut reordered = [original[1].clone(), original[0].clone()];
        reordered[0].name = "USB".into();
        reordered[1].name = "USB (2)".into();
        assert!(Catalog::selected(&reordered[..1], &choice).is_err());
        assert!(choice.matches(&reordered[1]));
        assert_ne!(choice, reordered[0]);
        choice = reordered[0].clone();
        assert!(Catalog::selected(&original[..1], &choice).is_err());
        assert!(choice.matches(&original[1]));
        assert_eq!(yaml_serde::to_string(&choice).unwrap().trim(), "USB");
    }

    #[test]
    fn microphone_reconnects_muted_until_user_unmutes() {
        use super::super::processing::Worker;
        use tokio::sync::{mpsc, watch};

        let mut catalog = virtual_devices();
        let settings = AudioSettings {
            input: catalog.inputs.remove(0),
            ..Default::default()
        };
        let gates = Arc::new(Gates::default());
        let mut run = catalog.start(&settings, gates.clone());
        let (reports, status) = watch::channel(Default::default());
        let mut worker = Worker::new(
            Default::default(),
            gates.clone(),
            settings,
            mpsc::channel(1).0,
            reports,
        );
        worker.maintain(&mut run);
        assert!(!status.borrow().capture);
        assert!(status.borrow().playback);
        assert_eq!(gates.generation() & 1, 1);
        let deadline = Instant::now() + Duration::from_secs(4);
        while !run.capturing() && Instant::now() < deadline {
            thread::park_timeout(Duration::from_millis(20));
            worker.maintain(&mut run);
        }
        assert!(status.borrow().capture);
        assert!(status.borrow().error.is_none());
        assert_eq!(gates.generation() & 1, 1);
        assert!(run.port.recorded.is_empty());
        gates.set(false, false);
        while run.port.recorded.is_empty() && Instant::now() < deadline {
            thread::park_timeout(Duration::from_millis(10));
        }
        assert_eq!(
            run.port.recorded.pop().unwrap().generation,
            gates.generation()
        );
        let Endpoint::Active(device) = &mut run.microphone else {
            unreachable!()
        };
        device.device_stop().unwrap();
        worker.maintain(&mut run);
        assert_eq!(gates.generation() & 1, 1);
        assert!(!status.borrow().capture);
        assert!(status.borrow().playback);
    }

    #[test]
    fn selected_output_recovers_without_falling_back_or_restarting_capture() {
        let mut catalog = virtual_devices();
        // 仅从初次枚举中移除所选设备。默认设备仍可播放，下次枚举能再次找到原设备。
        let settings = AudioSettings {
            output: catalog.outputs.remove(0),
            ..Default::default()
        };
        let gates = Arc::new(Gates::default());
        gates.set(false, true);
        let mut run = catalog.start(&settings, gates.clone());
        assert!(!run.active());
        assert!(run.capturing());
        let deadline = Instant::now() + Duration::from_secs(4);
        while !run.active() && Instant::now() < deadline {
            while run.port.recorded.pop().is_ok() {}
            thread::park_timeout(Duration::from_millis(20));
            run.maintain(&settings, &gates);
        }
        assert!(run.active());
        assert!(run.capturing());
        assert!(gates.playback_muted());
        assert!(run.devices.outputs.contains(&settings.output));
        while run.port.played.is_empty() && Instant::now() < deadline {
            thread::park_timeout(Duration::from_millis(10));
        }
        assert!(run.port.played.pop().is_ok());

        let Endpoint::Active(device) = &mut run.output else {
            unreachable!()
        };
        device.device_stop().unwrap();
        run.maintain(&settings, &gates);
        assert!(matches!(run.output, Endpoint::Recovering(_)));
        assert!(run.capturing());
    }

    #[test]
    fn opens_and_switches_native_device_modes_without_recording() {
        let catalog = virtual_devices();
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
            let mut run = catalog.start(&settings, Arc::default());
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
