use mandrake_view::{camera, landscape, media, model_surfaces};

pub use mandrake_view::director;

pub mod billboard;
pub mod detail;
pub mod fire;
pub mod frame_canvas;
pub mod gpu_buf;
pub mod gtao;
pub mod half;
pub mod interface_frame;
pub mod interface_present;
pub mod interface_scale;
pub mod mesh;
#[cfg(test)]
mod mesh_pick_tests;
pub mod model;
pub mod overlay;
pub mod pipeline;
pub mod point_shadow;
pub mod reflection_edge;
pub mod rife46;
pub mod scene_scale;
pub mod screen_fade;
pub mod sun_shadow;
#[cfg(test)]
#[path = "../../mandrake-common/tests/support/require_data.rs"]
pub(crate) mod test_data;
pub mod uniforms;
pub mod upload_budget;
pub mod vertex;
pub mod water;

pub use billboard::{
    BillboardRenderer, PreparedAtlasCell, TextureAtlas, atlas_max_cell_dim, build_atlas_cell_rgba,
    create_atlas_from_collection, create_atlas_from_images, create_atlas_from_images_with_offsets,
    create_texture_from_rgba, frame_to_rgba_image, grow_atlas_from_images_with_offsets,
};
pub use frame_canvas::{CANVAS_FORMAT, FrameCanvas};
#[cfg(not(target_arch = "wasm32"))]
pub use gpu_buf::OffscreenReadbackError;
pub use gpu_buf::{
    GpuUploadCtx, GrowableGpuBuffer, OffscreenTarget, ScenePassCtx, checked_rgba_len,
    clamp_extent_to_limits, clamp_rgba_image_to_limit, fit_dimensions_to_limit,
    next_grown_capacity, validate_rgba_texture,
};
pub use gtao::{
    AO_RADIUS_MAX, AO_RADIUS_MIN, AO_STRENGTH_MAX, AO_STRENGTH_MIN, AoQuality, DEFAULT_AO_RADIUS,
    DEFAULT_AO_STRENGTH, GtaoConfig, GtaoPass, GtaoUniforms,
};
pub use interface_frame::{DrawInterface, InterfaceFrame};
pub use interface_present::{InterfacePresenter, MenuCanvasGpu};
pub use interface_scale::{InterfaceScaler, ScrollDraw, set_lanczos_sharpen};
pub use mesh::{MediaVertex, OccluderRule, TerrainMesh};
pub use model::{
    ModelMesh, ModelRenderer, ModelSubMesh, ModelSubmeshes, ModelUniforms, ReflectionBatch,
    ReflectionRun, TranslucentBatch, TranslucentTriangle, TrianglePassState,
    sort_translucent_triangles, sort_translucent_triangles_on_screen,
};
pub use overlay::{OverlayDraw, OverlayImage, OverlayLayer, OverlayRenderer};
pub use pipeline::{LandscapeTexture, RenderPipelineConfig, TerrainRenderer};
pub use point_shadow::{
    MAX_SHADOWED_POINT_LIGHTS, POINT_SHADOW_ATLAS_HEIGHT, POINT_SHADOW_ATLAS_WIDTH,
    POINT_SHADOW_FACE_SIZE, POINT_SHADOW_FACES, POINT_SHADOW_NO_SLOT, POINT_SHADOW_TAN_HALF_X,
    POINT_SHADOW_TAN_HALF_Y, POINT_SHADOW_Z_NEAR, PointLightShadowAtlas, PointLightShadowUniforms,
    PointShadowFaceUniforms, PointShadowLight, PointShadowPipelines, SelectedPointShadow,
    SelectedPointShadows, face_view_proj, scene_uniform_bind_group_layout, select_shadowed_lights,
};
pub use reflection_edge::ReflectionEdge;
pub use scene_scale::{SceneScaleTarget, is_native_scale, scaled_dimensions};
pub use screen_fade::ScreenFade;
pub use sun_shadow::{
    DEFAULT_SUN_SOFTNESS, Myth2ShadowScene, SUN_PCSS_MAX_RADIUS_TEXELS, SUN_PCSS_MAX_WORLD_RADIUS,
    SUN_PCSS_PENUMBRA_PER_UNIT, SUN_SHADOW_BASE_BIAS, SUN_SHADOW_HALF_EXTENT, SUN_SHADOW_MAP_SIZE,
    SUN_SHADOW_PCF_RADIUS_TEXELS, SUN_SHADOW_SLOPE_BIAS, SunShadowBounds, SunShadowConfig,
    SunShadowFrustum, SunShadowMap, SunShadowUniforms, camera_horizontal_right_xz,
    clamped_sun_shadow_map_size, is_sun_shadow_caster_billboard, sun_shadow_bounds_for_camera,
    sun_shadow_bounds_for_camera_with_height, sun_shadow_focus,
};
#[doc(hidden)]
pub use tracing;
pub use uniforms::{MAX_LIGHTS, PointLight, SceneUniforms, TextureSampling};
pub use upload_budget::{
    BudgetedUploadQueue, DEFAULT_MAX_UPLOAD_MS_PER_FRAME, DEFAULT_MAX_UPLOADS_PER_FRAME,
    DEFAULT_STREAM_BUDGET_BYTES, DEFAULT_STREAM_BUDGET_MB, DrainReport, STREAM_BUDGET_MB_MAX,
    STREAM_BUDGET_MB_MIN, StreamingStats, UploadBudgetConfig, UploadPriority,
};
pub use vertex::{OccluderVertex, TerrainVertex};
pub use water::SharedWaterPipelines;

