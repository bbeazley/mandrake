use std::collections::HashMap;
use std::path::{Path, PathBuf};

use mandrake_common::FourCC;
use mandrake_m3_render::M3ModelRenderer;
use mandrake_m3_sim::M3Sim;
use mandrake_rec::m3::{M3MonsterInitializer, M3Recording};
use mandrake_render::PointLight;
use mandrake_tag::m3::{
    GlliTag, LoliTag, M3MeshTag, M3MonsterVisuals, M3SceneryTag, M3UnitTag, open_m3_tags,
};
use mandrake_tag::{ObjectDefinition, TagArchive};
use mandrake_view::camera::{Camera, ObserverController, ObserverLimits};
use mandrake_view::m3::{M3GlobalLight, M3LocalLightParams, m3_model_matrix_angles};
use tracing::{info, warn};

use crate::args::Args;
use crate::clock::{SystemTime, UNIX_EPOCH};

use super::effects::{LpgrChainInfo, RawLpgrEmitter, mons_ambient_lpgr_tag, walk_lpgr_chain};
use super::skmd::{BoneEffectTag, CachedSkmd, PlacedModel, load_skmd_gpu, transform_point};

pub(super) const MARKER_TYPE_SCENERY: i16 = 1;
pub(super) const MARKER_TYPE_UNIT: i16 = 3;
pub(super) const MARKER_FLAG_INVISIBLE: u32 = 0x0001;
pub(super) struct M3Map {
    pub(super) archive: TagArchive,
    pub(super) mesh: M3MeshTag,
    pub(super) mesh_name: String,
    pub(super) light: M3GlobalLight,
    pub(super) film: Option<M3Recording>,
    pub(super) game_dir: PathBuf,
}

pub(super) fn tag_data(archive: &TagArchive, group: &[u8; 4], id: FourCC) -> Option<Vec<u8>> {
    let entry = archive.find_tag_by_id(FourCC::new(*group), id)?;
    archive.get_tag_data(entry).ok()
}

pub(super) fn resolve_m3_film(path: &Path, game_dir: &Path) -> PathBuf {
    if path.is_absolute() || path.exists() {
        return path.to_path_buf();
    }
    game_dir.join("recordings").join(path)
}

pub(super) fn load_m3_map_by_id(game_dir: &Path, mesh_id: FourCC) -> anyhow::Result<M3Map> {
    let archive = open_m3_tags(game_dir)
        .map_err(|e| anyhow::anyhow!("Myth III tags in {}: {e}", game_dir.display()))?;
    let entry = archive
        .find_tag_by_id(FourCC::new(*b"mesh"), mesh_id)
        .ok_or_else(|| anyhow::anyhow!("Myth III: mesh {mesh_id} not found"))?;
    let mesh_name = entry.name.clone();
    let raw = archive
        .get_tag_data(entry)
        .map_err(|e| anyhow::anyhow!("Myth III mesh {mesh_id}: {e}"))?;
    let mut mesh = M3MeshTag::from_bytes(&raw)?;
    mesh.mesh.mesh_id = mesh_id;
    let light = mesh
        .global_lighting_tag
        .and_then(|id| tag_data(&archive, b"glli", id))
        .and_then(|d| GlliTag::from_bytes(&d).ok())
        .map(|g| M3GlobalLight::from_glli(&g))
        .unwrap_or_default();
    Ok(M3Map {
        archive,
        mesh,
        mesh_name,
        light,
        film: None,
        game_dir: game_dir.to_path_buf(),
    })
}

