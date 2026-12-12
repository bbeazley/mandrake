//! The `invi` map action: units that stalk a magically invisible target.
//!
//! The subjects (`subj`) wander between the waypoints (`wayp`) while the target (`invi`) is
//! invisible. When the target moves near one of them (nearer still in water), the unit turns
//! toward it, and may then strike at where it is, attack it, or go back to wandering; chances grow
//! each time it notices the target and fall while it wanders. A subject that dies activates the
//! `casu` list; once the target is visible again the `visi` list is activated and the action ends.
//!
//! A port of `mandrake-tfl-sim`'s `invisible_action` (Myth II 1.8.5 keeps the proc registered;
//! Myth: The Fallen Lords Deluxe uses it in Myrgard).

use super::*;
use crate::engine_move::{arctangent, distance2d, trig_tables};

const INVISIBLE_SUBJECTS: usize = 0x20;
const INVISIBLE_WAYPOINTS: usize = 0x10;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct InvisibleEntry {
    monster: i16,
    identifier: i16,
    state: i16,
    timer: i8,
    repeats: i8,
    chance: i16,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct InvisibleState {
    monster: i16,
    identifier: i16,
    last: (i32, i32),
    moved: bool,
    media_radius: i32,
    radius: i32,
    chance_up: i16,
    chance_down: i16,
    spread: i32,
    entries: Vec<InvisibleEntry>,
    waypoints: Vec<(i32, i32)>,
    waypoint_spread: i32,
}

fn monster_datum(world: &EngineWorld, slot: i16, identifier: i16) -> Option<usize> {
    let s = usize::try_from(slot).ok()?;
    world
        .monsters
        .get(s)
        .is_some_and(|m| m.identifier != 0 && m.identifier == identifier)
        .then_some(s)
}

fn distance(a: (i32, i32), b: (i32, i32)) -> i32 {
    distance2d(a.0.wrapping_sub(b.0), a.1.wrapping_sub(b.1))
}

fn facing_toward(from: (i32, i32), to: (i32, i32)) -> u16 {
    arctangent(to.0.wrapping_sub(from.0), to.1.wrapping_sub(from.1))
}

impl MapActions {
    #[cfg(test)]
    pub(super) fn invisible_initial_for_test(
        &self,
        world: &mut EngineWorld,
        rng: &mut mandrake_math::BungieRng,
    ) -> InvisibleState {
        let mut sites = crate::engine_rng::SiteCounts::default();
        let mut ctx = MapActionContext {
            world,
            rng: &mut EngineRng {
                rng,
                sites: &mut sites,
            },
            time: 0,
        };
        self.invisible_initial(0, &mut ctx).unwrap().unwrap()
    }

    pub(super) fn invisible_action(
        &mut self,
        i: usize,
        ctx: &mut MapActionContext,
    ) -> Result<u32, Unmodelled> {
        let mut s = match self.invisible_glo.remove(&i) {
            Some(s) => s,
            None => match self.invisible_initial(i, ctx)? {
                Some(s) => s,
                None => return Ok(0),
            },
        };
        let r = self.run_invisible(i, &mut s, ctx);
        self.invisible_glo.insert(i, s);
        r
    }

    fn run_invisible(
        &mut self,
        i: usize,
        s: &mut InvisibleState,
        ctx: &mut MapActionContext,
    ) -> Result<u32, Unmodelled> {
        let target = monster_datum(ctx.world, s.monster, s.identifier);
        self.invisible_variables(i, s, ctx)?;
        if s.entries.is_empty() {
            return Ok(4);
        }
        let Some(t) = target else {
            return Ok(4);
        };
        if ctx.world.monsters[t].flags_8 & 4 == 0 {
            self.activate_listed(i, b"visi", 30, ctx)?;
            return Ok(4);
        }
        self.invisible_states(i, s, ctx)?;
        Ok(0)
    }

    fn invisible_initial(
        &self,
        i: usize,
        ctx: &mut MapActionContext,
    ) -> Result<Option<InvisibleState>, Unmodelled> {
        let slots = |name: &[u8; 4], max: usize| -> Vec<usize> {
            self.combined(i, name, TYPE_MONSTERS, max)
                .into_iter()
                .filter_map(|id| ctx.world.monster_index_by_identifier(id as u16))
                .collect()
        };
        let target = slots(b"invi", 1);
        if target.len() != 1 {
            return Ok(None);
        }
        let subjects = slots(b"subj", INVISIBLE_SUBJECTS);
        let mut s = InvisibleState {
            monster: target[0] as i16,
            identifier: ctx.world.monsters[target[0]].identifier,
            last: (0, 0),
            moved: false,
            media_radius: 0x2000,
            radius: 0x1000,
            chance_up: 0x15,
            chance_down: 0xa,
            spread: 0xc00,
            entries: Vec::new(),
            waypoints: Vec::new(),
            waypoint_spread: 0,
        };
        for &m in subjects.iter().take(INVISIBLE_SUBJECTS) {
            let r = ctx.rng.draw(draw_site::INVISIBLE_GLOBALS);
            s.entries.push(InvisibleEntry {
                monster: m as i16,
                identifier: ctx.world.monsters[m].identifier,
                state: 0,
                timer: (r % 12) as i8,
                repeats: 0,
                chance: 0,
            });
        }
        if let Some(p) = self.find(i, 2, b"wayp", Some(TYPE_POINT)) {
            if p.count > INVISIBLE_WAYPOINTS as i16 {
                return Ok(None);
            }
            s.waypoints = p
                .values
                .as_chunks::<2>()
                .0
                .iter()
                .map(|&[x, y]| (x, y))
                .collect();
            s.waypoint_spread = 0xc00;
        }
        Ok(Some(s))
    }

    fn invisible_variables(
        &mut self,
        i: usize,
        s: &mut InvisibleState,
        ctx: &mut MapActionContext,
    ) -> Result<(), Unmodelled> {
        let Some(t) = monster_datum(ctx.world, s.monster, s.identifier) else {
            return Ok(());
        };
        let target = &ctx.world.monsters[t];
        let at = target.position;
        let media = target.object.flags & 0xe0 != 0;
        s.moved = at.0 as i16 != s.last.0 as i16 || at.1 as i16 != s.last.1 as i16;
        let mut k = 0;
        while k < s.entries.len() {
            let e = s.entries[k];
            let Some(m) = monster_datum(ctx.world, e.monster, e.identifier) else {
                s.entries.remove(k);
                self.activate_listed(i, b"casu", 30, ctx)?;
                continue;
            };
            if s.moved {
                let mon = &ctx.world.monsters[m];
                let p = mon.position;
                let radius = if media { s.media_radius } else { s.radius };
                if distance(at, p) < radius && (0..=1).contains(&e.state) {
                    let t = trig_tables();
                    let ix = ((i32::from(mon.facing) + 0x20) >> 6) as usize & 0x3ff;
                    let front = at
                        .1
                        .wrapping_sub(p.1)
                        .wrapping_mul(i32::from(t.sine[ix]))
                        .wrapping_add(i32::from(t.cosine[ix]).wrapping_mul(at.0.wrapping_sub(p.0)));
                    if front > 0
                        || i32::from(ctx.rng.draw(draw_site::INVISIBLE_VARIABLES_CHANCE) & 0xff)
                            < i32::from(e.chance)
                    {
                        let state = if media { 2 } else { 5 };
                        self.set_invisible_unit_state(i, s, state, k, Some(at), ctx)?;
                    }
                }
            }
            k += 1;
        }
        s.last = at;
        Ok(())
    }

    fn invisible_states(
        &mut self,
        i: usize,
        s: &mut InvisibleState,
        ctx: &mut MapActionContext,
    ) -> Result<(), Unmodelled> {
        let Some(t) = monster_datum(ctx.world, s.monster, s.identifier) else {
            return Ok(());
        };
        let at = ctx.world.monsters[t].position;
        for k in 0..s.entries.len() {
            let timer = s.entries[k].timer.wrapping_sub(1);
            s.entries[k].timer = timer;
            match s.entries[k].state {
                0 | 1 if timer < 0 => {
                    self.set_invisible_unit_state(i, s, 0, k, None, ctx)?;
                    let e = &mut s.entries[k];
                    e.chance = e.chance.wrapping_sub(s.chance_down).max(0);
                }
                2 => {
                    if timer < 2 && s.moved {
                        self.set_invisible_unit_state(i, s, 3, k, None, ctx)?;
                    } else if timer < 0 {
                        let r = (ctx.rng.draw(draw_site::INVISIBLE_STATE_CHANCE) & 0xff) as i16;
                        let e = &mut s.entries[k];
                        e.chance = e.chance.wrapping_add(s.chance_up);
                        let state = if r < e.chance { 3 } else { 1 };
                        self.set_invisible_unit_state(i, s, state, k, None, ctx)?;
                    }
                }
                3 if timer < 0 => self.set_invisible_unit_state(i, s, 6, k, None, ctx)?,
                4 if timer < 0 => self.set_invisible_unit_state(i, s, 7, k, Some(at), ctx)?,
                5 if timer < 0 => {
                    let r = (ctx.rng.draw(draw_site::INVISIBLE_STATE_NEXT) & 0xff) as i16;
                    let e = &mut s.entries[k];
                    e.chance = e.chance.wrapping_add(s.chance_up);
                    let c = e.chance;
                    if r < c {
                        if i32::from(r) < i32::from(c) / 2 {
                            self.set_invisible_unit_state(i, s, 4, k, None, ctx)?;
                        } else {
                            self.set_invisible_unit_state(i, s, 1, k, Some(at), ctx)?;
                        }
                    } else {
                        self.set_invisible_unit_state(i, s, 1, k, None, ctx)?;
                    }
                }
                7 => {
                    if s.moved {
                        s.entries[k].repeats = s.entries[k].repeats.wrapping_add(1);
                    }
                    if timer < 0 {
                        s.entries[k].repeats = s.entries[k].repeats.wrapping_sub(1);
                        if s.entries[k].repeats >= 0 {
                            self.set_invisible_unit_state(i, s, 7, k, Some(at), ctx)?;
                        } else {
                            self.set_invisible_unit_state(i, s, 0, k, None, ctx)?;
                            s.entries[k].repeats = 0;
                        }
                    }
                }
                _ => {}
            }
        }
        Ok(())
    }

    fn set_invisible_unit_state(
        &mut self,
        i: usize,
        s: &mut InvisibleState,
        state: i16,
        k: usize,
        at: Option<(i32, i32)>,
        ctx: &mut MapActionContext,
    ) -> Result<(), Unmodelled> {
        s.entries[k].state = state;
        let m = s.entries[k].monster as usize;
        let id = self.id_of(i);
        let pos = ctx.world.monsters[m].position;
        match state {
            0 | 1 => {
                let (header, point) = match at {
                    Some(p) => (
                        MovementHeader {
                            flags: 0x10,
                            formation: 0,
                            facing: facing_toward(pos, p),
                        },
                        p,
                    ),
                    None => {
                        let n = s.waypoints.len() as i32;
                        if n == 0 {
                            return Err(Unmodelled::new(
                                draw_site::INVISIBLE_WALK_NO_WAYPOINTS,
                                "invi: a walk without waypoints (a division by 0)",
                            ));
                        }
                        let w = (i32::from(ctx.rng.draw(draw_site::INVISIBLE_WALK_WAYPOINT)) % n)
                            as usize;
                        let (mut x, mut y) = s.waypoints[w];
                        let sp = s.waypoint_spread;
                        x = x.wrapping_add(
                            i32::from(ctx.rng.draw(draw_site::INVISIBLE_WALK_OFFSET_X)) % (2 * sp)
                                - sp,
                        );
                        y = y.wrapping_add(
                            i32::from(ctx.rng.draw(draw_site::INVISIBLE_WALK_OFFSET_Y)) % (2 * sp)
                                - sp,
                        );
                        (MovementHeader::default(), (x, y))
                    }
                };
                ctx.world.movement_command(&[m], &[point], header, id)?;
                let speed = i32::from(
                    ctx.world.monster_definitions[ctx.world.monsters[m].definition].speed,
                ) << 5;
                if speed == 0 {
                    return Err(Unmodelled::new(
                        draw_site::INVISIBLE_NO_SPEED,
                        "invi: a subject with no speed",
                    ));
                }
                s.entries[k].timer = ((distance(point, pos) / speed) as i8).wrapping_add(2);
            }
            2 | 5 => {
                let p = at.ok_or_else(|| {
                    Unmodelled::new(
                        draw_site::INVISIBLE_TURN_TOWARD_NOTHING,
                        "invi: a turn toward nothing",
                    )
                })?;
                let header = MovementHeader {
                    flags: 0x10,
                    formation: 0,
                    facing: facing_toward(pos, p),
                };
                ctx.world.movement_command(&[m], &[pos], header, id)?;
                let r = ctx.rng.draw(draw_site::INVISIBLE_MOVE);
                s.entries[k].timer = ((r & 3) + 2) as i8;
            }
            3 | 4 => {
                ctx.world
                    .general_command(&[m], 3, id as i16, ctx.rng, ctx.time)?;
                s.entries[k].timer = 1;
            }
            6 => {
                if let Some(t) = monster_datum(ctx.world, s.monster, s.identifier) {
                    crate::map_attacks::handle_target_command(ctx.world, id, 0, &[m], &[t])?;
                }
            }
            7 => {
                let p = at.ok_or_else(|| {
                    Unmodelled::new(
                        draw_site::INVISIBLE_ATTACK_NEAR_NOTHING,
                        "invi: an attack near nothing",
                    )
                })?;
                let sp = s.spread;
                let x = (i32::from(ctx.rng.draw(draw_site::INVISIBLE_ATTACK_X)) % sp - sp / 2)
                    .wrapping_add(p.0);
                let y = (i32::from(ctx.rng.draw(draw_site::INVISIBLE_ATTACK_Y)) % sp - sp / 2)
                    .wrapping_add(p.1);
                let (_, z) = ctx.world.local_attack_location(x, y, false);
                ctx.world
                    .handle_attack_location_command(id, &[m], 0, (x, y, z))?;
                let e = &mut s.entries[k];
                e.timer = 4;
                if e.repeats == 0 {
                    e.repeats = (ctx.rng.draw(draw_site::INVISIBLE_REPEATS) % 6) as i8;
                }
            }
            _ => {}
        }
        Ok(())
    }
}
