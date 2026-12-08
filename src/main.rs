#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod adblock_engine;
mod browser;
mod lcu;
mod overlay;
mod settings;
mod theme;

use std::collections::HashSet;
use std::mem::size_of;
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver};
use std::time::{Duration, Instant};

use adblock::Engine;
use eframe::egui::{
    self, Color32, CornerRadius, Frame, Margin, Pos2, Rect, RichText, Stroke, Vec2,
    ViewportCommand, ViewportId, pos2,
};
use global_hotkey::hotkey::{Code, HotKey};
use global_hotkey::{GlobalHotKeyEvent, GlobalHotKeyManager, HotKeyState};
use raw_window_handle::HasWindowHandle;
use windows::Win32::Foundation::CloseHandle;
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
};
use windows::Win32::System::ProcessStatus::{GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS};
use windows::Win32::System::Threading::{
    GetCurrentProcessId, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_VM_READ,
};

use crate::browser::{BrowserManager, ParentWindowHandle};
use crate::lcu::{LcuCommand, LcuService, LcuSnapshot};
use crate::overlay::{DEFAULT_WIDGET_POS, OverlayState};
use crate::settings::{AppSettings, BrowserTab, InGameHudMode, RIOT_REGIONS, ZOOM_PRESETS};
use crate::theme::palette;

const COMPACT_SIZE: [f32; 2] = [520.0, 760.0];
const SIDEBAR_WIDTH: f32 = 510.0;
const SINGLE_BROWSER_SIZE: [f32; 2] = [1380.0, 820.0];
const SPLIT_BROWSER_SIZE: [f32; 2] = [1660.0, 860.0];

fn main() -> eframe::Result<()> {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("Puerh · The Teahouse")
            .with_icon(Arc::new(theme::build_puerh_icon()))
            .with_inner_size(COMPACT_SIZE)
            .with_min_inner_size([460.0, 520.0])
            .with_transparent(true),
        ..Default::default()
    };

    eframe::run_native(
        "Puerh",
        options,
        Box::new(|cc| Ok(Box::new(PuerhApp::new(cc)))),
    )
}

/// Samples active Working Set RAM for Puerh and any child WebView2 processes once per second.
struct RamMonitor {
    app_mb: f64,
    browser_mb: f64,
    last_sample: Instant,
}

impl RamMonitor {
    fn new() -> Self {
        let mut monitor = Self {
            app_mb: 0.0,
            browser_mb: 0.0,
            last_sample: Instant::now() - Duration::from_secs(10),
        };
        monitor.refresh_if_due();
        monitor
    }

    fn refresh_if_due(&mut self) {
        if self.last_sample.elapsed() < Duration::from_secs(1) {
            return;
        }
        self.last_sample = Instant::now();

        let (app_bytes, browser_bytes) = sample_puerh_memory_bytes();
        self.app_mb = app_bytes as f64 / (1024.0 * 1024.0);
        self.browser_mb = browser_bytes as f64 / (1024.0 * 1024.0);
    }

    fn total_mb(&self) -> f64 {
        self.app_mb + self.browser_mb
    }
}

fn sample_puerh_memory_bytes() -> (u64, u64) {
    unsafe {
        let my_pid = GetCurrentProcessId();
        let app_bytes = process_working_set_bytes(my_pid);

        let Ok(snapshot) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else {
            return (app_bytes, 0);
        };

        let mut entries: Vec<(u32, u32, bool)> = Vec::new();
        let mut pe = PROCESSENTRY32W {
            dwSize: size_of::<PROCESSENTRY32W>() as u32,
            ..Default::default()
        };

        if Process32FirstW(snapshot, &mut pe).is_ok() {
            loop {
                let len = pe
                    .szExeFile
                    .iter()
                    .position(|&c| c == 0)
                    .unwrap_or(pe.szExeFile.len());
                let exe_name = String::from_utf16_lossy(&pe.szExeFile[..len]);
                let is_webview = exe_name.eq_ignore_ascii_case("msedgewebview2.exe");
                entries.push((pe.th32ProcessID, pe.th32ParentProcessID, is_webview));

                if Process32NextW(snapshot, &mut pe).is_err() {
                    break;
                }
            }
        }
        let _ = CloseHandle(snapshot);

        let mut tracked_parents = HashSet::from([my_pid]);
        let mut webview_pids = HashSet::new();
        for _ in 0..3 {
            let mut added = false;
            for &(pid, parent_pid, is_webview) in &entries {
                if is_webview && tracked_parents.contains(&parent_pid) && webview_pids.insert(pid) {
                    tracked_parents.insert(pid);
                    added = true;
                }
            }
            if !added {
                break;
            }
        }

        let browser_bytes: u64 = webview_pids
            .into_iter()
            .map(process_working_set_bytes)
            .sum();

        (app_bytes, browser_bytes)
    }
}

fn process_working_set_bytes(pid: u32) -> u64 {
    unsafe {
        let Ok(handle) =
            OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_VM_READ, false, pid)
        else {
            return 0;
        };

        let mut pmc = PROCESS_MEMORY_COUNTERS {
            cb: size_of::<PROCESS_MEMORY_COUNTERS>() as u32,
            ..Default::default()
        };
        let bytes = if GetProcessMemoryInfo(
            handle,
            &mut pmc,
            size_of::<PROCESS_MEMORY_COUNTERS>() as u32,
        )
        .is_ok()
        {
            pmc.WorkingSetSize as u64
        } else {
            0
        };

        let _ = CloseHandle(handle);
        bytes
    }
}

