//! Ring buffers for ejected brass shells (world + first-person hand space) and bullet-hole decals.

use std::collections::VecDeque;
use std::sync::Arc;

use mod_api::{BlockEntityDrawContext, PipelineQuad, WorldDepth, WorldDrawContext, WorldQuad};

use super::bedrock_geo::{BakedGeoModel, to_horizon_pos};
use super::display_data::ShellDisplay;

pub const MAX_SHELLS: usize = 128;
/// `ShellRender.java:39`: `SHELL_QUEUE.size() > 128` polls first, keeping up to 129 shells.
pub const MAX_HAND_SHELLS: usize = 129;
/// `HitBlockEffectHandler.java:23`: max squared hearing distance (`64^2 = 4096.0`) for impact step sound.
pub const HIT_BLOCK_STEP_SOUND_MAX_DIST_SQ: f64 = 4096.0;
/// `HitBlockEffectHandler.java:50`: volume multiplier for block impact step sounds.
pub const HIT_BLOCK_STEP_SOUND_VOLUME_MULT: f32 = 0.6;

/// `HitSurfaceParticleSpawner.java:37-44`: exact default particle burst parameters.
pub const MAX_BLOCK_PARTICLE_COUNT: usize = 32;
pub const MAX_DISPLAY_PARTICLE_COUNT_PER_HIT: usize = 64;
pub const DEFAULT_HIT_SURFACE_OFFSET: f32 = 0.03;
pub const DEFAULT_HIT_RANDOM_OFFSET: f32 = 0.01;
pub const DEFAULT_BLOCK_PARTICLE_COUNT: usize = 3;
pub const DEFAULT_BLOCK_NORMAL_SPEED: f32 = 0.14;
pub const DEFAULT_BLOCK_RANDOM_SPEED: f32 = 0.015;
pub const DEFAULT_BLOCK_SPREAD_ANGLE_DEG: f32 = 30.0;

/// `BulletHoleParticle.java:91`: surface offset range `0.005..=0.010`.
#[inline]
pub fn bullet_hole_surface_offset(seed: u8) -> f64 {
    0.005 + (seed as f64 / 64.0) * 0.005
}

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

fn shade_rgb(rgb: u32, k: f32) -> u32 {
    let c = |sh: u32| (((rgb >> sh) & 0xFF) as f32 * k).clamp(0.0, 255.0) as u32;
    (c(16) << 16) | (c(8) << 8) | c(0)
}

fn shade(rgb: u32, k: f32) -> u32 {
    0xFF00_0000 | shade_rgb(rgb, k)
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
        let mut quads = Vec::new();
        self.fill_quads(&mut quads);
        quads
    }

    pub fn fill_quads(&self, quads: &mut Vec<WorldQuad>) {
        if self.shells.is_empty() {
            return;
        }
        quads.reserve(self.shells.len() * 12);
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
    }
}

/// First-person ejected casing rendered inside `Hooks::render_hand` via `BlockEntityDrawContext`,
/// matching TaCZ `ShellRender` kinematics and 3-axis spin.
#[derive(Clone, Debug)]
pub struct HandEjectedShell {
    /// Column-major 4x4 hand-space matrix captured at the `shell`/`shell1` bone
    /// (already includes `VIEWMODEL_DEPTH_SCALE`).
    pub pose: [f32; 16],
    /// Initial velocity (`initial_velocity + rand[0,1) * random_velocity`) in blocks/sec
    /// in Horizon hand space (`+X` right, `+Y` up, `+Z` back toward camera).
    pub v0: [f32; 3],
    /// Linear acceleration in blocks/sec^2 (e.g. `[0.0, -20.0, 0.0]`).
    pub accel: [f32; 3],
    /// 3-axis spin rate in degrees/sec (`[rx, ry, rz]`).
    pub ang_vel: [f32; 3],
    pub age_s: f32,
    pub living_time_s: f32,
    /// 0xRRGGBB brass/copper/hull average RGB color.
    pub color: u32,
    /// Optional baked Bedrock `geo_models/shell/*.json`; falls back to a 2-part 3D brass casing.
    pub model: Option<Arc<BakedGeoModel>>,
    /// Optional sprite identifier for textured shell models; falls back to `block/white_concrete`.
    pub sprite: Option<String>,
}

