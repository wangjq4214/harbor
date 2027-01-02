// Native iOS 27 Liquid Glass optics, 13-tap diamond Mipmap downsample, Squircle SDF,
// dual-ray refraction, vivid rim response, and legacy frost/tone adapted from
// Glass-HQ/liquid-glass (MIT).
//
// Copyright (c) 2026 Glass HQ
//
// Permission is hereby granted, free of charge, to any person obtaining a copy
// of this software and associated documentation files (the "Software"), to deal
// in the Software without restriction, including without limitation the rights
// to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
// copies of the Software, and to permit persons to whom the Software is
// furnished to do so, subject to the following conditions:
//
// The above copyright notice and this permission notice shall be included in all
// copies or substantial portions of the Software.
//
// THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
// IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
// FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
// AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
// LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
// OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
// SOFTWARE.
//
// Native rounded geometry and premultiplied composition are Harbor's.
@group(0) @binding(0) var source: texture_2d<f32>;
@group(0) @binding(1) var original: texture_2d<f32>;
@group(0) @binding(2) var linear_sampler: sampler;

@vertex
fn vs_main(@builtin(vertex_index) i: u32) -> @builtin(position) vec4<f32> {
    let positions = array<vec2<f32>, 3>(vec2<f32>(-1.0, -1.0), vec2<f32>(3.0, -1.0), vec2<f32>(-1.0, 3.0));
    return vec4<f32>(positions[i], 0.0, 1.0);
}

fn clamp_pool_uv(uv: vec2<f32>, bounds: vec4<f32>) -> vec2<f32> {
    let half_texel = bounds.zw;
    let max_uv = max(bounds.xy - half_texel, half_texel);
    return clamp(uv * bounds.xy, half_texel, max_uv);
}

fn clamp_lod_uv(uv: vec2<f32>, pool_bounds: vec4<f32>, lod: f32) -> vec2<f32> {
    let max_lvl = textureNumLevels(source) - 1u;
    let clamped_lod = max(lod, 0.0);
    let lvl_f = min(u32(floor(clamped_lod)), max_lvl);
    let lvl_c = min(u32(ceil(clamped_lod)), max_lvl);
    let pyr_full = vec2<f32>(textureDimensions(source, 0));
    let active_full = round(pool_bounds.xy * pyr_full);

    let pyr_f = vec2<f32>(textureDimensions(source, lvl_f));
    let active_f = max(floor(active_full / exp2(f32(lvl_f))), vec2<f32>(1.0));
    let half_f = vec2<f32>(0.5) / pyr_f;
    let max_uv_f = max((active_f / pyr_f) - half_f, half_f);

    let pyr_c = vec2<f32>(textureDimensions(source, lvl_c));
    let active_c = max(floor(active_full / exp2(f32(lvl_c))), vec2<f32>(1.0));
    let half_c = vec2<f32>(0.5) / pyr_c;
    let max_uv_c = max((active_c / pyr_c) - half_c, half_c);

    // Trilinear filtering samples both floor(lod) and ceil(lod), so clamp to
    // the intersection of both levels' initialized texel-center bounds.
    let hi = min(max_uv_f, max_uv_c);
    let lo = min(max(half_f, half_c), hi);
    return clamp(uv * (active_full / pyr_full), lo, hi);
}

fn mip_lod(blur_dp: f32, scale: f32, max_lod: f32) -> f32 {
    let blur_px = blur_dp * scale;
    if blur_px <= 1.0 {
        return 0.0;
    }
    return clamp(log2(blur_px) * 0.85, 0.0, max_lod);
}

fn cached_blit_at(p: vec4<f32>, dest_even: vec2<f32>) -> vec4<f32> {
    return textureLoad(source, vec2<i32>(p.xy) - vec2<i32>(dest_even), 0);
}

fn coverage(p: vec2<f32>, rect: vec4<f32>, radii: vec4<f32>, mode: u32) -> f32 {
    let q = p - rect.xy;
    let right = q.x > rect.z * 0.5;
    let bottom = q.y > rect.w * 0.5;
    let radius = select(select(radii.x, radii.y, right), select(radii.w, radii.z, right), bottom);
    let d = abs(q - rect.zw * 0.5) - rect.zw * 0.5 + vec2<f32>(radius);
    let distance = length(max(d, vec2<f32>(0.0))) + min(max(d.x, d.y), 0.0) - radius;
    let aa = max(fwidth(distance), 0.0001);
    return select(1.0 - smoothstep(-aa * 0.5, aa * 0.5, distance), select(0.0, 1.0, distance <= 0.0), mode == 1u);
}

fn straight(color: vec4<f32>) -> vec3<f32> {
    return color.rgb / max(color.a, 0.00001);
}
fn ign_dither(pos: vec2<f32>) -> f32 {
    return (fract(52.9829189 * fract(dot(floor(pos), vec2<f32>(0.06711056, 0.00583715)))) - 0.5) / 255.0;
}
fn to_srgb(v: vec3<f32>) -> vec3<f32> {
    return select(12.92 * v, 1.055 * pow(max(v, vec3<f32>(0.0)), vec3<f32>(1.0 / 2.4)) - 0.055, v > vec3<f32>(0.0031308));
}
fn to_linear(v: vec3<f32>) -> vec3<f32> {
    return select(v / 12.92, pow((v + 0.055) / 1.055, vec3<f32>(2.4)), v > vec3<f32>(0.04045));
}

