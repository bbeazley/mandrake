fn surface_missing(in: WaterVertexOutput) -> bool {
    return in.level.y < 0.999;
}

fn surface_depth(in: WaterVertexOutput) -> f32 {
    return max(in.level.x - min_depth() - smooth_floor(water_grid(in.world_pos)), 0.0);
}

fn smooth_floor(cr_in: vec2<f32>) -> f32 {
    let dims = vec2<f32>(textureDimensions(t_smooth_floor));
    let uv = (clamp(cr_in * 4.0, vec2<f32>(0.0), dims - vec2<f32>(1.0)) + vec2<f32>(0.5)) / dims;
    return textureSampleLevel(t_smooth_floor, s_clamp_linear, uv, 0.0).x;
}

fn swash_with_waves(cr: vec2<f32>, turns: f32, waves: f32) -> f32 {
    let amount = water.reflection_extra.z;
    if (amount <= 0.0) {
        return 0.0;
    }
    let wobble_scale = select(1.0, 0.2, water.fft.x > 0.5);
    var h = water.wobble.x * sin(WATER_TAU * fract(turns)) * water.falloff.z * wobble_scale;
    if (water.ripple.x > 0.5) {
        let dims = vec2<f32>(textureDimensions(t_ripple));
        let uv = (cr - water.ripple.yz) * water.ripple.w / dims;
        h += textureSampleLevel(t_ripple, s_clamp_linear, uv, 0.0).r;
    }
    if (water.fft.x > 0.5) {
        h += waves / max(water.fetch.z, 1.0e-6);
    }
    return h * amount;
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

fn shore_depth_with_waves(cr: vec2<f32>, still: f32, turns: f32, waves: f32) -> f32 {
    if (abs(still) > SHORE_BAND) {
        return still;
    }
    return still + swash_with_waves(cr, turns, waves);
}

fn shore_depth_from_still(world: vec3<f32>, still: f32, footprint: f32) -> f32 {
    if (abs(still) > SHORE_BAND) {
        return still;
    }
    return still + swash(world, footprint);
}

fn shore_depth(world: vec3<f32>, level: f32, footprint: f32) -> f32 {
    let still = level - min_depth() - smooth_floor(water_grid(world));
    return shore_depth_from_still(world, still, footprint);
}

const SHORE_BAND: f32 = 0.15;

fn min_depth() -> f32 {
    return water.reflection_extra.w;
}

fn shore_ramp(in: WaterVertexOutput, width: f32) -> f32 {
    return smoothstep(0.0, max(width, 1.0e-4), surface_depth(in));
}

fn reflection_keep(in: WaterVertexOutput, n: vec3<f32>, v: vec3<f32>) -> f32 {
    let grazing = pow(1.0 - clamp(dot(n, v), 0.0, 1.0), water.surface.z);
    return mix(water.surface.y, 1.0, grazing) * shore_ramp(in, water.wobble.z);
}

@fragment
fn fs_reflection_keep(in: WaterVertexOutput) -> @location(0) vec4<f32> {
    let footprint = water_footprint(in.world_pos);
    if (surface_missing(in)) {
        discard;
    }
    let cr = water_grid(in.world_pos);
    let sample = water_sample(in.world_pos, cr, footprint);
    let v = normalize(scene.camera_pos.xyz - in.world_pos);
    return vec4<f32>(reflection_keep(in, sample.normal.xyz, v) * sample.cover);
}

@fragment
fn fs_surface_under(in: WaterVertexOutput) -> @location(0) vec4<f32> {
    let body = lit_and_fogged(water_color_at(in.world_pos), in.clip_position, in.world_pos).rgb;
    let footprint = water_footprint(in.world_pos);
    if (surface_missing(in)) {
        discard;
    }
    let cr = water_grid(in.world_pos);
    let sample = water_sample(in.world_pos, cr, footprint);
    let v = normalize(scene.camera_pos.xyz - in.world_pos);
    let shore = smoothstep(0.0, max(water.wobble.w, 1.0e-4), surface_depth(in));
    let alpha = select(water.surface.x, 0.0, water.extinction.w > 0.5) * shore * sample.cover;
    let sheen = surface_sheen(in, sample.normal, v, shore, footprint) * sample.cover;
    return vec4<f32>(water_out(body) * alpha + water_out(sheen), alpha);
}

fn ggx_water_roughness(normal_variance: f32) -> f32 {
    let shininess = max(water.light_color.w, 1.0);
    return clamp(
        sqrt(1.0 / (shininess + 2.0) + 0.65 * max(normal_variance, 0.0)),
        0.025,
        0.65,
    );
}

fn ggx_water_brdf_cos(
    n: vec3<f32>,
    v: vec3<f32>,
    l: vec3<f32>,
    alpha: f32,
    normal_variance: f32,
) -> vec2<f32> {
    let n_dot_l_raw = dot(n, l);
    if (n_dot_l_raw <= 0.0) {
        return vec2<f32>(0.0);
    }
    let n_dot_v = max(dot(n, v), 1.0e-4);
    let n_dot_l = max(n_dot_l_raw, 1.0e-4);
    let h = normalize(l + v);
    let n_dot_h = clamp(dot(n, h), 0.0, 1.0);
    let v_dot_h = clamp(dot(v, h), 0.0, 1.0);
    let a2 = alpha * alpha;
    let denom = n_dot_h * n_dot_h * (a2 - 1.0) + 1.0;
    let d_ggx = a2 / (3.14159265 * max(denom * denom, 1.0e-7));
    let gv = n_dot_l * sqrt(a2 + (1.0 - a2) * n_dot_v * n_dot_v);
    let gl = n_dot_v * sqrt(a2 + (1.0 - a2) * n_dot_l * n_dot_l);
    let v_smith = 0.5 / max(gv + gl, 1.0e-5);
    let f_spec = 0.02 + 0.98 * pow(1.0 - v_dot_h, 5.0);
    let nh2 = max(n_dot_h * n_dot_h, 1.0e-5);
    let tan2_theta_h = (1.0 - nh2) / nh2;
    let sigma2 = clamp(
        1.0 / max(water.light_color.w, 16.0) + 0.85 * max(normal_variance, 0.0),
        0.006,
        0.065,
    );
    let lobe_cox_munk = exp(-tan2_theta_h / max(2.0 * sigma2, 0.012));
    return vec2<f32>(d_ggx * v_smith * f_spec * n_dot_l, lobe_cox_munk);
}

fn surface_point_lights_ggx(
    world_pos: vec3<f32>,
    n: vec3<f32>,
    v: vec3<f32>,
    alpha: f32,
) -> vec3<f32> {
    let spec_gain = clamp(water.optics.w * 4.0, 0.0, 3.0);
    let count = min(scene.light_params.x, 16u);
    if (count == 0u || spec_gain <= 0.0) {
        return vec3<f32>(0.0);
    }
    let alpha_p = clamp(sqrt(alpha * alpha + 0.004), 0.04, 0.88);
    var sum = vec3<f32>(0.0);
    for (var i = 0u; i < count; i = i + 1u) {
        let pl = scene.lights[i];
        let radius = pl.pos.w;
        if (pl.color.w > 0.0 && radius > 0.0) {
            let delta = pl.pos.xyz - world_pos;
            let d2 = dot(delta, delta);
            if (d2 < radius * radius && d2 > 1.0e-6) {
                let d = sqrt(d2);
                let norm_d = 1.0 - d / radius;
                let atten = pl.color.w * (norm_d * norm_d) / (1.0 + 0.08 * (d2 + 0.25));
                if (atten > 0.002) {
                    let l_eff = normalize(vec3<f32>(delta.x, max(delta.y, 0.18 * d + 0.08), delta.z));
                    let brdf = ggx_water_brdf_cos(n, v, l_eff, alpha_p, 0.0).x;
                    if (brdf > 0.0) {
                        let sh = point_light_shadow_visibility(
                            world_pos,
                            i,
                            vec3<f32>(0.0, 0.04, 0.0),
                        );
                        if (sh > 0.001) {
                            let pl_lin = srgb_to_linear(max(pl.color.rgb, vec3<f32>(0.0)));
                            sum += pl_lin * (atten * sh * brdf * 1.65 * spec_gain);
                        }
                    }
                }
            }
        }
    }
    return sum;
}

fn wave_crest_sss(
    world_pos: vec3<f32>,
    n: vec3<f32>,
    v: vec3<f32>,
    wave_height: f32,
    shore: f32,
    sun_vis: f32,
    wlight: WaterLight,
    fog: f32,
) -> vec3<f32> {
    let sss_strength = water.optics.y;
    let has_dir = wlight.specular > 0.0 || wlight.sun_coupled;
    if (sss_strength <= 0.0 || water.extinction.w < 0.5 || wave_height <= 0.0 || !has_dir || sun_vis <= 0.001) {
        return vec3<f32>(0.0);
    }
    let crest = smoothstep(0.0, 0.045, wave_height);
    if (crest <= 0.0) {
        return vec3<f32>(0.0);
    }
    let back_cos = clamp(dot(v, -wlight.dir) + 0.35, 0.0, 1.0);
    let grazing = pow(1.0 - clamp(dot(n, v), 0.0, 1.0), 1.5);
    let slope_thin = clamp((1.0 - clamp(n.y, 0.0, 1.0)) * 4.0, 0.0, 1.0);
    let phase = (0.25 + 0.75 * back_cos * back_cos) * (0.35 + 0.65 * max(grazing, slope_thin));

    let crest_path = 0.55 / max(water.fetch.z, 0.2);
    var sss_hue = exp(-water.selective_absorption.rgb * crest_path);
    if (water.backscatter.w > 0.5) {
        let wc = srgb_to_linear(water_color_at(world_pos));
        let wc_norm = wc / max(max(wc.r, max(wc.g, wc.b)), 1.0e-4);
        sss_hue *= mix(vec3<f32>(1.0), wc_norm, 0.55);
    }
    let night_scale = select(
        mix(
            vec3<f32>(1.0),
            scene.ambient_tint.rgb,
            clamp(scene.ambient_tint.a, 0.0, 1.0),
        ),
        vec3<f32>(1.0),
        wlight.sun_coupled || water.optics.z > 0.5,
    );
    let sun_lin = srgb_to_linear(max(wlight.color_srgb * night_scale, vec3<f32>(0.0)));
    return sss_hue * sun_lin * (0.095 * sss_strength * crest * phase * sun_vis * shore * fog);
}

fn surface_sheen_with_fog(
    in: WaterVertexOutput,
    normal: vec4<f32>,
    v: vec3<f32>,
    shore: f32,
    footprint: f32,
    fog: f32,
    wlight: WaterLight,
    sun_vis: f32,
) -> vec3<f32> {
    let n = normal.xyz;
    let alpha = ggx_water_roughness(normal.w);
    var spec_lin = vec3<f32>(0.0);
    if (wlight.specular > 0.0 && sun_vis > 0.001) {
        let ggx = ggx_water_brdf_cos(n, v, wlight.dir, alpha, normal.w);
        if (ggx.x > 0.0) {
            let night_scale = select(
                mix(
                    vec3<f32>(1.0),
                    scene.ambient_tint.rgb * 1.35,
                    clamp(scene.ambient_tint.a, 0.0, 1.0),
                ),
                vec3<f32>(1.0),
                wlight.sun_coupled || water.optics.z > 0.5,
            );
            let sun_lin = srgb_to_linear(max(wlight.color_srgb * night_scale, vec3<f32>(0.0)));
            let sparkles = 1.35 * water.glint.x
                * glint_points(in.world_pos, footprint, ggx.y)
                * smoothstep(0.025, 0.14, ggx.x);
            spec_lin += sun_lin * (wlight.specular * 5.2 * ggx.x + wlight.specular * 4.2 * sparkles) * sun_vis;
        }
    }
    spec_lin += surface_point_lights_ggx(in.world_pos, n, v, alpha);
    return water_filmic(spec_lin * (shore * fog));
}

fn surface_sheen(
    in: WaterVertexOutput,
    normal: vec4<f32>,
    v: vec3<f32>,
    shore: f32,
    footprint: f32,
) -> vec3<f32> {
    var fog = 1.0;
    if (scene.fog.a != 0.0 || scene.fog_height.x != 0.0) {
        fog = height_fog_factor(in.clip_position, in.world_pos);
    }
    let wlight = active_water_light();
    let sun_vis = water_sun_visibility(in.world_pos);
    return surface_sheen_with_fog(in, normal, v, shore, footprint, fog, wlight, sun_vis);
}

fn sky_reflection_dir(r: vec3<f32>, wlight: WaterLight, fog: f32) -> vec3<f32> {
    let ry = clamp(select(abs(r.y) * 0.12, r.y, r.y >= 0.0), 0.0, 1.0);
    let up = pow(ry, 0.55);
    let horizon_band = exp(-ry * 7.0);
    let ambient = mix(vec3<f32>(1.0), scene.ambient_tint.rgb, clamp(scene.ambient_tint.a, 0.0, 1.0));
    let has_sun = wlight.specular > 0.0 || wlight.sun_coupled;
    let sun_elev = clamp(wlight.dir.y, 0.0, 1.0);
    let warm_low_sun = select(0.0, pow(1.0 - sun_elev, 2.2), has_sun);
    let sun_tint = clamp(wlight.color_srgb, vec3<f32>(0.0), vec3<f32>(1.6));

    let zenith = vec3<f32>(0.17, 0.30, 0.50);
    let mid_sky = vec3<f32>(0.42, 0.56, 0.73);
    let horizon_warmth = select(0.32, 0.56, wlight.sun_coupled) + 0.18 * warm_low_sun;
    let horizon = vec3<f32>(0.72, 0.79, 0.85) * mix(vec3<f32>(1.0), sun_tint, clamp(horizon_warmth, 0.0, 0.85));

    var sky_srgb = mix(mid_sky, zenith, up);
    sky_srgb = mix(sky_srgb, horizon, horizon_band);

    if (has_sun) {
        let r_xz = vec2<f32>(r.x, r.z);
        let l_xz = vec2<f32>(wlight.dir.x, wlight.dir.z);
        let az_denom = length(r_xz) * length(l_xz);
        let az_cos = select(0.0, max(dot(r_xz, l_xz) / max(az_denom, 1.0e-4), 0.0), az_denom > 1.0e-4);
        let mie_horizon = pow(az_cos, 3.0) * exp(-ry * 4.5) * (0.16 + 0.22 * warm_low_sun);
        let cos_sun = max(dot(r, wlight.dir), 0.0);
        let mie_aureole = pow(cos_sun, 8.0) * (1.0 - 0.45 * up) * 0.24;
        sky_srgb += sun_tint * vec3<f32>(1.06, 0.94, 0.80) * (mie_horizon + mie_aureole);
    }

    sky_srgb *= ambient;
    if (scene.fog.a != 0.0 || scene.fog_height.x != 0.0) {
        sky_srgb = mix(scene.fog.rgb, sky_srgb, fog);
    }
    return srgb_to_linear(max(sky_srgb, vec3<f32>(0.0)));
}

fn microfacet_fresnel_and_sky(
    normal: vec4<f32>,
    v: vec3<f32>,
    wlight: WaterLight,
    fog: f32,
) -> vec4<f32> {
    let n = normal.xyz;
    let sigma = sqrt(clamp(normal.w, 0.0, 0.35));
    let v_perp = v - n * dot(n, v);
    let v_perp_len = length(v_perp);
    let fallback_axis = select(vec3<f32>(0.0, 0.0, 1.0), vec3<f32>(1.0, 0.0, 0.0), abs(n.z) > 0.9);
    let fb_raw = cross(n, fallback_axis);
    let fallback_t = fb_raw / max(length(fb_raw), 1.0e-5);
    let t_cam = select(fallback_t, v_perp / max(v_perp_len, 1.0e-5), v_perp_len > 1.0e-4);

    let m_plus = normalize(n + t_cam * sigma);
    let m_minus_raw = n - t_cam * sigma;
    let m_minus = normalize(vec3<f32>(m_minus_raw.x, max(m_minus_raw.y, 0.05), m_minus_raw.z));

    let cos_plus = clamp(dot(m_plus, v), 0.0, 1.0);
    let cos_minus = clamp(dot(m_minus, v), 0.0, 1.0);
    let w_plus = max(cos_plus, 0.02);
    let w_minus = max(cos_minus, 0.02);
    let w_sum = w_plus + w_minus;

    let f_plus = 0.02 + 0.98 * pow(1.0 - cos_plus, 5.0);
    let f_minus = 0.02 + 0.98 * pow(1.0 - cos_minus, 5.0);
    let fresnel = (w_plus * f_plus + w_minus * f_minus) / w_sum;

    let r_plus = reflect(-v, m_plus);
    let r_minus = reflect(-v, m_minus);
    let sky_plus = sky_reflection_dir(r_plus, wlight, fog);
    let sky_minus = sky_reflection_dir(r_minus, wlight, fog);
    let wf_plus = w_plus * f_plus;
    let wf_minus = w_minus * f_minus;
    let sky_lin = (wf_plus * sky_plus + wf_minus * sky_minus) / max(wf_plus + wf_minus, 1.0e-5);
    return vec4<f32>(sky_lin, fresnel);
}

fn shore_swash_lip(depth: f32, wave_height: f32, wlight: WaterLight, fog: f32) -> vec3<f32> {
    let swash_amount = water.reflection_extra.z;
    if (swash_amount <= 0.0 || depth <= 0.002 || depth >= 0.045) {
        return vec3<f32>(0.0);
    }
    let band = smoothstep(0.002, 0.012, depth) * (1.0 - smoothstep(0.018, 0.045, depth));
    let wave_crest = smoothstep(-0.005, 0.025, wave_height);
    let strength = band * (0.25 + 0.75 * wave_crest) * clamp(swash_amount, 0.0, 1.5) * 0.14;
    let ambient = mix(vec3<f32>(1.0), scene.ambient_tint.rgb, clamp(scene.ambient_tint.a, 0.0, 1.0));
    let lip_srgb = vec3<f32>(0.88, 0.90, 0.87)
        * mix(vec3<f32>(1.0), clamp(wlight.color_srgb, vec3<f32>(0.0), vec3<f32>(1.5)), 0.35)
        * ambient
        * strength
        * fog;
    return srgb_to_linear(clamp(lip_srgb, vec3<f32>(0.0), vec3<f32>(1.0)));
}

fn bubble_hash2(p: vec2<f32>) -> vec2<f32> {
    var q = fract(vec3<f32>(p.x, p.y, p.x) * vec3<f32>(0.1031, 0.1030, 0.0973));
    q += dot(q, q.yzx + vec3<f32>(33.33));
    return fract((q.xx + q.yz) * q.zy);
}

fn bubble_voronoi_web(p: vec2<f32>) -> f32 {
    let ip = floor(p);
    let fp = p - ip;
    var d1 = 8.0;
    var d2 = 8.0;
    for (var dy = -1; dy <= 1; dy++) {
        for (var dx = -1; dx <= 1; dx++) {
            let g = vec2<f32>(f32(dx), f32(dy));
            let o = 0.14 + 0.72 * bubble_hash2(ip + g);
            let r = g + o - fp;
            let d = dot(r, r);
            if (d < d1) {
                d2 = d1;
                d1 = d;
            } else if (d < d2) {
                d2 = d;
            }
        }
    }
    let r1 = sqrt(max(d1, 0.0));
    let edge = sqrt(max(d2, 0.0)) - r1;
    let hole_rim = smoothstep(0.18, 0.50, r1);
    let plateau_web = 1.0 - smoothstep(0.0, 0.25, edge);
    return clamp(max(hole_rim * 0.84, plateau_web * 0.96), 0.0, 1.0);
}

fn bubble_octaves_at(pos_m: vec2<f32>, vis1: f32, vis2: f32) -> f32 {
    if (vis1 < 0.07) {
        return 0.54;
    }
    let warp = vec2<f32>(
        fog_value_noise(pos_m * 1.35 + vec2<f32>(3.1, 7.4)) - 0.5,
        fog_value_noise(pos_m * 1.35 + vec2<f32>(9.2, 1.8)) - 0.5,
    ) * 0.11;
    let wp = pos_m + warp;
    let oct1 = bubble_voronoi_web(wp * (1.0 / 0.24));
    var oct2 = 0.64;
    if (vis2 > 0.12) {
        oct2 = mix(
            0.64,
            bubble_voronoi_web(wp * (1.0 / 0.105) + vec2<f32>(11.3, 7.9)),
            vis2,
        );
    }
    let raft = fog_value_noise(pos_m * 0.85 + vec2<f32>(2.7, 6.1));
    let webbed = oct1 * (0.60 + 0.40 * oct2) * (0.72 + 0.34 * raft);
    return mix(0.54, clamp(webbed, 0.0, 1.0), vis1);
}

fn eval_bubble_structure(pos_m: vec2<f32>, flow_m_s: vec2<f32>, fp_m: f32) -> vec2<f32> {
    let vis1 = 1.0 / (1.0 + 1.55 * fp_m / 0.24);
    let vis2 = 1.0 / (1.0 + 1.95 * fp_m / 0.105);
    if (vis1 < 0.07) {
        return vec2<f32>(0.54, vis1);
    }
    if (dot(flow_m_s, flow_m_s) <= 1.0e-5) {
        return vec2<f32>(bubble_octaves_at(pos_m, vis1, vis2), vis1);
    }
    let period = 3.4;
    let p0 = fract(water.glint.w / period);
    let p1 = fract(p0 + 0.5);
    let w_phase = abs(2.0 * p0 - 1.0);
    let sa = bubble_octaves_at(pos_m - flow_m_s * ((p0 - 0.5) * period), vis1, vis2);
    let sb = bubble_octaves_at(pos_m - flow_m_s * ((p1 - 0.5) * period), vis1, vis2);
    return vec2<f32>(mix(sa, sb, w_phase), vis1);
}

fn shoaling_breaker_profile(phase_rad: f32) -> f32 {
    let u = fract(phase_rad / WATER_TAU);
    let front = smoothstep(0.0, 0.11, u);
    let apron = exp(-4.8 * max(u - 0.11, 0.0));
    let tail_cut = 1.0 - smoothstep(0.72, 0.97, u);
    return front * apron * tail_cut;
}

fn water_foam_alpha(
    world_pos: vec3<f32>,
    cr: vec2<f32>,
    depth: f32,
    footprint: f32,
    sample: WaterSample,
) -> f32 {
    let foam_strength = water.flow_foam.z;
    if (foam_strength <= 0.0 || depth <= 0.0) {
        return 0.0;
    }
    let per_cell = max(water.fetch.z, 0.2);
    let depth_m = depth * per_cell;
    let fp_m = footprint * per_cell;
    let pos_m = world_pos.xz * per_cell;
    let clock = water.glint.w;
    let local_fetch_m = select(
        75.0,
        max(exp2(sample.fetch_r * FETCH_LOG2_MAX) - 1.0, 0.05),
        water.fetch.x >= 0.5 && water.fft.x > 0.5,
    );
    let flow_m_s = sample.flow_dir * water.flow_foam.y;
    let flow_speed = length(flow_m_s);

    var e_surf = 0.0;
    var e_collar = 0.0;
    var soft_meniscus = 0.0;
    if (depth_m < 0.56) {
        let df_dc = smooth_floor(cr + vec2<f32>(0.25, 0.0)) - smooth_floor(cr - vec2<f32>(0.25, 0.0));
        let df_dr = smooth_floor(cr + vec2<f32>(0.0, 0.25)) - smooth_floor(cr - vec2<f32>(0.0, 0.25));
        let grad_cr = vec2<f32>(df_dc, df_dr);
        let grad_len = length(grad_cr);
        let bed_slope = grad_len * (2.0 * water.grid.z);

        var surf_fetch_m = local_fetch_m;
        if (water.fetch.x >= 0.5 && water.fft.x > 0.5 && grad_len > 1.0e-5) {
            let offshore_dir = -grad_cr / grad_len;
            let p8 = cr + offshore_dir * 8.0;
            let p16 = cr + offshore_dir * 16.0;
            let p26 = cr + offshore_dir * 26.0;
            let i8 = grid_info(p8);
            let i16 = grid_info(p16);
            let i26 = grid_info(p26);
            let md = min_depth();
            let d8 = select(0.0, (i8.y - md - smooth_floor(p8)) * per_cell, i8.z > 0.5);
            let d16 = select(0.0, (i16.y - md - smooth_floor(p16)) * per_cell, i16.z > 0.5);
            let d26 = select(0.0, (i26.y - md - smooth_floor(p26)) * per_cell, i26.z > 0.5);
            let f8 = max(exp2(fetch_sample(p8).x * FETCH_LOG2_MAX) - 1.0, 0.0)
                * smoothstep(0.08, 0.45, d8);
            let f16 = max(exp2(fetch_sample(p16).x * FETCH_LOG2_MAX) - 1.0, 0.0)
                * smoothstep(0.14, 0.70, d16);
            let f26 = max(exp2(fetch_sample(p26).x * FETCH_LOG2_MAX) - 1.0, 0.0)
                * smoothstep(0.20, 0.95, d26);
            surf_fetch_m = max(sample.fetch_r * 6.0, 0.24 * f8 + 0.40 * f16 + 0.36 * f26);
        }

        let open_exposure = smoothstep(8.5, 25.0, surf_fetch_m);
        let beach_slope_gate = smoothstep(0.024, 0.085, bed_slope)
            * (1.0 - smoothstep(0.32, 0.62, bed_slope));
        let surf_gain = mix(0.08, 1.0, open_exposure) * beach_slope_gate;
        let max_d = mix(0.09, 0.48, open_exposure);
        if (depth_m < max_d && surf_gain > 0.02) {
            let along_warp = 1.9 * (fog_value_noise(pos_m * 0.12 + vec2<f32>(clock * 0.03, -clock * 0.02)) - 0.5)
                + 0.85 * (fog_value_noise(pos_m * 0.31 - vec2<f32>(clock * 0.04, 0.0)) - 0.5);
            let surf_phase = pow(max(depth_m, 0.0), 0.56) * 24.5
                + clock * 1.40
                + sample.wave_height * per_cell * 4.5
                + along_warp;
            let breaker = shoaling_breaker_profile(surf_phase);
            let arc_mask = smoothstep(
                0.30,
                0.78,
                0.58 * fog_value_noise(pos_m * 0.095 + vec2<f32>(4.1, 8.7))
                    + 0.42 * fog_value_noise(pos_m * 0.24 - vec2<f32>(clock * 0.035, clock * 0.02)),
            );
            let surf_env = smoothstep(0.004, 0.026, depth_m)
                * (1.0 - smoothstep(0.42 * max_d, max_d, depth_m));
            let swash_amt = clamp(water.reflection_extra.z, 0.0, 1.5);
            let rim_arc = smoothstep(
                0.34,
                0.76,
                fog_value_noise(pos_m * 0.19 + vec2<f32>(clock * 0.05, 1.7)),
            );
            let rim = smoothstep(0.002, 0.014, depth_m)
                * (1.0 - smoothstep(0.020, 0.058, depth_m))
                * (0.20 + 0.80 * breaker)
                * (0.25 + 0.75 * rim_arc)
                * swash_amt
                * mix(0.22, 0.85, open_exposure);
            e_surf = surf_env * breaker * (0.18 + 0.82 * arc_mask) * surf_gain * 0.88
                + rim * beach_slope_gate * 0.42;
        }

        let steep = smoothstep(0.36, 0.86, bed_slope);
        if (steep > 0.01 && depth_m < 0.28) {
            let pulse = 0.55 + 0.45 * sin(clock * 1.7 + pos_m.x * 0.95 + pos_m.y * 0.85);
            let wave_hit = clamp(
                0.38 + 3.0 * abs(sample.wave_height) * per_cell + 0.80 * flow_speed + 0.25 * pulse,
                0.32,
                1.15,
            );
            let rock_arc = 0.45 + 0.55 * fog_value_noise(pos_m * 0.55 + vec2<f32>(clock * 0.07, -clock * 0.05));
            soft_meniscus = smoothstep(0.002, 0.013, depth_m)
                * (1.0 - smoothstep(0.022, 0.080, depth_m))
                * steep
                * wave_hit
                * rock_arc
                * 0.22;
            let collar_apron = smoothstep(0.006, 0.030, depth_m)
                * (1.0 - smoothstep(0.065, 0.22, depth_m));
            e_collar = collar_apron * steep * wave_hit * rock_arc * 0.58;
        }
    }
    if (flow_speed > 0.02 && sample.cover > 0.04 && sample.cover < 0.96) {
        let pier_edge = smoothstep(0.04, 0.45, sample.cover) * (1.0 - smoothstep(0.55, 0.96, sample.cover));
        e_collar = max(e_collar, pier_edge * clamp(flow_speed * 2.0, 0.0, 0.85) * 0.52);
    }

    var e_whitecap = 0.0;
    if (water.fft.x > 0.5 && sample.fold_foam > 0.005 && depth_m > 0.20) {
        let fetch_gate = smoothstep(30.0, 100.0, local_fetch_m);
        if (fetch_gate > 0.001) {
            let wind_eff = water.fetch.y * gust_at(world_pos);
            let wind_gate = smoothstep(3.0, 7.2, wind_eff);
            let crest_gate = smoothstep(0.008, 0.045, sample.wave_height * per_cell)
                * smoothstep(0.20, 0.58, depth_m);
            e_whitecap = clamp(sample.fold_foam * 3.4, 0.0, 1.15) * fetch_gate * wind_gate * crest_gate;
        }
    }

    var e_wake = 0.0;
    if (water.ripple.x > 0.5) {
        let r_dims = vec2<f32>(textureDimensions(t_ripple));
        let r_uv = (cr - water.ripple.yz) * water.ripple.w / r_dims;
        if (all(r_uv > vec2<f32>(0.0)) && all(r_uv < vec2<f32>(1.0))) {
            let rip = textureSampleLevel(t_ripple, s_clamp_linear, r_uv, 0.0);
            let v_crest = clamp(abs(rip.r) * per_cell * 8.5, 0.0, 0.42)
                * smoothstep(0.010, 0.14, rip.b);
            e_wake = clamp(rip.b * 1.05 + rip.a * 1.15 + v_crest, 0.0, 1.35);
        }
    }

    let energy = max(max(e_surf, e_collar), max(e_whitecap, e_wake))
        + 0.26 * min(e_surf + e_collar, 0.45)
        + 0.30 * min(e_wake, 0.45);
    let scaled_e = energy * foam_strength;
    let meniscus_a = clamp(soft_meniscus * min(foam_strength, 1.5), 0.0, 0.26);
    if (scaled_e <= 0.05 && meniscus_a <= 0.004) {
        return 0.0;
    }

    var web_a = 0.0;
    if (scaled_e > 0.05) {
        let bub = eval_bubble_structure(pos_m, flow_m_s, fp_m);
        let e_clamped = clamp(scaled_e, 0.0, 1.25);
        let veil_a = 0.28 * smoothstep(0.10, 0.82, e_clamped) * (0.68 + 0.32 * bub.x);
        let thresh = 1.0 - clamp(e_clamped * 0.84, 0.0, 0.90);
        let aa_w = mix(0.36, 0.22, bub.y);
        let lace_a = 0.48
            * smoothstep(thresh - aa_w, thresh + aa_w, bub.x)
            * smoothstep(0.08, 0.32, e_clamped);
        web_a = veil_a + lace_a;
    }
    return min(max(web_a, meniscus_a), 0.76) * smoothstep(0.0, 0.007, depth_m);
}

fn shade_water_foam(
    world_pos: vec3<f32>,
    n: vec3<f32>,
    foam_alpha: f32,
    wlight: WaterLight,
    sun_vis: f32,
    fog: f32,
) -> vec3<f32> {
    let wc_srgb = clamp(water_color_at(world_pos) * 2.3 + vec3<f32>(0.54), vec3<f32>(0.56), vec3<f32>(0.96));
    let thin_tint = mix(vec3<f32>(0.88, 0.92, 0.94), wc_srgb, 0.34);
    let albedo_lin = srgb_to_linear(
        mix(thin_tint, vec3<f32>(0.91, 0.93, 0.94), clamp(foam_alpha * 1.15, 0.0, 1.0)),
    );

    let cell_lin = clamp(cell_light_at(world_pos), vec3<f32>(0.16), vec3<f32>(1.15));
    let amb_srgb = mix(
        vec3<f32>(1.0),
        scene.ambient_tint.rgb,
        clamp(scene.ambient_tint.a, 0.0, 1.0),
    );
    let amb_lin = srgb_to_linear(max(amb_srgb, vec3<f32>(0.0)));

    var irradiance: vec3<f32>;
    if (sun_shadow.shadow_params.x > 0.0) {
        let sky_amb = cell_lin * amb_lin * vec3<f32>(0.46, 0.54, 0.66);
        let sun_ndotl = clamp(0.30 + 0.70 * max(dot(n, wlight.dir), 0.0), 0.0, 1.0);
        let sun_lin = srgb_to_linear(clamp(wlight.color_srgb, vec3<f32>(0.0), vec3<f32>(1.6)));
        irradiance = sky_amb + cell_lin * sun_lin * (0.62 * sun_ndotl * sun_vis);
    } else {
        let relief = 0.88 + 0.16 * clamp(dot(n, wlight.dir), 0.0, 1.0);
        irradiance = cell_lin * amb_lin * (0.88 * relief);
    }

    let pl_count = min(scene.light_params.x, 16u);
    for (var i = 0u; i < pl_count; i = i + 1u) {
        let pl = scene.lights[i];
        let radius = pl.pos.w;
        if (pl.color.w > 0.0 && radius > 0.0) {
            let delta = pl.pos.xyz - world_pos;
            let d2 = dot(delta, delta);
            if (d2 < radius * radius && d2 > 1.0e-6) {
                let d = sqrt(d2);
                let norm_d = 1.0 - d / radius;
                let atten = pl.color.w * (norm_d * norm_d) / (1.0 + 0.08 * (d2 + 0.25));
                if (atten > 0.003) {
                    let sh = point_light_shadow_visibility(
                        world_pos,
                        i,
                        vec3<f32>(0.0, 0.04, 0.0),
                    );
                    if (sh > 0.001) {
                        let wrap = 0.45 + 0.55 * max(dot(n, delta / d), 0.0);
                        let pl_lin = srgb_to_linear(max(pl.color.rgb, vec3<f32>(0.0)));
                        irradiance += pl_lin * (atten * sh * wrap * 0.85);
                    }
                }
            }
        }
    }

    var foam_lin = water_filmic(albedo_lin * irradiance);
    if (scene.fog.a != 0.0 || scene.fog_height.x != 0.0) {
        let fog_lin = srgb_to_linear(max(scene.fog.rgb, vec3<f32>(0.0)));
        foam_lin = mix(fog_lin, foam_lin, fog);
    }
    return water_out(foam_lin);
}

const GLINT_CELL: f32 = 0.4;

fn glint_points(world: vec3<f32>, footprint: f32, lobe: f32) -> f32 {
    if (water.glint.x <= 0.0 || lobe <= 0.003) {
        return 0.0;
    }
    let per_facet = max(footprint / max(water.glint.y, 1.0e-5), 1.0);
    let glinting = per_facet * per_facet * lobe;
    let fringe = 1.0 - smoothstep(0.3, 1.5, glinting);
    if (fringe <= 0.0) {
        return 0.0;
    }
    let cell = GLINT_CELL / max(water.fetch.z, 1.0e-6);
    let wanted = water.reflection_extra.x * footprint;
    let radius = min(wanted, 0.3 * cell);
    let base = floor(world.xz / cell);
    let life = water.glint.w / max(water.glint.z, 0.05) + fog_hash(base);
    let cycle = floor(life) % 997.0;
    let age = fract(life);
    let h1 = fog_hash(base + vec2<f32>(cycle * 7.13, cycle * 3.71));
    let h2 = fog_hash(base.yx + vec2<f32>(cycle * 1.97 + 5.3, cycle * 4.41 + 1.1));
    let h3 = fog_hash(base + vec2<f32>(cycle * 2.71 + 9.2, cycle * 0.37 + 3.3));
    let inner = max(1.0 - 2.0 * radius / cell, 0.0);
    let point = (base + vec2<f32>(0.5) + (vec2<f32>(h1, h2) - vec2<f32>(0.5)) * inner) * cell;
    let d = distance(world.xz, point) / max(radius, 1.0e-6);
    let disc = pow(clamp(1.0 - d * d, 0.0, 1.0), 2.0);
    let cell_px = cell / max(footprint, 1.0e-6);
    let chance = 1.0 - exp(-0.003 * glinting * cell_px * cell_px);
    let on = 1.0 - smoothstep(chance - 0.05, chance + 0.05, h3);
    let fade = sin(3.14159265 * age);
    let coverage = min(radius / max(wanted, 1.0e-6), 1.0);
    return disc * on * fade * fade * fringe * coverage * coverage;
}

fn screen_uv(world: vec3<f32>) -> vec2<f32> {
    let clip = scene.view_proj * vec4<f32>(world, 1.0);
    let ndc = clip.xy / max(clip.w, 1.0e-6);
    return vec2<f32>(ndc.x * 0.5 + 0.5, 0.5 - ndc.y * 0.5);
}

fn reflected(in: WaterVertexOutput, normal: vec4<f32>) -> vec4<f32> {
    let dims = vec2<f32>(textureDimensions(t_reflections));
    let here = in.clip_position.xy / dims;
    let shift = vec3<f32>(normal.x, 0.0, normal.z) / max(normal.y, 0.2) * water.reflection.z;
    let moved = in.world_pos + shift;
    let info = grid_info(water_grid(moved));
    let over_water = info.z > 0.999 && info.y > info.x;
    let uv = select(here, here + screen_uv(moved) - screen_uv(in.world_pos), over_water);
    let radius = water.reflection.w * sqrt(max(normal.w, 0.0));
    let r = vec2<f32>(radius * dims.y / dims.x, radius);
    var sum = textureSampleLevel(t_reflections, s_diffuse, uv, 0.0);
    if (radius * dims.y > 0.75) {
        sum += textureSampleLevel(t_reflections, s_diffuse, uv + vec2<f32>(r.x, 0.3 * r.y), 0.0);
        sum += textureSampleLevel(t_reflections, s_diffuse, uv - vec2<f32>(0.3 * r.x, r.y), 0.0);
        sum += textureSampleLevel(t_reflections, s_diffuse, uv - vec2<f32>(r.x, 0.3 * r.y), 0.0);
        sum += textureSampleLevel(t_reflections, s_diffuse, uv + vec2<f32>(0.3 * r.x, r.y), 0.0);
        sum *= 0.2;
    }
    return sum;
}

fn ssr_sample_valid(uv: vec2<f32>, half_dims: vec2<i32>) -> vec4<f32> {
    let dims_f = vec2<f32>(half_dims);
    let last = max(half_dims - vec2<i32>(1), vec2<i32>(0));
    let tc = uv * dims_f - vec2<f32>(0.5);
    let base = vec2<i32>(floor(tc));
    let f = tc - floor(tc);

    let p00 = clamp(base, vec2<i32>(0), last);
    let p10 = clamp(base + vec2<i32>(1, 0), vec2<i32>(0), last);
    let p01 = clamp(base + vec2<i32>(0, 1), vec2<i32>(0), last);
    let p11 = clamp(base + vec2<i32>(1, 1), vec2<i32>(0), last);

    let s00 = textureLoad(t_ssr_half, p00, 0);
    let s10 = textureLoad(t_ssr_half, p10, 0);
    let s01 = textureLoad(t_ssr_half, p01, 0);
    let s11 = textureLoad(t_ssr_half, p11, 0);

    let w00 = select(0.0, (1.0 - f.x) * (1.0 - f.y), s00.a > 0.0);
    let w10 = select(0.0, f.x * (1.0 - f.y), s10.a > 0.0);
    let w01 = select(0.0, (1.0 - f.x) * f.y, s01.a > 0.0);
    let w11 = select(0.0, f.x * f.y, s11.a > 0.0);
    let w_sum = w00 + w10 + w01 + w11;
    if (w_sum <= 1.0e-4) {
        return vec4<f32>(0.0);
    }
    let rgb = (s00.rgb * w00 + s10.rgb * w10 + s01.rgb * w01 + s11.rgb * w11) / w_sum;
    return vec4<f32>(rgb, clamp(w_sum, 0.0, 1.0));
}

fn trace_ssr(
    world_pos: vec3<f32>,
    r: vec3<f32>,
    normal_var: f32,
    frag_xy: vec2<f32>,
) -> vec4<f32> {
    let half_dims = vec2<i32>(textureDimensions(t_ssr_half));
    if (half_dims.x <= 1 && half_dims.y <= 1) {
        return vec4<f32>(0.0);
    }
    let cell = 1.0 / max(water.grid.z, 1.0e-4);
    let max_dist = 42.0 * cell;
    let clip0 = scene.view_proj * vec4<f32>(world_pos, 1.0);
    if (clip0.w <= 0.1) {
        return vec4<f32>(0.0);
    }
    var clip1 = scene.view_proj * vec4<f32>(world_pos + r * max_dist, 1.0);
    if (clip1.w < 0.2) {
        let tc = clamp((clip0.w - 0.2) / max(clip0.w - clip1.w, 1.0e-4), 0.0, 1.0);
        clip1 = mix(clip0, clip1, tc);
    }
    let ndc0 = clip0.xyz / clip0.w;
    let ndc1 = clip1.xyz / max(clip1.w, 1.0e-4);
    let uv0 = vec2<f32>(ndc0.x * 0.5 + 0.5, 0.5 - ndc0.y * 0.5);
    let uv1_raw = vec2<f32>(ndc1.x * 0.5 + 0.5, 0.5 - ndc1.y * 0.5);
    let duv = uv1_raw - uv0;

    var t_box = 1.0;
    if (duv.x > 1.0e-5) {
        t_box = min(t_box, (0.998 - uv0.x) / duv.x);
    } else if (duv.x < -1.0e-5) {
        t_box = min(t_box, (0.002 - uv0.x) / duv.x);
    }
    if (duv.y > 1.0e-5) {
        t_box = min(t_box, (0.998 - uv0.y) / duv.y);
    } else if (duv.y < -1.0e-5) {
        t_box = min(t_box, (0.002 - uv0.y) / duv.y);
    }
    t_box = clamp(t_box, 0.0, 1.0);

    let uv_end = uv0 + duv * t_box;
    let z_end = mix(ndc0.z, ndc1.z, t_box);
    let inv_z0 = max(1.0 - ndc0.z, 1.0e-6);
    let inv_z_end = max(1.0 - z_end, 1.0e-6);
    let dims_f = vec2<f32>(half_dims);
    let len_px = length((uv_end - uv0) * dims_f);
    if (len_px < 1.25) {
        return vec4<f32>(0.0);
    }

    let s_min = min(1.25 / len_px, 0.08);
    let p_frag = floor(frag_xy);
    let jitter = fract(52.9829189 * fract(dot(p_frag, vec2<f32>(0.06711056, 0.00583715))));
    let last = half_dims - vec2<i32>(1);
    let max_thick_base = 14.0 * cell;

    var hit = false;
    var s_prev = s_min;
    var s_hit = 1.0;
    for (var i = 0; i < 14; i++) {
        if (!hit) {
            let u_step = (f32(i) + 0.2 + 0.8 * jitter) / 14.0;
            let s = mix(s_min, 1.0, pow(u_step, 1.5));
            let uv = mix(uv0, uv_end, s);
            let ray_inv_z = mix(inv_z0, inv_z_end, s);
            let hpx = clamp(vec2<i32>(floor(uv * dims_f)), vec2<i32>(0), last);
            let scene_inv_z = textureLoad(t_ssr_half, hpx, 0).a;
            if (scene_inv_z > 0.0 && ray_inv_z <= scene_inv_z * 0.9985) {
                let z_scene = 0.5 / max(scene_inv_z, 1.0e-5);
                let z_ray = 0.5 / max(ray_inv_z, 1.0e-5);
                if (z_ray - z_scene <= max(max_thick_base, 0.45 * z_scene)) {
                    hit = true;
                    s_hit = s;
                } else {
                    s_prev = s;
                }
            } else {
                s_prev = s;
            }
        }
    }
    if (!hit) {
        return vec4<f32>(0.0);
    }

    var lo = s_prev;
    var hi = s_hit;
    for (var b = 0; b < 3; b++) {
        let mid = 0.5 * (lo + hi);
        let uv_m = mix(uv0, uv_end, mid);
        let inv_zm = mix(inv_z0, inv_z_end, mid);
        let hpx_m = clamp(vec2<i32>(floor(uv_m * dims_f)), vec2<i32>(0), last);
        let sz_m = textureLoad(t_ssr_half, hpx_m, 0).a;
        if (sz_m > 0.0) {
            let zs = 0.5 / max(sz_m, 1.0e-5);
            let zr = 0.5 / max(inv_zm, 1.0e-5);
            if (inv_zm <= sz_m * 0.999 && zr - zs <= max(max_thick_base, 0.48 * zs)) {
                hi = mid;
            } else {
                lo = mid;
            }
        } else {
            lo = mid;
        }
    }
    let s_final = hi;
    let uv_hit = mix(uv0, uv_end, s_final);

    var sample = ssr_sample_valid(uv_hit, half_dims);
    if (sample.a <= 0.001) {
        return vec4<f32>(0.0);
    }
    let blur_r = water.reflection.w * sqrt(max(normal_var, 0.0));
    if (blur_r * dims_f.y > 0.75) {
        let dir_2d = uv_end - uv0;
        let dir_len = length(dir_2d);
        let perp = select(
            vec2<f32>(1.0, 0.0),
            vec2<f32>(-dir_2d.y, dir_2d.x) / max(dir_len, 1.0e-5),
            dir_len > 1.0e-4,
        );
        let off = vec2<f32>(perp.x * blur_r * dims_f.y / max(dims_f.x, 1.0), perp.y * blur_r);
        let s_l = ssr_sample_valid(
            clamp(uv_hit + off, vec2<f32>(0.001), vec2<f32>(0.999)),
            half_dims,
        );
        let s_r = ssr_sample_valid(
            clamp(uv_hit - off, vec2<f32>(0.001), vec2<f32>(0.999)),
            half_dims,
        );
        let w_tot = sample.a + 0.65 * (s_l.a + s_r.a);
        sample = vec4<f32>(
            (sample.rgb * sample.a + 0.65 * (s_l.rgb * s_l.a + s_r.rgb * s_r.a))
                / max(w_tot, 1.0e-5),
            sample.a,
        );
    }
    let edge_x = smoothstep(0.0, 0.05, uv_hit.x) * smoothstep(1.0, 0.95, uv_hit.x);
    let edge_y = smoothstep(0.0, 0.07, uv_hit.y) * smoothstep(1.0, 0.95, uv_hit.y);
    let ray_fade = 1.0 - smoothstep(0.88, 1.0, s_final);
    return vec4<f32>(sample.rgb, sample.a * edge_x * edge_y * ray_fade);
}

fn trace_heightfield_reflection(
    world_pos: vec3<f32>,
    r: vec3<f32>,
    frag_xy: vec2<f32>,
) -> vec4<f32> {
    if (r.y > 0.88) {
        return vec4<f32>(0.0);
    }
    let cell = 1.0 / max(water.grid.z, 1.0e-4);
    let map_cells = vec2<f32>(textureDimensions(t_floor)) - vec2<f32>(1.0);
    if (map_cells.x <= 1.0 || map_cells.y <= 1.0) {
        return vec4<f32>(0.0);
    }
    let p_frag = floor(frag_xy);
    let jitter = fract(52.9829189 * fract(dot(p_frag + vec2<f32>(17.0, 31.0), vec2<f32>(0.06711056, 0.00583715))));
    let t_min = 0.75 * cell;
    let t_max = 42.0 * cell;
    var prev_t = t_min;
    var hit = false;
    var hi_t = t_max;
    for (var step = 0; step < 8; step++) {
        if (!hit) {
            let u_step = (f32(step) + 0.2 + 0.8 * jitter) / 8.0;
            let t = mix(t_min, t_max, pow(u_step, 1.45));
            let p = world_pos + r * t;
            let cr = water_grid(p);
            if (all(cr >= vec2<f32>(0.5)) && all(cr <= map_cells - vec2<f32>(0.5))) {
                let info = grid_info(cr);
                let ground_y = info.x;
                let level_y = select(-1.0e5, info.y, info.z > 0.5);
                if (p.y <= ground_y && ground_y > level_y + 0.015) {
                    hi_t = t;
                    hit = true;
                } else {
                    prev_t = t;
                }
            }
        }
    }
    if (!hit) {
        return vec4<f32>(0.0);
    }
    var lo_t = prev_t;
    for (var b = 0; b < 3; b++) {
        let mid_t = 0.5 * (lo_t + hi_t);
        let p_m = world_pos + r * mid_t;
        let cr_m = clamp(water_grid(p_m), vec2<f32>(0.5), map_cells - vec2<f32>(0.5));
        let info_m = grid_info(cr_m);
        let level_m = select(-1.0e5, info_m.y, info_m.z > 0.5);
        if (p_m.y <= info_m.x && info_m.x > level_m + 0.01) {
            hi_t = mid_t;
        } else {
            lo_t = mid_t;
        }
    }
    let p_lo = world_pos + r * lo_t;
    let p_hi = world_pos + r * hi_t;
    let c_lo = max(p_lo.y - grid_info(clamp(water_grid(p_lo), vec2<f32>(0.5), map_cells - vec2<f32>(0.5))).x, 0.0);
    let c_hi = p_hi.y - grid_info(clamp(water_grid(p_hi), vec2<f32>(0.5), map_cells - vec2<f32>(0.5))).x;
    let hit_t = mix(lo_t, hi_t, clamp(c_lo / max(c_lo - c_hi, 1.0e-4), 0.0, 1.0));
    let p_hit = world_pos + r * hit_t;
    let cr_hit = clamp(water_grid(p_hit), vec2<f32>(0.5), map_cells - vec2<f32>(0.5));
    let info_hit = grid_info(cr_hit);
    let level_hit = select(-1.0e5, info_hit.y, info_hit.z > 0.5);
    if (info_hit.x <= level_hit + 0.01) {
        return vec4<f32>(0.0);
    }
    let uv_hit = cr_hit / map_cells;
    var terr_srgb = textureSampleLevel(t_diffuse, s_diffuse, uv_hit, 0.0).rgb;
    let amb_blend = clamp(scene.ambient_tint.a, 0.0, 1.0);
    if (amb_blend > 0.0) {
        terr_srgb *= mix(vec3<f32>(1.0), scene.ambient_tint.rgb, amb_blend);
    }
    if (sun_shadow.shadow_params.x > 0.0) {
        let hx = grid_info(cr_hit + vec2<f32>(1.0, 0.0)).x
            - grid_info(cr_hit - vec2<f32>(1.0, 0.0)).x;
        let hz = grid_info(cr_hit + vec2<f32>(0.0, 1.0)).x
            - grid_info(cr_hit - vec2<f32>(0.0, 1.0)).x;
        let n_terr = normalize(
            vec3<f32>(hx * 0.5 * water.grid.z, 1.0, -hz * 0.5 * water.grid.z),
        );
        let s_len = length(sun_shadow.sun_dir_intensity.xyz);
        let s_dir = select(
            vec3<f32>(0.0, 1.0, 0.0),
            sun_shadow.sun_dir_intensity.xyz / max(s_len, 1.0e-5),
            s_len > 1.0e-4,
        );
        let ndotl = clamp(0.35 + 0.65 * max(dot(n_terr, s_dir), 0.0), 0.0, 1.0);
        let sun_boost = sun_shadow.sun_color_shadow.rgb
            * (sun_shadow.sun_dir_intensity.w * 0.28 * ndotl);
        terr_srgb = terr_srgb * (vec3<f32>(1.0) + sun_boost)
            / (vec3<f32>(1.0) + terr_srgb * sun_boost * 0.35);
    }
    if (scene.fog.a != 0.0 || scene.fog_height.x != 0.0) {
        let clip_hit = scene.view_proj * vec4<f32>(p_hit, 1.0);
        let inv_w = 1.0 / max(clip_hit.w, 1.0e-4);
        let frag_hit = vec4<f32>(0.0, 0.0, clip_hit.z * inv_w, inv_w);
        let fog_f = height_fog_factor(frag_hit, p_hit);
        terr_srgb = mix(scene.fog.rgb, terr_srgb, fog_f);
    }
    let dist_fade = 1.0 - smoothstep(26.0 * cell, 42.0 * cell, hit_t);
    return vec4<f32>(
        srgb_to_linear(clamp(terr_srgb, vec3<f32>(0.0), vec3<f32>(1.0))),
        dist_fade,
    );
}

@fragment
fn fs_surface(in: WaterVertexOutput) -> @location(0) vec4<f32> {
    let footprint = water_footprint(in.world_pos);
    if (surface_missing(in)) {
        discard;
    }
    let cr = water_grid(in.world_pos);
    let sample = water_sample(in.world_pos, cr, footprint);
    let normal = sample.normal;
    let v = normalize(scene.camera_pos.xyz - in.world_pos);
    var fog = 1.0;
    if (scene.fog.a != 0.0 || scene.fog_height.x != 0.0) {
        fog = height_fog_factor(in.clip_position, in.world_pos);
    }
    let wlight = active_water_light();
    let sun_vis = water_sun_visibility(in.world_pos);
    let mf = microfacet_fresnel_and_sky(normal, v, wlight, fog);
    let fresnel = mf.w;
    let sky_keep = clamp(fresnel * water.reflection.y, 0.0, 1.0);
    let ndotv = clamp(dot(normal.xyz, v), 0.0, 1.0);
    let rts_env_fresnel = max(fresnel, mix(0.22, 1.0, pow(1.0 - ndotv, 2.5)));
    let env_keep = clamp(rts_env_fresnel * water.reflection.y, 0.0, 1.0);
    let layer = reflected(in, normal);
    let still = in.level.x - min_depth() - smooth_floor(cr);
    let shore = smoothstep(0.0, max(water.wobble.w, 1.0e-4), max(still, 0.0));
    let depth = shore_depth_with_waves(cr, still, sample.turns, sample.wave_height);
    let crest_sss = wave_crest_sss(
        in.world_pos,
        normal.xyz,
        v,
        sample.wave_height,
        shore,
        sun_vis,
        wlight,
        fog,
    );
    let legacy_lip = select(
        shore_swash_lip(depth, sample.wave_height, wlight, fog),
        vec3<f32>(0.0),
        water.flow_foam.z > 0.0,
    );
    let sheen = water_out(
        surface_sheen_with_fog(in, normal, v, shore, footprint, fog, wlight, sun_vis)
            + crest_sss
            + legacy_lip,
    );
    let sky_out = water_out(water_filmic(mf.xyz));
    let c4_a = clamp(layer.a, 0.0, 1.0);
    var env_rgb = layer.rgb;
    var env_a = c4_a;
    let ssr_strength = water.reflection.x;
    if (ssr_strength > 0.0 && c4_a < 0.995) {
        let dist_scale = clamp(water.reflection.z * water.grid.z, 0.0, 2.5);
        let n_refl = normalize(
            vec3<f32>(normal.x * dist_scale, max(normal.y, 0.15), normal.z * dist_scale),
        );
        let r_raw = reflect(-v, n_refl);
        let r_dir = normalize(vec3<f32>(r_raw.x, max(r_raw.y, 0.01), r_raw.z));
        let ssr_hit = trace_ssr(in.world_pos, r_dir, normal.w, in.clip_position.xy);
        var hf_hit = vec4<f32>(0.0);
        if (ssr_hit.a < 0.98) {
            hf_hit = trace_heightfield_reflection(in.world_pos, r_dir, in.clip_position.xy);
        }
        let raw_a = clamp(ssr_hit.a + (1.0 - ssr_hit.a) * hf_hit.a, 0.0, 1.0);
        if (raw_a > 0.001) {
            let w_hf = (1.0 - ssr_hit.a) * hf_hit.a;
            let terr_lin = (ssr_hit.rgb * ssr_hit.a + hf_hit.rgb * w_hf)
                / max(ssr_hit.a + w_hf, 1.0e-5);
            let shore_refl = smoothstep(0.0, 0.035, max(still, 0.0));
            let terr_a = clamp(raw_a * min(ssr_strength, 1.0) * shore_refl, 0.0, 1.0);
            let terr_out = water_out(water_filmic(terr_lin * max(ssr_strength, 1.0)));
            env_rgb = layer.rgb + terr_out * terr_a * (1.0 - c4_a);
            env_a = clamp(c4_a + terr_a * (1.0 - c4_a), 0.0, 1.0);
        }
    }
    let sky_share = (1.0 - env_a) * shore;
    let refl_rgb = env_rgb * env_keep + sky_out * (sky_share * sky_keep);
    let refl_a = clamp(env_a * env_keep + sky_share * sky_keep, 0.0, 1.0);
    let foam_a = water_foam_alpha(in.world_pos, cr, depth, footprint, sample);
    var surf_rgb = refl_rgb + sheen;
    var surf_a = refl_a;
    if (foam_a > 0.001) {
        let foam_out = shade_water_foam(in.world_pos, normal.xyz, foam_a, wlight, sun_vis, fog);
        let refl_suppress = 1.0 - 0.82 * foam_a;
        let sheen_suppress = 1.0 - 0.78 * foam_a;
        let under_rgb = refl_rgb * refl_suppress + sheen * sheen_suppress;
        let under_a = refl_a * refl_suppress;
        surf_rgb = foam_out * foam_a + under_rgb * (1.0 - foam_a);
        surf_a = clamp(foam_a + under_a * (1.0 - foam_a), 0.0, 1.0);
    }
    let wetted = smoothstep(0.0, 0.01, depth);
    let cover = sample.cover * wetted;
    return vec4<f32>(surf_rgb, surf_a) * cover;
}

@fragment
fn fs_wet(in: WaterVertexOutput) -> @location(0) vec4<f32> {
    let n = terrain_surface_normal(dpdx(in.world_pos), dpdy(in.world_pos));
    let footprint = water_footprint(in.world_pos);
    if (under_water(in) || in.level.y <= 0.0) {
        discard;
    }
    let cr = water_grid(in.world_pos);
    let still = in.level.x - min_depth() - smooth_floor(cr);
    var fetch_tex = vec2<f32>(1.0, 0.0);
    var has_fetch = false;
    var depth = still;
    if (abs(still) <= SHORE_BAND) {
        if (water.reflection_extra.z > 0.0 && water.fft.x > 0.5 && water.fetch.x >= 0.5) {
            fetch_tex = fetch_sample(cr).xy;
            has_fetch = true;
        }
        depth = still + swash_with_fetch(in.world_pos, cr, footprint, fetch_tex.x);
    }
    let terms = wet_sand_terms(in, n, shore_wetness(in, depth));
    var add = terms.rgb;
    var keep = terms.a;
    var fog = 1.0;
    if (scene.fog.a != 0.0 || scene.fog_height.x != 0.0) {
        fog = height_fog_factor(in.clip_position, in.world_pos);
    }
    if (water.extinction.w > 0.5 && depth > 0.0) {
        if (!has_fetch) {
            fetch_tex = fetch_sample(cr).xy;
        }
        let cover = coverage_from_g(fetch_tex.y);
        let ray = normalize(in.world_pos - scene.camera_pos.xyz);
        let mu = max(-ray.y, 0.05);
        let path = depth * cover / mu;
        let column = water_column(in.world_pos - ray * path, path, mu);
        let t = dot(column[0], vec3<f32>(1.0 / 3.0));
        let water_share = smoothstep(0.0, 0.01, depth);
        add = mix(terms.rgb, column[1] * fog, water_share);
        keep = keep * mix(1.0, t, fog * water_share);
    }
    if (SCENE_ENCODE_SRGB) {
        return vec4<f32>(scene_encode_srgb(add), pow(clamp(keep, 0.0, 1.0), 1.0 / 2.2));
    }
    return vec4<f32>(add, keep);
}

@fragment
fn fs_depth_only(in: WaterVertexOutput) -> @location(0) vec4<f32> {
    if (surface_missing(in)) {
        discard;
    }
    return vec4<f32>(0.0);
}
