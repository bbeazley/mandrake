// `--water enhanced`: the surface's slope (the engine's wobble, the interactive ripples, the
// FFT wind waves under the gusts and the fetch limit). Part of `water.wgsl`'s module
// (`WaterShading::SHADER_SRC`).

@group(3) @binding(13)
var t_sub_band: texture_2d<f32>;

struct WaterSample {
    normal: vec4<f32>,
    cover: f32,
    wave_height: f32,
    turns: f32,
};

struct WaterWaves {
    normal: vec4<f32>,
    wave_height: f32,
    turns: f32,
};

fn water_waves_at(
    world: vec3<f32>,
    cr: vec2<f32>,
    footprint: f32,
    fetch_r: f32,
) -> WaterWaves {
    let turns = (water.phase.x + cr.x * water.phase.y + cr.y * water.phase.z) / 65536.0;
    let info = grid_info(cr);
    let depth = max(info.y - info.x, 0.0);
    let ripple = ripple_slope(cr);
    var dh_dcol = 0.0;
    var dh_drow = 0.0;
    var wind = vec3<f32>(0.0);
    var wave_height = 0.0;
    if (water.fft.x > 0.5) {
        let k_p = fetch_peak_from_r(fetch_r);
        let fft = fft_slope(world, depth, footprint, k_p, fetch_r);
        let local = gust_at(world);
        wind = vec3<f32>(fft.xy * local, fft.z * local * local);
        wave_height = fft.w;
    } else {
        let wave = cos(WATER_TAU * fract(turns));
        let mip_fade = 1.0 / (1.0 + 2.5 * footprint * water.grid.z);
        let k = water.wobble.x * wave * WATER_TAU / 65536.0 * water.wobble.y
            * wave_scale(depth) * water.falloff.z * mip_fade;
        dh_dcol = k * water.phase.y;
        dh_drow = k * water.phase.z;
    }
    let dh_dx = -(dh_dcol + ripple.x) * water.grid.z + wind.x;
    let dh_dz = (dh_drow + ripple.y) * water.grid.z + wind.y;
    return WaterWaves(
        vec4<f32>(normalize(vec3<f32>(-dh_dx, 1.0, -dh_dz)), wind.z),
        wave_height,
        turns,
    );
}

fn water_sample(world: vec3<f32>, cr: vec2<f32>, footprint: f32) -> WaterSample {
    let fetch_tex = fetch_sample(cr);
    let waves = water_waves_at(world, cr, footprint, fetch_tex.x);
    return WaterSample(
        waves.normal,
        coverage_from_g(fetch_tex.y),
        waves.wave_height,
        waves.turns,
    );
}

fn water_normal(world: vec3<f32>, footprint: f32) -> vec4<f32> {
    let cr = water_grid(world);
    var fetch_r = 1.0;
    if (water.fft.x > 0.5 && water.fetch.x >= 0.5) {
        fetch_r = fetch_sample(cr).x;
    }
    return water_waves_at(world, cr, footprint, fetch_r).normal;
}

fn fft_slope(
    world: vec3<f32>,
    depth: f32,
    footprint: f32,
    k_p: f32,
    fetch_r: f32,
) -> vec4<f32> {
    var slope = vec2<f32>(0.0);
    var lost = 0.0;
    var waves = 0.0;
    let chop = water.fft.z;
    let inv_per_cell = 1.0 / max(water.fetch.z, 1.0e-4);
    for (var c = 0; c < 3; c++) {
        let cascade = water.cascades[c];
        let pw = peak_weight(cascade.z, k_p);
        let shoal = sqrt(tanh(cascade.y * max(depth, 1.0e-4)));
        let keep = shoal * pw;
        let g = footprint * cascade.x;
        let ddx = vec2<f32>(g, 0.0);
        let ddy = vec2<f32>(0.0, g);
        var uv = world.xz * cascade.x;
        var jac = 1.0;
        if (chop > 0.001 && keep > 0.01) {
            let c0 = textureSampleGrad(t_waves, s_waves, uv, c + 3, ddx, ddy);
            let warp = c0.xy * (chop * keep * inv_per_cell);
            uv = (world.xz - warp) * cascade.x;
            let c1 = textureSampleGrad(t_waves, s_waves, uv, c + 3, ddx, ddy);
            jac = mix(1.0, c1.z, clamp(keep, 0.0, 1.0));
        }
        let t = textureSampleGrad(t_waves, s_waves, uv, c, ddx, ddy);
        let pinch = 1.0 / clamp(jac, 0.38, 1.45);
        slope += t.xy * (keep * pinch);
        lost += max(t.z - dot(t.xy, t.xy), 0.0) * keep * keep;
        waves += select(0.0, t.w * keep, pw > 0.02);
    }
    lost += sub_band_variance_at(fetch_r);
    return vec4<f32>(slope, lost, waves);
}

