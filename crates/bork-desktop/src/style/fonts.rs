use eframe::egui::epaint::text::{HintingTarget, SmoothHinting};
use eframe::egui::{Context, FontData, FontDefinitions, FontFamily, FontId};
use fontique::{Attributes, Collection, FontWeight, SourceCache};

pub fn bold(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name("semibold".into()))
}

pub fn wordmark() -> FontId {
    FontId::new(15., FontFamily::Name("wordmark".into()))
}

// 只引用本机字体。保留 egui 的后备字体，缺少首选字体时仍能显示系统支持的文字。
pub(super) fn install(ctx: &Context) {
    let mut fonts = FontDefinitions::default();
    let mut collection = Collection::new(Default::default());
    let mut cache = SourceCache::default();
    // Windows 优先用 Noto Sans SC。可变字体能加粗正文的细横画，同时保留标题的笔画间隙。
    let sans: &[&str] = &[
        #[cfg(windows)]
        "Noto Sans SC",
        "Microsoft YaHei UI",
        "Microsoft YaHei",
        "PingFang SC",
        "Hiragino Sans GB",
        "Noto Sans CJK SC",
        #[cfg(not(windows))]
        "Noto Sans SC",
        "Source Han Sans SC",
    ];
    let mono: &[&str] = &[
        "Cascadia Mono",
        "Sarasa Mono SC",
        "Source Han Mono SC",
        "Noto Sans Mono CJK SC",
        "Menlo",
        "Consolas",
    ];
    let (regular, semibold) = if cfg!(windows) {
        (450., 600.)
    } else {
        (400., 650.)
    };
    for (id, family, base, names, weight) in [
        (
            "ui-bold",
            bold(13.).family,
            FontFamily::Proportional,
            sans,
            semibold,
        ),
        (
            "ui",
            FontFamily::Proportional,
            FontFamily::Proportional,
            sans,
            regular,
        ),
        (
            "brand",
            wordmark().family,
            FontFamily::Monospace,
            mono,
            800.,
        ),
        (
            "mono",
            FontFamily::Monospace,
            FontFamily::Monospace,
            mono,
            550.,
        ),
    ] {
        let mut chain = fonts.families[&base].clone();
        let mut query = collection.query(&mut cache);
        query.set_families(names.iter().copied());
        query.set_attributes(Attributes {
            weight: FontWeight::new(weight),
            ..Default::default()
        });
        if let Some(font) = query.first_available_font() {
            let mut data = FontData::from_blob(font.blob.into_raw_parts().0, font.index);
            data.tweak.coords.push("wght", weight);
            if base == FontFamily::Proportional {
                tune_ui_font(&mut data);
            }
            fonts.font_data.insert(id.into(), data.into());
            chain.insert(0, id.into());
        }
        fonts.families.insert(family, chain);
    }
    // 诊断里的地址和中文说明会混排。等宽字体缺少汉字时沿用正文的字形。
    #[cfg(windows)]
    if fonts.font_data.contains_key("ui") {
        fonts
            .families
            .entry(FontFamily::Monospace)
            .or_default()
            .push("ui".into());
    }
    ctx.set_fonts(fonts);
}

fn tune_ui_font(data: &mut FontData) {
    if cfg!(windows) {
        // 100% 缩放时将正文从 12 像素增至 13 像素。布局和绘制共用同一比例。
        data.tweak.scale = 13. / 12.;
    }
    // 微软雅黑在非对称模式下会把多条横画压到同一像素行。
    data.tweak.hinting_target = HintingTarget::Smooth(SmoothHinting {
        light: false,
        symmetric_rendering: cfg!(windows),
        preserve_linear_metrics: false,
    });
}
