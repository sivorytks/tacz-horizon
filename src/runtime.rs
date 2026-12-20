//! Server runtime glue: gunpack loading, C2S dispatch into `GunFsmService`, default gun/ammo
//! auto-initialisation and the server-side `BallisticsService` tick.

use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{SystemTime, UNIX_EPOCH};

use mod_api::{
    AttributeModifier, AttributeOperation, BlockFace, ClientHost, EntityRef, Hand, Identifier,
    ItemKey, ItemStack, LevelRef, ModifierLifetime, PlayerRef, ServerHost,
};
use mod_api::{ClipBlock, ClipFluid, ExplosionInteraction, ExplosionResistance, ParticleOptions, SoundSource};

use crate::ballistics::damage::DamageTargetBackend;
use crate::ballistics::explosion::{ExplosionEntityCandidate, ExplosionWorldBackend};
use crate::ballistics::hitbox_helper::Aabb;
use crate::ballistics::raycast::{
    BlockClipWorld, BlockRayHit, RaycastEntityCandidate, is_fragile_destructible_block, is_pot_block,
};
use crate::ballistics::{BallisticsService, BulletImpactOutcome, ShooterLaunchContext};
use crate::client_render::ClientRenderState;
use crate::client_render::sound::{effective_sound_distance, effective_volume};
use crate::gun_fsm::attachment_cache::AttachmentCacheProperty;
use crate::gun_fsm::item_state::{GunItemState, read_ammo_id_from_stack, write_ammo_id_to_stack};
use crate::gun_fsm::reload_bolt::effective_max_ammo;
use crate::gun_fsm::service::{BulletSpawnSpec, FsmOutput, GunFsmService, ShooterTickInput};
use crate::gun_fsm::shoot::ShootResult;
use crate::gun_fsm::shooter_state::ShooterState;
use crate::gun_fsm::speed_modifier::{
    DEFAULT_WEIGHT_SPEED_MULTIPLIER, EXTRA_SPEED_MODIFIER_ID, MOVEMENT_SPEED_ATTRIBUTE,
    SpeedModifierPlan, WEIGHT_SPEED_MODIFIER_ID, compute_speed_modifiers, needs_modifier_update,
};
use crate::gunpack::ResourceId;
use crate::gunpack::meta::Version;
use crate::gunpack::store::{GunPackStore, SharedGunPackStore};
use crate::network::sync_packets::{
    ClientMessageCraft, ClientMessageStorage, ClientMessageInstallVirtualAttachment, ClientMessageRefitGun,
    ClientMessageUnloadAttachment,
};
use crate::network::handlers::{NetworkPacketDispatcher, RegisteredPayloads};
use crate::network::packets::*;

/// Fake owner id used so the shooter can be excluded from bullet hits.
const OWNER_ENTITY_ID: i64 = -1;
/// Minecraft version used for gunpack overlay selection.
const MC_VERSION: &str = "1.21.1";
/// Ammo stacks (of 64) given together with an auto-initialised gun.
const STARTER_AMMO_STACKS: u32 = 2;

/// Average opaque colour of a decoded texture (`0xRRGGBB`).
pub(crate) fn average_rgb(tex: &crate::client_render::display_data::DecodedTexture) -> u32 {
    let (mut r, mut g, mut b, mut n) = (0u64, 0u64, 0u64, 0u64);
    for px in tex.rgba.chunks_exact(4) {
        if px[3] > 128 {
            r += px[0] as u64;
            g += px[1] as u64;
            b += px[2] as u64;
            n += 1;
        }
    }
    if n == 0 {
        return 0xD4AF37;
    }
    (((r / n) as u32) << 16) | (((g / n) as u32) << 8) | (b / n) as u32
}

fn now_millis() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

struct InFlight {
    bullet_id: u64,
    level: LevelRef,
    owner: Option<EntityRef>,
    owner_player: Option<PlayerRef>,
    trail: Option<AmmoTrail>,
    age_ticks: u32,
}

#[derive(Clone, Copy)]
struct AmmoTrail {
    key: mod_api::ParticleKey,
    delta: [f32; 3],
    count: u32,
}

/// Synced shooter pose flags received via `ServerMessageUpdateEntityData`.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct RemoteEntityData {
    pub aiming: bool,
    pub aiming_progress: f32,
    pub reloading: bool,
    pub crawling: bool,
}

/// Shared server/client runtime owned by [`crate::TaczMod`].
#[derive(Default)]
pub struct TaczRuntime {
    pub store: SharedGunPackStore,
    loaded: AtomicBool,
    pub(crate) reload_generation: AtomicU64,
    pub(crate) last_pack_fingerprint: AtomicU64,
    pub(crate) last_empty_scan_ms: AtomicI64,
    fsm: GunFsmService,
    ballistics: Mutex<BallisticsService>,
    in_flight: Mutex<Vec<InFlight>>,
    shooters: Mutex<HashMap<PlayerRef, ShooterState>>,
    /// `(selected_slot, gun_id, put_away_time_s)` for draw carry-over and same-`gun_id` swap detection.
    last_held_guns: Mutex<HashMap<PlayerRef, (Option<usize>, ResourceId, f32)>>,
    last_positions: Mutex<HashMap<PlayerRef, [f64; 3]>>,
    rng: AtomicU64,
    pub gun_key: OnceLock<ItemKey>,
    pub ammo_key: OnceLock<ItemKey>,
    pub ammo_box_key: OnceLock<ItemKey>,
    pub attachment_key: OnceLock<ItemKey>,
    pub target_minecart_item_key: OnceLock<ItemKey>,
    pub dye_keys: OnceLock<Vec<(ItemKey, u32)>>,
    pub target_minecart_entity_key: OnceLock<Option<mod_api::EntityTypeKey>>,
    player_entity_key: OnceLock<Option<mod_api::EntityTypeKey>>,
    pub target_carts: Mutex<Vec<crate::props::TrackedCart>>,
    pub remote_entity_data: Mutex<HashMap<i32, RemoteEntityData>>,
    next_cart_id: std::sync::atomic::AtomicI64,
    water_fluid_key: OnceLock<Option<mod_api::FluidKey>>,
    pub payloads: OnceLock<Arc<RegisteredPayloads>>,
    pub hud_feedback: Arc<Mutex<crate::client_render::state::HudFeedbackState>>,
    pub client_render: Arc<Mutex<ClientRenderState>>,
}

/// Returns `true` when magazine auto-top-up should prevent ammo depletion in Creative.
/// Matches TaCZ `GunConfig.CreativePlayerConsumeAmmo` (`true` = magazine drains on shot).
#[inline]
pub fn should_top_up_magazine(is_creative: bool, creative_consumes_ammo: bool) -> bool {
    is_creative && !creative_consumes_ammo
}

/// Returns `true` when reserve ammo is unlimited (Creative mode, matching
/// `LivingEntityAmmoCheck.needCheckAmmo() == false`).
#[inline]
pub fn has_infinite_reserve(is_creative: bool) -> bool {
    is_creative
}

impl TaczRuntime {
    /// Spawns a mod-tracked `tacz:target_minecart` fallback entity (`id <= -100`).
    pub fn spawn_tracked_cart(&self, level: LevelRef, pos: [f64; 3], yaw: f32) -> i64 {
        let seq = self.next_cart_id.fetch_add(1, Ordering::Relaxed);
        let id = -100 - seq.abs();
        if let Ok(mut carts) = self.target_carts.lock() {
            carts.push(crate::props::TrackedCart { id, level, pos, yaw });
        }
        id
    }

    /// Removes the nearest mod-tracked `tacz:target_minecart` within `max_dist` blocks of `pos`.
    pub fn remove_tracked_cart_near(&self, level: LevelRef, pos: [f64; 3], max_dist: f64) -> bool {
        let Ok(mut carts) = self.target_carts.lock() else {
            return false;
        };
        let max_sq = max_dist * max_dist;
        let best = carts
            .iter()
            .enumerate()
            .filter(|(_, c)| c.level == level)
            .map(|(i, c)| {
                let d = (c.pos[0] - pos[0]).powi(2)
                    + (c.pos[1] - pos[1]).powi(2)
                    + (c.pos[2] - pos[2]).powi(2);
                (i, d)
            })
            .filter(|(_, d)| *d <= max_sq)
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .map(|(i, _)| i);
        if let Some(idx) = best {
            carts.remove(idx);
            true
        } else {
            false
        }
    }

    /// Reloads gunpacks and translations from `dir`, updating the fingerprint and bumping
    /// `reload_generation` so client render caches refresh cleanly.
    pub(crate) fn reload_gunpacks(&self, dir: &std::path::Path) -> usize {
        let Ok(ver) = Version::parse(MC_VERSION) else {
            return 0;
        };
        let _ = std::fs::create_dir_all(dir);
        let fp = crate::gunpack::loader::dir_fingerprint(dir);
        let count = match self.store.reload_from_dir(dir, &ver) {
            Ok(s) => s.guns_index.len(),
            Err(e) => {
                log::warn!("[tacz] gunpack reload failed for '{}': {e}", dir.display());
                self.store.load_full().guns_index.len()
            }
        };
        crate::gunpack::lang::load_from_dir(dir);
        self.last_pack_fingerprint.store(fp, Ordering::Relaxed);
        self.last_empty_scan_ms.store(now_millis(), Ordering::Relaxed);
        self.reload_generation.fetch_add(1, Ordering::SeqCst);
        count
    }

    /// Re-scans `dir` only if empty and the cooldown elapsed, or if its directory fingerprint changed.
    pub(crate) fn maybe_reload_if_changed(&self, dir: &std::path::Path) {
        let now = now_millis();
        let is_empty = self.store.load_full().guns_index.is_empty();
        if is_empty && now.saturating_sub(self.last_empty_scan_ms.load(Ordering::Relaxed)) < 2000 {
            return;
        }
        let fp = crate::gunpack::loader::dir_fingerprint(dir);
        if is_empty || fp != self.last_pack_fingerprint.load(Ordering::Relaxed) {
            self.reload_gunpacks(dir);
        }
    }

    fn load_once(&self, dir: std::path::PathBuf) {
        if self.loaded.swap(true, Ordering::SeqCst) {
            return;
        }
        let _ = std::fs::create_dir_all(&dir);
        if let Some(instance) = dir.parent() {
            crate::config::load_server_file(instance);
        }
        let _ = self.reload_gunpacks(&dir);
    }

    fn next_rand(&self) -> f64 {
        let mut x = self.rng.load(Ordering::Relaxed);
        if x == 0 {
            x = 0x9E37_79B9_7F4A_7C15 ^ now_millis() as u64;
        }
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.rng.store(x, Ordering::Relaxed);
        (x >> 11) as f64 / (1u64 << 53) as f64
    }

    pub(crate) fn held_gun(&self, host: &dyn ServerHost, player: PlayerRef) -> Option<ItemStack> {
        let key = *self.gun_key.get()?;
        host.living(player.entity())?
            .hand_item(host, Hand::Main)
            .filter(|s| s.item() == key)
    }

