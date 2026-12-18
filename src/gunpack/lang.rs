//! Gunpack language files (`assets/<ns>/lang/en_us.json`) used to name gun and ammo stacks.

use std::collections::HashMap;
use std::path::Path;
use std::sync::{OnceLock, RwLock};

use super::jsonc::from_jsonc_str;

fn table() -> &'static RwLock<HashMap<String, String>> {
    static TABLE: OnceLock<RwLock<HashMap<String, String>>> = OnceLock::new();
    TABLE.get_or_init(|| RwLock::new(HashMap::new()))
}

/// Loads `en_us.json` of every directory gunpack under `tacz_dir` (zip packs are skipped).
pub fn load_from_dir(tacz_dir: &Path) {
    let mut merged: HashMap<String, String> = HashMap::new();
    let Ok(packs) = std::fs::read_dir(tacz_dir) else {
        return;
    };
    for pack in packs.flatten() {
        let assets = pack.path().join("assets");
        let Ok(namespaces) = std::fs::read_dir(&assets) else {
            continue;
        };
        for ns in namespaces.flatten() {
            let file = ns.path().join("lang").join("en_us.json");
            let Ok(text) = std::fs::read_to_string(&file) else {
                continue;
            };
            if let Ok(map) = from_jsonc_str::<HashMap<String, String>>(&text) {
                merged.extend(map);
            }
        }
    }
    if let Ok(mut t) = table().write() {
        *t = merged;
    }
}

/// Looks up a translation key.
pub fn translate(key: &str) -> Option<String> {
    table().read().ok()?.get(key).cloned()
}

/// Display name of a gun id (`ns:path` -> `ns.gun.path.name`), falling back to the id.
pub fn gun_name(ns: &str, path: &str) -> String {
    translate(&format!("{ns}.gun.{path}.name")).unwrap_or_else(|| format!("{ns}:{path}"))
}

/// Display name of an ammo id (`ns:path` -> `ns.ammo.path.name`), falling back to the id.
pub fn ammo_name(ns: &str, path: &str) -> String {
    translate(&format!("{ns}.ammo.{path}.name")).unwrap_or_else(|| format!("{ns}:{path}"))
}

/// Display name of an attachment id (`ns:path` -> `ns.attachment.path.name`), falling back to the id.
pub fn attachment_name(ns: &str, path: &str) -> String {
    translate(&format!("{ns}.attachment.{path}.name")).unwrap_or_else(|| format!("{ns}:{path}"))
}
