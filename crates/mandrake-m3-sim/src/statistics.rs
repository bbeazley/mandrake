use std::collections::HashMap;

use crate::combat::TeamCombatStats;

pub const M3_MAX_STAT_TEAMS: usize = 16;
pub const M3_MAX_STAT_SAMPLES: usize = 20;
pub const M3_INITIAL_SAMPLE_PERIOD: i16 = 300;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct M3SampleMatrix {
    pub damage: [[i32; M3_MAX_STAT_TEAMS]; M3_MAX_STAT_TEAMS],
    pub kills: [[i32; M3_MAX_STAT_TEAMS]; M3_MAX_STAT_TEAMS],
}

impl Default for M3SampleMatrix {
    fn default() -> Self {
        Self {
            damage: [[0; M3_MAX_STAT_TEAMS]; M3_MAX_STAT_TEAMS],
            kills: [[0; M3_MAX_STAT_TEAMS]; M3_MAX_STAT_TEAMS],
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct M3Statistics {
    pub period: i16,
    pub counter: i16,
    pub sample: i16,
    pub samples: [M3SampleMatrix; M3_MAX_STAT_SAMPLES],
    pub totals: M3SampleMatrix,
    prev_totals: M3SampleMatrix,
    finished: bool,
}

impl Default for M3Statistics {
    fn default() -> Self {
        Self::new()
    }
}

impl M3Statistics {
    pub fn new() -> Self {
        Self {
            period: M3_INITIAL_SAMPLE_PERIOD,
            counter: 0,
            sample: 1,
            samples: [M3SampleMatrix::default(); M3_MAX_STAT_SAMPLES],
            totals: M3SampleMatrix::default(),
            prev_totals: M3SampleMatrix::default(),
            finished: false,
        }
    }

    pub fn record_tick(&mut self, team_stats: &HashMap<i16, TeamCombatStats>, game_over: bool) {
        if self.finished {
            return;
        }
        let slot = usize::try_from(self.sample - 1)
            .unwrap_or(0)
            .min(M3_MAX_STAT_SAMPLES - 1);
        for (&team, st) in team_stats {
            let Ok(att) = usize::try_from(team) else {
                continue;
            };
            if att >= M3_MAX_STAT_TEAMS {
                continue;
            }
            for vic in 0..M3_MAX_STAT_TEAMS {
                let d_dmg =
                    st.weighted_damage_to[vic].wrapping_sub(self.prev_totals.damage[att][vic]);
                if d_dmg != 0 {
                    self.prev_totals.damage[att][vic] = st.weighted_damage_to[vic];
                    self.samples[slot].damage[att][vic] =
                        self.samples[slot].damage[att][vic].saturating_add(d_dmg);
                    self.totals.damage[att][vic] =
                        self.totals.damage[att][vic].saturating_add(d_dmg);
                }
                let d_kills = st.kills_to[vic].wrapping_sub(self.prev_totals.kills[att][vic]);
                if d_kills != 0 {
                    self.prev_totals.kills[att][vic] = st.kills_to[vic];
                    self.samples[slot].kills[att][vic] =
                        self.samples[slot].kills[att][vic].saturating_add(d_kills);
                    self.totals.kills[att][vic] =
                        self.totals.kills[att][vic].saturating_add(d_kills);
                }
            }
        }

        if game_over {
            self.finished = true;
            return;
        }

        self.counter = self.counter.saturating_add(1);
        if self.counter > self.period {
            self.sample = self.sample.saturating_add(1);
            if self.sample > M3_MAX_STAT_SAMPLES as i16 {
                let half = M3_MAX_STAT_SAMPLES / 2;
                for i in 0..half {
                    let a = self.samples[i * 2];
                    let b = self.samples[i * 2 + 1];
                    let mut merged = M3SampleMatrix::default();
                    for att in 0..M3_MAX_STAT_TEAMS {
                        for vic in 0..M3_MAX_STAT_TEAMS {
                            merged.damage[att][vic] =
                                a.damage[att][vic].saturating_add(b.damage[att][vic]);
                            merged.kills[att][vic] =
                                a.kills[att][vic].saturating_add(b.kills[att][vic]);
                        }
                    }
                    self.samples[i] = merged;
                }
                for slot in &mut self.samples[half..] {
                    *slot = M3SampleMatrix::default();
                }
                self.sample = (half + 1) as i16;
                self.period = self.period.saturating_mul(2);
            }
            self.counter = 0;
        }
    }

    pub fn team_net_damage(&self, team: i16) -> i32 {
        let Ok(att) = usize::try_from(team) else {
            return 0;
        };
        if att >= M3_MAX_STAT_TEAMS {
            return 0;
        }
        let mut enemy = 0i32;
        for (vic, &dmg) in self.totals.damage[att].iter().enumerate() {
            if vic != att {
                enemy = enemy.saturating_add(dmg);
            }
        }
        enemy.saturating_sub(self.totals.damage[att][att])
    }

    pub fn graph_value(&self, graph: i16, sample_index: usize, team: i16, local_team: i16) -> i16 {
        let Some(sample) = self.samples.get(sample_index) else {
            return 0;
        };
        let Ok(team_idx) = usize::try_from(team) else {
            return 0;
        };
        if team_idx >= M3_MAX_STAT_TEAMS {
            return 0;
        }
        let sum = match graph {
            1 => (0..M3_MAX_STAT_TEAMS)
                .filter(|&v| v != team_idx)
                .fold(0i32, |acc, v| acc.saturating_add(sample.kills[team_idx][v])),
            2 => {
                let raw = (0..M3_MAX_STAT_TEAMS)
                    .filter(|&v| v != team_idx)
                    .fold(0i32, |acc, v| {
                        acc.saturating_add(sample.damage[team_idx][v])
                    });
                format_m3_damage(raw)
            }
            4 => usize::try_from(local_team)
                .ok()
                .filter(|&lt| lt < M3_MAX_STAT_TEAMS && lt != team_idx)
                .map_or(0, |lt| sample.kills[lt][team_idx]),
            _ => 0,
        };
        sum.clamp(i32::from(i16::MIN), i32::from(i16::MAX)) as i16
    }
}

pub const fn format_m3_damage(weighted_damage: i32) -> i32 {
    weighted_damage / 100
}

pub const fn m3_ranking_columns(game_type: i16) -> u8 {
    match game_type {
        0 | 5 | 6 | 9 | 11 | 12 | 13 => 0xf3,
        1 | 2 => 0x7f,
        3 | 4 | 7 | 8 => 0xf7,
        _ => 0x73,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sample_decimation_doubles_period_and_preserves_totals() {
        let mut stats = M3Statistics::new();
        let mut team_stats = HashMap::new();
        let mut total_kills = 0i32;
        let mut total_dmg = 0i32;
        for tick in 0..7000 {
            if tick % 300 == 10 {
                let entry = team_stats
                    .entry(0i16)
                    .or_insert_with(TeamCombatStats::default);
                entry.kills_to[1] += 1;
                entry.weighted_damage_to[1] += 400;
                total_kills += 1;
                total_dmg += 400;
            }
            stats.record_tick(&team_stats, false);
        }
        assert_eq!(stats.period, M3_INITIAL_SAMPLE_PERIOD * 2);
        assert!(stats.sample >= 11 && stats.sample <= M3_MAX_STAT_SAMPLES as i16);
        assert_eq!(stats.totals.kills[0][1], total_kills);
        assert_eq!(stats.totals.damage[0][1], total_dmg);
        let sample_kills: i32 = (0..stats.sample as usize)
            .map(|i| stats.samples[i].kills[0][1])
            .sum();
        assert_eq!(sample_kills, total_kills);
    }
}
