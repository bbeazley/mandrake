use std::path::{Path, PathBuf};
use std::sync::Arc;

use mandrake_common::FourCC;
use mandrake_net::endpoint::{Endpoint, HostOptions};
use mandrake_net::game_kind::GameKind;
use mandrake_net::lobby::BarrierKind;
use mandrake_net::player_data::{JoinRequest, until_nul};
use mandrake_rec::m3::M3MonsterInitializer;
use mandrake_session::m3::{m3_dir_foundation_checksum, m3_installed_net_plugins, m3_string_lines};
use mandrake_session::net::{NetEvent, NetRequest, Networking};
use mandrake_session::net_game::NetLoop;
use mandrake_session::{GameEvent, Request, Session, Text};
use mandrake_tag::TagArchive;
use tracing::{info, warn};

use crate::args::Args;
use crate::clock::Instant;
use crate::m3::map::M3Map;
use crate::m3::net::{M3NetPlay, M3NetWindow};

const CONNECT_FAILED: i32 = -4994;

#[cfg(not(target_arch = "wasm32"))]
struct Connecting {
    result: std::sync::mpsc::Receiver<std::io::Result<Endpoint>>,
}

#[cfg(not(target_arch = "wasm32"))]
impl Connecting {
    fn start(
        host: std::net::SocketAddr,
        request: JoinRequest,
        waker: Option<mandrake_net::transport::Waker>,
    ) -> Self {
        let (send, result) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let joined = Endpoint::join_as(GameKind::Myth3, host, request, 0);
            let _ = send.send(joined);
            if let Some(wake) = waker {
                wake();
            }
        });
        Self { result }
    }

    fn poll(&mut self) -> Option<std::io::Result<Endpoint>> {
        use std::sync::mpsc::TryRecvError;
        match self.result.try_recv() {
            Ok(r) => Some(r),
            Err(TryRecvError::Empty) => None,
            Err(TryRecvError::Disconnected) => Some(Err(std::io::Error::other(
                "connect thread ended with no answer",
            ))),
        }
    }
}

#[cfg(target_arch = "wasm32")]
type Connecting = crate::web::Connecting;

#[cfg(target_arch = "wasm32")]
const WEB_M3_PATH: &str = "/myth2-ws/m3";

#[cfg(target_arch = "wasm32")]
fn web_m3_address(host: &str) -> String {
    if host.contains('/') {
        host.to_owned()
    } else {
        format!("{host}{WEB_M3_PATH}")
    }
}

enum Held {
    None,
    Lobby(Box<NetLoop>),
    Game(Box<M3NetWindow>),
}

pub struct M3MenuNet {
    offered: bool,
    announced: bool,
    connecting: Option<Connecting>,
    clock: Instant,
    held: Held,
    sync_counter: i32,
    survivors: Vec<M3MonsterInitializer>,
    foundation_checksum: u32,
    game_dir: PathBuf,
    internal: Vec<Vec<u8>>,
    settings_path: Option<PathBuf>,
    archive: Arc<TagArchive>,
    waker: Option<mandrake_net::transport::Waker>,
    barrier_waiting: Option<i32>,
}

impl M3MenuNet {
    pub fn new(
        game_dir: PathBuf,
        archive: impl Into<Arc<TagArchive>>,
        offered: bool,
        settings_path: Option<PathBuf>,
    ) -> Self {
        let archive = archive.into();
        let internal = m3_string_lines(&archive, FourCC(*b"inns"));
        let foundation_checksum = m3_dir_foundation_checksum(&game_dir);
        Self {
            offered,
            announced: false,
            connecting: None,
            clock: Instant::now(),
            held: Held::None,
            sync_counter: 0,
            survivors: Vec::new(),
            foundation_checksum,
            game_dir,
            internal,
            settings_path,
            archive,
            waker: None,
            barrier_waiting: None,
        }
    }

    pub fn foundation_checksum(&self) -> u32 {
        self.foundation_checksum
    }

    pub fn has_endpoint(&self) -> bool {
        !matches!(self.held, Held::None)
    }

    pub fn listen_addr(&self) -> Option<std::net::SocketAddr> {
        match &self.held {
            Held::None => None,
            Held::Lobby(core) => core.endpoint.listen_addr(),
            Held::Game(w) => w.play.endpoint.listen_addr(),
        }
    }

    pub fn set_waker(&mut self, waker: Option<mandrake_net::transport::Waker>) {
        self.waker = waker.clone();
        if let Some(core) = self.core() {
            core.endpoint.set_waker(waker);
        }
    }

    fn core(&mut self) -> Option<&mut NetLoop> {
        match &mut self.held {
            Held::None => None,
            Held::Lobby(core) => Some(core),
            Held::Game(w) => Some(w.play.core_mut()),
        }
    }

