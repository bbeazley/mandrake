use std::collections::BTreeMap;
use std::path::Path;

use mandrake_common::game_options::HOST_OBSERVER;
use mandrake_net::endpoint::Host;
use mandrake_net::game_description::{FLAG_PASSWORD, GameDescription};
use mandrake_net::game_kind::GameKind;
use mandrake_net::lobby::ChatTo;
use mandrake_net::ours::{Ours, is_any_bot_record};
use tracing::{info, warn};

pub use mandrake_host::capacity::{
    Policy, PolicyKind, active_human_team_count, bots_mode_supported, bots_supported_for_kind,
    effective_playable_cap, effective_playable_cap_for_policy,
    guest_human_count as human_count_on_host, map_army_slots, map_army_slots_for_policy,
    max_bots_for_lobby, reconcile_bots_for_description,
};
pub use mandrake_host::commands::{
    BOTS_MYTH2_ONLY_LINE, BOTS_OWNER_ONLY_LINE, BOTS_REMOVED_MODE_LINE, BOTS_TEAMS_DISABLED_LINE,
    BOTS_UNSUPPORTED_MODE_LINE, SERVER_NAME, boot_player_or_bot,
};
pub use mandrake_session::lobby_validation::{
    check_description, check_description_with_m3, check_description_with_name,
    check_description_with_name_and_m3,
};

#[derive(Debug, Clone, Default)]
pub struct Owner {
    games: BTreeMap<u8, GameKind>,
    owner: Option<u8>,
    password: Option<Vec<u8>>,
}

impl Owner {
    pub fn id(&self) -> Option<u8> {
        self.owner
    }

    pub fn is(&self, id: u8) -> bool {
        self.owner == Some(id)
    }

    pub fn game(&mut self, from: u8, kind: GameKind) {
        info!("lobby: player {from} plays {}", kind.name());
        self.games.insert(from, kind);
    }

    pub fn hello(
        &mut self,
        host: &mut Host,
        from: u8,
        version: u16,
        in_lobby: bool,
        ours: GameKind,
    ) {
        if host.is_bot(from)
            || host
                .topology()
                .player(from)
                .is_some_and(|p| is_any_bot_record(&p.data))
        {
            return;
        }
        info!("lobby: player {from} is our client (extension version {version})");
        let theirs = self.games.get(&from).copied();
        if let Some(theirs) = theirs.filter(|&k| k != ours) {
            info!(
                "lobby: player {from} plays {}, not this server's {}: it owns nothing",
                theirs.name(),
                ours.name()
            );
            return;
        }
        if self.owner.is_none() && in_lobby {
            self.owner = Some(from);
            host.send_ours(
                from,
                Ours::Owner {
                    id: u16::from(from),
                },
            );
            info!("lobby: player {from} owns the game");
        }
    }

    pub fn left(&mut self, id: u8) -> bool {
        self.games.remove(&id);
        self.owner == Some(id)
    }

