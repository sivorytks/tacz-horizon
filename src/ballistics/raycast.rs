//! Stepwise ballistic block & entity raycasting (`BlockRayTrace` + `EntityUtil`),
//! `BULLET_IGNORE_BLOCKS` pass-through filtering, vehicle/owner exclusion, and `pierce` sorting.

use std::collections::HashSet;

use crate::ballistics::headshot::{HeadShotAabbRegistry, is_headshot};
use crate::ballistics::hitbox_helper::{Aabb, HitboxHelper, HitboxSnapshot};

/// Maximum number of pass-through block skips per single tick raycast to prevent pathological loops.
pub const MAX_IGNORE_BLOCK_STEPS: usize = 64;

/// Small forward epsilon nudging the ray origin past a skipped pass-through block hit.
const BLOCK_SKIP_EPSILON: f64 = 1e-4;

/// Default TaCZ `#tacz:bullet_ignore` block identifiers that kinetic projectiles pass through.
pub const DEFAULT_BULLET_IGNORE_BLOCKS: &[&str] = &[
    "minecraft:iron_bars",
    "minecraft:chain",
    "minecraft:cobweb",
    "minecraft:vine",
    "minecraft:glow_lichen",
    "minecraft:scaffolding",
    "minecraft:lily_pad",
    "minecraft:sugar_cane",
    "minecraft:short_grass",
    "minecraft:tall_grass",
    "minecraft:fern",
    "minecraft:large_fern",
    "minecraft:dead_bush",
    "minecraft:seagrass",
    "minecraft:tall_seagrass",
    "minecraft:kelp",
    "minecraft:kelp_plant",
    "minecraft:torch",
    "minecraft:wall_torch",
    "minecraft:soul_torch",
    "minecraft:soul_wall_torch",
    "minecraft:redstone_torch",
    "minecraft:redstone_wall_torch",
    "minecraft:tripwire",
    "minecraft:tripwire_hook",
    "minecraft:light",
];

/// Strips `[prop=val,...]` blockstate properties from a serialized block id string.
#[inline]
pub fn strip_block_properties(block_id: &str) -> &str {
    block_id.split('[').next().unwrap_or(block_id)
}

/// Returns `true` if `block_id` matches TaCZ's `data/tacz/tags/block/bullet_ignore.json`
/// (`minecraft:iron_bars`, `#minecraft:fences`, `#minecraft:fence_gates`, `#minecraft:leaves`).
pub fn is_bullet_ignore_tag_member(block_id: &str) -> bool {
    let base = strip_block_properties(block_id);
    base == "minecraft:iron_bars"
        || base.ends_with("_fence")
        || base.ends_with("_fence_gate")
        || base.ends_with("_leaves")
}

/// Matches a block ID (with optional `[props]`) against a TaCZ config entry (`AmmoBlockConfigRead`):
/// supports exact IDs (`minecraft:glass`), bare paths (`glass`), and common glass tags
/// (`#c:glass_blocks`, `#c:glass_panes`, `#forge:glass`, `#forge:glass_panes`).
pub fn matches_block_rule(block_id: &str, rule: &str) -> bool {
    let base = strip_block_properties(block_id);
    let path = base.strip_prefix("minecraft:").unwrap_or(base);
    match rule {
        "#c:glass_blocks" | "#forge:glass" => {
            matches!(path, "glass" | "tinted_glass") || path.ends_with("_stained_glass")
        }
        "#c:glass_panes" | "#forge:glass_panes" => {
            path == "glass_pane" || path.ends_with("_stained_glass_pane")
        }
        other => base == other || (!other.contains(':') && path == other),
    }
}

/// Evaluates `DestroyGlassBlock.java:20-26`: hardness must be in `[0.0, threshold]` and block
/// must match at least one configured `DestroyBlocks` rule.
pub fn can_destroy_block_with_rules(
    block_id: &str,
    hardness: f32,
    hardness_threshold: f32,
    rules: &[&str],
) -> bool {
    if hardness < 0.0 || hardness > hardness_threshold {
        return false;
    }
    rules.iter().any(|r| matches_block_rule(block_id, r))
}

