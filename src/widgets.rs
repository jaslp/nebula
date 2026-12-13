//! Controles propios del tema zen: secciones plegables, botones, segmentados y
//! deslizadores con pista (opcionalmente en degradado).

use crate::icons::{self, Icon};
use crate::theme;
use eframe::egui::{
    self, Align2, Color32, CursorIcon, FontId, Rect, Response, Sense, Shape, Stroke, pos2, vec2,
};
use std::ops::RangeInclusive;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ButtonKind {
    Primary,
    Secondary,
}

#[derive(Clone, Copy)]
pub enum Track {
    Plain,
    Gradient(Color32, Color32),
}

fn icon_rect(center: egui::Pos2, size: f32) -> Rect {
    Rect::from_center_size(center, vec2(size, size))
}

/// Sección plegable con icono y chevron. El estado abierto/cerrado vive en la memoria de egui.
pub fn section(
    ui: &mut egui::Ui,
    id: &str,
    icon: Icon,
    title: &str,
    default_open: bool,
    body: impl FnOnce(&mut egui::Ui),
) {
    let key = ui.scope_id().with(("section", id));
    let mut open = ui.data_mut(|d| *d.get_temp_mut_or(key, default_open));
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), 32.0), Sense::click());
    let fill = if response.hovered() {
        theme::RAISED
    } else {
        theme::CARD
    };
    let painter = ui.painter();
    painter.rect_filled(rect, 9.0, fill);
    icons::paint(
        painter,
        icon_rect(rect.left_center() + vec2(18.0, 0.0), 16.0),
        icon,
        theme::ACCENT,
    );
    painter.text(
        rect.left_center() + vec2(36.0, 0.0),
        Align2::LEFT_CENTER,
        title,
        FontId::proportional(13.5),
        theme::TEXT,
    );
    icons::paint(
        painter,
        icon_rect(rect.right_center() - vec2(16.0, 0.0), 14.0),
        if open {
            Icon::ChevronDown
        } else {
            Icon::ChevronRight
        },
        theme::TEXT_DIM,
    );
    if response.clicked() {
        open = !open;
        ui.data_mut(|d| d.insert_temp(key, open));
    }
    if open {
        ui.add_space(4.0);
        ui.scope(|ui| {
            ui.spacing_mut().item_spacing.y = 8.0;
            body(ui);
        });
    }
    ui.add_space(10.0);
}

/// Texto pequeño y atenuado para ayudas.
pub fn hint(ui: &mut egui::Ui, text: impl Into<String>) {
    ui.label(
        egui::RichText::new(text.into())
            .size(11.5)
            .color(theme::TEXT_DIM),
    );
}

/// Icono pequeño seguido de un texto.
pub fn icon_label(ui: &mut egui::Ui, icon: Icon, text: &str) {
    ui.horizontal(|ui| {
        let (rect, _) = ui.allocate_exact_size(vec2(16.0, 16.0), Sense::hover());
        icons::paint(ui.painter(), rect, icon, theme::ACCENT);
        ui.label(egui::RichText::new(text).size(12.0).color(theme::TEXT_DIM));
    });
}

/// Botón a todo el ancho disponible.
pub fn button(
    ui: &mut egui::Ui,
    icon: Option<Icon>,
    label: &str,
    kind: ButtonKind,
    enabled: bool,
) -> Response {
    let width = ui.available_width();
    button_w(ui, icon, label, kind, enabled, width)
}

pub fn button_w(
    ui: &mut egui::Ui,
    icon: Option<Icon>,
    label: &str,
    kind: ButtonKind,
    enabled: bool,
    width: f32,
) -> Response {
    let sense = if enabled {
        Sense::click()
    } else {
        Sense::hover()
    };
    let (rect, response) = ui.allocate_exact_size(vec2(width, 34.0), sense);
    let hovered = enabled && response.hovered();
    let (fill, fg) = match (kind, enabled) {
        (ButtonKind::Primary, true) => (
            if hovered {
                theme::ACCENT_HOVER
            } else {
                theme::ACCENT
            },
            theme::BG_DEEP,
        ),
        (ButtonKind::Secondary, true) => (
            if hovered {
                theme::RAISED_HOVER
            } else {
                theme::RAISED
            },
            theme::TEXT,
        ),
        (_, false) => (theme::CARD, theme::TEXT_FAINT),
    };
    let painter = ui.painter();
    if kind == ButtonKind::Secondary || !enabled {
        painter.rect_filled(rect, 9.0, theme::BORDER);
        painter.rect_filled(rect.shrink(1.0), 8.0, fill);
    } else {
        painter.rect_filled(rect, 9.0, fill);
    }
    let mut text_x = 14.0;
    if let Some(icon) = icon {
        icons::paint(
            painter,
            icon_rect(rect.left_center() + vec2(22.0, 0.0), 16.0),
            icon,
            fg,
        );
        text_x = 40.0;
    }
    painter.text(
        rect.left_center() + vec2(text_x, 0.0),
        Align2::LEFT_CENTER,
        label,
        FontId::proportional(13.5),
        fg,
    );
    if enabled {
        response.on_hover_cursor(CursorIcon::PointingHand)
    } else {
        response
    }
}

