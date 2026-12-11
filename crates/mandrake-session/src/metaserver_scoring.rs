use std::collections::BTreeMap;

use mandrake_common::FourCC;
use mandrake_net::metaserver::wire::{
    GAME_SCORE_TEAMS, GamePlayerTeamEntry, GamePlayerTeams, GameScorePacket, GameScorePlayer,
    GameScoreTeam,
};
use mandrake_net::player_data::{PLAYER_DATA_SIZE, PlayerData};
use mandrake_rec::CommandPacket;
use mandrake_rec::header::MonsterInitializer;
use mandrake_rec::writer::{
    BlockSizes, MAX_BLOCK_BYTES, NewGameData, RECORDING_GROUP, RECORDING_VERSION,
    initializer_block, recording_header, tag_header,
};

pub const RECORDING_HEADER_CHUNK_SIZE: usize = 1024;
pub const RECORDING_COMMAND_CHUNK_SIZE: usize = 1024;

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
    pub score: i32,
    pub eliminated: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct GameScoreSnapshot {
    pub game_type: i16,
    pub game_options: u32,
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

pub fn build_game_player_teams(
    game_id: u32,
    players: &[ScorePlayerSnapshot],
    game: Option<&NewGameData>,
) -> GamePlayerTeams {
    let records = game.map(player_records_from_new_game).unwrap_or_default();
    let mut teams = Vec::new();
    for pl in players {
        if pl.is_observer {
            continue;
        }
        let meta_id = resolve_player_metaserver_id(pl.sim_index, pl.net_id, &records);
        let player_id = if meta_id > 0 {
            meta_id as u32
        } else if pl.net_id >= 0 {
            pl.net_id as u32
        } else {
            continue;
        };
        teams.push(GamePlayerTeamEntry {
            player_id,
            team_index: pl.team_index,
            unused: 0,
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
    let records = game.map(player_records_from_new_game).unwrap_or_default();
    let time_limit = game
        .and_then(|g| {
            g.0.get(NEW_GAME_TIME_LIMIT_OFFSET..NEW_GAME_TIME_LIMIT_OFFSET + 4)
        })
        .map_or(0, |b| i32::from_be_bytes([b[0], b[1], b[2], b[3]]));
    let coop_flag =
        u32::from((snapshot.game_options & mandrake_common::game_options::COOPERATIVE) != 0);
    let mut packet = GameScorePacket {
        game_id,
        game_type: snapshot.game_type.max(0) as u16,
        options_or_flags: (snapshot.game_options & 0xffff) as u16,
        coop_flag,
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

    let mut rank_counts: BTreeMap<i16, usize> = BTreeMap::new();
    for tr in &snapshot.team_rankings {
        if usize::try_from(tr.team).is_ok_and(|t| t < GAME_SCORE_TEAMS) {
            *rank_counts.entry(tr.rank).or_insert(0) += 1;
        }
    }

    let mut team_count = 0u16;
    for tr in &snapshot.team_rankings {
        let Ok(team_idx) = usize::try_from(tr.team) else {
            continue;
        };
        if team_idx >= GAME_SCORE_TEAMS {
            continue;
        }
        let place_tie = i16::from(rank_counts.get(&tr.rank).copied().unwrap_or(0) > 1);
        packet.teams[team_idx] = GameScoreTeam {
            place: tr.rank,
            place_tie,
            spectators_or_valid: 1,
            eliminated: u16::from(tr.eliminated),
            team_score: tr.score,
        };
        team_count = team_count.saturating_add(1);
    }
    packet.team_count = team_count;

    let mut players = Vec::new();
    for pl in &snapshot.players {
        if pl.is_observer {
            continue;
        }
        let metaserver_id = resolve_player_metaserver_id(pl.sim_index, pl.net_id, &records);
        let player_id = if metaserver_id > 0 {
            metaserver_id as u32
        } else if pl.net_id >= 0 {
            pl.net_id as u32
        } else {
            0
        };
        players.push(GameScorePlayer {
            team_index: pl.team_index,
            dropped: u16::from(pl.dropped),
            player_id,
            units_killed: pl.units_killed,
            units_lost: pl.units_lost,
            damage_given: pl.damage_given,
            damage_taken: pl.damage_taken,
            metaserver_id,
        });
    }
    packet.player_count = players.len() as u16;
    packet.players = players;
    packet
}

#[derive(Debug, Default)]
pub struct MetaserverRecordingStream {
    active: bool,
    header_sent: bool,
    streamed_commands: usize,
    block_buf: Vec<u8>,
    block_count: u16,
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
            self.block_buf.clear();
            self.block_count = 0;
        }
    }

    pub fn build_header_chunks(
        &mut self,
        game: &NewGameData,
        initializers: &[MonsterInitializer],
        name: &[u8],
    ) -> Vec<Vec<u8>> {
        if !self.active || self.header_sent {
            return Vec::new();
        }
        let init_block = initializer_block(initializers);
        let sizes = BlockSizes {
            initializers: init_block.len(),
            ..BlockSizes::default()
        };
        let tag_hdr = tag_header(name, RECORDING_GROUP, FourCC(*b"film"), RECORDING_VERSION);
        let rec_hdr = recording_header(0, game, 0, sizes, false);
        let mut full = Vec::with_capacity(tag_hdr.len() + rec_hdr.len() + init_block.len());
        full.extend_from_slice(&tag_hdr);
        full.extend_from_slice(&rec_hdr);
        full.extend_from_slice(&init_block);
        self.header_sent = true;
        self.streamed_commands = 0;
        self.block_buf.clear();
        self.block_count = 0;
        full.chunks(RECORDING_HEADER_CHUNK_SIZE)
            .map(|c| c.to_vec())
            .collect()
    }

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
                if self.block_buf.len() + encoded.len() > MAX_BLOCK_BYTES {
                    self.flush_block(&mut out, false);
                }
                self.block_buf.extend_from_slice(&encoded);
                self.block_count = self.block_count.wrapping_add(1);
            }
            self.streamed_commands = commands.len();
        }
        out
    }

    pub fn finish(
        &mut self,
        commands: &[CommandPacket],
        final_tick: u32,
    ) -> (Vec<Vec<u8>>, Option<u32>) {
        if !self.active || !self.header_sent {
            self.set_active(false);
            return (Vec::new(), None);
        }
        let mut out = self.drain_command_chunks(commands);
        self.flush_block(&mut out, true);
        self.set_active(false);
        (out, Some(final_tick))
    }

    fn flush_block(&mut self, out: &mut Vec<Vec<u8>>, last: bool) {
        if self.block_buf.is_empty() && !last {
            return;
        }
        let mut block = Vec::with_capacity(8 + self.block_buf.len());
        block.extend_from_slice(&u32::from(last).to_be_bytes());
        block.extend_from_slice(&(self.block_buf.len() as u16).to_be_bytes());
        block.extend_from_slice(&self.block_count.to_be_bytes());
        block.extend_from_slice(&self.block_buf);
        self.block_buf.clear();
        self.block_count = 0;
        for chunk in block.chunks(RECORDING_COMMAND_CHUNK_SIZE) {
            out.push(chunk.to_vec());
        }
    }
}

