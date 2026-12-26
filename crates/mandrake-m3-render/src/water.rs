use bytemuck::{Pod, Zeroable};
use mandrake_render::mesh::TerrainMesh;
use mandrake_render::model::MODEL_TEXTURE_ANISOTROPY;
use mandrake_render::pipeline::RenderPipelineConfig;
use mandrake_render::{FOG_WGSL, SCENE_UNIFORMS_WGSL};
use mandrake_view::m3::{M3GlobalLight, M3WaterParams, M3WaterTexture};
use wgpu::util::DeviceExt;

use crate::util::{normalize_vec2, validate_rgba_texture};

const MAX_WATER_GRID_VERTICES: usize = 4_194_304;

pub fn m3_cell_render_height(cell: &mandrake_tag::Myth2Cell) -> i32 {
    i32::from(cell.physical_height) + i32::from(cell.model_index) + 1
}

pub fn apply_m3_render_heights(
    vertices: &mut [mandrake_render::TerrainVertex],
    mesh: &mandrake_tag::MeshTag,
) {
    let cw = usize::from(mesh.cell_width);
    let ch = usize::from(mesh.cell_height);
    if cw == 0 || ch == 0 {
        return;
    }
    let Some(cell_count) = cw.checked_mul(ch) else {
        return;
    };
    if mesh.cells.len() < cell_count {
        return;
    }
    let vw = cw + 1;
    let vh = ch + 1;
    if vertices.len() == vw * vh {
        for (i, v) in vertices.iter_mut().enumerate() {
            let c = (i % vw).min(cw - 1);
            let r = (i / vw).min(ch - 1);
            if let Some(cell) = mesh.cell_at(c, r) {
                v.position[1] = m3_cell_render_height(cell) as f32 / 512.0;
            }
        }
        return;
    }
    let half_w = cw as f32 * 0.5;
    let half_d = ch as f32 * 0.5;
    let max_c = (cw - 1) as isize;
    let max_r = (ch - 1) as isize;
    for v in vertices.iter_mut() {
        let col = half_w - v.position[0];
        let row = v.position[2] + half_d;
        let c0 = (col.floor() as isize).clamp(0, max_c) as usize;
        let c1 = (col.ceil() as isize).clamp(0, max_c) as usize;
        let r0 = (row.floor() as isize).clamp(0, max_r) as usize;
        let r1 = (row.ceil() as isize).clamp(0, max_r) as usize;
        let h0 = mesh.cell_at(c0, r0).map_or(0, m3_cell_render_height) as f32;
        let h1 = mesh.cell_at(c1, r1).map_or(0, m3_cell_render_height) as f32;
        v.position[1] = (h0 + h1) * 0.5 / 512.0;
    }
}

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

fn apply_light_to_water_uniforms(uniforms: &mut M3WaterUniforms, light: &M3GlobalLight) {
    let sun_xz = normalize_vec2([light.sun_dir[0], light.sun_dir[2]], [1.0, 0.0]);
    uniforms.sun_dir_time[0] = sun_xz[0];
    uniforms.sun_dir_time[1] = light.sun_dir[1];
    uniforms.sun_dir_time[2] = sun_xz[1];
    uniforms.sun_color_flags[0] = light.sun_color[0];
    uniforms.sun_color_flags[1] = light.sun_color[1];
    uniforms.sun_color_flags[2] = light.sun_color[2];
}

pub struct M3WaterRenderer {
    pub pipeline: wgpu::RenderPipeline,
    pub texture_bind_group: wgpu::BindGroup,
    pub uniform_buffer: wgpu::Buffer,
    pub uniform_bind_group: wgpu::BindGroup,
    pub vertex_buffer: wgpu::Buffer,
    pub index_buffer: wgpu::Buffer,
    pub num_indices: u32,
    textures: Vec<wgpu::Texture>,
    uniforms: M3WaterUniforms,
    water_vertices: Vec<M3WaterVertex>,
    vert_map: Vec<u32>,
}

impl Drop for M3WaterRenderer {
    fn drop(&mut self) {
        for tex in &self.textures {
            tex.destroy();
        }
        self.uniform_buffer.destroy();
        self.vertex_buffer.destroy();
        self.index_buffer.destroy();
    }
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