@fragment
fn fs_blit(@builtin(position) p: vec4<f32>) -> @location(0) vec4<f32> {
    return textureLoad(source, vec2<i32>(p.xy), 0);
}

// ── Shared 13-Tap Diamond Mipmap Pyramid Downsample ─────────────────────────

struct MipDownsampleParams {
    src_bounds: vec4<f32>, // src_active_w/src_tex_w, src_active_h/src_tex_h, 0.5/src_tex_w, 0.5/src_tex_h
    texel_step: vec4<f32>, // 1.0/src_tex_w, 1.0/src_tex_h, dst_active_w, dst_active_h
};

@group(0) @binding(5) var<uniform> mip_params: MipDownsampleParams;

fn sample_mip_clamped(uv: vec2<f32>) -> vec4<f32> {
    let half_texel = mip_params.src_bounds.zw;
    let max_uv = max(mip_params.src_bounds.xy - half_texel, half_texel);
    return textureSampleLevel(source, linear_sampler, clamp(uv, half_texel, max_uv), 0.0);
}

@fragment
fn fs_downsample_mip(@builtin(position) p: vec4<f32>) -> @location(0) vec4<f32> {
    let uv_norm = p.xy / mip_params.texel_step.zw;
    let center = clamp_pool_uv(uv_norm, mip_params.src_bounds);
    let step = mip_params.texel_step.xy;

    // 13-tap diamond (QuartzCore / Jimenez) weights summing to 1.0:
    // center: 0.125, 4 inner diagonals: 0.125 each, 4 outer axis: 0.0625 each, 4 outer corners: 0.03125 each.
    let e = sample_mip_clamped(center);

    let b = sample_mip_clamped(center + vec2<f32>(-step.x, -step.y));
    let d = sample_mip_clamped(center + vec2<f32>( step.x, -step.y));
    let f = sample_mip_clamped(center + vec2<f32>(-step.x,  step.y));
    let h = sample_mip_clamped(center + vec2<f32>( step.x,  step.y));

    let j = sample_mip_clamped(center + vec2<f32>(0.0, -2.0 * step.y));
    let k = sample_mip_clamped(center + vec2<f32>(-2.0 * step.x, 0.0));
    let l = sample_mip_clamped(center + vec2<f32>( 2.0 * step.x, 0.0));
    let m = sample_mip_clamped(center + vec2<f32>(0.0,  2.0 * step.y));

    let a = sample_mip_clamped(center + vec2<f32>(-2.0 * step.x, -2.0 * step.y));
    let c = sample_mip_clamped(center + vec2<f32>( 2.0 * step.x, -2.0 * step.y));
    let g = sample_mip_clamped(center + vec2<f32>(-2.0 * step.x,  2.0 * step.y));
    let i = sample_mip_clamped(center + vec2<f32>( 2.0 * step.x,  2.0 * step.y));

    return e * 0.125
        + (b + d + f + h) * 0.125
        + (j + k + l + m) * 0.0625
        + (a + c + g + i) * 0.03125;
}

// ── Single-Pass iOS 27 Liquid Glass Optics Shader ───────────────────────────

struct GlassParams {
    crop: vec4<f32>,          // physical crop (x, y, w, h)
    viewport_meta: vec4<f32>, // scale, max_lod, dest_even_x, dest_even_y
    pool_bounds: vec4<f32>,   // crop_w/pyr_w, crop_h/pyr_h, 0.5/pyr_w, 0.5/pyr_h
    clip_rect0: vec4<f32>,
    clip_radii0: vec4<f32>,
    clip_rect1: vec4<f32>,
    clip_radii1: vec4<f32>,
    clip_meta: vec4<u32>,     // clip_count, mode0, mode1, flags (1=dark, 2=sRGB, 4=lens_content, 16=cached_output)
    blur_refract: vec4<f32>,  // blur_center, blur_edge, blur_depth, ovalization
    refract_rays: vec4<f32>,  // inner_width, inner_strength, outer_width, outer_strength
    bleed_params: vec4<f32>,  // bleed_amount, bleed_width, bleed_offset, squircle_n
    rim_params: vec4<f32>,    // rim_top_gain, rim_bottom_gain, rim_saturation, rim_width
    rim_extra: vec4<f32>,     // rim_diffuse, hairline_opacity, hairline_width, ring_opacity
    shadow_params: vec4<f32>, // ring_width, shadow_opacity, shadow_blur, shadow_offset_y
    glow_params: vec4<f32>,   // glow_x, glow_y, glow_intensity, glow_radius
    glow_levels: vec4<f32>,   // glow_lift, glow_spot, 0, 0
    lens_params: vec4<f32>,   // content_refract_dp, content_scale, fringe_strength, fringe_width_dp
    content_viewport: vec4<f32>, // viewport_w_px, viewport_h_px, 0.5/viewport_w_px, 0.5/viewport_h_px
    tone_row0: vec4<f32>,
    tone_row1: vec4<f32>,
    tone_row2: vec4<f32>,
    bleed_row0: vec4<f32>,
    bleed_row1: vec4<f32>,
    bleed_row2: vec4<f32>,
    tint_row0: vec4<f32>,
    tint_row1: vec4<f32>,
    tint_row2: vec4<f32>,
    group_meta: vec4<f32>,           // shape_count (1..=8), melt, soft, 0
    shapes: array<vec4<f32>, 8>,     // logical shapes (x, y, w, h)
    shape_radii: array<vec4<f32>, 8>,// logical corner radii (tl, tr, br, bl)
};

