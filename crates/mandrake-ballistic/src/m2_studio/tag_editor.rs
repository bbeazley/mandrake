use anyhow::{Context, Result, anyhow};
use mandrake_common::FourCC;
use mandrake_tag::map_action::MeshMapActions;
use mandrake_tag::media::MediaDefinition;
use mandrake_tag::mesh::{MarkerEntry, MeshTag};
use mandrake_tag::object::{
    OBJECT_FLAG_FOLLOWS_GROUND, OBJECT_FLAG_NO_OBJECT_COLLISIONS, OBJECT_FLAG_SELECTION_FRAME,
    OBJECT_FLAG_VITALITY_BAR, ObjectDefinition, ObjectPhysics,
};
use mandrake_tag::projectile::{
    DAMAGE_FLAG_AREA, DAMAGE_FLAG_DELAYED_EXPLOSION, DAMAGE_FLAG_PROJECTILE,
    PROJECTILE_DAMAGE_OFFSET, PROJECTILE_FLAG_DETONATES_AT_CREATION,
    PROJECTILE_FLAG_DETONATES_WITHOUT_TARGET, ProjectileDefinition,
};
use mandrake_tag::scenery::SceneryTag;
use mandrake_tag::stli::StringListTag;
use mandrake_tag::unit::{
    MONSTER_ATTACK_COUNT_OFFSET, MONSTER_ATTACK_SIZE, MONSTER_ATTACKS_OFFSET, MONSTER_FLAG_FLYING,
    MONSTER_FLAG_SPEED_DECIDES_IMPASSABLE, MONSTER_IMPACT_GROUP_OFFSET, MONSTER_SOUND_SLOTS,
    MONSTER_SOUND_TYPES_OFFSET, MONSTER_SOUNDS_OFFSET, UnitTag,
};
use mandrake_tag::{CollectionTag, GeometryTag, ModelTag, SoundTag};

use crate::tag_editors::gameplay_editors::TagEditUndo;

const MESH_FOG_COLOR_OFFSET: usize = 0x1f0;
const MESH_FOG_DENSITY_OFFSET: usize = 0x1f8;
const MESH_MARKER_COUNT_OFFSET: usize = 52;
const MESH_MARKER_TABLE_OFFSET_OFFSET: usize = 56;
const MESH_MAX_MARKERS_PER_CELL_SAFE: usize = 64;

#[derive(Clone, Debug, PartialEq)]
pub struct M2EditableMesh {
    pub tag_id: FourCC,
    pub landscape_tag: FourCC,
    pub media_tag: FourCC,
    pub string_list_tag: Option<FourCC>,
    pub overhead_tag: Option<FourCC>,
    pub postgame_tag: Option<FourCC>,
    pub pregame_story_tag: Option<FourCC>,
    pub next_mesh_id: Option<FourCC>,
    pub ambient_sound_tag: Option<FourCC>,
    pub flags: u32,
    pub reverb: i32,
    pub fog_color: [u16; 3],
    pub fog_density: f32,
    pub dark_weight: i16,
    pub light_weight: i16,
    pub dark_color: [u16; 3],
    pub light_color: [u16; 3],
    pub transition: u32,
    pub markers: Vec<MarkerEntry>,
    pub raw: Vec<u8>,
}

impl M2EditableMesh {
    pub fn from_bytes(tag_id: FourCC, data: &[u8]) -> Result<Self> {
        let parsed = MeshTag::from_bytes(data).map_err(|e| anyhow!("mesh parse error: {e}"))?;
        let reverb = parsed.reverb.unwrap_or(0);
        let ambient_sound_tag = MeshTag::ambient_sound_tag_from_bytes(data);
        let flags = MeshTag::flags_from_bytes(data);
        Ok(Self {
            tag_id,
            landscape_tag: parsed.landscape_tag,
            media_tag: parsed.media_tag,
            string_list_tag: parsed.string_list_tag,
            overhead_tag: parsed.overhead_tag,
            postgame_tag: parsed.postgame_tag,
            pregame_story_tag: parsed.pregame_story_tag,
            next_mesh_id: parsed.next_mesh_id,
            ambient_sound_tag,
            flags,
            reverb,
            fog_color: parsed.landscape_shading.fog.color,
            fog_density: parsed.landscape_shading.fog.density(),
            dark_weight: parsed.landscape_shading.dark_weight,
            light_weight: parsed.landscape_shading.light_weight,
            dark_color: parsed.landscape_shading.dark_color,
            light_color: parsed.landscape_shading.light_color,
            transition: parsed.landscape_shading.transition,
            markers: parsed.markers,
            raw: data.to_vec(),
        })
    }

