use crate::layout::Rect;
use crate::renderer::{ClipBuffer, GPU_CLIP_WGSL, GpuClip, Viewport, finite_difference};
use crate::scene::clip::RoundedClip;
use crate::scene::primitive::Primitive;
use crate::scene::{SceneDelta, SceneItem};
use bytemuck::Zeroable;
use std::borrow::Cow;
use wgpu::util::DeviceExt;

const QUAD_SHADER: &str = r#"
struct GradientPaint {
    endpoints: vec4<f32>,
    colors: array<vec4<f32>, 8>, // premultiplied linear RGBA
    offsets: array<vec4<f32>, 2>,
    stop_info: vec4<u32>, // stop count; zero selects the legacy solid path
}

struct QuadInstance {
    rect: vec4<f32>,
    color: vec4<f32>,
    radii: vec4<f32>, // top-left, top-right, bottom-right, bottom-left
    shape_rect: vec4<f32>, // origin x/y and size w/h within the instance
    occluder_rect: vec4<f32>,
    occluder_radii: vec4<f32>,
    logical_geom: vec4<f32>, // origin x/y, size w/h
    params: vec2<f32>,       // border_width, blur_radius
    mode: u32,               // 0 = ordinary quad/border, 1 = outer shadow, 2 = dest-in clip mask, 3.. = Lucide icons, 65536 = gradient
    clip_index: u32,
    paint_slot: u32,
    _pad0: u32,
    _pad1: u32,
    _pad2: u32,
}

@group(0) @binding(0) var<storage, read> paints: array<GradientPaint>;
@group(0) @binding(1) var<storage, read> instances: array<QuadInstance>;
@group(0) @binding(2) var<storage, read> clips: array<GpuClip>;

fn gradient_offset(paint: GradientPaint, index: u32) -> f32 {
    return paint.offsets[index / 4u][index % 4u];
}

struct PaintSample {
    color: vec4<f32>,
    interpolated: bool,
}

fn linear_to_srgb(v: vec3<f32>) -> vec3<f32> {
    let c = clamp(v, vec3<f32>(0.0), vec3<f32>(1.0));
    return select(
        c * 12.92,
        1.055 * pow(c, vec3<f32>(1.0 / 2.4)) - 0.055,
        c > vec3<f32>(0.0031308),
    );
}

fn srgb_to_linear(v: vec3<f32>) -> vec3<f32> {
    let c = clamp(v, vec3<f32>(0.0), vec3<f32>(1.0));
    return select(
        c / 12.92,
        pow((c + 0.055) / 1.055, vec3<f32>(2.4)),
        c > vec3<f32>(0.04045),
    );
}

fn ign_dither(pos: vec2<f32>) -> f32 {
    return (fract(52.9829189 * fract(dot(floor(pos), vec2<f32>(0.06711056, 0.00583715)))) - 0.5) / 255.0;
}

fn erf_approx(x: f32) -> f32 {
    let s = sign(x);
    let a = abs(x);
    let t = 1.0 + a * (0.278393 + a * (0.230389 + a * (0.000972 + 0.078108 * a)));
    let t2 = t * t;
    return s - s / (t2 * t2);
}

fn rounded_box_shadow_x(
    x: f32,
    y: f32,
    sigma: f32,
    radii: vec4<f32>,
    half_size: vec2<f32>,
) -> f32 {
    let max_r = min(half_size.x, half_size.y);
    let left_r = min(select(radii.x, radii.w, y >= 0.0), max_r);
    let right_r = min(select(radii.y, radii.z, y >= 0.0), max_r);
    let delta_l = min(half_size.y - left_r - abs(y), 0.0);
    let delta_r = min(half_size.y - right_r - abs(y), 0.0);
    let x_min = -half_size.x + left_r - sqrt(max(0.0, left_r * left_r - delta_l * delta_l));
    let x_max = half_size.x - right_r + sqrt(max(0.0, right_r * right_r - delta_r * delta_r));
    let inv_s = 1.0 / (1.41421356 * sigma);
    return 0.5 * (erf_approx((x - x_min) * inv_s) - erf_approx((x - x_max) * inv_s));
}

fn rounded_box_shadow(
    lower: vec2<f32>,
    upper: vec2<f32>,
    point: vec2<f32>,
    sigma: f32,
    radii: vec4<f32>,
) -> f32 {
    let center = (lower + upper) * 0.5;
    let half_size = (upper - lower) * 0.5;
    let max_r = min(max(max(radii.x, radii.y), max(radii.z, radii.w)), min(half_size.x, half_size.y));
    let p = point - center;
    let low = max(-half_size.y, p.y - 3.0 * sigma);
    let high = min(half_size.y, p.y + 3.0 * sigma);
    if high <= low {
        return 0.0;
    }
    if max_r <= 0.0 || (low >= -half_size.y + max_r && high <= half_size.y - max_r) {
        let inv_s = 1.0 / (1.41421356 * sigma);
        let x_cov = 0.5 * (erf_approx((point.x - lower.x) * inv_s) - erf_approx((point.x - upper.x) * inv_s));
        let y_cov = 0.5 * (erf_approx((point.y - lower.y) * inv_s) - erf_approx((point.y - upper.y) * inv_s));
        return clamp(x_cov * y_cov, 0.0, 1.0);
    }
    let mid = 0.5 * (low + high);
    let span = 0.5 * (high - low);
    let gl_x = array<f32, 6>(
        -0.93246951, -0.66120939, -0.23861919, 0.23861919, 0.66120939, 0.93246951,
    );
    let gl_w = array<f32, 6>(
        0.17132449, 0.36076157, 0.46791393, 0.46791393, 0.36076157, 0.17132449,
    );
    let gauss_norm = 0.39894228 / sigma;
    var acc = 0.0;
    for (var i = 0u; i < 6u; i += 1u) {
        let y = mid + span * gl_x[i];
        let dy = p.y - y;
        let g = exp(-0.5 * (dy * dy) / (sigma * sigma)) * gauss_norm;
        acc += gl_w[i] * g * rounded_box_shadow_x(p.x, y, sigma, radii, half_size);
    }
    return clamp(acc * span, 0.0, 1.0);
}

fn paint_color(local: vec2<f32>, size: vec2<f32>, solid: vec4<f32>, index: u32) -> PaintSample {
    let paint = paints[index];
    if paint.stop_info.x == 0u { return PaintSample(solid, false); }
    let direction = paint.endpoints.zw - paint.endpoints.xy;
    let t = dot(local / size - paint.endpoints.xy, direction) / dot(direction, direction);
    var color = paint.colors[paint.stop_info.x - 1u];
    var interpolated = false;
    if t <= gradient_offset(paint, 0u) {
        color = paint.colors[0u];
    } else {
        for (var i = 1u; i < paint.stop_info.x; i += 1u) {
            let offset = gradient_offset(paint, i);
            if t <= offset {
                let before = gradient_offset(paint, i - 1u);
                let c_lo = paint.colors[i - 1u];
                let c_hi = paint.colors[i];
                let f = clamp((t - before) / (offset - before), 0.0, 1.0);
                color = mix(c_lo, c_hi, f);
                interpolated = dot(abs(c_hi - c_lo), vec4<f32>(1.0)) > 1e-4;
                break;
            }
        }
    }
    // The existing pipeline uses straight-alpha blending. Unpremultiply only
    // after interpolation; transparent stop RGB must not bleed into the ramp.
    if color.a <= 0.0 { return PaintSample(vec4<f32>(0.0), false); }
    return PaintSample(vec4<f32>(color.rgb / color.a, color.a), interpolated);
}

struct VertexInput {
    @location(0) pos: vec2<f32>,
    @location(1) slot: u32,
}

struct VertexOutput {
    @builtin(position) pos: vec4<f32>,
    @location(0) local: vec2<f32>,
    @interpolate(flat) @location(1) slot: u32,
}

