use mandrake_common::FourCC;
use mandrake_rec::WORLD_UNITS_PER_CELL;
use mandrake_sim::attack_ai::AttackDefinition;
use mandrake_sim::engine_rng::{EngineMonster, EngineWorld, MonsterDefinition};
use mandrake_sim::projectile_groups::{ProjectileCatalog, lightning_tag};
use mandrake_tag::projectile::{
    DAMAGE_FLAG_AREA, DAMAGE_FLAG_DELAYED_EXPLOSION, PROJECTILE_FLAG_DETONATES_WITHOUT_TARGET,
    ProjectileDefinition,
};

pub const MONSTER_FLAG_UNCONTROLLABLE: u32 = 0x1000_0000;
pub const MONSTER_FLAG_INVISIBLE: u32 = 0x4000_0000;
pub const MONSTER_FLAG8_MAGICAL_INVISIBLE_MASK: u32 = 0x0000_001c;
pub const MONSTER_FLAG8_LOCKED_MASK: u32 = 0x0000_4100;
pub const MONSTER_FLAG8_NONCOMBATANT: u32 = 0x0008_0000;
pub const OBJECT_FLAG_MEDIA_SUBMERGED: u32 = 0x0000_0080;
pub const OBJECT_FLAG_NO_SHAPE: u32 = 0x0000_0200;
pub const PROJECTILE_FLAG_MEDIA_EXTINGUISHED: u32 = 0x0001_0000;
pub const MONSTER_MODE_DYING: u8 = 13;
pub const MONSTER_MODE_DEAD: u8 = 14;

pub const MELEE_RANGE_THRESHOLD_WU: i32 = 2 * WORLD_UNITS_PER_CELL + (WORLD_UNITS_PER_CELL / 2);
const MIN_SIGNIFICANT_AOE_RADIUS_WU: i32 = WORLD_UNITS_PER_CELL / 2;
const DEFAULT_EXPLOSIVE_BLAST_RADIUS_WU: i32 = 2 * WORLD_UNITS_PER_CELL;
const DEFAULT_PROJECTILE_SPEED_WU: i32 = 256;
const HIGH_DAMAGE_LINEAR_THRESHOLD: i32 = 256;
const MAX_PROJ_TREE_DEPTH: usize = 4;

