use super::App;
use crate::{
    icons::{Icon, accessible},
    style::{self, Text, bold, colors},
};
use eframe::egui::{
    self, Align, Color32, Context, Layout, Rect, RichText, Sense, TextureHandle, Ui, vec2,
};
use std::time::{Duration, Instant};

pub(super) struct InviteDialog {
    link: String,
    qr: Option<TextureHandle>,
    copied_until: Option<Instant>,
}

impl App {
    pub(super) fn open_invite(&mut self, ctx: &Context) {
        let link = match self.engine.share_invite() {
            Ok(link) => link,
            Err(err) => return self.warn(self.error(&err)),
        };
        let gray = bork_engine::invite_qr(&link);
        let qr = (!gray.is_empty()).then(|| {
            // 只上传码点的遮罩，切换主题时可直接更换前景和底色。
            let size = gray.len().isqrt();
            let mask = gray.into_iter().map(|v| Color32::from_white_alpha(255 - v));
            let image = egui::ColorImage::new([size; 2], mask.collect());
            ctx.load_texture("invite-qr", image, egui::TextureOptions::NEAREST)
        });
        self.invite = Some(InviteDialog {
            link,
            qr,
            copied_until: None,
        });
    }

    pub(super) fn show_invite(&mut self, ctx: &Context) {
        let lang = self.lang();
        let (Some(invite), Some(room)) = (&mut self.invite, &self.state.room) else {
            return;
        };
        let id = egui::Id::unique("room-invite");
        let modal = egui::Modal::new(id)
            .area(egui::Modal::default_area(id).fade_in(false))
            .frame(style::popup_frame(ctx).inner_margin(22).corner_radius(16))
            .backdrop_color(Color32::from_black_alpha(110))
            .show(ctx, |ui| {
                if ui.is_sizing_pass() {
                    ctx.request_discard("首次测量邀请面板后在同一帧居中显示");
                }
                ui.set_width(264.);
                ui.spacing_mut().item_spacing = egui::Vec2::ZERO;
                heading(ui, lang, &room.name);
                ui.add_space(4.);
                if let Some(qr) = &invite.qr {
                    ui.vertical_centered(|ui| {
                        ui.colored_label(
                            colors(ui).muted,
                            lang.t("用 Bork 扫码加入", "Scan with Bork to join"),
                        );
                    });
                    ui.add_space(18.);
                    code(ui, qr);
                } else {
                    ui.label(lang.t(
                        "二维码不可用，请复制邀请链接。",
                        "QR code unavailable. Copy the invite link instead.",
                    ));
                }
                ui.add_space(16.);
                let copied = invite
                    .copied_until
                    .is_some_and(|until| until > Instant::now());
                copy_button(ui, lang, copied)
            });
        if modal.inner {
            ctx.copy_text(invite.link.clone());
            let delay = Duration::from_secs(2);
            invite.copied_until = Some(Instant::now() + delay);
            ctx.request_repaint_after(delay);
        }
        if modal.should_close() {
            self.invite = None;
        }
    }
}

fn heading(ui: &mut Ui, lang: Text, name: &str) {
    let p = colors(ui);
    ui.allocate_ui_with_layout(
        vec2(ui.available_width(), 30.),
        Layout::right_to_left(Align::Center),
        |ui| {
            if Icon::Close
                .sized(ui, lang.t("关闭", "Close"), p.muted, 30., 18.)
                .clicked()
            {
                ui.close();
            }
            ui.allocate_ui_with_layout(
                vec2(ui.available_width() - 30., 30.),
                Layout::centered_and_justified(egui::Direction::LeftToRight),
                |ui| {
                    let title = RichText::new(name).font(bold(18.)).color(p.strong);
                    ui.add(egui::Label::new(title).truncate().selectable(false));
                },
            );
        },
    );
}

fn code(ui: &mut Ui, qr: &TextureHandle) {
    let (card, _) = ui.allocate_exact_size(egui::Vec2::splat(ui.available_width()), Sense::hover());
    let (ink, paper) = if ui.visuals().dark_mode {
        (
            Color32::from_rgb(20, 29, 54),
            Color32::from_rgb(151, 168, 207),
        )
    } else {
        (Color32::BLACK, Color32::WHITE)
    };
    ui.painter().rect_filled(card, 11, paper);
    // 每格占整数个物理像素。保留编码器提供的留白，圆角只画在外层。
    let scale = ui.pixels_per_point();
    let modules = qr.resolution_vec2().x;
    let pixels = (card.width() * scale / modules).floor().max(1.);
    let size = egui::Vec2::splat(modules * pixels / scale);
    egui::Image::new(qr)
        .tint(ink)
        .paint_at(ui, Rect::from_center_size(card.center(), size));
}

fn copy_action(lang: Text, copied: bool) -> (Icon, &'static str) {
    if copied {
        (Icon::Check, lang.t("链接已复制", "Link copied"))
    } else {
        (Icon::Copy, lang.t("复制邀请链接", "Copy invite link"))
    }
}

fn copy_button(ui: &mut Ui, lang: Text, copied: bool) -> bool {
    let p = colors(ui);
    let (icon, label) = copy_action(lang, copied);
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), 40.), Sense::click());
    accessible(ui, &response, label);
    let fill = if copied {
        p.green
    } else if response.hovered() || response.has_focus() {
        p.emphasized
    } else {
        p.accent
    };
    let ink = if ui.visuals().dark_mode {
        p.bg
    } else {
        Color32::WHITE
    };
    let painter = ui.painter();
    painter.rect_filled(rect, 9, fill);
    let text = painter.layout_no_wrap(label.into(), egui::FontId::proportional(13.), ink);
    let origin = rect.center() - text.size() * 0.5 + vec2(12., 0.);
    icon.paint(
        painter,
        egui::pos2(origin.x - 16., rect.center().y),
        18.,
        ink,
    );
    painter.galley(origin, text, ink);
    response
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .clicked()
}
