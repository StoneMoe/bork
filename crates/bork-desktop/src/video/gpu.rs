use eframe::{
    egui,
    egui_wgpu::{self, RenderState},
    wgpu::*,
};

fn plane(device: &Device, width: u32, height: u32, format: TextureFormat) -> Texture {
    device.create_texture(&TextureDescriptor {
        label: Some("Bork video"),
        size: Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: TextureDimension::D2,
        format,
        usage: TextureUsages::TEXTURE_BINDING | TextureUsages::COPY_DST,
        view_formats: &[],
    })
}

pub struct Surface {
    draw: Draw,
    queue: Queue,
    luma: Texture,
    chroma: Texture,
    view: Buffer,
    srgb: bool,
}

#[derive(Clone)]
struct Draw {
    pipeline: RenderPipeline,
    bindings: BindGroup,
}

impl Draw {
    fn render(&self, pass: &mut RenderPass<'_>) {
        pass.set_pipeline(&self.pipeline);
        pass.set_bind_group(0, &self.bindings, &[]);
        pass.draw(0..3, 0..1);
    }
}

impl egui_wgpu::CallbackTrait for Draw {
    fn paint(
        &self,
        _: egui::epaint::PaintCallbackInfo,
        pass: &mut RenderPass<'static>,
        _: &egui_wgpu::CallbackResources,
    ) {
        self.render(pass);
    }
}

impl Surface {
    pub fn new(render: &RenderState, w: u32, h: u32) -> Self {
        Self::create(&render.device, &render.queue, render.target_format, w, h)
    }

