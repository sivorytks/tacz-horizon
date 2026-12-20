//! Gun Smith Table / Refit GUI state and C2S payload builders for `ClientHost::queue_payload_to_server`.

use mod_api::{ClientHost, PayloadBytes, PayloadId, encode_payload};

use crate::gunpack::ResourceId;
use crate::gunpack::item_data::AttachmentType;
use crate::gunpack::recipes::GunSmithTableRecipe;
use crate::gunpack::store::GunPackStore;
use crate::network::sync_packets::{
    ClientMessageCraft, ClientMessageRefitGun, ID_C2S_CRAFT, ID_C2S_REFIT_GUN,
};

fn recipe_group_id(store: &GunPackStore, recipe: &GunSmithTableRecipe) -> Option<ResourceId> {
    let result = &recipe.result;
    let group = result.group.clone().or_else(|| {
        let id = result.id.as_ref()?;
        match result.result_type.as_str() {
            "gun" => store
                .guns_index
                .get(id)
                .map(|i| i.gun_type.to_ascii_lowercase()),
            "attachment" => store.attachments_index.get(id).and_then(|i| {
                serde_json::to_value(i.attachment_type)
                    .ok()?
                    .as_str()
                    .map(str::to_owned)
            }),
            "ammo" => Some("ammo".into()),
            _ => None,
        }
    });
    match group {
        Some(g) => ResourceId::parse_with_default(&g, "tacz")
            .ok()
            .or_else(|| ResourceId::new("tacz", "misc").ok()),
        None => ResourceId::new("tacz", "misc").ok(),
    }
}

/// Client-side state for the Gun Smith Table & attachment refit UI.
#[derive(Clone, Debug, Default)]
pub struct WorkbenchGuiState {
    pub active_block_id: Option<ResourceId>,
    pub selected_tab: usize,
    pub selected_recipe_idx: usize,
    /// Optional namespace whitelist matching `GunSmithTableScreen.java:156-163` (`GunPackList`).
    pub namespace_filter: Option<Vec<String>>,
}

