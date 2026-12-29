//! 纯几何线性图标：不依赖 emoji 或图标字体，统一 1.5px 线宽。

use eframe::egui::{
    self, Color32, CornerRadius, Pos2, Rect, Sense, Shape, Stroke, StrokeKind, Vec2,
};

use crate::theme;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Icon {
    Play,
    Pause,
    Stop,
    Undo,
    Redo,
    Select,
    Pencil,
    Split,
    Plus,
    Save,
    Fit,
    Check,
    Reset,
    Eye,
    EyeOff,
}

pub fn draw_icon(painter: &egui::Painter, rect: Rect, icon: Icon, color: Color32) {
    let c = rect.center();
    let s = rect.width().min(rect.height()) / 18.0;
    let st = Stroke::new(1.5 * s.max(0.8), color);
    let pt = |x: f32, y: f32| Pos2::new(c.x + x * s, c.y + y * s);
    match icon {
        Icon::Play => {
            let pts = vec![pt(-4.5, -6.5), pt(6.0, 0.0), pt(-4.5, 6.5)];
            painter.add(Shape::convex_polygon(pts, color, Stroke::NONE));
        }
        Icon::Pause => {
            painter.line_segment([pt(-3.2, -6.0), pt(-3.2, 6.0)], Stroke::new(2.4 * s, color));
            painter.line_segment([pt(3.2, -6.0), pt(3.2, 6.0)], Stroke::new(2.4 * s, color));
        }
        Icon::Stop => {
            painter.rect_filled(
                Rect::from_center_size(c, Vec2::splat(9.5 * s)),
                CornerRadius::same(1),
                color,
            );
        }
        Icon::Undo | Icon::Redo => {
            let dir = if icon == Icon::Undo { 1.0 } else { -1.0 };
            let mut arc = Vec::new();
            for i in 0..=18 {
                let a = 0.25 + (i as f32 / 18.0) * 3.6;
                arc.push(Pos2::new(
                    c.x + dir * (3.8 * a.cos()) * s,
                    c.y - 1.0 * s + (3.8 * a.sin()) * s,
                ));
            }
            painter.add(Shape::line(arc, st));
            let end_a = 3.85f32;
            let tip = Pos2::new(
                c.x + dir * (3.8 * end_a.cos()) * s,
                c.y - 1.0 * s + (3.8 * end_a.sin()) * s,
            );
            painter.line_segment([tip, tip + Vec2::new(-dir * 4.2 * s, -2.8 * s)], st);
            painter.line_segment([tip, tip + Vec2::new(dir * 0.6 * s, -4.6 * s)], st);
        }
        Icon::Select => {
            let pts = vec![
                pt(-4.5, -6.5),
                pt(-4.5, 5.5),
                pt(-1.4, 2.6),
                pt(1.2, 6.4),
                pt(3.4, 5.2),
                pt(0.9, 1.5),
                pt(5.0, 1.5),
            ];
            painter.add(Shape::closed_line(pts, st));
        }
        Icon::Pencil => {
            painter.add(Shape::line(
                vec![
                    pt(-5.5, 5.5),
                    pt(-5.0, 2.8),
                    pt(3.5, -5.7),
                    pt(5.8, -3.4),
                    pt(-2.8, 5.2),
                    pt(-5.5, 5.5),
                ],
                st,
            ));
            painter.line_segment([pt(2.2, -4.4), pt(4.5, -2.1)], st);
        }
        Icon::Split => {
            painter.rect_stroke(
                Rect::from_center_size(pt(0.0, 0.0), Vec2::new(13.0 * s, 11.0 * s)),
                CornerRadius::same(1),
                st,
                StrokeKind::Inside,
            );
            theme::dashed_line(
                painter,
                pt(0.0, -8.0),
                pt(0.0, 8.0),
                Stroke::new(1.4, color),
                2.0,
                1.8,
            );
            painter.add(Shape::line(
                vec![pt(-3.5, -5.5), pt(-6.5, -5.5), pt(-6.5, -3.0)],
                st,
            ));
            painter.add(Shape::line(
                vec![pt(3.5, 5.5), pt(6.5, 5.5), pt(6.5, 3.0)],
                st,
            ));
        }
        Icon::Plus => {
            painter.line_segment([pt(-5.5, 0.0), pt(5.5, 0.0)], st);
            painter.line_segment([pt(0.0, -5.5), pt(0.0, 5.5)], st);
        }
        Icon::Save => {
            painter.rect_stroke(
                Rect::from_center_size(c, Vec2::new(12.5 * s, 12.5 * s)),
                CornerRadius::same(1),
                st,
                StrokeKind::Inside,
            );
            painter.rect_stroke(
                Rect::from_min_size(pt(-3.2, -6.2), Vec2::new(6.4 * s, 4.2 * s)),
                CornerRadius::ZERO,
                st,
                StrokeKind::Inside,
            );
            painter.line_segment([pt(-3.0, 2.0), pt(3.0, 2.0)], st);
            painter.line_segment([pt(-3.0, 4.8), pt(3.0, 4.8)], st);
        }
        Icon::Fit => {
            painter.add(Shape::line(
                vec![pt(-7.0, -2.5), pt(-7.0, -6.5), pt(-3.0, -6.5)],
                st,
            ));
            painter.add(Shape::line(
                vec![pt(3.0, -6.5), pt(7.0, -6.5), pt(7.0, -2.5)],
                st,
            ));
            painter.add(Shape::line(
                vec![pt(-7.0, 2.5), pt(-7.0, 6.5), pt(-3.0, 6.5)],
                st,
            ));
            painter.add(Shape::line(
                vec![pt(3.0, 6.5), pt(7.0, 6.5), pt(7.0, 2.5)],
                st,
            ));
        }
        Icon::Check => {
            painter.add(Shape::line(
                vec![pt(-5.0, 0.2), pt(-1.6, 3.6), pt(5.2, -3.8)],
                Stroke::new(1.8 * s, color),
            ));
        }
        Icon::Reset => {
            let mut arc = Vec::new();
            for i in 0..=20 {
                let a = -0.5 + (i as f32 / 20.0) * 5.0;
                arc.push(Pos2::new(c.x + 5.8 * s * a.cos(), c.y + 5.8 * s * a.sin()));
            }
            painter.add(Shape::line(arc, st));
            painter.add(Shape::line(
                vec![pt(5.2, -6.5), pt(5.8, -1.0), pt(0.8, -2.5)],
                st,
            ));
        }
        Icon::Eye | Icon::EyeOff => {
            let mut upper = Vec::new();
            let mut lower = Vec::new();
            for i in 0..=10 {
                let t = i as f32 / 10.0;
                let x = -7.5 + 15.0 * t;
                let h = (1.0 - (2.0 * t - 1.0).powi(2)).sqrt() * 4.4;
                upper.push(pt(x, -h));
                lower.push(pt(x, h));
            }
            painter.add(Shape::line(upper, st));
            painter.add(Shape::line(lower, st));
            painter.circle_stroke(c, 2.2 * s, st);
            if icon == Icon::EyeOff {
                painter.line_segment([pt(-7.2, -7.2), pt(7.2, 7.2)], st);
            }
        }
    }
}

