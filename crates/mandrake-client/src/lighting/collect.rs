use crate::scenery_billboards::ObjectShadow;
use crate::sprite_manager::ClientSpriteManager;
use mandrake_render::PointLight;
use mandrake_sim::Simulation;
use mandrake_tag::MeshTag;
use mandrake_tag::tfl::Game;
use mandrake_view::landscape::OverlayMode;
use mandrake_view::model_surfaces::WorldFrame;

use super::config::{LightScaleMode, MAX_ACTIVE_LIGHTS};
use super::projectiles::{
    self, LightningLightSpec, ProjectileLightResolution, ProjectileLightingConfig,
};

pub(crate) const FIRE_LIGHT_RADIUS: f32 = 12.5;
pub(crate) const FLAMING_PROJECTILE_FLAG: u32 = 0x1_0000;
pub(super) const AIRBORNE_FIRE_INTENSITY_MULT: f32 = 2.2;
const LIGHTNING_SPARK_LIGHT_RADIUS: f32 = 4.0;
const LIGHTNING_SPARK_LIGHT_INTENSITY_MULT: f32 = 0.30;
const LIGHTNING_SPARK_DEDUP_RADIUS_SQ: f32 = 3.0 * 3.0;

pub(crate) fn extract_torch_lights_into(
    shadows: &[ObjectShadow],
    sim: &Simulation,
    frame: WorldFrame,
    out: &mut Vec<PointLight>,
) {
    extract_torch_lights_with(shadows, frame, |x, y| sim.mesh_height_at(x, y), out);
}

pub(super) fn extract_torch_lights_with(
    shadows: &[ObjectShadow],
    frame: WorldFrame,
    height_at: impl Fn(i32, i32) -> i32,
    out: &mut Vec<PointLight>,
) {
    for shadow in shadows {
        if shadow.overlay().mode == OverlayMode::Lighten {
            let (ox, oy) = shadow.origin();
            let world_z = height_at(ox, oy) + 512;
            out.push(torch_light(frame, [ox, oy, world_z]));
        }
    }
}

pub(crate) fn extract_static_torch_lights(
    static_shadows: &[ObjectShadow],
    sim: &Simulation,
    mesh_tag: &MeshTag,
) -> Vec<PointLight> {
    let mut lights: Vec<PointLight> = Vec::new();
    let frame = WorldFrame::new(mesh_tag.cell_width, mesh_tag.cell_height);
    extract_torch_lights_into(static_shadows, sim, frame, &mut lights);
    lights
}

pub(crate) fn fire_light_at(world_pos: [f32; 3], light_intensity: f32) -> PointLight {
    PointLight {
        pos: [world_pos[0], world_pos[1], world_pos[2], FIRE_LIGHT_RADIUS],
        color: [1.0, 0.55, 0.15, light_intensity],
    }
}

pub(crate) fn fire_light(frame: WorldFrame, engine: [i32; 3], light_intensity: f32) -> PointLight {
    let world_pos = frame.from_engine(engine.map(|c| c as f32));
    fire_light_at(world_pos, light_intensity)
}

#[derive(Default)]
struct LightingHotPathScratch {
    proj_objects: crate::fast_hash::FxHashMap<i32, (bool, [f32; 3])>,
    scene_lights: Vec<PointLight>,
}

thread_local! {
    static LIGHTING_SCRATCH: std::cell::RefCell<LightingHotPathScratch> =
        std::cell::RefCell::new(LightingHotPathScratch::default());
}

pub(crate) fn collect_configured_projectile_lights(
    sim: &Simulation,
    objects: &[crate::object_sprites::DrawnObject],
    frame: WorldFrame,
    scale: LightScaleMode,
    time_seconds: f32,
    config: &ProjectileLightingConfig,
) -> Vec<PointLight> {
    if sim.combat.flight.flights.is_empty() {
        return Vec::new();
    }
    let in_flight = sim.projectiles_in_flight();
    configured_projectile_lights_from(
        &in_flight,
        |def| {
            sim.combat
                .definitions
                .projectiles
                .get(&def)
                .or_else(|| sim.engine.catalog.projectiles.get(&def))
                .is_some_and(|d| d.flags & FLAMING_PROJECTILE_FLAG != 0)
        },
        objects,
        frame,
        scale,
        time_seconds,
        config,
    )
}

