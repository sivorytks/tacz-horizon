//! GPU Picture-in-Picture (PiP) scope rendering state, shaders, and reticle geometry.
//!
//! The native mixin helpers (`src/mixins/pip_*.rs`) hook `horizon_mod_render::render::*`
//! (`world_views`, `world_view_drawn`, `hand_drawn`) and share type-erased `wgpu` handles
//! through this module so `tacz-horizon` needs no direct `wgpu` crate dependency.

use std::any::Any;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

use super::bedrock_geo::BakedGeoModel;
use super::display_data::ScopeLensConfig;
use super::reticle::{LENS_SHADE, is_division};

/// Stable `WorldView::id` for the active first-person PiP scope camera (`"TACZPIP1"`).
pub const TACZ_SCOPE_VIEW_ID: u64 = 0x5441_435A_5049_5031;

/// Resolution of the secondary scope render target (square, reused persistently by Horizon).
pub const DEFAULT_PIP_SIZE: u32 = 512;

/// `ScopeLensParams::vision_mode` enum values matching `scope_shader.wgsl`.
pub const VISION_NORMAL: f32 = 0.0;
pub const VISION_NV_GREEN: f32 = 1.0;
pub const VISION_NV_WHITE: f32 = 2.0;
pub const VISION_THERMAL_WHITE_HOT: f32 = 3.0;
pub const VISION_THERMAL_BLACK_HOT: f32 = 4.0;
pub const VISION_THERMAL_IRONBOW: f32 = 5.0;

/// Cooling window (seconds) for fresh bullet impact heat spots in thermal scopes (`THERMAL_*`).
pub const THERMAL_COOL_S: f32 = 5.0;

/// Embedded WGSL shader for drawing world-space bullet holes, dust puffs, and thermal cooling
/// impact heat spots directly into the PiP `WorldView` target with reversed-Z depth occlusion.
pub const SCOPE_WORLD_FX_WGSL: &str = r#"// TaCZ PiP world FX shader (bullet holes, dust puffs, thermal cooling spots, reversed-Z depth).

struct WorldFxUniforms {
    view_proj: mat4x4<f32>,
}

@group(0) @binding(0) var depth_tex: texture_depth_2d;
@group(0) @binding(1) var<uniform> u: WorldFxUniforms;

struct VsIn {
    @location(0) rel_pos: vec3<f32>,
    @location(1) uv: vec2<f32>,
    @location(2) color: vec4<f32>,
    @location(3) fx_info: vec3<f32>, // x: kind (0=hole, 1=thermal_heat, 2=dust), y: heat, z: seed
}

struct VsOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) color: vec4<f32>,
    @location(2) fx_info: vec3<f32>,
}

@vertex
fn vs_main(in: VsIn) -> VsOut {
    var out: VsOut;
    out.pos = u.view_proj * vec4<f32>(in.rel_pos, 1.0);
    out.uv = in.uv;
    out.color = in.color;
    out.fx_info = in.fx_info;
    return out;
}

@fragment
fn fs_main(in: VsOut) -> @location(0) vec4<f32> {
    let dims = vec2<i32>(textureDimensions(depth_tex));
    let px = clamp(vec2<i32>(i32(in.pos.x), i32(in.pos.y)), vec2<i32>(0), dims - vec2<i32>(1));
    let scene_d = textureLoad(depth_tex, px, 0);
    // Reversed-Z relative occlusion: walls/trees closer than the decal discard it cleanly.
    if (in.pos.z < scene_d * 0.985) {
        discard;
    }

    let kind = i32(in.fx_info.x + 0.5);
    if (kind == 1) {
        // Thermal cooling heat bloom (bright high-luma core -> soft radiant decay over 5s).
        let d = (in.uv - vec2<f32>(0.5, 0.5)) * 2.0;
        let r2 = dot(d, d);
        if (r2 >= 1.0) {
            discard;
        }
        let heat = clamp(in.fx_info.y, 0.0, 1.0);
        let core = exp(-r2 * 2.8);
        let alpha = clamp(core * heat * 1.6, 0.0, 1.0);
        if (alpha <= 0.005) {
            discard;
        }
        // Bright white pushes luminance to 1.0 so THERMAL_WHITE_HOT/BLACK_HOT/IRONBOW all respond.
        return vec4<f32>(1.0, 1.0, 1.0, alpha);
    }

    if (kind == 2) {
        // Dust puff square pixel cloud.
        return in.color;
    }

    // kind == 0: Jagged 10x10 procedural bullet hole decal matching `bullet_hole.wgsl`.
    let seed = in.fx_info.z;
    let q = (floor(clamp(in.uv, vec2<f32>(0.0), vec2<f32>(0.9999)) * 10.0) + vec2<f32>(0.5, 0.5)) / 10.0;
    let d = q - vec2<f32>(0.5, 0.5);
    let ang = atan2(d.y, d.x);
    let jag = 0.88
        + 0.14 * sin(ang * 4.0 + seed * 2.1)
        + 0.08 * cos(ang * 7.0 - seed * 1.3);
    let r = length(d) / max(jag, 0.25);
    if (r >= 0.50) {
        discard;
    }

    let heat = clamp(in.fx_info.y, 0.0, 1.0);
    var rgb = vec3<f32>(0.04, 0.035, 0.035);
    var base_a = 0.80;
    if (r < 0.23) {
        let crater = vec3<f32>(0.015, 0.012, 0.012);
        let molten = in.color.rgb * 1.8 + vec3<f32>(1.0, 0.42, 0.05) * heat * heat;
        rgb = crater + molten;
        base_a = 0.94;
    } else if (r < 0.36) {
        let rim = 1.0 - smoothstep(0.22, 0.36, r);
        rgb = vec3<f32>(0.04, 0.035, 0.035) + in.color.rgb * 0.95 * rim;
        base_a = 0.80;
    } else {
        let halo_falloff = 1.0 - smoothstep(0.34, 0.50, r);
        let warm = clamp((heat - 0.2) / 0.8, 0.0, 1.0);
        rgb = vec3<f32>(0.03, 0.028, 0.028) + in.color.rgb * 0.35 * warm * halo_falloff;
        base_a = halo_falloff * 0.45;
    }
    return vec4<f32>(clamp(rgb, vec3<f32>(0.0), vec3<f32>(1.0)), clamp(base_a * in.color.a, 0.0, 1.0));
}
"#;

/// Embedded WGSL shader for the PiP scope lens pass (`scope_shader.wgsl`):
/// radial distortion, chromatic aberration, all 6 TaCZ optical/NV/thermal imaging modes,
/// tint, noise, vignette, anti-aliased ocular bezel rim, and safe linear/sRGB transfer.
pub const SCOPE_LENS_WGSL: &str = r#"// TaCZ PiP scope lens WGSL shader (distortion, CA, NV/thermal, tint, vignette, bezel AA).

struct ScopeUniforms {
    center_x: f32,
    center_y: f32,
    radius_x: f32,
    radius_y: f32,
    distortion: f32,
    aberration: f32,
    edge_width: f32,
    vignette_strength: f32,
    vignette_width: f32,
    tint_r: f32,
    tint_g: f32,
    tint_b: f32,
    tint_strength: f32,
    vision_mode: f32,
    vision_gain: f32,
    vision_noise: f32,
    time_s: f32,
    opening: f32,
    tone_mode: f32,
    _pad0: f32,
}

@group(0) @binding(0) var scope_tex: texture_2d<f32>;
@group(0) @binding(1) var scope_sampler: sampler;
@group(0) @binding(2) var<uniform> u: ScopeUniforms;

struct VsOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) uv: vec2<f32>,
}

