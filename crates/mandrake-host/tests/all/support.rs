use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use mandrake_common::FourCC;
use mandrake_m3_sim::data::{
    ATTACK_FLAG_ALWAYS_IN_RANGE, ATTACK_FLAG_SPECIAL, DAMAGE_FLAG_AREA, DAMAGE_TYPE_HEALING_M3,
    PROJ_FLAG_DETONATES_AT_CREATION, PROJ_FLAG_DETONATES_WITHOUT_TARGET,
};
use mandrake_net::endpoint::{Host, HostMode, HostOptions, Joiner};
use mandrake_net::game_description::{
    GameDescription, GameParameters, PARAMETERS_SIZE, PluginList,
};
use mandrake_net::game_kind::{GameKind, M3_GAMEPLAY_VERSION, TFL_GAMEPLAY_VERSION};
use mandrake_net::ours::{CLIENT_MARK, SERVER_MARK};
use mandrake_net::player_data::{
    GAMEPLAY_VERSION, JoinRequest, M3_BUILD_NUMBER, M3_PLAYER_VERSION, PlayerData,
    TFL_BUILD_NUMBER, TFL_PLAYER_VERSION,
};
use mandrake_rec::WORLD_UNITS_PER_CELL;
use mandrake_tag::header::{SBEntryTag, SBMonoHeader, SBTagHeader, encode_c_string};
use mandrake_tag::m3::M3MeshHeader;
use mandrake_tag::tag_files::{TYPE_PATCH, TYPE_PLUGIN};
use mandrake_tag::tagset::TYPE_FOUNDATION;
use mandrake_tag::tfl::gor::{GorHeader, GorTagHeader};
use mandrake_tag::{MapActionParameter, MapActionRecord, MeshMapActions};

pub const UNIT_ID: FourCC = FourCC(*b"unit");
pub const MONS_ID: FourCC = FourCC(*b"mons");
pub const CORE_ID: FourCC = FourCC(*b"core");
pub const OBJE_ID: FourCC = FourCC(*b"obje");
pub const COLL_ID: FourCC = FourCC(*b"coll");

pub const UNIT_MELEE: FourCC = FourCC(*b"umel");
pub const UNIT_ARCHER: FourCC = FourCC(*b"uarc");
pub const MONS_MELEE: FourCC = FourCC(*b"mmel");
pub const MONS_ARCHER: FourCC = FourCC(*b"marc");
pub const PROJ_SWORD: FourCC = FourCC(*b"pswd");
pub const PROJ_ARROW: FourCC = FourCC(*b"parw");
pub const PROJ_DETONATE: FourCC = FourCC(*b"pdet");
pub const PROJ_HEAL: FourCC = FourCC(*b"phel");

pub struct SynthTag {
    pub tag_type: [u8; 4],
    pub tag_id: [u8; 4],
    pub name: &'static str,
    pub data: Vec<u8>,
}

pub fn empty_actions() -> MeshMapActions {
    MeshMapActions {
        actions: Vec::new(),
        param_buffer_le: Vec::new(),
    }
}

pub fn prta_reserve_team_action(game_type: i32, reserved_team: i32) -> MeshMapActions {
    MeshMapActions {
        actions: vec![MapActionRecord {
            identifier: 0x8001,
            kind: 0,
            tag: u32::from_be_bytes(*b"prta"),
            flags: 0,
            delay: 0,
            delay_range: 0,
            field_1c: 0,
            time: 0,
            param_offset: 0,
            param_size: 0,
            parameters: vec![MapActionParameter {
                kind: 5,
                name: FourCC(*b"prta"),
                count: 2,
                values: vec![game_type, reserved_team],
            }],
        }],
        param_buffer_le: Vec::new(),
    }
}

fn minimal_collection_bytes() -> Vec<u8> {
    let seq_count = 4usize;
    let base = 320usize;
    let bitmap_bytes = 128usize;
    let instance_bytes = 64usize;
    let refs_off = bitmap_bytes + instance_bytes;
    let refs_bytes = seq_count * 128;
    let frames_per_view = 4usize;
    let frame_record_size = 0x2e + 2;
    let seq_block_size = 64 + frames_per_view * frame_record_size;
    let seqs_off = refs_off + refs_bytes;
    let total_len = base + seqs_off + seq_count * seq_block_size;

    let mut data = vec![0u8; total_len];
    data[0x64..0x68].copy_from_slice(&0i32.to_be_bytes());
    data[0x70..0x74].copy_from_slice(&1i32.to_be_bytes());
    data[0x74..0x78].copy_from_slice(&(bitmap_bytes as i32).to_be_bytes());
    data[0x80..0x84].copy_from_slice(&(seq_count as i32).to_be_bytes());
    data[0x84..0x88].copy_from_slice(&(refs_off as i32).to_be_bytes());

    let inst = base + bitmap_bytes;
    data[inst + 0x0a..inst + 0x0c].copy_from_slice(&(-1i16).to_be_bytes());
    data[inst + 0x1c..inst + 0x1e].copy_from_slice(&(-1i16).to_be_bytes());

    for i in 0..seq_count {
        let sref = base + refs_off + i * 128;
        let rel = (seqs_off + i * seq_block_size) as i32;
        data[sref + 64..sref + 68].copy_from_slice(&rel.to_be_bytes());

        let sh = base + rel as usize;
        data[sh + 0x04..sh + 0x08].copy_from_slice(&0x0001_0000i32.to_be_bytes());
        data[sh + 0x08..sh + 0x0a].copy_from_slice(&1i16.to_be_bytes());
        data[sh + 0x0a..sh + 0x0c].copy_from_slice(&(frames_per_view as i16).to_be_bytes());
        data[sh + 0x0c..sh + 0x0e].copy_from_slice(&3i16.to_be_bytes());
        data[sh + 0x0e..sh + 0x10].copy_from_slice(&1i16.to_be_bytes());
        data[sh + 0x10..sh + 0x12].copy_from_slice(&0i16.to_be_bytes());
        data[sh + 0x28..sh + 0x2a].copy_from_slice(&(-64i16).to_be_bytes());
        data[sh + 0x2a..sh + 0x2c].copy_from_slice(&(-64i16).to_be_bytes());
        data[sh + 0x2c..sh + 0x2e].copy_from_slice(&(-16i16).to_be_bytes());
        data[sh + 0x2e..sh + 0x30].copy_from_slice(&64i16.to_be_bytes());
        data[sh + 0x30..sh + 0x32].copy_from_slice(&64i16.to_be_bytes());
        data[sh + 0x32..sh + 0x34].copy_from_slice(&160i16.to_be_bytes());
    }
    data
}

