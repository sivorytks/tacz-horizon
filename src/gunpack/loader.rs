//! Directory and `.zip` gunpack scanner with overlay resolution (`GunPackLoader`).

use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File};
use std::io::Read;
use std::path::Path;

use zip::ZipArchive;

use super::gun_data::{GunData, GunIndex};
use super::item_data::{AmmoIndex, AttachmentData, AttachmentIndex, BlockData, BlockIndex};
use super::jsonc::from_jsonc_str;
use super::meta::{PackMeta, Version, resolve_safe_path, validate_safe_relative_path};
use super::recipes::{GUN_SMITH_TABLE_RECIPE_TYPE, GunSmithTableRecipe, RecipeFilter};
use super::tags::AllowAttachmentTagMatcher;
use super::{GunPackError, ResourceId};

/// Aggregated gunpack data loaded from one or more directories / `.zip` archives.
#[derive(Clone, Debug, Default)]
pub struct LoadedGunPack {
    pub packs: Vec<PackMeta>,
    pub guns_index: BTreeMap<ResourceId, GunIndex>,
    pub guns_data: BTreeMap<ResourceId, GunData>,
    pub ammo_index: BTreeMap<ResourceId, AmmoIndex>,
    pub attachments_index: BTreeMap<ResourceId, AttachmentIndex>,
    pub attachments_data: BTreeMap<ResourceId, AttachmentData>,
    pub blocks_index: BTreeMap<ResourceId, BlockIndex>,
    pub blocks_data: BTreeMap<ResourceId, BlockData>,
    pub allow_attachment_tags: AllowAttachmentTagMatcher,
    pub recipes: BTreeMap<ResourceId, GunSmithTableRecipe>,
    pub recipe_filters: BTreeMap<ResourceId, RecipeFilter>,
    pub scripts: BTreeMap<ResourceId, String>,
}

/// Loads gunpacks from unpacked directories and `.zip` archives, applying versioned overlays.
pub struct GunPackLoader;

impl GunPackLoader {
    /// Scans a `<gamedir>/tacz/` directory, loading all valid subdirectories and `.zip` archives
    /// compatible with `mc_version` in deterministic alphabetical order.
    pub fn load_all_from_dir(
        tacz_dir: &Path,
        mc_version: &Version,
    ) -> Result<LoadedGunPack, GunPackError> {
        let mut combined = LoadedGunPack::default();
        if !tacz_dir.exists() {
            return Ok(combined);
        }

        let mut entries: Vec<_> = fs::read_dir(tacz_dir)?
            .filter_map(|e| e.ok())
            .collect();
        entries.sort_by_key(|e| e.file_name());

        for entry in entries {
            let path = entry.path();
            let file_type = fs::symlink_metadata(&path)?.file_type();
            if file_type.is_symlink() {
                return Err(GunPackError::PathTraversal(format!(
                    "symlinked gunpack entry rejected: '{}'",
                    path.display()
                )));
            }

            if file_type.is_dir() {
                if path.join("gunpack.meta.json").is_file() {
                    Self::load_pack_dir_into(&path, mc_version, &mut combined)?;
                }
            } else if file_type.is_file()
                && path
                    .extension()
                    .and_then(|e| e.to_str())
                    .is_some_and(|e| e.eq_ignore_ascii_case("zip"))
            {
                Self::load_pack_zip_into(&path, mc_version, &mut combined)?;
            }
        }

        Ok(combined)
    }

    /// Loads a single unpacked gunpack directory.
    pub fn load_pack_dir(
        pack_dir: &Path,
        mc_version: &Version,
    ) -> Result<LoadedGunPack, GunPackError> {
        let mut loaded = LoadedGunPack::default();
        Self::load_pack_dir_into(pack_dir, mc_version, &mut loaded)?;
        Ok(loaded)
    }

    /// Loads a single `.zip` gunpack archive.
    pub fn load_pack_zip(
        zip_path: &Path,
        mc_version: &Version,
    ) -> Result<LoadedGunPack, GunPackError> {
        let mut loaded = LoadedGunPack::default();
        Self::load_pack_zip_into(zip_path, mc_version, &mut loaded)?;
        Ok(loaded)
    }

