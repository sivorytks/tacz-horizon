//! Directory and `.zip` gunpack scanner with overlay resolution (`GunPackLoader`).

use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File};
use std::io::{BufReader, Read};
use std::path::{Path, PathBuf};

use zip::ZipArchive;

use super::gun_data::{GunData, GunIndex};
use super::item_data::{AmmoIndex, AttachmentData, AttachmentIndex, BlockData, BlockIndex};
use super::jsonc::from_jsonc_str;
use super::meta::{PackMeta, Version, resolve_safe_path, validate_safe_relative_path};
use super::recipes::{GUN_SMITH_TABLE_RECIPE_TYPE, GunSmithTableRecipe, RecipeFilter};
use super::tags::AllowAttachmentTagMatcher;
use super::{GunPackError, ResourceId};

/// Target Minecraft data/overlay version used when scanning gunpacks without an explicit version.
pub const DEFAULT_MC_VERSION: &str = "1.21.1";

/// Asset subdirectories recognized directly under `<gamedir>/tacz/` for raw manual extractions.
pub const RAW_ASSET_SUBDIRS: [&str; 10] = [
    "animations",
    "display",
    "geo_models",
    "lang",
    "models",
    "particle_definitions",
    "particles",
    "scripts",
    "tacz_sounds",
    "textures",
];

/// Concrete backing storage of a discovered gunpack source.
#[derive(Clone, Debug)]
pub enum PackKind {
    /// Unpacked gunpack directory containing `gunpack.meta.json`.
    Dir(PathBuf),
    /// `.zip` gunpack archive with optional normalized single top-level wrapper prefix (e.g. `""` or `"pack/"`).
    Zip { path: PathBuf, prefix: String },
    /// Raw extracted `assets/`/`data/` (or asset subdirs) placed directly inside `<gamedir>/tacz/`.
    RawRoot(PathBuf),
}

/// Single gunpack source discovered under `<gamedir>/tacz/`, ordered from lowest to highest override priority.
#[derive(Clone, Debug)]
pub struct DiscoveredPack {
    /// Normalized relative sort key used to order dirs, zips, and `custom/*` packs consistently.
    pub sort_key: String,
    pub kind: PackKind,
    pub meta: Option<PackMeta>,
    /// Active overlay directory names for the requested `mc_version`, in application order.
    pub overlays: Vec<String>,
}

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

/// Normalizes archive entry separators to `/` and trims any leading `./`.
pub fn normalize_zip_entry_name(raw: &str) -> String {
    let mut s = raw.replace('\\', "/");
    while let Some(rest) = s.strip_prefix("./") {
        s = rest.to_owned();
    }
    s
}

/// Detects an optional single top-level wrapper directory inside a `.zip` archive
/// (e.g. `MyPack-1.0/gunpack.meta.json` -> `"MyPack-1.0/"`).
pub fn detect_zip_prefix<R: Read + std::io::Seek>(archive: &mut ZipArchive<R>) -> String {
    let mut has_root_meta = false;
    let mut has_root_content = false;
    let mut wrapper_meta: BTreeSet<String> = BTreeSet::new();
    let mut top_dirs: BTreeSet<String> = BTreeSet::new();
    let mut has_root_file = false;

    for i in 0..archive.len() {
        let Ok(entry) = archive.by_index(i) else {
            continue;
        };
        if entry.is_dir() {
            continue;
        }
        let name = normalize_zip_entry_name(entry.name());
        if name == "gunpack.meta.json" {
            has_root_meta = true;
            break;
        }
        if name.starts_with("data/") || name.starts_with("assets/") {
            has_root_content = true;
        }
        if let Some((first, rest)) = name.split_once('/') {
            if first != "__MACOSX" {
                top_dirs.insert(first.to_owned());
                if rest == "gunpack.meta.json" {
                    wrapper_meta.insert(format!("{first}/"));
                }
            }
        } else {
            has_root_file = true;
        }
    }

    if has_root_meta || has_root_content {
        return String::new();
    }
    if wrapper_meta.len() == 1 {
        return wrapper_meta.into_iter().next().unwrap_or_default();
    }
    if !has_root_file && top_dirs.len() == 1 {
        if let Some(dir) = top_dirs.into_iter().next() {
            return format!("{dir}/");
        }
    }
    String::new()
}