@vertex
fn vs_main(@builtin(vertex_index) vid: u32) -> VsOut {
    var corners = array<vec2<f32>, 6>(
        vec2<f32>(-1.0,  1.0),
        vec2<f32>(-1.0, -1.0),
        vec2<f32>( 1.0, -1.0),
        vec2<f32>(-1.0,  1.0),
        vec2<f32>( 1.0, -1.0),
        vec2<f32>( 1.0,  1.0),
    );
    let c = corners[vid];
    var out: VsOut;
    out.pos = vec4<f32>(u.center_x + c.x * u.radius_x, u.center_y + c.y * u.radius_y, 0.0, 1.0);
    out.uv = vec2<f32>(c.x * 0.5 + 0.5, 0.5 - c.y * 0.5);
    return out;
}

fn hash12(p: vec2<f32>) -> f32 {
    var p3 = fract(vec3<f32>(p.xyx) * 0.1031);
    p3 += dot(p3, p3.yzx + 33.33);
    return fract((p3.x + p3.y) * p3.z);
}

fn linear_to_srgb(c: vec3<f32>) -> vec3<f32> {
    let cl = clamp(c, vec3<f32>(0.0), vec3<f32>(1.0));
    let lo = cl * 12.92;
    let hi = 1.055 * pow(cl, vec3<f32>(1.0 / 2.4)) - 0.055;
    return select(hi, lo, cl <= vec3<f32>(0.0031308));
}

fn srgb_to_linear(c: vec3<f32>) -> vec3<f32> {
    let cl = clamp(c, vec3<f32>(0.0), vec3<f32>(1.0));
    let lo = cl / 12.92;
    let hi = pow((cl + 0.055) / 1.055, vec3<f32>(2.4));
    return select(hi, lo, cl <= vec3<f32>(0.04045));
}

fn ironbow(t: f32) -> vec3<f32> {
    let x = clamp(t, 0.0, 1.0);
    if x < 0.25 {
        return mix(vec3<f32>(0.04, 0.01, 0.14), vec3<f32>(0.38, 0.02, 0.45), x * 4.0);
    } else if x < 0.55 {
        return mix(vec3<f32>(0.38, 0.02, 0.45), vec3<f32>(0.90, 0.16, 0.12), (x - 0.25) / 0.30);
    } else if x < 0.82 {
        return mix(vec3<f32>(0.90, 0.16, 0.12), vec3<f32>(1.0, 0.80, 0.10), (x - 0.55) / 0.27);
    } else {
        return mix(vec3<f32>(1.0, 0.80, 0.10), vec3<f32>(1.0, 1.0, 0.96), (x - 0.82) / 0.18);
    }
}

@fragment
fn fs_main(in: VsOut) -> @location(0) vec4<f32> {
    let centered = in.uv * 2.0 - vec2<f32>(1.0, 1.0);
    let r2 = dot(centered, centered);
    let r = sqrt(r2);

    // Barrel distortion + edge-weighted chromatic aberration (always sample at mip 0 for uniform flow).
    let edge_factor = clamp(u.edge_width, 0.0, 2.0);
    let dist_amt = u.distortion * r2 * select(0.0, 1.0, edge_factor > 0.001);
    let dist_uv = clamp(centered * (1.0 - dist_amt) * 0.5 + vec2<f32>(0.5, 0.5), vec2<f32>(0.001), vec2<f32>(0.999));
    let ab_weight = select(0.0, smoothstep(max(0.0, 1.0 - edge_factor), 1.0, r), edge_factor > 0.001);
    let offset = centered * u.aberration * ab_weight;

    let cr = textureSampleLevel(scope_tex, scope_sampler, clamp(dist_uv + offset, vec2<f32>(0.001), vec2<f32>(0.999)), 0.0).r;
    let cg = textureSampleLevel(scope_tex, scope_sampler, dist_uv, 0.0).g;
    let cb = textureSampleLevel(scope_tex, scope_sampler, clamp(dist_uv - offset, vec2<f32>(0.001), vec2<f32>(0.999)), 0.0).b;
    var color = vec3<f32>(cr, cg, cb);

    // Normalize working color space to approximate perceptual sRGB for optical/NV/thermal math.
    let mode = i32(u.vision_mode + 0.5);
    if u.tone_mode > 0.5 && u.tone_mode < 1.5 {
        // view is linear (pre-tonemap) HDR/linear -> simple Reinhard + encode for imaging curve.
        color = color / (vec3<f32>(1.0) + max(color, vec3<f32>(0.0)) * 0.15);
    }

    let luma = clamp(dot(color, vec3<f32>(0.299, 0.587, 0.114)), 0.0, 1.0);
    let grain = (hash12(in.uv * 512.0 + vec2<f32>(u.time_s * 37.0, u.time_s * 17.0)) - 0.5) * 2.0 * u.vision_noise;

    if mode == 1 {
        // NIGHT_VISION_GREEN
        let boosted = clamp(luma * max(u.vision_gain, 1.0) + 0.04 + grain, 0.0, 1.0);
        color = vec3<f32>(boosted * 0.18, boosted * 1.0, boosted * 0.28);
    } else if mode == 2 {
        // NIGHT_VISION_WHITE
        let boosted = clamp(luma * max(u.vision_gain, 1.0) + 0.05 + grain, 0.0, 1.0);
        color = vec3<f32>(boosted * 0.86, boosted * 0.96, boosted * 1.0);
    } else if mode == 3 {
        // THERMAL_WHITE_HOT (cool dark-slate terrain so hot targets & fresh bullet impacts pop)
        let heat = clamp(pow(luma, 1.15) * 1.05 + grain * 0.65, 0.0, 1.0);
        color = mix(vec3<f32>(0.04, 0.06, 0.12), vec3<f32>(0.99, 0.99, 1.0), heat);
    } else if mode == 4 {
        // THERMAL_BLACK_HOT
        let heat = clamp(pow(luma, 1.15) * 1.05 + grain * 0.65, 0.0, 1.0);
        color = mix(vec3<f32>(0.90, 0.92, 0.95), vec3<f32>(0.03, 0.03, 0.05), heat);
    } else if mode == 5 {
        // THERMAL_IRONBOW
        let heat = clamp(pow(luma, 1.10) * 1.08 + grain * 0.65, 0.0, 1.0);
        color = ironbow(heat);
    } else {
        // NORMAL optical glass tint
        let tint = vec3<f32>(u.tint_r, u.tint_g, u.tint_b);
        color = mix(color, color * tint, clamp(u.tint_strength, 0.0, 1.0));
    }

    // Vignette.
    let vig_w = clamp(u.vignette_width, 0.0, 2.0);
    if vig_w > 0.001 && u.vignette_strength > 0.001 {
        let vig_start = max(0.0, 1.0 - vig_w);
        let vig = smoothstep(vig_start, 1.0, r) * clamp(u.vignette_strength, 0.0, 1.0);
        color *= max(0.0, 1.0 - vig);
    }

    // Soft black ocular rim inside outer edge, sealing against the octagonal scope ring.
    let rim = smoothstep(0.90, 0.965, r);
    color = mix(color, vec3<f32>(0.015, 0.015, 0.018), rim);

    // Transfer to target color format if view & target sRGB expectations differ.
    if u.tone_mode > 0.5 && u.tone_mode < 1.5 {
        color = linear_to_srgb(color);
    } else if u.tone_mode > 1.5 && u.tone_mode < 2.5 {
        color = srgb_to_linear(color);
    }

    let edge_alpha = 1.0 - smoothstep(0.975, 1.0, r);
    let alpha = edge_alpha * clamp(u.opening, 0.0, 1.0);
    if alpha <= 0.001 {
        discard;
    }
    return vec4<f32>(color, alpha);
}
"#;

