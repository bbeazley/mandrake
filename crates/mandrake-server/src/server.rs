use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU16, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use anyhow::{Context, anyhow};
use mandrake_common::FourCC;
use mandrake_common::game_options::{CARRY_VETERANS, COOPERATIVE, VETERANS};
use mandrake_m3_in_m2::M3MapsetCatalog;
use mandrake_net::endpoint::{Endpoint, Event, HostEvent, HostMode, HostOptions};
use mandrake_net::game_description::{
    FLAG_CLOSED, FLAG_PASSWORD, GameDescription, Plugin, PluginList,
};
use mandrake_net::game_kind::GameKind;
use mandrake_net::lobby::{ChatTo, code};
use mandrake_net::ours::is_bot_record;
use mandrake_net::player_data::{JoinRequest, PlayerData};
use mandrake_rec::writer::NewGameData;
use mandrake_session::net_game::{log_host_event, machine_ticks};
use mandrake_sim::Simulation;
use mandrake_tag::{TagArchive, engine_tag_files};
use tracing::{info, warn};

pub use mandrake_bot::myth2::{
    start_sim, start_sim_as, start_sim_as_with_m3, start_sim_with, start_sim_with_m3,
};

use crate::autohost;
use crate::config::{Config, resolve_m3_plugin_list, resolve_myth2_plugin_list};
use crate::control::{self, Command, Control};
use crate::lobby::{lobby_chat, parse_bot_chat_command};
use crate::metaserver_host::DedicatedMetaserver;
use crate::owner::{Owner, Policy, PolicyKind};

pub(crate) const INITIAL_METASERVER_LOGIN_WAIT: Duration = Duration::from_secs(2);

pub(crate) const COLORS: [u16; 8] = [0; 8];
pub(crate) const POSTGAME: Duration = Duration::from_secs(2);
pub(crate) const OWNER_POSTGAME: Duration = Duration::from_secs(30 * 60);
pub const AUTOHOST_RESTART: Duration = Duration::from_secs(30);
pub(crate) const AUTOHOST_RESTART_LINE: &[u8] = b"Game will restart in 30 seconds.";
pub(crate) const ENDI_LINE_DELAY: Duration = Duration::from_millis(250);
pub(crate) const AUTOHOST_LINE_WAIT: Duration = Duration::from_millis(500);
pub(crate) const FORCED_RESTART: i16 = 3;
pub(crate) const FRAME: Duration = Duration::from_micros(4167);
pub(crate) const LOBBY_POLL: Duration = Duration::from_millis(5);
pub(crate) const POSTGAME_POLL: Duration = Duration::from_millis(10);
pub(crate) const PASSWORD_MAX: usize = 31;
pub(crate) const LATENCY_LOG: Duration = Duration::from_secs(10);
pub(crate) const STOP_END_WAIT: Duration = Duration::from_millis(500);
pub(crate) const STOP_FORCED_END_WAIT: Duration = Duration::from_secs(5);
pub(crate) const STOP_FORCED_END_KIND: i16 = 2;

