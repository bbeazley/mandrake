//! Unit trades the server makes for a team's captain. The simulation takes a trade only from the
//! team's captain, once, during planning time, so the server sends it under the captain's player
//! index, as the host relays their own commands.

use mandrake_bot::{
    BotDifficulty, BotRng, BotWorldView, Myth2WorldView, RoleCache, plan_unit_trade,
};
use mandrake_sim::Simulation;
use std::collections::BTreeSet;

/// What a captain who asks in the lobby is told.
pub const ASKED_IN_LOBBY: &str =
    "If you captain a team, its trade is made for you when the game starts.";

/// Trades to make for captains when a game starts.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Trades {
    /// For every team a person captains (the controller's `trades` command).
    pub auto: bool,
    /// Network ids of players who asked with `/autotrade` in the lobby, for this game.
    pub asked: BTreeSet<u8>,
}

impl Trades {
    /// The network ids of the captains to trade for as planning begins: teams that haven't traded,
    /// whose captain asked, or a person (no bot: bots trade for themselves) with `auto`.
    pub fn due(&self, sim: &Simulation, is_bot: impl Fn(u8) -> bool) -> Vec<u8> {
        let players = &sim.engine.players;
        players
            .teams
            .iter()
            .filter(|t| t.flags & 4 == 0)
            .filter_map(|t| players.players.get(usize::try_from(t.player).ok()?))
            .filter_map(|p| u8::try_from(p.id).ok())
            .filter(|&id| self.asked.contains(&id) || (self.auto && !is_bot(id)))
            .collect()
    }
}

/// Whether a chat line asks for an automatic trade: `/autotrade` or `.autotrade`.
pub fn asks_autotrade(text: &[u8]) -> bool {
    let text = mandrake_net::player_data::until_nul(text);
    let text = String::from_utf8_lossy(text);
    let word = text.split_whitespace().next().unwrap_or("");
    matches!(
        word.to_ascii_lowercase().as_str(),
        "/autotrade" | ".autotrade"
    )
}

/// The trade the server makes for the team of `player` (a network id) when its captain asks: as the server's own bots
/// trade, for now. The error is what to tell them.
pub fn autotrade(sim: &Simulation, player: u8) -> Result<(i16, Vec<i16>), String> {
    autotrade_once(sim, player, &mut BTreeSet::new())
}

/// Like [`autotrade`], but rejects teams already in `sent_teams` (for trades still in flight
/// before the simulation applies `UnitAdjustment`) and records the team on success.
pub fn autotrade_once(
    sim: &Simulation,
    player: u8,
    sent_teams: &mut BTreeSet<i16>,
) -> Result<(i16, Vec<i16>), String> {
    if !sim.trading_time() {
        return Err("Trades are made during planning time.".into());
    }
    // `player` is the network id, which commands carry; the engine's player table is in another
    // order, and keeps the network id in each player's `id`.
    let world = Myth2WorldView::new(sim);
    let who = world
        .resolve_player(player)
        .filter(|p| p.team >= 0)
        .ok_or("You aren't on a team.")?;
    let team = who.team;
    if !world.is_team_captain(who.player_index, team) {
        return Err("Only the team's captain can trade.".into());
    }
    if sent_teams.contains(&team) {
        return Err("Your team has traded already.".into());
    }
    let view = world
        .unit_trading_view(team)
        .ok_or("This game has no unit trading.")?;
    if view.already_applied {
        return Err("Your team has traded already.".into());
    }
    let mut rng = BotRng::new(sim.current_tick, player);
    let counts = plan_unit_trade(
        &world,
        &mut RoleCache::default(),
        &view,
        BotDifficulty::Normal,
        &mut rng,
    )
    .ok_or("There's no trade to make.")?;
    sent_teams.insert(team);
    Ok((team, counts))
}

