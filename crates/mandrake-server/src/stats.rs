use std::collections::BTreeMap;
use std::io;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use anyhow::{Context, anyhow, bail};
use mandrake_common::{FourCC, NativeVfs};
use mandrake_net::ours::{SERVER_MARK, is_bot_record};
use mandrake_net::player_data::{PlayerData, until_nul};
use mandrake_rec::Recording;
use mandrake_rec::writer::NewGameData;
use mandrake_session::metaserver_scoring::player_records_from_new_game;
use mandrake_sim::engine_rng::GameParameters;
use mandrake_sim::players::GameSetup;
use mandrake_sim::{MapSource, Simulation};
use mandrake_tag::{MeshTag, SBEntryTag, TagArchive};
use serde::{Deserialize, Serialize};

use crate::bot::imitation::{build_tag_corpus, resolve_film_m3_override, resolve_film_tag_paths};
use crate::bot::trace::game_type_name;
use crate::metaserver_host::game_score_from_sim;

pub const MATCH_SUMMARY_SCHEMA_VERSION: u32 = 1;

const NEW_GAME_MESH_TAG_OFFSET: usize = 0x0c;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MatchSummary {
    pub schema_version: u32,
    pub film: String,
    pub ended_unix: u64,
    pub game_name: String,
    pub map_tag: String,
    pub map_name: String,
    pub game_type: u16,
    pub game_type_name: String,
    pub duration_ticks: u32,
    pub end_code: i16,
    pub out_of_sync: usize,
    pub bot_difficulty: Option<String>,
    pub teams: Vec<TeamSummary>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TeamSummary {
    pub team_index: i16,
    pub team_name: String,
    pub place: i16,
    pub place_tie: bool,
    pub eliminated: bool,
    pub spectators: bool,
    pub has_bots: bool,
    pub has_humans: bool,
    pub players: Vec<PlayerSummary>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlayerSummary {
    pub slot: usize,
    pub name: String,
    pub team_name: String,
    pub is_bot: bool,
    pub is_host: bool,
    pub metaserver_id: u32,
    pub dropped: bool,
    pub kills: i32,
    pub losses: i32,
    pub damage_dealt: i32,
    pub damage_taken: i32,
}

pub struct MatchSummaryMeta<'a> {
    pub film: &'a str,
    pub ended_unix: u64,
    pub game_name: &'a str,
    pub map_tag: Option<&'a str>,
    pub map_name: Option<&'a str>,
    pub bot_difficulty: Option<&'a str>,
}

pub fn sidecar_path(film_path: &Path) -> PathBuf {
    let parent = film_path.parent().unwrap_or_else(|| Path::new(""));
    let Some(file_name) = film_path.file_name().and_then(|n| n.to_str()) else {
        return film_path.with_extension("stats.json");
    };
    let stem = strip_recording_ext(file_name);
    let out_name = format!("{stem}.stats.json");
    if parent.as_os_str().is_empty() {
        PathBuf::from(out_name)
    } else {
        parent.join(out_name)
    }
}

fn strip_recording_ext(name: &str) -> &str {
    for ext in [".m2rec", ".tflrec", ".m3rec"] {
        if name.len() > ext.len() && name[name.len() - ext.len()..].eq_ignore_ascii_case(ext) {
            return &name[..name.len() - ext.len()];
        }
    }
    name
}

pub fn write_match_summary(film_path: &Path, summary: &MatchSummary) -> io::Result<PathBuf> {
    let path = sidecar_path(film_path);
    let mut json = serde_json::to_vec_pretty(summary)
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
    json.push(b'\n');
    mandrake_common::desktop::write_replacing(&path, &json)?;
    Ok(path)
}

pub fn build_match_summary(
    sim: &Simulation,
    game: Option<&NewGameData>,
    meta: MatchSummaryMeta<'_>,
) -> MatchSummary {
    let records = game.map(player_records_from_new_game).unwrap_or_default();
    let score = game_score_from_sim(0, sim, game, 0);
    let stats_view = sim.statistics();

    let map_tag = meta
        .map_tag
        .map(str::to_owned)
        .or_else(|| game.and_then(mesh_tag_from_new_game))
        .unwrap_or_default();
    let map_name = meta
        .map_name
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .unwrap_or_else(|| map_tag.clone());

    let mut team_groups: BTreeMap<(bool, i16), Vec<PlayerSummary>> = BTreeMap::new();
    let mut any_bot = false;

    let resolved_records = resolve_player_records(&records, sim);
    for (slot, pl) in sim.engine.players.players.iter().enumerate() {
        let dropped = pl.flags & 4 != 0;
        let record = resolved_records[slot].and_then(|idx| records.get(idx));
        let is_observer = pl.field_09 != 0 || pl.flags & 0x40 != 0;
        let is_bot = record.is_some_and(is_bot_record);
        let is_host = if records.is_empty() {
            slot == 0 && pl.id == 0 && !dropped
        } else {
            record.is_some_and(|r| r.field_22 == SERVER_MARK)
        };
        if is_bot {
            any_bot = true;
        }
        let name = record
            .map(|r| decode_myth2_text(&r.appearance.name))
            .filter(|s| !s.is_empty())
            .or_else(|| {
                sim.engine
                    .players
                    .names
                    .get(slot)
                    .map(|raw| decode_myth2_text(raw))
            })
            .unwrap_or_default();
        let team_name = record
            .map(|r| decode_myth2_text(&r.appearance.team_name))
            .unwrap_or_default();
        let metaserver_id = record
            .filter(|r| r.metaserver != 0 && r.metaserver_id > 0)
            .map_or(0, |r| r.metaserver_id as u32);
        let ranking = stats_view.as_ref().and_then(|v| {
            v.statistics
                .player_rankings
                .iter()
                .find(|r| r.player == slot as i16)
        });

        let summary = PlayerSummary {
            slot,
            name,
            team_name,
            is_bot,
            is_host,
            metaserver_id,
            dropped,
            kills: ranking.map_or(0, |r| r.kills),
            losses: ranking.map_or(0, |r| r.losses),
            damage_dealt: ranking.map_or(0, |r| r.damage_dealt),
            damage_taken: ranking.map_or(0, |r| r.damage_taken),
        };

        let team_index = if is_observer {
            -1
        } else if pl.field_0b >= 0 {
            i16::from(pl.field_0b)
        } else {
            i16::from(pl.team)
        };
        team_groups
            .entry((is_observer, team_index))
            .or_default()
            .push(summary);
    }

    let mut teams = Vec::with_capacity(team_groups.len());
    for ((spectators, team_index), players) in team_groups {
        let (place, place_tie, eliminated) = if spectators {
            (0, false, false)
        } else if let Some(result) = score.team_result(team_index) {
            (
                result.place.saturating_add(1),
                score.is_tied(result.place),
                result.eliminated != 0,
            )
        } else {
            let eliminated = usize::try_from(team_index)
                .ok()
                .and_then(|idx| sim.engine.players.teams.get(idx))
                .is_some_and(|t| t.flags & 1 != 0);
            (0, false, eliminated)
        };

        let team_name = if spectators {
            "Spectators".to_owned()
        } else {
            resolve_team_name(sim, team_index, &players)
        };

        let has_bots = players.iter().any(|p| p.is_bot);
        let has_humans = players
            .iter()
            .any(|p| !p.is_bot && !(spectators && p.is_host));

        teams.push(TeamSummary {
            team_index,
            team_name,
            place,
            place_tie,
            eliminated,
            spectators,
            has_bots,
            has_humans,
            players,
        });
    }

    teams.sort_by_key(|t| (t.spectators, t.place == 0, t.place, t.team_index));

    let game_type = sim.engine.game_type.max(0) as u16;
    MatchSummary {
        schema_version: MATCH_SUMMARY_SCHEMA_VERSION,
        film: meta.film.to_owned(),
        ended_unix: meta.ended_unix,
        game_name: meta.game_name.to_owned(),
        map_tag,
        map_name,
        game_type,
        game_type_name: game_type_name(sim.engine.game_type).to_owned(),
        duration_ticks: sim.current_tick,
        end_code: sim.engine.game.end_code,
        out_of_sync: sim.out_of_sync.len(),
        bot_difficulty: if any_bot {
            meta.bot_difficulty.map(str::to_owned)
        } else {
            None
        },
        teams,
    }
}

pub fn replay_film_stats(
    film_path: &Path,
    data_dir: &Path,
    plugins_dir: Option<&Path>,
) -> anyhow::Result<MatchSummary> {
    let bytes = std::fs::read(film_path)
        .with_context(|| format!("reading film {}", film_path.display()))?;
    let rec = Recording::from_bytes(&bytes)
        .map_err(|e| anyhow!("parsing film {}: {e}", film_path.display()))?;

    let corpus = build_tag_corpus(data_dir, plugins_dir)?;
    let tag_paths = resolve_film_tag_paths(&rec, &corpus).ok_or_else(|| {
        let names: Vec<&str> = rec
            .header
            .active_plugins
            .iter()
            .map(|p| p.name.as_str())
            .collect();
        anyhow!(
            "missing required plugin(s) for film {}: {:?}",
            film_path.display(),
            names
        )
    })?;

    let m3_override = resolve_film_m3_override(&rec, &corpus, &tag_paths)?;
    let vfs = NativeVfs::new(".");
    let mut archives = Vec::with_capacity(tag_paths.len());
    for p in &tag_paths {
        let arch = TagArchive::open(&vfs, &p.to_string_lossy())
            .map_err(|e| anyhow!("opening tag archive {}: {e}", p.display()))?;
        archives.push(arch);
    }
    let mesh_id = rec.header.mesh_tag_id;
    let (mesh_data, mesh, m3_map_name, has_m3_override) = match m3_override {
        Some(m3) => (
            m3.patched_m2_bytes,
            m3.patched_m2_mesh,
            m3.map_display_name,
            true,
        ),
        None => {
            let data = archives
                .iter()
                .rev()
                .find_map(|a| {
                    a.find_tag_by_id(FourCC::new(*b"mesh"), mesh_id)
                        .and_then(|e| a.get_tag_data(e).ok())
                })
                .with_context(|| format!("mesh tag {mesh_id:?} not found in archives"))?;
            let parsed =
                MeshTag::from_bytes(&data).map_err(|e| anyhow!("parsing mesh {mesh_id:?}: {e}"))?;
            (data, parsed, None, false)
        }
    };
    let tags = |g: [u8; 4], id: FourCC| {
        if has_m3_override && g == *b"mesh" && id == mesh_id {
            return Some(mesh_data.clone());
        }
        archives.iter().rev().find_map(|a| {
            a.find_tag_by_id(FourCC::new(g), id)
                .and_then(|e| a.get_tag_data(e).ok())
        })
    };
    let params = GameParameters::from_film(&bytes)
        .ok_or_else(|| anyhow!("failed to decode GameParameters from film"))?;
    let setup = GameSetup::from_film(&bytes)
        .ok_or_else(|| anyhow!("failed to decode GameSetup from film"))?;

    let map = MapSource {
        mesh_data: &mesh_data,
        mesh: &mesh,
        tags: &tags,
        params,
    };
    let (mut sim, set_up) = Simulation::replay_film(&rec, setup, &map);
    if let Err(e) = &set_up.load {
        bail!("map setup failed: {e}");
    }

    let film_last = rec.tick_commands.iter().map(|t| t.tick).max().unwrap_or(0);
    let tick_limit = if rec.header.end_tick > 0 {
        rec.header.end_tick
    } else {
        film_last
    };

    while sim.current_tick <= tick_limit
        && sim.engine_stop.is_none()
        && !sim.ticks_stopped()
        && !sim.engine.game.game_over
    {
        let t = sim.current_tick;
        sim.step_with_commands();
        if sim.current_tick <= t {
            break;
        }
    }

    let ended_unix = std::fs::metadata(film_path)
        .ok()
        .and_then(|m| m.modified().ok())
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map_or(0, |d| d.as_secs());
    let film_name = film_path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or_default();
    let map_tag = mesh_id.as_str().to_owned();
    let map_name = m3_map_name.or_else(|| resolve_map_name_from_archives(&archives, mesh_id));
    let new_game =
        mandrake_rec::header::game_parameters(&bytes).map(|slice| NewGameData(slice.to_vec()));

    Ok(build_match_summary(
        &sim,
        new_game.as_ref(),
        MatchSummaryMeta {
            film: film_name,
            ended_unix,
            game_name: &rec.header.name,
            map_tag: Some(&map_tag),
            map_name: map_name.as_deref(),
            bot_difficulty: None,
        },
    ))
}

pub(crate) fn decode_myth2_text(raw: &[u8]) -> String {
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

fn resolve_player_records(records: &[PlayerData], sim: &Simulation) -> Vec<Option<usize>> {
    let players = &sim.engine.players.players;
    let mut matched = vec![None; players.len()];
    let mut used = vec![false; records.len()];

    let sim_name = |slot: usize| -> Option<String> {
        sim.engine
            .players
            .names
            .get(slot)
            .map(|raw| decode_myth2_text(raw))
            .filter(|s| !s.is_empty())
    };
    let name_matches =
        |r: &PlayerData, target: &str| decode_myth2_text(&r.appearance.name) == target;
    let slot_is_observer =
        |pl: &mandrake_sim::players::Player| pl.field_09 != 0 || pl.flags & 0x40 != 0;
    let record_compatible_with_slot =
        |r: &PlayerData, is_obs: bool| is_obs || r.field_22 != SERVER_MARK;

    for (slot, pl) in players.iter().enumerate() {
        let dropped = pl.flags & 4 != 0;
        if dropped || pl.id == 0 {
            continue;
        }
        let idx = records
            .get(slot)
            .filter(|r| !used[slot] && r.net_id == pl.id)
            .map(|_| slot)
            .or_else(|| {
                records
                    .iter()
                    .enumerate()
                    .find(|&(i, r)| !used[i] && r.net_id == pl.id)
                    .map(|(i, _)| i)
            });
        if let Some(i) = idx {
            matched[slot] = Some(i);
            used[i] = true;
        }
    }

    for (slot, pl) in players.iter().enumerate() {
        let dropped = pl.flags & 4 != 0;
        if matched[slot].is_some() || dropped || pl.id != 0 {
            continue;
        }
        let is_obs = slot_is_observer(pl);
        let target_name = sim_name(slot);
        let idx = target_name
            .as_deref()
            .and_then(|name| {
                records
                    .iter()
                    .enumerate()
                    .find(|&(i, r)| {
                        !used[i]
                            && r.net_id == 0
                            && record_compatible_with_slot(r, is_obs)
                            && name_matches(r, name)
                    })
                    .map(|(i, _)| i)
            })
            .or_else(|| {
                records
                    .get(slot)
                    .filter(|r| {
                        !used[slot] && r.net_id == 0 && record_compatible_with_slot(r, is_obs)
                    })
                    .map(|_| slot)
            })
            .or_else(|| {
                records
                    .iter()
                    .enumerate()
                    .find(|&(i, r)| {
                        !used[i] && r.net_id == 0 && record_compatible_with_slot(r, is_obs)
                    })
                    .map(|(i, _)| i)
            })
            .or_else(|| {
                target_name.as_deref().and_then(|name| {
                    records
                        .iter()
                        .enumerate()
                        .find(|&(i, r)| {
                            !used[i]
                                && record_compatible_with_slot(r, is_obs)
                                && name_matches(r, name)
                        })
                        .map(|(i, _)| i)
                })
            });
        if let Some(i) = idx {
            matched[slot] = Some(i);
            used[i] = true;
        }
    }

    for (slot, pl) in players.iter().enumerate() {
        if matched[slot].is_some() {
            continue;
        }
        let is_obs = slot_is_observer(pl);
        let target_name = sim_name(slot);
        let idx = (pl.id != 0)
            .then(|| {
                records
                    .get(slot)
                    .filter(|r| !used[slot] && r.net_id == pl.id)
                    .map(|_| slot)
                    .or_else(|| {
                        records
                            .iter()
                            .enumerate()
                            .find(|&(i, r)| !used[i] && r.net_id == pl.id)
                            .map(|(i, _)| i)
                    })
            })
            .flatten()
            .or_else(|| {
                target_name.as_deref().and_then(|name| {
                    records
                        .iter()
                        .enumerate()
                        .find(|&(i, r)| {
                            !used[i]
                                && record_compatible_with_slot(r, is_obs)
                                && name_matches(r, name)
                        })
                        .map(|(i, _)| i)
                })
            });
        if let Some(i) = idx {
            matched[slot] = Some(i);
            used[i] = true;
        }
    }

    matched
}

fn mesh_tag_from_new_game(game: &NewGameData) -> Option<String> {
    let b = game
        .0
        .get(NEW_GAME_MESH_TAG_OFFSET..NEW_GAME_MESH_TAG_OFFSET + 4)?;
    let tag = FourCC::new([b[0], b[1], b[2], b[3]]);
    Some(tag.as_str().to_owned())
}

fn resolve_team_name(sim: &Simulation, team_index: i16, players: &[PlayerSummary]) -> String {
    if let Ok(idx) = usize::try_from(team_index)
        && let Some(team) = sim.engine.players.teams.get(idx)
        && let Ok(captain_slot) = usize::try_from(team.player)
        && let Some(captain) = players.iter().find(|p| p.slot == captain_slot)
        && !captain.team_name.is_empty()
    {
        return captain.team_name.clone();
    }
    if let Some(name) = players
        .iter()
        .map(|p| p.team_name.as_str())
        .find(|s| !s.is_empty())
    {
        return name.to_owned();
    }
    if let Some(name) = players
        .iter()
        .map(|p| p.name.as_str())
        .find(|s| !s.is_empty())
    {
        return name.to_owned();
    }
    format!("Team {}", team_index + 1)
}

fn entry_display_name(entry: &SBEntryTag) -> Vec<u8> {
    let mut buf = Vec::with_capacity(64);
    buf.extend_from_slice(&entry.display_name);
    buf.extend_from_slice(&entry.description);
    let end = buf
        .iter()
        .position(|&b| b == 0)
        .unwrap_or(buf.len())
        .min(63);
    buf[..end].to_vec()
}

fn resolve_map_name_from_archives(archives: &[TagArchive], mesh_id: FourCC) -> Option<String> {
    let mut fallback = None;
    for archive in archives.iter().rev() {
        if let Some(entry) = archive.entry_tags().iter().find(|e| e.tag_id == mesh_id) {
            let name = decode_myth2_text(&entry_display_name(entry));
            if !name.is_empty() {
                return Some(name);
            }
        }
        if fallback.is_none()
            && let Some(tag) = archive.find_tag_by_id(FourCC::new(*b"mesh"), mesh_id)
        {
            let name = decode_myth2_text(tag.name.as_bytes());
            if !name.is_empty() {
                fallback = Some(name);
            }
        }
    }
    fallback
}

#[cfg(test)]
mod tests {
    use super::*;
    use mandrake_net::ours::BOT_MARK;
    use mandrake_net::player_data::PLAYER_DATA_SIZE;
    use mandrake_sim::players::{Player, Team, player_name};
    use mandrake_sim::statistics::{PlayerRanking, TeamRanking};

    fn make_new_game(mesh: [u8; 4], players: &[PlayerData]) -> NewGameData {
        let mut buf = vec![0u8; 0x230 + 16 * PLAYER_DATA_SIZE];
        buf[0x0c..0x10].copy_from_slice(&mesh);
        buf[0x22c..0x22e].copy_from_slice(&(players.len() as u16).to_be_bytes());
        for (i, pd) in players.iter().enumerate() {
            let start = 0x230 + i * PLAYER_DATA_SIZE;
            buf[start..start + PLAYER_DATA_SIZE].copy_from_slice(&pd.to_bytes());
        }
        NewGameData(buf)
    }

    #[test]
    fn sidecar_path_replaces_m2rec_extension() {
        assert_eq!(
            sidecar_path(Path::new("/var/films/room-001-1700000000.m2rec")),
            PathBuf::from("/var/films/room-001-1700000000.stats.json")
        );
        assert_eq!(
            sidecar_path(Path::new("match.v2.m2rec")),
            PathBuf::from("match.v2.stats.json")
        );
    }

    #[test]
    fn build_and_roundtrip_match_summary_with_bots_humans_and_observer() {
        let mut host = PlayerData::new(b"Server", b"Server", [0; 8]);
        host.net_id = 0;
        host.field_22 = SERVER_MARK;

        let mut human = PlayerData::new(b"|pAlice", b"Light", [0; 8]);
        human.net_id = 1;
        human.metaserver = 1;
        human.metaserver_id = 42;

        let mut bot = PlayerData::new(b"Alric", b"Dark", [0; 8]);
        bot.net_id = 2;
        bot.field_22 = BOT_MARK;

        let game = make_new_game(*b"18gi", &[host, human, bot]);

        let mut sim = Simulation::new(0);
        sim.current_tick = 1800;
        sim.engine.game_type = 0;
        sim.engine.game.end_code = 1;
        sim.engine.players.players = vec![
            Player {
                flags: 0,
                field_09: 1,
                team: -1,
                field_0b: -1,
                id: 0,
            },
            Player {
                flags: 0,
                field_09: 0,
                team: 0,
                field_0b: 0,
                id: 1,
            },
            Player {
                flags: 4,
                field_09: 0,
                team: 1,
                field_0b: 1,
                id: 2,
            },
        ];
        sim.engine.players.names = vec![
            player_name(b"Server"),
            player_name(b"Alice"),
            player_name(b"Alric"),
        ];
        sim.engine.players.teams = vec![
            Team {
                flags: 0,
                players: 1,
                player: 1,
            },
            Team {
                flags: 1,
                players: 1,
                player: 2,
            },
        ];
        sim.engine.statistics.rebuilds = 1;
        sim.engine.statistics.team_rankings = vec![
            TeamRanking {
                team: 0,
                rank: 0,
                ..TeamRanking::default()
            },
            TeamRanking {
                team: 1,
                rank: 1,
                ..TeamRanking::default()
            },
        ];
        sim.engine.statistics.player_rankings = vec![
            PlayerRanking {
                player: 1,
                kills: 12,
                losses: 3,
                damage_dealt: 950,
                damage_taken: 220,
                ..PlayerRanking::default()
            },
            PlayerRanking {
                player: 2,
                kills: 3,
                losses: 12,
                damage_dealt: 220,
                damage_taken: 950,
                ..PlayerRanking::default()
            },
        ];

        let summary = build_match_summary(
            &sim,
            Some(&game),
            MatchSummaryMeta {
                film: "001-1700000000.m2rec",
                ended_unix: 1_700_000_000,
                game_name: "Bot Arena",
                map_tag: None,
                map_name: Some("Gimble in the Wabe"),
                bot_difficulty: Some("hard"),
            },
        );

        assert_eq!(summary.schema_version, 1);
        assert_eq!(summary.film, "001-1700000000.m2rec");
        assert_eq!(summary.ended_unix, 1_700_000_000);
        assert_eq!(summary.game_name, "Bot Arena");
        assert_eq!(summary.map_tag, "18gi");
        assert_eq!(summary.map_name, "Gimble in the Wabe");
        assert_eq!(summary.game_type, 0);
        assert_eq!(summary.game_type_name, "Body Count");
        assert_eq!(summary.duration_ticks, 1800);
        assert_eq!(summary.end_code, 1);
        assert_eq!(summary.out_of_sync, 0);
        assert_eq!(summary.bot_difficulty.as_deref(), Some("hard"));
        assert_eq!(summary.teams.len(), 3);

        let t1 = &summary.teams[0];
        assert_eq!(t1.team_index, 0);
        assert_eq!(t1.team_name, "Light");
        assert_eq!(t1.place, 1);
        assert!(!t1.place_tie);
        assert!(!t1.eliminated);
        assert!(!t1.spectators);
        assert!(!t1.has_bots);
        assert!(t1.has_humans);
        assert_eq!(t1.players.len(), 1);
        assert_eq!(t1.players[0].name, "Alice");
        assert_eq!(t1.players[0].metaserver_id, 42);
        assert_eq!(t1.players[0].kills, 12);
        assert!(!t1.players[0].is_bot);
        assert!(!t1.players[0].is_host);

        let t2 = &summary.teams[1];
        assert_eq!(t2.team_index, 1);
        assert_eq!(t2.team_name, "Dark");
        assert_eq!(t2.place, 2);
        assert!(!t2.place_tie);
        assert!(t2.eliminated);
        assert!(!t2.spectators);
        assert!(t2.has_bots);
        assert!(!t2.has_humans);
        assert_eq!(t2.players[0].name, "Alric");
        assert!(t2.players[0].is_bot);
        assert!(t2.players[0].dropped);

        let spec = &summary.teams[2];
        assert!(spec.spectators);
        assert_eq!(spec.team_index, -1);
        assert_eq!(spec.team_name, "Spectators");
        assert_eq!(spec.place, 0);
        assert!(!spec.has_bots);
        assert!(!spec.has_humans);
        assert!(spec.players[0].is_host);

        let json = serde_json::to_string_pretty(&summary).unwrap();
        let decoded: MatchSummary = serde_json::from_str(&json).unwrap();
        assert_eq!(decoded, summary);
    }

    #[test]
    fn bot_difficulty_is_omitted_when_no_bots_present() {
        let mut p1 = PlayerData::new(b"Alice", b"Alpha", [0; 8]);
        p1.net_id = 1;
        let game = make_new_game(*b"18gi", &[p1]);
        let mut sim = Simulation::new(0);
        sim.engine.players.players = vec![Player {
            flags: 0,
            field_09: 0,
            team: 0,
            field_0b: 0,
            id: 1,
        }];
        sim.engine.players.teams = vec![Team {
            flags: 0,
            players: 1,
            player: 0,
        }];
        let summary = build_match_summary(
            &sim,
            Some(&game),
            MatchSummaryMeta {
                film: "human-only.m2rec",
                ended_unix: 123,
                game_name: "Test",
                map_tag: None,
                map_name: None,
                bot_difficulty: Some("normal"),
            },
        );
        assert_eq!(summary.bot_difficulty, None);
        assert_eq!(summary.map_name, "18gi");
    }

    #[test]
    fn write_match_summary_writes_sidecar_json() {
        let dir = std::env::temp_dir().join(format!("m2-stats-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let film = dir.join("001-12345.m2rec");
        let sim = Simulation::new(0);
        let summary = build_match_summary(
            &sim,
            None,
            MatchSummaryMeta {
                film: "001-12345.m2rec",
                ended_unix: 12345,
                game_name: "Test",
                map_tag: Some("18gi"),
                map_name: Some("Gimble in the Wabe"),
                bot_difficulty: None,
            },
        );
        let out = write_match_summary(&film, &summary).unwrap();
        assert_eq!(out, dir.join("001-12345.stats.json"));
        let raw = std::fs::read_to_string(&out).unwrap();
        let parsed: MatchSummary = serde_json::from_str(&raw).unwrap();
        assert_eq!(parsed, summary);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn tied_teams_report_place_tie() {
        let mut p1 = PlayerData::new(b"Alice", b"Alpha", [0; 8]);
        p1.net_id = 1;
        let mut p2 = PlayerData::new(b"Carol", b"Beta", [0; 8]);
        p2.net_id = 2;
        let game = make_new_game(*b"18gi", &[p1, p2]);

        let mut sim = Simulation::new(0);
        sim.engine.players.players = vec![
            Player {
                flags: 0,
                field_09: 0,
                team: 0,
                field_0b: 0,
                id: 1,
            },
            Player {
                flags: 0,
                field_09: 0,
                team: 1,
                field_0b: 1,
                id: 2,
            },
        ];
        sim.engine.players.teams = vec![
            Team {
                flags: 0,
                players: 1,
                player: 0,
            },
            Team {
                flags: 0,
                players: 1,
                player: 1,
            },
        ];
        sim.engine.statistics.rebuilds = 1;
        sim.engine.statistics.team_rankings = vec![
            TeamRanking {
                team: 0,
                rank: 0,
                ..TeamRanking::default()
            },
            TeamRanking {
                team: 1,
                rank: 0,
                ..TeamRanking::default()
            },
        ];

        let summary = build_match_summary(
            &sim,
            Some(&game),
            MatchSummaryMeta {
                film: "tie.m2rec",
                ended_unix: 100,
                game_name: "Tie Match",
                map_tag: None,
                map_name: None,
                bot_difficulty: None,
            },
        );
        assert_eq!(summary.teams.len(), 2);
        assert_eq!(summary.teams[0].place, 1);
        assert!(summary.teams[0].place_tie);
        assert_eq!(summary.teams[1].place, 1);
        assert!(summary.teams[1].place_tie);
    }

    #[test]
    fn dropped_slot_zero_human_is_not_attributed_to_host_in_later_slot() {
        let mut human = PlayerData::new(b"boneyard", b"Light", [0; 8]);
        human.net_id = 1;
        human.metaserver = 1;
        human.metaserver_id = 77;

        let mut bot = PlayerData::new(b"Alric", b"Dark", [0; 8]);
        bot.net_id = 2;
        bot.field_22 = BOT_MARK;

        let mut host = PlayerData::new(b"Dedicated Host", b"Dedicated Host", [0; 8]);
        host.net_id = 0;
        host.field_22 = SERVER_MARK;

        let game = make_new_game(*b"18gi", &[human, bot, host]);

        let mut sim = Simulation::new(0);
        sim.engine.players.players = vec![
            Player {
                flags: 4,
                field_09: 0,
                team: 0,
                field_0b: 0,
                id: 0,
            },
            Player {
                flags: 0,
                field_09: 0,
                team: 1,
                field_0b: 1,
                id: 2,
            },
            Player {
                flags: 0,
                field_09: 1,
                team: -1,
                field_0b: -1,
                id: 0,
            },
        ];
        sim.engine.players.names = vec![
            player_name(b"boneyard"),
            player_name(b"Alric"),
            player_name(b"Dedicated Host"),
        ];
        sim.engine.players.teams = vec![
            Team {
                flags: 1,
                players: 1,
                player: 0,
            },
            Team {
                flags: 0,
                players: 1,
                player: 1,
            },
        ];
        sim.engine.statistics.rebuilds = 1;
        sim.engine.statistics.team_rankings = vec![
            TeamRanking {
                team: 1,
                rank: 0,
                ..TeamRanking::default()
            },
            TeamRanking {
                team: 0,
                rank: 1,
                ..TeamRanking::default()
            },
        ];
        sim.engine.statistics.player_rankings = vec![
            PlayerRanking {
                player: 0,
                kills: 5,
                losses: 8,
                damage_dealt: 400,
                damage_taken: 700,
                ..PlayerRanking::default()
            },
            PlayerRanking {
                player: 1,
                kills: 8,
                losses: 5,
                damage_dealt: 700,
                damage_taken: 400,
                ..PlayerRanking::default()
            },
        ];

        let summary = build_match_summary(
            &sim,
            Some(&game),
            MatchSummaryMeta {
                film: "dropped.m2rec",
                ended_unix: 200,
                game_name: "Bot Match",
                map_tag: None,
                map_name: None,
                bot_difficulty: Some("normal"),
            },
        );

        let human_team = summary
            .teams
            .iter()
            .find(|t| t.team_index == 0)
            .expect("human team");
        assert!(human_team.has_humans);
        assert_eq!(human_team.players.len(), 1);
        let p = &human_team.players[0];
        assert_eq!(p.slot, 0);
        assert_eq!(p.name, "boneyard");
        assert_eq!(p.metaserver_id, 77);
        assert!(p.dropped);
        assert!(!p.is_host);
        assert!(!p.is_bot);
        assert_eq!(p.kills, 5);

        let spec_team = summary
            .teams
            .iter()
            .find(|t| t.spectators)
            .expect("spectators team");
        assert!(!spec_team.has_humans);
        assert_eq!(spec_team.players.len(), 1);
        assert_eq!(spec_team.players[0].name, "Dedicated Host");
        assert!(spec_team.players[0].is_host);
        assert!(!spec_team.players[0].dropped);
    }

    #[test]
    fn dropped_slot_zero_human_resolves_when_host_is_first_in_lobby_records() {
        let mut host = PlayerData::new(b"Dedicated Host", b"Dedicated Host", [0; 8]);
        host.net_id = 0;
        host.field_22 = SERVER_MARK;
        host.metaserver = 1;
        host.metaserver_id = 999;

        let mut human = PlayerData::new(b"boneyard", b"Light", [0; 8]);
        human.net_id = 1;
        human.metaserver = 1;
        human.metaserver_id = 1077;

        let mut bot = PlayerData::new(b"Alric", b"Dark", [0; 8]);
        bot.net_id = 2;
        bot.field_22 = BOT_MARK;

        let game = make_new_game(*b"18gi", &[host, human, bot]);

        let mut sim = Simulation::new(0);
        sim.engine.players.players = vec![
            Player {
                flags: 4,
                field_09: 0,
                team: 0,
                field_0b: 0,
                id: 0,
            },
            Player {
                flags: 0,
                field_09: 0,
                team: 1,
                field_0b: 1,
                id: 2,
            },
            Player {
                flags: 0x40,
                field_09: 0,
                team: -1,
                field_0b: -1,
                id: 0,
            },
        ];
        sim.engine.players.names = vec![
            player_name(b"boneyard"),
            player_name(b"Alric"),
            player_name(b"Dedicated Host"),
        ];
        sim.engine.players.teams = vec![
            Team {
                flags: 1,
                players: 1,
                player: 0,
            },
            Team {
                flags: 0,
                players: 1,
                player: 1,
            },
        ];
        sim.engine.statistics.rebuilds = 1;
        sim.engine.statistics.team_rankings = vec![
            TeamRanking {
                team: 1,
                rank: 0,
                ..TeamRanking::default()
            },
            TeamRanking {
                team: 0,
                rank: 1,
                ..TeamRanking::default()
            },
        ];
        sim.engine.statistics.player_rankings = vec![
            PlayerRanking {
                player: 0,
                kills: 8,
                losses: 25,
                damage_dealt: 4262,
                damage_taken: 23569,
                ..PlayerRanking::default()
            },
            PlayerRanking {
                player: 1,
                kills: 25,
                losses: 8,
                damage_dealt: 23569,
                damage_taken: 4262,
                ..PlayerRanking::default()
            },
        ];

        let summary = build_match_summary(
            &sim,
            Some(&game),
            MatchSummaryMeta {
                film: "reordered.m2rec",
                ended_unix: 300,
                game_name: "Bot Match",
                map_tag: None,
                map_name: None,
                bot_difficulty: Some("normal"),
            },
        );

        let human_team = summary
            .teams
            .iter()
            .find(|t| t.team_index == 0)
            .expect("human team");
        assert!(human_team.has_humans);
        assert_eq!(human_team.team_name, "Light");
        let p = &human_team.players[0];
        assert_eq!(p.slot, 0);
        assert_eq!(p.name, "boneyard");
        assert_eq!(p.metaserver_id, 1077);
        assert!(p.dropped);
        assert!(!p.is_host);
        assert!(!p.is_bot);
        assert_eq!(p.kills, 8);

        let spec_team = summary
            .teams
            .iter()
            .find(|t| t.spectators)
            .expect("spectators team");
        assert!(!spec_team.has_humans);
        assert!(!spec_team.has_bots);
        assert_eq!(spec_team.players.len(), 1);
        assert_eq!(spec_team.players[0].slot, 2);
        assert_eq!(spec_team.players[0].name, "Dedicated Host");
        assert!(spec_team.players[0].is_host);
        assert!(!spec_team.players[0].dropped);
    }

    #[test]
    fn sidecar_path_preserves_dotted_stems_and_pass3_matches_pipe_styled_names() {
        assert_eq!(
            sidecar_path(Path::new("/tmp/match.2026.round1")),
            PathBuf::from("/tmp/match.2026.round1.stats.json")
        );
        assert_eq!(
            sidecar_path(Path::new("/tmp/match.2026.round1.m2rec")),
            PathBuf::from("/tmp/match.2026.round1.stats.json")
        );

        let mut host = PlayerData::new(b"Dedicated Host", b"Dedicated Host", [0; 8]);
        host.net_id = 0;
        host.field_22 = SERVER_MARK;
        host.metaserver = 1;
        host.metaserver_id = 900;

        let mut styled_human = PlayerData::new(b"|i|bAlice", b"|bVanguard", [0; 8]);
        styled_human.net_id = 1;
        styled_human.metaserver = 1;
        styled_human.metaserver_id = 4242;

        let mut bot = PlayerData::new(b"Alric", b"Legion", [0; 8]);
        bot.net_id = 2;
        bot.field_22 = BOT_MARK;

        let game = make_new_game(*b"18gi", &[host, styled_human, bot]);

        let mut sim = Simulation::new(0);
        sim.engine.players.players = vec![
            Player {
                flags: 4,
                field_09: 0,
                team: 0,
                field_0b: 0,
                id: 0,
            },
            Player {
                flags: 0,
                field_09: 0,
                team: 1,
                field_0b: 1,
                id: 2,
            },
        ];
        sim.engine.players.names = vec![player_name(b"Alice"), player_name(b"Alric")];
        sim.engine.players.teams = vec![
            Team {
                flags: 1,
                players: 1,
                player: 0,
            },
            Team {
                flags: 0,
                players: 1,
                player: 1,
            },
        ];
        sim.engine.statistics.rebuilds = 1;

        let summary = build_match_summary(
            &sim,
            Some(&game),
            MatchSummaryMeta {
                film: "styled.2026.m2rec",
                ended_unix: 400,
                game_name: "Styled Match",
                map_tag: None,
                map_name: None,
                bot_difficulty: None,
            },
        );
        let team0 = summary
            .teams
            .iter()
            .find(|t| t.team_index == 0)
            .expect("team 0");
        assert_eq!(team0.team_name, "Vanguard");
        assert_eq!(team0.players[0].name, "Alice");
        assert_eq!(team0.players[0].metaserver_id, 4242);
        assert!(!team0.players[0].is_host);
        assert!(team0.players[0].dropped);

        sim.engine.players.names[0] = player_name(b"UnmatchedGuest");
        let summary_unmatched = build_match_summary(
            &sim,
            Some(&game),
            MatchSummaryMeta {
                film: "unmatched.m2rec",
                ended_unix: 401,
                game_name: "Unmatched Match",
                map_tag: None,
                map_name: None,
                bot_difficulty: None,
            },
        );
        let unmatched_team0 = summary_unmatched
            .teams
            .iter()
            .find(|t| t.team_index == 0)
            .expect("team 0");
        assert!(!unmatched_team0.players[0].is_host);
        assert_eq!(unmatched_team0.players[0].metaserver_id, 0);
    }
}
