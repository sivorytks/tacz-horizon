//! Gunpack loading, JSONC parsing, manifest/overlay resolution, and data schemas.

pub mod gun_data;
pub mod installer;
pub mod item_data;
pub mod lang;
pub mod jsonc;
pub mod loader;
pub mod lua_sandbox;
pub mod meta;
pub mod net_cache;
pub mod recipes;
pub mod store;
pub mod tags;

use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Deserializer, Serialize, Serializer, de};

/// Default namespace used when a bare resource path is parsed with `ResourceId::parse`.
pub const DEFAULT_NAMESPACE: &str = "minecraft";

/// Namespace of the TaCZ mod itself.
pub const TACZ_NAMESPACE: &str = "tacz";

/// Namespaced resource identifier (`namespace:path`), equivalent to Minecraft's `ResourceLocation`.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ResourceId {
    namespace: String,
    path: String,
}

impl ResourceId {
    /// Creates a new validated `ResourceId` from explicit `namespace` and `path`.
    pub fn new(
        namespace: impl Into<String>,
        path: impl Into<String>,
    ) -> Result<Self, GunPackError> {
        let namespace = namespace.into();
        let path = path.into();
        if !is_valid_namespace(&namespace) {
            return Err(GunPackError::InvalidResourceId(format!(
                "invalid namespace '{namespace}'"
            )));
        }
        if !is_valid_path(&path) {
            return Err(GunPackError::InvalidResourceId(format!(
                "invalid path '{path}'"
            )));
        }
        Ok(Self { namespace, path })
    }

    /// Parses `"namespace:path"` or a bare `"path"` using [`DEFAULT_NAMESPACE`].
    pub fn parse(input: &str) -> Result<Self, GunPackError> {
        Self::parse_with_default(input, DEFAULT_NAMESPACE)
    }

    /// Parses `"namespace:path"` or a bare `"path"` using `default_namespace`.
    pub fn parse_with_default(
        input: &str,
        default_namespace: &str,
    ) -> Result<Self, GunPackError> {
        let trimmed = input.trim();
        if trimmed.is_empty() {
            return Err(GunPackError::InvalidResourceId(
                "empty resource id".to_owned(),
            ));
        }
        let mut parts = trimmed.split(':');
        let first = parts.next().unwrap_or_default();
        match parts.next() {
            None => Self::new(default_namespace, first),
            Some(second) => {
                if parts.next().is_some() {
                    return Err(GunPackError::InvalidResourceId(format!(
                        "multiple ':' separators in '{trimmed}'"
                    )));
                }
                Self::new(first, second)
            }
        }
    }

    /// Returns the namespace component.
    #[inline]
    pub fn namespace(&self) -> &str {
        &self.namespace
    }

    /// Returns the path component.
    #[inline]
    pub fn path(&self) -> &str {
        &self.path
    }
}

/// Validates a Minecraft/TaCZ resource namespace (`[a-z0-9_.-]+`).
pub fn is_valid_namespace(ns: &str) -> bool {
    !ns.is_empty()
        && ns
            .bytes()
            .all(|b| matches!(b, b'a'..=b'z' | b'0'..=b'9' | b'_' | b'.' | b'-'))
}

/// Validates a Minecraft/TaCZ resource path (`[a-z0-9/._-]+`, no leading/trailing `/` or `//`).
pub fn is_valid_path(path: &str) -> bool {
    !path.is_empty()
        && !path.starts_with('/')
        && !path.ends_with('/')
        && !path.contains("//")
        && path
            .bytes()
            .all(|b| matches!(b, b'a'..=b'z' | b'0'..=b'9' | b'/' | b'_' | b'.' | b'-'))
}

impl fmt::Display for ResourceId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}:{}", self.namespace, self.path)
    }
}

impl FromStr for ResourceId {
    type Err = GunPackError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Self::parse(s)
    }
}

impl Serialize for ResourceId {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(self)
    }
}

impl<'de> Deserialize<'de> for ResourceId {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let raw = String::deserialize(deserializer)?;
        ResourceId::parse(&raw).map_err(de::Error::custom)
    }
}

