use std::cmp::Ordering;
use std::collections::BinaryHeap;

use mandrake_rec::{MAX_WAYPOINTS, WORLD_UNITS_PER_CELL};
use mandrake_sim::engine_move::distance2d;
use mandrake_sim::engine_rng::EngineWorld;

use crate::myth2::{self, Myth2EngineWorldView};
use crate::world::BotWorldView;

pub const TILE_CELLS: i32 = 4;
pub const TILE_WORLD_UNITS: i32 = TILE_CELLS * WORLD_UNITS_PER_CELL;

const MIN_WALKABLE_PER_MILLE: u16 = 450;
const BASE_ORTHO_COST: i32 = 10;
const BASE_DIAG_COST: i32 = 14;
const WET_TILE_PENALTY: i32 = 100;
const MAX_ASTAR_EXPANSIONS: usize = 2048;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PathOptions {
    pub avoid_wet: bool,
    pub enemy_threat_weight: i32,
    pub max_waypoints: usize,
}

impl Default for PathOptions {
    fn default() -> Self {
        Self {
            avoid_wet: false,
            enemy_threat_weight: 0,
            max_waypoints: MAX_WAYPOINTS,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct AStarNode {
    f: i32,
    g: i32,
    idx: usize,
}

impl Ord for AStarNode {
    fn cmp(&self, other: &Self) -> Ordering {
        other
            .f
            .cmp(&self.f)
            .then_with(|| self.g.cmp(&other.g))
            .then_with(|| other.idx.cmp(&self.idx))
    }
}

impl PartialOrd for AStarNode {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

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
    pub fn from_world_view<W: BotWorldView + ?Sized>(world: &W) -> Self {
        let (cell_width, cell_height) = world.map_cells();
        let cell_width = cell_width.max(1);
        let cell_height = cell_height.max(1);

        let grid_width = ((cell_width + TILE_CELLS - 1) / TILE_CELLS).max(1) as usize;
        let grid_height = ((cell_height + TILE_CELLS - 1) / TILE_CELLS).max(1) as usize;
        let has_real_cells = world.has_terrain_cells();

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
                        let sample = world.sample_cell_terrain(cx, cy);
                        z_all_sum += i64::from(sample.ground_z);
                        z_all_count += 1;
                        total_halves += 2;

                        if sample.killed {
                            continue;
                        }

                        let halves = i32::from(sample.walkable_halves.min(2));
                        let non_deep_halves = if sample.media == MediaDepth::Deep {
                            0
                        } else {
                            halves
                        };
                        walkable_halves += non_deep_halves;
                        if non_deep_halves > 0 {
                            z_sum += i64::from(sample.ground_z);
                            z_count += 1;
                        }

                        match sample.media {
                            MediaDepth::Dry => {}
                            MediaDepth::Shallow => shallow_cells += 1,
                            MediaDepth::Deep => deep_cells += 1,
                        }
                    }
                }

                let total_cells = total_halves / 2;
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
                let media = if deep_cells > 0
                    && (deep_cells * 2 >= total_cells
                        || passable_per_mille < MIN_WALKABLE_PER_MILLE)
                {
                    MediaDepth::Deep
                } else if shallow_cells > 0 || deep_cells > 0 {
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

    pub fn from_world(world: &EngineWorld) -> Self {
        Self::from_world_view(&Myth2EngineWorldView::new(world))
    }

    pub fn from_tiles(
        cell_width: i32,
        cell_height: i32,
        grid_width: usize,
        grid_height: usize,
        tiles: Vec<CoarseTile>,
    ) -> Self {
        debug_assert_eq!(tiles.len(), grid_width.saturating_mul(grid_height));
        Self {
            cell_width: cell_width.max(1),
            cell_height: cell_height.max(1),
            grid_width,
            grid_height,
            tiles,
        }
    }

    pub fn matches_world_view<W: BotWorldView + ?Sized>(&self, world: &W) -> bool {
        let (cw, ch) = world.map_cells();
        self.cell_width == cw.max(1) && self.cell_height == ch.max(1)
    }

    pub fn matches_world(&self, world: &EngineWorld) -> bool {
        self.matches_world_view(&Myth2EngineWorldView::new(world))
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
        let mut grid = InfluenceGrid::default();
        self.build_influence_into(friendly_units, enemy_units, &mut grid);
        grid
    }

    pub fn build_influence_into(
        &self,
        friendly_units: &[((i32, i32), i32)],
        enemy_units: &[((i32, i32), i32)],
        grid: &mut InfluenceGrid,
    ) {
        let len = self.tiles.len();
        grid.enemy_threat.resize(len, 0);
        grid.enemy_threat.fill(0);
        grid.friendly_presence.resize(len, 0);
        grid.friendly_presence.fill(0);
        if len == 0 || self.grid_width == 0 || self.grid_height == 0 {
            return;
        }
        self.stamp_influence(enemy_units, &mut grid.enemy_threat);
        self.stamp_influence(friendly_units, &mut grid.friendly_presence);
    }

    fn stamp_influence(&self, units: &[((i32, i32), i32)], out: &mut [i32]) {
        let influence_radius = 10 * WORLD_UNITS_PER_CELL;
        let radius64 = i64::from(influence_radius);
        let tile_wu = i64::from(TILE_WORLD_UNITS);
        let last_tx = self.grid_width as i64 - 1;
        let last_ty = self.grid_height as i64 - 1;

        for &(pos, val) in units {
            let min_tx = (i64::from(pos.0) - radius64).div_euclid(tile_wu);
            let max_tx = (i64::from(pos.0) + radius64).div_euclid(tile_wu);
            let min_ty = (i64::from(pos.1) - radius64).div_euclid(tile_wu);
            let max_ty = (i64::from(pos.1) + radius64).div_euclid(tile_wu);
            if max_tx < 0 || min_tx > last_tx || max_ty < 0 || min_ty > last_ty {
                continue;
            }
            let x0 = min_tx.max(0) as usize;
            let x1 = max_tx.min(last_tx) as usize;
            let y0 = min_ty.max(0) as usize;
            let y1 = max_ty.min(last_ty) as usize;

            for ty in y0..=y1 {
                let row = ty * self.grid_width;
                for tx in x0..=x1 {
                    let idx = row + tx;
                    let tile = &self.tiles[idx];
                    let d = distance2d(tile.center.0 - pos.0, tile.center.1 - pos.1);
                    if d < influence_radius {
                        let weight = influence_radius - d;
                        out[idx] = out[idx].saturating_add(
                            ((i64::from(val) * i64::from(weight)) / radius64) as i32,
                        );
                    }
                }
            }
        }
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
            let goal_idx = self.tile_index_at_world(goal.0, goal.1);
            if self.is_tile_passable(goal_idx) {
                return goal;
            }
        }
        let straight_desired = if dist_to_goal <= max_step_wu || max_step_wu <= 0 {
            goal
        } else {
            let dx =
                i64::from(goal.0 - origin.0) * i64::from(max_step_wu) / i64::from(dist_to_goal);
            let dy =
                i64::from(goal.1 - origin.1) * i64::from(max_step_wu) / i64::from(dist_to_goal);
            (origin.0 + dx as i32, origin.1 + dy as i32)
        };

        let mut path_guided = false;
        let desired = if dist_to_goal > 7 * WORLD_UNITS_PER_CELL && !self.tiles.is_empty() {
            let start_idx = self.tile_index_at_world(origin.0, origin.1);
            let raw_goal_idx = self.tile_index_at_world(goal.0, goal.1);
            let (effective_goal, goal_idx) = if self.is_tile_passable(raw_goal_idx) {
                (goal, raw_goal_idx)
            } else if let Some(snapped_idx) = self.nearest_passable_tile(raw_goal_idx, origin) {
                (self.tiles[snapped_idx].center, snapped_idx)
            } else {
                (goal, raw_goal_idx)
            };
            let direct_clear = self.is_tile_passable(goal_idx)
                && self.is_direct_segment_clear(
                    origin,
                    effective_goal,
                    start_idx,
                    goal_idx,
                    None,
                    PathOptions::default(),
                );
            if !direct_clear {
                if let Some(tile_path) =
                    self.astar_tile_path(start_idx, goal_idx, None, PathOptions::default())
                {
                    path_guided = true;
                    let target_step = if max_step_wu > 0 {
                        max_step_wu
                    } else {
                        dist_to_goal
                    };
                    self.point_along_tile_path(origin, &tile_path, target_step)
                } else {
                    straight_desired
                }
            } else {
                straight_desired
            }
        } else {
            straight_desired
        };

        if self.tiles.is_empty() {
            return desired;
        }

        let search_radius = if path_guided {
            4 * WORLD_UNITS_PER_CELL
        } else {
            6 * WORLD_UNITS_PER_CELL
        };
        let desired_idx = self.tile_index_at_world(desired.0, desired.1);
        let dtx = (desired_idx % self.grid_width) as i32;
        let dty = (desired_idx / self.grid_width) as i32;
        let tile_span = (search_radius / TILE_WORLD_UNITS) + 1;
        let x0 = (dtx - tile_span).max(0) as usize;
        let x1 = (dtx + tile_span).min(self.grid_width as i32 - 1) as usize;
        let y0 = (dty - tile_span).max(0) as usize;
        let y1 = (dty + tile_span).min(self.grid_height as i32 - 1) as usize;

        let mut best: Option<(i64, (i32, i32))> = None;
        for ty in y0..=y1 {
            for tx in x0..=x1 {
                let idx = ty * self.grid_width + tx;
                if !self.is_tile_passable(idx) {
                    continue;
                }
                let tile = &self.tiles[idx];
                let d = distance2d(tile.center.0 - desired.0, tile.center.1 - desired.1);
                if d > search_radius {
                    continue;
                }
                if path_guided
                    && !self.is_direct_segment_clear(
                        desired,
                        tile.center,
                        desired_idx,
                        idx,
                        None,
                        PathOptions::default(),
                    )
                {
                    continue;
                }
                let media_penalty = match tile.media {
                    MediaDepth::Dry => 0i64,
                    MediaDepth::Shallow => 300,
                    MediaDepth::Deep => 2_500,
                };
                let threat = influence.enemy_threat.get(idx).copied().unwrap_or(0);
                let score = -i64::from(d)
                    + i64::from(tile.mean_z) * 2
                    + i64::from(tile.passable_per_mille) / 2
                    - i64::from(threat) / 4
                    - media_penalty;
                if best.is_none_or(|(b, _)| score > b) {
                    best = Some((score, tile.center));
                }
            }
        }
        best.map_or(desired, |(_, pos)| pos)
    }

    fn point_along_tile_path(
        &self,
        origin: (i32, i32),
        tile_path: &[usize],
        target_step_wu: i32,
    ) -> (i32, i32) {
        let mut prev = origin;
        let mut acc = 0i32;
        let mut last_passable = origin;
        for &idx in tile_path.iter().skip(1) {
            if !self.is_tile_passable(idx) {
                continue;
            }
            let pos = self.tiles[idx].center;
            acc = acc.saturating_add(distance2d(pos.0 - prev.0, pos.1 - prev.1));
            last_passable = pos;
            prev = pos;
            if acc >= target_step_wu {
                return pos;
            }
        }
        last_passable
    }

    pub fn is_direct_segment_passable(&self, from: (i32, i32), to: (i32, i32)) -> bool {
        if self.tiles.is_empty() {
            return true;
        }
        let from_idx = self.tile_index_at_world(from.0, from.1);
        let to_idx = self.tile_index_at_world(to.0, to.1);
        self.is_tile_passable(to_idx)
            && self.is_direct_segment_clear(
                from,
                to,
                from_idx,
                to_idx,
                None,
                PathOptions::default(),
            )
    }

    pub fn choose_support_perch(
        &self,
        vanguard_pos: (i32, i32),
        threat_pos: (i32, i32),
        forbid_deep_media: bool,
        max_weapon_range: i32,
        influence: &InfluenceGrid,
    ) -> (i32, i32) {
        self.choose_support_perch_with_los_view::<Myth2EngineWorldView<'_>>(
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
        let view = world.map(Myth2EngineWorldView::new);
        self.choose_support_perch_with_los_view(
            view.as_ref(),
            vanguard_pos,
            threat_pos,
            forbid_deep_media,
            max_weapon_range,
            high_arc,
            ideal_back_wu,
            elevation_weight,
            influence,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn choose_support_perch_with_los_view<W: BotWorldView + ?Sized>(
        &self,
        world: Option<&W>,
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
            w.sample_ground_z(threat_pos)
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
                && !w.has_clear_ballistic_los(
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
                && !w.has_clear_ballistic_los(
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
        let ax = i64::from(army_center.0 - reference_pos.0);
        let ay = i64::from(army_center.1 - reference_pos.1);
        let army_ref_dist = i64::from(distance2d(
            army_center.0 - reference_pos.0,
            army_center.1 - reference_pos.1,
        ));
        let mut best: Option<(i64, (i32, i32))> = None;
        for (idx, tile) in self.tiles.iter().enumerate() {
            if !tile.is_walkable() || tile.media == MediaDepth::Deep {
                continue;
            }
            let tx = i64::from(tile.center.0 - reference_pos.0);
            let ty = i64::from(tile.center.1 - reference_pos.1);
            let d_ref = distance2d(
                tile.center.0 - reference_pos.0,
                tile.center.1 - reference_pos.1,
            );
            if d_ref < min_standoff_wu || d_ref > max_standoff_wu {
                continue;
            }
            let d_army = distance2d(tile.center.0 - army_center.0, tile.center.1 - army_center.1);
            let approach_bonus = if army_ref_dist > 0 && d_ref > 0 {
                let cos_mille = (ax * tx + ay * ty) * 1_000 / (army_ref_dist * i64::from(d_ref));
                cos_mille * 4
            } else {
                0
            };
            let dry_bonus = if tile.media == MediaDepth::Dry {
                800i64
            } else {
                0
            };
            let score = dry_bonus + i64::from(tile.mean_z) * 3 + approach_bonus
                - i64::from(d_army)
                - i64::from(influence.enemy_threat[idx]) * 2;
            if best.is_none_or(|(b, _)| score > b) {
                best = Some((score, tile.center));
            }
        }
        best.map_or(army_center, |(_, pos)| pos)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn choose_safe_high_ground_staging(
        &self,
        army_center: (i32, i32),
        reference_pos: (i32, i32),
        min_standoff_wu: i32,
        max_standoff_wu: i32,
        avoid_pos: (i32, i32),
        min_avoid_dist_wu: i32,
        influence: &InfluenceGrid,
    ) -> Option<(i32, i32)> {
        let ax = i64::from(army_center.0 - reference_pos.0);
        let ay = i64::from(army_center.1 - reference_pos.1);
        let army_ref_dist = i64::from(distance2d(
            army_center.0 - reference_pos.0,
            army_center.1 - reference_pos.1,
        ));
        let mut best: Option<(i64, (i32, i32))> = None;
        for (idx, tile) in self.tiles.iter().enumerate() {
            if !tile.is_walkable() || tile.media == MediaDepth::Deep {
                continue;
            }
            let tx = i64::from(tile.center.0 - reference_pos.0);
            let ty = i64::from(tile.center.1 - reference_pos.1);
            let d_ref = distance2d(
                tile.center.0 - reference_pos.0,
                tile.center.1 - reference_pos.1,
            );
            if d_ref < min_standoff_wu || d_ref > max_standoff_wu {
                continue;
            }
            let d_avoid = distance2d(tile.center.0 - avoid_pos.0, tile.center.1 - avoid_pos.1);
            if d_avoid < min_avoid_dist_wu {
                continue;
            }
            let d_army = distance2d(tile.center.0 - army_center.0, tile.center.1 - army_center.1);
            let approach_bonus = if army_ref_dist > 0 && d_ref > 0 {
                let cos_mille = (ax * tx + ay * ty) * 1_000 / (army_ref_dist * i64::from(d_ref));
                cos_mille * 4
            } else {
                0
            };
            let dry_bonus = if tile.media == MediaDepth::Dry {
                800i64
            } else {
                0
            };
            let score =
                dry_bonus + i64::from(tile.mean_z) * 3 + approach_bonus + i64::from(d_avoid)
                    - i64::from(d_army)
                    - i64::from(influence.enemy_threat[idx]) * 6;
            if best.is_none_or(|(b, _)| score > b) {
                best = Some((score, tile.center));
            }
        }
        best.map(|(_, pos)| pos)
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

    pub fn plan_waypoints(
        &self,
        start: (i32, i32),
        goal: (i32, i32),
        influence: Option<&InfluenceGrid>,
        options: PathOptions,
    ) -> Vec<(i32, i32)> {
        let max_waypoints = options.max_waypoints.clamp(1, MAX_WAYPOINTS);
        if self.tiles.is_empty()
            || self.grid_width == 0
            || self.grid_height == 0
            || max_waypoints <= 1
        {
            return vec![goal];
        }

        let start_idx = self.tile_index_at_world(start.0, start.1);
        let raw_goal_idx = self.tile_index_at_world(goal.0, goal.1);
        let (effective_goal, goal_idx) = if self.is_tile_passable(raw_goal_idx) {
            (goal, raw_goal_idx)
        } else if let Some(snapped_idx) = self.nearest_passable_tile(raw_goal_idx, start) {
            (self.tiles[snapped_idx].center, snapped_idx)
        } else {
            (goal, raw_goal_idx)
        };

        if start_idx == goal_idx {
            return vec![effective_goal];
        }

        if self.is_direct_segment_clear(
            start,
            effective_goal,
            start_idx,
            goal_idx,
            influence,
            options,
        ) {
            return vec![effective_goal];
        }

        let Some(tile_path) = self.astar_tile_path(start_idx, goal_idx, influence, options) else {
            return vec![effective_goal];
        };

        self.simplify_tile_path(
            start,
            effective_goal,
            &tile_path,
            influence,
            options,
            max_waypoints,
        )
    }

    pub fn plan_stuck_recovery_waypoints(
        &self,
        start: (i32, i32),
        goal: (i32, i32),
        influence: Option<&InfluenceGrid>,
        options: PathOptions,
        stuck_count: u8,
    ) -> Vec<(i32, i32)> {
        let max_waypoints = options.max_waypoints.clamp(1, MAX_WAYPOINTS);
        if self.tiles.is_empty()
            || self.grid_width == 0
            || self.grid_height == 0
            || max_waypoints <= 1
        {
            return vec![goal];
        }

        let start_idx = self.tile_index_at_world(start.0, start.1);
        let raw_goal_idx = self.tile_index_at_world(goal.0, goal.1);
        let (effective_goal, goal_idx) = if self.is_tile_passable(raw_goal_idx) {
            (goal, raw_goal_idx)
        } else if let Some(snapped_idx) = self.nearest_passable_tile(raw_goal_idx, start) {
            (self.tiles[snapped_idx].center, snapped_idx)
        } else {
            (goal, raw_goal_idx)
        };

        let dx = effective_goal.0 - start.0;
        let dy = effective_goal.1 - start.1;
        let dist = distance2d(dx, dy).max(1);
        let side = if stuck_count % 2 == 1 { 1i64 } else { -1i64 };
        let lat = if stuck_count <= 2 {
            6 * WORLD_UNITS_PER_CELL
        } else {
            9 * WORLD_UNITS_PER_CELL
        };
        let max_x = (self.cell_width * WORLD_UNITS_PER_CELL - WORLD_UNITS_PER_CELL / 2)
            .max(WORLD_UNITS_PER_CELL / 2);
        let max_y = (self.cell_height * WORLD_UNITS_PER_CELL - WORLD_UNITS_PER_CELL / 2)
            .max(WORLD_UNITS_PER_CELL / 2);

        let offsets: [(i64, i64); 7] = [
            (i64::from(lat) / 2, side * i64::from(lat)),
            (0, side * i64::from(lat)),
            (-i64::from(lat) / 2, side * i64::from(lat)),
            (i64::from(lat) / 2, -side * i64::from(lat)),
            (0, -side * i64::from(lat)),
            (-i64::from(lat) / 2, -side * i64::from(lat)),
            (-i64::from(lat), 0),
        ];

        for &(fwd_off, lat_off) in &offsets {
            let fx = (i64::from(dx) * fwd_off) / i64::from(dist);
            let fy = (i64::from(dy) * fwd_off) / i64::from(dist);
            let lx = (-i64::from(dy) * lat_off) / i64::from(dist);
            let ly = (i64::from(dx) * lat_off) / i64::from(dist);
            let cand = (
                (start.0 + (fx + lx) as i32).clamp(WORLD_UNITS_PER_CELL / 2, max_x),
                (start.1 + (fy + ly) as i32).clamp(WORLD_UNITS_PER_CELL / 2, max_y),
            );
            let cand_idx = self.tile_index_at_world(cand.0, cand.1);
            if cand_idx == start_idx || !self.is_tile_passable(cand_idx) {
                continue;
            }
            if options.avoid_wet && self.tiles[cand_idx].media != MediaDepth::Dry {
                continue;
            }
            let detour = self.tiles[cand_idx].center;
            if !self.is_direct_segment_clear(
                start,
                detour,
                start_idx,
                cand_idx,
                None,
                PathOptions::default(),
            ) {
                continue;
            }
            let tail_opts = PathOptions {
                max_waypoints: max_waypoints.saturating_sub(1).max(1),
                ..options
            };
            let tail = self.plan_waypoints(detour, effective_goal, influence, tail_opts);
            let mut out = Vec::with_capacity(1 + tail.len());
            out.push(detour);
            for wp in tail {
                if out.last().copied() != Some(wp) {
                    out.push(wp);
                }
            }
            if out.len() > max_waypoints {
                let last = out.pop().unwrap_or(effective_goal);
                out.truncate(max_waypoints - 1);
                if out.last().copied() != Some(last) {
                    out.push(last);
                }
            }
            return out;
        }

        if let Some(tile_path) = self.astar_tile_path(start_idx, goal_idx, influence, options) {
            return self.simplify_tile_path(
                start,
                effective_goal,
                &tile_path,
                influence,
                options,
                max_waypoints,
            );
        }
        vec![effective_goal]
    }

    fn nearest_passable_tile(&self, target_idx: usize, bias_toward: (i32, i32)) -> Option<usize> {
        if self.is_tile_passable(target_idx) {
            return Some(target_idx);
        }
        let gw = self.grid_width as i32;
        let gh = self.grid_height as i32;
        let tx = (target_idx % self.grid_width) as i32;
        let ty = (target_idx / self.grid_width) as i32;
        let max_radius = 8.min(gw.max(gh));

        for radius in 1..=max_radius {
            let mut best: Option<(i64, usize)> = None;
            let x0 = (tx - radius).max(0);
            let x1 = (tx + radius).min(gw - 1);
            let y0 = (ty - radius).max(0);
            let y1 = (ty + radius).min(gh - 1);
            for ny in y0..=y1 {
                for nx in x0..=x1 {
                    if (nx - tx).abs().max((ny - ty).abs()) != radius {
                        continue;
                    }
                    let idx = (ny as usize) * self.grid_width + (nx as usize);
                    if !self.is_tile_passable(idx) {
                        continue;
                    }
                    let tile = &self.tiles[idx];
                    let d_target = i64::from(nx - tx).pow(2) + i64::from(ny - ty).pow(2);
                    let d_bias = i64::from(distance2d(
                        tile.center.0 - bias_toward.0,
                        tile.center.1 - bias_toward.1,
                    ));
                    let wet_pen = if tile.media == MediaDepth::Dry {
                        0
                    } else {
                        512
                    };
                    let key = d_target * 1_000_000 + d_bias + wet_pen;
                    if best.is_none_or(|(b, _)| key < b) {
                        best = Some((key, idx));
                    }
                }
            }
            if let Some((_, idx)) = best {
                return Some(idx);
            }
        }
        None
    }

    fn is_tile_passable(&self, idx: usize) -> bool {
        self.tiles
            .get(idx)
            .is_some_and(|t| t.is_walkable() && t.media != MediaDepth::Deep)
    }

    fn tile_threat_penalty(
        &self,
        tile_idx: usize,
        influence: Option<&InfluenceGrid>,
        weight: i32,
    ) -> i32 {
        if weight <= 0 {
            return 0;
        }
        let Some(grid) = influence else {
            return 0;
        };
        let threat = grid.enemy_threat.get(tile_idx).copied().unwrap_or(0).max(0);
        if threat == 0 {
            return 0;
        }
        let scaled = (i64::from(threat) * i64::from(weight)) / 32;
        scaled.clamp(1, 600) as i32
    }

    fn octile_heuristic(&self, a: usize, b: usize) -> i32 {
        let ax = (a % self.grid_width) as i32;
        let ay = (a / self.grid_width) as i32;
        let bx = (b % self.grid_width) as i32;
        let by = (b / self.grid_width) as i32;
        let dx = (ax - bx).abs();
        let dy = (ay - by).abs();
        let min = dx.min(dy);
        let max = dx.max(dy);
        BASE_DIAG_COST * min + BASE_ORTHO_COST * (max - min)
    }

    fn is_direct_segment_clear(
        &self,
        start: (i32, i32),
        goal: (i32, i32),
        start_idx: usize,
        goal_idx: usize,
        influence: Option<&InfluenceGrid>,
        options: PathOptions,
    ) -> bool {
        self.is_shortcut_segment_safe(
            start,
            goal,
            start_idx,
            goal_idx,
            influence,
            !options.avoid_wet,
            options.enemy_threat_weight,
            0,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn is_shortcut_segment_safe(
        &self,
        from: (i32, i32),
        to: (i32, i32),
        from_tile: usize,
        to_tile: usize,
        influence: Option<&InfluenceGrid>,
        allow_wet: bool,
        enemy_threat_weight: i32,
        max_allowed_threat_penalty: i32,
    ) -> bool {
        let dist = distance2d(to.0 - from.0, to.1 - from.1);
        let steps = (dist / (TILE_WORLD_UNITS / 2)).max(1);
        for i in 1..steps {
            let sx = from.0 + ((i64::from(to.0 - from.0) * i64::from(i)) / i64::from(steps)) as i32;
            let sy = from.1 + ((i64::from(to.1 - from.1) * i64::from(i)) / i64::from(steps)) as i32;
            let idx = self.tile_index_at_world(sx, sy);
            if idx == from_tile || idx == to_tile {
                continue;
            }
            if !self.is_tile_passable(idx) {
                return false;
            }
            if !allow_wet && self.tiles[idx].media != MediaDepth::Dry {
                return false;
            }
            if enemy_threat_weight > 0
                && self.tile_threat_penalty(idx, influence, enemy_threat_weight)
                    > max_allowed_threat_penalty
            {
                return false;
            }
        }
        true
    }

    fn astar_tile_path(
        &self,
        start_idx: usize,
        goal_idx: usize,
        influence: Option<&InfluenceGrid>,
        options: PathOptions,
    ) -> Option<Vec<usize>> {
        let n = self.tiles.len();
        let max_expansions = n.min(MAX_ASTAR_EXPANSIONS);
        let mut g_score = vec![i32::MAX; n];
        let mut came_from = vec![usize::MAX; n];
        let mut closed = vec![false; n];
        let mut open = BinaryHeap::new();

        g_score[start_idx] = 0;
        open.push(AStarNode {
            f: self.octile_heuristic(start_idx, goal_idx),
            g: 0,
            idx: start_idx,
        });

        let gw = self.grid_width as i32;
        let gh = self.grid_height as i32;
        let mut expansions = 0usize;
        let start_impassable = !self.is_tile_passable(start_idx);

        while let Some(current) = open.pop() {
            if closed[current.idx] {
                continue;
            }
            if current.idx == goal_idx {
                let mut path = Vec::new();
                let mut cur = goal_idx;
                while cur != usize::MAX {
                    path.push(cur);
                    if cur == start_idx {
                        break;
                    }
                    cur = came_from[cur];
                }
                path.reverse();
                return Some(path);
            }

            closed[current.idx] = true;
            expansions += 1;
            if expansions > max_expansions {
                break;
            }

            let cx = (current.idx % self.grid_width) as i32;
            let cy = (current.idx / self.grid_width) as i32;

            for &(dx, dy) in &[
                (-1, 0),
                (1, 0),
                (0, -1),
                (0, 1),
                (-1, -1),
                (1, -1),
                (-1, 1),
                (1, 1),
            ] {
                let nx = cx + dx;
                let ny = cy + dy;
                if nx < 0 || nx >= gw || ny < 0 || ny >= gh {
                    continue;
                }
                let next_idx = (ny as usize) * self.grid_width + (nx as usize);
                if closed[next_idx] {
                    continue;
                }
                if next_idx != goal_idx && !self.is_tile_passable(next_idx) {
                    continue;
                }
                if dx != 0 && dy != 0 && !(current.idx == start_idx && start_impassable) {
                    let ortho_a = (cy as usize) * self.grid_width + (nx as usize);
                    let ortho_b = (ny as usize) * self.grid_width + (cx as usize);
                    if !self.is_tile_passable(ortho_a) || !self.is_tile_passable(ortho_b) {
                        continue;
                    }
                }

                let mut step_cost = if dx != 0 && dy != 0 {
                    BASE_DIAG_COST
                } else {
                    BASE_ORTHO_COST
                };
                if next_idx != goal_idx {
                    if options.avoid_wet && self.tiles[next_idx].media != MediaDepth::Dry {
                        step_cost = step_cost.saturating_add(WET_TILE_PENALTY);
                    }
                    if options.enemy_threat_weight > 0 {
                        step_cost = step_cost.saturating_add(self.tile_threat_penalty(
                            next_idx,
                            influence,
                            options.enemy_threat_weight,
                        ));
                    }
                }

                let tentative_g = current.g.saturating_add(step_cost);
                if tentative_g < g_score[next_idx] {
                    came_from[next_idx] = current.idx;
                    g_score[next_idx] = tentative_g;
                    let f = tentative_g.saturating_add(self.octile_heuristic(next_idx, goal_idx));
                    open.push(AStarNode {
                        f,
                        g: tentative_g,
                        idx: next_idx,
                    });
                }
            }
        }

        None
    }

    fn simplify_tile_path(
        &self,
        start: (i32, i32),
        goal: (i32, i32),
        tile_path: &[usize],
        influence: Option<&InfluenceGrid>,
        options: PathOptions,
        max_waypoints: usize,
    ) -> Vec<(i32, i32)> {
        if tile_path.len() <= 2 {
            return vec![goal];
        }
        let start_idx = tile_path[0];
        let goal_idx = *tile_path.last().unwrap_or(&start_idx);

        let mut key_points: Vec<(i32, i32)> = Vec::new();
        let mut cur_i = 0usize;
        let mut cur_pos = start;

        while cur_i + 1 < tile_path.len() {
            let mut best_next = cur_i + 1;
            let mut path_has_wet = false;
            let mut path_max_threat = 0i32;

            for cand_i in (cur_i + 1)..tile_path.len() {
                let cand_tile = tile_path[cand_i];
                if cand_tile != start_idx && cand_tile != goal_idx {
                    if self.tiles[cand_tile].media != MediaDepth::Dry {
                        path_has_wet = true;
                    }
                    if options.enemy_threat_weight > 0 {
                        let p = self.tile_threat_penalty(
                            cand_tile,
                            influence,
                            options.enemy_threat_weight,
                        );
                        path_max_threat = path_max_threat.max(p);
                    }
                }
                let cand_pos = if cand_i + 1 == tile_path.len() {
                    goal
                } else {
                    self.tiles[cand_tile].center
                };
                let allow_wet = !options.avoid_wet || path_has_wet;
                if self.is_shortcut_segment_safe(
                    cur_pos,
                    cand_pos,
                    tile_path[cur_i],
                    cand_tile,
                    influence,
                    allow_wet,
                    options.enemy_threat_weight,
                    path_max_threat,
                ) {
                    best_next = cand_i;
                }
            }

            if best_next + 1 >= tile_path.len() {
                break;
            }
            let next_tile = tile_path[best_next];
            if self.is_tile_passable(next_tile) {
                let pt = self.tiles[next_tile].center;
                if pt != start && pt != goal && key_points.last().copied() != Some(pt) {
                    key_points.push(pt);
                }
                cur_pos = pt;
            }
            cur_i = best_next;
        }

        let max_intermediate = max_waypoints.saturating_sub(1);
        while key_points.len() > max_intermediate {
            let mut worst_idx = 0usize;
            let mut worst_dev = i64::MAX;
            for i in 0..key_points.len() {
                let prev = if i == 0 { start } else { key_points[i - 1] };
                let curr = key_points[i];
                let next = if i + 1 == key_points.len() {
                    goal
                } else {
                    key_points[i + 1]
                };
                let dev = point_line_deviation_wu(prev, curr, next);
                if dev < worst_dev {
                    worst_dev = dev;
                    worst_idx = i;
                }
            }
            key_points.remove(worst_idx);
        }

        key_points.push(goal);
        key_points
    }
}

fn point_line_deviation_wu(a: (i32, i32), b: (i32, i32), c: (i32, i32)) -> i64 {
    let dx = i64::from(c.0) - i64::from(a.0);
    let dy = i64::from(c.1) - i64::from(a.1);
    let cross = (i64::from(b.0) - i64::from(a.0)) * dy - (i64::from(b.1) - i64::from(a.1)) * dx;
    let len = i64::from(distance2d(c.0 - a.0, c.1 - a.1)).max(1);
    cross.abs() / len
}

pub fn sample_ground_z(world: &EngineWorld, pos: (i32, i32)) -> i32 {
    myth2::sample_ground_z(world, pos)
}

pub fn is_point_wet_for_explosives(world: &EngineWorld, pos: (i32, i32)) -> bool {
    myth2::is_point_wet_for_explosives(world, pos)
}

pub fn has_clear_ballistic_los_view<W: BotWorldView + ?Sized>(
    world: &W,
    shooter_pos: (i32, i32),
    shooter_z: i32,
    target_pos: (i32, i32),
    target_z: i32,
    high_arc: bool,
) -> bool {
    world.has_clear_ballistic_los(shooter_pos, shooter_z, target_pos, target_z, high_arc)
}

pub fn has_clear_ballistic_los(
    world: &EngineWorld,
    shooter_pos: (i32, i32),
    shooter_z: i32,
    target_pos: (i32, i32),
    target_z: i32,
    high_arc: bool,
) -> bool {
    has_clear_ballistic_los_view(
        &Myth2EngineWorldView::new(world),
        shooter_pos,
        shooter_z,
        target_pos,
        target_z,
        high_arc,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn synthetic_grid(gw: usize, gh: usize) -> TerrainGrid {
        let mut tiles = Vec::with_capacity(gw * gh);
        for ty in 0..gh as i32 {
            for tx in 0..gw as i32 {
                tiles.push(CoarseTile {
                    tile_x: tx,
                    tile_y: ty,
                    center: (
                        tx * TILE_WORLD_UNITS + TILE_WORLD_UNITS / 2,
                        ty * TILE_WORLD_UNITS + TILE_WORLD_UNITS / 2,
                    ),
                    passable_per_mille: 1000,
                    mean_z: 0,
                    media: MediaDepth::Dry,
                });
            }
        }
        TerrainGrid::from_tiles(
            gw as i32 * TILE_CELLS,
            gh as i32 * TILE_CELLS,
            gw,
            gh,
            tiles,
        )
    }

    fn set_tile(grid: &mut TerrainGrid, tx: usize, ty: usize, passable: u16, media: MediaDepth) {
        let idx = ty * grid.grid_width + tx;
        grid.tiles[idx].passable_per_mille = passable;
        grid.tiles[idx].media = media;
    }

    fn segment_hits_blocked(grid: &TerrainGrid, a: (i32, i32), b: (i32, i32)) -> bool {
        let dist = distance2d(b.0 - a.0, b.1 - a.1);
        let steps = (dist / (TILE_WORLD_UNITS / 2)).max(1);
        for i in 1..steps {
            let sx = a.0 + ((i64::from(b.0 - a.0) * i64::from(i)) / i64::from(steps)) as i32;
            let sy = a.1 + ((i64::from(b.1 - a.1) * i64::from(i)) / i64::from(steps)) as i32;
            let idx = grid.tile_index_at_world(sx, sy);
            if !grid.is_tile_passable(idx) {
                return true;
            }
        }
        false
    }

    #[test]
    fn plan_waypoints_fast_path_on_short_move_and_open_ground() {
        let grid = synthetic_grid(16, 16);
        let start = grid.tile(2, 8).unwrap().center;
        let near_goal = (start.0 + 6 * WORLD_UNITS_PER_CELL, start.1);
        assert_eq!(
            grid.plan_waypoints(start, near_goal, None, PathOptions::default()),
            vec![near_goal]
        );

        let far_goal = grid.tile(14, 8).unwrap().center;
        assert_eq!(
            grid.plan_waypoints(start, far_goal, None, PathOptions::default()),
            vec![far_goal]
        );
    }

    #[test]
    fn plan_waypoints_routes_around_impassable_wall_and_deep_lake() {
        let mut grid = synthetic_grid(16, 16);
        for ty in 4..13 {
            set_tile(&mut grid, 8, ty, 0, MediaDepth::Dry);
            set_tile(&mut grid, 9, ty, 1000, MediaDepth::Deep);
        }

        let start = grid.tile(2, 8).unwrap().center;
        let goal = (
            grid.tile(14, 8).unwrap().center.0 + 123,
            grid.tile(14, 8).unwrap().center.1 - 77,
        );
        let waypoints = grid.plan_waypoints(start, goal, None, PathOptions::default());

        assert!(
            (2..=MAX_WAYPOINTS).contains(&waypoints.len()),
            "expected 2..=4 waypoints around obstacle, got {waypoints:?}"
        );
        assert_eq!(waypoints.last().copied(), Some(goal));

        let mut prev = start;
        for &wp in &waypoints {
            assert!(
                !segment_hits_blocked(&grid, prev, wp),
                "segment {prev:?} -> {wp:?} crossed blocked tile"
            );
            prev = wp;
        }
        for &wp in &waypoints[..waypoints.len() - 1] {
            let tile = grid.tile_at_world(wp.0, wp.1);
            assert!(tile.is_walkable() && tile.media != MediaDepth::Deep);
        }
    }

    #[test]
    fn plan_waypoints_routes_explosives_over_dry_bridge_and_others_directly() {
        let mut grid = synthetic_grid(16, 16);
        for ty in 0..16 {
            if ty != 3 {
                set_tile(&mut grid, 8, ty, 1000, MediaDepth::Shallow);
            }
        }

        let start = grid.tile(2, 8).unwrap().center;
        let goal = grid.tile(14, 8).unwrap().center;

        let direct = grid.plan_waypoints(
            start,
            goal,
            None,
            PathOptions {
                avoid_wet: false,
                enemy_threat_weight: 0,
                max_waypoints: MAX_WAYPOINTS,
            },
        );
        assert_eq!(direct, vec![goal]);

        let dry = grid.plan_waypoints(
            start,
            goal,
            None,
            PathOptions {
                avoid_wet: true,
                enemy_threat_weight: 0,
                max_waypoints: MAX_WAYPOINTS,
            },
        );
        assert!(
            (2..=MAX_WAYPOINTS).contains(&dry.len()),
            "expected dry-bridge detour waypoints, got {dry:?}"
        );
        assert_eq!(dry.last().copied(), Some(goal));

        let mut prev = start;
        for &wp in &dry {
            assert!(
                !grid.corridor_has_wet_crossing(prev, wp),
                "dry route segment {prev:?} -> {wp:?} crossed wet tile"
            );
            prev = wp;
        }
    }

    #[test]
    fn plan_waypoints_arcs_around_enemy_threat_zone_when_flanking() {
        let grid = synthetic_grid(18, 18);
        let center_enemy = grid.tile(9, 9).unwrap().center;
        let enemies = [
            (center_enemy, 250),
            ((center_enemy.0 + 512, center_enemy.1), 250),
            ((center_enemy.0 - 512, center_enemy.1), 250),
        ];
        let influence = grid.build_influence(&[], &enemies);

        let start = grid.tile(2, 9).unwrap().center;
        let goal = grid.tile(16, 9).unwrap().center;

        let direct = grid.plan_waypoints(start, goal, Some(&influence), PathOptions::default());
        assert_eq!(direct, vec![goal]);

        let flank = grid.plan_waypoints(
            start,
            goal,
            Some(&influence),
            PathOptions {
                avoid_wet: false,
                enemy_threat_weight: 16,
                max_waypoints: MAX_WAYPOINTS,
            },
        );
        assert!(
            (2..=MAX_WAYPOINTS).contains(&flank.len()),
            "expected flanking arc waypoints, got {flank:?}"
        );
        assert_eq!(flank.last().copied(), Some(goal));

        let max_lateral_dev = flank[..flank.len() - 1]
            .iter()
            .map(|&wp| (wp.1 - start.1).abs())
            .max()
            .unwrap_or(0);
        assert!(
            max_lateral_dev >= 2 * TILE_WORLD_UNITS,
            "expected meaningful lateral flanking arc, max_lateral_dev={max_lateral_dev}, flank={flank:?}"
        );
    }

    #[test]
    fn plan_waypoints_caps_winding_path_to_max_waypoints_without_duplicates() {
        let mut grid = synthetic_grid(20, 16);
        for ty in 0..12 {
            set_tile(&mut grid, 4, ty, 0, MediaDepth::Dry);
        }
        for ty in 4..16 {
            set_tile(&mut grid, 8, ty, 0, MediaDepth::Dry);
        }
        for ty in 0..12 {
            set_tile(&mut grid, 12, ty, 0, MediaDepth::Dry);
        }
        for ty in 4..16 {
            set_tile(&mut grid, 16, ty, 0, MediaDepth::Dry);
        }

        let start = grid.tile(1, 2).unwrap().center;
        let goal = grid.tile(18, 13).unwrap().center;

        let waypoints = grid.plan_waypoints(
            start,
            goal,
            None,
            PathOptions {
                avoid_wet: false,
                enemy_threat_weight: 0,
                max_waypoints: 10,
            },
        );
        assert!(waypoints.len() <= MAX_WAYPOINTS);
        assert!(waypoints.len() >= 2);
        assert_eq!(waypoints.last().copied(), Some(goal));
        for pair in waypoints.windows(2) {
            assert_ne!(pair[0], pair[1], "duplicate consecutive waypoints");
        }
    }

    #[test]
    fn choose_high_ground_staging_diversifies_by_approach_side() {
        let mut grid = synthetic_grid(20, 20);
        let hill = grid.tile(10, 10).unwrap().center;
        for ty in 8..=12 {
            grid.tiles[ty * grid.grid_width + 8].mean_z = 2_000;
        }
        grid.tiles[9 * grid.grid_width + 12].mean_z = 900;

        let influence = grid.build_influence(&[], &[]);
        let min_standoff = 7 * WORLD_UNITS_PER_CELL;
        let max_standoff = 12 * WORLD_UNITS_PER_CELL;

        let west_army = grid.tile(2, 10).unwrap().center;
        let east_army = grid.tile(18, 10).unwrap().center;

        let west_stage = grid.choose_high_ground_staging(
            west_army,
            hill,
            min_standoff,
            max_standoff,
            &influence,
        );
        let east_stage = grid.choose_high_ground_staging(
            east_army,
            hill,
            min_standoff,
            max_standoff,
            &influence,
        );

        assert_ne!(
            west_stage, east_stage,
            "opposite approaches must not collapse to one staging cell"
        );
        assert!(
            west_stage.0 < hill.0,
            "west approach should stage west of hill ({hill:?}), got {west_stage:?}"
        );
        assert!(
            east_stage.0 > hill.0,
            "east approach should stage east of hill ({hill:?}), got {east_stage:?}"
        );
        assert_eq!(
            east_stage,
            grid.tile(12, 9).unwrap().center,
            "east approach should still prefer the elevated ridge on its own side"
        );
    }

    struct CellGridWorld {
        width: i32,
        height: i32,
        cells: Vec<crate::world::CellTerrainSample>,
    }

    impl BotWorldView for CellGridWorld {
        fn current_tick(&self) -> u32 {
            0
        }
        fn is_game_over(&self) -> bool {
            false
        }
        fn is_pre_game(&self) -> bool {
            false
        }
        fn game_type(&self) -> i16 {
            0
        }
        fn game_state(&self) -> i16 {
            0
        }
        fn game_timer(&self) -> i32 {
            0
        }
        fn game_time(&self) -> i32 {
            0
        }
        fn resolve_player(&self, _net_id: u8) -> Option<crate::world::BotPlayerInfo> {
            None
        }
        fn teams_are_allied(&self, team_a: i16, team_b: i16) -> bool {
            team_a == team_b
        }
        fn map_cells(&self) -> (i32, i32) {
            (self.width, self.height)
        }
        fn has_terrain_cells(&self) -> bool {
            true
        }
        fn has_terrain_heights(&self) -> bool {
            true
        }
        fn sample_cell_terrain(&self, cx: i32, cy: i32) -> crate::world::CellTerrainSample {
            let idx = (cy * self.width + cx) as usize;
            self.cells[idx]
        }
        fn sample_ground_z(&self, _pos: (i32, i32)) -> i32 {
            0
        }
        fn is_point_wet_for_explosives(&self, pos: (i32, i32)) -> bool {
            let cx = (pos.0 / WORLD_UNITS_PER_CELL).clamp(0, self.width - 1);
            let cy = (pos.1 / WORLD_UNITS_PER_CELL).clamp(0, self.height - 1);
            self.sample_cell_terrain(cx, cy).media != MediaDepth::Dry
        }
        fn has_clear_ballistic_los(
            &self,
            _shooter_pos: (i32, i32),
            _shooter_z: i32,
            _target_pos: (i32, i32),
            _target_z: i32,
            _high_arc: bool,
        ) -> bool {
            true
        }
        fn definition_count(&self) -> usize {
            0
        }
        fn classify_definition(&self, _def_idx: usize) -> crate::roles::UnitProfile {
            unreachable!()
        }
        fn unit_count(&self) -> usize {
            0
        }
        fn unit(&self, _slot: usize) -> Option<crate::world::UnitView> {
            None
        }
        fn flight_count(&self) -> usize {
            0
        }
        fn flight(&self, _index: usize) -> Option<crate::world::ProjectileFlightView> {
            None
        }
        fn objective_flag_count(&self) -> usize {
            0
        }
        fn objective_flag(&self, _index: usize) -> Option<crate::world::ObjectiveFlagView> {
            None
        }
    }

    #[test]
    fn from_world_view_shoreline_with_few_deep_cells_stays_passable() {
        let mut cells = vec![
            crate::world::CellTerrainSample {
                ground_z: 100,
                walkable_halves: 2,
                media: MediaDepth::Dry,
                killed: false,
            };
            12 * 4
        ];

        // Tile (0, 0): 2 deep cells + 14 walkable dry cells -> passable shoreline (Shallow)
        for cell in cells.iter_mut().take(2) {
            *cell = crate::world::CellTerrainSample {
                ground_z: -400,
                walkable_halves: 0,
                media: MediaDepth::Deep,
                killed: false,
            };
        }

        // Tile (1, 0): 10 deep cells + 6 walkable dry cells -> Deep / impassable
        let mut marked = 0;
        for cy in 0..4 {
            for cx in 4..8 {
                if marked < 10 {
                    cells[cy * 12 + cx] = crate::world::CellTerrainSample {
                        ground_z: -400,
                        walkable_halves: 2,
                        media: MediaDepth::Deep,
                        killed: false,
                    };
                    marked += 1;
                }
            }
        }

        let world = CellGridWorld {
            width: 12,
            height: 4,
            cells,
        };
        let grid = TerrainGrid::from_world_view(&world);

        let shore_tile = grid.tile(0, 0).unwrap();
        assert!(shore_tile.is_walkable());
        assert_eq!(shore_tile.media, MediaDepth::Shallow);
        assert!(grid.is_tile_passable(0));
        assert_eq!(shore_tile.mean_z, 100);

        let deep_tile = grid.tile(1, 0).unwrap();
        assert_eq!(deep_tile.media, MediaDepth::Deep);
        assert!(!grid.is_tile_passable(1));

        let dry_tile = grid.tile(2, 0).unwrap();
        assert_eq!(dry_tile.media, MediaDepth::Dry);
        assert_eq!(dry_tile.passable_per_mille, 1000);
        assert!(grid.is_tile_passable(2));
    }

    #[test]
    fn choose_vanguard_anchor_routes_out_of_u_shaped_cove() {
        let mut grid = synthetic_grid(20, 20);
        // U-shaped cove trapping origin=(4, 10) on north, east, and south; open to the west.
        for ty in 6..=14 {
            set_tile(&mut grid, 7, ty, 0, MediaDepth::Deep);
        }
        for tx in 2..=7 {
            set_tile(&mut grid, tx, 6, 0, MediaDepth::Deep);
            set_tile(&mut grid, tx, 14, 0, MediaDepth::Deep);
        }

        let origin = grid.tile(4, 10).unwrap().center;
        let goal = grid.tile(14, 10).unwrap().center;
        let influence = grid.build_influence(&[], &[]);

        let anchor =
            grid.choose_vanguard_anchor(origin, goal, 16 * WORLD_UNITS_PER_CELL, &influence);
        let anchor_idx = grid.tile_index_at_world(anchor.0, anchor.1);
        assert!(
            grid.is_tile_passable(anchor_idx),
            "anchor must be passable, got {anchor:?}"
        );
        // Must route west out of the cove instead of snapping against the east dead-end wall.
        assert!(
            anchor.0 < origin.0,
            "expected anchor to route west out of cove (origin={origin:?}), got {anchor:?}"
        );
    }

    #[test]
    fn plan_waypoints_snaps_impassable_goal_to_nearest_passable_tile() {
        let mut grid = synthetic_grid(16, 16);
        for ty in 0..16 {
            for tx in 11..16 {
                set_tile(&mut grid, tx, ty, 0, MediaDepth::Deep);
            }
        }
        for ty in 4..12 {
            set_tile(&mut grid, 6, ty, 0, MediaDepth::Dry);
        }

        let start = grid.tile(2, 8).unwrap().center;
        let off_shore_goal = grid.tile(14, 8).unwrap().center;
        let waypoints = grid.plan_waypoints(start, off_shore_goal, None, PathOptions::default());

        assert!(
            waypoints.len() >= 2,
            "expected routed waypoints around wall to shore, got {waypoints:?}"
        );
        let final_wp = *waypoints.last().unwrap();
        let final_idx = grid.tile_index_at_world(final_wp.0, final_wp.1);
        assert!(
            grid.is_tile_passable(final_idx),
            "final waypoint must be snapped to a passable shore tile, got {final_wp:?}"
        );
        assert_ne!(
            final_wp, off_shore_goal,
            "must not return impassable offshore goal"
        );
    }

    #[test]
    fn plan_waypoints_preserves_goal_when_coarse_grid_disconnects_island() {
        let mut grid = synthetic_grid(20, 20);
        for ty in 6..=14 {
            for tx in 6..=14 {
                let on_moat = tx == 6 || tx == 14 || ty == 6 || ty == 14;
                if on_moat {
                    set_tile(&mut grid, tx, ty, 0, MediaDepth::Deep);
                }
            }
        }

        let start = grid.tile(2, 10).unwrap().center;
        let island_goal = grid.tile(10, 10).unwrap().center;

        let waypoints = grid.plan_waypoints(start, island_goal, None, PathOptions::default());
        assert_eq!(
            waypoints.last().copied(),
            Some(island_goal),
            "disconnected coarse goal must never be dropped onto the near shore: {waypoints:?}"
        );

        let recovery =
            grid.plan_stuck_recovery_waypoints(start, island_goal, None, PathOptions::default(), 1);
        assert_eq!(
            recovery.last().copied(),
            Some(island_goal),
            "stuck recovery must still end at the disconnected goal: {recovery:?}"
        );
    }

    #[test]
    fn classify_cell_media_respects_wadeable_water_nibbles_and_coverage() {
        use mandrake_sim::engine_rng::EngineWorld;
        use mandrake_sim::passability::CELL_MEDIA;

        let mut world = EngineWorld::default();
        world.cells.width = 4;
        world.cells.height = 4;
        world.cells.flags = vec![0x0077; 16];
        world.cells.models = vec![-1; 16];
        world.heights = vec![(0, -25); 16].into();

        // Cell (0, 0): Dwarf-depth water (nibble 0) with depth = 103 (> 96) -> Shallow
        world.cells.flags[0] = CELL_MEDIA;
        world.heights[0] = (-128, -25);

        // Cell (1, 0): Human-depth water (nibble 1) with depth = 220 -> Shallow
        world.cells.flags[1] = CELL_MEDIA | 0x0011;
        world.heights[1] = (-245, -25);

        // Cell (2, 0): Giant-depth water (nibble 2) with depth = 450 -> Deep
        world.cells.flags[2] = CELL_MEDIA | 0x0022;
        world.heights[2] = (-475, -25);

        // Cell (3, 0): Deep water (nibble 3) with depth = 1100 -> Deep
        world.cells.flags[3] = CELL_MEDIA | 0x0033;
        world.heights[3] = (-1125, -25);

        let view = Myth2EngineWorldView::new(&world);
        assert_eq!(view.sample_cell_terrain(0, 0).media, MediaDepth::Shallow);
        assert_eq!(view.sample_cell_terrain(1, 0).media, MediaDepth::Shallow);
        assert_eq!(view.sample_cell_terrain(2, 0).media, MediaDepth::Deep);
        assert_eq!(view.sample_cell_terrain(3, 0).media, MediaDepth::Deep);
    }

    #[test]
    fn build_influence_matches_brute_force_on_edges_negatives_and_overlaps() {
        use mandrake_sim::engine_rng::EngineWorld;

        let mut world = EngineWorld::default();
        world.cells.width = 23;
        world.cells.height = 19;
        let cell_count = (world.cells.width * world.cells.height) as usize;
        world.cells.flags = vec![0x0077; cell_count];
        world.cells.models = vec![-1; cell_count];
        world.heights = vec![(0, -25); cell_count].into();
        let grid = TerrainGrid::from_world(&world);

        let max_x = world.cells.width * WORLD_UNITS_PER_CELL;
        let max_y = world.cells.height * WORLD_UNITS_PER_CELL;

        let enemies = [
            ((-4_500, -1_000), 120),
            ((-500, 256), 300),
            ((0, 0), i32::MAX / 2),
            ((128, 128), i32::MAX / 2),
            ((128, 128), -500_000_000),
            ((max_x + 4_000, max_y + 3_000), 250),
            ((max_x - 100, max_y - 100), 180),
            ((5_120, 5_120), 90),
            ((-50_000, 50_000), 999),
            ((200_000, 200_000), 999),
        ];
        let friendlies = [
            ((-2_048, -2_048), 75),
            ((2_048, 0), 150),
            ((max_x - 256, 256), 400),
            ((max_x / 2, max_y / 2), i32::MAX - 10),
            ((max_x / 2, max_y / 2), 1_000),
            ((max_x / 2, max_y / 2), -200),
            ((max_x + 20_000, -20_000), 500),
        ];

        let influence_radius = 10 * WORLD_UNITS_PER_CELL;
        let mut expected_enemy = vec![0i32; grid.tiles.len()];
        let mut expected_friendly = vec![0i32; grid.tiles.len()];
        for (idx, tile) in grid.tiles.iter().enumerate() {
            let mut threat = 0i32;
            for &(epos, eval) in &enemies {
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
            for &(fpos, fval) in &friendlies {
                let d = distance2d(tile.center.0 - fpos.0, tile.center.1 - fpos.1);
                if d < influence_radius {
                    let weight = influence_radius - d;
                    friendly = friendly.saturating_add(
                        ((i64::from(fval) * i64::from(weight)) / i64::from(influence_radius))
                            as i32,
                    );
                }
            }
            expected_enemy[idx] = threat;
            expected_friendly[idx] = friendly;
        }

        let actual = grid.build_influence(&friendlies, &enemies);
        assert_eq!(actual.enemy_threat, expected_enemy);
        assert_eq!(actual.friendly_presence, expected_friendly);

        let mut reused = InfluenceGrid {
            enemy_threat: vec![777; grid.tiles.len() + 5],
            friendly_presence: vec![-888; 2],
        };
        grid.build_influence_into(&friendlies, &enemies, &mut reused);
        assert_eq!(reused.enemy_threat, expected_enemy);
        assert_eq!(reused.friendly_presence, expected_friendly);
    }
}