@group(0) @binding(6) var<uniform> glass: GlassParams;
@group(0) @binding(8) var content_tex: texture_2d<f32>;

struct GlassFieldSample {
    d: f32,
    n: vec2<f32>,
    center: vec2<f32>,
    half_min: f32,
};

fn sample_content_clamped(uv: vec2<f32>) -> vec4<f32> {
    let half_texel = glass.content_viewport.zw;
    let max_uv = max(vec2<f32>(1.0) - half_texel, half_texel);
    return textureSampleLevel(content_tex, linear_sampler, clamp(uv, half_texel, max_uv), 0.0);
}

fn lens_refr_normal(logical: vec2<f32>, sample: GlassFieldSample) -> vec2<f32> {
    let center_vec = logical - sample.center;
    let center_len = length(center_vec);
    let center_dir = select(sample.n, center_vec / max(center_len, 0.0001), center_len > 0.001);
    return normalize(mix(sample.n, center_dir, clamp(glass.blur_refract.w, 0.0, 1.0)));
}

fn lens_content_uv_at(logical: vec2<f32>, sample: GlassFieldSample, refr_n: vec2<f32>, scale: f32) -> vec2<f32> {
    let depth = max(-sample.d, 0.0);
    let content_refract = glass.lens_params.x;
    let content_scale = max(glass.lens_params.y, 0.01);
    let mag_pos = sample.center + (logical - sample.center) / content_scale;
    let t_c = clamp(depth / max(sample.half_min, 1.0), 0.0, 1.0);
    let bend_c = (1.0 - sqrt(max((2.0 - t_c) * t_c, 0.0))) * content_refract;
    let refr_pos = mag_pos - refr_n * bend_c;
    return (refr_pos * scale) / max(glass.content_viewport.xy, vec2<f32>(1.0));
}

fn composite_content_over_srgb(base_srgb: vec3<f32>, content_sample: vec4<f32>, srgb_attachment: bool) -> vec3<f32> {
    if content_sample.a <= 0.0001 {
        return base_srgb;
    }
    var fg = straight(content_sample);
    if srgb_attachment {
        fg = to_srgb(fg);
    }
    return mix(base_srgb, fg, clamp(content_sample.a, 0.0, 1.0));
}

// 7-tap RGB spectral dispersion along the outer lens edge band.
// Each RGB channel's weights sum to 1.0 so uniform colors stay neutral while
// high-contrast edges and captured labels exhibit rainbow chromatic edge fringe.
fn sample_lens_fringed(
    refract_uv: vec2<f32>,
    content_uv: vec2<f32>,
    lod: f32,
    refr_n: vec2<f32>,
    band: f32,
    scale: f32,
    srgb_attachment: bool,
) -> vec4<f32> {
    let rw = array<f32, 7>(0.00, 0.02, 0.08, 0.16, 0.24, 0.28, 0.22);
    let gw = array<f32, 7>(0.04, 0.12, 0.22, 0.24, 0.22, 0.12, 0.04);
    let bw = array<f32, 7>(0.22, 0.28, 0.24, 0.16, 0.08, 0.02, 0.00);
    let disp_dp = band * 2.75;
    let bg_scale = scale / max(glass.crop.zw, vec2<f32>(1.0));
    let fg_scale = scale / max(glass.content_viewport.xy, vec2<f32>(1.0));
    var acc = vec3<f32>(0.0);
    var center_alpha = 1.0;
    for (var k = 0u; k < 7u; k += 1u) {
        let s = (f32(k) - 3.0) / 3.0;
        let offset_dp = refr_n * (s * disp_dp);
        let bg_s = textureSampleLevel(
            source,
            linear_sampler,
            clamp_lod_uv(refract_uv + offset_dp * bg_scale, glass.pool_bounds, lod),
            lod,
        );
        if k == 3u {
            center_alpha = bg_s.a;
        }
        var tap_rgb = straight(bg_s);
        if srgb_attachment {
            tap_rgb = to_srgb(tap_rgb);
        }
        tap_rgb = apply_matrix_3x4(tap_rgb, glass.tone_row0, glass.tone_row1, glass.tone_row2);
        tap_rgb = apply_matrix_3x4(tap_rgb, glass.tint_row0, glass.tint_row1, glass.tint_row2);
        let fg_s = sample_content_clamped(content_uv + offset_dp * fg_scale);
        tap_rgb = composite_content_over_srgb(tap_rgb, fg_s, srgb_attachment);
        acc += tap_rgb * vec3<f32>(rw[k], gw[k], bw[k]);
    }
    return vec4<f32>(clamp(acc, vec3<f32>(0.0), vec3<f32>(1.0)), center_alpha);
}