    /// Whether the player is in Creative mode (unlimited materials).
    pub(crate) fn is_creative(&self, host: &dyn ServerHost, player: PlayerRef) -> bool {
        player.has_infinite_materials(host) == Some(true)
    }

    /// True only when Creative players keep their magazine full (`creative_player_consume_ammo = false`).
    pub(crate) fn ammo_is_free(&self, host: &dyn ServerHost, player: PlayerRef) -> bool {
        should_top_up_magazine(
            self.is_creative(host, player),
            crate::config::CREATIVE_CONSUMES_AMMO.get(),
        )
    }

    /// Creative shoots without ammo only when `creative_player_consume_ammo` is `false`.
    fn top_up(gun: &crate::gunpack::gun_data::GunData, item: &mut GunItemState, store: &GunPackStore) {
        if !gun.reload.fed_from_inventory() {
            item.ammo_count = item.ammo_count.max(effective_max_ammo(gun, item, Some(store)));
        }
    }

    fn reserve_ammo(&self, host: &dyn ServerHost, player: PlayerRef, ammo: &ResourceId) -> u32 {
        if has_infinite_reserve(self.is_creative(host, player)) {
            return 9999;
        }
        let Some(key) = self.ammo_key.get().copied() else {
            return 0;
        };
        let boxed = self.ammo_box_key.get().copied();
        player
            .inventory(host)
            .unwrap_or_default()
            .iter()
            .map(|s| crate::ammo_box::rounds_in(s, key, boxed, ammo))
            .sum()
    }

    fn consume_ammo(&self, host: &mut dyn ServerHost, player: PlayerRef, ammo: &ResourceId, mut n: u32) {
        let Some(key) = self.ammo_key.get().copied() else {
            return;
        };
        if has_infinite_reserve(self.is_creative(host, player)) {
            return;
        }
        for (slot, stack) in player.inventory_slots(host).unwrap_or_default() {
            if n == 0 {
                break;
            }
            if Some(stack.item()) == self.ammo_box_key.get().copied() {
                let mut data = crate::ammo_box::BoxData::read(&stack);
                let taken = data.take(ammo, n);
                if taken > 0 {
                    n -= taken;
                    let mut used = stack.clone();
                    data.write(&mut used);
                    let _ = player.set_inventory_slot(host, slot, Some(used));
                }
                continue;
            }
            if stack.item() != key || read_ammo_id_from_stack(&stack).as_ref() != Some(ammo) {
                continue;
            }
            let take = n.min(stack.count());
            n -= take;
            let rest = stack.shrink(take);
            let _ = player.set_inventory_slot(host, slot, rest);
        }
    }

    /// Gives a freshly picked-up empty gun its default `GunId`, state and starter ammo.
    fn auto_init(&self, host: &mut dyn ServerHost, player: PlayerRef, stack: &ItemStack) {
        if GunItemState::read_from_stack(stack).is_some() {
            return;
        }
        let store = self.store.load_full();
        let requested = GunItemState::read_requested_gun_id(stack)
            .and_then(|id| store.normalize_gun_id(&id));
        let Some(gun_id) = requested.or_else(|| store.default_gun_id()) else {
            return;
        };
        let Some(gun_data) = store.get_gun_data(&gun_id) else {
            return;
        };
        let mut state = GunItemState::new_for_gun(gun_id, gun_data);
        for (slot, att) in GunItemState::read_requested_attachments(stack) {
            state.install_attachment(slot, att);
        }
        let max = effective_max_ammo(gun_data, &state, Some(&store));
        let mut new_stack = stack.clone();
        state.write_to_stack(Some(host), &mut new_stack, max);
        if let Some(l) = host.living(player.entity()) {
            let _ = l.set_hand_item(host, Hand::Main, Some(new_stack));
        }

        // Creative shoots without ammo: no starter stacks to clutter the inventory there.
        if player.has_infinite_materials(host) != Some(true)
            && let Some(ammo_key) = self.ammo_key.get().copied()
        {
            for _ in 0..STARTER_AMMO_STACKS {
                if let Some(mut ammo) = ItemStack::new(ammo_key, 64) {
                    write_ammo_id_to_stack(Some(host), &mut ammo, &gun_data.ammo);
                    let _ = player.give_stack(host, ammo);
                }
            }
        }
    }

    /// Runs `f` against the held gun; writes the stack back and applies outputs.
    fn with_gun<R>(
        &self,
        host: &mut dyn ServerHost,
        player: PlayerRef,
        f: impl FnOnce(&Self, &GunPackStore, &crate::gunpack::gun_data::GunData, &AttachmentCacheProperty, &mut GunItemState, &mut ShooterState) -> (R, Vec<FsmOutput>),
    ) -> Option<R> {
        let stack = self.held_gun(host, player)?;
        let mut item = GunItemState::read_from_stack(&stack)?;
        let store = self.store.load_full();
        let gun_data = store.get_gun_data(&item.gun_id)?;
        let cache = AttachmentCacheProperty::recompute(gun_data, &item, &store, None).ok()?;
        let mut shooters = self.shooters.lock().ok()?;
        let state = shooters.entry(player).or_default();
        let (res, outputs) = f(self, &store, gun_data, &cache, &mut item, state);
        drop(shooters);
        self.apply_outputs(host, player, &store, gun_data, &item, stack, outputs);
        Some(res)
    }

    #[allow(clippy::too_many_arguments)]
    fn apply_outputs(
        &self,
        host: &mut dyn ServerHost,
        player: PlayerRef,
        store: &GunPackStore,
        gun_data: &crate::gunpack::gun_data::GunData,
        item: &GunItemState,
        mut stack: ItemStack,
        outputs: Vec<FsmOutput>,
    ) {
        let max = effective_max_ammo(gun_data, item, Some(store));
        item.write_to_stack(Some(host), &mut stack, max);
        if let Some(l) = host.living(player.entity()) {
            let _ = l.set_hand_item(host, Hand::Main, Some(stack));
        }
        let shooter_id = player.entity().id() as i32;
        for out in outputs {
            match out {
                FsmOutput::SpawnBullet(spec) => {
                    self.spawn(host, player, &spec, gun_data);
                    if let Some(net) = self.payloads.get() {
                        let _ = net.s2c_gun_fire.send(
                            host,
                            player,
                            &ServerMessageGunFire {
                                shooter_id,
                                gun_id: item.gun_id.to_string(),
                                display_id: item
                                    .display_id
                                    .as_ref()
                                    .map(|d| d.to_string())
                                    .unwrap_or_default(),
                            },
                        );
                    }
                }
                FsmOutput::ConsumeAmmo { ammo_id, count } => {
                    self.consume_ammo(host, player, &ammo_id, count)
                }
                FsmOutput::ReloadStarted { is_empty } => {
                    if let Some(net) = self.payloads.get() {
                        let _ = net.s2c_gun_reload.send(
                            host,
                            player,
                            &ServerMessageGunReload {
                                shooter_id,
                                gun_id: item.gun_id.to_string(),
                                is_empty,
                            },
                        );
                    }
                }
                FsmOutput::DrawStarted { gun_id, .. } => {
                    if let Some(net) = self.payloads.get() {
                        let _ = net.s2c_gun_draw.send(
                            host,
                            player,
                            &ServerMessageGunDraw {
                                shooter_id,
                                gun_id: gun_id.to_string(),
                            },
                        );
                    }
                }
                FsmOutput::BoltStarted => {
                    if let Some(net) = self.payloads.get() {
                        let _ = net.s2c_gun_bolt.send(
                            host,
                            player,
                            &ServerMessageGunBolt {
                                shooter_id,
                                gun_id: item.gun_id.to_string(),
                            },
                        );
                    }
                }
                FsmOutput::MeleeStarted => {
                    if let Some(net) = self.payloads.get() {
                        let _ = net.s2c_gun_melee.send(
                            host,
                            player,
                            &ServerMessageGunMelee { shooter_id },
                        );
                    }
                }
                FsmOutput::MeleeHit(hit) => melee_strike(host, player, &hit),
                FsmOutput::FireModeChanged { fire_mode } => {
                    if let Some(net) = self.payloads.get() {
                        let _ = net.s2c_gun_fire_select.send(
                            host,
                            player,
                            &ServerMessageGunFireSelect {
                                shooter_id,
                                fire_mode: fire_mode as u8,
                            },
                        );
                    }
                }
                FsmOutput::PlaySound {
                    gun_id,
                    sound_name,
                    silenced,
                    distance_addend,
                } => {
                    let vol = effective_volume(1.0, silenced);
                    if let Some(net) = self.payloads.get() {
                        let _ = net.s2c_sound.send(
                            host,
                            player,
                            &ServerMessageSound {
                                entity_id: player.entity().id() as i32,
                                gun_id: gun_id.to_string(),
                                sound_name,
                                volume: vol,
                                pitch: 1.0,
                                distance: effective_sound_distance(64, distance_addend),
                            },
                        );
                    }
                }
                _ => {}
            }
        }
    }

    fn spawn(
        &self,
        host: &mut dyn ServerHost,
        player: PlayerRef,
        spec: &BulletSpawnSpec,
        gun_data: &crate::gunpack::gun_data::GunData,
    ) {
        let entity = player.entity();
        let Some(level) = entity.level(host) else {
            return;
        };
        let pos = entity.position(host).unwrap_or([0.0; 3]);
        let rot = entity.rotation(host).unwrap_or([0.0, 0.0]);
        let eye = entity.eye_height(host).unwrap_or(1.62);
        let vel = entity.velocity(host).unwrap_or([0.0; 3]);
        let deviation = crate::ballistics::bullet::INACCURACY_SCALE * spec.spread as f64;
        let samples = (0..spec.bullet_amount.max(1))
            .map(|_| {
                std::array::from_fn(|_| deviation * (self.next_rand() - self.next_rand()))
            })
            .collect();
        let launch = ShooterLaunchContext {
            owner_id: Some(OWNER_ENTITY_ID),
            root_vehicle_id: None,
            old_pos: pos,
            pos,
            eye_height: eye,
            pitch_deg: rot[1],
            yaw_deg: rot[0],
            shooter_vel: vel,
            on_ground: entity.on_ground(host).unwrap_or(true),
            spread_samples: samples,
            shot_damage_multiplier: crate::config::DAMAGE_MULTIPLIER.get(),
            effective_range_override: Some(spec.effective_range),
            is_tracer: false,
        };
        let mut spec = spec.clone();
        spec.speed *= crate::config::BULLET_SPEED.get();
        spec.head_shot_multiplier *= crate::config::HEADSHOT_MULTIPLIER.get();
        spec.armor_ignore =
            (spec.armor_ignore * crate::config::ARMOR_IGNORE_MULTIPLIER.get()).clamp(0.0, 1.0);
        let spec = &spec;
        let Ok(mut b) = self.ballistics.lock() else {
            return;
        };
        let ids = b.spawn_bullet(&launch, spec, spec.gun_id.clone(), &gun_data.bullet);
        drop(b);
        let trail = self.resolve_ammo_trail(&gun_data.ammo);
        if let Ok(mut fl) = self.in_flight.lock() {
            fl.extend(ids.into_iter().map(|bullet_id| InFlight {
                bullet_id,
                level,
                owner: Some(entity),
                owner_player: Some(player),
                trail,
                age_ticks: 0,
            }));
        }
        // Match `GunSoundAngerEvent.java:27-93`: alert nearby hostile mobs on unsilenced shots.
        if !spec.is_silenced
            && !player.is_creative(host).unwrap_or(false)
            && !player.is_spectator(host).unwrap_or(false)
        {
            let radius = crate::ballistics::damage::gun_sound_anger_radius(
                crate::config::DEFAULT_GUN_SOUND_HOSTILE_MOB_ANGER_DISTANCE,
                gun_data.fire_sound.fire_multiplier,
            );
            if radius > 0
                && let Some(shooter_living) = host.living(entity)
            {
                let r = radius as f64;
                let r_sq = r * r;
                let min = [pos[0] - r, pos[1] - r, pos[2] - r];
                let max = [pos[0] + r, pos[1] + r, pos[2] + r];
                for e in level.entities_in(host, min, max).unwrap_or_default() {
                    if e == entity {
                        continue;
                    }
                    let Some(mob) = host.mob(e) else { continue };
                    let alive = host.living(e).and_then(|l| l.alive(host)).unwrap_or(false);
                    if !alive
                        || mob.target(host).is_some()
                        || !mob.is_aggressive(host).unwrap_or(false)
                    {
                        continue;
                    }
                    if let Some(ep) = e.position(host) {
                        let dx = ep[0] - pos[0];
                        let dy = ep[1] - pos[1];
                        let dz = ep[2] - pos[2];
                        if dx * dx + dy * dy + dz * dz <= r_sq {
                            let _ = mob.set_target(host, Some(shooter_living));
                        }
                    }
                }
            }
        }
    }

