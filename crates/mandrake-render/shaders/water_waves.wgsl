@group(3) @binding(13)
var t_sub_band: texture_2d<f32>;

struct RippleSample {
    slope: vec2<f32>,
    state: vec4<f32>,
};

struct WaterSample {
    normal: vec4<f32>,
    cover: f32,
    wave_height: f32,
    turns: f32,
    fetch_r: f32,
    flow_dir: vec2<f32>,
    fold_foam: f32,
    ripple: vec4<f32>,
    swell_unshoaled_y: f32,
    has_swell_unshoaled: bool,
};

struct WaterWaves {
    normal: vec4<f32>,
    wave_height: f32,
    turns: f32,
    fold_foam: f32,
    ripple: vec4<f32>,
    swell_unshoaled_y: f32,
    has_swell_unshoaled: bool,
};

fn water_waves_at(
    world: vec3<f32>,
    cr: vec2<f32>,
    depth: f32,
    footprint: f32,
    fetch_r: f32,
    flow_dir: vec2<f32>,
) -> WaterWaves {
    let turns = (water.phase.x + cr.x * water.phase.y + cr.y * water.phase.z) / 65536.0;
    let ripple = sample_ripple(cr);
    var dh_dcol = 0.0;
    var dh_drow = 0.0;
    var wind = vec3<f32>(0.0);
    var swell_slope = vec2<f32>(0.0);
    var wave_height = 0.0;
    var fold_foam = 0.0;
    var swell_unshoaled_y = 0.0;
    var has_swell_unshoaled = true;
    if (water.fft.x > 0.5) {
        let k_p = fetch_peak_from_r(fetch_r);
        let fft = fft_slope(world, depth, footprint, k_p, fetch_r, flow_dir);
        let local = gust_at(world);
        let swell = eval_gerstner_swell(world.xz, depth, fetch_r);
        wind = vec3<f32>(fft.normal_xy * local, fft.lost * local * local);
        swell_slope = swell.slope_xz;
        wave_height = fft.waves + swell.disp_m.y;
        fold_foam = fft.fold;
        swell_unshoaled_y = swell.unshoaled_dy_m;
        has_swell_unshoaled = swell.has_unshoaled;
    } else {
        let wave = cos(WATER_TAU * fract(turns));
        let mip_fade = 1.0 / (1.0 + 2.5 * footprint * water.grid.z);
        let k = water.wobble.x * wave * WATER_TAU / 65536.0 * water.wobble.y
            * wave_scale(depth) * water.falloff.z * mip_fade;
        dh_dcol = k * water.phase.y;
        dh_drow = k * water.phase.z;
    }
    let dh_dx = -(dh_dcol + ripple.slope.x) * water.grid.z + wind.x + swell_slope.x;
    let dh_dz = (dh_drow + ripple.slope.y) * water.grid.z + wind.y + swell_slope.y;
    return WaterWaves(
        vec4<f32>(normalize(vec3<f32>(-dh_dx, 1.0, -dh_dz)), wind.z),
        wave_height,
        turns,
        fold_foam,
        ripple.state,
        swell_unshoaled_y,
        has_swell_unshoaled,
    );
}

fn water_sample_with_depth(
    world: vec3<f32>,
    cr: vec2<f32>,
    depth: f32,
    footprint: f32,
) -> WaterSample {
    let fetch_tex = fetch_sample(cr);
    let flow_dir = decode_flow_dir(fetch_tex.zw);
    let waves = water_waves_at(world, cr, depth, footprint, fetch_tex.x, flow_dir);
    return WaterSample(
        waves.normal,
        coverage_from_g(fetch_tex.y),
        waves.wave_height,
        waves.turns,
        fetch_tex.x,
        flow_dir,
        waves.fold_foam,
        waves.ripple,
        waves.swell_unshoaled_y,
        waves.has_swell_unshoaled,
    );
}

struct FftSlopeOut {
    normal_xy: vec2<f32>,
    lost: f32,
    waves: f32,
    fold: f32,
};

