use std::collections::BTreeMap;

use mandrake_common::FourCC;
use mandrake_m3_sim::M3CarnageReport;
use mandrake_session::Text;
use mandrake_session::m3::{level_header, level_name, m3_string, m3_string_lines};
use mandrake_session::report::{
    EpiloguePage, FilmPages, Graph, GraphLine, RankRow, ReportSection, SectionKind,
};
use mandrake_tag::TagArchive;

pub(crate) fn m3_monster_display_name(
    archive: &TagArchive,
    monster_tag: FourCC,
    unit_tag: FourCC,
    count: u32,
) -> Vec<u8> {
    let mons_tag = if monster_tag.0 != [0; 4] {
        monster_tag
    } else {
        archive
            .find_tag_by_id(FourCC(*b"unit"), unit_tag)
            .and_then(|e| archive.get_tag_data(e).ok())
            .and_then(|raw| mandrake_tag::m3::M3UnitTag::from_bytes(&raw).ok())
            .map(|u| u.monster_tag)
            .unwrap_or(unit_tag)
    };

    if let Some(entry) = archive.find_tag_by_id(FourCC(*b"mons"), mons_tag) {
        if let Ok(raw) = archive.get_tag_data(entry)
            && let Some(b) = raw.get(0x1a8..0x1ac)
        {
            let stli_id = FourCC([b[0], b[1], b[2], b[3]]);
            if stli_id.0 != [0; 4] && stli_id.0 != [0xff; 4] {
                let lines = m3_string_lines(archive, stli_id);
                let idx = usize::from(count != 1);
                if let Some(name) = lines
                    .get(idx)
                    .or_else(|| lines.first())
                    .filter(|s| !s.is_empty())
                {
                    return name.clone();
                }
            }
        }
        return entry.name.as_bytes().to_vec();
    }

    archive
        .find_tag_by_id(FourCC(*b"unit"), unit_tag)
        .map_or_else(
            || unit_tag.as_str().as_bytes().to_vec(),
            |e| e.name.as_bytes().to_vec(),
        )
}

