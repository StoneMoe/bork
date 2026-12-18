use eframe::egui::epaint::text::{HintingTarget, SmoothHinting};
use eframe::egui::{Context, FontData, FontDefinitions, FontFamily, FontId};
use fontique::{Attributes, Collection, FontWeight, SourceCache};

pub fn bold(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name("semibold".into()))
}

pub fn wordmark() -> FontId {
    FontId::new(15., FontFamily::Name("wordmark".into()))
}

/// 沿用 Go 版界面的系统字体顺序，并保留 egui 的后备字体。
pub(super) fn install(ctx: &Context) {
    let mut fonts = FontDefinitions::default();
    let mut collection = Collection::new(Default::default());
    let mut cache = SourceCache::default();
    let sans: &[&str] = &[
        "Microsoft YaHei UI",
        "Microsoft YaHei",
        "PingFang SC",
        "Hiragino Sans GB",
        "Noto Sans CJK SC",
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
    for (id, family, base, names, weight) in [
        (
            "ui-bold",
            bold(13.).family,
            FontFamily::Proportional,
            sans,
            650.,
        ),
        (
            "ui",
            FontFamily::Proportional,
            FontFamily::Proportional,
            sans,
            400.,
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
            // 静态字体由上面的查询选定字形。可变字体还允许各处文字按设计覆盖默认字重。
            data.tweak.coords.push("wght", weight);
            if base == FontFamily::Proportional {
                tune_ui_font(&mut data);
            }
            fonts.font_data.insert(id.into(), data.into());
            chain.insert(0, id.into());
        }
        fonts.families.insert(family, chain);
    }
    // 共享按钮的说明和诊断信息使用等宽字体。缺少汉字时沿用正文的字形。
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
    // 允许字体按像素网格调整小字号笔画，保留细横画之间的空隙。
    data.tweak.hinting_target = HintingTarget::Smooth(SmoothHinting {
        light: false,
        symmetric_rendering: false,
        preserve_linear_metrics: false,
    });
}
