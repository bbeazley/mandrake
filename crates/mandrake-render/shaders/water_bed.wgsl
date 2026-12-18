fn water_color_at(surface_point: vec3<f32>) -> vec3<f32> {
    if (water.absorb.w < 0.5) {
        return water.water_color.rgb;
    }
    let dims = vec2<f32>(textureDimensions(t_floor)) - vec2<f32>(1.0);
    let uv = water_grid(surface_point) / dims;
    return textureSampleLevel(t_water_color, s_diffuse, uv, 0.0).rgb * water.water_color.a;
}

fn under_water(in: WaterVertexOutput) -> bool {
    return in.level.y > 0.999 && in.level.x > in.world_pos.y + WATER_EPSILON;
}

const WATER_EPSILON: f32 = 0.0078125;

struct BedGeometry {
    shore: f32,
    depth: f32,
    mu: f32,
    path: f32,
    surface_point: vec3<f32>,
    shift: vec2<f32>,
};

fn bed_geometry(in: WaterVertexOutput, footprint: f32) -> BedGeometry {
    let drawn_depth = in.level.x - min_depth() - in.world_pos.y;
    var shore = drawn_depth;
    if (drawn_depth < SHORE_BAND) {
        shore = mix(
            shore_depth(in.world_pos, in.level.x, footprint),
            drawn_depth,
            smoothstep(0.5 * SHORE_BAND, SHORE_BAND, drawn_depth),
        );
    }
    let smooth_depth = select(0.0, max(shore, 0.0), in.level.y > 0.999);
    let depth = smooth_depth * coverage_at(water_grid(in.world_pos));
    let ray = normalize(in.world_pos - scene.camera_pos.xyz);
    let mu = max(-ray.y, 0.05);
    let path = depth / mu;
    let surface_point = in.world_pos - ray * path;
    let shift = refraction_shift(in, ray, surface_point, depth, footprint);
    return BedGeometry(shore, depth, mu, path, surface_point, shift);
}

fn bed_shade(
    in: WaterVertexOutput,
    g: BedGeometry,
    footprint: f32,
    terrain_normal: vec3<f32>,
    texel: vec3<f32>,
) -> vec3<f32> {
    let blurred = blurred_bed(in.uv + g.shift, g.path * water.reflection_extra.y * water.grid.z);
    let bed = mix(texel, blurred.rgb, blurred.a);
    var wet = 1.0;
    if (g.shore < 0.01 || in.level.y <= 0.999) {
        wet = shore_wetness(in, select(-1.0, g.shore, in.level.y > 0.999));
    }
    let wet_bed_linear = srgb_to_linear(bed) * (1.0 - water.wet.y * wet);
    var color: vec3<f32>;
    if (water.extinction.w > 0.5) {
        color = physical_bed_with_caustics(
            wet_bed_linear,
            in.world_pos,
            g.surface_point,
            g.depth,
            g.path,
            g.mu,
            footprint,
        );
    } else {
        color = tuned_bed(scene_encode_srgb(wet_bed_linear), g.surface_point, g.path, g.depth);
    }
    let shallow_sun_lift = select(
        vec3<f32>(0.0),
        (1.0 - smoothstep(0.0, 0.35, g.depth))
            * (vec3<f32>(0.0, 0.035, 0.0) + sun_shadow.sun_dir_intensity.xyz * 0.05),
        sun_shadow.shadow_params.x > 0.0,
    );
    let lighting = eval_terrain_lighting(in.world_pos + shallow_sun_lift, terrain_normal);
    let under = apply_terrain_lighting_and_fog(
        color,
        in.clip_position,
        g.surface_point,
        lighting,
    ).rgb;
    let water_share = smoothstep(0.0, 0.01, g.depth);
    if (water_share >= 1.0) {
        return under;
    }
    let flats = wet_sand_on(
        in,
        terrain_normal,
        apply_terrain_lighting_and_fog(bed, in.clip_position, in.world_pos, lighting).rgb,
        wet,
    );
    return mix(flats, under, water_share);
}

fn bed_color_with_geometry(
    in: WaterVertexOutput,
    g: BedGeometry,
    footprint: f32,
    terrain_normal: vec3<f32>,
    uv_dx: vec2<f32>,
    uv_dy: vec2<f32>,
    affine_uv: vec2<f32>,
    affine_dx: vec2<f32>,
    affine_dy: vec2<f32>,
) -> vec3<f32> {
    let texel = landscape_color_grad(
        in.clip_position,
        in.uv + g.shift,
        uv_dx,
        uv_dy,
        affine_uv + g.shift,
        affine_dx,
        affine_dy,
    );
    return bed_shade(in, g, footprint, terrain_normal, texel);
}

