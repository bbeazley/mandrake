use std::collections::HashMap;

use mandrake_common::FourCC;
use mandrake_m3_render::tree_sway::{
    ExplosionWaveInput, ExplosionWaveSlice, ExplosionWaveTracker, TreeSwayInstance,
};
use mandrake_m3_render::{
    M3DetailRenderer, M3GpuStaticPart, M3GroundMarkerDraw, M3GroundMarkerRenderer, M3ModelRenderer,
    M3ModelUniforms, M3SelectionAnimState, M3SelectionRenderer, M3SelectionTeamKind,
    M3SelectionUnitDraw, M3ShadowMapRenderer, M3TerrainStainSurface, M3WaterRenderer,
};
use mandrake_m3_sim::M3SimSnapshot;
use mandrake_render::{
    BillboardRenderer, LandscapeTexture, PointLight, RenderPipelineConfig, SceneUniforms,
    TerrainMesh, TerrainRenderer,
};
use mandrake_tag::TagArchive;
use mandrake_tag::m3::{LoliTag, M3ProjectileTag, M3UnitTag, TxstTag};
use mandrake_tag::media::MediaDefinition;
use mandrake_tag::mesh::MeshFog;
use mandrake_view::camera::Camera;
use mandrake_view::m3::{
    M3LocalLightParams, M3WaterParams, SkanPoseBlend, build_m3_detail_map, build_m3_landscape_rgba,
    build_m3_terrain_lightmap_rgba, extract_m3_water_textures, m3_bone_matrix_yup, m3_mat4_mul,
    m3_model_matrix, m3_model_matrix_ypr, skan_animation_frame_count,
};
use mandrake_view::media::{MediaSurface, MediaWobble};
use tracing::{info, warn};

use crate::m3_hud::{M3HudGpu, M3HudState};
use crate::ui_scale::{UiFilter, UiScale};

use super::effects::{
    DynamicBoneEffect, DynamicEffectOwner, DynamicLpgrInput, DynamicLpgrKey, FootprintStamp,
    LpgrChainInfo, M3DynamicEffects, M3EffectSystem, M3FootprintTracker, M3GrspSystem,
    M3LightningSystem, M3ProjectileSprites, M3WeatherRain, TrackedProjectile, build_effect_system,
    mons_ambient_lpgr_tag, walk_lpgr_chain,
};
use super::hud_sync::{MONSTER_ACTION_DEAD, MONSTER_ACTION_DYING};
use super::map::{M3LocalLight, M3Map, SkmdCacheKey, collect_placed_models_and_lights, tag_data};
use super::picking::monster_is_hidden_submerged_enemy;
use super::skmd::{
    BoneEffectTag, CachedSkmd, PlacedModel, interpolate_monster_transform,
    interpolate_projectile_transform, interpolate_skan_pose, load_skmd_gpu, m3_fixed_to_world,
};
use super::textures::{load_m3_ground_marker_renderer, load_m3_selection_renderer};

pub(super) const BASE_MODEL_CULL_RADIUS: f32 = 40.0;

pub(super) struct DynamicModelSlot {
    pub(super) buffer: wgpu::Buffer,
    pub(super) bind_group: wgpu::BindGroup,
}

pub(super) type UnitTeamColors = (Option<[u8; 3]>, Option<[u8; 3]>);

pub(super) struct DynamicVertexSlot {
    pub(super) buffer: wgpu::Buffer,
    pub(super) capacity_bytes: usize,
}

#[derive(Clone, Copy)]
pub(super) enum PoseBufferRef {
    Cached((usize, usize)),
    DynamicVb(usize),
}

pub(super) type VisibleStaticEntry = (usize, (usize, usize));
pub(super) type VisibleModelEntry = (usize, usize, usize, PoseBufferRef);
pub(super) type StaticAttachmentEntry = (
    usize,
    usize,
    (usize, usize),
    [[f32; 4]; 4],
    Option<[u8; 3]>,
    Option<[u8; 3]>,
    usize,
);
pub(super) type LpgrLightEntry = (
    (DynamicEffectOwner, FourCC, usize),
    [f32; 3],
    f32,
    f32,
    std::sync::Arc<LpgrChainInfo>,
);
pub(super) type DetachedLightEntry = ([f32; 3], f32, f32, FourCC, f32);

pub(super) fn flicker_multiplier(t_sec: f32, phase: f32) -> f32 {
    0.92 + 0.08 * (t_sec * 11.0 + phase * 2.7).sin() + 0.05 * (t_sec * 19.0 + phase * 5.3).cos()
}

pub(super) fn light_sort_key(pl: &PointLight, cam_target: [f32; 3]) -> f32 {
    ((pl.pos[0] - cam_target[0]).powi(2) + (pl.pos[2] - cam_target[2]).powi(2)).sqrt() - pl.pos[3]
}

const MESH_ENVMAP_TXST_OFFSET: usize = 0x208;
const DEFAULT_ENVMAP_TXST: FourCC = FourCC(*b"chro");

pub(super) fn load_m3_mesh_envmap_rgba(
    archive: &TagArchive,
    mesh_id: FourCC,
) -> Option<(u32, u32, Vec<u8>)> {
    let mesh_env_id = tag_data(archive, b"mesh", mesh_id).and_then(|raw| {
        let bytes: [u8; 4] = raw
            .get(MESH_ENVMAP_TXST_OFFSET..MESH_ENVMAP_TXST_OFFSET + 4)?
            .try_into()
            .ok()?;
        if bytes == [0xff; 4] || bytes == [0; 4] {
            None
        } else {
            Some(FourCC(bytes))
        }
    });
    let decode = |id: FourCC| -> Option<(u32, u32, Vec<u8>)> {
        let data = tag_data(archive, b"txst", id)?;
        let txst = TxstTag::from_bytes(&data).ok()?;
        let tex = txst.stacks.first()?.textures.first()?;
        let rgba = tex.decode_rgba().ok()?;
        Some((u32::from(tex.width), u32::from(tex.height), rgba))
    };
    mesh_env_id
        .and_then(decode)
        .or_else(|| decode(DEFAULT_ENVMAP_TXST))
}

pub(super) struct M3GpuScene {
    pub(super) terrain_renderer: TerrainRenderer,
    pub(super) m3_detail: Option<M3DetailRenderer>,
    pub(super) m3_model_renderer: M3ModelRenderer,
    pub(super) shadow_map: M3ShadowMapRenderer,
    pub(super) water: Option<M3WaterRenderer>,
    pub(super) lowered_terrain_vb: Option<wgpu::Buffer>,
    pub(super) lowered_terrain_verts: Option<Vec<mandrake_render::TerrainVertex>>,
    pub(super) applied_mesh_height_epoch: u64,
    pub(super) billboard_renderer: BillboardRenderer,
    pub(super) terrain_mesh: TerrainMesh,
    pub(super) landscape_tex: Option<LandscapeTexture>,
    pub(super) terrain_stains: Option<M3TerrainStainSurface>,
    pub(super) stain_txst_cache: HashMap<FourCC, Vec<(u32, u32, Vec<u8>)>>,
    pub(super) painted_blood_marks: usize,
    pub(super) painted_ground_stains: usize,
    pub(super) footprint_tracker: M3FootprintTracker,
    pub(super) scratch_footprints: Vec<FootprintStamp>,
    pub(super) scratch_stain_dirty: Vec<mandrake_view::landscape::PixelRect>,
    pub(super) render_frame_id: u64,
    pub(super) skmd_cache: Vec<CachedSkmd>,
    pub(super) skmd_indices: HashMap<SkmdCacheKey, Option<usize>>,
    pub(super) unit_colors: HashMap<FourCC, UnitTeamColors>,
    pub(super) mons_ambient_lpgr: HashMap<FourCC, Option<FourCC>>,
    pub(super) loli_cache: HashMap<FourCC, Option<(M3LocalLightParams, bool)>>,
    pub(super) lpgr_cache: HashMap<FourCC, std::sync::Arc<LpgrChainInfo>>,
    pub(super) extinguished_lpgrs: std::collections::HashSet<DynamicLpgrKey>,
    pub(super) last_lpgr_tick: u32,
    pub(super) last_lpgr_spawn_id: u64,
    pub(super) proj_flags: HashMap<FourCC, u32>,
    pub(super) proj_contrail_lpgr: HashMap<FourCC, Option<FourCC>>,
    pub(super) proj_detonation_lpgr: HashMap<FourCC, Option<FourCC>>,
    pub(super) active_projectiles: HashMap<usize, TrackedProjectile>,
    pub(super) scratch_next_projectiles: HashMap<usize, TrackedProjectile>,
    pub(super) next_detached_seed: u32,
    pub(super) placed_models: Vec<PlacedModel>,
    pub(super) dynamic_slots: Vec<DynamicModelSlot>,
    pub(super) dynamic_vb_slots: Vec<DynamicVertexSlot>,
    pub(super) scratch_verts: Vec<mandrake_view::model::ModelVertex>,
    pub(super) scratch_bones: Vec<[[f32; 4]; 4]>,
    pub(super) scratch_skan_world: Vec<[[f32; 4]; 4]>,
    pub(super) scratch_qv: Vec<[f32; 4]>,
    pub(super) prev_proj_lookup: HashMap<usize, usize>,
    pub(super) prev_proj_lookup_key: Option<(u32, usize)>,
    pub(super) scratch_candidate_lights: Vec<(f32, PointLight)>,
    pub(super) scratch_visible_static: Vec<VisibleStaticEntry>,
    pub(super) scratch_visible_scenery: Vec<VisibleModelEntry>,
    pub(super) scratch_visible_dynamic: Vec<VisibleModelEntry>,
    pub(super) scratch_visible_translucent: Vec<VisibleModelEntry>,
    pub(super) scratch_dynamic_lpgrs: Vec<DynamicBoneEffect>,
    pub(super) scratch_static_attachments: Vec<StaticAttachmentEntry>,
    pub(super) scratch_dynamic_emitters: Vec<DynamicLpgrInput>,
    pub(super) scratch_lpgr_lights: Vec<LpgrLightEntry>,
    pub(super) scratch_detached_lights: Vec<DetachedLightEntry>,
    pub(super) scratch_mana_by_hud_unit: Vec<Option<f32>>,
    pub(super) scratch_selection_units: Vec<M3SelectionUnitDraw>,
    pub(super) target_object_highlight: Option<M3SelectionUnitDraw>,
    pub(super) tree_sway: HashMap<usize, TreeSwayInstance>,
    pub(super) explosion_tracker: ExplosionWaveTracker,
    pub(super) last_sway_tick: Option<u32>,
    pub(super) scratch_sway_inputs: Vec<ExplosionWaveInput>,
    pub(super) scratch_sway_waves: Vec<ExplosionWaveSlice>,
    pub(super) local_lights: Vec<M3LocalLight>,
    pub(super) effects: Option<M3EffectSystem>,
    pub(super) dynamic_effects: M3DynamicEffects,
    pub(super) proj_sprites: M3ProjectileSprites,
    pub(super) lightning: Option<M3LightningSystem>,
    pub(super) ground_markers: Option<M3GroundMarkerRenderer>,
    pub(super) selection_rings: Option<M3SelectionRenderer>,
    pub(super) scen_count: usize,
    pub(super) unit_count: usize,
    pub(super) grsp: Option<M3GrspSystem>,
    pub(super) weather_rain: Option<M3WeatherRain>,
    pub(super) hud: M3HudGpu,
    pub(super) fog: MeshFog,
    pub(super) clear_color: wgpu::Color,
}

