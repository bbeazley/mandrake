use std::cell::OnceCell;

use crate::media;
use crate::object_sprites::DrawnObject;
use crate::region_view::{engine_mesh_vertex, frame_view_parts};
use crate::selection_input;
use crate::sprite_manager::ClientSpriteManager;
use crate::unit_anim::UnitAnimator;
use crate::unit_billboards::drawn_monster_sprite;
use crate::world_view::WorldView;
use crate::world_view::pick::Myth2PickSim;
use mandrake_tag::MeshTag;
use mandrake_tag::model_hit::ModelPlacement;
use mandrake_view::model_surfaces::EngineGeometry;
use mandrake_view::{
    billboard::{BILLBOARD_FLAG_SCREEN_ALIGNED, BillboardInstance},
    camera::Camera,
    selection,
};

pub(crate) fn unproject_cursor(
    cursor_x: f32,
    cursor_y: f32,
    width: u32,
    height: u32,
    camera: &Camera,
) -> ([f32; 3], [f32; 3]) {
    camera.screen_ray(cursor_x, cursor_y, width, height)
}

pub(crate) fn ray_terrain_intersection_scaled(
    ray_origin: [f32; 3],
    ray_dir: [f32; 3],
    mesh_tag: &MeshTag,
    cell_size: f32,
) -> Option<[f32; 3]> {
    let half_w = mesh_tag.cell_width as f32 * cell_size * 0.5;
    let half_d = mesh_tag.cell_height as f32 * cell_size * 0.5;
    let max_c = mesh_tag.cell_width as f32;
    let max_r = mesh_tag.cell_height as f32;
    let step = 0.05f32;
    let mut prev_above = true;
    for k in 1..20_000 {
        let t = k as f32 * step;
        let p = [
            ray_origin[0] + ray_dir[0] * t,
            ray_origin[1] + ray_dir[1] * t,
            ray_origin[2] + ray_dir[2] * t,
        ];
        let cx = (half_w - p[0]) / cell_size;
        let cy = (p[2] + half_d) / cell_size;
        let h = mesh_tag.terrain_height_at(cx, cy);
        let above = p[1] > h;
        if prev_above && !above {
            let mut t_lo = (k - 1) as f32 * step;
            let mut t_hi = t;
            for _ in 0..8 {
                let t_mid = 0.5 * (t_lo + t_hi);
                let p_mid = [
                    ray_origin[0] + ray_dir[0] * t_mid,
                    ray_origin[1] + ray_dir[1] * t_mid,
                    ray_origin[2] + ray_dir[2] * t_mid,
                ];
                let cx_mid = (half_w - p_mid[0]) / cell_size;
                let cy_mid = (p_mid[2] + half_d) / cell_size;
                let h_mid = mesh_tag.terrain_height_at(cx_mid, cy_mid);
                if p_mid[1] > h_mid {
                    t_lo = t_mid;
                } else {
                    t_hi = t_mid;
                }
            }
            let p_hit = [
                ray_origin[0] + ray_dir[0] * t_hi,
                ray_origin[1] + ray_dir[1] * t_hi,
                ray_origin[2] + ray_dir[2] * t_hi,
            ];
            let cx_hit = (half_w - p_hit[0]) / cell_size;
            let cy_hit = (p_hit[2] + half_d) / cell_size;
            let h_hit = mesh_tag.terrain_height_at(cx_hit, cy_hit);
            return (cx_hit >= 0.0 && cy_hit >= 0.0 && cx_hit < max_c && cy_hit < max_r)
                .then_some([p_hit[0], h_hit, p_hit[2]]);
        }
        prev_above = above;
    }
    None
}

pub(crate) fn ray_terrain_intersection(
    ray_origin: [f32; 3],
    ray_dir: [f32; 3],
    mesh_tag: &MeshTag,
) -> Option<[f32; 3]> {
    if ray_dir[1].abs() < 1e-4 {
        return None;
    }
    ray_terrain_intersection_scaled(ray_origin, ray_dir, mesh_tag, 1.0)
}

fn monster_visible(
    sim: &dyn Myth2PickSim,
    animator: Option<&UnitAnimator>,
    margin: i32,
    id: u32,
) -> bool {
    match sim.under_media(id, margin) {
        None => true,
        Some(under) => {
            !under
                && animator
                    .and_then(|a| a.visibility(id))
                    .is_none_or(|v| v.drawn)
        }
    }
}

fn media_margin(media: Option<&media::MapMedia>) -> i32 {
    media.map_or(0, |m| i32::from(m.ripple_amplitude))
}

