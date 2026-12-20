//! Server-side lag-compensation ring buffer (`HitboxHelper`) and 3D AABB ray-slab math.

use std::collections::{HashMap, VecDeque};

/// Default maximum latency history window saved on the server (milliseconds) (`OtherConfig.java:34`).
pub const SERVER_HITBOX_LATENCY_MAX_SAVE_MS: i64 = 1_000;

/// Default server hitbox velocity offset multiplier (`OtherConfig.java:30`).
pub const DEFAULT_SERVER_HITBOX_OFFSET: f64 = 3.0;

/// Milliseconds per server tick at 20 TPS.
pub const SERVER_TICK_MS: i64 = 50;

/// Extra `+Y` top expansion added to non-crouching player hitboxes matching TaCZ (`1/16` block).
pub const STANDING_TOP_EXPANSION_Y: f64 = 0.0625;

/// Velocity shift multiplier applied when historical latency rollback is disabled (`-5 * velocity`).
pub const NO_LATENCY_VELOCITY_OFFSET: f64 = -5.0;

/// Additional velocity shift multiplier applied when the target rides a vehicle or target cart (`-2.5 * velocity`).
pub const VEHICLE_VELOCITY_OFFSET: f64 = -2.5;

/// Axis-aligned 3D bounding box (`min <= max` on each axis).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Aabb {
    pub min: [f64; 3],
    pub max: [f64; 3],
}

/// Intersection point of a directed segment `[start, end]` against an [`Aabb`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RayAabbHit {
    pub hit_pos: [f64; 3],
    pub t: f64,
    pub distance_sq: f64,
}

impl Aabb {
    /// Creates an [`Aabb`], normalizing `min` and `max` component-wise.
    #[inline]
    pub fn new(a: [f64; 3], b: [f64; 3]) -> Self {
        Self {
            min: [a[0].min(b[0]), a[1].min(b[1]), a[2].min(b[2])],
            max: [a[0].max(b[0]), a[1].max(b[1]), a[2].max(b[2])],
        }
    }

    /// Builds an entity bounding box from feet position `pos`, `width`, and `height`.
    #[inline]
    pub fn from_feet_and_size(pos: [f64; 3], width: f64, height: f64) -> Self {
        let half_w = 0.5 * width.abs();
        Self::new(
            [pos[0] - half_w, pos[1], pos[2] - half_w],
            [pos[0] + half_w, pos[1] + height.max(0.0), pos[2] + half_w],
        )
    }

    /// Geometric center of the bounding box.
    #[inline]
    pub fn center(&self) -> [f64; 3] {
        [
            0.5 * (self.min[0] + self.max[0]),
            0.5 * (self.min[1] + self.max[1]),
            0.5 * (self.min[2] + self.max[2]),
        ]
    }

    /// Translates the bounding box by `delta`.
    #[inline]
    pub fn offset(&self, delta: [f64; 3]) -> Self {
        Self {
            min: [
                self.min[0] + delta[0],
                self.min[1] + delta[1],
                self.min[2] + delta[2],
            ],
            max: [
                self.max[0] + delta[0],
                self.max[1] + delta[1],
                self.max[2] + delta[2],
            ],
        }
    }

    /// Symmetrically inflates (or deflates) each axis by `(dx, dy, dz)`.
    #[inline]
    pub fn inflate(&self, dx: f64, dy: f64, dz: f64) -> Self {
        Self::new(
            [self.min[0] - dx, self.min[1] - dy, self.min[2] - dz],
            [self.max[0] + dx, self.max[1] + dy, self.max[2] + dz],
        )
    }

    /// Expands the box directionally along `vec` (matching Minecraft `AABB.expandTowards`):
    /// negative components decrease `min`, positive components increase `max`.
    #[inline]
    pub fn expand_towards(&self, vec: [f64; 3]) -> Self {
        let mut min = self.min;
        let mut max = self.max;
        for axis in 0..3 {
            if vec[axis] < 0.0 {
                min[axis] += vec[axis];
            } else if vec[axis] > 0.0 {
                max[axis] += vec[axis];
            }
        }
        Self { min, max }
    }

