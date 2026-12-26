use super::*;
use crate::billboard::AtlasFrame;
use crate::camera::Mat4;
use crate::pipeline::RenderPipelineConfig;
use crate::vertex::VertexLayout;
use mandrake_common::FourCC;
use mandrake_tag::collection::CollectionTag;
use mandrake_tag::model::{GeometryMaterial, GeometrySurface, GeometryVertex, SurfaceVertex};
use mandrake_tag::{BoundDetailCollection, GeometryTag};

#[test]
fn test_model_vertex_layout_stride_and_offsets() {
    assert_eq!(core::mem::size_of::<ModelVertex>(), 36);
    let desc = ModelVertex::desc();
    assert_eq!(desc.array_stride, 36);
    assert_eq!(desc.attributes.len(), 4);
    assert_eq!(desc.attributes[0].offset, 0);
    assert_eq!(desc.attributes[1].offset, 12);
    assert_eq!(desc.attributes[2].offset, 24);
    assert_eq!(desc.attributes[3].offset, 32);
    assert_eq!(ModelVertex::new([0.0; 3], [0.0; 3], [0.0; 2]).alpha, 1.0);
}

#[test]
fn test_build_geometry_buffers_translucent_surfaces() {
    let sv = |u, v, i| SurfaceVertex {
        u,
        v,
        vertex_index: i,
        flags: 0,
    };
    let surface = |transparency| GeometrySurface {
        flags: 0,
        normal: (0, 0, 512),
        distance: 0,
        transparency,
        material_index: 0,
        vertices: [sv(0, 0, 0), sv(65535, 0, 1), sv(0, 65535, 2)],
        draw_after_list: -1,
    };
    let geom = GeometryTag {
        flags: 0,
        texture_tag: FourCC::new(*b"wite"),
        origin: (0, 0, 0),
        material_count: 1,
        vertex_count: 3,
        surface_count: 3,
        materials: vec![GeometryMaterial {
            name: "blade".into(),
            texture_index: 0,
            flags: 0,
        }],
        vertices: vec![
            GeometryVertex { x: 0, y: 0, z: 0 },
            GeometryVertex { x: 512, y: 0, z: 0 },
            GeometryVertex { x: 0, y: 512, z: 0 },
        ],
        surfaces: vec![surface(0x6665), surface(0), surface(0x6665)],
        draw_after_lists: Vec::new(),
        bounds: [[0; 3]; 2],
    };
    let (verts, _indices, submeshes) = ModelMesh::build_geometry_buffers_with_frames(&geom, None);
    assert_eq!(submeshes.len(), 2);
    assert!(!submeshes[0].translucent);
    assert_eq!(submeshes[0].index_count, 3);
    assert!(submeshes[1].translucent);
    assert_eq!(submeshes[1].index_count, 6);
    assert_eq!(verts[0].alpha, 1.0);
    for v in &verts[3..] {
        assert!((v.alpha - 153.0 / 255.0).abs() < 1e-6);
    }

    let (verts, indices, submeshes) = ModelMesh::build_geometry_buffers_with_frames(&geom, None);
    let tris = TranslucentTriangle::collect(&verts, &indices, &submeshes);
    assert_eq!(tris.len(), 2);
    assert!(tris.iter().all(|t| t.submesh == 1));
    assert_eq!(tris[0].indices, [3, 4, 5]);
    assert_eq!(tris[1].indices, [6, 7, 8]);
    assert_eq!(
        tris[0].positions,
        [verts[3].position, verts[4].position, verts[5].position]
    );
}

fn tri_at(submesh: u32, base: u32, d: f32) -> TranslucentTriangle {
    TranslucentTriangle {
        submesh,
        indices: [base, base + 1, base + 2],
        positions: [[0.0, 0.0, -d], [1.0, 0.0, -d], [0.0, 1.0, -d]],
    }
}

const IDENTITY: [[f32; 4]; 4] = Mat4::IDENTITY.cols;