/// Embedded WGSL shader for drawing the gunpack's authentic clipped `division` reticle quads
/// directly on top of the PiP scope lens image in `hand_drawn`.
pub const SCOPE_RETICLE_WGSL: &str = r#"// TaCZ PiP reticle overlay WGSL shader (clipped to the lens circle).

struct ScopeUniforms {
    center_x: f32,
    center_y: f32,
    radius_x: f32,
    radius_y: f32,
    distortion: f32,
    aberration: f32,
    edge_width: f32,
    vignette_strength: f32,
    vignette_width: f32,
    tint_r: f32,
    tint_g: f32,
    tint_b: f32,
    tint_strength: f32,
    vision_mode: f32,
    vision_gain: f32,
    vision_noise: f32,
    time_s: f32,
    opening: f32,
    tone_mode: f32,
    _pad0: f32,
}

@group(0) @binding(0) var reticle_tex: texture_2d<f32>;
@group(0) @binding(1) var reticle_sampler: sampler;
@group(0) @binding(2) var<uniform> u: ScopeUniforms;

struct VsIn {
    @location(0) ndc: vec2<f32>,
    @location(1) uv: vec2<f32>,
    @location(2) bright_alpha: vec2<f32>,
}

struct VsOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) ndc: vec2<f32>,
    @location(1) uv: vec2<f32>,
    @location(2) bright_alpha: vec2<f32>,
}

@vertex
fn vs_main(in: VsIn) -> VsOut {
    var out: VsOut;
    out.pos = vec4<f32>(in.ndc.x, in.ndc.y, 0.0, 1.0);
    out.ndc = in.ndc;
    out.uv = in.uv;
    out.bright_alpha = in.bright_alpha;
    return out;
}

@fragment
fn fs_main(in: VsOut) -> @location(0) vec4<f32> {
    let rel = vec2<f32>(
        (in.ndc.x - u.center_x) / max(u.radius_x, 1e-4),
        (in.ndc.y - u.center_y) / max(u.radius_y, 1e-4),
    );
    let r = length(rel);
    let texel = textureSampleLevel(reticle_tex, reticle_sampler, in.uv, 0.0);
    if r > 0.985 || texel.a < 0.05 {
        discard;
    }
    let rgb = texel.rgb * in.bright_alpha.x;
    return vec4<f32>(rgb, texel.a * in.bright_alpha.y * clamp(u.opening, 0.0, 1.0));
}
"#;

/// Packed optical shader parameters parsed from `AttachmentDisplay::scope_lens`.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ScopeLensParams {
    pub distortion: f32,
    pub aberration: f32,
    pub edge_width: f32,
    pub vignette_strength: f32,
    pub vignette_width: f32,
    pub tint_rgb: [f32; 3],
    pub tint_strength: f32,
    pub vision_mode: f32,
    pub vision_gain: f32,
    pub vision_noise: f32,
}

impl Default for ScopeLensParams {
    fn default() -> Self {
        Self {
            distortion: 0.03,
            aberration: 0.004,
            edge_width: 0.25,
            vignette_strength: 0.45,
            vignette_width: 0.22,
            tint_rgb: [0.92, 0.96, 1.0],
            tint_strength: 0.06,
            vision_mode: VISION_NORMAL,
            vision_gain: 3.0,
            vision_noise: 0.025,
        }
    }
}

impl ScopeLensParams {
    pub fn from_config(cfg: &ScopeLensConfig) -> Self {
        let mut p = Self {
            distortion: cfg.distortion.clamp(0.0, 0.2),
            aberration: cfg.aberration.clamp(0.0, 0.03),
            edge_width: cfg.edge_width.clamp(0.0, 2.0),
            vignette_strength: cfg.vignette_strength.clamp(0.0, 1.0),
            vignette_width: cfg.vignette_width.clamp(0.0, 2.0),
            tint_rgb: [1.0, 1.0, 1.0],
            tint_strength: cfg.tint_strength.clamp(0.0, 1.0),
            vision_mode: parse_vision_mode(cfg.vision_mode.as_deref()),
            vision_gain: if cfg.vision_gain > 0.0 {
                cfg.vision_gain.clamp(1.0, 12.0)
            } else {
                3.0
            },
            vision_noise: cfg.vision_noise.clamp(0.0, 0.2),
        };
        if let Some(hex) = &cfg.tint
            && let Some(rgb) = parse_hex_rgb(hex)
        {
            p.tint_rgb = rgb;
        }
        p
    }

    pub fn is_thermal(&self) -> bool {
        self.vision_mode >= VISION_THERMAL_WHITE_HOT - 0.1
    }

    /// Packs parameters + screen lens placement into the exact 80-byte (`20 × f32`) WGSL uniform block.
    pub fn pack_uniforms(
        &self,
        center_ndc: [f32; 2],
        radii_ndc: [f32; 2],
        time_s: f32,
        opening: f32,
        tone_mode: f32,
    ) -> [u8; 80] {
        let vals: [f32; 20] = [
            center_ndc[0],
            center_ndc[1],
            radii_ndc[0],
            radii_ndc[1],
            self.distortion,
            self.aberration,
            self.edge_width,
            self.vignette_strength,
            self.vignette_width,
            self.tint_rgb[0],
            self.tint_rgb[1],
            self.tint_rgb[2],
            self.tint_strength,
            self.vision_mode,
            self.vision_gain,
            self.vision_noise,
            time_s,
            opening,
            tone_mode,
            0.0,
        ];
        let mut out = [0u8; 80];
        for (i, v) in vals.iter().enumerate() {
            out[i * 4..(i + 1) * 4].copy_from_slice(&v.to_le_bytes());
        }
        out
    }
}

pub fn parse_vision_mode(mode: Option<&str>) -> f32 {
    let Some(m) = mode else {
        return VISION_NORMAL;
    };
    match m.trim().to_ascii_uppercase().as_str() {
        "NIGHT_VISION_GREEN" => VISION_NV_GREEN,
        "NIGHT_VISION_WHITE" => VISION_NV_WHITE,
        "THERMAL" | "THERMAL_WHITE_HOT" => VISION_THERMAL_WHITE_HOT,
        "THERMAL_BLACK_HOT" => VISION_THERMAL_BLACK_HOT,
        "THERMAL_IRONBOW" => VISION_THERMAL_IRONBOW,
        other if other.starts_with("THERMAL") => VISION_THERMAL_WHITE_HOT,
        other if other.starts_with("NIGHT_VISION") => VISION_NV_GREEN,
        _ => VISION_NORMAL,
    }
}

pub fn parse_hex_rgb(hex: &str) -> Option<[f32; 3]> {
    let clean = hex.trim().trim_start_matches('#');
    if clean.len() != 6 {
        return None;
    }
    let val = u32::from_str_radix(clean, 16).ok()?;
    Some([
        ((val >> 16) & 0xFF) as f32 / 255.0,
        ((val >> 8) & 0xFF) as f32 / 255.0,
        (val & 0xFF) as f32 / 255.0,
    ])
}

/// One pre-extracted reticle quad (from the scope's clipped `division` bones).
#[derive(Clone, Copy, Debug)]
pub struct ReticleQuad {
    pub corners: [[f32; 3]; 4],
    pub uv: [f32; 4],
    pub illuminated: bool,
}

/// Prebaked reticle mesh + attachment texture shared between `render_hand` and `hand_drawn`.
#[derive(Clone, Debug)]
pub struct ReticleData {
    pub tex_id: u64,
    pub tex_w: u32,
    pub tex_h: u32,
    pub tex_rgba: Arc<Vec<u8>>,
    pub quads: Vec<ReticleQuad>,
}

