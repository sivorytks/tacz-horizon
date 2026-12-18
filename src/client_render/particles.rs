//! Snowstorm-style particle effects defined by gunpack `particle_definitions/*.particle.json`
//! (muzzle flash and muzzle smoke of `renew` flashes). Expressions are Molang
//! ([`super::molang`]); the supported components are the ones TaCZ's definitions use.

use std::collections::HashMap;

use mod_api::{PipelineQuad, WorldDepth, WorldQuad};
use serde_json::Value;

use super::display_data::MuzzleFlashDisplay;
use super::molang::Expr;

#[derive(Clone, Debug)]
pub enum UvSpec {
    Fixed { u: Expr, v: Expr, w: f64, h: f64 },
    Flipbook { base: [f64; 2], size: [f64; 2], step: [f64; 2], max_frame: f64 },
}

#[derive(Clone, Debug)]
pub struct ParticleDef {
    pub identifier: String,
    pub texture: String,
    /// `energy_swirl` / `particles_add` materials blend additively in the original.
    pub additive: bool,
    pub tex_w: f64,
    pub tex_h: f64,
    rate: Expr,
    sphere_radius: Option<Expr>,
    offset: [Expr; 3],
    direction: Option<[Expr; 3]>,
    lifetime: Expr,
    speed: Option<Expr>,
    spin_rot: Expr,
    spin_rate: Expr,
    drag: f64,
    size: [Expr; 2],
    uv: UvSpec,
    tint_interpolant: Expr,
    tint: Vec<(f64, [f32; 4])>,
}

fn expr(v: &Value) -> Expr {
    match v {
        Value::Number(n) => Expr::Num(n.as_f64().unwrap_or(0.0)),
        Value::String(s) => Expr::parse(s).unwrap_or(Expr::Num(0.0)),
        _ => Expr::Num(0.0),
    }
}

fn expr3(v: Option<&Value>) -> [Expr; 3] {
    match v.and_then(|v| v.as_array()) {
        Some(a) if a.len() >= 3 => [expr(&a[0]), expr(&a[1]), expr(&a[2])],
        _ => [Expr::Num(0.0), Expr::Num(0.0), Expr::Num(0.0)],
    }
}

fn parse_color(s: &str) -> [f32; 4] {
    let h = s.trim_start_matches('#');
    let v = u32::from_str_radix(h, 16).unwrap_or(0xFFFF_FFFF);
    let (a, r, g, b) = if h.len() == 8 {
        ((v >> 24) & 0xFF, (v >> 16) & 0xFF, (v >> 8) & 0xFF, v & 0xFF)
    } else {
        (0xFF, (v >> 16) & 0xFF, (v >> 8) & 0xFF, v & 0xFF)
    };
    [r as f32 / 255.0, g as f32 / 255.0, b as f32 / 255.0, a as f32 / 255.0]
}

