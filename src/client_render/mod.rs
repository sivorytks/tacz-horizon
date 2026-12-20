//! Module D (`client_render`): Bedrock Geo models, animations, 1st-person render,
//! recoil/FOV, world effects, `GunHudOverlay`, sound manager, PiP scope, and workbench GUI.

pub mod anim_fsm;
pub mod anim_sm;
pub mod animation;
pub mod bedrock_geo;
pub mod camera;
pub mod crosshair;
pub mod display_data;
// Requires Horizon c666da0+ (`EntityRenderState::item`); preserved on branch `port/c666da0`.
// pub mod dropped_item;
pub mod dynamics;
pub mod first_person;
pub mod attach_tip;
pub mod bench;
pub mod storage_screen;
pub mod gui;
pub mod gui_preview;
pub mod hud;
pub mod molang;
pub mod mounted;
pub mod particles;
pub mod pip_scope;
pub mod props;
pub mod rangefinder;
pub mod recoil;
pub mod reticle;

/// Gradient drawn for laser beams.
pub const LASER_SPRITE: &str = "tacz:fx/laser_beam";
/// Scope glass: a faint tint and the soft black edge of the view.
pub const LENS_SPRITE: &str = "tacz:fx/scope_glass";
pub const THERMAL_SPRITE: &str = "tacz:fx/thermal_glass";
pub mod shells_decals;
pub mod slot_icon;
pub mod sound;
pub mod state;
pub mod sway;
pub mod third_person;
pub mod workbench_gui;
pub mod world_effects;

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use mod_api::{ClientHost, DynamicTextureError, Identifier, PipelineQuad, RenderPipelineRef, WorldQuad};

use anim_fsm::GunAnimationStateContext;
use animation::parse_bedrock_animations;
use bedrock_geo::{BakedGeoModel, bake_model, parse_bedrock_geo};
use display_data::{ClientAssetStore, DecodedTexture};
use dynamics::{SecondOrderDynamics, TACZ_SPRING_RATE_SCALE};
use particles::WorldMuzzleFx;
use recoil::RecoilController;
use shells_decals::{BulletHolePool, HandShellPool, ShellPool};
use sound::SoundPlayManager;
use sway::WeaponSwayController;
use world_effects::TracerPool;

use crate::gunpack::ResourceId;
use crate::gunpack::store::GunPackStore;

pub fn now_millis() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

/// Cache key for resolved [`mounted::Mounted`] attachment lists (local or remote player).
pub type MountedCacheKey = (
    ResourceId,
    Vec<(crate::gunpack::item_data::AttachmentType, ResourceId, u8, Option<u32>)>,
    u64,
);

/// Returns `true` when `key` matches `item` and the current `uploaded_textures_gen`
/// without allocating.
pub fn mounted_key_matches(
    key: &MountedCacheKey,
    item: &crate::gun_fsm::item_state::GunItemState,
    uploaded_gen: u64,
) -> bool {
    let (gid, atts, ugen) = key;
    gid == &item.gun_id
        && *ugen == uploaded_gen
        && atts.len() == item.attachments.len()
        && atts.iter().all(|(k, id, z, lc)| {
            item.attachments
                .get(k)
                .is_some_and(|s| &s.attachment_id == id && s.zoom_number == *z && s.laser_color == *lc)
        })
}

/// Builds a [`MountedCacheKey`] snapshot when a cache miss requires storing a new entry.
pub fn make_mounted_key(
    item: &crate::gun_fsm::item_state::GunItemState,
    uploaded_gen: u64,
) -> MountedCacheKey {
    let atts = item
        .attachments
        .iter()
        .map(|(&k, s)| (k, s.attachment_id.clone(), s.zoom_number, s.laser_color))
        .collect();
    (item.gun_id.clone(), atts, uploaded_gen)
}