pub(super) fn load_m3_map(
    game_dir: &Path,
    film: Option<&Path>,
    mesh_arg: Option<&str>,
) -> anyhow::Result<M3Map> {
    let archive = open_m3_tags(game_dir)
        .map_err(|e| anyhow::anyhow!("Myth III tags in {}: {e}", game_dir.display()))?;
    info!(
        "Myth III: {} tags from {}",
        archive.tag_count(),
        game_dir.display()
    );

    let loaded_film = if let Some(f) = film {
        let path = resolve_m3_film(f, game_dir);
        let bytes = mandrake_common::game_vfs()
            .read_file(&path.to_string_lossy())
            .map_err(|e| anyhow::anyhow!("Myth III film {}: {e}", path.display()))?;
        let rec = M3Recording::from_bytes(&bytes)
            .map_err(|e| anyhow::anyhow!("Myth III film {}: {e}", path.display()))?;
        info!(
            "Myth III film '{}': mesh {}, {} ticks",
            rec.header.name, rec.header.mesh_tag_id, rec.header.end_tick
        );
        Some(rec)
    } else if mesh_arg.is_none() {
        let default_rec = game_dir.join("recordings").join("Last Recording");
        mandrake_common::game_vfs()
            .read_file(&default_rec.to_string_lossy())
            .ok()
            .and_then(|b| M3Recording::from_bytes(&b).ok())
    } else {
        None
    };
    let film_mesh_id = loaded_film.as_ref().map(|r| r.header.mesh_tag_id);

    let entry = match (film_mesh_id, mesh_arg) {
        (Some(id), _) => archive
            .find_tag_by_id(FourCC::new(*b"mesh"), id)
            .ok_or_else(|| anyhow::anyhow!("Myth III: mesh {id} not found"))?,
        (None, Some(q)) => {
            let query = crate::map_load::MeshQuery::from_arg(q);
            crate::map_load::find_mesh_entry(&[&archive], &query)
                .map(|(_, e)| e)
                .ok_or_else(|| anyhow::anyhow!("Myth III: no mesh matches '{q}'"))?
        }
        (None, None) => archive
            .find_tag_by_id(FourCC::new(*b"mesh"), FourCC::new(*b"02ci"))
            .or_else(|| {
                archive
                    .find_tags_by_type(FourCC::new(*b"mesh"))
                    .into_iter()
                    .next()
            })
            .ok_or_else(|| anyhow::anyhow!("Myth III: no mesh tags found"))?,
    };

    let mesh_name = entry.name.clone();
    let mesh_id = entry.tag_id;
    let raw = archive
        .get_tag_data(entry)
        .map_err(|e| anyhow::anyhow!("Myth III mesh {mesh_id}: {e}"))?;
    let mut mesh = M3MeshTag::from_bytes(&raw)?;
    mesh.mesh.mesh_id = mesh_id;

    let light = mesh
        .global_lighting_tag
        .and_then(|id| tag_data(&archive, b"glli", id))
        .and_then(|d| GlliTag::from_bytes(&d).ok())
        .map(|g| M3GlobalLight::from_glli(&g))
        .unwrap_or_default();

    info!(
        "Myth III mesh {mesh_id} '{mesh_name}': {}x{} cells, txst {:?}, glli {:?}, grsp {:?}, {} markers",
        mesh.mesh.cell_width,
        mesh.mesh.cell_height,
        mesh.terrain_txst,
        mesh.global_lighting_tag,
        mesh.ground_sprites_tag,
        mesh.mesh.markers.len(),
    );

    Ok(M3Map {
        archive,
        mesh,
        mesh_name,
        light,
        film: loaded_film,
        game_dir: game_dir.to_path_buf(),
    })
}

pub(super) fn start_camera(map: &M3Map, args: &Args) -> Camera {
    let teams = crate::start_camera::StartTeams {
        mode: 2,
        local_team: 0,
        players: Vec::new(),
    };
    let limits = observer_limits(&map.mesh);
    let mut cam = crate::start_camera::initial_camera_with_limits(
        &map.mesh.mesh,
        args,
        &teams,
        1.0,
        Some(&limits),
    );
    // Myth III uses a centered perspective frustum rather than Myth II's off-center 2/7 shift.
    cam.principal_offset_y = 0.0;
    cam.near = 1.0;
    cam
}