#[test]
fn test_sort_translucent_triangles_interleaves_instances() {
    let a = [tri_at(0, 0, 10.0), tri_at(0, 3, 2.0)];
    let b = [tri_at(1, 0, 5.0)];
    let list =
        sort_translucent_triangles([(IDENTITY, &a[..]), (IDENTITY, &b[..])], &Mat4::IDENTITY);
    assert_eq!(list.indices, [0, 1, 2, 0, 1, 2, 3, 4, 5]);
    assert_eq!(list.keys, [10.0, 5.0, 2.0]);
    assert_eq!(
        list.runs,
        [
            TranslucentRun {
                instance: 0,
                submesh: 0,
                indices: 0..3
            },
            TranslucentRun {
                instance: 1,
                submesh: 1,
                indices: 3..6
            },
            TranslucentRun {
                instance: 0,
                submesh: 0,
                indices: 6..9
            },
        ]
    );
}

#[test]
fn test_sort_translucent_triangles_on_screen_gives_each_triangle_its_rectangle() {
    let near = [tri_at(0, 0, 2.0)];
    let behind = [tri_at(0, 0, -2.0)];
    let mut shifted = IDENTITY;
    shifted[3] = [1.0, 0.0, -2.0, 1.0];
    let vp = Mat4::perspective_rh_zo(1.0, 1.0, 0.1, 100.0);
    let list = sort_translucent_triangles_on_screen(
        [
            (IDENTITY, &near[..]),
            (shifted, &near[..]),
            (IDENTITY, &behind[..]),
        ],
        &Mat4::IDENTITY,
        &vp,
    );
    assert_eq!(list.keys, [4.0, 2.0, -2.0]);
    assert_eq!(list.view_proj, Some(vp));
    let ndc = |p: [f32; 3]| {
        let r = crate::billboard::ndc_rect(&vp, [p]).unwrap();
        [r[0], r[1]]
    };
    let rect = |pts: [[f32; 3]; 3]| {
        let p = pts.map(ndc);
        Some([
            p.iter().map(|q| q[0]).fold(f32::INFINITY, f32::min),
            p.iter().map(|q| q[1]).fold(f32::INFINITY, f32::min),
            p.iter().map(|q| q[0]).fold(f32::NEG_INFINITY, f32::max),
            p.iter().map(|q| q[1]).fold(f32::NEG_INFINITY, f32::max),
        ])
    };
    let moved = near[0].positions.map(|[x, y, z]| [x + 1.0, y, z - 2.0]);
    assert_eq!(list.bounds.len(), 3);
    assert_eq!(list.bounds[2], None);
    for (got, want) in list
        .bounds
        .iter()
        .zip([rect(moved), rect(near[0].positions)])
    {
        let (got, want) = (got.unwrap(), want.unwrap());
        assert!(
            got.iter().zip(want).all(|(a, b)| (a - b).abs() < 1e-5),
            "{got:?} {want:?}"
        );
    }
    assert!(
        sort_translucent_triangles([(IDENTITY, &near[..])], &Mat4::IDENTITY)
            .bounds
            .is_empty()
    );
}

#[test]
fn test_sort_translucent_triangles_farthest_vertex_and_transforms() {
    let slanted = TranslucentTriangle {
        submesh: 0,
        indices: [0, 1, 2],
        positions: [[0.0, 0.0, -1.0], [1.0, 0.0, -1.0], [0.0, 1.0, -9.0]],
    };
    let flat = [tri_at(0, 3, 6.0)];
    let list = sort_translucent_triangles(
        [(IDENTITY, &[slanted][..]), (IDENTITY, &flat[..])],
        &Mat4::IDENTITY,
    );
    assert_eq!(list.runs[0].instance, 0);
    assert_eq!(list.runs[1].instance, 1);

    let tri = [tri_at(0, 0, 1.0)];
    let mut far = IDENTITY;
    far[3] = [0.0, 0.0, -20.0, 1.0];
    let list = sort_translucent_triangles([(IDENTITY, &tri[..]), (far, &tri[..])], &Mat4::IDENTITY);
    assert_eq!(list.runs.len(), 2);
    assert_eq!(list.runs[0].instance, 1);

    let view = Mat4::look_at_rh([0.0, 0.0, -50.0], [0.0, 0.0, 0.0], [0.0, 1.0, 0.0]);
    let list = sort_translucent_triangles([(IDENTITY, &tri[..]), (far, &tri[..])], &view);
    assert_eq!(list.runs[0].instance, 0);

    let list = sort_translucent_triangles(
        [
            (IDENTITY, &[][..]),
            (IDENTITY, &tri[..]),
            (IDENTITY, &tri[..]),
        ],
        &Mat4::IDENTITY,
    );
    let order: Vec<usize> = list.runs.iter().map(|r| r.instance).collect();
    assert_eq!(order, [1, 2]);
}

