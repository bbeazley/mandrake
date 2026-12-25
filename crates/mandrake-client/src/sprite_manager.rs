use crate::corpse;
use crate::effects::{
    ambient_local_sources, fire_local_groups, local_projectile_tags, marker_local_groups,
    particle_tags,
};
use crate::fast_hash::{FxHashMap, FxHashSet};
use crate::interface_state;
use crate::lightning_draw;
use crate::media;
use crate::move_marker;
use crate::object_bounds;
use crate::particles;
use crate::projectile_local;
use crate::projfx_log;
use crate::scenery;
use crate::shadowgen;
use crate::team_colours;
use crate::unit_anim::{FrameVisual, SequenceVisual, ShadowSprite, UnitSpriteVisual, ViewSprite};
use mandrake_common::FourCC;
use mandrake_render::TextureAtlas;
use mandrake_render::billboard::{AtlasFrameRef, create_atlas_from_shared_images};
use mandrake_sim::Simulation;
use mandrake_tag::collection::{CollectionTag, CorePermutations};
use mandrake_tag::{
    BoundDetailCollection, ConnectorTag, DetailCollection, InterfaceColorTable, MeshConnectorList,
    MeshTag, MonsterSequenceSlot, TagArchive,
};
use mandrake_view::{billboard::BillboardInstance, selection};
use std::borrow::Cow;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;
use tracing::{debug, info, warn};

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
    permuted_atlas: FxHashMap<(FourCC, usize, usize), usize>,
    permuted_cores: FxHashSet<FourCC>,
    team_atlas: FxHashMap<(FourCC, i16, usize), usize>,
    team_rows: FxHashSet<(FourCC, i16)>,
    flag_atlas: FxHashMap<(usize, i16), usize>,
    flag_core: Option<FourCC>,
    flag_scenery: FxHashSet<FourCC>,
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
    marker_sprites: FxHashMap<i16, move_marker::MarkerSprite>,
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
    ) {
        if self.team_cache.rows.is_empty() {
            return;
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
    }

    pub(crate) fn attach_hd_detail_collection(
        &mut self,
        coll_id: FourCC,
        bound: Arc<BoundDetailCollection>,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        layout: &wgpu::BindGroupLayout,
    ) {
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
            self.rebuild_team_cache(device, queue, layout);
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

    #[allow(clippy::too_many_arguments)]
    pub fn build(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        layout: &wgpu::BindGroupLayout,
        small_archive: &TagArchive,
        large_archive: Option<&TagArchive>,
        mesh_tag: &MeshTag,
        connectors: &MeshConnectorList,
        interface_collection: Option<&CollectionTag>,
        engine_groups: Option<&corpse::EngineDeathGroups<'_>>,
        mons_postprocess: mandrake_sim::mons_postprocess::MonsPostprocess,
        team_colours: &team_colours::TeamColours,
    ) -> Self {
        Self::build_with_hd_sprites(
            device,
            queue,
            layout,
            small_archive,
            large_archive,
            mesh_tag,
            connectors,
            interface_collection,
            engine_groups,
            mons_postprocess,
            team_colours,
            false,
            &[],
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn build_with_hd_sprites(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        layout: &wgpu::BindGroupLayout,
        small_archive: &TagArchive,
        large_archive: Option<&TagArchive>,
        mesh_tag: &MeshTag,
        connectors: &MeshConnectorList,
        interface_collection: Option<&CollectionTag>,
        engine_groups: Option<&corpse::EngineDeathGroups<'_>>,
        mons_postprocess: mandrake_sim::mons_postprocess::MonsPostprocess,
        team_colours: &team_colours::TeamColours,
        hd_sprites: bool,
        hd_sprite_packs: &[Arc<TagArchive>],
    ) -> Self {
        Self::build_with_hd_sprites_and_progress(
            device,
            queue,
            layout,
            small_archive,
            large_archive,
            mesh_tag,
            connectors,
            interface_collection,
            engine_groups,
            mons_postprocess,
            team_colours,
            hd_sprites,
            hd_sprite_packs,
            None,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn build_with_hd_sprites_and_progress(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        layout: &wgpu::BindGroupLayout,
        small_archive: &TagArchive,
        large_archive: Option<&TagArchive>,
        mesh_tag: &MeshTag,
        connectors: &MeshConnectorList,
        interface_collection: Option<&CollectionTag>,
        engine_groups: Option<&corpse::EngineDeathGroups<'_>>,
        mons_postprocess: mandrake_sim::mons_postprocess::MonsPostprocess,
        team_colours: &team_colours::TeamColours,
        hd_sprites: bool,
        hd_sprite_packs: &[Arc<TagArchive>],
        progress: Option<&crate::startup::LoadProgress>,
    ) -> Self {
        Self::build_with_hd_sprites_streaming(
            device,
            queue,
            layout,
            small_archive,
            large_archive,
            mesh_tag,
            connectors,
            interface_collection,
            engine_groups,
            mons_postprocess,
            team_colours,
            hd_sprites,
            hd_sprite_packs,
            progress,
            false,
        )
        .0
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn build_with_hd_sprites_streaming(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        layout: &wgpu::BindGroupLayout,
        small_archive: &TagArchive,
        large_archive: Option<&TagArchive>,
        mesh_tag: &MeshTag,
        connectors: &MeshConnectorList,
        interface_collection: Option<&CollectionTag>,
        engine_groups: Option<&corpse::EngineDeathGroups<'_>>,
        mons_postprocess: mandrake_sim::mons_postprocess::MonsPostprocess,
        team_colours: &team_colours::TeamColours,
        hd_sprites: bool,
        hd_sprite_packs: &[Arc<TagArchive>],
        progress: Option<&crate::startup::LoadProgress>,
        defer_hd_sprites: bool,
    ) -> (Self, Option<DeferredHdSpritesPlan>) {
        let bounds_tags = |group: [u8; 4], id: FourCC| {
            let from = |a: &TagArchive| {
                a.find_tag_by_id(FourCC::new(group), id)
                    .and_then(|e| a.get_tag_data(e).ok())
            };
            large_archive
                .filter(|_| &group == b".256")
                .and_then(from)
                .or_else(|| from(small_archive))
        };
        let mut object_bounds =
            object_bounds::SequenceBoundsTable::new(mesh_tag, &bounds_tags, mons_postprocess);
        let mut atlas_builder = SpriteAtlasBuilder::default();
        let mut unit_visuals: BTreeMap<FourCC, UnitSpriteVisual> = BTreeMap::new();
        let mut coll_cache: BTreeMap<FourCC, Option<std::sync::Arc<CollectionTag>>> =
            BTreeMap::new();

        let mut get_collection = |coll_tag: FourCC| -> Option<std::sync::Arc<CollectionTag>> {
            if let Some(cached) = coll_cache.get(&coll_tag) {
                return cached.clone();
            }
            let coll = crate::map_load::find_tag_data(
                small_archive,
                large_archive,
                *b".256",
                coll_tag,
                true,
            )
            .and_then(|d| match CollectionTag::from_bytes(&d) {
                Ok(c) => Some(c),
                Err(e) => {
                    warn!("Collection '{coll_tag}' failed to parse: {e}");
                    None
                }
            })
            .map(std::sync::Arc::new);
            coll_cache.insert(coll_tag, coll.clone());
            coll
        };

        let mut scenery_visuals: BTreeMap<FourCC, scenery::SceneryVisual> = BTreeMap::new();
        let mut scenery_cores: BTreeMap<FourCC, media::CoreRef> = BTreeMap::new();
        let mut unit_cores: BTreeMap<FourCC, media::CoreRef> = BTreeMap::new();
        let mut scenery_core_ids: BTreeMap<FourCC, FourCC> = BTreeMap::new();
        let mut scenery_collections: BTreeMap<FourCC, FourCC> = BTreeMap::new();
        let mut unit_core_ids: BTreeMap<FourCC, FourCC> = BTreeMap::new();
        let mut unit_collections: BTreeMap<FourCC, (FourCC, FourCC)> = BTreeMap::new();
        let mut permutation_sources: Vec<(FourCC, FourCC)> = Vec::new();
        let mut collection_cores: BTreeMap<FourCC, FourCC> = BTreeMap::new();
        let mut death_group_roots: Vec<FourCC> = Vec::new();
        let core_archives: Vec<&TagArchive> = large_archive
            .into_iter()
            .chain(std::iter::once(small_archive))
            .collect();
        let mut core_tints: BTreeMap<FourCC, media::CoreRef> = BTreeMap::new();
        for arch in &core_archives {
            for entry in arch.list_tags() {
                if entry.tag_type == FourCC::new(*b"core")
                    && let Some(core) = media::CoreRef::of_core(&core_archives, entry.tag_id)
                {
                    core_tints.entry(entry.tag_id).or_insert(core);
                }
            }
        }
        for marker in mesh_tag.scenery_markers() {
            let Some(tag_id) = mesh_tag.palette_tag_for_marker(marker) else {
                continue;
            };
            if scenery_visuals.contains_key(&tag_id) {
                continue;
            }
            let Some(scen) = small_archive
                .find_tag_by_id(FourCC::new(*b"scen"), tag_id)
                .and_then(|e| small_archive.get_tag_data(e).ok())
                .and_then(|d| mandrake_tag::SceneryTag::from_bytes(&d).ok())
            else {
                continue;
            };
            let coll_id = scen.resolve_collection_tag(small_archive);
            let Some(coll) = get_collection(coll_id) else {
                continue;
            };
            if let Some(core) = media::CoreRef::of_core(&core_archives, scen.collection_tag) {
                scenery_cores.insert(tag_id, core);
                core_tints.entry(scen.collection_tag).or_insert(core);
            }
            if engine_groups.is_none() {
                collection_cores
                    .entry(coll_id)
                    .or_insert(scen.collection_tag);
            }
            scenery_core_ids.insert(tag_id, scen.collection_tag);
            scenery_collections.insert(tag_id, coll_id);
            permutation_sources.push((scen.collection_tag, coll_id));
            let seq_idx = scen.sequence_index.max(0) as usize;
            let Some(seq) = coll.sequence(seq_idx).cloned() else {
                warn!("Scenery '{tag_id}': sequence {seq_idx} not in collection '{coll_id}'");
                continue;
            };
            let object = scen.object_definition_tag().and_then(|id| {
                let entry = small_archive.find_tag_by_id(FourCC::new(*b"obje"), id)?;
                let data = small_archive.get_tag_data(entry).ok()?;
                mandrake_tag::ObjectDefinition::from_bytes(id, &data).ok()
            });
            if object.is_none() {
                warn!(
                    "Scenery '{}': obje '{:?}' not found; using object scale 1.0",
                    tag_id,
                    scen.object_definition_tag()
                );
            }
            let frames = sequence_frame_visuals_into(
                coll_id,
                &coll,
                &seq,
                selection::OBJECT_SCALE_ONE as u16,
                &mut atlas_builder,
            );
            if let Some(f) = seq.bitmap_index(0, 0).and_then(|b| coll.frame(b)) {
                let [w, h] = object_bitmap_world_size(
                    f,
                    &seq,
                    coll.pixels_to_world,
                    selection::OBJECT_SCALE_ONE as u16,
                );
                debug!(
                    "Scenery '{}' ({}, seq {}: {} frames x {} views, flags {:#x}): obje {:?} scale \
                     {:#x}+{:#x}, frame 0 {}x{} px -> {:.3}x{:.3} cells at scale 1.0",
                    tag_id,
                    coll_id,
                    seq_idx,
                    seq.frames_per_view,
                    seq.num_views,
                    seq.flags,
                    object.map(|d| d.tag_id),
                    object.map_or(0, |d| d.scale),
                    object.map_or(0, |d| d.scale_delta),
                    f.width,
                    f.height,
                    w,
                    h,
                );
            }
            let base_scale = object.map_or(selection::OBJECT_SCALE_ONE as u16, |d| d.scale);
            let remains = usize::try_from(scen.destroyed_sequence_index)
                .ok()
                .and_then(|index| {
                    let Some(seq) = coll.sequence(index).cloned() else {
                        warn!("Scenery '{tag_id}': remains {index} not in collection '{coll_id}'");
                        return None;
                    };
                    let frames = sequence_frame_visuals_into(
                        coll_id,
                        &coll,
                        &seq,
                        selection::OBJECT_SCALE_ONE as u16,
                        &mut atlas_builder,
                    );
                    Some(Box::new(scenery::SceneryVisual {
                        object_bounds: object_bounds.world_bounds(
                            coll_id,
                            index,
                            seq.bounds.world(),
                        ),
                        sequence: seq,
                        frames,
                        base_scale,
                        scen_flags: scen.flags,
                        sequence_index: index as i16,
                        remains: None,
                    }))
                });
            scenery_visuals.insert(
                tag_id,
                scenery::SceneryVisual {
                    object_bounds: object_bounds.world_bounds(coll_id, seq_idx, seq.bounds.world()),
                    sequence: seq,
                    frames,
                    base_scale,
                    scen_flags: scen.flags,
                    sequence_index: seq_idx as i16,
                    remains,
                },
            );
        }

        let (unit_archetypes, morph_mons_targets, artifact_attack_sequences) =
            collect_unit_archetypes_and_morphs(mesh_tag, engine_groups);

        for arch in unit_archetypes {
            if unit_visuals.contains_key(&arch) {
                continue;
            }

            let unit = small_archive
                .find_tag_by_id(FourCC::new(*b"unit"), arch)
                .or_else(|| small_archive.find_tag(FourCC::new(*b"unit"), arch.as_str()))
                .and_then(|e| mandrake_tag::UnitTag::from_archive(small_archive, e).ok());

            let Some(unit) = unit else {
                continue;
            };
            if let Some(core) = media::CoreRef::of_core(&core_archives, unit.collection_ref_tag) {
                unit_cores.insert(arch, core);
            }
            let Some(coll) = get_collection(unit.animation_collection) else {
                continue;
            };
            unit_core_ids.insert(arch, unit.collection_ref_tag);
            unit_collections.insert(arch, (unit.collection_ref_tag, unit.animation_collection));
            permutation_sources.push((unit.collection_ref_tag, unit.animation_collection));
            let mons = small_archive
                .find_tag_by_id(FourCC::new(*b"mons"), unit.monster_tag_id)
                .and_then(|e| small_archive.get_tag_data(e).ok());
            let mut visual = UnitSpriteVisual {
                object: unit.object_tag.and_then(|id| {
                    let entry = small_archive.find_tag_by_id(FourCC::new(*b"obje"), id)?;
                    let data = small_archive.get_tag_data(entry).ok()?;
                    mandrake_tag::ObjectDefinition::from_bytes(id, &data).ok()
                }),
                definition: mons.as_deref().map_or((0, 0), mons_flags_and_class),
                ..Default::default()
            };
            let object_scale = visual
                .object
                .map_or(selection::OBJECT_SCALE_ONE as u16, |d| d.scale);
            let mut morph_sequences: Vec<usize> = Vec::new();
            let own_mons_coll = mons.as_deref().and_then(|d| raw_tag_ref(d, 4));
            let mons_collection = |mons_id: FourCC| {
                small_archive
                    .find_tag_by_id(FourCC::new(*b"mons"), mons_id)
                    .and_then(|e| small_archive.get_tag_data(e).ok())
                    .and_then(|d| raw_tag_ref(&d, 4))
            };
            let mut matching_mons: Vec<(FourCC, Option<FourCC>)> =
                vec![(unit.monster_tag_id, own_mons_coll)];
            for m in &morph_mons_targets {
                if !artifact_carrier_matches(
                    m.carrier,
                    m.same_collection,
                    unit.monster_tag_id,
                    own_mons_coll,
                    &mons_collection,
                ) {
                    continue;
                }
                let Some(morphed_bytes) = small_archive
                    .find_tag_by_id(FourCC::new(*b"mons"), m.target)
                    .and_then(|e| small_archive.get_tag_data(e).ok())
                else {
                    continue;
                };
                matching_mons.push((m.target, raw_tag_ref(&morphed_bytes, 4)));
                let Ok(morphed) = mandrake_tag::UnitTag::from_mons_bytes(&morphed_bytes) else {
                    continue;
                };
                for slot in (0..mandrake_tag::MONSTER_SEQUENCE_SLOTS).map(MonsterSequenceSlot) {
                    morph_sequences.extend(morphed.sequence_for(slot));
                }
                morph_sequences.extend(morphed.attack_sequences());
                death_group_roots.extend(morphed.death_groups.iter().flatten().copied());
            }
            let artifact_sequences = matching_artifact_attack_sequences(
                &artifact_attack_sequences,
                &matching_mons,
                &mons_collection,
            );
            let slot_sequences = (0..mandrake_tag::MONSTER_SEQUENCE_SLOTS)
                .map(MonsterSequenceSlot)
                .map(|slot| (Some(slot), unit.sequence_for(slot)))
                .chain(unit.attack_sequences().into_iter().map(|i| (None, Some(i))))
                .chain(morph_sequences.into_iter().map(|i| (None, Some(i))))
                .chain(artifact_sequences.into_iter().map(|i| (None, Some(i))));
            for (slot, seq_idx) in slot_sequences {
                let Some(seq_idx) = seq_idx.filter(|&i| coll.sequence(i).is_some()) else {
                    continue;
                };
                if let Some(slot) = slot {
                    visual.slots[slot.0] = Some(seq_idx);
                }
                if visual.sequences.contains_key(&seq_idx) {
                    continue;
                }
                let seq = coll.sequence(seq_idx).expect("checked above").clone();
                let frames = sequence_frame_visuals_into(
                    unit.animation_collection,
                    &coll,
                    &seq,
                    object_scale,
                    &mut atlas_builder,
                );
                visual
                    .instance_flags
                    .insert(seq_idx, sequence_instance_flags(&coll, seq_idx, &seq));
                visual.sequences.insert(
                    seq_idx,
                    SequenceVisual {
                        object_bounds: object_bounds.world_bounds(
                            unit.animation_collection,
                            seq_idx,
                            seq.bounds.world(),
                        ),
                        sequence: seq,
                        frames,
                    },
                );
            }
            if engine_groups.is_none() {
                collection_cores
                    .entry(unit.animation_collection)
                    .or_insert(unit.collection_ref_tag);
            }
            if let Some(core) = media::CoreRef::of_core(&core_archives, unit.collection_ref_tag) {
                core_tints.entry(unit.collection_ref_tag).or_insert(core);
            }
            death_group_roots.extend(unit.death_groups.iter().flatten().copied());
            if visual.is_empty() {
                warn!(
                    "Unit '{}' has no loadable standing/moving sequence in collection '{}'",
                    arch, unit.animation_collection
                );
            } else {
                unit_visuals.insert(arch, visual);
            }
        }

        let mut corpse_sprites = corpse::load_corpse_sprites(
            small_archive,
            &death_group_roots,
            engine_groups,
            &mut object_bounds,
            &mut get_collection,
            &mut atlas_builder,
        );
        for (arch, visual) in &unit_visuals {
            let Some(&(_, coll_id)) = unit_collections.get(arch) else {
                continue;
            };
            let Some(coll) = get_collection(coll_id) else {
                continue;
            };
            for &index in visual.sequences.keys() {
                let Ok(sequence) = u8::try_from(index) else {
                    continue;
                };
                corpse_sprites.insert_sequence(
                    coll_id,
                    &coll,
                    sequence,
                    &mut object_bounds,
                    &mut atlas_builder,
                );
            }
        }

        let mut connector_visual = None;
        if let Some(conn_id) = connectors.connector_tag
            && !connectors.connectors.is_empty()
        {
            let definition = small_archive
                .find_tag_by_id(FourCC::new(*b"conn"), conn_id)
                .and_then(|e| small_archive.get_tag_data(e).ok())
                .and_then(|d| ConnectorTag::from_bytes(&d).ok());
            match definition {
                Some(definition) => {
                    let coll_id = definition.resolve_collection_tag(small_archive);
                    let seq_idx = definition.sequence_index.max(0) as usize;
                    let frame = get_collection(coll_id).and_then(|coll| {
                        let f = coll.sequence_frame(seq_idx, 0, 0)?;
                        let img = image::RgbaImage::from_raw(
                            f.width.max(1) as u32,
                            f.height.max(1) as u32,
                            sprite_texels(f, coll.palette(), &coll.color_table),
                        )?;
                        let scale = coll.sequence(seq_idx)?.bounds.world_units_per_pixel_fixed();
                        let rect = mandrake_view::connector::instance_rect_vertical(
                            f.offset_y, f.height, scale,
                        );
                        Some((img, (f.offset_x, f.offset_y), rect))
                    });
                    if let Some((img, offset, rect)) = frame {
                        let frame_index = atlas_builder.push_unique_frame(img, offset);
                        connector_visual = Some(ConnectorVisual {
                            definition,
                            rect,
                            frame_index,
                        });
                    } else {
                        warn!(
                            "Connector '{}' collection '{}' sequence {} not found; wires not rendered",
                            conn_id, coll_id, seq_idx
                        );
                    }
                }
                None => warn!("Connector tag '{}' not found in archive", conn_id),
            }
        }

        let mut marker_sprites = BTreeMap::new();
        if let Some(coll) = interface_collection {
            for seq_idx in move_marker::MARKER_SEQUENCES {
                let Some(seq) = coll.sequence(seq_idx as usize) else {
                    warn!("Interface collection: no marker sequence {seq_idx}");
                    continue;
                };
                let Some(f) = seq.bitmap_index(0, 0).and_then(|b| coll.frame(b)) else {
                    continue;
                };
                let rgba = sprite_texels(f, coll.palette(), &coll.color_table);
                let Some(img) =
                    image::RgbaImage::from_raw(f.width.max(1) as u32, f.height.max(1) as u32, rgba)
                else {
                    continue;
                };
                let atlas_index = atlas_builder.push_unique_frame(img, (f.offset_x, f.offset_y));
                marker_sprites.insert(
                    seq_idx,
                    move_marker::MarkerSprite {
                        atlas_index,
                        world_size: object_bitmap_world_size(
                            f,
                            seq,
                            coll.pixels_to_world,
                            selection::OBJECT_SCALE_ONE as u16,
                        ),
                    },
                );
            }
        } else {
            warn!("Interface collection not loaded; no move markers");
        }

        let mut particle_visual = particle_tags(small_archive, large_archive, mesh_tag).and_then(
            |(definition, collection)| {
                let coll = get_collection(collection)?;
                let index = usize::try_from(definition.sequence).ok()?;
                let seq = coll.sequence(index)?.clone();
                let frames = sequence_frame_visuals_into(
                    collection,
                    &coll,
                    &seq,
                    mandrake_view::selection::OBJECT_SCALE_ONE as u16,
                    &mut atlas_builder,
                );
                let flags = sequence_instance_flags(&coll, index, &seq);
                let bounds = seq.bounds.world();
                Some((
                    SequenceVisual {
                        sequence: seq,
                        frames,
                        object_bounds: bounds,
                    },
                    flags,
                    definition.scale,
                    media::CoreRef::of_core(&core_archives, definition.collection_reference)
                        .unwrap_or_default(),
                ))
            },
        );

        let mut local_visuals = Vec::new();
        let mut lightning = lightning_draw::LightningDraw::default();
        let mut mesh_effect_sprites = crate::mesh_effect_sprites::MeshEffectSprites::default();
        let mut non_scenery_only_cores: HashSet<FourCC> = unit_core_ids.values().copied().collect();
        if let Some(groups) = engine_groups {
            let tag = local_projectile_tags(small_archive, large_archive);
            let (media_effect, splashes) =
                ambient_local_sources(small_archive, large_archive, mesh_tag);
            let ambient: Vec<FourCC> = media_effect
                .map(|(s, _)| s)
                .into_iter()
                .chain(splashes)
                .map(|s| s.group)
                .chain(fire_local_groups(&tag, mesh_tag))
                .chain(marker_local_groups(mesh_tag))
                .collect();
            let (_, sources) =
                projectile_local::LocalProjectiles::for_map(groups.catalog(), &ambient, &tag, 0);
            let (draw, lightning_sources) =
                lightning_draw::LightningDraw::for_catalog(groups.catalog(), &tag);
            lightning = draw;
            let (rings, ring_sources) =
                crate::mesh_effect_sprites::MeshEffectSprites::for_catalog(groups.catalog(), &tag);
            mesh_effect_sprites = rings;
            for source in sources
                .into_iter()
                .chain(lightning_sources)
                .chain(ring_sources)
            {
                let Some(coll) = get_collection(source.collection) else {
                    continue;
                };
                non_scenery_only_cores.insert(source.reference);
                permutation_sources.push((source.reference, source.collection));
                if let Some(stain) =
                    corpse::StainSequence::from_collection(&coll, source.stain_sequence as usize)
                        .filter(|_| source.stain_sequence >= 0)
                {
                    corpse_sprites
                        .stains
                        .insert((source.collection, source.stain_sequence), stain);
                }
                let index = usize::from(source.sequence);
                let Some(seq) = coll.sequence(index).cloned() else {
                    continue;
                };
                mesh_effect_sprites.set_timing(
                    (source.reference, source.sequence),
                    seq.frames_per_view,
                    seq.ticks_per_frame,
                );
                let frames = sequence_frame_visuals_into(
                    source.collection,
                    &coll,
                    &seq,
                    mandrake_view::selection::OBJECT_SCALE_ONE as u16,
                    &mut atlas_builder,
                );
                let flags = sequence_instance_flags(&coll, index, &seq);
                let bounds = seq.bounds.world();
                local_visuals.push((
                    source,
                    SequenceVisual {
                        sequence: seq,
                        frames,
                        object_bounds: bounds,
                    },
                    flags,
                ));
            }
            for (&coll_id, &owner) in &groups.catalog().collection_table0 {
                if let mandrake_sim::projectile_groups::CollectionTable0::Core(core_id) = owner {
                    collection_cores.insert(coll_id, core_id);
                    permutation_sources.push((core_id, coll_id));
                }
            }
        }

        let (detail_of, hd_size_ratios) = if hd_sprites && !defer_hd_sprites {
            substitute_hd_sprites(
                small_archive,
                large_archive,
                hd_sprite_packs,
                &mut get_collection,
                &mut atlas_builder,
            )
        } else {
            (BTreeMap::new(), BTreeMap::new())
        };
        let deferred_hd_of = if hd_sprites && defer_hd_sprites {
            prescan_deferred_hd_bitmaps(
                small_archive,
                large_archive,
                hd_sprite_packs,
                &mut get_collection,
                &atlas_builder.atlas_of,
            )
        } else {
            BTreeMap::new()
        };
        if !hd_size_ratios.is_empty() {
            for visual in scenery_visuals.values_mut() {
                apply_hd_size_ratios(&mut visual.frames, &hd_size_ratios);
                if let Some(remains) = visual.remains.as_deref_mut() {
                    apply_hd_size_ratios(&mut remains.frames, &hd_size_ratios);
                }
            }
            for visual in unit_visuals.values_mut() {
                for seq in visual.sequences.values_mut() {
                    apply_hd_size_ratios(&mut seq.frames, &hd_size_ratios);
                }
            }
            for seq in corpse_sprites.sequences.values_mut() {
                apply_hd_size_ratios(&mut seq.frames, &hd_size_ratios);
            }
            if let Some((visual, _, _, _)) = &mut particle_visual {
                apply_hd_size_ratios(&mut visual.frames, &hd_size_ratios);
            }
            for (_, visual, _) in &mut local_visuals {
                apply_hd_size_ratios(&mut visual.frames, &hd_size_ratios);
            }
        }

        let flag_source = team_colours.flags.as_ref().and_then(|f| {
            let core = *scenery_core_ids.get(&f.scenery)?;
            let coll = *scenery_collections.get(&f.scenery)?;
            Some((f, core, coll))
        });
        let flag_scenery: std::collections::BTreeSet<FourCC> = flag_source
            .map(|(_, _, coll)| {
                scenery_collections
                    .iter()
                    .filter(|&(_, &c)| c == coll)
                    .map(|(&scen, _)| scen)
                    .collect()
            })
            .unwrap_or_default();
        if let Some((_, core, _)) = flag_source {
            non_scenery_only_cores.insert(core);
        }
        for scen in &flag_scenery {
            if let Some(&core) = scenery_core_ids.get(scen) {
                non_scenery_only_cores.insert(core);
            }
        }

        let table0_cores: HashSet<FourCC> = collection_cores.values().copied().collect();
        let drawn_permutations: BTreeMap<FourCC, &std::collections::BTreeSet<usize>> = team_colours
            .base_permutations
            .iter()
            .filter_map(|(unit, set)| Some((*unit_core_ids.get(unit)?, set)))
            .collect();
        let scenery_permutations = engine_groups
            .map(|g| {
                scenery_only_core_permutations(
                    g.scenery(),
                    |marker_idx| {
                        mesh_tag
                            .markers
                            .get(marker_idx)
                            .and_then(|m| mesh_tag.palette_tag_for_marker(m))
                    },
                    &scenery_core_ids,
                    &non_scenery_only_cores,
                )
            })
            .unwrap_or_default();
        let mut collected_variants: Vec<CollectedHdVariant> = Vec::new();
        let permuted_atlas = decode_permuted_sprites_into(
            &permutation_sources,
            &|core, p| {
                (p == 0 && table0_cores.contains(&core))
                    || drawn_permutations
                        .get(&core)
                        .map(|s| s.contains(&p))
                        .or_else(|| scenery_permutations.get(&core).map(|s| s.contains(&p)))
                        .unwrap_or(true)
            },
            &core_archives,
            &mut get_collection,
            &detail_of,
            &deferred_hd_of,
            &mut atlas_builder,
            defer_hd_sprites.then_some(&mut collected_variants),
        );

        let flag_atlas = flag_source
            .map(|(tables, core, coll)| {
                decode_flag_tables(
                    tables,
                    core,
                    coll,
                    &core_archives,
                    &mut get_collection,
                    &detail_of,
                    &deferred_hd_of,
                    &mut atlas_builder,
                    defer_hd_sprites.then_some(&mut collected_variants),
                )
            })
            .unwrap_or_default();

        let unit_sprites =
            collect_unit_sprites(&unit_visuals, &unit_collections, &corpse_sprites.sequences);
        let team_sources = team_unit_sprites(
            team_colours,
            &unit_collections,
            &unit_sprites,
            &core_archives,
            &mut get_collection,
            &detail_of,
            &atlas_builder.atlas_of,
        );
        let team_rows: std::collections::BTreeSet<(FourCC, i16)> =
            team_colours.monsters.values().copied().collect();
        let images_before = atlas_builder.images.len();
        let team_atlas = decode_team_rows_variants(
            team_colours,
            &team_sources,
            team_rows.iter().copied(),
            &deferred_hd_of,
            &mut atlas_builder,
            defer_hd_sprites.then_some(&mut collected_variants),
        );
        info!(
            "Team colours: {} unique sprite images for {} (unit, player, base) draws of {} rows",
            atlas_builder.images.len() - images_before,
            team_atlas.len(),
            team_colours.rows.len()
        );

        let hd_plan = if hd_sprites && defer_hd_sprites {
            Some(collect_deferred_hd_plan(
                device,
                small_archive,
                large_archive,
                hd_sprite_packs,
                &mut get_collection,
                &atlas_builder.atlas_of,
                &scenery_visuals,
                &scenery_collections,
                &unit_collections,
                &collected_variants,
            ))
        } else {
            None
        };

        if let Some(progress) = progress {
            progress.set_fraction(76);
        }
        let unique_image_count = atlas_builder.images.len();
        let atlas =
            atlas_builder.build_atlas_with_progress(device, queue, layout, &mut |done, total| {
                if let Some(progress) = progress {
                    let frac = if total == 0 {
                        244
                    } else {
                        76 + ((done as u64 * (244 - 76)) / total as u64) as u16
                    };
                    progress.set_fraction(frac);
                }
            });
        let mut local_projectile_sprites = projectile_local::LocalSprites::default();
        for (source, visual, flags) in &local_visuals {
            let frames = visual.frames.len().max(1);
            local_projectile_sprites.add(
                (source.reference, source.sequence),
                visual,
                source.core,
                frame_flags(flags, frames),
                |index| atlas_anchor(&atlas, index),
            );
        }
        let particle_sprites = particle_visual.map(|(visual, flags, scale, core)| {
            let frames = visual.frames.len().max(1);
            particles::ParticleSprites::new(
                &visual,
                frame_flags(&flags, frames),
                scale,
                core,
                |index| atlas_anchor(&atlas, index),
            )
        });
        info!(
            "Loaded real game sprite atlas: {}x{}x{} px, {} unique images, {} frames ({} scenery archetypes, {} unit archetypes)",
            atlas.width,
            atlas.height,
            atlas.layers,
            unique_image_count,
            atlas.frame_count(),
            scenery_visuals.len(),
            unit_visuals.len()
        );

        let velocity_aligned_unit_sequences =
            collect_velocity_aligned_unit_sequences(&unit_visuals);
        let permuted_cores: FxHashSet<FourCC> = permuted_atlas.keys().map(|&(c, _, _)| c).collect();

        let mgr = Self {
            atlas,
            scenery_visuals,
            scenery_objects: scenery::SceneryObjects::default(),
            dynamic_scenery: std::cell::RefCell::new(None),
            drawn_world_cache: std::cell::RefCell::new(None),
            unit_visuals,
            velocity_aligned_unit_sequences,
            connector_visual,
            interface_colors: None,
            scenery_cores: scenery_cores.into_iter().collect(),
            unit_cores: unit_cores.into_iter().collect(),
            unit_media: Default::default(),
            placed_monster_flags: placed_monster_flags(mesh_tag),
            permuted_atlas: permuted_atlas.into_iter().collect(),
            permuted_cores,
            team_atlas: team_atlas.into_iter().collect(),
            team_rows: team_rows.into_iter().collect(),
            flag_atlas: flag_atlas.into_iter().collect(),
            flag_core: flag_source.map(|(_, core, _)| core),
            flag_scenery: flag_scenery.into_iter().collect(),
            team_cache: TeamSpriteCache {
                sources: team_sources,
                ..Default::default()
            },
            scenery_core_ids: scenery_core_ids.into_iter().collect(),
            unit_core_ids: unit_core_ids.into_iter().collect(),
            collection_cores: collection_cores.into_iter().collect(),
            core_tints: core_tints.into_iter().collect(),
            corpse_sprites,
            particle_sprites,
            local_projectile_sprites,
            lightning,
            mesh_effect_sprites,
            projfx_log: None,
            marker_sprites: marker_sprites.into_iter().collect(),
        };
        (mgr, hd_plan)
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

fn collect_velocity_aligned_unit_sequences(
    unit_visuals: &BTreeMap<FourCC, UnitSpriteVisual>,
) -> FxHashSet<(FourCC, u8)> {
    let mut set = FxHashSet::default();
    for (&arch, visual) in unit_visuals {
        for (&seq, flags) in &visual.instance_flags {
            if let Ok(seq_u8) = u8::try_from(seq)
                && flags
                    .iter()
                    .any(|&f| f & mandrake_tag::collection::INSTANCE_FLAG_VELOCITY_ALIGNED != 0)
            {
                set.insert((arch, seq_u8));
            }
        }
    }
    set
}

pub(crate) fn sequence_instance_flags(
    coll: &CollectionTag,
    sequence_index: usize,
    seq: &mandrake_tag::CollectionSequence,
) -> Vec<u32> {
    (0..usize::from(seq.num_views))
        .flat_map(|v| (0..usize::from(seq.frames_per_view)).map(move |f| (v, f)))
        .map(|(v, f)| coll.instance_flags(sequence_index, v, f))
        .collect()
}

pub(crate) fn atlas_anchor(atlas: &mandrake_render::TextureAtlas, index: usize) -> [f32; 2] {
    atlas
        .create_instance_with_world_size(index, [0.0; 3], [1.0; 2], false)
        .map_or([0.0; 2], |i| i.anchor)
}

pub(crate) fn frame_flags(flags: &[u32], frames: usize) -> impl Fn(usize, usize) -> u32 + '_ {
    move |view, frame| flags.get(view * frames + frame).copied().unwrap_or(0)
}

fn hd_registration_offset(
    bound: &BoundDetailCollection,
    bitmap_idx: usize,
    f: &mandrake_tag::BitmapFrame,
    hd_w: u16,
    hd_h: u16,
) -> (i16, i16) {
    if let Some(bref) = bound.bitmap_ref(bitmap_idx) {
        return bref.hd_registration_point(f.offset_x, f.offset_y, f.width, f.height, hd_w, hd_h);
    }
    let ox = (f64::from(f.offset_x) * f64::from(hd_w) / f64::from(f.width.max(1))).round() as i16;
    let oy = (f64::from(f.offset_y) * f64::from(hd_h) / f64::from(f.height.max(1))).round() as i16;
    (ox, oy)
}

fn apply_hd_size_ratios(frames: &mut [FrameVisual], ratios: &BTreeMap<usize, [f32; 2]>) {
    for frame in frames {
        for view in frame.views.iter_mut().flatten() {
            if let Some(&[rx, ry]) = ratios.get(&view.atlas_index) {
                view.world_size[0] *= rx;
                view.world_size[1] *= ry;
            }
        }
    }
}

pub(crate) fn find_detail_collection(
    small_archive: &TagArchive,
    large_archive: Option<&TagArchive>,
    hd_sprite_packs: &[Arc<TagArchive>],
    coll_id: FourCC,
    coll: &CollectionTag,
) -> Option<Arc<BoundDetailCollection>> {
    let d256 = FourCC::new(*b"d256");
    let mut candidates = Vec::new();
    for archive in hd_sprite_packs
        .iter()
        .map(Arc::as_ref)
        .chain(std::iter::once(small_archive))
        .chain(large_archive)
    {
        for entry in archive.find_tags_by_subgroup(d256, coll_id) {
            if let Ok(bytes) = archive.get_tag_data(entry)
                && let Ok(detail) = DetailCollection::from_bytes(&bytes)
            {
                candidates.push(detail);
            }
        }
    }
    if candidates.is_empty() {
        return None;
    }
    let c_bytes =
        crate::map_load::find_tag_data(small_archive, large_archive, *b".256", coll_id, true)?;
    BoundDetailCollection::bind_many(&candidates, coll, &c_bytes).map(Arc::new)
}

#[derive(Clone, Debug)]
struct ArcSliceKey<T>(Arc<[T]>);

impl<T> PartialEq for ArcSliceKey<T> {
    fn eq(&self, other: &Self) -> bool {
        if self.0.is_empty() && other.0.is_empty() {
            true
        } else {
            Arc::ptr_eq(&self.0, &other.0)
        }
    }
}

impl<T> Eq for ArcSliceKey<T> {}

impl<T> std::hash::Hash for ArcSliceKey<T> {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        if self.0.is_empty() {
            0usize.hash(state);
        } else {
            (self.0.as_ptr() as usize).hash(state);
            self.0.len().hash(state);
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct BitmapPixelKey {
    coll_id: FourCC,
    pixels: ArcSliceKey<u8>,
    wide_pixels: ArcSliceKey<u16>,
    width: u16,
    height: u16,
    flags: u16,
}

impl BitmapPixelKey {
    fn of(coll_id: FourCC, f: &mandrake_tag::BitmapFrame) -> Self {
        Self {
            coll_id,
            pixels: ArcSliceKey(Arc::clone(&f.pixels)),
            wide_pixels: ArcSliceKey(Arc::clone(&f.wide_pixels)),
            width: f.width,
            height: f.height,
            flags: f.flags,
        }
    }
}

type PaletteMask = [u64; 4];

fn used_palette_mask(f: &mandrake_tag::BitmapFrame) -> PaletteMask {
    let mut mask = [0u64; 4];
    let total = usize::from(f.width) * usize::from(f.height);
    for &px in f.pixels.iter().take(total) {
        if px != 0 {
            mask[usize::from(px >> 6)] |= 1u64 << (px & 63);
        }
    }
    mask
}

fn palette_entry(palette: &[[u8; 4]], idx: usize) -> [u8; 4] {
    let b = idx as u8;
    palette.get(idx).copied().unwrap_or([b, b, b, 255])
}

fn palette_diff_mask(a: &[[u8; 4]], b: &[[u8; 4]]) -> PaletteMask {
    let mut mask = [0u64; 4];
    for i in 1..256 {
        if palette_entry(a, i) != palette_entry(b, i) {
            mask[i >> 6] |= 1u64 << (i & 63);
        }
    }
    mask
}

fn masks_disjoint(a: PaletteMask, b: PaletteMask) -> bool {
    (a[0] & b[0]) | (a[1] & b[1]) | (a[2] & b[2]) | (a[3] & b[3]) == 0
}

fn effective_palette_colors(palette: &[[u8; 4]], mask: PaletteMask) -> Box<[[u8; 4]]> {
    let count: usize = mask.iter().map(|w| w.count_ones() as usize).sum();
    let mut colors = Vec::with_capacity(count);
    for (chunk, &word) in mask.iter().enumerate() {
        let mut w = word;
        let base = chunk << 6;
        while w != 0 {
            let bit = w.trailing_zeros() as usize;
            colors.push(palette_entry(palette, base + bit));
            w &= w - 1;
        }
    }
    colors.into_boxed_slice()
}

fn scenery_only_core_permutations(
    scenery: &[mandrake_sim::engine_rng::EngineScenery],
    marker_scen_tag: impl Fn(usize) -> Option<FourCC>,
    scenery_core_ids: &BTreeMap<FourCC, FourCC>,
    non_scenery_only_cores: &HashSet<FourCC>,
) -> BTreeMap<FourCC, std::collections::BTreeSet<usize>> {
    if scenery.is_empty() {
        return BTreeMap::new();
    }
    let mut allowed: BTreeMap<FourCC, std::collections::BTreeSet<usize>> = scenery_core_ids
        .values()
        .copied()
        .filter(|core| !non_scenery_only_cores.contains(core))
        .map(|core| (core, std::collections::BTreeSet::new()))
        .collect();
    if allowed.is_empty() {
        return allowed;
    }
    for s in scenery {
        if s.deleted {
            continue;
        }
        let Some(scen_tag) = marker_scen_tag(s.marker) else {
            continue;
        };
        let Some(&core_id) = scenery_core_ids.get(&scen_tag) else {
            continue;
        };
        if let Some(set) = allowed.get_mut(&core_id)
            && let Ok(p) = usize::try_from(s.object.permutation)
        {
            set.insert(p);
        }
    }
    allowed
}

fn normalized_hd_target_colors(
    target_colors: &[[u16; 4]],
    hue_change_count: usize,
) -> Arc<[[u16; 4]]> {
    let limit = target_colors.len().min(hue_change_count).min(8);
    let mut out = Vec::with_capacity(limit);
    for &c in &target_colors[..limit] {
        if c[3] & 4 != 0 {
            out.push([0, 0, 0, 4]);
        } else {
            out.push([c[0], c[1], c[2], c[3] & 1]);
        }
    }
    while matches!(out.last(), Some(&[0, 0, 0, 4])) {
        out.pop();
    }
    Arc::from(out)
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum PaletteImageKey {
    Indexed {
        pixel: BitmapPixelKey,
        colors: Box<[[u8; 4]]>,
    },
    Wide {
        pixel: BitmapPixelKey,
        palette: Arc<[[u8; 4]]>,
    },
    Hd {
        coll_id: FourCC,
        bitmap: usize,
        target_colors: Arc<[[u16; 4]]>,
    },
}

#[derive(Default)]
pub(crate) struct SpriteAtlasBuilder {
    pub(crate) images: Vec<image::RgbaImage>,
    pub(crate) frame_refs: Vec<AtlasFrameRef>,
    base_pixel_images: HashMap<BitmapPixelKey, usize>,
    pixel_used_masks: HashMap<BitmapPixelKey, PaletteMask>,
    palette_images: HashMap<PaletteImageKey, usize>,
    deferred_hd_frames: HashMap<PaletteImageKey, usize>,
    frame_by_image_offset: HashMap<(usize, i16, i16), usize>,
    pub(crate) atlas_of: BTreeMap<(FourCC, usize), usize>,
}

impl SpriteAtlasBuilder {
    fn used_mask_for(
        &mut self,
        pixel_key: &BitmapPixelKey,
        f: &mandrake_tag::BitmapFrame,
    ) -> PaletteMask {
        if let Some(&mask) = self.pixel_used_masks.get(pixel_key) {
            return mask;
        }
        let mask = used_palette_mask(f);
        self.pixel_used_masks.insert(pixel_key.clone(), mask);
        mask
    }

    fn intern_frame(&mut self, image_index: usize, offset_x: i16, offset_y: i16) -> usize {
        if let Some(&frame_idx) = self
            .frame_by_image_offset
            .get(&(image_index, offset_x, offset_y))
        {
            return frame_idx;
        }
        let frame_idx = self.frame_refs.len();
        self.frame_refs.push(AtlasFrameRef {
            image_index,
            offset_x,
            offset_y,
        });
        self.frame_by_image_offset
            .insert((image_index, offset_x, offset_y), frame_idx);
        frame_idx
    }

    fn intern_deferred_hd_frame(
        &mut self,
        hd_key: PaletteImageKey,
        image_index: usize,
        offset_x: i16,
        offset_y: i16,
    ) -> usize {
        if let Some(&existing) = self.deferred_hd_frames.get(&hd_key) {
            return existing;
        }
        let frame_idx = self.frame_refs.len();
        self.frame_refs.push(AtlasFrameRef {
            image_index,
            offset_x,
            offset_y,
        });
        self.deferred_hd_frames.insert(hd_key, frame_idx);
        frame_idx
    }

    pub(crate) fn push_unique_frame(&mut self, img: image::RgbaImage, offset: (i16, i16)) -> usize {
        let image_index = self.images.len();
        self.images.push(img);
        let frame_idx = self.frame_refs.len();
        self.frame_refs.push(AtlasFrameRef {
            image_index,
            offset_x: offset.0,
            offset_y: offset.1,
        });
        frame_idx
    }

    fn upload_base(
        &mut self,
        coll_id: FourCC,
        coll: &CollectionTag,
        bitmap_idx: usize,
        f: &mandrake_tag::BitmapFrame,
    ) -> Option<usize> {
        if let Some(&atlas_idx) = self.atlas_of.get(&(coll_id, bitmap_idx)) {
            return Some(atlas_idx);
        }
        let pixel_key = BitmapPixelKey::of(coll_id, f);
        let image_index = match self.base_pixel_images.get(&pixel_key) {
            Some(&img_idx) => img_idx,
            None => {
                let rgba = sprite_texels(f, coll.palette(), &coll.color_table);
                let img = image::RgbaImage::from_raw(
                    f.width.max(1) as u32,
                    f.height.max(1) as u32,
                    rgba,
                )?;
                let img_idx = self.images.len();
                self.images.push(img);
                self.base_pixel_images.insert(pixel_key, img_idx);
                img_idx
            }
        };
        let atlas_idx = self.intern_frame(image_index, f.offset_x, f.offset_y);
        self.atlas_of.insert((coll_id, bitmap_idx), atlas_idx);
        Some(atlas_idx)
    }

    #[cfg(test)]
    fn decode_paletted(
        &mut self,
        coll_id: FourCC,
        coll: &CollectionTag,
        detail: Option<&BoundDetailCollection>,
        bitmaps: &[(usize, usize)],
        palette: &[[u8; 4]],
        target_colors: &[[u16; 4]],
    ) -> Vec<(usize, usize)> {
        let group = PalettedGroup {
            tag: (),
            coll_id,
            coll,
            detail,
            deferred_hd_bitmaps: None,
            bitmaps,
            palette: Cow::Borrowed(palette),
            target_colors: Cow::Borrowed(target_colors),
        };
        self.decode_paletted_groups(&[group])
            .into_iter()
            .map(|((), base, frame_idx)| (base, frame_idx))
            .collect()
    }

    fn decode_paletted_groups<Tag: Copy>(
        &mut self,
        groups: &[PalettedGroup<'_, Tag>],
    ) -> Vec<(Tag, usize, usize)> {
        let mut pending_jobs: HashMap<PaletteImageKey, usize> = HashMap::new();
        let mut jobs: Vec<PalettedDecodeJob<'_>> = Vec::new();
        let mut steps: Vec<PalettedPlanStep<'_, Tag>> = Vec::new();

        for group in groups {
            let palette = group.palette.as_ref();
            let target_colors = group.target_colors.as_ref();
            let has_active_hue = target_colors.iter().any(|c| c[3] & 4 == 0);
            let has_deferred_hd = group
                .deferred_hd_bitmaps
                .is_some_and(|m| m.iter().any(|&b| b));
            if palette == group.coll.palette.as_slice()
                && !((group.detail.is_some() || has_deferred_hd) && has_active_hue)
            {
                continue;
            }
            let base_diff = palette_diff_mask(palette, group.coll.palette());
            let palette_key: Arc<[[u8; 4]]> = Arc::from(palette);
            let hd_target_colors = (group.detail.is_some() || (has_deferred_hd && has_active_hue))
                .then(|| normalized_hd_target_colors(target_colors, group.coll.hue_changes.len()));

            for &(bitmap, base) in group.bitmaps {
                let Some(f) = group
                    .coll
                    .frame(bitmap)
                    .filter(|f| f.flags & mandrake_tag::BITMAP_FLAG_RAW_COLOR_TABLE == 0)
                else {
                    continue;
                };
                let hd_detail = group.detail.filter(|d| d.has_bitmap(bitmap));
                if let (Some(d), Some(hd_colors)) = (hd_detail, hd_target_colors.as_ref()) {
                    let key = PaletteImageKey::Hd {
                        coll_id: group.coll_id,
                        bitmap,
                        target_colors: Arc::clone(hd_colors),
                    };
                    if let Some(&img_idx) = self.palette_images.get(&key) {
                        let img = &self.images[img_idx];
                        let offset = hd_registration_offset(
                            d,
                            bitmap,
                            f,
                            img.width() as u16,
                            img.height() as u16,
                        );
                        steps.push(PalettedPlanStep::Cached {
                            tag: group.tag,
                            base,
                            image_index: img_idx,
                            offset,
                        });
                    } else {
                        let job_index = match pending_jobs.get(&key) {
                            Some(&idx) => idx,
                            None => {
                                let idx = jobs.len();
                                pending_jobs.insert(key.clone(), idx);
                                jobs.push(PalettedDecodeJob::Hd {
                                    key,
                                    detail: d,
                                    coll: group.coll,
                                    bitmap,
                                    target_colors,
                                });
                                idx
                            }
                        };
                        steps.push(PalettedPlanStep::HdJob {
                            tag: group.tag,
                            base,
                            job_index,
                            coll_id: group.coll_id,
                            coll: group.coll,
                            detail: d,
                            bitmap,
                            frame: f,
                            palette,
                            palette_key: Arc::clone(&palette_key),
                            base_diff,
                        });
                    }
                    continue;
                }

                let is_deferred_hd_variant = group.detail.is_none()
                    && has_active_hue
                    && group
                        .deferred_hd_bitmaps
                        .and_then(|m| m.get(bitmap).copied())
                        .unwrap_or(false);
                if is_deferred_hd_variant && let Some(hd_colors) = hd_target_colors.as_ref() {
                    let hd_key = PaletteImageKey::Hd {
                        coll_id: group.coll_id,
                        bitmap,
                        target_colors: Arc::clone(hd_colors),
                    };
                    if let Some(&frame_idx) = self.deferred_hd_frames.get(&hd_key) {
                        steps.push(PalettedPlanStep::DeferredHdCachedFrame {
                            tag: group.tag,
                            base,
                            frame_idx,
                        });
                        continue;
                    }
                    let pixel_key = BitmapPixelKey::of(group.coll_id, f);
                    let offset = (f.offset_x, f.offset_y);
                    if !f.wide_pixels.is_empty() {
                        let key = PaletteImageKey::Wide {
                            pixel: pixel_key,
                            palette: Arc::clone(&palette_key),
                        };
                        if let Some(&img_idx) = self.palette_images.get(&key) {
                            steps.push(PalettedPlanStep::DeferredHdCachedImage {
                                tag: group.tag,
                                base,
                                hd_key,
                                image_index: img_idx,
                                offset,
                            });
                        } else {
                            let job_index = match pending_jobs.get(&key) {
                                Some(&idx) => idx,
                                None => {
                                    let idx = jobs.len();
                                    pending_jobs.insert(key.clone(), idx);
                                    jobs.push(PalettedDecodeJob::Standard {
                                        key,
                                        frame: f,
                                        palette,
                                        color_table: &group.coll.color_table,
                                    });
                                    idx
                                }
                            };
                            steps.push(PalettedPlanStep::DeferredHdStandardJob {
                                tag: group.tag,
                                base,
                                hd_key,
                                job_index,
                                offset,
                            });
                        }
                        continue;
                    }

                    let used_mask = self.used_mask_for(&pixel_key, f);
                    if masks_disjoint(used_mask, base_diff)
                        && let Some(img_idx) = self
                            .base_pixel_images
                            .get(&pixel_key)
                            .copied()
                            .or_else(|| self.frame_refs.get(base).map(|r| r.image_index))
                    {
                        steps.push(PalettedPlanStep::DeferredHdCachedImage {
                            tag: group.tag,
                            base,
                            hd_key,
                            image_index: img_idx,
                            offset,
                        });
                        continue;
                    }

                    let key = PaletteImageKey::Indexed {
                        pixel: pixel_key,
                        colors: effective_palette_colors(palette, used_mask),
                    };
                    if let Some(&img_idx) = self.palette_images.get(&key) {
                        steps.push(PalettedPlanStep::DeferredHdCachedImage {
                            tag: group.tag,
                            base,
                            hd_key,
                            image_index: img_idx,
                            offset,
                        });
                    } else {
                        let job_index = match pending_jobs.get(&key) {
                            Some(&idx) => idx,
                            None => {
                                let idx = jobs.len();
                                pending_jobs.insert(key.clone(), idx);
                                jobs.push(PalettedDecodeJob::Standard {
                                    key,
                                    frame: f,
                                    palette,
                                    color_table: &group.coll.color_table,
                                });
                                idx
                            }
                        };
                        steps.push(PalettedPlanStep::DeferredHdStandardJob {
                            tag: group.tag,
                            base,
                            hd_key,
                            job_index,
                            offset,
                        });
                    }
                    continue;
                }

                let pixel_key = BitmapPixelKey::of(group.coll_id, f);
                if !f.wide_pixels.is_empty() {
                    let key = PaletteImageKey::Wide {
                        pixel: pixel_key,
                        palette: Arc::clone(&palette_key),
                    };
                    if let Some(&img_idx) = self.palette_images.get(&key) {
                        steps.push(PalettedPlanStep::Cached {
                            tag: group.tag,
                            base,
                            image_index: img_idx,
                            offset: (f.offset_x, f.offset_y),
                        });
                    } else {
                        let job_index = match pending_jobs.get(&key) {
                            Some(&idx) => idx,
                            None => {
                                let idx = jobs.len();
                                pending_jobs.insert(key.clone(), idx);
                                jobs.push(PalettedDecodeJob::Standard {
                                    key,
                                    frame: f,
                                    palette,
                                    color_table: &group.coll.color_table,
                                });
                                idx
                            }
                        };
                        steps.push(PalettedPlanStep::StandardJob {
                            tag: group.tag,
                            base,
                            job_index,
                            offset: (f.offset_x, f.offset_y),
                        });
                    }
                    continue;
                }

                let used_mask = self.used_mask_for(&pixel_key, f);
                if masks_disjoint(used_mask, base_diff) {
                    if let Some(&img_idx) = self.base_pixel_images.get(&pixel_key) {
                        steps.push(PalettedPlanStep::Cached {
                            tag: group.tag,
                            base,
                            image_index: img_idx,
                            offset: (f.offset_x, f.offset_y),
                        });
                    }
                    continue;
                }

                let key = PaletteImageKey::Indexed {
                    pixel: pixel_key,
                    colors: effective_palette_colors(palette, used_mask),
                };
                if let Some(&img_idx) = self.palette_images.get(&key) {
                    steps.push(PalettedPlanStep::Cached {
                        tag: group.tag,
                        base,
                        image_index: img_idx,
                        offset: (f.offset_x, f.offset_y),
                    });
                } else {
                    let job_index = match pending_jobs.get(&key) {
                        Some(&idx) => idx,
                        None => {
                            let idx = jobs.len();
                            pending_jobs.insert(key.clone(), idx);
                            jobs.push(PalettedDecodeJob::Standard {
                                key,
                                frame: f,
                                palette,
                                color_table: &group.coll.color_table,
                            });
                            idx
                        }
                    };
                    steps.push(PalettedPlanStep::StandardJob {
                        tag: group.tag,
                        base,
                        job_index,
                        offset: (f.offset_x, f.offset_y),
                    });
                }
            }
        }

        let mut decoded = map_decode_jobs(&jobs, 8, PARALLEL_DECODE_MIN_ITEMS, |job| match job {
            PalettedDecodeJob::Hd {
                detail,
                coll,
                bitmap,
                target_colors,
                ..
            } => detail
                .decode_for_bitmap(*bitmap, &coll.hue_changes, Some(*target_colors))
                .and_then(|hd| {
                    image::RgbaImage::from_raw(u32::from(hd.width), u32::from(hd.height), hd.rgba)
                }),
            PalettedDecodeJob::Standard {
                frame,
                palette,
                color_table,
                ..
            } => image::RgbaImage::from_raw(
                frame.width.max(1) as u32,
                frame.height.max(1) as u32,
                sprite_texels(frame, palette, color_table),
            ),
        });
        let mut job_keys: Vec<Option<PaletteImageKey>> = jobs
            .into_iter()
            .map(|job| match job {
                PalettedDecodeJob::Hd { key, .. } | PalettedDecodeJob::Standard { key, .. } => {
                    Some(key)
                }
            })
            .collect();
        let mut committed_job_image: Vec<Option<usize>> = vec![None; decoded.len()];

        let mut out = Vec::with_capacity(steps.len());
        for step in steps {
            match step {
                PalettedPlanStep::Cached {
                    tag,
                    base,
                    image_index,
                    offset,
                } => {
                    let frame_idx = self.intern_frame(image_index, offset.0, offset.1);
                    out.push((tag, base, frame_idx));
                }
                PalettedPlanStep::HdJob {
                    tag,
                    base,
                    job_index,
                    coll_id,
                    coll,
                    detail,
                    bitmap,
                    frame,
                    palette,
                    palette_key,
                    base_diff,
                } => {
                    if let Some(img_idx) = committed_job_image[job_index] {
                        let img = &self.images[img_idx];
                        let off = hd_registration_offset(
                            detail,
                            bitmap,
                            frame,
                            img.width() as u16,
                            img.height() as u16,
                        );
                        let frame_idx = self.intern_frame(img_idx, off.0, off.1);
                        out.push((tag, base, frame_idx));
                    } else if let Some(img) = decoded[job_index].take() {
                        let off = hd_registration_offset(
                            detail,
                            bitmap,
                            frame,
                            img.width() as u16,
                            img.height() as u16,
                        );
                        let img_idx = self.images.len();
                        self.images.push(img);
                        if let Some(key) = job_keys[job_index].take() {
                            self.palette_images.insert(key, img_idx);
                        }
                        committed_job_image[job_index] = Some(img_idx);
                        let frame_idx = self.intern_frame(img_idx, off.0, off.1);
                        out.push((tag, base, frame_idx));
                    } else if let Some(img_idx) = self.decode_standard_paletted_image(
                        coll_id,
                        coll,
                        frame,
                        palette,
                        &palette_key,
                        base_diff,
                    ) {
                        let frame_idx = self.intern_frame(img_idx, frame.offset_x, frame.offset_y);
                        out.push((tag, base, frame_idx));
                    }
                }
                PalettedPlanStep::StandardJob {
                    tag,
                    base,
                    job_index,
                    offset,
                } => {
                    let img_idx = if let Some(idx) = committed_job_image[job_index] {
                        idx
                    } else if let Some(img) = decoded[job_index].take() {
                        let key = job_keys[job_index].take();
                        let existing = key
                            .as_ref()
                            .and_then(|k| self.palette_images.get(k).copied());
                        let idx = match existing {
                            Some(idx) => idx,
                            None => {
                                let idx = self.images.len();
                                self.images.push(img);
                                if let Some(k) = key {
                                    self.palette_images.insert(k, idx);
                                }
                                idx
                            }
                        };
                        committed_job_image[job_index] = Some(idx);
                        idx
                    } else {
                        continue;
                    };
                    let frame_idx = self.intern_frame(img_idx, offset.0, offset.1);
                    out.push((tag, base, frame_idx));
                }
                PalettedPlanStep::DeferredHdCachedFrame {
                    tag,
                    base,
                    frame_idx,
                } => {
                    out.push((tag, base, frame_idx));
                }
                PalettedPlanStep::DeferredHdCachedImage {
                    tag,
                    base,
                    hd_key,
                    image_index,
                    offset,
                } => {
                    let frame_idx =
                        self.intern_deferred_hd_frame(hd_key, image_index, offset.0, offset.1);
                    out.push((tag, base, frame_idx));
                }
                PalettedPlanStep::DeferredHdStandardJob {
                    tag,
                    base,
                    hd_key,
                    job_index,
                    offset,
                } => {
                    let img_idx = if let Some(idx) = committed_job_image[job_index] {
                        idx
                    } else if let Some(img) = decoded[job_index].take() {
                        let key = job_keys[job_index].take();
                        let existing = key
                            .as_ref()
                            .and_then(|k| self.palette_images.get(k).copied());
                        let idx = match existing {
                            Some(idx) => idx,
                            None => {
                                let idx = self.images.len();
                                self.images.push(img);
                                if let Some(k) = key {
                                    self.palette_images.insert(k, idx);
                                }
                                idx
                            }
                        };
                        committed_job_image[job_index] = Some(idx);
                        idx
                    } else {
                        continue;
                    };
                    let frame_idx =
                        self.intern_deferred_hd_frame(hd_key, img_idx, offset.0, offset.1);
                    out.push((tag, base, frame_idx));
                }
            }
        }
        out
    }

    fn decode_standard_paletted_image(
        &mut self,
        coll_id: FourCC,
        coll: &CollectionTag,
        f: &mandrake_tag::BitmapFrame,
        palette: &[[u8; 4]],
        palette_key: &Arc<[[u8; 4]]>,
        base_diff: PaletteMask,
    ) -> Option<usize> {
        let pixel_key = BitmapPixelKey::of(coll_id, f);
        if !f.wide_pixels.is_empty() {
            let key = PaletteImageKey::Wide {
                pixel: pixel_key,
                palette: Arc::clone(palette_key),
            };
            if let Some(&img_idx) = self.palette_images.get(&key) {
                return Some(img_idx);
            }
            let img = image::RgbaImage::from_raw(
                f.width.max(1) as u32,
                f.height.max(1) as u32,
                sprite_texels(f, palette, &coll.color_table),
            )?;
            let img_idx = self.images.len();
            self.images.push(img);
            self.palette_images.insert(key, img_idx);
            return Some(img_idx);
        }

        let used_mask = self.used_mask_for(&pixel_key, f);
        if masks_disjoint(used_mask, base_diff) {
            return self.base_pixel_images.get(&pixel_key).copied();
        }

        let key = PaletteImageKey::Indexed {
            pixel: pixel_key,
            colors: effective_palette_colors(palette, used_mask),
        };
        if let Some(&img_idx) = self.palette_images.get(&key) {
            return Some(img_idx);
        }
        let img = image::RgbaImage::from_raw(
            f.width.max(1) as u32,
            f.height.max(1) as u32,
            sprite_texels(f, palette, &coll.color_table),
        )?;
        let img_idx = self.images.len();
        self.images.push(img);
        self.palette_images.insert(key, img_idx);
        Some(img_idx)
    }

    pub(crate) fn build_atlas(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        layout: &wgpu::BindGroupLayout,
    ) -> TextureAtlas {
        create_atlas_from_shared_images(device, queue, layout, &self.images, &self.frame_refs)
    }

    pub(crate) fn build_atlas_with_progress(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        layout: &wgpu::BindGroupLayout,
        on_progress: &mut dyn FnMut(usize, usize),
    ) -> TextureAtlas {
        mandrake_render::billboard::create_atlas_from_shared_images_with_progress(
            device,
            queue,
            layout,
            &self.images,
            &self.frame_refs,
            on_progress,
        )
    }
}

const PARALLEL_DECODE_MIN_ITEMS: usize = 16;

fn map_decode_jobs<T, R, F>(items: &[T], batch_size: usize, min_parallel: usize, f: F) -> Vec<R>
where
    T: Sync,
    R: Send,
    F: Fn(&T) -> R + Sync,
{
    if items.is_empty() {
        return Vec::new();
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        let threads = std::thread::available_parallelism().map_or(1, usize::from);
        if threads > 1 && items.len() >= min_parallel.max(2) {
            let workers = threads.min(items.len());
            let step = batch_size.max(1);
            let next = std::sync::atomic::AtomicUsize::new(0);
            let mut slots: Vec<Option<R>> = (0..items.len()).map(|_| None).collect();
            let buckets: Vec<Vec<(usize, R)>> = std::thread::scope(|scope| {
                let mut handles = Vec::with_capacity(workers - 1);
                for _ in 1..workers {
                    let next = &next;
                    let f = &f;
                    handles.push(scope.spawn(move || {
                        let mut local = Vec::new();
                        loop {
                            let start = next.fetch_add(step, std::sync::atomic::Ordering::Relaxed);
                            if start >= items.len() {
                                break;
                            }
                            let end = (start + step).min(items.len());
                            for (idx, item) in items[start..end].iter().enumerate() {
                                local.push((start + idx, f(item)));
                            }
                        }
                        local
                    }));
                }
                let mut local = Vec::new();
                loop {
                    let start = next.fetch_add(step, std::sync::atomic::Ordering::Relaxed);
                    if start >= items.len() {
                        break;
                    }
                    let end = (start + step).min(items.len());
                    for (idx, item) in items[start..end].iter().enumerate() {
                        local.push((start + idx, f(item)));
                    }
                }
                let mut all = Vec::with_capacity(workers);
                all.push(local);
                for h in handles {
                    all.push(h.join().expect("sprite decode worker panicked"));
                }
                all
            });
            for bucket in buckets {
                for (idx, val) in bucket {
                    slots[idx] = Some(val);
                }
            }
            return slots
                .into_iter()
                .map(|v| v.expect("every decode job produces an output"))
                .collect();
        }
    }
    let _ = (batch_size, min_parallel);
    items.iter().map(f).collect()
}

struct PalettedGroup<'a, Tag> {
    tag: Tag,
    coll_id: FourCC,
    coll: &'a CollectionTag,
    detail: Option<&'a BoundDetailCollection>,
    deferred_hd_bitmaps: Option<&'a [bool]>,
    bitmaps: &'a [(usize, usize)],
    palette: Cow<'a, [[u8; 4]]>,
    target_colors: Cow<'a, [[u16; 4]]>,
}

enum PalettedDecodeJob<'a> {
    Hd {
        key: PaletteImageKey,
        detail: &'a BoundDetailCollection,
        coll: &'a CollectionTag,
        bitmap: usize,
        target_colors: &'a [[u16; 4]],
    },
    Standard {
        key: PaletteImageKey,
        frame: &'a mandrake_tag::BitmapFrame,
        palette: &'a [[u8; 4]],
        color_table: &'a [[u16; 4]],
    },
}

enum PalettedPlanStep<'a, Tag> {
    Cached {
        tag: Tag,
        base: usize,
        image_index: usize,
        offset: (i16, i16),
    },
    HdJob {
        tag: Tag,
        base: usize,
        job_index: usize,
        coll_id: FourCC,
        coll: &'a CollectionTag,
        detail: &'a BoundDetailCollection,
        bitmap: usize,
        frame: &'a mandrake_tag::BitmapFrame,
        palette: &'a [[u8; 4]],
        palette_key: Arc<[[u8; 4]]>,
        base_diff: PaletteMask,
    },
    StandardJob {
        tag: Tag,
        base: usize,
        job_index: usize,
        offset: (i16, i16),
    },
    DeferredHdCachedFrame {
        tag: Tag,
        base: usize,
        frame_idx: usize,
    },
    DeferredHdCachedImage {
        tag: Tag,
        base: usize,
        hd_key: PaletteImageKey,
        image_index: usize,
        offset: (i16, i16),
    },
    DeferredHdStandardJob {
        tag: Tag,
        base: usize,
        hd_key: PaletteImageKey,
        job_index: usize,
        offset: (i16, i16),
    },
}

fn prescan_deferred_hd_collection_bitmaps(
    small_archive: &TagArchive,
    large_archive: Option<&TagArchive>,
    hd_sprite_packs: &[Arc<TagArchive>],
    coll_id: FourCC,
    coll: &CollectionTag,
) -> Option<Arc<[bool]>> {
    const D256_HEADER_SIZE: usize = 0x40;
    const D256_REF_SIZE: usize = 0x80;
    const D256_HUE_SIZE: usize = 0x80;
    const D256_BITMAP_HDR_MIN: u32 = 0x34;
    const MAX_BITMAPS: usize = 0x4000;
    const MAX_CANDIDATES: usize = 32;
    const FLAG_HAS_HUE_CHANGES: u32 = 0x04;

    let d256 = FourCC::new(*b"d256");
    let mut entries = Vec::new();
    for archive in hd_sprite_packs
        .iter()
        .map(Arc::as_ref)
        .chain(std::iter::once(small_archive))
        .chain(large_archive)
    {
        for entry in archive.find_tags_by_subgroup(d256, coll_id) {
            entries.push((archive, entry));
        }
    }
    if entries.is_empty() {
        return None;
    }
    let coll_bytes =
        crate::map_load::find_tag_data(small_archive, large_archive, *b".256", coll_id, true)?;
    let identities = mandrake_tag::detail_collection::collection_bitmap_identities(&coll_bytes);
    if identities.is_empty() {
        return None;
    }

    let be_u32 = |d: &[u8], at: usize| u32::from_be_bytes([d[at], d[at + 1], d[at + 2], d[at + 3]]);
    let be_i32 = |d: &[u8], at: usize| i32::from_be_bytes([d[at], d[at + 1], d[at + 2], d[at + 3]]);
    let be_u16 = |d: &[u8], at: usize| u16::from_be_bytes([d[at], d[at + 1]]);

    let mut valid_candidates = 0usize;
    let mut matched_crc_dims: HashSet<(u32, u32)> = HashSet::new();
    for (archive, entry) in entries {
        if valid_candidates >= MAX_CANDIDATES || (entry.size as usize) < D256_HEADER_SIZE {
            continue;
        }
        let Ok(hdr) = archive.read_tag_prefix(entry, D256_HEADER_SIZE) else {
            continue;
        };
        if hdr.len() < D256_HEADER_SIZE {
            continue;
        }
        let flags = be_u32(&hdr, 0x00);
        let bitmap_count = be_i32(&hdr, 0x08);
        let bitmap_refs_offset = be_i32(&hdr, 0x0c);
        let bitmap_refs_size = be_i32(&hdr, 0x10);
        let hue_count = be_i32(&hdr, 0x34);
        let hue_offset = be_i32(&hdr, 0x38);
        let hue_size = be_i32(&hdr, 0x3c);

        if bitmap_count < 0 || (bitmap_count as usize) > MAX_BITMAPS {
            continue;
        }
        let bcount = bitmap_count as usize;
        let (refs_start, refs_end) = if bcount > 0 {
            if bitmap_refs_offset < 0 || bitmap_refs_size < 0 {
                continue;
            }
            let Some(rs) = D256_HEADER_SIZE.checked_add(bitmap_refs_offset as usize) else {
                continue;
            };
            let Some(needed) = bcount.checked_mul(D256_REF_SIZE) else {
                continue;
            };
            let Some(re) = rs.checked_add(needed) else {
                continue;
            };
            if (bitmap_refs_size as usize) < needed || re > entry.size as usize {
                continue;
            }
            (rs, re)
        } else {
            (D256_HEADER_SIZE, D256_HEADER_SIZE)
        };

        let (parsed_hue_count, hue_start, hue_end) = if flags & FLAG_HAS_HUE_CHANGES != 0
            && hue_count > 0
            && hue_offset >= 0
            && hue_size > 0
            && (hue_size as usize) / (hue_count as usize) == D256_HUE_SIZE
            && (hue_size as usize).is_multiple_of(hue_count as usize)
        {
            let hc = hue_count as usize;
            let Some(hs) = D256_HEADER_SIZE.checked_add(hue_offset as usize) else {
                continue;
            };
            let Some(he) = hs.checked_add(hue_size as usize) else {
                continue;
            };
            if he > entry.size as usize {
                continue;
            }
            (hc, hs, he)
        } else {
            (0usize, D256_HEADER_SIZE, D256_HEADER_SIZE)
        };

        if flags & FLAG_HAS_HUE_CHANGES != 0 && parsed_hue_count != coll.hue_changes.len() {
            continue;
        }

        let prefix_len = refs_end.max(hue_end);
        let Ok(prefix) = archive.read_tag_prefix(entry, prefix_len) else {
            continue;
        };
        if prefix.len() < prefix_len {
            continue;
        }

        if flags & FLAG_HAS_HUE_CHANGES != 0 {
            let mut hues_match = true;
            for (i, c_hue) in coll.hue_changes.iter().enumerate() {
                let ho = hue_start + i * D256_HUE_SIZE;
                let range = (be_u16(&prefix, ho + 0x40), be_u16(&prefix, ho + 0x42));
                let min_sat = be_u16(&prefix, ho + 0x64);
                if range != c_hue.hue_range || min_sat != c_hue.min_saturation {
                    hues_match = false;
                    break;
                }
            }
            if !hues_match {
                continue;
            }
        }

        valid_candidates += 1;
        for i in 0..bcount {
            let ro = refs_start + i * D256_REF_SIZE;
            let ref_flags = be_u16(&prefix, ro + 0x68);
            if ref_flags & 1 != 0 {
                continue;
            }
            let data_offset = be_u32(&prefix, ro + 0x40);
            let data_size = be_u32(&prefix, ro + 0x44);
            let end_in_tag = (D256_HEADER_SIZE as u64)
                .saturating_add(u64::from(data_offset))
                .saturating_add(u64::from(data_size));
            if data_size < D256_BITMAP_HDR_MIN || end_in_tag > u64::from(entry.size) {
                continue;
            }
            let orig_crc = be_u32(&prefix, ro + 0x54);
            let orig_dims = be_u32(&prefix, ro + 0x64);
            matched_crc_dims.insert((orig_crc, orig_dims));
        }
    }

    if matched_crc_dims.is_empty() {
        return None;
    }
    let mask: Vec<bool> = identities
        .into_iter()
        .map(|id| matched_crc_dims.contains(&id))
        .collect();
    mask.iter().any(|&b| b).then(|| Arc::from(mask))
}

fn prescan_deferred_hd_bitmaps(
    small_archive: &TagArchive,
    large_archive: Option<&TagArchive>,
    hd_sprite_packs: &[Arc<TagArchive>],
    get_collection: &mut dyn FnMut(FourCC) -> Option<Arc<CollectionTag>>,
    atlas_of: &BTreeMap<(FourCC, usize), usize>,
) -> BTreeMap<FourCC, Arc<[bool]>> {
    let coll_ids: std::collections::BTreeSet<FourCC> =
        atlas_of.keys().map(|&(coll_id, _)| coll_id).collect();
    let mut out = BTreeMap::new();
    for coll_id in coll_ids {
        let Some(coll) = get_collection(coll_id).filter(|c| c.has_hue_changes()) else {
            continue;
        };
        if let Some(mask) = prescan_deferred_hd_collection_bitmaps(
            small_archive,
            large_archive,
            hd_sprite_packs,
            coll_id,
            &coll,
        ) {
            out.insert(coll_id, mask);
        }
    }
    out
}

fn substitute_hd_sprites(
    small_archive: &TagArchive,
    large_archive: Option<&TagArchive>,
    hd_sprite_packs: &[Arc<TagArchive>],
    get_collection: &mut dyn FnMut(FourCC) -> Option<Arc<CollectionTag>>,
    atlas: &mut SpriteAtlasBuilder,
) -> (
    BTreeMap<FourCC, Arc<BoundDetailCollection>>,
    BTreeMap<usize, [f32; 2]>,
) {
    let coll_ids: std::collections::BTreeSet<FourCC> =
        atlas.atlas_of.keys().map(|&(coll_id, _)| coll_id).collect();
    let colls: BTreeMap<FourCC, Arc<CollectionTag>> = coll_ids
        .into_iter()
        .filter_map(|coll_id| Some((coll_id, get_collection(coll_id)?)))
        .collect();
    let coll_list: Vec<(FourCC, &CollectionTag)> = colls
        .iter()
        .map(|(&coll_id, coll)| (coll_id, coll.as_ref()))
        .collect();
    let bound_results = map_decode_jobs(&coll_list, 1, 2, |&(coll_id, coll)| {
        find_detail_collection(small_archive, large_archive, hd_sprite_packs, coll_id, coll)
    });
    let mut detail_of = BTreeMap::new();
    for ((coll_id, _), bound) in coll_list.iter().zip(bound_results) {
        if let Some(bound) = bound {
            detail_of.insert(*coll_id, bound);
        }
    }

    struct HdSubJob<'a> {
        coll_id: FourCC,
        bitmap_idx: usize,
        atlas_idx: usize,
        bound: &'a BoundDetailCollection,
        coll: &'a CollectionTag,
        frame: &'a mandrake_tag::BitmapFrame,
    }

    let jobs: Vec<HdSubJob<'_>> = atlas
        .atlas_of
        .iter()
        .filter_map(|(&(coll_id, bitmap_idx), &atlas_idx)| {
            let bound = detail_of.get(&coll_id)?.as_ref();
            let coll = colls.get(&coll_id)?.as_ref();
            let frame = coll.frame(bitmap_idx)?;
            Some(HdSubJob {
                coll_id,
                bitmap_idx,
                atlas_idx,
                bound,
                coll,
                frame,
            })
        })
        .collect();

    let decoded = map_decode_jobs(&jobs, 8, PARALLEL_DECODE_MIN_ITEMS, |job| {
        let hd = job
            .bound
            .decode_for_bitmap(job.bitmap_idx, &job.coll.hue_changes, None)?;
        let img = image::RgbaImage::from_raw(u32::from(hd.width), u32::from(hd.height), hd.rgba)?;
        Some((img, hd.width, hd.height))
    });

    let mut ref_counts = vec![0u32; atlas.images.len()];
    for fref in &atlas.frame_refs {
        ref_counts[fref.image_index] += 1;
    }
    let mut replaced = 0usize;
    let mut per_coll: BTreeMap<FourCC, usize> = BTreeMap::new();
    let mut size_ratios: BTreeMap<usize, [f32; 2]> = BTreeMap::new();
    for (job, result) in jobs.iter().zip(decoded) {
        let Some((img, hd_w, hd_h)) = result else {
            continue;
        };
        let old_img_idx = atlas.frame_refs[job.atlas_idx].image_index;
        let (ox, oy) = hd_registration_offset(job.bound, job.bitmap_idx, job.frame, hd_w, hd_h);
        if ref_counts[old_img_idx] == 1 {
            atlas.images[old_img_idx] = img;
            atlas
                .base_pixel_images
                .remove(&BitmapPixelKey::of(job.coll_id, job.frame));
        } else {
            ref_counts[old_img_idx] -= 1;
            let new_img_idx = atlas.images.len();
            atlas.images.push(img);
            ref_counts.push(1);
            atlas.frame_refs[job.atlas_idx].image_index = new_img_idx;
        }
        atlas.frame_refs[job.atlas_idx].offset_x = ox;
        atlas.frame_refs[job.atlas_idx].offset_y = oy;
        if let Some(bref) = job.bound.bitmap_ref(job.bitmap_idx) {
            let ratio = bref.world_size_ratio(job.frame.width, job.frame.height, hd_w, hd_h);
            if ratio != [1.0, 1.0] {
                size_ratios.insert(job.atlas_idx, ratio);
            }
        }
        replaced += 1;
        *per_coll.entry(job.coll_id).or_default() += 1;
    }
    let summary: Vec<String> = per_coll.iter().map(|(id, n)| format!("{id}:{n}")).collect();
    info!(
        "HD sprites: substituted {} bitmaps across {} collections ({})",
        replaced,
        detail_of.len(),
        summary.join(", ")
    );
    (detail_of, size_ratios)
}

type VariantTagMeta<K> = HashMap<(FourCC, K), (FourCC, Arc<[[u16; 4]]>)>;

#[allow(clippy::too_many_arguments)]
fn decode_permuted_sprites_into(
    sources: &[(FourCC, FourCC)],
    drawn: &dyn Fn(FourCC, usize) -> bool,
    core_archives: &[&TagArchive],
    get_collection: &mut dyn FnMut(FourCC) -> Option<std::sync::Arc<CollectionTag>>,
    detail_of: &BTreeMap<FourCC, Arc<BoundDetailCollection>>,
    deferred_hd_of: &BTreeMap<FourCC, Arc<[bool]>>,
    atlas: &mut SpriteAtlasBuilder,
    mut variant_out: Option<&mut Vec<CollectedHdVariant>>,
) -> BTreeMap<(FourCC, usize, usize), usize> {
    let mut sources = sources.to_vec();
    sources.sort_unstable();
    sources.dedup();
    let mut permuted = BTreeMap::new();
    let images_before = atlas.images.len();
    let mut bitmaps_of: BTreeMap<FourCC, Vec<(usize, usize)>> = BTreeMap::new();
    for (&(coll, bitmap), &index) in &atlas.atlas_of {
        bitmaps_of.entry(coll).or_default().push((bitmap, index));
    }
    for list in bitmaps_of.values_mut() {
        list.sort_unstable();
    }
    let mut colls: BTreeMap<FourCC, Arc<CollectionTag>> = BTreeMap::new();
    let mut resolved_sources: Vec<(FourCC, FourCC, CorePermutations)> = Vec::new();
    for (core_id, coll_id) in sources {
        let Some(core) = core_archives.iter().rev().find_map(|a| {
            let e = a.find_tag_by_id(FourCC::new(*b"core"), core_id)?;
            CorePermutations::from_bytes(&a.get_tag_data(e).ok()?).ok()
        }) else {
            continue;
        };
        let Some(coll) = get_collection(coll_id).filter(|c| c.has_hue_changes()) else {
            continue;
        };
        if !bitmaps_of.contains_key(&coll_id) {
            continue;
        }
        colls.entry(coll_id).or_insert(coll);
        resolved_sources.push((core_id, coll_id, core));
    }
    let mut tag_meta: VariantTagMeta<usize> = HashMap::new();
    let mut groups: Vec<PalettedGroup<'_, (FourCC, usize)>> = Vec::new();
    for (core_id, coll_id, core) in &resolved_sources {
        let coll = colls[coll_id].as_ref();
        let bitmaps = bitmaps_of[coll_id].as_slice();
        let detail = detail_of.get(coll_id).map(Arc::as_ref);
        let deferred_hd_bitmaps = variant_out
            .as_ref()
            .and_then(|_| deferred_hd_of.get(coll_id).map(Arc::as_ref));
        for p in (0..core.len()).filter(|&p| drawn(*core_id, p)) {
            let colors = core.colors(p, coll.hue_changes.len());
            let palette = coll.palette_of_colors(&colors);
            if variant_out.is_some() {
                tag_meta.insert(
                    (*core_id, p),
                    (
                        *coll_id,
                        normalized_hd_target_colors(&colors, coll.hue_changes.len()),
                    ),
                );
            }
            groups.push(PalettedGroup {
                tag: (*core_id, p),
                coll_id: *coll_id,
                coll,
                detail,
                deferred_hd_bitmaps,
                bitmaps,
                palette: Cow::Owned(palette),
                target_colors: Cow::Owned(colors),
            });
        }
    }
    for ((core_id, p), base, index) in atlas.decode_paletted_groups(&groups) {
        if index != base {
            permuted.insert((core_id, base, p), index);
            if let Some(out) = variant_out.as_deref_mut()
                && let Some((coll_id, target_colors)) = tag_meta.get(&(core_id, p))
            {
                out.push(CollectedHdVariant {
                    coll_id: *coll_id,
                    base_atlas_idx: base,
                    target_atlas_idx: index,
                    target_colors: Arc::clone(target_colors),
                });
            }
        }
    }
    info!(
        "Colour permutations: {} unique sprite images for {} (core, base, permutation) draws",
        atlas.images.len() - images_before,
        permuted.len()
    );
    permuted
}

#[allow(clippy::too_many_arguments)]
fn decode_flag_tables(
    tables: &team_colours::FlagTables,
    core_id: FourCC,
    coll_id: FourCC,
    core_archives: &[&TagArchive],
    get_collection: &mut dyn FnMut(FourCC) -> Option<std::sync::Arc<CollectionTag>>,
    detail_of: &BTreeMap<FourCC, Arc<BoundDetailCollection>>,
    deferred_hd_of: &BTreeMap<FourCC, Arc<[bool]>>,
    atlas: &mut SpriteAtlasBuilder,
    mut variant_out: Option<&mut Vec<CollectedHdVariant>>,
) -> BTreeMap<(usize, i16), usize> {
    let mut out = BTreeMap::new();
    let Some(core) = core_archives.iter().rev().find_map(|a| {
        let e = a.find_tag_by_id(FourCC::new(*b"core"), core_id)?;
        CorePermutations::from_bytes(&a.get_tag_data(e).ok()?).ok()
    }) else {
        return out;
    };
    let Some(coll) = get_collection(coll_id).filter(|c| c.has_hue_changes()) else {
        return out;
    };
    let bitmaps: Vec<(usize, usize)> = atlas
        .atlas_of
        .range((coll_id, 0)..=(coll_id, usize::MAX))
        .map(|(&(_, bitmap), &index)| (bitmap, index))
        .collect();
    let base = core.colors(0, coll.hue_changes.len());
    let detail = detail_of.get(&coll_id).map(Arc::as_ref);
    let deferred_hd_bitmaps = variant_out
        .as_ref()
        .and_then(|_| deferred_hd_of.get(&coll_id).map(Arc::as_ref));
    let images_before = atlas.images.len();
    let mut tag_meta: HashMap<i16, Arc<[[u16; 4]]>> = HashMap::new();
    let mut groups: Vec<PalettedGroup<'_, i16>> = Vec::new();
    for (team, colours) in tables.teams.iter().enumerate() {
        let Some((primary, secondary)) = *colours else {
            continue;
        };
        let colors = coll.team_colors(&base, primary, secondary);
        let palette = coll.palette_of_colors(&colors);
        let team_i16 = team as i16;
        if variant_out.is_some() {
            tag_meta.insert(
                team_i16,
                normalized_hd_target_colors(&colors, coll.hue_changes.len()),
            );
        }
        groups.push(PalettedGroup {
            tag: team_i16,
            coll_id,
            coll: &coll,
            detail,
            deferred_hd_bitmaps,
            bitmaps: &bitmaps,
            palette: Cow::Owned(palette),
            target_colors: Cow::Owned(colors),
        });
    }
    for (team, b, index) in atlas.decode_paletted_groups(&groups) {
        out.insert((b, team), index);
        if index != b
            && let Some(variants) = variant_out.as_deref_mut()
            && let Some(target_colors) = tag_meta.get(&team)
        {
            variants.push(CollectedHdVariant {
                coll_id,
                base_atlas_idx: b,
                target_atlas_idx: index,
                target_colors: Arc::clone(target_colors),
            });
        }
    }
    info!(
        "Flag tables: {} unique sprite images for {} teams of collection '{coll_id}'",
        atlas.images.len() - images_before,
        tables.teams.len()
    );
    out
}

#[derive(Clone, Debug)]
pub(crate) struct TeamUnitSprites {
    coll_id: FourCC,
    coll: std::sync::Arc<CollectionTag>,
    detail: Option<Arc<BoundDetailCollection>>,
    core: CorePermutations,
    bitmaps: Vec<(usize, usize)>,
}

pub(crate) fn collect_unit_sprites(
    unit_visuals: &BTreeMap<FourCC, UnitSpriteVisual>,
    unit_collections: &BTreeMap<FourCC, (FourCC, FourCC)>,
    corpse_sequences: &FxHashMap<(FourCC, u8), SequenceVisual>,
) -> BTreeMap<FourCC, std::collections::BTreeSet<usize>> {
    unit_visuals
        .iter()
        .map(|(&arch, v)| {
            let mut sprites: std::collections::BTreeSet<usize> = v
                .sequences
                .values()
                .flat_map(|s| &s.frames)
                .flat_map(|f| f.views.iter().flatten())
                .map(|view| view.atlas_index)
                .collect();
            if let Some(&(_, coll_id)) = unit_collections.get(&arch) {
                sprites.extend(
                    corpse_sequences
                        .iter()
                        .filter(|&(&(coll, _), _)| coll == coll_id)
                        .flat_map(|(_, s)| &s.frames)
                        .flat_map(|f| f.views.iter().flatten())
                        .map(|view| view.atlas_index),
                );
            }
            (arch, sprites)
        })
        .collect()
}

pub(crate) fn team_unit_sprites(
    team: &team_colours::TeamColours,
    units: &BTreeMap<FourCC, (FourCC, FourCC)>,
    unit_sprites: &BTreeMap<FourCC, std::collections::BTreeSet<usize>>,
    core_archives: &[&TagArchive],
    get_collection: &mut dyn FnMut(FourCC) -> Option<std::sync::Arc<CollectionTag>>,
    detail_of: &BTreeMap<FourCC, Arc<BoundDetailCollection>>,
    atlas_of: &BTreeMap<(FourCC, usize), usize>,
) -> BTreeMap<FourCC, TeamUnitSprites> {
    let tags: std::collections::BTreeSet<FourCC> =
        team.rows.keys().map(|&(unit, _)| unit).collect();
    let mut out = BTreeMap::new();
    for unit in tags {
        let Some(&(core_id, coll_id)) = units.get(&unit) else {
            continue;
        };
        let Some(core) = core_archives.iter().rev().find_map(|a| {
            let e = a.find_tag_by_id(FourCC::new(*b"core"), core_id)?;
            CorePermutations::from_bytes(&a.get_tag_data(e).ok()?).ok()
        }) else {
            continue;
        };
        let Some(coll) = get_collection(coll_id).filter(|c| c.has_hue_changes()) else {
            continue;
        };
        let Some(drawn) = unit_sprites.get(&unit) else {
            continue;
        };
        let mut bitmaps: Vec<(usize, usize)> = atlas_of
            .range((coll_id, 0)..=(coll_id, usize::MAX))
            .map(|(&(_, bitmap), &index)| (bitmap, index))
            .filter(|(_, index)| drawn.contains(index))
            .collect();
        bitmaps.sort_unstable();
        out.insert(
            unit,
            TeamUnitSprites {
                coll_id,
                coll,
                detail: detail_of.get(&coll_id).cloned(),
                core,
                bitmaps,
            },
        );
    }
    out
}

pub(crate) fn decode_team_rows(
    team: &team_colours::TeamColours,
    sources: &BTreeMap<FourCC, TeamUnitSprites>,
    rows: impl IntoIterator<Item = (FourCC, i16)>,
    atlas: &mut SpriteAtlasBuilder,
) -> BTreeMap<(FourCC, i16, usize), usize> {
    let empty_deferred = BTreeMap::new();
    decode_team_rows_variants(team, sources, rows, &empty_deferred, atlas, None)
}

fn decode_team_rows_variants(
    team: &team_colours::TeamColours,
    sources: &BTreeMap<FourCC, TeamUnitSprites>,
    rows: impl IntoIterator<Item = (FourCC, i16)>,
    deferred_hd_of: &BTreeMap<FourCC, Arc<[bool]>>,
    atlas: &mut SpriteAtlasBuilder,
    mut variant_out: Option<&mut Vec<CollectedHdVariant>>,
) -> BTreeMap<(FourCC, i16, usize), usize> {
    let mut out = BTreeMap::new();
    let mut tag_meta: VariantTagMeta<i16> = HashMap::new();
    let mut groups: Vec<PalettedGroup<'_, (FourCC, i16)>> = Vec::new();
    for (unit, player) in rows {
        let (Some(row), Some(src)) = (team.rows.get(&(unit, player)), sources.get(&unit)) else {
            continue;
        };
        let base = src.core.colors(row.base, src.coll.hue_changes.len());
        let colors = src.coll.team_colors(&base, row.primary, row.secondary);
        let palette = src.coll.palette_of_colors(&colors);
        if variant_out.is_some() {
            tag_meta.insert(
                (unit, player),
                (
                    src.coll_id,
                    normalized_hd_target_colors(&colors, src.coll.hue_changes.len()),
                ),
            );
        }
        let deferred_hd_bitmaps = variant_out
            .as_ref()
            .and_then(|_| deferred_hd_of.get(&src.coll_id).map(Arc::as_ref));
        groups.push(PalettedGroup {
            tag: (unit, player),
            coll_id: src.coll_id,
            coll: &src.coll,
            detail: src.detail.as_deref(),
            deferred_hd_bitmaps,
            bitmaps: &src.bitmaps,
            palette: Cow::Owned(palette),
            target_colors: Cow::Owned(colors),
        });
    }
    for ((unit, player), base, index) in atlas.decode_paletted_groups(&groups) {
        out.insert((unit, player, base), index);
        if index != base
            && let Some(variants) = variant_out.as_deref_mut()
            && let Some((coll_id, target_colors)) = tag_meta.get(&(unit, player))
        {
            variants.push(CollectedHdVariant {
                coll_id: *coll_id,
                base_atlas_idx: base,
                target_atlas_idx: index,
                target_colors: Arc::clone(target_colors),
            });
        }
    }
    out
}

struct CollectedHdVariant {
    coll_id: FourCC,
    base_atlas_idx: usize,
    target_atlas_idx: usize,
    target_colors: Arc<[[u16; 4]]>,
}

pub(crate) struct DeferredHdSpritesPlan {
    pub(crate) jobs: Vec<(
        mandrake_render::upload_budget::UploadPriority,
        crate::asset_stream::HdCollectionBindJob,
    )>,
}

#[allow(clippy::too_many_arguments)]
fn collect_deferred_hd_plan(
    device: &wgpu::Device,
    small_archive: &TagArchive,
    large_archive: Option<&TagArchive>,
    hd_sprite_packs: &[Arc<TagArchive>],
    get_collection: &mut dyn FnMut(FourCC) -> Option<Arc<CollectionTag>>,
    atlas_of: &BTreeMap<(FourCC, usize), usize>,
    scenery_visuals: &BTreeMap<FourCC, scenery::SceneryVisual>,
    scenery_collections: &BTreeMap<FourCC, FourCC>,
    unit_collections: &BTreeMap<FourCC, (FourCC, FourCC)>,
    variants: &[CollectedHdVariant],
) -> DeferredHdSpritesPlan {
    use crate::asset_stream::{HdBitmapTarget, HdCollectionBindJob, HdVariantTarget};
    use mandrake_render::upload_budget::UploadPriority;

    let d256 = FourCC::new(*b"d256");
    let max_dim = mandrake_render::billboard::atlas_max_cell_dim(device);
    let mut scenery_indices: HashSet<usize> = HashSet::new();
    for visual in scenery_visuals.values() {
        for frame in &visual.frames {
            for v in frame.views.iter().flatten() {
                scenery_indices.insert(v.atlas_index);
            }
        }
        if let Some(remains) = visual.remains.as_deref() {
            for frame in &remains.frames {
                for v in frame.views.iter().flatten() {
                    scenery_indices.insert(v.atlas_index);
                }
            }
        }
    }
    let high_prio_colls: HashSet<FourCC> = unit_collections
        .values()
        .map(|&(_, coll)| coll)
        .chain(scenery_collections.values().copied())
        .collect();

    let mut variant_groups: HashMap<(FourCC, usize), Vec<HdVariantTarget>> = HashMap::new();
    for v in variants {
        let list = variant_groups
            .entry((v.coll_id, v.base_atlas_idx))
            .or_default();
        if let Some(existing) = list.iter_mut().find(|g| {
            g.target_colors
                .as_deref()
                .is_some_and(|c| c == &*v.target_colors)
        }) {
            if !existing.atlas_indices.contains(&v.target_atlas_idx) {
                existing.atlas_indices.push(v.target_atlas_idx);
            }
        } else {
            list.push(HdVariantTarget {
                target_colors: Some(Arc::clone(&v.target_colors)),
                atlas_indices: vec![v.target_atlas_idx],
            });
        }
    }

    let mut by_coll: BTreeMap<FourCC, Vec<(usize, usize)>> = BTreeMap::new();
    for (&(coll_id, bitmap_idx), &base_atlas_idx) in atlas_of {
        by_coll
            .entry(coll_id)
            .or_default()
            .push((bitmap_idx, base_atlas_idx));
    }

    let mut jobs = Vec::new();
    for (coll_id, bitmaps_raw) in by_coll {
        let has_pack_d256 = hd_sprite_packs
            .iter()
            .any(|a| !a.find_tags_by_subgroup(d256, coll_id).is_empty());
        let mut extra_d256_blobs = Vec::new();
        for archive in std::iter::once(small_archive).chain(large_archive) {
            for entry in archive.find_tags_by_subgroup(d256, coll_id) {
                if let Ok(bytes) = archive.get_tag_data(entry) {
                    extra_d256_blobs.push(bytes);
                }
            }
        }
        if !has_pack_d256 && extra_d256_blobs.is_empty() {
            continue;
        }
        let Some(coll) = get_collection(coll_id) else {
            continue;
        };
        let Some(coll_bytes) =
            crate::map_load::find_tag_data(small_archive, large_archive, *b".256", coll_id, true)
        else {
            continue;
        };
        let mut bitmaps = Vec::with_capacity(bitmaps_raw.len());
        for (bitmap_idx, base_atlas_idx) in bitmaps_raw {
            let mut var_targets = Vec::new();
            var_targets.push(HdVariantTarget {
                target_colors: None,
                atlas_indices: vec![base_atlas_idx],
            });
            if let Some(extra) = variant_groups.remove(&(coll_id, base_atlas_idx)) {
                var_targets.extend(extra);
            }
            bitmaps.push(HdBitmapTarget {
                bitmap_idx,
                base_atlas_idx,
                is_scenery: scenery_indices.contains(&base_atlas_idx),
                variants: var_targets,
            });
        }
        if bitmaps.is_empty() {
            continue;
        }
        let priority = if high_prio_colls.contains(&coll_id) {
            UploadPriority::High
        } else {
            UploadPriority::Normal
        };
        jobs.push((
            priority,
            HdCollectionBindJob {
                coll_id,
                coll,
                coll_bytes,
                hd_sprite_packs: hd_sprite_packs.to_vec(),
                extra_d256_blobs,
                bitmaps,
                atlas_max_dim: max_dim,
                priority,
            },
        ));
    }
    DeferredHdSpritesPlan { jobs }
}

#[derive(Default)]
pub(crate) struct TeamSpriteCache {
    sources: BTreeMap<FourCC, TeamUnitSprites>,
    rows: std::collections::BTreeSet<(FourCC, i16)>,
    index: FxHashMap<(FourCC, i16, usize), usize>,
    pub(crate) atlas: Option<TextureAtlas>,
}

pub(crate) const TEAM_CACHE_FLAG: u32 = 1 << 31;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum TeamSprite {
    Atlas(usize),
    Cache(usize),
}

fn placed_monster_flags(mesh_tag: &MeshTag) -> FxHashMap<u32, (i16, u32)> {
    mesh_tag
        .unit_markers()
        .filter_map(|marker| {
            let id = u32::try_from(marker.marker_id).ok()?;
            let palette = mesh_tag.palette_for_marker(marker)?;
            Some((id, (palette.flags, marker.flags)))
        })
        .collect()
}

fn mons_flags_and_class(mons: &[u8]) -> (u32, i16) {
    let flags = mons
        .get(0..4)
        .map_or(0, |b| u32::from_be_bytes([b[0], b[1], b[2], b[3]]));
    let at = interface_state::MONS_CLASS_OFFSET;
    let class = mons
        .get(at..at + 2)
        .map_or(0, |b| i16::from_be_bytes([b[0], b[1]]));
    (flags, class)
}

const BITMAP_FLAG_RLE: u16 = 0x04;
const BITMAP_FLAG_KEYED_OR_RLE: u16 = 0x06;

pub(crate) fn keeps_color_alpha(f: &mandrake_tag::BitmapFrame) -> bool {
    let tiled =
        f.flags & BITMAP_FLAG_RLE == 0 && f.width.is_power_of_two() && f.height.is_power_of_two();
    f.flags & mandrake_tag::collection::BITMAP_FLAG_COLOR_ALPHA != 0 && !tiled
}

pub(crate) fn sprite_texels(
    f: &mandrake_tag::BitmapFrame,
    palette: &[[u8; 4]],
    color_table: &[[u16; 4]],
) -> Vec<u8> {
    if !keeps_color_alpha(f) {
        if !f.wide_pixels.is_empty() {
            return f.to_rgba_wide(palette);
        }
        let mut rgba = f.to_rgba(palette);
        if f.flags & BITMAP_FLAG_KEYED_OR_RLE == 0 {
            for (px, &i) in rgba.as_chunks_mut::<4>().0.iter_mut().zip(f.pixels.iter()) {
                if i == 0 {
                    *px = [0; 4];
                }
            }
        }
        return rgba;
    }
    let mut rgba = f.to_rgba_color_alpha(palette, color_table);
    for px in rgba.as_chunks_mut::<4>().0 {
        let scale = px[3] as u32 + 1;
        for c in &mut px[..3] {
            *c = ((*c as u32 * scale) >> 8) as u8;
        }
    }
    rgba
}

pub(crate) fn sequence_frame_visuals_into(
    coll_id: FourCC,
    coll: &CollectionTag,
    seq: &mandrake_tag::CollectionSequence,
    object_scale: u16,
    atlas: &mut SpriteAtlasBuilder,
) -> Vec<FrameVisual> {
    build_sequence_frame_visuals(coll_id, coll, seq, object_scale, &mut |b, f| {
        atlas.upload_base(coll_id, coll, b, f)
    })
}

pub(crate) fn sequence_frame_visuals(
    coll_id: FourCC,
    coll: &CollectionTag,
    seq: &mandrake_tag::CollectionSequence,
    object_scale: u16,
    images: &mut Vec<image::RgbaImage>,
    offsets: &mut Vec<(i16, i16)>,
    atlas_of: &mut BTreeMap<(FourCC, usize), usize>,
) -> Vec<FrameVisual> {
    build_sequence_frame_visuals(coll_id, coll, seq, object_scale, &mut |b, f| {
        if let Some(&i) = atlas_of.get(&(coll_id, b)) {
            return Some(i);
        }
        let rgba = sprite_texels(f, coll.palette(), &coll.color_table);
        let img = image::RgbaImage::from_raw(f.width.max(1) as u32, f.height.max(1) as u32, rgba)?;
        let i = images.len();
        images.push(img);
        offsets.push((f.offset_x, f.offset_y));
        atlas_of.insert((coll_id, b), i);
        Some(i)
    })
}

fn build_sequence_frame_visuals(
    coll_id: FourCC,
    coll: &CollectionTag,
    seq: &mandrake_tag::CollectionSequence,
    object_scale: u16,
    upload: &mut dyn FnMut(usize, &mandrake_tag::BitmapFrame) -> Option<usize>,
) -> Vec<FrameVisual> {
    let nv = (seq.num_views as usize).max(1);
    let mut frames = Vec::new();
    let mut coverage_of: HashMap<BitmapPixelKey, Arc<[u8]>> = HashMap::new();
    for frame in 0..seq.frames_per_view as usize {
        let mut fv = FrameVisual::default();
        for view in 0..nv {
            if seq.resolve_view(view) != (view, false) {
                fv.views.push(None);
                continue;
            }
            fv.views.push(
                seq.bitmap_index(view, frame)
                    .filter(|_| coll.has_bitmap(seq.index, view, frame))
                    .and_then(|b| coll.frame(b).map(|f| (b, f)))
                    .and_then(|(b, f)| {
                        Some(ViewSprite {
                            atlas_index: upload(b, f)?,
                            world_size: object_bitmap_world_size(
                                f,
                                seq,
                                coll.pixels_to_world,
                                object_scale,
                            ),
                        })
                    }),
            );
        }
        fv.shadow = seq
            .shadow_descriptor_index(frame)
            .and_then(|d| coll.shadow_descriptors().get(d))
            .and_then(|d| {
                let f = coll.frame(usize::try_from(d.shadow_bitmap_index).ok()?)?;
                Some(ShadowSprite {
                    flags: d.flags,
                    offset_x: d.offset_x,
                    offset_y: d.offset_y,
                    width: f.width,
                    height: f.height,
                    pixels: Arc::clone(&f.pixels),
                })
            });
        if fv.shadow.as_ref().is_some_and(|s| s.flags & 1 == 0) {
            fv.shadow_sources = (0..nv)
                .map(|view| {
                    let (stored, mirrored) = seq.resolve_view(view);
                    let b = seq
                        .bitmap_index(stored, frame)
                        .filter(|_| coll.has_bitmap(seq.index, stored, frame))?;
                    let f = coll.frame(b)?;
                    let alpha = coverage_of
                        .entry(BitmapPixelKey::of(coll_id, f))
                        .or_insert_with(|| shadowgen::coverage(f))
                        .clone();
                    let flags = coll.instance_flags(seq.index, stored, frame);
                    shadowgen::source_for_view(seq, f, alpha, flags, mirrored).map(Arc::new)
                })
                .collect();
        }
        frames.push(fv);
    }
    frames
}

pub(crate) fn object_bitmap_world_size(
    frame: &mandrake_tag::BitmapFrame,
    seq: &mandrake_tag::CollectionSequence,
    collection_pixels_to_world: i16,
    object_scale: u16,
) -> [f32; 2] {
    let units_per_px = seq.bounds.world_units_per_pixel_fixed();
    if units_per_px <= 0 {
        let (w, h) = frame.world_size(collection_pixels_to_world);
        return [w, h];
    }
    let per_px = units_per_px as f32 / 65536.0 * (object_scale as f32 / 256.0)
        / selection::WORLD_UNITS_PER_CELL;
    [frame.width as f32 * per_px, frame.height as f32 * per_px]
}

fn raw_tag_ref(d: &[u8], o: usize) -> Option<FourCC> {
    let b: [u8; 4] = d.get(o..o + 4)?.try_into().ok()?;
    let v = u32::from_be_bytes(b);
    (v != 0 && v != u32::MAX).then_some(FourCC::new(b))
}

struct MorphMonsTarget {
    carrier: Option<FourCC>,
    same_collection: bool,
    target: FourCC,
}

struct ArtifactAttackSequences {
    carrier: Option<FourCC>,
    same_collection: bool,
    sequences: Vec<usize>,
}

fn artifact_carrier_matches(
    carrier: Option<FourCC>,
    same_collection: bool,
    mons_id: FourCC,
    mons_coll: Option<FourCC>,
    mons_collection: &impl Fn(FourCC) -> Option<FourCC>,
) -> bool {
    match carrier {
        None => true,
        Some(c) if c == mons_id => true,
        Some(c) if same_collection => mons_collection(c).is_some_and(|mc| Some(mc) == mons_coll),
        Some(_) => false,
    }
}

fn matching_artifact_attack_sequences(
    artifacts: &[ArtifactAttackSequences],
    matching_mons: &[(FourCC, Option<FourCC>)],
    mons_collection: &impl Fn(FourCC) -> Option<FourCC>,
) -> Vec<usize> {
    let mut out = Vec::new();
    for arti in artifacts {
        if matching_mons.iter().any(|&(mons_id, mons_coll)| {
            artifact_carrier_matches(
                arti.carrier,
                arti.same_collection,
                mons_id,
                mons_coll,
                mons_collection,
            )
        }) {
            out.extend_from_slice(&arti.sequences);
        }
    }
    out
}

fn extract_artifact_attack_sequences(arti: &[u8]) -> Option<ArtifactAttackSequences> {
    if arti.len() < 0x94 {
        return None;
    }
    let flags = u32::from_be_bytes([arti[0], arti[1], arti[2], arti[3]]);
    if flags & 1 == 0 {
        return None;
    }
    let mut sequences = Vec::new();
    for j in 0..4 {
        let off = 0x54 + 0x0e + 8 * j;
        let s = i16::from_be_bytes([arti[off], arti[off + 1]]);
        if let Ok(idx) = usize::try_from(s)
            && !sequences.contains(&idx)
        {
            sequences.push(idx);
        }
    }
    (!sequences.is_empty()).then(|| ArtifactAttackSequences {
        carrier: raw_tag_ref(arti, 0x04),
        same_collection: flags & 0x100 != 0,
        sequences,
    })
}

fn collect_unit_archetypes_and_morphs(
    mesh_tag: &MeshTag,
    engine_groups: Option<&corpse::EngineDeathGroups<'_>>,
) -> (
    Vec<FourCC>,
    Vec<MorphMonsTarget>,
    Vec<ArtifactAttackSequences>,
) {
    let mut unit_archetypes: Vec<FourCC> = Vec::new();
    let mut push_unit_arch = |arch: FourCC| {
        if !unit_archetypes.contains(&arch) {
            unit_archetypes.push(arch);
        }
    };
    for placement in mesh_tag.unit_placements(1.0) {
        push_unit_arch(placement.unit_tag);
    }
    for palette in mesh_tag.palettes.iter().filter(|p| p.marker_type == 3) {
        push_unit_arch(palette.tag_id);
    }
    let mut morph_mons_targets: Vec<MorphMonsTarget> = Vec::new();
    let mut artifact_attack_sequences: Vec<ArtifactAttackSequences> = Vec::new();
    if let Some(eg) = engine_groups {
        for &unit_tag in eg.monster_unit_tags() {
            push_unit_arch(unit_tag);
        }
        let catalog = eg.catalog();
        for proj in catalog.projectiles.values() {
            if let Some(unit_id) = raw_tag_ref(&proj.raw, 0x90) {
                push_unit_arch(unit_id);
            }
        }
        for (_, arti) in &catalog.artifacts {
            if let Some(attack) = extract_artifact_attack_sequences(arti) {
                artifact_attack_sequences.push(attack);
            }
            if arti.len() < 0x9c {
                continue;
            }
            let flags = u32::from_be_bytes([arti[0], arti[1], arti[2], arti[3]]);
            if flags & 4 == 0 {
                continue;
            }
            let Some(target) = raw_tag_ref(arti, 0x98) else {
                continue;
            };
            if flags & 0x8_0000 != 0 {
                push_unit_arch(target);
            } else {
                morph_mons_targets.push(MorphMonsTarget {
                    carrier: raw_tag_ref(arti, 0x04),
                    same_collection: flags & 0x100 != 0,
                    target,
                });
            }
        }
    }
    (
        unit_archetypes,
        morph_mons_targets,
        artifact_attack_sequences,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn artifact_special_ability_attack_sequences_extract_and_match_carriers() {
        let make_arti = |flags: u32, carrier: Option<FourCC>, seqs: [i16; 4]| {
            let mut raw = vec![0u8; 0x9c];
            raw[0..4].copy_from_slice(&flags.to_be_bytes());
            match carrier {
                Some(c) => raw[4..8].copy_from_slice(&c.0),
                None => raw[4..8].copy_from_slice(&u32::MAX.to_be_bytes()),
            }
            for (j, s) in seqs.iter().enumerate() {
                let off = 0x54 + 0x0e + 8 * j;
                raw[off..off + 2].copy_from_slice(&s.to_be_bytes());
            }
            raw
        };

        let zealot = FourCC(*b"zeal");
        let zealot_variant = FourCC(*b"zea2");
        let morph_target = FourCC(*b"mrph");
        let other = FourCC(*b"othr");
        let coll_a = FourCC(*b"colA");
        let coll_b = FourCC(*b"colB");
        let mons_collection = |m: FourCC| match m {
            m if m == zealot || m == zealot_variant => Some(coll_a),
            m if m == morph_target || m == other => Some(coll_b),
            _ => None,
        };

        assert!(extract_artifact_attack_sequences(&[0u8; 0x93]).is_none());
        assert!(
            extract_artifact_attack_sequences(&make_arti(0x4, Some(zealot), [14, -1, -1, -1]))
                .is_none()
        );

        let exact = extract_artifact_attack_sequences(&make_arti(
            0x0020_000b,
            Some(zealot),
            [14, -1, 14, 15],
        ))
        .expect("special-ability artifact with flags & 1 != 0 and flags & 4 == 0");
        assert_eq!(exact.carrier, Some(zealot));
        assert!(!exact.same_collection);
        assert_eq!(exact.sequences, vec![14, 15]);

        let same_coll =
            extract_artifact_attack_sequences(&make_arti(0x0101, Some(zealot), [21, -1, -1, -1]))
                .expect("same-collection special-ability artifact");
        assert!(same_coll.same_collection);

        let any_monster =
            extract_artifact_attack_sequences(&make_arti(0x0001, None, [30, -1, -1, -1]))
                .expect("any-monster special-ability artifact");
        assert_eq!(any_monster.carrier, None);

        let morph_only = extract_artifact_attack_sequences(&make_arti(
            0x0001,
            Some(morph_target),
            [42, -1, -1, -1],
        ))
        .expect("morph-target special-ability artifact");

        let all = vec![exact, same_coll, any_monster, morph_only];

        let zealot_seqs =
            matching_artifact_attack_sequences(&all, &[(zealot, Some(coll_a))], &mons_collection);
        assert_eq!(zealot_seqs, vec![14, 15, 21, 30]);

        let variant_seqs = matching_artifact_attack_sequences(
            &all,
            &[(zealot_variant, Some(coll_a))],
            &mons_collection,
        );
        assert_eq!(variant_seqs, vec![21, 30]);

        let other_seqs =
            matching_artifact_attack_sequences(&all, &[(other, Some(coll_b))], &mons_collection);
        assert_eq!(other_seqs, vec![30]);

        let morphed_seqs = matching_artifact_attack_sequences(
            &all,
            &[(zealot_variant, Some(coll_a)), (morph_target, Some(coll_b))],
            &mons_collection,
        );
        assert_eq!(morphed_seqs, vec![21, 30, 42]);
    }

    #[test]
    fn registration_point_clones_share_base_and_permuted_rgba_with_distinct_offsets() {
        let shared_pixels: Arc<[u8]> = Arc::from([1u8, 2, 1, 2, 0, 1, 2, 0, 1, 1, 2, 2]);
        let distinct_pixels: Arc<[u8]> = Arc::from([2u8, 2, 2, 2, 0, 2, 2, 0, 2, 2, 2, 2]);
        let make_frame =
            |index: usize, offset_x: i16, offset_y: i16, flags: u16, pixels: Arc<[u8]>| {
                mandrake_tag::BitmapFrame {
                    index,
                    name: format!("f{index}"),
                    width: 4,
                    height: 3,
                    offset_x,
                    offset_y,
                    flags,
                    pixel_data_offset: 0,
                    pixel_data_size: pixels.len(),
                    pixels,
                    wide_pixels: Arc::default(),
                }
            };

        let mut palette = vec![[0u8, 0, 0, 0]; 256];
        palette[1] = [200, 40, 40, 255];
        palette[2] = [40, 200, 40, 255];
        let mut color_table = vec![[0u16; 4]; 256];
        color_table[1] = [0xc800, 0x2800, 0x2800, 0];
        color_table[2] = [0x2800, 0xc800, 0x2800, 0];
        let mut mask = [0u8; 32];
        mask[0] = 0b0000_0010;
        let coll = CollectionTag {
            bitmap_count: 4,
            pixels_to_world: 10,
            palette,
            color_table,
            hue_changes: vec![mandrake_tag::collection::HueChange {
                name: "hc0".into(),
                hue_range: (0, 0),
                mask,
                min_saturation: 0,
                base_hue: 0,
                flags: 0,
            }],
            frames: vec![
                make_frame(0, 1, 2, 0x0002, Arc::clone(&shared_pixels)),
                make_frame(1, 3, 4, 0x0002, Arc::clone(&shared_pixels)),
                make_frame(2, 1, 2, 0x0002, Arc::clone(&distinct_pixels)),
                make_frame(3, 5, 6, 0x0802, Arc::clone(&shared_pixels)),
            ],
            sequences: vec![mandrake_tag::CollectionSequence {
                index: 0,
                name: "s0".into(),
                flags: 0,
                pixels_to_world: 10,
                num_views: 1,
                frames_per_view: 4,
                ticks_per_frame: 1,
                loop_frame: 0,
                bitmap_indices: vec![0, 1, 2, 3],
                shadow_indices: Vec::new(),
                bounds: mandrake_tag::collection::SequenceBounds::default(),
                key_frame: -1,
            }],
            shadow_descriptors: Vec::new(),
            sequence_instance_flags: Vec::new(),
            sequence_missing_bitmaps: Vec::new(),
        };

        let coll_id = FourCC(*b"tcls");
        let mut builder = SpriteAtlasBuilder::default();
        let visuals = sequence_frame_visuals_into(
            coll_id,
            &coll,
            &coll.sequences[0],
            selection::OBJECT_SCALE_ONE as u16,
            &mut builder,
        );
        assert_eq!(visuals.len(), 4);
        let idx0 = visuals[0].views[0].as_ref().unwrap().atlas_index;
        let idx1 = visuals[1].views[0].as_ref().unwrap().atlas_index;
        let idx2 = visuals[2].views[0].as_ref().unwrap().atlas_index;
        let idx3 = visuals[3].views[0].as_ref().unwrap().atlas_index;

        assert_eq!(builder.images.len(), 3);
        assert_eq!(builder.frame_refs.len(), 4);
        assert_ne!(idx0, idx1);
        assert_eq!(
            builder.frame_refs[idx0].image_index,
            builder.frame_refs[idx1].image_index
        );
        assert_eq!(
            (
                builder.frame_refs[idx0].offset_x,
                builder.frame_refs[idx0].offset_y
            ),
            (1, 2)
        );
        assert_eq!(
            (
                builder.frame_refs[idx1].offset_x,
                builder.frame_refs[idx1].offset_y
            ),
            (3, 4)
        );
        assert_ne!(
            builder.frame_refs[idx0].image_index,
            builder.frame_refs[idx2].image_index
        );
        assert_ne!(
            builder.frame_refs[idx0].image_index,
            builder.frame_refs[idx3].image_index
        );

        let target_colors = [[0x2000u16, 0x2000, 0xe000, 0]];
        let perm_palette = coll.palette_of_colors(&target_colors);
        let bitmaps: Vec<(usize, usize)> = builder
            .atlas_of
            .iter()
            .map(|(&(_, b), &a)| (b, a))
            .collect();
        let images_before = builder.images.len();
        let mapped: BTreeMap<usize, usize> = builder
            .decode_paletted(
                coll_id,
                &coll,
                None,
                &bitmaps,
                &perm_palette,
                &target_colors,
            )
            .into_iter()
            .collect();
        assert_eq!(builder.images.len() - images_before, 2);
        assert_eq!(mapped[&idx2], idx2);
        let p0 = mapped[&idx0];
        let p1 = mapped[&idx1];
        assert_ne!(p0, p1);
        assert_eq!(
            builder.frame_refs[p0].image_index,
            builder.frame_refs[p1].image_index
        );
        assert_eq!(
            (
                builder.frame_refs[p0].offset_x,
                builder.frame_refs[p0].offset_y
            ),
            (1, 2)
        );
        assert_eq!(
            (
                builder.frame_refs[p1].offset_x,
                builder.frame_refs[p1].offset_y
            ),
            (3, 4)
        );

        let images_after_first = builder.images.len();
        let frames_after_first = builder.frame_refs.len();
        let mapped_again: BTreeMap<usize, usize> = builder
            .decode_paletted(
                coll_id,
                &coll,
                None,
                &bitmaps,
                &perm_palette,
                &target_colors,
            )
            .into_iter()
            .collect();
        assert_eq!(builder.images.len(), images_after_first);
        assert_eq!(builder.frame_refs.len(), frames_after_first);
        assert_eq!(mapped_again, mapped);
    }

    fn make_test_hue_collection(frames: Vec<mandrake_tag::BitmapFrame>) -> CollectionTag {
        let mut palette = vec![[0u8, 0, 0, 0]; 256];
        palette[1] = [200, 40, 40, 255];
        palette[2] = [40, 200, 40, 255];
        palette[3] = [40, 40, 200, 255];
        let mut color_table = vec![[0u16; 4]; 256];
        color_table[1] = [0xc800, 0x2800, 0x2800, 0];
        color_table[2] = [0x2800, 0xc800, 0x2800, 0];
        color_table[3] = [0x2800, 0x2800, 0xc800, 0];
        let mut mask0 = [0u8; 32];
        mask0[0] = 0b0000_0010;
        let mut mask1 = [0u8; 32];
        mask1[0] = 0b0000_0100;
        let bitmap_indices: Vec<usize> = (0..frames.len()).collect();
        CollectionTag {
            bitmap_count: frames.len(),
            pixels_to_world: 10,
            palette,
            color_table,
            hue_changes: vec![
                mandrake_tag::collection::HueChange {
                    name: "hc0".into(),
                    hue_range: (0, 0),
                    mask: mask0,
                    min_saturation: 0,
                    base_hue: 0,
                    flags: 0,
                },
                mandrake_tag::collection::HueChange {
                    name: "hc1".into(),
                    hue_range: (0, 0),
                    mask: mask1,
                    min_saturation: 0,
                    base_hue: 0,
                    flags: 0,
                },
            ],
            frames,
            sequences: vec![mandrake_tag::CollectionSequence {
                index: 0,
                name: "s0".into(),
                flags: 0,
                pixels_to_world: 10,
                num_views: 1,
                frames_per_view: bitmap_indices.len() as u16,
                ticks_per_frame: 1,
                loop_frame: 0,
                bitmap_indices,
                shadow_indices: Vec::new(),
                bounds: mandrake_tag::collection::SequenceBounds::default(),
                key_frame: -1,
            }],
            shadow_descriptors: Vec::new(),
            sequence_instance_flags: Vec::new(),
            sequence_missing_bitmaps: Vec::new(),
        }
    }

    #[test]
    fn unaffected_and_matching_effective_palettes_deduplicate_without_breaking_affected_recolors() {
        let make_frame = |index: usize, pixels: &[u8]| mandrake_tag::BitmapFrame {
            index,
            name: format!("f{index}"),
            width: 2,
            height: 2,
            offset_x: index as i16,
            offset_y: 0,
            flags: 0x0002,
            pixel_data_offset: 0,
            pixel_data_size: pixels.len(),
            pixels: Arc::from(pixels),
            wide_pixels: Arc::default(),
        };
        let coll = make_test_hue_collection(vec![
            make_frame(0, &[0, 3, 3, 0]),
            make_frame(1, &[0, 1, 3, 0]),
            make_frame(2, &[0, 1, 2, 0]),
        ]);
        let coll_id = FourCC(*b"thue");
        let mut builder = SpriteAtlasBuilder::default();
        let visuals = sequence_frame_visuals_into(
            coll_id,
            &coll,
            &coll.sequences[0],
            selection::OBJECT_SCALE_ONE as u16,
            &mut builder,
        );
        let idx_unaffected = visuals[0].views[0].as_ref().unwrap().atlas_index;
        let idx_hc0_only = visuals[1].views[0].as_ref().unwrap().atlas_index;
        let idx_both = visuals[2].views[0].as_ref().unwrap().atlas_index;
        assert_eq!(builder.images.len(), 3);

        let bitmaps: Vec<(usize, usize)> = builder
            .atlas_of
            .iter()
            .map(|(&(_, b), &a)| (b, a))
            .collect();

        let p1_colors = [[0x2000u16, 0xe000, 0x2000, 0], [0xe000, 0x2000, 0x2000, 0]];
        let p1_palette = coll.palette_of_colors(&p1_colors);
        let p1_map: BTreeMap<usize, usize> = builder
            .decode_paletted(coll_id, &coll, None, &bitmaps, &p1_palette, &p1_colors)
            .into_iter()
            .collect();
        assert_eq!(p1_map[&idx_unaffected], idx_unaffected);
        assert_ne!(p1_map[&idx_hc0_only], idx_hc0_only);
        assert_ne!(p1_map[&idx_both], idx_both);
        assert_eq!(builder.images.len(), 5);

        let p1_hc0_img = &builder.images[builder.frame_refs[p1_map[&idx_hc0_only]].image_index];
        assert_eq!(
            p1_hc0_img.as_raw(),
            &sprite_texels(&coll.frames[1], &p1_palette, &coll.color_table)
        );

        let p2_colors = [[0x2000u16, 0xe000, 0x2000, 0], [0x2000, 0x2000, 0xe000, 0]];
        let p2_palette = coll.palette_of_colors(&p2_colors);
        assert_ne!(p1_palette, p2_palette);
        let p2_map: BTreeMap<usize, usize> = builder
            .decode_paletted(coll_id, &coll, None, &bitmaps, &p2_palette, &p2_colors)
            .into_iter()
            .collect();
        assert_eq!(p2_map[&idx_unaffected], idx_unaffected);
        assert_eq!(p2_map[&idx_hc0_only], p1_map[&idx_hc0_only]);
        assert_ne!(p2_map[&idx_both], p1_map[&idx_both]);
        assert_eq!(builder.images.len(), 6);

        let mut team_cache_builder = SpriteAtlasBuilder::default();
        let cache_map: BTreeMap<usize, usize> = team_cache_builder
            .decode_paletted(coll_id, &coll, None, &bitmaps, &p1_palette, &p1_colors)
            .into_iter()
            .collect();
        assert!(!cache_map.contains_key(&idx_unaffected));
        assert!(cache_map.contains_key(&idx_hc0_only));
        assert!(cache_map.contains_key(&idx_both));
        assert_eq!(team_cache_builder.images.len(), 2);
    }

    #[test]
    fn scenery_only_core_prunes_unused_permutations_while_lpgr_and_table0_keep_theirs() {
        let scen_tree = FourCC(*b"sttr");
        let scen_bush = FourCC(*b"stbu");
        let scen_debris = FourCC(*b"stdb");
        let scen_flag = FourCC(*b"stfl");
        let core_tree = FourCC(*b"cttr");
        let core_bush = FourCC(*b"ctbu");
        let core_lpgr = FourCC(*b"ctdb");
        let core_flag = FourCC(*b"ctfl");

        let scenery_core_ids = BTreeMap::from([
            (scen_tree, core_tree),
            (scen_bush, core_bush),
            (scen_debris, core_lpgr),
            (scen_flag, core_flag),
        ]);
        let non_scenery_only_cores = HashSet::from([core_lpgr, core_flag]);
        let table0_cores = HashSet::from([core_bush]);

        let make_scenery = |marker: usize, permutation: i16, deleted: bool| {
            let mut obj =
                mandrake_sim::engine_rng::EngineObject::new(marker as i32, FourCC(*b"test"));
            obj.permutation = permutation;
            mandrake_sim::engine_rng::EngineScenery {
                marker,
                identifier: marker as i16,
                first_draw: 0,
                object: obj,
                position: (0, 0),
                facing: 0,
                scenery_flags: 0,
                projectile: None,
                cell_link: 0,
                deleted,
            }
        };

        let markers = [scen_tree, scen_tree, scen_bush, scen_debris, scen_flag];
        let placed = vec![
            make_scenery(0, 1, false),
            make_scenery(1, 3, true),
            make_scenery(2, 2, false),
            make_scenery(3, 0, false),
            make_scenery(4, 0, false),
        ];

        let pruned = scenery_only_core_permutations(
            &placed,
            |idx| markers.get(idx).copied(),
            &scenery_core_ids,
            &non_scenery_only_cores,
        );
        let is_drawn = |core: FourCC, p: usize| {
            (p == 0 && table0_cores.contains(&core))
                || pruned.get(&core).is_none_or(|s| s.contains(&p))
        };

        assert!(!is_drawn(core_tree, 0));
        assert!(is_drawn(core_tree, 1));
        assert!(!is_drawn(core_tree, 2));
        assert!(!is_drawn(core_tree, 3));

        assert!(is_drawn(core_bush, 0));
        assert!(!is_drawn(core_bush, 1));
        assert!(is_drawn(core_bush, 2));

        for p in 0..5 {
            assert!(is_drawn(core_lpgr, p));
            assert!(is_drawn(core_flag, p));
        }

        let fallback = scenery_only_core_permutations(
            &[],
            |idx| markers.get(idx).copied(),
            &scenery_core_ids,
            &non_scenery_only_cores,
        );
        assert!(fallback.is_empty());
    }

    #[test]
    fn parallel_paletted_group_decode_is_deterministic_and_matches_single_item_order() {
        let mut frames = Vec::new();
        for i in 0..24usize {
            let pixels: Arc<[u8]> = Arc::from([
                0u8,
                1,
                if i % 3 == 0 { 2 } else { 3 },
                if i % 2 == 0 { 1 } else { 2 },
            ]);
            frames.push(mandrake_tag::BitmapFrame {
                index: i,
                name: format!("f{i}"),
                width: 2,
                height: 2,
                offset_x: (i as i16) * 2,
                offset_y: -(i as i16),
                flags: 0x0002,
                pixel_data_offset: 0,
                pixel_data_size: pixels.len(),
                pixels,
                wide_pixels: Arc::default(),
            });
        }
        let coll = make_test_hue_collection(frames);
        let coll_id = FourCC(*b"pdet");

        let mut par_builder = SpriteAtlasBuilder::default();
        let mut seq_builder = SpriteAtlasBuilder::default();
        sequence_frame_visuals_into(
            coll_id,
            &coll,
            &coll.sequences[0],
            selection::OBJECT_SCALE_ONE as u16,
            &mut par_builder,
        );
        sequence_frame_visuals_into(
            coll_id,
            &coll,
            &coll.sequences[0],
            selection::OBJECT_SCALE_ONE as u16,
            &mut seq_builder,
        );
        let bitmaps: Vec<(usize, usize)> = par_builder
            .atlas_of
            .iter()
            .map(|(&(_, b), &a)| (b, a))
            .collect();

        let color_sets = [
            [[0x2000u16, 0xe000, 0x2000, 0], [0xe000, 0x2000, 0x2000, 0]],
            [[0x2000u16, 0x2000, 0xe000, 0], [0xe000, 0xe000, 0x2000, 0]],
            [[0x2000u16, 0xe000, 0x2000, 0], [0x2000, 0xe000, 0xe000, 0]],
        ];
        let groups: Vec<PalettedGroup<'_, usize>> = color_sets
            .iter()
            .enumerate()
            .map(|(p, colors)| PalettedGroup {
                tag: p,
                coll_id,
                coll: &coll,
                detail: None,
                deferred_hd_bitmaps: None,
                bitmaps: &bitmaps,
                palette: Cow::Owned(coll.palette_of_colors(colors)),
                target_colors: Cow::Owned(colors.to_vec()),
            })
            .collect();
        let par_out = par_builder.decode_paletted_groups(&groups);

        let mut seq_out = Vec::new();
        for (p, colors) in color_sets.iter().enumerate() {
            let palette = coll.palette_of_colors(colors);
            for &entry in &bitmaps {
                for (base, idx) in seq_builder.decode_paletted(
                    coll_id,
                    &coll,
                    None,
                    std::slice::from_ref(&entry),
                    &palette,
                    colors,
                ) {
                    seq_out.push((p, base, idx));
                }
            }
        }

        assert_eq!(par_out, seq_out);
        assert_eq!(par_builder.frame_refs, seq_builder.frame_refs);
        assert_eq!(par_builder.images.len(), seq_builder.images.len());
        for (idx, (a, b)) in par_builder
            .images
            .iter()
            .zip(&seq_builder.images)
            .enumerate()
        {
            assert_eq!(a.dimensions(), b.dimensions(), "image {idx} dims");
            assert_eq!(a.as_raw(), b.as_raw(), "image {idx} pixels");
        }
    }

    #[test]
    fn hd_palette_cache_keys_on_normalized_target_colors_not_8bit_palette() {
        let orig_pixels = [1u8, 1, 1, 1];
        let orig_w = 2u16;
        let orig_h = 2u16;
        let orig_dims = (u32::from(orig_w) << 16) | u32::from(orig_h);
        let orig_crc = mandrake_tag::detail_collection::myth_crc32(&orig_pixels);

        let mut coll_bytes = vec![0u8; 0x140 + 0x80 + 0x34 + orig_pixels.len()];
        coll_bytes[0x60..0x64].copy_from_slice(&1i32.to_be_bytes());
        coll_bytes[0x64..0x68].copy_from_slice(&0i32.to_be_bytes());
        let ro = 0x140;
        coll_bytes[ro + 0x40..ro + 0x44].copy_from_slice(&0x80i32.to_be_bytes());
        coll_bytes[ro + 0x44..ro + 0x48]
            .copy_from_slice(&((0x34 + orig_pixels.len()) as i32).to_be_bytes());
        coll_bytes[ro + 0x4c..ro + 0x50].copy_from_slice(&orig_dims.to_be_bytes());
        let bo = 0x140 + 0x80;
        coll_bytes[bo..bo + 2].copy_from_slice(&(orig_w as i16).to_be_bytes());
        coll_bytes[bo + 2..bo + 4].copy_from_slice(&(orig_h as i16).to_be_bytes());
        coll_bytes[bo + 6..bo + 8].copy_from_slice(&0x0020u16.to_be_bytes());
        coll_bytes[bo + 0x34..bo + 0x34 + orig_pixels.len()].copy_from_slice(&orig_pixels);

        let hd_payload = [0x00u8, 0x3e, 0xfe, 0xff, 0x00];
        let mut d256 = vec![0u8; 0x40 + 0x80 + 0x34 + hd_payload.len()];
        d256[0x08..0x0c].copy_from_slice(&1i32.to_be_bytes());
        d256[0x0c..0x10].copy_from_slice(&0i32.to_be_bytes());
        d256[0x10..0x14].copy_from_slice(&0x80i32.to_be_bytes());
        let dro = 0x40;
        d256[dro + 0x40..dro + 0x44].copy_from_slice(&0x80u32.to_be_bytes());
        d256[dro + 0x44..dro + 0x48]
            .copy_from_slice(&((0x34 + hd_payload.len()) as u32).to_be_bytes());
        d256[dro + 0x50..dro + 0x52].copy_from_slice(&1u16.to_be_bytes());
        d256[dro + 0x52..dro + 0x54].copy_from_slice(&1u16.to_be_bytes());
        d256[dro + 0x54..dro + 0x58].copy_from_slice(&orig_crc.to_be_bytes());
        d256[dro + 0x64..dro + 0x68].copy_from_slice(&orig_dims.to_be_bytes());
        let dbo = 0x40 + 0x80;
        d256[dbo..dbo + 2].copy_from_slice(&1i16.to_be_bytes());
        d256[dbo + 2..dbo + 4].copy_from_slice(&1i16.to_be_bytes());
        d256[dbo + 6..dbo + 8].copy_from_slice(&0x0020u16.to_be_bytes());
        d256[dbo + 0x10..dbo + 0x12].copy_from_slice(&14u16.to_be_bytes());
        d256[dbo + 0x34..dbo + 0x34 + hd_payload.len()].copy_from_slice(&hd_payload);

        let coll = make_test_hue_collection(vec![mandrake_tag::BitmapFrame {
            index: 0,
            name: "f0".to_string(),
            width: orig_w,
            height: orig_h,
            offset_x: 0,
            offset_y: 0,
            flags: 0x0002,
            pixel_data_offset: 0,
            pixel_data_size: orig_pixels.len(),
            pixels: Arc::from(orig_pixels.as_slice()),
            wide_pixels: Arc::default(),
        }]);
        let detail = DetailCollection::from_bytes(&d256).expect("synthetic d256 parses");
        let bound = detail
            .bind_to_collection(&coll, &coll_bytes)
            .expect("synthetic d256 binds");

        let coll_id = FourCC(*b"thdc");
        let mut builder = SpriteAtlasBuilder::default();
        let bitmaps = [(0usize, 0usize)];
        let shared_palette = coll.palette.clone();

        let green_a = [[0x1000u16, 0xf000, 0x1000, 0], [0xaaaa, 0xbbbb, 0xcccc, 4]];
        let green_b = [[0x1000u16, 0xf000, 0x1000, 0], [0x1111, 0x2222, 0x3333, 6]];
        let blue = [[0x1000u16, 0x1000, 0xf000, 0], [0xaaaa, 0xbbbb, 0xcccc, 4]];

        let out_green_a = builder.decode_paletted(
            coll_id,
            &coll,
            Some(&bound),
            &bitmaps,
            &shared_palette,
            &green_a,
        );
        let out_blue = builder.decode_paletted(
            coll_id,
            &coll,
            Some(&bound),
            &bitmaps,
            &shared_palette,
            &blue,
        );
        let out_green_b = builder.decode_paletted(
            coll_id,
            &coll,
            Some(&bound),
            &bitmaps,
            &shared_palette,
            &green_b,
        );

        assert_eq!(out_green_a.len(), 1);
        assert_eq!(out_blue.len(), 1);
        assert_eq!(out_green_b.len(), 1);
        let img_green_a = builder.frame_refs[out_green_a[0].1].image_index;
        let img_blue = builder.frame_refs[out_blue[0].1].image_index;
        let img_green_b = builder.frame_refs[out_green_b[0].1].image_index;

        assert_ne!(img_green_a, img_blue);
        assert_ne!(
            builder.images[img_green_a].as_raw(),
            builder.images[img_blue].as_raw(),
        );
        assert_eq!(img_green_a, img_green_b);
        assert_eq!(builder.images.len(), 2);
    }

    #[test]
    fn deferred_hd_prescan_and_paletted_groups_allocate_dedicated_hue_slots_without_aliasing() {
        use mandrake_tag::tfl::gor::GorTagHeader;

        let orig_pixels = [1u8, 1, 1, 1];
        let orig_w = 2u16;
        let orig_h = 2u16;
        let orig_dims = (u32::from(orig_w) << 16) | u32::from(orig_h);
        let orig_crc = mandrake_tag::detail_collection::myth_crc32(&orig_pixels);

        let mut coll_bytes = vec![0u8; 0x140 + 0x80 + 0x34 + orig_pixels.len()];
        coll_bytes[0x60..0x64].copy_from_slice(&1i32.to_be_bytes());
        coll_bytes[0x64..0x68].copy_from_slice(&0i32.to_be_bytes());
        let ro = 0x140;
        coll_bytes[ro + 0x40..ro + 0x44].copy_from_slice(&0x80i32.to_be_bytes());
        coll_bytes[ro + 0x44..ro + 0x48]
            .copy_from_slice(&((0x34 + orig_pixels.len()) as i32).to_be_bytes());
        coll_bytes[ro + 0x4c..ro + 0x50].copy_from_slice(&orig_dims.to_be_bytes());
        let bo = 0x140 + 0x80;
        coll_bytes[bo..bo + 2].copy_from_slice(&(orig_w as i16).to_be_bytes());
        coll_bytes[bo + 2..bo + 4].copy_from_slice(&(orig_h as i16).to_be_bytes());
        coll_bytes[bo + 6..bo + 8].copy_from_slice(&0x0020u16.to_be_bytes());
        coll_bytes[bo + 0x34..bo + 0x34 + orig_pixels.len()].copy_from_slice(&orig_pixels);

        let hd_payload = [0x00u8, 0x3e, 0xfe, 0xff, 0x00];
        let mut d256 = vec![0u8; 0x40 + 0x80 + 0x34 + hd_payload.len()];
        d256[0x08..0x0c].copy_from_slice(&1i32.to_be_bytes());
        d256[0x0c..0x10].copy_from_slice(&0i32.to_be_bytes());
        d256[0x10..0x14].copy_from_slice(&0x80i32.to_be_bytes());
        let dro = 0x40;
        d256[dro + 0x40..dro + 0x44].copy_from_slice(&0x80u32.to_be_bytes());
        d256[dro + 0x44..dro + 0x48]
            .copy_from_slice(&((0x34 + hd_payload.len()) as u32).to_be_bytes());
        d256[dro + 0x50..dro + 0x52].copy_from_slice(&1u16.to_be_bytes());
        d256[dro + 0x52..dro + 0x54].copy_from_slice(&1u16.to_be_bytes());
        d256[dro + 0x54..dro + 0x58].copy_from_slice(&orig_crc.to_be_bytes());
        d256[dro + 0x64..dro + 0x68].copy_from_slice(&orig_dims.to_be_bytes());
        let dbo = 0x40 + 0x80;
        d256[dbo..dbo + 2].copy_from_slice(&1i16.to_be_bytes());
        d256[dbo + 2..dbo + 4].copy_from_slice(&1i16.to_be_bytes());
        d256[dbo + 6..dbo + 8].copy_from_slice(&0x0020u16.to_be_bytes());
        d256[dbo + 0x10..dbo + 0x12].copy_from_slice(&14u16.to_be_bytes());
        d256[dbo + 0x34..dbo + 0x34 + hd_payload.len()].copy_from_slice(&hd_payload);

        let coll_id = FourCC(*b"dhdc");
        let small = TagArchive::from_tfl_tags(
            "small",
            vec![(
                GorTagHeader {
                    name: "dhdc".into(),
                    name_bytes: [0; 32],
                    group: FourCC::new(*b".256"),
                    id: coll_id,
                    reserved: 0,
                    version: 1,
                    unknown_2c: 0,
                    flags: 0,
                    offset: 0,
                    size: coll_bytes.len() as u32,
                    user_data: 0,
                },
                coll_bytes,
            )],
        );
        let hd_pack = Arc::new(TagArchive::from_tfl_tags(
            "hd_pack",
            vec![(
                GorTagHeader {
                    name: "d256_dhdc".into(),
                    name_bytes: [0; 32],
                    group: FourCC::new(*b"d256"),
                    id: FourCC(*b"dhd0"),
                    reserved: 0,
                    version: 1,
                    unknown_2c: 0,
                    flags: 0,
                    offset: 0,
                    size: d256.len() as u32,
                    user_data: u32::from_be_bytes(coll_id.0),
                },
                d256,
            )],
        ));

        let frame0 = mandrake_tag::BitmapFrame {
            index: 0,
            name: "f0".to_string(),
            width: orig_w,
            height: orig_h,
            offset_x: 0,
            offset_y: 0,
            flags: 0x0002,
            pixel_data_offset: 0,
            pixel_data_size: orig_pixels.len(),
            pixels: Arc::from(orig_pixels.as_slice()),
            wide_pixels: Arc::default(),
        };
        let coll = Arc::new(make_test_hue_collection(vec![frame0.clone()]));
        let mut builder = SpriteAtlasBuilder::default();
        let base_idx = builder
            .upload_base(coll_id, &coll, 0, &frame0)
            .expect("base frame uploaded");
        assert_eq!(base_idx, 0);

        let deferred_hd_of = prescan_deferred_hd_bitmaps(
            &small,
            None,
            std::slice::from_ref(&hd_pack),
            &mut |id| (id == coll_id).then(|| Arc::clone(&coll)),
            &builder.atlas_of,
        );
        let mask = deferred_hd_of
            .get(&coll_id)
            .expect("prescan detects d256 replacement without full decode");
        assert_eq!(&**mask, &[true]);

        // All three hue sets share the exact 8-bit base palette (exercising both the
        // palette == coll.palette guard and masks_disjoint base aliasing), while green_a
        // and blue differ in 16-bit HD target_colors and green_b matches green_a after normalization.
        let shared_palette = coll.palette.clone();
        let green_a = [[0x1000u16, 0xf000, 0x1000, 0], [0xaaaa, 0xbbbb, 0xcccc, 4]];
        let green_b = [[0x1000u16, 0xf000, 0x1000, 0], [0x1111, 0x2222, 0x3333, 6]];
        let blue = [[0x1000u16, 0x1000, 0xf000, 0], [0xaaaa, 0xbbbb, 0xcccc, 4]];
        let bitmaps = [(0usize, base_idx)];
        let groups = [
            PalettedGroup {
                tag: 0usize,
                coll_id,
                coll: &coll,
                detail: None,
                deferred_hd_bitmaps: Some(mask),
                bitmaps: &bitmaps,
                palette: Cow::Borrowed(&shared_palette),
                target_colors: Cow::Borrowed(&green_a),
            },
            PalettedGroup {
                tag: 1usize,
                coll_id,
                coll: &coll,
                detail: None,
                deferred_hd_bitmaps: Some(mask),
                bitmaps: &bitmaps,
                palette: Cow::Borrowed(&shared_palette),
                target_colors: Cow::Borrowed(&blue),
            },
            PalettedGroup {
                tag: 2usize,
                coll_id,
                coll: &coll,
                detail: None,
                deferred_hd_bitmaps: Some(mask),
                bitmaps: &bitmaps,
                palette: Cow::Borrowed(&shared_palette),
                target_colors: Cow::Borrowed(&green_b),
            },
        ];
        let results = builder.decode_paletted_groups(&groups);
        assert_eq!(results.len(), 3);
        let idx_green_a = results[0].2;
        let idx_blue = results[1].2;
        let idx_green_b = results[2].2;

        assert_ne!(idx_green_a, base_idx);
        assert_ne!(idx_blue, base_idx);
        assert_ne!(idx_green_a, idx_blue);
        assert_eq!(idx_green_a, idx_green_b);
        assert_eq!(
            builder.images.len(),
            1,
            "8-bit placeholder image is shared without duplicate 8-bit decodes"
        );
    }

    #[test]
    fn collect_unit_sprites_includes_corpse_sequences_for_matching_collection() {
        let unit = FourCC::new(*b"warr");
        let core = FourCC::new(*b"wcor");
        let coll = FourCC::new(*b"wa01");
        let other_coll = FourCC::new(*b"othr");

        let seq_with = |atlas_index: usize| SequenceVisual {
            sequence: mandrake_tag::CollectionSequence {
                index: 0,
                name: String::new(),
                flags: 0,
                pixels_to_world: 1,
                num_views: 1,
                frames_per_view: 1,
                ticks_per_frame: 1,
                key_frame: -1,
                loop_frame: 0,
                bitmap_indices: vec![0],
                shadow_indices: vec![-1],
                bounds: mandrake_tag::SequenceBounds::default(),
            },
            frames: vec![FrameVisual {
                views: vec![Some(ViewSprite {
                    atlas_index,
                    world_size: [1.0, 1.0],
                })],
                ..FrameVisual::default()
            }],
            object_bounds: mandrake_tag::SequenceWorldBounds::default(),
        };

        let mut unit_visuals = BTreeMap::new();
        unit_visuals.insert(
            unit,
            UnitSpriteVisual {
                sequences: BTreeMap::from([(0usize, seq_with(10))]),
                ..UnitSpriteVisual::default()
            },
        );
        let unit_collections = BTreeMap::from([(unit, (core, coll))]);
        let mut corpse_sequences = FxHashMap::default();
        corpse_sequences.insert((coll, 5), seq_with(42));
        corpse_sequences.insert((other_coll, 5), seq_with(99));

        let collected = collect_unit_sprites(&unit_visuals, &unit_collections, &corpse_sequences);
        let sprites = collected.get(&unit).expect("unit sprites");
        assert!(sprites.contains(&10));
        assert!(sprites.contains(&42));
        assert!(!sprites.contains(&99));
    }

    #[test]
    fn collect_unit_archetypes_includes_spawned_monster_unit_tags_from_engine_groups() {
        let palette_unit = FourCC::new(*b"wamo");
        let veteran_unit = FourCC::new(*b"wam1");
        let mesh = MeshTag {
            mesh_id: FourCC::new(*b"test"),
            landscape_tag: FourCC::new(*b"test"),
            media_tag: FourCC::new(*b"test"),
            submesh_w: 1,
            submesh_h: 1,
            cell_width: 1,
            cell_height: 1,
            total_cells: 0,
            mesh_offset: 0,
            mesh_size: 0,
            cells: Vec::new(),
            palette_count: 1,
            palette_offset: 0,
            marker_count: 0,
            marker_offset: 0,
            palettes: vec![mandrake_tag::mesh::MarkerPaletteEntry {
                marker_type: 3,
                flags: 0,
                tag_id: palette_unit,
                user_data: [0; 24],
            }],
            markers: Vec::new(),
            string_list_tag: None,
            overhead_tag: None,
            pregame_story_tag: None,
            postgame_tag: None,
            next_mesh_id: None,
            landscape_shading: Default::default(),
            reverb: None,
        };

        let mut world = mandrake_sim::engine_rng::EngineWorld::default();
        let push_monster = |w: &mut mandrake_sim::engine_rng::EngineWorld, unit: u32| {
            let index = w.monsters.len();
            w.monsters.push(mandrake_sim::engine_rng::EngineMonster {
                index,
                identifier: index as i16 + 1,
                first_draw: 0,
                definition: 0,
                object: mandrake_sim::engine_rng::EngineObject::new(
                    index as i32,
                    FourCC::new(*b"test"),
                ),
                mode: 0,
                anim_state: 0,
                speed: 0,
                position: (0, 0),
                flags: 0,
                flags_8: 0,
                neighbours: 0,
                impassable: 0,
                ambient: None,
                unmodelled: None,
                mirrored: false,
                team: 0,
                owner: 0,
                facing: 0,
                formation: Default::default(),
                cell_link: 0,
                flying_height: 0,
            });
            w.combat.push(mandrake_sim::attack_ai::MonsterCombat {
                unit: (unit, 0),
                ..Default::default()
            });
        };
        push_monster(&mut world, u32::from_be_bytes(palette_unit.0));
        push_monster(&mut world, u32::from_be_bytes(veteran_unit.0));
        push_monster(&mut world, u32::from_be_bytes(veteran_unit.0));
        push_monster(&mut world, 0);
        push_monster(&mut world, u32::MAX);

        let eg = corpse::EngineDeathGroups::of(&world);
        assert_eq!(eg.monster_unit_tags(), &[veteran_unit, palette_unit]);

        let (without_eg, _, _) = collect_unit_archetypes_and_morphs(&mesh, None);
        assert_eq!(without_eg, vec![palette_unit]);

        let (with_eg, _, _) = collect_unit_archetypes_and_morphs(&mesh, Some(&eg));
        assert_eq!(with_eg, vec![palette_unit, veteran_unit]);
    }
}