/// Computes whether this attachment's active `scope_view[_N]` looks straight through a `LENS_SHADE`
/// magnifying lens (distinguishing magnifying scopes from reflex sights and top red-dots on
/// hybrid optics like `scope_mk5hd`).
pub fn find_active_lens_shade(model: &BakedGeoModel) -> Option<([f32; 3], f32)> {
    find_active_lens_shade_for_view(model, 1)
}

/// Variant of [`find_active_lens_shade`] selecting `scope_view` (`view_index <= 1`) or
/// `scope_view_{view_index}` (`view_index >= 2`), falling back to `scope_view`.
pub fn find_active_lens_shade_for_view(
    model: &BakedGeoModel,
    view_index: u8,
) -> Option<([f32; 3], f32)> {
    let wanted = if view_index <= 1 {
        "scope_view".to_owned()
    } else {
        format!("scope_view_{view_index}")
    };
    let eye = model
        .bones
        .iter()
        .find(|b| b.name.eq_ignore_ascii_case(&wanted))
        .or_else(|| model.bones.iter().find(|b| b.name.eq_ignore_ascii_case("scope_view")))
        .map(|b| super::bedrock_geo::to_horizon_pos(b.pivot))?;
    let mut best: Option<(f32, [f32; 3], f32)> = None;
    for f in model
        .bones
        .iter()
        .flat_map(|b| &b.faces)
        .filter(|f| f.dir == LENS_SHADE)
    {
        let mid: [f32; 3] =
            std::array::from_fn(|k| f.corners.iter().map(|c| c[k]).sum::<f32>() / 4.0);
        let half = ((f.corners[2][0] - f.corners[0][0]).abs() * 0.5)
            .max((f.corners[0][1] - f.corners[2][1]).abs() * 0.5);
        if half <= 1e-5 {
            continue;
        }
        let dist = (mid[0] - eye[0]).hypot(mid[1] - eye[1]);
        if dist <= half * 1.65 && best.is_none_or(|(bd, _, _)| dist < bd) {
            best = Some((dist, mid, half));
        }
    }
    best.map(|(_, mid, half)| (mid, half))
}

/// Extracts all clipped `division` / `reticle` quads belonging to the active magnifying lens
/// (skipping top-mounted red-dot reticles on hybrid optics).
pub fn extract_lens_reticle(
    model: &BakedGeoModel,
    lens_mid: [f32; 3],
    lens_half: f32,
) -> Vec<ReticleQuad> {
    let mut out = Vec::new();
    let max_xy = lens_half * 1.35;
    let max_z = lens_half * 0.75 + 0.05;
    for (idx, bone) in model.bones.iter().enumerate() {
        // Walk up parents to see if this bone lives under a `division`/`reticle` subtree.
        let mut in_div = false;
        let mut illuminated = false;
        let mut cur = Some(idx);
        while let Some(bi) = cur {
            let b = &model.bones[bi];
            let lower = b.name.to_ascii_lowercase();
            if is_division(&lower) {
                in_div = true;
            }
            if lower.ends_with("_illuminated") {
                illuminated = true;
            }
            cur = b.parent_idx;
        }
        if !in_div {
            continue;
        }
        for f in &bone.faces {
            if f.dir == LENS_SHADE {
                continue;
            }
            let fc: [f32; 3] =
                std::array::from_fn(|k| f.corners.iter().map(|c| c[k]).sum::<f32>() / 4.0);
            if (fc[0] - lens_mid[0]).hypot(fc[1] - lens_mid[1]) <= max_xy
                && (fc[2] - lens_mid[2]).abs() <= max_z
            {
                out.push(ReticleQuad {
                    corners: f.corners,
                    uv: f.uv,
                    illuminated,
                });
            }
        }
    }
    out
}

/// One world-space bullet hole decal snapshotted for rendering inside PiP scopes.
#[derive(Clone, Copy, Debug)]
pub struct PipDecal {
    pub corners: [[f64; 3]; 4],
    pub normal: [f64; 3],
    pub seed: f32,
    pub age_s: f32,
    pub remaining_s: f32,
    pub hot_rgb: u32,
}

/// One world-space dust puff snapshotted for rendering inside PiP scopes.
#[derive(Clone, Copy, Debug)]
pub struct PipDustPuff {
    pub pos: [f64; 3],
    pub size: f32,
    pub age: f32,
    pub life: f32,
    pub rgb: u32,
    pub pattern: u32,
}

/// Secondary `WorldView` request updated each frame in `compute_fov` (zero mouse lag).
#[derive(Clone, Copy, Debug, Default)]
pub struct PipCameraRequest {
    pub active: bool,
    pub camera: [f64; 3],
    pub yaw: f32,
    pub pitch: f32,
    pub roll: f32,
    pub fov_deg: f32,
    pub size: u32,
    pub thermal_mode: f32,
}

/// Per-frame lens placement captured in `render_hand` (when `scope_pos` is visited).
#[derive(Clone, Debug)]
pub struct PipLensCapture {
    /// Center `[x / -z, y / -z]` in camera-relative hand view space.
    pub center_ratio: [f32; 2],
    /// Angular radius `r / -z` in hand view space.
    pub radius_ratio: f32,
    /// Exact lens center `[x, y, z]` in hand view space (projected via Horizon's `hand.view_proj`).
    pub lens_center_view: [f32; 3],
    /// Exact lens edge point `[x, y, z]` in hand view space (radius anchor).
    pub lens_edge_view: [f32; 3],
    /// Column-major 4×4 matrix of the scope attachment mount in hand view space.
    pub scope_mat: [f32; 16],
}

/// Full draw payload consumed by `pip_hand_drawn`.
#[derive(Clone, Debug)]
pub struct PipDrawFrame {
    pub active: bool,
    pub center_ratio: [f32; 2],
    pub radius_ratio: f32,
    pub lens_center_view: [f32; 3],
    pub lens_edge_view: [f32; 3],
    /// Camera rotation matching Horizon's `Camera.yaw` / `Camera.pitch` for this frame.
    pub cam_yaw: f32,
    pub cam_pitch: f32,
    pub scope_mat: [f32; 16],
    pub hand_fov_deg: f32,
    pub opening: f32,
    pub time_s: f32,
    pub params: ScopeLensParams,
    pub reticle: Option<Arc<ReticleData>>,
}

impl Default for PipDrawFrame {
    fn default() -> Self {
        Self {
            active: false,
            center_ratio: [0.0, 0.0],
            radius_ratio: 0.25,
            lens_center_view: [0.0, 0.0, -1.0],
            lens_edge_view: [0.25, 0.0, -1.0],
            cam_yaw: 0.0,
            cam_pitch: 0.0,
            scope_mat: [
                1.0, 0.0, 0.0, 0.0,
                0.0, 1.0, 0.0, 0.0,
                0.0, 0.0, 1.0, 0.0,
                0.0, 0.0, 0.0, 1.0,
            ],
            hand_fov_deg: 70.0,
            opening: 0.0,
            time_s: 0.0,
            params: ScopeLensParams::default(),
            reticle: None,
        }
    }
}

