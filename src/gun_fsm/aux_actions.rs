//! Auxiliary firearm actions: Aim (ADS), Sprint transition, Heat/Overheat cooling,
//! and Gun Melee strikes.

use crate::gun_fsm::item_state::GunItemState;
use crate::gun_fsm::shoot::get_draw_cooldown_ms;
use crate::gun_fsm::shooter_state::ShooterState;
use crate::gunpack::gun_data::GunData;

/// Base cooling rate in heat units per second (1.0 heat per 50 ms tick at `cooling_multiplier = 1.0`).
pub const BASE_HEAT_COOLING_PER_SEC: f32 = 20.0;

/// Outcome of attempting a gun melee strike.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MeleeStartResult {
    Started,
    NoMeleeConfig,
    Cooldown,
    Blocked,
}

/// Parameters emitted when a melee strike's prep window completes and hits targets.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MeleeHitSpec {
    pub distance: f32,
    pub range_angle: f32,
    pub damage: f32,
    pub knockback: f32,
}

/// Returns the interpolated heat RPM multiplier (`GunItemDataAccessor.java:423-430`).
#[inline]
pub fn heat_lerp_rpm(gun_data: &GunData, item: &GunItemState) -> f32 {
    let Some(heat) = gun_data.heat else {
        return 1.0;
    };
    if heat.max <= 0.0 {
        return 1.0;
    }
    let t = item.heat_amount / heat.max;
    heat.min_rpm_mod + (heat.max_rpm_mod - heat.min_rpm_mod) * t
}

/// Returns the interpolated heat inaccuracy multiplier (`GunItemDataAccessor.java:431-438`).
#[inline]
pub fn heat_lerp_inaccuracy(gun_data: &GunData, item: &GunItemState) -> f32 {
    let Some(heat) = gun_data.heat else {
        return 1.0;
    };
    if heat.max <= 0.0 {
        return 1.0;
    }
    let t = item.heat_amount / heat.max;
    heat.min_inaccuracy + (heat.max_inaccuracy - heat.min_inaccuracy) * t
}

/// Toggles aiming (ADS). Blocked only when the gun requests `force_aim_exit_on_reload` /
/// `force_aim_exit_on_bolt` (`LivingEntityAim.java:29-56`). Sprint decays smoothly in `tick_sprint`.
///
/// Returns the resulting `state.is_aiming`.
pub fn try_aim(now_ms: i64, want_aim: bool, gun_data: &GunData, state: &mut ShooterState) -> bool {
    if !want_aim {
        state.is_aiming = false;
        state.aiming_timestamp = now_ms;
        return false;
    }
    if (gun_data.force_aim_exit_on_reload && state.reload_state.is_reloading())
        || (gun_data.force_aim_exit_on_bolt && state.is_bolting)
    {
        state.is_aiming = false;
        return false;
    }
    state.is_aiming = true;
    state.aiming_timestamp = now_ms;
    true
}

/// Smoothly advances `state.aiming_progress` in `[0.0, 1.0]` over `dt_s` seconds.
pub fn tick_aim(dt_s: f32, ads_time_s: f32, gun_data: &GunData, state: &mut ShooterState) {
    if (gun_data.force_aim_exit_on_reload && state.reload_state.is_reloading())
        || (gun_data.force_aim_exit_on_bolt && state.is_bolting)
    {
        state.is_aiming = false;
    }
    let step = if ads_time_s <= 1e-4 {
        1.0
    } else {
        (dt_s.max(0.0)) / ads_time_s
    };
    if state.is_aiming {
        state.aiming_progress = (state.aiming_progress + step).min(1.0);
        state.sprint_time_s = 0.0;
    } else {
        state.aiming_progress = (state.aiming_progress - step).max(0.0);
    }
}

/// Processed sprint state matching `LivingEntitySprint.java:16-21`:
/// aiming or reload-feeding suppresses sprinting (reload-finishing allows sprint).
#[inline]
pub fn processed_sprint_status(raw_sprint: bool, state: &ShooterState) -> bool {
    !state.is_aiming
        && (!state.reload_state.is_reloading() || state.reload_state.is_finishing())
        && raw_sprint
}

