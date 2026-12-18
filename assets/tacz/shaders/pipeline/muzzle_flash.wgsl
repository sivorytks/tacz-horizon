fn pipeline_fragment(input: PipelineInput) -> vec4<f32> {
    let p = input.uv * 2.0 - vec2<f32>(1.0, 1.0);
    let r = length(p);
    let ang = atan2(p.y, p.x);

    let lobes = 0.65 + 0.35 * sin(ang * 5.0 + 0.6) * cos(ang * 3.0 - 0.4);
    let spike = exp(-r * r * (7.5 / max(lobes, 0.25)));
    let core = exp(-r * r * 26.0);
    let halo = exp(-r * r * 3.2) * 0.45;
    let edge = 1.0 - smoothstep(0.72, 1.0, r);

    let rgb = input.color.rgb * (halo + spike * 1.45) + vec3<f32>(1.6, 1.35, 0.85) * core;
    let a = clamp((halo + spike + core) * edge * input.color.a, 0.0, 1.0);
    return vec4<f32>(rgb * edge, a);
}
