use crate::style::{colors, pixel_stroke};
use eframe::egui::{
    self, Color32, Painter, Pos2, Rect, Response, Sense, Stroke, StrokeKind, Ui, vec2,
};

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Icon {
    Add,
    History,
    Join,
    Back,
    Forward,
    Close,
    CloseWindow,
    Minimize,
    Maximize,
    Restore,
    Copy,
    Invite,
    Check,
    Cross,
    Settings,
    Keyboard,
    Warning,
    Download,
    Mic,
    Speaker,
    Silent,
    Share,
    #[cfg(windows)]
    Display,
    #[cfg(windows)]
    Window,
    File,
    Folder,
    Expand,
    Shrink,
}

impl Icon {
    pub fn paint(self, painter: &Painter, center: Pos2, size: f32, color: Color32) {
        let scale = size / 24.;
        let point = |x: f32, y: f32| center + vec2(x - 12., y - 12.) * scale;
        let weight = match self {
            Self::Minimize | Self::Maximize | Self::Restore | Self::CloseWindow | Self::Close => {
                1.5
            }
            Self::Add | Self::Join | Self::History | Self::File | Self::Share | Self::Invite => 1.6,
            Self::Check => 2.4,
            Self::Cross => 2.2,
            _ => 1.7,
        };
        let stroke = pixel_stroke(painter, weight * scale, color);
        let line = |path: &[(f32, f32)]| {
            if let &[(x1, y1), (x2, y2)] = path {
                painter.line_segment([point(x1, y1), point(x2, y2)], stroke);
                return;
            }
            let points = path.iter().map(|&(x, y)| point(x, y)).collect();
            paint_path(painter, points, stroke);
        };
        let rect = |l, t, r, b, radius: f32| {
            painter.rect_stroke(
                Rect::from_min_max(point(l, t), point(r, b)),
                radius * scale,
                stroke,
                StrokeKind::Middle,
            );
        };
        use Icon::*;
        match self {
            Add => {
                line(&[(12., 5.), (12., 19.)]);
                line(&[(5., 12.), (19., 12.)]);
            }
            History => {
                let points = (0..=24)
                    .map(|i| {
                        let (sin, cos) =
                            (std::f32::consts::PI * (1. - 1.75 * i as f32 / 24.)).sin_cos();
                        point(12. + cos * 7.5, 12. + sin * 7.5)
                    })
                    .collect();
                painter.line(points, stroke);
                line(&[(4.5, 4.5), (4.5, 9.), (9., 9.)]);
                line(&[(12., 8.), (12., 12.5), (15., 14.3)]);
            }
            Join => {
                line(&[(14., 5.), (19., 5.), (19., 19.), (14., 19.)]);
                line(&[(5., 12.), (15., 12.)]);
                line(&[(11., 8.), (15., 12.), (11., 16.)]);
            }
            Back => {
                line(&[(5., 12.), (19., 12.)]);
                line(&[(12., 5.), (5., 12.), (12., 19.)]);
            }
            Forward => line(&[(9., 6.), (15., 12.), (9., 18.)]),
            Close | CloseWindow | Cross => {
                line(&[(7., 7.), (17., 17.)]);
                line(&[(7., 17.), (17., 7.)]);
            }
            Minimize => line(&[(6., 17.), (18., 17.)]),
            Maximize => rect(6.5, 6.5, 17.5, 17.5, 1.),
            Restore => {
                rect(4., 8., 16., 20., 1.);
                line(&[(8., 8.), (8., 4.), (20., 4.), (20., 16.), (16., 16.)]);
            }
            Copy => {
                rect(8.5, 8.5, 19.5, 19.5, 2.);
                line(&[
                    (6.5, 16.5),
                    (5., 16.),
                    (4.5, 14.5),
                    (4.5, 6.5),
                    (5., 5.),
                    (6.5, 4.5),
                    (14.5, 4.5),
                    (16., 5.),
                    (16.5, 6.5),
                ]);
            }
            Invite => {
                line(&[(7.5, 7.5), (12., 3.), (16.5, 7.5)]);
                line(&[(12., 3.), (12., 15.)]);
                line(&[
                    (5., 11.),
                    (5., 19.),
                    (5.5, 20.5),
                    (7., 21.),
                    (17., 21.),
                    (18.5, 20.5),
                    (19., 19.),
                    (19., 11.),
                ]);
            }
            Check => line(&[(5., 12.5), (9.5, 17.), (19., 7.5)]),
            Settings => {
                for (x, y) in [(14., 7.), (6., 17.)] {
                    line(&[(4., y), (x, y)]);
                    line(&[(x + 4., y), (20., y)]);
                    line(&[(x, y - 3.), (x, y + 3.)]);
                }
            }
            Keyboard => {
                rect(2., 5., 22., 19., 2.);
                for y in [9., 12.] {
                    for x in [6., 10., 14., 18.] {
                        painter.circle_filled(point(x, y), scale, color);
                    }
                }
                line(&[(8., 15.), (16., 15.)]);
            }
            Warning => {
                line(&[(12., 4.5), (20., 19.), (4., 19.), (12., 4.5)]);
                line(&[(12., 9.), (12., 13.5)]);
                painter.circle_filled(point(12., 16.5), scale, color);
            }
            Download => {
                line(&[(12., 3.), (12., 14.)]);
                line(&[(7., 9.), (12., 14.), (17., 9.)]);
                line(&[(4., 15.), (4., 20.), (20., 20.), (20., 15.)]);
            }
            Mic => {
                rect(9., 3., 15., 14., 3.);
                let curve = (0..=12)
                    .map(|i| {
                        let (sin, cos) = (std::f32::consts::PI * i as f32 / 12.).sin_cos();
                        point(12. + cos * 5.5, 11.5 + sin * 5.5)
                    })
                    .collect();
                painter.line(curve, stroke);
                line(&[(12., 17.), (12., 21.)]);
                line(&[(9., 21.), (15., 21.)]);
            }
            Speaker | Silent => {
                line(&[
                    (11., 5.),
                    (6.5, 9.),
                    (3., 9.),
                    (3., 15.),
                    (6.5, 15.),
                    (11., 19.),
                    (11., 5.),
                ]);
                if matches!(self, Speaker) {
                    line(&[(15., 9.), (16., 10.), (16.5, 12.), (16., 14.), (15., 15.)]);
                    line(&[
                        (17.5, 6.5),
                        (19., 8.),
                        (20., 10.),
                        (20.3, 12.),
                        (20., 14.),
                        (19., 16.),
                        (17.5, 17.5),
                    ]);
                }
            }
            Share => {
                rect(3., 4., 21., 17., 2.);
                line(&[(12., 17.), (12., 21.)]);
                line(&[(8., 21.), (16., 21.)]);
                line(&[(9., 10.), (12., 7.), (15., 10.)]);
                line(&[(12., 7.), (12., 13.)]);
            }
            #[cfg(windows)]
            Display => {
                rect(2., 4., 22., 17., 2.);
                line(&[(12., 17.), (12., 21.)]);
                line(&[(8., 21.), (16., 21.)]);
            }
            #[cfg(windows)]
            Window => {
                rect(2., 4., 22., 20., 2.);
                line(&[(2., 9.), (22., 9.)]);
            }
            Folder => {
                line(&[
                    (3., 7.),
                    (3., 5.5),
                    (4.5, 4.),
                    (9., 4.),
                    (11.5, 6.5),
                    (19.5, 6.5),
                    (21., 8.),
                    (21., 18.5),
                    (19.5, 20.),
                    (4.5, 20.),
                    (3., 18.5),
                    (3., 7.),
                ]);
                line(&[(3., 10.), (21., 10.)]);
            }
            File => {
                line(&[
                    (6., 3.),
                    (14., 3.),
                    (18., 7.),
                    (18., 21.),
                    (6., 21.),
                    (6., 3.),
                ]);
                line(&[(14., 3.), (14., 8.), (19., 8.)]);
                line(&[(9., 14.), (15., 14.)]);
                line(&[(12., 11.), (12., 17.)]);
            }
            Expand | Shrink => {
                for (x, y) in [(-1., -1.), (-1., 1.), (1., -1.), (1., 1.)] {
                    let (a, b) = if matches!(self, Expand) {
                        (9., 3.)
                    } else {
                        (3., 9.)
                    };
                    line(&[
                        (12. + x * a, 12. + y * b),
                        (12. + x * a, 12. + y * a),
                        (12. + x * b, 12. + y * a),
                    ]);
                }
            }
        }
    }

