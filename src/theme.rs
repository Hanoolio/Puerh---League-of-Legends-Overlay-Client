use std::io::Cursor;

use eframe::egui::{
    self, Color32, CornerRadius, FontId, IconData, Id, Margin, Pos2, Rect, RichText, Sense, Stroke,
    TextStyle, Visuals, collapsing_header::CollapsingState, pos2, vec2,
};

/// Core color palette inspired by aged Pu-erh tea and dark charcoal, tuned for high legibility.
pub mod palette {
    use eframe::egui::Color32;

    pub const BG_BASE: Color32 = Color32::from_rgb(18, 16, 14);
    pub const BG_CARD: Color32 = Color32::from_rgb(34, 30, 26);
    pub const BG_WIDGET: Color32 = Color32::from_rgb(52, 45, 39);

    pub const BORDER_WARM: Color32 = Color32::from_rgb(118, 100, 80);
    pub const ACCENT_GOLD: Color32 = Color32::from_rgb(245, 198, 112);
    pub const ACCENT_JADE: Color32 = Color32::from_rgb(126, 224, 164);
    pub const ACCENT_CLAY: Color32 = Color32::from_rgb(192, 114, 76);

    pub const TEXT_PRIMARY: Color32 = Color32::from_rgb(255, 251, 243);
    pub const TEXT_MUTED: Color32 = Color32::from_rgb(219, 211, 198);

    pub fn bg_overlay_card() -> Color32 {
        Color32::from_rgba_unmultiplied(20, 17, 15, 242)
    }
}

/// Applies the Pu-erh dark theme, high-contrast light-grey/ivory text, and larger font sizes.
pub fn apply_puerh_theme(ctx: &egui::Context) {
    let mut visuals = Visuals::dark();

    visuals.panel_fill = palette::BG_BASE;
    visuals.window_fill = palette::BG_CARD;
    visuals.window_stroke = Stroke::new(1.2, palette::BORDER_WARM);
    visuals.window_corner_radius = CornerRadius::same(8);
    visuals.override_text_color = Some(palette::TEXT_PRIMARY);
    visuals.weak_text_color = Some(palette::TEXT_MUTED);
    visuals.extreme_bg_color = Color32::from_rgb(24, 20, 17);

    visuals.widgets.noninteractive.bg_fill = palette::BG_CARD;
    visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0, palette::BORDER_WARM);
    visuals.widgets.noninteractive.fg_stroke = Stroke::new(1.2, palette::TEXT_PRIMARY);
    visuals.widgets.noninteractive.corner_radius = CornerRadius::same(6);

    visuals.widgets.inactive.bg_fill = palette::BG_WIDGET;
    visuals.widgets.inactive.bg_stroke = Stroke::new(1.1, palette::BORDER_WARM);
    visuals.widgets.inactive.fg_stroke = Stroke::new(1.3, palette::TEXT_PRIMARY);
    visuals.widgets.inactive.corner_radius = CornerRadius::same(6);

    visuals.widgets.hovered.bg_fill = Color32::from_rgb(70, 59, 50);
    visuals.widgets.hovered.bg_stroke = Stroke::new(1.3, palette::ACCENT_GOLD);
    visuals.widgets.hovered.fg_stroke = Stroke::new(1.4, palette::TEXT_PRIMARY);
    visuals.widgets.hovered.corner_radius = CornerRadius::same(6);

    visuals.widgets.active.bg_fill = Color32::from_rgb(86, 72, 60);
    visuals.widgets.active.bg_stroke = Stroke::new(1.5, palette::ACCENT_GOLD);
    visuals.widgets.active.fg_stroke = Stroke::new(1.5, palette::ACCENT_GOLD);
    visuals.widgets.active.corner_radius = CornerRadius::same(6);

    visuals.selection.bg_fill = Color32::from_rgba_unmultiplied(245, 198, 112, 85);
    visuals.selection.stroke = Stroke::new(1.2, palette::ACCENT_GOLD);

    ctx.set_theme(egui::Theme::Dark);
    ctx.set_visuals_of(egui::Theme::Dark, visuals.clone());
    ctx.set_visuals_of(egui::Theme::Light, visuals);

    ctx.all_styles_mut(|style| {
        style
            .text_styles
            .insert(TextStyle::Heading, FontId::proportional(24.0));
        style
            .text_styles
            .insert(TextStyle::Heading, FontId::proportional(24.0));
        style
            .text_styles
            .insert(TextStyle::Body, FontId::proportional(16.0));
        style
            .text_styles
            .insert(TextStyle::Button, FontId::proportional(15.5));
        style
            .text_styles
            .insert(TextStyle::Monospace, FontId::monospace(15.0));
        style
            .text_styles
            .insert(TextStyle::Small, FontId::proportional(14.0));
        style.spacing.item_spacing = vec2(9.0, 7.0);
        style.spacing.button_padding = vec2(11.0, 6.0);
    });
}

/// Loads `assets/puerh_star.ico` as RGBA IconData for the application window and taskbar.
pub fn build_puerh_icon() -> IconData {
    let ico_bytes = include_bytes!("../assets/puerh_star.ico");
    if let Ok(icon_dir) = ico::IconDir::read(Cursor::new(ico_bytes))
        && let Some(best) = icon_dir
            .entries()
            .iter()
            .max_by_key(|entry| (entry.width(), entry.bits_per_pixel()))
        && let Ok(image) = best.decode()
    {
        return IconData {
            rgba: image.rgba_data().to_vec(),
            width: image.width(),
            height: image.height(),
        };
    }

    build_fallback_icon()
}