pub(super) fn observer_limits(mesh: &M3MeshTag) -> ObserverLimits {
    ObserverLimits {
        half_width: f32::from(mesh.mesh.cell_width) * 0.5,
        half_height: f32::from(mesh.mesh.cell_height) * 0.5,
        width: mesh.mesh.cell_width as i16,
        height: mesh.mesh.cell_height as i16,
        margins: mesh.header.edge_margins,
    }
}

pub(super) fn place_camera_at(
    mesh: &mandrake_tag::mesh::MeshTag,
    observer: &ObserverController,
    camera: &mut Camera,
) {
    let half_w = f32::from(mesh.cell_width) * 0.5;
    let half_d = f32::from(mesh.cell_height) * 0.5;
    observer.apply_to(camera, |x, z| {
        mesh.terrain_height_at(half_w - x, z + half_d)
    });
}

pub(super) struct M3LocalLight {
    pub(super) base: PointLight,
    pub(super) flickers: bool,
    pub(super) phase: f32,
}

pub(super) fn loli_flickers(loli: &LoliTag) -> bool {
    (loli.words[14] > 0 || loli.words[15] > 0) && (loli.words[12] > 0 || loli.words[13] > 0)
}

pub(super) fn object_scale_for(archive: &TagArchive, object_tag: Option<FourCC>) -> f32 {
    let Some(id) = object_tag else {
        return 1.0;
    };
    let Some(raw) = tag_data(archive, b"obje", id) else {
        return 1.0;
    };
    let Ok(obje) = ObjectDefinition::from_bytes(id, &raw) else {
        return 1.0;
    };
    if obje.scale == 0 {
        1.0
    } else {
        f32::from(obje.scale) / 256.0
    }
}

pub(super) type SkmdCacheKey = (FourCC, Option<[u8; 3]>, Option<[u8; 3]>);