    fn load_pack_dir_into(
        pack_dir: &Path,
        mc_version: &Version,
        out: &mut LoadedGunPack,
    ) -> Result<(), GunPackError> {
        let meta_path = resolve_safe_path(pack_dir, "gunpack.meta.json")?;
        let meta_raw = fs::read_to_string(&meta_path)?;
        let meta = PackMeta::parse(&meta_raw)?;
        if !meta.supports_minecraft(mc_version)? {
            return Ok(());
        }

        let mut virtual_files: BTreeMap<String, Vec<u8>> = BTreeMap::new();
        collect_dir_data_files(pack_dir, "data", "", &mut virtual_files)?;

        for overlay_dir in meta.active_overlays(mc_version)? {
            let overlay_data_rel = format!("{overlay_dir}/data");
            let overlay_root = resolve_safe_path(pack_dir, &overlay_data_rel)?;
            if overlay_root.is_dir() {
                collect_dir_data_files(pack_dir, &overlay_data_rel, "", &mut virtual_files)?;
            }
        }

        parse_virtual_data_layer(&virtual_files, out)?;
        out.packs.push(meta);
        Ok(())
    }

    fn load_pack_zip_into(
        zip_path: &Path,
        mc_version: &Version,
        out: &mut LoadedGunPack,
    ) -> Result<(), GunPackError> {
        let file = File::open(zip_path)?;
        let mut archive =
            ZipArchive::new(file).map_err(|e| GunPackError::ZipError(e.to_string()))?;

        let mut raw_entries: BTreeMap<String, Vec<u8>> = BTreeMap::new();
        for i in 0..archive.len() {
            let mut entry = archive
                .by_index(i)
                .map_err(|e| GunPackError::ZipError(e.to_string()))?;
            if entry.is_dir() {
                continue;
            }
            let name = entry.name().to_owned();
            validate_safe_relative_path(&name)?;
            let mut buf = Vec::with_capacity(entry.size() as usize);
            entry.read_to_end(&mut buf)?;
            raw_entries.insert(name, buf);
        }

        let meta_bytes = raw_entries.get("gunpack.meta.json").ok_or_else(|| {
            GunPackError::InvalidMeta(format!(
                "missing gunpack.meta.json in '{}'",
                zip_path.display()
            ))
        })?;
        let meta_str = std::str::from_utf8(meta_bytes)
            .map_err(|e| GunPackError::InvalidMeta(format!("non-UTF8 gunpack.meta.json: {e}")))?;
        let meta = PackMeta::parse(meta_str)?;
        if !meta.supports_minecraft(mc_version)? {
            return Ok(());
        }

        let mut virtual_files: BTreeMap<String, Vec<u8>> = BTreeMap::new();
        for (path, bytes) in &raw_entries {
            if let Some(rel) = path.strip_prefix("data/") {
                virtual_files.insert(rel.to_owned(), bytes.clone());
            }
        }
        for overlay_dir in meta.active_overlays(mc_version)? {
            let prefix = format!("{overlay_dir}/data/");
            for (path, bytes) in &raw_entries {
                if let Some(rel) = path.strip_prefix(&prefix) {
                    virtual_files.insert(rel.to_owned(), bytes.clone());
                }
            }
        }

        parse_virtual_data_layer(&virtual_files, out)?;
        out.packs.push(meta);
        Ok(())
    }
}

fn collect_dir_data_files(
    pack_root: &Path,
    base_rel: &str,
    sub_rel: &str,
    out: &mut BTreeMap<String, Vec<u8>>,
) -> Result<(), GunPackError> {
    let dir_rel = if sub_rel.is_empty() {
        base_rel.to_owned()
    } else {
        format!("{base_rel}/{sub_rel}")
    };
    let dir_path = resolve_safe_path(pack_root, &dir_rel)?;
    if !dir_path.is_dir() {
        return Ok(());
    }

    let mut entries: Vec<_> = fs::read_dir(&dir_path)?
        .filter_map(|e| e.ok())
        .collect();
    entries.sort_by_key(|e| e.file_name());

    for entry in entries {
        let name = entry.file_name();
        let Some(name_str) = name.to_str() else {
            continue;
        };
        let next_sub = if sub_rel.is_empty() {
            name_str.to_owned()
        } else {
            format!("{sub_rel}/{name_str}")
        };
        let full_rel = format!("{base_rel}/{next_sub}");
        let full_path = resolve_safe_path(pack_root, &full_rel)?;
        let ft = fs::symlink_metadata(&full_path)?.file_type();
        if ft.is_symlink() {
            return Err(GunPackError::PathTraversal(format!(
                "symlink rejected at '{}'",
                full_path.display()
            )));
        }
        if ft.is_dir() {
            collect_dir_data_files(pack_root, base_rel, &next_sub, out)?;
        } else if ft.is_file() {
            out.insert(next_sub, fs::read(&full_path)?);
        }
    }
    Ok(())
}