fn build_fallback_icon() -> IconData {
    const SIZE: usize = 32;
    let mut rgba = vec![0u8; SIZE * SIZE * 4];
    for chunk in rgba.chunks_exact_mut(4) {
        chunk[0] = 24;
        chunk[1] = 20;
        chunk[2] = 17;
        chunk[3] = 255;
    }
    IconData {
        rgba,
        width: SIZE as u32,
        height: SIZE as u32,
    }
}

/// Paints a small vector tea leaf with golden center vein.
pub fn draw_tea_leaf(painter: &egui::Painter, center: Pos2, scale: f32, angle_rad: f32) {
    let rot = |dx: f32, dy: f32| -> Pos2 {
        let (sin_a, cos_a) = angle_rad.sin_cos();
        pos2(
            center.x + (dx * cos_a - dy * sin_a) * scale,
            center.y + (dx * sin_a + dy * cos_a) * scale,
        )
    };

    let pts = vec![
        rot(-7.0, 0.0),
        rot(-3.0, -3.5),
        rot(3.0, -3.0),
        rot(7.5, 0.0),
        rot(3.0, 3.0),
        rot(-3.0, 3.5),
    ];
    painter.add(egui::Shape::convex_polygon(
        pts,
        palette::ACCENT_JADE,
        Stroke::new(0.9, palette::ACCENT_GOLD),
    ));
    painter.line_segment(
        [rot(-6.0, 0.0), rot(6.5, 0.0)],
        Stroke::new(1.0, palette::ACCENT_GOLD),
    );
}

/// Paints a miniature Gongfu teacup (`pinming bei`) on a saucer.
pub fn draw_gongfu_cup(painter: &egui::Painter, center: Pos2, scale: f32) {
    let cup = vec![
        pos2(center.x - 7.0 * scale, center.y - 3.2 * scale),
        pos2(center.x + 7.0 * scale, center.y - 3.2 * scale),
        pos2(center.x + 4.5 * scale, center.y + 4.0 * scale),
        pos2(center.x - 4.5 * scale, center.y + 4.0 * scale),
    ];
    painter.add(egui::Shape::convex_polygon(
        cup,
        palette::ACCENT_CLAY,
        Stroke::new(1.1, palette::ACCENT_GOLD),
    ));
    painter.line_segment(
        [
            pos2(center.x - 8.5 * scale, center.y + 4.6 * scale),
            pos2(center.x + 8.5 * scale, center.y + 4.6 * scale),
        ],
        Stroke::new(1.3, palette::ACCENT_GOLD),
    );
}

/// Draws a decorative Gongfu tea tray divider with flanking tea leaves and a tiny teacup.
pub fn draw_gongfu_divider(ui: &mut egui::Ui) {
    let width = ui.available_width();
    let (rect, _) = ui.allocate_exact_size(vec2(width, 18.0), Sense::hover());
    let p = ui.painter_at(rect);
    let c = rect.center();

    p.line_segment(
        [pos2(rect.left() + 4.0, c.y), pos2(c.x - 28.0, c.y)],
        Stroke::new(1.0, palette::BORDER_WARM),
    );
    p.line_segment(
        [pos2(c.x + 28.0, c.y), pos2(rect.right() - 4.0, c.y)],
        Stroke::new(1.0, palette::BORDER_WARM),
    );

    draw_gongfu_cup(&p, c, 1.0);
    draw_tea_leaf(&p, pos2(c.x - 18.0, c.y), 0.85, -0.35);
    draw_tea_leaf(&p, pos2(c.x + 18.0, c.y), 0.85, 0.35);
}

/// Paints subtle paired tea leaves in the top-right corner of a card.
pub fn draw_card_tea_accent(painter: &egui::Painter, card_rect: Rect) {
    let anchor = pos2(card_rect.right() - 16.0, card_rect.top() + 14.0);
    draw_tea_leaf(painter, anchor, 0.72, -0.45);
    draw_tea_leaf(painter, pos2(anchor.x - 10.0, anchor.y + 4.0), 0.58, -1.05);
}

/// Renders a collapsible Gongfu card with a clickable header, optional right status badge,
/// and subtle tea-leaf corner accents.
pub fn draw_collapsible_tea_card(
    ui: &mut egui::Ui,
    id_source: &str,
    title: &str,
    badge: Option<(&str, Color32)>,
    default_open: bool,
    add_body: impl FnOnce(&mut egui::Ui),
) {
    let id = Id::unique(id_source);
    let mut state = CollapsingState::load_with_default_open(ui.ctx(), id, default_open);

    let card_resp = egui::Frame::new()
        .fill(palette::BG_CARD)
        .stroke(Stroke::new(1.1, palette::BORDER_WARM))
        .corner_radius(CornerRadius::same(8))
        .inner_margin(Margin::same(14))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());

            let header_resp = ui.horizontal(|ui| {
                let arrow = if state.is_open() { "▾" } else { "▸" };
                ui.label(
                    RichText::new(format!("{arrow}  {title}"))
                        .color(palette::ACCENT_GOLD)
                        .strong()
                        .size(16.5),
                );

                if let Some((badge_text, badge_color)) = badge {
                    ui.add_space(6.0);
                    ui.label(
                        RichText::new(badge_text)
                            .color(badge_color)
                            .strong()
                            .size(13.5),
                    );
                }

                ui.add_space(28.0);
            });

            let click_rect = header_resp.response.rect;
            let interact = ui.interact(click_rect, id.with("header_click"), Sense::click());
            if interact.hovered() {
                ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
            }
            if interact.clicked() {
                state.toggle(ui);
            }

            if state.is_open() {
                ui.add_space(8.0);
                state.show_body_unindented(ui, |ui| {
                    add_body(ui);
                });
            }
        });

    draw_card_tea_accent(ui.painter(), card_resp.response.rect);
    state.store(ui.ctx());
}