@vertex
fn vs_main(vert: VertexInput) -> VertexOutput {
    let inst = instances[vert.slot];
    let unit = vert.pos + vec2<f32>(0.5, 0.5);
    let x = inst.rect.x + unit.x * inst.rect.z;
    let y = inst.rect.y + unit.y * inst.rect.w;
    return VertexOutput(
        vec4<f32>(x, y, 0.0, 1.0),
        unit * inst.logical_geom.zw,
        vert.slot,
    );
}

// Precompiled Lucide SVG subset (assets/lucide). One distance union per icon
// keeps translucent intersections/round joins from accumulating alpha.
fn segment_distance(p: vec2<f32>, a: vec2<f32>, b: vec2<f32>) -> f32 {
    let ab = b - a;
    let t = clamp(dot(p - a, ab) / dot(ab, ab), 0.0, 1.0);
    return length(p - a - ab * t) - 1.0;
}

fn triangle_outline_distance(
    p: vec2<f32>,
    p0: vec2<f32>,
    p1: vec2<f32>,
    p2: vec2<f32>,
    corner_radius: f32,
) -> f32 {
    let e0 = p1 - p0;
    let e1 = p2 - p1;
    let e2 = p0 - p2;
    let v0 = p - p0;
    let v1 = p - p1;
    let v2 = p - p2;
    let pq0 = v0 - e0 * clamp(dot(v0, e0) / dot(e0, e0), 0.0, 1.0);
    let pq1 = v1 - e1 * clamp(dot(v1, e1) / dot(e1, e1), 0.0, 1.0);
    let pq2 = v2 - e2 * clamp(dot(v2, e2) / dot(e2, e2), 0.0, 1.0);
    let s = sign(e0.x * e2.y - e0.y * e2.x);
    let d = min(
        min(
            vec2<f32>(dot(pq0, pq0), s * (v0.x * e0.y - v0.y * e0.x)),
            vec2<f32>(dot(pq1, pq1), s * (v1.x * e1.y - v1.y * e1.x)),
        ),
        vec2<f32>(dot(pq2, pq2), s * (v2.x * e2.y - v2.y * e2.x)),
    );
    let sd_tri = -sqrt(d.x) * sign(d.y);
    return abs(sd_tri - corner_radius) - 1.0;
}

fn horizontal_arc_distance(q: vec2<f32>, radius: f32) -> f32 {
    // Symmetric 45-degree circular arc centered at origin in the first quadrant (`q = abs(p - 12)`).
    let endpoint = vec2<f32>(radius * 0.70710678, radius * 0.70710678);
    let d = select(length(q - endpoint), abs(length(q) - radius), q.x >= q.y);
    return d - 1.0;
}

fn lucide_distance(p: vec2<f32>, mode: u32) -> f32 {
    if mode == 3u {
        return min(
            segment_distance(p, vec2<f32>(12.0, 19.0), vec2<f32>(20.0, 19.0)),
            min(segment_distance(p, vec2<f32>(4.0, 17.0), vec2<f32>(10.0, 11.0)),
                segment_distance(p, vec2<f32>(10.0, 11.0), vec2<f32>(4.0, 5.0)))
        );
    }
    if mode == 4u {
        return min(segment_distance(p, vec2<f32>(5.0, 12.0), vec2<f32>(19.0, 12.0)),
                   segment_distance(p, vec2<f32>(12.0, 5.0), vec2<f32>(12.0, 19.0)));
    }
    if mode == 5u {
        return min(segment_distance(p, vec2<f32>(18.0, 6.0), vec2<f32>(6.0, 18.0)),
                   segment_distance(p, vec2<f32>(6.0, 6.0), vec2<f32>(18.0, 18.0)));
    }
    if mode == 7u {
        return min(segment_distance(p, vec2<f32>(18.0, 15.0), vec2<f32>(12.0, 9.0)),
                   segment_distance(p, vec2<f32>(12.0, 9.0), vec2<f32>(6.0, 15.0)));
    }
    if mode == 8u {
        return min(segment_distance(p, vec2<f32>(6.0, 9.0), vec2<f32>(12.0, 15.0)),
                   segment_distance(p, vec2<f32>(12.0, 15.0), vec2<f32>(18.0, 9.0)));
    }
    if mode == 9u {
        return min(
            segment_distance(p, vec2<f32>(19.0, 12.0), vec2<f32>(5.0, 12.0)),
            min(segment_distance(p, vec2<f32>(12.0, 19.0), vec2<f32>(5.0, 12.0)),
                segment_distance(p, vec2<f32>(5.0, 12.0), vec2<f32>(12.0, 5.0)))
        );
    }
    if mode == 10u {
        return min(segment_distance(p, vec2<f32>(20.0, 6.0), vec2<f32>(9.0, 17.0)),
                   segment_distance(p, vec2<f32>(9.0, 17.0), vec2<f32>(4.0, 12.0)));
    }
    if mode == 11u {
        return min(
            triangle_outline_distance(
                p,
                vec2<f32>(12.0, 5.0),
                vec2<f32>(4.0, 19.0),
                vec2<f32>(20.0, 19.0),
                2.0,
            ),
            min(
                segment_distance(p, vec2<f32>(12.0, 9.0), vec2<f32>(12.0, 13.0)),
                length(p - vec2<f32>(12.0, 17.0)) - 1.0,
            ),
        );
    }
    if mode == 12u {
        let q = abs(p - vec2<f32>(12.0, 12.0));
        let center_ring = abs(length(q) - 2.0) - 1.0;
        return min(
            center_ring,
            min(horizontal_arc_distance(q, 6.0), horizontal_arc_distance(q, 10.0)),
        );
    }
    if mode == 13u {
        let q = vec2<f32>(abs(p.x - 12.0), p.y);
        let d_dome = select(
            length(q - vec2<f32>(6.0, 8.0)),
            abs(length(q - vec2<f32>(0.0, 8.0)) - 6.0),
            q.y <= 8.0,
        ) - 1.0;
        let d_side = min(
            segment_distance(q, vec2<f32>(6.0, 8.0), vec2<f32>(6.0, 11.5)),
            segment_distance(q, vec2<f32>(6.0, 11.5), vec2<f32>(8.0, 17.0)),
        );
        let d_rim = segment_distance(q, vec2<f32>(0.0, 17.0), vec2<f32>(8.0, 17.0));
        let c = q - vec2<f32>(0.0, 20.0);
        let d_clapper = select(
            length(c - vec2<f32>(1.7320508, 1.0)),
            abs(length(c) - 2.0),
            c.y > 0.0 && c.y * 1.7320508 >= c.x,
        ) - 1.0;
        return min(min(d_dome, d_side), min(d_rim, d_clapper));
    }
    if mode == 14u {
        let d_left = length(p - vec2<f32>(5.0, 12.0)) - 2.0;
        let d_mid = length(p - vec2<f32>(12.0, 12.0)) - 2.0;
        let d_right = length(p - vec2<f32>(19.0, 12.0)) - 2.0;
        return min(d_mid, min(d_left, d_right));
    }
    if mode == 15u {
        // CaseSensitive: "Aa"
        let d_cap = min(
            segment_distance(p, vec2<f32>(2.5, 16.5), vec2<f32>(6.5, 6.5)),
            min(
                segment_distance(p, vec2<f32>(6.5, 6.5), vec2<f32>(10.5, 16.5)),
                segment_distance(p, vec2<f32>(4.0, 13.5), vec2<f32>(9.0, 13.5)),
            ),
        );
        let d_ring = abs(length(p - vec2<f32>(17.0, 13.0)) - 3.2) - 1.0;
        let d_stem = segment_distance(p, vec2<f32>(20.2, 9.5), vec2<f32>(20.2, 16.5));
        return min(d_cap, min(d_ring, d_stem));
    }
    if mode == 16u {
        // Regex: ".*"
        let d_dot = length(p - vec2<f32>(5.0, 17.0)) - 1.6;
        let d_v = segment_distance(p, vec2<f32>(15.0, 6.0), vec2<f32>(15.0, 15.0));
        let d_1 = segment_distance(p, vec2<f32>(11.1, 8.25), vec2<f32>(18.9, 12.75));
        let d_2 = segment_distance(p, vec2<f32>(11.1, 12.75), vec2<f32>(18.9, 8.25));
        return min(min(d_dot, d_v), min(d_1, d_2));
    }
    if mode == 17u {
        // Square: current pane
        return abs(rounded_box_distance(p - vec2<f32>(3.0, 3.0), vec2<f32>(18.0, 18.0), vec4<f32>(2.0))) - 1.0;
    }
    if mode == 18u {
        // Columns2: current tab (split pane)
        let d_box = abs(rounded_box_distance(p - vec2<f32>(3.0, 3.0), vec2<f32>(18.0, 18.0), vec4<f32>(2.0))) - 1.0;
        let d_mid = segment_distance(p, vec2<f32>(12.0, 3.0), vec2<f32>(12.0, 21.0));
        return min(d_box, d_mid);
    }
    if mode == 19u {
        // Layers: all tabs
        let d_top = min(
            min(
                segment_distance(p, vec2<f32>(12.0, 3.5), vec2<f32>(20.0, 7.5)),
                segment_distance(p, vec2<f32>(20.0, 7.5), vec2<f32>(12.0, 11.5)),
            ),
            min(
                segment_distance(p, vec2<f32>(12.0, 11.5), vec2<f32>(4.0, 7.5)),
                segment_distance(p, vec2<f32>(4.0, 7.5), vec2<f32>(12.0, 3.5)),
            ),
        );
        let d_mid = min(
            segment_distance(p, vec2<f32>(4.0, 12.0), vec2<f32>(12.0, 16.0)),
            segment_distance(p, vec2<f32>(12.0, 16.0), vec2<f32>(20.0, 12.0)),
        );
        let d_bot = min(
            segment_distance(p, vec2<f32>(4.0, 16.0), vec2<f32>(12.0, 20.0)),
            segment_distance(p, vec2<f32>(12.0, 20.0), vec2<f32>(20.0, 16.0)),
        );
        return min(d_top, min(d_mid, d_bot));
    }
    if mode == 20u {
        // Rows2: stacked horizontal rows
        let d_box = abs(rounded_box_distance(p - vec2<f32>(3.0, 3.0), vec2<f32>(18.0, 18.0), vec4<f32>(2.0))) - 1.0;
        let d_mid = segment_distance(p, vec2<f32>(3.0, 12.0), vec2<f32>(21.0, 12.0));
        return min(d_box, d_mid);
    }
    if mode == 21u {
        // Grid2x2: tiled grid
        let d_box = abs(rounded_box_distance(p - vec2<f32>(3.0, 3.0), vec2<f32>(18.0, 18.0), vec4<f32>(2.0))) - 1.0;
        let d_v = segment_distance(p, vec2<f32>(12.0, 3.0), vec2<f32>(12.0, 21.0));
        let d_h = segment_distance(p, vec2<f32>(3.0, 12.0), vec2<f32>(21.0, 12.0));
        return min(d_box, min(d_v, d_h));
    }
    if mode == 22u {
        // LayoutPanelLeft: main pane on left, stacked panes on right
        let d_box = abs(rounded_box_distance(p - vec2<f32>(3.0, 3.0), vec2<f32>(18.0, 18.0), vec4<f32>(2.0))) - 1.0;
        let d_v = segment_distance(p, vec2<f32>(12.0, 3.0), vec2<f32>(12.0, 21.0));
        let d_h = segment_distance(p, vec2<f32>(12.0, 12.0), vec2<f32>(21.0, 12.0));
        return min(d_box, min(d_v, d_h));
    }
    if mode == 23u {
        // Equal: equalize pane splits
        return min(
            segment_distance(p, vec2<f32>(5.0, 9.0), vec2<f32>(19.0, 9.0)),
            segment_distance(p, vec2<f32>(5.0, 15.0), vec2<f32>(19.0, 15.0)),
        );
    }
    // Lucide dot's r=1, stroke-width=2 circle, filled at its zero-radius center.
    return length(p - vec2<f32>(12.0)) - 2.0;
}