#[allow(clippy::type_complexity)]
pub(super) fn collect_placed_models_and_lights(
    map: &M3Map,
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    renderer: &M3ModelRenderer,
    include_marker_units: bool,
) -> (
    Vec<CachedSkmd>,
    HashMap<SkmdCacheKey, Option<usize>>,
    Vec<PlacedModel>,
    Vec<M3LocalLight>,
    Vec<RawLpgrEmitter>,
    usize,
    usize,
) {
    let mut skmd_indices: HashMap<SkmdCacheKey, Option<usize>> = HashMap::new();
    let mut cache: Vec<CachedSkmd> = Vec::new();
    let mut placed = Vec::new();
    let mut lights = Vec::new();
    let mut raw_emitters = Vec::new();
    let mut unit_count = 0usize;
    let mut scen_count = 0usize;

    const SCENERY_FLAG_RANDOM_FACING: u32 = 0x2;
    let mut scen_skmd: HashMap<FourCC, Option<(FourCC, f32, i16, bool)>> = HashMap::new();
    #[allow(clippy::type_complexity)]
    let mut unit_skmd: HashMap<
        FourCC,
        Option<(
            FourCC,
            f32,
            Option<[u8; 3]>,
            Option<[u8; 3]>,
            Option<FourCC>,
        )>,
    > = HashMap::new();
    let mut lpgr_cache: HashMap<FourCC, LpgrChainInfo> = HashMap::new();

    for (marker_idx, marker) in map.mesh.mesh.markers.iter().enumerate() {
        if marker.flags & MARKER_FLAG_INVISIBLE != 0 {
            continue;
        }
        if !include_marker_units && marker.marker_type == MARKER_TYPE_UNIT {
            continue;
        }
        let Some(pal) = map
            .mesh
            .mesh
            .palettes
            .iter()
            .filter(|p| p.marker_type == marker.marker_type)
            .nth(marker.palette_index as usize)
        else {
            continue;
        };

        let (
            skmd_opt,
            is_unit,
            seq_idx,
            random_facing,
            primary_color,
            secondary_color,
            ambient_lpgr,
        ) = match marker.marker_type {
            MARKER_TYPE_SCENERY => {
                let info = *scen_skmd.entry(pal.tag_id).or_insert_with(|| {
                    let raw = tag_data(&map.archive, b"scen", pal.tag_id)?;
                    let scen = M3SceneryTag::from_bytes(&raw).ok()?;
                    let skmd_id = scen.intact_skmd?;
                    let scale = object_scale_for(&map.archive, scen.object_tag);
                    let random_facing = (scen.flags & SCENERY_FLAG_RANDOM_FACING) != 0;
                    Some((skmd_id, scale, scen.sequence_index, random_facing))
                });
                match info {
                    Some((id, scale, seq, rand_f)) => {
                        (Some((id, scale)), false, seq, rand_f, None, None, None)
                    }
                    None => (None, false, -1, false, None, None, None),
                }
            }
            MARKER_TYPE_UNIT => {
                let info = *unit_skmd.entry(pal.tag_id).or_insert_with(|| {
                    let u_raw = tag_data(&map.archive, b"unit", pal.tag_id)?;
                    let unit = M3UnitTag::from_bytes(&u_raw).ok()?;
                    let m_raw = tag_data(&map.archive, b"mons", unit.monster_tag)?;
                    let mons = M3MonsterVisuals::from_bytes(&m_raw).ok()?;
                    let skmd_id = mons.skmd_tag?;
                    let scale = object_scale_for(&map.archive, mons.object_tag);
                    let ambient = mons_ambient_lpgr_tag(&map.archive, unit.monster_tag);
                    Some((
                        skmd_id,
                        scale,
                        unit.primary_color,
                        unit.secondary_color,
                        ambient,
                    ))
                });
                match info {
                    Some((id, scale, pcol, scol, amb)) => {
                        (Some((id, scale)), true, -1, false, pcol, scol, amb)
                    }
                    None => (None, true, -1, false, None, None, None),
                }
            }
            _ => (None, false, -1, false, None, None, None),
        };

        let Some((skmd_id, obj_scale)) = skmd_opt else {
            continue;
        };

        let skmd_idx = *skmd_indices
            .entry((skmd_id, primary_color, secondary_color))
            .or_insert_with(|| {
                let state = if is_unit { "idle" } else { "" };
                let gpu = load_skmd_gpu(
                    &map.archive,
                    skmd_id,
                    state,
                    primary_color,
                    secondary_color,
                    device,
                    queue,
                    renderer,
                )?;
                let idx = cache.len();
                cache.push(gpu);
                Some(idx)
            });
        let Some(skmd_idx) = skmd_idx else {
            continue;
        };

        let half_w = f32::from(map.mesh.mesh.cell_width) * 0.5;
        let half_d = f32::from(map.mesh.mesh.cell_height) * 0.5;
        let col = marker.x as f32 / 512.0;
        let row = marker.y as f32 / 512.0;
        let x = half_w - col;
        let z = row - half_d;
        // Myth III markers store absolute world Z rather than an offset above terrain height.
        let y = marker.z as f32 / 512.0;
        let (pitch, roll) = if is_unit {
            (0, 0)
        } else {
            let pitch = if random_facing { 0 } else { marker.pitch };
            let roll = i16::from_be_bytes([marker.type_data[0x14], marker.type_data[0x15]]);
            (pitch, roll)
        };
        let matrix = m3_model_matrix_angles([x, y, z], marker.yaw as u16, pitch, roll, obj_scale);

        let cached = &cache[skmd_idx];
        let placed_anim = if is_unit {
            Some(cached.default_anim)
        } else if seq_idx >= 0 {
            cached
                .skan
                .as_ref()
                .and_then(|sk| sk.states.get(seq_idx as usize))
                .and_then(|st| st.anims.first())
                .map(|a| usize::from(a.anim_index))
                .or(Some(cached.default_anim))
        } else {
            None
        };
        let animated = placed_anim.is_some() && cached.default_frame_count > 1;
        let frame_offset = if animated {
            (marker_idx.wrapping_mul(17).wrapping_add(3)) % cached.default_frame_count
        } else {
            0
        };

        for (att_i, att) in cached.attachments.iter().enumerate() {
            let att_world = transform_point(&matrix, att.local_pos);
            let phase = (marker_idx as f32) * 1.73 + (att_i as f32) * 0.61;
            match att.tag {
                BoneEffectTag::Loli(loli_id) => {
                    if let Some(loli_raw) = tag_data(&map.archive, b"loli", loli_id)
                        && let Ok(loli) = LoliTag::from_bytes(&loli_raw)
                    {
                        let lp = M3LocalLightParams::from_loli(&loli);
                        lights.push(M3LocalLight {
                            base: PointLight {
                                pos: [att_world[0], att_world[1], att_world[2], lp.radius_cells],
                                color: [lp.color[0], lp.color[1], lp.color[2], lp.intensity],
                            },
                            flickers: loli_flickers(&loli),
                            phase,
                        });
                    }
                }
                BoneEffectTag::Lpgr(lpgr_tag) => {
                    let chain = lpgr_cache
                        .entry(lpgr_tag)
                        .or_insert_with(|| walk_lpgr_chain(&map.archive, lpgr_tag));
                    for &spri_id in &chain.sprites {
                        raw_emitters.push((att_world, spri_id, phase, primary_color));
                    }
                    for light in &chain.lights {
                        let loli_id = light.loli_tag;
                        if let Some(loli_raw) = tag_data(&map.archive, b"loli", loli_id)
                            && let Ok(loli) = LoliTag::from_bytes(&loli_raw)
                        {
                            let lp = M3LocalLightParams::from_loli(&loli);
                            lights.push(M3LocalLight {
                                base: PointLight {
                                    pos: [
                                        att_world[0],
                                        att_world[1] + light.z_offset + 0.35,
                                        att_world[2],
                                        lp.radius_cells,
                                    ],
                                    color: [
                                        lp.color[0],
                                        lp.color[1],
                                        lp.color[2],
                                        lp.intensity * 1.65,
                                    ],
                                },
                                flickers: loli_flickers(&loli),
                                phase,
                            });
                        }
                    }
                }
            }
        }
        if let Some(lpgr_tag) = ambient_lpgr {
            let phase = (marker_idx as f32) * 1.73 + 0.37;
            let chain = lpgr_cache
                .entry(lpgr_tag)
                .or_insert_with(|| walk_lpgr_chain(&map.archive, lpgr_tag));
            for &desc in &chain.sprites {
                raw_emitters.push(([x, y, z], desc, phase, primary_color));
            }
        }

        if include_marker_units && !cached.parts.is_empty() {
            let part_idx = cached.pick_part_index(seq_idx, marker_idx);
            placed.push(PlacedModel {
                skmd_idx,
                part_idx,
                world_pos: [x, y, z],
                model_matrix: matrix,
                anim_index: placed_anim,
                frame_offset,
                animated,
                primary_color,
                secondary_color,
            });
        }
        if is_unit {
            unit_count += 1;
        } else {
            scen_count += 1;
        }
    }

    (
        cache,
        skmd_indices,
        placed,
        lights,
        raw_emitters,
        scen_count,
        unit_count,
    )
}

