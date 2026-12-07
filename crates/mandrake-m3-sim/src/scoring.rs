use std::collections::{HashMap, HashSet};

use mandrake_common::{FourCC, game_options};
use mandrake_rec::m3::M3PlayerInfo;
use mandrake_tag::map_action::MeshMapActions;

use crate::M3Sim;
use crate::data::M3Data;
use crate::monsters::{MONS_FLAG_INACTIVE, distance_2d};
use crate::physics::OBJ_FLAG_INACTIVE;
use crate::rng::M3Rng;
use crate::setup::M3Monster;
use crate::snapshot::{M3GameOutcome, M3GameOutcomeKind};

pub const M3_HOST_OBSERVER: u32 = game_options::HOST_OBSERVER;
pub const END_GAME_COUNTDOWN_TICKS: u32 = 300;
pub const FLAG_SETTLE_TICKS: i32 = 180;
pub const FLAG_REACH_RADIUS: i32 = 0xa00;
pub const STAMPEDE_REACH_RADIUS: i32 = 0x800;

pub const SITE_MP_TEAM_SHUFFLE: u32 = 200;
pub const SITE_MP_TEAM_ASSIGN: u32 = 201;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(i16)]
pub enum M3GameType {
    BodyCount = 0,
    StealTheBacon = 1,
    LastManOnTheHill = 2,
    ScavengerHunt = 3,
    FlagRally = 4,
    CaptureTheFlag = 5,
    BallsOnParade = 6,
    Territories = 7,
    Captures = 8,
    KingOfTheHill = 9,
    Stampede = 10,
    Assassin = 11,
    Hunting = 12,
    None = 13,
}

impl M3GameType {
    pub const ALL: [Self; 14] = [
        Self::BodyCount,
        Self::StealTheBacon,
        Self::LastManOnTheHill,
        Self::ScavengerHunt,
        Self::FlagRally,
        Self::CaptureTheFlag,
        Self::BallsOnParade,
        Self::Territories,
        Self::Captures,
        Self::KingOfTheHill,
        Self::Stampede,
        Self::Assassin,
        Self::Hunting,
        Self::None,
    ];

    pub const fn from_i16(raw: i16) -> Self {
        match raw {
            0 => Self::BodyCount,
            1 => Self::StealTheBacon,
            2 => Self::LastManOnTheHill,
            3 => Self::ScavengerHunt,
            4 => Self::FlagRally,
            5 => Self::CaptureTheFlag,
            6 => Self::BallsOnParade,
            7 => Self::Territories,
            8 => Self::Captures,
            9 => Self::KingOfTheHill,
            10 => Self::Stampede,
            11 => Self::Assassin,
            12 => Self::Hunting,
            _ => Self::None,
        }
    }

    pub const fn to_i16(self) -> i16 {
        self as i16
    }