/// Errors produced while parsing, validating, or loading gunpack data.
#[derive(Debug)]
pub enum GunPackError {
    InvalidResourceId(String),
    JsoncError(String),
    JsonError(serde_json::Error),
    InvalidMeta(String),
    InvalidVersion(String),
    PathTraversal(String),
    TagCycle(String),
    InvalidRegex(String),
    SyncLimitExceeded(String),
    LuaError(String),
    ZipError(String),
    Io(std::io::Error),
}

impl fmt::Display for GunPackError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidResourceId(msg) => write!(f, "invalid resource id: {msg}"),
            Self::JsoncError(msg) => write!(f, "JSONC syntax error: {msg}"),
            Self::JsonError(err) => write!(f, "JSON parse error: {err}"),
            Self::InvalidMeta(msg) => write!(f, "invalid gunpack metadata: {msg}"),
            Self::InvalidVersion(msg) => write!(f, "invalid version or range: {msg}"),
            Self::PathTraversal(msg) => write!(f, "unsafe path rejected: {msg}"),
            Self::TagCycle(msg) => write!(f, "attachment tag cycle detected: {msg}"),
            Self::InvalidRegex(msg) => write!(f, "invalid recipe filter regex: {msg}"),
            Self::SyncLimitExceeded(msg) => write!(f, "gunpack sync limit exceeded: {msg}"),
            Self::LuaError(msg) => write!(f, "Lua sandbox error: {msg}"),
            Self::ZipError(msg) => write!(f, "zip archive error: {msg}"),
            Self::Io(err) => write!(f, "I/O error: {err}"),
        }
    }
}

impl std::error::Error for GunPackError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::JsonError(err) => Some(err),
            Self::Io(err) => Some(err),
            _ => None,
        }
    }
}

impl From<serde_json::Error> for GunPackError {
    fn from(err: serde_json::Error) -> Self {
        Self::JsonError(err)
    }
}

impl From<std::io::Error> for GunPackError {
    fn from(err: std::io::Error) -> Self {
        Self::Io(err)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resource_id_parse_and_format() {
        let id = ResourceId::parse("tacz:ak47").unwrap();
        assert_eq!(id.namespace(), "tacz");
        assert_eq!(id.path(), "ak47");
        assert_eq!(id.to_string(), "tacz:ak47");

        let nested = ResourceId::parse("tacz:guns/ak47_data").unwrap();
        assert_eq!(nested.namespace(), "tacz");
        assert_eq!(nested.path(), "guns/ak47_data");
        assert_eq!(nested.to_string(), "tacz:guns/ak47_data");
    }

    #[test]
    fn resource_id_default_namespace() {
        let mc = ResourceId::parse("iron_ingot").unwrap();
        assert_eq!(mc.namespace(), "minecraft");
        assert_eq!(mc.path(), "iron_ingot");
        assert_eq!(mc.to_string(), "minecraft:iron_ingot");

        let tacz = ResourceId::parse_with_default("ak47", TACZ_NAMESPACE).unwrap();
        assert_eq!(tacz.to_string(), "tacz:ak47");
    }

    #[test]
    fn resource_id_rejects_invalid_inputs() {
        assert!(ResourceId::parse("").is_err());
        assert!(ResourceId::parse("   ").is_err());
        assert!(ResourceId::parse(":ak47").is_err());
        assert!(ResourceId::parse("tacz:").is_err());
        assert!(ResourceId::parse("tacz:a:b").is_err());
        assert!(ResourceId::parse("TaCZ:ak47").is_err());
        assert!(ResourceId::parse("tacz:AK47").is_err());
        assert!(ResourceId::parse("tacz:/ak47").is_err());
        assert!(ResourceId::parse("tacz:ak47/").is_err());
        assert!(ResourceId::parse("tacz:guns//ak47").is_err());
        assert!(ResourceId::parse("tacz:ak 47").is_err());
    }

    #[test]
    fn resource_id_serde_roundtrip() {
        let id = ResourceId::new("tacz", "762x39").unwrap();
        let json = serde_json::to_string(&id).unwrap();
        assert_eq!(json, "\"tacz:762x39\"");
        let parsed: ResourceId = serde_json::from_str(&json).unwrap();
        assert_eq!(parsed, id);
    }
}