#[test]
fn test_model_uniforms_size_and_alignment() {
    assert_eq!(core::mem::size_of::<ModelUniforms>(), 112);
    let def = ModelUniforms::default();
    let bytes = bytemuck::bytes_of(&def);
    assert_eq!(bytes.len(), 112);
}

#[test]
fn test_model_wgsl_syntax_validation() {
    let src = ModelRenderer::MODEL_SHADER_SRC;
    let module = naga::front::wgsl::parse_str(src).expect("Model WGSL parse");
    naga::valid::Validator::new(
        naga::valid::ValidationFlags::all(),
        naga::valid::Capabilities::empty(),
    )
    .validate(&module)
    .expect("Model WGSL validation");
}

#[test]
fn test_model_uniforms_constructors() {
    let u = ModelUniforms::from_translation_and_scale([10.0, 5.0, -20.0], [2.0, 3.0, 4.0]);
    assert_eq!(u.model_matrix[0][0], 2.0);
    assert_eq!(u.model_matrix[1][1], 3.0);
    assert_eq!(u.model_matrix[2][2], 4.0);
    assert_eq!(u.model_matrix[3][0], 10.0);
    assert_eq!(u.model_matrix[3][1], 5.0);
    assert_eq!(u.model_matrix[3][2], -20.0);
    assert_eq!(u.model_matrix[3][3], 1.0);
    assert_eq!(u.tint, [1.0, 1.0, 1.0, 1.0]);
}

#[test]
fn model_slot0_tint_is_identity() {
    let u = ModelUniforms::default();
    assert_eq!(u.shade_kpqr, [1.0, 0.0, 0.0, 0.0]);
    assert_eq!(u.shade_xyz, [0.0; 4]);
    let slot0 = crate::media::ShadingSlot::default();
    assert_eq!(
        crate::media::build_tinting_shader(slot0, 0, [0; 3], slot0),
        MODEL_SLOT0_TINT
    );
    let shade = |c: [f32; 3], a: f32| -> [f32; 3] {
        let (k, x) = (u.shade_kpqr, u.shade_xyz);
        let l = 0.4 * c[0] + 0.6 * c[1] + 0.2 * c[2];
        [0, 1, 2].map(|i| c[i] * k[0] + a * k[i + 1] + l * x[i])
    };
    assert_eq!(shade([0.25, 0.5, 0.75], 0.6), [0.25, 0.5, 0.75]);
}

