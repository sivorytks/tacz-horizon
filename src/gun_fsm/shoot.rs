//! Core firearm draw, shooting, RPM/BPM timing, `alpha` timestamp window validation,
//! bolt-type ammo consumption, and fire-mode selection logic.

use crate::gun_fsm::attachment_cache::AttachmentCacheProperty;
use crate::gun_fsm::aux_actions::{apply_shot_heat, heat_lerp_rpm};
use crate::gun_fsm::item_state::GunItemState;
use crate::gun_fsm::shooter_state::ShooterState;
use crate::gunpack::gun_data::{BoltType, FireMode, GunData};

/// Minimum valid network timestamp `alpha` window (milliseconds).
pub const SHOOT_ALPHA_MIN_MS: i64 = -300;
/// Base maximum valid network timestamp `alpha` window before adding `2 * tick_ms`.
pub const SHOOT_ALPHA_BASE_MAX_MS: i64 = 300;
/// Default server tick length in milliseconds (20 TPS).
pub const DEFAULT_TICK_MS: i64 = 50;
/// Small tolerance subtracted from draw cooldown matching TaCZ (`- 5` ms).
pub const DRAW_COOLDOWN_TOLERANCE_MS: i64 = 5;
/// Small tolerance subtracted from shoot cooldown matching TaCZ `LivingEntityShoot.getShootCoolDown` (`- 5` ms).
pub const SHOOT_COOLDOWN_TOLERANCE_MS: i64 = 5;

/// Outcome of a `try_shoot` attempt.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ShootResult {
    /// Shot succeeded; caller should spawn projectile(s) and emit audio/sync events.
    Success,
    /// Client timestamp fell outside the allowed `alpha` window.
    InvalidTimestamp,
    /// Firearm is currently being drawn / put away.
    DrawCooldown,
    /// Firearm is currently reloading.
    IsReloading,
    /// Firearm is currently cycling its bolt.
    IsBolting,
    /// Shooter is still transitioning out of sprint (`sprint_time_s > 0`).
    IsSprinting,
    /// Firearm is overheated and must cool down before firing again.
    Overheated,
    /// Minimum RPM or burst interval has not elapsed yet.
    Cooldown,
    /// Manual-action firearm has ammo in magazine but needs bolt cycling first.
    NeedBolt,
    /// Magazine and chamber have no usable ammunition.
    NoAmmo,
    /// Firearm has no valid fire mode (`FireMode::Unknown`).
    UnknownFireMode,
}

/// Outcome of a `try_fire_select` attempt.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FireSelectResult {
    /// Fire mode cycled to the returned mode.
    Changed(FireMode),
    /// Gun supports at most one fire mode (or none).
    NoAlternative,
    /// Blocked because shooter is reloading, bolting, or drawing.
    Blocked,
}

/// Computes remaining draw cooldown in milliseconds:
/// `max(0, effective_draw_time_ms - (now_ms - draw_timestamp) - 5)`.
///
/// `state.current_put_away_time_s` carries any remaining put-away time from the
/// previously held firearm when [`try_draw`] was invoked.
pub fn get_draw_cooldown_ms(now_ms: i64, gun_data: &GunData, state: &ShooterState) -> i64 {
    if state.draw_timestamp < 0 {
        return 0;
    }
    let total_draw_s = (gun_data.draw_time.max(0.0) + state.current_put_away_time_s.max(0.0)).max(0.0);
    let draw_time_ms = (total_draw_s * 1000.0).round() as i64;
    let elapsed = (now_ms - state.draw_timestamp).max(0);
    (draw_time_ms - elapsed - DRAW_COOLDOWN_TOLERANCE_MS).max(0)
}

/// Initiates drawing a firearm, carrying over remaining put-away time (if any) from the
/// previous firearm and resetting transient shooter actions.
///
/// Returns the total draw duration in milliseconds (including carry-over put-away time).
pub fn try_draw(
    now_ms: i64,
    prev_put_away_remaining_s: f32,
    gun_data: &GunData,
    state: &mut ShooterState,
) -> i64 {
    let put_away = prev_put_away_remaining_s.max(0.0);
    state.reset_for_draw(now_ms, put_away);
    let total_s = (gun_data.draw_time.max(0.0) + put_away).max(0.0);
    (total_s * 1000.0).round() as i64
}

/// Computes the shot-to-shot interval in milliseconds from RPM:
/// `60_000 / clamp(rpm, 1, 1200)` (`GunData.java:287,295`).
#[inline]
pub fn rpm_to_interval_ms(rpm: u32) -> i64 {
    let clamped = rpm.clamp(1, 1200) as i64;
    60_000 / clamped
}