    pub fn step(&mut self, session: &mut Session) {
        let mut events = Vec::new();
        if !self.announced && self.offered {
            self.announced = true;
            if let Some((mapsets, max_teams)) = session.m3().map(|m| m.net_mapsets()) {
                session.set_m3_net_catalog(self.foundation_checksum, mapsets, max_teams);
            } else {
                session.set_m3_net(self.foundation_checksum);
            }
            let settings = self
                .settings_path
                .as_deref()
                .and_then(|p| crate::settings::load_m3_net_settings(p).ok())
                .unwrap_or_else(crate::settings::net_defaults);
            let plugins = m3_installed_net_plugins(&self.game_dir);
            info!(
                "m3 net: networking offered (checksum {:#010x}, {} plugins, player {:?})",
                self.foundation_checksum,
                plugins.len(),
                settings.name.to_plain_utf8()
            );
            events.push(NetEvent::Available(Box::new(Networking {
                settings,
                plugins,
                foundation_checksum: self.foundation_checksum,
                allow_downloads: false,
                #[cfg(target_arch = "wasm32")]
                server: Some(Text(
                    web_m3_address(&crate::web::site_address()).into_bytes(),
                )),
                #[cfg(not(target_arch = "wasm32"))]
                server: None,
            })));
        }
        if let Some(answer) = self.connecting.as_mut().and_then(Connecting::poll) {
            self.connecting = None;
            match answer {
                Ok(mut endpoint) => {
                    info!(
                        "m3 net: connected in {} ms",
                        self.clock.elapsed().as_millis()
                    );
                    endpoint.set_internal_messages(self.internal.clone());
                    if let Some(waker) = &self.waker {
                        endpoint.set_waker(Some(waker.clone()));
                    }
                    self.held = Held::Lobby(Box::new(self.new_loop(endpoint)));
                }
                Err(e) => {
                    warn!("m3 net: connect failed: {e}");
                    events.push(NetEvent::Unreachable {
                        error: CONNECT_FAILED,
                    });
                }
            }
        }
        events.extend(self.poll());
        for e in events {
            session.game_event(GameEvent::Net(e));
        }
    }

    pub fn poll(&mut self) -> Vec<NetEvent> {
        match &mut self.held {
            Held::None => Vec::new(),
            Held::Lobby(core) => {
                let (_, events) = core.poll_events(None, |_| {});
                if let Some(host) = core.endpoint.as_host_mut() {
                    for e in host.take_events() {
                        mandrake_session::net_game::log_host_event("m3 net: host: ", &e, None);
                    }
                }
                core.end_poll(None);
                let mut out: Vec<NetEvent> =
                    events.iter().filter_map(NetEvent::from_endpoint).collect();
                if let Some(waiting_event) = poll_barrier_waiting(core, &mut self.barrier_waiting) {
                    out.push(waiting_event);
                }
                out
            }
            Held::Game(w) => {
                let tick = w.tick();
                w.play.poll(tick);
                w.play.take_session_events()
            }
        }
    }

    fn new_loop(&self, endpoint: Endpoint) -> NetLoop {
        let clock = self.clock;
        NetLoop::new(endpoint, Box::new(move || clock.elapsed()), "m3-net")
    }

