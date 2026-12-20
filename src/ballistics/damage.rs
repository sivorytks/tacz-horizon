//! Stepped distance damage calculation (`damage_adjust` + `EFFECTIVE_RANGE`),
//! `head_shot_multiplier`, two-phase `armor_ignore` damage split, and mandatory
//! i-frames reset (`entity_set_damage_cooldown_time(0)`) before every `hurt` call.

use mod_api::{EntityRef, ServerHost};

use crate::gunpack::gun_data::{DistanceBound, DistanceDamagePair, ExtraDamageData};

/// Standard kinetic bullet damage type affected by target armor.
pub const DAMAGE_TYPE_BULLET: &str = "tacz:bullet";

/// Armor-piercing kinetic bullet damage type bypassing armor calculations.
pub const DAMAGE_TYPE_BULLET_IGNORE_ARMOR: &str = "tacz:bullet_ignore_armor";

/// Void-bypassing kinetic bullet damage type affected by target armor.
pub const DAMAGE_TYPE_BULLET_VOID: &str = "tacz:bullet_void";

/// Void-bypassing and armor-piercing kinetic bullet damage type.
pub const DAMAGE_TYPE_BULLET_VOID_IGNORE_ARMOR: &str = "tacz:bullet_void_ignore_armor";

/// Entity-type tags controlling special bullet damage routing (`EntityKineticBullet.java:96-100`).
pub const TAG_USE_MAGIC_DAMAGE_ON: &str = "tacz:use_magic_damage_on";
pub const TAG_USE_VOID_DAMAGE_ON: &str = "tacz:use_void_damage_on";
pub const TAG_PRETEND_MELEE_DAMAGE_ON: &str = "tacz:pretend_melee_damage_on";

/// Built-in entity types from TaCZ's `data/tacz/tags/entity_type/use_magic_damage_on.json`
/// (`minecraft:enderman` takes indirect magic damage so bullets bypass projectile immunity).
pub const DEFAULT_USE_MAGIC_DAMAGE_TYPES: &[&str] = &["minecraft:enderman"];

fn has_damage_tag(entity_tags: &[String], tag: &str) -> bool {
    let bare = tag.strip_prefix("tacz:").unwrap_or(tag);
    entity_tags.iter().any(|t| {
        let s = t.strip_prefix('#').unwrap_or(t.as_str());
        s == tag || s == bare
    })
}

/// Resolves effective bullet damage type and whether to pretend melee attribution
/// (`EntityKineticBullet.java:572-588`).
pub fn resolve_entity_damage_routing(
    entity_type_id: &str,
    entity_tags: &[String],
    damage_type: &str,
) -> (&'static str, bool) {
    let pretend_melee = has_damage_tag(entity_tags, TAG_PRETEND_MELEE_DAMAGE_ON);
    let effective_type = if has_damage_tag(entity_tags, TAG_USE_MAGIC_DAMAGE_ON)
        || DEFAULT_USE_MAGIC_DAMAGE_TYPES.contains(&entity_type_id)
    {
        "minecraft:indirect_magic"
    } else if has_damage_tag(entity_tags, TAG_USE_VOID_DAMAGE_ON) {
        if damage_type.contains("ignore_armor") {
            DAMAGE_TYPE_BULLET_VOID_IGNORE_ARMOR
        } else {
            DAMAGE_TYPE_BULLET_VOID
        }
    } else if damage_type == DAMAGE_TYPE_BULLET_IGNORE_ARMOR {
        DAMAGE_TYPE_BULLET_IGNORE_ARMOR
    } else if damage_type == DAMAGE_TYPE_BULLET_VOID_IGNORE_ARMOR {
        DAMAGE_TYPE_BULLET_VOID_IGNORE_ARMOR
    } else if damage_type == DAMAGE_TYPE_BULLET_VOID {
        DAMAGE_TYPE_BULLET_VOID
    } else {
        DAMAGE_TYPE_BULLET
    };
    (effective_type, pretend_melee)
}

/// Default fire duration (in ticks) applied when `ignite.ignite_entity` is active
/// (`EntityKineticBullet.java:116`, `BulletData.java:29`).
pub const DEFAULT_IGNITE_TICKS: u32 = 2;

