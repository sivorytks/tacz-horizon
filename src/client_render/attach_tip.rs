//! The attachment tooltip, as TaCZ's `ClientAttachmentItemTooltip` (GPL-3.0): what the thing does,
//! and with Shift held the guns that take it.

use std::sync::Arc;

use mod_api::{
    ClientHost, ItemKey, ItemPart, ItemStack, TooltipComponentDrawEvent, TooltipComponentEvent,
};

use crate::client_render::slot_icon::{SlotKind, dynamic_slot_sprite_id, slot_texture_for};
use crate::gun_fsm::item_state::{read_attachment_id_from_stack, write_gun_request};
use crate::gunpack::ResourceId;
use crate::gunpack::item_data::AttachmentType;
use crate::runtime::TaczRuntime;
use crate::workshop::fits;

/// Dark-gray advanced tooltip ID line matching `TooltipEvent.java:35-37` (`F3+H`).
pub const ADVANCED_ID_TOOLTIP_COLOR: u32 = 0xFF55_5555;

/// Formats `GunId: "tacz:ak47"` / `AmmoId: "..."` / `AttachmentId: "..."` / `BlockId: "..."`.
#[inline]
pub fn format_advanced_id_tooltip(key: &str, id: &ResourceId) -> String {
    format!("{key}: \"{id}\"")
}

const PER_ROW: usize = 16;

#[derive(Clone)]
pub struct AttachmentTip {
    pub runtime: Arc<TaczRuntime>,
    pub gun_key: ItemKey,
}

struct Tip {
    lines: Vec<(String, u32)>,
    guns: Vec<ResourceId>,
}

fn tr(host: &dyn ClientHost, key: &str) -> String {
    host.translate(key).or_else(|| crate::gunpack::lang::translate(key)).unwrap_or_else(|| key.to_owned())
}

fn shift(host: &dyn ClientHost) -> bool {
    host.is_key_down("key.keyboard.left.shift") || host.is_key_down("key.keyboard.right.shift")
}

impl AttachmentTip {
    fn tip(&self, host: &dyn ClientHost, stack: &ItemStack) -> Option<Tip> {
        let id = read_attachment_id_from_stack(stack)?;
        let store = self.runtime.store.load_full();
        let index = store.attachments_index.get(&id)?;
        let kind = index.attachment_type;
        let mut lines = Vec::new();
        if let Ok(cr) = self.runtime.client_render.lock() {
            if let Some(display) = cr.assets.attachment_displays.get(&index.display)
                && kind == AttachmentType::Scope
                && !display.zoom.is_empty()
            {
                let zoom: Vec<String> = display.zoom.iter().map(|z| format!("x{z}")).collect();
                lines.push((tr(host, "tooltip.tacz.attachment.zoom").replace("%s", &zoom.join(", ")), 0xFFFF_AA00));
            }
        }
        let mut guns: Vec<(i32, ResourceId)> = store
            .guns_index
            .iter()
            .filter(|(gun, _)| fits(&store, gun, &id, kind))
            .map(|(gun, i)| (i.sort as i32, gun.clone()))
            .collect();
        guns.sort();
        Some(Tip { lines, guns: guns.into_iter().map(|(_, g)| g).collect() })
    }
}

#[mod_api::horizon_part]
impl ItemPart for AttachmentTip {
    fn tooltip_component(&self, host: &dyn ClientHost, event: &mut TooltipComponentEvent<'_>) -> Option<[f32; 2]> {
        let tip = self.tip(host, event.stack)?;
        // The API cannot measure text here; six pixels a letter covers the game's font.
        let width = |s: &str| s.chars().count() as f32 * 6.0;
        let mut w = tip.lines.iter().map(|l| width(&l.0)).fold(0.0, f32::max);
        let mut h = tip.lines.len() as f32 * 10.0;
        if shift(host) {
            w = w.max(width(&tr(host, "tooltip.tacz.attachment.yaw.support")) + 4.0);
            w = w.max(tip.guns.len().min(PER_ROW) as f32 * 16.0 + 4.0);
            h += 15.0 + tip.guns.len().div_ceil(PER_ROW).max(1) as f32 * 18.0;
        } else {
            w = w.max(width(&tr(host, "tooltip.tacz.attachment.yaw.shift")));
            h += 10.0;
        }
        Some([w, h])
    }

    fn tooltip_component_draw(&self, host: &dyn ClientHost, event: &mut TooltipComponentDrawEvent<'_>) {
        let Some(tip) = self.tip(host, event.stack) else { return };
        let [x, mut y] = event.origin;
        for (line, colour) in &tip.lines {
            event.draw.text(line, [x, y], *colour, true);
            y += 10.0;
        }
        if !shift(host) {
            event.draw.text(&tr(host, "tooltip.tacz.attachment.yaw.shift"), [x, y + 2.0], 0xFF9E_9E9E, true);
            return;
        }
        event.draw.fill([x, y + 1.0, event.size[0], 11.0], 0x8F00_B0FF);
        event.draw.text(&tr(host, "tooltip.tacz.attachment.yaw.support"), [x + 2.0, y + 3.0], 0xFFE3_F2FD, true);
        let store = self.runtime.store.load_full();
        let Ok(cr) = self.runtime.client_render.lock() else { return };
        for (i, gun) in tip.guns.iter().enumerate() {
            let Some(mut stack) = ItemStack::new(self.gun_key, 1) else { continue };
            write_gun_request(Some(host), &mut stack, gun);
            let at = [x + (i % PER_ROW) as f32 * 16.0 + 2.0, y + 15.0 + (i / PER_ROW) as f32 * 18.0];
            if let Some(sprite) = slot_texture_for(SlotKind::Gun, &stack, &store, &cr).map(|t| dynamic_slot_sprite_id(&t))
                && let Some(&(w, h)) = cr.hud_texture_dims.get(&sprite)
            {
                event.draw.sprite(&sprite, [0.0, 0.0, w as f32, h as f32], [at[0], at[1], 16.0, 16.0], None);
            }
        }
    }
}
