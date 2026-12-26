use std::collections::HashMap;
use std::io::Cursor;
use std::path::{Path, PathBuf};

use mandrake_common::FourCC;
use mandrake_conf::preset_sidecar::parse_fourcc_mac_roman;
use mandrake_m3_render::M3LocalBounds;
use mandrake_render::{
    BillboardRenderer, LandscapeTexture, ModelMesh, ModelRenderer, PointLight, TerrainMesh,
    TerrainRenderer, create_atlas_from_images_with_offsets,
};
use mandrake_tag::collection::{CollectionTag, TerrainTexture};
use mandrake_tag::header::SBTagHeader;
use mandrake_tag::media::MediaDefinition;
use mandrake_tag::mesh::{MarkerPaletteEntry, MeshTag};
use mandrake_tag::object::ObjectDefinition;
use mandrake_tag::projectile::ProjectileDefinition;
use mandrake_tag::scenery::SceneryTag;
use mandrake_tag::unit::UnitTag;
use mandrake_tag::{GeometryTag, LandscapeShading, ModelTag};
use mandrake_view::landscape::LandscapeTexels;
use mandrake_view::media::{MediaSurface, MediaWobble};
use mandrake_view::water::light_from_angles;
use tracing::warn;

use crate::catalog::TagKey;
use crate::m2_studio::catalog::{M2Catalog, M2PluginProject};
use crate::m2_studio::preset::{M2PresetState, load_preset_landscape_sidecar_bytes};
use crate::m2_target::decode_m2_sprite_frame;
use crate::overlays::default_marker_local_bounds;

use super::{
    FLAMING_PROJECTILE_FLAG, MARKER_FLAG_INVISIBLE, PlacedM2Marker, PlacedModelDraw,
    SpriteBillboards, m2_marker_world_pos, marker_model_matrix,
};