/// Central client-side render, animation, HUD, and audio state.
pub struct ClientRenderState {
    pub assets: ClientAssetStore,
    pub baked_models: HashMap<ResourceId, Arc<BakedGeoModel>>,
    pub baked_shell_models: HashMap<ResourceId, Option<Arc<BakedGeoModel>>>,
    /// Keyed by `model_id` without cloning on lookup; inner entries distinguish `(view, scope)`.
    pub baked_attachment_models: HashMap<ResourceId, Vec<(u8, bool, Option<Arc<BakedGeoModel>>)>>,
    pub failed_models: HashMap<ResourceId, i64>,
    /// Shared pre-remapped Lua scripts map (`Arc`) reused across weapon switches without cloning.
    pub script_map_cache: Option<Arc<BTreeMap<ResourceId, String>>>,
    /// Cached `<gamedir>/tacz` path to avoid `PathBuf::join` every frame.
    pub cached_tacz_dir: Option<PathBuf>,
    /// Cached local player arm skin sprite id + slim flag.
    pub cached_arm_skin: Option<(String, bool)>,
    /// Cached `mounted_on(...)` output keyed by held gun + attachment ids/zoom/laser + uploaded count.
    pub cached_mounted_key: Option<MountedCacheKey>,
    pub cached_mounted: Vec<mounted::Mounted>,
    /// Per-remote-entity cached `mounted_on(...)` output (avoids reusing local player's cache or
    /// recomputing every frame).
    pub remote_mounted_cache: HashMap<u32, (MountedCacheKey, Vec<mounted::Mounted>)>,
    /// Bounded persistent 256×256 gun UV slots (`tacz:gun_uv_3p/<slot>`) for remote players.
    pub remote_gun_uv_sprites: HashMap<ResourceId, String>,
    pub remote_gun_uv_slots: Vec<Option<ResourceId>>,
    pub remote_gun_uv_cursor: usize,
    /// Cached decoded attachment reticle textures keyed by texture `ResourceId`
    /// (`(monotonic_id, width, height, rgba_arc)`), shared across zoom switches.
    pub reticle_textures: HashMap<ResourceId, (u64, u32, u32, Arc<Vec<u8>>)>,
    pub next_reticle_tex_id: u64,
    /// Cached muzzle-flash dynamic sprite id + scale keyed by gun id.
    pub cached_flash_tex: Option<(ResourceId, usize, Option<(String, f32)>)>,
    /// Reusable per-frame scratch buffers for first-person and world rendering.
    pub fp_scratch: first_person::FpScratch,
    pub scratch_world_quads: Vec<WorldQuad>,
    pub scratch_pipeline_quads: Vec<PipelineQuad>,
    pub uploaded_hud_textures: HashSet<String>,
    /// Monotonic counter bumped whenever an attachment texture is uploaded or freed, so swaps that
    /// keep `uploaded_hud_textures.len()` unchanged still invalidate `cached_mounted_key`.
    pub uploaded_textures_gen: u64,
    pub failed_hud_textures: HashSet<String>,
    pub hud_texture_dims: HashMap<String, (u32, u32)>,
    /// Sprites stitched into the static `tacz:ui` atlas (`resource_id` -> `(atlas_sprite_id, w, h)`).
    pub atlas_ui_sprites: HashMap<String, (String, u32, u32)>,
    /// Sprites stitched into the `tacz:slot_icons` atlas (`gunpack_tex_id` -> `(atlas_sprite_id, w, h)`).
    pub atlas_slot_sprites: HashMap<String, (String, u32, u32)>,
    /// Tracks whether the GUI atlas has been queried since the latest stitch.
    pub atlas_sprites_indexed: bool,
    /// Persistent dynamic slots for the held gun's `hud`, `hud_empty`, and `muzzle_flash` textures
    /// so cycling through all weapons never leaks unbounded entries into the 4 MiB dynamic pool.
    pub active_hud_slot_source: Option<ResourceId>,
    pub active_hud_empty_slot_source: Option<ResourceId>,
    pub active_flash_slot_source: Option<ResourceId>,
    pub active_hud_slot_ready: bool,
    pub active_hud_empty_slot_ready: bool,
    pub active_flash_slot_ready: bool,
    pub hud_retry_after_ms: HashMap<String, i64>,
    pub synced_reload_gen: u64,
    pub active_gun_uv_sprite: Option<String>,
    pub active_gun_uv_source: Option<ResourceId>,
    pub failed_gun_uv_textures: HashSet<ResourceId>,
    pub anim_fsm: GunAnimationStateContext,
    pub recoil: RecoilController,
    pub sway: WeaponSwayController,
    pub ads_dynamics: SecondOrderDynamics,
    /// `CameraSetupEvent.WORLD_FOV_DYNAMICS` (`(0.5, 1.2, 0.5) * TACZ_SPRING_RATE_SCALE`).
    pub world_fov_dynamics: SecondOrderDynamics,
    /// `CameraSetupEvent.ITEM_MODEL_FOV_DYNAMICS` (`(0.5, 1.2, 0.5) * TACZ_SPRING_RATE_SCALE`).
    pub item_model_fov_dynamics: SecondOrderDynamics,
    /// Linear ADS progress (`f1` in `FirstPersonRenderGunEvent.java:118`), driving FOV/sens/Lua.
    /// `ads_dynamics` holds the smoothed spring output (`f2 = AIMING_DYNAMICS.update(f1)`),
    /// driving first-person gun transform, animation constraints, and sway.
    pub aim_progress: f32,
    /// Effective ADS transition duration in seconds (`AdsModifier`, matching `LocalPlayerAim.java:105-111`).
    pub active_aim_time_s: f32,
    pub sound: SoundPlayManager,
    pub tracers: TracerPool,
    pub shells: ShellPool,
    pub hand_shells: HandShellPool,
    /// Shell texture id -> uploaded sprite id.
    pub shell_sprites: std::collections::HashMap<String, String>,
    pub uploaded_shells: HashSet<ResourceId>,
    pub bullet_holes: BulletHolePool,
    pub dust: shells_decals::DustPool,
    pub world_fx: WorldMuzzleFx,
    pub pipeline_muzzle_flash: Option<RenderPipelineRef>,
    pub pipeline_muzzle_smoke: Option<RenderPipelineRef>,
    pub pipeline_bullet_hole: Option<RenderPipelineRef>,
    pub last_held_gun: Option<ResourceId>,
    pub last_held_ammo: u32,
    pub putting_away: Option<(ResourceId, Option<String>, u32)>,
    /// Mounted attachments captured when `put_away` started so optics/muzzles/grips stay visible.
    pub putting_away_mounted: Vec<mounted::Mounted>,
    pub put_away_until_ms: i64,
    pub pending_draw_gun: Option<ResourceId>,
    pub is_aiming: bool,
    pub muzzle_flash_until_ms: i64,
    pub muzzle_light_until_ms: i64,
    pub last_world_fov_deg: f32,
    pub last_shell_poses: Vec<Option<[f32; 16]>>,
    pub last_depth_scale: f32,
    pub last_tick_ms: i64,
    pub last_render_instant: Option<Instant>,
    pub elapsed_s: f32,
    pub fx: particles::ParticleSystem,
    pub fx_ready: bool,
    pub last_muzzle_view: Option<[f32; 3]>,
    pub last_shell_view: Option<[f32; 3]>,
    pub fx_pending_shot: bool,
    /// `(definition index, alpha level)` -> (sprite id, texture size) of uploaded particle textures.
    pub fx_sprites: HashMap<(usize, usize), (String, f32, f32)>,
    pub last_dt: f32,
    pub last_player_pos: Option<[f64; 3]>,
    pub walk_dist: f64,
    /// `walk_dist` a tick ago and when the current one arrived, to interpolate frames between.
    pub walk_prev: f64,
    pub walk_at: Option<Instant>,
    /// Vanilla `ClientAvatarState.bob` / `bobO` mirroring Horizon's `bob_view` matrix.
    pub bob_val: f32,
    pub bob_prev: f32,
    pub last_vertical_vel: f32,
    pub last_on_ground: bool,
    /// The world FOV before aiming changed it: the option the sensitivity is measured against.
    pub base_world_fov_deg: f32,
    /// Gun icons are uploaded once, for the attachment tooltips.
    pub gun_icons_ready: bool,
    /// The workbench models, once loaded; `None` in a slot for a pack without one.
    pub benches: Option<Vec<Option<std::sync::Arc<bench::Bench>>>>,
    /// The ammo box pictures, loaded with the benches.
    pub ammo_boxes: Vec<Option<std::sync::Arc<bench::Bench>>>,
    /// The ammo storage models, by tier.
    pub storages: Vec<Option<std::sync::Arc<bench::Bench>>>,
    /// Pre-baked prop block and `target_minecart` models.
    pub props: Option<props::PropsCache>,
    /// Timestamp (ms) when `switch_held_gun` last triggered `draw`, used to suppress redundant
    /// `ServerMessageGunDraw` resets arriving a tick or two later.
    pub last_draw_switch_ms: i64,
    /// Set when `render_hand` switches weapons immediately before `client_tick_post` so the next
    /// tick sends `ClientMessagePlayerDraw` and uploads the UV texture without re-triggering draw.
    pub pending_draw_packet: bool,
    /// Last seen held gun + main-arm-left flag per humanoid entity id (populated by `get_arm_pose`
    /// so `render_player_post` can render guns for both the local player and remote players).
    pub third_person_held: HashMap<u32, (crate::gun_fsm::item_state::GunItemState, bool)>,
    /// Last seen local player third-person head yaw (rad) relative to body, for `arm_pose_transform`.
    pub last_tp_head_yaw_rad: f32,
}

impl Default for ClientRenderState {
    fn default() -> Self {
        Self {
            assets: ClientAssetStore::default(),
            baked_models: HashMap::new(),
            baked_shell_models: HashMap::new(),
            baked_attachment_models: HashMap::new(),
            failed_models: HashMap::new(),
            script_map_cache: None,
            cached_tacz_dir: None,
            cached_arm_skin: None,
            cached_mounted_key: None,
            cached_mounted: Vec::new(),
            remote_mounted_cache: HashMap::new(),
            remote_gun_uv_sprites: HashMap::new(),
            remote_gun_uv_slots: Vec::new(),
            remote_gun_uv_cursor: 0,
            reticle_textures: HashMap::new(),
            next_reticle_tex_id: 1,
            cached_flash_tex: None,
            fp_scratch: first_person::FpScratch::default(),
            scratch_world_quads: Vec::new(),
            scratch_pipeline_quads: Vec::new(),
            uploaded_hud_textures: HashSet::new(),
            uploaded_textures_gen: 0,
            failed_hud_textures: HashSet::new(),
            hud_texture_dims: HashMap::new(),
            atlas_ui_sprites: HashMap::new(),
            atlas_slot_sprites: HashMap::new(),
            atlas_sprites_indexed: false,
            active_hud_slot_source: None,
            active_hud_empty_slot_source: None,
            active_flash_slot_source: None,
            active_hud_slot_ready: false,
            active_hud_empty_slot_ready: false,
            active_flash_slot_ready: false,
            hud_retry_after_ms: HashMap::new(),
            synced_reload_gen: 0,
            active_gun_uv_sprite: None,
            active_gun_uv_source: None,
            failed_gun_uv_textures: HashSet::new(),
            anim_fsm: GunAnimationStateContext::default(),
            recoil: RecoilController::default(),
            sway: WeaponSwayController::default(),
            ads_dynamics: SecondOrderDynamics::new(
                camera::AIMING_DYNAMICS_PARAMS.0 * TACZ_SPRING_RATE_SCALE,
                camera::AIMING_DYNAMICS_PARAMS.1,
                camera::AIMING_DYNAMICS_PARAMS.2,
                0.0,
            ),
            world_fov_dynamics: SecondOrderDynamics::new(
                camera::CAMERA_FOV_DYNAMICS_PARAMS.0 * TACZ_SPRING_RATE_SCALE,
                camera::CAMERA_FOV_DYNAMICS_PARAMS.1,
                camera::CAMERA_FOV_DYNAMICS_PARAMS.2,
                70.0,
            ),
            item_model_fov_dynamics: SecondOrderDynamics::new(
                camera::CAMERA_FOV_DYNAMICS_PARAMS.0 * TACZ_SPRING_RATE_SCALE,
                camera::CAMERA_FOV_DYNAMICS_PARAMS.1,
                camera::CAMERA_FOV_DYNAMICS_PARAMS.2,
                70.0,
            ),
            aim_progress: 0.0,
            active_aim_time_s: 0.2,
            sound: SoundPlayManager::default(),
            tracers: TracerPool::default(),
            shells: ShellPool::default(),
            hand_shells: HandShellPool::default(),
            shell_sprites: Default::default(),
            uploaded_shells: HashSet::new(),
            bullet_holes: BulletHolePool::default(),
            dust: shells_decals::DustPool::default(),
            world_fx: WorldMuzzleFx::default(),
            pipeline_muzzle_flash: None,
            pipeline_muzzle_smoke: None,
            pipeline_bullet_hole: None,
            last_held_gun: None,
            last_held_ammo: 0,
            putting_away: None,
            putting_away_mounted: Vec::new(),
            put_away_until_ms: 0,
            pending_draw_gun: None,
            is_aiming: false,
            muzzle_flash_until_ms: 0,
            muzzle_light_until_ms: 0,
            last_world_fov_deg: 70.0,
            last_shell_poses: Vec::new(),
            last_depth_scale: first_person::VIEWMODEL_DEPTH_SCALE,
            last_tick_ms: 0,
            last_render_instant: None,
            elapsed_s: 0.0,
            fx: particles::ParticleSystem::default(),
            fx_ready: false,
            last_muzzle_view: None,
            last_shell_view: None,
            fx_pending_shot: false,
            fx_sprites: HashMap::new(),
            last_dt: 0.016,
            last_player_pos: None,
            walk_dist: 0.0,
            walk_prev: 0.0,
            walk_at: None,
            bob_val: 0.0,
            bob_prev: 0.0,
            last_vertical_vel: 0.0,
            last_on_ground: true,
            base_world_fov_deg: 70.0,
            gun_icons_ready: false,
            benches: None,
            ammo_boxes: Vec::new(),
            storages: Vec::new(),
            props: None,
            last_draw_switch_ms: 0,
            pending_draw_packet: false,
            third_person_held: HashMap::new(),
            last_tp_head_yaw_rad: 0.0,
        }
    }
}

