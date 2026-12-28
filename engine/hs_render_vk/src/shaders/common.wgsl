
// Added to the end of every other shader.

// How bright each side is, in the order -x, +x, -y, +y, -z, +z.
const BRIGHTNESS = array<f32, 6>(0.6, 0.7, 0.4, 1.0, 0.8, 0.9);

fn to_linear(srgb: vec3<f32>) -> vec3<f32> {
    let low = srgb / 12.92;
    let high = pow((srgb + 0.055) / 1.055, vec3<f32>(2.4));
    return select(high, low, srgb <= vec3<f32>(0.04045));
}