    fn resolve_ammo_trail(&self, ammo_id: &ResourceId) -> Option<AmmoTrail> {
        let keys = TRAIL_PARTICLES.get()?;
        let store = self.store.load_full();
        let disp_id = &store.ammo_index.get(ammo_id)?.display;
        let particle = self
            .client_render
            .lock()
            .ok()
            .and_then(|cr| cr.assets.ammo_displays.get(disp_id).and_then(|d| d.particle.clone()))?;
        let name = particle
            .name
            .strip_prefix("minecraft:")
            .unwrap_or(&particle.name);
        let &key = keys.get(name)?;
        if particle.count == 0 {
            return None;
        }
        Some(AmmoTrail {
            key,
            delta: particle.delta,
            count: particle.count.min(16),
        })
    }

    /// Server tick: lazy gunpack load, auto-init, FSM timers, then bullet stepping.
    pub fn server_tick(&self, host: &mut dyn ServerHost) {
        self.load_once(host.instance_dir().join("tacz"));
        let now = now_millis();
        for player in host.players().server_players() {
            let dead = host
                .living(player.entity())
                .and_then(|l| l.health(host))
                .is_some_and(|hp| hp <= 0.0);
            let held = if dead { None } else { self.held_gun(host, player) };
            let Some(stack) = held else {
                let was_crawling = if let Ok(mut shooters) = self.shooters.lock()
                    && let Some(st) = shooters.get_mut(&player)
                {
                    let prev = st.is_crawling;
                    st.is_crawling = false;
                    st.reload_state = crate::gun_fsm::shooter_state::ReloadState::NotReloading;
                    st.is_bolting = false;
                    st.is_aiming = false;
                    st.aiming_progress = 0.0;
                    st.burst_remaining = 0;
                    st.burst_next_shot_ms = -1;
                    st.melee_prep_ticks = -1;
                    st.heat_timestamp = -1;
                    prev
                } else {
                    false
                };
                if was_crawling && !player.entity().is_in_water(host).unwrap_or(false) {
                    let _ = player.entity().set_swimming(host, false);
                }
                if let Ok(mut last) = self.last_held_guns.lock() {
                    last.remove(&player);
                }
                self.cool_inventory_guns(host, player, None);
                self.sync_player_speed_modifiers(host, player, SpeedModifierPlan::cleared());
                continue;
            };
            if GunItemState::read_from_stack(&stack).is_none() {
                self.auto_init(host, player, &stack);
                self.sync_player_speed_modifiers(host, player, SpeedModifierPlan::cleared());
                continue;
            }
            let reserve = {
                let Some(mut item) = GunItemState::read_from_stack(&stack) else {
                    self.sync_player_speed_modifiers(host, player, SpeedModifierPlan::cleared());
                    continue;
                };
                let store = self.store.load_full();
                let selected = player.selected_slot(host);
                let new_put_away = store
                    .get_gun_data(&item.gun_id)
                    .map_or(0.0, |g| g.put_away_time.max(0.0));
                if let Ok(mut last) = self.last_held_guns.lock() {
                    let prev_entry = last.get(&player).cloned();
                    let changed = prev_entry
                        .as_ref()
                        .is_none_or(|(slot, gid, _)| *slot != selected || gid != &item.gun_id);
                    if changed {
                        let old_put_away = prev_entry.map_or(0.0, |(_, _, pa)| pa.max(0.0));
                        last.insert(player, (selected, item.gun_id.clone(), new_put_away));
                        if let Ok(mut shooters) = self.shooters.lock()
                            && let Some(st) = shooters.get_mut(&player)
                        {
                            // Match `LivingEntityDrawGun.java:38-44`.
                            let carry_s = if st.draw_timestamp >= 0 {
                                let elapsed_s = ((now - st.draw_timestamp).max(0) as f32) / 1000.0;
                                elapsed_s.min(old_put_away)
                            } else {
                                old_put_away
                            };
                            st.reset_for_draw(now, carry_s);
                        }
                    }
                }
                if let Some(norm) = store.normalize_gun_id(&item.gun_id)
                    && norm != item.gun_id
                    && let Some(gd) = store.get_gun_data(&norm)
                {
                    item.gun_id = norm;
                    let max = effective_max_ammo(gd, &item, Some(&store));
                    let mut new_stack = stack.clone();
                    item.write_to_stack(Some(host), &mut new_stack, max);
                    if let Some(l) = host.living(player.entity()) {
                        let _ = l.set_hand_item(host, Hand::Main, Some(new_stack));
                    }
                }
                match store.get_gun_data(&item.gun_id) {
                    Some(g) => self.reserve_ammo(host, player, &g.ammo),
                    None => {
                        self.sync_player_speed_modifiers(host, player, SpeedModifierPlan::cleared());
                        continue;
                    }
                }
            };
            // TaCZ counts a player as moving above 0.05 blocks of travel per tick.
            let entity = player.entity();
            let sneaking = entity.is_crouching(host).unwrap_or(false);
            let sprinting = entity.is_sprinting(host).unwrap_or(false);
            let pos = entity.position(host).unwrap_or([0.0; 3]);
            let moving = self.last_positions.lock().is_ok_and(|mut last| {
                last.insert(player, pos).is_some_and(|old| {
                    let d: f64 = (0..3).map(|i| (pos[i] - old[i]).powi(2)).sum();
                    d > 0.05 * 0.05
                })
            });
            let free = self.ammo_is_free(host, player);
            let allow_crawl_cfg = crate::config::ENABLE_CRAWL.get();
            let tick_res = self.with_gun(host, player, |s, store, gd, cache, item, state| {
                state.is_sneaking = sneaking;
                state.is_moving = moving;
                let was_crawling = state.is_crawling;
                if state.is_crawling && (!allow_crawl_cfg || !gd.can_crawl) {
                    state.is_crawling = false;
                }
                let (bolt_feed_time_s, bolt_action_time_s) =
                    crate::gun_fsm::reload_bolt::resolved_bolt_times(gd);
                let out = s.fsm.tick_shooter(
                    ShooterTickInput {
                        now_ms: now,
                        is_sprinting: sprinting,
                        available_reserve_ammo: reserve,
                        bolt_feed_time_s,
                        bolt_action_time_s,
                        ..ShooterTickInput::default()
                    },
                    gd,
                    cache,
                    Some(store),
                    item,
                    state,
                );
                // Burst rounds after the first are fired from here.
                if free {
                    Self::top_up(gd, item, store);
                }
                let plan = compute_speed_modifiers(
                    Some(cache),
                    Some(state),
                    DEFAULT_WEIGHT_SPEED_MULTIPLIER,
                );
                ((plan, was_crawling, state.is_crawling), out)
            });
            let (speed_plan, was_crawling, is_crawling) =
                tick_res.unwrap_or_else(|| (SpeedModifierPlan::cleared(), false, false));
            if is_crawling {
                let _ = entity.set_swimming(host, true);
            } else if was_crawling && !entity.is_in_water(host).unwrap_or(false) {
                let _ = entity.set_swimming(host, false);
            }
            let selected = player.selected_slot(host);
            self.cool_inventory_guns(host, player, selected);
            self.sync_player_speed_modifiers(host, player, speed_plan);
        }
        self.tick_bullets(host);
    }

    /// Cools heated firearms stored in non-held inventory slots (`cool_in_inventory`).
    fn cool_inventory_guns(
        &self,
        host: &mut dyn ServerHost,
        player: PlayerRef,
        selected_slot: Option<usize>,
    ) {
        let Some(&gun_key) = self.gun_key.get() else {
            return;
        };
        let Some(slots) = player.inventory_slots(host) else {
            return;
        };
        let store = self.store.load_full();
        for (slot, stack) in slots {
            if Some(slot as usize) == selected_slot || stack.item() != gun_key {
                continue;
            }
            let Some(mut item) = GunItemState::read_from_stack(&stack) else {
                continue;
            };
            if item.heat_amount <= 0.0 && !item.overheated {
                continue;
            }
            let Some(gd) = store.get_gun_data(&item.gun_id) else {
                continue;
            };
            let prev_heat = item.heat_amount;
            let prev_over = item.overheated;
            crate::gun_fsm::aux_actions::cool_in_inventory(0.05, gd, &mut item);
            if (item.heat_amount - prev_heat).abs() > 1e-6 || item.overheated != prev_over {
                let max = effective_max_ammo(gd, &item, Some(&store));
                let mut next = stack;
                item.write_to_stack(Some(host), &mut next, max);
                let _ = player.set_inventory_slot(host, slot, Some(next));
            }
        }
    }