    pub fn to_bytes(&self) -> Result<Vec<u8>> {
        if self.raw.len() < MeshTag::HEADER_SIZE {
            anyhow::bail!("mesh buffer too short");
        }
        let mut out = self.raw.clone();
        out[0..4].copy_from_slice(&self.landscape_tag.0);
        out[4..8].copy_from_slice(&self.media_tag.0);
        write_be_u32(&mut out, MeshTag::FLAGS_OFFSET, self.flags);
        write_be_i16(&mut out, 0x58, self.dark_weight);
        write_be_i16(&mut out, 0x5a, self.light_weight);
        for (i, c) in self.dark_color.iter().enumerate() {
            write_be_u16(&mut out, 0x5c + 2 * i, *c);
        }
        for (i, c) in self.light_color.iter().enumerate() {
            write_be_u16(&mut out, 0x64 + 2 * i, *c);
        }
        write_be_u32(&mut out, 0x6c, self.transition);
        write_opt_fourcc(
            &mut out,
            MeshTag::AMBIENT_SOUND_TAG_OFFSET,
            self.ambient_sound_tag,
        );
        write_opt_fourcc(&mut out, 140, self.string_list_tag);
        write_opt_fourcc(&mut out, 144, self.postgame_tag);
        write_opt_fourcc(&mut out, 148, self.pregame_story_tag);
        write_opt_fourcc(&mut out, 152, self.overhead_tag);
        write_opt_fourcc(&mut out, 156, self.next_mesh_id);
        write_be_i32(&mut out, MeshTag::REVERB_OFFSET, self.reverb);
        for (i, c) in self.fog_color.iter().enumerate() {
            write_be_u16(&mut out, MESH_FOG_COLOR_OFFSET + 2 * i, *c);
        }
        let density = if self.fog_density.is_finite() {
            self.fog_density.max(0.0)
        } else {
            0.0
        };
        write_be_u32(&mut out, MESH_FOG_DENSITY_OFFSET, density.to_bits());

        let m_count = u32::from_be_bytes([
            out[MESH_MARKER_COUNT_OFFSET],
            out[MESH_MARKER_COUNT_OFFSET + 1],
            out[MESH_MARKER_COUNT_OFFSET + 2],
            out[MESH_MARKER_COUNT_OFFSET + 3],
        ]) as usize;
        let m_off = u32::from_be_bytes([
            out[MESH_MARKER_TABLE_OFFSET_OFFSET],
            out[MESH_MARKER_TABLE_OFFSET_OFFSET + 1],
            out[MESH_MARKER_TABLE_OFFSET_OFFSET + 2],
            out[MESH_MARKER_TABLE_OFFSET_OFFSET + 3],
        ]) as usize;
        if m_count == self.markers.len() && m_count > 0 {
            let start = MeshTag::HEADER_SIZE + m_off;
            if let Some(table) = out.get_mut(start..start + m_count * MarkerEntry::SIZE) {
                for (i, marker) in self.markers.iter().enumerate() {
                    let rec = &mut table[i * MarkerEntry::SIZE..(i + 1) * MarkerEntry::SIZE];
                    write_be_u32(rec, 0, marker.flags);
                    write_be_i16(rec, 4, marker.marker_type);
                    write_be_i16(rec, 6, marker.palette_index);
                    write_be_i16(rec, 8, marker.marker_id);
                    write_be_i16(rec, 10, marker.difficulty_flags);
                    write_be_i32(rec, 12, marker.x);
                    write_be_i32(rec, 16, marker.y);
                    write_be_i32(rec, 20, marker.z);
                    write_be_i16(rec, 24, marker.yaw);
                    write_be_i16(rec, 26, marker.pitch);
                    write_be_i16(rec, 28, marker.roll);
                    let mut td = marker.type_data;
                    td[0..2].copy_from_slice(&marker.yaw.to_be_bytes());
                    td[2..4].copy_from_slice(&marker.pitch.to_be_bytes());
                    rec[32..64].copy_from_slice(&td);
                }
            }
        }
        Ok(out)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct M2EditableMonster {
    pub tag_id: FourCC,
    pub flags: u32,
    pub animation_collection: FourCC,
    pub standing_sequence: i16,
    pub moving_sequence: i16,
    pub vitality: u32,
    pub movement_speed: u32,
    pub size: u32,
    pub object_tag: Option<FourCC>,
    pub primary_projectile: Option<FourCC>,
    pub impact_group: Option<FourCC>,
    pub attack_count: i16,
    pub sounds: [Option<FourCC>; MONSTER_SOUND_SLOTS],
    pub raw: Vec<u8>,
}

impl M2EditableMonster {
    pub fn from_bytes(tag_id: FourCC, data: &[u8]) -> Result<Self> {
        let parsed =
            UnitTag::from_mons_bytes(data).map_err(|e| anyhow!("mons parse error: {e}"))?;
        let flags = u32::from_be_bytes([data[0], data[1], data[2], data[3]]);
        let attack_count = i16::from_be_bytes([
            data[MONSTER_ATTACK_COUNT_OFFSET],
            data[MONSTER_ATTACK_COUNT_OFFSET + 1],
        ]);
        Ok(Self {
            tag_id,
            flags,
            animation_collection: parsed.animation_collection,
            standing_sequence: parsed.standing_sequence,
            moving_sequence: parsed.moving_sequence,
            vitality: parsed.vitality,
            movement_speed: parsed.movement_speed,
            size: parsed.size,
            object_tag: parsed.object_tag,
            primary_projectile: parsed.attack_projectiles.first().copied().flatten(),
            impact_group: parsed.impact_group,
            attack_count,
            sounds: parsed.sounds,
            raw: data.to_vec(),
        })
    }

    pub fn to_bytes(&self) -> Result<Vec<u8>> {
        if self.raw.len() < 1024 {
            anyhow::bail!("mons buffer shorter than 1024 bytes");
        }
        let mut out = self.raw.clone();
        write_be_u32(&mut out, 0x00, self.flags);
        out[0x04..0x08].copy_from_slice(&self.animation_collection.0);
        write_be_i16(&mut out, 0x08, self.standing_sequence);
        write_be_i16(&mut out, 0x0a, self.moving_sequence);
        write_be_u32(&mut out, 0x6c, self.vitality);
        write_be_u32(&mut out, 0x70, self.movement_speed);
        write_be_u32(&mut out, 0x78, self.size);
        write_opt_fourcc(&mut out, 0x84, self.object_tag);
        if self.attack_count > 0 {
            write_opt_fourcc(
                &mut out,
                MONSTER_ATTACKS_OFFSET + 4,
                self.primary_projectile,
            );
        }
        write_opt_fourcc(&mut out, MONSTER_IMPACT_GROUP_OFFSET, self.impact_group);
        for (i, slot) in self.sounds.iter().enumerate() {
            write_opt_fourcc(&mut out, MONSTER_SOUNDS_OFFSET + 4 * i, *slot);
        }
        Ok(out)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct M2EditableUnit {
    pub tag_id: FourCC,
    pub monster_tag_id: FourCC,
    pub collection_ref_tag: FourCC,
    pub raw: Vec<u8>,
}

impl M2EditableUnit {
    pub fn from_bytes(tag_id: FourCC, data: &[u8]) -> Result<Self> {
        let parsed =
            UnitTag::from_unit_bytes(data).map_err(|e| anyhow!("unit parse error: {e}"))?;
        Ok(Self {
            tag_id,
            monster_tag_id: parsed.monster_tag_id,
            collection_ref_tag: parsed.collection_ref_tag,
            raw: data.to_vec(),
        })
    }

    pub fn to_bytes(&self) -> Result<Vec<u8>> {
        if self.raw.len() < 8 {
            anyhow::bail!("unit buffer shorter than 8 bytes");
        }
        let mut out = self.raw.clone();
        out[0..4].copy_from_slice(&self.monster_tag_id.0);
        out[4..8].copy_from_slice(&self.collection_ref_tag.0);
        Ok(out)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct M2EditableProjectile {
    pub tag_id: FourCC,
    pub flags: u32,
    pub collection: Option<FourCC>,
    pub sequences: [i16; 3],
    pub detonation_group: Option<FourCC>,
    pub object: Option<FourCC>,
    pub speed: i16,
    pub speed_delta: i16,
    pub velocity_error: i16,
    pub impact_frequency: u16,
    pub collision_chance: u16,
    pub flight_sound: Option<FourCC>,
    pub rebound_sound: Option<FourCC>,
    pub lifetime: i16,
    pub lifetime_delta: i16,
    pub damage_type: i16,
    pub damage_flags: u16,
    pub damage_lower_bound: i16,
    pub damage_delta: i16,
    pub radius_lower_bound: i16,
    pub radius_delta: i16,
    pub raw: Vec<u8>,
}

impl M2EditableProjectile {
    pub fn from_bytes(tag_id: FourCC, data: &[u8]) -> Result<Self> {
        let parsed = ProjectileDefinition::from_bytes(tag_id, data)
            .map_err(|e| anyhow!("proj parse error: {e}"))?;
        Ok(Self {
            tag_id,
            flags: parsed.flags,
            collection: parsed.collection,
            sequences: parsed.sequences,
            detonation_group: parsed.detonation_group,
            object: parsed.object,
            speed: parsed.speed,
            speed_delta: parsed.speed_delta,
            velocity_error: parsed.velocity_error,
            impact_frequency: parsed.impact_frequency,
            collision_chance: parsed.collision_chance,
            flight_sound: parsed.flight_sound,
            rebound_sound: parsed.rebound_sound,
            lifetime: parsed.lifetime,
            lifetime_delta: parsed.lifetime_delta,
            damage_type: parsed.damage.damage_type,
            damage_flags: parsed.damage.flags,
            damage_lower_bound: parsed.damage.damage_lower_bound,
            damage_delta: parsed.damage.damage_delta,
            radius_lower_bound: parsed.damage.radius_lower_bound,
            radius_delta: parsed.damage.radius_delta,
            raw: data.to_vec(),
        })
    }

    pub fn to_bytes(&self) -> Result<Vec<u8>> {
        if self.raw.len() < mandrake_tag::projectile::PROJECTILE_DEFINITION_SIZE {
            anyhow::bail!("proj buffer shorter than 256 bytes");
        }
        let mut out = self.raw.clone();
        write_be_u32(&mut out, 0x00, self.flags);
        write_opt_fourcc(&mut out, 0x04, self.collection);
        if self.collection.is_some() {
            write_be_i16(&mut out, 0x08, self.sequences[0]);
            write_be_i16(&mut out, 0x0a, self.sequences[1]);
            write_be_i16(&mut out, 0x0c, self.sequences[2]);
        }
        write_opt_fourcc(&mut out, 0x10, self.detonation_group);
        write_opt_fourcc(&mut out, 0x1c, self.object);
        write_be_i16(&mut out, 0x20, self.speed);
        write_be_i16(&mut out, 0x22, self.speed_delta);
        write_be_i16(&mut out, 0x24, self.velocity_error);
        write_be_u16(&mut out, 0x2a, self.impact_frequency);
        write_be_u16(&mut out, 0x2c, self.collision_chance);
        write_opt_fourcc(&mut out, 0x3c, self.flight_sound);
        write_opt_fourcc(&mut out, 0x40, self.rebound_sound);
        write_be_i16(&mut out, 0x50, self.lifetime);
        write_be_i16(&mut out, 0x52, self.lifetime_delta);
        write_be_i16(&mut out, PROJECTILE_DAMAGE_OFFSET, self.damage_type);
        write_be_u16(&mut out, PROJECTILE_DAMAGE_OFFSET + 2, self.damage_flags);
        write_be_i16(
            &mut out,
            PROJECTILE_DAMAGE_OFFSET + 4,
            self.damage_lower_bound,
        );
        write_be_i16(&mut out, PROJECTILE_DAMAGE_OFFSET + 6, self.damage_delta);
        write_be_i16(
            &mut out,
            PROJECTILE_DAMAGE_OFFSET + 8,
            self.radius_lower_bound,
        );
        write_be_i16(&mut out, PROJECTILE_DAMAGE_OFFSET + 10, self.radius_delta);
        Ok(out)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct M2EditableObject {
    pub tag_id: FourCC,
    pub flags: u16,
    pub gravity: i16,
    pub elasticity: i16,
    pub terminal_velocity: i16,
    pub vitality: u16,
    pub vitality_delta: i16,
    pub scale: u16,
    pub scale_delta: i16,
    pub damage_threshold: i16,
    pub raw: Vec<u8>,
}

impl M2EditableObject {
    pub fn from_bytes(tag_id: FourCC, data: &[u8]) -> Result<Self> {
        let def = ObjectDefinition::from_bytes(tag_id, data)
            .map_err(|e| anyhow!("obje parse error: {e}"))?;
        let phys = ObjectPhysics::from_bytes(data)
            .map_err(|e| anyhow!("obje physics parse error: {e}"))?;
        Ok(Self {
            tag_id,
            flags: def.flags,
            gravity: phys.gravity,
            elasticity: phys.elasticity,
            terminal_velocity: phys.terminal_velocity,
            vitality: def.vitality,
            vitality_delta: def.vitality_delta,
            scale: def.scale,
            scale_delta: def.scale_delta,
            damage_threshold: phys.damage_threshold,
            raw: data.to_vec(),
        })
    }

    pub fn to_bytes(&self) -> Result<Vec<u8>> {
        if self.raw.len() < mandrake_tag::object::OBJECT_DEFINITION_SIZE {
            anyhow::bail!("obje buffer shorter than 64 bytes");
        }
        let mut out = self.raw.clone();
        write_be_u16(&mut out, 0x00, self.flags);
        write_be_i16(&mut out, 0x02, self.gravity);
        write_be_i16(&mut out, 0x04, self.elasticity);
        write_be_i16(&mut out, 0x06, self.terminal_velocity);
        write_be_u16(&mut out, 0x08, self.vitality);
        write_be_i16(&mut out, 0x0a, self.vitality_delta);
        write_be_u16(&mut out, 0x0c, self.scale);
        write_be_i16(&mut out, 0x0e, self.scale_delta);
        write_be_i16(&mut out, 0x30, self.damage_threshold);
        Ok(out)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct M2EditableScenery {
    pub tag_id: FourCC,
    pub flags: u32,
    pub collection_tag: FourCC,
    pub object_tag: Option<FourCC>,
    pub projectile_tag: Option<FourCC>,
    pub sequence_index: i16,
    pub destroyed_sequence_index: i16,
    pub raw: Vec<u8>,
}

impl M2EditableScenery {
    pub fn from_bytes(tag_id: FourCC, data: &[u8]) -> Result<Self> {
        let parsed = SceneryTag::from_bytes(data).map_err(|e| anyhow!("scen parse error: {e}"))?;
        Ok(Self {
            tag_id,
            flags: parsed.flags,
            collection_tag: parsed.collection_tag,
            object_tag: parsed.object_tag,
            projectile_tag: parsed.projectile_tag,
            sequence_index: parsed.sequence_index,
            destroyed_sequence_index: parsed.destroyed_sequence_index,
            raw: data.to_vec(),
        })
    }

    pub fn to_bytes(&self) -> Result<Vec<u8>> {
        if self.raw.len() < SceneryTag::SIZE {
            anyhow::bail!("scen buffer shorter than 128 bytes");
        }
        let mut out = self.raw.clone();
        write_be_u32(&mut out, 0x00, self.flags);
        out[0x04..0x08].copy_from_slice(&self.collection_tag.0);
        write_opt_fourcc(&mut out, 0x08, self.object_tag);
        write_opt_fourcc(&mut out, 28, self.projectile_tag);
        write_be_i16(&mut out, 40, self.sequence_index);
        write_be_i16(&mut out, 42, self.destroyed_sequence_index);
        Ok(out)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum M2TagEditorKind {
    Mesh(M2EditableMesh),
    Monster(M2EditableMonster),
    Unit(M2EditableUnit),
    Projectile(M2EditableProjectile),
    Object(M2EditableObject),
    Scenery(M2EditableScenery),
}

pub struct M2TagEditorSession {
    pub state: M2TagEditorKind,
    pub undo: TagEditUndo<M2TagEditorKind>,
    pub dirty: bool,
    pub selected_marker: Option<usize>,
}

impl M2TagEditorSession {
    pub fn supports_group(group: FourCC) -> bool {
        matches!(
            &group.0,
            b"mesh" | b"mons" | b"unit" | b"proj" | b"obje" | b"scen"
        )
    }

    pub fn from_bytes(group: FourCC, id: FourCC, bytes: &[u8]) -> Result<Option<Self>> {
        let state = match &group.0 {
            b"mesh" => M2TagEditorKind::Mesh(M2EditableMesh::from_bytes(id, bytes)?),
            b"mons" => M2TagEditorKind::Monster(M2EditableMonster::from_bytes(id, bytes)?),
            b"unit" => M2TagEditorKind::Unit(M2EditableUnit::from_bytes(id, bytes)?),
            b"proj" => M2TagEditorKind::Projectile(M2EditableProjectile::from_bytes(id, bytes)?),
            b"obje" => M2TagEditorKind::Object(M2EditableObject::from_bytes(id, bytes)?),
            b"scen" => M2TagEditorKind::Scenery(M2EditableScenery::from_bytes(id, bytes)?),
            _ => return Ok(None),
        };
        Ok(Some(Self {
            state,
            undo: TagEditUndo::default(),
            dirty: false,
            selected_marker: None,
        }))
    }

    pub fn commit(&mut self, before: M2TagEditorKind) {
        if before != self.state {
            self.undo.record(before, &self.state);
            self.dirty = true;
        }
    }

    pub fn can_undo(&self) -> bool {
        self.undo.can_undo()
    }

    pub fn can_redo(&self) -> bool {
        self.undo.can_redo()
    }

    pub fn undo(&mut self) -> bool {
        if self.undo.undo(&mut self.state) {
            self.dirty = true;
            true
        } else {
            false
        }
    }

    pub fn redo(&mut self) -> bool {
        if self.undo.redo(&mut self.state) {
            self.dirty = true;
            true
        } else {
            false
        }
    }

    pub fn serialize_bytes(&self) -> Result<Vec<u8>> {
        match &self.state {
            M2TagEditorKind::Mesh(m) => m.to_bytes(),
            M2TagEditorKind::Monster(m) => m.to_bytes(),
            M2TagEditorKind::Unit(u) => u.to_bytes(),
            M2TagEditorKind::Projectile(p) => p.to_bytes(),
            M2TagEditorKind::Object(o) => o.to_bytes(),
            M2TagEditorKind::Scenery(s) => s.to_bytes(),
        }
    }
}

pub fn inspect_m2_summary(group: FourCC, id: FourCC, data: &[u8]) -> Vec<(&'static str, String)> {
    let mut rows = Vec::new();
    rows.push(("Tag", format!("{group}:{id}")));
    rows.push(("Bytes", format!("{} B", data.len())));
    match &group.0 {
        b"mesh" => {
            if let Ok(m) = MeshTag::from_bytes(data) {
                rows.push(("Landscape (.256)", m.landscape_tag.to_string()));
                rows.push(("Media (medi)", m.media_tag.to_string()));
                rows.push(("Cells", format!("{} x {}", m.cell_width, m.cell_height)));
                rows.push((
                    "Palettes / Markers",
                    format!("{} / {}", m.palettes.len(), m.markers.len()),
                ));
                if let Ok(ma) = MeshMapActions::from_mesh_bytes(data) {
                    rows.push(("Map Actions", ma.actions.len().to_string()));
                }
            }
        }
        b".256" => {
            if let Ok(c) = CollectionTag::from_bytes(data) {
                rows.push(("Bitmaps", c.bitmap_count.to_string()));
                rows.push(("Sequences", c.sequences.len().to_string()));
                rows.push(("Color Tables", c.color_table.len().to_string()));
            }
        }
        b"mode" => {
            if let Ok(m) = ModelTag::from_bytes(data) {
                rows.push(("Geometry (geom)", m.geometry_tag.to_string()));
                rows.push(("Permutations", m.permutations.len().to_string()));
            }
        }
        b"geom" => {
            if let Ok(g) = GeometryTag::from_bytes(data) {
                rows.push(("Texture", g.texture_tag.to_string()));
                rows.push(("Vertices", g.vertices.len().to_string()));
                rows.push(("Surfaces", g.surfaces.len().to_string()));
            }
        }
        b"medi" => {
            if let Ok(med) = MediaDefinition::from_bytes(id, data) {
                if let Some(c) = med.collection_reference {
                    rows.push(("Collection Ref", c.to_string()));
                }
                rows.push(("Wobble Amp", format!("{:?}", med.wobble_amplitude)));
                rows.push(("Wobble Freq", format!("{:?}", med.wobble_frequency)));
            }
        }
        b"soun" => {
            if let Ok(s) = SoundTag::from_bytes(data) {
                rows.push(("Permutations", s.permutations.len().to_string()));
            }
        }
        b"stli" => {
            if let Ok(st) = StringListTag::from_bytes(data) {
                rows.push(("Strings", st.strings.len().to_string()));
                for (i, line) in st.strings.iter().take(6).enumerate() {
                    rows.push(("Line", format!("[{i}] {line}")));
                }
            }
        }
        b"core" | b"coll" if data.len() >= 4 => {
            let target = FourCC([data[0], data[1], data[2], data[3]]);
            rows.push(("Target .256", target.to_string()));
        }
        _ => {}
    }
    let _ = (
        MONSTER_ATTACK_SIZE,
        MONSTER_SOUND_TYPES_OFFSET,
        MONSTER_FLAG_FLYING,
        MONSTER_FLAG_SPEED_DECIDES_IMPASSABLE,
        PROJECTILE_FLAG_DETONATES_AT_CREATION,
        PROJECTILE_FLAG_DETONATES_WITHOUT_TARGET,
        DAMAGE_FLAG_AREA,
        DAMAGE_FLAG_DELAYED_EXPLOSION,
        DAMAGE_FLAG_PROJECTILE,
        OBJECT_FLAG_SELECTION_FRAME,
        OBJECT_FLAG_VITALITY_BAR,
        OBJECT_FLAG_FOLLOWS_GROUND,
        OBJECT_FLAG_NO_OBJECT_COLLISIONS,
        MESH_MAX_MARKERS_PER_CELL_SAFE,
    );
    rows
}

pub fn render_m2_tag_editor_ui(
    ui: &mut egui::Ui,
    session: &mut M2TagEditorSession,
    read_only: bool,
) -> bool {
    let mut dirty_now = false;
    let before = session.state.clone();
    ui.add_enabled_ui(!read_only, |ui| match &mut session.state {
        M2TagEditorKind::Mesh(m) => {
            egui::Grid::new("m2_edit_mesh_grid")
                .num_columns(2)
                .spacing([10.0, 6.0])
                .show(ui, |ui| {
                    fourcc_row(ui, "Landscape (.256)", &mut m.landscape_tag);
                    fourcc_row(ui, "Media (medi)", &mut m.media_tag);
                    opt_fourcc_row(ui, "String List (stli)", &mut m.string_list_tag);
                    opt_fourcc_row(ui, "Overhead (.256)", &mut m.overhead_tag);
                    opt_fourcc_row(ui, "Ambient Sound (amso)", &mut m.ambient_sound_tag);
                    opt_fourcc_row(ui, "Next Mesh", &mut m.next_mesh_id);

                    ui.label("Mesh Flags");
                    let mut flags_hex = format!("{:#010x}", m.flags);
                    if ui.text_edit_singleline(&mut flags_hex).changed()
                        && let Some(parsed) = flags_hex
                            .strip_prefix("0x")
                            .and_then(|h| u32::from_str_radix(h, 16).ok())
                    {
                        m.flags = parsed;
                    }
                    ui.end_row();

                    ui.label("Reverb Preset");
                    ui.add(egui::DragValue::new(&mut m.reverb).range(0..=25));
                    ui.end_row();

                    ui.label("Engine Fog Density");
                    ui.add(
                        egui::DragValue::new(&mut m.fog_density)
                            .speed(0.00001)
                            .range(0.0..=0.05),
                    );
                    ui.end_row();

                    ui.label("Engine Fog Color");
                    let mut rgb = m.fog_color.map(|c| f32::from(c) / 65535.0);
                    if ui.color_edit_button_rgb(&mut rgb).changed() {
                        m.fog_color = rgb.map(|c| (c.clamp(0.0, 1.0) * 65535.0).round() as u16);
                    }
                    ui.end_row();

                    ui.label("Shading Dark / Light Wt");
                    ui.horizontal(|ui| {
                        ui.add(egui::DragValue::new(&mut m.dark_weight));
                        ui.add(egui::DragValue::new(&mut m.light_weight));
                    });
                    ui.end_row();
                });
            if !m.markers.is_empty() {
                ui.add_space(6.0);
                ui.label(egui::RichText::new(format!("Markers ({})", m.markers.len())).strong());
                if let Some(sel_idx) = session.selected_marker
                    && let Some(mk) = m.markers.get_mut(sel_idx)
                {
                    ui.separator();
                    ui.label(
                        egui::RichText::new(format!(
                            "Selected Marker #{sel_idx} (id={}, type={})",
                            mk.marker_id, mk.marker_type
                        ))
                        .strong(),
                    );
                    egui::Grid::new("m2_edit_marker_sel")
                        .num_columns(2)
                        .spacing([8.0, 4.0])
                        .show(ui, |ui| {
                            ui.label("Marker ID");
                            ui.add(egui::DragValue::new(&mut mk.marker_id));
                            ui.end_row();
                            ui.label("World X / Y / Z (wu)");
                            ui.horizontal(|ui| {
                                ui.add(egui::DragValue::new(&mut mk.x).speed(64.0));
                                ui.add(egui::DragValue::new(&mut mk.y).speed(64.0));
                                ui.add(egui::DragValue::new(&mut mk.z).speed(32.0));
                            });
                            ui.end_row();
                            ui.label("Yaw");
                            ui.add(egui::DragValue::new(&mut mk.yaw).speed(128.0));
                            ui.end_row();
                            ui.label("Difficulty Flags");
                            ui.add(egui::DragValue::new(&mut mk.difficulty_flags));
                            ui.end_row();
                        });
                }
            }
        }
        M2TagEditorKind::Monster(mons) => {
            egui::Grid::new("m2_edit_mons_grid")
                .num_columns(2)
                .spacing([10.0, 6.0])
                .show(ui, |ui| {
                    fourcc_row(
                        ui,
                        "Animation Collection (.256)",
                        &mut mons.animation_collection,
                    );
                    ui.label("Vitality");
                    ui.add(egui::DragValue::new(&mut mons.vitality).speed(1.0));
                    ui.end_row();
                    ui.label("Movement Speed");
                    ui.add(egui::DragValue::new(&mut mons.movement_speed).speed(1.0));
                    ui.end_row();
                    ui.label("Size");
                    ui.add(egui::DragValue::new(&mut mons.size).speed(1.0));
                    ui.end_row();
                    ui.label("Standing / Moving Seq");
                    ui.horizontal(|ui| {
                        ui.add(egui::DragValue::new(&mut mons.standing_sequence));
                        ui.add(egui::DragValue::new(&mut mons.moving_sequence));
                    });
                    ui.end_row();
                    opt_fourcc_row(ui, "Object Tag (obje)", &mut mons.object_tag);
                    opt_fourcc_row(ui, "Primary Attack (proj)", &mut mons.primary_projectile);
                    opt_fourcc_row(ui, "Impact Group (prgr)", &mut mons.impact_group);
                    ui.label("Flags");
                    ui.vertical(|ui| {
                        flag_checkbox_u32(ui, &mut mons.flags, MONSTER_FLAG_FLYING, "Flying");
                        flag_checkbox_u32(
                            ui,
                            &mut mons.flags,
                            MONSTER_FLAG_SPEED_DECIDES_IMPASSABLE,
                            "Speed Decides Impassable",
                        );
                    });
                    ui.end_row();
                });
        }
        M2TagEditorKind::Unit(u) => {
            egui::Grid::new("m2_edit_unit_grid")
                .num_columns(2)
                .spacing([10.0, 6.0])
                .show(ui, |ui| {
                    fourcc_row(ui, "Monster Tag (mons)", &mut u.monster_tag_id);
                    fourcc_row(ui, "Collection Ref (core)", &mut u.collection_ref_tag);
                });
        }
        M2TagEditorKind::Projectile(p) => {
            egui::Grid::new("m2_edit_proj_grid")
                .num_columns(2)
                .spacing([10.0, 6.0])
                .show(ui, |ui| {
                    opt_fourcc_row(ui, "Collection Ref (core)", &mut p.collection);
                    opt_fourcc_row(ui, "Detonation Group (prgr)", &mut p.detonation_group);
                    opt_fourcc_row(ui, "Object Tag (obje)", &mut p.object);
                    ui.label("Speed / Delta");
                    ui.horizontal(|ui| {
                        ui.add(egui::DragValue::new(&mut p.speed));
                        ui.add(egui::DragValue::new(&mut p.speed_delta));
                    });
                    ui.end_row();
                    ui.label("Velocity Error");
                    ui.add(egui::DragValue::new(&mut p.velocity_error));
                    ui.end_row();
                    ui.label("Lifetime / Delta");
                    ui.horizontal(|ui| {
                        ui.add(egui::DragValue::new(&mut p.lifetime));
                        ui.add(egui::DragValue::new(&mut p.lifetime_delta));
                    });
                    ui.end_row();
                    ui.label("Damage Type / Base / Delta");
                    ui.horizontal(|ui| {
                        ui.add(egui::DragValue::new(&mut p.damage_type));
                        ui.add(egui::DragValue::new(&mut p.damage_lower_bound));
                        ui.add(egui::DragValue::new(&mut p.damage_delta));
                    });
                    ui.end_row();
                    ui.label("Radius Base / Delta");
                    ui.horizontal(|ui| {
                        ui.add(egui::DragValue::new(&mut p.radius_lower_bound));
                        ui.add(egui::DragValue::new(&mut p.radius_delta));
                    });
                    ui.end_row();
                    ui.label("Flags");
                    ui.vertical(|ui| {
                        flag_checkbox_u32(
                            ui,
                            &mut p.flags,
                            PROJECTILE_FLAG_DETONATES_AT_CREATION,
                            "Detonates at Creation",
                        );
                        flag_checkbox_u32(
                            ui,
                            &mut p.flags,
                            PROJECTILE_FLAG_DETONATES_WITHOUT_TARGET,
                            "Detonates Without Target",
                        );
                    });
                    ui.end_row();
                });
        }
        M2TagEditorKind::Object(o) => {
            egui::Grid::new("m2_edit_obje_grid")
                .num_columns(2)
                .spacing([10.0, 6.0])
                .show(ui, |ui| {
                    ui.label("Vitality / Delta");
                    ui.horizontal(|ui| {
                        ui.add(egui::DragValue::new(&mut o.vitality));
                        ui.add(egui::DragValue::new(&mut o.vitality_delta));
                    });
                    ui.end_row();
                    ui.label("Scale / Delta");
                    ui.horizontal(|ui| {
                        ui.add(egui::DragValue::new(&mut o.scale));
                        ui.add(egui::DragValue::new(&mut o.scale_delta));
                    });
                    ui.end_row();
                    ui.label("Gravity / Elasticity / Term Vel");
                    ui.horizontal(|ui| {
                        ui.add(egui::DragValue::new(&mut o.gravity));
                        ui.add(egui::DragValue::new(&mut o.elasticity));
                        ui.add(egui::DragValue::new(&mut o.terminal_velocity));
                    });
                    ui.end_row();
                    ui.label("Flags");
                    ui.vertical(|ui| {
                        flag_checkbox_u16(
                            ui,
                            &mut o.flags,
                            OBJECT_FLAG_SELECTION_FRAME,
                            "Selection Frame",
                        );
                        flag_checkbox_u16(
                            ui,
                            &mut o.flags,
                            OBJECT_FLAG_VITALITY_BAR,
                            "Vitality Bar",
                        );
                        flag_checkbox_u16(
                            ui,
                            &mut o.flags,
                            OBJECT_FLAG_FOLLOWS_GROUND,
                            "Follows Ground",
                        );
                        flag_checkbox_u16(
                            ui,
                            &mut o.flags,
                            OBJECT_FLAG_NO_OBJECT_COLLISIONS,
                            "No Object Collisions",
                        );
                    });
                    ui.end_row();
                });
        }
        M2TagEditorKind::Scenery(s) => {
            egui::Grid::new("m2_edit_scen_grid")
                .num_columns(2)
                .spacing([10.0, 6.0])
                .show(ui, |ui| {
                    fourcc_row(ui, "Collection / Core Ref", &mut s.collection_tag);
                    opt_fourcc_row(ui, "Object Tag (obje)", &mut s.object_tag);
                    opt_fourcc_row(ui, "Detonation Proj (proj)", &mut s.projectile_tag);
                    ui.label("Sequence / Destroyed Seq");
                    ui.horizontal(|ui| {
                        ui.add(egui::DragValue::new(&mut s.sequence_index));
                        ui.add(egui::DragValue::new(&mut s.destroyed_sequence_index));
                    });
                    ui.end_row();
                    ui.label("Flags");
                    flag_checkbox_u32(
                        ui,
                        &mut s.flags,
                        SceneryTag::FLAG_DESTRUCTIBLE,
                        "Destructible / Impassable",
                    );
                    ui.end_row();
                });
        }
    });

    if !read_only && before != session.state {
        session.commit(before);
        dirty_now = true;
    }
    let _ = Result::<(), anyhow::Error>::Ok(()).context("");
    dirty_now
}

fn fourcc_row(ui: &mut egui::Ui, label: &str, id: &mut FourCC) {
    ui.label(label);
    let mut text = id.as_str().to_owned();
    let resp = ui.add(
        egui::TextEdit::singleline(&mut text)
            .char_limit(4)
            .desired_width(64.0),
    );
    if resp.changed() {
        let bytes = text.as_bytes();
        if bytes.len() == 4 {
            *id = FourCC([bytes[0], bytes[1], bytes[2], bytes[3]]);
        }
    }
    ui.end_row();
}

fn opt_fourcc_row(ui: &mut egui::Ui, label: &str, opt: &mut Option<FourCC>) {
    ui.label(label);
    let mut text = opt.map_or_else(String::new, |id| id.as_str().to_owned());
    let resp = ui.add(
        egui::TextEdit::singleline(&mut text)
            .char_limit(4)
            .desired_width(64.0)
            .hint_text("none"),
    );
    if resp.changed() {
        let trimmed = text.trim();
        if trimmed.is_empty() {
            *opt = None;
        } else if trimmed.len() == 4 {
            let b = trimmed.as_bytes();
            *opt = Some(FourCC([b[0], b[1], b[2], b[3]]));
        }
    }
    ui.end_row();
}

fn flag_checkbox_u32(ui: &mut egui::Ui, flags: &mut u32, mask: u32, label: &str) {
    let mut checked = (*flags & mask) != 0;
    if ui.checkbox(&mut checked, label).changed() {
        if checked {
            *flags |= mask;
        } else {
            *flags &= !mask;
        }
    }
}

fn flag_checkbox_u16(ui: &mut egui::Ui, flags: &mut u16, mask: u16, label: &str) {
    let mut checked = (*flags & mask) != 0;
    if ui.checkbox(&mut checked, label).changed() {
        if checked {
            *flags |= mask;
        } else {
            *flags &= !mask;
        }
    }
}

fn write_be_u16(buf: &mut [u8], off: usize, v: u16) {
    if let Some(dst) = buf.get_mut(off..off + 2) {
        dst.copy_from_slice(&v.to_be_bytes());
    }
}

fn write_be_i16(buf: &mut [u8], off: usize, v: i16) {
    if let Some(dst) = buf.get_mut(off..off + 2) {
        dst.copy_from_slice(&v.to_be_bytes());
    }
}

fn write_be_u32(buf: &mut [u8], off: usize, v: u32) {
    if let Some(dst) = buf.get_mut(off..off + 4) {
        dst.copy_from_slice(&v.to_be_bytes());
    }
}

fn write_be_i32(buf: &mut [u8], off: usize, v: i32) {
    if let Some(dst) = buf.get_mut(off..off + 4) {
        dst.copy_from_slice(&v.to_be_bytes());
    }
}

fn write_opt_fourcc(buf: &mut [u8], off: usize, id: Option<FourCC>) {
    if let Some(dst) = buf.get_mut(off..off + 4) {
        match id {
            Some(cc) => dst.copy_from_slice(&cc.0),
            None => {
                let already_unset = dst == [0, 0, 0, 0] || dst == [0xff, 0xff, 0xff, 0xff];
                if !already_unset {
                    dst.fill(0xff);
                }
            }
        }
    }
}
