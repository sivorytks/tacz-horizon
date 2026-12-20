//! Attachments mounted on a gun: their models hang on the gun's `*_pos` bones.

use std::sync::Arc;

use mod_api::{ClientHost, DynamicTextureError, Identifier};

use super::ClientRenderState;
use super::bedrock_geo::{BakedGeoModel, to_horizon_pos};
use crate::gun_fsm::item_state::GunItemState;
use crate::gunpack::item_data::AttachmentType;
use crate::gunpack::store::GunPackStore;

/// Scope riser/adapter presets from `tacz_default_gun/assets/tacz/display/slot_adapters/*.json`.
/// Tuple: `(adapter_id, display_label, mount_offset_y_texels)`.
pub const SCOPE_SLOT_ADAPTERS: &[(&str, &str, f32)] = &[
    ("", "No Adapter", 0.0),
    ("tacz:riser_pistol_low", "Pistol Low", 0.375),
    ("tacz:riser_pistol_mid", "Pistol Mid", 1.0),
    ("tacz:riser_pistol_high", "Pistol High", 1.25),
    ("tacz:riser_rail_mid", "Rail Mid", 0.75),
    ("tacz:riser_rail_unity", "Unity Riser", 0.85),
    ("tacz:riser_rail_high", "Rail High", 1.825),
];

