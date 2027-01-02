use crate::game_speed;
use crate::ui_scale;
use clap::Parser;
use mandrake_rec::header::MonsterInitializer;
use mandrake_sim::statistics::PermanentRanking;
use std::path::PathBuf;

use super::parsers::*;
use super::policy::default_archive;

#[derive(Clone, Copy, Debug, PartialEq, Eq, clap::ValueEnum)]
pub(crate) enum Water {
    Enhanced,
    Low,
    Off,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, clap::ValueEnum)]
pub(crate) enum Ao {
    #[value(alias = "false")]
    Off,
    #[default]
    #[value(alias = "on", alias = "true")]
    Low,
    High,
}

impl Ao {
    pub(crate) fn into_quality(self) -> mandrake_render::AoQuality {
        match self {
            Self::Off => mandrake_render::AoQuality::Off,
            Self::Low => mandrake_render::AoQuality::Low,
            Self::High => mandrake_render::AoQuality::High,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, clap::ValueEnum)]
pub(crate) enum Fire {
    Enhanced,
    #[default]
    Off,
}

impl Fire {
    pub(crate) fn is_enhanced(self) -> bool {
        self == Self::Enhanced
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, clap::ValueEnum)]
pub(crate) enum Fog {
    On,
    Off,
    Engine,
}

impl Fog {
    pub(crate) fn name(self) -> &'static str {
        match self {
            Fog::On => "on",
            Fog::Off => "off",
            Fog::Engine => "engine",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, clap::ValueEnum)]
pub(crate) enum ReflectionSoftEdge {
    On,
    Off,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, clap::ValueEnum)]
pub(crate) enum CutsceneHd {
    On,
    Off,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, clap::ValueEnum)]
pub(crate) enum DetailTextures {
    On,
    Off,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, clap::ValueEnum)]
pub(crate) enum HdSprites {
    On,
    Off,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, clap::ValueEnum)]
pub enum AsyncStreaming {
    #[default]
    #[value(alias = "true")]
    On,
    #[value(alias = "false")]
    Off,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, clap::ValueEnum)]
pub(crate) enum PluginAutoFetch {
    #[value(alias = "true")]
    On,
    #[value(alias = "false")]
    Off,
}

pub(crate) const DEFAULT_STREAM_BUDGET_MB: f32 = 4.0;
pub(crate) const MIN_STREAM_BUDGET_MB: f32 = 0.5;
pub(crate) const MAX_STREAM_BUDGET_MB: f32 = 64.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq, clap::ValueEnum)]
pub(crate) enum DetailShadows {
    On,
    Off,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, clap::ValueEnum)]
pub(crate) enum Vsync {
    On,
    Off,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, clap::ValueEnum)]
pub(crate) enum TenBit {
    On,
    Off,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, clap::ValueEnum)]
pub(crate) enum HdrMode {
    #[default]
    Auto,
    On,
    Off,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, clap::ValueEnum)]
pub(crate) enum Lighting {
    #[default]
    On,
    Off,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, clap::ValueEnum)]
pub enum Sound3d {
    #[default]
    #[value(alias = "true")]
    On,
    #[value(alias = "false")]
    Off,
    Hrtf,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, clap::ValueEnum)]
pub enum HrtfMode {
    #[value(alias = "true")]
    On,
    #[default]
    #[value(alias = "false")]
    Off,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, clap::ValueEnum)]
pub enum ReverbMode {
    #[default]
    Auto,
    On,
    Off,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, clap::ValueEnum)]
