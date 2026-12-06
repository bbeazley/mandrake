use std::collections::{HashMap, HashSet};

use mandrake_common::FourCC;
use mandrake_math::engine::trig_tables;

use crate::data::M3Data;
use crate::monsters::{
    ACTION_STANDING, MONS_FLAG_CHASING, MONS_FLAG_INACTIVE, MONS_FLAG_MAP_ACTION_MOVE,
    MONS_FLAG_RECALC_PATH, MONS_FLAG_STOP, distance_2d,
};
use crate::physics::{OBJ_FLAG_INACTIVE, m3_arctangent as arctangent};
use crate::projectiles::M3Projectile;
use crate::rng::M3Rng;
use crate::setup::{M3Monster, M3Object};
use crate::snapshot::{
    M3CameraAction, M3CameraHint, M3CameraMove, M3CameraShake, M3CameraTarget, M3FadeState,
    M3GameOutcome, M3GameOutcomeKind, M3NarrationEvent, M3SoundEvent,
};

use super::tactics::{SpatialGroup, ntrp_segment_count, ntrp_segment_point};
use super::*;

impl MapActionRuntime {
    pub(super) fn execute_acli(&mut self, idx: usize, tick: i32, rng: &mut M3Rng) -> u32 {
        let mut acti_vals = Vec::new();
        self.collect_param_values(idx, b"acti", 0, &mut acti_vals);
        acti_vals.truncate(0x20);
        let acti: Vec<u16> = acti_vals.into_iter().map(|v| v as u16).collect();
        let mut acted = false;

        if !acti.is_empty() {
            let n = acti.len() as i32;
            let only = self.param_flag(idx, b"only");
            let rand = self.param_flag(idx, b"rand");
            let acch = self
                .find_first_param_values(idx, b"acch", None, 0)
                .filter(|v| v.len() == acti.len());

            if only || rand {
                let acch_data_off = acch
                    .as_ref()
                    .and_then(|_| self.find_first_param_data_offset(idx, b"acch", 0));
                let start = if rand {
                    (i32::from(rng.draw(SITE_ACLI_RAND)) % n) as usize
                } else {
                    0
                };
                let mut k = start;
                loop {
                    if let Some(target) = self.find_by_id(acti[k]) {
                        let eligible = (self.actions[target].record.flags
                            & (FLAG_ACTIVATE_ONCE | FLAG_EVER_ACTIVATED))
                            != (FLAG_ACTIVATE_ONCE | FLAG_EVER_ACTIVATED);
                        if eligible {
                            let take = match acch_data_off {
                                Some(data_off) => {
                                    let byte_off = data_off + target * 4;
                                    let raw = self
                                        .param_buf
                                        .get(byte_off..byte_off + 4)
                                        .map(|b| i32::from_le_bytes([b[0], b[1], b[2], b[3]]))
                                        .unwrap_or(0);
                                    let chance = i32::from((raw >> 8) as i16);
                                    let roll = i32::from((rng.draw(SITE_ACLI_CHANCE) >> 8) as u8);
                                    roll < chance
                                }
                                None => true,
                            };
                            if take {
                                self.activate_action(target, tick, rng);
                                acted = true;
                                break;
                            }
                        }
                    }
                    k = (k + 1) % acti.len();
                    if k == start {
                        break;
                    }
                }
            } else if let Some(c) = &acch {
                for (i, &id) in acti.iter().enumerate() {
                    let chance = i32::from((c[i] >> 8) as i16);
                    let roll = i32::from((rng.draw(SITE_ACLI_CHANCE) >> 8) as u8);
                    if roll >= chance {
                        continue;
                    }
                    if let Some(target) = self.find_by_id(id) {
                        self.activate_action(target, tick, rng);
                        acted = true;
                    }
                }
            } else {
                for &id in &acti {
                    if let Some(target) = self.find_by_id(id) {
                        self.activate_action(target, tick, rng);
                    }
                }
                acted = true;
            }
        }

        let mut deac_vals = Vec::new();
        self.collect_param_values(idx, b"deac", 0, &mut deac_vals);
        deac_vals.truncate(0x20);
        if !deac_vals.is_empty() {
            let dech = self
                .find_first_param_values(idx, b"dech", None, 0)
                .filter(|v| v.len() == deac_vals.len());
            match dech {
                Some(c) => {
                    for (i, &id) in deac_vals.iter().enumerate() {
                        let chance = i32::from((c[i] >> 8) as i16);
                        let roll = i32::from((rng.draw(SITE_ACLI_DECH) >> 8) as u8);
                        if roll < chance
                            && let Some(target) = self.find_by_id(id as u16)
                        {
                            self.deactivate_action(target, tick, rng);
                            acted = true;
                        }
                    }
                }
                None => {
                    for id in deac_vals {
                        if let Some(target) = self.find_by_id(id as u16) {
                            self.deactivate_action(target, tick, rng);
                        }
                    }
                    return 2;
                }
            }
        }
        if acted { 2 } else { 0 }
    }

