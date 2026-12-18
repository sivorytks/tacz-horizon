//! PiP scope lens shader parameters (`scope_shader.wgsl`).

use super::display_data::ScopeLensConfig;

/// Embedded WGSL source for the TaCZ scope lens shader.
pub const SCOPE_LENS_WGSL: &str = r#"// TaCZ PiP scope lens WGSL post-processing shader (distortion, chromatic aberration, vignette, reticle, thermal).

struct ScopeUniforms {
    distortion: f32,
    aberration: f32,
    edge_width: f32,
    vignette_strength: f32,
    vignette_width: f32,
    tint_r: f32,
    tint_g: f32,
    tint_b: f32,
    tint_strength: f32,
    thermal_mode: f32,
    _pad0: f32,
    _pad1: f32,
}

@group(0) @binding(0) var scope_tex: texture_2d<f32>;
@group(0) @binding(1) var scope_sampler: sampler;
@group(0) @binding(2) var<uniform> u: ScopeUniforms;

@fragment
fn fs_main(@location(0) uv: vec2<f32>) -> @location(0) vec4<f32> {
    let centered = uv * 2.0 - vec2<f32>(1.0, 1.0);
    let r2 = dot(centered, centered);
    let r = sqrt(r2);

    if r > 1.0 {
        return vec4<f32>(0.0, 0.0, 0.0, 0.0);
    }

    let dist_uv = centered * (1.0 + u.distortion * r2) * 0.5 + vec2<f32>(0.5, 0.5);
    let offset = centered * u.aberration * r2;
    let cr = textureSample(scope_tex, scope_sampler, dist_uv + offset).r;
    let cg = textureSample(scope_tex, scope_sampler, dist_uv).g;
    let cb = textureSample(scope_tex, scope_sampler, dist_uv - offset).b;
    var color = vec3<f32>(cr, cg, cb);

    if u.thermal_mode > 0.5 {
        let luma = dot(color, vec3<f32>(0.299, 0.587, 0.114));
        color = mix(vec3<f32>(0.08, 0.12, 0.28), vec3<f32>(1.0, 0.85, 0.35), luma);
    }

    let tint = vec3<f32>(u.tint_r, u.tint_g, u.tint_b);
    color = mix(color, color * tint, clamp(u.tint_strength, 0.0, 1.0));

    let vig_start = max(0.0, 1.0 - u.vignette_width);
    let vig = smoothstep(vig_start, 1.0, r) * u.vignette_strength;
    color *= max(0.0, 1.0 - vig);

    if r > (1.0 - u.edge_width) {
        return vec4<f32>(0.02, 0.02, 0.02, 1.0);
    }

    return vec4<f32>(color, 1.0);
}
"#;

/// Packed GPU uniform buffer layout matching `ScopeUniforms` in `scope_shader.wgsl`.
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
    pub thermal_mode: f32,
}

impl Default for ScopeLensParams {
    fn default() -> Self {
        Self {
            distortion: 0.08,
            aberration: 0.006,
            edge_width: 0.04,
            vignette_strength: 0.65,
            vignette_width: 0.25,
            tint_rgb: [1.0, 1.0, 1.0],
            tint_strength: 0.0,
            thermal_mode: 0.0,
        }
    }
}

impl ScopeLensParams {
    pub fn from_config(cfg: &ScopeLensConfig) -> Self {
        let mut p = Self {
            distortion: cfg.distortion,
            aberration: cfg.aberration,
            edge_width: cfg.edge_width,
            vignette_strength: cfg.vignette_strength,
            vignette_width: cfg.vignette_width,
            tint_rgb: [1.0, 1.0, 1.0],
            tint_strength: cfg.tint_strength,
            thermal_mode: if cfg.vision_mode.as_deref() == Some("thermal") {
                1.0
            } else {
                0.0
            },
        };
        if let Some(hex) = &cfg.tint
            && let Some(rgb) = parse_hex_rgb(hex)
        {
            p.tint_rgb = rgb;
        }
        p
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn converts_scope_lens_config_to_shader_params() {
        let cfg = ScopeLensConfig {
            distortion: 0.12,
            aberration: 0.01,
            edge_width: 0.05,
            vignette_strength: 0.8,
            vignette_width: 0.3,
            tint: Some("#88CCFF".into()),
            tint_strength: 0.25,
            vision_mode: Some("thermal".into()),
        };
        let p = ScopeLensParams::from_config(&cfg);
        assert!((p.thermal_mode - 1.0).abs() < 1e-6);
        assert!((p.tint_rgb[2] - 1.0).abs() < 1e-4);
        assert!(SCOPE_LENS_WGSL.contains("fs_main"));
    }
}