impl ParticleDef {
    /// Parses one `*.particle.json`.
    pub fn parse(json: &str) -> Result<Self, String> {
        let text = crate::gunpack::jsonc::strip_jsonc(json).map_err(|e| e.to_string())?;
        let root: Value = serde_json::from_str(&text).map_err(|e| e.to_string())?;
        let fx = root.get("particle_effect").ok_or("no particle_effect")?;
        let desc = fx.get("description").ok_or("no description")?;
        let identifier = desc["identifier"].as_str().unwrap_or("").to_owned();
        let texture = desc["basic_render_parameters"]["texture"].as_str().unwrap_or("").to_owned();
        let material = desc["basic_render_parameters"]["material"].as_str().unwrap_or("");
        let additive = material.contains("add") || material.contains("energy_swirl");
        let c = fx.get("components").ok_or("no components")?;

        let rate = c
            .get("minecraft:emitter_rate_instant")
            .and_then(|r| r.get("num_particles"))
            .map(expr)
            .unwrap_or(Expr::Num(1.0));
        let (mut sphere_radius, mut offset, mut direction) = (None, expr3(None), None);
        if let Some(p) = c.get("minecraft:emitter_shape_point") {
            offset = expr3(p.get("offset"));
        }
        if let Some(sph) = c.get("minecraft:emitter_shape_sphere") {
            sphere_radius = Some(sph.get("radius").map(expr).unwrap_or(Expr::Num(0.0)));
            offset = expr3(sph.get("offset"));
            if sph.get("direction").is_some_and(|d| d.is_array()) {
                direction = Some(expr3(sph.get("direction")));
            }
        }
        let lifetime = c
            .get("minecraft:particle_lifetime_expression")
            .and_then(|l| l.get("max_lifetime"))
            .map(expr)
            .unwrap_or(Expr::Num(1.0));
        let speed = c.get("minecraft:particle_initial_speed").map(expr);
        let spin = c.get("minecraft:particle_initial_spin");
        let spin_rot = spin.and_then(|s| s.get("rotation")).map(expr).unwrap_or(Expr::Num(0.0));
        let spin_rate = spin.and_then(|s| s.get("rotation_rate")).map(expr).unwrap_or(Expr::Num(0.0));
        let drag = c
            .get("minecraft:particle_motion_dynamic")
            .and_then(|m| m.get("linear_drag_coefficient"))
            .and_then(|d| d.as_f64())
            .unwrap_or(0.0);
        let bb = c.get("minecraft:particle_appearance_billboard").ok_or("no billboard")?;
        let size = match bb.get("size").and_then(|s| s.as_array()) {
            Some(a) if a.len() >= 2 => [expr(&a[0]), expr(&a[1])],
            _ => [Expr::Num(0.1), Expr::Num(0.1)],
        };
        let uvj = bb.get("uv").ok_or("no uv")?;
        let tex_w = uvj["texture_width"].as_f64().unwrap_or(1.0);
        let tex_h = uvj["texture_height"].as_f64().unwrap_or(1.0);
        let pair = |v: Option<&Value>| -> [f64; 2] {
            v.and_then(|a| a.as_array())
                .map(|a| [a.first().and_then(|x| x.as_f64()).unwrap_or(0.0), a.get(1).and_then(|x| x.as_f64()).unwrap_or(0.0)])
                .unwrap_or([0.0, 0.0])
        };
        let uv = if let Some(fb) = uvj.get("flipbook") {
            UvSpec::Flipbook {
                base: pair(fb.get("base_UV")),
                size: pair(fb.get("size_UV")),
                step: pair(fb.get("step_UV")),
                max_frame: fb.get("max_frame").and_then(|m| m.as_f64()).unwrap_or(1.0),
            }
        } else {
            let a = uvj.get("uv").and_then(|a| a.as_array());
            let (u, v) = match a {
                Some(a) if a.len() >= 2 => (expr(&a[0]), expr(&a[1])),
                _ => (Expr::Num(0.0), Expr::Num(0.0)),
            };
            let sz = pair(uvj.get("uv_size"));
            UvSpec::Fixed { u, v, w: sz[0], h: sz[1] }
        };
        let tint_json = c.get("minecraft:particle_appearance_tinting").and_then(|t| t.get("color"));
        let tint_interpolant = tint_json
            .and_then(|t| t.get("interpolant"))
            .map(expr)
            .unwrap_or(Expr::Num(0.0));
        let mut tint = Vec::new();
        if let Some(g) = tint_json.and_then(|t| t.get("gradient")).and_then(|g| g.as_object()) {
            for (k, v) in g {
                if let (Ok(pos), Some(col)) = (k.parse::<f64>(), v.as_str()) {
                    tint.push((pos, parse_color(col)));
                }
            }
            tint.sort_by(|a, b| a.0.total_cmp(&b.0));
        }
        if tint.is_empty() {
            tint.push((0.0, [1.0; 4]));
        }
        Ok(Self {
            identifier,
            texture,
            additive,
            tex_w,
            tex_h,
            rate,
            sphere_radius,
            offset,
            direction,
            lifetime,
            speed,
            spin_rot,
            spin_rate,
            drag,
            size,
            uv,
            tint_interpolant,
            tint,
        })
    }
}

#[derive(Clone, Debug)]
struct Particle {
    def: usize,
    pos: [f32; 3],
    vel: [f32; 3],
    age: f32,
    life: f32,
    rot: f32,
    rot_rate: f32,
    random: [f64; 4],
    vars: HashMap<String, f64>,
}

/// One camera-facing quad to draw.
#[derive(Clone, Debug, PartialEq)]
pub struct Billboard {
    pub def: usize,
    pub pos: [f32; 3],
    pub width: f32,
    pub height: f32,
    /// Spin around the view axis, degrees.
    pub rot: f32,
    /// `[u0, v0, u1, v1]` in texture pixels.
    pub uv: [f32; 4],
    pub rgba: [f32; 4],
}

#[derive(Default)]
pub struct ParticleSystem {
    pub defs: Vec<ParticleDef>,
    particles: Vec<Particle>,
    rng: u64,
}

impl ParticleSystem {
    fn next(&mut self) -> f64 {
        if self.rng == 0 {
            self.rng = 0x9E37_79B9_7F4A_7C15;
        }
        let mut x = self.rng;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.rng = x;
        (x >> 11) as f64 / (1u64 << 53) as f64
    }

    pub fn is_empty(&self) -> bool {
        self.particles.is_empty()
    }

    pub fn def_index(&self, identifier: &str) -> Option<usize> {
        self.defs.iter().position(|d| d.identifier == identifier)
    }