fn minimal_m2_projectile_bytes() -> Vec<u8> {
    let mut raw = vec![0u8; mandrake_tag::projectile::PROJECTILE_DEFINITION_SIZE];
    raw[0..4].copy_from_slice(
        &mandrake_tag::projectile::PROJECTILE_FLAG_DETONATES_AT_CREATION.to_be_bytes(),
    );
    raw[0x04..0x08].copy_from_slice(&COLL_ID.0);
    raw[0x08..0x0a].copy_from_slice(&0i16.to_be_bytes());
    raw[0x0a..0x0c].copy_from_slice(&(-1i16).to_be_bytes());
    raw[0x0c..0x0e].copy_from_slice(&(-1i16).to_be_bytes());
    raw[0x10..0x18].fill(0xff);
    raw[0x1c..0x20].copy_from_slice(&OBJE_ID.0);
    raw[0x2c..0x2e].copy_from_slice(&0xffffu16.to_be_bytes());
    raw[0x34..0x38].fill(0xff);
    raw[0x3c..0x44].fill(0xff);
    raw[0x5c..0x64].fill(0xff);
    raw[0x68..0x6a].copy_from_slice(&1i16.to_be_bytes());
    raw[0x6c..0x6e].copy_from_slice(&20i16.to_be_bytes());
    raw[0x76..0x78].copy_from_slice(&0x0100i16.to_be_bytes());
    raw[0x78..0x84].fill(0xff);
    raw
}

fn minimal_monster_bytes() -> Vec<u8> {
    let mut mons = vec![0u8; 1024];
    mons[0x04..0x08].copy_from_slice(&COLL_ID.0);
    for off in (0x08..=0x2e).step_by(2) {
        mons[off..off + 2].copy_from_slice(&(-1i16).to_be_bytes());
    }
    mons[0x08..0x0a].copy_from_slice(&0i16.to_be_bytes());
    mons[0x0a..0x0c].copy_from_slice(&1i16.to_be_bytes());
    mons[0x0e..0x10].copy_from_slice(&0i16.to_be_bytes());

    mons[0x48..0x56].fill(1);
    mons[0x56..0x58].fill(0xff);
    mons[0x5a..0x5c].copy_from_slice(&72i16.to_be_bytes());
    mons[0x5c..0x6a].fill(0xff);
    mons[0x6a..0x6c].fill(0);

    mons[0x6e..0x70].copy_from_slice(&(10 * WORLD_UNITS_PER_CELL as i16).to_be_bytes());
    mons[0x70..0x72].copy_from_slice(&(8 * WORLD_UNITS_PER_CELL as i16).to_be_bytes());
    mons[0x72..0x74].copy_from_slice(&0x0100i16.to_be_bytes());
    mons[0x78..0x7a].copy_from_slice(&(14 * WORLD_UNITS_PER_CELL as i16).to_be_bytes());
    mons[0x7c..0x7e].copy_from_slice(&0x0800i16.to_be_bytes());
    mons[0x7e..0x80].copy_from_slice(&20i16.to_be_bytes());
    mons[0x80..0x82].copy_from_slice(&0xffffu16.to_be_bytes());
    mons[0x82..0x84].copy_from_slice(&1i16.to_be_bytes());
    mons[0x84..0x88].copy_from_slice(&OBJE_ID.0);
    mons[0x88..0x8a].copy_from_slice(&1i16.to_be_bytes());

    let o = 0x8c;
    mons[o..o + 2].copy_from_slice(&0u16.to_be_bytes());
    mons[o + 4..o + 8].copy_from_slice(&PROJ_SWORD.0);
    mons[o + 0x08..o + 0x0a].copy_from_slice(&0i16.to_be_bytes());
    mons[o + 0x0a..o + 0x0c].copy_from_slice(&(WORLD_UNITS_PER_CELL as i16).to_be_bytes());
    mons[o + 0x0c..o + 0x0e].copy_from_slice(&1u16.to_be_bytes());
    mons[o + 0x0e..o + 0x10].copy_from_slice(&2i16.to_be_bytes());
    for j in 1..4 {
        mons[o + 0x0c + 8 * j + 2..o + 0x0c + 8 * j + 4].copy_from_slice(&(-1i16).to_be_bytes());
    }
    mons[o + 0x34..o + 0x36].copy_from_slice(&15i16.to_be_bytes());

    mons[0x1b8..0x1f0].fill(0xff);
    mons[0x1f6..0x1f8].copy_from_slice(&4i16.to_be_bytes());
    for off in [
        0x3c, 0x18c, 0x194, 0x1a0, 0x1a4, 0x1ac, 0x1e4, 0x1e8, 0x1ec, 0x204, 0x208, 0x20c, 0x210,
        0x220,
    ] {
        mons[off..off + 4].fill(0xff);
    }
    mons
}

fn minimal_object_bytes(vitality: i16) -> Vec<u8> {
    let mut data = vec![0u8; 64];
    data[0x08..0x0a].copy_from_slice(&vitality.to_be_bytes());
    data[0x0c..0x0e].copy_from_slice(&0x0100u16.to_be_bytes());
    for k in 0..9 {
        let off = 0x10 + 2 * k;
        data[off..off + 2].copy_from_slice(&0x0100i16.to_be_bytes());
    }
    data
}

fn minimal_unit_bytes() -> Vec<u8> {
    let mut unit_bytes = vec![0u8; 8];
    unit_bytes[0..4].copy_from_slice(&MONS_ID.0);
    unit_bytes[4..8].copy_from_slice(&CORE_ID.0);
    unit_bytes
}

fn minimal_core_bytes() -> Vec<u8> {
    let mut core_bytes = vec![0u8; 16];
    core_bytes[0..4].copy_from_slice(&COLL_ID.0);
    core_bytes[4..6].copy_from_slice(&1i16.to_be_bytes());
    core_bytes
}

pub fn synthetic_m2_mesh_bytes(team_count: usize, actions: &MeshMapActions) -> Vec<u8> {
    let submesh_w = 1u16;
    let submesh_h = 1u16;
    let total_cells = 32usize * 32usize;
    let cells_len = total_cells * 12;
    let header_size = 1024usize;
    let palette_offset = cells_len;
    let palette_len = team_count * 32;
    let marker_offset = palette_offset + palette_len;
    let marker_len = team_count * 64;
    let action_offset = marker_offset + marker_len;
    let action_bytes = actions.to_bytes().expect("encode synthetic map actions");
    let mut data = vec![0u8; header_size + action_offset + action_bytes.len()];

    data[0..4].copy_from_slice(b"test");
    for off in [0x04, 0x48, 0x50, 0xe4] {
        data[off..off + 4].copy_from_slice(&[0xff; 4]);
    }
    data[8..10].copy_from_slice(&submesh_w.to_be_bytes());
    data[10..12].copy_from_slice(&submesh_h.to_be_bytes());
    data[12..16].copy_from_slice(&0u32.to_be_bytes());
    data[16..20].copy_from_slice(&(cells_len as u32).to_be_bytes());
    data[0x4c..0x50].copy_from_slice(&0x0010_0fffu32.to_be_bytes());
    data[0x54..0x58].copy_from_slice(&(team_count as i32).to_be_bytes());

    data[36..40].copy_from_slice(&(team_count as u32).to_be_bytes());
    data[40..44].copy_from_slice(&(palette_offset as u32).to_be_bytes());

    data[52..56].copy_from_slice(&(team_count as u32).to_be_bytes());
    data[56..60].copy_from_slice(&(marker_offset as u32).to_be_bytes());

    data[0x80..0x84].copy_from_slice(&(actions.actions.len() as u32).to_be_bytes());
    data[0x84..0x88].copy_from_slice(&(action_offset as u32).to_be_bytes());
    data[0x88..0x8c].copy_from_slice(&(action_bytes.len() as u32).to_be_bytes());

    for cell in 0..total_cells {
        let cell_off = header_size + cell * 12;
        data[cell_off + 4..cell_off + 6].copy_from_slice(&0x0066u16.to_be_bytes());
        data[cell_off + 6..cell_off + 8].copy_from_slice(&(-1i16).to_be_bytes());
        data[cell_off + 10..cell_off + 12].copy_from_slice(&(-1i16).to_be_bytes());
    }

    for t in 0..team_count {
        let p = header_size + palette_offset + t * 32;
        data[p..p + 2].copy_from_slice(&3i16.to_be_bytes());
        data[p + 2..p + 4].copy_from_slice(&0i16.to_be_bytes());
        data[p + 4..p + 8].copy_from_slice(&UNIT_ID.0);
        data[p + 8..p + 10].copy_from_slice(&(t as i16).to_be_bytes());
        data[p + 10..p + 12].copy_from_slice(&1u16.to_be_bytes());
        data[p + 12..p + 16].copy_from_slice(&0xffff_ffffu32.to_be_bytes());

        let m = header_size + marker_offset + t * 64;
        data[m..m + 4].copy_from_slice(&0u32.to_be_bytes());
        data[m + 4..m + 6].copy_from_slice(&3i16.to_be_bytes());
        data[m + 6..m + 8].copy_from_slice(&(t as i16).to_be_bytes());
        data[m + 8..m + 10].copy_from_slice(&(100 + t as i16).to_be_bytes());
        let gx = (t % 4) as i32;
        let gy = (t / 4) as i32;
        data[m + 12..m + 16].copy_from_slice(&(2048 + gx * 3072).to_be_bytes());
        data[m + 16..m + 20].copy_from_slice(&(2048 + gy * 3072).to_be_bytes());
        data[m + 20..m + 24].copy_from_slice(&0i32.to_be_bytes());
    }

    data[header_size + action_offset..].copy_from_slice(&action_bytes);
    data
}

