//! Server runtime glue: gunpack loading, C2S dispatch into `GunFsmService`, default gun/ammo
//! auto-initialisation and the server-side `BallisticsService` tick.

use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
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
use crate::ballistics::raycast::{BlockClipWorld, BlockRayHit, RaycastEntityCandidate};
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
}

/// Shared server/client runtime owned by [`crate::TaczMod`].
#[derive(Default)]
pub struct TaczRuntime {
    pub store: SharedGunPackStore,
    loaded: AtomicBool,
    fsm: GunFsmService,
    ballistics: Mutex<BallisticsService>,
    in_flight: Mutex<Vec<InFlight>>,
    shooters: Mutex<HashMap<PlayerRef, ShooterState>>,
    last_held_guns: Mutex<HashMap<PlayerRef, ResourceId>>,
    last_positions: Mutex<HashMap<PlayerRef, [f64; 3]>>,
    rng: AtomicU64,
    pub gun_key: OnceLock<ItemKey>,
    pub ammo_key: OnceLock<ItemKey>,
    pub ammo_box_key: OnceLock<ItemKey>,
    pub attachment_key: OnceLock<ItemKey>,
    pub payloads: OnceLock<Arc<RegisteredPayloads>>,
    pub client_render: Arc<Mutex<ClientRenderState>>,
}

