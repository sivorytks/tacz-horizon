//! Parser for `gunpack.meta.json`, overlay directory validation, Maven `VersionRange`,
//! and path-traversal / symlink protection.

use std::cmp::Ordering;
use std::collections::BTreeMap;
use std::fmt;
use std::fs;
use std::path::{Component, Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::jsonc::from_jsonc_str;
use super::{GunPackError, is_valid_namespace};

/// Root manifest structure of `gunpack.meta.json`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PackMeta {
    pub namespace: String,
    #[serde(default)]
    pub dependencies: BTreeMap<String, String>,
    #[serde(default)]
    pub overlays: Option<OverlaysSection>,
}

/// Optional `overlays` block in `gunpack.meta.json`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct OverlaysSection {
    #[serde(default)]
    pub entries: Vec<OverlayEntry>,
}

/// Single overlay entry matching a Minecraft version range.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct OverlayEntry {
    pub directory: String,
    #[serde(default)]
    pub minecraft: Option<String>,
}

impl PackMeta {
    /// Parses `gunpack.meta.json` (JSONC) and validates its namespace and overlay directories.
    pub fn parse(jsonc: &str) -> Result<Self, GunPackError> {
        let meta: PackMeta = from_jsonc_str(jsonc)?;
        meta.validate()?;
        Ok(meta)
    }

    /// Validates `namespace`, dependency ranges, and all overlay directory names/ranges.
    pub fn validate(&self) -> Result<(), GunPackError> {
        if !is_valid_namespace(&self.namespace) {
            return Err(GunPackError::InvalidMeta(format!(
                "invalid pack namespace '{}'",
                self.namespace
            )));
        }

        for (dep, range) in &self.dependencies {
            VersionRange::parse(range).map_err(|e| {
                GunPackError::InvalidMeta(format!("invalid dependency '{dep}' range '{range}': {e}"))
            })?;
        }

        if let Some(overlays) = &self.overlays {
            for entry in &overlays.entries {
                validate_overlay_directory(&entry.directory)?;
                if let Some(mc_range) = &entry.minecraft {
                    VersionRange::parse(mc_range).map_err(|e| {
                        GunPackError::InvalidMeta(format!(
                            "invalid overlay '{}' minecraft range '{mc_range}': {e}",
                            entry.directory
                        ))
                    })?;
                }
            }
        }

        Ok(())
    }

    /// Returns whether this pack's `dependencies.minecraft` (if declared) matches `mc_version`.
    pub fn supports_minecraft(&self, mc_version: &Version) -> Result<bool, GunPackError> {
        match self.dependencies.get("minecraft") {
            Some(spec) => Ok(VersionRange::parse(spec)?.matches(mc_version)),
            None => Ok(true),
        }
    }

    /// Returns the ordered list of overlay directory names active for `mc_version`.
    pub fn active_overlays(&self, mc_version: &Version) -> Result<Vec<&str>, GunPackError> {
        let mut active = Vec::new();
        if let Some(overlays) = &self.overlays {
            for entry in &overlays.entries {
                validate_overlay_directory(&entry.directory)?;
                let matches = match &entry.minecraft {
                    Some(spec) => VersionRange::parse(spec)?.matches(mc_version),
                    None => true,
                };
                if matches {
                    active.push(entry.directory.as_str());
                }
            }
        }
        Ok(active)
    }
}

/// Validates an overlay directory name according to TaCZ's `GunPackOverlayResolver`:
/// must match `[a-z0-9_-]+` and must not be `"assets"` or `"data"`.
pub fn validate_overlay_directory(dir: &str) -> Result<(), GunPackError> {
    if dir.is_empty() {
        return Err(GunPackError::PathTraversal(
            "overlay directory name must not be empty".to_owned(),
        ));
    }
    if dir.contains("..") || dir.contains('/') || dir.contains('\\') {
        return Err(GunPackError::PathTraversal(format!(
            "overlay directory '{dir}' contains path traversal or separators"
        )));
    }
    if dir == "assets" || dir == "data" {
        return Err(GunPackError::InvalidMeta(format!(
            "overlay directory '{dir}' is reserved"
        )));
    }
    if !dir
        .bytes()
        .all(|b| matches!(b, b'a'..=b'z' | b'0'..=b'9' | b'_' | b'-'))
    {
        return Err(GunPackError::InvalidMeta(format!(
            "overlay directory '{dir}' must match [a-z0-9_-]+"
        )));
    }
    Ok(())
}