/// Alpha levels pre-baked for each particle texture (the draw API tints colour only, so fading is
/// done by choosing one of these).
pub const FX_ALPHA_LEVELS: [f32; 3] = [1.0, 0.6, 0.3];

impl ClientRenderState {
    /// Parses the gunpack's particle definitions once.
    pub fn ensure_fx_defs(&mut self) {
        if self.fx_ready || !self.assets.loaded {
            return;
        }
        self.fx_ready = true;
        self.fx.defs.clear();
        for (stem, text) in &self.assets.particle_defs {
            match particles::ParticleDef::parse(text) {
                Ok(d) => self.fx.defs.push(d),
                Err(e) => log::warn!("[tacz] particle definition '{stem}': {e}"),
            }
        }
    }

    /// Uploads the textures of all particle definitions (client tick: needs a mutable host).
    pub fn upload_fx_textures(&mut self, host: &mut dyn ClientHost) {
        self.ensure_fx_defs();
        self.upload_shell_textures(host);
        // Plain glass, and a thermal sight's dull grey screen (no post effect to repaint the world).
        for (name, glass, veil) in [(LENS_SPRITE, [12, 10, 4], 34.0), (THERMAL_SPRITE, [58, 58, 60], 196.0)] {
            if self.uploaded_hud_textures.contains(name) {
                continue;
            }
            let Ok(ident) = Identifier::parse(name) else { continue };
            const SIDE: u32 = 64;
            let mut rgba = Vec::with_capacity((SIDE * SIDE * 4) as usize);
            for y in 0..SIDE {
                for x in 0..SIDE {
                    let d = |v: u32| (v as f32 + 0.5) / SIDE as f32 * 2.0 - 1.0;
                    let r = d(x).hypot(d(y));
                    // Clear to 0.82 of the radius, black from 0.97, nothing past the tube.
                    let edge = ((r - 0.82) / 0.15).clamp(0.0, 1.0);
                    let edge = edge * edge;
                    let alpha = if r > 1.06 { 0.0 } else { veil + edge * (255.0 - veil) };
                    let [cr, cg, cb] = glass.map(|c: u8| (c as f32 * (1.0 - edge) + 6.0 * edge) as u8);
                    rgba.extend([cr, cg, cb, alpha as u8]);
                }
            }
            if matches!(
                host.create_dynamic_texture(&ident, SIDE, SIDE, &rgba),
                Ok(()) | Err(DynamicTextureError::NameTaken)
            ) {
                self.uploaded_hud_textures.insert(name.into());
            }
        }
        if !self.uploaded_hud_textures.contains(LASER_SPRITE)
            && let Ok(ident) = Identifier::parse(LASER_SPRITE)
        {
            // White, opaque at the emitter (bottom row) and gone at the far end.
            let rgba: Vec<u8> = (0..16u8).flat_map(|row| [255, 255, 255, 12 + row * 14].repeat(2)).collect();
            if matches!(
                host.create_dynamic_texture(&ident, 2, 16, &rgba),
                Ok(()) | Err(DynamicTextureError::NameTaken)
            ) {
                self.uploaded_hud_textures.insert(LASER_SPRITE.into());
            }
        }
        let uploaded = |i: usize| {
            self.fx_sprites.contains_key(&(i, 0)) || self.fx_sprites.contains_key(&(i, usize::MAX))
        };
        if (0..self.fx.defs.len()).all(uploaded) {
            return;
        }
        for (i, def) in self.fx.defs.clone().iter().enumerate() {
            if self.fx_sprites.contains_key(&(i, 0)) || self.fx_sprites.contains_key(&(i, usize::MAX)) {
                continue;
            }
            let Ok(res) = ResourceId::parse(&def.texture) else { continue };
            let Some(mut tex) = self.assets.get_texture(&res).cloned() else {
                self.fx_sprites.insert((i, usize::MAX), (String::new(), 0.0, 0.0));
                continue;
            };
            // Horizon `c666da0+` standalone GPU textures have no 4 MiB atlas cap; allow native strips.
            while tex.width > 1024 || tex.height > 128 {
                tex = downscale_rgba_2x(&tex);
            }
            for (lvl, alpha) in FX_ALPHA_LEVELS.iter().enumerate() {
                let mut rgba = tex.rgba.clone();
                for px in rgba.chunks_exact_mut(4) {
                    if def.additive {
                        // Additive blending saturates towards white over bright scenes; the draw API
                        // only alpha-blends, so lift the colour to match the original's look.
                        for c in &mut px[..3] {
                            *c = (*c as f32 + (255.0 - *c as f32) * 0.6) as u8;
                        }
                    }
                    px[3] = (px[3] as f32 * alpha) as u8;
                }
                let id = format!("tacz:fx/{}_{lvl}", def.identifier.replace(':', "_"));
                let Ok(ident) = Identifier::parse(&id) else { continue };
                match host.create_dynamic_texture(&ident, tex.width, tex.height, &rgba) {
                    Ok(()) | Err(DynamicTextureError::NameTaken) => {
                        self.fx_sprites.insert((i, lvl), (id, tex.width as f32, tex.height as f32));
                    }
                    Err(e) => log::warn!("[tacz] particle texture '{id}' upload failed: {e:?}"),
                }
            }
        }
    }

