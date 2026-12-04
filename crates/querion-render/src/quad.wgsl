struct Viewport {
    size: vec2<f32>,
    pad: vec2<f32>,
}

@group(0) @binding(0) var<uniform> viewport: Viewport;

struct Instance {
    @location(0) rect: vec4<f32>,
    @location(1) color: vec4<f32>,
    @location(2) outside: vec4<f32>,
    @location(3) arc: vec4<f32>,
}

struct Varyings {
    @builtin(position) position: vec4<f32>,
    @location(0) color: vec4<f32>,
    @location(1) outside: vec4<f32>,
    @location(2) @interpolate(flat) arc: vec4<f32>,
}

@vertex
fn vs_main(@builtin(vertex_index) index: u32, instance: Instance) -> Varyings {
    let corner = vec2<f32>(f32(index & 1u), f32(index >> 1u));
    let pixel = mix(instance.rect.xy, instance.rect.zw, corner);
    let ndc = vec2<f32>(pixel.x / viewport.size.x * 2.0 - 1.0, 1.0 - pixel.y / viewport.size.y * 2.0);
    var out: Varyings;
    out.position = vec4<f32>(ndc, 0.0, 1.0);
    out.color = instance.color;
    out.outside = instance.outside;
    out.arc = instance.arc;
    return out;
}

fn outward(code: f32) -> vec2<f32> {
    if code < 1.5 {
        return vec2<f32>(-1.0, -1.0);
    }
    if code < 2.5 {
        return vec2<f32>(1.0, -1.0);
    }
    if code < 3.5 {
        return vec2<f32>(-1.0, 1.0);
    }
    return vec2<f32>(1.0, 1.0);
}

@fragment
fn fs_main(in: Varyings) -> @location(0) vec4<f32> {
    if in.arc.w < 0.5 {
        return in.color;
    }
    let beyond = max((in.position.xy - in.arc.xy) * outward(in.arc.w), vec2<f32>(0.0));
    let coverage = clamp(0.5 - (length(beyond) - in.arc.z), 0.0, 1.0);
    return mix(in.outside, in.color, coverage);
}
