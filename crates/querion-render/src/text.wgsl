struct Viewport {
    size: vec2<f32>,
    srgb: f32,
    pad: f32,
}

@group(0) @binding(0) var<uniform> viewport: Viewport;
@group(1) @binding(0) var mask_glyphs: texture_2d<f32>;
@group(1) @binding(1) var color_glyphs: texture_2d<f32>;

struct Instance {
    @location(0) position: vec2<i32>,
    @location(1) size: u32,
    @location(2) atlas: u32,
    @location(3) color: u32,
    @location(4) mask: u32,
}

struct Varyings {
    @builtin(position) position: vec4<f32>,
    @location(0) color: vec4<f32>,
    @location(1) texel: vec2<f32>,
    @location(2) @interpolate(flat) mask: u32,
}

fn srgb_to_linear(c: f32) -> f32 {
    if c <= 0.04045 {
        return c / 12.92;
    }
    return pow((c + 0.055) / 1.055, 2.4);
}

fn unpack(c: u32) -> vec4<f32> {
    let raw = vec4<f32>(
        f32((c >> 16u) & 0xffu),
        f32((c >> 8u) & 0xffu),
        f32(c & 0xffu),
        f32(c >> 24u),
    ) / 255.0;
    if viewport.srgb < 0.5 {
        return raw;
    }
    return vec4<f32>(srgb_to_linear(raw.r), srgb_to_linear(raw.g), srgb_to_linear(raw.b), raw.a);
}

@vertex
fn vs_main(@builtin(vertex_index) index: u32, instance: Instance) -> Varyings {
    let corner = vec2<u32>(index & 1u, (index >> 1u) & 1u);
    let size = vec2<u32>(instance.size & 0xffffu, instance.size >> 16u);
    let offset = size * corner;
    let pixel = vec2<f32>(instance.position + vec2<i32>(offset));
    let atlas = vec2<u32>(instance.atlas & 0xffffu, instance.atlas >> 16u) + offset;
    var out: Varyings;
    out.position = vec4<f32>(
        pixel.x / viewport.size.x * 2.0 - 1.0,
        1.0 - pixel.y / viewport.size.y * 2.0,
        0.0,
        1.0,
    );
    out.color = unpack(instance.color);
    out.texel = vec2<f32>(atlas);
    out.mask = instance.mask;
    return out;
}

@fragment
fn fs_main(in: Varyings) -> @location(0) vec4<f32> {
    let texel = vec2<i32>(floor(in.texel));
    if in.mask == 0u {
        return textureLoad(color_glyphs, texel, 0);
    }
    return vec4<f32>(in.color.rgb, in.color.a * textureLoad(mask_glyphs, texel, 0).r);
}
