//! Firearm reload (`Empty`/`Tactical`, `Feeding -> Finishing -> NotReloading`)
//! and manual bolt cycling (`Bolt`) state transitions.

use crate::gun_fsm::item_state::GunItemState;
use crate::gun_fsm::shoot::{get_draw_cooldown_ms, get_shoot_cooldown_ms_with_heat};
use crate::gun_fsm::shooter_state::{ReloadState, ShooterState};
use crate::gunpack::gun_data::{BoltType, GunData, ReloadType};
use crate::gunpack::item_data::AttachmentType;
use crate::gunpack::store::GunPackStore;

/// Default manual bolt feed time (seconds) when not overridden by gun script parameters.
pub const DEFAULT_BOLT_FEED_TIME_S: f32 = 0.45;
/// Default total manual bolt action time (seconds) when not overridden by gun script parameters.
pub const DEFAULT_BOLT_ACTION_TIME_S: f32 = 0.85;

/// Resolves `(bolt_feed_time_s, bolt_action_time_s)` from `GunData` matching
/// `ModernKineticGunItem.java:374-376` (`bolt_feed_time == -1.0` falls back to `bolt_action_time`).
#[inline]
pub fn resolved_bolt_times(gun_data: &GunData) -> (f32, f32) {
    let action_s = gun_data.bolt_action_time.max(0.0);
    let feed_s = if gun_data.bolt_feed_time == -1.0 {
        action_s
    } else {
        gun_data.bolt_feed_time.max(0.0)
    };
    (feed_s, action_s)
}

/// Outcome of attempting to start a reload (`try_reload`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReloadStartResult {
    /// Started an empty reload (`EmptyReloadFeeding`).
    StartedEmpty,
    /// Started a tactical reload (`TacticalReloadFeeding`).
    StartedTactical,
    /// Already reloading.
    AlreadyReloading,
    /// Blocked by draw cooldown or active bolt action.
    Blocked,
    /// Magazine (and chamber for closed-bolt/manual-action) is already full.
    AlreadyFull,
    /// No reserve ammo available in shooter inventory.
    NoReserveAmmo,
}

/// Event produced by [`tick_reload`] on phase transitions.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReloadTickEvent {
    /// No phase transition occurred this tick.
    None,
    /// Transitioned `Feeding -> Finishing`; caller should deduct `consumed_ammo` from inventory.
    Fed { consumed_ammo: u32, is_empty: bool },
    /// Transitioned `Finishing -> NotReloading`; reload is complete.
    Finished { is_empty: bool },
}

/// Outcome of attempting to cycle the bolt (`try_bolt`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BoltStartResult {
    /// Bolt action started (`state.is_bolting = true`).
    Started,
    /// Already cycling bolt.
    AlreadyBolting,
    /// Blocked by reload or draw cooldown.
    Blocked,
    /// Not applicable (open bolt, chamber already loaded, or magazine empty).
    NotNeeded,
}

/// Event produced by [`tick_bolt`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BoltTickEvent {
    None,
    /// Round moved from magazine into barrel at `bolt_feed_time`.
    Chambered,
    /// Bolt cycling finished (`state.is_bolting = false`).
    Finished,
}

/// Resolves the effective magazine capacity accounting for an installed extended magazine.
pub fn effective_max_ammo(
    gun_data: &GunData,
    item: &GunItemState,
    store: Option<&GunPackStore>,
) -> u32 {
    if let Some(ext_amounts) = &gun_data.extended_mag_ammo_amount
        && let Some(ext_stack) = item.attachment(AttachmentType::ExtendedMag)
    {
        let level = store
            .and_then(|s| {
                s.attachments_index
                    .get(&ext_stack.attachment_id)
                    .and_then(|idx| s.attachments_data.get(&idx.data))
                    .or_else(|| s.attachments_data.get(&ext_stack.attachment_id))
            })
            .map_or(0, |data| data.extended_mag_level);
        if level > 0
            && let Some(&cap) = ext_amounts.get((level - 1) as usize)
        {
            return cap;
        }
    }
    gun_data.ammo_amount
}

/// Returns whether the firearm magazine is already at full capacity (`AbstractGunItem.java:108-115`).
pub fn is_magazine_full(_gun_data: &GunData, item: &GunItemState, max_ammo: u32) -> bool {
    item.ammo_count >= max_ammo
}