@fragment
fn fs_main(in: VertexOutput) -> @location(0) vec4<f32> {
    let inst = instances[in.slot];
    let size = inst.logical_geom.zw;
    if size.x <= 0.0 || size.y <= 0.0 {
        discard;
    }
    let logical_origin = inst.logical_geom.xy;
    var clip_alpha = 1.0;
    if inst.clip_index != 0u {
        let clip = clips[inst.clip_index];
        if clip.clip_meta.x > 0u {
            let local_rect0 = vec4<f32>(clip.rect0.xy - logical_origin, clip.rect0.zw);
            clip_alpha *= rounded_clip_coverage(in.local, local_rect0, clip.radii0, clip.clip_meta.y);
        }
        if clip.clip_meta.x > 1u {
            let local_rect1 = vec4<f32>(clip.rect1.xy - logical_origin, clip.rect1.zw);
            clip_alpha *= rounded_clip_coverage(in.local, local_rect1, clip.radii1, clip.clip_meta.z);
        }
    }
    if inst.mode == 2u {
        return vec4<f32>(clip_alpha);
    }
    if clip_alpha <= 0.0 {
        discard;
    }
    if inst.mode >= 3u && inst.mode < 65536u {
        // Fit a square viewBox, preserving aspect ratio for direct primitives too.
        let side = min(size.x, size.y);
        let p = (in.local - (size - vec2<f32>(side)) * 0.5) * (24.0 / side);
        let distance = lucide_distance(p, inst.mode);
        // One physical pixel of coverage, not smoothstep's two-pixel halo.
        // Coordinate derivatives stay stable where min/abs distance gradients
        // cancel across thin strokes, joins, or the quad's triangle boundary.
        let pixel_width = max(max(fwidth(p.x), fwidth(p.y)), 0.001);
        let coverage = clamp(0.5 - distance / pixel_width, 0.0, 1.0);
        return vec4<f32>(inst.color.rgb, inst.color.a * coverage * clip_alpha);
    }
    if inst.mode == 1u {
        var coverage = 1.0;
        let blur_radius = inst.params.y;
        if blur_radius <= 0.0 {
            let distance = rounded_box_distance(
                in.local - inst.shape_rect.xy,
                inst.shape_rect.zw,
                inst.radii,
            );
            let aa = stable_distance_aa(distance, in.local);
            coverage = 1.0 - smoothstep(-aa, aa, distance);
        } else {
            let sigma = max(blur_radius * 0.5, 0.5);
            let lower = inst.shape_rect.xy;
            let upper = inst.shape_rect.xy + inst.shape_rect.zw;
            coverage = rounded_box_shadow(lower, upper, in.local, sigma, inst.radii);
            if coverage > (1.0 / 255.0) && coverage < (254.0 / 255.0) {
                coverage = clamp(coverage + ign_dither(in.pos.xy), 0.0, 1.0);
            }
        }
        let occluder_distance = rounded_box_distance(
            in.local - inst.occluder_rect.xy,
            inst.occluder_rect.zw,
            inst.occluder_radii,
        );
        let occluder_aa = stable_distance_aa(occluder_distance, in.local);
        let exterior = smoothstep(-occluder_aa, occluder_aa, occluder_distance);
        coverage = min(coverage, exterior);
        if coverage <= 0.0 {
            discard;
        }
        return vec4<f32>(inst.color.rgb, inst.color.a * coverage * clip_alpha);
    }

    var color = inst.color;
    if inst.mode == 65536u {
        let sample = paint_color(in.local, size, inst.color, inst.paint_slot);
        color = sample.color;
        if sample.interpolated {
            let d = ign_dither(in.pos.xy);
            let lo = 1.0 / 255.0;
            let hi = 254.0 / 255.0;
            var rgb = color.rgb;
            if TARGET_IS_SRGB {
                var s = linear_to_srgb(rgb);
                s = vec3<f32>(
                    select(s.r, clamp(s.r + d, 0.0, 1.0), s.r > lo && s.r < hi),
                    select(s.g, clamp(s.g + d, 0.0, 1.0), s.g > lo && s.g < hi),
                    select(s.b, clamp(s.b + d, 0.0, 1.0), s.b > lo && s.b < hi),
                );
                rgb = srgb_to_linear(s);
            } else {
                rgb = vec3<f32>(
                    select(rgb.r, clamp(rgb.r + d, 0.0, 1.0), rgb.r > lo && rgb.r < hi),
                    select(rgb.g, clamp(rgb.g + d, 0.0, 1.0), rgb.g > lo && rgb.g < hi),
                    select(rgb.b, clamp(rgb.b + d, 0.0, 1.0), rgb.b > lo && rgb.b < hi),
                );
            }
            let a = select(color.a, clamp(color.a + d, 0.0, 1.0), color.a > lo && color.a < hi);
            color = vec4<f32>(rgb, a);
        }
    }
    let outer_distance = rounded_box_distance(in.local, size, inst.radii);
    // Derivatives express the signed-distance transition in framebuffer
    // pixels, so the antialiasing width follows both DPI and perspective.
    let outer_aa = stable_distance_aa(outer_distance, in.local);
    let outer_alpha = 1.0 - smoothstep(-outer_aa, outer_aa, outer_distance);
    let border_width = inst.params.x;
    if border_width <= 0.0 {
        return vec4<f32>(color.rgb, color.a * outer_alpha * clip_alpha);
    }

    let inset_size = max(size - vec2<f32>(2.0 * border_width), vec2<f32>(0.0));
    if inset_size.x <= 0.0 || inset_size.y <= 0.0 {
        return vec4<f32>(color.rgb, color.a * outer_alpha * clip_alpha);
    }
    let inner_radii = max(inst.radii - vec4<f32>(border_width), vec4<f32>(0.0));
    let inner_distance = rounded_box_distance(
        in.local - vec2<f32>(border_width),
        inset_size,
        inner_radii,
    );
    let inner_aa = stable_distance_aa(inner_distance, in.local);
    let inner_alpha = 1.0 - smoothstep(-inner_aa, inner_aa, inner_distance);
    return vec4<f32>(color.rgb, color.a * clamp(outer_alpha - inner_alpha, 0.0, 1.0) * clip_alpha);
}
"#;

