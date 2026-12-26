use crate::args::Args;
use crate::clock::Instant;
use crate::game_speed::{GameMode, GameSpeed, NORMAL_INDEX};
use mandrake_session::net_game::PollClock;
use mandrake_sim::Simulation;
use std::time::Duration;
use tracing::{info, warn};

use super::play::game_save_info;
use super::{
    NetPlay, STRING_HOST_LOST, STRING_PLAYER_LEFT, SimNet, chat_shown, chats, dropped_players,
    host_and_wait, join_and_wait, networking_string, networking_strings, save,
};

const HOST_POSTGAME: Duration = Duration::from_secs(2);

pub(crate) fn run_headless_join(args: Args) -> anyhow::Result<()> {
    let started = Instant::now();
    let net = join_and_wait(&args)?;
    run_headless_game(args, net, started)
}

pub(crate) fn run_headless_host(args: Args) -> anyhow::Result<()> {
    let started = Instant::now();
    let net = host_and_wait(&args)?;
    run_headless_game(args, net, started)
}

fn run_headless_game(args: Args, mut net: NetPlay, started: Instant) -> anyhow::Result<()> {
    let interface = crate::interface_config::load(args.conf.as_deref(), true)
        .with_menu_art(args.menu_art.clone());
    let start = crate::startup::start_network_level(&args, interface, net.film_header(), net.role)?;
    let names = start.film_names.clone();
    let strings = networking_strings(&args.archive);
    let mut sim = start.sim;
    info!(
        "net: the players by game player: {:?}, local player {}",
        names
            .iter()
            .map(|(n, _)| String::from_utf8_lossy(&n.0).into_owned())
            .collect::<Vec<_>>(),
        sim.local_player()
    );
    info!(
        "net: the map {} is loaded in {} ms",
        start.mesh_name,
        started.elapsed().as_millis()
    );
    sim.recorded_commands = Some(Vec::new());
    net.map_loaded();
    let mut speed = GameSpeed::new(GameMode::Network, false, NORMAL_INDEX);
    let mut clock = PollClock::new(net.elapsed());
    let deadline = Duration::from_secs_f64(args.net_timeout);
    let frame = Duration::from_micros(4167);
    let mut film_written = false;
    while started.elapsed() < deadline {
        let begun = Instant::now();
        let news = net.poll(&mut sim);
        if news.started {
            info!("net: the game begins");
            clock = PollClock::new(net.elapsed());
        }
        if news.host_lost && !net.ended {
            let line = networking_string(&strings, STRING_HOST_LOST, b"");
            println!("{}", String::from_utf8_lossy(&line));
            write_film(&args, &net, &mut sim)?;
            anyhow::bail!("net: the host is gone");
        }
        let clock_polls = if net.started {
            clock.polls(net.elapsed())
        } else {
            0
        };
        let polls = net.catch_up_polls(&sim).unwrap_or(clock_polls);
        let mut bodies = net.frame(&mut sim, &mut speed, polls);
        let step = bodies.step;
        while bodies.next_body(&mut SimNet(&mut sim)) {
            let dropped = dropped_players(&sim);
            let chats = chats(&sim);
            let tick = sim.current_tick;
            crate::film_report::step(&mut sim);
            net.after_body(&mut sim);
            if args.net_save_at == Some(tick) {
                write_net_save(&args, &net, &sim)?;
            }
            if let Some(at) = args.net_detach_at {
                if tick == at {
                    detach_own_units(&mut sim);
                }
                if tick == at || tick == at + 150 {
                    log_owners(&sim);
                }
            }
            for (sender, flags, text) in chats {
                let (shown, _) = chat_shown(&sim, sender, flags);
                info!(
                    "chat from player {sender} (flags {flags}) at tick {tick}: {}{}",
                    String::from_utf8_lossy(&text),
                    if shown {
                        ""
                    } else {
                        " (not shown: another team's)"
                    }
                );
            }
            for player in dropped {
                let name = names.get(player).map(|n| n.0.0.clone()).unwrap_or_default();
                let line = networking_string(&strings, STRING_PLAYER_LEFT, &name);
                info!("console: {}", String::from_utf8_lossy(&line));
            }
        }
        if sim.game_over() {
            sim.end_recording();
        }
        net.after_batch(&mut sim, step);
        if let Some(stop) = &sim.engine_stop {
            warn!("net: the sim stopped at tick {}: {stop}", sim.current_tick);
        }
        let over = sim.engine.game.game_over;
        if over && !film_written {
            film_written = true;
            write_film(&args, &net, &mut sim)?;
            net.map_over();
        }
        if net.ended || (film_written && net.end_given_up()) {
            info!(
                "net: done at tick {}: {} commands received, {} sent, {} out of sync, lead {}",
                sim.current_tick,
                net.received,
                net.sent,
                sim.out_of_sync.len(),
                net.gate.lead
            );
            net.log_orders();
            let oos = sim.out_of_sync.len();
            if net.is_host() {
                let until = Instant::now() + HOST_POSTGAME;
                while Instant::now() < until {
                    net.poll_lobby();
                    net.endpoint.wait(Duration::from_millis(10));
                }
            }
            net.leave();
            if oos > 0 {
                anyhow::bail!("net: {oos} out of sync");
            }
            return Ok(());
        }
        if let Some(rest) = frame.checked_sub(begun.elapsed()) {
            net.endpoint.wait(rest);
        }
    }
    if net.started && !film_written {
        write_film(&args, &net, &mut sim)?;
    }
    anyhow::bail!("net: --net-timeout ran out at tick {}", sim.current_tick)
}

