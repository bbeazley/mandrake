use mandrake_common::FourCC;
use mandrake_common::game_options;

use crate::draw_site;
use crate::engine_rng::{
    EngineObject, EngineRng, EngineWorld, Unmodelled, be_i16, be_i32, tag_ref,
};

pub(super) const MONS_HAS_INVENTORY: u32 = 0x20_0000;
pub(super) const OBJECT_NO_SHAPE: u32 = 0x200;
pub(super) const OBJECT_CLEARED_WHEN_CARRIED: u32 = 0x1_0000;

pub(super) struct PickUp {
    pub(super) projectile: Option<FourCC>,
    pub(super) slot: u8,
    pub(super) forced: bool,
}

pub(super) struct Artifact<'a>(pub(super) &'a [u8]);

impl Artifact<'_> {
    pub(super) fn flags(&self) -> u32 {
        be_i32(self.0, 0) as u32
    }

    pub(super) fn monster(&self) -> Option<FourCC> {
        tag_ref(self.0, 0x04)
    }

    pub(super) fn max_charges(&self) -> i16 {
        match be_i16(self.0, 0x08) {
            -1 => 0x7fff,
            v => v,
        }
    }

    pub(super) fn charges(&self, rng: &mut EngineRng, site: u32) -> i16 {
        let delta = be_i16(self.0, 0x0c);
        let extra = if delta > 0 {
            (i32::from(delta) * i32::from(rng.draw(site))) >> 16
        } else {
            0
        };
        be_i16(self.0, 0x0a).wrapping_add(extra as i16)
    }

    pub(super) fn becomes(&self) -> Option<FourCC> {
        tag_ref(self.0, 0x98)
    }

    pub(super) fn becomes_index(&self) -> i16 {
        be_i16(self.0, 0x30)
    }

    pub(super) fn recharge(&self) -> Option<FourCC> {
        tag_ref(self.0, 0x1c)
    }

    pub(super) fn recharges(&self) -> [Option<FourCC>; 4] {
        [
            tag_ref(self.0, 0x1c),
            tag_ref(self.0, 0x20),
            tag_ref(self.0, 0x24),
            tag_ref(self.0, 0x28),
        ]
    }

    pub(super) fn recharges_with(&self, projectile: FourCC) -> bool {
        self.recharges().contains(&Some(projectile))
    }
}

impl EngineWorld {
    pub fn carried_projectile(&self, m: usize) -> Option<FourCC> {
        let carried = i32::from(self.combat(m).carried);
        self.projectiles
            .iter()
            .find(|p| p.object.index == carried && p.object.kind == 4)
            .map(|p| p.definition)
    }

    pub fn monster_artifact_charges(&self, m: usize) -> Result<i16, Unmodelled> {
        let c = self.combat(m);
        if c.carried == -1 || c.special == -1 {
            return Ok(0);
        }
        let carried = i32::from(c.carried);
        self.projectiles
            .iter()
            .find(|p| p.object.index == carried && p.object.kind == 4)
            .map(|p| p.object.charges)
            .ok_or_else(|| {
                Unmodelled::new(
                    draw_site::ARTIFACT_CHARGES_NOT_PROJECTILE,
                    format!(
                        "monster {}: the carried object {carried} isn't a projectile's",
                        self.monsters[m].identifier
                    ),
                )
            })
    }

    pub(crate) fn unit_control_add_charges(
        &mut self,
        m: usize,
        delta: i16,
    ) -> Result<(), Unmodelled> {
        let c = self.combat(m);
        if c.carried == -1 || c.special == -1 {
            return Ok(());
        }
        let carried = i32::from(c.carried);
        let Some(p) = self
            .projectiles
            .iter_mut()
            .find(|p| p.object.index == carried && p.object.kind == 4)
        else {
            return Err(Unmodelled::new(
                draw_site::ARTIFACT_CHARGES_NOT_PROJECTILE,
                format!(
                    "unit_control 'chr+': monster {}: the carried object {carried} isn't a projectile's",
                    self.monsters[m].identifier
                ),
            ));
        };
        p.object.charges = p.object.charges.wrapping_add(delta).max(0);
        self.combat_mut(m).byte_8d |= 8;
        Ok(())
    }

    pub(crate) fn artifact_flags(&self, projectile: FourCC) -> Result<Option<u32>, Unmodelled> {
        Ok(self.artifact_of(projectile)?.map(|(_, a)| a.flags()))
    }

    pub(crate) fn artifact_recharge(
        &self,
        projectile: FourCC,
    ) -> Result<Option<FourCC>, Unmodelled> {
        Ok(self
            .artifact_of(projectile)?
            .and_then(|(_, a)| a.recharge()))
    }

    pub(super) fn artifact_of(
        &self,
        projectile: FourCC,
    ) -> Result<Option<(i16, Artifact<'_>)>, Unmodelled> {
        let Some(tag) = self
            .projectile_raw(projectile)?
            .and_then(|d| tag_ref(d, 0x78))
        else {
            return Ok(None);
        };
        let Some(k) = self.catalog.artifacts.iter().position(|(t, _)| *t == tag) else {
            return Err(Unmodelled::new(
                draw_site::ARTIFACT_NOT_IN_DATA,
                format!("projectile {projectile}: artifact {tag} isn't in the data"),
            ));
        };
        Ok(Some((k as i16, Artifact(&self.catalog.artifacts[k].1))))
    }