fn fft_slope(
    world: vec3<f32>,
    depth: f32,
    footprint: f32,
    k_p: f32,
    fetch_r: f32,
    flow_dir: vec2<f32>,
) -> FftSlopeOut {
    var slope = vec2<f32>(0.0);
    var lost = 0.0;
    var waves = 0.0;
    var fold = 0.0;
    let chop = water.fft.z;
    let inv_per_cell = 1.0 / max(water.fetch.z, 1.0e-4);
    let flow_vel = flow_dir * water.flow_foam.x;
    let has_flow = dot(flow_vel, flow_vel) > 1.0e-6;
    for (var c = 0; c < 3; c++) {
        let cascade = water.cascades[c];
        let pw = peak_weight(cascade.z, k_p);
        let shoal = sqrt(tanh(cascade.y * max(depth, 1.0e-4)));
        let keep = shoal * pw;
        if (keep > 0.002) {
            let g = footprint * cascade.x;
            let ddx = vec2<f32>(g, 0.0);
            let ddy = vec2<f32>(0.0, g);
            var base_xz = world.xz;
            var jac = 1.0;
            if (c < 2 && chop > 0.001 && keep > 0.01) {
                let c0 = textureSampleGrad(t_waves, s_waves, base_xz * cascade.x, c + 3, ddx, ddy);
                let warp = c0.xy * (chop * keep * inv_per_cell);
                base_xz = world.xz - warp;
                jac = mix(1.0, c0.z, clamp(keep, 0.0, 1.0));
                fold += max(0.0, 0.85 - jac) * select(0.55, 1.0, c == 0);
            }
            var t: vec4<f32>;
            if (c == 2 && has_flow && keep > 0.01) {
                let period = 2.8;
                let p0 = fract(water.glint.w / period);
                let p1 = fract(p0 + 0.5);
                let w_phase = abs(2.0 * p0 - 1.0);
                let uv_a = (base_xz - flow_vel * ((p0 - 0.5) * period)) * cascade.x;
                let uv_b = (base_xz - flow_vel * ((p1 - 0.5) * period)) * cascade.x;
                let ta = textureSampleGrad(t_waves, s_waves, uv_a, c, ddx, ddy);
                let tb = textureSampleGrad(t_waves, s_waves, uv_b, c, ddx, ddy);
                let norm_w = inverseSqrt(max((1.0 - w_phase) * (1.0 - w_phase) + w_phase * w_phase, 0.25));
                t = vec4<f32>(mix(ta.xy, tb.xy, w_phase) * norm_w, mix(ta.zw, tb.zw, w_phase));
            } else {
                t = textureSampleGrad(t_waves, s_waves, base_xz * cascade.x, c, ddx, ddy);
            }
            let pinch = 1.0 / clamp(jac, 0.38, 1.45);
            slope += t.xy * (keep * pinch);
            lost += max(t.z - dot(t.xy, t.xy), 0.0) * keep * keep;
            waves += select(0.0, t.w * keep, pw > 0.02);
        }
    }
    lost += sub_band_variance_at(fetch_r);
    return FftSlopeOut(slope, lost, waves, fold);
}

fn sub_band_variance_at(fetch_r: f32) -> f32 {
    if (water.fetch.x < 0.5) {
        return water.fft.y;
    }
    let u = (clamp(fetch_r, 0.0, 1.0) * 255.0 + 0.5) / 256.0;
    return textureSampleLevel(t_sub_band, s_clamp_linear, vec2<f32>(u, 0.5), 0.0).r;
}

fn sample_ripple(cr: vec2<f32>) -> RippleSample {
    if (water.ripple.x < 0.5) {
        return RippleSample(vec2<f32>(0.0), vec4<f32>(0.0));
    }
    let dims = vec2<f32>(textureDimensions(t_ripple));
    let uv = (cr - water.ripple.yz) * water.ripple.w / dims;
    if (any(uv <= vec2<f32>(0.0)) || any(uv >= vec2<f32>(1.0))) {
        return RippleSample(vec2<f32>(0.0), vec4<f32>(0.0));
    }
    let center = textureSampleLevel(t_ripple, s_clamp_linear, uv, 0.0);
    let e = vec2<f32>(1.0) / dims;
    let hx = textureSampleLevel(t_ripple, s_clamp_linear, uv + vec2<f32>(e.x, 0.0), 0.0).r
        - textureSampleLevel(t_ripple, s_clamp_linear, uv - vec2<f32>(e.x, 0.0), 0.0).r;
    let hy = textureSampleLevel(t_ripple, s_clamp_linear, uv + vec2<f32>(0.0, e.y), 0.0).r
        - textureSampleLevel(t_ripple, s_clamp_linear, uv - vec2<f32>(0.0, e.y), 0.0).r;
    return RippleSample(vec2<f32>(hx, hy) * (0.5 * water.ripple.w), center);
}
