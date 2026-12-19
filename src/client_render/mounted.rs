//! Attachments mounted on a gun: their models hang on the gun's `*_pos` bones.

use std::sync::Arc;

use mod_api::{ClientHost, DynamicTextureError, Identifier};

use super::ClientRenderState;
use super::bedrock_geo::{BakedGeoModel, to_horizon_pos};
use crate::gun_fsm::item_state::GunItemState;
use crate::gunpack::item_data::AttachmentType;
use crate::gunpack::store::GunPackStore;

#[derive(Clone)]
pub struct Mounted {
    pub kind: AttachmentType,
    /// Extended magazine level, 0 for everything else.
    pub level: u8,
    /// Laser beam colour and length in blocks.
    pub beam: Option<(u32, f32)>,
    /// A sight's item FOV while aiming: TaCZ uses it in place of the gun's `zoom_model_fov`.
    pub aim_fov: Option<f32>,
    /// How far the gun is lowered at the hip, in blocks.
    pub hip_drop: f32,
    /// Whether aiming looks through a thermal screen.
    pub thermal: bool,
    /// Missing for attachments without a model or texture (and for magazines, which the gun draws).
    pub model: Option<(Arc<BakedGeoModel>, String)>,
}

/// The gun bone an attachment of this kind hangs on.
pub fn mount_bone(kind: AttachmentType) -> &'static str {
    match kind {
        AttachmentType::Scope => "scope_pos",
        AttachmentType::Muzzle => "muzzle_pos",
        AttachmentType::Stock => "stock_pos",
        AttachmentType::Grip => "grip_pos",
        AttachmentType::Laser => "laser_pos",
        AttachmentType::ExtendedMag | AttachmentType::None => "",
    }
}

/// TaCZ's conditional gun parts: `Some(true)` shows a bone that is hidden by default,
/// `Some(false)` hides one, `None` leaves the normal rule.
pub fn bone_override(name: &str, mounted: &[Mounted]) -> Option<bool> {
    let has = |kind| mounted.iter().any(|m| m.kind == kind);
    let is = |n: &str| name.eq_ignore_ascii_case(n);
    if has(AttachmentType::Scope) {
        if is("mount") || is("sight_folded") {
            return Some(true);
        }
        if is("sight") {
            return Some(false);
        }
    }
    if has(AttachmentType::Muzzle) && is("muzzle_default") {
        return Some(false);
    }
    let level = mounted
        .iter()
        .find(|m| m.kind == AttachmentType::ExtendedMag)
        .map_or(0, |m| m.level);
    if level > 0 {
        if is("mag_standard") {
            return Some(false);
        }
        if name.len() == 14 && name[..13].eq_ignore_ascii_case("mag_extended_") {
            return Some(name.ends_with(char::from(b'0' + level.min(9))));
        }
    }
    None
}

/// Aim position through a mounted scope: its `scope_view` seen from the gun's `scope_pos`.
pub fn scope_view(gun: &BakedGeoModel, mounted: &[Mounted]) -> Option<[f32; 3]> {
    let (scope, _) = mounted
        .iter()
        .find(|m| m.kind == AttachmentType::Scope)?
        .model
        .as_ref()?;
    let find = |model: &BakedGeoModel, name: &str| {
        model
            .bones
            .iter()
            .find(|b| b.name.eq_ignore_ascii_case(name))
            .map(|b| to_horizon_pos(b.pivot))
    };
    let at = find(gun, "scope_pos")?;
    let view = find(scope, "scope_view")?;
    Some([at[0] + view[0], at[1] + view[1], at[2] + view[2]])
}

fn display_of<'a>(
    cr: &'a ClientRenderState,
    store: &GunPackStore,
    id: &crate::gunpack::ResourceId,
) -> Option<&'a super::display_data::AttachmentDisplay> {
    let index = store.attachments_index.get(id)?;
    cr.assets.attachment_displays.get(&index.display)
}

fn sprite_id(texture: &crate::gunpack::ResourceId) -> String {
    format!("tacz:att/{}/{}", texture.namespace(), texture.path().trim_start_matches('/'))
}

