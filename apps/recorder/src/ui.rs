//! eframe/egui user interface for Ferncove Recorder.
//!
//! The visual language follows `design/README.md`: warm paper background, pine
//! green primary actions, terracotta recording accent, one primary action per
//! screen, plain everyday words.

use std::sync::Arc;

use chrono::Datelike;
use eframe::egui::{
    self, Align, Color32, CornerRadius, FontFamily, FontId, Id, Layout, Margin, Pos2, Rect,
    RichText, Sense, Stroke, StrokeKind, Vec2,
};

use crate::app::{App, Phase, Screen};
use crate::bundle::{human_bytes, human_duration, DATA_GRANT, PRIVACY, THIRD_PARTY};
use crate::export::ExportResult;
use crate::model::SessionRecord;
use crate::paths::{open_in_explorer, reveal_in_explorer};

// ---------------------------------------------------------------------------
// Palette
// ---------------------------------------------------------------------------

const PAPER: Color32 = Color32::from_rgb(0xFA, 0xF8, 0xF3);
const SURFACE: Color32 = Color32::from_rgb(0xFF, 0xFF, 0xFF);
const SAND: Color32 = Color32::from_rgb(0xF1, 0xED, 0xE4);
const SAND2: Color32 = Color32::from_rgb(0xEC, 0xE8, 0xDE);
const LINE: Color32 = Color32::from_rgb(0xE4, 0xDF, 0xD3);
const LINE_STRONG: Color32 = Color32::from_rgb(0xCC, 0xC5, 0xB5);
const INK: Color32 = Color32::from_rgb(0x1C, 0x26, 0x21);
const INK2: Color32 = Color32::from_rgb(0x3F, 0x4D, 0x46);
const INK3: Color32 = Color32::from_rgb(0x5F, 0x6D, 0x66);
const ACCENT: Color32 = Color32::from_rgb(0x23, 0x5C, 0x43);
const ACCENT_HOVER: Color32 = Color32::from_rgb(0x1C, 0x4C, 0x37);
const ACCENT_PRESS: Color32 = Color32::from_rgb(0x16, 0x3E, 0x2D);
const ACCENT_SOFT: Color32 = Color32::from_rgb(0xE6, 0xF0, 0xEA);
const ACCENT_INK: Color32 = Color32::from_rgb(0x17, 0x40, 0x2F);
const ACCENT_LINE: Color32 = Color32::from_rgb(0xC9, 0xDD, 0xD0);
const CREAM: Color32 = Color32::from_rgb(0xF8, 0xF2, 0xE2);
const FOCUS: Color32 = Color32::from_rgb(0x2E, 0x6B, 0x50);
const OK: Color32 = Color32::from_rgb(0x1B, 0x6E, 0x45);
const OK_BG: Color32 = Color32::from_rgb(0xE7, 0xF3, 0xEC);
const OK_LINE: Color32 = Color32::from_rgb(0xBF, 0xDC, 0xCB);
const WARN: Color32 = Color32::from_rgb(0x8A, 0x52, 0x10);
const WARN_BG: Color32 = Color32::from_rgb(0xFB, 0xF1, 0xE1);
const WARN_LINE: Color32 = Color32::from_rgb(0xEA, 0xD4, 0xB0);
const ERR: Color32 = Color32::from_rgb(0xA2, 0x3A, 0x32);
const ERR_BG: Color32 = Color32::from_rgb(0xFB, 0xEA, 0xE7);
const ERR_LINE: Color32 = Color32::from_rgb(0xEF, 0xC9, 0xC4);
const INFO: Color32 = Color32::from_rgb(0x39, 0x59, 0x7A);
const INFO_BG: Color32 = Color32::from_rgb(0xEA, 0xF1, 0xF6);
const INFO_LINE: Color32 = Color32::from_rgb(0xC9, 0xDA, 0xE8);
const INFO_INK: Color32 = Color32::from_rgb(0x2C, 0x48, 0x63);
const REC: Color32 = Color32::from_rgb(0xAE, 0x44, 0x2E);
const REC_DOT: Color32 = Color32::from_rgb(0xC2, 0x54, 0x3A);
const REC_BG: Color32 = Color32::from_rgb(0xFB, 0xED, 0xE9);
const REC_LINE: Color32 = Color32::from_rgb(0xEF, 0xC7, 0xBC);
const HERO_A: Color32 = Color32::from_rgb(0x21, 0x57, 0x3F);
const HERO_B: Color32 = Color32::from_rgb(0x1B, 0x49, 0x35);
const HERO_TEXT: Color32 = Color32::from_rgb(0xD5, 0xE4, 0xDA);
const HERO_TITLE: Color32 = Color32::from_rgb(0xFC, 0xFA, 0xF5);

// ---------------------------------------------------------------------------
// Fonts and style
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq, Eq)]
enum Weight {
    Regular,
    Semi,
    Bold,
}

fn fam(w: Weight) -> FontFamily {
    match w {
        Weight::Regular => FontFamily::Proportional,
        Weight::Semi => FontFamily::Name(Arc::from("semibold")),
        Weight::Bold => FontFamily::Name(Arc::from("bold")),
    }
}

fn rich(text: impl Into<String>, size: f32, w: Weight, color: Color32) -> RichText {
    RichText::new(text.into())
        .font(FontId::new(size, fam(w)))
        .color(color)
}

pub fn install_fonts(ctx: &egui::Context) {
    let mut fonts = egui::FontDefinitions::default();
    let fallback = fonts
        .families
        .get(&FontFamily::Proportional)
        .cloned()
        .unwrap_or_default();
    let regular = std::fs::read("C:\\Windows\\Fonts\\segoeui.ttf").ok();
    if let Some(regular) = regular {
        let semibold = std::fs::read("C:\\Windows\\Fonts\\seguisb.ttf")
            .or_else(|_| std::fs::read("C:\\Windows\\Fonts\\segoeuib.ttf"))
            .unwrap_or_else(|_| regular.clone());
        let bold = std::fs::read("C:\\Windows\\Fonts\\segoeuib.ttf").unwrap_or_else(|_| semibold.clone());
        fonts
            .font_data
            .insert("segoe".into(), Arc::new(egui::FontData::from_owned(regular)));
        fonts
            .font_data
            .insert("segoe-sb".into(), Arc::new(egui::FontData::from_owned(semibold)));
        fonts
            .font_data
            .insert("segoe-b".into(), Arc::new(egui::FontData::from_owned(bold)));
        let mut prop = vec!["segoe".to_string()];
        prop.extend(fallback.iter().cloned());
        let mut semi = vec!["segoe-sb".to_string(), "segoe".to_string()];
        semi.extend(fallback.iter().cloned());
        let mut bold_list = vec![
            "segoe-b".to_string(),
            "segoe-sb".to_string(),
            "segoe".to_string(),
        ];
        bold_list.extend(fallback.iter().cloned());
        fonts.families.insert(FontFamily::Proportional, prop);
        fonts
            .families
            .insert(FontFamily::Name(Arc::from("semibold")), semi);
        fonts
            .families
            .insert(FontFamily::Name(Arc::from("bold")), bold_list);
    } else {
        fonts
            .families
            .insert(FontFamily::Name(Arc::from("semibold")), fallback.clone());
        fonts
            .families
            .insert(FontFamily::Name(Arc::from("bold")), fallback);
    }
    ctx.set_fonts(fonts);
}

pub fn install_style(ctx: &egui::Context) {
    ctx.options_mut(|o| {
        o.theme_preference = egui::ThemePreference::Light;
    });
    let mut visuals = egui::Visuals::light();
    visuals.panel_fill = PAPER;
    visuals.window_fill = SURFACE;
    visuals.extreme_bg_color = SURFACE;
    visuals.faint_bg_color = SAND;
    visuals.code_bg_color = SAND;
    visuals.override_text_color = Some(INK2);
    visuals.hyperlink_color = ACCENT_INK;
    visuals.selection.bg_fill = ACCENT_SOFT;
    visuals.selection.stroke = Stroke::new(1.0_f32, ACCENT_INK);
    visuals.widgets.noninteractive.bg_fill = PAPER;
    visuals.widgets.noninteractive.weak_bg_fill = PAPER;
    visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0_f32, LINE);
    visuals.widgets.noninteractive.fg_stroke = Stroke::new(1.0_f32, INK2);
    visuals.widgets.noninteractive.corner_radius = CornerRadius::same(8);
    visuals.widgets.inactive.bg_fill = SURFACE;
    visuals.widgets.inactive.weak_bg_fill = SURFACE;
    visuals.widgets.inactive.bg_stroke = Stroke::new(1.0_f32, LINE_STRONG);
    visuals.widgets.inactive.fg_stroke = Stroke::new(1.0_f32, INK);
    visuals.widgets.inactive.corner_radius = CornerRadius::same(8);
    visuals.widgets.hovered.bg_fill = SURFACE;
    visuals.widgets.hovered.weak_bg_fill = Color32::from_rgb(0xFB, 0xF9, 0xF4);
    visuals.widgets.hovered.bg_stroke = Stroke::new(1.0_f32, ACCENT);
    visuals.widgets.hovered.fg_stroke = Stroke::new(1.0_f32, INK);
    visuals.widgets.hovered.corner_radius = CornerRadius::same(8);
    visuals.widgets.active.bg_fill = SURFACE;
    visuals.widgets.active.weak_bg_fill = SURFACE;
    visuals.widgets.active.bg_stroke = Stroke::new(1.5_f32, ACCENT);
    visuals.widgets.active.fg_stroke = Stroke::new(1.0_f32, INK);
    visuals.widgets.active.corner_radius = CornerRadius::same(8);
    visuals.widgets.open.bg_fill = SURFACE;
    visuals.widgets.open.weak_bg_fill = SURFACE;
    visuals.widgets.open.bg_stroke = Stroke::new(1.0_f32, ACCENT);
    visuals.widgets.open.fg_stroke = Stroke::new(1.0_f32, INK);
    visuals.widgets.open.corner_radius = CornerRadius::same(8);
    ctx.set_visuals(visuals);
    ctx.style_mut(|s| {
        s.spacing.item_spacing = Vec2::new(8.0, 8.0);
        s.spacing.button_padding = Vec2::new(12.0, 6.0);
        s.spacing.interact_size = Vec2::new(36.0, 36.0);
        s.text_styles.clear();
        s.text_styles
            .insert(egui::TextStyle::Body, FontId::new(14.0, FontFamily::Proportional));
        s.text_styles
            .insert(egui::TextStyle::Button, FontId::new(13.5, fam(Weight::Semi)));
        s.text_styles
            .insert(egui::TextStyle::Small, FontId::new(12.0, FontFamily::Proportional));
        s.text_styles
            .insert(egui::TextStyle::Heading, FontId::new(20.0, fam(Weight::Bold)));
        s.text_styles
            .insert(egui::TextStyle::Monospace, FontId::new(12.0, FontFamily::Monospace));
    });
}

// ---------------------------------------------------------------------------
// Small painted primitives: icons, logo, illustrations
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Icon {
    Check,
    X,
    Plus,
    Play,
    Alert,
    Info,
    Folder,
    Lock,
    Trash,
    Shield,
    Export,
    Stop,
    ArrowLeft,
    ArrowRight,
    Dot,
    Tray,
    World,
}

fn paint_icon(painter: &egui::Painter, icon: Icon, rect: Rect, color: Color32) {
    let w = rect.width().min(rect.height());
    let sw = (w * 0.115).clamp(1.3, 2.4);
    let stroke = Stroke::new(sw, color);
    let p = |x: f32, y: f32| {
        Pos2::new(
            rect.left() + x * rect.width(),
            rect.top() + y * rect.height(),
        )
    };
    let line = |pts: &[(f32, f32)]| {
        painter.add(egui::Shape::line(
            pts.iter().map(|(x, y)| p(*x, *y)).collect(),
            stroke,
        ));
    };
    let closed = |pts: &[(f32, f32)]| {
        painter.add(egui::Shape::closed_line(
            pts.iter().map(|(x, y)| p(*x, *y)).collect(),
            stroke,
        ));
    };
    match icon {
        Icon::Check => line(&[(0.16, 0.54), (0.4, 0.78), (0.84, 0.26)]),
        Icon::X => {
            line(&[(0.22, 0.22), (0.78, 0.78)]);
            line(&[(0.78, 0.22), (0.22, 0.78)]);
        }
        Icon::Plus => {
            line(&[(0.5, 0.18), (0.5, 0.82)]);
            line(&[(0.18, 0.5), (0.82, 0.5)]);
        }
        Icon::Play => {
            painter.add(egui::Shape::convex_polygon(
                vec![p(0.28, 0.16), p(0.86, 0.5), p(0.28, 0.84)],
                color,
                Stroke::NONE,
            ));
        }
        Icon::Stop => {
            painter.rect_filled(
                Rect::from_min_max(p(0.22, 0.22), p(0.78, 0.78)),
                CornerRadius::same((w * 0.1) as u8),
                color,
            );
        }
        Icon::Alert => {
            closed(&[(0.5, 0.14), (0.9, 0.82), (0.1, 0.82)]);
            line(&[(0.5, 0.4), (0.5, 0.6)]);
            painter.circle_filled(p(0.5, 0.72), sw * 0.75, color);
        }
        Icon::Info => {
            painter.circle_stroke(p(0.5, 0.5), w * 0.37, stroke);
            line(&[(0.5, 0.46), (0.5, 0.7)]);
            painter.circle_filled(p(0.5, 0.31), sw * 0.75, color);
        }
        Icon::Folder => {
            line(&[
                (0.1, 0.82),
                (0.1, 0.28),
                (0.42, 0.28),
                (0.5, 0.4),
                (0.9, 0.4),
                (0.9, 0.82),
                (0.1, 0.82),
            ]);
        }
        Icon::Lock => {
            painter.rect_stroke(
                Rect::from_min_max(p(0.2, 0.46), p(0.8, 0.86)),
                CornerRadius::same((w * 0.08) as u8),
                stroke,
                StrokeKind::Middle,
            );
            line(&[
                (0.32, 0.46),
                (0.32, 0.34),
                (0.4, 0.22),
                (0.5, 0.18),
                (0.6, 0.22),
                (0.68, 0.34),
                (0.68, 0.46),
            ]);
        }
        Icon::Trash => {
            line(&[(0.18, 0.28), (0.82, 0.28)]);
            line(&[(0.4, 0.28), (0.4, 0.18), (0.6, 0.18), (0.6, 0.28)]);
            line(&[(0.26, 0.28), (0.31, 0.84), (0.69, 0.84), (0.74, 0.28)]);
            line(&[(0.42, 0.4), (0.44, 0.72)]);
            line(&[(0.58, 0.4), (0.56, 0.72)]);
        }
        Icon::Shield => {
            closed(&[
                (0.5, 0.12),
                (0.84, 0.24),
                (0.84, 0.5),
                (0.7, 0.72),
                (0.5, 0.86),
                (0.3, 0.72),
                (0.16, 0.5),
                (0.16, 0.24),
            ]);
        }
        Icon::Export => {
            line(&[(0.16, 0.56), (0.16, 0.84), (0.84, 0.84), (0.84, 0.56)]);
            line(&[(0.5, 0.68), (0.5, 0.18)]);
            line(&[(0.3, 0.38), (0.5, 0.18), (0.7, 0.38)]);
        }
        Icon::ArrowLeft => {
            line(&[(0.72, 0.5), (0.28, 0.5)]);
            line(&[(0.46, 0.3), (0.26, 0.5), (0.46, 0.7)]);
        }
        Icon::ArrowRight => {
            line(&[(0.28, 0.5), (0.72, 0.5)]);
            line(&[(0.54, 0.3), (0.74, 0.5), (0.54, 0.7)]);
        }
        Icon::Dot => {
            painter.circle_filled(p(0.5, 0.5), w * 0.32, color);
        }
        Icon::Tray => {
            line(&[(0.12, 0.62), (0.12, 0.84), (0.88, 0.84), (0.88, 0.62)]);
            line(&[
                (0.12, 0.62),
                (0.28, 0.62),
                (0.36, 0.72),
                (0.64, 0.72),
                (0.72, 0.62),
                (0.88, 0.62),
            ]);
        }
        Icon::World => {
            closed(&[
                (0.5, 0.12),
                (0.86, 0.32),
                (0.86, 0.68),
                (0.5, 0.88),
                (0.14, 0.68),
                (0.14, 0.32),
            ]);
            line(&[(0.14, 0.32), (0.5, 0.5), (0.86, 0.32)]);
            line(&[(0.5, 0.5), (0.5, 0.88)]);
        }
    }
}