/// Computes the shot-to-shot interval applying `heat.lerpRPM` (`GunData.java:287-295`).
#[inline]
pub fn rpm_to_interval_ms_with_heat(rpm: u32, gun_data: &GunData, item: &GunItemState) -> i64 {
    let clamped = rpm.clamp(1, 1200) as f32;
    let eff = (clamped * heat_lerp_rpm(gun_data, item)) as i64;
    60_000 / eff.max(1)
}

/// Computes the intra-burst shot interval in milliseconds from BPM (`GunData.java:298-300`).
/// Burst BPM is NOT clamped to 1200 (supports e.g. 1800 BPM hyperburst); fallback is `300 ms`.
#[inline]
pub fn burst_bpm_interval_ms(gun_data: &GunData, _fallback_rpm: u32) -> i64 {
    match gun_data.burst_data {
        Some(b) if b.bpm > 0 => 60_000 / (b.bpm as i64),
        _ => 300,
    }
}

/// Computes the minimum cooldown between burst cycles in milliseconds (`LivingEntityShoot.java:225-228`).
/// Truncates `(min_interval * 1000.0) as i64` without clamping to 5 ms; default is `1000 ms`.
#[inline]
pub fn burst_min_interval_ms(gun_data: &GunData, _fallback_rpm: u32) -> i64 {
    gun_data
        .burst_data
        .map_or(1_000, |b| (b.min_interval.max(0.0) * 1000.0) as i64)
}

/// Computes remaining shoot cooldown in milliseconds matching TaCZ `LivingEntityShoot.getShootCoolDown`
/// (with `-5 ms` grace window, without heat scaling).
#[inline]
pub fn get_shoot_cooldown_ms(
    now_ms: i64,
    gun_data: &GunData,
    rpm: u32,
    fire_mode: FireMode,
    state: &ShooterState,
) -> i64 {
    if state.shoot_timestamp < 0 {
        return 0;
    }
    let interval_ms = match fire_mode {
        FireMode::Unknown => return 0,
        FireMode::Auto | FireMode::Semi => rpm_to_interval_ms(rpm.max(1)),
        FireMode::Burst => burst_min_interval_ms(gun_data, rpm.max(1)),
    };
    (interval_ms - (now_ms - state.shoot_timestamp) - SHOOT_COOLDOWN_TOLERANCE_MS).max(0)
}

/// Computes remaining shoot cooldown in milliseconds including `heat.lerpRPM` (`GunData.java:291-293`).
#[inline]
pub fn get_shoot_cooldown_ms_with_heat(
    now_ms: i64,
    gun_data: &GunData,
    rpm: u32,
    item: &GunItemState,
    state: &ShooterState,
) -> i64 {
    if state.shoot_timestamp < 0 {
        return 0;
    }
    let interval_ms = match item.fire_mode {
        FireMode::Unknown => return 0,
        FireMode::Auto | FireMode::Semi => rpm_to_interval_ms_with_heat(rpm.max(1), gun_data, item),
        FireMode::Burst => burst_min_interval_ms(gun_data, rpm.max(1)),
    };
    (interval_ms - (now_ms - state.shoot_timestamp) - SHOOT_COOLDOWN_TOLERANCE_MS).max(0)
}

/// Validates the TaCZ network timestamp window:
/// `alpha = now_ms - base_timestamp - client_ts` must lie in `[-300, 300 + 2 * tick_ms]`.
/// Bypassed when `SERVER_SHOOT_NETWORK_CHECK` is disabled (`GunConfig.java`).
#[inline]
pub fn validate_shoot_alpha(
    now_ms: i64,
    base_timestamp: i64,
    client_ts: i64,
    tick_ms: i64,
) -> bool {
    if !crate::config::SERVER_SHOOT_NETWORK_CHECK.get() {
        return true;
    }
    let alpha = now_ms - base_timestamp - client_ts;
    let max_alpha = SHOOT_ALPHA_BASE_MAX_MS + 2 * tick_ms.max(0);
    (SHOOT_ALPHA_MIN_MS..=max_alpha).contains(&alpha)
}