    pub fn request(
        &mut self,
        host: &mut Host,
        game_dir: &Path,
        policy: &Policy,
        from: u8,
        ours: Ours,
    ) -> bool {
        let mut fill_max = false;
        self.request_with_bot_fill(host, game_dir, policy, from, ours, &mut fill_max, 0)
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn request_with_bot_fill(
        &mut self,
        host: &mut Host,
        game_dir: &Path,
        policy: &Policy,
        from: u8,
        ours: Ours,
        bot_fill_max: &mut bool,
        now_ms: u64,
    ) -> bool {
        if !self.is(from) {
            warn!("lobby: player {from} isn't the owner: {ours:?} ignored");
            return false;
        }
        match ours {
            Ours::Description(raw) => match GameDescription::read(&raw)
                .map_err(|e| e.to_string())
                .and_then(|mut d| {
                    let name = mandrake_host::validate_lobby_description(game_dir, policy, &d)?;
                    match policy.kind {
                        PolicyKind::Tfl(_) => {
                            d.map_name = name;
                        }
                        PolicyKind::Myth3(_) => {
                            d.map_name = name;
                            d.parameters.options |= mandrake_net::m3::M3_HOST_OBSERVER;
                        }
                        PolicyKind::Myth2 => {
                            if !name.is_empty() {
                                d.map_name = name;
                            }
                            if d.foundation_checksum == 0 {
                                d.foundation_checksum =
                                    host.lobby().description().foundation_checksum;
                            }
                            d.parameters.options |= HOST_OBSERVER;
                        }
                    }
                    Ok(d)
                }) {
                Ok(mut d) => {
                    if policy.max_players > 0 && d.parameters.max_players > policy.max_players {
                        warn!(
                            "lobby: the owner's {} players held to the server's {}",
                            d.parameters.max_players, policy.max_players
                        );
                        d.parameters.max_players = policy.max_players;
                        let line =
                            format!("This server takes at most {} players.", policy.max_players);
                        host.chat_as_to(
                            SERVER_NAME,
                            ChatTo::Player(u16::from(from)),
                            line.as_bytes(),
                        );
                    }
                    if self.password(policy).is_empty() {
                        d.flags &= !FLAG_PASSWORD;
                    } else {
                        d.flags |= FLAG_PASSWORD;
                    }
                    info!(
                        "lobby: the owner's description: \"{}\", map {:?}, type {}, time limit {}, \
                         at most {} players",
                        mandrake_rec::mac_roman::decode(mandrake_net::player_data::until_nul(
                            &d.game_name
                        )),
                        String::from_utf8_lossy(&d.parameters.mesh),
                        d.parameters.game_type,
                        d.parameters.time_limit,
                        d.parameters.max_players
                    );
                    host.set_options(d.clone());
                    reconcile_bots_for_description_with_fill(
                        host,
                        game_dir,
                        &d,
                        policy,
                        bot_fill_max,
                        now_ms,
                        true,
                    );
                    true
                }
                Err(e) => {
                    warn!("lobby: the owner's description refused: {e}");
                    host.send_description_to(from);
                    false
                }
            },
            Ours::Boot { id } => match u8::try_from(id) {
                Ok(id) if id != 0 && id != from && host.topology().player(id).is_some() => {
                    if host.is_bot(id) {
                        info!("lobby: the owner removes bot {id}");
                    } else {
                        info!("lobby: the owner boots player {id}");
                    }
                    boot_player_or_bot(host, id, bot_fill_max)
                }
                _ => {
                    warn!("lobby: the owner can't boot player {id}");
                    false
                }
            },
            Ours::Lock { locked } => {
                info!(
                    "lobby: the owner {} the game",
                    if locked { "closes" } else { "opens" }
                );
                host.set_accepting(!locked);
                true
            }
            Ours::Password(p) => {
                let p = if p.is_empty() {
                    policy.password.clone()
                } else {
                    p
                };
                info!(
                    "lobby: the owner sets {}",
                    match (p.is_empty(), p == policy.password) {
                        (true, _) => "no password",
                        (false, true) => "the server's password",
                        (false, false) => "a password",
                    }
                );
                self.set_password(host, p);
                true
            }
            other => {
                warn!("lobby: the owner's {other:?} ignored");
                false
            }
        }
    }

    pub(crate) fn set_password(&mut self, host: &mut Host, password: Vec<u8>) {
        self.password = Some(password.clone());
        host.set_password(password);
    }

    pub(crate) fn has_password(&self, policy: &Policy) -> bool {
        !self.password(policy).is_empty()
    }

    fn password<'a>(&'a self, policy: &'a Policy) -> &'a [u8] {
        self.password.as_deref().unwrap_or(&policy.password)
    }
}

pub(crate) fn reconcile_bots_for_description_with_fill(
    host: &mut Host,
    game_dir: &Path,
    d: &GameDescription,
    policy: &Policy,
    bot_fill_max: &mut bool,
    now_ms: u64,
    announce: bool,
) -> bool {
    reconcile_bots_for_description(
        host,
        game_dir,
        d,
        policy,
        bot_fill_max,
        now_ms,
        announce,
        true,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use mandrake_net::endpoint::HostOptions;
    use mandrake_net::player_data::{JoinRequest, PlayerData};

    fn host() -> Host {
        let description = mandrake_session::net::host_description(
            &mandrake_session::Text(b"Dedicated".to_vec()),
            &mandrake_session::Text::default(),
            0,
        );
        Host::new(
            HostOptions {
                player: JoinRequest {
                    name: b"Dedicated".to_vec(),
                    password: Vec::new(),
                    player: PlayerData::new(b"Dedicated", b"Dedicated", [0; 8]),
                },
                password: Vec::new(),
                description,
            },
            1,
            0,
        )
    }

    #[test]
    fn the_first_of_ours_owns_the_game_and_its_leaving_ends_it() {
        let mut h = host();
        let mut o = Owner::default();
        o.hello(&mut h, 2, 1, true, GameKind::Myth2);
        o.hello(&mut h, 3, 1, true, GameKind::Myth2);
        assert_eq!(o.id(), Some(2));
        assert!(!o.left(3), "another of ours leaves: the game goes on");
        assert_eq!(o.id(), Some(2));
        assert!(o.left(2));
    }

    #[test]
    fn a_client_of_the_other_game_owns_no_lobby() {
        let mut h = host();
        let mut o = Owner::default();
        o.game(1, GameKind::Myth2);
        o.hello(&mut h, 1, 1, true, GameKind::Tfl);
        assert_eq!(o.id(), None, "a Myth II client in a TFL lobby");
        assert!(!o.left(1));
        o.game(2, GameKind::Tfl);
        o.hello(&mut h, 2, 1, true, GameKind::Tfl);
        assert_eq!(o.id(), Some(2));

        let mut o = Owner::default();
        o.game(1, GameKind::Tfl);
        o.hello(&mut h, 1, 1, true, GameKind::Myth2);
        assert_eq!(o.id(), None, "a TFL client in a Myth II lobby");
        o.hello(&mut h, 2, 1, true, GameKind::Myth2);
        assert_eq!(o.id(), Some(2), "no game named: believed");
    }

    #[test]
    fn no_one_takes_a_started_game() {
        let mut h = host();
        h.start(1);
        let mut o = Owner::default();
        o.hello(&mut h, 1, 1, false, GameKind::Myth2);
        assert_eq!(o.id(), None);
        o.hello(&mut h, 2, 1, true, GameKind::Myth2);
        assert_eq!(o.id(), Some(2));
    }

    #[test]
    fn a_remote_bot_cannot_claim_ownership() {
        use mandrake_net::endpoint::Joiner;
        use mandrake_net::ours::REMOTE_BOT_MARK;

        let mut h = host();
        let id = h.accept().unwrap();
        let mut player = PlayerData::new(b"RemoteBot", b"Bots", [0; 8]);
        player.field_22 = REMOTE_BOT_MARK;
        let request = JoinRequest {
            name: b"RemoteBot".to_vec(),
            password: Vec::new(),
            player,
        };
        let mut joiner = Joiner::new(request, 0x1001, 0);
        for now in [5, 15, 25] {
            h.receive(id, &joiner.take_outgoing());
            h.poll(now);
            joiner.receive(&h.take_outgoing(id));
            joiner.poll(now);
        }
        assert!(h.topology().player(id).is_some());
        assert!(!h.is_bot(id));

        let mut o = Owner::default();
        o.hello(&mut h, id, 1, true, GameKind::Myth2);
        assert_eq!(o.id(), None, "remote bot must not claim ownership");
    }

    fn policy() -> Policy {
        Policy {
            password: b"config".to_vec(),
            max_players: 4,
            kind: PolicyKind::Myth2,
            m3_in_m2_catalog: None,
        }
    }

    #[test]
    fn an_owners_empty_password_keeps_the_configs() {
        let mut h = host();
        let mut o = Owner::default();
        o.hello(&mut h, 1, 1, true, GameKind::Myth2);
        let dir = Path::new("/nonexistent");
        assert_eq!(o.password(&policy()), b"config", "none set: the config's");
        o.request(&mut h, dir, &policy(), 1, Ours::Password(Vec::new()));
        assert_eq!(o.password(&policy()), b"config");
        o.request(&mut h, dir, &policy(), 1, Ours::Password(b"mine".to_vec()));
        assert_eq!(o.password(&policy()), b"mine");
        o.request(
            &mut h,
            dir,
            &policy(),
            2,
            Ours::Password(b"theirs".to_vec()),
        );
        assert_eq!(o.password(&policy()), b"mine");
        let open = Policy {
            password: Vec::new(),
            ..policy()
        };
        let mut o = Owner::default();
        o.hello(&mut h, 1, 1, true, GameKind::Myth2);
        o.request(&mut h, dir, &open, 1, Ours::Password(Vec::new()));
        assert_eq!(o.password(&open), b"");
    }

    #[test]
    fn the_owners_boot_lowers_the_teammates_ready() {
        use mandrake_common::game_options::TEAMS;
        use mandrake_net::endpoint::Joiner;
        let mut h = host();
        let mut d = h.lobby().description().clone();
        d.parameters.options |= TEAMS;
        d.parameters.max_players = 8;
        h.set_description(d);
        let mut joiners: Vec<(u8, Joiner)> = Vec::new();
        let pump = |h: &mut Host, joiners: &mut Vec<(u8, Joiner)>, now: u64| {
            for (id, j) in joiners.iter_mut() {
                h.receive(*id, &j.take_outgoing());
            }
            h.poll(now);
            for (id, j) in joiners.iter_mut() {
                j.receive(&h.take_outgoing(*id));
                j.poll(now);
            }
        };
        pump(&mut h, &mut joiners, 0);
        for (n, name) in [b"Owner", b"Alpha", b"Gamma"].iter().enumerate() {
            let id = h.accept().unwrap();
            let request = JoinRequest {
                name: name.to_vec(),
                password: Vec::new(),
                player: PlayerData::new(*name, b"Team", [0; 8]),
            };
            joiners.push((id, Joiner::new(request, 0x1000 + u16::from(id), n as u64)));
            pump(&mut h, &mut joiners, 10 * n as u64 + 5);
        }
        let ids: Vec<u8> = joiners.iter().map(|(id, _)| *id).collect();
        let (owner, alpha, gamma) = (ids[0], ids[1], ids[2]);
        let mut o = Owner::default();
        o.hello(&mut h, owner, 1, true, GameKind::Myth2);
        assert!(joiners[2].1.team_button(Some(i32::from(alpha))));
        pump(&mut h, &mut joiners, 40);
        pump(&mut h, &mut joiners, 50);
        for j in joiners.iter_mut() {
            assert!(j.1.set_ready(true));
        }
        pump(&mut h, &mut joiners, 60);
        pump(&mut h, &mut joiners, 70);
        let ready = |h: &Host, id: u8| {
            h.local()
                .players()
                .iter()
                .find(|p| p.id == u16::from(id))
                .map(|p| p.data.ready)
        };
        assert_eq!(
            h.topology().player(gamma).unwrap().data.team,
            i32::from(alpha)
        );
        assert_eq!((ready(&h, owner), ready(&h, alpha)), (Some(1), Some(1)));
        o.request(
            &mut h,
            Path::new("/nonexistent"),
            &policy(),
            owner,
            Ours::Boot {
                id: u16::from(gamma),
            },
        );
        pump(&mut h, &mut joiners, 80);
        assert_eq!(ready(&h, gamma), None, "booted");
        assert_eq!(ready(&h, alpha), Some(0), "the booted player's teammate");
        assert_eq!(ready(&h, owner), Some(1), "in no team");
        assert_eq!(
            joiners[1]
                .1
                .players()
                .iter()
                .find(|p| p.id == u16::from(alpha))
                .unwrap()
                .data
                .ready,
            1,
            "nothing sent: Alpha keeps its own"
        );
    }

    #[test]
    fn check_description_decodes_mac_roman_plugin_names() {
        use mandrake_net::game_description::{GameParameters, PARAMETERS_SIZE, Plugin, PluginList};
        use std::time::{SystemTime, UNIX_EPOCH};

        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let base = std::env::temp_dir().join(format!(
            "mandrake-owner-macroman-{}-{stamp}",
            std::process::id()
        ));
        let downloads = base.join("downloads");
        std::fs::create_dir_all(&downloads).unwrap();

        struct DownloadsReset(Option<std::path::PathBuf>);
        impl Drop for DownloadsReset {
            fn drop(&mut self) {
                mandrake_tag::tag_files::set_downloads_dir(self.0.take());
            }
        }
        let _reset = DownloadsReset(mandrake_tag::tag_files::downloads_dir());
        mandrake_tag::tag_files::set_downloads_dir(Some(downloads.clone()));

        let plugin_name = "Café Arena";
        let mac_roman_name = mandrake_rec::mac_roman::encode(plugin_name);
        assert_ne!(
            mac_roman_name.as_slice(),
            plugin_name.as_bytes(),
            "test fixture must exercise non-ASCII MacRoman bytes"
        );
        let checksum: u32 = 0x55aa_1234;
        let mut archive = vec![0u8; 128 + 64];
        archive[0x00..0x02].copy_from_slice(&1i16.to_be_bytes());
        archive[0x66..0x68].copy_from_slice(&1u16.to_be_bytes());
        archive[0x68..0x6c].copy_from_slice(&checksum.to_be_bytes());
        archive[0x70..0x74].copy_from_slice(&192u32.to_be_bytes());
        archive[0x7c..0x80].copy_from_slice(b"mth2");
        let entry = &mut archive[128..192];
        entry[0x04..0x0e].copy_from_slice(b"Cafe Mesh\0");
        entry[0x24..0x28].copy_from_slice(b"mesh");
        entry[0x28..0x2c].copy_from_slice(b"cafe");
        entry[0x2c..0x30].copy_from_slice(&192i32.to_be_bytes());
        entry[0x3c..0x40].copy_from_slice(b"mth2");
        let utf8_path = downloads.join(plugin_name);
        std::fs::write(&utf8_path, &archive).unwrap();

        let mut params = GameParameters::read(&[0; PARAMETERS_SIZE]);
        params.mesh = *b"cafe";
        params.max_players = 4;
        params.version = u32::from(mandrake_net::player_data::GAMEPLAY_VERSION);
        params.plugin_count = 1;
        let desc = GameDescription {
            parameters: params,
            plugins: PluginList(vec![Plugin {
                checksum,
                name: mac_roman_name,
                url: Vec::new(),
            }]),
            foundation_checksum: 0,
            field_230: 0,
            flags: 0,
            player_count: 1,
            game_name: b"Match".to_vec(),
            map_name: b"Cafe Mesh".to_vec(),
        };

        let map_name = check_description_with_name(&base, &desc).unwrap();
        assert_eq!(map_name, b"Cafe Mesh");

        #[cfg(all(unix, not(target_os = "macos")))]
        {
            use std::ffi::OsString;
            use std::os::unix::ffi::OsStringExt;

            std::fs::remove_file(&utf8_path).unwrap();
            let raw_path = downloads.join(OsString::from_vec(desc.plugins.0[0].name.clone()));
            match std::fs::write(&raw_path, &archive) {
                Ok(()) => {
                    let raw_map_name = check_description_with_name(&base, &desc).unwrap();
                    assert_eq!(raw_map_name, b"Cafe Mesh");
                }
                Err(err)
                    if err.kind() == std::io::ErrorKind::InvalidInput
                        || matches!(err.raw_os_error(), Some(22 | 84 | 92)) => {}
                Err(err) => panic!("failed writing raw MacRoman plugin filename: {err}"),
            }
        }

        let _ = std::fs::remove_dir_all(&base);
    }
}