    /// Applies or removes `tacz:weight_speed_modifier` and `tacz:extra_speed_modifier` on
    /// `minecraft:movement_speed` only when the target amount changes.
    fn sync_player_speed_modifiers(
        &self,
        host: &mut dyn ServerHost,
        player: PlayerRef,
        plan: SpeedModifierPlan,
    ) {
        let Some(living) = host.living(player.entity()) else {
            return;
        };
        let existing = living.attribute_modifiers(host, MOVEMENT_SPEED_ATTRIBUTE);
        let mut changed = false;
        let pairs = [
            (
                WEIGHT_SPEED_MODIFIER_ID,
                plan.weight_add_multiplied_base,
                AttributeOperation::AddMultipliedBase,
            ),
            (
                EXTRA_SPEED_MODIFIER_ID,
                plan.extra_add_multiplied_total,
                AttributeOperation::AddMultipliedTotal,
            ),
        ];
        for (id_str, target, op) in pairs {
            let Ok(id) = Identifier::parse(id_str) else {
                continue;
            };
            let current = existing
                .as_deref()
                .and_then(|mods| mods.iter().find(|m| m.id == id).map(|m| m.amount));
            if !needs_modifier_update(current, target) {
                continue;
            }
            let ok = match target {
                Some(amount) => living.replace_attribute_modifier(
                    host,
                    MOVEMENT_SPEED_ATTRIBUTE,
                    AttributeModifier::new(id, amount, op),
                    ModifierLifetime::Transient,
                ),
                None => living.remove_attribute_modifier(host, MOVEMENT_SPEED_ATTRIBUTE, &id),
            };
            if ok {
                changed = true;
            } else {
                log::warn!(
                    "[tacz] speed modifier '{}' update failed (target={:?})",
                    id_str,
                    target
                );
            }
        }
        if changed {
            let val = living.attribute_value(host, MOVEMENT_SPEED_ATTRIBUTE);
            log::info!(
                "[tacz] movement_speed={:?} (weight={:?}, extra={:?})",
                val,
                plan.weight_add_multiplied_base,
                plan.extra_add_multiplied_total
            );
        }
    }

    fn tick_bullets(&self, host: &mut dyn ServerHost) {
        let Ok(mut fl) = self.in_flight.lock() else {
            return;
        };
        let Ok(mut ballistics) = self.ballistics.lock() else {
            return;
        };
        let list = std::mem::take(&mut *fl);
        let water_key = *self.water_fluid_key.get_or_init(|| host.fluid_key("minecraft:water"));
        for mut b in list {
            let Some(bullet) = ballistics.get_bullet(b.bullet_id) else {
                continue;
            };
            let (a, c) = bullet.current_segment();
            b.age_ticks = b.age_ticks.saturating_add(1);
            if b.age_ticks >= 2
                && let Some(tr) = b.trail
            {
                let steps = tr.count.clamp(1, 4);
                let opts = ParticleOptions::simple(tr.key);
                let delta = [tr.delta[0] as f64, tr.delta[1] as f64, tr.delta[2] as f64];
                for i in 0..steps {
                    let frac = (i as f64) / (steps as f64);
                    let pos = [
                        a[0] + (c[0] - a[0]) * frac,
                        a[1] + (c[1] - a[1]) * frac,
                        a[2] + (c[2] - a[2]) * frac,
                    ];
                    let _ = b.level.send_particles(host, &opts, None, pos, delta, 0.0, 1);
                }
            }
            let in_water = water_key.is_some_and(|wk| {
                b.level
                    .fluid_state(host, a.map(|v| v.floor() as i32))
                    .is_some_and(|f| !f.is_empty() && f.fluid == wk)
            });
            let min = [a[0].min(c[0]) - 4.0, a[1].min(c[1]) - 4.0, a[2].min(c[2]) - 4.0];
            let max = [a[0].max(c[0]) + 4.0, a[1].max(c[1]) + 4.0, a[2].max(c[2]) + 4.0];

            let mut ents: Vec<(i64, EntityRef)> = Vec::new();
            let mut cands: Vec<RaycastEntityCandidate> = Vec::new();
            let cart_key = *self.target_minecart_entity_key.get_or_init(|| {
                host.registry_entry("minecraft:entity_type", crate::props::ENTITY_TARGET_MINECART_ID)
                    .and_then(|re| re.as_entity_type_key(host))
            });
            let player_key = *self.player_entity_key.get_or_init(|| {
                host.registry_entry("minecraft:entity_type", "minecraft:player")
                    .and_then(|re| re.as_entity_type_key(host))
            });
            for e in b.level.entities_in(host, min, max).unwrap_or_default() {
                let ekind = e.kind(host);
                let is_target_cart = cart_key.is_some() && ekind == cart_key;
                let living = host.living(e);
                if living.is_none() && !is_target_cart {
                    continue;
                }
                let Some(bb) = e.bounding_box(host) else {
                    continue;
                };
                let id = if Some(e) == b.owner {
                    OWNER_ENTITY_ID
                } else {
                    e.id() as i64
                };
                ents.push((id, e));
                cands.push(RaycastEntityCandidate {
                    entity_id: id,
                    entity_type: None,
                    pos: e.position(host).unwrap_or(bb[0]),
                    bbox: Aabb::new(bb[0], bb[1]),
                    velocity: e.velocity(host).unwrap_or([0.0; 3]),
                    eye_height: e.eye_height(host),
                    root_vehicle_id: None,
                    is_player: player_key.is_some() && ekind == player_key,
                    is_crouching: e.is_crouching(host).unwrap_or(false),
                    is_alive: living.and_then(|l| l.health(host)).unwrap_or(1.0) > 0.0,
                    is_pickable: true,
                });
            }
            let tracked_hits: Vec<(i64, [f64; 3])> = self
                .target_carts
                .lock()
                .map(|carts| {
                    carts
                        .iter()
                        .filter(|tc| {
                            tc.level == b.level
                                && tc.pos[0] >= min[0] - 0.6
                                && tc.pos[0] <= max[0] + 0.6
                                && tc.pos[1] >= min[1] - 1.8
                                && tc.pos[1] <= max[1] + 0.2
                                && tc.pos[2] >= min[2] - 0.6
                                && tc.pos[2] <= max[2] + 0.6
                        })
                        .map(|tc| {
                            cands.push(RaycastEntityCandidate {
                                entity_id: tc.id,
                                entity_type: None,
                                pos: tc.pos,
                                bbox: Aabb::new(
                                    [tc.pos[0] - 0.5, tc.pos[1], tc.pos[2] - 0.5],
                                    [tc.pos[0] + 0.5, tc.pos[1] + 1.65, tc.pos[2] + 0.5],
                                ),
                                velocity: [0.0; 3],
                                eye_height: None,
                                root_vehicle_id: None,
                                is_player: false,
                                is_crouching: false,
                                is_alive: true,
                                is_pickable: true,
                            });
                            (tc.id, tc.pos)
                        })
                        .collect()
                })
                .unwrap_or_default();
            // Entity lookup uses real entity ids (owner is -1, tracked carts are <= -100).
            let owner = b.owner;
            let owner_player = b.owner_player;
            let attacker_id = owner.map(|o| o.id() as i32).unwrap_or(0);
            let shared = Shared {
                host: RefCell::new(host),
                level: b.level,
                ents,
                owner,
            };
            let mut explosion = Explosion {
                shared: &shared,
                found: RefCell::new(Vec::new()),
            };
            let outcomes = ballistics.tick_bullet(
                b.bullet_id,
                in_water,
                0,
                None,
                &Clip(&shared),
                &cands,
                &mut Damage(&shared, cart_key, &tracked_hits),
                &mut explosion,
            );
            drop(explosion);
            drop(shared);
            let exploded = outcomes.iter().find_map(|o| match o {
                BulletImpactOutcome::Exploded(r) => Some(r.center),
                _ => None,
            });
            if let Some(center) = exploded {
                explosion_effects(host, b.level, center);
            }
            for outcome in outcomes {
                match outcome {
                    BulletImpactOutcome::EntityHurt {
                        bullet_id,
                        entity_id,
                        gun_id,
                        amount,
                        is_headshot,
                        ..
                    } => {
                        if let (Some(p), Some(net)) = (owner_player, self.payloads.get()) {
                            let _ = net.s2c_gun_hurt.send(
                                host,
                                p,
                                &ServerMessageGunHurt {
                                    bullet_id: bullet_id as i32,
                                    entity_id: entity_id as i32,
                                    attacker_id,
                                    gun_id: gun_id.to_string(),
                                    amount,
                                    is_headshot,
                                },
                            );
                        }
                    }
                    BulletImpactOutcome::EntityKill {
                        bullet_id,
                        entity_id,
                        gun_id,
                        is_headshot,
                        ..
                    } => {
                        if let (Some(p), Some(net)) = (owner_player, self.payloads.get()) {
                            let _ = net.s2c_gun_kill.send(
                                host,
                                p,
                                &ServerMessageGunKill {
                                    bullet_id: bullet_id as i32,
                                    entity_id: entity_id as i32,
                                    attacker_id,
                                    gun_id: gun_id.to_string(),
                                    is_headshot,
                                },
                            );
                        }
                    }
                    // TaCZ leaves no bullet hole where a round explodes or shatters a fragile block.
                    BulletImpactOutcome::HitBlock {
                        ammo_id,
                        block_pos,
                        block_id,
                        hit_pos,
                        normal,
                        ..
                    } if exploded.is_none() => {
                        if crate::ballistics::raycast::strip_block_properties(&block_id) == "tacz:target" {
                            let pitch = 0.95 + self.next_rand() as f32 * 0.1;
                            let _ = b.level.play_sound(
                                host,
                                "tacz:target_block_hit",
                                hit_pos,
                                SoundSource::Blocks,
                                1.0,
                                pitch,
                            );
                        }
                        if crate::config::DESTROY_GLASS.get() && is_fragile_destructible_block(&block_id) {
                            let prev_state = b.level.block_state(host, block_pos);
                            if matches!(b.level.destroy_block(host, block_pos, false, None, false), Ok(Some(_))) {
                                let snd = if is_pot_block(&block_id) {
                                    "minecraft:block.decorated_pot.shatter"
                                } else {
                                    "minecraft:block.glass.break"
                                };
                                let pitch = 0.9 + self.next_rand() as f32 * 0.2;
                                let _ = b.level.play_sound(host, snd, hit_pos, SoundSource::Blocks, 1.0, pitch);
                                if let (Some(&key), Some(st)) = (BLOCK_PARTICLE.get(), prev_state) {
                                    let _ = b.level.send_particles(
                                        host,
                                        &ParticleOptions::simple(key),
                                        Some(st),
                                        hit_pos,
                                        [0.25, 0.25, 0.25],
                                        0.15,
                                        10,
                                    );
                                }
                                continue;
                            }
                        }
                        if let (Some(p), Some(net)) = (owner_player, self.payloads.get()) {
                            let dir = if normal[1] > 0.5 {
                                1
                            } else if normal[1] < -0.5 {
                                0
                            } else if normal[2] < -0.5 {
                                2
                            } else if normal[2] > 0.5 {
                                3
                            } else if normal[0] < -0.5 {
                                4
                            } else {
                                5
                            };
                            let _ = net.s2c_bullet_hit_block.send(
                                host,
                                p,
                                &ServerMessageBulletHitBlock {
                                    hit_x: hit_pos[0],
                                    hit_y: hit_pos[1],
                                    hit_z: hit_pos[2],
                                    block_x: block_pos[0],
                                    block_y: block_pos[1],
                                    block_z: block_pos[2],
                                    direction: dir,
                                    ammo_id: ammo_id.to_string(),
                                },
                            );
                        }
                    }
                    _ => {}
                }
            }
            if ballistics.get_bullet(b.bullet_id).is_some() {
                fl.push(b);
            }
        }
    }