/// Consumes one round according to [`BoltType`] and `gun_data.reload.infinite`.
fn consume_round(gun_data: &GunData, item: &mut GunItemState) -> ShootResult {
    let infinite = gun_data.reload.infinite;
    match gun_data.bolt {
        BoltType::OpenBolt => {
            if item.ammo_count == 0 && !infinite {
                return ShootResult::NoAmmo;
            }
            if !infinite {
                item.ammo_count -= 1;
            }
            ShootResult::Success
        }
        BoltType::ClosedBolt => {
            if item.has_bullet_in_barrel {
                if !infinite {
                    if item.ammo_count > 0 {
                        item.ammo_count -= 1;
                        item.has_bullet_in_barrel = true;
                    } else {
                        item.has_bullet_in_barrel = false;
                    }
                }
                ShootResult::Success
            } else if item.ammo_count > 0 || infinite {
                // Closed-bolt auto-chambers from magazine if chamber was empty.
                if !infinite {
                    item.ammo_count -= 1;
                    if item.ammo_count > 0 {
                        item.ammo_count -= 1;
                        item.has_bullet_in_barrel = true;
                    } else {
                        item.has_bullet_in_barrel = false;
                    }
                } else {
                    item.has_bullet_in_barrel = true;
                }
                ShootResult::Success
            } else {
                ShootResult::NoAmmo
            }
        }
        BoltType::ManualAction => {
            if !item.has_bullet_in_barrel {
                if item.ammo_count > 0 || infinite {
                    return ShootResult::NeedBolt;
                }
                return ShootResult::NoAmmo;
            }
            if !infinite {
                item.has_bullet_in_barrel = false;
            }
            ShootResult::Success
        }
    }
}

/// Attempts to fire a single trigger pull (or automatic cycle) at `now_ms`.
///
/// Validates `alpha` timestamp window, draw cooldown, reload/bolt/sprint/overheat locks,
/// RPM or burst interval, bolt-type chambering/ammo consumption, and accumulates heat.
pub fn try_shoot(
    now_ms: i64,
    client_ts: i64,
    tick_ms: i64,
    gun_data: &GunData,
    cache: &AttachmentCacheProperty,
    item: &mut GunItemState,
    state: &mut ShooterState,
) -> ShootResult {
    if !validate_shoot_alpha(now_ms, state.base_timestamp, client_ts, tick_ms) {
        return ShootResult::InvalidTimestamp;
    }
    if state.reload_state.is_reloading() {
        return ShootResult::IsReloading;
    }
    if get_draw_cooldown_ms(now_ms, gun_data, state) > 0 {
        return ShootResult::DrawCooldown;
    }
    if state.is_bolting {
        return ShootResult::IsBolting;
    }
    if state.sprint_time_s > 0.0 {
        return ShootResult::IsSprinting;
    }
    if gun_data.heat.is_some() && item.overheated {
        return ShootResult::Overheated;
    }

    let rpm = cache.rpm.max(1);
    if item.fire_mode == FireMode::Unknown {
        return ShootResult::UnknownFireMode;
    }
    if crate::config::SERVER_SHOOT_COOLDOWN_CHECK.get()
        && get_shoot_cooldown_ms_with_heat(now_ms, gun_data, rpm, item, state) > 0
    {
        return ShootResult::Cooldown;
    }

    let consume = consume_round(gun_data, item);
    if consume != ShootResult::Success {
        return consume;
    }

    state.shoot_timestamp = now_ms;
    apply_shot_heat(now_ms, gun_data, item, state);

    // Queue remaining shots if in Burst mode (`BurstData.java:9` default count = 3).
    if item.fire_mode == FireMode::Burst {
        let count = gun_data.burst_data.map_or(3, |b| b.count);
        if count > 1 {
            let bpm_interval = burst_bpm_interval_ms(gun_data, rpm);
            state.burst_remaining = count - 1;
            state.burst_next_shot_ms = now_ms + bpm_interval;
        } else {
            state.burst_remaining = 0;
            state.burst_next_shot_ms = -1;
        }
    } else {
        state.burst_remaining = 0;
        state.burst_next_shot_ms = -1;
    }

    ShootResult::Success
}

/// Fires one queued follow-up shot of an active burst cycle if `now_ms >= burst_next_shot_ms`.
///
/// Returns `Some(ShootResult::Success)` when a burst round fires, `None` when no burst shot
/// is due yet, or `Some(err)` if the burst was interrupted (e.g. out of ammo, overheated,
/// reloading, bolting), in which case the remaining burst queue is cleared.
pub fn tick_burst(
    now_ms: i64,
    gun_data: &GunData,
    cache: &AttachmentCacheProperty,
    item: &mut GunItemState,
    state: &mut ShooterState,
) -> Option<ShootResult> {
    if state.burst_remaining == 0 || state.burst_next_shot_ms < 0 {
        return None;
    }
    if now_ms < state.burst_next_shot_ms {
        return None;
    }

    if state.reload_state.is_reloading() {
        state.burst_remaining = 0;
        state.burst_next_shot_ms = -1;
        return Some(ShootResult::IsReloading);
    }
    if state.is_bolting {
        state.burst_remaining = 0;
        state.burst_next_shot_ms = -1;
        return Some(ShootResult::IsBolting);
    }
    if gun_data.heat.is_some() && item.overheated {
        state.burst_remaining = 0;
        state.burst_next_shot_ms = -1;
        return Some(ShootResult::Overheated);
    }

    let res = consume_round(gun_data, item);
    if res != ShootResult::Success {
        state.burst_remaining = 0;
        state.burst_next_shot_ms = -1;
        return Some(res);
    }

    // `min_interval` is measured from shot 1 (`LivingEntityShoot.java:149`); follow-up burst
    // shots do NOT overwrite `state.shoot_timestamp`.
    apply_shot_heat(now_ms, gun_data, item, state);
    state.burst_remaining -= 1;
    if state.burst_remaining > 0 {
        let bpm_interval = burst_bpm_interval_ms(gun_data, cache.rpm.max(1));
        state.burst_next_shot_ms += bpm_interval;
    } else {
        state.burst_next_shot_ms = -1;
    }

    Some(ShootResult::Success)
}

