//! High-level domain facade [`GunFsmService`] coordinating firearm FSM actions
//! and returning pure domain events ([`FsmOutput`]) without direct render or network calls.

use crate::gun_fsm::attachment_cache::AttachmentCacheProperty;
use crate::gun_fsm::aux_actions::{
    MeleeHitSpec, MeleeStartResult, heat_lerp_inaccuracy, tick_aim, tick_heat, tick_melee,
    tick_sprint, try_aim, try_melee,
};
use crate::gun_fsm::item_state::GunItemState;
use crate::gun_fsm::reload_bolt::{
    BoltStartResult, BoltTickEvent, DEFAULT_BOLT_ACTION_TIME_S, DEFAULT_BOLT_FEED_TIME_S,
    ReloadStartResult, ReloadTickEvent, cancel_reload, effective_max_ammo, tick_bolt, tick_reload,
    try_bolt, try_reload,
};
use crate::gun_fsm::shoot::{
    DEFAULT_TICK_MS, FireSelectResult, ShootResult, tick_burst, try_draw, try_fire_select,
    try_shoot,
};
use crate::gun_fsm::shooter_state::ShooterState;
use crate::gunpack::ResourceId;
use crate::gunpack::gun_data::{FireMode, GunData};
use crate::gunpack::store::GunPackStore;

/// Ballistic launch specification emitted by [`GunFsmService`] when a shot succeeds.
#[derive(Clone, Debug, PartialEq)]
pub struct BulletSpawnSpec {
    pub gun_id: ResourceId,
    pub ammo_id: ResourceId,
    pub bullet_amount: u32,
    pub speed: f32,
    pub damage: f32,
    pub knockback: f32,
    pub armor_ignore: f32,
    pub head_shot_multiplier: f32,
    pub pierce: u32,
    /// TaCZ inaccuracy of the shooter's current stance.
    pub spread: f32,
    pub damage_adjust: Vec<crate::gunpack::gun_data::DistanceDamagePair>,
    pub effective_range: f32,
    pub is_silenced: bool,
    /// `GunSoundAngerEvent.java:53-61`: true whenever any installed attachment defines `SilenceModifier`.
    pub has_silencer: bool,
}

/// Domain events emitted by [`GunFsmService`] for the network / ballistics / audio layers.
#[derive(Clone, Debug, PartialEq)]
pub enum FsmOutput {
    SpawnBullet(BulletSpawnSpec),
    PlaySound {
        gun_id: ResourceId,
        sound_name: String,
        silenced: bool,
        distance_addend: i32,
    },
    ConsumeAmmo {
        ammo_id: ResourceId,
        count: u32,
    },
    FireModeChanged {
        fire_mode: FireMode,
    },
    /// A stock or bayonet strike began (drives the animation).
    MeleeStarted,
    ReloadStarted {
        is_empty: bool,
    },
    ReloadFinished {
        is_empty: bool,
    },
    BoltStarted,
    BoltFinished,
    DrawStarted {
        gun_id: ResourceId,
        draw_time_ms: i64,
    },
    MeleeHit(MeleeHitSpec),
    SyncState,
}

/// Context passed into [`GunFsmService::tick_shooter`] each server/client tick.
#[derive(Clone, Copy, Debug)]
pub struct ShooterTickInput {
    pub now_ms: i64,
    pub dt_s: f32,
    pub is_sprinting: bool,
    pub available_reserve_ammo: u32,
    pub bolt_feed_time_s: f32,
    pub bolt_action_time_s: f32,
}

impl Default for ShooterTickInput {
    fn default() -> Self {
        Self {
            now_ms: 0,
            dt_s: 0.05,
            is_sprinting: false,
            available_reserve_ammo: 0,
            bolt_feed_time_s: DEFAULT_BOLT_FEED_TIME_S,
            bolt_action_time_s: DEFAULT_BOLT_ACTION_TIME_S,
        }
    }
}

/// Pure, side-effect-free firearm FSM service.
#[derive(Clone, Copy, Debug, Default)]
pub struct GunFsmService {
    pub tick_ms: i64,
}

impl GunFsmService {
    pub fn new() -> Self {
        Self {
            tick_ms: DEFAULT_TICK_MS,
        }
    }