fn detail_as_water_vertex(in: WaterDetailVertexOutput) -> WaterVertexOutput {
    var out: WaterVertexOutput;
    out.clip_position = in.clip_position;
    out.uv = in.uv;
    out.affine = in.affine;
    out.world_pos = in.world_pos;
    out.level = in.level;
    return out;
}

fn uv_to_screen_shift(shift: vec2<f32>, uv_dx: vec2<f32>, uv_dy: vec2<f32>) -> vec2<f32> {
    if (any(shift != vec2<f32>(0.0))) {
        let det = uv_dx.x * uv_dy.y - uv_dy.x * uv_dx.y;
        if (abs(det) > 1.0e-10) {
            return vec2<f32>(
                (shift.x * uv_dy.y - uv_dy.x * shift.y) / det,
                (uv_dx.x * shift.y - shift.x * uv_dx.y) / det,
            );
        }
    }
    return vec2<f32>(0.0);
}

fn water_detail_factor(
    coord0: vec2<f32>,
    coord1: vec2<f32>,
    coord2: vec2<f32>,
    c0_dx: vec2<f32>,
    c0_dy: vec2<f32>,
    c1_dx: vec2<f32>,
    c1_dy: vec2<f32>,
    c2_dx: vec2<f32>,
    c2_dy: vec2<f32>,
    layers: u32,
    weights: vec3<f32>,
    uv_dx: vec2<f32>,
    uv_dy: vec2<f32>,
    shift: vec2<f32>,
) -> vec3<f32> {
    let screen_shift = uv_to_screen_shift(shift, uv_dx, uv_dy);
    var factor = vec3<f32>(1.0);
    if (weights.x > 0.0) {
        let c0 = coord0 + c0_dx * screen_shift.x + c0_dy * screen_shift.y;
        factor += detail_term(c0, c0_dx, c0_dy, layers & 0xffu) * weights.x;
    }
    if (weights.y > 0.0) {
        let c1 = coord1 + c1_dx * screen_shift.x + c1_dy * screen_shift.y;
        factor += detail_term(c1, c1_dx, c1_dy, (layers >> 8u) & 0xffu) * weights.y;
    }
    if (weights.z > 0.0) {
        let c2 = coord2 + c2_dx * screen_shift.x + c2_dy * screen_shift.y;
        factor += detail_term(c2, c2_dx, c2_dy, (layers >> 16u) & 0xffu) * weights.z;
    }
    return factor;
}

fn shore_wetness(in: WaterVertexOutput, depth: f32) -> f32 {
    if (water.wet.y <= 0.0 && water.wet.z <= 0.0) {
        return 0.0;
    }
    let near = min(grid_info(water_grid(in.world_pos)).w / 0.9, 1.0);
    let side = 1.0 - smoothstep(0.0, max(water.wet.w, 1.0e-4), 2.0 * (1.0 - near));
    return (1.0 - smoothstep(0.0, max(water.wet.x, 1.0e-4), -depth)) * in.level.y * side;
}

fn wet_sand_terms(in: WaterVertexOutput, n: vec3<f32>, wet: f32) -> vec4<f32> {
    var fog = 1.0;
    if (scene.fog.a != 0.0 || scene.fog_height.x != 0.0) {
        fog = height_fog_factor(in.clip_position, in.world_pos);
    }
    let wlight = active_water_light();
    let sun_vis = water_sun_visibility(in.world_pos);
    let v = normalize(scene.camera_pos.xyz - in.world_pos);
    let h = normalize(wlight.dir + v);
    let up = select(-n, n, n.y >= 0.0);
    let night_scale = select(
        mix(
            vec3<f32>(1.0),
            scene.ambient_tint.rgb * 1.35,
            clamp(scene.ambient_tint.a, 0.0, 1.0),
        ),
        vec3<f32>(1.0),
        wlight.sun_coupled || water.optics.z > 0.5,
    );
    let spec = wlight.color_srgb * night_scale * wlight.specular * water.wet.z * sun_vis
        * pow(clamp(dot(up, h), 0.0, 1.0), max(water.light_color.w, 1.0)) * wet * fog;
    return vec4<f32>(
        water_filmic(srgb_to_linear(max(spec, vec3<f32>(0.0)))),
        1.0 - water.wet.y * wet * fog,
    );
}

fn wet_sand_on(in: WaterVertexOutput, n: vec3<f32>, lit: vec3<f32>, wet: f32) -> vec3<f32> {
    let terms = wet_sand_terms(in, n, wet);
    return lit * terms.a + terms.rgb;
}

