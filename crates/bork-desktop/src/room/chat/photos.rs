use super::MessageId;
use crate::{
    icons::{Icon, accessible},
    style::{Text, colors},
};
use bork_engine::{ChatImage, MAX_CHAT_IMAGE_BYTES, MAX_CHAT_IMAGE_SIDE};
use eframe::egui::{self, ColorImage, Context, Rect, Sense, TextureHandle, Ui, vec2};
use image::{
    DynamicImage, ImageDecoder, ImageFormat, ImageReader, Rgb, RgbImage,
    codecs::jpeg::{JpegDecoder, JpegEncoder},
};
use std::{
    collections::BTreeMap,
    fs::File,
    io::{BufReader, Cursor},
    path::PathBuf,
    sync::{Arc, OnceLock},
};

pub(super) type Attachment = Job<(ChatImage, TextureHandle)>;
type Job<T> = Arc<OnceLock<Result<T, ()>>>;

#[derive(Default)]
pub(super) struct Photos {
    thumbnails: BTreeMap<MessageId, (bool, Job<TextureHandle>)>,
    expanded: Option<Job<TextureHandle>>,
}

impl Photos {
    pub fn picking(ctx: &Context, path: PathBuf) -> Attachment {
        prepare(ctx, move || read_file(path))
    }

    pub fn pasted(ctx: &Context, image: Arc<ColorImage>) -> Attachment {
        prepare(ctx, move || {
            let [w, h] = image.resolution();
            if w * h > MAX_PIXELS {
                return None;
            }
            let rgb = RgbImage::from_fn(w as u32, h as u32, |x, y| {
                // egui 的剪贴板颜色已经乘过透明度，补上白色背景即可。
                let [r, g, b, a] = image[(x as usize, y as usize)].to_array();
                Rgb([r, g, b].map(|v| v.saturating_add(255 - a)))
            });
            Some(DynamicImage::ImageRgb8(rgb))
        })
    }

    pub fn thumbnail(
        &mut self,
        ui: &mut Ui,
        id: MessageId,
        photo: &ChatImage,
        rect: Rect,
        lang: Text,
    ) {
        if photo.data.is_empty() {
            placeholder(ui, rect, lang.t("等待图片…", "Waiting for photo…"));
            return;
        }
        // 滚过整屏图片时最多同时解码一张缩略图，只为可见气泡保留纹理。
        if !self.thumbnails.contains_key(&id)
            && self.thumbnails.values().all(|(_, job)| job.get().is_some())
        {
            let source = photo.clone();
            let job = run(ui.ctx(), move |ctx| texture(ctx, &source, 512));
            self.thumbnails.insert(id, (true, job));
        }
        let ready = self.thumbnails.get_mut(&id).and_then(|(visible, job)| {
            *visible = true;
            job.get()
        });
        match ready {
            None => placeholder(ui, rect, lang.t("加载中…", "Loading…")),
            Some(Err(())) => placeholder(ui, rect, lang.t("无法显示", "Unavailable")),
            Some(Ok(texture)) => {
                if preview(ui, rect, texture, lang) {
                    self.expand(ui.ctx(), photo.clone());
                }
            }
        }
    }

    pub fn expand(&mut self, ctx: &Context, photo: ChatImage) {
        self.expanded = Some(run(ctx, move |ctx| {
            texture(ctx, &photo, MAX_CHAT_IMAGE_SIDE.into())
        }));
    }

    pub fn finish(&mut self, ctx: &Context, lang: Text) {
        self.thumbnails
            .retain(|_, (visible, job)| std::mem::take(visible) || job.get().is_none());
        let Some(job) = &self.expanded else { return };
        let id = egui::Id::unique("chat-photo");
        let modal = egui::Modal::new(id)
            .area(egui::Modal::default_area(id).fade_in(false))
            .backdrop_color(egui::Color32::from_black_alpha(196))
            .frame(egui::Frame::NONE)
            .show(ctx, |ui| {
                let size = ctx.content_rect().size() - vec2(56., 56.);
                let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
                match job.get() {
                    Some(Ok(handle)) => {
                        let image = fitted(rect, handle);
                        egui::Image::new(handle)
                            .corner_radius(6)
                            .paint_at(ui, image);
                    }
                    Some(Err(())) => {
                        placeholder(ui, rect, lang.t("无法显示图片", "Image unavailable"))
                    }
                    None => placeholder(ui, rect, lang.t("加载中…", "Loading…")),
                }
                let close = lang.t("关闭图片", "Close image");
                let response = ui.interact(rect, id.with("close"), Sense::click());
                accessible(ui, &response, close);
                let at = rect.right_top() + vec2(-16., 16.);
                ui.painter()
                    .circle_filled(at, 15., egui::Color32::from_black_alpha(150));
                Icon::Close.paint(ui.painter(), at, 22., egui::Color32::WHITE);
                response
                    .on_hover_cursor(egui::CursorIcon::ZoomOut)
                    .clicked()
            });
        if modal.inner || modal.should_close() {
            self.expanded = None;
        }
    }
}

pub(super) fn preview(ui: &mut Ui, rect: Rect, texture: &TextureHandle, lang: Text) -> bool {
    egui::Image::new(texture)
        .corner_radius(8)
        .paint_at(ui, fitted(rect, texture));
    let response = ui.interact(rect, ui.scope_id().with("chat-photo"), Sense::click());
    accessible(ui, &response, lang.t("查看大图", "View image"));
    response.on_hover_cursor(egui::CursorIcon::ZoomIn).clicked()
}