/// Exact column-major `view_matrix(yaw, pitch)` matching Horizon `camera.rs:480-484`.
fn horizon_view_matrix(yaw_deg: f32, pitch_deg: f32) -> [f32; 16] {
    let half_y = (std::f32::consts::PI - yaw_deg.to_radians()) * 0.5;
    let half_x = (-pitch_deg.to_radians()) * 0.5;
    let (sy, cy) = half_y.sin_cos();
    let (sx, cx) = half_x.sin_cos();
    // `Quat::rotation_yxz(PI - yaw, -pitch, 0.0)` conjugated: `(-qx, -qy, -qz, qw)`.
    let x = -cy * sx;
    let y = -sy * cx;
    let z = sy * sx;
    let w = cy * cx;
    let (xx, yy, zz) = (x * x, y * y, z * z);
    let (xy, xz, yz) = (x * y, x * z, y * z);
    let (wx, wy, wz) = (w * x, w * y, w * z);
    [
        1.0 - 2.0 * (yy + zz), 2.0 * (xy + wz),       2.0 * (xz - wy),       0.0,
        2.0 * (xy - wz),       1.0 - 2.0 * (xx + zz), 2.0 * (yz + wx),       0.0,
        2.0 * (xz + wy),       2.0 * (yz - wx),       1.0 - 2.0 * (xx + yy), 0.0,
        0.0,                   0.0,                   0.0,                   1.0,
    ]
}

fn transpose_mat4(m: &[f32; 16]) -> [f32; 16] {
    [
        m[0], m[4], m[8],  m[12],
        m[1], m[5], m[9],  m[13],
        m[2], m[6], m[10], m[14],
        m[3], m[7], m[11], m[15],
    ]
}

fn mul_mat4(a: &[f32; 16], b: &[f32; 16]) -> [f32; 16] {
    let mut out = [0.0f32; 16];
    for c in 0..4 {
        for r in 0..4 {
            out[c * 4 + r] = (0..4).map(|k| a[k * 4 + r] * b[c * 4 + k]).sum();
        }
    }
    out
}

fn project_with_mat4(vp: &[f32; 16], p: [f32; 3]) -> Option<[f32; 2]> {
    let x = vp[0] * p[0] + vp[4] * p[1] + vp[8] * p[2] + vp[12];
    let y = vp[1] * p[0] + vp[5] * p[1] + vp[9] * p[2] + vp[13];
    let w = vp[3] * p[0] + vp[7] * p[1] + vp[11] * p[2] + vp[15];
    if w <= 1e-4 {
        return None;
    }
    Some([x / w, y / w])
}

/// Extracts exact `hand_projection * frame.bob` from Horizon's `HandDrawn::view_proj`
/// (`hand_projection * frame.bob * view`) so PiP lens & reticle share the exact same
/// `bob_view`, `bob_hurt`, `view_bobbing` toggle, and `hand_fov_degrees` as the 3D scope housing.
pub fn extract_hand_vp_view_space(
    hand_view_proj: &[f32; 16],
    cam_yaw: f32,
    cam_pitch: f32,
) -> [f32; 16] {
    let view = horizon_view_matrix(cam_yaw, cam_pitch);
    let view_inv = transpose_mat4(&view);
    mul_mat4(hand_view_proj, &view_inv)
}

/// Snapshot passed to `pip_hand_drawn` in one lock acquisition.
pub struct PipRenderPayload {
    pub draw: PipDrawFrame,
    pub center_ndc: [f32; 2],
    pub radii_ndc: [f32; 2],
    /// Exact `hand_projection * frame.bob` matrix from Horizon when provided by `pip_hand_drawn`.
    pub hand_vp_view_space: Option<[f32; 16]>,
}

impl PipRenderPayload {
    pub fn from_frame(frame: PipDrawFrame, screen_size: [u32; 2]) -> Option<Self> {
        Self::from_frame_with_hand_vp(frame, screen_size, None)
    }

    pub fn from_frame_with_hand_vp(
        frame: PipDrawFrame,
        screen_size: [u32; 2],
        hand_view_proj: Option<[f32; 16]>,
    ) -> Option<Self> {
        if !frame.active || frame.opening <= 0.01 || frame.radius_ratio <= 1e-4 {
            return None;
        }
        let w = screen_size[0].max(1) as f32;
        let h = screen_size[1].max(1) as f32;
        let aspect = w / h;
        let hand_vp_view_space = hand_view_proj
            .map(|vp| extract_hand_vp_view_space(&vp, frame.cam_yaw, frame.cam_pitch));
        let (center_ndc, radii_ndc) = if let Some(ref vp) = hand_vp_view_space
            && let (Some(c), Some(e)) = (
                project_with_mat4(vp, frame.lens_center_view),
                project_with_mat4(vp, frame.lens_edge_view),
            ) {
            let dx = (e[0] - c[0]) * aspect;
            let dy = e[1] - c[1];
            let r_y = dx.hypot(dy);
            if r_y > 1e-4 {
                (c, [r_y / aspect, r_y])
            } else {
                let tan_half = (frame.hand_fov_deg.clamp(10.0, 160.0) * 0.5).to_radians().tan();
                (
                    [frame.center_ratio[0] / (tan_half * aspect), frame.center_ratio[1] / tan_half],
                    [frame.radius_ratio / (tan_half * aspect), frame.radius_ratio / tan_half],
                )
            }
        } else {
            let tan_half = (frame.hand_fov_deg.clamp(10.0, 160.0) * 0.5).to_radians().tan();
            (
                [frame.center_ratio[0] / (tan_half * aspect), frame.center_ratio[1] / tan_half],
                [frame.radius_ratio / (tan_half * aspect), frame.radius_ratio / tan_half],
            )
        };
        Some(Self {
            draw: frame,
            center_ndc,
            radii_ndc,
            hand_vp_view_space,
        })
    }

    /// Writes two triangles per reticle quad as packed little-endian vertex bytes
    /// (`[ndc_x, ndc_y, u, v, bright, alpha]`, 24 bytes per vertex, zero `unsafe`).
    pub fn write_reticle_vertices(&self, screen_size: [u32; 2], out: &mut Vec<u8>) -> u32 {
        out.clear();
        let Some(ret) = &self.draw.reticle else {
            return 0;
        };
        if ret.quads.is_empty() {
            return 0;
        }
        let w = screen_size[0].max(1) as f32;
        let h = screen_size[1].max(1) as f32;
        let aspect = w / h;
        let tan_half = (self.draw.hand_fov_deg.clamp(10.0, 160.0) * 0.5)
            .to_radians()
            .tan();
        let m = &self.draw.scope_mat;
        let hand_vp = self.hand_vp_view_space;
        let proj = |p: [f32; 3]| -> Option<[f32; 2]> {
            let vx = m[0] * p[0] + m[4] * p[1] + m[8] * p[2] + m[12];
            let vy = m[1] * p[0] + m[5] * p[1] + m[9] * p[2] + m[13];
            let vz = m[2] * p[0] + m[6] * p[1] + m[10] * p[2] + m[14];
            if let Some(ref vp) = hand_vp {
                project_with_mat4(vp, [vx, vy, vz])
            } else {
                if vz >= -1e-4 {
                    return None;
                }
                Some([vx / (-vz * tan_half * aspect), vy / (-vz * tan_half)])
            }
        };
        out.reserve(ret.quads.len() * 6 * 24);
        let mut verts = 0u32;
        let mut push_v = |p: [f32; 2], u: f32, vv: f32, bright: f32| {
            for f in [p[0], p[1], u, vv, bright, 1.0] {
                out.extend_from_slice(&f.to_le_bytes());
            }
            verts += 1;
        };
        for q in &ret.quads {
            let (Some(p0), Some(p1), Some(p2), Some(p3)) = (
                proj(q.corners[0]),
                proj(q.corners[1]),
                proj(q.corners[2]),
                proj(q.corners[3]),
            ) else {
                continue;
            };
            let [u0, v0, u1, v1] = [
                q.uv[0] / 16.0,
                q.uv[1] / 16.0,
                q.uv[2] / 16.0,
                q.uv[3] / 16.0,
            ];
            let bright = if q.illuminated { 1.0 } else { 0.85 };
            push_v(p0, u0, v0, bright);
            push_v(p1, u0, v1, bright);
            push_v(p2, u1, v1, bright);
            push_v(p0, u0, v0, bright);
            push_v(p2, u1, v1, bright);
            push_v(p3, u1, v0, bright);
        }
        verts
    }
}

