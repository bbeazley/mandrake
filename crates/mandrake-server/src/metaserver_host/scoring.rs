use std::collections::HashMap;

use mandrake_m3_sim::scoring::{M3PlayerRuntime, M3TeamRuntime, M3TeamScoreSnapshot};
use mandrake_m3_sim::{M3GameOutcomeKind, M3Sim, TeamCombatStats};
use mandrake_net::game_description::GameDescription;
use mandrake_net::game_kind::GameKind;
use mandrake_net::metaserver::wire::{GamePlayerTeams, GameScorePacket, MetaserverGameBlob};
use mandrake_net::player_data::PlayerData;
use mandrake_rec::m3::{M3PlayerInfo, M3RecordingHeader};
use mandrake_rec::writer::NewGameData;
use mandrake_session::metaserver::build_hosted_game_blob as session_build_hosted_game_blob;
use mandrake_session::metaserver_scoring::{
    M3GameScoreInput, M3ScorePlayerSnapshot, M3ScoreTeamRankingSnapshot, M3ScoreTeamSnapshot,
    M3TeamCombatSnapshot, Myth2RawPlayer, Myth2RawPlayerRanking, Myth2RawTeam, Myth2RawTeamRanking,
    Myth2ScoreInput, build_m3_game_player_teams, build_m3_game_score_packet,
    build_myth2_game_player_teams, build_myth2_game_score_packet,
};
use mandrake_sim::Simulation;

pub fn build_hosted_game_blob(
    description: &GameDescription,
    room_id: i16,
    locked: bool,
    in_progress: bool,
) -> MetaserverGameBlob {
    build_hosted_game_blob_for_kind(
        description,
        room_id,
        locked,
        in_progress,
        GameKind::of(description),
    )
}

pub fn build_hosted_game_blob_for_kind(
    description: &GameDescription,
    room_id: i16,
    locked: bool,
    in_progress: bool,
    game_kind: GameKind,
) -> MetaserverGameBlob {
    session_build_hosted_game_blob(description, room_id, game_kind, locked, in_progress)
}

fn myth2_raw_players_from_sim(sim: &Simulation) -> Vec<Myth2RawPlayer> {
    sim.engine
        .players
        .players
        .iter()
        .map(|pl| Myth2RawPlayer {
            id: pl.id,
            team: pl.team,
            active_team: pl.field_0b,
            observer_flag: pl.field_09,
            flags: pl.flags,
        })
        .collect()
}

pub fn game_player_teams_from_sim(
    game_id: u32,
    sim: &Simulation,
    game: Option<&NewGameData>,
) -> GamePlayerTeams {
    let players = myth2_raw_players_from_sim(sim);
    build_myth2_game_player_teams(game_id, &players, game)
}

pub fn game_score_from_sim(
    game_id: u32,
    sim: &Simulation,
    game: Option<&NewGameData>,
    host_user_id: u32,
) -> GameScorePacket {
    let players = myth2_raw_players_from_sim(sim);
    let view = sim.statistics();
    let (rebuilds, teams, team_rankings, player_rankings) = match view.as_ref() {
        Some(v) => (
            v.statistics.rebuilds,
            v.players
                .teams
                .iter()
                .map(|t| Myth2RawTeam {
                    flags: t.flags,
                    players: t.players,
                    captain_player: t.player,
                })
                .collect::<Vec<_>>(),
            v.statistics
                .team_rankings
                .iter()
                .map(|tr| Myth2RawTeamRanking {
                    team: tr.team,
                    rank: tr.rank,
                })
                .collect::<Vec<_>>(),
            v.statistics
                .player_rankings
                .iter()
                .map(|pr| Myth2RawPlayerRanking {
                    player: pr.player,
                    kills: pr.kills,
                    losses: pr.losses,
                    damage_dealt: pr.damage_dealt,
                    damage_taken: pr.damage_taken,
                })
                .collect::<Vec<_>>(),
        ),
        None => (0, Vec::new(), Vec::new(), Vec::new()),
    };
    let input = Myth2ScoreInput {
        game_type: sim.engine.game_type,
        game_options: sim.engine.game_options,
        end_code: sim.engine.game.end_code,
        current_tick: sim.current_tick,
        has_statistics: view.is_some(),
        statistics_rebuilds: rebuilds,
        players: &players,
        teams: &teams,
        team_rankings: &team_rankings,
        player_rankings: &player_rankings,
    };
    build_myth2_game_score_packet(game_id, &input, game, host_user_id)
}

