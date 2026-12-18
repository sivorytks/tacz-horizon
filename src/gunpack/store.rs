//! Thread-safe gunpack registry store (`GunPackStore` + `ArcSwap`) and reload helpers.

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Arc;

use arc_swap::{ArcSwap, Guard};
use serde::{Deserialize, Serialize};

use super::gun_data::{GunData, GunIndex};
use super::item_data::{AmmoIndex, AttachmentData, AttachmentIndex, BlockData, BlockIndex};
use super::loader::{GunPackLoader, LoadedGunPack};
use super::meta::Version;
use super::net_cache::NetworkGunPackCache;
use super::recipes::{CompiledRecipeFilter, GunSmithTableRecipe, RecipeFilter};
use super::tags::AllowAttachmentTagMatcher;
use super::{GunPackError, ResourceId};

/// Immutable snapshot of all loaded gunpack indices, data, tags, recipes, and scripts.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct GunPackStore {
    pub guns_index: BTreeMap<ResourceId, GunIndex>,
    pub guns_data: BTreeMap<ResourceId, GunData>,
    pub ammo_index: BTreeMap<ResourceId, AmmoIndex>,
    pub attachments_index: BTreeMap<ResourceId, AttachmentIndex>,
    pub attachments_data: BTreeMap<ResourceId, AttachmentData>,
    pub blocks_index: BTreeMap<ResourceId, BlockIndex>,
    pub blocks_data: BTreeMap<ResourceId, BlockData>,
    pub recipes: BTreeMap<ResourceId, GunSmithTableRecipe>,
    pub recipe_filters: BTreeMap<ResourceId, RecipeFilter>,
    pub allow_attachment_tags: AllowAttachmentTagMatcher,
    pub scripts: BTreeMap<ResourceId, String>,
}

impl GunPackStore {
    /// Builds a `GunPackStore` from a [`LoadedGunPack`].
    pub fn from_loaded(loaded: LoadedGunPack) -> Self {
        Self {
            guns_index: loaded.guns_index,
            guns_data: loaded.guns_data,
            ammo_index: loaded.ammo_index,
            attachments_index: loaded.attachments_index,
            attachments_data: loaded.attachments_data,
            blocks_index: loaded.blocks_index,
            blocks_data: loaded.blocks_data,
            recipes: loaded.recipes,
            recipe_filters: loaded.recipe_filters,
            allow_attachment_tags: loaded.allow_attachment_tags,
            scripts: loaded.scripts,
        }
    }

    /// Loads all gunpacks from `<gamedir>/tacz/` for `mc_version`.
    pub fn load_from_dir(path: &Path, mc_version: &Version) -> Result<Self, GunPackError> {
        let loaded = GunPackLoader::load_all_from_dir(path, mc_version)?;
        Ok(Self::from_loaded(loaded))
    }

    /// Checks whether `attachment_id` is permitted on `gun_id`.
    pub fn check_attachment_allowed(
        &self,
        gun_id: &ResourceId,
        attachment_id: &ResourceId,
    ) -> bool {
        self.allow_attachment_tags
            .check_attachment_allowed(gun_id, attachment_id)
    }

    /// Compiles a named `RecipeFilter` from the store, if present.
    pub fn compile_recipe_filter(
        &self,
        filter_id: &ResourceId,
    ) -> Result<Option<CompiledRecipeFilter>, GunPackError> {
        match self.recipe_filters.get(filter_id) {
            Some(filter) => Ok(Some(CompiledRecipeFilter::compile(filter)?)),
            None => Ok(None),
        }
    }

    /// Serializes and GZIP-compresses the store into a [`NetworkGunPackCache`].
    pub fn to_network_cache(&self) -> Result<NetworkGunPackCache, GunPackError> {
        NetworkGunPackCache::encode(self)
    }

    /// Decodes a [`GunPackStore`] from a received [`NetworkGunPackCache`].
    pub fn from_network_cache(cache: &NetworkGunPackCache) -> Result<Self, GunPackError> {
        cache.decode()
    }

    /// Normalizes a gun id (e.g. `tacz:aa12_data` -> `tacz:aa12`) against `guns_index`.
    pub fn normalize_gun_id(&self, gun_id: &ResourceId) -> Option<ResourceId> {
        if self.guns_index.contains_key(gun_id) {
            return Some(gun_id.clone());
        }
        if let Some((idx_id, _)) = self.guns_index.iter().find(|(_, idx)| &idx.data == gun_id) {
            return Some(idx_id.clone());
        }
        if let Some(stripped) = gun_id.path().strip_suffix("_data")
            && let Ok(cand) = ResourceId::new(gun_id.namespace(), stripped)
            && self.guns_index.contains_key(&cand)
        {
            return Some(cand);
        }
        None
    }

