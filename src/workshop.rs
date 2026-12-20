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
        // Match `ClientMessageRefitGun.java:75-77`: swapping extended mag calls `dropAllAmmo`.
        if kind == AttachmentType::ExtendedMag
            && let Some(data) = store.get_gun_data(&item.gun_id)
        {
            let dropped = std::mem::take(&mut item.ammo_count);
            if dropped > 0 && !data.reload.infinite && !self.ammo_is_free(host, player) {
                self.give_ammo(host, player, &data.ammo, dropped);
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

    /// Empties the magazine back into the inventory.
    pub fn unload_ammo(&self, host: &mut dyn ServerHost, player: PlayerRef) {
        let Some((stack, mut item)) = self.held_state(host, player) else { return };
        let store = self.store.load_full();
        let Some(data) = store.get_gun_data(&item.gun_id) else { return };
        if !data.allow_ammo_unload {
            return;
        }
        let count = std::mem::take(&mut item.ammo_count);
        if count == 0 {
            return;
        }
        if !data.reload.infinite && !self.is_creative(host, player) {
            self.give_ammo(host, player, &data.ammo, count);
        }
        self.store_gun(host, player, stack, item);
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