    pub(super) fn execute_geom(
        &mut self,
        idx: usize,
        data: &M3Data,
        rng: &mut M3Rng,
        objects: &[M3Object],
        monsters: &[M3Monster],
        projectiles: &[M3Projectile],
    ) -> u32 {
        const MAX_RECORDS: usize = 0x190;
        #[derive(Clone, Copy)]
        struct GeomRecord {
            id: i16,
            point: Option<(i32, i32)>,
            inside: bool,
        }
        let add_record = |records: &mut Vec<GeomRecord>, id: i16, point: (i32, i32)| {
            if records.iter().any(|r| r.id == id) || records.len() > MAX_RECORDS {
                return;
            }
            records.push(GeomRecord {
                id,
                point: Some(point),
                inside: false,
            });
        };

        let has_subj = self
            .find_first_param_values(idx, b"subj", Some(TYPE_MONSTERS), 0)
            .is_some();
        let has_type = self
            .find_first_param_values(idx, b"type", Some(TYPE_TAG_NAME), 0)
            .is_some();
        let has_objects = self
            .find_first_param_values(idx, b"obje", Some(TYPE_OBJECTS), 0)
            .is_some();
        if ((has_type || has_objects) && has_subj) || (has_type && has_objects) {
            return 0;
        }

        let mut records: Vec<GeomRecord> = Vec::new();
        if has_subj {
            let mut subj_ids = Vec::new();
            self.collect_param_values_typed(idx, b"subj", TYPE_MONSTERS, 0, &mut subj_ids);
            subj_ids.truncate(MAX_RECORDS);

            if self.param_flag(idx, b"mark") {
                let uncr = self.param_flag(idx, b"uncr");
                for &raw_id in &subj_ids {
                    let id = raw_id as i16;
                    let Some(m) = data
                        .mesh
                        .mesh
                        .markers
                        .iter()
                        .find(|mk| mk.marker_type == 3 && mk.marker_id == id)
                    else {
                        continue;
                    };
                    if uncr {
                        let created = monsters.iter().any(|mo| mo.identifier == id);
                        if created || m.difficulty_flags > self.difficulty {
                            continue;
                        }
                    }
                    add_record(&mut records, id, (m.x, m.y));
                }
            } else {
                let mut subjects = self.resolve_active_monsters(&subj_ids, monsters);
                let excluded = if self
                    .find_first_param_values(idx, b"obje", Some(TYPE_MONSTERS), 0)
                    .is_some()
                {
                    let mut excl_ids = Vec::new();
                    self.collect_param_values_typed(idx, b"obje", TYPE_MONSTERS, 0, &mut excl_ids);
                    excl_ids.truncate(MAX_RECORDS);
                    self.resolve_alive_monsters(&excl_ids, monsters)
                } else {
                    Vec::new()
                };

                let (mown, mtea, mtyp) = (
                    self.param_flag(idx, b"mown"),
                    self.param_flag(idx, b"mtea"),
                    self.param_flag(idx, b"mtyp"),
                );
                if mown || mtea || mtyp {
                    let Some(&first) = subjects.first() else {
                        return 0;
                    };
                    let one = &monsters[first];
                    let one_team = if (one.flags2 & 0x1000) != 0 {
                        -1
                    } else {
                        one.team
                    };
                    let mut like = Vec::new();
                    for (k, o) in monsters.iter().enumerate() {
                        if !o.alive || o.identifier == 0 || (o.flags & MONS_FLAG_INACTIVE) != 0 {
                            continue;
                        }
                        let same_unit = o.unit_tag == one.unit_tag;
                        let o_team = if (o.flags2 & 0x1000) != 0 { -1 } else { o.team };
                        let by_owner = mown && o_team == one_team;
                        let by_team = mtea && o_team == one_team;
                        let keep = if by_owner || by_team {
                            !mtyp || same_unit
                        } else {
                            mtyp && !mown && !mtea && same_unit
                        };
                        if keep {
                            like.push(k);
                        }
                    }
                    subjects = like;
                }

                if let Some(team) = self
                    .find_first_param_values(idx, b"mont", Some(TYPE_INTEGER), 0)
                    .and_then(|v| v.first().copied())
                {
                    subjects.retain(|&mi| {
                        let m = &monsters[mi];
                        let t = if (m.flags2 & 0x1000) != 0 { -1 } else { m.team };
                        i32::from(t) == team
                    });
                }

                let hold_list = self
                    .find_first_param_values(idx, b"hold", Some(TYPE_TAG_NAME), 0)
                    .or_else(|| self.find_first_param_values(idx, b"noho", Some(TYPE_TAG_NAME), 0));
                let noho = self
                    .find_first_param_values(idx, b"noho", Some(TYPE_TAG_NAME), 0)
                    .is_some();
                let vit_below = self
                    .find_first_param_values(idx, b"hef<", Some(TYPE_FIXED), 0)
                    .and_then(|v| v.first().copied());
                let vit_above = self
                    .find_first_param_values(idx, b"hef>", Some(TYPE_FIXED), 0)
                    .and_then(|v| v.first().copied());
                let f_taun = self.param_flag(idx, b"taun");
                let f_subt = self.param_flag(idx, b"subt");
                let f_atta = self.param_flag(idx, b"atta");
                let f_move = self.param_flag(idx, b"move");
                let f_stan = self.param_flag(idx, b"stan");
                let int_param = |name: &[u8; 4]| {
                    self.find_first_param_values(idx, name, Some(TYPE_INTEGER), 0)
                        .and_then(|v| v.first().copied())
                };
                let pow_gt = int_param(b"pow>");
                let pow_lt = int_param(b"pow<");
                let amm_gt = int_param(b"amm>");
                let amm_lt = int_param(b"amm<");
                let exp_gt = int_param(b"exp>");
                let exp_lt = int_param(b"exp<");
                let man_gt = int_param(b"man>");
                let man_lt = int_param(b"man<");

                for &mi in &subjects {
                    let m = &monsters[mi];
                    let o = &objects[m.object_index];
                    if let Some(tag_val) = hold_list.as_ref().and_then(|v| v.first().copied()) {
                        let want_tag = FourCC((tag_val as u32).to_be_bytes());
                        let mut holding = m.carried_object.is_some_and(|coi| {
                            objects.get(coi).is_some_and(|co| {
                                co.owner_type == 4 && co.dormant_proj_tag == Some(want_tag)
                            })
                        });
                        if noho {
                            holding = !holding;
                        }
                        if !holding {
                            continue;
                        }
                    }
                    let frac = if o.max_vitality == 0 {
                        0
                    } else {
                        (i32::from(o.vitality) << 16) / i32::from(o.max_vitality)
                    };
                    if vit_below.is_some_and(|v| frac >= v) || vit_above.is_some_and(|v| frac <= v)
                    {
                        continue;
                    }
                    if f_taun && m.action != crate::monsters::ACTION_TAUNTING {
                        continue;
                    }
                    if f_subt && excluded.contains(&mi) {
                        continue;
                    }
                    if f_atta && !(7..=9).contains(&m.action) {
                        continue;
                    }
                    if f_move && !(4..=5).contains(&m.action) {
                        continue;
                    }
                    if f_stan && m.action != ACTION_STANDING {
                        continue;
                    }
                    let power = data
                        .monster_defs
                        .get(&m.monster_tag)
                        .map_or(0, |d| i32::from(d.i16_at(0x1f2)));
                    let ammo = i32::from(m.ammo_remaining);
                    let exp = i32::from(m.experience);
                    let mana = i32::from(m.mana);
                    if pow_gt.is_some_and(|v| power <= v)
                        || pow_lt.is_some_and(|v| power >= v)
                        || amm_gt.is_some_and(|v| ammo <= v)
                        || amm_lt.is_some_and(|v| ammo >= v)
                        || exp_gt.is_some_and(|v| exp <= v)
                        || exp_lt.is_some_and(|v| exp >= v)
                        || man_gt.is_some_and(|v| mana <= v)
                        || man_lt.is_some_and(|v| mana >= v)
                    {
                        continue;
                    }
                    add_record(&mut records, m.identifier, (o.x, o.y));
                }
            }
        }

        if has_type {
            let tags = self
                .find_first_param_values(idx, b"type", Some(TYPE_TAG_NAME), 0)
                .unwrap_or_default();
            if self.datum_ids.object_grid.is_initialized() {
                let mut matched: Vec<usize> = Vec::new();
                for &oi in &self.datum_ids.dormant_proj_indices {
                    let o = &objects[oi];
                    if o.identifier == 0
                        || (o.flags & (OBJ_FLAG_INACTIVE | 0x200)) != 0
                        || o.owner_type != 4
                    {
                        continue;
                    }
                    if let Some(tag) = o.dormant_proj_tag
                        && tags.contains(&i32::from_be_bytes(tag.0))
                    {
                        matched.push(oi);
                    }
                }
                for (pi, p) in projectiles.iter().enumerate() {
                    if !p.alive {
                        continue;
                    }
                    let oi = p.object_index;
                    let Some(o) = objects.get(oi) else {
                        continue;
                    };
                    if o.identifier == 0
                        || (o.flags & (OBJ_FLAG_INACTIVE | 0x200)) != 0
                        || o.owner_type != 3
                        || o.owner_index != Some(pi)
                    {
                        continue;
                    }
                    if tags.contains(&i32::from_be_bytes(p.def_tag.0)) {
                        matched.push(oi);
                    }
                }
                matched.sort_unstable();
                matched.dedup();
                for oi in matched {
                    let o = &objects[oi];
                    add_record(&mut records, o.identifier, (o.x, o.y));
                    if records.len() >= MAX_RECORDS {
                        break;
                    }
                }
            } else {
                for o in objects {
                    if o.identifier == 0 || (o.flags & (OBJ_FLAG_INACTIVE | 0x200)) != 0 {
                        continue;
                    }
                    let ptag = match o.owner_type {
                        4 => o.dormant_proj_tag,
                        3 => o
                            .owner_index
                            .and_then(|pi| projectiles.get(pi))
                            .filter(|p| p.alive)
                            .map(|p| p.def_tag),
                        _ => None,
                    };
                    if let Some(tag) = ptag
                        && tags.contains(&i32::from_be_bytes(tag.0))
                    {
                        add_record(&mut records, o.identifier, (o.x, o.y));
                        if records.len() >= MAX_RECORDS {
                            break;
                        }
                    }
                }
            }
        }

        if has_objects {
            let ids = self
                .find_first_param_values(idx, b"obje", Some(TYPE_OBJECTS), 0)
                .unwrap_or_default();
            if self.datum_ids.object_grid.is_initialized() {
                for &id in &ids {
                    if records.len() >= MAX_RECORDS {
                        break;
                    }
                    if let Ok(id16) = i16::try_from(id)
                        && id16 != 0
                        && let Some(&oi) = self.datum_ids.object_id_to_index.get(&id16)
                        && let Some(o) = objects.get(oi)
                        && o.identifier == id16
                        && (o.flags & (OBJ_FLAG_INACTIVE | 0x200)) == 0
                    {
                        add_record(&mut records, o.identifier, (o.x, o.y));
                    }
                }
            } else {
                for &id in &ids {
                    if records.len() >= MAX_RECORDS {
                        break;
                    }
                    for o in objects {
                        if records.len() >= MAX_RECORDS {
                            break;
                        }
                        if o.identifier != 0
                            && i32::from(o.identifier) == id
                            && (o.flags & (OBJ_FLAG_INACTIVE | 0x200)) == 0
                        {
                            add_record(&mut records, o.identifier, (o.x, o.y));
                        }
                    }
                }
            }
        }

        let team_scan = self
            .find_first_param_values(idx, b"team", Some(TYPE_INTEGER), 0)
            .and_then(|v| v.first().copied());
        let mons_scan = self
            .find_first_param_values(idx, b"mons", Some(TYPE_TAG_NAME), 0)
            .and_then(|v| v.first().copied());
        let bmon_scan = self.param_flag(idx, b"bmon");
        if records.is_empty() && team_scan.is_none() && mons_scan.is_none() && !bmon_scan {
            return 0;
        }

        let mut area = false;
        if let Some(poly_vals) = self.find_first_param_values(idx, b"poly", Some(TYPE_POINT), 0)
            && poly_vals.len() >= 4
        {
            let poly: Vec<(i32, i32)> = poly_vals
                .as_chunks::<2>()
                .0
                .iter()
                .map(|&[x, y]| (x, y))
                .collect();
            let closed = self.param_flag(idx, b"clpo");
            for r in &mut records {
                let at = r.point.unwrap_or_default();
                r.inside = point_in_polygon(at, &poly, closed);
            }
            area = true;
        }

        let centre = self
            .find_first_param_values(idx, b"cent", Some(TYPE_POINT), 0)
            .and_then(|v| (v.len() >= 2).then_some((v[0], v[1])))
            .or_else(|| {
                let cid = self
                    .find_first_param_values(idx, b"cemo", Some(TYPE_MONSTERS), 0)
                    .and_then(|v| v.first().copied())?;
                let mi = monsters
                    .iter()
                    .position(|m| i32::from(m.identifier) == cid && m.alive)?;
                let o = &objects[monsters[mi].object_index];
                Some((o.x, o.y))
            });
        if let Some(c) = centre
            && let Some(radius) = self
                .find_first_param_values(idx, b"radi", Some(TYPE_DISTANCE), 0)
                .and_then(|v| v.first().copied())
        {
            for r in &mut records {
                let at = r.point.unwrap_or_default();
                let dx = at.0.wrapping_sub(c.0).wrapping_abs();
                let dy = at.1.wrapping_sub(c.1).wrapping_abs();
                r.inside = dx < radius
                    && dy < radius
                    && dy.wrapping_mul(dy).wrapping_add(dx.wrapping_mul(dx))
                        < radius.wrapping_mul(radius);
            }
            area = true;
        }

        if self.param_flag(idx, b"_map") {
            for r in &mut records {
                r.inside = true;
            }
            area = true;
        }

        let mut apply_scan = |picked: Vec<i16>| {
            for (n, &id) in picked.iter().enumerate() {
                if n < records.len() {
                    records[n].id = id;
                    records[n].inside = true;
                } else {
                    records.push(GeomRecord {
                        id,
                        point: None,
                        inside: true,
                    });
                }
            }
            records.truncate(picked.len());
        };
        if bmon_scan {
            let picked: Vec<i16> = monsters
                .iter()
                .filter(|m| {
                    m.alive
                        && m.identifier != 0
                        && (m.flags & MONS_FLAG_INACTIVE) == 0
                        && (m.flags2 & 0x4000) != 0
                })
                .map(|m| m.identifier)
                .collect();
            apply_scan(picked);
            area = true;
        }
        if let Some(team) = team_scan {
            let picked: Vec<i16> = monsters
                .iter()
                .filter(|m| {
                    m.alive
                        && m.identifier != 0
                        && (m.flags & MONS_FLAG_INACTIVE) == 0
                        && i32::from(if (m.flags2 & 0x1000) != 0 { -1 } else { m.team }) == team
                })
                .map(|m| m.identifier)
                .collect();
            apply_scan(picked);
            area = true;
        }
        if let Some(unit) = mons_scan {
            let picked: Vec<i16> = monsters
                .iter()
                .filter(|m| {
                    m.alive
                        && m.identifier != 0
                        && (m.flags & MONS_FLAG_INACTIVE) == 0
                        && (m.flags2 & 0x1000) == 0
                        && i32::from_be_bytes(m.unit_tag.0) == unit
                })
                .map(|m| m.identifier)
                .collect();
            apply_scan(picked);
            area = true;
        }

        let n = records.len() as i32;
        let coun = self
            .find_first_param_values(idx, b"coun", Some(TYPE_INTEGER), 0)
            .and_then(|v| v.first().copied());
        if let Some(c) = coun {
            for (j, r) in records.iter_mut().enumerate() {
                r.inside = c > j as i32;
            }
        }
        match self
            .find_first_param_values(idx, b"_min", Some(TYPE_INTEGER), 0)
            .and_then(|v| v.first().copied())
        {
            Some(min) if min > n => return 0,
            Some(_) => {}
            None if coun.is_none() && !area => return 0,
            None => {}
        }

        let kind = if has_subj {
            TYPE_MONSTERS
        } else {
            TYPE_OBJECTS
        };
        let names: [(&[u8; 4], bool, i16); 4] = [
            (b"insi", true, kind),
            (b"outs", false, kind),
            (b"inlo", true, TYPE_POINT),
            (b"oulo", false, TYPE_POINT),
        ];
        let resu = self.find_first_param_values(idx, b"resu", Some(TYPE_ACTIONS), 0);
        let name_lists: [Option<Vec<i32>>; 4] = [
            self.find_first_param_values(idx, b"insi", Some(TYPE_TAG_NAME), 0),
            self.find_first_param_values(idx, b"outs", Some(TYPE_TAG_NAME), 0),
            self.find_first_param_values(idx, b"inlo", Some(TYPE_TAG_NAME), 0),
            self.find_first_param_values(idx, b"oulo", Some(TYPE_TAG_NAME), 0),
        ];
        let mut targets = 1usize;
        if let Some(ref r) = resu {
            targets = r.len();
            for list in name_lists.iter().flatten() {
                targets = targets.min(list.len());
            }
        }
        let max_val = self
            .find_first_param_values(idx, b"_max", Some(TYPE_INTEGER), 0)
            .and_then(|v| v.first().copied())
            .unwrap_or(n) as i16;
        let rand = self.param_flag(idx, b"rand");
        let mut selected = false;

        for j in 0..targets.max(1) {
            let target = match &resu {
                Some(r) => r.get(j).and_then(|&id| self.find_by_id(id as u16)),
                None => Some(idx),
            };
            let Some(target) = target else {
                continue;
            };
            let mut any = false;
            for (ni, &(_, want, elem_kind)) in names.iter().enumerate() {
                let Some(field) = name_lists[ni].as_ref().and_then(|v| v.get(j).copied()) else {
                    continue;
                };
                let field_tag = FourCC((field as u32).to_be_bytes());
                let mut out_vals = Vec::new();
                let mut elem_count = 0i16;
                if !rand {
                    let mut left = max_val;
                    for r in records.iter().filter(|r| r.inside == want) {
                        if left > 0 {
                            if elem_kind == TYPE_POINT {
                                let (px, py) = r.point.unwrap_or_default();
                                out_vals.push(px);
                                out_vals.push(py);
                            } else {
                                out_vals.push(i32::from(r.id));
                            }
                            elem_count = elem_count.wrapping_add(1);
                        }
                        left = left.wrapping_sub(1);
                    }
                } else {
                    let mut list: Vec<usize> =
                        (0..records.len()).filter(|&k| records[k].inside).collect();
                    let picks = i32::from(max_val).min(list.len() as i32);
                    if picks > 0 {
                        let mut left = list.len() as u32;
                        for k in 0..picks as usize {
                            let a = (u32::from(rng.draw(SITE_GEOM_RAND)) * left) >> 16;
                            list.swap(k, k + a as usize);
                            left -= 1;
                        }
                        for &k in &list[..picks as usize] {
                            let r = records[k];
                            if elem_kind == TYPE_POINT {
                                let (px, py) = r.point.unwrap_or_default();
                                out_vals.push(px);
                                out_vals.push(py);
                            } else {
                                out_vals.push(i32::from(r.id));
                            }
                        }
                        elem_count = picks as i16;
                    } else if picks < 0 {
                        elem_count = picks as i16;
                    }
                }
                let params = &mut self.actions[target].record.parameters;
                params.retain(|p| !(p.name == field_tag && p.kind == elem_kind));
                params.push(mandrake_tag::MapActionParameter {
                    kind: elem_kind,
                    count: elem_count.max(0),
                    name: field_tag,
                    values: out_vals,
                });
                self.sync_param_buf(target);
                any |= elem_count != 0;
            }
            selected |= any;
        }
        if selected { 2 } else { 0 }
    }