    /// Spawns the effect `def` at `origin` (view space, +z away from the player is `forward`).
    pub fn emit(&mut self, def: usize, origin: [f32; 3], emitter_vars: &HashMap<String, f64>) {
        let Some(d) = self.defs.get(def).cloned() else { return };
        let mut vars = emitter_vars.clone();
        let n = {
            let mut r = || 0.5;
            d.rate.eval(&vars, &mut r)
        };
        let count = n.max(0.0).floor() as usize;
        for _ in 0..count.min(64) {
            let random = [self.next(), self.next(), self.next(), self.next()];
            for (i, r) in random.iter().enumerate() {
                vars.insert(format!("particle_random_{}", i + 1), *r);
            }
            vars.insert("particle_age".into(), 0.0);
            let mut rng_state = self.rng;
            let mut rnd = move || {
                rng_state ^= rng_state << 13;
                rng_state ^= rng_state >> 7;
                rng_state ^= rng_state << 17;
                (rng_state >> 11) as f64 / (1u64 << 53) as f64
            };
            let life = d.lifetime.eval(&vars, &mut rnd).max(0.001) as f32;
            vars.insert("particle_lifetime".into(), life as f64);
            let off = [
                d.offset[0].eval(&vars, &mut rnd) as f32,
                d.offset[1].eval(&vars, &mut rnd) as f32,
                d.offset[2].eval(&vars, &mut rnd) as f32,
            ];
            let mut local = off;
            let mut outward = [0.0f32; 3];
            if let Some(radius) = &d.sphere_radius {
                let r = radius.eval(&vars, &mut rnd) as f32;
                // uniform point in the sphere
                let (u, v, w) = (self.next() * 2.0 - 1.0, self.next() * 2.0 - 1.0, self.next() * 2.0 - 1.0);
                let mut p = [u as f32, v as f32, w as f32];
                let len = (p[0] * p[0] + p[1] * p[1] + p[2] * p[2]).sqrt().max(1e-4);
                let k = self.next().cbrt() as f32 / len;
                p = [p[0] * k, p[1] * k, p[2] * k];
                outward = [p[0], p[1], p[2]];
                local = [off[0] + p[0] * r, off[1] + p[1] * r, off[2] + p[2] * r];
            }
            let speed = d.speed.as_ref().map(|s| s.eval(&vars, &mut rnd) as f32).unwrap_or(0.0);
            let mut dir = match &d.direction {
                Some(dir) => [
                    dir[0].eval(&vars, &mut rnd) as f32,
                    dir[1].eval(&vars, &mut rnd) as f32,
                    dir[2].eval(&vars, &mut rnd) as f32,
                ],
                None => outward,
            };
            if dir == [0.0; 3] {
                dir = outward;
            }
            let dl = (dir[0] * dir[0] + dir[1] * dir[1] + dir[2] * dir[2]).sqrt();
            if dl > 1e-4 {
                dir = [dir[0] / dl, dir[1] / dl, dir[2] / dl];
            }
            let rot = d.spin_rot.eval(&vars, &mut rnd) as f32;
            let rot_rate = d.spin_rate.eval(&vars, &mut rnd) as f32;
            // Emitter space: +z is forward (away from the camera, i.e. -z in view space).
            let to_view = |v: [f32; 3]| [v[0], v[1], -v[2]];
            let lp = to_view(local);
            self.particles.push(Particle {
                def,
                pos: [origin[0] + lp[0], origin[1] + lp[1], origin[2] + lp[2]],
                vel: {
                    let v = to_view([dir[0] * speed, dir[1] * speed, dir[2] * speed]);
                    v
                },
                age: 0.0,
                life,
                rot,
                rot_rate,
                random,
                vars: vars.clone(),
            });
        }
    }

    pub fn tick(&mut self, dt: f32) {
        let defs = &self.defs;
        for p in &mut self.particles {
            let drag = defs.get(p.def).map(|d| d.drag as f32).unwrap_or(0.0);
            let k = (1.0 - drag * dt).max(0.0);
            p.vel = [p.vel[0] * k, p.vel[1] * k, p.vel[2] * k];
            for i in 0..3 {
                p.pos[i] += p.vel[i] * dt;
            }
            p.rot += p.rot_rate * dt;
            p.age += dt;
        }
        self.particles.retain(|p| p.age < p.life);
    }

    pub fn clear(&mut self) {
        self.particles.clear();
    }

