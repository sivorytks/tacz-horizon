//! Ring buffers for ejected brass shells (max 128) and bullet-hole block decals.

use std::collections::VecDeque;

use mod_api::{WorldDepth, WorldDrawContext, WorldQuad};

pub const MAX_SHELLS: usize = 128;
pub const MAX_BULLET_HOLES: usize = 128;

#[derive(Clone, Copy, Debug)]
pub struct EjectedShell {
    pub pos: [f64; 3],
    pub vel: [f64; 3],
    pub accel: [f64; 3],
    pub remaining_s: f32,
    /// Spin about the vertical axis (radians) and its rate (radians per second).
    pub angle: f32,
    pub spin: f32,
    /// Opaque RGB average of the shell texture.
    pub color: u32,
}

#[derive(Clone, Debug, Default)]
pub struct ShellPool {
    pub shells: VecDeque<EjectedShell>,
}

fn shade(rgb: u32, k: f32) -> u32 {
    let c = |sh: u32| (((rgb >> sh) & 0xFF) as f32 * k).clamp(0.0, 255.0) as u32;
    0xFF00_0000 | (c(16) << 16) | (c(8) << 8) | c(0)
}

impl ShellPool {
    pub fn spawn(&mut self, pos: [f64; 3], vel: [f64; 3], living_time_s: f32) {
        self.spawn_full(pos, vel, [0.0, -10.0, 0.0], living_time_s, 0.0, 0xD4AF37);
    }

    pub fn spawn_full(
        &mut self,
        pos: [f64; 3],
        vel: [f64; 3],
        accel: [f64; 3],
        living_time_s: f32,
        spin: f32,
        color: u32,
    ) {
        if self.shells.len() >= MAX_SHELLS {
            self.shells.pop_front();
        }
        self.shells.push_back(EjectedShell {
            pos,
            vel,
            accel,
            remaining_s: living_time_s.max(0.1),
            angle: 0.0,
            spin,
            color,
        });
    }

    pub fn tick(&mut self, dt_s: f32) {
        let dt = dt_s as f64;
        for s in &mut self.shells {
            for i in 0..3 {
                s.vel[i] += s.accel[i] * dt;
                s.pos[i] += s.vel[i] * dt;
            }
            s.angle += s.spin * dt_s;
            s.remaining_s -= dt_s;
        }
        self.shells.retain(|s| s.remaining_s > 0.0);
    }

    pub fn draw(&self, ctx: &mut dyn WorldDrawContext) {
        let quads = self.quads();
        if !quads.is_empty() {
            let _ = ctx.quads(&quads);
        }
    }

    pub fn quads(&self) -> Vec<WorldQuad> {
        if self.shells.is_empty() {
            return Vec::new();
        }
        let mut quads = Vec::with_capacity(self.shells.len() * 12);
        // Half sizes of a small casing: thin across, longer along its axis.
        let (hw, hl) = (0.005f64, 0.014f64);
        for s in &self.shells {
            let (sn, cs) = (s.angle.sin() as f64, s.angle.cos() as f64);
            let rot = |x: f64, z: f64| [s.pos[0] + x * cs - z * sn, s.pos[2] + x * sn + z * cs];
            let corner = |sx: f64, sy: f64, sz: f64| {
                let [x, z] = rot(sx * hw, sz * hl);
                [x, s.pos[1] + sy * hw, z]
            };
            // faces: (corner indices as signs), shade
            let faces: [([[f64; 3]; 4], f32); 6] = [
                ([[-1., 1., -1.], [-1., 1., 1.], [1., 1., 1.], [1., 1., -1.]], 1.0),
                ([[-1., -1., 1.], [-1., -1., -1.], [1., -1., -1.], [1., -1., 1.]], 0.55),
                ([[-1., 1., 1.], [-1., -1., 1.], [1., -1., 1.], [1., 1., 1.]], 0.8),
                ([[1., 1., -1.], [1., -1., -1.], [-1., -1., -1.], [-1., 1., -1.]], 0.8),
                ([[1., 1., 1.], [1., -1., 1.], [1., -1., -1.], [1., 1., -1.]], 0.7),
                ([[-1., 1., -1.], [-1., -1., -1.], [-1., -1., 1.], [-1., 1., 1.]], 0.7),
            ];
            for (f, k) in faces {
                let c = [
                    corner(f[0][0], f[0][1], f[0][2]),
                    corner(f[1][0], f[1][1], f[1][2]),
                    corner(f[2][0], f[2][1], f[2][2]),
                    corner(f[3][0], f[3][1], f[3][2]),
                ];
                let col = shade(s.color, k);
                quads.push(WorldQuad::new(c, col, WorldDepth::Tested));
                quads.push(WorldQuad::new([c[3], c[2], c[1], c[0]], col, WorldDepth::Tested));
            }
        }
        quads
    }
}

