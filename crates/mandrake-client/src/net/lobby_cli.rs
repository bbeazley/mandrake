use crate::args::Args;
use crate::clock::Instant;
use mandrake_net::endpoint::{Endpoint, Event, HostEvent, HostMode, HostOptions};
use mandrake_net::game_description::GameDescription;
use mandrake_net::game_kind::GameKind;
use mandrake_net::lobby::code;
use std::time::Duration;
use tracing::{info, warn};

use super::{NetPlay, download, internal_strings, join_request_for, machine_ticks, resolve, save};

const READY_AFTER: Duration = Duration::from_millis(250);

pub(crate) struct Lobbied {
    pub(crate) endpoint: Endpoint,
    pub(crate) clock: Instant,
    pub(crate) midgame: bool,
}

pub(crate) fn join_and_wait(args: &Args) -> anyhow::Result<NetPlay> {
    let Lobbied {
        mut endpoint,
        clock,
        midgame,
    } = join_lobby(args, GameKind::Myth2)?;
    let game = match endpoint.joiner().new_game_data() {
        Some(Ok(g)) => g,
        other => anyhow::bail!("net: no new-game data at the start: {other:?}"),
    };
    let local_id = endpoint.joiner().local_id().unwrap_or(0);
    endpoint.joiner_mut().new_map();
    info!(
        "net: the host starts the game: player {local_id}, seed {:#x}",
        game.seed()
    );
    let mut net = NetPlay::new(endpoint, clock, false);
    if !midgame {
        net.load_orders(args)?;
    }
    net.begin_map(Some(game));
    Ok(net)
}

pub(crate) fn join_lobby(args: &Args, kind: GameKind) -> anyhow::Result<Lobbied> {
    join_lobby_for_game(args, kind, None)
}

