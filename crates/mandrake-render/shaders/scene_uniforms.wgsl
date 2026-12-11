struct PointLight {
    pos: vec4<f32>,
    color: vec4<f32>,
};

struct SceneUniforms {
    view_proj: mat4x4<f32>,
    camera_pos: vec4<f32>,
    render_params: vec4<f32>,
    fog: vec4<f32>,
    fog_height: vec4<f32>,
    fog_motion: vec4<f32>,
    fog_shape: vec4<f32>,
    ambient_tint: vec4<f32>,
    light_params: vec4<u32>,
    lights: array<PointLight, 16>,
};

@group(0) @binding(0)
var<uniform> scene: SceneUniforms;

struct PointShadowLight {
    origin_near: vec4<f32>,
    far_bias_strength: vec4<f32>,
};

struct PointLightShadowUniforms {
    atlas_info: vec4<u32>,
    proj: vec4<f32>,
    lights: array<PointShadowLight, 6>,
    light_slots: array<vec4<u32>, 16>,
};

@group(0) @binding(1)
var<uniform> point_shadows: PointLightShadowUniforms;

@group(0) @binding(2)
var t_point_shadow_atlas: texture_depth_2d;

@group(0) @binding(3)
var s_point_shadow_cmp: sampler_comparison;

struct SunShadowUniforms {
    light_view_proj: mat4x4<f32>,
    sun_dir_intensity: vec4<f32>,
    sun_color_shadow: vec4<f32>,
    shadow_params: vec4<f32>,
    pcf_params: vec4<f32>,
};

@group(0) @binding(4)
var<uniform> sun_shadow: SunShadowUniforms;

@group(0) @binding(5)
var t_sun_shadow_map: texture_depth_2d;

fn sun_shadow_visibility_biased(
    world_pos: vec3<f32>,
    receiver_offset: vec3<f32>,
    ndotl_raw: f32,
) -> f32 {
    if (sun_shadow.shadow_params.x <= 0.0) {
        return 1.0;
    }
    let sample_pos = world_pos + receiver_offset;
    let clip = sun_shadow.light_view_proj * vec4<f32>(sample_pos, 1.0);
    let ndc = clip.xyz / clip.w;
    let edge = max(abs(ndc.x), abs(ndc.y));
    if (edge >= 1.0 || ndc.z <= 0.0 || ndc.z >= 1.0) {
        return 1.0;
    }
    let edge_fade = 1.0 - smoothstep(0.92, 1.0, edge);
    let texel = sun_shadow.shadow_params.y;
    let radius = sun_shadow.pcf_params.xy;
    let pad = max(vec2<f32>(2.0 * texel), radius * 1.5);
    let uv_min = pad;
    let uv_max = vec2<f32>(1.0) - pad;
    let uv = clamp(
        vec2<f32>(ndc.x * 0.5 + 0.5, 0.5 - ndc.y * 0.5),
        uv_min,
        uv_max,
    );
    let slope_bias = sun_shadow.shadow_params.w * (1.0 - clamp(ndotl_raw, 0.0, 1.0));
    let compare_depth = clamp(ndc.z - (sun_shadow.shadow_params.z + slope_bias), 0.0, 1.0);

    let o0 = vec2<f32>(0.54, 0.22) * radius;
    let o1 = vec2<f32>(-0.22, 0.54) * radius;
    let o2 = vec2<f32>(0.38, 0.92) * radius;
    let o3 = vec2<f32>(-0.92, 0.38) * radius;

    var sum = textureSampleCompareLevel(
        t_sun_shadow_map,
        s_point_shadow_cmp,
        uv,
        compare_depth,
    );
    sum += textureSampleCompareLevel(
        t_sun_shadow_map,
        s_point_shadow_cmp,
        clamp(uv + o0, uv_min, uv_max),
        compare_depth,
    );
    sum += textureSampleCompareLevel(
        t_sun_shadow_map,
        s_point_shadow_cmp,
        clamp(uv - o0, uv_min, uv_max),
        compare_depth,
    );
    sum += textureSampleCompareLevel(
        t_sun_shadow_map,
        s_point_shadow_cmp,
        clamp(uv + o1, uv_min, uv_max),
        compare_depth,
    );
    sum += textureSampleCompareLevel(
        t_sun_shadow_map,
        s_point_shadow_cmp,
        clamp(uv - o1, uv_min, uv_max),
        compare_depth,
    );
    sum += textureSampleCompareLevel(
        t_sun_shadow_map,
        s_point_shadow_cmp,
        clamp(uv + o2, uv_min, uv_max),
        compare_depth,
    );
    sum += textureSampleCompareLevel(
        t_sun_shadow_map,
        s_point_shadow_cmp,
        clamp(uv - o2, uv_min, uv_max),
        compare_depth,
    );
    sum += textureSampleCompareLevel(
        t_sun_shadow_map,
        s_point_shadow_cmp,
        clamp(uv + o3, uv_min, uv_max),
        compare_depth,
    );
    sum += textureSampleCompareLevel(
        t_sun_shadow_map,
        s_point_shadow_cmp,
        clamp(uv - o3, uv_min, uv_max),
        compare_depth,
    );
    let vis = sum * (1.0 / 9.0);
    return mix(1.0, vis, edge_fade);
}