// Apple continuous-curvature Squircle SDF + outward unit normal in logical dp.
fn corner_squircle_sdf(p: vec2<f32>, rect: vec4<f32>, radii: vec4<f32>, n_in: f32) -> vec3<f32> {
    let half_size = rect.zw * 0.5;
    let local = p - rect.xy - half_size;
    let right = local.x > 0.0;
    let bottom = local.y > 0.0;
    let raw_r = select(
        select(radii.x, radii.y, right),
        select(radii.w, radii.z, right),
        bottom,
    );
    let half_min = min(half_size.x, half_size.y);
    let r = clamp(raw_r, 0.0, half_min);
    let signs = vec2<f32>(select(-1.0, 1.0, local.x >= 0.0), select(-1.0, 1.0, local.y >= 0.0));
    let q = abs(local) - half_size + vec2<f32>(r);

    if r <= 0.001 || q.x <= 0.0 || q.y <= 0.0 {
        let d_box = abs(local) - half_size;
        let outside = max(d_box, vec2<f32>(0.0));
        let distance = select(max(q.x, q.y) - r, length(outside) + min(max(d_box.x, d_box.y), 0.0), r <= 0.001);
        var normal = select(vec2<f32>(0.0, 1.0), vec2<f32>(1.0, 0.0), q.x > q.y);
        if r <= 0.001 && length(outside) > 0.0001 {
            normal = normalize(outside);
        }
        return vec3<f32>(distance, normal * signs);
    }

    // Full-pill shapes (radius >= half_min) use true circular arcs (n = 2.0)
    // so endcaps read as real semicircles rather than flattened squircles.
    let is_pill = raw_r >= half_min - 0.5;
    let n = select(clamp(n_in, 2.0, 8.0), 2.0, is_pill);
    let u = max(q, vec2<f32>(0.00001)) / r;
    let ux_n = pow(u.x, n);
    let uy_n = pow(u.y, n);
    let lp = pow(ux_n + uy_n, 1.0 / n);
    let distance = (lp - 1.0) * r;

    let grad = vec2<f32>(pow(u.x, n - 1.0), pow(u.y, n - 1.0));
    let grad_len = max(length(grad), 0.00001);
    let normal = (grad / grad_len) * signs;
    return vec3<f32>(distance, normal);
}

// Multi-shape SDF field (up to 8 shapes) with opposing-normal smooth-union `melt`
// and Clark-formula `soft` distance-field blending.
fn glass_field(p: vec2<f32>) -> GlassFieldSample {
    let count = clamp(u32(glass.group_meta.x + 0.5), 1u, 8u);
    let melt = max(glass.group_meta.y, 0.0);
    let soft = max(glass.group_meta.z, 0.0);
    let squircle_n = glass.bleed_params.w;

    let rect0 = glass.shapes[0];
    let f0 = corner_squircle_sdf(p, rect0, glass.shape_radii[0], squircle_n);
    var d = f0.x;
    var n = f0.yz;
    var center = rect0.xy + rect0.zw * 0.5;
    var half_min = min(rect0.z, rect0.w) * 0.5;

    for (var i = 1u; i < count; i += 1u) {
        let rect_i = glass.shapes[i];
        let fi = corner_squircle_sdf(p, rect_i, glass.shape_radii[i], squircle_n);
        let center_i = rect_i.xy + rect_i.zw * 0.5;
        let half_min_i = min(rect_i.z, rect_i.w) * 0.5;

        // Modulate `melt` by opposing normals (1.0 when facing each other, 0.0 when parallel),
        // while `soft` blends overlapping shapes unconditionally.
        let facing = clamp(0.5 - 0.5 * dot(n, fi.yz), 0.0, 1.0);
        let k = melt * facing + soft;
        if k > 0.0001 {
            let h = max(k - abs(d - fi.x), 0.0) / k;
            let blended_d = min(d, fi.x) - h * h * k * 0.25;
            let w = clamp(0.5 + 0.5 * (fi.x - d) / k, 0.0, 1.0);
            let blended_n = mix(fi.yz, n, w);
            let n_len = length(blended_n);
            n = select(select(fi.yz, n, d < fi.x), blended_n / n_len, n_len > 0.0001);
            center = mix(center_i, center, w);
            half_min = mix(half_min_i, half_min, w);
            d = blended_d;
        } else if fi.x < d {
            d = fi.x;
            n = fi.yz;
            center = center_i;
            half_min = half_min_i;
        }
    }

    return GlassFieldSample(d, n, center, half_min);
}

fn blur_at(depth: f32) -> f32 {
    let t = smoothstep(0.0, max(glass.blur_refract.z, 0.001), depth);
    return mip_lod(
        mix(glass.blur_refract.y, glass.blur_refract.x, t),
        glass.viewport_meta.x,
        glass.viewport_meta.y,
    );
}

fn dual_ray_refract_offset(logical: vec2<f32>, sample: GlassFieldSample) -> vec2<f32> {
    let depth = max(-sample.d, 0.0);
    let half_min = sample.half_min;
    let inner_w = min(glass.refract_rays.x, half_min);
    let inner_s = glass.refract_rays.y;
    let outer_w = min(glass.refract_rays.z, half_min);
    let outer_s = glass.refract_rays.w;

    var disp = 0.0;
    if outer_w > 0.0 && outer_s > 0.0 {
        let t_out = clamp(depth / outer_w, 0.0, 1.0);
        let falloff_out = 1.0 - clamp(sqrt((2.0 - t_out) * t_out), 0.0, 1.0);
        disp += outer_s * falloff_out;
    }
    if inner_w > 0.0 && inner_s > 0.0 {
        let t_in = clamp(depth / inner_w, 0.0, 1.0);
        let falloff_in = (1.0 - t_in) * (1.0 - t_in);
        disp += inner_s * falloff_in;
    }
    if disp <= 0.0 {
        return vec2<f32>(0.0);
    }

    return -lens_refr_normal(logical, sample) * disp;
}

fn apply_matrix_3x4(rgb: vec3<f32>, r0: vec4<f32>, r1: vec4<f32>, r2: vec4<f32>) -> vec3<f32> {
    return clamp(
        vec3<f32>(
            dot(r0.xyz, rgb) + r0.w,
            dot(r1.xyz, rgb) + r1.w,
            dot(r2.xyz, rgb) + r2.w,
        ),
        vec3<f32>(0.0),
        vec3<f32>(1.0),
    );
}