pub(super) const M3_HEADLESS_DEFAULT_SEED: u32 = 0x1234_5678;

pub(super) fn live_solo_seed() -> u32 {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    let mixed = (nanos ^ (nanos >> 32) ^ (nanos >> 64)) as u32;
    mixed | 1
}

pub(super) fn resolve_solo_seed(args: &Args, deterministic: bool) -> u32 {
    if let Some(seed) = args.seed {
        return seed;
    }
    if deterministic {
        M3_HEADLESS_DEFAULT_SEED
    } else {
        live_solo_seed()
    }
}

pub(super) fn init_m3_sim(
    map: &M3Map,
    args: &Args,
    deterministic_solo: bool,
) -> (Option<M3Sim>, bool) {
    init_m3_sim_with_veterans(map, args, deterministic_solo, &[])
}

pub(super) fn init_m3_sim_with_veterans(
    map: &M3Map,
    args: &Args,
    deterministic_solo: bool,
    veterans: &[M3MonsterInitializer],
) -> (Option<M3Sim>, bool) {
    if let Some(film) = map.film.clone() {
        match M3Sim::from_recording(&map.archive, film) {
            Ok(sim) => return (Some(sim), true),
            Err(stop) => warn!("Myth III replay sim init failed: {}", stop.reason),
        }
    }
    let difficulty = args.difficulty.clamp(0, 4) as u8;
    let seed = resolve_solo_seed(args, deterministic_solo);
    match M3Sim::new_solo_with_veterans(
        &map.archive,
        map.mesh.mesh.mesh_id,
        difficulty,
        seed,
        veterans,
    ) {
        Ok(sim) => (Some(sim), false),
        Err(err) => {
            warn!("Myth III solo sim init failed: {err}");
            (None, false)
        }
    }
}