/// Starts a tactical or empty reload if allowed.
pub fn try_reload(
    now_ms: i64,
    available_reserve_ammo: u32,
    max_ammo: u32,
    rpm: u32,
    gun_data: &GunData,
    item: &GunItemState,
    state: &mut ShooterState,
) -> ReloadStartResult {
    if state.reload_state.is_reloading() {
        return ReloadStartResult::AlreadyReloading;
    }
    if state.is_bolting
        || get_draw_cooldown_ms(now_ms, gun_data, state) > 0
        || get_shoot_cooldown_ms_with_heat(now_ms, gun_data, rpm.max(1), item, state) > 0
    {
        return ReloadStartResult::Blocked;
    }
    if is_magazine_full(gun_data, item, max_ammo) {
        return ReloadStartResult::AlreadyFull;
    }
    let reserve = if item.uses_dummy_ammo() {
        item.dummy_ammo
    } else {
        available_reserve_ammo
    };
    if !gun_data.reload.infinite && reserve == 0 {
        return ReloadStartResult::NoReserveAmmo;
    }

    let is_empty = match gun_data.bolt {
        BoltType::OpenBolt => item.ammo_count == 0,
        BoltType::ClosedBolt | BoltType::ManualAction => {
            item.ammo_count == 0 && !item.has_bullet_in_barrel
        }
    };

    state.reload_timestamp = now_ms;
    state.reload_state = if is_empty {
        ReloadState::EmptyReloadFeeding
    } else {
        ReloadState::TacticalReloadFeeding
    };
    // Match `LivingEntityReload.java:65-67`: call `aim(false)` (smooth exit, no progress snap).
    if gun_data.force_aim_exit_on_reload {
        state.is_aiming = false;
    }
    state.burst_remaining = 0;
    state.burst_next_shot_ms = -1;

    if is_empty {
        ReloadStartResult::StartedEmpty
    } else {
        ReloadStartResult::StartedTactical
    }
}

/// Cancels an in-progress reload **feeding** phase, returning `true` if a reload was cancelled.
/// Finishing phases (`EmptyReloadFinishing` / `TacticalReloadFinishing`) have already fed ammo
/// and must finish cleanly (`P1-H8`).
pub fn cancel_reload(state: &mut ShooterState) -> bool {
    if !state.reload_state.is_feeding() {
        return false;
    }
    state.reload_state = ReloadState::NotReloading;
    state.reload_timestamp = -1;
    true
}

/// Advances the reload state machine (`Feeding -> Finishing -> NotReloading`).
pub fn tick_reload(
    now_ms: i64,
    available_reserve_ammo: u32,
    max_ammo: u32,
    gun_data: &GunData,
    item: &mut GunItemState,
    state: &mut ShooterState,
) -> ReloadTickEvent {
    if !state.reload_state.is_reloading() {
        return ReloadTickEvent::None;
    }

    let is_empty = state.reload_state.is_empty_reload();
    let elapsed_ms = (now_ms - state.reload_timestamp).max(0);

    let feed_s = gun_data.reload.feed.map_or(0.0, |t| {
        if is_empty { t.empty } else { t.tactical }
    });
    let cooldown_s = gun_data.reload.cooldown.map_or(feed_s, |t| {
        if is_empty { t.empty } else { t.tactical }
    });

    let feed_ms = (feed_s.max(0.0) * 1000.0) as i64;
    let cooldown_ms = (cooldown_s.max(feed_s).max(0.0) * 1000.0) as i64;

    if state.reload_state.is_feeding() {
        if elapsed_ms < feed_ms {
            return ReloadTickEvent::None;
        }

        let infinite = gun_data.reload.infinite;
        let reserve = if item.uses_dummy_ammo() {
            item.dummy_ammo
        } else {
            available_reserve_ammo
        };
        let needed = max_ammo.saturating_sub(item.ammo_count);
        // Match `ModernKineticGunItem.java:453-469`: FUEL consumes 1 item to top off the tank.
        let (taken, consumed_ammo) = match gun_data.reload.reload_type {
            ReloadType::Fuel => {
                if infinite {
                    (needed, 0)
                } else if reserve >= 1 {
                    (needed, 1)
                } else {
                    (0, 0)
                }
            }
            ReloadType::Magazine => {
                let t = if infinite {
                    needed
                } else {
                    needed.min(reserve)
                };
                (t, if infinite { 0 } else { t })
            }
            ReloadType::Inventory => (0, 0),
        };

        match gun_data.bolt {
            BoltType::OpenBolt => {
                item.ammo_count = item.ammo_count.saturating_add(taken);
            }
            BoltType::ClosedBolt | BoltType::ManualAction => {
                if !item.has_bullet_in_barrel {
                    // Empty chamber: chamber 1 round from total loaded rounds (max_ammo total).
                    let total = item.ammo_count.saturating_add(taken);
                    if total > 0 {
                        item.has_bullet_in_barrel = true;
                        item.ammo_count = total - 1;
                    }
                } else {
                    // Tactical reload: keep chambered round and top off magazine (max_ammo + 1).
                    item.ammo_count = item.ammo_count.saturating_add(taken);
                }
            }
        }

        if elapsed_ms >= cooldown_ms {
            state.reload_state = ReloadState::NotReloading;
            state.reload_timestamp = -1;
        } else {
            state.reload_state = if is_empty {
                ReloadState::EmptyReloadFinishing
            } else {
                ReloadState::TacticalReloadFinishing
            };
        }

        return ReloadTickEvent::Fed {
            consumed_ammo,
            is_empty,
        };
    }

    if state.reload_state.is_finishing() && elapsed_ms >= cooldown_ms {
        state.reload_state = ReloadState::NotReloading;
        state.reload_timestamp = -1;
        return ReloadTickEvent::Finished { is_empty };
    }

    ReloadTickEvent::None
}