pub(crate) fn join_lobby_for_game(
    args: &Args,
    kind: GameKind,
    m3_foundation_checksum: Option<u32>,
) -> anyhow::Result<Lobbied> {
    let address = args
        .net_join
        .as_deref()
        .ok_or_else(|| anyhow::anyhow!("no --net-join"))?;
    let host = resolve(address)?;
    let request = join_request_for(args, kind);
    info!(
        "net: joining {host} as \"{}\"",
        String::from_utf8_lossy(&request.name)
    );
    let clock = Instant::now();
    let mut endpoint = Endpoint::join_as(kind, host, request, 0)
        .map_err(|e| anyhow::anyhow!("net: the connect to {host}: {e}"))?;
    endpoint.set_internal_messages(internal_strings(&args.archive));
    info!(
        "net: connected to {host} in {} ms",
        clock.elapsed().as_millis()
    );
    let deadline = Duration::from_secs_f64(args.net_timeout);
    let mut ready = false;
    let game_dir = args
        .archive
        .parent()
        .and_then(std::path::Path::parent)
        .map(std::path::Path::to_path_buf)
        .unwrap_or_default();
    let downloads = crate::settings::download_settings();
    if downloads.allow {
        mandrake_tag::tag_files::set_downloads_dir(crate::settings::downloads_dir());
    }
    let mandrake_dir = crate::settings::mandrake_m3_dir_for_conf(args.conf.as_deref());
    let mut m3_catalog = (kind == GameKind::Myth2 && args.experimental_m3_maps_enabled())
        .then(|| {
            let dir = mandrake_dir.as_deref()?;
            let sources = mandrake_m3_in_m2::discover_m3_assets(dir, args.m3_data.as_deref());
            let mut cat = mandrake_m3_in_m2::M3MapsetCatalog::build(sources).ok()?;
            if let Some(bal) = args.m3_balance.as_deref() {
                let _ = crate::m3_in_m2_adapter::register_cli_balance_into_catalog(&mut cat, bal);
            }
            Some(cat)
        })
        .flatten();
    let mut download_url: Option<String> = None;
    let mut download: Option<download::Download> = None;
    let mut downloaded = false;
    let mut described_at: Option<Instant> = None;
    const URL_WAIT: Duration = Duration::from_secs(3);
    let mut all_ready_since: Option<Instant> = None;
    let mut start_sent = false;
    while clock.elapsed() < deadline {
        let now = clock.elapsed().as_millis() as u64;
        for event in endpoint.poll(now) {
            match event {
                Event::Joined { id } => info!("net: joined as player {id}"),
                Event::Description(d) => info!(
                    "net: the game \"{}\": map {:?}, type {}, time limit {}",
                    String::from_utf8_lossy(&d.game_name),
                    String::from_utf8_lossy(&d.parameters.mesh),
                    d.parameters.game_type,
                    d.parameters.time_limit
                ),
                Event::Player { player, new } => info!(
                    "net: {} player {} \"{}\" ready {}",
                    if new { "new" } else { "changed" },
                    player.id,
                    String::from_utf8_lossy(&player.name),
                    player.data.ready
                ),
                Event::Configuration {
                    flags: 0,
                    code: code::START,
                    ..
                } => {
                    return Ok(Lobbied {
                        endpoint,
                        clock,
                        midgame: false,
                    });
                }
                Event::BeginMidgame { start } => {
                    info!(
                        "net: the game is in play: joining it as player {:?} with a start list \
                         of {} players",
                        endpoint.joiner().local_id(),
                        start.len() / mandrake_net::player_data::PLAYER_DATA_SIZE,
                    );
                    return Ok(Lobbied {
                        endpoint,
                        clock,
                        midgame: true,
                    });
                }
                Event::Denied { reason } => {
                    anyhow::bail!(
                        "net: the host said no: {}",
                        String::from_utf8_lossy(&reason)
                    )
                }
                Event::Owner => info!("net: we own this game on our server"),
                Event::Downloads(url) => {
                    let url = String::from_utf8_lossy(&url).into_owned();
                    info!("net: our server's plugins are at {url}");
                    download_url = Some(url);
                }
                Event::JoinTimedOut => anyhow::bail!("net: no answer from the host in 5 s"),
                Event::HostLost => anyhow::bail!("net: the host is gone"),
                other => tracing::debug!("net: {other:?}"),
            }
        }
        if let Some(d) = download.as_mut() {
            if let Some(done) = d.poll().done {
                download = None;
                match done {
                    Ok(()) => {
                        info!("download: done; reloading plugins from disk...");
                        if kind == GameKind::Myth2
                            && args.experimental_m3_maps_enabled()
                            && let Some(dir) = mandrake_dir.as_deref()
                        {
                            let sources =
                                mandrake_m3_in_m2::discover_m3_assets(dir, args.m3_data.as_deref());
                            m3_catalog = mandrake_m3_in_m2::M3MapsetCatalog::build(sources).ok();
                            if let (Some(cat), Some(bal)) =
                                (m3_catalog.as_mut(), args.m3_balance.as_deref())
                            {
                                let _ = crate::m3_in_m2_adapter::register_cli_balance_into_catalog(
                                    cat, bal,
                                );
                            }
                        }
                    }
                    Err(e) => anyhow::bail!("download: failed: {e}"),
                }
            }
        } else if let Some(description) = endpoint.joiner().description()
            && let Err(why) = game_check(
                args,
                kind,
                description,
                m3_foundation_checksum,
                m3_catalog.as_ref(),
                downloads.allow && !downloaded && endpoint.joiner().server_is_ours(),
            )
        {
            endpoint.leave();
            anyhow::bail!("net: can't join: {why}");
        } else if kind == GameKind::Myth2
            && !ready
            && !downloaded
            && let Some(description) = endpoint.joiner().description()
        {
            let missing = missing_plugins(&game_dir, description, m3_catalog.as_ref());
            let ours = endpoint.joiner().server_is_ours();
            let since = *described_at.get_or_insert_with(Instant::now);
            let m3_ctx = args
                .experimental_m3_maps_enabled()
                .then(|| {
                    mandrake_dir
                        .as_ref()
                        .map(|dir| download::M3DownloadContext {
                            m3_maps_dir: dir.join(mandrake_m3_in_m2::M3_MAPS_SUBDIR),
                            base: m3_catalog.as_ref().and_then(|c| c.sources.base.clone()),
                            stock_mp_content_crc: m3_catalog
                                .as_ref()
                                .and_then(|c| c.stock_mp_content_crc),
                            catalog: m3_catalog.clone(),
                        })
                })
                .flatten();
            let all_m3 = !missing.is_empty()
                && missing
                    .iter()
                    .all(mandrake_session::m3_in_m2::is_m3_virtual_net_plugin);
            let target_dir = crate::settings::downloads_dir().or_else(|| {
                all_m3
                    .then(|| m3_ctx.as_ref().map(|c| c.m3_maps_dir.clone()))
                    .flatten()
            });
            match (&download_url, downloads.allow, target_dir) {
                _ if missing.is_empty() => {}
                (None, true, Some(_)) if ours && since.elapsed() < URL_WAIT => {
                    std::thread::sleep(Duration::from_millis(5));
                    continue;
                }
                (Some(url), true, Some(dir)) => {
                    info!(
                        "download: {} plugins from {url}: {:?}",
                        missing.len(),
                        missing
                            .iter()
                            .map(|p| mandrake_common::mac_roman::decode(
                                mandrake_net::player_data::until_nul(&p.name)
                            ))
                            .collect::<Vec<_>>()
                    );
                    download = Some(download::Download::start_with_m3_and_peer(
                        url,
                        download::host_of(address),
                        endpoint.peer_addr(),
                        missing,
                        dir,
                        downloads.max_bytes,
                        m3_ctx,
                    ));
                    downloaded = true;
                    continue;
                }
                _ => {
                    if let Err(refusal) = mandrake_session::m3_in_m2::check_m3_net_plugins(
                        &description.plugins.0,
                        args.experimental_m3_maps_enabled(),
                        m3_catalog.as_ref(),
                    ) {
                        endpoint.leave();
                        anyhow::bail!("net: can't join: {}", refusal.join_notice_str());
                    }
                    warn!("net: {} of the game's plugins are missing", missing.len());
                }
            }
        }
        if download.is_some() {
            std::thread::sleep(Duration::from_millis(5));
            continue;
        }
        let j = endpoint.joiner_mut();
        if !ready
            && j.local_id().is_some()
            && j.description().is_some()
            && described_at.get_or_insert_with(Instant::now).elapsed() >= READY_AFTER
        {
            if downloaded {
                let missing = missing_plugins(
                    &game_dir,
                    j.description().expect("checked"),
                    m3_catalog.as_ref(),
                );
                anyhow::ensure!(
                    missing.is_empty(),
                    "download: {} plugins still missing",
                    missing.len()
                );
                info!("download: the game's plugins are all here now");
            }
            ready = j.set_ready(true);
            info!("net: ready");
        }
        if j.is_owner() && !start_sent {
            let me = j.local_id().map(u16::from);
            let players: Vec<_> = j.players().into_iter().filter(|p| p.id != 0).collect();
            let all = players.len() >= args.net_players
                && players
                    .iter()
                    .all(|p| Some(p.id) == me || p.data.ready != 0 || kind == GameKind::Tfl);
            match (all, all_ready_since) {
                (false, _) => all_ready_since = None,
                (true, None) => all_ready_since = Some(Instant::now()),
                (true, Some(at)) if at.elapsed().as_secs_f64() >= args.net_start_after => {
                    start_sent = j.owner_configure(code::START, 0);
                    info!("net: owner: Start (code 100) to our server");
                }
                (true, Some(_)) => {}
            }
        }
        endpoint.flush();
        endpoint.wait(Duration::from_millis(5));
    }
    anyhow::bail!("net: the host didn't start the game in {deadline:?}")
}

