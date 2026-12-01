use std::collections::HashMap;

use crate::combat::{M3Explosion, TeamCombatStats};
use crate::data::M3Data;
use crate::fire::FireState;
use crate::physics::{M3MeshEffect, SceneryCollisionGrid};
use crate::projectiles::{M3Projectile, M3ProjectileVisualEvents};
use crate::rng::M3Rng;
use crate::setup::{DatumIds, M3Monster, M3Object};
use crate::snapshot::M3SoundSink;

pub struct M3SimCtx<'a> {
    pub tick: u32,
    pub data: &'a M3Data,
    pub rng: &'a mut M3Rng,
    pub objects: &'a mut Vec<M3Object>,
    pub monsters: &'a mut [M3Monster],
    pub projectiles: &'a mut Vec<M3Projectile>,
    pub explosions: Option<&'a mut Vec<M3Explosion>>,
    pub team_stats: &'a mut HashMap<i16, TeamCombatStats>,
    pub visual_events: Option<&'a mut M3ProjectileVisualEvents>,
    pub sound: Option<M3SoundSink<'a>>,
    pub mesh_effects: Option<&'a mut Vec<Option<M3MeshEffect>>>,
    pub datum_ids: Option<&'a mut DatumIds>,
    pub fire: Option<&'a mut FireState>,
    pub scenery_grid: Option<&'a SceneryCollisionGrid>,
}

impl<'a> M3SimCtx<'a> {
    pub fn minimal(
        tick: u32,
        data: &'a M3Data,
        rng: &'a mut M3Rng,
        objects: &'a mut Vec<M3Object>,
        monsters: &'a mut [M3Monster],
        projectiles: &'a mut Vec<M3Projectile>,
        team_stats: &'a mut HashMap<i16, TeamCombatStats>,
    ) -> Self {
        Self {
            tick,
            data,
            rng,
            objects,
            monsters,
            projectiles,
            explosions: None,
            team_stats,
            visual_events: None,
            sound: None,
            mesh_effects: None,
            datum_ids: None,
            fire: None,
            scenery_grid: None,
        }
    }

    pub fn with_datum_ids<'b>(&'b mut self, datum_ids: Option<&'b mut DatumIds>) -> M3SimCtx<'b> {
        M3SimCtx {
            tick: self.tick,
            data: self.data,
            rng: self.rng,
            objects: self.objects,
            monsters: self.monsters,
            projectiles: self.projectiles,
            explosions: self.explosions.as_deref_mut(),
            team_stats: self.team_stats,
            visual_events: self.visual_events.as_deref_mut(),
            sound: self.sound.as_mut().map(|s| M3SoundSink {
                tick: s.tick,
                events: s.events,
            }),
            mesh_effects: self.mesh_effects.as_deref_mut(),
            datum_ids,
            fire: self.fire.as_deref_mut(),
            scenery_grid: self.scenery_grid,
        }
    }
}