    /// Returns `true` if `point` lies inside or on the boundary of this [`Aabb`].
    #[inline]
    pub fn contains(&self, point: [f64; 3]) -> bool {
        (0..3).all(|i| point[i] >= self.min[i] && point[i] <= self.max[i])
    }

    /// Clips segment `[start, end]` against this [`Aabb`] using the slab method.
    ///
    /// If `start` is already inside the box, returns a zero-distance hit at `start`.
    pub fn clip_ray(&self, start: [f64; 3], end: [f64; 3]) -> Option<RayAabbHit> {
        if self.contains(start) {
            return Some(RayAabbHit {
                hit_pos: start,
                t: 0.0,
                distance_sq: 0.0,
            });
        }

        let dir = [end[0] - start[0], end[1] - start[1], end[2] - start[2]];
        let mut t_min = 0.0_f64;
        let mut t_max = 1.0_f64;

        for axis in 0..3 {
            if dir[axis].abs() < 1e-12 {
                if start[axis] < self.min[axis] || start[axis] > self.max[axis] {
                    return None;
                }
            } else {
                let inv_d = 1.0 / dir[axis];
                let mut t1 = (self.min[axis] - start[axis]) * inv_d;
                let mut t2 = (self.max[axis] - start[axis]) * inv_d;
                if t1 > t2 {
                    std::mem::swap(&mut t1, &mut t2);
                }
                t_min = t_min.max(t1);
                t_max = t_max.min(t2);
                if t_min > t_max {
                    return None;
                }
            }
        }

        if !(0.0..=1.0).contains(&t_min) {
            return None;
        }

        let hit_pos = [
            start[0] + dir[0] * t_min,
            start[1] + dir[1] * t_min,
            start[2] + dir[2] * t_min,
        ];
        let dx = hit_pos[0] - start[0];
        let dy = hit_pos[1] - start[1];
        let dz = hit_pos[2] - start[2];

        Some(RayAabbHit {
            hit_pos,
            t: t_min,
            distance_sq: dx * dx + dy * dy + dz * dz,
        })
    }
}

/// Per-tick historical snapshot recorded for an entity in [`HitboxHelper`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct HitboxSnapshot {
    pub pos: [f64; 3],
    pub bbox: Aabb,
    pub velocity: [f64; 3],
    pub is_player: bool,
    pub is_crouching: bool,
    pub on_vehicle_or_target: bool,
}

/// Configuration parameters for [`HitboxHelper`] (`SyncConfig` counterparts in TaCZ).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct HitboxHelperConfig {
    /// Enables ring-buffer rollback by shooter ping (`SERVER_HITBOX_LATENCY_FIX`).
    pub latency_fix_enabled: bool,
    /// Maximum historical buffer length in milliseconds (`SERVER_HITBOX_LATENCY_MAX_SAVE_MS`).
    pub max_save_ms: i64,
    /// Directional velocity expansion factor (`SERVER_HITBOX_OFFSET`).
    pub hitbox_offset: f64,
}

impl Default for HitboxHelperConfig {
    fn default() -> Self {
        Self {
            latency_fix_enabled: true,
            max_save_ms: SERVER_HITBOX_LATENCY_MAX_SAVE_MS,
            hitbox_offset: DEFAULT_SERVER_HITBOX_OFFSET,
        }
    }
}

/// Resolved lag-compensated hitbox and corresponding feet position for headshot calculation.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ResolvedHitbox {
    pub bbox: Aabb,
    pub entity_pos: [f64; 3],
}

/// Ring-buffer lag-compensation tracker matching TaCZ `HitboxHelper`.
#[derive(Clone, Debug, Default)]
pub struct HitboxHelper {
    config: HitboxHelperConfig,
    history: HashMap<i64, VecDeque<HitboxSnapshot>>,
}