/// Classification of a mob for `GunSoundAngerEvent` (`GunSoundAngerEvent.java:81-93`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AngerMobKind {
    Ignore,
    Neutral,
    Hostile,
}

/// Classifies an entity type id for `GunSoundAngerEvent` matching TaCZ `NeutralMob` / `Enemy`.
pub fn classify_anger_mob(entity_type_id: &str, is_tamed: bool) -> AngerMobKind {
    let path = entity_type_id
        .strip_prefix("minecraft:")
        .unwrap_or(entity_type_id);
    if is_tamed {
        return AngerMobKind::Ignore;
    }
    match path {
        "wolf" | "iron_golem" | "bee" | "enderman" | "polar_bear" | "llama"
        | "trader_llama" | "panda" | "zombified_piglin" | "dolphin" | "goat" | "piglin" => {
            AngerMobKind::Neutral
        }
        "zombie" | "zombie_villager" | "husk" | "drowned" | "skeleton" | "stray" | "bogged"
        | "wither_skeleton" | "creeper" | "spider" | "cave_spider" | "blaze" | "ghast"
        | "witch" | "pillager" | "vindicator" | "evoker" | "ravager" | "phantom" | "slime"
        | "magma_cube" | "guardian" | "elder_guardian" | "shulker" | "silverfish" | "endermite"
        | "hoglin" | "zoglin" | "piglin_brute" | "warden" | "wither" | "ender_dragon"
        | "breeze" | "vex" | "illusioner" | "giant" => AngerMobKind::Hostile,
        _ => AngerMobKind::Ignore,
    }
}

/// Computes vanilla `LivingEntity.knockback(strength, ratioX, ratioZ)` velocity for TaCZ
/// `KnockbackChange.java:10-16` override (`ratio = attacker_pos - target_pos`).
/// When effective `strength <= 0.0`, returns `vel_before` unchanged (suppressing vanilla `0.4`).
pub fn compute_living_knockback_velocity(
    vel_before: [f64; 3],
    on_ground: bool,
    knockback_resistance: f64,
    strength: f32,
    ratio_x: f64,
    ratio_z: f64,
) -> [f64; 3] {
    let eff = (strength.max(0.0) as f64) * (1.0 - knockback_resistance).clamp(0.0, 1.0);
    if eff <= 0.0 {
        return vel_before;
    }
    let horiz = (ratio_x * ratio_x + ratio_z * ratio_z).sqrt();
    if horiz <= 1e-8 {
        return vel_before;
    }
    let nx = ratio_x / horiz * eff;
    let nz = ratio_z / horiz * eff;
    let vy = if on_ground {
        (vel_before[1] * 0.5 + eff).min(0.4)
    } else {
        vel_before[1]
    };
    [vel_before[0] * 0.5 - nx, vy, vel_before[2] * 0.5 - nz]
}

/// Returns `true` if `entity_type_id` is excluded by `AmmoConfig.BULLET_DAMAGE_IGNORE_LIST`
/// when `ENABLE_BULLET_DAMAGE_IGNORE_LIST` is enabled (`EntityUtil.java:107-115`).
pub fn is_bullet_damage_ignored_id(entity_type_id: &str) -> bool {
    crate::config::ENABLE_BULLET_DAMAGE_IGNORE_LIST.get()
        && crate::config::DEFAULT_BULLET_DAMAGE_IGNORE_LIST.contains(&entity_type_id)
}

/// Maximum mob anger radius from gunfire sound (`GunSoundAngerEvent.java:63-65`).
pub const GUN_SOUND_ANGER_MAX_RADIUS: i32 = 64;

/// Computes capped gunfire sound anger radius matching `GunSoundAngerEvent.getCappedRadius`.
#[inline]
pub fn gun_sound_anger_radius(base_radius: i32, fire_multiplier: f32) -> i32 {
    if base_radius <= 0 || fire_multiplier <= 0.0 {
        return 0;
    }
    ((base_radius as f32 * fire_multiplier).round() as i32).clamp(0, GUN_SOUND_ANGER_MAX_RADIUS)
}

/// Minimum non-zero damage threshold required to emit a `hurt` phase call.
const MIN_HURT_EPSILON: f32 = 1e-6;