/// Evaluates `AmmoConfig.PASS_THROUGH_BLOCKS`.
pub fn is_pass_through_block(block_id: &str, rules: &[&str]) -> bool {
    rules.iter().any(|r| matches_block_rule(block_id, r))
}

/// Returns `true` if `block_id` is a fragile block destroyed by bullets when `destroy_glass` is
/// enabled (`AmmoConfig.DEFAULT_DESTROY_BLOCKS`: `#c:glass_blocks`, `#c:glass_panes`, plus fragile
/// pots/ice with hardness <= 1.0). Unbreakable blocks are never included.
pub fn is_fragile_destructible_block(block_id: &str) -> bool {
    let base = strip_block_properties(block_id);
    let path = base.strip_prefix("minecraft:").unwrap_or(base);
    matches!(
        path,
        "glass"
            | "tinted_glass"
            | "glass_pane"
            | "flower_pot"
            | "decorated_pot"
            | "ice"
            | "frosted_ice"
    ) || path.ends_with("_stained_glass")
        || path.ends_with("_stained_glass_pane")
        || path.starts_with("potted_")
}

/// Returns `true` when `block_id` is a ceramic pot (selects shatter sound on bullet break).
pub fn is_pot_block(block_id: &str) -> bool {
    let base = strip_block_properties(block_id);
    let path = base.strip_prefix("minecraft:").unwrap_or(base);
    path == "flower_pot" || path == "decorated_pot" || path.starts_with("potted_")
}

/// Configurable set of block IDs ignored during bullet block raycasting (`BULLET_IGNORE_BLOCKS`).
#[derive(Clone, Debug)]
pub struct BulletIgnoreBlocks {
    ignored: HashSet<String>,
    include_tag_defaults: bool,
}

impl Default for BulletIgnoreBlocks {
    fn default() -> Self {
        Self::with_tacz_defaults()
    }
}

impl BulletIgnoreBlocks {
    /// Creates an empty pass-through block set.
    pub fn empty() -> Self {
        Self {
            ignored: HashSet::new(),
            include_tag_defaults: false,
        }
    }

    /// Creates a pass-through block set pre-populated with [`DEFAULT_BULLET_IGNORE_BLOCKS`]
    /// and vanilla `bullet_ignore.json` tag patterns (`fences`, `fence_gates`, `leaves`).
    pub fn with_tacz_defaults() -> Self {
        let ignored = DEFAULT_BULLET_IGNORE_BLOCKS
            .iter()
            .map(|s| (*s).to_owned())
            .collect();
        Self {
            ignored,
            include_tag_defaults: true,
        }
    }

    /// Marks `block_id` as penetrable/ignored by kinetic bullets.
    pub fn insert(&mut self, block_id: impl Into<String>) {
        self.ignored.insert(block_id.into());
    }

    /// Removes `block_id` from the ignored set.
    pub fn remove(&mut self, block_id: &str) -> bool {
        self.ignored.remove(block_id)
    }

    /// Returns `true` if `block_id` is ignored by kinetic bullets.
    #[inline]
    pub fn contains(&self, block_id: &str) -> bool {
        let base = strip_block_properties(block_id);
        self.ignored.contains(base)
            || (self.include_tag_defaults && is_bullet_ignore_tag_member(base))
    }
}

/// Result of a single block clip (`LevelsBackend::level_clip` adapter output).
#[derive(Clone, Debug, PartialEq)]
pub struct BlockRayHit {
    pub block_pos: [i32; 3],
    pub block_id: String,
    pub hit_pos: [f64; 3],
    pub normal: [f64; 3],
    pub distance_sq: f64,
}

/// Read-only world block-clipping interface abstracting `LevelsBackend::level_clip`.
pub trait BlockClipWorld {
    /// Clips `[from, to]` against block colliders, returning the nearest block impact if any.
    fn clip_block(&self, from: [f64; 3], to: [f64; 3]) -> Option<BlockRayHit>;
}

/// Candidate target entity gathered along the bullet's swept AABB (`level_ray_trace_entities` / `level_entities_in`).
#[derive(Clone, Debug, PartialEq)]
pub struct RaycastEntityCandidate {
    pub entity_id: i64,
    pub entity_type: Option<String>,
    pub pos: [f64; 3],
    pub bbox: Aabb,
    pub velocity: [f64; 3],
    pub eye_height: Option<f64>,
    pub root_vehicle_id: Option<i64>,
    pub is_player: bool,
    pub is_crouching: bool,
    pub is_alive: bool,
    pub is_pickable: bool,
}

