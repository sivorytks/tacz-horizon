//! Pure-Rust computation of player movement-speed attribute modifiers, matching
//! TaCZ 1.2.0 `LivingEntitySpeedModifier` + `SyncConfig.WEIGHT_SPEED_MULTIPLIER`.

use super::attachment_cache::AttachmentCacheProperty;
use super::shooter_state::ShooterState;

/// Vanilla living-entity attribute ID for movement speed.
pub const MOVEMENT_SPEED_ATTRIBUTE: &str = "minecraft:movement_speed";

/// Transient modifier ID for firearm + attachment weight (`ADD_MULTIPLIED_BASE`).
pub const WEIGHT_SPEED_MODIFIER_ID: &str = "tacz:weight_speed_modifier";

/// Transient modifier ID for firearm state (`base` / `aim` / `reload`, `ADD_MULTIPLIED_TOTAL`).
pub const EXTRA_SPEED_MODIFIER_ID: &str = "tacz:extra_speed_modifier";

/// Default `SyncConfig.WEIGHT_SPEED_MULTIPLIER` (1.5% speed reduction per kg).
pub const DEFAULT_WEIGHT_SPEED_MULTIPLIER: f64 = 0.015;

/// Desired attribute modifiers on `minecraft:movement_speed` for a living entity.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct SpeedModifierPlan {
    /// Amount for `tacz:weight_speed_modifier` (`AttributeOperation::AddMultipliedBase`), or `None` to remove.
    pub weight_add_multiplied_base: Option<f64>,
    /// Amount for `tacz:extra_speed_modifier` (`AttributeOperation::AddMultipliedTotal`), or `None` to remove.
    pub extra_add_multiplied_total: Option<f64>,
}

impl SpeedModifierPlan {
    /// Plan that removes both TaCZ speed modifiers (empty hand, non-gun item, or dead entity).
    pub const fn cleared() -> Self {
        Self {
            weight_add_multiplied_base: None,
            extra_add_multiplied_total: None,
        }
    }
}

/// Computes desired `minecraft:movement_speed` modifiers 1:1 with `LivingEntitySpeedModifier`:
/// - `weight_add_multiplied_base = weight * -weight_speed_multiplier` when `weight_speed_multiplier > 0.0`
/// - `extra_add_multiplied_total` selects `reload` > `aim` > `base`
pub fn compute_speed_modifiers(
    cache: Option<&AttachmentCacheProperty>,
    state: Option<&ShooterState>,
    weight_speed_multiplier: f64,
) -> SpeedModifierPlan {
    let (Some(cache), Some(state)) = (cache, state) else {
        return SpeedModifierPlan::cleared();
    };

    let weight_add_multiplied_base = if weight_speed_multiplier > 0.0 {
        Some((cache.weight as f64) * (-weight_speed_multiplier))
    } else {
        None
    };

    let extra = if state.reload_state.is_reloading() {
        cache.movement_speed_reload
    } else if state.is_aiming {
        cache.movement_speed_aim
    } else {
        cache.movement_speed_base
    };

    SpeedModifierPlan {
        weight_add_multiplied_base,
        extra_add_multiplied_total: Some(extra as f64),
    }
}