enum AdblockStatus {
    Idle,
    Downloading,
    Ready(String),
    Error(String),
}

struct PuerhApp {
    settings: AppSettings,
    overlay: OverlayState,
    browser: BrowserManager,
    browser_desired: bool,
    custom_browser_override: Option<(String, Option<String>)>,
    ram_monitor: RamMonitor,
    lcu: LcuService,
    last_synced_champ_key: String,
    adblock_status: AdblockStatus,
    adblock_rx: Option<Receiver<Result<Arc<Engine>, String>>>,
    parent_window: Option<ParentWindowHandle>,
    tokio_rt: Option<tokio::runtime::Runtime>,
    _hotkey_manager: Option<GlobalHotKeyManager>,
    f8_toggle_rx: Receiver<()>,
    hotkey_error: Option<String>,
}

impl PuerhApp {
    fn new(cc: &eframe::CreationContext<'_>) -> Self {
        theme::apply_puerh_theme(&cc.egui_ctx);

        let settings = settings::load_settings();
        let overlay = OverlayState::from_saved(
            settings.overlay_visible,
            Pos2::new(settings.widget_x, settings.widget_y),
            settings.ingame_hud_mode,
        );

        let parent_window = cc
            .window_handle()
            .ok()
            .map(|handle| ParentWindowHandle(handle.as_raw()));

        let tokio_rt = tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
            .ok();

        let lcu = LcuService::start(
            tokio_rt.as_ref(),
            cc.egui_ctx.clone(),
            settings.scouting_enabled,
            settings.auto_runes_enabled,
            settings.auto_accept_enabled,
        );

        let (tx, rx) = mpsc::channel();
        let mut hotkey_error = None;

        let hotkey_manager = match GlobalHotKeyManager::new() {
            Ok(manager) => {
                let f8_hotkey = HotKey::new(None, Code::F8);
                let f8_id = f8_hotkey.id();

                if let Err(err) = manager.register(f8_hotkey) {
                    hotkey_error = Some(format!("Could not register F8 hotkey: {err}"));
                    None
                } else {
                    let egui_ctx = cc.egui_ctx.clone();
                    let overlay_id = ViewportId::from_hash_of("puerh_overlay_viewport");

                    GlobalHotKeyEvent::set_event_handler(Some(move |event: GlobalHotKeyEvent| {
                        if event.id == f8_id && event.state == HotKeyState::Pressed {
                            let _ = tx.send(());
                            egui_ctx.request_repaint();
                            egui_ctx.request_repaint_of(overlay_id);
                        }
                    }));

                    Some(manager)
                }
            }
            Err(err) => {
                hotkey_error = Some(format!("Hotkey system unavailable: {err}"));
                None
            }
        };

        let initial_status = if adblock_engine::engine_cache_path().exists() {
            AdblockStatus::Ready("Cached engine.dat ready (~5 ms load)".to_string())
        } else {
            AdblockStatus::Idle
        };

        Self {
            settings,
            overlay,
            browser: BrowserManager::new(),
            browser_desired: false,
            custom_browser_override: None,
            ram_monitor: RamMonitor::new(),
            lcu,
            last_synced_champ_key: String::new(),
            adblock_status: initial_status,
            adblock_rx: None,
            parent_window,
            tokio_rt,
            _hotkey_manager: hotkey_manager,
            f8_toggle_rx: rx,
            hotkey_error,
        }
    }

    fn save_current_settings(&mut self) {
        self.settings.overlay_visible = self.overlay.visible;
        self.settings.widget_x = self.overlay.widget_pos.x;
        self.settings.widget_y = self.overlay.widget_pos.y;
        self.settings.ingame_hud_mode = self.overlay.ingame_hud_mode;
        settings::save_settings(&self.settings);
    }

    fn desired_browser_window_size(&self) -> Vec2 {
        if self.settings.browser_split_screen {
            Vec2::from(SPLIT_BROWSER_SIZE)
        } else {
            Vec2::from(SINGLE_BROWSER_SIZE)
        }
    }

    fn effective_zoom_for_width(&self, pane_width: f32) -> f64 {
        if self.settings.browser_zoom_percent == 0 {
            ((pane_width as f64) / 1080.0).clamp(0.52, 1.0)
        } else {
            (self.settings.browser_zoom_percent as f64) / 100.0
        }
    }

    fn start_adblock_download(&mut self, ctx: &egui::Context) {
        if matches!(self.adblock_status, AdblockStatus::Downloading) {
            return;
        }
        let Some(rt) = &self.tokio_rt else {
            self.adblock_status = AdblockStatus::Error("Async runtime unavailable".to_string());
            return;
        };

        let (tx, rx) = mpsc::channel();
        self.adblock_rx = Some(rx);
        self.adblock_status = AdblockStatus::Downloading;

        let egui_ctx = ctx.clone();
        rt.spawn(async move {
            let result = adblock_engine::download_and_compile_engine().await;
            let _ = tx.send(result);
            egui_ctx.request_repaint();
        });
    }

