use mandrake_common::FourCC;

mod catalog;
mod prefs;
mod recordings;
mod runtime;
#[cfg(test)]
mod tests;

pub const M3_TRAINING_LEVEL: FourCC = FourCC(*b"00tr");
pub const M3_FIRST_LEVEL: FourCC = FourCC(*b"01yu");
pub const M3_SECRET_LEVEL: FourCC = FourCC(*b"01ys");
pub const M3_CUTSCENE_LEVEL: FourCC = FourCC(*b"07cm");
pub const M3_LAST_LEVEL: FourCC = FourCC(*b"25tr");
pub const M3_DEFAULT_MP_MESH: FourCC = FourCC(*b"20ca");
pub const M3_DEFAULT_MP_MAP_NAME: &[u8] = b"For Carnage Apply Within";
pub const M3_BASE_MAPSET_NAME: &[u8] = b"Myth III: The Wolf Age";
pub const M3_GAME_TYPE_COUNT: usize = 14;
pub const M3_SOLO_GAME_TYPE: i16 = 13;
pub const M3_CAMPAIGN_END_ART: FourCC = FourCC(*b"epil");
pub const M3_CAMPAIGN_END_TEXT: FourCC = FourCC(*b"epil");
pub const M3_CAMPAIGN_END_CUTSCENE: FourCC = FourCC(*b"cx15");
pub const M3_PROGRESS_FILE: &str = "m3-progress.txt";
pub const M3_MAX_VISITED: usize = 300;
pub const M3_LAST_RECORDING_FILE: &[u8] = b"Last Recording";

pub const LEVEL_NET_TYPES: u32 = 0xffff;
pub const LEVEL_SOLO: u32 = 0x1_0000;
pub const LEVEL_TRADING: u32 = 0x2_0000;
pub const LEVEL_VETERANS: u32 = 0x4_0000;
pub const LEVEL_LISTED: u32 = 0x10_0000;
pub const LEVEL_HIDDEN: u32 = 0x80_0000;
pub(crate) const NO_PLUGIN: i32 = -1;

pub(crate) use catalog::M3AfterCutscene;
pub use catalog::{
    M3Cutscene, M3CutsceneSlide, M3Level, M3LevelHeader, M3MpLevel, campaign_chain, coop_mapset,
    describe_net_game, epilogue_level, level_briefing, level_header, level_hints, level_name,
    level_subtitle, m3_dir_foundation_checksum, m3_format_game_options, m3_foundation_checksum,
    m3_game_type_name, m3_game_type_names, m3_installed_net_plugins, m3_mp_levels, m3_net_mapset,
    m3_net_mapset_with_teams, m3_option_strings, m3_plugin_net_mapsets, m3_string, m3_string_lines,
    m3_tag, m3_text, parse_m3_cutscene, postgame_text, solo_levels,
};
pub use prefs::M3Prefs;
pub use recordings::{film, films_dir, look_up_film, saves_dir, scan_m3_films, scan_m3_saves};
pub use runtime::M3Game;