#[cfg(test)]
mod tests {
    use clap::Parser;
    use mandrake_view::m3::build_m3_terrain_lightmap_rgba;

    use super::super::map::*;

    #[test]
    fn terrain_lightmap_includes_glli_shadow_floor() {
        let mut raw_mesh = vec![0u8; mandrake_tag::m3::M3MeshTag::HEADER_SIZE + 32 * 32 * 32];
        raw_mesh[0x08..0x0a].copy_from_slice(&1u16.to_be_bytes());
        raw_mesh[0x0a..0x0c].copy_from_slice(&1u16.to_be_bytes());
        raw_mesh[0x18..0x1c]
            .copy_from_slice(&(mandrake_tag::m3::M3MeshTag::HEADER_SIZE as u32).to_be_bytes());
        raw_mesh[0x1c..0x20].copy_from_slice(&((32 * 32 * 32) as u32).to_be_bytes());
        let mesh = mandrake_tag::m3::M3MeshTag::from_bytes(&raw_mesh)
            .expect("valid mesh")
            .mesh;
        let light = M3GlobalLight {
            shadow_color: [0.1, 0.2, 0.05],
            ambient_color: [0.2, 0.3, 0.15],
            sun_color: [0.0; 3],
            fill_color: [0.0; 3],
            sun_dir: [0.0, 1.0, 0.0],
            fill_dir: [0.0, -1.0, 0.0],
        };
        let (w, h, rgba) = build_m3_terrain_lightmap_rgba(&mesh, &light);
        assert_eq!((w, h), (32, 32));
        assert_eq!(&rgba[0..4], &[77, 128, 51, 255]);
    }

    #[test]
    fn solo_seed_is_time_based_for_live_and_deterministic_for_headless() {
        let default_args = Args::parse_from(["mandrake", "--game", "myth3"]);
        assert_eq!(
            resolve_solo_seed(&default_args, true),
            M3_HEADLESS_DEFAULT_SEED
        );
        let live_seed = resolve_solo_seed(&default_args, false);
        assert_ne!(live_seed, 0);
        assert_eq!(live_seed & 1, 1);

        let explicit_args =
            Args::parse_from(["mandrake", "--game", "myth3", "--seed", "987654321"]);
        assert_eq!(resolve_solo_seed(&explicit_args, true), 987_654_321);
        assert_eq!(resolve_solo_seed(&explicit_args, false), 987_654_321);
    }

