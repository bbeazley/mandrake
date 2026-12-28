pub use mandrake_host::autohost::{
    AUTOHOST_RESTART, AUTOHOST_RESTART_LINE, Action, Autohost, NAME, Seat, counts_ready,
    seats_from_host,
};

#[cfg(test)]
mod tests {
    use mandrake_net::game_kind::GameKind;

    use super::*;

    fn seat(id: i32, team: i32, ready: bool) -> Seat {
        Seat {
            id,
            team,
            ready,
            bot: false,
        }
    }

    #[test]
    fn half_ready_with_at_least_two_and_two_sides() {
        let host = seat(0, -1, true);
        assert!(
            !Autohost::holds(&[host, seat(1, -1, true)], 0, false),
            "one ready"
        );
        assert!(Autohost::holds(
            &[host, seat(1, -1, true), seat(2, -1, true)],
            0,
            false
        ));
        let three = [
            host,
            seat(1, -1, true),
            seat(2, -1, false),
            seat(3, -1, false),
        ];
        assert!(!Autohost::holds(&three, 0, false));
        let three = [
            host,
            seat(1, -1, true),
            seat(2, -1, true),
            seat(3, -1, false),
        ];
        assert!(Autohost::holds(&three, 0, false));
        let team = [host, seat(1, 1, true), seat(2, 1, true)];
        assert!(!Autohost::holds(&team, 0, false));
        assert!(Autohost::holds(&team, 0, true));
    }

    #[test]
    fn the_countdown_says_its_lines_then_starts_without_the_unready() {
        let seats = [
            seat(0, -1, true),
            seat(1, -1, true),
            seat(2, -1, true),
            seat(3, -1, false),
        ];
        let mut a = Autohost::new(0);
        assert!(
            a.poll(4000, &seats, 0, false).is_empty(),
            "the lobby settles 5 s"
        );
        let say = |s: &str| vec![Action::Say(s.into())];
        assert_eq!(
            a.poll(5000, &seats, 0, false),
            say("Game will begin in 20 seconds...")
        );
        assert!(a.poll(14_999, &seats, 0, false).is_empty());
        assert_eq!(
            a.poll(15_000, &seats, 0, false),
            say("Game will begin in 10 seconds...")
        );
        assert_eq!(
            a.poll(20_000, &seats, 0, false),
            say("Game will begin in 5 seconds...")
        );
        assert_eq!(
            a.poll(25_000, &seats, 0, false),
            vec![
                Action::Say("Starting game...".into()),
                Action::Start { unready: vec![3] }
            ]
        );
    }

    fn tfl(id: i32, team: i32) -> Seat {
        Seat {
            id,
            team,
            ready: counts_ready(GameKind::Tfl, 0),
            bot: false,
        }
    }

    #[test]
    fn tfl_players_start_after_the_countdown_with_no_ready() {
        assert!(!counts_ready(GameKind::Myth2, 0));
        assert!(counts_ready(GameKind::Myth2, 1));
        let server = tfl(0, -1);
        assert!(!Autohost::holds(&[server, tfl(1, -1)], 0, false));
        let seats = [server, tfl(1, -1), tfl(2, -1)];
        let mut a = Autohost::new(0);
        assert!(a.poll(4999, &seats, 0, false).is_empty());
        let say = |s: &str| vec![Action::Say(s.into())];
        assert_eq!(
            a.poll(5000, &seats, 0, false),
            say("Game will begin in 20 seconds...")
        );
        assert_eq!(
            a.poll(15_000, &seats, 0, false),
            say("Game will begin in 10 seconds...")
        );
        assert_eq!(
            a.poll(20_000, &seats, 0, false),
            say("Game will begin in 5 seconds...")
        );
        assert_eq!(
            a.poll(25_000, &seats, 0, false),
            vec![
                Action::Say("Starting game...".into()),
                Action::Start { unready: vec![] }
            ],
            "no one removed"
        );
        let mut a = Autohost::new(0);
        assert_eq!(a.poll(5000, &seats, 0, false).len(), 1);
        assert_eq!(
            a.poll(6000, &seats[..2], 0, false),
            say("Game start aborted.")
        );
    }

    #[test]
    fn tfl_coop_starts_with_one_side() {
        let team = [tfl(0, -1), tfl(1, 1), tfl(2, 1)];
        assert!(Autohost::holds(&team, 0, true));
        assert!(!Autohost::holds(&team, 0, false));
        let coop = [tfl(0, -1), tfl(1, -1), tfl(2, -1)];
        assert!(Autohost::holds(&coop, 0, true));
    }

    #[test]
    fn a_player_unreadying_aborts_the_countdown() {
        let mut seats = [seat(0, -1, true), seat(1, -1, true), seat(2, -1, true)];
        let mut a = Autohost::new(0);
        assert_eq!(a.poll(6000, &seats, 0, false).len(), 1);
        seats[2].ready = false;
        assert_eq!(
            a.poll(7000, &seats, 0, false),
            vec![Action::Say("Game start aborted.".into())]
        );
        assert!(a.poll(8000, &seats, 0, false).is_empty());
    }

    #[test]
    fn abort_clears_active_countdown() {
        let seats = [seat(0, -1, true), seat(1, -1, true), seat(2, -1, true)];
        let mut a = Autohost::new(0);
        assert_eq!(a.abort(), None);
        assert_eq!(a.poll(6000, &seats, 0, false).len(), 1);
        assert_eq!(a.abort(), Some(Action::Say("Game start aborted.".into())));
        assert_eq!(a.abort(), None);
    }

    #[test]
    fn bots_never_start_without_a_ready_human() {
        let host = seat(0, -1, true);
        let bot = |id| Seat {
            id,
            team: -1,
            ready: true,
            bot: true,
        };
        assert!(!Autohost::holds(&[host, bot(1), bot(2)], 0, false));
        assert!(!Autohost::holds(
            &[host, seat(1, -1, false), bot(2), bot(3)],
            0,
            false
        ));
        assert!(Autohost::holds(
            &[host, seat(1, -1, true), bot(2)],
            0,
            false
        ));
    }
}