/// What to draw on `item`. Models are baked once and cached; textures come from [`upload`].
pub fn mounted_on(cr: &mut ClientRenderState, store: &GunPackStore, item: &GunItemState) -> Vec<Mounted> {
    let mut out = Vec::new();
    for (&kind, stack) in &item.attachments {
        let level = store
            .attachments_index
            .get(&stack.attachment_id)
            .and_then(|i| store.attachments_data.get(&i.data))
            .map_or(0, |d| d.extended_mag_level);
        let parts = display_of(cr, store, &stack.attachment_id)
            .and_then(|d| {
                let model = d.model.clone()?;
                // Reflex sights flagged `scope` have square windows: no round glass on those.
                let glass = d.scope && !model.path().contains("sight_");
                let view = d.views.get(stack.zoom_number as usize % d.views.len().max(1));
                Some((model, d.texture.clone()?, view.copied(), glass))
            });
        let aim_fov = display_of(cr, store, &stack.attachment_id)
            .filter(|_| kind == AttachmentType::Scope)
            .map(|d| {
                let at = stack.zoom_number as usize % d.views_fov.len().max(1);
                d.views_fov.get(at).copied().or(d.fov).unwrap_or(70.0)
            });
        let model = parts.and_then(|(model, texture, view, scope)| {
            let sprite = sprite_id(&texture);
            if !cr.uploaded_hud_textures.contains(&sprite) {
                return None;
            }
            cr.get_or_bake_attachment(&model, view.unwrap_or(1), scope).map(|m| (m, sprite))
        });
        let beam = display_of(cr, store, &stack.attachment_id).and_then(|d| d.laser.as_ref()).map(|l| {
            let own = u32::from_str_radix(l.default_color.trim_start_matches("0x"), 16).unwrap_or(0xFF0000);
            (stack.laser_color.map_or(own, |c| c & 0xFF_FFFF), l.length / 16.0)
        });
        let hip_drop = display_of(cr, store, &stack.attachment_id)
            .filter(|_| kind == AttachmentType::Scope)
            .map_or(0.0, |d| d.idle_scope_height_adjust / 16.0);
        let thermal = display_of(cr, store, &stack.attachment_id)
            .and_then(|d| d.scope_lens.as_ref()?.vision_mode.as_deref())
            .is_some_and(|m| m.to_ascii_lowercase().starts_with("thermal"));
        out.push(Mounted { kind, level, beam, aim_fov, hip_drop, thermal, model });
    }
    out
}

/// Uploads the textures of the held gun's attachments (client tick: needs a mutable host).
pub fn upload(host: &mut dyn ClientHost, cr: &mut ClientRenderState, store: &GunPackStore, item: &GunItemState) {
    // The atlas half a mod gets holds a few dozen of these: give back what the held gun lost.
    let wanted: Vec<String> = item
        .attachments
        .values()
        .filter_map(|s| display_of(cr, store, &s.attachment_id)?.texture.as_ref().map(sprite_id))
        .collect();
    let stale: Vec<String> = cr
        .uploaded_hud_textures
        .iter()
        .filter(|s| s.starts_with("tacz:att/") && !wanted.contains(s))
        .cloned()
        .collect();
    for sprite in stale {
        if let Ok(ident) = Identifier::parse(&sprite) {
            let _ = host.free_dynamic_texture(&ident);
        }
        cr.uploaded_hud_textures.remove(&sprite);
    }
    for stack in item.attachments.values() {
        let Some(display) = display_of(cr, store, &stack.attachment_id) else { continue };
        // A sight is looked at up close: its texture stays sharper than the other parts'.
        let side = if display.scope || display.sight { 512 } else { 128 };
        let Some(texture) = display.texture.clone() else { continue };
        let sprite = sprite_id(&texture);
        if cr.uploaded_hud_textures.contains(&sprite) || cr.failed_hud_textures.contains(&sprite) {
            continue;
        }
        let Some(mut tex) = cr.assets.get_texture(&texture).cloned() else {
            cr.failed_hud_textures.insert(sprite);
            continue;
        };
        while tex.width > side || tex.height > side {
            tex = super::downscale_rgba_2x(&tex);
        }
        let Ok(ident) = Identifier::parse(&sprite) else {
            cr.failed_hud_textures.insert(sprite);
            continue;
        };
        let mut created = host.create_dynamic_texture(&ident, tex.width, tex.height, &tex.rgba);
        // The mod's atlas room is shared: take half the size rather than no texture.
        while matches!(created, Err(DynamicTextureError::OverBudget | DynamicTextureError::NoSlot))
            && tex.width.max(tex.height) > 64
        {
            tex = super::downscale_rgba_2x(&tex);
            created = host.create_dynamic_texture(&ident, tex.width, tex.height, &tex.rgba);
        }
        match created {
            Ok(()) | Err(DynamicTextureError::NameTaken) => {
                cr.uploaded_hud_textures.insert(sprite);
            }
            Err(e) => {
                log::warn!("[tacz] attachment texture '{sprite}' upload failed: {e:?}");
                cr.failed_hud_textures.insert(sprite);
            }
        }
    }
}