fn blurred_bed(uv: vec2<f32>, radius: f32) -> vec4<f32> {
    let texels = vec2<f32>(textureDimensions(t_diffuse));
    let cells = vec2<f32>(textureDimensions(t_floor)) - vec2<f32>(1.0);
    let size = radius * texels.x / cells.x;
    if (size <= 0.5) {
        return vec4<f32>(0.0);
    }
    let r = vec2<f32>(radius) / cells;
    var sum = textureSampleLevel(t_diffuse, s_diffuse, uv, 0.0).rgb;
    sum += textureSampleLevel(t_diffuse, s_diffuse, uv + vec2<f32>(r.x, 0.4 * r.y), 0.0).rgb;
    sum += textureSampleLevel(t_diffuse, s_diffuse, uv - vec2<f32>(0.4 * r.x, r.y), 0.0).rgb;
    sum += textureSampleLevel(t_diffuse, s_diffuse, uv - vec2<f32>(r.x, 0.4 * r.y), 0.0).rgb;
    sum += textureSampleLevel(t_diffuse, s_diffuse, uv + vec2<f32>(0.4 * r.x, r.y), 0.0).rgb;
    return vec4<f32>(sum * 0.2, smoothstep(0.5, 2.0, size));
}

fn refraction_shift(
    in: WaterVertexOutput,
    ray: vec3<f32>,
    surface_point: vec3<f32>,
    depth: f32,
    footprint: f32,
) -> vec2<f32> {
    if (water.refraction.x < 0.5 || depth <= 0.0) {
        return vec2<f32>(0.0);
    }
    let n = water_normal(surface_point, footprint).xyz;
    var r = refract(ray, n, water.refraction.z);
    if (dot(r, r) < 1.0e-6) {
        r = ray;
    }
    let down = max(-r.y, 0.05);
    var t = depth / down;
    for (var i = 0; i < 2; i++) {
        let p = surface_point + r * t;
        let floor_height = grid_info(water_grid(p)).x;
        t = max(surface_point.y - floor_height, 0.0) / down;
    }
    let hit = surface_point + r * t;
    let dims = vec2<f32>(textureDimensions(t_floor)) - vec2<f32>(1.0);
    var cells = water_grid(hit) - water_grid(in.world_pos);
    cells = clamp(cells, vec2<f32>(-2.0), vec2<f32>(2.0));
    let fade = smoothstep(0.0, max(water.wobble.w, 1.0e-4), depth);
    return cells / dims * water.refraction.y * fade;
}

fn tuned_bed(bed: vec3<f32>, surface_point: vec3<f32>, path: f32, depth: f32) -> vec3<f32> {
    let t = vec3<f32>(1.0) - exp(-water.absorb.rgb * path);
    let floor_share = water.falloff.x * smoothstep(0.0, max(water.wobble.w, 1.0e-4), depth);
    let absorbed = mix(vec3<f32>(floor_share), vec3<f32>(water.falloff.y), t);
    return mix(bed, water_color_at(surface_point), absorbed);
}

fn cell_light_at(surface_point: vec3<f32>) -> vec3<f32> {
    let dims = vec2<f32>(textureDimensions(t_cell_light));
    let uv = water_grid(surface_point) / dims;
    return textureSampleLevel(t_cell_light, s_diffuse, uv, 0.0).rgb * 2.0;
}

fn fft_caustic_slope(
    p_xz: vec2<f32>,
    depth: f32,
    blur_fp: f32,
    k_p: f32,
) -> vec2<f32> {
    var slope = vec2<f32>(0.0);
    let chop = water.fft.z;
    let inv_per_cell = 1.0 / max(water.fetch.z, 1.0e-4);
    for (var c = 1; c < 3; c++) {
        let cascade = water.cascades[c];
        let pw = peak_weight(cascade.z, k_p);
        if (pw > 0.01) {
            let g = blur_fp * cascade.x;
            let ddx = vec2<f32>(g, 0.0);
            let ddy = vec2<f32>(0.0, g);
            let keep = sqrt(tanh(cascade.y * max(depth, 1.0e-4))) * pw;
            var uv = p_xz * cascade.x;
            if (chop > 0.001 && keep > 0.01) {
                let c0 = textureSampleGrad(t_waves, s_waves, uv, c + 3, ddx, ddy);
                uv = (p_xz - c0.xy * (chop * keep * inv_per_cell)) * cascade.x;
            }
            let t = textureSampleGrad(t_waves, s_waves, uv, c, ddx, ddy);
            slope += t.xy * keep;
        }
    }
    return slope;
}

