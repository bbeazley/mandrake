use std::collections::BTreeMap;
use std::io::{Cursor, Read, Seek, SeekFrom, Write};

use mandrake_common::{FourCC, M2Error};

use crate::binary::{
    CommandBlockPacker, SliceReader, be_i16, be_i32, be_u16, be_u32, c_string, c_string_trimmed,
    put_u16, put_u32,
};
use crate::command::{
    AttackLocationCommand, CommandPacket, CommandPayload, CommandType, GeneralCommand,
    MovementCommand, PickUpCommand, RenameCommand, SyncCommand, TargetCommand, TickCommands,
    read_command_stream,
};
use crate::header::PluginInfo;
use crate::writer::tag_header;

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct M3PlayerInfo {
    pub slot: usize,
    pub team: i16,
    pub field_02: i16,
    pub name: String,
    #[serde(default)]
    pub primary_color: [u16; 3],
    #[serde(default)]
    pub secondary_color: [u16; 3],
}

impl M3PlayerInfo {
    pub const SIZE: usize = 0xb0;
    pub const NAME_OFFSET: usize = 0x30;
    pub const NAME_MAX: usize = 64;
    pub const PRIMARY_COLOR_OFFSET: usize = 0x94;
    pub const SECONDARY_COLOR_OFFSET: usize = 0x9c;

    fn parse(slot: usize, data: &[u8]) -> Self {
        Self {
            slot,
            team: be_i16(data, 0),
            field_02: be_i16(data, 2),
            name: c_string_trimmed(&data[Self::NAME_OFFSET..Self::NAME_OFFSET + Self::NAME_MAX]),
            primary_color: [
                be_u16(data, Self::PRIMARY_COLOR_OFFSET),
                be_u16(data, Self::PRIMARY_COLOR_OFFSET + 2),
                be_u16(data, Self::PRIMARY_COLOR_OFFSET + 4),
            ],
            secondary_color: [
                be_u16(data, Self::SECONDARY_COLOR_OFFSET),
                be_u16(data, Self::SECONDARY_COLOR_OFFSET + 2),
                be_u16(data, Self::SECONDARY_COLOR_OFFSET + 4),
            ],
        }
    }

