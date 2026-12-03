use std::collections::HashMap;

use mandrake_common::FourCC;
use mandrake_math::engine::trig_tables;

use crate::ctx::M3SimCtx;
use crate::data::M3Data;
use crate::physics::{
    MOVE_FLAG_ENTERED_MEDIA, MOVE_FLAG_EXITED_MEDIA, MOVE_FLAG_OBJECT, MeshHeightMode,
    OBJ_FLAG_AT_REST, OBJ_FLAG_FLOATS, OBJ_FLAG_IN_MEDIA, OBJ_FLAG_INACTIVE,
    OBJ_FLAG_NO_OBJ_COLLISION, OBJ_FLAG_SUBMERGED, OBJE_FLAG_FOLLOWS_GROUND, get_mesh_height,
    line_segment_to_vector, mesh_cell,
};
use crate::rng::M3Rng;
use crate::setup::{M3Monster, M3Object, draw_skelmodel_instance, skmd_scaled_bounds};

pub const SITE_KILL_EXPLODE: u32 = 20;
pub const SITE_PRGR_COUNT: u32 = 21;
pub const SITE_PRGR_APPEAR: u32 = 22;
pub const SITE_PRGR_PART_Z: u32 = 23;
pub const SITE_PRGR_PART_DX: u32 = 24;
pub const SITE_PRGR_PART_DY: u32 = 25;
pub const SITE_PROJ_SCALE: u32 = 26;
pub const SITE_PROJ_VEL: u32 = 27;
pub const SITE_PROJ_JITTER_X: u32 = 28;
pub const SITE_PROJ_JITTER_Y: u32 = 29;
pub const SITE_PROJ_JITTER_Z: u32 = 30;
pub const SITE_PROJ_ANIM_SPEED: u32 = 31;
pub const SITE_PROJ_FLAG_20000: u32 = 32;
pub const SITE_SKAN_ANIM: u32 = 33;
pub const SITE_PROJ_LIFESPAN: u32 = 34;
pub const SITE_PROJ_DELAY: u32 = 35;
pub const SITE_PROJ_CONTRAIL: u32 = 36;
pub const SITE_PROJ_IMPACT: u32 = 37;
pub const SITE_PROJ_MEDIA_IMPACT: u32 = 38;
pub const SITE_PROJ_DUD: u32 = 39;
pub const SITE_PROJ_WEATHER_DUD: u32 = 50;
pub const SITE_LIGHTNING_CP: u32 = 51;
pub const SITE_STAIN_MESH: u32 = 111;

pub const DEATH_NORMAL: u32 = 0x2c;
pub const DEATH_EXPLODE: u32 = 0x2d;
pub const DEATH_VAPORIZE: u32 = 0x2e;

