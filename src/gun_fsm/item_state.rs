//! Persistent per-gun item state (`GunItemState`) stored in Horizon item components.

use std::collections::BTreeMap;

use mod_api::{Compound, Host, ItemStack, Tag, Text};
use serde::{Deserialize, Serialize};

use crate::gunpack::ResourceId;
use crate::gunpack::gun_data::{BoltType, FireMode, GunData};
use crate::gunpack::item_data::AttachmentType;

/// Component key used to persist [`GunItemState`] on `tacz:modern_kinetic_gun` item stacks.
pub const GUN_STATE_COMPONENT_ID: &str = "tacz:gun_state";

/// Installed attachment metadata stored inside [`GunItemState`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AttachmentStack {
    pub attachment_id: ResourceId,
    #[serde(default)]
    pub display_id: Option<ResourceId>,
    #[serde(default)]
    pub zoom_number: u8,
    #[serde(default)]
    pub laser_color: Option<u32>,
    #[serde(default)]
    pub is_virtual: bool,
}

impl AttachmentStack {
    pub fn new(attachment_id: ResourceId) -> Self {
        Self {
            attachment_id,
            display_id: None,
            zoom_number: 0,
            laser_color: None,
            is_virtual: false,
        }
    }
}

/// Persistent state of a firearm item stack (equivalent to TaCZ `CUSTOM_DATA` CompoundTag).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct GunItemState {
    pub gun_id: ResourceId,
    #[serde(default)]
    pub display_id: Option<ResourceId>,
    pub fire_mode: FireMode,
    #[serde(default)]
    pub ammo_count: u32,
    #[serde(default)]
    pub has_bullet_in_barrel: bool,
    #[serde(default)]
    pub dummy_ammo: u32,
    #[serde(default)]
    pub max_dummy_ammo: u32,
    #[serde(default)]
    pub attachments: BTreeMap<AttachmentType, AttachmentStack>,
    #[serde(default)]
    pub attachment_lock: bool,
    #[serde(default)]
    pub laser_color: Option<u32>,
    #[serde(default)]
    pub heat_amount: f32,
    #[serde(default)]
    pub overheated: bool,
    #[serde(default)]
    pub level_exp: u32,
}

impl GunItemState {
    /// Creates a newly crafted/spawned firearm state initialized from [`GunData`].
    pub fn new_for_gun(gun_id: ResourceId, gun_data: &GunData) -> Self {
        let fire_mode = gun_data
            .fire_mode
            .first()
            .copied()
            .unwrap_or(FireMode::Semi);
        let has_bullet_in_barrel = matches!(gun_data.bolt, BoltType::ClosedBolt | BoltType::ManualAction)
            && gun_data.ammo_amount > 0;
        Self {
            gun_id,
            display_id: None,
            fire_mode,
            ammo_count: gun_data.ammo_amount,
            has_bullet_in_barrel,
            dummy_ammo: 0,
            max_dummy_ammo: 0,
            attachments: BTreeMap::new(),
            attachment_lock: false,
            laser_color: None,
            heat_amount: 0.0,
            overheated: false,
            level_exp: 0,
        }
    }

    /// Returns the attachment currently installed in `slot`, if any.
    pub fn attachment(&self, slot: AttachmentType) -> Option<&AttachmentStack> {
        self.attachments.get(&slot)
    }

    /// Installs an attachment into `slot`, returning any previous attachment.
    pub fn install_attachment(
        &mut self,
        slot: AttachmentType,
        stack: AttachmentStack,
    ) -> Option<AttachmentStack> {
        self.attachments.insert(slot, stack)
    }

    /// Removes and returns the attachment in `slot`.
    pub fn remove_attachment(&mut self, slot: AttachmentType) -> Option<AttachmentStack> {
        self.attachments.remove(&slot)
    }

    /// Serializes this state to a compact JSON string for item component storage.
    pub fn to_component_json(&self) -> Result<String, serde_json::Error> {
        serde_json::to_string(self)
    }

    /// Deserializes [`GunItemState`] from a component JSON string.
    pub fn from_component_json(raw: &str) -> Result<Self, serde_json::Error> {
        serde_json::from_str(raw)
    }