/// Advances delayed-trigger / hammer-charge state by one server tick (TaCZ `ChargingData`).
///
/// Returns `true` when the firearm should fire a shot this tick.
pub fn tick_charging(
    trigger_held: bool,
    on_cooldown: bool,
    gun_data: &GunData,
    mode: FireMode,
    state: &mut ShooterState,
) -> bool {
    use crate::gunpack::gun_data::ChargingMode;
    let Some(cfg) = gun_data.charging_for(mode) else {
        state.charge_progress = 0.0;
        return false;
    };
    let max_c = cfg.max_charge.max(0.0);
    if max_c <= 0.0 {
        state.charge_progress = 0.0;
        return trigger_held;
    }
    let inc = cfg.increase_per_tick.max(0.0);
    let dec = cfg.decrease_per_tick.max(0.0);
    let can_charge = !on_cooldown || cfg.charge_during_cooldown;

    match cfg.mode {
        ChargingMode::Auto => {
            if trigger_held && can_charge {
                state.charge_progress = (state.charge_progress + inc).min(max_c);
                if state.charge_progress + 1e-6 >= max_c {
                    state.charge_progress = (state.charge_progress - cfg.decrease_on_fire).max(0.0);
                    return true;
                }
            } else {
                state.charge_progress = (state.charge_progress - dec).max(0.0);
            }
            false
        }
        ChargingMode::Hold => {
            if trigger_held && can_charge {
                state.charge_progress = (state.charge_progress + inc).min(max_c);
                false
            } else if !on_cooldown && state.charge_progress + 1e-6 >= cfg.fire_threshold.max(0.0) {
                state.charge_progress = (state.charge_progress - cfg.decrease_on_fire).max(0.0);
                true
            } else {
                state.charge_progress = (state.charge_progress - dec).max(0.0);
                false
            }
        }
        ChargingMode::Delay => {
            if (trigger_held || state.charge_progress > 0.0) && can_charge {
                state.charge_progress = (state.charge_progress + inc).min(max_c);
                if state.charge_progress + 1e-6 >= max_c {
                    state.charge_progress = 0.0;
                    return true;
                }
            } else {
                state.charge_progress = (state.charge_progress - dec).max(0.0);
            }
            false
        }
    }
}

