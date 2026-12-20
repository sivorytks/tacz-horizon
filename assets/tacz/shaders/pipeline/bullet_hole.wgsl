fn pipeline_fragment(input: PipelineInput) -> vec4<f32> {
    let seed = floor(input.uv.x);
    let uv01 = vec2<f32>(
        clamp((fract(input.uv.x) - 0.01) / 0.98, 0.0, 0.9999),
        clamp(input.uv.y, 0.0, 0.9999)
    );

    let q = (floor(uv01 * 10.0) + vec2<f32>(0.5, 0.5)) / 10.0;
    let d = q - vec2<f32>(0.5, 0.5);
    let ang = atan2(d.y, d.x);
    let jag = 0.88
        + 0.14 * sin(ang * 4.0 + seed * 2.1)
        + 0.08 * cos(ang * 7.0 - seed * 1.3);
    let r = length(d) / max(jag, 0.25);

    if (r >= 0.50) {
        return vec4<f32>(0.0, 0.0, 0.0, 0.0);
    }

    // Occlude bullet holes hidden behind closer opaque geometry (`RenderPipeline::reads_scene_depth`).
    let frag_dist = distance(input.position, frame.eye);
    let scene_dist = pipeline_scene_distance(input);
    let vis = 1.0 - smoothstep(0.06, 0.18, frag_dist - scene_dist);
    if (vis <= 0.005) {
        return vec4<f32>(0.0, 0.0, 0.0, 0.0);
    }

    let heat = clamp(max(input.color.r, max(input.color.g, input.color.b)), 0.0, 1.0);

    var rgb = vec3<f32>(0.0, 0.0, 0.0);
    var base_a = 0.0;

    if (r < 0.23) {
        let crater = vec3<f32>(0.015, 0.012, 0.012);
        let molten = input.color.rgb * 2.4 + vec3<f32>(1.1, 0.45, 0.05) * heat * heat;
        rgb = crater + molten;
        base_a = 0.94;
    } else if (r < 0.36) {
        let soot = vec3<f32>(0.04, 0.035, 0.035);
        let rim = 1.0 - smoothstep(0.22, 0.36, r);
        rgb = soot + input.color.rgb * 1.15 * rim;
        base_a = 0.80;
    } else {
        let soot = vec3<f32>(0.03, 0.028, 0.028);
        let halo_falloff = 1.0 - smoothstep(0.34, 0.50, r);
        let warm = clamp((heat - 0.2) / 0.8, 0.0, 1.0);
        rgb = soot + input.color.rgb * 0.35 * warm * halo_falloff;
        base_a = halo_falloff * 0.45;
    }

    return vec4<f32>(rgb, clamp(base_a * input.color.a * vis, 0.0, 1.0));
}
