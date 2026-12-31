use super::*;
use crate::video::tests::graphics;

// 离屏验证复用应用的着色器和绘制命令。正式界面直接使用 egui 的颜色附件。
pub struct TestTarget {
    pub output: Target,
    upload: std::cell::OnceCell<Surface>,
    rgb: TextureView,
}

impl TestTarget {
    pub fn new(device: &Device, queue: &Queue, w: u32, h: u32) -> Self {
        let format = TextureFormat::Rgba8Unorm;
        let output = Target {
            device: device.clone(),
            queue: queue.clone(),
            format,
        };
        let rgb = device
            .create_texture(&TextureDescriptor {
                label: Some("Bork test video"),
                size: Extent3d {
                    width: w,
                    height: h,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: TextureDimension::D2,
                format,
                usage: TextureUsages::RENDER_ATTACHMENT | TextureUsages::COPY_SRC,
                view_formats: &[],
            })
            .create_view(&Default::default());
        Self {
            output,
            upload: Default::default(),
            rgb,
        }
    }

    pub fn render(&self, device: &Device, nv12: &[u8]) {
        let size = self.rgb.texture().size();
        let surface = self
            .upload
            .get_or_init(|| Surface::new(&self.output, size.width, size.height));
        surface.update(nv12);
        self.draw(device, surface);
    }

    pub fn draw(&self, device: &Device, surface: &Surface) {
        let (w, h) = surface.size();
        surface.viewport(egui::vec2(w as f32, h as f32), 0.0);
        let mut encoder = device.create_command_encoder(&Default::default());
        {
            let mut pass = encoder.begin_render_pass(&RenderPassDescriptor {
                label: Some("Bork BT.709"),
                color_attachments: &[Some(RenderPassColorAttachment {
                    view: &self.rgb,
                    resolve_target: None,
                    depth_slice: None,
                    ops: Operations {
                        load: LoadOp::Clear(Color::BLACK),
                        store: StoreOp::Store,
                    },
                })],
                ..Default::default()
            });
            surface.render(&mut pass);
        }
        surface.queue.submit([encoder.finish()]);
    }

    pub fn read(&self, device: &Device) -> Vec<u8> {
        let size = self.rgb.texture().size();
        let read = device.create_buffer(&BufferDescriptor {
            label: None,
            size: u64::from(size.width * size.height * 4),
            usage: BufferUsages::MAP_READ | BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let mut cmd = device.create_command_encoder(&Default::default());
        cmd.copy_texture_to_buffer(
            self.rgb.texture().as_image_copy(),
            TexelCopyBufferInfo {
                buffer: &read,
                layout: TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(size.width * 4),
                    rows_per_image: None,
                },
            },
            size,
        );
        self.output.queue.submit([cmd.finish()]);
        let (tx, rx) = std::sync::mpsc::channel();
        read.slice(..)
            .map_async(MapMode::Read, move |done| tx.send(done).unwrap());
        device.poll(PollType::wait_indefinitely()).unwrap();
        rx.recv().unwrap().unwrap();
        read.slice(..).get_mapped_range().unwrap().to_vec()
    }
}

#[test]
#[ignore = "需要 wgpu 适配器，读取实际的着色器输出"]
fn nv12_orientation_and_levels() {
    let (device, queue) = graphics();
    // BT.709 有限范围，上方黑白，下方红蓝。行宽使 RGBA 回读对齐到 256 字节。
    let mut nv12 = Vec::new();
    // 将四块色卡排成两行。每个 UV 样本覆盖 2×2 个 Y 样本。
    for row in [[16, 235], [63, 32]] {
        for _ in 0..4 {
            for y in row {
                nv12.extend(std::iter::repeat_n(y, 32));
            }
        }
    }
    for pair in [
        [128, 128],
        [128, 128],
        [128, 128],
        [128, 128],
        [102, 240],
        [240, 118],
        [102, 240],
        [240, 118],
    ] {
        for _ in 0..16 {
            nv12.extend_from_slice(&pair);
        }
    }
    let target = TestTarget::new(&device, &queue, 64, 8);
    target.render(&device, &nv12);
    let data = target.read(&device);
    for (x, y, expected) in [
        (16, 1, [0, 0, 0]),
        (48, 1, [255, 255, 255]),
        (16, 6, [255, 0, 0]),
        (48, 6, [0, 0, 255]),
    ] {
        let offset = y * 256 + x * 4;
        let rgb = &data[offset..offset + 3];
        assert!(
            rgb.iter().zip(expected).all(|(&a, b)| a.abs_diff(b) <= 3),
            "{offset} {rgb:?} {expected:?}"
        );
    }
}