    fn create(device: &Device, queue: &Queue, target: TextureFormat, w: u32, h: u32) -> Self {
        let shader = device.create_shader_module(include_wgsl!("nv12.wgsl"));
        let pipeline = device.create_render_pipeline(&RenderPipelineDescriptor {
            label: Some("NV12 BT.709"),
            layout: None,
            vertex: VertexState {
                module: &shader,
                entry_point: Some("fullscreen"),
                compilation_options: Default::default(),
                buffers: &[],
            },
            primitive: Default::default(),
            depth_stencil: None,
            multisample: Default::default(),
            fragment: Some(FragmentState {
                module: &shader,
                entry_point: Some("convert"),
                compilation_options: Default::default(),
                targets: &[Some(ColorTargetState {
                    format: target,
                    blend: Some(BlendState::PREMULTIPLIED_ALPHA_BLENDING),
                    write_mask: ColorWrites::ALL,
                })],
            }),
            multiview_mask: None,
            cache: None,
        });
        let luma = plane(device, w, h, TextureFormat::R8Unorm);
        let chroma = plane(device, w / 2, h / 2, TextureFormat::Rg8Unorm);
        let sampler = device.create_sampler(&SamplerDescriptor {
            min_filter: FilterMode::Linear,
            mag_filter: FilterMode::Linear,
            ..Default::default()
        });
        let view = device.create_buffer(&BufferDescriptor {
            label: Some("Bork video viewport"),
            size: 16,
            usage: BufferUsages::UNIFORM | BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let bindings = device.create_bind_group(&BindGroupDescriptor {
            label: Some("NV12 planes"),
            layout: &pipeline.get_bind_group_layout(0),
            entries: &[
                BindGroupEntry {
                    binding: 0,
                    resource: BindingResource::TextureView(&luma.create_view(&Default::default())),
                },
                BindGroupEntry {
                    binding: 1,
                    resource: BindingResource::TextureView(
                        &chroma.create_view(&Default::default()),
                    ),
                },
                BindGroupEntry {
                    binding: 2,
                    resource: BindingResource::Sampler(&sampler),
                },
                BindGroupEntry {
                    binding: 3,
                    resource: view.as_entire_binding(),
                },
            ],
        });
        Self {
            draw: Draw { pipeline, bindings },
            queue: queue.clone(),
            luma,
            chroma,
            view,
            srgb: target.is_srgb(),
        }
    }

    pub fn update(&self, nv12: &[u8]) {
        let size = self.luma.size();
        let (y, uv) = nv12.split_at((size.width * size.height) as usize);
        for (target, data) in [(&self.luma, y), (&self.chroma, uv)] {
            self.queue.write_texture(
                target.as_image_copy(),
                data,
                TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(size.width),
                    rows_per_image: None,
                },
                target.size(),
            );
        }
    }

    pub fn size(&self) -> (u32, u32) {
        (self.luma.width(), self.luma.height())
    }

    fn viewport(&self, size: egui::Vec2, radius: f32) {
        let values = [size.x, size.y, radius, u8::from(self.srgb) as f32].map(f32::to_ne_bytes);
        self.queue
            .write_buffer(&self.view, 0, values.as_flattened());
    }

    pub fn paint(&self, ui: &egui::Ui, rect: egui::Rect, radius: u8) {
        let (w, h) = self.size();
        let size = egui::vec2(w as f32, h as f32);
        let scale = (rect.width() / size.x).min(rect.height() / size.y);
        let area = egui::Rect::from_center_size(rect.center(), size * scale);
        let dpi = ui.ctx().pixels_per_point();
        self.viewport(area.size() * dpi, f32::from(radius) * dpi);
        // 与 egui 共用一次渲染提交，省去每帧的全尺寸 RGBA 中间纹理。
        ui.painter().add(egui_wgpu::Callback::new_paint_callback(
            area,
            self.draw.clone(),
        ));
    }
}

// 离屏验证复用应用的着色器和绘制命令。正式界面直接使用 egui 的颜色附件。
#[cfg(test)]
pub(super) struct TestTarget {
    surface: Surface,
    rgb: TextureView,
}

#[cfg(test)]
impl TestTarget {
    pub fn new(device: &Device, queue: &Queue, w: u32, h: u32) -> Self {
        let format = TextureFormat::Rgba8Unorm;
        let surface = Surface::create(device, queue, format, w, h);
        surface.viewport(egui::vec2(w as f32, h as f32), 0.0);
        let rgb = device
            .create_texture(&TextureDescriptor {
                label: Some("Bork test video"),
                size: surface.luma.size(),
                mip_level_count: 1,
                sample_count: 1,
                dimension: TextureDimension::D2,
                format,
                usage: TextureUsages::RENDER_ATTACHMENT | TextureUsages::COPY_SRC,
                view_formats: &[],
            })
            .create_view(&Default::default());
        Self { surface, rgb }
    }

    pub fn render(&self, device: &Device, nv12: &[u8]) {
        self.surface.update(nv12);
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
            self.surface.draw.render(&mut pass);
        }
        self.surface.queue.submit([encoder.finish()]);
    }
}

#[test]
#[ignore = "需要 wgpu 适配器，读取实际的着色器输出"]
fn nv12_orientation_and_levels() {
    let (device, queue) = super::tests::graphics();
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
    let read = device.create_buffer(&BufferDescriptor {
        label: None,
        size: 2048,
        usage: BufferUsages::MAP_READ | BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    let mut cmd = device.create_command_encoder(&Default::default());
    cmd.copy_texture_to_buffer(
        target.rgb.texture().as_image_copy(),
        TexelCopyBufferInfo {
            buffer: &read,
            layout: TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(256),
                rows_per_image: None,
            },
        },
        Extent3d {
            width: 64,
            height: 8,
            depth_or_array_layers: 1,
        },
    );
    queue.submit([cmd.finish()]);
    let (tx, rx) = std::sync::mpsc::channel();
    read.slice(..)
        .map_async(MapMode::Read, move |done| tx.send(done).unwrap());
    device.poll(PollType::wait_indefinitely()).unwrap();
    rx.recv().unwrap().unwrap();
    let data = read.slice(..).get_mapped_range().unwrap();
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
