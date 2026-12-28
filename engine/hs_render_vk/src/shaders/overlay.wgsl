// Flat triangles on top of the picture.

struct View {
    // From pixels to positions in the picture.
    matrix: mat4x4<f32>,
}
var<immediate> view: View;

// Separate numbers, because vectors would add gaps.
struct OverlayVertex {
    x: f32,
    y: f32,
    u: f32,
    v: f32,
    color: u32,
}
@group(0) @binding(2) var<storage, read> vertices: array<OverlayVertex>;
@group(1) @binding(0) var image: texture_2d<f32>;
@group(1) @binding(1) var smooth_sampler: sampler;

struct Corner {
    @builtin(position) at: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) color: vec4<f32>,
}

@vertex
fn vertex(@builtin(vertex_index) number: u32) -> Corner {
    let corner = vertices[number];
    var out: Corner;
    out.at = view.matrix * vec4<f32>(corner.x, corner.y, 0.0, 1.0);
    out.uv = vec2<f32>(corner.u, corner.v);
    out.color = unpack4x8unorm(corner.color);
    return out;
}

@fragment
fn fragment(in: Corner) -> @location(0) vec4<f32> {
    let color = in.color * textureSample(image, smooth_sampler, in.uv);
    return vec4<f32>(to_linear(color.rgb), color.a);
}