/// Validates a relative path string from a zip archive or gunpack directory,
/// rejecting `..`, absolute paths, backslashes, and NUL bytes.
pub fn validate_safe_relative_path(rel: &str) -> Result<PathBuf, GunPackError> {
    if rel.is_empty() || rel.contains('\0') || rel.contains('\\') {
        return Err(GunPackError::PathTraversal(format!(
            "illegal relative path '{rel}'"
        )));
    }

    let mut clean = PathBuf::new();
    for comp in Path::new(rel).components() {
        match comp {
            Component::Normal(seg) => {
                if seg == ".." || seg == "." {
                    return Err(GunPackError::PathTraversal(format!(
                        "traversal segment in '{rel}'"
                    )));
                }
                clean.push(seg);
            }
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                return Err(GunPackError::PathTraversal(format!(
                    "disallowed path component in '{rel}'"
                )));
            }
        }
    }

    if clean.as_os_str().is_empty() {
        return Err(GunPackError::PathTraversal(format!(
            "empty normalized path from '{rel}'"
        )));
    }
    Ok(clean)
}

/// Safely joins `rel` under `root`, rejecting traversal components and any symlink
/// along the resolved path inside `root`.
pub fn resolve_safe_path(root: &Path, rel: &str) -> Result<PathBuf, GunPackError> {
    let clean_rel = validate_safe_relative_path(rel)?;
    let mut current = root.to_path_buf();

    for comp in clean_rel.components() {
        current.push(comp.as_os_str());
        if let Ok(meta) = fs::symlink_metadata(&current)
            && meta.file_type().is_symlink()
        {
            return Err(GunPackError::PathTraversal(format!(
                "symlink rejected at '{}'",
                current.display()
            )));
        }
    }

    Ok(current)
}

/// Comparable dotted version (e.g., `1.20.1`, `1.21.1`, `26.3`, `1.2.0-hotfix2`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Version {
    pub segments: Vec<u32>,
    pub qualifier: Option<String>,
}

impl Version {
    /// Parses a version string such as `"1.21.1"` or `"1.2.0-hotfix2"`.
    pub fn parse(input: &str) -> Result<Self, GunPackError> {
        let trimmed = input.trim();
        if trimmed.is_empty() {
            return Err(GunPackError::InvalidVersion("empty version".to_owned()));
        }
        let (core, qualifier) = match trimmed.split_once('-') {
            Some((c, q)) if !q.is_empty() => (c, Some(q.to_owned())),
            Some(_) => {
                return Err(GunPackError::InvalidVersion(format!(
                    "empty qualifier in '{trimmed}'"
                )));
            }
            None => (trimmed, None),
        };

        let mut segments = Vec::new();
        for part in core.split('.') {
            let num = part.parse::<u32>().map_err(|_| {
                GunPackError::InvalidVersion(format!("non-numeric segment '{part}' in '{trimmed}'"))
            })?;
            segments.push(num);
        }
        if segments.is_empty() {
            return Err(GunPackError::InvalidVersion(format!(
                "no version segments in '{trimmed}'"
            )));
        }
        Ok(Self {
            segments,
            qualifier,
        })
    }
}

impl Ord for Version {
    fn cmp(&self, other: &Self) -> Ordering {
        let max_len = self.segments.len().max(other.segments.len());
        for i in 0..max_len {
            let a = self.segments.get(i).copied().unwrap_or(0);
            let b = other.segments.get(i).copied().unwrap_or(0);
            match a.cmp(&b) {
                Ordering::Equal => continue,
                non_eq => return non_eq,
            }
        }
        match (&self.qualifier, &other.qualifier) {
            (None, None) => Ordering::Equal,
            (Some(_), None) => Ordering::Less,
            (None, Some(_)) => Ordering::Greater,
            (Some(a), Some(b)) => a.cmp(b),
        }
    }
}

impl PartialOrd for Version {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl fmt::Display for Version {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (i, seg) in self.segments.iter().enumerate() {
            if i > 0 {
                f.write_str(".")?;
            }
            write!(f, "{seg}")?;
        }
        if let Some(q) = &self.qualifier {
            write!(f, "-{q}")?;
        }
        Ok(())
    }
}

/// Single bound of a Maven version interval.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum VersionBound {
    Unbounded,
    Inclusive(Version),
    Exclusive(Version),
}

/// Single contiguous interval in a Maven version range.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VersionRestriction {
    pub lower: VersionBound,
    pub upper: VersionBound,
}