fn fft_caustic_slope_flow(
    p_xz: vec2<f32>,
    flow_vel: vec2<f32>,
    depth: f32,
    blur_fp: f32,
    k_p: f32,
) -> vec2<f32> {
    if (dot(flow_vel, flow_vel) <= 1.0e-6) {
        return fft_caustic_slope(p_xz, depth, blur_fp, k_p);
    }
    let period = 3.2;
    let p0 = fract(water.glint.w / period);
    let p1 = fract(p0 + 0.5);
    let w_phase = abs(2.0 * p0 - 1.0);
    let sa = fft_caustic_slope(p_xz - flow_vel * ((p0 - 0.5) * period), depth, blur_fp, k_p);
    let sb = fft_caustic_slope(p_xz - flow_vel * ((p1 - 0.5) * period), depth, blur_fp, k_p);
    let norm_w = inverseSqrt(max((1.0 - w_phase) * (1.0 - w_phase) + w_phase * w_phase, 0.25));
    return mix(sa, sb, w_phase) * norm_w;
}

fn ripple_caustic_laplacian(cr: vec2<f32>) -> f32 {
    if (water.ripple.x < 0.5) {
        return 0.0;
    }
    let dims = vec2<f32>(textureDimensions(t_ripple));
    let uv = (cr - water.ripple.yz) * water.ripple.w / dims;
    if (any(uv <= vec2<f32>(0.0)) || any(uv >= vec2<f32>(1.0))) {
        return 0.0;
    }
    let e = vec2<f32>(1.0) / dims;
    let h0 = textureSampleLevel(t_ripple, s_clamp_linear, uv, 0.0).r;
    let hpx = textureSampleLevel(t_ripple, s_clamp_linear, uv + vec2<f32>(e.x, 0.0), 0.0).r;
    let hmx = textureSampleLevel(t_ripple, s_clamp_linear, uv - vec2<f32>(e.x, 0.0), 0.0).r;
    let hpy = textureSampleLevel(t_ripple, s_clamp_linear, uv + vec2<f32>(0.0, e.y), 0.0).r;
    let hmy = textureSampleLevel(t_ripple, s_clamp_linear, uv - vec2<f32>(0.0, e.y), 0.0).r;
    let inv_dx = water.ripple.w * water.grid.z;
    return (hpx + hmx + hpy + hmy - 4.0 * h0) * (inv_dx * inv_dx);
}

fn caustic_multiplier(
    bed_pos: vec3<f32>,
    depth: f32,
    path: f32,
    footprint: f32,
    sun_vis: f32,
    wlight: WaterLight,
) -> vec3<f32> {
    let strength = water.optics.x;
    let has_dir = wlight.specular > 0.0 || wlight.sun_coupled;
    if (strength <= 0.0 || depth <= 0.015 || sun_vis <= 0.005 || !has_dir) {
        return vec3<f32>(1.0);
    }
    let day_weight = select(
        clamp(
            1.0 - 0.80 * clamp(scene.ambient_tint.a, 0.0, 1.0)
                * (1.0 - dot(scene.ambient_tint.rgb, vec3<f32>(0.299, 0.587, 0.114))),
            0.0,
            1.0,
        ),
        1.0,
        wlight.sun_coupled || water.optics.z > 0.5,
    );
    let shallow_ramp = smoothstep(0.015, 0.14, depth);
    let aa_fade = 1.0 / (1.0 + 18.0 * footprint * footprint * water.grid.z * water.grid.z);
    let turbidity_factor = water.selective_absorption.w;
    let depth_atten = exp(-path * (0.55 + 0.45 * turbidity_factor));
    let envelope = strength * sun_vis * day_weight * shallow_ramp * aa_fade * depth_atten;
    if (envelope <= 0.002) {
        return vec3<f32>(1.0);
    }

    var l_refr = refract(-wlight.dir, vec3<f32>(0.0, 1.0, 0.0), water.refraction.z);
    if (dot(l_refr, l_refr) < 1.0e-6) {
        l_refr = -wlight.dir;
    }
    let t_sun = depth / max(-l_refr.y, 0.25);
    let p_sun = bed_pos - l_refr * t_sun;
    let cr_sun = water_grid(p_sun);

    var div_r = 0.0;
    var div_g = 0.0;
    var div_b = 0.0;
    if (water.fft.x > 0.5) {
        var fetch_r = 1.0;
        var flow_vel = vec2<f32>(0.0);
        if (water.fetch.x >= 0.5 || water.flow_foam.x > 0.0) {
            let fetch_tex = fetch_sample(cr_sun);
            if (water.fetch.x >= 0.5) {
                fetch_r = fetch_tex.x;
            }
            flow_vel = decode_flow_dir(fetch_tex.zw) * water.flow_foam.x;
        }
        let k_p = fetch_peak_from_r(fetch_r);
        let local = gust_at(p_sun);
        let blur_fp = max(footprint, 0.035 * t_sun);
        let eps = max(blur_fp, 0.045 / max(water.fetch.z, 0.2));
        let s0 = fft_caustic_slope_flow(p_sun.xz, flow_vel, depth, blur_fp, k_p) * local;
        let spx = fft_caustic_slope_flow(p_sun.xz + vec2<f32>(eps, 0.0), flow_vel, depth, blur_fp, k_p) * local;
        let smx = fft_caustic_slope_flow(p_sun.xz - vec2<f32>(eps, 0.0), flow_vel, depth, blur_fp, k_p) * local;
        let spz = fft_caustic_slope_flow(p_sun.xz + vec2<f32>(0.0, eps), flow_vel, depth, blur_fp, k_p) * local;
        let smz = fft_caustic_slope_flow(p_sun.xz - vec2<f32>(0.0, eps), flow_vel, depth, blur_fp, k_p) * local;
        let div_mid = ((spx.x - smx.x) + (spz.y - smz.y)) / (2.0 * eps);
        let div_fwd = ((spx.x - s0.x) + (spz.y - s0.y)) / eps;
        let div_bwd = ((s0.x - smx.x) + (s0.y - smz.y)) / eps;
        div_r = mix(div_mid, div_bwd, 0.32);
        div_g = div_mid;
        div_b = mix(div_mid, div_fwd, 0.32);
    }
    let lap_rip = ripple_caustic_laplacian(cr_sun);
    let div_rgb = vec3<f32>(div_r + lap_rip, div_g + lap_rip, div_b + lap_rip);
    let focus_dist = clamp(t_sun, 0.08, 0.85) * 0.248;
    let u_rgb = clamp(div_rgb * focus_dist, vec3<f32>(-0.62), vec3<f32>(0.95));
    let raw = vec3<f32>(1.0) / max(vec3<f32>(1.0) + u_rgb, vec3<f32>(0.38)) - vec3<f32>(1.0);
    var delta = raw / (vec3<f32>(1.0) + max(raw, vec3<f32>(0.0)) * 0.35);
    if (wlight.sun_coupled) {
        let sun_lin = srgb_to_linear(clamp(wlight.color_srgb, vec3<f32>(0.0), vec3<f32>(1.5)));
        let norm_sun = sun_lin / max(max(sun_lin.r, max(sun_lin.g, sun_lin.b)), 1.0e-3);
        delta = select(delta, delta * mix(vec3<f32>(1.0), norm_sun, 0.45), delta > vec3<f32>(0.0));
    }
    return max(vec3<f32>(1.0) + delta * envelope, vec3<f32>(0.45));
}

