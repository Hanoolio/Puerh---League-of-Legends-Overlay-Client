use eframe::egui::{
    self, Color32, CornerRadius, Frame, Margin, Pos2, RichText, Sense, Stroke, Vec2,
    ViewportBuilder, ViewportCommand, ViewportId,
};

use crate::lcu::{LcuSnapshot, LiveGameStats};
use crate::settings::InGameHudMode;
use crate::theme::{self, palette};

pub const DEFAULT_WIDGET_POS: Pos2 = Pos2::new(32.0, 32.0);

pub struct OverlayState {
    pub visible: bool,
    pub edit_mode: bool,
    pub widget_pos: Pos2,
    pub reset_pos_requested: bool,
    pub ingame_hud_mode: InGameHudMode,
    pub lcu: LcuSnapshot,
}

impl OverlayState {
    pub fn from_saved(visible: bool, pos: Pos2, ingame_hud_mode: InGameHudMode) -> Self {
        Self {
            visible,
            edit_mode: false,
            widget_pos: pos,
            reset_pos_requested: false,
            ingame_hud_mode,
            lcu: LcuSnapshot::default(),
        }
    }
}

pub fn show_overlay_viewport(ctx: &egui::Context, state: &mut OverlayState) -> bool {
    let viewport_id = ViewportId::from_hash_of("puerh_overlay_viewport");
    let mut position_changed = false;

    let hide_for_ingame =
        state.lcu.is_in_game() && state.ingame_hud_mode == InGameHudMode::Hidden && !state.edit_mode;

    if !state.visible || hide_for_ingame {
        ctx.send_viewport_cmd_to(viewport_id, ViewportCommand::Visible(false));
        return false;
    }

    let (width, height) = if state.lcu.is_in_champ_select() {
        (405.0, 355.0)
    } else if state.lcu.is_in_game() {
        match state.ingame_hud_mode {
            InGameHudMode::Full => (415.0, 265.0),
            InGameHudMode::Compact => (380.0, 125.0),
            InGameHudMode::Hidden => (340.0, 110.0),
        }
    } else {
        (340.0, 110.0)
    };

    let builder = ViewportBuilder::default()
        .with_title("Puerh Overlay HUD")
        .with_inner_size([width, height])
        .with_position(state.widget_pos)
        .with_decorations(false)
        .with_transparent(true)
        .with_always_on_top()
        .with_taskbar(false)
        .with_resizable(false)
        .with_mouse_passthrough(!state.edit_mode);

    ctx.show_viewport_immediate(viewport_id, builder, |ctx, _class| {
        ctx.send_viewport_cmd(ViewportCommand::Visible(true));
        ctx.send_viewport_cmd(ViewportCommand::InnerSize(Vec2::new(width, height)));
        ctx.send_viewport_cmd(ViewportCommand::MousePassthrough(!state.edit_mode));

        if state.reset_pos_requested {
            ctx.send_viewport_cmd(ViewportCommand::OuterPosition(state.widget_pos));
            state.reset_pos_requested = false;
        }

        if let Some(outer) = ctx.input(|i| i.viewport().outer_rect) {
            let new_pos = outer.min;
            if (new_pos.x - state.widget_pos.x).abs() > 0.5
                || (new_pos.y - state.widget_pos.y).abs() > 0.5
            {
                state.widget_pos = new_pos;
                position_changed = true;
            }
        }

        let border_color = if state.edit_mode {
            palette::ACCENT_GOLD
        } else {
            palette::BORDER_WARM
        };

        let frame = Frame::new()
            .fill(Color32::from_rgba_unmultiplied(24, 21, 18, 232))
            .stroke(Stroke::new(if state.edit_mode { 1.8 } else { 1.2 }, border_color))
            .corner_radius(CornerRadius::same(10))
            .inner_margin(Margin::same(12));

        egui::CentralPanel::default().frame(frame).show(ctx, |ui| {
            let drag_area = ui.max_rect();
            if state.edit_mode {
                let drag_resp = ui.interact(
                    drag_area,
                    ui.scope_id().with("overlay_drag_surface"),
                    Sense::drag(),
                );
                if drag_resp.dragged() {
                    ui.ctx().send_viewport_cmd(ViewportCommand::StartDrag);
                }
            }

            // Header bar
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new("Puerh · Teahouse HUD")
                        .color(palette::ACCENT_GOLD)
                        .strong()
                        .size(14.5),
                );

                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if state.edit_mode {
                        ui.label(
                            RichText::new("DRAG (F8)")
                                .color(palette::ACCENT_GOLD)
                                .monospace()
                                .strong()
                                .size(12.5),
                        );
                    } else if let Some(live) = &state.lcu.live_game {
                        ui.label(
                            RichText::new(live.formatted_clock())
                                .color(palette::ACCENT_JADE)
                                .monospace()
                                .strong()
                                .size(13.5),
                        );
                    } else {
                        let (status_txt, status_col) = if state.lcu.connected {
                            (state.lcu.gameflow_phase.as_str(), palette::ACCENT_JADE)
                        } else {
                            ("LCU OFFLINE", palette::TEXT_MUTED)
                        };
                        ui.label(
                            RichText::new(status_txt)
                                .color(status_col)
                                .monospace()
                                .size(12.5),
                        );
                    }
                });
            });

            ui.add_space(4.0);
            theme::draw_gongfu_divider(ui);
            ui.add_space(4.0);

            if state.lcu.is_in_champ_select() {
                render_champ_select_hud(ui, &state.lcu);
            } else if let Some(live) = &state.lcu.live_game {
                render_live_game_hud(ui, live, state.ingame_hud_mode);
            } else {
                ui.label(
                    RichText::new(&state.lcu.rune_status)
                        .color(palette::TEXT_PRIMARY)
                        .size(13.0),
                );
            }
        });
    });

    position_changed
}

