//! Projectile explosion simulation (`ProjectileExplosion`):
//! `16x16x16` boundary shell ray marching for block destruction, `15-point` AABB occlusion
//! exposure sampling, radial damage falloff, mandatory i-frames reset, and knockback impulses.

use std::collections::HashSet;

use crate::ballistics::hitbox_helper::Aabb;
use crate::gunpack::gun_data::ExplosionData;

/// Resolution of the outer cube ray-marching grid (`16x16x16`).
pub const EXPLOSION_CUBE_GRID: usize = 16;

/// Number of occlusion sample rays cast from explosion center to each target AABB (`8` corners + `6` face centers + `1` center).
pub const OCCLUSION_POINT_COUNT: usize = 15;

/// Ray-march step length in blocks along each `16x16x16` shell direction.
pub const EXPLOSION_RAY_STEP: f64 = 0.3;

/// Base ray intensity attenuation per `0.3`-block step (`0.3 * 0.75`).
pub const EXPLOSION_STEP_ATTENUATION: f32 = 0.22500001;

/// Damage type identifier used for explosive projectile blasts.
pub const DAMAGE_TYPE_EXPLOSION: &str = "minecraft:player_explosion";

/// Entity candidate within the blast query box of [`execute_projectile_explosion`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ExplosionEntityCandidate {
    pub entity_id: i64,
    pub pos: [f64; 3],
    pub eye_pos: [f64; 3],
    pub bbox: Aabb,
    pub immune_to_explosion: bool,
    /// `ProjectileExplosion.java:175`: non-living entities use direct Euclidean distance
    /// without 15-point occlusion sampling.
    pub is_living: bool,
}

/// World interaction backend for [`execute_projectile_explosion`].
pub trait ExplosionWorldBackend {
    /// Returns `Some(blast_resistance)` if `block_pos` is non-air, or `None` for air.
    fn block_blast_resistance(&self, block_pos: [i32; 3], radius: f32) -> Option<f32>;

    /// Optional level random float `[0, 1)` matching `level.random.nextFloat()` (`ProjectileExplosion.java:113`).
    fn next_random_float(&self) -> Option<f32> {
        None
    }

    /// Returns `true` if a solid block occludes the line of sight `[from, to]`.
    fn has_block_occlusion(&self, from: [f64; 3], to: [f64; 3]) -> bool;

    /// Collects entities intersecting `[min, max]`.
    fn entities_in_aabb(&self, min: [f64; 3], max: [f64; 3]) -> Vec<ExplosionEntityCandidate>;

    /// Destroys the collected block positions (`LevelsBackendMut::level_explosion_destroy_blocks`).
    fn destroy_blocks(&mut self, center: [f64; 3], radius: f32, blocks: &[[i32; 3]]);

    /// Resets target i-frames (`entity_set_damage_cooldown_time(target, 0)`) prior to explosion hurt.
    fn reset_damage_cooldown(&mut self, target_id: i64);

    /// Applies explosion damage to `target_id`.
    fn hurt_explosion_entity(
        &mut self,
        target_id: i64,
        damage_type: &str,
        amount: f32,
        bullet_id: Option<u64>,
        shooter_id: Option<i64>,
    ) -> bool;

    /// Adds knockback velocity impulse `delta_vel` to `target_id`.
    fn add_entity_impulse(&mut self, target_id: i64, delta_vel: [f64; 3]);
}

/// Summary of blocks destroyed and entities damaged by [`execute_projectile_explosion`].
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ExplosionReport {
    pub center: [f64; 3],
    pub radius: f32,
    pub destroyed_blocks: Vec<[i32; 3]>,
    pub damaged_entities: Vec<(i64, f32)>,
}

/// Generates all `1352` normalized direction vectors on the outer shell of a `16x16x16` grid.
pub fn generate_16x16x16_shell_rays() -> Vec<[f64; 3]> {
    let last = EXPLOSION_CUBE_GRID - 1;
    let mut dirs = Vec::with_capacity(1352);
    for j in 0..EXPLOSION_CUBE_GRID {
        for k in 0..EXPLOSION_CUBE_GRID {
            for l in 0..EXPLOSION_CUBE_GRID {
                if j == 0 || j == last || k == 0 || k == last || l == 0 || l == last {
                    let dx = (j as f64 / last as f64) * 2.0 - 1.0;
                    let dy = (k as f64 / last as f64) * 2.0 - 1.0;
                    let dz = (l as f64 / last as f64) * 2.0 - 1.0;
                    let len = (dx * dx + dy * dy + dz * dz).sqrt();
                    if len > 1e-12 {
                        dirs.push([dx / len, dy / len, dz / len]);
                    }
                }
            }
        }
    }
    dirs
}