    /// Casing textures are a few pixels wide, so all of them are uploaded once.
    fn upload_shell_textures(&mut self, host: &mut dyn ClientHost) {
        let wanted: Vec<ResourceId> = self
            .assets
            .ammo_displays
            .values()
            .filter_map(|a| a.shell.as_ref().and_then(|s| s.texture.clone()))
            .filter(|t| !self.uploaded_shells.contains(t))
            .collect();
        for res in wanted {
            let Some(tex) = self.assets.get_texture(&res) else { continue };
            let id = format!("tacz:shell/{}", res.to_string().replace([':', '/'], "_"));
            let Ok(ident) = Identifier::parse(&id) else { continue };
            match host.create_dynamic_texture(&ident, tex.width, tex.height, &tex.rgba) {
                Ok(()) | Err(DynamicTextureError::NameTaken) => {
                    self.shell_sprites.insert(res.to_string(), id);
                    self.uploaded_shells.insert(res);
                }
                Err(e) => log::warn!("[tacz] shell texture '{id}' upload failed: {e:?}"),
            }
        }
    }

    /// Copies the held gun's item state into the Lua state machine's inputs.
    pub fn set_held_item_env(
        &mut self,
        item: &crate::gun_fsm::item_state::GunItemState,
        max_ammo: u32,
    ) {
        use crate::gunpack::gun_data::FireMode;
        let env = &mut self.anim_fsm.env;
        env.fire_mode = match item.fire_mode {
            FireMode::Auto => 0,
            FireMode::Semi => 1,
            FireMode::Burst => 2,
            FireMode::Unknown => 3,
        };
        env.ammo = item.ammo_count as i64;
        env.max_ammo = max_ammo as i64;
        env.bullet_in_barrel = item.has_bullet_in_barrel;
        env.over_heat = item.overheated;
        env.attachments = item
            .attachments
            .iter()
            .map(|(k, v)| {
                let name = match k {
                    crate::gunpack::item_data::AttachmentType::Scope => "SCOPE",
                    crate::gunpack::item_data::AttachmentType::Muzzle => "MUZZLE",
                    crate::gunpack::item_data::AttachmentType::Stock => "STOCK",
                    crate::gunpack::item_data::AttachmentType::Grip => "GRIP",
                    crate::gunpack::item_data::AttachmentType::Laser => "LASER",
                    crate::gunpack::item_data::AttachmentType::ExtendedMag => "EXTENDED_MAG",
                    crate::gunpack::item_data::AttachmentType::None => "NONE",
                };
                (name.to_owned(), v.attachment_id.to_string())
            })
            .collect();
    }

    /// Updates store-dependent `SmEnv` fields (`mag_ext`, `has_ammo_to_consume`,
    /// `shoot_interval_ms`) and `active_aim_time_s` (`AdsModifier`, P1-M2 / P2-C5).
    pub fn sync_held_gun_env_from_store(
        &mut self,
        store: &GunPackStore,
        item: &crate::gun_fsm::item_state::GunItemState,
        has_reserve_ammo: bool,
    ) {
        use crate::gunpack::gun_data::FireMode;
        use crate::gunpack::item_data::AttachmentType;
        let mag_ext = item
            .attachment(AttachmentType::ExtendedMag)
            .and_then(|att| {
                store
                    .attachments_index
                    .get(&att.attachment_id)
                    .and_then(|idx| store.attachments_data.get(&idx.data))
                    .or_else(|| store.attachments_data.get(&att.attachment_id))
            })
            .map_or(0, |d| d.extended_mag_level as i64);
        self.anim_fsm.env.mag_ext = mag_ext;
        if let Some(gd) = store.get_gun_data(&item.gun_id) {
            // Match `ModernKineticGunScriptAPI.java:223` (`bolt != Bolt.OPEN_BOLT`) and `useDummyAmmo`.
            self.anim_fsm.env.bullet_in_barrel = item.has_bullet_in_barrel
                && gd.bolt != crate::gunpack::gun_data::BoltType::OpenBolt;
            self.anim_fsm.env.has_ammo_to_consume = gd.reload.infinite
                || if item.uses_dummy_ammo() {
                    item.dummy_ammo > 0
                } else {
                    has_reserve_ammo
                };
            self.anim_fsm.env.over_heat = gd.heat.is_some() && item.overheated;
            self.anim_fsm.env.heat_progress = gd
                .heat
                .as_ref()
                .filter(|h| h.max > 0.0)
                .map_or(0.0, |h| (item.heat_amount / h.max).clamp(0.0, 1.0) as f64);
            if let Some(cd) = gd.charging_for(item.fire_mode) {
                self.anim_fsm.env.max_charge = cd.max_charge as f64;
                self.anim_fsm.env.charge_threshold = cd.fire_threshold as f64;
            } else {
                self.anim_fsm.env.max_charge = 0.0;
                self.anim_fsm.env.charge_threshold = 0.0;
            }
            let cache = crate::gun_fsm::attachment_cache::AttachmentCacheProperty::recompute(
                gd, item, store, None,
            )
            .ok();
            self.active_aim_time_s = cache.as_ref().map_or(gd.aim_time, |c| c.ads_time).max(0.0);
            let rpm = cache
                .as_ref()
                .map_or(gd.rpm, |c| c.rpm)
                .max(1);
            let interval_ms = match item.fire_mode {
                FireMode::Burst => crate::gun_fsm::shoot::burst_min_interval_ms(gd, rpm),
                _ => crate::gun_fsm::shoot::rpm_to_interval_ms_with_heat(rpm, gd, item),
            };
            self.anim_fsm.env.shoot_interval_ms = interval_ms.max(0) as f64;
        }
    }

    /// Updates walking inputs from the local player's movement since the last tick.
    pub fn set_movement_env(
        &mut self,
        pos: [f64; 3],
        keys: [bool; 5],
        is_sprinting_entity: bool,
        on_ground: bool,
        is_crouching: bool,
    ) {
        let [w, a, s, d, _sprint_key] = keys;
        let (dx, dz) = match self.last_player_pos {
            Some(p) => (pos[0] - p[0], pos[2] - p[2]),
            None => (0.0, 0.0),
        };
        let dy = self.last_player_pos.map(|p| pos[1] - p[1]).unwrap_or(0.0);
        self.last_player_pos = Some(pos);
        self.last_vertical_vel = (dy as f32).clamp(-1.5, 1.5);
        self.last_on_ground = on_ground;
        let speed = (dx * dx + dz * dz).sqrt();
        self.walk_prev = self.walk_dist;
        self.bob_prev = self.bob_val;
        self.walk_at = Some(Instant::now());
        // Vanilla's `walkDist`, which TaCZ steps the walk and run cycles by: 0.6 of the ground
        // covered, and nothing in the air or in flight.
        if on_ground {
            self.walk_dist += speed * 0.6;
        }
        let bob_target = if on_ground { (speed as f32).min(0.1) } else { 0.0 };
        self.bob_val += (bob_target - self.bob_val) * 0.4;
        let env = &mut self.anim_fsm.env;
        env.walk_dist = self.walk_prev;
        env.input_up = w;
        env.input_down = s;
        env.input_left = a;
        env.input_right = d;
        env.on_ground = self.last_on_ground;
        env.crouching = is_crouching;
        // Exact match to TaCZ `TickAnimationEvent.java:31-37`: driven by `input.getMoveVector()`,
        // NOT horizontal velocity (so abrupt W->S reversals crossfade smoothly without snapping to
        // idle, and airborne motion stays in run/walk so Lua blends into run_hold/idle).
        let move_x = (d as i32 - a as i32) as f32;
        let move_z = (w as i32 - s as i32) as f32;
        let has_move_input = (move_x * move_x + move_z * move_z) > 0.0001;
        let is_moving_slowly = is_crouching || env.crawl;
        let kind = if !is_moving_slowly && is_sprinting_entity {
            "run"
        } else if !is_moving_slowly && has_move_input {
            "walk"
        } else {
            "idle"
        };
        self.anim_fsm.set_movement(kind);
    }

