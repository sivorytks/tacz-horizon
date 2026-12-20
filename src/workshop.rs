//! Server side of the refit screen, the gun smith table and the unload key.

use mod_api::{Hand, Identifier, ItemKey, ItemStack, PlayerRef, ServerHost};

use crate::gun_fsm::item_state::{
    AttachmentStack, GunItemState, read_attachment_id_from_stack, write_ammo_id_to_stack,
    write_attachment_id_to_stack, write_gun_request,
};
use crate::gun_fsm::reload_bolt::effective_max_ammo;
use crate::gunpack::ResourceId;
use crate::gunpack::item_data::AttachmentType;
use crate::gunpack::recipes::{GunSmithTableRecipe, IngredientSpec};
use crate::gunpack::store::GunPackStore;
use crate::runtime::TaczRuntime;

pub const ATTACHMENT_TYPES: [AttachmentType; 6] = [
    AttachmentType::Scope,
    AttachmentType::Muzzle,
    AttachmentType::Stock,
    AttachmentType::Grip,
    AttachmentType::Laser,
    AttachmentType::ExtendedMag,
];

pub fn type_from_index(i: u8) -> Option<AttachmentType> {
    ATTACHMENT_TYPES.iter().copied().find(|t| *t as u8 == i)
}

/// Whether `attachment` of `kind` fits `gun` (built-in OEM attachment, or gun data slot types
/// plus the pack's allow tag). Note: TaCZ 1.2.0 `exclusive_attachments` overrides stats for specific
/// attachments on a gun and does not block other tag-allowed attachments.
pub fn fits(store: &GunPackStore, gun: &ResourceId, attachment: &ResourceId, kind: AttachmentType) -> bool {
    let Some(data) = store.get_gun_data(gun) else {
        return false;
    };
    if data
        .builtin_attachments
        .get(&kind)
        .is_some_and(|entry| entry.contains(attachment))
    {
        return true;
    }
    data.allow_attachment_types.contains(&kind)
        && store.attachments_index.get(attachment).is_some_and(|i| i.attachment_type == kind)
        && store.allow_attachment_tags.check_attachment_allowed(gun, attachment)
}

/// The recipes use Forge's common tags, which vanilla does not define: these are their vanilla members.
fn vanilla_members(tag: &str) -> &'static [&'static str] {
    match tag {
        "dusts/glowstone" => &["minecraft:glowstone_dust"],
        "dusts/redstone" => &["minecraft:redstone"],
        "gems/amethyst" => &["minecraft:amethyst_shard"],
        "gems/diamond" => &["minecraft:diamond"],
        "gems/lapis" => &["minecraft:lapis_lazuli"],
        "gems/quartz" => &["minecraft:quartz"],
        "glass" => &["minecraft:glass", "minecraft:tinted_glass"],
        "gunpowder" => &["minecraft:gunpowder"],
        "ingots/copper" => &["minecraft:copper_ingot"],
        "ingots/gold" => &["minecraft:gold_ingot"],
        "ingots/iron" => &["minecraft:iron_ingot"],
        "ingots/netherite" => &["minecraft:netherite_ingot"],
        "leather" => &["minecraft:leather"],
        "nuggets/iron" => &["minecraft:iron_nugget"],
        "rods/blaze" => &["minecraft:blaze_rod"],
        "rods/wooden" => &["minecraft:stick"],
        _ => &[],
    }
}

const COMMON_TAGS: [&str; 16] = [
    "dusts/glowstone", "dusts/redstone", "gems/amethyst", "gems/diamond",
    "gems/lapis", "gems/quartz", "glass", "gunpowder", "ingots/copper",
    "ingots/gold", "ingots/iron", "ingots/netherite", "leather",
    "nuggets/iron", "rods/blaze", "rods/wooden",
];

