mod archetype_scan;
mod atlas_builder;
mod build;
mod hd_subst;
mod team_colors;
mod visuals;

#[cfg(test)]
mod tests;

use crate::corpse;
use crate::fast_hash::{FxHashMap, FxHashSet};
use crate::lightning_draw;
use crate::media;
use crate::move_marker;
use crate::particles;
use crate::projectile_local;
use crate::projfx_log;
use crate::scenery;
#[cfg(test)]
use crate::team_colours;
use crate::unit_anim::UnitSpriteVisual;
use mandrake_common::FourCC;
use mandrake_render::TextureAtlas;
use mandrake_sim::Simulation;
use mandrake_tag::{BoundDetailCollection, ConnectorTag, InterfaceColorTable};
use mandrake_view::billboard::BillboardInstance;
use std::collections::BTreeMap;
use std::sync::Arc;
use tracing::info;

pub(crate) use atlas_builder::SpriteAtlasBuilder;
pub use build::{SpriteBuildGpu, SpriteBuildSpec};
pub(crate) use hd_subst::find_detail_collection;
#[cfg(test)]
pub(crate) use team_colors::collect_unit_sprites;
pub(crate) use team_colors::{TEAM_CACHE_FLAG, TeamSprite, TeamSpriteCache, decode_team_rows};
#[cfg(test)]
pub(crate) use visuals::keeps_color_alpha;
pub(crate) use visuals::{
    atlas_anchor, frame_flags, object_bitmap_world_size, sequence_frame_visuals,
    sequence_frame_visuals_into, sprite_texels,
};

#[cfg(test)]
use build::collect_velocity_aligned_unit_sequences;
use hd_subst::apply_hd_size_ratios;

#[derive(Clone, Debug)]
pub(crate) struct ConnectorVisual {
    pub(crate) definition: ConnectorTag,
    pub(crate) rect: (i16, i16),
    pub(crate) frame_index: usize,
}

pub(crate) struct ClientSpriteManager {
    pub(crate) atlas: TextureAtlas,
    pub(crate) scenery_visuals: BTreeMap<FourCC, scenery::SceneryVisual>,
    pub(crate) scenery_objects: scenery::SceneryObjects,
    pub(crate) dynamic_scenery: std::cell::RefCell<Option<(u64, Vec<usize>)>>,
    pub(crate) drawn_world_cache:
        std::cell::RefCell<Option<crate::world_view::myth2::DrawnWorldCache>>,
    pub(crate) unit_visuals: BTreeMap<FourCC, UnitSpriteVisual>,
    pub(crate) velocity_aligned_unit_sequences: FxHashSet<(FourCC, u8)>,
    pub(crate) connector_visual: Option<ConnectorVisual>,
    pub(crate) interface_colors: Option<InterfaceColorTable>,
    pub(crate) scenery_cores: FxHashMap<FourCC, media::CoreRef>,
    pub(crate) unit_cores: FxHashMap<FourCC, media::CoreRef>,
    pub(crate) unit_media: std::cell::RefCell<FxHashMap<u32, media::MonsterMediaFlags>>,
    pub(crate) placed_monster_flags: FxHashMap<u32, (i16, u32)>,
    pub(super) permuted_atlas: FxHashMap<(FourCC, usize, usize), usize>,
    pub(super) permuted_cores: FxHashSet<FourCC>,
    pub(super) team_atlas: FxHashMap<(FourCC, i16, usize), usize>,
    pub(super) team_rows: FxHashSet<(FourCC, i16)>,
    pub(super) flag_atlas: FxHashMap<(usize, i16), usize>,
    pub(super) flag_core: Option<FourCC>,
    pub(super) flag_scenery: FxHashSet<FourCC>,
    pub(crate) team_cache: TeamSpriteCache,
    pub(crate) scenery_core_ids: FxHashMap<FourCC, FourCC>,
    pub(crate) unit_core_ids: FxHashMap<FourCC, FourCC>,
    pub(crate) collection_cores: FxHashMap<FourCC, FourCC>,
    pub(crate) core_tints: FxHashMap<FourCC, media::CoreRef>,
    pub(crate) corpse_sprites: corpse::CorpseSprites,
    pub(crate) particle_sprites: Option<particles::ParticleSprites>,
    pub(crate) local_projectile_sprites: projectile_local::LocalSprites,
    pub(crate) lightning: lightning_draw::LightningDraw,
    pub(crate) mesh_effect_sprites: crate::mesh_effect_sprites::MeshEffectSprites,
    pub(crate) projfx_log: Option<projfx_log::ProjfxLog>,
    pub(super) marker_sprites: FxHashMap<i16, move_marker::MarkerSprite>,
}

