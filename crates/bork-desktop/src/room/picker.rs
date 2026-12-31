use super::card;
use crate::{
    app::App,
    icons::Icon,
    style::{self, Text, bold, colors, truncated},
};
use bork_engine::{Command, ScreenSource, SourceKind, screen_sources};
use eframe::egui::{
    self, Align, Align2, Color32, ColorImage, Context, FontId, Layout, Rect, RichText, Sense,
    StrokeKind, TextureHandle, Ui, vec2,
};
use std::sync::mpsc;

pub(super) enum SourcePicker {
    Open(Choices),
    Confirmed {
        source: ScreenSource,
        start_frame: u64,
    },
}

pub(super) struct Choices {
    sources: Vec<ScreenSource>,
    selected: Option<usize>,
    pending: mpsc::Receiver<Option<ColorImage>>,
    images: Vec<Option<TextureHandle>>,
}

impl SourcePicker {
    pub(super) fn open(ctx: &Context) -> Self {
        let sources = screen_sources();
        let work = sources.clone();
        let ctx = ctx.clone();
        let (tx, pending) = mpsc::sync_channel(1);
        // 按来源顺序逐张获取。关闭弹窗后接收端随之释放，不再处理后面的窗口。
        std::thread::spawn(move || {
            for source in work {
                if tx.send(thumbnail(&source)).is_err() {
                    break;
                }
                ctx.request_repaint();
            }
        });
        Self::new(sources, pending)
    }

    fn new(sources: Vec<ScreenSource>, pending: mpsc::Receiver<Option<ColorImage>>) -> Self {
        Self::Open(Choices {
            sources,
            selected: None,
            pending,
            images: Vec::new(),
        })
    }
}

impl Choices {
    fn modal(mut self, ctx: &Context, lang: Text) -> Option<SourcePicker> {
        let modal = egui::Modal::new(egui::Id::unique("share-source"))
            .frame(style::popup_frame(ctx))
            .backdrop_color(Color32::BLACK.gamma_multiply(0.28))
            .show(ctx, |ui| self.show(ui, lang));
        if modal.should_close() {
            return None;
        }
        let Some(source) = modal.inner else {
            return Some(SourcePicker::Open(self));
        };
        // 确认这一帧仍会画出缩略图。先提交一帧没有弹窗的房间，再启动整屏或窗口采集。
        ctx.request_repaint();
        Some(SourcePicker::Confirmed {
            source,
            start_frame: ctx.cumulative_frame_nr() + 2,
        })
    }

    fn show(&mut self, ui: &mut Ui, lang: Text) -> Option<ScreenSource> {
        let ctx = ui.ctx();
        for image in self.pending.try_iter() {
            self.images.push(
                image.map(|img| ctx.load_texture("source", img, egui::TextureOptions::LINEAR)),
            );
        }
        let columns = self.sources.len().clamp(1, 3);
        let width = match columns {
            1 => 416.,
            2 => 540.,
            _ => 644.,
        };
        let height = (ctx.content_rect().height() - 150.).min(450.);
        ui.set_width(card::width(ctx, width));
        ui.spacing_mut().item_spacing.y = 0.;
        header(ui, lang);
        ui.spacing_mut().scroll.dormant_handle_opacity = 0.28;
        let mut list = egui::ScrollArea::vertical().max_height(height);
        if !ui.memory(|m| m.areas().visible_last_frame(&ui.layer_id())) {
            list = list.vertical_scroll_offset(0.);
        }
        list.show(ui, |ui| {
            egui::Frame::NONE
                .inner_margin(egui::Margin::symmetric(20, 5))
                .show(ui, |ui| self.grid(ui, columns, lang));
        });
        if footer(ui, lang, self.selected.is_some()) {
            return self.selected.map(|i| self.sources[i].clone());
        }
        None
    }

