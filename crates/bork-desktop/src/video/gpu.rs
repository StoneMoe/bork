use eframe::{
    egui,
    egui_wgpu::{self, RenderState},
    wgpu::*,
};
use std::sync::Arc;

#[derive(Clone)]
pub(super) struct Target {
    pub device: Device,
    pub queue: Queue,
    pub format: TextureFormat,
}

impl From<&RenderState> for Target {
    fn from(render: &RenderState) -> Self {
        Self {
            device: render.device.clone(),
            queue: render.queue.clone(),
            format: render.target_format,
        }
    }
}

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
    pipeline: RenderPipeline,
    bindings: BindGroup,
    queue: Queue,
    luma: Texture,
    chroma: Option<Texture>, // 从内存上传时色度有独立纹理。硬解纹理的两个平面共用同一个资源。
    view: Buffer,
    srgb: bool,
}

// egui 提交绘制前持有画面，解码线程不能提前重用它。
struct Draw(Arc<Surface>);

impl Surface {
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
        self.0.render(pass);
    }
}

impl Surface {
    pub(super) fn new(target: &Target, w: u32, h: u32) -> Self {
        let luma = plane(&target.device, w, h, TextureFormat::R8Unorm);
        let chroma = plane(&target.device, w / 2, h / 2, TextureFormat::Rg8Unorm);
        Self::bind(target, luma, Some(chroma))
    }

    pub(super) fn bind(target: &Target, luma: Texture, chroma: Option<Texture>) -> Self {
        let device = &target.device;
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
                    format: target.format,
                    blend: Some(BlendState::PREMULTIPLIED_ALPHA_BLENDING),
                    write_mask: ColorWrites::ALL,
                })],
            }),
            multiview_mask: None,
            cache: None,
        });
        let (y, uv) = match &chroma {
            Some(uv) => (
                luma.create_view(&Default::default()),
                uv.create_view(&Default::default()),
            ),
            None => {
                let view = |aspect, format| {
                    luma.create_view(&TextureViewDescriptor {
                        aspect,
                        format: Some(format),
                        ..Default::default()
                    })
                };
                (
                    view(TextureAspect::Plane0, TextureFormat::R8Unorm),
                    view(TextureAspect::Plane1, TextureFormat::Rg8Unorm),
                )
            }
        };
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
                    resource: BindingResource::TextureView(&y),
                },
                BindGroupEntry {
                    binding: 1,
                    resource: BindingResource::TextureView(&uv),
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
            pipeline,
            bindings,
            queue: target.queue.clone(),
            luma,
            chroma,
            view,
            srgb: target.format.is_srgb(),
        }
    }

    pub fn accepts_upload(&self, w: u32, h: u32) -> bool {
        self.chroma.is_some() && self.size() == (w, h)
    }

    pub fn update(&self, nv12: &[u8]) {
        let size = self.luma.size();
        let (y, uv) = nv12.split_at((size.width * size.height) as usize);
        let chroma = self.chroma.as_ref().expect("仅分平面纹理需要上传");
        for (target, data) in [(&self.luma, y), (chroma, uv)] {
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

    pub fn paint(self: &Arc<Self>, ui: &egui::Ui, rect: egui::Rect, radius: u8) {
        let (w, h) = self.size();
        let size = egui::vec2(w as f32, h as f32);
        let scale = (rect.width() / size.x).min(rect.height() / size.y);
        let area = egui::Rect::from_center_size(rect.center(), size * scale);
        let dpi = ui.ctx().pixels_per_point();
        self.viewport(area.size() * dpi, f32::from(radius) * dpi);
        // 与 egui 共用一次渲染提交，省去每帧的全尺寸 RGBA 中间纹理。
        ui.painter().add(egui_wgpu::Callback::new_paint_callback(
            area,
            Draw(self.clone()),
        ));
    }
}

#[cfg(test)]
#[path = "gpu_test.rs"]
pub(super) mod tests;