    /// Resolves the [`GunIndex`] for `gun_id`, normalizing `*_data` ids when needed.
    pub fn get_gun_index(&self, gun_id: &ResourceId) -> Option<&GunIndex> {
        self.guns_index
            .get(gun_id)
            .or_else(|| self.normalize_gun_id(gun_id).and_then(|id| self.guns_index.get(&id)))
    }

    /// Resolves the [`GunData`] for `gun_id` via `guns_index` or directly from `guns_data`.
    pub fn get_gun_data(&self, gun_id: &ResourceId) -> Option<&GunData> {
        self.get_gun_index(gun_id)
            .and_then(|idx| self.guns_data.get(&idx.data))
            .or_else(|| self.guns_data.get(gun_id))
    }

    /// Resolves the display [`ResourceId`] (`GunIndex.display`) for `gun_id`.
    pub fn get_gun_display_id(&self, gun_id: &ResourceId) -> Option<&ResourceId> {
        self.get_gun_index(gun_id).map(|idx| &idx.display)
    }

    /// Returns the default gun id (preferring `guns_index` keys over `guns_data` keys).
    pub fn default_gun_id(&self) -> Option<ResourceId> {
        self.guns_index
            .keys()
            .next()
            .cloned()
            .or_else(|| self.guns_data.keys().next().cloned())
    }
}

/// Lock-free hot-reloadable handle around [`GunPackStore`] backed by `ArcSwap`.
#[derive(Clone, Debug)]
pub struct SharedGunPackStore {
    inner: Arc<ArcSwap<GunPackStore>>,
}

impl Default for SharedGunPackStore {
    fn default() -> Self {
        Self::new(GunPackStore::default())
    }
}

impl SharedGunPackStore {
    /// Creates a new shared store initialized with `initial`.
    pub fn new(initial: GunPackStore) -> Self {
        Self {
            inner: Arc::new(ArcSwap::from_pointee(initial)),
        }
    }

    /// Returns a lock-free guard to the current snapshot.
    #[inline]
    pub fn snapshot(&self) -> Guard<Arc<GunPackStore>> {
        self.inner.load()
    }

    /// Clones the `Arc` to the current snapshot.
    #[inline]
    pub fn load_full(&self) -> Arc<GunPackStore> {
        self.inner.load_full()
    }

    /// Atomically replaces the active gunpack snapshot (used by server/client reload hooks).
    pub fn swap(&self, next: GunPackStore) {
        self.inner.store(Arc::new(next));
    }

    /// Reloads gunpacks from `tacz_dir` for `mc_version` and atomically swaps the store.
    pub fn reload_from_dir(
        &self,
        tacz_dir: &Path,
        mc_version: &Version,
    ) -> Result<Arc<GunPackStore>, GunPackError> {
        let next = Arc::new(GunPackStore::load_from_dir(tacz_dir, mc_version)?);
        self.inner.store(Arc::clone(&next));
        Ok(next)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gunpack::jsonc::from_jsonc_str;

    #[test]
    fn normalizes_data_gun_id_to_index_and_resolves_data_and_display() {
        let mut store = GunPackStore::default();
        let idx_id = ResourceId::parse("tacz:aa12").unwrap();
        let data_id = ResourceId::parse("tacz:aa12_data").unwrap();
        let disp_id = ResourceId::parse("tacz:aa12_display").unwrap();

        let gun_index: GunIndex = from_jsonc_str(
            r#"{
                "name": "tacz.gun.aa12.name",
                "display": "tacz:aa12_display",
                "data": "tacz:aa12_data",
                "type": "shotgun"
            }"#,
        )
        .unwrap();
        let gun_data: GunData = from_jsonc_str(
            r#"{
                "ammo": "tacz:12g",
                "ammo_amount": 10,
                "bolt": "open_bolt",
                "rpm": 300,
                "bullet": { "damage": 4.0, "speed": 180 },
                "fire_mode": ["auto", "semi"]
            }"#,
        )
        .unwrap();

        store.guns_index.insert(idx_id.clone(), gun_index);
        store.guns_data.insert(data_id.clone(), gun_data);

        assert_eq!(store.normalize_gun_id(&data_id), Some(idx_id.clone()));
        assert_eq!(store.normalize_gun_id(&idx_id), Some(idx_id.clone()));
        assert_eq!(store.get_gun_display_id(&data_id), Some(&disp_id));
        assert!(store.get_gun_data(&data_id).is_some());
        assert!(store.get_gun_data(&idx_id).is_some());
        assert_eq!(store.default_gun_id(), Some(idx_id));
    }
}