    // ---- C2S handlers -------------------------------------------------------------------

    fn on_shoot(&self, host: &mut dyn ServerHost, player: PlayerRef, ts: i64) {
        let now = now_millis();
        let feed = self
            .held_gun(host, player)
            .and_then(|stack| GunItemState::read_from_stack(&stack))
            .and_then(|item| {
                let store = self.store.load_full();
                let gd = store.get_gun_data(&item.gun_id)?;
                let fed = gd.reload.fed_from_inventory();
                fed.then(|| self.reserve_ammo(host, player, &gd.ammo))
            });
        let free = self.ammo_is_free(host, player);
        let res = self.with_gun(host, player, |s, st, gd, cache, item, state| {
            if free && item.ammo_count == 0 {
                Self::top_up(gd, item, st);
            }
            // Inventory-fed guns (e.g. minigun) pull directly from reserve while preserving
            // chambered round state for ClosedBolt/ManualAction (`LivingEntityShoot.java:116-140`).
            let inv_prev_barrel = feed.map(|_| item.has_bullet_in_barrel);
            let inv_prev_ammo = feed.map(|reserve| {
                let injected = if gd.bolt == crate::gunpack::gun_data::BoltType::ManualAction {
                    0
                } else {
                    reserve.min(1)
                };
                item.ammo_count = injected;
                injected
            });
            let (res, mut out) = s.fsm.try_shoot(now, ts, gd, cache, item, state);
            if let (Some(prev_ammo), Some(_prev_barrel)) = (inv_prev_ammo, inv_prev_barrel) {
                let consumed = prev_ammo.saturating_sub(item.ammo_count);
                item.ammo_count = 0;
                if res == ShootResult::Success && consumed > 0 {
                    out.push(FsmOutput::ConsumeAmmo {
                        ammo_id: gd.ammo.clone(),
                        count: consumed,
                    });
                }
            }
            if free {
                Self::top_up(gd, item, st);
            }
            (res, out)
        });
        if matches!(res, Some(ShootResult::NoAmmo | ShootResult::Overheated))
            && let Some(stack) = self.held_gun(host, player)
            && let Some(item) = GunItemState::read_from_stack(&stack)
        {
            if let Some(net) = self.payloads.get() {
                let _ = net.s2c_sound.send(
                    host,
                    player,
                    &ServerMessageSound {
                        entity_id: player.entity().id() as i32,
                        gun_id: item.gun_id.to_string(),
                        sound_name: "dry_fire".into(),
                        volume: 0.8,
                        pitch: 1.0,
                        distance: 16,
                    },
                );
            }
        }
    }
}

/// TaCZ `doMelee`: everything living within reach and inside the strike's cone is hurt.
fn melee_strike(
    host: &mut dyn ServerHost,
    player: PlayerRef,
    hit: &crate::gun_fsm::aux_actions::MeleeHitSpec,
) {
    let owner = player.entity();
    let Some(level) = owner.level(host) else {
        return;
    };
    let mut eye = owner.position(host).unwrap_or([0.0; 3]);
    eye[1] += f64::from(owner.eye_height(host).unwrap_or(1.62));
    let [yaw, pitch] = owner.rotation(host).unwrap_or([0.0, 0.0]).map(|v| f64::from(v).to_radians());
    let look = [-yaw.sin() * pitch.cos(), -pitch.sin(), yaw.cos() * pitch.cos()];
    // Reach is measured from the eye to the target's box; the cone starts a block behind the eye,
    // so something standing right against the shooter still counts.
    let centre: [f64; 3] = std::array::from_fn(|i| eye[i] - look[i]);
    let reach = f64::from(hit.distance) + 2.0;
    let min = eye.map(|v| v - reach - 2.0);
    let max = eye.map(|v| v + reach + 2.0);
    let min_cos = (f64::from(hit.range_angle) / 2.0).to_radians().cos();
    for e in level.entities_in(host, min, max).unwrap_or_default() {
        if e == owner || host.living(e).is_none() {
            continue;
        }
        let Some([lo, hi]) = e.bounding_box(host) else {
            continue;
        };
        let near: [f64; 3] = std::array::from_fn(|i| eye[i].clamp(lo[i], hi[i]) - eye[i]);
        let dist = near.iter().map(|v| v * v).sum::<f64>().sqrt();
        let to: [f64; 3] = std::array::from_fn(|i| (lo[i] + hi[i]) / 2.0 - centre[i]);
        let len = to.iter().map(|v| v * v).sum::<f64>().sqrt();
        let cos = (0..3).map(|i| to[i] * look[i]).sum::<f64>() / len.max(1e-6);
        if dist <= reach && cos >= min_cos {
            let _ = e.hurt(host, "minecraft:player_attack", hit.damage.max(1.0), None, Some(owner));
        }
    }
}

struct Shared<'a> {
    host: RefCell<&'a mut dyn ServerHost>,
    level: LevelRef,
    ents: Vec<(i64, EntityRef)>,
    owner: Option<EntityRef>,
}

impl Shared<'_> {
    fn entity(&self, id: i64) -> Option<EntityRef> {
        if id == OWNER_ENTITY_ID {
            self.owner
        } else {
            self.ents.iter().find(|(eid, _)| *eid == id).map(|(_, e)| *e)
        }
    }
}

/// Sub-segment cap so fast sniper rays (`m107`, `ai_awp`, `BULLET_SPEED > 2`) do not hit
/// `level_clip` traversal limits in a single tick.
const MAX_CLIP_SUBSEG_LEN: f64 = 16.0;

struct Clip<'a, 'b>(&'b Shared<'a>);
impl BlockClipWorld for Clip<'_, '_> {
    fn clip_block(&self, from: [f64; 3], to: [f64; 3]) -> Option<BlockRayHit> {
        let host = self.0.host.borrow();
        let dx = to[0] - from[0];
        let dy = to[1] - from[1];
        let dz = to[2] - from[2];
        let len = (dx * dx + dy * dy + dz * dz).sqrt();
        if len <= 1e-12 {
            return None;
        }
        let steps = (len / MAX_CLIP_SUBSEG_LEN).ceil().max(1.0) as usize;
        for step in 0..steps {
            let t0 = step as f64 / steps as f64;
            let t1 = (step + 1) as f64 / steps as f64;
            let seg_from = [from[0] + dx * t0, from[1] + dy * t0, from[2] + dz * t0];
            let seg_to = [from[0] + dx * t1, from[1] + dy * t1, from[2] + dz * t1];
            let Some(hit) = self
                .0
                .level
                .clip(&**host, seg_from, seg_to, ClipBlock::Collider, ClipFluid::None)
            else {
                continue;
            };
            if hit.miss {
                continue;
            }
            let block_id = self
                .0
                .level
                .block_state(&**host, hit.block)
                .and_then(|st| host.block_state_string(st))
                .unwrap_or_default();
            let normal = match hit.face {
                BlockFace::Down => [0.0, -1.0, 0.0],
                BlockFace::Up => [0.0, 1.0, 0.0],
                BlockFace::North => [0.0, 0.0, -1.0],
                BlockFace::South => [0.0, 0.0, 1.0],
                BlockFace::West => [-1.0, 0.0, 0.0],
                BlockFace::East => [1.0, 0.0, 0.0],
                _ => [0.0, 1.0, 0.0],
            };
            let d = [hit.location[0] - from[0], hit.location[1] - from[1], hit.location[2] - from[2]];
            return Some(BlockRayHit {
                block_pos: hit.block,
                block_id,
                hit_pos: hit.location,
                normal,
                distance_sq: d[0] * d[0] + d[1] * d[1] + d[2] * d[2],
            });
        }
        None
    }
}

struct Damage<'a, 'b>(
    &'b Shared<'a>,
    Option<mod_api::EntityTypeKey>,
    &'b [(i64, [f64; 3])],
);
impl DamageTargetBackend for Damage<'_, '_> {
    fn reset_damage_cooldown(&mut self, target_id: i64) {
        if let Some(e) = self.0.entity(target_id) {
            let mut h = self.0.host.borrow_mut();
            let _ = e.set_damage_cooldown_time(&mut **h, 0);
            let _ = e.set_invulnerable_time(&mut **h, 0);
        }
    }
    fn set_knockback_strength(&mut self, _target_id: i64, _strength: Option<f32>) {}
    fn ignite_entity(&mut self, target_id: i64, seconds: u32) {
        if !crate::config::IGNITE_ENTITY.get() {
            return;
        }
        if let Some(e) = self.0.entity(target_id) {
            let mut h = self.0.host.borrow_mut();
            let _ = e.set_remaining_fire_ticks(&mut **h, seconds as i32 * 20);
        }
    }
    fn hurt_entity(
        &mut self,
        target_id: i64,
        damage_type: &str,
        amount: f32,
        _bullet_id: Option<u64>,
        _shooter_id: Option<i64>,
    ) -> bool {
        if target_id <= -100
            && let Some((_, pos)) = self.2.iter().find(|(id, _)| *id == target_id)
        {
            let mut h = self.0.host.borrow_mut();
            let _ = self.0.level.play_sound(
                &mut **h,
                "tacz:target_block_hit",
                *pos,
                SoundSource::Blocks,
                1.0,
                1.0,
            );
            return true;
        }
        let Some(e) = self.0.entity(target_id) else {
            return false;
        };
        let mut h = self.0.host.borrow_mut();
        if self.1.is_some() && e.kind(&**h) == self.1 {
            if let Some(pos) = e.position(&**h) {
                let _ = self.0.level.play_sound(
                    &mut **h,
                    "tacz:target_block_hit",
                    pos,
                    SoundSource::Blocks,
                    1.0,
                    1.0,
                );
            }
            return true;
        }
        let shooter = self.0.owner;
        let type_id = e.kind(&**h).map(|k| k.id(&**h)).unwrap_or_default();
        let tags = e.tags(&**h).unwrap_or_default();
        let (effective_type, pretend_melee) =
            crate::ballistics::damage::resolve_entity_damage_routing(&type_id, &tags, damage_type);
        let direct = if pretend_melee { shooter } else { None };
        let mut ok = e.hurt(&mut **h, effective_type, amount, direct, shooter).unwrap_or(false);
        if !ok {
            let fallback = if effective_type.contains("ignore_armor")
                || effective_type == "minecraft:indirect_magic"
            {
                "minecraft:indirect_magic"
            } else {
                "minecraft:arrow"
            };
            let _ = e.set_damage_cooldown_time(&mut **h, 0);
            let _ = e.set_invulnerable_time(&mut **h, 0);
            ok = e.hurt(&mut **h, fallback, amount, direct, shooter).unwrap_or(false);
        }
        ok
    }
    fn is_entity_dead(&self, target_id: i64) -> bool {
        let Some(e) = self.0.entity(target_id) else {
            return true;
        };
        let h = self.0.host.borrow();
        h.living(e)
            .and_then(|l| l.health(&**h))
            .is_some_and(|hp| hp <= 0.0)
    }
}