/// Storage layout matches GradientPaint in WGSL (all members 16-byte aligned).
#[repr(C)]
#[derive(Copy, Clone, bytemuck::Pod, bytemuck::Zeroable)]
struct GradientPaint {
    endpoints: [f32; 4],
    colors: [[f32; 4]; 8],
    offsets: [[f32; 4]; 2],
    meta: [u32; 4],
}

impl GradientPaint {
    fn for_primitive(primitive: &Primitive) -> Self {
        let mut data = Self::zeroed();
        let paint = match primitive {
            Primitive::Quad { paint, .. } | Primitive::Border { paint, .. } => paint,
            _ => return data,
        };
        if let crate::Paint::LinearGradient(gradient) = paint {
            data.endpoints = [
                gradient.start().x,
                gradient.start().y,
                gradient.end().x,
                gradient.end().y,
            ];
            for (i, stop) in gradient.stops().iter().enumerate() {
                let c = stop.color();
                data.colors[i] = [c.r * c.a, c.g * c.a, c.b * c.a, c.a];
                data.offsets[i / 4][i % 4] = stop.offset();
            }
            data.meta[0] = gradient.stops().len() as u32;
        }
        data
    }
}

/// Compact storage-backed quad instance (`144 B` vs `208 B` prior).
/// Read from `@group(0) @binding(1)` via a 4-byte per-instance `slot: u32`.
#[repr(C)]
#[derive(Copy, Clone, Debug, Default, bytemuck::Pod, bytemuck::Zeroable)]
struct QuadInstance {
    rect: [f32; 4],
    color: [f32; 4],
    /// Corner order is top-left, top-right, bottom-right, bottom-left.
    radii: [f32; 4],
    shape_rect: [f32; 4],
    occluder_rect: [f32; 4],
    occluder_radii: [f32; 4],
    logical_geom: [f32; 4],
    params: [f32; 2],
    mode: u32,
    clip_index: u32,
    paint_slot: u32,
    _pad: [u32; 3],
}

const MODE_SOLID: u32 = 0;
const MODE_SHADOW: u32 = 1;
const MODE_CLIP_MASK: u32 = 2;
const MODE_LINEAR_GRADIENT: u32 = 1 << 16;
const INITIAL_INSTANCE_CAPACITY: u32 = 256;
const INITIAL_PAINT_CAPACITY: u32 = 8;
const INITIAL_CLIP_MASK_CAPACITY: u32 = 8;

struct QuadSpec {
    rect: Rect,
    shape_rect: Rect,
    occluder_rect: Rect,
    color: crate::scene::primitive::Color,
    radii: [f32; 4],
    occluder_radii: [f32; 4],
    border_width: f32,
    blur_radius: f32,
    mode: u32,
}

impl QuadSpec {
    fn from_rect(
        rect: Rect,
        color: crate::scene::primitive::Color,
        radii: [f32; 4],
        border_width: f32,
        mode: u32,
    ) -> Self {
        Self {
            rect,
            shape_rect: rect,
            occluder_rect: rect,
            color,
            radii,
            occluder_radii: [0.0; 4],
            border_width,
            blur_radius: 0.0,
            mode,
        }
    }
}

const CLIP_MASK_BLEND: wgpu::BlendState = wgpu::BlendState {
    color: wgpu::BlendComponent {
        src_factor: wgpu::BlendFactor::Zero,
        dst_factor: wgpu::BlendFactor::SrcAlpha,
        operation: wgpu::BlendOperation::Add,
    },
    alpha: wgpu::BlendComponent {
        src_factor: wgpu::BlendFactor::Zero,
        dst_factor: wgpu::BlendFactor::SrcAlpha,
        operation: wgpu::BlendOperation::Add,
    },
};

/// Retained instanced renderer for quads, borders, shadows, paints and icons.
///
/// Prefer [crate::runtime::Runtime] for ordinary scenes: it coordinates text,
/// external draws and backdrop filters as well as quad paint order.
/// Independent consumers use [Self::update] and [Self::encode_ordered].
/// A stable internal GPU slot is not a paint-order index.
///
/// Storage lookup and range drawing are deliberately not public:
/// ```compile_fail
/// use harbor_widget::renderer::quad::QuadRenderer;
/// fn lookup(renderer: &QuadRenderer) { renderer.slot_of(1); }
/// ```
/// ```compile_fail
/// use harbor_widget::renderer::quad::QuadRenderer;
/// fn range<'a>(renderer: &'a QuadRenderer, pass: &mut wgpu::RenderPass<'a>) {
///     renderer.encode_range(pass, 0, 1);
/// }
/// ```
/// The old unordered entry is unavailable:
/// ```compile_fail
/// use harbor_widget::renderer::quad::QuadRenderer;
/// fn unordered<'a>(renderer: &'a QuadRenderer, pass: &mut wgpu::RenderPass<'a>) {
///     renderer.encode(pass);
/// }
/// ```
struct ClipMaskResources {
    pipeline: wgpu::RenderPipeline,
    instance_buffer: wgpu::Buffer,
    bind_group: wgpu::BindGroup,
    clip_buffer: ClipBuffer,
    capacity: u32,
}

pub struct QuadRenderer {
    pipeline: wgpu::RenderPipeline,
    target_format: wgpu::TextureFormat,
    bind_group_layout: wgpu::BindGroupLayout,
    paint_buffer: wgpu::Buffer,
    paint_capacity: u32,
    next_paint_slot: u32,
    free_paint_slots: Vec<u32>,
    clip_buffer: ClipBuffer,
    bind_group: wgpu::BindGroup,
    vertex_buffer: wgpu::Buffer,
    index_buffer: wgpu::Buffer,
    identity_order_buffer: wgpu::Buffer,
    paint_order_buffer: wgpu::Buffer,
    paint_order_capacity: u32,
    paint_order_staging: Vec<u32>,
    paint_order_prev: Vec<u32>,
    paint_order_staging_ids: Vec<u64>,
    paint_order_prev_ids: Vec<u64>,
    paint_order_index: hashbrown::HashMap<u64, u32>,
    device: wgpu::Device,
    instance_buffer: wgpu::Buffer,
    cpu_instances: Vec<QuadInstance>,
    clip_mask: Option<ClipMaskResources>,
    instance_count: u32,
    instance_capacity: u32,
    free_slots: Vec<u32>,
    slot_meta: Vec<(u32, u32)>, // (clip_index, paint_slot)
    id_to_slot: std::collections::BTreeMap<u64, u32>,
}

