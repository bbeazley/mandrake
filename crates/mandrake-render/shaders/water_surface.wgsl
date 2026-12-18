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
        h += textureSampleLevel(t_ripple, s_diffuse, uv, 0.0).r;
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
    let base_exp = max(water.light_color.w, 24.0);
    let sparkle_exp = max(base_exp / (1.0 + base_exp * max(normal_variance, 0.0)), 18.0);
    let lobe_norm = pow(n_dot_h, sparkle_exp);
    return vec2<f32>(d_ggx * v_smith * f_spec * n_dot_l, lobe_norm);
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
                * smoothstep(0.003, 0.04, ggx.x);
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

const GLINT_CELL: f32 = 0.4;

fn glint_points(world: vec3<f32>, footprint: f32, lobe: f32) -> f32 {
    if (water.glint.x <= 0.0 || lobe <= 1.0e-4) {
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
    let keep = clamp(fresnel * water.reflection.y, 0.0, 1.0);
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
    let sheen = water_out(
        surface_sheen_with_fog(in, normal, v, shore, footprint, fog, wlight, sun_vis)
            + crest_sss
            + shore_swash_lip(depth, sample.wave_height, wlight, fog),
    );
    let sky_out = water_out(water_filmic(mf.xyz));
    let sky_share = (1.0 - clamp(layer.a, 0.0, 1.0)) * shore;
    let refl_rgb = layer.rgb + sky_out * sky_share;
    let refl_a = clamp(layer.a + sky_share, 0.0, 1.0);
    let wetted = smoothstep(0.0, 0.01, depth);
    let cover = sample.cover * wetted;
    return vec4<f32>(refl_rgb * keep + sheen, refl_a * keep) * cover;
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
            fetch_tex = fetch_sample(cr);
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
            fetch_tex = fetch_sample(cr);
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