fn water_column_full(
    surface_point: vec3<f32>,
    ray: vec3<f32>,
    depth: f32,
    path: f32,
    mu: f32,
    sun_vis: f32,
    wlight: WaterLight,
) -> array<vec3<f32>, 2> {
    let light = cell_light_at(surface_point);
    var tint = vec3<f32>(1.0);
    if (water.backscatter.w > 0.5) {
        let w = srgb_to_linear(water_color_at(surface_point));
        tint = w / max(max(w.r, max(w.g, w.b)), 1.0e-4);
    }
    let b = water.backscatter.rgb + water.particle.x * tint;
    let c_up = max(water.extinction.rgb + b, vec3<f32>(1.0e-5));
    let t_up = exp(-c_up * path);

    let has_dir = wlight.specular > 0.0 || wlight.sun_coupled;
    let l_y = select(0.55, max(wlight.dir.y, 0.22), has_dir);
    let s_sun = depth / l_y;
    let a_sel = water.selective_absorption.rgb;
    let t_sun_down = exp(-a_sel * (0.40 * s_sun));
    let t_sky_down = exp(-a_sel * (0.20 * depth));
    let t_down = mix(t_sky_down, t_sun_down, sun_vis);
    let t_bed = t_up * t_down;

    let k_amb = c_up * (1.0 + 0.65 * mu);
    let t_amb = exp(-k_amb * path);
    var in_scatter = light * 0.58 * (b * 0.5 / k_amb) * (vec3<f32>(1.0) - t_amb);

    if (has_dir && sun_vis > 0.001) {
        var l_down = refract(-wlight.dir, vec3<f32>(0.0, 1.0, 0.0), water.refraction.z);
        if (dot(l_down, l_down) < 1.0e-6) {
            l_down = -wlight.dir;
        }
        let cos_scatter = clamp(dot(l_down, -ray), -1.0, 1.0);
        let g_hg = 0.42;
        let hg_denom = max(1.0 + g_hg * g_hg - 2.0 * g_hg * cos_scatter, 0.08);
        let ph_hg = (1.0 - g_hg * g_hg) / (hg_denom * sqrt(hg_denom));
        let k_sun = c_up + (a_sel * 0.42 + b) * (mu / max(-l_down.y, 0.35));
        let t_sun_col = exp(-k_sun * path);
        let sss_boost = 0.42 + 0.48 * min(water.optics.y, 1.5);
        var sun_col_tint = vec3<f32>(1.0);
        if (wlight.sun_coupled) {
            let sl = srgb_to_linear(clamp(wlight.color_srgb, vec3<f32>(0.0), vec3<f32>(1.5)));
            sun_col_tint = mix(vec3<f32>(1.0), sl, 0.35);
        }
        in_scatter += light * sun_col_tint * (sss_boost * sun_vis * min(ph_hg, 1.65))
            * (b * 0.5 / k_sun) * (vec3<f32>(1.0) - t_sun_col);
    }

    let pl_count = min(scene.light_params.x, 16u);
    if (pl_count > 0u && path > 1.0e-4) {
        var local_pl = vec3<f32>(0.0);
        for (var i = 0u; i < pl_count; i = i + 1u) {
            let pl = scene.lights[i];
            let radius = pl.pos.w;
            if (pl.color.w > 0.0 && radius > 0.0) {
                let delta = pl.pos.xyz - surface_point;
                let d2 = dot(delta, delta);
                if (d2 < radius * radius) {
                    let d = sqrt(d2);
                    let norm_d = 1.0 - d / radius;
                    let atten = pl.color.w * (norm_d * norm_d) / (1.0 + 0.09 * (d2 + 0.25));
                    if (atten > 0.004) {
                        let sh = point_light_shadow_visibility(
                            surface_point,
                            i,
                            vec3<f32>(0.0, 0.05, 0.0),
                        );
                        local_pl += srgb_to_linear(max(pl.color.rgb, vec3<f32>(0.0)))
                            * (atten * sh);
                    }
                }
            }
        }
        if (any(local_pl > vec3<f32>(0.0))) {
            let pl_compressed = local_pl / (vec3<f32>(1.0) + local_pl * 0.35);
            in_scatter += pl_compressed * (b * 0.55 / k_amb) * (vec3<f32>(1.0) - t_up);
        }
    }

    return array<vec3<f32>, 2>(t_bed, in_scatter);
}