    fn enable_browser(&mut self, ctx: &egui::Context) {
        self.browser_desired = true;
        ctx.send_viewport_cmd(ViewportCommand::InnerSize(self.desired_browser_window_size()));

        if self.browser.has_engine() {
            return;
        }

        match adblock_engine::load_cached_engine() {
            Ok(Some(engine)) => {
                self.browser.set_engine(engine);
                self.adblock_status =
                    AdblockStatus::Ready("Loaded cached engine.dat".to_string());
            }
            Ok(None) => {
                self.start_adblock_download(ctx);
            }
            Err(err) => {
                self.adblock_status = AdblockStatus::Error(err);
                self.start_adblock_download(ctx);
            }
        }
    }

    fn disable_browser(&mut self, ctx: &egui::Context) {
        self.browser_desired = false;
        self.browser.close();
        ctx.send_viewport_cmd(ViewportCommand::InnerSize(Vec2::from(COMPACT_SIZE)));
    }

    fn open_url_in_teahouse_browser(&mut self, ctx: &egui::Context, url: &str, open_in_right: bool) {
        if !self.browser_desired {
            self.enable_browser(ctx);
        }

        if self.settings.browser_split_screen {
            let left = if open_in_right {
                if !self.last_synced_champ_key.is_empty() {
                    format!(
                        "https://www.onetricks.gg/champions/builds/{}",
                        self.last_synced_champ_key
                    )
                } else {
                    BrowserTab::Onetricks.base_url().to_string()
                }
            } else {
                url.to_string()
            };
            let right = if open_in_right {
                url.to_string()
            } else {
                self.settings.opgg_url()
            };
            self.custom_browser_override = Some((left.clone(), Some(right.clone())));
            self.browser.navigate_primary(&left);
            self.browser.navigate_secondary(&right);
        } else {
            self.custom_browser_override = Some((url.to_string(), None));
            self.browser.navigate_primary(url);
        }
    }

    fn apply_riot_id_to_browser(&mut self) {
        self.custom_browser_override = None;
        if !self.browser.is_open() {
            return;
        }
        let opgg = self.settings.opgg_url();
        if self.settings.browser_split_screen {
            self.browser.navigate_secondary(&opgg);
        } else if self.settings.active_tab == BrowserTab::OpGg {
            self.browser.navigate_primary(&opgg);
        }
    }

    fn sync_champ_select_to_browser(&mut self, lcu_snap: &LcuSnapshot) {
        if !self.settings.scouting_enabled {
            return;
        }
        let key = lcu_snap.local_champion_key.trim();
        if key.is_empty() {
            self.last_synced_champ_key.clear();
            return;
        }
        if key == self.last_synced_champ_key {
            return;
        }
        self.last_synced_champ_key = key.to_string();

        let onetricks_url = format!("https://www.onetricks.gg/champions/builds/{key}");
        let opgg_url = lcu_snap
            .team_multisearch_url(&self.settings.riot_region)
            .unwrap_or_else(|| self.settings.opgg_url());

        if self.settings.browser_split_screen {
            self.custom_browser_override = Some((onetricks_url.clone(), Some(opgg_url.clone())));
            self.browser.navigate_primary(&onetricks_url);
            self.browser.navigate_secondary(&opgg_url);
        } else if self.settings.active_tab == BrowserTab::Onetricks {
            self.custom_browser_override = Some((onetricks_url.clone(), None));
            self.browser.navigate_primary(&onetricks_url);
        }
    }

    fn poll_adblock_download(&mut self, ctx: &egui::Context) {
        let Some(rx) = &self.adblock_rx else {
            return;
        };
        let Ok(result) = rx.try_recv() else {
            return;
        };
        self.adblock_rx = None;

        match result {
            Ok(engine) => {
                self.adblock_status =
                    AdblockStatus::Ready("Filter lists compiled & cached to engine.dat".to_string());
                let was_open = self.browser.is_open();
                if was_open {
                    self.browser.close();
                }
                if self.browser_desired {
                    self.browser.set_engine(engine);
                    ctx.request_repaint();
                }
            }
            Err(err) => {
                self.adblock_status = AdblockStatus::Error(err);
            }
        }
    }

