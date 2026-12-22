use mandrake_rec::WORLD_UNITS_PER_CELL;
use mandrake_sim::engine_move::distance2d;
use mandrake_sim::engine_rng::EngineWorld;

use crate::bot::myth2::{self, Myth2EngineWorldView};
use crate::bot::world::BotWorldView;

pub const TILE_CELLS: i32 = 4;
pub const TILE_WORLD_UNITS: i32 = TILE_CELLS * WORLD_UNITS_PER_CELL;

const MIN_WALKABLE_PER_MILLE: u16 = 450;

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
                        walkable_halves += halves;
                        if halves > 0 {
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

    pub fn from_world(world: &EngineWorld) -> Self {
        Self::from_world_view(&Myth2EngineWorldView::new(world))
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