/// Parses a merged `data/` virtual layer (keys are relative to `data/`, e.g. `tacz/index/guns/ak47.json`).
fn parse_virtual_data_layer(
    files: &BTreeMap<String, Vec<u8>>,
    out: &mut LoadedGunPack,
) -> Result<(), GunPackError> {
    // Detect namespaces that have 1.21+ `recipe/` entries so we don't double-load legacy `recipes/`.
    let mut namespaces_with_v121_recipe: BTreeSet<String> = BTreeSet::new();
    for rel in files.keys() {
        if let Some((ns, rest)) = rel.split_once('/')
            && rest.starts_with("recipe/")
            && rest.ends_with(".json")
        {
            namespaces_with_v121_recipe.insert(ns.to_owned());
        }
    }

    for (rel, bytes) in files {
        let Some((ns, rest)) = rel.split_once('/') else {
            continue;
        };

        if let Some(sub) = rest.strip_prefix("index/guns/").and_then(|s| s.strip_suffix(".json")) {
            let id = ResourceId::new(ns, sub)?;
            let parsed: GunIndex = parse_utf8_jsonc(bytes, rel)?;
            out.guns_index.insert(id, parsed);
        } else if let Some(sub) = rest.strip_prefix("data/guns/").and_then(|s| s.strip_suffix(".json")) {
            let id = ResourceId::new(ns, sub)?;
            let parsed: GunData = parse_utf8_jsonc(bytes, rel)?;
            out.guns_data.insert(id, parsed);
        } else if let Some(sub) = rest.strip_prefix("index/ammo/").and_then(|s| s.strip_suffix(".json")) {
            let id = ResourceId::new(ns, sub)?;
            let parsed: AmmoIndex = parse_utf8_jsonc(bytes, rel)?;
            out.ammo_index.insert(id, parsed);
        } else if let Some(sub) = rest
            .strip_prefix("index/attachments/")
            .and_then(|s| s.strip_suffix(".json"))
        {
            let id = ResourceId::new(ns, sub)?;
            let parsed: AttachmentIndex = parse_utf8_jsonc(bytes, rel)?;
            out.attachments_index.insert(id, parsed);
        } else if let Some(sub) = rest
            .strip_prefix("data/attachments/")
            .and_then(|s| s.strip_suffix(".json"))
        {
            let id = ResourceId::new(ns, sub)?;
            let parsed: AttachmentData = parse_utf8_jsonc(bytes, rel)?;
            out.attachments_data.insert(id, parsed);
        } else if let Some(sub) = rest
            .strip_prefix("index/blocks/")
            .and_then(|s| s.strip_suffix(".json"))
        {
            let id = ResourceId::new(ns, sub)?;
            let parsed: BlockIndex = parse_utf8_jsonc(bytes, rel)?;
            out.blocks_index.insert(id, parsed);
        } else if let Some(sub) = rest
            .strip_prefix("data/blocks/")
            .and_then(|s| s.strip_suffix(".json"))
        {
            let id = ResourceId::new(ns, sub)?;
            let parsed: BlockData = parse_utf8_jsonc(bytes, rel)?;
            out.blocks_data.insert(id, parsed);
        } else if let Some(sub) = rest
            .strip_prefix("tacz_tags/attachments/")
            .and_then(|s| s.strip_suffix(".json"))
        {
            let id = ResourceId::new(ns, sub)?;
            let entries: Vec<String> = parse_utf8_jsonc(bytes, rel)?;
            out.allow_attachment_tags.merge_tag(id, entries);
        } else if let Some(sub) = rest
            .strip_prefix("recipe_filters/")
            .and_then(|s| s.strip_suffix(".json"))
        {
            let id = ResourceId::new(ns, sub)?;
            let filter: RecipeFilter = parse_utf8_jsonc(bytes, rel)?;
            out.recipe_filters.insert(id, filter);
        } else if let Some(sub) = rest.strip_prefix("recipe/").and_then(|s| s.strip_suffix(".json")) {
            let id = ResourceId::new(ns, sub)?;
            let recipe: GunSmithTableRecipe = parse_utf8_jsonc(bytes, rel)?;
            if recipe.recipe_type.to_string() == GUN_SMITH_TABLE_RECIPE_TYPE {
                out.recipes.insert(id, recipe);
            }
        } else if !namespaces_with_v121_recipe.contains(ns)
            && let Some(sub) = rest
                .strip_prefix("recipes/")
                .and_then(|s| s.strip_suffix(".json"))
        {
            let id = ResourceId::new(ns, sub)?;
            let recipe: GunSmithTableRecipe = parse_utf8_jsonc(bytes, rel)?;
            if recipe.recipe_type.to_string() == GUN_SMITH_TABLE_RECIPE_TYPE {
                out.recipes.insert(id, recipe);
            }
        } else if let Some(sub) = rest.strip_prefix("scripts/").and_then(|s| s.strip_suffix(".lua")) {
            let id = ResourceId::new(ns, sub)?;
            let script = std::str::from_utf8(bytes)
                .map_err(|e| GunPackError::InvalidMeta(format!("non-UTF8 script '{rel}': {e}")))?;
            out.scripts.insert(id, script.to_owned());
        }
    }

    Ok(())
}