impl M3GpuScene {
    pub(super) fn new(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        map: &M3Map,
        scene_format: wgpu::TextureFormat,
        interface_format: wgpu::TextureFormat,
        size: (u32, u32),
        live_sim: bool,
    ) -> Self {
        let config = RenderPipelineConfig {
            width: size.0,
            height: size.1,
            target_format: scene_format,
            depth_format: Some(wgpu::TextureFormat::Depth32Float),
        };

        let terrain_renderer = TerrainRenderer::new(device, queue, &config);
        let mut m3_model_renderer = M3ModelRenderer::new(
            device,
            queue,
            &terrain_renderer.uniform_bind_group_layout,
            &config,
        );
        let billboard_renderer = BillboardRenderer::new(
            device,
            queue,
            &RenderPipelineConfig {
                target_format: interface_format,
                ..config.clone()
            },
        );

        let medi_def = map.mesh.media_tag.and_then(|id| {
            let raw = tag_data(&map.archive, b"medi", id)?;
            let def = MediaDefinition::from_bytes(id, &raw).ok()?;
            let surface = MediaSurface {
                mesh_flags: 0,
                wobble: MediaWobble::from_media_bytes(&raw),
            };
            let water_params = M3WaterParams::from_medi_bytes(&raw).unwrap_or_default();
            Some((def, surface, water_params))
        });
        let terrain_mesh = TerrainMesh::from_mesh_tag(
            device,
            &map.mesh.mesh,
            1.0,
            medi_def.as_ref().map(|(_, s, _)| *s),
            None,
        );

        let water = if terrain_mesh.num_media_indices > 0 {
            medi_def
                .as_ref()
                .and_then(|(def, _, water_params)| {
                    let txst_id = def.collection_reference?;
                    let data = tag_data(&map.archive, b"txst", txst_id)?;
                    let txst = TxstTag::from_bytes(&data).ok()?;
                    let textures = extract_m3_water_textures(&txst);
                    textures[0].as_ref()?;
                    Some((*water_params, textures))
                })
                .map(|(water_params, textures)| {
                    let renderer = M3WaterRenderer::new(
                        device,
                        queue,
                        &terrain_renderer.uniform_bind_group_layout,
                        &RenderPipelineConfig {
                            target_format: interface_format,
                            ..config.clone()
                        },
                        &map.mesh.mesh,
                        &map.light,
                        &water_params,
                        &textures,
                    );
                    let layer_count = textures.iter().filter(|t| t.is_some()).count();
                    info!(
                        "Myth III: water surface enabled ({} indices, {} txst layers)",
                        renderer.num_indices, layer_count
                    );
                    renderer
                })
        } else {
            None
        };

        let lowered_terrain_vb =
            if water.is_some() || M3WaterRenderer::mesh_has_render_height_offsets(&map.mesh.mesh) {
                Some(M3WaterRenderer::create_lowered_terrain_buffer(
                    device,
                    &terrain_mesh,
                    &map.mesh.mesh,
                ))
            } else {
                None
            };

        let terrain_txst = map
            .mesh
            .terrain_txst
            .and_then(|id| tag_data(&map.archive, b"txst", id))
            .and_then(|d| TxstTag::from_bytes(&d).ok());
        let landscape_rgba = terrain_txst
            .as_ref()
            .and_then(|txst| build_m3_landscape_rgba(&map.mesh.mesh, txst, None));
        let landscape_tex = landscape_rgba.as_ref().map(|(w, h, rgba)| {
            terrain_renderer.create_landscape_texture(device, queue, *w, *h, rgba)
        });
        if landscape_tex.is_none() {
            warn!(
                "Myth III: failed to build terrain texture from txst {:?}",
                map.mesh.terrain_txst
            );
        }

        let hud = M3HudGpu::new(
            device,
            queue,
            &map.archive,
            &map.mesh,
            landscape_rgba
                .as_ref()
                .map(|(w, h, b)| (*w, *h, b.as_slice())),
            interface_format,
        );

        let m3_detail = terrain_txst.as_ref().and_then(|t_txst| {
            let detail_id = map.mesh.detail_txst?;
            let d_bytes = tag_data(&map.archive, b"txst", detail_id)?;
            let d_txst = TxstTag::from_bytes(&d_bytes).ok()?;
            build_m3_detail_map(&map.mesh.mesh, t_txst, &d_txst)
        });
        if let Some(detail) = m3_detail.as_ref() {
            info!(
                "Myth III: {} detail layers ({}x{} masks) from txst {:?}",
                detail.layers.len(),
                detail.mask_width,
                detail.mask_height,
                map.mesh.detail_txst,
            );
        }
        let (lm_w, lm_h, lm_rgba) = build_m3_terrain_lightmap_rgba(&map.mesh.mesh, &map.light);
        let m3_detail = Some(M3DetailRenderer::new(
            device,
            queue,
            &terrain_renderer,
            m3_detail.as_ref(),
            (lm_w, lm_h, &lm_rgba),
        ));

        m3_model_renderer.update_light(queue, &map.light);
        if let Some((ew, eh, ergba)) = load_m3_mesh_envmap_rgba(&map.archive, map.mesh.mesh.mesh_id)
        {
            m3_model_renderer.set_envmap(device, queue, ew, eh, &ergba);
        }

        let (
            skmd_cache,
            skmd_indices,
            placed_models,
            local_lights,
            raw_emitters,
            scen_count,
            unit_count,
        ) = collect_placed_models_and_lights(map, device, queue, &m3_model_renderer, !live_sim);

        let shadow_map = M3ShadowMapRenderer::new(
            device,
            &terrain_renderer.uniform_bind_group_layout,
            &m3_model_renderer,
            &config,
        );

        let effects = build_effect_system(
            &map.archive,
            &map.mesh.mesh,
            &raw_emitters,
            device,
            queue,
            &billboard_renderer,
        );

        let grsp = M3GrspSystem::new(map, device, queue, &billboard_renderer);
        let weather_rain = M3WeatherRain::new(map, device, queue, &billboard_renderer);
        let overlay_pipeline_config = RenderPipelineConfig {
            target_format: interface_format,
            ..config.clone()
        };
        let ground_markers = load_m3_ground_marker_renderer(
            &map.archive,
            device,
            queue,
            &terrain_renderer.uniform_bind_group_layout,
            &overlay_pipeline_config,
        );
        let selection_rings = load_m3_selection_renderer(
            &map.archive,
            device,
            queue,
            &terrain_renderer.uniform_bind_group_layout,
            &overlay_pipeline_config,
        );
        let lightning = M3LightningSystem::new(
            &map.archive,
            device,
            queue,
            &terrain_renderer.uniform_bind_group_layout,
            &overlay_pipeline_config,
        );

        let clear_color = wgpu::Color {
            r: f64::from(map.light.shadow_color[0]),
            g: f64::from(map.light.shadow_color[1]),
            b: f64::from(map.light.shadow_color[2]),
            a: 1.0,
        };

        let terrain_stains = landscape_rgba.map(|(w, h, rgba)| {
            M3TerrainStainSurface::new(
                w,
                h,
                map.mesh.mesh.cell_width,
                map.mesh.mesh.cell_height,
                rgba,
            )
        });

        Self {
            terrain_renderer,
            m3_detail,
            m3_model_renderer,
            shadow_map,
            water,
            lowered_terrain_vb,
            lowered_terrain_verts: None,
            applied_mesh_height_epoch: 0,
            billboard_renderer,
            terrain_mesh,
            landscape_tex,
            terrain_stains,
            stain_txst_cache: HashMap::new(),
            painted_blood_marks: 0,
            painted_ground_stains: 0,
            footprint_tracker: M3FootprintTracker::default(),
            scratch_footprints: Vec::new(),
            scratch_stain_dirty: Vec::new(),
            render_frame_id: 0,
            skmd_cache,
            skmd_indices,
            unit_colors: HashMap::new(),
            mons_ambient_lpgr: HashMap::new(),
            loli_cache: HashMap::new(),
            lpgr_cache: HashMap::new(),
            extinguished_lpgrs: std::collections::HashSet::new(),
            last_lpgr_tick: 0,
            last_lpgr_spawn_id: 0,
            proj_flags: HashMap::new(),
            proj_contrail_lpgr: HashMap::new(),
            proj_detonation_lpgr: HashMap::new(),
            active_projectiles: HashMap::new(),
            scratch_next_projectiles: HashMap::new(),
            next_detached_seed: 1,
            placed_models,
            dynamic_slots: Vec::new(),
            dynamic_vb_slots: Vec::new(),
            scratch_verts: Vec::new(),
            scratch_bones: Vec::new(),
            scratch_skan_world: Vec::new(),
            scratch_qv: Vec::new(),
            prev_proj_lookup: HashMap::new(),
            prev_proj_lookup_key: None,
            scratch_candidate_lights: Vec::new(),
            scratch_visible_static: Vec::new(),
            scratch_visible_scenery: Vec::new(),
            scratch_visible_dynamic: Vec::new(),
            scratch_visible_translucent: Vec::new(),
            scratch_dynamic_lpgrs: Vec::new(),
            scratch_static_attachments: Vec::new(),
            scratch_dynamic_emitters: Vec::new(),
            scratch_lpgr_lights: Vec::new(),
            scratch_detached_lights: Vec::new(),
            scratch_mana_by_hud_unit: Vec::new(),
            scratch_selection_units: Vec::new(),
            target_object_highlight: None,
            tree_sway: HashMap::new(),
            explosion_tracker: ExplosionWaveTracker::default(),
            last_sway_tick: None,
            scratch_sway_inputs: Vec::new(),
            scratch_sway_waves: Vec::new(),
            local_lights,
            effects,
            dynamic_effects: M3DynamicEffects::new(),
            proj_sprites: M3ProjectileSprites::new(),
            lightning,
            ground_markers,
            selection_rings,
            scen_count,
            unit_count,
            grsp,
            weather_rain,
            hud,
            // The original Myth III renderer does not apply the legacy mesh header fog fields.
            fog: MeshFog::default(),
            clear_color,
        }
    }

    pub(super) fn grsp_count(&self) -> u32 {
        self.grsp.as_ref().map_or(0, |g| g.instances_buf.count)
    }

    pub(super) fn unit_team_colors(
        &mut self,
        archive: &TagArchive,
        unit_tag: FourCC,
    ) -> (Option<[u8; 3]>, Option<[u8; 3]>) {
        *self.unit_colors.entry(unit_tag).or_insert_with(|| {
            tag_data(archive, b"unit", unit_tag)
                .and_then(|raw| M3UnitTag::from_bytes(&raw).ok())
                .map_or((None, None), |u| (u.primary_color, u.secondary_color))
        })
    }

    pub(super) fn resolve_mons_ambient_lpgr(
        &mut self,
        archive: &TagArchive,
        mons_tag: FourCC,
    ) -> Option<FourCC> {
        *self
            .mons_ambient_lpgr
            .entry(mons_tag)
            .or_insert_with(|| mons_ambient_lpgr_tag(archive, mons_tag))
    }

    pub(super) fn resolve_proj_contrail_lpgr(
        &mut self,
        archive: &TagArchive,
        proj_tag: FourCC,
    ) -> Option<FourCC> {
        *self.proj_contrail_lpgr.entry(proj_tag).or_insert_with(|| {
            let raw = tag_data(archive, b"proj", proj_tag)?;
            let def = M3ProjectileTag::from_bytes(proj_tag, &raw).ok()?;
            let lpgr_id = def.local_proj_group?;
            archive
                .find_tag_by_id(FourCC::new(*b"lpgr"), lpgr_id)
                .map(|_| lpgr_id)
        })
    }

