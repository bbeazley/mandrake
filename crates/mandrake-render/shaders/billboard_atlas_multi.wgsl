struct AtlasShardSlots {
    keys: array<vec4<u32>, 2>,
};

@group(1) @binding(0)
var t_diffuse_0: texture_2d_array<f32>;
@group(1) @binding(1)
var t_diffuse_1: texture_2d_array<f32>;
@group(1) @binding(2)
var t_diffuse_2: texture_2d_array<f32>;
@group(1) @binding(3)
var t_diffuse_3: texture_2d_array<f32>;
@group(1) @binding(4)
var t_diffuse_4: texture_2d_array<f32>;
@group(1) @binding(5)
var t_diffuse_5: texture_2d_array<f32>;
@group(1) @binding(6)
var t_diffuse_6: texture_2d_array<f32>;
@group(1) @binding(7)
var t_diffuse_7: texture_2d_array<f32>;
@group(1) @binding(8)
var s_diffuse: sampler;
@group(1) @binding(9)
var<uniform> u_shard_slots: AtlasShardSlots;

fn atlas_slot_of(flags: u32) -> u32 {
    let key = flags >> 22u;
    let a = u_shard_slots.keys[0];
    let b = u_shard_slots.keys[1];
    if (key == a.x) { return 0u; }
    if (key == a.y) { return 1u; }
    if (key == a.z) { return 2u; }
    if (key == a.w) { return 3u; }
    if (key == b.x) { return 4u; }
    if (key == b.y) { return 5u; }
    if (key == b.z) { return 6u; }
    return 7u;
}

fn atlas_dims(slot: u32) -> vec2<f32> {
    switch (slot) {
        case 0u: { return vec2<f32>(textureDimensions(t_diffuse_0)); }
        case 1u: { return vec2<f32>(textureDimensions(t_diffuse_1)); }
        case 2u: { return vec2<f32>(textureDimensions(t_diffuse_2)); }
        case 3u: { return vec2<f32>(textureDimensions(t_diffuse_3)); }
        case 4u: { return vec2<f32>(textureDimensions(t_diffuse_4)); }
        case 5u: { return vec2<f32>(textureDimensions(t_diffuse_5)); }
        case 6u: { return vec2<f32>(textureDimensions(t_diffuse_6)); }
        default: { return vec2<f32>(textureDimensions(t_diffuse_7)); }
    }
}

fn atlas_sample_level(slot: u32, uv: vec2<f32>, layer: i32) -> vec4<f32> {
    switch (slot) {
        case 0u: { return textureSampleLevel(t_diffuse_0, s_diffuse, uv, layer, 0.0); }
        case 1u: { return textureSampleLevel(t_diffuse_1, s_diffuse, uv, layer, 0.0); }
        case 2u: { return textureSampleLevel(t_diffuse_2, s_diffuse, uv, layer, 0.0); }
        case 3u: { return textureSampleLevel(t_diffuse_3, s_diffuse, uv, layer, 0.0); }
        case 4u: { return textureSampleLevel(t_diffuse_4, s_diffuse, uv, layer, 0.0); }
        case 5u: { return textureSampleLevel(t_diffuse_5, s_diffuse, uv, layer, 0.0); }
        case 6u: { return textureSampleLevel(t_diffuse_6, s_diffuse, uv, layer, 0.0); }
        default: { return textureSampleLevel(t_diffuse_7, s_diffuse, uv, layer, 0.0); }
    }
}

fn atlas_load(slot: u32, coord: vec2<i32>, layer: i32) -> vec4<f32> {
    switch (slot) {
        case 0u: { return textureLoad(t_diffuse_0, coord, layer, 0); }
        case 1u: { return textureLoad(t_diffuse_1, coord, layer, 0); }
        case 2u: { return textureLoad(t_diffuse_2, coord, layer, 0); }
        case 3u: { return textureLoad(t_diffuse_3, coord, layer, 0); }
        case 4u: { return textureLoad(t_diffuse_4, coord, layer, 0); }
        case 5u: { return textureLoad(t_diffuse_5, coord, layer, 0); }
        case 6u: { return textureLoad(t_diffuse_6, coord, layer, 0); }
        default: { return textureLoad(t_diffuse_7, coord, layer, 0); }
    }
}