impl HitboxHelper {
    /// Creates a new [`HitboxHelper`] with the given configuration.
    pub fn new(config: HitboxHelperConfig) -> Self {
        Self {
            config,
            history: HashMap::new(),
        }
    }

    /// Returns the active [`HitboxHelperConfig`].
    #[inline]
    pub fn config(&self) -> HitboxHelperConfig {
        self.config
    }

    /// Updates [`HitboxHelperConfig`] and trims existing ring buffers if `max_save_ms` shrank.
    pub fn set_config(&mut self, config: HitboxHelperConfig) {
        self.config = config;
        let cap = self.max_saved_ticks();
        for ring in self.history.values_mut() {
            while ring.len() > cap {
                ring.pop_front();
            }
        }
    }

    /// Maximum number of tick snapshots retained per entity
    /// (`HitboxHelper.java:18`: `floor(max_save_ms / 1000 * 20 + 0.5)`).
    #[inline]
    pub fn max_saved_ticks(&self) -> usize {
        (((self.config.max_save_ms.max(0) as f64) / 1000.0) * 20.0 + 0.5)
            .floor()
            .max(1.0) as usize
    }

    /// Appends one tick snapshot for `entity_id`, evicting the oldest entry if at capacity.
    pub fn record_tick(&mut self, entity_id: i64, snapshot: HitboxSnapshot) {
        let cap = self.max_saved_ticks();
        let ring = self
            .history
            .entry(entity_id)
            .or_insert_with(|| VecDeque::with_capacity(cap.min(64)));
        while ring.len() >= cap {
            ring.pop_front();
        }
        ring.push_back(snapshot);
    }

    /// Convenience recorder deriving per-tick velocity from the previous recorded position.
    pub fn record_motion(
        &mut self,
        entity_id: i64,
        pos: [f64; 3],
        bbox: Aabb,
        is_player: bool,
        is_crouching: bool,
        on_vehicle_or_target: bool,
    ) {
        let velocity = self
            .history
            .get(&entity_id)
            .and_then(|ring| ring.back())
            .map(|prev| {
                [
                    pos[0] - prev.pos[0],
                    pos[1] - prev.pos[1],
                    pos[2] - prev.pos[2],
                ]
            })
            .unwrap_or([0.0; 3]);

        self.record_tick(
            entity_id,
            HitboxSnapshot {
                pos,
                bbox,
                velocity,
                is_player,
                is_crouching,
                on_vehicle_or_target,
            },
        );
    }

    /// Removes all stored snapshots for `entity_id` (e.g. on player disconnect).
    pub fn remove_entity(&mut self, entity_id: i64) {
        self.history.remove(&entity_id);
    }

    /// Clears all tracked histories.
    pub fn clear(&mut self) {
        self.history.clear();
    }

    /// Converts shooter latency in milliseconds into a tick lookback count clamped to `max_save_ms`
    /// (`HitboxHelper.java:84`: `Mth.floor(ping_ms / 1000.0 * 20.0 + 0.5)`).
    #[inline]
    pub fn ping_ms_to_delay_ticks(&self, shooter_ping_ms: i64) -> usize {
        if shooter_ping_ms <= 0 {
            return 0;
        }
        let clamped_ms = shooter_ping_ms.clamp(0, self.config.max_save_ms.max(0));
        (((clamped_ms as f64) / 1000.0) * 20.0 + 0.5).floor() as usize
    }