    fn render_sidebar_controls(
        &mut self,
        ui: &mut egui::Ui,
        ctx: &egui::Context,
        lcu_snap: &LcuSnapshot,
    ) {
        let mut settings_dirty = false;

        // Top Header + Live RAM Usage Counter
        ui.horizontal(|ui| {
            ui.heading(
                RichText::new("Puerh · The Teahouse")
                    .color(palette::ACCENT_GOLD)
                    .strong(),
            );

            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let ram_text = format!("RAM: {:.0} MB", self.ram_monitor.total_mb());
                let ram_color = if self.ram_monitor.browser_mb > 1.0 {
                    palette::ACCENT_GOLD
                } else {
                    palette::ACCENT_JADE
                };
                let badge = Frame::new()
                    .fill(palette::BG_CARD)
                    .stroke(Stroke::new(1.0, palette::BORDER_WARM))
                    .corner_radius(CornerRadius::same(6))
                    .inner_margin(Margin::symmetric(8, 3))
                    .show(ui, |ui| {
                        ui.label(
                            RichText::new(ram_text)
                                .color(ram_color)
                                .monospace()
                                .strong()
                                .size(13.5),
                        );
                    });

                badge.response.on_hover_text(format!(
                    "App: {:.1} MB  |  WebView2 Browser: {:.1} MB",
                    self.ram_monitor.app_mb, self.ram_monitor.browser_mb
                ));
            });
        });

        let sub_resp = ui.horizontal(|ui| {
            ui.label(
                RichText::new("League of Legends Companion & Overlay")
                    .color(palette::TEXT_MUTED)
                    .size(14.5),
            );
        });
        let sub_rect = sub_resp.response.rect;
        theme::draw_tea_leaf(
            ui.painter(),
            pos2(sub_rect.right() - 12.0, sub_rect.center().y),
            0.85,
            -0.35,
        );

        ui.add_space(6.0);
        theme::draw_gongfu_divider(ui);
        ui.add_space(6.0);

        // Card 1: Champ Select Scouting, Auto-Runes & Live Match Telemetry
        let lcu_badge = if lcu_snap.connected {
            (lcu_snap.gameflow_phase.as_str(), palette::ACCENT_JADE)
        } else {
            ("LCU OFFLINE", palette::TEXT_MUTED)
        };
        theme::draw_collapsible_tea_card(
            ui,
            "card_companion_settings",
            "LCU Automation & Live Telemetry",
            Some(lcu_badge),
            true,
            |ui| {
                let mut config_changed = false;
                if ui
                    .checkbox(
                        &mut self.settings.scouting_enabled,
                        RichText::new("Champ Select Scouting")
                            .color(palette::TEXT_PRIMARY)
                            .size(15.5),
                    )
                    .changed()
                {
                    settings_dirty = true;
                    config_changed = true;
                }
                if ui
                    .checkbox(
                        &mut self.settings.auto_runes_enabled,
                        RichText::new("Auto-Rune Import (Onetricks.gg)")
                            .color(palette::TEXT_PRIMARY)
                            .size(15.5),
                    )
                    .changed()
                {
                    settings_dirty = true;
                    config_changed = true;
                }
                if ui
                    .checkbox(
                        &mut self.settings.auto_accept_enabled,
                        RichText::new("Auto-Accept Queue (Ready Check)")
                            .color(palette::TEXT_PRIMARY)
                            .size(15.5),
                    )
                    .changed()
                {
                    settings_dirty = true;
                    config_changed = true;
                }

                if config_changed {
                    self.lcu.send(LcuCommand::SetConfig {
                        scouting_enabled: self.settings.scouting_enabled,
                        auto_runes_enabled: self.settings.auto_runes_enabled,
                        auto_accept_enabled: self.settings.auto_accept_enabled,
                    });
                }

                ui.add_space(6.0);
                ui.horizontal_wrapped(|ui| {
                    if ui.button("Import Runes Now").clicked() {
                        self.lcu.send(LcuCommand::TriggerRuneImportNow);
                    }

                    let demo_label = if lcu_snap.demo_mode {
                        "Stop Demo Lobby"
                    } else {
                        "Preview Demo Lobby"
                    };
                    if ui.button(demo_label).clicked() {
                        self.lcu.send(LcuCommand::ToggleDemoMode);
                    }

                    let live_demo_label = if lcu_snap.demo_ingame {
                        "Stop Live Demo"
                    } else {
                        "Preview Live Game HUD"
                    };
                    if ui.button(live_demo_label).clicked() {
                        self.lcu.send(LcuCommand::ToggleDemoInGame);
                    }
                });

                ui.add_space(6.0);
                let status_col = if lcu_snap.imported_runes.is_some() || lcu_snap.live_game.is_some() {
                    palette::ACCENT_JADE
                } else {
                    palette::TEXT_MUTED
                };
                ui.label(
                    RichText::new(&lcu_snap.rune_status)
                        .color(status_col)
                        .size(14.0),
                );

                if let Some(runes) = &lcu_snap.imported_runes {
                    ui.add_space(4.0);
                    Frame::new()
                        .fill(Color32::from_rgb(26, 23, 20))
                        .stroke(Stroke::new(1.0, palette::BORDER_WARM))
                        .corner_radius(CornerRadius::same(6))
                        .inner_margin(Margin::same(8))
                        .show(ui, |ui| {
                            ui.label(
                                RichText::new(format!(
                                    "{} · {} ({} + {})",
                                    runes.champion_name,
                                    runes.keystone_name,
                                    runes.primary_style_name,
                                    runes.sub_style_name
                                ))
                                .color(palette::ACCENT_GOLD)
                                .strong()
                                .size(14.5),
                            );
                            if runes.perk_names.len() >= 9 {
                                ui.label(
                                    RichText::new(runes.perk_names[1..6].join(" · "))
                                        .color(palette::TEXT_PRIMARY)
                                        .size(13.5),
                                );
                                ui.label(
                                    RichText::new(format!(
                                        "Shards: {}",
                                        runes.perk_names[6..9].join(" · ")
                                    ))
                                    .color(palette::TEXT_MUTED)
                                    .size(13.0),
                                );
                            }
                        });
                }

                // Live Ally & Enemy Scouting Roster
                if lcu_snap.is_in_champ_select() {
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        ui.label(
                            RichText::new("Allied Roster")
                                .color(palette::ACCENT_GOLD)
                                .strong()
                                .size(15.0),
                        );

                        if let Some(multi_url) =
                            lcu_snap.team_multisearch_url(&self.settings.riot_region)
                        {
                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    if ui.small_button("OP.GG Multi-Search").clicked() {
                                        self.open_url_in_teahouse_browser(ctx, &multi_url, true);
                                    }
                                },
                            );
                        }
                    });

                    ui.add_space(4.0);
                    for ally in &lcu_snap.allies {
                        ui.horizontal(|ui| {
                            ui.label(
                                RichText::new(format!("{:<3}", ally.role))
                                    .color(palette::ACCENT_GOLD)
                                    .monospace()
                                    .strong()
                                    .size(13.5),
                            );
                            let name_col = if ally.is_local_player {
                                palette::ACCENT_JADE
                            } else {
                                palette::TEXT_PRIMARY
                            };
                            ui.label(
                                RichText::new(format!(
                                    "{} ({})",
                                    ally.champion_name,
                                    ally.display_riot_id()
                                ))
                                .color(name_col)
                                .size(13.5),
                            );

                            if let Some(url) = ally.opgg_profile_url(&self.settings.riot_region) {
                                ui.with_layout(
                                    egui::Layout::right_to_left(egui::Align::Center),
                                    |ui| {
                                        if ui.small_button("OP.GG").clicked() {
                                            self.open_url_in_teahouse_browser(ctx, &url, true);
                                        }
                                    },
                                );
                            }
                        });
                    }

                    let locked_enemies: Vec<_> = lcu_snap
                        .enemies
                        .iter()
                        .filter(|e| e.champion_id > 0 && !e.champion_key.is_empty())
                        .collect();
                    if !locked_enemies.is_empty() {
                        ui.add_space(6.0);
                        ui.label(
                            RichText::new("Enemy Picks (Matchup)")
                                .color(Color32::from_rgb(235, 145, 130))
                                .strong()
                                .size(14.5),
                        );
                        ui.horizontal_wrapped(|ui| {
                            for enemy in locked_enemies {
                                if ui.small_button(&enemy.champion_name).clicked() {
                                    let url = if !lcu_snap.local_champion_key.is_empty() {
                                        format!(
                                            "https://www.onetricks.gg/champions/builds/{}?matchup={}",
                                            lcu_snap.local_champion_key, enemy.champion_key
                                        )
                                    } else {
                                        format!(
                                            "https://www.onetricks.gg/champions/builds/{}",
                                            enemy.champion_key
                                        )
                                    };
                                    self.open_url_in_teahouse_browser(ctx, &url, false);
                                }
                            }
                        });
                    }
                }
            },
        );

        ui.add_space(6.0);
        theme::draw_gongfu_divider(ui);
        ui.add_space(6.0);

        // Card 2: Summoner Profile (Collapsible)
        theme::draw_collapsible_tea_card(
            ui,
            "card_summoner_profile",
            "Summoner Profile (OP.GG Default)",
            None,
            true,
            |ui| {
                ui.label(
                    RichText::new("Saved locally and loaded automatically in OP.GG.")
                        .color(palette::TEXT_MUTED)
                        .size(14.5),
                );
                ui.add_space(6.0);

                let mut submitted = false;

                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new("Region:")
                            .color(palette::TEXT_PRIMARY)
                            .size(15.0),
                    );
                    egui::ComboBox::from_id_salt("puerh_region_select")
                        .selected_text(self.settings.riot_region.to_uppercase())
                        .width(84.0)
                        .show_ui(ui, |ui| {
                            for &reg in RIOT_REGIONS {
                                if ui
                                    .selectable_value(
                                        &mut self.settings.riot_region,
                                        reg.to_string(),
                                        reg.to_uppercase(),
                                    )
                                    .changed()
                                {
                                    settings_dirty = true;
                                    submitted = true;
                                }
                            }
                        });
                });

                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    let name_edit = egui::TextEdit::singleline(&mut self.settings.riot_name)
                        .hint_text("Riot ID (e.g. Caps)")
                        .desired_width(155.0);
                    let name_resp = ui.add(name_edit);

                    ui.label(
                        RichText::new("#")
                            .color(palette::ACCENT_GOLD)
                            .strong()
                            .size(17.0),
                    );

                    let tag_edit = egui::TextEdit::singleline(&mut self.settings.riot_tag)
                        .hint_text("Tag (EUW)")
                        .desired_width(82.0);
                    let tag_resp = ui.add(tag_edit);

                    if let Some((left, right)) = self.settings.riot_name.split_once('#') {
                        let clean_name = left.to_string();
                        let clean_tag = right.to_string();
                        self.settings.riot_name = clean_name;
                        self.settings.riot_tag = clean_tag;
                        settings_dirty = true;
                    }

                    if name_resp.changed() || tag_resp.changed() {
                        settings_dirty = true;
                    }

                    if (name_resp.lost_focus() || tag_resp.lost_focus())
                        && ui.input(|i| i.key_pressed(egui::Key::Enter))
                    {
                        submitted = true;
                    }
                });

                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    if ui.button("Save & Open in OP.GG").clicked() {
                        settings_dirty = true;
                        submitted = true;
                    }
                    if !self.settings.riot_name.trim().is_empty() && ui.button("Clear").clicked() {
                        self.settings.riot_name.clear();
                        self.settings.riot_tag.clear();
                        settings_dirty = true;
                        submitted = true;
                    }
                });

                if submitted {
                    self.apply_riot_id_to_browser();
                }
            },
        );

        ui.add_space(6.0);
        theme::draw_gongfu_divider(ui);
        ui.add_space(6.0);

        // Card 3: Overlay HUD Controls (Collapsible)
        let hud_badge = if self.overlay.edit_mode {
            ("UNLOCKED", palette::ACCENT_GOLD)
        } else {
            ("LOCKED", palette::ACCENT_JADE)
        };
        theme::draw_collapsible_tea_card(
            ui,
            "card_overlay_hud",
            "Overlay HUD Controls",
            Some(hud_badge),
            true,
            |ui| {
                if ui
                    .checkbox(
                        &mut self.overlay.visible,
                        RichText::new("Show Overlay HUD")
                            .color(palette::TEXT_PRIMARY)
                            .size(15.5),
                    )
                    .changed()
                {
                    settings_dirty = true;
                }
                ui.add_space(6.0);

                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new("In-Game HUD:")
                            .color(palette::TEXT_MUTED)
                            .size(15.0),
                    );
                    egui::ComboBox::from_id_salt("puerh_ingame_hud_mode")
                        .selected_text(self.overlay.ingame_hud_mode.label())
                        .width(160.0)
                        .show_ui(ui, |ui| {
                            for mode in [
                                InGameHudMode::Full,
                                InGameHudMode::Compact,
                                InGameHudMode::Hidden,
                            ] {
                                if ui
                                    .selectable_value(
                                        &mut self.overlay.ingame_hud_mode,
                                        mode,
                                        mode.label(),
                                    )
                                    .changed()
                                {
                                    settings_dirty = true;
                                }
                            }
                        });
                });

                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new("Layout Mode:")
                            .color(palette::TEXT_MUTED)
                            .size(15.0),
                    );
                    let (label, color) = if self.overlay.edit_mode {
                        ("UNLOCKED", palette::ACCENT_GOLD)
                    } else {
                        ("LOCKED", palette::ACCENT_JADE)
                    };
                    ui.label(RichText::new(label).color(color).strong().size(15.0));
                });

                ui.add_space(6.0);

                ui.horizontal(|ui| {
                    let btn_text = if self.overlay.edit_mode {
                        "Lock (F8)"
                    } else {
                        "Edit Layout (F8)"
                    };
                    if ui.button(btn_text).clicked() {
                        self.overlay.edit_mode = !self.overlay.edit_mode;
                        if !self.overlay.edit_mode {
                            settings_dirty = true;
                        }
                    }

                    if ui.button("Reset Positions").clicked() {
                        self.overlay.widget_pos = DEFAULT_WIDGET_POS;
                        self.overlay.reset_pos_requested = true;
                        settings_dirty = true;
                    }
                });

                ui.add_space(6.0);
                ui.label(
                    RichText::new(format!(
                        "Saved Position: ({:.0}, {:.0})",
                        self.overlay.widget_pos.x, self.overlay.widget_pos.y
                    ))
                    .color(palette::TEXT_MUTED)
                    .size(14.5),
                );

                if let Some(err) = &self.hotkey_error {
                    ui.add_space(4.0);
                    ui.label(RichText::new(err).color(palette::ACCENT_GOLD).size(14.0));
                }
            },
        );

        ui.add_space(6.0);
        theme::draw_gongfu_divider(ui);
        ui.add_space(6.0);

        // Card 4: Kill-Switchable Split-Screen Ad-Blocked Browser (Collapsible)
        let browser_badge = if self.browser_desired {
            if self.settings.browser_split_screen {
                ("ON · SPLIT", palette::ACCENT_JADE)
            } else {
                ("ON", palette::ACCENT_JADE)
            }
        } else {
            ("OFF (0 MB)", palette::TEXT_MUTED)
        };
        theme::draw_collapsible_tea_card(
            ui,
            "card_teahouse_browser",
            "Teahouse Browser",
            Some(browser_badge),
            true,
            |ui| {
                let power_label = if self.browser_desired {
                    "Turn Browser OFF (Free RAM)"
                } else {
                    "Turn Browser ON"
                };
                if ui.button(power_label).clicked() {
                    if self.browser_desired {
                        self.disable_browser(ctx);
                    } else {
                        self.enable_browser(ctx);
                    }
                }

                ui.add_space(8.0);
                ui.label(
                    RichText::new("View Mode:")
                        .color(palette::TEXT_MUTED)
                        .size(15.0),
                );
                ui.add_space(2.0);

                ui.horizontal_wrapped(|ui| {
                    for tab in [BrowserTab::Onetricks, BrowserTab::OpGg] {
                        let selected =
                            !self.settings.browser_split_screen && self.settings.active_tab == tab;
                        let btn = styled_view_mode_button(tab.label(), selected);
                        if ui.add(btn).clicked() {
                            let was_split = self.settings.browser_split_screen;
                            self.settings.browser_split_screen = false;
                            self.settings.active_tab = tab;
                            self.custom_browser_override = None;
                            settings_dirty = true;

                            let target_url = self.settings.url_for_tab(tab);
                            self.browser.navigate_primary(&target_url);

                            if was_split && self.browser_desired {
                                ctx.send_viewport_cmd(ViewportCommand::InnerSize(
                                    self.desired_browser_window_size(),
                                ));
                            }
                        }
                    }

                    let split_selected = self.settings.browser_split_screen;
                    let split_btn = styled_view_mode_button("Split Screen", split_selected);
                    if ui.add(split_btn).clicked() && !split_selected {
                        self.settings.browser_split_screen = true;
                        self.custom_browser_override = None;
                        settings_dirty = true;

                        self.browser
                            .navigate_primary(BrowserTab::Onetricks.base_url());
                        let opgg = self.settings.opgg_url();
                        self.browser.navigate_secondary(&opgg);

                        if self.browser_desired {
                            ctx.send_viewport_cmd(ViewportCommand::InnerSize(
                                self.desired_browser_window_size(),
                            ));
                        }
                    }
                });

                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new("Page Scale:")
                            .color(palette::TEXT_MUTED)
                            .size(15.0),
                    );
                    egui::ComboBox::from_id_salt("puerh_sidebar_zoom")
                        .selected_text(self.settings.zoom_label())
                        .width(148.0)
                        .show_ui(ui, |ui| {
                            for &(pct, label) in ZOOM_PRESETS {
                                if ui
                                    .selectable_value(
                                        &mut self.settings.browser_zoom_percent,
                                        pct,
                                        label,
                                    )
                                    .changed()
                                {
                                    settings_dirty = true;
                                }
                            }
                        });
                });

                ui.add_space(8.0);
                let updating = matches!(self.adblock_status, AdblockStatus::Downloading);
                ui.add_enabled_ui(!updating, |ui| {
                    if ui.button("Update Adblock Lists").clicked() {
                        self.start_adblock_download(ctx);
                    }
                });

                ui.add_space(4.0);
                let (msg, color) = match &self.adblock_status {
                    AdblockStatus::Idle => (
                        "Adblock lists will download on first Browser ON.".to_string(),
                        palette::TEXT_MUTED,
                    ),
                    AdblockStatus::Downloading => (
                        "Downloading EasyList + EasyPrivacy + uBlock...".to_string(),
                        palette::ACCENT_GOLD,
                    ),
                    AdblockStatus::Ready(info) => (info.clone(), palette::ACCENT_JADE),
                    AdblockStatus::Error(err) => (err.clone(), Color32::from_rgb(235, 125, 110)),
                };
                ui.label(RichText::new(msg).color(color).size(14.5));

                if self.browser.is_open() {
                    ui.label(
                        RichText::new(format!(
                            "Ads/trackers blocked: {}",
                            self.browser.blocked_count()
                        ))
                        .color(palette::ACCENT_GOLD)
                        .size(14.5),
                    );
                }
            },
        );

        if settings_dirty {
            self.save_current_settings();
        }
    }
}