    fn create_unorm_texture(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        label: &str,
        width: u32,
        height: u32,
        rgba: &[u8],
    ) -> (wgpu::Texture, wgpu::TextureView) {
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
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        (texture, view)
    }

    #[cfg(test)]
    pub(crate) fn build_water_geometry(
        mesh: &mandrake_tag::MeshTag,
    ) -> (Vec<M3WaterVertex>, Vec<u32>) {
        let (vertices, indices, _) = Self::build_water_geometry_with_map(mesh);
        (vertices, indices)
    }

    fn build_water_geometry_with_map(
        mesh: &mandrake_tag::MeshTag,
    ) -> (Vec<M3WaterVertex>, Vec<u32>, Vec<u32>) {
        let cw = usize::from(mesh.cell_width);
        let ch = usize::from(mesh.cell_height);
        if cw == 0 || ch == 0 {
            return (Vec::new(), Vec::new(), Vec::new());
        }
        let Some(cell_count) = cw.checked_mul(ch) else {
            return (Vec::new(), Vec::new(), Vec::new());
        };
        if mesh.cells.len() < cell_count {
            return (Vec::new(), Vec::new(), Vec::new());
        }
        let Some(vw) = cw.checked_add(1) else {
            return (Vec::new(), Vec::new(), Vec::new());
        };
        let Some(vh) = ch.checked_add(1) else {
            return (Vec::new(), Vec::new(), Vec::new());
        };
        let Some(grid_verts) = vw.checked_mul(vh) else {
            return (Vec::new(), Vec::new(), Vec::new());
        };
        if grid_verts > MAX_WATER_GRID_VERTICES {
            return (Vec::new(), Vec::new(), Vec::new());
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
                phys_height: m3_cell_render_height(&cell) as f32 / 512.0,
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

        (vertices, indices, vert_map)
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
        let mut owned_textures = Vec::with_capacity(4);
        let mut upload_layer = |slot: Option<&M3WaterTexture>, label: &str| {
            let (tex, view) = if let Some(t) = slot {
                Self::create_unorm_texture(device, queue, label, t.width, t.height, &t.rgba)
            } else {
                Self::create_unorm_texture(device, queue, label, 1, 1, &black)
            };
            owned_textures.push(tex);
            view
        };
        let v_base0 = upload_layer(textures[0].as_ref(), "M3 Water Base 0");
        let v_base1 = upload_layer(textures[1].as_ref(), "M3 Water Base 1");
        let v_spec0 = upload_layer(textures[2].as_ref(), "M3 Water Spec 0");
        let v_spec1_owned = textures[3].as_ref().map(|t| {
            let (tex, view) = Self::create_unorm_texture(
                device,
                queue,
                "M3 Water Spec 1",
                t.width,
                t.height,
                &t.rgba,
            );
            owned_textures.push(tex);
            view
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

        let (vertices, indices, vert_map) = Self::build_water_geometry_with_map(mesh);
        let vertex_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("M3 Water Vertex Buffer"),
            contents: bytemuck::cast_slice(&vertices),
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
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
            textures: owned_textures,
            uniforms,
            water_vertices: vertices,
            vert_map,
        }
    }

    pub fn update_time(&mut self, queue: &wgpu::Queue, time_seconds: f32) {
        self.uniforms.sun_dir_time[3] = time_seconds;
        queue.write_buffer(&self.uniform_buffer, 0, bytemuck::bytes_of(&self.uniforms));
    }

    pub fn update_light(&mut self, queue: &wgpu::Queue, light: &M3GlobalLight) {
        apply_light_to_water_uniforms(&mut self.uniforms, light);
        queue.write_buffer(&self.uniform_buffer, 0, bytemuck::bytes_of(&self.uniforms));
    }

    pub fn uniforms(&self) -> M3WaterUniforms {
        self.uniforms
    }

    pub fn patch_ripple_heights(
        &mut self,
        queue: &wgpu::Queue,
        mesh: &mandrake_tag::MeshTag,
        cell_updates: &[(usize, i32, i16)],
    ) {
        let cw = usize::from(mesh.cell_width);
        let ch = usize::from(mesh.cell_height);
        if cw == 0 || ch == 0 || self.water_vertices.is_empty() || cell_updates.is_empty() {
            return;
        }
        let vw = cw + 1;
        let mut min_v = usize::MAX;
        let mut max_v = 0usize;
        let mut update_corner = |vc: usize, vr: usize, render_h: i32, media_h: i16| {
            let slot = vr * vw + vc;
            if let Some(&mapped) = self.vert_map.get(slot)
                && mapped != u32::MAX
            {
                let vi = mapped as usize;
                if let Some(v) = self.water_vertices.get_mut(vi) {
                    let new_y = f32::from(media_h) / 512.0;
                    let new_phys = render_h as f32 / 512.0;
                    if (v.position[1] - new_y).abs() > 1e-6
                        || (v.phys_height - new_phys).abs() > 1e-6
                    {
                        v.position[1] = new_y;
                        v.phys_height = new_phys;
                        min_v = min_v.min(vi);
                        max_v = max_v.max(vi);
                    }
                }
            }
        };
        for &(cell_idx, render_h, media_h) in cell_updates {
            if cell_idx >= mesh.cells.len() {
                continue;
            }
            let c = cell_idx % cw;
            let r = cell_idx / cw;
            update_corner(c, r, render_h, media_h);
            if c + 1 == cw {
                update_corner(cw, r, render_h, media_h);
            }
            if r + 1 == ch {
                update_corner(c, ch, render_h, media_h);
            }
            if c + 1 == cw && r + 1 == ch {
                update_corner(cw, ch, render_h, media_h);
            }
        }
        if min_v <= max_v {
            let byte_offset = (min_v * std::mem::size_of::<M3WaterVertex>()) as u64;
            queue.write_buffer(
                &self.vertex_buffer,
                byte_offset,
                bytemuck::cast_slice(&self.water_vertices[min_v..=max_v]),
            );
        }
    }

    pub fn mesh_has_render_height_offsets(mesh: &mandrake_tag::MeshTag) -> bool {
        mesh.cells.iter().any(|cell| cell.model_index != -1)
    }

    pub fn build_lowered_terrain_vertices(
        terrain_mesh: &TerrainMesh,
        mesh: &mandrake_tag::MeshTag,
    ) -> Vec<mandrake_render::TerrainVertex> {
        let mut lowered = terrain_mesh.lowered_vertices(mesh);
        apply_m3_render_heights(&mut lowered, mesh);
        lowered
    }

    pub fn create_lowered_terrain_buffer_from_vertices(
        device: &wgpu::Device,
        vertices: &[mandrake_render::TerrainVertex],
    ) -> wgpu::Buffer {
        device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("M3 Lowered Terrain Vertex Buffer"),
            contents: bytemuck::cast_slice(vertices),
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
        })
    }

