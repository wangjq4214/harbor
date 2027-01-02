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
    if mode == 24u {
        // RotateCw: circular clockwise arrow for pane restart
        let v = p - vec2<f32>(12.0, 12.0);
        let in_gap = v.x > 0.0 && v.y < 0.0 && v.x > -v.y;
        let d_arc = select(
            abs(length(v) - 9.0) - 1.0,
            min(
                length(p - vec2<f32>(21.0, 12.0)),
                length(p - vec2<f32>(18.364, 5.636)),
            ) - 1.0,
            in_gap,
        );
        let d_tip = segment_distance(p, vec2<f32>(18.364, 5.636), vec2<f32>(21.0, 8.0));
        let d_v = segment_distance(p, vec2<f32>(21.0, 3.0), vec2<f32>(21.0, 8.0));
        let d_h = segment_distance(p, vec2<f32>(21.0, 8.0), vec2<f32>(16.0, 8.0));
        return min(d_arc, min(d_tip, min(d_v, d_h)));
    }
    if mode == 25u {
        // Pin: pushpin outline
        let d_top = segment_distance(p, vec2<f32>(8.0, 4.0), vec2<f32>(16.0, 4.0));
        let d_stems = min(
            segment_distance(p, vec2<f32>(9.0, 4.0), vec2<f32>(9.0, 11.0)),
            segment_distance(p, vec2<f32>(15.0, 4.0), vec2<f32>(15.0, 11.0)),
        );
        let d_flares = min(
            segment_distance(p, vec2<f32>(9.0, 11.0), vec2<f32>(6.0, 16.0)),
            segment_distance(p, vec2<f32>(15.0, 11.0), vec2<f32>(18.0, 16.0)),
        );
        let d_base = segment_distance(p, vec2<f32>(6.0, 16.0), vec2<f32>(18.0, 16.0));
        let d_needle = segment_distance(p, vec2<f32>(12.0, 16.0), vec2<f32>(12.0, 21.0));
        return min(min(d_top, d_stems), min(min(d_flares, d_base), d_needle));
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
