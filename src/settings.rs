use std::fs;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum BrowserTab {
    Onetricks,
    OpGg,
}

impl BrowserTab {
    pub fn label(self) -> &'static str {
        match self {
            Self::Onetricks => "Onetricks.gg",
            Self::OpGg => "OP.GG",
        }
    }

    pub fn base_url(self) -> &'static str {
        match self {
            Self::Onetricks => "https://www.onetricks.gg/",
            Self::OpGg => "https://www.op.gg/",
        }
    }
}

pub const RIOT_REGIONS: &[&str] = &[
    "euw", "na", "kr", "eune", "br", "jp", "lan", "las", "oce", "tr", "ru", "sg", "ph", "tw",
    "vn", "th",
];

pub const ZOOM_PRESETS: &[(u32, &str)] = &[
    (0, "Auto-Fit (Recommended)"),
    (55, "55%"),
    (65, "65%"),
    (75, "75%"),
    (85, "85%"),
    (90, "90%"),
    (100, "100%"),
];

fn default_true() -> bool {
    true
}

fn default_region() -> String {
    "euw".to_string()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AppSettings {
    pub active_tab: BrowserTab,
    #[serde(default)]
    pub browser_split_screen: bool,
    #[serde(default)]
    pub browser_zoom_percent: u32,
    #[serde(default = "default_region")]
    pub riot_region: String,
    #[serde(default)]
    pub riot_name: String,
    #[serde(default)]
    pub riot_tag: String,
    #[serde(default = "default_true")]
    pub scouting_enabled: bool,
    #[serde(default = "default_true")]
    pub auto_runes_enabled: bool,
    #[serde(default)]
    pub auto_accept_enabled: bool,
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            active_tab: BrowserTab::Onetricks,
            browser_split_screen: false,
            browser_zoom_percent: 0,
            riot_region: "euw".to_string(),
            riot_name: String::new(),
            riot_tag: String::new(),
            scouting_enabled: true,
            auto_runes_enabled: true,
            auto_accept_enabled: false,
        }
    }
}

impl AppSettings {
    pub fn opgg_url(&self) -> String {
        let name = self.riot_name.trim();
        if name.is_empty() {
            return BrowserTab::OpGg.base_url().to_string();
        }
        let region = if self.riot_region.trim().is_empty() {
            "euw"
        } else {
            self.riot_region.trim()
        };
        let encoded_name = percent_encode(name);
        let tag = self.riot_tag.trim().trim_start_matches('#');
        if tag.is_empty() {
            format!("https://www.op.gg/summoners/{region}/{encoded_name}")
        } else {
            let encoded_tag = percent_encode(tag);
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
        if self.browser_zoom_percent == 0 {
            "Auto-Fit".to_string()
        } else {
            format!("{}%", self.browser_zoom_percent)
        }
    }
}

fn percent_encode(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for &b in input.as_bytes() {
        let is_unreserved =
            b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~');
        if is_unreserved {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{:02X}", b));
        }
    }
    out
}

pub fn puerh_appdata_dir() -> PathBuf {
    let base = std::env::var("APPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(|_| PathBuf::from("."));
    let dir = base.join("Puerh");
    let _ = fs::create_dir_all(&dir);
    dir
}

pub fn settings_file_path() -> PathBuf {
    puerh_appdata_dir().join("settings.json")
}

pub fn load_settings() -> AppSettings {
    let path = settings_file_path();
    fs::read_to_string(path)
        .ok()
        .and_then(|raw| serde_json::from_str(&raw).ok())
        .unwrap_or_default()
}

pub fn save_settings(settings: &AppSettings) {
    let path = settings_file_path();
    if let Ok(json) = serde_json::to_string_pretty(settings) {
        let _ = fs::write(path, json);
    }
}