fn icon(ui: &mut egui::Ui, ic: Icon, size: f32, color: Color32) {
    let (rect, _) = ui.allocate_exact_size(Vec2::splat(size), Sense::hover());
    paint_icon(ui.painter(), ic, rect, color);
}

fn icon_button(ui: &mut egui::Ui, ic: Icon, icon_size: f32, box_size: f32, color: Color32) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(Vec2::splat(box_size), Sense::click());
    let painter = ui.painter();
    if resp.hovered() {
        painter.rect_filled(
            rect,
            CornerRadius::same((box_size * 0.25) as u8),
            Color32::from_rgba_unmultiplied(28, 38, 33, 16),
        );
    }
    paint_icon(painter, ic, Rect::from_center_size(rect.center(), Vec2::splat(icon_size)), color);
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
}

fn paint_logo(painter: &egui::Painter, rect: Rect) {
    let r = CornerRadius::same((rect.width() * 0.28) as u8);
    painter.rect_filled(rect, r, ACCENT);
    let p = |x: f32, y: f32| {
        Pos2::new(
            rect.left() + x * rect.width(),
            rect.top() + y * rect.height(),
        )
    };
    // stem
    painter.line_segment([p(0.5, 0.8), p(0.5, 0.44)], Stroke::new(rect.width() * 0.08, CREAM));
    // leaves
    painter.add(egui::Shape::convex_polygon(
        vec![p(0.5, 0.54), p(0.36, 0.4), p(0.2, 0.38), p(0.24, 0.52), p(0.4, 0.58)],
        CREAM,
        Stroke::NONE,
    ));
    painter.add(egui::Shape::convex_polygon(
        vec![p(0.5, 0.48), p(0.6, 0.28), p(0.8, 0.22), p(0.78, 0.4), p(0.62, 0.5)],
        CREAM,
        Stroke::NONE,
    ));
}

fn logo(ui: &mut egui::Ui, size: f32) {
    let (rect, _) = ui.allocate_exact_size(Vec2::splat(size), Sense::hover());
    paint_logo(ui.painter(), rect);
}

fn paint_block_sprout(painter: &egui::Painter, rect: Rect) {
    let w = rect.width();
    let h = rect.height();
    let p = |x: f32, y: f32| Pos2::new(rect.left() + x * w, rect.top() + y * h);
    // sun
    painter.circle_filled(p(0.84, 0.2), w * 0.075, Color32::from_rgba_unmultiplied(0xF5, 0xDF, 0xAE, 230));
    // shadow
    painter.add(egui::Shape::ellipse_filled(
        p(0.5, 0.9),
        Vec2::new(w * 0.3, h * 0.055),
        Color32::from_rgba_unmultiplied(8, 20, 14, 70),
    ));
    // isometric block
    let top = Color32::from_rgb(0xF3, 0xE6, 0xC8);
    let left = Color32::from_rgb(0xD9, 0xC5, 0x9C);
    let right = Color32::from_rgb(0xC4, 0xAD, 0x82);
    let c_top = p(0.5, 0.42);
    let c_left = p(0.22, 0.54);
    let c_right = p(0.78, 0.54);
    let c_bottom = p(0.5, 0.66);
    let c_left_b = p(0.22, 0.78);
    let c_right_b = p(0.78, 0.78);
    let c_bottom_b = p(0.5, 0.9);
    painter.add(egui::Shape::convex_polygon(vec![c_top, c_right, c_bottom, c_left], top, Stroke::NONE));
    painter.add(egui::Shape::convex_polygon(vec![c_left, c_bottom, c_bottom_b, c_left_b], left, Stroke::NONE));
    painter.add(egui::Shape::convex_polygon(vec![c_bottom, c_right, c_right_b, c_bottom_b], right, Stroke::NONE));
    // little grass blocks on top
    painter.add(egui::Shape::convex_polygon(
        vec![p(0.22, 0.54), p(0.34, 0.47), p(0.5, 0.54), p(0.38, 0.61)],
        Color32::from_rgb(0x8F, 0xB8, 0x96),
        Stroke::NONE,
    ));
    painter.add(egui::Shape::convex_polygon(
        vec![p(0.5, 0.54), p(0.64, 0.46), p(0.78, 0.54), p(0.64, 0.62)],
        Color32::from_rgb(0x7D, 0xA9, 0x86),
        Stroke::NONE,
    ));
    // sprout
    let stem = Stroke::new(w * 0.028, Color32::from_rgb(0x2F, 0x6B, 0x4F));
    painter.line_segment([p(0.5, 0.48), p(0.5, 0.28)], stem);
    let leaf = Color32::from_rgb(0x3E, 0x8A, 0x64);
    painter.add(egui::Shape::ellipse_filled(
        p(0.38, 0.3),
        Vec2::new(w * 0.095, h * 0.055),
        leaf,
    ));
    painter.add(egui::Shape::ellipse_filled(
        p(0.62, 0.24),
        Vec2::new(w * 0.1, h * 0.058),
        Color32::from_rgb(0x58, 0xA3, 0x7B),
    ));
}

fn paint_meadow(painter: &egui::Painter, rect: Rect) {
    let painter = painter.with_clip_rect(rect);
    let w = rect.width();
    let h = rect.height();
    let p = |x: f32, y: f32| Pos2::new(rect.left() + x * w, rect.top() + y * h);
    // sun
    painter.circle_filled(p(0.78, 0.18), w * 0.09, Color32::from_rgba_unmultiplied(0xF3, 0xDD, 0xA8, 170));
    // hills
    painter.add(egui::Shape::ellipse_filled(
        p(0.3, 0.86),
        Vec2::new(w * 0.62, h * 0.34),
        Color32::from_rgba_unmultiplied(0x9F, 0xC7, 0xB0, 150),
    ));
    painter.add(egui::Shape::ellipse_filled(
        p(0.8, 0.92),
        Vec2::new(w * 0.55, h * 0.3),
        Color32::from_rgba_unmultiplied(0x86, 0xB6, 0x9B, 150),
    ));
    // blocky trees
    let trunk = Color32::from_rgba_unmultiplied(0x6E, 0x8F, 0x7A, 190);
    let crown = Color32::from_rgba_unmultiplied(0x55, 0x8C, 0x6C, 190);
    for (x, base, scale) in [(0.24, 0.72, 1.0), (0.62, 0.78, 0.8)] {
        let s = w * 0.11 * scale;
        let bx = rect.left() + x * w;
        let by = rect.top() + base * h;
        painter.rect_filled(Rect::from_min_size(Pos2::new(bx - s * 0.1, by), Vec2::new(s * 0.2, s * 0.55)), CornerRadius::same(1), trunk);
        painter.rect_filled(Rect::from_min_size(Pos2::new(bx - s * 0.5, by - s * 0.9), Vec2::new(s, s * 0.95)), CornerRadius::same((s * 0.16) as u8), crown);
        painter.rect_filled(Rect::from_min_size(Pos2::new(bx - s * 0.32, by - s * 1.25), Vec2::new(s * 0.64, s * 0.5)), CornerRadius::same((s * 0.14) as u8), crown);
    }
    // pond
    painter.add(egui::Shape::ellipse_filled(
        p(0.46, 0.94),
        Vec2::new(w * 0.2, h * 0.07),
        Color32::from_rgba_unmultiplied(0xA9, 0xCF, 0xD9, 170),
    ));
}

// ---------------------------------------------------------------------------
// Typography and layout helpers
// ---------------------------------------------------------------------------

fn text(ui: &mut egui::Ui, s: &str, size: f32, w: Weight, color: Color32) -> egui::Response {
    ui.add(egui::Label::new(rich(s, size, w, color)).selectable(false))
}

fn wrap_text(ui: &mut egui::Ui, s: &str, size: f32, w: Weight, color: Color32) -> egui::Response {
    ui.add(
        egui::Label::new(rich(s, size, w, color))
            .wrap()
            .selectable(false),
    )
}

fn sh_rest() -> egui::epaint::Shadow {
    egui::epaint::Shadow {
        offset: [0, 1],
        blur: 3,
        spread: 0,
        color: Color32::from_rgba_unmultiplied(28, 38, 33, 20),
    }
}

fn sh_float() -> egui::epaint::Shadow {
    egui::epaint::Shadow {
        offset: [0, 10],
        blur: 24,
        spread: 0,
        color: Color32::from_rgba_unmultiplied(16, 32, 26, 44),
    }
}

fn sh_dialog() -> egui::epaint::Shadow {
    egui::epaint::Shadow {
        offset: [0, 12],
        blur: 34,
        spread: 0,
        color: Color32::from_rgba_unmultiplied(16, 32, 26, 64),
    }
}

fn card_frame() -> egui::Frame {
    egui::Frame::new()
        .fill(SURFACE)
        .stroke(Stroke::new(1.0_f32, LINE))
        .corner_radius(14)
        .inner_margin(Margin::same(16))
        .shadow(sh_rest())
}

fn centered<R>(
    ui: &mut egui::Ui,
    max_w: f32,
    add: impl FnOnce(&mut egui::Ui) -> R,
) -> R {
    let avail = ui.available_width();
    let w = avail.min(max_w);
    let pad = ((avail - w) * 0.5).max(0.0);
    ui.horizontal(|ui| {
        ui.add_space(pad);
        ui.vertical(|ui| {
            ui.set_width(w);
            ui.set_max_width(w);
            add(ui)
        })
        .inner
    })
    .inner
}

// ---------------------------------------------------------------------------
// Widgets
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq, Eq)]
enum Btn {
    Primary,
    Secondary,
    Ghost,
    QuietDanger,
    Danger,
    DangerOutline,
    Light,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum BtnSize {
    Sm,
    Md,
    Lg,
}

fn btn_metrics(size: BtnSize) -> (f32, f32, f32, f32, f32) {
    match size {
        BtnSize::Sm => (30.0, 12.5, 10.0, 8.0, 14.0),
        BtnSize::Md => (36.0, 13.5, 14.0, 10.0, 16.0),
        BtnSize::Lg => (42.0, 14.0, 18.0, 11.0, 16.0),
    }
}

fn button_width(ui: &egui::Ui, label: &str, size: BtnSize, icon_: Option<Icon>) -> f32 {
    let (_, fs, pad, _, isz) = btn_metrics(size);
    let font = FontId::new(fs, fam(Weight::Semi));
    let measure = ui.painter().layout_no_wrap(label.to_string(), font, INK);
    let icon_w = if icon_.is_some() { isz + 6.0 } else { 0.0 };
    measure.size().x + pad * 2.0 + icon_w
}

/// A single right-aligned row that never expands to the parent's full height.
fn right_row(ui: &mut egui::Ui, height: f32, add: impl FnOnce(&mut egui::Ui)) {
    let w = ui.available_width();
    ui.allocate_ui_with_layout(
        Vec2::new(w, height),
        Layout::right_to_left(Align::Center),
        |ui| add(ui),
    );
}

fn paint_button(
    ui: &mut egui::Ui,
    label: &str,
    kind: Btn,
    size: BtnSize,
    icon_: Option<Icon>,
    enabled: bool,
    width_override: Option<f32>,
) -> egui::Response {
    let (h, fs, pad, rad, isz) = btn_metrics(size);
    let font = FontId::new(fs, fam(Weight::Semi));
    let measure = ui.painter().layout_no_wrap(label.to_string(), font.clone(), INK);
    let icon_w = if icon_.is_some() { isz + 6.0 } else { 0.0 };
    let natural = measure.size().x + pad * 2.0 + icon_w;
    let width = width_override.map(|w| w.max(natural)).unwrap_or(natural);
    let sense = if enabled { Sense::click() } else { Sense::hover() };
    let (rect, mut resp) = ui.allocate_exact_size(Vec2::new(width, h), sense);

    let (bg, border, fg) = if !enabled {
        (SAND2, Color32::from_rgb(0xDD, 0xD7, 0xCA), Color32::from_rgb(0x5C, 0x69, 0x62))
    } else {
        let hovered = resp.hovered();
        let down = resp.is_pointer_button_down_on();
        match kind {
            Btn::Primary => (
                if down { ACCENT_PRESS } else if hovered { ACCENT_HOVER } else { ACCENT },
                ACCENT,
                Color32::WHITE,
            ),
            Btn::Secondary => (
                if down { SAND } else if hovered { Color32::from_rgb(0xFB, 0xF9, 0xF4) } else { SURFACE },
                LINE_STRONG,
                INK,
            ),
            Btn::Ghost => (
                if down { SAND } else if hovered { Color32::from_rgba_unmultiplied(28, 38, 33, 14) } else { Color32::TRANSPARENT },
                Color32::TRANSPARENT,
                INK2,
            ),
            Btn::QuietDanger => (
                if down { ERR_BG } else if hovered { ERR_BG } else { Color32::TRANSPARENT },
                Color32::TRANSPARENT,
                ERR,
            ),
            Btn::Danger => (
                if down { Color32::from_rgb(0x86, 0x2E, 0x28) } else if hovered { Color32::from_rgb(0x93, 0x33, 0x2C) } else { ERR },
                ERR,
                Color32::WHITE,
            ),
            Btn::DangerOutline => (
                if hovered { ERR_BG } else { SURFACE },
                ERR_LINE,
                ERR,
            ),
            Btn::Light => (
                if down { Color32::from_rgb(0xE9, 0xE4, 0xD3) } else if hovered { Color32::WHITE } else { CREAM },
                if hovered { Color32::WHITE } else { CREAM },
                ACCENT_INK,
            ),
        }
    };
    let radius = CornerRadius::same(rad as u8);
    let painter = ui.painter().clone();
    if bg != Color32::TRANSPARENT {
        painter.rect_filled(rect, radius, bg);
    }
    if border != Color32::TRANSPARENT && kind != Btn::Primary && kind != Btn::Light && kind != Btn::Danger {
        painter.rect_stroke(rect, radius, Stroke::new(1.0_f32, border), StrokeKind::Inside);
    }
    if enabled {
        resp = resp.on_hover_cursor(egui::CursorIcon::PointingHand);
    }
    if resp.has_focus() {
        painter.rect_stroke(
            rect.expand(2.0),
            CornerRadius::same((rad + 2.0) as u8),
            Stroke::new(1.5_f32, FOCUS),
            StrokeKind::Outside,
        );
    }
    let galley = ui.painter().layout_no_wrap(label.to_string(), font, fg);
    let total = galley.size().x + icon_w;
    let start_x = rect.center().x - total * 0.5;
    if let Some(ic) = icon_ {
        let ir = Rect::from_center_size(
            Pos2::new(start_x + isz * 0.5, rect.center().y),
            Vec2::splat(isz),
        );
        paint_icon(&painter, ic, ir, fg);
    }
    painter.galley(
        Pos2::new(start_x + icon_w, rect.center().y - galley.size().y * 0.5),
        galley,
        fg,
    );
    resp
}

fn button(ui: &mut egui::Ui, label: &str, kind: Btn, size: BtnSize, icon_: Option<Icon>, enabled: bool) -> egui::Response {
    paint_button(ui, label, kind, size, icon_, enabled, None)
}

fn button_wide(ui: &mut egui::Ui, label: &str, kind: Btn, size: BtnSize, icon_: Option<Icon>, enabled: bool) -> egui::Response {
    let w = ui.available_width();
    paint_button(ui, label, kind, size, icon_, enabled, Some(w))
}

fn link_button(ui: &mut egui::Ui, label: &str, size: f32) -> egui::Response {
    let font = FontId::new(size, fam(Weight::Semi));
    let measure = ui.painter().layout_no_wrap(label.to_string(), font.clone(), ACCENT_INK);
    let (rect, resp) = ui.allocate_exact_size(measure.size() + Vec2::new(0.0, 2.0), Sense::click());
    let color = if resp.hovered() { ACCENT } else { ACCENT_INK };
    let galley = ui.painter().layout_no_wrap(label.to_string(), font, color);
    let pos = Pos2::new(rect.left(), rect.center().y - galley.size().y * 0.5);
    let painter = ui.painter();
    painter.line_segment(
        [
            Pos2::new(rect.left(), rect.bottom() - 1.0),
            Pos2::new(rect.right(), rect.bottom() - 1.0),
        ],
        Stroke::new(1.0_f32, Color32::from_rgba_unmultiplied(35, 92, 67, 130)),
    );
    painter.galley(pos, galley, color);
    if resp.has_focus() {
        painter.rect_stroke(
            rect.expand(2.0),
            CornerRadius::same(4),
            Stroke::new(1.5_f32, FOCUS),
            StrokeKind::Outside,
        );
    }
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
}

fn back_button(ui: &mut egui::Ui, label: &str) -> egui::Response {
    let font = FontId::new(12.5, fam(Weight::Semi));
    let measure = ui.painter().layout_no_wrap(label.to_string(), font.clone(), INK2);
    let w = measure.size().x + 18.0 + 4.0;
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(w, 26.0), Sense::click());
    let color = if resp.hovered() { INK } else { INK2 };
    let painter = ui.painter();
    if resp.hovered() {
        painter.rect_filled(rect, CornerRadius::same(8), Color32::from_rgba_unmultiplied(28, 38, 33, 14));
    }
    paint_icon(painter, Icon::ArrowLeft, Rect::from_center_size(Pos2::new(rect.left() + 11.0, rect.center().y), Vec2::splat(13.0)), color);
    let galley = ui.painter().layout_no_wrap(label.to_string(), font, color);
    painter.galley(Pos2::new(rect.left() + 21.0, rect.center().y - galley.size().y * 0.5), galley, color);
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
}