fn styled_view_mode_button(label: &str, selected: bool) -> egui::Button<'_> {
    let (fill, stroke_color, text_color) = if selected {
        (
            Color32::from_rgb(76, 62, 46),
            palette::ACCENT_GOLD,
            palette::ACCENT_GOLD,
        )
    } else {
        (
            palette::BG_WIDGET,
            palette::BORDER_WARM,
            palette::TEXT_PRIMARY,
        )
    };

    egui::Button::new(RichText::new(label).color(text_color).strong().size(15.0))
        .fill(fill)
        .stroke(Stroke::new(if selected { 1.5 } else { 1.2 }, stroke_color))
        .corner_radius(CornerRadius::same(6))
}

impl eframe::App for PuerhApp {
    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        Color32::TRANSPARENT.to_normalized_gamma_f32()
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        self.browser.close();
        self.save_current_settings();
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        self.ram_monitor.refresh_if_due();

        let lcu_snap = self.lcu.snapshot();
        self.sync_champ_select_to_browser(&lcu_snap);
        self.overlay.lcu = lcu_snap.clone();

        while self.f8_toggle_rx.try_recv().is_ok() {
            self.overlay.edit_mode = !self.overlay.edit_mode;
            if !self.overlay.edit_mode {
                self.save_current_settings();
            }
        }

