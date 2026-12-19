//! GUI slot icons: TaCZ draws a gun/ammo item in hotbar, inventory and menus with the `slot`
//! texture of its gunpack display (a flat 2D picture) instead of a vanilla item model.
//!
//! The base item models are hidden in the `gui` display context (see `models/item/*.json`); this
//! `item_decorations` part draws the gunpack `slot` texture over the icon rectangle.

use std::sync::Arc;

use mod_api::{ClientHost, Identifier, ItemDecorationsEvent, ItemPart, ItemStack};

use crate::gun_fsm::item_state::{GunItemState, read_ammo_id_from_stack, read_attachment_id_from_stack};
use crate::gunpack::ResourceId;
use crate::client_render::ClientRenderState;
use crate::gunpack::store::GunPackStore;
use crate::runtime::TaczRuntime;

/// What kind of stack the part is attached to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SlotKind {
    Gun,
    Ammo,
    Attachment,
}

/// `item_decorations` part drawing the gunpack `slot` texture.
#[derive(Clone)]
pub struct SlotIconPart {
    pub runtime: Arc<TaczRuntime>,
    pub kind: SlotKind,
}

/// Draws one creative tab button.
pub struct TabIconPart {
    pub runtime: Arc<TaczRuntime>,
    pub kind: SlotKind,
    pub id: &'static str,
}

/// Dynamic-texture identifier for a gunpack slot texture.
pub fn dynamic_slot_sprite_id(tex_id: &ResourceId) -> String {
    let clean_path = tex_id.path().trim_start_matches('/');
    format!("tacz:slot/{}/{}", tex_id.namespace(), clean_path)
}

/// The gunpack `slot` texture for a gun or ammo stack, if its display defines one.
pub fn slot_texture_for(
    kind: SlotKind,
    stack: &ItemStack,
    store: &GunPackStore,
    cr: &ClientRenderState,
) -> Option<ResourceId> {
    let id = match kind {
        SlotKind::Gun => GunItemState::read_from_stack(stack)
            .map(|st| st.gun_id)
            .or_else(|| GunItemState::read_requested_gun_id(stack)),
        SlotKind::Attachment => read_attachment_id_from_stack(stack),
        SlotKind::Ammo => read_ammo_id_from_stack(stack),
    }?;
    slot_texture_of(kind, &id, store, cr)
}

/// The `slot` texture of the gun, attachment or ammo `id`.
fn slot_texture_of(
    kind: SlotKind,
    id: &ResourceId,
    store: &GunPackStore,
    cr: &ClientRenderState,
) -> Option<ResourceId> {
    match kind {
        SlotKind::Gun => {
            let gun_id = store.normalize_gun_id(id).unwrap_or_else(|| id.clone());
            cr.assets
                .resolve_gun_display(store, &gun_id)
                .and_then(|d| d.slot.clone())
        }
        SlotKind::Attachment => {
            let display_id = &store.attachments_index.get(id)?.display;
            cr.assets.attachment_displays.get(display_id)?.slot.clone()
        }
        SlotKind::Ammo => {
            let display_id = &store.ammo_index.get(id)?.display;
            cr.assets.ammo_displays.get(display_id)?.slot.clone()
        }
    }
}

/// Uploads (once) the slot texture of `stack`. Needs a mutable host, so it runs from the client tick.
pub fn ensure_slot_uploaded(
    host: &mut dyn ClientHost,
    kind: SlotKind,
    stack: &ItemStack,
    store: &GunPackStore,
    cr: &mut ClientRenderState,
) {
    if let Some(slot) = slot_texture_for(kind, stack, store, cr) {
        upload(host, slot, cr);
    }
}

/// Uploads the pictures of the creative tab buttons.
pub fn ensure_tab_icons_uploaded(
    host: &mut dyn ClientHost,
    store: &GunPackStore,
    cr: &mut ClientRenderState,
) {
    for (_, kind, id) in crate::registry::TAB_ICONS {
        if let Ok(id) = ResourceId::parse(id)
            && let Some(slot) = slot_texture_of(kind, &id, store, cr)
        {
            upload(host, slot, cr);
        }
    }
}

fn upload(host: &mut dyn ClientHost, slot: ResourceId, cr: &mut ClientRenderState) {
    let sprite_id = dynamic_slot_sprite_id(&slot);
    if cr.uploaded_hud_textures.contains(&sprite_id) || cr.failed_hud_textures.contains(&sprite_id)
    {
        return;
    }
    let Some(mut tex) = cr.assets.get_texture(&slot).cloned() else {
        log::warn!("[tacz] slot texture '{slot}' not found");
        cr.failed_hud_textures.insert(sprite_id);
        return;
    };
    let Ok(ident) = Identifier::parse(&sprite_id) else {
        cr.failed_hud_textures.insert(sprite_id);
        return;
    };
    // A mod's dynamic textures share 4 MiB and one atlas half; hundreds of creative-tab icons
    // must stay small or the gun's 512x512 skin finds no room.
    while tex.width > 32 || tex.height > 32 {
        tex = crate::client_render::downscale_rgba_2x(&tex);
    }
    match host.create_dynamic_texture(&ident, tex.width, tex.height, &tex.rgba) {
        Ok(()) => {
            cr.uploaded_hud_textures.insert(sprite_id.clone());
            cr.hud_texture_dims.insert(sprite_id, (tex.width, tex.height));
        }
        Err(e) => {
            log::warn!("[tacz] slot texture '{sprite_id}' upload failed: {e:?}");
            cr.failed_hud_textures.insert(sprite_id);
        }
    }
}

#[mod_api::horizon_part]
impl ItemPart for TabIconPart {
    fn item_decorations(&self, _host: &dyn ClientHost, event: &mut ItemDecorationsEvent<'_>) {
        let store = self.runtime.store.load_full();
        let Ok(cr) = self.runtime.client_render.lock() else {
            return;
        };
        let Some(slot) = ResourceId::parse(self.id)
            .ok()
            .and_then(|id| slot_texture_of(self.kind, &id, &store, &cr))
        else {
            return;
        };
        let sprite_id = dynamic_slot_sprite_id(&slot);
        if let Some(&(w, h)) = cr.hud_texture_dims.get(&sprite_id) {
            event.draw.sprite(
                &sprite_id,
                [0.0, 0.0, w as f32, h as f32],
                [event.x, event.y, 16.0, 16.0],
                None,
            );
        }
    }
}

#[mod_api::horizon_part]
impl ItemPart for SlotIconPart {
    fn item_decorations(&self, _host: &dyn ClientHost, event: &mut ItemDecorationsEvent<'_>) {
        let store = self.runtime.store.load_full();
        let Ok(cr) = self.runtime.client_render.lock() else {
            return;
        };
        let Some(slot) = slot_texture_for(self.kind, event.stack, &store, &cr) else {
            return;
        };
        let sprite_id = dynamic_slot_sprite_id(&slot);
        let Some(&(w, h)) = cr.hud_texture_dims.get(&sprite_id) else {
            return;
        };
        event.draw.sprite(
            &sprite_id,
            [0.0, 0.0, w as f32, h as f32],
            [event.x, event.y, 16.0, 16.0],
            None,
        );
        // The vanilla count was drawn under the sprite; draw it again on top.
        let count = event.stack.count();
        if count > 1 {
            let label = count.to_string();
            let width = event.draw.text_width(&label);
            event.draw.text(
                &label,
                [event.x + 17.0 - width, event.y + 9.0],
                0xFFFF_FFFF,
                true,
            );
        }
    }
}