/// Pool of active first-person ejected casings (capped at [`MAX_HAND_SHELLS`]).
#[derive(Clone, Debug, Default)]
pub struct HandShellPool {
    pub shells: VecDeque<HandEjectedShell>,
    rng_state: u64,
}

fn draw_baked_shell_bone(
    draw: &mut dyn BlockEntityDrawContext,
    model: &BakedGeoModel,
    bone_idx: usize,
    sprite: &str,
    textured: bool,
    color: u32,
) {
    let bone = &model.bones[bone_idx];
    let pivot_blk = to_horizon_pos(bone.pivot);
    let [bx, by, bz] = bone.bind_rotation;
    let has_rot = bx.abs() > 1e-4 || by.abs() > 1e-4 || bz.abs() > 1e-4;
    if has_rot {
        draw.push();
        if bz.abs() > 1e-4 {
            draw.rotate_about([0.0, 0.0, 1.0], bz, pivot_blk);
        }
        if by.abs() > 1e-4 {
            draw.rotate_about([0.0, 1.0, 0.0], -by, pivot_blk);
        }
        if bx.abs() > 1e-4 {
            draw.rotate_about([1.0, 0.0, 0.0], -bx, pivot_blk);
        }
    }
    for face in &bone.faces {
        if textured {
            let _ = draw.quad(sprite, face.corners, face.uv, 0xFFFFFF);
        } else {
            let k = match face.dir {
                "up" => 1.05,
                "east" | "west" => 0.90,
                "south" => 0.78,
                "down" => 0.68,
                "north" => 0.45,
                _ => 0.85,
            };
            let _ = draw.quad(sprite, face.corners, [0.0, 0.0, 16.0, 16.0], shade_rgb(color, k));
        }
    }
    for &child in &bone.children {
        draw_baked_shell_bone(draw, model, child, sprite, textured, color);
    }
    if has_rot {
        draw.pop();
    }
}

fn emit_hand_box(
    draw: &mut dyn BlockEntityDrawContext,
    sprite: &str,
    min: [f32; 3],
    max: [f32; 3],
    tints: [u32; 6],
) {
    let [x0, y0, z0] = min;
    let [x1, y1, z1] = max;
    let uv = [0.0, 0.0, 16.0, 16.0];
    // Outward CCW faces in Horizon right-handed space (+X right, +Y up, +Z back):
    // 0: -Z (north/front), 1: +Z (south/rear), 2: +X (right), 3: -X (left), 4: +Y (top), 5: -Y (bottom).
    let faces: [([[f32; 3]; 4], u32); 6] = [
        ([[x1, y1, z0], [x1, y0, z0], [x0, y0, z0], [x0, y1, z0]], tints[0]),
        ([[x0, y1, z1], [x0, y0, z1], [x1, y0, z1], [x1, y1, z1]], tints[1]),
        ([[x1, y1, z1], [x1, y0, z1], [x1, y0, z0], [x1, y1, z0]], tints[2]),
        ([[x0, y1, z0], [x0, y0, z0], [x0, y0, z1], [x0, y1, z1]], tints[3]),
        ([[x0, y1, z0], [x0, y1, z1], [x1, y1, z1], [x1, y1, z0]], tints[4]),
        ([[x0, y0, z1], [x0, y0, z0], [x1, y0, z0], [x1, y0, z1]], tints[5]),
    ];
    for (corners, tint) in faces {
        let _ = draw.quad(sprite, corners, uv, tint);
    }
}

