// Line segments as screen-space quads whose width is given in pixels

struct SegmentInstance {
    @location(0) start: vec3<f32>,
    @location(1) end: vec3<f32>,
    @location(2) color: vec3<f32>,
    @location(3) width: f32,           // in pixels
}

struct VertexOutput {
    @builtin(position) clip_position: vec4<f32>,
    @location(0) color: vec3<f32>,
}

// A clip-space position outside the depth range, so that a quad made of
// such vertices is discarded
const CULLED = vec4<f32>(0.0, 0.0, -1.0, 1.0);

@vertex
fn vs_main(
    in: SegmentInstance,
    @builtin(vertex_index) vertex_index: u32,
) -> VertexOutput {
    var out: VertexOutput;
    out.color = in.color;

    var a = screen.view_proj * vec4<f32>(in.start, 1.0);
    var b = screen.view_proj * vec4<f32>(in.end, 1.0);

    // Cut the segment at the near plane (z = 0) so that both ends can be
    // projected to the screen
    if (a.z < 0.0 && b.z < 0.0) {
        out.clip_position = CULLED;
        return out;
    }
    if (a.z < 0.0) {
        a = mix(a, b, a.z / (a.z - b.z));
    } else if (b.z < 0.0) {
        b = mix(b, a, b.z / (b.z - a.z));
    }

    let half_viewport = screen.viewport.xy * 0.5;
    let along = b.xy / b.w * half_viewport - a.xy / a.w * half_viewport;
    let length_px = length(along);
    if (length_px < 1e-6) {
        out.clip_position = CULLED;
        return out;
    }
    let direction = along / length_px;
    let normal = vec2<f32>(-direction.y, direction.x);

    // corner.x selects the end of the segment, corner.y the side of the line
    let corner = quad_corner(vertex_index);
    var clip = a;
    if (corner.x > 0.0) {
        clip = b;
    }
    let offset = pixel_offset(normal * corner.y * in.width * 0.5, clip);
    out.clip_position = vec4<f32>(clip.xy + offset, clip.zw);
    return out;
}

@fragment
fn fs_main(in: VertexOutput) -> @location(0) vec4<f32> {
    return vec4<f32>(srgb_to_linear(in.color), 1.0);
}