    pub fn perform(&mut self, request: Request, game: Option<&mut M3NetWindow>) -> Vec<NetEvent> {
        let mut out = Vec::new();
        let request = match request {
            Request::SaveNetPlayer(settings) => {
                if let Some(path) = &self.settings_path
                    && let Err(e) = crate::settings::save_m3_net_settings(path, &settings)
                {
                    warn!(
                        "settings: {}: Myth III net player wasn't saved: {e}",
                        path.display()
                    );
                }
                return out;
            }
            Request::Net(NetRequest::Join { address, request }) => {
                #[allow(unused_mut)]
                let mut text = String::from_utf8_lossy(&address.0).trim().to_owned();
                self.leave();
                #[cfg(target_arch = "wasm32")]
                {
                    let url = web_m3_address(&text);
                    self.clock = Instant::now();
                    match Connecting::start_as(GameKind::Myth3, &url, *request) {
                        Ok(c) => self.connecting = Some(c),
                        Err(e) => {
                            warn!("m3 net: {url}: {e}");
                            out.push(NetEvent::Unreachable {
                                error: CONNECT_FAILED,
                            });
                        }
                    }
                }
                #[cfg(not(target_arch = "wasm32"))]
                {
                    if !text.contains(':') {
                        text = format!("{text}:{}", mandrake_session::net::DEFAULT_PORT);
                    }
                    match crate::net_game::resolve(&text) {
                        Ok(host) => {
                            info!("m3 net: connecting to {host}");
                            self.clock = Instant::now();
                            self.connecting =
                                Some(Connecting::start(host, *request, self.waker.clone()));
                        }
                        Err(e) => {
                            warn!("m3 net: {e}");
                            out.push(NetEvent::Unresolved);
                        }
                    }
                }
                return out;
            }
            Request::Net(NetRequest::Host {
                port,
                password,
                player,
                description,
            }) => {
                self.leave();
                let options = HostOptions {
                    player: JoinRequest {
                        name: until_nul(&player.appearance.name).to_vec(),
                        password: Vec::new(),
                        player: *player,
                    },
                    password: password.0,
                    description: *description,
                };
                self.clock = Instant::now();
                match Endpoint::host(port, options, 0) {
                    Ok(mut endpoint) => {
                        info!("m3 net: hosting on {:?}", endpoint.listen_addr());
                        endpoint.set_internal_messages(self.internal.clone());
                        if let Some(waker) = &self.waker {
                            endpoint.set_waker(Some(waker.clone()));
                        }
                        self.held = Held::Lobby(Box::new(self.new_loop(endpoint)));
                        out.push(NetEvent::Listening);
                    }
                    Err(e) => {
                        warn!("m3 net: listening on port {port}: {e}");
                        out.push(NetEvent::HostFailed(Text(e.to_string().into_bytes())));
                    }
                }
                return out;
            }
            Request::Net(NetRequest::Leave) => {
                self.connecting = None;
                self.leave();
                return out;
            }
            Request::Net(NetRequest::Standings) => {
                out.push(NetEvent::Standings(Box::default()));
                return out;
            }
            Request::Net(NetRequest::ReloadPlugins) => {
                let plugins = m3_installed_net_plugins(&self.game_dir);
                out.push(NetEvent::Plugins(plugins));
                return out;
            }
            Request::DescribeNetGame(mut game) => {
                mandrake_session::m3::describe_net_game(&self.archive, &mut game);
                out.push(NetEvent::GameDescribed(game));
                return out;
            }
            Request::Net(NetRequest::TradeUnits(counts)) => {
                match game {
                    Some(w) => w.trade_units(&counts),
                    None => warn!("m3 net: TradeUnits {counts:?} with no active map"),
                }
                return out;
            }
            r @ (Request::Net(_) | Request::NetChatTo(..)) => r,
            other => {
                tracing::debug!(?other, "m3 net: ignored non-network request");
                return out;
            }
        };
        let core = match game {
            Some(w) => w.play.core_mut(),
            None => match self.core() {
                Some(core) => core,
                None => {
                    warn!("m3 net: {request:?} with no endpoint");
                    return out;
                }
            },
        };
        match request {
            Request::Net(r) if owner_request(core, &r) => {}
            Request::Net(NetRequest::Loaded) => core.map_loaded(),
            Request::Net(NetRequest::MapOver) => core.map_over(),
            Request::Net(r) => endpoint_request(core, r),
            Request::NetChatTo(to, text) => {
                let sent = core.endpoint.joiner_mut().chat(to, &text.0);
                core.endpoint.flush();
                if !sent {
                    warn!("m3 net: chat to {to:?} wasn't sent");
                }
            }
            _ => {}
        }
        out
    }

    pub fn take_game_sim(
        &mut self,
        args: &Args,
        game_dir: &Path,
    ) -> anyhow::Result<(Box<M3NetWindow>, mandrake_m3_sim::M3Sim)> {
        self.take_game(args, game_dir)
            .map(|(w, _map, sim)| (w, sim))
    }

    pub(crate) fn take_game(
        &mut self,
        args: &Args,
        game_dir: &Path,
    ) -> anyhow::Result<(Box<M3NetWindow>, M3Map, mandrake_m3_sim::M3Sim)> {
        match std::mem::replace(&mut self.held, Held::None) {
            Held::Lobby(core) => {
                let mut play = match M3NetPlay::try_from_loop(
                    *core,
                    self.sync_counter,
                    self.survivors.clone(),
                ) {
                    Ok(play) => play,
                    Err((core, err)) => {
                        self.held = Held::Lobby(core);
                        return Err(err);
                    }
                };
                play.forward_to_session();
                if let Some(waker) = &self.waker {
                    play.set_waker(Some(waker.clone()));
                }
                info!(
                    "m3 net: game starts: net id {}, local player {} of {}, seed {:#x}, map {}",
                    play.local_id,
                    play.header.local_player,
                    play.header.players.len(),
                    play.header.initial_seed,
                    play.header.mesh_tag_id
                );
                let mut window = Box::new(M3NetWindow::new(args, play, self.clock));
                match window.load(game_dir) {
                    Ok((map, sim)) => Ok((window, map, sim)),
                    Err(err) => {
                        self.held = Held::Game(window);
                        Err(err)
                    }
                }
            }
            Held::Game(mut window) => {
                info!("m3 net: starting next map on existing endpoint");
                match window.next_map(game_dir) {
                    Ok((map, sim)) => Ok((window, map, sim)),
                    Err(err) => {
                        self.held = Held::Game(window);
                        Err(err)
                    }
                }
            }
            Held::None => anyhow::bail!("m3 net: game started with no endpoint"),
        }
    }