fn water_column(surface_point: vec3<f32>, path: f32, mu: f32) -> array<vec3<f32>, 2> {
    let ray = normalize(surface_point - scene.camera_pos.xyz);
    let sun_vis = water_sun_visibility(surface_point);
    let wlight = active_water_light();
    return water_column_full(surface_point, ray, path * mu, path, mu, sun_vis, wlight);
}

fn physical_bed_with_caustics(
    linear_bed: vec3<f32>,
    bed_pos: vec3<f32>,
    surface_point: vec3<f32>,
    depth: f32,
    path: f32,
    mu: f32,
    footprint: f32,
) -> vec3<f32> {
    let ray = normalize(bed_pos - scene.camera_pos.xyz);
    let sun_vis = water_sun_visibility(surface_point);
    let wlight = active_water_light();
    let water_part = water_column_full(surface_point, ray, depth, path, mu, sun_vis, wlight);
    let caustics = caustic_multiplier(bed_pos, depth, path, footprint, sun_vis, wlight);
    return scene_encode_srgb(linear_bed * caustics * water_part[0] + water_part[1]);
}

fn physical_bed_linear(
    linear_bed: vec3<f32>,
    surface_point: vec3<f32>,
    path: f32,
    mu: f32,
) -> vec3<f32> {
    let water_part = water_column(surface_point, path, mu);
    return scene_encode_srgb(linear_bed * water_part[0] + water_part[1]);
}

fn physical_bed(bed: vec3<f32>, surface_point: vec3<f32>, path: f32, mu: f32) -> vec3<f32> {
    return physical_bed_linear(srgb_to_linear(bed), surface_point, path, mu);
}

@fragment
fn fs_bed_media(in: WaterVertexOutput) -> @location(0) vec4<f32> {
    let normal = terrain_surface_normal(dpdx(in.world_pos), dpdy(in.world_pos));
    let uv_dx = dpdx(in.uv);
    let uv_dy = dpdy(in.uv);
    let affine_uv = in.affine.xy / in.affine.z;
    let affine_dx = dpdx(affine_uv);
    let affine_dy = dpdy(affine_uv);
    if (under_water(in)) {
        return vec4<f32>(0.0);
    }
    let texel = landscape_color_grad(
        in.clip_position,
        in.uv,
        uv_dx,
        uv_dy,
        affine_uv,
        affine_dx,
        affine_dy,
    );
    let c = lit_and_fogged_with_normal(texel, in.clip_position, in.world_pos, normal).rgb;
    return scene_out(vec4<f32>(c, 1.0));
}

