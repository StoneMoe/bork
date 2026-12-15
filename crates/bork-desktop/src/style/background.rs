use super::{Palette, colors};
use eframe::egui::{self, Color32, Mesh, Painter, Rect, Ui, pos2, vec2};

// 背景只有两个柔和的径向渐变。用少量顶点插值，避免按窗口大小重建纹理。
pub fn paint(ui: &Ui) {
    let rect = ui.max_rect();
    let p = colors(ui);
    let mut mesh = Mesh::default();
    const COLS: u32 = 32;
    const ROWS: u32 = 22;
    for y in 0..=ROWS {
        for x in 0..=COLS {
            let offset = vec2(x as f32 / COLS as f32, y as f32 / ROWS as f32) * rect.size();
            mesh.colored_vertex(rect.min + offset, background(p, rect.size(), offset));
            if x > 0 && y > 0 {
                let i = y * (COLS + 1) + x;
                mesh.add_triangle(i - COLS - 2, i - COLS - 1, i);
                mesh.add_triangle(i - COLS - 2, i, i - 1);
            }
        }
    }
    ui.painter().add(mesh);
}

fn background(p: Palette, size: egui::Vec2, at: egui::Vec2) -> Color32 {
    let t = ((at.x + at.y) / ((size.x + size.y) * 0.8)).min(1.);
    let mut color = p.start.lerp_to_gamma(p.end, t);
    for (x, y, radius, amount) in [(0.12, 0.92, 0.3, 0.07), (0.76, 0.28, 0.34, 0.12)] {
        let center = vec2(x, y) * size;
        let far = center.max(size - center).length();
        let distance = (at - center).length() / (radius * far);
        color = color.lerp_to_gamma(p.accent, (1. - distance).max(0.) * amount);
    }
    color
}

pub fn fade(painter: &Painter, rect: Rect, from: Color32, to: Color32, vertical: bool) {
    let mut mesh = Mesh::default();
    mesh.colored_vertex(rect.left_top(), from);
    mesh.colored_vertex(rect.right_top(), if vertical { from } else { to });
    mesh.colored_vertex(rect.right_bottom(), to);
    mesh.colored_vertex(rect.left_bottom(), if vertical { to } else { from });
    mesh.add_triangle(0, 1, 2);
    mesh.add_triangle(0, 2, 3);
    painter.add(mesh);
}

pub fn shell(ui: &Ui) -> Rect {
    let maximized = ui.input(|i| i.viewport().maximized == Some(true));
    let screen = ui.max_rect().shrink(if maximized { 0. } else { 12. });
    let half = (screen.width() * 0.5).min(640.);
    Rect::from_min_max(
        pos2(screen.center().x - half, screen.top()),
        pos2(screen.center().x + half, screen.bottom()),
    )
}
