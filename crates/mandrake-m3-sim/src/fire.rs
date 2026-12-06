use crate::combat::{DamageSource, cause_immediate_area_damage_ctx};
use crate::ctx::M3SimCtx;
use crate::data::{DamageDef, M3Data};
use crate::monsters::reset_fire_clock;
use crate::physics::{MeshHeightMode, get_mesh_height};
use crate::rng::M3Rng;
use crate::setup::{M3Monster, M3Object};

const MAX_FIRE_CELLS: usize = 128;

const SITE_TRY_START_FIRE: u32 = 80;
const SITE_NEW_FIRE_CELL: u32 = 81;
const SITE_START_FIRE: u32 = 82;
const SITE_MARK_BURNABLE: u32 = 83;
const SITE_SPREAD_FIRE: u32 = 84;

const IGNITE_CHANCE: [u16; 16] = [
    0, 0, 0, 0, 0xffff, 0xffff, 0xffff, 0xffff, 0xffff, 0xffff, 0, 0xffff, 0xffff, 0xffff, 0xffff,
    0xffff,
];

const SPREAD_CHANCE: [u16; 16] = [
    0, 0, 0, 0, 0x8000, 0, 0x8000, 0, 0, 0x8000, 0, 0x8000, 0, 0, 0x8000, 0x8000,
];

const FIRE_DAMAGE: DamageDef = DamageDef {
    damage_type: 9,
    flags: 0x5000,
    damage_min: 0x40,
    damage_delta: 0x20,
    radius_min: 0x100,
    radius_delta: 0x100,
    rate_of_expansion: 0,
    velocity_scale: 0,
};

#[derive(Debug, Clone, Copy)]
pub struct FireCell {
    pub cx: i16,
    pub cy: i16,
    pub chance: u16,
    pub owner_team: i16,
    pub owner_monster: Option<usize>,
    pub owner_id: i16,
    pub timer: i16,
}

#[derive(Debug, Clone)]
pub struct FireState {
    pub fire_clock: i32,
    pub cells: Vec<Option<FireCell>>,
    pub burned: Vec<bool>,
}

impl FireState {
    pub fn new(data: &M3Data, rng: &mut M3Rng) -> Self {
        let fire_clock = if (data.mesh_flags & 0x0100_0000) != 0 {
            reset_fire_clock(rng)
        } else {
            0
        };
        Self {
            fire_clock,
            cells: Vec::new(),
            burned: data
                .mesh
                .mesh
                .cells
                .iter()
                .map(|c| (c.flags & 0x200) != 0)
                .collect(),
        }
    }

    pub fn is_burned(&self, w: i32, cx: i32, cy: i32) -> bool {
        let idx = (cy * w + cx) as usize;
        self.burned.get(idx).copied().unwrap_or(true)
    }

    pub fn is_actively_burning(&self, cx: i32, cy: i32) -> bool {
        self.cells
            .iter()
            .flatten()
            .any(|c| i32::from(c.cx) == cx && i32::from(c.cy) == cy)
    }

    fn mark_burned(&mut self, w: i32, cx: i32, cy: i32) {
        let idx = (cy * w + cx) as usize;
        if let Some(slot) = self.burned.get_mut(idx) {
            *slot = true;
        }
    }
}

#[derive(Debug, Clone, Copy)]
struct BurnableCandidate {
    cx: i16,
    cy: i16,
    chance: u16,
    owner_team: i16,
    owner_monster: Option<usize>,
    owner_id: i16,
}

fn cell_terrain_flags(data: &M3Data, cx: i32, cy: i32) -> u16 {
    let w = i32::from(data.mesh.mesh.cell_width);
    let h = i32::from(data.mesh.mesh.cell_height);
    if cx < 0 || cy < 0 || cx >= w || cy >= h {
        return 0;
    }
    data.mesh
        .mesh
        .cells
        .get((cy as usize) * (w as usize) + (cx as usize))
        .map_or(0, |c| c.flags)
}

