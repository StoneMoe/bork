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
#[path = "device_test.rs"]
mod tests;
