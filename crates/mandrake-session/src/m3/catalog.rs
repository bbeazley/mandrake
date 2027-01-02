use std::path::Path;

use mandrake_common::{FourCC, game_options};
use mandrake_net::game_description::{GameDescription, MAX_PLAYERS, Plugin};
use mandrake_net::m3::M3_HOST_OBSERVER;
use mandrake_tag::TagArchive;
use mandrake_tag::dialog::parse_stli_lines_raw;
use mandrake_tag::header::SBMonoHeader;
use mandrake_tag::m3::M3MeshHeader;

use crate::action::LevelStart;
use crate::catalog::{Campaign, Level, ListEntry, MaxTeams};
use crate::films::FilmGame;
use crate::net::{NetMap, NetMapset};
use crate::rules;
use crate::screen::Briefing;
use crate::text::Text;

use super::{
    LEVEL_HIDDEN, LEVEL_LISTED, LEVEL_NET_TYPES, LEVEL_SOLO, LEVEL_TRADING, LEVEL_VETERANS,
    M3_BASE_MAPSET_NAME, M3_CUTSCENE_LEVEL, M3_FIRST_LEVEL, M3_GAME_TYPE_COUNT, M3_SOLO_GAME_TYPE,
    M3_TRAINING_LEVEL, M3Prefs, NO_PLUGIN,
};

const DEFAULT_GAME_TYPE_NAMES: [&[u8]; M3_GAME_TYPE_COUNT] = [
    b"Body Count",
    b"Steal the Bacon",
    b"Last Man on the Hill",
    b"Scavenger Hunt",
    b"Flag Rally",
    b"Capture the Flag",
    b"Balls on Parade",
    b"Territories",
    b"Captures",
    b"King of the Hill",
    b"Stampede!",
    b"Assassin",
    b"Hunting",
    b"None",
];

const DEFAULT_DIFFICULTY_NAMES: [&[u8]; 5] =
    [b"Timid", b"Simple", b"Normal", b"Heroic", b"Legendary"];

const TICKS_PER_SECOND: i32 = 30;
const TICKS_PER_MINUTE: i32 = 60 * TICKS_PER_SECOND;

const INGO_UNTIMED: usize = 6;
const INGO_UNIT_TRADING: usize = 20;
const INGO_VETERANS: usize = 21;
const INGO_TEAMS: usize = 22;
const INGO_NO_ALLIANCES: usize = 23;
const INGO_HOST_OBSERVER: usize = 24;
const INGO_NO_OVERHEAD_MAP: usize = 25;
const INGO_DEATHMATCH: usize = 26;
const INGO_TIME_LIMIT: usize = 28;
const INGO_PLANNING_MINUTES: usize = 29;
const INGO_PLANNING_SECONDS: usize = 30;
const INGO_DIFFICULTY: usize = 31;
const INGO_STARTING_LOCATIONS: usize = 32;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct M3LevelHeader {
    pub flags: u32,
    pub starting_locations: i32,
    pub string_list_tag: Option<FourCC>,
    pub pregame_art: Option<FourCC>,
    pub overhead_map: Option<FourCC>,
    pub next_mesh: Option<FourCC>,
    pub narration_audio: Option<FourCC>,
    pub journal_text: Option<FourCC>,
    pub hints_stli: Option<FourCC>,
    pub level_picture_256: Option<FourCC>,
    pub briefing_map_x: i32,
    pub briefing_map_y: i32,
    pub briefing_zoom_duration_fp: i32,
    pub campaign_flags: u32,
    pub victory_jpeg: Option<FourCC>,
    pub defeat_jpeg: Option<FourCC>,
    pub victory_text: Option<FourCC>,
    pub defeat_text: Option<FourCC>,
    pub victory_audio: Option<FourCC>,
    pub defeat_audio: Option<FourCC>,
    pub victory_scroll_step_ticks: u16,
    pub defeat_scroll_step_ticks: u16,
    pub pre_briefing_cutscenes: [Option<FourCC>; 2],
    pub post_briefing_cutscene: Option<FourCC>,
}

