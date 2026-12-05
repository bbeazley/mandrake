@group(1) @binding(0)
var t_lightning: texture_2d_array<f32>;

@group(1) @binding(1)
var s_lightning: sampler;

struct LightningVertexInput {
    @location(0) position: vec3<f32>,
    @location(1) uv: vec2<f32>,
    @location(2) alpha: f32,
    @location(3) layer: u32,
};

struct LightningVertexOutput {
    @builtin(position) clip_position: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) world_pos: vec3<f32>,
    @location(2) alpha: f32,
    @location(3) @interpolate(flat) layer: u32,
};

@vertex
fn vs_main(in: LightningVertexInput) -> LightningVertexOutput {
    var out: LightningVertexOutput;
    out.clip_position = scene.view_proj * vec4<f32>(in.position, 1.0);
    out.uv = in.uv;
    out.world_pos = in.position;
    out.alpha = in.alpha;
    out.layer = in.layer;
    return out;
}

fn display_srgb_out(rgb_srgb: vec3<f32>, alpha: f32) -> vec4<f32> {
    if (SCENE_ENCODE_SRGB) {
        return vec4<f32>(rgb_srgb, alpha);
    }
    return vec4<f32>(srgb_to_linear(rgb_srgb), alpha);
}

@fragment
fn fs_main(in: LightningVertexOutput) -> @location(0) vec4<f32> {
    let tex = textureSample(t_lightning, s_lightning, in.uv, i32(in.layer));
    let a = tex.a * in.alpha;
    if (a <= 0.0) {
        discard;
    }
    let f = height_fog_factor(in.clip_position, in.world_pos);
    return display_srgb_out(tex.rgb, a * f);
}
