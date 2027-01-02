// Пометки на снимке: стрелка, рамка, закраска. Общие для редактора снимка и просмотрщика.

use eframe::egui::{self, Color32, Pos2, Rect, Stroke, StrokeKind, vec2};

pub const RED: Color32 = Color32::from_rgb(230, 30, 30);
pub const LINE: f32 = 3.0; // толщина линий в экранных точках

#[derive(Clone, Copy, PartialEq)]
pub enum Tool {
    Arrow,
    Frame,
    Fill,
}

/// Кнопки выбора инструмента; выбранная подсвечена.
pub fn tool_buttons(ui: &mut egui::Ui, tool: &mut Tool) {
    for (t, label) in [(Tool::Arrow, "↗ Стрелка"), (Tool::Frame, "⬜ Рамка"), (Tool::Fill, "⬛ Закрасить")] {
        if ui.add(egui::Button::new(label).selected(*tool == t)).clicked() {
            *tool = t;
        }
    }
}

/// Одна пометка; в чьих координатах — решает тот, кто её хранит.
#[derive(Clone, Copy)]
pub struct Mark {
    pub tool: Tool,
    pub a: Pos2,
    pub b: Pos2,
}

/// Геометрия стрелки: конец древка и треугольник наконечника. `s` — масштаб.
fn arrow(a: Pos2, b: Pos2, s: f32) -> Option<(Pos2, [Pos2; 3])> {
    let v = b - a;
    let len = v.length();
    if len < 2.0 {
        return None;
    }
    let dir = v / len;
    let l = (16.0 * s).min(len * 0.6);
    let base = b - dir * l;
    let n = vec2(-dir.y, dir.x) * (l * 0.45);
    Some((base, [b, base + n, base - n]))
}

/// Рисует пометку на экране; `s` — множитель толщины линии и наконечника.
pub fn paint(p: &egui::Painter, m: &Mark, s: f32) {
    let rect = Rect::from_two_pos(m.a, m.b);
    match m.tool {
        Tool::Arrow => {
            if let Some((end, head)) = arrow(m.a, m.b, s) {
                p.line_segment([m.a, end], Stroke::new(LINE * s, RED));
                p.add(egui::Shape::convex_polygon(head.to_vec(), RED, Stroke::NONE));
            }
        }
        Tool::Frame => {
            p.rect_stroke(rect, 0, Stroke::new(LINE * s, RED), StrokeKind::Middle);
        }
        Tool::Fill => {
            p.rect_filled(rect, 0, Color32::BLACK);
        }
    }
}

/// Наносит пометки на картинку. `to_px` переводит координаты пометки в пиксели `img`,
/// `s` — множитель толщины линии и наконечника в пикселях.
pub fn bake(img: &mut image::RgbaImage, marks: &[Mark], to_px: impl Fn(Pos2) -> Pos2, s: f32) {
    use tiny_skia as ts;
    let (w, h) = img.dimensions();
    let Some(mut pm) = ts::PixmapMut::from_bytes(img, w, h) else { return };
    let id = ts::Transform::identity();
    let mut red = ts::Paint::default();
    red.set_color_rgba8(RED.r(), RED.g(), RED.b(), 255);
    red.anti_alias = true;
    let mut black = ts::Paint::default();
    black.set_color_rgba8(0, 0, 0, 255);
    let stroke = ts::Stroke {
        width: LINE * s,
        ..Default::default()
    };

    for m in marks {
        let (a, b) = (to_px(m.a), to_px(m.b));
        let rect = ts::Rect::from_ltrb(a.x.min(b.x), a.y.min(b.y), a.x.max(b.x), a.y.max(b.y));
        match m.tool {
            Tool::Arrow => {
                let Some((end, head)) = arrow(a, b, s) else { continue };
                let mut pb = ts::PathBuilder::new();
                pb.move_to(a.x, a.y);
                pb.line_to(end.x, end.y);
                if let Some(p) = pb.finish() {
                    pm.stroke_path(&p, &red, &stroke, id, None);
                }
                let mut pb = ts::PathBuilder::new();
                pb.move_to(head[0].x, head[0].y);
                pb.line_to(head[1].x, head[1].y);
                pb.line_to(head[2].x, head[2].y);
                pb.close();
                if let Some(p) = pb.finish() {
                    pm.fill_path(&p, &red, ts::FillRule::Winding, id, None);
                }
            }
            Tool::Frame => {
                if let Some(r) = rect {
                    let p = ts::PathBuilder::from_rect(r);
                    pm.stroke_path(&p, &red, &stroke, id, None);
                }
            }
            Tool::Fill => {
                if let Some(r) = rect {
                    pm.fill_rect(r, &black, id, None);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use eframe::egui::pos2;
    use image::{Rgba, RgbaImage};

    const WHITE: [u8; 4] = [255, 255, 255, 255];

    #[test]
    fn bake_fill_paints_black_rect_only_inside() {
        let mut img = RgbaImage::from_pixel(10, 10, Rgba(WHITE));
        let m = Mark { tool: Tool::Fill, a: pos2(2.0, 2.0), b: pos2(6.0, 6.0) };
        bake(&mut img, &[m], |p| p, 1.0);
        assert_eq!(img.get_pixel(3, 3).0, [0, 0, 0, 255]);
        assert_eq!(img.get_pixel(8, 8).0, WHITE);
    }

    #[test]
    fn bake_applies_coordinate_transform() {
        let mut img = RgbaImage::from_pixel(20, 20, Rgba(WHITE));
        let m = Mark { tool: Tool::Fill, a: pos2(1.0, 1.0), b: pos2(3.0, 3.0) };
        bake(&mut img, &[m], |p| pos2(p.x * 2.0 + 10.0, p.y * 2.0 + 10.0), 1.0);
        assert_eq!(img.get_pixel(13, 13).0, [0, 0, 0, 255]);
        assert_eq!(img.get_pixel(3, 3).0, WHITE);
    }

    #[test]
    fn bake_frame_line_width_follows_scale() {
        // рамка 10..40: при s=2 линия 6 px (7..13), при s=1 — 3 px (8.5..11.5)
        let red = |s: f32, x: u32| {
            let mut img = RgbaImage::from_pixel(50, 50, Rgba(WHITE));
            let m = Mark { tool: Tool::Frame, a: pos2(10.0, 10.0), b: pos2(40.0, 40.0) };
            bake(&mut img, &[m], |p| p, s);
            img.get_pixel(x, 25).0 == [230, 30, 30, 255]
        };
        assert!(red(2.0, 8) && !red(1.0, 8));
        assert!(red(1.0, 10));
    }

    #[test]
    fn bake_skips_degenerate_arrow() {
        let mut img = RgbaImage::from_pixel(10, 10, Rgba(WHITE));
        let m = Mark { tool: Tool::Arrow, a: pos2(5.0, 5.0), b: pos2(5.5, 5.0) };
        bake(&mut img, &[m], |p| p, 1.0);
        assert!(img.pixels().all(|p| p.0 == WHITE));
    }
}