    fn grid(&mut self, ui: &mut Ui, columns: usize, lang: Text) {
        if self.sources.is_empty() {
            let (rect, _) =
                ui.allocate_exact_size(vec2(ui.available_width(), 104.), Sense::hover());
            ui.painter().text(
                rect.center(),
                Align2::CENTER_CENTER,
                lang.t("没有可分享的画面", "No screens available"),
                FontId::proportional(12.),
                colors(ui).muted,
            );
            return;
        }
        ui.spacing_mut().item_spacing = vec2(14., 12.);
        let gap = ui.spacing().item_spacing.x;
        let width = (ui.available_width() + gap) / columns as f32 - gap;
        for (row, sources) in self.sources.chunks(columns).enumerate() {
            ui.horizontal(|ui| {
                for (col, source) in sources.iter().enumerate() {
                    let i = row * columns + col;
                    let image = self.images.get(i).and_then(Option::as_ref);
                    if tile(ui, lang, source, image, width, self.selected == Some(i)).clicked() {
                        self.selected = Some(i);
                    }
                }
            });
        }
    }
}

impl App {
    pub(super) fn source_picker(&mut self, ctx: &Context) {
        use SourcePicker::*;
        match self.room.picker.take() {
            None => {}
            Some(Open(choices)) => self.room.picker = choices.modal(ctx, self.lang()),
            Some(waiting @ Confirmed { start_frame, .. })
                if ctx.cumulative_frame_nr() < start_frame =>
            {
                self.room.picker = Some(waiting);
                ctx.request_repaint();
            }
            Some(Confirmed { source, .. }) => {
                self.execute(Command::StartScreen {
                    source,
                    system_audio: true,
                });
            }
        }
    }
}

fn thumbnail(source: &ScreenSource) -> Option<ColorImage> {
    let (size, rgb) = source.thumbnail()?;
    Some(ColorImage::from_rgb(size, &rgb))
}

fn header(ui: &mut Ui, lang: Text) {
    let p = colors(ui);
    ui.allocate_ui_with_layout(
        vec2(ui.available_width(), 54.),
        Layout::left_to_right(Align::Center),
        |ui| {
            ui.add_space(20.);
            ui.label(
                RichText::new(lang.t("选择分享内容", "Choose what to share"))
                    .font(bold(15.))
                    .color(p.strong),
            );
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.add_space(12.);
                if Icon::Close
                    .sized(ui, lang.t("关闭", "Close"), p.muted, 30., 18.)
                    .clicked()
                {
                    ui.close();
                }
            });
        },
    );
}

fn start_button(ui: &mut Ui, lang: Text) -> bool {
    let p = colors(ui);
    let ink = if ui.visuals().dark_mode {
        p.bg
    } else {
        Color32::WHITE
    };
    let widgets = &mut ui.visuals_mut().widgets;
    widgets.inactive.weak_bg_fill = p.accent;
    widgets.hovered.weak_bg_fill = p.emphasized;
    widgets.active.weak_bg_fill = p.emphasized;
    let label = RichText::new(lang.t("开始分享", "Share"))
        .size(12.)
        .color(ink);
    ui.add(
        egui::Button::new(label)
            .stroke(egui::Stroke::NONE)
            .min_size(vec2(56., 29.)),
    )
    .on_hover_cursor(egui::CursorIcon::PointingHand)
    .clicked()
}

fn footer(ui: &mut Ui, lang: Text, enabled: bool) -> bool {
    let p = colors(ui);
    ui.add_space(8.);
    ui.painter()
        .hline(ui.max_rect().x_range(), ui.cursor().top(), p.border);
    ui.allocate_ui_with_layout(
        vec2(ui.available_width(), 60.),
        Layout::right_to_left(Align::Center),
        |ui| {
            ui.add_space(20.);
            ui.spacing_mut().button_padding.x = 18.;
            let start = ui
                .add_enabled_ui(enabled, |ui| start_button(ui, lang))
                .inner;
            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                ui.add_space(20.);
                let (_, icon) = ui.allocate_space(vec2(16., 16.));
                Icon::Speaker.paint(ui.painter(), icon.center(), 16., p.muted);
                ui.add(
                    egui::Label::new(
                        RichText::new(lang.t(
                            "系统支持时，其他应用播放的声音也会一起分享",
                            "If supported, audio from all other apps is shared too.",
                        ))
                        .size(11.)
                        .color(p.muted),
                    )
                    .wrap(),
                );
            });
            start
        },
    )
    .inner
}

