//! Module C (`ballistics`): kinetic projectile entity state, lag-compensated `HitboxHelper`,
//! headshot detection, stepwise block/entity raycasting with `pierce`, two-phase `armor_ignore`
//! damage with mandatory i-frames reset, and `ProjectileExplosion`.

pub mod bullet;
pub mod damage;
pub mod explosion;
pub mod headshot;
pub mod hitbox_helper;
pub mod raycast;

use std::collections::HashMap;

use crate::ballistics::bullet::{
    KineticBulletEntity, compute_initial_spawn_pos, compute_initial_velocity,
    speed_mps_to_blocks_per_tick,
};
use crate::ballistics::damage::{
    DamageComputeInput, DamageTargetBackend, apply_two_phase_bullet_damage, compute_bullet_damage,
    travel_distance,
};
use crate::ballistics::explosion::{
    ExplosionReport, ExplosionWorldBackend, execute_projectile_explosion,
};
use crate::ballistics::headshot::HeadShotAabbRegistry;
use crate::ballistics::hitbox_helper::{HitboxHelper, HitboxHelperConfig};
use crate::ballistics::raycast::{
    BallisticTraceParams, BlockClipWorld, BulletIgnoreBlocks, RaycastEntityCandidate,
    trace_ballistic_step,
};
use crate::gun_fsm::service::BulletSpawnSpec;
use crate::gunpack::ResourceId;
use crate::gunpack::gun_data::BulletData;

/// Shooter kinematics at the instant a firearm discharges.
#[derive(Clone, Debug)]
pub struct ShooterLaunchContext {
    pub owner_id: Option<i64>,
    pub root_vehicle_id: Option<i64>,
    pub old_pos: [f64; 3],
    pub pos: [f64; 3],
    pub eye_height: f64,
    pub pitch_deg: f32,
    pub yaw_deg: f32,
    pub shooter_vel: [f64; 3],
    pub on_ground: bool,
    /// Per-pellet direction error added to the unit look vector.
    pub spread_samples: Vec<[f64; 3]>,
    pub shot_damage_multiplier: f32,
    pub effective_range_override: Option<f32>,
    pub is_tracer: bool,
    /// Optional per-pellet tracer flags overriding `is_tracer` (`LivingEntityMixin.java:230-233`).
    pub pellet_tracers: Option<Vec<bool>>,
}

/// Domain events emitted by [`BallisticsService`] for S2C network packets (`BulletHitBlock`, `GunHurt`, `GunKill`).
#[derive(Clone, Debug, PartialEq)]
pub enum BulletImpactOutcome {
    HitBlock {
        bullet_id: u64,
        ammo_id: ResourceId,
        block_pos: [i32; 3],
        block_id: String,
        hit_pos: [f64; 3],
        normal: [f64; 3],
        ignite_block: bool,
    },
    EntityHurt {
        bullet_id: u64,
        entity_id: i64,
        attacker_id: Option<i64>,
        gun_id: ResourceId,
        gun_display_id: ResourceId,
        amount: f32,
        is_headshot: bool,
        headshot_multiplier: f32,
    },
    EntityKill {
        bullet_id: u64,
        entity_id: i64,
        attacker_id: Option<i64>,
        gun_id: ResourceId,
        gun_display_id: ResourceId,
        amount: f32,
        is_headshot: bool,
        headshot_multiplier: f32,
    },
    Exploded(ExplosionReport),
}

/// Server-authoritative ballistics coordinator managing active kinetic bullets,
/// lag-compensated player hitboxes, headshot rules, and pass-through blocks.
#[derive(Clone, Debug)]
pub struct BallisticsService {
    next_bullet_id: u64,
    bullets: HashMap<u64, KineticBulletEntity>,
    pub hitbox_helper: HitboxHelper,
    pub headshot_registry: HeadShotAabbRegistry,
    pub ignore_blocks: BulletIgnoreBlocks,
}

impl Default for BallisticsService {
    fn default() -> Self {
        Self::new(HitboxHelperConfig::default())
    }
}

impl BallisticsService {
    /// Creates a new [`BallisticsService`] with default TaCZ pass-through blocks and `HitboxHelper` settings.
    pub fn new(hitbox_config: HitboxHelperConfig) -> Self {
        Self {
            next_bullet_id: 1,
            bullets: HashMap::new(),
            hitbox_helper: HitboxHelper::new(hitbox_config),
            headshot_registry: HeadShotAabbRegistry::new(),
            ignore_blocks: BulletIgnoreBlocks::with_tacz_defaults(),
        }
    }