impl ClientSpriteManager {
    pub(crate) fn unit_sequence_has_velocity_aligned(
        &self,
        collection: FourCC,
        sequence: u8,
    ) -> bool {
        !self.velocity_aligned_unit_sequences.is_empty()
            && self
                .velocity_aligned_unit_sequences
                .contains(&(collection, sequence))
    }

    pub(crate) fn permuted(&self, core: Option<&FourCC>, base: usize, permutation: i16) -> usize {
        if self.permuted_cores.is_empty() {
            return base;
        }
        core.filter(|c| self.permuted_cores.contains(c))
            .zip(usize::try_from(permutation).ok())
            .and_then(|(c, p)| self.permuted_atlas.get(&(*c, base, p)))
            .copied()
            .unwrap_or(base)
    }

    pub(crate) fn flag_sprite(&self, scenery: FourCC, base: usize, team: i16) -> Option<usize> {
        if !self.flag_scenery.contains(&scenery) {
            return None;
        }
        Some(
            self.flag_atlas
                .get(&(base, team))
                .copied()
                .unwrap_or_else(|| self.permuted(self.flag_core.as_ref(), base, 0)),
        )
    }

    pub(crate) fn team_sprite(
        &self,
        row: Option<(FourCC, i16)>,
        base: usize,
    ) -> Option<TeamSprite> {
        let (unit, player) = self.scenery_objects.team_colours.known_row(row?)?;
        if self.team_rows.contains(&(unit, player)) {
            return Some(TeamSprite::Atlas(
                self.team_atlas
                    .get(&(unit, player, base))
                    .copied()
                    .unwrap_or(base),
            ));
        }
        if self.team_cache.rows.is_empty() || !self.team_cache.rows.contains(&(unit, player)) {
            return None;
        }
        Some(match self.team_cache.index.get(&(unit, player, base)) {
            Some(&i) => TeamSprite::Cache(i),
            None => TeamSprite::Atlas(base),
        })
    }

    pub(crate) fn rebuild_team_cache(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        layout: &wgpu::BindGroupLayout,
    ) -> usize {
        if self.team_cache.rows.is_empty() {
            return 0;
        }
        let team = &self.scenery_objects.team_colours;
        let cache = &mut self.team_cache;
        let mut cache_atlas = SpriteAtlasBuilder::default();
        cache.index = decode_team_rows(
            team,
            &cache.sources,
            cache.rows.iter().copied(),
            &mut cache_atlas,
        )
        .into_iter()
        .collect();
        let atlas = cache_atlas.build_atlas(device, queue, layout);
        let bytes = atlas.shards.iter().fold(0usize, |acc, s| {
            acc.saturating_add(s.estimated_bytes() as usize)
        });
        info!(
            "Team colours: {} rows taken after the map load drawn, {} unique sprite images ({} frames) in a {}x{}x{} px texture",
            cache.rows.len(),
            cache_atlas.images.len(),
            atlas.frame_count(),
            atlas.width,
            atlas.height,
            atlas.layers
        );
        cache.atlas = Some(atlas);
        bytes
    }

    pub(crate) fn attach_hd_detail_collection(
        &mut self,
        coll_id: FourCC,
        bound: Arc<BoundDetailCollection>,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        layout: &wgpu::BindGroupLayout,
    ) -> (bool, usize) {
        let mut affected_unit = false;
        for (&unit, src) in &mut self.team_cache.sources {
            if src.coll_id == coll_id {
                src.detail = Some(Arc::clone(&bound));
                if self.team_cache.rows.iter().any(|&(u, _)| u == unit) {
                    affected_unit = true;
                }
            }
        }
        if affected_unit {
            let bytes = self.rebuild_team_cache(device, queue, layout);
            (true, bytes)
        } else {
            (false, 0)
        }
    }

    pub(crate) fn apply_hd_atlas_batch(&mut self, upgraded: &BTreeMap<usize, [f32; 2]>) {
        if upgraded.is_empty() {
            return;
        }
        let ratios_only: BTreeMap<usize, [f32; 2]> = upgraded
            .iter()
            .filter(|&(_, r)| *r != [1.0, 1.0])
            .map(|(&k, &v)| (k, v))
            .collect();
        if !ratios_only.is_empty() {
            for visual in self.scenery_visuals.values_mut() {
                apply_hd_size_ratios(&mut visual.frames, &ratios_only);
                if let Some(remains) = visual.remains.as_deref_mut() {
                    apply_hd_size_ratios(&mut remains.frames, &ratios_only);
                }
            }
            for visual in self.unit_visuals.values_mut() {
                for seq in visual.sequences.values_mut() {
                    apply_hd_size_ratios(&mut seq.frames, &ratios_only);
                }
            }
            for seq in self.corpse_sprites.sequences.values_mut() {
                apply_hd_size_ratios(&mut seq.frames, &ratios_only);
            }
        }
        if let Some(particle_sprites) = self.particle_sprites.as_mut() {
            particle_sprites
                .refresh_atlas_entries(upgraded, |index| atlas_anchor(&self.atlas, index));
        }
        self.local_projectile_sprites
            .refresh_atlas_entries(upgraded, |index| atlas_anchor(&self.atlas, index));
        *self.drawn_world_cache.borrow_mut() = None;
    }