fn boost_saturation(rgb: vec3<f32>, sat: f32) -> vec3<f32> {
    let luma = dot(rgb, vec3<f32>(0.2126, 0.7152, 0.0722));
    return clamp(mix(vec3<f32>(luma), rgb, sat), vec3<f32>(0.0), vec3<f32>(1.0));
}

fn lobe(ny: f32, spread: f32) -> f32 {
    let c = cos(spread);
    return pow(clamp((ny - c) / max(1.0 - c, 0.0001), 0.0, 1.0), 1.35);
}

fn shine(depth: f32, width: f32, aa: f32) -> f32 {
    return clamp((width - depth) / max(aa, 0.25) + 0.5, 0.0, 1.0)
        * clamp(depth / max(aa, 0.25) + 0.5, 0.0, 1.0);
}

fn glass_composite_at(abs_pos: vec2<f32>) -> vec4<f32> {
    let scale = glass.viewport_meta.x;
    let uv = (abs_pos - glass.crop.xy) / glass.crop.zw;
    let logical = abs_pos / scale;

    var clip_mask = 1.0;
    if glass.clip_meta.x > 0u {
        clip_mask *= coverage(logical, glass.clip_rect0, glass.clip_radii0, glass.clip_meta.y);
    }
    if glass.clip_meta.x > 1u {
        clip_mask *= coverage(logical, glass.clip_rect1, glass.clip_radii1, glass.clip_meta.z);
    }

    let srgb_attachment = (glass.clip_meta.w & 2u) != 0u;
    let is_dark = (glass.clip_meta.w & 1u) != 0u;
    let has_content = (glass.clip_meta.w & 4u) != 0u;

    let raw_before = textureSampleLevel(
        original,
        linear_sampler,
        clamp_lod_uv(uv, glass.pool_bounds, 0.0),
        0.0,
    );
    var before = raw_before;
    if has_content {
        let content_uv_raw = abs_pos / max(glass.content_viewport.xy, vec2<f32>(1.0));
        let fg_raw = sample_content_clamped(content_uv_raw);
        before = fg_raw + raw_before * (1.0 - fg_raw.a);
    }
    if clip_mask <= 0.0001 {
        return before;
    }

    let sample = glass_field(logical);
    let d = sample.d;
    let aa = max(fwidth(d), 1.0 / scale);
    let soft = max(glass.group_meta.z, 0.0);
    // Crisp AA edge when soft == 0; Clark logistic Gaussian-SDF softening when soft > aa.
    let glass_mask = select(
        1.0 - smoothstep(-aa * 0.5, aa * 0.5, d),
        1.0 / (1.0 + exp(clamp(d * 2.2 / max(soft, 0.001), -12.0, 12.0))),
        soft > aa,
    );

    // 1. Exterior layer (within outset bounds): soft drop shadow + outward hairline.
    var exterior = before;
    let shadow_opacity = glass.shadow_params.y;
    let shadow_blur = glass.shadow_params.z;
    let shadow_offset_y = glass.shadow_params.w;
    if glass_mask < 0.9999 && shadow_opacity > 0.0 && shadow_blur > 0.0 {
        let shadow_sample = glass_field(logical - vec2<f32>(0.0, shadow_offset_y));
        let sd = max(shadow_sample.d, 0.0);
        let sigma = max(shadow_blur * 0.55, 0.5);
        let shadow_a = shadow_opacity * exp(-0.5 * (sd / sigma) * (sd / sigma)) * (1.0 - glass_mask);
        exterior = exterior * (1.0 - shadow_a) + vec4<f32>(0.0, 0.0, 0.0, shadow_a);
    }

    let hairline_opacity = glass.rim_extra.y;
    let hairline_width = glass.rim_extra.z;
    if glass_mask < 0.9999 && hairline_opacity > 0.0 && hairline_width > 0.0 && d <= hairline_width + aa {
        let hl = smoothstep(-aa * 0.5, aa * 0.5, d)
            * (1.0 - smoothstep(hairline_width - aa * 0.5, hairline_width + aa * 0.5, d));
        let before_srgb = select(straight(before), to_srgb(straight(before)), srgb_attachment);
        let bg_luma = dot(before_srgb, vec3<f32>(0.2126, 0.7152, 0.0722));
        // Anchor bright backgrounds with a crisp dark refraction contour; keep dark backgrounds subtle.
        let luma_scale = mix(0.35, 1.0, smoothstep(0.35, 0.85, bg_luma));
        let hl_a = hl * hairline_opacity * luma_scale;
        let hl_rgb = vec3<f32>(0.0);
        exterior = vec4<f32>(hl_rgb * hl_a, hl_a) + exterior * (1.0 - hl_a);
    }

    if glass_mask <= 0.0001 {
        return mix(before, exterior, clip_mask);
    }

    // 2. Interior layer: depth-dependent pyramid blur + dual-ray refraction + edge bleed.
    let depth = max(-d, 0.0);
    let lod = blur_at(depth);
    let refract_dp = dual_ray_refract_offset(logical, sample);
    let refract_uv = uv + refract_dp * scale / glass.crop.zw;
    let fringe_strength = glass.lens_params.z;
    let fringe_width = max(glass.lens_params.w, 1.0);
    let fringe_band = select(
        0.0,
        (1.0 - smoothstep(0.0, fringe_width, depth)) * fringe_strength,
        has_content,
    );
    var rgb = vec3<f32>(0.0);
    var base_alpha = raw_before.a;
    if has_content && fringe_band > 0.001 {
        let refr_n = lens_refr_normal(logical, sample);
        let content_uv = lens_content_uv_at(logical, sample, refr_n, scale);
        let fringed = sample_lens_fringed(
            refract_uv,
            content_uv,
            lod,
            refr_n,
            fringe_band,
            scale,
            srgb_attachment,
        );
        rgb = fringed.rgb;
        base_alpha = fringed.a;
    } else {
        let base_sample = textureSampleLevel(
            source,
            linear_sampler,
            clamp_lod_uv(refract_uv, glass.pool_bounds, lod),
            lod,
        );

        base_alpha = base_sample.a;
        rgb = straight(base_sample);
        if srgb_attachment {
            rgb = to_srgb(rgb);
        }

        // Tone matrix (saturation vibrancy, gain, lift).
        rgb = apply_matrix_3x4(rgb, glass.tone_row0, glass.tone_row1, glass.tone_row2);

        // Large-surface edge color bleed from outside the glass boundary.
        let bleed_amount = glass.bleed_params.x;
        let bleed_width = glass.bleed_params.y;
        let bleed_offset = glass.bleed_params.z;
        if bleed_amount > 0.0 && bleed_width > 0.0 && depth < bleed_width {
            let bleed_uv = uv + sample.n * (bleed_offset * scale) / glass.crop.zw;
            let bleed_lod = min(lod + 1.0, glass.viewport_meta.y);
            let bleed_sample = textureSampleLevel(
                source,
                linear_sampler,
                clamp_lod_uv(bleed_uv, glass.pool_bounds, bleed_lod),
                bleed_lod,
            );
            var bleed_rgb = straight(bleed_sample);
            if srgb_attachment {
                bleed_rgb = to_srgb(bleed_rgb);
            }
            bleed_rgb = apply_matrix_3x4(bleed_rgb, glass.bleed_row0, glass.bleed_row1, glass.bleed_row2);
            let bw = bleed_amount * pow(1.0 - clamp(depth / bleed_width, 0.0, 1.0), 1.6);
            rgb = mix(rgb, bleed_rgb, bw * bleed_sample.a);
        }

        // Luminance-adaptive tint matrix.
        rgb = apply_matrix_3x4(rgb, glass.tint_row0, glass.tint_row1, glass.tint_row2);

        if has_content {
            let refr_n = lens_refr_normal(logical, sample);
            let content_uv = lens_content_uv_at(logical, sample, refr_n, scale);
            let fg_sample = sample_content_clamped(content_uv);
            rgb = composite_content_over_srgb(rgb, fg_sample, srgb_attachment);
        }
    }

    // Crisp diagonal specular rim (top-left key + bottom-right bounce) + tight bevel.
    let n = sample.n;
    var rim_weight = 0.0;
    if depth < max(glass.rim_params.w * 2.0, 1.0) + aa {
        let light_tl = normalize(vec2<f32>(-0.38, -0.92));
        let light_br = -light_tl;
        let top_lobe = lobe(dot(n, light_tl), 1.32);
        let bottom_lobe = lobe(dot(n, light_br), 1.25);
        let rim_stroke = shine(depth, glass.rim_params.w, aa);
        let rim_soft = pow(1.0 - clamp(depth / max(glass.rim_params.w * 2.0, 1.0), 0.0, 1.0), 2.4);
        let dir_energy = glass.rim_params.x * top_lobe + glass.rim_params.y * bottom_lobe;
        let fresnel_floor = 0.12 * 0.5 * (glass.rim_params.x + glass.rim_params.y);
        let core_weight = clamp((dir_energy + fresnel_floor) * rim_stroke, 0.0, 1.0);
        let soft_weight = clamp(dir_energy * rim_soft * glass.rim_extra.x, 0.0, 1.0);
        rim_weight = max(core_weight, soft_weight);
        if rim_weight > 0.0001 {
            let vivid = boost_saturation(rgb, glass.rim_params.z);
            if soft_weight > 0.0001 {
                let soft_target = clamp(vivid * 1.25 + vec3<f32>(0.12), vec3<f32>(0.0), vec3<f32>(1.0));
                rgb = mix(rgb, soft_target, soft_weight);
            }
            if core_weight > 0.0001 {
                let core_tinted = clamp(vivid * 1.35 + vec3<f32>(0.35), vec3<f32>(0.0), vec3<f32>(1.0));
                let core_target = mix(core_tinted, vec3<f32>(1.0), 0.72);
                rgb = mix(rgb, core_target, core_weight);
            }
        }
    }

    // Integrated inner shadow ring just inside the glass boundary.
    let ring_opacity = glass.rim_extra.w;
    let ring_width = glass.shadow_params.x;
    var ring_a = 0.0;
    if ring_opacity > 0.0 && ring_width > 0.0 && depth < ring_width * 2.0 {
        let ring_falloff = pow(1.0 - clamp(depth / max(ring_width, 0.5), 0.0, 1.0), 1.5);
        let side_bias = clamp(abs(n.x) * 0.7 + 0.3, 0.0, 1.0);
        ring_a = clamp(ring_opacity * ring_falloff * side_bias, 0.0, 1.0);
        rgb *= 1.0 - ring_a;
    }

    // Interactive pointer glow (uniform lift + radial Gaussian spot).
    let glow_intensity = glass.glow_params.z;
    var glow_lift_amount = 0.0;
    if glow_intensity > 0.0 {
        let dist = length(logical - glass.glow_params.xy);
        let radius = max(glass.glow_params.w, 1.0);
        let spot = exp(-0.5 * (dist / radius) * (dist / radius)) * glass.glow_levels.y;
        glow_lift_amount = (glass.glow_levels.x + spot) * glow_intensity;
        rgb = clamp(
            rgb + vec3<f32>(glow_lift_amount) * (1.0 - rgb * 0.35),
            vec3<f32>(0.0),
            vec3<f32>(1.0),
        );
    }

    if glass_mask > 0.001 {
        let d = ign_dither(abs_pos);
        let lo = 1.0 / 255.0;
        let hi = 254.0 / 255.0;
        rgb = vec3<f32>(
            select(rgb.r, clamp(rgb.r + d, 0.0, 1.0), rgb.r > lo && rgb.r < hi),
            select(rgb.g, clamp(rgb.g + d, 0.0, 1.0), rgb.g > lo && rgb.g < hi),
            select(rgb.b, clamp(rgb.b + d, 0.0, 1.0), rgb.b > lo && rgb.b < hi),
        );
    }
    if srgb_attachment {
        rgb = to_linear(rgb);
    }
    var interior = vec4<f32>(rgb * base_alpha, base_alpha);

    // Over transparent host-backdrop regions (e.g. Windows DWM Acrylic where base_sample.a < 1.0),
    // surface-intrinsic glass optics (subtle body sheen, directional rim highlights, inner shadow
    // ring, and pointer glow) must composite with their own alpha instead of vanishing, and
    // must emit valid sRGB-premultiplied values (stored RGB <= alpha) on sRGB attachments so
    // Windows DirectComposition does not clip or bloom over text.
    let transparent_weight = 1.0 - base_alpha;
    if transparent_weight > 0.001 {
        let sheen_srgb = select(vec3<f32>(0.96, 0.97, 0.99), vec3<f32>(0.88, 0.92, 0.98), is_dark);
        let sheen_a = select(0.24, 0.11, is_dark) * transparent_weight;
        let sheen_premul = select(sheen_srgb * sheen_a, to_linear(sheen_srgb * sheen_a), srgb_attachment);
        let sheen = vec4<f32>(sheen_premul, sheen_a);
        interior = interior + sheen * (1.0 - interior.a);

        if rim_weight > 0.0001 {
            let rim_srgb = select(vec3<f32>(1.0), vec3<f32>(0.90, 0.94, 1.0), is_dark);
            let rim_a = clamp(rim_weight * select(0.75, 0.65, is_dark), 0.0, 1.0) * transparent_weight;
            let rim_premul = select(rim_srgb * rim_a, to_linear(rim_srgb * rim_a), srgb_attachment);
            let rim_layer = vec4<f32>(rim_premul, rim_a);
            interior = rim_layer + interior * (1.0 - rim_layer.a);
        }

        if ring_a > 0.0001 {
            let r_a = ring_a * transparent_weight;
            interior = vec4<f32>(0.0, 0.0, 0.0, r_a) + interior * (1.0 - r_a);
        }

        if glow_lift_amount > 0.0001 {
            let g_a = clamp(glow_lift_amount * 0.6, 0.0, 0.6) * transparent_weight;
            let glow_premul = select(vec3<f32>(g_a), to_linear(vec3<f32>(g_a)), srgb_attachment);
            interior = vec4<f32>(glow_premul, g_a) + interior * (1.0 - g_a);
        }
    }

    let combined = mix(exterior, interior, glass_mask);
    return mix(before, combined, clip_mask);
}

