use bytemuck::{Pod, Zeroable};
use mandrake_render::pipeline::RenderPipelineConfig;
use mandrake_render::{FOG_WGSL, SCENE_UNIFORMS_WGSL, scene_constants};

use crate::lpgr::LocalRng;
use crate::util::{DynamicVertexBuffer, upload_rgba_texture_array};

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct M3LightningDef {
    pub flags: u32,
    pub txst_tag: [u8; 4],
    pub dwell_time: i32,
    pub fade_time: i32,
    pub bolt_length: i32,
    pub branch_stack_index: i16,
    pub body_stack_index: i16,
    pub velocity: i16,
    pub branch_steps: i16,
    pub branch_steps_random: i16,
    pub branch_spread: u16,
    pub bolts: i16,
}

impl M3LightningDef {
    pub fn from_bytes(data: &[u8]) -> Option<Self> {
        if data.len() < 0x3a {
            return None;
        }
        let u32_at =
            |o: usize| u32::from_be_bytes([data[o], data[o + 1], data[o + 2], data[o + 3]]);
        let i32_at =
            |o: usize| i32::from_be_bytes([data[o], data[o + 1], data[o + 2], data[o + 3]]);
        let i16_at = |o: usize| i16::from_be_bytes([data[o], data[o + 1]]);
        let u16_at = |o: usize| u16::from_be_bytes([data[o], data[o + 1]]);
        Some(Self {
            flags: u32_at(0x00),
            txst_tag: [data[0x04], data[0x05], data[0x06], data[0x07]],
            dwell_time: i32_at(0x08),
            fade_time: i32_at(0x0c),
            bolt_length: i32_at(0x10),
            branch_stack_index: i16_at(0x14),
            body_stack_index: i16_at(0x16),
            velocity: i16_at(0x1a),
            branch_steps: i16_at(0x1e),
            branch_steps_random: i16_at(0x20),
            branch_spread: u16_at(0x26),
            bolts: i16_at(0x38),
        })
    }
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct M3LightningTextureSlot {
    pub layer: u32,
    pub aspect_shift: u32,
}

impl M3LightningTextureSlot {
    pub fn aspect_shift_for_dims(width: u32, height: u32) -> u32 {
        if height == 0 {
            return 0;
        }
        let mut shift = 0u32;
        while shift < 16 && (height << shift) < width {
            shift += 1;
        }
        shift
    }
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct M3LightningBoltDraw {
    pub def: M3LightningDef,
    pub body_slot: Option<M3LightningTextureSlot>,
    pub branch_slot: Option<M3LightningTextureSlot>,
    pub origin: [i32; 3],
    pub dest: [i32; 3],
    pub cp1: [i32; 3],
    pub cp2: [i32; 3],
    pub age: i32,
    pub state_ticks: i32,
    pub state: i16,
    pub segments: i16,
}

#[repr(C)]
#[derive(Copy, Clone, Debug, PartialEq, Pod, Zeroable)]
pub struct M3LightningVertex {
    pub position: [f32; 3],
    pub uv: [f32; 2],
    pub alpha: f32,
    pub layer: u32,
}

impl M3LightningVertex {
    pub fn desc() -> wgpu::VertexBufferLayout<'static> {
        wgpu::VertexBufferLayout {
            array_stride: std::mem::size_of::<Self>() as wgpu::BufferAddress,
            step_mode: wgpu::VertexStepMode::Vertex,
            attributes: &[
                wgpu::VertexAttribute {
                    offset: 0,
                    shader_location: 0,
                    format: wgpu::VertexFormat::Float32x3,
                },
                wgpu::VertexAttribute {
                    offset: 12,
                    shader_location: 1,
                    format: wgpu::VertexFormat::Float32x2,
                },
                wgpu::VertexAttribute {
                    offset: 20,
                    shader_location: 2,
                    format: wgpu::VertexFormat::Float32,
                },
                wgpu::VertexAttribute {
                    offset: 24,
                    shader_location: 3,
                    format: wgpu::VertexFormat::Uint32,
                },
            ],
        }
    }
}

fn distance_3d_fixed(a: [i32; 3], b: [i32; 3]) -> i32 {
    let dx = i64::from(b[0]) - i64::from(a[0]);
    let dy = i64::from(b[1]) - i64::from(a[1]);
    let dz = i64::from(b[2]) - i64::from(a[2]);
    let sum = (dx * dx + dy * dy + dz * dz) as f64;
    sum.sqrt() as i32
}

fn evaluate_bezier_param(t: i16, p0: i32, p1: i32, p2: i32, p3: i32) -> i32 {
    let tv = i32::from(t);
    let c3 = p1
        .wrapping_mul(3)
        .wrapping_sub(p0)
        .wrapping_sub(p2.wrapping_mul(3))
        .wrapping_add(p3);
    let c2 = p1
        .wrapping_mul(-2)
        .wrapping_add(p0)
        .wrapping_add(p2)
        .wrapping_mul(3);
    let c1 = p1.wrapping_sub(p0).wrapping_mul(3);
    p0.wrapping_add(
        (tv.wrapping_mul(
            ((c3.wrapping_mul(tv) >> 8).wrapping_add(c2))
                .wrapping_mul(tv)
                .wrapping_shr(8)
                .wrapping_add(c1),
        )) >> 8,
    )
}

fn evaluate_bezier_curve(
    t: i16,
    p0: [i32; 3],
    p1: [i32; 3],
    p2: [i32; 3],
    p3: [i32; 3],
) -> [i32; 3] {
    [
        evaluate_bezier_param(t, p0[0], p1[0], p2[0], p3[0]),
        evaluate_bezier_param(t, p0[1], p1[1], p2[1], p3[1]),
        evaluate_bezier_param(t, p0[2], p1[2], p2[2], p3[2]),
    ]
}

fn atan2_u16(dx: i32, dy: i32) -> u16 {
    let rad = (dy as f64).atan2(dx as f64);
    let turns = rad / std::f64::consts::TAU;
    (turns * 65536.0).round() as i32 as u16
}

fn fixed_to_world(half_w: f32, half_d: f32, p: [i32; 3]) -> [f32; 3] {
    [
        half_w - p[0] as f32 / 512.0,
        p[2] as f32 / 512.0,
        p[1] as f32 / 512.0 - half_d,
    ]
}

#[allow(clippy::too_many_arguments)]
fn push_segment_quad(
    vertices: &mut Vec<M3LightningVertex>,
    half_w: f32,
    half_d: f32,
    camera_pos: [f32; 3],
    start: [i32; 3],
    end: [i32; 3],
    slot: M3LightningTextureSlot,
    alpha: f32,
) {
    if alpha <= 0.0 {
        return;
    }
    let start_w = fixed_to_world(half_w, half_d, start);
    let end_w = fixed_to_world(half_w, half_d, end);
    let dir = [
        end_w[0] - start_w[0],
        end_w[1] - start_w[1],
        end_w[2] - start_w[2],
    ];
    let seg_len_sq = dir[0] * dir[0] + dir[1] * dir[1] + dir[2] * dir[2];
    if !seg_len_sq.is_finite() || seg_len_sq <= 1e-10 {
        return;
    }
    let seg_len = seg_len_sq.sqrt();
    let mid = [
        (start_w[0] + end_w[0]) * 0.5,
        (start_w[1] + end_w[1]) * 0.5,
        (start_w[2] + end_w[2]) * 0.5,
    ];
    let to_cam = [
        mid[0] - camera_pos[0],
        mid[1] - camera_pos[1],
        mid[2] - camera_pos[2],
    ];
    let cross = [
        dir[1] * to_cam[2] - dir[2] * to_cam[1],
        dir[2] * to_cam[0] - dir[0] * to_cam[2],
        dir[0] * to_cam[1] - dir[1] * to_cam[0],
    ];
    let cross_len_sq = cross[0] * cross[0] + cross[1] * cross[1] + cross[2] * cross[2];
    if !cross_len_sq.is_finite() || cross_len_sq <= 1e-12 {
        return;
    }
    let half_width = seg_len / (1u32 << slot.aspect_shift.min(16)) as f32;
    let scale = half_width / cross_len_sq.sqrt();
    let off = [cross[0] * scale, cross[1] * scale, cross[2] * scale];

    let v0 = M3LightningVertex {
        position: [end_w[0] + off[0], end_w[1] + off[1], end_w[2] + off[2]],
        uv: [0.0, 0.0],
        alpha,
        layer: slot.layer,
    };
    let v1 = M3LightningVertex {
        position: [
            start_w[0] + off[0],
            start_w[1] + off[1],
            start_w[2] + off[2],
        ],
        uv: [1.0, 0.0],
        alpha,
        layer: slot.layer,
    };
    let v2 = M3LightningVertex {
        position: [
            start_w[0] - off[0],
            start_w[1] - off[1],
            start_w[2] - off[2],
        ],
        uv: [1.0, 1.0],
        alpha,
        layer: slot.layer,
    };
    let v3 = M3LightningVertex {
        position: [end_w[0] - off[0], end_w[1] - off[1], end_w[2] - off[2]],
        uv: [0.0, 1.0],
        alpha,
        layer: slot.layer,
    };
    vertices.extend_from_slice(&[v0, v1, v2, v0, v2, v3]);
}

pub fn build_lightning_vertices(
    mesh_dims: (u16, u16),
    bolts: &[M3LightningBoltDraw],
    camera_pos: [f32; 3],
    rng: &mut LocalRng,
) -> Vec<M3LightningVertex> {
    let mut vertices = Vec::new();
    build_lightning_vertices_into(mesh_dims, bolts, camera_pos, rng, &mut vertices);
    vertices
}

pub fn build_lightning_vertices_into(
    mesh_dims: (u16, u16),
    bolts: &[M3LightningBoltDraw],
    camera_pos: [f32; 3],
    rng: &mut LocalRng,
    vertices: &mut Vec<M3LightningVertex>,
) {
    vertices.clear();
    if bolts.is_empty() || mesh_dims.0 == 0 || mesh_dims.1 == 0 {
        return;
    }
    let half_w = f32::from(mesh_dims.0) * 0.5;
    let half_d = f32::from(mesh_dims.1) * 0.5;

    for bolt in bolts {
        let segments = i32::from(bolt.segments);
        if segments <= 0 {
            continue;
        }
        let def = bolt.def;
        let head = i32::from(def.velocity).wrapping_mul(bolt.age);
        let length = distance_3d_fixed(bolt.origin, bolt.dest);
        let tail = if (def.flags & 1) != 0 {
            head.wrapping_sub(def.bolt_length)
        } else {
            0
        };
        let fade = if bolt.state == 2 && def.fade_time > 0 {
            (1.0 - bolt.state_ticks as f32 / def.fade_time as f32).clamp(0.0, 1.0)
        } else {
            1.0
        };
        if fade <= 0.0 {
            continue;
        }
        let axis = (0..3)
            .map(|i| bolt.dest[i].wrapping_sub(bolt.origin[i]).abs())
            .max()
            .unwrap_or(0);
        let range = ((axis << 8) / segments) / 0x180;
        let offset = -range / 2;

        for _ in 0..def.bolts.max(0) {
            let transparency = rng.next_u16();
            let alpha = ((transparency >> 8) as f32 / 255.0) * fade;
            let mut previous = bolt.origin;

            for i in 1..segments {
                let mut p = evaluate_bezier_curve(
                    ((i << 8) / segments) as i16,
                    bolt.origin,
                    bolt.cp1,
                    bolt.cp2,
                    bolt.dest,
                );
                for coord in &mut p {
                    let jitter = if range > 0 { rng.range_i32(range) } else { 0 };
                    *coord = coord.wrapping_add(jitter).wrapping_add(offset);
                }
                let d = distance_3d_fixed(bolt.origin, p);
                if tail < d && d < head {
                    if let Some(body_slot) = bolt.body_slot {
                        push_segment_quad(
                            vertices, half_w, half_d, camera_pos, previous, p, body_slot, alpha,
                        );
                    }
                    if (rng.next_u16() >> 14) == 0 {
                        let half_len = distance_3d_fixed(p, previous) / 2;
                        let mut facing = atan2_u16(p[0] - previous[0], p[1] - previous[1]);
                        let mut at = p;
                        let mut k = 0i32;
                        loop {
                            let mut steps = i32::from(def.branch_steps);
                            if def.branch_steps_random > 0 {
                                steps += rng.range_i32(i32::from(def.branch_steps_random));
                            }
                            if k >= steps {
                                break;
                            }
                            let spread = u32::from(def.branch_spread);
                            let turn = if spread * 2 != 0 {
                                (u32::from(rng.next_u16()) * (spread * 2)) >> 16
                            } else {
                                0
                            };
                            let angle = (turn + u32::from(facing)).wrapping_sub(spread) as u16;
                            let rad = f64::from(angle) * (std::f64::consts::TAU / 65536.0);
                            let next = [
                                at[0].wrapping_add((rad.cos() * f64::from(half_len)) as i32),
                                at[1].wrapping_add((rad.sin() * f64::from(half_len)) as i32),
                                at[2],
                            ];
                            if let Some(branch_slot) = bolt.branch_slot {
                                push_segment_quad(
                                    vertices,
                                    half_w,
                                    half_d,
                                    camera_pos,
                                    at,
                                    next,
                                    branch_slot,
                                    alpha,
                                );
                            }
                            facing = atan2_u16(next[0] - at[0], next[1] - at[1]);
                            at = next;
                            k += 1;
                        }
                    }
                }
                previous = p;
            }

            if tail < length
                && length < head
                && let Some(body_slot) = bolt.body_slot
            {
                push_segment_quad(
                    vertices, half_w, half_d, camera_pos, previous, bolt.dest, body_slot, alpha,
                );
            }
        }
    }
}

pub struct M3LightningRenderer {
    pub pipeline: wgpu::RenderPipeline,
    pub texture_bind_group: wgpu::BindGroup,
    vb: DynamicVertexBuffer<M3LightningVertex>,
}

impl M3LightningRenderer {
    pub fn shader_src() -> String {
        format!(
            "{}{}{}",
            SCENE_UNIFORMS_WGSL,
            include_str!("../shaders/m3_lightning.wgsl"),
            FOG_WGSL
        )
    }