pub fn write_m2_monolith(
    path: &Path,
    file_type: i16,
    version: u16,
    name: &str,
    checksum: u32,
    entries: &[([u8; 4], &str)],
    tags: &[SynthTag],
) {
    let mut data_offset =
        SBMonoHeader::SIZE + entries.len() * SBEntryTag::SIZE + tags.len() * SBTagHeader::SIZE;
    let total_size: usize = data_offset + tags.iter().map(|t| t.data.len()).sum::<usize>();
    let header = SBMonoHeader {
        r#type: file_type,
        version,
        name: encode_c_string(name),
        description: encode_c_string(""),
        entry_tag_count: entries.len() as u16,
        tag_list_count: tags.len() as u16,
        checksum: checksum.to_be_bytes(),
        flags: 1,
        size: total_size as u32,
        header_checksum: [0; 4],
        padding: [0; 4],
        signature: SBMonoHeader::SIG_MTH2,
    };
    let mut out = Vec::new();
    header.write(&mut out).unwrap();
    for (id, title) in entries {
        let mut display_name = [0u8; 32];
        let len = title.len().min(31);
        display_name[..len].copy_from_slice(&title.as_bytes()[..len]);
        SBEntryTag {
            tag_id: FourCC(*id),
            reserved1: [0; 12],
            internal_name: encode_c_string(title),
            display_name,
            description: [0; 32],
        }
        .write(&mut out)
        .unwrap();
    }
    for tag in tags {
        SBTagHeader {
            identifier: 0,
            flags: 0,
            tag_type_idx: file_type as i8,
            name: encode_c_string(tag.name),
            tag_type: FourCC(tag.tag_type),
            tag_id: FourCC(tag.tag_id),
            tag_data_offset: data_offset as i32,
            tag_data_size: tag.data.len() as i32,
            user_data: 0,
            version: 1,
            destination: 0,
            owner_index: 0,
            signature: SBTagHeader::SIGNATURE,
        }
        .write(&mut out)
        .unwrap();
        data_offset += tag.data.len();
    }
    for tag in tags {
        out.extend_from_slice(&tag.data);
    }
    std::fs::write(path, out).unwrap();
}

pub struct SynthM2Dir {
    pub root: PathBuf,
    pub plugins_dir: PathBuf,
}

impl SynthM2Dir {
    pub fn new(label: &str) -> Self {
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!(
            "mandrake-host-m2-{label}-{}-{stamp}",
            std::process::id()
        ));
        let tags_dir = root.join("tags");
        let plugins_dir = root.join("plugins");
        std::fs::create_dir_all(&tags_dir).unwrap();
        std::fs::create_dir_all(&plugins_dir).unwrap();

        let base_tags = vec![
            SynthTag {
                tag_type: *b".256",
                tag_id: COLL_ID.0,
                name: "coll",
                data: minimal_collection_bytes(),
            },
            SynthTag {
                tag_type: *b"core",
                tag_id: CORE_ID.0,
                name: "core",
                data: minimal_core_bytes(),
            },
            SynthTag {
                tag_type: *b"obje",
                tag_id: OBJE_ID.0,
                name: "obje",
                data: minimal_object_bytes(100),
            },
            SynthTag {
                tag_type: *b"proj",
                tag_id: PROJ_SWORD.0,
                name: "pswd",
                data: minimal_m2_projectile_bytes(),
            },
            SynthTag {
                tag_type: *b"mons",
                tag_id: MONS_ID.0,
                name: "mons",
                data: minimal_monster_bytes(),
            },
            SynthTag {
                tag_type: *b"unit",
                tag_id: UNIT_ID.0,
                name: "unit",
                data: minimal_unit_bytes(),
            },
            SynthTag {
                tag_type: *b"mesh",
                tag_id: *b"16ar",
                name: "Sixteen Armies",
                data: synthetic_m2_mesh_bytes(16, &empty_actions()),
            },
            SynthTag {
                tag_type: *b"mesh",
                tag_id: *b"4arm",
                name: "Four Armies",
                data: synthetic_m2_mesh_bytes(4, &empty_actions()),
            },
            SynthTag {
                tag_type: *b"mesh",
                tag_id: *b"2arm",
                name: "Two Armies",
                data: synthetic_m2_mesh_bytes(2, &empty_actions()),
            },
        ];
        write_m2_monolith(
            &tags_dir.join("small install"),
            TYPE_FOUNDATION,
            0,
            "small install",
            0x1122_3344,
            &[
                (*b"16ar", "Sixteen Armies"),
                (*b"4arm", "Four Armies"),
                (*b"2arm", "Two Armies"),
            ],
            &base_tags,
        );
        for (version, patch_name, csum) in [
            (2u16, "Patch 1.2", 0x2200_0002u32),
            (3u16, "Patch 1.3", 0x2200_0003u32),
            (4u16, "Patch 1.4", 0x2200_0004u32),
            (5u16, "Patch 1.5", 0x2200_0005u32),
        ] {
            write_m2_monolith(
                &plugins_dir.join(patch_name),
                TYPE_PATCH,
                version,
                patch_name,
                csum,
                &[],
                &[],
            );
        }