    pub fn try_draw(
        &self,
        now_ms: i64,
        prev_put_away_remaining_s: f32,
        gun_data: &GunData,
        item: &GunItemState,
        state: &mut ShooterState,
    ) -> Vec<FsmOutput> {
        let draw_time_ms = try_draw(now_ms, prev_put_away_remaining_s, gun_data, state);
        vec![
            FsmOutput::DrawStarted {
                gun_id: item.gun_id.clone(),
                draw_time_ms,
            },
            FsmOutput::PlaySound {
                gun_id: item.gun_id.clone(),
                sound_name: "draw".into(),
                silenced: false,
                distance_addend: 0,
            },
            FsmOutput::SyncState,
        ]
    }

    pub fn try_shoot(
        &self,
        now_ms: i64,
        client_ts: i64,
        gun_data: &GunData,
        cache: &AttachmentCacheProperty,
        item: &mut GunItemState,
        state: &mut ShooterState,
    ) -> (ShootResult, Vec<FsmOutput>) {
        let res = try_shoot(now_ms, client_ts, self.tick_ms, gun_data, cache, item, state);
        if res != ShootResult::Success {
            return (res, Vec::new());
        }
        (res, build_shot_outputs(gun_data, cache, item, state))
    }

    pub fn try_fire_select(
        &self,
        now_ms: i64,
        gun_data: &GunData,
        item: &mut GunItemState,
        state: &ShooterState,
    ) -> (FireSelectResult, Vec<FsmOutput>) {
        let res = try_fire_select(now_ms, gun_data, item, state);
        if let FireSelectResult::Changed(fire_mode) = res {
            let out = vec![
                FsmOutput::FireModeChanged { fire_mode },
                FsmOutput::PlaySound {
                    gun_id: item.gun_id.clone(),
                    sound_name: "fire_select".into(),
                    silenced: false,
                    distance_addend: 0,
                },
                FsmOutput::SyncState,
            ];
            return (res, out);
        }
        (res, Vec::new())
    }

    pub fn try_reload(
        &self,
        now_ms: i64,
        available_reserve_ammo: u32,
        rpm: u32,
        gun_data: &GunData,
        store: Option<&GunPackStore>,
        item: &GunItemState,
        state: &mut ShooterState,
    ) -> (ReloadStartResult, Vec<FsmOutput>) {
        let max_ammo = effective_max_ammo(gun_data, item, store);
        let res = try_reload(
            now_ms,
            available_reserve_ammo,
            max_ammo,
            rpm,
            gun_data,
            item,
            state,
        );
        let is_empty = match res {
            ReloadStartResult::StartedEmpty => true,
            ReloadStartResult::StartedTactical => false,
            _ => return (res, Vec::new()),
        };
        let sound_name = if is_empty {
            "reload_empty"
        } else {
            "reload_tactical"
        };
        let out = vec![
            FsmOutput::ReloadStarted { is_empty },
            FsmOutput::PlaySound {
                gun_id: item.gun_id.clone(),
                sound_name: sound_name.into(),
                silenced: false,
                distance_addend: 0,
            },
            FsmOutput::SyncState,
        ];
        (res, out)
    }

    pub fn cancel_reload(&self, state: &mut ShooterState) -> Vec<FsmOutput> {
        if cancel_reload(state) {
            vec![FsmOutput::SyncState]
        } else {
            Vec::new()
        }
    }

    pub fn try_bolt(
        &self,
        now_ms: i64,
        rpm: u32,
        available_reserve_ammo: u32,
        gun_data: &GunData,
        item: &GunItemState,
        state: &mut ShooterState,
    ) -> (BoltStartResult, Vec<FsmOutput>) {
        let res = try_bolt(now_ms, rpm, available_reserve_ammo, gun_data, item, state);
        if res == BoltStartResult::Started {
            let out = vec![
                FsmOutput::BoltStarted,
                FsmOutput::PlaySound {
                    gun_id: item.gun_id.clone(),
                    sound_name: "bolt".into(),
                    silenced: false,
                    distance_addend: 0,
                },
                FsmOutput::SyncState,
            ];
            return (res, out);
        }
        (res, Vec::new())
    }

    pub fn try_aim(
        &self,
        now_ms: i64,
        want_aim: bool,
        gun_data: &GunData,
        state: &mut ShooterState,
    ) -> (bool, Vec<FsmOutput>) {
        let prev = state.is_aiming;
        let now_aiming = try_aim(now_ms, want_aim, gun_data, state);
        let out = if now_aiming != prev {
            vec![FsmOutput::SyncState]
        } else {
            Vec::new()
        };
        (now_aiming, out)
    }