struct PipSharedState {
    camera: PipCameraRequest,
    draw: PipDrawFrame,
    decals: Vec<PipDecal>,
    dust: Vec<PipDustPuff>,
    fx_gpu_state: Option<Box<dyn Any + Send>>,
    fx_scratch: Vec<u8>,
    captured_view: Option<Box<dyn Any + Send>>,
    gpu_state: Option<Box<dyn Any + Send>>,
    reticle_scratch: Vec<u8>,
    logged_formats: bool,
}

impl Default for PipSharedState {
    fn default() -> Self {
        Self {
            camera: PipCameraRequest::default(),
            draw: PipDrawFrame::default(),
            decals: Vec::new(),
            dust: Vec::new(),
            fx_gpu_state: None,
            fx_scratch: Vec::new(),
            captured_view: None,
            gpu_state: None,
            reticle_scratch: Vec::new(),
            logged_formats: false,
        }
    }
}

/// Packs bullet-hole decals, optional thermal cooling heat blooms, and dust puffs into
/// little-endian 48-byte vertices (`rel_pos: [f32; 3], uv: [f32; 2], color: [f32; 4], meta: [f32; 3]`).
pub fn write_world_fx_vertices(
    decals: &[PipDecal],
    dust: &[PipDustPuff],
    cam: [f64; 3],
    yaw_deg: f32,
    pitch_deg: f32,
    is_thermal: bool,
    out: &mut Vec<u8>,
) -> u32 {
    out.clear();
    if decals.is_empty() && dust.is_empty() {
        return 0;
    }
    out.reserve(decals.len() * 12 * 48 + dust.len() * 30 * 48);
    let mut verts = 0u32;
    let mut push_v = |p: [f64; 3], uv: [f32; 2], color: [f32; 4], meta: [f32; 3]| {
        let rx = (p[0] - cam[0]) as f32;
        let ry = (p[1] - cam[1]) as f32;
        let rz = (p[2] - cam[2]) as f32;
        for f in [
            rx, ry, rz, uv[0], uv[1], color[0], color[1], color[2], color[3], meta[0], meta[1],
            meta[2],
        ] {
            out.extend_from_slice(&f.to_le_bytes());
        }
        verts += 1;
    };

    // 1. Bullet hole decals (normal jagged crater + soot, visible in all optics).
    for h in decals {
        let alpha = (h.remaining_s / 0.5).clamp(0.0, 1.0);
        if alpha <= 0.005 {
            continue;
        }
        let heat = (1.0 - h.age_s / 1.5).clamp(0.0, 1.0);
        let hr = (((h.hot_rgb >> 16) & 0xFF).max(245)) as f32 / 255.0;
        let hg = (((h.hot_rgb >> 8) & 0xFF).min(90)) as f32 / 255.0;
        let hb = ((h.hot_rgb & 0xFF).min(30)) as f32 / 255.0;
        let col = [hr * heat, hg * heat, hb * heat, alpha];
        let meta = [0.0, heat, h.seed];
        let uvs = [[0.0, 0.0], [0.0, 1.0], [1.0, 1.0], [1.0, 0.0]];
        push_v(h.corners[0], uvs[0], col, meta);
        push_v(h.corners[1], uvs[1], col, meta);
        push_v(h.corners[2], uvs[2], col, meta);
        push_v(h.corners[0], uvs[0], col, meta);
        push_v(h.corners[2], uvs[2], col, meta);
        push_v(h.corners[3], uvs[3], col, meta);

        // 2. Thermal cooling heat bloom (bright hot spot fading smoothly over 5.0 seconds).
        if is_thermal && h.age_s < THERMAL_COOL_S {
            let cool = (1.0 - h.age_s / THERMAL_COOL_S).clamp(0.0, 1.0);
            let heat_t = cool.powf(0.85);
            let scale = 2.0 + 2.4 * cool;
            let mid = [
                (h.corners[0][0] + h.corners[1][0] + h.corners[2][0] + h.corners[3][0]) * 0.25,
                (h.corners[0][1] + h.corners[1][1] + h.corners[2][1] + h.corners[3][1]) * 0.25,
                (h.corners[0][2] + h.corners[1][2] + h.corners[2][2] + h.corners[3][2]) * 0.25,
            ];
            let off = [
                h.normal[0] * 0.004,
                h.normal[1] * 0.004,
                h.normal[2] * 0.004,
            ];
            let expand = |c: [f64; 3]| {
                [
                    mid[0] + (c[0] - mid[0]) * scale as f64 + off[0],
                    mid[1] + (c[1] - mid[1]) * scale as f64 + off[1],
                    mid[2] + (c[2] - mid[2]) * scale as f64 + off[2],
                ]
            };
            let tcol = [1.0, 1.0, 1.0, alpha];
            let tmeta = [1.0, heat_t, h.seed];
            let e0 = expand(h.corners[0]);
            let e1 = expand(h.corners[1]);
            let e2 = expand(h.corners[2]);
            let e3 = expand(h.corners[3]);
            push_v(e0, uvs[0], tcol, tmeta);
            push_v(e1, uvs[1], tcol, tmeta);
            push_v(e2, uvs[2], tcol, tmeta);
            push_v(e0, uvs[0], tcol, tmeta);
            push_v(e2, uvs[2], tcol, tmeta);
            push_v(e3, uvs[3], tcol, tmeta);
        }
    }

    // 3. Camera-facing dust puffs.
    if !dust.is_empty() {
        let yaw = (yaw_deg as f64).to_radians();
        let pitch = (pitch_deg as f64).to_radians();
        let fwd = [-yaw.sin() * pitch.cos(), -pitch.sin(), yaw.cos() * pitch.cos()];
        let right = [-yaw.cos(), 0.0, -yaw.sin()];
        let up_raw = [
            right[1] * fwd[2] - right[2] * fwd[1],
            right[2] * fwd[0] - right[0] * fwd[2],
            right[0] * fwd[1] - right[1] * fwd[0],
        ];
        let up = if up_raw[1] < 0.0 {
            [-up_raw[0], -up_raw[1], -up_raw[2]]
        } else {
            up_raw
        };
        for p in dust {
            let t = (p.age / p.life.max(1e-3)).clamp(0.0, 1.0);
            let a = (1.0 - t * t) * 0.85;
            if a <= 0.01 {
                continue;
            }
            let r = ((p.rgb >> 16) & 0xFF) as f32 / 255.0;
            let g = ((p.rgb >> 8) & 0xFF) as f32 / 255.0;
            let b = (p.rgb & 0xFF) as f32 / 255.0;
            // Slight warm lift on fresh dust in thermal mode.
            let lift = if is_thermal && p.age < 0.6 {
                0.28 * (1.0 - p.age / 0.6)
            } else {
                0.0
            };
            let col = [
                (r + lift).clamp(0.0, 1.0),
                (g + lift).clamp(0.0, 1.0),
                (b + lift).clamp(0.0, 1.0),
                a,
            ];
            let meta = [2.0, 0.0, 0.0];
            let cell = p.size as f64 / 3.0 * (0.7 + 0.6 * t as f64);
            for gy in 0..3i32 {
                for gx in 0..3i32 {
                    let bit = (gy * 3 + gx) as u32;
                    if (p.pattern >> bit) & 1 == 0 && !(gx == 1 && gy == 1) {
                        continue;
                    }
                    let cx = (gx - 1) as f64 * cell;
                    let cy = (gy - 1) as f64 * cell;
                    let pt = |sx: f64, sy: f64| {
                        let x = cx + sx * cell * 0.5;
                        let y = cy + sy * cell * 0.5;
                        [
                            p.pos[0] + right[0] * x + up[0] * y,
                            p.pos[1] + right[1] * x + up[1] * y,
                            p.pos[2] + right[2] * x + up[2] * y,
                        ]
                    };
                    let p0 = pt(-1.0, 1.0);
                    let p1 = pt(-1.0, -1.0);
                    let p2 = pt(1.0, -1.0);
                    let p3 = pt(1.0, 1.0);
                    push_v(p0, [0.0, 0.0], col, meta);
                    push_v(p1, [0.0, 1.0], col, meta);
                    push_v(p2, [1.0, 1.0], col, meta);
                    push_v(p0, [0.0, 0.0], col, meta);
                    push_v(p2, [1.0, 1.0], col, meta);
                    push_v(p3, [1.0, 0.0], col, meta);
                }
            }
        }
    }
    verts
}