@fragment
fn fs_bed_media_detail(in: WaterDetailVertexOutput) -> @location(0) vec4<f32> {
    let base = detail_as_water_vertex(in);
    let normal = terrain_surface_normal(dpdx(in.world_pos), dpdy(in.world_pos));
    let uv_dx = dpdx(in.uv);
    let uv_dy = dpdy(in.uv);
    let affine_uv = in.affine.xy / in.affine.z;
    let affine_dx = dpdx(affine_uv);
    let affine_dy = dpdy(affine_uv);
    let c0_dx = dpdx(in.coord0);
    let c0_dy = dpdy(in.coord0);
    let c1_dx = dpdx(in.coord1);
    let c1_dy = dpdy(in.coord1);
    let c2_dx = dpdx(in.coord2);
    let c2_dy = dpdy(in.coord2);
    if (under_water(base)) {
        return vec4<f32>(0.0);
    }
    let texel = landscape_color_grad(
        in.clip_position,
        in.uv,
        uv_dx,
        uv_dy,
        affine_uv,
        affine_dx,
        affine_dy,
    );
    let factor = water_detail_factor(
        in.coord0,
        in.coord1,
        in.coord2,
        c0_dx,
        c0_dy,
        c1_dx,
        c1_dy,
        c2_dx,
        c2_dy,
        in.layers,
        in.weights,
        uv_dx,
        uv_dy,
        vec2<f32>(0.0),
    );
    let c = lit_and_fogged_with_normal(texel * factor, in.clip_position, in.world_pos, normal).rgb;
    return scene_out(vec4<f32>(c, 1.0));
}

@fragment
fn fs_bed_dry(in: WaterVertexOutput) -> @location(0) vec4<f32> {
    if (!under_water(in)) {
        discard;
    }
    return vec4<f32>(0.0);
}

fn water_out(linear: vec3<f32>) -> vec3<f32> {
    if (water.surface.w < 0.5) {
        return linear;
    }
    return scene_encode_srgb(linear);
}

@fragment
fn fs_bed_under(in: WaterVertexOutput) -> @location(0) vec4<f32> {
    let world_dx = dpdx(in.world_pos);
    let world_dy = dpdy(in.world_pos);
    let uv_dx = dpdx(in.uv);
    let uv_dy = dpdy(in.uv);
    let affine_uv = in.affine.xy / in.affine.z;
    let affine_dx = dpdx(affine_uv);
    let affine_dy = dpdy(affine_uv);
    if (!under_water(in)) {
        discard;
    }
    let footprint = max(length(world_dx), length(world_dy));
    let terrain_normal = terrain_surface_normal(world_dx, world_dy);
    let g = bed_geometry(in, footprint);
    let c = bed_color_with_geometry(
        in,
        g,
        footprint,
        terrain_normal,
        uv_dx,
        uv_dy,
        affine_uv,
        affine_dx,
        affine_dy,
    );
    let out_c = over_submerged(in, g, footprint, uv_dx, uv_dy, c);
    return vec4<f32>(water_dithered(out_c, in.clip_position.xy), 1.0);
}

@fragment
fn fs_bed_under_detail(in: WaterDetailVertexOutput) -> @location(0) vec4<f32> {
    let base = detail_as_water_vertex(in);
    let world_dx = dpdx(in.world_pos);
    let world_dy = dpdy(in.world_pos);
    let uv_dx = dpdx(in.uv);
    let uv_dy = dpdy(in.uv);
    let affine_uv = in.affine.xy / in.affine.z;
    let affine_dx = dpdx(affine_uv);
    let affine_dy = dpdy(affine_uv);
    let c0_dx = dpdx(in.coord0);
    let c0_dy = dpdy(in.coord0);
    let c1_dx = dpdx(in.coord1);
    let c1_dy = dpdy(in.coord1);
    let c2_dx = dpdx(in.coord2);
    let c2_dy = dpdy(in.coord2);
    if (!under_water(base)) {
        discard;
    }
    let footprint = max(length(world_dx), length(world_dy));
    let terrain_normal = terrain_surface_normal(world_dx, world_dy);
    let g = bed_geometry(base, footprint);
    let texel = landscape_color_grad(
        in.clip_position,
        in.uv + g.shift,
        uv_dx,
        uv_dy,
        affine_uv + g.shift,
        affine_dx,
        affine_dy,
    );
    let factor = water_detail_factor(
        in.coord0,
        in.coord1,
        in.coord2,
        c0_dx,
        c0_dy,
        c1_dx,
        c1_dy,
        c2_dx,
        c2_dy,
        in.layers,
        in.weights,
        uv_dx,
        uv_dy,
        g.shift,
    );
    let c = bed_shade(base, g, footprint, terrain_normal, texel * factor);
    let out_c = over_submerged(base, g, footprint, uv_dx, uv_dy, c);
    return vec4<f32>(water_dithered(out_c, in.clip_position.xy), 1.0);
}