pub const MAX_GROUND_STAINS: usize = 4096;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct M3BloodMark {
    pub tick: u32,
    pub x: i32,
    pub y: i32,
    pub r: u8,
    pub g: u8,
    pub b: u8,
    pub intensity: u8,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct M3GroundStain {
    pub tick: u32,
    pub x: i32,
    pub y: i32,
    pub txst_tag: FourCC,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct M3SpriteContrailEvent {
    pub tick: u32,
    pub x: i32,
    pub y: i32,
    pub z: i32,
    pub spri_tag: FourCC,
    pub scale: i16,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct M3LpgrTargetBounds {
    pub origin: [i32; 3],
    pub radius: i16,
    pub min_z: i16,
    pub max_z: i16,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct M3LpgrSpawnEvent {
    pub id: u64,
    pub tick: u32,
    pub x: i32,
    pub y: i32,
    pub z: i32,
    pub facing: u16,
    pub lpgr_tag: FourCC,
    pub unit_tag: Option<FourCC>,
    pub start_fade_out: bool,
    pub target_bounds: Option<M3LpgrTargetBounds>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct M3DormantProjectile {
    pub def_tag: FourCC,
    pub object_index: usize,
    pub owner_monster: Option<usize>,
    pub visual_owner: Option<(i16, FourCC)>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct M3DeathVisualEvent {
    pub tick: u32,
    pub object_index: usize,
    pub object_generation: u32,
    pub monster_index: usize,
    pub monster_tag: FourCC,
    pub skelmodel_id: u64,
    pub death_kind: u32,
    pub is_gibbed: bool,
    pub impact_origin: [i32; 3],
    pub impact_speed: i32,
    pub from_behind: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct M3ExplosionVisualEvent {
    pub tick: u32,
    pub origin: [i32; 3],
    pub max_radius: i32,
    pub strength: i32,
    pub velocity_scale: i16,
    pub damage_type: i16,
}

#[derive(Debug, Clone, Default)]
pub struct M3ProjectileVisualEvents {
    pub blood_marks: Vec<M3BloodMark>,
    pub ground_stains: Vec<M3GroundStain>,
    pub sprite_contrails: Vec<M3SpriteContrailEvent>,
    pub lpgr_spawns: Vec<M3LpgrSpawnEvent>,
    pub dormant_projectiles: Vec<M3DormantProjectile>,
    pub death_events: Vec<M3DeathVisualEvent>,
    pub explosion_events: Vec<M3ExplosionVisualEvent>,
    pub(crate) total_ground_stains: usize,
    pub(crate) next_lpgr_spawn_id: u64,
    pub(crate) tain_holder: Option<usize>,
    pub(crate) touched_mesh_cells: std::collections::BTreeSet<usize>,
    pub(crate) mesh_height_epoch: u64,
}

impl M3ProjectileVisualEvents {
    pub fn push_death_event(&mut self, event: M3DeathVisualEvent) {
        self.death_events.push(event);
    }

    pub fn drain_death_events(&mut self) -> Vec<M3DeathVisualEvent> {
        std::mem::take(&mut self.death_events)
    }

    pub fn push_explosion_event(&mut self, event: M3ExplosionVisualEvent) {
        self.explosion_events.push(event);
    }

    pub fn drain_explosion_events(&mut self) -> Vec<M3ExplosionVisualEvent> {
        std::mem::take(&mut self.explosion_events)
    }
    pub(crate) fn emit_lpgr_spawn(
        &mut self,
        tick: u32,
        pos: [i32; 3],
        facing: u16,
        lpgr_tag: FourCC,
        unit_tag: Option<FourCC>,
        target_bounds: Option<M3LpgrTargetBounds>,
    ) {
        self.emit_lpgr_spawn_with_fade_out(
            tick,
            pos,
            facing,
            lpgr_tag,
            unit_tag,
            false,
            target_bounds,
        );
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn emit_lpgr_spawn_with_fade_out(
        &mut self,
        tick: u32,
        pos: [i32; 3],
        facing: u16,
        lpgr_tag: FourCC,
        unit_tag: Option<FourCC>,
        start_fade_out: bool,
        target_bounds: Option<M3LpgrTargetBounds>,
    ) {
        self.next_lpgr_spawn_id = self.next_lpgr_spawn_id.wrapping_add(1);
        self.lpgr_spawns.push(M3LpgrSpawnEvent {
            id: self.next_lpgr_spawn_id,
            tick,
            x: pos[0],
            y: pos[1],
            z: pos[2],
            facing,
            lpgr_tag,
            unit_tag,
            start_fade_out,
            target_bounds,
        });
    }
}

#[derive(Debug, Clone)]
pub struct M3LightningState {
    pub ligh_tag: FourCC,
    pub origin: [i32; 3],
    pub dest: [i32; 3],
    pub cp1: [i32; 3],
    pub cp2: [i32; 3],
    pub prev_tip: [i32; 3],
    pub cur_tip: [i32; 3],
    pub origin_object: Option<(usize, u32)>,
    pub target_object: Option<(usize, u32)>,
    pub age: i32,
    pub state_ticks: i32,
    pub travel_ticks: i32,
    pub state: i16,
}

#[derive(Debug, Clone)]
pub struct M3Projectile {
    pub def_tag: FourCC,
    pub object_index: usize,
    pub flags: u16,
    pub vx: i16,
    pub vy: i16,
    pub vz: i16,
    pub contrail_ticks: i16,
    pub contrail_count: i16,
    pub contrail_fraction: u16,
    pub lifespan: i16,
    pub delay: i16,
    pub weather_dud_fraction: u16,
    pub last_stain_pos: [i32; 2],
    pub alive: bool,
    pub owner_monster: Option<usize>,
    pub visual_owner: Option<(i16, FourCC)>,
    pub owner_team: i16,
    pub target_monster: Option<usize>,
    pub target_pos: Option<[i32; 3]>,
    pub guided_speed: i32,
    pub min_target_dist: i32,
    pub lightning: Option<M3LightningState>,
    pub(crate) orphaned_lightning: Vec<M3LightningState>,
}

pub fn pick_skan_animation_index(
    data: &M3Data,
    rng: &mut M3Rng,
    skmd_tag: Option<FourCC>,
    state_index: i16,
    current_anim: Option<u16>,
) -> Option<u16> {
    if state_index < 0 {
        return None;
    }
    let skmd_id = skmd_tag?;
    let skan_id = data.skmd_defs.get(&skmd_id)?.skan_tag?;
    let skan = data.skan_defs.get(&skan_id)?;
    let state = skan.states.get(state_index as usize)?;
    if let Some(cur) = current_anim
        && state.anims.iter().any(|a| a.anim_index == cur)
    {
        return Some(cur);
    }
    if state.total_weight == 0 || state.anims.is_empty() {
        return state.anims.first().map(|a| a.anim_index);
    }
    let mut pick = (u32::from(rng.draw(SITE_SKAN_ANIM)) % state.total_weight) as i32;
    for entry in &state.anims {
        pick -= i32::from(entry.weight);
        if pick < 0 {
            return Some(entry.anim_index);
        }
    }
    state.anims.last().map(|a| a.anim_index)
}

#[derive(Debug, Clone, Copy)]
pub struct ProjectileSpawn {
    pub x: i32,
    pub y: i32,
    pub z: i32,
    pub facing: u16,
    pub vx: i16,
    pub vy: i16,
    pub vz: i16,
}

#[derive(Debug, Clone, Copy)]
pub struct ProjectileGroupParams {
    pub flags: u32,
    pub origin: [i32; 3],
    pub speed: i32,
    pub vel: [i16; 3],
    pub owner_monster: Option<usize>,
    pub owner_object: Option<usize>,
    pub visual_owner: Option<(i16, FourCC)>,
}

pub(crate) const MAX_PROJECTILES: usize = 16_384;
const MAX_DETONATION_DEPTH: usize = 32;

fn alloc_projectile_slot(projectiles: &mut Vec<M3Projectile>, proj: M3Projectile) -> Option<usize> {
    if let Some(idx) = projectiles.iter().position(|p| !p.alive) {
        let mut orphaned = std::mem::take(&mut projectiles[idx].orphaned_lightning);
        if let Some(prev_bolt) = projectiles[idx].lightning.take() {
            orphaned.push(prev_bolt);
        }
        projectiles[idx] = proj;
        projectiles[idx].orphaned_lightning = orphaned;
        Some(idx)
    } else if projectiles.len() < MAX_PROJECTILES {
        let idx = projectiles.len();
        projectiles.push(proj);
        Some(idx)
    } else {
        None
    }
}

pub(crate) fn free_projectile_object(
    datum_ids: Option<&mut crate::setup::DatumIds>,
    objects: &mut [M3Object],
    obj_idx: usize,
) {
    crate::setup::delete_object_slot_opt(datum_ids, objects, obj_idx);
}

fn adopt_dormant_projectile_object(
    objects: &mut [M3Object],
    projectiles: &mut [M3Projectile],
    mut datum_ids: Option<&mut crate::setup::DatumIds>,
    dst_obj_idx: usize,
    proj_idx: usize,
    preserve_flag_mask: u32,
) {
    let tmp_obj_idx = projectiles[proj_idx].object_index;
    if dst_obj_idx != tmp_obj_idx {
        let mut woke = objects[tmp_obj_idx].clone();
        let old = &mut objects[dst_obj_idx];
        woke.identifier = old.identifier;
        woke.flags |= old.flags & preserve_flag_mask;
        woke.generation = old.generation;
        woke.skelmodel_id = old.skelmodel_id;
        woke.skmd_tag = old.skmd_tag;
        woke.is_skeletal = old.is_skeletal;
        woke.skmd_part = old.skmd_part;
        woke.attached_skmd_parts = std::mem::take(&mut old.attached_skmd_parts);
        woke.attached_skmds = std::mem::take(&mut old.attached_skmds);
        woke.txst_perm = old.txst_perm;
        woke.current_state = old.current_state;
        woke.current_anim = old.current_anim;
        woke.current_frame = old.current_frame;
        woke.prev_anim = old.prev_anim;
        woke.prev_frame = old.prev_frame;
        woke.anim_speed = old.anim_speed;
        woke.anim_accum = old.anim_accum;
        woke.blend_weight = old.blend_weight;
        woke.blend_duration = old.blend_duration;
        woke.anim_just_changed = old.anim_just_changed;
        woke.anim_finished = old.anim_finished;
        woke.owner_type = 3;
        woke.owner_index = Some(proj_idx);
        woke.dormant_proj_tag = None;
        woke.dormant_visual_owner = None;
        objects[dst_obj_idx] = woke;
        free_projectile_object(datum_ids.as_deref_mut(), objects, tmp_obj_idx);
    } else {
        let dst = &mut objects[dst_obj_idx];
        dst.owner_type = 3;
        dst.owner_index = Some(proj_idx);
        dst.dormant_proj_tag = None;
        dst.dormant_visual_owner = None;
    }
    if let Some(d) = datum_ids {
        d.object_grid.update_object(objects, dst_obj_idx);
    }
    projectiles[proj_idx].object_index = dst_obj_idx;
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn wake_dormant_projectile(
    data: &M3Data,
    rng: &mut M3Rng,
    objects: &mut Vec<M3Object>,
    projectiles: &mut Vec<M3Projectile>,
    obj_idx: usize,
    owner_team: i16,
    sound: Option<&mut crate::snapshot::M3SoundSink<'_>>,
    mut datum_ids: Option<&mut crate::setup::DatumIds>,
) -> Option<usize> {
    let old_ref = objects.get(obj_idx)?;
    let def_tag = old_ref.dormant_proj_tag?;
    let dormant_visual_owner = old_ref.dormant_visual_owner;
    let orig_pitch = old_ref.pitch;
    let orig_roll = old_ref.roll;
    let spawn = ProjectileSpawn {
        x: old_ref.x,
        y: old_ref.y,
        z: old_ref.z,
        facing: old_ref.facing,
        vx: old_ref.vx,
        vy: old_ref.vy,
        vz: old_ref.vz,
    };
    let pi = spawn_projectile_with_inherited_skmd(
        data,
        rng,
        objects,
        projectiles,
        def_tag,
        spawn,
        None,
        sound,
        datum_ids.as_deref_mut(),
    )?;
    adopt_dormant_projectile_object(objects, projectiles, datum_ids, obj_idx, pi, 0x0010_0400);
    objects[obj_idx].pitch = orig_pitch;
    objects[obj_idx].roll = orig_roll;
    projectiles[pi].owner_monster = None;
    projectiles[pi].visual_owner = dormant_visual_owner;
    projectiles[pi].owner_team = owner_team;
    Some(pi)
}

pub fn spawn_projectile(
    data: &M3Data,
    rng: &mut M3Rng,
    objects: &mut Vec<M3Object>,
    projectiles: &mut Vec<M3Projectile>,
    proj_tag: FourCC,
    spawn: ProjectileSpawn,
) -> Option<usize> {
    spawn_projectile_with_sound(data, rng, objects, projectiles, proj_tag, spawn, None)
}

pub fn spawn_projectile_with_sound(
    data: &M3Data,
    rng: &mut M3Rng,
    objects: &mut Vec<M3Object>,
    projectiles: &mut Vec<M3Projectile>,
    proj_tag: FourCC,
    spawn: ProjectileSpawn,
    sound: Option<&mut crate::snapshot::M3SoundSink<'_>>,
) -> Option<usize> {
    spawn_projectile_with_inherited_skmd(
        data,
        rng,
        objects,
        projectiles,
        proj_tag,
        spawn,
        None,
        sound,
        None,
    )
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn spawn_projectile_with_id(
    data: &M3Data,
    rng: &mut M3Rng,
    objects: &mut Vec<M3Object>,
    projectiles: &mut Vec<M3Projectile>,
    proj_tag: FourCC,
    spawn: ProjectileSpawn,
    sound: Option<&mut crate::snapshot::M3SoundSink<'_>>,
    datum_ids: Option<&mut crate::setup::DatumIds>,
) -> Option<usize> {
    spawn_projectile_with_inherited_skmd(
        data,
        rng,
        objects,
        projectiles,
        proj_tag,
        spawn,
        None,
        sound,
        datum_ids,
    )
}

struct InheritedSkmd {
    tag: FourCC,
    skelmodel_id: u64,
    skmd_part: u16,
    txst_perm: u16,
    attached_skmd_parts: crate::setup::AttachedSkmdParts,
    attached_skmds: Vec<crate::setup::AttachedSkmd>,
    root_used: bool,
    attached_used: Vec<bool>,
    current_state: i16,
    current_anim: Option<u16>,
    current_frame: i16,
    prev_anim: Option<u16>,
    prev_frame: i16,
    anim_speed: i32,
    anim_accum: i32,
    blend_weight: f32,
    blend_duration: f32,
}

impl InheritedSkmd {
    fn from_object(data: &M3Data, so: &M3Object) -> Option<Self> {
        let tag = so.skmd_tag?;
        let attached_len = data
            .skmd_defs
            .get(&tag)
            .and_then(|s| s.part_attached_skmds.get(usize::from(so.skmd_part)))
            .map_or(so.attached_skmd_parts.len(), Vec::len);
        Some(Self {
            tag,
            skelmodel_id: so.skelmodel_id,
            skmd_part: so.skmd_part,
            txst_perm: so.txst_perm,
            attached_skmd_parts: so.attached_skmd_parts.clone(),
            attached_skmds: so.attached_skmds.clone(),
            root_used: false,
            attached_used: vec![false; attached_len],
            current_state: so.current_state,
            current_anim: so.current_anim,
            current_frame: so.current_frame,
            prev_anim: so.prev_anim,
            prev_frame: so.prev_frame,
            anim_speed: so.anim_speed,
            anim_accum: so.anim_accum,
            blend_weight: so.blend_weight,
            blend_duration: so.blend_duration,
        })
    }
}

pub fn spawn_projectile_inherited_attachment(
    data: &M3Data,
    rng: &mut M3Rng,
    objects: &mut Vec<M3Object>,
    projectiles: &mut Vec<M3Projectile>,
    proj_tag: FourCC,
    spawn: ProjectileSpawn,
    inherited_part: u16,
) -> Option<usize> {
    spawn_projectile_inherited_attachment_with_id(
        data,
        rng,
        objects,
        projectiles,
        proj_tag,
        spawn,
        Some(inherited_part),
        None,
    )
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn spawn_projectile_inherited_attachment_with_id(
    data: &M3Data,
    rng: &mut M3Rng,
    objects: &mut Vec<M3Object>,
    projectiles: &mut Vec<M3Projectile>,
    proj_tag: FourCC,
    spawn: ProjectileSpawn,
    inherited_part: Option<u16>,
    datum_ids: Option<&mut crate::setup::DatumIds>,
) -> Option<usize> {
    let mut inherited = inherited_part.and_then(|part| {
        data.proj_defs
            .get(&proj_tag)
            .and_then(|pd| pd.tag.skmd_tag)
            .map(|tag| InheritedSkmd {
                tag,
                skelmodel_id: 0,
                skmd_part: part,
                txst_perm: 0,
                attached_skmd_parts: crate::setup::AttachedSkmdParts::new(),
                attached_skmds: Vec::new(),
                root_used: false,
                attached_used: Vec::new(),
                current_state: -1,
                current_anim: None,
                current_frame: 0,
                prev_anim: None,
                prev_frame: -1,
                anim_speed: 0x10000,
                anim_accum: 0,
                blend_weight: 0.0,
                blend_duration: 0.1,
            })
    });
    spawn_projectile_with_inherited_skmd(
        data,
        rng,
        objects,
        projectiles,
        proj_tag,
        spawn,
        inherited.as_mut(),
        None,
        datum_ids,
    )
}

#[allow(clippy::too_many_arguments)]
fn spawn_projectile_with_inherited_skmd(
    data: &M3Data,
    rng: &mut M3Rng,
    objects: &mut Vec<M3Object>,
    projectiles: &mut Vec<M3Projectile>,
    proj_tag: FourCC,
    spawn: ProjectileSpawn,
    inherited_skmd: Option<&mut InheritedSkmd>,
    sound: Option<&mut crate::snapshot::M3SoundSink<'_>>,
    mut datum_ids: Option<&mut crate::setup::DatumIds>,
) -> Option<usize> {
    let ProjectileSpawn {
        x,
        y,
        mut z,
        facing,
        mut vx,
        mut vy,
        mut vz,
    } = spawn;
    let proj = data.proj_defs.get(&proj_tag)?;
    if projectiles.len() >= MAX_PROJECTILES && !projectiles.iter().any(|p| !p.alive) {
        return None;
    }
    if objects.len() >= crate::setup::MAX_OBJECTS && !objects.iter().any(|o| o.identifier == 0) {
        return None;
    }
    let def_flags = proj.tag.flags;

    if (def_flags & 0x10000) != 0 {
        let cell = mesh_cell(&data.mesh.mesh, x >> 9, y >> 9);
        if (cell.flags & 0x1800) != 0 {
            let media_z = get_mesh_height(&data.mesh.mesh, x, y, MeshHeightMode::Media);
            if media_z > z {
                return None;
            }
        }
    }

    let obj_def = proj.tag.object_tag.and_then(|id| data.object_defs.get(&id));
    let scale = if let Some(od) = obj_def {
        let delta = if od.scale_range > 0 {
            rng.draw_scaled(SITE_PROJ_SCALE, i32::from(od.scale_range)) as i16
        } else {
            0
        };
        od.scale.wrapping_add(delta)
    } else {
        0
    };

    let vel_min = proj.i16_at(0x20);
    let vel_range = proj.i16_at(0x22);
    let vel_scale = i32::from(vel_min)
        + if vel_range > 0 {
            rng.draw_scaled(SITE_PROJ_VEL, i32::from(vel_range))
        } else {
            0
        };
    vx = ((i32::from(vx) * vel_scale) >> 8) as i16;
    vy = ((i32::from(vy) * vel_scale) >> 8) as i16;
    vz = ((i32::from(vz) * vel_scale) >> 8) as i16;

    let jitter_raw = proj.u16_at(0x24);
    if jitter_raw != 0 {
        let jitter = jitter_raw as i16;
        if jitter > 0 {
            let span = i32::from(jitter) * 2 + 1;
            let dx = rng.draw_scaled(SITE_PROJ_JITTER_X, span) - i32::from(jitter);
            let dy = rng.draw_scaled(SITE_PROJ_JITTER_Y, span) - i32::from(jitter);
            let dz = rng.draw_scaled(SITE_PROJ_JITTER_Z, span) - i32::from(jitter);
            vx = vx.wrapping_add(dx as i16);
            vy = vy.wrapping_add(dy as i16);
            vz = vz.wrapping_add(dz as i16);
        }
    }

    if (def_flags & 0x40) != 0 {
        vx = vx.wrapping_add(data.wind_velocity[0]);
        vy = vy.wrapping_add(data.wind_velocity[1]);
        vz = vz.wrapping_add(data.wind_velocity[2]);
    }

    if (def_flags & 0x200000) != 0 {
        let cell = mesh_cell(&data.mesh.mesh, x >> 9, y >> 9);
        z = i32::from(cell.media_height);
    }

    let matched_inherited = inherited_skmd.and_then(|inh| {
        if !inh.root_used && proj.tag.skmd_tag == Some(inh.tag) {
            inh.root_used = true;
            return Some((inh.skmd_part, &*inh));
        }
        let p_skmd = proj.tag.skmd_tag?;
        let attached_idx = data
            .skmd_defs
            .get(&inh.tag)
            .and_then(|s| s.part_attached_skmds.get(usize::from(inh.skmd_part)))
            .and_then(|attached| {
                attached.iter().enumerate().position(|(i, &c)| {
                    c == p_skmd && !inh.attached_used.get(i).copied().unwrap_or(false)
                })
            })?;
        if let Some(used) = inh.attached_used.get_mut(attached_idx) {
            *used = true;
        }
        let child_part = inh
            .attached_skmd_parts
            .get(attached_idx)
            .copied()
            .unwrap_or(0);
        Some((child_part, &*inh))
    });
    let (skmd_part, txst_perm, attached_skmd_parts) = match &matched_inherited {
        Some((part, inh)) => (*part, inh.txst_perm, inh.attached_skmd_parts.clone()),
        None => draw_skelmodel_instance(data, rng, proj.tag.skmd_tag, None),
    };
    let matched_inherited = matched_inherited.map(|(_, inh)| inh);
    let radius = if let Some(od) = obj_def {
        let delta = if od.radius_range > 0 {
            rng.draw_scaled(crate::setup::SITE_OBJECT_RADIUS, i32::from(od.radius_range)) as i16
        } else {
            0
        };
        od.radius.wrapping_add(delta)
    } else {
        0
    };

    let lifespan_min = proj.i16_at(0x50);
    let lifespan_range = proj.i16_at(0x52);
    let lifespan = lifespan_min.wrapping_add(if lifespan_range > 0 {
        rng.draw_scaled(SITE_PROJ_LIFESPAN, i32::from(lifespan_range)) as i16
    } else {
        0
    });

    let delay_min = proj.i16_at(0x84);
    let delay_range = proj.i16_at(0x86);
    let delay = delay_min.wrapping_add(if delay_range > 0 {
        rng.draw_scaled(SITE_PROJ_DELAY, i32::from(delay_range)) as i16
    } else {
        0
    });

    let mut obj_flags = 0u32;
    if (def_flags & 0x40000) != 0 {
        obj_flags |= 0x2000;
    }
    if (def_flags & 0x100000) != 0 {
        obj_flags |= OBJ_FLAG_FLOATS;
    }
    if (def_flags & 0x200000) != 0 {
        obj_flags |= 0x4000;
    }
    if (def_flags & 0x8000) != 0 {
        obj_flags &= !(OBJ_FLAG_IN_MEDIA | OBJ_FLAG_SUBMERGED);
    }
    obj_flags &= !(OBJ_FLAG_AT_REST | 0x10);

    let anim_speed_range = proj.i16_at(0x4e);
    if anim_speed_range > 0 {
        let _ = rng.draw_scaled(SITE_PROJ_ANIM_SPEED, i32::from(anim_speed_range));
    }

    let anim_state = proj.i16_at(0x08);
    let proj_skan_id = proj
        .tag
        .skmd_tag
        .and_then(|id| data.skmd_defs.get(&id))
        .and_then(|s| s.skan_tag);
    let effective_anim_state = if anim_state >= 0
        && proj_skan_id
            .and_then(|id| data.skan_meta.get(&id))
            .and_then(|m| m.state_flags.get(anim_state as usize))
            .is_some_and(|&f| (f & 1) != 0)
    {
        -1
    } else {
        anim_state
    };
    let inherited_same_skmd = matched_inherited
        .as_ref()
        .filter(|inh| proj.tag.skmd_tag == Some(inh.tag));
    let keep_inherited_anim = inherited_same_skmd.is_some_and(|inh| {
        if anim_state < 0 {
            return true;
        }
        let Some(cur) = inh.current_anim else {
            return false;
        };
        let Some(skan) = proj_skan_id.and_then(|id| data.skan_defs.get(&id)) else {
            return false;
        };
        let frame_count = skan
            .animations
            .get(usize::from(cur))
            .map_or(0, |a| i32::from(a.frame_count));
        if i32::from(inh.current_frame) >= frame_count - 1 {
            return false;
        }
        skan.states
            .get(anim_state as usize)
            .is_some_and(|st| st.anims.iter().any(|a| a.anim_index == cur))
    });
    let (
        current_state,
        current_anim,
        current_frame,
        prev_anim,
        prev_frame,
        anim_speed,
        anim_accum,
        blend_weight,
        blend_duration,
    ) = if let Some(inh) = inherited_same_skmd
        && keep_inherited_anim
    {
        (
            if anim_state < 0 {
                inh.current_state
            } else {
                effective_anim_state
            },
            inh.current_anim,
            inh.current_frame,
            inh.prev_anim,
            inh.prev_frame,
            inh.anim_speed,
            inh.anim_accum,
            inh.blend_weight,
            inh.blend_duration,
        )
    } else if let Some(inh) = &matched_inherited
        && anim_state < 0
    {
        (
            inh.current_state,
            inh.current_anim,
            inh.current_frame,
            inh.prev_anim,
            inh.prev_frame,
            inh.anim_speed,
            inh.anim_accum,
            inh.blend_weight,
            inh.blend_duration,
        )
    } else {
        let ca = pick_skan_animation_index(data, rng, proj.tag.skmd_tag, anim_state, None);
        (effective_anim_state, ca, 0, None, -1, 0x10000, 0, 0.0, 0.1)
    };

    if delay != 0 {
        obj_flags |= OBJ_FLAG_INACTIVE;
    }
    if (def_flags & 0x800) != 0 && (rng.draw(SITE_PROJ_FLAG_20000) & 1) != 0 {
        obj_flags |= 0x20000;
    }
    if (def_flags & 0x4000) != 0 {
        obj_flags |= OBJ_FLAG_NO_OBJ_COLLISION;
    }

    let ground_z = get_mesh_height(&data.mesh.mesh, x, y, MeshHeightMode::Physical);
    let hover_height = if obj_def.is_some_and(|d| (d.flags & OBJE_FLAG_FOLLOWS_GROUND) != 0) {
        let surf_z = get_mesh_height(&data.mesh.mesh, x, y, MeshHeightMode::Surface);
        (z - surf_z) as i16
    } else {
        0
    };
    let (col_radius, min_z, max_z) = skmd_scaled_bounds(data, proj.tag.skmd_tag, skmd_part, scale);

    if (def_flags & 0x8000) == 0 {
        let cell = crate::physics::mesh_cell(&data.mesh.mesh, x >> 9, y >> 9);
        if z < i32::from(cell.media_height) && (cell.flags & 0x1800) != 0 {
            let px = ((x >> 6) << 6) + 0x20;
            let py = ((y >> 6) << 6) + 0x20;
            let phys = get_mesh_height(&data.mesh.mesh, px, py, MeshHeightMode::Physical);
            let media = get_mesh_height(&data.mesh.mesh, px, py, MeshHeightMode::Media);
            if phys < media {
                obj_flags |= OBJ_FLAG_IN_MEDIA;
                if z + i32::from(max_z) < i32::from(cell.media_height) {
                    obj_flags |= OBJ_FLAG_SUBMERGED;
                }
            }
        }
    }

    let (skelmodel_id, attached_skmds) = match inherited_same_skmd {
        Some(inh) if inh.skelmodel_id != 0 => (inh.skelmodel_id, inh.attached_skmds.clone()),
        _ => (
            0,
            crate::setup::build_initial_attached_skmds(
                data,
                proj.tag.skmd_tag,
                skmd_part,
                &attached_skmd_parts,
            ),
        ),
    };
    let is_skeletal = proj
        .tag
        .skmd_tag
        .is_some_and(|id| data.skmd_defs.contains_key(&id));
    let initial_pitch = if (def_flags & crate::data::PROJ_FLAG_ALIGN_VELOCITY) != 0
        && (vx != 0 || vy != 0 || vz != 0)
    {
        let vx_i = i32::from(vx);
        let vy_i = i32::from(vy);
        let vz_i = i32::from(vz);
        let horiz = crate::physics::isqrt(
            vx_i.wrapping_mul(vx_i)
                .wrapping_add(vy_i.wrapping_mul(vy_i)),
        );
        crate::physics::m3_arctangent(horiz, vz_i) as i16
    } else {
        0
    };
    let cell_order = crate::setup::alloc_cell_order_opt(datum_ids.as_deref_mut(), objects);
    let object_index = crate::setup::alloc_object_slot_opt(
        objects,
        datum_ids.as_deref_mut(),
        M3Object {
            object_tag: proj.tag.object_tag,
            skmd_tag: proj.tag.skmd_tag,
            is_skeletal,
            x,
            y,
            z,
            vx,
            vy,
            vz,
            height_above_mesh: (z - ground_z) as i16,
            facing,
            pitch: initial_pitch,
            roll: 0,
            scale,
            radius,
            vitality: radius,
            max_vitality: radius,
            col_radius,
            min_z,
            max_z,
            hover_height,
            fade_counter: -1,
            owner_object: None,
            attached_object: None,
            identifier: 0,
            owner_type: 3,
            owner_index: None,
            dormant_proj_tag: None,
            dormant_visual_owner: None,
            active_proj_tag: Some(proj_tag),
            scenery_tag: None,
            scenery_impassable: false,
            animating_scenery: false,
            sway: false,
            skmd_part,
            attached_skmds,
            attached_skmd_parts,
            txst_perm,
            flags: obj_flags,
            activation_flags: 0,
            current_state,
            current_anim,
            current_frame,
            prev_anim,
            prev_frame,
            anim_speed,
            anim_accum,
            blend_weight,
            blend_duration,
            anim_just_changed: true,
            anim_finished: false,
            anim_origin: [x, y, z],
            anim_prev_facing: facing,
            cell_order,
            generation: 1,
            skelmodel_id,
            artifact_charges: -1,
        },
    );

    let guided_speed = if (def_flags & crate::data::PROJ_FLAG_GUIDED) != 0 {
        crate::physics::isqrt(
            i32::from(vx)
                .wrapping_mul(i32::from(vx))
                .wrapping_add(i32::from(vy).wrapping_mul(i32::from(vy))),
        )
    } else {
        0
    };
    let initial_rt_flags = if (def_flags & crate::data::PROJ_FLAG_SNAP_TO_TARGET) != 0 {
        0x1
    } else {
        0
    };

    let Some(proj_idx) = alloc_projectile_slot(
        projectiles,
        M3Projectile {
            def_tag: proj_tag,
            object_index,
            flags: initial_rt_flags,
            vx,
            vy,
            vz,
            contrail_ticks: 0,
            contrail_count: 0,
            contrail_fraction: proj.u16_at(0x54),
            lifespan,
            delay,
            weather_dud_fraction: data.weather_dud_fraction(x, y),
            last_stain_pos: [x, y],
            alive: true,
            owner_monster: None,
            visual_owner: None,
            owner_team: -1,
            target_monster: None,
            target_pos: None,
            guided_speed,
            min_target_dist: -1,
            lightning: None,
            orphaned_lightning: Vec::new(),
        },
    ) else {
        free_projectile_object(datum_ids, objects, object_index);
        return None;
    };
    objects[object_index].owner_index = Some(proj_idx);
    if let Some(flight_sound) = proj.tag.flight_sound
        && let Some(sink) = sound
    {
        sink.emit(flight_sound, Some([x, y, z]));
    }
    Some(proj_idx)
}

#[allow(clippy::too_many_arguments)]
pub fn spawn_projectile_group(
    data: &M3Data,
    rng: &mut M3Rng,
    objects: &mut Vec<M3Object>,
    projectiles: &mut Vec<M3Projectile>,
    prgr_tag: FourCC,
    src_obj_index: usize,
) {
    let o = &objects[src_obj_index];
    let params = ProjectileGroupParams {
        flags: 0x200,
        origin: [o.x, o.y, o.z],
        speed: 0,
        vel: [0, 0, 0],
        owner_monster: None,
        owner_object: None,
        visual_owner: None,
    };
    spawn_projectile_group_with_params(
        data,
        rng,
        objects,
        projectiles,
        prgr_tag,
        src_obj_index,
        params,
    );
}

#[allow(clippy::too_many_arguments)]
pub fn spawn_projectile_group_with_params(
    data: &M3Data,
    rng: &mut M3Rng,
    objects: &mut Vec<M3Object>,
    projectiles: &mut Vec<M3Projectile>,
    prgr_tag: FourCC,
    src_obj_index: usize,
    params: ProjectileGroupParams,
) {
    spawn_projectile_group_with_params_and_sound(
        data,
        rng,
        objects,
        projectiles,
        prgr_tag,
        src_obj_index,
        params,
        None,
        None,
    );
}

#[allow(clippy::too_many_arguments)]
fn spawn_projectile_group_part(
    data: &M3Data,
    rng: &mut M3Rng,
    objects: &mut Vec<M3Object>,
    projectiles: &mut Vec<M3Projectile>,
    src_obj_index: usize,
    params: ProjectileGroupParams,
    proj_tag: FourCC,
    min_z: i16,
    z_range: i16,
    part_flags: u32,
    inherited_skmd: Option<&mut InheritedSkmd>,
    sound: Option<&mut crate::snapshot::M3SoundSink<'_>>,
    mut datum_ids: Option<&mut crate::setup::DatumIds>,
) -> Option<usize> {
    let (
        src_x,
        src_y,
        src_z,
        src_facing,
        src_pitch,
        src_roll,
        src_col_radius,
        src_min_z,
        src_max_z,
    ) = {
        let o = &objects[src_obj_index];
        (
            o.x,
            o.y,
            o.z,
            o.facing,
            o.pitch,
            o.roll,
            i32::from(o.col_radius),
            i32::from(o.min_z),
            i32::from(o.max_z),
        )
    };
    let (resolved_owner_monster, resolved_owner_object) =
        if params.owner_monster.is_some() || params.owner_object.is_some() {
            (params.owner_monster, params.owner_object)
        } else if objects[src_obj_index].owner_type == 2 {
            (objects[src_obj_index].owner_index, Some(src_obj_index))
        } else {
            (None, None)
        };
    let bottom_z = src_z + src_min_z;
    let height = src_max_z - src_min_z;

    let z_frac = i32::from(min_z)
        + if z_range > 0 {
            rng.draw_scaled(SITE_PRGR_PART_Z, i32::from(z_range))
        } else {
            0
        };
    let (px, py, mut pz) = if (params.flags & 0x2) != 0 {
        (params.origin[0], params.origin[1], params.origin[2])
    } else if part_flags & 1 != 0 {
        (src_x, src_y, src_z)
    } else {
        let diameter = src_col_radius * 2;
        let dx = if diameter > 0 {
            rng.draw_scaled(SITE_PRGR_PART_DX, diameter) - src_col_radius
        } else {
            0
        };
        let dy = if diameter > 0 {
            rng.draw_scaled(SITE_PRGR_PART_DY, diameter) - src_col_radius
        } else {
            0
        };
        let z = bottom_z + src_min_z + ((z_frac * height) >> 8);
        (src_x + dx, src_y + dy, z)
    };

    if (params.flags & 0x2) == 0 && (part_flags & 0x2) != 0 {
        pz = get_mesh_height(&data.mesh.mesh, px, py, MeshHeightMode::Surface);
    }

    let [vx, vy, vz] = if (params.flags & 0x1) != 0 {
        params.vel
    } else {
        line_segment_to_vector([px, py, pz], params.origin, params.speed)
    };

    let proj_tag = if (params.flags & 0x4) != 0
        && data
            .proj_defs
            .get(&proj_tag)
            .is_some_and(|p| (p.tag.flags & 0x2100) == 0)
    {
        FourCC(*b"indc")
    } else {
        proj_tag
    };

    let mut auto_target_monster: Option<usize> = None;
    let mut auto_target_obj: Option<usize> = None;
    let mut snap_pos = [px, py, pz];
    if let Some(pdef) = data.proj_defs.get(&proj_tag) {
        if (pdef.tag.flags & crate::data::PROJ_FLAG_AUTO_TARGET) != 0 {
            let (tmi, toi) = find_auto_target_monster(data, objects, snap_pos, pdef.i16_at(0x8c))?;
            auto_target_monster = Some(tmi);
            auto_target_obj = Some(toi);
        }
        if (pdef.tag.flags & crate::data::PROJ_FLAG_SNAP_TO_TARGET) != 0
            && let Some(toi) = auto_target_obj
        {
            let to = &objects[toi];
            snap_pos = [
                to.x,
                to.y,
                to.z + ((i32::from(to.min_z) + i32::from(to.max_z)) >> 1),
            ];
        }
    }

    if let Some(pidx) = spawn_projectile_with_inherited_skmd(
        data,
        rng,
        objects,
        projectiles,
        proj_tag,
        ProjectileSpawn {
            x: snap_pos[0],
            y: snap_pos[1],
            z: snap_pos[2],
            facing: src_facing,
            vx,
            vy,
            vz,
        },
        inherited_skmd,
        sound,
        datum_ids.as_deref_mut(),
    ) {
        let p_obj = projectiles[pidx].object_index;
        objects[p_obj].pitch = src_pitch;
        objects[p_obj].roll = src_roll;
        projectiles[pidx].owner_monster = resolved_owner_monster;
        if params.visual_owner.is_some() {
            projectiles[pidx].visual_owner = params.visual_owner;
        }
        objects[p_obj].owner_object = resolved_owner_object;
        if (params.flags & 0x4) != 0 {
            projectiles[pidx].flags |= 0x6;
        }
        if (params.flags & 0x8) != 0 {
            projectiles[pidx].flags |= 0x8;
        }
        if (params.flags & 0x10) != 0 {
            projectiles[pidx].flags |= 0x2;
        }
        if (params.flags & 0x20) != 0
            && data
                .proj_defs
                .get(&proj_tag)
                .is_some_and(|p| matches!(p.i16_at(0x32), 8 | 9))
        {
            projectiles[pidx].flags |= 0x1;
        }
        if (params.flags & 0x400) != 0 {
            projectiles[pidx].flags |= 0x40;
            objects[p_obj].fade_counter = 0;
        }
        if let Some(tmi) = auto_target_monster {
            projectiles[pidx].target_monster = Some(tmi);
        }
        if let Some(pdef) = data.proj_defs.get(&proj_tag) {
            if (pdef.tag.flags & crate::data::PROJ_FLAG_MARK_TARGET) != 0
                && let Some(toi) = auto_target_obj
            {
                objects[toi].flags |= 0x0200_0000;
            }
            if (pdef.tag.flags & crate::data::PROJ_FLAG_LIGHTNING) != 0 {
                let dest = auto_target_obj.map_or(snap_pos, |toi| {
                    let to = &objects[toi];
                    [
                        to.x,
                        to.y,
                        to.z + ((i32::from(to.min_z) + i32::from(to.max_z)) >> 1),
                    ]
                });
                if !init_projectile_lightning(
                    data,
                    rng,
                    objects,
                    projectiles,
                    pidx,
                    resolved_owner_object,
                    auto_target_obj,
                    dest,
                ) {
                    projectiles[pidx].alive = false;
                    free_projectile_object(datum_ids, objects, p_obj);
                    return None;
                }
            }
        }
        return Some(pidx);
    }
    None
}

#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct DetonationOpts {
    pub passed_origin: Option<[i32; 3]>,
    pub keep: bool,
    pub hit_monster: Option<usize>,
    pub hit_object: Option<usize>,
}

pub(crate) fn emit_immediate_proj_lpgr(
    tick: u32,
    data: &M3Data,
    objects: &[M3Object],
    monsters: &[M3Monster],
    projectiles: &[M3Projectile],
    pidx: usize,
    visual_events: Option<&mut M3ProjectileVisualEvents>,
) {
    let Some(events) = visual_events else {
        return;
    };
    let proj = &projectiles[pidx];
    let Some(lpgr_tag) = data
        .proj_defs
        .get(&proj.def_tag)
        .and_then(|d| d.tag.local_proj_group)
    else {
        return;
    };
    let po = &objects[proj.object_index];
    let unit_tag = proj.visual_owner.map(|(_, ut)| ut).or_else(|| {
        proj.owner_monster
            .and_then(|mi| monsters.get(mi))
            .map(|m| m.unit_tag)
    });
    events.emit_lpgr_spawn_with_fade_out(
        tick,
        [po.x, po.y, po.z],
        po.facing,
        lpgr_tag,
        unit_tag,
        true,
        Some(M3LpgrTargetBounds {
            origin: [po.x, po.y, po.z],
            radius: po.col_radius,
            min_z: po.min_z,
            max_z: po.max_z,
        }),
    );
}

fn detonate_if_immediate_depth(ctx: &mut M3SimCtx<'_>, pidx: usize, depth: usize) {
    let p_flags = ctx
        .data
        .proj_defs
        .get(&ctx.projectiles[pidx].def_tag)
        .map_or(0, |d| d.tag.flags);
    if (p_flags & 0x8000_2000) == 0 {
        return;
    }
    emit_immediate_proj_lpgr(
        ctx.tick,
        ctx.data,
        ctx.objects,
        ctx.monsters,
        ctx.projectiles,
        pidx,
        ctx.visual_events.as_deref_mut(),
    );
    let hit_monster = ctx.projectiles[pidx].target_monster;
    let hit_object = hit_monster.and_then(|mi| ctx.monsters.get(mi).map(|m| m.object_index));
    if (p_flags & 0x8000_0000) != 0 || hit_monster.is_some() {
        detonate_projectile_depth(
            ctx,
            pidx,
            0,
            DetonationOpts {
                hit_monster,
                hit_object,
                ..DetonationOpts::default()
            },
            depth,
        );
    }
    if ctx.projectiles[pidx].alive {
        let p_obj = ctx.projectiles[pidx].object_index;
        ctx.projectiles[pidx].alive = false;
        free_projectile_object(ctx.datum_ids.as_deref_mut(), ctx.objects, p_obj);
    }
}

fn animate_and_process_skan_events(ctx: &mut M3SimCtx<'_>, obj_idx: usize) {
    let mut skan_events = Vec::new();
    crate::monsters::animate_object_with_events_and_sound(
        ctx.data,
        ctx.rng,
        &mut ctx.objects[obj_idx],
        &mut skan_events,
        ctx.sound.as_mut(),
    );
    if !skan_events.is_empty() {
        let parent_visual_owner = (ctx.objects[obj_idx].owner_type == 3)
            .then_some(ctx.objects[obj_idx].owner_index)
            .flatten()
            .and_then(|pi| ctx.projectiles.get(pi))
            .and_then(|p| {
                p.visual_owner.or_else(|| {
                    p.owner_monster
                        .and_then(|mi| ctx.monsters.get(mi))
                        .map(|m| (m.team, m.unit_tag))
                })
            });
        let spawned = crate::monsters::spawn_skan_event_projectiles_with_id(
            ctx.data,
            ctx.rng,
            ctx.objects,
            ctx.projectiles,
            obj_idx,
            &skan_events,
            ctx.datum_ids.as_deref_mut(),
        );
        for pidx in spawned {
            if ctx.projectiles[pidx].visual_owner.is_none() {
                ctx.projectiles[pidx].visual_owner = parent_visual_owner;
            }
            detonate_if_immediate_depth(ctx, pidx, 0);
        }
    }
}

pub(crate) fn spawn_projectile_group_ctx(
    ctx: &mut M3SimCtx<'_>,
    prgr_tag: FourCC,
    src_obj_index: usize,
    params: ProjectileGroupParams,
) {
    spawn_projectile_group_depth(ctx, prgr_tag, src_obj_index, params, 0);
}

fn spawn_projectile_group_depth(
    ctx: &mut M3SimCtx<'_>,
    prgr_tag: FourCC,
    src_obj_index: usize,
    params: ProjectileGroupParams,
    depth: usize,
) {
    if depth >= MAX_DETONATION_DEPTH {
        return;
    }
    let Some(prgr) = ctx.data.prgr_defs.get(&prgr_tag) else {
        return;
    };
    let (src_x, src_y, src_z) = {
        let o = &ctx.objects[src_obj_index];
        (o.x, o.y, o.z)
    };
    if (params.flags & 0x10) == 0 {
        if let Some(meef_tag) = prgr.mesh_effect
            && let Some(effects) = ctx.mesh_effects.as_deref_mut()
        {
            crate::physics::new_mesh_effect(ctx.data, effects, meef_tag, src_x, src_y);
        }
        if let Some(soun) = prgr.sound
            && let Some(sink) = ctx.sound.as_mut()
        {
            let pos = if (params.flags & 0x2) != 0 {
                params.origin
            } else {
                [src_x, src_y, src_z]
            };
            sink.emit(soun, Some(pos));
        }
        if let Some(lpgr_tag) = prgr.local_group
            && let Some(events) = ctx.visual_events.as_deref_mut()
        {
            let obj = &ctx.objects[src_obj_index];
            let surface_z = crate::physics::get_mesh_height(
                &ctx.data.mesh.mesh,
                obj.x,
                obj.y,
                crate::physics::MeshHeightMode::Physical,
            );
            let dz_abs = (obj.z - surface_z).abs();
            let z_adj = if dz_abs > i32::from(obj.max_z) {
                (i32::from(obj.min_z) + i32::from(obj.max_z)) / 2
            } else {
                i32::from(obj.min_z) + dz_abs + 25
            };
            let unit_tag = params
                .owner_monster
                .or_else(|| (obj.owner_type == 2).then_some(obj.owner_index).flatten())
                .and_then(|mi| ctx.monsters.get(mi))
                .map(|m| m.unit_tag);
            events.emit_lpgr_spawn(
                ctx.tick,
                [obj.x, obj.y, obj.z.wrapping_add(z_adj)],
                obj.facing,
                lpgr_tag,
                unit_tag,
                Some(M3LpgrTargetBounds {
                    origin: [obj.x, obj.y, obj.z],
                    radius: obj.col_radius,
                    min_z: obj.min_z,
                    max_z: obj.max_z,
                }),
            );
        }
    }

    let mut inherited_skmd = if (params.flags & 0x200) != 0 {
        InheritedSkmd::from_object(ctx.data, &ctx.objects[src_obj_index])
    } else {
        None
    };

    for part in &prgr.parts {
        let (count_min, count_range) = part.count();
        let extra = if count_range > 0 {
            ctx.rng.draw_scaled(SITE_PRGR_COUNT, i32::from(count_range))
        } else {
            0
        };
        let total = i32::from(count_min) + extra;
        if total <= 0 {
            continue;
        }
        let threshold = part.threshold();
        let (min_z, z_range) = part.height();
        let part_flags = part.flags();
        let Some(proj_tag) = part.projectile else {
            continue;
        };

        for _ in 0..total {
            if ctx.rng.draw(SITE_PRGR_APPEAR) > threshold {
                continue;
            }
            if (params.flags & 0x100) != 0
                && ctx
                    .data
                    .proj_defs
                    .get(&proj_tag)
                    .is_some_and(|p| (p.tag.flags & 0x8000) != 0)
            {
                continue;
            }
            if let Some(pidx) = spawn_projectile_group_part(
                ctx.data,
                ctx.rng,
                ctx.objects,
                ctx.projectiles,
                src_obj_index,
                params,
                proj_tag,
                min_z,
                z_range,
                part_flags,
                inherited_skmd.as_mut(),
                ctx.sound.as_mut(),
                ctx.datum_ids.as_deref_mut(),
            ) {
                detonate_if_immediate_depth(ctx, pidx, depth + 1);
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub fn spawn_projectile_group_with_params_and_sound(
    data: &M3Data,
    rng: &mut M3Rng,
    objects: &mut Vec<M3Object>,
    projectiles: &mut Vec<M3Projectile>,
    prgr_tag: FourCC,
    src_obj_index: usize,
    params: ProjectileGroupParams,
    sound: Option<&mut crate::snapshot::M3SoundSink<'_>>,
    mesh_effects: Option<&mut Vec<Option<crate::physics::M3MeshEffect>>>,
) {
    spawn_projectile_group_with_params_and_sound_id(
        data,
        rng,
        objects,
        projectiles,
        prgr_tag,
        src_obj_index,
        params,
        sound,
        mesh_effects,
        None,
    );
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn spawn_projectile_group_with_params_and_sound_id(
    data: &M3Data,
    rng: &mut M3Rng,
    objects: &mut Vec<M3Object>,
    projectiles: &mut Vec<M3Projectile>,
    prgr_tag: FourCC,
    src_obj_index: usize,
    params: ProjectileGroupParams,
    mut sound: Option<&mut crate::snapshot::M3SoundSink<'_>>,
    mesh_effects: Option<&mut Vec<Option<crate::physics::M3MeshEffect>>>,
    mut datum_ids: Option<&mut crate::setup::DatumIds>,
) {
    let Some(prgr) = data.prgr_defs.get(&prgr_tag) else {
        return;
    };
    let (src_x, src_y, src_z) = {
        let o = &objects[src_obj_index];
        (o.x, o.y, o.z)
    };
    if (params.flags & 0x10) == 0 {
        if let Some(meef_tag) = prgr.mesh_effect
            && let Some(effects) = mesh_effects
        {
            crate::physics::new_mesh_effect(data, effects, meef_tag, src_x, src_y);
        }
        if let Some(soun) = prgr.sound
            && let Some(sink) = sound.as_deref_mut()
        {
            let pos = if (params.flags & 0x2) != 0 {
                params.origin
            } else {
                [src_x, src_y, src_z]
            };
            sink.emit(soun, Some(pos));
        }
    }

    let mut inherited_skmd = if (params.flags & 0x200) != 0 {
        InheritedSkmd::from_object(data, &objects[src_obj_index])
    } else {
        None
    };

    for part in &prgr.parts {
        let (count_min, count_range) = part.count();
        let extra = if count_range > 0 {
            rng.draw_scaled(SITE_PRGR_COUNT, i32::from(count_range))
        } else {
            0
        };
        let total = i32::from(count_min) + extra;
        if total <= 0 {
            continue;
        }
        let threshold = part.threshold();
        let (min_z, z_range) = part.height();
        let part_flags = part.flags();
        let Some(proj_tag) = part.projectile else {
            continue;
        };

        for _ in 0..total {
            if rng.draw(SITE_PRGR_APPEAR) > threshold {
                continue;
            }
            if (params.flags & 0x100) != 0
                && data
                    .proj_defs
                    .get(&proj_tag)
                    .is_some_and(|p| (p.tag.flags & 0x8000) != 0)
            {
                continue;
            }
            spawn_projectile_group_part(
                data,
                rng,
                objects,
                projectiles,
                src_obj_index,
                params,
                proj_tag,
                min_z,
                z_range,
                part_flags,
                inherited_skmd.as_mut(),
                sound.as_deref_mut(),
                datum_ids.as_deref_mut(),
            );
        }
    }
}

pub fn dud_projectile(
    data: &M3Data,
    rng: &mut M3Rng,
    objects: &mut Vec<M3Object>,
    projectiles: &mut Vec<M3Projectile>,
    proj_idx: usize,
) {
    dud_projectile_with_sound(data, rng, objects, projectiles, proj_idx, None, None);
}

fn dud_projectile_depth(ctx: &mut M3SimCtx<'_>, proj_idx: usize, depth: usize) {
    if depth >= MAX_DETONATION_DEPTH {
        return;
    }
    let (def_tag, obj_idx) = {
        let p = &ctx.projectiles[proj_idx];
        if !p.alive {
            return;
        }
        (p.def_tag, p.object_index)
    };
    let Some(def) = ctx.data.proj_defs.get(&def_tag) else {
        ctx.projectiles[proj_idx].alive = false;
        free_projectile_object(ctx.datum_ids.as_deref_mut(), ctx.objects, obj_idx);
        return;
    };

    let (x, y, z, facing, vx, vy, vz) = {
        let o = &ctx.objects[obj_idx];
        (o.x, o.y, o.z, o.facing, o.vx, o.vy, o.vz)
    };

    if let Some(sec_group) = def.tag.secondary_group {
        let owner_monster = ctx.projectiles[proj_idx].owner_monster;
        let owner_object =
            owner_monster.and_then(|mi| ctx.monsters.get(mi).map(|m| m.object_index));
        let visual_owner = ctx.projectiles[proj_idx].visual_owner.or_else(|| {
            owner_monster
                .and_then(|mi| ctx.monsters.get(mi))
                .map(|m| (m.team, m.unit_tag))
        });
        let params = ProjectileGroupParams {
            flags: 0x201,
            origin: [x, y, z],
            speed: 0,
            vel: [vx, vy, vz],
            owner_monster,
            owner_object,
            visual_owner,
        };
        spawn_projectile_group_depth(ctx, sec_group, obj_idx, params, depth + 1);
    }

    if let Some(sec_proj) = def.tag.secondary_projectile {
        let mut inherited_skmd = InheritedSkmd::from_object(ctx.data, &ctx.objects[obj_idx]);
        let orig_pitch = ctx.objects[obj_idx].pitch;
        let orig_roll = ctx.objects[obj_idx].roll;
        let orig_owner_monster = ctx.projectiles[proj_idx].owner_monster;
        let orig_visual_owner = ctx.projectiles[proj_idx].visual_owner;
        let orig_owner_team = ctx.projectiles[proj_idx].owner_team;
        let mut sec_target_monster = ctx.projectiles[proj_idx].target_monster;
        let orig_target_pos = ctx.projectiles[proj_idx].target_pos;
        let mut spawn_pos = [x, y, z];
        let mut can_spawn = true;
        if let Some(sdef) = ctx.data.proj_defs.get(&sec_proj) {
            if (sdef.tag.flags & crate::data::PROJ_FLAG_AUTO_TARGET) != 0 {
                if let Some((tmi, _)) =
                    find_auto_target_monster(ctx.data, ctx.objects, spawn_pos, sdef.i16_at(0x8c))
                {
                    sec_target_monster = Some(tmi);
                } else {
                    sec_target_monster = None;
                    can_spawn = false;
                }
            }
            if can_spawn
                && (sdef.tag.flags & crate::data::PROJ_FLAG_SNAP_TO_TARGET) != 0
                && let Some(tmi) = sec_target_monster
                && tmi < ctx.monsters.len()
            {
                let to = &ctx.objects[ctx.monsters[tmi].object_index];
                spawn_pos = [
                    to.x,
                    to.y,
                    to.z + ((i32::from(to.min_z) + i32::from(to.max_z)) >> 1),
                ];
            }
        }
        if can_spawn
            && let Some(sec_idx) = spawn_projectile_with_inherited_skmd(
                ctx.data,
                ctx.rng,
                ctx.objects,
                ctx.projectiles,
                sec_proj,
                ProjectileSpawn {
                    x: spawn_pos[0],
                    y: spawn_pos[1],
                    z: spawn_pos[2],
                    facing,
                    vx,
                    vy,
                    vz,
                },
                inherited_skmd.as_mut(),
                ctx.sound.as_mut(),
                ctx.datum_ids.as_deref_mut(),
            )
        {
            let sec_obj = ctx.projectiles[sec_idx].object_index;
            ctx.objects[sec_obj].pitch = orig_pitch;
            ctx.objects[sec_obj].roll = orig_roll;
            ctx.projectiles[sec_idx].owner_monster = orig_owner_monster;
            ctx.projectiles[sec_idx].visual_owner = orig_visual_owner;
            ctx.projectiles[sec_idx].owner_team = orig_owner_team;
            ctx.projectiles[sec_idx].target_monster = sec_target_monster;
            ctx.projectiles[sec_idx].target_pos = orig_target_pos;
            detonate_if_immediate_depth(ctx, sec_idx, 0);
        }
    }

    ctx.projectiles[proj_idx].alive = false;
    free_projectile_object(ctx.datum_ids.as_deref_mut(), ctx.objects, obj_idx);
}

fn dud_projectile_with_sound(
    data: &M3Data,
    rng: &mut M3Rng,
    objects: &mut Vec<M3Object>,
    projectiles: &mut Vec<M3Projectile>,
    proj_idx: usize,
    mut sound: Option<&mut crate::snapshot::M3SoundSink<'_>>,
    mesh_effects: Option<&mut Vec<Option<crate::physics::M3MeshEffect>>>,
) {
    let (def_tag, obj_idx) = {
        let p = &projectiles[proj_idx];
        if !p.alive {
            return;
        }
        (p.def_tag, p.object_index)
    };
    let Some(def) = data.proj_defs.get(&def_tag) else {
        projectiles[proj_idx].alive = false;
        free_projectile_object(None, objects, obj_idx);
        return;
    };

    let (x, y, z, facing, vx, vy, vz) = {
        let o = &objects[obj_idx];
        (o.x, o.y, o.z, o.facing, o.vx, o.vy, o.vz)
    };

    if let Some(sec_group) = def.tag.secondary_group {
        let owner_monster = projectiles[proj_idx].owner_monster;
        let visual_owner = projectiles[proj_idx].visual_owner;
        let params = ProjectileGroupParams {
            flags: 0x201,
            origin: [x, y, z],
            speed: 0,
            vel: [vx, vy, vz],
            owner_monster,
            owner_object: None,
            visual_owner,
        };
        spawn_projectile_group_with_params_and_sound(
            data,
            rng,
            objects,
            projectiles,
            sec_group,
            obj_idx,
            params,
            sound.as_deref_mut(),
            mesh_effects,
        );
    }

    if let Some(sec_proj) = def.tag.secondary_projectile {
        let mut inherited_skmd = InheritedSkmd::from_object(data, &objects[obj_idx]);
        let orig_pitch = objects[obj_idx].pitch;
        let orig_roll = objects[obj_idx].roll;
        let orig_owner_monster = projectiles[proj_idx].owner_monster;
        let orig_visual_owner = projectiles[proj_idx].visual_owner;
        let orig_owner_team = projectiles[proj_idx].owner_team;
        let orig_target_monster = projectiles[proj_idx].target_monster;
        let orig_target_pos = projectiles[proj_idx].target_pos;
        if let Some(sec_idx) = spawn_projectile_with_inherited_skmd(
            data,
            rng,
            objects,
            projectiles,
            sec_proj,
            ProjectileSpawn {
                x,
                y,
                z,
                facing,
                vx,
                vy,
                vz,
            },
            inherited_skmd.as_mut(),
            sound,
            None,
        ) {
            let sec_obj = projectiles[sec_idx].object_index;
            objects[sec_obj].pitch = orig_pitch;
            objects[sec_obj].roll = orig_roll;
            projectiles[sec_idx].owner_monster = orig_owner_monster;
            projectiles[sec_idx].visual_owner = orig_visual_owner;
            projectiles[sec_idx].owner_team = orig_owner_team;
            projectiles[sec_idx].target_monster = orig_target_monster;
            projectiles[sec_idx].target_pos = orig_target_pos;
        }
    }

    projectiles[proj_idx].alive = false;
    free_projectile_object(None, objects, obj_idx);
}

pub(crate) fn detonate_projectile_ctx(
    ctx: &mut M3SimCtx<'_>,
    proj_idx: usize,
    passed_speed: i16,
    opts: DetonationOpts,
) {
    detonate_projectile_depth(ctx, proj_idx, passed_speed, opts, 0);
}

fn detonate_projectile_depth(
    ctx: &mut M3SimCtx<'_>,
    proj_idx: usize,
    passed_speed: i16,
    opts: DetonationOpts,
    depth: usize,
) {
    if depth >= MAX_DETONATION_DEPTH {
        return;
    }
    let (def_tag, obj_idx, rt_flags) = {
        let p = &ctx.projectiles[proj_idx];
        if !p.alive {
            return;
        }
        (p.def_tag, p.object_index, p.flags)
    };
    let Some(def) = ctx.data.proj_defs.get(&def_tag) else {
        ctx.projectiles[proj_idx].alive = false;
        free_projectile_object(ctx.datum_ids.as_deref_mut(), ctx.objects, obj_idx);
        return;
    };

    if (rt_flags & 0x2) != 0 && (def.tag.flags & 0xa000) == 0 {
        return;
    }

    if ctx.rng.draw(SITE_PROJ_DUD) <= def.u16_at(0x2a) {
        dud_projectile_depth(ctx, proj_idx, depth + 1);
        return;
    }

    ctx.projectiles[proj_idx].flags |= 0x1;

    if let Some(events) = ctx.visual_events.as_deref_mut() {
        let o = &ctx.objects[obj_idx];
        if (def.tag.flags & 0x8000) != 0 && def.raw.len() >= 0x96 && def.raw[0x95] > 0 {
            events.blood_marks.push(M3BloodMark {
                tick: ctx.tick,
                x: o.x,
                y: o.y,
                r: def.raw[0x92],
                g: def.raw[0x93],
                b: def.raw[0x94],
                intensity: def.raw[0x95],
            });
        }
    }
    if (rt_flags & 0x2) == 0
        && ctx.objects[obj_idx].height_above_mesh < 0x600
        && let Some(txst_tag) = def.tag.texture_stack
    {
        let _ = ctx.rng.draw(SITE_STAIN_MESH);
        let _ = ctx.rng.draw(SITE_STAIN_MESH);
        if let Some(events) = ctx.visual_events.as_deref_mut()
            && events.total_ground_stains < MAX_GROUND_STAINS
        {
            let o = &ctx.objects[obj_idx];
            events.ground_stains.push(M3GroundStain {
                tick: ctx.tick,
                x: o.x,
                y: o.y,
                txst_tag,
            });
            events.total_ground_stains += 1;
        }
    }

    let damage_prgr_override = if (rt_flags & 0x2) == 0 && !ctx.monsters.is_empty() {
        crate::combat::apply_projectile_detonation_damage_ctx(
            ctx,
            proj_idx,
            opts.hit_monster,
            opts.hit_object,
        )
    } else {
        None
    };

    let det_group = match damage_prgr_override {
        Some((pg, _)) => pg,
        None => def.tag.detonation_group,
    };

    if let Some(det_group) = det_group {
        let mut speed = i32::from(passed_speed);
        if (rt_flags & 0x2) == 0 {
            speed = speed.max(i32::from(def.i16_at(0x30)));
        }
        let mut prgr_flags = 0u32;
        if (rt_flags & 0x2) != 0 {
            prgr_flags |= 0x10;
        }
        if (rt_flags & 0x4) != 0 {
            prgr_flags |= 0x4;
        }
        let origin = if let Some((_, hit_obj_idx)) = damage_prgr_override {
            let ho = &ctx.objects[hit_obj_idx];
            [
                ho.x,
                ho.y,
                ho.z + ((i32::from(ho.min_z) + i32::from(ho.max_z)) >> 1),
            ]
        } else if let Some(orig) = opts.passed_origin {
            orig
        } else {
            let o = &ctx.objects[obj_idx];
            [
                o.x,
                o.y,
                o.z + ((i32::from(o.min_z) + i32::from(o.max_z)) >> 1),
            ]
        };
        let owner_monster = ctx.projectiles[proj_idx].owner_monster;
        let owner_object =
            owner_monster.and_then(|mi| ctx.monsters.get(mi).map(|m| m.object_index));
        let visual_owner = ctx.projectiles[proj_idx].visual_owner.or_else(|| {
            owner_monster
                .and_then(|mi| ctx.monsters.get(mi))
                .map(|m| (m.team, m.unit_tag))
        });
        let params = ProjectileGroupParams {
            flags: prgr_flags,
            origin,
            speed,
            vel: [0, 0, 0],
            owner_monster,
            owner_object,
            visual_owner,
        };
        spawn_projectile_group_depth(ctx, det_group, obj_idx, params, depth + 1);
    }

    if (ctx.data.mesh_flags & 0x0100_0000) != 0
        && (def.tag.flags & 0x1000_0000) != 0
        && let Some(fire) = ctx.fire.as_deref_mut()
    {
        let owner_team = ctx.projectiles[proj_idx].owner_team;
        let owner_monster = ctx.projectiles[proj_idx].owner_monster;
        let owner_id = owner_monster
            .and_then(|mi| ctx.monsters.get(mi).map(|m| m.identifier))
            .unwrap_or(-1);
        let cx = ctx.objects[obj_idx].x >> 9;
        let cy = ctx.objects[obj_idx].y >> 9;
        crate::fire::try_to_start_fire(
            ctx.data,
            ctx.rng,
            fire,
            ctx.objects,
            ctx.monsters,
            crate::fire::FireOwner {
                team: owner_team,
                monster: owner_monster,
                id: owner_id,
            },
            [cx, cy],
        );
    }

    if (def.tag.flags & 0x0800_0000) != 0
        && let Some(mi) = ctx.projectiles[proj_idx].owner_monster
        && let Some(m) = ctx.monsters.get_mut(mi)
    {
        m.flags &= !(crate::monsters::MONS_FLAG_INACTIVE | 0x0200_0000);
        if let Some(o) = ctx.objects.get_mut(m.object_index) {
            o.flags &= !crate::physics::OBJ_FLAG_INACTIVE;
        }
    }

    if opts.keep {
        ctx.projectiles[proj_idx].flags &= !0x1;
    } else {
        ctx.projectiles[proj_idx].alive = false;
        free_projectile_object(ctx.datum_ids.as_deref_mut(), ctx.objects, obj_idx);
    }
}

pub fn detonate_projectile(
    data: &M3Data,
    rng: &mut M3Rng,
    objects: &mut Vec<M3Object>,
    projectiles: &mut Vec<M3Projectile>,
    proj_idx: usize,
    passed_speed: i16,
    keep: bool,
) {
    let mut dummy_stats = HashMap::new();
    let mut ctx = M3SimCtx::minimal(
        0,
        data,
        rng,
        objects,
        &mut [],
        projectiles,
        &mut dummy_stats,
    );
    detonate_projectile_ctx(
        &mut ctx,
        proj_idx,
        passed_speed,
        DetonationOpts {
            keep,
            ..DetonationOpts::default()
        },
    );
}

pub fn update_projectiles(
    tick: u32,
    data: &M3Data,
    rng: &mut M3Rng,
    objects: &mut Vec<M3Object>,
    projectiles: &mut Vec<M3Projectile>,
) {
    let mut dummy_stats = HashMap::new();
    let mut ctx = M3SimCtx::minimal(
        tick,
        data,
        rng,
        objects,
        &mut [],
        projectiles,
        &mut dummy_stats,
    );
    update_projectiles_ctx(&mut ctx);
}

use crate::physics::distance_3d;

fn evaluate_bezier_param(t: i16, p0: i32, p1: i32, p2: i32, p3: i32) -> i32 {
    let tv = i32::from(t);
    let c3 = p1
        .wrapping_mul(3)
        .wrapping_sub(p0)
        .wrapping_sub(p2.wrapping_mul(3))
        .wrapping_add(p3);
    let c2 = p1
        .wrapping_mul(-2)
        .wrapping_add(p0)
        .wrapping_add(p2)
        .wrapping_mul(3);
    let c1 = p1.wrapping_sub(p0).wrapping_mul(3);
    p0.wrapping_add(
        (tv.wrapping_mul(
            ((c3.wrapping_mul(tv) >> 8).wrapping_add(c2))
                .wrapping_mul(tv)
                .wrapping_shr(8)
                .wrapping_add(c1),
        )) >> 8,
    )
}

fn evaluate_bezier_curve(
    t: i16,
    p0: [i32; 3],
    p1: [i32; 3],
    p2: [i32; 3],
    p3: [i32; 3],
) -> [i32; 3] {
    [
        evaluate_bezier_param(t, p0[0], p1[0], p2[0], p3[0]),
        evaluate_bezier_param(t, p0[1], p1[1], p2[1], p3[1]),
        evaluate_bezier_param(t, p0[2], p1[2], p2[2], p3[2]),
    ]
}

pub(crate) fn find_auto_target_monster(
    data: &M3Data,
    objects: &mut [M3Object],
    origin: [i32; 3],
    radius_cells: i16,
) -> Option<(usize, usize)> {
    let rad = if radius_cells < 1 {
        4i32
    } else {
        i32::from(radius_cells)
    };
    let span = rad * 2 + 1;
    let mw = i32::from(data.mesh.mesh.cell_width);
    let mh = i32::from(data.mesh.mesh.cell_height);
    let start_x = ((origin[0] >> 9) - rad).clamp(0, (mw - span).max(0));
    let start_y = ((origin[1] >> 9) - rad).clamp(0, (mh - span).max(0));
    let mut best: Option<(i32, usize, usize)> = None;
    for (oi, o) in objects.iter().enumerate() {
        if o.owner_type != 2 || (o.flags & 0x0200_0200) != 0 {
            continue;
        }
        let Some(mi) = o.owner_index else {
            continue;
        };
        let cx = o.x >> 9;
        let cy = o.y >> 9;
        if cx < start_x || cx >= start_x + span || cy < start_y || cy >= start_y + span {
            continue;
        }
        let dist = crate::monsters::distance_2d(origin[0], origin[1], o.x, o.y);
        if best.is_none_or(|(bd, _, _)| dist < bd) {
            best = Some((dist, mi, oi));
        }
    }
    let (_, mi, oi) = best?;
    objects[oi].flags |= 0x0200_0000;
    Some((mi, oi))
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn init_projectile_lightning(
    data: &M3Data,
    rng: &mut M3Rng,
    objects: &[M3Object],
    projectiles: &mut [M3Projectile],
    proj_idx: usize,
    origin_obj: Option<usize>,
    target_obj: Option<usize>,
    dest: [i32; 3],
) -> bool {
    let def_tag = projectiles[proj_idx].def_tag;
    let Some(ligh_tag) = data
        .proj_defs
        .get(&def_tag)
        .and_then(|d| d.tag.lightning_tag)
    else {
        return false;
    };
    let Some(ligh_def) = data.ligh_defs.get(&ligh_tag) else {
        return false;
    };
    let obj_idx = projectiles[proj_idx].object_index;
    let origin = [objects[obj_idx].x, objects[obj_idx].y, objects[obj_idx].z];
    let origin_object = origin_obj.and_then(|oi| objects.get(oi).map(|o| (oi, o.generation)));
    let (target_object, resolved_dest) = if let Some(toi) = target_obj
        && toi < objects.len()
        && objects[toi].owner_type != 0
    {
        let to = &objects[toi];
        (
            Some((toi, to.generation)),
            [
                to.x,
                to.y,
                to.z + ((i32::from(to.min_z) + i32::from(to.max_z)) >> 1),
            ],
        )
    } else {
        (None, dest)
    };
    let dist = distance_3d(origin, resolved_dest);
    let half = dist >> 1;
    let quarter = dist >> 2;
    let step = [
        (resolved_dest[0].wrapping_sub(origin[0])) / 4,
        (resolved_dest[1].wrapping_sub(origin[1])) / 4,
        (resolved_dest[2].wrapping_sub(origin[2])) / 4,
    ];
    let rx1 = if half > 0 {
        rng.draw_scaled(SITE_LIGHTNING_CP, half)
    } else {
        0
    };
    let ry1 = if half > 0 {
        rng.draw_scaled(SITE_LIGHTNING_CP, half)
    } else {
        0
    };
    let rz1 = if quarter > 0 {
        rng.draw_scaled(SITE_LIGHTNING_CP, quarter)
    } else {
        0
    };
    let rx2 = if half > 0 {
        rng.draw_scaled(SITE_LIGHTNING_CP, half)
    } else {
        0
    };
    let ry2 = if half > 0 {
        rng.draw_scaled(SITE_LIGHTNING_CP, half)
    } else {
        0
    };
    let rz2 = if quarter > 0 {
        rng.draw_scaled(SITE_LIGHTNING_CP, quarter)
    } else {
        0
    };
    let cp1 = [
        origin[0]
            .wrapping_add(step[0])
            .wrapping_sub(quarter)
            .wrapping_add(rx1),
        origin[1]
            .wrapping_add(step[1])
            .wrapping_sub(quarter)
            .wrapping_add(ry1),
        origin[2].wrapping_add(step[2]).wrapping_add(rz1),
    ];
    let cp2 = [
        resolved_dest[0]
            .wrapping_sub(step[0])
            .wrapping_sub(quarter)
            .wrapping_add(rx2),
        resolved_dest[1]
            .wrapping_sub(step[1])
            .wrapping_sub(quarter)
            .wrapping_add(ry2),
        resolved_dest[2].wrapping_sub(step[2]).wrapping_add(rz2),
    ];
    let vel = i32::from(ligh_def.velocity).max(1);
    let travel_ticks = dist / vel;
    projectiles[proj_idx].lightning = Some(M3LightningState {
        ligh_tag,
        origin,
        dest: resolved_dest,
        cp1,
        cp2,
        prev_tip: origin,
        cur_tip: origin,
        origin_object,
        target_object,
        age: 0,
        state_ticks: 0,
        travel_ticks,
        state: 0,
    });
    true
}

type LightningScarSeg = ([i32; 3], [i32; 3], crate::data::LightningDef);

fn step_lightning_bolt(
    data: &M3Data,
    objects: &[M3Object],
    bolt: &mut M3LightningState,
) -> (bool, Option<LightningScarSeg>) {
    let Some(&ligh_def) = data.ligh_defs.get(&bolt.ligh_tag) else {
        return (false, None);
    };
    let vel = i32::from(ligh_def.velocity);
    let travel_dist = vel.wrapping_mul(bolt.age);
    let dist = distance_3d(bolt.origin, bolt.dest);
    if let Some((ooi, ogen)) = bolt.origin_object
        && !(ooi < objects.len() && objects[ooi].owner_type != 0 && objects[ooi].generation == ogen)
    {
        bolt.state = 2;
    }
    if let Some((toi, tgen)) = bolt.target_object {
        if toi < objects.len() && objects[toi].owner_type != 0 && objects[toi].generation == tgen {
            let to = &objects[toi];
            bolt.dest = [
                to.x,
                to.y,
                to.z + ((i32::from(to.min_z) + i32::from(to.max_z)) >> 1),
            ];
            if vel != 0 {
                bolt.travel_ticks = distance_3d(bolt.origin, bolt.dest) / vel;
            }
        } else {
            bolt.state = 2;
        }
    }
    bolt.age = bolt.age.wrapping_add(1);
    bolt.state_ticks = bolt.state_ticks.wrapping_add(1);
    if ((ligh_def.flags & 1) != 0 && travel_dist > ligh_def.bolt_length.wrapping_add(dist))
        || (bolt.state == 2 && bolt.state_ticks > ligh_def.fade_time)
    {
        return (true, None);
    }
    if bolt.state == 0 {
        if bolt.state_ticks > bolt.travel_ticks {
            bolt.state = 1;
            bolt.state_ticks = 0;
        }
    } else if bolt.state == 1 && bolt.state_ticks > ligh_def.dwell_time {
        bolt.state = 2;
        bolt.state_ticks = 0;
    }
    let param = if dist == 0 {
        0x100i32
    } else {
        i32::from(((travel_dist.wrapping_mul(0x100)) / dist) as i16)
    };
    let mut scar_seg = None;
    if param >= 0 {
        if param < 0x100 {
            bolt.cur_tip =
                evaluate_bezier_curve(param as i16, bolt.origin, bolt.cp1, bolt.cp2, bolt.dest);
        } else {
            bolt.cur_tip = bolt.dest;
        }
        if bolt.prev_tip != bolt.dest {
            scar_seg = Some((bolt.prev_tip, bolt.cur_tip, ligh_def));
            bolt.prev_tip = bolt.cur_tip;
        }
    }
    (false, scar_seg)
}

fn update_lightning_projectiles(ctx: &mut M3SimCtx<'_>) {
    let mut scar_segs: Vec<LightningScarSeg> = Vec::new();
    for proj in ctx.projectiles.iter_mut() {
        if !proj.orphaned_lightning.is_empty() {
            proj.orphaned_lightning.retain_mut(|bolt| {
                let (delete_bolt, seg) = step_lightning_bolt(ctx.data, ctx.objects, bolt);
                if let Some(s) = seg {
                    scar_segs.push(s);
                }
                !delete_bolt
            });
        }
        let mut delete_bolt = false;
        if let Some(ref mut bolt) = proj.lightning {
            let (del, seg) = step_lightning_bolt(ctx.data, ctx.objects, bolt);
            delete_bolt = del;
            if let Some(s) = seg {
                scar_segs.push(s);
            }
        }
        if delete_bolt {
            proj.lightning = None;
        }
    }
    for (p0, p1, ligh_def) in scar_segs {
        if (ligh_def.flags & 4) != 0 {
            let d = distance_3d(p0, p1);
            let steps = ((d / 2) + (d >> 31)) >> 6;
            let steps = steps - (d >> 31);
            if steps > 0 {
                let dx = p1[0].wrapping_sub(p0[0]).wrapping_mul(0x10000) / steps;
                let dy = p1[1].wrapping_sub(p0[1]).wrapping_mul(0x10000) / steps;
                let dz = p1[2].wrapping_sub(p0[2]).wrapping_mul(0x10000) / steps;
                for step in 0..steps {
                    let pt = [
                        p0[0].wrapping_add((dx.wrapping_mul(step)) >> 16),
                        p0[1].wrapping_add((dy.wrapping_mul(step)) >> 16),
                        p0[2].wrapping_add((dz.wrapping_mul(step)) >> 16),
                    ];
                    crate::combat::cause_damage_ctx(
                        ctx,
                        ligh_def.damage,
                        crate::combat::DamageSource {
                            attacker_idx: None,
                            attacker_team: -1,
                            origin: pt,
                        },
                        crate::combat::DirectHit::default(),
                    );
                }
            }
        }
    }
}

fn guide_projectile(
    data: &M3Data,
    objects: &mut [M3Object],
    monsters: &[M3Monster],
    projectiles: &mut [M3Projectile],
    proj_idx: usize,
) {
    let Some(tmi) = projectiles[proj_idx].target_monster else {
        return;
    };
    if tmi >= monsters.len() || !monsters[tmi].alive {
        return;
    }
    let Some(def) = data.proj_defs.get(&projectiles[proj_idx].def_tag) else {
        return;
    };
    let obj_idx = projectiles[proj_idx].object_index;
    let tgt_obj_idx = monsters[tmi].object_index;
    let cur_angle = crate::physics::m3_arctangent(
        i32::from(objects[obj_idx].vx),
        i32::from(objects[obj_idx].vy),
    );
    let tgt_angle = crate::physics::m3_arctangent(
        objects[tgt_obj_idx].x.wrapping_sub(objects[obj_idx].x),
        objects[tgt_obj_idx].y.wrapping_sub(objects[obj_idx].y),
    );
    let diff = crate::monsters::angle_delta(cur_angle, tgt_angle);
    if diff != 0 {
        let max_turn = i32::from((def.i16_at(0x5a).wrapping_mul(8)) as u16);
        let new_angle = if diff.abs() > max_turn {
            if diff > 0 {
                cur_angle.wrapping_add(max_turn as u16)
            } else {
                cur_angle.wrapping_sub(max_turn as u16)
            }
        } else {
            tgt_angle
        };
        let tidx = (usize::from(new_angle.wrapping_add(0x20)) >> 6) & 0x3ff;
        let t = trig_tables();
        let speed = projectiles[proj_idx].guided_speed;
        objects[obj_idx].vx = ((i32::from(t.cosine[tidx]) * speed) >> 14) as i16;
        objects[obj_idx].vy = ((i32::from(t.sine[tidx]) * speed) >> 14) as i16;
    }
}

fn advance_dormant_one_shot_animations(
    data: &M3Data,
    objects: &mut [M3Object],
    dormant: &[M3DormantProjectile],
) {
    for d in dormant {
        let Some(obj) = objects.get_mut(d.object_index) else {
            continue;
        };
        if obj.owner_type != 4 || obj.dormant_proj_tag != Some(d.def_tag) || obj.current_state >= 0
        {
            continue;
        }
        let Some(cur_anim_idx) = obj.current_anim else {
            continue;
        };
        let Some(skan_id) = obj
            .skmd_tag
            .and_then(|id| data.skmd_defs.get(&id))
            .and_then(|s| s.skan_tag)
        else {
            continue;
        };
        let Some(skan) = data.skan_defs.get(&skan_id) else {
            continue;
        };
        let Some(anim) = skan.animations.get(usize::from(cur_anim_idx)) else {
            continue;
        };
        if (anim.flags & 0xa) != 0 {
            continue;
        }
        let fps = data
            .skan_meta
            .get(&skan_id)
            .and_then(|m| m.anim_fps.get(usize::from(cur_anim_idx)).copied())
            .unwrap_or(0);
        let prod = i32::from(fps).wrapping_mul(obj.anim_speed);
        let step = (prod / 30) >> 8;
        if step <= 0 {
            continue;
        }
        let mut accum = obj.anim_accum.wrapping_add(step);
        let mut finished = false;
        loop {
            if obj.current_frame < 0 {
                obj.current_frame = 0;
            }
            if i32::from(obj.current_frame) >= i32::from(anim.frame_count) {
                obj.prev_anim = Some(cur_anim_idx);
                obj.prev_frame = anim.frame_count.saturating_sub(1) as i16;
                obj.blend_weight = 1.0;
                obj.current_anim = None;
                obj.current_frame = -1;
                obj.anim_accum = 0;
                obj.anim_finished = true;
                finished = true;
                break;
            }
            if accum < 0x10000 {
                break;
            }
            accum -= 0x10000;
            obj.current_frame = obj.current_frame.wrapping_add(1);
        }
        if !finished {
            obj.anim_accum = accum;
            if obj.blend_weight > 0.0 && obj.blend_duration > 0.0 {
                obj.blend_weight =
                    (obj.blend_weight + (-1.0f32 / 30.0f32) / obj.blend_duration).max(0.0);
            }
        }
    }
}

fn resolve_death_state_index(
    data: &M3Data,
    obj: &M3Object,
    mons: &crate::data::MonsterDef,
    death_slot: usize,
) -> Option<i16> {
    let state_idx = *mons.anim_states.get(death_slot)?;
    let Some(skan_id) = obj
        .skmd_tag
        .and_then(|id| data.skmd_defs.get(&id))
        .and_then(|s| s.skan_tag)
    else {
        return Some(state_idx);
    };
    let (Some(skan), Some(meta)) = (data.skan_defs.get(&skan_id), data.skan_meta.get(&skan_id))
    else {
        return Some(state_idx);
    };
    let is_valid_oneshot = |st: i16| -> bool {
        let Ok(idx) = usize::try_from(st) else {
            return false;
        };
        skan.states.get(idx).is_some_and(|s| s.total_weight > 0)
            && meta
                .state_flags
                .get(idx)
                .is_some_and(|&flags| (flags & 0x1) != 0)
    };
    if is_valid_oneshot(state_idx) {
        return Some(state_idx);
    }
    for fallback_slot in [0x11usize, 0x10, 0x0f, 0x0e] {
        if let Some(&fallback_st) = mons.anim_states.get(fallback_slot)
            && is_valid_oneshot(fallback_st)
        {
            return Some(fallback_st);
        }
    }
    Some(state_idx)
}

pub(crate) fn update_projectiles_ctx(ctx: &mut M3SimCtx<'_>) {
    update_lightning_projectiles(ctx);
    if let Some(events) = ctx.visual_events.as_deref() {
        advance_dormant_one_shot_animations(ctx.data, ctx.objects, &events.dormant_projectiles);
    }

    let mut idx = 0usize;
    while idx < ctx.projectiles.len() {
        if !ctx.projectiles[idx].alive {
            idx += 1;
            continue;
        }

        let obj_idx = ctx.projectiles[idx].object_index;
        if ctx.objects[obj_idx].fade_counter >= 0 {
            animate_and_process_skan_events(ctx, obj_idx);
            let old = ctx.objects[obj_idx].fade_counter;
            ctx.objects[obj_idx].fade_counter = old.wrapping_add(1);
            if old > 0x28 {
                ctx.projectiles[idx].alive = false;
                free_projectile_object(ctx.datum_ids.as_deref_mut(), ctx.objects, obj_idx);
            }
            idx += 1;
            continue;
        }

        if ctx.projectiles[idx].delay != 0 {
            ctx.projectiles[idx].delay = ctx.projectiles[idx].delay.wrapping_sub(1);
            if ctx.projectiles[idx].delay != 0 {
                idx += 1;
                continue;
            }
            if (ctx.objects[obj_idx].flags & 1) == 0 {
                ctx.objects[obj_idx].flags &= !OBJ_FLAG_INACTIVE;
            }
        }

        let def_tag = ctx.projectiles[idx].def_tag;
        let Some(def) = ctx.data.proj_defs.get(&def_tag) else {
            idx += 1;
            continue;
        };
        let def_flags = def.tag.flags;

        let weather_tick = ((idx as u32).wrapping_add(ctx.tick) & 0x1f) == 0;
        let mut action: u32 = 0;

        if (ctx.tick & 7) == 7
            && (ctx.objects[obj_idx].flags & OBJ_FLAG_AT_REST) == 0
            && (def_flags & crate::data::PROJ_FLAG_GUIDED) != 0
            && ctx.projectiles[idx].target_monster.is_some()
        {
            guide_projectile(ctx.data, ctx.objects, ctx.monsters, ctx.projectiles, idx);
        }

        if (ctx.objects[obj_idx].flags & OBJ_FLAG_AT_REST) == 0 || (def_flags & 0x98) != 0 {
            animate_and_process_skan_events(ctx, obj_idx);
            let oflags = ctx.objects[obj_idx].flags;
            if ((oflags & 0x4) != 0 && (def_flags & 0x8) != 0)
                || ((oflags & 0x8) != 0 && (def_flags & 0x10) != 0)
            {
                ctx.projectiles[idx].flags &= !0x2;
                action = 1;
            }
        }

        if def.tag.contrail_or_sprite_tag.is_some()
            && (ctx.objects[obj_idx].flags & OBJ_FLAG_SUBMERGED) == 0
            && ctx.projectiles[idx].contrail_count < def.i16_at(0x1a)
        {
            let old_ticks = ctx.projectiles[idx].contrail_ticks;
            ctx.projectiles[idx].contrail_ticks = old_ticks.wrapping_add(1);
            if old_ticks > def.i16_at(0x18)
                && ctx.rng.draw(SITE_PROJ_CONTRAIL) <= ctx.projectiles[idx].contrail_fraction
            {
                ctx.projectiles[idx].contrail_count =
                    ctx.projectiles[idx].contrail_count.wrapping_add(1);
                ctx.projectiles[idx].contrail_ticks = 0;
                if (def_flags & crate::data::PROJ_FLAG_SPRITE_CONTRAIL) == 0 {
                    if let Some(mut contrail_tag) = def.tag.contrail_or_sprite_tag {
                        let pflags = ctx.projectiles[idx].flags;
                        if (pflags & 0x4) != 0 {
                            contrail_tag = FourCC(*b"indc");
                        }
                        if (pflags & 0x8) != 0 {
                            contrail_tag = FourCC(*b"inst");
                        }
                        let o = &ctx.objects[obj_idx];
                        let orig_pitch = o.pitch;
                        let orig_roll = o.roll;
                        let spawn = ProjectileSpawn {
                            x: o.x,
                            y: o.y,
                            z: o.z,
                            facing: o.facing,
                            vx: o.vx,
                            vy: o.vy,
                            vz: o.vz,
                        };
                        if let Some(ci) = spawn_projectile_with_id(
                            ctx.data,
                            ctx.rng,
                            ctx.objects,
                            ctx.projectiles,
                            contrail_tag,
                            spawn,
                            None,
                            ctx.datum_ids.as_deref_mut(),
                        ) {
                            let c_obj = ctx.projectiles[ci].object_index;
                            ctx.objects[c_obj].pitch = orig_pitch;
                            ctx.objects[c_obj].roll = orig_roll;
                        }
                    }
                } else if let Some(spri_tag) = def.tag.contrail_or_sprite_tag
                    && let Some(events) = ctx.visual_events.as_deref_mut()
                {
                    let o = &ctx.objects[obj_idx];
                    events.sprite_contrails.push(M3SpriteContrailEvent {
                        tick: ctx.tick,
                        x: o.x,
                        y: o.y,
                        z: o.z,
                        spri_tag,
                        scale: o.scale,
                    });
                }
                let step = def.u16_at(0x58);
                if step != 0 {
                    let cur = ctx.projectiles[idx].contrail_fraction;
                    let target = def.u16_at(0x56);
                    let next = if target < cur {
                        cur.saturating_sub(step).max(target)
                    } else {
                        cur.saturating_add(step).min(target)
                    };
                    ctx.projectiles[idx].contrail_fraction = next;
                }
            }
        }

        let mut move_flags = 0u32;
        let mut hit_monster: Option<usize> = None;
        let mut hit_object: Option<usize> = None;
        if (def_flags & crate::data::PROJ_FLAG_LIGHTNING) != 0 {
            if let Some((cur_tip, dest, bolt_state, target_object, ligh_flags)) =
                ctx.projectiles[idx].lightning.as_ref().map(|bolt| {
                    let lf = ctx
                        .data
                        .ligh_defs
                        .get(&bolt.ligh_tag)
                        .map_or(0, |d| d.flags);
                    (bolt.cur_tip, bolt.dest, bolt.state, bolt.target_object, lf)
                })
            {
                ctx.objects[obj_idx].vx = cur_tip[0].wrapping_sub(ctx.objects[obj_idx].x) as i16;
                ctx.objects[obj_idx].vy = cur_tip[1].wrapping_sub(ctx.objects[obj_idx].y) as i16;
                ctx.objects[obj_idx].vz = cur_tip[2].wrapping_sub(ctx.objects[obj_idx].z) as i16;
                ctx.objects[obj_idx].col_radius = 0x80;
                ctx.objects[obj_idx].max_z = 0x40;
                ctx.objects[obj_idx].min_z = -0x40;
                ctx.objects[obj_idx].flags &= !0x10;
                move_flags = crate::physics::move_object_with_datum_ids(
                    &ctx.data.mesh.mesh,
                    ctx.data.mesh_flags,
                    ctx.data.mesh_ceiling,
                    &ctx.data.object_defs,
                    &ctx.data.skmd_defs,
                    ctx.scenery_grid,
                    ctx.objects,
                    obj_idx,
                    ctx.datum_ids.as_deref_mut(),
                );
                ctx.projectiles[idx].vx = ctx.objects[obj_idx].vx;
                ctx.projectiles[idx].vy = ctx.objects[obj_idx].vy;
                ctx.projectiles[idx].vz = ctx.objects[obj_idx].vz;
                if bolt_state == 1 {
                    ctx.objects[obj_idx].x = dest[0];
                    ctx.objects[obj_idx].y = dest[1];
                    ctx.objects[obj_idx].z = dest[2];
                    if let Some(d) = ctx.datum_ids.as_deref_mut() {
                        d.object_grid.update_object(ctx.objects, obj_idx);
                    }
                    if let Some((toi, tgen)) = target_object
                        && toi < ctx.objects.len()
                        && ctx.objects[toi].owner_type != 0
                        && ctx.objects[toi].generation == tgen
                    {
                        hit_object = Some(toi);
                        if ctx.objects[toi].owner_type == 2 {
                            hit_monster = ctx.objects[toi].owner_index;
                        }
                    }
                    action = 1;
                } else if (move_flags & MOVE_FLAG_OBJECT) != 0 {
                    let other_obj_idx = (move_flags >> 16) as usize;
                    if let Some(other) = ctx.objects.get(other_obj_idx)
                        && other.owner_type == 2
                    {
                        hit_object = Some(other_obj_idx);
                        hit_monster = other.owner_index;
                        ctx.projectiles[idx].target_monster = other.owner_index;
                        if let Some(ref mut bolt) = ctx.projectiles[idx].lightning {
                            bolt.target_object = Some((other_obj_idx, other.generation));
                        }
                        action = 1;
                    }
                } else if (move_flags & 1) != 0 && (ligh_flags & 8) == 0 {
                    if let Some(ref mut bolt) = ctx.projectiles[idx].lightning {
                        bolt.target_object = None;
                        bolt.dest = bolt.cur_tip;
                    }
                    action = 1;
                }
            }
        } else {
            if (ctx.objects[obj_idx].flags & OBJ_FLAG_AT_REST) == 0 {
                if (def_flags & crate::data::PROJ_FLAG_ALIGN_VELOCITY) != 0 {
                    let vx = i32::from(ctx.objects[obj_idx].vx);
                    let vy = i32::from(ctx.objects[obj_idx].vy);
                    let vz = i32::from(ctx.objects[obj_idx].vz);
                    let horiz = crate::physics::isqrt(
                        vx.wrapping_mul(vx).wrapping_add(vy.wrapping_mul(vy)),
                    );
                    ctx.objects[obj_idx].facing = crate::physics::m3_arctangent(vx, vy);
                    ctx.objects[obj_idx].pitch = crate::physics::m3_arctangent(horiz, vz) as i16;
                }
                if (ctx.objects[obj_idx].flags & 0x100000) != 0 {
                    let sum = ctx.objects[obj_idx]
                        .vx
                        .wrapping_add(ctx.objects[obj_idx].vy)
                        .wrapping_add(ctx.objects[obj_idx].vz);
                    ctx.objects[obj_idx].facing = ctx.objects[obj_idx]
                        .facing
                        .wrapping_add((sum as u16).wrapping_shl(7));
                }
                move_flags = crate::physics::move_object_with_datum_ids(
                    &ctx.data.mesh.mesh,
                    ctx.data.mesh_flags,
                    ctx.data.mesh_ceiling,
                    &ctx.data.object_defs,
                    &ctx.data.skmd_defs,
                    ctx.scenery_grid,
                    ctx.objects,
                    obj_idx,
                    ctx.datum_ids.as_deref_mut(),
                );
                ctx.projectiles[idx].vx = ctx.objects[obj_idx].vx;
                ctx.projectiles[idx].vy = ctx.objects[obj_idx].vy;
                ctx.projectiles[idx].vz = ctx.objects[obj_idx].vz;

                if (def_flags & crate::data::PROJ_FLAG_GUIDED) != 0
                    && (ctx.projectiles[idx].flags & 0x10) != 0
                    && let Some(tpos) = ctx.projectiles[idx].target_pos
                {
                    let dist = crate::monsters::distance_2d(
                        ctx.objects[obj_idx].x,
                        ctx.objects[obj_idx].y,
                        tpos[0],
                        tpos[1],
                    );
                    let prev_min = ctx.projectiles[idx].min_target_dist;
                    if prev_min == -1 || dist < prev_min {
                        ctx.projectiles[idx].min_target_dist = dist;
                    } else if dist > prev_min + 0x40 {
                        action = 1;
                        ctx.projectiles[idx].guided_speed = 0;
                        ctx.objects[obj_idx].vx = 0;
                        ctx.objects[obj_idx].vy = 0;
                    }
                }

                if (move_flags & MOVE_FLAG_OBJECT) != 0 {
                    let other_obj_idx = (move_flags >> 16) as usize;
                    hit_object = Some(other_obj_idx);
                    if let Some(other) = ctx.objects.get(other_obj_idx)
                        && other.owner_type == 2
                        && let Some(hit_mi) = other.owner_index
                    {
                        hit_monster = Some(hit_mi);
                    }
                }

                if (move_flags & (MOVE_FLAG_ENTERED_MEDIA | MOVE_FLAG_EXITED_MEDIA)) != 0 {
                    let mut reaction: i32 = -1;
                    let media_type = i32::from(def.i16_at(0x0e));
                    if (0..3).contains(&media_type) {
                        reaction = media_type;
                    }
                    if (def_flags & 0x8000) != 0 {
                        reaction = 3;
                    }
                    if (def_flags & 0x100000) != 0 {
                        reaction = 4;
                    }
                    if (def_flags & 0x10000) != 0 {
                        reaction = 5;
                    }
                    if let Ok(r_idx) = usize::try_from(reaction)
                        && let Some(pg) = ctx
                            .data
                            .media_projectile_groups
                            .get(r_idx)
                            .copied()
                            .flatten()
                    {
                        let ox = ctx.objects[obj_idx].x;
                        let oy = ctx.objects[obj_idx].y;
                        let cell = mesh_cell(&ctx.data.mesh.mesh, ox >> 9, oy >> 9);
                        let params = ProjectileGroupParams {
                            flags: 0x3,
                            origin: [ox, oy, i32::from(cell.media_height)],
                            speed: 0,
                            vel: [
                                ctx.objects[obj_idx].vx,
                                ctx.objects[obj_idx].vy,
                                ctx.objects[obj_idx].vz.wrapping_abs().wrapping_mul(2),
                            ],
                            owner_monster: None,
                            owner_object: None,
                            visual_owner: None,
                        };
                        spawn_projectile_group_ctx(ctx, pg, obj_idx, params);
                    }
                }

                if (move_flags & MOVE_FLAG_ENTERED_MEDIA) != 0
                    && ctx.rng.draw(SITE_PROJ_MEDIA_IMPACT) <= def.u16_at(0x2e)
                {
                    action = 1;
                }

                if (move_flags & 0x17) != 0 {
                    if (move_flags & MOVE_FLAG_OBJECT) != 0 {
                        let other_obj_idx = (move_flags >> 16) as usize;
                        ctx.objects[obj_idx].owner_object = Some(other_obj_idx);
                    }
                    if ctx.rng.draw(SITE_PROJ_IMPACT) <= def.u16_at(0x2c) {
                        let dmg_type = def.u16_at(0x68);
                        let trigger = if dmg_type == 4 {
                            ctx.objects[obj_idx].vx >= 0x10
                                || ctx.objects[obj_idx].vy >= 0x10
                                || ctx.objects[obj_idx].vz >= 0x10
                        } else {
                            true
                        };
                        if trigger {
                            action = 1;
                        }
                    } else if (move_flags & 0x1) != 0
                        && let Some(raw_stain) = def.raw.get(0x64..0x68)
                    {
                        let txst_tag =
                            FourCC([raw_stain[0], raw_stain[1], raw_stain[2], raw_stain[3]]);
                        if txst_tag.0 != [0; 4] && txst_tag.0 != [0xff; 4] {
                            let o = &ctx.objects[obj_idx];
                            let last = ctx.projectiles[idx].last_stain_pos;
                            let dx = i64::from(o.x - last[0]);
                            let dy = i64::from(o.y - last[1]);
                            if dx * dx + dy * dy < 0x40 * 0x40 {
                                let _ = ctx.rng.draw(SITE_STAIN_MESH);
                                let _ = ctx.rng.draw(SITE_STAIN_MESH);
                                if let Some(events) = ctx.visual_events.as_deref_mut()
                                    && events.total_ground_stains < MAX_GROUND_STAINS
                                {
                                    events.ground_stains.push(M3GroundStain {
                                        tick: ctx.tick,
                                        x: o.x,
                                        y: o.y,
                                        txst_tag,
                                    });
                                    events.total_ground_stains += 1;
                                }
                                ctx.projectiles[idx].last_stain_pos = [o.x, o.y];
                            }
                        }
                    }
                    if (def_flags & 0x400) != 0 {
                        ctx.projectiles[idx].contrail_fraction = def.u16_at(0x54);
                    }
                }

                if (ctx.objects[obj_idx].flags & OBJ_FLAG_AT_REST) != 0 {
                    if (def_flags & 0x80000) == 0 {
                        crate::monsters::align_object_to_mesh(
                            &ctx.data.mesh.mesh,
                            &mut ctx.objects[obj_idx],
                            MeshHeightMode::Physical,
                        );
                    }
                    if (def_flags & 0x20) != 0 {
                        action = 1;
                    }
                    if (def_flags & 0x100) != 0 {
                        action = 3;
                    }
                }
            }

            if (def_flags & 0x10000) != 0
                && ((ctx.objects[obj_idx].flags & OBJ_FLAG_IN_MEDIA) != 0
                    || (weather_tick
                        && ctx.rng.draw(SITE_PROJ_WEATHER_DUD)
                            <= ctx.projectiles[idx].weather_dud_fraction))
            {
                action = 2;
            }

            let new_life = ctx.projectiles[idx].lifespan.wrapping_sub(1);
            ctx.projectiles[idx].lifespan = new_life;
            if new_life == 0 {
                action = if (def_flags & 0x1000) != 0 { 2 } else { 1 };
            }

            if (ctx.projectiles[idx].flags & 0x1) != 0 || (def_flags & 0x0400_0000) != 0 {
                action = 1;
            }

            if (move_flags & 0x17) != 0
                && action != 1
                && let Some(rebound_sound) = def.tag.rebound_sound
                && let Some(sink) = ctx.sound.as_mut()
            {
                let o = &ctx.objects[obj_idx];
                sink.emit(rebound_sound, Some([o.x, o.y, o.z]));
            }
        }

        match action {
            1 => {
                if (def_flags & 0x0080_0000) != 0 {
                    let keep = ctx.projectiles[idx].lifespan > 0;
                    detonate_projectile_ctx(
                        ctx,
                        idx,
                        0,
                        DetonationOpts {
                            keep,
                            ..DetonationOpts::default()
                        },
                    );
                } else {
                    let keep = (def_flags & 0x20000) != 0 || (move_flags & 0x40) != 0;
                    detonate_projectile_ctx(
                        ctx,
                        idx,
                        0,
                        DetonationOpts {
                            keep,
                            hit_monster,
                            hit_object,
                            ..DetonationOpts::default()
                        },
                    );
                }
            }
            2 => {
                dud_projectile_depth(ctx, idx, 0);
            }
            3 => {
                ctx.objects[obj_idx].owner_type = 4;
                ctx.objects[obj_idx].dormant_proj_tag = Some(def_tag);
                ctx.objects[obj_idx].dormant_visual_owner = ctx.projectiles[idx].visual_owner;
                ctx.objects[obj_idx].active_proj_tag = None;
                ctx.objects[obj_idx].flags |= 0x110;
                if let Some(events) = ctx.visual_events.as_deref_mut() {
                    events.dormant_projectiles.push(M3DormantProjectile {
                        def_tag,
                        object_index: obj_idx,
                        owner_monster: ctx.projectiles[idx].owner_monster,
                        visual_owner: ctx.projectiles[idx].visual_owner,
                    });
                }
                ctx.projectiles[idx].alive = false;
            }
            _ => {}
        }

        idx += 1;
    }
}

pub fn kill_monster(
    data: &M3Data,
    rng: &mut M3Rng,
    objects: &mut Vec<M3Object>,
    monsters: &mut [M3Monster],
    projectiles: &mut Vec<M3Projectile>,
    monster_index: usize,
    death_kind: u32,
) {
    let mut team_stats = HashMap::new();
    let mut ctx = M3SimCtx::minimal(
        0,
        data,
        rng,
        objects,
        monsters,
        projectiles,
        &mut team_stats,
    );
    kill_monster_ctx(&mut ctx, monster_index, death_kind, None, None);
}

pub(crate) fn kill_monster_ctx(
    ctx: &mut M3SimCtx<'_>,
    monster_index: usize,
    death_kind: u32,
    dmg: Option<&crate::data::DamageDef>,
    impact: Option<([i32; 3], i32)>,
) {
    let (mons_tag, obj_idx, victim_action, dead_visual) = {
        let m = &mut ctx.monsters[monster_index];
        if !m.alive {
            return;
        }
        m.alive = false;
        m.flags |= crate::monsters::MONS_FLAG_INACTIVE;
        (
            m.monster_tag,
            m.object_index,
            m.action,
            (m.team, m.unit_tag),
        )
    };
    let Some(mons) = ctx.data.monster_defs.get(&mons_tag) else {
        ctx.objects[obj_idx].flags |= crate::physics::OBJ_FLAG_INACTIVE;
        return;
    };

    let object_generation = ctx.objects[obj_idx].generation;
    let skelmodel_id = ctx.objects[obj_idx].skelmodel_id;

    let mut prgr = mons.prgr_melee_death;
    let mut is_gibbed = false;
    if prgr.is_none() {
        prgr = mons.prgr_exploding;
        is_gibbed = prgr.is_some();
    } else if mons.prgr_exploding.is_some() {
        let prob = match death_kind {
            DEATH_EXPLODE => 0x4ccc,
            DEATH_VAPORIZE => 0xcccc,
            _ => 0,
        };
        if ctx.rng.draw(SITE_KILL_EXPLODE) < prob {
            prgr = mons.prgr_exploding;
            is_gibbed = true;
        }
    }

    let (origin, speed) = impact.unwrap_or_else(|| {
        let o = &ctx.objects[obj_idx];
        ([o.x, o.y, o.z], 0x28)
    });
    let mut params = ProjectileGroupParams {
        flags: 0,
        origin,
        speed,
        vel: [0, 0, 0],
        owner_monster: None,
        owner_object: None,
        visual_owner: Some(dead_visual),
    };

    let mut from_behind = false;
    if ctx.objects[obj_idx].is_skeletal {
        from_behind = {
            let o = &ctx.objects[obj_idx];
            let t = trig_tables();
            let idx = (usize::from(o.facing.wrapping_add(0x20)) >> 6) & 0x3ff;
            // The original engine multiplies X by sine and Y by cosine here.
            let s = i32::from(t.sine[idx]);
            let c = i32::from(t.cosine[idx]);
            let dot = origin[0]
                .wrapping_mul(s)
                .wrapping_add(origin[1].wrapping_mul(c))
                .wrapping_add(
                    o.x.wrapping_neg()
                        .wrapping_mul(s)
                        .wrapping_add(o.y.wrapping_neg().wrapping_mul(c)),
                );
            dot < 0
        };
        let death_slot = match death_kind {
            DEATH_EXPLODE => {
                if from_behind {
                    0x10usize
                } else {
                    0x11usize
                }
            }
            DEATH_VAPORIZE => 0x12usize,
            0x30 => 0x0eusize + (ctx.rng.draw_scaled(SITE_SKAN_ANIM, 5) as usize),
            _ => {
                if from_behind {
                    0x0eusize
                } else {
                    0x0fusize
                }
            }
        };
        if let Some(state_idx) =
            resolve_death_state_index(ctx.data, &ctx.objects[obj_idx], mons, death_slot)
        {
            crate::monsters::set_object_skan_animation(
                ctx.data,
                ctx.rng,
                &mut ctx.objects[obj_idx],
                state_idx,
                0x10000,
            );
        }
        params.flags |= 0x200;
    }

    if let Some(d) = dmg {
        if d.damage_type == 8 || d.damage_type == 9 {
            params.flags |= 0x8;
        }
        if d.damage_type == 10 {
            params.flags |= 0x100;
        }
        if (d.flags & 0x200) != 0 {
            params.flags |= 0x20;
        }
    }
    if death_kind == 0x30 {
        params.flags |= 0x500;
    }
    if victim_action == crate::monsters::ACTION_ACTION_15 {
        params.flags |= 0x14;
    }
    if victim_action == crate::monsters::ACTION_DYING {
        params.flags |= 0x10;
    }

    if let Some(events) = ctx.visual_events.as_deref_mut() {
        events.push_death_event(M3DeathVisualEvent {
            tick: ctx.tick,
            object_index: obj_idx,
            object_generation,
            monster_index,
            monster_tag: mons_tag,
            skelmodel_id,
            death_kind,
            is_gibbed,
            impact_origin: origin,
            impact_speed: speed,
            from_behind,
        });
    }

    if let Some(pg) = prgr {
        spawn_projectile_group_ctx(ctx, pg, obj_idx, params);
    }

    params.speed = params.speed.max(0xa);
    if let Some(ammo_proj) = mons.proj_ammo
        && ((mons.flags & 0x40000) == 0
            || ((params.flags & 0x20) != 0
                && ctx
                    .data
                    .proj_defs
                    .get(&ammo_proj)
                    .is_some_and(|p| matches!(p.i16_at(0x32), 8 | 9))))
    {
        let mut ammo_inherited = if (params.flags & 0x200) != 0 {
            InheritedSkmd::from_object(ctx.data, &ctx.objects[obj_idx])
        } else {
            None
        };
        while ctx.monsters[monster_index].ammo_remaining > 0 {
            ctx.monsters[monster_index].ammo_remaining -= 1;
            spawn_projectile_group_part(
                ctx.data,
                ctx.rng,
                ctx.objects,
                ctx.projectiles,
                obj_idx,
                params,
                ammo_proj,
                0x80,
                0x80,
                0,
                ammo_inherited.as_mut(),
                ctx.sound.as_mut(),
                ctx.datum_ids.as_deref_mut(),
            );
        }
    }

    if let Some(coi) = ctx.monsters[monster_index].carried_object.take()
        && let Some(carried_proj) = ctx.objects.get(coi).and_then(|o| o.dormant_proj_tag)
    {
        let mut drop_params = params;
        drop_params.owner_monster = Some(monster_index);
        drop_params.owner_object = Some(coi);
        let mut carried_inherited = if (params.flags & 0x200) != 0 {
            InheritedSkmd::from_object(ctx.data, &ctx.objects[obj_idx])
        } else {
            None
        };
        if let Some(pidx) = spawn_projectile_group_part(
            ctx.data,
            ctx.rng,
            ctx.objects,
            ctx.projectiles,
            obj_idx,
            drop_params,
            carried_proj,
            0x80,
            0x80,
            0,
            carried_inherited.as_mut(),
            ctx.sound.as_mut(),
            ctx.datum_ids.as_deref_mut(),
        ) {
            adopt_dormant_projectile_object(
                ctx.objects,
                ctx.projectiles,
                ctx.datum_ids.as_deref_mut(),
                coi,
                pidx,
                0,
            );
        }
    }

    ctx.objects[obj_idx].flags |= crate::physics::OBJ_FLAG_INACTIVE;
    retarget_after_kill(
        ctx.data,
        ctx.rng,
        ctx.objects,
        ctx.monsters,
        monster_index,
        impact.is_some(),
    );
    for p in ctx.projectiles.iter_mut() {
        let owned_by_dead = p.owner_monster == Some(monster_index)
            || ctx
                .objects
                .get(p.object_index)
                .is_some_and(|o| o.owner_object == Some(obj_idx));
        if owned_by_dead {
            p.visual_owner.get_or_insert(dead_visual);
        }
        if p.owner_monster == Some(monster_index) {
            p.owner_monster = None;
        }
        if p.target_monster == Some(monster_index) {
            p.target_monster = None;
        }
    }
    if let Some(events) = ctx.visual_events.as_deref_mut() {
        for d in &mut events.dormant_projectiles {
            if d.owner_monster == Some(monster_index) {
                d.visual_owner.get_or_insert(dead_visual);
                d.owner_monster = None;
                if let Some(obj) = ctx.objects.get_mut(d.object_index) {
                    obj.dormant_visual_owner.get_or_insert(dead_visual);
                }
            }
        }
    }
    ctx.monsters[monster_index].identifier = 0;
    crate::setup::delete_object_slot_opt(ctx.datum_ids.as_deref_mut(), ctx.objects, obj_idx);
}

pub fn retarget_after_kill(
    data: &M3Data,
    rng: &mut M3Rng,
    objects: &mut [M3Object],
    monsters: &mut [M3Monster],
    monster_index: usize,
    use_standing_action: bool,
) {
    for oi in 0..monsters.len() {
        if !monsters[oi].alive
            || (monsters[oi].flags & crate::monsters::MONS_FLAG_INACTIVE) != 0
            || (use_standing_action
                && (monsters[oi].flags & crate::monsters::MONS_FLAG_HAS_TARGET) == 0)
            || monsters[oi].target != Some(monster_index)
        {
            continue;
        }
        let next_tgt =
            crate::combat::find_nearest_target(data, objects, monsters, oi, Some(monster_index))
                .or_else(|| {
                    crate::combat::find_nearest_target_around_excluded(
                        data,
                        objects,
                        monsters,
                        oi,
                        monster_index,
                    )
                });
        if let Some(next_tgt) = next_tgt {
            let mut fl = monsters[oi].flags & 0xdf5e_fff1;
            if (fl & crate::monsters::MONS_FLAG_TEMP_DEST) == 0 {
                fl &= !crate::monsters::MONS_FLAG_CHASING;
            }
            fl |= 0x8000;
            monsters[oi].flags = fl;
            monsters[oi].flags2 &= !0x8020;
            monsters[oi].target = None;
            let blocked = (monsters[oi].flags2 & 0x100) != 0
                || !crate::combat::are_hostile(data, monsters, oi, next_tgt)
                || (monsters[oi].flags & crate::monsters::MONS_FLAG_MAP_ACTION_MOVE) != 0;
            if blocked {
                monsters[oi].flags2 &= !0x4000;
            } else {
                let my_class = data
                    .monster_defs
                    .get(&monsters[oi].monster_tag)
                    .map_or(0, |d| d.monster_class());
                let other_class = data
                    .monster_defs
                    .get(&monsters[next_tgt].monster_tag)
                    .map_or(0, |d| d.monster_class());
                let retreat = match my_class {
                    4..=6 => true,
                    0 | 3 => other_class == 2,
                    2 => true,
                    _ => false,
                };
                let oidx = monsters[oi].object_index;
                objects[oidx].flags &= !0x0080_0000;
                fl = (fl & 0xde2e_fe7f) | 0x8029;
                if retreat {
                    fl |= 0x0008_0000;
                } else {
                    fl &= !0x0008_0000;
                }
                monsters[oi].flags = fl;
                monsters[oi].flags2 &= 0xffff_7fdf;
                monsters[oi].special_requested = false;
                monsters[oi].target = Some(next_tgt);
            }
        } else {
            let mut fl = monsters[oi].flags & 0xdf5e_fff1;
            if (fl & crate::monsters::MONS_FLAG_TEMP_DEST) == 0 {
                fl &= !crate::monsters::MONS_FLAG_CHASING;
            }
            monsters[oi].flags = fl | 0x8000;
            monsters[oi].flags2 &= !0x8020;
            monsters[oi].target = None;
            if !(8..=17).contains(&monsters[oi].action) {
                crate::monsters::set_monster_action(
                    data,
                    rng,
                    objects,
                    monsters,
                    oi,
                    crate::monsters::ACTION_STANDING,
                    0,
                );
            }
            monsters[oi].waypoint_count = 0;
            monsters[oi].flags &= !0x1000;
            monsters[oi].flags2 &= !0x4000;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bezier_curve_hits_endpoints_and_midpoint() {
        let p0 = [0, 0, 0];
        let p1 = [256, 512, 128];
        let p2 = [768, 512, 128];
        let p3 = [1024, 0, 0];
        assert_eq!(evaluate_bezier_curve(0, p0, p1, p2, p3), p0);
        assert_eq!(evaluate_bezier_curve(256, p0, p1, p2, p3), p3);
        let mid = evaluate_bezier_curve(128, p0, p1, p2, p3);
        assert_eq!(mid[0], 512);
        assert!(mid[1] > 350 && mid[1] <= 400);
        assert!(mid[2] > 80 && mid[2] <= 100);
    }

    #[test]
    fn distance_3d_matches_pythagorean_triple() {
        assert_eq!(distance_3d([0, 0, 0], [300, 400, 0]), 500);
        assert_eq!(distance_3d([100, 200, 300], [100, 200, 300]), 0);
    }
}