/// Returns the Y mount offset in blocks (`mount_offset_y_texels / 16.0`) for `adapter_id`.
pub fn slot_adapter_y_offset(adapter_id: Option<&str>) -> f32 {
    let Some(id) = adapter_id.filter(|s| !s.is_empty()) else {
        return 0.0;
    };
    SCOPE_SLOT_ADAPTERS
        .iter()
        .find(|(key, _, _)| *key == id)
        .map_or(0.0, |(_, _, y)| *y / 16.0)
}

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
    /// Active magnifying lens (`(local_center, local_half_size)`) if this attachment's current
    /// `scope_view` looks straight through a `LENS_SHADE` (false for reflex sights / top red dots).
    pub lens_shade: Option<([f32; 3], f32)>,
    /// Optical post-processing parameters parsed from `AttachmentDisplay::scope_lens`.
    pub lens_params: super::pip_scope::ScopeLensParams,
    /// Pre-extracted `division` reticle mesh + RGBA texture for GPU PiP overlay in `hand_drawn`.
    pub reticle_data: Option<Arc<super::pip_scope::ReticleData>>,
    /// Missing for attachments without a model or texture (and for magazines, which the gun draws).
    pub model: Option<(Arc<BakedGeoModel>, String)>,
    /// Active `views` index from attachment display (1 -> `scope_view`, 2 -> `scope_view_2`, ...).
    pub scope_view_index: u8,
    /// Optional gun adapter bone name required by this attachment (TaCZ `adapterToRender`).
    pub adapter: Option<String>,
    /// Vertical mount offset in blocks from an equipped slot riser/adapter (`ClientMessageSetSlotAdapter`).
    pub adapter_y_offset: f32,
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
    // Explicit `adapter` bone requests from mounted attachment displays (`BedrockGunModel.adapterToRender`).
    if mounted
        .iter()
        .any(|m| m.adapter.as_deref().is_some_and(|a| a.eq_ignore_ascii_case(name)))
    {
        return Some(true);
    }
    if has(AttachmentType::Scope) {
        if is("mount")
            || is("sight_folded")
            || is("sight_folded2")
            || is("sight_folded3")
            || is("sight_folded_illuminated")
        {
            return Some(true);
        }
        if is("sight") || is("sight_illuminated") || is("carry") {
            return Some(false);
        }
    }
    if has(AttachmentType::Muzzle) && is("muzzle_default") {
        return Some(false);
    }
    if has(AttachmentType::Grip) {
        if is("handguard_tactical") || is("handguard_tac") {
            return Some(true);
        }
        if is("handguard_default") {
            return Some(false);
        }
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

/// Aim position and rotation through a mounted scope: its active `scope_view[_N]` seen from the gun's `scope_pos`.
pub fn scope_view(gun: &BakedGeoModel, mounted: &[Mounted]) -> Option<([f32; 3], [f32; 3])> {
    let scope_m = mounted.iter().find(|m| m.kind == AttachmentType::Scope)?;
    let (scope, _) = scope_m.model.as_ref()?;
    let scope_bone = gun
        .bones
        .iter()
        .find(|b| b.name.eq_ignore_ascii_case("scope_pos"))?;
    let at = to_horizon_pos(scope_bone.pivot);
    let wanted = if scope_m.scope_view_index <= 1 {
        "scope_view".to_owned()
    } else {
        format!("scope_view_{}", scope_m.scope_view_index)
    };
    let (view_pos, view_rot) = scope
        .scope_views
        .iter()
        .find(|(n, _)| n == &wanted)
        .or_else(|| scope.scope_views.iter().find(|(n, _)| n == "scope_view"))
        .or_else(|| scope.scope_views.first())
        .map(|(_, v)| *v)?;
    // Apply `scope_pos` bind rotation (intrinsic Z->Y->X matching BedrockPart) to the scope's
    // local `scope_view` offset & rotation (`FirstPersonRenderGunEvent.getPositioningNodeInverse`).
    let mut local = [view_pos[0], view_pos[1] + scope_m.adapter_y_offset, view_pos[2]];
    let [bx, by, bz] = scope_bone.bind_rotation;
    let rot_z = |v: [f32; 3], deg: f32| {
        let (s, c) = deg.to_radians().sin_cos();
        [v[0] * c - v[1] * s, v[0] * s + v[1] * c, v[2]]
    };
    let rot_y = |v: [f32; 3], deg: f32| {
        let (s, c) = deg.to_radians().sin_cos();
        [v[0] * c + v[2] * s, v[1], -v[0] * s + v[2] * c]
    };
    let rot_x = |v: [f32; 3], deg: f32| {
        let (s, c) = deg.to_radians().sin_cos();
        [v[0], v[1] * c - v[2] * s, v[1] * s + v[2] * c]
    };
    if bx.abs() > 1e-4 {
        local = rot_x(local, -bx);
    }
    if by.abs() > 1e-4 {
        local = rot_y(local, -by);
    }
    if bz.abs() > 1e-4 {
        local = rot_z(local, bz);
    }
    Some((
        [at[0] + local[0], at[1] + local[1], at[2] + local[2]],
        [view_rot[0] + bx, view_rot[1] + by, view_rot[2] + bz],
    ))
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
                // Use the display's `scope` flag directly (no filename heuristic); reflex sights
                // without a `LENS_SHADE` quad still resolve `lens_shade = None` cleanly.
                let glass = d.scope;
                let view = d.views.get(stack.zoom_number as usize % d.views.len().max(1));
                Some((model, d.texture.clone()?, view.copied(), glass))
            });
        let aim_fov = display_of(cr, store, &stack.attachment_id)
            .filter(|_| kind == AttachmentType::Scope)
            .map(|d| {
                let at = stack.zoom_number as usize % d.views_fov.len().max(1);
                d.views_fov.get(at).copied().or(d.fov).unwrap_or(70.0)
            });
        let model = parts.as_ref().and_then(|(model, texture, view, scope)| {
            let sprite = sprite_id(texture);
            if !cr.uploaded_hud_textures.contains(&sprite) {
                return None;
            }
            cr.get_or_bake_attachment(model, view.unwrap_or(1), *scope).map(|m| (m, sprite))
        });
        let lens_params = display_of(cr, store, &stack.attachment_id)
            .and_then(|d| d.scope_lens.as_ref())
            .map(super::pip_scope::ScopeLensParams::from_config)
            .unwrap_or_default();
        let scope_view_index = parts
            .as_ref()
            .and_then(|(_, _, view, _)| *view)
            .unwrap_or(1)
            .max(1);
        let lens_shade = if kind == AttachmentType::Scope {
            model
                .as_ref()
                .and_then(|(m, _)| super::pip_scope::find_active_lens_shade_for_view(m, scope_view_index))
        } else {
            None
        };
        let reticle_data = if let (Some((m, _)), Some((mid, half)), Some((_, tex_id, _, _))) =
            (&model, lens_shade, &parts)
        {
            let quads = super::pip_scope::extract_lens_reticle(m, mid, half);
            if quads.is_empty() {
                None
            } else {
                let entry = if let Some(cached) = cr.reticle_textures.get(tex_id) {
                    Some(cached.clone())
                } else if let Some(tex) = cr.assets.get_texture(tex_id).cloned() {
                    let id = cr.next_reticle_tex_id;
                    cr.next_reticle_tex_id += 1;
                    let tup = (id, tex.width, tex.height, Arc::new(tex.rgba));
                    cr.reticle_textures.insert(tex_id.clone(), tup.clone());
                    Some(tup)
                } else {
                    None
                };
                entry.map(|(rid, w, h, rgba)| {
                    Arc::new(super::pip_scope::ReticleData {
                        tex_id: rid,
                        tex_w: w,
                        tex_h: h,
                        tex_rgba: rgba,
                        quads,
                    })
                })
            }
        } else {
            None
        };
        let beam = display_of(cr, store, &stack.attachment_id).and_then(|d| d.laser.as_ref()).map(|l| {
            // Support both `"#RRGGBB"` (`LaserConfig.java:31`) and `"0xRRGGBB"`, keeping length in blocks.
            let hex = l
                .default_color
                .trim()
                .trim_start_matches('#')
                .trim_start_matches("0x")
                .trim_start_matches("0X");
            let own = u32::from_str_radix(hex, 16).unwrap_or(0xFF0000);
            let len = if l.length > 0.0 { l.length } else { 25.0 };
            (stack.laser_color.map_or(own, |c| c & 0xFF_FFFF), len)
        });
        let hip_drop = display_of(cr, store, &stack.attachment_id)
            .filter(|_| kind == AttachmentType::Scope)
            .map_or(0.0, |d| d.idle_scope_height_adjust / 16.0);
        let thermal = lens_params.is_thermal();
        let adapter = display_of(cr, store, &stack.attachment_id).and_then(|d| d.adapter.clone());
        let adapter_y_offset = if kind == AttachmentType::Scope {
            slot_adapter_y_offset(stack.adapter_id.as_deref())
        } else {
            0.0
        };
        out.push(Mounted {
            kind,
            level,
            beam,
            aim_fov,
            hip_drop,
            thermal,
            lens_shade,
            lens_params,
            reticle_data,
            model,
            scope_view_index,
            adapter,
            adapter_y_offset,
        });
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
        cr.uploaded_textures_gen = cr.uploaded_textures_gen.wrapping_add(1);
        cr.cached_mounted_key = None;
    }
    for stack in item.attachments.values() {
        let Some(display) = display_of(cr, store, &stack.attachment_id) else { continue };
        // Horizon `c666da0+` allocates standalone GPU textures without the old 4 MiB atlas budget:
        // upload attachment textures at full native resolution (safety-capped at 2048 px).
        let side = 2048;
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
                cr.uploaded_textures_gen = cr.uploaded_textures_gen.wrapping_add(1);
                cr.cached_mounted_key = None;
            }
            Err(e) => {
                log::warn!("[tacz] attachment texture '{sprite}' upload failed: {e:?}");
                cr.failed_hud_textures.insert(sprite);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slot_adapter_offsets_match_tacz_1_2_0_display_json() {
        assert_eq!(slot_adapter_y_offset(None), 0.0);
        assert_eq!(slot_adapter_y_offset(Some("")), 0.0);
        assert_eq!(slot_adapter_y_offset(Some("tacz:unknown")), 0.0);
        assert!((slot_adapter_y_offset(Some("tacz:riser_pistol_low")) - 0.375 / 16.0).abs() < 1e-6);
        assert!((slot_adapter_y_offset(Some("tacz:riser_pistol_mid")) - 1.0 / 16.0).abs() < 1e-6);
        assert!((slot_adapter_y_offset(Some("tacz:riser_pistol_high")) - 1.25 / 16.0).abs() < 1e-6);
        assert!((slot_adapter_y_offset(Some("tacz:riser_rail_mid")) - 0.75 / 16.0).abs() < 1e-6);
        assert!((slot_adapter_y_offset(Some("tacz:riser_rail_unity")) - 0.85 / 16.0).abs() < 1e-6);
        assert!((slot_adapter_y_offset(Some("tacz:riser_rail_high")) - 1.825 / 16.0).abs() < 1e-6);
    }

    #[test]
    fn scope_view_applies_scope_pos_bind_rotation() {
        let gun = BakedGeoModel {
            identifier: "test:gun".to_owned(),
            bones: vec![super::super::bedrock_geo::BakedBone {
                name: "scope_pos".to_owned(),
                parent_idx: None,
                children: vec![],
                pivot: [0.0, 16.0, 0.0],
                bind_rotation: [0.0, 0.0, 90.0],
                faces: vec![],
                part: None,
                part_aim: None,
                bounds: Some(([0.0; 3], [0.0; 3])),
            }],
            root_bones: vec![0],
            idle_view: None,
            iron_view: None,
            refit_views: vec![],
            scope_views: vec![],
            thirdperson_hand: None,
            ground: None,
            magazine_bone_idx: None,
            center: Some([0.0; 3]),
        };
        let scope = Arc::new(BakedGeoModel {
            identifier: "test:scope".to_owned(),
            bones: vec![],
            root_bones: vec![],
            idle_view: None,
            iron_view: None,
            refit_views: vec![],
            scope_views: vec![("scope_view".to_owned(), ([0.0, 1.0, 0.0], [1.0, 2.0, 3.0]))],
            thirdperson_hand: None,
            ground: None,
            magazine_bone_idx: None,
            center: Some([0.0; 3]),
        });
        let mounted = vec![Mounted {
            kind: AttachmentType::Scope,
            level: 0,
            beam: None,
            aim_fov: None,
            hip_drop: 0.0,
            thermal: false,
            lens_shade: None,
            lens_params: Default::default(),
            reticle_data: None,
            model: Some((scope, "tacz:test".to_owned())),
            scope_view_index: 1,
            adapter: None,
            adapter_y_offset: 0.0,
        }];
        let (pos, rot) = scope_view(&gun, &mounted).expect("scope_view");
        // Rotating [0, 1, 0] around +Z by 90 deg produces [-1, 0, 0].
        assert!((pos[0] - (-1.0)).abs() < 1e-4, "pos={pos:?}");
        assert!((pos[1] - 1.0).abs() < 1e-4, "pos={pos:?}");
        assert!((rot[2] - 93.0).abs() < 1e-4, "rot={rot:?}");
    }
}