    pub fn to_bytes(&self) -> [u8; Self::SIZE] {
        let mut out = [0u8; Self::SIZE];
        put_u16(&mut out, 0, self.team as u16);
        put_u16(&mut out, 2, self.field_02 as u16);
        put_u32(&mut out, 8, u32::MAX);
        let name = crate::mac_roman::encode(&self.name);
        let len = name.len().min(Self::NAME_MAX - 1);
        out[Self::NAME_OFFSET..Self::NAME_OFFSET + len].copy_from_slice(&name[..len]);
        for i in 0..3 {
            put_u16(
                &mut out,
                Self::PRIMARY_COLOR_OFFSET + i * 2,
                self.primary_color[i],
            );
            put_u16(
                &mut out,
                Self::SECONDARY_COLOR_OFFSET + i * 2,
                self.secondary_color[i],
            );
        }
        out
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct M3MonsterInitializer {
    pub player_id: u32,
    pub unit_tag: FourCC,
    pub monster_tag: FourCC,
    pub experience: u8,
    pub field_8f_plus_one: u8,
    pub permutation: u8,
    pub name_index: u8,
    pub name: String,
}

impl M3MonsterInitializer {
    pub const SIZE: usize = 0x68;
    pub const NAME_OFFSET: usize = 0x54;
    pub const MAX_BLOCK_BYTES: u32 = 104 * 1024;

    fn parse(r: &[u8; Self::SIZE]) -> Self {
        Self {
            player_id: be_u32(r, 0x04),
            unit_tag: FourCC([r[0x08], r[0x09], r[0x0a], r[0x0b]]),
            monster_tag: FourCC([r[0x0c], r[0x0d], r[0x0e], r[0x0f]]),
            experience: r[0x10],
            field_8f_plus_one: r[0x11],
            permutation: r[0x12],
            name_index: r[0x13],
            name: c_string(&r[Self::NAME_OFFSET..Self::SIZE]),
        }
    }

    pub fn to_bytes(&self) -> [u8; Self::SIZE] {
        let mut r = [0u8; Self::SIZE];
        r[0x00] = 0xff;
        r[0x01] = 0xff;
        put_u32(&mut r, 0x04, self.player_id);
        r[0x08..0x0c].copy_from_slice(&self.unit_tag.0);
        r[0x0c..0x10].copy_from_slice(&self.monster_tag.0);
        r[0x10] = self.experience;
        r[0x11] = self.field_8f_plus_one;
        r[0x12] = self.permutation;
        r[0x13] = self.name_index;
        let name = crate::mac_roman::encode(&self.name);
        let len = name.len().min(Self::SIZE - Self::NAME_OFFSET - 1);
        r[Self::NAME_OFFSET..Self::NAME_OFFSET + len].copy_from_slice(&name[..len]);
        r
    }
}

impl From<M3MonsterInitializer> for crate::header::MonsterInitializer {
    fn from(v: M3MonsterInitializer) -> Self {
        Self {
            player_id: v.player_id,
            unit_tag: v.unit_tag,
            monster_tag: v.monster_tag,
            experience: v.experience,
            field_8f_plus_one: v.field_8f_plus_one,
            permutation: v.permutation,
            name_index: v.name_index,
            name: v.name,
        }
    }
}

impl From<crate::header::MonsterInitializer> for M3MonsterInitializer {
    fn from(v: crate::header::MonsterInitializer) -> Self {
        Self {
            player_id: v.player_id,
            unit_tag: v.unit_tag,
            monster_tag: v.monster_tag,
            experience: v.experience,
            field_8f_plus_one: v.field_8f_plus_one,
            permutation: v.permutation,
            name_index: v.name_index,
            name: v.name,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct M3SavedObserver {
    pub x: i32,
    pub y: i32,
    pub facing: i16,
    pub zoom: i32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct M3Thumbnail {
    pub width: u16,
    pub height: u16,
    pub argb: Vec<u8>,
    pub observer: Option<M3SavedObserver>,
}

impl M3Thumbnail {
    pub const EXPECTED_WIDTH: u16 = 320;
    pub const EXPECTED_HEIGHT: u16 = 240;
    pub const HEADER_SIZE: usize = 0xa34;
    pub const MAX_BYTES: usize = 4 * 1024 * 1024;

    pub fn black() -> Self {
        let pixels = usize::from(Self::EXPECTED_WIDTH) * usize::from(Self::EXPECTED_HEIGHT);
        let mut argb = Vec::with_capacity(pixels * 4);
        for _ in 0..pixels {
            argb.extend_from_slice(&[0xff, 0, 0, 0]);
        }
        Self {
            width: Self::EXPECTED_WIDTH,
            height: Self::EXPECTED_HEIGHT,
            argb,
            observer: None,
        }
    }

    pub fn from_rgba(width: u16, height: u16, rgba: &[u8]) -> Self {
        let mut argb = Vec::with_capacity(rgba.len());
        for px in rgba.as_chunks::<4>().0 {
            argb.extend_from_slice(&[px[3], px[0], px[1], px[2]]);
        }
        Self {
            width,
            height,
            argb,
            observer: None,
        }
    }

    pub fn with_observer(mut self, observer: M3SavedObserver) -> Self {
        self.observer = Some(observer);
        self
    }

    pub fn to_rgba(&self) -> Vec<u8> {
        let mut rgba = Vec::with_capacity(self.argb.len());
        for px in self.argb.as_chunks::<4>().0 {
            rgba.extend_from_slice(&[px[1], px[2], px[3], px[0]]);
        }
        rgba
    }

    fn write_block(&self, out: &mut Vec<u8>) {
        let start = out.len();
        out.resize(start + Self::HEADER_SIZE, 0);
        put_u16(out, start, self.width);
        put_u16(out, start + 2, self.height);
        if let Some(obs) = self.observer {
            put_u32(out, start + 0x04, obs.x as u32);
            put_u32(out, start + 0x08, obs.y as u32);
            put_u16(out, start + 0x0c, obs.facing as u16);
            put_u16(
                out,
                start + 0x10,
                crate::saved_game::SNAPSHOT_FORMAT_32_BIT as u16,
            );
            put_u32(out, start + 0x14, obs.zoom as u32);
        }
        out.extend_from_slice(&self.argb);
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct M3RecordingHeader {
    pub name: String,
    pub tag_type: FourCC,
    pub tag_id: FourCC,
    pub version: u16,
    pub sub_version: u16,
    pub commands_offset: u32,
    pub end_tick: u32,
    pub mode: i16,
    pub game_type: i16,
    pub game_options_flags: u32,
    pub time_limit: u32,
    pub mesh_tag_id: FourCC,
    pub difficulty: i16,
    pub max_players: i16,
    pub team_size: i16,
    pub initial_seed: u32,
    pub planning_time: u32,
    pub local_player: i16,
    pub timestamp: String,
    pub active_plugins: Vec<PluginInfo>,
    pub players: Vec<M3PlayerInfo>,
    pub thumbnail: Option<M3Thumbnail>,
    pub monster_initializers: Vec<M3MonsterInitializer>,
}

impl M3RecordingHeader {
    pub const TAG_HEADER_SIZE: usize = 0x40;
    pub const FIXED_HEADER_SIZE: usize = 0x13a8;
    pub const PLAYERS_COUNT_OFFSET: usize = 0x850;
    pub const PLAYERS_OFFSET: usize = 0x854;
    pub const PLAYER_SLOTS: usize = 16;
    pub const TIMESTAMP_OFFSET: usize = 0x1368;
    pub const TAG_TYPE: FourCC = FourCC(*b"reco");
    pub const SAVE_TAG_TYPE: FourCC = FourCC(*b"save");
    pub const SIGNATURE: FourCC = FourCC(*b"mth2");

    pub fn is_m3_film(bytes: &[u8]) -> bool {
        if bytes.len() < Self::TAG_HEADER_SIZE + 0x1c {
            return false;
        }
        let is_tag = (bytes[36..40] == Self::TAG_TYPE.0 || bytes[36..40] == Self::SAVE_TAG_TYPE.0)
            && bytes[60..64] == Self::SIGNATURE.0;
        if !is_tag {
            return false;
        }
        let data_offset = (be_u32(bytes, 44) as usize).max(Self::TAG_HEADER_SIZE);
        let Some(body) = bytes.get(data_offset..) else {
            return false;
        };
        if body.len() < 0x1c {
            return false;
        }
        let version = be_u16(body, 0);
        let thumb_off = be_u32(body, 0x0c) as usize;
        let thumb_sz = be_u32(body, 0x10) as usize;
        version == 3 && thumb_off == Self::FIXED_HEADER_SIZE && thumb_sz >= 320 * 240 * 4
    }

    pub fn read<R: Read + Seek>(reader: &mut R) -> Result<(Self, u64), M2Error> {
        let mut tag = [0u8; Self::TAG_HEADER_SIZE];
        reader.seek(SeekFrom::Start(0))?;
        if let Err(e) = reader.read_exact(&mut tag) {
            if e.kind() == std::io::ErrorKind::UnexpectedEof {
                return Err(M2Error::ReplayParse(
                    "M3 recording too short for tag header".to_string(),
                ));
            }
            return Err(M2Error::Io(e));
        }
        if tag[36..40] != Self::TAG_TYPE.0 && tag[36..40] != Self::SAVE_TAG_TYPE.0 {
            return Err(M2Error::InvalidMagic {
                expected: "reco".to_string(),
                found: String::from_utf8_lossy(&tag[36..40]).into_owned(),
            });
        }
        if tag[60..64] != Self::SIGNATURE.0 {
            return Err(M2Error::InvalidMagic {
                expected: "mth2".to_string(),
                found: String::from_utf8_lossy(&tag[60..64]).into_owned(),
            });
        }

        let name = c_string_trimmed(&tag[4..36]);
        let tag_type = FourCC([tag[36], tag[37], tag[38], tag[39]]);
        let tag_id = FourCC([tag[40], tag[41], tag[42], tag[43]]);
        let data_offset = u64::from(be_u32(&tag, 44)).max(Self::TAG_HEADER_SIZE as u64);

        let file_len = reader.seek(SeekFrom::End(0))?;
        reader.seek(SeekFrom::Start(data_offset))?;

        let mut hdr = vec![0u8; Self::FIXED_HEADER_SIZE];
        reader.read_exact(&mut hdr)?;

        let version = be_u16(&hdr, 0);
        let sub_version = be_u16(&hdr, 2);
        if version != 3 {
            return Err(M2Error::ReplayParse(format!(
                "M3 recording version {version}, expected 3"
            )));
        }

        let commands_offset = be_u32(&hdr, 0x04);
        let end_tick = be_u32(&hdr, 0x08);
        let thumb_offset = be_u32(&hdr, 0x0c);
        let thumb_size = be_u32(&hdr, 0x10);
        let init_offset = be_u32(&hdr, 0x14);
        let init_size = be_u32(&hdr, 0x18);

        let commands_start = data_offset + u64::from(commands_offset);
        if (commands_offset as usize) < Self::FIXED_HEADER_SIZE || commands_start > file_len {
            return Err(M2Error::ReplayParse(format!(
                "M3 recording bad command offset: {commands_offset} in {file_len}-byte file"
            )));
        }

        let mode = be_i16(&hdr, 0x24);
        let game_type = be_i16(&hdr, 0x26);
        let game_options_flags = be_u32(&hdr, 0x28);
        let time_limit = be_u32(&hdr, 0x2c);
        let mesh_tag_id = FourCC([hdr[0x30], hdr[0x31], hdr[0x32], hdr[0x33]]);
        let difficulty = be_i16(&hdr, 0x34);
        let max_players = be_i16(&hdr, 0x36);
        let team_size = be_i16(&hdr, 0x3a);
        let initial_seed = be_u32(&hdr, 0x3c);
        let planning_time = be_u32(&hdr, 0x40);

        let active_plugins = parse_plugins(&hdr[0x50..Self::PLAYERS_COUNT_OFFSET]);

        let raw_player_count = be_i16(&hdr, Self::PLAYERS_COUNT_OFFSET);
        let local_player = be_i16(&hdr, Self::PLAYERS_COUNT_OFFSET + 2);
        let player_count = raw_player_count.clamp(0, Self::PLAYER_SLOTS as i16) as usize;
        let mut players = Vec::with_capacity(player_count);
        for slot in 0..player_count {
            let off = Self::PLAYERS_OFFSET + slot * M3PlayerInfo::SIZE;
            players.push(M3PlayerInfo::parse(
                slot,
                &hdr[off..off + M3PlayerInfo::SIZE],
            ));
        }

        let timestamp = c_string_trimmed(&hdr[Self::TIMESTAMP_OFFSET..Self::FIXED_HEADER_SIZE]);

        let thumbnail = read_thumbnail(
            reader,
            tag_type,
            data_offset,
            thumb_offset,
            thumb_size,
            file_len,
        )?;
        let monster_initializers =
            read_m3_initializers(reader, data_offset, init_offset, init_size, file_len)?;

        Ok((
            Self {
                name,
                tag_type,
                tag_id,
                version,
                sub_version,
                commands_offset,
                end_tick,
                mode,
                game_type,
                game_options_flags,
                time_limit,
                mesh_tag_id,
                difficulty,
                max_players,
                team_size,
                initial_seed,
                planning_time,
                local_player,
                timestamp,
                active_plugins,
                players,
                thumbnail,
                monster_initializers,
            },
            commands_start,
        ))
    }
    pub fn saved_observer(&self) -> Option<M3SavedObserver> {
        self.thumbnail.as_ref().and_then(|t| t.observer)
    }
}

fn parse_plugins(region: &[u8]) -> Vec<PluginInfo> {
    if region.len() < 2 {
        return Vec::new();
    }
    let count = (be_u16(region, 0) as usize).min(16);
    let mut out = Vec::new();
    let mut off = 2;
    for _ in 0..count {
        if off + 4 > region.len() {
            break;
        }
        let checksum = be_u32(region, off);
        off += 4;

        let name_max = (region.len() - off).min(32);
        let raw_name = &region[off..off + name_max];
        let name_len = raw_name
            .iter()
            .position(|&b| b == 0)
            .unwrap_or(raw_name.len());
        let name = crate::mac_roman::decode(&raw_name[..name_len]);
        off = (off + name_len + 1).min(region.len());

        let url_max = (region.len() - off).min(64);
        let raw_url = &region[off..off + url_max];
        let url_len = raw_url
            .iter()
            .position(|&b| b == 0)
            .unwrap_or(raw_url.len());
        let url = crate::mac_roman::decode(&raw_url[..url_len]);
        off = (off + url_len + 1).min(region.len());

        if !name.is_empty() {
            out.push(PluginInfo {
                name,
                url,
                checksum,
            });
        }
    }
    out
}

fn read_thumbnail<R: Read + Seek>(
    reader: &mut R,
    tag_type: FourCC,
    data_offset: u64,
    offset: u32,
    size: u32,
    file_len: u64,
) -> Result<Option<M3Thumbnail>, M2Error> {
    if size == 0 {
        return Ok(None);
    }
    let start = data_offset
        .checked_add(u64::from(offset))
        .ok_or_else(|| M2Error::ReplayParse("M3 thumbnail offset overflow".to_string()))?;
    let end = start
        .checked_add(u64::from(size))
        .ok_or_else(|| M2Error::ReplayParse("M3 thumbnail end overflow".to_string()))?;
    if size < 4 || end > file_len {
        return Err(M2Error::ReplayParse(format!(
            "M3 thumbnail block out of bounds: {size} bytes at {start} of {file_len}"
        )));
    }
    reader.seek(SeekFrom::Start(start))?;
    let mut dims = [0u8; 4];
    reader.read_exact(&mut dims)?;
    let width = be_u16(&dims, 0);
    let height = be_u16(&dims, 2);
    let pixel_bytes = usize::from(width)
        .checked_mul(usize::from(height))
        .and_then(|p| p.checked_mul(4))
        .ok_or_else(|| {
            M2Error::ReplayParse(format!("M3 thumbnail dimensions {width}x{height} overflow"))
        })?;
    let max_in_block = usize::try_from(size.saturating_sub(4)).unwrap_or(usize::MAX);
    if pixel_bytes == 0 || pixel_bytes > max_in_block || pixel_bytes > M3Thumbnail::MAX_BYTES {
        return Err(M2Error::ReplayParse(format!(
            "M3 thumbnail dimensions {width}x{height} ({pixel_bytes} B) invalid for block ({size} B)"
        )));
    }
    // The 32-bit ARGB pixels sit flush at the end of the thumbnail block after its metadata header.
    let pixels_start = end - pixel_bytes as u64;
    let header_bytes = pixels_start - start;
    let observer =
        if tag_type == M3RecordingHeader::SAVE_TAG_TYPE && header_bytes >= 0x18 {
            let mut meta = [0u8; 0x14];
            reader.read_exact(&mut meta)?;
            let x = be_i32(&meta, 0x00);
            let y = be_i32(&meta, 0x04);
            let facing = be_i16(&meta, 0x08);
            let format = be_i16(&meta, 0x0c);
            let zoom = be_i32(&meta, 0x10);
            (format != 0 || x != 0 || y != 0 || facing != 0 || zoom != 0)
                .then_some(M3SavedObserver { x, y, facing, zoom })
        } else {
            None
        };
    reader.seek(SeekFrom::Start(pixels_start))?;
    let mut argb = vec![0u8; pixel_bytes];
    reader.read_exact(&mut argb)?;
    Ok(Some(M3Thumbnail {
        width,
        height,
        argb,
        observer,
    }))
}

fn read_m3_initializers<R: Read + Seek>(
    reader: &mut R,
    data_offset: u64,
    offset: u32,
    size: u32,
    file_len: u64,
) -> Result<Vec<M3MonsterInitializer>, M2Error> {
    if size == 0 {
        return Ok(Vec::new());
    }
    let start = data_offset
        .checked_add(u64::from(offset))
        .ok_or_else(|| M2Error::ReplayParse("M3 initializer offset overflow".to_string()))?;
    let end = start
        .checked_add(u64::from(size))
        .ok_or_else(|| M2Error::ReplayParse("M3 initializer end overflow".to_string()))?;
    if size > M3MonsterInitializer::MAX_BLOCK_BYTES
        || !(size as usize).is_multiple_of(M3MonsterInitializer::SIZE)
        || end > file_len
    {
        return Err(M2Error::ReplayParse(format!(
            "M3 bad monster initializer block: {size} bytes at offset {start} of a {file_len}-byte film"
        )));
    }
    reader.seek(SeekFrom::Start(start))?;
    let mut block = vec![0u8; size as usize];
    reader.read_exact(&mut block)?;
    let (records, _) = block.as_chunks::<{ M3MonsterInitializer::SIZE }>();
    Ok(records.iter().map(M3MonsterInitializer::parse).collect())
}

#[derive(Debug, Clone, PartialEq)]
pub struct M3Recording {
    pub header: M3RecordingHeader,
    pub tick_commands: Vec<TickCommands>,
}

impl M3Recording {
    pub fn open<R: Read + Seek>(reader: &mut R) -> Result<Self, M2Error> {
        let (header, commands_start) = M3RecordingHeader::read(reader)?;
        let tick_commands = read_command_stream(reader, commands_start)?;
        Ok(Self {
            header,
            tick_commands,
        })
    }

    pub fn from_bytes(bytes: &[u8]) -> Result<Self, M2Error> {
        let mut cursor = Cursor::new(bytes);
        Self::open(&mut cursor)
    }

    pub fn to_bytes(&self) -> Result<Vec<u8>, M2Error> {
        let h = &self.header;
        if h.tag_type != M3RecordingHeader::TAG_TYPE
            && h.tag_type != M3RecordingHeader::SAVE_TAG_TYPE
        {
            return Err(M2Error::InvalidMagic {
                expected: "reco or save".to_owned(),
                found: h.tag_type.to_string(),
            });
        }
        let init_bytes = h
            .monster_initializers
            .len()
            .saturating_mul(M3MonsterInitializer::SIZE);
        if init_bytes > M3MonsterInitializer::MAX_BLOCK_BYTES as usize {
            return Err(M2Error::ReplayParse(format!(
                "M3 monster initializer block too large: {init_bytes} bytes"
            )));
        }

        let fallback_thumb;
        let thumb = match h.thumbnail.as_ref() {
            Some(t)
                if t.width > 0
                    && t.height > 0
                    && usize::from(t.width)
                        .checked_mul(usize::from(t.height))
                        .and_then(|p| p.checked_mul(4))
                        == Some(t.argb.len())
                    && t.argb.len() <= M3Thumbnail::MAX_BYTES =>
            {
                t
            }
            _ => {
                fallback_thumb = M3Thumbnail::black();
                &fallback_thumb
            }
        };

        let thumb_offset = u32::try_from(M3RecordingHeader::FIXED_HEADER_SIZE)
            .map_err(|_| M2Error::ReplayParse("M3 fixed header size overflow".to_owned()))?;
        let thumb_size = M3Thumbnail::HEADER_SIZE
            .checked_add(thumb.argb.len())
            .and_then(|n| u32::try_from(n).ok())
            .ok_or_else(|| M2Error::ReplayParse("M3 thumbnail block size overflow".to_owned()))?;
        let init_offset = thumb_offset
            .checked_add(thumb_size)
            .ok_or_else(|| M2Error::ReplayParse("M3 initializer offset overflow".to_owned()))?;
        let init_size = u32::try_from(init_bytes)
            .map_err(|_| M2Error::ReplayParse("M3 initializer block size overflow".to_owned()))?;
        let commands_offset = init_offset
            .checked_add(init_size)
            .ok_or_else(|| M2Error::ReplayParse("M3 commands offset overflow".to_owned()))?;
        let version = if h.version == 0 { 3 } else { h.version };

        let mut out =
            Vec::with_capacity(M3RecordingHeader::TAG_HEADER_SIZE + commands_offset as usize + 64);
        let tag_name = crate::mac_roman::encode(&h.name);
        out.extend_from_slice(&tag_header(&tag_name, h.tag_type, h.tag_id, version));

        let body_start = out.len();
        out.resize(body_start + M3RecordingHeader::FIXED_HEADER_SIZE, 0);
        let hdr = &mut out[body_start..body_start + M3RecordingHeader::FIXED_HEADER_SIZE];
        put_u16(hdr, 0x00, version);
        put_u16(hdr, 0x02, h.sub_version);
        put_u32(hdr, 0x04, commands_offset);
        put_u32(hdr, 0x08, h.end_tick);
        put_u32(hdr, 0x0c, thumb_offset);
        put_u32(hdr, 0x10, thumb_size);
        put_u32(hdr, 0x14, init_offset);
        put_u32(hdr, 0x18, init_size);
        put_u32(hdr, 0x1c, commands_offset);
        put_u16(hdr, 0x24, h.mode as u16);
        put_u16(hdr, 0x26, h.game_type as u16);
        put_u32(hdr, 0x28, h.game_options_flags);
        put_u32(hdr, 0x2c, h.time_limit);
        hdr[0x30..0x34].copy_from_slice(&h.mesh_tag_id.0);
        put_u16(hdr, 0x34, h.difficulty as u16);
        put_u16(hdr, 0x36, h.max_players as u16);
        put_u16(hdr, 0x38, (h.initial_seed & 0xffff) as u16);
        put_u16(hdr, 0x3a, h.team_size as u16);
        put_u32(hdr, 0x3c, h.initial_seed);
        put_u32(hdr, 0x40, h.planning_time);

        encode_plugins(
            &h.active_plugins,
            &mut hdr[0x50..M3RecordingHeader::PLAYERS_COUNT_OFFSET],
        );

        let player_count = h.players.len().min(M3RecordingHeader::PLAYER_SLOTS);
        put_u16(
            hdr,
            M3RecordingHeader::PLAYERS_COUNT_OFFSET,
            player_count as u16,
        );
        put_u16(
            hdr,
            M3RecordingHeader::PLAYERS_COUNT_OFFSET + 2,
            h.local_player as u16,
        );
        for (slot, player) in h.players.iter().take(player_count).enumerate() {
            let off = M3RecordingHeader::PLAYERS_OFFSET + slot * M3PlayerInfo::SIZE;
            hdr[off..off + M3PlayerInfo::SIZE].copy_from_slice(&player.to_bytes());
        }

        let ts = crate::mac_roman::encode(&h.timestamp);
        let ts_max = M3RecordingHeader::FIXED_HEADER_SIZE - M3RecordingHeader::TIMESTAMP_OFFSET - 1;
        let ts_len = ts.len().min(ts_max);
        hdr[M3RecordingHeader::TIMESTAMP_OFFSET..M3RecordingHeader::TIMESTAMP_OFFSET + ts_len]
            .copy_from_slice(&ts[..ts_len]);

        thumb.write_block(&mut out);

        for init in &h.monster_initializers {
            out.extend_from_slice(&init.to_bytes());
        }

        let mut packer = CommandBlockPacker::new();
        for tc in &self.tick_commands {
            for cmd in &tc.commands {
                packer.push(&mut out, &cmd.to_bytes());
            }
        }
        packer.flush(&mut out, true);

        Ok(out)
    }

    pub fn write_to<W: Write>(&self, writer: &mut W) -> Result<(), M2Error> {
        let bytes = self.to_bytes()?;
        writer.write_all(&bytes)?;
        Ok(())
    }

    pub fn total_command_count(&self) -> usize {
        self.tick_commands.iter().map(|tc| tc.commands.len()).sum()
    }

    pub fn command_count_by_type(&self) -> BTreeMap<CommandType, usize> {
        let mut counts = BTreeMap::new();
        for tc in &self.tick_commands {
            for cmd in &tc.commands {
                *counts.entry(cmd.command_type).or_insert(0) += 1;
            }
        }
        counts
    }

    pub fn iter_commands(&self) -> impl Iterator<Item = &CommandPacket> {
        self.tick_commands.iter().flat_map(|tc| &tc.commands)
    }
}

pub const M3_WIRE_SYNC: u8 = 1;
pub const M3_WIRE_GENERAL: u8 = 2;
pub const M3_WIRE_MOVEMENT: u8 = 3;
pub const M3_WIRE_TARGET: u8 = 4;
pub const M3_WIRE_ATTACK_LOCATION: u8 = 5;
pub const M3_WIRE_PICK_UP: u8 = 6;
pub const M3_WIRE_OBJECT_ACTIVATION: u8 = 7;
pub const M3_WIRE_RENAME: u8 = 8;
pub const M3_WIRE_ROTATION: u8 = 9;
pub const M3_WIRE_SYNC_FORMATION: u8 = 17;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct M3ObjectActivationCommand {
    pub flags: u16,
    pub object_index: i16,
    pub object_identifier: i16,
    pub unit_ids: Vec<u16>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct M3RotationCommand {
    pub flags: u16,
    pub delta_angle: i16,
    pub pivot_x: i32,
    pub pivot_y: i32,
    pub unit_ids: Vec<u16>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum M3Command<'a> {
    Sync(&'a SyncCommand),
    General(&'a GeneralCommand),
    Movement(&'a MovementCommand),
    Target(&'a TargetCommand),
    AttackLocation(&'a AttackLocationCommand),
    PickUp(&'a PickUpCommand),
    ObjectActivation(M3ObjectActivationCommand),
    Rename(RenameCommand),
    Rotation(M3RotationCommand),
    SyncFormation([i16; 20]),
    Other(u8),
}

pub fn decode_m3_command(cmd: &CommandPacket) -> Option<M3Command<'_>> {
    let wire = cmd.command_type.to_u8();
    match wire {
        M3_WIRE_SYNC => match &cmd.payload {
            CommandPayload::Sync(s) => Some(M3Command::Sync(s)),
            _ => None,
        },
        M3_WIRE_GENERAL => match &cmd.payload {
            CommandPayload::General(g) => Some(M3Command::General(g)),
            _ => None,
        },
        M3_WIRE_MOVEMENT => match &cmd.payload {
            CommandPayload::Movement(m) => Some(M3Command::Movement(m)),
            _ => None,
        },
        M3_WIRE_TARGET => match &cmd.payload {
            CommandPayload::Target(t) => Some(M3Command::Target(t)),
            _ => None,
        },
        M3_WIRE_ATTACK_LOCATION => match &cmd.payload {
            CommandPayload::AttackLocation(a) => Some(M3Command::AttackLocation(a)),
            _ => None,
        },
        M3_WIRE_PICK_UP => match &cmd.payload {
            CommandPayload::PickUp(p) => Some(M3Command::PickUp(p)),
            _ => None,
        },
        M3_WIRE_OBJECT_ACTIVATION => {
            let mut r = SliceReader::new(&cmd.raw_payload);
            let flags = r.u16()?;
            r.skip(2)?;
            let object_index = r.i16()?;
            let object_identifier = r.i16()?;
            let count = r.i16()?;
            Some(M3Command::ObjectActivation(M3ObjectActivationCommand {
                flags,
                object_index,
                object_identifier,
                unit_ids: r.u16_vec(count),
            }))
        }
        M3_WIRE_RENAME => {
            let mut r = SliceReader::new(&cmd.raw_payload);
            let unit_id = r.u16()?;
            let len = (r.u16()? as usize).min(r.remaining());
            let name = crate::mac_roman::decode(r.take(len)?);
            Some(M3Command::Rename(RenameCommand { unit_id, name }))
        }
        M3_WIRE_ROTATION => {
            let mut r = SliceReader::new(&cmd.raw_payload);
            let flags = r.u16()?;
            let delta_angle = r.i16()?;
            let pivot_x = r.i32()?;
            let pivot_y = r.i32()?;
            let count = r.i16()?;
            Some(M3Command::Rotation(M3RotationCommand {
                flags,
                delta_angle,
                pivot_x,
                pivot_y,
                unit_ids: r.u16_vec(count),
            }))
        }
        M3_WIRE_SYNC_FORMATION => {
            if cmd.raw_payload.len() < 40 {
                return None;
            }
            let mut fields = [0i16; 20];
            for (i, slot) in fields.iter_mut().enumerate() {
                *slot = be_i16(&cmd.raw_payload, i * 2);
            }
            Some(M3Command::SyncFormation(fields))
        }
        other => Some(M3Command::Other(other)),
    }
}

fn encode_plugins(plugins: &[PluginInfo], region: &mut [u8]) {
    if region.len() < 2 {
        return;
    }
    let mut off = 2usize;
    let mut written = 0u16;
    for plugin in plugins.iter().take(16) {
        let name = crate::mac_roman::encode(&plugin.name);
        let url = crate::mac_roman::encode(&plugin.url);
        let name = &name[..name.len().min(31)];
        let url = &url[..url.len().min(63)];
        let needed = 4 + name.len() + 1 + url.len() + 1;
        if off + needed > region.len() {
            break;
        }
        put_u32(region, off, plugin.checksum);
        off += 4;
        region[off..off + name.len()].copy_from_slice(name);
        off += name.len() + 1;
        region[off..off + url.len()].copy_from_slice(url);
        off += url.len() + 1;
        written += 1;
    }
    put_u16(region, 0, written);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::command::{
        AttackLocationCommand, CommandPayload, GeneralCommand, MovementCommand, TargetCommand,
        Waypoint,
    };
    use crate::writer::sync_command;

    fn sample_header(tag_type: FourCC) -> M3RecordingHeader {
        let mut rgba = vec![0u8; 320 * 240 * 4];
        for (i, px) in rgba.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            px[0] = (i % 251) as u8;
            px[1] = ((i / 320) % 240) as u8;
            px[2] = 0x7f;
            px[3] = 0xff;
        }
        M3RecordingHeader {
            name: "Yursgrad Run".to_owned(),
            tag_type,
            tag_id: FourCC(*b"yurs"),
            version: 3,
            sub_version: if tag_type == M3RecordingHeader::SAVE_TAG_TYPE {
                1
            } else {
                0
            },
            commands_offset: 0,
            end_tick: 1024,
            mode: 2,
            game_type: 13,
            game_options_flags: 0x60bc,
            time_limit: 0,
            mesh_tag_id: FourCC(*b"01yu"),
            difficulty: 2,
            max_players: 16,
            team_size: -1,
            initial_seed: 0x0058_a4b2,
            planning_time: 0,
            local_player: 0,
            timestamp: "Sat Nov 28 17:10:00 2026".to_owned(),
            active_plugins: vec![PluginInfo {
                name: "ffPatch".to_owned(),
                url: "https://example.invalid/ffpatch".to_owned(),
                checksum: 0x1234_5678,
            }],
            players: vec![
                M3PlayerInfo {
                    slot: 0,
                    team: 0,
                    field_02: 0,
                    name: "Light".to_owned(),
                    primary_color: [0xffff, 0xffff, 0xffff],
                    secondary_color: [0xffff, 0xffff, 0xffff],
                },
                M3PlayerInfo {
                    slot: 1,
                    team: 1,
                    field_02: 1,
                    name: "Dark".to_owned(),
                    primary_color: [0x4000, 0x4000, 0x4000],
                    secondary_color: [0x4000, 0x4000, 0x4000],
                },
            ],
            thumbnail: Some(M3Thumbnail::from_rgba(320, 240, &rgba)),
            monster_initializers: vec![M3MonsterInitializer {
                player_id: 0,
                unit_tag: FourCC(*b"warr"),
                monster_tag: FourCC(*b"warr"),
                experience: 5,
                field_8f_plus_one: 1,
                permutation: 2,
                name_index: 3,
                name: "Connacht".to_owned(),
            }],
        }
    }

    #[test]
    fn round_trip_reco_and_save_v3() {
        for tag_type in [
            M3RecordingHeader::TAG_TYPE,
            M3RecordingHeader::SAVE_TAG_TYPE,
        ] {
            let rec = M3Recording {
                header: sample_header(tag_type),
                tick_commands: vec![
                    TickCommands {
                        tick: 12,
                        commands: vec![
                            CommandPacket {
                                tick: 12,
                                player_index: 0,
                                command_type: CommandType::Movement,
                                payload: CommandPayload::Movement(MovementCommand {
                                    flags: 0x18,
                                    formation: 2,
                                    facing: 1024,
                                    unit_ids: vec![1, 2, 3],
                                    waypoints: vec![Waypoint {
                                        x: 4096,
                                        y: 8192,
                                        facing_x: 0,
                                        facing_y: 0,
                                    }],
                                }),
                                raw_payload: Vec::new(),
                            },
                            CommandPacket {
                                tick: 12,
                                player_index: 0,
                                command_type: CommandType::Target,
                                payload: CommandPayload::Target(TargetCommand {
                                    flags: 0,
                                    unit_ids: vec![1],
                                    target_ids: vec![10],
                                }),
                                raw_payload: Vec::new(),
                            },
                        ],
                    },
                    TickCommands {
                        tick: 512,
                        commands: vec![
                            CommandPacket {
                                tick: 512,
                                player_index: 0,
                                command_type: CommandType::AttackLocation,
                                payload: CommandPayload::AttackLocation(AttackLocationCommand {
                                    flags: 1,
                                    target_x: 1000,
                                    target_y: 2000,
                                    target_z: 300,
                                    unit_ids: vec![2],
                                }),
                                raw_payload: Vec::new(),
                            },
                            CommandPacket {
                                tick: 512,
                                player_index: 0,
                                command_type: CommandType::General,
                                payload: CommandPayload::General(GeneralCommand {
                                    action: 0,
                                    unit_ids: vec![3],
                                }),
                                raw_payload: Vec::new(),
                            },
                            CommandPacket {
                                tick: 512,
                                player_index: 0,
                                command_type: CommandType::Sync,
                                payload: sync_command(0xdead_beef, 512),
                                raw_payload: Vec::new(),
                            },
                        ],
                    },
                ],
            };

            let mut buf = Vec::new();
            rec.write_to(&mut buf).expect("write M3Recording");
            assert!(M3RecordingHeader::is_m3_film(&buf));

            let parsed = M3Recording::from_bytes(&buf).expect("parse M3Recording");
            assert_eq!(parsed.header.name, rec.header.name);
            assert_eq!(parsed.header.tag_type, tag_type);
            assert_eq!(parsed.header.tag_id, rec.header.tag_id);
            assert_eq!(parsed.header.version, 3);
            assert_eq!(parsed.header.sub_version, rec.header.sub_version);
            assert_eq!(parsed.header.end_tick, rec.header.end_tick);
            assert_eq!(parsed.header.mode, rec.header.mode);
            assert_eq!(parsed.header.game_type, rec.header.game_type);
            assert_eq!(
                parsed.header.game_options_flags,
                rec.header.game_options_flags
            );
            assert_eq!(parsed.header.mesh_tag_id, rec.header.mesh_tag_id);
            assert_eq!(parsed.header.difficulty, rec.header.difficulty);
            assert_eq!(parsed.header.initial_seed, rec.header.initial_seed);
            assert_eq!(parsed.header.local_player, rec.header.local_player);
            assert_eq!(parsed.header.timestamp, rec.header.timestamp);
            assert_eq!(parsed.header.active_plugins, rec.header.active_plugins);
            assert_eq!(parsed.header.players, rec.header.players);
            assert_eq!(parsed.header.thumbnail, rec.header.thumbnail);
            assert_eq!(
                parsed.header.monster_initializers,
                rec.header.monster_initializers
            );
            assert_eq!(parsed.tick_commands.len(), rec.tick_commands.len());
            assert_eq!(parsed.total_command_count(), rec.total_command_count());
            for (a, b) in parsed.iter_commands().zip(rec.iter_commands()) {
                assert_eq!(a.tick, b.tick);
                assert_eq!(a.player_index, b.player_index);
                assert_eq!(a.command_type, b.command_type);
                assert_eq!(a.payload, b.payload);
            }
        }
    }

    #[test]
    fn write_without_thumbnail_populates_black_320x240() {
        let mut header = sample_header(M3RecordingHeader::SAVE_TAG_TYPE);
        header.thumbnail = None;
        let rec = M3Recording {
            header,
            tick_commands: Vec::new(),
        };
        let bytes = rec.to_bytes().expect("to_bytes");
        assert!(M3RecordingHeader::is_m3_film(&bytes));
        let parsed = M3Recording::from_bytes(&bytes).expect("from_bytes");
        assert_eq!(parsed.header.thumbnail, Some(M3Thumbnail::black()));
        assert_eq!(parsed.total_command_count(), 0);
    }

    #[test]
    fn round_trip_real_m3_film_if_present() {
        let Some(home) = std::env::var_os("HOME") else {
            return;
        };
        let path = std::path::PathBuf::from(home).join("myth/m3-films/01yu_yursgrad");
        let Ok(bytes) = std::fs::read(&path) else {
            return;
        };
        let orig = M3Recording::from_bytes(&bytes).expect("parse original 01yu_yursgrad");
        let written = orig.to_bytes().expect("write 01yu_yursgrad");
        assert!(M3RecordingHeader::is_m3_film(&written));
        let reparsed = M3Recording::from_bytes(&written).expect("reparse 01yu_yursgrad");
        assert_eq!(reparsed.header.name, orig.header.name);
        assert_eq!(reparsed.header.tag_type, orig.header.tag_type);
        assert_eq!(reparsed.header.tag_id, orig.header.tag_id);
        assert_eq!(reparsed.header.end_tick, orig.header.end_tick);
        assert_eq!(reparsed.header.mesh_tag_id, orig.header.mesh_tag_id);
        assert_eq!(reparsed.header.difficulty, orig.header.difficulty);
        assert_eq!(reparsed.header.initial_seed, orig.header.initial_seed);
        assert_eq!(reparsed.header.timestamp, orig.header.timestamp);
        assert_eq!(reparsed.header.players, orig.header.players);
        assert_eq!(reparsed.header.thumbnail, orig.header.thumbnail);
        assert_eq!(
            reparsed.header.monster_initializers,
            orig.header.monster_initializers
        );
        assert_eq!(reparsed.total_command_count(), orig.total_command_count());
        assert_eq!(reparsed.tick_commands, orig.tick_commands);
    }

    #[test]
    fn decode_m3_wire_ids_shifted_at_object_activation() {
        let pick_up_raw = [0, 0, 0, 0, 0x00, 0x05, 0x01, 0x2c, 0, 1, 0x00, 0x0a];
        let pick_up_pkt = CommandPacket::parse(10, 0, M3_WIRE_PICK_UP, &pick_up_raw);
        assert_eq!(
            decode_m3_command(&pick_up_pkt),
            Some(M3Command::PickUp(&PickUpCommand {
                flags: 0,
                object_index: 5,
                object_identifier: 300,
                unit_ids: vec![10],
            }))
        );

        let obac_raw = [
            0, 1, 0, 0, 0x00, 0x07, 0x01, 0x90, 0, 2, 0x00, 0x0a, 0x00, 0x0b,
        ];
        let obac_pkt = CommandPacket::parse(11, 0, M3_WIRE_OBJECT_ACTIVATION, &obac_raw);
        assert_eq!(obac_pkt.command_type, CommandType::Rename);
        assert_eq!(
            decode_m3_command(&obac_pkt),
            Some(M3Command::ObjectActivation(M3ObjectActivationCommand {
                flags: 1,
                object_index: 7,
                object_identifier: 400,
                unit_ids: vec![10, 11],
            }))
        );

        let mut rename_raw = vec![0, 10, 0, 4];
        rename_raw.extend_from_slice(b"Hero");
        let rename_pkt = CommandPacket::parse(12, 0, M3_WIRE_RENAME, &rename_raw);
        assert_eq!(rename_pkt.command_type, CommandType::Rotation);
        assert_eq!(
            decode_m3_command(&rename_pkt),
            Some(M3Command::Rename(RenameCommand {
                unit_id: 10,
                name: "Hero".to_owned(),
            }))
        );

        let mut rot_raw = Vec::new();
        rot_raw.extend_from_slice(&0x0004u16.to_be_bytes());
        rot_raw.extend_from_slice(&(-0x4000i16).to_be_bytes());
        rot_raw.extend_from_slice(&4096i32.to_be_bytes());
        rot_raw.extend_from_slice(&8192i32.to_be_bytes());
        rot_raw.extend_from_slice(&2i16.to_be_bytes());
        rot_raw.extend_from_slice(&10u16.to_be_bytes());
        rot_raw.extend_from_slice(&11u16.to_be_bytes());
        let rot_pkt = CommandPacket::parse(13, 0, M3_WIRE_ROTATION, &rot_raw);
        assert_eq!(rot_pkt.command_type, CommandType::DropPlayer);
        assert_eq!(
            decode_m3_command(&rot_pkt),
            Some(M3Command::Rotation(M3RotationCommand {
                flags: 0x0004,
                delta_angle: -0x4000,
                pivot_x: 4096,
                pivot_y: 8192,
                unit_ids: vec![10, 11],
            }))
        );
    }

    #[test]
    fn rejects_overlapping_and_oversized_thumbnails() {
        let mut header = sample_header(M3RecordingHeader::TAG_TYPE);
        header.thumbnail = Some(M3Thumbnail {
            width: 2048,
            height: 2048,
            argb: Vec::new(),
            observer: None,
        });
        let rec = M3Recording {
            header,
            tick_commands: Vec::new(),
        };
        let bytes = rec.to_bytes().expect("falls back to black thumbnail");
        let parsed = M3Recording::from_bytes(&bytes).expect("parse fallback");
        let thumb = parsed.header.thumbnail.expect("fallback thumbnail");
        assert_eq!(thumb.width, M3Thumbnail::EXPECTED_WIDTH);
        assert_eq!(thumb.height, M3Thumbnail::EXPECTED_HEIGHT);

        let mut overlap = bytes.clone();
        let data_off = M3RecordingHeader::TAG_HEADER_SIZE;
        let thumb_off = be_u32(&overlap, data_off + 0x0c) as usize;
        // Claim thumb_size = 4 + 4 = 8 bytes, but dims = 2x1 -> 8 pixel bytes (> size - 4).
        put_u32(&mut overlap, data_off + 0x10, 8);
        put_u16(&mut overlap, data_off + thumb_off, 2);
        put_u16(&mut overlap, data_off + thumb_off + 2, 1);
        assert!(M3Recording::from_bytes(&overlap).is_err());

        let mut huge = vec![0u8; data_off + thumb_off + 4 + M3Thumbnail::MAX_BYTES + 4096];
        huge[..bytes.len()].copy_from_slice(&bytes);
        let huge_size = (4 + 2048 * 1024 * 4) as u32;
        put_u32(&mut huge, data_off + 0x10, huge_size);
        put_u16(&mut huge, data_off + thumb_off, 2048);
        put_u16(&mut huge, data_off + thumb_off + 2, 1024);
        assert!(M3Recording::from_bytes(&huge).is_err());
    }

    #[test]
    fn save_observer_round_trips_at_engine_header_offsets() {
        let saved_obs = M3SavedObserver {
            x: 0x0001_6d4f,
            y: 0x0000_8ccc,
            facing: 0xbd6fu16 as i16,
            zoom: -45_000,
        };
        let mut header = sample_header(M3RecordingHeader::SAVE_TAG_TYPE);
        header.thumbnail = Some(M3Thumbnail::black().with_observer(saved_obs));
        let rec = M3Recording {
            header,
            tick_commands: Vec::new(),
        };
        let bytes = rec.to_bytes().expect("serialize M3 save");

        let block_start = M3RecordingHeader::TAG_HEADER_SIZE + M3RecordingHeader::FIXED_HEADER_SIZE;
        assert_eq!(be_u16(&bytes, block_start), M3Thumbnail::EXPECTED_WIDTH);
        assert_eq!(
            be_u16(&bytes, block_start + 0x02),
            M3Thumbnail::EXPECTED_HEIGHT
        );
        assert_eq!(be_i32(&bytes, block_start + 0x04), saved_obs.x);
        assert_eq!(be_i32(&bytes, block_start + 0x08), saved_obs.y);
        assert_eq!(be_i16(&bytes, block_start + 0x0c), saved_obs.facing);
        assert_eq!(
            be_i16(&bytes, block_start + 0x10),
            crate::saved_game::SNAPSHOT_FORMAT_32_BIT
        );
        assert_eq!(be_i32(&bytes, block_start + 0x14), saved_obs.zoom);

        let parsed = M3Recording::from_bytes(&bytes).expect("parse M3 save");
        assert_eq!(parsed.header.saved_observer(), Some(saved_obs));

        let mut reco_header = sample_header(M3RecordingHeader::TAG_TYPE);
        reco_header.thumbnail = Some(M3Thumbnail::black().with_observer(saved_obs));
        let reco_bytes = M3Recording {
            header: reco_header,
            tick_commands: Vec::new(),
        }
        .to_bytes()
        .expect("serialize M3 reco");
        let parsed_reco = M3Recording::from_bytes(&reco_bytes).expect("parse M3 reco");
        assert_eq!(parsed_reco.header.saved_observer(), None);

        let zero_obs = M3SavedObserver {
            x: 0,
            y: 0,
            facing: 0,
            zoom: 0,
        };
        let mut zero_header = sample_header(M3RecordingHeader::SAVE_TAG_TYPE);
        zero_header.thumbnail = Some(M3Thumbnail::black().with_observer(zero_obs));
        let zero_bytes = M3Recording {
            header: zero_header,
            tick_commands: Vec::new(),
        }
        .to_bytes()
        .expect("serialize M3 save with zero observer");
        let parsed_zero = M3Recording::from_bytes(&zero_bytes).expect("parse zero observer save");
        assert_eq!(parsed_zero.header.saved_observer(), Some(zero_obs));
    }
}