fn read_zip_meta(path: &Path) -> Option<(String, PackMeta)> {
    let file = File::open(path).ok()?;
    let mut archive = ZipArchive::new(BufReader::new(file)).ok()?;
    let prefix = detect_zip_prefix(&mut archive);
    let meta_name = format!("{prefix}gunpack.meta.json");
    for i in 0..archive.len() {
        let Ok(mut entry) = archive.by_index(i) else {
            continue;
        };
        if entry.is_dir() {
            continue;
        }
        if normalize_zip_entry_name(entry.name()) == meta_name {
            let mut text = String::new();
            entry.read_to_string(&mut text).ok()?;
            let meta = PackMeta::parse(&text).ok()?;
            return Some((prefix, meta));
        }
    }
    None
}

fn has_raw_root_content(tacz_dir: &Path) -> bool {
    if tacz_dir.join("assets").is_dir() || tacz_dir.join("data").is_dir() {
        return true;
    }
    RAW_ASSET_SUBDIRS
        .iter()
        .any(|sub| tacz_dir.join(sub).is_dir())
}

fn push_discovered_dir(
    path: &Path,
    sort_key: String,
    mc_version: &Version,
    out: &mut Vec<DiscoveredPack>,
) {
    let meta_path = path.join("gunpack.meta.json");
    if !meta_path.is_file() {
        return;
    }
    let meta = match fs::read_to_string(&meta_path).and_then(|s| {
        PackMeta::parse(&s).map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))
    }) {
        Ok(m) => m,
        Err(e) => {
            log::warn!(
                "[tacz] skipping gunpack dir '{}' with invalid meta: {e}",
                path.display()
            );
            return;
        }
    };
    match meta.supports_minecraft(mc_version) {
        Ok(true) => {}
        Ok(false) => {
            log::info!(
                "[tacz] skipping incompatible gunpack dir '{}' for MC {mc_version}",
                path.display()
            );
            return;
        }
        Err(e) => {
            log::warn!(
                "[tacz] skipping gunpack dir '{}' due to version error: {e}",
                path.display()
            );
            return;
        }
    }
    let overlays = meta
        .active_overlays(mc_version)
        .map(|list| list.into_iter().map(str::to_owned).collect())
        .unwrap_or_default();
    out.push(DiscoveredPack {
        sort_key,
        kind: PackKind::Dir(path.to_path_buf()),
        meta: Some(meta),
        overlays,
    });
}

fn push_discovered_zip(
    path: &Path,
    sort_key: String,
    mc_version: &Version,
    out: &mut Vec<DiscoveredPack>,
) {
    let Some((prefix, meta)) = read_zip_meta(path) else {
        log::warn!(
            "[tacz] skipping broken or non-gunpack zip '{}'",
            path.display()
        );
        return;
    };
    match meta.supports_minecraft(mc_version) {
        Ok(true) => {}
        Ok(false) => {
            log::info!(
                "[tacz] skipping incompatible gunpack zip '{}' for MC {mc_version}",
                path.display()
            );
            return;
        }
        Err(e) => {
            log::warn!(
                "[tacz] skipping gunpack zip '{}' due to version error: {e}",
                path.display()
            );
            return;
        }
    }
    let overlays = meta
        .active_overlays(mc_version)
        .map(|list| list.into_iter().map(str::to_owned).collect())
        .unwrap_or_default();
    out.push(DiscoveredPack {
        sort_key,
        kind: PackKind::Zip {
            path: path.to_path_buf(),
            prefix,
        },
        meta: Some(meta),
        overlays,
    });
}

