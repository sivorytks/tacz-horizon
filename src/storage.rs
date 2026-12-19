//! TaCZ's ammo storage blocks (`AmmoStorageBlock`, GPL-3.0): up to 27 kinds of ammunition in one
//! block, which keeps them when broken. Capacity is counted in stacks.

use mod_api::{
    BlockPart, BlockState, Compound, Hand, Host, ItemKey, ItemStack, LevelHost, PlayerRef, ServerHost,
    StateForPlacementEvent, Tag,
};

use crate::ammo_box::BoxData;
use crate::gun_fsm::item_state::{read_ammo_id_from_stack, write_ammo_id_to_stack};
use crate::gunpack::ResourceId;
use crate::gunpack::store::GunPackStore;
use crate::workbench::FACINGS;

/// Block ids with their capacity in stacks.
pub const STORAGES: [(&str, u32); 3] =
    [("tacz:ammo_storage", 216), ("tacz:ammo_storage_gold", 432), ("tacz:ammo_storage_diamond", 864)];
pub const MAX_TYPES: usize = 27;
const ENTRIES: &str = "Entries";

pub const OP_FILL_BOX: u8 = 0;
pub const OP_UNLOAD_BOX: u8 = 1;
pub const OP_TAKE: u8 = 2;
pub const OP_DEPOSIT: u8 = 3;

/// The tier and facing of a storage block's state name.
pub fn parse(state: &str) -> Option<(usize, usize)> {
    let (block, rest) = state.split_once('[').unwrap_or((state, ""));
    let tier = STORAGES.iter().position(|s| s.0 == block)?;
    let facing = FACINGS.iter().position(|f| rest.contains(&format!("facing={f}"))).unwrap_or(2);
    Some((tier, facing))
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Contents(pub Vec<(ResourceId, u32)>);

impl Contents {
    pub fn used_stacks(&self, stack_size: impl Fn(&ResourceId) -> u32) -> u32 {
        self.0.iter().map(|(id, n)| n.div_ceil(stack_size(id).max(1))).sum()
    }

    /// Puts in as much of `n` as fits, returning that much.
    pub fn insert(&mut self, ammo: &ResourceId, n: u32, stack_size: impl Fn(&ResourceId) -> u32, capacity: u32) -> u32 {
        let size = stack_size(ammo).max(1);
        let at = self.0.iter().position(|(id, _)| id == ammo);
        if at.is_none() && self.0.len() >= MAX_TYPES {
            return 0;
        }
        let held = at.map_or(0, |i| self.0[i].1);
        let open = held.div_ceil(size) * size - held;
        let room = open + capacity.saturating_sub(self.used_stacks(&stack_size)) * size;
        let put = n.min(room);
        match at {
            Some(i) => self.0[i].1 += put,
            None if put > 0 => self.0.push((ammo.clone(), put)),
            None => {}
        }
        put
    }

    pub fn extract(&mut self, ammo: &ResourceId, n: u32) -> u32 {
        let Some(i) = self.0.iter().position(|(id, _)| id == ammo) else { return 0 };
        let got = n.min(self.0[i].1);
        self.0[i].1 -= got;
        if self.0[i].1 == 0 {
            self.0.remove(i);
        }
        got
    }

    pub fn read(data: &Compound) -> Self {
        let Some(Tag::List(list)) = data.get(&ENTRIES.into()) else { return Self::default() };
        let entry = |tag: &Tag| {
            let Tag::Compound(e) = tag else { return None };
            let Some(Tag::String(id)) = e.get(&"AmmoId".into()) else { return None };
            let Some(Tag::Int(count)) = e.get(&"Count".into()) else { return None };
            Some((ResourceId::parse(&id.to_string_lossy()).ok()?, u32::try_from(*count).ok()?))
        };
        Self(list.iter().filter_map(entry).collect())
    }

    pub fn data(&self) -> Compound {
        let list = self
            .0
            .iter()
            .map(|(id, n)| {
                let mut e = Compound::new();
                e.insert("AmmoId".into(), Tag::String(id.to_string().as_str().into()));
                e.insert("Count".into(), Tag::Int((*n).min(i32::MAX as u32) as i32));
                Tag::Compound(e)
            })
            .collect();
        [(ENTRIES.into(), Tag::List(list))].into()
    }
}

pub fn stack_size(store: &GunPackStore) -> impl Fn(&ResourceId) -> u32 {
    |id| store.ammo_index.get(id).map_or(64, |i| i.stack_size.clamp(1, 64))
}

/// Gives a broken storage's drop what it held, as its custom data.
pub fn keep_contents(data: &Compound, drop: &mut ItemStack) {
    let contents = Contents::read(data);
    if !contents.0.is_empty() {
        let patch: Compound = [("minecraft:custom_data".into(), Tag::Compound(contents.data()))].into();
        let _ = drop.apply_components(&patch);
    }
}

/// Puts a placed storage item's contents back into the block.
pub fn restore(host: &mut dyn ServerHost, placer: Option<PlayerRef>, pos: [i32; 3], stack: &ItemStack) {
    let Some(patch) = stack.components() else { return };
    let Some(Tag::Compound(data)) = patch.as_nbt().get(&"minecraft:custom_data".into()) else {
        return;
    };
    let contents = Contents::read(data);
    if contents.0.is_empty() {
        return;
    }
    if let Some(level) = placer.and_then(|p| p.entity().level(host))
        && let Some(entity) = host.block_entity(level, pos)
    {
        let _ = entity.merge_data(host, contents.data());
    }
}

pub struct Request<'a> {
    pub op: u8,
    pub pos: [i32; 3],
    pub slot: usize,
    pub ammo: &'a str,
}