    /// Reads [`GunItemState`] from a Horizon [`ItemStack`]'s `minecraft:custom_data` component.
    pub fn read_from_stack(stack: &ItemStack) -> Option<Self> {
        let patch = stack.components()?.as_nbt();
        let Tag::Compound(custom) = patch.get(&"minecraft:custom_data".into())? else {
            return None;
        };
        let Tag::String(raw) = custom.get(&"tacz_gun_state".into())? else {
            return None;
        };
        Self::parse_cached(&raw.to_string_lossy())
    }

    /// The same stacks are read several times every frame (hand, FOV, camera, HUD, slot icons),
    /// so parsed states are remembered by their exact JSON text.
    fn parse_cached(json: &str) -> Option<Self> {
        thread_local! {
            static CACHE: std::cell::RefCell<std::collections::VecDeque<(Box<str>, GunItemState)>> =
                Default::default();
        }
        CACHE.with_borrow_mut(|cache| {
            if let Some((_, state)) = cache.iter().find(|(raw, _)| &**raw == json) {
                return Some(state.clone());
            }
            let state = Self::from_component_json(json).ok()?;
            if cache.len() >= 64 {
                cache.pop_back();
            }
            cache.push_front((json.into(), state.clone()));
            Some(state)
        })
    }

    /// Reads an uninitialized `GunId` tag from `minecraft:custom_data` (e.g. from `/give ...[custom_data={GunId:"tacz:ak47"}]`).
    pub fn read_requested_gun_id(stack: &ItemStack) -> Option<ResourceId> {
        let patch = stack.components()?.as_nbt();
        let Tag::Compound(custom) = patch.get(&"minecraft:custom_data".into())? else {
            return None;
        };
        let Tag::String(raw) = custom.get(&"GunId".into())? else {
            return None;
        };
        ResourceId::parse(&raw.to_string_lossy()).ok()
    }

    /// Persists [`GunItemState`] into `minecraft:custom_data` on `stack` and updates its display label.
    pub fn write_to_stack(&self, host: Option<&dyn Host>, stack: &mut ItemStack, _max_ammo: u32) {
        let Ok(json) = self.to_component_json() else {
            return;
        };
        let mut custom = stack
            .components()
            .and_then(|c| match c.as_nbt().get(&"minecraft:custom_data".into()) {
                Some(Tag::Compound(existing)) => Some(existing.clone()),
                _ => None,
            })
            .unwrap_or_else(Compound::new);

        custom.insert("GunId".into(), Tag::String(self.gun_id.to_string().as_str().into()));
        custom.insert("tacz_gun_state".into(), Tag::String(json.as_str().into()));

        let patch: Compound = [("minecraft:custom_data".into(), Tag::Compound(custom))].into();
        let _ = stack.apply_components(&patch);

        if let Some(h) = host {
            // Constant, translated name: ammo and fire mode live in the HUD, so the held-item
            // name does not flash again on every shot.
            let title = plain_name(&crate::gunpack::lang::gun_name(
                self.gun_id.namespace(),
                self.gun_id.path(),
            ));
            let _ = stack.set_display(h, Some(&title), &[]);
        }
    }
}

/// Writes a string key into `minecraft:custom_data`, keeping other entries.
fn write_custom_id(stack: &mut ItemStack, key: &str, id: &ResourceId) {
    let mut custom = stack
        .components()
        .and_then(|c| match c.as_nbt().get(&"minecraft:custom_data".into()) {
            Some(Tag::Compound(existing)) => Some(existing.clone()),
            _ => None,
        })
        .unwrap_or_else(Compound::new);
    custom.insert(key.into(), Tag::String(id.to_string().as_str().into()));
    let patch: Compound = [("minecraft:custom_data".into(), Tag::Compound(custom))].into();
    let _ = stack.apply_components(&patch);
}

/// Marks a `tacz:modern_kinetic_gun` stack with the gun it should become (`GunId`) and names it.
pub fn write_gun_request(host: Option<&dyn Host>, stack: &mut ItemStack, gun_id: &ResourceId) {
    write_custom_id(stack, "GunId", gun_id);
    if let Some(h) = host {
        let title = plain_name(&crate::gunpack::lang::gun_name(gun_id.namespace(), gun_id.path()));
        let _ = stack.set_display(h, Some(&title), &[]);
    }
}