static PIP_HOOKED: AtomicBool = AtomicBool::new(false);
static PIP_STATE: OnceLock<Mutex<PipSharedState>> = OnceLock::new();

fn state() -> &'static Mutex<PipSharedState> {
    PIP_STATE.get_or_init(|| Mutex::new(PipSharedState::default()))
}

/// True once the `horizon_mod_render::render::*` mixin helpers have actually run at least once
/// (or we are inside a patched native build). Note: we assume enabled when `PIP_HOOKED` is set
/// by `pip_world_views` on the very first rendered frame.
pub fn is_pip_enabled() -> bool {
    PIP_HOOKED.load(Ordering::Relaxed)
}

pub fn mark_pip_hooked() {
    PIP_HOOKED.store(true, Ordering::Relaxed);
}

pub fn set_camera_request(req: PipCameraRequest) {
    if let Ok(mut s) = state().lock() {
        s.camera = req;
    }
}

pub fn clear_camera_request() {
    if let Ok(mut s) = state().lock() {
        s.camera.active = false;
    }
}

pub fn is_camera_active() -> bool {
    state().lock().is_ok_and(|s| s.camera.active)
}

/// Copies active bullet holes and dust puffs into reusable PiP buffers (no-op unless aiming
/// through a PiP scope).
pub fn sync_world_effects(
    holes: &super::shells_decals::BulletHolePool,
    dust: &super::shells_decals::DustPool,
) {
    let Ok(mut s) = state().lock() else {
        return;
    };
    if !s.camera.active {
        if !s.decals.is_empty() {
            s.decals.clear();
        }
        if !s.dust.is_empty() {
            s.dust.clear();
        }
        return;
    }
    s.decals.clear();
    s.decals.reserve(holes.holes.len());
    for h in &holes.holes {
        s.decals.push(PipDecal {
            corners: h.corners,
            normal: h.normal,
            seed: h.seed as f32,
            age_s: h.age_s,
            remaining_s: h.remaining_s,
            hot_rgb: h.hot_rgb,
        });
    }
    s.dust.clear();
    s.dust.reserve(dust.puffs.len());
    for p in &dust.puffs {
        s.dust.push(PipDustPuff {
            pos: p.pos,
            size: p.size,
            age: p.age,
            life: p.life,
            rgb: p.rgb,
            pattern: p.pattern,
        });
    }
}

/// Runs the world FX overlay callback inside `pip_world_view_drawn` with packed decal/dust
/// vertices and the reusable FX GPU state slot.
pub fn with_world_fx_draw<F>(cam: [f64; 3], f: F)
where
    F: FnOnce(u32, &[u8], &mut Option<Box<dyn Any + Send>>),
{
    let Ok(mut s) = state().lock() else {
        return;
    };
    if s.decals.is_empty() && s.dust.is_empty() {
        return;
    }
    let is_thermal = s.camera.thermal_mode >= VISION_THERMAL_WHITE_HOT - 0.1;
    let (yaw, pitch) = (s.camera.yaw, s.camera.pitch);
    let PipSharedState {
        decals,
        dust,
        fx_gpu_state,
        fx_scratch,
        ..
    } = &mut *s;
    let vert_count = write_world_fx_vertices(decals, dust, cam, yaw, pitch, is_thermal, fx_scratch);
    if vert_count > 0 {
        f(vert_count, fx_scratch.as_slice(), fx_gpu_state);
    }
}

pub fn take_camera_request() -> PipCameraRequest {
    mark_pip_hooked();
    state()
        .lock()
        .map(|s| s.camera)
        .unwrap_or_default()
}

pub fn set_draw_frame(frame: PipDrawFrame) {
    if let Ok(mut s) = state().lock() {
        s.draw = frame;
    }
}

pub fn clear_draw_frame() {
    if let Ok(mut s) = state().lock() {
        s.draw.active = false;
        s.draw.opening = 0.0;
        s.draw.reticle = None;
    }
}

/// Returns the last captured scope lens angular radius (`r / -z`) while a PiP frame is active.
pub fn last_lens_radius_ratio() -> Option<f32> {
    state()
        .lock()
        .ok()
        .filter(|s| s.draw.active && s.draw.radius_ratio > 1e-4)
        .map(|s| s.draw.radius_ratio)
}

/// Computes the secondary `WorldView` vertical FOV so that the circular lens quad displays
/// true optical magnification `zoom` relative to the world outside the scope bezel:
/// `fov = 2 * atan(radius_ratio / zoom)`. Falls back to `magnification_to_fov` before first capture.
pub fn compute_pip_fov_deg(outer_fov_deg: f32, zoom: f32, radius_ratio: Option<f32>) -> f32 {
    let z = zoom.max(1.0);
    if let Some(rr) = radius_ratio
        && rr > 1e-4
    {
        (2.0 * (rr / z).atan().to_degrees()).clamp(1.0, 170.0)
    } else {
        super::camera::magnification_to_fov(outer_fov_deg, z).clamp(1.0, 170.0)
    }
}

pub fn reset_all() {
    if let Ok(mut s) = state().lock() {
        s.camera.active = false;
        s.draw.active = false;
        s.draw.opening = 0.0;
        s.draw.reticle = None;
        s.decals.clear();
        s.dust.clear();
        s.captured_view = None;
    }
}

/// Stores the `wgpu::Texture` handle (plus format & size) returned by `world_view_drawn`.
pub fn store_captured_view(boxed: Box<dyn Any + Send>) {
    if let Ok(mut s) = state().lock() {
        s.captured_view = Some(boxed);
    }
}