/// Generates the 15 fixed occlusion sample points on `bbox`:
/// 8 corners + 6 face centers + 1 geometric center (`15` total).
pub fn sample_15_occlusion_points(bbox: &Aabb) -> [[f64; 3]; OCCLUSION_POINT_COUNT] {
    let [x0, y0, z0] = bbox.min;
    let [x1, y1, z1] = bbox.max;
    let [cx, cy, cz] = bbox.center();

    [
        // 8 corners
        [x0, y0, z0],
        [x1, y0, z0],
        [x0, y1, z0],
        [x1, y1, z0],
        [x0, y0, z1],
        [x1, y0, z1],
        [x0, y1, z1],
        [x1, y1, z1],
        // 6 face centers
        [x0, cy, cz],
        [x1, cy, cz],
        [cx, y0, cz],
        [cx, y1, cz],
        [cx, cy, z0],
        [cx, cy, z1],
        // 1 center
        [cx, cy, cz],
    ]
}

/// Computes the 15-point line-of-sight exposure fraction `∈ [0.0, 1.0]` from `center` to `bbox`.
pub fn compute_15_point_exposure(
    world: &dyn ExplosionWorldBackend,
    center: [f64; 3],
    bbox: &Aabb,
) -> f32 {
    let points = sample_15_occlusion_points(bbox);
    let mut visible = 0usize;
    for pt in points {
        if !world.has_block_occlusion(center, pt) {
            visible += 1;
        }
    }
    (visible as f32) / (OCCLUSION_POINT_COUNT as f32)
}

/// Distance from `center` to the closest of the 15 sample points that no block hides.
pub fn nearest_visible_distance(
    world: &dyn ExplosionWorldBackend,
    center: [f64; 3],
    bbox: &Aabb,
) -> Option<f64> {
    sample_15_occlusion_points(bbox)
        .into_iter()
        .filter(|p| !world.has_block_occlusion(center, *p))
        .map(|p| (0..3).map(|i| (p[i] - center[i]).powi(2)).sum::<f64>().sqrt())
        .min_by(f64::total_cmp)
}

/// Collects destructible block coordinates via `16x16x16` boundary shell ray marching.
pub fn collect_affected_blocks(
    world: &dyn ExplosionWorldBackend,
    center: [f64; 3],
    radius: f32,
) -> Vec<[i32; 3]> {
    if radius <= 0.0 {
        return Vec::new();
    }

    let mut visited: HashSet<[i32; 3]> = HashSet::new();
    // Vanilla scales each ray by `0.7 + random * 0.6`.
    let mut rng = center.iter().fold(0x9E37_79B9_7F4A_7C15_u64, |h, v| (h ^ v.to_bits()).wrapping_mul(0x100_0000_01B3)) | 1;
    for dir in generate_16x16x16_shell_rays() {
        let rand = world.next_random_float().unwrap_or_else(|| {
            rng ^= rng << 13;
            rng ^= rng >> 7;
            rng ^= rng << 17;
            (rng >> 40) as f32 / (1u64 << 24) as f32
        });
        let mut intensity = radius * (0.7 + rand * 0.6);
        let mut px = center[0];
        let mut py = center[1];
        let mut pz = center[2];

        while intensity > 0.0 {
            let block_pos = [px.floor() as i32, py.floor() as i32, pz.floor() as i32];
            if let Some(resistance) = world.block_blast_resistance(block_pos, radius) {
                intensity -= (resistance + 0.3) * 0.3;
                if intensity > 0.0 {
                    visited.insert(block_pos);
                }
            }
            px += dir[0] * EXPLOSION_RAY_STEP;
            py += dir[1] * EXPLOSION_RAY_STEP;
            pz += dir[2] * EXPLOSION_RAY_STEP;
            intensity -= EXPLOSION_STEP_ATTENUATION;
        }
    }

    let mut out: Vec<[i32; 3]> = visited.into_iter().collect();
    out.sort_unstable();
    out
}

