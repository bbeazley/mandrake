use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use clap::Parser;
use mandrake_bot::{BotDifficulty, start_sim};
use mandrake_common::FourCC;
use mandrake_common::game_options::{HOST_OBSERVER, TEAMS};
use mandrake_host::{BOT_WELCOME_CHAT, CLIENT_HOST_WELCOME_CHAT, Policy, PolicyKind, SERVER_NAME};
use mandrake_m3_sim::data::PROJ_FLAG_DETONATES_AT_CREATION;
use mandrake_net::endpoint::{Endpoint, Event, HostMode, HostOptions};
use mandrake_net::game_description::{GameDescription, Plugin, PluginList};
use mandrake_net::game_kind::GameKind;
use mandrake_net::lobby::{ChatTo, FLAG_NO_TEAM_CHANGE};
use mandrake_net::ours::{BOT_MARK, CLIENT_MARK, Ours, SERVER_MARK, is_bot_record};
use mandrake_net::player_data::{
    JoinRequest, M3_BUILD_NUMBER, M3_PLAYER_VERSION, PlayerData, TFL_BUILD_NUMBER,
    TFL_PLAYER_VERSION, until_nul,
};
use mandrake_net::tfl::TflWireMode;
use mandrake_rec::{CommandType, WORLD_UNITS_PER_CELL};
use mandrake_session::chat_commands;
use mandrake_session::m3::{M3Game, M3Prefs};
use mandrake_session::net::{CODE_START, M3_HOST_OBSERVER, NetEvent, NetRequest, NetScreen};
use mandrake_session::net_game::NetLoop;
use mandrake_session::tfl::{TflGame, TflPrefs};
use mandrake_session::{Action, GameEvent, Progress, Request, Screen, Session, Text};
use mandrake_tag::MeshMapActions;
use mandrake_tag::header::{SBEntryTag, SBMonoHeader, SBTagHeader, encode_c_string};
use mandrake_tag::m3::M3MeshHeader;
use mandrake_tag::tag_files::{TYPE_PATCH, TYPE_PLUGIN};
use mandrake_tag::tagset::TYPE_FOUNDATION;
use mandrake_tag::tfl::gor::{GorHeader, GorTagHeader};

use super::NetPlay;
use super::host_runtime::{ClientHostRuntime, HostPhase};
use crate::args::Args;
use crate::clock::Instant;
use crate::game_speed::{GameMode, GameSpeed, NORMAL_INDEX};
use crate::m3::menu_net::M3MenuNet;
use crate::tfl_net::menu::{TflMenuNet, pump as tfl_pump};

const UNIT_ID: FourCC = FourCC(*b"unit");
const MONS_ID: FourCC = FourCC(*b"mons");
const CORE_ID: FourCC = FourCC(*b"core");
const OBJE_ID: FourCC = FourCC(*b"obje");
const COLL_ID: FourCC = FourCC(*b"coll");
const UNIT_MELEE: FourCC = FourCC(*b"umel");
const UNIT_ARCHER: FourCC = FourCC(*b"uarc");
const MONS_MELEE: FourCC = FourCC(*b"mmel");
const MONS_ARCHER: FourCC = FourCC(*b"marc");
const PROJ_SWORD: FourCC = FourCC(*b"pswd");
const PROJ_ARROW: FourCC = FourCC(*b"parw");

struct SynthTag {
    tag_type: [u8; 4],
    tag_id: [u8; 4],
    name: &'static str,
    data: Vec<u8>,
}