/// Confirmed projectile impact against an entity along a tick's ray segment.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct EntityRayHitResult {
    pub entity_id: i64,
    pub hit_pos: [f64; 3],
    pub distance_sq: f64,
    pub is_headshot: bool,
}

/// Aggregated outcome of one stepwise ballistic raycast tick (`[start, end]`).
#[derive(Clone, Debug, PartialEq)]
pub struct RaycastStepOutcome {
    /// Ordered entity hits processed on this tick (at most 1 when `pierce <= 1` or `has_explosion`).
    pub entity_hits: Vec<EntityRayHitResult>,
    /// Terminal block impact reached after any pierced entities (if `remaining_pierce > 0`).
    pub block_hit: Option<BlockRayHit>,
    /// Final bullet coordinates at the end of this step (truncated to stop point if stopped).
    pub final_pos: [f64; 3],
    /// Remaining `pierce` budget after processing `entity_hits`.
    pub remaining_pierce: u32,
    /// `true` if the bullet exhausted `pierce`, hit a solid block, or triggered an explosive impact.
    pub bullet_stopped: bool,
}

/// Parameters controlling a single tick's [`trace_ballistic_step`] query.
#[derive(Clone, Copy, Debug)]
pub struct BallisticTraceParams {
    pub start: [f64; 3],
    pub end: [f64; 3],
    pub owner_id: Option<i64>,
    pub shooter_root_vehicle_id: Option<i64>,
    pub shooter_ping_ms: i64,
    pub pierce: u32,
    pub has_explosion: bool,
    pub hitbox_inflate: f64,
}

/// Traces blocks along `[start, end]`, stepping past any block present in `ignore_blocks`.
pub fn clip_blocks_ignoring(
    world: &dyn BlockClipWorld,
    start: [f64; 3],
    end: [f64; 3],
    ignore_blocks: &BulletIgnoreBlocks,
) -> Option<BlockRayHit> {
    let total_vec = [end[0] - start[0], end[1] - start[1], end[2] - start[2]];
    let total_len = (total_vec[0] * total_vec[0]
        + total_vec[1] * total_vec[1]
        + total_vec[2] * total_vec[2])
        .sqrt();
    if total_len <= 1e-12 {
        return None;
    }
    let dir = [
        total_vec[0] / total_len,
        total_vec[1] / total_len,
        total_vec[2] / total_len,
    ];

    let mut current_from = start;
    for _ in 0..MAX_IGNORE_BLOCK_STEPS {
        let hit = world.clip_block(current_from, end)?;
        if !ignore_blocks.contains(&hit.block_id) {
            let dx = hit.hit_pos[0] - start[0];
            let dy = hit.hit_pos[1] - start[1];
            let dz = hit.hit_pos[2] - start[2];
            return Some(BlockRayHit {
                distance_sq: dx * dx + dy * dy + dz * dz,
                ..hit
            });
        }

        // Advance slightly past the ignored block's hit position towards `end`.
        let next_from = [
            hit.hit_pos[0] + dir[0] * BLOCK_SKIP_EPSILON,
            hit.hit_pos[1] + dir[1] * BLOCK_SKIP_EPSILON,
            hit.hit_pos[2] + dir[2] * BLOCK_SKIP_EPSILON,
        ];
        let traveled = ((next_from[0] - start[0]).powi(2)
            + (next_from[1] - start[1]).powi(2)
            + (next_from[2] - start[2]).powi(2))
        .sqrt();
        if traveled >= total_len {
            return None;
        }
        current_from = next_from;
    }

    None
}

