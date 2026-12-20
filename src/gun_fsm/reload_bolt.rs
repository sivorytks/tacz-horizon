//! Firearm reload (`Empty`/`Tactical`, `Feeding -> Finishing -> NotReloading`)
//! and manual bolt cycling (`Bolt`) state transitions.

use crate::gun_fsm::item_state::GunItemState;
use crate::gun_fsm::shoot::{get_draw_cooldown_ms, get_shoot_cooldown_ms};
use crate::gun_fsm::shooter_state::{ReloadState, ShooterState};
use crate::gunpack::gun_data::{BoltType, GunData};
use crate::gunpack::item_data::AttachmentType;
use crate::gunpack::store::GunPackStore;

/// Default manual bolt feed time (seconds) when not overridden by gun script parameters.
pub const DEFAULT_BOLT_FEED_TIME_S: f32 = 0.45;
/// Default total manual bolt action time (seconds) when not overridden by gun script parameters.
pub const DEFAULT_BOLT_ACTION_TIME_S: f32 = 0.85;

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

/// Returns whether the firearm is already at full capacity.
pub fn is_magazine_full(gun_data: &GunData, item: &GunItemState, max_ammo: u32) -> bool {
    match gun_data.bolt {
        BoltType::OpenBolt => item.ammo_count >= max_ammo,
        BoltType::ClosedBolt | BoltType::ManualAction => {
            item.ammo_count >= max_ammo && item.has_bullet_in_barrel
        }
    }
}

/// Starts a tactical or empty reload if allowed.
pub fn try_reload(
    now_ms: i64,
    available_reserve_ammo: u32,
    max_ammo: u32,
    gun_data: &GunData,
    item: &GunItemState,
    state: &mut ShooterState,
) -> ReloadStartResult {
    if state.reload_state.is_reloading() {
        return ReloadStartResult::AlreadyReloading;
    }
    if state.is_bolting
        || get_draw_cooldown_ms(now_ms, gun_data, state) > 0
        || get_shoot_cooldown_ms(now_ms, gun_data, gun_data.rpm.max(1), item.fire_mode, state) > 0
    {
        return ReloadStartResult::Blocked;
    }
    if is_magazine_full(gun_data, item, max_ammo) {
        return ReloadStartResult::AlreadyFull;
    }
    if !gun_data.reload.infinite && available_reserve_ammo == 0 {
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
    // Match `LivingEntityReload.java:65-67`: only exit ADS if gun requests it.
    if gun_data.force_aim_exit_on_reload {
        state.is_aiming = false;
        state.aiming_progress = 0.0;
    }
    state.burst_remaining = 0;
    state.burst_next_shot_ms = -1;

    if is_empty {
        ReloadStartResult::StartedEmpty
    } else {
        ReloadStartResult::StartedTactical
    }
}

/// Cancels an in-progress reload, returning `true` if a reload was active.
pub fn cancel_reload(state: &mut ShooterState) -> bool {
    if !state.reload_state.is_reloading() {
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

    let feed_ms = (feed_s.max(0.0) * 1000.0).round() as i64;
    let cooldown_ms = ((cooldown_s.max(feed_s).max(0.0)) * 1000.0).round() as i64;

    if state.reload_state.is_feeding() {
        if elapsed_ms < feed_ms {
            return ReloadTickEvent::None;
        }

        let infinite = gun_data.reload.infinite;
        let needed = max_ammo.saturating_sub(item.ammo_count);
        let taken = if infinite {
            needed
        } else {
            needed.min(available_reserve_ammo)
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

        state.reload_state = if is_empty {
            ReloadState::EmptyReloadFinishing
        } else {
            ReloadState::TacticalReloadFinishing
        };

        let consumed_ammo = if infinite { 0 } else { taken };
        // If cooldown == feed_ms (zero finishing tail), transition immediately on next tick or stay consistent.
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

/// Starts manual bolt cycling (`ManualAction`) when chamber is empty and magazine has ammo.
pub fn try_bolt(
    now_ms: i64,
    gun_data: &GunData,
    item: &GunItemState,
    state: &mut ShooterState,
) -> BoltStartResult {
    if state.is_bolting {
        return BoltStartResult::AlreadyBolting;
    }
    if state.reload_state.is_reloading() || get_draw_cooldown_ms(now_ms, gun_data, state) > 0 {
        return BoltStartResult::Blocked;
    }
    if gun_data.bolt != BoltType::ManualAction
        || item.has_bullet_in_barrel
        || (item.ammo_count == 0 && !gun_data.reload.infinite)
    {
        return BoltStartResult::NotNeeded;
    }

    state.is_bolting = true;
    state.bolt_timestamp = now_ms;
    // Match `LivingEntityBolt.java:48-50`: only exit ADS if gun requests it.
    if gun_data.force_aim_exit_on_bolt {
        state.is_aiming = false;
        state.aiming_progress = 0.0;
    }
    BoltStartResult::Started
}

/// Advances manual bolt cycling: chambers 1 round at `bolt_feed_time_s` and finishes at `bolt_action_time_s`.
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
    let feed_ms = (bolt_feed_time_s.max(0.0) * 1000.0).round() as i64;
    let action_ms = (bolt_action_time_s.max(bolt_feed_time_s).max(0.0) * 1000.0).round() as i64;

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
            try_reload(1_000, 60, 30, &gun, &item, &mut state),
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
            try_reload(5_000, 60, 30, &gun, &item, &mut state),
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

        assert_eq!(try_bolt(1_000, &gun, &item, &mut state), BoltStartResult::Started);
        assert!(state.is_bolting);
        // Default `force_aim_exit_on_bolt = false` keeps the shooter scoped (`LivingEntityBolt.java:48`).
        assert!(state.is_aiming);

        let mut forced_gun = gun.clone();
        forced_gun.force_aim_exit_on_bolt = true;
        let mut forced_state = ShooterState::default();
        forced_state.is_aiming = true;
        assert_eq!(
            try_bolt(1_000, &forced_gun, &item, &mut forced_state),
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
            try_reload(1_050, 30, 30, &gun, &item, &mut state),
            ReloadStartResult::Blocked
        );
        assert!(!state.reload_state.is_reloading());

        // Allowed once shoot cooldown expires at 1_100ms.
        assert_eq!(
            try_reload(1_100, 30, 30, &gun, &item, &mut state),
            ReloadStartResult::StartedTactical
        );
    }
}