/// Reads `AttachmentId` from a `tacz:attachment` stack.
pub fn read_attachment_id_from_stack(stack: &ItemStack) -> Option<ResourceId> {
    let patch = stack.components()?.as_nbt();
    let Tag::Compound(custom) = patch.get(&"minecraft:custom_data".into())? else {
        return None;
    };
    let Tag::String(raw) = custom.get(&"AttachmentId".into())? else {
        return None;
    };
    ResourceId::parse(&raw.to_string_lossy()).ok()
}

/// Writes `AttachmentId` into a `tacz:attachment` stack and names it.
pub fn write_attachment_id_to_stack(host: Option<&dyn Host>, stack: &mut ItemStack, id: &ResourceId) {
    write_custom_id(stack, "AttachmentId", id);
    if let Some(h) = host {
        let title = plain_name(&crate::gunpack::lang::attachment_name(id.namespace(), id.path()));
        let _ = stack.set_display(h, Some(&title), &[]);
    }
}

/// A stack name without the italics vanilla gives custom names (TaCZ names are translated item names).
fn plain_name(name: &str) -> Text {
    let mut style = mod_api::text::TextStyle::default();
    style.italic = Some(false);
    Text::literal(name).with_style(style)
}

/// Reads `AmmoId` from a `tacz:ammo` [`ItemStack`]'s `minecraft:custom_data` component.
pub fn read_ammo_id_from_stack(stack: &ItemStack) -> Option<ResourceId> {
    let patch = stack.components()?.as_nbt();
    let Tag::Compound(custom) = patch.get(&"minecraft:custom_data".into())? else {
        return None;
    };
    let Tag::String(raw) = custom.get(&"AmmoId".into())? else {
        return None;
    };
    ResourceId::parse(&raw.to_string_lossy()).ok()
}

/// Writes `AmmoId` into a `tacz:ammo` [`ItemStack`]'s `minecraft:custom_data` component and updates its name.
pub fn write_ammo_id_to_stack(host: Option<&dyn Host>, stack: &mut ItemStack, ammo_id: &ResourceId) {
    let mut custom = stack
        .components()
        .and_then(|c| match c.as_nbt().get(&"minecraft:custom_data".into()) {
            Some(Tag::Compound(existing)) => Some(existing.clone()),
            _ => None,
        })
        .unwrap_or_else(Compound::new);

    custom.insert("AmmoId".into(), Tag::String(ammo_id.to_string().as_str().into()));
    let patch: Compound = [("minecraft:custom_data".into(), Tag::Compound(custom))].into();
    let _ = stack.apply_components(&patch);

    if let Some(h) = host {
        let title = plain_name(&crate::gunpack::lang::ammo_name(
            ammo_id.namespace(),
            ammo_id.path(),
        ));
        let _ = stack.set_display(h, Some(&title), &[]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gunpack::jsonc::from_jsonc_str;

    #[test]
    fn gun_item_state_component_serialization_roundtrip() {
        let gun_data: GunData = from_jsonc_str(
            r#"{
                "ammo": "tacz:762x39",
                "ammo_amount": 30,
                "bolt": "closed_bolt",
                "rpm": 600,
                "bullet": { "damage": 9.5, "speed": 260 },
                "fire_mode": ["auto", "semi"]
            }"#,
        )
        .unwrap();

        let mut state =
            GunItemState::new_for_gun(ResourceId::parse("tacz:ak47").unwrap(), &gun_data);
        assert_eq!(state.fire_mode, FireMode::Auto);
        assert_eq!(state.ammo_count, 30);
        assert!(state.has_bullet_in_barrel);

        state.install_attachment(
            AttachmentType::Scope,
            AttachmentStack {
                attachment_id: ResourceId::parse("tacz:sight_coyote").unwrap(),
                display_id: None,
                zoom_number: 1,
                laser_color: None,
                is_virtual: false,
            },
        );
        state.heat_amount = 12.5;
        state.laser_color = Some(0xFF00AA);

        let json = state.to_component_json().unwrap();
        let restored = GunItemState::from_component_json(&json).unwrap();
        assert_eq!(restored, state);
        assert_eq!(
            restored
                .attachment(AttachmentType::Scope)
                .unwrap()
                .attachment_id
                .to_string(),
            "tacz:sight_coyote"
        );
    }
}
