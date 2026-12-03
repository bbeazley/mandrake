struct M3ShadowMapUniforms {
    light_view_proj: mat4x4<f32>,
    shadow_color: vec4<f32>,
    shadow_params: vec4<f32>,
    sun_dir: vec4<f32>,
};

@group(1) @binding(0)
var<uniform> shadow: M3ShadowMapUniforms;

@group(1) @binding(1)
var t_shadow_map: texture_depth_2d;

@group(1) @binding(2)
var s_shadow_cmp: sampler_comparison;

@group(1) @binding(3)
var t_occluder_map: texture_depth_2d;

@group(2) @binding(0)
var t_diffuse: texture_2d<f32>;

@group(2) @binding(1)
var s_diffuse: sampler;

struct TerrainVertexInput {
    @location(0) position: vec3<f32>,
    @location(1) uv: vec2<f32>,
    @location(2) cell_flags: u32,
};

struct ShadowRecvOutput {
    @builtin(position) clip_position: vec4<f32>,
    @location(0) world_pos: vec3<f32>,
    @location(1) light_clip: vec4<f32>,
};

struct ModelVertexInput {
    @location(0) position: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) uv: vec2<f32>,
    @location(3) alpha: f32,
};

struct InstanceInput {
    @location(4) model_col0: vec4<f32>,
    @location(5) model_col1: vec4<f32>,
    @location(6) model_col2: vec4<f32>,
    @location(7) model_col3: vec4<f32>,
    @location(8) tint: vec4<f32>,
};

struct ModelShadowRecvOutput {
    @builtin(position) clip_position: vec4<f32>,
    @location(0) world_pos: vec3<f32>,
    @location(1) light_clip: vec4<f32>,
    @location(2) world_normal: vec3<f32>,
    @location(3) uv: vec2<f32>,
    @location(4) alpha: f32,
};

@vertex
fn vs_main(in: TerrainVertexInput) -> ShadowRecvOutput {
    var out: ShadowRecvOutput;
    let world_pos = vec4<f32>(in.position, 1.0);
    out.clip_position = scene.view_proj * world_pos;
    out.world_pos = in.position;
    out.light_clip = shadow.light_view_proj * world_pos;
    return out;
}

@vertex
fn vs_model(in: ModelVertexInput, inst: InstanceInput) -> ModelShadowRecvOutput {
    let model_matrix = mat4x4<f32>(
        inst.model_col0,
        inst.model_col1,
        inst.model_col2,
        inst.model_col3,
    );
    var out: ModelShadowRecvOutput;
    let world_pos4 = model_matrix * vec4<f32>(in.position, 1.0);
    out.clip_position = scene.view_proj * world_pos4;
    out.world_pos = world_pos4.xyz;
    out.light_clip = shadow.light_view_proj * world_pos4;
    let n_raw = (model_matrix * vec4<f32>(in.normal, 0.0)).xyz;
    let n_len = length(n_raw);
    var n = vec3<f32>(0.0, 1.0, 0.0);
    if (n_len > 1.0e-5) {
        n = n_raw / n_len;
    }
    out.world_normal = n;
    out.uv = in.uv;
    out.alpha = in.alpha * inst.tint.a;
    return out;
}

fn shade_shadow_receiver(
    clip_position: vec4<f32>,
    world_pos: vec3<f32>,
    light_clip: vec4<f32>,
    world_normal: vec3<f32>,
) -> vec4<f32> {
    let ndc = light_clip.xyz / max(light_clip.w, 1.0e-5);
    let uv = vec2<f32>(ndc.x * 0.5 + 0.5, 0.5 - ndc.y * 0.5);
    let depth = ndc.z - shadow.shadow_params.y;
    let in_bounds = uv.x >= 0.0 && uv.x <= 1.0 && uv.y >= 0.0 && uv.y <= 1.0 && depth >= 0.0 && depth <= 1.0;
    if (!in_bounds) {
        discard;
    }

    let texel = shadow.shadow_params.x;
    let r = texel * 0.65;
    var lit = textureSampleCompareLevel(t_shadow_map, s_shadow_cmp, uv, depth) * 2.0;
    lit += textureSampleCompareLevel(t_shadow_map, s_shadow_cmp, uv + vec2<f32>(-r, -r), depth);
    lit += textureSampleCompareLevel(t_shadow_map, s_shadow_cmp, uv + vec2<f32>( r, -r), depth);
    lit += textureSampleCompareLevel(t_shadow_map, s_shadow_cmp, uv + vec2<f32>(-r,  r), depth);
    lit += textureSampleCompareLevel(t_shadow_map, s_shadow_cmp, uv + vec2<f32>( r,  r), depth);
    lit = lit / 6.0;

    let occ_depth = max(ndc.z - shadow.shadow_params.w, 0.0);
    let static_lit = textureSampleCompareLevel(t_occluder_map, s_shadow_cmp, uv, occ_depth);

    let ndl_fade = smoothstep(0.0, 0.12, dot(world_normal, shadow.sun_dir.xyz));
    let edge = max(abs(ndc.x), abs(ndc.y));
    let edge_fade = 1.0 - smoothstep(shadow.shadow_params.z, 1.0, edge);
    let coverage = 1.0 - lit;
    let f = height_fog_factor(clip_position, world_pos);
    let weight = coverage * static_lit * ndl_fade * edge_fade * f;
    if (weight < 0.005) {
        discard;
    }
    let atten = mix(vec3<f32>(1.0), shadow.shadow_color.rgb, weight);
    return scene_out(vec4<f32>(atten, 1.0));
}

@fragment
fn fs_main(in: ShadowRecvOutput) -> @location(0) vec4<f32> {
    let raw_n = cross(dpdx(in.world_pos), dpdy(in.world_pos));
    let n_len = length(raw_n);
    var n = vec3<f32>(0.0, 1.0, 0.0);
    if (n_len > 1.0e-6) {
        n = raw_n / n_len;
        if (n.y < 0.0) {
            n = -n;
        }
    }
    return shade_shadow_receiver(in.clip_position, in.world_pos, in.light_clip, n);
}

@fragment
fn fs_model_opaque(in: ModelShadowRecvOutput) -> @location(0) vec4<f32> {
    if (in.alpha < 0.5) {
        discard;
    }
    let n_len = length(in.world_normal);
    var n = vec3<f32>(0.0, 1.0, 0.0);
    if (n_len > 1.0e-5) {
        n = in.world_normal / n_len;
    }
    return shade_shadow_receiver(in.clip_position, in.world_pos, in.light_clip, n);
}

@fragment
fn fs_model_alpha(in: ModelShadowRecvOutput) -> @location(0) vec4<f32> {
    let tex = textureSample(t_diffuse, s_diffuse, in.uv);
    if (tex.a * in.alpha < 0.5) {
        discard;
    }
    let n_len = length(in.world_normal);
    var n = vec3<f32>(0.0, 1.0, 0.0);
    if (n_len > 1.0e-5) {
        n = in.world_normal / n_len;
    }
    return shade_shadow_receiver(in.clip_position, in.world_pos, in.light_clip, n);
}
