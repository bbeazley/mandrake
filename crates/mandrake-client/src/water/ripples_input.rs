use crate::fast_hash::{FxHashMap, FxHashSet};
use crate::world_view::WorldView;
use mandrake_common::FourCC;
use mandrake_render::water::ripples::Disturbance;

pub(super) const UNIT_WAKE: f32 = 0.65;
const UNIT_JUMP: f32 = 1.0;
const UNIT_RADIUS: f32 = 0.32;
pub(super) const UNIT_CHURN: f32 = 4.6;
const SPLASH: f32 = 0.07;
const SPLASH_RADIUS: f32 = 0.40;
const SPLASH_CHURN: f32 = 0.72;
const WADE: f32 = 0.022;
const WADE_RADIUS: f32 = 0.28;
const WADE_CHURN: f32 = 0.20;

#[derive(Debug, Default)]
pub(crate) struct RippleSources {
    seen: FxHashSet<(i32, FourCC)>,
    next_seen: FxHashSet<(i32, FourCC)>,
    units: FxHashMap<u32, [f32; 3]>,
    next_units: FxHashMap<u32, [f32; 3]>,
    effect_index: FxHashMap<(FourCC, u8), usize>,
}

impl RippleSources {
    pub(crate) fn gather(
        &mut self,
        world: &WorldView,
        effects: &[(usize, FourCC, i16)],
    ) -> Vec<Disturbance> {
        let mut out = Vec::new();
        self.next_seen.clear();
        if !effects.is_empty() && !world.objects.is_empty() {
            self.effect_index.clear();
            for &(kind, coll, seq) in effects {
                if let Ok(seq_u8) = u8::try_from(seq) {
                    self.effect_index.entry((coll, seq_u8)).or_insert(kind);
                }
            }
            for o in &world.objects {
                let Some(&kind) = self.effect_index.get(&(o.collection, o.sequence)) else {
                    continue;
                };
                let key = (o.object, o.collection);
                self.next_seen.insert(key);
                if self.seen.contains(&key) {
                    continue;
                }
                let (amount, radius, churn) = if kind == mandrake_tag::media::MEDIA_GROUP_MONSTER {
                    (WADE, WADE_RADIUS, WADE_CHURN)
                } else {
                    (SPLASH, SPLASH_RADIUS, SPLASH_CHURN)
                };
                out.push(Disturbance {
                    position: o.position,
                    velocity: [0.0, 0.0],
                    amount,
                    radius,
                    churn,
                });
            }
        }
        std::mem::swap(&mut self.seen, &mut self.next_seen);
        self.next_units.clear();
        for u in &world.units {
            self.next_units.insert(u.id, u.position);
            let Some(last) = self.units.get(&u.id) else {
                continue;
            };
            let (dx, dz) = (u.position[0] - last[0], u.position[2] - last[2]);
            let moved = (dx * dx + dz * dz).sqrt();
            if moved > 0.0 && moved < UNIT_JUMP {
                out.push(Disturbance {
                    position: u.position,
                    velocity: [dx, dz],
                    amount: UNIT_WAKE * moved,
                    radius: UNIT_RADIUS,
                    churn: UNIT_CHURN * moved,
                });
            }
        }
        std::mem::swap(&mut self.units, &mut self.next_units);
        out
    }
}