pub(crate) fn configured_projectile_lights_from(
    projectiles: &[mandrake_sim::ProjectileView],
    is_flaming: impl Fn(mandrake_common::FourCC) -> bool,
    objects: &[crate::object_sprites::DrawnObject],
    frame: WorldFrame,
    scale: LightScaleMode,
    time_seconds: f32,
    config: &ProjectileLightingConfig,
) -> Vec<PointLight> {
    let mut lights: Vec<PointLight> = Vec::new();
    if projectiles.is_empty() {
        return lights;
    }
    let mut proj_objects = LIGHTING_SCRATCH.with(|cell| {
        cell.try_borrow_mut()
            .map(|mut s| std::mem::take(&mut s.proj_objects))
            .unwrap_or_default()
    });
    proj_objects.clear();
    let mut proj_objects_populated = false;

    for p in projectiles {
        if p.hidden {
            continue;
        }
        let emitted_spec = match config.resolve_projectile(Game::Myth2, p.definition) {
            ProjectileLightResolution::Disabled | ProjectileLightResolution::Configured(None) => {
                None
            }
            ProjectileLightResolution::Configured(Some(spec)) => {
                let base_intensity = scale.projectile_intensity(&spec);
                (base_intensity != 0.0).then_some((Some(spec), base_intensity))
            }
            ProjectileLightResolution::Heuristic => match scale {
                LightScaleMode::Night(_) if is_flaming(p.definition) => {
                    let intensity = scale.heuristic_intensity(AIRBORNE_FIRE_INTENSITY_MULT);
                    Some((None, intensity))
                }
                LightScaleMode::Night(_)
                | LightScaleMode::Daytime
                | LightScaleMode::Blended { .. } => None,
            },
        };
        let Some((spec_opt, base_intensity)) = emitted_spec else {
            continue;
        };
        if !proj_objects_populated {
            proj_objects_populated = true;
            for o in objects {
                if o.kind == crate::object_sprites::ObjectKind::Projectile {
                    proj_objects
                        .entry(o.object)
                        .or_insert((o.hidden, o.position));
                }
            }
        }
        let pos = match proj_objects.get(&p.object) {
            Some(&(true, _)) => continue,
            Some(&(false, pos)) => pos,
            None => frame.from_engine(p.world.map(|c| c as f32)),
        };
        let light = match spec_opt {
            Some(spec) => {
                let flick = if spec.flicker > 0.0 {
                    let phase = crate::fire_fx::hash_f32(p.id) * core::f32::consts::TAU;
                    crate::fire_fx::flicker_factor(time_seconds, phase, spec.flicker).max(0.25)
                } else {
                    1.0
                };
                PointLight {
                    pos: [pos[0], pos[1], pos[2], scale.radius(spec.radius)],
                    color: [
                        spec.color[0],
                        spec.color[1],
                        spec.color[2],
                        base_intensity * flick,
                    ],
                }
            }
            None => fire_light_at(pos, base_intensity),
        };
        if let Some(existing) = lights.iter_mut().find(|other| {
            let dx = other.pos[0] - light.pos[0];
            let dy = other.pos[1] - light.pos[1];
            let dz = other.pos[2] - light.pos[2];
            dx * dx + dy * dy + dz * dz <= 3.0 * 3.0 && other.color[3] * light.color[3] > 0.0
        }) {
            if light.color[3].abs() > existing.color[3].abs() {
                *existing = light;
            }
        } else {
            lights.push(light);
        }
    }
    proj_objects.clear();
    LIGHTING_SCRATCH.with(|cell| {
        if let Ok(mut s) = cell.try_borrow_mut()
            && proj_objects.capacity() > s.proj_objects.capacity()
        {
            s.proj_objects = proj_objects;
        }
    });
    lights
}

#[cfg(test)]
pub(super) fn flaming_projectile_lights_from(
    projectiles: &[mandrake_sim::ProjectileView],
    is_flaming: impl Fn(mandrake_common::FourCC) -> bool,
    objects: &[crate::object_sprites::DrawnObject],
    frame: WorldFrame,
    light_intensity: f32,
) -> Vec<PointLight> {
    configured_projectile_lights_from(
        projectiles,
        is_flaming,
        objects,
        frame,
        LightScaleMode::Night(light_intensity),
        0.0,
        &ProjectileLightingConfig::defaults(),
    )
}

struct LightningBoltGeometry {
    origin: [i32; 3],
    mid1: [i32; 3],
    mid2: [i32; 3],
    end: [i32; 3],
    tip: [i32; 3],
    state: i16,
    state_ticks: i32,
    fade_ticks: i32,
    seed: u32,
}