fn render_champ_select_hud(ui: &mut egui::Ui, lcu: &LcuSnapshot) {
    ui.horizontal(|ui| {
        let champ_label = if lcu.local_champion_name.is_empty() {
            "Selecting Champion...".to_string()
        } else {
            format!("{} ({})", lcu.local_champion_name, lcu.local_role)
        };
        ui.label(
            RichText::new(champ_label)
                .color(palette::ACCENT_JADE)
                .strong()
                .size(14.0),
        );
    });

    if let Some(runes) = &lcu.imported_runes {
        ui.add_space(4.0);
        Frame::new()
            .fill(Color32::from_rgb(30, 26, 22))
            .stroke(Stroke::new(1.0, palette::BORDER_WARM))
            .corner_radius(CornerRadius::same(6))
            .inner_margin(Margin::same(6))
            .show(ui, |ui| {
                ui.label(
                    RichText::new(format!(
                        "{} · {} + {}",
                        runes.keystone_name, runes.primary_style_name, runes.sub_style_name
                    ))
                    .color(palette::ACCENT_GOLD)
                    .strong()
                    .size(13.0),
                );
                if runes.perk_names.len() >= 9 {
                    ui.label(
                        RichText::new(runes.perk_names[1..6].join(" · "))
                            .color(palette::TEXT_PRIMARY)
                            .size(12.0),
                    );
                    ui.label(
                        RichText::new(runes.perk_names[6..9].join(" · "))
                            .color(palette::TEXT_MUTED)
                            .size(11.5),
                    );
                }
            });
    } else {
        ui.label(
            RichText::new(&lcu.rune_status)
                .color(palette::TEXT_MUTED)
                .size(12.5),
        );
    }

    ui.add_space(6.0);
    ui.label(
        RichText::new("Allies")
            .color(palette::ACCENT_GOLD)
            .strong()
            .size(12.5),
    );
    for ally in &lcu.allies {
        ui.horizontal(|ui| {
            ui.label(
                RichText::new(format!("{:<3}", ally.role))
                    .color(palette::ACCENT_GOLD)
                    .monospace()
                    .size(12.0),
            );
            let col = if ally.is_local_player {
                palette::ACCENT_JADE
            } else {
                palette::TEXT_PRIMARY
            };
            ui.label(
                RichText::new(format!(
                    "{} · {}",
                    ally.champion_name,
                    ally.display_riot_id()
                ))
                .color(col)
                .size(12.0),
            );
        });
    }

    let locked_enemies: Vec<_> = lcu
        .enemies
        .iter()
        .filter(|e| e.champion_id > 0)
        .map(|e| e.champion_name.as_str())
        .collect();
    if !locked_enemies.is_empty() {
        ui.add_space(4.0);
        ui.label(
            RichText::new(format!("Enemies: {}", locked_enemies.join(" · ")))
                .color(Color32::from_rgb(235, 145, 130))
                .size(12.0),
        );
    }
}