pub static EXPLOSION_PARTICLE: std::sync::OnceLock<mod_api::ParticleKey> = std::sync::OnceLock::new();
pub static BLOCK_PARTICLE: std::sync::OnceLock<mod_api::ParticleKey> = std::sync::OnceLock::new();
pub static TRAIL_PARTICLES: std::sync::OnceLock<HashMap<String, mod_api::ParticleKey>> =
    std::sync::OnceLock::new();

/// Vanilla explosion sound and emitter particle (TaCZ sends `ClientboundExplodePacket`).
fn explosion_effects(host: &mut dyn ServerHost, level: LevelRef, at: [f64; 3]) {
    let _ = level.play_sound(host, "minecraft:entity.generic.explode", at, SoundSource::Blocks, 4.0, 0.7);
    if let Some(&key) = EXPLOSION_PARTICLE.get() {
        let _ = level.send_particles(host, &ParticleOptions::simple(key), None, at, [0.0; 3], 0.0, 1);
    }
}

struct Explosion<'a, 'b> {
    shared: &'b Shared<'a>,
    /// Entities returned by the last query; candidate ids index into it.
    found: RefCell<Vec<EntityRef>>,
}

impl Explosion<'_, '_> {
    fn found(&self, id: i64) -> Option<EntityRef> {
        self.found.borrow().get(usize::try_from(id).ok()?).copied()
    }
}

impl ExplosionWorldBackend for Explosion<'_, '_> {
    fn block_blast_resistance(&self, pos: [i32; 3]) -> Option<f32> {
        let mut h = self.shared.host.borrow_mut();
        let center = pos.map(|v| f64::from(v) + 0.5);
        match self.shared.level.explosion_resistance(
            &mut **h,
            pos,
            self.shared.owner,
            center,
            1.0,
            false,
            ExplosionInteraction::Block,
        ) {
            Some(ExplosionResistance::Resists(r)) => Some(r),
            _ => None,
        }
    }
    fn has_block_occlusion(&self, from: [f64; 3], to: [f64; 3]) -> bool {
        Clip(self.shared).clip_block(from, to).is_some()
    }
    fn entities_in_aabb(&self, min: [f64; 3], max: [f64; 3]) -> Vec<ExplosionEntityCandidate> {
        let mut h = self.shared.host.borrow_mut();
        let mut found = self.found.borrow_mut();
        found.clear();
        let mut out = Vec::new();
        for e in self.shared.level.entities_in(&mut **h, min, max).unwrap_or_default() {
            if h.living(e).is_none() {
                continue;
            }
            let Some(bb) = e.bounding_box(&**h) else {
                continue;
            };
            let pos = e.position(&**h).unwrap_or(bb[0]);
            out.push(ExplosionEntityCandidate {
                entity_id: found.len() as i64,
                pos,
                eye_pos: [pos[0], pos[1] + e.eye_height(&**h).unwrap_or(0.0), pos[2]],
                bbox: Aabb::new(bb[0], bb[1]),
                immune_to_explosion: false,
            });
            found.push(e);
        }
        out
    }
    fn destroy_blocks(&mut self, center: [f64; 3], radius: f32, blocks: &[[i32; 3]]) {
        if !crate::config::DESTROY_BLOCKS.get() {
            return;
        }
        let mut h = self.shared.host.borrow_mut();
        let _ = self.shared.level.explosion_destroy_blocks(
            &mut **h,
            blocks,
            self.shared.owner,
            center,
            radius,
            false,
            ExplosionInteraction::Block,
        );
    }
    fn reset_damage_cooldown(&mut self, target_id: i64) {
        if let Some(e) = self.found(target_id) {
            let mut h = self.shared.host.borrow_mut();
            let _ = e.set_damage_cooldown_time(&mut **h, 0);
            let _ = e.set_invulnerable_time(&mut **h, 0);
        }
    }
    fn hurt_explosion_entity(
        &mut self,
        target_id: i64,
        damage_type: &str,
        amount: f32,
        _bullet_id: Option<u64>,
        _shooter_id: Option<i64>,
    ) -> bool {
        let Some(e) = self.found(target_id) else {
            return false;
        };
        let mut h = self.shared.host.borrow_mut();
        e.hurt(&mut **h, damage_type, amount, None, self.shared.owner)
            .unwrap_or(false)
    }
    fn add_entity_impulse(&mut self, target_id: i64, delta_vel: [f64; 3]) {
        if !crate::config::EXPLOSION_KNOCKBACK.get() {
            return;
        }
        if let Some(e) = self.found(target_id) {
            let mut h = self.shared.host.borrow_mut();
            // Blast Protection feeds this attribute (0.15 per level).
            let resist = h
                .living(e)
                .and_then(|l| l.attribute_value(&**h, "minecraft:explosion_knockback_resistance"))
                .unwrap_or(0.0);
            let keep = (1.0 - resist).clamp(0.0, 1.0);
            let _ = e.push(&mut **h, delta_vel.map(|v| v * keep));
        }
    }
}

impl NetworkPacketDispatcher for TaczRuntime {
    fn on_c2s_shoot(&self, host: &mut dyn ServerHost, player: PlayerRef, msg: ClientMessagePlayerShoot) {
        self.on_shoot(host, player, msg.timestamp);
    }

    fn on_c2s_reload(&self, host: &mut dyn ServerHost, player: PlayerRef, _msg: ClientMessageReloadGun) {
        let now = now_millis();
        let Some(stack) = self.held_gun(host, player) else { return };
        let Some(item) = GunItemState::read_from_stack(&stack) else { return };
        let store = self.store.load_full();
        let Some(gd) = store.get_gun_data(&item.gun_id) else { return };
        if gd.reload.fed_from_inventory() {
            return;
        }
        let reserve = self.reserve_ammo(host, player, &gd.ammo);
        self.with_gun(host, player, |s, st, gd, cache, item, state| {
            let (r, out) = s
                .fsm
                .try_reload(now, reserve, cache.rpm, gd, Some(st), item, state);
            (r, out)
        });
    }

    fn on_c2s_cancel_reload(&self, host: &mut dyn ServerHost, player: PlayerRef) {
        self.with_gun(host, player, |s, _st, _gd, _c, _i, state| ((), s.fsm.cancel_reload(state)));
    }

    fn on_c2s_aim(&self, host: &mut dyn ServerHost, player: PlayerRef, msg: ClientMessagePlayerAim) {
        let now = now_millis();
        self.with_gun(host, player, |s, _st, gd, _c, _i, state| {
            let (r, out) = s.fsm.try_aim(now, msg.is_aim, gd, state);
            (r, out)
        });
    }

    fn on_c2s_bolt(&self, host: &mut dyn ServerHost, player: PlayerRef) {
        let now = now_millis();
        let reserve = self
            .held_gun(host, player)
            .and_then(|stack| GunItemState::read_from_stack(&stack))
            .and_then(|item| {
                let store = self.store.load_full();
                let gd = store.get_gun_data(&item.gun_id)?;
                Some(self.reserve_ammo(host, player, &gd.ammo))
            })
            .unwrap_or(0);
        self.with_gun(host, player, |s, _st, gd, cache, item, state| {
            let (r, out) = s.fsm.try_bolt(now, cache.rpm, reserve, gd, item, state);
            (r, out)
        });
    }

    fn on_c2s_draw(&self, host: &mut dyn ServerHost, player: PlayerRef, _msg: ClientMessagePlayerDraw) {
        let now = now_millis();
        let selected = player.selected_slot(host);
        let Some(stack) = self.held_gun(host, player) else { return };
        let Some(item) = GunItemState::read_from_stack(&stack) else { return };
        let new_put_away = self
            .store
            .load_full()
            .get_gun_data(&item.gun_id)
            .map_or(0.0, |g| g.put_away_time.max(0.0));
        let prev_entry = self.last_held_guns.lock().ok().and_then(|m| m.get(&player).cloned());
        let recently_synced = prev_entry
            .as_ref()
            .is_some_and(|(slot, gid, _)| *slot == selected && gid == &item.gun_id)
            && self
                .shooters
                .lock()
                .ok()
                .and_then(|m| m.get(&player).map(|s| s.draw_timestamp))
                .is_some_and(|dt| dt >= 0 && now.saturating_sub(dt) < 1_000);
        if recently_synced {
            return;
        }
        let old_put_away = prev_entry.map_or(0.0, |(_, _, pa)| pa.max(0.0));
        if let Ok(mut last) = self.last_held_guns.lock() {
            last.insert(player, (selected, item.gun_id.clone(), new_put_away));
        }
        self.with_gun(host, player, |s, _st, gd, _c, item, state| {
            let carry_s = if state.draw_timestamp >= 0 {
                let elapsed_s = ((now - state.draw_timestamp).max(0) as f32) / 1000.0;
                elapsed_s.min(old_put_away)
            } else {
                old_put_away
            };
            ((), s.fsm.try_draw(now, carry_s, gd, item, state))
        });
    }

    fn on_c2s_fire_select(&self, host: &mut dyn ServerHost, player: PlayerRef) {
        let now = now_millis();
        self.with_gun(host, player, |s, _st, gd, _c, item, state| {
            let (r, out) = s.fsm.try_fire_select(now, gd, item, state);
            (r, out)
        });
    }

    fn on_c2s_melee(&self, host: &mut dyn ServerHost, player: PlayerRef) {
        let now = now_millis();
        self.with_gun(host, player, |s, _st, gd, _c, item, state| {
            let (r, out) = s.fsm.try_melee(now, gd, item, state);
            (r, out)
        });
    }

    /// The scope's next magnification (TaCZ counts up and takes it modulo each list; twelve is a
    /// multiple of every list length up to four).
    fn on_c2s_zoom(&self, host: &mut dyn ServerHost, player: PlayerRef) {
        self.with_gun(host, player, |_s, _st, _gd, _c, item, _state| {
            if let Some(scope) = item.attachments.get_mut(&crate::gunpack::item_data::AttachmentType::Scope) {
                scope.zoom_number = (scope.zoom_number + 1) % 12;
            }
            ((), Vec::new())
        });
    }

    fn on_c2s_crawl(&self, host: &mut dyn ServerHost, player: PlayerRef, msg: ClientMessagePlayerCrawl) {
        let mut want = msg.is_crawl && crate::config::ENABLE_CRAWL.get();
        if want {
            let store = self.store.load_full();
            let can_crawl = self
                .held_gun(host, player)
                .and_then(|s| GunItemState::read_from_stack(&s))
                .and_then(|it| store.get_gun_data(&it.gun_id).map(|g| g.can_crawl))
                .unwrap_or(false);
            if !can_crawl {
                want = false;
            }
        }
        let was_crawling = if let Ok(mut m) = self.shooters.lock() {
            let st = m.entry(player).or_default();
            let prev = st.is_crawling;
            st.is_crawling = want;
            prev
        } else {
            false
        };
        let entity = player.entity();
        if want {
            let _ = entity.set_swimming(host, true);
        } else if was_crawling && !entity.is_in_water(host).unwrap_or(false) {
            let _ = entity.set_swimming(host, false);
        }
    }

