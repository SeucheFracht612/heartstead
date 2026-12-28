// Solid boxes. Each has six sides of two triangles, computed from the number of the vertex.

struct View {
    matrix: mat4x4<f32>,
}
var<immediate> view: View;

struct BoxData {
    low: vec3<f32>,
    color: u32,
    size: vec3<f32>,
    unused: u32,
}
@group(0) @binding(0) var<storage, read> boxes: array<BoxData>;

struct Corner {
    @builtin(position) at: vec4<f32>,
    @location(0) @interpolate(flat) color: vec3<f32>,
}

// In the order -x, +x, -y, +y, -z, +z.
const BRIGHTNESS = array<f32, 6>(0.6, 0.7, 0.4, 1.0, 0.8, 0.9);

@vertex
fn vertex(@builtin(vertex_index) number: u32, @builtin(instance_index) index: u32) -> Corner {
    let side = number / 6u;
    let axis = side / 2u;
    let high = side % 2u;

    // The corners of a square, counter-clockwise: (0,0) (1,0) (1,1) and (0,0) (1,1) (0,1).
    let step = number % 6u;
    let first = (0x16u >> step) & 1u;
    let second = (0x34u >> step) & 1u;

    // Sides that face the other way swap the two, so that every side is counter-clockwise when
    // seen from outside.
    var corner = vec3<f32>(0.0);
    corner[axis] = f32(high);
    corner[(axis + 1u) % 3u] = f32(select(second, first, high == 1u));
    corner[(axis + 2u) % 3u] = f32(select(first, second, high == 1u));

    let shape = boxes[index];
    var out: Corner;
    out.at = view.matrix * vec4<f32>(shape.low + corner * shape.size, 1.0);
    out.color = to_linear(unpack4x8unorm(shape.color).rgb) * BRIGHTNESS[side];
    return out;
}

@fragment
fn fragment(in: Corner) -> @location(0) vec4<f32> {
    return vec4<f32>(in.color, 1.0);
}
