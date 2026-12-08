use std::fs;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use adblock::Engine;
use adblock::lists::{FilterSet, ParseOptions};

use crate::settings::puerh_appdata_dir;

const FILTER_LISTS: &[(&str, &str)] = &[
    ("easylist.txt", "https://easylist.to/easylist/easylist.txt"),
    ("easyprivacy.txt", "https://easylist.to/easylist/easyprivacy.txt"),
    (
        "ublock-filters.txt",
        "https://ublockorigin.github.io/uAssets/filters/filters.txt",
    ),
    (
        "ublock-quick-fixes.txt",
        "https://ublockorigin.github.io/uAssets/filters/quick-fixes.txt",
    ),
];

/// Returns `%APPDATA%\Puerh\filters` and ensures the folder exists.
pub fn filters_dir() -> PathBuf {
    let dir = puerh_appdata_dir().join("filters");
    let _ = fs::create_dir_all(&dir);
    dir
}

pub fn engine_cache_path() -> PathBuf {
    filters_dir().join("engine.dat")
}

/// Loads the pre-compiled adblock engine from `engine.dat` (~5 ms).
/// Returns `Ok(None)` if no cached binary exists yet.
pub fn load_cached_engine() -> Result<Option<Arc<Engine>>, String> {
    let path = engine_cache_path();
    if !path.exists() {
        return Ok(None);
    }

    let bytes = fs::read(&path).map_err(|e| format!("Failed to read engine.dat: {e}"))?;
    let mut engine = Engine::default();
    engine
        .deserialize(&bytes)
        .map_err(|e| format!("Failed to deserialize engine.dat: {e:?}"))?;

    Ok(Some(Arc::new(engine)))
}

/// Downloads EasyList, EasyPrivacy, and uBlock Origin filter lists,
/// compiles them into an `adblock::Engine`, and caches `engine.dat`.
pub async fn download_and_compile_engine() -> Result<Arc<Engine>, String> {
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(25))
        .user_agent("Puerh/0.1")
        .build()
        .map_err(|e| format!("HTTP client error: {e}"))?;

    let dir = filters_dir();
    let mut downloaded = Vec::with_capacity(FILTER_LISTS.len());

    for (filename, url) in FILTER_LISTS {
        let resp = client
            .get(*url)
            .send()
            .await
            .map_err(|e| format!("Failed to download {filename}: {e}"))?;

        if !resp.status().is_success() {
            return Err(format!("Server returned {} for {filename}", resp.status()));
        }

        let text = resp
            .text()
            .await
            .map_err(|e| format!("Failed to read {filename}: {e}"))?;

        let list_path = dir.join(filename);
        let _ = fs::write(&list_path, &text);
        downloaded.push(text);
    }

    // Compiling thousands of filter rules is CPU-bound, so run it off the async executor thread.
    tokio::task::spawn_blocking(move || {
        let mut filter_set = FilterSet::new(false);
        for text in downloaded {
            filter_set.add_filter_list(text, ParseOptions::default());
        }

        let engine = Engine::new_with_filter_set(filter_set);
        let serialized = engine.serialize();
        fs::write(engine_cache_path(), serialized)
            .map_err(|e| format!("Failed to save engine.dat: {e}"))?;

        Ok(Arc::new(engine))
    })
    .await
    .map_err(|e| format!("Adblock compile task panicked: {e}"))?
}

/// Builds JavaScript to inject cosmetic CSS hiding rules and uBlock scriptlets for a page URL.
pub fn cosmetic_injection_js(engine: &Engine, url: &str) -> Option<String> {
    let resources = engine.url_cosmetic_resources(url);
    if resources.hide_selectors.is_empty() && resources.injected_script.is_empty() {
        return None;
    }

    let selectors: Vec<&str> = resources.hide_selectors.iter().map(|s| s.as_str()).collect();
    let selectors_json = serde_json::to_string(&selectors).unwrap_or_else(|_| "[]".to_string());

    let mut js = format!(
        r#"(() => {{
  const selectors = {selectors_json};
  const old = document.getElementById('puerh-adblock-cosmetic');
  if (old) old.remove();
  if (selectors.length > 0) {{
    const style = document.createElement('style');
    style.id = 'puerh-adblock-cosmetic';
    (document.head || document.documentElement).appendChild(style);
    const sheet = style.sheet;
    if (sheet) {{
      const chunkSize = 50;
      for (let i = 0; i < selectors.length; i += chunkSize) {{
        const chunk = selectors.slice(i, i + chunkSize);
        try {{
          sheet.insertRule(chunk.join(',') + '{{display:none!important;}}', sheet.cssRules.length);
        }} catch (_) {{
          for (const sel of chunk) {{
            try {{
              sheet.insertRule(sel + '{{display:none!important;}}', sheet.cssRules.length);
            }} catch (_) {{}}
          }}
        }}
      }}
    }}
  }}
}})();"#
    );

    if !resources.injected_script.is_empty() {
        js.push('\n');
        js.push_str(&resources.injected_script);
    }

    Some(js)
}