    fn on_c2s_unload(&self, host: &mut dyn ServerHost, player: PlayerRef, _msg: ClientMessageUnloadGun) {
        self.unload_ammo(host, player);
    }

    fn on_c2s_refit(&self, host: &mut dyn ServerHost, player: PlayerRef, msg: ClientMessageRefitGun) {
        if let Some(kind) = crate::workshop::type_from_index(msg.attachment_type) {
            self.refit(host, player, kind, u32::try_from(msg.attachment_slot).ok(), None);
        }
    }

    fn on_c2s_remove_attachment(&self, host: &mut dyn ServerHost, player: PlayerRef, msg: ClientMessageUnloadAttachment) {
        if let Some(kind) = crate::workshop::type_from_index(msg.attachment_type) {
            self.remove_attachment(host, player, kind);
        }
    }

    fn on_c2s_install_virtual(&self, host: &mut dyn ServerHost, player: PlayerRef, msg: ClientMessageInstallVirtualAttachment) {
        if let Some(kind) = crate::workshop::type_from_index(msg.attachment_type)
            && let Ok(id) = ResourceId::parse(&msg.attachment_id)
        {
            self.refit(host, player, kind, None, Some(id));
        }
    }

    fn on_c2s_set_attachment_variant(
        &self,
        host: &mut dyn ServerHost,
        player: PlayerRef,
        msg: crate::network::sync_packets::ClientMessageSetAttachmentVariant,
    ) {
        let Some(kind) = crate::workshop::type_from_index(msg.attachment_type) else {
            return;
        };
        let next_variant = (!msg.variant_id.is_empty())
            .then(|| ResourceId::parse(&msg.variant_id).ok())
            .flatten();
        self.with_gun(host, player, |_s, _st, _gd, _c, item, _state| {
            if let Some(slot) = item.attachments.get_mut(&kind) {
                slot.display_id = next_variant;
            }
            ((), Vec::new())
        });
    }

    fn on_c2s_set_slot_adapter(
        &self,
        host: &mut dyn ServerHost,
        player: PlayerRef,
        msg: crate::network::sync_packets::ClientMessageSetSlotAdapter,
    ) {
        let Some(kind) = crate::workshop::type_from_index(msg.attachment_type) else {
            return;
        };
        let next_adapter = (!msg.adapter_id.is_empty()).then_some(msg.adapter_id);
        self.with_gun(host, player, |_s, _st, _gd, _c, item, _state| {
            if let Some(slot) = item.attachments.get_mut(&kind) {
                slot.adapter_id = next_adapter;
            }
            ((), Vec::new())
        });
    }

    fn on_c2s_laser_color(
        &self,
        host: &mut dyn ServerHost,
        player: PlayerRef,
        msg: crate::network::sync_packets::ClientMessageLaserColor,
    ) {
        self.with_gun(host, player, |_s, _st, _gd, _c, item, _state| {
            for entry in msg.colors {
                if let Some(kind) = crate::workshop::type_from_index(entry.attachment_type)
                    && let Some(slot) = item.attachments.get_mut(&kind)
                {
                    slot.laser_color = Some((entry.rgb as u32) & 0xFF_FFFF);
                }
            }
            ((), Vec::new())
        });
    }

    fn on_c2s_storage(&self, host: &mut dyn ServerHost, player: PlayerRef, msg: ClientMessageStorage) {
        let (Some(&ammo), Some(&boxed)) = (self.ammo_key.get(), self.ammo_box_key.get()) else {
            return;
        };
        let store = self.store.load_full();
        if let Some(pkt) = crate::storage::serve(
            host,
            player,
            &crate::storage::Keys { ammo, boxed },
            &store,
            crate::storage::Request {
                op: u8::try_from(msg.op).unwrap_or(u8::MAX),
                pos: [msg.x, msg.y, msg.z],
                slot: usize::try_from(msg.slot).unwrap_or(usize::MAX),
                ammo: &msg.ammo_id,
            },
        ) && let Some(payloads) = self.payloads.get()
        {
            let _ = payloads.s2c_ammo_storage_contents.send(host, player, &pkt);
        }
    }

    fn on_c2s_craft(&self, host: &mut dyn ServerHost, player: PlayerRef, msg: ClientMessageCraft) {
        if let Ok(id) = ResourceId::parse(&msg.recipe_id) {
            self.craft(host, player, &id);
        }
    }

    fn on_server_sync_base_timestamp(&self, _host: &mut dyn ServerHost, player: PlayerRef) {
        if let Ok(mut m) = self.shooters.lock() {
            m.entry(player).or_default().base_timestamp = 0;
        }
    }

    fn on_client_sync_base_timestamp(&self, _host: &mut dyn ClientHost) {}

    fn on_s2c_gun_fire(&self, host: &mut dyn ClientHost, msg: ServerMessageGunFire) {
        let store = self.store.load_full();
        let Ok(mut cr) = self.client_render.lock() else {
            return;
        };
        cr.sound.stop_interruptible(Some(host));
        cr.anim_fsm.trigger_shoot();
        cr.fx_pending_shot = true;
        let now = now_millis();
        cr.anim_fsm.env.last_shoot_ms = now as f64;
        cr.muzzle_flash_until_ms = now + 50;
        cr.muzzle_light_until_ms = now + 55;
        if let Ok(gun_id) = ResourceId::parse(&msg.gun_id)
            && let Some(gd) = store.get_gun_data(&gun_id)
        {
            let ads = cr.aim_progress;
            let zoom = cr
                .assets
                .resolve_gun_display(&store, &gun_id)
                .map(|d| d.iron_zoom)
                .unwrap_or(1.2);
            let recoil_mul = if cr.anim_fsm.env.crawl {
                gd.crawl_recoil_multiplier.max(0.0)
            } else {
                1.0
            };
            cr.recoil.on_shoot_with_ads(gd, recoil_mul, ads, zoom);
        }
        if let Some(player) = host.local_player() {
            let e = player.entity();
            if let (Some(pos), Some(rot)) = (e.position(host), e.rotation(host)) {
                let eye = e.eye_height(host).unwrap_or(1.62);
                let origin = [pos[0], pos[1] + eye, pos[2]];
                let yaw = (rot[0] as f64).to_radians();
                let pitch = (rot[1] as f64).to_radians();
                let fwd = [-yaw.sin() * pitch.cos(), -pitch.sin(), yaw.cos() * pitch.cos()];
                let right = [-yaw.cos(), 0.0, -yaw.sin()];
                // up = right x forward (flipped to point skyward)
                let mut up = [
                    right[1] * fwd[2] - right[2] * fwd[1],
                    right[2] * fwd[0] - right[0] * fwd[2],
                    right[0] * fwd[1] - right[1] * fwd[0],
                ];
                if up[1] < 0.0 {
                    up = [-up[0], -up[1], -up[2]];
                }
                let comb = |a: f64, b: f64, c: f64| {
                    [
                        right[0] * a + up[0] * b + fwd[0] * c,
                        right[1] * a + up[1] * b + fwd[1] * c,
                        right[2] * a + up[2] * b + fwd[2] * c,
                    ]
                };

                // Gunpack data: tracer colour (gun override, then ammo) and shell look/ballistics.
                let (gun_disp, ammo_disp) = ResourceId::parse(&msg.gun_id)
                    .ok()
                    .map(|gid| {
                        let gd = cr.assets.resolve_gun_display(&store, &gid).cloned();
                        let ammo_disp = store
                            .get_gun_data(&gid)
                            .and_then(|g| store.ammo_index.get(&g.ammo))
                            .and_then(|i| cr.assets.ammo_displays.get(&i.display).cloned());
                        (gd, ammo_disp)
                    })
                    .unwrap_or((None, None));
                let parse_rgb = |t: &str| u32::from_str_radix(t.trim_start_matches('#'), 16).ok();
                let tracer_rgb = gun_disp
                    .as_ref()
                    .and_then(|d| d.ammo.as_ref())
                    .and_then(|a| a.tracer_color.as_deref())
                    .and_then(parse_rgb)
                    .or_else(|| {
                        ammo_disp
                            .as_ref()
                            .and_then(|a| a.tracer_color.as_deref())
                            .and_then(parse_rgb)
                    })
                    .unwrap_or(0xFFCC66);

                let muzzle = match cr.last_muzzle_view {
                    Some(v) => comb(v[0] as f64, v[1] as f64, -(v[2] as f64)),
                    None => comb(0.22, -0.14, 0.7),
                };
                let start = [origin[0] + muzzle[0], origin[1] + muzzle[1], origin[2] + muzzle[2]];
                let end = [
                    origin[0] + fwd[0] * 48.0,
                    origin[1] + fwd[1] * 48.0,
                    origin[2] + fwd[2] * 48.0,
                ];
                cr.tracers.push(start, end, tracer_rgb);
            }
        }
    }

    fn on_s2c_gun_reload(&self, host: &mut dyn ClientHost, msg: ServerMessageGunReload) {
        let store = self.store.load_full();
        if let Ok(mut cr) = self.client_render.lock() {
            let gd = ResourceId::parse(&msg.gun_id)
                .ok()
                .and_then(|gid| store.get_gun_data(&gid));
            if gd.is_some_and(|g| g.force_aim_exit_on_reload) {
                cr.is_aiming = false;
            }
            let feed_s = gd
                .and_then(|g| g.reload.feed)
                .map_or(0.0, |t| if msg.is_empty { t.empty } else { t.tactical });
            cr.sound.stop_interruptible(Some(host));
            cr.anim_fsm.set_reload_feed_time(feed_s);
            cr.anim_fsm.trigger_reload(msg.is_empty);
        }
    }

    fn on_s2c_gun_fire_select(&self, host: &mut dyn ClientHost, _msg: ServerMessageGunFireSelect) {
        if let Ok(mut cr) = self.client_render.lock() {
            cr.sound.stop_interruptible(Some(host));
            cr.anim_fsm.trigger_fire_select();
        }
    }

    fn on_s2c_gun_draw(&self, host: &mut dyn ClientHost, msg: ServerMessageGunDraw) {
        let store = self.store.load_full();
        if let Ok(mut cr) = self.client_render.lock()
            && let Ok(gun_id) = ResourceId::parse(&msg.gun_id)
        {
            let recently_switched_same = cr.last_held_gun.as_ref() == Some(&gun_id)
                && (cr.anim_fsm.state == crate::client_render::anim_fsm::GunAnimState::Draw
                    || now_millis().saturating_sub(cr.last_draw_switch_ms) < 1000);
            if !recently_switched_same {
                cr.switch_held_gun(Some(host), &store, &gun_id);
            }
        }
    }