/// `(common tag, item)`; item keys can only be asked for during registration.
static VANILLA_KEYS: std::sync::OnceLock<Vec<(&'static str, ItemKey)>> = std::sync::OnceLock::new();

pub fn register_materials(r: &mut dyn mod_api::Registrar) {
    let keys = COMMON_TAGS
        .iter()
        .flat_map(|tag| vanilla_members(tag).iter().map(move |name| (*tag, *name)))
        .map(|(tag, name)| (tag, r.item_key(name)))
        .collect();
    let _ = VANILLA_KEYS.set(keys);
}

/// One item of the ingredient to picture, a different one each `turn`.
pub fn representative_item(host: &dyn mod_api::Host, spec: &IngredientSpec, turn: usize) -> Option<ItemKey> {
    match spec {
        IngredientSpec::Item { item } => host.item_key(&Identifier::parse(item).ok()?),
        IngredientSpec::Tag { tag } => {
            let path = tag.split_once(':')?.1;
            let known: Vec<ItemKey> = VANILLA_KEYS
                .get()
                .map(|keys| keys.iter().filter(|(t, _)| *t == path).map(|(_, k)| *k).collect())
                .unwrap_or_default();
            if let Some(key) = known.get(turn % known.len().max(1)) {
                return Some(*key);
            }
            // A vanilla tag such as `minecraft:logs`.
            let name = match path {
                "logs" => "minecraft:oak_log",
                "planks" => "minecraft:oak_planks",
                "wool" => "minecraft:white_wool",
                other => return host.item_key(&Identifier::parse(&format!("minecraft:{other}")).ok()?),
            };
            host.item_key(&Identifier::parse(name).ok()?)
        }
        IngredientSpec::Raw(_) => None,
    }
}

pub fn ingredient_matches(host: &dyn mod_api::Host, item: ItemKey, spec: &IngredientSpec) -> bool {
    match spec {
        IngredientSpec::Tag { tag } => {
            VANILLA_KEYS
                .get()
                .is_some_and(|keys| keys.iter().any(|(t, key)| tag.split_once(':').is_some_and(|(_, path)| path == *t) && *key == item))
                || Identifier::parse(tag)
                    .ok()
                    .and_then(|id| host.tags().key(&id))
                    .and_then(|key| host.tags().is_in_tag(item, key))
                    .unwrap_or(false)
        }
        IngredientSpec::Item { item: name } => Identifier::parse(name).ok().and_then(|id| host.item_key(&id)) == Some(item),
        IngredientSpec::Raw(_) => false,
    }
}

impl TaczRuntime {
    fn give_attachment(&self, host: &mut dyn ServerHost, player: PlayerRef, id: &ResourceId) {
        if let Some(key) = self.attachment_key.get().copied()
            && let Some(mut stack) = ItemStack::new(key, 1)
        {
            write_attachment_id_to_stack(Some(host), &mut stack, id);
            let _ = player.give_stack(host, stack);
        }
    }

    fn give_ammo(&self, host: &mut dyn ServerHost, player: PlayerRef, ammo: &ResourceId, mut count: u32) {
        let Some(key) = self.ammo_key.get().copied() else { return };
        let size = self
            .store
            .load_full()
            .ammo_index
            .get(ammo)
            .map_or(64, |i| i.stack_size.clamp(1, 64));
        while count > 0 {
            let n = count.min(size);
            let Some(mut stack) = ItemStack::new(key, n) else { return };
            write_ammo_id_to_stack(Some(host), &mut stack, ammo);
            let _ = player.give_stack(host, stack);
            count -= n;
        }
    }

    /// Writes the changed gun back, returning rounds that no longer fit its magazine.
    fn store_gun(&self, host: &mut dyn ServerHost, player: PlayerRef, mut stack: ItemStack, mut item: GunItemState) {
        let store = self.store.load_full();
        let Some(data) = store.get_gun_data(&item.gun_id) else { return };
        let max = effective_max_ammo(data, &item, Some(&store));
        if item.ammo_count > max {
            let extra = item.ammo_count - max;
            item.ammo_count = max;
            if !self.ammo_is_free(host, player) {
                self.give_ammo(host, player, &data.ammo, extra);
            }
        }
        item.write_to_stack(Some(host), &mut stack, max);
        if let Some(l) = host.living(player.entity()) {
            let _ = l.set_hand_item(host, Hand::Main, Some(stack));
        }
    }

    fn held_state(&self, host: &dyn ServerHost, player: PlayerRef) -> Option<(ItemStack, GunItemState)> {
        let stack = self.held_gun(host, player)?;
        let item = GunItemState::read_from_stack(&stack)?;
        Some((stack, item))
    }

    /// Installs an attachment from inventory `slot`, or (creative, `virtual_id`) out of nothing.
    pub fn refit(
        &self,
        host: &mut dyn ServerHost,
        player: PlayerRef,
        kind: AttachmentType,
        slot: Option<u32>,
        virtual_id: Option<ResourceId>,
    ) {
        let Some((stack, mut item)) = self.held_state(host, player) else { return };
        if item.attachment_lock {
            return;
        }
        let store = self.store.load_full();
        let (id, source) = if let Some(id) = virtual_id {
            // Match `ClientMessageInstallVirtualAttachment.java:52-85`: allow survival players to
            // install OEM/builtin virtual attachments defined on `gun_data.builtin_attachments`.
            let is_builtin = store
                .get_gun_data(&item.gun_id)
                .and_then(|gd| gd.builtin_attachments.get(&kind))
                .is_some_and(|entry| match entry {
                    crate::gunpack::gun_data::BuiltinAttachmentEntry::Single(b) => b == &id,
                    crate::gunpack::gun_data::BuiltinAttachmentEntry::Group {
                        attachments,
                        default_attached,
                        display_attachment,
                        ..
                    } => {
                        attachments.iter().any(|b| b == &id)
                            || default_attached.as_ref() == Some(&id)
                            || display_attachment.as_ref() == Some(&id)
                    }
                });
            if !is_builtin && player.has_infinite_materials(host) != Some(true) {
                return;
            }
            (id, None)
        } else {
            let attachment_key = self.attachment_key.get().copied();
            // `slot` counts the non-empty stacks of the main inventory, as the client sees them.
            let found = player
                .inventory_slots(host)
                .unwrap_or_default()
                .into_iter()
                .filter(|(s, _)| *s < 36)
                .nth(slot.map_or(usize::MAX, |n| n as usize))
                .filter(|(_, st)| Some(st.item()) == attachment_key);
            let Some((slot, st)) = found else { return };
            let Some(id) = read_attachment_id_from_stack(&st) else { return };
            (id, Some((slot, st)))
        };
        if !fits(&store, &item.gun_id, &id, kind) {
            return;
        }
        let mut new = AttachmentStack::new(id);
        new.is_virtual = source.is_none();
        if let Some((slot, st)) = source {
            let rest = st.shrink(1);
            let _ = player.set_inventory_slot(host, slot, rest);
        }
        if let Some(old) = item.attachments.insert(kind, new)
            && !old.is_virtual
        {
            self.give_attachment(host, player, &old.attachment_id);
        }
        // Match `ClientMessageRefitGun.java:75-77` & `AbstractGunItem.java:140-179`:
        // swapping extended mag calls `dropAllAmmo`.
        if kind == AttachmentType::ExtendedMag
            && let Some(data) = store.get_gun_data(&item.gun_id)
            && !data.reload.fed_from_inventory()
        {
            let dropped = std::mem::take(&mut item.ammo_count);
            if dropped > 0 && data.reload.reload_type != crate::gunpack::gun_data::ReloadType::Fuel {
                if item.uses_dummy_ammo() {
                    item.add_dummy_ammo(dropped as i64);
                } else if !data.reload.infinite && !self.ammo_is_free(host, player) {
                    self.give_ammo(host, player, &data.ammo, dropped);
                }
            }
        }
        self.store_gun(host, player, stack, item);
    }

    pub fn remove_attachment(&self, host: &mut dyn ServerHost, player: PlayerRef, kind: AttachmentType) {
        let Some((stack, mut item)) = self.held_state(host, player) else { return };
        if item.attachment_lock {
            return;
        }
        let Some(old) = item.attachments.remove(&kind) else { return };
        let store = self.store.load_full();
        let builtin_default = store
            .get_gun_data(&item.gun_id)
            .and_then(|gd| gd.builtin_attachments.get(&kind))
            .and_then(|entry| entry.default_attachment_id());
        let is_default_builtin = builtin_default.is_some_and(|id| *id == old.attachment_id);
        if is_default_builtin && old.is_virtual {
            // Keep the weapon's built-in default attachment mounted.
            item.attachments.insert(kind, old);
            return;
        }
        if !old.is_virtual {
            self.give_attachment(host, player, &old.attachment_id);
        }
        if let Some(def_id) = builtin_default {
            let mut restored = AttachmentStack::new(def_id.clone());
            restored.is_virtual = true;
            item.attachments.insert(kind, restored);
        }
        self.store_gun(host, player, stack, item);
    }

    /// Empties the magazine (and chamber for closed-bolt / manual-action guns) matching
    /// `LivingEntityUnload.java:23-49` and `GunAmmoUnloadHelper.java:24-84`.
    pub fn unload_ammo(&self, host: &mut dyn ServerHost, player: PlayerRef) {
        let Some((stack, mut item)) = self.held_state(host, player) else { return };
        let store = self.store.load_full();
        let Some(data) = store.get_gun_data(&item.gun_id) else { return };
        let entity = player.entity();
        let is_alive = host
            .living(entity)
            .and_then(|l| l.health(host))
            .is_none_or(|hp| hp > 0.0);
        let is_spectator = player.is_spectator(host).unwrap_or(false);
        let is_sprinting = entity.is_sprinting(host).unwrap_or(false);
        let now_ms = crate::runtime::now_millis();
        let rpm = crate::gun_fsm::attachment_cache::AttachmentCacheProperty::recompute(
            data, &item, &store, None,
        )
        .map_or(data.rpm.max(1), |c| c.rpm.max(1));
        let allowed = self.shooters.lock().ok().is_some_and(|shooters| {
            let state = shooters.get(&player).cloned().unwrap_or_default();
            can_unload_ammo(now_ms, rpm, is_alive, is_spectator, is_sprinting, data, &item, &state)
        });
        if !allowed {
            return;
        }
        let need_check_ammo = !self.is_creative(host, player);
        let outcome = unload_gun_item(data, &mut item, need_check_ammo, true, -1);
        match outcome {
            UnloadOutcome::Empty => return,
            UnloadOutcome::Discarded(_) | UnloadOutcome::RefundedDummy(_) => {}
            UnloadOutcome::RefundInventory { ammo_id, count } => {
                self.give_ammo(host, player, &ammo_id, count);
            }
        }
        let gun_id_str = item.gun_id.to_string();
        self.store_gun(host, player, stack, item);
        if let Some(net) = self.payloads.get() {
            let _ = net.s2c_gun_unload.send(
                host,
                player,
                &crate::network::sync_packets::ServerMessageGunUnload {
                    entity_id: entity.id() as i32,
                    gun_id: gun_id_str,
                },
            );
        }
    }

    /// Takes the recipe's materials and hands over the result; creative players pay nothing.
    pub fn craft(&self, host: &mut dyn ServerHost, player: PlayerRef, recipe: &ResourceId) {
        let store = self.store.load_full();
        let Some(recipe) = store.recipes.get(recipe) else { return };
        let Some(id) = recipe.result.id.clone() else { return };
        if player.has_infinite_materials(host) != Some(true) && !self.take_materials(host, player, recipe) {
            return;
        }
        match recipe.result.result_type.as_str() {
            "gun" => {
                if let Some(key) = self.gun_key.get().copied()
                    && let Some(mut stack) = ItemStack::new(key, 1)
                {
                    write_gun_request(Some(host), &mut stack, &id);
                    let _ = player.give_stack(host, stack);
                }
            }
            "ammo" => self.give_ammo(host, player, &id, recipe.result.count),
            "attachment" => self.give_attachment(host, player, &id),
            _ => {}
        }
    }

    /// Removes the materials only when all of them are there.
    fn take_materials(&self, host: &mut dyn ServerHost, player: PlayerRef, recipe: &GunSmithTableRecipe) -> bool {
        let slots = player.inventory_slots(host).unwrap_or_default();
        let mut used: Vec<u32> = vec![0; slots.len()];
        for material in &recipe.materials {
            let mut need = material.count;
            for (i, (_, stack)) in slots.iter().enumerate() {
                if need == 0 {
                    break;
                }
                let left = stack.count() - used[i];
                if left == 0 || !ingredient_matches(host, stack.item(), &material.item) {
                    continue;
                }
                let n = need.min(left);
                need -= n;
                used[i] += n;
            }
            if need > 0 {
                return false;
            }
        }
        for ((slot, stack), n) in slots.into_iter().zip(used) {
            if n > 0 {
                let rest = stack.shrink(n);
                let _ = player.set_inventory_slot(host, slot, rest);
            }
        }
        true
    }
}

/// Outcome of unloading ammo from a gun via [`unload_gun_item`] (`GunAmmoUnloadHelper.java:24-84`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum UnloadOutcome {
    /// Neither magazine nor chamber held a round to unload.
    Empty,
    /// Rounds removed without refund (creative/no-check, infinite reload, or `ReloadType::Fuel`).
    Discarded(u32),
    /// Rounds returned to the gun's `dummy_ammo` pool.
    RefundedDummy(u32),
    /// Rounds to return to the player's inventory / ammo boxes.
    RefundInventory { ammo_id: ResourceId, count: u32 },
}