    /// Resolves the mod's custom WGSL render pipelines (`tacz:muzzle_flash`, `tacz:muzzle_smoke`,
    /// `tacz:bullet_hole`) during `client_setup` and after every `client_resources_reloaded`.
    pub fn resolve_render_pipelines(&mut self, host: &dyn ClientHost) {
        let resolve = |id_str: &str| -> Option<RenderPipelineRef> {
            let ident = Identifier::parse(id_str).ok()?;
            match host.render_assets().render_pipeline(&ident) {
                Ok(p) => Some(p),
                Err(e) => {
                    log::warn!("[tacz] render pipeline '{id_str}' unavailable: {e:?}");
                    None
                }
            }
        };
        self.pipeline_muzzle_flash = resolve("tacz:muzzle_flash");
        self.pipeline_muzzle_smoke = resolve("tacz:muzzle_smoke");
        self.pipeline_bullet_hole = resolve("tacz:bullet_hole");
    }

    /// Lazily loads and bakes a 3D shell casing model (`geo_models/shell/*.json`).
    pub fn get_or_bake_shell_model(&mut self, model_id: &ResourceId) -> Option<Arc<BakedGeoModel>> {
        if let Some(cached) = self.baked_shell_models.get(model_id) {
            return cached.clone();
        }
        let baked = self
            .assets
            .read_geo_json(model_id)
            .and_then(|json| parse_bedrock_geo(&json).ok())
            .map(|geo| Arc::new(bake_model(&geo)));
        self.baked_shell_models.insert(model_id.clone(), baked.clone());
        baked
    }

    /// An attachment's model, set up to be looked through at its `view` (1-based) and `scope` flag.
    pub fn get_or_bake_attachment(&mut self, model_id: &ResourceId, view: u8, scope: bool) -> Option<Arc<BakedGeoModel>> {
        if let Some(entries) = self.baked_attachment_models.get(model_id)
            && let Some((_, _, cached)) = entries.iter().find(|(v, s, _)| *v == view && *s == scope)
        {
            return cached.clone();
        }
        let baked = self
            .assets
            .read_geo_json(model_id)
            .and_then(|json| parse_bedrock_geo(&json).ok())
            .map(|geo| {
                let mut model = bake_model(&geo);
                reticle::look_through(&mut model, view);
                reticle::clip_to_lenses(&mut model, scope);
                model.rebuild_parts();
                Arc::new(model)
            });
        self.baked_attachment_models
            .entry(model_id.clone())
            .or_default()
            .push((view, scope, baked.clone()));
        baked
    }

    /// Resets all client render/animation state when leaving a world / returning to menu.
    pub fn reset_session(&mut self, host: Option<&dyn ClientHost>) {
        self.sound.stop_all(host);
        self.anim_fsm.reset();
        self.putting_away = None;
        self.putting_away_mounted.clear();
        self.pending_draw_gun = None;
        self.put_away_until_ms = 0;
        self.last_held_gun = None;
        self.is_aiming = false;
        self.muzzle_flash_until_ms = 0;
        self.muzzle_light_until_ms = 0;
        self.recoil.reset();
        self.sway.reset();
        self.ads_dynamics = SecondOrderDynamics::new(
            camera::AIMING_DYNAMICS_PARAMS.0 * TACZ_SPRING_RATE_SCALE,
            camera::AIMING_DYNAMICS_PARAMS.1,
            camera::AIMING_DYNAMICS_PARAMS.2,
            0.0,
        );
        self.world_fov_dynamics = SecondOrderDynamics::new(
            camera::CAMERA_FOV_DYNAMICS_PARAMS.0 * TACZ_SPRING_RATE_SCALE,
            camera::CAMERA_FOV_DYNAMICS_PARAMS.1,
            camera::CAMERA_FOV_DYNAMICS_PARAMS.2,
            self.base_world_fov_deg.max(1.0),
        );
        self.item_model_fov_dynamics = SecondOrderDynamics::new(
            camera::CAMERA_FOV_DYNAMICS_PARAMS.0 * TACZ_SPRING_RATE_SCALE,
            camera::CAMERA_FOV_DYNAMICS_PARAMS.1,
            camera::CAMERA_FOV_DYNAMICS_PARAMS.2,
            70.0,
        );
        self.active_aim_time_s = 0.2;
        self.fx.clear();
        self.world_fx.clear();
        self.hand_shells.clear();
        self.last_shell_poses.clear();
        self.last_player_pos = None;
        self.walk_dist = 0.0;
        self.walk_prev = 0.0;
        self.walk_at = None;
        self.bob_val = 0.0;
        self.bob_prev = 0.0;
        self.last_render_instant = None;
        self.last_draw_switch_ms = 0;
        self.pending_draw_packet = false;
        self.third_person_held.clear();
        self.remote_mounted_cache.clear();
        self.last_tp_head_yaw_rad = 0.0;
        pip_scope::reset_all();
    }

    /// Clears active weapon animations/sounds when the local player dies.
    pub fn clear_held_on_death(&mut self, host: Option<&dyn ClientHost>) {
        // Match `SoundPlayManager` reset on death: stop all active sounds, not only interruptible.
        self.sound.stop_all(host);
        self.anim_fsm.reset();
        self.putting_away = None;
        self.putting_away_mounted.clear();
        self.pending_draw_gun = None;
        self.put_away_until_ms = 0;
        self.last_held_gun = None;
        self.is_aiming = false;
        self.muzzle_light_until_ms = 0;
        self.recoil.reset();
        self.sway.reset();
        self.pending_draw_packet = false;
        self.fx.clear();
        self.world_fx.clear();
        self.hand_shells.clear();
        self.last_shell_poses.clear();
        pip_scope::reset_all();
    }
    /// Ensures `self.assets` is loaded and refreshes all dependent caches whenever the gunpack
    /// directory fingerprint changes or `reload_gen` advances (e.g. `/tacz reload`).
    pub fn ensure_assets_loaded(&mut self, tacz_dir: &Path) {
        if !self.assets.loaded {
            self.assets.load_from_dir(tacz_dir);
        }
    }

    /// Synchronizes client gunpack assets and dependent caches with `reload_gen` / `tacz_dir`.
    pub fn sync_assets_with_reload(&mut self, tacz_dir: &Path, reload_gen: u64) {
        if !self.assets.loaded || self.synced_reload_gen != reload_gen {
            let was_loaded = self.assets.loaded;
            self.assets.load_from_dir(tacz_dir);
            self.synced_reload_gen = reload_gen;
            if was_loaded {
                self.baked_models.clear();
                self.baked_shell_models.clear();
                self.baked_attachment_models.clear();
                self.failed_models.clear();
                self.script_map_cache = None;
                self.cached_mounted_key = None;
                self.cached_mounted.clear();
                self.remote_mounted_cache.clear();
                self.cached_flash_tex = None;
                self.failed_gun_uv_textures.clear();
                self.active_gun_uv_source = None;
                self.active_hud_slot_source = None;
                self.active_hud_empty_slot_source = None;
                self.active_flash_slot_source = None;
                self.hud_retry_after_ms.clear();
                self.failed_hud_textures.clear();
                self.gun_icons_ready = false;
                self.benches = None;
                self.ammo_boxes.clear();
                self.storages.clear();
                self.reticle_textures.clear();
                self.uploaded_shells.clear();
                self.shell_sprites.clear();
            }
        }
    }

    /// Marks stitched GUI atlas lookup tables stale so they are re-queried after resource reload.
    pub fn invalidate_atlas_sprites(&mut self) {
        self.atlas_ui_sprites.clear();
        self.atlas_slot_sprites.clear();
        self.atlas_sprites_indexed = false;
    }

    /// Looks up a static UI/HUD/crosshair sprite in the stitched `tacz:ui` atlas.
    pub fn ui_atlas_sprite(&self, resource_key: &str) -> Option<(&str, u32, u32)> {
        self.atlas_ui_sprites
            .get(resource_key)
            .map(|(s, w, h)| (s.as_str(), *w, *h))
    }

    /// Looks up a gunpack slot icon in the stitched `tacz:slot_icons` atlas.
    pub fn slot_atlas_sprite(&self, tex_id: &ResourceId) -> Option<(&str, u32, u32)> {
        let key = format!("{}/{}", tex_id.namespace(), tex_id.path().trim_start_matches('/'));
        self.atlas_slot_sprites
            .get(&key)
            .map(|(s, w, h)| (s.as_str(), *w, *h))
    }