/// Advances sprint transition time (`sprint_time_s` in `[0.0, gun_data.sprint_time]`).
/// When aiming or reload-feeding suppresses sprint (`LivingEntitySprint.java:16-21`),
/// `sprint_time_s` decays smoothly toward `0.0` rather than snapping.
pub fn tick_sprint(
    now_ms: i64,
    dt_s: f32,
    is_sprinting: bool,
    gun_data: &GunData,
    state: &mut ShooterState,
) {
    let max_sprint = gun_data.sprint_time.max(0.0);
    if max_sprint <= 0.0 {
        state.sprint_time_s = 0.0;
        return;
    }
    if processed_sprint_status(is_sprinting, state) && !state.is_sneaking {
        state.sprint_timestamp = now_ms;
        state.sprint_time_s = (state.sprint_time_s + dt_s.max(0.0)).min(max_sprint);
    } else {
        state.sprint_time_s = (state.sprint_time_s - dt_s.max(0.0)).max(0.0);
    }
}

/// Accumulates weapon heat on firing a shot, locking the gun (`overheated = true`)
/// once `heat_amount >= heat.max`.
pub fn apply_shot_heat(
    now_ms: i64,
    gun_data: &GunData,
    item: &mut GunItemState,
    state: &mut ShooterState,
) {
    let Some(heat) = gun_data.heat else {
        return;
    };
    if heat.max <= 0.0 {
        return;
    }
    state.heat_timestamp = now_ms;
    item.heat_amount = (item.heat_amount + heat.per_shot.max(0.0)).min(heat.max);
    if item.heat_amount >= heat.max {
        item.overheated = true;
    }
}

/// Cools a held firearm according to `cooling_delay` / `over_heat_time` and `cooling_multiplier`.
/// Clears `overheated` once heat returns to `0.0`.
pub fn tick_heat(
    now_ms: i64,
    dt_s: f32,
    gun_data: &GunData,
    item: &mut GunItemState,
    state: &ShooterState,
) {
    let Some(heat) = gun_data.heat else {
        return;
    };
    if item.heat_amount <= 0.0 {
        item.heat_amount = 0.0;
        item.overheated = false;
        return;
    }

    let delay_ms = if item.overheated {
        heat.over_heat_time as i64
    } else {
        heat.cooling_delay as i64
    };
    if state.heat_timestamp >= 0 && now_ms - state.heat_timestamp < delay_ms {
        return;
    }

    // Matches TaCZ 1.2.0 `ModernKineticGunScriptAPI.calcHeatReduction(heatTimestamp)`:
    // per 50 ms tick reduction ramps linearly with time since the last shot so cooling is
    // quadratic (`max = cooling_multiplier * t^2`), keeping sustained fire heating up even
    // when `cooling_delay` is tiny (e.g. M134 Minigun's 5 ms).
    let elapsed_ms = if state.heat_timestamp >= 0 {
        (now_ms - state.heat_timestamp).max(0) as f32
    } else {
        1_000.0
    };
    let per_tick = (elapsed_ms / 10_000.0) * heat.cooling_multiplier.max(0.0);
    let cool = per_tick * (dt_s.max(0.0) / 0.05);
    item.heat_amount = (item.heat_amount - cool).max(0.0);
    if item.heat_amount <= 0.0 {
        item.overheated = false;
    }
}

/// Cools a holstered firearm sitting in a player's inventory (`ModernKineticGunItem.java:21-33`).
/// Does nothing when `inventory_cooling_per_tick` is non-finite or `<= 0.0`.
pub fn cool_in_inventory(dt_s: f32, gun_data: &GunData, item: &mut GunItemState) {
    let Some(heat) = gun_data.heat else {
        return;
    };
    let per_tick = heat.inventory_cooling_per_tick;
    if !per_tick.is_finite() || per_tick <= 0.0 {
        return;
    }
    if item.heat_amount <= 0.0 {
        item.heat_amount = 0.0;
        item.overheated = false;
        return;
    }
    let cool = per_tick * (dt_s.max(0.0) / 0.05);
    item.heat_amount = (item.heat_amount - cool).max(0.0);
    if item.heat_amount <= 0.0 {
        item.overheated = false;
    }
}