pub const SCENE_UNIFORMS_WGSL: &str = include_str!("../shaders/scene_uniforms.wgsl");
pub const FOG_WGSL: &str = include_str!("../shaders/fog.wgsl");

pub fn scene_constants(format: wgpu::TextureFormat) -> &'static [(&'static str, f64)] {
    if format.is_srgb() {
        &[]
    } else {
        &[("SCENE_ENCODE_SRGB", 1.0)]
    }
}

pub fn is_ten_bit(format: wgpu::TextureFormat) -> bool {
    matches!(format, wgpu::TextureFormat::Rgb10a2Unorm | CANVAS_FORMAT)
}

#[cfg(test)]
mod tests {
    use super::*;
    use mandrake_view::camera::Camera;

    #[test]
    fn test_terrain_wgsl_syntax_validation() {
        let terrain_src = TerrainRenderer::TERRAIN_SHADER_SRC;
        let module = naga::front::wgsl::parse_str(terrain_src);
        assert!(
            module.is_ok(),
            "Terrain WGSL parse failed: {:?}",
            module.err()
        );
    }

    #[test]
    fn test_occluder_wgsl_syntax_validation() {
        let module = naga::front::wgsl::parse_str(TerrainRenderer::OCCLUDER_SHADER_SRC);
        assert!(
            module.is_ok(),
            "Occluder WGSL parse failed: {:?}",
            module.err()
        );
    }

    #[test]
    fn test_billboard_wgsl_syntax_validation() {
        let billboard_src = BillboardRenderer::BILLBOARD_SHADER_SRC;
        let module = naga::front::wgsl::parse_str(billboard_src);
        assert!(
            module.is_ok(),
            "Billboard WGSL parse failed: {:?}",
            module.err()
        );
    }

    #[test]
    fn test_model_wgsl_syntax_validation() {
        let model_src = ModelRenderer::MODEL_SHADER_SRC;
        let module = naga::front::wgsl::parse_str(model_src);
        assert!(
            module.is_ok(),
            "Model WGSL parse failed: {:?}",
            module.err()
        );
    }

    #[test]
    fn test_pipeline_config_default() {
        let config = RenderPipelineConfig::default();
        assert_eq!(config.width, 1280);
        assert_eq!(config.height, 720);
        assert_eq!(config.target_format, wgpu::TextureFormat::Rgba8UnormSrgb);
        assert_eq!(config.depth_format, Some(wgpu::TextureFormat::Depth32Float));
    }

    #[test]
    fn test_camera_and_scene_uniforms_integration() {
        let camera = Camera::default();
        let uniforms = SceneUniforms::from_camera(&camera, 16.0 / 9.0);

        let eye = camera.eye_position();
        assert_eq!(uniforms.camera_pos[0], eye[0]);
        assert_eq!(uniforms.camera_pos[1], eye[1]);
        assert_eq!(uniforms.camera_pos[2], eye[2]);
        assert_eq!(uniforms.camera_pos[3], 1.0);

        assert_ne!(uniforms.view_proj[0][0], 0.0);
        assert_ne!(uniforms.view_proj[1][1], 0.0);
        assert_ne!(uniforms.view_proj[2][2], 0.0);
    }