    pub fn create_lowered_terrain_buffer(
        device: &wgpu::Device,
        terrain_mesh: &TerrainMesh,
        mesh: &mandrake_tag::MeshTag,
    ) -> wgpu::Buffer {
        let lowered = Self::build_lowered_terrain_vertices(terrain_mesh, mesh);
        Self::create_lowered_terrain_buffer_from_vertices(device, &lowered)
    }

    pub fn patch_terrain_ripple_heights(
        vertices: &mut [mandrake_render::TerrainVertex],
        mesh: &mandrake_tag::MeshTag,
        cell_updates: &[(usize, i32, i16)],
    ) -> Option<(usize, usize)> {
        let cw = usize::from(mesh.cell_width);
        let ch = usize::from(mesh.cell_height);
        if cw == 0 || ch == 0 || cell_updates.is_empty() {
            return None;
        }
        let vw = cw + 1;
        let vh = ch + 1;
        if vertices.len() != vw * vh {
            return None;
        }
        let mut min_r = usize::MAX;
        let mut max_r = 0usize;
        let mut min_c = usize::MAX;
        let mut max_c = 0usize;
        let mut changed = false;

        for &(cell_idx, render_h, _media_h) in cell_updates {
            if cell_idx >= mesh.cells.len() {
                continue;
            }
            let c = cell_idx % cw;
            let r = cell_idx / cw;
            let new_y = render_h as f32 / 512.0;
            let mut set_v = |vc: usize, vr: usize| {
                let vi = vr * vw + vc;
                if (vertices[vi].position[1] - new_y).abs() > 1e-6 {
                    vertices[vi].position[1] = new_y;
                    changed = true;
                    min_c = min_c.min(vc);
                    max_c = max_c.max(vc);
                    min_r = min_r.min(vr);
                    max_r = max_r.max(vr);
                }
            };
            set_v(c, r);
            if c + 1 == cw {
                set_v(cw, r);
            }
            if r + 1 == ch {
                set_v(c, ch);
            }
            if c + 1 == cw && r + 1 == ch {
                set_v(cw, ch);
            }
        }
        if !changed {
            return None;
        }
        Some((min_r * vw + min_c, max_r * vw + max_c))
    }

