use std::collections::{BTreeMap, BTreeSet, HashMap};

use mandrake_m3_sim::scoring::{M3PlayerRuntime, M3TeamRuntime, M3TeamScoreSnapshot};
use mandrake_m3_sim::{M3GameOutcomeKind, M3Sim, TeamCombatStats};
use mandrake_net::metaserver::wire::{
    DEFAULT_LOGIN_PORT, GAME_SCORE_TEAMS, GamePlayerTeamEntry, GamePlayerTeams, GameScorePacket,
    GameScorePlayer, GameScoreTeam,
};
use mandrake_net::player_data::PlayerData;
use mandrake_rec::m3::{M3PlayerInfo, M3RecordingHeader};
use mandrake_session::Text;
use mandrake_session::metaserver::{MetaserverConfig, MetaserverSettings};
use mandrake_session::metaserver_scoring::resolve_player_metaserver_id;
use mandrake_session::net::NetSettings;
use mandrake_tag::TagArchive;

use crate::metaserver::{INMS, extract_inms_room_names, parse_inms_host};

pub fn read_m3_inms_strings(archive: &TagArchive) -> Vec<Vec<u8>> {
    mandrake_session::m3::m3_string_lines(archive, INMS)
}

pub fn discover_m3_metaserver_config(
    archive: &TagArchive,
    mut settings: MetaserverSettings,
    cli_host_override: Option<&str>,
) -> MetaserverConfig {
    if let Some(cli_host) = cli_host_override.map(str::trim).filter(|s| !s.is_empty()) {
        settings.host_override = Some(cli_host.to_owned());
    }
    let lines = read_m3_inms_strings(archive);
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

pub fn default_m3_game_name(net: &NetSettings) -> Text {
    let name = net.name.to_plain_utf8();
    let trimmed = name.trim();
    if trimmed.is_empty() {
        return Text::default();
    }
    let mut bytes = mandrake_common::mac_roman::encode(&format!("{trimmed}'s Game"));
    bytes.truncate(31);
    Text(bytes)
}

struct M3ScorePlayer {
    slot: usize,
    net_id: i32,
    team: i16,
    is_observer: bool,
    is_computer: bool,
    dropped: bool,
}

fn m3_score_players(
    runtime_players: &[M3PlayerRuntime],
    header_players: &[M3PlayerInfo],
) -> Vec<M3ScorePlayer> {
    if !runtime_players.is_empty() {
        runtime_players
            .iter()
            .map(|p| M3ScorePlayer {
                slot: p.slot,
                net_id: p.net_id,
                team: p.team,
                is_observer: p.is_observer,
                is_computer: p.is_computer,
                dropped: p.dropped,
            })
            .collect()
    } else {
        header_players
            .iter()
            .map(|p| M3ScorePlayer {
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

pub fn m3_game_player_teams_from_parts(
    game_id: u32,
    runtime_players: &[M3PlayerRuntime],
    header_players: &[M3PlayerInfo],
    lobby_players: &[PlayerData],
) -> GamePlayerTeams {
    let players = m3_score_players(runtime_players, header_players);
    let mut teams = Vec::new();
    for pl in &players {
        if pl.is_observer || pl.is_computer {
            continue;
        }
        let meta_id = resolve_player_metaserver_id(pl.slot, pl.net_id, lobby_players);
        let player_id = if meta_id > 0 {
            meta_id as u32
        } else if pl.net_id >= 0 {
            pl.net_id as u32
        } else {
            continue;
        };
        teams.push(GamePlayerTeamEntry {
            player_id,
            team_index: pl.team,
            unused: 0,
        });
    }
    GamePlayerTeams {
        game_id,
        flags: 0,
        teams,
    }
}

pub fn m3_game_player_teams_from_sim(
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

    let players = m3_score_players(runtime_players, header_players);

    if !team_rankings.is_empty() {
        let min_rank = team_rankings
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
        for tr in team_rankings {
            if usize::try_from(tr.team).is_ok_and(|t| t < GAME_SCORE_TEAMS) {
                *rank_counts.entry(normalize_place(tr.rank)).or_insert(0) += 1;
            }
        }
        let mut team_count = 0u16;
        for tr in team_rankings {
            let Ok(team_idx) = usize::try_from(tr.team) else {
                continue;
            };
            if team_idx >= GAME_SCORE_TEAMS {
                continue;
            }
            let place = normalize_place(tr.rank);
            let place_tie = i16::from(rank_counts.get(&place).copied().unwrap_or(0) > 1);
            packet.teams[team_idx] = GameScoreTeam {
                place,
                place_tie,
                spectators_or_valid: 1,
                eliminated: u16::from(tr.eliminated),
                team_score: tr.score,
            };
            team_count = team_count.saturating_add(1);
        }
        packet.team_count = team_count;
    } else if coop_flag != 0 {
        let victory = coop_victory.unwrap_or(false);
        let mut seen_teams = BTreeSet::new();
        for pl in &players {
            if pl.is_observer || pl.is_computer {
                continue;
            }
            if let Ok(team_idx) = usize::try_from(pl.team)
                && team_idx < GAME_SCORE_TEAMS
                && seen_teams.insert(team_idx)
            {
                packet.teams[team_idx] = GameScoreTeam {
                    place: i16::from(!victory),
                    place_tie: 0,
                    spectators_or_valid: 1,
                    eliminated: u16::from(!victory),
                    team_score: i32::from(victory),
                };
            }
        }
        packet.team_count = seen_teams.len() as u16;
    } else {
        let mut occupied: Vec<&M3TeamRuntime> = occupied_teams
            .iter()
            .filter(|t| {
                t.occupied && usize::try_from(t.team).is_ok_and(|idx| idx < GAME_SCORE_TEAMS)
            })
            .collect();
        occupied.sort_by_key(|t| t.team);
        let place_tie = i16::from(occupied.len() > 1);
        for t in &occupied {
            let team_idx = t.team as usize;
            packet.teams[team_idx] = GameScoreTeam {
                place: 0,
                place_tie,
                spectators_or_valid: 1,
                eliminated: u16::from(t.eliminated),
                team_score: t.score,
            };
        }
        packet.team_count = occupied.len() as u16;
    }

    let dropped_set: BTreeSet<usize> = dropped_players.iter().copied().collect();
    let mut score_players = Vec::new();
    for pl in &players {
        if pl.is_observer || pl.is_computer {
            continue;
        }
        let metaserver_id = resolve_player_metaserver_id(pl.slot, pl.net_id, lobby_players);
        let player_id = if metaserver_id > 0 {
            metaserver_id as u32
        } else if pl.net_id >= 0 {
            pl.net_id as u32
        } else {
            0
        };
        let stats = team_rankings
            .iter()
            .find(|tr| tr.team == pl.team)
            .map(|tr| (tr.kills, tr.casualties, tr.damage_dealt, tr.damage_taken))
            .or_else(|| {
                team_stats
                    .get(&pl.team)
                    .map(|st| (st.kills, st.casualties, st.damage_dealt, st.damage_taken))
            })
            .unwrap_or((0, 0, 0, 0));
        score_players.push(GameScorePlayer {
            team_index: pl.team,
            dropped: u16::from(pl.dropped || dropped_set.contains(&pl.slot)),
            player_id,
            units_killed: stats.0.min(i32::MAX as u32) as i32,
            units_lost: stats.1.min(i32::MAX as u32) as i32,
            damage_given: stats.2.min(i32::MAX as u32) as i32,
            damage_taken: stats.3.min(i32::MAX as u32) as i32,
            metaserver_id,
        });
    }
    packet.player_count = score_players.len() as u16;
    packet.players = score_players;
    packet
}

pub fn m3_game_score_from_sim(
    game_id: u32,
    host_user_id: u32,
    sim: &M3Sim,
    header: &M3RecordingHeader,
    lobby_players: &[PlayerData],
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

#[cfg(test)]
mod tests {
    use super::*;
    use mandrake_common::FourCC;
    use mandrake_tag::archive_writer::{MonolithTag, write_monolith};
    use mandrake_tag::header::{SBMonoHeader, SBTagHeader, encode_c_string};

    fn synthetic_m3_inms_archive(host_line: &str, rooms: &[&str]) -> TagArchive {
        let mut lines: Vec<String> = (0..39).map(|i| format!("line-{i}")).collect();
        lines[11] = host_line.to_owned();
        for room in rooms {
            lines.push((*room).to_owned());
        }
        let mut raw = Vec::new();
        for line in lines {
            raw.extend_from_slice(line.as_bytes());
            raw.push(b'\r');
        }
        raw.push(0);

        let mono_header = SBMonoHeader {
            r#type: 3,
            version: 0,
            name: encode_c_string("small"),
            description: [0; 64],
            entry_tag_count: 0,
            tag_list_count: 0,
            checksum: [0; 4],
            flags: 0,
            size: 0,
            header_checksum: [0; 4],
            padding: [0; 4],
            signature: SBMonoHeader::SIG_DNG2,
        };
        let tag = MonolithTag {
            header: SBTagHeader {
                identifier: 0,
                flags: 0,
                tag_type_idx: 0,
                name: encode_c_string("inms"),
                tag_type: FourCC::new(*b"stli"),
                tag_id: INMS,
                tag_data_offset: 0,
                tag_data_size: 0,
                user_data: 0,
                version: 1,
                destination: 0,
                owner_index: 0,
                signature: SBTagHeader::SIGNATURE,
            },
            data: raw,
        };
        let bytes = write_monolith(&mono_header, &[], &[tag]).unwrap();
        TagArchive::from_bytes(bytes).unwrap()
    }

    #[test]
    fn discover_m3_metaserver_config_reads_inms_and_applies_overrides() {
        let archive = synthetic_m3_inms_archive("balor.playmyth.net", &["Ash", "Bagrada"]);
        let base = discover_m3_metaserver_config(&archive, MetaserverSettings::default(), None);
        assert_eq!(base.default_host, "balor.playmyth.net");
        assert_eq!(base.default_port, DEFAULT_LOGIN_PORT);
        assert_eq!(base.room_names.get(&0), Some(&Text(b"Ash".to_vec())));
        assert_eq!(base.room_names.get(&1), Some(&Text(b"Bagrada".to_vec())));
        assert_eq!(
            base.active_endpoint(),
            ("balor.playmyth.net".to_owned(), DEFAULT_LOGIN_PORT)
        );

        let saved = MetaserverSettings {
            host_override: Some("saved.m3.test:6330".to_owned()),
            ..MetaserverSettings::default()
        };
        let from_saved = discover_m3_metaserver_config(&archive, saved.clone(), None);
        assert_eq!(
            from_saved.active_endpoint(),
            ("saved.m3.test".to_owned(), 6330)
        );

        let from_cli = discover_m3_metaserver_config(&archive, saved, Some("127.0.0.1:6400"));
        assert_eq!(from_cli.active_endpoint(), ("127.0.0.1".to_owned(), 6400));
    }

    #[test]
    fn m3_game_player_teams_and_score_builders_cover_competitive_and_coop() {
        let mut p0 = PlayerData::new(b"Connacht", b"West", [0; 8]);
        p0.net_id = 0;
        p0.metaserver = 1;
        p0.metaserver_id = 101;
        let mut p1 = PlayerData::new(b"Moagim", b"Dark", [0; 8]);
        p1.net_id = 1;
        p1.metaserver = 1;
        p1.metaserver_id = 202;
        let mut obs = PlayerData::new(b"Watcher", b"Obs", [0; 8]);
        obs.net_id = 2;
        obs.metaserver = 1;
        obs.metaserver_id = 303;
        let lobby = vec![p0, p1, obs];

        let runtime = vec![
            M3PlayerRuntime {
                slot: 0,
                net_id: 0,
                captain: 0,
                team: 0,
                initial_team: 0,
                flags: 0,
                is_observer: false,
                is_computer: false,
                dropped: false,
                name: "Connacht".to_owned(),
                team_name: "West".to_owned(),
                primary_color: [0; 3],
                secondary_color: [0; 3],
            },
            M3PlayerRuntime {
                slot: 1,
                net_id: 1,
                captain: 1,
                team: 1,
                initial_team: 1,
                flags: 0,
                is_observer: false,
                is_computer: false,
                dropped: false,
                name: "Moagim".to_owned(),
                team_name: "Dark".to_owned(),
                primary_color: [0; 3],
                secondary_color: [0; 3],
            },
            M3PlayerRuntime {
                slot: 2,
                net_id: 2,
                captain: 2,
                team: -1,
                initial_team: -1,
                flags: M3PlayerInfo::OBSERVER_FLAG,
                is_observer: true,
                is_computer: false,
                dropped: false,
                name: "Watcher".to_owned(),
                team_name: "Obs".to_owned(),
                primary_color: [0; 3],
                secondary_color: [0; 3],
            },
        ];

        let teams = m3_game_player_teams_from_parts(77, &runtime, &[], &lobby);
        assert_eq!(teams.game_id, 77);
        assert_eq!(teams.teams.len(), 2);
        assert_eq!(teams.teams[0].player_id, 101);
        assert_eq!(teams.teams[0].team_index, 0);
        assert_eq!(teams.teams[1].player_id, 202);
        assert_eq!(teams.teams[1].team_index, 1);

        let rankings = vec![
            M3TeamScoreSnapshot {
                team: 0,
                rank: 1,
                score: 500,
                flags_held: 0,
                flag_time: 0,
                eliminated: false,
                occupied: true,
                active_players: 1,
                kills: 12,
                casualties: 3,
                damage_dealt: 900,
                damage_taken: 250,
                survivors: 5,
            },
            M3TeamScoreSnapshot {
                team: 1,
                rank: 2,
                score: 120,
                flags_held: 0,
                flag_time: 0,
                eliminated: true,
                occupied: true,
                active_players: 0,
                kills: 3,
                casualties: 12,
                damage_dealt: 250,
                damage_taken: 900,
                survivors: 0,
            },
        ];

        let score = m3_game_score_from_parts(
            77,
            0,
            0,
            18_000,
            4500,
            101,
            &rankings,
            &[],
            &HashMap::new(),
            None,
            &runtime,
            &[],
            &lobby,
            &[1],
        );
        assert_eq!(score.game_id, 77);
        assert_eq!(score.host_player_id, 101);
        assert_eq!(score.team_count, 2);
        assert_eq!(score.teams[0].place, 0);
        assert_eq!(score.teams[0].place_tie, 0);
        assert_eq!(score.teams[0].eliminated, 0);
        assert_eq!(score.teams[0].team_score, 500);
        assert_eq!(score.teams[1].place, 1);
        assert_eq!(score.teams[1].eliminated, 1);
        assert_eq!(score.player_count, 2);
        assert_eq!(score.players[0].player_id, 101);
        assert_eq!(score.players[0].dropped, 0);
        assert_eq!(score.players[0].units_killed, 12);
        assert_eq!(score.players[1].player_id, 202);
        assert_eq!(score.players[1].dropped, 1);
        assert_eq!(score.players[1].units_lost, 12);

        let coop = m3_game_score_from_parts(
            88,
            0,
            mandrake_common::game_options::COOPERATIVE,
            0,
            1200,
            101,
            &[],
            &[],
            &HashMap::new(),
            Some(true),
            &runtime[..1],
            &[],
            &lobby,
            &[],
        );
        assert_eq!(coop.coop_flag, 1);
        assert_eq!(coop.team_count, 1);
        assert_eq!(coop.teams[0].place, 0);
        assert_eq!(coop.teams[0].eliminated, 0);
        assert_eq!(coop.teams[0].team_score, 1);
    }
}