fn draw_procedural_hand_shell(draw: &mut dyn BlockEntityDrawContext, sprite: &str, color: u32) {
    // Part 1: main brass body (hw = 0.017, hl = 0.044; z in [-0.044, 0.036] flush against extractor rim).
    let body_hw = 0.017f32;
    let body_tints = [
        shade_rgb(color, 0.40), // -Z mouth lip
        shade_rgb(color, 0.72), // +Z rear join
        shade_rgb(color, 0.92), // +X side
        shade_rgb(color, 0.92), // -X side
        shade_rgb(color, 1.05), // +Y top glint
        shade_rgb(color, 0.68), // -Y underside
    ];
    emit_hand_box(
        draw,
        sprite,
        [-body_hw, -body_hw, -0.044],
        [body_hw, body_hw, 0.036],
        body_tints,
    );

    // Part 2: slightly wider extractor rim (hw = 0.020, z in [0.036..0.048]).
    let rim_hw = 0.020f32;
    let rim_tints = [
        shade_rgb(color, 0.75), // -Z step
        shade_rgb(color, 0.70), // +Z primer base
        shade_rgb(color, 0.85), // +X
        shade_rgb(color, 0.85), // -X
        shade_rgb(color, 1.00), // +Y
        shade_rgb(color, 0.62), // -Y
    ];
    emit_hand_box(
        draw,
        sprite,
        [-rim_hw, -rim_hw, 0.036],
        [rim_hw, rim_hw, 0.048],
        rim_tints,
    );

    // Part 3: dark hollow mouth cap at z = -0.0443 inset inside the brass rim.
    let cap_hw = 0.011f32;
    let cap_z = -0.0443f32;
    let _ = draw.quad(
        sprite,
        [
            [cap_hw, cap_hw, cap_z],
            [cap_hw, -cap_hw, cap_z],
            [-cap_hw, -cap_hw, cap_z],
            [-cap_hw, cap_hw, cap_z],
        ],
        [0.0, 0.0, 16.0, 16.0],
        0x1A1612,
    );
}

impl HandShellPool {
    fn next_unit(&mut self) -> f32 {
        if self.rng_state == 0 {
            self.rng_state = 0x9E37_79B9_7F4A_7C15;
        }
        let mut x = self.rng_state;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.rng_state = x;
        ((x >> 40) as f32) / ((1u64 << 24) as f32)
    }

    pub fn spawn(
        &mut self,
        pose: [f32; 16],
        cfg: &ShellDisplay,
        color: u32,
        model: Option<Arc<BakedGeoModel>>,
    ) {
        while self.shells.len() >= MAX_HAND_SHELLS {
            self.shells.pop_front();
        }
        let v0 = [
            cfg.initial_velocity[0] + self.next_unit() * cfg.random_velocity[0],
            cfg.initial_velocity[1] + self.next_unit() * cfg.random_velocity[1],
            cfg.initial_velocity[2] + self.next_unit() * cfg.random_velocity[2],
        ];
        // Match `ShellRender.java:70-124`: keep exact configured acceleration and living time.
        self.shells.push_back(HandEjectedShell {
            pose,
            v0,
            accel: cfg.acceleration,
            ang_vel: cfg.angular_velocity,
            age_s: 0.0,
            living_time_s: cfg.living_time.max(0.0),
            color: color & 0x00FF_FFFF,
            model,
            sprite: None,
        });
    }

    pub fn tick(&mut self, dt_s: f32) {
        let dt = dt_s.max(0.0);
        for s in &mut self.shells {
            s.age_s += dt;
        }
        self.shells.retain(|s| s.age_s < s.living_time_s);
    }

    pub fn clear(&mut self) {
        self.shells.clear();
    }

