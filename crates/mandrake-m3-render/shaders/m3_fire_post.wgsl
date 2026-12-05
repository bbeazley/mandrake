struct PostUniforms {
    texel_size: vec2<f32>,
    param0: f32,
    param1: f32,
};

@group(0) @binding(0)
var<uniform> post: PostUniforms;

@group(1) @binding(0)
var t_src: texture_2d<f32>;

@group(1) @binding(1)
var s_linear: sampler;

@group(2) @binding(0)
var t_bloom: texture_2d<f32>;

struct FsVertexOut {
    @builtin(position) clip_position: vec4<f32>,
    @location(0) uv: vec2<f32>,
};

@vertex
fn vs_fullscreen(@builtin(vertex_index) vid: u32) -> FsVertexOut {
    var out: FsVertexOut;
    let x = f32((vid << 1u) & 2u) * 2.0 - 1.0;
    let y = 1.0 - f32(vid & 2u) * 2.0;
    out.clip_position = vec4<f32>(x, y, 0.0, 1.0);
    out.uv = vec2<f32>(x * 0.5 + 0.5, 0.5 - y * 0.5);
    return out;
}

fn soft_threshold(c: vec3<f32>, threshold: f32, knee: f32) -> vec3<f32> {
    let br = max(c.r, max(c.g, c.b));
    let soft = clamp(br - threshold + knee, 0.0, 2.0 * knee);
    let contrib = max(br - threshold, (soft * soft) / max(4.0 * knee, 1e-4));
    return c * (contrib / max(br, 1e-4));
}

@fragment
fn fs_bloom_down_prefilter(in: FsVertexOut) -> @location(0) vec4<f32> {
    let d = post.texel_size * 0.5;
    let c0 = textureSample(t_src, s_linear, in.uv).rgb;
    let c1 = textureSample(t_src, s_linear, in.uv + vec2<f32>(-d.x, -d.y)).rgb;
    let c2 = textureSample(t_src, s_linear, in.uv + vec2<f32>(d.x, -d.y)).rgb;
    let c3 = textureSample(t_src, s_linear, in.uv + vec2<f32>(-d.x, d.y)).rgb;
    let c4 = textureSample(t_src, s_linear, in.uv + vec2<f32>(d.x, d.y)).rgb;
    let avg = (c0 * 4.0 + c1 + c2 + c3 + c4) * 0.125;
    return vec4<f32>(soft_threshold(avg, post.param0, post.param1), 0.0);
}

@fragment
fn fs_bloom_down(in: FsVertexOut) -> @location(0) vec4<f32> {
    let d = post.texel_size * 0.5;
    let c0 = textureSample(t_src, s_linear, in.uv).rgb;
    let c1 = textureSample(t_src, s_linear, in.uv + vec2<f32>(-d.x, -d.y)).rgb;
    let c2 = textureSample(t_src, s_linear, in.uv + vec2<f32>(d.x, -d.y)).rgb;
    let c3 = textureSample(t_src, s_linear, in.uv + vec2<f32>(-d.x, d.y)).rgb;
    let c4 = textureSample(t_src, s_linear, in.uv + vec2<f32>(d.x, d.y)).rgb;
    return vec4<f32>((c0 * 4.0 + c1 + c2 + c3 + c4) * 0.125, 0.0);
}

@fragment
fn fs_bloom_up(in: FsVertexOut) -> @location(0) vec4<f32> {
    let d = post.texel_size * post.param0;
    var sum = vec3<f32>(0.0);
    sum += textureSample(t_src, s_linear, in.uv + vec2<f32>(-d.x * 2.0, 0.0)).rgb;
    sum += textureSample(t_src, s_linear, in.uv + vec2<f32>(d.x * 2.0, 0.0)).rgb;
    sum += textureSample(t_src, s_linear, in.uv + vec2<f32>(0.0, -d.y * 2.0)).rgb;
    sum += textureSample(t_src, s_linear, in.uv + vec2<f32>(0.0, d.y * 2.0)).rgb;
    sum += textureSample(t_src, s_linear, in.uv + vec2<f32>(-d.x, -d.y)).rgb * 2.0;
    sum += textureSample(t_src, s_linear, in.uv + vec2<f32>(d.x, -d.y)).rgb * 2.0;
    sum += textureSample(t_src, s_linear, in.uv + vec2<f32>(-d.x, d.y)).rgb * 2.0;
    sum += textureSample(t_src, s_linear, in.uv + vec2<f32>(d.x, d.y)).rgb * 2.0;
    return vec4<f32>(sum * (1.0 / 12.0), 0.0);
}

fn tonemap_fire_linear(x: vec3<f32>) -> vec3<f32> {
    let peak = max(x.r, max(x.g, x.b));
    if (peak < 1e-5) {
        return vec3<f32>(0.0);
    }
    let mapped_peak = 1.0 - exp(-peak * 0.88);
    let base_dir = x / peak;
    // Roll bright warm fire through saturated canary-gold before lifting blue so HDR fire never washes to pale peach.
    let warmth = smoothstep(0.15, 0.55, base_dir.r - base_dir.b);
    let gold_mix = smoothstep(2.6, 8.8, peak) * 0.52 * warmth;
    let gold_dir = mix(base_dir, vec3<f32>(1.0, 0.84, 0.025), gold_mix);
    let white_mix = smoothstep(6.8, 18.0, peak) * 0.66;
    let warm_white = vec3<f32>(1.0, 0.96, 0.56);
    return clamp(mix(gold_dir, warm_white, white_mix) * mapped_peak, vec3<f32>(0.0), vec3<f32>(1.0));
}

fn linear_to_srgb(c: vec3<f32>) -> vec3<f32> {
    let lo = c * 12.92;
    let hi = pow(max(c, vec3<f32>(0.0)), vec3<f32>(1.0 / 2.4)) * 1.055 - 0.055;
    return select(lo, hi, c > vec3<f32>(0.0031308));
}

@fragment
fn fs_composite(in: FsVertexOut) -> @location(0) vec4<f32> {
    let fire = textureSample(t_src, s_linear, in.uv);
    let bloom = textureSample(t_bloom, s_linear, in.uv).rgb;
    let bloom_strength = post.param0;
    let encode_srgb = post.param1;

    let total_hdr = fire.rgb + bloom * bloom_strength;
    var out_rgb = tonemap_fire_linear(total_hdr);
    let out_alpha = clamp(fire.a, 0.0, 1.0);

    if (out_alpha < 1e-4 && max(out_rgb.r, max(out_rgb.g, out_rgb.b)) < 1e-4) {
        discard;
    }
    if (encode_srgb > 0.5) {
        out_rgb = linear_to_srgb(out_rgb);
    }
    return vec4<f32>(out_rgb, out_alpha);
}
