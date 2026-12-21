#[cfg(all(windows, test))]
mod capture_test;
#[cfg(all(windows, any(test, feature = "screenshots")))]
pub(crate) mod fixture;
mod gpu;
#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "macos")]
mod macos;
mod player;
pub use player::Player;
#[cfg(not(windows))]
mod portable;
#[cfg(not(windows))]
use portable::Decoder;
#[cfg(windows)]
mod windows;
#[cfg(windows)]
use windows::Decoder;

#[derive(Default)]
struct Frame {
    surface: Option<std::sync::Arc<gpu::Surface>>, // 有共享纹理时无需上传像素。
    pixels: Vec<u8>,
}

struct Crop {
    left: usize,
    top: usize,
    width: usize,
    height: usize,
}

impl Crop {
    fn new(format: bork_engine::VideoFormat, meta: bork_engine::VideoMeta) -> Self {
        // 发送端将有效画面居中，左上角对齐到偶数像素。解码器的行尾和底部填充不参与定位。
        let offset = |border: u16| usize::from(border / 2) & !1;
        Self {
            left: offset(format.width - meta.width),
            top: offset(format.height - meta.height),
            width: meta.width.into(),
            height: meta.height.into(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bork_engine::{Profile, VideoChunk, VideoFormat, VideoMeta};
    use std::time::Instant;

    pub(super) fn graphics() -> (eframe::wgpu::Device, eframe::wgpu::Queue) {
        use eframe::wgpu;
        let instance =
            wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle_from_env());
        let adapter = pollster::block_on(instance.request_adapter(&Default::default())).unwrap();
        eprintln!(
            "GPU {:?} {}",
            adapter.get_info().backend,
            adapter.get_info().name
        );
        let desc = wgpu::DeviceDescriptor {
            required_features: if adapter.get_info().backend == wgpu::Backend::Dx12 {
                adapter.features() & wgpu::Features::TEXTURE_FORMAT_NV12
            } else {
                wgpu::Features::empty()
            },
            required_limits: wgpu::Limits::downlevel_webgl2_defaults()
                .using_resolution(adapter.limits()),
            ..Default::default()
        };
        pollster::block_on(adapter.request_device(&desc)).unwrap()
    }

    #[test]
    #[ignore = "使用 BORK_AVC_FIXTURE 指向 1080p30 Annex-B 测试源，访问单元以 AUD 分隔"]
    fn decode_annex_b() {
        let format = VideoFormat {
            profile: Profile::Baseline,
            width: 1920,
            height: 1080,
        };
        decode_fixture(Decoder::open(format, None).unwrap());
        #[cfg(windows)]
        decode_fixture(Decoder::create(format, windows::Mode::Software).unwrap());
    }

    fn decode_fixture(mut decoder: Decoder) {
        use eframe::wgpu;
        let (device, queue) = graphics();
        let target = gpu::TestTarget::new(&device, &queue, 1920, 1080);
        let file = std::fs::read(std::env::var_os("BORK_AVC_FIXTURE").unwrap()).unwrap();
        let mut indexes: Vec<_> = file
            .windows(5)
            .enumerate()
            .filter(|(_, header)| *header == [0, 0, 0, 1, 9])
            .map(|(i, _)| i)
            .collect();
        indexes.push(file.len());
        let mut frame = Frame::default();
        let start = Instant::now();
        let mut count = 0;
        for (i, w) in indexes.windows(2).enumerate() {
            let packet = VideoChunk {
                meta: VideoMeta {
                    key: i % 30 == 0,
                    timestamp: i as u64 * 33333,
                    duration: 33333,
                    width: 1920,
                    height: 1080,
                },
                data: file[w[0]..w[1]].to_vec().into(),
            };
            if decoder.decode(&packet, &mut frame).unwrap() {
                assert_eq!(frame.pixels.len(), 1920 * 1080 * 3 / 2);
                target.render(&device, &frame.pixels);
                count += 1;
            }
        }
        device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
        eprintln!(
            "{} 个输入，{count} 帧 NV12，耗时 {:?}",
            indexes.len() - 1,
            start.elapsed()
        );
        assert!(count >= 58);
        let pixels = frame.pixels;
        assert!(pixels.iter().any(|v| *v > 200) && pixels.iter().any(|v| *v < 50));
    }
}
