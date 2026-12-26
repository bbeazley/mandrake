use crate::corpse;
use mandrake_common::FourCC;
use mandrake_tag::MeshTag;
use std::collections::{BTreeMap, HashSet};

pub(super) fn scenery_only_core_permutations(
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

pub(super) fn raw_tag_ref(d: &[u8], o: usize) -> Option<FourCC> {
    let b: [u8; 4] = d.get(o..o + 4)?.try_into().ok()?;
    let v = u32::from_be_bytes(b);
    (v != 0 && v != u32::MAX).then_some(FourCC::new(b))
}

pub(super) struct MorphMonsTarget {
    pub(super) carrier: Option<FourCC>,
    pub(super) same_collection: bool,
    pub(super) target: FourCC,
}

pub(super) struct ArtifactAttackSequences {
    pub(super) carrier: Option<FourCC>,
    pub(super) same_collection: bool,
    pub(super) sequences: Vec<usize>,
}

pub(super) fn artifact_carrier_matches(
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

pub(super) fn matching_artifact_attack_sequences(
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

pub(super) fn extract_artifact_attack_sequences(arti: &[u8]) -> Option<ArtifactAttackSequences> {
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

pub(super) fn collect_unit_archetypes_and_morphs(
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
