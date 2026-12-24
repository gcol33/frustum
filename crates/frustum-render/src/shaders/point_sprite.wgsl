// Points as camera-facing discs whose diameter is given in pixels

struct PointInstance {
    @location(0) position: vec3<f32>,
    @location(1) size: f32,            // diameter in pixels
    @location(2) color: vec3<f32>,
}

struct VertexOutput {
    @builtin(position) clip_position: vec4<f32>,
    @location(0) color: vec3<f32>,
    @location(1) uv: vec2<f32>,
}

@vertex
fn vs_main(
    in: PointInstance,
    @builtin(vertex_index) vertex_index: u32,
) -> VertexOutput {
    let corner = quad_corner(vertex_index);
    var clip = screen.view_proj * vec4<f32>(in.position, 1.0);
    let offset = pixel_offset(corner * in.size * 0.5, clip);
    clip = vec4<f32>(clip.xy + offset, clip.zw);

    var out: VertexOutput;
    out.clip_position = clip;
    out.color = in.color;
    out.uv = corner;
    return out;
}

@fragment
fn fs_main(in: VertexOutput) -> @location(0) vec4<f32> {
    if (dot(in.uv, in.uv) > 1.0) {
        discard;
    }
    return vec4<f32>(srgb_to_linear(in.color), 1.0);
}