impl VersionRestriction {
    pub fn matches(&self, version: &Version) -> bool {
        let lower_ok = match &self.lower {
            VersionBound::Unbounded => true,
            VersionBound::Inclusive(v) => version >= v,
            VersionBound::Exclusive(v) => version > v,
        };
        let upper_ok = match &self.upper {
            VersionBound::Unbounded => true,
            VersionBound::Inclusive(v) => version <= v,
            VersionBound::Exclusive(v) => version < v,
        };
        lower_ok && upper_ok
    }
}

/// Maven `VersionRange` supporting union of bracketed intervals (e.g. `"[1.20.1],[1.21.1]"`,
/// `"[1.20.1,1.21.1)"`, `"[1.21.1,)"`) or a bare exact version (`"1.21.1"`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VersionRange {
    pub restrictions: Vec<VersionRestriction>,
}

impl VersionRange {
    /// Parses a Maven version range specification.
    pub fn parse(spec: &str) -> Result<Self, GunPackError> {
        let s = spec.trim();
        if s.is_empty() {
            return Err(GunPackError::InvalidVersion(
                "empty version range".to_owned(),
            ));
        }

        // Bare version without brackets (exact match).
        if !s.starts_with('[') && !s.starts_with('(') {
            let v = Version::parse(s)?;
            return Ok(Self {
                restrictions: vec![VersionRestriction {
                    lower: VersionBound::Inclusive(v.clone()),
                    upper: VersionBound::Inclusive(v),
                }],
            });
        }

        let mut restrictions = Vec::new();
        let mut rest = s;

        while !rest.is_empty() {
            rest = rest.trim_start();
            let open = rest.chars().next().ok_or_else(|| {
                GunPackError::InvalidVersion(format!("unexpected end in range '{spec}'"))
            })?;
            let lower_inclusive = match open {
                '[' => true,
                '(' => false,
                _ => {
                    return Err(GunPackError::InvalidVersion(format!(
                        "expected '[' or '(' in range '{spec}'"
                    )));
                }
            };
            rest = &rest[1..];

            let close_idx = rest.find([']', ')']).ok_or_else(|| {
                GunPackError::InvalidVersion(format!("unclosed interval in range '{spec}'"))
            })?;
            let Some(close_ch) = rest[close_idx..].chars().next() else {
                return Err(GunPackError::InvalidVersion(format!(
                    "unclosed interval in range '{spec}'"
                )));
            };
            let upper_inclusive = close_ch == ']';
            let inner = &rest[..close_idx];
            rest = &rest[close_idx + 1..];

            let restriction = match inner.split_once(',') {
                None => {
                    if !lower_inclusive || !upper_inclusive {
                        return Err(GunPackError::InvalidVersion(format!(
                            "single-version interval must use '[v]' in '{spec}'"
                        )));
                    }
                    let v = Version::parse(inner)?;
                    VersionRestriction {
                        lower: VersionBound::Inclusive(v.clone()),
                        upper: VersionBound::Inclusive(v),
                    }
                }
                Some((low_str, high_str)) => {
                    let low_trim = low_str.trim();
                    let high_trim = high_str.trim();
                    let lower = if low_trim.is_empty() {
                        VersionBound::Unbounded
                    } else if lower_inclusive {
                        VersionBound::Inclusive(Version::parse(low_trim)?)
                    } else {
                        VersionBound::Exclusive(Version::parse(low_trim)?)
                    };
                    let upper = if high_trim.is_empty() {
                        VersionBound::Unbounded
                    } else if upper_inclusive {
                        VersionBound::Inclusive(Version::parse(high_trim)?)
                    } else {
                        VersionBound::Exclusive(Version::parse(high_trim)?)
                    };
                    VersionRestriction { lower, upper }
                }
            };
            restrictions.push(restriction);

            rest = rest.trim_start();
            if !rest.is_empty() {
                if let Some(after_comma) = rest.strip_prefix(',') {
                    rest = after_comma.trim_start();
                    if rest.is_empty() {
                        return Err(GunPackError::InvalidVersion(format!(
                            "trailing comma in range '{spec}'"
                        )));
                    }
                } else {
                    return Err(GunPackError::InvalidVersion(format!(
                        "expected ',' between intervals in '{spec}'"
                    )));
                }
            }
        }

        Ok(Self { restrictions })
    }