/// Input specification for computing single-impact projectile damage.
#[derive(Clone, Copy, Debug)]
pub struct DamageComputeInput<'a> {
    pub base_damage: f32,
    pub extra_damage: Option<&'a ExtraDamageData>,
    /// Attachment-modified `EFFECTIVE_RANGE` overriding the first `damage_adjust` distance threshold.
    pub effective_range_override: Option<f32>,
    /// Total Euclidean flight distance from `bullet.start_pos` to `hit_pos`.
    pub travel_distance: f64,
    /// Number of pellets fired per shot (`bullet_amount`, divides damage by `bullet_count`).
    pub bullet_count: u32,
    /// Global/server damage multiplier (`SyncConfig.DAMAGE_BASE_MULTIPLIER`, default `1.0`).
    pub shot_damage_multiplier: f32,
    /// Whether this impact hit the target's headshot zone.
    pub is_headshot: bool,
    /// Optional attachment-cached `head_shot_multiplier` override.
    pub head_shot_multiplier_override: Option<f32>,
    /// Optional attachment-cached `armor_ignore` override (`[0.0, 1.0]`).
    pub armor_ignore_override: Option<f32>,
    /// Selects `tacz:bullet_void*` damage types when `true`.
    pub is_void_damage: bool,
}

/// Output of [`compute_bullet_damage`], splitting total damage into normal and armor-piercing phases.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TwoPhaseDamageSplit {
    pub total_damage: f32,
    pub normal_damage: f32,
    pub armor_piercing_damage: f32,
    pub effective_headshot_multiplier: f32,
    pub effective_armor_ignore: f32,
    pub normal_damage_type: &'static str,
    pub armor_piercing_damage_type: &'static str,
}

/// Evaluates TaCZ's stepped `damage_adjust` curve at `travel_distance`:
///
/// - If `damage_adjust` is empty, returns `base_damage`.
/// - Replaces the first entry's distance threshold with `effective_range_override` when present.
/// - Returns `pair.damage` for the first entry where `travel_distance < threshold` (or `"infinite"`).
/// - Returns `0.0` if `travel_distance` exceeds all finite thresholds without an `"infinite"` tail.
pub fn lookup_stepped_distance_damage(
    base_damage: f32,
    damage_adjust: &[DistanceDamagePair],
    effective_range_override: Option<f32>,
    travel_distance: f64,
) -> f32 {
    if damage_adjust.is_empty() {
        return base_damage.max(0.0);
    }

    let dist = (travel_distance.max(0.0)) as f32;
    let first_dist = damage_adjust[0].distance;
    for pair in damage_adjust {
        if pair.distance == DistanceBound::Infinite {
            return pair.damage.max(0.0);
        }
        // Match `EntityKineticBullet.java:542`: compare against the first entry's distance.
        let threshold = if pair.distance == first_dist {
            effective_range_override.unwrap_or_else(|| pair.distance.as_f32())
        } else {
            pair.distance.as_f32()
        };
        if dist < threshold {
            return pair.damage.max(0.0);
        }
    }

    0.0
}

/// Computes Euclidean travel distance between bullet spawn origin and impact location.
#[inline]
pub fn travel_distance(origin: [f64; 3], hit_pos: [f64; 3]) -> f64 {
    let dx = hit_pos[0] - origin[0];
    let dy = hit_pos[1] - origin[1];
    let dz = hit_pos[2] - origin[2];
    (dx * dx + dy * dy + dz * dz).sqrt()
}