fn render_live_game_hud(ui: &mut egui::Ui, live: &LiveGameStats, mode: InGameHudMode) {
    // Primary performance strip: Champ Lv | K/D/A | CS (CS/m) | Gold
    ui.horizontal(|ui| {
        ui.label(
            RichText::new(format!("{} Lv{}", live.my_champion, live.my_level))
                .color(palette::ACCENT_JADE)
                .strong()
                .size(13.5),
        );
        ui.label(RichText::new("·").color(palette::TEXT_MUTED));
        ui.label(
            RichText::new(format!(
                "{}/{}/{}",
                live.my_kills, live.my_deaths, live.my_assists
            ))
            .color(palette::TEXT_PRIMARY)
            .monospace()
            .strong()
            .size(13.0),
        );
        ui.label(RichText::new("·").color(palette::TEXT_MUTED));
        ui.label(
            RichText::new(format!("{} CS ({:.1}/m)", live.my_cs, live.my_cs_per_min))
                .color(palette::ACCENT_GOLD)
                .monospace()
                .size(13.0),
        );
        ui.label(RichText::new("·").color(palette::TEXT_MUTED));
        let gold_col = if live.current_gold >= 1300 {
            palette::ACCENT_GOLD
        } else {
            palette::TEXT_MUTED
        };
        ui.label(
            RichText::new(format!("{}g", live.current_gold))
                .color(gold_col)
                .monospace()
                .strong()
                .size(13.0),
        );
    });

    // Objective timers bar
    ui.add_space(5.0);
    Frame::new()
        .fill(Color32::from_rgb(30, 26, 22))
        .stroke(Stroke::new(1.0, palette::BORDER_WARM))
        .corner_radius(CornerRadius::same(6))
        .inner_margin(Margin::symmetric(8, 5))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                for (idx, obj) in live.objectives.iter().enumerate() {
                    if idx > 0 {
                        ui.add_space(6.0);
                    }
                    ui.label(
                        RichText::new(format!("{}:", obj.label))
                            .color(palette::TEXT_MUTED)
                            .size(12.0),
                    );
                    let col = if obj.is_alive {
                        palette::ACCENT_JADE
                    } else {
                        palette::ACCENT_GOLD
                    };
                    ui.label(
                        RichText::new(&obj.status)
                            .color(col)
                            .monospace()
                            .strong()
                            .size(12.0),
                    );
                }
            });
        });

    if mode == InGameHudMode::Compact || live.enemies.is_empty() {
        return;
    }

    // Enemy lane / item snapshot
    ui.add_space(6.0);
    for enemy in &live.enemies {
        ui.horizontal(|ui| {
            ui.label(
                RichText::new(format!("{:<3}", enemy.position))
                    .color(palette::ACCENT_GOLD)
                    .monospace()
                    .size(11.5),
            );
            ui.label(
                RichText::new(format!("{} Lv{}", enemy.champion_name, enemy.level))
                    .color(palette::TEXT_PRIMARY)
                    .size(12.0),
            );
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.label(
                    RichText::new(format!(
                        "{}/{}/{} · {} CS · {} items",
                        enemy.kills, enemy.deaths, enemy.assists, enemy.cs, enemy.item_count
                    ))
                    .color(palette::TEXT_MUTED)
                    .monospace()
                    .size(11.5),
                );
            });
        });
    }
}