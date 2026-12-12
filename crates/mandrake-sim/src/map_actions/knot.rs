//! The `knot` map action (World Knot): waves of units teleporting in, or out to the next knot.
//!
//! The knot's models (`mode`) mark the place; their permutation changes (by 4, then back) while a
//! wave teleports. Each wave (`wave`, an action whose `subj` lists the units) waits in the
//! incoming queue. When nobody stands within the knot's radius, the next wave teleports in: its
//! units move so that their centre is the knot's centre and become visible, `strt` is triggered,
//! and after `dura` the wave's `acow` entry is activated. A knot with `next` (or `_out`) sends the
//! units standing on it, and those on the next knot, to the other one.
//!
//! A port of `mandrake-tfl-sim`'s `world_knot_action` (Myth II 1.8.5 keeps the proc registered;
//! Myth: The Fallen Lords Deluxe uses it in Covenant, Force Ten and Trow).

use super::*;

const KNOT_QUEUE: usize = 16;
const KNOT_MODELS: usize = 5;

/// A queued wave: the wave action, the action to activate when it completes, the knot it goes to.
type KnotEntry = [i16; 3];

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct KnotState {
    centre: (i32, i32),
    radius: i32,
    state: i16,
    out: bool,
    time: i32,
    duration: i32,
    models: Vec<i16>,
    permutations: Vec<i16>,
    start: i16,
    incoming: Vec<KnotEntry>,
    free: Vec<KnotEntry>,
    next: i16,
    wave_box_centre: bool,
}

impl KnotState {
    #[cfg(test)]
    pub(super) fn state(&self) -> i16 {
        self.state
    }
}

fn push(queue: &mut Vec<KnotEntry>, e: KnotEntry, site: u32) -> Result<(), Unmodelled> {
    if queue.len() >= KNOT_QUEUE {
        return Err(Unmodelled::new(site, "a world knot's wave queue overflows"));
    }
    queue.push(e);
    Ok(())
}

pub(super) fn centre_of_points(points: &[(i32, i32)], box_centre: bool) -> ((i32, i32), i32) {
    if points.is_empty() {
        return ((-1, -1), 0);
    }
    let (mut x0, mut y0, mut x1, mut y1) = (i32::MAX, i32::MAX, i32::MIN, i32::MIN);
    let (mut sx, mut sy) = (0i32, 0i32);
    for &(x, y) in points {
        x0 = x0.min(x);
        y0 = y0.min(y);
        x1 = x1.max(x);
        y1 = y1.max(y);
        sx = sx.wrapping_add(x);
        sy = sy.wrapping_add(y);
    }
    if box_centre {
        let cx = x1.wrapping_add(x0) / 2;
        let cy = y1.wrapping_add(y0) / 2;
        let (a, b) = (cx.wrapping_sub(x0), cy.wrapping_sub(y0));
        return ((cx, cy), a.max(b));
    }
    let n = points.len() as i32;
    let (cx, cy) = (sx / n, sy / n);
    let r = x1
        .wrapping_sub(cx)
        .max(cx.wrapping_sub(x0))
        .max(cy.wrapping_sub(y0))
        .max(y1.wrapping_sub(cy));
    ((cx, cy), r)
}

/// The identifiers of the visible monsters standing within `r` of `c` (at most 32).
fn monsters_in_radius(world: &EngineWorld, c: (i32, i32), r: i32) -> Vec<i16> {
    let r2 = r.wrapping_mul(r);
    let mut out = Vec::new();
    for m in &world.monsters {
        if m.identifier == 0 || m.object.no_shape {
            continue;
        }
        let dx = m.position.0.wrapping_sub(c.0).wrapping_abs();
        let dy = m.position.1.wrapping_sub(c.1).wrapping_abs();
        if dx >= r || dy >= r || dy.wrapping_mul(dy).wrapping_add(dx.wrapping_mul(dx)) >= r2 {
            continue;
        }
        if out.len() < 0x20 {
            out.push(m.identifier);
        }
    }
    out
}

/// A unit's monster, when its marker has made one.
fn unit_monster(world: &EngineWorld, id: i16) -> Option<usize> {
    world
        .unit_markers
        .iter()
        .any(|u| u.identifier == id && u.created)
        .then(|| world.monster_index_by_identifier(id as u16))
        .flatten()
}

fn unit_position(world: &EngineWorld, id: i16) -> Option<(i32, i32)> {
    let marker = world.marker_creation.as_ref()?.unit_marker(id)?;
    Some(match unit_monster(world, id) {
        Some(m) => world.monsters[m].position,
        None => (marker.x, marker.y),
    })
}

impl MapActions {
    pub(super) fn world_knot(
        &mut self,
        i: usize,
        ctx: &mut MapActionContext,
    ) -> Result<u32, Unmodelled> {
        let mut s = match self.knot_glo.remove(&i) {
            Some(s) => s,
            None => match self.knot_initial(i, ctx.world)? {
                Some(s) => s,
                None => return Ok(4),
            },
        };
        let r = self.run_knot(&mut s, ctx);
        self.knot_glo.insert(i, s);
        r
    }