pub struct Keys {
    pub ammo: ItemKey,
    pub boxed: ItemKey,
}

/// One action a player asked of the storage at `pos`, checked here.
pub fn serve(host: &mut dyn ServerHost, player: PlayerRef, keys: &Keys, store: &GunPackStore, request: Request<'_>) {
    let pos = request.pos;
    let near = player
        .entity()
        .position(host)
        .is_some_and(|p| (0..3).map(|k| (p[k] - f64::from(pos[k]) - 0.5).powi(2)).sum::<f64>() <= 64.0);
    if !near {
        return;
    }
    let Some(level) = player.entity().level(host) else { return };
    let Some((tier, _)) = level
        .block_state(host, pos)
        .and_then(|s| host.block_state_string(s))
        .and_then(|name| parse(&name))
    else {
        return;
    };
    let Some(entity) = host.block_entity(level, pos) else { return };
    let Some(data) = entity.data(host) else { return };
    let mut contents = Contents::read(&data);
    let before = contents.clone();
    let capacity = STORAGES[tier].1;
    let size = stack_size(store);
    match request.op {
        OP_FILL_BOX | OP_UNLOAD_BOX => {
            let held = host.living(player.entity()).and_then(|l| l.hand_item(host, Hand::Main));
            let Some(mut stack) = held.filter(|s| s.item() == keys.boxed) else { return };
            let mut boxed = BoxData::read(&stack);
            let Some(id) = boxed.ammo.clone().filter(|_| !boxed.creative && !boxed.all_types) else { return };
            if request.op == OP_FILL_BOX {
                let room = boxed.capacity(size(&id)).saturating_sub(boxed.count);
                boxed.count += contents.extract(&id, room);
            } else {
                let put = contents.insert(&id, boxed.count, &size, capacity);
                boxed.count -= put;
                if boxed.count == 0 {
                    boxed.ammo = None;
                }
            }
            if contents == before {
                return;
            }
            boxed.write(&mut stack);
            if let Some(living) = host.living(player.entity()) {
                let _ = living.set_hand_item(host, Hand::Main, Some(stack));
            }
        }
        OP_TAKE => {
            let Ok(id) = ResourceId::parse(request.ammo) else { return };
            let got = contents.extract(&id, size(&id));
            if got == 0 {
                return;
            }
            let Some(mut rounds) = ItemStack::new(keys.ammo, got) else { return };
            write_ammo_id_to_stack(Some(&*host as &dyn Host), &mut rounds, &id);
            if player.give_stack(host, rounds).is_err() {
                return;
            }
        }
        OP_DEPOSIT => {
            let slots = player.inventory_slots(host).unwrap_or_default();
            // The client names the slot by its place in the inventory list.
            let Some((slot, stack)) = slots.into_iter().nth(request.slot) else { return };
            if stack.item() != keys.ammo {
                return;
            }
            let Some(id) = read_ammo_id_from_stack(&stack).filter(|id| store.ammo_index.contains_key(id)) else {
                return;
            };
            let put = contents.insert(&id, stack.count(), &size, capacity);
            if put == 0 {
                return;
            }
            let rest = stack.shrink(put);
            let _ = player.set_inventory_slot(host, slot, rest);
        }
        _ => return,
    }
    if contents != before {
        let _ = entity.merge_data(host, contents.data());
    }
}

#[derive(Clone)]
pub struct StorageBlock;

#[mod_api::horizon_part]
impl BlockPart for StorageBlock {
    fn state_for_placement(&self, level: &dyn LevelHost, event: &mut StateForPlacementEvent<'_>) -> Option<Option<BlockState>> {
        let (tier, _) = parse(&level.state_string(event.state)?)?;
        // The front towards the placer.
        let facing = (((event.context.yaw / 90.0).round() as i32) + 2).rem_euclid(4) as usize;
        level.block_state_id(&format!("{}[facing={}]", STORAGES[tier].0, FACINGS[facing])).map(Some)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn capacity_is_counted_in_stacks() {
        let (a, b) = (ResourceId::parse("tacz:a").unwrap(), ResourceId::parse("tacz:b").unwrap());
        let size = |_: &ResourceId| 10;
        let mut c = Contents::default();
        assert_eq!(c.insert(&a, 15, size, 3), 15);
        assert_eq!(c.insert(&b, 25, size, 3), 10);
        assert_eq!(c.insert(&a, 25, size, 3), 5);
        assert_eq!(c.used_stacks(size), 3);
        assert_eq!(Contents::read(&c.data()), c);
        assert_eq!(c.extract(&b, 99), 10);
        assert_eq!(c.0.len(), 1);
    }
}
