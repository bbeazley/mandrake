struct M3WaterUniforms {
    sun_dir_time: vec4<f32>,
    sun_color_flags: vec4<f32>,
    depth_params: vec4<f32>,
    spec_params: vec4<f32>,
    layer_scale_scroll: array<vec4<f32>, 4>,
    layer_wobble: array<vec4<f32>, 4>,
};

@group(1) @binding(0)
var t_base0: texture_2d<f32>;

@group(1) @binding(1)
var t_base1: texture_2d<f32>;

@group(1) @binding(2)
var t_spec0: texture_2d<f32>;

@group(1) @binding(3)
var t_spec1: texture_2d<f32>;

@group(1) @binding(4)
var s_water: sampler;

@group(2) @binding(0)
var<uniform> water: M3WaterUniforms;

struct WaterVertexInput {
    @location(0) position: vec3<f32>,
    @location(1) cell_xy: vec2<f32>,
    @location(2) phys_height: f32,
};

struct WaterVertexOutput {
    @builtin(position) clip_position: vec4<f32>,
    @location(0) world_pos: vec3<f32>,
    @location(1) uv0: vec2<f32>,
    @location(2) uv1: vec2<f32>,
    @location(3) uv2: vec2<f32>,
    @location(4) uv3: vec2<f32>,
    @location(5) spec_color: vec3<f32>,
    @location(6) alpha: f32,
};

fn m3_cos_lut(idx_in: i32) -> f32 {
    let flip = (idx_in >> 8u) & 1;
    let mirrored = (idx_in ^ (-flip)) & 255;
    return cos(f32(mirrored) * 0.012319971);
}

fn m3_layer_uv(cell_xy: vec2<f32>, t: f32, scale_scroll: vec4<f32>, wobble: vec4<f32>) -> vec2<f32> {
    let seed = wobble.x;
    let wobble_amp = wobble.y;
    let wobble_phase = wobble.z * t;
    let idx = i32(trunc((cell_xy.x + seed) * (cell_xy.y + seed)));
    let angle = i32(trunc(m3_cos_lut(idx) * wobble_phase));
    let du = m3_cos_lut(angle);
    let dv = m3_cos_lut(angle - 128);
    let u = cell_xy.x * scale_scroll.x + scale_scroll.z * t + du * wobble_amp;
    let v = cell_xy.y * scale_scroll.y + scale_scroll.w * t + dv * wobble_amp;
    return vec2<f32>(u, v);
}

@vertex
fn vs_main(in: WaterVertexInput) -> WaterVertexOutput {
    var out: WaterVertexOutput;
    out.clip_position = scene.view_proj * vec4<f32>(in.position, 1.0);
    out.world_pos = in.position;

    let t = water.sun_dir_time.w;
    out.uv0 = m3_layer_uv(in.cell_xy, t, water.layer_scale_scroll[0], water.layer_wobble[0]);
    out.uv1 = m3_layer_uv(in.cell_xy, t, water.layer_scale_scroll[1], water.layer_wobble[1]);
    out.uv2 = m3_layer_uv(in.cell_xy, t, water.layer_scale_scroll[2], water.layer_wobble[2]);
    out.uv3 = m3_layer_uv(in.cell_xy, t, water.layer_scale_scroll[3], water.layer_wobble[3]);

    let to_vert = in.position - scene.camera_pos.xyz;
    let dist = max(length(to_vert), 1e-4);
    let sin_elev = max((scene.camera_pos.y - in.position.y) / dist, 1e-3);
    let optical_depth = max(in.position.y - in.phys_height, 0.0) / sin_elev;
    let max_depth = water.depth_params.z;
    let depth_t = select(1.0, clamp(optical_depth / max_depth, 0.0, 1.0), max_depth > 1e-4);
    out.alpha = clamp(
        mix(water.depth_params.x, water.depth_params.y, depth_t) * (255.0 / 256.0),
        0.0,
        1.0,
    );

    let horiz = to_vert.xz;
    let horiz_len = max(length(horiz), 1e-4);
    let d = dot(horiz / horiz_len, water.sun_dir_time.xz);
    let d2 = d * d;
    let d4 = d2 * d2;
    let d8 = d4 * d4;
    let spec_raw = mix(water.spec_params.x, water.spec_params.y, d8);
    let ramp_idx = clamp(floor(spec_raw * 64.5), 0.0, 64.0) / 64.0;
    out.spec_color = water.sun_color_flags.rgb * ramp_idx;

    return out;
}

@fragment
fn fs_main(in: WaterVertexOutput) -> @location(0) vec4<f32> {
    let base0 = textureSample(t_base0, s_water, in.uv0).rgb;
    let base1 = textureSample(t_base1, s_water, in.uv1).rgb * water.depth_params.w;
    let spec0 = textureSample(t_spec0, s_water, in.uv2).r;
    let spec1 = textureSample(t_spec1, s_water, in.uv3).r;
    let spec_add = vec3<f32>(spec0 * spec1) * in.spec_color * water.sun_color_flags.w;

    // The original renderer composites pass 1 (alpha blend) and passes 2-3 (additive with the same
    // vertex alpha) directly in display sRGB space against the unorm color target.
    var color_srgb = clamp(base0 + base1 + spec_add, vec3<f32>(0.0), vec3<f32>(1.0));
    if (scene.fog.a != 0.0 || scene.fog_height.x != 0.0) {
        let f = height_fog_factor(in.clip_position, in.world_pos);
        color_srgb = mix(scene.fog.rgb, color_srgb, f);
    }
    return vec4<f32>(color_srgb, in.alpha);
}