#[test]
fn test_build_geometry_buffers_uv_remapping_and_submeshes() {
    let geom = GeometryTag {
        flags: 0,
        texture_tag: FourCC::new(*b"wite"),
        origin: (0, 0, 0),
        material_count: 2,
        vertex_count: 3,
        surface_count: 2,
        materials: vec![
            GeometryMaterial {
                name: "walls".into(),
                texture_index: 0,
                flags: 0,
            },
            GeometryMaterial {
                name: "sails".into(),
                texture_index: 1,
                flags: 1,
            },
        ],
        vertices: vec![
            GeometryVertex { x: 0, y: 0, z: 0 },
            GeometryVertex { x: 512, y: 0, z: 0 },
            GeometryVertex { x: 0, y: 512, z: 0 },
        ],
        surfaces: vec![
            GeometrySurface {
                flags: 0,
                normal: (0, 0, 512),
                distance: 0,
                transparency: 0,
                material_index: 1,
                vertices: [
                    SurfaceVertex {
                        u: 0,
                        v: 0,
                        vertex_index: 0,
                        flags: 0,
                    },
                    SurfaceVertex {
                        u: 65535,
                        v: 0,
                        vertex_index: 1,
                        flags: 0,
                    },
                    SurfaceVertex {
                        u: 0,
                        v: 65535,
                        vertex_index: 2,
                        flags: 0,
                    },
                ],
                draw_after_list: -1,
            },
            GeometrySurface {
                flags: 0,
                normal: (0, 0, 512),
                distance: 0,
                transparency: 0,
                material_index: 0,
                vertices: [
                    SurfaceVertex {
                        u: 0,
                        v: 0,
                        vertex_index: 0,
                        flags: 0,
                    },
                    SurfaceVertex {
                        u: 65535,
                        v: 65535,
                        vertex_index: 1,
                        flags: 0,
                    },
                    SurfaceVertex {
                        u: 0,
                        v: 65535,
                        vertex_index: 2,
                        flags: 0,
                    },
                ],
                draw_after_list: -1,
            },
        ],
        draw_after_lists: Vec::new(),
        bounds: [[0; 3]; 2],
    };

    let frames = [
        AtlasFrame {
            index: 0,
            uv_min: [0.0, 0.0],
            uv_max: [0.5, 0.5],
            width: 64,
            height: 64,
            offset_x: 0,
            offset_y: 0,
            layer: 0,
            shard: 0,
        },
        AtlasFrame {
            index: 1,
            uv_min: [0.5, 0.5],
            uv_max: [1.0, 1.0],
            width: 64,
            height: 64,
            offset_x: 0,
            offset_y: 0,
            layer: 0,
            shard: 0,
        },
    ];

    let (verts, indices, submeshes) =
        ModelMesh::build_geometry_buffers_with_frames(&geom, Some((128, 128, &frames)));

    assert_eq!(verts.len(), 6);
    assert_eq!(indices.len(), 6);
    assert_eq!(submeshes.len(), 2);

    assert_eq!(submeshes[0].bitmap_index, Some(0));
    assert!(!submeshes[0].two_sided);
    assert_eq!(submeshes[0].index_offset, 0);
    assert_eq!(submeshes[0].index_count, 3);
    assert!((verts[1].uv[0] - 0.5).abs() < 1e-4);
    assert!((verts[1].uv[1] - 0.5).abs() < 1e-4);

    assert_eq!(submeshes[1].bitmap_index, Some(1));
    assert!(submeshes[1].two_sided);
    assert_eq!(submeshes[1].index_offset, 3);
    assert_eq!(submeshes[1].index_count, 3);
    assert!((verts[3].uv[0] - 0.5).abs() < 1e-4);
    assert!((verts[4].uv[0] - 1.0).abs() < 1e-4);

    assert_eq!(verts[1].position, [0.0, 0.0, 1.0]);
    assert_eq!(verts[0].normal, [0.0, 1.0, 0.0]);
}

