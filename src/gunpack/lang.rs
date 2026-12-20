//! Gunpack language files (`assets/<ns>/lang/en_us.json`) used to name gun and ammo stacks.

use std::collections::HashMap;
use std::path::Path;
use std::sync::{OnceLock, RwLock};

use super::jsonc::from_jsonc_str;

fn table() -> &'static RwLock<HashMap<String, String>> {
    static TABLE: OnceLock<RwLock<HashMap<String, String>>> = OnceLock::new();
    TABLE.get_or_init(|| RwLock::new(HashMap::new()))
}

/// Loads `en_us.json` across raw root files, unpacked gunpacks (`tacz/<pack>/`,
/// `tacz/custom/<pack>/`), and `.zip` archives (with overlays) in deterministic override order.
pub fn load_from_dir(tacz_dir: &Path) {
    let mut merged: HashMap<String, String> = HashMap::new();
    let merge_text = |merged: &mut HashMap<String, String>, text: &str| {
        if let Ok(map) = from_jsonc_str::<HashMap<String, String>>(text) {
            merged.extend(map);
        }
    };
    let merge_assets_dir = |merged: &mut HashMap<String, String>, assets: &Path| {
        let Ok(namespaces) = std::fs::read_dir(assets) else {
            return;
        };
        let mut ns_dirs: Vec<_> = namespaces.flatten().collect();
        ns_dirs.sort_by_key(|e| e.file_name());
        for ns in ns_dirs {
            let file = ns.path().join("lang").join("en_us.json");
            if let Ok(text) = std::fs::read_to_string(&file) {
                merge_text(merged, &text);
            }
        }
    };
    let Ok(mc_version) = super::meta::Version::parse(super::loader::DEFAULT_MC_VERSION) else {
        return;
    };
    for pack in super::loader::discover_packs(tacz_dir, &mc_version) {
        match pack.kind {
            super::loader::PackKind::RawRoot(root) => {
                if let Ok(text) = std::fs::read_to_string(root.join("lang").join("en_us.json")) {
                    merge_text(&mut merged, &text);
                }
                merge_assets_dir(&mut merged, &root.join("assets"));
            }
            super::loader::PackKind::Dir(dir) => {
                merge_assets_dir(&mut merged, &dir.join("assets"));
                for overlay in &pack.overlays {
                    merge_assets_dir(&mut merged, &dir.join(overlay).join("assets"));
                }
            }
            super::loader::PackKind::Zip { path, prefix } => {
                let Ok(file) = std::fs::File::open(&path) else {
                    continue;
                };
                let Ok(mut archive) = zip::ZipArchive::new(std::io::BufReader::new(file)) else {
                    continue;
                };
                let mut base_texts: Vec<(String, String)> = Vec::new();
                let mut overlay_texts: Vec<(usize, String, String)> = Vec::new();
                for i in 0..archive.len() {
                    let Ok(mut entry) = archive.by_index(i) else {
                        continue;
                    };
                    if entry.is_dir() {
                        continue;
                    }
                    let normalized = super::loader::normalize_zip_entry_name(entry.name());
                    let Some(rel) = normalized.strip_prefix(&prefix) else {
                        continue;
                    };
                    if !rel.ends_with("/lang/en_us.json") {
                        continue;
                    }
                    if rel.starts_with("assets/") {
                        let mut text = String::new();
                        if std::io::Read::read_to_string(&mut entry, &mut text).is_ok() {
                            base_texts.push((rel.to_owned(), text));
                        }
                    } else if let Some((ov_idx, _)) = pack
                        .overlays
                        .iter()
                        .enumerate()
                        .find(|(_, ov)| rel.starts_with(&format!("{ov}/assets/")))
                    {
                        let mut text = String::new();
                        if std::io::Read::read_to_string(&mut entry, &mut text).is_ok() {
                            overlay_texts.push((ov_idx, rel.to_owned(), text));
                        }
                    }
                }
                base_texts.sort_by(|a, b| a.0.cmp(&b.0));
                overlay_texts.sort_by(|a, b| (a.0, &a.1).cmp(&(b.0, &b.1)));
                for (_, text) in base_texts {
                    merge_text(&mut merged, &text);
                }
                for (_, _, text) in overlay_texts {
                    merge_text(&mut merged, &text);
                }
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn merges_lang_from_raw_root_dir_and_wrapped_zip_with_overlay() {
        let root = std::env::temp_dir().join(format!("tacz_lang_test_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("assets/demo/lang")).unwrap();
        std::fs::write(
            root.join("assets/demo/lang/en_us.json"),
            r#"{ "demo.k": "raw", "demo.only_raw": "keep" }"#,
        )
        .unwrap();

        let zip_path = root.join("01_lang.zip");
        let file = std::fs::File::create(&zip_path).unwrap();
        let mut zip = zip::ZipWriter::new(file);
        let opts = zip::write::SimpleFileOptions::default();
        zip.start_file("Wrap/gunpack.meta.json", opts).unwrap();
        zip.write_all(
            br#"{
                "namespace": "demo",
                "dependencies": { "minecraft": "[1.21.1]" },
                "overlays": { "entries": [{ "directory": "compat_1_21_1", "minecraft": "[1.21.1]" }] }
            }"#,
        )
        .unwrap();
        zip.start_file("Wrap/assets/demo/lang/en_us.json", opts).unwrap();
        zip.write_all(br#"{ "demo.k": "zip_base" }"#).unwrap();
        zip.start_file("Wrap/compat_1_21_1/assets/demo/lang/en_us.json", opts)
            .unwrap();
        zip.write_all(br#"{ "demo.k": "zip_overlay" }"#).unwrap();
        zip.finish().unwrap();

        load_from_dir(&root);
        assert_eq!(translate("demo.only_raw").as_deref(), Some("keep"));
        assert_eq!(translate("demo.k").as_deref(), Some("zip_overlay"));
        let _ = std::fs::remove_dir_all(&root);
    }
}