/// Botón cuadrado solo con icono (barra de herramientas).
pub fn tool_button(
    ui: &mut egui::Ui,
    icon: Icon,
    tooltip: &str,
    selected: bool,
    enabled: bool,
) -> Response {
    let sense = if enabled {
        Sense::click()
    } else {
        Sense::hover()
    };
    let (rect, response) = ui.allocate_exact_size(vec2(34.0, 34.0), sense);
    let hovered = enabled && response.hovered();
    let fill = if selected {
        theme::ACCENT_DIM
    } else if hovered {
        theme::RAISED
    } else {
        Color32::TRANSPARENT
    };
    let fg = if !enabled {
        theme::TEXT_FAINT
    } else if selected {
        theme::ACCENT_HOVER
    } else {
        theme::TEXT
    };
    let painter = ui.painter();
    painter.rect_filled(rect, 9.0, fill);
    icons::paint(painter, icon_rect(rect.center(), 18.0), icon, fg);
    let response = response.on_hover_text(tooltip);
    if enabled {
        response.on_hover_cursor(CursorIcon::PointingHand)
    } else {
        response
    }
}

/// Separador vertical para la barra de herramientas.
pub fn vsep(ui: &mut egui::Ui) {
    let (rect, _) = ui.allocate_exact_size(vec2(1.0, 22.0), Sense::hover());
    ui.painter().rect_filled(rect, 0.0, theme::BORDER);
}

/// Control segmentado de anchos iguales. Devuelve el índice pulsado.
pub fn segmented(
    ui: &mut egui::Ui,
    items: &[(Option<Icon>, &str)],
    selected: usize,
) -> Option<usize> {
    let gap = 4.0;
    let n = items.len() as f32;
    let width = (ui.available_width() - gap * (n - 1.0)) / n;
    let mut clicked = None;
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = gap;
        for (i, (icon, label)) in items.iter().enumerate() {
            let (rect, response) = ui.allocate_exact_size(vec2(width, 30.0), Sense::click());
            let is_selected = i == selected;
            let fill = if is_selected {
                theme::ACCENT_DIM
            } else if response.hovered() {
                theme::RAISED
            } else {
                theme::CARD
            };
            let fg = if is_selected {
                theme::ACCENT_HOVER
            } else {
                theme::TEXT_DIM
            };
            let painter = ui.painter();
            painter.rect_filled(rect, 8.0, fill);
            let mut text_x = rect.center().x;
            let mut align = Align2::CENTER_CENTER;
            if let Some(icon) = icon {
                icons::paint(
                    painter,
                    icon_rect(rect.left_center() + vec2(16.0, 0.0), 14.0),
                    *icon,
                    fg,
                );
                text_x = rect.left() + 30.0;
                align = Align2::LEFT_CENTER;
            }
            painter.text(
                pos2(text_x, rect.center().y),
                align,
                *label,
                FontId::proportional(12.5),
                fg,
            );
            if response.clicked() {
                clicked = Some(i);
            }
        }
    });
    clicked
}

fn gradient_rail(painter: &egui::Painter, rail: Rect, a: Color32, b: Color32) {
    const N: usize = 24;
    let mut mesh = egui::Mesh::default();
    for i in 0..=N {
        let t = i as f32 / N as f32;
        let x = rail.left() + t * rail.width();
        let c = a.lerp_to_gamma(b, t);
        mesh.colored_vertex(pos2(x, rail.top()), c);
        mesh.colored_vertex(pos2(x, rail.bottom()), c);
    }
    for i in 0..N {
        let k = (i * 2) as u32;
        mesh.add_triangle(k, k + 1, k + 2);
        mesh.add_triangle(k + 1, k + 3, k + 2);
    }
    painter.add(Shape::mesh(mesh));
}

