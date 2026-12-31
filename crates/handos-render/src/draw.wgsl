// One pipeline for the ordered quads in instance.rs. See soft.rs for the CPU equations.
@group(0) @binding(0) var<uniform> size: vec2f;
@group(1) @binding(0) var pixels: texture_2d<f32>;
@group(1) @binding(1) var linear_sampler: sampler;

struct Instance {
    @location(0) bounds: vec4f,
    @location(1) transform: vec4f,
    @location(2) extent: vec2f,
    @location(3) kind: u32,
    @location(4) radius: f32,
    @location(5) color: vec4f,
    @location(6) border: vec4f,
    @location(7) style: vec4f,
    @location(8) extra: vec4f,
}

struct Quad {
    @builtin(position) position: vec4f,
    @location(0) @interpolate(flat) transform: vec4f,
    @location(1) @interpolate(flat) extent: vec2f,
    @location(2) @interpolate(flat) kind: u32,
    @location(3) @interpolate(flat) radius: f32,
    @location(4) @interpolate(flat) color: vec4f,
    @location(5) @interpolate(flat) border: vec4f,
    @location(6) @interpolate(flat) style: vec4f,
    @location(7) @interpolate(flat) extra: vec4f,
}

@vertex
fn vs(@builtin(vertex_index) index: u32, i: Instance) -> Quad {
    let corner = vec2f(f32(index & 1u), f32(index >> 1u));
    let px = mix(i.bounds.xy, i.bounds.zw, corner);
    let pos = vec4f((px / size * 2.0 - 1.0) * vec2f(1.0, -1.0), 0.0, 1.0);
    return Quad(pos, i.transform, i.extent, i.kind, i.radius, i.color, i.border, i.style, i.extra);
}

fn coverage(d: f32) -> f32 {
    return clamp(0.5 - d, 0.0, 1.0);
}

fn premul(c: vec4f) -> vec4f {
    return vec4f(c.rgb * c.a, c.a);
}

fn halo(d: f32, reach: f32) -> f32 {
    if reach <= 0.0 { return 0.0; }
    let level = max(0.0, 1.0 - max(0.0, d) / reach);
    return 0.55 * level * level * level;
}

// See soft.rs: points on the curve, and a tangent point only once the walk has settled.
fn string_distance(p: vec2f, w: f32, bend: vec3f) -> f32 {
    let rate = 3.14159265 / (2.0 * w);
    var u = clamp(p.x, -w, w);
    var dist = 1e30;
    for (var n = 0; n < 4; n++) {
        let phase = (u + w) * rate;
        let s = sin(phase);
        let k = cos(phase);
        let offset = s * (bend.x + 2.0 * bend.y * k + bend.z * (4.0 * k * k - 1.0));
        dist = min(dist, length(p - vec2f(u, offset)));
        if n == 3 { break; }
        let slope = rate * (bend.x * k + 2.0 * bend.y * (2.0 * k * k - 1.0)
            + 3.0 * bend.z * k * (4.0 * k * k - 3.0));
        let step = clamp((p.x - u + slope * (p.y - offset)) / (1.0 + slope * slope), -w - u, w - u);
        if abs(step) < 0.5 {
            return min(dist, length(vec2f(p.x - u - step, p.y - offset - slope * step)));
        }
        u += step;
    }
    return dist;
}

fn ellipse(p: vec2f, extent: vec2f) -> f32 {
    if extent.x == extent.y { return length(p) - extent.x; }
    let delta = extent.x * extent.x - extent.y * extent.y;
    var q = vec2f(0.70710678);
    for (var n = 0; n < 3; n++) {
        let e = vec2f(delta, -delta) * q * q * q / extent;
        let ratio = length(extent * q - e) / max(length(p - e), 1e-6);
        q = clamp((e + (p - e) * ratio) / extent, vec2f(0.0), vec2f(1.0));
        q /= max(length(q), 1e-6);
    }
    let dist = length(p - extent * q);
    return select(dist, -dist, dot(p / extent, p / extent) < 1.0);
}

@fragment
fn fs(i: Quad) -> @location(0) vec4f {
    let offset = i.position.xy - i.transform.xy;
    let axis = i.transform.zw;
    let p = vec2f(dot(offset, axis), dot(offset, vec2f(-axis.y, axis.x)));
    let w = i.extent.x;
    let glow = i.style.x;
    let stroke = i.style.y;
    let sweep = i.style.z;
    let waist = i.style.w;
    if i.kind <= 2u {
        var radius = i.radius;
        var dist = length(vec2f(max(abs(p.x) - w, 0.0), p.y));
        if i.kind == 2u {
            if w > 0.0 {
                let t = clamp(0.5 + 0.5 * p.x / w, 0.0, 1.0);
                radius = mix(radius, i.extra.x, t) * (1.0 - waist * 4.0 * t * (1.0 - t));
                dist = min(dist - radius, min(length(p + vec2f(w, 0.0)) - i.radius,
                    length(p - vec2f(w, 0.0)) - i.extra.x));
                radius = 0.0;
            } else {
                radius = max(radius, i.extra.x);
            }
        } else if i.kind == 1u && any(i.extra.xyz != vec3f(0.0)) {
            let reach = radius + glow + 1.0;
            if abs(p.x) > w + reach || abs(p.y) > dot(abs(i.extra.xyz), vec3f(1.0)) + reach {
                return vec4f(0.0);
            }
            dist = string_distance(p, w, i.extra.xyz);
        }
        let d = dist - radius;
        if i.kind == 1u {
            let core = mix(i.color, vec4f(1.0, 1.0, 1.0, i.color.a), 0.32);
            return mix(premul(i.color) * halo(d, glow), premul(core), coverage(d));
        }
        return premul(i.color) * coverage(d);
    }

    var d: f32;
    if i.kind == 4u {
        d = ellipse(abs(p), i.extent);
    } else {
        let q = abs(p) - i.extent + i.radius;
        d = length(max(q, vec2f(0.0))) + min(max(q.x, q.y), 0.0) - i.radius;
    }
    if i.kind >= 5u {
        let uv = mix(i.extra.xy, i.extra.zw, 0.5 + 0.5 * p / i.extent);
        let texel = textureSampleLevel(pixels, linear_sampler, uv, 0.0);
        if i.kind == 6u { return premul(i.color) * (texel.r * coverage(d)); }
        return texel * (i.color.a * coverage(d));
    }

    var surface = premul(i.color);
    var light = surface;
    if stroke > 0.0 {
        var arc = 1.0;
        if sweep <= 0.0 {
            arc = 0.0;
        } else if sweep < 1.0 {
            let end = -p.x * i.extra.y - p.y * i.extra.x;
            arc = coverage(-select(max(p.x, end), min(p.x, end), sweep <= 0.5));
        }
        light = premul(i.border) * arc;
        let rim = light * coverage(-d - stroke);
        surface = rim + surface * (1.0 - rim.a);
    }
    return mix(light * halo(d, glow), surface, coverage(d));
}