fn fitted(rect: Rect, handle: &TextureHandle) -> Rect {
    let size = handle.resolution_vec2();
    let ratio = (rect.size() / size).min_elem();
    Rect::from_center_size(rect.center(), size * ratio)
}

fn placeholder(ui: &Ui, rect: Rect, note: &str) {
    let p = colors(ui);
    ui.painter().rect_filled(rect, 8, p.surface);
    let label = ui.painter().layout(
        note.to_string(),
        egui::FontId::proportional(11.),
        p.muted,
        rect.width() - 10.,
    );
    let at = rect.center() - label.size() * 0.5 - vec2(0., 5.);
    ui.painter().galley(at, label, p.muted);
}

fn run<T: Send + Sync + 'static>(
    ctx: &Context,
    load: impl FnOnce(&Context) -> Option<T> + Send + 'static,
) -> Job<T> {
    let job = Arc::new(OnceLock::new());
    let result = job.clone();
    let wake = ctx.clone();
    let worker = std::thread::Builder::new().spawn(move || {
        let _ = result.set(load(&wake).ok_or(()));
        crate::window::repaint_once(&wake);
    });
    if worker.is_err() {
        let _ = job.set(Err(()));
    }
    job
}

fn prepare(
    ctx: &Context,
    load: impl FnOnce() -> Option<DynamicImage> + Send + 'static,
) -> Attachment {
    run(ctx, move |ctx| {
        let photo = encode(load()?)?;
        let preview = texture(ctx, &photo, 160)?;
        Some((photo, preview))
    })
}

const MAX_PIXELS: usize = 24 * 1024 * 1024;

fn read_file(path: PathBuf) -> Option<DynamicImage> {
    let file = File::open(path).ok()?;
    if file.metadata().ok()?.len() > 32 * 1024 * 1024 {
        return None;
    }
    let mut reader = ImageReader::new(BufReader::new(file))
        .with_guessed_format()
        .ok()?;
    if !matches!(reader.format(), Some(ImageFormat::Jpeg | ImageFormat::Png)) {
        return None;
    }
    let mut limits = image::Limits::default();
    limits.max_alloc = Some(96 * 1024 * 1024);
    limits.max_image_width = Some(16384);
    limits.max_image_height = Some(16384);
    reader.limits(limits);
    let mut decoder = reader.into_decoder().ok()?;
    let (w, h) = decoder.dimensions();
    if w as usize * h as usize > MAX_PIXELS || decoder.total_bytes() > 96 * 1024 * 1024 {
        return None;
    }
    let orientation = decoder.orientation().ok()?;
    let mut image = DynamicImage::from_decoder(decoder).ok()?;
    image.apply_orientation(orientation);
    Some(image)
}

fn encode(mut image: DynamicImage) -> Option<ChatImage> {
    if image.color().has_alpha() {
        // 先合成白底，避免缩放把透明区域里隐藏的颜色带回图片。
        let rgba = image.into_rgba8();
        image = DynamicImage::ImageRgb8(RgbImage::from_fn(rgba.width(), rgba.height(), |x, y| {
            let [r, g, b, a] = rgba[(x, y)].0;
            Rgb([r, g, b].map(|c| 255 - (u16::from(255 - c) * u16::from(a) / 255) as u8))
        }));
    }
    let mut side = u32::from(MAX_CHAT_IMAGE_SIDE);
    for quality in [86, 80, 72] {
        if image.width().max(image.height()) > side {
            image = image.thumbnail(side, side);
        }
        let rgb = image.into_rgb8();
        let mut jpeg = Vec::new();
        JpegEncoder::new_with_quality(&mut jpeg, quality)
            .encode_image(&rgb)
            .ok()?;
        if jpeg.len() <= MAX_CHAT_IMAGE_BYTES {
            return Some(ChatImage {
                width: rgb.width() as u16,
                height: rgb.height() as u16,
                data: jpeg.into(),
            });
        }
        let ratio = (MAX_CHAT_IMAGE_BYTES as f32 / jpeg.len() as f32).sqrt();
        side = (rgb.width().max(rgb.height()) as f32 * ratio * 0.94) as u32;
        image = DynamicImage::ImageRgb8(rgb);
    }
    None
}

fn texture(ctx: &Context, photo: &ChatImage, side: u32) -> Option<TextureHandle> {
    // 先核对 JPEG 实际尺寸与已通过引擎上限检查的声明，再分配解码缓冲。
    let decoder = JpegDecoder::new(Cursor::new(&photo.data)).ok()?;
    if decoder.dimensions() != (u32::from(photo.width), u32::from(photo.height)) {
        return None;
    }
    let mut image = DynamicImage::from_decoder(decoder).ok()?;
    if image.width().max(image.height()) > side {
        image = image.thumbnail(side, side);
    }
    let rgb = image.into_rgb8();
    let size = [rgb.width() as usize, rgb.height() as usize];
    let pixels = ColorImage::from_rgb(size, rgb.as_raw());
    Some(ctx.load_texture("chat-photo", pixels, egui::TextureOptions::LINEAR))
}
