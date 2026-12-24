// Shared by the pipelines that draw one screen-space quad per instance

struct ScreenUniforms {
    view_proj: mat4x4<f32>,
    viewport: vec4<f32>,  // xy = render target size in pixels, zw unused
}

@group(0) @binding(0)
var<uniform> screen: ScreenUniforms;

// Corner of the unit quad for a vertex of its two triangles, in [-1, 1]^2
fn quad_corner(vertex_index: u32) -> vec2<f32> {
    var corners = array<vec2<f32>, 6>(
        vec2<f32>(-1.0, -1.0),
        vec2<f32>( 1.0, -1.0),
        vec2<f32>(-1.0,  1.0),
        vec2<f32>(-1.0,  1.0),
        vec2<f32>( 1.0, -1.0),
        vec2<f32>( 1.0,  1.0),
    );
    return corners[vertex_index];
}

// Clip-space displacement that moves a vertex at clip position `clip` by
// `pixels` on screen
fn pixel_offset(pixels: vec2<f32>, clip: vec4<f32>) -> vec2<f32> {
    return pixels * 2.0 / screen.viewport.xy * clip.w;
}