    pub fn try_melee(
        &self,
        now_ms: i64,
        gun_data: &GunData,
        item: &GunItemState,
        state: &mut ShooterState,
    ) -> (MeleeStartResult, Vec<FsmOutput>) {
        let res = try_melee(now_ms, gun_data, state);
        if res == MeleeStartResult::Started {
            let out = vec![
                FsmOutput::MeleeStarted,
                FsmOutput::PlaySound {
                    gun_id: item.gun_id.clone(),
                    sound_name: "melee_push".into(),
                    silenced: false,
                    distance_addend: 0,
                },
                FsmOutput::SyncState,
            ];
            return (res, out);
        }
        (res, Vec::new())
    }

    /// Advances all per-tick shooter timers (burst follow-ups, reload phases, bolt cycling,
    /// ADS interpolation, sprint transition, heat cooling, and melee strike prep).
    pub fn tick_shooter(
        &self,
        input: ShooterTickInput,
        gun_data: &GunData,
        cache: &AttachmentCacheProperty,
        store: Option<&GunPackStore>,
        item: &mut GunItemState,
        state: &mut ShooterState,
    ) -> Vec<FsmOutput> {
        let mut outputs = Vec::new();

        // 1. Burst follow-up shot(s) (allows >20 Hz hyperbursts to keep exact BPM cadence).
        while let Some(ShootResult::Success) =
            tick_burst(input.now_ms, gun_data, cache, item, state)
        {
            outputs.extend(build_shot_outputs(gun_data, cache, item, state));
        }

        // 2. Reload phase transitions
        let max_ammo = effective_max_ammo(gun_data, item, store);
        match tick_reload(
            input.now_ms,
            input.available_reserve_ammo,
            max_ammo,
            gun_data,
            item,
            state,
        ) {
            ReloadTickEvent::None => {}
            ReloadTickEvent::Fed {
                consumed_ammo,
                is_empty,
            } => {
                if consumed_ammo > 0 {
                    outputs.push(FsmOutput::ConsumeAmmo {
                        ammo_id: gun_data.ammo.clone(),
                        count: consumed_ammo,
                    });
                }
                if !state.reload_state.is_reloading() {
                    outputs.push(FsmOutput::ReloadFinished { is_empty });
                }
                outputs.push(FsmOutput::SyncState);
            }
            ReloadTickEvent::Finished { is_empty } => {
                outputs.push(FsmOutput::ReloadFinished { is_empty });
                outputs.push(FsmOutput::SyncState);
            }
        }

        // 3. Manual bolt cycling
        match tick_bolt(
            input.now_ms,
            input.bolt_feed_time_s,
            input.bolt_action_time_s,
            gun_data,
            item,
            state,
        ) {
            BoltTickEvent::None => {}
            BoltTickEvent::Chambered => outputs.push(FsmOutput::SyncState),
            BoltTickEvent::Finished => {
                outputs.push(FsmOutput::BoltFinished);
                outputs.push(FsmOutput::SyncState);
            }
        }

        // 4. Aim & Sprint
        tick_aim(input.dt_s, cache.ads_time, gun_data, state);
        tick_sprint(input.now_ms, input.dt_s, input.is_sprinting, gun_data, state);

        // 5. Heat cooling
        tick_heat(input.now_ms, input.dt_s, gun_data, item, state);

        // 6. Melee strike landing
        if let Some(hit) = tick_melee(gun_data, state) {
            outputs.push(FsmOutput::MeleeHit(hit));
        }

        outputs
    }
}

/// TaCZ `InaccuracyType.getInaccuracyType`: aim (only when fully aimed), lie, sneak, move, stand.
/// `UseHipFireInaccuracyWhileAirborne` defaults to `false`.
fn stance_inaccuracy(cache: &AttachmentCacheProperty, state: &ShooterState) -> f32 {
    let (key, default) = if state.aiming_progress >= 1.0 {
        ("aim", 0.15)
    } else if state.is_crawling {
        ("lie", 2.5)
    } else if state.is_sneaking {
        ("sneak", 3.5)
    } else if state.is_moving {
        ("move", 5.75)
    } else {
        ("stand", 5.0)
    };
    cache.inaccuracy.get(key).copied().unwrap_or(default).max(0.0)
}