impl M3LevelHeader {
    pub fn from_mesh(data: &[u8]) -> Option<Self> {
        let h = M3MeshHeader::from_bytes(data).ok()?;
        let victory_scroll_step_ticks = data
            .get(0x240..0x242)
            .map_or(0, |b| u16::from_be_bytes([b[0], b[1]]));
        let defeat_scroll_step_ticks = data
            .get(0x242..0x244)
            .map_or(0, |b| u16::from_be_bytes([b[0], b[1]]));
        Some(Self {
            flags: h.flags,
            starting_locations: h.starting_locations,
            string_list_tag: h.string_list_tag,
            pregame_art: h.overhead_map_tag,
            overhead_map: h.map_art_tag,
            next_mesh: h.next_mesh,
            narration_audio: h.narration_audio,
            journal_text: h.journal_text_tag,
            hints_stli: h.hints_stli,
            level_picture_256: h.level_picture_256,
            briefing_map_x: h.briefing_map_x,
            briefing_map_y: h.briefing_map_y,
            briefing_zoom_duration_fp: h.briefing_zoom_duration_fp,
            campaign_flags: h.campaign_flags,
            victory_jpeg: h.victory_jpeg,
            defeat_jpeg: h.defeat_jpeg,
            victory_text: h.victory_text,
            defeat_text: h.defeat_text,
            victory_audio: h.victory_audio,
            defeat_audio: h.defeat_audio,
            victory_scroll_step_ticks,
            defeat_scroll_step_ticks,
            pre_briefing_cutscenes: h.pre_briefing_cutscenes,
            post_briefing_cutscene: h.post_briefing_cutscene,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct M3CutsceneSlide {
    pub jpeg: FourCC,
    pub hold_ticks: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct M3Cutscene {
    pub tag: FourCC,
    pub audio: Option<FourCC>,
    pub text: Option<Text>,
    pub scroll_step_ticks: i32,
    pub slides: Vec<M3CutsceneSlide>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum M3AfterCutscene {
    PreBriefing {
        level: FourCC,
        difficulty: i16,
        start: LevelStart,
        remaining: Vec<M3Cutscene>,
        post: Option<M3Cutscene>,
    },
    PostBriefing {
        level: FourCC,
        difficulty: i16,
        start: LevelStart,
    },
    CampaignEnd,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct M3Level {
    pub id: FourCC,
    pub name: Vec<u8>,
    pub subtitle: Vec<u8>,
    pub preview: Option<FourCC>,
    pub selectable: bool,
    pub listed: bool,
    pub order: i16,
}

pub fn m3_tag(archive: &TagArchive, group: &[u8; 4], id: FourCC) -> Option<Vec<u8>> {
    let entry = archive.find_tag_by_id(FourCC(*group), id)?;
    archive.get_tag_data(entry).ok()
}

pub fn m3_string_lines(archive: &TagArchive, id: FourCC) -> Vec<Vec<u8>> {
    let Some(data) = m3_tag(archive, b"stli", id) else {
        return Vec::new();
    };
    parse_stli_lines_raw(&data)
}

pub fn m3_string(archive: &TagArchive, id: FourCC, index: usize) -> Option<Vec<u8>> {
    m3_string_lines(archive, id).into_iter().nth(index)
}

pub fn m3_text(archive: &TagArchive, id: FourCC) -> Option<Vec<u8>> {
    let mut data = m3_tag(archive, b"text", id)?;
    while data.last() == Some(&0) {
        data.pop();
    }
    Some(data)
}

pub fn level_header(archive: &TagArchive, id: FourCC) -> Option<M3LevelHeader> {
    let entry = archive.find_tag_by_id(FourCC(*b"mesh"), id)?;
    let data = archive
        .read_tag_prefix(entry, M3MeshHeader::HEADER_SIZE)
        .ok()?;
    M3LevelHeader::from_mesh(&data)
}

pub fn level_name(archive: &TagArchive, id: FourCC, header: &M3LevelHeader) -> Vec<u8> {
    header
        .string_list_tag
        .and_then(|stli| m3_string(archive, stli, 0))
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| {
            archive
                .find_tag_by_id(FourCC(*b"mesh"), id)
                .map_or_else(|| id.to_string(), |e| e.name.clone())
                .into_bytes()
        })
}

pub fn level_subtitle(archive: &TagArchive, header: &M3LevelHeader) -> Vec<u8> {
    header
        .string_list_tag
        .and_then(|stli| m3_string(archive, stli, 1))
        .unwrap_or_default()
}

pub fn level_hints(archive: &TagArchive, id: FourCC) -> Vec<Text> {
    let Some(header) = level_header(archive, id) else {
        return Vec::new();
    };
    let Some(stli) = header.hints_stli else {
        return Vec::new();
    };
    m3_string_lines(archive, stli)
        .into_iter()
        .filter(|l| !l.is_empty())
        .map(Text)
        .collect()
}

pub fn level_briefing(archive: &TagArchive, level: FourCC) -> Option<Briefing> {
    let header = level_header(archive, level)?;
    let art = header.pregame_art?;
    let text_tag = header.journal_text?;
    archive.find_tag_by_id(FourCC(*b".256"), art)?;
    let text = m3_text(archive, text_tag)?;
    let title = level_name(archive, level, &header);
    Some(Briefing {
        art: Some(art),
        art_plugins: Vec::new(),
        title: Text(title),
        text: Text(text),
        captions: Vec::new(),
        narration: Some(level),
    })
}

fn trim_stli_line(raw: &[u8]) -> &[u8] {
    let mut s = raw;
    while let Some(&b) = s.first() {
        if b == 0 || b.is_ascii_whitespace() {
            s = &s[1..];
        } else {
            break;
        }
    }
    while let Some(&b) = s.last() {
        if b == 0 || b.is_ascii_whitespace() {
            s = &s[..s.len() - 1];
        } else {
            break;
        }
    }
    s
}

fn parse_fourcc_bytes(raw: &[u8]) -> Option<FourCC> {
    let s = trim_stli_line(raw);
    if s.len() == 4 {
        Some(FourCC([s[0], s[1], s[2], s[3]]))
    } else {
        None
    }
}

pub fn parse_m3_cutscene(archive: &TagArchive, tag: FourCC) -> Option<M3Cutscene> {
    let lines = m3_string_lines(archive, tag);
    if lines.len() < 4 {
        return None;
    }
    let audio = parse_fourcc_bytes(&lines[0]);
    let text = parse_fourcc_bytes(&lines[1])
        .and_then(|text_id| m3_text(archive, text_id))
        .filter(|t| !t.is_empty())
        .map(Text);
    let scroll_step_ticks = std::str::from_utf8(trim_stli_line(&lines[2]))
        .ok()
        .and_then(|s| s.parse::<i32>().ok())
        .filter(|&v| v > 0)
        .unwrap_or(5);

    let mut slides = Vec::new();
    for line in &lines[3..] {
        let trimmed = trim_stli_line(line);
        if trimmed.len() < 6 {
            continue;
        }
        let jpeg = FourCC([trimmed[0], trimmed[1], trimmed[2], trimmed[3]]);
        let ticks_str = std::str::from_utf8(trim_stli_line(&trimmed[5..])).ok();
        let Some(hold_ticks) = ticks_str.and_then(|s| s.parse::<u32>().ok()) else {
            continue;
        };
        if hold_ticks == 0 {
            continue;
        }
        slides.push(M3CutsceneSlide { jpeg, hold_ticks });
    }
    if slides.is_empty() {
        return None;
    }
    Some(M3Cutscene {
        tag,
        audio,
        text,
        scroll_step_ticks,
        slides,
    })
}

pub fn postgame_text(archive: &TagArchive, level: FourCC, won: bool) -> Option<Vec<u8>> {
    let header = level_header(archive, level)?;
    let tag = if won {
        header.victory_text
    } else {
        header.defeat_text
    }?;
    m3_text(archive, tag)
}

pub fn campaign_chain(archive: &TagArchive) -> Vec<FourCC> {
    let mut chain = Vec::new();
    let mut cur = Some(M3_TRAINING_LEVEL);
    while let Some(id) = cur {
        if chain.contains(&id) {
            break;
        }
        let Some(header) = level_header(archive, id) else {
            break;
        };
        chain.push(id);
        cur = header.next_mesh;
    }
    chain
}

fn level_sort_key(id: FourCC, tag_name: &str) -> (u8, String, [u8; 4]) {
    let prefix = if id.0[0].is_ascii_digit() && id.0[1].is_ascii_digit() {
        (id.0[0] - b'0') * 10 + (id.0[1] - b'0')
    } else {
        u8::MAX
    };
    (prefix, tag_name.to_ascii_lowercase(), id.0)
}

pub fn solo_levels(
    archive: &TagArchive,
    prefs: &M3Prefs,
    all_levels: bool,
    include_secret: bool,
) -> Vec<M3Level> {
    let mesh_group = FourCC(*b"mesh");
    let mut meshes: Vec<_> = archive
        .list_tags()
        .iter()
        .filter(|e| e.tag_type == mesh_group)
        .collect();
    meshes.sort_by_key(|a| level_sort_key(a.tag_id, &a.name));

    let mut seen = Vec::new();
    let mut out = Vec::new();
    for entry in meshes {
        if seen.contains(&entry.tag_id) {
            continue;
        }
        seen.push(entry.tag_id);
        if entry.tag_id == M3_CUTSCENE_LEVEL {
            continue;
        }
        let Some(header) = archive
            .read_tag_prefix(entry, M3MeshHeader::HEADER_SIZE)
            .ok()
            .and_then(|d| M3LevelHeader::from_mesh(&d))
        else {
            continue;
        };
        // Secret campaign meshes omit the solo flag so the original Shift/Space unlock leaves them hidden.
        let secret_campaign = all_levels
            && include_secret
            && header.campaign_flags != 0
            && header.flags & LEVEL_NET_TYPES == 0;
        if header.flags & LEVEL_SOLO == 0 && !secret_campaign {
            continue;
        }
        let hidden = header.flags & LEVEL_HIDDEN != 0;
        let listed = header.flags & LEVEL_LISTED != 0;
        let visited = prefs.visited(entry.tag_id);
        let always_open = entry.tag_id == M3_FIRST_LEVEL || entry.tag_id == M3_TRAINING_LEVEL;
        if !all_levels && (hidden || (!listed && !always_open && !visited)) {
            continue;
        }
        let selectable = all_levels || always_open || visited;
        let order = out.len() as i16;
        out.push(M3Level {
            id: entry.tag_id,
            name: level_name(archive, entry.tag_id, &header),
            subtitle: level_subtitle(archive, &header),
            preview: header.level_picture_256,
            selectable,
            listed: listed || always_open,
            order,
        });
    }
    out
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct M3MpLevel {
    pub id: FourCC,
    pub name: Vec<u8>,
    pub subtitle: Vec<u8>,
    pub flags: u32,
    pub game_types_mask: u16,
    pub starting_locations: i32,
    pub max_players: i16,
    pub preview: Option<FourCC>,
    pub order: i16,
}

impl M3MpLevel {
    pub fn supports_game_type(&self, game_type: i16) -> bool {
        if !(0..M3_GAME_TYPE_COUNT as i16).contains(&game_type) {
            return false;
        }
        if game_type == M3_SOLO_GAME_TYPE {
            return self.flags & LEVEL_SOLO != 0;
        }
        (u32::from(self.game_types_mask) & (1u32 << (game_type as u32))) != 0
    }
}

pub fn m3_mp_levels(archive: &TagArchive) -> Vec<M3MpLevel> {
    let mesh_group = FourCC(*b"mesh");
    let mut meshes: Vec<_> = archive
        .list_tags()
        .iter()
        .filter(|e| e.tag_type == mesh_group)
        .collect();
    meshes.sort_by_key(|a| level_sort_key(a.tag_id, &a.name));

    let mut seen = Vec::new();
    let mut out = Vec::new();
    for entry in meshes {
        if seen.contains(&entry.tag_id) {
            continue;
        }
        seen.push(entry.tag_id);
        if entry.tag_id == M3_CUTSCENE_LEVEL {
            continue;
        }
        let Some(header) = archive
            .read_tag_prefix(entry, M3MeshHeader::HEADER_SIZE)
            .ok()
            .and_then(|d| M3LevelHeader::from_mesh(&d))
        else {
            continue;
        };
        if header.flags & LEVEL_NET_TYPES == 0 || header.flags & LEVEL_HIDDEN != 0 {
            continue;
        }
        let order = out.len() as i16;
        out.push(M3MpLevel {
            id: entry.tag_id,
            name: level_name(archive, entry.tag_id, &header),
            subtitle: level_subtitle(archive, &header),
            flags: header.flags,
            game_types_mask: (header.flags & LEVEL_NET_TYPES) as u16,
            starting_locations: header.starting_locations,
            max_players: MAX_PLAYERS as i16,
            preview: header.level_picture_256.or(header.pregame_art),
            order,
        });
    }
    out
}

pub fn m3_foundation_checksum(archive_checksums: impl IntoIterator<Item = u32>) -> u32 {
    archive_checksums.into_iter().fold(0u32, |acc, c| acc ^ c)
}

pub fn m3_dir_foundation_checksum(game_dir: &Path) -> u32 {
    let vfs = mandrake_common::game_vfs();
    let paths = mandrake_tag::m3::m3_tag_files(game_dir);
    let checksums = paths.iter().filter_map(|path| {
        let mut reader = vfs.open_reader(&path.to_string_lossy()).ok()?;
        let header = SBMonoHeader::read(&mut reader).ok()?;
        Some(u32::from_be_bytes(header.checksum))
    });
    m3_foundation_checksum(checksums)
}

pub fn m3_installed_net_plugins(game_dir: &Path) -> Vec<Plugin> {
    mandrake_tag::m3::m3_installed_plugins(game_dir)
        .into_iter()
        .map(|p| Plugin {
            checksum: u32::from_be_bytes(p.header.checksum),
            name: p.file_name.into_bytes(),
            url: Vec::new(),
        })
        .collect()
}

pub fn m3_net_mapset_with_teams(
    archive: &TagArchive,
    name: &[u8],
    checksum: i32,
    plugins: Vec<String>,
) -> (Campaign, Vec<MaxTeams>) {
    let levels = m3_mp_levels(archive);
    let mut entries = Vec::with_capacity(levels.len());
    let mut max_teams = Vec::with_capacity(levels.len());
    for level in levels {
        entries.push(ListEntry {
            mesh: level.id,
            name: Text(level.name),
            flags: (level.flags & (LEVEL_NET_TYPES | LEVEL_TRADING | LEVEL_VETERANS))
                | rules::ENTRY_LISTED,
            order: level.order,
            extra_flags: 0,
            plugin_checksum: checksum,
        });
        if let Ok(most) = i16::try_from(level.starting_locations) {
            max_teams.push(((checksum, level.id), most));
        }
    }
    (
        Campaign {
            name: Text(name.to_vec()),
            checksum,
            plugins,
            entries,
        },
        max_teams,
    )
}

pub fn m3_net_mapset(archive: &TagArchive, name: &[u8]) -> Campaign {
    m3_net_mapset_with_teams(archive, name, NO_PLUGIN, Vec::new()).0
}

pub fn m3_plugin_net_mapsets(game_dir: &Path) -> (Vec<Campaign>, Vec<MaxTeams>) {
    let vfs = mandrake_common::game_vfs();
    let mut campaigns = Vec::new();
    let mut max_teams = Vec::new();
    for plugin in mandrake_tag::m3::m3_installed_plugins(game_dir) {
        let Ok(archive) = TagArchive::open(vfs, &plugin.path.to_string_lossy()) else {
            continue;
        };
        let display = {
            let hdr_name = plugin.header.name_as_str();
            if hdr_name.is_empty() {
                plugin.stem.clone()
            } else {
                hdr_name.into_owned()
            }
        };
        let checksum = i32::from_be_bytes(plugin.header.checksum);
        let (campaign, teams) = m3_net_mapset_with_teams(
            &archive,
            display.as_bytes(),
            checksum,
            vec![plugin.file_name],
        );
        if !campaign.entries.is_empty() {
            campaigns.push(campaign);
            max_teams.extend(teams);
        }
    }
    (campaigns, max_teams)
}

pub fn coop_mapset(archive: &TagArchive, prefs: &M3Prefs) -> NetMapset {
    let maps = solo_levels(archive, prefs, true, false)
        .into_iter()
        .enumerate()
        .map(|(i, level)| {
            let max_teams = level_header(archive, level.id)
                .and_then(|h| i16::try_from(h.starting_locations).ok())
                .unwrap_or(0);
            NetMap {
                mesh: level.id,
                name: Text(level.name),
                flags: LEVEL_SOLO | rules::ENTRY_LISTED,
                order: i as i16,
                max_teams,
                plugins: Vec::new(),
            }
        })
        .collect();
    NetMapset {
        name: Text(M3_BASE_MAPSET_NAME.to_vec()),
        plugin_names: Vec::new(),
        plugins: Vec::new(),
        maps,
    }
}

pub fn describe_net_game(archive: &TagArchive, game: &mut FilmGame) {
    game.plugins_missing = false;
    game.plugins_present = true;
    game.map_name = None;
    game.map_subtitle = None;
    game.version_of_id = i16::MAX;
    let Some(header) = level_header(archive, game.mesh) else {
        return;
    };
    game.map_name = Some(Text(level_name(archive, game.mesh, &header)));
    let subtitle = level_subtitle(archive, &header);
    game.map_subtitle = (!subtitle.is_empty()).then_some(Text(subtitle));
    game.art = header.level_picture_256.or(header.pregame_art);
    game.art_plugins = Vec::new();
    game.starting_locations = header.starting_locations;
}

pub fn m3_game_type_names(archive: &TagArchive) -> Vec<Text> {
    let lines = m3_string_lines(archive, FourCC(*b"innn"));
    (0..M3_GAME_TYPE_COUNT)
        .map(|i| {
            let bytes = lines
                .get(i)
                .filter(|s| !s.is_empty())
                .cloned()
                .unwrap_or_else(|| DEFAULT_GAME_TYPE_NAMES[i].to_vec());
            Text(bytes)
        })
        .collect()
}

pub fn m3_game_type_name(archive: &TagArchive, game_type: i16) -> Text {
    let idx = usize::try_from(game_type).unwrap_or(M3_GAME_TYPE_COUNT - 1);
    let fallback = DEFAULT_GAME_TYPE_NAMES
        .get(idx)
        .copied()
        .unwrap_or(DEFAULT_GAME_TYPE_NAMES[M3_GAME_TYPE_COUNT - 1]);
    let bytes = m3_string(archive, FourCC(*b"innn"), idx)
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| fallback.to_vec());
    Text(bytes)
}

pub fn m3_option_strings(archive: &TagArchive) -> Vec<Text> {
    m3_string_lines(archive, FourCC(*b"ingo"))
        .into_iter()
        .map(Text)
        .collect()
}

fn replace_format_token(template: &[u8], token: &[u8], value: &[u8]) -> Vec<u8> {
    if let Some(pos) = template.windows(token.len()).position(|w| w == token) {
        let mut out = Vec::with_capacity(template.len() + value.len());
        out.extend_from_slice(&template[..pos]);
        out.extend_from_slice(value);
        out.extend_from_slice(&template[pos + token.len()..]);
        out
    } else {
        template.to_vec()
    }
}

fn ingo_line(ingo: &[Vec<u8>], index: usize, fallback: &[u8]) -> Vec<u8> {
    ingo.get(index)
        .filter(|s| !s.is_empty())
        .cloned()
        .unwrap_or_else(|| fallback.to_vec())
}

pub fn m3_format_game_options(
    archive: &TagArchive,
    description: &GameDescription,
    starting_locations: i32,
) -> Vec<Text> {
    let ingo = m3_string_lines(archive, FourCC(*b"ingo"));
    let p = &description.parameters;
    let opts = p.options;
    let mut lines = Vec::new();

    if opts & game_options::UNIT_TRADING != 0 {
        lines.push(Text(ingo_line(
            &ingo,
            INGO_UNIT_TRADING,
            b"Unit Trading Enabled",
        )));
    }
    if opts & game_options::VETERANS != 0 {
        lines.push(Text(ingo_line(&ingo, INGO_VETERANS, b"Veterans Allowed")));
    }
    if opts & game_options::TEAMS != 0 {
        lines.push(Text(ingo_line(&ingo, INGO_TEAMS, b"Teams Allowed")));
    }
    if opts & game_options::COOPERATIVE == 0 && opts & game_options::ALLIANCES == 0 {
        lines.push(Text(ingo_line(&ingo, INGO_NO_ALLIANCES, b"No Alliances")));
    }
    if opts & M3_HOST_OBSERVER != 0 {
        lines.push(Text(ingo_line(
            &ingo,
            INGO_HOST_OBSERVER,
            b"Server is Neutral Observer",
        )));
    }
    if opts & game_options::SHOW_ENEMY == 0 {
        lines.push(Text(ingo_line(
            &ingo,
            INGO_NO_OVERHEAD_MAP,
            b"No Overhead Map",
        )));
    }
    if opts & game_options::DEATHMATCH != 0 {
        lines.push(Text(ingo_line(&ingo, INGO_DEATHMATCH, b"Deathmatch")));
    }

    if p.time_limit > 0 {
        let minutes = (p.time_limit / TICKS_PER_MINUTE).max(1);
        let tpl = ingo_line(&ingo, INGO_TIME_LIMIT, b"%d Minute Time Limit");
        lines.push(Text(replace_format_token(
            &tpl,
            b"%d",
            minutes.to_string().as_bytes(),
        )));
    } else {
        lines.push(Text(ingo_line(&ingo, INGO_UNTIMED, b"Untimed")));
    }

    if p.planning_time > 0 {
        if p.planning_time >= TICKS_PER_MINUTE && p.planning_time % TICKS_PER_MINUTE == 0 {
            let minutes = p.planning_time / TICKS_PER_MINUTE;
            let tpl = ingo_line(&ingo, INGO_PLANNING_MINUTES, b"%d Minute Planning Time");
            lines.push(Text(replace_format_token(
                &tpl,
                b"%d",
                minutes.to_string().as_bytes(),
            )));
        } else {
            let seconds = (p.planning_time / TICKS_PER_SECOND).max(1);
            let tpl = ingo_line(&ingo, INGO_PLANNING_SECONDS, b"%d Second Planning Time");
            lines.push(Text(replace_format_token(
                &tpl,
                b"%d",
                seconds.to_string().as_bytes(),
            )));
        }
    }

    if let Ok(diff_idx) = usize::try_from(p.difficulty) {
        let diff_names = m3_string_lines(archive, FourCC(*b"indl"));
        let diff_name = diff_names
            .get(diff_idx)
            .filter(|s| !s.is_empty())
            .cloned()
            .or_else(|| DEFAULT_DIFFICULTY_NAMES.get(diff_idx).map(|s| s.to_vec()));
        if let Some(diff_name) = diff_name {
            let tpl = ingo_line(&ingo, INGO_DIFFICULTY, b"%s Difficulty Level");
            lines.push(Text(replace_format_token(&tpl, b"%s", &diff_name)));
        }
    }

    if starting_locations > 0 {
        let tpl = ingo_line(
            &ingo,
            INGO_STARTING_LOCATIONS,
            b"There are %d starting locations on this map.  If more than this number of players join the game, some will randomly be combined to form teams.",
        );
        lines.push(Text(replace_format_token(
            &tpl,
            b"%d",
            starting_locations.to_string().as_bytes(),
        )));
    }

    lines
}

pub fn epilogue_level(archive: &TagArchive, level: FourCC, end_code: i16) -> Option<Level> {
    let h = level_header(archive, level)?;
    let won = end_code == 1;
    // Myth III sets campaign_flags = 3 on every solo level rather than only the finale,
    // so only a level with no next_mesh triggers the campaign epilogue.
    let flags = if h.next_mesh.is_none() && level != M3_TRAINING_LEVEL {
        rules::MESH_CAMPAIGN_END
    } else {
        0
    };
    Some(Level {
        post_art: if won { h.victory_jpeg } else { h.defeat_jpeg },
        next: h.next_mesh,
        alternate: None,
        ambient_win: h.victory_audio,
        ambient_loss: h.defeat_audio,
        flags,
        ..Level::new(level)
    })
}