fn emit_lightning_bolt_lights(
    bolt: LightningBoltGeometry,
    spec: LightningLightSpec,
    frame: WorldFrame,
    scale: LightScaleMode,
    time_seconds: f32,
    out: &mut Vec<PointLight>,
) {
    let fade = if bolt.state == 2 {
        let denom = bolt.fade_ticks.max(1) as f32 + 1.0;
        (1.0 - (bolt.state_ticks.max(0) as f32) / denom).clamp(0.10, 1.0)
    } else {
        1.0
    };
    let flick = if spec.flicker > 0.0 {
        let phase = crate::fire_fx::hash_f32(bolt.seed) * core::f32::consts::TAU;
        crate::fire_fx::flicker_factor(time_seconds, phase, spec.flicker).max(0.25)
    } else {
        1.0
    };
    let intensity = scale.lightning_intensity(&spec) * fade * flick;
    if intensity == 0.0 {
        return;
    }
    let tip = frame.from_engine(bolt.tip.map(|c| c as f32));
    out.push(PointLight {
        pos: [tip[0], tip[1], tip[2], scale.radius(spec.radius)],
        color: [spec.color[0], spec.color[1], spec.color[2], intensity],
    });
    let mid_engine = if bolt.state == 0 {
        std::array::from_fn(|i| ((i64::from(bolt.origin[i]) + i64::from(bolt.tip[i])) / 2) as f32)
    } else {
        std::array::from_fn(|i| {
            ((i64::from(bolt.origin[i])
                + i64::from(bolt.mid1[i])
                + i64::from(bolt.mid2[i])
                + i64::from(bolt.end[i]))
                / 4) as f32
        })
    };
    let mid = frame.from_engine(mid_engine);
    let dx = tip[0] - mid[0];
    let dy = tip[1] - mid[1];
    let dz = tip[2] - mid[2];
    if dx * dx + dy * dy + dz * dz >= 1.5 * 1.5 {
        out.push(PointLight {
            pos: [mid[0], mid[1], mid[2], scale.radius(spec.radius * 0.90)],
            color: [
                spec.color[0],
                spec.color[1],
                spec.color[2],
                intensity * 0.85,
            ],
        });
    }
}

pub(crate) fn collect_lightning_lights(
    sim: &Simulation,
    frame: WorldFrame,
    scale: LightScaleMode,
    time_seconds: f32,
    config: &ProjectileLightingConfig,
) -> Vec<PointLight> {
    lightning_lights_from(
        &sim.engine.lightning.records,
        |tag| {
            sim.engine
                .catalog
                .lightnings
                .get(&tag)
                .map_or(8, |d| d.state_2_ticks)
        },
        frame,
        scale,
        time_seconds,
        config,
    )
}

pub(crate) fn lightning_lights_from(
    records: &[mandrake_sim::lightning::LightningRecord],
    fade_ticks_for: impl Fn(mandrake_common::FourCC) -> i32,
    frame: WorldFrame,
    scale: LightScaleMode,
    time_seconds: f32,
    config: &ProjectileLightingConfig,
) -> Vec<PointLight> {
    let mut lights: Vec<PointLight> = Vec::new();
    for r in records {
        if r.segments <= 0 {
            continue;
        }
        let Some(spec) = config.resolve_lightning(Game::Myth2, r.system) else {
            continue;
        };
        let tip = if r.state == 0 { r.head } else { r.end };
        let seed = ((r.index as u32) << 16) ^ (r.identifier as u32 & 0xffff);
        emit_lightning_bolt_lights(
            LightningBoltGeometry {
                origin: r.origin,
                mid1: r.mid1,
                mid2: r.mid2,
                end: r.end,
                tip,
                state: r.state,
                state_ticks: r.state_ticks,
                fade_ticks: fade_ticks_for(r.system),
                seed,
            },
            spec,
            frame,
            scale,
            time_seconds,
            &mut lights,
        );
    }
    lights
}

pub(crate) fn tfl_lightning_lights_from<'a>(
    bolts: impl IntoIterator<Item = &'a mandrake_tfl_sim::lightning::TflLightning>,
    fade_ticks_for: impl Fn(mandrake_common::FourCC) -> i32,
    frame: WorldFrame,
    scale: LightScaleMode,
    time_seconds: f32,
    config: &ProjectileLightingConfig,
) -> Vec<PointLight> {
    let mut lights: Vec<PointLight> = Vec::new();
    for b in bolts {
        if b.identifier == 0 || b.length <= 0 {
            continue;
        }
        let Some(spec) = config.resolve_lightning(Game::Tfl, b.definition) else {
            continue;
        };
        let tip = if b.state == 0 { b.tip } else { b.end };
        let seed = (b.identifier as u32) ^ u32::from_be_bytes(b.definition.0);
        emit_lightning_bolt_lights(
            LightningBoltGeometry {
                origin: b.start,
                mid1: b.control[0],
                mid2: b.control[1],
                end: b.end,
                tip,
                state: b.state,
                state_ticks: b.state_ticks,
                fade_ticks: fade_ticks_for(b.definition),
                seed,
            },
            spec,
            frame,
            scale,
            time_seconds,
            &mut lights,
        );
    }
    lights
}