        write_m2_monolith(
            &plugins_dir.join("Patch 1.8.5 Maps"),
            TYPE_PLUGIN,
            1,
            "Patch 1.8.5 Maps",
            0x3300_1850,
            &[(*b"50gu", "Dead Mans Chest")],
            &[SynthTag {
                tag_type: *b"mesh",
                tag_id: *b"50gu",
                name: "Dead Mans Chest",
                data: synthetic_m2_mesh_bytes(4, &empty_actions()),
            }],
        );

        write_m2_monolith(
            &plugins_dir.join("UnitMod"),
            TYPE_PLUGIN,
            1,
            "UnitMod",
            0x4400_0001,
            &[],
            &[SynthTag {
                tag_type: *b"obje",
                tag_id: OBJE_ID.0,
                name: "obje",
                data: minimal_object_bytes(150),
            }],
        );

        write_m2_monolith(
            &plugins_dir.join("CustomArena"),
            TYPE_PLUGIN,
            1,
            "CustomArena",
            0x5500_0001,
            &[(*b"cara", "Custom Arena"), (*b"carb", "Custom Basin")],
            &[
                SynthTag {
                    tag_type: *b"mesh",
                    tag_id: *b"cara",
                    name: "Custom Arena",
                    data: synthetic_m2_mesh_bytes(6, &empty_actions()),
                },
                SynthTag {
                    tag_type: *b"mesh",
                    tag_id: *b"carb",
                    name: "Custom Basin",
                    data: synthetic_m2_mesh_bytes(4, &empty_actions()),
                },
            ],
        );

        Self { root, plugins_dir }
    }

    pub fn add_ambiguous_map_plugins(&self) {
        for (name, csum) in [("DupPackA", 0x6600_0001u32), ("DupPackB", 0x6600_0002u32)] {
            write_m2_monolith(
                &self.plugins_dir.join(name),
                TYPE_PLUGIN,
                1,
                name,
                csum,
                &[(*b"dupm", "Duplicate Map")],
                &[SynthTag {
                    tag_type: *b"mesh",
                    tag_id: *b"dupm",
                    name: "Duplicate Map",
                    data: synthetic_m2_mesh_bytes(4, &empty_actions()),
                }],
            );
        }
    }
}

impl Drop for SynthM2Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

type SyntheticGorTag<'a> = ([u8; 4], [u8; 4], &'a str, &'a [u8]);

