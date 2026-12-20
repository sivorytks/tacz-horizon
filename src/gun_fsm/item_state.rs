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
    /// Optional scope riser/adapter ID (TaCZ 1.2.0 `ClientMessageSetSlotAdapter`).
    #[serde(default)]
    pub adapter_id: Option<String>,
}

impl AttachmentStack {
    pub fn new(attachment_id: ResourceId) -> Self {
        Self {
            attachment_id,
            display_id: None,
            zoom_number: 0,
            laser_color: None,
            is_virtual: false,
            adapter_id: None,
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
    pub hide_tooltip_part: u32,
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
        let mut attachments = BTreeMap::new();
        for (&slot, entry) in &gun_data.builtin_attachments {
            if let Some(def_id) = entry.default_attachment_id() {
                let mut att = AttachmentStack::new(def_id.clone());
                att.is_virtual = true;
                attachments.insert(slot, att);
            }
        }
        Self {
            gun_id,
            display_id: None,
            fire_mode,
            ammo_count: gun_data.ammo_amount,
            has_bullet_in_barrel,
            dummy_ammo: 0,
            max_dummy_ammo: 0,
            attachments,
            attachment_lock: false,
            hide_tooltip_part: 0,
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

    /// Whether this gun draws/refunds from its internal `dummy_ammo` pool instead of inventory
    /// (`GunItemDataAccessor.java:49-51`).
    #[inline]
    pub fn uses_dummy_ammo(&self) -> bool {
        self.max_dummy_ammo > 0 || self.dummy_ammo > 0
    }

    /// Adds or subtracts dummy ammo, clamped to `[0, max_dummy_ammo]` when `max_dummy_ammo > 0`
    /// (`GunItemDataAccessor.java:63-75`).
    pub fn add_dummy_ammo(&mut self, delta: i64) {
        if !self.uses_dummy_ammo() {
            return;
        }
        let cap = if self.max_dummy_ammo > 0 {
            self.max_dummy_ammo as i64
        } else {
            i32::MAX as i64
        };
        let next = (self.dummy_ammo as i64 + delta).clamp(0, cap);
        self.dummy_ammo = next as u32;
    }

    /// Extracts up to `need` rounds from the dummy ammo pool, returning the amount taken
    /// (`AbstractGunItem.java:217-223`).
    pub fn extract_dummy_ammo(&mut self, need: u32) -> u32 {
        let take = self.dummy_ammo.min(need);
        self.dummy_ammo -= take;
        take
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

    /// Reads original TaCZ attachment tags (`AttachmentSCOPE`, `AttachmentMUZZLE`,
    /// `AttachmentSTOCK`, `AttachmentGRIP`, `AttachmentMAG` / `AttachmentEXTENDED_MAG`,
    /// `AttachmentLASER`) from `minecraft:custom_data`.
    pub fn read_requested_attachments(stack: &ItemStack) -> BTreeMap<AttachmentType, AttachmentStack> {
        let Some(patch) = stack.components().map(|c| c.as_nbt()) else {
            return BTreeMap::new();
        };
        let Some(Tag::Compound(custom)) = patch.get(&"minecraft:custom_data".into()) else {
            return BTreeMap::new();
        };
        Self::read_requested_attachments_from_custom(custom)
    }

    /// Parses original TaCZ `Attachment*` entries from a `minecraft:custom_data` compound.
    /// Supports MC 1.21.1 ItemStack compounds (`components."minecraft:custom_data"`),
    /// MC 1.20.1 legacy ItemStack compounds (`tag`), direct `{AttachmentId:"..."}` compounds,
    /// and shorthand `"namespace:path"` strings.
    pub fn read_requested_attachments_from_custom(
        custom: &Compound,
    ) -> BTreeMap<AttachmentType, AttachmentStack> {
        const KEYS: &[(&str, AttachmentType)] = &[
            ("AttachmentSCOPE", AttachmentType::Scope),
            ("AttachmentMUZZLE", AttachmentType::Muzzle),
            ("AttachmentSTOCK", AttachmentType::Stock),
            ("AttachmentGRIP", AttachmentType::Grip),
            ("AttachmentEXTENDED_MAG", AttachmentType::ExtendedMag),
            ("AttachmentMAG", AttachmentType::ExtendedMag),
            ("AttachmentLASER", AttachmentType::Laser),
        ];
        let mut out = BTreeMap::new();
        for &(key, slot) in KEYS {
            if out.contains_key(&slot) {
                continue;
            }
            let Some(tag) = custom.get(&key.into()) else {
                continue;
            };
            if let Some(att) = parse_attachment_tag(tag) {
                out.insert(slot, att);
            }
        }
        out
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

fn tag_as_i64(tag: &Tag) -> Option<i64> {
    match tag {
        Tag::Byte(v) => Some(*v as i64),
        Tag::Short(v) => Some(*v as i64),
        Tag::Int(v) => Some(*v as i64),
        Tag::Long(v) => Some(*v),
        _ => None,
    }
}

fn parse_attachment_tag(tag: &Tag) -> Option<AttachmentStack> {
    match tag {
        Tag::String(raw) => {
            let id = ResourceId::parse(&raw.to_string_lossy()).ok()?;
            Some(AttachmentStack::new(id))
        }
        Tag::Compound(att) => {
            let data = att
                .get(&"components".into())
                .and_then(|c| match c {
                    Tag::Compound(comps) => comps.get(&"minecraft:custom_data".into()),
                    _ => None,
                })
                .and_then(|c| match c {
                    Tag::Compound(cd) => Some(cd),
                    _ => None,
                })
                .or_else(|| match att.get(&"tag".into()) {
                    Some(Tag::Compound(t)) => Some(t),
                    _ => None,
                })
                .unwrap_or(att);
            let Tag::String(raw_id) = data.get(&"AttachmentId".into())? else {
                return None;
            };
            let attachment_id = ResourceId::parse(&raw_id.to_string_lossy()).ok()?;
            let display_id = data.get(&"DisplayId".into()).and_then(|v| match v {
                Tag::String(s) => ResourceId::parse(&s.to_string_lossy()).ok(),
                _ => None,
            });
            let zoom_number = data
                .get(&"ZoomNumber".into())
                .and_then(tag_as_i64)
                .map(|n| n.clamp(0, u8::MAX as i64) as u8)
                .unwrap_or(0);
            let laser_color = data
                .get(&"LaserColor".into())
                .and_then(tag_as_i64)
                .map(|c| (c as u32) & 0xFF_FFFF);
            Some(AttachmentStack {
                attachment_id,
                display_id,
                zoom_number,
                laser_color,
                is_virtual: false,
                adapter_id: None,
            })
        }
        _ => None,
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

/// Outcome of converting a legacy TaCZ 1.0/1.1 item NBT compound to the 1.21.1 format.
#[derive(Clone, Debug, PartialEq)]
pub enum LegacyConvertResult {
    /// Converted a legacy firearm compound into a [`GunItemState`].
    Gun(GunItemState),
    /// Normalized a legacy ammo compound (`AmmoId`).
    Ammo(ResourceId),
    /// Already in current format or not a legacy TaCZ compound.
    Unchanged,
}

/// Reads legacy TaCZ 1.0/1.1 NBT keys (`GunId`, `GunCurrentAmmoCount`, `HasBulletInBarrel`,
/// `GunFireMode`, `AttachmentLock`, `DummyAmmo`, `MaxDummyAmmo`, `HideTooltipPart`, `AmmoId`)
/// from a `minecraft:custom_data` compound and converts them into the current Horizon format.
pub fn convert_legacy_custom_data(custom: &Compound) -> LegacyConvertResult {
    if custom.get(&"tacz_gun_state".into()).is_some() {
        return LegacyConvertResult::Unchanged;
    }
    if let Some(Tag::String(raw_id)) = custom.get(&"GunId".into())
        && let Ok(gun_id) = ResourceId::parse(&raw_id.to_string_lossy())
    {
        let fire_mode = match custom.get(&"GunFireMode".into()) {
            Some(Tag::String(s)) => match s.to_string_lossy().to_ascii_lowercase().as_str() {
                "auto" => FireMode::Auto,
                "burst" => FireMode::Burst,
                _ => FireMode::Semi,
            },
            _ => FireMode::Semi,
        };
        let ammo_count = match custom.get(&"GunCurrentAmmoCount".into()) {
            Some(Tag::Int(n)) => (*n).max(0) as u32,
            _ => 0,
        };
        let has_bullet_in_barrel = matches!(
            custom.get(&"HasBulletInBarrel".into()),
            Some(Tag::Byte(1))
        );
        let dummy_ammo = match custom.get(&"DummyAmmo".into()) {
            Some(Tag::Int(n)) => (*n).max(0) as u32,
            _ => 0,
        };
        let max_dummy_ammo = match custom.get(&"MaxDummyAmmo".into()) {
            Some(Tag::Int(n)) => (*n).max(0) as u32,
            _ => dummy_ammo,
        };
        let attachment_lock = matches!(
            custom.get(&"AttachmentLock".into()),
            Some(Tag::Byte(1))
        );
        let hide_tooltip_part = match custom.get(&"HideTooltipPart".into()) {
            Some(Tag::Int(n)) => (*n).max(0) as u32,
            _ => 0,
        };
        return LegacyConvertResult::Gun(GunItemState {
            gun_id,
            display_id: None,
            fire_mode,
            ammo_count,
            has_bullet_in_barrel,
            dummy_ammo,
            max_dummy_ammo,
            attachments: BTreeMap::new(),
            attachment_lock,
            hide_tooltip_part,
            laser_color: None,
            heat_amount: 0.0,
            overheated: false,
            level_exp: 0,
        });
    }
    if let Some(Tag::String(raw_ammo)) = custom.get(&"AmmoId".into())
        && let Ok(ammo_id) = ResourceId::parse(&raw_ammo.to_string_lossy())
        && custom.get(&"ammo_id".into()).is_none()
    {
        return LegacyConvertResult::Ammo(ammo_id);
    }
    LegacyConvertResult::Unchanged
}

/// Converts a legacy TaCZ item stack in place if it carries legacy NBT keys.
/// Returns `Some(description)` if modified.
pub fn convert_legacy_stack(host: Option<&dyn Host>, stack: &mut ItemStack) -> Option<String> {
    let custom = stack.components().and_then(|c| match c.as_nbt().get(&"minecraft:custom_data".into()) {
        Some(Tag::Compound(existing)) => Some(existing.clone()),
        _ => None,
    })?;
    match convert_legacy_custom_data(&custom) {
        LegacyConvertResult::Gun(state) => {
            let id = state.gun_id.to_string();
            let ammo = state.ammo_count;
            state.write_to_stack(host, stack, ammo);
            Some(format!("gun {id} (ammo={ammo})"))
        }
        LegacyConvertResult::Ammo(ammo_id) => {
            let id = ammo_id.to_string();
            write_ammo_id_to_stack(host, stack, &ammo_id);
            Some(format!("ammo {id}"))
        }
        LegacyConvertResult::Unchanged => None,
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
                adapter_id: None,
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

    #[test]
    fn converts_legacy_gun_and_ammo_nbt_compounds() {
        let mut gun_nbt = Compound::new();
        gun_nbt.insert("GunId".into(), Tag::String("tacz:m4a1".into()));
        gun_nbt.insert("GunFireMode".into(), Tag::String("BURST".into()));
        gun_nbt.insert("GunCurrentAmmoCount".into(), Tag::Int(18));
        gun_nbt.insert("HasBulletInBarrel".into(), Tag::Byte(1));
        gun_nbt.insert("DummyAmmo".into(), Tag::Int(60));
        gun_nbt.insert("AttachmentLock".into(), Tag::Byte(1));
        gun_nbt.insert("HideTooltipPart".into(), Tag::Int(3));

        match convert_legacy_custom_data(&gun_nbt) {
            LegacyConvertResult::Gun(st) => {
                assert_eq!(st.gun_id.to_string(), "tacz:m4a1");
                assert_eq!(st.fire_mode, FireMode::Burst);
                assert_eq!(st.ammo_count, 18);
                assert!(st.has_bullet_in_barrel);
                assert_eq!(st.dummy_ammo, 60);
                assert_eq!(st.max_dummy_ammo, 60);
                assert!(st.attachment_lock);
                assert_eq!(st.hide_tooltip_part, 3);
            }
            other => panic!("expected Gun conversion, got {other:?}"),
        }

        // Already-migrated compound should remain unchanged.
        gun_nbt.insert("tacz_gun_state".into(), Tag::String("{}".into()));
        assert_eq!(convert_legacy_custom_data(&gun_nbt), LegacyConvertResult::Unchanged);

        let mut ammo_nbt = Compound::new();
        ammo_nbt.insert("AmmoId".into(), Tag::String("tacz:556x45".into()));
        assert_eq!(
            convert_legacy_custom_data(&ammo_nbt),
            LegacyConvertResult::Ammo(ResourceId::parse("tacz:556x45").unwrap())
        );
    }

    #[test]
    fn reads_original_tacz_attachment_tags_from_custom_data() {
        let mut scope_cd = Compound::new();
        scope_cd.insert("AttachmentId".into(), Tag::String("tacz:scope_mk5hd".into()));
        scope_cd.insert("ZoomNumber".into(), Tag::Int(1));
        let mut scope_comps = Compound::new();
        scope_comps.insert("minecraft:custom_data".into(), Tag::Compound(scope_cd));
        let mut scope_item = Compound::new();
        scope_item.insert("id".into(), Tag::String("tacz:attachment".into()));
        scope_item.insert("count".into(), Tag::Int(1));
        scope_item.insert("components".into(), Tag::Compound(scope_comps));

        let mut muzzle_tag = Compound::new();
        muzzle_tag.insert("AttachmentId".into(), Tag::String("tacz:muzzle_silence_ptilopsis".into()));
        let mut muzzle_item = Compound::new();
        muzzle_item.insert("tag".into(), Tag::Compound(muzzle_tag));

        let mut laser_cd = Compound::new();
        laser_cd.insert("AttachmentId".into(), Tag::String("tacz:laser_compact".into()));
        laser_cd.insert("LaserColor".into(), Tag::Int(0x00FF00));

        let mut custom = Compound::new();
        custom.insert("GunId".into(), Tag::String("tacz:m107".into()));
        custom.insert("AttachmentSCOPE".into(), Tag::Compound(scope_item));
        custom.insert("AttachmentMUZZLE".into(), Tag::Compound(muzzle_item));
        custom.insert("AttachmentSTOCK".into(), Tag::String("tacz:stock_militech_b5".into()));
        custom.insert("AttachmentGRIP".into(), Tag::String("tacz:grip_rk1_b25u".into()));
        custom.insert("AttachmentMAG".into(), Tag::String("tacz:sniper_extended_mag_3".into()));
        custom.insert("AttachmentLASER".into(), Tag::Compound(laser_cd));

        let parsed = GunItemState::read_requested_attachments_from_custom(&custom);
        assert_eq!(parsed.len(), 6);
        let scope = parsed.get(&AttachmentType::Scope).unwrap();
        assert_eq!(scope.attachment_id.to_string(), "tacz:scope_mk5hd");
        assert_eq!(scope.zoom_number, 1);
        assert_eq!(
            parsed.get(&AttachmentType::Muzzle).unwrap().attachment_id.to_string(),
            "tacz:muzzle_silence_ptilopsis"
        );
        assert_eq!(
            parsed.get(&AttachmentType::Stock).unwrap().attachment_id.to_string(),
            "tacz:stock_militech_b5"
        );
        assert_eq!(
            parsed.get(&AttachmentType::Grip).unwrap().attachment_id.to_string(),
            "tacz:grip_rk1_b25u"
        );
        assert_eq!(
            parsed.get(&AttachmentType::ExtendedMag).unwrap().attachment_id.to_string(),
            "tacz:sniper_extended_mag_3"
        );
        let laser = parsed.get(&AttachmentType::Laser).unwrap();
        assert_eq!(laser.attachment_id.to_string(), "tacz:laser_compact");
        assert_eq!(laser.laser_color, Some(0x00FF00));
    }

    #[test]
    fn new_for_gun_mounts_builtin_defaults_and_exclusive_overrides_stats() {
        use crate::gun_fsm::attachment_cache::AttachmentCacheProperty;
        use crate::gunpack::jsonc::from_jsonc_str;
        use crate::gunpack::store::GunPackStore;

        let json = r#"{
            "ammo": "tacz:556x45",
            "ammo_amount": 30,
            "bolt": "closed_bolt",
            "rpm": 700,
            "bullet": { "damage": 10.0, "speed": 200.0 },
            "allow_attachment_types": ["scope", "stock"],
            "builtin_attachments": {
                "scope": {
                    "attachments": ["tacz:scope_aug_default", "tacz:oem_sight_aug"],
                    "display_attachment": "tacz:scope_aug_default"
                },
                "stock": "tacz:oem_stock_tactical"
            },
            "exclusive_attachments": {
                "tacz:oem_stock_tactical": {
                    "damage": { "addend": 5.0 }
                }
            }
        }"#;
        let gd: GunData = from_jsonc_str(json).unwrap();
        let state = GunItemState::new_for_gun(ResourceId::parse("tacz:aug").unwrap(), &gd);

        let scope = state.attachment(AttachmentType::Scope).unwrap();
        assert_eq!(scope.attachment_id.to_string(), "tacz:scope_aug_default");
        assert!(scope.is_virtual);
        let stock = state.attachment(AttachmentType::Stock).unwrap();
        assert_eq!(stock.attachment_id.to_string(), "tacz:oem_stock_tactical");
        assert!(stock.is_virtual);

        let store = GunPackStore::default();
        let cache = AttachmentCacheProperty::recompute(&gd, &state, &store, None).unwrap();
        assert!((cache.damage - 15.0).abs() < 1e-4);
    }
}
