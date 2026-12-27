use mandrake_math::Fixed16;
use mandrake_sim::{CombatEvent, Simulation, UnitEntity};
use mandrake_tag::MonsterSequenceSlot;

use std::sync::Arc;

use super::{
    MinimapStart, MinimapView, UnitObject, UnitPose, ViewGame, ViewMonster, ViewScenery, ViewUnit,
    WorldView,
};
use crate::corpse::LandscapeEdit;
use crate::fast_hash::FxHashMap;
use crate::interface_state;
use crate::map_load::LOCAL_PLAYER_TEAM;
use crate::media;
use crate::minimap;
use crate::object_history;
use crate::object_sprites::{DrawnObject, MonsterDraw, ObjectKind};
use crate::projfx_log::ProjfxLog;
use crate::scenery::SceneryObject;
use crate::sprite_manager::ClientSpriteManager;
use crate::unit_anim;
use crate::unit_billboards;

#[derive(Clone, PartialEq, Eq)]
struct DrawnWorldCacheKey {
    sim_ptr: usize,
    tick: u32,
    rng_state: u32,
    engine_stopped: bool,
    trace_present: bool,
    units_len: usize,
    monsters_len: usize,
    flags_len: usize,
    dormant_len: usize,
    flights_len: usize,
    projectiles_len: usize,
    fade_records_len: usize,
    object_history_len: usize,
    local_player: i16,
    local_team_eliminated: bool,
    mode: i16,
    game_type: i16,
    game_options: u32,
    alliances: mandrake_view::selection::state::Alliances,
    animator_ptr: usize,
    animator_gen: u64,
}

