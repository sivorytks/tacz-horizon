//! The ammo storage screen: what the block holds above, the player's loose ammunition below. A click
//! takes a stack out or puts one in (TaCZ's `AmmoStorageScreen`, without a cursor to carry it on).

use std::sync::Mutex;

use mod_api::{ClientHost, DrawContext, ItemStack, Text};

use super::ClientRenderState;
use super::slot_icon::{SlotKind, dynamic_slot_sprite_id, ensure_slot_uploaded, slot_texture_for};
use crate::gun_fsm::item_state::{read_ammo_id_from_stack, write_ammo_id_to_stack};
use crate::gunpack::ResourceId;
use crate::gunpack::store::GunPackStore;
use crate::storage::{Contents, Keys, MAX_TYPES, STORAGES, parse, stack_size};

static OPEN: Mutex<Option<[i32; 3]>> = Mutex::new(None);
/// The screen size of the last frame, which clicks are measured against.
static SIZE: Mutex<[f32; 2]> = Mutex::new([0.0; 2]);

pub fn close() {
    if let Ok(mut open) = OPEN.lock() {
        *open = None;
    }
}

fn pos() -> Option<[i32; 3]> {
    OPEN.lock().ok().and_then(|open| *open)
}

pub fn active(host: &dyn ClientHost) -> bool {
    host.mod_screen() == Some(crate::MOD_ID) && pos().is_some()
}

pub fn open(host: &mut dyn ClientHost, at: [i32; 3], keys: &Keys, store: &GunPackStore, cr: &mut ClientRenderState) {
    cr.ensure_assets_loaded(&host.instance_dir().join("tacz"));
    for id in store.ammo_index.keys() {
        if let Some(mut stack) = ItemStack::new(keys.ammo, 1) {
            write_ammo_id_to_stack(None, &mut stack, id);
            ensure_slot_uploaded(host, SlotKind::Ammo, &stack, store, cr);
        }
    }
    if let Ok(mut open) = OPEN.lock() {
        *open = Some(at);
    }
    let _ = host.mod_screen_open(crate::MOD_ID);
}

fn contents(host: &dyn ClientHost) -> Option<(usize, Contents)> {
    let at = pos()?;
    let level = host.local_player()?.entity().level(host)?;
    let state = level.block_state(host, at)?;
    let (tier, _) = parse(&host.block_state_string(state)?)?;
    let entity = host.block_entity(level, at)?;
    Some((tier, Contents::read(&entity.data(host)?)))
}

/// The player's loose ammunition: place in the inventory list, kind and count.
fn carried(host: &dyn ClientHost, keys: &Keys) -> Vec<(usize, ResourceId, u32)> {
    host.local_player()
        .and_then(|p| p.inventory(host))
        .unwrap_or_default()
        .iter()
        .enumerate()
        .filter(|(_, s)| s.item() == keys.ammo)
        .filter_map(|(i, s)| Some((i, read_ammo_id_from_stack(s)?, s.count())))
        .collect()
}

const WIDTH: f32 = 176.0;
const HEIGHT: f32 = 186.0;
const STORED_TOP: f32 = 30.0;
const CARRIED_TOP: f32 = 102.0;

fn origin(size: [f32; 2]) -> [f32; 2] {
    [((size[0] - WIDTH) * 0.5).floor(), ((size[1] - HEIGHT) * 0.5).floor()]
}

/// The rectangle of cell `n` of the grid starting `top` under the panel's corner.
fn cell(size: [f32; 2], top: f32, n: usize) -> [f32; 4] {
    let o = origin(size);
    [o[0] + 7.0 + (n % 9) as f32 * 18.0, o[1] + top + (n / 9) as f32 * 18.0, 18.0, 18.0]
}

fn inside(rect: [f32; 4], at: [f32; 2]) -> bool {
    at[0] >= rect[0] && at[1] >= rect[1] && at[0] < rect[0] + rect[2] && at[1] < rect[1] + rect[3]
}