/// Executes TaCZ `ProjectileExplosion` at `center` (`ProjectileExplosion.java:93-238`,
/// `ExplodeUtil.java:33-34`):
///
/// 1. If `spec.destroy_block`, collects `toBlow` blocks via `16x16x16` shell rays (WITHOUT destroying yet).
/// 2. Queries entities within `radius + 1`, evaluates occlusion against intact blocks (15-point for living,
///    direct distance for non-living), resets i-frames **only** for `direct_hit_entity_id`
///    (`EntityKineticBullet.java:427-437`), applies scaled blast damage, and adds optional knockback.
/// 3. Finally calls `world.destroy_blocks` (`finalizeExplosion`).
pub fn execute_projectile_explosion(
    world: &mut dyn ExplosionWorldBackend,
    center: [f64; 3],
    spec: &ExplosionData,
    bullet_id: Option<u64>,
    shooter_id: Option<i64>,
    direct_hit_entity_id: Option<i64>,
) -> ExplosionReport {
    if !spec.explode || !spec.radius.is_finite() || spec.radius <= 0.0 {
        return ExplosionReport {
            center,
            radius: 0.0,
            destroyed_blocks: Vec::new(),
            damaged_entities: Vec::new(),
        };
    }

    let blocks_to_destroy = if spec.destroy_block {
        collect_affected_blocks(world, center, spec.radius)
    } else {
        Vec::new()
    };

    // TaCZ `ProjectileExplosion`: query box is `radius + 1`, and damage fraction is `1 - d / radius`.
    // Entity occlusion runs against the INTACT world BEFORE `destroy_blocks` (`finalizeExplosion`).
    let r = spec.radius as f64;
    let q = r + 1.0;
    let query_min = [center[0] - q, center[1] - q, center[2] - q];
    let query_max = [center[0] + q, center[1] + q, center[2] + q];
    let entities = world.entities_in_aabb(query_min, query_max);
    let power = spec.damage.max(0.0) as f64;

    let mut damaged_entities = Vec::new();
    for ent in entities {
        if ent.immune_to_explosion {
            continue;
        }
        let (nearest, target) = if ent.is_living {
            let Some(d) = nearest_visible_distance(world, center, &ent.bbox) else {
                continue;
            };
            (d, ent.bbox.center())
        } else {
            let d = (0..3)
                .map(|i| (ent.pos[i] - center[i]).powi(2))
                .sum::<f64>()
                .sqrt();
            (d, ent.eye_pos)
        };
        if nearest > r {
            continue;
        }
        let fraction = 1.0 - nearest / r;
        let damage = (power * fraction) as f32;

        if damage > 1e-4 {
            // Only the directly impacted entity gets i-frames reset (`EntityKineticBullet.java:428`).
            if direct_hit_entity_id == Some(ent.entity_id) {
                world.reset_damage_cooldown(ent.entity_id);
            }
            if world.hurt_explosion_entity(
                ent.entity_id,
                DAMAGE_TYPE_EXPLOSION,
                damage,
                bullet_id,
                shooter_id,
            ) {
                damaged_entities.push((ent.entity_id, damage));
            }
        }

        if spec.knockback && fraction > 0.0 {
            let k: [f64; 3] = std::array::from_fn(|i| target[i] - center[i]);
            let len = (k[0] * k[0] + k[1] * k[1] + k[2] * k[2]).sqrt();
            if len > 1e-9 {
                let scale = fraction * power * (r * 2.0) / 500.0 / len;
                world.add_entity_impulse(ent.entity_id, k.map(|v| v * scale));
            }
        }
    }

    if !blocks_to_destroy.is_empty() {
        world.destroy_blocks(center, spec.radius, &blocks_to_destroy);
    }

    ExplosionReport {
        center,
        radius: spec.radius,
        destroyed_blocks: blocks_to_destroy,
        damaged_entities,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct MockExplosionWorld {
        wall_aabb: Option<Aabb>,
        destructible_resistance: Option<f32>,
        entities: Vec<ExplosionEntityCandidate>,
        cooldown_resets: Vec<i64>,
        hurts: Vec<(i64, f32)>,
        impulses: Vec<(i64, [f64; 3])>,
        destroyed_count: usize,
    }

    impl ExplosionWorldBackend for MockExplosionWorld {
        fn block_blast_resistance(&self, block_pos: [i32; 3], _radius: f32) -> Option<f32> {
            // Solid floor at y <= 63
            if block_pos[1] <= 63 {
                self.destructible_resistance
            } else {
                None
            }
        }

        fn has_block_occlusion(&self, from: [f64; 3], to: [f64; 3]) -> bool {
            self.wall_aabb
                .as_ref()
                .and_then(|w| w.clip_ray(from, to))
                .is_some()
        }

        fn entities_in_aabb(&self, _min: [f64; 3], _max: [f64; 3]) -> Vec<ExplosionEntityCandidate> {
            self.entities.clone()
        }

        fn destroy_blocks(&mut self, _center: [f64; 3], _radius: f32, blocks: &[[i32; 3]]) {
            self.destroyed_count += blocks.len();
        }

        fn reset_damage_cooldown(&mut self, target_id: i64) {
            self.cooldown_resets.push(target_id);
        }

        fn hurt_explosion_entity(
            &mut self,
            target_id: i64,
            _damage_type: &str,
            amount: f32,
            _bullet_id: Option<u64>,
            _shooter_id: Option<i64>,
        ) -> bool {
            self.hurts.push((target_id, amount));
            true
        }

        fn add_entity_impulse(&mut self, target_id: i64, delta_vel: [f64; 3]) {
            self.impulses.push((target_id, delta_vel));
        }
    }

    #[test]
    fn shell_ray_grid_has_1352_unit_rays_and_15_point_occlusion_handles_cover() {
        let rays = generate_16x16x16_shell_rays();
        assert_eq!(rays.len(), 16 * 16 * 16 - 14 * 14 * 14);
        for r in &rays {
            let norm = (r[0] * r[0] + r[1] * r[1] + r[2] * r[2]).sqrt();
            assert!((norm - 1.0).abs() < 1e-9);
        }

        let target_box = Aabb::from_feet_and_size([0.0, 64.0, 4.0], 0.6, 1.8);
        let center = [0.0, 64.9, 0.0];

        // Open air -> 15/15 = 1.0
        let open_world = MockExplosionWorld {
            wall_aabb: None,
            destructible_resistance: None,
            entities: Vec::new(),
            cooldown_resets: Vec::new(),
            hurts: Vec::new(),
            impulses: Vec::new(),
            destroyed_count: 0,
        };
        assert!((compute_15_point_exposure(&open_world, center, &target_box) - 1.0).abs() < 1e-6);

        // Waist-high cover wall blocking lower half (y in 64.0..=64.95 at z=2.0) -> partial occlusion!
        let half_cover_world = MockExplosionWorld {
            wall_aabb: Some(Aabb::new([-2.0, 63.0, 1.8], [2.0, 64.95, 2.2])),
            ..open_world
        };
        let partial = compute_15_point_exposure(&half_cover_world, center, &target_box);
        assert!(partial > 0.0 && partial < 1.0);

        // Full blast shield wall -> 0/15 = 0.0
        let full_cover_world = MockExplosionWorld {
            wall_aabb: Some(Aabb::new([-5.0, 60.0, 1.8], [5.0, 70.0, 2.2])),
            ..half_cover_world
        };
        assert_eq!(compute_15_point_exposure(&full_cover_world, center, &target_box), 0.0);
    }

    #[test]
    fn projectile_explosion_resets_iframes_scales_damage_applies_knockback_and_destroys_blocks() {
        let near_pos = [0.0, 64.0, 2.0];
        let near_box = Aabb::from_feet_and_size(near_pos, 0.6, 1.8); // center at [0.0, 64.9, 2.0], dist = 2.0 from [0.0, 64.9, 0.0]

        let mut world = MockExplosionWorld {
            wall_aabb: None,
            destructible_resistance: Some(0.5),
            entities: vec![ExplosionEntityCandidate {
                entity_id: 77,
                pos: near_pos,
                eye_pos: [0.0, 65.62, 2.0],
                bbox: near_box,
                immune_to_explosion: false,
                is_living: true,
            }],
            cooldown_resets: Vec::new(),
            hurts: Vec::new(),
            impulses: Vec::new(),
            destroyed_count: 0,
        };

        let spec = ExplosionData {
            explode: true,
            damage: 80.0,
            radius: 4.0,
            knockback: true,
            destroy_block: true,
            delay: 0.0,
        };

        let report =
            execute_projectile_explosion(&mut world, [0.0, 64.9, 0.0], &spec, Some(10), Some(1), Some(77));
        assert_eq!(world.cooldown_resets, vec![77]);
        assert_eq!(report.damaged_entities.len(), 1);
        // Nearest visible sample is the front face centre, 1.7 away: 80 * (1 - 1.7 / 4) = 46.
        assert!((report.damaged_entities[0].1 - 46.0).abs() < 1e-4);
        assert_eq!(world.impulses.len(), 1);
        assert!(world.impulses[0].1[2] > 0.0);
        assert!(!report.destroyed_blocks.is_empty());
        assert_eq!(world.destroyed_count, report.destroyed_blocks.len());
    }

    #[test]
    fn occlusion_runs_before_block_destruction_and_only_direct_hit_resets_iframes() {
        struct OrderedMock {
            wall_destroyed: std::cell::Cell<bool>,
            events: Vec<String>,
        }
        impl ExplosionWorldBackend for OrderedMock {
            fn block_blast_resistance(&self, pos: [i32; 3], _radius: f32) -> Option<f32> {
                if pos[2] == 1 { Some(0.1) } else { None }
            }
            fn has_block_occlusion(&self, from: [f64; 3], to: [f64; 3]) -> bool {
                // Wall blocks line of sight until `destroy_blocks` runs!
                if self.wall_destroyed.get() {
                    return false;
                }
                Aabb::new([-5.0, 60.0, 1.0], [5.0, 70.0, 2.0])
                    .clip_ray(from, to)
                    .is_some()
            }
            fn entities_in_aabb(&self, _min: [f64; 3], _max: [f64; 3]) -> Vec<ExplosionEntityCandidate> {
                vec![
                    ExplosionEntityCandidate {
                        entity_id: 1,
                        pos: [0.0, 64.0, 0.5],
                        eye_pos: [0.0, 65.6, 0.5],
                        bbox: Aabb::from_feet_and_size([0.0, 64.0, 0.5], 0.6, 1.8),
                        immune_to_explosion: false,
                        is_living: true,
                    },
                    ExplosionEntityCandidate {
                        entity_id: 2,
                        pos: [0.0, 64.0, 0.7],
                        eye_pos: [0.0, 65.6, 0.7],
                        bbox: Aabb::from_feet_and_size([0.0, 64.0, 0.7], 0.6, 1.8),
                        immune_to_explosion: false,
                        is_living: true,
                    },
                    // Behind wall at z=3 -> MUST be shielded because wall isn't destroyed yet!
                    ExplosionEntityCandidate {
                        entity_id: 3,
                        pos: [0.0, 64.0, 3.0],
                        eye_pos: [0.0, 65.6, 3.0],
                        bbox: Aabb::from_feet_and_size([0.0, 64.0, 3.0], 0.6, 1.8),
                        immune_to_explosion: false,
                        is_living: true,
                    },
                    // Non-living entity at z=2.5 uses direct distance without occlusion check.
                    ExplosionEntityCandidate {
                        entity_id: 4,
                        pos: [0.0, 64.9, 2.5],
                        eye_pos: [0.0, 64.9, 2.5],
                        bbox: Aabb::from_feet_and_size([0.0, 64.4, 2.5], 0.5, 0.5),
                        immune_to_explosion: false,
                        is_living: false,
                    },
                ]
            }
            fn destroy_blocks(&mut self, _center: [f64; 3], _radius: f32, _blocks: &[[i32; 3]]) {
                self.wall_destroyed.set(true);
                self.events.push("destroy".to_owned());
            }
            fn reset_damage_cooldown(&mut self, target_id: i64) {
                self.events.push(format!("reset:{target_id}"));
            }
            fn hurt_explosion_entity(
                &mut self,
                target_id: i64,
                _damage_type: &str,
                _amount: f32,
                _bullet_id: Option<u64>,
                _shooter_id: Option<i64>,
            ) -> bool {
                self.events.push(format!("hurt:{target_id}"));
                true
            }
            fn add_entity_impulse(&mut self, _target_id: i64, _delta_vel: [f64; 3]) {}
        }

        let mut world = OrderedMock {
            wall_destroyed: std::cell::Cell::new(false),
            events: Vec::new(),
        };
        let spec = ExplosionData {
            explode: true,
            damage: 50.0,
            radius: 4.0,
            knockback: false,
            destroy_block: true,
            delay: 0.0,
        };
        let report =
            execute_projectile_explosion(&mut world, [0.0, 64.9, 0.0], &spec, Some(1), Some(9), Some(1));
        let damaged_ids: Vec<i64> = report.damaged_entities.iter().map(|(id, _)| *id).collect();
        assert_eq!(damaged_ids, vec![1, 2, 4], "wall must shield living entity 3");
        assert_eq!(
            world.events,
            vec!["reset:1", "hurt:1", "hurt:2", "hurt:4", "destroy"],
            "only direct hit 1 resets i-frames and blocks break AFTER entity hurts"
        );
    }
}