    fn on_s2c_gun_bolt(&self, host: &mut dyn ClientHost, msg: ServerMessageGunBolt) {
        let store = self.store.load_full();
        if let Ok(mut cr) = self.client_render.lock() {
            if ResourceId::parse(&msg.gun_id)
                .ok()
                .and_then(|gid| store.get_gun_data(&gid))
                .is_some_and(|g| g.force_aim_exit_on_bolt)
            {
                cr.is_aiming = false;
            }
            cr.sound.stop_interruptible(Some(host));
            cr.anim_fsm.trigger_bolt();
        }
    }

    fn on_s2c_gun_melee(&self, host: &mut dyn ClientHost, _msg: ServerMessageGunMelee) {
        let store = self.store.load_full();
        if let Ok(mut cr) = self.client_render.lock() {
            cr.sound.stop_interruptible(Some(host));
            cr.anim_fsm.melee_uses_stock = cr
                .last_held_gun
                .as_ref()
                .and_then(|g| store.get_gun_data(g))
                .and_then(|g| g.melee.as_ref()?.default.as_ref())
                .is_some_and(|d| d.animation_type == "melee_stock");
            cr.anim_fsm.trigger_melee();
        }
    }

    fn on_s2c_gun_hurt(&self, host: &mut dyn ClientHost, msg: ServerMessageGunHurt) {
        if let Ok(mut hud) = self.hud_feedback.lock() {
            hud.hit_marker.record_hit(now_millis(), msg.is_headshot, false);
        }
        let store = self.store.load_full();
        if let Ok(mut cr) = self.client_render.lock() {
            let cr = &mut *cr;
            let disp = ResourceId::parse(&msg.gun_id)
                .ok()
                .and_then(|gid| cr.assets.resolve_gun_display(&store, &gid).cloned());
            let key = if msg.is_headshot {
                "head_hit"
            } else {
                "flesh_hit"
            };
            cr.sound.play_gun_sound(
                Some(host),
                &mut cr.assets,
                disp.as_deref(),
                key,
                0.8,
                1.0,
                false,
            );
        }
    }

    fn on_s2c_gun_kill(&self, host: &mut dyn ClientHost, msg: ServerMessageGunKill) {
        let now = now_millis();
        let streak_ms =
            (crate::config::KILL_AMOUNT_DURATION_SECOND.get().max(0.0) as f64 * 1000.0).round()
                as i64;
        if let Ok(mut hud) = self.hud_feedback.lock() {
            hud.hit_marker.record_hit(now, msg.is_headshot, true);
            hud.kill_streak.record_kill(now, streak_ms);
        }
        let store = self.store.load_full();
        if let Ok(mut cr) = self.client_render.lock() {
            let cr = &mut *cr;
            let disp = ResourceId::parse(&msg.gun_id)
                .ok()
                .and_then(|gid| cr.assets.resolve_gun_display(&store, &gid).cloned());
            cr.sound.play_gun_sound(
                Some(host),
                &mut cr.assets,
                disp.as_deref(),
                "kill",
                0.9,
                1.0,
                false,
            );
        }
    }

    fn on_s2c_bullet_hit_block(
        &self,
        _host: &mut dyn ClientHost,
        msg: ServerMessageBulletHitBlock,
    ) {
        if let Ok(mut cr) = self.client_render.lock() {
            cr.tracers.clip_latest([msg.hit_x, msg.hit_y, msg.hit_z]);
            let store = self.store.load_full();
            let (hot_rgb, cfgs) = {
                let ammo_disp = ResourceId::parse(&msg.ammo_id)
                    .ok()
                    .and_then(|id| store.ammo_index.get(&id).map(|i| i.display.clone()))
                    .and_then(|d| cr.assets.ammo_displays.get(&d));
                let hot_rgb = ammo_disp
                    .and_then(|a| a.tracer_color.as_deref())
                    .and_then(|c| u32::from_str_radix(c.trim_start_matches('#'), 16).ok())
                    .map(|tr| {
                        // Blend tracer color with glowing hot red-orange so fresh impacts read as hot.
                        let r = (((tr >> 16) & 0xFF).max(245)).min(255);
                        let g = (((tr >> 8) & 0xFF) / 4).min(90);
                        let b = ((tr & 0xFF) / 6).min(40);
                        (r << 16) | (g << 8) | b
                    })
                    .unwrap_or(0xFF2E14);
                let cfgs = ammo_disp
                    .map(|a| a.hit_surface_particles.clone())
                    .unwrap_or_default();
                (hot_rgb, cfgs)
            };
            cr.bullet_holes
                .spawn_colored([msg.hit_x, msg.hit_y, msg.hit_z], msg.direction, hot_rgb);
            if !crate::config::HIT_PARTICLES.get() {
                return;
            }
            // Dust from the ammo display's `hit_surface_particles`.
            let cfgs = if cfgs.is_empty() {
                // Ammo without its own config still raises a small puff (TaCZ's default look).
                vec![crate::client_render::display_data::HitSurfaceParticle {
                    name: "minecraft:cloud".into(),
                    count: 3,
                    life_time: 8.0,
                    color: Some("#8A8175".into()),
                    scale: 0.7,
                    surface_offset: 0.045,
                    random_offset: 0.018,
                    normal_speed: 0.1,
                    random_speed: 0.02,
                    spread_angle: 15.0,
                }]
            } else {
                cfgs
            };
            for cfg in &cfgs {
                cr.dust.spawn([msg.hit_x, msg.hit_y, msg.hit_z], msg.direction, cfg);
            }
        }
    }

    fn on_s2c_sound(&self, host: &mut dyn ClientHost, msg: ServerMessageSound) {
        if msg.sound_name == "dry_fire"
            && !crate::gun_fsm::input::DRY_FIRE_ARMED.swap(false, Ordering::Relaxed)
        {
            return;
        }
        let store = self.store.load_full();
        let is_ui = matches!(msg.sound_name.as_str(), "dry_fire" | "fire_select");
        let position = if is_ui {
            None
        } else {
            let ent = if msg.entity_id > 0 {
                host.entity(msg.entity_id as u32)
            } else {
                None
            }
            .or_else(|| host.local_player().map(|p| p.entity()));
            ent.and_then(|e| {
                let pos = e.position(host)?;
                let eye = e.eye_height(host).unwrap_or(1.62);
                Some([pos[0], pos[1] + eye, pos[2]])
            })
        };
        if let Ok(mut cr) = self.client_render.lock() {
            let cr = &mut *cr;
            let disp = ResourceId::parse(&msg.gun_id)
                .ok()
                .and_then(|gid| cr.assets.resolve_gun_display(&store, &gid).cloned());
            let interruptible = msg.sound_name.starts_with("reload")
                || msg.sound_name.starts_with("inspect")
                || msg.sound_name == "draw";
            cr.sound.play_gun_sound_at(
                Some(host),
                &mut cr.assets,
                disp.as_deref(),
                &msg.sound_name,
                msg.volume,
                msg.pitch,
                interruptible,
                position,
                msg.distance,
            );
        }
    }

    fn on_s2c_ammo_storage_contents(
        &self,
        _host: &mut dyn ClientHost,
        msg: crate::network::sync_packets::ServerMessageAmmoStorageContents,
    ) {
        let contents = crate::storage::Contents::from_sync_packet(&msg);
        crate::client_render::storage_screen::apply_synced_contents([msg.x, msg.y, msg.z], contents);
    }

    fn on_s2c_gun_unload(
        &self,
        host: &mut dyn ClientHost,
        msg: crate::network::sync_packets::ServerMessageGunUnload,
    ) {
        let store = self.store.load_full();
        if let Ok(mut cr) = self.client_render.lock() {
            let cr = &mut *cr;
            cr.sound.stop_interruptible(Some(host));
            let disp = ResourceId::parse(&msg.gun_id)
                .ok()
                .and_then(|gid| cr.assets.resolve_gun_display(&store, &gid).cloned());
            cr.sound.play_gun_sound(
                Some(host),
                &mut cr.assets,
                disp.as_deref(),
                "unload",
                0.8,
                1.0,
                false,
            );
        }
    }

    fn on_s2c_level_up(
        &self,
        host: &mut dyn ClientHost,
        msg: crate::network::sync_packets::ServerMessageLevelUp,
    ) {
        log::info!("[TaCZ] Weapon Level Up! entity={} level={}", msg.entity_id, msg.level);
        if let Ok(mut cr) = self.client_render.lock() {
            let store = self.store.load_full();
            let cr = &mut *cr;
            let disp = cr
                .last_held_gun
                .as_ref()
                .and_then(|gid| cr.assets.resolve_gun_display(&store, gid).cloned());
            cr.sound.play_gun_sound(
                Some(host),
                &mut cr.assets,
                disp.as_deref(),
                "fire_select",
                0.9,
                1.25,
                false,
            );
        }
    }

    fn on_s2c_swap_item(
        &self,
        host: &mut dyn ClientHost,
        _msg: crate::network::sync_packets::ServerMessageSwapItem,
    ) {
        if let Ok(mut cr) = self.client_render.lock() {
            cr.sound.stop_interruptible(Some(host));
            cr.anim_fsm.trigger_draw();
        }
    }

    fn on_s2c_update_entity_data(
        &self,
        _host: &mut dyn ClientHost,
        msg: crate::network::sync_packets::ServerMessageUpdateEntityData,
    ) {
        if let Ok(mut map) = self.remote_entity_data.lock() {
            map.insert(
                msg.entity_id,
                RemoteEntityData {
                    aiming: msg.aiming,
                    aiming_progress: msg.aiming_progress,
                    reloading: msg.reloading,
                    crawling: msg.crawling,
                },
            );
        }
    }

    fn on_s2c_gun_shoot(&self, _host: &mut dyn ClientHost, msg: ServerMessageGunShoot) {
        log::debug!("[TaCZ] S2C GunShoot entity={} gun={}", msg.shooter_id, msg.gun_id);
        if let Ok(mut cr) = self.client_render.lock() {
            cr.fx_pending_shot = true;
        }
    }

    fn on_s2c_gun_fire_post(&self, _host: &mut dyn ClientHost, msg: ServerMessageGunFirePost) {
        log::debug!("[TaCZ] S2C GunFirePost entity={} gun={}", msg.shooter_id, msg.gun_id);
    }

    fn on_s2c_gun_finish_reload(
        &self,
        host: &mut dyn ClientHost,
        msg: ServerMessageGunFinishReload,
    ) {
        log::debug!(
            "[TaCZ] S2C GunFinishReload entity={} gun={}",
            msg.shooter_id,
            msg.gun_id
        );
        if let Ok(mut cr) = self.client_render.lock() {
            cr.sound.stop_interruptible(Some(host));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn creative_ammo_depletes_magazine_with_default_config_but_keeps_infinite_reserve() {
        assert!(crate::config::CREATIVE_CONSUMES_AMMO.get());
        assert!(!should_top_up_magazine(true, true));
        assert!(should_top_up_magazine(true, false));
        assert!(!should_top_up_magazine(false, false));
        assert!(has_infinite_reserve(true));
        assert!(!has_infinite_reserve(false));
    }
}