    /// Returns a reference to an active bullet by runtime `bullet_id`.
    #[inline]
    pub fn get_bullet(&self, bullet_id: u64) -> Option<&KineticBulletEntity> {
        self.bullets.get(&bullet_id)
    }

    /// Number of active in-flight kinetic bullets.
    #[inline]
    pub fn active_bullet_count(&self) -> usize {
        self.bullets.len()
    }

    /// Spawns all pellets for a single shot (`spec.bullet_amount`) and returns their assigned `bullet_id`s.
    pub fn spawn_bullet(
        &mut self,
        launch: &ShooterLaunchContext,
        spec: &BulletSpawnSpec,
        gun_display_id: ResourceId,
        bullet_data: &BulletData,
    ) -> Vec<u64> {
        let count = spec.bullet_amount.max(1) as usize;
        let spawn_pos = compute_initial_spawn_pos(launch.old_pos, launch.pos, launch.eye_height);
        let speed_bpt = speed_mps_to_blocks_per_tick(spec.speed);

        let mut spawned_ids = Vec::with_capacity(count);
        for idx in 0..count {
            let error = launch.spread_samples.get(idx).copied().unwrap_or([0.0; 3]);

            let init_vel = compute_initial_velocity(
                launch.pitch_deg,
                launch.yaw_deg,
                error,
                speed_bpt,
                launch.shooter_vel,
                launch.on_ground,
            );

            let bullet_id = self.next_bullet_id;
            self.next_bullet_id = self.next_bullet_id.saturating_add(1);

            let pellet_is_tracer = launch
                .pellet_tracers
                .as_ref()
                .and_then(|v| v.get(idx).copied())
                .unwrap_or(launch.is_tracer);
            let mut entity = KineticBulletEntity::from_bullet_data(
                bullet_id,
                launch.owner_id,
                spec.gun_id.clone(),
                gun_display_id.clone(),
                spec.ammo_id.clone(),
                spawn_pos,
                init_vel,
                bullet_data,
                pellet_is_tracer,
            );
            entity.base_damage = spec.damage.max(0.0);
            entity.bullet_count = spec.bullet_amount.max(1);
            entity.knockback = spec.knockback.max(0.0);
            entity.pierce = spec.pierce.max(1);
            entity.armor_ignore_override = Some(spec.armor_ignore.clamp(0.0, 1.0));
            entity.head_shot_multiplier_override = Some(spec.head_shot_multiplier.max(0.0));
            entity.shot_damage_multiplier = launch.shot_damage_multiplier.max(0.0);
            entity.effective_range = launch.effective_range_override;
            if let Some(extra) = entity.extra_damage.as_mut()
                && !spec.damage_adjust.is_empty()
            {
                extra.damage_adjust = spec.damage_adjust.clone();
            }

            self.bullets.insert(bullet_id, entity);
            spawned_ids.push(bullet_id);
        }

        spawned_ids
    }