    /// Current quads with sizes, uv rectangles and tint evaluated.
    pub fn billboards(&self) -> Vec<Billboard> {
        let mut out = Vec::with_capacity(self.particles.len());
        for p in &self.particles {
            let Some(d) = self.defs.get(p.def) else { continue };
            let mut vars = p.vars.clone();
            vars.insert("particle_age".into(), p.age as f64);
            vars.insert("particle_lifetime".into(), p.life as f64);
            let mut r = || 0.5;
            let w = d.size[0].eval(&vars, &mut r) as f32;
            let h = d.size[1].eval(&vars, &mut r) as f32;
            let uv = match &d.uv {
                UvSpec::Fixed { u, v, w: uw, h: uh } => {
                    let u0 = u.eval(&vars, &mut r);
                    let v0 = v.eval(&vars, &mut r);
                    [u0 as f32, v0 as f32, (u0 + uw) as f32, (v0 + uh) as f32]
                }
                UvSpec::Flipbook { base, size, step, max_frame } => {
                    let frame = ((p.age / p.life) as f64 * max_frame).floor().clamp(0.0, (max_frame - 1.0).max(0.0));
                    let u0 = base[0] + step[0] * frame;
                    let v0 = base[1] + step[1] * frame;
                    [u0 as f32, v0 as f32, (u0 + size[0]) as f32, (v0 + size[1]) as f32]
                }
            };
            let t = d.tint_interpolant.eval(&vars, &mut r);
            let rgba = {
                let g = &d.tint;
                if t <= g[0].0 {
                    g[0].1
                } else if t >= g[g.len() - 1].0 {
                    g[g.len() - 1].1
                } else {
                    let mut c = g[0].1;
                    for w2 in g.windows(2) {
                        if t >= w2[0].0 && t <= w2[1].0 {
                            let a = ((t - w2[0].0) / (w2[1].0 - w2[0].0).max(1e-9)) as f32;
                            c = [
                                w2[0].1[0] + (w2[1].1[0] - w2[0].1[0]) * a,
                                w2[0].1[1] + (w2[1].1[1] - w2[0].1[1]) * a,
                                w2[0].1[2] + (w2[1].1[2] - w2[0].1[2]) * a,
                                w2[0].1[3] + (w2[1].1[3] - w2[0].1[3]) * a,
                            ];
                            break;
                        }
                    }
                    c
                }
            };
            out.push(Billboard { def: p.def, pos: p.pos, width: w, height: h, rot: p.rot, uv, rgba });
        }
        out
    }
}

const MAX_WORLD_FLASHES: usize = 32;
const MAX_WORLD_SMOKE: usize = 256;

#[derive(Clone, Copy, Debug)]
struct WorldFlash {
    pos: [f64; 3],
    age: f32,
    life: f32,
    radius: f32,
    spin_rad: f32,
}

#[derive(Clone, Copy, Debug)]
struct WorldSmokePuff {
    pos: [f64; 3],
    vel: [f64; 3],
    age: f32,
    life: f32,
    start_radius: f32,
    end_radius: f32,
    spin_rad: f32,
    spin_rate: f32,
    seed: u8,
    peak_alpha: f32,
    rgb: u32,
}

fn normalize3(v: [f64; 3]) -> [f64; 3] {
    let len = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
    if len > 1e-9 {
        [v[0] / len, v[1] / len, v[2] / len]
    } else {
        [0.0, 0.0, -1.0]
    }
}