fn sun_shadow_visibility(world_pos: vec3<f32>, receiver_offset: vec3<f32>) -> f32 {
    return sun_shadow_visibility_biased(world_pos, receiver_offset, 1.0);
}

fn point_light_shadow_visibility(
    world_pos: vec3<f32>,
    light_idx: u32,
    receiver_offset: vec3<f32>,
) -> f32 {
    if (point_shadows.atlas_info.x == 0u || light_idx >= 64u) {
        return 1.0;
    }
    let packed = point_shadows.light_slots[light_idx >> 2u];
    let lane = light_idx & 3u;
    var slot = packed.x;
    if (lane == 1u) {
        slot = packed.y;
    } else if (lane == 2u) {
        slot = packed.z;
    } else if (lane == 3u) {
        slot = packed.w;
    }
    if (slot >= point_shadows.atlas_info.x || slot >= 6u) {
        return 1.0;
    }

    let sl = point_shadows.lights[slot];
    let origin = sl.origin_near.xyz;
    let z_near = sl.origin_near.w;
    let z_far = sl.far_bias_strength.x;
    let bias_base = sl.far_bias_strength.y;
    let strength = sl.far_bias_strength.z;
    if (strength <= 0.0) {
        return 1.0;
    }

    let sample_pos = world_pos + receiver_offset;
    let d = sample_pos - origin;
    let adx = abs(d.x);
    let adz = abs(d.z);

    var face = 0u;
    var forward_z = 0.0;
    var local_x = 0.0;
    if (adx >= adz) {
        if (d.x >= 0.0) {
            face = 0u;
            forward_z = d.x;
            local_x = d.z;
        } else {
            face = 1u;
            forward_z = -d.x;
            local_x = -d.z;
        }
    } else {
        if (d.z >= 0.0) {
            face = 2u;
            forward_z = d.z;
            local_x = -d.x;
        } else {
            face = 3u;
            forward_z = -d.z;
            local_x = d.x;
        }
    }

    if (forward_z <= z_near || forward_z >= z_far) {
        return 1.0;
    }

    let ndc_x = local_x / (forward_z * point_shadows.proj.x);
    let ndc_y = d.y / (forward_z * point_shadows.proj.y);
    let abs_ndc_y = abs(ndc_y);
    if (abs_ndc_y >= 1.0 || abs(ndc_x) >= 1.0) {
        return 1.0;
    }

    let vertical_fade = 1.0 - smoothstep(0.88, 1.0, abs_ndc_y);
    let ndc_z = (z_far / (z_far - z_near)) * (1.0 - z_near / forward_z);
    let depth_bias = bias_base * (z_near / max(forward_z, z_near)) + 0.0004;
    let compare_depth = clamp(ndc_z - depth_bias, 0.0, 1.0);

    let face_size = f32(point_shadows.atlas_info.w);
    let pad = 1.5 / face_size;
    let face_u = clamp(ndc_x * 0.5 + 0.5, pad, 1.0 - pad);
    let face_v = clamp(0.5 - ndc_y * 0.5, pad, 1.0 - pad);

    let inv_atlas = point_shadows.proj.zw;
    let tile_min = vec2<f32>(f32(face), f32(slot)) * face_size * inv_atlas;
    let tile_size = vec2<f32>(face_size) * inv_atlas;
    let margin = vec2<f32>(1.5) * inv_atlas;
    let uv_min = tile_min + margin;
    let uv_max = tile_min + tile_size - margin;
    let center_uv = tile_min + vec2<f32>(face_u, face_v) * tile_size;

    let o0 = vec2<f32>(0.9, 0.35) * inv_atlas;
    let o1 = vec2<f32>(-0.35, 0.9) * inv_atlas;
    let s0 = textureSampleCompareLevel(
        t_point_shadow_atlas,
        s_point_shadow_cmp,
        clamp(center_uv + o0, uv_min, uv_max),
        compare_depth,
    );
    let s1 = textureSampleCompareLevel(
        t_point_shadow_atlas,
        s_point_shadow_cmp,
        clamp(center_uv - o0, uv_min, uv_max),
        compare_depth,
    );
    let s2 = textureSampleCompareLevel(
        t_point_shadow_atlas,
        s_point_shadow_cmp,
        clamp(center_uv + o1, uv_min, uv_max),
        compare_depth,
    );
    let s3 = textureSampleCompareLevel(
        t_point_shadow_atlas,
        s_point_shadow_cmp,
        clamp(center_uv - o1, uv_min, uv_max),
        compare_depth,
    );
    let vis = (s0 + s1 + s2 + s3) * 0.25;
    return mix(1.0, vis, strength * vertical_fade);
}