    pub fn draw(&self, draw: &mut dyn BlockEntityDrawContext, depth_scale: f32) {
        if self.shells.is_empty() {
            return;
        }
        for s in &self.shells {
            let origin = [s.pose[12], s.pose[13], s.pose[14]];
            let t = s.age_s;
            let lx = s.v0[0] * t + 0.5 * s.accel[0] * t * t;
            let ly = s.v0[1] * t + 0.5 * s.accel[1] * t * t;
            let lz = s.v0[2] * t + 0.5 * s.accel[2] * t * t;
            // Transform displacement by full 3x3 column-major basis of `s.pose` (`ShellRender.java:109-117`).
            let dx = s.pose[0] * lx + s.pose[4] * ly + s.pose[8] * lz;
            let dy = s.pose[1] * lx + s.pose[5] * ly + s.pose[9] * lz;
            let dz = s.pose[2] * lx + s.pose[6] * ly + s.pose[10] * lz;

            draw.push();
            draw.translate([origin[0] + dx, origin[1] + dy, origin[2] + dz]);
            draw.scale([depth_scale, depth_scale, depth_scale]);
            draw.rotate_about([1.0, 0.0, 0.0], -s.ang_vel[0] * t, [0.0; 3]);
            draw.rotate_about([0.0, 1.0, 0.0], -s.ang_vel[1] * t, [0.0; 3]);
            draw.rotate_about([0.0, 0.0, 1.0], s.ang_vel[2] * t, [0.0; 3]);

            let sprite = s.sprite.as_deref().unwrap_or("block/white_concrete");
            let textured = s.sprite.is_some();
            if let Some(baked) = s.model.as_deref()
                && let Some(center) = baked.center
            {
                draw.translate([-center[0], -center[1], -center[2]]);
                for &root in &baked.root_bones {
                    draw_baked_shell_bone(draw, baked, root, sprite, textured, s.color);
                }
            } else {
                draw_procedural_hand_shell(draw, sprite, s.color);
            }

            draw.pop();
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct BulletHoleDecal {
    pub corners: [[f64; 3]; 4],
    pub normal: [f64; 3],
    pub seed: u8,
    pub age_s: f32,
    pub life_s: f32,
    pub remaining_s: f32,
    pub hot_rgb: u32,
}

#[derive(Clone, Debug, Default)]
pub struct BulletHolePool {
    pub holes: VecDeque<BulletHoleDecal>,
    pub seq: u64,
}

impl BulletHolePool {
    pub fn spawn(&mut self, hit_pos: [f64; 3], direction: u8) {
        self.spawn_colored(hit_pos, direction, 0xFF2E14);
    }

    pub fn spawn_colored(&mut self, hit_pos: [f64; 3], direction: u8, hot_rgb: u32) {
        if self.holes.len() >= MAX_BULLET_HOLES {
            self.holes.pop_front();
        }
        // Match `BulletHoleParticle.java:67`: `quadSize = 0.05F` -> total width `0.10`.
        let r = 0.05;
        let seed = (self.seq % 64) as u8;
        let eps = bullet_hole_surface_offset(seed);
        // Match `BulletHoleParticle.java:105-108`: `life + rand(life / 2)` (`20..30s`).
        let life_s = 20.0 + ((self.seq.wrapping_mul(1103515245).wrapping_add(12345) >> 16) % 1000) as f32 / 100.0;
        self.seq = self.seq.wrapping_add(1);
        let normal: [f64; 3] = match direction {
            0 => [0.0, -1.0, 0.0],
            1 => [0.0, 1.0, 0.0],
            2 => [0.0, 0.0, -1.0],
            3 => [0.0, 0.0, 1.0],
            4 => [-1.0, 0.0, 0.0],
            _ => [1.0, 0.0, 0.0],
        };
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
            normal,
            seed,
            age_s: 0.0,
            life_s,
            remaining_s: life_s,
            hot_rgb: hot_rgb & 0x00FF_FFFF,
        });
    }

    pub fn tick(&mut self, dt_s: f32) {
        for h in &mut self.holes {
            h.age_s += dt_s;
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

    /// Emits exactly one [`PipelineQuad`] per bullet hole for `tacz:bullet_hole` WGSL shader.
    pub fn pipeline_quads(&self) -> Vec<PipelineQuad> {
        let mut out = Vec::new();
        self.fill_pipeline_quads(&mut out);
        out
    }

    pub fn fill_pipeline_quads(&self, out: &mut Vec<PipelineQuad>) {
        if self.holes.is_empty() {
            return;
        }
        out.reserve(self.holes.len());
        for h in &self.holes {
            let seed = h.seed as f32;
            let uv = [
                [seed + 0.01, 0.0],
                [seed + 0.01, 1.0],
                [seed + 0.99, 1.0],
                [seed + 0.99, 0.0],
            ];
            let heat = (1.0 - h.age_s / 1.5).clamp(0.0, 1.0);
            let fade_window = (h.life_s * 0.02).max(0.05);
            let alpha = (h.remaining_s / fade_window).clamp(0.0, 1.0);
            let a = (alpha * 255.0).round().clamp(0.0, 255.0) as u32;
            let (er, eg, eb) = if heat > 0.0 {
                let base_r = (((h.hot_rgb >> 16) & 0xFF).max(245)) as f32;
                let base_g = (((h.hot_rgb >> 8) & 0xFF).min(90)) as f32;
                let base_b = ((h.hot_rgb & 0xFF).min(30)) as f32;
                (
                    (base_r * heat).round().clamp(0.0, 255.0) as u32,
                    (base_g * heat).round().clamp(0.0, 255.0) as u32,
                    (base_b * heat).round().clamp(0.0, 255.0) as u32,
                )
            } else {
                (0, 0, 0)
            };
            let argb = (a << 24) | (er << 16) | (eg << 8) | eb;
            out.push(PipelineQuad::new(h.corners, uv, argb));
        }
    }

    pub fn quads(&self) -> Vec<WorldQuad> {
        let mut quads = Vec::new();
        self.fill_quads(&mut quads);
        quads
    }

    pub fn fill_quads(&self, quads: &mut Vec<WorldQuad>) {
        if self.holes.is_empty() {
            return;
        }
        // Single winding per quad: WorldQuad is two-sided, so duplicating reversed windings would
        // double-blend alpha and cause z-fighting.
        quads.reserve(self.holes.len() * 2);
        for h in &self.holes {
            // 1:1 with BulletHoleParticle: hot glow fades over 30 ticks (1.5s) into dark scorch,
            // then alpha fades out smoothly over the final 0.5s.
            let glow = (1.0 - h.age_s / 1.5).clamp(0.0, 1.0);
            let fade_window = (h.life_s * 0.02).max(0.05);
            let alpha_k = (h.remaining_s / fade_window).clamp(0.0, 1.0);
            let base_a = 0xCC as f32 + (255.0 - 0xCC as f32) * glow;
            let a = (base_a * alpha_k).round().clamp(0.0, 255.0) as u32;
            let hr = (((h.hot_rgb >> 16) & 0xFF).max(245)) as f32;
            let hg = (((h.hot_rgb >> 8) & 0xFF).min(48)) as f32;
            let hb = ((h.hot_rgb & 0xFF).min(16)) as f32;
            let lerp_c = |hot: f32, cold: f32| -> u32 {
                (cold + (hot - cold) * glow).round().clamp(0.0, 255.0) as u32
            };
            let argb = (a << 24)
                | (lerp_c(hr, 24.0) << 16)
                | (lerp_c(hg, 24.0) << 8)
                | lerp_c(hb, 24.0);
            let c = h.corners;
            quads.push(WorldQuad::new(c, argb, WorldDepth::Tested));

            // Glowing molten core during the first 0.7s, offset along the face normal so it is
            // never coplanar with the outer scorch quad.
            if h.age_s < 0.7 {
                let core_k = (1.0 - h.age_s / 0.7).clamp(0.0, 1.0);
                let core_a = (255.0 * core_k * alpha_k).round().clamp(0.0, 255.0) as u32;
                let core_argb = (core_a << 24) | 0xFF_8A_20;
                let mid = [
                    (c[0][0] + c[1][0] + c[2][0] + c[3][0]) * 0.25,
                    (c[0][1] + c[1][1] + c[2][1] + c[3][1]) * 0.25,
                    (c[0][2] + c[1][2] + c[2][2] + c[3][2]) * 0.25,
                ];
                let off = [
                    h.normal[0] * 0.0015,
                    h.normal[1] * 0.0015,
                    h.normal[2] * 0.0015,
                ];
                let inner = [
                    [
                        mid[0] + (c[0][0] - mid[0]) * 0.55 + off[0],
                        mid[1] + (c[0][1] - mid[1]) * 0.55 + off[1],
                        mid[2] + (c[0][2] - mid[2]) * 0.55 + off[2],
                    ],
                    [
                        mid[0] + (c[1][0] - mid[0]) * 0.55 + off[0],
                        mid[1] + (c[1][1] - mid[1]) * 0.55 + off[1],
                        mid[2] + (c[1][2] - mid[2]) * 0.55 + off[2],
                    ],
                    [
                        mid[0] + (c[2][0] - mid[0]) * 0.55 + off[0],
                        mid[1] + (c[2][1] - mid[1]) * 0.55 + off[1],
                        mid[2] + (c[2][2] - mid[2]) * 0.55 + off[2],
                    ],
                    [
                        mid[0] + (c[3][0] - mid[0]) * 0.55 + off[0],
                        mid[1] + (c[3][1] - mid[1]) * 0.55 + off[1],
                        mid[2] + (c[3][2] - mid[2]) * 0.55 + off[2],
                    ],
                ];
                quads.push(WorldQuad::new(inner, core_argb, WorldDepth::Tested));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::client_render::bedrock_geo::{bake_model, parse_bedrock_geo};

    #[derive(Default)]
    struct MockHandDraw {
        quads: Vec<(String, [[f32; 3]; 4], [f32; 4], u32)>,
        translations: Vec<[f32; 3]>,
        pushes: usize,
        pops: usize,
    }

    impl BlockEntityDrawContext for MockHandDraw {
        fn push(&mut self) {
            self.pushes += 1;
        }
        fn pop(&mut self) {
            self.pops += 1;
        }
        fn translate(&mut self, by: [f32; 3]) {
            self.translations.push(by);
        }
        fn rotate_about(&mut self, _axis: [f32; 3], _degrees: f32, _pivot: [f32; 3]) {}
        fn scale(&mut self, _by: [f32; 3]) {}
        fn quad(&mut self, sprite: &str, corners: [[f32; 3]; 4], uv: [f32; 4], tint: u32) -> bool {
            self.quads.push((sprite.to_owned(), corners, uv, tint));
            true
        }
    }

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
    fn hand_shell_pool_spawns_caps_ticks_and_draws_procedural_and_baked() {
        let mut pool = HandShellPool::default();
        let cfg = ShellDisplay {
            initial_velocity: [5.0, 2.0, 1.0],
            random_velocity: [1.0, 1.0, 0.25],
            acceleration: [0.0, 0.0, 0.0], // defaults to [0, -20, 0]
            angular_velocity: [360.0, -1200.0, 90.0],
            living_time: 0.8,
            ..Default::default()
        };
        let mut pose = [0.0f32; 16];
        pose[0] = 1.0;
        pose[5] = 1.0;
        pose[10] = 1.0;
        pose[15] = 1.0;
        pose[12] = 0.05;
        pose[13] = -0.02;
        pose[14] = -0.15;

        for _ in 0..140 {
            pool.spawn(pose, &cfg, 0xD4AF37, None);
        }
        assert_eq!(pool.shells.len(), MAX_HAND_SHELLS);
        assert_eq!(pool.shells[0].accel, [0.0, 0.0, 0.0]);
        assert!(pool.shells[0].v0[0] >= 5.0 && pool.shells[0].v0[0] <= 6.0);

        pool.clear();
        assert!(pool.shells.is_empty());

        // Procedural 2-part brass casing + hollow mouth cap = 13 quads.
        pool.spawn(pose, &cfg, 0xD4AF37, None);
        pool.tick(0.1);
        let mut mock = MockHandDraw::default();
        pool.draw(&mut mock, 0.18);
        assert_eq!(mock.pushes, mock.pops);
        assert_eq!(mock.quads.len(), 13);
        assert_eq!(mock.quads[0].0, "block/white_concrete");
        // Verify shell moved along +X (rightward ejection) from origin[0] = 0.05.
        assert!(mock.translations[0][0] > 0.05);

        // Baked shell model drawing centers the geometry and emits all its faces.
        let geo = parse_bedrock_geo(
            r#"{
                "format_version": "1.12.0",
                "minecraft:geometry": [{
                    "description": { "identifier": "geometry.shell", "texture_width": 8, "texture_height": 8 },
                    "bones": [{
                        "name": "casing",
                        "pivot": [0, 0, 0],
                        "rotation": [90, 0, 0],
                        "cubes": [{ "origin": [-0.25, 23.0, -0.5], "size": [0.5, 0.5, 1.0], "uv": [0, 0] }]
                    }]
                }]
            }"#,
        )
        .unwrap();
        let baked = Arc::new(bake_model(&geo));
        pool.clear();
        pool.spawn(pose, &cfg, 0xD4AF37, Some(baked));
        let mut mock2 = MockHandDraw::default();
        pool.draw(&mut mock2, 0.18);
        assert_eq!(mock2.pushes, mock2.pops);
        assert_eq!(mock2.quads.len(), 6);

        // Expiry after living_time_s.
        pool.tick(1.0);
        assert!(pool.shells.is_empty());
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
        // Half-size 0.05 -> full span 0.10 (`BulletHoleParticle.java:67`).
        let min_x = holes[2].corners.iter().map(|c| c[0]).fold(f64::INFINITY, f64::min);
        let max_x = holes[2].corners.iter().map(|c| c[0]).fold(f64::NEG_INFINITY, f64::max);
        assert!(((max_x - min_x) - 0.10).abs() < 1e-9);

        // Two overlapping hits on the same upward face must be non-coplanar.
        let mut p2 = BulletHolePool::default();
        p2.spawn([0.0, 1.0, 0.0], 1);
        p2.spawn([0.0, 1.0, 0.0], 1);
        assert!(p2.holes[1].corners[0][1] > p2.holes[0].corners[0][1]);
        assert_eq!(p2.holes[0].seed, 0);
        assert_eq!(p2.holes[1].seed, 1);
    }

    #[test]
    fn bullet_hole_glows_hot_red_then_cools_to_char_and_emits_pipeline_quads() {
        let mut pool = BulletHolePool::default();
        pool.spawn_colored([0.0, 1.0, 0.0], 1, 0xFF2E14);

        // Fallback quads: single winding outer + normal-offset molten core = 2 quads when fresh.
        let fresh_quads = pool.quads();
        assert_eq!(fresh_quads.len(), 2);
        let fresh = fresh_quads[0].color;
        let fresh_r = (fresh >> 16) & 0xFF;
        let fresh_g = (fresh >> 8) & 0xFF;
        assert!(fresh_r > 240 && fresh_g < 60, "fresh color={fresh:#010x}");
        // Molten core sits strictly above outer quad along +Y normal (non-coplanar).
        assert!(fresh_quads[1].corners[0][1] > fresh_quads[0].corners[0][1] + 0.001);

        // Pipeline quads: strictly 1 quad per hole, seed-encoded UVs, vivid ember RGB.
        let pq_fresh = pool.pipeline_quads();
        assert_eq!(pq_fresh.len(), 1);
        assert!((pq_fresh[0].uv[0][0] - 0.01).abs() < 1e-5);
        assert!((pq_fresh[0].uv[2][0] - 0.99).abs() < 1e-5);
        assert_eq!(pq_fresh[0].color >> 24, 0xFF);
        assert!(((pq_fresh[0].color >> 16) & 0xFF) >= 245);

        pool.tick(1.5);
        let cooled_quads = pool.quads();
        assert_eq!(cooled_quads.len(), 1);
        let cooled = cooled_quads[0].color;
        assert_eq!(cooled & 0x00FF_FFFF, 0x0018_1818);
        assert_eq!(cooled >> 24, 0xCC);

        // Cooled pipeline quad drops RGB to 0x000000 (heat = 0 in WGSL) with full alpha.
        let pq_cooled = pool.pipeline_quads();
        assert_eq!(pq_cooled.len(), 1);
        assert_eq!(pq_cooled[0].color, 0xFF00_0000);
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
        let cap = MAX_DISPLAY_PARTICLE_COUNT_PER_HIT as u32;
        for _ in 0..cfg.count.clamp(1, cap) {
            if self.puffs.len() >= 256 {
                self.puffs.remove(0);
            }
            // Approximate Gaussian jitter (Irwin-Hall average of 3 uniforms, matching Java nextGaussian feel).
            let jitter = |s: &mut Self, amp: f64| {
                let g = (s.rnd() + s.rnd() + s.rnd() - 1.5) * 1.15;
                g.clamp(-2.0, 2.0) * amp
            };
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
        let mut out = Vec::new();
        self.fill_quads(right, up, &mut out);
        out
    }

    pub fn fill_quads(&self, right: [f64; 3], up: [f64; 3], out: &mut Vec<WorldQuad>) {
        if self.puffs.is_empty() {
            return;
        }
        out.reserve(self.puffs.len() * 9);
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

    #[test]
    fn batch_d_shells_holes_and_laser_defaults_match_tacz_java() {
        assert_eq!(MAX_HAND_SHELLS, 129);
        let mut hsp = HandShellPool::default();
        let cfg = ShellDisplay {
            initial_velocity: [1.0, 0.0, 0.0],
            random_velocity: [0.0; 3],
            acceleration: [0.0, 0.0, 0.0],
            angular_velocity: [0.0; 3],
            living_time: 0.15,
            model: None,
            texture: None,
        };
        hsp.spawn([1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0], &cfg, 0xFFCC44, None);
        let s = hsp.shells.front().unwrap();
        assert_eq!(s.accel, [0.0, 0.0, 0.0], "must not override [0,0,0] accel");
        assert!((s.living_time_s - 0.15).abs() < 1e-6, "must not clamp living_time to 0.3");

        let mut bhp = BulletHolePool::default();
        bhp.spawn([0.0, 0.0, 0.0], 1);
        let h = bhp.holes.front().unwrap();
        let width = (h.corners[2][0] - h.corners[0][0]).abs();
        assert!((width - 0.10).abs() < 1e-6, "expected 0.10 width, got {width}");
        assert!(h.life_s >= 20.0 && h.life_s <= 30.0, "expected 20..30s life, got {}", h.life_s);

        let dust_cfg = HitSurfaceParticle {
            name: "minecraft:cloud".into(),
            count: 80,
            life_time: 8.0,
            color: None,
            scale: 1.0,
            surface_offset: DEFAULT_HIT_SURFACE_OFFSET,
            random_offset: DEFAULT_HIT_RANDOM_OFFSET,
            normal_speed: DEFAULT_BLOCK_NORMAL_SPEED,
            random_speed: DEFAULT_BLOCK_RANDOM_SPEED,
            spread_angle: DEFAULT_BLOCK_SPREAD_ANGLE_DEG,
        };
        let mut dust = DustPool::default();
        dust.spawn([0.0; 3], 1, &dust_cfg);
        assert_eq!(dust.puffs.len(), MAX_DISPLAY_PARTICLE_COUNT_PER_HIT);

        let laser = crate::client_render::display_data::LaserConfig::default();
        assert_eq!(laser.default_color, "#FF0000");
        assert!(laser.can_edit);
        assert_eq!(laser.length, 25.0);
        assert!((laser.width - 0.008).abs() < 1e-6);
        assert_eq!(laser.third_person_length, 2.0);
    }
}