fn cross3(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

/// Builds a camera-facing rotated quad `[top_left, bottom_left, bottom_right, top_right]`.
fn billboard_corners(
    center: [f64; 3],
    right: [f64; 3],
    up: [f64; 3],
    half_size: f64,
    spin_rad: f32,
) -> [[f64; 3]; 4] {
    let (sn, cs) = (spin_rad as f64).sin_cos();
    let rx = [
        (right[0] * cs + up[0] * sn) * half_size,
        (right[1] * cs + up[1] * sn) * half_size,
        (right[2] * cs + up[2] * sn) * half_size,
    ];
    let uy = [
        (-right[0] * sn + up[0] * cs) * half_size,
        (-right[1] * sn + up[1] * cs) * half_size,
        (-right[2] * sn + up[2] * cs) * half_size,
    ];
    let pt = |sx: f64, sy: f64| {
        [
            center[0] + rx[0] * sx + uy[0] * sy,
            center[1] + rx[1] * sx + uy[1] * sy,
            center[2] + rx[2] * sx + uy[2] * sy,
        ]
    };
    [pt(-1.0, 1.0), pt(-1.0, -1.0), pt(1.0, -1.0), pt(1.0, 1.0)]
}

/// World-detached additive muzzle flash & soft rising translucent muzzle smoke rendered via
/// Horizon `RenderPipeline` (`WorldDrawContext::pipeline_quads` in `RenderLevelStage::AfterLevel`).
#[derive(Clone, Debug, Default)]
pub struct WorldMuzzleFx {
    flashes: Vec<WorldFlash>,
    smoke: Vec<WorldSmokePuff>,
    rng: u64,
}

impl WorldMuzzleFx {
    fn next_f64(&mut self) -> f64 {
        if self.rng == 0 {
            self.rng = 0x9E37_79B9_7F4A_7C15;
        }
        let mut x = self.rng;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.rng = x;
        (x >> 11) as f64 / (1u64 << 53) as f64
    }

    fn next_range(&mut self, lo: f32, hi: f32) -> f32 {
        lo + (hi - lo) * self.next_f64() as f32
    }

    fn random_cone_dir(&mut self, axis: [f64; 3], spread_deg: f32) -> [f64; 3] {
        let axis = normalize3(axis);
        let half_angle = (spread_deg.clamp(0.0, 179.0) as f64).to_radians();
        if half_angle <= 1e-5 {
            return axis;
        }
        let ref_up = if axis[1].abs() < 0.9 {
            [0.0, 1.0, 0.0]
        } else {
            [1.0, 0.0, 0.0]
        };
        let t1 = normalize3(cross3(axis, ref_up));
        let t2 = cross3(axis, t1);
        let cos_max = half_angle.cos();
        let cos_theta = 1.0 - self.next_f64() * (1.0 - cos_max);
        let sin_theta = (1.0 - cos_theta * cos_theta).max(0.0).sqrt();
        let phi = self.next_f64() * std::f64::consts::TAU;
        let (sp, cp) = phi.sin_cos();
        normalize3([
            axis[0] * cos_theta + (t1[0] * cp + t2[0] * sp) * sin_theta,
            axis[1] * cos_theta + (t1[1] * cp + t2[1] * sp) * sin_theta,
            axis[2] * cos_theta + (t1[2] * cp + t2[2] * sp) * sin_theta,
        ])
    }

    /// Spawns a world-space muzzle flash burst and rising muzzle smoke puffs at `muzzle_world`.
    pub fn emit_shot(
        &mut self,
        muzzle_world: [f64; 3],
        cam_right: [f64; 3],
        cam_up: [f64; 3],
        cam_fwd: [f64; 3],
        display: Option<&MuzzleFlashDisplay>,
        silenced: bool,
    ) {
        let right = normalize3(cam_right);
        let up = normalize3(cam_up);
        let fwd = normalize3(cam_fwd);

        let smoke_scale = display
            .and_then(|d| d.smoke_scale)
            .unwrap_or(1.0)
            .clamp(0.4, 2.5);
        let speed_scale = display
            .and_then(|d| d.initial_speed_scale)
            .unwrap_or(1.0)
            .clamp(0.4, 2.2);

        if silenced {
            let wisp_scale = smoke_scale.min(1.2);
            for _ in 0..5 {
                if self.smoke.len() >= MAX_WORLD_SMOKE {
                    self.smoke.remove(0);
                }
                let dir = self.random_cone_dir(fwd, 28.0);
                let speed = self.next_range(0.55, 1.15) as f64;
                let jx = (self.next_f64() * 2.0 - 1.0) * 0.015;
                let jy = (self.next_f64() * 2.0 - 1.0) * 0.015;
                let jz = (self.next_f64() * 2.0 - 1.0) * 0.015;
                let seed = ((self.next_f64() * 32.0) as u8) % 32;
                let life = self.next_range(0.24, 0.42);
                let start_radius = self.next_range(0.028, 0.042) * wisp_scale;
                let end_radius = self.next_range(0.09, 0.14) * wisp_scale;
                let spin_rad = self.next_range(0.0, std::f32::consts::TAU);
                let spin_rate = self.next_range(-1.4, 1.4);
                let peak_alpha = self.next_range(0.15, 0.22);
                self.smoke.push(WorldSmokePuff {
                    pos: [
                        muzzle_world[0] + fwd[0] * 0.02 + jx,
                        muzzle_world[1] + fwd[1] * 0.02 + jy,
                        muzzle_world[2] + fwd[2] * 0.02 + jz,
                    ],
                    vel: [dir[0] * speed, dir[1] * speed, dir[2] * speed],
                    age: 0.0,
                    life,
                    start_radius,
                    end_radius,
                    spin_rad,
                    spin_rate,
                    seed,
                    peak_alpha,
                    rgb: 0xC4_C0_B8,
                });
            }
            return;
        }

        // Layered muzzle flash burst.
        let flash_scale = display
            .map(|d| if d.scale > 0.0 { d.scale } else { 1.0 })
            .unwrap_or(1.0)
            .clamp(0.35, 1.6);
        if self.flashes.len() >= MAX_WORLD_FLASHES {
            self.flashes.remove(0);
        }
        let flash_spin = self.next_range(0.0, std::f32::consts::TAU);
        self.flashes.push(WorldFlash {
            pos: muzzle_world,
            age: 0.0,
            life: 0.052,
            radius: 0.22 * flash_scale,
            spin_rad: flash_spin,
        });

        // Rising translucent muzzle smoke puffs.
        let count = display
            .and_then(|d| d.smoke_particle_count)
            .unwrap_or(15.0)
            .clamp(4.0, 24.0)
            .round() as usize;

        for i in 0..count {
            if self.smoke.len() >= MAX_WORLD_SMOKE {
                self.smoke.remove(0);
            }
            let dir = if let Some(d) = display
                && !d.smoke_directions.is_empty()
            {
                let entry = &d.smoke_directions[i % d.smoke_directions.len()];
                let plane = (entry.plane_angle as f64).to_radians();
                let out = (entry.out_angle as f64).to_radians();
                let dx = out.cos() * plane.cos();
                let dy = out.cos() * plane.sin();
                let dz = -out.sin();
                let axis = normalize3([
                    -dx * right[0] - dy * up[0] + dz * fwd[0],
                    -dx * right[1] - dy * up[1] + dz * fwd[1],
                    -dx * right[2] - dy * up[2] + dz * fwd[2],
                ]);
                let spread_deg = d.smoke_spread_angle.unwrap_or(30.0).clamp(5.0, 85.0);
                self.random_cone_dir(axis, spread_deg)
            } else if let Some(d) = display
                && let Some(sd) = d.smoke_direction
            {
                let sp = d.smoke_spread.unwrap_or(0.35).clamp(0.0, 2.0) as f64;
                let dx = sd[0] as f64 + (self.next_f64() * 2.0 - 1.0) * sp;
                let dy = sd[1] as f64 + (self.next_f64() * 2.0 - 1.0) * sp;
                let dz = sd[2] as f64 + (self.next_f64() * 2.0 - 1.0) * sp;
                normalize3([
                    -dx * right[0] - dy * up[0] + dz * fwd[0],
                    -dx * right[1] - dy * up[1] + dz * fwd[1],
                    -dx * right[2] - dy * up[2] + dz * fwd[2],
                ])
            } else if self.next_f64() < 0.65 {
                // Gentle forward cone
                self.random_cone_dir(fwd, 45.0)
            } else {
                // Soft radial gas burst around the muzzle
                let phi = self.next_f64() * std::f64::consts::TAU;
                let (sp, cp) = phi.sin_cos();
                normalize3([
                    right[0] * cp + up[0] * sp + fwd[0] * 0.35,
                    right[1] * cp + up[1] * sp + fwd[1] * 0.35,
                    right[2] * cp + up[2] * sp + fwd[2] * 0.35,
                ])
            };

            let speed = (self.next_range(1.2, 2.8) * speed_scale) as f64;
            let jx = (self.next_f64() * 2.0 - 1.0) * 0.03;
            let jy = (self.next_f64() * 2.0 - 1.0) * 0.03;
            let jz = (self.next_f64() * 2.0 - 1.0) * 0.03;
            let seed = ((self.next_f64() * 32.0) as u8) % 32;
            let life = self.next_range(0.28, 0.52);
            let start_radius = self.next_range(0.04, 0.06) * smoke_scale;
            let end_radius = self.next_range(0.15, 0.22) * smoke_scale;
            let spin_rad = self.next_range(0.0, std::f32::consts::TAU);
            let spin_rate = self.next_range(-2.0, 2.0);
            self.smoke.push(WorldSmokePuff {
                pos: [
                    muzzle_world[0] + fwd[0] * 0.02 + jx,
                    muzzle_world[1] + fwd[1] * 0.02 + jy,
                    muzzle_world[2] + fwd[2] * 0.02 + jz,
                ],
                vel: [dir[0] * speed, dir[1] * speed, dir[2] * speed],
                age: 0.0,
                life,
                start_radius,
                end_radius,
                spin_rad,
                spin_rate,
                seed,
                peak_alpha: 0.42,
                rgb: 0xB8_B4_AC,
            });
        }
    }

    /// Advances active flashes and smoke puffs by `dt_s` seconds.
    pub fn tick(&mut self, dt_s: f32) {
        if !dt_s.is_finite() || dt_s <= 0.0 {
            return;
        }
        for f in &mut self.flashes {
            f.age += dt_s;
        }
        self.flashes.retain(|f| f.age < f.life);

        let dt = dt_s as f64;
        let drag_factor = (-5.5 * dt).exp();
        for p in &mut self.smoke {
            for i in 0..3 {
                p.vel[i] *= drag_factor;
            }
            p.vel[1] += 0.55 * dt;
            for i in 0..3 {
                p.pos[i] += p.vel[i] * dt;
            }
            p.spin_rad += p.spin_rate * dt_s;
            p.age += dt_s;
        }
        self.smoke.retain(|p| p.age < p.life);
    }

    pub fn clear(&mut self) {
        self.flashes.clear();
        self.smoke.clear();
    }

    pub fn is_empty(&self) -> bool {
        self.flashes.is_empty() && self.smoke.is_empty()
    }

    /// Builds 2 overlapping camera-facing additive quads per active flash (outer amber-orange
    /// starburst + smaller golden-white core nudged slightly toward the camera).
    pub fn flash_pipeline_quads(
        &self,
        cam_right: [f64; 3],
        cam_up: [f64; 3],
        cam_fwd: [f64; 3],
    ) -> Vec<PipelineQuad> {
        if self.flashes.is_empty() {
            return Vec::new();
        }
        let right = normalize3(cam_right);
        let up = normalize3(cam_up);
        let fwd = normalize3(cam_fwd);
        let mut out = Vec::with_capacity(self.flashes.len() * 2);
        for f in &self.flashes {
            let t = (f.age / f.life).clamp(0.0, 1.0);
            let k = (1.0 - t).powf(1.5);
            let pulse = 0.85 + 0.30 * t;

            // Outer amber-orange starburst
            let outer_r = (f.radius * pulse) as f64;
            let outer_corners = billboard_corners(f.pos, right, up, outer_r, f.spin_rad);
            let outer_a = (k * 235.0).round().clamp(0.0, 255.0) as u32;
            out.push(PipelineQuad::spanning(outer_corners, (outer_a << 24) | 0xFF_9B_2E));

            // Inner golden-white core nudged -0.01 along cam_fwd (toward camera) for clean layering
            let core_pos = [
                f.pos[0] - fwd[0] * 0.01,
                f.pos[1] - fwd[1] * 0.01,
                f.pos[2] - fwd[2] * 0.01,
            ];
            let core_r = (f.radius * 0.62 * pulse) as f64;
            let core_corners = billboard_corners(
                core_pos,
                right,
                up,
                core_r,
                f.spin_rad + std::f32::consts::FRAC_PI_4,
            );
            let core_a = (k * 255.0).round().clamp(0.0, 255.0) as u32;
            out.push(PipelineQuad::spanning(core_corners, (core_a << 24) | 0xFF_F4_C8));
        }
        out
    }

    /// Builds 1 camera-facing rotated `PipelineQuad` per active smoke puff, encoding the per-puff
    /// procedural noise `seed` in `uv.x` (`seed + 0.01 .. seed + 0.99`, matching `muzzle_smoke.wgsl`).
    pub fn smoke_pipeline_quads(
        &self,
        cam_right: [f64; 3],
        cam_up: [f64; 3],
    ) -> Vec<PipelineQuad> {
        if self.smoke.is_empty() {
            return Vec::new();
        }
        let right = normalize3(cam_right);
        let up = normalize3(cam_up);
        let mut out = Vec::with_capacity(self.smoke.len());
        for p in &self.smoke {
            let u = (p.age / p.life).clamp(0.0, 1.0);
            let expand = 1.0 - (1.0 - u) * (1.0 - u);
            let r = (p.start_radius + (p.end_radius - p.start_radius) * expand) as f64;
            let fade_in = 0.35 + 0.65 * (p.age / 0.03).clamp(0.0, 1.0);
            let fade_out = (1.0 - u) * (1.0 - u);
            let alpha = (p.peak_alpha * fade_in * fade_out * 255.0)
                .round()
                .clamp(0.0, 255.0) as u32;
            let corners = billboard_corners(p.pos, right, up, r, p.spin_rad);
            let s = p.seed as f32;
            let uv = [
                [s + 0.01, 0.0],
                [s + 0.01, 1.0],
                [s + 0.99, 1.0],
                [s + 0.99, 0.0],
            ];
            out.push(PipelineQuad::new(corners, uv, (alpha << 24) | (p.rgb & 0x00FF_FFFF)));
        }
        out
    }

    /// Untextured `WorldQuad` fallback for smoke puffs when custom `RenderPipeline` is unavailable.
    pub fn smoke_fallback_quads(
        &self,
        cam_right: [f64; 3],
        cam_up: [f64; 3],
    ) -> Vec<WorldQuad> {
        if self.smoke.is_empty() {
            return Vec::new();
        }
        let right = normalize3(cam_right);
        let up = normalize3(cam_up);
        let mut out = Vec::with_capacity(self.smoke.len());
        for p in &self.smoke {
            let u = (p.age / p.life).clamp(0.0, 1.0);
            let expand = 1.0 - (1.0 - u) * (1.0 - u);
            let r = (p.start_radius + (p.end_radius - p.start_radius) * expand) as f64 * 0.65;
            let fade_in = 0.35 + 0.65 * (p.age / 0.03).clamp(0.0, 1.0);
            let fade_out = (1.0 - u) * (1.0 - u);
            let alpha = (p.peak_alpha * 0.75 * fade_in * fade_out * 255.0)
                .round()
                .clamp(0.0, 255.0) as u32;
            let corners = billboard_corners(p.pos, right, up, r, p.spin_rad);
            out.push(WorldQuad::new(
                corners,
                (alpha << 24) | (p.rgb & 0x00FF_FFFF),
                WorldDepth::Tested,
            ));
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const REF: &str = r"C:\Users\admin\AppData\Roaming\ModrinthApp\profiles\NeoForge 1.21.1\tacz\tacz_default_gun\assets\tacz\particle_definitions";

    #[test]
    fn reference_muzzle_effects_parse_and_emit() {
        let dir = std::path::Path::new(REF);
        if !dir.is_dir() {
            return;
        }
        let mut sys = ParticleSystem::default();
        for f in ["muzzle_flash.particle.json", "muzzle_flash_smoke.particle.json"] {
            let text = std::fs::read_to_string(dir.join(f)).unwrap();
            sys.defs.push(ParticleDef::parse(&text).unwrap());
        }
        let flash = sys.def_index("tacz:muzzle_flash").unwrap();
        let smoke = sys.def_index("tacz:muzzle_flash_smoke").unwrap();
        let mut vars = HashMap::new();
        vars.insert("muzzle_scale".to_owned(), 0.75);
        vars.insert("smoke_count".to_owned(), 20.0);
        sys.emit(flash, [0.0, 0.0, -1.0], &vars);
        sys.emit(smoke, [0.0, 0.0, -1.0], &vars);
        let b = sys.billboards();
        assert!(b.iter().any(|q| q.def == flash && (q.width - 0.3375).abs() < 1e-4));
        assert!(b.iter().filter(|q| q.def == smoke).count() >= 4);
        sys.tick(1.0);
        assert!(sys.is_empty());
    }

    #[test]
    fn world_muzzle_fx_emits_flash_and_smoke_and_decays_to_empty() {
        use crate::client_render::display_data::SmokeDirectionEntry;

        let mut disp = MuzzleFlashDisplay::default();
        disp.scale = 1.0;
        disp.smoke_scale = Some(1.2);
        disp.smoke_particle_count = Some(12.0);
        disp.initial_speed_scale = Some(1.1);
        disp.smoke_directions = vec![
            SmokeDirectionEntry { plane_angle: 0.0, out_angle: 0.0 },
            SmokeDirectionEntry { plane_angle: 180.0, out_angle: 0.0 },
        ];
        disp.smoke_spread_angle = Some(30.0);

        let right = [1.0, 0.0, 0.0];
        let up = [0.0, 1.0, 0.0];
        let fwd = [0.0, 0.0, -1.0];

        let mut fx = WorldMuzzleFx::default();
        assert!(fx.is_empty());

        fx.emit_shot([0.0, 1.6, -1.0], right, up, fwd, Some(&disp), false);
        assert!(!fx.is_empty());

        let flashes = fx.flash_pipeline_quads(right, up, fwd);
        assert_eq!(flashes.len(), 2);
        // Core quad is nudged toward the camera (-cam_fwd = +Z).
        assert!(flashes[1].corners[0][2] > flashes[0].corners[0][2]);

        let smoke = fx.smoke_pipeline_quads(right, up);
        assert_eq!(smoke.len(), 12);
        for q in &smoke {
            let base = q.uv[0][0].floor();
            assert!((0.0..32.0).contains(&base));
            assert!((q.uv[0][0] - (base + 0.01)).abs() < 1e-4);
            assert!((q.uv[2][0] - (base + 0.99)).abs() < 1e-4);
        }
        assert_eq!(fx.smoke_fallback_quads(right, up).len(), 12);

        // Flash expires after 0.06s while smoke persists.
        fx.tick(0.06);
        assert!(fx.flash_pipeline_quads(right, up, fwd).is_empty());
        assert!(!fx.smoke_pipeline_quads(right, up).is_empty());

        // Everything decays cleanly to empty after 0.6s total.
        fx.tick(0.6);
        assert!(fx.is_empty());
        assert!(fx.flash_pipeline_quads(right, up, fwd).is_empty());
        assert!(fx.smoke_pipeline_quads(right, up).is_empty());

        // Silenced shot emits subtle wisps with no flash.
        fx.emit_shot([0.0, 1.6, -1.0], right, up, fwd, Some(&disp), true);
        assert!(fx.flash_pipeline_quads(right, up, fwd).is_empty());
        assert!(!fx.smoke_pipeline_quads(right, up).is_empty());
        fx.tick(0.6);
        assert!(fx.is_empty());
    }
}