fn detach_own_units(sim: &mut Simulation) {
    let w = &sim.engine;
    let local = w.local_player;
    let selection: Vec<usize> = (0..w.monsters.len())
        .filter(|&i| w.monsters[i].owner == local && w.monsters[i].identifier != -1)
        .collect();
    let target = match sim.detach_units(&selection) {
        mandrake_sim::net_game::DetachUnits::To(t) => Some(t),
        mandrake_sim::net_game::DetachUnits::Choose(rows) => rows.first().copied(),
        mandrake_sim::net_game::DetachUnits::Nothing => None,
    };
    info!(
        "net-detach: player {local} gives {} units at tick {} to {target:?} (teammates {:?})",
        selection.len(),
        sim.current_tick,
        sim.teammates()
    );
    if let Some(t) = target {
        sim.queue_detach(&selection, t, false);
    }
}

fn log_owners(sim: &Simulation) {
    let w = &sim.engine;
    let mut owners = std::collections::BTreeMap::<i16, usize>::new();
    for m in &w.monsters {
        if m.identifier != -1 {
            *owners.entry(m.owner).or_default() += 1;
        }
    }
    let captain = usize::try_from(w.local_player)
        .ok()
        .and_then(|p| w.players.players.get(p))
        .and_then(|p| usize::try_from(p.team).ok())
        .and_then(|t| w.players.teams.get(t))
        .map(|t| t.player);
    info!(
        "net-detach: monsters by owner at tick {}: {owners:?} (local player {}, its team's captain {captain:?})",
        sim.current_tick, w.local_player
    );
}

fn write_net_save(args: &Args, net: &NetPlay, sim: &Simulation) -> anyhow::Result<()> {
    let Some(path) = &args.net_save else {
        return Ok(());
    };
    let Some(game) = &net.game else {
        anyhow::bail!("net: no new-game data for the save");
    };
    let (is_coop, mesh) = game_save_info(Some(game));
    let coop = net.is_host() && is_coop;
    if !save::may_save(sim, coop, mesh) {
        warn!(
            "net: no save at tick {}: only the co-op host saves (can_save_game)",
            sim.current_tick
        );
        return Ok(());
    }
    let commands = sim.recorded_commands.clone().unwrap_or_default();
    let header = mandrake_rec::saved_game::SavedGameHeader {
        snapshot_width: mandrake_rec::saved_game::SNAPSHOT_WIDTH as i16,
        snapshot_height: mandrake_rec::saved_game::SNAPSHOT_HEIGHT as i16,
        snapshot_format: mandrake_rec::saved_game::SNAPSHOT_FORMAT_32_BIT,
        observer_x: 0,
        observer_y: 0,
        observer_facing: 0,
        observer_zoom: 0x10000,
        console: vec![
            mandrake_rec::saved_game::ConsoleLine {
                kind: 0,
                text: Vec::new(),
            };
            mandrake_rec::saved_game::CONSOLE_LINES
        ],
        console_count: 0,
    };
    let data = save::saved_game_file(game, &commands, sim.current_tick, &header);
    let name = b"Network Save";
    let file = mandrake_rec::writer::save_file(
        name,
        mandrake_rec::writer::subgroup_for_name(name, &[]),
        &data,
    );
    std::fs::write(path, file)?;
    info!(
        "net: saved the game at tick {} with {} commands: {}",
        sim.current_tick,
        commands.len(),
        path.display()
    );
    Ok(())
}

fn write_film(args: &Args, net: &NetPlay, sim: &mut Simulation) -> anyhow::Result<()> {
    let commands = sim.recorded_commands.clone().unwrap_or_default();
    let Some(game) = &net.game else {
        anyhow::bail!("net: no new-game data for the film");
    };
    let data = crate::app::recording::network_film(game, &commands, sim.current_tick);
    info!(
        "net: the film ends at tick {} with {} commands",
        sim.current_tick,
        commands.len()
    );
    if let Some(mut file) = crate::app::recording::FilmFile::for_archive(&args.archive) {
        file.write(&data);
    }
    if let Some(path) = &args.net_film {
        let name = b"Last Recording";
        let file = mandrake_rec::writer::film_file(
            name,
            mandrake_rec::writer::subgroup_for_name(name, &[]),
            &data,
        );
        std::fs::write(path, file)?;
        info!("net: wrote {}", path.display());
    }
    Ok(())
}