pub(crate) fn epilogue_page_from_carnage(
    archive: &TagArchive,
    mesh_id: FourCC,
    difficulty: i16,
    report: &M3CarnageReport,
) -> EpiloguePage {
    const MAX_TABLE_ROWS: usize = 4;

    let map_name = level_header(archive, mesh_id)
        .map(|h| level_name(archive, mesh_id, &h))
        .unwrap_or_else(|| mesh_id.as_str().as_bytes().to_vec());
    let diff_name = m3_string(archive, FourCC(*b"indl"), difficulty.clamp(0, 4) as usize)
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| b"Mighty".to_vec());
    let mut title = map_name;
    title.extend_from_slice(b" (");
    title.extend_from_slice(&diff_name);
    title.push(b')');

    let labels = m3_string_lines(archive, FourCC(*b"in03"));
    let label = |idx: usize, fallback: &[u8]| -> Text {
        Text(
            labels
                .get(idx)
                .filter(|s| !s.is_empty())
                .cloned()
                .unwrap_or_else(|| fallback.to_vec()),
        )
    };

    let mut sections = Vec::new();
    let total_survivors: u32 = report
        .units
        .iter()
        .filter(|u| {
            u.team_index == 0 && u.alive && u.player_owned && !matches!(u.monster_class, 5 | 6)
        })
        .count() as u32;

    struct FriendlyTally {
        alive: u32,
        dmg: u32,
        kills: u32,
        losses: u32,
        class_6: bool,
        unit_tag: FourCC,
    }

    let mut by_mons: BTreeMap<FourCC, FriendlyTally> = BTreeMap::new();
    for u in report
        .units
        .iter()
        .filter(|u| u.team_index == 0 && u.player_owned && !u.hidden_in_report)
    {
        let key = if u.monster_tag.0 != [0; 4] {
            u.monster_tag
        } else {
            u.unit_tag
        };
        let entry = by_mons.entry(key).or_insert(FriendlyTally {
            alive: 0,
            dmg: 0,
            kills: 0,
            losses: 0,
            class_6: u.monster_class == 6,
            unit_tag: u.unit_tag,
        });
        if u.alive {
            entry.alive += 1;
        } else {
            entry.losses += 1;
        }
        entry.dmg = entry.dmg.saturating_add(u.damage_dealt);
        entry.kills = entry.kills.saturating_add(u.kills);
        entry.class_6 = u.monster_class == 6;
    }

    let total_friendly_damage: u32 = by_mons.values().map(|v| v.dmg).sum();
    let mut sorted_friendly: Vec<(FourCC, FriendlyTally)> = by_mons
        .into_iter()
        .filter(|(_, tally)| !tally.class_6)
        .collect();
    if !sorted_friendly.is_empty() {
        let heading_text = if total_survivors == 1 {
            "1 Survivor".to_owned()
        } else {
            format!("{total_survivors} Survivors")
        };
        sorted_friendly.sort_by(|a, b| b.1.dmg.cmp(&a.1.dmg).then_with(|| a.0.0.cmp(&b.0.0)));
        sorted_friendly.truncate(MAX_TABLE_ROWS);
        let rows = sorted_friendly
            .into_iter()
            .map(|(mons_tag, tally)| {
                let total = tally.alive.saturating_add(tally.losses);
                let unit_name = m3_monster_display_name(archive, mons_tag, tally.unit_tag, total);
                let pct = if total_friendly_damage > 0 {
                    (f64::from(tally.dmg) * 100.0) / f64::from(total_friendly_damage)
                } else {
                    0.0
                };
                vec![
                    Text(unit_name),
                    Text(format!("{pct:.1}%").into_bytes()),
                    Text(tally.kills.to_string().into_bytes()),
                    Text(format!("{}/{total}", tally.losses).into_bytes()),
                ]
            })
            .collect();
        sections.push(ReportSection {
            kind: SectionKind::Survivors,
            heading: Text(heading_text.into_bytes()),
            columns: vec![
                label(2, b"Unit"),
                label(3, b"Damage Inflicted"),
                label(4, b"Kills"),
                label(5, b"Casualties"),
            ],
            rows,
        });
    }

    struct EnemyTally {
        dead: u32,
        total: u32,
        unit_tag: FourCC,
    }

    let mut enemy_by_mons: BTreeMap<FourCC, EnemyTally> = BTreeMap::new();
    for u in report
        .units
        .iter()
        .filter(|u| u.team_index != 0 && u.player_owned && !u.hidden_in_report)
    {
        let key = if u.monster_tag.0 != [0; 4] {
            u.monster_tag
        } else {
            u.unit_tag
        };
        let entry = enemy_by_mons.entry(key).or_insert(EnemyTally {
            dead: 0,
            total: 0,
            unit_tag: u.unit_tag,
        });
        entry.total += 1;
        if !u.alive {
            entry.dead += 1;
        }
    }
    let mut sorted_enemies: Vec<(FourCC, EnemyTally)> = enemy_by_mons
        .into_iter()
        .filter(|(_, tally)| tally.dead > 0)
        .collect();
    let total_enemy_dead: u32 = sorted_enemies.iter().map(|(_, t)| t.dead).sum();
    if total_enemy_dead > 0 {
        sorted_enemies.sort_by(|a, b| b.1.dead.cmp(&a.1.dead).then_with(|| a.0.0.cmp(&b.0.0)));
        sorted_enemies.truncate(MAX_TABLE_ROWS);
        let rows = sorted_enemies
            .into_iter()
            .map(|(mons_tag, tally)| {
                let unit_name =
                    m3_monster_display_name(archive, mons_tag, tally.unit_tag, tally.total);
                vec![Text(unit_name), Text(tally.dead.to_string().into_bytes())]
            })
            .collect();
        sections.push(ReportSection {
            kind: SectionKind::Kills,
            heading: Text(format!("{total_enemy_dead} Kills").into_bytes()),
            columns: vec![label(7, b"Unit"), label(8, b"Dead")],
            rows,
        });
    }

    let team0 = report.teams.iter().find(|t| t.team_index == 0);
    let dmg_dealt = team0.map_or(0, |t| t.damage_dealt);
    let dmg_taken = team0.map_or(0, |t| t.damage_taken);
    let kills = team0.map_or(0, |t| t.kills);
    let casualties = team0.map_or(0, |t| t.casualties);

    let dmg_heading = if dmg_taken == 0 {
        label(21, b"No Damage Taken")
    } else {
        Text(format!("Damage Ratio {:.2}:1", dmg_dealt as f64 / dmg_taken as f64).into_bytes())
    };
    sections.push(ReportSection {
        kind: SectionKind::DamageRatio,
        heading: dmg_heading,
        columns: Vec::new(),
        rows: Vec::new(),
    });

    let (kill_heading, no_casualties) = if casualties == 0 {
        (label(22, b"No Casualties!"), true)
    } else {
        (
            Text(format!("Kill Ratio {:.2}:1", kills as f64 / casualties as f64).into_bytes()),
            false,
        )
    };
    sections.push(ReportSection {
        kind: SectionKind::KillRatio { no_casualties },
        heading: kill_heading,
        columns: Vec::new(),
        rows: Vec::new(),
    });

    EpiloguePage {
        title: Text(title),
        sections,
    }
}