impl TaczRuntime {
    fn load_once(&self, dir: std::path::PathBuf) {
        if self.loaded.swap(true, Ordering::SeqCst) {
            return;
        }
        let Ok(ver) = Version::parse(MC_VERSION) else {
            return;
        };
        let _ = std::fs::create_dir_all(&dir);
        if let Some(instance) = dir.parent() {
            crate::config::load_server_file(instance);
        }
        let _ = self.store.reload_from_dir(&dir, &ver);
        crate::gunpack::lang::load_from_dir(&dir);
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

    /// Creative players reload without ammo unless the option says otherwise.
    pub(crate) fn ammo_is_free(&self, host: &dyn ServerHost, player: PlayerRef) -> bool {
        !crate::config::CREATIVE_CONSUMES_AMMO.get()
            && player.has_infinite_materials(host) == Some(true)
    }

    /// Creative shoots without ammo: the magazine never runs down.
    fn top_up(gun: &crate::gunpack::gun_data::GunData, item: &mut GunItemState, store: &GunPackStore) {
        if !gun.reload.fed_from_inventory() {
            item.ammo_count = item.ammo_count.max(effective_max_ammo(gun, item, Some(store)));
        }
    }

    fn reserve_ammo(&self, host: &dyn ServerHost, player: PlayerRef, ammo: &ResourceId) -> u32 {
        if self.ammo_is_free(host, player) {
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
        if self.ammo_is_free(host, player) {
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
        let state = GunItemState::new_for_gun(gun_id, gun_data);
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
        for out in outputs {
            match out {
                FsmOutput::SpawnBullet(spec) => {
                    self.spawn(host, player, &spec, gun_data);
                    if let Some(net) = self.payloads.get() {
                        let _ = net.s2c_gun_fire.send(
                            host,
                            player,
                            &ServerMessageGunFire {
                                shooter_id: 0,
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
                                shooter_id: 0,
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
                                shooter_id: 0,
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
                                shooter_id: 0,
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
                            &ServerMessageGunMelee { shooter_id: 0 },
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
                                shooter_id: 0,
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
                                entity_id: 0,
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
        if let Ok(mut fl) = self.in_flight.lock() {
            fl.extend(ids.into_iter().map(|bullet_id| InFlight {
                bullet_id,
                level,
                owner: Some(entity),
                owner_player: Some(player),
            }));
        }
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
                if let Ok(mut shooters) = self.shooters.lock()
                    && let Some(st) = shooters.get_mut(&player)
                {
                    st.reload_state = crate::gun_fsm::shooter_state::ReloadState::NotReloading;
                    st.is_bolting = false;
                    st.is_aiming = false;
                    st.aiming_progress = 0.0;
                    st.burst_remaining = 0;
                    st.burst_next_shot_ms = -1;
                    st.melee_prep_ticks = 0;
                }
                if let Ok(mut last) = self.last_held_guns.lock() {
                    last.remove(&player);
                }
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
                if let Ok(mut last) = self.last_held_guns.lock() {
                    let changed = last.get(&player) != Some(&item.gun_id);
                    if changed {
                        last.insert(player, item.gun_id.clone());
                        if let Ok(mut shooters) = self.shooters.lock()
                            && let Some(st) = shooters.get_mut(&player)
                        {
                            st.reset_for_draw(now, 0.0);
                        }
                    }
                }
                let store = self.store.load_full();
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
            let pos = entity.position(host).unwrap_or([0.0; 3]);
            let moving = self.last_positions.lock().is_ok_and(|mut last| {
                last.insert(player, pos).is_some_and(|old| {
                    let d: f64 = (0..3).map(|i| (pos[i] - old[i]).powi(2)).sum();
                    d > 0.05 * 0.05
                })
            });
            let free = self.ammo_is_free(host, player);
            let speed_plan = self.with_gun(host, player, |s, store, gd, cache, item, state| {
                state.is_sneaking = sneaking;
                state.is_moving = moving;
                let out = s.fsm.tick_shooter(
                    ShooterTickInput {
                        now_ms: now,
                        available_reserve_ammo: reserve,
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
                (plan, out)
            });
            self.sync_player_speed_modifiers(
                host,
                player,
                speed_plan.unwrap_or_else(SpeedModifierPlan::cleared),
            );
        }
        self.tick_bullets(host);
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
        for b in list {
            let Some(bullet) = ballistics.get_bullet(b.bullet_id) else {
                continue;
            };
            let (a, c) = bullet.current_segment();
            let in_water = b
                .level
                .fluid_state(host, a.map(|v| v.floor() as i32))
                .is_some_and(|f| !f.is_empty() && format!("{:?}", f.fluid).to_ascii_lowercase().contains("water"));
            let min = [a[0].min(c[0]) - 4.0, a[1].min(c[1]) - 4.0, a[2].min(c[2]) - 4.0];
            let max = [a[0].max(c[0]) + 4.0, a[1].max(c[1]) + 4.0, a[2].max(c[2]) + 4.0];

            let mut ents: Vec<EntityRef> = Vec::new();
            let mut cands: Vec<RaycastEntityCandidate> = Vec::new();
            for e in b.level.entities_in(host, min, max).unwrap_or_default() {
                let Some(living) = host.living(e) else {
                    continue;
                };
                let Some(bb) = e.bounding_box(host) else {
                    continue;
                };
                let id = if Some(e) == b.owner { OWNER_ENTITY_ID } else { ents.len() as i64 };
                ents.push(e);
                cands.push(RaycastEntityCandidate {
                    entity_id: id,
                    entity_type: None,
                    pos: e.position(host).unwrap_or(bb[0]),
                    bbox: Aabb::new(bb[0], bb[1]),
                    velocity: e.velocity(host).unwrap_or([0.0; 3]),
                    eye_height: e.eye_height(host),
                    root_vehicle_id: None,
                    is_player: false,
                    is_crouching: false,
                    is_alive: living.health(host).unwrap_or(1.0) > 0.0,
                    is_pickable: true,
                });
            }
            // Entity index lookup: owner is -1, everything else is its index in `ents`.
            let owner = b.owner;
            let owner_player = b.owner_player;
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
                &mut Damage(&shared),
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
            if let (Some(p), Some(net)) = (owner_player, self.payloads.get()) {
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
                            let _ = net.s2c_gun_hurt.send(
                                host,
                                p,
                                &ServerMessageGunHurt {
                                    bullet_id: bullet_id as i32,
                                    entity_id: entity_id as i32,
                                    attacker_id: 0,
                                    gun_id: gun_id.to_string(),
                                    amount,
                                    is_headshot,
                                },
                            );
                        }
                        BulletImpactOutcome::EntityKill {
                            bullet_id,
                            entity_id,
                            gun_id,
                            is_headshot,
                            ..
                        } => {
                            let _ = net.s2c_gun_kill.send(
                                host,
                                p,
                                &ServerMessageGunKill {
                                    bullet_id: bullet_id as i32,
                                    entity_id: entity_id as i32,
                                    attacker_id: 0,
                                    gun_id: gun_id.to_string(),
                                    is_headshot,
                                },
                            );
                        }
                        // TaCZ leaves no bullet hole where a round explodes.
                        BulletImpactOutcome::HitBlock {
                            ammo_id,
                            block_pos,
                            hit_pos,
                            normal,
                            ..
                        } if exploded.is_none() => {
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
                        _ => {}
                    }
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
            // An inventory-fed gun holds one round for exactly the length of the shot.
            if let Some(reserve) = feed {
                item.ammo_count = reserve.min(1);
                item.has_bullet_in_barrel = false;
            }
            let (res, mut out) = s.fsm.try_shoot(now, ts, gd, cache, item, state);
            if feed.is_some() {
                item.ammo_count = 0;
                item.has_bullet_in_barrel = false;
                if res == ShootResult::Success {
                    out.push(FsmOutput::ConsumeAmmo { ammo_id: gd.ammo.clone(), count: 1 });
                }
            }
            if free {
                Self::top_up(gd, item, st);
            }
            (res, out)
        });
        if res == Some(ShootResult::NoAmmo)
            && let Some(stack) = self.held_gun(host, player)
            && let Some(item) = GunItemState::read_from_stack(&stack)
        {
            if let Some(net) = self.payloads.get() {
                let _ = net.s2c_sound.send(
                    host,
                    player,
                    &ServerMessageSound {
                        entity_id: 0,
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
    ents: Vec<EntityRef>,
    owner: Option<EntityRef>,
}

impl Shared<'_> {
    fn entity(&self, id: i64) -> Option<EntityRef> {
        if id == OWNER_ENTITY_ID {
            self.owner
        } else {
            self.ents.get(usize::try_from(id).ok()?).copied()
        }
    }
}

struct Clip<'a, 'b>(&'b Shared<'a>);
impl BlockClipWorld for Clip<'_, '_> {
    fn clip_block(&self, from: [f64; 3], to: [f64; 3]) -> Option<BlockRayHit> {
        let host = self.0.host.borrow();
        let hit = self
            .0
            .level
            .clip(&**host, from, to, ClipBlock::Collider, ClipFluid::None)?;
        if hit.miss {
            return None;
        }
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
        Some(BlockRayHit {
            block_pos: hit.block,
            block_id: String::new(),
            hit_pos: hit.location,
            normal,
            distance_sq: d[0] * d[0] + d[1] * d[1] + d[2] * d[2],
        })
    }
}

struct Damage<'a, 'b>(&'b Shared<'a>);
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
        let Some(e) = self.0.entity(target_id) else {
            return false;
        };
        let mut h = self.0.host.borrow_mut();
        let shooter = self.0.owner;
        let mut ok = e.hurt(&mut **h, damage_type, amount, None, shooter).unwrap_or(false);
        if !ok {
            let fallback = if damage_type.contains("ignore_armor") {
                "minecraft:indirect_magic"
            } else {
                "minecraft:arrow"
            };
            let _ = e.set_damage_cooldown_time(&mut **h, 0);
            let _ = e.set_invulnerable_time(&mut **h, 0);
            ok = e.hurt(&mut **h, fallback, amount, None, shooter).unwrap_or(false);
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
        self.with_gun(host, player, |s, st, gd, _c, item, state| {
            let (r, out) = s.fsm.try_reload(now, reserve, gd, Some(st), item, state);
            (r, out)
        });
    }

    fn on_c2s_cancel_reload(&self, host: &mut dyn ServerHost, player: PlayerRef) {
        self.with_gun(host, player, |s, _st, _gd, _c, _i, state| ((), s.fsm.cancel_reload(state)));
    }

    fn on_c2s_aim(&self, host: &mut dyn ServerHost, player: PlayerRef, msg: ClientMessagePlayerAim) {
        let now = now_millis();
        self.with_gun(host, player, |s, _st, _gd, _c, _i, state| {
            let (r, out) = s.fsm.try_aim(now, msg.is_aim, state);
            (r, out)
        });
    }

    fn on_c2s_bolt(&self, host: &mut dyn ServerHost, player: PlayerRef) {
        let now = now_millis();
        self.with_gun(host, player, |s, _st, gd, _c, item, state| {
            let (r, out) = s.fsm.try_bolt(now, gd, item, state);
            (r, out)
        });
    }

    fn on_c2s_draw(&self, host: &mut dyn ServerHost, player: PlayerRef, _msg: ClientMessagePlayerDraw) {
        let now = now_millis();
        self.with_gun(host, player, |s, _st, gd, _c, item, state| {
            ((), s.fsm.try_draw(now, 0.0, gd, item, state))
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
        if msg.is_crawl && !crate::config::ENABLE_CRAWL.get() {
            return;
        }
        if let Ok(mut m) = self.shooters.lock() {
            m.entry(player).or_default().is_crawling = msg.is_crawl;
        }
        let _ = host;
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

    fn on_c2s_storage(&self, host: &mut dyn ServerHost, player: PlayerRef, msg: ClientMessageStorage) {
        let (Some(&ammo), Some(&boxed)) = (self.ammo_key.get(), self.ammo_box_key.get()) else {
            return;
        };
        let store = self.store.load_full();
        crate::storage::serve(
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
        );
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
        cr.muzzle_flash_until_ms = now + 50;
        cr.muzzle_light_until_ms = now + 55;
        if let Ok(gun_id) = ResourceId::parse(&msg.gun_id)
            && let Some(gd) = store.get_gun_data(&gun_id)
        {
            let ads = cr.ads_dynamics.value();
            let zoom = cr
                .assets
                .resolve_gun_display(&store, &gun_id)
                .map(|d| d.iron_zoom)
                .unwrap_or(1.2);
            cr.recoil.on_shoot_with_ads(gd, 1.0, ads, zoom);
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
        if let Ok(mut cr) = self.client_render.lock() {
            cr.is_aiming = false;
            cr.sound.stop_interruptible(Some(host));
            cr.anim_fsm.trigger_reload(msg.is_empty);
        }
    }

    fn on_s2c_gun_fire_select(&self, _host: &mut dyn ClientHost, _msg: ServerMessageGunFireSelect) {
        if let Ok(mut cr) = self.client_render.lock() {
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

    fn on_s2c_gun_bolt(&self, _host: &mut dyn ClientHost, _msg: ServerMessageGunBolt) {
        if let Ok(mut cr) = self.client_render.lock() {
            cr.anim_fsm.trigger_bolt();
        }
    }

    fn on_s2c_gun_melee(&self, _host: &mut dyn ClientHost, _msg: ServerMessageGunMelee) {
        let store = self.store.load_full();
        if let Ok(mut cr) = self.client_render.lock() {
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
        let store = self.store.load_full();
        if let Ok(mut cr) = self.client_render.lock() {
            let cr = &mut *cr;
            cr.hit_marker.record_hit(now_millis(), msg.is_headshot, false);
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
        let store = self.store.load_full();
        if let Ok(mut cr) = self.client_render.lock() {
            let cr = &mut *cr;
            cr.hit_marker.record_hit(now_millis(), msg.is_headshot, true);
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
        if let Ok(mut cr) = self.client_render.lock() {
            let cr = &mut *cr;
            let disp = ResourceId::parse(&msg.gun_id)
                .ok()
                .and_then(|gid| cr.assets.resolve_gun_display(&store, &gid).cloned());
            let interruptible = msg.sound_name.starts_with("reload")
                || msg.sound_name.starts_with("inspect")
                || msg.sound_name == "draw";
            cr.sound.play_gun_sound(
                Some(host),
                &mut cr.assets,
                disp.as_deref(),
                &msg.sound_name,
                msg.volume,
                msg.pitch,
                interruptible,
            );
        }
    }
}