impl QuadRenderer {
    /// Test-only handle snapshots prove retention, not just stable scene IDs.
    #[cfg(test)]
    pub(crate) fn resource_handles(
        &self,
    ) -> (
        wgpu::RenderPipeline,
        [wgpu::Buffer; 4],
        Option<(wgpu::RenderPipeline, wgpu::Buffer)>,
    ) {
        (
            self.pipeline.clone(),
            [
                self.vertex_buffer.clone(),
                self.index_buffer.clone(),
                self.instance_buffer.clone(),
                self.paint_buffer.clone(),
            ],
            self.clip_mask
                .as_ref()
                .map(|cm| (cm.pipeline.clone(), cm.instance_buffer.clone())),
        )
    }

    fn create_paint_buffer(device: &wgpu::Device, capacity: u32) -> wgpu::Buffer {
        device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("widget-retained-gradient-paints"),
            size: capacity as u64 * std::mem::size_of::<GradientPaint>() as u64,
            usage: wgpu::BufferUsages::STORAGE
                | wgpu::BufferUsages::COPY_DST
                | wgpu::BufferUsages::COPY_SRC,
            mapped_at_creation: false,
        })
    }

    fn create_order_buffer(
        device: &wgpu::Device,
        label: &'static str,
        capacity: u32,
    ) -> wgpu::Buffer {
        device.create_buffer(&wgpu::BufferDescriptor {
            label: Some(label),
            size: u64::from(capacity.max(1)) * std::mem::size_of::<u32>() as u64,
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        })
    }

    fn create_identity_order_buffer(device: &wgpu::Device, capacity: u32) -> wgpu::Buffer {
        let slots: Vec<u32> = (0..capacity.max(1)).collect();
        device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("widget-quad-identity-order"),
            contents: bytemuck::cast_slice(&slots),
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
        })
    }

    fn create_bind_group(
        device: &wgpu::Device,
        layout: &wgpu::BindGroupLayout,
        label: &'static str,
        paint_buffer: &wgpu::Buffer,
        instance_buffer: &wgpu::Buffer,
        clip_buffer: &wgpu::Buffer,
    ) -> wgpu::BindGroup {
        device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some(label),
            layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: paint_buffer.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: instance_buffer.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: clip_buffer.as_entire_binding(),
                },
            ],
        })
    }

    fn create_instance_buffer(
        device: &wgpu::Device,
        label: &'static str,
        capacity: u32,
        extra_usage: wgpu::BufferUsages,
    ) -> wgpu::Buffer {
        device.create_buffer(&wgpu::BufferDescriptor {
            label: Some(label),
            size: capacity as u64 * std::mem::size_of::<QuadInstance>() as u64,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST | extra_usage,
            mapped_at_creation: false,
        })
    }

    fn create_quad_pipeline(
        device: &wgpu::Device,
        label: &'static str,
        pipeline_layout: &wgpu::PipelineLayout,
        shader: &wgpu::ShaderModule,
        format: wgpu::TextureFormat,
        blend: wgpu::BlendState,
    ) -> wgpu::RenderPipeline {
        device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some(label),
            layout: Some(pipeline_layout),
            vertex: wgpu::VertexState {
                module: shader,
                entry_point: Some("vs_main"),
                compilation_options: Default::default(),
                buffers: &[
                    Some(Self::vertex_buffer_layout()),
                    Some(Self::instance_buffer_layout()),
                ],
            },
            fragment: Some(wgpu::FragmentState {
                module: shader,
                entry_point: Some("fs_main"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format,
                    blend: Some(blend),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            multiview_mask: None,
            cache: None,
        })
    }

    const VERTEX_ATTRS: [wgpu::VertexAttribute; 1] = [wgpu::VertexAttribute {
        format: wgpu::VertexFormat::Float32x2,
        offset: 0,
        shader_location: 0,
    }];

    const SLOT_ATTRS: [wgpu::VertexAttribute; 1] = [wgpu::VertexAttribute {
        format: wgpu::VertexFormat::Uint32,
        offset: 0,
        shader_location: 1,
    }];

    fn vertex_buffer_layout() -> wgpu::VertexBufferLayout<'static> {
        wgpu::VertexBufferLayout {
            array_stride: 2 * std::mem::size_of::<f32>() as u64,
            step_mode: wgpu::VertexStepMode::Vertex,
            attributes: &Self::VERTEX_ATTRS,
        }
    }

    fn instance_buffer_layout() -> wgpu::VertexBufferLayout<'static> {
        wgpu::VertexBufferLayout {
            array_stride: std::mem::size_of::<u32>() as u64,
            step_mode: wgpu::VertexStepMode::Instance,
            attributes: &Self::SLOT_ATTRS,
        }
    }

    fn create_shader(device: &wgpu::Device, is_srgb: bool) -> wgpu::ShaderModule {
        let srgb_const = if is_srgb {
            "const TARGET_IS_SRGB: bool = true;"
        } else {
            "const TARGET_IS_SRGB: bool = false;"
        };
        let shader_source = format!(
            "{srgb_const}\n{}\n{GPU_CLIP_WGSL}\n{QUAD_SHADER}",
            super::ROUNDED_CLIP_WGSL
        );
        device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("widget-quad-shader"),
            source: wgpu::ShaderSource::Wgsl(Cow::Owned(shader_source)),
        })
    }

    fn create_pipeline_layout(
        device: &wgpu::Device,
        bind_group_layout: &wgpu::BindGroupLayout,
    ) -> wgpu::PipelineLayout {
        device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("widget-quad-layout"),
            bind_group_layouts: &[Some(bind_group_layout)],
            immediate_size: 0,
        })
    }

    pub fn new(device: &wgpu::Device, format: wgpu::TextureFormat) -> Self {
        let (vertex_buffer, index_buffer) =
            crate::renderer::create_unit_quad_buffers(device, "widget-quad");
        let instance_capacity = INITIAL_INSTANCE_CAPACITY;
        let instance_buffer = Self::create_instance_buffer(
            device,
            "widget-quad-instance",
            instance_capacity,
            wgpu::BufferUsages::COPY_SRC,
        );
        let identity_order_buffer = Self::create_identity_order_buffer(device, instance_capacity);
        let paint_order_buffer =
            Self::create_order_buffer(device, "widget-quad-paint-order", instance_capacity);
        let shader = Self::create_shader(device, format.is_srgb());
        let bind_group_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("widget-quad-bind-layout"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Storage { read_only: true },
                        has_dynamic_offset: false,
                        min_binding_size: wgpu::BufferSize::new(
                            std::mem::size_of::<GradientPaint>() as u64,
                        ),
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Storage { read_only: true },
                        has_dynamic_offset: false,
                        min_binding_size: wgpu::BufferSize::new(
                            std::mem::size_of::<QuadInstance>() as u64,
                        ),
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Storage { read_only: true },
                        has_dynamic_offset: false,
                        min_binding_size: wgpu::BufferSize::new(
                            std::mem::size_of::<GpuClip>() as u64
                        ),
                    },
                    count: None,
                },
            ],
        });
        let paint_capacity = INITIAL_PAINT_CAPACITY;
        let paint_buffer = Self::create_paint_buffer(device, paint_capacity);
        let clip_buffer = ClipBuffer::new(device, "widget-quad-clips");
        let bind_group = Self::create_bind_group(
            device,
            &bind_group_layout,
            "widget-quad-bind-group",
            &paint_buffer,
            &instance_buffer,
            clip_buffer.buffer(),
        );
        let pipeline_layout = Self::create_pipeline_layout(device, &bind_group_layout);
        let pipeline = Self::create_quad_pipeline(
            device,
            "widget-quad-pipeline",
            &pipeline_layout,
            &shader,
            format,
            wgpu::BlendState::ALPHA_BLENDING,
        );
        Self {
            pipeline,
            target_format: format,
            bind_group_layout,
            paint_buffer,
            paint_capacity,
            next_paint_slot: 1, // Slot 0 is always zeroed solid default.
            free_paint_slots: Vec::new(),
            clip_buffer,
            bind_group,
            vertex_buffer,
            index_buffer,
            identity_order_buffer,
            paint_order_buffer,
            paint_order_capacity: instance_capacity,
            paint_order_staging: Vec::new(),
            paint_order_prev: Vec::new(),
            paint_order_staging_ids: Vec::new(),
            paint_order_prev_ids: Vec::new(),
            paint_order_index: hashbrown::HashMap::new(),
            device: device.clone(),
            instance_buffer,
            cpu_instances: Vec::new(),
            clip_mask: None,
            instance_count: 0,
            instance_capacity,
            free_slots: Vec::new(),
            slot_meta: Vec::new(),
            id_to_slot: std::collections::BTreeMap::new(),
        }
    }

    fn rebuild_bind_group(&mut self) {
        self.bind_group = Self::create_bind_group(
            &self.device,
            &self.bind_group_layout,
            "widget-quad-bind-group",
            &self.paint_buffer,
            &self.instance_buffer,
            self.clip_buffer.buffer(),
        );
        if let Some(cm) = &mut self.clip_mask {
            cm.bind_group = Self::create_bind_group(
                &self.device,
                &self.bind_group_layout,
                "widget-quad-clip-mask-bind-group",
                &self.paint_buffer,
                &cm.instance_buffer,
                cm.clip_buffer.buffer(),
            );
        }
    }

    pub fn update(&mut self, queue: &wgpu::Queue, delta: &SceneDelta, viewport: &Viewport) {
        for &id in &delta.removed {
            self.free_slot(queue, id);
        }
        for item in &delta.added {
            let Some((instance, paint)) = self.item_to_instance(item, viewport) else {
                continue;
            };
            let Some(slot) = self.allocate_slot(queue) else {
                continue;
            };
            self.id_to_slot.insert(item.id, slot);
            self.write_item_to_slot(queue, slot, None, item, instance, paint);
        }
        for item in &delta.modified {
            if let Some((instance, paint)) = self.item_to_instance(item, viewport) {
                let existing = self.id_to_slot.get(&item.id).copied();
                let slot = match existing {
                    Some(slot) => slot,
                    None => match self.allocate_slot(queue) {
                        Some(slot) => {
                            self.id_to_slot.insert(item.id, slot);
                            slot
                        }
                        None => continue,
                    },
                };
                let old_meta =
                    existing.map(|s| self.slot_meta.get(s as usize).copied().unwrap_or((0, 0)));
                self.write_item_to_slot(queue, slot, old_meta, item, instance, paint);
            } else {
                self.free_slot(queue, item.id);
            }
        }
    }

    fn write_item_to_slot(
        &mut self,
        queue: &wgpu::Queue,
        slot: u32,
        old_meta: Option<(u32, u32)>,
        item: &SceneItem,
        mut instance: QuadInstance,
        paint: GradientPaint,
    ) {
        let old_paint = if let Some((old_clip, old_paint)) = old_meta {
            self.clip_buffer.release_retained(old_clip);
            old_paint
        } else {
            0
        };
        let (clip_index, clip_recreated) = self.clip_buffer.intern_retained(
            &self.device,
            queue,
            "widget-quad-clips",
            GpuClip::from_clips(&item.clips),
        );
        let paint_slot = if instance.mode == MODE_LINEAR_GRADIENT {
            let ps = if old_paint != 0 {
                old_paint
            } else {
                self.allocate_paint_slot(queue)
            };
            self.write_paint(queue, ps, &paint);
            ps
        } else {
            self.release_paint_slot(old_paint);
            0
        };
        if clip_recreated {
            self.rebuild_bind_group();
        }
        instance.clip_index = clip_index;
        instance.paint_slot = paint_slot;
        self.set_slot_meta(slot, (clip_index, paint_slot));
        self.write_instance(queue, slot, instance);
    }

    /// Re-uploads retained instances when viewport conversion changes without
    /// changing renderer-neutral scene primitives.
    pub fn refresh_viewport(
        &mut self,
        queue: &wgpu::Queue,
        items: &[SceneItem],
        viewport: &Viewport,
    ) {
        let mut max_written = 0usize;
        for item in items {
            if let Some(slot) = self.id_to_slot.get(&item.id).copied()
                && let Some((mut instance, _)) = self.item_to_instance(item, viewport)
            {
                let (clip_index, paint_slot) =
                    self.slot_meta.get(slot as usize).copied().unwrap_or((0, 0));
                instance.clip_index = clip_index;
                instance.paint_slot = paint_slot;
                let idx = slot as usize;
                if idx >= self.cpu_instances.len() {
                    self.cpu_instances.resize(idx + 1, QuadInstance::zeroed());
                }
                self.cpu_instances[idx] = instance;
                max_written = max_written.max(idx + 1);
            }
        }
        if max_written > 0 {
            queue.write_buffer(
                &self.instance_buffer,
                0,
                bytemuck::cast_slice(&self.cpu_instances[..max_written]),
            );
        }
    }

    /// Rebuilds the dense 4-byte-per-instance paint-order indirection buffer so
    /// contiguous runs of quad primitives batch into 1 draw call regardless of
    /// `free_slots` fragmentation.
    pub(crate) fn sync_paint_order(&mut self, queue: &wgpu::Queue, items: &[SceneItem]) {
        self.paint_order_staging.clear();
        self.paint_order_staging_ids.clear();
        for item in items {
            if let Some(&slot) = self.id_to_slot.get(&item.id) {
                self.paint_order_staging.push(slot);
                self.paint_order_staging_ids.push(item.id);
            }
        }
        let needed = self.paint_order_staging.len() as u32;
        let mut grew = false;
        if needed > self.paint_order_capacity {
            let new_cap = self.paint_order_capacity.saturating_mul(2).max(needed);
            self.paint_order_buffer =
                Self::create_order_buffer(&self.device, "widget-quad-paint-order", new_cap);
            self.paint_order_capacity = new_cap;
            grew = true;
        }
        let slots_changed = grew || self.paint_order_staging != self.paint_order_prev;
        let ids_changed = self.paint_order_staging_ids != self.paint_order_prev_ids;
        if !slots_changed && !ids_changed {
            return;
        }
        if ids_changed || slots_changed {
            self.paint_order_index.clear();
            for (order_idx, &id) in self.paint_order_staging_ids.iter().enumerate() {
                self.paint_order_index.insert(id, order_idx as u32);
            }
            self.paint_order_prev_ids.clear();
            self.paint_order_prev_ids
                .extend_from_slice(&self.paint_order_staging_ids);
        }
        if slots_changed {
            self.paint_order_prev.clear();
            self.paint_order_prev
                .extend_from_slice(&self.paint_order_staging);
            if !self.paint_order_staging.is_empty() {
                queue.write_buffer(
                    &self.paint_order_buffer,
                    0,
                    bytemuck::cast_slice(&self.paint_order_staging),
                );
            }
        }
    }

    pub(crate) fn paint_order_of(&self, id: u64) -> Option<u32> {
        self.paint_order_index.get(&id).copied()
    }

    pub(crate) fn encode_paint_order_range<'a>(
        &'a self,
        pass: &mut wgpu::RenderPass<'a>,
        start: u32,
        count: u32,
    ) {
        let len = self.paint_order_staging.len() as u32;
        if count == 0 || start >= len {
            return;
        }
        let end = start.saturating_add(count).min(len);
        pass.set_pipeline(&self.pipeline);
        pass.set_bind_group(0, &self.bind_group, &[]);
        pass.set_vertex_buffer(0, self.vertex_buffer.slice(..));
        pass.set_vertex_buffer(1, self.paint_order_buffer.slice(..));
        pass.set_index_buffer(self.index_buffer.slice(..), wgpu::IndexFormat::Uint16);
        pass.draw_indexed(0..6, 0, start..end);
    }

    /// Draws retained items in the supplied back-to-front scene paint order.
    pub fn encode_ordered<'a>(
        &'a self,
        pass: &mut wgpu::RenderPass<'a>,
        paint_order: impl IntoIterator<Item = u64>,
    ) {
        let mut run = QuadRun::new();
        for id in paint_order {
            if let Some(slot) = self.slot_of(id) {
                run.extend(self, pass, slot);
            } else {
                run.flush(self, pass);
            }
        }
        run.flush(self, pass);
    }

    pub(crate) fn encode_range<'a>(
        &'a self,
        pass: &mut wgpu::RenderPass<'a>,
        start: u32,
        count: u32,
    ) {
        let capacity = self.instance_count.min(self.instance_capacity);
        if count != 0 && start < capacity {
            self.encode_impl(pass, start, count.min(capacity - start));
        }
    }

    fn encode_impl<'a>(&'a self, pass: &mut wgpu::RenderPass<'a>, start: u32, count: u32) {
        let end = start.saturating_add(count).min(self.instance_capacity);
        if start >= end {
            return;
        }
        pass.set_pipeline(&self.pipeline);
        pass.set_bind_group(0, &self.bind_group, &[]);
        pass.set_vertex_buffer(0, self.vertex_buffer.slice(..));
        pass.set_vertex_buffer(1, self.identity_order_buffer.slice(..));
        pass.set_index_buffer(self.index_buffer.slice(..), wgpu::IndexFormat::Uint16);
        pass.draw_indexed(0..6, 0, start..end);
    }

    /// Uploads one dest-in instance per masked external before the paint walk.
    pub(crate) fn upload_clip_masks(
        &mut self,
        queue: &wgpu::Queue,
        masks: &[(&[RoundedClip], Rect)],
        viewport: &Viewport,
    ) {
        if masks.is_empty() {
            return;
        }
        self.ensure_clip_mask_capacity(masks.len() as u32);
        let clip_mask = self.clip_mask.as_mut().expect("clip mask initialized");
        clip_mask.clip_buffer.reset();
        let instances: Vec<QuadInstance> = masks
            .iter()
            .map(|(clips, rect)| {
                let clip_index = clip_mask
                    .clip_buffer
                    .intern_deferred(GpuClip::from_clips(clips));
                Self::clip_mask_instance(*rect, clip_index, viewport)
            })
            .collect();
        if clip_mask
            .clip_buffer
            .flush_all(&self.device, queue, "widget-quad-clip-mask-clips")
        {
            clip_mask.bind_group = Self::create_bind_group(
                &self.device,
                &self.bind_group_layout,
                "widget-quad-clip-mask-bind-group",
                &self.paint_buffer,
                &clip_mask.instance_buffer,
                clip_mask.clip_buffer.buffer(),
            );
        }
        queue.write_buffer(
            &clip_mask.instance_buffer,
            0,
            bytemuck::cast_slice(&instances),
        );
    }

    pub(crate) fn encode_clip_mask<'a>(&'a self, pass: &mut wgpu::RenderPass<'a>, slot: u32) {
        let Some(clip_mask) = &self.clip_mask else {
            return;
        };
        pass.set_pipeline(&clip_mask.pipeline);
        pass.set_bind_group(0, &clip_mask.bind_group, &[]);
        pass.set_vertex_buffer(0, self.vertex_buffer.slice(..));
        pass.set_vertex_buffer(1, self.identity_order_buffer.slice(..));
        pass.set_index_buffer(self.index_buffer.slice(..), wgpu::IndexFormat::Uint16);
        pass.draw_indexed(0..6, 0, slot..slot + 1);
    }

    fn build_instance(spec: &QuadSpec, viewport: &Viewport) -> QuadInstance {
        let size = spec.rect.size();
        let shape_size = spec.shape_rect.size();
        QuadInstance {
            rect: viewport.dp_rect_to_ndc(&spec.rect),
            color: spec.color.to_array(),
            radii: spec.radii,
            shape_rect: [
                finite_difference(spec.shape_rect.min.x, spec.rect.min.x),
                finite_difference(spec.shape_rect.min.y, spec.rect.min.y),
                shape_size.width,
                shape_size.height,
            ],
            occluder_rect: [
                finite_difference(spec.occluder_rect.min.x, spec.rect.min.x),
                finite_difference(spec.occluder_rect.min.y, spec.rect.min.y),
                finite_difference(spec.occluder_rect.max.x, spec.occluder_rect.min.x),
                finite_difference(spec.occluder_rect.max.y, spec.occluder_rect.min.y),
            ],
            occluder_radii: spec.occluder_radii,
            logical_geom: [spec.rect.min.x, spec.rect.min.y, size.width, size.height],
            params: [spec.border_width, spec.blur_radius],
            mode: spec.mode,
            clip_index: 0,
            paint_slot: 0,
            _pad: [0; 3],
        }
    }

    fn clip_mask_instance(rect: Rect, clip_index: u32, viewport: &Viewport) -> QuadInstance {
        let spec = QuadSpec {
            rect,
            shape_rect: rect,
            occluder_rect: Rect {
                min: rect.min,
                max: rect.min,
            },
            color: crate::scene::primitive::Color::WHITE,
            radii: [0.0; 4],
            occluder_radii: [0.0; 4],
            border_width: 0.0,
            blur_radius: 0.0,
            mode: MODE_CLIP_MASK,
        };
        let mut inst = Self::build_instance(&spec, viewport);
        inst.clip_index = clip_index;
        inst
    }

    fn ensure_clip_mask_capacity(&mut self, required: u32) {
        let device = &self.device;
        let layout = &self.bind_group_layout;
        let paint_buffer = &self.paint_buffer;
        let clip_mask = self.clip_mask.get_or_insert_with(|| {
            let shader = Self::create_shader(device, false);
            let pipeline_layout = Self::create_pipeline_layout(device, layout);
            let pipeline = Self::create_quad_pipeline(
                device,
                "widget-quad-clip-mask-pipeline",
                &pipeline_layout,
                &shader,
                self.target_format,
                CLIP_MASK_BLEND,
            );
            let capacity = INITIAL_CLIP_MASK_CAPACITY.max(required);
            let instance_buffer = Self::create_instance_buffer(
                device,
                "widget-quad-clip-mask-instance",
                capacity,
                wgpu::BufferUsages::empty(),
            );
            let clip_buffer = ClipBuffer::new(device, "widget-quad-clip-mask-clips");
            let bind_group = Self::create_bind_group(
                device,
                layout,
                "widget-quad-clip-mask-bind-group",
                paint_buffer,
                &instance_buffer,
                clip_buffer.buffer(),
            );
            ClipMaskResources {
                pipeline,
                instance_buffer,
                bind_group,
                clip_buffer,
                capacity,
            }
        });
        if required > clip_mask.capacity {
            let new_capacity = clip_mask.capacity.saturating_mul(2).max(required);
            clip_mask.instance_buffer = Self::create_instance_buffer(
                device,
                "widget-quad-clip-mask-instance",
                new_capacity,
                wgpu::BufferUsages::empty(),
            );
            clip_mask.capacity = new_capacity;
            clip_mask.bind_group = Self::create_bind_group(
                device,
                layout,
                "widget-quad-clip-mask-bind-group",
                paint_buffer,
                &clip_mask.instance_buffer,
                clip_mask.clip_buffer.buffer(),
            );
        }
        // Identity order buffer must also cover clip mask slots.
        if clip_mask.capacity > self.instance_capacity {
            self.identity_order_buffer =
                Self::create_identity_order_buffer(&self.device, clip_mask.capacity);
        }
    }

    fn item_to_instance(
        &self,
        item: &SceneItem,
        viewport: &Viewport,
    ) -> Option<(QuadInstance, GradientPaint)> {
        let paint_mode = |paint: &crate::Paint| {
            if matches!(paint, crate::Paint::LinearGradient(_)) {
                MODE_LINEAR_GRADIENT
            } else {
                MODE_SOLID
            }
        };
        let t = item.transform;
        let is_identity = t.is_identity();
        let spec = match &item.primitive {
            Primitive::Icon { icon, rect, color } => {
                let rect = if is_identity {
                    *rect
                } else {
                    t.transform_rect(*rect)
                };
                QuadSpec::from_rect(rect, *color, [0.0; 4], 0.0, icon.render_mode())
            }
            Primitive::Quad {
                rect,
                paint,
                corner_radii,
            } => {
                let (rect, radii) = if is_identity {
                    (*rect, *corner_radii)
                } else {
                    (t.transform_rect(*rect), t.transform_radii(*corner_radii))
                };
                QuadSpec::from_rect(rect, paint.first_color(), radii, 0.0, paint_mode(paint))
            }
            Primitive::Border {
                rect,
                width,
                paint,
                corner_radii,
            } => {
                let (rect, radii, width) = if is_identity {
                    (*rect, *corner_radii, *width)
                } else {
                    (
                        t.transform_rect(*rect),
                        t.transform_radii(*corner_radii),
                        *width * t.min_scale(),
                    )
                };
                QuadSpec::from_rect(rect, paint.first_color(), radii, width, paint_mode(paint))
            }
            Primitive::OuterShadow {
                rect,
                shape_rect,
                occluder_rect,
                color,
                corner_radii,
                occluder_radii,
                blur_radius,
            } => {
                if is_identity {
                    QuadSpec {
                        rect: *rect,
                        shape_rect: *shape_rect,
                        occluder_rect: *occluder_rect,
                        color: *color,
                        radii: *corner_radii,
                        occluder_radii: *occluder_radii,
                        border_width: 0.0,
                        blur_radius: *blur_radius,
                        mode: MODE_SHADOW,
                    }
                } else {
                    QuadSpec {
                        rect: t.transform_rect(*rect),
                        shape_rect: t.transform_rect(*shape_rect),
                        occluder_rect: t.transform_rect(*occluder_rect),
                        color: *color,
                        radii: t.transform_radii(*corner_radii),
                        occluder_radii: t.transform_radii(*occluder_radii),
                        border_width: 0.0,
                        blur_radius: *blur_radius * t.min_scale(),
                        mode: MODE_SHADOW,
                    }
                }
            }
            _ => return None,
        };
        Some((
            Self::build_instance(&spec, viewport),
            GradientPaint::for_primitive(&item.primitive),
        ))
    }

    fn set_slot_meta(&mut self, slot: u32, meta: (u32, u32)) {
        let idx = slot as usize;
        if idx >= self.slot_meta.len() {
            self.slot_meta.resize(idx + 1, (0, 0));
        }
        self.slot_meta[idx] = meta;
    }

    fn allocate_paint_slot(&mut self, queue: &wgpu::Queue) -> u32 {
        if let Some(slot) = self.free_paint_slots.pop() {
            return slot;
        }
        if self.next_paint_slot >= self.paint_capacity {
            let new_capacity = self
                .paint_capacity
                .saturating_mul(2)
                .max(self.next_paint_slot + 1);
            let new_paints = Self::create_paint_buffer(&self.device, new_capacity);
            crate::renderer::grow_storage_buffer(
                &self.device,
                queue,
                &self.paint_buffer,
                &new_paints,
                self.paint_capacity as u64 * std::mem::size_of::<GradientPaint>() as u64,
                "widget-quad-paint-grow",
            );
            self.paint_buffer = new_paints;
            self.paint_capacity = new_capacity;
            self.rebuild_bind_group();
        }
        let slot = self.next_paint_slot;
        self.next_paint_slot += 1;
        slot
    }

    fn release_paint_slot(&mut self, slot: u32) {
        if slot != 0 {
            self.free_paint_slots.push(slot);
        }
    }

    fn write_paint(&self, queue: &wgpu::Queue, paint_slot: u32, paint: &GradientPaint) {
        queue.write_buffer(
            &self.paint_buffer,
            paint_slot as u64 * std::mem::size_of::<GradientPaint>() as u64,
            bytemuck::bytes_of(paint),
        );
    }

    fn write_instance(&mut self, queue: &wgpu::Queue, slot: u32, instance: QuadInstance) {
        let idx = slot as usize;
        if idx >= self.cpu_instances.len() {
            self.cpu_instances.resize(idx + 1, QuadInstance::zeroed());
        }
        self.cpu_instances[idx] = instance;
        queue.write_buffer(
            &self.instance_buffer,
            slot as u64 * std::mem::size_of::<QuadInstance>() as u64,
            bytemuck::bytes_of(&instance),
        );
    }

    pub(crate) fn slot_of(&self, id: u64) -> Option<u32> {
        self.id_to_slot.get(&id).copied()
    }

    fn free_slot(&mut self, queue: &wgpu::Queue, id: u64) {
        if let Some(slot) = self.id_to_slot.remove(&id) {
            if let Some(&(clip_idx, paint_slot)) = self.slot_meta.get(slot as usize) {
                self.clip_buffer.release_retained(clip_idx);
                self.release_paint_slot(paint_slot);
                self.slot_meta[slot as usize] = (0, 0);
            }
            self.free_slots.push(slot);
            if let Some(entry) = self.cpu_instances.get_mut(slot as usize) {
                *entry = QuadInstance::zeroed();
            }
            queue.write_buffer(
                &self.instance_buffer,
                slot as u64 * std::mem::size_of::<QuadInstance>() as u64,
                bytemuck::bytes_of(&QuadInstance::zeroed()),
            );
        }
    }

    fn allocate_slot(&mut self, queue: &wgpu::Queue) -> Option<u32> {
        if let Some(slot) = self.free_slots.pop() {
            return Some(slot);
        }
        if self.instance_count == self.instance_capacity {
            self.grow_instance_buffer(queue, self.instance_count.checked_add(1)?);
        }
        let slot = self.instance_count;
        self.instance_count += 1;
        Some(slot)
    }

    fn grow_instance_buffer(&mut self, queue: &wgpu::Queue, required_capacity: u32) {
        debug_assert!(required_capacity > self.instance_capacity);
        let new_capacity = self
            .instance_capacity
            .saturating_mul(2)
            .max(required_capacity);
        assert!(new_capacity > self.instance_capacity);

        let new_buffer = Self::create_instance_buffer(
            &self.device,
            "widget-quad-instance-grown",
            new_capacity,
            wgpu::BufferUsages::COPY_SRC,
        );
        crate::renderer::grow_storage_buffer(
            &self.device,
            queue,
            &self.instance_buffer,
            &new_buffer,
            self.instance_capacity as u64 * std::mem::size_of::<QuadInstance>() as u64,
            "widget-quad-instance-grow",
        );
        self.instance_buffer = new_buffer;
        let identity_capacity = self
            .clip_mask
            .as_ref()
            .map_or(new_capacity, |cm| new_capacity.max(cm.capacity));
        self.identity_order_buffer =
            Self::create_identity_order_buffer(&self.device, identity_capacity);
        self.instance_capacity = new_capacity;
        self.rebuild_bind_group();
    }
}

/// Tracks the contiguous run of quad-renderer slots being batched into one
/// draw call. A slot extends the run only while numerically adjacent to the
/// previous one; anything else flushes the open run first.
pub(crate) struct QuadRun {
    start: Option<u32>,
    count: u32,
    previous: Option<u32>,
}

impl QuadRun {
    pub(crate) fn new() -> Self {
        Self {
            start: None,
            count: 0,
            previous: None,
        }
    }

    pub(crate) fn flush<'a>(
        &mut self,
        renderer: &'a QuadRenderer,
        pass: &mut wgpu::RenderPass<'a>,
    ) {
        if let Some(start_slot) = self.start.take() {
            renderer.encode_range(pass, start_slot, self.count);
        }
        self.count = 0;
        self.previous = None;
    }

    pub(crate) fn extend<'a>(
        &mut self,
        renderer: &'a QuadRenderer,
        pass: &mut wgpu::RenderPass<'a>,
        slot: u32,
    ) {
        if self.previous != Some(slot.saturating_sub(1)) {
            self.flush(renderer, pass);
            self.start = Some(slot);
        }
        self.count += 1;
        self.previous = Some(slot);
    }
}

#[cfg(test)]
mod tests;