@fragment
fn fs_glass(@builtin(position) p: vec4<f32>) -> @location(0) vec4<f32> {
    let cached = (glass.clip_meta.w & 16u) != 0u;
    let abs_pos = select(p.xy, p.xy + glass.viewport_meta.zw, cached);
    return glass_composite_at(abs_pos);
}

@fragment
fn fs_glass_cached_blit(@builtin(position) p: vec4<f32>) -> @location(0) vec4<f32> {
    return cached_blit_at(p, glass.viewport_meta.zw);
}

// ── 5-Band Directional ProgressiveBlur Shader (adapted from upstream frost.frag) ──

struct ProgressiveBlurParams {
    crop: vec4<f32>,          // physical crop (x, y, w, h)
    rect: vec4<f32>,          // logical rect (x, y, w, h)
    radii: vec4<f32>,         // logical corner radii (tl, tr, br, bl)
    edges: vec4<f32>,         // logical band widths (top, right, bottom, left)
    viewport_meta: vec4<f32>, // scale, max_lod, dest_even_x, dest_even_y
    pool_bounds: vec4<f32>,   // crop_w/pyr_w, crop_h/pyr_h, 0.5/pyr_w, 0.5/pyr_h
    blur_meta: vec4<f32>,     // max_blur_dp, 0, 0, 0
    clip_rect0: vec4<f32>,
    clip_radii0: vec4<f32>,
    clip_rect1: vec4<f32>,
    clip_radii1: vec4<f32>,
    clip_meta: vec4<u32>,     // clip_count, mode0, mode1, flags (2=sRGB, 16=cached_output)
};

