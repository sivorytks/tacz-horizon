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

/// Toggles aiming (ADS). Starting aim forces sprint transition reset (`sprint_time_s = 0.0`)
/// and is blocked while reloading or cycling the bolt.
///
/// Returns the resulting `state.is_aiming`.
pub fn try_aim(now_ms: i64, want_aim: bool, state: &mut ShooterState) -> bool {
    if !want_aim {
        state.is_aiming = false;
        state.aiming_timestamp = now_ms;
        return false;
    }
    if state.reload_state.is_reloading() || state.is_bolting {
        state.is_aiming = false;
        return false;
    }
    state.is_aiming = true;
    state.aiming_timestamp = now_ms;
    state.sprint_time_s = 0.0;
    true
}

/// Smoothly advances `state.aiming_progress` in `[0.0, 1.0]` over `dt_s` seconds.
pub fn tick_aim(dt_s: f32, ads_time_s: f32, state: &mut ShooterState) {
    if state.reload_state.is_reloading() || state.is_bolting {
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

/// Advances sprint transition time (`sprint_time_s` in `[0.0, gun_data.sprint_time]`).
/// Aiming forces sprint to 0.
pub fn tick_sprint(
    now_ms: i64,
    dt_s: f32,
    is_sprinting: bool,
    gun_data: &GunData,
    state: &mut ShooterState,
) {
    let max_sprint = gun_data.sprint_time.max(0.0);
    if state.is_aiming || max_sprint <= 0.0 {
        state.sprint_time_s = 0.0;
        return;
    }
    if is_sprinting {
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

    let cool = BASE_HEAT_COOLING_PER_SEC * heat.cooling_multiplier.max(0.0) * dt_s.max(0.0);
    item.heat_amount = (item.heat_amount - cool).max(0.0);
    if item.heat_amount <= 0.0 {
        item.overheated = false;
    }
}

/// Cools a holstered firearm sitting in a player's inventory.
pub fn cool_in_inventory(dt_s: f32, gun_data: &GunData, item: &mut GunItemState) {
    let Some(heat) = gun_data.heat else {
        return;
    };
    if item.heat_amount <= 0.0 {
        item.heat_amount = 0.0;
        item.overheated = false;
        return;
    }
    let cool = BASE_HEAT_COOLING_PER_SEC * heat.cooling_multiplier.max(0.0) * dt_s.max(0.0);
    item.heat_amount = (item.heat_amount - cool).max(0.0);
    if item.heat_amount <= 0.0 {
        item.overheated = false;
    }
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
    if state.reload_state.is_reloading()
        || state.is_bolting
        || get_draw_cooldown_ms(now_ms, gun_data, state) > 0
        || state.melee_prep_ticks > 0
    {
        return MeleeStartResult::Blocked;
    }

    let cooldown_s = melee
        .default
        .as_ref()
        .map(|d| if d.cooldown > 0.0 { d.cooldown } else { melee.cooldown })
        .unwrap_or(melee.cooldown);
    let cooldown_ms = (cooldown_s.max(0.0) * 1000.0).round() as i64;
    if state.melee_timestamp >= 0 && now_ms - state.melee_timestamp < cooldown_ms {
        return MeleeStartResult::Cooldown;
    }

    let prep_s = melee.default.as_ref().map_or(0.0, |d| d.prep.max(0.0));
    state.melee_timestamp = now_ms;
    state.melee_prep_ticks = ((prep_s * 20.0).round() as i32).max(1);
    state.is_aiming = false;
    state.aiming_progress = 0.0;
    MeleeStartResult::Started
}

/// Ticks pending melee prep countdown; returns `Some(MeleeHitSpec)` on the tick the strike lands.
pub fn tick_melee(gun_data: &GunData, state: &mut ShooterState) -> Option<MeleeHitSpec> {
    if state.melee_prep_ticks <= 0 {
        return None;
    }
    state.melee_prep_ticks -= 1;
    if state.melee_prep_ticks > 0 {
        return None;
    }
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

        // After over_heat_time (2_100), 1.0s at 20 heat/s cools fully to 0 and clears overheat.
        tick_heat(2_100, 1.0, &gun, &mut item, &state);
        assert_eq!(item.heat_amount, 0.0);
        assert!(!item.overheated);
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

        // Starting aim clears sprint immediately.
        assert!(try_aim(200, true, &mut state));
        assert_eq!(state.sprint_time_s, 0.0);
        tick_aim(0.1, 0.2, &mut state);
        assert!((state.aiming_progress - 0.5).abs() < 1e-5);

        // Melee prep = 0.1s = 2 ticks.
        assert_eq!(try_melee(300, &gun, &mut state), MeleeStartResult::Started);
        assert!(!state.is_aiming);
        assert_eq!(tick_melee(&gun, &mut state), None);
        let hit = tick_melee(&gun, &mut state).expect("melee hit expected on 2nd tick");
        assert!((hit.damage - 5.0).abs() < 1e-5);
        assert!((hit.distance - 1.8).abs() < 1e-5);
    }
}