impl DrawnWorldCacheKey {
    fn of(
        sim: &Simulation,
        animator: &unit_anim::UnitAnimator,
        sprite_mgr: &ClientSpriteManager,
    ) -> Self {
        let w = &sim.engine;
        Self {
            sim_ptr: sim as *const Simulation as usize,
            tick: sim.current_tick,
            rng_state: sim.rng.state,
            engine_stopped: sim.engine_stop.is_some(),
            trace_present: sprite_mgr.projfx_log.is_some(),
            units_len: sim.units.len(),
            monsters_len: w.monsters.len(),
            flags_len: w.flag_data.records.len(),
            dormant_len: sim.combat.flight.dormant.len(),
            flights_len: sim.combat.flight.flights.len(),
            projectiles_len: w.projectiles.len(),
            fade_records_len: w.fade_records.len(),
            object_history_len: w.object_history.len(),
            local_player: w.local_player,
            local_team_eliminated: local_team_eliminated(w),
            mode: w.mode,
            game_type: w.game_type,
            game_options: w.game_options,
            alliances: interface_state::game_alliances(w),
            animator_ptr: animator as *const unit_anim::UnitAnimator as usize,
            animator_gen: animator.generation(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct MovingProjectileShape {
    collection: mandrake_common::FourCC,
    sequence: u8,
    frame: i32,
    view: u8,
    flags: u32,
    hidden: bool,
    mirror_x: bool,
    mirror_y: bool,
    permutation: i16,
    shading_slot: u8,
    core: Option<mandrake_common::FourCC>,
    colour_row: Option<(mandrake_common::FourCC, i16)>,
    transfer: (u8, u8, u8),
}

impl MovingProjectileShape {
    fn from_projectile_view(v: &mandrake_sim::ProjectileView) -> Self {
        Self {
            collection: v.collection,
            sequence: v.sequence,
            frame: i32::from(v.frame),
            view: v.view,
            flags: v.flags,
            hidden: v.hidden,
            mirror_x: v.mirror_x,
            mirror_y: v.mirror_y,
            permutation: v.permutation,
            shading_slot: v.shading_slot,
            core: v.core,
            colour_row: v.colour_row,
            transfer: v.transfer,
        }
    }

    fn apply_to(&self, obj: &mut DrawnObject) {
        obj.collection = self.collection;
        obj.sequence = self.sequence;
        obj.frame = self.frame;
        obj.view = self.view;
        obj.flags = self.flags;
        obj.hidden = self.hidden;
        obj.mirror_x = self.mirror_x;
        obj.mirror_y = self.mirror_y;
        obj.permutation = self.permutation;
        obj.shading_slot = self.shading_slot;
        obj.core = self.core;
        obj.colour_row = self.colour_row;
        obj.transfer = self.transfer;
    }
}

struct MovingProjectileEntry {
    index: usize,
    history_motion: object_history::ObjectMotion,
    live_motion: object_history::ObjectMotion,
    history_shape: MovingProjectileShape,
    live_shape: MovingProjectileShape,
    motion_differs: bool,
    shape_differs: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct ResolvedMonsterShape {
    sequence: u8,
    frame: i32,
    view: u8,
    shading_slot: u8,
    hist_bounds: mandrake_view::selection::ObjectBounds,
    live_bounds: mandrake_view::selection::ObjectBounds,
    bounds_differ: bool,
}

fn resolve_monster_shape(
    shape: Option<unit_anim::DrawnShape>,
    unit: &ViewUnit,
    visual: &unit_anim::UnitSpriteVisual,
    scale: u16,
    bounds_hist_seq: Option<usize>,
    bounds_live_seq: Option<usize>,
) -> Option<ResolvedMonsterShape> {
    let index = shape
        .map(|s| s.sequence)
        .filter(|i| visual.sequences.contains_key(i))
        .or_else(|| {
            visual
                .slot_index(unit.state_slot)
                .filter(|i| visual.sequences.contains_key(i))
        })?;
    let seq_u8 = u8::try_from(index).ok().filter(|&s| s != 0xff)?;
    let sequence = visual.sequences.get(&index)?;
    let of = |seq_idx: Option<usize>| {
        let s = seq_idx
            .and_then(|i| visual.sequences.get(&i))
            .unwrap_or(sequence);
        mandrake_view::selection::ObjectBounds::from_sequence(s.object_bounds, scale as i16)
    };
    let live_bounds = of(bounds_live_seq);
    let hist_bounds = if bounds_hist_seq == bounds_live_seq {
        live_bounds
    } else {
        of(bounds_hist_seq)
    };
    Some(ResolvedMonsterShape {
        sequence: seq_u8,
        frame: shape.map_or(0, |s| s.frame as i32),
        view: shape.map_or(0, |s| s.view),
        shading_slot: shape.map_or(0, |s| s.shading_slot),
        hist_bounds,
        live_bounds,
        bounds_differ: hist_bounds != live_bounds,
    })
}

struct DynamicMonsterEntry {
    monster_index: usize,
    live_motion: Option<object_history::ObjectMotion>,
    history_motion: Option<object_history::ObjectMotion>,
    motion_differs: bool,
    stride: Option<object_history::Stride>,
    hist_shape: ResolvedMonsterShape,
    live_shape: ResolvedMonsterShape,
    shape_differs: bool,
    live_bob: i32,
    next_bob: i32,
}

impl DynamicMonsterEntry {
    fn apply(
        &self,
        monster: &mut DrawnObject,
        origin: [f32; 2],
        tick: u32,
        fraction: i32,
        history_shape: bool,
    ) {
        if (self.motion_differs || self.stride.is_some())
            && let Some(live) = self.live_motion
        {
            let mut m = match self.history_motion {
                Some(history) if self.motion_differs => {
                    object_history::ObjectMotion::interpolated(&history, &live, fraction)
                }
                _ => live,
            };
            if let Some(stride) = self.stride
                && let Some(world) = stride.at_tick(tick, fraction)
            {
                m.world = world;
            }
            monster.world = m.world;
            let one = mandrake_tag::MarkerEntry::WORLD_ONE;
            monster.position = [
                origin[0] - m.world[0] as f32 / one,
                m.world[2] as f32 / one,
                origin[1] + m.world[1] as f32 / one,
            ];
            monster.velocity = m.velocity;
            monster.facing = m.facing;
            if let Some(md) = monster.monster.as_mut() {
                md.still = m.velocity == [0; 3];
            }
        }
        if self.shape_differs {
            let s = if history_shape {
                &self.hist_shape
            } else {
                &self.live_shape
            };
            monster.sequence = s.sequence;
            monster.frame = s.frame;
            monster.view = s.view;
            monster.shading_slot = s.shading_slot;
            if let Some(md) = monster.monster.as_mut() {
                md.bounds = if s.bounds_differ {
                    crate::object_bounds::interpolated_bounds(
                        s.hist_bounds,
                        s.live_bounds,
                        fraction,
                    )
                } else {
                    s.live_bounds
                };
            }
        }
        if self.live_bob != self.next_bob
            && let Some(md) = monster.monster.as_mut()
        {
            md.bob_height = if fraction <= 0 || fraction > 0xffff {
                self.live_bob
            } else {
                i32::from(crate::object_history::interpolate_i16(
                    self.live_bob as i16,
                    self.next_bob as i16,
                    fraction,
                ))
            };
        }
    }
}

pub(crate) struct DrawnWorldCache {
    key: DrawnWorldCacheKey,
    world: Arc<WorldView>,
    base_objects_len: usize,
    moving_objects: Vec<MovingProjectileEntry>,
    fade_copies_history: Vec<DrawnObject>,
    fade_copies_live: Vec<DrawnObject>,
    dynamic_monsters: Vec<DynamicMonsterEntry>,
    conditional_monsters: bool,
    animator_origin: [f32; 2],
    animator_tick: u32,
    last_fraction: Option<i32>,
    last_fade_history: Option<bool>,
}

impl DrawnWorldCache {
    fn build(
        key: DrawnWorldCacheKey,
        sim: &Simulation,
        animator: &unit_anim::UnitAnimator,
        sprite_mgr: &ClientSpriteManager,
    ) -> Self {
        let trace = sprite_mgr.projfx_log.as_ref();
        let (mut objects, moving_objects, fade_copies_history, fade_copies_live, parasites) =
            match trace {
                Some(t) => {
                    let objs = t
                        .objects_at(sim.current_tick)
                        .iter()
                        .map(|v| {
                            let mut obj = DrawnObject::from(v);
                            if obj.core.is_none() {
                                obj.core =
                                    sprite_mgr.collection_cores.get(&obj.collection).copied();
                            }
                            obj
                        })
                        .collect();
                    (objs, Vec::new(), Vec::new(), Vec::new(), Vec::new())
                }
                None => {
                    let live_views = sim.projectile_views();
                    let drawn_views = sim.drawn_projectile_views();
                    let marker_views = object_history::marker_projectile_views(sim);
                    let fade_copies_history: Vec<DrawnObject> = sim
                        .drawn_fade_copy_views()
                        .iter()
                        .map(DrawnObject::from)
                        .collect();
                    let fade_copies_live: Vec<DrawnObject> = sim
                        .fade_copy_views()
                        .iter()
                        .map(DrawnObject::from)
                        .collect();
                    let extra_fade = fade_copies_history.len().max(fade_copies_live.len());
                    let mut base_objects =
                        Vec::with_capacity(live_views.len() + marker_views.len() + extra_fade);
                    let mut moving_objects = Vec::new();
                    for (index, (live_v, drawn_v)) in
                        live_views.iter().zip(drawn_views.iter()).enumerate()
                    {
                        let history_motion = object_history::ObjectMotion {
                            world: drawn_v.world,
                            velocity: drawn_v.velocity,
                            facing: drawn_v.facing,
                            elevation: drawn_v.elevation,
                            scale: drawn_v.scale as i16,
                        };
                        let live_motion = object_history::ObjectMotion {
                            world: live_v.world,
                            velocity: live_v.velocity,
                            facing: live_v.facing,
                            elevation: live_v.elevation,
                            scale: live_v.scale as i16,
                        };
                        let history_shape = MovingProjectileShape::from_projectile_view(drawn_v);
                        let live_shape = MovingProjectileShape::from_projectile_view(live_v);
                        let motion_differs = history_motion != live_motion;
                        let shape_differs = history_shape != live_shape;
                        if motion_differs || shape_differs {
                            moving_objects.push(MovingProjectileEntry {
                                index,
                                history_motion,
                                live_motion,
                                history_shape,
                                live_shape,
                                motion_differs,
                                shape_differs,
                            });
                        }
                        base_objects.push(DrawnObject::from(live_v));
                    }
                    base_objects.extend(marker_views.iter().map(DrawnObject::from));
                    let parasites = object_history::parasite_views(sim)
                        .iter()
                        .map(|p| (p.host, DrawnObject::from(&p.view)))
                        .collect();
                    (
                        base_objects,
                        moving_objects,
                        fade_copies_history,
                        fade_copies_live,
                        parasites,
                    )
                }
            };
        let base_objects_len = objects.len();
        objects.shrink_to(base_objects_len + fade_copies_history.len().max(fade_copies_live.len()));
        let units = live_unit_views(sim);
        let minimap = minimap_view(sim);
        let blips = blip_monsters(&sim.engine);
        let hdr = header(sim);
        let animator_origin = animator.live_origin();
        let animator_tick = animator.live_tick().max(0) as u32;
        let mut monsters = Vec::with_capacity(units.len());
        let mut dynamic_monsters = Vec::new();
        let mut conditional_monsters = false;
        let one = mandrake_tag::MarkerEntry::WORLD_ONE;
        for u in &units {
            let Some(visual) = sprite_mgr.unit_visuals.get(&u.archetype) else {
                continue;
            };
            let resolved = animator.resolve_unit_tick(u);
            if resolved.hidden {
                continue;
            }
            let scale = unit_billboards::unit_object_scale(u, visual);
            let live_seq = resolved.live_shape.map(|s| s.sequence);
            let hist_seq = resolved.hist_shape.map(|s| s.sequence);
            let bounds_hist_seq = hist_seq.or(live_seq);
            let shape_when_history = resolved.hist_shape.or(resolved.live_shape);
            let shape_when_live = resolved.live_shape;
            let hist_resolved = resolve_monster_shape(
                shape_when_history,
                u,
                visual,
                scale,
                bounds_hist_seq,
                live_seq,
            );
            let live_resolved = if shape_when_history == shape_when_live {
                hist_resolved
            } else {
                resolve_monster_shape(shape_when_live, u, visual, scale, bounds_hist_seq, live_seq)
            };
            let (hist_shape, live_shape) = match (hist_resolved, live_resolved) {
                (Some(h), Some(l)) => (h, l),
                (None, None) => continue,
                _ => {
                    conditional_monsters = true;
                    continue;
                }
            };
            let (world_pos, position, velocity, facing, still) = match resolved.live_motion {
                Some(m) => {
                    let pos = [
                        animator_origin[0] - m.world[0] as f32 / one,
                        m.world[2] as f32 / one,
                        animator_origin[1] + m.world[1] as f32 / one,
                    ];
                    (m.world, pos, m.velocity, m.facing, m.velocity == [0; 3])
                }
                None => (
                    resolved.fallback_world,
                    resolved.fallback_position,
                    [0; 3],
                    resolved.fallback_facing,
                    u.still,
                ),
            };
            let team = u.monster.map_or(i16::from(u.team), |m| m.team);
            let flags_8 = u.monster.map_or(0, |m| m.flags_8);
            let monster_index = monsters.len();
            monsters.push(DrawnObject {
                kind: ObjectKind::Dormant,
                object: u.id as i32,
                world: world_pos,
                position,
                velocity,
                facing,
                collection: u.archetype,
                sequence: live_shape.sequence,
                frame: live_shape.frame,
                view: live_shape.view,
                scale: i32::from(scale),
                flags: resolved.flags,
                hidden: false,
                mirror_x: resolved.mirrored,
                mirror_y: false,
                permutation: u.object.map_or(0, |o| o.permutation),
                player: -1,
                shading_slot: live_shape.shading_slot,
                core: sprite_mgr.unit_core_ids.get(&u.archetype).copied(),
                colour_row: u.colour_row,
                transfer: (0, 0, 0),
                monster: Some(MonsterDraw {
                    id: u.id,
                    bob_height: resolved.live_bob,
                    colour_row: u.colour_row,
                    bounds: live_shape.live_bounds,
                    still,
                    definition_199: u.monster.map_or(0, |m| m.definition_199),
                    underwater: hdr.game.underwater.monster(team, flags_8),
                    outer_ring: resolved.visibility.is_some_and(|v| !v.full),
                }),
            });
            let motion_differs = resolved.motion_differs();
            let shape_differs =
                hist_shape != live_shape || hist_shape.bounds_differ || live_shape.bounds_differ;
            if motion_differs
                || resolved.stride.is_some()
                || shape_differs
                || resolved.live_bob != resolved.next_bob
            {
                dynamic_monsters.push(DynamicMonsterEntry {
                    monster_index,
                    live_motion: resolved.live_motion,
                    history_motion: resolved.history_motion,
                    motion_differs,
                    stride: resolved.stride,
                    hist_shape,
                    live_shape,
                    shape_differs,
                    live_bob: resolved.live_bob,
                    next_bob: resolved.next_bob,
                });
            }
        }
        let world = Arc::new(WorldView {
            tick: hdr.tick,
            engine_stopped: hdr.engine_stopped,
            game: hdr.game,
            units,
            objects,
            parasites,
            monsters,
            origin: hdr.origin,
            minimap,
            blips,
            flag_blips: hdr.flag_blips,
            sight: None,
        });
        Self {
            key,
            world,
            base_objects_len,
            moving_objects,
            fade_copies_history,
            fade_copies_live,
            dynamic_monsters,
            conditional_monsters,
            animator_origin,
            animator_tick,
            last_fraction: None,
            last_fade_history: None,
        }
    }

    fn update_in_place(
        &mut self,
        sim: &Simulation,
        animator: &unit_anim::UnitAnimator,
        sprite_mgr: &ClientSpriteManager,
        sync_selection: bool,
    ) {
        let fraction = animator.fraction();
        let fraction_changed = self.last_fraction != Some(fraction);
        if !sync_selection && !fraction_changed {
            return;
        }
        let world = Arc::make_mut(&mut self.world);
        if sync_selection {
            for u in &mut world.units {
                if let Some(su) = sim.units.get(&u.id) {
                    u.selected = su.selected;
                }
            }
        }
        if !fraction_changed {
            return;
        }
        let history_shape = object_history::shows_history_shape(fraction);
        for entry in &self.moving_objects {
            let obj = &mut world.objects[entry.index];
            if entry.shape_differs {
                let s = if history_shape {
                    &entry.history_shape
                } else {
                    &entry.live_shape
                };
                s.apply_to(obj);
            }
            if entry.motion_differs {
                let m = object_history::ObjectMotion::interpolated(
                    &entry.history_motion,
                    &entry.live_motion,
                    fraction,
                );
                obj.world = m.world;
                let p = sim.world_units_to_sim(m.world);
                obj.position = [p.x.to_f32(), p.y.to_f32(), p.z.to_f32()];
                obj.velocity = m.velocity;
                obj.facing = m.facing;
                obj.scale = i32::from(m.scale);
            }
        }
        if self.last_fade_history != Some(history_shape) {
            if !self.fade_copies_history.is_empty() || !self.fade_copies_live.is_empty() {
                let fade_copies = if history_shape {
                    &self.fade_copies_history
                } else {
                    &self.fade_copies_live
                };
                world.objects.truncate(self.base_objects_len);
                world.objects.extend_from_slice(fade_copies);
            }
            self.last_fade_history = Some(history_shape);
        }
        if self.conditional_monsters {
            world.monsters.clear();
            for u in &world.units {
                if let Some(obj) = unit_object(u, &world.game, animator, sprite_mgr) {
                    world.monsters.push(obj);
                }
            }
        } else {
            for entry in &self.dynamic_monsters {
                entry.apply(
                    &mut world.monsters[entry.monster_index],
                    self.animator_origin,
                    self.animator_tick,
                    fraction,
                    history_shape,
                );
            }
        }
        self.last_fraction = Some(fraction);
    }
}

pub(crate) fn drawn_world(
    sim: &Simulation,
    animator: &unit_anim::UnitAnimator,
    sprite_mgr: &ClientSpriteManager,
) -> Arc<WorldView> {
    let key = DrawnWorldCacheKey::of(sim, animator, sprite_mgr);
    let mut cache = sprite_mgr.drawn_world_cache.borrow_mut();
    let (entry, hit) = match cache.as_mut() {
        Some(c) if c.key == key => (c, true),
        _ => (
            cache.insert(DrawnWorldCache::build(key, sim, animator, sprite_mgr)),
            false,
        ),
    };
    entry.update_in_place(sim, animator, sprite_mgr, hit);
    Arc::clone(&entry.world)
}

pub(crate) fn drawn_units(
    sim: &Simulation,
    animator: &unit_anim::UnitAnimator,
    sprite_mgr: &ClientSpriteManager,
) -> WorldView {
    let mut world = WorldView {
        units: live_unit_views(sim),
        ..header(sim)
    };
    world.monsters = monsters(&world, animator, sprite_mgr);
    world
}

fn monsters(
    world: &WorldView,
    animator: &unit_anim::UnitAnimator,
    sprite_mgr: &ClientSpriteManager,
) -> Vec<DrawnObject> {
    world
        .units
        .iter()
        .filter_map(|u| unit_object(u, &world.game, animator, sprite_mgr))
        .collect()
}

pub(crate) fn world_view(sim: &Simulation, fraction: i32, trace: Option<&ProjfxLog>) -> WorldView {
    let objects = match trace {
        Some(t) => t.objects_at(sim.current_tick),
        None => object_history::drawn_projectile_views(sim, fraction),
    };
    let parasites = if trace.is_some() {
        Vec::new()
    } else {
        object_history::parasite_views(sim)
            .iter()
            .map(|p| (p.host, DrawnObject::from(&p.view)))
            .collect()
    };
    WorldView {
        objects: objects
            .iter()
            .map(|v| {
                let mut obj = DrawnObject::from(v);
                if trace.is_some() && obj.core.is_none() {
                    obj.core = sim.engine.collection_core(obj.collection);
                }
                obj
            })
            .collect(),
        parasites,
        ..units_view(sim)
    }
}

pub(crate) fn units_view(sim: &Simulation) -> WorldView {
    WorldView {
        units: live_unit_views(sim),
        minimap: minimap_view(sim),
        blips: blip_monsters(&sim.engine),
        ..header(sim)
    }
}

pub(crate) fn header(sim: &Simulation) -> WorldView {
    let zero = sim.world_units_to_sim([0, 0, 0]);
    WorldView {
        tick: sim.current_tick,
        engine_stopped: sim.engine_stop.is_some(),
        game: game(sim),
        origin: [zero.x.to_f32(), zero.z.to_f32()],
        flag_blips: blip_flags(sim),
        ..WorldView::default()
    }
}

pub(crate) fn game(sim: &Simulation) -> ViewGame {
    let local_team = if local_team_eliminated(&sim.engine) {
        -1
    } else {
        sim.engine.local_team()
    };
    let context = mandrake_view::selection::state::GameContext {
        game_mode: sim.engine.mode as u16,
        game_type: sim.engine.game_type as u16,
        local_team,
        local_player: sim.engine.local_player as i8,
        controllable_flag: sim
            .engine
            .players
            .local_without_team(sim.engine.local_player),
    };
    ViewGame {
        context,
        alliances: interface_state::game_alliances(&sim.engine),

        underwater: underwater_game(sim),
    }
}

fn underwater_game(sim: &Simulation) -> media::UnderwaterGame {
    let options = sim
        .game_setup
        .as_ref()
        .map_or(mandrake_sim::players::COMMAND_LINE_GAME_OPTIONS, |s| {
            s.options
        });
    let local_team = if local_team_eliminated(&sim.engine) {
        -1
    } else {
        sim.engine.local_team()
    };
    media::UnderwaterGame {
        local_team,
        mode: sim.engine.mode,
        game_options_high: (options >> 16) as u16,
    }
}

fn live_unit_views(sim: &Simulation) -> Vec<ViewUnit> {
    let mut units: Vec<&UnitEntity> = sim.units.values().filter(|u| u.is_alive()).collect();
    units.sort_by_key(|u| u.id);
    let mut by_id: FxHashMap<u16, usize> =
        FxHashMap::with_capacity_and_hasher(sim.engine.monsters.len(), Default::default());
    for (i, m) in sim.engine.monsters.iter().enumerate() {
        let id = m.identifier as u16;
        if id != 0 {
            by_id.entry(id).or_insert(i);
        }
    }
    units
        .into_iter()
        .map(|u| {
            let id = u.id as u16;
            let index = (id != 0).then(|| by_id.get(&id).copied()).flatten();
            unit_view_with_index(sim, u, index)
        })
        .collect()
}

pub(crate) fn unit_view(sim: &Simulation, unit: &UnitEntity) -> ViewUnit {
    let index = sim.engine.monster_index_by_identifier(unit.id as u16);
    unit_view_with_index(sim, unit, index)
}

fn unit_view_with_index(sim: &Simulation, unit: &UnitEntity, index: Option<usize>) -> ViewUnit {
    let w = &sim.engine;
    let monster = index.map(|i| {
        let m = &w.monsters[i];
        let def = w.monster_definitions.get(m.definition);
        ViewMonster {
            team: m.team,
            owner: m.owner,
            flags: m.flags,
            flags_8: m.flags_8,
            definition_199: def.map_or(0, |d| d.field_199),
            mana: def.map(|d| (w.combat(i).mana, d.ai.word(0x214), d.ai.byte_198)),
        }
    });
    let morphed = index.and_then(|i| w.morphed_units.get(&i).map(|s| s.unit));
    let archetype = morphed.unwrap_or(unit.archetype);
    let colour_row = u16::try_from(unit.id).ok().and_then(|_| {
        let i = index?;
        if let Some(u) = morphed {
            Some((u, w.monsters[i].owner))
        } else {
            let (tag, player) = w.combat(i).unit;
            Some((mandrake_common::FourCC::new(tag.to_be_bytes()), player))
        }
    });
    let mut object = unit.object();
    if let (Some(o), Some(i)) = (object.as_mut(), index) {
        o.permutation = w.monsters[i].object.permutation;
    }
    ViewUnit {
        id: unit.id,
        archetype,
        team: unit.team,
        selected: unit.selected,
        position: unit.position(),
        engine_facing: unit.engine_facing(),
        state_slot: unit.state_slot(),
        still: unit.velocity.x == Fixed16::ZERO
            && unit.velocity.y == Fixed16::ZERO
            && unit.velocity.z == Fixed16::ZERO,
        health: unit.health.to_f32(),
        max_health: unit.max_health.to_f32(),
        object,
        monster,
        colour_row,
        pick: None,
    }
}

pub(crate) fn unit_object(
    unit: &ViewUnit,
    game: &ViewGame,
    animator: &unit_anim::UnitAnimator,
    sprite_mgr: &ClientSpriteManager,
) -> Option<DrawnObject> {
    let visual = sprite_mgr.unit_visuals.get(&unit.archetype)?;
    let drawn = animator.drawn(unit);
    if drawn.hidden {
        return None;
    }
    let index = drawn
        .shape
        .map(|s| s.sequence)
        .filter(|i| visual.sequences.contains_key(i))
        .or_else(|| {
            visual
                .slot_index(unit.state_slot)
                .filter(|i| visual.sequences.contains_key(i))
        })?;
    let sequence = visual.sequences.get(&index)?;
    let scale = unit_billboards::unit_object_scale(unit, visual);
    let (hist_seq, live_seq, fraction) = drawn.bounds_sequences;
    let bounds = if hist_seq == live_seq {
        let s = live_seq
            .and_then(|i| visual.sequences.get(&i))
            .unwrap_or(sequence);
        mandrake_view::selection::ObjectBounds::from_sequence(s.object_bounds, scale as i16)
    } else {
        let of = |seq_idx: Option<usize>| {
            let s = seq_idx
                .and_then(|i| visual.sequences.get(&i))
                .unwrap_or(sequence);
            mandrake_view::selection::ObjectBounds::from_sequence(s.object_bounds, scale as i16)
        };
        crate::object_bounds::interpolated_bounds(of(hist_seq), of(live_seq), fraction)
    };
    let team = unit.monster.map_or(i16::from(unit.team), |m| m.team);
    let flags_8 = unit.monster.map_or(0, |m| m.flags_8);
    Some(DrawnObject {
        kind: ObjectKind::Dormant,
        object: unit.id as i32,
        world: drawn.world,
        position: drawn.position,
        velocity: drawn.motion.map_or([0; 3], |m| m.velocity),
        facing: drawn.facing,
        collection: unit.archetype,
        sequence: u8::try_from(index).ok().filter(|&s| s != 0xff)?,
        frame: drawn.shape.map_or(0, |s| s.frame as i32),
        view: drawn.shape.map_or(0, |s| s.view),
        scale: i32::from(scale),
        flags: drawn.flags,
        hidden: false,
        mirror_x: drawn.mirrored,
        mirror_y: false,
        permutation: unit.object.map_or(0, |o| o.permutation),
        player: -1,
        shading_slot: drawn.shape.map_or(0, |s| s.shading_slot),
        core: sprite_mgr.unit_core_ids.get(&unit.archetype).copied(),
        colour_row: unit.colour_row,
        transfer: (0, 0, 0),
        monster: Some(MonsterDraw {
            id: unit.id,
            bob_height: drawn.bob_height,
            colour_row: unit.colour_row,
            bounds,
            still: drawn.motion.map_or(unit.still, |m| m.velocity == [0; 3]),
            definition_199: unit.monster.map_or(0, |m| m.definition_199),
            underwater: game.underwater.monster(team, flags_8),
            outer_ring: drawn.visibility.is_some_and(|v| !v.full),
        }),
    })
}

impl UnitPose for UnitEntity {
    fn id(&self) -> u32 {
        self.id
    }
    fn position(&self) -> [f32; 3] {
        [
            self.position.x.to_f32(),
            self.position.y.to_f32(),
            self.position.z.to_f32(),
        ]
    }
    fn engine_facing(&self) -> u16 {
        unit_anim::client_facing_to_engine(self.facing)
    }
    fn state_slot(&self) -> MonsterSequenceSlot {
        unit_anim::slot_for_state(self.state)
    }
    fn object(&self) -> Option<UnitObject> {
        self.engine_object.map(|o| UnitObject {
            scale: o.scale,
            vitality: o.vitality,
            permutation: o.permutation,
        })
    }
}

pub(crate) fn minimap_view(sim: &Simulation) -> Option<MinimapView> {
    let world = &sim.engine;
    let vis_team = if local_team_eliminated(world) {
        -1
    } else {
        local_team(world)
    };
    Some(MinimapView {
        visibility: visibility_monsters(world),
        rules: game_blip_rules(world),
        local_team: vis_team,
        game_options: world.game_options,
    })
}

pub(crate) fn scenery_view(
    world: &mandrake_sim::engine_rng::EngineWorld,
) -> impl Iterator<Item = ViewScenery> + '_ {
    world.scenery.iter().map(|s| ViewScenery {
        marker: s.marker,
        deleted: s.deleted,
        object: scenery_object(s, &world.flag_data),
    })
}

pub(crate) fn scenery_object(
    s: &mandrake_sim::engine_rng::EngineScenery,
    flags: &mandrake_sim::flags::FlagData,
) -> SceneryObject {
    SceneryObject {
        flag_team: (s.object.kind == mandrake_sim::flags::OBJECT_KIND_FLAG)
            .then(|| flags.flag(s.object.owner))
            .flatten()
            .map(|f| f.team),
        scale: s.object.scale.clamp(0, i32::from(u16::MAX)) as u16,
        frame: s.object.frame.max(0) as usize,
        view: usize::from(s.object.view),
        tick: s.object.tick,
        permutation: s.object.permutation,
        sequence: s.object.sequence,
        kind: s.object.kind,
    }
}

pub(crate) fn minimap_start(sim: &Simulation) -> Option<MinimapStart> {
    let world = &sim.engine;
    if std::env::var("MYTH2_MINIMAP_DUMP").is_ok() {
        for (i, m) in world.monsters.iter().enumerate() {
            let d = &world.monster_definitions[m.definition];
            eprintln!(
                "MM monster {i} id {} def {} team {} owner {} pos {:?} flags {:#x}/{:#x} class {} defflags {:#x} stencil {} obj {}",
                m.identifier,
                d.tag,
                m.team,
                m.owner,
                m.position,
                m.flags,
                m.flags_8,
                d.field_1b6,
                d.flags,
                d.ai.word(0x1f0),
                m.object.index
            );
        }
        eprintln!(
            "MM local team {} player {} mode {} opts {:#x}",
            local_team(world),
            world.local_player,
            world.mode,
            world.game_options
        );
    }
    Some(MinimapStart {
        mesh_cells: world.mesh_cells,
        team_colors: team_blip_colors(&world.players),
        team_mode: team_mode_for_new_game(world),
        view: minimap_view(sim)?,
    })
}

pub(crate) fn team_blip_colors(players: &mandrake_sim::players::Players) -> Vec<[u16; 3]> {
    let claimed: Vec<Option<[u16; 3]>> = players
        .teams
        .iter()
        .map(|t| {
            usize::try_from(t.player)
                .ok()
                .and_then(|p| players.colors.get(p))
                .map(|c| [c[0][0], c[0][1], c[0][2]])
        })
        .collect();
    minimap::team_blip_colors(&claimed)
}

pub fn visibility_monsters(
    world: &mandrake_sim::engine_rng::EngineWorld,
) -> Vec<minimap::VisibilityMonster> {
    world
        .monsters
        .iter()
        .enumerate()
        .map(|(i, m)| {
            let def = world.monster_definitions.get(m.definition);
            minimap::VisibilityMonster {
                used: m.identifier != 0,
                flag_8_2: m.flags_8 & 2 != 0,
                flag_7_40: m.flags & 0x4000_0000 != 0,
                class: def.map_or(0, |d| d.field_1b6),
                stencil: def.map_or(-1, |d| d.ai.word(0x1f0)),
                marker_flag_8: world.combat(i).marker_flags & 8 != 0,
                team: m.team,
                object_flag_80: m.object.flags & 0x80 != 0,
                position: m.position,
            }
        })
        .collect()
}

pub fn local_team(world: &mandrake_sim::engine_rng::EngineWorld) -> i16 {
    world.local_team()
}

pub fn local_team_eliminated(world: &mandrake_sim::engine_rng::EngineWorld) -> bool {
    if world.mode != 1 {
        return false;
    }
    let Ok(ti) = usize::try_from(world.local_team()) else {
        return false;
    };
    world
        .players
        .teams
        .get(ti)
        .is_some_and(|team| team.flags & 1 != 0)
}

pub fn solo_replay(world: &mandrake_sim::engine_rng::EngineWorld) -> bool {
    world.replay.is_some_and(|r| r.solo)
}

pub fn team_mode_for_new_game(world: &mandrake_sim::engine_rng::EngineWorld) -> bool {
    (world.mode == 0 && !solo_replay(world)) || (world.mode == 1 && local_team(world) == -1)
}

pub fn blip_monsters(world: &mandrake_sim::engine_rng::EngineWorld) -> Vec<minimap::BlipMonster> {
    world
        .monsters
        .iter()
        .map(|m| {
            let def = world.monster_definitions.get(m.definition);
            minimap::BlipMonster {
                used: m.identifier != 0,
                flag_7_40: m.flags & 0x4000_0000 != 0,
                flag_7_10: m.flags & 0x1000_0000 != 0,
                flag_9_10: m.flags_8 & 0x1000 != 0,
                flag_9_20: m.flags_8 & 0x2000 != 0,
                team: m.team,
                owner: m.owner,
                definition_flags: def.map_or(0, |d| d.flags),
                class: def.map_or(0, |d| d.field_1b6),
                object: m.object.index,
                object_flags: m.object.flags,
                object_33: m.object.sub_kind,
                position: m.position,
            }
        })
        .collect()
}

pub fn blip_flags(sim: &Simulation) -> Vec<minimap::BlipFlag> {
    let world = &sim.engine;
    if world.flag_data.records.is_empty() {
        return Vec::new();
    }
    world
        .flag_data
        .records
        .iter()
        .flatten()
        .map(|flag| {
            let taken_mask = if flag.number >= 0 && flag.number < 32 {
                let num_bit = 1u32 << (flag.number as u32);
                let mut mask = 0u32;
                for (team_idx, score) in world.statistics.team_scores.iter().enumerate().take(32) {
                    if (score.numbers_taken & num_bit) != 0 {
                        mask |= 1u32 << (team_idx as u32);
                    }
                }
                mask
            } else {
                0
            };
            let position = resolve_myth2_flag_position(sim, flag);
            minimap::BlipFlag {
                kind: flag.kind,
                hidden_on_overhead: flag.flags & 2 != 0,
                team: flag.team,
                number: flag.number,
                taken_mask,
                position,
            }
        })
        .collect()
}

fn resolve_myth2_flag_position(sim: &Simulation, flag: &mandrake_sim::flags::Flag) -> (i32, i32) {
    if flag.object < 0 {
        return flag.position;
    }
    let world = &sim.engine;
    for (i, m) in world.monsters.iter().enumerate() {
        if m.identifier == 0 || (m.flags & 0x4000_0000) != 0 {
            continue;
        }
        let c = world.combat(i);
        if i32::from(c.carried) == flag.object
            || c.inventory
                .objects()
                .iter()
                .any(|&o| i32::from(o) == flag.object)
        {
            return m.position;
        }
    }
    if let Some(p) = sim
        .combat
        .flight
        .flights
        .iter()
        .find(|p| p.shape.as_ref().is_some_and(|o| o.index == flag.object))
    {
        return (p.object.x, p.object.y);
    }
    if let Some(p) = world
        .projectile_records
        .iter()
        .find(|p| p.shape.as_ref().is_some_and(|o| o.index == flag.object))
    {
        return (p.object.x, p.object.y);
    }
    if let Some(d) = sim
        .combat
        .flight
        .dormant
        .iter()
        .find(|d| d.object.index == flag.object)
    {
        return (d.position[0], d.position[1]);
    }
    if let Some(d) = world
        .dormant_objects
        .iter()
        .find(|d| d.object.index == flag.object)
    {
        return (d.position[0], d.position[1]);
    }
    flag.position
}

pub fn game_blip_rules(world: &mandrake_sim::engine_rng::EngineWorld) -> minimap::BlipRules {
    minimap::BlipRules {
        mode: world.mode,
        game_type: world.game_type,
        game_options: world.game_options,
        local_team: local_team(world),
        local_player: world.local_player,
        local_team_eliminated: local_team_eliminated(world),
        team_mode: false,
        solo_replay: solo_replay(world),
        allied_selectable: false,
        alliances: world.alliance_view(),
    }
}

const PROJECTILE_FLAG_BLOODY: u32 = 0x8000;

pub(crate) fn landscape_edit(event: &CombatEvent, sim: &Simulation) -> Option<LandscapeEdit> {
    match event {
        CombatEvent::StainMesh { stain, .. } => Some(LandscapeEdit::Stain(*stain)),
        CombatEvent::Footstep { point, .. } => Some(LandscapeEdit::Footstep { point: *point }),
        CombatEvent::ProjectileDetonated {
            tick,
            definition,
            position,
            ..
        } => {
            let flags = sim.engine.catalog.projectiles.get(definition)?.flags;
            (flags & PROJECTILE_FLAG_BLOODY != 0).then(|| LandscapeEdit::Bloody {
                tick: *tick,
                point: sim.world_to_command_point(*position),
            })
        }
        _ => None,
    }
}

impl super::pick::PickSim for Simulation {
    fn could_pick_up(&self, selection: &[u32], object: i32) -> Option<i16> {
        Simulation::could_pick_up(self, selection, object)
    }
}

impl super::pick::Myth2PickSim for Simulation {
    fn drawn_units(
        &self,
        animator: &unit_anim::UnitAnimator,
        sprite_mgr: &ClientSpriteManager,
    ) -> WorldView {
        drawn_units(self, animator, sprite_mgr)
    }

    fn drawn_objects(&self, fraction: i32, trace: Option<&ProjfxLog>) -> WorldView {
        world_view(self, fraction, trace)
    }

    fn monster_pick(&self, id: u32, selected: bool) -> crate::selection_input::MonsterPick {
        use crate::selection_rules;
        (selection_rules::monster_pick(&self.engine, id, selected)).unwrap_or_else(|| {
            let own = self
                .units
                .get(&id)
                .is_some_and(|u| i16::from(u.team) == LOCAL_PLAYER_TEAM);
            selection_rules::fallback_pick(id, own, selected)
        })
    }

    fn under_media(&self, id: u32, margin: i32) -> Option<bool> {
        let w = &self.engine;
        let i = w.monster_index_by_identifier(id as u16)?;
        Some(crate::selection_rules::under_media(w, i, margin))
    }

    fn band_eligible(&self, id: u32) -> bool {
        crate::selection_rules::band_eligible(&self.engine, id)
    }

    fn same_type_flood(&self, base: u32) -> Vec<u32> {
        crate::selection_rules::engine_same_type_flood(&self.engine, base)
    }

    fn all_controlled(&self, selection: &[u32]) -> bool {
        crate::selection_rules::all_controlled(&self.engine, selection)
    }

    fn special_against_friendlies(&self, selection: &[u32]) -> Vec<u32> {
        let w = &self.engine;
        selection
            .iter()
            .copied()
            .filter(|&id| {
                w.monster_index_by_identifier(id as u16).is_some_and(|i| {
                    crate::command_bar::special_against_friendlies(w, i).unwrap_or(false)
                })
            })
            .collect()
    }

    fn unit_location(&self, id: u32) -> Option<(i32, i32)> {
        if let Some(i) = self.engine.monster_index_by_identifier(id as u16) {
            return Some(self.engine.monsters[i].position);
        }
        let u = self.units.get(&id)?;
        Some(self.world_to_command_point(u.position))
    }

    fn command_point(&self, [x, y, z]: [f32; 3]) -> (i32, i32) {
        self.world_to_command_point(mandrake_math::Vec3Fixed::new(
            Fixed16::from_f32(x),
            Fixed16::from_f32(y),
            Fixed16::from_f32(z),
        ))
    }

    fn drawn_models<'a>(
        &'a self,
        region: &mandrake_view::view_region::ViewRegion,
        map: &'a media::MapMedia,
        _mesh_tag: &mandrake_tag::MeshTag,
    ) -> Vec<(
        &'a mandrake_view::model_surfaces::EngineGeometry,
        &'a mandrake_tag::model_hit::ModelPlacement,
    )> {
        let w = &self.engine;
        let frames = w.model_animations.frames();
        let width = w.cells.width;
        let mut seen = vec![false; w.models.len()];
        let mut drawn = Vec::new();
        for row in region.first_row..region.last_row {
            let Some((first, last)) = region.span(row) else {
                continue;
            };
            for col in i32::from(first)..i32::from(last) {
                let Some(&m) = w.cells.models.get((row * width + col) as usize) else {
                    continue;
                };
                let Some(record) = usize::try_from(m).ok().and_then(|i| w.models.get(i)) else {
                    continue;
                };
                if std::mem::replace(&mut seen[m as usize], true) {
                    continue;
                }
                let geometry = match frames.iter().find(|f| f.model == m) {
                    Some(f) => map.animation_frame_geometry(f.marker, f.frame),
                    None => map.placed_model_geometry(&record.placement),
                };
                if let Some(geometry) = geometry {
                    drawn.push((geometry, &record.placement));
                }
            }
        }
        drawn
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mandrake_common::FourCC;

    #[test]
    fn observer_underwater_game_passes_minus_one_local_team() {
        let mut sim = Simulation::command_line_game(1);
        sim.engine.mode = 1;
        sim.engine.local_player = -1;
        let ug = underwater_game(&sim);
        assert_eq!(ug.mode, 1);
        assert_eq!(ug.local_team, -1);
        assert_eq!(ug.monster(2, 0), media::UnderwaterVisibility::Visible);
    }

    #[test]
    fn morphed_unit_view_uses_morphed_archetype_colour_row_and_permutation() {
        let mut sim = Simulation::command_line_game(1);
        let orig = FourCC(*b"m&7v");
        let morphed = FourCC(*b"m&7u");
        let id = sim.spawn_unit_with_id(10001, orig, 0, mandrake_math::Vec3Fixed::ZERO);
        let mut obj = mandrake_sim::engine_rng::EngineObject::new(0, FourCC(*b"MMCr"));
        obj.permutation = 0;
        let mut mon = mandrake_sim::engine_rng::EngineMonster {
            index: 0,
            identifier: 10001,
            first_draw: 0,
            definition: 0,
            object: obj,
            mode: 1,
            anim_state: 0x1a,
            speed: 19,
            position: (0, 0),
            flags: 0,
            flags_8: 0x1000_0000,
            neighbours: 0,
            impassable: 0,
            ambient: None,
            unmodelled: None,
            mirrored: false,
            team: 0,
            owner: 0,
            facing: 0,
            formation: Default::default(),
            cell_link: 0,
            flying_height: 0,
        };
        mon.object.permutation = 0;
        sim.engine.monsters.push(mon);
        sim.engine.combat_mut(0).unit = (u32::from_be_bytes(orig.0), 0);
        sim.engine.morphed_units.insert(
            0,
            mandrake_sim::engine_rng::MorphedUnitState {
                unit: morphed,
                original_core: Some(FourCC(*b"m&7e")),
                original_collection: FourCC(*b"MMSw"),
                original_permutation: 2,
            },
        );
        if let Some(u) = sim.units.get_mut(&id) {
            u.engine_object = Some(mandrake_sim::EngineUnitObject {
                scale: 0x100,
                vitality: 100,
                permutation: 2,
            });
        }
        let view = unit_view(&sim, &sim.units[&id]);
        assert_eq!(view.archetype, morphed);
        assert_eq!(view.colour_row, Some((morphed, 0)));
        assert_eq!(view.object.unwrap().permutation, 0);
    }

    #[test]
    fn drawn_world_cache_reuses_arc_and_matches_unit_object_across_fractions() {
        let Some((device, queue)) = crate::tests::test_gpu() else {
            return;
        };
        let config = mandrake_render::RenderPipelineConfig {
            width: 16,
            height: 16,
            target_format: wgpu::TextureFormat::Rgba8UnormSrgb,
            depth_format: Some(wgpu::TextureFormat::Depth32Float),
        };
        let renderer = mandrake_render::BillboardRenderer::new(&device, &queue, &config);
        let atlas = mandrake_render::billboard::create_atlas_from_images_with_offsets(
            &device,
            &queue,
            &renderer.texture_bind_group_layout,
            &[image::RgbaImage::from_pixel(
                4,
                4,
                image::Rgba([255, 255, 255, 255]),
            )],
            &[(0, 0)],
        );

        let arch = FourCC(*b"tmon");
        let make_seq = |idx: usize, top: i16| {
            let seq = mandrake_tag::CollectionSequence {
                index: idx,
                name: format!("seq{idx}"),
                flags: 0,
                pixels_to_world: 1,
                num_views: 1,
                frames_per_view: 4,
                ticks_per_frame: 1,
                key_frame: -1,
                loop_frame: 0,
                bitmap_indices: vec![0; 4],
                shadow_indices: vec![-1; 4],
                bounds: Default::default(),
            };
            let frames = (0..4)
                .map(|_| unit_anim::FrameVisual {
                    views: vec![Some(unit_anim::ViewSprite {
                        atlas_index: 0,
                        world_size: [1.0, 1.0],
                    })],
                    shadow: None,
                    shadow_sources: Vec::new(),
                })
                .collect();
            unit_anim::SequenceVisual {
                sequence: seq,
                frames,
                object_bounds: mandrake_tag::SequenceWorldBounds {
                    half_width: 64,
                    bottom: 0,
                    top,
                },
            }
        };
        let mut visual = unit_anim::UnitSpriteVisual::default();
        visual.slots[MonsterSequenceSlot::STANDING.0] = Some(0);
        visual.slots[MonsterSequenceSlot::MOVING.0] = Some(1);
        visual.sequences.insert(0, make_seq(0, 100));
        visual.sequences.insert(1, make_seq(1, 200));
        let visuals = std::collections::BTreeMap::from([(arch, visual)]);
        let sprite_mgr = ClientSpriteManager::for_unit_test(atlas, visuals);

        let mut sim = Simulation::command_line_game(1);
        let static_ids = [3u32, 17, 101, 500, 999];
        for &id in &static_ids {
            sim.spawn_unit_with_id(id, arch, 0, mandrake_math::Vec3Fixed::ZERO);
        }
        let id_moving = sim.spawn_unit_with_id(
            102,
            arch,
            0,
            mandrake_math::Vec3Fixed::new(
                Fixed16::from_i32(2),
                Fixed16::ZERO,
                Fixed16::from_i32(3),
            ),
        );
        let mut animator = unit_anim::UnitAnimator::with_engine_idle(None);
        animator.seed_motions(unit_anim::unit_motions(&sim, None));
        animator.tick_units(sim.units.values(), &sprite_mgr.unit_visuals);

        sim.current_tick = 1;
        if let Some(u) = sim.units.get_mut(&id_moving) {
            u.position = mandrake_math::Vec3Fixed::new(
                Fixed16::from_i32(4),
                Fixed16::ZERO,
                Fixed16::from_i32(5),
            );
            u.facing = mandrake_math::Angle512::from_raw(128);
            u.state = mandrake_sim::UnitState::Moving;
        }
        animator.observe(&sim);
        animator.tick_units(sim.units.values(), &sprite_mgr.unit_visuals);

        let all_ids = [3u32, 17, 101, 102, 500, 999];
        for glide in [false, true] {
            animator.set_glide(glide);
            let mut prev_ptr: Option<*const WorldView> = None;
            for (step, fraction) in [0, 0x4000, 0x7fff, 0x8000, 0xc000, 0x10000]
                .into_iter()
                .enumerate()
            {
                animator.set_fraction(fraction);
                for (idx, &uid) in all_ids.iter().enumerate() {
                    sim.units.get_mut(&uid).unwrap().selected = ((step + idx) & 1) == 1;
                }

                let world = drawn_world(&sim, &animator, &sprite_mgr);
                let ptr = Arc::as_ptr(&world);
                if let Some(p) = prev_ptr {
                    assert_eq!(ptr, p, "cache hit must reuse WorldView Arc in place");
                }
                prev_ptr = Some(ptr);

                for (idx, &uid) in all_ids.iter().enumerate() {
                    assert_eq!(
                        world.unit(uid).unwrap().selected,
                        ((step + idx) & 1) == 1,
                        "selection sync mismatch for uid={uid} step={step}"
                    );
                }
                assert_eq!(world.monsters.len(), all_ids.len());
                for (actual, u) in world.monsters.iter().zip(world.units.iter()) {
                    let expected = unit_object(u, &world.game, &animator, &sprite_mgr).unwrap();
                    assert_eq!(actual.world, expected.world, "fraction={fraction:#x}");
                    assert_eq!(actual.position, expected.position, "fraction={fraction:#x}");
                    assert_eq!(actual.velocity, expected.velocity, "fraction={fraction:#x}");
                    assert_eq!(actual.facing, expected.facing, "fraction={fraction:#x}");
                    assert_eq!(actual.sequence, expected.sequence, "fraction={fraction:#x}");
                    assert_eq!(actual.frame, expected.frame, "fraction={fraction:#x}");
                    assert_eq!(actual.view, expected.view, "fraction={fraction:#x}");
                    assert_eq!(
                        actual.shading_slot, expected.shading_slot,
                        "fraction={fraction:#x}"
                    );
                    let am = actual.monster.unwrap();
                    let em = expected.monster.unwrap();
                    assert_eq!(am.bounds, em.bounds, "fraction={fraction:#x}");
                    assert_eq!(am.bob_height, em.bob_height, "fraction={fraction:#x}");
                    assert_eq!(am.still, em.still, "fraction={fraction:#x}");
                }
                drop(world);
            }
        }
    }

    #[test]
    fn moving_projectile_shape_restores_all_history_fields_across_half_tick_boundary() {
        let arch = mandrake_common::FourCC(*b"warr");
        let hist = MovingProjectileShape {
            collection: mandrake_common::FourCC(*b"wa01"),
            sequence: 2,
            frame: 1,
            view: 3,
            flags: 0x2_0000,
            hidden: false,
            mirror_x: true,
            mirror_y: false,
            permutation: 1,
            shading_slot: 0,
            core: Some(arch),
            colour_row: Some((arch, 1)),
            transfer: (1, 100, 200),
        };
        let live = MovingProjectileShape {
            collection: mandrake_common::FourCC(*b"wa02"),
            sequence: 4,
            frame: 5,
            view: 7,
            flags: 0x4_0000,
            hidden: true,
            mirror_x: false,
            mirror_y: true,
            permutation: 2,
            shading_slot: 3,
            core: None,
            colour_row: Some((arch, 2)),
            transfer: (2, 50, 200),
        };
        let mut obj = DrawnObject {
            kind: ObjectKind::Projectile,
            object: 9,
            world: [0; 3],
            position: [0.0; 3],
            velocity: [0; 3],
            facing: 0,
            collection: live.collection,
            sequence: live.sequence,
            frame: live.frame,
            view: live.view,
            scale: 256,
            flags: live.flags,
            hidden: live.hidden,
            mirror_x: live.mirror_x,
            mirror_y: live.mirror_y,
            permutation: live.permutation,
            player: -1,
            shading_slot: live.shading_slot,
            core: live.core,
            colour_row: live.colour_row,
            transfer: live.transfer,
            monster: None,
        };

        for fraction in [0, 0x4000, 0x7fff] {
            assert!(object_history::shows_history_shape(fraction));
            hist.apply_to(&mut obj);
            assert_eq!(obj.hidden, hist.hidden);
            assert_eq!(obj.mirror_x, hist.mirror_x);
            assert_eq!(obj.mirror_y, hist.mirror_y);
            assert_eq!(obj.flags, hist.flags);
            assert_eq!(obj.transfer, hist.transfer);
            assert_eq!(obj.colour_row, hist.colour_row);
        }

        for fraction in [0x8000, 0xc000, 0x10000] {
            assert!(!object_history::shows_history_shape(fraction));
            live.apply_to(&mut obj);
            assert_eq!(obj.hidden, live.hidden);
            assert_eq!(obj.mirror_x, live.mirror_x);
            assert_eq!(obj.mirror_y, live.mirror_y);
            assert_eq!(obj.flags, live.flags);
            assert_eq!(obj.transfer, live.transfer);
            assert_eq!(obj.colour_row, live.colour_row);
        }
    }

    #[test]
    fn blip_flags_extracts_rally_taken_mask_hidden_bit_and_live_ball_positions() {
        let mut sim = Simulation::command_line_game(1);
        sim.engine.statistics.team_scores = vec![Default::default(); 3];
        sim.engine.statistics.team_scores[0].numbers_taken = 1 << 2;
        sim.engine.statistics.team_scores[2].numbers_taken = (1 << 2) | (1 << 5);

        sim.engine
            .flag_data
            .new_flag(100, None, -1, 2, 0, 0, (4096, 8192));
        sim.engine
            .flag_data
            .new_flag(101, None, 1, -1, 1, 1, (2048, 2048));
        sim.engine
            .flag_data
            .new_flag(102, Some(FourCC(*b"ball")), 0, -1, 2, 0, (1000, 1000));

        let mut dormant_obj = mandrake_sim::engine_rng::EngineObject::new(102, FourCC(*b"ball"));
        dormant_obj.kind = mandrake_sim::flags::OBJECT_KIND_FLAG;
        sim.combat
            .flight
            .dormant
            .push(mandrake_sim::flight::DormantObject {
                definition: FourCC(*b"ball"),
                object: dormant_obj,
                position: [5555, 6666, 0],
                facing: 0,
                record_36: -1,
                flags_3d: 0,
                elevation: 0,
                cell_link: 0,
            });

        let flags = blip_flags(&sim);
        assert_eq!(flags.len(), 3);
        assert_eq!(flags[0].kind, 0);
        assert!(!flags[0].hidden_on_overhead);
        assert_eq!(flags[0].number, 2);
        assert_eq!(flags[0].taken_mask, (1 << 0) | (1 << 2));
        assert_eq!(flags[0].position, (4096, 8192));

        assert!(flags[1].hidden_on_overhead);
        assert_eq!(flags[1].team, 1);

        assert_eq!(flags[2].kind, 1);
        assert_eq!(flags[2].position, (5555, 6666));

        let mut carrier = mandrake_sim::engine_rng::EngineMonster {
            index: 0,
            identifier: 10001,
            first_draw: 0,
            definition: 0,
            object: mandrake_sim::engine_rng::EngineObject::new(10, FourCC(*b"warr")),
            mode: 1,
            anim_state: 0,
            speed: 0,
            position: (9000, 9500),
            flags: 0,
            flags_8: 0,
            neighbours: 0,
            impassable: 0,
            ambient: None,
            unmodelled: None,
            mirrored: false,
            team: 0,
            owner: 0,
            facing: 0,
            formation: Default::default(),
            cell_link: 0,
            flying_height: 0,
        };
        carrier.object.kind = 2;
        sim.engine.monsters.push(carrier);
        sim.engine.combat_mut(0).carried = 102;
        assert_eq!(blip_flags(&sim)[2].position, (9000, 9500));
    }
}
