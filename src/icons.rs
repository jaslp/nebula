//! Iconos vectoriales dibujados con el pintor de egui (sin fuentes externas).
//! Cada icono se define en un cuadrado unidad y se escala al rectángulo dado.

use eframe::egui::{Color32, Painter, Pos2, Rect, Shape, Stroke, pos2};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[allow(dead_code)]
pub enum Icon {
    Plus,
    Folder,
    Play,
    Export,
    Wand,
    Brush,
    Eraser,
    Eye,
    EyeOff,
    Trash,
    Sliders,
    Layers,
    Histogram,
    ChevronRight,
    ChevronDown,
    Mountain,
    Image,
    Sky,
    Trails,
    Thermo,
    Sun,
    Palette,
}

fn arc(cx: f32, cy: f32, r: f32, a0: f32, a1: f32, n: usize) -> Vec<(f32, f32)> {
    (0..=n)
        .map(|i| {
            let a = a0 + (a1 - a0) * i as f32 / n as f32;
            (cx + r * a.cos(), cy + r * a.sin())
        })
        .collect()
}

pub fn paint(painter: &Painter, rect: Rect, icon: Icon, color: Color32) {
    let s = rect.width().min(rect.height());
    let p = |x: f32, y: f32| -> Pos2 {
        pos2(
            rect.left() + x * rect.width(),
            rect.top() + y * rect.height(),
        )
    };
    let stroke = Stroke::new((s * 0.09).max(1.3), color);
    let line = |pts: &[(f32, f32)]| {
        painter.add(Shape::line(
            pts.iter().map(|&(x, y)| p(x, y)).collect(),
            stroke,
        ));
    };
    let closed = |pts: &[(f32, f32)]| {
        painter.add(Shape::closed_line(
            pts.iter().map(|&(x, y)| p(x, y)).collect(),
            stroke,
        ));
    };
    let dot = |x: f32, y: f32, r: f32| {
        painter.circle_filled(p(x, y), r * s, color);
    };
    let ring = |x: f32, y: f32, r: f32| {
        painter.circle_stroke(p(x, y), r * s, stroke);
    };

    match icon {
        Icon::Plus => {
            line(&[(0.5, 0.2), (0.5, 0.8)]);
            line(&[(0.2, 0.5), (0.8, 0.5)]);
        }
        Icon::Folder => closed(&[
            (0.14, 0.28),
            (0.4, 0.28),
            (0.48, 0.38),
            (0.86, 0.38),
            (0.86, 0.8),
            (0.14, 0.8),
        ]),
        Icon::Play => {
            painter.add(Shape::convex_polygon(
                vec![p(0.3, 0.2), p(0.82, 0.5), p(0.3, 0.8)],
                color,
                Stroke::NONE,
            ));
        }
        Icon::Export => {
            line(&[(0.2, 0.56), (0.2, 0.82), (0.8, 0.82), (0.8, 0.56)]);
            line(&[(0.5, 0.64), (0.5, 0.16)]);
            line(&[(0.33, 0.33), (0.5, 0.16), (0.67, 0.33)]);
        }
        Icon::Wand => {
            line(&[(0.22, 0.82), (0.62, 0.42)]);
            line(&[(0.72, 0.14), (0.72, 0.4)]);
            line(&[(0.59, 0.27), (0.85, 0.27)]);
            dot(0.3, 0.26, 0.05);
            dot(0.82, 0.68, 0.05);
        }
        Icon::Brush => {
            line(&[(0.8, 0.18), (0.46, 0.54)]);
            dot(0.33, 0.68, 0.15);
        }
        Icon::Eraser => {
            closed(&[(0.18, 0.6), (0.52, 0.2), (0.84, 0.46), (0.52, 0.84)]);
            line(&[(0.36, 0.4), (0.68, 0.66)]);
        }
        Icon::Eye | Icon::EyeOff => {
            let top: Vec<(f32, f32)> = (0..=16)
                .map(|i| {
                    let t = i as f32 / 16.0;
                    (0.1 + 0.8 * t, 0.5 - 0.26 * (std::f32::consts::PI * t).sin())
                })
                .collect();
            let bottom: Vec<(f32, f32)> = (0..=16)
                .map(|i| {
                    let t = i as f32 / 16.0;
                    (0.1 + 0.8 * t, 0.5 + 0.26 * (std::f32::consts::PI * t).sin())
                })
                .collect();
            line(&top);
            line(&bottom);
            ring(0.5, 0.5, 0.11);
            if icon == Icon::EyeOff {
                line(&[(0.2, 0.82), (0.8, 0.18)]);
            }
        }
        Icon::Trash => {
            line(&[(0.18, 0.28), (0.82, 0.28)]);
            line(&[(0.4, 0.28), (0.4, 0.17), (0.6, 0.17), (0.6, 0.28)]);
            line(&[(0.27, 0.28), (0.32, 0.84), (0.68, 0.84), (0.73, 0.28)]);
            line(&[(0.5, 0.42), (0.5, 0.7)]);
        }
        Icon::Sliders => {
            for (y, x) in [(0.24, 0.66), (0.5, 0.34), (0.76, 0.58)] {
                line(&[(0.14, y), (0.86, y)]);
                dot(x, y, 0.09);
            }
        }
        Icon::Layers => {
            closed(&[(0.5, 0.16), (0.86, 0.36), (0.5, 0.56), (0.14, 0.36)]);
            line(&[(0.14, 0.52), (0.5, 0.72), (0.86, 0.52)]);
            line(&[(0.14, 0.68), (0.5, 0.88), (0.86, 0.68)]);
        }
        Icon::Histogram => {
            for (x, h) in [
                (0.2, 0.3),
                (0.35, 0.55),
                (0.5, 0.7),
                (0.65, 0.45),
                (0.8, 0.25),
            ] {
                line(&[(x, 0.84), (x, 0.84 - h)]);
            }
        }
        Icon::ChevronRight => line(&[(0.36, 0.2), (0.66, 0.5), (0.36, 0.8)]),
        Icon::ChevronDown => line(&[(0.2, 0.36), (0.5, 0.66), (0.8, 0.36)]),
        Icon::Mountain => {
            line(&[
                (0.08, 0.8),
                (0.36, 0.36),
                (0.54, 0.62),
                (0.68, 0.46),
                (0.92, 0.8),
            ]);
            line(&[(0.08, 0.8), (0.92, 0.8)]);
        }
        Icon::Image => {
            closed(&[(0.14, 0.2), (0.86, 0.2), (0.86, 0.8), (0.14, 0.8)]);
            line(&[
                (0.14, 0.7),
                (0.4, 0.46),
                (0.58, 0.64),
                (0.7, 0.54),
                (0.86, 0.7),
            ]);
            ring(0.7, 0.36, 0.06);
        }
        Icon::Sky => {
            dot(0.3, 0.3, 0.07);
            dot(0.7, 0.4, 0.1);
            dot(0.46, 0.72, 0.06);
            line(&[(0.14, 0.52), (0.26, 0.52)]);
            line(&[(0.76, 0.76), (0.88, 0.76)]);
        }
        Icon::Trails => {
            line(&arc(0.5, 0.9, 0.62, -2.6, -0.54, 18));
            line(&arc(0.5, 0.9, 0.42, -2.6, -0.54, 14));
            line(&arc(0.5, 0.9, 0.22, -2.6, -0.54, 10));
        }
        Icon::Thermo => {
            line(&[(0.5, 0.18), (0.5, 0.62)]);
            ring(0.5, 0.74, 0.14);
            line(&[(0.42, 0.18), (0.42, 0.58)]);
            line(&[(0.58, 0.18), (0.58, 0.58)]);
        }
        Icon::Sun => {
            ring(0.5, 0.5, 0.15);
            for i in 0..8 {
                let a = i as f32 * std::f32::consts::FRAC_PI_4;
                line(&[
                    (0.5 + 0.26 * a.cos(), 0.5 + 0.26 * a.sin()),
                    (0.5 + 0.38 * a.cos(), 0.5 + 0.38 * a.sin()),
                ]);
            }
        }
        Icon::Palette => {
            ring(0.5, 0.5, 0.36);
            dot(0.36, 0.42, 0.05);
            dot(0.56, 0.34, 0.05);
            dot(0.66, 0.54, 0.05);
            dot(0.42, 0.64, 0.05);
        }
    }
}
