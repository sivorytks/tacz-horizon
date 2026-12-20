//! GUI slot icons: TaCZ draws a gun/ammo item in hotbar, inventory and menus with the `slot`
//! texture of its gunpack display (a flat 2D picture) instead of a vanilla item model.
//!
//! The base item models are hidden in the `gui` display context (see `models/item/*.json`); this
//! `item_decorations` part draws the gunpack `slot` texture over the icon rectangle.

use std::path::Path;
use std::sync::Arc;

use mod_api::{ClientHost, Identifier, ItemDecorationsEvent, ItemPart, ItemStack, SpriteSourceOutput};

use crate::gun_fsm::item_state::{GunItemState, read_ammo_id_from_stack, read_attachment_id_from_stack};
use crate::gunpack::ResourceId;
use crate::client_render::ClientRenderState;
use crate::gunpack::store::GunPackStore;
use crate::runtime::TaczRuntime;

pub const UI_ATLAS_ID: &str = "tacz:ui";
pub const SLOT_ATLAS_ID: &str = "tacz:slot_icons";
pub const SLOT_SPRITE_SOURCE_ID: &str = "tacz:gunpack_slots";

/// Static resources stitched into `tacz:ui` (`assets/tacz/atlases/ui.json`).
pub const UI_ATLAS_TEXTURES: [&str; 33] = [
    "gui/gun_smith_table",
    "gui/gun_smith_table_side",
    "gui/refit_slot",
    "gui/refit_slot_icons",
    "gui/refit_turn_page",
    "gui/refit_unload",
    "hud/fire_mode_auto",
    "hud/fire_mode_burst",
    "hud/fire_mode_semi",
    "hud/heat_bar",
    "hud/heat_base",
    "crosshair/hit/hit_marker",
    "crosshair/normal/dot_1",
    "crosshair/normal/circle_1",
    "crosshair/normal/circle_2",
    "crosshair/normal/circle_3",
    "crosshair/normal/cross_1",
    "crosshair/normal/cross_2",
    "crosshair/normal/cross_3",
    "crosshair/normal/cross_4",
    "crosshair/normal/cross_5",
    "crosshair/normal/cross_6",
    "crosshair/normal/line_1",
    "crosshair/normal/line_2",
    "crosshair/normal/line_3",
    "crosshair/normal/square_1",
    "crosshair/normal/square_2",
    "crosshair/normal/square_3",
    "crosshair/normal/square_4",
    "crosshair/normal/square_5",
    "crosshair/normal/square_6",
    "crosshair/normal/trident_1",
    "crosshair/normal/trident_2",
];

/// GUI atlas sprite id for a `tacz:ui` texture (e.g. `"gui/gun_smith_table"`).
pub fn ui_atlas_sprite_name(resource_path: &str) -> String {
    format!("tacz:gui/atlases/ui/tacz/{}", resource_path.trim_start_matches('/'))
}

/// GUI atlas sprite id for a gunpack `slot` icon in `tacz:slot_icons`.
pub fn slot_atlas_sprite_name(tex_id: &ResourceId) -> String {
    format!(
        "tacz:gui/atlases/slot_icons/{}/{}",
        tex_id.namespace(),
        tex_id.path().trim_start_matches('/'),
    )
}

/// Collects gunpack `slot` textures as `SpriteSourceOutput::Pixels` for `tacz:gunpack_slots`.
pub fn collect_atlas_slot_outputs(instance_dir: &Path) -> Vec<SpriteSourceOutput> {
    let tacz_dir = instance_dir.join("tacz");
    if !tacz_dir.is_dir() {
        return Vec::new();
    }
    let Ok(mc_version) =
        crate::gunpack::meta::Version::parse(crate::gunpack::loader::DEFAULT_MC_VERSION)
    else {
        return Vec::new();
    };
    let Ok(store) = GunPackStore::load_from_dir(&tacz_dir, &mc_version) else {
        return Vec::new();
    };
    let mut assets = crate::client_render::display_data::ClientAssetStore::default();
    assets.load_from_dir(&tacz_dir);
    let icons = assets.collect_slot_icons(&store);
    let mut outputs = Vec::with_capacity(icons.len());
    for (tex_id, tex) in icons {
        let Ok(sprite) =
            Identifier::from_parts(tex_id.namespace(), tex_id.path().trim_start_matches('/'))
        else {
            continue;
        };
        outputs.push(SpriteSourceOutput::Pixels {
            sprite,
            width: tex.width,
            height: tex.height,
            rgba: tex.rgba,
        });
    }
    outputs
}

