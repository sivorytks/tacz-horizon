// TaCZ PiP scope lens WGSL post-processing shader (distortion, chromatic aberration, vignette, reticle, thermal).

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

    // Barrel distortion
    let dist_uv = centered * (1.0 + u.distortion * r2) * 0.5 + vec2<f32>(0.5, 0.5);

    // Chromatic aberration
    let offset = centered * u.aberration * r2;
    let cr = textureSample(scope_tex, scope_sampler, dist_uv + offset).r;
    let cg = textureSample(scope_tex, scope_sampler, dist_uv).g;
    let cb = textureSample(scope_tex, scope_sampler, dist_uv - offset).b;
    var color = vec3<f32>(cr, cg, cb);

    // Optional thermal vision tint
    if u.thermal_mode > 0.5 {
        let luma = dot(color, vec3<f32>(0.299, 0.587, 0.114));
        color = mix(vec3<f32>(0.08, 0.12, 0.28), vec3<f32>(1.0, 0.85, 0.35), luma);
    }

    // Lens tint
    let tint = vec3<f32>(u.tint_r, u.tint_g, u.tint_b);
    color = mix(color, color * tint, clamp(u.tint_strength, 0.0, 1.0));

    // Vignette & scope tube edge
    let vig_start = max(0.0, 1.0 - u.vignette_width);
    let vig = smoothstep(vig_start, 1.0, r) * u.vignette_strength;
    color *= max(0.0, 1.0 - vig);

    if r > (1.0 - u.edge_width) {
        return vec4<f32>(0.02, 0.02, 0.02, 1.0);
    }

    return vec4<f32>(color, 1.0);
}