fn parse_utf8_jsonc<T: serde::de::DeserializeOwned>(
    bytes: &[u8],
    rel_path: &str,
) -> Result<T, GunPackError> {
    let text = std::str::from_utf8(bytes)
        .map_err(|e| GunPackError::InvalidMeta(format!("non-UTF8 file '{rel_path}': {e}")))?;
    from_jsonc_str(text).map_err(|e| GunPackError::InvalidMeta(format!("in '{rel_path}': {e}")))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use zip::write::SimpleFileOptions;

    #[test]
    fn loads_zip_gunpack_with_overlay_override() {
        let tmp_zip = std::env::temp_dir().join(format!(
            "tacz_test_pack_{}.zip",
            std::process::id()
        ));
        let file = File::create(&tmp_zip).unwrap();
        let mut zip = zip::ZipWriter::new(file);
        let opts = SimpleFileOptions::default();

        zip.start_file("gunpack.meta.json", opts).unwrap();
        zip.write_all(
            br#"{
                "namespace": "demo",
                "dependencies": { "minecraft": "[1.20.1],[1.21.1]" },
                "overlays": { "entries": [{ "directory": "compat_1_21_1", "minecraft": "[1.21.1]" }] }
            }"#,
        )
        .unwrap();

        zip.start_file("data/demo/index/ammo/9mm.json", opts).unwrap();
        zip.write_all(
            br#"{ "name": "demo.ammo.9mm", "display": "demo:9mm_display", "stack_size": 30 }"#,
        )
        .unwrap();

        zip.start_file("compat_1_21_1/data/demo/index/ammo/9mm.json", opts)
            .unwrap();
        zip.write_all(
            br#"{ "name": "demo.ammo.9mm", "display": "demo:9mm_display", "stack_size": 60 }"#,
        )
        .unwrap();

        zip.finish().unwrap();

        let v120 = Version::parse("1.20.1").unwrap();
        let loaded_120 = GunPackLoader::load_pack_zip(&tmp_zip, &v120).unwrap();
        assert_eq!(
            loaded_120.ammo_index[&ResourceId::parse("demo:9mm").unwrap()].stack_size,
            30
        );

        let v121 = Version::parse("1.21.1").unwrap();
        let loaded_121 = GunPackLoader::load_pack_zip(&tmp_zip, &v121).unwrap();
        assert_eq!(
            loaded_121.ammo_index[&ResourceId::parse("demo:9mm").unwrap()].stack_size,
            60
        );

        let _ = fs::remove_file(&tmp_zip);
    }

    #[test]
    fn loads_reference_tacz_default_gun_pack() {
        let default_pack = Path::new(
            r"C:\Users\admin\AppData\Roaming\ModrinthApp\profiles\NeoForge 1.21.1\tacz\tacz_default_gun",
        );
        if !default_pack.is_dir() {
            return;
        }

        let v121 = Version::parse("1.21.1").unwrap();
        let loaded = GunPackLoader::load_pack_dir(default_pack, &v121).unwrap();

        assert_eq!(loaded.guns_index.len(), 70);
        assert_eq!(loaded.guns_data.len(), 70);
        assert_eq!(loaded.ammo_index.len(), 25);
        assert_eq!(loaded.attachments_index.len(), 128);
        assert_eq!(loaded.blocks_index.len(), 3);
        assert_eq!(loaded.recipes.len(), 199);
        assert_eq!(loaded.scripts.len(), 13);

        // Verify allow_attachments tag matching on a real gun (ak47).
        assert!(loaded.allow_attachment_tags.check_attachment_allowed(
            &ResourceId::parse("tacz:ak47").unwrap(),
            &ResourceId::parse("tacz:sight_coyote").unwrap()
        ));
    }
}
