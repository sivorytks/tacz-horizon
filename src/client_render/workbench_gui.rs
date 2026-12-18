//! Gun Smith Table / Refit GUI state and C2S payload builders for `ClientHost::queue_payload_to_server`.

use mod_api::{ClientHost, PayloadBytes, PayloadId, encode_payload};

use crate::gunpack::ResourceId;
use crate::gunpack::item_data::AttachmentType;
use crate::gunpack::recipes::GunSmithTableRecipe;
use crate::gunpack::store::GunPackStore;
use crate::network::sync_packets::{
    ClientMessageCraft, ClientMessageRefitGun, ID_C2S_CRAFT, ID_C2S_REFIT_GUN,
};

/// Client-side state for the Gun Smith Table & attachment refit UI.
#[derive(Clone, Debug, Default)]
pub struct WorkbenchGuiState {
    pub active_block_id: Option<ResourceId>,
    pub selected_tab: usize,
    pub selected_recipe_idx: usize,
}

impl WorkbenchGuiState {
    /// Returns recipes visible for the currently selected workbench block and tab.
    pub fn visible_recipes<'a>(&self, store: &'a GunPackStore) -> Vec<(&'a ResourceId, &'a GunSmithTableRecipe)> {
        store.recipes.iter().collect()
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