pub enum M3Ragdolls {
    #[value(alias = "true")]
    On,
    #[default]
    #[value(alias = "false")]
    Off,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct ForceEnd {
    pub(crate) win: bool,
    pub(crate) tick: u32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum EnhancementPackSelection {
    Auto,
    None,
    Explicit(Vec<String>),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, clap::ValueEnum)]
pub(crate) enum BudgetOverlay {
    Paused,
    Hints,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ScriptStep {
    Tutorial,
    Quit,
    Intro,
    Restart,
    Next,
    Skip,
    Menu,
    Pause(u32),
    PauseRestart(u32),
    PauseQuit(u32),
    PauseResume(u32),
    FailNextLoad,
}

#[derive(Parser, Debug, Clone)]
#[command(group(clap::ArgGroup::new("session_game").args(["play", "replay"])))]
#[command(group(clap::ArgGroup::new("tfl_sprite_cache_cli").args([
    "tfl_sprite_cache_status",
    "build_tfl_sprite_cache",
    "rebuild_tfl_sprite_cache",
    "clear_tfl_sprite_cache",
])))]
#[command(
    name = "mandrake",
    author,
    version,
    about = "Myth II: Soulblighter 3D Client"
)]
pub struct Args {
    #[arg(
        short,
        long,
        default_value_os_t = default_archive(),
        help = "Path to tag archive (e.g. 'small install'; default: tags/small install of \
                MYTH2_DATA_DIR, else of the settings file's [game] myth2_data, else of the \
                current folder, else of data/ beside the executable)"
    )]
    pub(crate) archive: PathBuf,

    #[arg(
        long,
        value_name = "GAME",
        value_parser = parse_game,
        help = "The game: soulblighter (Myth II: Soulblighter, the default; myth2 also works), \
                tfl (Myth: The Fallen Lords), or myth3 (Myth III: The Wolf Age). Without it, the \
                settings file's [game] game; without that, a --replay or data folder holding TFL \
                or Myth III data selects it, and anything else soulblighter"
    )]
    pub(crate) game: Option<mandrake_tag::tfl::Game>,

    #[arg(
        long,
        value_name = "DIR",
        help = "TFL's game folder, the one holding tags/*.gor (default: TFL_DATA_DIR, else the \
                settings file's [game] tfl_data, else TFL in a Steam Proton prefix). A --replay name is looked up in its \
                tags/Local/RECO"
    )]
    pub(crate) tfl_data: Option<PathBuf>,

    #[arg(
        long,
        value_name = "NAME",
        value_parser = parse_non_empty_name,
        help = "With --game tfl: activate a TFL external plugin from tags/plugins/ (by filename, \
                stem, header name, or path) at startup for Single Player and default Multiplayer"
    )]
    pub(crate) tfl_plugin: Option<String>,

    #[arg(
        long,
        help = "With --game tfl: emit stock TFL 1.5 wire descriptions (version 0 instead of the \
                TFL5 marker) for interoperability with stock TFL 1.5 peers"
    )]
    pub(crate) tfl_15_wire: bool,

    #[arg(
        long,
        help = "Headless: inspect the TFL sprite interpolation cache and print a JSON status line"
    )]
    pub(crate) tfl_sprite_cache_status: bool,

    #[arg(
        long,
        help = "Headless: generate any missing or stale TFL sprite interpolation cache files, \
                streaming JSON progress lines to stdout"
    )]
    pub(crate) build_tfl_sprite_cache: bool,

    #[arg(
        long,
        help = "Headless: delete existing TFL sprite interpolation cache files (preserving RIFE \
                weights) and rebuild the full cache"
    )]
    pub(crate) rebuild_tfl_sprite_cache: bool,

    #[arg(
        long,
        help = "Headless: delete existing TFL sprite interpolation cache files (preserving RIFE \
                weights) and print the updated JSON status line"
    )]
    pub(crate) clear_tfl_sprite_cache: bool,

    #[arg(
        long,
        value_name = "DIR",
        help = "Myth III's game folder, the one holding tags/small.tag (default: MYTH3_DATA_DIR, \
                else the settings file's [game] myth3_data, else Myth III in a Steam Proton prefix)"
    )]
    pub(crate) m3_data: Option<PathBuf>,

    #[arg(
        long,
        help = "Experimental: enable loading Myth III multiplayer maps inside Myth II \
                (overrides [experimental] m3_maps_in_myth2)"
    )]
    pub(crate) experimental_m3_maps: bool,

    #[arg(
        long,
        value_name = "MAP",
        help = "Experimental: directly launch a Myth III multiplayer map (tag ID or name) inside \
                Myth II (implies --experimental-m3-maps)"
    )]
    pub(crate) m3_map: Option<String>,

    #[arg(
        long,
        value_name = "FILE|NAME",
        help = "Experimental: apply a .m3m2.toml balance overlay (file path or name in \
                <mandrake_dir>/m3_maps/) when launching a Myth III map"
    )]
    pub(crate) m3_balance: Option<String>,

    #[arg(
        long,
        value_name = "SOURCE",
        help = "Headless: import compact Myth III MP base assets from SOURCE into \
                <mandrake_dir>/m3_maps/myth3_mp_base.tag and exit"
    )]
    pub(crate) import_m3_mp_assets: Option<PathBuf>,

    #[arg(
        long,
        help = "Path to landscape textures archive (defaults to 'large install' in tags dir)"
    )]
    pub(crate) textures_archive: Option<PathBuf>,

    #[arg(
        short,
        long,
        help = "Mesh ID or substring (a film's own mesh takes its place, see --replay). In a window, \
                with no map named, the run opens on the main menu; --mesh 00tm is the old bare run"
    )]
    pub(crate) mesh: Option<String>,

    #[arg(
        long,
        value_name = "NAME",
        help = "Load this installed plugin over the tags, as a film's plugin list does, to reach \
                a map of its with --mesh (e.g. --plugin 'Patch 1.8.5 Maps' --mesh 84fd, or a \
                Myth III .tag plugin by filename or stem). May be given more than once. A film \
                names its own plugins, so with --replay only an enhancement pack is taken"
    )]
    pub(crate) plugin: Vec<String>,

    #[arg(
        long,
        help = "Disable loading loose tag overrides from the local/ folder in single-player \
                (Myth II and Myth III). Loose local/ overrides are always disabled in multiplayer \
                and film replays"
    )]
    pub(crate) no_local: bool,

    #[arg(
        long,
        hide = true,
        help = "Deprecated no-op: loose local/ overrides are enabled by default in single-player \
                (use --no-local to disable)"
    )]
    pub(crate) m3_local: bool,

    #[arg(
        long,
        value_name = "FILE",
        help = "Test hook (headless): write every unit each frame draws, per render tick, one \
                line per unit"
    )]
    pub(crate) unit_draw_log: Option<PathBuf>,

    #[arg(
        long,
        value_name = "RATIO",
        default_value_t = 0.0,
        help = "Test hook (headless): draw the frame this part of a tick (0..=1) after the last \
                tick. 0 is the first frame after a tick, the original engine's one frame per tick"
    )]
    pub(crate) frame_fraction: f32,

    #[arg(long, help = "Render offscreen and save frame to PNG image")]
    pub(crate) screenshot: Option<PathBuf>,

    #[arg(
        long,
        value_name = "START:END",
        value_parser = crate::video_capture::parse_capture_range,
        requires = "capture_video",
        help = "Headless video capture: inclusive simulation tick range START:END to record"
    )]
    pub(crate) capture_range: Option<crate::video_capture::CaptureRange>,

    #[arg(
        long,
        value_name = "FPS",
        default_value_t = 60,
        value_parser = crate::video_capture::parse_capture_fps,
        help = "Headless video capture frame rate (positive multiple of 30, e.g. 30, 60, 120)"
    )]
    pub(crate) capture_fps: u32,

    #[arg(
        long,
        value_name = "OUT.mp4",
        requires = "capture_range",
        help = "Headless video capture: encode raw RGBA8 frames via ffmpeg to OUT.mp4"
    )]
    pub(crate) capture_video: Option<PathBuf>,

    #[arg(
        long,
        value_name = "OUT.wav",
        requires = "capture_video",
        help = "Headless video capture: render deterministic 48 kHz stereo PCM WAV audio to OUT.wav"
    )]
    pub(crate) capture_audio: Option<PathBuf>,

    #[arg(
        long,
        value_name = "OUT.wav",
        help = "Headless: decode the selected game's menu music track to a 48 kHz stereo PCM WAV and exit"
    )]
    pub(crate) export_menu_music: Option<PathBuf>,

    #[arg(
        long,
        value_name = "N",
        default_value_t = 0,
        help = "With --export-menu-music: zero-based index into the game's menu music track list"
    )]
    pub(crate) music_index: usize,

    #[arg(
        long,
        value_name = "FILE",
        help = "Write the sim's draws (`tick site seed`) to FILE and the end of the game to \
                FILE with the extension .end, to compare two runs. A window \
                then holds at the map's end, with no fade, report or exit"
    )]
    pub(crate) film_report: Option<PathBuf>,

    #[arg(
        long,
        value_name = "SPEED",
        default_value = "1",
        value_parser = game_speed::parse_speed,
        help = "Starting game speed as a multiple of normal: 0 (stopped), 1/16, 1/8, 1/4, 1/2, 1, \
                2, 4, 8, 16, 32 or 64, as F1 and F2 reach in a film. It isn't limited \
                as the keys are. A window runs that many ticks per 30 Hz poll; a headless run \
                still draws one frame a tick, and only its camera interpolation's clock follows"
    )]
    pub(crate) game_speed: i16,

    #[arg(long, help = "Run in headless mode without opening a desktop window")]
    pub(crate) headless: bool,

    #[arg(
        long,
        value_name = "MESH",
        conflicts_with = "replay",
        help = "Play a solo mission on this mesh, as the shell's New Game starts it, e.g. cr01 \
                for Salvation. --seed is the game seed, by default the clock's. With --game \
                tfl always as --session does: New Game's route to the level (its mesh, \
                e.g. 03di, or a piece of its name), then Briefing, Loading, Playing, Postgame"
    )]
    pub(crate) play: Option<String>,

    #[arg(
        long,
        value_name = "HOST:PORT",
        conflicts_with_all = ["replay", "play"],
        help = "Join the TCP/IP game hosted at this address, ready, and play it when the host \
                starts. The player's name, team and colours are the settings file's \
                [net] table, or --net-name. With --headless it plays with no window"
    )]
    pub(crate) net_join: Option<String>,

    #[arg(
        long,
        value_name = "HOST[:PORT]",
        value_parser = parse_spectate_address,
        conflicts_with_all = [
            "replay",
            "play",
            "mesh",
            "m3_map",
            "net_host",
            "net_join",
            "join_lobby",
            "room",
            "open_url",
            "metaserver_room",
            "metaserver_join_host",
            "metaserver_join_game",
            "metaserver_host_game",
            "metaserver_guest",
            "write_default_conf",
            "check_preset",
            "import_m3_mp_assets",
            "export_menu_music",
            "screenshot",
            "capture_video",
            "film_report",
            "unit_draw_log",
            "tfl_sprite_cache_status",
            "build_tfl_sprite_cache",
            "rebuild_tfl_sprite_cache",
            "clear_tfl_sprite_cache",
        ],
        help = "Spectate a live dedicated-server match at HOST[:PORT] (default port 3454)"
    )]
    pub(crate) spectate: Option<String>,

    #[arg(
        long = "spectate-password",
        value_name = "PASSWORD",
        allow_hyphen_values = true,
        help = "Password for --spectate when the server's spectator relay requires one"
    )]
    pub(crate) spectate_password: Option<String>,

    #[arg(
        long = "join-lobby",
        value_name = "HOST:PORT",
        value_parser = parse_join_lobby,
        conflicts_with_all = [
            "replay",
            "play",
            "mesh",
            "m3_map",
            "net_host",
            "net_join",
            "room",
            "open_url",
            "metaserver_room",
            "metaserver_join_host",
            "metaserver_join_game",
            "metaserver_host_game",
            "metaserver_guest",
            "write_default_conf",
            "check_preset",
            "import_m3_mp_assets",
            "export_menu_music",
            "screenshot",
            "capture_video",
            "film_report",
            "unit_draw_log",
            "tfl_sprite_cache_status",
            "build_tfl_sprite_cache",
            "rebuild_tfl_sprite_cache",
            "clear_tfl_sprite_cache",
        ],
        help = "Open the interactive multiplayer lobby and join the TCP/IP game at HOST:PORT \
                on startup (uses --net-password if set)"
    )]
    pub(crate) join_lobby: Option<String>,

    #[arg(
        long,
        value_name = "PORT",
        conflicts_with_all = ["replay", "play", "net_join"],
        help = "Host a TCP/IP game on this port (3453 is the engine's): the game of \
                --net-description and --net-map, --net-game-type, --net-time-limit, --net-coop; \
                start once --net-players are in and every joiner is ready, then play it in a \
                window, or with --headless with none"
    )]
    pub(crate) net_host: Option<u16>,

    #[arg(
        long = "bot-params",
        value_name = "FILE",
        help = "Override tactical bot parameter TOML file for client-hosted games"
    )]
    pub(crate) bot_params: Option<PathBuf>,

    #[arg(
        long = "bot-policy",
        value_name = "FILE",
        help = "Override tactical bot policy TOML file for client-hosted games"
    )]
    pub(crate) bot_policy: Option<PathBuf>,

    #[arg(
        long,
        requires = "net_host",
        help = "--net-host's game is co-operative: game option 0x80 over --net-description's. \
                Only a coop host's pause and speed keys pause and change the game's speed"
    )]
    pub(crate) net_coop: bool,

    #[arg(
        long,
        value_name = "FILE",
        requires = "net_host",
        help = "--net-host's game: a type-6 game description message as it travels, \
                by default a new host's"
    )]
    pub(crate) net_description: Option<PathBuf>,

    #[arg(
        long,
        value_name = "MESH",
        requires = "net_host",
        help = "--net-host's map, the mesh tag's four characters, over --net-description's"
    )]
    pub(crate) net_map: Option<String>,

    #[arg(
        long,
        value_name = "N",
        requires = "net_host",
        help = "--net-host's game type (the description's), over --net-description's"
    )]
    pub(crate) net_game_type: Option<i16>,

    #[arg(
        long,
        value_name = "TICKS",
        requires = "net_host",
        help = "--net-host's time limit in ticks (30 a second), over --net-description's"
    )]
    pub(crate) net_time_limit: Option<i32>,

    #[arg(
        long,
        value_name = "N",
        default_value_t = 2,
        help = "--net-host starts once this many players (itself included) have joined and \
                every joiner is ready"
    )]
    pub(crate) net_players: usize,

    #[arg(
        long,
        value_name = "SECONDS",
        default_value_t = 3.0,
        help = "--net-host starts this long after every player is in and ready"
    )]
    pub(crate) net_start_after: f64,

    #[arg(
        long,
        value_name = "TEXT",
        allow_hyphen_values = true,
        help = "The game's password for --net-host, or the one sent for --net-join / --join-lobby"
    )]
    pub(crate) net_password: Option<String>,

    #[arg(
        long,
        value_name = "NAME",
        help = "The player's name in a network game, over the settings file's"
    )]
    pub(crate) net_name: Option<String>,

    #[arg(
        long,
        value_name = "PATH",
        help = "Where a network game's film goes as well as the last recording (headless runs)"
    )]
    pub(crate) net_film: Option<PathBuf>,

    #[arg(
        long,
        value_name = "FILM",
        help = "A test aid, not a game feature: play FILM's orders in the --net-join \
                or --net-host game, re-timed and moved onto this game's units; its busiest \
                player's are the joiner's, the next one's the host's, and the other side's go \
                to --net-orders-host for a peer running the original engine"
    )]
    pub(crate) net_orders: Option<PathBuf>,

    #[arg(
        long,
        value_name = "PATH",
        requires = "net_orders",
        help = "A test aid: where --net-orders writes the other side's orders as they fall due \
                (`tick kind payload-hex` lines)"
    )]
    pub(crate) net_orders_host: Option<PathBuf>,

    #[arg(
        long,
        value_name = "FILE",
        requires = "net_host",
        help = "--net-host's game is this saved game, restored for everyone as the engine's \
                co-operative host restores a network save (`!ngp`'s saved game)"
    )]
    pub(crate) net_load_save: Option<PathBuf>,

    #[arg(
        long,
        value_name = "TICK",
        requires = "net_save",
        help = "A test aid: a headless co-operative host saves the game at TICK into --net-save"
    )]
    pub(crate) net_save_at: Option<u32>,

    #[arg(
        long,
        value_name = "FILE",
        help = "Where --net-save-at's saved game goes"
    )]
    pub(crate) net_save: Option<PathBuf>,

    #[arg(
        long,
        value_name = "TICK",
        help = "A test aid: a headless network game's player gives every unit it owns \
                to its teammate at TICK, as the Detach Units key does (DETACH)"
    )]
    pub(crate) net_detach_at: Option<u32>,

    #[arg(
        long,
        value_name = "TICKS",
        help = "A test aid: a headless TFL network game's player (--game tfl) orders its own \
                units every TICKS ticks: at the nearest monsters of the other teams (the target \
                command), or, with none left, a move to the middle of the map"
    )]
    pub(crate) net_script_every: Option<u32>,

    #[arg(
        long,
        value_name = "TICK",
        help = "A test aid: a headless TFL network game's player (--game tfl) leaves the game \
                at TICK, as quitting it does: the host drops it (DROP_PLAYER) for the others"
    )]
    pub(crate) net_leave_at: Option<u32>,

    #[arg(
        long,
        value_name = "SECONDS",
        default_value_t = 600.0,
        help = "A --net-join or --net-host run gives up after this long in the pregame, and a \
                headless one after this long in all"
    )]
    pub(crate) net_timeout: f64,

    #[arg(
        long,
        requires = "session_game",
        conflicts_with_all = ["headless", "screenshot"],
        help = "With --play: run that level inside a session, as New Game with all levels open \
                reaches it: Briefing, Loading, Playing, Postgame, then the menu. With --replay: play \
                that film of the recordings folder from Saved Films, then its report and the menu \
                (--film-report then holds at its end, as with --replay alone). The short way to \
                reach a screen"
    )]
    pub(crate) session: bool,

    #[arg(
        long,
        value_name = "win|loss@TICK",
        value_parser = parse_force_end,
        conflicts_with_all = ["headless", "screenshot", "film_report", "frame_budget", "replay"],
        help = "Test hook: call the sim's end_game at this tick of each game, as a scripted \
                ending does: win@401 or loss@401"
    )]
    pub(crate) force_end: Option<ForceEnd>,

    #[arg(
        long,
        value_delimiter = ',',
        value_name = "STEP,...",
        value_parser = parse_script_step,
        conflicts_with_all = ["headless", "screenshot", "film_report", "frame_budget"],
        help = "Test hook, in a session: answers given in order on the first screen that takes them. \
                The menu: tutorial, quit, intro (Replay Intro). The post-game screen and a film's report: menu; the \
                post-game screen also restart, next, skip. In play \
                from a tick: pause@T, pause-restart@T, pause-quit@T, pause-resume@T. Anywhere: \
                fail-next-load"
    )]
    pub(crate) session_script: Vec<ScriptStep>,

    #[arg(
        long,
        value_delimiter = ',',
        value_name = "MESH,...",
        conflicts_with_all = ["headless", "screenshot", "session"],
        help = "Test hook: before the run's own start, play these meshes in turn for 300 \
                ticks each and drop them, --rebuild-count times in all, logging each cycle's \
                memory, GPU and sound counts to stderr"
    )]
    pub(crate) rebuild_first: Vec<String>,

    #[arg(
        long,
        default_value_t = 1,
        value_name = "N",
        help = "With --rebuild-first: how many maps to play and drop"
    )]
    pub(crate) rebuild_count: u32,

    #[arg(
        long,
        default_value_t = 0,
        value_parser = clap::value_parser!(i16).range(0..=4),
        help = "With --play: 0 Timid, 1 Simple, 2 Normal, 3 Heroic, 4 Legendary (TFL's New Game \
                lists the same five)"
    )]
    pub(crate) difficulty: i16,

    #[arg(
        long,
        value_name = "FILM",
        requires = "play",
        help = "Test hook: with --play, give this film's commands as the player's \
                input, at their ticks"
    )]
    pub(crate) input_film: Option<PathBuf>,

    #[arg(skip)]
    pub(crate) carried_initializers: Vec<MonsterInitializer>,

    #[arg(skip)]
    pub(crate) carried_rankings: Vec<PermanentRanking>,

    #[arg(skip)]
    pub(crate) game_options: Option<u32>,

    #[arg(skip)]
    pub(crate) from_conf: Vec<&'static str>,

    #[arg(skip)]
    pub(crate) plugins_settings: mandrake_conf::PluginsSettings,

    #[arg(
        long,
        help = "Game seed (game parameters +0x18) of the -mesh game: the RNG starts at \
                set_random_seed(seed), 0 -> 0xfded. Default 0, the original engine's -mesh game; the 00tm \
                visual-gate reference is seed 183968. Ignored with --replay (the film's seed)"
    )]
    pub(crate) seed: Option<u32>,

    #[arg(
        long,
        default_value_t = 0,
        help = "Number of 30 Hz simulation ticks to run before capturing headless screenshot"
    )]
    pub(crate) ticks: u32,

    #[arg(
        long,
        value_name = "SCALE",
        default_value = "100",
        value_parser = parse_resolution_scale,
        help = "3D scene resolution scale: 25..=200 (optional '%'), 0.25..=2.0, or 'native' \
                (default: 100). Scales only the 3D world and resamples bilinearly before \
                rendering crisp native-resolution 2D HUD and menus"
    )]
    pub(crate) resolution_scale: f32,

    #[arg(
        long,
        value_name = "SCALE",
        help = "Interface scale. `native` (default, parity): the engine's interface at the \
                window's resolution. A zoom level (developer option, not parity, as \
                1.8.5's Pixel Zoom): 1, 1.25, 1.5, 1.75, 2, 2.5, 3 or 4, or in percent (150), \
                lowered while the window can't hold a 640x480 interface. `768p` (developer \
                option, not parity): the interface is laid out on a round(w/s)x768 \
                screen, s = height/768. Scaled, the world view keeps the full resolution. \
                Ctrl + and Ctrl - change the level in a window and save it to \
                the settings file's [display] ui_zoom, used when this flag is absent; headless \
                runs ignore the saved level"
    )]
    pub(crate) ui_scale: Option<ui_scale::UiScaleMode>,

    #[arg(
        long,
        value_enum,
        help = "Upscale filter of a scaled interface: sharp (the default of 768p; sharp bilinear: \
                even texel blocks, antialiased seams), nearest, linear or lanczos2 (the default \
                of a zoom level; separable Lanczos-2, 4x4 texels: smooth edges with a slight \
                sharpening ring). At the menus it wins over menu_filter for this run"
    )]
    pub(crate) ui_filter: Option<ui_scale::UiFilter>,

    #[arg(
        long,
        value_name = "VALUE",
        value_parser = parse_menu_art,
        help = "Myth II interface plugin: 800x600, stock, or the file name of any installed \
                type-5 interface plugin (e.g. 'Expansive Interface 1024x768'). Wins over \
                [interface] menu_art for this run"
    )]
    pub(crate) menu_art: Option<crate::interface_config::MenuArt>,

    #[arg(
        long,
        value_enum,
        help = "Upscale filter of the cutscenes, apart from the menus': fsr1 (AMD FidelityFX \
                Super Resolution 1, EASU then RCAS), sharp, lanczos2, linear or nearest. Wins \
                over the interface file's cutscene_filter (default fsr1) for this run"
    )]
    pub(crate) cutscene_filter: Option<crate::interface_config::CutsceneFilter>,

    #[arg(
        long,
        value_enum,
        help = "Whether a cutscene plays the HD film scripts/upscale-cutscenes.sh made of it \
                ($XDG_DATA_HOME/mandrake/cutscenes-hd/<name>.ivf, with the .smk's sound) \
                when there is one with the .smk's frame count: on or off. Wins over the \
                interface file's cutscene_hd (default true) for this run"
    )]
    pub(crate) cutscene_hd: Option<CutsceneHd>,

    #[arg(
        long,
        value_enum,
        help = "How The Fallen Lords selects units and orders them: myth2 (Myth II 1.8.5's \
                rules) or tfl (TFL 1.5's). Wins over the interface file's selection (default \
                myth2) for this run"
    )]
    pub(crate) selection: Option<crate::interface_config::SelectionChoice>,

    #[arg(
        long,
        value_enum,
        default_value = "software",
        help = "How the world's textures are sampled: software (the default, the engine's \
                software renderer: no mip levels, unfiltered sprites and models, the landscape's \
                two-pixel filtered spans), linear (the engine's OpenGL renderer: GL_LINEAR and \
                mip chains, the original engine's OpenGL look), bicubic \
                (not parity: Catmull-Rom on landscape and models, Lanczos-2 on sprites) or sharp \
                (not parity: even texel blocks, antialiased seams). bicubic and sharp act while \
                a texture is magnified; minified they are linear"
    )]
    pub(crate) sampling: ui_scale::Sampling,

    #[arg(
        long,
        value_enum,
        help = "Draw the 3D fog of a map with a fog density, in either game: on (height fog with \
                drifting patches), off, or engine (the engine's fog: Myth II's veil by depth, as \
                the original engine draws it; none in The Fallen Lords, as TFL 1.5). Without \
                this option it follows --sampling: engine with linear, which stays the engine's \
                picture, on otherwise"
    )]
    pub(crate) fog: Option<Fog>,

    #[arg(
        long,
        help = "With --fog on, in place of the [fog] table: the fog's opacity looking straight down \
                at its base height, 0 to below 1"
    )]
    pub(crate) fog_opacity: Option<f32>,

    #[arg(
        long,
        help = "With --fog on, in place of the [fog] table: the height over which the fog thins to \
                about a third, as a share of the map's lowest to high ground"
    )]
    pub(crate) fog_falloff: Option<f32>,

    #[arg(
        long,
        allow_hyphen_values = true,
        help = "With --fog on, in place of the [fog] table: the fog's base, in cells above the \
                map's lowest ground"
    )]
    pub(crate) fog_base: Option<f32>,

    #[arg(
        long,
        value_name = "R,G,B",
        value_parser = parse_fog_color,
        help = "With --fog on, in place of the [fog] table: fog colour, each 0 to 1"
    )]
    pub(crate) fog_color: Option<[f32; 3]>,

    #[arg(
        long,
        help = "With --fog on, in place of the [fog] table: how patchy the fog is, 0 for even, up \
                to 1 for clear gaps"
    )]
    pub(crate) fog_patchiness: Option<f32>,

    #[arg(
        long,
        help = "With --fog on, in place of the [fog] table: patch size, in cells"
    )]
    pub(crate) fog_patch_size: Option<f32>,

    #[arg(
        long,
        allow_hyphen_values = true,
        help = "With --fog on, in place of the [fog] table: how fast the patches drift, in cells \
                per second"
    )]
    pub(crate) fog_speed: Option<f32>,

    #[arg(
        long,
        value_parser = parse_fog_share,
        help = "With --fog on, in place of the [fog] table: the share of the ground under the \
                patches, 0 to 1; lower for separate patches with clear ground between"
    )]
    pub(crate) fog_coverage: Option<f32>,

    #[arg(
        long,
        value_parser = parse_fog_softness,
        help = "With --fog on, in place of the [fog] table: how soft a patch's edge is, above 0 up \
                to 1: small for defined banks, 0.5 for wisps"
    )]
    pub(crate) fog_softness: Option<f32>,

    #[arg(
        long,
        value_name = "SECONDS",
        help = "With --fog on: where the patches' clock stands. A window starts here and runs \
                on with the wall clock; a headless frame stands here, by default the tick's time, \
                so the same frame gives the same picture. A screenshot's reproducing line sets it"
    )]
    pub(crate) fog_time: Option<f32>,

    #[arg(
        long,
        value_enum,
        help = "Real-time lighting, in either game: on (the default; maps without a [lighting] \
                table stay unlit) or off"
    )]
    pub(crate) lighting: Option<Lighting>,

    #[arg(
        long,
        value_name = "FACTOR",
        help = "With --lighting on: darkness factor for ambient light (lower means darker ambient)"
    )]
    pub(crate) lighting_darkness: Option<f32>,

    #[arg(
        long,
        value_name = "R,G,B",
        value_parser = parse_ambient_color,
        help = "With --lighting on: ambient light tint, each 0 to 1 as R,G,B (e.g. 0.25,0.32,0.45)"
    )]
    pub(crate) lighting_ambient_color: Option<[f32; 3]>,

    #[arg(
        long,
        value_name = "INTENSITY",
        help = "With --lighting on: point light intensity for projectiles and fire effects"
    )]
    pub(crate) lighting_light_intensity: Option<f32>,

    #[arg(
        long,
        value_name = "FACTOR",
        value_parser = parse_sun_softness,
        help = "With --lighting on: directional sun shadow penumbra softness (0 to 3, default 1; 0 for fixed contact PCF)"
    )]
    pub(crate) lighting_sun_softness: Option<f32>,

    #[arg(
        long,
        allow_hyphen_values = true,
        value_name = "PCT",
        value_parser = parse_night_brightness,
        help = "With --lighting on: night-map ambient brightness adjustment in percent (-50..=100, default 0)"
    )]
    pub(crate) night_brightness: Option<i16>,

    #[arg(
        long,
        value_enum,
        help = "Fade a reflection over a few pixels where the dry shore is drawn over it (not \
                parity): on or off. Without this option it follows --sampling: off with linear, \
                as the original engine draws it, on otherwise"
    )]
    pub(crate) reflection_soft_edge: Option<ReflectionSoftEdge>,

    #[arg(
        long,
        value_enum,
        help = "Not parity: how the water is drawn. enhanced: the terrain under the water seen \
                through it, a surface with 3D wind waves, screen-space & sprite reflections, \
                caustics, wakes, foam and sun glint; low: lightweight see-through water with \
                analytical shore/river/open-water wavelets, sky & sprite Fresnel reflections and \
                sun glint without offscreen FFT/SSR/ripple passes; off (the default): the \
                engine's look"
    )]
    pub(crate) water: Option<Water>,

    #[arg(
        long,
        value_enum,
        help = "Not parity: fire & explosion shader enhancement (Myth II and Myth III). \
                enhanced: HDR core glow, bloom, heat ripple, embers, and world firelight; \
                off (the default): the engine's look"
    )]
    pub(crate) fire: Option<Fire>,

    #[arg(
        long,
        value_enum,
        help = "Not parity: half-resolution horizon-based ambient occlusion (GTAO) on terrain \
                and opaque 3D models (Myth II, TFL, and Myth III). off (the default): disabled; \
                low: 2 directions x 2 steps; high: 4 directions x 3 steps"
    )]
    pub(crate) ao: Option<Ao>,

    #[arg(
        long,
        value_delimiter = ',',
        value_name = "MESH,...",
        help = "With --water enhanced or --water low: only the maps of these mesh ids (e.g. 85tl) \
                draw it, the others the engine's water. Without it every map with water does. The \
                web page's presets use it for the Tarn water demo"
    )]
    pub(crate) water_maps: Vec<String>,

    #[arg(
        long,
        value_name = "FACTOR",
        value_parser = parse_water_shore_waves,
        help = "With --water enhanced or --water low: hybrid shore-concentric wave factor from 0 \
                (legacy uniform planar waves) to 1 (concentric shore-parallel waves, the \
                default); wins over [water] shore_waves"
    )]
    pub(crate) water_shore_waves: Option<f32>,

    #[arg(
        long,
        value_name = "on|off",
        value_parser = clap::builder::BoolishValueParser::new(),
        help = "With --water enhanced or --water low: give water painted on a basin floor a flat \
                surface at the surrounding shore height (on), or draw its painted level as it \
                is (off); wins over [water] infer_surface"
    )]
    pub(crate) water_infer_surface: Option<bool>,

    #[arg(
        long,
        value_enum,
        help = "Draw a plugin's detail textures on the landscape (dmap and dtex tags, such as \
                Magma's Detail Texture Megapack; stock maps have none): on or off. Independent \
                of --sampling: detail draws with every sampling, the software look too (the \
                engine's software renderer has none). Without this option: detail_textures in \
                the settings file, else off"
    )]
    pub(crate) detail_textures: Option<DetailTextures>,

    #[arg(
        long,
        value_enum,
        help = "Substitute a plugin's high-resolution sprite collections (d256 tags, such as \
                Magma's HD Megapack or Twice Born): on or off. Without this option: hd_sprites \
                in the settings file, else off"
    )]
    pub(crate) hd_sprites: Option<HdSprites>,

    #[arg(
        long,
        value_delimiter = ',',
        value_name = "PACK,...",
        help = "Type-6 enhancement packs to load in precedence order (e.g. 'Might & Magic - \
                Detail Textures'), overriding automatic pack discovery and ranking"
    )]
    pub(crate) enhancement_packs: Vec<String>,

    #[arg(
        long = "enhancement-pack",
        value_name = "NAME",
        help = "Type-6 enhancement pack to load in precedence order (repeatable; does not split \
                on commas; pass 'none' to disable automatic enhancement pack discovery)"
    )]
    pub(crate) enhancement_pack: Vec<String>,

    #[arg(
        long,
        value_enum,
        help = "Stream terrain detail textures, HD sprites, and Myth III textures on background \
                worker threads within the per-frame GPU upload budget: on or off (default on)"
    )]
    pub(crate) async_streaming: Option<AsyncStreaming>,

    #[arg(
        long,
        value_name = "MB",
        value_parser = parse_stream_budget_mb,
        help = "Per-frame GPU upload budget in MiB for async asset streaming (0.5..=64.0; default 4.0)"
    )]
    pub(crate) stream_budget_mb: Option<f32>,

    #[arg(
        long,
        value_name = "AUTO|STOCK|NAME",
        default_value = "auto",
        value_parser = parse_addon_choice,
        help = "Custom formation selector: auto (default, local/formations/ then highest-version \
                type-6 add-on), stock (disable custom formations), or a specific type-6 add-on \
                plugin name"
    )]
    pub(crate) formation_addon: mandrake_conf::AddonChoice,

    #[arg(
        long,
        value_name = "AUTO|STOCK|NAME",
        default_value = "auto",
        value_parser = parse_addon_choice,
        help = "Type-6 camera (obpc) add-on selector: auto (default, highest-version add-on), \
                stock (disable type-6 camera add-ons), or a specific add-on plugin name"
    )]
    pub(crate) camera_addon: mandrake_conf::AddonChoice,

    #[arg(
        long,
        value_name = "NAME",
        value_parser = parse_non_empty_name,
        help = "Type-7 metaserver component plugin override (defaults to preferences/metaserver \
                plugin or bagrada metaserver)"
    )]
    pub(crate) metaserver_plugin: Option<String>,

    #[arg(
        long = "metaserver-host",
        value_name = "HOST[:PORT]|URL",
        value_parser = parse_non_empty_name,
        help = "Override the metaserver login server address (HOST, HOST:PORT, or WebSocket bridge URL/path)"
    )]
    pub(crate) metaserver_host: Option<String>,

    #[arg(
        long = "metaserver-room",
        value_name = "ROOM_ID",
        allow_hyphen_values = true,
        value_parser = parse_metaserver_room,
        conflicts_with_all = [
            "replay",
            "play",
            "mesh",
            "m3_map",
            "net_host",
            "net_join",
            "room",
            "open_url",
            "headless",
            "write_default_conf",
            "check_preset",
            "import_m3_mp_assets",
            "export_menu_music",
            "screenshot",
            "capture_video",
            "film_report",
            "unit_draw_log",
            "tfl_sprite_cache_status",
            "build_tfl_sprite_cache",
            "rebuild_tfl_sprite_cache",
            "clear_tfl_sprite_cache",
        ],
        help = "Connect to the metaserver and enter room ROOM_ID (>= 0) on startup"
    )]
    pub(crate) metaserver_room: Option<i16>,

    #[arg(
        long = "metaserver-join-host",
        value_name = "USER_ID",
        allow_hyphen_values = true,
        value_parser = parse_metaserver_join_host,
        conflicts_with_all = [
            "replay",
            "play",
            "mesh",
            "m3_map",
            "net_host",
            "net_join",
            "room",
            "open_url",
            "headless",
            "write_default_conf",
            "check_preset",
            "import_m3_mp_assets",
            "export_menu_music",
            "screenshot",
            "capture_video",
            "film_report",
            "unit_draw_log",
            "tfl_sprite_cache_status",
            "build_tfl_sprite_cache",
            "rebuild_tfl_sprite_cache",
            "clear_tfl_sprite_cache",
        ],
        help = "Connect to the metaserver and join the game hosted by user ID USER_ID (> 0) on startup"
    )]
    pub(crate) metaserver_join_host: Option<u32>,

    #[arg(
        long = "metaserver-join-game",
        value_name = "NAME",
        allow_hyphen_values = true,
        value_parser = parse_metaserver_game_name,
        conflicts_with_all = [
            "replay",
            "play",
            "mesh",
            "m3_map",
            "net_host",
            "net_join",
            "room",
            "open_url",
            "headless",
            "write_default_conf",
            "check_preset",
            "import_m3_mp_assets",
            "export_menu_music",
            "screenshot",
            "capture_video",
            "film_report",
            "unit_draw_log",
            "tfl_sprite_cache_status",
            "build_tfl_sprite_cache",
            "rebuild_tfl_sprite_cache",
            "clear_tfl_sprite_cache",
        ],
        help = "Connect to the metaserver and join the game named NAME on startup (or fallback name alongside --metaserver-join-host)"
    )]
    pub(crate) metaserver_join_game: Option<String>,

    #[arg(
        long = "metaserver-host-game",
        conflicts_with_all = [
            "metaserver_join_host",
            "metaserver_join_game",
            "replay",
            "play",
            "mesh",
            "m3_map",
            "net_host",
            "net_join",
            "room",
            "open_url",
            "headless",
            "write_default_conf",
            "check_preset",
            "import_m3_mp_assets",
            "export_menu_music",
            "screenshot",
            "capture_video",
            "film_report",
            "unit_draw_log",
            "tfl_sprite_cache_status",
            "build_tfl_sprite_cache",
            "rebuild_tfl_sprite_cache",
            "clear_tfl_sprite_cache",
        ],
        help = "Connect to the metaserver and host a new game lobby once the startup room is entered"
    )]
    pub(crate) metaserver_host_game: bool,

    #[arg(
        long = "metaserver-guest",
        conflicts_with_all = [
            "replay",
            "play",
            "mesh",
            "m3_map",
            "net_host",
            "net_join",
            "room",
            "open_url",
            "headless",
            "write_default_conf",
            "check_preset",
            "import_m3_mp_assets",
            "export_menu_music",
            "screenshot",
            "capture_video",
            "film_report",
            "unit_draw_log",
            "tfl_sprite_cache_status",
            "build_tfl_sprite_cache",
            "rebuild_tfl_sprite_cache",
            "clear_tfl_sprite_cache",
        ],
        help = "Connect to the metaserver as a guest on startup without modifying saved credentials"
    )]
    pub(crate) metaserver_guest: bool,

    #[arg(
        long,
        value_name = "CODE",
        value_parser = parse_room_code,
        conflicts_with_all = [
            "replay",
            "play",
            "mesh",
            "m3_map",
            "net_host",
            "net_join",
            "join_lobby",
            "open_url",
            "metaserver_room",
            "metaserver_join_host",
            "metaserver_join_game",
            "metaserver_host_game",
            "metaserver_guest",
            "write_default_conf",
            "check_preset",
            "import_m3_mp_assets",
            "export_menu_music",
            "screenshot",
            "capture_video",
            "film_report",
            "unit_draw_log",
            "tfl_sprite_cache_status",
            "build_tfl_sprite_cache",
            "rebuild_tfl_sprite_cache",
            "clear_tfl_sprite_cache",
        ],
        help = "Join the dedicated room CODE on startup (used by browser ?room=CODE links via /?room=CODE)"
    )]
    pub(crate) room: Option<String>,

    #[arg(
        long = "open-url",
        value_name = "URL",
        value_parser = parse_open_url,
        conflicts_with_all = [
            "replay",
            "play",
            "net_host",
            "net_join",
            "room",
            "allow_insecure_invite_http",
            "write_default_conf",
            "check_preset",
            "import_m3_mp_assets",
            "export_menu_music",
            "screenshot",
            "capture_video",
            "film_report",
            "unit_draw_log",
            "tfl_sprite_cache_status",
            "build_tfl_sprite_cache",
            "rebuild_tfl_sprite_cache",
            "clear_tfl_sprite_cache",
        ],
        help = "Open a mandrake:// invite link (prompts for explicit confirmation before connecting)"
    )]
    pub(crate) open_url: Option<String>,

    #[arg(
        long = "allow-insecure-invite-http",
        hide = true,
        help = "Developer opt-in: allow http:// loopback resolution for mandrake://join links"
    )]
    pub(crate) allow_insecure_invite_http: bool,

    #[arg(skip)]
    pub(crate) resolved_invite_address: Option<String>,

    #[arg(
        long = "disabled-plugins",
        value_name = "NAME",
        help = "Hide this Myth II type-1 plugin from New Game, Host, and campaign plugin lists \
                without modifying plugins/ (repeatable; films and saved games still load plugins \
                they reference)"
    )]
    pub(crate) disabled_plugins: Vec<String>,

    #[arg(
        long = "plugin-registry",
        value_name = "URL",
        help = "Override [plugins] registry_url with a curated plugin registry manifest URL (HTTPS)"
    )]
    pub(crate) plugin_registry: Option<String>,

    #[arg(
        long = "plugin-auto-fetch",
        value_enum,
        num_args = 0..=1,
        default_missing_value = "on",
        help = "Enable or disable missing-plugin auto-fetch lookup in lobbies and film browser: on or off (wins over [plugins] auto_fetch)"
    )]
    pub(crate) plugin_auto_fetch: Option<PluginAutoFetch>,

    #[arg(
        long = "allow-peer-plugin-uploads",
        value_enum,
        num_args = 0..=1,
        default_missing_value = "on",
        help = "Opt in to share active third-party lobby plugins with joining Mandrake peers over the game port: on or off (wins over [plugins] allow_peer_uploads)"
    )]
    pub(crate) allow_peer_plugin_uploads: Option<PluginAutoFetch>,

    #[arg(
        long,
        value_enum,
        help = "The Fallen Lords: draw Myth II 1.8.5's detail shadows under its objects (on, the \
                default) or TFL 1.5's shadow bitmaps (off). Myth II always draws its detail \
                shadows, as 1.8.5 does"
    )]
    pub(crate) detail_shadows: Option<DetailShadows>,

    #[arg(
        long,
        value_enum,
        num_args = 0..=1,
        default_missing_value = "on",
        help = "Opt-in client-side ragdoll death physics for Myth III: on (or true, or bare \
                --m3-ragdolls) or off (or false, the default). Wins over [display.m3] ragdolls \
                in the settings file"
    )]
    pub(crate) m3_ragdolls: Option<M3Ragdolls>,

    #[arg(
        long,
        value_enum,
        help = "How in-game sprites are sampled while magnified, instead of what --sampling says \
                (developer option, not parity): linear (the engine's GL_LINEAR), sharp \
                (even texel blocks, antialiased seams), nearest or lanczos2 (4x4 texels, smooth \
                edges with a slight ring). Minified sprites keep the engine's mip blend in every \
                mode"
    )]
    pub(crate) sprite_filter: Option<ui_scale::UiFilter>,

    #[arg(
        long,
        help = "Path to .m2rec recording file to play back; a relative path that does not exist \
                is looked up in the game's recordings folder (next to the archive's tags folder)"
    )]
    pub(crate) replay: Option<PathBuf>,

    #[arg(
        long = "auto-camera",
        help = "Enable the Cinematic Director Auto-Cam at the start of a saved film replay \
                (in live spectator mode, Auto-Cam is enabled by default; press F9 to toggle)"
    )]
    pub(crate) auto_camera: bool,

    #[arg(
        long,
        value_name = "SECONDS",
        value_parser = parse_positive_finite_f32,
        conflicts_with_all = [
            "headless",
            "screenshot",
            "capture_video",
            "export_menu_music",
            "write_default_conf",
            "check_preset",
            "import_m3_mp_assets",
            "tfl_sprite_cache_status",
            "build_tfl_sprite_cache",
            "rebuild_tfl_sprite_cache",
            "clear_tfl_sprite_cache",
        ],
        help = "Developer: turn vsync off, measure a whole frame by stage (sim, CPU \
                build, GPU by pass from timestamp queries, present) for this long after a 2 s \
                warm-up, print p50 (median), average, 99th percentile and maximum against the \
                4 ms budget, and quit. Windowed only. With --session the level or film is \
                measured inside the session, from BeginPlay"
    )]
    pub(crate) frame_budget: Option<f32>,

    #[arg(
        long,
        value_enum,
        help = "Wait for the display's refresh: on (AutoVsync) or off (Immediate, \
                else Mailbox, else Fifo when the surface has neither). Without this option: vsync \
                in the client settings file, else off, which suits a variable refresh rate \
                display. --frame-budget is always off"
    )]
    pub(crate) vsync: Option<Vsync>,

    #[arg(
        long,
        value_enum,
        help = "Draw the window on a 10-bit surface (Rgb10a2Unorm) where the GPU and the \
                display server offer one: on, or off for the 8-bit sRGB surface with the water's \
                dither. Without this option: ten_bit in the client settings file, else on. The \
                browser is always 8-bit"
    )]
    pub(crate) ten_bit: Option<TenBit>,

    #[arg(
        long,
        value_enum,
        help = "Output an scRGB HDR surface (Rgba16Float, pure Gamma 2.2) when Windows HDR is \
                active: auto (follow the monitor's Windows HDR state), on (force HDR where \
                offered), or off (always SDR). Without this option: hdr in the client settings \
                file, else auto. Ignored on headless runs and in the browser"
    )]
    pub(crate) hdr: Option<HdrMode>,

    #[arg(
        long,
        value_name = "auto|N|off",
        help = "Cap the window's frame rate: auto (the monitor's refresh rate less 1 \
                (239 at 240 Hz), which keeps a variable refresh rate display in its range; 240 when the rate is \
                unknown), N frames a second, or off (or 0). With vsync on, only a cap below the \
                refresh rate counts. Without this option: fps_cap in the client settings file, \
                else auto. --frame-budget is uncapped"
    )]
    pub(crate) fps_cap: Option<crate::app::fps_cap::FpsCap>,

    #[arg(long, hide = true, value_name = "SECONDS")]
    pub(crate) fps_report: Option<f32>,

    #[arg(long, hide = true, value_name = "TICK")]
    pub(crate) hold_at_tick: Option<u32>,

    #[arg(long, hide = true, value_name = "PASSES")]
    pub(crate) skip_passes: Option<String>,

    #[arg(
        long,
        value_name = "TICK",
        requires = "frame_budget",
        help = "With --frame-budget: play the film at --game-speed to this tick, then measure at \
                normal speed"
    )]
    pub(crate) frame_budget_tick: Option<u32>,

    #[arg(
        long,
        value_name = "TICKS",
        requires = "frame_budget",
        help = "With --frame-budget: instead of one table, print a line per this many game ticks \
                (what is drawn, where the living units are, GPU, build and sim times), to find \
                the heavy part of a film. Runs until stopped"
    )]
    pub(crate) frame_budget_scan: Option<u32>,

    #[arg(
        long,
        requires = "frame_budget",
        help = "With --frame-budget: wait for the GPU after each submit and report the wait, a \
                wall clock check of the timestamps. It serializes the frame, so its whole-frame \
                figure isn't the real one"
    )]
    pub(crate) frame_budget_wait: bool,

    #[arg(
        long,
        value_enum,
        value_name = "DIALOG",
        requires = "frame_budget",
        help = "With --frame-budget: open this dialog over the game where the measuring starts, \
                pressing a button in it every 15 frames, and report its still and redrawn frames. \
                Set the tick with --frame-budget-tick, and compare a run without this flag"
    )]
    pub(crate) frame_budget_overlay: Option<BudgetOverlay>,

    #[arg(
        long,
        value_name = "UNIT",
        requires = "frame_budget",
        num_args = 0..=1,
        default_missing_value = "10084",
        help = "With --frame-budget (a test hook): hold the view centre on this unit \
                each tick, and where it fell after it dies, with the mouse and keys ignored, so \
                that two runs compare. Without a value the dwarf 10084 that salvation_vic_new's \
                benchmark follows. RUST_LOG=frame_budget_follow=info logs the camera each tick"
    )]
    pub(crate) frame_budget_follow: Option<u32>,

    #[arg(
        long,
        value_name = "X,Y",
        allow_hyphen_values = true,
        value_parser = parse_world_point,
        requires = "frame_budget",
        conflicts_with = "frame_budget_follow",
        help = "With --frame-budget: hold the view centre on world coordinates X,Y (engine world \
                units, 512 per cell), with the mouse and keys ignored, so that runs compare"
    )]
    pub(crate) frame_budget_focus: Option<(i32, i32)>,

    #[arg(
        long,
        value_name = "PATH",
        requires = "frame_budget",
        conflicts_with = "frame_budget_scan",
        help = "With --frame-budget: write per-frame tick and whole-frame interval (ms) rows to \
                this CSV file when the report finishes"
    )]
    pub(crate) frame_budget_csv: Option<PathBuf>,

    #[arg(long, default_value_t = 1280, help = "Window/frame width")]
    pub(crate) width: u32,

    #[arg(long, default_value_t = 720, help = "Window/frame height")]
    pub(crate) height: u32,

    #[arg(
        long,
        help = "Camera distance (zoom) override; any camera override switches from the \
                authentic map-start observer camera to the legacy orbit camera"
    )]
    pub(crate) zoom: Option<f32>,

    #[arg(
        long,
        allow_hyphen_values = true,
        help = "Camera yaw override in radians"
    )]
    pub(crate) yaw: Option<f32>,

    #[arg(
        long,
        allow_hyphen_values = true,
        help = "Camera pitch override in radians"
    )]
    pub(crate) pitch: Option<f32>,

    #[arg(long, allow_hyphen_values = true, help = "Camera target X override")]
    pub(crate) target_x: Option<f32>,

    #[arg(long, allow_hyphen_values = true, help = "Camera target Z override")]
    pub(crate) target_z: Option<f32>,

    #[arg(
        long,
        help = "Pre-select every unit of this team (e.g. 0) before headless rendering"
    )]
    pub(crate) select_team: Option<u8>,

    #[arg(
        long,
        help = "Pre-select every unit with this unit tag ID (e.g. wari) before headless rendering"
    )]
    pub(crate) select_unit: Option<String>,

    #[arg(
        long,
        value_delimiter = ',',
        allow_hyphen_values = true,
        value_name = "X0,Y0,X1,Y1",
        help = "Headless: drive a left-button drag from (X0,Y0) to (X1,Y1) pixels through the \
                selection state machine (one 30 Hz poll per step, see --band-drag-ticks) and \
                render the last poll: the band rectangle if the drag reached the band state, and \
                the selection it made"
    )]
    pub(crate) band_drag: Option<Vec<f32>>,

    #[arg(
        long,
        default_value_t = 10,
        value_name = "N",
        help = "Headless: polls the --band-drag cursor takes from the press to the end point"
    )]
    pub(crate) band_drag_ticks: u32,

    #[arg(
        long,
        value_delimiter = ',',
        allow_hyphen_values = true,
        value_name = "X,Y",
        help = "Headless: the pointer rests at pixel (X,Y); the monster under it is hovered \
                (update_selection's 250 ms hover refresh) and draws its frame at 0xaaaa"
    )]
    pub(crate) hover: Option<Vec<f32>>,

    #[arg(
        long,
        help = "Headless: the engine's Caps Lock key is down (SDL 1.2 lock state), showing the \
                Caps Lock option's overlays (Selection Boxes: every monster's frame and bar)"
    )]
    pub(crate) caps_lock: bool,

    #[arg(
        long,
        help = "Headless: the score table is toggled on (Shift+F7), \
                drawn with --hud"
    )]
    pub(crate) scores: bool,

    #[arg(
        long,
        help = "Headless: the Show Key Bindings key (F8) is held, so every key binding of the \
                controls (--conf's) shows over the frame, TFL 1.5's F8 list; drawn with --hud \
                in Myth II"
    )]
    pub(crate) key_bindings: bool,

    #[arg(
        long,
        help = "Start with the in-game settings console open (also drawn in headless screenshots)"
    )]
    pub(crate) console_open: bool,

    #[arg(
        long,
        value_delimiter = ',',
        value_name = "ID,...",
        help = "Headless: these units are the targets of a command just given (object flag \
                0x40000000, highlighted for 7 ticks)"
    )]
    pub(crate) command_targets: Option<Vec<u32>>,

    #[arg(
        long,
        help = "Preference 'TFL Style Selection Boxes' (bit 0x10000): 2 px selection frames"
    )]
    pub(crate) tfl_selection_boxes: bool,

    #[arg(
        long,
        value_delimiter = ',',
        allow_hyphen_values = true,
        value_name = "X,Y,FACING,ZOOM",
        help = "Engine observer: location X,Y in cells, facing in radians and zoom, at the \
                map-start height and pitch"
    )]
    pub(crate) observer: Option<Vec<f32>>,

    #[arg(
        long,
        value_delimiter = ',',
        allow_hyphen_values = true,
        value_name = "TX,TY,TZ,DISTANCE,YAW,PITCH",
        help = "Headless: draw the frame from this camera, shake included, as a screenshot's text \
                file records it"
    )]
    pub(crate) view_camera: Option<Vec<f32>>,

    #[arg(
        long,
        value_name = "INDEX",
        help = "Test hook (headless): trigger the mesh's obmo map action INDEX at the \
                load through mandrake-sim's own proc in a mesh-start world (mode 2), for maps whose \
                load stops before its update_map_actions (10la and 11an), to check the \
                camera move"
    )]
    pub(crate) trigger_obmo: Option<usize>,

    #[arg(
        long,
        value_name = "FILE",
        help = "Test hook (headless): draw the objects and landscape stains of this \
                trace of the original engine instead of what the simulation reports, to check \
                the renderer against states the simulation does not reach"
    )]
    pub(crate) projfx_log: Option<PathBuf>,

    #[arg(
        long,
        help = "Headless: the map's particles as the reference engine held them in the captured \
                frame, instead of the client's own, whose positions \
                come from a local random state of their own. A check of the drawing."
    )]
    pub(crate) particle_state: Option<PathBuf>,

    #[arg(
        long,
        value_delimiter = ',',
        value_name = "UNIT,X,Y",
        help = "Headless: move the first unit with this unit tag (e.g. wam1) to world X,Y \
                (512 units per cell) on the ground before rendering"
    )]
    pub(crate) place_unit: Option<Vec<String>>,

    #[arg(
        long,
        help = "Do not spawn the map's unit markers (as the unit-free reference screenshots)"
    )]
    pub(crate) no_units: bool,

    #[arg(long, help = "Disable all audio output (no audio device is opened)")]
    pub(crate) mute: bool,

    #[arg(
        long,
        help = "Master volume multiplier (0.0 = silent, 1.0 = the games' own level). Without it, \
                the settings file's [sound] volume, else 1.0"
    )]
    pub(crate) master_volume: Option<f32>,

    #[arg(
        long = "3d-sound",
        value_enum,
        help = "3D spatial panning and Doppler across Myth II, TFL, and Myth III: on (or true, \
                the default), off (or false, 2D software panning and disables reverb), or hrtf \
                (enables 3D sound plus binaural headphone HRTF). Wins over [sound] sound_3d in \
                the settings file"
    )]
    pub(crate) sound_3d: Option<Sound3d>,

    #[arg(
        long,
        value_enum,
        num_args = 0..=1,
        default_missing_value = "on",
        help = "Binaural HRTF headphone 3D spatialization when 3D sound is on: on (or true, or \
                bare --hrtf) or off (or false, the default). Wins over [sound] hrtf in the \
                settings file"
    )]
    pub(crate) hrtf: Option<HrtfMode>,

    #[arg(
        long,
        value_enum,
        help = "EAX reverb when 3D sound is on: auto (default: indoor/enclosed presets \
                1..=14, 21 only, keeping open/outdoor maps dry), on (full engine EAX reverb: \
                Myth II falls back to PLAIN for unconfigured 0 maps, Myth III uses explicit \
                1..=21 including outdoor presets 15..=20), or off (dry with 3D panning). Wins \
                over [sound] reverb in the settings file"
    )]
    pub(crate) reverb: Option<ReverbMode>,

    #[arg(
        long,
        help = "Debug: play this decoded `soun` tag id (e.g. 03vd) once at startup"
    )]
    pub(crate) debug_sound: Option<String>,

    #[arg(
        long,
        value_name = "FILE",
        help = "The settings file: every table of mandrake.default.toml, merged over the \
                shipped values, and the [display] table's keys for the flags not given here. A \
                bare name (mandrake.modernretro.toml) is looked up in the config folder \
                ($XDG_CONFIG_HOME/mandrake, else ~/.config/mandrake), a path with \
                a folder used as it is; it must exist. Default: mandrake.toml in the config \
                folder, read in a window only (a headless run reads no file unless given this). \
                What the client saves (control bar, Ctrl +/- zoom, multiplayer name) goes to it"
    )]
    pub(crate) conf: Option<PathBuf>,

    #[arg(
        long,
        value_name = "FILE",
        help = "Write the shipped settings, every table with its comments, to this path and exit"
    )]
    pub(crate) write_default_conf: Option<PathBuf>,

    #[arg(
        long,
        value_name = "PATH",
        num_args = 0..,
        action = clap::ArgAction::Append,
        help = "Headless: validate one or more plugin preset TOML files and exit"
    )]
    pub(crate) check_preset: Option<Vec<PathBuf>>,

    #[arg(value_name = "PATH", requires = "check_preset", hide = true)]
    pub(crate) check_preset_files: Vec<PathBuf>,

    #[arg(
        long,
        requires = "check_preset",
        help = "With --check-preset: enforce strict mandrake-presets registry rules and fail on warnings"
    )]
    pub(crate) strict: bool,

    #[arg(
        long,
        help = "Headless: draw the HUD bars (status and control bar). The window always draws \
                them; headless renders leave them out unless asked, like the bar-free visual-gate \
                reference"
    )]
    pub(crate) hud: bool,

    #[arg(
        long,
        value_name = "X,Y",
        allow_hyphen_values = true,
        help = "Headless with --hud: a left click (press and release) at pixel X,Y on the bars \
                before rendering, or with TICK:X,Y in that tick's input poll (a control bar \
                command runs in tick body T + 5, the engine's lead; on the overhead map the \
                camera jumps, set_observer_location); repeatable, in order"
    )]
    pub(crate) hud_click: Vec<String>,

    #[arg(
        long,
        value_name = "X,Y",
        allow_hyphen_values = true,
        help = "Headless with --hud: the left button is held down at pixel X,Y (a held bar \
                button draws pressed)"
    )]
    pub(crate) hud_press: Option<String>,

    #[arg(
        long = "minimap-toggle",
        value_delimiter = ',',
        help = "Headless with --hud: show or hide the overhead map (Tab) in the input poll of \
                these ticks"
    )]
    pub(crate) minimap_toggle: Vec<u32>,

    #[arg(
        long,
        help = "Preference 'translucent bars' (bit 9): the bars blend at transparency 0xb333"
    )]
    pub(crate) translucent_bars: bool,

    #[arg(
        long,
        value_delimiter = ',',
        value_name = "ID,...",
        help = "Headless, or a window's --frame-budget: select these units, in this selection \
                order (the order the move markers read)"
    )]
    pub(crate) select_ids: Option<Vec<u32>>,

    #[arg(
        long,
        value_name = "TICK:X,Y[:shift]",
        help = "Headless: a ground click of the selection after TICK ticks (the engine's order \
                tick), at pixel X,Y (picked with the headless camera) or at `world=X,Y` (engine \
                world units, the engine's picked point); `:shift` holds the waypoint modifier. \
                Sends the move command and makes the move markers; repeatable"
    )]
    pub(crate) move_click: Vec<String>,

    #[arg(
        long,
        value_name = "SCHEDULE",
        help = "Headless: mouse input through the selection state machine, as a scripted \
                input: `TICK:click=BUTTON@X/Y` or `TICK:drag=BUTTON@X0/Y0-X1/Y1/N`, BUTTON \
                `left` or `right`, `;`-separated, pixels in the window. As the original \
                engine polls them, the press is in the poll of tick \
                TICK + 2, the N steps follow one per poll, and the release comes one poll \
                later; the release's orders are carried out"
    )]
    pub(crate) mouse: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct TflExtras {
    pub(crate) detail_shadows: bool,
    pub(crate) fog: bool,
    pub(crate) lighting: bool,
}

impl TflExtras {
    pub(crate) fn of(args: &Args) -> Self {
        Self {
            detail_shadows: args.detail_shadows != Some(DetailShadows::Off),
            fog: !matches!(args.fog, Some(Fog::Off | Fog::Engine)),
            lighting: args.lighting != Some(Lighting::Off),
        }
    }
}