pub(crate) const PRESS_PICK_SLOP: i32 = 15;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct PointHit {
    id: u32,
    near_miss: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PickSurface {
    Monster { id: u32, outside: i32 },
    Mesh { point: [i32; 2], cell_flags: u16 },
    Model { point: [i32; 3] },
    Object { index: i32 },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Picked {
    Monster(PointHit),
    Mesh { cell_flags: u16 },
    Model,
    Nothing,
}

fn pick(list: &[PickSurface], at: &mut usize) -> Picked {
    let mut best: Option<(i32, u32)> = None;
    let near = |(_, id): (i32, u32)| {
        Picked::Monster(PointHit {
            id,
            near_miss: true,
        })
    };
    while let Some(&surface) = list.get(*at) {
        match surface {
            PickSurface::Monster { id, outside } => {
                *at += 1;
                if outside <= 0 {
                    return Picked::Monster(PointHit {
                        id,
                        near_miss: false,
                    });
                }
                if best.is_none_or(|(d, _)| outside < d) {
                    best = Some((outside, id));
                }
            }
            PickSurface::Object { .. } => *at += 1,
            polygon => {
                if let Some(b) = best {
                    return near(b);
                }
                *at += 1;
                return match polygon {
                    PickSurface::Mesh { cell_flags, .. } => Picked::Mesh { cell_flags },
                    _ => Picked::Model,
                };
            }
        }
    }
    best.map_or(Picked::Nothing, near)
}

fn press_pick(list: &[PickSurface], visible: impl Fn(u32) -> bool) -> Option<PointHit> {
    let mut at = 0;
    loop {
        match pick(list, &mut at) {
            Picked::Monster(hit) if visible(hit.id) => return Some(hit),
            Picked::Monster(_) => {}
            Picked::Mesh { cell_flags } if cell_flags & media::CELL_FLAG_MEDIA != 0 => loop {
                match pick(list, &mut at) {
                    Picked::Nothing => return None,
                    Picked::Monster(hit) if visible(hit.id) => return Some(hit),
                    Picked::Monster(_) => break,
                    Picked::Mesh { .. } | Picked::Model => {}
                }
            },
            Picked::Mesh { .. } | Picked::Model | Picked::Nothing => return None,
        }
    }
}

fn second_pick(list: &[PickSurface]) -> selection_input::PressTarget {
    use selection_input::PressTarget;
    list.iter()
        .find_map(|s| match *s {
            PickSurface::Mesh { point, .. } => Some(PressTarget::Ground {
                point: (point[0], point[1]),
            }),
            PickSurface::Model { point } => Some(PressTarget::Model {
                point: (point[0], point[1], point[2]),
            }),
            PickSurface::Monster { .. } | PickSurface::Object { .. } => None,
        })
        .unwrap_or(PressTarget::Nothing)
}

fn pick_up_object<T>(
    list: &[PickSurface],
    mut could_pick_up: impl FnMut(i32) -> Option<T>,
) -> Option<(i32, T)> {
    for s in list {
        match *s {
            PickSurface::Object { index } => {
                if let Some(t) = could_pick_up(index) {
                    return Some((index, t));
                }
            }
            PickSurface::Monster { .. } => {}
            PickSurface::Mesh { .. } | PickSurface::Model { .. } => return None,
        }
    }
    None
}

fn polygon_point(list: &[PickSurface]) -> Option<[i32; 2]> {
    list.iter().find_map(|s| match *s {
        PickSurface::Mesh { point, .. } => Some(point),
        PickSurface::Model { point } => Some([point[0], point[1]]),
        PickSurface::Monster { .. } | PickSurface::Object { .. } => None,
    })
}

struct InReach {
    origin: [f32; 3],
    depth: f32,
    id: u32,
    outside: i32,
}

fn monsters_in_reach(
    world: &WorldView,
    camera: &Camera,
    viewport: (u32, u32),
    cursor: (f32, f32),
    sprite_mgr: &ClientSpriteManager,
    slop: i32,
) -> Vec<InReach> {
    let (px, py) = (cursor.0 as i32, cursor.1 as i32);
    let eye = camera.eye_position();
    let forward = camera.view_axes().2;
    let mut in_reach: Vec<InReach> = world
        .monsters
        .iter()
        .filter_map(|o| {
            let id = o.monster?.id;
            let f = monster_frame_rect(o, camera, viewport)?;
            let outside = (f.left - px)
                .max(px - f.right)
                .max(f.top - py)
                .max(py - f.bottom);
            if outside > slop {
                return None;
            }
            let sprite = drawn_monster_sprite(o, world, camera, sprite_mgr)?;
            let [l, t, r, b] = sprite_screen_rect(&sprite, camera, viewport)?.map(|v| v as i32);
            if px < l - slop || px > r + slop || py < t - slop || py > b + slop {
                return None;
            }
            let p = sprite.position;
            let depth = (p[0] - eye[0]) * forward[0]
                + (p[1] - eye[1]) * forward[1]
                + (p[2] - eye[2]) * forward[2];
            Some(InReach {
                origin: p,
                depth,
                id,
                outside,
            })
        })
        .collect();
    in_reach.sort_by(|a, b| a.depth.total_cmp(&b.depth).then(a.id.cmp(&b.id)));
    in_reach
}

fn polygons_under(
    sim: &dyn Myth2PickSim,
    view: &mandrake_view::view_region::RegionView,
    region: &mandrake_view::view_region::ViewRegion,
    mesh_tag: &MeshTag,
    map: &media::MapMedia,
    local_time: i32,
    p: [i32; 2],
) -> Vec<(u32, PickSurface)> {
    use mandrake_view::mesh_pick::{landscape_surfaces, triangle_contains, triangle_point};
    let lod = map.lod.as_ref();
    let (cw, ch) = (
        i32::from(mesh_tag.cell_width),
        i32::from(mesh_tag.cell_height),
    );
    let mut under: Vec<(u32, PickSurface)> = landscape_surfaces(
        view,
        region,
        |col, row| {
            mandrake_render::mesh::block_triangles(mesh_tag, lod, col, row)
                .map(|(t, _)| t)
                .collect::<Vec<_>>()
        },
        engine_mesh_vertex(mesh_tag, map, local_time),
    )
    .iter()
    .filter(|s| triangle_contains(&s.corners, p))
    .map(|s| {
        let point = triangle_point(&s.corners, p);
        let i = ((point[1] >> 9).clamp(0, ch - 1) * cw + (point[0] >> 9).clamp(0, cw - 1)) as usize;
        let cell_flags = map.cells.get(i).map_or(0, |c| c.flags);
        (s.key, PickSurface::Mesh { point, cell_flags })
    })
    .collect();
    for (geometry, placement) in sim.drawn_models(region, map, mesh_tag).into_iter().rev() {
        model_polygons_under(view, region, geometry, placement, p, &mut under);
    }
    under
}

fn model_polygons_under(
    view: &mandrake_view::view_region::RegionView,
    region: &mandrake_view::view_region::ViewRegion,
    geometry: &EngineGeometry,
    placement: &ModelPlacement,
    p: [i32; 2],
    under: &mut Vec<(u32, PickSurface)>,
) {
    use mandrake_tag::model::GEOMETRY_SURFACE_TWO_SIDED;
    use mandrake_tag::model_hit::{
        transform_geometry_point_to_world, transform_world_point_to_geometry,
    };
    use mandrake_view::mesh_pick::{PickVertex, triangle_contains};
    use mandrake_view::model_surfaces::{apply_draw_after, surface_depth};
    let corners: Vec<([i32; 3], [f32; 3])> = geometry
        .vertices
        .iter()
        .map(|&v| {
            let w = transform_geometry_point_to_world(
                placement.position,
                geometry.origin,
                v,
                &placement.matrix,
            );
            let w = w.map(|c| c as f32);
            (view.view_coords(w), w)
        })
        .collect();
    let eye = transform_world_point_to_geometry(
        placement.position,
        geometry.origin,
        view.eye.map(|v| v as i32),
        &placement.inverse,
    )
    .map(f32::from);
    let flagged = |v: u16| {
        let (c, w) = corners[usize::from(v)];
        c[2] < -0x22 && region.vertex_inside(w[0] as i32 >> 9, w[1] as i32 >> 9)
    };
    let mut depths: Vec<Option<f32>> = geometry
        .surfaces
        .iter()
        .map(|s| {
            if !s.has_material || !s.faces(eye) || !s.vertices.iter().any(|&v| flagged(v)) {
                return None;
            }
            let d = s.vertices.map(|v| corners[usize::from(v)].0[2] as f32);
            Some(surface_depth(s.flags, d)).filter(|&d| d < 0.0)
        })
        .collect();
    apply_draw_after(&geometry.surfaces, &mut depths);
    for (s, depth) in geometry.surfaces.iter().zip(&depths).rev() {
        let Some(depth) = *depth else {
            continue;
        };
        let back = s.flags & GEOMETRY_SURFACE_TWO_SIDED != 0 && s.plane_side(eye) <= 0.0;
        let order = if back { [2, 1, 0] } else { [0, 1, 2] };
        let at = order.map(|k| corners[usize::from(s.vertices[k])].1);
        let screen = at.map(|w| view.screen_point(w));
        let [Some(a), Some(b), Some(c)] = screen else {
            continue;
        };
        let clip = at.map(|w| view.clip_word(w, 0, false));
        let area = (b[0] - a[0]) * (c[1] - a[1]) + (c[0] - a[0]) * (a[1] - b[1]);
        if clip[0] & clip[1] & clip[2] & 0x55 != 0 || area < 1 {
            continue;
        }
        let t = [a, b, c].map(|screen| PickVertex {
            cell: [0; 2],
            screen,
        });
        if triangle_contains(&t, p) {
            let v = at.map(|w| view.view_coords(w));
            under.push((
                ((depth as i32) << 14) as u32,
                PickSurface::Model {
                    point: model_polygon_point(view, [a, b, c], v, p),
                },
            ));
        }
    }
}

fn model_polygon_point(
    view: &mandrake_view::view_region::RegionView,
    s: [[i32; 2]; 3],
    v: [[i32; 3]; 3],
    p: [i32; 2],
) -> [i32; 3] {
    let (bx, by) = (s[1][0] - s[0][0], s[1][1] - s[0][1]);
    let (cx, cy) = (s[2][0] - s[0][0], s[2][1] - s[0][1]);
    let d = (cx * by - bx * cy) as f32;
    let (dx, dy) = ((p[0] - s[0][0]) as f32, (p[1] - s[0][1]) as f32);
    let in_view = [0, 1, 2].map(|k| {
        let (b, c) = (v[1][k] - v[0][k], v[2][k] - v[0][k]);
        let t = ((by * c - cy * b) as f32 / d) * dx + v[0][k] as f32;
        (((b * cx - c * bx) as f32 / d) * dy + t) as i32
    });
    [0, 1, 2].map(|k| {
        let along = |r: usize| view.axes[r][k] * in_view[r] as f32;
        (along(0) + along(1) + along(2)) as i32 + view.eye[k] as i32
    })
}

pub(crate) fn hover_pick(
    sim: &dyn Myth2PickSim,
    camera: &Camera,
    viewport: (u32, u32),
    cursor: (f32, f32),
    sprites: Option<(&ClientSpriteManager, &UnitAnimator)>,
) -> Option<selection::state::HoverPick> {
    let (sprite_mgr, animator) = sprites?;
    let world = sim.drawn_units(animator, sprite_mgr);
    let in_reach = monsters_in_reach(&world, camera, viewport, cursor, sprite_mgr, 0);
    let id = in_reach.first()?.id;
    Some(selection::state::HoverPick {
        id,
        selected: world.unit(id)?.selected,
        monster: true,
    })
}

pub(crate) fn monster_frame_rect(
    o: &DrawnObject,
    camera: &Camera,
    viewport: (u32, u32),
) -> Option<selection::PixelRect> {
    let bounds = o.monster?.bounds;
    let proj = camera.frame_projection(o.position, viewport.0, viewport.1)?;
    Some(selection::projected_frame_rect(bounds, &proj))
}

pub(crate) fn sprite_window_rect(
    sprite: &BillboardInstance,
    camera: &Camera,
    viewport: (u32, u32),
) -> [f32; 4] {
    let (w, h) = (viewport.0 as f32, viewport.1 as f32);
    let eye = camera.eye_position();
    let (right, up, forward) = camera.view_axes();
    let vp = camera.view_proj_matrix(w / h);
    let sprite = sprite.in_engine_view(&mandrake_view::billboard::EngineSpriteView::of(camera));
    let window = |corner: [f32; 2]| {
        let (q, _) = sprite.screen_aligned_corner(eye, right, up, forward, corner);
        let ndc = vp.transform_point3(q);
        [(ndc[0] + 1.0) * 0.5 * w, (1.0 - ndc[1]) * 0.5 * h]
    };
    let [l, b] = window([0.0, 0.0]);
    let [r, t] = window([1.0, 1.0]);
    [l, r, t, b]
}

#[derive(Clone, Copy)]
pub(crate) struct PickScene<'a> {
    pub(crate) camera: &'a Camera,
    pub(crate) viewport: (u32, u32),
    pub(crate) mesh_tag: &'a MeshTag,
}

pub(crate) enum GamePicks<'a> {
    Myth2(Myth2Picks<'a>),
    Tfl(crate::tfl_input::TflPicks<'a>),
}

pub(crate) struct PickWorld<'a> {
    pub(crate) scene: PickScene<'a>,
    pub(crate) selection: Vec<u32>,
    pub(crate) game: GamePicks<'a>,
    pub(crate) overhead_map_click: Option<(i32, i32)>,
}

impl<'a> PickWorld<'a> {
    pub(crate) fn with_overhead_map_click(mut self, point: Option<(i32, i32)>) -> Self {
        self.overhead_map_click = point;
        self
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn myth2(
        sim: &'a dyn Myth2PickSim,
        mesh_tag: &'a MeshTag,
        camera: &'a Camera,
        viewport: (u32, u32),
        sprites: Option<(&'a ClientSpriteManager, &'a UnitAnimator)>,
        selection: Vec<u32>,
        map_media: Option<&'a media::MapMedia>,
        (bars, local_time): ((i32, i32), i32),
    ) -> Self {
        Self {
            scene: PickScene {
                camera,
                viewport,
                mesh_tag,
            },
            selection,
            game: GamePicks::Myth2(Myth2Picks {
                sim,
                sprites,
                map_media,
                bars,
                local_time,
                units: OnceCell::new(),
            }),
            overhead_map_click: None,
        }
    }
}

pub(crate) struct Myth2Picks<'a> {
    sim: &'a dyn Myth2PickSim,
    sprites: Option<(&'a ClientSpriteManager, &'a UnitAnimator)>,
    map_media: Option<&'a media::MapMedia>,
    bars: (i32, i32),
    local_time: i32,
    units: OnceCell<Box<WorldView>>,
}

impl Myth2Picks<'_> {
    fn drawn(&self) -> Option<(&WorldView, &ClientSpriteManager)> {
        let (sprite_mgr, animator) = self.sprites?;
        let world = self
            .units
            .get_or_init(|| Box::new(self.sim.drawn_units(animator, sprite_mgr)));
        Some((world, sprite_mgr))
    }

    fn polygons(
        &self,
        scene: &PickScene,
        cursor: (i16, i16),
    ) -> Option<(
        mandrake_view::view_region::RegionView,
        Vec<(u32, PickSurface)>,
    )> {
        let map = self.map_media?;
        let (view, region) = frame_view_parts(
            scene.camera,
            scene.mesh_tag,
            Some(map),
            scene.viewport,
            self.bars,
            self.local_time,
        )?;
        let p = mandrake_view::mesh_pick::clamp_cursor(
            &view,
            [i32::from(cursor.0), i32::from(cursor.1) - self.bars.0],
        );
        let under = polygons_under(
            self.sim,
            &view,
            &region,
            scene.mesh_tag,
            map,
            self.local_time,
            p,
        );
        Some((view, under))
    }

    fn ground_point(&self, scene: &PickScene, cursor: (i16, i16)) -> Option<(i32, i32)> {
        if self.map_media.is_some() {
            let (_, mut under) = self.polygons(scene, cursor)?;
            sort_for_walk(&mut under);
            let list: Vec<PickSurface> = under.into_iter().map(|(_, s)| s).collect();
            return polygon_point(&list).map(|[x, y]| (x, y));
        }
        let (x, y) = (f32::from(cursor.0), f32::from(cursor.1));
        let (ray_orig, ray_dir) =
            unproject_cursor(x, y, scene.viewport.0, scene.viewport.1, scene.camera);
        let hit = ray_terrain_intersection(ray_orig, ray_dir, scene.mesh_tag)?;
        Some(self.sim.command_point(hit))
    }

    fn press_list(&self, scene: &PickScene, cursor: (i16, i16)) -> Vec<PickSurface> {
        let in_reach = self.drawn().map_or_else(Vec::new, |(world, sprite_mgr)| {
            monsters_in_reach(
                world,
                scene.camera,
                scene.viewport,
                (f32::from(cursor.0), f32::from(cursor.1)),
                sprite_mgr,
                PRESS_PICK_SLOP,
            )
        });
        let Some((view, mut list)) = self.polygons(scene, cursor) else {
            return in_reach
                .iter()
                .map(|m| PickSurface::Monster {
                    id: m.id,
                    outside: m.outside,
                })
                .collect();
        };
        let frame = mandrake_view::model_surfaces::WorldFrame::new(
            scene.mesh_tag.cell_width,
            scene.mesh_tag.cell_height,
        );
        list.extend(in_reach.iter().map(|m| {
            let depth = view.view_coords(frame.to_engine(m.origin))[2];
            (
                ((depth << 14) + 0x2000) as u32,
                PickSurface::Monster {
                    id: m.id,
                    outside: m.outside,
                },
            )
        }));
        sort_for_walk(&mut list);
        list.into_iter().map(|(_, s)| s).collect()
    }

    fn objects_in_reach(
        &self,
        scene: &PickScene,
        view: &mandrake_view::view_region::RegionView,
        cursor: (i16, i16),
    ) -> Vec<(u32, PickSurface)> {
        let Some((sprite_mgr, animator)) = self.sprites else {
            return Vec::new();
        };
        let (px, py) = (i32::from(cursor.0), i32::from(cursor.1));
        let frame = mandrake_view::model_surfaces::WorldFrame::new(
            scene.mesh_tag.cell_width,
            scene.mesh_tag.cell_height,
        );
        let world = self
            .sim
            .drawn_objects(animator.fraction(), sprite_mgr.projfx_log.as_ref());
        crate::unit_billboards::drawn_object_sprites(&world, scene.camera, animator, sprite_mgr)
            .into_iter()
            .filter_map(|(index, sprite)| {
                let [l, t, r, b] =
                    sprite_screen_rect(&sprite, scene.camera, scene.viewport)?.map(|v| v as i32);
                if px < l || px > r || py < t || py > b {
                    return None;
                }
                let depth = view.view_coords(frame.to_engine(sprite.position))[2];
                Some((
                    ((depth << 14) + 0x2000) as u32,
                    PickSurface::Object { index },
                ))
            })
            .collect()
    }

    fn press_target(
        &self,
        scene: &PickScene,
        selection: &[u32],
        cursor: (i16, i16),
    ) -> selection_input::PressTarget {
        use selection_input::PressTarget;
        let margin = media_margin(self.map_media);
        let animator = self.sprites.map(|s| s.1);
        let list = self.press_list(scene, cursor);
        let hit = press_pick(&list, |id| monster_visible(self.sim, animator, margin, id));
        if let Some(PointHit { id, near_miss }) = hit {
            let pick = self.sim.monster_pick(id, selection.contains(&id));
            return PressTarget::Unit(selection_input::MonsterPick { near_miss, ..pick });
        }
        if self.map_media.is_some() {
            return second_pick(&list);
        }
        self.ground_point(scene, cursor)
            .map_or(PressTarget::Nothing, |point| PressTarget::Ground { point })
    }

    fn pick_up_target(
        &self,
        scene: &PickScene,
        cursor: (i16, i16),
        selection: &[u32],
    ) -> Option<(i16, i16)> {
        let (view, mut list) = self.polygons(scene, cursor)?;
        let objects = self.objects_in_reach(scene, &view, cursor);
        if objects.is_empty() {
            return None;
        }
        list.extend(objects);
        sort_for_walk(&mut list);
        let list: Vec<PickSurface> = list.into_iter().map(|(_, s)| s).collect();
        let (index, identifier) = pick_up_object(&list, |i| self.sim.could_pick_up(selection, i))?;
        Some((i16::try_from(index).ok()?, identifier))
    }

    fn polygon_target(
        &self,
        scene: &PickScene,
        cursor: (i16, i16),
    ) -> selection_input::PressTarget {
        use selection_input::PressTarget;
        if self.map_media.is_none() {
            return self
                .ground_point(scene, cursor)
                .map_or(PressTarget::Nothing, |point| PressTarget::Ground { point });
        }
        let Some((_, mut under)) = self.polygons(scene, cursor) else {
            return PressTarget::Nothing;
        };
        sort_for_walk(&mut under);
        let list: Vec<PickSurface> = under.into_iter().map(|(_, s)| s).collect();
        second_pick(&list)
    }

    fn monster_visible(&self, id: u32) -> bool {
        let margin = media_margin(self.map_media);
        monster_visible(self.sim, self.sprites.map(|(_, anim)| anim), margin, id)
    }

    fn band_units(&self, scene: &PickScene, rect: selection::PixelRect) -> Vec<u32> {
        let Some((world, sprite_mgr)) = self.drawn() else {
            return Vec::new();
        };
        units_in_band(
            world,
            self.sim,
            scene.camera,
            sprite_mgr,
            scene.viewport,
            rect,
        )
    }

    fn lasso_units(
        &self,
        scene: &PickScene,
        rect: selection::PixelRect,
        lasso: &[(i16, i16)],
    ) -> Vec<u32> {
        let Some((world, sprite_mgr)) = self.drawn() else {
            return Vec::new();
        };
        drawn_units_in(
            world,
            scene.camera,
            sprite_mgr,
            scene.viewport,
            rect,
            Some(lasso),
            |id| self.sim.band_eligible(id),
        )
    }

    fn gesture_point(&self, scene: &PickScene, cursor: (i16, i16)) -> Option<(i32, i32)> {
        let (top, bottom) = self.bars;
        let (w, h) = (scene.viewport.0 as i32, scene.viewport.1 as i32);
        let x = i32::from(cursor.0).clamp(0, (w - 1).max(0));
        let y = i32::from(cursor.1).clamp(top, (h - bottom - 1).max(top));
        self.ground_point(scene, (x as i16, y as i16))
    }
}

