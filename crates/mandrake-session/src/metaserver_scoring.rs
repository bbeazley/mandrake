use std::collections::BTreeSet;

use mandrake_net::metaserver::wire::{
    GamePlayerTeamEntry, GamePlayerTeams, GameScorePacket, GameScorePlayer, NO_METASERVER_ID,
    TEAM_ENTRY_BOT, TeamResult,
};
use mandrake_net::ours::{BOT_MARK, SERVER_MARK, is_bot_record};
use mandrake_net::player_data::{
    GAMEPLAY_VERSION, M3_PLAYER_VERSION, PLAYER_DATA_SIZE, PlayerData, TFL_PLAYER_VERSION,
    until_nul,
};
use mandrake_rec::CommandPacket;
use mandrake_rec::header::MonsterInitializer;
use mandrake_rec::m3::M3PlayerInfo;
use mandrake_rec::tfl::TflFilmPlayer;
use mandrake_rec::writer::{
    BlockSizes, MAX_BLOCK_BYTES, NewGameData, initializer_block, recording_header,
};

pub const RECORDING_HEADER_CHUNK_SIZE: usize = 1024;

const NEW_GAME_TIME_LIMIT_OFFSET: usize = 0x08;
const NEW_GAME_PLAYER_COUNT_OFFSET: usize = 0x22c;
const NEW_GAME_PLAYERS_OFFSET: usize = 0x230;
const MAX_NEW_GAME_PLAYERS: usize = 16;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ScorePlayerSnapshot {
    pub sim_index: usize,
    pub net_id: i32,
    pub team_index: i16,
    pub is_observer: bool,
    pub dropped: bool,
    pub units_killed: i32,
    pub units_lost: i32,
    pub damage_given: i32,
    pub damage_taken: i32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ScoreTeamRankingSnapshot {
    pub team: i16,
    pub rank: i16,
    pub eliminated: bool,
    /// The captain's `sim_index`.
    pub captain: Option<usize>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct GameScoreSnapshot {
    pub game_type: i16,
    pub coop_lost: bool,
    pub elapsed_time: i32,
    pub has_statistics: bool,
    pub team_rankings: Vec<ScoreTeamRankingSnapshot>,
    pub players: Vec<ScorePlayerSnapshot>,
}

pub fn player_records_from_new_game(game: &NewGameData) -> Vec<PlayerData> {
    let Some(count_bytes) = game
        .0
        .get(NEW_GAME_PLAYER_COUNT_OFFSET..NEW_GAME_PLAYER_COUNT_OFFSET + 2)
    else {
        return Vec::new();
    };
    let count =
        usize::from(u16::from_be_bytes([count_bytes[0], count_bytes[1]])).min(MAX_NEW_GAME_PLAYERS);
    let mut out = Vec::with_capacity(count);
    for i in 0..count {
        let start = NEW_GAME_PLAYERS_OFFSET + i * PLAYER_DATA_SIZE;
        let Some(slice) = game.0.get(start..start + PLAYER_DATA_SIZE) else {
            break;
        };
        if let Ok(pd) = PlayerData::read(slice) {
            out.push(pd);
        }
    }
    out
}

fn is_server_or_observer_record(r: &PlayerData) -> bool {
    r.field_22 == SERVER_MARK || (r.flags & 0x40) != 0
}

pub fn decode_myth2_player_name(raw: &[u8]) -> String {
    let trimmed = until_nul(raw);
    let mut cleaned = Vec::with_capacity(trimmed.len());
    let mut i = 0;
    while i < trimmed.len() {
        let a = trimmed[i];
        let b = trimmed.get(i + 1).copied().unwrap_or(0);
        if a == b'|' && b != 0 && b != b'\r' {
            i += 2;
            if b == b'|' {
                cleaned.push(b'|');
            }
            continue;
        }
        cleaned.push(a);
        i += 1;
    }
    mandrake_rec::mac_roman::decode(&cleaned).trim().to_owned()
}

fn resolve_player_records_3pass(
    records: &[PlayerData],
    slots: &[(usize, i32, bool, bool)],
    player_names: Option<&[&[u8]]>,
) -> Vec<Option<usize>> {
    let mut matched = vec![None; slots.len()];
    let mut used = vec![false; records.len()];

    let slot_name = |slot: usize| -> Option<String> {
        player_names
            .and_then(|names| names.get(slot).copied())
            .map(decode_myth2_player_name)
            .filter(|s| !s.is_empty())
    };
    let name_matches =
        |r: &PlayerData, target: &str| decode_myth2_player_name(&r.appearance.name) == target;
    let record_compatible =
        |r: &PlayerData, slot_is_obs: bool| slot_is_obs || !is_server_or_observer_record(r);

    // Pass 1: undropped players with non-zero net_id.
    for (idx, &(sim_index, net_id, is_obs, dropped)) in slots.iter().enumerate() {
        if dropped || net_id == 0 {
            continue;
        }
        let rec_idx = records
            .get(sim_index)
            .filter(|r| !used[sim_index] && r.net_id == net_id && record_compatible(r, is_obs))
            .map(|_| sim_index)
            .or_else(|| {
                records
                    .iter()
                    .enumerate()
                    .find(|&(i, r)| !used[i] && r.net_id == net_id && record_compatible(r, is_obs))
                    .map(|(i, _)| i)
            });
        if let Some(i) = rec_idx {
            matched[idx] = Some(i);
            used[i] = true;
        }
    }

    // Pass 2: undropped players with net_id == 0 (host player or dedicated server observer).
    for (idx, &(sim_index, net_id, is_obs, dropped)) in slots.iter().enumerate() {
        if matched[idx].is_some() || dropped || net_id != 0 {
            continue;
        }
        let target_name = slot_name(sim_index);
        let rec_idx = target_name
            .as_deref()
            .and_then(|name| {
                records
                    .iter()
                    .enumerate()
                    .find(|&(i, r)| {
                        !used[i]
                            && r.net_id == 0
                            && record_compatible(r, is_obs)
                            && name_matches(r, name)
                    })
                    .map(|(i, _)| i)
            })
            .or_else(|| {
                records
                    .get(sim_index)
                    .filter(|r| !used[sim_index] && r.net_id == 0 && record_compatible(r, is_obs))
                    .map(|_| sim_index)
            })
            .or_else(|| {
                if is_obs {
                    records
                        .iter()
                        .enumerate()
                        .find(|&(i, r)| {
                            !used[i] && r.net_id == 0 && is_server_or_observer_record(r)
                        })
                        .map(|(i, _)| i)
                } else {
                    None
                }
            })
            .or_else(|| {
                records
                    .iter()
                    .enumerate()
                    .find(|&(i, r)| !used[i] && r.net_id == 0 && record_compatible(r, is_obs))
                    .map(|(i, _)| i)
            })
            .or_else(|| {
                target_name.as_deref().and_then(|name| {
                    records
                        .iter()
                        .enumerate()
                        .find(|&(i, r)| {
                            !used[i] && record_compatible(r, is_obs) && name_matches(r, name)
                        })
                        .map(|(i, _)| i)
                })
            });
        if let Some(i) = rec_idx {
            matched[idx] = Some(i);
            used[i] = true;
        }
    }

    // Pass 3: remaining / dropped players (whose runtime net_id was zeroed on drop).
    for (idx, &(sim_index, net_id, is_obs, _dropped)) in slots.iter().enumerate() {
        if matched[idx].is_some() {
            continue;
        }
        let target_name = slot_name(sim_index);
        let rec_idx = (net_id != 0)
            .then(|| {
                records
                    .get(sim_index)
                    .filter(|r| {
                        !used[sim_index] && r.net_id == net_id && record_compatible(r, is_obs)
                    })
                    .map(|_| sim_index)
                    .or_else(|| {
                        records
                            .iter()
                            .enumerate()
                            .find(|&(i, r)| {
                                !used[i] && r.net_id == net_id && record_compatible(r, is_obs)
                            })
                            .map(|(i, _)| i)
                    })
            })
            .flatten()
            .or_else(|| {
                if let Some(name) = target_name.as_deref() {
                    records
                        .iter()
                        .enumerate()
                        .find(|&(i, r)| {
                            !used[i]
                                && r.field_02 == 0
                                && record_compatible(r, is_obs)
                                && name_matches(r, name)
                        })
                        .map(|(i, _)| i)
                } else {
                    records
                        .get(sim_index)
                        .filter(|r| {
                            !used[sim_index] && r.field_02 == 0 && record_compatible(r, is_obs)
                        })
                        .map(|_| sim_index)
                        .or_else(|| {
                            let mut cands = records.iter().enumerate().filter(|&(i, r)| {
                                !used[i] && r.field_02 == 0 && record_compatible(r, is_obs)
                            });
                            let first = cands.next()?.0;
                            cands.next().is_none().then_some(first)
                        })
                }
            });
        if let Some(i) = rec_idx {
            matched[idx] = Some(i);
            used[i] = true;
        }
    }

    matched
}

pub fn resolve_myth2_player_records(
    records: &[PlayerData],
    players: &[Myth2RawPlayer],
    player_names: Option<&[&[u8]]>,
) -> Vec<Option<usize>> {
    let slots: Vec<(usize, i32, bool, bool)> = players
        .iter()
        .enumerate()
        .map(|(slot, pl)| (slot, pl.id, pl.is_observer(), pl.is_dropped()))
        .collect();
    resolve_player_records_3pass(records, &slots, player_names)
}

/// The player's record in the game's player list: by sim index when it matches the net id, else by net id.
fn player_record(sim_index: usize, net_id: i32, records: &[PlayerData]) -> Option<&PlayerData> {
    records
        .get(sim_index)
        .filter(|p| p.net_id == net_id)
        .or_else(|| records.iter().find(|p| p.net_id == net_id))
}

pub fn resolve_player_metaserver_id(sim_index: usize, net_id: i32, records: &[PlayerData]) -> i32 {
    if let Some(pd) = records
        .get(sim_index)
        .filter(|p| p.net_id == net_id && p.metaserver != 0)
        .or_else(|| {
            records
                .iter()
                .find(|p| p.net_id == net_id && p.metaserver != 0)
        })
    {
        return pd.metaserver_id;
    }
    0
}

/// The id to put in a score packet, which needs to tell an unknown player from user 0.
pub fn score_metaserver_id(sim_index: usize, net_id: i32, records: &[PlayerData]) -> i32 {
    match resolve_player_metaserver_id(sim_index, net_id, records) {
        id if id > 0 => id,
        _ => NO_METASERVER_ID,
    }
}

fn record_score_metaserver_id(record: Option<&PlayerData>) -> i32 {
    match record {
        Some(r) if !is_bot_record(r) && r.metaserver != 0 && r.metaserver_id > 0 => r.metaserver_id,
        _ => NO_METASERVER_ID,
    }
}

pub fn build_game_player_teams(
    game_id: u32,
    players: &[ScorePlayerSnapshot],
    game: Option<&NewGameData>,
) -> GamePlayerTeams {
    build_game_player_teams_with_names(game_id, players, None, game)
}

pub fn build_game_player_teams_with_names(
    game_id: u32,
    players: &[ScorePlayerSnapshot],
    player_names: Option<&[&[u8]]>,
    game: Option<&NewGameData>,
) -> GamePlayerTeams {
    let records = game.map(player_records_from_new_game).unwrap_or_default();
    let slots: Vec<(usize, i32, bool, bool)> = players
        .iter()
        .map(|pl| (pl.sim_index, pl.net_id, pl.is_observer, pl.dropped))
        .collect();
    let resolved = resolve_player_records_3pass(&records, &slots, player_names);
    let mut teams = Vec::new();
    for (idx, pl) in players.iter().enumerate() {
        let rec = resolved[idx].and_then(|i| records.get(i));
        if pl.is_observer || rec.is_some_and(is_server_or_observer_record) {
            continue;
        }
        let is_bot = rec.is_some_and(is_bot_record);
        let meta_id = record_score_metaserver_id(rec);
        let player_id = if meta_id > 0 && !is_bot {
            meta_id as u32
        } else {
            NO_METASERVER_ID as u32
        };
        teams.push(GamePlayerTeamEntry {
            player_id,
            team_index: pl.team_index,
            unused: if is_bot { TEAM_ENTRY_BOT } else { 0 },
        });
    }
    GamePlayerTeams {
        game_id,
        flags: 0,
        teams,
    }
}

pub fn build_game_score_packet(
    game_id: u32,
    snapshot: &GameScoreSnapshot,
    game: Option<&NewGameData>,
    host_user_id: u32,
) -> GameScorePacket {
    build_game_score_packet_with_names(game_id, snapshot, None, game, host_user_id)
}

pub fn build_game_score_packet_with_names(
    game_id: u32,
    snapshot: &GameScoreSnapshot,
    player_names: Option<&[&[u8]]>,
    game: Option<&NewGameData>,
    host_user_id: u32,
) -> GameScorePacket {
    let records = game.map(player_records_from_new_game).unwrap_or_default();
    let time_limit = game
        .and_then(|g| {
            g.0.get(NEW_GAME_TIME_LIMIT_OFFSET..NEW_GAME_TIME_LIMIT_OFFSET + 4)
        })
        .map_or(0, |b| i32::from_be_bytes([b[0], b[1], b[2], b[3]]));
    let mut packet = GameScorePacket {
        game_id,
        game_type: snapshot.game_type.max(0) as u16,
        game_version: u32::from(GAMEPLAY_VERSION),
        time_limit,
        elapsed_time: snapshot.elapsed_time,
        host_player_id: if host_user_id > 0 {
            host_user_id as i32
        } else {
            -1
        },
        ..GameScorePacket::default()
    };

    if !snapshot.has_statistics {
        return packet;
    }

    let slots: Vec<(usize, i32, bool, bool)> = snapshot
        .players
        .iter()
        .map(|pl| (pl.sim_index, pl.net_id, pl.is_observer, pl.dropped))
        .collect();
    let resolved = resolve_player_records_3pass(&records, &slots, player_names);

    let mut players = Vec::new();
    for (idx, pl) in snapshot.players.iter().enumerate() {
        let rec = resolved[idx].and_then(|i| records.get(i));
        if pl.is_observer || rec.is_some_and(is_server_or_observer_record) {
            continue;
        }
        players.push(GameScorePlayer {
            team_index: pl.team_index,
            finished: u16::from(!pl.dropped),
            time_played: snapshot.elapsed_time,
            units_killed: pl.units_killed,
            units_lost: pl.units_lost,
            damage_given: pl.damage_given,
            damage_taken: pl.damage_taken,
            metaserver_id: record_score_metaserver_id(rec),
        });
    }
    packet.player_count = players.len() as u16;
    packet.players = players;
    let teams = snapshot
        .team_rankings
        .iter()
        .map(|tr| TeamResult {
            team: tr.team,
            rank: tr.rank,
            eliminated: tr.eliminated,
            captain: tr.captain.and_then(|captain| {
                let (idx, pl) = snapshot
                    .players
                    .iter()
                    .enumerate()
                    .find(|(_, p)| p.sim_index == captain)?;
                let rec = resolved[idx].and_then(|i| records.get(i));
                if pl.is_observer || rec.is_some_and(is_server_or_observer_record) {
                    return None;
                }
                Some(record_score_metaserver_id(rec))
            }),
        })
        .collect();
    packet.set_teams(teams);
    if snapshot.coop_lost {
        packet.set_coop_loss();
    }
    packet
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Myth2RawPlayer {
    pub id: i32,
    pub team: i8,
    pub active_team: i8,
    pub observer_flag: u8,
    pub flags: u8,
}

impl Myth2RawPlayer {
    pub const fn resolved_team(self) -> i16 {
        if self.active_team >= 0 {
            self.active_team as i16
        } else {
            self.team as i16
        }
    }

    pub const fn is_observer(self) -> bool {
        self.observer_flag != 0 || (self.flags & 0x40) != 0
    }

    pub const fn is_dropped(self) -> bool {
        self.flags & 4 != 0
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Myth2RawTeam {
    pub flags: u16,
    pub players: u8,
    pub captain_player: i16,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Myth2RawTeamRanking {
    pub team: i16,
    pub rank: i16,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Myth2RawPlayerRanking {
    pub player: i16,
    pub kills: i32,
    pub losses: i32,
    pub damage_dealt: i32,
    pub damage_taken: i32,
}

#[derive(Debug, Clone, Default)]
pub struct Myth2ScoreInput<'a> {
    pub game_type: i16,
    pub game_options: u32,
    pub end_code: i16,
    pub current_tick: u32,
    pub has_statistics: bool,
    pub statistics_rebuilds: i16,
    pub players: &'a [Myth2RawPlayer],
    pub teams: &'a [Myth2RawTeam],
    pub team_rankings: &'a [Myth2RawTeamRanking],
    pub player_rankings: &'a [Myth2RawPlayerRanking],
}

pub fn build_myth2_game_player_teams(
    game_id: u32,
    players: &[Myth2RawPlayer],
    game: Option<&NewGameData>,
) -> GamePlayerTeams {
    build_myth2_game_player_teams_with_names(game_id, players, None, game)
}

pub fn build_myth2_game_player_teams_with_names(
    game_id: u32,
    players: &[Myth2RawPlayer],
    player_names: Option<&[&[u8]]>,
    game: Option<&NewGameData>,
) -> GamePlayerTeams {
    let snapshots: Vec<ScorePlayerSnapshot> = players
        .iter()
        .enumerate()
        .map(|(idx, pl)| ScorePlayerSnapshot {
            sim_index: idx,
            net_id: pl.id,
            team_index: pl.resolved_team(),
            is_observer: pl.is_observer(),
            dropped: pl.is_dropped(),
            ..ScorePlayerSnapshot::default()
        })
        .collect();
    build_game_player_teams_with_names(game_id, &snapshots, player_names, game)
}

pub fn build_myth2_game_score_packet(
    game_id: u32,
    input: &Myth2ScoreInput<'_>,
    game: Option<&NewGameData>,
    host_user_id: u32,
) -> GameScorePacket {
    build_myth2_game_score_packet_with_names(game_id, input, None, game, host_user_id)
}

pub fn build_myth2_game_score_packet_with_names(
    game_id: u32,
    input: &Myth2ScoreInput<'_>,
    player_names: Option<&[&[u8]]>,
    game: Option<&NewGameData>,
    host_user_id: u32,
) -> GameScorePacket {
    let mut snapshot = GameScoreSnapshot {
        game_type: input.game_type,
        coop_lost: input.game_options & mandrake_common::game_options::COOPERATIVE != 0
            && input.end_code != 1,
        elapsed_time: input.current_tick as i32,
        has_statistics: input.has_statistics,
        team_rankings: Vec::new(),
        players: Vec::new(),
    };
    if input.has_statistics {
        let rankings_initialized = !input.team_rankings.is_empty()
            && (input.statistics_rebuilds != 0
                || input.team_rankings.len() <= 1
                || input.team_rankings.iter().any(|tr| tr.team != 0));
        snapshot.team_rankings = if rankings_initialized {
            input
                .team_rankings
                .iter()
                .map(|tr| {
                    let team = usize::try_from(tr.team)
                        .ok()
                        .and_then(|team_idx| input.teams.get(team_idx));
                    ScoreTeamRankingSnapshot {
                        team: tr.team,
                        rank: tr.rank,
                        eliminated: team.is_some_and(|t| t.flags & 1 != 0),
                        captain: team.and_then(|t| usize::try_from(t.captain_player).ok()),
                    }
                })
                .collect()
        } else {
            input
                .teams
                .iter()
                .enumerate()
                .filter(|(_, t)| t.players > 0)
                .map(|(team_idx, t)| ScoreTeamRankingSnapshot {
                    team: team_idx as i16,
                    rank: 0,
                    eliminated: t.flags & 1 != 0,
                    captain: usize::try_from(t.captain_player).ok(),
                })
                .collect()
        };
        snapshot.players = input
            .players
            .iter()
            .enumerate()
            .map(|(idx, pl)| {
                let ranking = input
                    .player_rankings
                    .iter()
                    .find(|r| r.player == idx as i16)
                    .copied()
                    .unwrap_or_default();
                ScorePlayerSnapshot {
                    sim_index: idx,
                    net_id: pl.id,
                    team_index: pl.resolved_team(),
                    is_observer: pl.is_observer(),
                    dropped: pl.is_dropped(),
                    units_killed: ranking.kills,
                    units_lost: ranking.losses,
                    damage_given: ranking.damage_dealt,
                    damage_taken: ranking.damage_taken,
                }
            })
            .collect();
    }
    build_game_score_packet_with_names(game_id, &snapshot, player_names, game, host_user_id)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct M3ScorePlayerSnapshot {
    pub slot: usize,
    pub net_id: i32,
    pub team: i16,
    pub is_observer: bool,
    pub is_computer: bool,
    pub dropped: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct M3ScoreTeamRankingSnapshot {
    pub team: i16,
    pub rank: i16,
    pub eliminated: bool,
    pub kills: u32,
    pub casualties: u32,
    pub damage_dealt: u32,
    pub damage_taken: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct M3ScoreTeamSnapshot {
    pub team: i16,
    pub occupied: bool,
    pub eliminated: bool,
    pub captain_player: i16,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct M3TeamCombatSnapshot {
    pub team: i16,
    pub kills: u32,
    pub casualties: u32,
    pub damage_dealt: u32,
    pub damage_taken: u32,
}

#[derive(Debug, Clone, Default)]
pub struct M3GameScoreInput<'a> {
    pub game_id: u32,
    pub game_type: i16,
    pub game_options: u32,
    pub time_limit: u32,
    pub elapsed_tick: u32,
    pub host_user_id: u32,
    pub team_rankings: &'a [M3ScoreTeamRankingSnapshot],
    pub occupied_teams: &'a [M3ScoreTeamSnapshot],
    pub team_stats: &'a [M3TeamCombatSnapshot],
    pub coop_victory: Option<bool>,
    pub runtime_players: &'a [M3ScorePlayerSnapshot],
    pub header_players: &'a [M3PlayerInfo],
    pub lobby_players: &'a [PlayerData],
    pub dropped_players: &'a [usize],
}

fn resolve_m3_score_players(
    runtime_players: &[M3ScorePlayerSnapshot],
    header_players: &[M3PlayerInfo],
) -> Vec<M3ScorePlayerSnapshot> {
    if !runtime_players.is_empty() {
        runtime_players.to_vec()
    } else {
        header_players
            .iter()
            .map(|p| M3ScorePlayerSnapshot {
                slot: p.slot,
                net_id: p.net_id,
                team: p.team,
                is_observer: p.is_observer(),
                is_computer: p.is_computer(),
                dropped: false,
            })
            .collect()
    }
}

pub fn map_m3_runtime_players<T>(
    runtime_players: &[T],
    map_fn: impl Fn(&T) -> M3ScorePlayerSnapshot,
) -> Vec<M3ScorePlayerSnapshot> {
    runtime_players.iter().map(map_fn).collect()
}

pub fn m3_game_player_teams_from_parts<T>(
    game_id: u32,
    runtime_players: &[T],
    map_player: impl Fn(&T) -> M3ScorePlayerSnapshot,
    header_players: &[M3PlayerInfo],
    lobby_players: &[PlayerData],
) -> GamePlayerTeams {
    let players = map_m3_runtime_players(runtime_players, map_player);
    build_m3_game_player_teams(game_id, &players, header_players, lobby_players)
}

#[allow(clippy::too_many_arguments)]
pub fn m3_game_score_from_parts<P>(
    game_id: u32,
    game_type: i16,
    game_options: u32,
    time_limit: u32,
    elapsed_tick: u32,
    host_user_id: u32,
    team_rankings: &[M3ScoreTeamRankingSnapshot],
    occupied_teams: &[M3ScoreTeamSnapshot],
    team_stats: &[M3TeamCombatSnapshot],
    coop_victory: Option<bool>,
    runtime_players: &[P],
    map_player: impl Fn(&P) -> M3ScorePlayerSnapshot,
    header_players: &[M3PlayerInfo],
    lobby_players: &[PlayerData],
    dropped_players: &[usize],
) -> GameScorePacket {
    let players = map_m3_runtime_players(runtime_players, map_player);
    build_m3_game_score_packet(&M3GameScoreInput {
        game_id,
        game_type,
        game_options,
        time_limit,
        elapsed_tick,
        host_user_id,
        team_rankings,
        occupied_teams,
        team_stats,
        coop_victory,
        runtime_players: &players,
        header_players,
        lobby_players,
        dropped_players,
    })
}

pub fn build_m3_game_player_teams(
    game_id: u32,
    runtime_players: &[M3ScorePlayerSnapshot],
    header_players: &[M3PlayerInfo],
    lobby_players: &[PlayerData],
) -> GamePlayerTeams {
    let players = resolve_m3_score_players(runtime_players, header_players);
    let mut teams = Vec::new();
    for pl in &players {
        let rec = player_record(pl.slot, pl.net_id, lobby_players);
        if pl.is_observer || pl.is_computer || rec.is_some_and(is_server_or_observer_record) {
            continue;
        }
        let is_bot = rec.is_some_and(is_bot_record);
        let meta_id = resolve_player_metaserver_id(pl.slot, pl.net_id, lobby_players);
        let player_id = if meta_id > 0 && !is_bot {
            meta_id as u32
        } else {
            NO_METASERVER_ID as u32
        };
        teams.push(GamePlayerTeamEntry {
            player_id,
            team_index: pl.team,
            unused: if is_bot { TEAM_ENTRY_BOT } else { 0 },
        });
    }
    GamePlayerTeams {
        game_id,
        flags: 0,
        teams,
    }
}

pub fn build_m3_game_score_packet(input: &M3GameScoreInput<'_>) -> GameScorePacket {
    let coop = input.game_options & mandrake_common::game_options::COOPERATIVE != 0;
    let mut packet = GameScorePacket {
        game_id: input.game_id,
        game_type: input.game_type.max(0) as u16,
        game_version: u32::from(M3_PLAYER_VERSION),
        time_limit: input.time_limit as i32,
        elapsed_time: input.elapsed_tick as i32,
        host_player_id: if input.host_user_id > 0 {
            input.host_user_id as i32
        } else {
            -1
        },
        ..GameScorePacket::default()
    };

    let players = resolve_m3_score_players(input.runtime_players, input.header_players);
    let m3_is_excluded = |pl: &M3ScorePlayerSnapshot| {
        pl.is_observer
            || pl.is_computer
            || player_record(pl.slot, pl.net_id, input.lobby_players)
                .is_some_and(is_server_or_observer_record)
    };
    let m3_score_meta_id = |pl: &M3ScorePlayerSnapshot| {
        record_score_metaserver_id(player_record(pl.slot, pl.net_id, input.lobby_players))
    };

    let teams: Vec<(i16, i16, bool)> = if !input.team_rankings.is_empty() {
        input
            .team_rankings
            .iter()
            .map(|tr| (tr.team, tr.rank, tr.eliminated))
            .collect()
    } else if coop {
        let lost = !input.coop_victory.unwrap_or(false);
        let playing: BTreeSet<i16> = players
            .iter()
            .filter(|pl| !m3_is_excluded(pl))
            .map(|pl| pl.team)
            .collect();
        playing.into_iter().map(|team| (team, 0, lost)).collect()
    } else {
        input
            .occupied_teams
            .iter()
            .filter(|t| t.occupied)
            .map(|t| (t.team, 0, t.eliminated))
            .collect()
    };

    let dropped_set: BTreeSet<usize> = input.dropped_players.iter().copied().collect();
    let mut score_players = Vec::new();
    for pl in &players {
        if m3_is_excluded(pl) {
            continue;
        }
        let stats = input
            .team_rankings
            .iter()
            .find(|tr| tr.team == pl.team)
            .map(|tr| (tr.kills, tr.casualties, tr.damage_dealt, tr.damage_taken))
            .or_else(|| {
                input
                    .team_stats
                    .iter()
                    .find(|st| st.team == pl.team)
                    .map(|st| (st.kills, st.casualties, st.damage_dealt, st.damage_taken))
            })
            .unwrap_or((0, 0, 0, 0));
        score_players.push(GameScorePlayer {
            team_index: pl.team,
            finished: u16::from(!(pl.dropped || dropped_set.contains(&pl.slot))),
            time_played: input.elapsed_tick as i32,
            units_killed: stats.0.min(i32::MAX as u32) as i32,
            units_lost: stats.1.min(i32::MAX as u32) as i32,
            damage_given: stats.2.min(i32::MAX as u32) as i32,
            damage_taken: stats.3.min(i32::MAX as u32) as i32,
            metaserver_id: m3_score_meta_id(pl),
        });
    }
    packet.player_count = score_players.len() as u16;
    packet.players = score_players;
    let captain_of = |team: i16| {
        let slot = input
            .occupied_teams
            .iter()
            .find(|t| t.team == team)?
            .captain_player;
        let pl = players
            .iter()
            .find(|p| i16::try_from(p.slot) == Ok(slot) && !m3_is_excluded(p))?;
        Some(m3_score_meta_id(pl))
    };
    let results = teams
        .into_iter()
        .map(|(team, rank, eliminated)| TeamResult {
            team,
            rank,
            eliminated,
            captain: captain_of(team),
        })
        .collect();
    packet.set_teams(results);
    if coop && input.coop_victory != Some(true) {
        packet.set_coop_loss();
    }
    packet
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct TflPlayerRankingSnapshot {
    pub player: i16,
    pub kills: i32,
    pub losses: i32,
    pub damage_dealt: i32,
    pub damage_taken: i32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct TflTeamRankingSnapshot {
    pub team: i16,
    pub rank: i16,
    pub eliminated: bool,
}

#[derive(Debug, Clone, Default)]
pub struct TflGameScoreInput<'a> {
    pub game_id: u32,
    pub game_type: i16,
    pub game_options: u32,
    pub end_reason: i16,
    pub time_limit: u32,
    pub elapsed_tick: u32,
    pub host_user_id: u32,
    pub players: &'a [TflFilmPlayer],
    pub player_teams: &'a [i16],
    pub player_rankings: &'a [TflPlayerRankingSnapshot],
    pub team_rankings: &'a [TflTeamRankingSnapshot],
    pub dropped_players: &'a [usize],
    pub lobby_players: &'a [PlayerData],
}

fn tfl_player_identity(
    idx: usize,
    pl: &TflFilmPlayer,
    lobby_players: &[PlayerData],
) -> (bool, bool, i32) {
    let rec = (!lobby_players.is_empty())
        .then(|| player_record(idx, i32::from(pl.net_id), lobby_players))
        .flatten();
    let is_excluded = pl.field_02 != 0
        || (pl.flags & 0x40) != 0
        || pl.field_10[2..8] == SERVER_MARK
        || rec.is_some_and(is_server_or_observer_record);
    let is_bot = pl.field_10[2..8] == BOT_MARK || rec.is_some_and(is_bot_record);
    let meta_id = if is_bot || is_excluded {
        NO_METASERVER_ID
    } else if let Some(r) = rec {
        record_score_metaserver_id(Some(r))
    } else if pl.field_0a.to_be_bytes()[0] != 0 && (pl.metaserver_id as i32) > 0 {
        pl.metaserver_id as i32
    } else {
        NO_METASERVER_ID
    };
    (is_excluded, is_bot, meta_id)
}

pub fn build_tfl_game_player_teams(
    game_id: u32,
    players: &[TflFilmPlayer],
    player_teams: &[i16],
    lobby_players: &[PlayerData],
) -> GamePlayerTeams {
    let mut teams = Vec::new();
    for (idx, pl) in players.iter().enumerate() {
        let (is_excluded, is_bot, meta_id) = tfl_player_identity(idx, pl, lobby_players);
        if is_excluded {
            continue;
        }
        let player_id = if meta_id > 0 && !is_bot {
            meta_id as u32
        } else {
            NO_METASERVER_ID as u32
        };
        let team_index = player_teams
            .get(idx)
            .copied()
            .filter(|&t| t >= 0)
            .unwrap_or(pl.team);
        teams.push(GamePlayerTeamEntry {
            player_id,
            team_index,
            unused: if is_bot { TEAM_ENTRY_BOT } else { 0 },
        });
    }
    GamePlayerTeams {
        game_id,
        flags: 0,
        teams,
    }
}

pub fn build_tfl_game_score_packet(input: &TflGameScoreInput<'_>) -> GameScorePacket {
    let mut packet = GameScorePacket {
        game_id: input.game_id,
        game_type: input.game_type.max(0) as u16,
        game_version: u32::from(TFL_PLAYER_VERSION),
        time_limit: input.time_limit as i32,
        elapsed_time: input.elapsed_tick as i32,
        host_player_id: if input.host_user_id > 0 {
            input.host_user_id as i32
        } else {
            -1
        },
        ..GameScorePacket::default()
    };

    let team_of = |idx: usize, pl: &TflFilmPlayer| {
        input
            .player_teams
            .get(idx)
            .copied()
            .filter(|&t| t >= 0)
            .unwrap_or(pl.team)
    };
    let dropped_set: BTreeSet<usize> = input.dropped_players.iter().copied().collect();
    let mut score_players = Vec::new();
    for (idx, pl) in input.players.iter().enumerate() {
        let (is_excluded, _is_bot, meta_id) = tfl_player_identity(idx, pl, input.lobby_players);
        if is_excluded {
            continue;
        }
        let ranking = input
            .player_rankings
            .iter()
            .find(|r| r.player == idx as i16)
            .copied()
            .unwrap_or_default();
        score_players.push(GameScorePlayer {
            team_index: team_of(idx, pl),
            finished: u16::from(!dropped_set.contains(&idx) && (pl.flags & 4) == 0),
            time_played: input.elapsed_tick as i32,
            units_killed: ranking.kills,
            units_lost: ranking.losses,
            damage_given: ranking.damage_dealt,
            damage_taken: ranking.damage_taken,
            metaserver_id: meta_id,
        });
    }
    packet.player_count = score_players.len() as u16;
    packet.players = score_players;
    let results = input
        .team_rankings
        .iter()
        .map(|tr| TeamResult {
            team: tr.team,
            rank: tr.rank,
            eliminated: tr.eliminated,
            captain: input.players.iter().enumerate().find_map(|(idx, pl)| {
                let (is_excluded, _is_bot, meta_id) =
                    tfl_player_identity(idx, pl, input.lobby_players);
                (!is_excluded
                    && team_of(idx, pl) == tr.team
                    && (pl.captain == -1 || pl.captain == pl.net_id))
                    .then_some(meta_id)
            }),
        })
        .collect();
    packet.set_teams(results);
    if input.game_options & mandrake_common::game_options::COOPERATIVE != 0 && input.end_reason != 1
    {
        packet.set_coop_loss();
    }
    packet
}

/// Streams a film to the metaserver the way the original game does: the recording header and
/// initializers with no tag header in front, then each command in a message of its own. The
/// metaserver writes the tag header, packs the commands into blocks, ends the film with a last
/// block and fills in the ending time it is sent last.
#[derive(Debug, Default)]
pub struct MetaserverRecordingStream {
    active: bool,
    header_sent: bool,
    streamed_commands: usize,
}

impl MetaserverRecordingStream {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn is_active(&self) -> bool {
        self.active
    }

    pub fn header_sent(&self) -> bool {
        self.header_sent
    }

    pub fn set_active(&mut self, active: bool) {
        self.active = active;
        if !active {
            self.header_sent = false;
            self.streamed_commands = 0;
        }
    }

    /// Starts the stream over on a new connection, for a game already under way: the caller sends the
    /// header it kept, and the next [`Self::drain_command_chunks`] sends every command from the first.
    pub fn restart_after_header(&mut self) {
        self.active = true;
        self.header_sent = true;
        self.streamed_commands = 0;
    }

    pub fn build_header_chunks(
        &mut self,
        game: &NewGameData,
        initializers: &[MonsterInitializer],
    ) -> Vec<Vec<u8>> {
        if !self.active || self.header_sent {
            return Vec::new();
        }
        let init_block = initializer_block(initializers);
        let sizes = BlockSizes {
            initializers: init_block.len(),
            ..BlockSizes::default()
        };
        let mut full = recording_header(0, game, 0, sizes, false).to_vec();
        full.extend_from_slice(&init_block);
        self.header_sent = true;
        self.streamed_commands = 0;
        full.chunks(RECORDING_HEADER_CHUNK_SIZE)
            .map(|c| c.to_vec())
            .collect()
    }

    /// One message per command not yet sent, as the film stores it.
    pub fn drain_command_chunks(&mut self, commands: &[CommandPacket]) -> Vec<Vec<u8>> {
        if !self.active || !self.header_sent {
            return Vec::new();
        }
        let mut out = Vec::new();
        if let Some(new_commands) = commands.get(self.streamed_commands..) {
            for cmd in new_commands {
                let encoded = cmd.to_bytes();
                let Some(&kind) = encoded.get(2) else {
                    continue;
                };
                if kind == 0 || encoded.len() > MAX_BLOCK_BYTES {
                    continue;
                }
                out.push(encoded);
            }
            self.streamed_commands = commands.len();
        }
        out
    }

    /// The commands still to send. The ending time goes in the end message, and the metaserver
    /// writes the last block.
    pub fn finish(
        &mut self,
        commands: &[CommandPacket],
        final_tick: u32,
    ) -> (Vec<Vec<u8>>, Option<u32>) {
        if !self.active || !self.header_sent {
            self.set_active(false);
            return (Vec::new(), None);
        }
        let out = self.drain_command_chunks(commands);
        self.set_active(false);
        (out, Some(final_tick))
    }
}

#[cfg(test)]
mod tests {
    use mandrake_net::metaserver::wire::game_ended;

    use super::*;

    fn new_game_with_players(time_limit: i32, players: &[PlayerData]) -> NewGameData {
        let mut raw = vec![0u8; NEW_GAME_PLAYERS_OFFSET + players.len() * PLAYER_DATA_SIZE];
        raw[NEW_GAME_TIME_LIMIT_OFFSET..NEW_GAME_TIME_LIMIT_OFFSET + 4]
            .copy_from_slice(&time_limit.to_be_bytes());
        raw[NEW_GAME_PLAYER_COUNT_OFFSET..NEW_GAME_PLAYER_COUNT_OFFSET + 2]
            .copy_from_slice(&(players.len() as u16).to_be_bytes());
        for (i, pd) in players.iter().enumerate() {
            let start = NEW_GAME_PLAYERS_OFFSET + i * PLAYER_DATA_SIZE;
            raw[start..start + PLAYER_DATA_SIZE].copy_from_slice(&pd.to_bytes());
        }
        NewGameData(raw)
    }

    #[test]
    fn bots_are_reported_without_an_account_and_flagged() {
        let mut human = PlayerData::new(b"Alice", b"Red", [0; 8]);
        human.net_id = 1;
        human.metaserver = 1;
        human.metaserver_id = 1001;
        let mut bot = PlayerData::new(b"Mauriac", b"Bots", [0; 8]);
        bot.net_id = 7;
        bot.field_22 = mandrake_net::ours::BOT_MARK;
        let game = new_game_with_players(18_000, &[human, bot]);
        let seat = |sim_index, net_id, team_index| ScorePlayerSnapshot {
            sim_index,
            net_id,
            team_index,
            is_observer: false,
            dropped: false,
            units_killed: 0,
            units_lost: 0,
            damage_given: 0,
            damage_taken: 0,
        };

        let teams = build_game_player_teams(5, &[seat(0, 1, 0), seat(1, 7, 1)], Some(&game));
        assert_eq!(
            teams.teams,
            vec![
                GamePlayerTeamEntry {
                    player_id: 1001,
                    team_index: 0,
                    unused: 0,
                },
                GamePlayerTeamEntry {
                    player_id: NO_METASERVER_ID as u32,
                    team_index: 1,
                    unused: TEAM_ENTRY_BOT,
                },
            ]
        );
    }

    #[test]
    fn resolves_metaserver_ids_and_builds_teams_and_score_packets() {
        let mut p0 = PlayerData::new(b"Alice", b"Red", [0; 8]);
        p0.net_id = 1;
        p0.metaserver = 1;
        p0.metaserver_id = 1001;

        let mut p1 = PlayerData::new(b"Player2", b"Blue", [0; 8]);
        p1.net_id = 2;
        p1.metaserver = 0;
        p1.metaserver_id = 9999;

        let mut p2 = PlayerData::new(b"Carol", b"Blue", [0; 8]);
        p2.net_id = 3;
        p2.metaserver = 1;
        p2.metaserver_id = 3003;

        let game = new_game_with_players(18_000, &[p0, p1, p2]);
        let records = player_records_from_new_game(&game);
        assert_eq!(records.len(), 3);
        assert_eq!(resolve_player_metaserver_id(0, 1, &records), 1001);
        assert_eq!(resolve_player_metaserver_id(1, 2, &records), 0);
        assert_eq!(resolve_player_metaserver_id(0, 3, &records), 3003);

        let players = vec![
            ScorePlayerSnapshot {
                sim_index: 0,
                net_id: 1,
                team_index: 0,
                is_observer: false,
                dropped: false,
                units_killed: 5,
                units_lost: 2,
                damage_given: 450,
                damage_taken: 120,
            },
            ScorePlayerSnapshot {
                sim_index: 1,
                net_id: 2,
                team_index: 1,
                is_observer: false,
                dropped: true,
                units_killed: 1,
                units_lost: 4,
                damage_given: 80,
                damage_taken: 300,
            },
            ScorePlayerSnapshot {
                sim_index: 2,
                net_id: 3,
                team_index: 1,
                is_observer: true,
                dropped: false,
                units_killed: 0,
                units_lost: 0,
                damage_given: 0,
                damage_taken: 0,
            },
        ];

        let teams = build_game_player_teams(77, &players, Some(&game));
        assert_eq!(teams.game_id, 77);
        assert_eq!(
            teams.teams,
            vec![
                GamePlayerTeamEntry {
                    player_id: 1001,
                    team_index: 0,
                    unused: 0,
                },
                GamePlayerTeamEntry {
                    player_id: NO_METASERVER_ID as u32,
                    team_index: 1,
                    unused: 0,
                },
            ]
        );

        let snapshot = GameScoreSnapshot {
            game_type: 2,
            coop_lost: false,
            elapsed_time: 1234,
            has_statistics: true,
            team_rankings: vec![
                ScoreTeamRankingSnapshot {
                    team: 0,
                    rank: 1,
                    eliminated: false,
                    captain: Some(0),
                },
                ScoreTeamRankingSnapshot {
                    team: 1,
                    rank: 1,
                    eliminated: true,
                    captain: Some(1),
                },
            ],
            players,
        };

        let score = build_game_score_packet(77, &snapshot, Some(&game), 555);
        assert_eq!(score.game_id, 77);
        assert_eq!(score.game_type, 2);
        assert_eq!(score.ended_code, game_ended::NORMALLY);
        assert_eq!(score.time_limit, 18_000);
        assert_eq!(score.elapsed_time, 1234);
        assert_eq!(score.host_player_id, 555);
        assert_eq!(score.team_count, 2);
        assert_eq!(score.teams[0].place, 0);
        assert_eq!(score.teams[0].captain_index, 0);
        assert!(score.is_tied(0));
        assert_eq!(score.teams[0].eliminated, 0);
        assert_eq!(score.teams[1].place, 0);
        assert_eq!(score.teams[1].captain_index, 1);
        assert_eq!(score.teams[1].eliminated, 1);
        assert_eq!(score.player_count, 2);
        assert_eq!(score.players[0].finished, 1);
        assert_eq!(score.players[0].metaserver_id, 1001);
        assert_eq!(score.players[0].units_killed, 5);
        assert_eq!(score.players[1].metaserver_id, NO_METASERVER_ID);
        assert_eq!(score.players[1].finished, 0);
    }

    #[test]
    fn recording_stream_sends_a_bare_header_and_a_message_per_command() {
        let game = NewGameData::solo(&mandrake_rec::writer::SoloNewGame {
            mesh: mandrake_common::FourCC(*b"02wi"),
            difficulty: 2,
            seed: 0x1234_5678,
            options: 0,
            plugins: Vec::new(),
        });
        let mut stream = MetaserverRecordingStream::new();
        assert!(stream.build_header_chunks(&game, &[]).is_empty());

        stream.set_active(true);
        let hdr = stream.build_header_chunks(&game, &[]);
        assert!(stream.header_sent());
        assert!(hdr.iter().all(|c| c.len() <= RECORDING_HEADER_CHUNK_SIZE));
        let header = hdr.concat();
        assert_eq!(
            header.len(),
            mandrake_rec::writer::HEADER_SIZE + initializer_block(&[]).len()
        );
        assert_eq!(mandrake_rec::header::data_offset(&header), 0);

        let first = CommandPacket::parse(1, 0, 1, &[1, 2, 3, 4]);
        let second = CommandPacket::parse(2, 0, 1, &[5, 6, 7, 8]);
        let mid = stream.drain_command_chunks(std::slice::from_ref(&first));
        assert_eq!(mid, vec![first.to_bytes()]);
        let (final_chunks, final_tick) = stream.finish(&[first, second.clone()], 456);
        assert_eq!(final_chunks, vec![second.to_bytes()]);
        assert_eq!(final_tick, Some(456));
        assert!(!stream.is_active());
    }

    #[test]
    fn myth2_score_falls_back_to_active_teams_at_rank_zero_before_first_rebuild() {
        let mut p0 = PlayerData::new(b"Alric", b"Light", [0; 8]);
        p0.net_id = 0;
        p0.metaserver = 1;
        p0.metaserver_id = 101;
        let mut p1 = PlayerData::new(b"Balor", b"Dark", [0; 8]);
        p1.net_id = 1;
        p1.metaserver = 1;
        p1.metaserver_id = 202;
        let game = new_game_with_players(9_000, &[p0, p1]);

        let players = [
            Myth2RawPlayer {
                id: 0,
                team: 0,
                active_team: 0,
                observer_flag: 0,
                flags: 1,
            },
            Myth2RawPlayer {
                id: 1,
                team: 1,
                active_team: 1,
                observer_flag: 0,
                flags: 1,
            },
        ];
        let teams = [
            Myth2RawTeam {
                flags: 0,
                players: 1,
                captain_player: 0,
            },
            Myth2RawTeam {
                flags: 0,
                players: 1,
                captain_player: 1,
            },
        ];
        let uninitialized_rankings = [Myth2RawTeamRanking::default(); 2];
        let input = Myth2ScoreInput {
            game_type: 2,
            game_options: 0,
            end_code: 0,
            current_tick: 0,
            has_statistics: true,
            statistics_rebuilds: 0,
            players: &players,
            teams: &teams,
            team_rankings: &uninitialized_rankings,
            player_rankings: &[],
        };

        let score = build_myth2_game_score_packet(500, &input, Some(&game), 101);
        assert_eq!(score.team_count, 2);
        assert_eq!(score.teams[0].place, 0);
        assert_eq!(score.teams[1].place, 0);
        assert!(score.is_tied(0));
        assert_eq!(score.teams[0].captain_index, 0);
        assert_eq!(score.teams[1].captain_index, 1);
        assert_eq!(score.player_count, 2);
        assert_eq!(score.players[0].metaserver_id, 101);
        assert_eq!(score.players[1].metaserver_id, 202);
    }

    #[test]
    fn m3_builders_respect_dropped_players_and_coop_outcomes() {
        let mut p0 = PlayerData::new(b"Connacht", b"Light", [0; 8]);
        p0.net_id = 1;
        p0.metaserver = 1;
        p0.metaserver_id = 101;
        let mut p1 = PlayerData::new(b"Damas", b"Wolf", [0; 8]);
        p1.net_id = 2;
        p1.metaserver = 1;
        p1.metaserver_id = 202;
        let lobby = [p0, p1];

        let runtime = [
            M3ScorePlayerSnapshot {
                slot: 0,
                net_id: 1,
                team: 0,
                is_observer: false,
                is_computer: false,
                dropped: false,
            },
            M3ScorePlayerSnapshot {
                slot: 1,
                net_id: 2,
                team: 1,
                is_observer: false,
                is_computer: false,
                dropped: false,
            },
            M3ScorePlayerSnapshot {
                slot: 2,
                net_id: 3,
                team: 0,
                is_observer: true,
                is_computer: false,
                dropped: false,
            },
        ];
        let teams_pkt = build_m3_game_player_teams(88, &runtime, &[], &lobby);
        assert_eq!(teams_pkt.teams.len(), 2);
        assert_eq!(teams_pkt.teams[0].player_id, 101);
        assert_eq!(teams_pkt.teams[1].player_id, 202);

        let occupied = [
            M3ScoreTeamSnapshot {
                team: 0,
                occupied: true,
                eliminated: false,
                captain_player: 0,
            },
            M3ScoreTeamSnapshot {
                team: 1,
                occupied: true,
                eliminated: false,
                captain_player: 1,
            },
        ];
        let stats = [
            M3TeamCombatSnapshot {
                team: 0,
                kills: 4,
                casualties: 1,
                damage_dealt: 300,
                damage_taken: 80,
            },
            M3TeamCombatSnapshot {
                team: 1,
                kills: 1,
                casualties: 4,
                damage_dealt: 80,
                damage_taken: 300,
            },
        ];
        let score = build_m3_game_score_packet(&M3GameScoreInput {
            game_id: 88,
            game_type: 0,
            game_options: 0,
            time_limit: 9_000,
            elapsed_tick: 600,
            host_user_id: 101,
            team_rankings: &[],
            occupied_teams: &occupied,
            team_stats: &stats,
            coop_victory: None,
            runtime_players: &runtime,
            header_players: &[],
            lobby_players: &lobby,
            dropped_players: &[1],
        });
        assert_eq!(score.team_count, 2);
        assert!(score.is_tied(0));
        assert_eq!(score.player_count, 2);
        assert_eq!(score.players[0].finished, 1);
        assert_eq!(score.players[0].units_killed, 4);
        assert_eq!(score.players[1].finished, 0);
        assert_eq!(score.players[1].units_lost, 4);
    }

    #[test]
    fn myth2_scoring_excludes_server_mark_and_flag_0x40_observers_and_preserves_dropped_player_id()
    {
        let mut server = PlayerData::new(b"Dedicated Server", b"Server", [0; 8]);
        server.net_id = 0;
        server.flags = 0x51;
        server.field_22 = SERVER_MARK;
        server.metaserver = 1;
        server.metaserver_id = 9000;

        let mut alice = PlayerData::new(b"|iAlice", b"Alpha", [0; 8]);
        alice.net_id = 1;
        alice.metaserver = 1;
        alice.metaserver_id = 1111;

        let mut rabican = PlayerData::new(b"Rabican", b"Bravo", [0; 8]);
        rabican.net_id = 2;
        rabican.metaserver = 1;
        rabican.metaserver_id = 2222;

        let mut human_obs = PlayerData::new(b"Spectator", b"Watch", [0; 8]);
        human_obs.net_id = 3;
        human_obs.flags = 0x51;
        human_obs.metaserver = 1;
        human_obs.metaserver_id = 3333;

        let game = new_game_with_players(18_000, &[server, alice, rabican, human_obs]);

        // Alice dropped mid-game: sim set flags |= 4 and zeroed pl.id = 0!
        // Server has observer_flag == 0, flags == 0x41 (0x40 set).
        // Spectator has observer_flag == 0, flags == 0x41 (0x40 set).
        let raw_players = [
            Myth2RawPlayer {
                id: 0,
                team: -1,
                active_team: -1,
                observer_flag: 0,
                flags: 0x41,
            },
            Myth2RawPlayer {
                id: 0,
                team: 0,
                active_team: 0,
                observer_flag: 0,
                flags: 0x05,
            },
            Myth2RawPlayer {
                id: 2,
                team: 1,
                active_team: 1,
                observer_flag: 0,
                flags: 0x01,
            },
            Myth2RawPlayer {
                id: 3,
                team: -1,
                active_team: -1,
                observer_flag: 0,
                flags: 0x41,
            },
        ];
        assert!(raw_players[0].is_observer());
        assert!(!raw_players[1].is_observer());
        assert!(raw_players[1].is_dropped());
        assert!(raw_players[3].is_observer());

        let names: [&[u8]; 4] = [b"Dedicated Server", b"Alice", b"Rabican", b"Spectator"];
        let teams_pkt =
            build_myth2_game_player_teams_with_names(10, &raw_players, Some(&names), Some(&game));
        assert_eq!(teams_pkt.teams.len(), 2);
        assert_eq!(teams_pkt.teams[0].player_id, 1111);
        assert_eq!(teams_pkt.teams[1].player_id, 2222);

        let teams = [
            Myth2RawTeam {
                flags: 1,
                players: 1,
                captain_player: 1,
            },
            Myth2RawTeam {
                flags: 0,
                players: 1,
                captain_player: 2,
            },
        ];
        let rankings = [
            Myth2RawTeamRanking { team: 1, rank: 0 },
            Myth2RawTeamRanking { team: 0, rank: 1 },
        ];
        let input = Myth2ScoreInput {
            game_type: 0,
            game_options: 0,
            end_code: 1,
            current_tick: 900,
            has_statistics: true,
            statistics_rebuilds: 1,
            players: &raw_players,
            teams: &teams,
            team_rankings: &rankings,
            player_rankings: &[],
        };
        let score =
            build_myth2_game_score_packet_with_names(10, &input, Some(&names), Some(&game), 9000);
        assert_eq!(score.player_count, 2);
        assert_eq!(score.players[0].metaserver_id, 1111);
        assert_eq!(score.players[0].finished, 0);
        assert_eq!(score.players[1].metaserver_id, 2222);
        assert_eq!(score.players[1].finished, 1);

        // Even without explicit names, dropped Alice must never hijack server's 9000 account!
        let score_no_names = build_myth2_game_score_packet(10, &input, Some(&game), 9000);
        assert_eq!(score_no_names.player_count, 2);
        assert_eq!(score_no_names.players[0].metaserver_id, 1111);
        assert_eq!(score_no_names.players[0].finished, 0);
        assert_eq!(score_no_names.players[1].metaserver_id, 2222);
    }

    #[test]
    fn m3_and_tfl_builders_flag_bots_and_verify_metaserver_bit() {
        let mut m3_human = PlayerData::new(b"Connacht", b"Light", [0; 8]);
        m3_human.net_id = 1;
        m3_human.metaserver = 1;
        m3_human.metaserver_id = 501;

        let mut m3_bot = PlayerData::new(b"[Bot] Damas", b"Bots", [0; 8]);
        m3_bot.net_id = 2;
        m3_bot.metaserver = 1;
        m3_bot.metaserver_id = 9999;
        m3_bot.field_22 = BOT_MARK;

        let m3_runtime = [
            M3ScorePlayerSnapshot {
                slot: 0,
                net_id: 1,
                team: 0,
                is_observer: false,
                is_computer: false,
                dropped: false,
            },
            M3ScorePlayerSnapshot {
                slot: 1,
                net_id: 2,
                team: 1,
                is_observer: false,
                is_computer: false,
                dropped: false,
            },
        ];
        let m3_teams = build_m3_game_player_teams(12, &m3_runtime, &[], &[m3_human, m3_bot]);
        assert_eq!(
            m3_teams.teams,
            vec![
                GamePlayerTeamEntry {
                    player_id: 501,
                    team_index: 0,
                    unused: 0,
                },
                GamePlayerTeamEntry {
                    player_id: NO_METASERVER_ID as u32,
                    team_index: 1,
                    unused: TEAM_ENTRY_BOT,
                },
            ]
        );

        // TFL via TflNewGame::network preserves metaserver != 0 and BOT_MARK inside TflFilmPlayer!
        let mut tfl_human_pd = PlayerData::new(b"Alric", b"Legion", [0; 8]);
        tfl_human_pd.net_id = 1;
        tfl_human_pd.metaserver = 1;
        tfl_human_pd.metaserver_id = 707;

        let mut tfl_spoof_lan = PlayerData::new(b"Spoof", b"LAN", [0; 8]);
        tfl_spoof_lan.net_id = 2;
        tfl_spoof_lan.metaserver = 0;
        tfl_spoof_lan.metaserver_id = 8888;

        let mut tfl_bot_pd = PlayerData::new(b"[Bot] Rabican", b"Bots", [0; 8]);
        tfl_bot_pd.net_id = 3;
        tfl_bot_pd.field_22 = BOT_MARK;

        let net_players: Vec<mandrake_rec::tfl::TflNetPlayer> =
            [tfl_human_pd, tfl_spoof_lan, tfl_bot_pd]
                .iter()
                .map(|p| mandrake_rec::tfl::TflNetPlayer::from_bytes(&p.to_bytes()))
                .collect();
        let params = mandrake_rec::tfl::TflGameParameters::from_bytes(
            &[0u8; mandrake_rec::tfl::TflGameParameters::SIZE],
        );
        let new_game = mandrake_rec::tfl::TflNewGame::network(&params, &net_players, 1);

        let tfl_teams = build_tfl_game_player_teams(55, &new_game.players, &[0, 1, 2], &[]);
        assert_eq!(
            tfl_teams.teams,
            vec![
                GamePlayerTeamEntry {
                    player_id: 707,
                    team_index: 0,
                    unused: 0,
                },
                GamePlayerTeamEntry {
                    player_id: NO_METASERVER_ID as u32,
                    team_index: 1,
                    unused: 0,
                },
                GamePlayerTeamEntry {
                    player_id: NO_METASERVER_ID as u32,
                    team_index: 2,
                    unused: TEAM_ENTRY_BOT,
                },
            ]
        );

        let tfl_score = build_tfl_game_score_packet(&TflGameScoreInput {
            game_id: 55,
            game_type: 0,
            game_options: 0,
            end_reason: 1,
            time_limit: 9_000,
            elapsed_tick: 1200,
            host_user_id: 707,
            players: &new_game.players,
            player_teams: &[0, 1, 2],
            player_rankings: &[TflPlayerRankingSnapshot {
                player: 0,
                kills: 6,
                losses: 1,
                damage_dealt: 250,
                damage_taken: 40,
            }],
            team_rankings: &[
                TflTeamRankingSnapshot {
                    team: 0,
                    rank: 0,
                    eliminated: false,
                },
                TflTeamRankingSnapshot {
                    team: 1,
                    rank: 1,
                    eliminated: true,
                },
            ],
            dropped_players: &[1],
            lobby_players: &[],
        });
        assert_eq!(tfl_score.player_count, 3);
        assert_eq!(tfl_score.players[0].metaserver_id, 707);
        assert_eq!(tfl_score.players[0].finished, 1);
        assert_eq!(tfl_score.players[1].metaserver_id, NO_METASERVER_ID);
        assert_eq!(tfl_score.players[1].finished, 0);
        assert_eq!(tfl_score.players[2].metaserver_id, NO_METASERVER_ID);
    }
}