    pub fn upload_terrain_ripple_slice(
        queue: &wgpu::Queue,
        buffer: &wgpu::Buffer,
        vertices: &[mandrake_render::TerrainVertex],
        start: usize,
        end: usize,
    ) {
        if start > end || end >= vertices.len() {
            return;
        }
        let byte_offset = (start * std::mem::size_of::<mandrake_render::TerrainVertex>()) as u64;
        queue.write_buffer(
            buffer,
            byte_offset,
            bytemuck::cast_slice(&vertices[start..=end]),
        );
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

    #[test]
    fn m3_cell_render_height_adds_signed_offset_plus_one() {
        let mut cell = mandrake_tag::Myth2Cell {
            physical_height: 128,
            model_index: -1,
            ..Default::default()
        };
        assert_eq!(m3_cell_render_height(&cell), 128);

        cell.model_index = -1956;
        assert_eq!(m3_cell_render_height(&cell), -1827);

        cell.model_index = 255;
        assert_eq!(m3_cell_render_height(&cell), 384);
    }

    #[test]
    fn apply_m3_render_heights_lowers_bridge_riverbed_cells() {
        let mut mesh = minimal_mesh(2, 2, 4);
        for cell in &mut mesh.cells {
            cell.physical_height = 512;
            cell.model_index = -1;
        }
        mesh.cells[0].physical_height = 128;
        mesh.cells[0].model_index = -1956;

        let mut verts = Vec::new();
        for r in 0..=2 {
            for c in 0..=2 {
                verts.push(mandrake_render::TerrainVertex {
                    position: [1.0 - c as f32, 0.0, r as f32 - 1.0],
                    uv: [0.0, 0.0],
                    cell_flags: 0,
                });
            }
        }
        apply_m3_render_heights(&mut verts, &mesh);

        assert!((verts[0].position[1] - (-1827.0 / 512.0)).abs() < 1e-5);
        assert!((verts[1].position[1] - 1.0).abs() < 1e-5);

        let mut midpoint = [mandrake_render::TerrainVertex {
            position: [0.5, 0.0, -1.0],
            uv: [0.0, 0.0],
            cell_flags: 0,
        }];
        apply_m3_render_heights(&mut midpoint, &mesh);
        let expected_mid = ((-1827.0 + 512.0) * 0.5) / 512.0;
        assert!((midpoint[0].position[1] - expected_mid).abs() < 1e-5);
    }

    #[test]
    fn patch_terrain_ripple_heights_updates_target_vertices_and_returns_dirty_span() {
        let mut mesh = minimal_mesh(2, 2, 4);
        for cell in &mut mesh.cells {
            cell.physical_height = 512;
            cell.model_index = -1;
        }
        let mut verts = Vec::new();
        for r in 0..=2 {
            for c in 0..=2 {
                verts.push(mandrake_render::TerrainVertex {
                    position: [1.0 - c as f32, 0.0, r as f32 - 1.0],
                    uv: [0.0, 0.0],
                    cell_flags: 0,
                });
            }
        }
        apply_m3_render_heights(&mut verts, &mesh);

        let unchanged =
            M3WaterRenderer::patch_terrain_ripple_heights(&mut verts, &mesh, &[(0, 512, 0)]);
        assert_eq!(unchanged, None);

        let span =
            M3WaterRenderer::patch_terrain_ripple_heights(&mut verts, &mesh, &[(3, 1024, 0)]);
        assert_eq!(span, Some((4, 8)));
        assert!((verts[4].position[1] - 2.0).abs() < 1e-5);
        assert!((verts[8].position[1] - 2.0).abs() < 1e-5);
        assert!((verts[0].position[1] - 1.0).abs() < 1e-5);
    }

    #[test]
    fn patch_terrain_ripple_heights_uses_live_render_height_not_stale_model_index() {
        let mut mesh = minimal_mesh(2, 2, 4);
        for cell in &mut mesh.cells {
            cell.physical_height = 512;
            cell.model_index = -1;
        }
        mesh.cells[0].physical_height = 1305;
        mesh.cells[0].model_index = -2330;

        let mut verts = Vec::new();
        for r in 0..=2 {
            for c in 0..=2 {
                verts.push(mandrake_render::TerrainVertex {
                    position: [1.0 - c as f32, 0.0, r as f32 - 1.0],
                    uv: [0.0, 0.0],
                    cell_flags: 0,
                });
            }
        }
        apply_m3_render_heights(&mut verts, &mesh);
        assert!((verts[0].position[1] - (-2.0)).abs() < 1e-5);

        let unchanged =
            M3WaterRenderer::patch_terrain_ripple_heights(&mut verts, &mesh, &[(0, -1024, -1152)]);
        assert_eq!(unchanged, None);
        assert!((verts[0].position[1] - (-2.0)).abs() < 1e-5);

        let rippled =
            M3WaterRenderer::patch_terrain_ripple_heights(&mut verts, &mesh, &[(0, -1280, -1152)]);
        assert_eq!(rippled, Some((0, 0)));
        assert!((verts[0].position[1] - (-2.5)).abs() < 1e-5);
    }

    #[test]
    fn build_water_geometry_uses_render_height_for_optical_depth() {
        let mut mesh = minimal_mesh(2, 2, 4);
        for cell in &mut mesh.cells {
            cell.physical_height = 128;
            cell.media_height = -672;
            cell.model_index = -1956;
            cell.flags = 0x3d66;
        }
        let (verts, indices) = M3WaterRenderer::build_water_geometry(&mesh);
        assert!(!verts.is_empty());
        assert!(!indices.is_empty());
        for v in &verts {
            assert!((v.position[1] - (-672.0 / 512.0)).abs() < 1e-5);
            assert!((v.phys_height - (-1827.0 / 512.0)).abs() < 1e-5);
            assert!(v.position[1] > v.phys_height);
        }
    }

    #[test]
    fn mesh_has_render_height_offsets_detects_non_sentinel_cells() {
        let mut mesh = minimal_mesh(2, 2, 4);
        for cell in &mut mesh.cells {
            cell.model_index = -1;
        }
        assert!(!M3WaterRenderer::mesh_has_render_height_offsets(&mesh));

        mesh.cells[2].model_index = -512;
        assert!(M3WaterRenderer::mesh_has_render_height_offsets(&mesh));
    }

    #[test]
    fn apply_light_to_water_uniforms_updates_sun_and_preserves_time_and_flags() {
        let mut uniforms = M3WaterUniforms {
            sun_dir_time: [1.0, 0.5, 0.0, 12.25],
            sun_color_flags: [0.1, 0.2, 0.3, 1.0],
            depth_params: [0.2, 0.9, 4.0, 1.0],
            spec_params: [0.1, 0.8, 0.0, 0.0],
            layer_scale_scroll: [[0.0; 4]; 4],
            layer_wobble: [[0.0; 4]; 4],
        };
        let light = M3GlobalLight {
            sun_dir: [3.0, 0.75, 4.0],
            sun_color: [0.9, 0.6, 0.3],
            ..Default::default()
        };
        apply_light_to_water_uniforms(&mut uniforms, &light);
        assert!((uniforms.sun_dir_time[0] - 0.6).abs() < 1e-5);
        assert!((uniforms.sun_dir_time[1] - 0.75).abs() < 1e-5);
        assert!((uniforms.sun_dir_time[2] - 0.8).abs() < 1e-5);
        assert_eq!(uniforms.sun_dir_time[3], 12.25);
        assert_eq!(uniforms.sun_color_flags, [0.9, 0.6, 0.3, 1.0]);

        let zenith = M3GlobalLight {
            sun_dir: [0.0, 1.0, 0.0],
            sun_color: [0.2, 0.4, 0.8],
            ..Default::default()
        };
        apply_light_to_water_uniforms(&mut uniforms, &zenith);
        assert_eq!(uniforms.sun_dir_time, [1.0, 1.0, 0.0, 12.25]);
        assert_eq!(uniforms.sun_color_flags, [0.2, 0.4, 0.8, 1.0]);
    }
}
