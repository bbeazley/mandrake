use mandrake_rec::WORLD_UNITS_PER_CELL;
use mandrake_sim::engine_move::distance2d;
use mandrake_sim::engine_rng::EngineWorld;
use mandrake_sim::passability::{
    CELL_KILLED, CELL_MEDIA, TERRAIN_FLYING_IMPASSABLE, TERRAIN_WALKING_IMPASSABLE,
    cell_terrain_types,
};

pub const TILE_CELLS: i32 = 4;
pub const TILE_WORLD_UNITS: i32 = TILE_CELLS * WORLD_UNITS_PER_CELL;

const DEEP_MEDIA_THRESHOLD_WU: i32 = 96;
const MIN_WALKABLE_PER_MILLE: u16 = 450;
const TERRAIN_DEEP_MEDIA_NIBBLE: usize = 3;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum MediaDepth {
    Dry,
    Shallow,
    Deep,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CoarseTile {
    pub tile_x: i32,
    pub tile_y: i32,
    pub center: (i32, i32),
    pub passable_per_mille: u16,
    pub mean_z: i32,
    pub media: MediaDepth,
}

impl CoarseTile {
    pub fn is_walkable(&self) -> bool {
        self.passable_per_mille >= MIN_WALKABLE_PER_MILLE
    }
}

#[derive(Debug, Clone)]
pub struct TerrainGrid {
    cell_width: i32,
    cell_height: i32,
    grid_width: usize,
    grid_height: usize,
    tiles: Vec<CoarseTile>,
}

#[derive(Debug, Clone, Default)]
pub struct InfluenceGrid {
    pub enemy_threat: Vec<i32>,
    pub friendly_presence: Vec<i32>,
}

impl TerrainGrid {
    pub fn from_world(world: &EngineWorld) -> Self {
        let cell_width = if world.cells.width > 0 {
            world.cells.width
        } else if world.mesh_cells.0 > 0 {
            world.mesh_cells.0
        } else {
            32
        };
        let cell_height = if world.cells.height > 0 {
            world.cells.height
        } else if world.mesh_cells.1 > 0 {
            world.mesh_cells.1
        } else {
            32
        };

        let grid_width = ((cell_width + TILE_CELLS - 1) / TILE_CELLS).max(1) as usize;
        let grid_height = ((cell_height + TILE_CELLS - 1) / TILE_CELLS).max(1) as usize;
        let has_real_cells =
            world.cells.width > 0 && world.cells.height > 0 && !world.cells.flags.is_empty();
        let has_coverage_spans =
            world.media.width > 0 && world.media.rows.iter().any(|row| row.len() > 1);

        let map_w_wu = cell_width * WORLD_UNITS_PER_CELL;
        let map_h_wu = cell_height * WORLD_UNITS_PER_CELL;

        let mut tiles = Vec::with_capacity(grid_width * grid_height);
        for ty in 0..grid_height as i32 {
            for tx in 0..grid_width as i32 {
                let cx0 = tx * TILE_CELLS;
                let cy0 = ty * TILE_CELLS;
                let cx1 = (cx0 + TILE_CELLS).min(cell_width);
                let cy1 = (cy0 + TILE_CELLS).min(cell_height);

                let center_x = ((cx0 + cx1) * WORLD_UNITS_PER_CELL / 2).clamp(
                    WORLD_UNITS_PER_CELL / 2,
                    (map_w_wu - WORLD_UNITS_PER_CELL / 2).max(WORLD_UNITS_PER_CELL / 2),
                );
                let center_y = ((cy0 + cy1) * WORLD_UNITS_PER_CELL / 2).clamp(
                    WORLD_UNITS_PER_CELL / 2,
                    (map_h_wu - WORLD_UNITS_PER_CELL / 2).max(WORLD_UNITS_PER_CELL / 2),
                );

                if !has_real_cells {
                    tiles.push(CoarseTile {
                        tile_x: tx,
                        tile_y: ty,
                        center: (center_x, center_y),
                        passable_per_mille: 1000,
                        mean_z: 0,
                        media: MediaDepth::Dry,
                    });
                    continue;
                }

                let mut total_halves = 0i32;
                let mut walkable_halves = 0i32;
                let mut z_sum = 0i64;
                let mut z_count = 0i64;
                let mut z_all_sum = 0i64;
                let mut z_all_count = 0i64;
                let mut shallow_cells = 0i32;
                let mut deep_cells = 0i32;

                for cy in cy0..cy1 {
                    for cx in cx0..cx1 {
                        let idx = world.cells.cell_index(cx, cy);
                        let flags = world.cells.flags.get(idx).copied().unwrap_or(0);
                        let (phys_h, media_h) = world
                            .heights
                            .get(idx)
                            .map_or((0i32, 0i32), |&(p, m)| (i32::from(p), i32::from(m)));

                        z_all_sum += i64::from(phys_h);
                        z_all_count += 1;
                        total_halves += 2;

                        if flags & CELL_KILLED != 0 {
                            continue;
                        }

                        let (hi, lo) = cell_terrain_types(flags);
                        let hi_walk = is_nibble_walkable(hi);
                        let lo_walk = is_nibble_walkable(lo);
                        if hi_walk {
                            walkable_halves += 1;
                        }
                        if lo_walk {
                            walkable_halves += 1;
                        }
                        if hi_walk || lo_walk {
                            z_sum += i64::from(phys_h);
                            z_count += 1;
                        }

                        match classify_cell_media(
                            world,
                            cx,
                            cy,
                            flags,
                            phys_h,
                            media_h,
                            has_coverage_spans,
                        ) {
                            MediaDepth::Dry => {}
                            MediaDepth::Shallow => shallow_cells += 1,
                            MediaDepth::Deep => deep_cells += 1,
                        }
                    }
                }

                let passable_per_mille = if total_halves > 0 {
                    ((walkable_halves * 1000) / total_halves).clamp(0, 1000) as u16
                } else {
                    0
                };
                let mean_z = if z_count > 0 {
                    (z_sum / z_count) as i32
                } else if z_all_count > 0 {
                    (z_all_sum / z_all_count) as i32
                } else {
                    0
                };
                let media = if deep_cells > 0 {
                    MediaDepth::Deep
                } else if shallow_cells > 0 {
                    MediaDepth::Shallow
                } else {
                    MediaDepth::Dry
                };

                tiles.push(CoarseTile {
                    tile_x: tx,
                    tile_y: ty,
                    center: (center_x, center_y),
                    passable_per_mille,
                    mean_z,
                    media,
                });
            }
        }

        Self {
            cell_width,
            cell_height,
            grid_width,
            grid_height,
            tiles,
        }
    }

    pub fn matches_world(&self, world: &EngineWorld) -> bool {
        let cw = if world.cells.width > 0 {
            world.cells.width
        } else if world.mesh_cells.0 > 0 {
            world.mesh_cells.0
        } else {
            32
        };
        let ch = if world.cells.height > 0 {
            world.cells.height
        } else if world.mesh_cells.1 > 0 {
            world.mesh_cells.1
        } else {
            32
        };
        self.cell_width == cw && self.cell_height == ch
    }

    pub fn grid_dimensions(&self) -> (usize, usize) {
        (self.grid_width, self.grid_height)
    }

    pub fn tiles(&self) -> &[CoarseTile] {
        &self.tiles
    }

    pub fn tile(&self, tx: usize, ty: usize) -> Option<&CoarseTile> {
        if tx >= self.grid_width || ty >= self.grid_height {
            return None;
        }
        self.tiles.get(ty * self.grid_width + tx)
    }

    pub fn tile_index_at_world(&self, x: i32, y: i32) -> usize {
        let tx = (x / TILE_WORLD_UNITS).clamp(0, self.grid_width as i32 - 1) as usize;
        let ty = (y / TILE_WORLD_UNITS).clamp(0, self.grid_height as i32 - 1) as usize;
        ty * self.grid_width + tx
    }

    pub fn tile_at_world(&self, x: i32, y: i32) -> &CoarseTile {
        let idx = self.tile_index_at_world(x, y);
        &self.tiles[idx]
    }

    pub fn build_influence(
        &self,
        friendly_units: &[((i32, i32), i32)],
        enemy_units: &[((i32, i32), i32)],
    ) -> InfluenceGrid {
        let len = self.tiles.len();
        let mut grid = InfluenceGrid {
            enemy_threat: vec![0; len],
            friendly_presence: vec![0; len],
        };
        let influence_radius = 10 * WORLD_UNITS_PER_CELL;

        for (idx, tile) in self.tiles.iter().enumerate() {
            let mut threat = 0i32;
            for &(epos, eval) in enemy_units {
                let d = distance2d(tile.center.0 - epos.0, tile.center.1 - epos.1);
                if d < influence_radius {
                    let weight = influence_radius - d;
                    threat = threat.saturating_add(
                        ((i64::from(eval) * i64::from(weight)) / i64::from(influence_radius))
                            as i32,
                    );
                }
            }
            let mut friendly = 0i32;
            for &(fpos, fval) in friendly_units {
                let d = distance2d(tile.center.0 - fpos.0, tile.center.1 - fpos.1);
                if d < influence_radius {
                    let weight = influence_radius - d;
                    friendly = friendly.saturating_add(
                        ((i64::from(fval) * i64::from(weight)) / i64::from(influence_radius))
                            as i32,
                    );
                }
            }
            grid.enemy_threat[idx] = threat;
            grid.friendly_presence[idx] = friendly;
        }

        grid
    }

    pub fn choose_vanguard_anchor(
        &self,
        origin: (i32, i32),
        goal: (i32, i32),
        max_step_wu: i32,
        influence: &InfluenceGrid,
    ) -> (i32, i32) {
        let dist_to_goal = distance2d(goal.0 - origin.0, goal.1 - origin.1);
        if dist_to_goal <= 7 * WORLD_UNITS_PER_CELL {
            let goal_tile = self.tile_at_world(goal.0, goal.1);
            if goal_tile.is_walkable() && goal_tile.media != MediaDepth::Deep {
                return goal;
            }
        }
        let desired = if dist_to_goal <= max_step_wu || max_step_wu <= 0 {
            goal
        } else {
            let dx =
                i64::from(goal.0 - origin.0) * i64::from(max_step_wu) / i64::from(dist_to_goal);
            let dy =
                i64::from(goal.1 - origin.1) * i64::from(max_step_wu) / i64::from(dist_to_goal);
            (origin.0 + dx as i32, origin.1 + dy as i32)
        };

        let search_radius = 6 * WORLD_UNITS_PER_CELL;
        let mut best: Option<(i64, (i32, i32))> = None;
        for (idx, tile) in self.tiles.iter().enumerate() {
            if !tile.is_walkable() {
                continue;
            }
            let d = distance2d(tile.center.0 - desired.0, tile.center.1 - desired.1);
            if d > search_radius {
                continue;
            }
            let media_penalty = match tile.media {
                MediaDepth::Dry => 0i64,
                MediaDepth::Shallow => 300,
                MediaDepth::Deep => 2_500,
            };
            let score =
                -i64::from(d) + i64::from(tile.mean_z) * 2 + i64::from(tile.passable_per_mille) / 2
                    - i64::from(influence.enemy_threat[idx]) / 4
                    - media_penalty;
            if best.is_none_or(|(b, _)| score > b) {
                best = Some((score, tile.center));
            }
        }
        best.map_or(desired, |(_, pos)| pos)
    }

    pub fn choose_support_perch(
        &self,
        vanguard_pos: (i32, i32),
        threat_pos: (i32, i32),
        forbid_deep_media: bool,
        max_weapon_range: i32,
        influence: &InfluenceGrid,
    ) -> (i32, i32) {
        self.choose_support_perch_with_los(
            None,
            vanguard_pos,
            threat_pos,
            forbid_deep_media,
            max_weapon_range,
            false,
            5 * WORLD_UNITS_PER_CELL,
            4,
            influence,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn choose_support_perch_with_los(
        &self,
        world: Option<&EngineWorld>,
        vanguard_pos: (i32, i32),
        threat_pos: (i32, i32),
        forbid_deep_media: bool,
        max_weapon_range: i32,
        high_arc: bool,
        ideal_back_wu: i32,
        elevation_weight: i32,
        influence: &InfluenceGrid,
    ) -> (i32, i32) {
        let vx = vanguard_pos.0 - threat_pos.0;
        let vy = vanguard_pos.1 - threat_pos.1;
        let vlen = distance2d(vx, vy).max(1);
        let ideal_back = ideal_back_wu.clamp(3 * WORLD_UNITS_PER_CELL, 9 * WORLD_UNITS_PER_CELL);
        let ideal = (
            vanguard_pos.0 + ((i64::from(vx) * i64::from(ideal_back)) / i64::from(vlen)) as i32,
            vanguard_pos.1 + ((i64::from(vy) * i64::from(ideal_back)) / i64::from(vlen)) as i32,
        );

        let min_behind = 3 * WORLD_UNITS_PER_CELL;
        let max_behind = 9 * WORLD_UNITS_PER_CELL;
        let effective_range = max_weapon_range.max(6 * WORLD_UNITS_PER_CELL);
        let threat_z = world.map_or(self.tile_at_world(threat_pos.0, threat_pos.1).mean_z, |w| {
            sample_ground_z(w, threat_pos)
        });
        let elev_w = i64::from(elevation_weight.max(1));

        let mut best: Option<(i64, (i32, i32))> = None;
        for (idx, tile) in self.tiles.iter().enumerate() {
            if !tile.is_walkable() {
                continue;
            }
            if forbid_deep_media && tile.media == MediaDepth::Deep {
                continue;
            }
            let dist_vanguard = distance2d(
                tile.center.0 - vanguard_pos.0,
                tile.center.1 - vanguard_pos.1,
            );
            if !(min_behind..=max_behind).contains(&dist_vanguard) {
                continue;
            }
            let dist_ideal = distance2d(tile.center.0 - ideal.0, tile.center.1 - ideal.1);
            if dist_ideal > 8 * WORLD_UNITS_PER_CELL {
                continue;
            }
            let dist_threat =
                distance2d(tile.center.0 - threat_pos.0, tile.center.1 - threat_pos.1);
            let range_penalty = if dist_threat > effective_range + 2 * WORLD_UNITS_PER_CELL {
                i64::from(dist_threat - effective_range)
            } else if dist_threat < 3 * WORLD_UNITS_PER_CELL {
                3_000
            } else {
                0
            };
            let los_penalty = if let Some(w) = world
                && !has_clear_ballistic_los(
                    w,
                    tile.center,
                    tile.mean_z,
                    threat_pos,
                    threat_z,
                    high_arc,
                ) {
                6_000i64
            } else {
                0
            };
            let media_bonus = match tile.media {
                MediaDepth::Dry => 1_200i64,
                MediaDepth::Shallow => -400,
                MediaDepth::Deep => -8_000,
            };
            let score = media_bonus + i64::from(tile.mean_z) * elev_w
                - i64::from(dist_ideal)
                - i64::from(influence.enemy_threat[idx])
                - range_penalty
                - los_penalty;
            if best.is_none_or(|(b, _)| score > b) {
                best = Some((score, tile.center));
            }
        }

        if let Some((_, pos)) = best {
            return pos;
        }

        let mut fallback: Option<(i64, (i32, i32))> = None;
        for (idx, tile) in self.tiles.iter().enumerate() {
            if !tile.is_walkable() || (forbid_deep_media && tile.media == MediaDepth::Deep) {
                continue;
            }
            let dist_ideal = distance2d(tile.center.0 - ideal.0, tile.center.1 - ideal.1);
            let media_bonus = if tile.media == MediaDepth::Dry {
                1_000i64
            } else {
                0
            };
            let los_penalty = if let Some(w) = world
                && !has_clear_ballistic_los(
                    w,
                    tile.center,
                    tile.mean_z,
                    threat_pos,
                    threat_z,
                    high_arc,
                ) {
                4_000i64
            } else {
                0
            };
            let score = media_bonus + i64::from(tile.mean_z) * 3
                - i64::from(dist_ideal)
                - i64::from(influence.enemy_threat[idx])
                - los_penalty;
            if fallback.is_none_or(|(b, _)| score > b) {
                fallback = Some((score, tile.center));
            }
        }
        fallback.map_or(ideal, |(_, pos)| pos)
    }

    pub fn choose_high_ground_staging(
        &self,
        army_center: (i32, i32),
        reference_pos: (i32, i32),
        min_standoff_wu: i32,
        max_standoff_wu: i32,
        influence: &InfluenceGrid,
    ) -> (i32, i32) {
        let mut best: Option<(i64, (i32, i32))> = None;
        for (idx, tile) in self.tiles.iter().enumerate() {
            if !tile.is_walkable() || tile.media == MediaDepth::Deep {
                continue;
            }
            let d_ref = distance2d(
                tile.center.0 - reference_pos.0,
                tile.center.1 - reference_pos.1,
            );
            if d_ref < min_standoff_wu || d_ref > max_standoff_wu {
                continue;
            }
            let d_army = distance2d(tile.center.0 - army_center.0, tile.center.1 - army_center.1);
            let dry_bonus = if tile.media == MediaDepth::Dry {
                800i64
            } else {
                0
            };
            let score = dry_bonus + i64::from(tile.mean_z) * 5
                - i64::from(d_army) / 2
                - i64::from(influence.enemy_threat[idx]) * 2;
            if best.is_none_or(|(b, _)| score > b) {
                best = Some((score, tile.center));
            }
        }
        best.map_or(army_center, |(_, pos)| pos)
    }

    pub fn corridor_approach_penalty(&self, origin: (i32, i32), goal: (i32, i32)) -> (i32, u16) {
        let origin_tile = self.tile_at_world(origin.0, origin.1);
        let goal_tile = self.tile_at_world(goal.0, goal.1);
        let dist = distance2d(goal.0 - origin.0, goal.1 - origin.1);
        let steps = (dist / (TILE_WORLD_UNITS / 2)).max(1);
        let mut max_z = goal_tile.mean_z;
        let mut min_passable = origin_tile
            .passable_per_mille
            .min(goal_tile.passable_per_mille);

        for i in 1..steps {
            let sx = origin.0
                + ((i64::from(goal.0 - origin.0) * i64::from(i)) / i64::from(steps)) as i32;
            let sy = origin.1
                + ((i64::from(goal.1 - origin.1) * i64::from(i)) / i64::from(steps)) as i32;
            let tile = self.tile_at_world(sx, sy);
            max_z = max_z.max(tile.mean_z);
            min_passable = min_passable.min(tile.passable_per_mille);
        }

        let climb = (max_z - origin_tile.mean_z).max(0);
        (climb, min_passable)
    }

    pub fn corridor_has_wet_crossing(&self, origin: (i32, i32), goal: (i32, i32)) -> bool {
        let dist = distance2d(goal.0 - origin.0, goal.1 - origin.1);
        let steps = (dist / (TILE_WORLD_UNITS / 2)).max(1);
        for i in 1..=steps {
            let sx = origin.0
                + ((i64::from(goal.0 - origin.0) * i64::from(i)) / i64::from(steps)) as i32;
            let sy = origin.1
                + ((i64::from(goal.1 - origin.1) * i64::from(i)) / i64::from(steps)) as i32;
            if self.tile_at_world(sx, sy).media != MediaDepth::Dry {
                return true;
            }
        }
        false
    }
}

pub fn sample_ground_z(world: &EngineWorld, pos: (i32, i32)) -> i32 {
    if world.cells.width <= 0 || world.cells.height <= 0 || world.heights.is_empty() {
        return 0;
    }
    let cx = (pos.0 >> 9).clamp(0, world.cells.width - 1);
    let cy = (pos.1 >> 9).clamp(0, world.cells.height - 1);
    let idx = world.cells.cell_index(cx, cy);
    world.heights.get(idx).map_or(0, |&(p, _)| i32::from(p))
}

pub fn is_point_wet_for_explosives(world: &EngineWorld, pos: (i32, i32)) -> bool {
    if world.cells.width <= 0 || world.cells.height <= 0 || world.cells.flags.is_empty() {
        return false;
    }
    let cx = pos.0 >> 9;
    let cy = pos.1 >> 9;
    if cx < 0 || cy < 0 || cx >= world.cells.width || cy >= world.cells.height {
        return false;
    }
    let idx = world.cells.cell_index(cx, cy);
    let flags = world.cells.flags.get(idx).copied().unwrap_or(0);
    let (phys_h, media_h) = world
        .heights
        .get(idx)
        .map_or((0i32, 0i32), |&(p, m)| (i32::from(p), i32::from(m)));
    let has_coverage_spans =
        world.media.width > 0 && world.media.rows.iter().any(|row| row.len() > 1);
    if has_coverage_spans && !world.media.point_is_media(pos.0, pos.1) && media_h <= phys_h {
        return false;
    }
    classify_cell_media(world, cx, cy, flags, phys_h, media_h, has_coverage_spans)
        != MediaDepth::Dry
}

pub fn has_clear_ballistic_los(
    world: &EngineWorld,
    shooter_pos: (i32, i32),
    shooter_z: i32,
    target_pos: (i32, i32),
    target_z: i32,
    high_arc: bool,
) -> bool {
    if world.cells.width <= 0 || world.cells.height <= 0 || world.heights.is_empty() {
        return true;
    }
    let dx = target_pos.0 - shooter_pos.0;
    let dy = target_pos.1 - shooter_pos.1;
    let total_dist = distance2d(dx, dy);
    if total_dist <= WORLD_UNITS_PER_CELL {
        return true;
    }

    let z0 = shooter_z + 192;
    let z1 = target_z + 192;
    let apex = if high_arc {
        (total_dist / 4).clamp(160, 4 * WORLD_UNITS_PER_CELL)
    } else {
        (((i64::from(total_dist) * i64::from(total_dist)) / 330_000) as i32).clamp(16, 220)
    };
    let steps = (total_dist / WORLD_UNITS_PER_CELL).max(2);
    let steps_i64 = i64::from(steps);
    let steps_sq = steps_i64 * steps_i64;

    for i in 1..steps {
        let i_i64 = i64::from(i);
        let sx = shooter_pos.0 + ((i64::from(dx) * i_i64) / steps_i64) as i32;
        let sy = shooter_pos.1 + ((i64::from(dy) * i_i64) / steps_i64) as i32;
        let ground_z = sample_ground_z(world, (sx, sy));
        let z_lin = z0 + ((i64::from(z1 - z0) * i_i64) / steps_i64) as i32;
        let arch = ((4 * i64::from(apex) * i_i64 * (steps_i64 - i_i64)) / steps_sq) as i32;
        if ground_z > z_lin + arch {
            return false;
        }
    }

    true
}

fn is_nibble_walkable(t: usize) -> bool {
    t != TERRAIN_WALKING_IMPASSABLE
        && t != TERRAIN_FLYING_IMPASSABLE
        && t != TERRAIN_DEEP_MEDIA_NIBBLE
}

fn classify_cell_media(
    world: &EngineWorld,
    cx: i32,
    cy: i32,
    flags: u16,
    phys_h: i32,
    media_h: i32,
    has_coverage_spans: bool,
) -> MediaDepth {
    let depth = media_h - phys_h;
    let flag_media = flags & CELL_MEDIA != 0;
    if !flag_media && depth <= 0 {
        return MediaDepth::Dry;
    }
    if has_coverage_spans && depth <= 0 {
        let wx = cx * WORLD_UNITS_PER_CELL + WORLD_UNITS_PER_CELL / 2;
        let wy = cy * WORLD_UNITS_PER_CELL + WORLD_UNITS_PER_CELL / 2;
        if !world.media.point_is_media(wx, wy) {
            return MediaDepth::Dry;
        }
    }
    if depth >= DEEP_MEDIA_THRESHOLD_WU {
        return MediaDepth::Deep;
    }
    if depth <= 0 && flag_media {
        let (hi, lo) = cell_terrain_types(flags);
        if (1..=3).contains(&hi) || (1..=3).contains(&lo) {
            return MediaDepth::Deep;
        }
    }
    MediaDepth::Shallow
}