fn game_check(
    args: &Args,
    kind: GameKind,
    description: &GameDescription,
    m3_foundation_checksum: Option<u32>,
    m3_catalog: Option<&mandrake_m3_in_m2::M3MapsetCatalog>,
    may_download_missing: bool,
) -> Result<(), String> {
    let theirs = GameKind::of(description);
    if theirs != kind {
        return Err(
            String::from_utf8_lossy(&mandrake_session::net::other_game_text(theirs).0).into_owned(),
        );
    }
    if kind == GameKind::Myth2
        && let Err(refusal) = mandrake_session::m3_in_m2::check_m3_net_plugins(
            &description.plugins.0,
            args.experimental_m3_maps_enabled(),
            m3_catalog,
        )
    {
        let defer_for_download = may_download_missing
            && matches!(
                refusal,
                mandrake_session::m3_in_m2::M3VirtualRefusal::MissingPlugin { .. }
            );
        if !defer_for_download {
            return Err(refusal.join_notice_str());
        }
    }
    if kind == GameKind::Tfl {
        let tfl_dir = args
            .tfl_data
            .clone()
            .unwrap_or_else(crate::tfl_map::default_tfl_dir);
        let ours = crate::tfl_live::film::checksums(&tfl_dir, None);
        let host_archive = mandrake_net::tfl::archive_checksum(description);
        if host_archive != ours[0] {
            return Err(String::from_utf8_lossy(
                &mandrake_session::net::tfl_data_text(mandrake_net::tfl::DataMismatch::Archive {
                    host: host_archive,
                    ours: ours[0],
                })
                .0,
            )
            .into_owned());
        }
        if description.field_230 != ours[1]
            && description.field_230 != mandrake_net::tfl::NO_PLUGIN
            && mandrake_tag::tag_files::find_tfl_external_plugin_by_checksum(
                &tfl_dir,
                description.field_230,
            )
            .is_none()
        {
            return Err(String::from_utf8_lossy(
                &mandrake_session::net::tfl_data_text(mandrake_net::tfl::DataMismatch::Plugin {
                    host: description.field_230,
                    ours: ours[1],
                })
                .0,
            )
            .into_owned());
        }
    }
    if kind == GameKind::Myth3
        && let Some(checksum) = m3_foundation_checksum
    {
        mandrake_net::m3::check_data(description, checksum).map_err(|m| {
            String::from_utf8_lossy(&mandrake_session::net::m3_data_text(m).0).into_owned()
        })?;
    }
    Ok(())
}