#[derive(Clone, Copy, Debug)]
pub struct BulletHoleDecal {
    pub corners: [[f64; 3]; 4],
    pub remaining_s: f32,
}

#[derive(Clone, Debug, Default)]
pub struct BulletHolePool {
    pub holes: VecDeque<BulletHoleDecal>,
}

impl BulletHolePool {
    pub fn spawn(&mut self, hit_pos: [f64; 3], direction: u8) {
        if self.holes.len() >= MAX_BULLET_HOLES {
            self.holes.pop_front();
        }
        let r = 0.06;
        let eps = 0.01;
        let [x, y, z] = hit_pos;
        let corners = match direction {
            0 => [
                [x - r, y - eps, z + r],
                [x - r, y - eps, z - r],
                [x + r, y - eps, z - r],
                [x + r, y - eps, z + r],
            ],
            1 => [
                [x - r, y + eps, z - r],
                [x - r, y + eps, z + r],
                [x + r, y + eps, z + r],
                [x + r, y + eps, z - r],
            ],
            2 => [
                [x + r, y + r, z - eps],
                [x + r, y - r, z - eps],
                [x - r, y - r, z - eps],
                [x - r, y + r, z - eps],
            ],
            3 => [
                [x - r, y + r, z + eps],
                [x - r, y - r, z + eps],
                [x + r, y - r, z + eps],
                [x + r, y + r, z + eps],
            ],
            4 => [
                [x - eps, y + r, z - r],
                [x - eps, y - r, z - r],
                [x - eps, y - r, z + r],
                [x - eps, y + r, z + r],
            ],
            _ => [
                [x + eps, y + r, z + r],
                [x + eps, y - r, z + r],
                [x + eps, y - r, z - r],
                [x + eps, y + r, z - r],
            ],
        };
        self.holes.push_back(BulletHoleDecal {
            corners,
            remaining_s: 15.0,
        });
    }

    pub fn tick(&mut self, dt_s: f32) {
        for h in &mut self.holes {
            h.remaining_s -= dt_s;
        }
        self.holes.retain(|h| h.remaining_s > 0.0);
    }

    pub fn draw(&self, ctx: &mut dyn WorldDrawContext) {
        let quads = self.quads();
        if !quads.is_empty() {
            let _ = ctx.quads(&quads);
        }
    }