/// Starts manual bolt cycling (`ManualAction`) when chamber is empty and magazine/reserve has ammo.
pub fn try_bolt(
    now_ms: i64,
    rpm: u32,
    available_reserve_ammo: u32,
    gun_data: &GunData,
    item: &GunItemState,
    state: &mut ShooterState,
) -> BoltStartResult {
    if state.is_bolting {
        return BoltStartResult::AlreadyBolting;
    }
    if state.reload_state.is_reloading()
        || get_draw_cooldown_ms(now_ms, gun_data, state) > 0
        || get_shoot_cooldown_ms_with_heat(now_ms, gun_data, rpm.max(1), item, state) > 0
    {
        return BoltStartResult::Blocked;
    }
    let uses_inv = gun_data.reload.fed_from_inventory();
    let reserve = if item.uses_dummy_ammo() {
        item.dummy_ammo
    } else {
        available_reserve_ammo
    };
    let no_ammo = if uses_inv {
        reserve == 0 && !gun_data.reload.infinite
    } else {
        item.ammo_count < 1 && !gun_data.reload.infinite
    };
    if gun_data.bolt != BoltType::ManualAction || item.has_bullet_in_barrel || no_ammo {
        return BoltStartResult::NotNeeded;
    }

    state.is_bolting = true;
    state.bolt_timestamp = now_ms;
    // Match `LivingEntityBolt.java:48-50`: call `aim(false)` (smooth exit, no progress snap).
    if gun_data.force_aim_exit_on_bolt {
        state.is_aiming = false;
    }
    BoltStartResult::Started
}