fn sort_for_walk(list: &mut [(u32, PickSurface)]) {
    list.sort_by_key(|&(key, _)| std::cmp::Reverse(key));
}

impl selection_input::SelectionWorld for PickWorld<'_> {
    fn press_target(&mut self, cursor: (i16, i16)) -> selection_input::PressTarget {
        if let Some(point) = self.overhead_map_click {
            return selection_input::PressTarget::Ground { point };
        }
        match &self.game {
            GamePicks::Myth2(g) => g.press_target(&self.scene, &self.selection, cursor),
            GamePicks::Tfl(g) => g.press_target(&self.scene, cursor),
        }
    }

    fn pick_up_target(&mut self, cursor: (i16, i16), selection: &[u32]) -> Option<(i16, i16)> {
        if self.overhead_map_click.is_some() {
            return None;
        }
        match &self.game {
            GamePicks::Myth2(g) => g.pick_up_target(&self.scene, cursor, selection),
            GamePicks::Tfl(g) => g.pick_up_target(&self.scene, cursor, selection),
        }
    }

    fn polygon_target(&mut self, cursor: (i16, i16)) -> selection_input::PressTarget {
        if let Some(point) = self.overhead_map_click {
            return selection_input::PressTarget::Ground { point };
        }
        match &self.game {
            GamePicks::Myth2(g) => g.polygon_target(&self.scene, cursor),
            GamePicks::Tfl(g) => g.surface(&self.scene, cursor),
        }
    }

    fn monster_visible(&mut self, id: u32) -> bool {
        match &self.game {
            GamePicks::Myth2(g) => g.monster_visible(id),
            GamePicks::Tfl(_) => true,
        }
    }

    fn special_against_friendlies(&mut self, selection: &[u32]) -> Vec<u32> {
        match &self.game {
            GamePicks::Myth2(g) => g.sim.special_against_friendlies(selection),
            GamePicks::Tfl(_) => selection.to_vec(),
        }
    }

    fn band_units(&mut self, rect: selection::PixelRect) -> Vec<u32> {
        match &self.game {
            GamePicks::Myth2(g) => g.band_units(&self.scene, rect),
            GamePicks::Tfl(g) => g.band_units(&self.scene, rect),
        }
    }

    fn lasso_units(&mut self, lasso: &[(i16, i16)]) -> Vec<u32> {
        let rect = crate::touch_input::polygon_bounds(lasso);
        match &self.game {
            GamePicks::Myth2(g) => g.lasso_units(&self.scene, rect, lasso),
            GamePicks::Tfl(g) => g.lasso_units(&self.scene, rect, lasso),
        }
    }

    fn gesture_point(&mut self, cursor: (i16, i16)) -> Option<(i32, i32)> {
        if let Some(point) = self.overhead_map_click {
            return Some(point);
        }
        match &self.game {
            GamePicks::Myth2(g) => g.gesture_point(&self.scene, cursor),
            GamePicks::Tfl(g) => g.gesture_point(&self.scene, cursor),
        }
    }

    fn gesture_facing(&mut self, from: (i16, i16), to: (i16, i16)) -> u16 {
        if self.overhead_map_click.is_some() {
            return mandrake_math::engine::arctangent(
                i32::from(from.0) - i32::from(to.0),
                i32::from(to.1) - i32::from(from.1),
            );
        }
        match &self.game {
            GamePicks::Myth2(_) => 0,
            GamePicks::Tfl(g) => g.gesture_facing(&self.scene, from, to),
        }
    }

    fn unit_location(&mut self, id: u32) -> Option<(i32, i32)> {
        match &self.game {
            GamePicks::Myth2(g) => g.sim.unit_location(id),
            GamePicks::Tfl(g) => g.unit_location(id),
        }
    }

    fn same_type_flood(&mut self, base: u32) -> Vec<u32> {
        match &self.game {
            GamePicks::Myth2(g) => g.sim.same_type_flood(base),
            GamePicks::Tfl(g) => g.same_type_flood(&self.scene, base),
        }
    }

    fn all_controlled(&mut self, selection: &[u32]) -> bool {
        match &self.game {
            GamePicks::Myth2(g) => g.sim.all_controlled(selection),
            GamePicks::Tfl(_) => false,
        }
    }
}

