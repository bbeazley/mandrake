use std::collections::{BTreeMap, BTreeSet};

use mandrake_net::metaserver::wire::{
    DEFAULT_LOGIN_PORT, GAME_SCORE_TEAMS, GamePlayerTeamEntry, GamePlayerTeams, GameScorePacket,
    GameScorePlayer, GameScoreTeam,
};
use mandrake_rec::tfl::{TflFilmPlayer, TflNewGame};
use mandrake_session::metaserver::{MetaserverConfig, MetaserverSettings};
use mandrake_tag::TagArchive;
use mandrake_tfl_sim::TflSim;
use mandrake_tfl_sim::statistics::Statistics;

use crate::metaserver::{INMS, extract_inms_room_names, parse_inms_host};

pub fn read_tfl_inms_strings(archive: &TagArchive) -> Vec<Vec<u8>> {
    mandrake_session::tfl::tfl_tag(archive, b"stli", INMS)
        .map(|(_, data)| crate::unit_info::string_list(&data))
        .unwrap_or_default()
}

pub fn discover_tfl_metaserver_config(
    archive: &TagArchive,
    mut settings: MetaserverSettings,
    cli_host_override: Option<&str>,
) -> MetaserverConfig {
    if let Some(cli_host) = cli_host_override.map(str::trim).filter(|s| !s.is_empty()) {
        settings.host_override = Some(cli_host.to_owned());
    }
    let lines = read_tfl_inms_strings(archive);
    let (default_host, default_port) =
        parse_inms_host(&lines).unwrap_or_else(|| (String::new(), DEFAULT_LOGIN_PORT));
    let room_names = extract_inms_room_names(&lines);
    MetaserverConfig {
        settings,
        installed_plugins: Vec::new(),
        active_plugin: None,
        default_host,
        default_port,
        room_names,
    }
}

pub fn tfl_game_player_teams_from_parts(
    game_id: u32,
    players: &[TflFilmPlayer],
    player_teams: &[i16],
) -> GamePlayerTeams {
    let mut teams = Vec::new();
    for (idx, pl) in players.iter().enumerate() {
        if pl.field_02 != 0 {
            continue;
        }
        let meta_id = pl.metaserver_id as i32;
        let player_id = if meta_id > 0 {
            meta_id as u32
        } else if pl.net_id >= 0 {
            pl.net_id as u32
        } else {
            continue;
        };
        let team_index = player_teams
            .get(idx)
            .copied()
            .filter(|&t| t >= 0)
            .unwrap_or(pl.team);
        teams.push(GamePlayerTeamEntry {
            player_id,
            team_index,
            unused: 0,
        });
    }
    GamePlayerTeams {
        game_id,
        flags: 0,
        teams,
    }
}

pub fn tfl_game_player_teams_from_sim(
    game_id: u32,
    sim: &TflSim,
    new_game: Option<&TflNewGame>,
) -> GamePlayerTeams {
    let players = new_game.map_or(sim.data.film.header.players.as_slice(), |g| {
        g.players.as_slice()
    });
    let sim_teams = sim
        .statistics_teams()
        .map(|t| t.player_teams)
        .unwrap_or_default();
    tfl_game_player_teams_from_parts(game_id, players, &sim_teams)
}