fn default_m3_team_color(team: i16) -> [u16; 3] {
    match team {
        0 => [0xffff, 0xffff, 0xffff],
        1 => [0x4000, 0x4000, 0x4000],
        2 => [0x4000, 0x0000, 0x0000],
        _ => [0x8000, 0x8000, 0x8000],
    }
}

fn resolve_player_color(color: [u16; 3], team: i16) -> [u16; 3] {
    if color == [0, 0, 0] {
        default_m3_team_color(team)
    } else {
        color
    }
}

pub fn film_pages_from_sim(sim: &mandrake_m3_sim::M3Sim) -> FilmPages {
    let header = &sim.data.film.header;
    let report = sim.carnage_report();
    let stats = &sim.statistics;
    let game_type = header.game_type;
    let rank_columns = mandrake_m3_sim::m3_ranking_columns(game_type);

    struct PlayerEntry {
        name: String,
        team: i16,
        primary: [u16; 3],
        secondary: [u16; 3],
    }

    let mut players: Vec<PlayerEntry> = if sim.is_network_game() {
        header
            .players
            .iter()
            .enumerate()
            .filter(|(_, p)| !p.is_observer() && !p.is_computer() && !p.name.is_empty())
            .filter_map(|(slot, p)| {
                let team = sim.mp_state.player_team(slot as i16);
                (team >= 0).then(|| PlayerEntry {
                    name: p.name.clone(),
                    team,
                    primary: resolve_player_color(p.primary_color, team),
                    secondary: resolve_player_color(p.secondary_color, team),
                })
            })
            .collect()
    } else {
        header
            .players
            .iter()
            .filter(|p| p.field_02 == 0 && p.team >= 0 && !p.name.is_empty())
            .map(|p| PlayerEntry {
                name: p.name.clone(),
                team: p.team,
                primary: resolve_player_color(p.primary_color, p.team),
                secondary: resolve_player_color(p.secondary_color, p.team),
            })
            .collect()
    };

    if players.is_empty() {
        let active_teams: Vec<i16> = report.teams.iter().map(|t| t.team_index).collect();
        let fallback_players: Vec<_> = header
            .players
            .iter()
            .filter(|p| p.field_02 == 0 && !p.name.is_empty())
            .collect();
        if !fallback_players.is_empty() {
            for (idx, p) in fallback_players.into_iter().enumerate() {
                let team = active_teams.get(idx).copied().unwrap_or(idx as i16);
                players.push(PlayerEntry {
                    name: p.name.clone(),
                    team,
                    primary: resolve_player_color(p.primary_color, team),
                    secondary: resolve_player_color(p.secondary_color, team),
                });
            }
        } else {
            let team = active_teams.first().copied().unwrap_or(0);
            players.push(PlayerEntry {
                name: "Light".to_owned(),
                team,
                primary: default_m3_team_color(team),
                secondary: default_m3_team_color(team),
            });
        }
    }

    let mut team_order: Vec<i16> = Vec::new();
    for p in &players {
        if !team_order.contains(&p.team) {
            team_order.push(p.team);
        }
    }

    let team_metrics = |team: i16| -> (u32, u32, i32, u32) {
        let survivors = sim.non_ambient_survivors(team);
        let row = report.teams.iter().find(|t| t.team_index == team);
        let kills = row.map_or(0, |t| t.kills);
        let losses = row.map_or(0, |t| t.casualties);
        let net_dmg = stats.team_net_damage(team);
        (survivors, kills, net_dmg, losses)
    };

    let victory = report
        .outcome
        .is_some_and(|o| o.kind == mandrake_m3_sim::M3GameOutcomeKind::Victory);
    let winning_team = if sim.is_network_game() {
        sim.mp_state.winning_team
    } else if victory {
        Some(0)
    } else {
        None
    };
    team_order.sort_by(|&a, &b| {
        let a_win = winning_team == Some(a);
        let b_win = winning_team == Some(b);
        let (sa, ka, da, _) = team_metrics(a);
        let (sb, kb, db, _) = team_metrics(b);
        b_win
            .cmp(&a_win)
            .then_with(|| kb.cmp(&ka))
            .then_with(|| db.cmp(&da))
            .then_with(|| sb.cmp(&sa))
            .then_with(|| a.cmp(&b))
    });

    let mut rank = Vec::new();
    let mut perm_rows = Vec::new();

    for (team_rank, &team) in team_order.iter().enumerate() {
        let members: Vec<&PlayerEntry> = players.iter().filter(|p| p.team == team).collect();
        if members.is_empty() {
            continue;
        }
        let (survivors, kills, net_dmg, losses) = team_metrics(team);
        let dmg_display = mandrake_m3_sim::format_m3_damage(net_dmg);
        let first_cell = match game_type {
            0 => dmg_display.to_string(),
            _ => String::new(),
        };
        let in_team = members.len() > 1;
        if in_team {
            let lead = members[0];
            let cells = (0u8..8)
                .map(|bit| {
                    if rank_columns & (1 << bit) == 0 {
                        return Text::default();
                    }
                    match bit {
                        0 => Text::from_plain_utf8(&first_cell),
                        1 => Text::from_plain_utf8(&lead.name),
                        4 => Text::from_plain_utf8(&survivors.to_string()),
                        5 => Text::from_plain_utf8(&kills.to_string()),
                        6 => Text::from_plain_utf8(&dmg_display.to_string()),
                        7 => Text::from_plain_utf8(&losses.to_string()),
                        _ => Text::default(),
                    }
                })
                .collect();
            rank.push(RankRow {
                color: lead.primary,
                team: true,
                in_team: false,
                cells,
            });
        }
        let place = if team_order.len() == 1
            && report
                .outcome
                .is_some_and(|o| o.kind == mandrake_m3_sim::M3GameOutcomeKind::Defeat)
        {
            1usize
        } else {
            team_rank
        };
        let points = 0x10000i32 / (place as i32 + 1);
        let score = points as f32 * 1.525_878_9e-5;
        let mut places = [0u16; 3];
        if place < 3 {
            places[place] = 1;
        }
        for p in members {
            let cells = (0u8..8)
                .map(|bit| {
                    if rank_columns & (1 << bit) == 0 {
                        return Text::default();
                    }
                    match bit {
                        0 => Text::from_plain_utf8(&first_cell),
                        1 => Text::from_plain_utf8(&p.name),
                        4 => Text::from_plain_utf8(&survivors.to_string()),
                        5 => Text::from_plain_utf8(&kills.to_string()),
                        6 => Text::from_plain_utf8(&dmg_display.to_string()),
                        7 => Text::from_plain_utf8(&losses.to_string()),
                        _ => Text::default(),
                    }
                })
                .collect();
            rank.push(RankRow {
                color: if in_team { p.secondary } else { p.primary },
                team: false,
                in_team,
                cells,
            });

            perm_rows.push(RankRow {
                color: p.primary,
                team: false,
                in_team: false,
                cells: vec![
                    Text::from_plain_utf8(&format!("{score:2.2}")),
                    Text::from_plain_utf8(&p.name),
                    Text::from_plain_utf8(&places[0].to_string()),
                    Text::from_plain_utf8(&places[1].to_string()),
                    Text::from_plain_utf8(&places[2].to_string()),
                    Text::from_plain_utf8(&kills.to_string()),
                    Text::from_plain_utf8(&dmg_display.to_string()),
                    Text::from_plain_utf8(&losses.to_string()),
                ],
            });
        }
    }

    let mut graph_teams: Vec<(i16, [u16; 3])> = Vec::new();
    for p in &header.players {
        if p.team >= 0 && !graph_teams.iter().any(|(t, _)| *t == p.team) {
            graph_teams.push((p.team, resolve_player_color(p.primary_color, p.team)));
        }
    }
    for row in &report.teams {
        if row.team_index >= 0 && !graph_teams.iter().any(|(t, _)| *t == row.team_index) {
            graph_teams.push((row.team_index, default_m3_team_color(row.team_index)));
        }
    }
    if graph_teams.is_empty() {
        graph_teams.push((0, default_m3_team_color(0)));
    }
    graph_teams.sort_by_key(|(t, _)| *t);

    let local_team = header
        .players
        .get(usize::try_from(header.local_player).unwrap_or(0))
        .map(|p| p.team)
        .filter(|&t| t >= 0)
        .or_else(|| team_order.first().copied())
        .unwrap_or(0);

    let sample_count = i32::from(stats.sample.max(1));
    let graphs = (0i16..5)
        .map(|graph| {
            let valid = match graph {
                0 => game_type == 10,
                1 | 2 | 4 => true,
                _ => false,
            };
            valid.then(|| Graph {
                count: sample_count,
                period: i32::from(stats.period),
                tick: i32::from(stats.counter),
                lines: graph_teams
                    .iter()
                    .map(|&(team, color)| GraphLine {
                        color,
                        values: (0..sample_count as usize)
                            .map(|s| stats.graph_value(graph, s, team, local_team))
                            .collect(),
                    })
                    .collect(),
            })
        })
        .collect();

    FilmPages {
        game_type,
        rank_columns,
        rank,
        perm: Some(perm_rows),
        graphs,
    }
}