    fn validate_wgsl_strict(
        name: &str,
        src: &str,
        caps: naga::valid::Capabilities,
        overrides: &[(&str, f64)],
    ) {
        let module = naga::front::wgsl::parse_str(src)
            .unwrap_or_else(|e| panic!("{name} WGSL parse failed: {e:?}"));
        for (_, c) in module.constants.iter() {
            if let Some(cname) = &c.name {
                assert!(
                    matches!(module.types[c.ty].inner, naga::TypeInner::Scalar(_)),
                    "{name} has non-scalar module-scope const `{cname}`: {:?}",
                    module.types[c.ty].inner
                );
            }
        }
        let info = naga::valid::Validator::new(naga::valid::ValidationFlags::all(), caps)
            .validate(&module)
            .unwrap_or_else(|e| panic!("{name} WGSL strict validation failed: {e:?}"));

        let default_constants = naga::back::PipelineConstants::default();
        let (default_mod, _) = naga::back::pipeline_constants::process_overrides(
            &module,
            &info,
            None,
            &default_constants,
        )
        .unwrap_or_else(|e| panic!("{name} default process_overrides failed: {e:?}"));
        naga::valid::Validator::new(naga::valid::ValidationFlags::all(), caps)
            .validate(&default_mod)
            .unwrap_or_else(|e| panic!("{name} post-default-override validation failed: {e:?}"));

        if !overrides.is_empty() {
            let mut active = naga::back::PipelineConstants::default();
            for &(k, v) in overrides {
                active.insert(k.to_string(), v);
            }
            let (override_mod, _) =
                naga::back::pipeline_constants::process_overrides(&module, &info, None, &active)
                    .unwrap_or_else(|e| panic!("{name} active process_overrides failed: {e:?}"));
            naga::valid::Validator::new(naga::valid::ValidationFlags::all(), caps)
                .validate(&override_mod)
                .unwrap_or_else(|e| panic!("{name} post-active-override validation failed: {e:?}"));
        }
    }

