// Lines that are one pixel wide.

struct View {
    matrix: mat4x4<f32>,
}
var<immediate> view: View;

struct LineData {
    start: vec3<f32>,
    color: u32,
    end: vec3<f32>,
    unused: u32,
}
@group(0) @binding(1) var<storage, read> lines: array<LineData>;

struct End {
    @builtin(position) at: vec4<f32>,
    @location(0) @interpolate(flat) color: vec3<f32>,
}

@vertex
fn vertex(@builtin(vertex_index) number: u32, @builtin(instance_index) index: u32) -> End {
    let line = lines[index];
    var out: End;
    out.at = view.matrix * vec4<f32>(select(line.end, line.start, number == 0u), 1.0);
    out.color = to_linear(unpack4x8unorm(line.color).rgb);
    return out;
}

@fragment
fn fragment(in: End) -> @location(0) vec4<f32> {
    return vec4<f32>(in.color, 1.0);
}