impl WorkbenchGuiState {
    /// Returns recipes visible for the currently selected workbench block and tab.
    pub fn visible_recipes<'a>(
        &self,
        store: &'a GunPackStore,
    ) -> Vec<(&'a ResourceId, &'a GunSmithTableRecipe)> {
        let Some(block_id) = self.active_block_id.as_ref() else {
            return store.recipes.iter().collect();
        };
        let block_data = store
            .blocks_index
            .get(block_id)
            .and_then(|idx| store.blocks_data.get(&idx.data))
            .or_else(|| store.blocks_data.get(block_id));
        let Some(block_data) = block_data else {
            return Vec::new();
        };
        let filter = block_data
            .filter
            .as_ref()
            .and_then(|fid| store.compile_recipe_filter(fid).ok().flatten());
        let selected_tab_id = block_data.tabs.get(self.selected_tab).map(|t| &t.id);
        if !block_data.tabs.is_empty() && selected_tab_id.is_none() {
            return Vec::new();
        }

        store
            .recipes
            .iter()
            .filter(|(recipe_id, recipe)| {
                if let Some(ref ns_list) = self.namespace_filter
                    && !ns_list.iter().any(|ns| ns == recipe_id.namespace())
                {
                    return false;
                }
                if let Some(ref f) = filter
                    && !f.is_allowed(recipe_id)
                {
                    return false;
                }
                if let Some(tab_id) = selected_tab_id {
                    return recipe_group_id(store, recipe).as_ref() == Some(tab_id);
                }
                true
            })
            .collect()
    }

    /// Queues a `ClientMessageCraft` payload from a GUI draw/click hook safely via `queue_payload_to_server`.
    pub fn queue_craft(&self, host: &dyn ClientHost, recipe_id: &ResourceId, menu_id: i32) -> bool {
        let pkt = ClientMessageCraft {
            recipe_id: recipe_id.to_string(),
            menu_id,
        };
        let Ok(bytes) = encode_payload(&pkt, 4096) else {
            return false;
        };
        let _ = host.queue_payload_to_server(&PayloadId(ID_C2S_CRAFT.into()), PayloadBytes(bytes));
        true
    }

    /// Queues a `ClientMessageRefitGun` payload from a GUI draw/click hook safely via `queue_payload_to_server`.
    pub fn queue_refit(
        &self,
        host: &dyn ClientHost,
        attachment_slot: i32,
        gun_slot: i32,
        attachment_type: AttachmentType,
    ) -> bool {
        let pkt = ClientMessageRefitGun {
            attachment_slot,
            gun_slot,
            attachment_type: attachment_type as u8,
        };
        let Ok(bytes) = encode_payload(&pkt, 4096) else {
            return false;
        };
        let _ = host.queue_payload_to_server(&PayloadId(ID_C2S_REFIT_GUN.into()), PayloadBytes(bytes));
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gunpack::gun_data::GunIndex;
    use crate::gunpack::item_data::{BlockData, BlockIndex, BlockTabData};
    use crate::gunpack::recipes::{GunSmithTableResult, RecipeFilter};

    #[test]
    fn visible_recipes_filters_by_block_and_selected_tab() {
        let mut store = GunPackStore::default();
        let block_id = ResourceId::parse("tacz:gun_smith_table").unwrap();
        let block_data_id = ResourceId::parse("tacz:gun_smith_table_data").unwrap();
        let filter_id = ResourceId::parse("tacz:table_filter").unwrap();
        let rtype = ResourceId::parse("tacz:gun_smith_table_crafting").unwrap();
        store.blocks_index.insert(
            block_id.clone(),
            BlockIndex {
                name: "Table".into(),
                display: block_id.clone(),
                data: block_data_id.clone(),
                tooltip: None,
                id: Some(block_id.clone()),
                sort: 0,
            },
        );
        store.blocks_data.insert(
            block_data_id,
            BlockData {
                filter: Some(filter_id.clone()),
                tabs: vec![
                    BlockTabData {
                        id: ResourceId::parse("tacz:rifle").unwrap(),
                        name: "Rifle".into(),
                        icon: serde_json::Value::Null,
                    },
                    BlockTabData {
                        id: ResourceId::parse("tacz:ammo").unwrap(),
                        name: "Ammo".into(),
                        icon: serde_json::Value::Null,
                    },
                ],
            },
        );
        store.recipe_filters.insert(
            filter_id,
            RecipeFilter {
                whitelist: vec!["^tacz:.*$".into()],
                blacklist: vec!["tacz:blocked".into()],
            },
        );
        let ak_id = ResourceId::parse("tacz:ak47").unwrap();
        store.guns_index.insert(
            ak_id.clone(),
            GunIndex {
                name: "AK47".into(),
                display: ak_id.clone(),
                data: ak_id.clone(),
                tooltip: None,
                gun_type: "rifle".into(),
                item_type: "modern_kinetic".into(),
                sort: 1,
            },
        );
        store.recipes.insert(
            ResourceId::parse("tacz:gun_ak47").unwrap(),
            GunSmithTableRecipe {
                materials: vec![],
                result: GunSmithTableResult {
                    result_type: "gun".into(),
                    id: Some(ak_id),
                    count: 1,
                    group: None,
                    item: None,
                    extra_tag: None,
                },
                recipe_type: rtype.clone(),
            },
        );
        store.recipes.insert(
            ResourceId::parse("tacz:ammo_762").unwrap(),
            GunSmithTableRecipe {
                materials: vec![],
                result: GunSmithTableResult {
                    result_type: "ammo".into(),
                    id: Some(ResourceId::parse("tacz:762x39").unwrap()),
                    count: 30,
                    group: None,
                    item: None,
                    extra_tag: None,
                },
                recipe_type: rtype.clone(),
            },
        );
        store.recipes.insert(
            ResourceId::parse("tacz:blocked").unwrap(),
            GunSmithTableRecipe {
                materials: vec![],
                result: GunSmithTableResult {
                    result_type: "ammo".into(),
                    id: Some(ResourceId::parse("tacz:762x39").unwrap()),
                    count: 1,
                    group: None,
                    item: None,
                    extra_tag: None,
                },
                recipe_type: rtype,
            },
        );

        let mut gui = WorkbenchGuiState {
            active_block_id: Some(block_id),
            selected_tab: 0,
            selected_recipe_idx: 0,
            namespace_filter: None,
        };
        let tab0: Vec<_> = gui.visible_recipes(&store).into_iter().map(|(id, _)| id.to_string()).collect();
        assert_eq!(tab0, vec!["tacz:gun_ak47"]);

        gui.selected_tab = 1;
        let tab1: Vec<_> = gui.visible_recipes(&store).into_iter().map(|(id, _)| id.to_string()).collect();
        assert_eq!(tab1, vec!["tacz:ammo_762"]);
    }
}
