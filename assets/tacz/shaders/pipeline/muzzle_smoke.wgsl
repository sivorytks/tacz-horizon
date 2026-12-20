fn pipeline_fragment(input: PipelineInput) -> vec4<f32> {
    let seed = floor(input.uv.x);
    let u = fract(input.uv);
    let p = u * 2.0 - vec2<f32>(1.0, 1.0);
    let r = length(p);
    let ang = atan2(p.y, p.x);

    let wobble = 0.82
        + 0.14 * sin(ang * 3.0 + seed * 1.7)
        + 0.08 * cos(ang * 5.0 - seed * 2.3);
    let nr = r / max(wobble, 0.25);

    let density = 1.0 - smoothstep(0.15, 1.0, nr);
    let edge = 1.0 - smoothstep(0.88, 1.0, r);
    // Soft-particle fade against the opaque world depth copy (`RenderPipeline::reads_scene_depth`).
    let frag_dist = distance(input.position, frame.eye);
    let scene_dist = pipeline_scene_distance(input);
    let soft_depth = clamp((scene_dist - frag_dist) / 0.35, 0.0, 1.0);
    let soft = density * density * edge * soft_depth;
    let shade = 0.88 + 0.18 * clamp(1.0 - nr, 0.0, 1.0);

    return vec4<f32>(input.color.rgb * shade, soft * input.color.a);
}