    /// Returns `true` if `version` satisfies at least one interval in the range.
    pub fn matches(&self, version: &Version) -> bool {
        self.restrictions.iter().any(|r| r.matches(version))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_tacz_default_gun_meta_and_resolves_compat_1_21_1() {
        let meta_json = r#"
        // Reference gunpack.meta.json from tacz_default_gun
        {
            "namespace": "tacz",
            "dependencies": {
                "minecraft": "[1.20.1],[1.21.1]"
            },
            "overlays": {
                "entries": [
                    {
                        "directory": "compat_1_21_1",
                        "minecraft": "[1.21.1]"
                    },
                ]
            }
        }
        "#;

        let meta = PackMeta::parse(meta_json).unwrap();
        assert_eq!(meta.namespace, "tacz");

        let v_1201 = Version::parse("1.20.1").unwrap();
        let v_1211 = Version::parse("1.21.1").unwrap();
        let v_1214 = Version::parse("1.21.4").unwrap();

        assert!(meta.supports_minecraft(&v_1201).unwrap());
        assert!(meta.supports_minecraft(&v_1211).unwrap());
        assert!(!meta.supports_minecraft(&v_1214).unwrap());

        assert!(meta.active_overlays(&v_1201).unwrap().is_empty());
        assert_eq!(meta.active_overlays(&v_1211).unwrap(), vec!["compat_1_21_1"]);
    }

    #[test]
    fn maven_version_ranges_match_correctly() {
        let half_open = VersionRange::parse("[1.20.1,1.21.1)").unwrap();
        assert!(half_open.matches(&Version::parse("1.20.1").unwrap()));
        assert!(half_open.matches(&Version::parse("1.20.6").unwrap()));
        assert!(!half_open.matches(&Version::parse("1.21.1").unwrap()));

        let open_upper = VersionRange::parse("[1.21.1,)").unwrap();
        assert!(!open_upper.matches(&Version::parse("1.20.1").unwrap()));
        assert!(open_upper.matches(&Version::parse("1.21.1").unwrap()));
        assert!(open_upper.matches(&Version::parse("26.3").unwrap()));

        let open_lower = VersionRange::parse("(,1.21.1]").unwrap();
        assert!(open_lower.matches(&Version::parse("1.20.1").unwrap()));
        assert!(open_lower.matches(&Version::parse("1.21.1").unwrap()));
        assert!(!open_lower.matches(&Version::parse("1.21.2").unwrap()));
    }

    #[test]
    fn rejects_path_traversal_and_reserved_overlay_dirs() {
        assert!(validate_overlay_directory("..").is_err());
        assert!(validate_overlay_directory("../compat").is_err());
        assert!(validate_overlay_directory("a/b").is_err());
        assert!(validate_overlay_directory(r"a\b").is_err());
        assert!(validate_overlay_directory("assets").is_err());
        assert!(validate_overlay_directory("data").is_err());
        assert!(validate_overlay_directory("Compat_1_21_1").is_err());
        assert!(validate_overlay_directory("compat_1_21_1").is_ok());

        assert!(validate_safe_relative_path("../secret.json").is_err());
        assert!(validate_safe_relative_path("data/../../secret.json").is_err());
        assert!(validate_safe_relative_path(r"data\tacz\ak47.json").is_err());
        assert!(validate_safe_relative_path("/etc/passwd").is_err());
        assert!(validate_safe_relative_path("data/tacz/index/guns/ak47.json").is_ok());
    }

    #[test]
    fn resolve_safe_path_rejects_traversal_and_symlinks() {
        let base = std::env::temp_dir().join(format!(
            "tacz_meta_test_{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&base);
        fs::create_dir_all(base.join("data")).unwrap();
        let target = base.join("data/real.json");
        fs::write(&target, "{}").unwrap();

        assert!(resolve_safe_path(&base, "data/real.json").is_ok());
        assert!(matches!(
            resolve_safe_path(&base, "data/../real.json"),
            Err(GunPackError::PathTraversal(_))
        ));

        let link = base.join("data/link.json");
        #[cfg(unix)]
        let symlink_created = std::os::unix::fs::symlink(&target, &link).is_ok();
        #[cfg(windows)]
        let symlink_created = std::os::windows::fs::symlink_file(&target, &link).is_ok();

        if symlink_created {
            assert!(matches!(
                resolve_safe_path(&base, "data/link.json"),
                Err(GunPackError::PathTraversal(_))
            ));
        }

        let _ = fs::remove_dir_all(&base);
    }
}