pub(crate) fn host_game_description(args: &Args) -> anyhow::Result<GameDescription> {
    let name = args
        .net_name
        .clone()
        .unwrap_or_else(|| "Network Game".into());
    let password = args.net_password.clone().unwrap_or_default();
    let mut d = match &args.net_description {
        Some(path) => {
            let bytes = std::fs::read(path)
                .map_err(|e| anyhow::anyhow!("--net-description {}: {e}", path.display()))?;
            let m = mandrake_net::wire::Message::decode(&bytes)
                .map_err(|e| anyhow::anyhow!("--net-description {}: {e}", path.display()))?;
            GameDescription::from_body(&m.body)
                .map_err(|e| anyhow::anyhow!("--net-description {}: {e}", path.display()))?
        }
        None => mandrake_session::net::host_description(
            &mandrake_session::Text(name.into_bytes()),
            &mandrake_session::Text(password.as_bytes().to_vec()),
            0,
        ),
    };
    if let Some(m3_query) = &args.m3_map {
        let mandrake_dir = crate::settings::mandrake_m3_dir_for_conf(args.conf.as_deref())
            .ok_or_else(|| {
                anyhow::anyhow!("Cannot resolve Mandrake user directory for Myth III map assets")
            })?;
        let sources = mandrake_m3_in_m2::discover_m3_assets(&mandrake_dir, args.m3_data.as_deref());
        let catalog = mandrake_m3_in_m2::M3MapsetCatalog::build(sources)
            .map_err(|e| anyhow::anyhow!("Myth III map catalog: {e}"))?;
        let (mapset, entry) = if let Some(bal_spec) = args.m3_balance.as_deref() {
            let mapset = crate::m3_in_m2_adapter::resolve_cli_balance_mapset(&catalog, bal_spec)?;
            let entry = crate::m3_in_m2_adapter::find_map_in_mapset(&mapset, m3_query)
                .cloned()
                .ok_or_else(|| {
                    anyhow::anyhow!(
                        "--m3-map {m3_query:?}: Myth III map not found in balance mapset '{}'",
                        mapset.display_name
                    )
                })?;
            (mapset, entry)
        } else {
            let (mapset, entry) = catalog
                .find_map(m3_query)
                .ok_or_else(|| anyhow::anyhow!("--m3-map {m3_query:?}: Myth III map not found"))?;
            (mapset.clone(), entry.clone())
        };
        d.parameters.mesh = entry.id.0;
        let mut map_name = mandrake_rec::mac_roman::encode(&entry.name);
        map_name.truncate(63);
        d.map_name = map_name;
        d.plugins.0 = vec![mandrake_session::m3_in_m2::virtual_plugin_for_mapset(
            &mapset,
        )];
    }
    host_overrides(args, &mut d)?;
    Ok(d)
}