fn empty_actions() -> MeshMapActions {
    MeshMapActions {
        actions: Vec::new(),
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

fn synthetic_m2_mesh_bytes(team_count: usize, actions: &MeshMapActions) -> Vec<u8> {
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
    let action_bytes = actions.to_bytes().unwrap();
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

fn write_m2_monolith(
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

struct SynthM2Dir {
    root: PathBuf,
}

impl SynthM2Dir {
    fn new(label: &str) -> Self {
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!(
            "mandrake-client-m2-{label}-{}-{stamp}",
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
            &[(*b"4arm", "Four Armies"), (*b"2arm", "Two Armies")],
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
            &plugins_dir.join("UnitMod"),
            TYPE_PLUGIN,
            1,
            "UnitMod",
            0x3300_0001,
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
            0x3300_0002,
            &[(*b"cara", "Custom Arena")],
            &[SynthTag {
                tag_type: *b"mesh",
                tag_id: *b"cara",
                name: "Custom Arena",
                data: synthetic_m2_mesh_bytes(6, &empty_actions()),
            }],
        );

        Self { root }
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

fn minimal_tfl_proj(flags: u32, speed: i16, damage_kind: i16, amount: i16) -> Vec<u8> {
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
    data[0x70..0x72].copy_from_slice(&amount.to_be_bytes());
    data
}

fn minimal_tfl_mons(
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

fn synthetic_tfl_mesh(units: &[(i16, FourCC, (i32, i32))], team_count: i32) -> Vec<u8> {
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

struct SynthTflDir {
    root: PathBuf,
    words: [u32; 2],
    ext_plugin_checksum: u32,
}

impl SynthTflDir {
    fn new(label: &str) -> Self {
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!(
            "mandrake-client-tfl-{label}-{}-{stamp}",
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
        let p_swd = minimal_tfl_proj(0x0000_2000, 0, 1, 20);
        let p_arw = minimal_tfl_proj(0, 240, 1, 18);
        let m_mel = minimal_tfl_mons(PROJ_SWORD, 0, WORLD_UNITS_PER_CELL as i16, 0, 2, 200, 20);
        let m_arc = minimal_tfl_mons(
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
                (*b"mesh", *b"4arm", "4arm Four Armies", &mesh_4arm),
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
            ],
            2,
        );
        let ext_gor = build_gor(
            "TFL Extra",
            ext_plugin_checksum,
            1,
            &[(*b"mesh", *b"tflp", "tflp Extra Arena", &mesh_tflp)],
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

fn minimal_m3_proj(flags: u32, speed: i16, damage_type: i16, damage_min: i16) -> Vec<u8> {
    let mut data = vec![0u8; 256];
    data[0..4].copy_from_slice(&flags.to_be_bytes());
    for off in [0x04, 0x10, 0x14, 0x34, 0x3c, 0x40, 0x60, 0x64, 0x78] {
        data[off..off + 4].copy_from_slice(&[0xff; 4]);
    }
    data[0x1c..0x20].copy_from_slice(&OBJE_ID.0);
    data[0x20..0x22].copy_from_slice(&speed.to_be_bytes());
    data[0x68..0x6a].copy_from_slice(&damage_type.to_be_bytes());
    data[0x6c..0x6e].copy_from_slice(&damage_min.to_be_bytes());
    data
}

fn minimal_m3_mons(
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
    data[atk + 4..atk + 8].copy_from_slice(&proj.0);
    data[atk + 8..atk + 10].copy_from_slice(&min_range.to_be_bytes());
    data[atk + 10..atk + 12].copy_from_slice(&max_range.to_be_bytes());
    data[atk + 0x2e..atk + 0x30].copy_from_slice(&velocity.to_be_bytes());
    data[atk + 0x34..atk + 0x36].copy_from_slice(&15i16.to_be_bytes());
    data[0x1f6..0x1f8].copy_from_slice(&cost.to_be_bytes());
    data
}

fn synthetic_m3_mesh(starting_locations: i32, units: &[(i16, FourCC, (i32, i32))]) -> Vec<u8> {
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
    let action_bytes = empty_actions().to_bytes().unwrap();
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
    data[0x80..0x84].copy_from_slice(&0u32.to_be_bytes());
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

struct SynthM3Dir {
    root: PathBuf,
}

impl SynthM3Dir {
    fn new(label: &str) -> Self {
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!(
            "mandrake-client-m3-{label}-{}-{stamp}",
            std::process::id()
        ));
        let tags_dir = root.join("tags");
        let plugins_dir = root.join("plugins");
        std::fs::create_dir_all(&tags_dir).unwrap();
        std::fs::create_dir_all(&plugins_dir).unwrap();

        let obje = minimal_m3_object(-2);
        let u_mel = minimal_m3_unit(MONS_MELEE);
        let u_arc = minimal_m3_unit(MONS_ARCHER);
        let p_swd = minimal_m3_proj(PROJ_FLAG_DETONATES_AT_CREATION, 0, 1, 20);
        let p_arw = minimal_m3_proj(0, 240, 1, 18);
        let m_mel = minimal_m3_mons(PROJ_SWORD, 0, WORLD_UNITS_PER_CELL as i16, 0, 2, 20);
        let m_arc = minimal_m3_mons(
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
        );
        let foundation_checksum = 0x1234_5678;
        write_dng2_monolith(
            &tags_dir.join("small.tag"),
            0,
            "small.tag",
            foundation_checksum,
            &[(*b"4arm", "Four Armies")],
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
            ],
        );

        Self { root }
    }
}

impl Drop for SynthM3Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

fn m2_description(
    mesh: [u8; 4],
    map_name: &[u8],
    max_players: i16,
    options: u32,
) -> GameDescription {
    let mut d = mandrake_session::net::host_description(
        &Text(b"Host Lobby".to_vec()),
        &Text::default(),
        0x1122_3344,
    );
    d.parameters.game_type = 0;
    d.parameters.options = (d.parameters.options & !(TEAMS | HOST_OBSERVER)) | options;
    d.parameters.time_limit = 5 * 1800;
    d.parameters.mesh = mesh;
    d.parameters.max_players = max_players;
    d.map_name = map_name.to_vec();
    d
}

fn make_m2_host_loop(
    description: GameDescription,
    mode: HostMode,
    autohost: bool,
    clock_ms: Arc<AtomicU64>,
) -> NetLoop {
    let mut pd = PlayerData::new(b"HostPlayer", b"HostTeam", [0; 8]);
    pd.field_22 = CLIENT_MARK;
    if autohost {
        pd.flags |= FLAG_NO_TEAM_CHANGE;
    }
    let mut ep = Endpoint::host_at_with_mode(
        SocketAddr::from((Ipv4Addr::LOCALHOST, 0)),
        HostOptions {
            player: JoinRequest {
                name: b"HostPlayer".to_vec(),
                password: Vec::new(),
                player: pd,
            },
            password: Vec::new(),
            description,
        },
        mode,
        clock_ms.load(Ordering::Relaxed),
    )
    .unwrap();
    let _ = ep.poll(clock_ms.load(Ordering::Relaxed));
    NetLoop::new(
        ep,
        Box::new(move || Duration::from_millis(clock_ms.load(Ordering::Relaxed))),
        "net-test",
    )
}

fn join_tcp_guest(kind: GameKind, addr: SocketAddr, name: &[u8], use_greeting: bool) -> Endpoint {
    let addr = if addr.ip().is_unspecified() {
        let ip = match addr.ip() {
            IpAddr::V4(_) => IpAddr::V4(Ipv4Addr::LOCALHOST),
            IpAddr::V6(_) => IpAddr::V6(Ipv6Addr::LOCALHOST),
        };
        SocketAddr::new(ip, addr.port())
    } else {
        addr
    };
    let mut pd = PlayerData::new(name, name, [0; 8]);
    pd.field_22 = CLIENT_MARK;
    if !use_greeting {
        pd.metaserver = 1;
    }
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
    Endpoint::join_as_with_greeting(
        kind,
        addr,
        JoinRequest {
            name: name.to_vec(),
            password: Vec::new(),
            player: pd,
        },
        0,
        use_greeting,
    )
    .unwrap()
}

fn pump_host_and_guest(
    rt: &mut ClientHostRuntime,
    core: &mut NetLoop,
    guest: &mut Endpoint,
    clock_ms: &AtomicU64,
) -> (Vec<NetEvent>, Vec<Event>) {
    let mut host_events = Vec::new();
    let mut guest_events = Vec::new();
    for _ in 0..8 {
        let now = clock_ms.fetch_add(5, Ordering::Relaxed) + 5;
        let (_, evs) = core.poll_events(None, |_| {});
        core.end_poll(None);
        host_events.extend(evs.iter().filter_map(NetEvent::from_endpoint));
        host_events.extend(rt.poll_menu(core, "net: host: "));
        guest_events.extend(guest.poll(now));
        std::thread::sleep(Duration::from_millis(2));
    }
    (host_events, guest_events)
}

fn notice_strings(events: &[NetEvent]) -> Vec<String> {
    events
        .iter()
        .filter_map(|e| match e {
            NetEvent::LocalNotice(t) => Some(String::from_utf8_lossy(&t.0).into_owned()),
            _ => None,
        })
        .collect()
}

fn chat_strings(events: &[NetEvent]) -> Vec<String> {
    events
        .iter()
        .filter_map(|e| match e {
            NetEvent::Chat { text, .. } => Some(String::from_utf8_lossy(&text.0).into_owned()),
            _ => None,
        })
        .collect()
}

#[test]
fn cli_bot_params_and_bot_policy_flags_parse_on_args() {
    let defaults = Args::try_parse_from(["mandrake"]).unwrap();
    assert!(defaults.bot_params().is_none());
    assert!(defaults.bot_policy().is_none());

    let parsed = Args::try_parse_from([
        "mandrake",
        "--bot-params",
        "custom.bot.toml",
        "--bot-policy",
        "custom.policy",
    ])
    .unwrap();
    assert_eq!(parsed.bot_params(), Some(Path::new("custom.bot.toml")));
    assert_eq!(parsed.bot_policy(), Some(Path::new("custom.policy")));
}

#[test]
fn normal_client_host_welcomes_host_handles_local_commands_kicks_bots_and_enforces_guest_readonly()
{
    let dir = SynthM2Dir::new("normal-host");
    let clock_ms = Arc::new(AtomicU64::new(0));
    let desc = m2_description(*b"4arm", b"Four Armies", 4, TEAMS);
    let mut core = make_m2_host_loop(desc.clone(), HostMode::LAN, false, Arc::clone(&clock_ms));
    let policy = Policy {
        password: Vec::new(),
        max_players: 4,
        kind: PolicyKind::Myth2,
        m3_in_m2_catalog: None,
    };
    let mut rt = ClientHostRuntime::new(dir.root.clone(), policy, false, None, None, true, 0);
    let opened = rt.on_host_opened(&core.endpoint, &desc);
    assert_eq!(
        notice_strings(&opened),
        vec![CLIENT_HOST_WELCOME_CHAT.to_owned()]
    );

    let max_out = rt
        .handle_host_request(
            &mut core,
            &NetRequest::HostCommand(Text(b".bot max".to_vec())),
            true,
            "net",
        )
        .unwrap();
    assert!(rt.bot_fill_max());
    assert_eq!(core.endpoint.bot_ids().len(), 3);
    assert!(
        chat_strings(&max_out)
            .iter()
            .any(|s| s.contains("Bots set to 3 (normal)."))
    );

    let first_bot = core.endpoint.bot_ids()[0];
    let _ = rt
        .handle_host_request(
            &mut core,
            &NetRequest::Kick(i32::from(first_bot)),
            true,
            "net",
        )
        .unwrap();
    assert!(
        !rt.bot_fill_max(),
        "kicking a bot must clear sticky fill_max"
    );
    assert_eq!(core.endpoint.bot_ids().len(), 2);

    let status_out = rt
        .handle_host_request(
            &mut core,
            &NetRequest::HostCommand(Text(b".bot".to_vec())),
            true,
            "net",
        )
        .unwrap();
    assert!(
        notice_strings(&status_out)
            .iter()
            .any(|s| s.contains("Bots in lobby: 2"))
    );

    let mut desc_with_unit_mod = core
        .endpoint
        .as_host()
        .unwrap()
        .lobby()
        .description()
        .clone();
    desc_with_unit_mod.plugins = PluginList(vec![Plugin {
        name: b"UnitMod".to_vec(),
        url: Vec::new(),
        checksum: 0x3300_0001,
    }]);
    let _ = rt
        .handle_host_request(
            &mut core,
            &NetRequest::Description(Box::new(desc_with_unit_mod)),
            true,
            "net",
        )
        .unwrap();

    let map_out = rt
        .handle_host_request(
            &mut core,
            &NetRequest::HostCommand(Text(b".map cara".to_vec())),
            true,
            "net",
        )
        .unwrap();
    assert!(
        chat_strings(&map_out)
            .iter()
            .any(|s| s.contains("Map set to Custom Arena"))
    );
    let updated_desc = core
        .endpoint
        .as_host()
        .unwrap()
        .lobby()
        .description()
        .clone();
    assert_eq!(updated_desc.parameters.mesh, *b"cara");
    let plugin_csums: Vec<u32> = updated_desc.plugins.0.iter().map(|p| p.checksum).collect();
    assert!(plugin_csums.contains(&0x3300_0001));
    assert!(plugin_csums.contains(&0x3300_0002));
    let shared_plugins = core.endpoint.peer_plugins_state().unwrap().active_plugins();
    assert!(
        shared_plugins
            .iter()
            .any(|p| p.name == "CustomArena" && p.checksum == 0x3300_0002),
        "M2PT peer plugin table must be synced after .map switches map plugin"
    );

    let _ = rt
        .handle_host_request(
            &mut core,
            &NetRequest::HostCommand(Text(b".map 4arm".to_vec())),
            true,
            "net",
        )
        .unwrap();
    let _ = rt
        .handle_host_request(
            &mut core,
            &NetRequest::HostCommand(Text(b".bot off".to_vec())),
            true,
            "net",
        )
        .unwrap();
    let mut clean_desc = core
        .endpoint
        .as_host()
        .unwrap()
        .lobby()
        .description()
        .clone();
    clean_desc.plugins = PluginList::default();
    let _ = rt
        .handle_host_request(
            &mut core,
            &NetRequest::Description(Box::new(clean_desc)),
            true,
            "net",
        )
        .unwrap();

    let addr = core.endpoint.listen_addr().unwrap();
    let mut guest = join_tcp_guest(GameKind::Myth2, addr, b"GuestOne", true);
    let (_, join_guest_evs) = pump_host_and_guest(&mut rt, &mut core, &mut guest, &clock_ms);
    assert!(guest.joiner().local_id().is_some());
    assert!(
        !join_guest_evs.iter().any(|e| matches!(
            e,
            Event::Chat { chat, .. }
                if String::from_utf8_lossy(&chat.text).contains("Bots available")
        )),
        "normal client host must not whisper autohost bot welcome to guests"
    );

    assert!(!guest.joiner().is_owner());
    assert!(!guest.joiner_mut().send_ours(Ours::Lock { locked: true }));

    assert!(guest.joiner_mut().chat(ChatTo::Player(0), b".bot"));
    guest.flush();
    let (_, query_evs) = pump_host_and_guest(&mut rt, &mut core, &mut guest, &clock_ms);
    assert!(query_evs.iter().any(|e| matches!(
        e,
        Event::Chat { chat, .. }
            if until_nul(&chat.name) == SERVER_NAME
                && String::from_utf8_lossy(&chat.text).contains("Bots in lobby: 0")
    )));

    for (raw, expected) in [
        (&b".bot 2"[..], "Only the game host can change bots"),
        (&b"!bot 2"[..], "Only the game host can change bots"),
        (
            &b".mode koth"[..],
            "Only the game host can change the game mode",
        ),
        (&b".map 2arm"[..], "Only the game host can change the map"),
    ] {
        assert!(guest.joiner_mut().chat(ChatTo::Player(0), raw));
        guest.flush();
        let (_, denied_evs) = pump_host_and_guest(&mut rt, &mut core, &mut guest, &clock_ms);
        assert!(
            denied_evs.iter().any(|e| matches!(
                e,
                Event::Chat { chat, .. }
                    if String::from_utf8_lossy(&chat.text).contains(expected)
            )),
            "expected guest denial {expected:?} for {:?}",
            String::from_utf8_lossy(raw)
        );
    }
    assert!(core.endpoint.bot_ids().is_empty());
    assert_eq!(
        core.endpoint
            .as_host()
            .unwrap()
            .lobby()
            .description()
            .parameters
            .mesh,
        *b"4arm"
    );

    let mut bad_desc = core
        .endpoint
        .as_host()
        .unwrap()
        .lobby()
        .description()
        .clone();
    bad_desc.parameters.mesh = *b"zzzz";
    let _ = rt
        .handle_host_request(
            &mut core,
            &NetRequest::Description(Box::new(bad_desc)),
            true,
            "net",
        )
        .unwrap();
    let start_refused = rt
        .handle_host_request(&mut core, &NetRequest::Start { vets: None }, true, "net")
        .unwrap();
    assert!(
        notice_strings(&start_refused)
            .iter()
            .any(|s| s.starts_with("Cannot start:")),
        "validate_lobby_description must refuse invalid map before host.start"
    );
    assert_eq!(rt.phase(), HostPhase::Lobby);

    guest.leave();
    core.endpoint.leave();
}

#[test]
fn shift_autohost_whispers_guest_allows_bang_commands_autostarts_and_autorestarts_postgame() {
    let dir = SynthM2Dir::new("shift-autohost");
    let clock_ms = Arc::new(AtomicU64::new(0));
    let desc = m2_description(*b"4arm", b"Four Armies", 4, TEAMS | HOST_OBSERVER);
    let mut core = make_m2_host_loop(desc.clone(), HostMode::LAN, true, Arc::clone(&clock_ms));
    let policy = Policy {
        password: Vec::new(),
        max_players: 4,
        kind: PolicyKind::Myth2,
        m3_in_m2_catalog: None,
    };
    let mut rt = ClientHostRuntime::new(dir.root.clone(), policy, true, None, None, false, 0);
    assert!(rt.on_host_opened(&core.endpoint, &desc).is_empty());

    let addr = core.endpoint.listen_addr().unwrap();
    let mut guest = join_tcp_guest(GameKind::Myth2, addr, b"GuestAlpha", true);
    let (_, join_evs) = pump_host_and_guest(&mut rt, &mut core, &mut guest, &clock_ms);
    assert!(guest.joiner().local_id().is_some());
    assert!(
        join_evs.iter().any(|e| matches!(
            e,
            Event::Chat { chat, .. }
                if chat.text == BOT_WELCOME_CHAT.as_bytes()
        )),
        "Shift+Host autohost must whisper BOT_WELCOME_CHAT to joining humans"
    );

    assert!(guest.joiner_mut().chat(ChatTo::All, b"!bot hard"));
    assert!(guest.joiner_mut().chat(ChatTo::All, b"!bot 1"));
    guest.joiner_mut().set_ready(true);
    guest.flush();
    let _ = pump_host_and_guest(&mut rt, &mut core, &mut guest, &clock_ms);
    assert_eq!(rt.bot_difficulty(), BotDifficulty::Hard);
    assert_eq!(core.endpoint.bot_ids().len(), 1);

    let ready_base = clock_ms.load(Ordering::Relaxed);
    let mut host_start_seen = false;
    let mut guest_countdown_seen = false;
    for step_ms in [5_200u64, 15_500, 20_500, 26_000] {
        clock_ms.store(ready_base + step_ms, Ordering::Relaxed);
        let (h_evs, g_evs) = pump_host_and_guest(&mut rt, &mut core, &mut guest, &clock_ms);
        if h_evs
            .iter()
            .any(|e| matches!(e, NetEvent::Configuration(CODE_START)))
        {
            host_start_seen = true;
        }
        if g_evs.iter().any(|e| {
            matches!(
                e,
                Event::Chat { chat, .. }
                    if String::from_utf8_lossy(&chat.text).contains("Game will begin in")
            )
        }) {
            guest_countdown_seen = true;
        }
    }
    assert!(guest_countdown_seen);
    assert!(host_start_seen);
    assert_eq!(rt.phase(), HostPhase::Starting);

    core.begin_map();
    guest.joiner_mut().new_map();
    assert!(
        rt.handle_host_request(&mut core, &NetRequest::Loaded, true, "net")
            .is_none()
    );
    core.map_loaded();
    let _ = pump_host_and_guest(&mut rt, &mut core, &mut guest, &clock_ms);
    assert!(guest.joiner_mut().loaded());
    guest.flush();
    let _ = pump_host_and_guest(&mut rt, &mut core, &mut guest, &clock_ms);
    assert!(core.started);
    assert_eq!(rt.phase(), HostPhase::InGame);

    let in_game_bot = rt
        .handle_host_request(
            &mut core,
            &NetRequest::HostCommand(Text(b".bot 2".to_vec())),
            true,
            "net",
        )
        .unwrap();
    assert_eq!(
        notice_strings(&in_game_bot),
        vec!["Bots can only be changed in the lobby.".to_owned()]
    );

    core.map_over();
    rt.on_map_over(&core);
    let _ = pump_host_and_guest(&mut rt, &mut core, &mut guest, &clock_ms);
    let _ = guest.joiner_mut().loaded();
    guest.flush();
    let _ = pump_host_and_guest(&mut rt, &mut core, &mut guest, &clock_ms);
    assert_eq!(rt.phase(), HostPhase::Postgame);

    let post_base = clock_ms.load(Ordering::Relaxed);
    clock_ms.store(post_base + 1_200, Ordering::Relaxed);
    let (_, post_announce_evs) = pump_host_and_guest(&mut rt, &mut core, &mut guest, &clock_ms);
    assert!(post_announce_evs.iter().any(|e| matches!(
        e,
        Event::Chat { chat, .. }
            if String::from_utf8_lossy(&chat.text).contains("Game will restart in 30 seconds.")
    )));

    clock_ms.store(post_base + 30_500, Ordering::Relaxed);
    let (restart_host_evs, _) = pump_host_and_guest(&mut rt, &mut core, &mut guest, &clock_ms);
    assert_eq!(rt.phase(), HostPhase::Lobby);
    assert!(
        restart_host_evs
            .iter()
            .any(|e| matches!(e, NetEvent::Configuration(CODE_START))),
        "PostgameAutohost Restart must emit CODE_START to return host & guests to the lobby"
    );
    assert_eq!(core.endpoint.bot_ids().len(), 1);
    assert_eq!(rt.bot_difficulty(), BotDifficulty::Hard);

    guest.leave();
    core.endpoint.leave();
}

#[test]
fn metaserver_client_host_evicts_replaceable_bot_when_human_joins_full_lobby() {
    let dir = SynthM2Dir::new("meta-evict");
    let clock_ms = Arc::new(AtomicU64::new(0));
    let desc = m2_description(*b"2arm", b"Two Armies", 2, TEAMS);
    let mut core = make_m2_host_loop(
        desc.clone(),
        HostMode::METASERVER,
        false,
        Arc::clone(&clock_ms),
    );
    let policy = Policy {
        password: Vec::new(),
        max_players: 2,
        kind: PolicyKind::Myth2,
        m3_in_m2_catalog: None,
    };
    let mut rt = ClientHostRuntime::new(dir.root.clone(), policy, false, None, None, false, 0);
    let _ = rt.on_host_opened(&core.endpoint, &desc);

    let _ = rt
        .handle_host_request(
            &mut core,
            &NetRequest::HostCommand(Text(b".bot max".to_vec())),
            true,
            "net",
        )
        .unwrap();
    assert_eq!(core.endpoint.bot_ids().len(), 1);
    assert_eq!(core.endpoint.joiner().players().len(), 2);

    let addr = core.endpoint.listen_addr().unwrap();
    let mut human = join_tcp_guest(GameKind::Myth2, addr, b"MetaHuman", false);
    let _ = pump_host_and_guest(&mut rt, &mut core, &mut human, &clock_ms);
    assert!(
        human.joiner().local_id().is_some(),
        "incoming metaserver human must evict replaceable bot seat"
    );
    assert!(core.endpoint.bot_ids().is_empty());
    let players = core.endpoint.joiner().players();
    assert_eq!(players.len(), 2);
    assert!(players.iter().all(|p| !is_bot_record(&p.data)));

    human.leave();
    core.endpoint.leave();
}

#[test]
fn myth2_client_host_netplay_steps_bots_in_observer_match_with_cli_overrides() {
    let dir = SynthM2Dir::new("m2-match");
    let custom_params = dir.root.join("custom.bot.toml");
    std::fs::write(
        &custom_params,
        "max_commands_per_second = 4\nreaction_delay_ticks = 11\n",
    )
    .unwrap();

    let desc = m2_description(*b"4arm", b"Four Armies", 4, TEAMS | HOST_OBSERVER);
    let mut pd = PlayerData::new(b"ObsHost", b"ObsTeam", [0; 8]);
    pd.field_22 = CLIENT_MARK;
    pd.flags |= FLAG_NO_TEAM_CHANGE;
    let endpoint = Endpoint::host_at_with_mode(
        SocketAddr::from((Ipv4Addr::LOCALHOST, 0)),
        HostOptions {
            player: JoinRequest {
                name: b"ObsHost".to_vec(),
                password: Vec::new(),
                player: pd,
            },
            password: Vec::new(),
            description: desc.clone(),
        },
        HostMode::LAN,
        0,
    )
    .unwrap();

    let policy = Policy {
        password: Vec::new(),
        max_players: 4,
        kind: PolicyKind::Myth2,
        m3_in_m2_catalog: None,
    };
    let mut rt = ClientHostRuntime::new(
        dir.root.clone(),
        policy,
        true,
        Some(custom_params),
        None,
        false,
        0,
    );
    let _ = rt.on_host_opened(&endpoint, &desc);
    let mut net = NetPlay::new(endpoint, Instant::now(), true);
    net.host_runtime = Some(rt);
    net.poll_lobby();
    let _ = net.take_session_events();

    let _ = net
        .dispatch_host_request(
            &NetRequest::HostCommand(Text(b".bot 2 hard".to_vec())),
            true,
            "net",
        )
        .unwrap();
    assert_eq!(net.endpoint.bot_ids().len(), 2);

    let start_evs = net
        .dispatch_host_request(&NetRequest::Start { vets: None }, true, "net")
        .unwrap();
    assert!(
        start_evs
            .iter()
            .any(|e| matches!(e, NetEvent::Configuration(CODE_START)))
    );

    net.begin_map(None);
    let mut sim = start_sim(&net.film_header(), &dir.root).unwrap();
    sim.recorded_commands = Some(Vec::new());
    net.map_loaded();

    let mut speed = GameSpeed::new(GameMode::Network, false, NORMAL_INDEX);
    for _ in 0..40 {
        std::thread::sleep(Duration::from_millis(25));
        let _ = net.poll(&mut sim);
        let mut frame = net.frame(&mut sim, &mut speed, 2);
        while frame.next_body(&mut super::SimNet(&mut sim)) {
            crate::film_report::step(&mut sim);
            let _ = net.after_body(&mut sim);
        }
        let _ = net.after_batch(&mut sim, frame.step);
    }

    assert!(sim.current_tick >= 20);
    assert!(sim.out_of_sync.is_empty());
    let driver = net.bot_driver.as_ref().expect("HostBotDriver initialized");
    assert_eq!(driver.roster().bots()[0].params().reaction_delay_ticks, 11);

    let non_null_commands = sim
        .recorded_commands
        .as_deref()
        .unwrap_or_default()
        .iter()
        .filter(|c| c.command_type != CommandType::Null && c.command_type != CommandType::Sync)
        .count();
    assert!(
        non_null_commands > 0,
        "Myth II NetPlay client host must stamp non-null bot commands into Simulation"
    );
    net.leave();
}

#[test]
fn tfl_client_host_menu_switches_plugin_ignores_ours_hello_and_steps_bots_in_match() {
    let dir = SynthTflDir::new("tfl-match");
    let archive = Arc::new(mandrake_tag::tag_files::open_tfl_tags(&dir.root).unwrap());
    let game_archive = mandrake_tag::tag_files::open_tfl_tags(&dir.root).unwrap();
    let tfl_game = TflGame::with(&dir.root, game_archive, TflPrefs::default(), None);
    let mut session = Session::new_tfl(tfl_game, Some(Progress::default()), dir.words);
    let mut menu_net = TflMenuNet::new_with_options(
        Arc::clone(&archive),
        true,
        None,
        Some(dir.root.clone()),
        TflWireMode::Mandrake,
        None,
    );
    menu_net.set_base_archive(archive);

    menu_net.step(&mut session);
    let _ = tfl_pump(&mut session, None, &mut menu_net, None);

    session.act(Action::Multiplayer);
    session.act(Action::Ok);
    session.act(Action::HostGame {
        name: Text(b"TFL Bot Host".to_vec()),
        password: Text::default(),
        port: 0,
        autohost: true,
    });
    let _ = tfl_pump(&mut session, None, &mut menu_net, None);
    menu_net.step(&mut session);
    let _ = tfl_pump(&mut session, None, &mut menu_net, None);

    let Screen::Net(NetScreen::Lobby(lobby)) = session.screen() else {
        panic!("expected TFL lobby");
    };
    assert!(lobby.autohost);
    assert_eq!(lobby.players[0].field_22, SERVER_MARK);

    let listen_addr = menu_net.listen_addr().expect("TFL host listening");
    let mut guest = join_tcp_guest(GameKind::Tfl, listen_addr, b"TflGuest", true);
    for _ in 0..10 {
        menu_net.step(&mut session);
        let _ = tfl_pump(&mut session, None, &mut menu_net, None);
        let _ = guest.poll(10);
        std::thread::sleep(Duration::from_millis(2));
    }
    assert!(guest.joiner().local_id().is_some());
    for _ in 0..8 {
        menu_net.step(&mut session);
        let _ = tfl_pump(&mut session, None, &mut menu_net, None);
        let _ = guest.poll(20);
        std::thread::sleep(Duration::from_millis(2));
    }
    assert!(
        !guest.joiner().is_owner(),
        "TFL Shift+Host (SERVER_MARK) must never grant Owner to a guest"
    );
    assert!(!guest.joiner_mut().send_ours(Ours::Lock { locked: true }));
    guest.leave();
    for _ in 0..8 {
        menu_net.step(&mut session);
        let _ = tfl_pump(&mut session, None, &mut menu_net, None);
        std::thread::sleep(Duration::from_millis(2));
    }

    session.act(Action::ChatCommand(
        chat_commands::parse(b".map tflp").unwrap(),
    ));
    let _ = tfl_pump(&mut session, None, &mut menu_net, None);
    menu_net.step(&mut session);
    let _ = tfl_pump(&mut session, None, &mut menu_net, None);
    let Screen::Net(NetScreen::Lobby(lobby)) = session.screen() else {
        panic!("expected TFL lobby");
    };
    assert_eq!(lobby.description.parameters.mesh, *b"tflp");
    assert_eq!(lobby.description.field_230, dir.ext_plugin_checksum);
    assert!(
        menu_net
            .active_archive()
            .find_tag_by_id(FourCC(*b"mesh"), FourCC(*b"tflp"))
            .is_some(),
        "host .map to external TFL plugin must switch TflMenuNet active archive"
    );

    session.act(Action::ChatCommand(
        chat_commands::parse(b".map 4arm").unwrap(),
    ));
    session.act(Action::ChatCommand(
        chat_commands::parse(b".bot 2").unwrap(),
    ));
    let _ = tfl_pump(&mut session, None, &mut menu_net, None);
    menu_net.step(&mut session);
    let _ = tfl_pump(&mut session, None, &mut menu_net, None);

    let Screen::Net(NetScreen::Lobby(lobby)) = session.screen() else {
        panic!("expected TFL lobby");
    };
    assert_eq!(
        lobby
            .players
            .iter()
            .filter(|p| p.field_22 == BOT_MARK)
            .count(),
        2
    );
    assert!(lobby.can_start);

    session.act(Action::StartNetGame);
    let launch = tfl_pump(&mut session, None, &mut menu_net, None);
    assert!(launch.is_some());

    let film_out = dir.root.join("tfl-test-film");
    let args =
        Args::try_parse_from(["mandrake", "--net-film", film_out.to_str().unwrap()]).unwrap();
    let (mut window, _map, mut replay) = menu_net.take_game(&args, &dir.root).unwrap();
    for _ in 0..40 {
        std::thread::sleep(Duration::from_millis(25));
        let _ = window.frame(&mut replay, 2);
    }
    assert!(window.tick() >= 20);
    assert!(window.play.net.out_of_sync.is_empty());
    let bot_cmds = window
        .play
        .net
        .recorded
        .iter()
        .filter(|c| c.command_type != CommandType::Null && c.command_type != CommandType::Sync)
        .count();
    assert!(
        bot_cmds > 0,
        "TFL TflNetWindow client host must record stamped bot commands"
    );
    window.leave();
}

#[test]
fn m3_client_host_menu_runs_lobby_commands_and_steps_bots_in_match() {
    let dir = SynthM3Dir::new("m3-match");
    let archive = Arc::new(mandrake_tag::m3::open_m3_tags(&dir.root).unwrap());
    let m3_game = M3Game::with_shared_archive(
        &dir.root,
        Arc::clone(&archive),
        M3Prefs::default(),
        None,
        None,
    );
    let mut session = Session::new_m3(m3_game, Some(Progress::default()));
    let mut menu_net = M3MenuNet::new(dir.root.clone(), archive, true, None);

    menu_net.step(&mut session);
    m3_pump_for_test(&mut session, &mut menu_net);

    session.act(Action::Multiplayer);
    session.act(Action::Ok);
    session.act(Action::HostGame {
        name: Text(b"M3 Bot Host".to_vec()),
        password: Text::default(),
        port: 0,
        autohost: true,
    });
    m3_pump_for_test(&mut session, &mut menu_net);
    menu_net.step(&mut session);
    m3_pump_for_test(&mut session, &mut menu_net);

    let Screen::Net(NetScreen::Lobby(lobby)) = session.screen() else {
        panic!("expected Myth III lobby");
    };
    assert!(lobby.autohost);
    assert_ne!(lobby.description.parameters.options & M3_HOST_OBSERVER, 0);
    assert!(!lobby.can_start);

    session.act(Action::ChatCommand(
        chat_commands::parse(b".bot 2").unwrap(),
    ));
    m3_pump_for_test(&mut session, &mut menu_net);
    menu_net.step(&mut session);
    m3_pump_for_test(&mut session, &mut menu_net);

    let Screen::Net(NetScreen::Lobby(lobby)) = session.screen() else {
        panic!("expected Myth III lobby");
    };
    assert_eq!(
        lobby
            .players
            .iter()
            .filter(|p| p.field_22 == BOT_MARK)
            .count(),
        2
    );
    assert!(lobby.can_start);

    session.act(Action::StartNetGame);
    let started = m3_pump_for_test(&mut session, &mut menu_net);
    assert!(started);

    let film_out = dir.root.join("m3-test-film");
    let args =
        Args::try_parse_from(["mandrake", "--net-film", film_out.to_str().unwrap()]).unwrap();
    let (mut window, mut sim) = menu_net.take_game_sim(&args, &dir.root).unwrap();
    for _ in 0..40 {
        std::thread::sleep(Duration::from_millis(25));
        let frame = window.frame(&mut sim, 2);
        assert!(frame.out_of_sync.is_empty());
    }
    assert!(window.tick() >= 20);
    assert!(window.play.net.out_of_sync.is_empty());
    let bot_cmds = window
        .play
        .net
        .recorded
        .iter()
        .filter(|c| c.command_type != CommandType::Null && c.command_type != CommandType::Sync)
        .count();
    assert!(
        bot_cmds > 0,
        "Myth III M3NetWindow client host must record stamped bot commands"
    );
    window.leave();
}

fn m3_pump_for_test(session: &mut Session, net: &mut M3MenuNet) -> bool {
    let mut started = false;
    for _ in 0..16 {
        let reqs = session.take_requests();
        if reqs.is_empty() {
            break;
        }
        for req in reqs {
            if matches!(req, Request::LoadGame { .. }) {
                started = true;
                continue;
            }
            let on_ms = session.active_game_is_metaserver();
            for ev in net.perform(req, None, on_ms) {
                session.game_event(GameEvent::Net(ev));
            }
        }
    }
    started
}