/// Discovers all compatible gunpack sources under `tacz_dir` in deterministic override order
/// (lowest priority first: optional raw root files, then unpacked dirs and `.zip` archives from
/// both `tacz/` and `tacz/custom/` sorted uniformly by relative name).
pub fn discover_packs(tacz_dir: &Path, mc_version: &Version) -> Vec<DiscoveredPack> {
    let mut packs = Vec::new();
    if !tacz_dir.is_dir() {
        return packs;
    }

    if has_raw_root_content(tacz_dir) {
        packs.push(DiscoveredPack {
            sort_key: String::new(),
            kind: PackKind::RawRoot(tacz_dir.to_path_buf()),
            meta: None,
            overlays: Vec::new(),
        });
    }

    let mut named: Vec<DiscoveredPack> = Vec::new();
    for (subdir, prefix) in [(tacz_dir.to_path_buf(), ""), (tacz_dir.join("custom"), "custom/")] {
        let Ok(entries) = fs::read_dir(&subdir) else {
            continue;
        };
        let mut entries: Vec<_> = entries.filter_map(|e| e.ok()).collect();
        entries.sort_by_key(|e| e.file_name());
        for entry in entries {
            let path = entry.path();
            let Ok(meta) = fs::symlink_metadata(&path) else {
                continue;
            };
            if meta.file_type().is_symlink() {
                log::warn!("[tacz] skipping symlinked gunpack entry '{}'", path.display());
                continue;
            }
            let file_name = entry.file_name().to_string_lossy().to_lowercase();
            let sort_key = format!("{prefix}{file_name}");
            if meta.file_type().is_dir() {
                if path.join("gunpack.meta.json").is_file() {
                    push_discovered_dir(&path, sort_key, mc_version, &mut named);
                }
            } else if meta.file_type().is_file()
                && path
                    .extension()
                    .and_then(|e| e.to_str())
                    .is_some_and(|e| e.eq_ignore_ascii_case("zip"))
            {
                push_discovered_zip(&path, sort_key, mc_version, &mut named);
            }
        }
    }
    named.sort_by(|a, b| a.sort_key.cmp(&b.sort_key));
    packs.extend(named);
    packs
}

/// Fast metadata-only FNV-1a fingerprint of `tacz_dir` (names, sizes, and mtimes of packs and
/// top-level entries) used to detect pack additions/removals/updates without reading pack payloads.
pub fn dir_fingerprint(tacz_dir: &Path) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    let feed_bytes = |h: &mut u64, bytes: &[u8]| {
        for &b in bytes {
            *h ^= u64::from(b);
            *h = h.wrapping_mul(0x0000_0100_0000_01b3);
        }
    };
    let feed_meta = |h: &mut u64, path: &Path| {
        if let Ok(m) = fs::symlink_metadata(path) {
            feed_bytes(h, &m.len().to_le_bytes());
            if let Ok(t) = m.modified()
                && let Ok(d) = t.duration_since(std::time::UNIX_EPOCH)
            {
                feed_bytes(h, &d.as_nanos().to_le_bytes());
            }
        }
    };
    if !tacz_dir.is_dir() {
        return hash;
    }
    for root in [tacz_dir.to_path_buf(), tacz_dir.join("custom")] {
        let Ok(entries) = fs::read_dir(&root) else {
            continue;
        };
        let mut entries: Vec<_> = entries.filter_map(|e| e.ok()).collect();
        entries.sort_by_key(|e| e.file_name());
        for entry in entries {
            let path = entry.path();
            feed_bytes(&mut hash, entry.file_name().to_string_lossy().as_bytes());
            feed_bytes(&mut hash, b"\0");
            feed_meta(&mut hash, &path);
            let meta_file = path.join("gunpack.meta.json");
            if meta_file.is_file() {
                feed_meta(&mut hash, &meta_file);
            }
        }
    }
    hash
}