/// Server-side unload eligibility guards matching `LivingEntityUnload.java:23-49`.
#[allow(clippy::too_many_arguments)]
pub fn can_unload_ammo(
    now_ms: i64,
    rpm: u32,
    is_alive: bool,
    is_spectator: bool,
    is_sprinting: bool,
    gun_data: &crate::gunpack::gun_data::GunData,
    item: &GunItemState,
    state: &crate::gun_fsm::shooter_state::ShooterState,
) -> bool {
    let can_unload = !gun_data.reload.infinite
        && gun_data.reload.reload_type != crate::gunpack::gun_data::ReloadType::Fuel
        && gun_data.reload.reload_type != crate::gunpack::gun_data::ReloadType::Inventory
        && (gun_data.script.is_none() || gun_data.allow_ammo_unload);
    if !is_alive
        || is_spectator
        || !can_unload
        || state.reload_state.is_reloading()
        || state.is_bolting
        || state.melee_prep_ticks >= 0
        || state.is_aiming
        || state.aiming_progress > 0.0
        || state.sprint_time_s > 0.0
        || is_sprinting
    {
        return false;
    }
    if crate::gun_fsm::shoot::get_draw_cooldown_ms(now_ms, gun_data, state) > 0
        || crate::gun_fsm::shoot::get_shoot_cooldown_ms_with_heat(now_ms, gun_data, rpm.max(1), item, state) > 0
        || crate::gun_fsm::aux_actions::get_melee_cooldown_ms(now_ms, gun_data, state) > 0
    {
        return false;
    }
    true
}