pub(super) struct MarkerCounts {
    pub(super) model_markers: usize,
    pub(super) unit_markers: usize,
    pub(super) scenery_markers: usize,
    pub(super) other_markers: usize,
    pub(super) unit_sprites: usize,
    pub(super) scenery_sprites: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum PresetLandscapeSpec {
    Tag(String),
    File(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct ActiveLandscapeKey {
    pub(super) water_source: Option<PresetLandscapeSpec>,
    pub(super) lighting_source: Option<PresetLandscapeSpec>,
    pub(super) neutral_shading: bool,
    pub(super) preset_loaded_dir: Option<PathBuf>,
}

impl ActiveLandscapeKey {
    pub(super) fn from_preset(preset: &M2PresetState) -> Self {
        let water_source = if preset.water_enabled {
            if let Some(tag) = preset
                .water_landscape_tag
                .as_deref()
                .filter(|s| !s.is_empty())
            {
                Some(PresetLandscapeSpec::Tag(tag.to_owned()))
            } else {
                preset
                    .water_landscape_file
                    .as_deref()
                    .filter(|s| !s.is_empty())
                    .map(|rel| PresetLandscapeSpec::File(rel.to_owned()))
            }
        } else {
            None
        };
        let lighting_source = if let Some(tag) = preset
            .lighting_landscape_tag
            .as_deref()
            .filter(|s| !s.is_empty())
        {
            Some(PresetLandscapeSpec::Tag(tag.to_owned()))
        } else {
            preset
                .lighting_landscape_file
                .as_deref()
                .filter(|s| !s.is_empty())
                .map(|rel| PresetLandscapeSpec::File(rel.to_owned()))
        };
        let preset_loaded_dir = preset
            .loaded_path
            .as_deref()
            .and_then(Path::parent)
            .filter(|p| !p.as_os_str().is_empty())
            .map(Path::to_path_buf);
        Self {
            water_source,
            lighting_source,
            neutral_shading: preset.effective_neutral_landscape_shading(),
            preset_loaded_dir,
        }
    }
}

pub(super) struct EffectiveLandscape {
    pub(super) texels: Option<LandscapeTexels>,
    pub(super) rgba: Option<Vec<u8>>,
    pub(super) water_map_rgba: Option<Vec<u8>>,
    pub(super) gpu: Option<LandscapeTexture>,
}

pub fn neutral_rgb16([r, g, b]: [u16; 3]) -> [u16; 3] {
    let l = ((30 * u32::from(r) + 59 * u32::from(g) + 11 * u32::from(b) + 50) / 100)
        .min(u32::from(u16::MAX)) as u16;
    [l, l, l]
}

pub fn neutralize_landscape_shading(shading: &mut LandscapeShading) {
    shading.dark_color = neutral_rgb16(shading.dark_color);
    shading.light_color = neutral_rgb16(shading.light_color);
}

pub fn extract_dot256_payload(bytes: &[u8]) -> Result<&[u8], String> {
    if bytes.len() >= SBTagHeader::SIZE {
        let mut cursor = Cursor::new(&bytes[..SBTagHeader::SIZE]);
        if let Ok(header) = SBTagHeader::read(&mut cursor)
            && header.signature == SBTagHeader::SIGNATURE
        {
            if header.tag_type != FourCC(*b".256") {
                return Err(format!(
                    "loose tag header has type `{}`, expected `.256`",
                    header.tag_type
                ));
            }
            let start = usize::try_from(header.tag_data_offset)
                .ok()
                .filter(|&off| off >= SBTagHeader::SIZE && off <= bytes.len())
                .ok_or_else(|| "invalid loose .256 tag_data_offset".to_owned())?;
            let slice = &bytes[start..];
            let sz = usize::try_from(header.tag_data_size)
                .ok()
                .filter(|&sz| sz > 0 && sz <= slice.len())
                .ok_or_else(|| "truncated loose .256 tag payload".to_owned())?;
            return Ok(&slice[..sz]);
        }
    }
    Ok(bytes)
}

pub fn decode_landscape_dot256_strict(
    bytes: &[u8],
    submesh_w: u16,
    submesh_h: u16,
) -> Result<TerrainTexture, String> {
    let payload = extract_dot256_payload(bytes)?;
    let expected_sections = 2usize
        .checked_mul(usize::from(submesh_w))
        .and_then(|v| v.checked_mul(usize::from(submesh_h)))
        .filter(|&n| n > 0)
        .ok_or_else(|| format!("invalid mesh submesh dimensions {submesh_w}x{submesh_h}"))?;
    if payload.len() < TerrainTexture::HDR + 1024 {
        return Err(format!(
            ".256 payload too small ({} bytes, expected >= {})",
            payload.len(),
            TerrainTexture::HDR + 1024
        ));
    }
    let sections = i32::from_be_bytes([payload[96], payload[97], payload[98], payload[99]]);
    if sections < 0 || sections as usize != expected_sections {
        return Err(format!(
            "landscape .256 has {sections} section(s), expected {expected_sections} for {submesh_w}x{submesh_h} submeshes"
        ));
    }
    TerrainTexture::from_dot256_strict(payload, u32::from(submesh_w), u32::from(submesh_h))
        .map_err(|e| e.to_string())
}

pub(super) fn resolve_bytes(
    catalog: Option<&M2Catalog>,
    project: &M2PluginProject,
    key: TagKey,
) -> Option<Vec<u8>> {
    if let Some(tag) = project.get_tag(key) {
        return Some(tag.data.clone());
    }
    catalog.and_then(|c| c.read_tag_data(key).ok().map(|(_, _, data)| data))
}

pub(super) fn resolve_media_surface(
    catalog: Option<&M2Catalog>,
    project: &M2PluginProject,
    mesh: &MeshTag,
) -> Option<MediaSurface> {
    let key = TagKey::new(FourCC(*b"medi"), mesh.media_tag);
    if let Some(raw) = resolve_bytes(catalog, project, key)
        && MediaDefinition::from_bytes(mesh.media_tag, &raw).is_ok()
    {
        return Some(MediaSurface {
            mesh_flags: 0,
            wobble: MediaWobble::from_media_bytes(&raw),
        });
    }
    let has_media_cells = mesh.cells.iter().any(|c| (c.flags & 0x1800) != 0);
    has_media_cells.then(MediaSurface::default)
}

pub(super) fn load_stock_landscape(
    catalog: Option<&M2Catalog>,
    project: &M2PluginProject,
    mesh: &MeshTag,
) -> Option<TerrainTexture> {
    let key = TagKey::new(FourCC(*b".256"), mesh.landscape_tag);
    let bytes = resolve_bytes(catalog, project, key)?;
    TerrainTexture::from_dot256(&bytes, u32::from(mesh.submesh_w), u32::from(mesh.submesh_h)).ok()
}

fn load_override_texture(
    spec: &PresetLandscapeSpec,
    catalog: Option<&M2Catalog>,
    project: &M2PluginProject,
    preset: &M2PresetState,
    user_config_dir: Option<&Path>,
    mesh: &MeshTag,
) -> Result<TerrainTexture, String> {
    let raw = match spec {
        PresetLandscapeSpec::Tag(raw_tag) => {
            let tag_id = parse_fourcc_mac_roman(raw_tag)?;
            resolve_bytes(catalog, project, TagKey::new(FourCC(*b".256"), tag_id))
                .ok_or_else(|| format!(".256 tag `{raw_tag}` not found in active archives"))?
        }
        PresetLandscapeSpec::File(rel_path) => load_preset_landscape_sidecar_bytes(
            rel_path,
            preset.loaded_path.as_deref(),
            user_config_dir,
        )?,
    };
    decode_landscape_dot256_strict(&raw, mesh.submesh_w, mesh.submesh_h)
}

#[allow(clippy::too_many_arguments)]
pub(super) fn build_effective_landscape(
    catalog: Option<&M2Catalog>,
    project: &M2PluginProject,
    user_config_dir: Option<&Path>,
    preset: &M2PresetState,
    key: &ActiveLandscapeKey,
    mesh: &MeshTag,
    stock_landscape: Option<&TerrainTexture>,
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    terrain_renderer: &TerrainRenderer,
) -> EffectiveLandscape {
    let mut active_tex: Option<TerrainTexture> = None;
    let mut water_color_texture: Option<&TerrainTexture> = None;

    if let Some(water_spec) = key.water_source.as_ref() {
        match load_override_texture(water_spec, catalog, project, preset, user_config_dir, mesh) {
            Ok(tex) => {
                water_color_texture =
                    stock_landscape.filter(|s| (s.width, s.height) == (tex.width, tex.height));
                active_tex = Some(tex);
            }
            Err(err) => {
                warn!(
                    "Water landscape override for mesh '{}' failed ({err}); falling back",
                    mesh.mesh_id
                );
            }
        }
    }

    if active_tex.is_none()
        && let Some(light_spec) = key.lighting_source.as_ref()
    {
        match load_override_texture(light_spec, catalog, project, preset, user_config_dir, mesh) {
            Ok(tex) => {
                active_tex = Some(tex);
            }
            Err(err) => {
                warn!(
                    "Lighting landscape override for mesh '{}' failed ({err}); falling back to stock landscape",
                    mesh.mesh_id
                );
            }
        }
    }

    if active_tex.is_none() {
        active_tex = stock_landscape.cloned();
    }

    let Some(tex) = active_tex else {
        return EffectiveLandscape {
            texels: None,
            rgba: None,
            water_map_rgba: None,
            gpu: None,
        };
    };

    let texels = LandscapeTexels::new(&tex, &mesh.landscape_shading);
    let rgba = texels.rgba(&[]);
    let water_map_rgba = water_color_texture
        .map(|stock| LandscapeTexels::new(stock, &mesh.landscape_shading).rgba(&[]));
    let gpu = terrain_renderer.create_landscape_texture(
        device,
        queue,
        texels.width,
        texels.height,
        &rgba,
    );
    EffectiveLandscape {
        texels: Some(texels),
        rgba: Some(rgba),
        water_map_rgba,
        gpu: Some(gpu),
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn build_water_shading(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    terrain_renderer: &TerrainRenderer,
    billboard_renderer: &BillboardRenderer,
    mesh: &MeshTag,
    terrain_mesh: &TerrainMesh,
    surface: MediaSurface,
    texels: Option<&LandscapeTexels>,
    rgba: Option<&[u8]>,
    preset: &M2PresetState,
    shared: &mandrake_render::water::SharedWaterPipelines,
) -> mandrake_render::water::WaterShading {
    let mut settings = preset.water;
    if settings.light_direction.is_none()
        && preset.sun_enabled
        && (preset.sun_intensity > 0.0 || preset.sun_shadow_strength > 0.0)
    {
        settings.light_direction =
            Some(light_from_angles(preset.sun_elevation, preset.sun_azimuth));
        settings.sun_aligned_light = true;
    }
    let mut water = mandrake_render::water::WaterShading::new_with_shared(
        device,
        queue,
        terrain_renderer,
        mesh,
        1.0,
        surface,
        &settings,
        billboard_renderer.interface_format,
        billboard_renderer,
        Some(shared),
    );
    water.update_terrain(device, queue, mesh, terrain_mesh);
    if let (Some(texels), Some(rgba)) = (texels, rgba) {
        water.set_landscape(queue, mesh, texels, rgba);
    }
    water
}

fn load_cached_collection<'a>(
    cache: &'a mut HashMap<FourCC, Option<CollectionTag>>,
    catalog: Option<&M2Catalog>,
    project: &M2PluginProject,
    coll_id: FourCC,
) -> Option<&'a CollectionTag> {
    cache
        .entry(coll_id)
        .or_insert_with(|| {
            resolve_bytes(catalog, project, TagKey::new(FourCC(*b".256"), coll_id))
                .and_then(|b| CollectionTag::from_bytes(&b).ok())
        })
        .as_ref()
}

#[allow(clippy::too_many_arguments)]
fn get_or_decode_sprite_slot(
    sprite_slot_cache: &mut HashMap<(FourCC, i16, u16), Option<usize>>,
    coll_cache: &mut HashMap<FourCC, Option<CollectionTag>>,
    catalog: Option<&M2Catalog>,
    project: &M2PluginProject,
    coll_id: FourCC,
    seq_idx: i16,
    obj_scale: u16,
    images: &mut Vec<image::RgbaImage>,
    offsets: &mut Vec<(i16, i16)>,
    world_sizes: &mut Vec<[f32; 2]>,
) -> Option<usize> {
    let key = (coll_id, seq_idx, obj_scale);
    if let Some(&cached) = sprite_slot_cache.get(&key) {
        return cached;
    }
    let slot = load_cached_collection(coll_cache, catalog, project, coll_id)
        .and_then(|coll| decode_m2_sprite_frame(coll, seq_idx, obj_scale))
        .and_then(|decoded| {
            let img = image::RgbaImage::from_raw(decoded.width, decoded.height, decoded.rgba)?;
            let si = images.len();
            images.push(img);
            offsets.push((decoded.offset_x, decoded.offset_y));
            world_sizes.push(decoded.world_size);
            Some(si)
        });
    sprite_slot_cache.insert(key, slot);
    slot
}

#[allow(clippy::type_complexity)]
pub(super) fn build_markers_and_assets(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    catalog: Option<&M2Catalog>,
    project: &M2PluginProject,
    mesh: &MeshTag,
    model_renderer: &ModelRenderer,
    billboard_renderer: &BillboardRenderer,
) -> (
    Vec<ModelMesh>,
    Vec<PlacedModelDraw>,
    Option<SpriteBillboards>,
    Vec<PlacedM2Marker>,
    Vec<(PointLight, bool)>,
    MarkerCounts,
) {
    let mut coll_cache: HashMap<FourCC, Option<CollectionTag>> = HashMap::new();

    let mut geom_cache: HashMap<(FourCC, usize), Option<(usize, M3LocalBounds)>> = HashMap::new();
    let mut model_meshes: Vec<ModelMesh> = Vec::new();
    let mut placed_models: Vec<PlacedModelDraw> = Vec::new();

    let mut images: Vec<image::RgbaImage> = Vec::new();
    let mut offsets: Vec<(i16, i16)> = Vec::new();
    let mut world_sizes: Vec<[f32; 2]> = Vec::new();
    let mut sprite_slot_cache: HashMap<(FourCC, i16, u16), Option<usize>> = HashMap::new();
    let mut pending_sprites: Vec<(usize, [f32; 3], bool)> = Vec::new();

    let mut placed_markers = Vec::with_capacity(mesh.markers.len());
    let mut sample_lights = Vec::new();
    let mut counts = MarkerCounts {
        model_markers: 0,
        unit_markers: 0,
        scenery_markers: 0,
        other_markers: 0,
        unit_sprites: 0,
        scenery_sprites: 0,
    };

    let mut unit_cache: HashMap<FourCC, Option<(FourCC, i16, u16)>> = HashMap::new();
    let mut scen_cache: HashMap<FourCC, Option<(FourCC, i16, bool)>> = HashMap::new();
    let mut proj_fire_cache: HashMap<FourCC, bool> = HashMap::new();

    for (idx, marker) in mesh.markers.iter().enumerate() {
        let palette = mesh.palette_for_marker(marker);
        let palette_tag = palette.map(|p| p.tag_id);
        let world_pos = m2_marker_world_pos(mesh, marker);
        let model_matrix = marker_model_matrix(marker, world_pos);
        let invisible = (marker.flags & MARKER_FLAG_INVISIBLE) != 0;

        let mut model_idx = None;
        let mut local_bounds = None;
        let mut has_sprite = false;

        match marker.marker_type {
            MarkerPaletteEntry::TYPE_MODEL | MarkerPaletteEntry::TYPE_MODEL_ANIM => {
                counts.model_markers += 1;
                if let Some(tag_id) = palette_tag {
                    let mode_tag =
                        resolve_bytes(catalog, project, TagKey::new(FourCC(*b"mode"), tag_id))
                            .and_then(|b| ModelTag::from_bytes(&b).ok());
                    let geom_id = mode_tag.as_ref().map_or(tag_id, |m| m.geometry_tag);
                    let perm_idx = mode_tag
                        .as_ref()
                        .map_or(0, |m| m.permutation_index(marker.model_permutation()));
                    let cached = *geom_cache.entry((geom_id, perm_idx)).or_insert_with(|| {
                        let gbytes = resolve_bytes(
                            catalog,
                            project,
                            TagKey::new(FourCC(*b"geom"), geom_id),
                        )?;
                        let geom = GeometryTag::from_bytes(&gbytes).ok()?;
                        let perm = mode_tag
                            .as_ref()
                            .and_then(|m| m.permutation(marker.model_permutation()))
                            .cloned();
                        let tex_id = resolve_core_collection(catalog, project, geom.texture_tag);
                        let built = if let Some(coll) =
                            load_cached_collection(&mut coll_cache, catalog, project, tex_id)
                        {
                            ModelMesh::from_geometry_with_collection(
                                device,
                                queue,
                                model_renderer,
                                &format!("{geom_id}#{perm_idx}"),
                                &geom,
                                coll,
                                perm.as_ref(),
                            )
                        } else {
                            ModelMesh::from_geometry(device, &format!("{geom_id}"), &geom, None)
                        };
                        let bounds = M3LocalBounds::from_vertices(&built.cpu_vertices)
                            .unwrap_or_else(|| default_marker_local_bounds(marker.marker_type));
                        let mi = model_meshes.len();
                        model_meshes.push(built);
                        Some((mi, bounds))
                    });
                    if let Some((mi, bounds)) = cached {
                        model_idx = Some(mi);
                        local_bounds = Some(bounds);
                        let tint = if invisible {
                            [0.75, 0.85, 1.0, 0.55]
                        } else {
                            [1.0, 1.0, 1.0, 1.0]
                        };
                        let (ubuf, bg) =
                            model_renderer.create_model_bind_group(device, &model_matrix, &tint);
                        let sphere = model_meshes[mi].world_bounding_sphere(&model_matrix);
                        placed_models.push(PlacedModelDraw {
                            model_mesh_idx: mi,
                            _uniform_buf: ubuf,
                            bind_group: bg,
                            bound_sphere: sphere,
                            invisible,
                        });
                    }
                }
            }
            MarkerPaletteEntry::TYPE_UNIT => {
                counts.unit_markers += 1;
                if let Some(unit_id) = palette_tag {
                    let info = *unit_cache.entry(unit_id).or_insert_with(|| {
                        let ubytes = resolve_bytes(
                            catalog,
                            project,
                            TagKey::new(FourCC(*b"unit"), unit_id),
                        )?;
                        let unit = UnitTag::from_unit_bytes(&ubytes).ok()?;
                        let mbytes = resolve_bytes(
                            catalog,
                            project,
                            TagKey::new(FourCC(*b"mons"), unit.monster_tag_id),
                        )?;
                        let mons = UnitTag::from_mons_bytes(&mbytes).ok()?;
                        let coll =
                            resolve_core_collection(catalog, project, mons.animation_collection);
                        let scale = mons
                            .object_tag
                            .and_then(|oid| {
                                resolve_bytes(catalog, project, TagKey::new(FourCC(*b"obje"), oid))
                                    .and_then(|ob| ObjectDefinition::from_bytes(oid, &ob).ok())
                            })
                            .map_or(256u16, |o| o.scale.clamp(64, 1024));
                        Some((coll, mons.standing_sequence, scale))
                    });
                    if let Some((coll_id, seq_idx, obj_scale)) = info
                        && let Some(si) = get_or_decode_sprite_slot(
                            &mut sprite_slot_cache,
                            &mut coll_cache,
                            catalog,
                            project,
                            coll_id,
                            seq_idx,
                            obj_scale,
                            &mut images,
                            &mut offsets,
                            &mut world_sizes,
                        )
                    {
                        has_sprite = true;
                        counts.unit_sprites += 1;
                        pending_sprites.push((si, world_pos, invisible));
                    }
                }
            }
            MarkerPaletteEntry::TYPE_SCENERY => {
                counts.scenery_markers += 1;
                if let Some(scen_id) = palette_tag {
                    let info = *scen_cache.entry(scen_id).or_insert_with(|| {
                        let sbytes = resolve_bytes(
                            catalog,
                            project,
                            TagKey::new(FourCC(*b"scen"), scen_id),
                        )?;
                        let scen = SceneryTag::from_bytes(&sbytes).ok()?;
                        let coll_id =
                            resolve_core_collection(catalog, project, scen.collection_tag);
                        let is_fire = scen.projectile_tag.is_some_and(|pid| {
                            *proj_fire_cache.entry(pid).or_insert_with(|| {
                                resolve_bytes(catalog, project, TagKey::new(FourCC(*b"proj"), pid))
                                    .and_then(|pb| ProjectileDefinition::from_bytes(pid, &pb).ok())
                                    .is_some_and(|p| p.flags & FLAMING_PROJECTILE_FLAG != 0)
                            })
                        });
                        Some((coll_id, scen.sequence_index, is_fire))
                    });
                    if let Some((coll_id, seq_idx, is_fire)) = info {
                        if is_fire {
                            sample_lights.push((
                                PointLight {
                                    pos: [world_pos[0], world_pos[1] + 0.75, world_pos[2], 12.0],
                                    color: [1.0, 0.56, 0.18, 1.0],
                                },
                                true,
                            ));
                        }
                        if let Some(si) = get_or_decode_sprite_slot(
                            &mut sprite_slot_cache,
                            &mut coll_cache,
                            catalog,
                            project,
                            coll_id,
                            seq_idx,
                            256,
                            &mut images,
                            &mut offsets,
                            &mut world_sizes,
                        ) {
                            has_sprite = true;
                            counts.scenery_sprites += 1;
                            pending_sprites.push((si, world_pos, invisible));
                        }
                    }
                }
            }
            MarkerPaletteEntry::TYPE_PROJECTILE => {
                counts.other_markers += 1;
                if let Some(proj_id) = palette_tag {
                    let is_fire = *proj_fire_cache.entry(proj_id).or_insert_with(|| {
                        resolve_bytes(catalog, project, TagKey::new(FourCC(*b"proj"), proj_id))
                            .and_then(|pb| ProjectileDefinition::from_bytes(proj_id, &pb).ok())
                            .is_some_and(|p| p.flags & FLAMING_PROJECTILE_FLAG != 0)
                    });
                    if is_fire {
                        sample_lights.push((
                            PointLight {
                                pos: [world_pos[0], world_pos[1] + 0.5, world_pos[2], 10.0],
                                color: [1.0, 0.62, 0.25, 0.9],
                            },
                            true,
                        ));
                    }
                }
            }
            _ => {
                counts.other_markers += 1;
            }
        }

        placed_markers.push(PlacedM2Marker {
            marker_index: idx,
            marker_id: marker.marker_id,
            marker_type: marker.marker_type,
            difficulty_flags: marker.difficulty_flags,
            invisible,
            world_pos,
            model_matrix,
            palette_tag,
            local_bounds,
            model_idx,
            has_sprite,
        });
    }

    let sprites = if !images.is_empty() && !pending_sprites.is_empty() {
        let atlas = create_atlas_from_images_with_offsets(
            device,
            queue,
            &billboard_renderer.texture_bind_group_layout,
            &images,
            &offsets,
        );
        let mut base_instances = Vec::with_capacity(pending_sprites.len());
        for (slot, pos, invisible) in pending_sprites {
            if let Some(mut inst) =
                atlas.create_instance_with_world_size(slot, pos, world_sizes[slot], false)
            {
                if invisible {
                    inst.tint = [0.75, 0.85, 1.0, 0.55];
                }
                base_instances.push(inst);
            }
        }
        (!base_instances.is_empty()).then(|| SpriteBillboards {
            atlas,
            sorted_instances: Vec::with_capacity(base_instances.len()),
            base_instances,
            sort_scratch: Default::default(),
            sort_order: Default::default(),
            last_sort_view: None,
            instance_buffer: None,
        })
    } else {
        None
    };

    (
        model_meshes,
        placed_models,
        sprites,
        placed_markers,
        sample_lights,
        counts,
    )
}

fn resolve_core_collection(
    catalog: Option<&M2Catalog>,
    project: &M2PluginProject,
    core_or_coll: FourCC,
) -> FourCC {
    if let Some(core_bytes) = resolve_bytes(
        catalog,
        project,
        TagKey::new(FourCC(*b"core"), core_or_coll),
    ) && core_bytes.len() >= 4
        && core_bytes[..4] != [0; 4]
        && core_bytes[..4] != [0xff; 4]
        && core_bytes[..4].iter().all(|b| !b.is_ascii_control())
    {
        return FourCC([core_bytes[0], core_bytes[1], core_bytes[2], core_bytes[3]]);
    }
    core_or_coll
}