/// Performs a full TaCZ ballistic raycast step over `[params.start, params.end]`:
///
/// 1. Clips solid blocks via [`clip_blocks_ignoring`], truncating `effective_end` to the block contact point.
/// 2. Filters entity candidates (alive, pickable, not `owner_id`, not riding `shooter_root_vehicle_id`).
/// 3. Resolves lag-compensated hitboxes through [`HitboxHelper`] and evaluates headshots via [`HeadShotAabbRegistry`].
/// 4. Applies TaCZ `pierce` rules:
///    - When `pierce <= 1` or `has_explosion`, selects only the closest entity hit.
///    - When `pierce > 1`, sorts entity hits by ascending distance and consumes `pierce` sequentially.
pub fn trace_ballistic_step(
    world: &dyn BlockClipWorld,
    ignore_blocks: &BulletIgnoreBlocks,
    candidates: &[RaycastEntityCandidate],
    hitbox_helper: &HitboxHelper,
    headshot_registry: &HeadShotAabbRegistry,
    params: &BallisticTraceParams,
) -> RaycastStepOutcome {
    let raw_block_hit = clip_blocks_ignoring(world, params.start, params.end, ignore_blocks);
    let effective_end = raw_block_hit
        .as_ref()
        .map(|bh| bh.hit_pos)
        .unwrap_or(params.end);

    let max_dist_sq = dist_sq(params.start, effective_end);

    let mut collected_hits: Vec<EntityRayHitResult> = Vec::new();
    for cand in candidates {
        if !cand.is_alive || !cand.is_pickable {
            continue;
        }
        if params.owner_id == Some(cand.entity_id) {
            continue;
        }
        if cand
            .entity_type
            .as_deref()
            .is_some_and(crate::ballistics::damage::is_bullet_damage_ignored_id)
        {
            continue;
        }
        if params.shooter_root_vehicle_id.is_some()
            && cand.root_vehicle_id == params.shooter_root_vehicle_id
        {
            continue;
        }

        // `EntityUtil.java:85`: call `HitboxHelper.getFixedBoundingBox` for ALL entities.
        let is_target = cand.entity_type.as_deref() == Some(crate::props::ENTITY_TARGET_MINECART_ID);
        let resolved = hitbox_helper.resolve_hitbox(
            cand.entity_id,
            HitboxSnapshot {
                pos: cand.pos,
                bbox: cand.bbox,
                velocity: cand.velocity,
                is_player: cand.is_player,
                is_crouching: cand.is_crouching,
                on_vehicle_or_target: cand.root_vehicle_id.is_some() || is_target,
            },
            if cand.is_player {
                params.shooter_ping_ms
            } else {
                0
            },
        );

        let test_box = if params.hitbox_inflate > 0.0 {
            resolved.bbox.inflate(
                params.hitbox_inflate,
                params.hitbox_inflate,
                params.hitbox_inflate,
            )
        } else {
            resolved.bbox
        };

        let Some(ray_hit) = test_box.clip_ray(params.start, effective_end) else {
            continue;
        };
        if ray_hit.distance_sq > max_dist_sq + 1e-9 {
            continue;
        }

        let headshot = is_headshot(
            cand.entity_type.as_deref(),
            resolved.entity_pos,
            cand.eye_height,
            ray_hit.hit_pos,
            headshot_registry,
        );

        collected_hits.push(EntityRayHitResult {
            entity_id: cand.entity_id,
            hit_pos: ray_hit.hit_pos,
            distance_sq: ray_hit.distance_sq,
            is_headshot: headshot,
        });
    }

    // Sort all hits by ascending distance from `params.start` (tie-breaking by entity_id for determinism).
    collected_hits.sort_by(|a, b| {
        a.distance_sq
            .total_cmp(&b.distance_sq)
            .then_with(|| a.entity_id.cmp(&b.entity_id))
    });

    // Deduplicate multiple hits on the same entity within a single tick step, keeping the closest.
    let mut unique_hits: Vec<EntityRayHitResult> = Vec::with_capacity(collected_hits.len());
    let mut seen_ids: HashSet<i64> = HashSet::with_capacity(collected_hits.len());
    for hit in collected_hits {
        if seen_ids.insert(hit.entity_id) {
            unique_hits.push(hit);
        }
    }

    let initial_pierce = params.pierce.max(1);

    if initial_pierce <= 1 || params.has_explosion {
        if let Some(closest) = unique_hits.first().copied() {
            return RaycastStepOutcome {
                entity_hits: vec![closest],
                block_hit: None,
                final_pos: closest.hit_pos,
                remaining_pierce: 0,
                bullet_stopped: true,
            };
        }
        if let Some(bh) = raw_block_hit {
            let stop_pos = bh.hit_pos;
            return RaycastStepOutcome {
                entity_hits: Vec::new(),
                block_hit: Some(bh),
                final_pos: stop_pos,
                remaining_pierce: initial_pierce,
                bullet_stopped: true,
            };
        }
        return RaycastStepOutcome {
            entity_hits: Vec::new(),
            block_hit: None,
            final_pos: params.end,
            remaining_pierce: initial_pierce,
            bullet_stopped: false,
        };
    }

    // Multi-pierce path (`pierce > 1` and `!has_explosion`).
    let mut remaining_pierce = initial_pierce;
    let mut accepted: Vec<EntityRayHitResult> = Vec::new();
    for hit in unique_hits {
        if remaining_pierce == 0 {
            break;
        }
        accepted.push(hit);
        remaining_pierce -= 1;
    }

    if remaining_pierce == 0 {
        let stop_pos = accepted
            .last()
            .map(|h| h.hit_pos)
            .unwrap_or(effective_end);
        return RaycastStepOutcome {
            entity_hits: accepted,
            block_hit: None,
            final_pos: stop_pos,
            remaining_pierce: 0,
            bullet_stopped: true,
        };
    }

    if let Some(bh) = raw_block_hit {
        let stop_pos = bh.hit_pos;
        return RaycastStepOutcome {
            entity_hits: accepted,
            block_hit: Some(bh),
            final_pos: stop_pos,
            remaining_pierce,
            bullet_stopped: true,
        };
    }

    RaycastStepOutcome {
        entity_hits: accepted,
        block_hit: None,
        final_pos: params.end,
        remaining_pierce,
        bullet_stopped: false,
    }
}