    /// Returns (and lazily bakes) the Bedrock 3D model for `gun_id`, logging failures once.
    pub fn get_or_bake_gun_model(
        &mut self,
        store: &GunPackStore,
        gun_id: &ResourceId,
    ) -> Option<&Arc<BakedGeoModel>> {
        let canonical_id = store
            .normalize_gun_id(gun_id)
            .unwrap_or_else(|| gun_id.clone());
        if self.baked_models.contains_key(&canonical_id) {
            return self.baked_models.get(&canonical_id);
        }
        // A failed bake is retried every few seconds (assets may still have been loading).
        if let Some(&failed_at) = self.failed_models.get(&canonical_id) {
            if now_millis() - failed_at < 3000 {
                return None;
            }
            self.failed_models.remove(&canonical_id);
        }

        let Some(disp) = self.assets.resolve_gun_display(store, &canonical_id).cloned() else {
            log::warn!(
                "[tacz] display not found for gun_id='{}' (canonical='{}', index_display={:?}, loaded_displays={})",
                gun_id,
                canonical_id,
                store.get_gun_display_id(&canonical_id),
                self.assets.gun_displays.len(),
            );
            self.failed_models.insert(canonical_id, now_millis());
            return None;
        };
        let Some(model_id) = disp.model.as_ref() else {
            log::warn!("[tacz] display for '{}' has no 'model' field", canonical_id);
            self.failed_models.insert(canonical_id, now_millis());
            return None;
        };
        let Some(geo_json) = self.assets.read_geo_json(model_id) else {
            log::warn!(
                "[tacz] geo model '{}' not found for '{}' (geo_sources={})",
                model_id,
                canonical_id,
                self.assets.geo_sources_len(),
            );
            self.failed_models.insert(canonical_id, now_millis());
            return None;
        };
        let geo = match parse_bedrock_geo(&geo_json) {
            Ok(g) => g,
            Err(e) => {
                log::warn!(
                    "[tacz] failed to parse geo model '{}' for '{}': {e}",
                    model_id,
                    canonical_id
                );
                self.failed_models.insert(canonical_id, now_millis());
                return None;
            }
        };
        let baked = bake_model(&geo);
        log::info!(
            "[tacz] loaded gun model '{}' for '{}' (bones={}, texture={:?}, hud={:?})",
            model_id,
            canonical_id,
            baked.bones.len(),
            disp.texture,
            disp.hud,
        );
        self.baked_models.insert(canonical_id.clone(), Arc::new(baked));
        self.baked_models.get(&canonical_id)
    }

    /// Uploads the held gun's UV texture via `create_dynamic_texture`, freeing any previous gun UV texture
    /// so we stay well within Horizon's per-mod dynamic texture budget.
    pub fn ensure_gun_uv_texture_uploaded(
        &mut self,
        host: &mut dyn ClientHost,
        store: &GunPackStore,
        gun_id: &ResourceId,
    ) {
        let Some(disp) = self.assets.resolve_gun_display(store, gun_id).cloned() else {
            return;
        };
        let Some(tex_res) = disp.texture.clone() else {
            return;
        };
        if self.active_gun_uv_source.as_ref() == Some(&tex_res) {
            return;
        }
        if self.failed_gun_uv_textures.contains(&tex_res) {
            return;
        }

        // One persistent 512x512 image, updated on every gun change. Creating and freeing a new
        // image per gun fragments the mod's half of the atlas page until `NoSlot` leaves guns white.
        let sprite_id = "tacz:gun_uv_active".to_owned();
        let Ok(ident) = Identifier::parse(&sprite_id) else {
            self.failed_gun_uv_textures.insert(tex_res);
            return;
        };
        let Some(tex) = self.assets.get_texture(&tex_res).cloned() else {
            log::warn!("[tacz] gun uv texture '{tex_res}' not found or failed to decode");
            self.failed_gun_uv_textures.insert(tex_res);
            return;
        };
        // UVs are normalised, so any texture can be resampled (nearest) onto the fixed canvas.
        let canvas = resample_nearest(&tex, GUN_UV_CANVAS, GUN_UV_CANVAS);

        let result = if self.active_gun_uv_sprite.is_some() {
            host.update_dynamic_texture(&ident, canvas.width, canvas.height, &canvas.rgba)
        } else {
            host.create_dynamic_texture(&ident, canvas.width, canvas.height, &canvas.rgba)
        };
        match result {
            Ok(()) | Err(DynamicTextureError::NameTaken) => {
                self.active_gun_uv_sprite = Some(sprite_id);
                self.active_gun_uv_source = Some(tex_res);
            }
            Err(e) => {
                log::warn!("[tacz] gun uv texture upload for '{tex_res}' failed: {e:?}");
                // No room right now: retry on a later tick instead of giving up for good.
                if !matches!(e, DynamicTextureError::NoSlot | DynamicTextureError::OverBudget) {
                    self.failed_gun_uv_textures.insert(tex_res);
                }
            }
        }
    }

    /// Resolves a third-person UV sprite for a remote player's gun, reusing the local player's
    /// active 512×512 slot when both share the same gun texture.
    pub fn resolve_remote_gun_sprite(&self, store: &GunPackStore, gun_id: &ResourceId) -> Option<String> {
        let tex_res = self.assets.resolve_gun_display(store, gun_id)?.texture.as_ref()?;
        if self.active_gun_uv_source.as_ref() == Some(tex_res) {
            return self.active_gun_uv_sprite.clone();
        }
        self.remote_gun_uv_sprites.get(tex_res).cloned()
    }

    /// Ensures up to [`MAX_REMOTE_GUN_UV_SLOTS`] distinct gun UV textures seen on remote players
    /// are uploaded into persistent 256×256 dynamic atlas slots (`tacz:gun_uv_3p/<slot>`).
    pub fn ensure_remote_gun_uv_textures(
        &mut self,
        host: &mut dyn ClientHost,
        store: &GunPackStore,
        local_entity_id: Option<u32>,
    ) {
        self.remote_mounted_cache
            .retain(|id, _| self.third_person_held.contains_key(id));
        let mut active_remote_tex: HashSet<ResourceId> = HashSet::new();
        let mut wanted: Vec<ResourceId> = Vec::new();
        for (&ent_id, (item, _)) in &self.third_person_held {
            if Some(ent_id) == local_entity_id {
                continue;
            }
            let Some(tex_res) = self
                .assets
                .resolve_gun_display(store, &item.gun_id)
                .and_then(|d| d.texture.clone())
            else {
                continue;
            };
            if self.active_gun_uv_source.as_ref() == Some(&tex_res)
                || self.failed_gun_uv_textures.contains(&tex_res)
            {
                continue;
            }
            if active_remote_tex.insert(tex_res.clone())
                && !self.remote_gun_uv_sprites.contains_key(&tex_res)
            {
                wanted.push(tex_res);
            }
        }
        for tex_res in wanted {
            let Some(tex) = self.assets.get_texture(&tex_res).cloned() else {
                self.failed_gun_uv_textures.insert(tex_res);
                continue;
            };
            let canvas = resample_nearest(&tex, REMOTE_GUN_UV_CANVAS, REMOTE_GUN_UV_CANVAS);
            let slot_idx = if let Some(empty) = self
                .remote_gun_uv_slots
                .iter()
                .position(|s| s.is_none())
            {
                empty
            } else if self.remote_gun_uv_slots.len() < MAX_REMOTE_GUN_UV_SLOTS {
                self.remote_gun_uv_slots.push(None);
                self.remote_gun_uv_slots.len() - 1
            } else {
                let len = self.remote_gun_uv_slots.len();
                let evict = (0..len)
                    .map(|off| (self.remote_gun_uv_cursor + off) % len)
                    .find(|&idx| {
                        self.remote_gun_uv_slots[idx]
                            .as_ref()
                            .is_none_or(|old| !active_remote_tex.contains(old))
                    });
                let Some(idx) = evict else {
                    break;
                };
                self.remote_gun_uv_cursor = (idx + 1) % len;
                idx
            };
            let sprite_id = format!("tacz:gun_uv_3p/{slot_idx}");
            let Ok(ident) = Identifier::parse(&sprite_id) else {
                self.failed_gun_uv_textures.insert(tex_res);
                continue;
            };
            let is_existing = self.remote_gun_uv_slots[slot_idx].is_some();
            let result = if is_existing {
                host.update_dynamic_texture(&ident, canvas.width, canvas.height, &canvas.rgba)
            } else {
                host.create_dynamic_texture(&ident, canvas.width, canvas.height, &canvas.rgba)
            };
            match result {
                Ok(()) | Err(DynamicTextureError::NameTaken) => {
                    if let Some(old) = self.remote_gun_uv_slots[slot_idx].replace(tex_res.clone()) {
                        self.remote_gun_uv_sprites.remove(&old);
                    }
                    self.remote_gun_uv_sprites.insert(tex_res, sprite_id);
                }
                Err(e) => {
                    log::warn!("[tacz] remote gun uv upload for '{tex_res}' failed: {e:?}");
                    if !matches!(e, DynamicTextureError::NoSlot | DynamicTextureError::OverBudget) {
                        self.failed_gun_uv_textures.insert(tex_res);
                    }
                }
            }
        }
    }