fn checkbox_box(ui: &mut egui::Ui, checked: bool) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(Vec2::splat(20.0), Sense::click());
    let painter = ui.painter();
    let (bg, border) = if checked {
        (ACCENT, ACCENT)
    } else if resp.hovered() {
        (SURFACE, ACCENT)
    } else {
        (SURFACE, Color32::from_rgb(0x97, 0xA3, 0x9C))
    };
    painter.rect_filled(rect, CornerRadius::same(6), bg);
    painter.rect_stroke(rect, CornerRadius::same(6), Stroke::new(1.5_f32, border), StrokeKind::Inside);
    if checked {
        paint_icon(painter, Icon::Check, rect.shrink(3.0), Color32::WHITE);
    }
    if resp.has_focus() {
        painter.rect_stroke(rect.expand(2.0), CornerRadius::same(8), Stroke::new(1.5_f32, FOCUS), StrokeKind::Outside);
    }
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
}

#[derive(Clone, Copy, PartialEq, Eq)]
#[allow(dead_code)]
enum ChipKind {
    Neutral,
    Ok,
    Warn,
    Err,
    Rec,
    Info,
    Plain,
}

fn chip(ui: &mut egui::Ui, label: &str, kind: ChipKind, ic: Option<Icon>) -> egui::Response {
    let (bg, border, fg) = match kind {
        ChipKind::Neutral => (SAND2, Color32::TRANSPARENT, INK2),
        ChipKind::Ok => (OK_BG, OK_LINE, OK),
        ChipKind::Warn => (WARN_BG, WARN_LINE, WARN),
        ChipKind::Err => (ERR_BG, ERR_LINE, ERR),
        ChipKind::Rec => (REC_BG, REC_LINE, REC),
        ChipKind::Info => (INFO_BG, INFO_LINE, INFO),
        ChipKind::Plain => (SURFACE, LINE, INK2),
    };
    let font = FontId::new(12.0, fam(Weight::Semi));
    let measure = ui.painter().layout_no_wrap(label.to_string(), font.clone(), fg);
    let iw = if ic.is_some() { 13.0 + 5.0 } else { 0.0 };
    let width = measure.size().x + 20.0 + iw;
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(width, 24.0), Sense::hover());
    let painter = ui.painter();
    painter.rect_filled(rect, CornerRadius::same(12), bg);
    if border != Color32::TRANSPARENT {
        painter.rect_stroke(rect, CornerRadius::same(12), Stroke::new(1.0_f32, border), StrokeKind::Inside);
    }
    let start_x = rect.center().x - (measure.size().x + iw) * 0.5;
    if let Some(icon_) = ic {
        paint_icon(
            painter,
            icon_,
            Rect::from_center_size(Pos2::new(start_x + 6.5, rect.center().y), Vec2::splat(13.0)),
            fg,
        );
    }
    let galley = ui.painter().layout_no_wrap(label.to_string(), font, fg);
    painter.galley(
        Pos2::new(start_x + iw, rect.center().y - galley.size().y * 0.5),
        galley,
        fg,
    );
    resp
}

fn nav_tab(ui: &mut egui::Ui, label: &str, active: bool) -> egui::Response {
    let font = FontId::new(12.5, fam(Weight::Semi));
    let measure = ui.painter().layout_no_wrap(label.to_string(), font.clone(), INK);
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(measure.size().x + 24.0, 30.0), Sense::click());
    let painter = ui.painter();
    let (bg, fg) = if active {
        (ACCENT_SOFT, ACCENT_INK)
    } else if resp.hovered() {
        (Color32::from_rgba_unmultiplied(28, 38, 33, 14), INK)
    } else {
        (Color32::TRANSPARENT, INK2)
    };
    if bg != Color32::TRANSPARENT {
        painter.rect_filled(rect, CornerRadius::same(8), bg);
    }
    let galley = ui.painter().layout_no_wrap(label.to_string(), font, fg);
    painter.galley(
        Pos2::new(rect.center().x - galley.size().x * 0.5, rect.center().y - galley.size().y * 0.5),
        galley,
        fg,
    );
    if resp.has_focus() {
        painter.rect_stroke(rect.expand(2.0), CornerRadius::same(10), Stroke::new(1.5_f32, FOCUS), StrokeKind::Outside);
    }
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
}

fn filter_tab(ui: &mut egui::Ui, label: &str, count: usize, active: bool) -> egui::Response {
    let text_full = format!("{label} {count}");
    let font = FontId::new(12.5, fam(Weight::Semi));
    let measure = ui.painter().layout_no_wrap(text_full.clone(), font.clone(), INK);
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(measure.size().x + 20.0, 28.0), Sense::click());
    let painter = ui.painter();
    let (bg, fg) = if active {
        (ACCENT_SOFT, ACCENT_INK)
    } else if resp.hovered() {
        (Color32::from_rgba_unmultiplied(28, 38, 33, 12), INK)
    } else {
        (Color32::TRANSPARENT, INK2)
    };
    if bg != Color32::TRANSPARENT {
        painter.rect_filled(rect, CornerRadius::same(8), bg);
    }
    let galley = ui.painter().layout_no_wrap(text_full, font, fg);
    painter.galley(
        Pos2::new(rect.center().x - galley.size().x * 0.5, rect.center().y - galley.size().y * 0.5),
        galley,
        fg,
    );
    if resp.has_focus() {
        painter.rect_stroke(rect.expand(2.0), CornerRadius::same(10), Stroke::new(1.5_f32, FOCUS), StrokeKind::Outside);
    }
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
}

fn icon_tile(ui: &mut egui::Ui, size: f32, fill: Color32, border: Option<Color32>, ic: Icon, fg: Color32, icon_size: f32) {
    let (rect, _) = ui.allocate_exact_size(Vec2::splat(size), Sense::hover());
    let rad = CornerRadius::same(((size * 0.24).min(14.0)) as u8);
    let painter = ui.painter();
    painter.rect_filled(rect, rad, fill);
    if let Some(b) = border {
        painter.rect_stroke(rect, rad, Stroke::new(1.0_f32, b), StrokeKind::Inside);
    }
    paint_icon(painter, ic, Rect::from_center_size(rect.center(), Vec2::splat(icon_size)), fg);
}

fn avatar(ui: &mut egui::Ui, name: &str, size: f32) {
    let (rect, _) = ui.allocate_exact_size(Vec2::splat(size), Sense::hover());
    let painter = ui.painter();
    painter.circle_filled(rect.center(), size * 0.5, ACCENT_SOFT);
    let letter = name
        .chars()
        .find(|c| !c.is_whitespace())
        .map(|c| c.to_uppercase().to_string())
        .unwrap_or_else(|| "?".into());
    let font = FontId::new(size * 0.44, fam(Weight::Bold));
    let galley = painter.layout_no_wrap(letter, font, ACCENT_INK);
    painter.galley(
        Pos2::new(rect.center().x - galley.size().x * 0.5, rect.center().y - galley.size().y * 0.5),
        galley,
        ACCENT_INK,
    );
}

fn world_thumb(ui: &mut egui::Ui, size: f32) {
    let (rect, _) = ui.allocate_exact_size(Vec2::splat(size), Sense::hover());
    let painter = ui.painter();
    painter.rect_filled(rect, CornerRadius::same((size * 0.22) as u8), Color32::from_rgb(0xE9, 0xF2, 0xEC));
    let clip = painter.with_clip_rect(rect);
    clip.add(egui::Shape::ellipse_filled(
        Pos2::new(rect.center().x, rect.bottom() + size * 0.05),
        Vec2::new(size * 0.56, size * 0.3),
        Color32::from_rgb(0xB7, 0xD6, 0xC2),
    ));
    paint_block_sprout(&clip, rect.shrink(size * 0.12));
}

fn rec_dot(ui: &mut egui::Ui, size: f32, time: f32) {
    let (rect, _) = ui.allocate_exact_size(Vec2::splat(size), Sense::hover());
    let c = rect.center();
    let pulse = 0.5 + 0.5 * (time * 2.618).sin();
    let ring_r = size * (0.34 + 0.16 * pulse);
    let ring_a = (90.0 * (1.0 - pulse * 0.75)) as u8;
    let painter = ui.painter();
    painter.circle_filled(c, ring_r, Color32::from_rgba_unmultiplied(0xC2, 0x54, 0x3A, ring_a));
    painter.circle_filled(c, size * 0.3, REC_DOT);
}

fn spinner(ui: &mut egui::Ui, size: f32, color: Color32, time: f32) {
    let (rect, _) = ui.allocate_exact_size(Vec2::splat(size), Sense::hover());
    let c = rect.center();
    let r = size * 0.38;
    let sw = (size * 0.11).clamp(1.8, 2.6);
    let painter = ui.painter();
    painter.circle_stroke(c, r, Stroke::new(sw, Color32::from_rgb(0xD9, 0xD3, 0xC6)));
    let start = time * std::f32::consts::TAU * 1.4;
    let mut pts = Vec::with_capacity(21);
    for i in 0..=20 {
        let a = start + (i as f32 / 20.0) * std::f32::consts::TAU * 0.7;
        pts.push(Pos2::new(c.x + a.cos() * r, c.y + a.sin() * r));
    }
    painter.add(egui::Shape::line(pts, Stroke::new(sw, color)));
}

fn progress_bar(ui: &mut egui::Ui, frac: f32, width: f32) {
    let frac = frac.clamp(0.0, 1.0);
    let (rect, _) = ui.allocate_exact_size(Vec2::new(width, 8.0), Sense::hover());
    let painter = ui.painter();
    painter.rect_filled(rect, CornerRadius::same(4), Color32::from_rgb(0xE7, 0xE2, 0xD6));
    if frac > 0.0 {
        let fill = Rect::from_min_size(rect.min, Vec2::new((rect.width() * frac).max(4.0), rect.height()));
        painter.rect_filled(fill, CornerRadius::same(4), ACCENT);
    }
}

#[derive(Clone, Copy)]
#[allow(dead_code)]
enum BannerKind {
    Info,
    Warn,
    Err,
}

fn banner(ui: &mut egui::Ui, kind: BannerKind, body: &str, dismiss: bool) -> bool {
    let (bg, line, fg, mark) = match kind {
        BannerKind::Info => (INFO_BG, INFO_LINE, INFO_INK, Icon::Info),
        BannerKind::Warn => (WARN_BG, WARN_LINE, Color32::from_rgb(0x70, 0x40, 0x0C), Icon::Alert),
        BannerKind::Err => (ERR_BG, ERR_LINE, Color32::from_rgb(0x84, 0x2C, 0x25), Icon::Alert),
    };
    let mut dismissed = false;
    egui::Frame::new()
        .fill(bg)
        .stroke(Stroke::new(1.0_f32, line))
        .corner_radius(12)
        .inner_margin(Margin::symmetric(12, 9))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                icon(ui, mark, 16.0, fg);
                let right = if dismiss { 24.0 } else { 0.0 };
                let w = (ui.available_width() - right - 2.0).max(60.0);
                ui.allocate_ui_with_layout(Vec2::new(w, 0.0), Layout::top_down(Align::Min), |ui| {
                    ui.set_max_width(w);
                    wrap_text(ui, body, 12.5, Weight::Regular, fg);
                });
                if dismiss {
                    let r = icon_button(ui, Icon::X, 12.0, 22.0, fg);
                    if r.clicked() {
                        dismissed = true;
                    }
                }
            });
        });
    dismissed
}

fn draw_banners(app: &mut App, ui: &mut egui::Ui) {
    if let Some(err) = app.error.clone() {
        if banner(ui, BannerKind::Err, &err, true) {
            app.error = None;
        }
        ui.add_space(8.0);
    }
    if let Some(note) = app.notice.clone() {
        if banner(ui, BannerKind::Info, &note, true) {
            app.notice = None;
        }
        ui.add_space(8.0);
    }
}

// ---------------------------------------------------------------------------
// Time and session formatting
// ---------------------------------------------------------------------------

fn when_label(secs: u64) -> String {
    if secs == 0 {
        return "Unknown time".into();
    }
    let Some(utc) = chrono::DateTime::<chrono::Utc>::from_timestamp(secs as i64, 0) else {
        return "Unknown time".into();
    };
    let dt = utc.with_timezone(&chrono::Local);
    let now = chrono::Local::now();
    let today = now.date_naive();
    let date = dt.date_naive();
    let hm = dt.format("%I:%M %p").to_string();
    let hm = hm.trim_start_matches('0').to_string();
    if date == today {
        format!("Today, {hm}")
    } else if Some(date) == today.pred_opt() {
        format!("Yesterday, {hm}")
    } else if date.year() == today.year() {
        format!("{}, {} {}", dt.format("%a, %b"), date.day(), hm)
    } else {
        format!("{} {} {}, {}", dt.format("%b"), date.day(), date.year(), hm)
    }
}

fn world_name(app: &App, world_id: &str) -> String {
    app.core
        .world_for(world_id)
        .map(|w| w.meta.display_name)
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "World".into())
}