/// Remaining melee cooldown in ms matching `LivingEntityMelee.java:130-133` (-5 ms grace).
#[inline]
pub fn get_melee_cooldown_ms(now_ms: i64, gun_data: &GunData, state: &ShooterState) -> i64 {
    let Some(melee) = gun_data.melee.as_ref() else {
        return 0;
    };
    if state.melee_timestamp < 0 {
        return 0;
    }
    let extra_cooldown_s = melee.default.as_ref().map_or(0.0, |d| d.cooldown.max(0.0));
    let total_ms = ((melee.cooldown.max(0.0) + extra_cooldown_s) * 1000.0).round() as i64 - 5;
    (total_ms.max(0) - (now_ms - state.melee_timestamp).max(0)).max(0)
}

/// Attempts to start a firearm melee strike (stock bash / bayonet).
pub fn try_melee(
    now_ms: i64,
    gun_data: &GunData,
    state: &mut ShooterState,
) -> MeleeStartResult {
    let Some(melee) = &gun_data.melee else {
        return MeleeStartResult::NoMeleeConfig;
    };
    // Match `LivingEntityMelee.java:37-41`: melee is allowed during reload (only blocked by draw/bolt/cooldown).
    if state.is_bolting
        || get_draw_cooldown_ms(now_ms, gun_data, state) > 0
        || state.melee_prep_ticks > 0
    {
        return MeleeStartResult::Blocked;
    }

    if get_melee_cooldown_ms(now_ms, gun_data, state) > 0 {
        return MeleeStartResult::Cooldown;
    }

    let prep_s = melee.default.as_ref().map_or(0.0, |d| d.prep.max(0.0));
    state.melee_timestamp = now_ms;
    // Match `LivingEntityMelee.java:51, 59, 68`: `(int)Math.max(0, prep * 20)`.
    // Melee does NOT cancel ADS (`LivingEntityMelee.java:36-77`).
    state.melee_prep_ticks = (prep_s * 20.0).max(0.0) as i32;
    MeleeStartResult::Started
}