    /// Loads animations for `gun_id` into `self.anim_fsm` when the held gun changes.
    pub fn switch_held_gun(
        &mut self,
        host: Option<&dyn ClientHost>,
        store: &GunPackStore,
        gun_id: &ResourceId,
    ) {
        self.last_held_gun = Some(gun_id.clone());
        self.sound.stop_interruptible(host);
        if let Some(gd) = store.get_gun_data(gun_id) {
            self.anim_fsm.env.put_away_time = gd.put_away_time.max(0.0) as f64;
            self.active_aim_time_s = gd.aim_time.max(0.0);
        } else {
            self.active_aim_time_s = 0.2;
        }
        self.aim_progress = 0.0;
        self.ads_dynamics.snap_to(0.0);
        self.anim_fsm.env.last_shoot_ms = -1.0;

        let Some(disp) = self.assets.resolve_gun_display(store, gun_id).cloned() else {
            log::warn!("[tacz] switch_held_gun: display not found for '{}'", gun_id);
            return;
        };
        let clips = disp
            .animation
            .as_ref()
            .and_then(|id| self.assets.read_animation_json(id))
            .and_then(|txt| parse_bedrock_animations(&txt).ok())
            .unwrap_or_default();

        let fallback = disp
            .use_default_animation
            .as_deref()
            .and_then(|kind| {
                let path = match kind {
                    "pistol" => "pistol_default",
                    _ => "rifle_default",
                };
                let id = ResourceId::parse(&format!("tacz:{path}")).ok()?;
                self.assets
                    .read_animation_json(&id)
                    .or_else(|| {
                        let h = host?;
                        let mod_ident =
                            Identifier::parse(&format!("tacz:animations/{path}.animation.json"))
                                .ok()?;
                        let bytes =
                            h.resource(mod_api::PackType::ClientResources, &mod_ident)?;
                        String::from_utf8(bytes).ok()
                    })
            })
            .and_then(|txt| parse_bedrock_animations(&txt).ok());

        self.anim_fsm.set_clips(clips, fallback);
        let entry = disp
            .state_machine
            .clone()
            .or_else(|| ResourceId::parse("tacz:default_state_machine").ok());
        let params = disp.state_machine_param.clone().unwrap_or_default();
        let scripts = self
            .script_map_cache
            .get_or_insert_with(|| Arc::new(anim_sm::script_map(&self.assets.scripts)))
            .clone();
        if let Some(entry_id) = entry {
            self.anim_fsm.attach_state_machine_shared(scripts, &entry_id, &params);
        }
        self.anim_fsm.trigger_draw();
        // Immediately snapshot `draw` at t=0.0 so the very first render frame shows the draw pose
        // instead of flashing static `idle` for one or more frames before the next tick.
        let _ = self.anim_fsm.tick(0.0);
        self.last_draw_switch_ms = now_millis();
        self.last_render_instant = Some(Instant::now());
        self.recoil.reset();
        self.sway.reset();
        self.last_shell_poses.clear();
    }

    /// Advances animations, ADS spring dynamics, recoil, and idle sway on every render frame
    /// (`Hooks::render_hand`) using high-resolution `Instant` delta time for smooth 60-240+ FPS motion.
    pub fn advance_render_frame(
        &mut self,
        host: Option<&dyn ClientHost>,
        store: &GunPackStore,
    ) {
        let now = Instant::now();
        let dt_s = self
            .last_render_instant
            .map(|prev| now.duration_since(prev).as_secs_f32().clamp(0.0, 0.05))
            .unwrap_or(1.0 / 60.0);
        self.last_render_instant = Some(now);
        if dt_s <= 0.0 {
            return;
        }

        self.elapsed_s += dt_s;
        self.last_dt = dt_s;
        if self.is_aiming && self.anim_fsm.is_inspecting() {
            self.anim_fsm.interrupt_inspect_for_aim();
            self.sound.stop_interruptible(host);
        }
        if let Some(gd) = self.last_held_gun.as_ref().and_then(|g| store.get_gun_data(g))
            && ((gd.force_aim_exit_on_reload && self.anim_fsm.is_reloading())
                || (gd.force_aim_exit_on_bolt
                    && self.anim_fsm.state == anim_fsm::GunAnimState::Bolt))
        {
            self.is_aiming = false;
        }
        // Match TaCZ `LocalPlayerAim.aimProgressCalculate` (`f1`) +
        // `FirstPersonRenderGunEvent.java:118-119` (`f2 = AIMING_DYNAMICS.update(f1)`).
        // `ads_dynamics` is initialized with `AIMING_DYNAMICS_PARAMS.0 * TACZ_SPRING_RATE_SCALE`,
        // so stepping with real `dt_s` reproduces TaCZ's 6 ms / 0.05 background spring thread.
        let next_ads = camera::step_aim_progress(
            self.aim_progress,
            self.is_aiming,
            dt_s,
            self.active_aim_time_s,
        );
        self.aim_progress = next_ads;
        let _ = self.ads_dynamics.update(dt_s, next_ads);
        self.anim_fsm.env.aiming = self.is_aiming;
        self.anim_fsm.env.aim_progress = if !self.is_aiming && next_ads <= 0.005 {
            0.0
        } else {
            next_ads.clamp(0.0, 1.0) as f64
        };
        self.anim_fsm.env.now_ms = now_millis() as f64;
        self.anim_fsm.env.shoot_cooldown_ms = if self.anim_fsm.env.last_shoot_ms > 0.0 {
            (self.anim_fsm.env.last_shoot_ms + self.anim_fsm.env.shoot_interval_ms
                - self.anim_fsm.env.now_ms)
                .max(0.0)
        } else {
            0.0
        };
        // Walk and run animations are driven by distance walked, which only moves at 20 Hz.
        if let Some(at) = self.walk_at {
            let part = f64::from(now.duration_since(at).as_secs_f32() / 0.05).clamp(0.0, 1.0);
            self.anim_fsm.env.walk_dist = self.walk_prev + (self.walk_dist - self.walk_prev) * part;
        }
        self.recoil.tick(dt_s);
        self.hand_shells.tick(dt_s);
        self.world_fx.tick(dt_s);

        let (yaw_deg, pitch_deg) = host
            .and_then(|h| h.local_player().and_then(|p| p.entity().rotation(h)))
            .map(|r| (Some(r[0]), Some(r[1])))
            .unwrap_or((None, None));
        self.sway
            .update(dt_s, yaw_deg, pitch_deg, self.last_vertical_vel, self.last_on_ground);

        let anim_sounds = self.anim_fsm.tick(dt_s);
        if !anim_sounds.is_empty() {
            let disp = self
                .last_held_gun
                .as_ref()
                .and_then(|gid| self.assets.resolve_gun_display(store, gid).cloned());
            let listener_pos = host.and_then(|h| {
                let p = h.local_player()?;
                let pos = p.entity().position(h)?;
                let eye = p.entity().eye_height(h).unwrap_or(1.62);
                Some([pos[0], pos[1] + eye, pos[2]])
            });
            for key in anim_sounds {
                self.sound.play_gun_sound_at(
                    host,
                    &mut self.assets,
                    disp.as_deref(),
                    &key,
                    0.7,
                    1.0,
                    false,
                    listener_pos,
                    16,
                );
            }
        }
    }

