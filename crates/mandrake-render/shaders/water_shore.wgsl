fn water_terrain_normal(world_dx: vec3<f32>, world_dy: vec3<f32>) -> vec3<f32> {
    let n_raw = cross(world_dy, world_dx);
    let len = length(n_raw);
    if (len < 1.0e-5) {
        return vec3<f32>(0.0, 1.0, 0.0);
    }
    let n = n_raw / len;
    return select(-n, n, n.y >= 0.0);
}

fn eval_gerstner_swell_unshoaled_y(world_xz: vec2<f32>, fetch_r: f32) -> f32 {
    if (water.swell_wave.x <= 1.0e-4 || water.fft.x < 0.5) {
        return 0.0;
    }
    let per_cell = max(water.fetch.z, 0.2);
    let pos_m = world_xz * per_cell;
    let fetch_m = select(
        120.0,
        max(exp2(fetch_r * FETCH_LOG2_MAX) - 1.0, 0.05),
        water.fetch.x >= 0.5,
    );
    let amp_u = water.swell_wave.x * smoothstep(10.0, 58.0, fetch_m);
    if (amp_u <= 1.0e-4) {
        return 0.0;
    }
    let l0 = max(water.swell_wave.y, 2.0);
    let theta_base = water.swell_wave.w;
    let t = water.glint.w;
    let d0 = vec2<f32>(cos(theta_base), sin(theta_base));
    let k0 = WATER_TAU / l0;
    let phi0 = k0 * dot(d0, pos_m) - fract(t * (sqrt(WATER_G * k0) / WATER_TAU)) * WATER_TAU;
    let d1 = vec2<f32>(cos(theta_base + 0.34), sin(theta_base + 0.34));
    let k1 = WATER_TAU / (l0 * 0.63);
    let phi1 = k1 * dot(d1, pos_m) - fract(t * (sqrt(WATER_G * k1) / WATER_TAU)) * WATER_TAU;
    let d2 = vec2<f32>(cos(theta_base - 0.42), sin(theta_base - 0.42));
    let k2 = WATER_TAU / (l0 * 0.41);
    let phi2 = k2 * dot(d2, pos_m) - fract(t * (sqrt(WATER_G * k2) / WATER_TAU)) * WATER_TAU;
    return amp_u * (0.55 * sin(phi0) + 0.30 * sin(phi1) + 0.22 * sin(phi2));
}

fn swash_from_ripple(turns: f32, waves: f32, ripple_h: f32) -> f32 {
    let amount = water.reflection_extra.z;
    if (amount <= 0.0) {
        return 0.0;
    }
    let wobble_scale = select(1.0, 0.2, water.fft.x > 0.5);
    var h = water.wobble.x * sin(WATER_TAU * fract(turns)) * water.falloff.z * wobble_scale;
    if (water.ripple.x > 0.5) {
        h += ripple_h;
    }
    if (water.fft.x > 0.5) {
        h += waves / max(water.fetch.z, 1.0e-6);
    }
    return h * amount;
}

fn swash_with_waves(cr: vec2<f32>, turns: f32, waves: f32) -> f32 {
    let amount = water.reflection_extra.z;
    if (amount <= 0.0) {
        return 0.0;
    }
    var ripple_h = 0.0;
    if (water.ripple.x > 0.5) {
        let dims = vec2<f32>(textureDimensions(t_ripple));
        let uv = (cr - water.ripple.yz) * water.ripple.w / dims;
        if (all(uv > vec2<f32>(0.0)) && all(uv < vec2<f32>(1.0))) {
            ripple_h = textureSampleLevel(t_ripple, s_clamp_linear, uv, 0.0).r;
        }
    }
    return swash_from_ripple(turns, waves, ripple_h);
}

fn swash_with_fetch(world: vec3<f32>, cr: vec2<f32>, footprint: f32, fetch_r: f32) -> f32 {
    let amount = water.reflection_extra.z;
    if (amount <= 0.0) {
        return 0.0;
    }
    let turns = (water.phase.x + cr.x * water.phase.y + cr.y * water.phase.z) / 65536.0;
    var waves = 0.0;
    if (water.fft.x > 0.5) {
        let k_p = fetch_peak_from_r(fetch_r);
        for (var c = 0; c < 3; c++) {
            let cascade = water.cascades[c];
            let keep = peak_weight(cascade.z, k_p);
            if (keep > 0.02) {
                let g = footprint * cascade.x;
                let t = textureSampleGrad(
                    t_waves,
                    s_waves,
                    world.xz * cascade.x,
                    c,
                    vec2<f32>(g, 0.0),
                    vec2<f32>(0.0, g),
                );
                waves += t.w * keep;
            }
        }
        waves += eval_gerstner_swell_unshoaled_y(world.xz, fetch_r) * gerstner_depth_envelope(0.35);
    }
    return swash_with_waves(cr, turns, waves);
}

fn swash(world: vec3<f32>, footprint: f32) -> f32 {
    let amount = water.reflection_extra.z;
    if (amount <= 0.0) {
        return 0.0;
    }
    let cr = water_grid(world);
    var fetch_r = 1.0;
    if (water.fft.x > 0.5 && water.fetch.x >= 0.5) {
        fetch_r = fetch_sample(cr).x;
    }
    return swash_with_fetch(world, cr, footprint, fetch_r);
}

fn shore_band_fade(still: f32) -> f32 {
    return 1.0 - smoothstep(0.55 * SHORE_BAND, SHORE_BAND, abs(still));
}

fn shore_depth_with_waves(still: f32, turns: f32, waves: f32, ripple_h: f32) -> f32 {
    if (abs(still) > SHORE_BAND) {
        return still;
    }
    return still + swash_from_ripple(turns, waves, ripple_h) * shore_band_fade(still);
}

fn shore_depth_from_still(world: vec3<f32>, still: f32, footprint: f32) -> f32 {
    if (abs(still) > SHORE_BAND) {
        return still;
    }
    return still + swash(world, footprint) * shore_band_fade(still);
}

fn shore_depth(world: vec3<f32>, level: f32, footprint: f32) -> f32 {
    let still = level - min_depth() - smooth_floor(water_grid(world));
    return shore_depth_from_still(world, still, footprint);
}