    pub(super) fn execute_tuni(
        &mut self,
        idx: usize,
        data: &M3Data,
        rng: &mut M3Rng,
        objects: &[M3Object],
        monsters: &[M3Monster],
    ) -> u32 {
        let mut subjects = if let Some(team_id) = self.param_first(idx, b"team") {
            monsters
                .iter()
                .enumerate()
                .filter(|(_, m)| m.alive && m.identifier != 0 && i32::from(m.team) == team_id)
                .take(0x190)
                .map(|(mi, _)| mi)
                .collect()
        } else {
            let mut subj_ids = Vec::new();
            self.collect_param_values(idx, b"subj", 0, &mut subj_ids);
            self.resolve_active_monsters(&subj_ids, monsters)
        };

        let most = self.tuni_most_subjects.entry(idx).or_insert(0);
        if (subjects.len() as i16) > *most {
            *most = subjects.len() as i16;
        }
        let most_subjects = *most;

        let mut ok = true;
        let repo = self.param_flag(idx, b"repo");
        let igin = self.param_flag(idx, b"igin");

        let mut poly_vals = Vec::new();
        self.collect_param_values(idx, b"poly", 0, &mut poly_vals);
        if poly_vals.len() >= 4 {
            let poly: Vec<(i32, i32)> = poly_vals
                .as_chunks::<2>()
                .0
                .iter()
                .map(|&[x, y]| (x, y))
                .collect();
            let closed = self.param_flag(idx, b"clpo");
            subjects.retain(|&mi| {
                let o = &objects[monsters[mi].object_index];
                point_in_polygon((o.x, o.y), &poly, closed) != repo
            });
        }

        let mut radi_vals = Vec::new();
        self.collect_param_values(idx, b"radi", 0, &mut radi_vals);
        if radi_vals.len() >= 2 {
            let p0 = (radi_vals[0], radi_vals[1]);
            let radius = if radi_vals.len() >= 4 {
                distance_2d(p0.0, p0.1, radi_vals[2], radi_vals[3])
            } else {
                self.param_first(idx, b"crad").unwrap_or(0)
            };
            subjects.retain(|&mi| {
                let o = &objects[monsters[mi].object_index];
                let d = distance_2d(o.x, o.y, p0.0, p0.1);
                (d >= radius) == repo
            });
        }

        let mut fwan_vals = Vec::new();
        self.collect_param_values(idx, b"fwan", 0, &mut fwan_vals);
        if fwan_vals.len() >= 2 {
            let fx = fwan_vals[0];
            let fy = fwan_vals[1];
            for &mi in &subjects {
                let m = &monsters[mi];
                let wc = m.waypoint_count as usize;
                if m.waypoint_count <= 0 || wc > m.waypoints.len() {
                    ok = false;
                } else {
                    let wp = m.waypoints[wc - 1];
                    if distance_2d(fx, fy, wp[0], wp[1]) > 0x600 {
                        ok = false;
                    }
                }
            }
        }

        let por_lt = self.param_first(idx, b"por<");
        let por_gt = self.param_first(idx, b"por>");
        if por_lt.is_some() || por_gt.is_some() {
            let mut team0_pow = 0i32;
            let mut team1_pow = 0i32;
            for &mi in &subjects {
                let m = &monsters[mi];
                let cost = data
                    .monster_defs
                    .get(&m.monster_tag)
                    .map_or(0, |d| i32::from(d.i16_at(0x1f2)));
                if m.team == 0 {
                    team0_pow = team0_pow.wrapping_add(cost);
                } else if m.team == 1 {
                    team1_pow = team1_pow.wrapping_add(cost);
                }
            }
            let ratio = if team1_pow != 0 {
                team0_pow.wrapping_shl(16).wrapping_div(team1_pow)
            } else {
                i32::MAX
            };
            if por_lt.is_some_and(|v| ratio > v) {
                ok = false;
            }
            if por_gt.is_some_and(|v| ratio < v) {
                ok = false;
            }
        }

        let count = subjects.len() as i32;
        if let Some(v) = self.param_first(idx, b"___>")
            && count <= v
        {
            ok = false;
        }
        if let Some(v) = self.param_first(idx, b"___<")
            && count >= v
        {
            ok = false;
        }
        if let Some(v) = self.param_first(idx, b"___=")
            && count != v
        {
            ok = false;
        }

        if let Some(chng) = self.param_first(idx, b"chng") {
            if (self.actions[idx].record.flags & FLAG_FIRST_TRIGGER) != 0 {
                self.tuni_initial_count.insert(idx, count as i16);
                ok = false;
            } else {
                let initial = i32::from(self.tuni_initial_count.get(&idx).copied().unwrap_or(0));
                let delta = count - initial;
                if (chng > 0 && delta < chng) || (chng < 0 && delta > chng) {
                    ok = false;
                }
            }
        }

        let tec_gt = self.param_first(idx, b"tec>");
        let tec_lt = self.param_first(idx, b"tec<");
        let tec_eq = self.param_first(idx, b"tec=");
        if tec_gt.is_some() || tec_lt.is_some() || tec_eq.is_some() {
            let mut teams = HashSet::new();
            for &mi in &subjects {
                teams.insert(monsters[mi].team);
            }
            let team_count = teams.len() as i32;
            if tec_gt.is_some_and(|v| team_count <= v) {
                ok = false;
            }
            if tec_lt.is_some_and(|v| team_count >= v) {
                ok = false;
            }
            if tec_eq.is_some_and(|v| team_count != v) {
                ok = false;
            }
        }

        let check_sele = self.param_flag(idx, b"sele");
        let check_taun = self.param_flag(idx, b"taun");
        let ammo_thresh = self.param_first(idx, b"ammo");
        if check_sele || check_taun || ammo_thresh.is_some() {
            if subjects.is_empty() {
                if check_taun {
                    ok = false;
                }
            } else {
                let mut any_taunting = false;
                for &mi in &subjects {
                    let m = &monsters[mi];
                    if let Some(v) = ammo_thresh
                        && i32::from(m.ammo_remaining) <= v
                    {
                        ok = false;
                    }
                    if check_sele && (objects[m.object_index].flags & 0x1_0000) == 0 {
                        ok = false;
                    }
                    if m.action == crate::monsters::ACTION_TAUNTING {
                        any_taunting = true;
                    }
                }
                if check_taun && !any_taunting {
                    ok = false;
                }
            }
        }

        let gt_vit = self.param_first(idx, b">vit");
        let lt_vit = self.param_first(idx, b"<vit");
        let devi = self.param_first(idx, b"devi");
        if gt_vit.is_some() || lt_vit.is_some() || devi.is_some() {
            let mut sum = 0i64;
            for &mi in &subjects {
                let o = &objects[monsters[mi].object_index];
                let max_hp = i64::from(o.max_vitality);
                if max_hp > 0 {
                    sum += (i64::from(o.vitality.max(0)) << 16) / max_hp;
                }
            }
            let mean = if most_subjects <= 0 {
                0
            } else {
                (sum / i64::from(most_subjects)) as i32
            };
            if gt_vit.is_some_and(|v| v >= mean) {
                ok = false;
            }
            if lt_vit.is_some_and(|v| v <= mean) {
                ok = false;
            }
            if let Some(threshold) = devi {
                if (self.actions[idx].record.flags & FLAG_FIRST_TRIGGER) != 0 {
                    self.tuni_vitality_at_start.insert(idx, mean);
                    ok = false;
                } else {
                    let start = self.tuni_vitality_at_start.get(&idx).copied().unwrap_or(0);
                    let delta = mean.wrapping_sub(start);
                    if (threshold > 0 && delta <= threshold)
                        || (threshold < 0 && delta >= threshold)
                    {
                        ok = false;
                    }
                }
            }
        }

        let gt_pow = self.param_first(idx, b">pow");
        let lt_pow = self.param_first(idx, b"<pow");
        if gt_pow.is_some() || lt_pow.is_some() {
            let mut sum = 0i32;
            for &mi in &subjects {
                let m = &monsters[mi];
                let cost = data
                    .monster_defs
                    .get(&m.monster_tag)
                    .map_or(0, |d| i32::from(d.i16_at(0x1f2)));
                sum = sum.wrapping_add(cost);
            }
            let mean_pow = if most_subjects == 0 {
                0
            } else {
                ((sum as u32).wrapping_shl(16) / (most_subjects as u32)) as i32
            };
            if gt_pow.is_some_and(|v| mean_pow <= v) {
                ok = false;
            }
            if lt_pow.is_some_and(|v| mean_pow >= v) {
                ok = false;
            }
        }

        if self.param_flag(idx, b"user")
            && !subjects
                .iter()
                .any(|&mi| (monsters[mi].flags & MONS_FLAG_USER_CONTROLLED) != 0)
        {
            ok = false;
        }

        let diff = i32::from(self.difficulty);
        if self.param_first(idx, b">dif").is_some_and(|v| diff < v) {
            ok = false;
        }
        if self.param_first(idx, b"<dif").is_some_and(|v| diff > v) {
            ok = false;
        }
        if self.param_first(idx, b"=dif").is_some_and(|v| diff != v) {
            ok = false;
        }
        if self.param_first(idx, b"diff").is_some_and(|v| diff < v) {
            ok = false;
        }

        if let Some(clos_vals) = self.find_first_param_values(idx, b"clos", Some(TYPE_DISTANCE), 0)
            && !clos_vals.is_empty()
        {
            let inner = clos_vals[0];
            let outer = if clos_vals.len() > 1 {
                clos_vals[1]
            } else {
                inner + 1
            };
            let mut enem_ids = Vec::new();
            self.collect_param_values(idx, b"enem", 0, &mut enem_ids);
            let scan_all = enem_ids.is_empty();
            let enemies = if scan_all {
                Vec::new()
            } else {
                self.resolve_alive_monsters(&enem_ids, monsters)
            };
            ok = false;
            'outer: for &si in &subjects {
                let so = &objects[monsters[si].object_index];
                if scan_all {
                    let subj_team = monsters[si].team;
                    for m in monsters {
                        if !m.alive || (m.flags & MONS_FLAG_INACTIVE) != 0 || m.team == subj_team {
                            continue;
                        }
                        if igin && (m.flags2 & 0x4) != 0 {
                            continue;
                        }
                        let oo = &objects[m.object_index];
                        let dist = distance_2d(so.x, so.y, oo.x, oo.y);
                        if outer <= dist {
                            continue;
                        }
                        if inner < dist {
                            let r = i32::from((rng.draw(SITE_TUNI_CLOS_BAND) >> 8) as u8);
                            let q =
                                ((i32::from((outer - dist) as i16) << 8) / (outer - inner)) as i16;
                            if r >= i32::from(q) {
                                continue;
                            }
                        }
                        if data
                            .monster_defs
                            .get(&m.monster_tag)
                            .is_some_and(crate::data::MonsterDef::is_ambient)
                        {
                            continue;
                        }
                        ok = true;
                        break 'outer;
                    }
                } else {
                    for &ei in &enemies {
                        if igin && (monsters[ei].flags2 & 0x4) != 0 {
                            continue;
                        }
                        let eo = &objects[monsters[ei].object_index];
                        let dist = distance_2d(so.x, so.y, eo.x, eo.y);
                        if outer <= dist {
                            continue;
                        }
                        if inner < dist {
                            let r = i32::from((rng.draw(SITE_TUNI_CLOS_BAND) >> 8) as u8);
                            let q =
                                ((i32::from((outer - dist) as i16) << 8) / (outer - inner)) as i16;
                            if r >= i32::from(q) {
                                continue;
                            }
                        }
                        ok = true;
                        break 'outer;
                    }
                }
            }
        }