fn build_gor(name: &str, checksum: u32, gor_type: i16, tags: &[SyntheticGorTag<'_>]) -> Vec<u8> {
    let mut out = vec![0u8; GorHeader::DATA_START as usize];
    let mut dir = Vec::new();
    for &(group, id, tag_name, payload) in tags {
        let mut entry = [0u8; GorTagHeader::SIZE];
        let nb = tag_name.as_bytes();
        let nlen = nb.len().min(31);
        entry[..nlen].copy_from_slice(&nb[..nlen]);
        entry[0x20..0x24].copy_from_slice(&group);
        entry[0x24..0x28].copy_from_slice(&id);
        entry[0x2a..0x2c].copy_from_slice(&1u16.to_be_bytes());
        entry[0x30..0x34].copy_from_slice(&(out.len() as u32).to_be_bytes());
        entry[0x34..0x38].copy_from_slice(&(payload.len() as u32).to_be_bytes());
        entry[0x3c..0x40].copy_from_slice(&GorTagHeader::SIGNATURE.0);
        out.extend_from_slice(payload);
        dir.extend_from_slice(&entry);
    }
    let dir_off = out.len() as u32;
    out[0..2].copy_from_slice(&gor_type.to_be_bytes());
    out[2..4].copy_from_slice(&1u16.to_be_bytes());
    let nb = name.as_bytes();
    let nlen = nb.len().min(31);
    out[4..4 + nlen].copy_from_slice(&nb[..nlen]);
    out[0x24..0x28].copy_from_slice(&checksum.to_be_bytes());
    out[0x28..0x2c].copy_from_slice(&dir_off.to_be_bytes());
    out[0x2c..0x2e].copy_from_slice(&(tags.len() as u16).to_be_bytes());
    out[0x2e..0x30].copy_from_slice(&(GorTagHeader::SIZE as u16).to_be_bytes());
    out[0x3c..0x40].copy_from_slice(&GorTagHeader::SIGNATURE.0);
    out.extend_from_slice(&dir);
    out
}

fn minimal_tfl_object(gravity: i16) -> Vec<u8> {
    let mut data = vec![0u8; 64];
    data[0..2].copy_from_slice(&gravity.to_be_bytes());
    data
}

fn minimal_tfl_unit(mons: FourCC) -> Vec<u8> {
    let mut data = vec![0u8; 16];
    data[0..4].copy_from_slice(&mons.0);
    data[4..8].copy_from_slice(&CORE_ID.0);
    data
}

fn minimal_tfl_proj(
    flags: u32,
    speed: i16,
    damage_kind: i16,
    damage_flags: u16,
    amount: i16,
    radius: i16,
) -> Vec<u8> {
    let mut data = vec![0u8; 0xa0];
    data[0..4].copy_from_slice(&flags.to_be_bytes());
    for off in [0x04, 0x10, 0x14, 0x40, 0x64] {
        data[off..off + 4].copy_from_slice(&[0xff; 4]);
    }
    data[0x0a..0x0c].copy_from_slice(&(-1i16).to_be_bytes());
    data[0x0c..0x0e].copy_from_slice(&(-1i16).to_be_bytes());
    data[0x1c..0x20].copy_from_slice(&OBJE_ID.0);
    data[0x20..0x22].copy_from_slice(&speed.to_be_bytes());
    data[0x6c..0x6e].copy_from_slice(&damage_kind.to_be_bytes());
    data[0x6e..0x70].copy_from_slice(&damage_flags.to_be_bytes());
    data[0x70..0x72].copy_from_slice(&amount.to_be_bytes());
    data[0x74..0x76].copy_from_slice(&radius.to_be_bytes());
    data
}

#[allow(clippy::too_many_arguments)]
fn minimal_tfl_mons(
    attack_flags: u16,
    proj: FourCC,
    min_range: i16,
    max_range: i16,
    velocity: i16,
    cost: i16,
    vitality: i16,
    speed: i16,
) -> Vec<u8> {
    let mut data = vec![0u8; 0x1b0];
    data[0x04..0x08].copy_from_slice(&COLL_ID.0);
    for off in (0x08..0x48).step_by(2) {
        data[off..off + 2].copy_from_slice(&(-1i16).to_be_bytes());
    }
    data[0x08..0x0a].copy_from_slice(&0i16.to_be_bytes());
    data[0x0a..0x0c].copy_from_slice(&0i16.to_be_bytes());
    data[0x16..0x18].copy_from_slice(&0i16.to_be_bytes());
    data[0x7c..0x7e].copy_from_slice(&(4 * WORLD_UNITS_PER_CELL as i16).to_be_bytes());
    data[0x88..0x8a].copy_from_slice(&0x0400u16.to_be_bytes());
    data[0x8a..0x8c].copy_from_slice(&speed.to_be_bytes());
    data[0x90..0x94].copy_from_slice(&OBJE_ID.0);
    data[0x94..0x96].copy_from_slice(&1i16.to_be_bytes());
    let atk = 0x98;
    data[atk..atk + 2].copy_from_slice(&0xffffu16.to_be_bytes());
    data[atk + 2..atk + 4].copy_from_slice(&attack_flags.to_be_bytes());
    data[atk + 4..atk + 8].copy_from_slice(&proj.0);
    data[atk + 8..atk + 10].copy_from_slice(&min_range.to_be_bytes());
    data[atk + 10..atk + 12].copy_from_slice(&max_range.to_be_bytes());
    data[atk + 16..atk + 18].copy_from_slice(&velocity.to_be_bytes());
    data[atk + 22..atk + 24].copy_from_slice(&15i16.to_be_bytes());
    data[0x128..0x12a].copy_from_slice(&vitality.to_be_bytes());
    data[0x13c..0x140].copy_from_slice(&[0xff; 4]);
    data[0x180..0x182].copy_from_slice(&(-1i16).to_be_bytes());
    data[0x19e..0x1a0].copy_from_slice(&cost.to_be_bytes());
    data
}

pub fn synthetic_tfl_mesh(units: &[(i16, FourCC, (i32, i32))], team_count: i32) -> Vec<u8> {
    let submesh_w = 1u16;
    let submesh_h = 1u16;
    let cw = 16usize;
    let ch = 16usize;
    let cells_len = cw * ch * 8;
    let header_size = 1024usize;
    let palette_offset = cells_len;
    let palette_len = units.len() * 32;
    let marker_offset = palette_offset + palette_len;
    let marker_len = units.len() * 64;
    let media_rows = ch * 16;
    let media_offset = marker_offset + marker_len;
    let end_px = (cw * 16) as i16;
    let media_words = vec![end_px; media_rows];
    let media_len = media_words.len() * 2;

    let mut data = vec![0u8; header_size + media_offset + media_len];
    data[0..4].copy_from_slice(b"test");
    for off in [0x04, 0x48, 0x50, 0x8c, 0x90, 0x94, 0x98, 0x9c, 0xa0] {
        data[off..off + 4].copy_from_slice(&[0xff; 4]);
    }
    data[8..10].copy_from_slice(&submesh_w.to_be_bytes());
    data[10..12].copy_from_slice(&submesh_h.to_be_bytes());
    data[0x0c..0x10].copy_from_slice(&0u32.to_be_bytes());
    data[0x10..0x14].copy_from_slice(&(cells_len as u32).to_be_bytes());
    data[0x24..0x28].copy_from_slice(&(units.len() as u32).to_be_bytes());
    data[0x28..0x2c].copy_from_slice(&(palette_offset as u32).to_be_bytes());
    data[0x2c..0x30].copy_from_slice(&(palette_len as u32).to_be_bytes());
    data[0x34..0x38].copy_from_slice(&(units.len() as u32).to_be_bytes());
    data[0x38..0x3c].copy_from_slice(&(marker_offset as u32).to_be_bytes());
    data[0x3c..0x40].copy_from_slice(&(marker_len as u32).to_be_bytes());
    data[0x4c..0x50].copy_from_slice(&0x0010_0fffu32.to_be_bytes());
    data[0x54..0x58].copy_from_slice(&team_count.to_be_bytes());
    data[0xc0..0xc4].copy_from_slice(&(media_offset as u32).to_be_bytes());
    data[0xc4..0xc8].copy_from_slice(&(media_len as u32).to_be_bytes());

    for (idx, &(team, unit_id, (x, y))) in units.iter().enumerate() {
        let p = header_size + palette_offset + idx * 32;
        data[p..p + 2].copy_from_slice(&3i16.to_be_bytes());
        data[p + 2..p + 4].copy_from_slice(&0i16.to_be_bytes());
        data[p + 4..p + 8].copy_from_slice(&unit_id.0);
        data[p + 8..p + 10].copy_from_slice(&team.to_be_bytes());
        data[p + 10..p + 12].copy_from_slice(&1u16.to_be_bytes());

        let m = header_size + marker_offset + idx * 64;
        data[m..m + 4].copy_from_slice(&0u32.to_be_bytes());
        data[m + 4..m + 6].copy_from_slice(&3i16.to_be_bytes());
        data[m + 6..m + 8].copy_from_slice(&(idx as i16).to_be_bytes());
        data[m + 8..m + 10].copy_from_slice(&(100 + idx as i16).to_be_bytes());
        data[m + 12..m + 16].copy_from_slice(&x.to_be_bytes());
        data[m + 16..m + 20].copy_from_slice(&y.to_be_bytes());
        data[m + 20..m + 24].copy_from_slice(&0i32.to_be_bytes());
    }

    let media_start = header_size + media_offset;
    for (i, &w) in media_words.iter().enumerate() {
        data[media_start + 2 * i..media_start + 2 * i + 2].copy_from_slice(&w.to_be_bytes());
    }
    data
}

pub struct SynthTflDir {
    pub root: PathBuf,
    pub words: [u32; 2],
    pub ext_plugin_checksum: u32,
}

impl SynthTflDir {
    pub fn new(label: &str) -> Self {
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!(
            "mandrake-host-tfl-{label}-{}-{stamp}",
            std::process::id()
        ));
        let tags_dir = root.join("tags");
        let plugins_dir = tags_dir.join("plugins");
        std::fs::create_dir_all(&plugins_dir).unwrap();

        let coll = minimal_collection_bytes();
        let core = minimal_core_bytes();
        let obje = minimal_tfl_object(-2);
        let u_mel = minimal_tfl_unit(MONS_MELEE);
        let u_arc = minimal_tfl_unit(MONS_ARCHER);
        let p_swd = minimal_tfl_proj(0x0000_2000, 0, 1, 0, 20, 0);
        let p_arw = minimal_tfl_proj(0, 240, 1, 0, 18, 0);
        let m_mel = minimal_tfl_mons(0, PROJ_SWORD, 0, WORLD_UNITS_PER_CELL as i16, 0, 2, 200, 20);
        let m_arc = minimal_tfl_mons(
            0,
            PROJ_ARROW,
            2 * WORLD_UNITS_PER_CELL as i16,
            10 * WORLD_UNITS_PER_CELL as i16,
            240,
            3,
            140,
            18,
        );

        let mesh_4arm = synthetic_tfl_mesh(
            &[
                (0, UNIT_MELEE, (3 * 1024, 3 * 1024)),
                (0, UNIT_ARCHER, (3 * 1024 + 512, 3 * 1024)),
                (1, UNIT_MELEE, (12 * 1024, 12 * 1024)),
                (2, UNIT_MELEE, (12 * 1024, 3 * 1024)),
                (3, UNIT_MELEE, (3 * 1024, 12 * 1024)),
            ],
            4,
        );
        let mesh_2arm = synthetic_tfl_mesh(
            &[
                (0, UNIT_MELEE, (4 * 1024, 4 * 1024)),
                (1, UNIT_MELEE, (12 * 1024, 12 * 1024)),
            ],
            2,
        );
        let gor = build_gor(
            "gorillas",
            0x1234_5678,
            0,
            &[
                (*b".256", COLL_ID.0, "coll", &coll),
                (*b"core", CORE_ID.0, "core", &core),
                (*b"obje", OBJE_ID.0, "obje", &obje),
                (*b"unit", UNIT_MELEE.0, "umel", &u_mel),
                (*b"unit", UNIT_ARCHER.0, "uarc", &u_arc),
                (*b"proj", PROJ_SWORD.0, "pswd", &p_swd),
                (*b"proj", PROJ_ARROW.0, "parw", &p_arw),
                (*b"mons", MONS_MELEE.0, "mmel", &m_mel),
                (*b"mons", MONS_ARCHER.0, "marc", &m_arc),
                (*b"mesh", *b"4arm", "Four Armies", &mesh_4arm),
                (*b"mesh", *b"2arm", "Two Armies", &mesh_2arm),
            ],
        );
        std::fs::write(
            tags_dir.join("ARTSOUND.GOR"),
            build_gor("ARTSOUND.GOR", 0x1111_2222, 0, &[]),
        )
        .unwrap();
        std::fs::write(
            tags_dir.join("PRIVATE.GOR"),
            build_gor("PRIVATE.GOR", 0x3333_4444, 0, &[]),
        )
        .unwrap();
        std::fs::write(tags_dir.join("TAGS.GOR"), gor).unwrap();

        let ext_plugin_checksum = 0x7788_99aa;
        let mesh_tflp = synthetic_tfl_mesh(
            &[
                (0, UNIT_MELEE, (4 * 1024, 4 * 1024)),
                (1, UNIT_MELEE, (12 * 1024, 12 * 1024)),
                (2, UNIT_MELEE, (4 * 1024, 12 * 1024)),
            ],
            3,
        );
        let ext_gor = build_gor(
            "TFL Extra",
            ext_plugin_checksum,
            1,
            &[(*b"mesh", *b"tflp", "TFL Extra Arena", &mesh_tflp)],
        );
        std::fs::write(plugins_dir.join("tfl_extra.gor"), ext_gor).unwrap();

        let words = mandrake_tag::tag_files::tfl_data_checksums(&root, None).unwrap();
        Self {
            root,
            words,
            ext_plugin_checksum,
        }
    }
}