/// Computes total and two-phase (`normal` + `armor_ignore`) damage for a bullet hit.
pub fn compute_bullet_damage(input: &DamageComputeInput<'_>) -> TwoPhaseDamageSplit {
    let adjust_slice = input
        .extra_damage
        .map(|ed| ed.damage_adjust.as_slice())
        .unwrap_or(&[]);

    let stepped = lookup_stepped_distance_damage(
        input.base_damage,
        adjust_slice,
        input.effective_range_override,
        input.travel_distance,
    );

    let pellet_divisor = input.bullet_count.max(1) as f32;
    let shot_mult = input.shot_damage_multiplier.max(0.0);
    let mut total = (stepped / pellet_divisor) * shot_mult;

    let hs_mult = input
        .head_shot_multiplier_override
        .or_else(|| input.extra_damage.map(|ed| ed.head_shot_multiplier))
        .unwrap_or(1.0)
        .max(0.0);

    if input.is_headshot {
        total *= hs_mult;
    }

    let armor_ignore = input
        .armor_ignore_override
        .or_else(|| input.extra_damage.map(|ed| ed.armor_ignore))
        .unwrap_or(0.0)
        .clamp(0.0, 1.0);

    let normal_damage = total * (1.0 - armor_ignore);
    let armor_piercing_damage = total * armor_ignore;

    let (normal_damage_type, armor_piercing_damage_type) = if input.is_void_damage {
        (DAMAGE_TYPE_BULLET_VOID, DAMAGE_TYPE_BULLET_VOID_IGNORE_ARMOR)
    } else {
        (DAMAGE_TYPE_BULLET, DAMAGE_TYPE_BULLET_IGNORE_ARMOR)
    };

    TwoPhaseDamageSplit {
        total_damage: total,
        normal_damage,
        armor_piercing_damage,
        effective_headshot_multiplier: hs_mult,
        effective_armor_ignore: armor_ignore,
        normal_damage_type,
        armor_piercing_damage_type,
    }
}

/// Mutable target damage interface abstracting Horizon entity damage & cooldown operations.
pub trait DamageTargetBackend {
    /// Resets target i-frames (`entity_set_damage_cooldown_time(target, 0)`).
    fn reset_damage_cooldown(&mut self, target_id: i64);

    /// Sets or clears temporary knockback strength override on `target_id` during bullet hurt.
    fn set_knockback_strength(&mut self, target_id: i64, strength: Option<f32>);

    /// Ignites `target_id` for `ticks` ticks when incendiary ammo hits (`EntityKineticBullet.java:406`).
    fn ignite_entity(&mut self, target_id: i64, ticks: u32);

    /// Deals `amount` of `damage_type` to `target_id`, returning `true` if accepted.
    fn hurt_entity(
        &mut self,
        target_id: i64,
        damage_type: &str,
        amount: f32,
        bullet_id: Option<u64>,
        shooter_id: Option<i64>,
    ) -> bool;

    /// Returns `true` if `target_id` is now dead (`health <= 0`).
    fn is_entity_dead(&self, target_id: i64) -> bool;
}

/// Summary of applying [`TwoPhaseDamageSplit`] to an entity.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AppliedDamageReport {
    pub any_hurt_applied: bool,
    pub normal_hurt_applied: bool,
    pub armor_piercing_hurt_applied: bool,
    pub total_damage: f32,
    pub target_killed: bool,
}

/// Applies TaCZ two-phase bullet damage (`normal` + `armor_ignore`) to `target_id`.
///
/// Critically resets `invulnerableTime` / damage cooldown to `0` **before each** `hurt_entity`
/// call so high-RPM bursts and the second AP phase are never swallowed by vanilla i-frames.
pub fn apply_two_phase_bullet_damage(
    backend: &mut dyn DamageTargetBackend,
    target_id: i64,
    split: &TwoPhaseDamageSplit,
    knockback: f32,
    ignite_target: bool,
    ignite_entity_ticks: u32,
    bullet_id: Option<u64>,
    shooter_id: Option<i64>,
) -> AppliedDamageReport {
    backend.set_knockback_strength(target_id, Some(knockback.max(0.0)));
    if ignite_target {
        backend.ignite_entity(target_id, ignite_entity_ticks);
    }

    let mut normal_hurt_applied = false;
    let mut armor_piercing_hurt_applied = false;

    if split.normal_damage > MIN_HURT_EPSILON {
        backend.reset_damage_cooldown(target_id);
        normal_hurt_applied = backend.hurt_entity(
            target_id,
            split.normal_damage_type,
            split.normal_damage,
            bullet_id,
            shooter_id,
        );
    }

    if split.armor_piercing_damage > MIN_HURT_EPSILON {
        backend.reset_damage_cooldown(target_id);
        armor_piercing_hurt_applied = backend.hurt_entity(
            target_id,
            split.armor_piercing_damage_type,
            split.armor_piercing_damage,
            bullet_id,
            shooter_id,
        );
    }

    backend.set_knockback_strength(target_id, None);

    let any_hurt_applied = normal_hurt_applied || armor_piercing_hurt_applied;
    let target_killed = any_hurt_applied && backend.is_entity_dead(target_id);

    AppliedDamageReport {
        any_hurt_applied,
        normal_hurt_applied,
        armor_piercing_hurt_applied,
        total_damage: split.total_damage,
        target_killed,
    }
}