    pub fn hold(&mut self, window: Box<M3NetWindow>) {
        self.sync_counter = window.play.net.sync_counter();
        self.survivors = window.play.survivors().to_vec();
        self.held = Held::Game(window);
    }

    pub fn leave(&mut self) {
        self.barrier_waiting = None;
        match std::mem::replace(&mut self.held, Held::None) {
            Held::None => {}
            Held::Lobby(core) => {
                info!("m3 net: leaving lobby");
                core.endpoint.leave();
            }
            Held::Game(window) => {
                info!("m3 net: leaving game");
                window.leave();
            }
        }
    }
}

fn poll_barrier_waiting(core: &NetLoop, last: &mut Option<i32>) -> Option<NetEvent> {
    let host = core.endpoint.as_host()?;
    let lobby = host.lobby();
    let waiting = (lobby.barrier() == Some(BarrierKind::End))
        .then(|| {
            host.topology()
                .joined_ids()
                .into_iter()
                .find(|id| !lobby.arrived().contains(id))
        })
        .flatten()
        .map(i32::from);
    if waiting != *last {
        *last = waiting;
        Some(NetEvent::BarrierWaiting(waiting))
    } else {
        None
    }
}

fn owner_request(core: &mut NetLoop, request: &NetRequest) -> bool {
    use mandrake_net::lobby::code;
    use mandrake_net::ours::Ours;
    if core.endpoint.as_host_mut().is_some() || !core.endpoint.joiner().is_owner() {
        return false;
    }
    let j = core.endpoint.joiner_mut();
    let sent = match request {
        NetRequest::Description(d) | NetRequest::Options(d) => {
            j.send_ours(Ours::Description(d.to_bytes()))
        }
        NetRequest::Start { .. } | NetRequest::Restart => j.owner_configure(code::START, 0),
        NetRequest::Kick(id) => match u16::try_from(*id) {
            Ok(id) => j.send_ours(Ours::Boot { id }),
            Err(_) => false,
        },
        NetRequest::Lock(locked) => j.send_ours(Ours::Lock { locked: *locked }),
        NetRequest::Password(p) => j.send_ours(Ours::Password(p.0.clone())),
        _ => false,
    };
    core.endpoint.flush();
    if sent {
        info!("m3 net: owner sent {request:?} to server");
    }
    sent
}

fn endpoint_request(core: &mut NetLoop, request: NetRequest) {
    let endpoint = &mut core.endpoint;
    match request {
        NetRequest::Ready(ready) => {
            endpoint.joiner_mut().set_ready(ready);
        }
        NetRequest::TeamButton(chosen) => {
            endpoint.joiner_mut().team_button(chosen);
        }
        NetRequest::TeamKick(id) => {
            endpoint.joiner_mut().team_kick(id);
        }
        NetRequest::TeamLock => {
            endpoint.joiner_mut().team_lock();
        }
        NetRequest::Chat(text) => {
            if !endpoint
                .joiner_mut()
                .chat(mandrake_net::lobby::ChatTo::All, &text.0)
            {
                warn!("m3 net: chat line wasn't sent");
            }
        }
        NetRequest::Description(d) => {
            if let Some(host) = endpoint.as_host_mut() {
                host.set_description(*d);
            }
        }
        NetRequest::Options(d) => {
            if let Some(host) = endpoint.as_host_mut() {
                info!("m3 net: host updated game options; clearing ready states");
                host.set_options(*d);
            }
        }
        NetRequest::Start { vets } => {
            if let Some(host) = endpoint.as_host_mut() {
                info!("m3 net: host: Start");
                host.set_after_game(vets.is_some());
                host.set_vets(vets);
                host.start(crate::net_game::machine_ticks());
            }
        }
        NetRequest::Restart => {
            if let Some(host) = endpoint.as_host_mut() {
                info!("m3 net: host: Restart Game");
                host.restart_game();
            }
        }
        NetRequest::Kick(id) => {
            if let (Some(host), Ok(id)) = (endpoint.as_host_mut(), u8::try_from(id)) {
                info!("m3 net: host: boot player {id}");
                host.boot(id);
            }
        }
        NetRequest::Lock(locked) => {
            if let Some(host) = endpoint.as_host_mut() {
                host.set_accepting(!locked);
            }
        }
        NetRequest::Password(password) => {
            if let Some(host) = endpoint.as_host_mut() {
                host.set_password(password.0);
            }
        }
        other => warn!("m3 net: unsupported request {other:?}"),
    }
    endpoint.flush();
}
