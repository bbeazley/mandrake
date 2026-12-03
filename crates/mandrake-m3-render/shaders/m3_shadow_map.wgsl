struct M3ShadowMapUniforms {
    light_view_proj: mat4x4<f32>,
    shadow_color: vec4<f32>,
    shadow_params: vec4<f32>,
    sun_dir: vec4<f32>,
};

@group(0) @binding(0)
var<uniform> shadow: M3ShadowMapUniforms;

@group(1) @binding(0)
var t_diffuse: texture_2d<f32>;

@group(1) @binding(1)
var s_diffuse: sampler;

struct TerrainVertexInput {
    @location(0) position: vec3<f32>,
    @location(1) uv: vec2<f32>,
    @location(2) cell_flags: u32,
};

struct VertexInput {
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

struct VertexOutput {
    @builtin(position) clip_position: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) alpha: f32,
};

@vertex
fn vs_terrain(in: TerrainVertexInput) -> @builtin(position) vec4<f32> {
    return shadow.light_view_proj * vec4<f32>(in.position, 1.0);
}

@vertex
fn vs_opaque(in: VertexInput, inst: InstanceInput) -> @builtin(position) vec4<f32> {
    let model_matrix = mat4x4<f32>(
        inst.model_col0,
        inst.model_col1,
        inst.model_col2,
        inst.model_col3,
    );
    let world_pos = model_matrix * vec4<f32>(in.position, 1.0);
    return shadow.light_view_proj * world_pos;
}

@vertex
fn vs_main(in: VertexInput, inst: InstanceInput) -> VertexOutput {
    let model_matrix = mat4x4<f32>(
        inst.model_col0,
        inst.model_col1,
        inst.model_col2,
        inst.model_col3,
    );
    var out: VertexOutput;
    let world_pos = model_matrix * vec4<f32>(in.position, 1.0);
    out.clip_position = shadow.light_view_proj * world_pos;
    out.uv = in.uv;
    out.alpha = in.alpha * inst.tint.a;
    return out;
}

@fragment
fn fs_main(in: VertexOutput) {
    let tex = textureSample(t_diffuse, s_diffuse, in.uv);
    if (tex.a * in.alpha < 0.5) {
        discard;
    }
}