fn tell_nearby_monsters_to_recalculate_paths(
    data: &M3Data,
    objects: &mut [M3Object],
    monsters: &mut [M3Monster],
    object_grid: Option<&crate::setup::ObjectCellGrid>,
    fx: i32,
    fy: i32,
    burning: bool,
) {
    if (data.mesh_flags & 0x0100_0000) == 0 {
        return;
    }
    let w = i32::from(data.mesh.mesh.cell_width);
    let h = i32::from(data.mesh.mesh.cell_height);
    if w <= 0 || h <= 0 {
        return;
    }
    let min_x = (fx - 2).clamp(0, w - 1);
    let max_x = (fx + 2).clamp(0, w - 1);
    let min_y = (fy - 2).clamp(0, h - 1);
    let max_y = (fy + 2).clamp(0, h - 1);
    let max_world_x = w * 512 - 1;
    let max_world_y = h * 512 - 1;

    let apply =
        |objects: &mut [M3Object], monsters: &mut [M3Monster], cy: i32, cx: i32, oi: usize| {
            if objects[oi].owner_type != 2 {
                return;
            }
            let obj_def = objects[oi]
                .object_tag
                .and_then(|t| data.object_defs.get(&t));
            let fire_mod = obj_def.map_or(0x100i16, |d| d.effect_modifiers[4]);
            if fire_mod <= 0 {
                return;
            }
            let Some(mi) = objects[oi].owner_index else {
                return;
            };
            if mi >= monsters.len() || !monsters[mi].alive {
                return;
            }
            monsters[mi].flags |= 0x20;
            if burning
                && !monsters[mi].has_path
                && (monsters[mi].flags & 0x8000_0000) == 0
                && (cx - fx).abs() < 2
                && (cy - fy).abs() < 2
            {
                let dest_x = (objects[oi].x + (cx - fx) * 512).clamp(0, max_world_x);
                let dest_y = (objects[oi].y + (cy - fy) * 512).clamp(0, max_world_y);
                if dest_x != objects[oi].x || dest_y != objects[oi].y {
                    objects[oi].flags &= !0x0080_0000;
                    monsters[mi].flags = (monsters[mi].flags & 0x7f07_b162) | 0x1022;
                    monsters[mi].flags2 &= !0x0003_0600;
                    monsters[mi].attack_target_pos = None;
                    monsters[mi].guard_pos = None;
                    monsters[mi].special_requested = false;
                    monsters[mi].waypoint_count = 1;
                    monsters[mi].waypoint_index = 0;
                    monsters[mi].waypoints = vec![[dest_x, dest_y]];
                }
            }
        };

    if let Some(grid) = object_grid.filter(|g| g.is_initialized()) {
        for cy in min_y..=max_y {
            for cx in min_x..=max_x {
                for oi in grid.iter_cell(cx, cy) {
                    apply(objects, monsters, cy, cx, oi);
                }
            }
        }
        return;
    }

    let mut candidates: Vec<(i32, i32, u32, usize)> = Vec::new();
    for (oi, o) in objects.iter().enumerate() {
        if o.owner_type != 2 {
            continue;
        }
        let cx = o.x >> 9;
        let cy = o.y >> 9;
        if cx < min_x || cx > max_x || cy < min_y || cy > max_y {
            continue;
        }
        candidates.push((cy, cx, o.cell_order, oi));
    }
    candidates.sort_unstable_by(|a, b| {
        a.0.cmp(&b.0)
            .then_with(|| a.1.cmp(&b.1))
            .then_with(|| b.2.cmp(&a.2))
    });

    for (cy, cx, _, oi) in candidates {
        apply(objects, monsters, cy, cx, oi);
    }
}

fn start_fire(
    data: &M3Data,
    rng: &mut M3Rng,
    fire: &mut FireState,
    objects: &mut [M3Object],
    monsters: &mut [M3Monster],
    object_grid: Option<&crate::setup::ObjectCellGrid>,
    cand: BurnableCandidate,
) {
    let w = i32::from(data.mesh.mesh.cell_width);
    fire.mark_burned(w, i32::from(cand.cx), i32::from(cand.cy));

    let slot = if let Some(idx) = fire.cells.iter().position(Option::is_none) {
        Some(idx)
    } else if fire.cells.len() < MAX_FIRE_CELLS {
        fire.cells.push(None);
        Some(fire.cells.len() - 1)
    } else {
        None
    };

    if let Some(idx) = slot {
        let timer = ((u32::from(rng.draw(SITE_NEW_FIRE_CELL)) * 0x78) >> 16) as i16 + 0x5a;
        fire.cells[idx] = Some(FireCell {
            cx: cand.cx,
            cy: cand.cy,
            chance: cand.chance,
            owner_team: cand.owner_team,
            owner_monster: cand.owner_monster,
            owner_id: cand.owner_id,
            timer,
        });
        tell_nearby_monsters_to_recalculate_paths(
            data,
            objects,
            monsters,
            object_grid,
            i32::from(cand.cx),
            i32::from(cand.cy),
            true,
        );
        let _ = rng.draw(SITE_START_FIRE);
    }
}

#[derive(Clone, Copy, Debug)]
pub struct FireOwner {
    pub team: i16,
    pub monster: Option<usize>,
    pub id: i16,
}

