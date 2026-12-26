use mandrake_common::LocalRandom;
use mandrake_math::engine::{arctangent, trig_tables};
use mandrake_sim::projectiles::isqrt;

use super::definition::{
    ConvergePhysics, DriftPhysics, LocalDefinition, OrbitPhysics, PullPhysics, WavePhysics,
};
use super::system::{Group, Projectile};

pub(super) fn short_speed(root: i32) -> i32 {
    i32::from(root as i16)
}

pub(super) fn range16(random: &mut LocalRandom, (base, delta): (i16, i16)) -> i16 {
    if delta > 0 {
        base.wrapping_add(((i32::from(delta) * i32::from(random.next_u16())) >> 16) as i16)
    } else {
        base
    }
}

pub(super) fn range_u16(random: &mut LocalRandom, base: u16, delta: u16) -> u16 {
    if delta != 0 {
        base.wrapping_add(((u32::from(delta) * u32::from(random.next_u16())) >> 16) as u16)
    } else {
        base
    }
}

pub(super) fn range32(random: &mut LocalRandom, (base, delta): (i32, i32)) -> i32 {
    if delta > 0 {
        base.wrapping_add((i32::from(random.next_u16()).wrapping_mul(delta)) >> 16)
    } else {
        base
    }
}

pub(super) fn trig_index(angle: u16) -> usize {
    (((i32::from(angle) + 0x20) >> 6) & 0x3ff) as usize
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Motion {
    pub(super) relative: [i32; 3],
    pub(super) velocity: [i32; 3],
    pub(super) period: i32,
    pub(super) clock: i32,
    pub(super) facing: u16,
}

impl Motion {
    pub(super) fn at_rest(relative: [i32; 3], facing: u16) -> Self {
        Self {
            relative,
            facing,
            ..Self::default()
        }
    }
}

pub(super) fn packed(angle: u16, spin: u16) -> i32 {
    ((u32::from(spin) << 16) | u32::from(angle)) as i32
}

fn unpacked(word: i32) -> (u16, u16) {
    (word as u16, (word as u32 >> 16) as u16)
}

fn period_and_phase(rate: i32, turn: u16) -> (i32, i32) {
    if rate == 0 {
        (0x10000, 0)
    } else {
        (0x10000 / rate, i32::from(turn) / rate)
    }
}

fn advance_clock(clock: i32, ticks: i32, period: i32) -> i32 {
    if period == 0 {
        clock + ticks
    } else {
        (clock + ticks) % period
    }
}

pub(super) fn ring_point(angle: u16, radius: i32) -> [i32; 2] {
    let trig = trig_tables();
    let i = trig_index(angle);
    [
        i32::from(trig.cosine[i]).wrapping_mul(radius) >> 14,
        i32::from(trig.sine[i]).wrapping_mul(radius) >> 14,
    ]
}

pub(super) fn start_orbit(
    r: &mut LocalRandom,
    outward: (i32, i32),
    p: &OrbitPhysics,
    even: Option<u16>,
) -> Motion {
    let trig = trig_tables();
    let radius = range32(r, outward);
    let phase = r.next_u16();
    let angle = even.unwrap_or_else(|| r.next_u16());
    let spin = range_u16(r, p.spin, p.spin_range);
    let (period, clock) = period_and_phase(p.bob_rate, phase);
    let bob_height = i32::from(p.bob_height);
    let twice = bob_height.wrapping_mul(2);
    let height = if twice > 0 {
        (twice.wrapping_mul(i32::from(r.next_u16())) >> 16).wrapping_sub(bob_height)
    } else {
        bob_height.wrapping_neg()
    };
    let [rx, ry] = ring_point(angle, radius);
    Motion {
        relative: [
            rx,
            ry,
            height.wrapping_mul(i32::from(trig.cosine[trig_index(phase)])) >> 14,
        ],
        velocity: [packed(angle, spin), radius, height],
        period,
        clock,
        facing: angle.wrapping_add(if spin != 0 { 0xc000 } else { 0x4000 }),
    }
}

pub(super) fn start_drift(r: &mut LocalRandom, g: &Group, p: &DriftPhysics) -> Motion {
    let d = &g.definition;
    let trig = trig_tables();
    let speed = range32(r, d.outward);
    let angle = r.next_u16();
    let axis = |r: &mut LocalRandom, i: usize| {
        let (base, delta) = (p.velocity[i] >> 8, p.velocity_range[i] >> 8);
        range32(r, (base, delta)) << 8
    };
    let mut vx = axis(r, 0);
    let mut vy = axis(r, 1);
    let vz = axis(r, 2);
    if p.flags & 2 != 0 {
        let (x, y) = (i32::from((vx >> 8) as i16), i32::from((vy >> 8) as i16));
        let m = short_speed(isqrt((x * x + y * y) as u32));
        let i = trig_index(arctangent(x, y).wrapping_add(g.facing));
        vx = (i32::from(trig.cosine[i]).wrapping_mul(m) >> 14) << 8;
        vy = (i32::from(trig.sine[i]).wrapping_mul(m) >> 14) << 8;
    }
    let facing = arctangent(vx >> 16, vy >> 16);
    let (mut x, mut y, z) = match g.target.filter(|_| p.flags & 1 != 0) {
        None => {
            let [rx, ry] = ring_point(angle, speed);
            (rx, ry, 0)
        }
        Some(t) => {
            let bottom = i32::from(t.bottom) - g.center[2] + t.point[2];
            let [rx, ry] = ring_point(angle, i32::from(t.radius));
            (
                rx + (t.point[0] - g.center[0]),
                ry + (t.point[1] - g.center[1]),
                range32(r, (bottom, i32::from(t.top) - i32::from(t.bottom))),
            )
        }
    };
    if p.flags & 2 != 0 {
        let m = if (x.wrapping_add(0x7fff) as u32) < 0xfffe
            && (y.wrapping_add(0x7fff) as u32) < 0xfffe
        {
            isqrt((x * x + y * y) as u32)
        } else {
            0x7fff
        };
        let [rx, ry] = ring_point(arctangent(x, y).wrapping_add(g.facing), m);
        x = rx;
        y = ry;
    }
    Motion {
        relative: [x, y, z],
        velocity: [vx, vy, vz],
        facing,
        ..Motion::default()
    }
}

pub(super) fn start_wave(r: &mut LocalRandom, outward: (i32, i32), p: &WavePhysics) -> Motion {
    let trig = trig_tables();
    let speed = range32(r, outward);
    let phase = if p.random_phase { r.next_u16() } else { 0 };
    let a = r.next_u16();
    let spin = range_u16(r, p.spin, p.spin_range);
    let b = r.next_u16();
    let (period, clock) = period_and_phase(p.rate, phase);
    let breath = i32::from(trig.cosine[if p.random_phase { trig_index(phase) } else { 0 }]);
    let (ia, ib) = (trig_index(a), trig_index(b));
    let flat = |t: i16| {
        let along = (i32::from(t) * speed) >> 14;
        (((along * i32::from(trig.cosine[ib])) >> 14) * breath) >> 14
    };
    let up = (((i32::from(trig.sine[ib]) * speed) >> 14) * breath) >> 14;
    Motion {
        relative: [flat(trig.cosine[ia]), flat(trig.sine[ia]), up],
        velocity: [packed(a, spin), packed(b, 0), speed],
        period,
        clock,
        facing: 0,
    }
}

pub(super) fn start_converge(
    r: &mut LocalRandom,
    d: &LocalDefinition,
    p: &ConvergePhysics,
    tfl: bool,
) -> Motion {
    let trig = trig_tables();
    let radius = range32(r, d.outward);
    let angle = r.next_u16();
    let spin = range_u16(r, p.spin, p.spin_range);
    let elevation = range_u16(r, p.elevation, p.elevation_range);
    let time = if !tfl {
        range32(r, d.lifetime)
    } else if d.lifetime.1 == 0 {
        d.lifetime.0
    } else {
        d.lifetime
            .0
            .wrapping_add(((u32::from(r.next_u16()) * d.lifetime.1 as u32) >> 16) as i32)
    };
    let (ia, ie) = (trig_index(angle), trig_index(elevation));
    let flat = |t: i16| {
        (((i32::from(t).wrapping_mul(radius)) >> 14).wrapping_mul(i32::from(trig.cosine[ie]))) >> 14
    };
    Motion {
        relative: [
            flat(trig.cosine[ia]),
            flat(trig.sine[ia]),
            i32::from(trig.sine[ie]).wrapping_mul(radius) >> 14,
        ],
        velocity: [packed(angle, spin), packed(elevation, 0), radius],
        period: time,
        clock: 0,
        facing: 0,
    }
}

pub(super) fn move_converge(p: &mut Projectile, ph: &ConvergePhysics, ticks: i32) {
    let trig = trig_tables();
    let total = p.period;
    p.clock = p.clock.wrapping_add(ticks).clamp(0, total.max(0));
    let radius = p.velocity[2];
    let r = match (total, ph.diverge) {
        (0, _) => 0,
        (t, false) => (t - p.clock).wrapping_mul(radius) / t,
        (t, true) => radius.wrapping_mul(p.clock) / t,
    };
    let (e, tilt) = unpacked(p.velocity[1]);
    let e = e.wrapping_add(tilt.wrapping_mul(ticks as u16));
    p.velocity[1] = packed(e, tilt);
    let (a, spin) = unpacked(p.velocity[0]);
    let a = a.wrapping_add(spin.wrapping_mul(ticks as u16));
    p.velocity[0] = packed(a, spin);
    let (ia, ie) = (trig_index(a), trig_index(e));
    let flat = i32::from(trig.cosine[ie]).wrapping_mul(r) >> 14;
    p.relative[0] = i32::from(trig.cosine[ia]).wrapping_mul(flat) >> 14;
    p.relative[1] = i32::from(trig.sine[ia]).wrapping_mul(flat) >> 14;
    p.relative[2] = i32::from(trig.sine[ie]).wrapping_mul(r) >> 14;
    p.facing = arctangent(p.relative[0], p.relative[1]);
}

pub(super) fn move_orbit(p: &mut Projectile, ph: &OrbitPhysics, ticks: i32, tfl: bool) {
    let trig = trig_tables();
    p.clock = advance_clock(p.clock, ticks, p.period);
    let (angle, spin) = unpacked(p.velocity[0]);
    let spin = spin.wrapping_add(ph.spin_acceleration.wrapping_mul(ticks as u16));
    let angle = angle.wrapping_add(spin.wrapping_mul(ticks as u16));
    p.velocity[0] = packed(angle, spin);
    p.facing = if tfl {
        let quarter: u16 = if spin == 0 { 0xc000 } else { 0x4000 };
        angle
            .wrapping_add(arctangent(0, ph.radial_speed >> 16))
            .wrapping_add(quarter)
    } else {
        angle.wrapping_add(0x8000)
    };
    p.velocity[1] = (ph.radial_speed.wrapping_mul(ticks) >> 16).wrapping_add(p.velocity[1]);
    let i = trig_index(angle);
    p.relative[0] = i32::from(trig.cosine[i]).wrapping_mul(p.velocity[1]) >> 14;
    p.relative[1] = i32::from(trig.sine[i]).wrapping_mul(p.velocity[1]) >> 14;
    if ph.rise == 0 {
        let turn = ph.bob_rate.wrapping_mul(p.clock) as u16;
        p.relative[2] = i32::from(trig.cosine[trig_index(turn)]).wrapping_mul(p.velocity[2]) >> 14;
    } else {
        p.rising = p.rising.wrapping_add(ph.rise);
        p.relative[2] = (p.rising.wrapping_mul(ticks) >> 16).wrapping_add(p.relative[2]);
    }
}

pub(super) fn move_wave(p: &mut Projectile, ph: &WavePhysics, ticks: i32) {
    let trig = trig_tables();
    p.clock = advance_clock(p.clock, ticks, p.period);
    let (a, spin) = unpacked(p.velocity[0]);
    let a = a.wrapping_add(spin.wrapping_mul(ticks as u16));
    p.velocity[0] = packed(a, spin);
    let turn = (p.clock as u16).wrapping_mul(ph.rate as u16);
    let radius = (i32::from(trig.cosine[trig_index(turn)]).wrapping_mul(p.velocity[2])) >> 14;
    let (b, tilt) = unpacked(p.velocity[1]);
    let b = b.wrapping_add(tilt.wrapping_mul(ticks as u16));
    p.velocity[1] = packed(b, tilt);
    let (ia, ib) = (trig_index(a), trig_index(b));
    let flat = i32::from(trig.cosine[ib]).wrapping_mul(radius) >> 14;
    p.relative[0] = i32::from(trig.cosine[ia]).wrapping_mul(flat) >> 14;
    p.relative[1] = i32::from(trig.sine[ia]).wrapping_mul(flat) >> 14;
    p.relative[2] = i32::from(trig.sine[ib]).wrapping_mul(radius) >> 14;
}

pub(super) fn move_pull(
    p: &mut Projectile,
    ph: &PullPhysics,
    ticks: i32,
    center: [i32; 3],
    height: &dyn Fn(i32, i32) -> i32,
) {
    let (x, y) = (p.relative[0], p.relative[1]);
    let near = |v: i32| (v.wrapping_add(0x7fff) as u32) < 0xfffe;
    let distance = if near(x) && near(y) {
        (isqrt((x * x + y * y) as u32) as i32).max(1)
    } else {
        0x7fff
    };
    let acceleration = ph.pull.wrapping_mul(distance).wrapping_neg() / distance;
    let limited = |v: i32| {
        v.signum()
            .wrapping_mul(v.wrapping_abs().min(ph.speed_limit))
    };
    for (v, r) in p.velocity.iter_mut().zip([x, y]) {
        *v = limited(
            r.wrapping_mul(ticks)
                .wrapping_mul(acceleration)
                .wrapping_add(*v),
        );
    }
    p.facing = arctangent(p.velocity[0] >> 16, p.velocity[1] >> 16);
    p.relative[0] = x.wrapping_add(p.velocity[0].wrapping_mul(ticks) >> 16);
    p.relative[1] = y.wrapping_add(p.velocity[1].wrapping_mul(ticks) >> 16);
    if ph.on_ground {
        let ground = height(
            center[0].wrapping_add(p.relative[0]),
            center[1].wrapping_add(p.relative[1]),
        );
        p.relative[2] = i32::from(ph.height) - center[2] + ground;
    }
}
