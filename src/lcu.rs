use std::collections::HashMap;
use std::fs;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use eframe::egui;
use reqwest::Client;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::sync::mpsc;

pub enum LcuCommand {
    SetConfig {
        scouting_enabled: bool,
        auto_runes_enabled: bool,
        auto_accept_enabled: bool,
    },
    TriggerRuneImportNow,
    ToggleDemoMode,
}

#[derive(Debug, Clone, Default)]
pub struct ScoutedPlayer {
    pub cell_id: i64,
    pub role: String,
    pub champion_id: i64,
    pub champion_key: String,
    pub champion_name: String,
    pub riot_name: String,
    pub riot_tag: String,
    pub is_local_player: bool,
}

impl ScoutedPlayer {
    pub fn display_riot_id(&self) -> String {
        if self.riot_name.is_empty() {
            format!("Ally #{}", self.cell_id + 1)
        } else if self.riot_tag.is_empty() {
            self.riot_name.clone()
        } else {
            format!("{}#{}", self.riot_name, self.riot_tag)
        }
    }

    pub fn opgg_profile_url(&self, region: &str) -> Option<String> {
        if self.riot_name.is_empty() {
            return None;
        }
        let reg = if region.trim().is_empty() {
            "euw"
        } else {
            region.trim()
        };
        let encoded_name = percent_encode(&self.riot_name);
        if self.riot_tag.is_empty() {
            Some(format!("https://www.op.gg/summoners/{reg}/{encoded_name}"))
        } else {
            let encoded_tag = percent_encode(&self.riot_tag);
            Some(format!(
                "https://www.op.gg/summoners/{reg}/{encoded_name}-{encoded_tag}"
            ))
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct ImportedRunePage {
    pub champion_name: String,
    pub primary_style_name: String,
    pub sub_style_name: String,
    pub keystone_name: String,
    pub perk_names: Vec<String>,
    pub source_label: String,
}

#[derive(Debug, Clone)]
pub struct LcuSnapshot {
    pub connected: bool,
    pub gameflow_phase: String,
    pub current_summoner: String,
    pub local_champion_id: i64,
    pub local_champion_key: String,
    pub local_champion_name: String,
    pub local_role: String,
    pub allies: Vec<ScoutedPlayer>,
    pub enemies: Vec<ScoutedPlayer>,
    pub imported_runes: Option<ImportedRunePage>,
    pub rune_status: String,
    pub demo_mode: bool,
}

impl Default for LcuSnapshot {
    fn default() -> Self {
        Self {
            connected: false,
            gameflow_phase: "Offline".to_string(),
            current_summoner: String::new(),
            local_champion_id: 0,
            local_champion_key: String::new(),
            local_champion_name: String::new(),
            local_role: String::new(),
            allies: Vec::new(),
            enemies: Vec::new(),
            imported_runes: None,
            rune_status: "Waiting for League Client...".to_string(),
            demo_mode: false,
        }
    }
}

impl LcuSnapshot {
    pub fn is_in_champ_select(&self) -> bool {
        self.demo_mode || self.gameflow_phase == "ChampSelect"
    }

    pub fn team_multisearch_url(&self, region: &str) -> Option<String> {
        let names: Vec<String> = self
            .allies
            .iter()
            .filter(|a| !a.riot_name.is_empty())
            .map(|a| {
                if a.riot_tag.is_empty() {
                    percent_encode(&a.riot_name)
                } else {
                    percent_encode(&format!("{}#{}", a.riot_name, a.riot_tag))
                }
            })
            .collect();

        if names.is_empty() {
            return None;
        }
        let reg = if region.trim().is_empty() {
            "euw"
        } else {
            region.trim()
        };
        Some(format!(
            "https://www.op.gg/multisearch/{reg}?summoners={}",
            names.join(",")
        ))
    }
}

pub struct LcuService {
    shared: Arc<Mutex<LcuSnapshot>>,
    tx: Option<mpsc::UnboundedSender<LcuCommand>>,
}

impl LcuService {
    pub fn start(
        rt: Option<&tokio::runtime::Runtime>,
        ctx: egui::Context,
        scouting_enabled: bool,
        auto_runes_enabled: bool,
        auto_accept_enabled: bool,
    ) -> Self {
        let shared = Arc::new(Mutex::new(LcuSnapshot::default()));
        let Some(rt) = rt else {
            return Self { shared, tx: None };
        };

        let (tx, rx) = mpsc::unbounded_channel();
        let shared_clone = Arc::clone(&shared);

        rt.spawn(async move {
            lcu_worker_loop(
                shared_clone,
                rx,
                ctx,
                scouting_enabled,
                auto_runes_enabled,
                auto_accept_enabled,
            )
            .await;
        });

        Self {
            shared,
            tx: Some(tx),
        }
    }

    pub fn snapshot(&self) -> LcuSnapshot {
        self.shared
            .lock()
            .map(|g| g.clone())
            .unwrap_or_default()
    }

    pub fn send(&self, cmd: LcuCommand) {
        if let Some(tx) = &self.tx {
            let _ = tx.send(cmd);
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct DDragonCache {
    patch: String,
    champions: HashMap<i64, ChampionMeta>,
    perks: HashMap<i64, PerkMeta>,
    trees: HashMap<i64, String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct ChampionMeta {
    key: String,
    name: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct PerkMeta {
    name: String,
    tree_id: i64,
    slot: usize,
}

#[derive(Debug, Clone)]
struct ParsedRuneBuild {
    primary_style_id: i64,
    sub_style_id: i64,
    selected_perk_ids: Vec<i64>,
    source_label: String,
}

fn puerh_appdata_dir() -> PathBuf {
    let base = std::env::var("APPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(|_| PathBuf::from("."));
    let dir = base.join("Puerh");
    let _ = fs::create_dir_all(&dir);
    dir
}

fn find_lcu_lockfile() -> Option<(u16, String)> {
    let candidates = [
        r"C:\Riot Games\League of Legends\lockfile",
        r"D:\Riot Games\League of Legends\lockfile",
        r"E:\Riot Games\League of Legends\lockfile",
    ];

    for path in candidates {
        if let Ok(raw) = fs::read_to_string(path) {
            let parts: Vec<&str> = raw.trim().split(':').collect();
            if parts.len() >= 5
                && let Ok(port) = parts[2].parse::<u16>()
            {
                let password = parts[3].to_string();
                let auth = base64_encode(format!("riot:{password}").as_bytes());
                return Some((port, format!("Basic {auth}")));
            }
        }
    }
    None
}

async fn lcu_worker_loop(
    shared: Arc<Mutex<LcuSnapshot>>,
    mut rx: mpsc::UnboundedReceiver<LcuCommand>,
    ctx: egui::Context,
    mut scouting_enabled: bool,
    mut auto_runes_enabled: bool,
    mut auto_accept_enabled: bool,
) {
    let http_client = Client::builder()
        .danger_accept_invalid_certs(true)
        .timeout(Duration::from_secs(4))
        .user_agent("Mozilla/5.0 (Windows NT 10.0; Win64; x64) Puerh/0.1")
        .build()
        .unwrap_or_default();

    let ddragon = load_or_fetch_ddragon(&http_client).await;

    let mut active_auth: Option<(u16, String, Client)> = None;
    let mut last_imported_champ: i64 = 0;
    let mut manual_import_requested = false;
    let mut demo_mode = false;
    let mut accepted_this_ready_check = false;
    let mut summoner_cache: HashMap<i64, (String, String)> = HashMap::new();

    let mut ticker = tokio::time::interval(Duration::from_millis(350));

    loop {
        tokio::select! {
            Some(cmd) = rx.recv() => {
                match cmd {
                    LcuCommand::SetConfig {
                        scouting_enabled: s,
                        auto_runes_enabled: r,
                        auto_accept_enabled: a,
                    } => {
                        scouting_enabled = s;
                        auto_runes_enabled = r;
                        auto_accept_enabled = a;
                    }
                    LcuCommand::TriggerRuneImportNow => {
                        manual_import_requested = true;
                        last_imported_champ = 0;
                    }
                    LcuCommand::ToggleDemoMode => {
                        demo_mode = !demo_mode;
                        if demo_mode {
                            let mut demo = build_demo_snapshot();
                            if manual_import_requested {
                                manual_import_requested = false;
                                if let Some(build) = fetch_onetricks_runes(&http_client, "Aatrox", "TOP", &ddragon).await {
                                    demo.imported_runes = Some(describe_rune_page("Aatrox", &build, &ddragon));
                                    demo.rune_status = format!("Fetched live Aatrox runes ({}).", build.source_label);
                                }
                            }
                            if let Ok(mut guard) = shared.lock() {
                                *guard = demo;
                            }
                        } else if let Ok(mut guard) = shared.lock() {
                            *guard = LcuSnapshot::default();
                        }
                        ctx.request_repaint();
                    }
                }
            }
            _ = ticker.tick() => {
                if demo_mode {
                    if manual_import_requested {
                        manual_import_requested = false;
                        if let Some(build) = fetch_onetricks_runes(&http_client, "Aatrox", "TOP", &ddragon).await
                            && let Ok(mut guard) = shared.lock()
                        {
                            guard.imported_runes = Some(describe_rune_page("Aatrox", &build, &ddragon));
                            guard.rune_status = format!("Fetched live Aatrox runes ({}).", build.source_label);
                        }
                        ctx.request_repaint();
                    }
                    continue;
                }

                let Some((port, auth_header)) = find_lcu_lockfile() else {
                    active_auth = None;
                    last_imported_champ = 0;
                    accepted_this_ready_check = false;
                    if let Ok(mut guard) = shared.lock()
                        && guard.connected
                    {
                        *guard = LcuSnapshot::default();
                        ctx.request_repaint();
                    }
                    continue;
                };

                let lcu_client = match &active_auth {
                    Some((p, a, c)) if *p == port && a == &auth_header => c.clone(),
                    _ => {
                        let mut headers = reqwest::header::HeaderMap::new();
                        if let Ok(val) = reqwest::header::HeaderValue::from_str(&auth_header) {
                            headers.insert(reqwest::header::AUTHORIZATION, val);
                        }
                        let client = Client::builder()
                            .danger_accept_invalid_certs(true)
                            .default_headers(headers)
                            .timeout(Duration::from_secs(3))
                            .build()
                            .unwrap_or_default();
                        active_auth = Some((port, auth_header.clone(), client.clone()));
                        client
                    }
                };

                let base_url = format!("https://127.0.0.1:{port}");
                let phase = match lcu_get_json(&lcu_client, &base_url, "/lol-gameflow/v1/gameflow-phase").await {
                    Ok(val) => val.as_str().unwrap_or("None").to_string(),
                    Err(_) => {
                        active_auth = None;
                        if let Ok(mut guard) = shared.lock() {
                            *guard = LcuSnapshot::default();
                        }
                        ctx.request_repaint();
                        continue;
                    }
                };

                if phase == "ReadyCheck" {
                    if auto_accept_enabled && !accepted_this_ready_check {
                        let accept_url = format!("{base_url}/lol-matchmaking/v1/ready-check/accept");
                        if let Ok(resp) = lcu_client.post(&accept_url).send().await
                            && resp.status().is_success()
                        {
                            accepted_this_ready_check = true;
                        }
                    }
                } else {
                    accepted_this_ready_check = false;
                }

                let mut next_snap = {
                    let prev = shared.lock().map(|g| g.clone()).unwrap_or_default();
                    LcuSnapshot {
                        connected: true,
                        gameflow_phase: phase.clone(),
                        current_summoner: prev.current_summoner,
                        imported_runes: prev.imported_runes,
                        rune_status: prev.rune_status,
                        ..Default::default()
                    }
                };

                if next_snap.current_summoner.is_empty()
                    && let Ok(me) = lcu_get_json(&lcu_client, &base_url, "/lol-summoner/v1/current-summoner").await
                {
                    let gname = me.get("gameName").and_then(|v| v.as_str()).unwrap_or("");
                    let gtag = me.get("tagLine").and_then(|v| v.as_str()).unwrap_or("");
                    if !gname.is_empty() {
                        next_snap.current_summoner = format!("{gname}#{gtag}");
                    }
                }

                if phase == "ChampSelect" && scouting_enabled {
                    if let Ok(session) = lcu_get_json(&lcu_client, &base_url, "/lol-champ-select/v1/session").await {
                        let local_cell_id = session
                            .get("localPlayerCellId")
                            .and_then(|v| v.as_i64())
                            .unwrap_or(-1);

                        if let Some(my_team) = session.get("myTeam").and_then(|v| v.as_array()) {
                            for member in my_team {
                                let cell_id = member.get("cellId").and_then(|v| v.as_i64()).unwrap_or(0);
                                let summoner_id = member.get("summonerId").and_then(|v| v.as_i64()).unwrap_or(0);
                                let raw_pos = member
                                    .get("assignedPosition")
                                    .and_then(|v| v.as_str())
                                    .unwrap_or("");
                                let role = normalize_role(raw_pos);

                                let mut champ_id = member
                                    .get("championId")
                                    .and_then(|v| v.as_i64())
                                    .unwrap_or(0);
                                if champ_id == 0 {
                                    champ_id = member
                                        .get("championPickIntent")
                                        .and_then(|v| v.as_i64())
                                        .unwrap_or(0);
                                }

                                let (champ_key, champ_name) = resolve_champion(champ_id, &ddragon);
                                let (riot_name, riot_tag) = if summoner_id > 0 {
                                    if let Some(cached) = summoner_cache.get(&summoner_id) {
                                        cached.clone()
                                    } else if let Ok(s_val) = lcu_get_json(
                                        &lcu_client,
                                        &base_url,
                                        &format!("/lol-summoner/v1/summoners/{summoner_id}"),
                                    )
                                    .await
                                    {
                                        let gn = s_val
                                            .get("gameName")
                                            .and_then(|v| v.as_str())
                                            .or_else(|| s_val.get("displayName").and_then(|v| v.as_str()))
                                            .unwrap_or("")
                                            .to_string();
                                        let tl = s_val
                                            .get("tagLine")
                                            .and_then(|v| v.as_str())
                                            .unwrap_or("")
                                            .to_string();
                                        let pair = (gn, tl);
                                        if !pair.0.is_empty() {
                                            summoner_cache.insert(summoner_id, pair.clone());
                                        }
                                        pair
                                    } else {
                                        (String::new(), String::new())
                                    }
                                } else {
                                    (String::new(), String::new())
                                };

                                let is_local = cell_id == local_cell_id;
                                if is_local {
                                    next_snap.local_champion_id = champ_id;
                                    next_snap.local_champion_key = champ_key.clone();
                                    next_snap.local_champion_name = champ_name.clone();
                                    next_snap.local_role = role.clone();
                                }

                                next_snap.allies.push(ScoutedPlayer {
                                    cell_id,
                                    role,
                                    champion_id: champ_id,
                                    champion_key: champ_key,
                                    champion_name: champ_name,
                                    riot_name,
                                    riot_tag,
                                    is_local_player: is_local,
                                });
                            }
                        }

                        if let Some(their_team) = session.get("theirTeam").and_then(|v| v.as_array()) {
                            for member in their_team {
                                let cell_id = member.get("cellId").and_then(|v| v.as_i64()).unwrap_or(0);
                                let raw_pos = member
                                    .get("assignedPosition")
                                    .and_then(|v| v.as_str())
                                    .unwrap_or("");
                                let role = normalize_role(raw_pos);
                                let champ_id = member
                                    .get("championId")
                                    .and_then(|v| v.as_i64())
                                    .unwrap_or(0);
                                let (champ_key, champ_name) = resolve_champion(champ_id, &ddragon);

                                next_snap.enemies.push(ScoutedPlayer {
                                    cell_id,
                                    role,
                                    champion_id: champ_id,
                                    champion_key: champ_key,
                                    champion_name: champ_name,
                                    riot_name: String::new(),
                                    riot_tag: String::new(),
                                    is_local_player: false,
                                });
                            }
                        }
                    }

                    let should_import = next_snap.local_champion_id > 0
                        && !next_snap.local_champion_key.is_empty()
                        && (manual_import_requested
                            || (auto_runes_enabled
                                && next_snap.local_champion_id != last_imported_champ));

                    if should_import {
                        manual_import_requested = false;
                        last_imported_champ = next_snap.local_champion_id;
                        next_snap.rune_status = format!(
                            "Fetching {} runes...",
                            next_snap.local_champion_name
                        );

                        if let Some(build) = fetch_onetricks_runes(
                            &http_client,
                            &next_snap.local_champion_key,
                            &next_snap.local_role,
                            &ddragon,
                        )
                        .await
                        {
                            let page_title = format!("Puerh · {}", next_snap.local_champion_name);
                            match push_rune_page_to_lcu(&lcu_client, &base_url, &page_title, &build).await {
                                Ok(()) => {
                                    next_snap.imported_runes = Some(describe_rune_page(
                                        &next_snap.local_champion_name,
                                        &build,
                                        &ddragon,
                                    ));
                                    next_snap.rune_status = format!(
                                        "Applied {} ({}) to client!",
                                        page_title, build.source_label
                                    );
                                }
                                Err(err) => {
                                    next_snap.rune_status = format!("LCU rune write failed: {err}");
                                }
                            }
                        } else {
                            next_snap.rune_status = format!(
                                "Could not parse runes for {}.",
                                next_snap.local_champion_name
                            );
                        }
                    } else if next_snap.local_champion_id == 0 {
                        next_snap.rune_status =
                            "In Champ Select — hover or lock a champion to auto-import runes.".to_string();
                    }
                } else {
                    last_imported_champ = 0;
                    if phase == "ReadyCheck" {
                        next_snap.rune_status = if auto_accept_enabled {
                            "Queue popped — Auto-Accepted Ready Check!".to_string()
                        } else {
                            "Queue popped — Ready Check active.".to_string()
                        };
                    } else if matches!(phase.as_str(), "InProgress" | "Reconnect") {
                        next_snap.rune_status = "Match in progress — LCU standing by.".to_string();
                    } else if next_snap.imported_runes.is_none() {
                        next_snap.rune_status =
                            format!("Connected ({phase}) — waiting for Champ Select.");
                    }
                }

                if let Ok(mut guard) = shared.lock() {
                    *guard = next_snap;
                }
                ctx.request_repaint();
            }
        }
    }
}

async fn lcu_get_json(client: &Client, base_url: &str, path: &str) -> Result<Value, String> {
    let url = format!("{base_url}{path}");
    let resp = client.get(&url).send().await.map_err(|e| e.to_string())?;
    if !resp.status().is_success() {
        return Err(format!("HTTP {}", resp.status()));
    }
    resp.json::<Value>().await.map_err(|e| e.to_string())
}

fn resolve_champion(champ_id: i64, ddragon: &DDragonCache) -> (String, String) {
    if champ_id <= 0 {
        return (String::new(), "Selecting...".to_string());
    }
    if let Some(meta) = ddragon.champions.get(&champ_id) {
        (meta.key.clone(), meta.name.clone())
    } else {
        (format!("Champion{champ_id}"), format!("Champion #{champ_id}"))
    }
}

fn normalize_role(raw: &str) -> String {
    match raw.trim().to_ascii_uppercase().as_str() {
        "TOP" => "TOP".to_string(),
        "JUNGLE" => "JNG".to_string(),
        "MIDDLE" | "MID" => "MID".to_string(),
        "BOTTOM" | "BOT" | "ADC" => "BOT".to_string(),
        "UTILITY" | "SUPPORT" | "SUP" => "SUP".to_string(),
        other if !other.is_empty() => other.to_string(),
        _ => "FILL".to_string(),
    }
}

async fn load_or_fetch_ddragon(client: &Client) -> DDragonCache {
    let cache_path = puerh_appdata_dir().join("ddragon_cache.json");
    let cached: Option<DDragonCache> = fs::read_to_string(&cache_path)
        .ok()
        .and_then(|raw| serde_json::from_str(&raw).ok());

    let Ok(versions_resp) = client
        .get("https://ddragon.leagueoflegends.com/api/versions.json")
        .send()
        .await
    else {
        return cached.unwrap_or_default();
    };
    let Ok(versions) = versions_resp.json::<Vec<String>>().await else {
        return cached.unwrap_or_default();
    };
    let Some(latest_patch) = versions.first().cloned() else {
        return cached.unwrap_or_default();
    };

    if let Some(existing) = &cached
        && existing.patch == latest_patch
        && !existing.champions.is_empty()
        && !existing.perks.is_empty()
    {
        return existing.clone();
    }

    let champ_url =
        format!("https://ddragon.leagueoflegends.com/cdn/{latest_patch}/data/en_US/champion.json");
    let runes_url = format!(
        "https://ddragon.leagueoflegends.com/cdn/{latest_patch}/data/en_US/runesReforged.json"
    );

    let mut next_cache = DDragonCache {
        patch: latest_patch,
        ..Default::default()
    };

    if let Ok(resp) = client.get(&champ_url).send().await
        && let Ok(json) = resp.json::<Value>().await
        && let Some(data_obj) = json.get("data").and_then(|v| v.as_object())
    {
        for (_k, entry) in data_obj {
            let key = entry
                .get("id")
                .and_then(|v| v.as_str())
                .unwrap_or_default()
                .to_string();
            let name = entry
                .get("name")
                .and_then(|v| v.as_str())
                .unwrap_or_default()
                .to_string();
            let num_id = entry
                .get("key")
                .and_then(|v| v.as_str())
                .and_then(|s| s.parse::<i64>().ok())
                .unwrap_or(0);
            if num_id > 0 && !key.is_empty() {
                next_cache
                    .champions
                    .insert(num_id, ChampionMeta { key, name });
            }
        }
    }

    if let Ok(resp) = client.get(&runes_url).send().await
        && let Ok(trees_arr) = resp.json::<Vec<Value>>().await
    {
        for tree in trees_arr {
            let tree_id = tree.get("id").and_then(|v| v.as_i64()).unwrap_or(0);
            let tree_name = tree
                .get("name")
                .and_then(|v| v.as_str())
                .unwrap_or("Runes")
                .to_string();
            if tree_id > 0 {
                next_cache.trees.insert(tree_id, tree_name);
            }

            if let Some(slots) = tree.get("slots").and_then(|v| v.as_array()) {
                for (slot_idx, slot) in slots.iter().enumerate() {
                    if let Some(runes) = slot.get("runes").and_then(|v| v.as_array()) {
                        for rune in runes {
                            let perk_id = rune.get("id").and_then(|v| v.as_i64()).unwrap_or(0);
                            let perk_name = rune
                                .get("name")
                                .and_then(|v| v.as_str())
                                .unwrap_or_default()
                                .to_string();
                            if perk_id > 0 && !perk_name.is_empty() {
                                next_cache.perks.insert(
                                    perk_id,
                                    PerkMeta {
                                        name: perk_name,
                                        tree_id,
                                        slot: slot_idx,
                                    },
                                );
                            }
                        }
                    }
                }
            }
        }
    }

    for (shard_id, shard_name) in [
        (5001, "Health Scaling"),
        (5005, "Attack Speed"),
        (5007, "Ability Haste"),
        (5008, "Adaptive Force"),
        (5010, "Move Speed"),
        (5011, "Flat Health"),
        (5013, "Tenacity & Slow Resist"),
    ] {
        next_cache.perks.insert(
            shard_id,
            PerkMeta {
                name: shard_name.to_string(),
                tree_id: 5000,
                slot: 4,
            },
        );
    }

    if !next_cache.champions.is_empty() && !next_cache.perks.is_empty() {
        if let Ok(serialized) = serde_json::to_string(&next_cache) {
            let _ = fs::write(cache_path, serialized);
        }
        next_cache
    } else {
        cached.unwrap_or(next_cache)
    }
}

async fn fetch_onetricks_runes(
    client: &Client,
    champion_key: &str,
    role: &str,
    ddragon: &DDragonCache,
) -> Option<ParsedRuneBuild> {
    let mut urls = Vec::new();
    let role_param = match role {
        "TOP" => Some("top"),
        "JNG" => Some("jungle"),
        "MID" => Some("mid"),
        "BOT" => Some("adc"),
        "SUP" => Some("support"),
        _ => None,
    };

    if let Some(r) = role_param {
        urls.push((
            format!("https://www.onetricks.gg/champions/builds/{champion_key}?role={r}"),
            "Onetricks.gg",
        ));
    }
    urls.push((
        format!("https://www.onetricks.gg/champions/builds/{champion_key}"),
        "Onetricks.gg",
    ));

    let lower_key = champion_key.to_ascii_lowercase();
    urls.push((
        format!("https://www.op.gg/champions/{lower_key}/build"),
        "OP.GG",
    ));

    for (url, source_label) in urls {
        let Ok(resp) = client.get(&url).send().await else {
            continue;
        };
        if !resp.status().is_success() {
            continue;
        }
        let Ok(html) = resp.text().await else {
            continue;
        };
        if let Some(mut build) = extract_best_rune_build_from_html(&html, ddragon) {
            build.source_label = source_label.to_string();
            return Some(build);
        }
    }

    None
}

fn extract_best_rune_build_from_html(
    html: &str,
    ddragon: &DDragonCache,
) -> Option<ParsedRuneBuild> {
    let unescaped = html.replace("\\\"", "\"");
    let arrays = extract_int_arrays(&unescaped);

    let mut primary_four: Option<(i64, [i64; 4], usize)> = None;
    let mut secondary_twos: Vec<(usize, i64, [i64; 2])> = Vec::new();
    let mut shard_threes: Vec<(usize, Vec<i64>)> = Vec::new();

    for (idx, arr) in arrays.iter().enumerate() {
        if arr.len() >= 6
            && let Some((p_style, s_style, six_perks)) = validate_six_runes(&arr[..6], ddragon)
        {
            if arr.len() >= 9 && arr[6..9].iter().all(|id| is_stat_shard(*id)) {
                let mut full = six_perks;
                full.extend_from_slice(&arr[6..9]);
                return Some(ParsedRuneBuild {
                    primary_style_id: p_style,
                    sub_style_id: s_style,
                    selected_perk_ids: full,
                    source_label: "Onetricks.gg".to_string(),
                });
            }
            if primary_four.is_none() {
                let p_arr = [six_perks[0], six_perks[1], six_perks[2], six_perks[3]];
                let s_arr = [six_perks[4], six_perks[5]];
                primary_four = Some((p_style, p_arr, idx));
                secondary_twos.push((idx, s_style, s_arr));
            }
        }

        if arr.len() == 4
            && primary_four.is_none()
            && let Some((p_style, p_arr)) = validate_primary_four(arr, ddragon)
        {
            primary_four = Some((p_style, p_arr, idx));
        }

        if arr.len() == 2
            && let Some((s_style, s_arr)) = validate_secondary_two(arr, ddragon)
        {
            secondary_twos.push((idx, s_style, s_arr));
        }

        if arr.len() == 3 && arr.iter().all(|id| is_stat_shard(*id)) {
            shard_threes.push((idx, arr.clone()));
        }
    }

    let (p_style, p_arr, p_idx) = primary_four?;
    let (s_idx, s_style, s_arr) = secondary_twos
        .into_iter()
        .find(|(idx, s_tree, _)| *idx >= p_idx && *idx <= p_idx + 20 && *s_tree != p_style)?;

    let shards = shard_threes
        .into_iter()
        .find(|(idx, _)| *idx >= s_idx && *idx <= s_idx + 20)
        .map(|(_, s)| s)
        .unwrap_or_else(|| vec![5008, 5008, 5001]);

    let mut selected_perk_ids = Vec::with_capacity(9);
    selected_perk_ids.extend_from_slice(&p_arr);
    selected_perk_ids.extend_from_slice(&s_arr);
    selected_perk_ids.extend(shards);

    Some(ParsedRuneBuild {
        primary_style_id: p_style,
        sub_style_id: s_style,
        selected_perk_ids,
        source_label: "Onetricks.gg".to_string(),
    })
}

fn extract_int_arrays(text: &str) -> Vec<Vec<i64>> {
    let bytes = text.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;

    while i < bytes.len() {
        if bytes[i] == b'[' {
            let start = i + 1;
            let mut end = start;
            let mut ok = true;
            while end < bytes.len() && bytes[end] != b']' {
                let b = bytes[end];
                if !(b.is_ascii_digit() || b == b',' || b == b' ' || b == b'-') {
                    ok = false;
                    break;
                }
                if end - start > 120 {
                    ok = false;
                    break;
                }
                end += 1;
            }
            if ok && end < bytes.len() && bytes[end] == b']' && end > start {
                let slice = &text[start..end];
                let nums: Vec<i64> = slice
                    .split(',')
                    .filter_map(|tok| tok.trim().parse::<i64>().ok())
                    .collect();
                if nums.len() >= 2 {
                    out.push(nums);
                }
                i = end + 1;
                continue;
            }
        }
        i += 1;
    }

    out
}

fn validate_primary_four(slice: &[i64], ddragon: &DDragonCache) -> Option<(i64, [i64; 4])> {
    if slice.len() != 4 {
        return None;
    }
    let keystone = ddragon.perks.get(&slice[0])?;
    if keystone.slot != 0 || keystone.tree_id < 8000 {
        return None;
    }
    let primary_tree = keystone.tree_id;
    let mut slots = [0i64; 4];
    slots[0] = slice[0];

    for &pid in &slice[1..4] {
        let meta = ddragon.perks.get(&pid)?;
        if meta.tree_id != primary_tree || !(1..=3).contains(&meta.slot) || slots[meta.slot] != 0 {
            return None;
        }
        slots[meta.slot] = pid;
    }

    Some((primary_tree, slots))
}

fn validate_secondary_two(slice: &[i64], ddragon: &DDragonCache) -> Option<(i64, [i64; 2])> {
    if slice.len() != 2 {
        return None;
    }
    let sec1 = ddragon.perks.get(&slice[0])?;
    let sec2 = ddragon.perks.get(&slice[1])?;
    if sec1.tree_id < 8000
        || sec2.tree_id != sec1.tree_id
        || !(1..=3).contains(&sec1.slot)
        || !(1..=3).contains(&sec2.slot)
        || sec1.slot == sec2.slot
    {
        return None;
    }

    let ordered = if sec1.slot < sec2.slot {
        [slice[0], slice[1]]
    } else {
        [slice[1], slice[0]]
    };
    Some((sec1.tree_id, ordered))
}

fn validate_six_runes(slice: &[i64], ddragon: &DDragonCache) -> Option<(i64, i64, Vec<i64>)> {
    if slice.len() < 6 {
        return None;
    }
    let (primary_tree, p_arr) = validate_primary_four(&slice[..4], ddragon)?;
    let (sub_tree, s_arr) = validate_secondary_two(&slice[4..6], ddragon)?;
    if sub_tree == primary_tree {
        return None;
    }
    let mut ordered = Vec::with_capacity(6);
    ordered.extend_from_slice(&p_arr);
    ordered.extend_from_slice(&s_arr);
    Some((primary_tree, sub_tree, ordered))
}

fn is_stat_shard(id: i64) -> bool {
    matches!(id, 5001 | 5005 | 5007 | 5008 | 5010 | 5011 | 5013)
}

async fn push_rune_page_to_lcu(
    client: &Client,
    base_url: &str,
    page_name: &str,
    build: &ParsedRuneBuild,
) -> Result<(), String> {
    let payload = json!({
        "name": page_name,
        "primaryStyleId": build.primary_style_id,
        "subStyleId": build.sub_style_id,
        "selectedPerkIds": build.selected_perk_ids,
        "current": true
    });

    if let Ok(pages_val) = lcu_get_json(client, base_url, "/lol-perks/v1/pages").await
        && let Some(pages) = pages_val.as_array()
    {
        let target_id = pages
            .iter()
            .find(|p| {
                p.get("isEditable").and_then(|v| v.as_bool()).unwrap_or(false)
                    && p.get("name")
                        .and_then(|v| v.as_str())
                        .map(|n| n.starts_with("Puerh ·"))
                        .unwrap_or(false)
            })
            .or_else(|| {
                pages.iter().find(|p| {
                    p.get("isEditable").and_then(|v| v.as_bool()).unwrap_or(false)
                        && p.get("current").and_then(|v| v.as_bool()).unwrap_or(false)
                })
            })
            .or_else(|| {
                pages
                    .iter()
                    .find(|p| p.get("isEditable").and_then(|v| v.as_bool()).unwrap_or(false))
            })
            .and_then(|p| p.get("id").and_then(|v| v.as_i64()));

        if let Some(page_id) = target_id {
            let put_url = format!("{base_url}/lol-perks/v1/pages/{page_id}");
            if let Ok(resp) = client.put(&put_url).json(&payload).send().await
                && resp.status().is_success()
            {
                let curr_url = format!("{base_url}/lol-perks/v1/currentpage");
                let _ = client.put(&curr_url).json(&page_id).send().await;
                return Ok(());
            }
        }
    }

    let post_url = format!("{base_url}/lol-perks/v1/pages");
    let resp = client
        .post(&post_url)
        .json(&payload)
        .send()
        .await
        .map_err(|e| e.to_string())?;
    if resp.status().is_success() {
        Ok(())
    } else {
        Err(format!("POST /lol-perks/v1/pages failed ({})", resp.status()))
    }
}

fn describe_rune_page(
    champ_name: &str,
    build: &ParsedRuneBuild,
    ddragon: &DDragonCache,
) -> ImportedRunePage {
    let primary_style_name = ddragon
        .trees
        .get(&build.primary_style_id)
        .cloned()
        .unwrap_or_else(|| "Primary".to_string());
    let sub_style_name = ddragon
        .trees
        .get(&build.sub_style_id)
        .cloned()
        .unwrap_or_else(|| "Secondary".to_string());

    let perk_names: Vec<String> = build
        .selected_perk_ids
        .iter()
        .map(|id| {
            ddragon
                .perks
                .get(id)
                .map(|m| m.name.clone())
                .unwrap_or_else(|| format!("#{id}"))
        })
        .collect();

    let keystone_name = perk_names
        .first()
        .cloned()
        .unwrap_or_else(|| "Keystone".to_string());

    ImportedRunePage {
        champion_name: champ_name.to_string(),
        primary_style_name,
        sub_style_name,
        keystone_name,
        perk_names,
        source_label: build.source_label.clone(),
    }
}

fn build_demo_snapshot() -> LcuSnapshot {
    LcuSnapshot {
        connected: true,
        gameflow_phase: "ChampSelect (Demo)".to_string(),
        current_summoner: "Harbor#fih".to_string(),
        local_champion_id: 266,
        local_champion_key: "Aatrox".to_string(),
        local_champion_name: "Aatrox".to_string(),
        local_role: "TOP".to_string(),
        allies: vec![
            ScoutedPlayer {
                cell_id: 0,
                role: "TOP".to_string(),
                champion_id: 266,
                champion_key: "Aatrox".to_string(),
                champion_name: "Aatrox".to_string(),
                riot_name: "Harbor".to_string(),
                riot_tag: "fih".to_string(),
                is_local_player: true,
            },
            ScoutedPlayer {
                cell_id: 1,
                role: "JNG".to_string(),
                champion_id: 64,
                champion_key: "LeeSin".to_string(),
                champion_name: "Lee Sin".to_string(),
                riot_name: "Agurin".to_string(),
                riot_tag: "EUW".to_string(),
                is_local_player: false,
            },
            ScoutedPlayer {
                cell_id: 2,
                role: "MID".to_string(),
                champion_id: 103,
                champion_key: "Ahri".to_string(),
                champion_name: "Ahri".to_string(),
                riot_name: "Caps".to_string(),
                riot_tag: "EUW".to_string(),
                is_local_player: false,
            },
            ScoutedPlayer {
                cell_id: 3,
                role: "BOT".to_string(),
                champion_id: 145,
                champion_key: "Kaisa".to_string(),
                champion_name: "Kai'Sa".to_string(),
                riot_name: "Caliste".to_string(),
                riot_tag: "EUW".to_string(),
                is_local_player: false,
            },
            ScoutedPlayer {
                cell_id: 4,
                role: "SUP".to_string(),
                champion_id: 412,
                champion_key: "Thresh".to_string(),
                champion_name: "Thresh".to_string(),
                riot_name: "Mikyx".to_string(),
                riot_tag: "EUW".to_string(),
                is_local_player: false,
            },
        ],
        enemies: vec![
            ScoutedPlayer {
                cell_id: 5,
                role: "TOP".to_string(),
                champion_id: 24,
                champion_key: "Jax".to_string(),
                champion_name: "Jax".to_string(),
                riot_name: String::new(),
                riot_tag: String::new(),
                is_local_player: false,
            },
            ScoutedPlayer {
                cell_id: 6,
                role: "JNG".to_string(),
                champion_id: 254,
                champion_key: "Vi".to_string(),
                champion_name: "Vi".to_string(),
                riot_name: String::new(),
                riot_tag: String::new(),
                is_local_player: false,
            },
        ],
        imported_runes: Some(ImportedRunePage {
            champion_name: "Aatrox".to_string(),
            primary_style_name: "Precision".to_string(),
            sub_style_name: "Resolve".to_string(),
            keystone_name: "Conqueror".to_string(),
            perk_names: vec![
                "Conqueror".to_string(),
                "Triumph".to_string(),
                "Legend: Alacrity".to_string(),
                "Last Stand".to_string(),
                "Bone Plating".to_string(),
                "Overgrowth".to_string(),
                "Adaptive Force".to_string(),
                "Adaptive Force".to_string(),
                "Health Scaling".to_string(),
            ],
            source_label: "Onetricks.gg".to_string(),
        }),
        rune_status: "Demo Champ Select active.".to_string(),
        demo_mode: true,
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

fn base64_encode(input: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    for chunk in input.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = if chunk.len() > 1 { chunk[1] as u32 } else { 0 };
        let b2 = if chunk.len() > 2 { chunk[2] as u32 } else { 0 };
        let triple = (b0 << 16) | (b1 << 8) | b2;

        out.push(TABLE[((triple >> 18) & 0x3F) as usize] as char);
        out.push(TABLE[((triple >> 12) & 0x3F) as usize] as char);
        if chunk.len() > 1 {
            out.push(TABLE[((triple >> 6) & 0x3F) as usize] as char);
        } else {
            out.push('=');
        }
        if chunk.len() > 2 {
            out.push(TABLE[(triple & 0x3F) as usize] as char);
        } else {
            out.push('=');
        }
    }
    out
}