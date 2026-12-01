struct M3ShadowMapUniforms {
    light_view_proj: mat4x4<f32>,
    shadow_color: vec4<f32>,
    shadow_params: vec4<f32>,
};

@group(1) @binding(0)
var<uniform> shadow: M3ShadowMapUniforms;

@group(1) @binding(1)
var t_shadow_map: texture_depth_2d;

@group(1) @binding(2)
var s_shadow_cmp: sampler_comparison;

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

@vertex
fn vs_main(in: TerrainVertexInput) -> ShadowRecvOutput {
    var out: ShadowRecvOutput;
    let world_pos = vec4<f32>(in.position, 1.0);
    out.clip_position = scene.view_proj * world_pos;
    out.world_pos = in.position;
    out.light_clip = shadow.light_view_proj * world_pos;
    return out;
}

@fragment
fn fs_main(in: ShadowRecvOutput) -> @location(0) vec4<f32> {
    let ndc = in.light_clip.xyz / max(in.light_clip.w, 1.0e-5);
    let uv = vec2<f32>(ndc.x * 0.5 + 0.5, 0.5 - ndc.y * 0.5);
    let depth = ndc.z - shadow.shadow_params.y;
    let in_bounds = uv.x >= 0.0 && uv.x <= 1.0 && uv.y >= 0.0 && uv.y <= 1.0 && depth >= 0.0 && depth <= 1.0;
    if (!in_bounds) {
        discard;
    }

    let texel = shadow.shadow_params.x;
    let r1 = texel * 1.4;
    let r2 = texel * 2.8;
    var lit = textureSampleCompareLevel(t_shadow_map, s_shadow_cmp, uv, depth) * 2.0;
    lit += textureSampleCompareLevel(t_shadow_map, s_shadow_cmp, uv + vec2<f32>(-r1, -r1), depth);
    lit += textureSampleCompareLevel(t_shadow_map, s_shadow_cmp, uv + vec2<f32>( r1, -r1), depth);
    lit += textureSampleCompareLevel(t_shadow_map, s_shadow_cmp, uv + vec2<f32>(-r1,  r1), depth);
    lit += textureSampleCompareLevel(t_shadow_map, s_shadow_cmp, uv + vec2<f32>( r1,  r1), depth);
    lit += textureSampleCompareLevel(t_shadow_map, s_shadow_cmp, uv + vec2<f32>(-r2,  0.0), depth);
    lit += textureSampleCompareLevel(t_shadow_map, s_shadow_cmp, uv + vec2<f32>( r2,  0.0), depth);
    lit += textureSampleCompareLevel(t_shadow_map, s_shadow_cmp, uv + vec2<f32>( 0.0, -r2), depth);
    lit += textureSampleCompareLevel(t_shadow_map, s_shadow_cmp, uv + vec2<f32>( 0.0,  r2), depth);
    lit += textureSampleCompareLevel(t_shadow_map, s_shadow_cmp, uv + vec2<f32>(-r2 * 0.7, -r2 * 0.7), depth);
    lit += textureSampleCompareLevel(t_shadow_map, s_shadow_cmp, uv + vec2<f32>( r2 * 0.7, -r2 * 0.7), depth);
    lit += textureSampleCompareLevel(t_shadow_map, s_shadow_cmp, uv + vec2<f32>(-r2 * 0.7,  r2 * 0.7), depth);
    lit += textureSampleCompareLevel(t_shadow_map, s_shadow_cmp, uv + vec2<f32>( r2 * 0.7,  r2 * 0.7), depth);
    lit = lit / 14.0;

    let edge = max(abs(ndc.x), abs(ndc.y));
    let edge_fade = 1.0 - smoothstep(shadow.shadow_params.z, 1.0, edge);
    let coverage = 1.0 - lit;
    let shadow_alpha = coverage * shadow.shadow_color.a * edge_fade;
    if (shadow_alpha < 0.005) {
        discard;
    }
    let f = height_fog_factor(in.clip_position, in.world_pos);
    return scene_out(vec4<f32>(shadow.shadow_color.rgb, shadow_alpha * f));
}