impl Drop for SynthTflDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

fn write_dng2_monolith(
    path: &Path,
    file_type: i16,
    name: &str,
    checksum: u32,
    entries: &[([u8; 4], &str)],
    tags: &[SynthTag],
) {
    let mut data_offset =
        SBMonoHeader::SIZE + entries.len() * SBEntryTag::SIZE + tags.len() * SBTagHeader::SIZE;
    let total_size: usize = data_offset + tags.iter().map(|t| t.data.len()).sum::<usize>();
    let header = SBMonoHeader {
        r#type: file_type,
        version: 2,
        name: encode_c_string(name),
        description: encode_c_string(""),
        entry_tag_count: entries.len() as u16,
        tag_list_count: tags.len() as u16,
        checksum: checksum.to_be_bytes(),
        flags: 1,
        size: total_size as u32,
        header_checksum: [0; 4],
        padding: [0; 4],
        signature: SBMonoHeader::SIG_DNG2,
    };
    let mut out = Vec::new();
    header.write(&mut out).unwrap();
    for (id, title) in entries {
        let mut display_name = [0u8; 32];
        let len = title.len().min(31);
        display_name[..len].copy_from_slice(&title.as_bytes()[..len]);
        SBEntryTag {
            tag_id: FourCC(*id),
            reserved1: [0; 12],
            internal_name: encode_c_string(title),
            display_name,
            description: [0; 32],
        }
        .write(&mut out)
        .unwrap();
    }
    for tag in tags {
        SBTagHeader {
            identifier: 0,
            flags: 0,
            tag_type_idx: 0,
            name: encode_c_string(tag.name),
            tag_type: FourCC(tag.tag_type),
            tag_id: FourCC(tag.tag_id),
            tag_data_offset: data_offset as i32,
            tag_data_size: tag.data.len() as i32,
            user_data: 0,
            version: 2,
            destination: 0,
            owner_index: 0,
            signature: SBTagHeader::SIGNATURE,
        }
        .write(&mut out)
        .unwrap();
        data_offset += tag.data.len();
    }
    for tag in tags {
        out.extend_from_slice(&tag.data);
    }
    std::fs::write(path, out).unwrap();
}

fn minimal_m3_object(gravity: i16) -> Vec<u8> {
    let mut data = vec![0u8; 64];
    data[0x04..0x06].copy_from_slice(&gravity.to_be_bytes());
    data[0x08..0x0a].copy_from_slice(&128i16.to_be_bytes());
    data[0x0c..0x0e].copy_from_slice(&0x0100i16.to_be_bytes());
    data[0x10..0x12].copy_from_slice(&256i16.to_be_bytes());
    data
}

fn minimal_m3_unit(mons: FourCC) -> Vec<u8> {
    let mut data = vec![0u8; 128];
    data[0..4].copy_from_slice(&mons.0);
    data
}

fn minimal_m3_proj(
    flags: u32,
    speed: i16,
    damage_type: i16,
    damage_flags: u16,
    damage_min: i16,
    radius_min: i16,
) -> Vec<u8> {
    let mut data = vec![0u8; 256];
    data[0..4].copy_from_slice(&flags.to_be_bytes());
    for off in [0x04, 0x10, 0x14, 0x34, 0x3c, 0x40, 0x60, 0x64, 0x78] {
        data[off..off + 4].copy_from_slice(&[0xff; 4]);
    }
    data[0x1c..0x20].copy_from_slice(&OBJE_ID.0);
    data[0x20..0x22].copy_from_slice(&speed.to_be_bytes());
    data[0x68..0x6a].copy_from_slice(&damage_type.to_be_bytes());
    data[0x6a..0x6c].copy_from_slice(&damage_flags.to_be_bytes());
    data[0x6c..0x6e].copy_from_slice(&damage_min.to_be_bytes());
    data[0x70..0x72].copy_from_slice(&radius_min.to_be_bytes());
    data
}

#[allow(clippy::too_many_arguments)]
fn minimal_m3_mons(
    attack_flags: u16,
    proj: FourCC,
    min_range: i16,
    max_range: i16,
    velocity: i16,
    cost: i16,
    speed: i16,
) -> Vec<u8> {
    let mut data = vec![0u8; 1024];
    for off in [0x04, 0x08, 0x84, 0x18c, 0x1ac, 0x208, 0x220, 0x3e0] {
        data[off..off + 4].copy_from_slice(&[0xff; 4]);
    }
    data[0x78..0x7a].copy_from_slice(&(6 * WORLD_UNITS_PER_CELL as i16).to_be_bytes());
    data[0x7e..0x80].copy_from_slice(&speed.to_be_bytes());
    data[0x84..0x88].copy_from_slice(&OBJE_ID.0);
    data[0x88..0x8a].copy_from_slice(&1i16.to_be_bytes());
    let atk = 0x8c;
    data[atk..atk + 2].copy_from_slice(&attack_flags.to_be_bytes());
    data[atk + 4..atk + 8].copy_from_slice(&proj.0);
    data[atk + 8..atk + 10].copy_from_slice(&min_range.to_be_bytes());
    data[atk + 10..atk + 12].copy_from_slice(&max_range.to_be_bytes());
    data[atk + 0x2e..atk + 0x30].copy_from_slice(&velocity.to_be_bytes());
    data[atk + 0x34..atk + 0x36].copy_from_slice(&15i16.to_be_bytes());
    data[0x1f6..0x1f8].copy_from_slice(&cost.to_be_bytes());
    data
}

