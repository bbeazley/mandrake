use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use mandrake_m3_sim::M3Sim;
use mandrake_m3_sim::net_game::NetGame;
use mandrake_rec::CommandPacket;
use mandrake_rec::m3::M3Recording;
use tracing::{info, warn};

use crate::args::Args;
use crate::m3::map::{M3Map, load_m3_map_by_id_with_options};

use super::{SpectatorMatchStart, SpectatorPhase, SpectatorSession, SpectatorStatus};

pub(crate) struct M3SpectatorState {
    pub(crate) session: SpectatorSession,
    pub(crate) net: NetGame,
    pub(crate) player_names: Vec<String>,
    pub(crate) game_dir: PathBuf,
    pub(crate) oos_reported: usize,
}

impl M3SpectatorState {
    pub(crate) fn new(
        session: SpectatorSession,
        player_names: Vec<String>,
        game_dir: PathBuf,
    ) -> Self {
        Self {
            session,
            net: NetGame::new(-1, 0),
            player_names,
            game_dir,
            oos_reported: 0,
        }
    }

    pub(crate) fn status(&self) -> SpectatorStatus {
        self.session.status()
    }

    pub(crate) fn poll_and_queue(&mut self) {
        self.session.poll();
        for cmd in self.session.drain_commands() {
            let pkt = CommandPacket::parse(cmd.tick, cmd.player, cmd.kind, &cmd.payload);
            self.net.queue_incoming_command(pkt);
        }
        while self.oos_reported < self.net.out_of_sync.len() {
            let oos = &self.net.out_of_sync[self.oos_reported];
            warn!("spectator: Myth III {}", oos.line_text());
            self.oos_reported += 1;
        }
    }

    pub(crate) fn player_name(&self, player: i8) -> &str {
        usize::try_from(player)
            .ok()
            .and_then(|idx| self.player_names.get(idx))
            .map_or("Player", String::as_str)
    }
}

pub(crate) fn load_match(
    game_dir: &Path,
    match_start: &SpectatorMatchStart,
) -> anyhow::Result<(M3Map, M3Sim, Vec<String>)> {
    let rec = M3Recording::from_bytes(&match_start.new_game_data)
        .map_err(|e| anyhow::anyhow!("spectator: invalid Myth III match header: {e}"))?;
    let player_names: Vec<String> = rec.header.players.iter().map(|p| p.name.clone()).collect();
    let plugins: Vec<String> = rec
        .header
        .active_plugins
        .iter()
        .map(|p| p.name.clone())
        .collect();
    let map = load_m3_map_by_id_with_options(game_dir, rec.header.mesh_tag_id, &plugins, false)?;
    let sim = M3Sim::new_network(&map.archive, rec.header)
        .map_err(|stop| anyhow::anyhow!("spectator: Myth III sim init stopped: {stop}"))?;
    Ok((map, sim, player_names))
}

pub(crate) fn run(
    args: &Args,
    game_dir: &Path,
    mut session: SpectatorSession,
) -> anyhow::Result<()> {
    let timeout = if args.is_headless() {
        Some(Duration::from_secs_f64(args.net_timeout.max(1.0)))
    } else {
        None
    };
    let status = session.status();
    info!(
        "spectator: waiting for Myth III match on '{}'...",
        status.server_name
    );
    let Some(match_start) = session.wait_for_match_start(timeout)? else {
        anyhow::bail!("spectator timed out waiting for Myth III match to start");
    };
    let (map, sim, player_names) = load_match(game_dir, &match_start)?;
    if args.is_headless() {
        return run_headless(args, sim, session);
    }
    let state = M3SpectatorState::new(session, player_names, game_dir.to_path_buf());
    crate::m3::run_m3_spectator_window(args, map, sim, state)
}

fn run_headless(args: &Args, mut sim: M3Sim, mut session: SpectatorSession) -> anyhow::Result<()> {
    let mut net = NetGame::new(-1, 0);
    let target_ticks = args.ticks;
    let deadline = Instant::now() + Duration::from_secs_f64(args.net_timeout.max(1.0));
    let mut last_poll = Instant::now();

    loop {
        session.poll();
        for cmd in session.drain_commands() {
            let pkt = CommandPacket::parse(cmd.tick, cmd.player, cmd.kind, &cmd.payload);
            net.queue_incoming_command(pkt);
        }

        let now = Instant::now();
        let polls = (now.saturating_duration_since(last_poll).as_secs_f64() * 30.0) as u32;
        if polls > 0 {
            last_poll = now;
        }
        let steps = session.ticks_to_advance(polls.max(1));
        for _ in 0..steps {
            if sim.game_over() || (target_ticks > 0 && sim.tick >= target_ticks) {
                break;
            }
            net.body(&mut sim)
                .map_err(|stop| anyhow::anyhow!("spectator: Myth III sim stopped: {stop}"))?;
            session.note_sim_tick(sim.tick);
        }

        let status = session.status();
        if target_ticks > 0 && sim.tick >= target_ticks {
            info!(
                "spectator: Myth III headless reached tick {} ({} out of sync)",
                sim.tick,
                net.out_of_sync.len()
            );
            break;
        }
        if matches!(
            status.phase,
            SpectatorPhase::MatchEnded | SpectatorPhase::Disconnected(_)
        ) || sim.game_over()
        {
            info!(
                "spectator: Myth III headless finished at tick {} (phase {:?}, {} out of sync)",
                sim.tick,
                status.phase,
                net.out_of_sync.len()
            );
            break;
        }
        if Instant::now() >= deadline {
            warn!(
                "spectator: Myth III headless timed out at tick {}",
                sim.tick
            );
            break;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    session.shutdown();
    anyhow::ensure!(
        net.out_of_sync.is_empty(),
        "spectator: Myth III {} out of sync",
        net.out_of_sync.len()
    );
    Ok(())
}