    /// Computes the lag-compensated [`ResolvedHitbox`] matching `HitboxHelper.java:80-106`
    /// and `EntityUtil.java:91`:
    ///
    /// - When `latency_fix_enabled`, `current.is_player`, and `shooter_ping_ms > 0`, selects the
    ///   historical snapshot from `delay_ticks` ago in the ring buffer.
    /// - Expands `+Y` by `0.0625` only for non-crouching players.
    /// - Expands directionally along `1.0 * velocity`.
    /// - For players, shifts by `hitbox_offset * velocity` (plus `hitbox_offset / 2 * velocity`
    ///   when riding a vehicle).
    /// - For vehicles or `ITargetEntity`, shifts by `-2.5 * velocity`.
    /// - Always shifts by `-5.0 * velocity`.
    /// - Keeps `entity_pos = current.pos` so headshots match `EntityUtil.java:91`
    ///   (`hitPos.subtract(entity.position())`).
    pub fn resolve_hitbox(
        &self,
        entity_id: i64,
        current: HitboxSnapshot,
        shooter_ping_ms: i64,
    ) -> ResolvedHitbox {
        let base_snap = if self.config.latency_fix_enabled
            && current.is_player
            && shooter_ping_ms > 0
        {
            if let Some(ring) = self.history.get(&entity_id).filter(|r| !r.is_empty()) {
                let delay = self.ping_ms_to_delay_ticks(shooter_ping_ms);
                let latest_idx = ring.len() - 1;
                let idx = latest_idx.saturating_sub(delay);
                ring[idx]
            } else {
                current
            }
        } else {
            current
        };

        let mut bbox = base_snap.bbox;
        let vel = base_snap.velocity;

        if current.is_player && !current.is_crouching {
            bbox = bbox.expand_towards([0.0, STANDING_TOP_EXPANSION_Y, 0.0]);
        }

        // `HitboxHelper.java:91`: expand by `1.0 * vec3`.
        bbox = bbox.expand_towards(vel);

        let mut shift_factor = NO_LATENCY_VELOCITY_OFFSET;
        if current.is_player {
            if current.on_vehicle_or_target {
                shift_factor += self.config.hitbox_offset * 0.5;
            }
            shift_factor += self.config.hitbox_offset;
        }
        if current.on_vehicle_or_target {
            shift_factor += VEHICLE_VELOCITY_OFFSET;
        }

        if shift_factor.abs() > 1e-12 {
            bbox = bbox.offset([
                vel[0] * shift_factor,
                vel[1] * shift_factor,
                vel[2] * shift_factor,
            ]);
        }

        // `EntityUtil.java:91`: headshot local vector is ALWAYS relative to `entity.position()`.
        ResolvedHitbox {
            bbox,
            entity_pos: current.pos,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ring_buffer_rolls_back_hitbox_by_ping_and_evicts_old_ticks() {
        let mut helper = HitboxHelper::new(HitboxHelperConfig {
            latency_fix_enabled: true,
            max_save_ms: 250, // max 5 ticks
            hitbox_offset: 3.0,
        });
        assert_eq!(helper.max_saved_ticks(), 5);
        assert_eq!(HitboxHelperConfig::default().max_save_ms, 1_000);
        assert_eq!(HitboxHelperConfig::default().hitbox_offset, 3.0);

        // Simulate player sprinting along +X by 1.0 block/tick over ticks 0..=6 (7 snapshots -> retains x = 2..=6).
        for tick in 0..=6 {
            let x = tick as f64;
            let pos = [x, 64.0, 0.0];
            let bbox = Aabb::from_feet_and_size(pos, 0.6, 1.8);
            helper.record_motion(101, pos, bbox, true, false, false);
        }

        let current_pos = [6.0, 64.0, 0.0];
        let current = HitboxSnapshot {
            pos: current_pos,
            bbox: Aabb::from_feet_and_size(current_pos, 0.6, 1.8),
            velocity: [1.0, 0.0, 0.0],
            is_player: true,
            is_crouching: false,
            on_vehicle_or_target: false,
        };

        // 150 ms ping = 3 ticks back from x = 6.0 -> historical x = 3.0 (min=2.7, max=3.3),
        // expand_towards(1.0*vel) -> max=4.3, shift (3.0 - 5.0) * 1.0 = -2.0 -> [0.7, 2.3].
        // Headshot reference `entity_pos` stays at `current.pos` (`EntityUtil.java:91`)!
        let resolved_150 = helper.resolve_hitbox(101, current, 150);
        assert!((resolved_150.entity_pos[0] - 6.0).abs() < 1e-9);
        assert!((resolved_150.bbox.min[0] - 0.7).abs() < 1e-9);
        assert!((resolved_150.bbox.max[0] - 2.3).abs() < 1e-9);
        assert!((resolved_150.bbox.max[1] - (64.0 + 1.8 + 0.0625)).abs() < 1e-9);

        // Ping exceeding max_save_ms (900 ms) clamps to oldest retained snapshot (x = 2.0 -> shifted [-0.3, 1.3]).
        let resolved_clamped = helper.resolve_hitbox(101, current, 900);
        assert!((resolved_clamped.bbox.min[0] - (-0.3)).abs() < 1e-9);
    }

    #[test]
    fn crouching_disables_top_expand_and_velocity_offsets_apply_correctly() {
        let helper = HitboxHelper::new(HitboxHelperConfig {
            latency_fix_enabled: false,
            max_save_ms: 1_000,
            hitbox_offset: 3.0,
        });

        let pos = [10.0, 64.0, 0.0];
        let snap = HitboxSnapshot {
            pos,
            bbox: Aabb::from_feet_and_size(pos, 0.6, 1.5),
            velocity: [0.4, 0.0, 0.0],
            is_player: false,
            is_crouching: true,
            on_vehicle_or_target: true,
        };

        // Non-player -> no +0.0625 Y expansion and no `hitbox_offset` shift.
        // expand_towards(+0.4 on X, max_x from 10.3 to 10.7).
        // vehicle (-2.5) + base (-5.0) = -7.5 * 0.4 = -3.0 X shift!
        // `entity_pos` stays at `10.0` per `EntityUtil.java:91`.
        let resolved = helper.resolve_hitbox(55, snap, 100);
        assert!((resolved.bbox.max[1] - (64.0 + 1.5)).abs() < 1e-9);
        assert!((resolved.entity_pos[0] - 10.0).abs() < 1e-9);
        assert!((resolved.bbox.min[0] - (9.7 - 3.0)).abs() < 1e-9);
        assert!((resolved.bbox.max[0] - (10.7 - 3.0)).abs() < 1e-9);

        // Non-crouching non-player ALSO omits +0.0625 (`HitboxHelper.java:89`).
        let standing_mob = HitboxSnapshot {
            is_crouching: false,
            on_vehicle_or_target: false,
            velocity: [0.0; 3],
            ..snap
        };
        let mob_res = helper.resolve_hitbox(56, standing_mob, 0);
        assert!((mob_res.bbox.max[1] - (64.0 + 1.5)).abs() < 1e-9);
    }

    #[test]
    fn ray_aabb_slab_intersection_handles_hit_miss_and_inside_origin() {
        let box_target = Aabb::from_feet_and_size([0.0, 64.0, 5.0], 0.6, 1.8);

        let hit = box_target
            .clip_ray([0.0, 65.0, 0.0], [0.0, 65.0, 10.0])
            .expect("ray should hit center");
        assert!((hit.hit_pos[2] - 4.7).abs() < 1e-9);
        assert!((hit.distance_sq - 4.7_f64.powi(2)).abs() < 1e-9);

        assert!(
            box_target
                .clip_ray([2.0, 65.0, 0.0], [2.0, 65.0, 10.0])
                .is_none()
        );

        let inside = box_target
            .clip_ray([0.0, 65.0, 5.0], [0.0, 65.0, 10.0])
            .expect("inside start must collide immediately");
        assert_eq!(inside.distance_sq, 0.0);
        assert_eq!(inside.hit_pos, [0.0, 65.0, 5.0]);
    }
}