pub fn draw(host: &dyn ClientHost, draw: &mut dyn DrawContext, mouse: [f32; 2], keys: &Keys, store: &GunPackStore, cr: &ClientRenderState) {
    let Some((tier, stored)) = contents(host) else { return };
    let size = draw.size();
    if let Ok(mut last) = SIZE.lock() {
        *last = size;
    }
    let o = origin(size);
    draw.fill([o[0], o[1], WIDTH, HEIGHT], 0xFFC6_C6C6);
    let key = format!("block.{}", STORAGES[tier].0.replace(':', "."));
    let title = host.translate(&key).unwrap_or_else(|| "Ammo Storage".to_owned());
    draw.text(&title, [o[0] + 8.0, o[1] + 6.0], 0xFF40_4040, false);
    let used = format!("{}/{}", stored.used_stacks(stack_size(store)), STORAGES[tier].1);
    let w = draw.text_width(&used);
    draw.text(&used, [o[0] + WIDTH - 8.0 - w, o[1] + 18.0], 0xFF40_4040, false);
    draw.text(&format!("{}/{MAX_TYPES}", stored.0.len()), [o[0] + 8.0, o[1] + 18.0], 0xFF40_4040, false);

    for (top, len) in [(STORED_TOP, MAX_TYPES), (CARRIED_TOP, 36)] {
        for r in (0..len).map(|n| cell(size, top, n)) {
            draw.fill(r, 0xFF8B_8B8B);
            let lit = if inside(r, mouse) { 0xFFB8_B8B8 } else { 0xFF9A_9A9A };
            draw.fill([r[0] + 1.0, r[1] + 1.0, 16.0, 16.0], lit);
        }
    }
    let carried = carried(host, keys);
    let shown = stored.0.iter().enumerate().map(|(n, (id, count))| (cell(size, STORED_TOP, n), id, *count));
    let held = carried.iter().enumerate().map(|(n, (_, id, count))| (cell(size, CARRIED_TOP, n), id, *count));
    let mut tip = None;
    for (r, id, count) in shown.chain(held) {
        if let Some(mut stack) = ItemStack::new(keys.ammo, 1) {
            write_ammo_id_to_stack(None, &mut stack, id);
            if let Some(slot) = slot_texture_for(SlotKind::Ammo, &stack, store, cr) {
                let sprite = dynamic_slot_sprite_id(&slot);
                if let Some(&(w, h)) = cr.hud_texture_dims.get(&sprite) {
                    draw.sprite(&sprite, [0.0, 0.0, w as f32, h as f32], [r[0] + 1.0, r[1] + 1.0, 16.0, 16.0], None);
                }
            }
        }
        let label = if count >= 10_000 { format!("{}k", count / 1000) } else { count.to_string() };
        let w = draw.text_width(&label);
        draw.text(&label, [r[0] + 17.0 - w, r[1] + 10.0], 0xFFFF_FFFF, true);
        if inside(r, mouse) {
            tip = Some(format!("{} × {count}", crate::gunpack::lang::ammo_name(id.namespace(), id.path())));
        }
    }
    if let Some(tip) = tip {
        let _ = draw.gui_tooltip(&[Text::literal(tip)], mouse);
    }
}

/// What a left click at `mouse` asks of the server: block, op, inventory place and ammunition.
pub fn click(host: &dyn ClientHost, mouse: [f32; 2], keys: &Keys) -> Option<([i32; 3], u8, usize, String)> {
    let at = pos()?;
    let (_, stored) = contents(host)?;
    let size = *SIZE.lock().ok()?;
    for (n, (id, _)) in stored.0.iter().enumerate() {
        if inside(cell(size, STORED_TOP, n), mouse) {
            return Some((at, crate::storage::OP_TAKE, 0, id.to_string()));
        }
    }
    carried(host, keys)
        .iter()
        .enumerate()
        .find(|(n, _)| inside(cell(size, CARRIED_TOP, *n), mouse))
        .map(|(_, (slot, ..))| (at, crate::storage::OP_DEPOSIT, *slot, String::new()))
}
