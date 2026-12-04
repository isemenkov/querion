struct Viewport {
    size: vec2<f32>,
    pad: vec2<f32>,
}

@group(0) @binding(0) var<uniform> viewport: Viewport;

struct Instance {
    @location(0) bounds: vec4<f32>,
    @location(1) ab: vec4<f32>,
    @location(2) c_width_radius: vec4<f32>,
    @location(3) color: vec4<f32>,
    @location(4) kind: u32,
}

struct Varyings {
    @builtin(position) position: vec4<f32>,
    @location(0) @interpolate(flat) ab: vec4<f32>,
    @location(1) @interpolate(flat) c_width_radius: vec4<f32>,
    @location(2) @interpolate(flat) color: vec4<f32>,
    @location(3) @interpolate(flat) kind: u32,
}

@vertex
fn vs_main(@builtin(vertex_index) index: u32, instance: Instance) -> Varyings {
    let corner = vec2<f32>(f32(index & 1u), f32(index >> 1u));
    let pixel = mix(instance.bounds.xy, instance.bounds.zw, corner);
    let ndc = vec2<f32>(pixel.x / viewport.size.x * 2.0 - 1.0, 1.0 - pixel.y / viewport.size.y * 2.0);
    var out: Varyings;
    out.position = vec4<f32>(ndc, 0.0, 1.0);
    out.ab = instance.ab;
    out.c_width_radius = instance.c_width_radius;
    out.color = instance.color;
    out.kind = instance.kind;
    return out;
}

fn dot2(v: vec2<f32>) -> f32 {
    return dot(v, v);
}

fn segment(p: vec2<f32>, a: vec2<f32>, b: vec2<f32>) -> f32 {
    let pa = p - a;
    let ba = b - a;
    let h = clamp(dot(pa, ba) / max(dot(ba, ba), 1e-12), 0.0, 1.0);
    return length(pa - ba * h);
}

// Squared distance from p to the quadratic at t, after two Newton steps
// on the foot point: the closed-form roots lose precision on curves
// close to straight.
fn quadratic_at(d: vec2<f32>, a: vec2<f32>, b: vec2<f32>, start: f32) -> f32 {
    var t = start;
    for (var i = 0; i < 2; i++) {
        let q = d + (2.0 * a + b * t) * t;
        let tangent = 2.0 * (a + b * t);
        let f = dot(q, tangent);
        let slope = dot(tangent, tangent) + 2.0 * dot(q, b);
        if (abs(slope) > 1e-12) {
            t = clamp(t - f / slope, 0.0, 1.0);
        }
    }
    return dot2(d + (2.0 * a + b * t) * t);
}

// Inigo Quilez, "2D distance functions": quadratic Bézier.
fn quadratic(p: vec2<f32>, start: vec2<f32>, control: vec2<f32>, end: vec2<f32>) -> f32 {
    let a = control - start;
    let b = start - 2.0 * control + end;
    let d = start - p;
    let ends = min(dot2(d), dot2(end - p));
    let bb = dot(b, b);
    if (bb < 1e-6) {
        return segment(p, start, end);
    }
    let kk = 1.0 / bb;
    let kx = kk * dot(a, b);
    let ky = kk * (2.0 * dot(a, a) + dot(d, b)) / 3.0;
    let kz = kk * dot(d, a);
    let pp = ky - kx * kx;
    let p3 = pp * pp * pp;
    let q = kx * (2.0 * kx * kx - 3.0 * ky) + kz;
    let h = q * q + 4.0 * p3;
    var best = ends;
    if (h >= 0.0) {
        let s = sqrt(h);
        let x = (vec2<f32>(s, -s) - q) / 2.0;
        let uv = sign(x) * pow(abs(x), vec2<f32>(1.0 / 3.0));
        let t = clamp(uv.x + uv.y - kx, 0.0, 1.0);
        best = min(best, quadratic_at(d, a, b, t));
    } else {
        let z = sqrt(-pp);
        let v = acos(clamp(q / (pp * z * 2.0), -1.0, 1.0)) / 3.0;
        let m = cos(v);
        let n = sin(v) * 1.732050808;
        let t = clamp(vec2<f32>(m + m, -n - m) * z - kx, vec2<f32>(0.0), vec2<f32>(1.0));
        best = min(best, min(quadratic_at(d, a, b, t.x), quadratic_at(d, a, b, t.y)));
    }
    return sqrt(best);
}

fn round_box(p: vec2<f32>, half: vec2<f32>, radius: f32) -> f32 {
    let q = abs(p) - half + radius;
    return min(max(q.x, q.y), 0.0) + length(max(q, vec2<f32>(0.0))) - radius;
}

@fragment
fn fs_main(in: Varyings) -> @location(0) vec4<f32> {
    let p = in.position.xy;
    let a = in.ab.xy;
    let b = in.ab.zw;
    let c = in.c_width_radius.xy;
    let half_width = in.c_width_radius.z;
    let radius = in.c_width_radius.w;
    var d: f32;
    switch in.kind {
        case 0u: {
            d = segment(p, a, b) - half_width;
        }
        case 1u: {
            d = quadratic(p, a, b, c) - half_width;
        }
        case 2u: {
            d = length(p - a) - radius;
        }
        case 3u: {
            d = abs(length(p - a) - radius) - half_width;
        }
        default: {
            d = round_box(p - a, b, radius);
        }
    }
    return in.color * clamp(0.5 - d, 0.0, 1.0);
}