@group(0) @binding(7) var<uniform> prog: ProgressiveBlurParams;

fn progressive_blur_at(abs_pos: vec2<f32>) -> vec4<f32> {
    let scale = prog.viewport_meta.x;
    let uv = (abs_pos - prog.crop.xy) / prog.crop.zw;
    let logical = abs_pos / scale;

    let before = textureSampleLevel(
        original,
        linear_sampler,
        clamp_lod_uv(uv, prog.pool_bounds, 0.0),
        0.0,
    );

    var mask = coverage(logical, prog.rect, prog.radii, 2u);
    if prog.clip_meta.x > 0u {
        mask *= coverage(logical, prog.clip_rect0, prog.clip_radii0, prog.clip_meta.y);
    }
    if prog.clip_meta.x > 1u {
        mask *= coverage(logical, prog.clip_rect1, prog.clip_radii1, prog.clip_meta.z);
    }
    if mask <= 0.0001 {
        return before;
    }

    // Distance from each configured edge into the interior (logical dp).
    let d_top = logical.y - prog.rect.y;
    let d_right = (prog.rect.x + prog.rect.z) - logical.x;
    let d_bottom = (prog.rect.y + prog.rect.w) - logical.y;
    let d_left = logical.x - prog.rect.x;

    let e_top = select(0.0, clamp(1.0 - d_top / prog.edges.x, 0.0, 1.0), prog.edges.x > 0.0);
    let e_right = select(0.0, clamp(1.0 - d_right / prog.edges.y, 0.0, 1.0), prog.edges.y > 0.0);
    let e_bottom = select(0.0, clamp(1.0 - d_bottom / prog.edges.z, 0.0, 1.0), prog.edges.z > 0.0);
    let e_left = select(0.0, clamp(1.0 - d_left / prog.edges.w, 0.0, 1.0), prog.edges.w > 0.0);

    // Smooth corner composition: equals e_i along any single edge, C1-continuous at corners.
    let t = 1.0 - (1.0 - e_top) * (1.0 - e_right) * (1.0 - e_bottom) * (1.0 - e_left);
    if t <= 0.0001 || prog.blur_meta.x <= 0.0001 {
        return before;
    }

    // 5-band smoothstep partition of unity (`share`) over monotonic mip radii (`reach`).
    let s1 = smoothstep(0.0, 0.25, t);
    let s2 = smoothstep(0.20, 0.50, t);
    let s3 = smoothstep(0.45, 0.75, t);
    let s4 = smoothstep(0.70, 1.00, t);

    let share = array<f32, 5>(
        1.0 - s1,
        s1 * (1.0 - s2),
        s2 * (1.0 - s3),
        s3 * (1.0 - s4),
        s4,
    );
    let max_blur = prog.blur_meta.x;
    let reach = array<f32, 5>(
        0.0,
        max_blur * 0.15,
        max_blur * 0.35,
        max_blur * 0.65,
        max_blur,
    );

    var acc = vec4<f32>(0.0);
    for (var band = 0u; band < 5u; band += 1u) {
        let w = share[band];
        if w > 0.0001 {
            let lod = mip_lod(reach[band], scale, prog.viewport_meta.y);
            let sample_c = select(
                textureSampleLevel(
                    source,
                    linear_sampler,
                    clamp_lod_uv(uv, prog.pool_bounds, lod),
                    lod,
                ),
                before,
                band == 0u,
            );
            acc += sample_c * w;
        }
    }

    if t > 0.001 && acc.a > 0.0001 {
        let srgb_attachment = (prog.clip_meta.w & 2u) != 0u;
        let d = ign_dither(abs_pos);
        let lo = 1.0 / 255.0;
        let hi = 254.0 / 255.0;
        if srgb_attachment {
            var s = to_srgb(clamp(straight(acc), vec3<f32>(0.0), vec3<f32>(1.0)));
            s = vec3<f32>(
                select(s.r, clamp(s.r + d, 0.0, 1.0), s.r > lo && s.r < hi),
                select(s.g, clamp(s.g + d, 0.0, 1.0), s.g > lo && s.g < hi),
                select(s.b, clamp(s.b + d, 0.0, 1.0), s.b > lo && s.b < hi),
            );
            acc = vec4<f32>(clamp(to_linear(s) * acc.a, vec3<f32>(0.0), vec3<f32>(acc.a)), acc.a);
        } else {
            var s = clamp(straight(acc), vec3<f32>(0.0), vec3<f32>(1.0));
            s = vec3<f32>(
                select(s.r, clamp(s.r + d, 0.0, 1.0), s.r > lo && s.r < hi),
                select(s.g, clamp(s.g + d, 0.0, 1.0), s.g > lo && s.g < hi),
                select(s.b, clamp(s.b + d, 0.0, 1.0), s.b > lo && s.b < hi),
            );
            acc = vec4<f32>(clamp(s * acc.a, vec3<f32>(0.0), vec3<f32>(acc.a)), acc.a);
        }
    }
    return mix(before, acc, mask);
}

@fragment
fn fs_progressive_blur(@builtin(position) p: vec4<f32>) -> @location(0) vec4<f32> {
    let cached = (prog.clip_meta.w & 16u) != 0u;
    let abs_pos = select(p.xy, p.xy + prog.viewport_meta.zw, cached);
    return progressive_blur_at(abs_pos);
}

@fragment
fn fs_progressive_blur_cached_blit(@builtin(position) p: vec4<f32>) -> @location(0) vec4<f32> {
    return cached_blit_at(p, prog.viewport_meta.zw);
}
