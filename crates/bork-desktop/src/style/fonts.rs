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
            data.tweak.coords.push("wght", weight);
            // 小字号的微软雅黑需要按像素对齐横笔。保留平滑边缘，避免粗体的相邻笔画粘在一起。
            if base == FontFamily::Proportional {
                data.tweak.hinting_target = HintingTarget::Smooth(SmoothHinting {
                    light: false,
                    symmetric_rendering: false,
                    preserve_linear_metrics: false,
                });
            }
            fonts.font_data.insert(id.into(), data.into());
            chain.insert(0, id.into());
        }
        fonts.families.insert(family, chain);
    }
    ctx.set_fonts(fonts);
}