fn tile(
    ui: &mut Ui,
    lang: Text,
    source: &ScreenSource,
    image: Option<&TextureHandle>,
    width: f32,
    selected: bool,
) -> egui::Response {
    let p = colors(ui);
    let (rect, response) =
        ui.allocate_exact_size(vec2(width, width * 9. / 16. + 30.), Sense::click());
    let (picture, caption) = rect.split_top_bottom_at_y(rect.bottom() - 30.);
    let icon = match source.kind {
        SourceKind::Monitor => Icon::Display,
        SourceKind::Window => Icon::Window,
    };
    let title = if source.primary {
        lang.t("主显示器", "Primary display")
    } else {
        &source.name
    };
    let size = format!("{} × {}", source.width, source.height);
    let label = format!("{} · {size}", source.name);
    response.widget_info(|| {
        egui::WidgetInfo::selected(egui::Role::RadioButton, ui.is_enabled(), selected, &label)
    });
    preview(
        ui,
        picture,
        icon,
        image,
        selected,
        response.hovered() || response.has_focus(),
    );
    let ink = if selected { p.accent } else { p.text };
    icon.paint(
        ui.painter(),
        caption.left_center() + vec2(9., 0.),
        15.,
        if selected { ink } else { p.muted },
    );
    let mut width = caption.width() - 24.;
    if source.kind == SourceKind::Monitor {
        let detail = ui.painter().text(
            caption.right_center(),
            Align2::RIGHT_CENTER,
            size,
            FontId::proportional(10.),
            p.muted,
        );
        width -= detail.width() + 6.;
    }
    let name = truncated(ui, title, FontId::proportional(12.), ink, width);
    ui.painter().galley(
        caption.left_center() + vec2(23., -name.size().y / 2.),
        name,
        ink,
    );
    response
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .on_hover_text(label)
}

fn preview(
    ui: &Ui,
    picture: Rect,
    icon: Icon,
    image: Option<&TextureHandle>,
    selected: bool,
    hover: bool,
) {
    let p = colors(ui);
    let stroke = if selected {
        egui::Stroke::new(2., p.accent)
    } else if hover {
        egui::Stroke::new(1.5, p.soft)
    } else {
        p.border
    };
    ui.painter().rect_filled(picture, 8, p.surface);
    if let Some(image) = image {
        let size = image.resolution_vec2();
        let scale = (picture.width() / size.x).min(picture.height() / size.y);
        egui::Image::new(image)
            .corner_radius(7)
            .paint_at(ui, Rect::from_center_size(picture.center(), size * scale));
    } else {
        icon.paint(ui.painter(), picture.center(), 29., p.faint);
    }
    ui.painter()
        .rect_stroke(picture, 8, stroke, StrokeKind::Inside);
    if selected {
        let at = picture.right_top() + vec2(-16., 16.);
        ui.painter().circle_filled(at, 9., p.accent);
        Icon::Check.paint(ui.painter(), at, 14., p.panel);
    }
}

#[cfg(feature = "screenshots")]
impl super::RoomUi {
    pub(crate) fn preview_sources(&mut self, display: ScreenSource, window: ScreenSource) {
        // 测试场景只读取专用窗口，不读取真实桌面。
        let (tx, rx) = mpsc::channel();
        tx.send(None).unwrap();
        tx.send(thumbnail(&window)).unwrap();
        self.picker = Some(SourcePicker::new(vec![display, window], rx));
    }
}