const ATTACK_FLAG_SELF_UNTARGETED: u16 = 0x0040;
const ATTACK_FLAG_SPECIAL: u16 = 0x0080;
const ATTACK_FLAG3C_FRIENDLY_SPECIAL: u16 = 0x0001;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum UnitRole {
    MeleeVanguard,
    RangedDirect,
    ExplosiveArtillery,
    Detonator,
    HealerSupport,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UnitProfile {
    pub role: UnitRole,
    pub min_range: i32,
    pub max_range: i32,
    pub blast_radius: i32,
    pub projectile_speed: i32,
    pub unit_weight: i32,
    pub base_speed: i32,
    pub attack_recovery_ticks: i32,
    pub duds_in_water: bool,
    pub self_detonation_untargeted: bool,
    pub heal_untargeted: bool,
}

#[derive(Debug, Clone, Default)]
pub struct RoleCache {
    by_definition: Vec<Option<UnitProfile>>,
}

impl RoleCache {
    pub fn clear(&mut self) {
        self.by_definition.clear();
    }

    pub fn definition_profile(&mut self, world: &EngineWorld, def_idx: usize) -> UnitProfile {
        if self.by_definition.len() != world.monster_definitions.len() {
            self.by_definition.clear();
            self.by_definition
                .resize(world.monster_definitions.len(), None);
        }
        if let Some(Some(cached)) = self.by_definition.get(def_idx) {
            return *cached;
        }
        let profile = classify_definition(world, def_idx);
        if let Some(slot) = self.by_definition.get_mut(def_idx) {
            *slot = Some(profile);
        }
        profile
    }

    pub fn monster_profile(&mut self, world: &EngineWorld, monster_idx: usize) -> UnitProfile {
        let Some(m) = world.monsters.get(monster_idx) else {
            return default_melee_profile();
        };
        let base = self.definition_profile(world, m.definition);
        refine_monster_runtime_profile(world, monster_idx, base)
    }
}

pub fn is_monster_alive_and_present(m: &EngineMonster, def: &MonsterDefinition) -> bool {
    if m.identifier == 0
        || m.object.no_shape
        || m.object.flags & OBJECT_FLAG_NO_SHAPE != 0
        || matches!(m.mode, MONSTER_MODE_DYING | MONSTER_MODE_DEAD)
    {
        return false;
    }
    if (m.object.vitality as i16) <= 0 {
        return false;
    }
    if m.flags_8 & MONSTER_FLAG8_NONCOMBATANT != 0 {
        return false;
    }
    if def.ai.untargetable() || matches!(def.field_1b6, 5 | 6) {
        return false;
    }
    true
}

pub fn is_friendly_controllable(
    world: &EngineWorld,
    monster_idx: usize,
    bot_player_index: i16,
    bot_team: i16,
) -> bool {
    let Some(m) = world.monsters.get(monster_idx) else {
        return false;
    };
    let Some(def) = world.monster_definitions.get(m.definition) else {
        return false;
    };
    if !is_monster_alive_and_present(m, def) {
        return false;
    }
    if m.owner != bot_player_index && m.team != bot_team {
        return false;
    }
    if m.flags & (MONSTER_FLAG_UNCONTROLLABLE | MONSTER_FLAG_INVISIBLE) != 0 {
        return false;
    }
    if m.flags_8 & MONSTER_FLAG8_LOCKED_MASK != 0 {
        return false;
    }
    true
}

pub fn is_friendly_or_allied_present(
    world: &EngineWorld,
    monster_idx: usize,
    bot_team: i16,
) -> bool {
    let Some(m) = world.monsters.get(monster_idx) else {
        return false;
    };
    let Some(def) = world.monster_definitions.get(m.definition) else {
        return false;
    };
    if !is_monster_alive_and_present(m, def) {
        return false;
    }
    if m.flags & MONSTER_FLAG_INVISIBLE != 0 {
        return false;
    }
    m.team >= 0 && (m.team == bot_team || world.teams_are_allied(bot_team, m.team))
}

pub fn is_enemy_perceivable(world: &EngineWorld, monster_idx: usize, bot_team: i16) -> bool {
    let Some(m) = world.monsters.get(monster_idx) else {
        return false;
    };
    let Some(def) = world.monster_definitions.get(m.definition) else {
        return false;
    };
    if !is_monster_alive_and_present(m, def) {
        return false;
    }
    if m.team < 0 || m.team == bot_team || world.teams_are_allied(bot_team, m.team) {
        return false;
    }
    if m.flags & MONSTER_FLAG_INVISIBLE != 0 {
        return false;
    }
    if m.flags_8 & MONSTER_FLAG8_MAGICAL_INVISIBLE_MASK != 0 {
        return false;
    }
    if m.object.flags & OBJECT_FLAG_MEDIA_SUBMERGED != 0 {
        let (cx, cy) = (m.position.0 >> 9, m.position.1 >> 9);
        if world.cells.width > 0
            && world.cells.height > 0
            && cx >= 0
            && cy >= 0
            && cx < world.cells.width
            && cy < world.cells.height
        {
            let media_h = world
                .heights
                .get(world.cells.cell_index(cx, cy))
                .map_or(0, |h| i32::from(h.1));
            let top_bound = world
                .collections
                .get(&m.object.collection)
                .and_then(|hdrs| m.object.bounds(hdrs))
                .map_or(WORLD_UNITS_PER_CELL, |(_, _, top)| {
                    i32::from(top).max(WORLD_UNITS_PER_CELL / 2)
                });
            if media_h > m.object.z + top_bound {
                return false;
            }
        }
    }
    true
}

pub fn monster_combat_value(m: &EngineMonster, profile: &UnitProfile) -> i32 {
    let hp = i32::from(m.object.vitality as i16).max(0);
    let max_hp = i32::from(m.object.max_vitality as i16).max(hp).max(1);
    ((i64::from(hp) * i64::from(profile.unit_weight)) / i64::from(max_hp)).max(1) as i32
}

pub fn monster_hp_percent(m: &EngineMonster) -> i32 {
    let hp = i32::from(m.object.vitality as i16).max(0);
    let max_hp = i32::from(m.object.max_vitality as i16).max(hp).max(1);
    ((i64::from(hp) * 100) / i64::from(max_hp)) as i32
}

pub fn classify_monster(world: &EngineWorld, monster_idx: usize) -> UnitProfile {
    let Some(m) = world.monsters.get(monster_idx) else {
        return default_melee_profile();
    };
    let base = classify_definition(world, m.definition);
    refine_monster_runtime_profile(world, monster_idx, base)
}

pub fn classify_definition(world: &EngineWorld, def_idx: usize) -> UnitProfile {
    let Some(def) = world.monster_definitions.get(def_idx) else {
        return default_melee_profile();
    };

    let mut attacks: Vec<AttackDefinition> = def.ai.attacks.clone();
    if let Some(inv_group) = def.inventory
        && let Some(group) = world.catalog.groups.get(&inv_group)
    {
        for part in &group.parts {
            for proj_tag in [part.projectile, part.projectile_18].into_iter().flatten() {
                if let Some(arti_atk) = artifact_attack_for_projectile(&world.catalog, proj_tag) {
                    attacks.push(arti_atk);
                }
            }
        }
    }

    classify_from_attacks(def, &attacks, &world.catalog)
}

pub fn is_explosive_projectile(catalog: &ProjectileCatalog, proj_tag: FourCC) -> Option<i32> {
    let mut visited = [FourCC([0; 4]); MAX_PROJ_TREE_DEPTH + 1];
    let traits = inspect_projectile_tree(catalog, proj_tag, 0, &mut visited);
    if traits.is_explosive() {
        Some(traits.blast_radius.max(DEFAULT_EXPLOSIVE_BLAST_RADIUS_WU))
    } else {
        None
    }
}

pub fn is_projectile_extinguished_by_media(catalog: &ProjectileCatalog, proj_tag: FourCC) -> bool {
    catalog
        .projectiles
        .get(&proj_tag)
        .is_some_and(|p| p.flags & PROJECTILE_FLAG_MEDIA_EXTINGUISHED != 0)
}

pub fn is_high_damage_linear_projectile(catalog: &ProjectileCatalog, proj_tag: FourCC) -> bool {
    let Some(proj) = catalog.projectiles.get(&proj_tag) else {
        return false;
    };
    if proj.detonates_at_creation() || !proj.damage.deals_damage() {
        return false;
    }
    let max_dmg =
        i32::from(proj.damage.damage_lower_bound) + i32::from(proj.damage.damage_delta).max(0);
    max_dmg >= HIGH_DAMAGE_LINEAR_THRESHOLD
}

pub fn projectile_heals_or_artifact_heals(
    catalog: &ProjectileCatalog,
    proj_tag: FourCC,
) -> Option<AttackDefinition> {
    if let Some(atk) = artifact_attack_for_projectile(catalog, proj_tag)
        && attack_is_healing(catalog, &atk)
    {
        return Some(atk);
    }
    if let Some(proj) = catalog.projectiles.get(&proj_tag)
        && proj.damage.deals_damage()
        && proj.damage.damage_lower_bound < 0
    {
        let mut synth = AttackDefinition {
            flags: ATTACK_FLAG_SPECIAL,
            miss_fraction: 0,
            projectile: Some(proj_tag),
            minimum_range: 0,
            maximum_range: WORLD_UNITS_PER_CELL as i16,
            sequences: [(0, -1); 4],
            repetitions: 0,
            velocity: 0,
            velocity_delta: 0,
            error: 0,
            error_experience: 0,
            recovery: 0,
            recovery_experience: 0,
            flags_3c: ATTACK_FLAG3C_FRIENDLY_SPECIAL,
            mana: 0,
        };
        if proj.flags & PROJECTILE_FLAG_DETONATES_WITHOUT_TARGET != 0 {
            synth.flags |= ATTACK_FLAG_SELF_UNTARGETED;
        }
        return Some(synth);
    }
    None
}

fn refine_monster_runtime_profile(
    world: &EngineWorld,
    monster_idx: usize,
    mut base: UnitProfile,
) -> UnitProfile {
    if let Some(m) = world.monsters.get(monster_idx)
        && base.base_speed <= 0
    {
        base.base_speed = i32::from(m.speed).max(0);
    }
    let c = world.combat(monster_idx);
    if c.special >= 0
        && let Some((_, arti_raw)) = world.catalog.artifacts.get(c.special as usize)
        && arti_raw.len() >= 0x94
        && i32::from_be_bytes([arti_raw[0], arti_raw[1], arti_raw[2], arti_raw[3]]) & 1 != 0
    {
        let atk = AttackDefinition::at(arti_raw, 0x54);
        if attack_is_healing(&world.catalog, &atk) {
            base.role = UnitRole::HealerSupport;
            base.heal_untargeted = atk.flags & ATTACK_FLAG_SELF_UNTARGETED != 0;
            base.unit_weight = base.unit_weight.max(350);
            return base;
        }
    }

    for &obj_idx in std::iter::once(&c.carried).chain(c.inventory.objects().iter()) {
        if obj_idx == -1 {
            continue;
        }
        let Some(held) = world
            .projectiles
            .iter()
            .find(|p| p.object.index == i32::from(obj_idx))
        else {
            continue;
        };
        if let Some(heal_atk) = projectile_heals_or_artifact_heals(&world.catalog, held.definition)
        {
            base.role = UnitRole::HealerSupport;
            base.heal_untargeted = heal_atk.flags & ATTACK_FLAG_SELF_UNTARGETED != 0;
            base.unit_weight = base.unit_weight.max(350);
            return base;
        }
    }

    base
}

fn classify_from_attacks(
    def: &MonsterDefinition,
    attacks: &[AttackDefinition],
    catalog: &ProjectileCatalog,
) -> UnitProfile {
    let mut has_detonator = false;
    let mut det_untargeted = false;
    let mut det_blast = 0i32;

    let mut has_healer = false;
    let mut heal_untargeted = false;

    let mut has_explosive = false;
    let mut explosive_duds_in_water = false;
    let mut max_blast = 0i32;

    let mut best_combat_max_range = 0i32;
    let mut best_combat_min_range = 0i32;
    let mut best_proj_speed = 0i32;
    let mut best_recovery_ticks = 0i32;
    let mut has_non_suicide_ranged = false;

    for atk in attacks {
        if attack_is_healing(catalog, atk) {
            has_healer = true;
            heal_untargeted |= atk.flags & ATTACK_FLAG_SELF_UNTARGETED != 0;
            continue;
        }

        let mut visited = [FourCC([0; 4]); MAX_PROJ_TREE_DEPTH + 1];
        let traits = atk
            .projectile
            .map(|p| inspect_projectile_tree(catalog, p, 0, &mut visited))
            .unwrap_or_default();
        let media_extinguished = atk
            .projectile
            .is_some_and(|p| is_projectile_extinguished_by_media(catalog, p));

        let atk_max = i32::from(atk.maximum_range).max(0);
        let atk_min = i32::from(atk.minimum_range).max(0);
        let untargeted_self = atk.flags & ATTACK_FLAG_SELF_UNTARGETED != 0;

        let is_suicide_atk = (untargeted_self
            && (traits.deals_positive_damage
                || traits.detonates_without_target
                || traits.blast_radius > 0))
            || (traits.detonates_without_target
                && atk_max <= 3 * WORLD_UNITS_PER_CELL
                && (traits.blast_radius >= MIN_SIGNIFICANT_AOE_RADIUS_WU
                    || traits.has_bouncing_submunitions));

        if is_suicide_atk {
            has_detonator = true;
            det_untargeted |= untargeted_self;
            det_blast = det_blast.max(traits.blast_radius.max(3 * WORLD_UNITS_PER_CELL));
            continue;
        }

        if atk_max > MELEE_RANGE_THRESHOLD_WU {
            has_non_suicide_ranged = true;
        }
        if atk_max >= best_combat_max_range {
            best_combat_max_range = atk_max;
            best_combat_min_range = atk_min;
            best_recovery_ticks = i32::from(atk.recovery).max(0);
        }

        let speed = i32::from(atk.velocity)
            .max(traits.speed)
            .max(DEFAULT_PROJECTILE_SPEED_WU);
        best_proj_speed = best_proj_speed.max(speed);

        if traits.is_explosive() {
            has_explosive = true;
            explosive_duds_in_water |= media_extinguished;
            max_blast = max_blast.max(traits.blast_radius.max(DEFAULT_EXPLOSIVE_BLAST_RADIUS_WU));
        }
    }

    let role = if has_detonator && !has_non_suicide_ranged {
        UnitRole::Detonator
    } else if has_healer {
        UnitRole::HealerSupport
    } else if has_explosive {
        UnitRole::ExplosiveArtillery
    } else if best_combat_max_range > MELEE_RANGE_THRESHOLD_WU {
        UnitRole::RangedDirect
    } else {
        UnitRole::MeleeVanguard
    };

    let max_range = match role {
        UnitRole::Detonator => WORLD_UNITS_PER_CELL,
        _ if best_combat_max_range > 0 => best_combat_max_range,
        _ => WORLD_UNITS_PER_CELL,
    };
    let blast_radius = match role {
        UnitRole::Detonator => det_blast.max(3 * WORLD_UNITS_PER_CELL),
        UnitRole::ExplosiveArtillery => max_blast.max(DEFAULT_EXPLOSIVE_BLAST_RADIUS_WU),
        _ => 0,
    };
    let unit_weight = compute_unit_weight(def, role);

    UnitProfile {
        role,
        min_range: best_combat_min_range,
        max_range,
        blast_radius,
        projectile_speed: best_proj_speed.max(DEFAULT_PROJECTILE_SPEED_WU),
        unit_weight,
        base_speed: i32::from(def.speed).max(0),
        attack_recovery_ticks: best_recovery_ticks,
        duds_in_water: role == UnitRole::ExplosiveArtillery && explosive_duds_in_water,
        self_detonation_untargeted: det_untargeted,
        heal_untargeted,
    }
}

fn compute_unit_weight(def: &MonsterDefinition, role: UnitRole) -> i32 {
    let tag_cost = i32::from(def.ai.word(0x1f6));
    if tag_cost > 0 {
        return tag_cost * 100;
    }
    let base_hp = i32::from(def.object_vitality).max(200);
    let role_bonus = match role {
        UnitRole::MeleeVanguard => 100,
        UnitRole::RangedDirect => 150,
        UnitRole::ExplosiveArtillery => 250,
        UnitRole::Detonator => 150,
        UnitRole::HealerSupport => 200,
    };
    (base_hp / 2 + role_bonus).clamp(150, 2500)
}

fn attack_is_healing(catalog: &ProjectileCatalog, atk: &AttackDefinition) -> bool {
    if atk.flags & ATTACK_FLAG_SPECIAL != 0 && atk.flags_3c & ATTACK_FLAG3C_FRIENDLY_SPECIAL != 0 {
        return true;
    }
    if let Some(proj_tag) = atk.projectile
        && let Some(proj) = catalog.projectiles.get(&proj_tag)
    {
        return proj.damage.deals_damage() && proj.damage.damage_lower_bound < 0;
    }
    false
}

fn artifact_attack_for_projectile(
    catalog: &ProjectileCatalog,
    proj_tag: FourCC,
) -> Option<AttackDefinition> {
    let proj = catalog.projectiles.get(&proj_tag)?;
    let arti_bytes: [u8; 4] = proj.raw.get(0x78..0x7c)?.try_into().ok()?;
    let raw_val = u32::from_be_bytes(arti_bytes);
    if raw_val == 0 || raw_val == u32::MAX {
        return None;
    }
    let arti_tag = FourCC::new(arti_bytes);
    let (_, arti_raw) = catalog.artifacts.iter().find(|(t, _)| *t == arti_tag)?;
    if arti_raw.len() < 0x94 {
        return None;
    }
    let arti_flags = u32::from_be_bytes([arti_raw[0], arti_raw[1], arti_raw[2], arti_raw[3]]);
    if arti_flags & 1 == 0 {
        return None;
    }
    Some(AttackDefinition::at(arti_raw, 0x54))
}

#[derive(Debug, Clone, Copy, Default)]
struct ProjectileTraits {
    deals_positive_damage: bool,
    blast_radius: i32,
    area_flag: bool,
    has_chain_lightning: bool,
    has_bouncing_submunitions: bool,
    detonates_without_target: bool,
    speed: i32,
}

impl ProjectileTraits {
    fn is_explosive(&self) -> bool {
        self.blast_radius >= MIN_SIGNIFICANT_AOE_RADIUS_WU
            || (self.area_flag && self.blast_radius > 0)
            || self.has_chain_lightning
            || self.has_bouncing_submunitions
    }
}

fn inspect_projectile_tree(
    catalog: &ProjectileCatalog,
    proj_tag: FourCC,
    depth: usize,
    visited: &mut [FourCC; MAX_PROJ_TREE_DEPTH + 1],
) -> ProjectileTraits {
    if depth > MAX_PROJ_TREE_DEPTH || visited[..depth].contains(&proj_tag) {
        return ProjectileTraits::default();
    }
    let Some(proj) = catalog.projectiles.get(&proj_tag) else {
        return ProjectileTraits::default();
    };
    visited[depth] = proj_tag;

    let mut out = direct_projectile_traits(catalog, proj);

    for child_proj in [proj.projectile_14, proj.projectile_5c]
        .into_iter()
        .flatten()
    {
        let sub = inspect_projectile_tree(catalog, child_proj, depth + 1, visited);
        merge_sub_traits(&mut out, &sub, 1, false);
    }

    for group_tag in [proj.detonation_group]
        .into_iter()
        .chain(proj.groups)
        .flatten()
    {
        let Some(group) = catalog.groups.get(&group_tag) else {
            continue;
        };
        for part in &group.parts {
            let count = i32::from(part.count().0).max(1) + i32::from(part.count().1).max(0);
            for sub_tag in [part.projectile, part.projectile_18].into_iter().flatten() {
                let is_mobile_sub = catalog
                    .projectiles
                    .get(&sub_tag)
                    .is_some_and(|sp| !sp.detonates_at_creation());
                let sub = inspect_projectile_tree(catalog, sub_tag, depth + 1, visited);
                merge_sub_traits(&mut out, &sub, count, is_mobile_sub);
            }
        }
    }

    out
}

fn direct_projectile_traits(
    catalog: &ProjectileCatalog,
    proj: &ProjectileDefinition,
) -> ProjectileTraits {
    let dmg = proj.damage;
    let positive_dmg = dmg.deals_damage()
        && (dmg.damage_lower_bound > 0 || dmg.damage_delta > 0)
        && dmg.damage_lower_bound >= 0;
    let area_flag = dmg.flags & (DAMAGE_FLAG_AREA | DAMAGE_FLAG_DELAYED_EXPLOSION) != 0;
    let radius = if dmg.deals_damage() && dmg.damage_lower_bound >= 0 {
        i32::from(dmg.radius_lower_bound).max(0) + i32::from(dmg.radius_delta).max(0)
    } else {
        0
    };
    let has_lightning = lightning_tag(proj).is_some()
        || catalog.lightnings.contains_key(&proj.tag_id)
        || (proj.flags & 0x0100_0000 != 0);

    ProjectileTraits {
        deals_positive_damage: positive_dmg,
        blast_radius: radius,
        area_flag,
        has_chain_lightning: has_lightning,
        has_bouncing_submunitions: false,
        detonates_without_target: proj.flags & PROJECTILE_FLAG_DETONATES_WITHOUT_TARGET != 0,
        speed: i32::from(proj.speed).max(0),
    }
}

fn merge_sub_traits(
    dst: &mut ProjectileTraits,
    sub: &ProjectileTraits,
    spawn_count: i32,
    is_mobile_sub: bool,
) {
    dst.deals_positive_damage |= sub.deals_positive_damage;
    dst.blast_radius = dst.blast_radius.max(sub.blast_radius);
    dst.area_flag |= sub.area_flag;
    dst.has_chain_lightning |= sub.has_chain_lightning;
    dst.detonates_without_target |= sub.detonates_without_target;
    if is_mobile_sub
        && sub.deals_positive_damage
        && (spawn_count > 1 || sub.blast_radius > 0 || sub.area_flag)
    {
        dst.has_bouncing_submunitions = true;
    }
    dst.has_bouncing_submunitions |= sub.has_bouncing_submunitions;
}

fn default_melee_profile() -> UnitProfile {
    UnitProfile {
        role: UnitRole::MeleeVanguard,
        min_range: 0,
        max_range: WORLD_UNITS_PER_CELL,
        blast_radius: 0,
        projectile_speed: DEFAULT_PROJECTILE_SPEED_WU,
        unit_weight: 200,
        base_speed: 12,
        attack_recovery_ticks: 15,
        duds_in_water: false,
        self_detonation_untargeted: false,
        heal_untargeted: false,
    }
}
