// The rectangles of chunk meshes. Each has four corners, computed from the number of the vertex.

struct View {
    matrix: mat4x4<f32>,
    // Where the camera is inside its voxel.
    offset: vec3<f32>,
    // By how many metres to enlarge a rectangle for each metre of distance.
    enlarge: f32,
}
var<immediate> view: View;

struct DrawData {
    // From the camera's voxel to the chunk, in voxels.
    origin: vec3<i32>,
    side: u32,
}
@group(0) @binding(0) var<storage, read> draws: array<DrawData>;
@group(0) @binding(1) var<storage, read> materials: array<u32>;
@group(1) @binding(0) var<storage, read> quads: array<vec2<u32>>;

struct Corner {
    @builtin(position) at: vec4<f32>,
    @location(0) @interpolate(flat) color: vec3<f32>,
}

@vertex
fn vertex(@builtin(vertex_index) number: u32, @builtin(instance_index) index: u32) -> Corner {
    let draw = draws[index];
    let axis = draw.side / 2u;

    // See `Quad` in hs_render for the order of the bits.
    let quad = quads[number / 4u];
    let plane = quad.x & 0x3ffu;
    let low = vec2<u32>(quad.x >> 10u, quad.x >> 19u) & vec2<u32>(0x1ffu);
    let size = vec2<u32>((quad.x >> 28u) | (quad.y << 4u), quad.y >> 5u) & vec2<u32>(0x1ffu);
    let material = (quad.y >> 14u) & 0xffffu;

    // The corners of a square, counter-clockwise: (0,0) (1,0) (1,1) (0,1).
    let step = number % 4u;
    var corner = vec2<u32>((0x6u >> step) & 1u, (0xcu >> step) & 1u);
    // On these sides, that would be clockwise when seen from outside.
    if draw.side == 1u || draw.side == 3u || draw.side == 4u {
        corner = corner.yx;
    }
    let across = low + corner * (size + 1u);

    // All of this is exact, so the same corner of two chunks ends up in the same place.
    let at = vec3<f32>(draw.origin) + place(axis, f32(plane), vec2<f32>(across)) / 16.0;
    let outwards = place(axis, 0.0, vec2<f32>(corner) * 2.0 - 1.0);

    // Rounding would leave gaps where the corner of one rectangle lies on the edge of another. So
    // each reaches over its edges by a small part of a pixel. The distance is negative behind the
    // camera. That way, it changes evenly along an edge that passes the camera, and the edge is
    // right wherever it can be seen.
    var from_camera = at - view.offset;
    let distance = (view.matrix * vec4<f32>(from_camera, 1.0)).w;
    from_camera += outwards * distance * view.enlarge;

    var out: Corner;
    out.at = view.matrix * vec4<f32>(from_camera, 1.0);
    out.color = to_linear(unpack4x8unorm(materials[material]).rgb) * BRIGHTNESS[draw.side];
    return out;
}

// Turns a position on a side into x, y, and z.
fn place(axis: u32, plane: f32, across: vec2<f32>) -> vec3<f32> {
    if axis == 0u {
        return vec3<f32>(plane, across.y, across.x);
    }
    if axis == 1u {
        return vec3<f32>(across.x, plane, across.y);
    }
    return vec3<f32>(across, plane);
}

@fragment
fn fragment(in: Corner) -> @location(0) vec4<f32> {
    return vec4<f32>(in.color, 1.0);
}
