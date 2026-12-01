struct M3LightUniforms {
    shadow_color: vec4<f32>,
    ambient_color: vec4<f32>,
    sun_dir: vec4<f32>,
    sun_color: vec4<f32>,
    fill_dir: vec4<f32>,
    fill_color: vec4<f32>,
};

struct M3ModelUniforms {
    model_matrix: mat4x4<f32>,
    tint: vec4<f32>,
};

@group(1) @binding(0)
var t_diffuse: texture_2d<f32>;

@group(1) @binding(1)
var s_diffuse: sampler;

@group(2) @binding(0)
var<uniform> model: M3ModelUniforms;

@group(3) @binding(0)
var<uniform> m3_light: M3LightUniforms;

struct VertexInput {
    @location(0) position: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) uv: vec2<f32>,
    @location(3) alpha: f32,
};

struct VertexOutput {
    @builtin(position) clip_position: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) world_pos: vec3<f32>,
    @location(2) normal: vec3<f32>,
    @location(3) alpha: f32,
    @location(4) vertex_light: vec3<f32>,
};

@vertex
fn vs_main(in: VertexInput) -> VertexOutput {
    var out: VertexOutput;
    let world_pos4 = model.model_matrix * vec4<f32>(in.position, 1.0);
    out.clip_position = scene.view_proj * world_pos4;
    out.world_pos = world_pos4.xyz;
    let n_raw = (model.model_matrix * vec4<f32>(in.normal, 0.0)).xyz;
    let n_len = length(n_raw);
    var n = vec3<f32>(0.0, 1.0, 0.0);
    if (n_len > 1.0e-5) {
        n = n_raw / n_len;
    }
    out.normal = n;

    // The original engine evaluates directional and hemisphere lighting per vertex and
    // Gouraud-interpolates the clamped RGB color across each triangle.
    let hemi = clamp(0.5 + n.y * 0.5, 0.0, 1.0);
    let ndl1 = max(dot(n, m3_light.sun_dir.xyz), 0.0);
    let ndl2 = max(dot(n, m3_light.fill_dir.xyz), 0.0);
    out.vertex_light = clamp(
        m3_light.shadow_color.rgb
            + m3_light.ambient_color.rgb * hemi
            + m3_light.sun_color.rgb * ndl1
            + m3_light.fill_color.rgb * ndl2,
        vec3<f32>(0.0),
        vec3<f32>(1.0),
    );
    out.uv = in.uv;
    out.alpha = in.alpha;
    return out;
}

@fragment
fn fs_main(in: VertexOutput) -> @location(0) vec4<f32> {
    let tex = textureSample(t_diffuse, s_diffuse, in.uv);
    let alpha = tex.a * in.alpha * model.tint.a;
    if (alpha < 0.5) {
        discard;
    }

    var light_srgb = in.vertex_light;

    let count = min(scene.light_params.x, 16u);
    if (count > 0u) {
        let n = normalize(in.normal);
        for (var i = 0u; i < count; i++) {
            let lp = scene.lights[i].pos;
            if (lp.w > 0.001) {
                let to_light = lp.xyz - in.world_pos;
                let dist_sq = dot(to_light, to_light);
                if (dist_sq < lp.w * lp.w) {
                    let dist = sqrt(dist_sq);
                    let lc = scene.lights[i].color;
                    let atten = 1.0 - (dist / lp.w);
                    let ndl = max(dot(n, to_light / max(dist, 0.001)), 0.25);
                    light_srgb += lc.rgb * (lc.w * atten * ndl);
                }
            }
        }
    }

    let light_clamped = clamp(light_srgb, vec3<f32>(0.0), vec3<f32>(1.0));
    var color_srgb = tex.rgb * model.tint.rgb * light_clamped;
    let f = height_fog_factor(in.clip_position, in.world_pos);
    color_srgb = mix(scene.fog.rgb, color_srgb, f);
    return scene_out(vec4<f32>(srgb_to_linear(color_srgb), 1.0));
}