/// Ticks pending melee prep countdown; returns `Some(MeleeHitSpec)` on the tick the strike lands.
/// Matches `LivingEntityMelee.java:79-95`: decrements `> 0` and fires on the tick it is `0`.
pub fn tick_melee(gun_data: &GunData, state: &mut ShooterState) -> Option<MeleeHitSpec> {
    if state.melee_prep_ticks < 0 {
        return None;
    }
    if state.melee_prep_ticks > 0 {
        state.melee_prep_ticks -= 1;
        return None;
    }
    state.melee_prep_ticks = -1;
    let melee = gun_data.melee.as_ref()?;
    let (distance, range_angle, damage, knockback) = match &melee.default {
        Some(d) => (
            if d.distance > 0.0 { d.distance } else { melee.distance },
            d.range_angle,
            d.damage,
            d.knockback,
        ),
        None => (melee.distance, 30.0, 2.0, 0.2),
    };
    Some(MeleeHitSpec {
        distance,
        range_angle,
        damage,
        knockback,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gun_fsm::attachment_cache::AttachmentCacheProperty;
    use crate::gun_fsm::shoot::{ShootResult, try_shoot};
    use crate::gunpack::ResourceId;
    use crate::gunpack::jsonc::from_jsonc_str;
    use crate::gunpack::store::GunPackStore;

    #[test]
    fn heat_overheat_locks_shooting_and_cools_down() {
        let gun: GunData = from_jsonc_str(
            r#"{
                "ammo": "tacz:556x45",
                "ammo_amount": 100,
                "bolt": "open_bolt",
                "rpm": 600,
                "bullet": { "damage": 8.0, "speed": 250 },
                "fire_mode": ["auto"],
                "heat": {
                    "max": 20.0,
                    "per_shot": 10.0,
                    "cooling_multiplier": 1.0,
                    "cooling_delay": 500,
                    "over_heat_time": 1000
                }
            }"#,
        )
        .unwrap();
        let mut item = GunItemState::new_for_gun(ResourceId::parse("tacz:minigun").unwrap(), &gun);
        let cache =
            AttachmentCacheProperty::recompute(&gun, &item, &GunPackStore::default(), None)
                .unwrap();
        let mut state = ShooterState::default();

        // Shot 1 -> heat 10, not overheated.
        assert_eq!(
            try_shoot(1_000, 1_000, 50, &gun, &cache, &mut item, &mut state),
            ShootResult::Success
        );
        assert_eq!(item.heat_amount, 10.0);
        assert!(!item.overheated);

        // Shot 2 -> heat 20 -> overheated!
        assert_eq!(
            try_shoot(1_100, 1_100, 50, &gun, &cache, &mut item, &mut state),
            ShootResult::Success
        );
        assert_eq!(item.heat_amount, 20.0);
        assert!(item.overheated);

        // Shot 3 -> blocked by overheat.
        assert_eq!(
            try_shoot(1_200, 1_200, 50, &gun, &cache, &mut item, &mut state),
            ShootResult::Overheated
        );

        // During over_heat_time (1_100 + 900 = 2_000) -> does not cool yet.
        tick_heat(2_000, 0.5, &gun, &mut item, &state);
        assert_eq!(item.heat_amount, 20.0);
        assert!(item.overheated);

        // After over_heat_time (2_100), TaCZ calcHeatReduction ramps linearly with elapsed time:
        // at elapsed=1000 ms, cooling = 0.1/tick (2.0/s); over 10s of cooling ticks it drains to 0.
        tick_heat(2_100, 0.05, &gun, &mut item, &state);
        assert!((item.heat_amount - 19.9).abs() < 1e-4, "expected 19.9, got {}", item.heat_amount);
        assert!(item.overheated);

        for step in 1..=200 {
            tick_heat(2_100 + step * 50, 0.05, &gun, &mut item, &state);
        }
        assert_eq!(item.heat_amount, 0.0);
        assert!(!item.overheated);
    }

    #[test]
    fn minigun_heats_up_and_overheats_with_5ms_cooling_delay() {
        let gun: GunData = from_jsonc_str(
            r#"{
                "ammo": "tacz:308",
                "ammo_amount": 400,
                "bolt": "open_bolt",
                "rpm": 1200,
                "bullet": { "damage": 8.0, "speed": 250 },
                "fire_mode": ["auto"],
                "heat": {
                    "max": 500.0,
                    "per_shot": 2.0,
                    "cooling_multiplier": 15.0,
                    "inventory_cooling_per_tick": 3.25,
                    "cooling_delay": 5,
                    "over_heat_time": 2500
                }
            }"#,
        )
        .unwrap();
        let mut item = GunItemState::new_for_gun(ResourceId::parse("tacz:minigun").unwrap(), &gun);
        let cache =
            AttachmentCacheProperty::recompute(&gun, &item, &GunPackStore::default(), None)
                .unwrap();
        let mut state = ShooterState::default();

        // Fire at 1200 rpm (1 shot every 50 ms) ticking heat every 50 ms (stops once overheated).
        let mut reached_overheat = false;
        for i in 0..300 {
            let t = 1_000 + i * 50;
            if !item.overheated {
                let _ = try_shoot(t, t, 50, &gun, &cache, &mut item, &mut state);
                if item.overheated {
                    reached_overheat = true;
                    break;
                }
            }
            tick_heat(t + 50, 0.05, &gun, &mut item, &state);
        }
        assert!(reached_overheat, "minigun must reach overheat while firing, heat={}", item.heat_amount);

        // Background inventory cooling uses `inventory_cooling_per_tick` (3.25 / tick).
        let before = item.heat_amount;
        cool_in_inventory(0.05, &gun, &mut item);
        assert!((before - item.heat_amount - 3.25).abs() < 1e-3);
    }

    #[test]
    fn aim_resets_sprint_and_melee_lands_after_prep() {
        let gun: GunData = from_jsonc_str(
            r#"{
                "ammo": "tacz:9mm",
                "ammo_amount": 15,
                "bolt": "open_bolt",
                "rpm": 600,
                "sprint_time": 0.2,
                "aim_time": 0.2,
                "bullet": { "damage": 6.0, "speed": 200 },
                "fire_mode": ["semi"],
                "melee": {
                    "distance": 1.5,
                    "cooldown": 0.6,
                    "default": {
                        "distance": 1.8,
                        "range_angle": 45.0,
                        "cooldown": 0.6,
                        "damage": 5.0,
                        "knockback": 0.4,
                        "prep": 0.1
                    }
                }
            }"#,
        )
        .unwrap();
        let mut state = ShooterState::default();

        tick_sprint(100, 0.15, true, &gun, &mut state);
        assert!((state.sprint_time_s - 0.15).abs() < 1e-5);

        // Starting aim suppresses sprint; `tick_sprint` decays `sprint_time_s` smoothly (`LivingEntitySprint.java:16-21`).
        assert!(try_aim(200, true, &gun, &mut state));
        assert!(!processed_sprint_status(true, &state));
        tick_sprint(250, 0.05, true, &gun, &mut state);
        assert!((state.sprint_time_s - 0.10).abs() < 1e-5);
        tick_aim(0.1, 0.2, &gun, &mut state);
        assert!((state.aiming_progress - 0.5).abs() < 1e-5);

        // Melee prep = 0.1s = 2 ticks (2->1->0->fire on tick 3 per `LivingEntityMelee.java:79-95`);
        // melee does NOT cancel ADS; additive cooldown = 0.6 + 0.6 = 1.2s (-5ms grace = 1195ms).
        assert_eq!(try_melee(300, &gun, &mut state), MeleeStartResult::Started);
        assert!(state.is_aiming);
        assert_eq!(try_melee(400, &gun, &mut state), MeleeStartResult::Blocked);
        assert_eq!(tick_melee(&gun, &mut state), None);
        assert_eq!(tick_melee(&gun, &mut state), None);
        let hit = tick_melee(&gun, &mut state).expect("melee hit expected on 2nd tick");
        assert!((hit.damage - 5.0).abs() < 1e-5);
        assert!((hit.distance - 1.8).abs() < 1e-5);
        assert_eq!(try_melee(1_490, &gun, &mut state), MeleeStartResult::Cooldown);
        assert_eq!(try_melee(1_500, &gun, &mut state), MeleeStartResult::Started);
    }

    #[test]
    fn aim_respects_force_exit_flags_and_cool_in_inventory_skips_non_positive() {
        let mut gun: GunData = from_jsonc_str(
            r#"{
                "ammo": "tacz:9mm",
                "bullet": { "damage": 6.0, "speed": 200 },
                "heat": { "max": 100.0, "inventory_cooling_per_tick": 0.0 }
            }"#,
        )
        .unwrap();
        let mut item = GunItemState::new_for_gun(ResourceId::parse("tacz:pistol").unwrap(), &gun);
        item.heat_amount = 50.0;
        // `inventory_cooling_per_tick <= 0` must NOT cool (`ModernKineticGunItem.java:21-22`).
        cool_in_inventory(0.5, &gun, &mut item);
        assert_eq!(item.heat_amount, 50.0);

        let mut st = ShooterState::default();
        st.reload_state = crate::gun_fsm::shooter_state::ReloadState::TacticalReloadFeeding;
        st.aiming_progress = 0.7;
        // Default `force_aim_exit_on_reload = false` keeps ADS allowed during reload.
        assert!(try_aim(100, true, &gun, &mut st));
        tick_aim(0.05, 0.2, &gun, &mut st);
        assert!(st.is_aiming && st.aiming_progress > 0.7);

        // When `force_aim_exit_on_reload = true`, ADS exits smoothly (no hard snap to 0).
        gun.force_aim_exit_on_reload = true;
        let before = st.aiming_progress;
        tick_aim(0.05, 0.2, &gun, &mut st);
        assert!(!st.is_aiming);
        assert!(st.aiming_progress > 0.0 && st.aiming_progress < before);
    }
}