override WATER_DITHER_LEVELS: f32 = 255.0;

fn water_dither(frag: vec2<f32>) -> f32 {
    let p = floor(frag);
    let n = fract(52.9829189 * fract(dot(p, vec2<f32>(0.06711056, 0.00583715))));
    return (n - 0.5) / WATER_DITHER_LEVELS;
}

fn water_dithered(linear: vec3<f32>, frag: vec2<f32>) -> vec3<f32> {
    let d = vec3<f32>(water_dither(frag));
    if (water.surface.w < 0.5) {
        let code = clamp(scene_encode_srgb(linear) + d, vec3<f32>(0.0), vec3<f32>(1.0));
        return srgb_to_linear(code);
    }
    return water_out(linear) + d;
}

fn over_submerged(
    in: WaterVertexOutput,
    g: BedGeometry,
    footprint: f32,
    uv_dx: vec2<f32>,
    uv_dy: vec2<f32>,
    bed: vec3<f32>,
) -> vec3<f32> {
    if (water.extinction.w < 0.5) {
        return bed;
    }
    let dims = vec2<i32>(textureDimensions(t_submerged));
    let max_px = dims - vec2<i32>(1);
    let px = clamp(vec2<i32>(in.clip_position.xy), vec2<i32>(0), max_px);
    var s = textureLoad(t_submerged, px, 0);
    var hy = vec4<f32>(0.0);
    let cover = coverage_at(water_grid(in.world_pos));
    if (water.refraction.x >= 0.5 && g.depth > 0.0) {
        let bed_px_shift = clamp(
            uv_to_screen_shift(g.shift, uv_dx, uv_dy),
            vec2<f32>(-14.0),
            vec2<f32>(14.0),
        );
        if (s.a > 0.004) {
            hy = textureLoad(t_submerged_height, px, 0);
            let h0 = hy.r / max(hy.g, 1.0e-4);
            let sub0 = max(in.level.x - min_depth() - h0, 0.0) * cover;
            let ratio = clamp(sub0 / max(g.depth, 1.0e-3), 0.0, 1.0);
            let shifted = clamp(
                vec2<i32>(round(vec2<f32>(px) + bed_px_shift * ratio)),
                vec2<i32>(0),
                max_px,
            );
            if (any(shifted != px)) {
                let s_cand = textureLoad(t_submerged, shifted, 0);
                if (s_cand.a > 0.004) {
                    s = s_cand;
                    hy = textureLoad(t_submerged_height, shifted, 0);
                }
            }
        } else if (dot(bed_px_shift, bed_px_shift) > 0.25) {
            let edge_px = clamp(
                vec2<i32>(round(vec2<f32>(px) + bed_px_shift * 0.6)),
                vec2<i32>(0),
                max_px,
            );
            let s_cand = textureLoad(t_submerged, edge_px, 0);
            if (s_cand.a > 0.004) {
                let hy_cand = textureLoad(t_submerged_height, edge_px, 0);
                let h_cand = hy_cand.r / max(hy_cand.g, 1.0e-4);
                let sub_cand = max(in.level.x - min_depth() - h_cand, 0.0) * cover;
                if (sub_cand > 0.015) {
                    s = s_cand;
                    hy = hy_cand;
                }
            }
        }
    }
    if (s.a <= 0.004) {
        return bed;
    }
    if (hy.g <= 0.0) {
        hy = textureLoad(t_submerged_height, px, 0);
    }
    let height = hy.r / max(hy.g, 1.0e-4);
    let ray = normalize(in.world_pos - scene.camera_pos.xyz);
    let mu = max(-ray.y, 0.05);
    let depth = max(in.level.x - min_depth() - height, 0.0) * cover;
    let path = depth / mu;
    let eye = scene.camera_pos.xyz;
    let point = eye + ray * ((height - eye.y) / min(ray.y, -1.0e-4));
    let surface_point = point - ray * path;
    let colour = clamp(s.rgb / s.a, vec3<f32>(0.0), vec3<f32>(1.0));
    let linear_colour = select(colour, srgb_to_linear(colour), water.surface.w >= 0.5);
    var seen = physical_bed_with_caustics(
        linear_colour,
        point,
        surface_point,
        depth,
        path,
        mu,
        footprint,
    );
    if (scene.fog_height.x != 0.0) {
        seen = mix(scene.fog.rgb, seen, height_fog_factor(in.clip_position, surface_point));
    }
    return mix(bed, srgb_to_linear(seen), clamp(s.a, 0.0, 1.0));
}