    pub const fn name(self) -> &'static str {
        match self {
            Self::BodyCount => "Body Count",
            Self::StealTheBacon => "Steal the Bacon",
            Self::LastManOnTheHill => "Last Man on the Hill",
            Self::ScavengerHunt => "Scavenger Hunt",
            Self::FlagRally => "Flag Rally",
            Self::CaptureTheFlag => "Capture the Flag",
            Self::BallsOnParade => "Balls on Parade",
            Self::Territories => "Territories",
            Self::Captures => "Captures",
            Self::KingOfTheHill => "King of the Hill",
            Self::Stampede => "Stampede!",
            Self::Assassin => "Assassin",
            Self::Hunting => "Hunting",
            Self::None => "None",
        }
    }

    pub const fn flag_count_mode(self) -> u32 {
        match self {
            Self::StealTheBacon | Self::LastManOnTheHill => 0x1a,
            Self::CaptureTheFlag | Self::BallsOnParade => 0x0e,
            Self::KingOfTheHill => 0x0a,
            Self::Stampede => 0x09,
            Self::Territories | Self::Captures => 0x0c,
            _ => 0x08,
        }
    }

    pub const fn supports_sudden_death(self) -> bool {
        matches!(
            self,
            Self::StealTheBacon
                | Self::LastManOnTheHill
                | Self::ScavengerHunt
                | Self::FlagRally
                | Self::CaptureTheFlag
                | Self::BallsOnParade
                | Self::Territories
                | Self::Captures
        )
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct M3PlayerRuntime {
    pub slot: usize,
    pub net_id: i32,
    pub captain: i32,
    pub team: i16,
    pub initial_team: i16,
    pub flags: u16,
    pub is_observer: bool,
    pub is_computer: bool,
    pub dropped: bool,
    pub name: String,
    pub team_name: String,
    pub primary_color: [u16; 3],
    pub secondary_color: [u16; 3],
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct M3UnitTradeRow {
    pub team: i16,
    pub unit_tag: FourCC,
    pub uncontrollable: bool,
    pub adjustable: bool,
    pub placed: i16,
    pub current: i16,
    pub minimum: i16,
    pub maximum: i16,
    pub cost: i16,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct M3UnitTradingState {
    pub team: i16,
    pub allowed: bool,
    pub unit_trading_applied: bool,
    pub budget: i32,
    pub spent: i32,
    pub rows: Vec<M3UnitTradeRow>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct M3TeamRuntime {
    pub team: i16,
    pub occupied: bool,
    pub eliminated: bool,
    pub unit_trading_applied: bool,
    pub captain_player: i16,
    pub initial_players: u8,
    pub active_players: u8,
    pub score: i32,
    pub flags_held: i16,
    pub flag_time: i32,
    pub best_flags: i16,
    pub best_score: i32,
    pub best_tick: u32,
    pub level_tick: u32,
    pub score_tick: u32,
    pub numbers_taken: u32,
    pub taken_count: i32,
    pub trade_budget: i32,
    pub trade_rows: Vec<M3UnitTradeRow>,
}

impl M3TeamRuntime {
    fn new(team: i16) -> Self {
        Self {
            team,
            occupied: false,
            eliminated: false,
            unit_trading_applied: false,
            captain_player: -1,
            initial_players: 0,
            active_players: 0,
            score: 0,
            flags_held: 0,
            flag_time: 0,
            best_flags: 0,
            best_score: 0,
            best_tick: 0,
            level_tick: 0,
            score_tick: 0,
            numbers_taken: 0,
            taken_count: 0,
            trade_budget: 0,
            trade_rows: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct M3FlagRecord {
    pub kind: i16,
    pub flags: u32,
    pub object_index: usize,
    pub projectile: Option<FourCC>,
    pub team: i16,
    pub previous_team: i16,
    pub original_team: i16,
    pub number: i16,
    pub marker_index: usize,
    pub time: i32,
    pub x: i32,
    pub y: i32,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct M3FlagState {
    pub records: Vec<M3FlagRecord>,
    pub unnumbered: i16,
    pub numbered: i16,
    pub numbers_mask: u32,
}

impl M3FlagState {
    #[allow(clippy::too_many_arguments)]
    pub fn register_flag(
        &mut self,
        object_index: usize,
        projectile: Option<FourCC>,
        team: i16,
        number: i16,
        marker_index: usize,
        marker_flags: u32,
        x: i32,
        y: i32,
    ) -> usize {
        if number < 0 {
            self.unnumbered = self.unnumbered.saturating_add(1);
        } else {
            let bit = 1u32.wrapping_shl((number as u32) & 0x1f);
            if (self.numbers_mask & bit) == 0 {
                self.numbers_mask |= bit;
                self.numbered = self.numbered.saturating_add(1);
            }
        }
        let mut flags = 0u32;
        if (marker_flags & 2) != 0 {
            flags |= 1;
        }
        if (marker_flags & 1) != 0 {
            flags |= 2;
        }
        let idx = self.records.len();
        self.records.push(M3FlagRecord {
            kind: i16::from(projectile.is_some()),
            flags,
            object_index,
            projectile,
            team,
            previous_team: team,
            original_team: team,
            number,
            marker_index,
            time: 0,
            x,
            y,
        });
        idx
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct M3AllianceChange {
    pub tick: u32,
    pub team: i16,
    pub other_team: i16,
    pub allied: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct M3DropEvent {
    pub tick: u32,
    pub player: u8,
    pub reassigned_to: Option<i16>,
    pub eliminated_team: Option<i16>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct M3OwnerChangeEvent {
    pub tick: u32,
    pub monster_index: usize,
    pub monster_id: i16,
    pub from_player: i16,
    pub to_player: i16,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct M3TeamScoreSnapshot {
    pub team: i16,
    pub rank: i16,
    pub score: i32,
    pub flags_held: i16,
    pub flag_time: i32,
    pub eliminated: bool,
    pub occupied: bool,
    pub active_players: u8,
    pub kills: u32,
    pub casualties: u32,
    pub damage_dealt: u32,
    pub damage_taken: u32,
    pub survivors: u32,
}

#[derive(Debug, Clone)]
pub struct M3MultiplayerState {
    pub enabled: bool,
    pub game_type: M3GameType,
    pub players: Vec<M3PlayerRuntime>,
    pub teams: Vec<M3TeamRuntime>,
    pub occupied_teams: usize,
    pub planning_ticks_remaining: u32,
    pub time_limit: u32,
    pub time_remaining: Option<u32>,
    pub overtime: bool,
    pub flags: M3FlagState,
    pub seen_flagged_monsters: bool,
    pub seen_prey_monsters: bool,
    pub(crate) prev_prey_alive: HashSet<usize>,
    pub(crate) prev_assassin_alive: HashSet<usize>,
    pub winning_team: Option<i16>,
    pub ended_at: Option<u32>,
    pub team_rankings: Vec<M3TeamScoreSnapshot>,
    pub alliance_events: Vec<M3AllianceChange>,
    pub drop_events: Vec<M3DropEvent>,
    pub owner_changes: Vec<M3OwnerChangeEvent>,
    pub preset_selections: HashMap<(u8, u16), Vec<u16>>,
}

impl Default for M3MultiplayerState {
    fn default() -> Self {
        Self::disabled()
    }
}

fn reserved_teams(actions: &MeshMapActions, game_type: i16) -> u32 {
    let mut mask = 0u32;
    let prta = u32::from_be_bytes(*b"prta");
    for a in actions
        .actions
        .iter()
        .filter(|a| a.identifier != 0 && a.tag == prta)
    {
        for p in &a.parameters {
            if p.kind != 5
                || p.count <= 1
                || p.values.first().copied() != Some(i32::from(game_type))
            {
                continue;
            }
            for &t in p.values.iter().take(p.count as usize).skip(1) {
                if (0..16).contains(&t) {
                    mask |= 1u32 << (t as u32);
                }
            }
        }
    }
    mask
}

fn shuffle_teams(follow: &mut [i32], limit: usize, rng: &mut M3Rng) {
    let n = follow.len();
    if n == 0 || limit == 0 {
        return;
    }
    let followers = loop {
        let mut followers = [0usize; 16];
        let mut alone = Vec::with_capacity(n);
        let mut captains = 0usize;
        let mut teams = 0usize;
        for (i, &f) in follow.iter().enumerate() {
            if f == i as i32 {
                captains += 1;
                teams += 1;
                followers[i] += 1;
            } else if f == -1 {
                teams += 1;
                alone.push(i);
            } else if let Ok(ci) = usize::try_from(f)
                && ci < followers.len()
            {
                followers[ci] += 1;
            }
        }

        while captains > limit {
            let mut smallest: Option<(usize, usize)> = None;
            for (k, &c) in followers.iter().enumerate().take(n) {
                if c > 0 && c < 16 && smallest.is_none_or(|(best_c, _)| c < best_c) {
                    smallest = Some((c, k));
                }
            }
            let Some((_, k)) = smallest else {
                captains = captains.saturating_sub(1);
                continue;
            };
            for (p, f) in follow.iter_mut().enumerate() {
                if *f == k as i32 {
                    *f = -1;
                    alone.push(p);
                }
            }
            captains -= 1;
            followers[k] = 0;
        }

        if teams <= limit {
            break followers;
        }

        if captains < limit {
            if alone.is_empty() {
                break followers;
            }
            let pick = usize::from(rng.draw(SITE_MP_TEAM_SHUFFLE)) % alone.len();
            let p = alone[pick];
            follow[p] = p as i32;
        } else {
            let mut fewest = usize::MAX;
            let mut smallest_caps = Vec::with_capacity(n);
            for (i, &f) in follow.iter().enumerate() {
                if f == i as i32 && followers[i] <= fewest {
                    if followers[i] < fewest {
                        fewest = followers[i];
                        smallest_caps.clear();
                    }
                    smallest_caps.push(i);
                }
            }
            if alone.is_empty() || smallest_caps.is_empty() {
                break followers;
            }
            let p_pick = usize::from(rng.draw(SITE_MP_TEAM_SHUFFLE)) % alone.len();
            let p = alone[p_pick];
            let c_pick = usize::from(rng.draw(SITE_MP_TEAM_SHUFFLE)) % smallest_caps.len();
            follow[p] = smallest_caps[c_pick] as i32;
        }
    };

    for (i, f) in follow.iter_mut().enumerate() {
        if *f == i as i32 && followers[i] < 2 {
            *f = -1;
        }
    }
}

impl M3MultiplayerState {
    pub fn disabled() -> Self {
        Self {
            enabled: false,
            game_type: M3GameType::None,
            players: Vec::new(),
            teams: Vec::new(),
            occupied_teams: 0,
            planning_ticks_remaining: 0,
            time_limit: 0,
            time_remaining: None,
            overtime: false,
            flags: M3FlagState::default(),
            seen_flagged_monsters: false,
            seen_prey_monsters: false,
            prev_prey_alive: HashSet::new(),
            prev_assassin_alive: HashSet::new(),
            winning_team: None,
            ended_at: None,
            team_rankings: Vec::new(),
            alliance_events: Vec::new(),
            drop_events: Vec::new(),
            owner_changes: Vec::new(),
            preset_selections: HashMap::new(),
        }
    }

    pub fn new_for_map(data: &M3Data, rng: &mut M3Rng) -> Self {
        let header = &data.film.header;
        if header.mode != 1 {
            return Self::disabled();
        }
        let game_type = M3GameType::from_i16(header.game_type);
        let options = header.game_options_flags;
        let cooperative = (options & game_options::COOPERATIVE) != 0;
        let allow_teams = (options & game_options::TEAMS) != 0;
        let host_observer = (options & M3_HOST_OBSERVER) != 0;

        let palette_team_count = data
            .mesh
            .mesh
            .palettes
            .iter()
            .filter(|p| p.marker_type == 3 && (p.flags & 0x10) == 0)
            .filter_map(|p| usize::try_from(p.team_index()).ok())
            .map(|t| t + 1)
            .max()
            .unwrap_or(0)
            .min(16);

        let raw_starts = data.mesh.header.starting_locations.clamp(0, 16) as usize;
        let starting_slots = if raw_starts > 0 {
            raw_starts
        } else {
            palette_team_count.clamp(2, 16)
        };
        let team_count = starting_slots.max(palette_team_count).clamp(1, 16);
        let reserved_mask = reserved_teams(&data.map_actions, header.game_type);

        let mut teams: Vec<M3TeamRuntime> = (0..team_count)
            .map(|t| M3TeamRuntime::new(t as i16))
            .collect();

        let first_observer_net_id = header
            .players
            .iter()
            .find(|p| p.is_observer() || (host_observer && !p.is_computer() && p.net_id == 0))
            .map(|p| p.net_id);

        let mut players: Vec<M3PlayerRuntime> = header
            .players
            .iter()
            .take(16)
            .enumerate()
            .map(|(slot, p)| {
                let is_computer = p.is_computer();
                let is_observer = !is_computer
                    && (p.is_observer()
                        || (host_observer && p.net_id == 0)
                        || first_observer_net_id
                            .is_some_and(|obs_id| p.captain != -1 && p.captain == obs_id));
                let mut flags = p.flags;
                if is_observer {
                    flags |= M3PlayerInfo::OBSERVER_FLAG;
                }
                M3PlayerRuntime {
                    slot,
                    net_id: p.net_id,
                    captain: if is_observer { -1 } else { p.captain },
                    team: if is_observer { -1 } else { p.team },
                    initial_team: if is_observer { -1 } else { p.team },
                    flags,
                    is_observer,
                    is_computer,
                    dropped: false,
                    name: p.name.clone(),
                    team_name: p.team_name.clone(),
                    primary_color: p.primary_color,
                    secondary_color: p.secondary_color,
                }
            })
            .collect();

        let active_humans: Vec<usize> = players
            .iter()
            .enumerate()
            .filter_map(|(idx, p)| (!p.is_observer && !p.is_computer).then_some(idx))
            .collect();

        if cooperative {
            for &pi in &active_humans {
                players[pi].team = 0;
                players[pi].initial_team = 0;
                if let Some(t) = teams.get_mut(0) {
                    if !t.occupied {
                        t.occupied = true;
                        t.captain_player = pi as i16;
                    }
                    t.initial_players = t.initial_players.saturating_add(1);
                    t.active_players = t.active_players.saturating_add(1);
                }
            }
            for (pi, p) in players.iter().enumerate() {
                if p.is_computer
                    && let Ok(ti) = usize::try_from(p.team)
                    && let Some(t) = teams.get_mut(ti)
                {
                    if !t.occupied {
                        t.occupied = true;
                        t.captain_player = pi as i16;
                    }
                    t.initial_players = t.initial_players.saturating_add(1);
                    t.active_players = t.active_players.saturating_add(1);
                }
            }
        } else {
            let mut follow = vec![-1i32; active_humans.len()];
            if allow_teams {
                for (ai, &pi) in active_humans.iter().enumerate() {
                    let cap_net = players[pi].captain;
                    if cap_net != -1
                        && let Some(cap_ai) = active_humans
                            .iter()
                            .position(|&other_pi| players[other_pi].net_id == cap_net)
                    {
                        follow[ai] = cap_ai as i32;
                    }
                }
            }

            let open_slots = (0..starting_slots)
                .filter(|&t| (reserved_mask & (1u32 << (t as u32))) == 0)
                .count();
            let effective_slots = if open_slots > 0 {
                open_slots
            } else {
                starting_slots
            };
            let max_teams = if header.team_size > 0 {
                effective_slots.min(header.team_size as usize)
            } else {
                effective_slots
            };

            if max_teams > 0 {
                shuffle_teams(&mut follow, max_teams, rng);
            }

            for (ai, &f) in follow.iter().enumerate() {
                let pi = active_humans[ai];
                if f != -1 && f != ai as i32 {
                    players[pi].team = -1;
                    continue;
                }
                let requested = players[pi].team;
                let mut start = if requested >= 0
                    && (requested as usize) < starting_slots
                    && (reserved_mask & (1u32 << (requested as u32))) == 0
                {
                    requested as usize
                } else if starting_slots > 0 {
                    usize::from(rng.draw(SITE_MP_TEAM_ASSIGN)) % starting_slots
                } else {
                    0
                };
                players[pi].team = -1;
                if starting_slots > 0 {
                    let origin = start;
                    loop {
                        let is_reserved = (reserved_mask & (1u32 << (start as u32))) != 0;
                        if !is_reserved && !teams[start].occupied {
                            teams[start].occupied = true;
                            teams[start].captain_player = pi as i16;
                            teams[start].initial_players = 1;
                            teams[start].active_players = 1;
                            players[pi].team = start as i16;
                            break;
                        }
                        start = (start + 1) % starting_slots;
                        if start == origin {
                            break;
                        }
                    }
                }
            }

            for (ai, &f) in follow.iter().enumerate() {
                let pi = active_humans[ai];
                if players[pi].team == -1
                    && f >= 0
                    && let Some(&cap_pi) = active_humans.get(f as usize)
                {
                    let t = players[cap_pi].team;
                    players[pi].team = t;
                    if let Ok(ti) = usize::try_from(t)
                        && let Some(team_rec) = teams.get_mut(ti)
                    {
                        team_rec.initial_players = team_rec.initial_players.saturating_add(1);
                        team_rec.active_players = team_rec.active_players.saturating_add(1);
                    }
                }
                players[pi].initial_team = players[pi].team;
            }
        }

        let occupied_teams = teams.iter().filter(|t| t.occupied).count();
        let time_limit = header.time_limit;
        let time_remaining = (time_limit > 0).then_some(time_limit);

        Self {
            enabled: true,
            game_type,
            players,
            teams,
            occupied_teams,
            planning_ticks_remaining: header.planning_time,
            time_limit,
            time_remaining,
            overtime: false,
            flags: M3FlagState::default(),
            seen_flagged_monsters: false,
            seen_prey_monsters: false,
            prev_prey_alive: HashSet::new(),
            prev_assassin_alive: HashSet::new(),
            winning_team: None,
            ended_at: None,
            team_rankings: Vec::new(),
            alliance_events: Vec::new(),
            drop_events: Vec::new(),
            owner_changes: Vec::new(),
            preset_selections: HashMap::new(),
        }
    }

    pub fn team_is_occupied(&self, team: i16) -> bool {
        usize::try_from(team)
            .ok()
            .and_then(|t| self.teams.get(t))
            .is_some_and(|t| t.occupied)
    }

    pub fn team_captain(&self, team: i16) -> i16 {
        usize::try_from(team)
            .ok()
            .and_then(|t| self.teams.get(t))
            .map_or(-1, |t| t.captain_player)
    }

    pub fn is_team_captain(&self, player_slot: i16, team: i16) -> bool {
        player_slot >= 0 && self.team_captain(team) == player_slot
    }

    pub fn player_team(&self, player_slot: i16) -> i16 {
        usize::try_from(player_slot)
            .ok()
            .and_then(|i| self.players.get(i))
            .filter(|p| !p.dropped && !p.is_observer)
            .map_or(-1, |p| p.team)
    }

    pub fn init_objective_tracking(&mut self, monsters: &[M3Monster]) {
        if !self.enabled {
            return;
        }
        self.prev_prey_alive.clear();
        self.prev_assassin_alive.clear();
        for (mi, m) in monsters.iter().enumerate() {
            if !m.alive || m.identifier == 0 || (m.flags & MONS_FLAG_INACTIVE) != 0 {
                continue;
            }
            if (m.flags2 & 0x800) != 0 {
                self.seen_flagged_monsters = true;
                self.prev_assassin_alive.insert(mi);
            }
            if (m.flags2 & 0x2000) != 0 {
                self.seen_prey_monsters = true;
                self.prev_prey_alive.insert(mi);
            }
        }
    }

    pub fn init_unit_trading(&mut self, data: &M3Data) {
        if !self.enabled {
            return;
        }
        for team_rec in &mut self.teams {
            if !team_rec.occupied {
                continue;
            }
            let rows = build_unit_trade_rows(data, team_rec.team);
            let budget: i32 = rows
                .iter()
                .map(|r| i32::from(r.placed).saturating_mul(i32::from(r.cost)))
                .sum();
            team_rec.trade_budget = budget;
            team_rec.trade_rows = rows;
        }
    }

    pub fn unit_trading_state(&self, team: i16, options: u32) -> Option<M3UnitTradingState> {
        if !self.enabled {
            return None;
        }
        let ti = usize::try_from(team).ok()?;
        let team_rec = self.teams.get(ti)?;
        if !team_rec.occupied {
            return None;
        }
        let spent: i32 = team_rec
            .trade_rows
            .iter()
            .map(|r| i32::from(r.current).saturating_mul(i32::from(r.cost)))
            .sum();
        Some(M3UnitTradingState {
            team,
            allowed: (options & game_options::UNIT_TRADING) != 0
                && self.planning_ticks_remaining > 0
                && !team_rec.eliminated
                && !team_rec.unit_trading_applied,
            unit_trading_applied: team_rec.unit_trading_applied,
            budget: team_rec.trade_budget,
            spent,
            rows: team_rec.trade_rows.clone(),
        })
    }
}

pub(crate) fn build_unit_trade_rows(data: &M3Data, team: i16) -> Vec<M3UnitTradeRow> {
    let difficulty = data.film.header.difficulty;
    let mut rows: Vec<M3UnitTradeRow> = Vec::new();
    let mut has_tradable: Vec<bool> = Vec::new();
    let unit_palettes: Vec<(usize, &mandrake_tag::mesh::MarkerPaletteEntry)> = data
        .mesh
        .mesh
        .palettes
        .iter()
        .filter(|p| p.marker_type == 3)
        .enumerate()
        .collect();

    for (pal_idx, pal) in unit_palettes {
        if (pal.flags & 0x38) != 0 || pal.team_index() != team {
            continue;
        }
        let is_ambient = data
            .unit_defs
            .get(&pal.tag_id)
            .and_then(|u| data.monster_defs.get(&u.monster_tag))
            .is_some_and(|d| d.is_ambient() || d.monster_class() == 6);
        if is_ambient {
            continue;
        }
        let uncontrollable = (pal.flags & 0x1) != 0;
        let pal_tradable = (pal.flags & 0x2) != 0;
        let at = match rows
            .iter()
            .position(|r| r.unit_tag == pal.tag_id && r.uncontrollable == uncontrollable)
        {
            Some(i) => i,
            None if rows.len() < 16 => {
                let cost = data
                    .unit_defs
                    .get(&pal.tag_id)
                    .and_then(|u| data.monster_defs.get(&u.monster_tag))
                    .map_or(1, |d| d.i16_at(0x1f6).max(0));
                rows.push(M3UnitTradeRow {
                    team,
                    unit_tag: pal.tag_id,
                    uncontrollable,
                    adjustable: false,
                    placed: 0,
                    current: 0,
                    minimum: 0,
                    maximum: 0,
                    cost,
                });
                has_tradable.push(false);
                rows.len() - 1
            }
            None => continue,
        };
        if pal_tradable {
            has_tradable[at] = true;
        }
        for m in &data.mesh.mesh.markers {
            if m.marker_type != 3 || m.palette_index as usize != pal_idx {
                continue;
            }
            if difficulty < m.difficulty_flags {
                continue;
            }
            let r = &mut rows[at];
            if (m.flags & 1) == 0 {
                r.maximum = r.maximum.saturating_add(1);
                r.placed = r.placed.saturating_add(1);
                r.current = r.current.saturating_add(1);
                if !pal_tradable {
                    r.minimum = r.minimum.saturating_add(1);
                }
            } else if pal_tradable {
                r.maximum = r.maximum.saturating_add(1);
            }
        }
    }

    for (row, tradable) in rows.iter_mut().zip(has_tradable) {
        row.adjustable = !row.uncontrollable && tradable && row.minimum < row.maximum;
    }

    rows.sort_by(|a, b| {
        b.adjustable
            .cmp(&a.adjustable)
            .then_with(|| b.cost.cmp(&a.cost))
            .then_with(|| b.maximum.cmp(&a.maximum))
            .then_with(|| a.unit_tag.0.cmp(&b.unit_tag.0))
    });
    rows
}

impl M3Sim {
    pub fn is_network_game(&self) -> bool {
        self.mp_state.enabled
    }

    pub fn game_over(&self) -> bool {
        if let Some(at) = self.mp_state.ended_at {
            return self.tick >= at.saturating_add(END_GAME_COUNTDOWN_TICKS);
        }
        false
    }

    pub fn local_player_team(&self) -> i16 {
        if !self.mp_state.enabled {
            return 0;
        }
        self.mp_state
            .player_team(self.data.film.header.local_player)
    }

    pub fn local_game_outcome(&self) -> Option<M3GameOutcome> {
        if !self.mp_state.enabled {
            return self.map_actions.game_outcome;
        }
        if let Some(winning_team) = self.mp_state.winning_team {
            let local_team = self.local_player_team();
            let kind = if local_team >= 0 && local_team == winning_team {
                M3GameOutcomeKind::Victory
            } else {
                M3GameOutcomeKind::Defeat
            };
            return Some(M3GameOutcome {
                kind,
                end_tick: self.mp_state.ended_at.unwrap_or(self.tick),
                failed_objective: false,
            });
        }
        self.map_actions.game_outcome
    }

    pub fn eliminate_team(&mut self, team: i16) {
        let Ok(ti) = usize::try_from(team) else {
            return;
        };
        let Some(rec) = self.mp_state.teams.get_mut(ti) else {
            return;
        };
        if rec.eliminated || !rec.occupied {
            return;
        }
        rec.eliminated = true;
        for m in &mut self.monsters {
            if m.team == team && m.alive {
                m.controllable = false;
                m.owner_player = -1;
            }
        }
    }

    pub(crate) fn update_mp_scoring(&mut self) {
        if !self.mp_state.enabled {
            return;
        }
        if self.mp_state.ended_at.is_some() {
            return;
        }

        if self.map_actions.game_outcome.is_some() && self.mp_state.ended_at.is_none() {
            self.mp_state.ended_at = Some(self.tick);
            if self.mp_state.winning_team.is_none() {
                let wt = match self.map_actions.game_outcome.map(|o| o.kind) {
                    Some(M3GameOutcomeKind::Victory) => 0,
                    _ => 1,
                };
                self.mp_state.winning_team = Some(wt);
            }
            self.rebuild_mp_rankings();
            return;
        }

        let in_planning = self.mp_state.planning_ticks_remaining > 0;
        if in_planning {
            self.mp_state.planning_ticks_remaining -= 1;
            let any_human_active = self.any_active_human_player();
            self.rebuild_mp_rankings();
            if !any_human_active && !self.mp_state.players.is_empty() {
                self.finalize_winning_team(None);
            }
            return;
        }

        let game_type = self.mp_state.game_type;
        let options = self.data.film.header.game_options_flags;
        let cooperative = (options & game_options::COOPERATIVE) != 0;
        let deathmatch = (options & game_options::DEATHMATCH) != 0;
        let tick = self.tick;

        self.update_objective_kill_scoring(game_type, tick);

        let settled = self.update_flag_scoring(game_type, tick);

        let team_count = self.mp_state.teams.len();
        let mut live_units_per_team = vec![0u32; team_count];
        let mut live_flagged_per_team = vec![0i32; team_count];
        let mut live_flagged_total = 0i32;
        let mut live_prey_total = 0i32;

        for m in &self.monsters {
            if !m.alive || m.identifier == 0 || (m.flags & MONS_FLAG_INACTIVE) != 0 {
                continue;
            }
            let is_ambient = self
                .data
                .monster_defs
                .get(&m.monster_tag)
                .is_some_and(|d| d.is_ambient() || d.monster_class() == 6);
            if (m.flags2 & 0x800) != 0 {
                self.mp_state.seen_flagged_monsters = true;
                live_flagged_total += 1;
                if let Ok(ti) = usize::try_from(m.team)
                    && ti < team_count
                {
                    live_flagged_per_team[ti] += 1;
                }
            }
            if (m.flags2 & 0x2000) != 0 {
                self.mp_state.seen_prey_monsters = true;
                live_prey_total += 1;
            }
            if !is_ambient
                && let Ok(ti) = usize::try_from(m.team)
                && ti < team_count
            {
                live_units_per_team[ti] += 1;
            }
        }

        for ti in 0..team_count {
            let team_i16 = ti as i16;
            let rec = &mut self.mp_state.teams[ti];
            if !rec.occupied {
                continue;
            }
            match game_type {
                M3GameType::BodyCount => {
                    let net = self.statistics.team_net_damage(team_i16);
                    rec.score = net;
                    if net > rec.best_score {
                        rec.best_score = net;
                        rec.best_tick = tick;
                    }
                }
                M3GameType::StealTheBacon
                | M3GameType::LastManOnTheHill
                | M3GameType::CaptureTheFlag
                | M3GameType::BallsOnParade
                | M3GameType::Territories
                | M3GameType::Captures
                | M3GameType::None => {
                    rec.score = i32::from(rec.flags_held);
                }
                M3GameType::ScavengerHunt | M3GameType::FlagRally => {
                    rec.score = rec.taken_count;
                }
                M3GameType::KingOfTheHill => {
                    if rec.flags_held > 0 {
                        rec.flag_time = rec.flag_time.saturating_add(1);
                    }
                    rec.score = rec.flag_time;
                }
                M3GameType::Stampede | M3GameType::Assassin | M3GameType::Hunting => {}
            }
        }

        if !cooperative {
            for ti in 0..team_count {
                let rec = &self.mp_state.teams[ti];
                if !rec.occupied || rec.eliminated {
                    continue;
                }
                let no_players = rec.active_players == 0;
                let no_units = !deathmatch && live_units_per_team[ti] == 0;
                let lost_ctf_flag = matches!(
                    game_type,
                    M3GameType::CaptureTheFlag | M3GameType::BallsOnParade
                ) && !self.mp_state.flags.records.is_empty()
                    && rec.flags_held == 0;
                let lost_assassin_target = game_type == M3GameType::Assassin
                    && self.mp_state.seen_flagged_monsters
                    && live_flagged_per_team[ti] == 0;

                if no_players || no_units || lost_ctf_flag || lost_assassin_target {
                    self.eliminate_team(ti as i16);
                }
            }
        }

        let mut alive_teams = 0usize;
        let mut last_alive_team: Option<i16> = None;
        for rec in &self.mp_state.teams {
            if rec.occupied && !rec.eliminated {
                alive_teams += 1;
                last_alive_team = Some(rec.team);
            }
        }

        if !cooperative && self.mp_state.occupied_teams >= 2 && alive_teams == 2 {
            let _ = self.data.break_all_alliances();
        }

        let mut should_end = false;
        let mut forced_winner: Option<i16> = None;

        if !cooperative {
            let last_standing = (self.mp_state.occupied_teams >= 2 && alive_teams <= 1)
                || (self.mp_state.occupied_teams == 1 && alive_teams == 0);
            if last_standing {
                if let Some(winner) = last_alive_team {
                    self.apply_last_team_standing_bonus(
                        winner,
                        &live_flagged_per_team,
                        live_prey_total,
                    );
                    if !matches!(
                        game_type,
                        M3GameType::BodyCount
                            | M3GameType::KingOfTheHill
                            | M3GameType::Stampede
                            | M3GameType::Hunting
                    ) {
                        forced_winner = Some(winner);
                    }
                }
                should_end = true;
            }
        }

        if !self.mp_state.players.is_empty() && !self.any_active_human_player() {
            should_end = true;
        }

        if !should_end {
            match game_type {
                M3GameType::ScavengerHunt | M3GameType::FlagRally => {
                    let target = i32::from(self.mp_state.flags.numbered);
                    if target > 0
                        && let Some(rec) = self
                            .mp_state
                            .teams
                            .iter()
                            .find(|t| t.occupied && t.taken_count >= target)
                    {
                        forced_winner = Some(rec.team);
                        should_end = true;
                    }
                }
                M3GameType::Territories | M3GameType::Captures => {
                    let target = self.mp_state.flags.unnumbered;
                    if target > 0
                        && let Some(rec) = self
                            .mp_state
                            .teams
                            .iter()
                            .find(|t| t.occupied && t.flags_held >= target)
                    {
                        forced_winner = Some(rec.team);
                        should_end = true;
                    }
                }
                M3GameType::Stampede
                    if self.mp_state.seen_flagged_monsters && live_flagged_total == 0 =>
                {
                    should_end = true;
                }
                M3GameType::Hunting if self.mp_state.seen_prey_monsters && live_prey_total == 0 => {
                    should_end = true;
                }
                _ => {}
            }
        }

        if !should_end && let Some(rem) = self.mp_state.time_remaining.as_mut() {
            if *rem > 0 {
                *rem -= 1;
            }
            if *rem == 0 {
                if game_type.supports_sudden_death() && !settled {
                    self.mp_state.overtime = true;
                } else {
                    self.mp_state.overtime = false;
                    should_end = true;
                }
            }
        }

        self.rebuild_mp_rankings();

        if should_end {
            self.finalize_winning_team(forced_winner);
        }
    }

    fn any_active_human_player(&self) -> bool {
        self.mp_state
            .players
            .iter()
            .any(|p| !p.is_computer && !p.is_observer && !p.dropped && p.team >= 0)
    }

    fn update_objective_kill_scoring(&mut self, game_type: M3GameType, tick: u32) {
        match game_type {
            M3GameType::Hunting => {
                let mut still_alive = HashSet::new();
                for (mi, m) in self.monsters.iter().enumerate() {
                    if (m.flags2 & 0x2000) == 0 {
                        continue;
                    }
                    let alive = m.alive && m.identifier != 0 && (m.flags & MONS_FLAG_INACTIVE) == 0;
                    if alive {
                        self.mp_state.seen_prey_monsters = true;
                        still_alive.insert(mi);
                    } else if self.mp_state.prev_prey_alive.contains(&mi)
                        && let Some((_, killer_team)) = m.last_attacker
                        && let Ok(ti) = usize::try_from(killer_team)
                        && let Some(rec) = self.mp_state.teams.get_mut(ti)
                    {
                        rec.score = rec.score.saturating_add(1);
                        rec.best_score = rec.score;
                        rec.best_tick = tick;
                        rec.score_tick = tick;
                    }
                }
                self.mp_state.prev_prey_alive = still_alive;
            }
            M3GameType::Assassin => {
                let mut still_alive = HashSet::new();
                for (mi, m) in self.monsters.iter().enumerate() {
                    if (m.flags2 & 0x800) == 0 {
                        continue;
                    }
                    let alive = m.alive && m.identifier != 0 && (m.flags & MONS_FLAG_INACTIVE) == 0;
                    if alive {
                        self.mp_state.seen_flagged_monsters = true;
                        still_alive.insert(mi);
                    } else if self.mp_state.prev_assassin_alive.contains(&mi)
                        && let Some((_, killer_team)) = m.last_attacker
                        && killer_team != m.team
                        && let Ok(ti) = usize::try_from(killer_team)
                        && let Some(rec) = self.mp_state.teams.get_mut(ti)
                    {
                        rec.score = rec.score.saturating_add(1);
                        rec.best_score = rec.score;
                        rec.best_tick = tick;
                        rec.score_tick = tick;
                    }
                }
                self.mp_state.prev_assassin_alive = still_alive;
            }
            _ => {}
        }
    }

    fn update_flag_scoring(&mut self, game_type: M3GameType, tick: u32) -> bool {
        let mode = game_type.flag_count_mode();
        let radius = if game_type == M3GameType::Stampede {
            STAMPEDE_REACH_RADIUS
        } else {
            FLAG_REACH_RADIUS
        };
        let team_count = self.mp_state.teams.len();
        let mut held = vec![0i16; team_count];
        let mut settled = true;
        let mut scored_runners: Vec<(usize, i16)> = Vec::new();

        for flag in &mut self.mp_state.flags.records {
            if let Some(obj) = self.objects.get(flag.object_index)
                && (obj.flags & OBJ_FLAG_INACTIVE) == 0
            {
                flag.x = obj.x;
                flag.y = obj.y;
            }

            let mut present_mask = 0u32;
            let mut present_count = 0u32;
            let mut sole_team = -1i16;

            for (mi, m) in self.monsters.iter().enumerate() {
                if !m.alive || m.identifier == 0 || (m.flags & MONS_FLAG_INACTIVE) != 0 {
                    continue;
                }
                let is_ambient = self
                    .data
                    .monster_defs
                    .get(&m.monster_tag)
                    .is_some_and(|d| d.is_ambient() || d.monster_class() == 6);
                if is_ambient {
                    continue;
                }
                let obj = &self.objects[m.object_index];
                if (obj.flags & OBJ_FLAG_INACTIVE) != 0 {
                    continue;
                }
                let dist = distance_2d(obj.x, obj.y, flag.x, flag.y);
                if dist >= radius {
                    continue;
                }
                if (mode & 1) != 0
                    && (flag.team == -1 || flag.team == m.team)
                    && (m.flags2 & 0x800) != 0
                    && m.team >= 0
                {
                    scored_runners.push((mi, m.team));
                    continue;
                }
                if let Ok(ti) = usize::try_from(m.team)
                    && ti < 32
                {
                    let bit = 1u32 << (ti as u32);
                    if (present_mask & bit) == 0 {
                        present_mask |= bit;
                        present_count += 1;
                        sole_team = m.team;
                    }
                }
            }

            if flag.number >= 0 {
                if present_count == 1 && sole_team >= 0 {
                    let bit = 1u32 << ((flag.number as u32) & 0x1f);
                    if let Ok(ti) = usize::try_from(sole_team)
                        && let Some(rec) = self.mp_state.teams.get_mut(ti)
                        && (rec.numbers_taken & bit) == 0
                    {
                        rec.numbers_taken |= bit;
                        rec.taken_count = rec.numbers_taken.count_ones() as i32;
                        rec.best_tick = tick;
                        rec.score_tick = tick;
                    }
                    if flag.team != sole_team {
                        flag.team = sole_team;
                        flag.previous_team = sole_team;
                        flag.time = 0;
                    } else {
                        flag.time = flag.time.saturating_add(1);
                    }
                } else if present_count > 1 {
                    settled = false;
                } else {
                    flag.time = flag.time.saturating_add(1);
                }
            } else {
                match present_count {
                    1 => {
                        if flag.team != sole_team {
                            flag.team = sole_team;
                            flag.previous_team = sole_team;
                            flag.time = 0;
                        } else {
                            flag.time = flag.time.saturating_add(1);
                        }
                    }
                    0 => {
                        if (mode & 4) != 0 {
                            flag.team = flag.previous_team;
                        } else if (mode & 2) != 0 {
                            flag.team = -1;
                        }
                        flag.time = flag.time.saturating_add(1);
                    }
                    _ => {
                        settled = false;
                        if (mode & 4) == 0 {
                            flag.team = -1;
                        }
                        flag.time = 0;
                    }
                }

                if (mode & 0x10) != 0 && flag.team < 0 {
                    settled = false;
                }
                if (mode & 0x08) != 0 && flag.team >= 0 && flag.time < FLAG_SETTLE_TICKS {
                    settled = false;
                }
            }

            if let Ok(ti) = usize::try_from(flag.team)
                && ti < team_count
            {
                held[ti] = held[ti].saturating_add(1);
            }
        }

        for (mi, team) in scored_runners {
            if let Some(m) = self.monsters.get_mut(mi)
                && m.alive
            {
                m.alive = false;
                m.flags |= MONS_FLAG_INACTIVE;
                if let Some(obj) = self.objects.get_mut(m.object_index) {
                    obj.flags |= OBJ_FLAG_INACTIVE;
                }
                if let Ok(ti) = usize::try_from(team)
                    && let Some(rec) = self.mp_state.teams.get_mut(ti)
                {
                    rec.score = rec.score.saturating_add(1);
                    rec.best_score = rec.score;
                    rec.score_tick = tick;
                    rec.best_tick = tick;
                }
            }
        }

        for (ti, &h) in held.iter().enumerate() {
            let rec = &mut self.mp_state.teams[ti];
            rec.flags_held = h;
            if h > rec.best_flags {
                rec.best_flags = h;
                rec.best_tick = tick;
            }
            if h >= rec.best_flags {
                rec.level_tick = tick;
            }
        }

        settled
    }

    fn apply_last_team_standing_bonus(
        &mut self,
        winner: i16,
        live_flagged_per_team: &[i32],
        live_prey_total: i32,
    ) {
        let Ok(ti) = usize::try_from(winner) else {
            return;
        };
        let Some(rec) = self.mp_state.teams.get_mut(ti) else {
            return;
        };
        match self.mp_state.game_type {
            M3GameType::KingOfTheHill => {
                if let Some(rem) = self.mp_state.time_remaining {
                    rec.flag_time = rec.flag_time.saturating_add(rem as i32);
                    rec.score = rec.flag_time;
                }
            }
            M3GameType::Stampede => {
                let n = live_flagged_per_team.get(ti).copied().unwrap_or(0);
                rec.score = rec.score.saturating_add(n);
                rec.score_tick = self.tick;
            }
            M3GameType::Hunting => {
                rec.score = rec.score.saturating_add(live_prey_total);
                rec.score_tick = self.tick;
                rec.best_tick = self.tick;
            }
            _ => {}
        }
    }

    fn compare_team_records(
        game_type: M3GameType,
        forced_winner: Option<i16>,
        a: &M3TeamRuntime,
        b: &M3TeamRuntime,
    ) -> std::cmp::Ordering {
        use std::cmp::Ordering;
        if let Some(w) = forced_winner {
            if a.team == w && b.team != w {
                return Ordering::Less;
            }
            if b.team == w && a.team != w {
                return Ordering::Greater;
            }
        }
        if a.occupied != b.occupied {
            return b.occupied.cmp(&a.occupied);
        }
        if matches!(
            game_type,
            M3GameType::CaptureTheFlag | M3GameType::BallsOnParade | M3GameType::Assassin
        ) && a.eliminated != b.eliminated
        {
            return a.eliminated.cmp(&b.eliminated);
        }
        b.score
            .cmp(&a.score)
            .then_with(|| match game_type {
                M3GameType::BodyCount | M3GameType::Hunting => a.best_tick.cmp(&b.best_tick),
                M3GameType::StealTheBacon | M3GameType::LastManOnTheHill => {
                    b.flag_time.cmp(&a.flag_time)
                }
                M3GameType::ScavengerHunt | M3GameType::FlagRally => a.best_tick.cmp(&b.best_tick),
                M3GameType::Territories | M3GameType::Captures => b
                    .best_flags
                    .cmp(&a.best_flags)
                    .then_with(|| b.level_tick.cmp(&a.level_tick))
                    .then_with(|| a.best_tick.cmp(&b.best_tick)),
                M3GameType::Stampede | M3GameType::Assassin => a.score_tick.cmp(&b.score_tick),
                _ => Ordering::Equal,
            })
            .then_with(|| a.eliminated.cmp(&b.eliminated))
            .then_with(|| a.team.cmp(&b.team))
    }

    pub(crate) fn rebuild_mp_rankings(&mut self) {
        let mut order: Vec<usize> = self
            .mp_state
            .teams
            .iter()
            .enumerate()
            .filter_map(|(i, t)| t.occupied.then_some(i))
            .collect();
        let game_type = self.mp_state.game_type;
        let forced = self.mp_state.winning_team;
        order.sort_by(|&ai, &bi| {
            Self::compare_team_records(
                game_type,
                forced,
                &self.mp_state.teams[ai],
                &self.mp_state.teams[bi],
            )
        });

        let mut rankings = Vec::with_capacity(order.len());
        let mut current_rank = 0i16;
        for (pos, &ti) in order.iter().enumerate() {
            if pos > 0 {
                let prev = &self.mp_state.teams[order[pos - 1]];
                let cur = &self.mp_state.teams[ti];
                let tied = prev.score == cur.score
                    && prev.eliminated == cur.eliminated
                    && forced != Some(prev.team);
                if !tied {
                    current_rank = pos as i16;
                }
            }
            let rec = &self.mp_state.teams[ti];
            let st = self.team_stats.get(&rec.team).copied().unwrap_or_default();
            let survivors = self.non_ambient_survivors(rec.team);
            rankings.push(M3TeamScoreSnapshot {
                team: rec.team,
                rank: current_rank,
                score: rec.score,
                flags_held: rec.flags_held,
                flag_time: rec.flag_time,
                eliminated: rec.eliminated,
                occupied: rec.occupied,
                active_players: rec.active_players,
                kills: st.kills,
                casualties: st.casualties,
                damage_dealt: st.damage_dealt,
                damage_taken: st.damage_taken,
                survivors,
            });
        }
        self.mp_state.team_rankings = rankings;
    }

    pub fn finalize_winning_team(&mut self, forced_winner: Option<i16>) {
        if self.mp_state.ended_at.is_some() {
            return;
        }
        let game_type = self.mp_state.game_type;
        let winner = forced_winner.or_else(|| {
            self.mp_state
                .teams
                .iter()
                .filter(|t| t.occupied)
                .min_by(|a, b| Self::compare_team_records(game_type, None, a, b))
                .map(|t| t.team)
        });
        let winning_team = winner.unwrap_or(0);
        self.mp_state.winning_team = Some(winning_team);
        self.mp_state.ended_at = Some(self.tick);
        self.rebuild_mp_rankings();

        let local_team = self.local_player_team();
        let kind = if local_team >= 0 && local_team == winning_team {
            M3GameOutcomeKind::Victory
        } else {
            M3GameOutcomeKind::Defeat
        };
        self.map_actions.game_outcome = Some(M3GameOutcome {
            kind,
            end_tick: self.tick,
            failed_objective: false,
        });
    }
}