/// Queries the stitched GUI atlas once per stitch and caches available `tacz:ui` and
/// `tacz:slot_icons` sprite coordinates so draws consume zero dynamic texture budget.
pub fn ensure_atlas_sprites_indexed(
    host: &dyn ClientHost,
    store: &GunPackStore,
    cr: &mut ClientRenderState,
) {
    if cr.atlas_sprites_indexed {
        return;
    }
    for key in UI_ATLAS_TEXTURES {
        let name = ui_atlas_sprite_name(key);
        if let Ok(ident) = Identifier::parse(&name)
            && let Some(region) = host.gui_sprite(&ident)
        {
            cr.atlas_ui_sprites
                .insert(key.to_owned(), (name, region.size[0], region.size[1]));
        }
    }
    let mut slot_ids = std::collections::BTreeSet::new();
    for id in store.guns_index.keys() {
        if let Some(slot) = cr.assets.resolve_gun_display(store, id).and_then(|d| d.slot.clone()) {
            slot_ids.insert(slot);
        }
    }
    for idx in store.ammo_index.values() {
        if let Some(slot) = cr.assets.ammo_displays.get(&idx.display).and_then(|d| d.slot.clone()) {
            slot_ids.insert(slot);
        }
    }
    for idx in store.attachments_index.values() {
        if let Some(slot) = cr
            .assets
            .attachment_displays
            .get(&idx.display)
            .and_then(|d| d.slot.clone())
        {
            slot_ids.insert(slot);
        }
    }
    for slot in slot_ids {
        let name = slot_atlas_sprite_name(&slot);
        if let Ok(ident) = Identifier::parse(&name)
            && let Some(region) = host.gui_sprite(&ident)
        {
            let key = format!("{}/{}", slot.namespace(), slot.path().trim_start_matches('/'));
            cr.atlas_slot_sprites
                .insert(key, (name, region.size[0], region.size[1]));
        }
    }
    cr.atlas_sprites_indexed = true;
}

/// Resolves a gunpack `slot` icon, preferring the stitched `tacz:slot_icons` atlas over the
/// dynamic texture fallback.
pub fn resolve_slot_sprite(
    cr: &ClientRenderState,
    slot: &ResourceId,
) -> Option<(String, u32, u32)> {
    if let Some((sprite, w, h)) = cr.slot_atlas_sprite(slot) {
        return Some((sprite.to_owned(), w, h));
    }
    let dyn_id = dynamic_slot_sprite_id(slot);
    let &(w, h) = cr.hud_texture_dims.get(&dyn_id)?;
    Some((dyn_id, w, h))
}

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
    // Already stitched directly into the GUI atlas: zero dynamic texture usage.
    if cr.slot_atlas_sprite(&slot).is_some() {
        return;
    }
    let sprite_id = dynamic_slot_sprite_id(&slot);
    if cr.uploaded_hud_textures.contains(&sprite_id) || cr.failed_hud_textures.contains(&sprite_id)
    {
        return;
    }
    let now_ms = crate::client_render::now_millis();
    if let Some(&retry_at) = cr.hud_retry_after_ms.get(&sprite_id)
        && now_ms < retry_at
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
    // Horizon `c666da0+` standalone GPU textures remove the 4 MiB atlas cap; keep icons crisp.
    while tex.width > 128 || tex.height > 128 {
        tex = crate::client_render::downscale_rgba_2x(&tex);
    }
    let mut result = host.create_dynamic_texture(&ident, tex.width, tex.height, &tex.rgba);
    if matches!(
        result,
        Err(mod_api::DynamicTextureError::OverBudget | mod_api::DynamicTextureError::NoSlot)
    ) && tex.width.max(tex.height) > 16
    {
        tex = crate::client_render::downscale_rgba_2x(&tex);
        result = host.create_dynamic_texture(&ident, tex.width, tex.height, &tex.rgba);
    }
    match result {
        Ok(()) | Err(mod_api::DynamicTextureError::NameTaken) => {
            cr.hud_retry_after_ms.remove(&sprite_id);
            cr.uploaded_hud_textures.insert(sprite_id.clone());
            cr.hud_texture_dims.insert(sprite_id, (tex.width, tex.height));
        }
        Err(e) => {
            log::warn!(
                "[tacz] slot texture '{sprite_id}' ({}x{}) upload failed: {e:?} (budget={:?})",
                tex.width,
                tex.height,
                host.dynamic_texture_budget(),
            );
            // Retry transient atlas pressure after a cooldown rather than banning forever or
            // hammering every tick.
            if matches!(
                e,
                mod_api::DynamicTextureError::OverBudget | mod_api::DynamicTextureError::NoSlot
            ) {
                cr.hud_retry_after_ms.insert(sprite_id, now_ms + 5000);
            } else {
                cr.failed_hud_textures.insert(sprite_id);
            }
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
        if let Some((sprite_id, w, h)) = resolve_slot_sprite(&cr, &slot) {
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
        let Some((sprite_id, w, h)) = resolve_slot_sprite(&cr, &slot) else {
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