pub(crate) fn host_overrides(args: &Args, d: &mut GameDescription) -> anyhow::Result<()> {
    let password = args.net_password.clone().unwrap_or_default();
    if let Some(mesh) = &args.net_map {
        let b = mesh.as_bytes();
        anyhow::ensure!(
            b.len() == 4,
            "--net-map {mesh}: a mesh tag is four characters"
        );
        d.parameters.mesh.copy_from_slice(b);
    }
    if let Some(t) = args.net_game_type {
        d.parameters.game_type = t;
    }
    if let Some(t) = args.net_time_limit {
        d.parameters.time_limit = t;
    }
    if args.net_coop {
        d.parameters.options |= mandrake_net::game_description::OPTION_COOPERATIVE;
    }
    if password.is_empty() {
        d.flags &= !mandrake_net::game_description::FLAG_PASSWORD;
    } else {
        d.flags |= mandrake_net::game_description::FLAG_PASSWORD;
    }
    anyhow::ensure!(
        d.parameters.mesh != [0; 4],
        "--net-host: no map (--net-description or --net-map)"
    );
    Ok(())
}

pub(crate) fn host_and_wait(args: &Args) -> anyhow::Result<NetPlay> {
    let description = host_game_description(args)?;
    let mut host_save = None;
    let Lobbied {
        mut endpoint,
        clock,
        ..
    } = host_lobby(args, description, |endpoint| {
        let Some(path) = &args.net_load_save else {
            return Ok(());
        };
        let (saved, restore) = save::load_save(path)?;
        info!(
            "net: the lobby plays the network save {}: its end tick {}",
            path.display(),
            saved.ticks
        );
        let host = endpoint.as_host_mut().expect("a host");
        host.set_saved_game(Some(saved));
        host_save = Some(restore);
        Ok(())
    })?;
    let game = match endpoint.joiner().new_game_data() {
        Some(Ok(g)) => g,
        other => anyhow::bail!("net: no new-game data at the start: {other:?}"),
    };
    endpoint.joiner_mut().new_map();
    info!("net: the game starts: seed {:#x}", game.seed());
    let mut net = NetPlay::new(endpoint, clock, false);
    net.load_orders(args)?;
    net.host_save = host_save;
    net.begin_map(Some(game));
    Ok(net)
}

pub(crate) fn host_lobby(
    args: &Args,
    description: GameDescription,
    prepare: impl FnOnce(&mut Endpoint) -> anyhow::Result<()>,
) -> anyhow::Result<Lobbied> {
    let kind = GameKind::of(&description);
    let mode = if kind == GameKind::Tfl && args.tfl_15_wire {
        HostMode::tfl(mandrake_net::tfl::TflWireMode::Stock15)
    } else {
        HostMode::LAN
    };
    host_lobby_with_mode(args, description, mode, prepare)
}