    #[test]
    fn start_camera_clamps_oob_observer_marker_and_respects_cli_override() {
        let mut raw_mesh = vec![0u8; mandrake_tag::m3::M3MeshTag::HEADER_SIZE + 32 * 32 * 32];
        raw_mesh[0x08..0x0a].copy_from_slice(&1u16.to_be_bytes());
        raw_mesh[0x0a..0x0c].copy_from_slice(&1u16.to_be_bytes());
        raw_mesh[0x18..0x1c]
            .copy_from_slice(&(mandrake_tag::m3::M3MeshTag::HEADER_SIZE as u32).to_be_bytes());
        raw_mesh[0x1c..0x20].copy_from_slice(&((32 * 32 * 32) as u32).to_be_bytes());
        raw_mesh[0x74..0x76].copy_from_slice(&100i16.to_be_bytes());
        raw_mesh[0x76..0x78].copy_from_slice(&20i16.to_be_bytes());
        raw_mesh[0x78..0x7a].copy_from_slice(&20i16.to_be_bytes());
        raw_mesh[0x7a..0x7c].copy_from_slice(&20i16.to_be_bytes());

        let mut m3_mesh = mandrake_tag::m3::M3MeshTag::from_bytes(&raw_mesh).expect("valid mesh");
        m3_mesh.mesh.cell_width = 256;
        m3_mesh.mesh.cell_height = 256;
        m3_mesh
            .mesh
            .palettes
            .push(mandrake_tag::MarkerPaletteEntry {
                marker_type: mandrake_tag::MarkerPaletteEntry::TYPE_OBSERVER,
                flags: 0,
                tag_id: FourCC::new(*b"obsv"),
                user_data: [0u8; 24],
            });
        m3_mesh.mesh.markers.push(mandrake_tag::MarkerEntry {
            flags: 0,
            marker_type: mandrake_tag::MarkerPaletteEntry::TYPE_OBSERVER,
            palette_index: 0,
            marker_id: 0,
            difficulty_flags: 0,
            x: (117.7 * 512.0) as i32,
            y: (49.2 * 512.0) as i32,
            z: 0,
            yaw: 0,
            pitch: 0,
            roll: 0,
            type_data: [0u8; 32],
        });

        let limits = observer_limits(&m3_mesh);
        let teams = crate::start_camera::StartTeams {
            mode: 2,
            local_team: 0,
            players: Vec::new(),
        };
        let default_args = Args::parse_from(["mandrake", "--game", "myth3"]);

        let unclamped =
            crate::start_camera::initial_camera_with(&m3_mesh.mesh, &default_args, &teams, 1.0);
        let unclamped_row = unclamped.eye_position()[2] + limits.half_height;
        assert!(
            (unclamped_row - 49.2).abs() < 0.05,
            "initial_camera_with without limits must stay unclamped, got {unclamped_row:.3}"
        );

        let clamped = crate::start_camera::initial_camera_with_limits(
            &m3_mesh.mesh,
            &default_args,
            &teams,
            1.0,
            Some(&limits),
        );
        let facing = (clamped.yaw - std::f32::consts::FRAC_PI_2).rem_euclid(std::f32::consts::TAU);
        let [low_y, low_x, _high_y, high_x] = limits.edges(facing);
        let clamped_col = limits.half_width - clamped.eye_position()[0];
        let clamped_row = clamped.eye_position()[2] + limits.half_height;
        assert!(
            clamped_col >= low_x - 1e-3 && clamped_col <= high_x + 1e-3,
            "clamped_col={clamped_col:.3} outside [{low_x:.3}, {high_x:.3}]"
        );
        assert!(
            (clamped_row - low_y).abs() < 1e-3,
            "clamped_row={clamped_row:.3} expected low_y={low_y:.3}"
        );

        let override_args = Args::parse_from([
            "mandrake",
            "--game",
            "myth3",
            "--observer",
            "117.7,49.2,0.0,0.0",
        ]);
        let overridden = crate::start_camera::initial_camera_with_limits(
            &m3_mesh.mesh,
            &override_args,
            &teams,
            1.0,
            Some(&limits),
        );
        let override_row = overridden.eye_position()[2] + limits.half_height;
        assert!(
            (override_row - 49.2).abs() < 0.05,
            "explicit --observer override must not be clamped, got {override_row:.3}"
        );
    }

    #[test]
    fn loli_flickers_checks_oscillation_weights_and_frequencies() {
        let mut steady = LoliTag {
            flags: 10,
            words: [0; 22],
            extension: None,
        };
        assert!(!loli_flickers(&steady));

        steady.words[12] = 3641;
        assert!(!loli_flickers(&steady));

        let mut flickering = steady;
        flickering.words[15] = 16;
        assert!(loli_flickers(&flickering));
    }
}
