use std::time::Duration;

use mandrake_common::game_options::COOPERATIVE;
use mandrake_net::endpoint::Host;
use mandrake_net::game_kind::GameKind;
use mandrake_net::ours::is_any_bot_record;

pub const NAME: &[u8] = b"Autohost";
pub const AUTOHOST_RESTART: Duration = Duration::from_secs(30);
pub const AUTOHOST_RESTART_LINE: &[u8] = b"Game will restart in 30 seconds.";
pub const POSTGAME_ANNOUNCE_DELAY: Duration = Duration::from_millis(250);

const SETTLE_MS: u64 = 5000;
const COUNTDOWN_MS: u64 = 20_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Seat {
    pub id: i32,
    pub team: i32,
    pub ready: bool,
    pub bot: bool,
}

pub fn counts_ready(kind: GameKind, ready: u32) -> bool {
    kind == GameKind::Tfl || ready != 0
}

pub fn seats_from_host(host: &Host) -> Vec<Seat> {
    let kind = host.kind();
    host.topology()
        .joined()
        .map(|p| Seat {
            id: i32::from(p.id),
            team: p.data.team,
            ready: counts_ready(kind, p.data.ready),
            bot: is_any_bot_record(&p.data),
        })
        .collect()
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Action {
    Say(String),
    Start { unready: Vec<i32> },
}

#[derive(Debug, Clone, Default)]
pub struct Autohost {
    opened: u64,
    countdown: Option<(u64, u64)>,
}

impl Autohost {
    pub fn new(now: u64) -> Autohost {
        Autohost {
            opened: now,
            countdown: None,
        }
    }

    pub fn reset(&mut self, now: u64) {
        self.opened = now;
        self.countdown = None;
    }

    pub fn is_counting_down(&self) -> bool {
        self.countdown.is_some()
    }

    pub fn holds(seats: &[Seat], local: i32, cooperative: bool) -> bool {
        let counted: Vec<&Seat> = seats
            .iter()
            .filter(|s| s.id != local && s.team != local)
            .collect();
        let n = counted.len() as i32;
        let mut ready = 0;
        let mut ready_humans = 0;
        let mut sides = 0;
        for s in &counted {
            if s.ready {
                ready += 1;
                if !s.bot {
                    ready_humans += 1;
                }
                if s.team == -1 {
                    sides += 1;
                }
            }
            if s.id == s.team && seats.iter().any(|o| o.team == s.id && o.ready) {
                sides += 1;
            }
        }
        let need = ((n + 1) / 2).max(2);
        ready_humans >= 1 && ready >= need && sides >= if cooperative { 1 } else { 2 }
    }

    pub fn abort(&mut self) -> Option<Action> {
        self.countdown
            .take()
            .map(|_| Action::Say("Game start aborted.".into()))
    }

    pub fn poll(&mut self, now: u64, seats: &[Seat], local: i32, cooperative: bool) -> Vec<Action> {
        let mut out = Vec::new();
        if Self::holds(seats, local, cooperative) && now.saturating_sub(self.opened) >= SETTLE_MS {
            match self.countdown {
                None => {
                    self.countdown = Some((now, 10));
                    out.push(Action::Say("Game will begin in 20 seconds...".into()));
                }
                Some((at, _)) if now.saturating_sub(at) >= COUNTDOWN_MS => {
                    self.countdown = None;
                    out.push(Action::Say("Starting game...".into()));
                    out.push(Action::Start {
                        unready: seats
                            .iter()
                            .filter(|s| !s.ready && s.id != local)
                            .map(|s| s.id)
                            .collect(),
                    });
                }
                Some((at, next)) if now.saturating_sub(at) >= next * 1000 => {
                    self.countdown = Some((at, next + 5));
                    out.push(Action::Say(format!(
                        "Game will begin in {} seconds...",
                        20 - next
                    )));
                }
                Some(_) => {}
            }
        } else if self.countdown.take().is_some() {
            out.push(Action::Say("Game start aborted.".into()));
        }
        out
    }

    pub fn poll_host(&mut self, now: u64, host: &Host) -> Vec<Action> {
        let seats = seats_from_host(host);
        let cooperative = host.lobby().description().parameters.options & COOPERATIVE != 0;
        self.poll(now, &seats, 0, cooperative)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PostgameAction {
    Announce(&'static [u8]),
    Restart,
}

#[derive(Debug, Clone, Default)]
pub struct PostgameAutohost {
    active: bool,
    started_ms: u64,
    restart_delay_ms: u64,
    announce_delay_ms: u64,
    announced: bool,
}

impl PostgameAutohost {
    pub fn new(now_ms: u64) -> Self {
        Self::with_restart_delay(now_ms, AUTOHOST_RESTART)
    }

    pub fn with_restart_delay(now_ms: u64, restart_delay: Duration) -> Self {
        let restart_delay_ms = restart_delay.as_millis() as u64;
        let announce_delay_ms = (POSTGAME_ANNOUNCE_DELAY.as_millis() as u64).min(restart_delay_ms);
        Self {
            active: true,
            started_ms: now_ms,
            restart_delay_ms,
            announce_delay_ms,
            announced: false,
        }
    }

    pub fn inactive() -> Self {
        Self::default()
    }

    pub fn is_active(&self) -> bool {
        self.active
    }

    pub fn reset(&mut self, now_ms: u64) {
        if self.restart_delay_ms == 0 && !self.active {
            *self = Self::new(now_ms);
        } else {
            self.active = true;
            self.started_ms = now_ms;
            self.announced = false;
        }
    }

    pub fn reset_with_delay(&mut self, now_ms: u64, restart_delay: Duration) {
        *self = Self::with_restart_delay(now_ms, restart_delay);
    }

    pub fn cancel(&mut self) {
        self.active = false;
        self.announced = false;
    }

    pub fn poll(&mut self, now_ms: u64) -> Vec<PostgameAction> {
        if !self.active {
            return Vec::new();
        }
        let elapsed = now_ms.saturating_sub(self.started_ms);
        let mut out = Vec::new();
        if !self.announced && elapsed >= self.announce_delay_ms {
            self.announced = true;
            out.push(PostgameAction::Announce(AUTOHOST_RESTART_LINE));
        }
        if elapsed >= self.restart_delay_ms {
            self.active = false;
            out.push(PostgameAction::Restart);
        }
        out
    }
}
