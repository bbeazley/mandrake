use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use mandrake_rec::CommandPacket;
use mandrake_tfl_sim::TflSim;
use mandrake_tfl_sim::net_game::NetGame;
use tracing::{info, warn};

use crate::args::Args;
use crate::tfl_game::TflReplay;
use crate::tfl_map::TflMap;

use super::{SpectatorMatchStart, SpectatorPhase, SpectatorSession, SpectatorStatus};

pub(crate) struct TflSpectatorState {
    pub(crate) session: SpectatorSession,
    pub(crate) net: NetGame,
    pub(crate) player_names: Vec<String>,
    pub(crate) game_dir: PathBuf,
    pub(crate) oos_reported: usize,
}

impl TflSpectatorState {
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
            warn!("spectator: TFL {}", oos.line_text());
            self.oos_reported += 1;
        }
    }

    pub(crate) fn player_name(&self, player: i8) -> &str {
        usize::try_from(player)
            .ok()
            .and_then(|idx| self.player_names.get(idx))
            .map_or("", String::as_str)
    }
}

pub(crate) fn load_match(
    game_dir: &Path,
    match_start: &SpectatorMatchStart,
) -> anyhow::Result<(TflMap, Option<TflReplay>, Vec<String>)> {
    let rec = mandrake_rec::tfl::TflRecording::from_bytes(&match_start.new_game_data)
        .map_err(|e| anyhow::anyhow!("spectator: invalid TFL match header: {e}"))?;
    let player_names: Vec<String> = rec.header.players.iter().map(|p| p.name.clone()).collect();
    let mesh = rec.header.parameters().mesh;
    let plugin_checksum = match_start.plugins.first().map_or(0, |p| p.checksum);
    let plugin = crate::tfl_net::resolve_plugin_path(game_dir, plugin_checksum);
    let mut map = crate::tfl_map::load_tfl_map_with_plugin(
        game_dir,
        None,
        Some(mesh.as_str().trim_end()),
        plugin.as_deref(),
    )?;
    map.film = Some(crate::tfl_map::with_game_colours(rec.header));
    map.film_bytes = Some(match_start.new_game_data.clone());
    let replay = TflReplay::new_as_with_plugin(
        game_dir,
        &map,
        crate::tfl::NETWORK_GAME_MODE,
        plugin.as_deref(),
    );
    Ok((map, replay, player_names))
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
        "spectator: waiting for TFL match on '{}'...",
        status.server_name
    );
    let Some(match_start) = session.wait_for_match_start(timeout)? else {
        anyhow::bail!("spectator timed out waiting for TFL match to start");
    };
    if args.is_headless() {
        return run_headless(args, game_dir, &match_start, session);
    }
    let (map, replay, player_names) = load_match(game_dir, &match_start)?;
    let state = TflSpectatorState::new(session, player_names, game_dir.to_path_buf());
    crate::tfl::run_tfl_spectator_window(args, map, replay, state)
}

fn run_headless(
    args: &Args,
    game_dir: &Path,
    match_start: &SpectatorMatchStart,
    mut session: SpectatorSession,
) -> anyhow::Result<()> {
    let plugin_checksum = match_start.plugins.first().map_or(0, |p| p.checksum);
    let plugin = crate::tfl_net::resolve_plugin_path(game_dir, plugin_checksum);
    let mut sim =
        TflSim::network_game_with_plugin(game_dir, plugin.as_deref(), &match_start.new_game_data)
            .map_err(|stop| anyhow::anyhow!("spectator: TFL map failed to load: {stop}"))?;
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
                .map_err(|stop| anyhow::anyhow!("spectator: TFL sim stopped: {stop}"))?;
            session.note_sim_tick(sim.tick);
        }

        let status = session.status();
        if target_ticks > 0 && sim.tick >= target_ticks {
            info!(
                "spectator: TFL headless reached tick {} ({} out of sync)",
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
                "spectator: TFL headless finished at tick {} (phase {:?}, {} out of sync)",
                sim.tick,
                status.phase,
                net.out_of_sync.len()
            );
            break;
        }
        if Instant::now() >= deadline {
            warn!("spectator: TFL headless timed out at tick {}", sim.tick);
            break;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    session.shutdown();
    anyhow::ensure!(
        net.out_of_sync.is_empty(),
        "spectator: TFL {} out of sync",
        net.out_of_sync.len()
    );
    Ok(())
}