    pub(super) fn resolve_proj_detonation_lpgr(
        &mut self,
        archive: &TagArchive,
        proj_tag: FourCC,
    ) -> Option<FourCC> {
        *self
            .proj_detonation_lpgr
            .entry(proj_tag)
            .or_insert_with(|| {
                let raw = tag_data(archive, b"proj", proj_tag)?;
                let def = M3ProjectileTag::from_bytes(proj_tag, &raw).ok()?;
                let prgr_id = def.detonation_group?;
                let prgr_raw = tag_data(archive, b"prgr", prgr_id)?;
                let prgr = mandrake_tag::projectile::ProjectileGroupDefinition::from_bytes(
                    prgr_id, &prgr_raw,
                )
                .ok()?;
                let lpgr_id = prgr.local_group?;
                archive
                    .find_tag_by_id(FourCC::new(*b"lpgr"), lpgr_id)
                    .map(|_| lpgr_id)
            })
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn ensure_skmd(
        &mut self,
        archive: &TagArchive,
        skmd_id: FourCC,
        preferred_state: &str,
        primary_color: Option<[u8; 3]>,
        secondary_color: Option<[u8; 3]>,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
    ) -> Option<usize> {
        let key = (skmd_id, primary_color, secondary_color);
        if let Some(&cached) = self.skmd_indices.get(&key) {
            return cached;
        }
        let loaded = load_skmd_gpu(
            archive,
            skmd_id,
            preferred_state,
            primary_color,
            secondary_color,
            device,
            queue,
            &self.m3_model_renderer,
        )
        .map(|gpu| {
            let idx = self.skmd_cache.len();
            self.skmd_cache.push(gpu);
            idx
        });
        self.skmd_indices.insert(key, loaded);
        loaded
    }

    pub(super) fn resolve_loli_light(
        &mut self,
        archive: &TagArchive,
        tag_id: FourCC,
    ) -> Option<(M3LocalLightParams, bool)> {
        if let Some(&cached) = self.loli_cache.get(&tag_id) {
            return cached;
        }
        let resolved = tag_data(archive, b"loli", tag_id)
            .and_then(|raw| LoliTag::from_bytes(&raw).ok())
            .or_else(|| {
                let chain = walk_lpgr_chain(archive, tag_id);
                let first = chain.lights.first()?.loli_tag;
                let raw = tag_data(archive, b"loli", first)?;
                LoliTag::from_bytes(&raw).ok()
            })
            .map(|loli| {
                (
                    M3LocalLightParams::from_loli(&loli),
                    (loli.flags & 0x0f) != 0,
                )
            });
        self.loli_cache.insert(tag_id, resolved);
        resolved
    }

    pub(super) fn upload_dynamic_vb(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        vb_cursor: &mut usize,
    ) -> usize {
        let slot_idx = *vb_cursor;
        *vb_cursor += 1;
        let byte_len = std::mem::size_of_val(self.scratch_verts.as_slice());
        if slot_idx < self.dynamic_vb_slots.len() {
            if self.dynamic_vb_slots[slot_idx].capacity_bytes < byte_len {
                let cap = byte_len.next_power_of_two().max(4096);
                self.dynamic_vb_slots[slot_idx] = DynamicVertexSlot {
                    buffer: self
                        .m3_model_renderer
                        .create_dynamic_vertex_buffer(device, cap),
                    capacity_bytes: cap,
                };
            }
            self.m3_model_renderer.update_dynamic_vertices(
                queue,
                &self.dynamic_vb_slots[slot_idx].buffer,
                &self.scratch_verts,
            );
        } else {
            let cap = byte_len.next_power_of_two().max(4096);
            let buffer = self
                .m3_model_renderer
                .create_dynamic_vertex_buffer(device, cap);
            self.m3_model_renderer
                .update_dynamic_vertices(queue, &buffer, &self.scratch_verts);
            self.dynamic_vb_slots.push(DynamicVertexSlot {
                buffer,
                capacity_bytes: cap,
            });
        }
        slot_idx
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn skin_or_cache_pose(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        skmd_idx: usize,
        part_idx: usize,
        pose: SkanPoseBlend,
        frame_id: u64,
        vb_cursor: &mut usize,
    ) -> PoseBufferRef {
        let nearest = pose.frame.round();
        let is_exact_integer = pose.blend_weight <= 1e-4 && (pose.frame - nearest).abs() <= 1e-4;
        if is_exact_integer || self.skmd_cache[skmd_idx].skan.is_none() {
            let frame_idx = nearest.max(0.0) as usize;
            let key = self.skmd_cache[skmd_idx].ensure_pose_with_mode(
                device,
                &self.m3_model_renderer,
                pose.anim_index,
                frame_idx,
                pose.clamp,
                frame_id,
            );
            return PoseBufferRef::Cached(key);
        }
        let cached = &self.skmd_cache[skmd_idx];
        if let Some(part) = cached.parts.get(part_idx) {
            part.prepared.skin_pose_into(
                cached.skan.as_ref(),
                Some(&part.skan_bone_map),
                pose,
                &mut self.scratch_verts,
                &mut self.scratch_bones,
                &mut self.scratch_skan_world,
                &mut self.scratch_qv,
            );
            let vb_idx = self.upload_dynamic_vb(device, queue, vb_cursor);
            PoseBufferRef::DynamicVb(vb_idx)
        } else {
            PoseBufferRef::Cached((0, 0))
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn collect_part_lpgrs(
        &self,
        owner: DynamicEffectOwner,
        slot_base: usize,
        skmd_idx: usize,
        part_idx: usize,
        pose_ref: PoseBufferRef,
        world_matrix: [[f32; 4]; 4],
        seed: usize,
        owner_color: Option<[u8; 3]>,
        out: &mut Vec<DynamicBoneEffect>,
    ) {
        let Some(cached) = self.skmd_cache.get(skmd_idx) else {
            return;
        };
        let Some(part) = cached.parts.get(part_idx) else {
            return;
        };
        if part.lpgr_attachments.is_empty() {
            return;
        }
        let part_scale = part.prepared.part_scale();
        match pose_ref {
            PoseBufferRef::Cached(pose_key) => {
                let Some(lpgr_mats) = cached
                    .pose_cache
                    .get(&pose_key)
                    .and_then(|p| p.lpgr_bones.get(part_idx))
                else {
                    return;
                };
                for (att_i, (&(_, lpgr_tag), &bone_zup)) in part
                    .lpgr_attachments
                    .iter()
                    .zip(lpgr_mats.iter())
                    .enumerate()
                {
                    let bone_yup = m3_bone_matrix_yup(bone_zup, part_scale, 1.0);
                    let bone_world = m3_mat4_mul(world_matrix, bone_yup);
                    let pos = [bone_world[3][0], bone_world[3][1], bone_world[3][2]];
                    let phase = (seed as f32) * 1.73 + (att_i as f32) * 0.61;
                    out.push(DynamicBoneEffect {
                        owner,
                        slot: slot_base + att_i,
                        pos,
                        tag: lpgr_tag,
                        phase,
                        owner_color,
                    });
                }
            }
            PoseBufferRef::DynamicVb(_) => {
                for (att_i, &(bi, lpgr_tag)) in part.lpgr_attachments.iter().enumerate() {
                    let Some(&bone_zup) = self.scratch_bones.get(bi) else {
                        continue;
                    };
                    let bone_yup = m3_bone_matrix_yup(bone_zup, part_scale, 1.0);
                    let bone_world = m3_mat4_mul(world_matrix, bone_yup);
                    let pos = [bone_world[3][0], bone_world[3][1], bone_world[3][2]];
                    let phase = (seed as f32) * 1.73 + (att_i as f32) * 0.61;
                    out.push(DynamicBoneEffect {
                        owner,
                        slot: slot_base + att_i,
                        pos,
                        tag: lpgr_tag,
                        phase,
                        owner_color,
                    });
                }
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn emit_attached_skmds(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        archive: &TagArchive,
        owner: DynamicEffectOwner,
        parent_skmd_idx: usize,
        parent_part_idx: usize,
        parent_pose_ref: PoseBufferRef,
        parent_world: [[f32; 4]; 4],
        primary_color: Option<[u8; 3]>,
        secondary_color: Option<[u8; 3]>,
        attached_parts: &[u16],
        runtime_attached: Option<&[mandrake_m3_sim::M3AttachedSkmdSnapshot]>,
        seed: usize,
        sim_tick: u32,
        depth: usize,
        slot_cursor: &mut usize,
        visible_dynamic: &mut Vec<(usize, usize, usize, PoseBufferRef)>,
        dynamic_lpgrs: &mut Vec<DynamicBoneEffect>,
    ) {
        if depth >= 4 {
            return;
        }
        let Some(parent_cached) = self.skmd_cache.get(parent_skmd_idx) else {
            return;
        };
        let Some(parent_part) = parent_cached.parts.get(parent_part_idx) else {
            return;
        };
        let parent_scale = parent_part.prepared.part_scale();
        let pending: Vec<(FourCC, i16, [[f32; 4]; 4])> = if let Some(runtime) = runtime_attached {
            if runtime.is_empty() {
                return;
            }
            match parent_pose_ref {
                PoseBufferRef::Cached(parent_pose_key) => {
                    let Some(all_mats) = parent_cached
                        .pose_cache
                        .get(&parent_pose_key)
                        .and_then(|p| p.all_bones.get(parent_part_idx))
                    else {
                        return;
                    };
                    runtime
                        .iter()
                        .filter_map(|att| {
                            let m = all_mats.get(usize::from(att.bone_slot)).copied()?;
                            Some((att.skmd_tag, att.skmd_part as i16, m))
                        })
                        .collect()
                }
                PoseBufferRef::DynamicVb(_) => runtime
                    .iter()
                    .filter_map(|att| {
                        let m = self
                            .scratch_bones
                            .get(usize::from(att.bone_slot))
                            .copied()?;
                        Some((att.skmd_tag, att.skmd_part as i16, m))
                    })
                    .collect(),
            }
        } else {
            if parent_part.skmd_attachments.is_empty() {
                return;
            }
            match parent_pose_ref {
                PoseBufferRef::Cached(parent_pose_key) => {
                    let Some(attach_mats) = parent_cached
                        .pose_cache
                        .get(&parent_pose_key)
                        .and_then(|p| p.attach_bones.get(parent_part_idx))
                    else {
                        return;
                    };
                    parent_part
                        .skmd_attachments
                        .iter()
                        .zip(attach_mats.iter())
                        .enumerate()
                        .map(|(att_i, (&(_, child_id), &bone_zup))| {
                            let req_part = attached_parts.get(att_i).map_or(-1, |&p| p as i16);
                            (child_id, req_part, bone_zup)
                        })
                        .collect()
                }
                PoseBufferRef::DynamicVb(_) => parent_part
                    .skmd_attachments
                    .iter()
                    .enumerate()
                    .filter_map(|(att_i, &(bi, child_id))| {
                        let req_part = attached_parts.get(att_i).map_or(-1, |&p| p as i16);
                        self.scratch_bones
                            .get(bi)
                            .copied()
                            .map(|m| (child_id, req_part, m))
                    })
                    .collect(),
            }
        };

        for (att_i, (child_id, child_req_part, bone_zup)) in pending.into_iter().enumerate() {
            let Some(child_skmd_idx) = self.ensure_skmd(
                archive,
                child_id,
                "idle",
                primary_color,
                secondary_color,
                device,
                queue,
            ) else {
                continue;
            };
            let child_seed = seed.wrapping_mul(31).wrapping_add(att_i);
            let child_cached = &mut self.skmd_cache[child_skmd_idx];
            let child_part_idx = child_cached.pick_part_index(child_req_part, child_seed);
            let child_scale = child_cached
                .parts
                .get(child_part_idx)
                .map_or(1.0, |p| p.prepared.part_scale());
            let child_frame = if child_cached.default_frame_count > 1 {
                sim_tick as usize
            } else {
                0
            };
            let child_pose_ref = PoseBufferRef::Cached(child_cached.ensure_pose(
                device,
                &self.m3_model_renderer,
                child_cached.default_anim,
                child_frame,
                self.render_frame_id,
            ));

            // Attached skmd models inherit the parent's part scale instead of their own part.scale.
            let rel_scale = if child_scale > 1e-6 {
                parent_scale / child_scale
            } else {
                parent_scale
            };
            let bone_yup = m3_bone_matrix_yup(bone_zup, parent_scale, rel_scale);
            let child_world = m3_mat4_mul(parent_world, bone_yup);
            let model_u = M3ModelUniforms::from_matrix(child_world);
            self.ensure_dynamic_slot(device, queue, *slot_cursor, &model_u);
            visible_dynamic.push((*slot_cursor, child_skmd_idx, child_part_idx, child_pose_ref));
            *slot_cursor += 1;

            let child_slot_base = (depth + 1) * 64 + att_i * 8;
            self.collect_part_lpgrs(
                owner,
                child_slot_base,
                child_skmd_idx,
                child_part_idx,
                child_pose_ref,
                child_world,
                child_seed,
                primary_color,
                dynamic_lpgrs,
            );

            self.emit_attached_skmds(
                device,
                queue,
                archive,
                owner,
                child_skmd_idx,
                child_part_idx,
                child_pose_ref,
                child_world,
                primary_color,
                secondary_color,
                &[],
                None,
                child_seed,
                sim_tick,
                depth + 1,
                slot_cursor,
                visible_dynamic,
                dynamic_lpgrs,
            );
        }
    }

    pub(super) fn ensure_dynamic_slot(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        slot_idx: usize,
        uniforms: &M3ModelUniforms,
    ) {
        if slot_idx < self.dynamic_slots.len() {
            self.m3_model_renderer.update_dynamic_instance(
                queue,
                &self.dynamic_slots[slot_idx].buffer,
                uniforms,
            );
        } else {
            let (buffer, bind_group) = self
                .m3_model_renderer
                .create_dynamic_instance_bind_group(device, uniforms);
            self.dynamic_slots
                .push(DynamicModelSlot { buffer, bind_group });
        }
    }

    fn upload_stain_dirty_rects(
        queue: &wgpu::Queue,
        surface: &M3TerrainStainSurface,
        tex: &LandscapeTexture,
        dirty_rects: &[mandrake_view::landscape::PixelRect],
    ) {
        if dirty_rects.is_empty() {
            return;
        }
        if dirty_rects.len() > 32 {
            let mut min_x = u32::MAX;
            let mut min_y = u32::MAX;
            let mut max_x = 0u32;
            let mut max_y = 0u32;
            for r in dirty_rects {
                min_x = min_x.min(r.x);
                min_y = min_y.min(r.y);
                max_x = max_x.max(r.x + r.width);
                max_y = max_y.max(r.y + r.height);
            }
            let union = mandrake_view::landscape::PixelRect {
                x: min_x,
                y: min_y,
                width: max_x.saturating_sub(min_x),
                height: max_y.saturating_sub(min_y),
            };
            let region = surface.region_rgba(union);
            tex.write_region(queue, union, &region);
        } else {
            for &rect in dirty_rects {
                let region = surface.region_rgba(rect);
                tex.write_region(queue, rect, &region);
            }
        }
    }

    pub(super) fn paint_stains(
        &mut self,
        queue: &wgpu::Queue,
        map: &M3Map,
        blood_marks: &[mandrake_m3_sim::M3BloodMark],
        ground_stains: &[mandrake_m3_sim::M3GroundStain],
    ) {
        if blood_marks.is_empty() && ground_stains.is_empty() {
            return;
        }
        let (Some(surface), Some(tex)) =
            (self.terrain_stains.as_mut(), self.landscape_tex.as_ref())
        else {
            return;
        };
        let mut dirty_rects: Vec<mandrake_view::landscape::PixelRect> = Vec::new();
        for mark in blood_marks {
            if let Some(rect) = surface.apply_blood_mark(
                &map.mesh.mesh,
                mark.x,
                mark.y,
                mark.r,
                mark.g,
                mark.b,
                mark.intensity,
            ) {
                dirty_rects.push(rect);
            }
        }
        for stain in ground_stains {
            let stacks = self
                .stain_txst_cache
                .entry(stain.txst_tag)
                .or_insert_with(|| {
                    tag_data(&map.archive, b"txst", stain.txst_tag)
                        .and_then(|d| TxstTag::from_bytes(&d).ok())
                        .map(|txst| {
                            txst.stacks
                                .iter()
                                .filter_map(|s| {
                                    let t = s.textures.first()?;
                                    let rgba = t.decode_rgba().ok()?;
                                    Some((u32::from(t.width), u32::from(t.height), rgba))
                                })
                                .collect()
                        })
                        .unwrap_or_default()
                });
            if stacks.is_empty() {
                continue;
            }
            let hash = (stain.tick as usize).wrapping_mul(2_654_435_761)
                ^ (stain.x as usize).wrapping_mul(224_682_251)
                ^ (stain.y as usize).wrapping_mul(3_266_489_917);
            let (sw, sh, ref srgba) = stacks[hash % stacks.len()];
            let orientation = ((hash >> 8) & 0x7) as u8;
            if let Some(rect) = surface.apply_texture_stain(
                &map.mesh.mesh,
                stain.x,
                stain.y,
                sw,
                sh,
                srgba,
                orientation,
            ) {
                dirty_rects.push(rect);
            }
        }
        Self::upload_stain_dirty_rects(queue, surface, tex, &dirty_rects);
    }

    pub(super) fn update_footprints(
        &mut self,
        queue: &wgpu::Queue,
        map: &M3Map,
        snap: &M3SimSnapshot,
    ) {
        let rewound =
            self.footprint_tracker
                .advance(&map.archive, snap, &mut self.scratch_footprints);
        let snow_weather = self
            .weather_rain
            .as_ref()
            .is_some_and(M3WeatherRain::is_snow);
        let (Some(surface), Some(tex)) =
            (self.terrain_stains.as_mut(), self.landscape_tex.as_ref())
        else {
            return;
        };
        self.scratch_stain_dirty.clear();
        if rewound {
            surface.clear_footprints(&mut self.scratch_stain_dirty);
        }
        for fp in &self.scratch_footprints {
            surface.apply_footprint(
                &map.mesh.mesh,
                fp.fixed_x,
                fp.fixed_y,
                fp.intensity,
                snap.tick,
                snow_weather,
                &mut self.scratch_stain_dirty,
            );
        }
        surface.fade_footprints(snap.tick, &mut self.scratch_stain_dirty);
        Self::upload_stain_dirty_rects(queue, surface, tex, &self.scratch_stain_dirty);
    }

    fn collect_base_lights(
        &mut self,
        map: &M3Map,
        snapshot: Option<&M3SimSnapshot>,
        cam_target: [f32; 3],
        t_sec: f32,
        candidate_lights: &mut Vec<(f32, PointLight)>,
    ) {
        for l in &self.local_lights {
            let mut pl = l.base;
            if l.flickers {
                pl.color[3] *= flicker_multiplier(t_sec, l.phase);
            }
            candidate_lights.push((light_sort_key(&pl, cam_target), pl));
        }
        if let Some(snap) = snapshot {
            for (idx, ll) in snap.local_lights.iter().enumerate() {
                if let Some((lp, flickers)) = self.resolve_loli_light(&map.archive, ll.tag) {
                    let pos = m3_fixed_to_world(&map.mesh.mesh, ll.x, ll.y, ll.z);
                    let mut intensity = lp.intensity;
                    if flickers {
                        intensity *= flicker_multiplier(t_sec, idx as f32 * 1.37);
                    }
                    let pl = PointLight {
                        pos: [pos[0], pos[1] + 0.6, pos[2], lp.radius_cells],
                        color: [lp.color[0], lp.color[1], lp.color[2], intensity],
                    };
                    candidate_lights.push((light_sort_key(&pl, cam_target), pl));
                }
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn collect_visible_models(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        map: &M3Map,
        snapshot: Option<&M3SimSnapshot>,
        prev_snapshot: Option<&M3SimSnapshot>,
        alpha: f32,
        cam_eye: [f32; 3],
        cam_target: [f32; 3],
        cull_radius_sq: f32,
        sim_tick: u32,
        frame_id: u64,
        rewound: bool,
        visible_static: &mut Vec<VisibleStaticEntry>,
        visible_scenery: &mut Vec<VisibleModelEntry>,
        visible_dynamic: &mut Vec<VisibleModelEntry>,
        visible_translucent: &mut Vec<VisibleModelEntry>,
        dynamic_lpgrs: &mut Vec<DynamicBoneEffect>,
    ) {
        for (idx, p) in self.placed_models.iter().enumerate() {
            let dx = p.world_pos[0] - cam_target[0];
            let dz = p.world_pos[2] - cam_target[2];
            if dx * dx + dz * dz > cull_radius_sq {
                continue;
            }
            let frame = if p.animated {
                sim_tick as usize + p.frame_offset
            } else {
                0
            };
            let key = self.skmd_cache[p.skmd_idx].ensure_pose(
                device,
                &self.m3_model_renderer,
                p.anim_index,
                frame,
                frame_id,
            );
            visible_static.push((idx, key));
        }

        let mut slot_cursor = 0usize;
        let mut vb_cursor = 0usize;

        let mut static_attachments = std::mem::take(&mut self.scratch_static_attachments);
        static_attachments.clear();
        for &(idx, pose_key) in visible_static.iter() {
            let p = &self.placed_models[idx];
            if self.skmd_cache[p.skmd_idx]
                .parts
                .get(p.part_idx)
                .is_some_and(|part| !part.skmd_attachments.is_empty())
            {
                static_attachments.push((
                    p.skmd_idx,
                    p.part_idx,
                    pose_key,
                    p.model_matrix,
                    p.primary_color,
                    p.secondary_color,
                    idx,
                ));
            }
        }
        for (skmd_idx, part_idx, pose_key, matrix, pcol, scol, seed) in static_attachments.drain(..)
        {
            self.emit_attached_skmds(
                device,
                queue,
                &map.archive,
                DynamicEffectOwner::Placed(seed),
                skmd_idx,
                part_idx,
                PoseBufferRef::Cached(pose_key),
                matrix,
                pcol,
                scol,
                &[],
                None,
                seed,
                sim_tick,
                0,
                &mut slot_cursor,
                visible_scenery,
                dynamic_lpgrs,
            );
        }
        self.scratch_static_attachments = static_attachments;

        if rewound {
            self.prev_proj_lookup_key = None;
        }

        if let Some(snap) = snapshot {
            let interp_prev = if alpha < 0.9999 { prev_snapshot } else { None };
            if let Some(ps) = interp_prev {
                let lookup_key = (ps.tick, ps.projectiles.len());
                if self.prev_proj_lookup_key != Some(lookup_key) {
                    self.prev_proj_lookup.clear();
                    for (pi, pp) in ps.projectiles.iter().enumerate() {
                        self.prev_proj_lookup.insert(pp.object_index, pi);
                    }
                    self.prev_proj_lookup_key = Some(lookup_key);
                }
            }

            let new_blood = if snap.blood_marks.len() > self.painted_blood_marks {
                let s = &snap.blood_marks[self.painted_blood_marks..];
                self.painted_blood_marks = snap.blood_marks.len();
                s
            } else {
                if snap.blood_marks.is_empty() {
                    self.painted_blood_marks = 0;
                }
                &[]
            };
            let new_stains = if snap.ground_stains.len() > self.painted_ground_stains {
                let s = &snap.ground_stains[self.painted_ground_stains..];
                self.painted_ground_stains = snap.ground_stains.len();
                s
            } else {
                if snap.ground_stains.is_empty() {
                    self.painted_ground_stains = 0;
                }
                &[]
            };
            self.paint_stains(queue, map, new_blood, new_stains);
            self.update_footprints(queue, map, snap);

            if self.last_sway_tick.is_some_and(|prev| snap.tick < prev) {
                self.tree_sway.clear();
                self.explosion_tracker.reset();
                self.last_sway_tick = None;
            }
            let new_sway_tick = self.last_sway_tick != Some(snap.tick);
            if new_sway_tick {
                self.last_sway_tick = Some(snap.tick);
                self.scratch_sway_inputs.clear();
                self.scratch_sway_inputs
                    .extend(snap.explosions.iter().map(|e| ExplosionWaveInput {
                        slot_index: e.slot_index,
                        alive: e.alive,
                        origin: e.origin,
                        current_radius: e.current_radius,
                        max_radius: e.max_radius,
                        rate_of_expansion: e.rate_of_expansion,
                        damage_min: e.damage_min,
                        damage_delta: e.damage_delta,
                        velocity_scale: e.velocity_scale,
                        flags: e.flags,
                    }));
                self.explosion_tracker
                    .advance(&self.scratch_sway_inputs, &mut self.scratch_sway_waves);
            }

            for (scenery_idx, s) in snap.scenery.iter().enumerate() {
                if !s.alive {
                    self.tree_sway.remove(&s.object_index);
                    continue;
                }
                let Some(skmd_id) = s.skmd_tag else {
                    continue;
                };
                if new_sway_tick
                    && s.sway
                    && !self.scratch_sway_waves.is_empty()
                    && let Some(inst) = self.tree_sway.get_mut(&s.object_index)
                {
                    for wave in &self.scratch_sway_waves {
                        if let Some(speed) =
                            wave.knockback_for_tree(s.x, s.y, s.z, s.col_radius, s.min_z, s.max_z)
                        {
                            inst.apply_explosion_impulse(
                                [s.x, s.y, s.z],
                                s.min_z,
                                s.max_z,
                                wave.origin,
                                speed,
                            );
                        }
                    }
                }
                let world_pos = m3_fixed_to_world(&map.mesh.mesh, s.x, s.y, s.z);
                let dx = world_pos[0] - cam_target[0];
                let dz = world_pos[2] - cam_target[2];
                if dx * dx + dz * dz > cull_radius_sq {
                    continue;
                }
                let Some(skmd_idx) =
                    self.ensure_skmd(&map.archive, skmd_id, "", None, None, device, queue)
                else {
                    continue;
                };
                let scale = if s.scale > 0 {
                    f32::from(s.scale) / 256.0
                } else {
                    1.0
                };
                let matrix = m3_model_matrix(world_pos, s.facing, scale);
                let model_u = M3ModelUniforms::from_matrix(matrix);
                self.ensure_dynamic_slot(device, queue, slot_cursor, &model_u);

                if self.skmd_cache[skmd_idx].parts.is_empty() {
                    continue;
                }
                let part_idx =
                    self.skmd_cache[skmd_idx].pick_part_index(s.skmd_part as i16, s.object_index);
                let pose_ref = if s.sway
                    && self.skmd_cache[skmd_idx]
                        .parts
                        .get(part_idx)
                        .and_then(|p| p.sway_mesh.as_ref())
                        .is_some()
                {
                    let sway_mesh = self.skmd_cache[skmd_idx].parts[part_idx]
                        .sway_mesh
                        .as_ref()
                        .unwrap();
                    let was_new = !self.tree_sway.contains_key(&s.object_index);
                    let inst = self.tree_sway.entry(s.object_index).or_insert_with(|| {
                        TreeSwayInstance::new(sway_mesh, s.x, s.y, s.z, s.facing)
                    });
                    if was_new && new_sway_tick && !self.scratch_sway_waves.is_empty() {
                        for wave in &self.scratch_sway_waves {
                            if let Some(speed) = wave.knockback_for_tree(
                                s.x,
                                s.y,
                                s.z,
                                s.col_radius,
                                s.min_z,
                                s.max_z,
                            ) {
                                inst.apply_explosion_impulse(
                                    [s.x, s.y, s.z],
                                    s.min_z,
                                    s.max_z,
                                    wave.origin,
                                    speed,
                                );
                            }
                        }
                    }
                    if inst.last_stepped_tick() != Some(snap.tick) {
                        inst.step(sway_mesh, snap.tick, snap.wind_velocity);
                    }
                    inst.interpolated_bones(alpha, &mut self.scratch_bones);
                    sway_mesh.skin_with_bones(
                        &self.scratch_bones,
                        &mut self.scratch_verts,
                        &mut self.scratch_qv,
                    );
                    let vb_idx = self.upload_dynamic_vb(device, queue, &mut vb_cursor);
                    PoseBufferRef::DynamicVb(vb_idx)
                } else if let Some(cur_anim) = s.anim_index {
                    let prev_s = interp_prev.and_then(|ps| {
                        ps.scenery
                            .get(scenery_idx)
                            .filter(|prev| prev.object_index == s.object_index)
                            .or_else(|| {
                                ps.scenery
                                    .binary_search_by_key(&s.object_index, |prev| prev.object_index)
                                    .ok()
                                    .map(|i| &ps.scenery[i])
                            })
                    });
                    let frame_count = self.skmd_cache[skmd_idx].skan.as_ref().map_or(1, |sk| {
                        skan_animation_frame_count(sk, usize::from(cur_anim))
                    });
                    let pose = interpolate_skan_pose(
                        prev_s.and_then(|ps| ps.anim_index),
                        prev_s.map_or(s.frame_index, |ps| ps.frame_index),
                        prev_s.map_or(s.frame_frac, |ps| ps.frame_frac),
                        prev_s.and_then(|ps| ps.prev_anim),
                        prev_s.map_or(s.blend_weight, |ps| ps.blend_weight),
                        cur_anim,
                        s.frame_index,
                        s.frame_frac,
                        s.prev_anim,
                        s.prev_frame,
                        s.blend_weight,
                        s.anim_clamped,
                        frame_count,
                        alpha,
                    );
                    self.skin_or_cache_pose(
                        device,
                        queue,
                        skmd_idx,
                        part_idx,
                        pose,
                        frame_id,
                        &mut vb_cursor,
                    )
                } else {
                    let cached = &mut self.skmd_cache[skmd_idx];
                    PoseBufferRef::Cached(cached.ensure_pose(
                        device,
                        &self.m3_model_renderer,
                        cached.default_anim,
                        0,
                        frame_id,
                    ))
                };
                let scenery_target = if s.sway || (s.animating && s.anim_index.is_some()) {
                    &mut *visible_dynamic
                } else {
                    &mut *visible_scenery
                };
                scenery_target.push((slot_cursor, skmd_idx, part_idx, pose_ref));
                slot_cursor += 1;

                self.emit_attached_skmds(
                    device,
                    queue,
                    &map.archive,
                    DynamicEffectOwner::Scenery(s.object_index),
                    skmd_idx,
                    part_idx,
                    pose_ref,
                    matrix,
                    None,
                    None,
                    &s.attached_skmd_parts,
                    Some(&s.attached_skmds),
                    s.object_index,
                    sim_tick,
                    0,
                    &mut slot_cursor,
                    scenery_target,
                    dynamic_lpgrs,
                );
            }

            for m in &snap.monsters {
                let is_corpse = !m.alive
                    && (m.action == MONSTER_ACTION_DYING || m.action == MONSTER_ACTION_DEAD);
                if (!m.active && !is_corpse) || monster_is_hidden_submerged_enemy(m) {
                    continue;
                }
                let Some(skmd_id) = m.skmd_tag else {
                    continue;
                };
                let prev_m = interp_prev.and_then(|ps| {
                    ps.monsters.get(m.monster_index).filter(|pm| {
                        pm.monster_id == m.monster_id && pm.object_index == m.object_index
                    })
                });
                let (world_pos, yaw) =
                    interpolate_monster_transform(&map.mesh.mesh, prev_m, m, alpha);
                let dx = world_pos[0] - cam_target[0];
                let dz = world_pos[2] - cam_target[2];
                if dx * dx + dz * dz > cull_radius_sq {
                    continue;
                }
                let (pcol, scol) = self.unit_team_colors(&map.archive, m.unit_tag);
                let Some(skmd_idx) =
                    self.ensure_skmd(&map.archive, skmd_id, "idle", pcol, scol, device, queue)
                else {
                    continue;
                };
                let scale = if m.scale > 0 {
                    f32::from(m.scale) / 256.0
                } else {
                    1.0
                };
                let matrix = m3_model_matrix_ypr(world_pos, yaw, 0.0, 0.0, scale);
                let model_u = M3ModelUniforms::from_matrix(matrix);
                self.ensure_dynamic_slot(device, queue, slot_cursor, &model_u);

                let part_idx =
                    self.skmd_cache[skmd_idx].pick_part_index(m.skmd_part as i16, m.monster_index);
                let pose_ref = if let Some(cur_anim) = m.anim_index {
                    let frame_count = self.skmd_cache[skmd_idx]
                        .skan
                        .as_ref()
                        .map_or(1, |s| skan_animation_frame_count(s, usize::from(cur_anim)));
                    let pose = interpolate_skan_pose(
                        prev_m.and_then(|pm| pm.anim_index),
                        prev_m.map_or(m.frame_index, |pm| pm.frame_index),
                        prev_m.map_or(m.frame_frac, |pm| pm.frame_frac),
                        prev_m.and_then(|pm| pm.prev_anim),
                        prev_m.map_or(m.blend_weight, |pm| pm.blend_weight),
                        cur_anim,
                        m.frame_index,
                        m.frame_frac,
                        m.prev_anim,
                        m.prev_frame,
                        m.blend_weight,
                        is_corpse,
                        frame_count,
                        alpha,
                    );
                    self.skin_or_cache_pose(
                        device,
                        queue,
                        skmd_idx,
                        part_idx,
                        pose,
                        frame_id,
                        &mut vb_cursor,
                    )
                } else {
                    let cached = &mut self.skmd_cache[skmd_idx];
                    let frame_index = sim_tick as usize
                        + (m.monster_index.wrapping_mul(17) % cached.default_frame_count.max(1));
                    PoseBufferRef::Cached(cached.ensure_pose(
                        device,
                        &self.m3_model_renderer,
                        cached.default_anim,
                        frame_index,
                        frame_id,
                    ))
                };
                visible_dynamic.push((slot_cursor, skmd_idx, part_idx, pose_ref));
                slot_cursor += 1;

                let owner = if m.skelmodel_id != 0 {
                    DynamicEffectOwner::SkelModel(m.skelmodel_id)
                } else {
                    DynamicEffectOwner::Monster(m.monster_id)
                };
                let effect_seed = if m.skelmodel_id != 0 {
                    m.skelmodel_id as usize
                } else {
                    m.monster_index
                };
                self.collect_part_lpgrs(
                    owner,
                    0,
                    skmd_idx,
                    part_idx,
                    pose_ref,
                    matrix,
                    effect_seed,
                    pcol,
                    dynamic_lpgrs,
                );
                if m.alive
                    && let Some(lpgr_tag) = self.resolve_mons_ambient_lpgr(&map.archive, m.mons_tag)
                {
                    dynamic_lpgrs.push(DynamicBoneEffect {
                        owner,
                        slot: 0x1000,
                        pos: world_pos,
                        tag: BoneEffectTag::Lpgr(lpgr_tag),
                        phase: (effect_seed as f32) * 1.73 + 0.37,
                        owner_color: pcol,
                    });
                }

                self.emit_attached_skmds(
                    device,
                    queue,
                    &map.archive,
                    owner,
                    skmd_idx,
                    part_idx,
                    pose_ref,
                    matrix,
                    pcol,
                    scol,
                    &m.attached_skmd_parts,
                    Some(&m.attached_skmds),
                    effect_seed,
                    sim_tick,
                    0,
                    &mut slot_cursor,
                    visible_dynamic,
                    dynamic_lpgrs,
                );
            }

            for (proj_idx, p) in snap.projectiles.iter().enumerate() {
                let Some(skmd_id) = p.skmd_tag else {
                    continue;
                };
                let prev_p = interp_prev.and_then(|ps| {
                    let &pi = self.prev_proj_lookup.get(&p.object_index)?;
                    ps.projectiles.get(pi).filter(|pp| {
                        pp.proj_tag == p.proj_tag && pp.object_generation == p.object_generation
                    })
                });
                let (mut world_pos, base_yaw, vel) =
                    interpolate_projectile_transform(&map.mesh.mesh, prev_p, p, alpha);
                let dx = world_pos[0] - cam_target[0];
                let dz = world_pos[2] - cam_target[2];
                if dx * dx + dz * dz > cull_radius_sq {
                    continue;
                }
                let (pcol, scol) = p
                    .unit_tag
                    .map_or((None, None), |ut| self.unit_team_colors(&map.archive, ut));
                let Some(skmd_idx) =
                    self.ensure_skmd(&map.archive, skmd_id, "", pcol, scol, device, queue)
                else {
                    continue;
                };
                let mut scale = if p.scale > 0 {
                    f32::from(p.scale) / 256.0
                } else {
                    1.0
                };
                let mut fade_alpha = 1.0f32;
                if p.fade_counter >= 0 {
                    let prev_fade = prev_p
                        .filter(|pp| pp.fade_counter >= 0)
                        .map_or(f32::from(p.fade_counter), |pp| f32::from(pp.fade_counter));
                    let fade_f = prev_fade + (f32::from(p.fade_counter) - prev_fade) * alpha;
                    let t = (fade_f * 0.025).clamp(0.0, 1.0);
                    let remain = 1.0 - t;
                    scale *= remain;
                    fade_alpha = remain;
                    if let Some(tp) = snap.tain_pos {
                        let tain_world = m3_fixed_to_world(&map.mesh.mesh, tp[0], tp[1], tp[2]);
                        world_pos[0] += (tain_world[0] - world_pos[0]) * t;
                        world_pos[1] += (tain_world[1] - world_pos[1]) * t;
                        world_pos[2] += (tain_world[2] - world_pos[2]) * t;
                    }
                }
                let flags = *self.proj_flags.entry(p.proj_tag).or_insert_with(|| {
                    tag_data(&map.archive, b"proj", p.proj_tag)
                        .and_then(|raw| M3ProjectileTag::from_bytes(p.proj_tag, &raw).ok())
                        .map_or(0, |t| t.flags)
                });
                let (yaw, pitch) = if (flags & 0x200) != 0
                    && (vel[0].abs() > 1e-4 || vel[1].abs() > 1e-4 || vel[2].abs() > 1e-4)
                {
                    let horiz = vel[0].hypot(vel[1]);
                    let y = if horiz > 1e-4 {
                        vel[1].atan2(vel[0])
                    } else {
                        base_yaw
                    };
                    (y, vel[2].atan2(horiz))
                } else {
                    (base_yaw, 0.0)
                };
                let matrix = m3_model_matrix_ypr(world_pos, yaw, pitch, 0.0, scale);
                let mut model_u = M3ModelUniforms::from_matrix(matrix);
                model_u.tint[3] = fade_alpha;
                self.ensure_dynamic_slot(device, queue, slot_cursor, &model_u);
                let effect_seed = if p.skelmodel_id != 0 {
                    p.skelmodel_id as usize
                } else {
                    proj_idx
                };
                let part_idx =
                    self.skmd_cache[skmd_idx].pick_part_index(p.skmd_part as i16, effect_seed);
                let pose_ref = if let Some(cur_anim) = p.anim_index {
                    let frame_count = self.skmd_cache[skmd_idx]
                        .skan
                        .as_ref()
                        .map_or(1, |s| skan_animation_frame_count(s, usize::from(cur_anim)));
                    let pose = interpolate_skan_pose(
                        prev_p.and_then(|pp| pp.anim_index),
                        prev_p.map_or(p.frame_index, |pp| pp.frame_index),
                        prev_p.map_or(p.frame_frac, |pp| pp.frame_frac),
                        prev_p.and_then(|pp| pp.prev_anim),
                        prev_p.map_or(p.blend_weight, |pp| pp.blend_weight),
                        cur_anim,
                        p.frame_index,
                        p.frame_frac,
                        p.prev_anim,
                        p.prev_frame,
                        p.blend_weight,
                        p.anim_clamped,
                        frame_count,
                        alpha,
                    );
                    self.skin_or_cache_pose(
                        device,
                        queue,
                        skmd_idx,
                        part_idx,
                        pose,
                        frame_id,
                        &mut vb_cursor,
                    )
                } else {
                    let cached = &mut self.skmd_cache[skmd_idx];
                    let frame = if cached.default_frame_count > 1 {
                        sim_tick as usize + proj_idx * 7
                    } else {
                        0
                    };
                    PoseBufferRef::Cached(if p.anim_clamped {
                        cached.ensure_pose_clamped(
                            device,
                            &self.m3_model_renderer,
                            cached.default_anim,
                            frame,
                            frame_id,
                        )
                    } else {
                        cached.ensure_pose(
                            device,
                            &self.m3_model_renderer,
                            cached.default_anim,
                            frame,
                            frame_id,
                        )
                    })
                };
                if fade_alpha < 0.999 {
                    visible_translucent.push((slot_cursor, skmd_idx, part_idx, pose_ref));
                } else {
                    visible_dynamic.push((slot_cursor, skmd_idx, part_idx, pose_ref));
                }
                slot_cursor += 1;

                let owner = if p.skelmodel_id != 0 {
                    DynamicEffectOwner::SkelModel(p.skelmodel_id)
                } else {
                    DynamicEffectOwner::Projectile(p.object_index)
                };
                self.collect_part_lpgrs(
                    owner,
                    0,
                    skmd_idx,
                    part_idx,
                    pose_ref,
                    matrix,
                    effect_seed,
                    pcol,
                    dynamic_lpgrs,
                );

                self.emit_attached_skmds(
                    device,
                    queue,
                    &map.archive,
                    owner,
                    skmd_idx,
                    part_idx,
                    pose_ref,
                    matrix,
                    pcol,
                    scol,
                    &p.attached_skmd_parts,
                    Some(&p.attached_skmds),
                    effect_seed,
                    sim_tick,
                    0,
                    &mut slot_cursor,
                    visible_dynamic,
                    dynamic_lpgrs,
                );
            }

            self.proj_sprites.update(
                device,
                queue,
                &mut self.billboard_renderer,
                map,
                snap,
                interp_prev,
                &self.prev_proj_lookup,
                alpha,
                cam_eye,
                cam_target,
                cull_radius_sq,
            );
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn update_effects(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        map: &M3Map,
        snapshot: Option<&M3SimSnapshot>,
        prev_snapshot: Option<&M3SimSnapshot>,
        alpha: f32,
        cam_eye: [f32; 3],
        cam_target: [f32; 3],
        cull_radius_sq: f32,
        sim_tick: u32,
        rewound: bool,
        stepped: bool,
        t_sec: f32,
        dynamic_lpgrs: &mut Vec<DynamicBoneEffect>,
        candidate_lights: &mut Vec<(f32, PointLight)>,
    ) {
        if rewound {
            self.extinguished_lpgrs.clear();
            self.active_projectiles.clear();
            self.last_lpgr_spawn_id = 0;
            self.dynamic_effects.reset();
        }
        self.last_lpgr_tick = sim_tick;

        if let Some(snap) = snapshot {
            let mut spawned_lpgr_tags_this_step: Vec<FourCC> = Vec::new();
            for ev in &snap.lpgr_spawns {
                if ev.id <= self.last_lpgr_spawn_id {
                    continue;
                }
                self.last_lpgr_spawn_id = ev.id;
                let world_pos = m3_fixed_to_world(&map.mesh.mesh, ev.x, ev.y, ev.z);
                let owner_color = ev
                    .unit_tag
                    .and_then(|ut| self.unit_team_colors(&map.archive, ut).0);
                let chain =
                    std::sync::Arc::clone(self.lpgr_cache.entry(ev.lpgr_tag).or_insert_with(
                        || std::sync::Arc::new(walk_lpgr_chain(&map.archive, ev.lpgr_tag)),
                    ));
                let seed = self.next_detached_seed;
                self.next_detached_seed = self.next_detached_seed.wrapping_add(1);
                let target_bounds =
                    ev.target_bounds
                        .map(|tb| mandrake_m3_render::LpgrTargetBounds {
                            origin_fixed: tb.origin,
                            radius: tb.radius,
                            min_z: tb.min_z,
                            max_z: tb.max_z,
                        });
                self.dynamic_effects.spawn_detached(
                    &map.archive,
                    &map.mesh.mesh,
                    world_pos,
                    ev.facing,
                    &chain,
                    owner_color,
                    seed,
                    ev.start_fade_out,
                    target_bounds,
                );
                spawned_lpgr_tags_this_step.push(ev.lpgr_tag);
            }

            let interp_prev = prev_snapshot.filter(|ps| ps.tick < snap.tick);
            if let Some(ps) = interp_prev {
                let lookup_key = (ps.tick, ps.projectiles.len());
                if self.prev_proj_lookup_key != Some(lookup_key) {
                    self.prev_proj_lookup.clear();
                    for (pi, pp) in ps.projectiles.iter().enumerate() {
                        self.prev_proj_lookup.insert(pp.object_index, pi);
                    }
                    self.prev_proj_lookup_key = Some(lookup_key);
                }
            }
            let rebuild_active = stepped
                || rewound
                || (self.active_projectiles.is_empty() && !snap.projectiles.is_empty());
            let mut next_projectiles = if rebuild_active {
                let mut m = std::mem::take(&mut self.scratch_next_projectiles);
                m.clear();
                Some(m)
            } else {
                None
            };
            for (proj_idx, p) in snap.projectiles.iter().enumerate() {
                let prev_p = interp_prev.and_then(|ps| {
                    let &pi = self.prev_proj_lookup.get(&p.object_index)?;
                    ps.projectiles.get(pi).filter(|pp| {
                        pp.proj_tag == p.proj_tag && pp.object_generation == p.object_generation
                    })
                });
                let (world_pos, _, _) =
                    interpolate_projectile_transform(&map.mesh.mesh, prev_p, p, alpha);
                let (pcol, _) = p
                    .unit_tag
                    .map_or((None, None), |ut| self.unit_team_colors(&map.archive, ut));
                if let Some(next_map) = next_projectiles.as_mut() {
                    next_map.insert(p.object_index, (p.proj_tag, world_pos, pcol));
                }
                let dx = world_pos[0] - cam_target[0];
                let dz = world_pos[2] - cam_target[2];
                if dx * dx + dz * dz <= cull_radius_sq
                    && let Some(lpgr_tag) =
                        self.resolve_proj_contrail_lpgr(&map.archive, p.proj_tag)
                {
                    let contrail_owner = if p.skelmodel_id != 0 {
                        DynamicEffectOwner::SkelModel(p.skelmodel_id)
                    } else {
                        DynamicEffectOwner::Projectile(p.object_index)
                    };
                    let contrail_seed = if p.skelmodel_id != 0 {
                        p.skelmodel_id as usize
                    } else {
                        proj_idx
                    };
                    dynamic_lpgrs.push(DynamicBoneEffect {
                        owner: contrail_owner,
                        slot: 0x2000,
                        pos: world_pos,
                        tag: BoneEffectTag::Lpgr(lpgr_tag),
                        phase: (contrail_seed as f32) * 1.37 + 0.19,
                        owner_color: pcol,
                    });
                }
            }
            if let Some(next_map) = next_projectiles {
                if stepped {
                    let mut prev_active = std::mem::take(&mut self.active_projectiles);
                    for (obj_idx, (proj_tag, last_pos, owner_color)) in prev_active.drain() {
                        if next_map.contains_key(&obj_idx) {
                            continue;
                        }
                        let Some(lpgr_tag) =
                            self.resolve_proj_detonation_lpgr(&map.archive, proj_tag)
                        else {
                            continue;
                        };
                        if spawned_lpgr_tags_this_step.contains(&lpgr_tag) {
                            continue;
                        }
                        let chain =
                            std::sync::Arc::clone(self.lpgr_cache.entry(lpgr_tag).or_insert_with(
                                || std::sync::Arc::new(walk_lpgr_chain(&map.archive, lpgr_tag)),
                            ));
                        let seed = self.next_detached_seed;
                        self.next_detached_seed = self.next_detached_seed.wrapping_add(1);
                        self.dynamic_effects.spawn_detached(
                            &map.archive,
                            &map.mesh.mesh,
                            last_pos,
                            0,
                            &chain,
                            owner_color,
                            seed,
                            false,
                            None,
                        );
                    }
                    self.scratch_next_projectiles = prev_active;
                } else {
                    self.scratch_next_projectiles = std::mem::take(&mut self.active_projectiles);
                    self.scratch_next_projectiles.clear();
                }
                self.active_projectiles = next_map;
            }
        }

        let mut dynamic_emitters = std::mem::take(&mut self.scratch_dynamic_emitters);
        dynamic_emitters.clear();
        let mut lpgr_lights = std::mem::take(&mut self.scratch_lpgr_lights);
        lpgr_lights.clear();
        for eff in dynamic_lpgrs.drain(..) {
            let pos = eff.pos;
            let phase = eff.phase;
            let owner_color = eff.owner_color;
            match eff.tag {
                BoneEffectTag::Loli(loli_id) => {
                    if let Some((lp, flickers)) = self.resolve_loli_light(&map.archive, loli_id) {
                        let mut intensity = lp.intensity;
                        if flickers {
                            intensity *= flicker_multiplier(t_sec, phase);
                        }
                        let pl = PointLight {
                            pos: [pos[0], pos[1], pos[2], lp.radius_cells],
                            color: [lp.color[0], lp.color[1], lp.color[2], intensity],
                        };
                        candidate_lights.push((light_sort_key(&pl, cam_target), pl));
                    }
                }
                BoneEffectTag::Lpgr(lpgr_tag) => {
                    let chain =
                        std::sync::Arc::clone(self.lpgr_cache.entry(lpgr_tag).or_insert_with(
                            || std::sync::Arc::new(walk_lpgr_chain(&map.archive, lpgr_tag)),
                        ));
                    for (chain_idx, desc) in chain.sprites.iter().copied().enumerate() {
                        let key = (eff.owner, lpgr_tag, eff.slot, chain_idx);
                        if self.extinguished_lpgrs.contains(&key) {
                            continue;
                        }
                        dynamic_emitters.push(DynamicLpgrInput {
                            key,
                            world_pos: pos,
                            desc,
                            phase,
                            owner_color,
                        });
                    }
                    if !chain.lights.is_empty() {
                        let z_offset = chain.z_offset;
                        lpgr_lights.push((
                            (eff.owner, lpgr_tag, eff.slot),
                            pos,
                            z_offset,
                            phase,
                            chain,
                        ));
                    }
                }
            }
        }

        self.dynamic_effects.update(
            device,
            queue,
            &mut self.billboard_renderer,
            &map.archive,
            &map.mesh.mesh,
            &dynamic_emitters,
            &mut self.extinguished_lpgrs,
            cam_eye,
            cam_target,
            sim_tick,
            alpha,
        );
        self.scratch_dynamic_emitters = dynamic_emitters;

        for ((owner, lpgr_tag, slot), pos, _chain_z_offset, phase, chain) in lpgr_lights.drain(..) {
            for light in &chain.lights {
                if let Some(chain_idx) = light.sprite_idx
                    && self
                        .extinguished_lpgrs
                        .contains(&(owner, lpgr_tag, slot, chain_idx))
                {
                    continue;
                }
                if let Some((lp, flickers)) = self.resolve_loli_light(&map.archive, light.loli_tag)
                {
                    let mut intensity = lp.intensity * 1.45;
                    if flickers {
                        intensity *= flicker_multiplier(t_sec, phase);
                    }
                    let pl = PointLight {
                        pos: [
                            pos[0],
                            pos[1] + light.z_offset + 0.25,
                            pos[2],
                            lp.radius_cells,
                        ],
                        color: [lp.color[0], lp.color[1], lp.color[2], intensity],
                    };
                    candidate_lights.push((light_sort_key(&pl, cam_target), pl));
                }
            }
        }
        self.scratch_lpgr_lights = lpgr_lights;
        let mut detached_lights = std::mem::take(&mut self.scratch_detached_lights);
        detached_lights.clear();
        detached_lights.extend(self.dynamic_effects.detached_lights());
        for (pos, z_offset, phase, loli_id, fade_scale) in detached_lights.drain(..) {
            if let Some((lp, flickers)) = self.resolve_loli_light(&map.archive, loli_id) {
                let mut intensity = lp.intensity * 1.45 * fade_scale;
                if flickers {
                    intensity *= flicker_multiplier(t_sec, phase);
                }
                let pl = PointLight {
                    pos: [pos[0], pos[1] + z_offset + 0.25, pos[2], lp.radius_cells],
                    color: [lp.color[0], lp.color[1], lp.color[2], intensity],
                };
                candidate_lights.push((light_sort_key(&pl, cam_target), pl));
            }
        }
        self.scratch_detached_lights = detached_lights;
        if let Some(effects) = self.effects.as_mut() {
            effects.update(
                device,
                queue,
                &mut self.billboard_renderer,
                &map.mesh.mesh,
                sim_tick,
                alpha,
                cam_target,
                cull_radius_sq,
            );
        }
        if let Some(grsp) = self.grsp.as_mut() {
            grsp.update(
                device,
                queue,
                &mut self.billboard_renderer,
                &map.mesh.mesh,
                cam_target,
            );
        }
        if let Some(rain) = self.weather_rain.as_mut() {
            rain.update(
                device,
                queue,
                &mut self.billboard_renderer,
                &map.mesh.mesh,
                cam_eye,
                cam_target,
                sim_tick,
                alpha,
                snapshot,
            );
        }
    }

    fn update_lights(
        &self,
        queue: &wgpu::Queue,
        uniforms: &mut SceneUniforms,
        candidate_lights: &mut Vec<(f32, PointLight)>,
    ) {
        candidate_lights.sort_by(|a, b| a.0.total_cmp(&b.0));
        let mut light_count = 0usize;
        for (_, pl) in candidate_lights.drain(..) {
            if light_count >= mandrake_render::MAX_LIGHTS {
                break;
            }
            let duplicate = uniforms.lights[..light_count].iter().any(|existing| {
                (existing.pos[0] - pl.pos[0]).abs() < 0.05
                    && (existing.pos[1] - pl.pos[1]).abs() < 0.05
                    && (existing.pos[2] - pl.pos[2]).abs() < 0.05
                    && (existing.pos[3] - pl.pos[3]).abs() < 0.05
            });
            if duplicate {
                continue;
            }
            uniforms.lights[light_count] = pl;
            light_count += 1;
        }
        if light_count > 0 {
            uniforms.ambient_tint = [1.0, 1.0, 1.0, 1.0];
            uniforms.light_params[0] = light_count as u32;
        }
        self.terrain_renderer.update_uniforms(queue, uniforms);
    }

    pub(super) fn set_target_object_highlight(&mut self, highlight: Option<M3SelectionUnitDraw>) {
        self.target_object_highlight = highlight;
    }

    #[allow(clippy::too_many_arguments)]
    fn update_selection_rings(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        map: &M3Map,
        snapshot: Option<&M3SimSnapshot>,
        hud_state: &M3HudState,
        ground_markers: &[M3GroundMarkerDraw],
        camera_yaw: f32,
        t_sec: f32,
    ) {
        if let Some(gm) = self.ground_markers.as_mut() {
            gm.update(device, queue, &map.mesh.mesh, ground_markers);
        }
        if let Some(sr) = self.selection_rings.as_mut() {
            self.scratch_mana_by_hud_unit.clear();
            if let Some(snap) = snapshot {
                self.scratch_mana_by_hud_unit.extend(
                    snap.monsters
                        .iter()
                        .filter(|m| m.active && !monster_is_hidden_submerged_enemy(m))
                        .map(|m| m.mana_fraction),
                );
            }
            let mana_aligned = self.scratch_mana_by_hud_unit.len() == hud_state.units.len();
            self.scratch_selection_units.clear();
            for (idx, u) in hud_state.units.iter().enumerate() {
                if u.is_ambient || (u.submerged && u.team != 0) || !(u.selected || u.hovered) {
                    continue;
                }
                let team_kind = match u.team {
                    0 if u.controllable => M3SelectionTeamKind::ControllableAlly,
                    0 => M3SelectionTeamKind::UncontrollableAlly,
                    1 => M3SelectionTeamKind::Enemy,
                    _ => M3SelectionTeamKind::UncontrollableAlly,
                };
                let radius = u.radius_cells.max(0.45);
                let mana_fraction = if mana_aligned {
                    self.scratch_mana_by_hud_unit[idx]
                } else {
                    None
                };
                self.scratch_selection_units.push(M3SelectionUnitDraw {
                    cell_xy: [u.cell_pos.0, u.cell_pos.1],
                    radius_cells: radius,
                    height_cells: radius * 1.75,
                    team_kind,
                    selected: u.selected,
                    hovered: u.hovered,
                    submerged: u.submerged,
                    health_fraction: Some(u.health_fraction),
                    mana_fraction,
                });
            }
            if let Some(hl) = self.target_object_highlight {
                self.scratch_selection_units.push(hl);
            }
            sr.update(
                device,
                queue,
                &map.mesh.mesh,
                &self.scratch_selection_units,
                camera_yaw,
                M3SelectionAnimState::at_elapsed_secs(t_sec),
            );
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn encode_main_pass(
        &self,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        color: &wgpu::TextureView,
        depth: &wgpu::TextureView,
        camera: &Camera,
        map: &M3Map,
        draw_list: &[(&M3GpuStaticPart, &wgpu::Buffer, &wgpu::BindGroup)],
        translucent_draw_list: &[(&M3GpuStaticPart, &wgpu::Buffer, &wgpu::BindGroup)],
        dynamic_start: usize,
    ) {
        let cam_target = camera.target;
        // Static structures have their ground darkening baked into the landscape lightmap;
        // swaying trees and dynamic actors cast projected shadow-map silhouettes onto terrain.
        let shadow_extent = (camera.distance * 1.15).clamp(6.0, 32.0);
        self.shadow_map
            .update(queue, &map.light, cam_target, shadow_extent);
        self.shadow_map
            .render_shadow_map(encoder, &draw_list[dynamic_start..]);

        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("Myth III Main Pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: color,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(self.clear_color),
                        store: wgpu::StoreOp::Store,
                    },
                    depth_slice: None,
                })],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: depth,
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

            let terrain_vb = self
                .lowered_terrain_vb
                .as_ref()
                .unwrap_or(&self.terrain_mesh.vertex_buffer);
            if let Some(detail) = &self.m3_detail {
                detail.render_terrain(
                    &mut pass,
                    &self.terrain_renderer,
                    &self.terrain_mesh,
                    self.landscape_tex.as_ref().map(|t| &t.bind_group),
                    terrain_vb,
                );
            } else {
                self.terrain_renderer.render_terrain_with(
                    &mut pass,
                    &self.terrain_mesh,
                    self.landscape_tex.as_ref().map(|t| &t.bind_group),
                    terrain_vb,
                );
            }

            self.shadow_map.draw_on_terrain(
                &mut pass,
                &self.terrain_renderer.uniform_bind_group,
                &self.terrain_mesh,
                terrain_vb,
            );

            self.m3_model_renderer.draw_posed_instances(
                &mut pass,
                &self.terrain_renderer.uniform_bind_group,
                draw_list,
            );
            self.m3_model_renderer.draw_posed_instances_translucent(
                &mut pass,
                &self.terrain_renderer.uniform_bind_group,
                translucent_draw_list,
            );
        }
    }

    fn encode_billboard_pass(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        interface: &wgpu::TextureView,
        depth: &wgpu::TextureView,
    ) {
        let has_water = self.water.is_some();
        let has_grsp = self
            .grsp
            .as_ref()
            .is_some_and(|g| g.instances_buf.as_slice().is_some());
        let has_effects = self
            .effects
            .as_ref()
            .is_some_and(|e| e.instances_buf.as_slice().is_some());
        let has_dynamic_effects = self.dynamic_effects.instances_buf.as_slice().is_some()
            && self.dynamic_effects.atlas.is_some();
        let has_proj_sprites = self.proj_sprites.instances_buf.as_slice().is_some()
            && self.proj_sprites.atlas.is_some();
        let has_lightning = self.lightning.as_ref().is_some_and(|l| l.has_vertices());
        let has_rain = self
            .weather_rain
            .as_ref()
            .is_some_and(|r| r.instances_buf.as_slice().is_some());
        let has_ground_markers = self
            .ground_markers
            .as_ref()
            .is_some_and(|gm| gm.has_vertices());
        let has_selection_rings = self
            .selection_rings
            .as_ref()
            .is_some_and(|sr| sr.has_vertices());
        if has_water
            || has_grsp
            || has_effects
            || has_dynamic_effects
            || has_proj_sprites
            || has_lightning
            || has_rain
            || has_ground_markers
            || has_selection_rings
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("Myth III Billboards Pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: interface,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Load,
                        store: wgpu::StoreOp::Store,
                    },
                    depth_slice: None,
                })],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: depth,
                    depth_ops: Some(wgpu::Operations {
                        load: wgpu::LoadOp::Load,
                        store: wgpu::StoreOp::Store,
                    }),
                    stencil_ops: None,
                }),
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            if let Some(water) = &self.water {
                water.draw(&mut pass, &self.terrain_renderer.uniform_bind_group);
            }
            if let Some(gm) = &self.ground_markers
                && gm.has_vertices()
            {
                gm.draw(&mut pass, &self.terrain_renderer.uniform_bind_group);
            }
            if let Some(sr) = &self.selection_rings
                && sr.has_vertices()
            {
                sr.draw(&mut pass, &self.terrain_renderer.uniform_bind_group);
            }
            if let Some(grsp) = &self.grsp
                && let Some((buf, count)) = grsp.instances_buf.as_slice()
            {
                self.billboard_renderer.render(
                    &mut pass,
                    &self.terrain_renderer.uniform_bind_group,
                    Some(&grsp.atlas.bind_group),
                    buf,
                    count,
                );
            }
            if let Some(effects) = &self.effects
                && let Some((buf, count)) = effects.instances_buf.as_slice()
            {
                self.billboard_renderer.render(
                    &mut pass,
                    &self.terrain_renderer.uniform_bind_group,
                    Some(&effects.atlas.bind_group),
                    buf,
                    count,
                );
            }
            if let (Some(atlas), Some((buf, count))) = (
                self.dynamic_effects.atlas.as_ref(),
                self.dynamic_effects.instances_buf.as_slice(),
            ) {
                self.billboard_renderer.render(
                    &mut pass,
                    &self.terrain_renderer.uniform_bind_group,
                    Some(&atlas.bind_group),
                    buf,
                    count,
                );
            }
            if let (Some(atlas), Some((buf, count))) = (
                self.proj_sprites.atlas.as_ref(),
                self.proj_sprites.instances_buf.as_slice(),
            ) {
                self.billboard_renderer.render(
                    &mut pass,
                    &self.terrain_renderer.uniform_bind_group,
                    Some(&atlas.bind_group),
                    buf,
                    count,
                );
            }
            if let Some(lightning) = &self.lightning
                && lightning.has_vertices()
            {
                lightning
                    .renderer
                    .draw(&mut pass, &self.terrain_renderer.uniform_bind_group);
            }
            if let Some(rain) = &self.weather_rain
                && let Some((buf, count)) = rain.instances_buf.as_slice()
            {
                self.billboard_renderer.render(
                    &mut pass,
                    &self.terrain_renderer.uniform_bind_group,
                    Some(&rain.atlas.bind_group),
                    buf,
                    count,
                );
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn render(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        color: &wgpu::TextureView,
        interface: &wgpu::TextureView,
        depth: &wgpu::TextureView,
        ui: UiScale,
        ui_filter: Option<UiFilter>,
        camera: &Camera,
        map: &M3Map,
        snapshot: Option<&M3SimSnapshot>,
        prev_snapshot: Option<&M3SimSnapshot>,
        alpha: f32,
        hud_state: &M3HudState,
        ground_markers: &[M3GroundMarkerDraw],
        sim_tick: u32,
    ) -> usize {
        self.render_scaled(
            device,
            queue,
            encoder,
            color,
            interface,
            depth,
            None,
            ui,
            ui_filter,
            camera,
            map,
            snapshot,
            prev_snapshot,
            alpha,
            hud_state,
            ground_markers,
            sim_tick,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn render_scaled(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        color: &wgpu::TextureView,
        interface: &wgpu::TextureView,
        depth: &wgpu::TextureView,
        scene_scale: Option<&mandrake_render::SceneScaleTarget>,
        ui: UiScale,
        ui_filter: Option<UiFilter>,
        camera: &Camera,
        map: &M3Map,
        snapshot: Option<&M3SimSnapshot>,
        prev_snapshot: Option<&M3SimSnapshot>,
        alpha: f32,
        hud_state: &M3HudState,
        ground_markers: &[M3GroundMarkerDraw],
        sim_tick: u32,
    ) -> usize {
        self.render_frame_id = self.render_frame_id.wrapping_add(1);
        let frame_id = self.render_frame_id;
        let alpha = alpha.clamp(0.0, 1.0);
        let (width, height) = ui.window;
        let (scene_w, scene_h) =
            scene_scale.map_or((width, height), mandrake_render::SceneScaleTarget::size);
        let aspect = width as f32 / height.max(1) as f32;
        let t_sec = (sim_tick as f32 - (1.0 - alpha)).max(0.0) / 30.0;

        if let Some(water) = self.water.as_mut() {
            water.update_time(queue, t_sec);
        }

        if let Some(snap) = snapshot
            && snap.mesh_height_epoch != self.applied_mesh_height_epoch
            && !snap.mesh_cell_heights.is_empty()
        {
            let updates: Vec<(usize, i16, i16)> = snap
                .mesh_cell_heights
                .iter()
                .map(|c| (c.cell_index, c.physical_height, c.media_height))
                .collect();
            let verts = self.lowered_terrain_verts.get_or_insert_with(|| {
                M3WaterRenderer::build_lowered_terrain_vertices(&self.terrain_mesh, &map.mesh.mesh)
            });
            let dirty_range =
                M3WaterRenderer::patch_terrain_ripple_heights(verts, &map.mesh.mesh, &updates);
            if let Some(vb) = self.lowered_terrain_vb.as_ref() {
                if let Some((start, end)) = dirty_range {
                    M3WaterRenderer::upload_terrain_ripple_slice(queue, vb, verts, start, end);
                }
            } else {
                self.lowered_terrain_vb = Some(
                    M3WaterRenderer::create_lowered_terrain_buffer_from_vertices(device, verts),
                );
            }
            if let Some(water) = self.water.as_mut() {
                water.patch_ripple_heights(queue, &map.mesh.mesh, &updates);
            }
            self.applied_mesh_height_epoch = snap.mesh_height_epoch;
        }

        let cam_target = camera.target;
        let cull_radius = BASE_MODEL_CULL_RADIUS.max(camera.distance * 2.5);
        let cull_radius_sq = cull_radius * cull_radius;

        let mut uniforms = SceneUniforms::from_camera(camera, aspect)
            .with_viewport(scene_w, scene_h)
            .with_fog(&self.fog);
        let cam_eye = [
            uniforms.camera_pos[0],
            uniforms.camera_pos[1],
            uniforms.camera_pos[2],
        ];
        let mut candidate_lights = std::mem::take(&mut self.scratch_candidate_lights);
        candidate_lights.clear();
        self.collect_base_lights(map, snapshot, cam_target, t_sec, &mut candidate_lights);

        let mut visible_static = std::mem::take(&mut self.scratch_visible_static);
        visible_static.clear();
        let mut visible_scenery = std::mem::take(&mut self.scratch_visible_scenery);
        visible_scenery.clear();
        let mut visible_dynamic = std::mem::take(&mut self.scratch_visible_dynamic);
        visible_dynamic.clear();
        let mut visible_translucent = std::mem::take(&mut self.scratch_visible_translucent);
        visible_translucent.clear();
        let mut dynamic_lpgrs = std::mem::take(&mut self.scratch_dynamic_lpgrs);
        dynamic_lpgrs.clear();

        let rewound = sim_tick < self.last_lpgr_tick;
        let stepped = sim_tick > self.last_lpgr_tick;

        self.collect_visible_models(
            device,
            queue,
            map,
            snapshot,
            prev_snapshot,
            alpha,
            cam_eye,
            cam_target,
            cull_radius_sq,
            sim_tick,
            frame_id,
            rewound,
            &mut visible_static,
            &mut visible_scenery,
            &mut visible_dynamic,
            &mut visible_translucent,
            &mut dynamic_lpgrs,
        );

        self.update_effects(
            device,
            queue,
            map,
            snapshot,
            prev_snapshot,
            alpha,
            [
                uniforms.camera_pos[0],
                uniforms.camera_pos[1],
                uniforms.camera_pos[2],
            ],
            cam_target,
            cull_radius_sq,
            sim_tick,
            rewound,
            stepped,
            t_sec,
            &mut dynamic_lpgrs,
            &mut candidate_lights,
        );
        self.scratch_dynamic_lpgrs = dynamic_lpgrs;

        self.update_lights(queue, &mut uniforms, &mut candidate_lights);
        self.scratch_candidate_lights = candidate_lights;

        self.update_selection_rings(
            device,
            queue,
            map,
            snapshot,
            hud_state,
            ground_markers,
            camera.yaw,
            t_sec,
        );
        if let Some(lightning) = self.lightning.as_mut() {
            if let Some(snap) = snapshot {
                let cam_pos = [
                    uniforms.camera_pos[0],
                    uniforms.camera_pos[1],
                    uniforms.camera_pos[2],
                ];
                lightning.update(device, queue, &map.mesh.mesh, &snap.lightning, cam_pos);
            } else {
                lightning.clear();
            }
        }

        let mut draw_list: Vec<(&M3GpuStaticPart, &wgpu::Buffer, &wgpu::BindGroup)> =
            Vec::with_capacity(
                visible_static.len() + visible_scenery.len() + visible_dynamic.len(),
            );
        for &(placed_idx, pose_key) in &visible_static {
            let p = &self.placed_models[placed_idx];
            let cached = &self.skmd_cache[p.skmd_idx];
            if let (Some(part), Some(vb)) = (
                cached.parts.get(p.part_idx),
                cached
                    .pose_cache
                    .get(&pose_key)
                    .and_then(|pose| pose.buffers.get(p.part_idx)),
            ) {
                draw_list.push((&part.gpu, vb, &p.instance_bg));
            }
        }
        for &(slot_idx, skmd_idx, part_idx, pose_ref) in &visible_scenery {
            let cached = &self.skmd_cache[skmd_idx];
            let vb = match pose_ref {
                PoseBufferRef::Cached(pose_key) => cached
                    .pose_cache
                    .get(&pose_key)
                    .and_then(|pose| pose.buffers.get(part_idx)),
                PoseBufferRef::DynamicVb(vb_idx) => {
                    self.dynamic_vb_slots.get(vb_idx).map(|s| &s.buffer)
                }
            };
            if let (Some(part), Some(vb), Some(slot)) = (
                cached.parts.get(part_idx),
                vb,
                self.dynamic_slots.get(slot_idx),
            ) {
                draw_list.push((&part.gpu, vb, &slot.bind_group));
            }
        }
        let dynamic_start = draw_list.len();
        for &(slot_idx, skmd_idx, part_idx, pose_ref) in &visible_dynamic {
            let cached = &self.skmd_cache[skmd_idx];
            let vb = match pose_ref {
                PoseBufferRef::Cached(pose_key) => cached
                    .pose_cache
                    .get(&pose_key)
                    .and_then(|pose| pose.buffers.get(part_idx)),
                PoseBufferRef::DynamicVb(vb_idx) => {
                    self.dynamic_vb_slots.get(vb_idx).map(|s| &s.buffer)
                }
            };
            if let (Some(part), Some(vb), Some(slot)) = (
                cached.parts.get(part_idx),
                vb,
                self.dynamic_slots.get(slot_idx),
            ) {
                draw_list.push((&part.gpu, vb, &slot.bind_group));
            }
        }

        let mut translucent_draw_list: Vec<(&M3GpuStaticPart, &wgpu::Buffer, &wgpu::BindGroup)> =
            Vec::with_capacity(visible_translucent.len());
        for &(slot_idx, skmd_idx, part_idx, pose_ref) in &visible_translucent {
            let cached = &self.skmd_cache[skmd_idx];
            let vb = match pose_ref {
                PoseBufferRef::Cached(pose_key) => cached
                    .pose_cache
                    .get(&pose_key)
                    .and_then(|pose| pose.buffers.get(part_idx)),
                PoseBufferRef::DynamicVb(vb_idx) => {
                    self.dynamic_vb_slots.get(vb_idx).map(|s| &s.buffer)
                }
            };
            if let (Some(part), Some(vb), Some(slot)) = (
                cached.parts.get(part_idx),
                vb,
                self.dynamic_slots.get(slot_idx),
            ) {
                translucent_draw_list.push((&part.gpu, vb, &slot.bind_group));
            }
        }

        let (scene_color, scene_interface, scene_depth) = match scene_scale {
            Some(scaled) => (
                scaled.color_view(),
                scaled.interface_view(),
                scaled.depth_view(),
            ),
            None => (color, interface, depth),
        };
        self.encode_main_pass(
            queue,
            encoder,
            scene_color,
            scene_depth,
            camera,
            map,
            &draw_list,
            &translucent_draw_list,
            dynamic_start,
        );
        self.encode_billboard_pass(encoder, scene_interface, scene_depth);
        if let Some(scaled) = scene_scale {
            scaled.blit(encoder, color);
        }

        let draw_count = draw_list.len() + translucent_draw_list.len();
        drop(draw_list);
        drop(translucent_draw_list);
        self.scratch_visible_static = visible_static;
        self.scratch_visible_scenery = visible_scenery;
        self.scratch_visible_dynamic = visible_dynamic;
        self.scratch_visible_translucent = visible_translucent;

        self.hud.render(
            device, queue, encoder, interface, ui, ui_filter, camera, hud_state,
        );

        draw_count
    }
}