pub fn synthetic_m3_mesh(
    starting_locations: i32,
    units: &[(i16, FourCC, (i32, i32))],
    actions: &MeshMapActions,
) -> Vec<u8> {
    let submesh_w = 1u16;
    let submesh_h = 1u16;
    let cw = 32usize;
    let ch = 32usize;
    let cells_len = cw * ch * 12;
    let header_size = M3MeshHeader::HEADER_SIZE;
    let palette_offset = cells_len;
    let palette_len = units.len() * 32;
    let marker_offset = palette_offset + palette_len;
    let marker_len = units.len() * 64;
    let action_offset = marker_offset + marker_len;
    let action_bytes = actions.to_bytes().expect("encode synthetic map actions");
    let mut data = vec![0u8; header_size + action_offset + action_bytes.len()];

    for off in [
        0x00, 0x04, 0x44, 0x48, 0x50, 0x7c, 0x8c, 0x90, 0x94, 0x98, 0x9c, 0xa0, 0xb0, 0xe4, 0x1ec,
        0x204, 0x20c, 0x210, 0x228, 0x22c, 0x230, 0x234, 0x238, 0x23c, 0x244, 0x248, 0x24c,
    ] {
        data[off..off + 4].copy_from_slice(&[0xff; 4]);
    }
    data[0x08..0x0a].copy_from_slice(&submesh_w.to_be_bytes());
    data[0x0a..0x0c].copy_from_slice(&submesh_h.to_be_bytes());
    data[0x0c..0x10].copy_from_slice(&0u32.to_be_bytes());
    data[0x10..0x14].copy_from_slice(&(cells_len as u32).to_be_bytes());
    data[0x18..0x1c].copy_from_slice(&(header_size as u32).to_be_bytes());
    data[0x1c..0x20].copy_from_slice(&(cells_len as u32).to_be_bytes());
    data[0x24..0x28].copy_from_slice(&(units.len() as u32).to_be_bytes());
    data[0x28..0x2c].copy_from_slice(&(palette_offset as u32).to_be_bytes());
    data[0x2c..0x30].copy_from_slice(&(palette_len as u32).to_be_bytes());
    data[0x34..0x38].copy_from_slice(&(units.len() as u32).to_be_bytes());
    data[0x38..0x3c].copy_from_slice(&(marker_offset as u32).to_be_bytes());
    data[0x3c..0x40].copy_from_slice(&(marker_len as u32).to_be_bytes());
    data[0x4c..0x50].copy_from_slice(&0x0010_0fffu32.to_be_bytes());
    data[0x54..0x58].copy_from_slice(&starting_locations.to_be_bytes());
    data[0x70..0x72].copy_from_slice(&(32 * 512i16).to_be_bytes());
    data[0x80..0x84].copy_from_slice(&(actions.actions.len() as u32).to_be_bytes());
    data[0x84..0x88].copy_from_slice(&(action_offset as u32).to_be_bytes());
    data[0x88..0x8c].copy_from_slice(&(action_bytes.len() as u32).to_be_bytes());

    for (idx, &(team, unit_id, (x, y))) in units.iter().enumerate() {
        let p = header_size + palette_offset + idx * 32;
        data[p..p + 2].copy_from_slice(&3i16.to_be_bytes());
        data[p + 2..p + 4].copy_from_slice(&0i16.to_be_bytes());
        data[p + 4..p + 8].copy_from_slice(&unit_id.0);
        data[p + 8..p + 10].copy_from_slice(&team.to_be_bytes());
        data[p + 10..p + 12].copy_from_slice(&1u16.to_be_bytes());

        let m = header_size + marker_offset + idx * 64;
        data[m..m + 4].copy_from_slice(&0u32.to_be_bytes());
        data[m + 4..m + 6].copy_from_slice(&3i16.to_be_bytes());
        data[m + 6..m + 8].copy_from_slice(&(idx as i16).to_be_bytes());
        data[m + 8..m + 10].copy_from_slice(&(100 + idx as i16).to_be_bytes());
        data[m + 12..m + 16].copy_from_slice(&x.to_be_bytes());
        data[m + 16..m + 20].copy_from_slice(&y.to_be_bytes());
        data[m + 20..m + 24].copy_from_slice(&0i32.to_be_bytes());
    }

    data[header_size + action_offset..].copy_from_slice(&action_bytes);
    data
}

pub struct SynthM3Dir {
    pub root: PathBuf,
    pub plugins_dir: PathBuf,
    pub foundation_checksum: u32,
}

impl SynthM3Dir {
    pub fn new(label: &str) -> Self {
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!(
            "mandrake-host-m3-{label}-{}-{stamp}",
            std::process::id()
        ));
        let tags_dir = root.join("tags");
        let plugins_dir = root.join("plugins");
        std::fs::create_dir_all(&tags_dir).unwrap();
        std::fs::create_dir_all(&plugins_dir).unwrap();

        let obje = minimal_m3_object(-2);
        let u_mel = minimal_m3_unit(MONS_MELEE);
        let u_arc = minimal_m3_unit(MONS_ARCHER);
        let p_swd = minimal_m3_proj(PROJ_FLAG_DETONATES_AT_CREATION, 0, 1, 0, 20, 0);
        let p_arw = minimal_m3_proj(0, 240, 1, 0, 18, 0);
        let _ = (
            ATTACK_FLAG_ALWAYS_IN_RANGE,
            ATTACK_FLAG_SPECIAL,
            DAMAGE_FLAG_AREA,
            DAMAGE_TYPE_HEALING_M3,
            PROJ_FLAG_DETONATES_WITHOUT_TARGET,
            PROJ_DETONATE,
            PROJ_HEAL,
        );
        let m_mel = minimal_m3_mons(0, PROJ_SWORD, 0, WORLD_UNITS_PER_CELL as i16, 0, 2, 20);
        let m_arc = minimal_m3_mons(
            0,
            PROJ_ARROW,
            2 * WORLD_UNITS_PER_CELL as i16,
            10 * WORLD_UNITS_PER_CELL as i16,
            240,
            3,
            18,
        );