pub struct Server {
    pub config: Config,
    pub game_dir: PathBuf,
    pub description: GameDescription,
    pub games: u32,
    pub stop_at_tick: Option<u32>,
    pub max_games: Option<u32>,
    pub autohost_restart: Duration,
    pub ownerless: bool,
    pub(crate) table: Vec<mandrake_rec::header::MonsterInitializer>,
    pub(crate) tfl_sync_counter: i32,
    pub(crate) tfl_survivors: Vec<mandrake_tfl_sim::MonsterInitializer>,
    pub(crate) last_players: Vec<i16>,
    pub(crate) m3_foundation_checksum: u32,
    pub(crate) m3_sync_counter: i32,
    pub(crate) m3_veterans: Vec<mandrake_rec::m3::M3MonsterInitializer>,
    pub m3_in_m2_catalog: Option<Arc<M3MapsetCatalog>>,
    pub metaserver: Option<DedicatedMetaserver>,
    pub film_prefix: Option<String>,
    pub room_signal: Option<Arc<RoomSignal>>,
    pub room_invite: Option<RoomInviteInfo>,
    pub bot_difficulty: crate::bot::BotDifficulty,
    pub(crate) bot_fill_max: bool,
    /// The program that owns the game in place of a player.
    pub control: Option<Control>,
    pub(crate) peer_hash_cache: mandrake_net::plugin_transfer::HostPluginHashCache,
    pub(crate) rotation_index: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RoomInviteInfo {
    pub room: String,
    pub public_host: Option<String>,
}

impl RoomInviteInfo {
    pub fn chat_line(&self) -> String {
        format_room_invite_chat(&self.room, self.public_host.as_deref())
    }
}

pub fn format_room_invite_chat(room: &str, public_host: Option<&str>) -> String {
    match public_host.map(str::trim).filter(|h| !h.is_empty()) {
        Some(host) => format!("Room \"{room}\" - invite friends: https://{host}/join/{room}"),
        None => format!("Room \"{room}\" - share room code \"{room}\" (/join/{room})"),
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RoomPluginRef {
    pub name: String,
    pub checksum: u32,
}

#[derive(Debug, Default)]
pub struct RoomSignal {
    pub stop: AtomicBool,
    pub ready: AtomicBool,
    pub active_players: AtomicUsize,
    pub bound_port: AtomicU16,
    pub max_players: AtomicU16,
    pub exited: AtomicBool,
    pub active_plugins: std::sync::Mutex<Vec<RoomPluginRef>>,
}

pub(crate) enum Next {
    Leave,
    Lobby {
        endpoint: Endpoint,
        vets: Vec<u8>,
        start_now: bool,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GameResult {
    pub film: Option<PathBuf>,
    pub end_tick: u32,
    pub out_of_sync: usize,
    pub owner_left: bool,
    pub stopped: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Hosted {
    pub games: Vec<GameResult>,
    pub timed_out: bool,
    pub refused: Vec<String>,
}

pub(crate) enum LobbyEnd {
    Start(NewGameData, Option<Box<Simulation>>),
    StartTfl(mandrake_rec::tfl::TflNewGame),
    StartM3(Box<mandrake_rec::m3::M3RecordingHeader>),
    TimedOut,
    OwnerLeft,
    Shutdown,
    Refused(String),
}

#[derive(Default)]
pub(crate) struct LobbyCarry {
    pub(crate) vets: Option<Vec<u8>>,
    pub(crate) start_now: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum PlayPhase {
    Active,
    ForcedEnding,
    Barrier { deserted: bool },
}

impl GameResult {
    pub(crate) fn refused(why: String) -> GameResult {
        GameResult {
            film: None,
            end_tick: 0,
            out_of_sync: 0,
            owner_left: false,
            stopped: Some(why),
        }
    }
}

impl Server {
    pub fn new(config: Config) -> anyhow::Result<Server> {
        let game_dir = config.game_dir()?;
        Self::new_with_prepared_dir(config, game_dir)
    }

    pub fn new_with_prepared_dir(mut config: Config, game_dir: PathBuf) -> anyhow::Result<Server> {
        let mut description = config.description()?;
        let mut m3_foundation_checksum = 0;
        let mut m3_in_m2_catalog: Option<Arc<M3MapsetCatalog>> = None;
        match config.kind {
            GameKind::Tfl => {
                config.tfl_data_words = mandrake_net::tfl::film_checksums(&description);
                let name = crate::tfl_game::check_description_with_name(
                    &game_dir,
                    config.tfl_data_words,
                    &description,
                )
                .map_err(|e| anyhow!("[game]: {e} ({})", game_dir.display()))?;
                description.map_name = name;
            }
            GameKind::Myth2 => {
                let has_configured_map =
                    config.game.map.is_some() || !config.game.rotation.is_empty();
                if config.game.description_file.is_none()
                    && has_configured_map
                    && description.plugins.0.len() <= 1
                    && !description
                        .plugins
                        .0
                        .iter()
                        .any(mandrake_session::m3_in_m2::is_m3_virtual_net_plugin)
                    && crate::owner::check_description_with_name(&game_dir, &description).is_err()
                {
                    let mesh = FourCC::new(description.parameters.mesh);
                    let files =
                        engine_tag_files(&game_dir, &[mandrake_session::catalog::DEFAULT_MAPS]);
                    if files.missing_plugins.is_empty()
                        && let Some(path) = files.paths.last()
                        && let Ok(file) = std::fs::File::open(path)
                        && let Ok(archive) = TagArchive::from_reader(Box::new(file))
                        && archive
                            .find_tag_by_id(FourCC::new(*b"mesh"), mesh)
                            .is_some()
                    {
                        let header = archive.header();
                        let plugin_name = mandrake_tag::tag_files::plugin_name(path)
                            .map(|n| mandrake_rec::mac_roman::encode(&n))
                            .unwrap_or_else(|| {
                                mandrake_session::catalog::DEFAULT_MAPS.as_bytes().to_vec()
                            });
                        let default_maps_plugin = mandrake_net::game_description::Plugin {
                            checksum: u32::from_be_bytes(header.checksum),
                            name: plugin_name,
                            url: mandrake_net::player_data::until_nul(&header.description).to_vec(),
                        };
                        description.plugins =
                            mandrake_net::game_description::PluginList::for_entry_point(
                                Some(mandrake_common::game_options::GAMEPLAY_1_8_5 as i16),
                                &[default_maps_plugin],
                            );
                        description.parameters.plugin_count = description.plugins.0.len() as u16;
                    }
                }
                if config.experimental_m3_maps {
                    let mut sources = mandrake_m3_in_m2::discover_m3_assets_with_dirs(
                        Some(&config.m3_assets_dir),
                        Some(&config.m3_maps_dir),
                        config.myth3_data.as_deref(),
                    );
                    if config.myth3_data.is_none()
                        && sources.base.is_none()
                        && let Some(env_dir) = std::env::var_os("MYTH3_DATA_DIR")
                        && !env_dir.is_empty()
                    {
                        let env_path = PathBuf::from(env_dir);
                        sources = mandrake_m3_in_m2::discover_m3_assets_with_dirs(
                            Some(&config.m3_assets_dir),
                            Some(&config.m3_maps_dir),
                            Some(&env_path),
                        );
                    }
                    let catalog = M3MapsetCatalog::build(sources)
                        .map_err(|e| anyhow!("Myth III map catalog: {e}"))?;
                    info!(
                        "server: experimental Myth III maps enabled ({} mapset(s) indexed)",
                        catalog.mapsets.len()
                    );
                    if config.game.description_file.is_none()
                        && has_configured_map
                        && !description
                            .plugins
                            .0
                            .iter()
                            .any(mandrake_session::m3_in_m2::is_m3_virtual_net_plugin)
                        && crate::owner::check_description_with_name(&game_dir, &description)
                            .is_err()
                    {
                        let mesh = FourCC::new(description.parameters.mesh);
                        if let Some((mapset, map_entry)) = catalog
                            .mapsets
                            .iter()
                            .find_map(|ms| ms.maps.iter().find(|m| m.id == mesh).map(|m| (ms, m)))
                        {
                            description.map_name = mandrake_rec::mac_roman::encode(&map_entry.name);
                            let virtual_plugin =
                                mandrake_session::m3_in_m2::virtual_plugin_for_mapset(mapset);
                            description.plugins =
                                mandrake_net::game_description::PluginList::for_entry_point(
                                    Some(mandrake_common::game_options::GAMEPLAY_1_8_5 as i16),
                                    &[virtual_plugin],
                                );
                            description.parameters.plugin_count =
                                description.plugins.0.len() as u16;
                        }
                    }
                    m3_in_m2_catalog = Some(Arc::new(catalog));
                }
                let checksum =
                    mandrake_tag::tagset::foundation_checksum_with_metaserver(&game_dir, None)
                        .ok()
                        .flatten()
                        .unwrap_or(0);
                if config.game.description_file.is_none() || description.foundation_checksum == 0 {
                    description.foundation_checksum = checksum;
                }
                let name = crate::owner::check_description_with_name_and_m3(
                    &game_dir,
                    &description,
                    m3_in_m2_catalog.as_deref(),
                )
                .map_err(|e| anyhow!("[game]: {e} ({})", game_dir.display()))?;
                if !name.is_empty() && (has_configured_map || description.map_name.is_empty()) {
                    description.map_name = name;
                }
            }
            GameKind::Myth3 => {
                let checksum = mandrake_session::m3::m3_dir_foundation_checksum(&game_dir);
                if config.game.description_file.is_none() {
                    description.foundation_checksum = checksum;
                }
                let name =
                    crate::m3_game::check_description_with_name(&game_dir, checksum, &description)
                        .map_err(|e| anyhow!("[game]: {e} ({})", game_dir.display()))?;
                description.map_name = name;
                m3_foundation_checksum = checksum;
            }
        }
        std::fs::create_dir_all(&config.films_dir)
            .with_context(|| format!("films_dir {}", config.films_dir.display()))?;
        let metaserver = config
            .metaserver
            .clone()
            .map(|meta_cfg| DedicatedMetaserver::new(meta_cfg, &config.name, config.kind));
        Ok(Server {
            config,
            game_dir,
            description,
            games: 0,
            stop_at_tick: None,
            max_games: None,
            autohost_restart: AUTOHOST_RESTART,
            ownerless: false,
            table: Vec::new(),
            tfl_sync_counter: 0,
            tfl_survivors: Vec::new(),
            last_players: Vec::new(),
            m3_foundation_checksum,
            m3_sync_counter: 0,
            m3_veterans: Vec::new(),
            m3_in_m2_catalog,
            metaserver,
            film_prefix: None,
            room_signal: None,
            room_invite: None,
            bot_difficulty: crate::bot::BotDifficulty::Normal,
            bot_fill_max: false,
            control: None,
            peer_hash_cache: mandrake_net::plugin_transfer::HostPluginHashCache::default(),
            rotation_index: 0,
        })
    }

    #[cfg(test)]
    pub(crate) fn new_with_prepared_dir_for_test(config: Config) -> Server {
        let game_dir = config.data_dir.clone();
        let description = config.description().expect("test config description");
        Server {
            config,
            game_dir,
            description,
            games: 0,
            stop_at_tick: None,
            max_games: None,
            autohost_restart: AUTOHOST_RESTART,
            ownerless: false,
            table: Vec::new(),
            tfl_sync_counter: 0,
            tfl_survivors: Vec::new(),
            last_players: Vec::new(),
            m3_foundation_checksum: 0,
            m3_sync_counter: 0,
            m3_veterans: Vec::new(),
            m3_in_m2_catalog: None,
            metaserver: None,
            film_prefix: None,
            room_signal: None,
            room_invite: None,
            bot_difficulty: crate::bot::BotDifficulty::Normal,
            bot_fill_max: false,
            control: None,
            peer_hash_cache: mandrake_net::plugin_transfer::HostPluginHashCache::default(),
            rotation_index: 0,
        }
    }

    pub(crate) fn update_room_players(&self, endpoint: &Endpoint) {
        if let Some(signal) = &self.room_signal {
            let count = human_player_count(endpoint);
            signal.active_players.store(count, Ordering::Release);
        }
    }

    pub(crate) fn sync_host_plugins(&self, endpoint: &Endpoint, description: &GameDescription) {
        let max_bytes = self.config.plugins.max_download_bytes();
        endpoint.set_peer_plugin_config(mandrake_net::plugin_transfer::PeerPluginServerConfig {
            allow_peer_uploads: self.config.plugins.allow_peer_uploads,
            max_plugin_bytes: max_bytes,
            ..mandrake_net::plugin_transfer::PeerPluginServerConfig::default()
        });
        let mut room_refs = Vec::new();
        let mut peer_shared = Vec::new();
        let offered = self.config.plugins.offered_plugins.as_deref();
        let mut active_list = description.plugins.clone();
        active_list.remove_gameplay_versions();
        for p in &active_list.0 {
            if p.checksum == 0
                || p.checksum == u32::MAX
                || mandrake_session::net::is_built_in_plugin_name(p.checksum, &p.name)
            {
                continue;
            }
            let raw_name =
                mandrake_rec::mac_roman::decode(mandrake_net::player_data::until_nul(&p.name));
            let Ok(clean_name) =
                mandrake_common::plugin_registry::sanitize_peer_plugin_filename(&raw_name)
            else {
                continue;
            };
            if let Some(allow) = offered
                && !allow.iter().any(|a| a.eq_ignore_ascii_case(&clean_name))
            {
                continue;
            }
            room_refs.push(RoomPluginRef {
                name: clean_name.clone(),
                checksum: p.checksum,
            });
            if self.config.plugins.allow_peer_uploads
                && !mandrake_session::m3_in_m2::is_m3_virtual_net_plugin(p)
                && self.config.kind == GameKind::Myth2
            {
                let files = engine_tag_files(&self.game_dir, &[clean_name.as_str()]);
                if files.missing_plugins.is_empty()
                    && let Some(path) = files.paths.last()
                    && let Ok(file) = std::fs::File::open(path)
                    && mandrake_tag::plugin_catalog::verify_myth2_plugin_reader(
                        Box::new(file),
                        &clean_name,
                        Some(p.checksum),
                        max_bytes,
                    )
                    .is_ok()
                    && let Ok(shared) = self.peer_hash_cache.load_shared_plugin(
                        clean_name,
                        p.checksum,
                        path.clone(),
                        max_bytes,
                    )
                {
                    peer_shared.push(shared);
                }
            }
        }
        if let Some(signal) = &self.room_signal {
            *signal
                .active_plugins
                .lock()
                .unwrap_or_else(|e| e.into_inner()) = room_refs;
        }
        endpoint.set_peer_shared_plugins(peer_shared);
    }

    pub(crate) fn room_should_stop(&self) -> bool {
        self.room_signal
            .as_ref()
            .is_some_and(|signal| signal.stop.load(Ordering::Acquire))
    }

    pub(crate) fn film_name(&self) -> String {
        match &self.film_prefix {
            Some(prefix) => format!("Server Game {prefix} {}", self.games),
            None => format!("Server Game {}", self.games),
        }
    }

    pub(crate) fn policy(&self) -> Policy {
        Policy {
            password: self.config.game.password.as_bytes().to_vec(),
            max_players: self.description.parameters.max_players,
            kind: match self.config.kind {
                GameKind::Myth2 => PolicyKind::Myth2,
                GameKind::Tfl => PolicyKind::Tfl(self.config.tfl_data_words),
                GameKind::Myth3 => PolicyKind::Myth3(self.m3_foundation_checksum),
            },
            m3_in_m2_catalog: self.m3_in_m2_catalog.clone(),
        }
    }

    pub(crate) fn options(&self) -> HostOptions {
        let name = self.config.name.as_bytes();
        let mut player = PlayerData::new(name, name, COLORS);
        player.field_22 = mandrake_net::ours::SERVER_MARK;
        match self.config.kind {
            GameKind::Tfl => {
                player.version = mandrake_net::player_data::TFL_PLAYER_VERSION;
            }
            GameKind::Myth3 => {
                player.version = mandrake_net::player_data::M3_PLAYER_VERSION;
                player.build = mandrake_net::player_data::M3_BUILD_NUMBER;
            }
            GameKind::Myth2 => {}
        }
        if let Some(meta) = &self.metaserver {
            player.metaserver = 1;
            player.metaserver_id = meta.user_id().unwrap_or(0) as i32;
        }
        HostOptions {
            player: JoinRequest {
                name: name.to_vec(),
                password: Vec::new(),
                player,
            },
            password: self.config.game.password.as_bytes().to_vec(),
            description: self.description.clone(),
        }
    }

    pub fn host_one(
        &mut self,
        addr: SocketAddr,
        lobby_timeout: Option<Duration>,
    ) -> anyhow::Result<Hosted> {
        let clock = Instant::now();
        if let Some(meta) = &mut self.metaserver {
            meta.wait_initial_login(INITIAL_METASERVER_LOGIN_WAIT);
        }
        let mode = if self.config.kind == GameKind::Tfl {
            HostMode::tfl(self.config.tfl_wire)
        } else if self.metaserver.is_some() {
            HostMode::METASERVER.with_kind(self.config.kind)
        } else {
            HostMode::LAN.with_kind(self.config.kind)
        };
        let mut endpoint = Endpoint::host_at_with_mode(addr, self.options(), mode, 0)
            .map_err(|e| anyhow!("listening on {addr}: {e}"))?;
        anyhow::ensure!(
            endpoint.as_host().is_some_and(|h| h.is_dedicated()),
            "the host isn't a dedicated server's"
        );
        let d = &self.description;
        info!(
            "lobby: listening on {:?}: \"{}\", map {:?}, type {}, time limit {}, at most {} players",
            endpoint.listen_addr(),
            String::from_utf8_lossy(&d.game_name),
            String::from_utf8_lossy(&d.parameters.mesh),
            d.parameters.game_type,
            d.parameters.time_limit,
            d.parameters.max_players
        );
        let options = d.parameters.options;
        let own = endpoint.joiner().local_record().flags;
        info!("lobby: the server is player 0, record flags {own:#x}, game options {options:#x}");
        let mut owner = Owner::default();
        let mut hosted = Hosted::default();
        let mut carry = LobbyCarry::default();
        let bound_port = endpoint.listen_addr().map_or(addr.port(), |a| a.port());
        if let Some(signal) = &self.room_signal {
            signal.bound_port.store(bound_port, Ordering::Release);
            signal.max_players.store(
                u16::try_from(d.parameters.max_players.max(0)).unwrap_or(16),
                Ordering::Release,
            );
            signal
                .active_players
                .store(human_player_count(&endpoint), Ordering::Release);
            signal.ready.store(true, Ordering::Release);
        }
        let init_policy = self.policy();
        if let Some(meta) = &mut self.metaserver {
            let port = meta.advertised_port(bound_port);
            let (desc, locked) =
                metaserver_game_snapshot(endpoint.as_host().expect("a host"), &owner, &init_policy);
            meta.on_lobby_open(port, desc, locked);
        }
        loop {
            let end = self.lobby(
                &mut endpoint,
                clock,
                lobby_timeout,
                &mut owner,
                &carry,
                &mut hosted.refused,
            )?;
            let (game, preloaded) = match end {
                LobbyEnd::Start(game, sim) => (game, sim),
                LobbyEnd::StartTfl(game) => {
                    let start_policy = self.policy();
                    let lobby_players: Vec<PlayerData> = endpoint
                        .as_host()
                        .expect("a host")
                        .topology()
                        .joined()
                        .map(|p| p.data.clone())
                        .collect();
                    if let Some(meta) = &mut self.metaserver {
                        let host = endpoint.as_host().expect("a host");
                        let (desc, locked) = metaserver_game_snapshot(host, &owner, &start_policy);
                        let player_ids = metaserver_player_ids(host);
                        meta.on_game_start(desc, locked, player_ids);
                    }
                    self.games += 1;
                    let (result, next) =
                        self.play_tfl(endpoint, clock, game, lobby_players, &mut owner)?;
                    hosted.games.push(result);
                    match next {
                        Next::Lobby {
                            endpoint: e,
                            start_now: now,
                            ..
                        } => {
                            endpoint = e;
                            if !now
                                && owner.id().is_none()
                                && self.control.is_none()
                                && !self.config.game.rotation.is_empty()
                            {
                                self.auto_advance_rotation(&mut endpoint);
                                let rotated_desc = endpoint
                                    .as_host()
                                    .expect("a host")
                                    .lobby()
                                    .description()
                                    .clone();
                                self.sync_host_plugins(&endpoint, &rotated_desc);
                            }
                            let lobby_policy = self.policy();
                            if let Some(meta) = &mut self.metaserver {
                                let (desc, locked) = metaserver_game_snapshot(
                                    endpoint.as_host().expect("a host"),
                                    &owner,
                                    &lobby_policy,
                                );
                                meta.on_return_to_lobby(desc, locked);
                            }
                            carry = LobbyCarry {
                                vets: Some(Vec::new()),
                                start_now: false,
                            };
                            continue;
                        }
                        Next::Leave => {
                            if let Some(meta) = &mut self.metaserver {
                                meta.on_lobby_close();
                            }
                            return Ok(hosted);
                        }
                    }
                }
                LobbyEnd::StartM3(game) => {
                    let start_policy = self.policy();
                    let lobby_players: Vec<PlayerData> = endpoint
                        .as_host()
                        .expect("a host")
                        .topology()
                        .joined()
                        .map(|p| p.data.clone())
                        .collect();
                    if let Some(meta) = &mut self.metaserver {
                        let host = endpoint.as_host().expect("a host");
                        let (desc, locked) = metaserver_game_snapshot(host, &owner, &start_policy);
                        let player_ids = metaserver_player_ids(host);
                        meta.on_game_start(desc, locked, player_ids);
                    }
                    self.games += 1;
                    let (result, next) =
                        self.play_m3(endpoint, clock, *game, lobby_players, &mut owner)?;
                    hosted.games.push(result);
                    match next {
                        Next::Lobby {
                            endpoint: e,
                            vets: v,
                            start_now: now,
                        } => {
                            endpoint = e;
                            if !now
                                && owner.id().is_none()
                                && self.control.is_none()
                                && !self.config.game.rotation.is_empty()
                            {
                                self.auto_advance_rotation(&mut endpoint);
                                let rotated_desc = endpoint
                                    .as_host()
                                    .expect("a host")
                                    .lobby()
                                    .description()
                                    .clone();
                                self.sync_host_plugins(&endpoint, &rotated_desc);
                            }
                            let lobby_policy = self.policy();
                            if let Some(meta) = &mut self.metaserver {
                                let (desc, locked) = metaserver_game_snapshot(
                                    endpoint.as_host().expect("a host"),
                                    &owner,
                                    &lobby_policy,
                                );
                                meta.on_return_to_lobby(desc, locked);
                            }
                            carry = LobbyCarry {
                                vets: Some(v),
                                start_now: now,
                            };
                            continue;
                        }
                        Next::Leave => {
                            if let Some(meta) = &mut self.metaserver {
                                meta.on_lobby_close();
                            }
                            return Ok(hosted);
                        }
                    }
                }
                LobbyEnd::TimedOut => {
                    info!("lobby: no start in {lobby_timeout:?}");
                    hosted.timed_out = true;
                    if let Some(meta) = &mut self.metaserver {
                        meta.on_lobby_close();
                    }
                    endpoint.leave();
                    return Ok(hosted);
                }
                LobbyEnd::OwnerLeft => {
                    info!("lobby: the owner left: the game ends for everyone");
                    if let Some(meta) = &mut self.metaserver {
                        meta.on_lobby_close();
                    }
                    endpoint.leave();
                    return Ok(hosted);
                }
                LobbyEnd::Shutdown => {
                    info!("lobby: room stopped by manager");
                    if let Some(meta) = &mut self.metaserver {
                        meta.on_lobby_close();
                    }
                    endpoint.leave();
                    return Ok(hosted);
                }
                LobbyEnd::Refused(why) => {
                    if let Some(meta) = &mut self.metaserver {
                        meta.on_lobby_close();
                    }
                    endpoint.leave();
                    hosted.games.push(GameResult::refused(why));
                    return Ok(hosted);
                }
            };
            let start_policy = self.policy();
            if let Some(meta) = &mut self.metaserver {
                let host = endpoint.as_host().expect("a host");
                let (desc, locked) = metaserver_game_snapshot(host, &owner, &start_policy);
                let player_ids = metaserver_player_ids(host);
                meta.on_game_start(desc, locked, player_ids);
            }
            self.games += 1;
            let (result, next) = self.play(endpoint, clock, game, preloaded, &mut owner)?;
            hosted.games.push(result);
            match next {
                Next::Lobby {
                    endpoint: e,
                    vets: v,
                    start_now: now,
                } => {
                    endpoint = e;
                    if !now
                        && owner.id().is_none()
                        && self.control.is_none()
                        && !self.config.game.rotation.is_empty()
                    {
                        self.auto_advance_rotation(&mut endpoint);
                        let rotated_desc = endpoint
                            .as_host()
                            .expect("a host")
                            .lobby()
                            .description()
                            .clone();
                        self.sync_host_plugins(&endpoint, &rotated_desc);
                    }
                    let lobby_policy = self.policy();
                    if let Some(meta) = &mut self.metaserver {
                        let (desc, locked) = metaserver_game_snapshot(
                            endpoint.as_host().expect("a host"),
                            &owner,
                            &lobby_policy,
                        );
                        meta.on_return_to_lobby(desc, locked);
                    }
                    carry = LobbyCarry {
                        vets: Some(v),
                        start_now: now,
                    };
                }
                Next::Leave => {
                    if let Some(meta) = &mut self.metaserver {
                        meta.on_lobby_close();
                    }
                    return Ok(hosted);
                }
            }
        }
    }

    pub(crate) fn set_password_flag(&mut self) {
        if self.config.game.password.is_empty() {
            self.description.flags &= !FLAG_PASSWORD;
        } else {
            self.description.flags |= FLAG_PASSWORD;
        }
    }

    pub(crate) fn record_last_players(&mut self, endpoint: &Endpoint) {
        self.last_players = endpoint
            .as_host()
            .map(|h| {
                h.topology()
                    .joined()
                    .filter(|p| p.id != 0)
                    .map(|p| p.id as i16)
                    .collect()
            })
            .unwrap_or_default();
    }

    pub(crate) fn prepare_start_veterans(
        &self,
        host: &mut mandrake_net::endpoint::Host,
        vets: &Option<Vec<u8>>,
    ) {
        let cooperative = host.lobby().description().parameters.options & COOPERATIVE != 0;
        let roster_sensitive = self.config.kind == GameKind::Tfl || !cooperative;
        let mut after_game = vets.is_some();
        let mut carried_vets = vets.clone();
        if after_game && roster_sensitive {
            let mut now: Vec<i16> = host
                .topology()
                .joined()
                .filter(|p| p.id != 0)
                .map(|p| p.id as i16)
                .collect();
            let mut last = self.last_players.clone();
            now.sort_unstable();
            last.sort_unstable();
            if now != last {
                info!(
                    "lobby: the players aren't the last game's ({last:?}, now {now:?}): no veterans"
                );
                after_game = false;
                carried_vets = None;
            }
        }
        host.set_after_game(after_game);
        host.set_vets(carried_vets);
    }

    pub(crate) fn start_loaded(
        &self,
        host: &mut mandrake_net::endpoint::Host,
        vets: &Option<Vec<u8>>,
    ) -> Result<Option<(NewGameData, Box<Simulation>)>, String> {
        self.prepare_start_veterans(host, vets);
        let ticks = machine_ticks(
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default(),
        );
        if self.config.kind == GameKind::Tfl {
            crate::tfl_game::check_description(
                &self.game_dir,
                self.config.tfl_data_words,
                host.lobby().description(),
            )?;
            host.start(ticks);
            return Ok(None);
        }
        if self.config.kind == GameKind::Myth3 {
            crate::m3_game::check_description(
                &self.game_dir,
                self.m3_foundation_checksum,
                host.lobby().description(),
            )?;
            match host.m3_start_preview(ticks) {
                Some(Ok(_)) => {}
                other => {
                    return Err(format!(
                        "no Myth III new-game data for the start: {other:?}"
                    ));
                }
            }
            host.start(ticks);
            return Ok(None);
        }
        let game = match host.start_preview(ticks) {
            Some(Ok(g)) => g,
            other => return Err(format!("no new-game data for the start: {other:?}")),
        };
        let header = mandrake_net::client::film(game.clone(), &[], 0, b"Network Game");
        let loading = Instant::now();
        let options = host.lobby().description().parameters.options;
        let carry_vets = (options & CARRY_VETERANS) != 0 && (options & VETERANS) != 0;
        let carried: &[mandrake_rec::header::MonsterInitializer] =
            if carry_vets { &self.table } else { &[] };
        let sim = start_sim_with_m3(
            &header,
            &self.game_dir,
            carried,
            self.m3_in_m2_catalog.as_deref(),
        )
        .map_err(|e| format!("{e:#}"))?;
        info!(
            "lobby: the map is loaded in {} ms, before the Start",
            loading.elapsed().as_millis()
        );
        host.start(ticks);
        Ok(Some((game, Box::new(sim))))
    }

    pub(crate) fn save_film(
        &self,
        ext: &str,
        data: &[u8],
        end_tick: u32,
        commands: usize,
    ) -> Option<PathBuf> {
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_secs());
        let file_name = match &self.film_prefix {
            Some(prefix) => format!("{prefix}-{:03}-{stamp}.{ext}", self.games),
            None => format!("{:03}-{stamp}.{ext}", self.games),
        };
        let path = self.config.films_dir.join(file_name);
        match mandrake_common::desktop::write_replacing(&path, data) {
            Ok(()) => {
                info!(
                    "game: the film ends at tick {end_tick} with {commands} commands: {}",
                    path.display()
                );
                Some(path)
            }
            Err(e) => {
                warn!("game: could not write film {}: {e}", path.display());
                None
            }
        }
    }

    pub(crate) fn check_lobby_description(&self, d: &GameDescription) -> Result<Vec<u8>, String> {
        match self.config.kind {
            GameKind::Myth2 => crate::owner::check_description_with_name_and_m3(
                &self.game_dir,
                d,
                self.m3_in_m2_catalog.as_deref(),
            ),
            GameKind::Tfl => crate::tfl_game::check_description_with_name(
                &self.game_dir,
                self.config.tfl_data_words,
                d,
            ),
            GameKind::Myth3 => crate::m3_game::check_description_with_name(
                &self.game_dir,
                self.m3_foundation_checksum,
                d,
            ),
        }
    }

    pub(crate) fn resolve_plugins_for_target_map(
        &self,
        explicit_plugins: Option<&[String]>,
        d: &mut GameDescription,
    ) -> Result<(), String> {
        let plugins_dir = self.config.effective_plugins_dir();
        let target_mesh = FourCC::new(d.parameters.mesh);
        match self.config.kind {
            GameKind::Myth2 => {
                if let Some(names) = explicit_plugins {
                    let list = resolve_myth2_plugin_list(&plugins_dir, names)
                        .map_err(|e| e.to_string())?;
                    d.plugins = list;
                    d.parameters.plugin_count = d.plugins.0.len() as u16;
                    return Ok(());
                }
                let base_list = if self.config.game.plugins.is_empty() {
                    mandrake_session::net::plugins_for_map(&[])
                } else {
                    resolve_myth2_plugin_list(&plugins_dir, &self.config.game.plugins)
                        .map_err(|e| e.to_string())?
                };
                d.plugins = base_list;
                d.parameters.plugin_count = d.plugins.0.len() as u16;
                if crate::owner::check_description_with_name(&self.game_dir, d).is_ok() {
                    return Ok(());
                }
                let files =
                    engine_tag_files(&self.game_dir, &[mandrake_session::catalog::DEFAULT_MAPS]);
                if files.missing_plugins.is_empty()
                    && let Some(path) = files.paths.last()
                    && let Ok(file) = std::fs::File::open(path)
                    && let Ok(archive) = TagArchive::from_reader(Box::new(file))
                    && archive
                        .find_tag_by_id(FourCC::new(*b"mesh"), target_mesh)
                        .is_some()
                {
                    let header = archive.header();
                    let plugin_name = mandrake_tag::tag_files::plugin_name(path)
                        .map(|n| mandrake_rec::mac_roman::encode(&n))
                        .unwrap_or_else(|| {
                            mandrake_session::catalog::DEFAULT_MAPS.as_bytes().to_vec()
                        });
                    let default_maps_plugin = Plugin {
                        checksum: u32::from_be_bytes(header.checksum),
                        name: plugin_name,
                        url: mandrake_net::player_data::until_nul(&header.description).to_vec(),
                    };
                    let mut extra: Vec<Plugin> = d
                        .plugins
                        .0
                        .iter()
                        .filter(|p| !p.name.is_empty() && p.checksum != u32::MAX)
                        .cloned()
                        .collect();
                    extra.push(default_maps_plugin);
                    d.plugins = PluginList::for_entry_point(
                        Some(mandrake_common::game_options::GAMEPLAY_1_8_5 as i16),
                        &extra,
                    );
                    d.parameters.plugin_count = d.plugins.0.len() as u16;
                    if crate::owner::check_description_with_name(&self.game_dir, d).is_ok() {
                        return Ok(());
                    }
                }
                if let Some(catalog) = self.m3_in_m2_catalog.as_deref()
                    && let Some(mapset) = catalog
                        .mapsets
                        .iter()
                        .find(|ms| ms.maps.iter().any(|m| m.id == target_mesh))
                {
                    let virtual_plugin =
                        mandrake_session::m3_in_m2::virtual_plugin_for_mapset(mapset);
                    let mut extra: Vec<Plugin> = d
                        .plugins
                        .0
                        .iter()
                        .filter(|p| !p.name.is_empty() && p.checksum != u32::MAX)
                        .cloned()
                        .collect();
                    extra.push(virtual_plugin);
                    d.plugins = PluginList::for_entry_point(
                        Some(mandrake_common::game_options::GAMEPLAY_1_8_5 as i16),
                        &extra,
                    );
                    d.parameters.plugin_count = d.plugins.0.len() as u16;
                }
                Ok(())
            }
            GameKind::Tfl => {
                if let Some(names) = explicit_plugins {
                    if names.len() > 1 {
                        return Err(
                            "TFL supports at most 1 external plugin per map rotation entry"
                                .to_owned(),
                        );
                    }
                    let plugin = match names.first() {
                        Some(spec) => Some(
                            crate::config::find_tfl_plugin(&self.game_dir, spec).ok_or_else(
                                || format!("the TFL plugin {spec:?} isn't on the server"),
                            )?,
                        ),
                        None => None,
                    };
                    let words = mandrake_tag::tag_files::tfl_data_checksums(
                        &self.game_dir,
                        plugin.as_ref().map(|p| p.checksum),
                    )
                    .unwrap_or_else(|_| {
                        [
                            self.config.tfl_data_words[0],
                            plugin.map_or(mandrake_tag::tag_files::TFL_NO_PLUGIN_CHECKSUM, |p| {
                                p.checksum
                            }),
                        ]
                    });
                    d.foundation_checksum = !words[0];
                    d.field_230 = words[1];
                    return Ok(());
                }
                d.foundation_checksum = !self.config.tfl_data_words[0];
                d.field_230 = self.config.tfl_data_words[1];
                if crate::tfl_game::check_description_with_name(
                    &self.game_dir,
                    self.config.tfl_data_words,
                    d,
                )
                .is_ok()
                {
                    return Ok(());
                }
                for cand in mandrake_tag::tag_files::tfl_external_plugins(&self.game_dir) {
                    if crate::tfl_game::mesh_name_with_plugin(
                        &self.game_dir,
                        Some(&cand.path),
                        target_mesh,
                    )
                    .is_some()
                    {
                        d.field_230 = cand.checksum;
                        break;
                    }
                }
                Ok(())
            }
            GameKind::Myth3 => {
                if let Some(names) = explicit_plugins {
                    let list =
                        resolve_m3_plugin_list(&plugins_dir, names).map_err(|e| e.to_string())?;
                    d.plugins = list;
                    d.parameters.plugin_count = d.plugins.0.len() as u16;
                    return Ok(());
                }
                if crate::m3_game::check_description_with_name(
                    &self.game_dir,
                    self.m3_foundation_checksum,
                    d,
                )
                .is_ok()
                {
                    return Ok(());
                }
                d.plugins = PluginList::default();
                d.parameters.plugin_count = 0;
                if crate::m3_game::check_description_with_name(
                    &self.game_dir,
                    self.m3_foundation_checksum,
                    d,
                )
                .is_ok()
                {
                    return Ok(());
                }
                let vfs = mandrake_common::game_vfs();
                for plugin in mandrake_tag::m3::m3_installed_plugins(&self.game_dir) {
                    let has_mesh = plugin.entry_tags.iter().any(|e| e.tag_id == target_mesh)
                        || TagArchive::open(vfs, &plugin.path.to_string_lossy())
                            .ok()
                            .is_some_and(|a| {
                                a.find_tag_by_id(FourCC::new(*b"mesh"), target_mesh)
                                    .is_some()
                            });
                    if has_mesh {
                        d.plugins = PluginList(vec![Plugin {
                            checksum: u32::from_be_bytes(plugin.header.checksum),
                            name: plugin.file_name.into_bytes(),
                            url: Vec::new(),
                        }]);
                        d.parameters.plugin_count = 1;
                        break;
                    }
                }
                Ok(())
            }
        }
    }
}

pub fn metaserver_game_snapshot(
    host: &mandrake_net::endpoint::Host,
    owner: &Owner,
    policy: &Policy,
) -> (GameDescription, bool) {
    let mut desc = host.lobby().description().clone();
    let non_bot_count = host
        .topology()
        .joined()
        .filter(|p| !is_bot_record(&p.data))
        .count()
        .max(1);
    desc.player_count = non_bot_count.min(u8::MAX as usize) as u8;
    if owner.has_password(policy) {
        desc.flags |= FLAG_PASSWORD;
    } else {
        desc.flags &= !FLAG_PASSWORD;
    }
    let has_open_or_replaceable_seat = non_bot_count < host.topology().effective_limit();
    let locked = !host.topology().accepting() || !has_open_or_replaceable_seat;
    if locked {
        desc.flags |= FLAG_CLOSED;
    } else {
        desc.flags &= !FLAG_CLOSED;
    }
    (desc, locked)
}

pub fn metaserver_player_ids(host: &mandrake_net::endpoint::Host) -> Vec<u32> {
    host.topology()
        .joined()
        .filter(|p| !is_bot_record(&p.data) && p.data.metaserver != 0 && p.data.metaserver_id > 0)
        .map(|p| p.data.metaserver_id as u32)
        .collect()
}

pub(crate) trait Postgame {
    fn poll(&mut self) -> Vec<HostEvent>;
    fn should_stop(&self) -> bool {
        false
    }
    fn endpoint(&self) -> &Endpoint;
    fn endpoint_mut(&mut self) -> &mut Endpoint;
}

pub fn human_player_count(endpoint: &Endpoint) -> usize {
    endpoint
        .as_host()
        .map_or(0, crate::owner::human_count_on_host)
}

pub fn alone(endpoint: &Endpoint) -> bool {
    endpoint
        .as_host()
        .is_some_and(|h| crate::owner::human_count_on_host(h) == 0)
}

pub(crate) fn run_postgame(
    net: &mut impl Postgame,
    owner: &mut Owner,
    owner_left: bool,
    more_games: bool,
    games: u32,
    autohost_restart: Duration,
) -> bool {
    if owner_left || net.should_stop() {
        info!("game: the owner has left: the server leaves");
        return false;
    }
    if alone(net.endpoint()) || !more_games {
        if !more_games {
            info!("game: the last of {games} games: the server leaves");
        }
        let until = Instant::now() + POSTGAME;
        while Instant::now() < until {
            if net.should_stop() {
                return false;
            }
            for e in net.poll() {
                if let HostEvent::PlayerLeft { id, .. } = e {
                    owner.left(id);
                }
                log_host_event("", &e, None);
            }
            net.endpoint_mut().wait(POSTGAME_POLL);
        }
        return false;
    }
    if owner.id().is_some() {
        postgame_with_owner(net, owner)
    } else {
        postgame_autohost(net, owner, autohost_restart)
    }
}

fn postgame_autohost(net: &mut impl Postgame, owner: &mut Owner, wait: Duration) -> bool {
    let until = Instant::now() + wait;
    let say_at = Instant::now() + ENDI_LINE_DELAY.min(wait);
    let mut said = false;
    while Instant::now() < until {
        if net.should_stop() {
            return false;
        }
        if !said && Instant::now() >= say_at {
            said = true;
            info!(
                "lobby: Autohost: {}",
                String::from_utf8_lossy(AUTOHOST_RESTART_LINE)
            );
            net.endpoint_mut()
                .as_host_mut()
                .expect("a host")
                .chat_as(autohost::NAME, AUTOHOST_RESTART_LINE);
        }
        for e in net.poll() {
            match e {
                HostEvent::PlayerLeft { id, .. } => {
                    owner.left(id);
                    log_host_event("", &e, None);
                }
                HostEvent::Chat { from, ref chat } if parse_bot_chat_command(chat).is_some() => {
                    net.endpoint_mut()
                        .as_host_mut()
                        .expect("a host")
                        .chat_as_to(
                            crate::owner::SERVER_NAME,
                            ChatTo::Player(u16::from(from)),
                            b"Bots can only be changed in the lobby.",
                        );
                }
                other => log_host_event("", &other, None),
            }
        }
        if alone(net.endpoint()) {
            info!("game: every player has left endi");
            return false;
        }
        net.endpoint_mut().wait(POSTGAME_POLL);
    }
    info!("game: the autohost's Restart Game: everyone back to the lobby");
    net.endpoint_mut()
        .as_host_mut()
        .expect("a host")
        .restart_game();
    net.endpoint_mut().flush();
    true
}

pub(crate) fn boot(
    host: &mut mandrake_net::endpoint::Host,
    id: u8,
) -> Result<serde_json::Value, String> {
    if id == 0 || host.topology().player(id).is_none() {
        return Err(format!("no player {id}"));
    }
    info!("the controller boots player {id}");
    host.boot(id);
    Ok(serde_json::Value::Null)
}

pub(crate) fn should_skip_postgame_for_close(
    close: bool,
    control_closed: bool,
    room_stop: bool,
) -> bool {
    close || control_closed || room_stop
}

/// Everyone waits in the postgame for the controller's Lobby; without a controller they go back
/// to the lobby as an ownerless game's players do.
pub(crate) fn postgame_with_controller(
    net: &mut impl Postgame,
    control: &mut Control,
    owner: &mut Owner,
    games: u32,
    password: bool,
) -> bool {
    if net.should_stop() || control.closed {
        return false;
    }
    info!("game: endi: waiting for the controller");
    let began = Instant::now();
    loop {
        if net.should_stop() || control.closed {
            return false;
        }
        for e in net.poll() {
            match e {
                HostEvent::PlayerLeft { id, .. } => {
                    owner.left(id);
                    log_host_event("", &e, None);
                }
                HostEvent::Chat { from, ref chat } => lobby_chat(control, from, chat),
                other => log_host_event("", &other, None),
            }
        }
        if alone(net.endpoint()) {
            info!("game: every player has left endi");
            return false;
        }
        let host = net.endpoint_mut().as_host_mut().expect("a host");
        let mut back = began.elapsed()
            >= if control.connected() {
                OWNER_POSTGAME
            } else {
                AUTOHOST_RESTART
            };
        while let Some(request) = control.next_request() {
            let result = match &request.command {
                Command::Lobby => {
                    back = true;
                    Ok(serde_json::Value::Null)
                }
                Command::State => {
                    control.resend();
                    Ok(serde_json::Value::Null)
                }
                Command::Say { text, player, name } => say(host, text, *player, name.as_deref()),
                Command::Boot { player } => boot(host, *player),
                Command::Close => {
                    control.closed = true;
                    control.reply(&request, Ok(serde_json::Value::Null));
                    return false;
                }
                _ => Err("not in the postgame".to_owned()),
            };
            control.reply(&request, result);
        }
        control.update(false, || control::state(host, "postgame", games, password));
        if back {
            info!("game: everyone back to the lobby");
            host.restart_game();
            net.endpoint_mut().flush();
            return true;
        }
        net.endpoint_mut().wait(POSTGAME_POLL);
    }
}

pub(crate) fn say(
    host: &mut mandrake_net::endpoint::Host,
    text: &str,
    player: Option<u8>,
    name: Option<&str>,
) -> Result<serde_json::Value, String> {
    let to = match player {
        None => mandrake_net::lobby::ChatTo::All,
        Some(id) if id != 0 && host.topology().player(id).is_some() => {
            mandrake_net::lobby::ChatTo::Player(u16::from(id))
        }
        Some(id) => return Err(format!("no player {id}")),
    };
    let name = name.map(control::chat_text);
    host.chat_as_to(
        name.as_deref().unwrap_or(crate::owner::SERVER_NAME),
        to,
        &control::chat_text(text),
    );
    Ok(serde_json::Value::Null)
}

fn postgame_with_owner(net: &mut impl Postgame, owner: &mut Owner) -> bool {
    info!("game: endi: waiting for the owner's Restart Game");
    let until = Instant::now() + OWNER_POSTGAME;
    while Instant::now() < until {
        if net.should_stop() {
            return false;
        }
        for e in net.poll() {
            match e {
                HostEvent::ConfigurationRequest {
                    from,
                    code: code::START,
                    ..
                } if owner.is(from) => {
                    info!("game: the owner's Restart Game: everyone back to the lobby");
                    net.endpoint_mut()
                        .as_host_mut()
                        .expect("a host")
                        .restart_game();
                    net.endpoint_mut().flush();
                    return true;
                }
                HostEvent::PlayerLeft { id, .. } => {
                    let was_owner = owner.left(id);
                    log_host_event("", &e, None);
                    if was_owner {
                        info!("game: the owner left endi: the game ends for everyone");
                        return false;
                    }
                }
                HostEvent::Chat { from, ref chat } if parse_bot_chat_command(chat).is_some() => {
                    net.endpoint_mut()
                        .as_host_mut()
                        .expect("a host")
                        .chat_as_to(
                            crate::owner::SERVER_NAME,
                            ChatTo::Player(u16::from(from)),
                            b"Bots can only be changed in the lobby.",
                        );
                }
                other => log_host_event("", &other, None),
            }
        }
        if alone(net.endpoint()) {
            info!("game: every player has left endi");
            return false;
        }
        net.endpoint_mut().wait(POSTGAME_POLL);
    }
    info!("game: no Restart Game in {OWNER_POSTGAME:?}");
    false
}

pub(crate) fn log_event(event: &Event) {
    match event {
        Event::Player { player, new } => info!(
            "lobby: {} player {} \"{}\" ready {}",
            if *new { "new" } else { "changed" },
            player.id,
            String::from_utf8_lossy(&player.name),
            player.data.ready
        ),
        Event::PlayerLeft { id } => info!("player {id} left"),
        Event::Chat { from, chat } => info!(
            "chat from {from} \"{}\": {}",
            String::from_utf8_lossy(mandrake_net::player_data::until_nul(&chat.name)),
            String::from_utf8_lossy(&chat.text)
        ),
        Event::BeginSync { barrier } => info!("barrier {barrier} begins"),
        Event::Ignored(_) | Event::Malformed(_) | Event::Undecoded(_) | Event::StreamError(_) => {
            warn!("{event:?}")
        }
        Event::Commands { .. } | Event::Latencies(_) => {}
        other => tracing::debug!("{other:?}"),
    }
}

pub(crate) fn log_round_trips(endpoint: &mut Endpoint) {
    let Some(host) = endpoint.as_host_mut() else {
        return;
    };
    let trips = host.take_round_trips();
    if !trips.is_empty() {
        let line: Vec<String> = trips
            .iter()
            .map(|(id, last, most, shown)| {
                format!("player {id}: last {last} ms, most {most} ms, shown {shown} ms")
            })
            .collect();
        info!("lobby: round trips: {}", line.join("; "));
    }
}
