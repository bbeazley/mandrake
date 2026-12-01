use bytemuck::{Pod, Zeroable};
use mandrake_render::mesh::TerrainMesh;
use mandrake_render::model::MODEL_TEXTURE_ANISOTROPY;
use mandrake_render::pipeline::RenderPipelineConfig;
use mandrake_render::{FOG_WGSL, SCENE_UNIFORMS_WGSL};
use mandrake_view::m3::{M3GlobalLight, M3WaterParams, M3WaterTexture};
use wgpu::util::DeviceExt;

use crate::util::{normalize_vec2, validate_rgba_texture};

const MAX_WATER_GRID_VERTICES: usize = 4_194_304;

#[repr(C)]
#[derive(Copy, Clone, Debug, PartialEq, Pod, Zeroable)]
pub struct M3WaterVertex {
    pub position: [f32; 3],
    pub cell_xy: [f32; 2],
    pub phys_height: f32,
}

impl M3WaterVertex {
    pub fn desc() -> wgpu::VertexBufferLayout<'static> {
        const ATTRS: [wgpu::VertexAttribute; 3] = wgpu::vertex_attr_array![
            0 => Float32x3,
            1 => Float32x2,
            2 => Float32,
        ];
        wgpu::VertexBufferLayout {
            array_stride: std::mem::size_of::<Self>() as wgpu::BufferAddress,
            step_mode: wgpu::VertexStepMode::Vertex,
            attributes: &ATTRS,
        }
    }
}

#[repr(C)]
#[derive(Copy, Clone, Debug, PartialEq, Pod, Zeroable)]
pub struct M3WaterUniforms {
    pub sun_dir_time: [f32; 4],
    pub sun_color_flags: [f32; 4],
    pub depth_params: [f32; 4],
    pub spec_params: [f32; 4],
    pub layer_scale_scroll: [[f32; 4]; 4],
    pub layer_wobble: [[f32; 4]; 4],
}

pub struct M3WaterRenderer {
    pub pipeline: wgpu::RenderPipeline,
    pub texture_bind_group: wgpu::BindGroup,
    pub uniform_buffer: wgpu::Buffer,
    pub uniform_bind_group: wgpu::BindGroup,
    pub vertex_buffer: wgpu::Buffer,
    pub index_buffer: wgpu::Buffer,
    pub num_indices: u32,
    uniforms: M3WaterUniforms,
}

impl M3WaterRenderer {
    pub fn shader_src() -> String {
        format!(
            "{}{}{}",
            SCENE_UNIFORMS_WGSL,
            include_str!("../shaders/m3_water.wgsl"),
            FOG_WGSL
        )
    }