/// Removes up to `amount` (`-1` = all) rounds from the magazine and optionally unloads the
/// chambered round on non-open-bolt firearms (`GunAmmoUnloadHelper.java:24-84`).
pub fn unload_gun_item(
    gun_data: &crate::gunpack::gun_data::GunData,
    item: &mut GunItemState,
    need_check_ammo: bool,
    unload_barrel: bool,
    amount: i32,
) -> UnloadOutcome {
    if amount < -1 || gun_data.reload.fed_from_inventory() {
        return UnloadOutcome::Empty;
    }
    let mag = item.ammo_count;
    let take_mag = if amount == -1 {
        mag
    } else {
        mag.min(amount.max(0) as u32)
    };
    let take_barrel = unload_barrel
        && gun_data.bolt != crate::gunpack::gun_data::BoltType::OpenBolt
        && item.has_bullet_in_barrel;
    let total = take_mag + u32::from(take_barrel);
    if total == 0 {
        return UnloadOutcome::Empty;
    }
    if take_mag > 0 {
        item.ammo_count = mag - take_mag;
    }
    if take_barrel {
        item.has_bullet_in_barrel = false;
    }
    let should_refund = need_check_ammo
        && !gun_data.reload.infinite
        && gun_data.reload.reload_type != crate::gunpack::gun_data::ReloadType::Fuel;
    if !should_refund {
        return UnloadOutcome::Discarded(total);
    }
    if item.uses_dummy_ammo() {
        item.add_dummy_ammo(total as i64);
        return UnloadOutcome::RefundedDummy(total);
    }
    UnloadOutcome::RefundInventory {
        ammo_id: gun_data.ammo.clone(),
        count: total,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gun_fsm::shooter_state::{ReloadState, ShooterState};
    use crate::gunpack::jsonc::from_jsonc_str;

    fn closed_bolt_gun(reload_type: &str) -> crate::gunpack::gun_data::GunData {
        from_jsonc_str(&format!(
            r#"{{
                "ammo": "tacz:556x45",
                "ammo_amount": 30,
                "bolt": "closed_bolt",
                "rpm": 600,
                "bullet": {{ "damage": 8.0, "speed": 200 }},
                "reload": {{
                    "type": "{reload_type}",
                    "feed": {{ "empty": 1.0, "tactical": 0.8 }},
                    "cooldown": {{ "empty": 1.2, "tactical": 1.0 }}
                }},
                "melee": {{
                    "distance": 2.5,
                    "cooldown": 0.6,
                    "default": {{ "cooldown": 0.2 }}
                }}
            }}"#
        ))
        .unwrap()
    }

    #[test]
    fn unload_guards_match_living_entity_unload() {
        let gun = closed_bolt_gun("magazine");
        let item = GunItemState::new_for_gun(ResourceId::parse("tacz:m4a1").unwrap(), &gun);
        let base = ShooterState::default();
        assert!(can_unload_ammo(5_000, 600, true, false, false, &gun, &item, &base));
        // Dead, spectator, sprinting.
        assert!(!can_unload_ammo(5_000, 600, false, false, false, &gun, &item, &base));
        assert!(!can_unload_ammo(5_000, 600, true, true, false, &gun, &item, &base));
        assert!(!can_unload_ammo(5_000, 600, true, false, true, &gun, &item, &base));
        // Aiming / aiming_progress / sprint_time / reloading / bolting / melee prep.
        let mut st = base.clone();
        st.is_aiming = true;
        assert!(!can_unload_ammo(5_000, 600, true, false, false, &gun, &item, &st));
        let mut st = base.clone();
        st.aiming_progress = 0.05;
        assert!(!can_unload_ammo(5_000, 600, true, false, false, &gun, &item, &st));
        let mut st = base.clone();
        st.sprint_time_s = 0.05;
        assert!(!can_unload_ammo(5_000, 600, true, false, false, &gun, &item, &st));
        let mut st = base.clone();
        st.reload_state = ReloadState::TacticalReloadFeeding;
        assert!(!can_unload_ammo(5_000, 600, true, false, false, &gun, &item, &st));
        let mut st = base.clone();
        st.is_bolting = true;
        assert!(!can_unload_ammo(5_000, 600, true, false, false, &gun, &item, &st));
        let mut st = base.clone();
        st.melee_prep_ticks = 0;
        assert!(!can_unload_ammo(5_000, 600, true, false, false, &gun, &item, &st));
        // Shoot cooldown & melee cooldown.
        let mut st = base.clone();
        st.shoot_timestamp = 4_980;
        assert!(!can_unload_ammo(5_000, 600, true, false, false, &gun, &item, &st));
        let mut st = base.clone();
        st.melee_timestamp = 4_500;
        assert!(!can_unload_ammo(5_000, 600, true, false, false, &gun, &item, &st));
        // Inventory-fed, fuel, infinite, and scripted guns without `allow_ammo_unload` cannot unload (`CommonGunIndex.java:157-164`).
        let inv_gun = closed_bolt_gun("inventory");
        assert!(!can_unload_ammo(5_000, 600, true, false, false, &inv_gun, &item, &base));
        let fuel_gun = closed_bolt_gun("fuel");
        assert!(!can_unload_ammo(5_000, 600, true, false, false, &fuel_gun, &item, &base));
        let mut inf_gun = gun.clone();
        inf_gun.reload.infinite = true;
        assert!(!can_unload_ammo(5_000, 600, true, false, false, &inf_gun, &item, &base));
        let mut scripted_gun = gun.clone();
        scripted_gun.script = Some(ResourceId::parse("tacz:custom_logic").unwrap());
        scripted_gun.allow_ammo_unload = false;
        assert!(!can_unload_ammo(5_000, 600, true, false, false, &scripted_gun, &item, &base));
        scripted_gun.allow_ammo_unload = true;
        assert!(can_unload_ammo(5_000, 600, true, false, false, &scripted_gun, &item, &base));
    }

    #[test]
    fn unload_handles_barrel_fuel_and_dummy_ammo() {
        // Closed bolt with chambered round only -> unloads 1.
        let gun = closed_bolt_gun("magazine");
        let mut item = GunItemState::new_for_gun(ResourceId::parse("tacz:m4a1").unwrap(), &gun);
        item.ammo_count = 0;
        item.has_bullet_in_barrel = true;
        assert_eq!(
            unload_gun_item(&gun, &mut item, true, true, -1),
            UnloadOutcome::RefundInventory {
                ammo_id: ResourceId::parse("tacz:556x45").unwrap(),
                count: 1,
            }
        );
        assert!(!item.has_bullet_in_barrel);

        // Open bolt ignores chambered flag.
        let mut open_gun = gun.clone();
        open_gun.bolt = crate::gunpack::gun_data::BoltType::OpenBolt;
        let mut open_item = GunItemState::new_for_gun(ResourceId::parse("tacz:uzi").unwrap(), &open_gun);
        open_item.ammo_count = 0;
        open_item.has_bullet_in_barrel = true;
        assert_eq!(unload_gun_item(&open_gun, &mut open_item, true, true, -1), UnloadOutcome::Empty);
        assert!(open_item.has_bullet_in_barrel);

        // Fuel discards instead of refunding.
        let fuel_gun = closed_bolt_gun("fuel");
        let mut fuel_item = GunItemState::new_for_gun(ResourceId::parse("tacz:flamer").unwrap(), &fuel_gun);
        fuel_item.ammo_count = 10;
        fuel_item.has_bullet_in_barrel = false;
        assert_eq!(unload_gun_item(&fuel_gun, &mut fuel_item, true, true, -1), UnloadOutcome::Discarded(10));
        assert_eq!(fuel_item.ammo_count, 0);

        // Dummy ammo refunds into dummy_ammo (even when dummy_ammo was drained to 0 with max_dummy_ammo > 0).
        let mut dummy_item = GunItemState::new_for_gun(ResourceId::parse("tacz:m4a1").unwrap(), &gun);
        dummy_item.ammo_count = 12;
        dummy_item.has_bullet_in_barrel = true;
        dummy_item.dummy_ammo = 0;
        dummy_item.max_dummy_ammo = 10;
        assert_eq!(
            unload_gun_item(&gun, &mut dummy_item, true, true, -1),
            UnloadOutcome::RefundedDummy(13)
        );
        assert_eq!(dummy_item.ammo_count, 0);
        assert!(!dummy_item.has_bullet_in_barrel);
        assert_eq!(dummy_item.dummy_ammo, 10); // capped at max_dummy_ammo
    }
}