pub fn icon_button(
    ui: &mut egui::Ui,
    icon: Icon,
    tooltip: &str,
    enabled: bool,
    active: bool,
) -> egui::Response {
    let size = Vec2::new(28.0, 26.0);
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    let response = response.on_hover_text(tooltip);
    if ui.is_rect_visible(rect) {
        let bg = if active {
            Color32::from_rgb(48, 58, 79)
        } else if enabled && response.hovered() {
            Color32::from_rgb(43, 53, 72)
        } else {
            Color32::TRANSPARENT
        };
        let border = if active {
            Stroke::new(1.0, theme::HUMAN_GOLD_DIM)
        } else if enabled && response.hovered() {
            Stroke::new(1.0, theme::BORDER_CONTROL)
        } else {
            Stroke::NONE
        };
        if bg != Color32::TRANSPARENT {
            ui.painter().rect_filled(rect, CornerRadius::same(4), bg);
        }
        if border != Stroke::NONE {
            ui.painter()
                .rect_stroke(rect, CornerRadius::same(4), border, StrokeKind::Inside);
        }
        let color = if !enabled {
            theme::TEXT_MUTED.gamma_multiply(0.6)
        } else if active {
            theme::HUMAN_GOLD
        } else {
            theme::TEXT_SECONDARY
        };
        let icon_rect = Rect::from_center_size(rect.center(), Vec2::splat(17.0));
        draw_icon(ui.painter(), icon_rect, icon, color);
    }
    response
}