fn session_meta_line(world: &str, s: &SessionRecord) -> String {
    let dur = if s.duration_s > 0.0 {
        human_duration(s.duration_s)
    } else {
        "no recording".into()
    };
    let bytes = s.validation.as_ref().map(|v| v.bytes).unwrap_or(0);
    format!("{world} · {dur} · {}", human_bytes(bytes))
}

fn session_passed(s: &SessionRecord) -> bool {
    s.validation
        .as_ref()
        .map(|v| v.passed && v.errors == 0)
        .unwrap_or(false)
}

fn session_chip(s: &SessionRecord) -> (ChipKind, &'static str, Option<Icon>) {
    match &s.validation {
        None => (ChipKind::Err, "Couldn't use", Some(Icon::X)),
        Some(v) if !v.passed || v.errors > 0 => (ChipKind::Err, "Couldn't use", Some(Icon::X)),
        Some(v) if v.warnings > 0 => (ChipKind::Warn, "Has a note", Some(Icon::Alert)),
        Some(_) if !s.exports.is_empty() => (ChipKind::Ok, "Exported", Some(Icon::Check)),
        Some(_) => (ChipKind::Neutral, "On this PC", None),
    }
}

fn filter_match(s: &SessionRecord, f: u8) -> bool {
    let passed = session_passed(s);
    let note = passed && s.validation.as_ref().map(|v| v.warnings > 0).unwrap_or(false);
    match f {
        0 => true,
        1 => passed && !note && s.exports.is_empty(),
        2 => !s.exports.is_empty(),
        3 => note,
        4 => !passed,
        _ => true,
    }
}

fn open_session_folder(app: &App, s: &SessionRecord) {
    if let Some(world) = app.core.world_for(&s.world_id) {
        if let Some(take) = s.take_path(&world.dir) {
            if take.is_dir() {
                open_in_explorer(&take);
                return;
            }
        }
    }
    app.open_data_folder();
}

// ---------------------------------------------------------------------------
// Entry point and dialogs
// ---------------------------------------------------------------------------

pub fn draw(app: &mut App, ctx: &egui::Context) {
    match app.screen {
        Screen::Welcome | Screen::Name => draw_welcome(app, ctx),
        _ => {
            let flow = matches!(app.screen, Screen::Running | Screen::Result | Screen::Export);
            draw_appbar(app, ctx, flow);
            egui::CentralPanel::default()
                .frame(
                    egui::Frame::new()
                        .fill(PAPER)
                        .inner_margin(Margin {
                            left: 26,
                            right: 26,
                            top: 14,
                            bottom: 12,
                        }),
                )
                .show(ctx, |ui| {
                    centered(ui, 860.0, |ui| {
                        match app.screen {
                            Screen::Home => draw_home(app, ui),
                            Screen::Library => draw_library(app, ui),
                            Screen::Running => draw_running(app, ui),
                            Screen::Result => draw_result(app, ui),
                            Screen::Export => draw_export(app, ui),
                            Screen::Settings => draw_settings(app, ui),
                            Screen::Welcome | Screen::Name => {}
                        }
                    });
                });
        }
    }
    draw_dialogs(app, ctx);
}

fn draw_appbar(app: &mut App, ctx: &egui::Context, flow: bool) {
    egui::TopBottomPanel::top("appbar")
        .exact_height(52.0)
        .frame(
            egui::Frame::new().fill(PAPER).inner_margin(Margin {
                left: 26,
                right: 26,
                top: 0,
                bottom: 0,
            }),
        )
        .show(ctx, |ui| {
            let r = ui.max_rect();
            ui.painter()
                .hline(r.x_range(), r.bottom(), Stroke::new(1.0_f32, LINE));
            ui.horizontal_centered(|ui| {
                logo(ui, 24.0);
                ui.add_space(1.0);
                text(ui, "Ferncove Recorder", 13.5, Weight::Bold, INK);
                if !flow {
                    ui.add_space(12.0);
                    if nav_tab(ui, "Home", app.screen == Screen::Home).clicked() {
                        app.go_home();
                    }
                    if nav_tab(ui, "Sessions", app.screen == Screen::Library).clicked() {
                        app.go_library();
                    }
                    if nav_tab(ui, "Settings", app.screen == Screen::Settings).clicked() {
                        app.go_settings();
                    }
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let name = app.core.profile.display_name.clone();
                    text(ui, &name, 12.5, Weight::Semi, INK2);
                    avatar(ui, &name, 26.0);
                });
            });
        });
}

// ---------------------------------------------------------------------------
// Welcome / first-run setup
// ---------------------------------------------------------------------------

fn draw_welcome(app: &mut App, ctx: &egui::Context) {
    egui::CentralPanel::default()
        .frame(egui::Frame::new().fill(SURFACE).inner_margin(Margin::same(0)))
        .show(ctx, |ui| {
            let left_w = 418.0_f32.min(ui.available_width() * 0.48);
            let panel_rect = ui.max_rect();
            egui::SidePanel::left("welcome_left")
                .resizable(false)
                .exact_width(left_w)
                .frame(
                    egui::Frame::new()
                        .fill(Color32::from_rgb(0xE8, 0xF2, 0xEB))
                        .inner_margin(Margin {
                            left: 32,
                            right: 28,
                            top: 26,
                            bottom: 0,
                        }),
                )
                .show_inside(ui, |ui| {
                    draw_welcome_left(app, ui, panel_rect);
                });
            egui::CentralPanel::default()
                .frame(
                    egui::Frame::new().fill(SURFACE).inner_margin(Margin {
                        left: 44,
                        right: 40,
                        top: 30,
                        bottom: 28,
                    }),
                )
                .show_inside(ui, |ui| {
                    draw_welcome_form(app, ui);
                });
        });
}

fn draw_welcome_left(_app: &App, ui: &mut egui::Ui, _panel_rect: Rect) {
    let panel_rect = ui.max_rect();
    ui.horizontal(|ui| {
        logo(ui, 24.0);
        ui.add_space(1.0);
        text(ui, "Ferncove Recorder", 13.5, Weight::Bold, ACCENT_INK);
    });
    ui.add_space(20.0);
    wrap_text(ui, "Play normally.\nHelp a small AI learn.", 30.0, Weight::Bold, Color32::from_rgb(0x15, 0x3A, 0x2B));
    ui.add_space(10.0);
    ui.allocate_ui_with_layout(Vec2::new(330.0, 0.0), Layout::top_down(Align::Min), |ui| {
        ui.set_max_width(330.0);
        wrap_text(
            ui,
            "Ferncove Recorder saves recordings of your game sessions so a small AI can learn to play like a person. Sharing is always your choice.",
            13.5,
            Weight::Regular,
            Color32::from_rgb(0x38, 0x51, 0x46),
        );
    });
    ui.add_space(18.0);
    let facts: [(Icon, &str, &str); 3] = [
        (
            Icon::World,
            "What's recorded",
            "Low-resolution views of nearby blocks, your controls, and what happens in the world. Not screenshots.",
        ),
        (
            Icon::Shield,
            "What's never recorded",
            "Your screen, microphone, camera, chat, or anything outside the game.",
        ),
        (
            Icon::Lock,
            "Where it goes",
            "Saved on this PC first. Only shared if you choose to export a bundle.",
        ),
    ];
    for (ic, title, body) in facts {
        ui.horizontal(|ui| {
            icon_tile(ui, 28.0, Color32::WHITE, Some(Color32::from_rgb(0xD8, 0xE6, 0xDC)), ic, ACCENT, 16.0);
            ui.add_space(2.0);
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 1.0;
                text(ui, title, 12.5, Weight::Bold, Color32::from_rgb(0x1C, 0x34, 0x2A));
                ui.allocate_ui_with_layout(Vec2::new(292.0, 0.0), Layout::top_down(Align::Min), |ui| {
                    ui.set_max_width(292.0);
                    wrap_text(ui, body, 12.0, Weight::Regular, Color32::from_rgb(0x4A, 0x5F, 0x55));
                });
            });
        });
        ui.add_space(9.0);
    }
    // Decorative meadow pinned to the bottom-right of the left panel.
    let content_bottom = ui.cursor().top();
    let art_top = content_bottom + 6.0;
    if panel_rect.bottom() - art_top > 96.0 {
        let art_rect = Rect::from_min_max(
            Pos2::new(panel_rect.right() - 196.0, art_top),
            Pos2::new(panel_rect.right() - 4.0, panel_rect.bottom() - 4.0),
        );
        paint_meadow(ui.painter(), art_rect);
    }
}

fn draw_welcome_form(app: &mut App, ui: &mut egui::Ui) {
    let consent_done = app.core.profile.accepted_consent();
    let form_w = 360.0_f32.min(ui.available_width());
    let est_h = if consent_done { 230.0 } else { 330.0 };
    let top = ((ui.available_height() - est_h) * 0.4).max(0.0);
    ui.add_space(top);
    ui.allocate_ui_with_layout(Vec2::new(form_w, 0.0), Layout::top_down(Align::Min), |ui| {
        ui.set_width(form_w);
        ui.set_max_width(form_w);
        if consent_done {
            text(ui, "One more thing", 18.0, Weight::Bold, INK);
        } else {
            text(ui, "Set up in one step", 18.0, Weight::Bold, INK);
        }
        ui.add_space(14.0);
        text(ui, "What should we call you?", 13.0, Weight::Semi, INK);
        ui.add_space(6.0);
        let edit = ui.add(
            egui::TextEdit::singleline(&mut app.name_input)
                .hint_text(RichText::new("Display name").color(Color32::from_rgb(0x6B, 0x77, 0x71)))
                .font(FontId::new(14.0, FontFamily::Proportional))
                .text_color(INK)
                .desired_width(f32::INFINITY)
                .char_limit(24)
                .margin(Margin::symmetric(10, 9)),
        );
        if edit.changed() {
            app.error = None;
        }
        ui.add_space(5.0);
        wrap_text(
            ui,
            "Shown on this PC only. Names are never included in exported bundles. A first name or nickname is fine.",
            12.0,
            Weight::Regular,
            INK3,
        );
        if !consent_done {
            ui.add_space(16.0);
            ui.horizontal(|ui| {
                if checkbox_box(ui, app.consent_checked).clicked() {
                    app.consent_checked = !app.consent_checked;
                }
                let w = (ui.available_width() - 2.0).max(120.0);
                ui.allocate_ui_with_layout(Vec2::new(w, 0.0), Layout::top_down(Align::Min), |ui| {
                    ui.set_max_width(w);
                    ui.spacing_mut().item_spacing.y = 3.0;
                    wrap_text(
                        ui,
                        "I understand what's recorded, and I agree to the plain-language agreement.",
                        13.0,
                        Weight::Regular,
                        INK2,
                    );
                    if link_button(ui, "Read the plain-language agreement", 12.0).clicked() {
                        app.show_privacy = true;
                    }
                });
            });
        }
        if let Some(err) = app.error.clone() {
            ui.add_space(8.0);
            wrap_text(ui, &err, 12.0, Weight::Regular, ERR);
        }
        ui.add_space(16.0);
        if consent_done {
            let enabled = !app.name_input.trim().is_empty();
            let resp = button_wide(ui, "Continue", Btn::Primary, BtnSize::Lg, Some(Icon::ArrowRight), enabled);
            if resp.clicked() && enabled {
                app.save_name();
            }
        } else {
            let enabled = !app.name_input.trim().is_empty() && app.consent_checked;
            let resp = button_wide(ui, "Agree & continue", Btn::Primary, BtnSize::Lg, Some(Icon::ArrowRight), enabled);
            if resp.clicked() && enabled {
                app.finish_setup();
            }
        }
        ui.add_space(10.0);
        ui.allocate_ui_with_layout(Vec2::new(form_w, 0.0), Layout::top_down(Align::Center), |ui| {
            ui.set_width(form_w);
            text(ui, "No account, password, or email. You can change your mind anytime.", 11.5, Weight::Regular, INK3);
        });
    });
}

// ---------------------------------------------------------------------------
// Home
// ---------------------------------------------------------------------------

fn draw_home(app: &mut App, ui: &mut egui::Ui) {
    draw_banners(app, ui);
    let name = app.core.profile.display_name.clone();
    let world = app.core.world.clone();
    let recent: Vec<SessionRecord> = app.core.sessions.iter().take(3).cloned().collect();
    let returning = world.is_some() || app.core.sessions.len() > 0;
    text(
        ui,
        &format!("Welcome{}, {name}", if returning { " back" } else { "" }),
        12.5,
        Weight::Regular,
        INK3,
    );
    text(ui, "Ready to play?", 22.0, Weight::Bold, INK);
    ui.add_space(10.0);

    if let Some(world) = world {
        let avail = ui.available_width();
        let gap = 12.0;
        let w1 = (avail * 0.54) - gap * 0.5;
        let w2 = avail - w1 - gap;
        let card_h = 132.0;
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = gap;
            // Continue card
            egui::Frame::new()
                .fill(Color32::from_rgb(0xF6, 0xFA, 0xF7))
                .stroke(Stroke::new(1.0_f32, ACCENT_LINE))
                .corner_radius(14)
                .inner_margin(Margin::same(15))
                .show(ui, |ui| {
                    ui.vertical(|ui| {
                        ui.set_width(w1 - 32.0);
                        ui.set_min_height(card_h - 30.0);
                        ui.horizontal(|ui| {
                            world_thumb(ui, 54.0);
                            ui.add_space(2.0);
                            ui.vertical(|ui| {
                                ui.spacing_mut().item_spacing.y = 2.0;
                                text(ui, "Continue your world", 15.0, Weight::Bold, INK);
                                let last = if world.meta.last_played > 0 {
                                    format!("Last played {}", when_label(world.meta.last_played))
                                } else {
                                    "Saved on this PC.".into()
                                };
                                wrap_text(ui, &format!("{} · {}", world.meta.display_name, last), 12.0, Weight::Regular, INK3);
                            });
                        });
                        ui.add_space(4.0);
                        if button(ui, "Continue playing", Btn::Primary, BtnSize::Md, Some(Icon::Play), true).clicked() {
                            app.start_playing();
                        }
                    });
                });
            // New world card
            card_frame().show(ui, |ui| {
                ui.vertical(|ui| {
                    ui.set_width(w2 - 34.0);
                    ui.set_min_height(card_h - 32.0);
                    ui.horizontal(|ui| {
                        icon_tile(ui, 54.0, SAND, None, Icon::Plus, INK3, 22.0);
                        ui.add_space(2.0);
                        ui.vertical(|ui| {
                            ui.spacing_mut().item_spacing.y = 2.0;
                            text(ui, "Start a new world", 15.0, Weight::Bold, INK);
                            wrap_text(
                                ui,
                                &format!("A fresh world. {} stays as it is.", world.meta.display_name),
                                12.0,
                                Weight::Regular,
                                INK3,
                            );
                        });
                    });
                    ui.add_space(4.0);
                    if button(ui, "New world", Btn::Secondary, BtnSize::Md, Some(Icon::Plus), true).clicked() {
                        app.confirm_new_world = true;
                    }
                });
            });
        });
    } else {
        let avail = ui.available_width();
        let hero_h = 172.0;
        let (rect, _) = ui.allocate_exact_size(Vec2::new(avail, hero_h), Sense::hover());
        let painter = ui.painter().clone();
        painter.rect_filled(rect, CornerRadius::same(16), HERO_A);
        let deco = painter.with_clip_rect(rect);
        deco.add(egui::Shape::convex_polygon(
            vec![
                rect.right_top(),
                rect.right_bottom(),
                Pos2::new(rect.right() - 300.0, rect.bottom()),
                Pos2::new(rect.right() - 170.0, rect.top()),
            ],
            HERO_B,
            Stroke::NONE,
        ));
        paint_block_sprout(
            &deco,
            Rect::from_min_size(
                Pos2::new(rect.right() - 232.0, rect.top() + 16.0),
                Vec2::new(208.0, 142.0),
            ),
        );
        let content_rect = Rect::from_min_size(
            Pos2::new(rect.left() + 24.0, rect.top() + 18.0),
            Vec2::new(460.0_f32.min(rect.width() - 260.0), rect.height() - 30.0),
        );
        let mut child = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(content_rect)
                .layout(Layout::top_down(Align::Min)),
        );
        child.set_max_width(content_rect.width());
        text(&mut child, "Start a new world", 20.0, Weight::Bold, HERO_TITLE);
        child.add_space(4.0);
        wrap_text(
            &mut child,
            "The game opens in its own window. Play however you want — explore, build, wander. When you're done, click Stop & Save in the Ferncove Recorder window.",
            13.0,
            Weight::Regular,
            HERO_TEXT,
        );
        child.add_space(10.0);
        if button(&mut child, "Play a new world", Btn::Light, BtnSize::Md, Some(Icon::Play), true).clicked() {
            app.start_playing();
        }
    }

    ui.add_space(12.0);
    ui.horizontal(|ui| {
        text(ui, "Recent sessions", 14.0, Weight::Semi, INK);
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if link_button(ui, "See all", 12.5).clicked() {
                app.go_library();
            }
        });
    });
    ui.add_space(4.0);
    if recent.is_empty() {
        egui::Frame::new()
            .fill(SURFACE)
            .stroke(Stroke::new(1.0_f32, LINE_STRONG))
            .corner_radius(14)
            .inner_margin(Margin::symmetric(20, 20))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.vertical_centered(|ui| {
                    icon_tile(ui, 38.0, SAND, None, Icon::Tray, INK3, 20.0);
                    ui.add_space(4.0);
                    text(ui, "No sessions yet", 13.5, Weight::Semi, INK);
                    ui.add_space(1.0);
                    wrap_text(
                        ui,
                        "When you finish playing, your session shows up here. You can choose to export a copy then.",
                        12.5,
                        Weight::Regular,
                        INK3,
                    );
                });
            });
    } else {
        let list_w = ui.available_width();
        egui::Frame::new()
            .fill(SURFACE)
            .stroke(Stroke::new(1.0_f32, LINE))
            .corner_radius(14)
            .inner_margin(Margin::same(0))
            .shadow(sh_rest())
            .show(ui, |ui| {
                ui.set_width(list_w - 2.0);
                ui.spacing_mut().item_spacing.y = 0.0;
                let n = recent.len();
                for (i, s) in recent.iter().enumerate() {
                    let wname = world_name(app, &s.world_id);
                    home_row(app, ui, s, &wname, list_w - 2.0, i + 1 == n);
                }
            });
    }
    // Trust line pinned near the bottom.
    let remaining = ui.available_height() - 20.0;
    if remaining > 0.0 {
        ui.add_space(remaining);
    } else {
        ui.add_space(6.0);
    }
    ui.vertical_centered(|ui| {
        ui.horizontal(|ui| {
            icon(ui, Icon::Lock, 14.0, INK3);
            text(ui, "Saved on this PC first. Nothing is shared unless you choose.", 12.0, Weight::Regular, INK3);
        });
    });
}

