//! World-space tracer beams (`WorldDrawContext::lines`) and muzzle flash timer.

use mod_api::{WorldDepth, WorldDrawContext, WorldLine};

/// A short-lived bullet tracer: a bright streak that travels from `from` to `to`
/// matching TaCZ `EntityBulletRenderer.java:79-143`.
#[derive(Clone, Copy, Debug)]
pub struct TracerSegment {
    pub eye_origin: [f64; 3],
    pub from: [f64; 3],
    pub to: [f64; 3],
    pub color: u32,
    pub age_s: f32,
    pub duration_s: f32,
    pub speed_bps: f64,
    pub gravity_per_tick: f64,
    pub tracer_size: f32,
    pub is_first_person: bool,
}

/// Default streak length fallback and speed (blocks per second) when no gun data is supplied.
const TRACER_LENGTH: f64 = 3.0;
const TRACER_SPEED: f64 = 160.0;
/// `EntityBulletRenderer.java:123`: tracer appears after 5 ticks (0.25 s) or > 2.0 blocks from eye.
pub const TRACER_DELAY_S: f32 = 0.25;
pub const TRACER_DELAY_DIST: f64 = 2.0;

/// Pool of active tracer lines rendered during `render_level_stage`.
#[derive(Clone, Debug, Default)]
pub struct TracerPool {
    pub tracers: Vec<TracerSegment>,
}

impl TracerPool {
    pub fn push(&mut self, from: [f64; 3], to: [f64; 3], color_rgb: u32) {
        self.push_tacz(from, from, to, color_rgb, TRACER_SPEED, 0.0, 1.0, true);
    }