/// Deslizador con etiqueta, valor y pista. Doble clic restaura `default`.
/// Devuelve la `Response`; usa `.changed()`, `.dragged()` y `.drag_stopped()` como con `egui::Slider`.
pub fn slider(
    ui: &mut egui::Ui,
    label: &str,
    value: &mut f32,
    range: RangeInclusive<f32>,
    default: f32,
    decimals: usize,
    track: Track,
) -> Response {
    let step = 10f32.powi(-(decimals as i32));
    slider_step(ui, label, value, range, default, step, decimals, track)
}

/// Deslizador con paso explícito (Nebulb: Reducción 0.02, Densidad 25, etc.).
/// `decimals` controla solo el formato mostrado; `step` controla el granulado.
pub fn slider_step(
    ui: &mut egui::Ui,
    label: &str,
    value: &mut f32,
    range: RangeInclusive<f32>,
    default: f32,
    step: f32,
    decimals: usize,
    track: Track,
) -> Response {
    let (min, max) = (*range.start(), *range.end());
    let (rect, mut response) =
        ui.allocate_exact_size(vec2(ui.available_width(), 40.0), Sense::click_and_drag());
    let rail_l = rect.left() + 7.0;
    let rail_r = rect.right() - 7.0;
    let rail_y = rect.bottom() - 11.0;

    if (response.dragged() || response.is_pointer_button_down_on())
        && let Some(pos) = response.interact_pointer_pos()
    {
        let t = ((pos.x - rail_l) / (rail_r - rail_l)).clamp(0.0, 1.0);
        let raw = min + t * (max - min);
        let snapped = (raw / step).round() * step;
        let v = snapped.clamp(min, max);
        if (v - *value).abs() > f32::EPSILON {
            *value = v;
            response.mark_changed();
        }
    }
    if response.double_clicked() && (*value - default).abs() > f32::EPSILON {
        *value = default;
        response.mark_changed();
    }

    let modified = (*value - default).abs() > 1e-6;
    let active = response.hovered() || response.dragged();
    let painter = ui.painter();
    painter.text(
        rect.left_top() + vec2(2.0, 2.0),
        Align2::LEFT_TOP,
        label,
        FontId::proportional(12.5),
        theme::TEXT_DIM,
    );
    painter.text(
        rect.right_top() + vec2(-2.0, 2.0),
        Align2::RIGHT_TOP,
        format!("{:.*}", decimals, *value),
        FontId::proportional(12.5),
        if modified { theme::ACCENT } else { theme::TEXT },
    );

    let rail = Rect::from_min_max(pos2(rail_l, rail_y - 2.0), pos2(rail_r, rail_y + 2.0));
    let t = ((*value - min) / (max - min)).clamp(0.0, 1.0);
    let x = rail_l + t * (rail_r - rail_l);
    match track {
        Track::Plain => {
            painter.rect_filled(rail, 2.0, theme::RAISED);
            let zero_t = if min < 0.0 && max > 0.0 {
                -min / (max - min)
            } else {
                0.0
            };
            let x0 = rail_l + zero_t * (rail_r - rail_l);
            let fill =
                Rect::from_min_max(pos2(x.min(x0), rail.top()), pos2(x.max(x0), rail.bottom()));
            painter.rect_filled(fill, 2.0, theme::ACCENT);
        }
        Track::Gradient(a, b) => gradient_rail(painter, rail, a, b),
    }
    let radius = if active { 8.0 } else { 7.0 };
    painter.circle_filled(pos2(x, rail_y), radius, theme::TEXT);
    painter.circle_stroke(pos2(x, rail_y), radius, Stroke::new(2.0, theme::BG_DEEP));

    response.on_hover_cursor(CursorIcon::PointingHand)
}

/// Deslizador para enteros sin signo (radios de pincel).
pub fn slider_u32(
    ui: &mut egui::Ui,
    label: &str,
    value: &mut u32,
    range: RangeInclusive<u32>,
    default: u32,
) -> Response {
    let mut v = *value as f32;
    let response = slider(
        ui,
        label,
        &mut v,
        *range.start() as f32..=*range.end() as f32,
        default as f32,
        0,
        Track::Plain,
    );
    *value = v.round() as u32;
    response
}

/// Deslizador para valores `f64` (parámetros de tono). Solo escribe de vuelta si el
/// usuario cambió el valor, para no arrastrar redondeos de `f32`.
pub fn slider_f64(
    ui: &mut egui::Ui,
    label: &str,
    value: &mut f64,
    range: RangeInclusive<f64>,
    default: f64,
    decimals: usize,
    track: Track,
) -> Response {
    let mut v = *value as f32;
    let response = slider(
        ui,
        label,
        &mut v,
        *range.start() as f32..=*range.end() as f32,
        default as f32,
        decimals,
        track,
    );
    if response.changed() {
        *value = v as f64;
    }
    response
}