    pub(super) fn projectile_raw(&self, projectile: FourCC) -> Result<Option<&[u8]>, Unmodelled> {
        match self.catalog.projectiles.get(&projectile) {
            Some(p) => Ok(Some(&p.raw)),
            None => Err(Unmodelled::new(
                draw_site::PROJECTILE_RAW_MISSING,
                format!("projectile {projectile} isn't in the catalog"),
            )),
        }
    }

    pub(super) fn artifact_becomes_mons(&self, a: &Artifact<'_>) -> Option<FourCC> {
        let target = a.becomes()?;
        if self.formation_globals.gameplay_version > game_options::GAMEPLAY_1_7_2
            && a.flags() & 0x8_0000 != 0
        {
            Some(
                self.artifact_units
                    .get(&target)
                    .map_or(target, |info| info.mons),
            )
        } else {
            Some(target)
        }
    }

    pub(super) fn artifact_becomes_index(&self, a: &Artifact<'_>) -> Option<i16> {
        if a.flags() & 4 == 0 {
            return None;
        }
        match self.artifact_becomes_mons(a) {
            None => Some(a.becomes_index()),
            Some(t) => self
                .monster_definitions
                .iter()
                .position(|d| d.tag == t)
                .map(|d| d as i16),
        }
    }

    pub(super) fn flag_4(&self, a: &Artifact<'_>) -> bool {
        self.artifact_becomes_index(a).is_some()
    }

    pub(super) fn held_definition(&self, index: i16) -> Option<FourCC> {
        self.projectiles
            .iter()
            .find(|p| p.object.index == i32::from(index))
            .map(|p| p.definition)
    }

    pub(super) fn held_charges(&self, index: i16) -> i16 {
        self.projectiles
            .iter()
            .find(|p| p.object.index == i32::from(index))
            .map_or(-1, |p| p.object.charges)
    }

    pub(super) fn recharge_target(
        &self,
        m: usize,
        projectile: FourCC,
    ) -> Result<Option<i16>, Unmodelled> {
        let c = self.combat(m);
        if c.special != -1 {
            let a = Artifact(&self.catalog.artifacts[c.special as usize].1);
            if c.carried != -1 && a.flags() & 0x2_0000 != 0 && a.recharges_with(projectile) {
                let charges = self.held_charges(c.carried);
                if a.max_charges() > charges && charges != -1 {
                    return Ok(Some(c.carried));
                }
            }
            if a.flags() & 0x20 != 0 {
                return Ok(None);
            }
        }
        for &object in c.inventory.objects() {
            if object == -1 {
                continue;
            }
            let Some(definition) = self.held_definition(object) else {
                return Err(Unmodelled::new(
                    draw_site::RECHARGE_NOT_AT_REST,
                    format!(
                        "monster {}: inventory object {object} isn't a projectile's at rest",
                        self.monsters[m].identifier
                    ),
                ));
            };
            let Some((_, a)) = self.artifact_of(definition)? else {
                continue;
            };
            let charges = self.held_charges(object);
            if a.flags() & 0x2_0000 != 0
                && a.recharges_with(projectile)
                && charges != -1
                && a.max_charges() > charges
            {
                return Ok(Some(object));
            }
        }
        Ok(None)
    }

    pub(super) fn could_pick_up(
        &self,
        m: usize,
        projectile: FourCC,
        shading_slot: u8,
    ) -> Result<u32, Unmodelled> {
        let gameplay = self.formation_globals.gameplay_version;
        let o = &self.monsters[m];
        let c = self.combat(m);
        let raw = &self.monster_definitions[o.definition].ai.raw;
        let inventory = be_i32(raw, 0) as u32 & MONS_HAS_INVENTORY != 0;
        let room = c.inventory.len < c.inventory_size;
        let carried_keeps = if inventory && room && c.carried != -1 {
            let Some(d) = self.held_definition(c.carried) else {
                return Err(Unmodelled::new(
                    draw_site::PICK_UP_CARRIED_NOT_AT_REST,
                    format!(
                        "monster {}: the carried object {} isn't a projectile's at rest",
                        o.identifier, c.carried
                    ),
                ));
            };
            self.artifact_of(d)?
                .is_some_and(|(_, a)| a.flags() & 0x20 != 0)
        } else {
            false
        };
        let take = if !inventory {
            (c.carried == -1).then_some(0)
        } else if !room {
            (c.carried == -1 && gameplay <= game_options::GAMEPLAY_1_5_1).then_some(0)
        } else if c.carried == -1 || !carried_keeps {
            Some(0x10)
        } else {
            None
        };
        let mut first = 0;
        let mut proj = projectile;
        for replacement in [false, true] {
            let bits = if replacement { first | 8 } else { 0 };
            if tag_ref(raw, 0x1ec) == Some(proj)
                && shading_slot != 1
                && i16::from(c.ammunition as i8) < be_i16(raw, 0x19a)
            {
                return Ok(bits | 5);
            }
            if gameplay > game_options::GAMEPLAY_1_7_2 && self.recharge_target(m, proj)?.is_some() {
                return Ok(bits | 0x21);
            }
            if let Some(extra) = take {
                if !replacement {
                    first = extra;
                }
                if self.carrier_takes(m, proj)? {
                    return Ok(bits | extra | 1);
                }
            }
            if replacement {
                return Ok(0);
            }
            let d = self.projectile_raw(proj)?.unwrap_or_default();
            let Some(next) = tag_ref(d, 0x5c) else {
                return Ok(0);
            };
            proj = next;
        }
        unreachable!("the replacement pass returns")
    }
}

mod inventory_cmds;
mod launch_and_lifecycle;
mod morph;
mod pickup;
#[cfg(test)]
mod tests;
