use super::*;

use crate::physics::distance_3d;

pub(super) fn evaluate_bezier_param(t: i16, p0: i32, p1: i32, p2: i32, p3: i32) -> i32 {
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

pub(super) fn evaluate_bezier_curve(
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
    object_grid: Option<&crate::setup::ObjectCellGrid>,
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
    let end_x = start_x + span;
    let end_y = start_y + span;
    let mut best: Option<(i32, usize, usize)> = None;

    let mut consider = |oi: usize, o: &M3Object| {
        if o.owner_type != 2 || (o.flags & 0x0200_0200) != 0 {
            return;
        }
        let Some(mi) = o.owner_index else {
            return;
        };
        let dist = crate::monsters::distance_2d(origin[0], origin[1], o.x, o.y);
        if best.is_none_or(|(bd, _, best_oi)| dist < bd || (dist == bd && oi < best_oi)) {
            best = Some((dist, mi, oi));
        }
    };

    if let Some(grid) = object_grid.filter(|g| g.is_initialized()) {
        let grid_end_x = end_x.min(mw);
        let grid_end_y = end_y.min(mh);
        for cy in start_y..grid_end_y {
            for cx in start_x..grid_end_x {
                for oi in grid.iter_cell(cx, cy) {
                    consider(oi, &objects[oi]);
                }
            }
        }
        if end_x > mw || end_y > mh {
            for &oi in grid.oob_objects() {
                let o = &objects[oi];
                let cx = o.x >> 9;
                let cy = o.y >> 9;
                if cx >= start_x && cx < end_x && cy >= start_y && cy < end_y {
                    consider(oi, o);
                }
            }
        }
    } else {
        for (oi, o) in objects.iter().enumerate() {
            let cx = o.x >> 9;
            let cy = o.y >> 9;
            if cx < start_x || cx >= end_x || cy < start_y || cy >= end_y {
                continue;
            }
            consider(oi, o);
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

pub(super) type LightningScarSeg = ([i32; 3], [i32; 3], crate::data::LightningDef);

pub(super) fn step_lightning_bolt(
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

pub(super) fn update_lightning_projectiles(ctx: &mut M3SimCtx<'_>) {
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
