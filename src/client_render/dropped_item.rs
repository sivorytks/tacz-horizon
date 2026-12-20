//! Dropped item entity renderer (`minecraft:item`) using Horizon `c666da0`'s
//! `EntityRenderState::item` hook to draw real 3D Bedrock firearm models (with mounted
//! attachments) on the ground while forwarding all other items through `ItemDisplayContext::Ground`.

use std::sync::Arc;

use mod_api::{
    BlockEntityDrawContext, EntityRenderState, EntityRenderer, ItemDisplayContext, ItemStack,
};

use crate::gun_fsm::item_state::GunItemState;
use crate::runtime::TaczRuntime;

use super::bedrock_geo::BakedGeoModel;
use super::mounted::Mounted;
use super::third_person::draw_tp_bone_recursive;

/// Fallback `ground` display scale when a gunpack omits `transform.scale.ground`.
pub const DEFAULT_GROUND_SCALE: [f32; 3] = [0.5, 0.5, 0.5];

/// Vanilla dropped-item vertical bob offset matching Horizon's
/// `item_draw.rs` (`sin(age / 10 + bob_offset) * 0.1 + 0.1`).
#[inline]
pub fn dropped_item_bob(age_ticks: f32, bob_offset: f32) -> f32 {
    (age_ticks / 10.0 + bob_offset).sin() * 0.1 + 0.1
}

/// Vanilla dropped-item Y spin angle in degrees matching Horizon's
/// `item_render::item_spin` (`age / 20 + bob_offset` radians).
#[inline]
pub fn dropped_item_spin_deg(age_ticks: f32, bob_offset: f32) -> f32 {
    (age_ticks / 20.0 + bob_offset).to_degrees()
}

/// Resolves the anchor point (Horizon blocks) aligned to the dropped item's center:
/// prefers the authored `ground` locator bone (`GunItemTransforms.java`), then `center`.
#[inline]
pub fn ground_anchor(model: &BakedGeoModel) -> [f32; 3] {
    model.ground.or(model.center).unwrap_or([0.0, 0.25, 0.0])
}

/// Sanitizes a per-axis display scale array from a gunpack JSON.
#[inline]
pub fn sanitize_ground_scale(scale: [f32; 3]) -> [f32; 3] {
    scale.map(|s| if s.is_finite() && s > 0.01 { s } else { 0.5 })
}

/// `EntityRenderer` registered on `"minecraft:item"` via `Hooks::register_entity_renderers`.
pub struct DroppedItemRenderer {
    pub runtime: Arc<TaczRuntime>,
}

impl DroppedItemRenderer {
    fn try_draw_3d_gun(
        &self,
        entity: &EntityRenderState,
        stack: &ItemStack,
        bob_offset: f32,
        draw: &mut dyn BlockEntityDrawContext,
    ) -> bool {
        let Some(gun_key) = self.runtime.gun_key.get().copied() else {
            return false;
        };
        if stack.item() != gun_key {
            return false;
        }
        let item_state = GunItemState::read_from_stack(stack);
        let gun_id = item_state
            .as_ref()
            .map(|s| s.gun_id.clone())
            .or_else(|| GunItemState::read_requested_gun_id(stack));
        let Some(gun_id) = gun_id else {
            return false;
        };
        let store = self.runtime.store.load_full();
        let Ok(cr) = self.runtime.client_render.try_lock() else {
            return false;
        };
        let Some(baked) = cr.baked_models.get(&gun_id).cloned() else {
            return false;
        };
        let Some(sprite) = cr.resolve_remote_gun_sprite(&store, &gun_id) else {
            // Fall back to the vanilla/slot icon until a GPU UV slot is uploaded.
            return false;
        };
        let raw_scale = cr
            .assets
            .resolve_gun_display(&store, &gun_id)
            .map(|d| d.transform.scale.ground)
            .unwrap_or(DEFAULT_GROUND_SCALE);
        let scale = sanitize_ground_scale(raw_scale);
        let ammo_count = item_state.as_ref().map_or(0, |s| s.ammo_count);
        let uploaded_gen = cr.uploaded_textures_gen;
        let mounted: &[Mounted] = if let Some(st) = item_state.as_ref() {
            if cr
                .cached_mounted_key
                .as_ref()
                .is_some_and(|k| super::mounted_key_matches(k, st, uploaded_gen))
            {
                &cr.cached_mounted
            } else {
                cr.remote_mounted_cache
                    .values()
                    .find(|(k, _)| super::mounted_key_matches(k, st, uploaded_gen))
                    .map_or(&[], |(_, m)| m.as_slice())
            }
        } else {
            &[]
        };

        let anchor = ground_anchor(&baked);
        let bob = dropped_item_bob(entity.age, bob_offset);
        let spin_deg = dropped_item_spin_deg(entity.age, bob_offset);

        draw.push();
        draw.translate([0.0, bob + 0.25, 0.0]);
        draw.rotate_about([0.0, 1.0, 0.0], spin_deg, [0.0; 3]);
        draw.scale(scale);
        draw.translate([-anchor[0], -anchor[1], -anchor[2]]);
        for &root_idx in &baked.root_bones {
            draw_tp_bone_recursive(draw, &baked, root_idx, &sprite, ammo_count, false, mounted);
        }
        draw.pop();
        true
    }
}

impl EntityRenderer for DroppedItemRenderer {
    fn submit(
        &self,
        entity: &EntityRenderState,
        draw: &mut dyn BlockEntityDrawContext,
    ) -> Result<(), String> {
        let Some(item_state) = entity.item.as_ref() else {
            return Ok(());
        };
        let Some(stack) = item_state.stack.as_ref() else {
            return Ok(());
        };
        if self.try_draw_3d_gun(entity, stack, item_state.bob_offset, draw) {
            return Ok(());
        }
        let bob = dropped_item_bob(entity.age, item_state.bob_offset);
        let spin_deg = dropped_item_spin_deg(entity.age, item_state.bob_offset);
        draw.push();
        draw.translate([0.0, bob + 0.25, 0.0]);
        draw.rotate_about([0.0, 1.0, 0.0], spin_deg, [0.0; 3]);
        let _ = draw.item(stack, ItemDisplayContext::Ground, None, entity.id as i32);
        draw.pop();
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dropped_item_bob_and_spin_match_vanilla_phase() {
        let bob0 = dropped_item_bob(0.0, 0.0);
        assert!((bob0 - 0.1).abs() < 1e-6);
        let bob_peak = dropped_item_bob(5.0 * std::f32::consts::PI, 0.0);
        assert!((bob_peak - 0.2).abs() < 1e-5);
        let spin = dropped_item_spin_deg(20.0, 0.0);
        assert!((spin - 1.0_f32.to_degrees()).abs() < 1e-5);
    }

    #[test]
    fn ground_scale_sanitizes_invalid_values() {
        assert_eq!(sanitize_ground_scale([0.0, f32::NAN, 0.75]), [0.5, 0.5, 0.75]);
    }
}