/// Runs `pip_hand_drawn` against the shared GPU cache, captured view texture, and current frame.
pub fn with_hand_draw<F>(screen_size: [u32; 2], hand_view_proj: [f32; 16], f: F)
where
    F: FnOnce(
        &PipRenderPayload,
        &mut Option<Box<dyn Any + Send>>,
        &mut Option<Box<dyn Any + Send>>,
        &mut Vec<u8>,
        &mut bool,
    ),
{
    let Ok(mut s) = state().lock() else {
        return;
    };
    if !s.draw.active || s.draw.opening <= 0.01 {
        return;
    }
    let Some(payload) = PipRenderPayload::from_frame_with_hand_vp(
        s.draw.clone(),
        screen_size,
        Some(hand_view_proj),
    ) else {
        return;
    };
    let PipSharedState {
        captured_view,
        gpu_state,
        reticle_scratch,
        logged_formats,
        ..
    } = &mut *s;
    f(
        &payload,
        captured_view,
        gpu_state,
        reticle_scratch,
        logged_formats,
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn converts_scope_lens_config_to_shader_params() {
        let cfg = ScopeLensConfig {
            distortion: 0.12,
            aberration: 0.01,
            edge_width: 0.35,
            vignette_strength: 0.8,
            vignette_width: 0.3,
            tint: Some("#88CCFF".into()),
            tint_strength: 0.25,
            vision_mode: Some("THERMAL_IRONBOW".into()),
            vision_gain: 4.5,
            vision_noise: 0.04,
        };
        let p = ScopeLensParams::from_config(&cfg);
        assert!((p.vision_mode - VISION_THERMAL_IRONBOW).abs() < 1e-6);
        assert!(p.is_thermal());
        assert!((p.tint_rgb[2] - 1.0).abs() < 1e-4);
        assert!((p.vision_gain - 4.5).abs() < 1e-6);
        let bytes = p.pack_uniforms([0.0, 0.0], [0.25, 0.4], 1.5, 1.0, 0.0);
        assert_eq!(bytes.len(), 80);
        assert!(SCOPE_LENS_WGSL.contains("fs_main"));
        assert!(SCOPE_LENS_WGSL.contains("vs_main"));
        assert!(SCOPE_RETICLE_WGSL.contains("fs_main"));
    }

    #[test]
    fn maps_all_tacz_vision_modes() {
        assert_eq!(parse_vision_mode(None), VISION_NORMAL);
        assert_eq!(parse_vision_mode(Some("NORMAL")), VISION_NORMAL);
        assert_eq!(parse_vision_mode(Some("NIGHT_VISION_GREEN")), VISION_NV_GREEN);
        assert_eq!(parse_vision_mode(Some("NIGHT_VISION_WHITE")), VISION_NV_WHITE);
        assert_eq!(parse_vision_mode(Some("THERMAL_WHITE_HOT")), VISION_THERMAL_WHITE_HOT);
        assert_eq!(parse_vision_mode(Some("THERMAL_BLACK_HOT")), VISION_THERMAL_BLACK_HOT);
        assert_eq!(parse_vision_mode(Some("THERMAL_IRONBOW")), VISION_THERMAL_IRONBOW);
        assert_eq!(parse_vision_mode(Some("UNKNOWN_MODE")), VISION_NORMAL);
    }

    #[test]
    fn computes_square_lens_radii_in_ndc_preserving_aspect() {
        let frame = PipDrawFrame {
            active: true,
            center_ratio: [0.0, 0.0],
            radius_ratio: 0.2,
            opening: 1.0,
            hand_fov_deg: 70.0,
            ..PipDrawFrame::default()
        };
        let payload = PipRenderPayload::from_frame(frame, [1920, 1200]).unwrap();
        let ratio = payload.radii_ndc[1] / payload.radii_ndc[0];
        assert!((ratio - 1.6).abs() < 1e-4, "expected aspect 1.6, got {ratio}");
    }

    #[test]
    fn compute_pip_fov_matches_true_optical_magnification() {
        // With lens radius_ratio = 0.35 and zoom = 1.0, inside matches outside (no zoom jump).
        let fov_1x = compute_pip_fov_deg(70.0, 1.0, Some(0.35));
        let fov_4x = compute_pip_fov_deg(70.0, 4.0, Some(0.35));
        let fov_8x = compute_pip_fov_deg(70.0, 8.0, Some(0.35));
        assert!((fov_1x - (2.0 * (0.35_f32).atan().to_degrees())).abs() < 1e-3);
        assert!(fov_4x < fov_1x && fov_8x < fov_4x);
        // Fallback when no lens capture is ready yet uses standard magnification_to_fov.
        let fb = compute_pip_fov_deg(70.0, 4.0, None);
        assert!((fb - super::super::camera::magnification_to_fov(70.0, 4.0)).abs() < 1e-3);
    }

    #[test]
    fn thermal_bullet_holes_emit_cooling_bloom_for_five_seconds() {
        let decal = PipDecal {
            corners: [
                [-0.065, 1.004, -0.065],
                [-0.065, 1.004, 0.065],
                [0.065, 1.004, 0.065],
                [0.065, 1.004, -0.065],
            ],
            normal: [0.0, 1.0, 0.0],
            seed: 0.0,
            age_s: 0.5,
            remaining_s: 14.5,
            hot_rgb: 0xFF2E14,
        };
        let mut buf = Vec::new();
        // Normal optical scope: 1 decal = 6 vertices.
        assert_eq!(write_world_fx_vertices(&[decal], &[], [0.0; 3], 0.0, 0.0, false, &mut buf), 6);
        // Thermal scope while fresh (0.5s < 5.0s): decal (6) + heat bloom (6) = 12 vertices.
        assert_eq!(write_world_fx_vertices(&[decal], &[], [0.0; 3], 0.0, 0.0, true, &mut buf), 12);
        assert_eq!(buf.len(), 12 * 48);
        // Thermal scope after cooling (5.5s >= 5.0s): only dark crater (6 vertices).
        let cooled = PipDecal { age_s: 5.5, remaining_s: 9.5, ..decal };
        assert_eq!(write_world_fx_vertices(&[cooled], &[], [0.0; 3], 0.0, 0.0, true, &mut buf), 6);
        assert!(SCOPE_WORLD_FX_WGSL.contains("fs_main"));
    }

    #[test]
    fn hand_vp_extraction_cancels_camera_view_and_projects_bob_offset() {
        let (yaw, pitch) = (37.5_f32, -18.25_f32);
        let view = horizon_view_matrix(yaw, pitch);
        let aspect = 16.0_f32 / 9.0;
        let tan_half = (70.0_f32 * 0.5).to_radians().tan();
        // Column-major perspective (y up, -z forward) + synthetic bob shift in X/Y.
        let bob_proj = [
            1.0 / (tan_half * aspect), 0.0, 0.0, 0.0,
            0.0, 1.0 / tan_half, 0.0, 0.0,
            0.0, 0.0, -1.0, -1.0,
            0.08, -0.05, 0.0, 0.0,
        ];
        let hand_view_proj = mul_mat4(&bob_proj, &view);
        let extracted = extract_hand_vp_view_space(&hand_view_proj, yaw, pitch);
        for (i, (a, b)) in extracted.iter().zip(bob_proj.iter()).enumerate() {
            assert!((a - b).abs() < 1e-4, "matrix[{i}]: got {a}, expected {b}");
        }

        let frame = PipDrawFrame {
            active: true,
            opening: 1.0,
            lens_center_view: [0.0, 0.0, -1.0],
            lens_edge_view: [0.2, 0.0, -1.0],
            cam_yaw: yaw,
            cam_pitch: pitch,
            hand_fov_deg: 70.0,
            ..Default::default()
        };
        let payload = PipRenderPayload::from_frame_with_hand_vp(frame, [1600, 900], Some(hand_view_proj))
            .expect("payload");
        // Center shifts by the exact bob translation in NDC!
        assert!((payload.center_ndc[0] - 0.08).abs() < 1e-4);
        assert!((payload.center_ndc[1] - (-0.05)).abs() < 1e-4);
        assert!((payload.radii_ndc[0] - 0.2 / (tan_half * aspect)).abs() < 1e-4);
        assert!((payload.radii_ndc[1] - 0.2 / tan_half).abs() < 1e-4);
    }
}