    fn run_knot(
        &mut self,
        s: &mut KnotState,
        ctx: &mut MapActionContext,
    ) -> Result<u32, Unmodelled> {
        let elapsed = ctx.time.wrapping_sub(s.time);
        match s.state {
            0 => {
                if s.out {
                    if s.next != -1
                        && let Some(mut n) = self.knot_glo.remove(&(s.next as usize))
                    {
                        let r = self.intra_knot(s, &mut n, ctx);
                        self.knot_glo.insert(s.next as usize, n);
                        r?;
                    }
                } else if !s.incoming.is_empty() {
                    if monsters_in_radius(ctx.world, s.centre, s.radius).is_empty() {
                        self.set_knot_state(s, 1, ctx)?;
                        if s.start != -1 {
                            self.trigger(s.start as usize, ctx)?;
                        }
                    }
                } else if s.next == -1 {
                    return Ok(6);
                }
            }
            1 if elapsed > s.duration => {
                let e = s.incoming.remove(0);
                if e[1] != -1 {
                    self.activate(Some(e[1] as usize), ctx)?;
                }
                push(&mut s.free, e, draw_site::KNOT_FREE_OVERFLOW)?;
                self.set_knot_state(s, 0, ctx)?;
                if s.next != -1 {
                    s.out = true;
                }
            }
            2 if elapsed > s.duration => {
                let e = s.incoming.remove(0);
                if e[1] != -1 {
                    self.activate(Some(e[1] as usize), ctx)?;
                }
                match (e[2] != -1)
                    .then(|| self.knot_glo.get_mut(&(e[2] as usize)))
                    .flatten()
                {
                    Some(to) => push(&mut to.incoming, e, draw_site::KNOT_INCOMING_OVERFLOW)?,
                    None => push(&mut s.free, e, draw_site::KNOT_FREE_OVERFLOW)?,
                }
                self.set_knot_state(s, 0, ctx)?;
                s.out = false;
            }
            _ => {}
        }
        Ok(0)
    }

    fn knot_initial(&self, i: usize, world: &EngineWorld) -> Result<Option<KnotState>, Unmodelled> {
        // `dist` is in TFL Deluxe's knots but not in the 1.8.5 World Knot template: not read.
        let short = |name: &[u8; 4], k: usize| {
            self.find(i, 0, name, Some(TYPE_ACTIONS))
                .and_then(|p| p.values.get(k))
                .map(|&v| v as i16)
        };
        let index = |id: i16| self.index_of(i32::from(id)).map_or(-1, |j| j as i16);
        let mut ids = self.combined(i, b"mode", TYPE_MODEL, KNOT_MODELS);
        ids.truncate(KNOT_MODELS);
        let mut s = KnotState {
            centre: (0, 0),
            radius: 0,
            state: 0,
            out: false,
            time: 0,
            duration: 0,
            models: Vec::new(),
            permutations: Vec::new(),
            start: -1,
            incoming: Vec::new(),
            free: Vec::new(),
            next: -1,
            wave_box_centre: self.flag(i, b"wace"),
        };
        let mut points = Vec::new();
        for &id in &ids {
            let id = id as i16;
            let m = world.model_identifier_to_model_index(id);
            // TFL Deluxe's Covenant and Force Ten knots list four `mode`s of which only two are
            // models (the others are a local group's markers). TFL's knot refuses a missing model;
            // here it is left out, so those knots work with the models they have.
            let Some(model) = usize::try_from(m).ok().and_then(|m| world.models.get(m)) else {
                continue;
            };
            let p = model.placement.position;
            let o = model.shape.origin;
            points.push((
                p[0].wrapping_add(i32::from(o.0)),
                p[1].wrapping_add(i32::from(o.1)),
            ));
            s.models.push(id);
            s.permutations.push(model.permutation);
        }
        let mut ok = !s.models.is_empty();
        let (centre, radius) = centre_of_points(&points, self.flag(i, b"knce"));
        s.centre = centre;
        s.radius = radius;
        if let Some(&r) = self
            .find(i, 0, b"radi", Some(TYPE_DISTANCE))
            .and_then(|p| p.values.first())
        {
            s.radius = r;
        }
        if let Some(c) = self.find(i, 0, b"cent", Some(TYPE_POINT))
            && let [x, y, ..] = c.values[..]
        {
            s.centre = (x, y);
        }
        s.out = self.flag(i, b"_out");
        if let Some(n) = short(b"next", 0) {
            s.next = index(n);
        }
        match self.find(i, 0, b"wave", Some(TYPE_ACTIONS)) {
            Some(p) => {
                for k in 0..p.values.len() {
                    let Some(w) = short(b"wave", k) else {
                        continue;
                    };
                    let wave = index(w);
                    if wave == -1 {
                        continue;
                    }
                    let acow = short(b"acow", k).map_or(-1, index);
                    if s.next == -1 {
                        push(
                            &mut s.incoming,
                            [wave, acow, 0],
                            draw_site::KNOT_INCOMING_OVERFLOW,
                        )?;
                    } else {
                        push(&mut s.free, [wave, acow, 0], draw_site::KNOT_FREE_OVERFLOW)?;
                    }
                }
            }
            None if !s.out => ok = false,
            None => {}
        }
        match self
            .find(i, 0, b"dura", Some(TYPE_FIXED))
            .and_then(|p| p.values.first())
        {
            Some(&d) => {
                let v = d.wrapping_mul(0x1e);
                s.duration = v.wrapping_add((v >> 31) & 0xffff) >> 16;
            }
            None => ok = false,
        }
        if let Some(st) = short(b"strt", 0) {
            s.start = index(st);
        }
        if s.next != -1 {
            s.out = true;
        }
        Ok(ok.then_some(s))
    }