fn home_row(app: &mut App, ui: &mut egui::Ui, s: &SessionRecord, world: &str, w: f32, last: bool) {
    let passed = session_passed(s);
    let resp = ui.allocate_ui_with_layout(
        Vec2::new(w, 52.0),
        Layout::left_to_right(Align::Center),
        |ui| {
            ui.add_space(16.0);
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 1.0;
                text(ui, &when_label(s.started_at), 13.5, Weight::Semi, INK);
                text(ui, &session_meta_line(world, s), 12.0, Weight::Regular, INK3);
            });
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.add_space(14.0);
                if passed {
                    if button(ui, "Export", Btn::Secondary, BtnSize::Sm, None, true).clicked() {
                        app.open_export(&s.session_id);
                    }
                }
                if button(ui, if passed { "Open" } else { "Review" }, Btn::Ghost, BtnSize::Sm, None, true).clicked() {
                    app.open_result(&s.session_id);
                }
                ui.add_space(2.0);
                let (kind, label, ic) = session_chip(s);
                chip(ui, label, kind, ic);
            });
        },
    );
    if !last {
        let r = resp.response.rect;
        ui.painter().hline(r.x_range(), r.bottom(), Stroke::new(1.0_f32, LINE));
    }
}

// ---------------------------------------------------------------------------
// Running / companion / finishing
// ---------------------------------------------------------------------------

fn draw_running(app: &mut App, ui: &mut egui::Ui) {
    match app.phase {
        Phase::Saving | Phase::Validating => draw_finishing(app, ui),
        Phase::Starting => {
            ui.add_space(64.0);
            ui.vertical_centered(|ui| {
                let card_w = 460.0;
                egui::Frame::new()
                    .fill(SURFACE)
                    .stroke(Stroke::new(1.0_f32, LINE))
                    .corner_radius(16)
                    .inner_margin(Margin::same(22))
                    .shadow(sh_float())
                    .show(ui, |ui| {
                        ui.set_width(card_w - 44.0);
                        ui.spacing_mut().item_spacing.y = 8.0;
                        ui.horizontal(|ui| {
                            spinner(ui, 22.0, ACCENT, ui.input(|i| i.time) as f32);
                            ui.add_space(2.0);
                            text(ui, "Opening your world…", 20.0, Weight::Bold, INK);
                        });
                        wrap_text(
                            ui,
                            "The game window will appear in a moment. Play in that window; you can control the recording from here or with F8.",
                            13.0,
                            Weight::Regular,
                            INK2,
                        );
                        if let Some(world) = app.core.world.clone() {
                            ui.horizontal(|ui| {
                                chip(ui, &world.meta.display_name, ChipKind::Plain, Some(Icon::World));
                            });
                        }
                        ui.add_space(4.0);
                        if button(ui, "Cancel", Btn::Secondary, BtnSize::Md, None, true).clicked() {
                            app.begin_stop();
                        }
                    });
            });
        }
        Phase::Recording => {
            let world = app.core.world.as_ref().map(|w| w.meta.display_name.clone()).unwrap_or_else(|| "World".into());
            let elapsed = app.runner.as_ref().map(|r| r.elapsed_secs()).unwrap_or(0.0);
            let time = ui.input(|i| i.time) as f32;
            ui.add_space(46.0);
            ui.vertical_centered(|ui| {
                let card_w = 460.0;
                egui::Frame::new()
                    .fill(SURFACE)
                    .stroke(Stroke::new(1.0_f32, LINE))
                    .corner_radius(16)
                    .inner_margin(Margin::same(22))
                    .shadow(sh_float())
                    .show(ui, |ui| {
                        ui.set_width(card_w - 44.0);
                        ui.spacing_mut().item_spacing.y = 8.0;
                        ui.horizontal(|ui| {
                            rec_dot(ui, 16.0, time);
                            ui.add_space(2.0);
                            text(ui, "Recording", 18.0, Weight::Bold, INK);
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                chip(ui, &world, ChipKind::Plain, Some(Icon::World));
                            });
                        });
                        wrap_text(ui, "Saved on this PC as you play.", 13.0, Weight::Regular, INK2);
                        text(ui, &format!("Recorded {}", human_duration(elapsed)), 12.0, Weight::Regular, INK3);
                        ui.add_space(4.0);
                        let r = ui.available_rect_before_wrap();
                        ui.painter().hline(r.x_range(), r.top() + 2.0, Stroke::new(1.0_f32, LINE));
                        ui.add_space(10.0);
                        ui.horizontal(|ui| {
                            if button(ui, "Stop & Save", Btn::Primary, BtnSize::Lg, Some(Icon::Stop), true).clicked() {
                                app.stop_confirm = true;
                            }
                            if button(ui, "Minimize", Btn::Secondary, BtnSize::Lg, None, true).clicked() {
                                ui.ctx().send_viewport_cmd(egui::ViewportCommand::Minimized(true));
                            }
                        });
                        ui.add_space(2.0);
                        wrap_text(ui, "Play however you want. No goals, no timer.", 12.5, Weight::Regular, INK3);
                        wrap_text(
                            ui,
                            "Press F8 or click Stop & Save when you're done. Closing the game window also saves your session.",
                            12.0,
                            Weight::Regular,
                            INK3,
                        );
                    });
            });
        }
        _ => {}
    }
}

fn draw_finishing(app: &App, ui: &mut egui::Ui) {
    let validating = app.phase == Phase::Validating;
    let world = app.core.world.as_ref().map(|w| w.meta.display_name.clone()).unwrap_or_else(|| "World".into());
    let time = ui.input(|i| i.time) as f32;
    ui.add_space(22.0);
    ui.vertical_centered(|ui| {
        text(ui, "Finishing your session", 22.0, Weight::Bold, INK);
        ui.add_space(4.0);
        ui.allocate_ui_with_layout(Vec2::new(560.0, 0.0), Layout::top_down(Align::Center), |ui| {
            ui.set_width(560.0);
            wrap_text(
                ui,
                "This usually takes a few seconds. Keep this window open — closing it is safe too, because Ferncove Recorder finishes saving first.",
                13.0,
                Weight::Regular,
                INK2,
            );
        });
        ui.add_space(14.0);
        let card_w = 540.0;
        egui::Frame::new()
            .fill(SURFACE)
            .stroke(Stroke::new(1.0_f32, LINE))
            .corner_radius(14)
            .inner_margin(Margin::symmetric(18, 10))
            .shadow(sh_rest())
            .show(ui, |ui| {
                let inner_w = card_w - 38.0;
                ui.set_width(inner_w);
                // Explicit left alignment keeps every step icon, title and
                // separator on the same column; inheriting the centered
                // parent layout staggers rows by content width.
                ui.with_layout(Layout::top_down(Align::Min), |ui| {
                    ui.set_width(inner_w);
                    ui.spacing_mut().item_spacing.y = 4.0;
                    finish_step(
                        ui,
                        if validating { StepState::Done } else { StepState::Active },
                        "World saved and closed",
                        &if validating {
                            format!("{world} is safe for next time.")
                        } else {
                            "Closing the game and saving your world…".to_string()
                        },
                        time,
                    );
                    ui.separator();
                    finish_step(
                        ui,
                        if validating { StepState::Done } else { StepState::Pending },
                        "Recording file finished",
                        &if validating {
                            "The recording is saved on this PC.".to_string()
                        } else {
                            "Finishing the recording file…".to_string()
                        },
                        time,
                    );
                    ui.separator();
                    finish_step(
                        ui,
                        if validating { StepState::Active } else { StepState::Pending },
                        "Checking your recording",
                        if validating {
                            "Making sure it has everything the project needs."
                        } else {
                            "Waiting to check the recording…"
                        },
                        time,
                    );
                });
            });
        ui.add_space(12.0);
        ui.horizontal(|ui| {
            icon(ui, Icon::Info, 16.0, INFO);
            wrap_text(
                ui,
                "You can leave this window. If you close it, Ferncove Recorder finishes saving before it exits.",
                12.5,
                Weight::Regular,
                INK3,
            );
        });
    });
}

#[derive(Clone, Copy)]
enum StepState {
    Done,
    Active,
    Pending,
}

fn finish_step(ui: &mut egui::Ui, state: StepState, title: &str, detail: &str, time: f32) {
    ui.horizontal(|ui| {
        ui.set_min_height(44.0);
        match state {
            StepState::Done => {
                let (rect, _) = ui.allocate_exact_size(Vec2::splat(24.0), Sense::hover());
                ui.painter().circle_filled(rect.center(), 11.0, OK_BG);
                paint_icon(ui.painter(), Icon::Check, rect.shrink(5.5), OK);
            }
            StepState::Active => {
                spinner(ui, 24.0, ACCENT, time);
            }
            StepState::Pending => {
                let (rect, _) = ui.allocate_exact_size(Vec2::splat(24.0), Sense::hover());
                ui.painter().circle_filled(rect.center(), 11.0, SAND2);
                paint_icon(ui.painter(), Icon::Dot, rect.shrink(6.0), INK3);
            }
        }
        ui.add_space(4.0);
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 1.0;
            text(ui, title, 13.5, Weight::Semi, INK);
            wrap_text(ui, detail, 12.0, Weight::Regular, INK3);
        });
    });
}

// ---------------------------------------------------------------------------
// Result
// ---------------------------------------------------------------------------