/// Directly executes two-phase bullet hurt against a live Horizon [`ServerHost`] entity,
/// resetting `set_damage_cooldown_time(host, 0)` and `set_invulnerable_time(host, 0)` prior to each `hurt` call.
///
/// Falls back to vanilla `"minecraft:arrow"` (armor-reduced) and `"minecraft:indirect_magic"` (armor-bypassing)
/// when a world save has not loaded custom `tacz:*` datapack damage types yet.
pub fn hurt_horizon_entity_two_phase(
    host: &mut dyn ServerHost,
    target: EntityRef,
    split: &TwoPhaseDamageSplit,
    direct_bullet: Option<EntityRef>,
    causing_shooter: Option<EntityRef>,
) -> bool {
    let mut any_applied = false;

    if split.normal_damage > MIN_HURT_EPSILON {
        let _ = target.set_damage_cooldown_time(host, 0);
        let _ = target.set_invulnerable_time(host, 0);
        let mut applied = target
            .hurt(
                host,
                split.normal_damage_type,
                split.normal_damage,
                direct_bullet,
                causing_shooter,
            )
            .unwrap_or(false);
        if !applied {
            let _ = target.set_damage_cooldown_time(host, 0);
            let _ = target.set_invulnerable_time(host, 0);
            applied = target
                .hurt(
                    host,
                    "minecraft:arrow",
                    split.normal_damage,
                    direct_bullet,
                    causing_shooter,
                )
                .unwrap_or(false);
        }
        if applied {
            any_applied = true;
        }
    }

    if split.armor_piercing_damage > MIN_HURT_EPSILON {
        let _ = target.set_damage_cooldown_time(host, 0);
        let _ = target.set_invulnerable_time(host, 0);
        let mut applied = target
            .hurt(
                host,
                split.armor_piercing_damage_type,
                split.armor_piercing_damage,
                direct_bullet,
                causing_shooter,
            )
            .unwrap_or(false);
        if !applied {
            let _ = target.set_damage_cooldown_time(host, 0);
            let _ = target.set_invulnerable_time(host, 0);
            applied = target
                .hurt(
                    host,
                    "minecraft:indirect_magic",
                    split.armor_piercing_damage,
                    direct_bullet,
                    causing_shooter,
                )
                .unwrap_or(false);
        }
        if applied {
            any_applied = true;
        }
    }

    any_applied
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_extra_damage() -> ExtraDamageData {
        ExtraDamageData {
            armor_ignore: 0.4,
            head_shot_multiplier: 1.75,
            damage_adjust: vec![
                DistanceDamagePair {
                    distance: DistanceBound::Finite(25.0),
                    damage: 10.0,
                },
                DistanceDamagePair {
                    distance: DistanceBound::Finite(50.0),
                    damage: 7.5,
                },
                DistanceDamagePair {
                    distance: DistanceBound::Infinite,
                    damage: 5.0,
                },
            ],
        }
    }

    #[test]
    fn stepped_distance_falloff_effective_range_override_pellets_and_headshot_multiplier() {
        let extra = sample_extra_damage();

        // Within first range (< 25m): 10.0
        let d_close = compute_bullet_damage(&DamageComputeInput {
            base_damage: 9.0,
            extra_damage: Some(&extra),
            effective_range_override: None,
            travel_distance: 12.0,
            bullet_count: 1,
            shot_damage_multiplier: 1.0,
            is_headshot: false,
            head_shot_multiplier_override: None,
            armor_ignore_override: None,
            is_void_damage: false,
        });
        assert!((d_close.total_damage - 10.0).abs() < 1e-6);

        // Mid range (30m -> [25, 50)): 7.5, unless EFFECTIVE_RANGE extends first bracket to 35m!
        let d_mid = compute_bullet_damage(&DamageComputeInput {
            base_damage: 9.0,
            extra_damage: Some(&extra),
            effective_range_override: None,
            travel_distance: 30.0,
            bullet_count: 1,
            shot_damage_multiplier: 1.0,
            is_headshot: false,
            head_shot_multiplier_override: None,
            armor_ignore_override: None,
            is_void_damage: false,
        });
        assert!((d_mid.total_damage - 7.5).abs() < 1e-6);

        let d_extended = compute_bullet_damage(&DamageComputeInput {
            base_damage: 9.0,
            extra_damage: Some(&extra),
            effective_range_override: Some(35.0),
            travel_distance: 30.0,
            bullet_count: 1,
            shot_damage_multiplier: 1.0,
            is_headshot: false,
            head_shot_multiplier_override: None,
            armor_ignore_override: None,
            is_void_damage: false,
        });
        assert!((d_extended.total_damage - 10.0).abs() < 1e-6);

        // Long range (120m -> "infinite" bracket = 5.0) + headshot (1.75x) = 8.75.
        let d_long_hs = compute_bullet_damage(&DamageComputeInput {
            base_damage: 9.0,
            extra_damage: Some(&extra),
            effective_range_override: None,
            travel_distance: 120.0,
            bullet_count: 1,
            shot_damage_multiplier: 1.0,
            is_headshot: true,
            head_shot_multiplier_override: None,
            armor_ignore_override: None,
            is_void_damage: false,
        });
        assert!((d_long_hs.total_damage - 8.75).abs() < 1e-6);

        // Shotgun 8 pellets + 2.0x server multiplier at close range: (10.0 / 8) * 2.0 = 2.5 per pellet.
        let d_shotgun = compute_bullet_damage(&DamageComputeInput {
            base_damage: 10.0,
            extra_damage: Some(&extra),
            effective_range_override: None,
            travel_distance: 5.0,
            bullet_count: 8,
            shot_damage_multiplier: 2.0,
            is_headshot: false,
            head_shot_multiplier_override: None,
            armor_ignore_override: None,
            is_void_damage: false,
        });
        assert!((d_shotgun.total_damage - 2.5).abs() < 1e-6);
    }

    #[derive(Debug, PartialEq)]
    enum RecordedOp {
        SetKnockback(Option<f32>),
        Ignite(u32),
        ResetCooldown,
        Hurt(String, f32),
    }

    struct MockVictimBackend {
        health: f32,
        cooldown_ticks: i32,
        ops: Vec<RecordedOp>,
    }

    impl DamageTargetBackend for MockVictimBackend {
        fn reset_damage_cooldown(&mut self, _target_id: i64) {
            self.cooldown_ticks = 0;
            self.ops.push(RecordedOp::ResetCooldown);
        }

        fn set_knockback_strength(&mut self, _target_id: i64, strength: Option<f32>) {
            self.ops.push(RecordedOp::SetKnockback(strength));
        }

        fn ignite_entity(&mut self, _target_id: i64, seconds: u32) {
            self.ops.push(RecordedOp::Ignite(seconds));
        }

        fn hurt_entity(
            &mut self,
            _target_id: i64,
            damage_type: &str,
            amount: f32,
            _bullet_id: Option<u64>,
            _shooter_id: Option<i64>,
        ) -> bool {
            self.ops
                .push(RecordedOp::Hurt(damage_type.to_owned(), amount));
            // Simulate vanilla Minecraft rejecting damage whenever invulnerableTime > 0!
            if self.cooldown_ticks > 0 {
                return false;
            }
            self.health -= amount;
            self.cooldown_ticks = 20; // Vanilla sets 20-tick i-frames on hurt!
            true
        }

        fn is_entity_dead(&self, _target_id: i64) -> bool {
            self.health <= 0.0
        }
    }

    #[test]
    fn two_phase_armor_ignore_resets_iframes_before_each_hurt_and_kills_on_rapid_fire() {
        let extra = sample_extra_damage(); // 40% armor_ignore, 10.0 close-range damage
        let split = compute_bullet_damage(&DamageComputeInput {
            base_damage: 10.0,
            extra_damage: Some(&extra),
            effective_range_override: None,
            travel_distance: 10.0,
            bullet_count: 1,
            shot_damage_multiplier: 1.0,
            is_headshot: false,
            head_shot_multiplier_override: None,
            armor_ignore_override: None,
            is_void_damage: false,
        });
        assert!((split.normal_damage - 6.0).abs() < 1e-6);
        assert!((split.armor_piercing_damage - 4.0).abs() < 1e-6);

        // Victim starts with active i-frames (cooldown_ticks = 15) and 20.0 HP.
        let mut backend = MockVictimBackend {
            health: 20.0,
            cooldown_ticks: 15,
            ops: Vec::new(),
        };

        // Shot 1 deals 6.0 normal + 4.0 AP = 10.0 HP despite initial i-frames and Phase-1 i-frames!
        let r1 = apply_two_phase_bullet_damage(
            &mut backend,
            99,
            &split,
            0.35,
            true,
            DEFAULT_IGNITE_TICKS,
            Some(1),
            Some(7),
        );
        assert!(r1.any_hurt_applied && r1.normal_hurt_applied && r1.armor_piercing_hurt_applied);
        assert!(!r1.target_killed);
        assert!((backend.health - 10.0).abs() < 1e-5);

        assert_eq!(
            backend.ops,
            vec![
                RecordedOp::SetKnockback(Some(0.35)),
                RecordedOp::Ignite(2),
                RecordedOp::ResetCooldown,
                RecordedOp::Hurt(DAMAGE_TYPE_BULLET.to_owned(), 6.0),
                RecordedOp::ResetCooldown,
                RecordedOp::Hurt(DAMAGE_TYPE_BULLET_IGNORE_ARMOR.to_owned(), 4.0),
                RecordedOp::SetKnockback(None),
            ]
        );

        // Immediate follow-up rapid-fire Shot 2 in the very next tick also bypasses i-frames and kills victim!
        let r2 = apply_two_phase_bullet_damage(
            &mut backend,
            99,
            &split,
            0.35,
            false,
            DEFAULT_IGNITE_TICKS,
            Some(2),
            Some(7),
        );
        assert!(r2.target_killed);
        assert!(backend.health.abs() < 1e-5);
    }

    #[test]
    fn entity_damage_routing_matches_tacz_tags_and_enderman_default() {
        // Default `data/tacz/tags/entity_type/use_magic_damage_on.json` routes Endermen to indirect_magic.
        assert_eq!(
            resolve_entity_damage_routing("minecraft:enderman", &[], DAMAGE_TYPE_BULLET),
            ("minecraft:indirect_magic", false)
        );
        // Custom scoreboard/entity tags override damage type and melee attribution.
        assert_eq!(
            resolve_entity_damage_routing(
                "minecraft:zombie",
                &[TAG_USE_MAGIC_DAMAGE_ON.to_owned(), TAG_PRETEND_MELEE_DAMAGE_ON.to_owned()],
                DAMAGE_TYPE_BULLET,
            ),
            ("minecraft:indirect_magic", true)
        );
        assert_eq!(
            resolve_entity_damage_routing(
                "minecraft:warden",
                &[TAG_USE_VOID_DAMAGE_ON.to_owned()],
                DAMAGE_TYPE_BULLET_IGNORE_ARMOR,
            ),
            (DAMAGE_TYPE_BULLET_VOID_IGNORE_ARMOR, false)
        );
        assert_eq!(
            resolve_entity_damage_routing("minecraft:skeleton", &[], DAMAGE_TYPE_BULLET),
            (DAMAGE_TYPE_BULLET, false)
        );
    }

    #[test]
    fn knockback_override_and_gun_sound_anger_classification() {
        // Strength 0.0 cancels vanilla hurt knockback completely.
        assert_eq!(
            compute_living_knockback_velocity([0.2, 0.0, -0.1], true, 0.0, 0.0, 1.0, 0.0),
            [0.2, 0.0, -0.1]
        );
        // Positive strength pushes away from attacker (`-ratio`) scaled by `(1 - resistance)`.
        let pushed = compute_living_knockback_velocity([0.0, 0.0, 0.0], true, 0.5, 1.0, 0.0, -4.0);
        assert!(pushed[2] > 0.49 && pushed[2] < 0.51);
        assert!((pushed[1] - 0.4).abs() < 1e-9);

        assert_eq!(classify_anger_mob("minecraft:wolf", false), AngerMobKind::Neutral);
        assert_eq!(classify_anger_mob("minecraft:wolf", true), AngerMobKind::Ignore);
        assert_eq!(classify_anger_mob("minecraft:zombie", false), AngerMobKind::Hostile);
        assert_eq!(classify_anger_mob("minecraft:cow", false), AngerMobKind::Ignore);
    }
}