#[test]
fn coalesced_opaque_submesh_runs_skips_untextured_collision_submeshes() {
    fn block_on<F: core::future::Future>(f: F) -> F::Output {
        let mut f = core::pin::pin!(f);
        let mut cx = core::task::Context::from_waker(core::task::Waker::noop());
        loop {
            if let core::task::Poll::Ready(v) = f.as_mut().poll(&mut cx) {
                return v;
            }
            std::thread::yield_now();
        }
    }
    let instance = wgpu::Instance::default();
    let Ok(adapter) = block_on(instance.request_adapter(&wgpu::RequestAdapterOptions::default()))
    else {
        return;
    };
    let Ok((device, queue)) = block_on(adapter.request_device(&wgpu::DeviceDescriptor {
        required_limits: adapter.limits(),
        ..Default::default()
    })) else {
        return;
    };
    let renderer = ModelRenderer::new(
        &device,
        &queue,
        &RenderPipelineConfig {
            width: 32,
            height: 32,
            target_format: wgpu::TextureFormat::Rgba8UnormSrgb,
            depth_format: Some(wgpu::TextureFormat::Depth32Float),
        },
    );
    let verts = vec![
        ModelVertex::new([0.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0]),
        ModelVertex::new([1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [1.0, 0.0]),
        ModelVertex::new([0.0, 0.0, 1.0], [0.0, 1.0, 0.0], [0.0, 1.0]),
    ];
    let indices = vec![0, 1, 2, 0, 1, 2];
    let mesh = ModelMesh::from_submeshes(
        &device,
        "Test Untextured Skip",
        &verts,
        &indices,
        vec![
            ModelSubMesh {
                index_offset: 0,
                index_count: 3,
                bitmap_index: None,
                texture_bind_group: None,
                two_sided: false,
                translucent: false,
                category2: false,
                material: None,
            },
            ModelSubMesh {
                index_offset: 3,
                index_count: 3,
                bitmap_index: Some(0),
                texture_bind_group: None,
                two_sided: false,
                translucent: false,
                category2: false,
                material: Some(0),
            },
        ],
    );
    let mut ranges = Vec::new();
    coalesced_opaque_submesh_runs(&mesh, &renderer.default_texture_bind_group, |_, r| {
        ranges.push(r);
    });
    assert_eq!(ranges, vec![3..6]);
}

fn synthetic_collection_256(bitmaps: &[(i16, i16, &[u8])]) -> Vec<u8> {
    let mut buf = vec![0u8; 0x140];
    let bcount = bitmaps.len() as i32;
    let refs_size = (bitmaps.len() * 0x80) as i32;
    buf[0x60..0x64].copy_from_slice(&bcount.to_be_bytes());
    buf[0x64..0x68].copy_from_slice(&0i32.to_be_bytes());
    buf[0x68..0x6c].copy_from_slice(&refs_size.to_be_bytes());

    let mut data_block = Vec::new();
    let base_data_off = bitmaps.len() * 0x80;
    for &(w, h, pixels) in bitmaps {
        let boff = (base_data_off + data_block.len()) as i32;
        let bsize = (0x34 + pixels.len()) as i32;
        let orig_dims = ((w as u32) << 16) | (h as u32);

        let mut bref = vec![0u8; 0x80];
        bref[0x40..0x44].copy_from_slice(&boff.to_be_bytes());
        bref[0x44..0x48].copy_from_slice(&bsize.to_be_bytes());
        bref[0x4c..0x50].copy_from_slice(&orig_dims.to_be_bytes());
        buf.extend_from_slice(&bref);

        let mut bm = vec![0u8; 0x34];
        bm[0x00..0x02].copy_from_slice(&w.to_be_bytes());
        bm[0x02..0x04].copy_from_slice(&h.to_be_bytes());
        bm[0x06..0x08].copy_from_slice(&0x0020u16.to_be_bytes());
        data_block.extend_from_slice(&bm);
        data_block.extend_from_slice(pixels);
    }
    buf.extend_from_slice(&data_block);
    buf
}

fn synthetic_d256(orig_crc: u32, orig_dims: u32, w: i16, h: i16, rgb: &[u8]) -> Vec<u8> {
    let mut buf = vec![0u8; 0x40];
    buf[0x08..0x0c].copy_from_slice(&1i32.to_be_bytes());
    buf[0x0c..0x10].copy_from_slice(&0i32.to_be_bytes());
    buf[0x10..0x14].copy_from_slice(&0x80i32.to_be_bytes());

    let bmp_off = 0x80u32;
    let bmp_size = (0x34 + rgb.len()) as u32;
    let mut bref = vec![0u8; 0x80];
    bref[0x40..0x44].copy_from_slice(&bmp_off.to_be_bytes());
    bref[0x44..0x48].copy_from_slice(&bmp_size.to_be_bytes());
    bref[0x54..0x58].copy_from_slice(&orig_crc.to_be_bytes());
    bref[0x64..0x68].copy_from_slice(&orig_dims.to_be_bytes());
    buf.extend_from_slice(&bref);

    let mut bm = vec![0u8; 0x34];
    bm[0x00..0x02].copy_from_slice(&w.to_be_bytes());
    bm[0x02..0x04].copy_from_slice(&h.to_be_bytes());
    bm[0x06..0x08].copy_from_slice(&0x4020u16.to_be_bytes());
    bm[0x10..0x12].copy_from_slice(&3u16.to_be_bytes());
    buf.extend_from_slice(&bm);
    buf.extend_from_slice(rgb);
    buf
}

#[test]
fn decode_model_bitmap_prefers_d256_and_falls_back_to_collection() {
    let coll_bytes = synthetic_collection_256(&[(1, 1, &[1]), (1, 1, &[2])]);
    let coll = CollectionTag::from_bytes(&coll_bytes).unwrap();
    let ids = mandrake_tag::detail_collection::collection_bitmap_identities(&coll_bytes);
    let (orig_crc, orig_dims) = ids[0];

    let hd_rgb = [10, 20, 30, 40, 50, 60, 70, 80, 90, 100, 110, 120];
    let d256_bytes = synthetic_d256(orig_crc, orig_dims, 2, 2, &hd_rgb);
    let detail = mandrake_tag::DetailCollection::from_bytes(&d256_bytes).unwrap();
    let bound = BoundDetailCollection::bind_many(&[detail], &coll, &coll_bytes).unwrap();

    let base = decode_model_bitmap(&coll, None, 0).unwrap();
    assert_eq!(base.dimensions(), (1, 1));

    let hd = decode_model_bitmap(&coll, Some(&bound), 0).unwrap();
    assert_eq!(hd.dimensions(), (2, 2));
    assert_eq!(hd.get_pixel(0, 0).0, [10, 20, 30, 255]);
    assert_eq!(hd.get_pixel(1, 1).0, [100, 110, 120, 255]);

    let fallback = decode_model_bitmap(&coll, Some(&bound), 1).unwrap();
    assert_eq!(fallback.dimensions(), (1, 1));
}

#[test]
fn cached_model_bundle_keeps_buffers_and_textures_alive_after_mesh_drop_before_submit() {
    fn block_on<F: core::future::Future>(f: F) -> F::Output {
        let mut f = core::pin::pin!(f);
        let mut cx = core::task::Context::from_waker(core::task::Waker::noop());
        loop {
            if let core::task::Poll::Ready(v) = f.as_mut().poll(&mut cx) {
                return v;
            }
            std::thread::yield_now();
        }
    }
    let instance = wgpu::Instance::default();
    let Some(adapter) = block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
        force_fallback_adapter: false,
        ..Default::default()
    }))
    .ok()
    .or_else(|| {
        block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            force_fallback_adapter: true,
            ..Default::default()
        }))
        .ok()
    }) else {
        return;
    };
    let Ok((device, queue)) = block_on(adapter.request_device(&wgpu::DeviceDescriptor {
        required_limits: adapter.limits(),
        ..Default::default()
    })) else {
        return;
    };

    let config = RenderPipelineConfig {
        width: 32,
        height: 32,
        target_format: wgpu::TextureFormat::Rgba8Unorm,
        depth_format: Some(wgpu::TextureFormat::Depth32Float),
    };
    let terrain = crate::pipeline::TerrainRenderer::new(&device, &queue, &config);
    let renderer = ModelRenderer::new(&device, &queue, &config);
    let img = image::RgbaImage::from_pixel(2, 2, image::Rgba([200, 120, 60, 255]));
    let tex_bg = renderer.create_texture_bind_group(&device, &queue, &img, Some("Test Model Tex"));
    let verts = [
        ModelVertex::new([-1.0, -1.0, 0.5], [0.0, 0.0, 1.0], [0.0, 0.0]),
        ModelVertex::new([1.0, -1.0, 0.5], [0.0, 0.0, 1.0], [1.0, 0.0]),
        ModelVertex::new([0.0, 1.0, 0.5], [0.0, 0.0, 1.0], [0.5, 1.0]),
    ];
    let mesh = ModelMesh::from_submeshes(
        &device,
        "Test Bundle Lifetime",
        &verts,
        &[0, 1, 2],
        vec![ModelSubMesh {
            index_offset: 0,
            index_count: 3,
            bitmap_index: Some(0),
            texture_bind_group: Some(tex_bg),
            two_sided: true,
            translucent: false,
            category2: false,
            material: Some(0),
        }],
    );

    let color_tex = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("Model Bundle Test Color"),
        size: wgpu::Extent3d {
            width: 32,
            height: 32,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8Unorm,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
        view_formats: &[],
    });
    let color_view = color_tex.create_view(&wgpu::TextureViewDescriptor::default());
    let depth_tex = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("Model Bundle Test Depth"),
        size: wgpu::Extent3d {
            width: 32,
            height: 32,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Depth32Float,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
        view_formats: &[],
    });
    let depth_view = depth_tex.create_view(&wgpu::TextureViewDescriptor::default());

    let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
        label: Some("Model Bundle Test Encoder"),
    });
    {
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("Model Bundle Test Pass"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &color_view,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                view: &depth_view,
                depth_ops: Some(wgpu::Operations {
                    load: wgpu::LoadOp::Clear(1.0),
                    store: wgpu::StoreOp::Store,
                }),
                stencil_ops: None,
            }),
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        renderer.render_opaque_batch(
            Some(&device),
            &mut pass,
            &terrain.uniform_bind_group,
            &[(&renderer.default_model_bind_group, &mesh)],
        );
    }
    drop(mesh);
    queue.submit([encoder.finish()]);
    let _ = device.poll(wgpu::PollType::wait_indefinitely());
    let err = block_on(scope.pop());
    assert!(
        err.is_none(),
        "expected zero validation errors after dropping ModelMesh before queue.submit, got {err:?}"
    );
}
