use std::time::{Duration, Instant};

use mandrake_rec::CommandPacket;
use tracing::{info, warn};

use crate::args::Args;
use crate::startup::Startup;

use super::{SpectatorMatchStart, SpectatorPhase, SpectatorSession};

pub(crate) fn build_startup(
    args: &Args,
    match_start: &SpectatorMatchStart,
) -> anyhow::Result<Startup> {
    let game = mandrake_rec::writer::NewGameData(match_start.new_game_data.clone());
    let header = mandrake_rec::writer::recording_header(
        0,
        &game,
        0,
        mandrake_rec::writer::BlockSizes {
            initializers: match_start.vets.len(),
            ..Default::default()
        },
        false,
    );
    let mut data = Vec::with_capacity(header.len() + match_start.vets.len());
    data.extend_from_slice(&header);
    data.extend_from_slice(&match_start.vets);
    let name = b"Spectator";
    let film = mandrake_rec::writer::film_file(
        name,
        mandrake_rec::writer::subgroup_for_name(name, &[]),
        &data,
    );
    let interface = crate::interface_config::load(args.conf.as_deref(), args.is_headless())
        .with_menu_art(args.menu_art.clone());
    crate::startup::start_network_level(
        args,
        interface,
        film,
        mandrake_sim::net_game::NetRole::Joiner,
    )
}

pub(crate) fn run(args: &Args, mut session: SpectatorSession) -> anyhow::Result<()> {
    let timeout = if args.is_headless() {
        Some(Duration::from_secs_f64(args.net_timeout.max(1.0)))
    } else {
        None
    };
    let status = session.status();
    info!(
        "spectator: waiting for Myth II match on '{}'...",
        status.server_name
    );
    let Some(match_start) = session.wait_for_match_start(timeout)? else {
        anyhow::bail!("spectator timed out waiting for Myth II match to start");
    };
    let start = build_startup(args, &match_start)?;
    if args.is_headless() {
        return run_headless(args, start, session);
    }
    crate::app::window::run_spectator_window(args.clone(), start, session)
}

fn run_headless(args: &Args, start: Startup, mut session: SpectatorSession) -> anyhow::Result<()> {
    let mut sim = start.sim;
    let target_ticks = args.ticks;
    let deadline = Instant::now() + Duration::from_secs_f64(args.net_timeout.max(1.0));
    let mut last_poll = Instant::now();
    loop {
        session.poll();
        for cmd in session.drain_commands() {
            let pkt = CommandPacket::parse(cmd.tick, cmd.player, cmd.kind, &cmd.payload);
            sim.queue_incoming_command(pkt);
        }

        let now = Instant::now();
        let polls = (now.saturating_duration_since(last_poll).as_secs_f64() * 30.0) as u32;
        if polls > 0 {
            last_poll = now;
        }
        let steps = session.ticks_to_advance(polls.max(1));
        for _ in 0..steps {
            if sim.game_over() || (target_ticks > 0 && sim.current_tick >= target_ticks) {
                break;
            }
            sim.net_body_may_run();
            sim.step();
            session.note_sim_tick(sim.current_tick);
        }

        let status = session.status();
        if target_ticks > 0 && sim.current_tick >= target_ticks {
            info!(
                "spectator: Myth II headless reached tick {} ({} out of sync)",
                sim.current_tick,
                sim.out_of_sync.len()
            );
            break;
        }
        if matches!(
            status.phase,
            SpectatorPhase::MatchEnded | SpectatorPhase::Disconnected(_)
        ) || sim.game_over()
        {
            info!(
                "spectator: Myth II headless finished at tick {} (phase {:?}, {} out of sync)",
                sim.current_tick,
                status.phase,
                sim.out_of_sync.len()
            );
            break;
        }
        if Instant::now() >= deadline {
            warn!(
                "spectator: Myth II headless timed out at tick {}",
                sim.current_tick
            );
            break;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    session.shutdown();
    anyhow::ensure!(
        sim.out_of_sync.is_empty(),
        "spectator: {} out of sync",
        sim.out_of_sync.len()
    );
    Ok(())
}
