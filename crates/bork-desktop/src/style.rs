mod background;
mod fonts;
pub use background::{fade, paint as paint_background, shell};
pub use fonts::{bold, wordmark};

use bork_engine::{Locale, Theme};
use eframe::egui::{self, Color32 as Color, FontId, Stroke, TextStyle, Ui, vec2};

#[derive(Clone, Copy)]
pub struct Text(pub Locale);
impl Text {
    pub fn t<'a>(self, chinese: &'a str, english: &'a str) -> &'a str {
        match self.0 {
            Locale::Chinese => chinese,
            Locale::English => english,
        }
    }
}

#[derive(Clone, Copy)]
pub struct Palette {
    pub bg: Color,
    start: Color,
    end: Color,
    pub contrast: Color,
    pub strong: Color,
    pub faint: Color,
    pub subtle: Color,
    pub soft: Color,
    pub emphasized: Color,
    pub shadow: Color,
    pub warning: Color,
    pub solid_danger: Color,
    pub panel: Color,
    pub surface: Color,
    pub hover: Color,
    pub border: Stroke,
    pub text: Color,
    pub muted: Color,
    pub accent: Color,
    pub green: Color,
    pub danger: Color,
}

impl Palette {
    pub fn hairline(&self, color: Color) -> Stroke {
        Stroke::new(self.border.width, color)
    }
}

pub fn colors(ui: &Ui) -> Palette {
    palette(ui.visuals())
}

pub fn palette(visuals: &egui::Visuals) -> Palette {
    let dark = visuals.dark_mode;
    let c = |dark_rgb: u32, light_rgb: u32| {
        let [_, r, g, b] = if dark { dark_rgb } else { light_rgb }.to_be_bytes();
        Color::from_rgb(r, g, b)
    };
    Palette {
        bg: c(0x08090b, 0xe5e7ea),
        start: c(0x07080a, 0xeef0f2),
        end: c(0x101216, 0xdde1e5),
        contrast: c(0xffffff, 0x000000),
        panel: c(0x14171b, 0xe5e7ea),
        surface: c(0x0f1115, 0xeef0f2),
        hover: c(0x191c21, 0xdde1e5),
        border: visuals.window_stroke,
        strong: c(0xf0f1f3, 0x16191f),
        text: c(0xd6d8de, 0x303641),
        muted: c(0x9297a2, 0x59616e),
        faint: c(0x78808c, 0x5b6370),
        subtle: c(0x66718c, 0x68779c),
        soft: c(0x8897bd, 0x526797),
        accent: c(0x91a7e8, 0x4963a6),
        emphasized: c(0xaebdf0, 0x334f96),
        green: c(0x83dfba, 0x267354),
        danger: c(0xd9877a, 0xa7483f),
        solid_danger: c(0xc84f4f, 0xb33f3f),
        warning: c(0xe1b867, 0x775818),
        shadow: c(0x000000, 0x242832),
    }
}

pub fn popup_frame(ctx: &egui::Context) -> egui::Frame {
    let style = ctx.global_style();
    let p = palette(&style.visuals);
    egui::Frame::popup(&style)
        .inner_margin(0)
        .stroke(p.hairline(p.accent.gamma_multiply(0.25)))
        .corner_radius(11)
}

pub fn set_theme(ctx: &egui::Context, theme: Theme) {
    ctx.set_theme(match theme {
        Theme::System => egui::ThemePreference::System,
        Theme::Light => egui::ThemePreference::Light,
        Theme::Dark => egui::ThemePreference::Dark,
    });
}