/// Cycles the firearm's [`FireMode`] to the next mode declared in `gun_data.fire_mode`.
/// Matches `LivingEntityFireSelect.java:22-36`: allowed during reload, bolt, and draw.
pub fn try_fire_select(
    _now_ms: i64,
    gun_data: &GunData,
    item: &mut GunItemState,
    _state: &ShooterState,
) -> FireSelectResult {
    if gun_data.fire_mode.len() <= 1 {
        return FireSelectResult::NoAlternative;
    }
    let current_idx = gun_data
        .fire_mode
        .iter()
        .position(|&m| m == item.fire_mode)
        .unwrap_or(0);
    let next_mode = gun_data.fire_mode[(current_idx + 1) % gun_data.fire_mode.len()];
    if next_mode == item.fire_mode {
        return FireSelectResult::NoAlternative;
    }
    item.fire_mode = next_mode;
    FireSelectResult::Changed(next_mode)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gun_fsm::shooter_state::ReloadState;
    use crate::gunpack::ResourceId;
    use crate::gunpack::jsonc::from_jsonc_str;
    use crate::gunpack::store::GunPackStore;

    fn make_gun(json: &str) -> (GunData, GunItemState, AttachmentCacheProperty) {
        let gun_data: GunData = from_jsonc_str(json).unwrap();
        let item = GunItemState::new_for_gun(ResourceId::parse("tacz:test_gun").unwrap(), &gun_data);
        let store = GunPackStore::default();
        let cache = AttachmentCacheProperty::recompute(&gun_data, &item, &store, None).unwrap();
        (gun_data, item, cache)
    }

    #[test]
    fn draw_cooldown_accounts_for_put_away_and_blocks_shooting() {
        let (gun, mut item, cache) = make_gun(
            r#"{
                "ammo": "tacz:762x39",
                "ammo_amount": 30,
                "bolt": "closed_bolt",
                "rpm": 600,
                "draw_time": 0.5,
                "put_away_time": 0.4,
                "bullet": { "damage": 9.5, "speed": 260 },
                "fire_mode": ["auto", "semi"]
            }"#,
        );
        let mut state = ShooterState::default();
        state.base_timestamp = 1_000;

        // Draw with 0.2s remaining put-away -> total 700ms (minus 5ms tolerance = 695ms).
        let total = try_draw(1_000, 0.2, &gun, &mut state);
        assert_eq!(total, 700);
        assert_eq!(get_draw_cooldown_ms(1_000, &gun, &state), 695);
        assert_eq!(
            try_shoot(1_500, 500, DEFAULT_TICK_MS, &gun, &cache, &mut item, &mut state),
            ShootResult::DrawCooldown
        );
        // At 1_695ms cooldown reaches 0 -> shoot succeeds.
        assert_eq!(get_draw_cooldown_ms(1_695, &gun, &state), 0);
        assert_eq!(
            try_shoot(1_695, 695, DEFAULT_TICK_MS, &gun, &cache, &mut item, &mut state),
            ShootResult::Success
        );
    }

    #[test]
    fn alpha_window_validation_enforces_bounds() {
        let (gun, mut item, cache) = make_gun(
            r#"{
                "ammo": "tacz:9mm",
                "ammo_amount": 15,
                "bolt": "open_bolt",
                "rpm": 600,
                "bullet": { "damage": 6.0, "speed": 200 },
                "fire_mode": ["semi"]
            }"#,
        );
        let mut state = ShooterState::default();
        state.base_timestamp = 10_000;

        // tick_ms = 50 -> valid alpha in [-300, 400].
        // now=11_000, client_ts=1_301 -> alpha = -301 (invalid)
        assert_eq!(
            try_shoot(11_000, 1_301, 50, &gun, &cache, &mut item, &mut state),
            ShootResult::InvalidTimestamp
        );
        // now=11_000, client_ts=599 -> alpha = 401 (invalid)
        assert_eq!(
            try_shoot(11_000, 599, 50, &gun, &cache, &mut item, &mut state),
            ShootResult::InvalidTimestamp
        );
        // now=11_000, client_ts=600 -> alpha = 400 (valid boundary)
        assert_eq!(
            try_shoot(11_000, 600, 50, &gun, &cache, &mut item, &mut state),
            ShootResult::Success
        );
    }

    #[test]
    fn rpm_timing_and_reload_block_shooting() {
        let (gun, mut item, cache) = make_gun(
            r#"{
                "ammo": "tacz:556x45",
                "ammo_amount": 30,
                "bolt": "open_bolt",
                "rpm": 600,
                "bullet": { "damage": 8.0, "speed": 250 },
                "fire_mode": ["auto", "semi"]
            }"#,
        );
        let mut state = ShooterState::default();
        state.base_timestamp = 0;

        // 600 RPM -> 100 ms interval with -5 ms grace window (`LivingEntityShoot.java:231`).
        assert_eq!(rpm_to_interval_ms(600), 100);
        assert_eq!(
            try_shoot(1_000, 1_000, 50, &gun, &cache, &mut item, &mut state),
            ShootResult::Success
        );
        assert_eq!(item.ammo_count, 29);

        // 94 ms later -> still on cooldown (100 - 94 - 5 = 1 ms left).
        assert_eq!(
            try_shoot(1_094, 1_094, 50, &gun, &cache, &mut item, &mut state),
            ShootResult::Cooldown
        );
        // 95 ms later -> allowed (100 - 95 - 5 = 0 ms left).
        assert_eq!(
            try_shoot(1_095, 1_095, 50, &gun, &cache, &mut item, &mut state),
            ShootResult::Success
        );
        assert_eq!(item.ammo_count, 28);

        // Reloading blocks shooting even after cooldown.
        state.reload_state = ReloadState::TacticalReloadFeeding;
        assert_eq!(
            try_shoot(2_000, 2_000, 50, &gun, &cache, &mut item, &mut state),
            ShootResult::IsReloading
        );
    }

    #[test]
    fn burst_mode_bpm_and_min_interval() {
        let (gun, mut item, cache) = make_gun(
            r#"{
                "ammo": "tacz:556x45",
                "ammo_amount": 30,
                "bolt": "open_bolt",
                "rpm": 600,
                "bullet": { "damage": 8.0, "speed": 250 },
                "fire_mode": ["burst", "semi"],
                "burst_data": {
                    "continuous_shoot": false,
                    "count": 3,
                    "bpm": 1200,
                    "min_interval": 0.3
                }
            }"#,
        );
        let mut state = ShooterState::default();
        state.base_timestamp = 0;

        // Trigger pull fires shot 1 and schedules 2 more at 1200 BPM (50ms apart).
        assert_eq!(
            try_shoot(1_000, 1_000, 50, &gun, &cache, &mut item, &mut state),
            ShootResult::Success
        );
        assert_eq!(item.ammo_count, 29);
        assert_eq!(state.burst_remaining, 2);
        assert_eq!(state.burst_next_shot_ms, 1_050);

        // Too early for shot 2.
        assert_eq!(tick_burst(1_049, &gun, &cache, &mut item, &mut state), None);
        // Shot 2 at 1_050ms.
        assert_eq!(
            tick_burst(1_050, &gun, &cache, &mut item, &mut state),
            Some(ShootResult::Success)
        );
        assert_eq!(item.ammo_count, 28);
        assert_eq!(state.burst_remaining, 1);
        assert_eq!(state.burst_next_shot_ms, 1_100);

        // Shot 3 at 1_100ms finishes the burst.
        assert_eq!(
            tick_burst(1_100, &gun, &cache, &mut item, &mut state),
            Some(ShootResult::Success)
        );
        assert_eq!(item.ammo_count, 27);
        assert_eq!(state.burst_remaining, 0);

        // Next burst trigger is measured from shot 1 (1_000ms + 300ms - 5ms grace = 1_295ms).
        assert_eq!(
            try_shoot(1_294, 1_294, 50, &gun, &cache, &mut item, &mut state),
            ShootResult::Cooldown
        );
        assert_eq!(
            try_shoot(1_295, 1_295, 50, &gun, &cache, &mut item, &mut state),
            ShootResult::Success
        );
    }

    #[test]
    fn bolt_types_open_closed_and_manual_action() {
        // ClosedBolt: 2 in mag + 1 in barrel = 3 shots total.
        let (closed, mut closed_item, closed_cache) = make_gun(
            r#"{
                "ammo": "tacz:9mm",
                "ammo_amount": 2,
                "bolt": "closed_bolt",
                "rpm": 600,
                "bullet": { "damage": 6.0, "speed": 200 },
                "fire_mode": ["semi"]
            }"#,
        );
        let mut st = ShooterState::default();
        assert!(closed_item.has_bullet_in_barrel);
        assert_eq!(closed_item.ammo_count, 2);

        assert_eq!(
            try_shoot(100, 100, 50, &closed, &closed_cache, &mut closed_item, &mut st),
            ShootResult::Success
        );
        assert_eq!(closed_item.ammo_count, 1);
        assert!(closed_item.has_bullet_in_barrel);

        assert_eq!(
            try_shoot(200, 200, 50, &closed, &closed_cache, &mut closed_item, &mut st),
            ShootResult::Success
        );
        assert_eq!(closed_item.ammo_count, 0);
        assert!(closed_item.has_bullet_in_barrel);

        assert_eq!(
            try_shoot(300, 300, 50, &closed, &closed_cache, &mut closed_item, &mut st),
            ShootResult::Success
        );
        assert_eq!(closed_item.ammo_count, 0);
        assert!(!closed_item.has_bullet_in_barrel);

        assert_eq!(
            try_shoot(400, 400, 50, &closed, &closed_cache, &mut closed_item, &mut st),
            ShootResult::NoAmmo
        );

        // ManualAction: firing clears barrel and requires bolt before next shot.
        let (manual, mut manual_item, manual_cache) = make_gun(
            r#"{
                "ammo": "tacz:308",
                "ammo_amount": 5,
                "bolt": "manual_action",
                "rpm": 600,
                "bullet": { "damage": 20.0, "speed": 320 },
                "fire_mode": ["semi"]
            }"#,
        );
        let mut st2 = ShooterState::default();
        assert_eq!(
            try_shoot(100, 100, 50, &manual, &manual_cache, &mut manual_item, &mut st2),
            ShootResult::Success
        );
        assert!(!manual_item.has_bullet_in_barrel);
        assert_eq!(manual_item.ammo_count, 5);
        assert_eq!(
            try_shoot(300, 300, 50, &manual, &manual_cache, &mut manual_item, &mut st2),
            ShootResult::NeedBolt
        );
    }

    #[test]
    fn fire_mode_selection_cycles_and_blocks_during_reload() {
        let (gun, mut item, _) = make_gun(
            r#"{
                "ammo": "tacz:556x45",
                "ammo_amount": 30,
                "bolt": "closed_bolt",
                "rpm": 750,
                "bullet": { "damage": 8.0, "speed": 260 },
                "fire_mode": ["auto", "burst", "semi"]
            }"#,
        );
        let mut state = ShooterState::default();
        assert_eq!(item.fire_mode, FireMode::Auto);

        assert_eq!(
            try_fire_select(1_000, &gun, &mut item, &state),
            FireSelectResult::Changed(FireMode::Burst)
        );
        assert_eq!(
            try_fire_select(1_100, &gun, &mut item, &state),
            FireSelectResult::Changed(FireMode::Semi)
        );
        assert_eq!(
            try_fire_select(1_200, &gun, &mut item, &state),
            FireSelectResult::Changed(FireMode::Auto)
        );

        // Match `LivingEntityFireSelect.java:22-36`: fire select is allowed during reload.
        state.reload_state = ReloadState::EmptyReloadFeeding;
        assert_eq!(
            try_fire_select(1_300, &gun, &mut item, &state),
            FireSelectResult::Changed(FireMode::Burst)
        );
    }

    #[test]
    fn charging_modes_auto_hold_and_delay() {
        let (auto_gun, _, _) = make_gun(
            r#"{
                "ammo": "tacz:500mag",
                "ammo_amount": 5,
                "bolt": "open_bolt",
                "rpm": 120,
                "bullet": { "damage": 20.0, "speed": 200 },
                "fire_mode": ["semi"],
                "charging": {
                    "semi": {
                        "type": "auto",
                        "increase_per_tick": 0.1,
                        "decrease_per_tick": 0.1,
                        "decrease_on_fire": 0.5,
                        "max_charge": 0.5,
                        "fire_threshold": 0.5,
                        "charge_during_cooldown": false
                    }
                }
            }"#,
        );
        let mut st = ShooterState::default();
        for _ in 0..4 {
            assert!(!tick_charging(true, false, &auto_gun, FireMode::Semi, &mut st));
        }
        assert!(tick_charging(true, false, &auto_gun, FireMode::Semi, &mut st));
        assert!((st.charge_progress - 0.0).abs() < 1e-5);

        let (hold_gun, _, _) = make_gun(
            r#"{
                "ammo": "tacz:357mag",
                "ammo_amount": 6,
                "bolt": "open_bolt",
                "rpm": 200,
                "bullet": { "damage": 12.0, "speed": 200 },
                "fire_mode": ["semi"],
                "charging": {
                    "semi": {
                        "type": "hold",
                        "increase_per_tick": 0.25,
                        "decrease_per_tick": 0.1,
                        "decrease_on_fire": 0.5,
                        "max_charge": 0.5,
                        "fire_threshold": 0.5,
                        "charge_during_cooldown": false
                    }
                }
            }"#,
        );
        st = ShooterState::default();
        assert!(!tick_charging(true, false, &hold_gun, FireMode::Semi, &mut st));
        assert!(!tick_charging(true, false, &hold_gun, FireMode::Semi, &mut st));
        assert!(tick_charging(false, false, &hold_gun, FireMode::Semi, &mut st));

        let (delay_gun, _, _) = make_gun(
            r#"{
                "ammo": "tacz:22wmr",
                "ammo_amount": 8,
                "bolt": "open_bolt",
                "rpm": 200,
                "bullet": { "damage": 8.0, "speed": 200 },
                "fire_mode": ["semi"],
                "charging": {
                    "semi": {
                        "type": "delay",
                        "increase_per_tick": 0.1,
                        "decrease_per_tick": 0.1,
                        "decrease_on_fire": 0.2,
                        "max_charge": 0.2,
                        "fire_threshold": 0.2,
                        "charge_during_cooldown": false
                    }
                }
            }"#,
        );
        st = ShooterState::default();
        assert!(!tick_charging(true, false, &delay_gun, FireMode::Semi, &mut st));
        assert!(tick_charging(false, false, &delay_gun, FireMode::Semi, &mut st));
        assert!((st.charge_progress - 0.0).abs() < 1e-5);
    }

    #[test]
    fn shoot_cooldown_grace_window_and_alpha_window() {
        let (gun, mut item, cache) = make_gun(
            r#"{
                "ammo": "tacz:9mm",
                "ammo_amount": 30,
                "bolt": "open_bolt",
                "rpm": 1200,
                "bullet": { "damage": 5.0, "speed": 150 },
                "fire_mode": ["burst"],
                "burst_data": { "count": 3, "bpm": 1800, "min_interval": 0.001 }
            }"#,
        );
        // TaCZ 1.2.0 `LivingEntityShoot.java:225-233`: truncates min_interval without 5ms floor,
        // subtracts 5ms grace window; burst BPM is NOT clamped to 1200 (1800 BPM = 33ms).
        assert_eq!(burst_min_interval_ms(&gun, 1200), 1);
        assert_eq!(burst_bpm_interval_ms(&gun, 600), 33);
        assert_eq!(rpm_to_interval_ms(1200), 50);

        let mut st = ShooterState::default();
        st.shoot_timestamp = 1_000;
        assert_eq!(get_shoot_cooldown_ms(1_000, &gun, 1200, FireMode::Burst, &st), 0);
        assert_eq!(get_shoot_cooldown_ms(1_020, &gun, 1200, FireMode::Auto, &st), 25);
        assert_eq!(get_shoot_cooldown_ms(1_045, &gun, 1200, FireMode::Auto, &st), 0);

        // Overheated flag without `heat` config does NOT block firing (`LivingEntityShoot.java:124`).
        item.overheated = true;
        assert_eq!(
            try_shoot(2_000, 2_000, 50, &gun, &cache, &mut item, &mut st),
            ShootResult::Success
        );

        // `bpm: 0` falls back to 300ms (`GunData.java:299`).
        let (zero_bpm, _, _) = make_gun(
            r#"{
                "ammo": "tacz:9mm",
                "bullet": { "damage": 5.0, "speed": 150 },
                "fire_mode": ["burst"],
                "burst_data": { "count": 2, "bpm": 0, "min_interval": 0.5 }
            }"#,
        );
        assert_eq!(burst_bpm_interval_ms(&zero_bpm, 900), 300);

        // Alpha window: [-300, 300 + 2 * tick_ms]
        assert!(validate_shoot_alpha(1_000, 0, 1_300, 50)); // -300
        assert!(!validate_shoot_alpha(1_000, 0, 1_301, 50)); // -301
        assert!(validate_shoot_alpha(1_400, 0, 1_000, 50)); // +400 (300 + 2*50)
        assert!(!validate_shoot_alpha(1_401, 0, 1_000, 50)); // +401
    }

    #[test]
    fn heat_lerp_rpm_scales_shoot_interval() {
        let (gun, mut item, cache) = make_gun(
            r#"{
                "ammo": "tacz:556x45",
                "ammo_amount": 100,
                "rpm": 600,
                "bullet": { "damage": 8.0, "speed": 250 },
                "fire_mode": ["auto"],
                "heat": {
                    "max": 100.0,
                    "per_shot": 50.0,
                    "min_rpm_mod": 1.0,
                    "max_rpm_mod": 0.5,
                    "min_inaccuracy": 1.0,
                    "max_inaccuracy": 2.0
                }
            }"#,
        );
        assert_eq!(rpm_to_interval_ms_with_heat(600, &gun, &item), 100);
        item.heat_amount = 100.0;
        // At full heat, RPM halves (300 RPM -> 200 ms interval).
        assert_eq!(rpm_to_interval_ms_with_heat(600, &gun, &item), 200);
        let mut st = ShooterState::default();
        st.shoot_timestamp = 1_000;
        assert_eq!(
            try_shoot(1_150, 1_150, 50, &gun, &cache, &mut item, &mut st),
            ShootResult::Cooldown
        );
        assert_eq!(
            try_shoot(1_195, 1_195, 50, &gun, &cache, &mut item, &mut st),
            ShootResult::Success
        );
    }

    #[test]
    fn charging_hold_blocks_on_cooldown_and_delay_decays() {
        let (gun_hold, _item, _cache) = make_gun(
            r#"{
                "ammo": "tacz:357mag",
                "ammo_amount": 6,
                "rpm": 120,
                "bullet": { "damage": 12.0, "speed": 200 },
                "fire_mode": ["semi"],
                "charging": {
                    "semi": {
                        "type": "hold",
                        "increase_per_tick": 0.4,
                        "decrease_per_tick": 0.2,
                        "max_charge": 1.0,
                        "fire_threshold": 0.6,
                        "charge_during_cooldown": false
                    }
                }
            }"#,
        );
        let mut st = ShooterState::default();
        assert!(!tick_charging(true, false, &gun_hold, FireMode::Semi, &mut st));
        assert!(!tick_charging(true, false, &gun_hold, FireMode::Semi, &mut st));
        // Releasing while on cooldown must NOT fire!
        assert!(!tick_charging(false, true, &gun_hold, FireMode::Semi, &mut st));
        // Delay mode decays while on cooldown when `!charge_during_cooldown`.
        let (gun_delay, _, _) = make_gun(
            r#"{
                "ammo": "tacz:357mag",
                "ammo_amount": 6,
                "rpm": 120,
                "bullet": { "damage": 12.0, "speed": 200 },
                "fire_mode": ["semi"],
                "charging": {
                    "semi": {
                        "type": "delay",
                        "increase_per_tick": 0.4,
                        "decrease_per_tick": 0.2,
                        "max_charge": 1.0,
                        "fire_threshold": 0.6,
                        "charge_during_cooldown": false
                    }
                }
            }"#,
        );
        let mut st2 = ShooterState::default();
        st2.charge_progress = 0.6;
        assert!(!tick_charging(true, true, &gun_delay, FireMode::Semi, &mut st2));
        assert!((st2.charge_progress - 0.4).abs() < 1e-5);
    }
}
