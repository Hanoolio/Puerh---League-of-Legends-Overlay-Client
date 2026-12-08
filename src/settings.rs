use std::fs;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

pub const RIOT_REGIONS: &[&str] = &[
    "euw", "na", "kr", "eune", "br", "jp", "lan", "las", "oce", "tr", "ru", "ph", "sg", "th",
    "tw", "vn",
];

pub const ZOOM_PRESETS: &[(u32, &str)] = &[
    (0, "Auto (Desktop)"),
    (65, "65%"),
    (75, "75%"),
    (85, "85%"),
    (100, "100%"),
    (115, "115%"),
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum BrowserTab {
    #[default]
    Onetricks,
    OpGg,
}

impl BrowserTab {
    pub fn label(self) -> &'static str {
        match self {
            BrowserTab::Onetricks => "Onetricks.gg",
            BrowserTab::OpGg => "OP.GG",
        }
    }

    pub fn base_url(self) -> &'static str {
        match self {
            BrowserTab::Onetricks => "https://www.onetricks.gg",
            BrowserTab::OpGg => "https://www.op.gg",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum InGameHudMode {
    #[default]
    Full,
    Compact,
    Hidden,
}

impl InGameHudMode {
    pub fn label(self) -> &'static str {
        match self {
            InGameHudMode::Full => "Full Telemetry",
            InGameHudMode::Compact => "Compact Bar",
            InGameHudMode::Hidden => "Auto-Hide In-Game",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct AppSettings {
    pub overlay_visible: bool,
    pub widget_x: f32,
    pub widget_y: f32,
    pub scouting_enabled: bool,
    pub auto_runes_enabled: bool,
    pub auto_accept_enabled: bool,
    pub ingame_hud_mode: InGameHudMode,
    pub browser_split_screen: bool,
    pub browser_zoom_percent: u32,
    pub active_tab: BrowserTab,
    pub riot_region: String,
    pub riot_name: String,
    pub riot_tag: String,
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            overlay_visible: true,
            widget_x: 32.0,
            widget_y: 32.0,
            scouting_enabled: true,
            auto_runes_enabled: true,
            auto_accept_enabled: false,
            ingame_hud_mode: InGameHudMode::Full,
            browser_split_screen: true,
            browser_zoom_percent: 0,
            active_tab: BrowserTab::Onetricks,
            riot_region: "euw".to_string(),
            riot_name: String::new(),
            riot_tag: String::new(),
        }
    }
}

impl AppSettings {
    pub fn opgg_url(&self) -> String {
        let name = self.riot_name.trim();
        let tag = self.riot_tag.trim().trim_start_matches('#');
        if name.is_empty() {
            return BrowserTab::OpGg.base_url().to_string();
        }
        let region = self.riot_region.trim().to_ascii_lowercase();
        let region = if region.is_empty() { "euw" } else { region.as_str() };
        let encoded_name = percent_encode_segment(name);
        if tag.is_empty() {
            format!("https://www.op.gg/summoners/{region}/{encoded_name}")
        } else {
            let encoded_tag = percent_encode_segment(tag);
            format!("https://www.op.gg/summoners/{region}/{encoded_name}-{encoded_tag}")
        }
    }

    pub fn url_for_tab(&self, tab: BrowserTab) -> String {
        match tab {
            BrowserTab::Onetricks => BrowserTab::Onetricks.base_url().to_string(),
            BrowserTab::OpGg => self.opgg_url(),
        }
    }

    pub fn zoom_label(&self) -> String {
        ZOOM_PRESETS
            .iter()
            .find(|&&(pct, _)| pct == self.browser_zoom_percent)
            .map(|&(_, label)| label.to_string())
            .unwrap_or_else(|| format!("{}%", self.browser_zoom_percent))
    }
}

pub fn puerh_appdata_dir() -> PathBuf {
    let base = std::env::var("APPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(|_| PathBuf::from("."));
    let dir = base.join("Puerh");
    let _ = fs::create_dir_all(&dir);
    dir
}

fn settings_path() -> PathBuf {
    puerh_appdata_dir().join("settings.json")
}

pub fn load_settings() -> AppSettings {
    let path = settings_path();
    fs::read_to_string(path)
        .ok()
        .and_then(|raw| serde_json::from_str(&raw).ok())
        .unwrap_or_default()
}

pub fn save_settings(settings: &AppSettings) {
    let path = settings_path();
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    if let Ok(json) = serde_json::to_string_pretty(settings) {
        let _ = fs::write(path, json);
    }
}

fn percent_encode_segment(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for &b in input.as_bytes() {
        let unreserved = b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~');
        if unreserved {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{:02X}", b));
        }
    }
    out
}