    pub fn quads(&self) -> Vec<WorldQuad> {
        if self.holes.is_empty() {
            return Vec::new();
        }
        // Both windings: the decal must show whichever way the quad's winding faces the camera.
        let mut quads: Vec<WorldQuad> = Vec::with_capacity(self.holes.len() * 2);
        for h in &self.holes {
            let c = h.corners;
            quads.push(WorldQuad::new(c, 0xE0181818, WorldDepth::Tested));
            quads.push(WorldQuad::new([c[3], c[2], c[1], c[0]], 0xE0181818, WorldDepth::Tested));
        }
        quads
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shell_ring_buffer_caps_at_128() {
        let mut pool = ShellPool::default();
        for i in 0..150 {
            pool.spawn([i as f64, 0.0, 0.0], [0.0; 3], 1.0);
        }
        assert_eq!(pool.shells.len(), MAX_SHELLS);
        assert_eq!(pool.shells.front().unwrap().pos[0], 22.0);
    }

    #[test]
    fn bullet_hole_decals_align_to_all_six_block_faces_with_small_radius() {
        let mut pool = BulletHolePool::default();
        for dir in 0..6u8 {
            pool.spawn([1.0, 2.0, 3.0], dir);
        }
        let holes: Vec<_> = pool.holes.iter().collect();
        // Down (0) & Up (1): constant Y plane
        for idx in [0, 1] {
            let ys: Vec<f64> = holes[idx].corners.iter().map(|c| c[1]).collect();
            assert!(ys.windows(2).all(|w| (w[0] - w[1]).abs() < 1e-9));
        }
        // North (2) & South (3): constant Z plane (vertical walls)
        for idx in [2, 3] {
            let zs: Vec<f64> = holes[idx].corners.iter().map(|c| c[2]).collect();
            assert!(zs.windows(2).all(|w| (w[0] - w[1]).abs() < 1e-9));
        }
        // West (4) & East (5): constant X plane (vertical walls)
        for idx in [4, 5] {
            let xs: Vec<f64> = holes[idx].corners.iter().map(|c| c[0]).collect();
            assert!(xs.windows(2).all(|w| (w[0] - w[1]).abs() < 1e-9));
        }
        // Half-size 0.06 -> full span 0.12
        let min_x = holes[2].corners.iter().map(|c| c[0]).fold(f64::INFINITY, f64::min);
        let max_x = holes[2].corners.iter().map(|c| c[0]).fold(f64::NEG_INFINITY, f64::max);
        assert!(((max_x - min_x) - 0.12).abs() < 1e-9);
    }
}


/// Dust puffs where bullets hit blocks (the ammo display's `hit_surface_particles`).
#[derive(Clone, Copy, Debug)]
pub struct DustPuff {
    pub pos: [f64; 3],
    pub vel: [f64; 3],
    pub age: f32,
    pub life: f32,
    pub size: f32,
    pub rgb: u32,
    pub pattern: u32,
}

#[derive(Clone, Debug, Default)]
pub struct DustPool {
    pub puffs: Vec<DustPuff>,
    seed: u64,
}

impl DustPool {
    fn rnd(&mut self) -> f64 {
        if self.seed == 0 {
            self.seed = 0x2545_F491_4F6C_DD1D;
        }
        let mut x = self.seed;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.seed = x;
        (x >> 11) as f64 / (1u64 << 53) as f64
    }

    /// `direction` is the hit face (0 down, 1 up, 2 north, 3 south, 4 west, 5 east).
    pub fn spawn(&mut self, hit: [f64; 3], direction: u8, cfg: &super::display_data::HitSurfaceParticle) {
        let normal: [f64; 3] = match direction {
            0 => [0.0, -1.0, 0.0],
            1 => [0.0, 1.0, 0.0],
            2 => [0.0, 0.0, -1.0],
            3 => [0.0, 0.0, 1.0],
            4 => [-1.0, 0.0, 0.0],
            _ => [1.0, 0.0, 0.0],
        };
        let rgb = cfg
            .color
            .as_deref()
            .and_then(|c| u32::from_str_radix(c.trim_start_matches('#'), 16).ok())
            .unwrap_or(0x8A8175)
            & 0x00FF_FFFF;
        let spread = (cfg.spread_angle as f64).to_radians().tan();
        for _ in 0..cfg.count.clamp(1, 24) {
            if self.puffs.len() >= 256 {
                self.puffs.remove(0);
            }
            let jitter = |s: &mut Self, amp: f64| (s.rnd() * 2.0 - 1.0) * amp;
            let ro = cfg.random_offset as f64;
            let so = cfg.surface_offset as f64;
            let pos = [
                hit[0] + normal[0] * so + jitter(self, ro),
                hit[1] + normal[1] * so + jitter(self, ro),
                hit[2] + normal[2] * so + jitter(self, ro),
            ];
            let ns = cfg.normal_speed as f64 * 20.0; // blocks per tick -> per second
            let rs = cfg.random_speed as f64 * 20.0;
            let vel = [
                normal[0] * ns + jitter(self, rs + ns * spread),
                normal[1] * ns + jitter(self, rs + ns * spread),
                normal[2] * ns + jitter(self, rs + ns * spread),
            ];
            let pattern = (self.rnd() * 65536.0) as u32 | 0x0010;
            let life_k = 0.8 + 0.4 * self.rnd() as f32;
            let size_k = 0.8 + 0.5 * self.rnd() as f32;
            self.puffs.push(DustPuff {
                pos,
                vel,
                age: 0.0,
                life: (cfg.life_time / 20.0) * life_k,
                size: 0.26 * cfg.scale * size_k,
                rgb,
                pattern,
            });
        }
    }