pub(crate) fn host_lobby_with_mode(
    args: &Args,
    description: GameDescription,
    mode: HostMode,
    prepare: impl FnOnce(&mut Endpoint) -> anyhow::Result<()>,
) -> anyhow::Result<Lobbied> {
    let port = args
        .net_host
        .ok_or_else(|| anyhow::anyhow!("no --net-host"))?;
    let kind = mode.kind.unwrap_or_else(|| GameKind::of(&description));
    let request = join_request_for(args, kind);
    info!(
        "net: hosting on port {port} as \"{}\": map {:?}, type {}, time limit {}, {} players",
        String::from_utf8_lossy(&request.name),
        String::from_utf8_lossy(&description.parameters.mesh),
        description.parameters.game_type,
        description.parameters.time_limit,
        args.net_players
    );
    let options = HostOptions {
        player: request,
        password: args
            .net_password
            .as_ref()
            .map(|p| p.as_bytes().to_vec())
            .unwrap_or_default(),
        description,
    };
    let clock = Instant::now();
    let mut endpoint = Endpoint::host_with_mode(port, options, mode, 0)
        .map_err(|e| anyhow::anyhow!("net: listening on port {port}: {e}"))?;
    #[cfg(not(target_arch = "wasm32"))]
    if kind == GameKind::Myth2
        && let Some(game_dir) = args.archive.parent().and_then(std::path::Path::parent)
    {
        let peer_hash_cache = mandrake_net::plugin_transfer::HostPluginHashCache::default();
        crate::app::shell_net::sync_host_peer_plugins_with(
            args,
            game_dir,
            &peer_hash_cache,
            &endpoint,
            None,
        );
    }
    endpoint.set_internal_messages(internal_strings(&args.archive));
    info!("net: listening on {:?}", endpoint.listen_addr());
    prepare(&mut endpoint)?;
    let deadline = Duration::from_secs_f64(args.net_timeout);
    let mut ready_since: Option<Instant> = None;
    let mut started = false;
    while clock.elapsed() < deadline {
        let now = clock.elapsed().as_millis() as u64;
        for event in endpoint.poll(now) {
            match event {
                Event::Player { player, new } => info!(
                    "net: {} player {} \"{}\" ready {}",
                    if new { "new" } else { "changed" },
                    player.id,
                    String::from_utf8_lossy(&player.name),
                    player.data.ready
                ),
                Event::Configuration {
                    flags: 0,
                    code: code::START,
                    ..
                } => {
                    return Ok(Lobbied {
                        endpoint,
                        clock,
                        midgame: false,
                    });
                }
                Event::Chat { from, chat } => info!(
                    "net: chat from {from}: {}",
                    String::from_utf8_lossy(&chat.text)
                ),
                other => tracing::debug!("net: {other:?}"),
            }
        }
        let host = endpoint.as_host_mut().expect("a host");
        for e in host.take_events() {
            match e {
                HostEvent::Arrived { .. } | HostEvent::PlayerChanged { .. } => {}
                other => info!("net: host: {other:?}"),
            }
        }
        if !started {
            let players: Vec<_> = host.topology().joined().cloned().collect();
            let ready = players.len() >= args.net_players
                && players.iter().all(|p| p.id == 0 || p.data.ready != 0);
            match (ready, ready_since) {
                (true, None) => {
                    info!("net: {} players in and ready", players.len());
                    ready_since = Some(Instant::now());
                }
                (false, Some(_)) => ready_since = None,
                _ => {}
            }
            if ready_since.is_some_and(|at| at.elapsed().as_secs_f64() >= args.net_start_after) {
                host.start(machine_ticks());
                started = true;
                info!("net: host: Start");
            }
        }
        endpoint.flush();
        endpoint.wait(Duration::from_millis(5));
    }
    anyhow::bail!("net: the players weren't in and ready in {deadline:?}")
}

fn missing_plugins(
    game_dir: &std::path::Path,
    description: &GameDescription,
    m3_catalog: Option<&mandrake_m3_in_m2::M3MapsetCatalog>,
) -> Vec<mandrake_net::game_description::Plugin> {
    let names: Vec<String> = description
        .plugins
        .0
        .iter()
        .filter(|p| !mandrake_session::m3_in_m2::is_m3_virtual_net_plugin(p))
        .map(|p| mandrake_common::mac_roman::decode(mandrake_net::player_data::until_nul(&p.name)))
        .collect();
    let mut installed: Vec<_> = crate::app::recording::plugin_infos(game_dir, &names)
        .into_iter()
        .map(|p| mandrake_net::game_description::Plugin {
            checksum: p.checksum,
            name: mandrake_common::mac_roman::encode(&p.name),
            url: mandrake_common::mac_roman::encode(&p.url),
        })
        .collect();
    if let Some(cat) = m3_catalog {
        installed.extend(
            cat.mapsets
                .iter()
                .map(mandrake_session::m3_in_m2::virtual_plugin_for_mapset),
        );
    }
    mandrake_session::net::missing_plugins(description, &installed)
}
