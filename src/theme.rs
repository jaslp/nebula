//! Tema «zen» de Nebula: azul noche, acento azul acero suave y un tono arena.

use eframe::egui::{self, Color32, CornerRadius, FontFamily, FontId, Stroke, TextStyle};

pub const BG_DEEP: Color32 = Color32::from_rgb(13, 17, 24);
pub const PANEL: Color32 = Color32::from_rgb(19, 24, 33);
pub const CARD: Color32 = Color32::from_rgb(26, 32, 43);
pub const RAISED: Color32 = Color32::from_rgb(36, 44, 58);
pub const RAISED_HOVER: Color32 = Color32::from_rgb(46, 56, 73);
pub const BORDER: Color32 = Color32::from_rgb(44, 53, 68);

pub const TEXT: Color32 = Color32::from_rgb(220, 226, 235);
pub const TEXT_DIM: Color32 = Color32::from_rgb(140, 152, 170);
pub const TEXT_FAINT: Color32 = Color32::from_rgb(88, 100, 118);

pub const ACCENT: Color32 = Color32::from_rgb(122, 162, 214);
pub const ACCENT_HOVER: Color32 = Color32::from_rgb(152, 188, 232);
pub const ACCENT_DIM: Color32 = Color32::from_rgb(40, 62, 98);
pub const SAND: Color32 = Color32::from_rgb(217, 199, 163);
pub const ERROR: Color32 = Color32::from_rgb(230, 125, 120);

// Extremos de las pistas con degradado.
pub const COOL: Color32 = Color32::from_rgb(96, 140, 214);
pub const WARM: Color32 = Color32::from_rgb(232, 190, 96);
pub const GREEN: Color32 = Color32::from_rgb(96, 184, 120);
pub const MAGENTA: Color32 = Color32::from_rgb(196, 104, 184);
pub const MUTED: Color32 = Color32::from_rgb(110, 122, 140);

/// Aplica colores, esquinas, espaciado y tamaños de texto a todo el contexto.
pub fn apply(ctx: &egui::Context) {
    let active_theme = ctx.theme();
    let mut style = (*ctx.style_of(active_theme)).clone();

    let mut v = egui::Visuals::dark();
    v.panel_fill = PANEL;
    v.window_fill = CARD;
    v.extreme_bg_color = BG_DEEP;
    v.faint_bg_color = CARD;
    v.window_stroke = Stroke::new(1.0, BORDER);
    v.hyperlink_color = ACCENT;
    v.selection.bg_fill = ACCENT_DIM;
    v.selection.stroke = Stroke::new(1.0, ACCENT);
    v.window_corner_radius = CornerRadius::same(10);
    v.menu_corner_radius = CornerRadius::same(8);

    let radius = CornerRadius::same(7);
    v.widgets.noninteractive.corner_radius = radius;
    v.widgets.inactive.corner_radius = radius;
    v.widgets.hovered.corner_radius = radius;
    v.widgets.active.corner_radius = radius;
    v.widgets.open.corner_radius = radius;

    v.widgets.noninteractive.bg_fill = CARD;
    v.widgets.noninteractive.weak_bg_fill = CARD;
    v.widgets.noninteractive.bg_stroke = Stroke::new(1.0, BORDER);
    v.widgets.noninteractive.fg_stroke = Stroke::new(1.0, TEXT_DIM);

    v.widgets.inactive.bg_fill = RAISED;
    v.widgets.inactive.weak_bg_fill = RAISED;
    v.widgets.inactive.bg_stroke = Stroke::new(1.0, BORDER);
    v.widgets.inactive.fg_stroke = Stroke::new(1.0, TEXT);

    v.widgets.hovered.bg_fill = RAISED_HOVER;
    v.widgets.hovered.weak_bg_fill = RAISED_HOVER;
    v.widgets.hovered.bg_stroke = Stroke::new(1.0, ACCENT_DIM);
    v.widgets.hovered.fg_stroke = Stroke::new(1.0, TEXT);

    v.widgets.active.bg_fill = ACCENT_DIM;
    v.widgets.active.weak_bg_fill = ACCENT_DIM;
    v.widgets.active.bg_stroke = Stroke::new(1.0, ACCENT);
    v.widgets.active.fg_stroke = Stroke::new(1.0, ACCENT_HOVER);

    v.widgets.open.bg_fill = RAISED;
    v.widgets.open.weak_bg_fill = RAISED;
    style.visuals = v;

    style.spacing.item_spacing = egui::vec2(8.0, 7.0);
    style.spacing.button_padding = egui::vec2(10.0, 6.0);
    style.spacing.interact_size.y = 26.0;

    style.text_styles.insert(
        TextStyle::Heading,
        FontId::new(17.0, FontFamily::Proportional),
    );
    style
        .text_styles
        .insert(TextStyle::Body, FontId::new(13.5, FontFamily::Proportional));
    style.text_styles.insert(
        TextStyle::Button,
        FontId::new(13.5, FontFamily::Proportional),
    );
    style.text_styles.insert(
        TextStyle::Small,
        FontId::new(11.5, FontFamily::Proportional),
    );

    ctx.set_style_of(active_theme, style);
}
