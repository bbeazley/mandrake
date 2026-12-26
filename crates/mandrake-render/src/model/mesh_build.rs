use super::{
    AnimatedSubmeshFrames, ModelMesh, ModelRenderer, ModelSubMesh, ModelSubmeshes, ModelVertex,
};
use crate::billboard::{TextureAtlas, frame_to_rgba_image};
use crate::gpu_buf::GpuUploadCtx;
use mandrake_tag::{
    BoundDetailCollection, GeometryTag, ModelPermutation, collection::CollectionTag,
};

pub struct ModelCollectionBuildCtx<'a, 'b> {
    pub gpu: GpuUploadCtx<'a>,
    pub renderer: &'a ModelRenderer,
    pub label: &'a str,
    pub geom: &'a GeometryTag,
    pub collection: &'a CollectionTag,
    pub detail: Option<&'a BoundDetailCollection>,
    pub permutation: Option<&'a ModelPermutation>,
    pub uploaded: &'b mut std::collections::HashMap<usize, wgpu::BindGroup>,
}

impl ModelMesh {
    pub fn build_geometry_buffers(
        geom: &GeometryTag,
        atlas: Option<&TextureAtlas>,
    ) -> (Vec<ModelVertex>, Vec<u32>, Vec<ModelSubMesh>) {
        let frames_meta: Option<(u32, u32, &[crate::billboard::AtlasFrame])> =
            atlas.map(|a| (a.width, a.height, a.frames.as_slice()));
        Self::build_geometry_buffers_with_frames(geom, frames_meta)
    }

    pub fn build_geometry_buffers_full(
        geom: &GeometryTag,
        collection: Option<&CollectionTag>,
        atlas_frames: Option<(u32, u32, &[crate::billboard::AtlasFrame])>,
    ) -> (Vec<ModelVertex>, Vec<u32>, Vec<ModelSubMesh>) {
        Self::build_geometry_buffers_permuted(geom, collection, None, atlas_frames)
    }

    pub fn build_geometry_buffers_permuted(
        geom: &GeometryTag,
        collection: Option<&CollectionTag>,
        permutation: Option<&ModelPermutation>,
        atlas_frames: Option<(u32, u32, &[crate::billboard::AtlasFrame])>,
    ) -> (Vec<ModelVertex>, Vec<u32>, Vec<ModelSubMesh>) {
        let (v, i, s, _) =
            Self::build_geometry_buffers_engine(geom, collection, permutation, atlas_frames);
        (v, i, s)
    }

    pub fn build_geometry_buffers_engine(
        geom: &GeometryTag,
        collection: Option<&CollectionTag>,
        permutation: Option<&ModelPermutation>,
        atlas_frames: Option<(u32, u32, &[crate::billboard::AtlasFrame])>,
    ) -> (
        Vec<ModelVertex>,
        Vec<u32>,
        Vec<ModelSubMesh>,
        crate::model_surfaces::EngineGeometry,
    ) {
        Self::build_geometry_buffers_grouped(
            geom,
            collection,
            permutation,
            atlas_frames,
            ModelSubmeshes::ByBitmap,
        )
    }

