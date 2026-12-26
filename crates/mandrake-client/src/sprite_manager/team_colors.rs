use crate::fast_hash::FxHashMap;
use crate::team_colours;
use crate::unit_anim::{SequenceVisual, UnitSpriteVisual};
use mandrake_common::FourCC;
use mandrake_render::TextureAtlas;
use mandrake_tag::collection::{CollectionTag, CorePermutations};
use mandrake_tag::{BoundDetailCollection, TagArchive};
use std::borrow::Cow;
use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;
use tracing::info;

use super::atlas_builder::{PalettedGroup, SpriteAtlasBuilder, normalized_hd_target_colors};
use super::hd_subst::CollectedHdVariant;

type VariantTagMeta<K> = HashMap<(FourCC, K), (FourCC, Arc<[[u16; 4]]>)>;

pub(super) struct PaletteVariantContext<'a, 'f> {
    pub(super) core_archives: &'a [&'a TagArchive],
    pub(super) get_collection: &'f mut dyn FnMut(FourCC) -> Option<Arc<CollectionTag>>,
    pub(super) detail_of: &'a BTreeMap<FourCC, Arc<BoundDetailCollection>>,
    pub(super) deferred_hd_of: &'a BTreeMap<FourCC, Arc<[bool]>>,
    pub(super) atlas: &'f mut SpriteAtlasBuilder,
    pub(super) variant_out: Option<&'f mut Vec<CollectedHdVariant>>,
}

pub(super) fn decode_permuted_sprites_into(
    sources: &[(FourCC, FourCC)],
    drawn: &dyn Fn(FourCC, usize) -> bool,
    ctx: PaletteVariantContext<'_, '_>,
) -> BTreeMap<(FourCC, usize, usize), usize> {
    let PaletteVariantContext {
        core_archives,
        get_collection,
        detail_of,
        deferred_hd_of,
        atlas,
        mut variant_out,
    } = ctx;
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

pub(super) fn decode_flag_tables(
    tables: &team_colours::FlagTables,
    core_id: FourCC,
    coll_id: FourCC,
    ctx: PaletteVariantContext<'_, '_>,
) -> BTreeMap<(usize, i16), usize> {
    let PaletteVariantContext {
        core_archives,
        get_collection,
        detail_of,
        deferred_hd_of,
        atlas,
        mut variant_out,
    } = ctx;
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
    pub(super) coll_id: FourCC,
    coll: std::sync::Arc<CollectionTag>,
    pub(super) detail: Option<Arc<BoundDetailCollection>>,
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

pub(super) fn decode_team_rows_variants(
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

#[derive(Default)]
pub(crate) struct TeamSpriteCache {
    pub(super) sources: BTreeMap<FourCC, TeamUnitSprites>,
    pub(super) rows: std::collections::BTreeSet<(FourCC, i16)>,
    pub(super) index: FxHashMap<(FourCC, i16, usize), usize>,
    pub(crate) atlas: Option<TextureAtlas>,
}

pub(crate) const TEAM_CACHE_FLAG: u32 = 1 << 31;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum TeamSprite {
    Atlas(usize),
    Cache(usize),
}