/// Returns all unpacked gunpack directories under `tacz_dir` (direct children and
/// `custom/<pack>/`), sorted and excluding symlinks.
pub fn discover_pack_dirs(tacz_dir: &Path) -> Vec<PathBuf> {
    let Ok(ver) = Version::parse(DEFAULT_MC_VERSION) else {
        return Vec::new();
    };
    discover_packs(tacz_dir, &ver)
        .into_iter()
        .filter_map(|p| match p.kind {
            PackKind::Dir(dir) => Some(dir),
            _ => None,
        })
        .collect()
}

/// Returns all valid `.zip` gunpack files under `tacz_dir` or `tacz_dir/custom`, sorted.
pub fn discover_pack_zips(tacz_dir: &Path) -> Vec<PathBuf> {
    let Ok(ver) = Version::parse(DEFAULT_MC_VERSION) else {
        return Vec::new();
    };
    discover_packs(tacz_dir, &ver)
        .into_iter()
        .filter_map(|p| match p.kind {
            PackKind::Zip { path, .. } => Some(path),
            _ => None,
        })
        .collect()
}

/// Reads a relative pack resource (e.g. `assets/tacz/models/...` or `data/tacz/...`) across all
/// discovered packs using [`DEFAULT_MC_VERSION`], returning the highest-priority match (including
/// active overlays).
pub fn read_pack_resource(tacz_dir: &Path, rel: &str) -> Option<Vec<u8>> {
    let ver = Version::parse(DEFAULT_MC_VERSION).ok()?;
    read_pack_resource_for_version(tacz_dir, rel, &ver)
}

/// Reads a relative pack resource honoring `mc_version` compatibility, overlays, and override order.
pub fn read_pack_resource_for_version(
    tacz_dir: &Path,
    rel: &str,
    mc_version: &Version,
) -> Option<Vec<u8>> {
    let rel_norm = normalize_zip_entry_name(rel);
    if validate_safe_relative_path(&rel_norm).is_err() {
        return None;
    }
    let packs = discover_packs(tacz_dir, mc_version);
    for pack in packs.into_iter().rev() {
        match pack.kind {
            PackKind::Dir(dir) => {
                for overlay in pack.overlays.iter().rev() {
                    if let Ok(safe) = resolve_safe_path(&dir, &format!("{overlay}/{rel_norm}"))
                        && let Ok(bytes) = fs::read(safe)
                    {
                        return Some(bytes);
                    }
                }
                if let Ok(safe) = resolve_safe_path(&dir, &rel_norm)
                    && let Ok(bytes) = fs::read(safe)
                {
                    return Some(bytes);
                }
            }
            PackKind::Zip { path, prefix } => {
                let Ok(file) = File::open(&path) else {
                    continue;
                };
                let Ok(mut archive) = ZipArchive::new(BufReader::new(file)) else {
                    continue;
                };
                let mut candidates: Vec<String> = pack
                    .overlays
                    .iter()
                    .rev()
                    .map(|ov| format!("{prefix}{ov}/{rel_norm}"))
                    .collect();
                candidates.push(format!("{prefix}{rel_norm}"));
                let mut hits: BTreeMap<String, Vec<u8>> = BTreeMap::new();
                for i in 0..archive.len() {
                    let Ok(mut entry) = archive.by_index(i) else {
                        continue;
                    };
                    if entry.is_dir() {
                        continue;
                    }
                    let name = normalize_zip_entry_name(entry.name());
                    if candidates.iter().any(|c| c == &name) {
                        let mut buf = Vec::new();
                        if entry.read_to_end(&mut buf).is_ok() {
                            hits.insert(name, buf);
                        }
                    }
                }
                for cand in candidates {
                    if let Some(bytes) = hits.remove(&cand) {
                        return Some(bytes);
                    }
                }
            }
            PackKind::RawRoot(root) => {
                if let Ok(safe) = resolve_safe_path(&root, &rel_norm)
                    && let Ok(bytes) = fs::read(safe)
                {
                    return Some(bytes);
                }
                if let Some(after_tacz) = rel_norm.strip_prefix("assets/tacz/")
                    && let Ok(safe) = resolve_safe_path(&root, after_tacz)
                    && let Ok(bytes) = fs::read(safe)
                {
                    return Some(bytes);
                }
            }
        }
    }
    None
}