    /// Advances world-space effects (tracers, shells, bullet holes) on client tick,
    /// and falls back to advancing animations only if `render_hand` has not run recently.
    pub fn tick(&mut self, host: Option<&dyn ClientHost>, store: &GunPackStore, now_ms: i64) {
        let dt_s = if self.last_tick_ms == 0 {
            0.05
        } else {
            ((now_ms - self.last_tick_ms) as f32 / 1000.0).clamp(0.001, 0.1)
        };
        self.last_tick_ms = now_ms;

        self.tracers.tick(dt_s);
        self.shells.tick(dt_s);
        self.bullet_holes.tick(dt_s);
        self.dust.tick(dt_s);

        let render_stale = self
            .last_render_instant
            .map(|prev| prev.elapsed().as_secs_f32() > 0.08)
            .unwrap_or(true);
        if render_stale {
            self.advance_render_frame(host, store);
        }
    }
}

/// Side of the fixed gun-skin canvas (raised to 1024 on Horizon `c666da0+` standalone GPU textures).
const GUN_UV_CANVAS: u32 = 1024;
/// Side and maximum persistent slot count for remote-player third-person gun skins.
const REMOTE_GUN_UV_CANVAS: u32 = 512;
const MAX_REMOTE_GUN_UV_SLOTS: usize = 4;

/// Nearest-neighbour resample of `tex` to `w` x `h` (exact for integer factors).
fn resample_nearest(tex: &DecodedTexture, w: u32, h: u32) -> DecodedTexture {
    let mut rgba = vec![0u8; (w * h * 4) as usize];
    for y in 0..h {
        let sy = ((y as u64 * tex.height as u64) / h as u64) as u32;
        for x in 0..w {
            let sx = ((x as u64 * tex.width as u64) / w as u64) as u32;
            let si = ((sy * tex.width + sx) * 4) as usize;
            let di = ((y * w + x) * 4) as usize;
            rgba[di..di + 4].copy_from_slice(&tex.rgba[si..si + 4]);
        }
    }
    DecodedTexture { width: w, height: h, rgba }
}

pub fn downscale_rgba_2x(tex: &DecodedTexture) -> DecodedTexture {
    let nw = (tex.width / 2).max(1);
    let nh = (tex.height / 2).max(1);
    let mut rgba = vec![0u8; (nw * nh * 4) as usize];
    for y in 0..nh {
        for x in 0..nw {
            let sx = (x * 2).min(tex.width.saturating_sub(1));
            let sy = (y * 2).min(tex.height.saturating_sub(1));
            let sx1 = (sx + 1).min(tex.width.saturating_sub(1));
            let sy1 = (sy + 1).min(tex.height.saturating_sub(1));
            let p00 = ((sy * tex.width + sx) * 4) as usize;
            let p10 = ((sy * tex.width + sx1) * 4) as usize;
            let p01 = ((sy1 * tex.width + sx) * 4) as usize;
            let p11 = ((sy1 * tex.width + sx1) * 4) as usize;
            let dst = ((y * nw + x) * 4) as usize;
            // Skins are cut out (alpha 0 or 255): averaging alpha would make them see-through, and
            // averaging in clear texels would darken the edges.
            let texels = [p00, p10, p01, p11];
            let alpha = texels.map(|p| u32::from(tex.rgba[p + 3]));
            let weight: u32 = alpha.iter().sum();
            for c in 0..3 {
                let sum: u32 = texels.iter().zip(alpha).map(|(&p, a)| u32::from(tex.rgba[p + c]) * a).sum();
                rgba[dst + c] = sum.checked_div(weight).unwrap_or(0) as u8;
            }
            rgba[dst + 3] = alpha.into_iter().max().unwrap_or(0) as u8;
        }
    }
    DecodedTexture {
        width: nw,
        height: nh,
        rgba,
    }
}

#[cfg(test)]
mod all_guns_tests {
    use super::*;
    use crate::gunpack::meta::Version;
    use crate::gunpack::store::GunPackStore;
    use std::path::Path;

    /// Every gun of the reference gunpack must bake a model, find its texture, animations and slot icon.
    #[test]
    fn every_reference_gun_bakes_a_model() {
        let dir = Path::new(r"C:\Users\admin\AppData\Roaming\ModrinthApp\profiles\NeoForge 1.21.1\tacz");
        if !dir.is_dir() {
            return;
        }
        let store = GunPackStore::load_from_dir(dir, &Version::parse("1.21.1").unwrap()).unwrap();
        let mut cr = ClientRenderState::default();
        cr.assets.load_from_dir(dir);
        let mut bad = Vec::new();
        for gun_id in store.guns_index.keys() {
            if cr.get_or_bake_gun_model(&store, gun_id).is_none() {
                let why = cr
                    .assets
                    .resolve_gun_display(&store, gun_id)
                    .and_then(|d| d.model.clone())
                    .and_then(|m| cr.assets.read_geo_json(&m))
                    .map(|j| parse_bedrock_geo(&j).err().unwrap_or_default());
                bad.push(format!("{gun_id}: {why:?}"));
                continue;
            }
            let disp = cr.assets.resolve_gun_display(&store, gun_id).cloned().unwrap();
            if disp.texture.as_ref().is_none_or(|t| cr.assets.get_texture(t).is_none()) {
                bad.push(format!("{gun_id}: texture"));
            }
            if disp.slot.as_ref().is_none_or(|t| cr.assets.get_texture(t).is_none()) {
                bad.push(format!("{gun_id}: slot"));
            }
        }
        assert!(bad.is_empty(), "guns failing: {bad:?}");
    }
}

#[cfg(test)]
mod display_parse_debug {
    use crate::client_render::display_data::GunDisplay;
    use crate::gunpack::jsonc::from_jsonc_str;
    #[test]
    fn parse_displays_of_failing_guns() {
        let base = r"C:\Users\admin\AppData\Roaming\ModrinthApp\profiles\NeoForge 1.21.1\tacz\tacz_default_gun\assets\tacz\display\guns";
        if !std::path::Path::new(base).is_dir() { return; }
        let mut errs = Vec::new();
        for e in std::fs::read_dir(base).unwrap().flatten() {
            let t = std::fs::read_to_string(e.path()).unwrap();
            if let Err(err) = from_jsonc_str::<GunDisplay>(&t) {
                errs.push(format!("{:?}: {err}", e.file_name()));
            }
        }
        assert!(errs.is_empty(), "{errs:?}");
    }
}

#[cfg(test)]
mod ammo_display_tests {
    use crate::client_render::display_data::AmmoDisplay;
    use crate::gunpack::jsonc::from_jsonc_str;

    #[test]
    fn ammo_displays_parse_with_hit_particles() {
        let base = r"C:\Users\admin\AppData\Roaming\ModrinthApp\profiles\NeoForge 1.21.1\tacz\tacz_default_gun\assets\tacz\display\ammo";
        if !std::path::Path::new(base).is_dir() {
            return;
        }
        let mut with = 0;
        let mut errs = Vec::new();
        for e in std::fs::read_dir(base).unwrap().flatten() {
            let t = std::fs::read_to_string(e.path()).unwrap();
            match from_jsonc_str::<AmmoDisplay>(&t) {
                Ok(d) => with += usize::from(!d.hit_surface_particles.is_empty()),
                Err(err) => errs.push(format!("{:?}: {err}", e.file_name())),
            }
        }
        assert!(errs.is_empty(), "{errs:?}");
        assert!(with >= 15, "only {with} ammo displays have hit_surface_particles");
    }
}
