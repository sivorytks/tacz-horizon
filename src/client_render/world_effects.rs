//! World-space tracer beams (`WorldDrawContext::lines`) and muzzle flash timer.

use mod_api::{WorldDepth, WorldDrawContext, WorldLine};

/// A short-lived bullet tracer: a bright streak that travels from `from` to `to`.
#[derive(Clone, Copy, Debug)]
pub struct TracerSegment {
    pub from: [f64; 3],
    pub to: [f64; 3],
    pub color: u32,
    pub age_s: f32,
    pub duration_s: f32,
}

/// Streak length in blocks and travel speed in blocks per second.
const TRACER_LENGTH: f64 = 3.0;
const TRACER_SPEED: f64 = 160.0;

/// Pool of active tracer lines rendered during `render_level_stage`.
#[derive(Clone, Debug, Default)]
pub struct TracerPool {
    pub tracers: Vec<TracerSegment>,
}

impl TracerPool {
    pub fn push(&mut self, from: [f64; 3], to: [f64; 3], color_rgb: u32) {
        if self.tracers.len() >= 128 {
            self.tracers.remove(0);
        }
        let d = [to[0] - from[0], to[1] - from[1], to[2] - from[2]];
        let dist = (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt();
        self.tracers.push(TracerSegment {
            from,
            to,
            color: 0xFF00_0000 | (color_rgb & 0x00FF_FFFF),
            age_s: 0.0,
            duration_s: ((dist + TRACER_LENGTH) / TRACER_SPEED).clamp(0.05, 0.6) as f32,
        });
    }

    /// Ends the newest still-travelling tracer at `hit` (a bullet that struck a block).
    pub fn clip_latest(&mut self, hit: [f64; 3]) {
        if let Some(t) = self.tracers.last_mut() {
            let d = [hit[0] - t.from[0], hit[1] - t.from[1], hit[2] - t.from[2]];
            let dist = (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt();
            t.to = hit;
            t.duration_s = ((dist + TRACER_LENGTH) / TRACER_SPEED).clamp(0.05, 0.6) as f32;
        }
    }

    pub fn tick(&mut self, dt_s: f32) {
        for t in &mut self.tracers {
            t.age_s += dt_s;
        }
        self.tracers.retain(|t| t.age_s < t.duration_s);
    }

    pub fn draw(&self, ctx: &mut dyn WorldDrawContext) {
        if self.tracers.is_empty() {
            return;
        }
        let mut lines = Vec::with_capacity(self.tracers.len());
        for t in &self.tracers {
            let d = [t.to[0] - t.from[0], t.to[1] - t.from[1], t.to[2] - t.from[2]];
            let dist = (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt().max(1e-6);
            let head = (t.age_s as f64 * TRACER_SPEED).min(dist);
            let tail = (head - TRACER_LENGTH).max(0.0);
            if head <= tail {
                continue;
            }
            let at = |m: f64| {
                [
                    t.from[0] + d[0] / dist * m,
                    t.from[1] + d[1] / dist * m,
                    t.from[2] + d[2] / dist * m,
                ]
            };
            lines.push(WorldLine::new(at(tail), at(head), t.color, 2.0, WorldDepth::Tested));
        }
        let _ = ctx.lines(&lines);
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
}