pub fn try_to_start_fire(
    data: &M3Data,
    rng: &mut M3Rng,
    fire: &mut FireState,
    objects: &mut [M3Object],
    monsters: &mut [M3Monster],
    owner: FireOwner,
    cell: [i32; 2],
) {
    try_to_start_fire_with_grid(data, rng, fire, objects, monsters, None, owner, cell);
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn try_to_start_fire_with_grid(
    data: &M3Data,
    rng: &mut M3Rng,
    fire: &mut FireState,
    objects: &mut [M3Object],
    monsters: &mut [M3Monster],
    object_grid: Option<&crate::setup::ObjectCellGrid>,
    owner: FireOwner,
    cell: [i32; 2],
) {
    let [cx, cy] = cell;
    if (data.mesh_flags & 0x0100_0000) == 0 {
        return;
    }
    let w = i32::from(data.mesh.mesh.cell_width);
    let h = i32::from(data.mesh.mesh.cell_height);
    if cx < 0 || cx >= w || cy < 0 || cy >= h {
        return;
    }
    if fire.is_burned(w, cx, cy) {
        return;
    }
    let flags = cell_terrain_flags(data, cx, cy);
    let c1 = IGNITE_CHANCE[((flags >> 4) & 0xf) as usize];
    let c2 = IGNITE_CHANCE[(flags & 0xf) as usize];
    let threshold = (u32::from(c1) + u32::from(c2)) >> 1;
    if u32::from(rng.draw(SITE_TRY_START_FIRE)) <= threshold {
        start_fire(
            data,
            rng,
            fire,
            objects,
            monsters,
            object_grid,
            BurnableCandidate {
                cx: cx as i16,
                cy: cy as i16,
                chance: 0xffff,
                owner_team: owner.team,
                owner_monster: owner.monster,
                owner_id: owner.id,
            },
        );
    }
}

fn mark_as_burnable(
    data: &M3Data,
    rng: &mut M3Rng,
    fire: &FireState,
    burnable: &mut Vec<BurnableCandidate>,
    cell: [i32; 2],
    chance: u16,
    owner: FireOwner,
) {
    let [cx, cy] = cell;
    let w = i32::from(data.mesh.mesh.cell_width);
    let h = i32::from(data.mesh.mesh.cell_height);
    if cx < 0 || cx >= w || cy < 0 || cy >= h {
        return;
    }
    if fire.is_burned(w, cx, cy) {
        return;
    }
    if rng.draw(SITE_MARK_BURNABLE) < chance {
        let next_chance = chance.saturating_sub(0x5555);
        for existing in burnable.iter_mut() {
            if i32::from(existing.cx) == cx && i32::from(existing.cy) == cy {
                if next_chance > existing.chance {
                    existing.chance = next_chance;
                }
                return;
            }
        }
        if burnable.len() < MAX_FIRE_CELLS {
            burnable.push(BurnableCandidate {
                cx: cx as i16,
                cy: cy as i16,
                chance: next_chance,
                owner_team: owner.team,
                owner_monster: owner.monster,
                owner_id: owner.id,
            });
        }
    }
}

pub(crate) fn update_fire(ctx: &mut M3SimCtx<'_>, fire: &mut FireState) {
    if (ctx.data.mesh_flags & 0x0100_0000) == 0 {
        return;
    }
    fire.fire_clock -= 1;
    let spread_tick = fire.fire_clock < 1;
    if spread_tick {
        fire.fire_clock = reset_fire_clock(ctx.rng);
    }

    let mut burnable: Vec<BurnableCandidate> = Vec::new();
    let count = fire.cells.len();
    for slot_idx in 0..count {
        let Some(mut cell) = fire.cells[slot_idx] else {
            continue;
        };
        if (ctx.tick & 7) == (slot_idx as u32 & 7) {
            let ox = i32::from(cell.cx) * 512 + 256;
            let oy = i32::from(cell.cy) * 512 + 256;
            let oz = get_mesh_height(&ctx.data.mesh.mesh, ox, oy, MeshHeightMode::Physical);
            cause_immediate_area_damage_ctx(
                ctx,
                &FIRE_DAMAGE,
                DamageSource {
                    attacker_idx: cell.owner_monster,
                    attacker_team: cell.owner_team,
                    origin: [ox, oy, oz],
                },
                None,
                false,
                0,
            );
        }
        if spread_tick {
            let cx = i32::from(cell.cx);
            let cy = i32::from(cell.cy);
            let owner = FireOwner {
                team: cell.owner_team,
                monster: cell.owner_monster,
                id: cell.owner_id,
            };
            for (nx, ny) in [(cx - 1, cy), (cx + 1, cy), (cx, cy - 1), (cx, cy + 1)] {
                mark_as_burnable(
                    ctx.data,
                    ctx.rng,
                    fire,
                    &mut burnable,
                    [nx, ny],
                    cell.chance,
                    owner,
                );
            }
        }
        cell.timer -= 1;
        if cell.timer < 0 {
            fire.cells[slot_idx] = None;
            tell_nearby_monsters_to_recalculate_paths(
                ctx.data,
                ctx.objects,
                ctx.monsters,
                ctx.datum_ids.as_deref().map(|d| &d.object_grid),
                i32::from(cell.cx),
                i32::from(cell.cy),
                false,
            );
        } else {
            fire.cells[slot_idx] = Some(cell);
        }
    }

    if spread_tick {
        let object_grid = ctx.datum_ids.as_deref().map(|d| &d.object_grid);
        for cand in burnable {
            let flags = cell_terrain_flags(ctx.data, i32::from(cand.cx), i32::from(cand.cy));
            let c1 = SPREAD_CHANCE[((flags >> 4) & 0xf) as usize];
            let c2 = SPREAD_CHANCE[(flags & 0xf) as usize];
            let threshold = (u32::from(c1) + u32::from(c2)) >> 1;
            if u32::from(ctx.rng.draw(SITE_SPREAD_FIRE)) <= threshold {
                start_fire(
                    ctx.data,
                    ctx.rng,
                    fire,
                    ctx.objects,
                    ctx.monsters,
                    object_grid,
                    cand,
                );
            }
        }
    }
}