    pub fn build_geometry_buffers_grouped(
        geom: &GeometryTag,
        collection: Option<&CollectionTag>,
        permutation: Option<&ModelPermutation>,
        atlas_frames: Option<(u32, u32, &[crate::billboard::AtlasFrame])>,
        grouping: ModelSubmeshes,
    ) -> (
        Vec<ModelVertex>,
        Vec<u32>,
        Vec<ModelSubMesh>,
        crate::model_surfaces::EngineGeometry,
    ) {
        let mut slots = vec![(0u32, 0u32); geom.surfaces.len()];
        let mut vertices = Vec::with_capacity(geom.surfaces.len() * 3);
        let mut indices = Vec::with_capacity(geom.surfaces.len() * 3);
        let mut submeshes: Vec<ModelSubMesh> = Vec::new();

        let is_category2 = |s: &mandrake_tag::GeometrySurface| {
            s.flags & mandrake_tag::model::GEOMETRY_SURFACE_CATEGORY_2 != 0
        };
        let mut surface_order: Vec<usize> = (0..geom.surfaces.len()).collect();
        surface_order.sort_by_key(|&i| {
            let s = &geom.surfaces[i];
            (is_category2(s), s.is_translucent(), s.material_index)
        });

        for surf_idx in surface_order {
            let surface = &geom.surfaces[surf_idx];
            let n_raw = [
                surface.normal.1 as f32,
                surface.normal.2 as f32,
                surface.normal.0 as f32,
            ];
            let len = (n_raw[0] * n_raw[0] + n_raw[1] * n_raw[1] + n_raw[2] * n_raw[2]).sqrt();
            let normal = if len > 1e-4 {
                [n_raw[0] / len, n_raw[1] / len, n_raw[2] / len]
            } else {
                [0.0, 1.0, 0.0]
            };

            let mat = if surface.material_index >= 0 {
                geom.materials.get(surface.material_index as usize)
            } else {
                None
            };

            let bitmap_index = mat.and_then(|m| {
                if let Some(coll) = collection {
                    return geom.material_bitmap_index(
                        surface.material_index as usize,
                        coll,
                        permutation,
                    );
                }
                if m.texture_index >= 0 {
                    Some(m.texture_index as usize)
                } else {
                    None
                }
            });

            let two_sided = mat.map(|m| m.flags != 0).unwrap_or(false)
                || surface.vertices.iter().any(|sv| sv.flags != 0);

            let category2 = is_category2(surface);
            let translucent = surface.is_translucent() && !category2;
            let alpha = surface.opacity();

            let base_vertex = vertices.len() as u32;
            let index_offset = indices.len() as u32;

            for sv in &surface.vertices {
                let v = geom
                    .vertices
                    .get(sv.vertex_index as usize)
                    .copied()
                    .unwrap_or_default();

                let (vx, vy, vz) = v.to_renderer_space(geom.origin);

                let u_raw = sv.u_f32().clamp(0.0, 1.0);
                let v_raw = sv.v_f32().clamp(0.0, 1.0);

                let uv = if let (Some((_, _, frames)), Some(b_idx)) = (atlas_frames, bitmap_index) {
                    if let Some(frame) = frames.get(b_idx) {
                        let u = frame.uv_min[0] + u_raw * (frame.uv_max[0] - frame.uv_min[0]);
                        let v_coord = frame.uv_min[1] + v_raw * (frame.uv_max[1] - frame.uv_min[1]);
                        [u, v_coord]
                    } else {
                        [u_raw, v_raw]
                    }
                } else {
                    [u_raw, v_raw]
                };

                vertices.push(ModelVertex::new([vx, vy, vz], normal, uv).with_alpha(alpha));
            }

            indices.extend_from_slice(&[base_vertex, base_vertex + 1, base_vertex + 2]);

            let material = usize::try_from(surface.material_index).ok();
            let same_group = |last: &ModelSubMesh| match grouping {
                ModelSubmeshes::ByBitmap => last.bitmap_index == bitmap_index,
                ModelSubmeshes::ByMaterial => last.material == material,
            };
            if let Some(last) = submeshes.last_mut()
                && same_group(last)
                && last.two_sided == two_sided
                && last.translucent == translucent
                && last.category2 == category2
            {
                last.index_count += 3;
            } else {
                submeshes.push(ModelSubMesh {
                    index_offset,
                    index_count: 3,
                    bitmap_index,
                    texture_bind_group: None,
                    two_sided,
                    translucent,
                    category2,
                    material,
                });
            }
            slots[surf_idx] = (base_vertex, submeshes.len() as u32 - 1);
        }

        let mut engine = crate::model_surfaces::EngineGeometry::new(geom, &slots);
        if let Some(collection) = collection {
            engine.resolve_materials(geom, collection, permutation);
        }
        (vertices, indices, submeshes, engine)
    }

    pub fn build_geometry_buffers_with_frames(
        geom: &GeometryTag,
        atlas_frames: Option<(u32, u32, &[crate::billboard::AtlasFrame])>,
    ) -> (Vec<ModelVertex>, Vec<u32>, Vec<ModelSubMesh>) {
        Self::build_geometry_buffers_full(geom, None, atlas_frames)
    }

    pub fn from_geometry(
        device: &wgpu::Device,
        label: &str,
        geom: &GeometryTag,
        atlas: Option<&TextureAtlas>,
    ) -> Self {
        let frames_meta: Option<(u32, u32, &[crate::billboard::AtlasFrame])> =
            atlas.map(|a| (a.width, a.height, a.frames.as_slice()));
        let (vertices, indices, submeshes, engine) =
            Self::build_geometry_buffers_engine(geom, None, None, frames_meta);
        let texture_words = submeshes
            .iter()
            .map(|s| crate::model_surfaces::category2_texture_word(0, s.bitmap_index, 0))
            .collect();
        Self::from_submeshes(device, label, &vertices, &indices, submeshes)
            .with_engine_geometry(engine, texture_words)
    }