fn build_shot_outputs(
    gun_data: &GunData,
    cache: &AttachmentCacheProperty,
    item: &GunItemState,
    state: &ShooterState,
) -> Vec<FsmOutput> {
    let spread = stance_inaccuracy(cache, state) * heat_lerp_inaccuracy(gun_data, item);

    let spec = BulletSpawnSpec {
        gun_id: item.gun_id.clone(),
        ammo_id: gun_data.ammo.clone(),
        bullet_amount: gun_data.bullet.bullet_amount.max(1),
        speed: cache.ammo_speed,
        damage: cache.damage,
        knockback: cache.knockback,
        armor_ignore: cache.armor_ignore,
        head_shot_multiplier: cache.head_shot_multiplier,
        pierce: cache.pierce,
        spread,
        damage_adjust: cache.damage_adjust.clone(),
        effective_range: cache.effective_range,
        is_silenced: cache.use_silence_sound,
        has_silencer: cache.has_silencer,
    };

    vec![
        FsmOutput::SpawnBullet(spec),
        FsmOutput::PlaySound {
            gun_id: item.gun_id.clone(),
            sound_name: if cache.use_silence_sound {
                "silence".into()
            } else {
                "shoot".into()
            },
            silenced: cache.use_silence_sound,
            distance_addend: cache.silence_distance_addend,
        },
        FsmOutput::SyncState,
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gunpack::jsonc::from_jsonc_str;

    #[test]
    fn service_end_to_end_draw_shoot_reload_and_fire_select() {
        let gun: GunData = from_jsonc_str(
            r#"{
                "ammo": "tacz:762x39",
                "ammo_amount": 2,
                "bolt": "closed_bolt",
                "rpm": 600,
                "draw_time": 0.3,
                "bullet": { "damage": 9.5, "speed": 260 },
                "reload": {
                    "type": "magazine",
                    "feed": { "empty": 1.0, "tactical": 0.6 },
                    "cooldown": { "empty": 1.2, "tactical": 0.8 }
                },
                "fire_mode": ["auto", "semi"]
            }"#,
        )
        .unwrap();
        let mut item = GunItemState::new_for_gun(ResourceId::parse("tacz:ak47").unwrap(), &gun);
        let cache =
            AttachmentCacheProperty::recompute(&gun, &item, &GunPackStore::default(), None)
                .unwrap();
        let mut state = ShooterState::default();
        let svc = GunFsmService::new();

        // Draw blocks shooting for 300ms (-5ms tolerance).
        let draw_out = svc.try_draw(1_000, 0.0, &gun, &item, &mut state);
        assert!(matches!(draw_out[0], FsmOutput::DrawStarted { draw_time_ms: 300, .. }));

        let (res, _) = svc.try_shoot(1_200, 1_200, &gun, &cache, &mut item, &mut state);
        assert_eq!(res, ShootResult::DrawCooldown);

        // Shoot after draw completes.
        let (res, out) = svc.try_shoot(1_300, 1_300, &gun, &cache, &mut item, &mut state);
        assert_eq!(res, ShootResult::Success);
        assert!(matches!(out[0], FsmOutput::SpawnBullet(_)));

        // Switch fire mode Auto -> Semi.
        let (fs_res, fs_out) = svc.try_fire_select(1_350, &gun, &mut item, &state);
        assert_eq!(fs_res, FireSelectResult::Changed(FireMode::Semi));
        assert!(matches!(
            fs_out[0],
            FsmOutput::FireModeChanged {
                fire_mode: FireMode::Semi
            }
        ));

        // Tactical reload (1 in barrel, 1 in mag -> needs 1).
        let (rl_res, _) = svc.try_reload(1_400, 30, cache.rpm, &gun, None, &item, &mut state);
        assert_eq!(rl_res, ReloadStartResult::StartedTactical);

        // Shooting blocked while reloading.
        let (res, _) = svc.try_shoot(1_600, 1_600, &gun, &cache, &mut item, &mut state);
        assert_eq!(res, ShootResult::IsReloading);

        // Tick at feed time (1400 + 600 = 2000) -> consumes 1 round.
        let tick_out = svc.tick_shooter(
            ShooterTickInput {
                now_ms: 2_000,
                available_reserve_ammo: 30,
                ..ShooterTickInput::default()
            },
            &gun,
            &cache,
            None,
            &mut item,
            &mut state,
        );
        assert!(tick_out.iter().any(|e| matches!(e, FsmOutput::ConsumeAmmo { count: 1, .. })));

        // Tick at finish time (1400 + 800 = 2200) -> reload finishes, shooting allowed again.
        let tick_out = svc.tick_shooter(
            ShooterTickInput {
                now_ms: 2_200,
                available_reserve_ammo: 29,
                ..ShooterTickInput::default()
            },
            &gun,
            &cache,
            None,
            &mut item,
            &mut state,
        );
        assert!(tick_out.iter().any(|e| matches!(e, FsmOutput::ReloadFinished { is_empty: false })));

        let (res, _) = svc.try_shoot(2_300, 2_300, &gun, &cache, &mut item, &mut state);
        assert_eq!(res, ShootResult::Success);
    }
}