#[cfg(test)]
mod tests {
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
                    player_id: 2,
                    team_index: 1,
                    unused: 0,
                },
            ]
        );

        let snapshot = GameScoreSnapshot {
            game_type: 2,
            game_options: mandrake_common::game_options::COOPERATIVE | 0x0010,
            elapsed_time: 1234,
            has_statistics: true,
            team_rankings: vec![
                ScoreTeamRankingSnapshot {
                    team: 0,
                    rank: 1,
                    score: 10,
                    eliminated: false,
                },
                ScoreTeamRankingSnapshot {
                    team: 1,
                    rank: 1,
                    score: 10,
                    eliminated: true,
                },
            ],
            players,
        };

        let score = build_game_score_packet(77, &snapshot, Some(&game), 555);
        assert_eq!(score.game_id, 77);
        assert_eq!(score.game_type, 2);
        assert_eq!(score.coop_flag, 1);
        assert_eq!(score.time_limit, 18_000);
        assert_eq!(score.elapsed_time, 1234);
        assert_eq!(score.host_player_id, 555);
        assert_eq!(score.team_count, 2);
        assert_eq!(score.teams[0].place, 1);
        assert_eq!(score.teams[0].place_tie, 1);
        assert_eq!(score.teams[0].eliminated, 0);
        assert_eq!(score.teams[1].place_tie, 1);
        assert_eq!(score.teams[1].eliminated, 1);
        assert_eq!(score.player_count, 2);
        assert_eq!(score.players[0].player_id, 1001);
        assert_eq!(score.players[0].metaserver_id, 1001);
        assert_eq!(score.players[0].units_killed, 5);
        assert_eq!(score.players[1].player_id, 2);
        assert_eq!(score.players[1].metaserver_id, 0);
        assert_eq!(score.players[1].dropped, 1);
    }

    #[test]
    fn recording_stream_chunks_header_commands_and_end() {
        let game = NewGameData::solo(&mandrake_rec::writer::SoloNewGame {
            mesh: FourCC(*b"02wi"),
            difficulty: 2,
            seed: 0x1234_5678,
            options: 0,
            plugins: Vec::new(),
        });
        let mut stream = MetaserverRecordingStream::new();
        assert!(stream.build_header_chunks(&game, &[], b"Test").is_empty());

        stream.set_active(true);
        let hdr = stream.build_header_chunks(&game, &[], b"Session Film");
        assert!(!hdr.is_empty());
        assert!(stream.header_sent());
        assert!(hdr.iter().all(|c| c.len() <= RECORDING_HEADER_CHUNK_SIZE));

        let cmd = CommandPacket::parse(1, 0, 1, &[1, 2, 3, 4]);
        let _mid = stream.drain_command_chunks(std::slice::from_ref(&cmd));
        let (final_chunks, final_tick) = stream.finish(&[cmd], 456);
        assert!(!final_chunks.is_empty());
        assert_eq!(final_tick, Some(456));
        assert!(!stream.is_active());
    }
}
