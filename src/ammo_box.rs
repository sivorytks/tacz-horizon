//! TaCZ's ammo box (`AmmoBoxItem`, GPL-3.0): holds one kind of ammunition, is filled and emptied by
//! right-clicking in the inventory, and reloads draw from it.

use mod_api::item::menu::SlotView;
use mod_api::{Compound, ItemKey, ItemStack, Tag};

use crate::gun_fsm::item_state::{read_ammo_id_from_stack, write_ammo_id_to_stack};
use crate::gunpack::ResourceId;
use crate::gunpack::store::GunPackStore;

pub const ITEM: &str = "tacz:ammo_box";
/// What the creative boxes count as, as the HUD caps it.
const ENDLESS: u32 = 9999;
/// Default `SyncConfig.AMMO_BOX_STACK_SIZE`: stacks an iron box holds; gold holds twice, diamond thrice.
const DEFAULT_STACKS: u32 = crate::config::DEFAULT_AMMO_BOX_STACK_SIZE as u32;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct BoxData {
    pub level: u8,
    pub ammo: Option<ResourceId>,
    pub count: u32,
    pub creative: bool,
    pub all_types: bool,
}

impl BoxData {
    pub fn capacity(&self, stack_size: u32) -> u32 {
        self.capacity_with_stacks(stack_size, DEFAULT_STACKS)
    }

    pub fn capacity_with_stacks(&self, stack_size: u32, stacks_per_level: u32) -> u32 {
        stack_size * stacks_per_level.max(1) * (u32::from(self.level) + 1)
    }

    /// `AmmoBoxItem.java:175-180`.
    pub fn bar_visible(&self) -> bool {
        !self.all_types && !self.creative && self.ammo.is_some() && self.count > 0
    }

    /// `AmmoBoxItem.java:181-191`.
    pub fn bar_width(&self, stack_size: u32) -> i32 {
        let cap = self.capacity(stack_size).max(1) as f64;
        let ratio = (self.count as f64) / cap;
        (1.0 + 12.0 * ratio).min(13.0) as i32
    }

    /// `AmmoBoxItem.java:216-219`: `Mth.hsvToRgb(1/3, 1, 1)` = pure green `0x00FF00`.
    pub const fn bar_color() -> u32 {
        0x00FF00
    }

    /// `AmmoBoxItem.java:212-215`: creative ammo boxes show glint foil.
    pub fn is_foil(&self) -> bool {
        self.all_types || self.creative
    }

    /// Rounds of `ammo` the box can give.
    pub fn supplies(&self, ammo: &ResourceId) -> u32 {
        if self.all_types {
            ENDLESS
        } else if self.ammo.as_ref() != Some(ammo) {
            0
        } else if self.creative {
            if self.count > 0 { ENDLESS } else { 0 }
        } else {
            self.count
        }
    }

    /// Takes up to `n` rounds of `ammo` out, returning how many came.
    pub fn take(&mut self, ammo: &ResourceId, n: u32) -> u32 {
        let taken = n.min(self.supplies(ammo));
        if taken > 0 && !self.creative && !self.all_types {
            self.count -= taken;
            if self.count == 0 {
                self.ammo = None;
            }
        }
        taken
    }

    /// The picture, numbered as TaCZ's `tacz:ammo_statue`: open or shut per tier.
    pub fn picture(&self) -> usize {
        if self.all_types {
            return 8;
        }
        let shut = usize::from(self.ammo.is_some() && self.count > 0);
        if self.creative { 6 + shut } else { 2 * usize::from(self.level.min(2)) + shut }
    }

    pub fn name_key(&self) -> &'static str {
        match (self.all_types, self.creative, self.level) {
            (true, ..) => "item.tacz.ammo_box.all_type_creative",
            (_, true, _) => "item.tacz.ammo_box.creative",
            (_, _, 1) => "item.tacz.ammo_box.gold",
            (_, _, 2) => "item.tacz.ammo_box.diamond",
            _ => "item.tacz.ammo_box.iron",
        }
    }

    pub fn read(stack: &ItemStack) -> Self {
        let Some(patch) = stack.components() else { return Self::default() };
        let Some(Tag::Compound(data)) = patch.as_nbt().get(&"minecraft:custom_data".into()) else {
            return Self::default();
        };
        let int = |key: &str| match data.get(&key.into()) {
            Some(Tag::Int(v)) => *v,
            Some(Tag::Byte(v)) => i32::from(*v),
            _ => 0,
        };
        let ammo = match data.get(&"AmmoId".into()) {
            Some(Tag::String(raw)) => ResourceId::parse(&raw.to_string_lossy()).ok(),
            _ => None,
        };
        Self {
            level: int("Level").clamp(0, 2) as u8,
            ammo,
            count: int("AmmoCount").max(0) as u32,
            creative: int("Creative") != 0,
            all_types: int("AllTypeCreative") != 0,
        }
    }

    pub fn write(&self, stack: &mut ItemStack) {
        let mut data = Compound::new();
        data.insert("Level".into(), Tag::Int(i32::from(self.level)));
        data.insert("AmmoCount".into(), Tag::Int(self.count.min(i32::MAX as u32) as i32));
        if let Some(ammo) = &self.ammo {
            data.insert("AmmoId".into(), Tag::String(ammo.to_string().as_str().into()));
        }
        if self.creative {
            data.insert("Creative".into(), Tag::Byte(1));
        }
        if self.all_types {
            data.insert("AllTypeCreative".into(), Tag::Byte(1));
        }
        let mut name = Compound::new();
        name.insert("translate".into(), Tag::String(self.name_key().into()));
        let mut patch: Compound = [
            ("minecraft:custom_data".into(), Tag::Compound(data)),
            ("minecraft:item_name".into(), Tag::Compound(name)),
        ]
        .into_iter()
        .collect();
        if self.is_foil() {
            patch.insert("minecraft:enchantment_glint_override".into(), Tag::Byte(1));
        }
        let _ = stack.apply_components(&patch);
    }
}