fn draw_result(app: &mut App, ui: &mut egui::Ui) {
    let Some(s) = app.current_result().cloned() else {
        ui.add_space(60.0);
        ui.vertical_centered(|ui| {
            text(ui, "No session selected.", 14.0, Weight::Regular, INK2);
            ui.add_space(8.0);
            if button(ui, "Go home", Btn::Primary, BtnSize::Md, None, true).clicked() {
                app.go_home();
            }
        });
        return;
    };
    let Some(v) = s.validation.clone() else {
        // Session failed before producing a usable take.
        ui.add_space(18.0);
        ui.vertical_centered(|ui| {
            let (rect, _) = ui.allocate_exact_size(Vec2::splat(54.0), Sense::hover());
            ui.painter().circle_filled(rect.center(), 27.0, ERR_BG);
            paint_icon(ui.painter(), Icon::X, rect.shrink(15.0), ERR);
            ui.add_space(8.0);
            text(ui, "We couldn't finish this session.", 22.0, Weight::Bold, INK);
            ui.add_space(4.0);
            ui.allocate_ui_with_layout(Vec2::new(560.0, 0.0), Layout::top_down(Align::Center), |ui| {
                ui.set_width(560.0);
                wrap_text(
                    ui,
                    "The game closed before recording could start, or saving was interrupted. Your world is safe, and nothing was uploaded.",
                    13.0,
                    Weight::Regular,
                    INK2,
                );
            });
            if let Some(err) = s.error.clone() {
                ui.add_space(12.0);
                egui::Frame::new()
                    .fill(SAND)
                    .corner_radius(10)
                    .inner_margin(Margin::symmetric(14, 10))
                    .show(ui, |ui| {
                        ui.set_width(540.0);
                        ui.with_layout(Layout::top_down(Align::Min), |ui| {
                            wrap_text(ui, &err, 12.0, Weight::Regular, INK2);
                        });
                    });
            }
            ui.add_space(16.0);
            let spacing = ui.spacing().item_spacing.x;
            let row_w = button_width(ui, "Done", BtnSize::Lg, None)
                + spacing
                + button_width(ui, "Open sessions folder", BtnSize::Lg, Some(Icon::Folder));
            ui.allocate_ui_with_layout(Vec2::new(row_w, 42.0), Layout::left_to_right(Align::Center), |ui| {
                if button(ui, "Done", Btn::Primary, BtnSize::Lg, None, true).clicked() {
                    app.go_home();
                    app.phase = Phase::Idle;
                }
                if button(ui, "Open sessions folder", Btn::Secondary, BtnSize::Lg, Some(Icon::Folder), true).clicked() {
                    open_session_folder(app, &s);
                }
            });
            ui.add_space(8.0);
            wrap_text(ui, "Nothing was uploaded. Sessions stay on this PC until you delete them.", 12.0, Weight::Regular, INK3);
        });
        return;
    };

    let passed = v.passed && v.errors == 0;
    let note = passed && v.warnings > 0;
    let notes_word = if v.warnings == 1 { "note" } else { "notes" };
    let note_headline = if note {
        format!("Saved — with {}.", if v.warnings == 1 { "one note".to_string() } else { format!("{} notes", v.warnings) })
    } else {
        String::new()
    };
    let note_explain = if note {
        format!(
            "The recording passed the check, with {} {}. Read {} under Details. The session is still saved and can be exported.",
            v.warnings,
            notes_word,
            if v.warnings == 1 { "it" } else { "them" }
        )
    } else {
        String::new()
    };
    let (badge_bg, badge_fg, badge_icon, headline, explain): (Color32, Color32, Icon, &str, &str) = if !passed {
        (
            ERR_BG,
            ERR,
            Icon::X,
            "We couldn't use this recording.",
            "The recording didn't pass the check. Your world is safe, and nothing was uploaded.",
        )
    } else if note {
        (
            WARN_BG,
            WARN,
            Icon::Alert,
            note_headline.as_str(),
            note_explain.as_str(),
        )
    } else {
        (
            OK_BG,
            OK,
            Icon::Check,
            "Saved and ready to share.",
            "Your session is safe on this PC. We checked the recording, and it has everything the project needs.",
        )
    };

    ui.add_space(2.0);
    ui.vertical_centered(|ui| {
        let (rect, _) = ui.allocate_exact_size(Vec2::splat(54.0), Sense::hover());
        ui.painter().circle_filled(rect.center(), 27.0, badge_bg);
        paint_icon(ui.painter(), badge_icon, rect.shrink(15.0), badge_fg);
        ui.add_space(7.0);
        text(ui, headline, 22.0, Weight::Bold, INK);
        ui.add_space(3.0);
        ui.allocate_ui_with_layout(Vec2::new(600.0, 0.0), Layout::top_down(Align::Center), |ui| {
            ui.set_width(600.0);
            wrap_text(ui, explain, 13.0, Weight::Regular, INK2);
        });
        ui.add_space(10.0);
        let card_w = 600.0;
        egui::Frame::new()
            .fill(SURFACE)
            .stroke(Stroke::new(1.0_f32, LINE))
            .corner_radius(14)
            .inner_margin(Margin::symmetric(16, 5))
            .shadow(sh_rest())
            .show(ui, |ui| {
                ui.set_width(card_w - 34.0);
                ui.spacing_mut().item_spacing.y = 2.0;
                check_row(
                    ui,
                    if v.rows > 0 { RowState::Ok } else { RowState::Err },
                    "Gameplay rows",
                    &format!("{} recorded", v.rows),
                );
                ui.separator();
                check_row(
                    ui,
                    if v.view_pct > 0.0 {
                        RowState::Ok
                    } else if passed {
                        RowState::Warn
                    } else {
                        RowState::Err
                    },
                    "Block views (5 Hz)",
                    &if v.view_pct > 0.0 {
                        format!("{:.0}% of ticks", v.view_pct)
                    } else {
                        "None recorded".to_string()
                    },
                );
                ui.separator();
                check_row(
                    ui,
                    if v.view_state_pct >= 99.5 || v.rows == 0 {
                        RowState::Ok
                    } else if passed {
                        RowState::Warn
                    } else {
                        RowState::Err
                    },
                    "View state details",
                    &format!("{:.0}% complete", v.view_state_pct),
                );
            });
        ui.add_space(8.0);
        let strip_w = 600.0;
        egui::Frame::new()
            .fill(SAND)
            .corner_radius(10)
            .inner_margin(Margin::symmetric(12, 8))
            .show(ui, |ui| {
                ui.set_width(strip_w - 26.0);
                ui.horizontal(|ui| {
                    let (label, mark, color) = if passed {
                        ("Saved on this PC", Icon::Check, OK)
                    } else {
                        ("Unfinished recording kept on this PC", Icon::Info, INK3)
                    };
                    icon(ui, mark, 14.0, color);
                    wrap_text(
                        ui,
                        &format!("{label} · Sessions › {} · {}", when_label(s.started_at), human_bytes(v.bytes)),
                        12.0,
                        Weight::Regular,
                        INK2,
                    );
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if link_button(ui, "Open folder", 12.0).clicked() {
                            open_session_folder(app, &s);
                        }
                    });
                });
            });
    });

    ui.add_space(4.0);
    ui.allocate_ui_with_layout(Vec2::new(600.0, 0.0), Layout::top_down(Align::Min), |ui| {
        ui.set_width(600.0);
        egui::CollapsingHeader::new(rich("Details for the curious", 12.0, Weight::Semi, INK3))
            .default_open(false)
            .show(ui, |ui| {
                detail_line(ui, "Recording length", &human_duration(v.duration_s));
                detail_line(ui, "Gameplay rows", &v.rows.to_string());
                detail_line(ui, "View coverage", &format!("{:.1}%", v.view_pct));
                detail_line(ui, "Block view coverage", &format!("{:.1}%", v.cube_pct));
                detail_line(ui, "State completeness", &format!("{:.1}%", v.view_state_pct));
                detail_line(ui, "Skipped ticks", &v.dropped.to_string());
                detail_line(ui, "State errors", &v.state_errors.to_string());
                detail_line(ui, "Validation issues", &format!("{} errors, {} notes", v.errors, v.warnings));
                detail_line(ui, "File size", &human_bytes(v.bytes));
                if let Some(err) = &s.error {
                    ui.add_space(2.0);
                    wrap_text(ui, err, 11.5, Weight::Regular, INK3);
                }
                if !v.warning_lines.is_empty() {
                    ui.add_space(4.0);
                    text(ui, "Notes from the check", 11.5, Weight::Semi, INK3);
                    for line in v.warning_lines.iter().take(10) {
                        wrap_text(ui, &format!("• {line}"), 11.5, Weight::Regular, INK3);
                    }
                    if v.warning_lines.len() > 10 {
                        wrap_text(
                            ui,
                            &format!("• and {} more", v.warning_lines.len() - 10),
                            11.5,
                            Weight::Regular,
                            INK3,
                        );
                    }
                }
                if !v.error_lines.is_empty() {
                    ui.add_space(4.0);
                    text(ui, "Errors from the check", 11.5, Weight::Semi, INK3);
                    for line in v.error_lines.iter().take(10) {
                        wrap_text(ui, &format!("• {line}"), 11.5, Weight::Regular, INK3);
                    }
                    if v.error_lines.len() > 10 {
                        wrap_text(
                            ui,
                            &format!("• and {} more", v.error_lines.len() - 10),
                            11.5,
                            Weight::Regular,
                            INK3,
                        );
                    }
                }
            });
    });

    ui.add_space(6.0);
    ui.vertical_centered(|ui| {
        let spacing = ui.spacing().item_spacing.x;
        let row_w = if passed {
            button_width(ui, "Export a copy", BtnSize::Lg, Some(Icon::Export))
                + spacing
                + button_width(ui, "Done — keep it on this PC", BtnSize::Lg, None)
        } else {
            button_width(ui, "Done", BtnSize::Lg, None)
                + spacing
                + button_width(ui, "Delete this session…", BtnSize::Lg, Some(Icon::Trash))
        };
        ui.allocate_ui_with_layout(Vec2::new(row_w, 42.0), Layout::left_to_right(Align::Center), |ui| {
            if passed {
                if button(ui, "Export a copy", Btn::Primary, BtnSize::Lg, Some(Icon::Export), true).clicked() {
                    app.open_export(&s.session_id);
                }
                if button(ui, "Done — keep it on this PC", Btn::Secondary, BtnSize::Lg, None, true).clicked() {
                    app.go_home();
                    app.phase = Phase::Idle;
                }
            } else {
                if button(ui, "Done", Btn::Primary, BtnSize::Lg, None, true).clicked() {
                    app.go_home();
                    app.phase = Phase::Idle;
                }
                if button(ui, "Delete this session…", Btn::DangerOutline, BtnSize::Lg, Some(Icon::Trash), true).clicked() {
                    app.confirm_delete = Some(s.session_id.clone());
                }
            }
        });
        ui.add_space(8.0);
        let footer = if passed {
            "Nothing has been uploaded. Exporting creates a zip bundle that you choose what to do with."
        } else {
            "Nothing was uploaded. You can keep this session on this PC, or delete it to free up space."
        };
        wrap_text(ui, footer, 12.0, Weight::Regular, INK3);
    });
}

#[derive(Clone, Copy)]
enum RowState {
    Ok,
    Warn,
    Err,
}

fn check_row(ui: &mut egui::Ui, state: RowState, label: &str, value: &str) {
    let (bg, fg, ic) = match state {
        RowState::Ok => (OK_BG, OK, Icon::Check),
        RowState::Warn => (WARN_BG, WARN, Icon::Alert),
        RowState::Err => (ERR_BG, ERR, Icon::X),
    };
    let resp = ui.allocate_ui_with_layout(
        Vec2::new(ui.available_width(), 36.0),
        Layout::left_to_right(Align::Center),
        |ui| {
            let (rect, _) = ui.allocate_exact_size(Vec2::splat(22.0), Sense::hover());
            ui.painter().circle_filled(rect.center(), 11.0, bg);
            paint_icon(ui.painter(), ic, rect.shrink(5.0), fg);
            ui.add_space(2.0);
            text(ui, label, 13.0, Weight::Semi, INK);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                text(ui, value, 12.5, Weight::Regular, INK2);
            });
        },
    );
    let _ = resp;
}

fn detail_line(ui: &mut egui::Ui, label: &str, value: &str) {
    ui.horizontal(|ui| {
        text(ui, label, 12.0, Weight::Regular, INK3);
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            text(ui, value, 12.0, Weight::Semi, INK2);
        });
    });
}

// ---------------------------------------------------------------------------
// Export
// ---------------------------------------------------------------------------

enum ExportView {
    Setup,
    Progress { stage: String, done: u64, total: u64 },
    Done(ExportResult),
    Failed(String),
}

fn draw_export(app: &mut App, ui: &mut egui::Ui) {
    let Some(session_id) = app.export_session.clone() else {
        app.go_library();
        return;
    };
    let Some(session) = app.core.session(&session_id).cloned() else {
        app.go_library();
        return;
    };
    let wname = world_name(app, &session.world_id);
    let view = match &app.export_state {
        None => ExportView::Setup,
        Some(st) => {
            if let Some(res) = &st.result {
                ExportView::Done(res.clone())
            } else if let Some(err) = &st.error {
                ExportView::Failed(err.clone())
            } else {
                ExportView::Progress {
                    stage: st.stage.clone(),
                    done: st.done,
                    total: st.total,
                }
            }
        }
    };

    // Back link on setup / progress views
    match view {
        ExportView::Setup | ExportView::Progress { .. } => {
            ui.horizontal(|ui| {
                if back_button(ui, &when_label(session.started_at)).clicked() {
                    if app.result_session.as_deref() == Some(session_id.as_str()) {
                        app.screen = Screen::Result;
                    } else {
                        app.screen = Screen::Library;
                    }
                    app.export_state = None;
                    app.error = None;
                }
            });
            ui.add_space(2.0);
        }
        _ => {}
    }

    match view {
        ExportView::Setup => draw_export_setup(app, ui, &session, &wname, &session_id),
        ExportView::Progress { stage, done, total } => draw_export_progress(app, ui, &stage, done, total),
        ExportView::Done(res) => draw_export_done(app, ui, &res),
        ExportView::Failed(err) => draw_export_failed(app, ui, &err),
    }
}

fn draw_export_setup(app: &mut App, ui: &mut egui::Ui, session: &SessionRecord, wname: &str, session_id: &str) {
    let (chip_kind, chip_label, chip_icon) = session_chip(session);
    text(ui, "Export a copy", 22.0, Weight::Bold, INK);
    wrap_text(
        ui,
        "Create a zip bundle you can keep or send to the Ferncove project. Nothing is uploaded by this app.",
        13.5,
        Weight::Regular,
        INK2,
    );
    ui.add_space(10.0);
    let avail = ui.available_width();
    let gap = 12.0;
    let left_w = avail * 0.56 - gap * 0.5;
    let right_w = avail - left_w - gap;

    ui.horizontal_top(|ui| {
        ui.spacing_mut().item_spacing.x = gap;
        // Left: what gets included
        card_frame().show(ui, |ui| {
            ui.vertical(|ui| {
            ui.set_width(left_w - 34.0);
            ui.spacing_mut().item_spacing.y = 6.0;
            ui.horizontal(|ui| {
                world_thumb(ui, 42.0);
                ui.add_space(2.0);
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 1.0;
                    text(ui, &when_label(session.started_at), 14.0, Weight::Semi, INK);
                    text(ui, &session_meta_line(wname, session), 12.0, Weight::Regular, INK3);
                });
            });
            ui.horizontal(|ui| {
                chip(ui, chip_label, chip_kind, chip_icon);
            });
            ui.add_space(2.0);
            ui.separator();
            ui.add_space(2.0);
            text(ui, "WHAT'S IN THE BUNDLE", 10.5, Weight::Bold, INK3);
            let includes = [
                "The recording — controls, movement, world state, and coarse semantic block views (not screenshots)",
                "Session details — duration, quality flag, counts, and checksums",
                "A random contributor ID and a random take ID",
                "The Ferncove Data Grant and third-party notices",
            ];
            for item in includes {
                bullet_line(ui, Icon::Check, OK, item);
            }
            ui.add_space(2.0);
            ui.separator();
            ui.add_space(2.0);
            ui.horizontal(|ui| {
                icon(ui, Icon::Lock, 15.0, INK3);
                let w = (ui.available_width() - 2.0).max(120.0);
                ui.allocate_ui_with_layout(Vec2::new(w, 0.0), Layout::top_down(Align::Min), |ui| {
                    ui.set_max_width(w);
                    wrap_text(
                        ui,
                        "Nothing else. No display name, player alias, chat, logs, world save, or computer details. Dates are rounded to the hour.",
                        12.0,
                        Weight::Regular,
                        INK3,
                    );
                });
            });
            });
        });

        // Right: destination, consent, create
        card_frame().show(ui, |ui| {
            ui.vertical(|ui| {
            ui.set_width(right_w - 34.0);
            ui.spacing_mut().item_spacing.y = 6.0;
            text(ui, "Save to folder", 13.0, Weight::Semi, INK);
            ui.horizontal(|ui| {
                let bw = 86.0_f32.min(ui.available_width() * 0.4);
                let edit_w = (ui.available_width() - bw - 8.0).max(80.0);
                ui.add(
                    egui::TextEdit::singleline(&mut app.export_dir_input)
                        .font(FontId::new(12.0, FontFamily::Proportional))
                        .text_color(INK)
                        .desired_width(edit_w)
                        .margin(Margin::symmetric(8, 8)),
                );
                if button(ui, "Browse…", Btn::Secondary, BtnSize::Sm, Some(Icon::Folder), true).clicked() {
                    let start = {
                        let p = std::path::PathBuf::from(app.export_dir_input.trim());
                        if p.is_dir() {
                            p
                        } else {
                            std::env::var_os("USERPROFILE")
                                .map(std::path::PathBuf::from)
                                .unwrap_or_else(|| app.core.data.root.clone())
                        }
                    };
                    if let Some(dir) = rfd::FileDialog::new().set_directory(start).pick_folder() {
                        app.export_dir_input = dir.to_string_lossy().to_string();
                    }
                }
            });
            wrap_text(
                ui,
                "A new zip file is created here. Existing files are never overwritten.",
                12.0,
                Weight::Regular,
                INK3,
            );
            ui.add_space(4.0);
            ui.separator();
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                if checkbox_box(ui, app.export_consent).clicked() {
                    app.export_consent = !app.export_consent;
                }
                let w = (ui.available_width() - 2.0).max(120.0);
                ui.allocate_ui_with_layout(Vec2::new(w, 0.0), Layout::top_down(Align::Min), |ui| {
                    ui.set_max_width(w);
                    ui.spacing_mut().item_spacing.y = 3.0;
                    wrap_text(
                        ui,
                        "I agree to the Ferncove Data Grant for this export.",
                        13.0,
                        Weight::Regular,
                        INK2,
                    );
                    if link_button(ui, "Read the data grant", 12.0).clicked() {
                        app.show_grant = true;
                    }
                });
            });
            ui.add_space(6.0);
            let dir_ok = !app.export_dir_input.trim().is_empty();
            let enabled = app.export_consent && dir_ok;
            if button_wide(ui, "Create bundle", Btn::Primary, BtnSize::Lg, Some(Icon::Export), enabled).clicked() && enabled {
                app.start_export(session_id);
            }
            if let Some(err) = app.error.clone() {
                wrap_text(ui, &err, 12.0, Weight::Regular, ERR);
            }
            wrap_text(
                ui,
                "Works offline. Deleting this session later keeps any bundle you export.",
                12.0,
                Weight::Regular,
                INK3,
            );
            });
        });
    });
}