        let mesh_4arm = synthetic_m3_mesh(
            4,
            &[
                (0, UNIT_MELEE, (4 * 512, 4 * 512)),
                (0, UNIT_ARCHER, (5 * 512, 4 * 512)),
                (1, UNIT_MELEE, (22 * 512, 22 * 512)),
                (2, UNIT_MELEE, (22 * 512, 4 * 512)),
                (3, UNIT_MELEE, (4 * 512, 22 * 512)),
            ],
            &empty_actions(),
        );
        let mesh_resv = synthetic_m3_mesh(
            4,
            &[
                (0, UNIT_MELEE, (4 * 512, 4 * 512)),
                (1, UNIT_MELEE, (22 * 512, 22 * 512)),
                (2, UNIT_MELEE, (22 * 512, 4 * 512)),
                (3, UNIT_MELEE, (4 * 512, 22 * 512)),
            ],
            &prta_reserve_team_action(0, 3),
        );
        let foundation_checksum = 0x1234_5678;
        write_dng2_monolith(
            &tags_dir.join("small.tag"),
            0,
            "small.tag",
            foundation_checksum,
            &[(*b"4arm", "Four Armies"), (*b"resv", "Reserved Army")],
            &[
                SynthTag {
                    tag_type: *b"obje",
                    tag_id: OBJE_ID.0,
                    name: "obje",
                    data: obje,
                },
                SynthTag {
                    tag_type: *b"unit",
                    tag_id: UNIT_MELEE.0,
                    name: "umel",
                    data: u_mel,
                },
                SynthTag {
                    tag_type: *b"unit",
                    tag_id: UNIT_ARCHER.0,
                    name: "uarc",
                    data: u_arc,
                },
                SynthTag {
                    tag_type: *b"proj",
                    tag_id: PROJ_SWORD.0,
                    name: "pswd",
                    data: p_swd,
                },
                SynthTag {
                    tag_type: *b"proj",
                    tag_id: PROJ_ARROW.0,
                    name: "parw",
                    data: p_arw,
                },
                SynthTag {
                    tag_type: *b"mons",
                    tag_id: MONS_MELEE.0,
                    name: "mmel",
                    data: m_mel,
                },
                SynthTag {
                    tag_type: *b"mons",
                    tag_id: MONS_ARCHER.0,
                    name: "marc",
                    data: m_arc,
                },
                SynthTag {
                    tag_type: *b"mesh",
                    tag_id: *b"4arm",
                    name: "Four Armies",
                    data: mesh_4arm,
                },
                SynthTag {
                    tag_type: *b"mesh",
                    tag_id: *b"resv",
                    name: "Reserved Army",
                    data: mesh_resv,
                },
            ],
        );

        let mesh_m3pl = synthetic_m3_mesh(
            3,
            &[
                (0, UNIT_MELEE, (4 * 512, 4 * 512)),
                (1, UNIT_MELEE, (22 * 512, 22 * 512)),
                (2, UNIT_MELEE, (22 * 512, 4 * 512)),
            ],
            &empty_actions(),
        );
        write_dng2_monolith(
            &plugins_dir.join("wolf_arena.tag"),
            TYPE_PLUGIN,
            "Wolf Arena Pack",
            0x9988_7766,
            &[(*b"m3pl", "Wolf Arena")],
            &[SynthTag {
                tag_type: *b"mesh",
                tag_id: *b"m3pl",
                name: "Wolf Arena",
                data: mesh_m3pl,
            }],
        );
        write_dng2_monolith(
            &plugins_dir.join("wolf_units.tag"),
            TYPE_PLUGIN,
            "Wolf Units",
            0x9988_0001,
            &[],
            &[SynthTag {
                tag_type: *b"obje",
                tag_id: OBJE_ID.0,
                name: "obje",
                data: minimal_m3_object(-3),
            }],
        );

        Self {
            root,
            plugins_dir,
            foundation_checksum,
        }
    }
}

impl Drop for SynthM3Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

pub fn m2_description(
    mesh: [u8; 4],
    map_name: &[u8],
    max_players: i16,
    options: u32,
) -> GameDescription {
    use mandrake_common::game_options::{COOPERATIVE, HOST_OBSERVER, TEAMS};
    let mut d = mandrake_session::net::host_description(
        &mandrake_session::Text(b"Host Lobby".to_vec()),
        &mandrake_session::Text::default(),
        0x1122_3344,
    );
    d.parameters.game_type = 0;
    d.parameters.options =
        (d.parameters.options & !(TEAMS | HOST_OBSERVER | COOPERATIVE)) | options;
    d.parameters.time_limit = 5 * 1800;
    d.parameters.mesh = mesh;
    d.parameters.max_players = max_players;
    d.map_name = map_name.to_vec();
    let _ = GAMEPLAY_VERSION;
    d
}

pub fn tfl_description(
    mesh: [u8; 4],
    map_name: &[u8],
    max_players: i16,
    options: u32,
    words: [u32; 2],
) -> GameDescription {
    let mut parameters = GameParameters::read(&[0; PARAMETERS_SIZE]);
    parameters.mode = 1;
    parameters.game_type = 0;
    parameters.options = options;
    parameters.time_limit = 5 * 1800;
    parameters.mesh = mesh;
    parameters.difficulty = 2;
    parameters.max_players = max_players;
    parameters.version = TFL_GAMEPLAY_VERSION;
    mandrake_net::tfl::description(&parameters, words, b"TFL Host", map_name, false)
}

pub fn m3_description(
    mesh: [u8; 4],
    map_name: &[u8],
    max_players: i16,
    options: u32,
    foundation_checksum: u32,
) -> GameDescription {
    let mut parameters = GameParameters::read(&[0; PARAMETERS_SIZE]);
    parameters.mode = 1;
    parameters.game_type = 0;
    parameters.options = options;
    parameters.time_limit = 5 * 1800;
    parameters.mesh = mesh;
    parameters.difficulty = 2;
    parameters.max_players = max_players;
    parameters.version = M3_GAMEPLAY_VERSION;
    GameDescription {
        parameters,
        plugins: PluginList::default(),
        foundation_checksum,
        field_230: 0,
        flags: 0,
        player_count: 1,
        game_name: b"M3 Host".to_vec(),
        map_name: map_name.to_vec(),
    }
}

pub fn make_host(kind: GameKind, dedicated: bool, description: GameDescription) -> Host {
    let mut pd = PlayerData::new(b"HostPlayer", b"HostTeam", [0; 8]);
    pd.field_22 = if dedicated { SERVER_MARK } else { CLIENT_MARK };
    match kind {
        GameKind::Tfl => {
            pd.version = TFL_PLAYER_VERSION;
            pd.build = TFL_BUILD_NUMBER;
        }
        GameKind::Myth3 => {
            pd.version = M3_PLAYER_VERSION;
            pd.build = M3_BUILD_NUMBER;
        }
        GameKind::Myth2 => {}
    }
    let mut host = Host::new_with_mode(
        HostOptions {
            player: JoinRequest {
                name: b"HostPlayer".to_vec(),
                password: Vec::new(),
                player: pd,
            },
            password: Vec::new(),
            description,
        },
        HostMode::LAN.with_kind(kind),
        3453,
        0,
    );
    let _ = host.poll(0);
    host
}

pub fn connect_guest(host: &mut Host, kind: GameKind, name: &[u8], now_ms: u64) -> (u8, Joiner) {
    let id = host.accept().expect("accept guest");
    let mut pd = PlayerData::new(name, name, [0; 8]);
    pd.net_id = i32::from(id);
    pd.field_22 = CLIENT_MARK;
    match kind {
        GameKind::Tfl => {
            pd.version = TFL_PLAYER_VERSION;
            pd.build = TFL_BUILD_NUMBER;
        }
        GameKind::Myth3 => {
            pd.version = M3_PLAYER_VERSION;
            pd.build = M3_BUILD_NUMBER;
        }
        GameKind::Myth2 => {}
    }
    let mut joiner = Joiner::new_as(
        kind,
        JoinRequest {
            name: name.to_vec(),
            password: Vec::new(),
            player: pd,
        },
        4000 + u16::from(id),
        now_ms,
    );
    host.receive(id, &joiner.take_outgoing());
    let _ = host.poll(now_ms + 5);
    joiner.receive(&host.take_outgoing(id));
    let _ = joiner.poll(now_ms + 5);
    (id, joiner)
}