    /// Advances a single tracked bullet by one server tick:
    ///
    /// 1. Raycasts blocks (`BULLET_IGNORE_BLOCKS`) and lag-compensated entity hitboxes (`HitboxHelper`)
    ///    along `[pos, pos + vel]`.
    /// 2. Applies stepped distance damage, headshot multiplier, and two-phase `armor_ignore` hurt
    ///    with mandatory i-frames reset (`reset_damage_cooldown`) to each pierced entity.
    /// 3. Triggers `ProjectileExplosion` on impact or timed fuse detonation when `explosion.explode` is active.
    /// 4. Steps drag/water/gravity physics and removes the bullet if stopped or expired.
    #[allow(clippy::too_many_arguments)]
    pub fn tick_bullet(
        &mut self,
        bullet_id: u64,
        in_water: bool,
        shooter_ping_ms: i64,
        shooter_root_vehicle_id: Option<i64>,
        block_world: &dyn BlockClipWorld,
        candidates: &[RaycastEntityCandidate],
        damage_backend: &mut dyn DamageTargetBackend,
        explosion_world: &mut dyn ExplosionWorldBackend,
    ) -> Vec<BulletImpactOutcome> {
        let Some(mut bullet) = self.bullets.remove(&bullet_id) else {
            return Vec::new();
        };

        // `EntityKineticBullet.java:294-304`: check explosive timed fuse BEFORE raycasting,
        // and detonate at the pre-step bullet position.
        if let Some(delay) = bullet.explosion_delay_ticks.as_mut() {
            if *delay <= 0 {
                if let Some(expl_spec) = bullet.explosion.filter(|e| e.explode) {
                    let expl_report = execute_projectile_explosion(
                        explosion_world,
                        bullet.pos,
                        &expl_spec,
                        Some(bullet.bullet_id),
                        bullet.owner_id,
                        None,
                    );
                    return vec![BulletImpactOutcome::Exploded(expl_report)];
                }
                return Vec::new();
            }
            *delay -= 1;
        }

        let (seg_start, seg_end) = bullet.current_segment();
        let has_explosion = bullet.explosion.is_some_and(|e| e.explode);

        let trace = trace_ballistic_step(
            block_world,
            &self.ignore_blocks,
            candidates,
            &self.hitbox_helper,
            &self.headshot_registry,
            &BallisticTraceParams {
                start: seg_start,
                end: seg_end,
                owner_id: bullet.owner_id,
                shooter_root_vehicle_id,
                shooter_ping_ms,
                pierce: bullet.pierce,
                has_explosion,
                hitbox_inflate: 0.0,
            },
        );

        let mut outcomes = Vec::new();

        for ent_hit in &trace.entity_hits {
            let dist = travel_distance(bullet.start_pos, ent_hit.hit_pos);
            let split = compute_bullet_damage(&DamageComputeInput {
                base_damage: bullet.base_damage,
                extra_damage: bullet.extra_damage.as_ref(),
                effective_range_override: bullet.effective_range,
                travel_distance: dist,
                bullet_count: bullet.bullet_count,
                shot_damage_multiplier: bullet.shot_damage_multiplier,
                is_headshot: ent_hit.is_headshot,
                head_shot_multiplier_override: bullet.head_shot_multiplier_override,
                armor_ignore_override: bullet.armor_ignore_override,
                is_void_damage: false,
            });

            let report = apply_two_phase_bullet_damage(
                damage_backend,
                ent_hit.entity_id,
                &split,
                bullet.knockback,
                bullet.ignite.ignite_entity,
                bullet.ignite_entity_time,
                Some(bullet.bullet_id),
                bullet.owner_id,
            );

            if report.any_hurt_applied {
                outcomes.push(BulletImpactOutcome::EntityHurt {
                    bullet_id: bullet.bullet_id,
                    entity_id: ent_hit.entity_id,
                    attacker_id: bullet.owner_id,
                    gun_id: bullet.gun_id.clone(),
                    gun_display_id: bullet.gun_display_id.clone(),
                    amount: report.total_damage,
                    is_headshot: ent_hit.is_headshot,
                    headshot_multiplier: split.effective_headshot_multiplier,
                });

                if report.target_killed {
                    outcomes.push(BulletImpactOutcome::EntityKill {
                        bullet_id: bullet.bullet_id,
                        entity_id: ent_hit.entity_id,
                        attacker_id: bullet.owner_id,
                        gun_id: bullet.gun_id.clone(),
                        gun_display_id: bullet.gun_display_id.clone(),
                        amount: report.total_damage,
                        is_headshot: ent_hit.is_headshot,
                        headshot_multiplier: split.effective_headshot_multiplier,
                    });
                }
            }
        }

        if let Some(bh) = &trace.block_hit {
            outcomes.push(BulletImpactOutcome::HitBlock {
                bullet_id: bullet.bullet_id,
                ammo_id: bullet.ammo_id.clone(),
                block_pos: bh.block_pos,
                block_id: bh.block_id.clone(),
                hit_pos: bh.hit_pos,
                normal: bh.normal,
                ignite_block: bullet.ignite.ignite_block,
            });
        }

        bullet.pierce = trace.remaining_pierce;
        let phys = bullet.tick_physics(in_water);

        if trace.bullet_stopped
            && let Some(expl_spec) = bullet.explosion.filter(|e| e.explode)
        {
            let direct_hit_id = trace.entity_hits.first().map(|h| h.entity_id);
            let expl_report = execute_projectile_explosion(
                explosion_world,
                trace.final_pos,
                &expl_spec,
                Some(bullet.bullet_id),
                bullet.owner_id,
                direct_hit_id,
            );
            outcomes.push(BulletImpactOutcome::Exploded(expl_report));
        }

        if !trace.bullet_stopped && !phys.expired {
            self.bullets.insert(bullet_id, bullet);
        }

        outcomes
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ballistics::explosion::ExplosionEntityCandidate;
    use crate::ballistics::hitbox_helper::Aabb;
    use crate::ballistics::raycast::BlockRayHit;
    use crate::gunpack::gun_data::{DistanceBound, DistanceDamagePair, ExtraDamageData};

    struct IntegratedWorld {
        wall_z: Option<f64>,
        hp: HashMap<i64, f32>,
        cooldowns: HashMap<i64, i32>,
    }

    impl BlockClipWorld for IntegratedWorld {
        fn clip_block(&self, from: [f64; 3], to: [f64; 3]) -> Option<BlockRayHit> {
            let wz = self.wall_z?;
            let wall = Aabb::new([-10.0, 0.0, wz], [10.0, 128.0, wz + 1.0]);
            let hit = wall.clip_ray(from, to)?;
            Some(BlockRayHit {
                block_pos: [0, 65, wz as i32],
                block_id: "minecraft:stone".to_owned(),
                hit_pos: hit.hit_pos,
                normal: [0.0, 0.0, -1.0],
                distance_sq: hit.distance_sq,
            })
        }
    }

    impl DamageTargetBackend for IntegratedWorld {
        fn reset_damage_cooldown(&mut self, target_id: i64) {
            self.cooldowns.insert(target_id, 0);
        }

        fn set_knockback_strength(&mut self, _target_id: i64, _strength: Option<f32>) {}

        fn ignite_entity(&mut self, _target_id: i64, _ticks: u32) {}

        fn hurt_entity(
            &mut self,
            target_id: i64,
            _damage_type: &str,
            amount: f32,
            _bullet_id: Option<u64>,
            _shooter_id: Option<i64>,
        ) -> bool {
            if self.cooldowns.get(&target_id).copied().unwrap_or(0) > 0 {
                return false;
            }
            if let Some(hp) = self.hp.get_mut(&target_id) {
                *hp -= amount;
            }
            self.cooldowns.insert(target_id, 20);
            true
        }

        fn is_entity_dead(&self, target_id: i64) -> bool {
            self.hp.get(&target_id).copied().unwrap_or(0.0) <= 0.0
        }
    }

    struct DummyExplosionWorld;
    impl ExplosionWorldBackend for DummyExplosionWorld {
        fn block_blast_resistance(&self, _block_pos: [i32; 3], _radius: f32) -> Option<f32> {
            None
        }
        fn has_block_occlusion(&self, _from: [f64; 3], _to: [f64; 3]) -> bool {
            false
        }
        fn entities_in_aabb(&self, _min: [f64; 3], _max: [f64; 3]) -> Vec<ExplosionEntityCandidate> {
            Vec::new()
        }
        fn destroy_blocks(&mut self, _center: [f64; 3], _radius: f32, _blocks: &[[i32; 3]]) {}
        fn reset_damage_cooldown(&mut self, _target_id: i64) {}
        fn hurt_explosion_entity(
            &mut self,
            _target_id: i64,
            _damage_type: &str,
            _amount: f32,
            _bullet_id: Option<u64>,
            _shooter_id: Option<i64>,
        ) -> bool {
            false
        }
        fn add_entity_impulse(&mut self, _target_id: i64, _delta_vel: [f64; 3]) {}
    }

    #[test]
    fn end_to_end_ballistics_drop_headshot_pierce_distance_falloff_and_wall_stop() {
        let mut service = BallisticsService::default();

        // Bullet fires at 200 m/s (10 blocks/tick) horizontally from y = 65.80 with gravity = 0.20!
        // Tick 0: travels z = 0 -> 10 at y = 65.80 (hits Target A at z = 5, eye y = 65.62 -> local_y = 1.80, within 1.62 +- 0.25 -> HEADSHOT!),
        //         then gravity drops vel.y by -0.20.
        // Tick 1: travels z = 10 -> ~20 while dropping in Y from 65.80 to 65.60 (hits Target B at z = 15, feet y = 64.50, eye y = 66.12 -> local_y = 1.10 -> BODYSHOT at mid-range!),
        //         pierces Target B (pierce 3 -> 2 -> 1), and stops on stone wall at z = 18!
        let bullet_data = BulletData {
            life: 2.0,
            bullet_amount: 1,
            damage: 12.0,
            tracer_count_interval: 1,
            extra_damage: Some(ExtraDamageData {
                armor_ignore: 0.5,
                head_shot_multiplier: 2.0,
                damage_adjust: vec![
                    DistanceDamagePair {
                        distance: DistanceBound::Finite(10.0),
                        damage: 12.0,
                    },
                    DistanceDamagePair {
                        distance: DistanceBound::Infinite,
                        damage: 8.0,
                    },
                ],
            }),
            speed: 200.0,
            gravity: 0.20,
            knockback: 0.2,
            friction: 0.0,
            pierce: 3,
            ignite: None,
            ignite_entity_time: 2,
            explosion: None,
        };

        let spec = BulletSpawnSpec {
            damage_adjust: Vec::new(),
            effective_range: 50.0,
            gun_id: ResourceId::new("tacz", "m24").unwrap(),
            ammo_id: ResourceId::new("tacz", "308").unwrap(),
            bullet_amount: 1,
            speed: 200.0,
            damage: 12.0,
            knockback: 0.2,
            armor_ignore: 0.5,
            head_shot_multiplier: 2.0,
            pierce: 3,
            spread: 0.0,
            is_silenced: false,
            has_silencer: false,
        };

        let launch = ShooterLaunchContext {
            owner_id: Some(1),
            root_vehicle_id: None,
            old_pos: [0.0, 64.15, 0.0],
            pos: [0.0, 64.15, 0.0],
            eye_height: 1.62, // spawn y = 65.77 (cleanly inside Target 10 head [65.37..65.80])
            pitch_deg: 0.0,
            yaw_deg: 0.0,
            shooter_vel: [0.0; 3],
            on_ground: true,
            spread_samples: vec![[0.0; 3]],
            shot_damage_multiplier: 1.0,
            effective_range_override: None,
            is_tracer: true,
            pellet_tracers: None,
        };

        let ids = service.spawn_bullet(
            &launch,
            &spec,
            ResourceId::new("tacz", "m24_display").unwrap(),
            &bullet_data,
        );
        assert_eq!(ids.len(), 1);
        let bid = ids[0];

        let candidates = vec![
            RaycastEntityCandidate {
                entity_id: 10,
                entity_type: Some("minecraft:player".to_owned()),
                pos: [0.0, 64.0, 5.0],
                bbox: Aabb::from_feet_and_size([0.0, 64.0, 5.0], 0.6, 1.8),
                velocity: [0.0; 3],
                eye_height: Some(1.62),
                root_vehicle_id: None,
                is_player: false,
                is_crouching: false,
                is_alive: true,
                is_pickable: true,
            },
            RaycastEntityCandidate {
                entity_id: 20,
                entity_type: Some("minecraft:zombie".to_owned()),
                pos: [0.0, 64.5, 15.0],
                bbox: Aabb::from_feet_and_size([0.0, 64.5, 15.0], 0.6, 1.95),
                velocity: [0.0; 3],
                eye_height: Some(1.74),
                root_vehicle_id: None,
                is_player: false,
                is_crouching: false,
                is_alive: true,
                is_pickable: true,
            },
        ];

        let mut world = IntegratedWorld {
            wall_z: Some(18.0),
            hp: HashMap::from([(10, 20.0), (20, 20.0)]),
            cooldowns: HashMap::new(),
        };
        let mut expl_world = DummyExplosionWorld;

        // Tick 0: Close-range headshot on Target 10 (12.0 * 2.0 = 24.0 > 20.0 HP -> killed!), bullet keeps flying!
        let mut dmg_view = IntegratedWorld {
            wall_z: world.wall_z,
            hp: std::mem::take(&mut world.hp),
            cooldowns: std::mem::take(&mut world.cooldowns),
        };
        let out0 = service.tick_bullet(
            bid,
            false,
            0,
            None,
            &world,
            &candidates,
            &mut dmg_view,
            &mut expl_world,
        );
        assert_eq!(service.active_bullet_count(), 1);
        assert!(out0.iter().any(|o| matches!(
            o,
            BulletImpactOutcome::EntityKill {
                entity_id: 10,
                is_headshot: true,
                amount,
                ..
            } if (*amount - 24.0).abs() < 1e-5
        )));

        // Tick 1: Gravity dropped bullet Y; hits Target 20 at z=15 (> 10m bracket -> 8.0 bodyshot damage) and stops on stone wall at z=18!
        let out1 = service.tick_bullet(
            bid,
            false,
            0,
            None,
            &world,
            &candidates,
            &mut dmg_view,
            &mut expl_world,
        );
        assert_eq!(service.active_bullet_count(), 0, "bullet must despawn after hitting stone wall");
        assert!(out1.iter().any(|o| matches!(
            o,
            BulletImpactOutcome::EntityHurt {
                entity_id: 20,
                is_headshot: false,
                amount,
                ..
            } if (*amount - 8.0).abs() < 1e-5
        )));
        assert!(out1.iter().any(|o| matches!(
            o,
            BulletImpactOutcome::HitBlock { block_id, .. } if block_id == "minecraft:stone"
        )));
    }

    #[test]
    fn explosive_delay_zero_auto_detonates_before_raycast_and_negative_delay_waits_for_impact() {
        use crate::gunpack::gun_data::ExplosionData;

        let mut service = BallisticsService::default();
        let make_data = |delay: f32| BulletData {
            life: 2.0,
            bullet_amount: 1,
            damage: 5.0,
            tracer_count_interval: 1,
            extra_damage: None,
            speed: 200.0,
            gravity: 0.0,
            knockback: 0.0,
            friction: 0.0,
            pierce: 1,
            ignite: None,
            ignite_entity_time: 2,
            explosion: Some(ExplosionData {
                explode: true,
                damage: 40.0,
                radius: 3.0,
                knockback: true,
                destroy_block: false,
                delay,
            }),
        };
        let spec = BulletSpawnSpec {
            gun_id: ResourceId::new("tacz", "rpg7").unwrap(),
            ammo_id: ResourceId::new("tacz", "rpg_rocket").unwrap(),
            bullet_amount: 1,
            speed: 200.0,
            damage: 5.0,
            knockback: 0.0,
            armor_ignore: 0.0,
            head_shot_multiplier: 1.0,
            pierce: 1,
            spread: 0.0,
            damage_adjust: Vec::new(),
            effective_range: 50.0,
            is_silenced: false,
            has_silencer: false,
        };
        let launch = ShooterLaunchContext {
            owner_id: Some(1),
            root_vehicle_id: None,
            old_pos: [0.0, 64.0, 0.0],
            pos: [0.0, 64.0, 0.0],
            eye_height: 1.62,
            pitch_deg: 0.0,
            yaw_deg: 0.0,
            shooter_vel: [0.0; 3],
            on_ground: true,
            spread_samples: vec![[0.0; 3]],
            shot_damage_multiplier: 1.0,
            effective_range_override: None,
            is_tracer: false,
            pellet_tracers: Some(vec![true]),
        };

        let bid_zero = service.spawn_bullet(
            &launch,
            &spec,
            ResourceId::new("tacz", "rpg7_display").unwrap(),
            &make_data(0.0),
        )[0];
        let bid_neg = service.spawn_bullet(
            &launch,
            &spec,
            ResourceId::new("tacz", "rpg7_display").unwrap(),
            &make_data(-1.0),
        )[0];

        assert_eq!(service.get_bullet(bid_zero).unwrap().explosion_delay_ticks, Some(1));
        assert!(service.get_bullet(bid_zero).unwrap().is_tracer);
        assert_eq!(service.get_bullet(bid_neg).unwrap().explosion_delay_ticks, Some(i32::MAX));

        let world = IntegratedWorld {
            wall_z: None,
            hp: HashMap::new(),
            cooldowns: HashMap::new(),
        };
        let mut dmg = IntegratedWorld {
            wall_z: None,
            hp: HashMap::new(),
            cooldowns: HashMap::new(),
        };
        let mut expl = DummyExplosionWorld;

        // Tick 0: delay decrements 1 -> 0; bullet moves from z=0 to z=10 without exploding yet.
        let o0 = service.tick_bullet(bid_zero, false, 0, None, &world, &[], &mut dmg, &mut expl);
        assert!(o0.is_empty());
        assert_eq!(service.get_bullet(bid_zero).unwrap().pos[2], 10.0);

        // Tick 1: fuse detonates BEFORE raycast at pre-step position z=10.0!
        let o1 = service.tick_bullet(bid_zero, false, 0, None, &world, &[], &mut dmg, &mut expl);
        assert!(matches!(
            o1.as_slice(),
            [BulletImpactOutcome::Exploded(r)] if (r.center[2] - 10.0).abs() < 1e-9
        ));
        assert!(service.get_bullet(bid_zero).is_none());
    }
}