        self.poll_adblock_download(&ctx);

        let panel_frame = Frame::NONE
            .fill(palette::BG_BASE)
            .inner_margin(Margin::same(16));

        if self.browser_desired {
            egui::Panel::left("teahouse_sidebar")
                .exact_size(SIDEBAR_WIDTH)
                .resizable(false)
                .frame(panel_frame)
                .show(ui, |ui| {
                    egui::ScrollArea::vertical()
                        .auto_shrink([false, false])
                        .show(ui, |ui| {
                            self.render_sidebar_controls(ui, &ctx, &lcu_snap);
                        });
                });

            let browser_frame = Frame::NONE
                .fill(palette::BG_BASE)
                .inner_margin(Margin::same(8));

            egui::CentralPanel::default()
                .frame(browser_frame)
                .show(ui, |ui| {
                    let is_split = self.settings.browser_split_screen;
                    let (left_url, right_url_default) =
                        if let Some((ov_left, ov_right)) = &self.custom_browser_override {
                            (
                                ov_left.clone(),
                                ov_right
                                    .clone()
                                    .unwrap_or_else(|| self.settings.opgg_url()),
                            )
                        } else if is_split {
                            (
                                BrowserTab::Onetricks.base_url().to_string(),
                                self.settings.opgg_url(),
                            )
                        } else {
                            (
                                self.settings.url_for_tab(self.settings.active_tab),
                                self.settings.opgg_url(),
                            )
                        };

                    let approx_pane_w = if is_split {
                        ((ui.available_width() - 8.0) * 0.5).max(120.0)
                    } else {
                        ui.available_width().max(120.0)
                    };
                    let preview_zoom = self.effective_zoom_for_width(approx_pane_w);
                    let active_pct = (preview_zoom * 100.0).round() as u32;
                    let mut zoom_changed = false;

                    ui.horizontal(|ui| {
                        if is_split {
                            ui.label(
                                RichText::new("Left: Onetricks.gg   |   Right: OP.GG")
                                    .color(palette::TEXT_PRIMARY)
                                    .size(14.5),
                            );
                        } else {
                            ui.label(
                                RichText::new(&left_url)
                                    .color(palette::TEXT_MUTED)
                                    .size(14.5),
                            );
                        }

                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            let reload_label = if is_split { "Reload Both" } else { "Reload" };
                            if ui.button(reload_label).clicked() {
                                self.browser.reload_all();
                            }

                            ui.add_space(6.0);

                            if ui.button("+").on_hover_text("Zoom in 5%").clicked() {
                                self.settings.browser_zoom_percent =
                                    active_pct.saturating_add(5).clamp(50, 150);
                                zoom_changed = true;
                            }

                            let auto_btn = styled_view_mode_button(
                                "Auto",
                                self.settings.browser_zoom_percent == 0,
                            );
                            if ui
                                .add(auto_btn)
                                .on_hover_text("Auto-scale so desktop layout stays active")
                                .clicked()
                            {
                                self.settings.browser_zoom_percent = 0;
                                zoom_changed = true;
                            }

                            if ui.button("-").on_hover_text("Zoom out 5%").clicked() {
                                self.settings.browser_zoom_percent =
                                    active_pct.saturating_sub(5).clamp(50, 150);
                                zoom_changed = true;
                            }

                            ui.label(
                                RichText::new(format!("Scale: {active_pct}%"))
                                    .color(palette::TEXT_MUTED)
                                    .monospace()
                                    .size(14.0),
                            );
                        });
                    });

                    if zoom_changed {
                        self.save_current_settings();
                    }

                    ui.add_space(6.0);
                    let webview_rect = ui.available_rect_before_wrap();

                    if self.browser.has_engine() {
                        if let Some(parent) = self.parent_window {
                            let (left_rect, left_zoom, right_pane) = if is_split {
                                let gap = 8.0;
                                let half_w = ((webview_rect.width() - gap) * 0.5).max(120.0);
                                let l_rect = Rect::from_min_size(
                                    webview_rect.min,
                                    Vec2::new(half_w, webview_rect.height()),
                                );
                                let r_rect = Rect::from_min_size(
                                    pos2(webview_rect.min.x + half_w + gap, webview_rect.min.y),
                                    Vec2::new(half_w, webview_rect.height()),
                                );

                                let div_x = webview_rect.min.x + half_w + gap * 0.5;
                                ui.painter().line_segment(
                                    [
                                        pos2(div_x, webview_rect.top()),
                                        pos2(div_x, webview_rect.bottom()),
                                    ],
                                    Stroke::new(1.5, palette::BORDER_WARM),
                                );

                                let pane_zoom = self.effective_zoom_for_width(half_w);
                                (
                                    l_rect,
                                    pane_zoom,
                                    Some((r_rect, right_url_default.as_str(), pane_zoom)),
                                )
                            } else {
                                let pane_zoom =
                                    self.effective_zoom_for_width(webview_rect.width());
                                (webview_rect, pane_zoom, None)
                            };

                            if let Err(err) = self.browser.sync_layout(
                                parent,
                                ctx.clone(),
                                left_rect,
                                &left_url,
                                left_zoom,
                                right_pane,
                            ) {
                                self.adblock_status = AdblockStatus::Error(err);
                            }
                        }
                    } else {
                        ui.centered_and_justified(|ui| {
                            let label = match &self.adblock_status {
                                AdblockStatus::Downloading => {
                                    "Downloading & compiling uBlock / EasyList filters...\nWebView2 will open automatically when ready."
                                }
                                AdblockStatus::Error(err) => err.as_str(),
                                _ => "Preparing Edge WebView2...",
                            };
                            ui.label(
                                RichText::new(label)
                                    .color(palette::TEXT_PRIMARY)
                                    .size(16.0),
                            );
                        });
                    }
                });
        } else {
            egui::CentralPanel::default()
                .frame(panel_frame)
                .show(ui, |ui| {
                    egui::ScrollArea::vertical().show(ui, |ui| {
                        self.render_sidebar_controls(ui, &ctx, &lcu_snap);
                    });
                });
        }

        if overlay::show_overlay_viewport(&ctx, &mut self.overlay) {
            self.save_current_settings();
        }
    }
}