    pub fn tick(&mut self, dt: f32) {
        for p in &mut self.puffs {
            for i in 0..3 {
                p.pos[i] += p.vel[i] * dt as f64;
                p.vel[i] *= (1.0 - 3.0 * dt as f64).max(0.0);
            }
            p.age += dt;
        }
        self.puffs.retain(|p| p.age < p.life);
    }

    /// Camera-facing blobs of small squares (the vanilla cloud sprite is a pixelated blob).
    /// `right` and `up` are the camera's world-space axes.
    pub fn quads(&self, right: [f64; 3], up: [f64; 3]) -> Vec<WorldQuad> {
        let mut out = Vec::with_capacity(self.puffs.len() * 9);
        for p in &self.puffs {
            let t = (p.age / p.life).clamp(0.0, 1.0);
            let alpha = ((1.0 - t * t) * 0.85 * 255.0) as u32;
            let cell = p.size as f64 / 3.0 * (0.7 + 0.6 * t as f64);
            for gy in 0..3i32 {
                for gx in 0..3i32 {
                    let bit = (gy * 3 + gx) as u32;
                    if (p.pattern >> bit) & 1 == 0 && !(gx == 1 && gy == 1) {
                        continue;
                    }
                    let cx = (gx - 1) as f64 * cell;
                    let cy = (gy - 1) as f64 * cell;
                    let c = |sx: f64, sy: f64| {
                        let x = cx + sx * cell * 0.5;
                        let y = cy + sy * cell * 0.5;
                        [
                            p.pos[0] + right[0] * x + up[0] * y,
                            p.pos[1] + right[1] * x + up[1] * y,
                            p.pos[2] + right[2] * x + up[2] * y,
                        ]
                    };
                    out.push(WorldQuad::new(
                        [c(-1.0, 1.0), c(-1.0, -1.0), c(1.0, -1.0), c(1.0, 1.0)],
                        (alpha << 24) | p.rgb,
                        WorldDepth::Tested,
                    ));
                }
            }
        }
        out
    }
}

#[cfg(test)]
mod dust_tests {
    use super::*;
    use crate::client_render::display_data::HitSurfaceParticle;

    #[test]
    fn dust_spawns_quads_and_expires() {
        let cfg = HitSurfaceParticle {
            name: "minecraft:cloud".into(),
            count: 5,
            life_time: 8.0,
            color: Some("#8A8175".into()),
            scale: 0.8,
            surface_offset: 0.045,
            random_offset: 0.018,
            normal_speed: 0.15,
            random_speed: 0.02,
            spread_angle: 15.0,
        };
        let mut pool = DustPool::default();
        pool.spawn([1.0, 2.0, 3.0], 1, &cfg);
        assert_eq!(pool.puffs.len(), 5);
        assert!(pool.puffs.iter().all(|p| p.pos[1] > 2.0), "puffs rise off an upward face");
        assert!(!pool.quads([1.0, 0.0, 0.0], [0.0, 1.0, 0.0]).is_empty());
        pool.tick(1.0);
        assert!(pool.puffs.is_empty());
    }
}