        self.set_glo_param(idx, 16);
        if ok { 2 } else { 0 }
    }

    pub(super) fn execute_gene(
        &self,
        idx: usize,
        data: &M3Data,
        rng: &mut M3Rng,
        objects: &mut [M3Object],
        monsters: &mut [M3Monster],
    ) -> u32 {
        let mut subj_ids = Vec::new();
        self.collect_param_values(idx, b"subj", 0, &mut subj_ids);
        let subjects = self.resolve_alive_monsters(&subj_ids, monsters);
        if subjects.is_empty() {
            return 0;
        }
        let Some(kind) = self.param_first(idx, b"type") else {
            return 0;
        };
        match kind {
            0 => {
                for &mi in &subjects {
                    let is_class_0 = data
                        .monster_defs
                        .get(&monsters[mi].monster_tag)
                        .is_some_and(|d| d.monster_class() == 0);
                    let mut fl = (monsters[mi].flags | 0x0040_0000 | MONS_FLAG_STOP) & !0x0080_0000;
                    if is_class_0 {
                        fl &= !0x8000_0000;
                    }
                    monsters[mi].flags = fl;
                    monsters[mi].special_requested = false;
                    monsters[mi].map_action_index = Some(idx);
                }
            }
            3 => {
                for &mi in &subjects {
                    let is_class_0 = data
                        .monster_defs
                        .get(&monsters[mi].monster_tag)
                        .is_some_and(|d| d.monster_class() == 0);
                    let mut fl = (monsters[mi].flags & !0x0040_0000) | MONS_FLAG_STOP | 0x0080_0000;
                    if is_class_0 {
                        fl &= !0x8000_0000;
                    }
                    monsters[mi].flags = fl;
                    monsters[mi].special_requested = true;
                }
            }
            4 => {
                for &mi in &subjects {
                    let o = &objects[monsters[mi].object_index];
                    monsters[mi].guard_pos = Some([o.x, o.y]);
                    monsters[mi].waypoint_count = 0;
                    monsters[mi].flags = (monsters[mi].flags | MONS_FLAG_STOP)
                        & !(MONS_FLAG_CHASING | MONS_FLAG_MAP_ACTION_MOVE);
                }
            }
            5 => {
                for &mi in &subjects {
                    crate::monsters::make_monster_taunt(data, rng, objects, monsters, mi);
                }
            }
            6 => {
                for &mi in &subjects {
                    crate::monsters::make_monster_celebrate(data, rng, objects, monsters, mi);
                }
            }
            _ => {}
        }
        2
    }

    pub(super) fn execute_soun(
        &mut self,
        idx: usize,
        tick: i32,
        data: &M3Data,
        objects: &[M3Object],
        monsters: &[M3Monster],
    ) -> u32 {
        if let ActionExtra::Sound(Some(end_tick)) = self.actions[idx].extra {
            if tick >= end_tick {
                return 2;
            }
            self.set_glo_param(idx, 12);
            return 0;
        }
        let Some(raw_tag) = self.param_first(idx, b"soun") else {
            return 0;
        };
        let sound_tag = FourCC(raw_tag.to_be_bytes());
        let mut subj_ids = Vec::new();
        self.collect_param_values(idx, b"subj", 0, &mut subj_ids);
        let mut sound_subjects = self.resolve_alive_monsters(&subj_ids, monsters);
        if !self.param_flag(idx, b"over") {
            sound_subjects.retain(|&mi| (monsters[mi].flags & MONS_FLAG_USER_CONTROLLED) == 0);
        }
        let position = sound_subjects.first().map(|&mi| {
            let o = &objects[monsters[mi].object_index];
            [o.x, o.y, o.z]
        });
        let tick_u32 = tick.max(0) as u32;
        self.sound_events.push(M3SoundEvent {
            tick: tick_u32,
            sound_tag,
            position,
        });
        let subtitle = data.sound_subtitles.get(&sound_tag).cloned();
        if subtitle.is_some() {
            self.active_subtitle = subtitle.clone();
        }
        self.narration_events.push(M3NarrationEvent {
            tick: tick_u32,
            sound_tag,
            subtitle,
        });
        let duration = data.sound_durations.get(&sound_tag).copied().unwrap_or(0);
        let end_tick = tick + duration;
        self.actions[idx].extra = ActionExtra::Sound(Some(end_tick));
        if tick >= end_tick {
            2
        } else {
            self.set_glo_param(idx, 12);
            0
        }
    }

    pub(super) fn execute_fade(&mut self, idx: usize, tick: i32) -> u32 {
        let fixed_to_f32 = |v: i32| ((v as f32) / 65536.0).clamp(0.0, 1.0);
        let r = self.param_first(idx, b"red_").map_or(0.0, fixed_to_f32);
        let g = self.param_first(idx, b"gree").map_or(0.0, fixed_to_f32);
        let b = self.param_first(idx, b"blue").map_or(0.0, fixed_to_f32);
        let alpha = self.param_first(idx, b"alph").map_or(1.0, fixed_to_f32);
        let fade_in_ticks = self.param_first(idx, b"inti").unwrap_or(0).max(0);
        let fade_out_ticks = self.param_first(idx, b"outi").unwrap_or(1).max(0);
        self.active_fade = Some(M3FadeState {
            color: [r, g, b],
            alpha,
            fade_in_ticks,
            fade_out_ticks,
            start_tick: tick.max(0) as u32,
        });
        2
    }

    pub(super) fn execute_endg(
        &mut self,
        idx: usize,
        tick: i32,
        monsters: &mut [M3Monster],
    ) -> u32 {
        if self.game_outcome.is_some() {
            return 2;
        }
        let light = self.param_flag(idx, b"ligh");
        let dark = self.param_flag(idx, b"dark");
        let failed_objective = self.param_flag(idx, b"fail");
        let mut winning_team = if light { 0 } else { 1 };
        if let Some(team) = self.param_first(idx, b"team") {
            winning_team = team as i16;
        }
        let kind = if winning_team == 0 && !dark {
            M3GameOutcomeKind::Victory
        } else {
            M3GameOutcomeKind::Defeat
        };
        if self.param_flag(idx, b"noce") {
            for m in monsters.iter_mut() {
                if m.identifier != 0 && m.team == winning_team {
                    m.flags |= MONS_FLAG_NO_CELEBRATE;
                }
            }
        }
        self.game_outcome = Some(M3GameOutcome {
            kind,
            end_tick: tick.max(0) as u32,
            failed_objective,
        });
        2
    }

    pub(super) fn execute_obmo(&mut self, idx: usize, tick: i32) -> u32 {
        let mode = self.param_first(idx, b"mode");
        let control_flags: u16 = match mode {
            Some(-1) => 0,
            Some(m) if (0..16).contains(&m) => 1u16 << (m as u32),
            _ => 0,
        };

        let mut dest_vals = Vec::new();
        self.collect_param_values(idx, b"dest", 0, &mut dest_vals);
        let dest = (dest_vals.len() >= 2).then(|| [dest_vals[0], dest_vals[1]]);
        let facing = self.param_first(idx, b"faci").map(|v| v as u16);
        let zoom = self.param_first(idx, b"zoom");
        let move_time_fixed = self.param_first(idx, b"tfcm");

        if let Some(dest_xy) = dest {
            self.last_camera_hint = Some(M3CameraHint {
                tick: tick.max(0) as u32,
                dest: dest_xy,
                facing: facing.unwrap_or(0),
                zoom,
                duration_fixed: move_time_fixed.unwrap_or(0),
            });
        }

        let (keep_control, movement) = if (control_flags & 2) != 0 {
            let keep = self.param_flag(idx, b"drco");
            let save_current = self.param_flag(idx, b"save");
            let target = if self.param_flag(idx, b"rest") {
                M3CameraTarget::RestoreSaved
            } else {
                M3CameraTarget::Point { dest, facing, zoom }
            };
            (
                Some(keep),
                Some(M3CameraMove {
                    target,
                    save_current,
                    linear_speed: self.param_first(idx, b"line"),
                    angular_speed: self.param_first(idx, b"angu"),
                    zoom_speed: self.param_first(idx, b"zint"),
                    max_time_fixed: self.param_first(idx, b"time"),
                    move_time_fixed,
                }),
            )
        } else {
            (None, None)
        };

        let shake = if self.param_flag(idx, b"shak") {
            let duration_ticks = self
                .param_first(idx, b"dura")
                .map_or(-1, |dura| ((i64::from(dura) * 30) >> 16) as i32);
            let intensity = self.param_first(idx, b"inte").unwrap_or(-1);
            Some(M3CameraShake {
                intensity,
                duration_ticks,
            })
        } else {
            None
        };

        let seq = self.camera_action_seq;
        self.camera_action_seq = self.camera_action_seq.wrapping_add(1);
        self.camera_actions.push(M3CameraAction {
            seq,
            tick: tick.max(0) as u32,
            control_flags,
            keep_control,
            movement,
            shake,
        });
        2
    }

    pub(super) fn execute_move(
        &mut self,
        idx: usize,
        data: &M3Data,
        objects: &mut [M3Object],
        monsters: &mut [M3Monster],
    ) -> u32 {
        let mut subj_ids = Vec::new();
        self.collect_param_values(idx, b"subj", 0, &mut subj_ids);
        subj_ids.truncate(0x12c);
        if subj_ids.is_empty() {
            return 0;
        }
        let monster_indices: Vec<usize> = subj_ids
            .iter()
            .filter_map(|&marker_id| {
                monsters.iter().position(|m| {
                    i32::from(m.identifier) == marker_id
                        && m.alive
                        && (m.flags & MONS_FLAG_USER_CONTROLLED) == 0
                })
            })
            .collect();
        let mut wayp_vals = Vec::new();
        self.collect_param_values(idx, b"wayp", 0, &mut wayp_vals);
        let mut points: Vec<(i32, i32)> = wayp_vals
            .as_chunks::<2>()
            .0
            .iter()
            .map(|&[x, y]| (x, y))
            .collect();
        if points.is_empty() {
            return 0;
        }
        if self.param_flag(idx, b"clos") && points.len() > 1 && !monster_indices.is_empty() {
            let (mut sx, mut sy) = (0i64, 0i64);
            for &mi in &monster_indices {
                let o = &objects[monsters[mi].object_index];
                sx += i64::from(o.x);
                sy += i64::from(o.y);
            }
            let n = monster_indices.len() as i64;
            let cx = (sx / n) as i32;
            let cy = (sy / n) as i32;
            let mut best = 0usize;
            let mut best_d = distance_2d(cx, cy, points[0].0, points[0].1);
            for (k, &(px, py)) in points.iter().enumerate().skip(1) {
                let d = distance_2d(cx, cy, px, py);
                if d < best_d {
                    best_d = d;
                    best = k;
                }
            }
            let chosen = points[best];
            points = vec![chosen];
            if let Some(p) = self.actions[idx]
                .record
                .parameters
                .iter_mut()
                .find(|p| &p.name.0 == b"wayp")
            {
                p.values = vec![chosen.0, chosen.1];
                p.count = 1;
            }
        }
        let mut flags = 0u16;
        if self.param_flag(idx, b"cycl") {
            flags |= 0x1;
        } else if self.param_flag(idx, b"back") {
            flags |= 0x3;
        }
        if self.param_flag(idx, b"prta") {
            flags |= 0x4;
        }
        let mut form_vals = Vec::new();
        self.collect_param_values(idx, b"form", 0, &mut form_vals);
        let formation = if let Some(&f) = form_vals.first() {
            flags |= 0x8;
            f as i16
        } else {
            0
        };
        let mut facing = 0u16;
        let mut obfa_ids = Vec::new();
        self.collect_param_values(idx, b"obfa", 0, &mut obfa_ids);
        let obfa = self.resolve_alive_monsters(&obfa_ids, monsters);
        if !obfa.is_empty() && !monster_indices.is_empty() {
            let center = |list: &[usize]| -> (i32, i32) {
                let (mut sx, mut sy) = (0i64, 0i64);
                for &mi in list {
                    let o = &objects[monsters[mi].object_index];
                    sx += i64::from(o.x);
                    sy += i64::from(o.y);
                }
                let n = list.len() as i64;
                ((sx / n) as i32, (sy / n) as i32)
            };
            let a = center(&monster_indices);
            let b = center(&obfa);
            flags |= 0x10;
            facing = arctangent(b.0.wrapping_sub(a.0), b.1.wrapping_sub(a.1));
        }
        let mut fifa_vals = Vec::new();
        self.collect_param_values(idx, b"fifa", 0, &mut fifa_vals);
        if let Some(&f) = fifa_vals.first() {
            flags |= 0x10;
            facing = f as u16;
        }
        if monster_indices.is_empty() {
            return 0;
        }
        crate::formations::execute_movement_command(
            data,
            objects,
            monsters,
            &monster_indices,
            &points,
            flags,
            formation,
            facing,
            Some(idx),
        );
        0
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn execute_plat(
        &mut self,
        idx: usize,
        tick: i32,
        data: &mut M3Data,
        rng: &mut M3Rng,
        objects: &mut Vec<M3Object>,
        monsters: &mut Vec<M3Monster>,
        projectiles: &mut Vec<M3Projectile>,
        explosions: &mut Vec<crate::combat::M3Explosion>,
        team_stats: &mut HashMap<i16, crate::combat::TeamCombatStats>,
        mesh_effects: &mut Vec<Option<crate::physics::M3MeshEffect>>,
        fire: &mut crate::fire::FireState,
        particle_clock: &mut Option<crate::setup::ParticleClockState>,
        mons_counters: &mut HashMap<FourCC, i16>,
        initializers: &mut [crate::setup::InitializerSlot],
        spatial_groups: &[SpatialGroup],
    ) -> u32 {
        let consumed = matches!(
            self.actions[idx].extra,
            ActionExtra::Platoon(PlatoonState {
                consumed_stat: true,
                ..
            })
        );
        if !consumed {
            let stat_ids = self.param_ids(idx, b"stat");
            if !stat_ids.is_empty() {
                let r = rng.draw(SITE_PLAT_STATE);
                let pick = (usize::from(r)) % stat_ids.len();
                let chosen = stat_ids[pick];
                if let ActionExtra::Platoon(ref mut ps) = self.actions[idx].extra {
                    ps.current_state_id = Some(chosen);
                    ps.consumed_stat = true;
                }
            }
        }
        let state_id = match self.actions[idx].extra {
            ActionExtra::Platoon(ref ps) => ps.current_state_id,
            _ => None,
        };
        if let Some(sid) = state_id
            && let Some(target_idx) = self.find_by_id(sid)
        {
            let _ = self.trigger_action(
                target_idx,
                tick,
                data,
                rng,
                objects,
                monsters,
                projectiles,
                explosions,
                team_stats,
                mesh_effects,
                fire,
                particle_clock,
                mons_counters,
                initializers,
                spatial_groups,
            );
            return 0;
        }
        4
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn execute_plmo(
        &mut self,
        idx: usize,
        tick: i32,
        data: &M3Data,
        rng: &mut M3Rng,
        objects: &mut [M3Object],
        monsters: &mut [M3Monster],
        groups: &[SpatialGroup],
    ) -> u32 {
        let Some(&parent_idx) = self.trigger_stack.iter().rev().nth(1) else {
            return 0;
        };
        let parent_id = self.actions[parent_idx].record.identifier;
        let mut squa_indices: Vec<usize> = Vec::new();
        let mut squa_ids = Vec::new();
        self.collect_param_values(parent_idx, b"init", 0, &mut squa_ids);
        self.collect_param_values(parent_idx, b"squa", 0, &mut squa_ids);
        self.collect_param_values(parent_idx, b"#squ", 0, &mut squa_ids);
        for sid in squa_ids {
            if let Some(sidx) = self.find_by_id(sid as u16)
                && !squa_indices.contains(&sidx)
            {
                squa_indices.push(sidx);
            }
        }
        let tag_squa = u32::from_be_bytes(*b"squa");
        for (ai, a) in self.actions.iter().enumerate() {
            if a.record.tag == tag_squa
                && a.record.parameters.iter().any(|p| {
                    &p.name.0 == b"plat" && p.values.iter().any(|&v| v as u16 == parent_id)
                })
                && !squa_indices.contains(&ai)
            {
                squa_indices.push(ai);
            }
        }

        let mut subj_monsters: Vec<usize> = Vec::new();
        for &sidx in &squa_indices {
            let mut subj_ids = Vec::new();
            self.collect_param_values(sidx, b"subj", 0, &mut subj_ids);
            for marker_id in subj_ids {
                if let Some(mi) = monsters
                    .iter()
                    .position(|m| i32::from(m.identifier) == marker_id && m.alive)
                {
                    subj_monsters.push(mi);
                }
            }
        }
        let centroid = if subj_monsters.is_empty() {
            (-1, -1)
        } else {
            let (mut sx, mut sy) = (0i32, 0i32);
            for &mi in &subj_monsters {
                let o = &objects[monsters[mi].object_index];
                sx = sx.wrapping_add(o.x);
                sy = sy.wrapping_add(o.y);
            }
            let cnt = subj_monsters.len() as i32;
            (sx.wrapping_div(cnt), sy.wrapping_div(cnt))
        };

        let prev_substate = match self.actions[idx].extra {
            ActionExtra::PlatoonMove(ref s) => s.substate,
            _ => -1,
        };
        let mut new_substate = prev_substate;
        if let ActionExtra::Platoon(ref mut ps) = self.actions[parent_idx].extra
            && ps.attack_alert
        {
            ps.attack_alert = false;
            new_substate = 3;
        }

        let mut radi_vals = Vec::new();
        self.collect_param_values(idx, b"radi", 0, &mut radi_vals);
        if !subj_monsters.is_empty() && radi_vals.len() == 2 {
            let r_min = radi_vals[0];
            let r_max = radi_vals[1];
            let my_team = monsters[subj_monsters[0]].team;
            let mut min_dist = i32::MAX;
            let mut found = false;
            for g in groups {
                if g.team == my_team || g.team == 2 || my_team == 2 {
                    continue;
                }
                let d = distance_2d(centroid.0, centroid.1, g.center.0, g.center.1)
                    - i32::from(g.radius);
                if !found || d < min_dist {
                    found = true;
                    min_dist = d;
                }
            }
            new_substate = if min_dist >= r_max {
                0
            } else {
                let delta = min_dist.wrapping_sub(r_min);
                if delta < 0 {
                    3
                } else if delta >= 0x2000 {
                    0
                } else if new_substate == 3 {
                    3
                } else {
                    let denom = r_max.wrapping_sub(r_min);
                    let threshold = if denom != 0 {
                        0x4000i32.wrapping_sub((delta << 14).wrapping_div(denom))
                    } else {
                        0x4000
                    };
                    let r = i32::from(rng.draw(SITE_PLMO_GUARD));
                    if threshold > r { 3 } else { 0 }
                }
            };
        } else {
            new_substate = 0;
        }

        if let ActionExtra::PlatoonMove(ref mut s) = self.actions[idx].extra {
            s.substate = new_substate;
        }

        if new_substate == 3 {
            if prev_substate != 3 {
                let aoes = self.param_ids(idx, b"aoes");
                for id in aoes {
                    if let Some(target) = self.find_by_id(id) {
                        self.activate_action(target, tick, rng);
                    }
                }
            }
            let alli = self.param_ids(parent_idx, b"alli");
            for id in alli {
                if let Some(ally_idx) = self.find_by_id(id)
                    && let ActionExtra::Platoon(ref mut ps) = self.actions[ally_idx].extra
                {
                    ps.attack_alert = true;
                }
            }
            let options = if radi_vals.len() == 2 {
                AttackOptions {
                    flags: 0,
                    center: centroid,
                    radius: radi_vals[1],
                }
            } else {
                AttackOptions::UNBOUNDED
            };
            self.pending_attacks.push(PendingAttack {
                subjects: subj_monsters,
                options,
            });
            return 0;
        }
        if new_substate != 0 {
            return 0;
        }

        let mut wayp = Vec::new();
        self.collect_param_values(idx, b"wayp", 0, &mut wayp);
        let has_cong = self.has_param(idx, b"cong");
        if let ActionExtra::PlatoonMove(ref mut s) = self.actions[idx].extra {
            if has_cong && !s.cong_handled {
                s.cong_handled = true;
                if wayp.len() / 2 + 1 < 32 {
                    s.cong_point = Some(centroid);
                }
            }
            if let Some((cx, cy)) = s.cong_point {
                wayp.splice(0..0, [cx, cy]);
            }
        }
        let mut wayr = Vec::new();
        self.collect_param_values(idx, b"wayr", 0, &mut wayr);
        let wp_count = wayp.len() / 2;
        if wp_count == 0 {
            return 0;
        }
        let loop_path = self.param_flag(idx, b"loop");
        let ntrp = self.param_flag(idx, b"ntrp") && wp_count != 1;
        let mut spac_vals = Vec::new();
        self.collect_param_values(idx, b"spac", 0, &mut spac_vals);
        let spac = spac_vals.first().copied().unwrap_or(0x200);

        let (cur_wp, mut interp_index, mut interp_count) = match self.actions[idx].extra {
            ActionExtra::PlatoonMove(ref s) => (s.wp_index, s.interp_index, s.interp_count),
            _ => (None, 0, 0),
        };
        let wp_idx = match cur_wp.filter(|_| prev_substate == 0) {
            None => {
                if ntrp {
                    let mut wp = cur_wp.unwrap_or(1);
                    interp_index = 0;
                    if wp > wp_count {
                        if loop_path {
                            wp = 1;
                        } else {
                            if let ActionExtra::PlatoonMove(ref mut s) = self.actions[idx].extra {
                                s.wp_index = Some(wp);
                                s.interp_index = interp_index;
                                s.interp_count = interp_count;
                            }
                            self.set_action_success(idx, tick, rng);
                            if let ActionExtra::Platoon(ref mut ps) = self.actions[parent_idx].extra
                            {
                                ps.current_state_id = None;
                            }
                            return 0;
                        }
                    }
                    interp_count = ntrp_segment_count(&wayp, wp_count, loop_path, wp, spac);
                    wp
                } else {
                    let mut best_i = 0usize;
                    let mut best_d = i32::MAX;
                    for i in 0..wp_count {
                        let d = distance_2d(centroid.0, centroid.1, wayp[i * 2], wayp[i * 2 + 1]);
                        if i == 0 || d < best_d {
                            best_d = d;
                            best_i = i;
                        }
                    }
                    best_i
                }
            }
            Some(prev) => {
                if !squa_indices.is_empty() {
                    let mut all_squads_succeeded = true;
                    for &sidx in &squa_indices {
                        let mut subj_ids = Vec::new();
                        self.collect_param_values(sidx, b"subj", 0, &mut subj_ids);
                        let has_alive = subj_ids.iter().any(|&marker_id| {
                            monsters
                                .iter()
                                .any(|m| i32::from(m.identifier) == marker_id && m.alive)
                        });
                        if !has_alive {
                            self.set_action_success(sidx, tick, rng);
                        }
                        if (self.actions[sidx].record.flags & FLAG_SUCCEEDED) == 0 {
                            all_squads_succeeded = false;
                        }
                    }
                    if !all_squads_succeeded {
                        return 0;
                    }
                    for &sidx in &squa_indices {
                        self.actions[sidx].record.flags &= !(FLAG_SUCCEEDED | 0x80);
                    }
                } else {
                    let mut subj_ids = Vec::new();
                    self.collect_param_values(parent_idx, b"subj", 0, &mut subj_ids);
                    let mut any_alive = false;
                    let mut any_done = false;
                    for marker_id in subj_ids {
                        if let Some(m) = monsters
                            .iter()
                            .find(|m| i32::from(m.identifier) == marker_id && m.alive)
                        {
                            any_alive = true;
                            if m.map_action_waypoint_reached {
                                any_done = true;
                                break;
                            }
                        }
                    }
                    if any_alive && !any_done {
                        return 0;
                    }
                }
                if ntrp {
                    let mut next = prev;
                    interp_index += 1;
                    if interp_index >= interp_count {
                        interp_index = 0;
                        next += 1;
                        if next <= wp_count {
                            interp_count =
                                ntrp_segment_count(&wayp, wp_count, loop_path, next, spac);
                        }
                    }
                    if next > wp_count {
                        if loop_path {
                            next = 1;
                            interp_count = if spac == 0 { 1 } else { 0x7fff / spac };
                        } else {
                            if let ActionExtra::PlatoonMove(ref mut s) = self.actions[idx].extra {
                                s.wp_index = Some(next);
                                s.interp_index = interp_index;
                                s.interp_count = interp_count;
                            }
                            self.set_action_success(idx, tick, rng);
                            if let ActionExtra::Platoon(ref mut ps) = self.actions[parent_idx].extra
                            {
                                ps.current_state_id = None;
                            }
                            return 0;
                        }
                    }
                    next
                } else {
                    let next = prev + 1;
                    if next >= wp_count {
                        if loop_path {
                            0
                        } else {
                            if let ActionExtra::PlatoonMove(ref mut s) = self.actions[idx].extra {
                                s.wp_index = Some(next);
                                s.interp_index = interp_index;
                                s.interp_count = interp_count;
                            }
                            self.set_action_success(idx, tick, rng);
                            if let ActionExtra::Platoon(ref mut ps) = self.actions[parent_idx].extra
                            {
                                ps.current_state_id = None;
                            }
                            return 0;
                        }
                    } else {
                        next
                    }
                }
            }
        };
        if let ActionExtra::PlatoonMove(ref mut s) = self.actions[idx].extra {
            s.wp_index = Some(wp_idx);
            s.interp_index = interp_index;
            s.interp_count = interp_count;
        }

        let (mut dest_x, mut dest_y, ntrp_facing) = if ntrp {
            let (px, py) = ntrp_segment_point(
                &wayp,
                wp_count,
                loop_path,
                wp_idx,
                interp_index,
                interp_count,
            );
            let facing = if wp_idx == 1 && interp_index == 0 {
                let mut niwi = interp_index + 1;
                let mut nwp = wp_idx;
                if niwi >= interp_count {
                    niwi = 0;
                    nwp += 1;
                    if nwp > wp_count {
                        nwp = if loop_path { 1 } else { wp_count };
                    }
                }
                let (nx, ny) =
                    ntrp_segment_point(&wayp, wp_count, loop_path, nwp, niwi, interp_count);
                arctangent(nx.wrapping_sub(px), ny.wrapping_sub(py))
            } else {
                let mut piwi = interp_index - 1;
                let mut pwp = wp_idx;
                if piwi < 0 {
                    piwi = interp_count - 1;
                    pwp -= 1;
                }
                let (bx, by) =
                    ntrp_segment_point(&wayp, wp_count, loop_path, pwp, piwi, interp_count);
                arctangent(px.wrapping_sub(bx), py.wrapping_sub(by))
            };
            (px, py, Some(facing))
        } else {
            (wayp[wp_idx * 2], wayp[wp_idx * 2 + 1], None)
        };
        if let Some(&rad) = wayr.get(wp_idx)
            && rad != 0
        {
            let angle = rng.draw(SITE_PLMO_ANGLE);
            let dist = (i32::from(rng.draw(SITE_PLMO_DIST)) as u32 as i32) % rad;
            let tidx = (((i32::from(angle) + 0x20) & 0xffff) >> 6) as usize;
            let t = trig_tables();
            dest_x = dest_x.wrapping_add((i32::from(t.cosine[tidx]).wrapping_mul(dist)) >> 14);
            dest_y = dest_y.wrapping_add((i32::from(t.sine[tidx]).wrapping_mul(dist)) >> 14);
        }

        let mut plat_cent_vals = Vec::new();
        self.collect_param_values(parent_idx, b"cent", 0, &mut plat_cent_vals);
        let plat_cent = if plat_cent_vals.len() >= 2 {
            Some((plat_cent_vals[0], plat_cent_vals[1]))
        } else {
            None
        };
        let mut plat_faci_vals = Vec::new();
        self.collect_param_values(parent_idx, b"faci", 0, &mut plat_faci_vals);
        let plat_faci = plat_faci_vals.first().copied().unwrap_or(0) as u16;
        let dest_facing = if let Some(f) = ntrp_facing {
            f
        } else if wp_count >= 2 {
            if wp_idx == 0 {
                arctangent(wayp[2].wrapping_sub(wayp[0]), wayp[3].wrapping_sub(wayp[1]))
            } else {
                arctangent(
                    wayp[wp_idx * 2].wrapping_sub(wayp[(wp_idx - 1) * 2]),
                    wayp[wp_idx * 2 + 1].wrapping_sub(wayp[(wp_idx - 1) * 2 + 1]),
                )
            }
        } else {
            0
        };

        if squa_indices.is_empty() {
            let mut subj_ids = Vec::new();
            self.collect_param_values(parent_idx, b"subj", 0, &mut subj_ids);
            let monster_indices: Vec<usize> = subj_ids
                .iter()
                .filter_map(|&marker_id| {
                    monsters
                        .iter()
                        .position(|m| i32::from(m.identifier) == marker_id && m.alive)
                })
                .collect();
            crate::formations::execute_movement_command(
                data,
                objects,
                monsters,
                &monster_indices,
                &[(dest_x, dest_y)],
                0,
                0,
                dest_facing,
                Some(idx),
            );
        }

        for sidx in squa_indices {
            let mut subj_ids = Vec::new();
            self.collect_param_values(sidx, b"subj", 0, &mut subj_ids);
            let monster_indices: Vec<usize> = subj_ids
                .iter()
                .filter_map(|&marker_id| {
                    monsters
                        .iter()
                        .position(|m| i32::from(m.identifier) == marker_id && m.alive)
                })
                .collect();
            if monster_indices.is_empty() {
                self.set_action_success(sidx, tick, rng);
                continue;
            }
            let mut form_vals = Vec::new();
            self.collect_param_values(sidx, b"form", 0, &mut form_vals);
            let formation = form_vals.first().copied().unwrap_or(0) as i16;
            let mut squa_faci_vals = Vec::new();
            self.collect_param_values(sidx, b"faci", 0, &mut squa_faci_vals);
            let squa_faci = squa_faci_vals.first().copied().unwrap_or(0) as u16;
            let mut squa_cent_vals = Vec::new();
            self.collect_param_values(sidx, b"cent", 0, &mut squa_cent_vals);
            let target = if let (Some(pc), true) = (plat_cent, squa_cent_vals.len() >= 2) {
                let sc = (squa_cent_vals[0], squa_cent_vals[1]);
                let rot = crate::formations::rotate_point_around_origin(
                    sc,
                    pc,
                    plat_faci.wrapping_sub(dest_facing),
                );
                (
                    rot.0.wrapping_sub(pc.0).wrapping_add(dest_x),
                    rot.1.wrapping_sub(pc.1).wrapping_add(dest_y),
                )
            } else {
                (dest_x, dest_y)
            };
            let final_facing = squa_faci.wrapping_add(dest_facing);
            crate::formations::execute_movement_command(
                data,
                objects,
                monsters,
                &monster_indices,
                &[target],
                0x18,
                formation,
                final_facing,
                Some(sidx),
            );
        }
        0
    }
}

pub(super) fn issue_move_to(
    objects: &mut [M3Object],
    monsters: &mut [M3Monster],
    mi: usize,
    dest: (i32, i32),
    goal_facing: Option<u16>,
) {
    let (dest_x, dest_y) = dest;
    let obj_idx = monsters[mi].object_index;
    let ox = objects[obj_idx].x;
    let oy = objects[obj_idx].y;
    if dest_x == ox && dest_y == oy {
        return;
    }
    objects[obj_idx].flags &= !0x0080_0000;
    if let Some(gf) = goal_facing {
        monsters[mi].goal_facing = gf;
    } else {
        monsters[mi].goal_facing = arctangent(dest_x - ox, dest_y - oy);
    }
    monsters[mi].waypoints = vec![[dest_x, dest_y]];
    monsters[mi].waypoint_count = 1;
    monsters[mi].waypoint_index = 0;
    monsters[mi].flags = (monsters[mi].flags & 0x7f27_b17f & 0xffdf_ffe2)
        | MONS_FLAG_RECALC_PATH
        | crate::monsters::MONS_FLAG_MAP_ACTION_MOVE
        | crate::monsters::MONS_FLAG_FACE_GOAL;
    monsters[mi].special_requested = false;
    monsters[mi].flags2 &= !0x0003_0600;
}

pub(super) fn point_in_polygon(pt: (i32, i32), poly: &[(i32, i32)], closed: bool) -> bool {
    let limit = if closed { poly.len() + 1 } else { poly.len() };
    for i in 1..limit {
        let p0 = poly[i - 1];
        let p1 = poly[if i == poly.len() { 0 } else { i }];
        let mut dpx = pt.0.wrapping_sub(p0.0);
        let mut dpy = pt.1.wrapping_sub(p0.1);
        if dpx >= 0x7fff || dpy >= 0x7fff || dpx <= -0x8000 || dpy <= -0x8000 {
            dpx >>= 9;
            dpy >>= 9;
        }
        let mut ex = p1.0.wrapping_sub(p0.0);
        let mut ey = p1.1.wrapping_sub(p0.1);
        if ex >= 0x7fff || ey >= 0x7fff || ex <= -0x8000 || ey <= -0x8000 {
            ex >>= 9;
            ey >>= 9;
        }
        let cross = dpx.wrapping_mul(ey).wrapping_sub(dpy.wrapping_mul(ex));
        if cross < 0 {
            return false;
        }
    }
    true
}