    pub(crate) fn update_team_cache(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        layout: &wgpu::BindGroupLayout,
        sim: &Simulation,
    ) {
        let world = &sim.engine;
        let team = &self.scenery_objects.team_colours;
        let cache = &mut self.team_cache;
        let missing = team.any_drawn_row(world, |r| {
            !self.team_rows.contains(&r)
                && cache.sources.contains_key(&r.0)
                && !cache.rows.contains(&r)
        });
        if !missing {
            return;
        }
        let drawn: std::collections::BTreeSet<(FourCC, i16)> = team
            .drawn_rows(world)
            .into_iter()
            .filter(|r| !self.team_rows.contains(r) && cache.sources.contains_key(&r.0))
            .collect();
        cache.rows.extend(drawn);
        self.rebuild_team_cache(device, queue, layout);
    }

    pub(crate) fn marker_billboards(
        &self,
        sprites: &move_marker::LocalSprites,
        now: i32,
        sim: &Simulation,
    ) -> Vec<BillboardInstance> {
        move_marker::marker_billboards(
            sprites,
            now,
            sim,
            |seq| self.marker_sprites.get(&seq).copied(),
            |v, position| {
                self.atlas.create_instance_with_world_size(
                    v.atlas_index,
                    position,
                    v.world_size,
                    false,
                )
            },
        )
    }
    #[cfg(test)]
    pub(crate) fn for_unit_test(
        atlas: TextureAtlas,
        unit_visuals: BTreeMap<FourCC, UnitSpriteVisual>,
    ) -> Self {
        let velocity_aligned_unit_sequences =
            collect_velocity_aligned_unit_sequences(&unit_visuals);
        Self {
            atlas,
            scenery_visuals: BTreeMap::new(),
            scenery_objects: scenery::SceneryObjects::default(),
            dynamic_scenery: std::cell::RefCell::new(None),
            drawn_world_cache: std::cell::RefCell::new(None),
            unit_visuals,
            velocity_aligned_unit_sequences,
            connector_visual: None,
            interface_colors: None,
            scenery_cores: FxHashMap::default(),
            unit_cores: FxHashMap::default(),
            unit_media: Default::default(),
            placed_monster_flags: FxHashMap::default(),
            permuted_atlas: FxHashMap::default(),
            permuted_cores: FxHashSet::default(),
            team_atlas: FxHashMap::default(),
            team_rows: FxHashSet::default(),
            flag_atlas: FxHashMap::default(),
            flag_core: None,
            flag_scenery: FxHashSet::default(),
            team_cache: TeamSpriteCache::default(),
            scenery_core_ids: FxHashMap::default(),
            unit_core_ids: FxHashMap::default(),
            collection_cores: FxHashMap::default(),
            core_tints: FxHashMap::default(),
            corpse_sprites: corpse::CorpseSprites::default(),
            particle_sprites: None,
            local_projectile_sprites: projectile_local::LocalSprites::default(),
            lightning: lightning_draw::LightningDraw::default(),
            mesh_effect_sprites: crate::mesh_effect_sprites::MeshEffectSprites::default(),
            projfx_log: None,
            marker_sprites: FxHashMap::default(),
        }
    }

    #[cfg(test)]
    pub(crate) fn insert_test_permutation(
        &mut self,
        core: FourCC,
        base: usize,
        permutation: usize,
        target: usize,
    ) {
        self.permuted_atlas
            .insert((core, base, permutation), target);
        self.permuted_cores.insert(core);
    }

    #[cfg(test)]
    pub(crate) fn insert_test_team_sprite(
        &mut self,
        unit: FourCC,
        player: i16,
        base: usize,
        target: usize,
    ) {
        Arc::make_mut(&mut self.scenery_objects.team_colours)
            .rows
            .insert(
                (unit, player),
                team_colours::TeamTable {
                    base: 0,
                    primary: [0; 4],
                    secondary: [0; 4],
                },
            );
        self.team_atlas.insert((unit, player, base), target);
        self.team_rows.insert((unit, player));
    }
}