pub fn install(ctx: &egui::Context) {
    fonts::install(ctx);
    ctx.all_styles_mut(|style| {
        let v = &mut style.visuals;
        v.window_stroke.color = if v.dark_mode {
            Color::from_white_alpha(22)
        } else {
            Color::from_black_alpha(31)
        };
        let p = palette(v);
        if v.dark_mode {
            // 默认的深色补偿会过度提亮笔画边缘，挤掉小号汉字的留白。
            v.text_options.color_transfer_function =
                egui::epaint::FontColorTransferFunction::Gamma(0.82);
        }
        style
            .text_styles
            .insert(TextStyle::Body, FontId::proportional(12.));
        style
            .text_styles
            .insert(TextStyle::Button, FontId::proportional(12.));
        style.text_styles.insert(TextStyle::Heading, bold(19.));
        style
            .text_styles
            .insert(TextStyle::Small, FontId::proportional(11.));
        style.spacing.item_spacing = vec2(8., 8.);
        style.spacing.button_padding = vec2(9., 5.);
        style.spacing.interact_size.y = 26.;
        style.spacing.combo_height = 280.0;
        style.animation_time = 0.1;
        v.window_fill = p.panel;
        v.panel_fill = p.bg;
        v.window_corner_radius = 9.into();
        v.menu_corner_radius = 10.into();
        // egui 用线性渐变绘制阴影。加宽过渡并减小偏移，避免右下方出现一块实色。
        v.popup_shadow = egui::epaint::Shadow {
            offset: [0, 5],
            blur: 32,
            spread: 0,
            color: p.shadow.gamma_multiply(0.14),
        };
        v.window_shadow = egui::epaint::Shadow {
            offset: [0, 8],
            blur: 44,
            ..v.popup_shadow
        };
        v.extreme_bg_color = p.surface;
        v.text_edit_bg_color = Some(p.surface);
        v.weak_text_color = Some(p.muted);
        v.selection.bg_fill = p.accent.gamma_multiply(0.4);
        v.selection.stroke = Stroke::new(1.5, p.accent);
        v.hyperlink_color = p.accent;
        v.error_fg_color = p.danger;
        v.warn_fg_color = p.danger;
        for (widget, fill, fg, border) in [
            (
                &mut v.widgets.noninteractive,
                p.panel,
                p.text,
                p.border.color,
            ),
            (&mut v.widgets.inactive, p.surface, p.text, p.border.color),
            (&mut v.widgets.hovered, p.hover, p.accent, p.accent),
            (&mut v.widgets.active, p.hover, p.accent, p.accent),
            (&mut v.widgets.open, p.hover, p.accent, p.accent),
        ] {
            widget.bg_fill = fill;
            widget.weak_bg_fill = fill;
            widget.fg_stroke = Stroke::new(1.5, fg);
            widget.bg_stroke = p.hairline(border);
            widget.corner_radius = 7.into();
            widget.expansion = 0.0;
        }
    });
}

pub fn pixel_stroke(painter: &egui::Painter, width: f32, color: Color) -> Stroke {
    let scale = painter.pixels_per_point();
    Stroke::new((width * scale).round().max(1.) / scale, color)
}

pub fn sync_strokes(ctx: &egui::Context) {
    // egui 会对齐线条中心。线宽也要取整，避免 150% 缩放时将细线画成两行灰边。
    let scale = ctx.pixels_per_point();
    let width = scale.floor().max(1.) / scale;
    if ctx.global_style().visuals.window_stroke.width == width {
        return;
    }
    ctx.all_styles_mut(|style| {
        let v = &mut style.visuals;
        v.window_stroke.width = width;
        v.widgets.noninteractive.bg_stroke.width = width;
        v.widgets.inactive.bg_stroke.width = width;
        v.widgets.active.bg_stroke.width = width;
        v.widgets.hovered.bg_stroke.width = width;
        v.widgets.open.bg_stroke.width = width;
    });
}

pub fn progress_ring(ui: &Ui, center: egui::Pos2, radius: f32, progress: f32) {
    let accent = colors(ui).accent;
    let painter = ui.painter();
    let track = Stroke::new(2., accent.gamma_multiply(0.22));
    // egui 在圆周外侧描边，进度弧则沿路径居中描边。
    painter.circle_stroke(center, radius - track.width * 0.5, track);
    if progress <= 0. {
        return;
    }
    let points = (0..=32)
        .map(|i| {
            let angle = std::f32::consts::TAU * (i as f32 / 32. * progress - 0.25);
            center + egui::Vec2::angled(angle) * radius
        })
        .collect();
    painter.line(points, Stroke::new(track.width, accent));
}

pub fn truncated(
    ui: &Ui,
    label: impl Into<egui::RichText>,
    font: FontId,
    color: Color,
    width: f32,
) -> std::sync::Arc<egui::Galley> {
    let mut job = egui::text::LayoutJob::default();
    label
        .into()
        .color(color)
        .append_to(&mut job, ui.style(), font.into(), egui::Align::Center);
    truncate_job(ui, job, width)
}

pub fn truncate_job(
    ui: &Ui,
    mut job: egui::text::LayoutJob,
    width: f32,
) -> std::sync::Arc<egui::Galley> {
    job.break_on_newline = false;
    job.wrap = egui::text::TextWrapping::truncate_at_width(width);
    ui.painter().layout_job(job)
}