    fn intra_knot(
        &mut self,
        s: &mut KnotState,
        n: &mut KnotState,
        ctx: &mut MapActionContext,
    ) -> Result<(), Unmodelled> {
        if s.state != 0 || n.state != 0 || s.free.is_empty() || n.free.is_empty() {
            return Ok(());
        }
        let ins = monsters_in_radius(ctx.world, s.centre, s.radius);
        let inn = monsters_in_radius(ctx.world, n.centre, n.radius);
        if ins.is_empty() && inn.is_empty() {
            return Ok(());
        }
        for (k, ids) in [(&mut *s, ins), (&mut *n, inn)] {
            let mut e = k.free.remove(0);
            let values = ids.iter().map(|&v| i32::from(v)).collect();
            self.set_param(e[0] as usize, b"subj", TYPE_MONSTERS, values);
            e[2] = k.next;
            push(&mut k.incoming, e, draw_site::KNOT_INCOMING_OVERFLOW)?;
        }
        self.set_knot_state(s, 2, ctx)?;
        self.set_knot_state(n, 2, ctx)
    }

    fn set_knot_state(
        &mut self,
        s: &mut KnotState,
        state: i16,
        ctx: &mut MapActionContext,
    ) -> Result<(), Unmodelled> {
        let mut models: Option<(i16, i16)> = None;
        let wave_units = |me: &Self, s: &KnotState| match s.incoming.first() {
            Some(e) if e[0] != -1 => me.combined(e[0] as usize, b"subj", TYPE_MONSTERS, 300),
            _ => Vec::new(),
        };
        match state {
            0 => models = Some((0, 1)),
            1 => {
                let ids = wave_units(self, s);
                if !ids.is_empty() {
                    let points: Vec<(i32, i32)> = ids
                        .iter()
                        .filter_map(|&id| unit_position(ctx.world, id as i16))
                        .collect();
                    let (c, _) = centre_of_points(&points, s.wave_box_centre);
                    let d = (c.0.wrapping_sub(s.centre.0), c.1.wrapping_sub(s.centre.1));
                    for &id in &ids {
                        let id = id as i16;
                        let Some(marker) = ctx
                            .world
                            .marker_creation
                            .as_ref()
                            .and_then(|c| c.unit_marker(id))
                            .cloned()
                        else {
                            continue;
                        };
                        match unit_monster(ctx.world, id) {
                            Some(m) => ctx.world.offset_monster_location(
                                m,
                                (d.0.wrapping_neg(), d.1.wrapping_neg()),
                            ),
                            None => ctx.world.move_unit_marker(
                                id,
                                (marker.x.wrapping_sub(d.0), marker.y.wrapping_sub(d.1)),
                                marker.z,
                                marker.yaw as u16,
                            ),
                        }
                        ctx.world.make_monster_visible(id, 1, ctx.rng, ctx.time)?;
                        models = Some((4, s.duration as i16));
                    }
                }
            }
            2 => {
                let ids = wave_units(self, s);
                if !ids.is_empty() {
                    for &id in &ids {
                        ctx.world
                            .make_monster_invisible_with_mode(id as i16, 1, ctx.rng, ctx.time)?;
                    }
                    models = Some((4, s.duration as i16));
                }
            }
            _ => {}
        }
        if let Some((add, duration)) = models {
            for (k, &id) in s.models.iter().enumerate() {
                let d = crate::model_effects::ModelEffectDescriptor {
                    duration,
                    new_permutation: i32::from(s.permutations[k]) + i32::from(add),
                    permutation: 0,
                    material: 0,
                    ..Default::default()
                };
                let m = ctx.world.model_identifier_to_model_index(id);
                crate::model_effects::new_model_effect(ctx.world, m, -1, &d, ctx.rng)?;
            }
        }
        s.state = state;
        s.time = ctx.time;
        Ok(())
    }
}