    pub fn new(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        scene_bind_group_layout: &wgpu::BindGroupLayout,
        config: &RenderPipelineConfig,
        layers: &[(u32, u32, Vec<u8>)],
    ) -> Option<Self> {
        let (texture, _layer_count) =
            upload_rgba_texture_array(device, queue, "M3 Lightning Texture Array", layers)?;

        let view = texture.create_view(&wgpu::TextureViewDescriptor {
            dimension: Some(wgpu::TextureViewDimension::D2Array),
            ..Default::default()
        });
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("M3 Lightning Sampler"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });

        let texture_bind_group_layout =
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("M3 Lightning Texture Bind Group Layout"),
                entries: &[
                    wgpu::BindGroupLayoutEntry {
                        binding: 0,
                        visibility: wgpu::ShaderStages::FRAGMENT,
                        ty: wgpu::BindingType::Texture {
                            sample_type: wgpu::TextureSampleType::Float { filterable: true },
                            view_dimension: wgpu::TextureViewDimension::D2Array,
                            multisampled: false,
                        },
                        count: None,
                    },
                    wgpu::BindGroupLayoutEntry {
                        binding: 1,
                        visibility: wgpu::ShaderStages::FRAGMENT,
                        ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                        count: None,
                    },
                ],
            });

        let texture_bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("M3 Lightning Texture Bind Group"),
            layout: &texture_bind_group_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(&sampler),
                },
            ],
        });

        let shader_src = Self::shader_src();
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("M3 Lightning Shader"),
            source: wgpu::ShaderSource::Wgsl(shader_src.into()),
        });

        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("M3 Lightning Pipeline Layout"),
            bind_group_layouts: &[
                Some(scene_bind_group_layout),
                Some(&texture_bind_group_layout),
            ],
            immediate_size: 0,
        });

        let constants = scene_constants(config.target_format);
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("M3 Lightning Pipeline"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_main"),
                buffers: &[Some(M3LightningVertex::desc())],
                compilation_options: Default::default(),
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_main"),
                targets: &[Some(wgpu::ColorTargetState {
                    format: config.target_format,
                    blend: Some(wgpu::BlendState::ALPHA_BLENDING),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
                compilation_options: wgpu::PipelineCompilationOptions {
                    constants,
                    ..Default::default()
                },
            }),
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::TriangleList,
                strip_index_format: None,
                front_face: wgpu::FrontFace::Ccw,
                cull_mode: None,
                unclipped_depth: false,
                polygon_mode: wgpu::PolygonMode::Fill,
                conservative: false,
            },
            depth_stencil: config.depth_format.map(|format| wgpu::DepthStencilState {
                format,
                depth_write_enabled: Some(false),
                depth_compare: Some(wgpu::CompareFunction::LessEqual),
                stencil: wgpu::StencilState::default(),
                bias: wgpu::DepthBiasState::default(),
            }),
            multisample: wgpu::MultisampleState::default(),
            multiview_mask: None,
            cache: None,
        });

        Some(Self {
            pipeline,
            texture_bind_group,
            vb: DynamicVertexBuffer::new(),
        })
    }

    pub fn update(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        mesh_dims: (u16, u16),
        bolts: &[M3LightningBoltDraw],
        camera_pos: [f32; 3],
        rng: &mut LocalRng,
    ) {
        build_lightning_vertices_into(mesh_dims, bolts, camera_pos, rng, &mut self.vb.scratch);
        self.vb
            .upload_scratch(device, queue, "M3 Lightning Vertex Buffer", 128);
    }

    pub fn clear(&mut self) {
        self.vb.scratch.clear();
        self.vb.count = 0;
    }

    pub fn has_vertices(&self) -> bool {
        self.vb.count > 0 && self.vb.buffer.is_some()
    }

    pub fn draw<'a>(
        &'a self,
        pass: &mut wgpu::RenderPass<'a>,
        scene_bind_group: &'a wgpu::BindGroup,
    ) {
        let Some(buf) = self.vb.buffer.as_ref() else {
            return;
        };
        if self.vb.count == 0 {
            return;
        }
        pass.set_pipeline(&self.pipeline);
        pass.set_bind_group(0, scene_bind_group, &[]);
        pass.set_bind_group(1, &self.texture_bind_group, &[]);
        pass.set_vertex_buffer(0, buf.slice(..));
        pass.draw(0..self.vb.count, 0..1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_def() -> M3LightningDef {
        M3LightningDef {
            flags: 1,
            txst_tag: *b"ligh",
            dwell_time: 0,
            fade_time: 0,
            bolt_length: 2048,
            branch_stack_index: 1,
            body_stack_index: 0,
            velocity: 614,
            branch_steps: 2,
            branch_steps_random: 4,
            branch_spread: 0x31c7,
            bolts: 2,
        }
    }

    #[test]
    fn shader_wgsl_parses_and_validates() {
        let src = M3LightningRenderer::shader_src();
        let module = naga::front::wgsl::parse_str(&src).expect("parse m3_lightning.wgsl");
        let mut validator = naga::valid::Validator::new(
            naga::valid::ValidationFlags::all(),
            naga::valid::Capabilities::all(),
        );
        validator
            .validate(&module)
            .expect("validate m3_lightning.wgsl");
        let eps: Vec<&str> = module
            .entry_points
            .iter()
            .map(|e| e.name.as_str())
            .collect();
        for expected in ["vs_main", "fs_main"] {
            assert!(eps.contains(&expected), "missing entry point {expected}");
        }
        let body = include_str!("../shaders/m3_lightning.wgsl");
        assert!(
            !body.contains("scene_out("),
            "m3_lightning.wgsl must output display sRGB directly instead of scene_out()"
        );
    }

    #[test]
    fn aspect_shift_matches_power_of_two_ratios() {
        assert_eq!(M3LightningTextureSlot::aspect_shift_for_dims(64, 4), 4);
        assert_eq!(M3LightningTextureSlot::aspect_shift_for_dims(32, 8), 2);
        assert_eq!(M3LightningTextureSlot::aspect_shift_for_dims(16, 16), 0);
    }

    #[test]
    fn active_bolt_emits_body_and_branch_quads_and_retracks_past_tail() {
        let mesh_dims = (64, 64);
        let def = sample_def();
        let origin = [16 * 512, 16 * 512, 256];
        let dest = [20 * 512, 16 * 512, 256];
        let mut bolt = M3LightningBoltDraw {
            def,
            body_slot: Some(M3LightningTextureSlot {
                layer: 0,
                aspect_shift: 4,
            }),
            branch_slot: Some(M3LightningTextureSlot {
                layer: 1,
                aspect_shift: 2,
            }),
            origin,
            dest,
            cp1: [17 * 512, 16 * 512 + 256, 384],
            cp2: [19 * 512, 16 * 512 - 256, 384],
            age: 3,
            state_ticks: 3,
            state: 0,
            segments: 16,
        };
        let mut rng = LocalRng::new(0x1234_5678);
        let verts = build_lightning_vertices(mesh_dims, &[bolt], [0.0, 10.0, 10.0], &mut rng);
        assert!(!verts.is_empty(), "expected active bolt vertices");
        assert_eq!(verts.len() % 6, 0);
        assert!(verts.iter().any(|v| v.layer == 0), "expected body quads");
        assert!(verts.iter().any(|v| v.layer == 1), "expected branch quads");

        bolt.age = 20;
        let expired = build_lightning_vertices(mesh_dims, &[bolt], [0.0, 10.0, 10.0], &mut rng);
        assert!(
            expired.is_empty(),
            "bolt whose tail passed dest should emit zero vertices"
        );
    }

    #[test]
    fn fade_state_scales_alpha_to_zero() {
        let mesh_dims = (64, 64);
        let mut def = sample_def();
        def.flags = 0;
        def.fade_time = 10;
        let bolt = M3LightningBoltDraw {
            def,
            body_slot: Some(M3LightningTextureSlot {
                layer: 0,
                aspect_shift: 4,
            }),
            branch_slot: None,
            origin: [16 * 512, 16 * 512, 256],
            dest: [18 * 512, 16 * 512, 256],
            cp1: [17 * 512, 16 * 512, 256],
            cp2: [17 * 512, 16 * 512, 256],
            age: 5,
            state_ticks: 10,
            state: 2,
            segments: 8,
        };
        let mut rng = LocalRng::new(42);
        let verts = build_lightning_vertices(mesh_dims, &[bolt], [0.0, 10.0, 10.0], &mut rng);
        assert!(
            verts.is_empty(),
            "fully faded bolt in state 2 must emit zero vertices"
        );
    }
}
