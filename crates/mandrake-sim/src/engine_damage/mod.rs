use mandrake_common::FourCC;
use mandrake_common::game_options;
use mandrake_tag::projectile::DamageDefinition;

use crate::draw_site;
use crate::engine_move::{EngineMover, ModeState, MoveMode, distance2d};
use crate::engine_rng::{EngineRng, EngineWorld, Unmodelled, WorldHooks, be_i16, be_i32};
use crate::projectile_groups::{
    GroupDescriptor, ProjectileDescriptor, ProjectileWorld, SimSpawn, line_segment_to_vector,
    new_projectile,
};

pub(super) enum Conversion {
    None,
    Change(i16),
    NoRow,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DamageInfo {
    pub unit: crate::statistics::UnitRef,
    pub attacker: i16,
    pub attacker_id: i16,
    pub group: Option<FourCC>,
    pub point: [i32; 3],
    pub velocity: [i16; 3],
    pub scale: i16,
    pub magnitude: i16,
    pub amount: i16,
    pub flags: u16,
    pub mana: i16,
    pub factor: f32,
    pub killed: Option<u8>,
}

impl DamageInfo {
    pub fn new(unit: crate::statistics::UnitRef, attacker: i16, attacker_id: i16) -> Self {
        Self {
            unit,
            attacker,
            attacker_id,
            group: None,
            point: [0; 3],
            velocity: [0; 3],
            scale: 0,
            magnitude: 0,
            amount: 0,
            flags: 0,
            mana: 0,
            factor: 0.0,
            killed: None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DamageResult {
    pub lethal: bool,
    pub flags: u32,
    pub dealt: i32,
}

pub(crate) const GROUP_PARALYSIS_EDGE: [u8; 4] = *b"inps";
pub(super) const GROUP_PARALYSIS_TICK: [u8; 4] = *b"inpe";
pub(crate) const GROUP_HELD_START: [u8; 4] = *b"inhs";
pub(crate) const GROUP_HELD_END: [u8; 4] = *b"inhe";
pub(crate) const GROUP_LOW_VITALITY_START: [u8; 4] = *b"inss";
pub(super) const GROUP_LOW_VITALITY_TICK: [u8; 4] = *b"inse";
pub(super) const GROUP_LOW_VITALITY_HIT: [u8; 4] = *b"insi";
pub(super) const GROUP_LOW_VITALITY_BODY: [u8; 4] = *b"insd";
pub(super) const GROUP_STUNNED: [u8; 4] = *b"in01";
pub(super) const LOW_VITALITY_FALLING: u8 = 0x15;
pub(super) const LOW_VITALITY_DOWN: u8 = 0x16;
pub(super) const PARALYSIS_ENTERING: u8 = 0x17;
pub(super) const PARALYSIS_HELD: u8 = 0x18;
pub(super) const PARALYSIS_LEAVING: u8 = 0x19;

pub(super) fn paralysis_ticks(r: u16, modifier: i16) -> i16 {
    let base = ((i32::from(r) * 0xd2) >> 16) as i16 + 0x96;
    ((i32::from(base) * i32::from(modifier)) >> 8) as i16
}

pub(super) fn group_at(raw: &[u8], o: usize) -> Option<FourCC> {
    let b: [u8; 4] = raw.get(o..o + 4)?.try_into().ok()?;
    (b != [0xff; 4]).then_some(FourCC::new(b))
}

impl EngineWorld {
    pub(crate) fn rename_monster(&mut self, v: usize) {
        let mut fresh: i16 = i16::MIN;
        while self.monsters.iter().any(|m| m.identifier == fresh) {
            fresh = fresh.wrapping_add(1);
        }
        let id = self.monsters[v].identifier;
        self.monsters[v].identifier = fresh;
        self.renamed_monsters.push((id, fresh));
        let fresh_key = crate::engine_rng::unit_key(fresh);
        for r in &mut self.projectile_records {
            if r.target_monster == v as i16 {
                r.target = fresh_key;
            }
        }
    }

    pub(crate) fn sync_detached_projectile(
        &self,
        p: &mut crate::projectiles::FlightProjectile,
        died_start: usize,
    ) {
        for &v in &self.died_monsters_during_reserved[died_start..] {
            if p.owner_monster == v {
                p.owner_monster = -1;
            }
            if p.target_monster == v {
                p.target_monster = -1;
                p.target = None;
            }
        }
        if p.target_monster != -1
            && let Some(m) = self.monsters.get(p.target_monster as usize)
        {
            p.target = m.unit_key();
        }
    }

    pub fn effect_modifiers(&self, i: usize) -> Result<[i16; 9], Unmodelled> {
        let special = self.combat(i).special;
        if special != -1 {
            let raw = &self.catalog.artifacts[special as usize].1;
            let flags = be_i32(raw, 0) as u32;
            if !(self.formation_globals.gameplay_version > game_options::GAMEPLAY_1_6
                && flags & 0x1_0000 != 0)
            {
                return Ok(std::array::from_fn(|k| be_i16(raw, 0x34 + 2 * k)));
            }
        }
        Ok(self.monster_definitions[self.monsters[i].definition].object_modifiers)
    }

    pub fn kill_definition(&self, v: usize) -> usize {
        let c = self.combat(v);
        if c.carried != -1
            && c.special != -1
            && be_i32(&self.catalog.artifacts[c.special as usize].1, 0) & 0x200 != 0
        {
            return self.own_definition(v);
        }
        self.monsters[v].definition
    }

    pub fn hit_effect_modifiers(&self, i: usize) -> Result<[i16; 9], Unmodelled> {
        let gameplay = self.formation_globals.gameplay_version;
        let special = self.combat(i).special;
        let own = &self.monster_definitions[self.monsters[i].definition];
        if special != -1 {
            let raw = &self.catalog.artifacts[special as usize].1;
            let flags = be_i32(raw, 0) as u32;
            let mut passed = false;
            if gameplay > 0x708 && flags & 4 != 0 {
                let monster = be_i32(raw, 0x04);
                let t = FourCC::new([raw[4], raw[5], raw[6], raw[7]]);
                passed = flags & 0x10 == 0
                    || monster == -1
                    || t == self.monster_definitions[self.own_definition(i)].tag;
                if !passed && flags & 0x100 != 0 {
                    let Some(theirs) = self.monster_definitions.iter().find(|d| d.tag == t) else {
                        return Err(Unmodelled::new(
                            draw_site::HIT_EFFECT_MONSTER_NOT_LOADED,
                            format!(
                                "monster {}: the artifact's monster {t} isn't loaded",
                                self.monsters[i].identifier
                            ),
                        ));
                    };
                    passed = theirs.ai.raw.get(4..8) == own.ai.raw.get(4..8);
                }
            }
            if !passed && !(gameplay > game_options::GAMEPLAY_1_6 && flags & 0x1_0000 != 0) {
                return Ok(std::array::from_fn(|k| be_i16(raw, 0x34 + 2 * k)));
            }
        }
        Ok(own.object_modifiers)
    }

    pub fn damage_monster_object(
        &mut self,
        i: usize,
        damage: &DamageDefinition,
        amount: i32,
        chance: u16,
        rng: &mut EngineRng,
    ) -> Result<DamageResult, Unmodelled> {
        let m = self.effect_modifiers(i)?;
        let def = &self.monster_definitions[self.monsters[i].definition];
        let threshold = i32::from(def.object_threshold);
        let resists_healing = def.flags & 0x2_0000 != 0;
        let f = damage.flags;
        let paralyzes = f & 0x10 != 0 && m[5] != 0;
        let confuses = f & 0x8000 != 0 && m[8] != 0;
        let forces_flinch = f & 0x20 != 0;
        let out = |lethal: bool, dealt: i32, converts: bool, blocked: bool| DamageResult {
            lethal,
            flags: u32::from(paralyzes)
                | (u32::from(blocked) << 1)
                | (u32::from(confuses) << 2)
                | (u32::from(forces_flinch) << 3)
                | (u32::from(converts) << 4),
            dealt,
        };
        let t = damage.damage_type as u16;
        let scaled = |w: i16| (i32::from(w) * amount) >> 8;
        let mut converts = true;
        let mut blocked = false;
        let d = match t {
            0 => Some(scaled(m[2])),
            1 | 9 => Some(scaled(m[4])),
            8 => Some(scaled(m[3])),
            10 => Some(scaled(m[7])),
            11 => {
                converts = m[8] != 0;
                None
            }
            _ => {
                blocked = rng.draw(draw_site::DAMAGE_MONSTER_OBJECT_CHANCE) < chance;
                if amount == 0 {
                    converts = false;
                    None
                } else {
                    let d = scaled(m[usize::from((f >> 3) & 1)]);
                    if d == 0 {
                        converts = false;
                        blocked = true;
                        None
                    } else {
                        Some(d)
                    }
                }
            }
        };
        let d = match d {
            None if threshold >= 0 => return Ok(out(false, 0, converts, true)),
            None => 0,
            Some(d) => {
                if d > threshold || d < 0 {
                    let heal = if d > threshold {
                        converts && d < 0
                    } else {
                        converts
                    };
                    converts = false;
                    if heal && resists_healing {
                        return Ok(out(false, 0, false, true));
                    }
                } else {
                    return Ok(out(false, 0, false, true));
                }
                d
            }
        };
        if blocked {
            return Ok(out(false, 0, converts, true));
        }
        let o = &mut self.monsters[i].object;
        let hp = i32::from(o.vitality as i16);
        let d = d.min(hp);
        if f & 0x80 != 0 {
            let max = i32::from(o.max_vitality as i16) - d;
            let max = if 0xffff - d <= 0x1fffe {
                let v = max.min(0x7fff);
                if v < 0 { 0 } else { v }
            } else {
                0x7fff
            };
            o.max_vitality = max;
        }
        let new = hp - d;
        let (lethal, mut vitality) = if 0xffff - d <= 0x1fffe {
            if new < 0 {
                (true, 0)
            } else {
                let v = new.min(0x7fff);
                (v as i16 <= 0, v)
            }
        } else {
            (false, 0x7fff)
        };
        o.vitality = vitality;
        let max = o.max_vitality as i16 as i32;
        if max < vitality {
            vitality = max;
            o.vitality = vitality;
        }
        Ok(out(lethal, d, converts, false))
    }
}

mod death;
mod hit;
mod status_modes;
#[cfg(test)]
mod tests;

pub use death::{MonsterDeathDrop, ammunition_group_part};
use death::{drop_ammunition, mons_flags};
pub(crate) use death::{kill_body_in_mode_13, kill_descriptor_mode_flags};
use hit::{HitMonsterDef, knockback_impulse};
