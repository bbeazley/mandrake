@group(1) @binding(0)
var t_diffuse: texture_2d_array<f32>;

@group(1) @binding(1)
var s_diffuse: sampler;

fn atlas_slot_of(_flags: u32) -> u32 {
    return 0u;
}

fn atlas_dims(_slot: u32) -> vec2<f32> {
    return vec2<f32>(textureDimensions(t_diffuse));
}

fn atlas_sample_level(_slot: u32, uv: vec2<f32>, layer: i32) -> vec4<f32> {
    return textureSampleLevel(t_diffuse, s_diffuse, uv, layer, 0.0);
}

fn atlas_load(_slot: u32, coord: vec2<i32>, layer: i32) -> vec4<f32> {
    return textureLoad(t_diffuse, coord, layer, 0);
}