    #[test]
    fn all_mandrake_render_shaders_pass_strict_naga_validation() {
        let empty = naga::valid::Capabilities::empty();
        let fp16_unpack = naga::valid::Capabilities::SHADER_FLOAT16_IN_FLOAT32;
        let srgb: &[(&str, f64)] = &[("SCENE_ENCODE_SRGB", 1.0)];
        let billboard_overrides: &[(&str, f64)] = &[
            ("SCENE_ENCODE_SRGB", 1.0),
            ("SKIP_FIRE_BILLBOARDS", 1.0),
            ("SPRITE_HEIGHT_FOG_AFTER", 1.0),
        ];
        let water_bed_overrides: &[(&str, f64)] =
            &[("SCENE_ENCODE_SRGB", 1.0), ("WATER_DITHER_LEVELS", 1023.0)];
        let water_cat4_overrides: &[(&str, f64)] = &[
            ("SCENE_ENCODE_SRGB", 1.0),
            ("WATER_SRGB", 1.0),
            ("SKIP_FIRE_BILLBOARDS", 1.0),
            ("SPRITE_HEIGHT_FOG_AFTER", 1.0),
        ];
        let fire_post_overrides: &[(&str, f64)] = &[("FIRE_ENCODE_SRGB", 1.0)];

        type ShaderSpec<'a> = (
            &'a str,
            &'a str,
            naga::valid::Capabilities,
            &'a [(&'a str, f64)],
        );
        let shaders: &[ShaderSpec<'_>] = &[
            ("screen_fade", screen_fade::SHADER, empty, &[]),
            ("screen_fade_color", screen_fade::COLOR_SHADER, empty, &[]),
            ("frame_canvas", frame_canvas::SHADER, empty, &[]),
            ("overlay", OverlayRenderer::SHADER_SRC, empty, &[]),
            (
                "interface_backdrop",
                interface_present::BACKDROP_SHADER_SRC,
                empty,
                &[],
            ),
            ("interface_scale", InterfaceScaler::SHADER_SRC, empty, &[]),
            (
                "interface_fsr1",
                InterfaceScaler::FSR1_SHADER_SRC,
                empty,
                &[],
            ),
            ("scene_scale_blit", scene_scale::BLIT_SHADER, empty, &[]),
            ("rife46", rife46::RIFE46_SHADER_SRC, fp16_unpack, &[]),
            ("terrain", TerrainRenderer::TERRAIN_SHADER_SRC, empty, srgb),
            ("occluder", TerrainRenderer::OCCLUDER_SHADER_SRC, empty, &[]),
            ("media_scatter", mesh::MEDIA_SCATTER_SHADER_SRC, empty, &[]),
            ("model", ModelRenderer::MODEL_SHADER_SRC, empty, srgb),
            (
                "billboard_single",
                BillboardRenderer::BILLBOARD_SHADER_SRC,
                empty,
                billboard_overrides,
            ),
            (
                "billboard_multi",
                BillboardRenderer::BILLBOARD_MULTI_SHADER_SRC,
                empty,
                billboard_overrides,
            ),
            ("reflection_edge", ReflectionEdge::SHADER_SRC, empty, &[]),
            ("gtao_raw", GtaoPass::GTAO_SHADER_SRC, empty, &[]),
            ("gtao_blur", GtaoPass::GTAO_BLUR_SHADER_SRC, empty, &[]),
            ("gtao_apply", GtaoPass::GTAO_APPLY_SHADER_SRC, empty, srgb),
            (
                "fire_sprite",
                fire::FireShading::FIRE_SPRITE_SHADER_SRC,
                empty,
                billboard_overrides,
            ),
            (
                "fire_sprite_multi",
                fire::FireShading::FIRE_SPRITE_MULTI_SHADER_SRC,
                empty,
                billboard_overrides,
            ),
            (
                "fire_embers",
                fire::FireShading::FIRE_EMBERS_SHADER_SRC,
                empty,
                srgb,
            ),
            (
                "fire_distort",
                fire::FireShading::FIRE_DISTORT_SHADER_SRC,
                empty,
                srgb,
            ),
            (
                "fire_post",
                fire::FireShading::FIRE_POST_SHADER_SRC,
                empty,
                fire_post_overrides,
            ),
            (
                "point_shadow_depth_single",
                PointLightShadowAtlas::DEPTH_SINGLE_SHADER_SRC,
                empty,
                &[],
            ),
            (
                "point_shadow_depth_multi",
                PointLightShadowAtlas::DEPTH_MULTI_SHADER_SRC,
                empty,
                &[],
            ),
            (
                "water_combined",
                water::WaterShading::SHADER_SRC,
                empty,
                water_bed_overrides,
            ),
            (
                "water_refl_half_combined",
                water::WaterShading::REFL_HALF_SHADER_SRC,
                empty,
                srgb,
            ),
            ("water_fft", water::fft::SHADER_SRC, empty, &[]),
            ("water_ripples", water::ripples::SHADER_SRC, empty, &[]),
            ("water_ssr", water::SSR_SHADER_SRC, empty, &[]),
            (
                "water_category4",
                water::WaterCategory4::SHADER_SRC,
                empty,
                water_cat4_overrides,
            ),
            ("water_vs_bed", water::VS_BED_SHADER_SRC, empty, &[]),
            ("water_vs_surface", water::VS_SURFACE_SHADER_SRC, empty, &[]),
            ("water_fs_simple", water::FS_SIMPLE_SHADER_SRC, empty, &[]),
            (
                "water_fs_bed_media",
                water::FS_BED_MEDIA_SHADER_SRC,
                empty,
                srgb,
            ),
            (
                "water_fs_bed_under",
                water::FS_BED_UNDER_SHADER_SRC,
                empty,
                water_bed_overrides,
            ),
            (
                "water_fs_surface",
                water::FS_SURFACE_SHADER_SRC,
                empty,
                srgb,
            ),
            ("water_fs_wet", water::FS_WET_SHADER_SRC, empty, srgb),
            (
                "water_fs_refl_half",
                water::FS_REFL_HALF_SHADER_SRC,
                empty,
                srgb,
            ),
            (
                "water_fs_non_physical",
                water::FS_NON_PHYSICAL_SHADER_SRC,
                empty,
                srgb,
            ),
            (
                "water_vs_low_surface",
                water::VS_LOW_SURFACE_SHADER_SRC,
                empty,
                &[],
            ),
            (
                "water_fs_low_surface",
                water::FS_LOW_SURFACE_SHADER_SRC,
                empty,
                srgb,
            ),
            (
                "water_fs_low_bed_under",
                water::FS_LOW_BED_UNDER_SHADER_SRC,
                empty,
                water_bed_overrides,
            ),
        ];

        assert_eq!(shaders.len(), 44);
        for &(name, src, caps, overrides) in shaders {
            validate_wgsl_strict(name, src, caps, overrides);
        }
    }
}