impl GunPackLoader {
    /// Scans a `<gamedir>/tacz/` directory, loading raw root data, unpacked subdirectories
    /// (including `custom/<pack>/`), and `.zip` archives compatible with `mc_version` in
    /// deterministic alphabetical override order.
    pub fn load_all_from_dir(
        tacz_dir: &Path,
        mc_version: &Version,
    ) -> Result<LoadedGunPack, GunPackError> {
        let mut combined = LoadedGunPack::default();
        if !tacz_dir.exists() {
            return Ok(combined);
        }

        for pack in discover_packs(tacz_dir, mc_version) {
            match pack.kind {
                PackKind::RawRoot(root) => {
                    let mut virtual_files: BTreeMap<String, Vec<u8>> = BTreeMap::new();
                    if root.join("data").is_dir() {
                        let _ = collect_dir_data_files(&root, "data", "", &mut virtual_files);
                    }
                    if !virtual_files.is_empty() {
                        parse_virtual_data_layer(&virtual_files, &mut combined)?;
                    }
                }
                PackKind::Dir(path) => {
                    if let Err(e) = Self::load_pack_dir_into(&path, mc_version, &mut combined) {
                        log::warn!("[tacz] skipping broken gunpack dir '{}': {e}", path.display());
                    }
                }
                PackKind::Zip { path, prefix } => {
                    if let Err(e) =
                        Self::load_pack_zip_with_prefix_into(&path, &prefix, mc_version, &mut combined)
                    {
                        log::warn!("[tacz] skipping broken gunpack zip '{}': {e}", path.display());
                    }
                }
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
            ZipArchive::new(BufReader::new(file)).map_err(|e| GunPackError::ZipError(e.to_string()))?;
        let prefix = detect_zip_prefix(&mut archive);
        drop(archive);
        Self::load_pack_zip_with_prefix_into(zip_path, &prefix, mc_version, out)
    }

    fn load_pack_zip_with_prefix_into(
        zip_path: &Path,
        prefix: &str,
        mc_version: &Version,
        out: &mut LoadedGunPack,
    ) -> Result<(), GunPackError> {
        let file = File::open(zip_path)?;
        let mut archive =
            ZipArchive::new(BufReader::new(file)).map_err(|e| GunPackError::ZipError(e.to_string()))?;

        let mut raw_entries: BTreeMap<String, Vec<u8>> = BTreeMap::new();
        for i in 0..archive.len() {
            let mut entry = archive
                .by_index(i)
                .map_err(|e| GunPackError::ZipError(e.to_string()))?;
            if entry.is_dir() {
                continue;
            }
            let normalized = normalize_zip_entry_name(entry.name());
            let Some(name) = normalized.strip_prefix(prefix) else {
                continue;
            };
            if validate_safe_relative_path(name).is_err() {
                log::warn!(
                    "[tacz] skipping unsafe entry '{normalized}' in '{}'",
                    zip_path.display()
                );
                continue;
            }
            let is_relevant = name == "gunpack.meta.json"
                || name.starts_with("data/")
                || name.contains("/data/");
            if !is_relevant {
                continue;
            }
            let mut buf = Vec::with_capacity(entry.size() as usize);
            entry.read_to_end(&mut buf)?;
            raw_entries.insert(name.to_owned(), buf);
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
            let (Some(id), Some(parsed)) = (
                ResourceId::new(ns, sub).ok(),
                try_parse_utf8_jsonc::<GunIndex>(bytes, rel),
            ) else {
                continue;
            };
            out.guns_index.insert(id, parsed);
        } else if let Some(sub) = rest.strip_prefix("data/guns/").and_then(|s| s.strip_suffix(".json")) {
            let (Some(id), Some(parsed)) = (
                ResourceId::new(ns, sub).ok(),
                try_parse_utf8_jsonc::<GunData>(bytes, rel),
            ) else {
                continue;
            };
            out.guns_data.insert(id, parsed);
        } else if let Some(sub) = rest.strip_prefix("index/ammo/").and_then(|s| s.strip_suffix(".json")) {
            let (Some(id), Some(parsed)) = (
                ResourceId::new(ns, sub).ok(),
                try_parse_utf8_jsonc::<AmmoIndex>(bytes, rel),
            ) else {
                continue;
            };
            out.ammo_index.insert(id, parsed);
        } else if let Some(sub) = rest
            .strip_prefix("index/attachments/")
            .and_then(|s| s.strip_suffix(".json"))
        {
            let (Some(id), Some(parsed)) = (
                ResourceId::new(ns, sub).ok(),
                try_parse_utf8_jsonc::<AttachmentIndex>(bytes, rel),
            ) else {
                continue;
            };
            out.attachments_index.insert(id, parsed);
        } else if let Some(sub) = rest
            .strip_prefix("data/attachments/")
            .and_then(|s| s.strip_suffix(".json"))
        {
            let (Some(id), Some(parsed)) = (
                ResourceId::new(ns, sub).ok(),
                try_parse_utf8_jsonc::<AttachmentData>(bytes, rel),
            ) else {
                continue;
            };
            out.attachments_data.insert(id, parsed);
        } else if let Some(sub) = rest
            .strip_prefix("index/blocks/")
            .and_then(|s| s.strip_suffix(".json"))
        {
            let (Some(id), Some(parsed)) = (
                ResourceId::new(ns, sub).ok(),
                try_parse_utf8_jsonc::<BlockIndex>(bytes, rel),
            ) else {
                continue;
            };
            out.blocks_index.insert(id, parsed);
        } else if let Some(sub) = rest
            .strip_prefix("data/blocks/")
            .and_then(|s| s.strip_suffix(".json"))
        {
            let (Some(id), Some(parsed)) = (
                ResourceId::new(ns, sub).ok(),
                try_parse_utf8_jsonc::<BlockData>(bytes, rel),
            ) else {
                continue;
            };
            out.blocks_data.insert(id, parsed);
        } else if let Some(sub) = rest
            .strip_prefix("tacz_tags/attachments/")
            .and_then(|s| s.strip_suffix(".json"))
        {
            let (Some(id), Some(entries)) = (
                ResourceId::new(ns, sub).ok(),
                try_parse_utf8_jsonc::<Vec<String>>(bytes, rel),
            ) else {
                continue;
            };
            out.allow_attachment_tags.merge_tag(id, entries);
        } else if let Some(sub) = rest
            .strip_prefix("recipe_filters/")
            .and_then(|s| s.strip_suffix(".json"))
        {
            let (Some(id), Some(filter)) = (
                ResourceId::new(ns, sub).ok(),
                try_parse_utf8_jsonc::<RecipeFilter>(bytes, rel),
            ) else {
                continue;
            };
            out.recipe_filters.insert(id, filter);
        } else if let Some(sub) = rest.strip_prefix("recipe/").and_then(|s| s.strip_suffix(".json")) {
            let (Some(id), Some(recipe)) = (
                ResourceId::new(ns, sub).ok(),
                try_parse_utf8_jsonc::<GunSmithTableRecipe>(bytes, rel),
            ) else {
                continue;
            };
            if recipe.recipe_type.to_string() == GUN_SMITH_TABLE_RECIPE_TYPE {
                out.recipes.insert(id, recipe);
            }
        } else if !namespaces_with_v121_recipe.contains(ns)
            && let Some(sub) = rest
                .strip_prefix("recipes/")
                .and_then(|s| s.strip_suffix(".json"))
        {
            let (Some(id), Some(recipe)) = (
                ResourceId::new(ns, sub).ok(),
                try_parse_utf8_jsonc::<GunSmithTableRecipe>(bytes, rel),
            ) else {
                continue;
            };
            if recipe.recipe_type.to_string() == GUN_SMITH_TABLE_RECIPE_TYPE {
                out.recipes.insert(id, recipe);
            }
        } else if let Some(sub) = rest.strip_prefix("scripts/").and_then(|s| s.strip_suffix(".lua")) {
            let Ok(id) = ResourceId::new(ns, sub) else {
                log::warn!("[tacz] skipping invalid script id '{rel}'");
                continue;
            };
            let Ok(script) = std::str::from_utf8(bytes) else {
                log::warn!("[tacz] skipping non-UTF8 script '{rel}'");
                continue;
            };
            out.scripts.insert(id, script.to_owned());
        }
    }

    Ok(())
}

fn try_parse_utf8_jsonc<T: serde::de::DeserializeOwned>(
    bytes: &[u8],
    rel_path: &str,
) -> Option<T> {
    let text = match std::str::from_utf8(bytes) {
        Ok(s) => s,
        Err(e) => {
            log::warn!("[tacz] skipping non-UTF8 gunpack file '{rel_path}': {e}");
            return None;
        }
    };
    match from_jsonc_str(text) {
        Ok(val) => Some(val),
        Err(e) => {
            log::warn!("[tacz] skipping malformed gunpack file '{rel_path}': {e}");
            None
        }
    }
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
        let Some(ref_dir) = crate::gunpack::installer::ref_tacz_dir() else {
            return;
        };
        let default_pack = ref_dir.join("tacz_default_gun");
        if !default_pack.is_dir() {
            return;
        }

        let v121 = Version::parse("1.21.1").unwrap();
        let loaded = GunPackLoader::load_pack_dir(&default_pack, &v121).unwrap();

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

    #[test]
    fn skips_broken_json_and_applies_zip_over_dir_override() {
        let root = std::env::temp_dir().join(format!("tacz_multi_pack_{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let dir_pack = root.join("01_base");
        fs::create_dir_all(dir_pack.join("data/demo/index/ammo")).unwrap();
        fs::write(
            dir_pack.join("gunpack.meta.json"),
            r#"{ "namespace": "demo", "dependencies": { "minecraft": "[1.21.1]" } }"#,
        )
        .unwrap();
        fs::write(
            dir_pack.join("data/demo/index/ammo/9mm.json"),
            r#"{ "name": "demo.ammo.9mm", "display": "demo:9mm_display", "stack_size": 24 }"#,
        )
        .unwrap();
        // Broken JSON must be logged and skipped without failing the pack.
        fs::write(dir_pack.join("data/demo/index/ammo/broken.json"), b"{ invalid json").unwrap();

        // Alphabetically later `.zip` overrides `demo:9mm`.
        let zip_path = root.join("02_override.zip");
        let file = File::create(&zip_path).unwrap();
        let mut zip = zip::ZipWriter::new(file);
        let opts = SimpleFileOptions::default();
        zip.start_file("gunpack.meta.json", opts).unwrap();
        zip.write_all(br#"{ "namespace": "demo", "dependencies": { "minecraft": "[1.21.1]" } }"#)
            .unwrap();
        zip.start_file("data/demo/index/ammo/9mm.json", opts).unwrap();
        zip.write_all(
            br#"{ "name": "demo.ammo.9mm", "display": "demo:9mm_display", "stack_size": 64 }"#,
        )
        .unwrap();
        zip.finish().unwrap();

        // Corrupt zip file must be skipped cleanly without failing `load_all_from_dir`.
        fs::write(root.join("03_corrupt.zip"), b"not a zip").unwrap();

        let v121 = Version::parse("1.21.1").unwrap();
        let loaded = GunPackLoader::load_all_from_dir(&root, &v121).unwrap();
        assert_eq!(loaded.packs.len(), 2);
        assert_eq!(loaded.ammo_index.len(), 1);
        assert_eq!(
            loaded.ammo_index[&ResourceId::parse("demo:9mm").unwrap()].stack_size,
            64
        );
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn supports_wrapped_backslash_zip_raw_root_and_overlay_resource_priority() {
        let root = std::env::temp_dir().join(format!("tacz_unified_pack_{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);

        // Raw root fallback (lowest priority).
        fs::create_dir_all(root.join("data/demo/index/ammo")).unwrap();
        fs::write(
            root.join("data/demo/index/ammo/raw.json"),
            r#"{ "name": "demo.ammo.raw", "display": "demo:raw_display", "stack_size": 12 }"#,
        )
        .unwrap();

        // Alphabetically earlier wrapped zip with Windows backslashes + compat_1_21_1 overlay.
        let zip_path = root.join("01_wrapped.zip");
        let file = File::create(&zip_path).unwrap();
        let mut zip = zip::ZipWriter::new(file);
        let opts = SimpleFileOptions::default();
        zip.start_file("WrapperDir\\gunpack.meta.json", opts).unwrap();
        zip.write_all(
            br#"{
                "namespace": "demo",
                "dependencies": { "minecraft": "[1.21.1]" },
                "overlays": { "entries": [{ "directory": "compat_1_21_1", "minecraft": "[1.21.1]" }] }
            }"#,
        )
        .unwrap();
        zip.start_file("WrapperDir\\data\\demo\\index\\ammo\\shared.json", opts)
            .unwrap();
        zip.write_all(
            br#"{ "name": "demo.ammo.shared", "display": "demo:shared_display", "stack_size": 20 }"#,
        )
        .unwrap();
        zip.start_file("WrapperDir\\compat_1_21_1\\data\\demo\\data\\blocks\\bench.json", opts)
            .unwrap();
        zip.write_all(br#"{"from":"zip_overlay"}"#).unwrap();
        zip.start_file("WrapperDir\\data\\demo\\data\\blocks\\bench.json", opts)
            .unwrap();
        zip.write_all(br#"{"from":"zip_base"}"#).unwrap();
        zip.finish().unwrap();

        // Alphabetically later unpacked dir overrides the zip's `shared` ammo.
        let dir_pack = root.join("02_dir_override");
        fs::create_dir_all(dir_pack.join("data/demo/index/ammo")).unwrap();
        fs::write(
            dir_pack.join("gunpack.meta.json"),
            r#"{ "namespace": "demo", "dependencies": { "minecraft": "[1.21.1]" } }"#,
        )
        .unwrap();
        fs::write(
            dir_pack.join("data/demo/index/ammo/shared.json"),
            r#"{ "name": "demo.ammo.shared", "display": "demo:shared_display", "stack_size": 48 }"#,
        )
        .unwrap();

        let v121 = Version::parse("1.21.1").unwrap();
        let loaded = GunPackLoader::load_all_from_dir(&root, &v121).unwrap();
        assert_eq!(loaded.ammo_index.len(), 2);
        assert_eq!(
            loaded.ammo_index[&ResourceId::parse("demo:raw").unwrap()].stack_size,
            12
        );
        assert_eq!(
            loaded.ammo_index[&ResourceId::parse("demo:shared").unwrap()].stack_size,
            48
        );

        let bench_bytes =
            read_pack_resource_for_version(&root, "data/demo/data/blocks/bench.json", &v121)
                .expect("overlay resource must resolve");
        assert_eq!(std::str::from_utf8(&bench_bytes).unwrap(), r#"{"from":"zip_overlay"}"#);

        let _ = fs::remove_dir_all(&root);
    }
}