fn map_m3_runtime_players(runtime_players: &[M3PlayerRuntime]) -> Vec<M3ScorePlayerSnapshot> {
    runtime_players
        .iter()
        .map(|p| M3ScorePlayerSnapshot {
            slot: p.slot,
            net_id: p.net_id,
            team: p.team,
            is_observer: p.is_observer,
            is_computer: p.is_computer,
            dropped: p.dropped,
        })
        .collect()
}

pub fn m3_game_player_teams_from_parts(
    game_id: u32,
    runtime_players: &[M3PlayerRuntime],
    header_players: &[M3PlayerInfo],
    lobby_players: &[PlayerData],
) -> GamePlayerTeams {
    let players = map_m3_runtime_players(runtime_players);
    build_m3_game_player_teams(game_id, &players, header_players, lobby_players)
}

pub fn game_player_teams_from_m3_sim(
    game_id: u32,
    sim: &M3Sim,
    header: &M3RecordingHeader,
    lobby_players: &[PlayerData],
) -> GamePlayerTeams {
    let runtime_players = if sim.mp_state.enabled {
        sim.mp_state.players.as_slice()
    } else {
        &[]
    };
    m3_game_player_teams_from_parts(game_id, runtime_players, &header.players, lobby_players)
}

#[allow(clippy::too_many_arguments)]
pub fn m3_game_score_from_parts(
    game_id: u32,
    game_type: i16,
    game_options: u32,
    time_limit: u32,
    elapsed_tick: u32,
    host_user_id: u32,
    team_rankings: &[M3TeamScoreSnapshot],
    occupied_teams: &[M3TeamRuntime],
    team_stats: &HashMap<i16, TeamCombatStats>,
    coop_victory: Option<bool>,
    runtime_players: &[M3PlayerRuntime],
    header_players: &[M3PlayerInfo],
    lobby_players: &[PlayerData],
    dropped_players: &[usize],
) -> GameScorePacket {
    let rankings: Vec<M3ScoreTeamRankingSnapshot> = team_rankings
        .iter()
        .map(|tr| M3ScoreTeamRankingSnapshot {
            team: tr.team,
            rank: tr.rank,
            eliminated: tr.eliminated,
            kills: tr.kills,
            casualties: tr.casualties,
            damage_dealt: tr.damage_dealt,
            damage_taken: tr.damage_taken,
        })
        .collect();
    let teams: Vec<M3ScoreTeamSnapshot> = occupied_teams
        .iter()
        .map(|t| M3ScoreTeamSnapshot {
            team: t.team,
            occupied: t.occupied,
            eliminated: t.eliminated,
            captain_player: t.captain_player,
        })
        .collect();
    let stats: Vec<M3TeamCombatSnapshot> = team_stats
        .iter()
        .map(|(&team, st)| M3TeamCombatSnapshot {
            team,
            kills: st.kills,
            casualties: st.casualties,
            damage_dealt: st.damage_dealt,
            damage_taken: st.damage_taken,
        })
        .collect();
    let players = map_m3_runtime_players(runtime_players);
    build_m3_game_score_packet(&M3GameScoreInput {
        game_id,
        game_type,
        game_options,
        time_limit,
        elapsed_tick,
        host_user_id,
        team_rankings: &rankings,
        occupied_teams: &teams,
        team_stats: &stats,
        coop_victory,
        runtime_players: &players,
        header_players,
        lobby_players,
        dropped_players,
    })
}

pub fn game_score_from_m3_sim(
    game_id: u32,
    sim: &M3Sim,
    header: &M3RecordingHeader,
    lobby_players: &[PlayerData],
    host_user_id: u32,
) -> GameScorePacket {
    game_score_from_m3_sim_with_dropped(game_id, sim, header, lobby_players, host_user_id, &[])
}

pub fn game_score_from_m3_sim_with_dropped(
    game_id: u32,
    sim: &M3Sim,
    header: &M3RecordingHeader,
    lobby_players: &[PlayerData],
    host_user_id: u32,
    dropped_players: &[usize],
) -> GameScorePacket {
    let runtime_players = if sim.mp_state.enabled {
        sim.mp_state.players.as_slice()
    } else {
        &[]
    };
    let coop_victory = sim
        .map_actions
        .game_outcome
        .map(|o| o.kind == M3GameOutcomeKind::Victory);
    m3_game_score_from_parts(
        game_id,
        header.game_type,
        header.game_options_flags,
        header.time_limit,
        sim.tick,
        host_user_id,
        &sim.mp_state.team_rankings,
        &sim.mp_state.teams,
        &sim.team_stats,
        coop_victory,
        runtime_players,
        &header.players,
        lobby_players,
        dropped_players,
    )
}