fn gust_at(world: vec3<f32>) -> f32 {
    if (water.gust.x <= 0.0) {
        return 1.0;
    }
    let p = world.xz * water.gust.y + water.gust.zw;
    let n = 0.65 * fog_value_noise(p) + 0.35 * fog_value_noise(p * 2.13 + vec2<f32>(17.0, 5.0));
    return max(1.0 + water.gust.x * (2.0 * n - 1.0), 0.0);
}

fn fetch_sample(cr: vec2<f32>) -> vec2<f32> {
    let dims = vec2<f32>(textureDimensions(t_fetch));
    return textureSampleLevel(t_fetch, s_clamp_linear, (cr + vec2<f32>(0.5)) / dims, 0.0).rg;
}

fn fetch_peak_from_r(r: f32) -> f32 {
    let developed = water.spectrum.x;
    if (water.fetch.x < 0.5 || water.fft.x < 0.5) {
        return developed;
    }
    let fetch = max(exp2(r * FETCH_LOG2_MAX) - 1.0, 0.05);
    let w_p = 22.0 * pow(WATER_G * WATER_G / (max(water.fetch.y, 0.1) * fetch), 1.0 / 3.0);
    return max(w_p * w_p / WATER_G, developed);
}

fn fetch_peak(cr: vec2<f32>) -> f32 {
    if (water.fetch.x < 0.5 || water.fft.x < 0.5) {
        return water.spectrum.x;
    }
    return fetch_peak_from_r(fetch_sample(cr).x);
}

fn peak_weight(k: f32, k_p: f32) -> f32 {
    let g = water.spectrum.x;
    if (k_p <= g) {
        return 1.0;
    }
    return exp(-0.5 * (k_p * k_p - g * g) / max(k * k, 1.0e-6));
}

fn sub_band_variance_at(fetch_r: f32) -> f32 {
    if (water.fetch.x < 0.5) {
        return water.fft.y;
    }
    let u = (clamp(fetch_r, 0.0, 1.0) * 255.0 + 0.5) / 256.0;
    return textureSampleLevel(t_sub_band, s_clamp_linear, vec2<f32>(u, 0.5), 0.0).r;
}

fn coverage_from_g(g: f32) -> f32 {
    return smoothstep(1.0, 2.5, g * 16.0 - 8.0);
}

fn coverage_at(cr: vec2<f32>) -> f32 {
    return coverage_from_g(fetch_sample(cr).y);
}

// The world size of a pixel at a point (render units); take it before any `discard`.
fn water_footprint(world: vec3<f32>) -> f32 {
    return max(length(dpdx(world)), length(dpdy(world)));
}

// `ripples`: the wave field's slope at grid point `cr` (render units per cell, along the column
// and the row), central differences of the bilinear field one texel each way.
fn ripple_slope(cr: vec2<f32>) -> vec2<f32> {
    if (water.ripple.x < 0.5) {
        return vec2<f32>(0.0);
    }
    let dims = vec2<f32>(textureDimensions(t_ripple));
    let uv = (cr - water.ripple.yz) * water.ripple.w / dims;
    let e = vec2<f32>(1.0) / dims;
    let hx = textureSampleLevel(t_ripple, s_clamp_linear, uv + vec2<f32>(e.x, 0.0), 0.0).r
        - textureSampleLevel(t_ripple, s_clamp_linear, uv - vec2<f32>(e.x, 0.0), 0.0).r;
    let hy = textureSampleLevel(t_ripple, s_clamp_linear, uv + vec2<f32>(0.0, e.y), 0.0).r
        - textureSampleLevel(t_ripple, s_clamp_linear, uv - vec2<f32>(0.0, e.y), 0.0).r;
    return vec2<f32>(hx, hy) * 0.5 * water.ripple.w;
}