pub(crate) fn sprite_screen_rect(
    sprite: &BillboardInstance,
    camera: &Camera,
    viewport: (u32, u32),
) -> Option<[f32; 4]> {
    let (right, up) = if sprite.flags & BILLBOARD_FLAG_SCREEN_ALIGNED != 0 {
        let (r, u, _) = camera.view_axes();
        (r, u)
    } else {
        sprite.sprite_basis(camera.eye_position())
    };
    let ([x0, x1], [y0, y1]) = sprite.effective_quad_bounds();
    let mut rect = [f32::MAX, f32::MAX, f32::MIN, f32::MIN];
    for (ox, oy) in [(x0, y0), (x1, y0), (x0, y1), (x1, y1)] {
        let p = sprite.position;
        let corner = [
            p[0] + right[0] * ox + up[0] * oy,
            p[1] + right[1] * ox + up[1] * oy,
            p[2] + right[2] * ox + up[2] * oy,
        ];
        let [x, y] = camera
            .frame_projection(corner, viewport.0, viewport.1)?
            .origin;
        rect = [
            rect[0].min(x),
            rect[1].min(y),
            rect[2].max(x),
            rect[3].max(y),
        ];
    }
    Some(rect)
}

fn units_in_band(
    world: &WorldView,
    sim: &dyn Myth2PickSim,
    camera: &Camera,
    sprite_mgr: &ClientSpriteManager,
    viewport: (u32, u32),
    rect: selection::PixelRect,
) -> Vec<u32> {
    drawn_units_in_rect(world, camera, sprite_mgr, viewport, rect, |id| {
        sim.band_eligible(id)
    })
}