#[allow(clippy::too_many_arguments)]
pub fn tfl_game_score_from_parts(
    game_id: u32,
    game_type: i16,
    game_options: u32,
    time_limit: u32,
    elapsed_tick: u32,
    host_user_id: u32,
    stats: &Statistics,
    players: &[TflFilmPlayer],
    player_teams: &[i16],
    dropped_players: &[usize],
) -> GameScorePacket {
    let coop_flag = u32::from((game_options & mandrake_common::game_options::COOPERATIVE) != 0);
    let mut packet = GameScorePacket {
        game_id,
        game_type: game_type.max(0) as u16,
        options_or_flags: (game_options & 0xffff) as u16,
        coop_flag,
        time_limit: time_limit as i32,
        elapsed_time: elapsed_tick as i32,
        host_player_id: if host_user_id > 0 {
            host_user_id as i32
        } else {
            -1
        },
        ..GameScorePacket::default()
    };

    // Normalize 1-based TFL ranks to 0-based metaserver places while preserving ties.
    let min_rank = stats
        .teams
        .iter()
        .filter(|tr| usize::try_from(tr.team).is_ok_and(|t| t < GAME_SCORE_TEAMS))
        .map(|tr| tr.rank)
        .min()
        .unwrap_or(0);
    let normalize_place = |rank: i16| {
        if min_rank > 0 {
            rank.saturating_sub(min_rank)
        } else {
            rank
        }
    };

    let mut rank_counts: BTreeMap<i16, usize> = BTreeMap::new();
    for tr in &stats.teams {
        if usize::try_from(tr.team).is_ok_and(|t| t < GAME_SCORE_TEAMS) {
            *rank_counts.entry(normalize_place(tr.rank)).or_insert(0) += 1;
        }
    }

    let mut team_count = 0u16;
    for tr in &stats.teams {
        let Ok(team_idx) = usize::try_from(tr.team) else {
            continue;
        };
        if team_idx >= GAME_SCORE_TEAMS {
            continue;
        }
        let place = normalize_place(tr.rank);
        let place_tie = i16::from(rank_counts.get(&place).copied().unwrap_or(0) > 1);
        let eliminated = u16::from(
            stats
                .team_data
                .get(team_idx)
                .is_some_and(|t| t.flags & 1 != 0),
        );
        packet.teams[team_idx] = GameScoreTeam {
            place,
            place_tie,
            spectators_or_valid: 1,
            eliminated,
            team_score: tr.score,
        };
        team_count = team_count.saturating_add(1);
    }
    packet.team_count = team_count;

    let dropped_set: BTreeSet<usize> = dropped_players.iter().copied().collect();
    let mut score_players = Vec::new();
    for (idx, pl) in players.iter().enumerate() {
        if pl.field_02 != 0 {
            continue;
        }
        let raw_meta = pl.metaserver_id as i32;
        let metaserver_id = if raw_meta > 0 { raw_meta } else { 0 };
        let player_id = if metaserver_id > 0 {
            metaserver_id as u32
        } else if pl.net_id >= 0 {
            pl.net_id as u32
        } else {
            0
        };
        let ranking = stats
            .players
            .iter()
            .find(|r| r.player == idx as i16)
            .copied()
            .unwrap_or_default();
        let damage_taken = if idx < 16 {
            stats
                .totals
                .rows
                .iter()
                .map(|row| row[idx])
                .fold(0i32, i32::wrapping_add)
        } else {
            0
        };
        let team_index = player_teams
            .get(idx)
            .copied()
            .filter(|&t| t >= 0)
            .unwrap_or(pl.team);
        score_players.push(GameScorePlayer {
            team_index,
            dropped: u16::from(dropped_set.contains(&idx) || (pl.flags & 4 != 0)),
            player_id,
            units_killed: ranking.kills,
            units_lost: ranking.losses,
            damage_given: ranking.damage,
            damage_taken,
            metaserver_id,
        });
    }
    packet.player_count = score_players.len() as u16;
    packet.players = score_players;
    packet
}

pub fn tfl_game_score_from_sim(
    game_id: u32,
    sim: &TflSim,
    new_game: Option<&TflNewGame>,
    host_user_id: u32,
) -> GameScorePacket {
    let header = &sim.data.film.header;
    let players = new_game.map_or(header.players.as_slice(), |g| g.players.as_slice());
    let game_type = new_game.map_or(header.game_type, |g| g.parameters.game_type);
    let time_limit = new_game.map_or(header.time_limit, |g| g.parameters.time_limit);
    let sim_teams = sim
        .statistics_teams()
        .map(|t| t.player_teams)
        .unwrap_or_default();
    let dropped = sim.dropped_players();
    tfl_game_score_from_parts(
        game_id,
        game_type,
        sim.game_options,
        time_limit,
        sim.tick,
        host_user_id,
        &sim.statistics,
        players,
        &sim_teams,
        &dropped,
    )
}