    pub fn button(self, ui: &mut Ui, label: &str) -> Response {
        self.tinted(ui, label, colors(ui).muted)
    }

    pub fn tinted(self, ui: &mut Ui, label: &str, color: Color32) -> Response {
        self.sized(ui, label, color, 36., 19.)
    }

    pub fn sized(self, ui: &mut Ui, label: &str, color: Color32, side: f32, size: f32) -> Response {
        let p = colors(ui);
        let (rect, r) = ui.allocate_exact_size(vec2(side, side), Sense::click());
        accessible(ui, &r, label);
        let hover = r.hovered() || r.has_focus();
        let mut ink = color;
        if hover {
            let (fill, fg, radius) = match self {
                Icon::CloseWindow => (p.solid_danger, Color32::WHITE, 0),
                Icon::Restore | Icon::Maximize | Icon::Minimize => {
                    (p.accent.gamma_multiply(0.08), p.strong, 0)
                }
                Icon::Close => (p.accent.gamma_multiply(0.07), p.strong, 7),
                Icon::Back if side == 36. => (p.danger.gamma_multiply(0.08), p.danger, 8),
                _ => (p.accent.gamma_multiply(0.08), p.strong, 8),
            };
            ui.painter().rect_filled(rect, radius, fill);
            ink = fg;
        }
        self.paint(ui.painter(), rect.center(), size, ink);
        r.on_hover_text(label)
            .on_hover_cursor(egui::CursorIcon::PointingHand)
    }
}

// egui 只会自动对齐独立线段。折线中只对齐水平和垂直笔画，保留斜线和弧线的形状。
fn paint_path(painter: &Painter, mut points: Vec<Pos2>, stroke: Stroke) {
    let closed = points.first() == points.last();
    let segments = points.len() - 1;
    if closed {
        points.pop();
    }
    let pixels = painter.pixels_per_point();
    for i in 0..segments {
        let j = (i + 1) % points.len();
        if points[i].x == points[j].x {
            stroke.round_center_to_pixel(pixels, &mut points[i].x);
            points[j].x = points[i].x;
        }
        if points[i].y == points[j].y {
            stroke.round_center_to_pixel(pixels, &mut points[i].y);
            points[j].y = points[i].y;
        }
    }
    if closed {
        painter.add(egui::Shape::closed_line(points, stroke));
    } else {
        painter.line(points, stroke);
    }
}

pub fn accessible(ui: &Ui, response: &Response, name: &str) {
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, ui.is_enabled(), name));
}