/// Advances manual bolt cycling: chambers 1 round at `bolt_feed_time_s` (`-1.0` = `bolt_action_time_s`)
/// and finishes at `bolt_action_time_s` (`ModernKineticGunItem.java:372-392`).
pub fn tick_bolt(
    now_ms: i64,
    bolt_feed_time_s: f32,
    bolt_action_time_s: f32,
    gun_data: &GunData,
    item: &mut GunItemState,
    state: &mut ShooterState,
) -> BoltTickEvent {
    if !state.is_bolting {
        return BoltTickEvent::None;
    }

    let elapsed_ms = (now_ms - state.bolt_timestamp).max(0);
    let action_ms = (bolt_action_time_s.max(0.0) * 1000.0) as i64;
    let feed_ms = if bolt_feed_time_s == -1.0 {
        action_ms
    } else {
        (bolt_feed_time_s.max(0.0) * 1000.0) as i64
    };

    if !item.has_bullet_in_barrel && elapsed_ms >= feed_ms {
        if gun_data.reload.infinite {
            item.has_bullet_in_barrel = true;
        } else if item.ammo_count > 0 {
            item.ammo_count -= 1;
            item.has_bullet_in_barrel = true;
        }
        if elapsed_ms < action_ms {
            return BoltTickEvent::Chambered;
        }
    }

    if elapsed_ms >= action_ms {
        state.is_bolting = false;
        state.bolt_timestamp = -1;
        return BoltTickEvent::Finished;
    }

    BoltTickEvent::None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gunpack::ResourceId;
    use crate::gunpack::jsonc::from_jsonc_str;

    fn ak47_data() -> GunData {
        from_jsonc_str(
            r#"{
                "ammo": "tacz:762x39",
                "ammo_amount": 30,
                "bolt": "closed_bolt",
                "rpm": 600,
                "bullet": { "damage": 9.5, "speed": 260 },
                "reload": {
                    "type": "magazine",
                    "feed": { "empty": 2.0, "tactical": 1.2 },
                    "cooldown": { "empty": 2.6, "tactical": 1.8 }
                },
                "fire_mode": ["auto", "semi"]
            }"#,
        )
        .unwrap()
    }

    #[test]
    fn tactical_vs_empty_reload_transitions_and_ammo_counts() {
        let gun = ak47_data();

        // --- Tactical reload (1 in barrel + 10 in mag) -> tops up to 30 in mag + 1 in barrel ---
        let mut item = GunItemState::new_for_gun(ResourceId::parse("tacz:ak47").unwrap(), &gun);
        item.ammo_count = 10;
        item.has_bullet_in_barrel = true;
        let mut state = ShooterState::default();

        assert_eq!(
            try_reload(1_000, 60, 30, gun.rpm, &gun, &item, &mut state),
            ReloadStartResult::StartedTactical
        );
        assert_eq!(state.reload_state, ReloadState::TacticalReloadFeeding);

        // Before tactical feed (1200ms) -> no change.
        assert_eq!(
            tick_reload(2_100, 60, 30, &gun, &mut item, &mut state),
            ReloadTickEvent::None
        );
        assert_eq!(item.ammo_count, 10);

        // At 1200ms -> Feeding -> Finishing, consumes 20 rounds.
        assert_eq!(
            tick_reload(2_200, 60, 30, &gun, &mut item, &mut state),
            ReloadTickEvent::Fed {
                consumed_ammo: 20,
                is_empty: false,
            }
        );
        assert_eq!(state.reload_state, ReloadState::TacticalReloadFinishing);
        assert_eq!(item.ammo_count, 30);
        assert!(item.has_bullet_in_barrel);

        // At 1800ms -> Finishing -> NotReloading.
        assert_eq!(
            tick_reload(2_800, 40, 30, &gun, &mut item, &mut state),
            ReloadTickEvent::Finished { is_empty: false }
        );
        assert_eq!(state.reload_state, ReloadState::NotReloading);

        // --- Empty reload (0 in mag, 0 in barrel) -> uses empty timings (2000ms / 2600ms) ---
        item.ammo_count = 0;
        item.has_bullet_in_barrel = false;
        assert_eq!(
            try_reload(5_000, 60, 30, gun.rpm, &gun, &item, &mut state),
            ReloadStartResult::StartedEmpty
        );
        assert_eq!(state.reload_state, ReloadState::EmptyReloadFeeding);

        // Still feeding at tactical time (5000 + 1500 = 6500).
        assert_eq!(
            tick_reload(6_500, 60, 30, &gun, &mut item, &mut state),
            ReloadTickEvent::None
        );

        // At empty feed time (5000 + 2000 = 7000) -> chambers 1 + puts 29 in mag = 30 total.
        assert_eq!(
            tick_reload(7_000, 60, 30, &gun, &mut item, &mut state),
            ReloadTickEvent::Fed {
                consumed_ammo: 30,
                is_empty: true,
            }
        );
        assert_eq!(state.reload_state, ReloadState::EmptyReloadFinishing);
        assert_eq!(item.ammo_count, 29);
        assert!(item.has_bullet_in_barrel);

        // At empty cooldown time (5000 + 2600 = 7600) -> finishes.
        assert_eq!(
            tick_reload(7_600, 30, 30, &gun, &mut item, &mut state),
            ReloadTickEvent::Finished { is_empty: true }
        );
        assert_eq!(state.reload_state, ReloadState::NotReloading);
    }

    #[test]
    fn manual_action_bolt_chambers_at_feed_time_and_finishes() {
        let gun: GunData = from_jsonc_str(
            r#"{
                "ammo": "tacz:308",
                "ammo_amount": 5,
                "bolt": "manual_action",
                "rpm": 600,
                "bullet": { "damage": 20.0, "speed": 320 },
                "fire_mode": ["semi"]
            }"#,
        )
        .unwrap();
        let mut item = GunItemState::new_for_gun(ResourceId::parse("tacz:m700").unwrap(), &gun);
        item.has_bullet_in_barrel = false; // just fired
        let mut state = ShooterState::default();
        state.is_aiming = true;

        assert_eq!(
            try_bolt(1_000, gun.rpm, 0, &gun, &item, &mut state),
            BoltStartResult::Started
        );
        assert!(state.is_bolting);
        // Default `force_aim_exit_on_bolt = false` keeps the shooter scoped (`LivingEntityBolt.java:48`).
        assert!(state.is_aiming);

        let mut forced_gun = gun.clone();
        forced_gun.force_aim_exit_on_bolt = true;
        let mut forced_state = ShooterState::default();
        forced_state.is_aiming = true;
        assert_eq!(
            try_bolt(1_000, forced_gun.rpm, 0, &forced_gun, &item, &mut forced_state),
            BoltStartResult::Started
        );
        assert!(!forced_state.is_aiming);

        // Before feed (400ms < 450ms) -> not yet chambered.
        assert_eq!(
            tick_bolt(1_400, 0.45, 0.85, &gun, &mut item, &mut state),
            BoltTickEvent::None
        );
        assert!(!item.has_bullet_in_barrel);
        assert_eq!(item.ammo_count, 5);

        // At feed (450ms) -> chambers 1 round from magazine.
        assert_eq!(
            tick_bolt(1_450, 0.45, 0.85, &gun, &mut item, &mut state),
            BoltTickEvent::Chambered
        );
        assert!(item.has_bullet_in_barrel);
        assert_eq!(item.ammo_count, 4);
        assert!(state.is_bolting);

        // At action finish (850ms) -> bolt cycle complete.
        assert_eq!(
            tick_bolt(1_850, 0.45, 0.85, &gun, &mut item, &mut state),
            BoltTickEvent::Finished
        );
        assert!(!state.is_bolting);
    }

    #[test]
    fn reload_blocked_during_shoot_cooldown() {
        let gun: GunData = from_jsonc_str(
            r#"{
                "ammo": "tacz:556x45",
                "ammo_amount": 30,
                "bolt": "closed_bolt",
                "rpm": 600,
                "bullet": { "damage": 8.0, "speed": 200 },
                "reload": {
                    "feed": { "empty": 1.2, "tactical": 0.9 },
                    "cooldown": { "empty": 1.5, "tactical": 1.2 }
                }
            }"#,
        )
        .unwrap();
        let mut item = GunItemState::new_for_gun(ResourceId::parse("tacz:m4a1").unwrap(), &gun);
        item.ammo_count = 10;
        item.has_bullet_in_barrel = true;

        let mut state = ShooterState::default();
        state.shoot_timestamp = 1_000; // rpm 600 -> 100ms shoot cooldown

        // Matches `LivingEntityReload.lambda$reload$0`: blocked while getShootCoolDown() > 0.
        assert_eq!(
            try_reload(1_050, 30, 30, gun.rpm, &gun, &item, &mut state),
            ReloadStartResult::Blocked
        );
        assert!(!state.reload_state.is_reloading());

        // Allowed once shoot cooldown expires (100ms - 5ms grace = 95ms -> 1_095ms).
        assert_eq!(
            try_reload(1_095, 30, 30, gun.rpm, &gun, &item, &mut state),
            ReloadStartResult::StartedTactical
        );
    }

    #[test]
    fn fuel_reload_full_mag_guard_bolt_times_and_smooth_aim_exit() {
        let gun: GunData = from_jsonc_str(
            r#"{
                "ammo": "tacz:fuel",
                "ammo_amount": 50,
                "bolt": "closed_bolt",
                "rpm": 600,
                "force_aim_exit_on_reload": true,
                "bullet": { "damage": 5.0, "speed": 100 },
                "reload": {
                    "type": "fuel",
                    "feed": { "empty": 0.5, "tactical": 0.5 },
                    "cooldown": { "empty": 0.5, "tactical": 0.5 }
                }
            }"#,
        )
        .unwrap();
        let mut item = GunItemState::new_for_gun(ResourceId::parse("tacz:flamer").unwrap(), &gun);
        // Full magazine with empty chamber must NOT reload a free round (`AbstractGunItem.java:108-115`).
        item.ammo_count = 50;
        item.has_bullet_in_barrel = false;
        let mut st = ShooterState::default();
        assert_eq!(
            try_reload(1_000, 10, 50, gun.rpm, &gun, &item, &mut st),
            ReloadStartResult::AlreadyFull
        );

        // Fuel reload consumes 1 item to fill entire tank (`ModernKineticGunItem.java:462-468`),
        // and `force_aim_exit_on_reload` clears `is_aiming` without snapping `aiming_progress`.
        item.ammo_count = 10;
        item.has_bullet_in_barrel = true;
        st.is_aiming = true;
        st.aiming_progress = 0.8;
        assert_eq!(
            try_reload(1_000, 10, 50, gun.rpm, &gun, &item, &mut st),
            ReloadStartResult::StartedTactical
        );
        assert!(!st.is_aiming);
        assert!((st.aiming_progress - 0.8).abs() < 1e-5);
        // Zero tail (`cooldown == feed`) finishes immediately on the feed tick.
        assert_eq!(
            tick_reload(1_500, 10, 50, &gun, &mut item, &mut st),
            ReloadTickEvent::Fed {
                consumed_ammo: 1,
                is_empty: false,
            }
        );
        assert_eq!(item.ammo_count, 50);
        assert_eq!(st.reload_state, ReloadState::NotReloading);

        // Bolt times resolution (`-1.0` falls back to `bolt_action_time`).
        let mut bolt_gun = gun.clone();
        bolt_gun.bolt_action_time = 1.2;
        bolt_gun.bolt_feed_time = -1.0;
        assert_eq!(resolved_bolt_times(&bolt_gun), (1.2, 1.2));
        bolt_gun.bolt_feed_time = 0.4;
        assert_eq!(resolved_bolt_times(&bolt_gun), (0.4, 1.2));

        // `reset_for_draw` initializes `heat_timestamp` to `now_ms`.
        st.reset_for_draw(2_345, 0.2);
        assert_eq!(st.heat_timestamp, 2_345);
    }

    #[test]
    fn dummy_ammo_overrides_inventory_reserve_and_cancel_rejects_finishing() {
        let gun = ak47_data();
        let mut item = GunItemState::new_for_gun(ResourceId::parse("tacz:ak47").unwrap(), &gun);
        item.ammo_count = 0;
        item.has_bullet_in_barrel = false;
        item.dummy_ammo = 0;
        item.max_dummy_ammo = 60;

        let mut st = ShooterState::default();
        // Inventory reserve is 999, but dummy_ammo is active and empty -> NoReserveAmmo.
        assert_eq!(
            try_reload(1_000, 999, 30, gun.rpm, &gun, &item, &mut st),
            ReloadStartResult::NoReserveAmmo
        );

        // With 5 dummy rounds, reload caps at 5 even when inventory reserve is 999.
        item.dummy_ammo = 5;
        assert_eq!(
            try_reload(1_000, 999, 30, gun.rpm, &gun, &item, &mut st),
            ReloadStartResult::StartedEmpty
        );
        // Cancel works during Feeding.
        assert!(cancel_reload(&mut st));
        assert_eq!(st.reload_state, ReloadState::NotReloading);

        // Restart reload and feed at 2000ms -> enters EmptyReloadFinishing.
        assert_eq!(
            try_reload(1_000, 999, 30, gun.rpm, &gun, &item, &mut st),
            ReloadStartResult::StartedEmpty
        );
        assert_eq!(
            tick_reload(3_000, 999, 30, &gun, &mut item, &mut st),
            ReloadTickEvent::Fed {
                consumed_ammo: 5,
                is_empty: true,
            }
        );
        assert_eq!(st.reload_state, ReloadState::EmptyReloadFinishing);
        assert_eq!(item.ammo_count, 4);
        assert!(item.has_bullet_in_barrel);
        // Extracting dummy ammo leaves uses_dummy_ammo() == true while max_dummy_ammo > 0.
        assert_eq!(item.extract_dummy_ammo(5), 5);
        assert_eq!(item.dummy_ammo, 0);
        assert!(item.uses_dummy_ammo());

        // Cancel MUST NOT abort Finishing (`P1-H8`).
        assert!(!cancel_reload(&mut st));
        assert_eq!(st.reload_state, ReloadState::EmptyReloadFinishing);
        assert_eq!(
            tick_reload(3_600, 0, 30, &gun, &mut item, &mut st),
            ReloadTickEvent::Finished { is_empty: true }
        );
        assert_eq!(st.reload_state, ReloadState::NotReloading);
    }
}