/// Rounds of `ammo` in one inventory stack, loose or boxed.
pub fn rounds_in(stack: &ItemStack, loose: ItemKey, boxed: Option<ItemKey>, ammo: &ResourceId) -> u32 {
    if stack.item() == loose {
        if read_ammo_id_from_stack(stack).as_ref() == Some(ammo) { stack.count() } else { 0 }
    } else if Some(stack.item()) == boxed {
        BoxData::read(stack).supplies(ammo)
    } else {
        0
    }
}

/// A right click with the box on the cursor over `slot`: ammunition there goes in, an empty slot
/// gets a stack out. Returns whether the box did something.
pub fn click(store: &GunPackStore, loose: ItemKey, carried: &mut ItemStack, slot: &mut dyn SlotView) -> bool {
    if !slot.allow_modification() {
        return false;
    }
    let mut data = BoxData::read(carried);
    if data.all_types {
        return false;
    }
    let stack_size = |id: &ResourceId| store.ammo_index.get(id).map(|i| i.stack_size.clamp(1, 64));
    match slot.item() {
        None => {
            let Some(id) = data.ammo.clone().filter(|_| !data.creative && data.count > 0) else {
                return false;
            };
            let Some(size) = stack_size(&id) else { return false };
            let out = size.min(data.count);
            let Some(mut rounds) = ItemStack::new(loose, out) else { return false };
            write_ammo_id_to_stack(None, &mut rounds, &id);
            let name = crate::gunpack::lang::ammo_name(id.namespace(), id.path());
            let patch: Compound = [("minecraft:item_name".into(), Tag::String(name.as_str().into()))].into();
            let _ = rounds.apply_components(&patch);
            let left = slot.safe_insert(Some(rounds), out).map_or(0, |s| s.count());
            if left >= out {
                return false;
            }
            data.take(&id, out - left);
        }
        Some(there) if there.item() == loose => {
            let Some(id) = read_ammo_id_from_stack(&there) else { return false };
            if data.ammo.as_ref().is_some_and(|held| *held != id) {
                return false;
            }
            let Some(size) = stack_size(&id) else { return false };
            if data.creative {
                data.count = i32::MAX as u32;
            } else {
                let room = data.capacity(size).saturating_sub(data.count);
                let want = room.min(there.count());
                if want == 0 {
                    return false;
                }
                data.count += slot.safe_take(want, want).map_or(0, |s| s.count());
            }
            data.ammo = Some(id);
        }
        Some(_) => return false,
    }
    data.write(carried);
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    fn id(raw: &str) -> ResourceId {
        ResourceId::parse(raw).unwrap()
    }

    #[test]
    fn boxes_hold_and_give_like_tacz() {
        let nine = id("tacz:9mm");
        let mut data = BoxData { level: 2, ammo: Some(nine.clone()), count: 50, ..BoxData::default() };
        assert_eq!(data.capacity(60), 540);
        assert_eq!(data.capacity_with_stacks(60, 5), 900);
        assert!(data.bar_visible());
        assert_eq!(BoxData::bar_color(), 0x00FF00);
        assert_eq!(data.bar_width(60), 2);
        assert!(!data.is_foil());
        assert_eq!(data.picture(), 5);
        assert_eq!(data.supplies(&id("tacz:556x45")), 0);
        assert_eq!(data.take(&nine, 80), 50);
        assert!(!data.bar_visible());
        assert_eq!((data.ammo.clone(), data.count, data.picture()), (None, 0, 4));
        let mut endless = BoxData { creative: true, ammo: Some(nine.clone()), count: 1, ..BoxData::default() };
        assert!(endless.is_foil());
        assert!(!endless.bar_visible());
        assert_eq!((endless.take(&nine, 30), endless.count, endless.picture()), (30, 1, 7));
        assert!(BoxData { all_types: true, ..BoxData::default() }.is_foil());
        assert_eq!(BoxData { all_types: true, ..BoxData::default() }.supplies(&nine), ENDLESS);
    }
}