#[inline]
fn dist_sq(a: [f64; 3], b: [f64; 3]) -> f64 {
    let dx = b[0] - a[0];
    let dy = b[1] - a[1];
    let dz = b[2] - a[2];
    dx * dx + dy * dy + dz * dz
}

#[cfg(test)]
mod tests {
    use super::*;

    struct SlabBlock {
        aabb: Aabb,
        block_pos: [i32; 3],
        block_id: String,
    }

    struct MockBlockWorld {
        blocks: Vec<SlabBlock>,
    }

    impl BlockClipWorld for MockBlockWorld {
        fn clip_block(&self, from: [f64; 3], to: [f64; 3]) -> Option<BlockRayHit> {
            self.blocks
                .iter()
                .filter_map(|b| {
                    let hit = b.aabb.clip_ray(from, to)?;
                    // Only count entry hits (avoid re-hitting a block whose interior `from` already nudged into if thin).
                    if b.aabb.contains(from) {
                        return None;
                    }
                    Some(BlockRayHit {
                        block_pos: b.block_pos,
                        block_id: b.block_id.clone(),
                        hit_pos: hit.hit_pos,
                        normal: [0.0, 0.0, -1.0],
                        distance_sq: hit.distance_sq,
                    })
                })
                .min_by(|a, b| a.distance_sq.total_cmp(&b.distance_sq))
        }
    }

    fn make_mob(id: i64, z: f64, vehicle: Option<i64>) -> RaycastEntityCandidate {
        let pos = [0.0, 64.0, z];
        RaycastEntityCandidate {
            entity_id: id,
            entity_type: Some("minecraft:zombie".to_owned()),
            pos,
            bbox: Aabb::from_feet_and_size(pos, 0.6, 1.95),
            velocity: [0.0; 3],
            eye_height: Some(1.74),
            root_vehicle_id: vehicle,
            is_player: false,
            is_crouching: false,
            is_alive: true,
            is_pickable: true,
        }
    }