    fn create_unorm_texture_view(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        label: &str,
        width: u32,
        height: u32,
        rgba: &[u8],
    ) -> wgpu::TextureView {
        let fallback = [0u8, 0, 0, 255];
        let (w, h, pixels) = if validate_rgba_texture(device, width, height, rgba) {
            (width, height, rgba)
        } else {
            (1u32, 1u32, &fallback[..])
        };
        let size = wgpu::Extent3d {
            width: w,
            height: h,
            depth_or_array_layers: 1,
        };
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some(label),
            size,
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            // Water layers are composited in sRGB space before converting to linear output.
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &texture,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            pixels,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(size.width * 4),
                rows_per_image: Some(size.height),
            },
            size,
        );
        texture.create_view(&wgpu::TextureViewDescriptor::default())
    }

    pub(crate) fn build_water_geometry(
        mesh: &mandrake_tag::MeshTag,
    ) -> (Vec<M3WaterVertex>, Vec<u32>) {
        let cw = usize::from(mesh.cell_width);
        let ch = usize::from(mesh.cell_height);
        if cw == 0 || ch == 0 {
            return (Vec::new(), Vec::new());
        }
        let Some(cell_count) = cw.checked_mul(ch) else {
            return (Vec::new(), Vec::new());
        };
        if mesh.cells.len() < cell_count {
            return (Vec::new(), Vec::new());
        }
        let Some(vw) = cw.checked_add(1) else {
            return (Vec::new(), Vec::new());
        };
        let Some(vh) = ch.checked_add(1) else {
            return (Vec::new(), Vec::new());
        };
        let Some(grid_verts) = vw.checked_mul(vh) else {
            return (Vec::new(), Vec::new());
        };
        if grid_verts > MAX_WATER_GRID_VERTICES {
            return (Vec::new(), Vec::new());
        }

        let half_w = cw as f32 * 0.5;
        let half_d = ch as f32 * 0.5;

        let mut vert_map = vec![u32::MAX; grid_verts];
        let mut vertices = Vec::new();
        let mut indices = Vec::new();

        let mut corner_vertex = |c: usize, r: usize| -> Option<u32> {
            let slot = r * vw + c;
            let existing = vert_map[slot];
            if existing != u32::MAX {
                return Some(existing);
            }
            let idx = u32::try_from(vertices.len()).ok()?;
            if idx == u32::MAX {
                return None;
            }
            let cell = mesh
                .cell_at(c.min(cw - 1), r.min(ch - 1))
                .copied()
                .unwrap_or_default();
            vertices.push(M3WaterVertex {
                position: [
                    half_w - c as f32,
                    f32::from(cell.media_height) / 512.0,
                    r as f32 - half_d,
                ],
                cell_xy: [c as f32, r as f32],
                phys_height: f32::from(cell.physical_height) / 512.0,
            });
            vert_map[slot] = idx;
            Some(idx)
        };

        for r in 0..ch {
            for c in 0..cw {
                let Some(cell) = mesh.cell_at(c, r) else {
                    continue;
                };
                if (cell.flags & 0x4000) != 0 || (cell.flags & 0x1800) == 0 {
                    continue;
                }
                let (Some(v00), Some(v10), Some(v01), Some(v11)) = (
                    corner_vertex(c, r),
                    corner_vertex(c + 1, r),
                    corner_vertex(c, r + 1),
                    corner_vertex(c + 1, r + 1),
                ) else {
                    break;
                };
                if ((c ^ r) & 1) == 0 {
                    indices.extend_from_slice(&[v00, v01, v11, v00, v11, v10]);
                } else {
                    indices.extend_from_slice(&[v01, v00, v10, v01, v10, v11]);
                }
            }
        }

        (vertices, indices)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn new(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        scene_bind_group_layout: &wgpu::BindGroupLayout,
        config: &RenderPipelineConfig,
        mesh: &mandrake_tag::MeshTag,
        light: &M3GlobalLight,
        params: &M3WaterParams,
        textures: &[Option<M3WaterTexture>; 4],
    ) -> Self {
        let tex_entry = |binding: u32| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Texture {
                sample_type: wgpu::TextureSampleType::Float { filterable: true },
                view_dimension: wgpu::TextureViewDimension::D2,
                multisampled: false,
            },
            count: None,
        };
        let texture_bind_group_layout =
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("M3 Water Texture Bind Group Layout"),
                entries: &[
                    tex_entry(0),
                    tex_entry(1),
                    tex_entry(2),
                    tex_entry(3),
                    wgpu::BindGroupLayoutEntry {
                        binding: 4,
                        visibility: wgpu::ShaderStages::FRAGMENT,
                        ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                        count: None,
                    },
                ],
            });

        let uniform_bind_group_layout =
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("M3 Water Uniform Bind Group Layout"),
                entries: &[wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::VERTEX | wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                }],
            });

        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("M3 Water Sampler"),
            address_mode_u: wgpu::AddressMode::Repeat,
            address_mode_v: wgpu::AddressMode::Repeat,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Linear,
            anisotropy_clamp: MODEL_TEXTURE_ANISOTROPY,
            ..Default::default()
        });

        let black = [0u8, 0, 0, 255];
        let upload_layer = |slot: Option<&M3WaterTexture>, label: &str| {
            if let Some(t) = slot {
                Self::create_unorm_texture_view(device, queue, label, t.width, t.height, &t.rgba)
            } else {
                Self::create_unorm_texture_view(device, queue, label, 1, 1, &black)
            }
        };
        let v_base0 = upload_layer(textures[0].as_ref(), "M3 Water Base 0");
        let v_base1 = upload_layer(textures[1].as_ref(), "M3 Water Base 1");
        let v_spec0 = upload_layer(textures[2].as_ref(), "M3 Water Spec 0");
        let v_spec1_owned = textures[3].as_ref().map(|t| {
            Self::create_unorm_texture_view(
                device,
                queue,
                "M3 Water Spec 1",
                t.width,
                t.height,
                &t.rgba,
            )
        });
        let v_spec1 = v_spec1_owned.as_ref().unwrap_or(&v_spec0);

        let texture_bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("M3 Water Texture Bind Group"),
            layout: &texture_bind_group_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&v_base0),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(&v_base1),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::TextureView(&v_spec0),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: wgpu::BindingResource::TextureView(v_spec1),
                },
                wgpu::BindGroupEntry {
                    binding: 4,
                    resource: wgpu::BindingResource::Sampler(&sampler),
                },
            ],
        });

        let has_base1 = if textures[1].is_some() { 1.0 } else { 0.0 };
        let has_spec = if textures[2].is_some() { 1.0 } else { 0.0 };
        let sun_xz = normalize_vec2([light.sun_dir[0], light.sun_dir[2]], [1.0, 0.0]);
        let uniforms = M3WaterUniforms {
            sun_dir_time: [sun_xz[0], light.sun_dir[1], sun_xz[1], 0.0],
            sun_color_flags: [
                light.sun_color[0],
                light.sun_color[1],
                light.sun_color[2],
                has_spec,
            ],
            depth_params: [
                params.min_alpha,
                params.max_alpha,
                params.max_depth_cells,
                has_base1,
            ],
            spec_params: [params.spec_min, params.spec_max, 0.0, 0.0],
            layer_scale_scroll: params
                .layers
                .map(|l| [l.scale_u, l.scale_v, l.scroll_u_speed, l.scroll_v_speed]),
            layer_wobble: params
                .layers
                .map(|l| [l.seed, l.wobble_amp, l.wobble_speed, 0.0]),
        };
        let uniform_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("M3 Water Uniform Buffer"),
            contents: bytemuck::bytes_of(&uniforms),
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        });
        let uniform_bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("M3 Water Uniform Bind Group"),
            layout: &uniform_bind_group_layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: uniform_buffer.as_entire_binding(),
            }],
        });

        let (vertices, indices) = Self::build_water_geometry(mesh);
        let vertex_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("M3 Water Vertex Buffer"),
            contents: bytemuck::cast_slice(&vertices),
            usage: wgpu::BufferUsages::VERTEX,
        });
        let index_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("M3 Water Index Buffer"),
            contents: bytemuck::cast_slice(&indices),
            usage: wgpu::BufferUsages::INDEX,
        });

        let shader_src = Self::shader_src();
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("M3 Water Shader"),
            source: wgpu::ShaderSource::Wgsl(shader_src.into()),
        });

        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("M3 Water Pipeline Layout"),
            bind_group_layouts: &[
                Some(scene_bind_group_layout),
                Some(&texture_bind_group_layout),
                Some(&uniform_bind_group_layout),
            ],
            immediate_size: 0,
        });

        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("M3 Water Pipeline"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_main"),
                buffers: &[Some(M3WaterVertex::desc())],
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
                compilation_options: Default::default(),
            }),
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::TriangleList,
                strip_index_format: None,
                front_face: wgpu::FrontFace::Ccw,
                cull_mode: None,
                polygon_mode: wgpu::PolygonMode::Fill,
                unclipped_depth: false,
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

        Self {
            pipeline,
            texture_bind_group,
            uniform_buffer,
            uniform_bind_group,
            vertex_buffer,
            index_buffer,
            num_indices: indices.len() as u32,
            uniforms,
        }
    }

    pub fn update_time(&mut self, queue: &wgpu::Queue, time_seconds: f32) {
        self.uniforms.sun_dir_time[3] = time_seconds;
        queue.write_buffer(&self.uniform_buffer, 0, bytemuck::bytes_of(&self.uniforms));
    }

    pub fn create_lowered_terrain_buffer(
        device: &wgpu::Device,
        terrain_mesh: &TerrainMesh,
        mesh: &mandrake_tag::MeshTag,
    ) -> wgpu::Buffer {
        let lowered = terrain_mesh.lowered_vertices(mesh);
        device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("M3 Lowered Terrain Vertex Buffer"),
            contents: bytemuck::cast_slice(&lowered),
            usage: wgpu::BufferUsages::VERTEX,
        })
    }

    pub fn draw<'a>(
        &'a self,
        pass: &mut wgpu::RenderPass<'a>,
        scene_bind_group: &'a wgpu::BindGroup,
    ) {
        if self.num_indices == 0 {
            return;
        }
        pass.set_pipeline(&self.pipeline);
        pass.set_bind_group(0, scene_bind_group, &[]);
        pass.set_bind_group(1, &self.texture_bind_group, &[]);
        pass.set_bind_group(2, &self.uniform_bind_group, &[]);
        pass.set_vertex_buffer(0, self.vertex_buffer.slice(..));
        pass.set_index_buffer(self.index_buffer.slice(..), wgpu::IndexFormat::Uint32);
        pass.draw_indexed(0..self.num_indices, 0, 0..1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mandrake_tag::m3::M3MeshTag;

    fn minimal_mesh(w: u16, h: u16, cell_count: usize) -> mandrake_tag::MeshTag {
        let mut raw = vec![0u8; M3MeshTag::HEADER_SIZE + 1024 * 32];
        raw[0x08..0x0a].copy_from_slice(&1u16.to_be_bytes());
        raw[0x0a..0x0c].copy_from_slice(&1u16.to_be_bytes());
        raw[0x18..0x1c].copy_from_slice(&(M3MeshTag::HEADER_SIZE as u32).to_be_bytes());
        raw[0x1c..0x20].copy_from_slice(&((1024 * 32) as u32).to_be_bytes());
        let mut mesh = M3MeshTag::from_bytes(&raw)
            .expect("valid minimal M3 mesh")
            .mesh;
        mesh.cell_width = w;
        mesh.cell_height = h;
        mesh.cells.truncate(cell_count);
        mesh
    }

    #[test]
    fn m3_water_wgsl_parses_cleanly() {
        let water_src = M3WaterRenderer::shader_src();
        let water = naga::front::wgsl::parse_str(&water_src);
        assert!(
            water.is_ok(),
            "M3 water WGSL parse failed: {:?}",
            water.err()
        );
    }

    #[test]
    fn build_water_geometry_rejects_oversized_and_truncated_meshes() {
        let huge = minimal_mesh(u16::MAX, u16::MAX, 0);
        let (v, i) = M3WaterRenderer::build_water_geometry(&huge);
        assert!(v.is_empty() && i.is_empty());

        let zero = minimal_mesh(0, 16, 0);
        let (v, i) = M3WaterRenderer::build_water_geometry(&zero);
        assert!(v.is_empty() && i.is_empty());

        let truncated = minimal_mesh(16, 16, 4);
        let (v, i) = M3WaterRenderer::build_water_geometry(&truncated);
        assert!(v.is_empty() && i.is_empty());
    }
}