fn torch_light(frame: WorldFrame, engine: [i32; 3]) -> PointLight {
    let world_pos = frame.from_engine(engine.map(|c| c as f32));
    PointLight {
        pos: [world_pos[0], world_pos[1], world_pos[2], 10.5],
        color: [1.0, 0.65, 0.2, 1.35],
    }
}

pub(crate) fn collect_scene_lights(
    projectile_surfaces: &[crate::projectile_local::LocalSurface],
    sprite_mgr: &ClientSpriteManager,
    mesh_tag: &MeshTag,
    focus: [f32; 3],
    static_lights: &[PointLight],
    light_intensity: f32,
    projectile_config: Option<&ProjectileLightingConfig>,
) -> Vec<PointLight> {
    scene_lights_with_config(
        projectile_surfaces,
        &sprite_mgr.local_projectile_sprites,
        WorldFrame::new(mesh_tag.cell_width, mesh_tag.cell_height),
        focus,
        static_lights,
        light_intensity,
        Game::Myth2,
        projectile_config,
    )
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn scene_lights_with_config(
    projectile_surfaces: &[crate::projectile_local::LocalSurface],
    sprites: &crate::projectile_local::LocalSprites,
    frame: WorldFrame,
    focus: [f32; 3],
    static_lights: &[PointLight],
    light_intensity: f32,
    game: Game,
    projectile_config: Option<&ProjectileLightingConfig>,
) -> Vec<PointLight> {
    if projectile_surfaces.is_empty() && static_lights.is_empty() {
        return Vec::new();
    }
    let mut lights = LIGHTING_SCRATCH.with(|cell| {
        cell.try_borrow_mut()
            .map(|mut s| std::mem::take(&mut s.scene_lights))
            .unwrap_or_default()
    });
    lights.clear();

    for s in projectile_surfaces {
        if s.reflection.is_some() || s.media_surface {
            continue;
        }
        if projectile_config.is_some_and(|c| c.is_projectile_disabled(game, s.collection_reference))
        {
            continue;
        }
        let has_light_overlay = usize::try_from(s.frame)
            .ok()
            .is_some_and(|f| sprites.is_lighten_overlay(&(s.collection_reference, s.sequence), f));

        let kind = crate::fire_fx::classify_local_surface(
            s.collection_reference,
            s.sequence,
            has_light_overlay,
        );
        if kind == crate::fire_fx::FireKind::Smoke {
            continue;
        }
        if kind == crate::fire_fx::FireKind::LightningGlow {
            if has_light_overlay {
                let world_pos = frame.from_engine(s.world.map(|c| c as f32));
                let already_covered = lights.iter().any(|other| {
                    let dx = other.pos[0] - world_pos[0];
                    let dy = other.pos[1] - world_pos[1];
                    let dz = other.pos[2] - world_pos[2];
                    dx * dx + dy * dy + dz * dz <= LIGHTNING_SPARK_DEDUP_RADIUS_SQ
                });
                if !already_covered {
                    let color = projectiles::DEFAULT_LIGHTNING_COLOR;
                    lights.push(PointLight {
                        pos: [
                            world_pos[0],
                            world_pos[1],
                            world_pos[2],
                            LIGHTNING_SPARK_LIGHT_RADIUS,
                        ],
                        color: [
                            color[0],
                            color[1],
                            color[2],
                            light_intensity * LIGHTNING_SPARK_LIGHT_INTENSITY_MULT,
                        ],
                    });
                }
            }
            continue;
        }

        let fourcc_bytes = s.collection_reference.0;
        let is_fire_tag = fourcc_bytes.starts_with(b"dw")
            || fourcc_bytes.starts_with(b"fire")
            || fourcc_bytes.starts_with(b"fb")
            || fourcc_bytes.starts_with(b"ex");

        if has_light_overlay || is_fire_tag {
            lights.push(fire_light(frame, s.world, light_intensity));
        }
    }

    lights.extend_from_slice(static_lights);

    if lights.len() > 1 {
        lights.sort_by(|a, b| {
            let da = (a.pos[0] - focus[0]).powi(2)
                + (a.pos[1] - focus[1]).powi(2)
                + (a.pos[2] - focus[2]).powi(2);
            let db = (b.pos[0] - focus[0]).powi(2)
                + (b.pos[1] - focus[1]).powi(2)
                + (b.pos[2] - focus[2]).powi(2);
            da.partial_cmp(&db).unwrap_or(std::cmp::Ordering::Equal)
        });
    }

    let out = lights[..lights.len().min(MAX_ACTIVE_LIGHTS)].to_vec();
    lights.clear();
    LIGHTING_SCRATCH.with(|cell| {
        if let Ok(mut s) = cell.try_borrow_mut()
            && lights.capacity() > s.scene_lights.capacity()
        {
            s.scene_lights = lights;
        }
    });
    out
}
