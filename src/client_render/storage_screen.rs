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
/// Last S2C-synced contents for an ammo storage block (`ID_S2C_AMMO_STORAGE_CONTENTS`).
static SYNCED_CONTENTS: Mutex<Option<([i32; 3], Contents)>> = Mutex::new(None);
/// The screen size of the last frame, which clicks are measured against.
static SIZE: Mutex<[f32; 2]> = Mutex::new([0.0; 2]);

pub fn close() {
    if let Ok(mut open) = OPEN.lock() {
        *open = None;
    }
    if let Ok(mut synced) = SYNCED_CONTENTS.lock() {
        *synced = None;
    }
}

/// Applies an incoming `ServerMessageAmmoStorageContents` snapshot from the server.
pub fn apply_synced_contents(pos: [i32; 3], contents: Contents) {
    if let Ok(mut synced) = SYNCED_CONTENTS.lock() {
        *synced = Some((pos, contents));
    }
}

/// Returns the cached S2C snapshot for `at` if available (for client display and tests).
pub fn synced_contents(at: [i32; 3]) -> Option<Contents> {
    SYNCED_CONTENTS
        .lock()
        .ok()
        .and_then(|s| s.as_ref().filter(|(p, _)| *p == at).map(|(_, c)| c.clone()))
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
    if let Some(synced) = synced_contents(at) {
        return Some((tier, synced));
    }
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
const HEIGHT: f32 = 194.0;
const STORED_TOP: f32 = 39.0;
const CARRIED_TOP: f32 = 110.0;

/// Compact item count matching `AmmoStorageScreen.java:163-177` (`1.2k`, `3.5m`, `1b`).
pub fn format_compact_count(count: u64) -> String {
    let format_unit = |unit: u64, suffix: &str| {
        let whole = count / unit;
        let tenths = (count % unit) / (unit / 10);
        if tenths != 0 && whole < 10 {
            format!("{whole}.{tenths}{suffix}")
        } else {
            format!("{whole}{suffix}")
        }
    };
    if count >= 1_000_000_000 {
        format_unit(1_000_000_000, "b")
    } else if count >= 1_000_000 {
        format_unit(1_000_000, "m")
    } else if count >= 1_000 {
        format_unit(1_000, "k")
    } else {
        count.to_string()
    }
}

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
    // Match `AmmoStorageScreen.java:149`: stack usage left, type count right (red when full).
    let used_stacks = stored.used_stacks(stack_size(store));
    let cap_stacks = STORAGES[tier].1;
    let used = format!("{used_stacks}/{cap_stacks}");
    draw.text(&used, [o[0] + 8.0, o[1] + 18.0], 0xFF40_4040, false);
    let types_color = if stored.0.len() >= MAX_TYPES {
        0xFFAA_2F30
    } else {
        0xFF40_4040
    };
    let types_str = format!("{}/{MAX_TYPES}", stored.0.len());
    let tw = draw.text_width(&types_str);
    draw.text(&types_str, [o[0] + WIDTH - 8.0 - tw, o[1] + 18.0], types_color, false);
    // Match `AmmoStorageScreen.java:152-160`: capacity progress bar (green / amber / red).
    let fill_ratio = if cap_stacks == 0 {
        0.0
    } else {
        (used_stacks as f32 / cap_stacks as f32).clamp(0.0, 1.0)
    };
    let bar_color = if fill_ratio >= 1.0 {
        0xFFC4_5A58
    } else if fill_ratio >= 0.75 {
        0xFFD7_A744
    } else {
        0xFF65_AA4C
    };
    draw.fill([o[0] + 8.0, o[1] + 30.0, 160.0, 6.0], 0xFF37_3737);
    draw.fill([o[0] + 9.0, o[1] + 31.0, 158.0, 4.0], 0xFF77_7777);
    draw.fill([o[0] + 9.0, o[1] + 31.0, (158.0 * fill_ratio).round(), 4.0], bar_color);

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
        let label = format_compact_count(count as u64);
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compact_count_matches_ammo_storage_screen_java() {
        assert_eq!(format_compact_count(999), "999");
        assert_eq!(format_compact_count(1_250), "1.2k");
        assert_eq!(format_compact_count(12_500), "12k");
        assert_eq!(format_compact_count(3_500_000), "3.5m");
        assert_eq!(format_compact_count(1_000_000_000), "1b");
    }
}