/// A `UNIT_ADJUSTMENT` payload: two zero bytes, the count, and a count for each trade row.
pub fn unit_adjustment_payload(counts: &[i16]) -> Vec<u8> {
    let mut raw = Vec::with_capacity(4 + 2 * counts.len());
    raw.extend_from_slice(&0u16.to_be_bytes());
    raw.extend_from_slice(&(counts.len() as i16).to_be_bytes());
    for &c in counts {
        raw.extend_from_slice(&c.to_be_bytes());
    }
    raw
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn autotrade_is_asked_with_a_slash_or_a_dot() {
        for yes in [
            &b"/autotrade"[..],
            b".AutoTrade",
            b"  /autotrade please\0junk",
        ] {
            assert!(asks_autotrade(yes), "{yes:?}");
        }
        for no in [&b"autotrade"[..], b"/autotrader", b"/trade", b""] {
            assert!(!asks_autotrade(no), "{no:?}");
        }
    }

    /// Commands carry network ids; the engine's player table is in another order. Here the human
    /// (network id 1) is at index 0 and not its team's captain, and the bot (network id 2) is at
    /// index 1 and captains its own team.
    #[test]
    fn players_are_found_by_network_id() {
        use mandrake_sim::players::{Player, Team};
        let mut sim = Simulation::new(0);
        sim.engine.game.state = 0;
        let player = |id, team| Player {
            flags: 0,
            field_09: 0,
            team,
            field_0b: team,
            id,
        };
        sim.engine.players.players = vec![player(1, 0), player(2, 1), player(3, 0)];
        sim.engine.players.teams = vec![
            Team {
                flags: 0,
                players: 2,
                player: 2,
            },
            Team {
                flags: 4,
                players: 1,
                player: 1,
            },
        ];
        assert_eq!(
            autotrade(&sim, 1),
            Err("Only the team's captain can trade.".into())
        );
        assert_eq!(
            autotrade(&sim, 2),
            Err("This game has no unit trading.".into())
        );
        assert_eq!(autotrade(&sim, 9), Err("You aren't on a team.".into()));
        sim.engine.game.state = 1;
        assert_eq!(
            autotrade(&sim, 3),
            Err("Trades are made during planning time.".into())
        );
    }

    /// Who gets a trade as planning begins: a captain who asked, or with `auto` every captain who
    /// isn't a bot; never a team that has traded.
    #[test]
    fn trades_are_due_for_captains_who_asked_or_all_people_with_auto() {
        use mandrake_sim::players::{Player, Team};
        let mut sim = Simulation::new(0);
        let player = |id, team| Player {
            flags: 0,
            field_09: 0,
            team,
            field_0b: team,
            id,
        };
        let team = |player, flags| Team {
            flags,
            players: 1,
            player,
        };
        // Captains: network id 4 (a person), 5 (a bot), 6 (a person whose team traded already).
        sim.engine.players.players = vec![player(4, 0), player(5, 1), player(6, 2), player(7, 0)];
        sim.engine.players.teams = vec![team(0, 0), team(1, 0), team(2, 4)];
        let is_bot = |id| id == 5;

        let none = Trades::default();
        assert!(none.due(&sim, is_bot).is_empty());
        let asked = Trades {
            auto: false,
            asked: [4, 7, 6].into(),
        };
        assert_eq!(
            asked.due(&sim, is_bot),
            vec![4],
            "7 isn't a captain; 6's team traded"
        );
        let auto = Trades {
            auto: true,
            asked: BTreeSet::new(),
        };
        assert_eq!(auto.due(&sim, is_bot), vec![4]);
        let bot_asked = Trades {
            auto: true,
            asked: [5].into(),
        };
        assert_eq!(bot_asked.due(&sim, is_bot), vec![4, 5]);
    }

    #[test]
    fn autotrade_once_rejects_in_flight_team_before_sim_applies_trade() {
        use mandrake_sim::players::{Player, Team};
        let mut sim = Simulation::new(0);
        sim.engine.game.state = 0;
        let player = |id, team| Player {
            flags: 0,
            field_09: 0,
            team,
            field_0b: team,
            id,
        };
        sim.engine.players.players = vec![player(1, 0), player(2, 0), player(3, 1)];
        sim.engine.players.teams = vec![
            Team {
                flags: 0,
                players: 2,
                player: 0,
            },
            Team {
                flags: 0,
                players: 1,
                player: 2,
            },
        ];
        let mut sent = BTreeSet::from([0]);
        assert_eq!(
            autotrade_once(&sim, 1, &mut sent),
            Err("Your team has traded already.".into())
        );
        assert_eq!(
            autotrade_once(&sim, 2, &mut sent),
            Err("Only the team's captain can trade.".into())
        );
        assert_eq!(
            autotrade_once(&sim, 3, &mut sent),
            Err("This game has no unit trading.".into())
        );
        assert_eq!(sent, BTreeSet::from([0]));
    }

    #[test]
    fn the_payload_is_the_one_the_bots_send() {
        let counts = [3, 0, -2, 7];
        let bot = mandrake_bot::encode_unit_adjustment(5, &counts).expect("a packet");
        assert_eq!(unit_adjustment_payload(&counts), bot.raw_payload);
        assert_eq!(
            bot.command_type.to_u8(),
            mandrake_rec::CommandType::UnitAdjustment.to_u8()
        );
    }
}
