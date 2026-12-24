// Colour inputs are sRGB-encoded; shading and blending run in linear light
// and the sRGB render target encodes the result on write.

fn srgb_to_linear(srgb: vec3<f32>) -> vec3<f32> {
    let c = max(srgb, vec3<f32>(0.0));
    let low = c / 12.92;
    let high = pow((c + vec3<f32>(0.055)) / 1.055, vec3<f32>(2.4));
    return select(high, low, c <= vec3<f32>(0.04045));
}