    #[test]
    fn skips_bullet_ignore_blocks_stops_at_solid_wall_and_shields_entities_behind() {
        let world = MockBlockWorld {
            blocks: vec![
                SlabBlock {
                    aabb: Aabb::new([-1.0, 64.0, 2.0], [1.0, 66.0, 2.1]),
                    block_pos: [0, 65, 2],
                    block_id: "minecraft:iron_bars".to_owned(),
                },
                SlabBlock {
                    aabb: Aabb::new([-1.0, 64.0, 4.0], [1.0, 66.0, 4.1]),
                    block_pos: [0, 65, 4],
                    block_id: "minecraft:cobweb".to_owned(),
                },
                SlabBlock {
                    aabb: Aabb::new([-1.0, 64.0, 7.0], [1.0, 66.0, 8.0]),
                    block_pos: [0, 65, 7],
                    block_id: "minecraft:stone".to_owned(),
                },
            ],
        };
        let ignore = BulletIgnoreBlocks::with_tacz_defaults();
        let hitbox_helper = HitboxHelper::default();
        let hs_reg = HeadShotAabbRegistry::new();

        // Mob 1 at z=5 (in front of stone wall), Mob 2 at z=9 (behind stone wall).
        let candidates = vec![make_mob(10, 5.0, None), make_mob(20, 9.0, None)];

        let outcome = trace_ballistic_step(
            &world,
            &ignore,
            &candidates,
            &hitbox_helper,
            &hs_reg,
            &BallisticTraceParams {
                start: [0.0, 65.74, 0.0], // exact zombie eye height -> headshot!
                end: [0.0, 65.74, 12.0],
                owner_id: Some(1),
                shooter_root_vehicle_id: None,
                shooter_ping_ms: 0,
                pierce: 3,
                has_explosion: false,
                hitbox_inflate: 0.0,
            },
        );

        assert_eq!(outcome.entity_hits.len(), 1);
        assert_eq!(outcome.entity_hits[0].entity_id, 10);
        assert!(outcome.entity_hits[0].is_headshot);
        assert_eq!(outcome.remaining_pierce, 2);
        assert!(outcome.bullet_stopped);
        let bh = outcome.block_hit.expect("must stop on stone behind mob 10");
        assert_eq!(bh.block_id, "minecraft:stone");
        assert!((outcome.final_pos[2] - 7.0).abs() < 1e-6);
    }

    #[test]
    fn sorts_entities_by_distance_decrements_pierce_and_excludes_shooter_and_vehicle_mates() {
        let world = MockBlockWorld { blocks: Vec::new() };
        let ignore = BulletIgnoreBlocks::with_tacz_defaults();
        let hitbox_helper = HitboxHelper::default();
        let hs_reg = HeadShotAabbRegistry::new();

        // Unsorted order: shooter (1), vehicle passenger (2), far mob (30 at z=9), near mob (10 at z=3), mid mob (20 at z=6).
        let candidates = vec![
            make_mob(1, 1.0, Some(999)),
            make_mob(2, 2.0, Some(999)),
            make_mob(30, 9.0, None),
            make_mob(10, 3.0, None),
            make_mob(20, 6.0, None),
        ];

        // Pierce = 2 -> hits 10 (z=3) then 20 (z=6), stops at 20 without reaching 30 (z=9)!
        let out_p2 = trace_ballistic_step(
            &world,
            &ignore,
            &candidates,
            &hitbox_helper,
            &hs_reg,
            &BallisticTraceParams {
                start: [0.0, 65.0, 0.0],
                end: [0.0, 65.0, 12.0],
                owner_id: Some(1),
                shooter_root_vehicle_id: Some(999),
                shooter_ping_ms: 0,
                pierce: 2,
                has_explosion: false,
                hitbox_inflate: 0.0,
            },
        );

        let hit_ids: Vec<i64> = out_p2.entity_hits.iter().map(|h| h.entity_id).collect();
        assert_eq!(hit_ids, vec![10, 20]);
        assert_eq!(out_p2.remaining_pierce, 0);
        assert!(out_p2.bullet_stopped);
        assert!((out_p2.final_pos[2] - 5.7).abs() < 1e-6);

        // Explosive projectile ignores pierce=5 and stops on the very first entity (10).
        let out_expl = trace_ballistic_step(
            &world,
            &ignore,
            &candidates,
            &hitbox_helper,
            &hs_reg,
            &BallisticTraceParams {
                start: [0.0, 65.0, 0.0],
                end: [0.0, 65.0, 12.0],
                owner_id: Some(1),
                shooter_root_vehicle_id: Some(999),
                shooter_ping_ms: 0,
                pierce: 5,
                has_explosion: true,
                hitbox_inflate: 0.0,
            },
        );
        assert_eq!(out_expl.entity_hits.len(), 1);
        assert_eq!(out_expl.entity_hits[0].entity_id, 10);
        assert!(out_expl.bullet_stopped);

        // Pierce = 5 without explosion pierces all 3 valid mobs and continues flying (`bullet_stopped = false`, `remaining_pierce = 2`).
        let out_p5 = trace_ballistic_step(
            &world,
            &ignore,
            &candidates,
            &hitbox_helper,
            &hs_reg,
            &BallisticTraceParams {
                start: [0.0, 65.0, 0.0],
                end: [0.0, 65.0, 12.0],
                owner_id: Some(1),
                shooter_root_vehicle_id: Some(999),
                shooter_ping_ms: 0,
                pierce: 5,
                has_explosion: false,
                hitbox_inflate: 0.0,
            },
        );
        let hit_ids_p5: Vec<i64> = out_p5.entity_hits.iter().map(|h| h.entity_id).collect();
        assert_eq!(hit_ids_p5, vec![10, 20, 30]);
        assert_eq!(out_p5.remaining_pierce, 2);
        assert!(!out_p5.bullet_stopped);
        assert_eq!(out_p5.final_pos, [0.0, 65.0, 12.0]);
    }