fn bullet_line(ui: &mut egui::Ui, ic: Icon, color: Color32, body: &str) {
    ui.horizontal(|ui| {
        icon(ui, ic, 14.0, color);
        let w = (ui.available_width() - 2.0).max(120.0);
        ui.allocate_ui_with_layout(Vec2::new(w, 0.0), Layout::top_down(Align::Min), |ui| {
            ui.set_max_width(w);
            wrap_text(ui, body, 12.0, Weight::Regular, INK2);
        });
    });
}

fn draw_export_progress(_app: &App, ui: &mut egui::Ui, stage: &str, done: u64, total: u64) {
    let time = ui.input(|i| i.time) as f32;
    ui.add_space(52.0);
    ui.vertical_centered(|ui| {
        let card_w = 520.0;
        egui::Frame::new()
            .fill(SURFACE)
            .stroke(Stroke::new(1.0_f32, LINE))
            .corner_radius(16)
            .inner_margin(Margin::same(24))
            .shadow(sh_float())
            .show(ui, |ui| {
                ui.set_width(card_w - 48.0);
                ui.spacing_mut().item_spacing.y = 8.0;
                spinner(ui, 26.0, ACCENT, time);
                text(ui, "Creating your bundle", 20.0, Weight::Bold, INK);
                wrap_text(ui, stage, 13.0, Weight::Regular, INK2);
                if total > 0 {
                    let frac = (done as f32 / total as f32).clamp(0.0, 1.0);
                    ui.add_space(2.0);
                    progress_bar(ui, frac, card_w - 48.0);
                    text(
                        ui,
                        &format!("{} of {}", human_bytes(done), human_bytes(total)),
                        12.0,
                        Weight::Regular,
                        INK3,
                    );
                }
                wrap_text(
                    ui,
                    "This only reads the session on this PC. Nothing is uploaded.",
                    12.0,
                    Weight::Regular,
                    INK3,
                );
            });
    });
}

fn draw_export_done(app: &mut App, ui: &mut egui::Ui, res: &ExportResult) {
    ui.add_space(24.0);
    ui.vertical_centered(|ui| {
        let (rect, _) = ui.allocate_exact_size(Vec2::splat(54.0), Sense::hover());
        ui.painter().circle_filled(rect.center(), 27.0, OK_BG);
        paint_icon(ui.painter(), Icon::Check, rect.shrink(15.0), OK);
        ui.add_space(8.0);
        text(ui, "Bundle ready.", 22.0, Weight::Bold, INK);
        ui.add_space(4.0);
        ui.allocate_ui_with_layout(Vec2::new(580.0, 0.0), Layout::top_down(Align::Center), |ui| {
            ui.set_width(580.0);
            wrap_text(
                ui,
                "Your copy is saved on this PC. Send it to the Ferncove project however you like, or keep it as a backup. Nothing was uploaded.",
                13.0,
                Weight::Regular,
                INK2,
            );
        });
        ui.add_space(12.0);
        let card_w = 580.0;
        egui::Frame::new()
            .fill(SURFACE)
            .stroke(Stroke::new(1.0_f32, LINE))
            .corner_radius(14)
            .inner_margin(Margin::symmetric(16, 12))
            .shadow(sh_rest())
            .show(ui, |ui| {
                ui.set_width(card_w - 34.0);
                ui.spacing_mut().item_spacing.y = 4.0;
                ui.with_layout(Layout::top_down(Align::Min), |ui| {
                    text(ui, "File", 11.0, Weight::Bold, INK3);
                    ui.add(
                        egui::Label::new(rich(res.path.to_string_lossy(), 12.5, Weight::Semi, INK))
                            .wrap()
                            .selectable(true),
                    );
                    ui.add_space(4.0);
                    ui.horizontal(|ui| {
                        icon(ui, Icon::Folder, 14.0, INK3);
                        text(ui, &format!("{} · bundle {}", human_bytes(res.bytes), &res.bundle_id[..8.min(res.bundle_id.len())]), 12.0, Weight::Regular, INK3);
                    });
                    ui.add_space(2.0);
                    text(ui, "SHA-256", 11.0, Weight::Bold, INK3);
                    ui.add(
                        egui::Label::new(
                            RichText::new(res.sha256.clone())
                                .font(FontId::new(11.5, FontFamily::Monospace))
                                .color(INK2),
                        )
                        .wrap()
                        .selectable(true),
                    );
                });
            });
        ui.add_space(14.0);
        let spacing = ui.spacing().item_spacing.x;
        let row_w = button_width(ui, "Show in folder", BtnSize::Lg, Some(Icon::Folder))
            + spacing
            + button_width(ui, "Done", BtnSize::Lg, None);
        ui.allocate_ui_with_layout(Vec2::new(row_w, 42.0), Layout::left_to_right(Align::Center), |ui| {
            if button(ui, "Show in folder", Btn::Primary, BtnSize::Lg, Some(Icon::Folder), true).clicked() {
                reveal_in_explorer(&res.path);
            }
            if button(ui, "Done", Btn::Secondary, BtnSize::Lg, None, true).clicked() {
                app.export_state = None;
                app.export_consent = false;
                app.phase = Phase::Idle;
                app.screen = Screen::Home;
            }
        });
        ui.add_space(8.0);
        wrap_text(
            ui,
            "A .sha256 file was saved next to the bundle. If you send it to the Ferncove project, include both files.",
            12.0,
            Weight::Regular,
            INK3,
        );
    });
}

fn draw_export_failed(app: &mut App, ui: &mut egui::Ui, err: &str) {
    ui.add_space(34.0);
    ui.vertical_centered(|ui| {
        let (rect, _) = ui.allocate_exact_size(Vec2::splat(54.0), Sense::hover());
        ui.painter().circle_filled(rect.center(), 27.0, ERR_BG);
        paint_icon(ui.painter(), Icon::X, rect.shrink(15.0), ERR);
        ui.add_space(8.0);
        text(ui, "We couldn't finish exporting.", 22.0, Weight::Bold, INK);
        ui.add_space(4.0);
        ui.allocate_ui_with_layout(Vec2::new(560.0, 0.0), Layout::top_down(Align::Center), |ui| {
            ui.set_width(560.0);
            wrap_text(
                ui,
                "Your session is still safe on this PC. Nothing was uploaded. Check that the folder is writable and has free space, then try again.",
                13.0,
                Weight::Regular,
                INK2,
            );
        });
        ui.add_space(10.0);
        egui::Frame::new()
            .fill(SAND)
            .corner_radius(10)
            .inner_margin(Margin::symmetric(14, 10))
            .show(ui, |ui| {
                ui.set_width(540.0);
                ui.with_layout(Layout::top_down(Align::Min), |ui| {
                    wrap_text(ui, err, 12.0, Weight::Regular, INK2);
                });
            });
        ui.add_space(14.0);
        let spacing = ui.spacing().item_spacing.x;
        let row_w = button_width(ui, "Try again", BtnSize::Lg, None)
            + spacing
            + button_width(ui, "Choose another folder", BtnSize::Lg, Some(Icon::Folder));
        ui.allocate_ui_with_layout(Vec2::new(row_w, 42.0), Layout::left_to_right(Align::Center), |ui| {
            if button(ui, "Try again", Btn::Primary, BtnSize::Lg, None, true).clicked() {
                app.retry_export();
            }
            if button(ui, "Choose another folder", Btn::Secondary, BtnSize::Lg, Some(Icon::Folder), true).clicked() {
                app.export_state = None;
                app.export_consent = false;
                app.error = None;
            }
        });
    });
}

// ---------------------------------------------------------------------------
// Library (Your sessions)
// ---------------------------------------------------------------------------

fn draw_library(app: &mut App, ui: &mut egui::Ui) {
    draw_banners(app, ui);
    text(ui, "Your sessions", 22.0, Weight::Bold, INK);
    text(
        ui,
        "Everything you've recorded, kept on this PC until you delete it.",
        12.5,
        Weight::Regular,
        INK3,
    );
    ui.add_space(8.0);
    let n = app.core.sessions.len();
    let counts = [0u8, 1, 2, 3, 4].map(|f| {
        app.core
            .sessions
            .iter()
            .filter(|s| filter_match(s, f))
            .count()
    });
    ui.horizontal(|ui| {
        let filters: [(&str, u8); 5] = [
            ("All", 0),
            ("On this PC", 1),
            ("Exported", 2),
            ("Has a note", 3),
            ("Couldn't use", 4),
        ];
        for (label, idx) in filters {
            if filter_tab(ui, label, counts[idx as usize], app.lib_filter == idx).clicked() {
                app.lib_filter = idx;
            }
        }
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if button(ui, "Open sessions folder", Btn::Secondary, BtnSize::Sm, Some(Icon::Folder), true).clicked() {
                app.open_data_folder();
            }
        });
    });
    ui.add_space(6.0);
    let shown_idx: Vec<usize> = app
        .core
        .sessions
        .iter()
        .enumerate()
        .filter(|(_, s)| filter_match(s, app.lib_filter))
        .map(|(i, _)| i)
        .collect();
    let list_w = ui.available_width();
    if shown_idx.is_empty() {
        egui::Frame::new()
            .fill(SURFACE)
            .stroke(Stroke::new(1.0_f32, LINE_STRONG))
            .corner_radius(14)
            .inner_margin(Margin::symmetric(20, 30))
            .show(ui, |ui| {
                ui.set_width(list_w - 42.0);
                ui.vertical_centered(|ui| {
                    icon_tile(ui, 38.0, SAND, None, Icon::Tray, INK3, 20.0);
                    ui.add_space(4.0);
                    text(
                        ui,
                        if n == 0 { "No sessions yet" } else { "No sessions here" },
                        13.5,
                        Weight::Semi,
                        INK,
                    );
                    ui.add_space(1.0);
                    wrap_text(
                        ui,
                        if n == 0 {
                            "When you finish playing, your session shows up here."
                        } else {
                            "Try another filter, or play a session to add one."
                        },
                        12.5,
                        Weight::Regular,
                        INK3,
                    );
                });
            });
    } else {
        egui::Frame::new()
            .fill(SURFACE)
            .stroke(Stroke::new(1.0_f32, LINE))
            .corner_radius(14)
            .inner_margin(Margin::same(0))
            .shadow(sh_rest())
            .show(ui, |ui| {
                const ROW_H: f32 = 56.0;
                let list_h = (shown_idx.len() as f32 * ROW_H).min(360.0);
                ui.set_width(list_w - 2.0);
                ui.set_min_height(list_h);
                ui.spacing_mut().item_spacing.y = 0.0;
                // Keep the list scrollable and only clone/lay out visible rows.
                egui::ScrollArea::vertical()
                    .max_height(list_h)
                    .auto_shrink([false, false])
                    .show_rows(ui, ROW_H, shown_idx.len(), |ui, range| {
                        ui.set_width(list_w - 2.0);
                        ui.spacing_mut().item_spacing.y = 0.0;
                        let total = shown_idx.len();
                        for i in range {
                            let idx = shown_idx[i];
                            let s = app.core.sessions[idx].clone();
                            let wname = world_name(app, &s.world_id);
                            library_row(app, ui, &s, &wname, list_w - 2.0, i + 1 == total);
                        }
                    });
            });
    }
    let total_bytes: u64 = app
        .core
        .sessions
        .iter()
        .filter_map(|s| s.validation.as_ref().map(|v| v.bytes))
        .sum();
    ui.add_space(8.0);
    text(
        ui,
        &format!(
            "{n} session{} · {} on this PC · Deleting frees space here.",
            if n == 1 { "" } else { "s" },
            human_bytes(total_bytes)
        ),
        12.0,
        Weight::Regular,
        INK3,
    );
}

fn library_row(app: &mut App, ui: &mut egui::Ui, s: &SessionRecord, world: &str, w: f32, last: bool) {
    let passed = session_passed(s);
    let resp = ui.allocate_ui_with_layout(
        Vec2::new(w, 56.0),
        Layout::left_to_right(Align::Center),
        |ui| {
            ui.add_space(16.0);
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 1.0;
                text(ui, &when_label(s.started_at), 13.5, Weight::Semi, INK);
                wrap_text(ui, &session_meta_line(world, s), 12.0, Weight::Regular, INK3);
            });
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.add_space(12.0);
                if button(ui, "Delete", Btn::QuietDanger, BtnSize::Sm, Some(Icon::Trash), true).clicked() {
                    app.confirm_delete = Some(s.session_id.clone());
                }
                if passed {
                    if button(ui, "Export", Btn::Secondary, BtnSize::Sm, None, true).clicked() {
                        app.open_export(&s.session_id);
                    }
                }
                if button(ui, if passed { "Details" } else { "Review" }, Btn::Ghost, BtnSize::Sm, None, true).clicked() {
                    app.open_result(&s.session_id);
                }
                ui.add_space(2.0);
                let (kind, label, ic) = session_chip(s);
                chip(ui, label, kind, ic);
            });
        },
    );
    if !last {
        let r = resp.response.rect;
        ui.painter().hline(r.x_range(), r.bottom(), Stroke::new(1.0_f32, LINE));
    }
}

// ---------------------------------------------------------------------------
// Settings and About
// ---------------------------------------------------------------------------