    pub fn from_geometry_with_collection(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        renderer: &ModelRenderer,
        label: &str,
        geom: &GeometryTag,
        collection: &CollectionTag,
        permutation: Option<&ModelPermutation>,
    ) -> Self {
        let mut uploaded = std::collections::HashMap::new();
        Self::from_geometry_collection(&mut ModelCollectionBuildCtx {
            gpu: GpuUploadCtx { device, queue },
            renderer,
            label,
            geom,
            collection,
            detail: None,
            permutation,
            uploaded: &mut uploaded,
        })
    }

    pub fn from_geometry_collection(ctx: &mut ModelCollectionBuildCtx<'_, '_>) -> Self {
        let animated = ctx
            .geom
            .has_animated_materials(ctx.collection, ctx.permutation);
        let grouping = if animated {
            ModelSubmeshes::ByMaterial
        } else {
            ModelSubmeshes::ByBitmap
        };
        let (vertices, indices, mut submeshes, engine) = Self::build_geometry_buffers_grouped(
            ctx.geom,
            Some(ctx.collection),
            ctx.permutation,
            None,
            grouping,
        );
        let color_table = ctx.permutation.map_or(0, |p| p.color_table);
        let texture_words = submeshes
            .iter()
            .map(|s| crate::model_surfaces::category2_texture_word(0, s.bitmap_index, color_table))
            .collect();

        let gpu = ctx.gpu;
        let renderer = ctx.renderer;
        let label = ctx.label;
        let collection = ctx.collection;
        let detail = ctx.detail;
        let uploaded = &mut *ctx.uploaded;

        let mut upload_bitmap = |b_idx: usize| -> Option<wgpu::BindGroup> {
            if let Some(bg) = uploaded.get(&b_idx) {
                return Some(bg.clone());
            }
            let rgba_img = decode_model_bitmap(collection, detail, b_idx)?;
            let bg_label = format!("{} Material Bitmap #{}", label, b_idx);
            let bg = renderer.create_texture_bind_group(
                gpu.device,
                gpu.queue,
                &rgba_img,
                Some(&bg_label),
            );
            uploaded.insert(b_idx, bg.clone());
            Some(bg)
        };

        let mut animated_submeshes = Vec::new();
        for (submesh_index, sub) in submeshes.iter_mut().enumerate() {
            if let Some(b_idx) = sub.bitmap_index {
                sub.texture_bind_group = upload_bitmap(b_idx);
            }
            if animated
                && let Some(material_index) = sub.material
                && let Some(mat_anim) =
                    ctx.geom
                        .material_animation(material_index, collection, ctx.permutation)
            {
                let frames: Vec<(usize, Option<wgpu::BindGroup>)> = mat_anim
                    .frames
                    .iter()
                    .map(|&b_idx| (b_idx, upload_bitmap(b_idx)))
                    .collect();
                animated_submeshes.push(AnimatedSubmeshFrames {
                    submesh_index,
                    material_index,
                    ticks_per_frame: mat_anim.ticks_per_frame,
                    frames,
                });
            }
        }

        let mut mesh = Self::from_submeshes(gpu.device, label, &vertices, &indices, submeshes)
            .with_engine_geometry(engine, texture_words);
        if !animated_submeshes.is_empty() {
            mesh.animated_submeshes = Some(std::sync::Arc::new(animated_submeshes));
        }
        mesh
    }

    #[allow(clippy::too_many_arguments)]
    pub fn from_geometry_with_collection_cached_detail(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        renderer: &ModelRenderer,
        label: &str,
        geom: &GeometryTag,
        collection: &CollectionTag,
        detail: Option<&BoundDetailCollection>,
        permutation: Option<&ModelPermutation>,
        uploaded: &mut std::collections::HashMap<usize, wgpu::BindGroup>,
    ) -> Self {
        Self::from_geometry_collection(&mut ModelCollectionBuildCtx {
            gpu: GpuUploadCtx { device, queue },
            renderer,
            label,
            geom,
            collection,
            detail,
            permutation,
            uploaded,
        })
    }
}

pub fn decode_model_bitmap(
    collection: &CollectionTag,
    detail: Option<&BoundDetailCollection>,
    b_idx: usize,
) -> Option<image::RgbaImage> {
    if let Some(bound) = detail
        && let Some(db) = bound.decode_for_bitmap(b_idx, &collection.hue_changes, None)
        && let Some(img) =
            image::RgbaImage::from_raw(u32::from(db.width), u32::from(db.height), db.rgba)
    {
        return Some(img);
    }
    let frame = collection.frame(b_idx)?;
    Some(frame_to_rgba_image(frame, collection.palette()))
}