/// Returns `true` when the currently applied modifier amount differs from `target`
/// (including presence vs absence) and should be replaced or removed.
pub fn needs_modifier_update(current: Option<f64>, target: Option<f64>) -> bool {
    match (current, target) {
        (None, None) => false,
        (Some(a), Some(b)) => (a - b).abs() > 1e-9,
        _ => true,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gun_fsm::shooter_state::ReloadState;

    fn cache_with(weight: f32, base: f32, aim: f32, reload: f32) -> AttachmentCacheProperty {
        AttachmentCacheProperty {
            damage_adjust: Vec::new(),
            ads_time: 0.2,
            ammo_speed: 200.0,
            armor_ignore: 0.0,
            damage: 10.0,
            effective_range: 30.0,
            explosion: None,
            head_shot_multiplier: 1.5,
            ignite: Default::default(),
            inaccuracy: Default::default(),
            knockback: 0.0,
            pierce: 1,
            recoil_push: None,
            recoil_pitch_multiplier: 1.0,
            recoil_yaw_multiplier: 1.0,
            rpm: 600,
            silence_distance_addend: 0,
            use_silence_sound: false,
            has_silencer: false,
            weight,
            movement_speed_base: base,
            movement_speed_aim: aim,
            movement_speed_reload: reload,
        }
    }

    #[test]
    fn weight_modifier_matches_tacz_formula() {
        let st = ShooterState::default();

        // glock_17: 1.0 kg -> -0.015
        let glock = compute_speed_modifiers(
            Some(&cache_with(1.0, 0.0, 0.0, 0.1)),
            Some(&st),
            DEFAULT_WEIGHT_SPEED_MULTIPLIER,
        );
        assert!((glock.weight_add_multiplied_base.unwrap() - (-0.015)).abs() < 1e-9);
        assert!((glock.extra_add_multiplied_total.unwrap() - 0.0).abs() < 1e-9);

        // ak47: 3.5 kg -> -0.0525
        let ak = compute_speed_modifiers(
            Some(&cache_with(3.5, 0.0, -0.15, -0.1)),
            Some(&st),
            DEFAULT_WEIGHT_SPEED_MULTIPLIER,
        );
        assert!((ak.weight_add_multiplied_base.unwrap() - (-0.0525)).abs() < 1e-9);

        // minigun: 15.5 kg -> -0.2325
        let mini = compute_speed_modifiers(
            Some(&cache_with(15.5, 0.0, -0.5, -0.2)),
            Some(&st),
            DEFAULT_WEIGHT_SPEED_MULTIPLIER,
        );
        assert!((mini.weight_add_multiplied_base.unwrap() - (-0.2325)).abs() < 1e-9);
    }

    #[test]
    fn weight_modifier_disabled_when_multiplier_non_positive() {
        let st = ShooterState::default();
        let cache = cache_with(10.5, 0.0, -0.65, -0.2);

        let zero = compute_speed_modifiers(Some(&cache), Some(&st), 0.0);
        assert_eq!(zero.weight_add_multiplied_base, None);
        assert_eq!(zero.extra_add_multiplied_total, Some(0.0));

        let neg = compute_speed_modifiers(Some(&cache), Some(&st), -1.0);
        assert_eq!(neg.weight_add_multiplied_base, None);
        assert_eq!(neg.extra_add_multiplied_total, Some(0.0));
    }

    #[test]
    fn extra_speed_priority_is_reload_over_aim_over_base() {
        let cache = cache_with(10.5, -0.05, -0.65, -0.20);
        let mut st = ShooterState::default();

        // Base
        let p_base = compute_speed_modifiers(Some(&cache), Some(&st), DEFAULT_WEIGHT_SPEED_MULTIPLIER);
        assert!((p_base.extra_add_multiplied_total.unwrap() - (-0.05)).abs() < 1e-6);

        // Aiming
        st.is_aiming = true;
        let p_aim = compute_speed_modifiers(Some(&cache), Some(&st), DEFAULT_WEIGHT_SPEED_MULTIPLIER);
        assert!((p_aim.extra_add_multiplied_total.unwrap() - (-0.65)).abs() < 1e-6);

        // Reloading overrides aiming (1:1 LivingEntitySpeedModifier.getTargetSpeed)
        st.reload_state = ReloadState::EmptyReloadFeeding;
        let p_reload = compute_speed_modifiers(Some(&cache), Some(&st), DEFAULT_WEIGHT_SPEED_MULTIPLIER);
        assert!((p_reload.extra_add_multiplied_total.unwrap() - (-0.20)).abs() < 1e-6);
    }

    #[test]
    fn cleared_when_missing_cache_or_state() {
        let st = ShooterState::default();
        let cache = cache_with(3.5, 0.0, -0.15, -0.10);
        assert_eq!(
            compute_speed_modifiers(None, Some(&st), DEFAULT_WEIGHT_SPEED_MULTIPLIER),
            SpeedModifierPlan::cleared()
        );
        assert_eq!(
            compute_speed_modifiers(Some(&cache), None, DEFAULT_WEIGHT_SPEED_MULTIPLIER),
            SpeedModifierPlan::cleared()
        );
    }

    #[test]
    fn needs_modifier_update_is_idempotent() {
        assert!(!needs_modifier_update(None, None));
        assert!(!needs_modifier_update(Some(-0.0525), Some(-0.0525 + 1e-12)));
        assert!(needs_modifier_update(None, Some(-0.0525)));
        assert!(needs_modifier_update(Some(-0.0525), None));
        assert!(needs_modifier_update(Some(-0.0525), Some(-0.15)));
    }
}