    #[test]
    fn bullet_ignore_matches_vanilla_tags_and_blockstate_properties() {
        let ignore = BulletIgnoreBlocks::with_tacz_defaults();
        assert!(ignore.contains("minecraft:iron_bars[east=true,north=false]"));
        assert!(ignore.contains("minecraft:oak_fence[west=true]"));
        assert!(ignore.contains("minecraft:birch_fence_gate[open=false]"));
        assert!(ignore.contains("minecraft:spruce_leaves[persistent=true]"));
        assert!(!ignore.contains("minecraft:stone"));
        assert!(!ignore.contains("minecraft:glass"));
    }

    #[test]
    fn fragile_block_matcher_covers_glass_and_pots_but_not_solid_stone() {
        assert!(is_fragile_destructible_block("minecraft:glass"));
        assert!(is_fragile_destructible_block("minecraft:tinted_glass"));
        assert!(is_fragile_destructible_block("minecraft:glass_pane[east=true]"));
        assert!(is_fragile_destructible_block("minecraft:red_stained_glass"));
        assert!(is_fragile_destructible_block("minecraft:blue_stained_glass_pane[north=true]"));
        assert!(is_fragile_destructible_block("minecraft:flower_pot"));
        assert!(is_fragile_destructible_block("minecraft:potted_oak_sapling"));
        assert!(is_fragile_destructible_block("minecraft:decorated_pot[facing=north]"));
        assert!(is_fragile_destructible_block("minecraft:ice"));
        assert!(is_pot_block("minecraft:decorated_pot[facing=south]"));
        assert!(!is_pot_block("minecraft:glass"));
        assert!(!is_fragile_destructible_block("minecraft:stone"));
        assert!(!is_fragile_destructible_block("minecraft:obsidian"));
        assert!(!is_fragile_destructible_block("minecraft:bedrock"));
        // Configurable `DestroyBlocks` / `PassThroughBlocks` + hardness threshold (`DestroyGlassBlock.java:20-26`).
        let rules = crate::config::DEFAULT_DESTROY_BLOCKS;
        assert!(can_destroy_block_with_rules("minecraft:glass", 0.3, 1.0, rules));
        assert!(can_destroy_block_with_rules("minecraft:red_stained_glass_pane[north=true]", 0.3, 1.0, rules));
        assert!(!can_destroy_block_with_rules("minecraft:glass", 1.5, 1.0, rules));
        assert!(!can_destroy_block_with_rules("minecraft:glass", -1.0, 1.0, rules));
        assert!(!can_destroy_block_with_rules("minecraft:ice", 0.5, 1.0, rules));
        assert!(is_pass_through_block("minecraft:iron_bars", &["minecraft:iron_bars"]));
        assert!(!is_pass_through_block("minecraft:stone", &["minecraft:iron_bars"]));
    }
}