pub(crate) fn drawn_units_in_rect(
    world: &WorldView,
    camera: &Camera,
    sprite_mgr: &ClientSpriteManager,
    viewport: (u32, u32),
    rect: selection::PixelRect,
    keep: impl Fn(u32) -> bool,
) -> Vec<u32> {
    drawn_units_in(world, camera, sprite_mgr, viewport, rect, None, keep)
}

/// The drawn units whose sprites meet `rect` and, with a lasso, whose sprites' middles are inside
/// it; nearest first.
fn drawn_units_in(
    world: &WorldView,
    camera: &Camera,
    sprite_mgr: &ClientSpriteManager,
    viewport: (u32, u32),
    rect: selection::PixelRect,
    lasso: Option<&[(i16, i16)]>,
    keep: impl Fn(u32) -> bool,
) -> Vec<u32> {
    let pick = [
        rect.left.max(0) as f32,
        rect.top.max(0) as f32,
        rect.right.min(viewport.0 as i32) as f32,
        rect.bottom.min(viewport.1 as i32) as f32,
    ];
    let eye = camera.eye_position();
    let forward = camera.view_axes().2;
    let mut hits: Vec<(f32, u32)> = world
        .monsters
        .iter()
        .filter_map(|o| {
            let id = o.monster?.id;
            if world.unit(id).is_none() || !keep(id) {
                return None;
            }
            let f = monster_frame_rect(o, camera, viewport)?;
            let frame_hit = pick[0] < f.right as f32
                && pick[2] > f.left as f32
                && pick[1] < f.bottom as f32
                && pick[3] > f.top as f32;
            if !frame_hit {
                return None;
            }
            let sprite = drawn_monster_sprite(o, world, camera, sprite_mgr)?;
            let [l, t, r, b] = sprite_screen_rect(&sprite, camera, viewport)?;
            if !(pick[0] < r && pick[2] > l && pick[1] < b && pick[3] > t) {
                return None;
            }
            if let Some(lasso) = lasso
                && !crate::touch_input::polygon_contains(lasso, ((l + r) * 0.5, (t + b) * 0.5))
            {
                return None;
            }
            let p = sprite.position;
            let depth = (p[0] - eye[0]) * forward[0]
                + (p[1] - eye[1]) * forward[1]
                + (p[2] - eye[2]) * forward[2];
            Some((depth, id))
        })
        .collect();
    hits.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
    hits.into_iter().map(|(_, id)| id).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use PickSurface::{Mesh, Model, Monster, Object};

    #[test]
    fn a_pick_up_is_the_first_object_taken_before_the_polygon() {
        let ground = Mesh {
            point: [0, 0],
            cell_flags: 0,
        };
        let takes = |i: i32| (i % 2 == 0).then_some(i * 10);
        let list = [
            Monster { id: 1, outside: 0 },
            Object { index: 3 },
            Object { index: 4 },
            ground,
            Object { index: 6 },
        ];
        assert_eq!(pick_up_object(&list, takes), Some((4, 40)));
        assert_eq!(pick_up_object(&list[..2], takes), None);
        let behind = [
            Object { index: 3 },
            Model { point: [0; 3] },
            Object { index: 6 },
        ];
        assert_eq!(pick_up_object(&behind, takes), None);
        assert_eq!(
            pick(&[Object { index: 4 }, ground], &mut 0),
            Picked::Mesh { cell_flags: 0 }
        );
    }

    fn hit(id: u32, near_miss: bool) -> Option<PointHit> {
        Some(PointHit { id, near_miss })
    }

    const HILL: PickSurface = Mesh {
        point: [100, 200],
        cell_flags: 0,
    };
    const WATER: PickSurface = Mesh {
        point: [100, 200],
        cell_flags: 0x800,
    };
    const ROOF: PickSurface = Model {
        point: [300, 400, 500],
    };

    #[test]
    fn a_polygon_nearer_than_the_sprite_ends_the_press() {
        let unit = Monster { id: 1, outside: 0 };
        assert_eq!(press_pick(&[unit, HILL], |_| true), hit(1, false));
        assert_eq!(press_pick(&[HILL, unit], |_| true), None);
        assert_eq!(press_pick(&[ROOF, unit], |_| true), None);
        assert_eq!(polygon_point(&[unit, ROOF, HILL]), Some([300, 400]));
    }

    #[test]
    fn a_near_miss_seen_before_a_polygon_is_the_result() {
        let near = Monster { id: 1, outside: 7 };
        let body = Monster { id: 2, outside: 0 };
        assert_eq!(press_pick(&[near, HILL, body], |_| true), hit(1, true));
        assert_eq!(press_pick(&[near, HILL, body], |id| id != 1), None);
    }

    #[test]
    fn the_walk_goes_on_past_the_surface_of_media() {
        let unit = Monster { id: 1, outside: 0 };
        assert_eq!(press_pick(&[WATER, unit], |_| true), hit(1, false));
        assert_eq!(
            press_pick(&[WATER, HILL, ROOF, unit], |_| true),
            hit(1, false)
        );
        assert_eq!(press_pick(&[WATER, HILL], |_| true), None);
        let other = Monster { id: 2, outside: 0 };
        assert_eq!(press_pick(&[WATER, unit, HILL, other], |id| id != 1), None);
    }

    #[test]
    fn the_walk_over_monsters_keeps_its_rules() {
        let near = Monster { id: 1, outside: 3 };
        let nearer = Monster { id: 2, outside: 2 };
        let body = Monster { id: 3, outside: 0 };
        assert_eq!(press_pick(&[near, nearer], |_| true), hit(2, true));
        assert_eq!(press_pick(&[near, body, nearer], |_| true), hit(3, false));
        assert_eq!(
            press_pick(&[near, body, nearer], |id| id != 3),
            hit(2, true)
        );
        assert_eq!(press_pick(&[near, nearer], |id| id != 2), None);
    }

    #[test]
    fn ray_terrain_intersection_hits_narrow_elevated_bridge_near_far_edge() {
        let mut raw = vec![0u8; MeshTag::HEADER_SIZE + 32 * 32 * MeshTag::CELL_SIZE];
        raw[8..10].copy_from_slice(&1u16.to_be_bytes());
        raw[10..12].copy_from_slice(&1u16.to_be_bytes());
        raw[16..20].copy_from_slice(&((32 * 32 * MeshTag::CELL_SIZE) as u32).to_be_bytes());
        for y in 0..32usize {
            for x in 0..32usize {
                let phys: i16 = if (4..6).contains(&x) { 1068 } else { -2048 };
                let off = MeshTag::HEADER_SIZE + (y * 32 + x) * MeshTag::CELL_SIZE;
                raw[off..off + 2].copy_from_slice(&phys.to_be_bytes());
                raw[off + 10..off + 12].copy_from_slice(&(-1i16).to_be_bytes());
            }
        }
        let mesh = MeshTag::from_bytes(&raw).expect("synthetic bridge mesh");

        let half_w = f32::from(mesh.cell_width) * 0.5;
        let half_d = f32::from(mesh.cell_height) * 0.5;
        let bridge_y = 1068.0f32 / 512.0;
        let target_cx = 4.95f32;
        let target_cy = 16.0f32;
        let target = [half_w - target_cx, bridge_y, target_cy - half_d];
        let origin = [half_w - 0.0, 4.5, target_cy - half_d];
        let delta = [
            target[0] - origin[0],
            target[1] - origin[1],
            target[2] - origin[2],
        ];
        let len = (delta[0] * delta[0] + delta[1] * delta[1] + delta[2] * delta[2]).sqrt();
        let dir = [delta[0] / len, delta[1] / len, delta[2] / len];

        let hit = ray_terrain_intersection(origin, dir, &mesh).expect("ray hits elevated bridge");
        let hit_cx = half_w - hit[0];
        let hit_cy = hit[2] + half_d;

        assert!((hit[1] - bridge_y).abs() < 1e-3, "hit y={}", hit[1]);
        assert!((hit_cx - target_cx).abs() < 1e-2, "hit cx={hit_cx}");
        assert!((4.0..5.0).contains(&hit_cx), "hit cx={hit_cx}");
        assert!((hit_cy - target_cy).abs() < 1e-3, "hit cy={hit_cy}");
    }

    #[test]
    fn patched_m3_bridge_uses_physical_picking_vertices_and_1x1_triangles() {
        use mandrake_common::FourCC;
        use mandrake_m3_in_m2::{M3PatchOptions, patch_m3_mesh_for_m2};
        use mandrake_tag::mesh::MeshLod;
        use mandrake_tag::{MonolithTag, SBTagHeader, TagArchive, encode_c_string};
        use mandrake_view::media::mesh_vertex_height;

        let mut raw = vec![0u8; MeshTag::HEADER_SIZE + 32 * 32 * MeshTag::CELL_SIZE + 16 * 16 * 2];
        raw[4..8].copy_from_slice(b"pehw");
        raw[8..10].copy_from_slice(&1u16.to_be_bytes());
        raw[10..12].copy_from_slice(&1u16.to_be_bytes());
        let cells_bytes = (32 * 32 * MeshTag::CELL_SIZE) as u32;
        raw[16..20].copy_from_slice(&cells_bytes.to_be_bytes());
        raw[MeshLod::SECTION_OFFSET..MeshLod::SECTION_OFFSET + 4]
            .copy_from_slice(&cells_bytes.to_be_bytes());
        raw[MeshLod::SECTION_OFFSET + 4..MeshLod::SECTION_OFFSET + 8]
            .copy_from_slice(&(16u32 * 16 * 2).to_be_bytes());

        for y in 0..32usize {
            for x in 0..32usize {
                let is_bridge = (10..=14).contains(&x) && (8..=16).contains(&y);
                let (phys, flags, model_idx): (i16, u16, i16) = if is_bridge {
                    (1068, 0x3d66, -3130)
                } else {
                    (-2048, 0x3d33, -1)
                };
                let off = MeshTag::HEADER_SIZE + (y * 32 + x) * MeshTag::CELL_SIZE;
                raw[off..off + 2].copy_from_slice(&phys.to_be_bytes());
                raw[off + 4..off + 6].copy_from_slice(&flags.to_be_bytes());
                raw[off + 8..off + 10].copy_from_slice(&(-1152i16).to_be_bytes());
                raw[off + 10..off + 12].copy_from_slice(&model_idx.to_be_bytes());
            }
        }
        let lod_start = MeshTag::HEADER_SIZE + cells_bytes as usize;
        for i in 0..(16 * 16) {
            let off = lod_start + i * 2;
            raw[off..off + 2].copy_from_slice(&0xfff0u16.to_be_bytes());
        }

        let m2 = TagArchive::from_monolith_tags(
            "m2",
            vec![MonolithTag {
                header: SBTagHeader {
                    identifier: 0,
                    flags: 0,
                    tag_type_idx: 0,
                    name: encode_c_string("water"),
                    tag_type: FourCC(*b"medi"),
                    tag_id: FourCC(*b"wate"),
                    tag_data_offset: 0,
                    tag_data_size: 64,
                    user_data: 0,
                    version: 1,
                    destination: 0,
                    owner_index: 0,
                    signature: SBTagHeader::SIGNATURE,
                },
                data: vec![0u8; 64],
            }],
        )
        .unwrap();
        let m3 = TagArchive::from_monolith_tags("m3", Vec::new()).unwrap();

        let (patched_bytes, patched_mesh, _) =
            patch_m3_mesh_for_m2(&raw, FourCC(*b"brid"), &m2, &m3, M3PatchOptions::default())
                .unwrap();
        let mesh_flags = MeshTag::flags_from_bytes(&patched_bytes);
        let bridge = patched_mesh.cell_at(12, 12).unwrap();
        assert_eq!(
            mesh_vertex_height(
                bridge.physical_height,
                bridge.media_height,
                bridge.flags,
                bridge.model_index,
                mesh_flags,
            ),
            1068
        );
        let river = patched_mesh.cell_at(4, 12).unwrap();
        assert_eq!(
            mesh_vertex_height(
                river.physical_height,
                river.media_height,
                river.flags,
                river.model_index,
                mesh_flags,
            ),
            -1152
        );

        let lod = MeshLod::from_mesh_bytes(
            &patched_bytes,
            patched_mesh.cell_width,
            patched_mesh.cell_height,
        );
        assert!(lod.is_none());
        let tris: Vec<_> =
            mandrake_render::mesh::block_triangles(&patched_mesh, lod.as_ref(), 10, 12).collect();
        assert_eq!(tris.len(), 8);
        assert!(tris.iter().all(|&(_, is_media)| !is_media));
    }

    #[test]
    fn overhead_map_click_overrides_world_picks() {
        use selection_input::SelectionWorld;

        let mut raw = vec![0u8; MeshTag::HEADER_SIZE + 32 * 32 * MeshTag::CELL_SIZE];
        raw[8..10].copy_from_slice(&1u16.to_be_bytes());
        raw[10..12].copy_from_slice(&1u16.to_be_bytes());
        raw[16..20].copy_from_slice(&((32 * 32 * MeshTag::CELL_SIZE) as u32).to_be_bytes());
        let mesh = MeshTag::from_bytes(&raw).expect("synthetic mesh");
        let sim = mandrake_sim::Simulation::new(0);
        let camera = Camera::default();
        let point = (12345, 67890);

        let mut world = PickWorld::myth2(
            &sim,
            &mesh,
            &camera,
            (1280, 720),
            None,
            vec![1],
            None,
            ((0, 0), 0),
        )
        .with_overhead_map_click(Some(point));

        assert_eq!(
            world.press_target((10, 10)),
            selection_input::PressTarget::Ground { point }
        );
        assert_eq!(
            world.polygon_target((10, 10)),
            selection_input::PressTarget::Ground { point }
        );
        assert_eq!(world.gesture_point((10, 10)), Some(point));
        assert_eq!(world.pick_up_target((10, 10), &[1]), None);
    }

    #[test]
    fn tfl_lasso_units_filters_by_polygon() {
        use crate::world_view::{UnitPick, ViewUnit, WorldView};
        use mandrake_common::FourCC;
        use mandrake_tag::MonsterSequenceSlot;

        let mut raw = vec![0u8; MeshTag::HEADER_SIZE + 32 * 32 * MeshTag::CELL_SIZE];
        raw[8..10].copy_from_slice(&1u16.to_be_bytes());
        raw[10..12].copy_from_slice(&1u16.to_be_bytes());
        raw[16..20].copy_from_slice(&((32 * 32 * MeshTag::CELL_SIZE) as u32).to_be_bytes());
        let mesh = MeshTag::from_bytes(&raw).expect("synthetic mesh");

        let camera = Camera {
            target: [0.0, 0.0, 0.0],
            yaw: 0.0,
            pitch: 0.8,
            distance: 20.0,
            ..Camera::default()
        };
        let viewport = (1000, 1000);

        let make_unit = |id: u32, wx: i32, wy: i32| ViewUnit {
            id,
            archetype: FourCC(*b"warr"),
            team: 0,
            selected: false,
            position: [0.0; 3],
            engine_facing: 0,
            state_slot: MonsterSequenceSlot(0),
            still: true,
            health: 1.0,
            max_health: 1.0,
            object: None,
            monster: None,
            colour_row: None,
            pick: Some(UnitPick {
                monster: id,
                world: [wx, wy, 0],
                bounds: selection::ObjectBounds {
                    half_width: 128,
                    bottom: 0,
                    top: 256,
                },
                vitality: None,
                evaluation: 1,
                definition: FourCC(*b"warr"),
                dying: false,
            }),
        };

        // Two units at opposite corners of the map center so they project to distinct screen points.
        let center = 16 * 1024;
        let world_view = WorldView {
            units: vec![
                make_unit(1, center + 3072, center - 3072),
                make_unit(2, center - 3072, center + 3072),
            ],
            ..WorldView::default()
        };
        let tfl_view = crate::tfl_input::View {
            camera: &camera,
            size: viewport,
            mesh: &mesh,
            world: &world_view,
            models: None,
        };

        let r1 = {
            let hw = f32::from(mesh.cell_width) * crate::tfl_objects::TFL_CELL_SIZE * 0.5;
            let hd = f32::from(mesh.cell_height) * crate::tfl_objects::TFL_CELL_SIZE * 0.5;
            let project = |wx: i32, wy: i32| {
                let x = hw - wx as f32 / crate::tfl_objects::WORLD_PER_RENDER_UNIT;
                let z = wy as f32 / crate::tfl_objects::WORLD_PER_RENDER_UNIT - hd;
                let proj = camera
                    .frame_projection([x, 0.0, z], viewport.0, viewport.1)
                    .unwrap();
                selection::projected_frame_rect(
                    selection::ObjectBounds {
                        half_width: 128,
                        bottom: 0,
                        top: 256,
                    },
                    &proj,
                )
            };
            (
                project(center + 3072, center - 3072),
                project(center - 3072, center + 3072),
            )
        };
        let c1 = ((r1.0.left + r1.0.right) / 2, (r1.0.top + r1.0.bottom) / 2);
        let c2 = ((r1.1.left + r1.1.right) / 2, (r1.1.top + r1.1.bottom) / 2);
        assert_ne!(c1, c2);

        // A triangle whose bounding box covers both units, but whose interior contains only unit 1.
        let min_x = c1.0.min(c2.0) - 50;
        let max_x = c1.0.max(c2.0) + 50;
        let min_y = c1.1.min(c2.1) - 50;
        let max_y = c1.1.max(c2.1) + 50;
        let lasso = [
            (min_x as i16, min_y as i16),
            (max_x as i16, min_y as i16),
            (min_x as i16, max_y as i16),
        ];
        assert!(crate::touch_input::polygon_contains(
            &lasso,
            (c1.0 as f32, c1.1 as f32)
        ));
        assert!(!crate::touch_input::polygon_contains(
            &lasso,
            (c2.0 as f32, c2.1 as f32)
        ));

        let bounds = crate::touch_input::polygon_bounds(&lasso);
        assert_eq!(tfl_view.units_in(bounds, None), vec![1, 2]);
        assert_eq!(tfl_view.units_in(bounds, Some(&lasso)), vec![1]);
    }
}