    #[allow(clippy::too_many_arguments)]
    pub fn push_tacz(
        &mut self,
        eye_origin: [f64; 3],
        from: [f64; 3],
        to: [f64; 3],
        color_rgb: u32,
        speed_bps: f64,
        gravity_per_tick: f64,
        tracer_size: f32,
        is_first_person: bool,
    ) {
        if self.tracers.len() >= 128 {
            self.tracers.remove(0);
        }
        let speed = speed_bps.max(1.0);
        let d = [to[0] - from[0], to[1] - from[1], to[2] - from[2]];
        let dist = (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt();
        let speed_bpt = speed / 20.0;
        let max_len = (0.85 * speed_bpt).max(TRACER_LENGTH * 0.25);
        self.tracers.push(TracerSegment {
            eye_origin,
            from,
            to,
            color: 0xFF00_0000 | (color_rgb & 0x00FF_FFFF),
            age_s: 0.0,
            duration_s: ((dist + max_len) / speed).clamp(0.05, 1.2) as f32,
            speed_bps: speed,
            gravity_per_tick: gravity_per_tick.max(0.0),
            tracer_size: tracer_size.max(0.1),
            is_first_person,
        });
    }

    /// Ends the newest still-travelling tracer at `hit` (a bullet that struck a block).
    pub fn clip_latest(&mut self, hit: [f64; 3]) {
        if let Some(t) = self.tracers.last_mut() {
            let d = [hit[0] - t.from[0], hit[1] - t.from[1], hit[2] - t.from[2]];
            let dist = (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt();
            let speed_bpt = t.speed_bps / 20.0;
            let max_len = (0.85 * speed_bpt).max(TRACER_LENGTH * 0.25);
            t.to = hit;
            t.duration_s = ((dist + max_len) / t.speed_bps).clamp(0.05, 1.2) as f32;
        }
    }

    pub fn tick(&mut self, dt_s: f32) {
        for t in &mut self.tracers {
            t.age_s += dt_s;
        }
        self.tracers.retain(|t| t.age_s < t.duration_s);
    }

    /// Computes `[tail, head, width]` for a single tracer segment matching
    /// `EntityBulletRenderer.java:88-136`. Returns `None` during spawn delay.
    pub fn sample_segment(t: &TracerSegment) -> Option<([f64; 3], [f64; 3], f32)> {
        let d = [t.to[0] - t.eye_origin[0], t.to[1] - t.eye_origin[1], t.to[2] - t.eye_origin[2]];
        let dist = (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt().max(1e-6);
        let head = (t.age_s as f64 * t.speed_bps).min(dist);
        if t.age_s < TRACER_DELAY_S && head <= TRACER_DELAY_DIST {
            return None;
        }
        let speed_bpt = t.speed_bps / 20.0;
        let seg_len = (0.85 * speed_bpt).min(head * 0.8);
        let tail = (head - seg_len).max(0.0);
        if head <= tail {
            return None;
        }
        let y_drop_base = if t.is_first_person { 0.0 } else { -0.2 };
        let at = |m: f64| {
            let t_ticks = (m / speed_bpt).max(0.0);
            let grav_drop = -0.5 * t.gravity_per_tick * t_ticks * t_ticks;
            let ray_pt = [
                t.eye_origin[0] + d[0] / dist * m,
                t.eye_origin[1] + d[1] / dist * m + y_drop_base + grav_drop,
                t.eye_origin[2] + d[2] / dist * m,
            ];
            let muzzle_pt = [
                t.from[0] + d[0] / dist * m,
                t.from[1] + d[1] / dist * m + y_drop_base + grav_drop,
                t.from[2] + d[2] / dist * m,
            ];
            tracer_muzzle_blend(muzzle_pt, ray_pt, m)
        };
        let dist_scale = (head / 3.5).max(1.0) as f32;
        let width = (2.0 * t.tracer_size * dist_scale).clamp(0.5, 16.0);
        Some((at(tail), at(head), width))
    }

    pub fn draw(&self, ctx: &mut dyn WorldDrawContext) {
        if self.tracers.is_empty() {
            return;
        }
        let mut lines = Vec::with_capacity(self.tracers.len());
        for t in &self.tracers {
            if let Some((tail, head, width)) = Self::sample_segment(t) {
                lines.push(WorldLine::new(tail, head, t.color, width, WorldDepth::Tested));
            }
        }
        if !lines.is_empty() {
            let _ = ctx.lines(&lines);
        }
    }
}

/// Computes the interpolated tracer start offset from muzzle toward eye ray over 50 blocks.
pub fn tracer_muzzle_blend(muzzle_pos: [f64; 3], eye_pos: [f64; 3], distance: f64) -> [f64; 3] {
    let alpha = (distance / 50.0).clamp(0.0, 1.0);
    [
        muzzle_pos[0] + (eye_pos[0] - muzzle_pos[0]) * alpha,
        muzzle_pos[1] + (eye_pos[1] - muzzle_pos[1]) * alpha,
        muzzle_pos[2] + (eye_pos[2] - muzzle_pos[2]) * alpha,
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tracer_muzzle_blend_converges_by_50_blocks() {
        let p = tracer_muzzle_blend([1.0, 2.0, 3.0], [0.0, 2.0, 3.0], 50.0);
        assert!((p[0] - 0.0).abs() < 1e-6);
    }

    #[test]
    fn tracer_spawn_delay_and_length_cap_match_entity_bullet_renderer() {
        let mut pool = TracerPool::default();
        pool.push_tacz(
            [0.0, 1.6, 0.0],
            [0.2, 1.5, 0.7],
            [0.0, 1.6, 60.0],
            0xFFCC66,
            200.0, // 10 bpt
            0.02,
            1.5,
            true,
        );
        // Right after spawn (age 0, head 0) -> suppressed by delay.
        assert!(TracerPool::sample_segment(&pool.tracers[0]).is_none());
        // After 0.1s (head = 20m > 2m) -> visible, blends from muzzle toward eye, drops by gravity.
        pool.tick(0.1);
        let (tail, head, width) = TracerPool::sample_segment(&pool.tracers[0]).unwrap();
        let dx = head[0] - tail[0];
        let dy = head[1] - tail[1];
        let dz = head[2] - tail[2];
        let len = (dx * dx + dy * dy + dz * dz).sqrt();
        // `0.85 * 10 bpt = 8.5` blocks max length!
        assert!((len - 8.5).abs() < 0.2, "expected ~8.5m tracer length, got {len}");
        assert!(head[1] < 1.6, "expected gravity drop along flight path");
        assert!(width > 2.0, "expected distance + tracer_size width scaling");
    }
}