fn draw_settings(app: &mut App, ui: &mut egui::Ui) {
    draw_banners(app, ui);
    if app.settings_about {
        draw_about(app, ui);
        return;
    }
    ui.horizontal(|ui| {
        ui.vertical(|ui| {
            text(ui, "Settings", 22.0, Weight::Bold, INK);
            text(ui, "Simple on purpose. There isn't much to set up.", 12.5, Weight::Regular, INK3);
        });
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if link_button(ui, "About & privacy →", 12.5).clicked() {
                app.settings_about = true;
            }
        });
    });
    ui.add_space(10.0);
    let saved = !app.name_input.trim().is_empty() && app.name_input.trim() == app.core.profile.display_name;
    card_frame().show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.spacing_mut().item_spacing.y = 5.0;
        text(ui, "Display name", 13.0, Weight::Semi, INK);
        ui.horizontal(|ui| {
            let bw = if saved { 84.0 } else { 0.0 };
            let edit_w = (ui.available_width() - 112.0 - bw).max(160.0).min(320.0);
            let edit = ui.add(
                egui::TextEdit::singleline(&mut app.name_input)
                    .hint_text(RichText::new("Display name").color(Color32::from_rgb(0x6B, 0x77, 0x71)))
                    .font(FontId::new(14.0, FontFamily::Proportional))
                    .text_color(INK)
                    .desired_width(edit_w)
                    .char_limit(24)
                    .margin(Margin::symmetric(10, 8)),
            );
            if edit.changed() {
                app.error = None;
            }
            let name_ok = !app.name_input.trim().is_empty();
            if button(ui, "Save", Btn::Primary, BtnSize::Sm, None, name_ok).clicked() && name_ok {
                app.save_name();
            }
            if saved {
                ui.horizontal(|ui| {
                    icon(ui, Icon::Check, 13.0, OK);
                    text(ui, "Saved", 12.0, Weight::Semi, OK);
                });
            }
        });
        wrap_text(
            ui,
            "Shown on this PC only. Names are never included in exported bundles. A first name or nickname is fine.",
            12.0,
            Weight::Regular,
            INK3,
        );
    });
    ui.add_space(10.0);
    card_frame().show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.spacing_mut().item_spacing.y = 5.0;
        text(ui, "Save location", 13.0, Weight::Semi, INK);
        egui::Frame::new()
            .fill(SAND)
            .corner_radius(8)
            .inner_margin(Margin::symmetric(10, 7))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.with_layout(Layout::top_down(Align::Min), |ui| {
                    wrap_text(
                        ui,
                        &app.core.data.root.to_string_lossy(),
                        12.0,
                        Weight::Regular,
                        INK2,
                    );
                });
            });
        ui.horizontal(|ui| {
            if button(ui, "Open folder", Btn::Secondary, BtnSize::Sm, Some(Icon::Folder), true).clicked() {
                app.open_data_folder();
            }
        });
        ui.add_space(2.0);
        ui.separator();
        ui.add_space(2.0);
        let sessions = &app.core.sessions;
        let total_bytes: u64 = sessions
            .iter()
            .filter_map(|s| s.validation.as_ref().map(|v| v.bytes))
            .sum();
        let n = sessions.len();
        ui.horizontal(|ui| {
            ui.vertical(|ui| {
                text(ui, "Storage", 13.0, Weight::Semi, INK);
                wrap_text(
                    ui,
                    &format!(
                        "{} used by {n} session{}. Deleting a session frees its space right away.",
                        human_bytes(total_bytes),
                        if n == 1 { "" } else { "s" }
                    ),
                    12.0,
                    Weight::Regular,
                    INK3,
                );
            });
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if button(ui, "Manage sessions", Btn::Secondary, BtnSize::Sm, None, true).clicked() {
                    app.lib_filter = 0;
                    app.go_library();
                }
            });
        });
    });
    ui.add_space(10.0);
    card_frame().show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.spacing_mut().item_spacing.y = 5.0;
        ui.horizontal(|ui| {
            icon(ui, Icon::Lock, 16.0, ACCENT);
            wrap_text(
                ui,
                "Sessions are never uploaded by this app. Exporting only creates a copy on this PC.",
                13.0,
                Weight::Semi,
                ACCENT_INK,
            );
        });
        ui.add_space(2.0);
        ui.separator();
        ui.add_space(2.0);
        ui.horizontal(|ui| {
            ui.vertical(|ui| {
                text(ui, "Plain-language agreement", 13.0, Weight::Semi, INK);
                text(
                    ui,
                    "The short version you agreed to when you started.",
                    12.0,
                    Weight::Regular,
                    INK3,
                );
            });
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if button(ui, "Read", Btn::Secondary, BtnSize::Sm, None, true).clicked() {
                    app.show_privacy = true;
                }
            });
        });
    });
}

fn draw_about(app: &mut App, ui: &mut egui::Ui) {
    ui.horizontal(|ui| {
        if back_button(ui, "Settings").clicked() {
            app.settings_about = false;
        }
    });
    ui.add_space(2.0);
    ui.horizontal(|ui| {
        logo(ui, 24.0);
        ui.add_space(1.0);
        text(ui, "Ferncove Recorder", 18.0, Weight::Bold, INK);
    });
    text(
        ui,
        &format!("Version {} · Windows 10 and 11 · December 2026", crate::APP_VERSION),
        12.0,
        Weight::Regular,
        INK3,
    );
    ui.add_space(8.0);
    wrap_text(
        ui,
        "A small desktop app from the Ferncove project. It records human play sessions in Luanti with the Mineclonia game so a small AI can learn to play. Free, with no accounts, ads, or tracking.",
        13.0,
        Weight::Regular,
        INK2,
    );
    ui.add_space(8.0);
    egui::Frame::new()
        .fill(ACCENT_SOFT)
        .stroke(Stroke::new(1.0_f32, ACCENT_LINE))
        .corner_radius(12)
        .inner_margin(Margin::symmetric(14, 10))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                icon(ui, Icon::Shield, 16.0, ACCENT_INK);
                let w = (ui.available_width() - 2.0).max(120.0);
                ui.allocate_ui_with_layout(Vec2::new(w, 0.0), Layout::top_down(Align::Min), |ui| {
                    ui.set_max_width(w);
                    wrap_text(
                        ui,
                        "Recordings stay on this PC until you choose to share them. You can export or delete them at any time.",
                        12.5,
                        Weight::Regular,
                        ACCENT_INK,
                    );
                });
            });
        });
    ui.add_space(10.0);
    let rows: [(&str, &str, &str, u8); 3] = [
        (
            "How your data is used",
            "A plain-language privacy notice about what is recorded and what happens to exported bundles.",
            "Open",
            0,
        ),
        (
            "Data grant",
            "The plain-language terms that travel with every exported bundle.",
            "Open",
            1,
        ),
        (
            "Third-party notices",
            "Luanti, Mineclonia, and other open-source pieces in this package.",
            "View",
            2,
        ),
    ];
    card_frame().show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.spacing_mut().item_spacing.y = 4.0;
        for (i, (title, desc, action, which)) in rows.iter().enumerate() {
            if i > 0 {
                ui.separator();
            }
            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    text(ui, title, 13.0, Weight::Semi, INK);
                    wrap_text(ui, desc, 12.0, Weight::Regular, INK3);
                });
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if button(ui, action, Btn::Secondary, BtnSize::Sm, None, true).clicked() {
                        match which {
                            0 => app.show_privacy = true,
                            1 => app.show_grant = true,
                            _ => app.show_third_party = true,
                        }
                    }
                });
            });
        }
    });
    ui.add_space(10.0);
    wrap_text(
        ui,
        "Luanti and Mineclonia are independent open-source projects and are not affiliated with this app. No telemetry. No analytics. No account.",
        12.0,
        Weight::Regular,
        INK3,
    );
}

// ---------------------------------------------------------------------------
// Dialogs
// ---------------------------------------------------------------------------

fn modal<R>(ctx: &egui::Context, id: &str, width: f32, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    egui::Modal::new(Id::new(id))
        .backdrop_color(Color32::from_rgba_unmultiplied(16, 32, 26, 120))
        .frame(
            egui::Frame::new()
                .fill(SURFACE)
                .stroke(Stroke::new(1.0_f32, LINE))
                .corner_radius(16)
                .inner_margin(Margin::same(22))
                .shadow(sh_dialog()),
        )
        .show(ctx, |ui| {
            ui.set_width(width);
            add(ui)
        })
        .inner
}

fn draw_dialogs(app: &mut App, ctx: &egui::Context) {
    let esc = ctx.input(|i| i.key_pressed(egui::Key::Escape));

    if app.stop_confirm {
        let world = app.core.world.as_ref().map(|w| w.meta.display_name.clone()).unwrap_or_else(|| "Your world".into());
        let mut keep = esc;
        let mut confirm = false;
        modal(ctx, "dlg_stop", 420.0, |ui| {
            ui.spacing_mut().item_spacing.y = 8.0;
            text(ui, "Stop and save this session?", 18.0, Weight::Bold, INK);
            wrap_text(
                ui,
                "We'll close your world, finish the recording, and check it. Your session is saved on this PC — nothing is uploaded.",
                13.0,
                Weight::Regular,
                INK2,
            );
            egui::Frame::new()
                .fill(SAND)
                .corner_radius(10)
                .inner_margin(Margin::symmetric(12, 8))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    wrap_text(
                        ui,
                        &format!("{world} stays saved. You can continue it next time."),
                        12.5,
                        Weight::Semi,
                        INK,
                    );
                });
            ui.add_space(4.0);
            right_row(ui, 36.0, |ui| {
                if button(ui, "Stop & Save", Btn::Primary, BtnSize::Md, Some(Icon::Stop), true).clicked() {
                    confirm = true;
                }
                if button(ui, "Keep playing", Btn::Secondary, BtnSize::Md, None, true).clicked() {
                    keep = true;
                }
            });
            right_row(ui, 18.0, |ui| {
                text(ui, "Esc keeps playing", 11.5, Weight::Regular, INK3);
            });
        });
        if confirm {
            app.stop_confirm = false;
            app.begin_stop();
        } else if keep {
            app.stop_confirm = false;
        }
    }

    if app.confirm_new_world {
        let old = app
            .core
            .world
            .as_ref()
            .map(|w| w.meta.display_name.clone())
            .unwrap_or_else(|| "Your current world".into());
        let mut cancel = esc;
        let mut confirm = false;
        modal(ctx, "dlg_new_world", 420.0, |ui| {
            ui.spacing_mut().item_spacing.y = 8.0;
            text(ui, "Start a new world?", 18.0, Weight::Bold, INK);
            wrap_text(
                ui,
                &format!("A fresh world will be created and you'll start in it. {old} stays saved on this PC, but new sessions will use the fresh world."),
                13.0,
                Weight::Regular,
                INK2,
            );
            ui.add_space(4.0);
            right_row(ui, 36.0, |ui| {
                if button(ui, "Start a new world", Btn::Primary, BtnSize::Md, Some(Icon::Plus), true).clicked() {
                    confirm = true;
                }
                if button(ui, "Keep this world", Btn::Secondary, BtnSize::Md, None, true).clicked() {
                    cancel = true;
                }
            });
            right_row(ui, 18.0, |ui| {
                text(ui, "Esc keeps this world", 11.5, Weight::Regular, INK3);
            });
        });
        if confirm {
            app.confirm_new_world = false;
            app.start_new_world();
        } else if cancel {
            app.confirm_new_world = false;
        }
    }

    if let Some(id) = app.confirm_delete.clone() {
        if let Some(s) = app.core.session(&id).cloned() {
            let wname = world_name(app, &s.world_id);
            let exported = !s.exports.is_empty();
            let mut keep = esc;
            let mut confirm = false;
            modal(ctx, "dlg_delete", 440.0, |ui| {
                ui.spacing_mut().item_spacing.y = 8.0;
                text(ui, "Delete this session?", 18.0, Weight::Bold, INK);
                text(
                    ui,
                    &format!("{} · {} · {}", when_label(s.started_at), wname, human_duration(s.duration_s)),
                    12.0,
                    Weight::Regular,
                    INK3,
                );
                if exported {
                    wrap_text(
                        ui,
                        &format!("This removes “{}” from this PC. A bundle you exported earlier stays wherever you saved it.", when_label(s.started_at)),
                        13.0,
                        Weight::Regular,
                        INK2,
                    );
                } else {
                    wrap_text(
                        ui,
                        &format!("This removes “{}” from this PC. It hasn't been exported, so it can't be recovered.", when_label(s.started_at)),
                        13.0,
                        Weight::Regular,
                        INK2,
                    );
                }
                ui.add_space(4.0);
                right_row(ui, 36.0, |ui| {
                    if button(ui, "Delete from this PC", Btn::Danger, BtnSize::Md, Some(Icon::Trash), true).clicked() {
                        confirm = true;
                    }
                    if button(ui, "Keep it", Btn::Secondary, BtnSize::Md, None, true).clicked() {
                        keep = true;
                    }
                });
                right_row(ui, 18.0, |ui| {
                    text(ui, "Esc keeps it", 11.5, Weight::Regular, INK3);
                });
            });
            if confirm {
                app.delete_session(&id);
                app.confirm_delete = None;
            } else if keep {
                app.confirm_delete = None;
            }
        } else {
            app.confirm_delete = None;
        }
    }

    if app.show_privacy {
        let mut close = esc;
        modal(ctx, "dlg_privacy", 560.0, |ui| {
            text(ui, "Privacy notice & plain-language agreement", 18.0, Weight::Bold, INK);
            text(ui, "Version 1.0 · December 2026", 12.0, Weight::Regular, INK3);
            ui.add_space(6.0);
            egui::ScrollArea::vertical()
                .max_height(356.0)
                .auto_shrink([false, true])
                .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysVisible)
                .show(ui, |ui| {
                    legal_text(ui, PRIVACY);
                });
            ui.add_space(8.0);
            right_row(ui, 36.0, |ui| {
                if button(ui, "Close", Btn::Primary, BtnSize::Md, None, true).clicked() {
                    close = true;
                }
                text(ui, "Esc closes", 11.5, Weight::Regular, INK3);
            });
        });
        if close {
            app.show_privacy = false;
        }
    }

    if app.show_grant {
        let mut close = esc;
        modal(ctx, "dlg_grant", 560.0, |ui| {
            text(ui, "Ferncove Data Grant", 18.0, Weight::Bold, INK);
            text(ui, "Version 1.0 · December 2026", 12.0, Weight::Regular, INK3);
            ui.add_space(6.0);
            egui::ScrollArea::vertical()
                .max_height(356.0)
                .auto_shrink([false, true])
                .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysVisible)
                .show(ui, |ui| {
                    legal_text(ui, DATA_GRANT);
                });
            ui.add_space(8.0);
            right_row(ui, 36.0, |ui| {
                if button(ui, "Close", Btn::Primary, BtnSize::Md, None, true).clicked() {
                    close = true;
                }
                text(ui, "Esc closes", 11.5, Weight::Regular, INK3);
            });
        });
        if close {
            app.show_grant = false;
        }
    }

    if app.show_third_party {
        let mut close = esc;
        modal(ctx, "dlg_third_party", 560.0, |ui| {
            text(ui, "Third-party notices", 18.0, Weight::Bold, INK);
            ui.add_space(6.0);
            egui::ScrollArea::vertical()
                .max_height(380.0)
                .auto_shrink([false, true])
                .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysVisible)
                .show(ui, |ui| {
                    legal_text(ui, THIRD_PARTY);
                });
            ui.add_space(8.0);
            right_row(ui, 36.0, |ui| {
                if button(ui, "Close", Btn::Primary, BtnSize::Md, None, true).clicked() {
                    close = true;
                }
                text(ui, "Esc closes", 11.5, Weight::Regular, INK3);
            });
        });
        if close {
            app.show_third_party = false;
        }
    }
}

fn legal_text(ui: &mut egui::Ui, text_src: &str) {
    let lines: Vec<&str> = text_src.lines().collect();
    let mut first_content = true;
    for (i, raw) in lines.iter().enumerate() {
        let line = raw.trim_end();
        if line.trim().is_empty() {
            ui.add_space(7.0);
            continue;
        }
        if first_content {
            first_content = false;
            text(ui, line.trim(), 14.0, Weight::Bold, INK);
            continue;
        }
        // Section headings: short lines with no sentence punctuation.
        let next_blank = lines.get(i + 1).map(|l| l.trim().is_empty()).unwrap_or(true);
        let is_heading = !line.starts_with('-')
            && !line.starts_with(' ')
            && line.len() < 56
            && (next_blank || !line.trim_end().ends_with('.'));
        if is_heading && !line.contains('.') && !line.contains(':') && !line.contains(',') {
            ui.add_space(3.0);
            text(ui, line.trim(), 12.5, Weight::Bold, INK);
            continue;
        }
        if let Some(rest) = line.strip_prefix("- ") {
            ui.horizontal(|ui| {
                text(ui, "•", 12.5, Weight::Semi, ACCENT);
                let w = (ui.available_width() - 2.0).max(120.0);
                ui.allocate_ui_with_layout(Vec2::new(w, 0.0), Layout::top_down(Align::Min), |ui| {
                    ui.set_max_width(w);
                    wrap_text(ui, rest.trim(), 12.5, Weight::Regular, INK2);
                });
            });
        } else {
            wrap_text(ui, line.trim(), 12.5, Weight::Regular, INK2);
        }
    }
}
