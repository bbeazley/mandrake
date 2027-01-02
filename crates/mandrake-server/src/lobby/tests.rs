use std::net::{Ipv4Addr, SocketAddr};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::Ordering;

use mandrake_common::FourCC;
use mandrake_common::game_options::CARRY_VETERANS;
use mandrake_net::endpoint::{HostMode, HostOptions};
use mandrake_net::game_description::GameDescription;
use mandrake_net::lobby::chat as lobby_chat;
use mandrake_net::player_data::{JoinRequest, PlayerData};

use super::commands::{
    BOT_COLORS, BOT_NAMES, format_bot_status_chat, parse_game_mode, parse_map_fourcc,
};
use super::*;
use crate::config::Config;
use crate::server::*;

#[test]
fn format_room_invite_chat_handles_public_host_and_fallback() {
    assert_eq!(
        format_room_invite_chat("dwarves42", Some("play.example.com")),
        "Room \"dwarves42\" - invite friends: https://play.example.com/join/dwarves42"
    );
    assert_eq!(
        format_room_invite_chat("dwarves42", Some("play.example.com:8443")),
        "Room \"dwarves42\" - invite friends: https://play.example.com:8443/join/dwarves42"
    );
    assert_eq!(
        format_room_invite_chat("dwarves42", None),
        "Room \"dwarves42\" - share room code \"dwarves42\" (/join/dwarves42)"
    );
    assert_eq!(
        format_room_invite_chat("dwarves42", Some("   ")),
        "Room \"dwarves42\" - share room code \"dwarves42\" (/join/dwarves42)"
    );
}

#[test]
fn server_chat_lines_have_no_pipe_escapes_or_square_brackets() {
    use mandrake_tag::font::{CharClass, STYLE_PLAIN, TextCursor, TextLocale};

    let locale = TextLocale::from_stli_bytes(b"0\r...\r\r \r\r");
    let lines = [
        BOT_WELCOME_CHAT.to_owned(),
        BOT_USAGE_CHAT.to_owned(),
        BOT_READY_UP_AUTOHOST_CHAT.to_owned(),
        BOT_READY_UP_OWNER_CHAT.to_owned(),
        LOBBY_HELP_CHAT.to_owned(),
        format_bot_status_chat(0, 3, crate::bot::BotDifficulty::Normal, false),
        format_bot_status_chat(2, 4, crate::bot::BotDifficulty::Hard, true),
        format_room_invite_chat("dwarves42", Some("play.example.com")),
        format_room_invite_chat("dwarves42", None),
        String::from_utf8(AUTOHOST_RESTART_LINE.to_vec()).unwrap(),
        String::from_utf8(crate::owner::BOTS_MYTH2_ONLY_LINE.to_vec()).unwrap(),
        String::from_utf8(crate::owner::BOTS_OWNER_ONLY_LINE.to_vec()).unwrap(),
        String::from_utf8(crate::owner::BOTS_UNSUPPORTED_MODE_LINE.to_vec()).unwrap(),
        String::from_utf8(crate::owner::BOTS_REMOVED_MODE_LINE.to_vec()).unwrap(),
        String::from_utf8(crate::owner::BOTS_TEAMS_DISABLED_LINE.to_vec()).unwrap(),
    ];
    for line in &lines {
        assert!(!line.contains('|'), "unescaped pipe in server chat: {line}");
        assert!(
            !line.contains('[') && !line.contains(']'),
            "square bracket in server chat: {line}"
        );
        let mut cursor = TextCursor::new(line.as_bytes(), STYLE_PLAIN);
        let mut rendered = Vec::new();
        while matches!(
            cursor.advance(&locale),
            CharClass::Char | CharClass::Break | CharClass::Return
        ) {
            rendered.push(cursor.ch as u8);
        }
        assert_eq!(rendered, line.as_bytes(), "TextCursor altered {line:?}");
    }
}

#[test]
fn parse_bot_chat_command_handles_mac_roman_nbsp_and_font_codes() {
    let make_chat = |mode: u16, target: u16, text: &[u8]| mandrake_net::wire::Chat {
        name: [0; 32],
        words: [0, 0, 0, 0, 0, mode, target, 0],
        text: text.to_vec(),
    };

    assert_eq!(
        parse_bot_chat_command(&make_chat(lobby_chat::PLAYER, 0, b".bot\xca2\xcahard")),
        Some(String::from("2 hard"))
    );
    assert_eq!(
        parse_bot_chat_command(&make_chat(
            lobby_chat::ALL,
            0,
            b"\xca!BOT\xcahard\xca3\xca\0"
        )),
        Some(String::from("hard 3"))
    );
    assert_eq!(
        parse_bot_chat_command(&make_chat(lobby_chat::PLAYER, 0, b"|i.bot |b2|p hard")),
        Some(String::from("2 hard"))
    );
    assert_eq!(
        parse_bot_chat_command(&make_chat(lobby_chat::PLAYER, 0, b".bot\xca")),
        Some(String::new())
    );
    assert_eq!(
        parse_bot_chat_command(&make_chat(lobby_chat::PLAYER, 0, b".bots 1")),
        Some(String::from("1"))
    );
    assert_eq!(
        parse_bot_chat_command(&make_chat(lobby_chat::ALL, 0, b"!bots max hard")),
        Some(String::from("max hard"))
    );
    assert_eq!(
        parse_bot_chat_command(&make_chat(
            lobby_chat::ALL,
            0,
            br#"".bot <2> (easy) (ffa)""#
        )),
        Some(String::from("2 easy ffa"))
    );
    assert_eq!(
        parse_bot_chat_command(&make_chat(
            lobby_chat::PLAYER,
            0,
            b"'.bots \"3\" [hard] (team)'"
        )),
        Some(String::from("3 hard team"))
    );
    assert_eq!(
        parse_bot_chat_command(&make_chat(lobby_chat::PLAYER, 0, b".botfoo 2")),
        None
    );
    assert_eq!(
        parse_bot_chat_command(&make_chat(lobby_chat::PLAYER, 2, b".bot 2")),
        None
    );
}

#[test]
fn parse_help_mode_and_map_chat_commands() {
    let make_chat = |mode: u16, target: u16, text: &[u8]| mandrake_net::wire::Chat {
        name: [0; 32],
        words: [0, 0, 0, 0, 0, mode, target, 0],
        text: text.to_vec(),
    };

    assert!(parse_help_chat_command(&make_chat(
        lobby_chat::PLAYER,
        0,
        b".help"
    )));
    assert!(parse_help_chat_command(&make_chat(
        lobby_chat::ALL,
        0,
        b"|i!HELP\xca"
    )));
    assert!(!parse_help_chat_command(&make_chat(
        lobby_chat::ALL,
        0,
        b".helper"
    )));
    assert!(!parse_help_chat_command(&make_chat(
        lobby_chat::PLAYER,
        2,
        b".help"
    )));

    assert_eq!(
        parse_mode_chat_command(&make_chat(lobby_chat::ALL, 0, b"!mode\xcalMoth")),
        Some(String::from("lMoth"))
    );
    assert_eq!(
        parse_mode_chat_command(&make_chat(lobby_chat::PLAYER, 0, b".mode")),
        Some(String::new())
    );
    assert_eq!(
        parse_mode_chat_command(&make_chat(lobby_chat::ALL, 0, b".modes koth")),
        None
    );

    assert_eq!(
        parse_map_chat_command(&make_chat(lobby_chat::ALL, 0, b"!map |b85gi|p")),
        Some(String::from("85gi"))
    );
    assert_eq!(
        parse_map_chat_command(&make_chat(lobby_chat::PLAYER, 0, b".map")),
        Some(String::new())
    );
    assert_eq!(
        parse_map_chat_command(&make_chat(lobby_chat::ALL, 0, b".maps 85gi")),
        None
    );

    assert!(parse_next_chat_command(&make_chat(
        lobby_chat::PLAYER,
        0,
        b".next"
    )));
    assert!(parse_next_chat_command(&make_chat(
        lobby_chat::ALL,
        0,
        b"|i!NEXT\xca"
    )));
    assert!(!parse_next_chat_command(&make_chat(
        lobby_chat::ALL,
        0,
        b".nextmap"
    )));
    assert!(!parse_next_chat_command(&make_chat(
        lobby_chat::PLAYER,
        2,
        b".next"
    )));

    for (alias, expected) in [
        ("bc", 0),
        ("bodycount", 0),
        ("0", 0),
        ("stb", 1),
        ("bacon", 1),
        ("1", 1),
        ("lmoth", 2),
        ("2", 2),
        ("scav", 3),
        ("3", 3),
        ("rally", 4),
        ("4", 4),
        ("ctf", 5),
        ("5", 5),
        ("bop", 6),
        ("balls", 6),
        ("6", 6),
        ("ter", 7),
        ("territories", 7),
        ("7", 7),
        ("cap", 8),
        ("captures", 8),
        ("8", 8),
        ("koth", 9),
        ("9", 9),
        ("stampede", 10),
        ("10", 10),
        ("ass", 11),
        ("assassin", 11),
        ("11", 11),
        ("hunt", 12),
        ("hunting", 12),
        ("12", 12),
        ("KOTH", 9),
    ] {
        assert_eq!(parse_game_mode(alias), Some(expected), "alias {alias}");
    }
    for bad in ["", "13", "-1", "coop", "unknown", "bc 2"] {
        assert_eq!(parse_game_mode(bad), None, "bad mode {bad}");
    }

    assert_eq!(parse_map_fourcc("85gi"), Some(*b"85gi"));
    assert_eq!(parse_map_fourcc("4arm"), Some(*b"4arm"));
    for bad in ["", "85g", "85gii", "85 g", "85\tg", "85g\n", "85g\u{00e9}"] {
        assert_eq!(parse_map_fourcc(bad), None, "bad map {bad:?}");
    }
}

#[test]
fn bot_count_arg_parses_numbers_keywords_deltas_and_brackets() {
    assert_eq!(BotCountArg::parse("0"), Some(BotCountArg::Exact(0)));
    assert_eq!(BotCountArg::parse("3"), Some(BotCountArg::Exact(3)));
    assert_eq!(BotCountArg::parse("<2>"), Some(BotCountArg::Exact(2)));
    assert_eq!(BotCountArg::parse("(4),"), Some(BotCountArg::Exact(4)));
    for kw in ["max", "MAX", "fill", "full", "<max>"] {
        assert_eq!(BotCountArg::parse(kw), Some(BotCountArg::Max), "{kw}");
    }
    for kw in ["clear", "CLEAR", "off", "none", "(off)"] {
        assert_eq!(BotCountArg::parse(kw), Some(BotCountArg::Clear), "{kw}");
    }
    assert_eq!(BotCountArg::parse("+"), Some(BotCountArg::Add(1)));
    assert_eq!(BotCountArg::parse("+1"), Some(BotCountArg::Add(1)));
    assert_eq!(BotCountArg::parse("<+2>"), Some(BotCountArg::Add(2)));
    assert_eq!(BotCountArg::parse("-"), Some(BotCountArg::Sub(1)));
    assert_eq!(BotCountArg::parse("-1"), Some(BotCountArg::Sub(1)));
    assert_eq!(BotCountArg::parse("(-3)"), Some(BotCountArg::Sub(3)));
    for bad in ["", "<>", "++1", "--1", "+-1", "1.5", "hard", "medium"] {
        assert_eq!(BotCountArg::parse(bad), None, "{bad}");
    }
}

fn test_server(room_invite: Option<RoomInviteInfo>, signal: Arc<RoomSignal>) -> Server {
    let mut config =
        Config::parse("data_dir = \".\"\n[game]\nmap = \"85gi\"\n", Path::new("/")).unwrap();
    config.plugins.allow_peer_uploads = false;
    let description = mandrake_session::net::host_description(
        &mandrake_session::Text(b"Myth II Server".to_vec()),
        &mandrake_session::Text::default(),
        0,
    );
    Server {
        config,
        game_dir: PathBuf::from("."),
        description,
        games: 0,
        stop_at_tick: None,
        max_games: None,
        autohost_restart: AUTOHOST_RESTART,
        ownerless: false,
        table: Vec::new(),
        tfl_sync_counter: 0,
        tfl_survivors: Vec::new(),
        last_players: Vec::new(),
        m3_foundation_checksum: 0,
        m3_sync_counter: 0,
        m3_veterans: Vec::new(),
        m3_in_m2_catalog: None,
        metaserver: None,
        spectator: None,
        film_prefix: None,
        room_signal: Some(signal),
        room_invite,
        bot_difficulty: crate::bot::BotDifficulty::Normal,
        bot_fill_max: false,
        trades: Default::default(),
        control: None,
        peer_hash_cache: mandrake_net::plugin_transfer::HostPluginHashCache::default(),
        rotation_index: 0,
    }
}

fn test_join_request(name: &[u8]) -> JoinRequest {
    JoinRequest {
        name: name.to_vec(),
        password: Vec::new(),
        player: PlayerData::new(name, b"Team", [0; 8]),
    }
}

fn spawn_test_lobby(
    room_invite: Option<RoomInviteInfo>,
) -> (
    SocketAddr,
    Arc<RoomSignal>,
    std::thread::JoinHandle<anyhow::Result<Hosted>>,
) {
    let signal = Arc::new(RoomSignal::default());
    let mut server = test_server(room_invite, Arc::clone(&signal));
    let handle = std::thread::spawn(move || {
        server.host_one(
            SocketAddr::from((Ipv4Addr::LOCALHOST, 0)),
            Some(Duration::from_secs(5)),
        )
    });
    let deadline = Instant::now() + Duration::from_secs(2);
    while !signal.ready.load(Ordering::Acquire) {
        assert!(
            Instant::now() < deadline,
            "timed out waiting for test lobby to bind"
        );
        std::thread::sleep(Duration::from_millis(2));
    }
    let port = signal.bound_port.load(Ordering::Acquire);
    (
        SocketAddr::from((Ipv4Addr::LOCALHOST, port)),
        signal,
        handle,
    )
}

fn pump_until_chat(
    endpoints: &mut [&mut Endpoint],
    expected_counts: &[usize],
    clock: Instant,
    settle_wait: Duration,
) -> Vec<Vec<(Vec<u8>, Vec<u8>)>> {
    assert_eq!(endpoints.len(), expected_counts.len());
    let mut seen_description = vec![false; endpoints.len()];
    let mut chats = vec![Vec::new(); endpoints.len()];
    let mut satisfied_at: Option<Instant> = None;
    let deadline = Instant::now() + Duration::from_secs(3);
    while Instant::now() < deadline {
        for (i, ep) in endpoints.iter_mut().enumerate() {
            for ev in ep.poll(clock.elapsed().as_millis() as u64) {
                match ev {
                    Event::Description(_) => seen_description[i] = true,
                    Event::Chat { chat, .. } => {
                        let sender = mandrake_net::player_data::until_nul(&chat.name).to_vec();
                        chats[i].push((sender, chat.text));
                    }
                    _ => {}
                }
            }
        }
        let counts_met = chats
            .iter()
            .zip(expected_counts.iter())
            .all(|(c, &want)| c.len() >= want);
        if seen_description.iter().all(|&s| s) && counts_met {
            let since = *satisfied_at.get_or_insert_with(Instant::now);
            if since.elapsed() >= settle_wait {
                break;
            }
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    chats
}

struct Controller {
    lines: std::io::BufReader<std::net::TcpStream>,
    seen: Vec<serde_json::Value>,
}

impl Controller {
    fn send(&mut self, line: &str) {
        use std::io::Write;
        writeln!(self.lines.get_mut(), "{line}").unwrap();
    }

    /// The next message `wanted` takes, pumping `players` meanwhile.
    fn wait(
        &mut self,
        players: &mut [&mut Endpoint],
        clock: Instant,
        wanted: impl Fn(&serde_json::Value) -> bool,
    ) -> serde_json::Value {
        use std::io::BufRead;
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut line = String::new();
        while Instant::now() < deadline {
            for p in players.iter_mut() {
                p.poll(clock.elapsed().as_millis() as u64);
                p.flush();
            }
            if self.lines.read_line(&mut line).is_ok() && line.ends_with('\n') {
                let value: serde_json::Value = serde_json::from_str(&line).unwrap();
                line.clear();
                self.seen.push(value.clone());
                if wanted(&value) {
                    return value;
                }
            }
        }
        panic!("not told in time; told {:#?}", self.seen);
    }

    fn ask(
        &mut self,
        players: &mut [&mut Endpoint],
        clock: Instant,
        line: &str,
    ) -> serde_json::Value {
        self.send(line);
        self.wait(players, clock, |v| v.get("reply").is_some())
    }
}

#[test]
fn a_controller_owns_the_game() {
    let signal = Arc::new(RoomSignal::default());
    let mut server = test_server(None, Arc::clone(&signal));
    let listener = std::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let control_at = listener.local_addr().unwrap();
    server.control = Some(Control::listen(listener, PathBuf::from(".")).unwrap());
    let handle = std::thread::spawn(move || {
        let hosted = server.host_one(SocketAddr::from((Ipv4Addr::LOCALHOST, 0)), None);
        (hosted, server.control.unwrap().closed)
    });
    while !signal.ready.load(Ordering::Acquire) {
        std::thread::sleep(Duration::from_millis(2));
    }
    let addr = SocketAddr::from((
        Ipv4Addr::LOCALHOST,
        signal.bound_port.load(Ordering::Acquire),
    ));
    let stream = std::net::TcpStream::connect(control_at).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_millis(5)))
        .unwrap();
    let mut c = Controller {
        lines: std::io::BufReader::new(stream),
        seen: Vec::new(),
    };
    let clock = Instant::now();
    let first = c.wait(&mut [], clock, |v| v["event"] == "state");
    assert_eq!(first["phase"], "lobby");
    assert_eq!(first["players"], serde_json::json!([]));

    let mut a = Endpoint::join(addr, test_join_request(b"Alice"), 0).unwrap();
    let state = c.wait(&mut [&mut a], clock, |v| {
        v["players"].as_array().is_some_and(|p| p.len() == 1)
    });
    assert_eq!(state["players"][0]["name"], "Alice");
    assert_eq!(state["players"][0]["ready"], false);
    let id = state["players"][0]["id"].as_u64().unwrap();

    let deadline = Instant::now() + Duration::from_secs(5);
    while !a
        .joiner_mut()
        .chat(mandrake_net::lobby::ChatTo::Player(0), b"a whisper")
    {
        assert!(Instant::now() < deadline, "Alice isn't in the lobby");
        a.poll(clock.elapsed().as_millis() as u64);
        std::thread::sleep(Duration::from_millis(2));
    }
    a.joiner_mut()
        .chat(mandrake_net::lobby::ChatTo::All, b".skip");
    let said = c.wait(&mut [&mut a], clock, |v| v["event"] == "chat");
    assert_eq!(said["text"], ".skip", "whispers aren't passed on");
    assert_eq!(said["player"], id);

    let r = c.ask(&mut [&mut a], clock, r#"{"cmd":"start","id":7}"#);
    assert_eq!(r["reply"], 7);
    assert_eq!(r["ok"], false, "a player isn't ready");
    let r = c.ask(&mut [&mut a], clock, r#"{"cmd":"game","map":"none"}"#);
    assert_eq!(r["ok"], false, "the map isn't there");
    let r = c.ask(&mut [&mut a], clock, r#"{"cmd":"dance"}"#);
    assert_eq!(r["ok"], false);
    let r = c.ask(&mut [&mut a], clock, r#"{"cmd":"end"}"#);
    assert_eq!(r["ok"], false, "no game runs");

    let r = c.ask(&mut [&mut a], clock, r#"{"cmd":"lock","locked":true}"#);
    assert_eq!(r["ok"], true);
    c.wait(&mut [&mut a], clock, |v| v["locked"] == true);
    c.ask(
        &mut [&mut a],
        clock,
        r#"{"cmd":"password","password":"secret"}"#,
    );
    c.wait(&mut [&mut a], clock, |v| v["password"] == true);
    let r = c.ask(
        &mut [&mut a],
        clock,
        &format!(r#"{{"cmd":"boot","player":{id}}}"#),
    );
    assert_eq!(r["ok"], true);
    c.wait(&mut [&mut a], clock, |v| {
        v["players"].as_array().is_some_and(Vec::is_empty)
    });
    let r = c.ask(&mut [], clock, r#"{"cmd":"close"}"#);
    assert_eq!(r["ok"], true);
    let (hosted, closed) = handle.join().unwrap();
    assert!(hosted.is_ok() && closed);
}

#[test]
fn controller_game_command_reconciles_existing_bots() {
    use mandrake_tag::header::{SBEntryTag, SBMonoHeader, SBTagHeader, encode_c_string};
    use mandrake_tag::tag_files::TYPE_PATCH;
    use mandrake_tag::tagset::TYPE_FOUNDATION;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn synth_mesh(teams: usize) -> Vec<u8> {
        let header = 1024usize;
        let mut data = vec![0u8; header + teams * 32];
        data[0x4c..0x50].copy_from_slice(&0x0010_0001u32.to_be_bytes());
        data[36..40].copy_from_slice(&(teams as u32).to_be_bytes());
        for t in 0..teams {
            let p = header + t * 32;
            data[p..p + 2].copy_from_slice(&3i16.to_be_bytes());
            data[p + 4..p + 8].copy_from_slice(b"unit");
            data[p + 8..p + 10].copy_from_slice(&(t as i16).to_be_bytes());
            data[p + 10..p + 12].copy_from_slice(&1u16.to_be_bytes());
        }
        data
    }

    fn write_archive(
        path: &Path,
        file_type: i16,
        version: u16,
        name: &str,
        checksum: u32,
        meshes: &[([u8; 4], &str, Vec<u8>)],
    ) {
        let count = meshes.len() as u16;
        let header = SBMonoHeader {
            r#type: file_type,
            version,
            name: encode_c_string(name),
            description: encode_c_string(""),
            entry_tag_count: count,
            tag_list_count: count,
            checksum: checksum.to_be_bytes(),
            flags: 1,
            size: 0,
            header_checksum: [0; 4],
            padding: [0; 4],
            signature: SBMonoHeader::SIG_MTH2,
        };
        let mut out = Vec::new();
        header.write(&mut out).unwrap();
        for (id, title, _) in meshes {
            let mut display_name = [0u8; 32];
            display_name[..title.len()].copy_from_slice(title.as_bytes());
            SBEntryTag {
                tag_id: FourCC(*id),
                reserved1: [0; 12],
                internal_name: encode_c_string(title),
                display_name,
                description: [0; 32],
            }
            .write(&mut out)
            .unwrap();
        }
        let mut offset =
            SBMonoHeader::SIZE + meshes.len() * SBEntryTag::SIZE + meshes.len() * SBTagHeader::SIZE;
        for (id, title, data) in meshes {
            SBTagHeader {
                identifier: 0,
                flags: 0,
                tag_type_idx: file_type as i8,
                name: encode_c_string(title),
                tag_type: FourCC(*b"mesh"),
                tag_id: FourCC(*id),
                tag_data_offset: offset as i32,
                tag_data_size: data.len() as i32,
                user_data: 0,
                version: 1,
                destination: 0,
                owner_index: 0,
                signature: SBTagHeader::SIGNATURE,
            }
            .write(&mut out)
            .unwrap();
            offset += data.len();
        }
        for (_, _, data) in meshes {
            out.extend_from_slice(data);
        }
        std::fs::write(path, out).unwrap();
    }

    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!(
        "mandrake-control-game-bots-{}-{stamp}",
        std::process::id()
    ));
    let tags_dir = dir.join("tags");
    let plugins_dir = dir.join("plugins");
    let films_dir = dir.join("films");
    std::fs::create_dir_all(&tags_dir).unwrap();
    std::fs::create_dir_all(&plugins_dir).unwrap();

    let meshes = vec![
        (*b"4arm", "Four Armies", synth_mesh(4)),
        (*b"2arm", "Two Armies", synth_mesh(2)),
    ];
    write_archive(
        &tags_dir.join("small install"),
        TYPE_FOUNDATION,
        0,
        "small install",
        0x1122_3344,
        &meshes,
    );
    for (version, patch_name, csum) in [
        (2u16, "Patch 1.2", 0x2200_0002u32),
        (3u16, "Patch 1.3", 0x2200_0003u32),
        (4u16, "Patch 1.4", 0x2200_0004u32),
        (5u16, "Patch 1.5", 0x2200_0005u32),
    ] {
        write_archive(
            &plugins_dir.join(patch_name),
            TYPE_PATCH,
            version,
            patch_name,
            csum,
            &[],
        );
    }

    let cfg = Config::parse(
        &format!(
            "data_dir = {:?}\nfilms_dir = {:?}\nname = \"Dedicated\"\n[game]\n\
             map = \"4arm\"\ngame_type = 0\nmax_players = 16\ntime_limit_minutes = 5\n",
            dir.display(),
            films_dir.display()
        ),
        Path::new("/"),
    )
    .unwrap();
    let signal = Arc::new(RoomSignal::default());
    let mut server = Server::new(cfg).unwrap();
    server.room_signal = Some(Arc::clone(&signal));
    let listener = std::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let control_at = listener.local_addr().unwrap();
    server.control = Some(Control::listen(listener, dir.clone()).unwrap());
    let handle = std::thread::spawn(move || {
        let hosted = server.host_one(SocketAddr::from((Ipv4Addr::LOCALHOST, 0)), None);
        (hosted, server.control.unwrap().closed)
    });
    while !signal.ready.load(Ordering::Acquire) {
        std::thread::sleep(Duration::from_millis(2));
    }
    let addr = SocketAddr::from((
        Ipv4Addr::LOCALHOST,
        signal.bound_port.load(Ordering::Acquire),
    ));
    let stream = std::net::TcpStream::connect(control_at).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_millis(5)))
        .unwrap();
    let mut c = Controller {
        lines: std::io::BufReader::new(stream),
        seen: Vec::new(),
    };
    let clock = Instant::now();
    c.wait(&mut [], clock, |v| v["event"] == "state");

    let mut alice = Endpoint::join(addr, test_join_request(b"Alice"), 0).unwrap();
    let state = c.wait(&mut [&mut alice], clock, |v| {
        v["players"].as_array().is_some_and(|p| p.len() == 1)
    });
    let alice_id = state["players"][0]["id"].as_u64().unwrap();

    let bot_count = |v: &serde_json::Value| -> Option<usize> {
        v["players"].as_array().map(|players| {
            players
                .iter()
                .filter(|p| p["bot"].as_bool() == Some(true))
                .count()
        })
    };

    let r = c.ask(
        &mut [&mut alice],
        clock,
        &format!(r#"{{"cmd":"bots","player":{alice_id},"arg":"3"}}"#),
    );
    assert_eq!(r["ok"], true);
    c.wait(&mut [&mut alice], clock, |v| bot_count(v) == Some(3));

    let r = c.ask(&mut [&mut alice], clock, r#"{"cmd":"game","map":"2arm"}"#);
    assert_eq!(r["ok"], true);
    c.wait(&mut [&mut alice], clock, |v| {
        v["game"]["map"] == "2arm" && bot_count(v) == Some(1)
    });

    let r = c.ask(
        &mut [&mut alice],
        clock,
        r#"{"cmd":"game","cooperative":true}"#,
    );
    assert_eq!(r["ok"], true);
    c.wait(&mut [&mut alice], clock, |v| {
        v["game"]["cooperative"] == true && bot_count(v) == Some(0)
    });

    let r = c.ask(&mut [&mut alice], clock, r#"{"cmd":"close"}"#);
    assert_eq!(r["ok"], true);
    alice.leave();
    let (hosted, closed) = handle.join().unwrap();
    assert!(hosted.is_ok() && closed);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn close_skips_postgame_and_exits_controller_postgame_immediately() {
    assert!(!should_skip_postgame_for_close(false, false, false));
    assert!(should_skip_postgame_for_close(true, false, false));
    assert!(should_skip_postgame_for_close(false, true, false));
    assert!(should_skip_postgame_for_close(false, false, true));

    struct UnusedPostgame;
    impl Postgame for UnusedPostgame {
        fn poll(&mut self) -> Vec<HostEvent> {
            unreachable!("closed controller must not poll postgame")
        }
        fn endpoint(&self) -> &Endpoint {
            unreachable!("closed controller must not touch endpoint")
        }
        fn endpoint_mut(&mut self) -> &mut Endpoint {
            unreachable!("closed controller must not touch endpoint")
        }
    }

    let listener = std::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let mut control = Control::listen(listener, PathBuf::from(".")).unwrap();
    control.closed = true;
    let mut owner = Owner::default();
    let mut post = UnusedPostgame;
    assert!(!postgame_with_controller(
        &mut post,
        &mut control,
        &mut owner,
        1,
        false,
    ));
}

#[test]
fn lobby_joiner_receives_room_invite_chat_when_configured() {
    let invite = RoomInviteInfo {
        room: "dwarves42".to_owned(),
        public_host: Some("play.example.com".to_owned()),
    };
    let expected = b"Room \"dwarves42\" - invite friends: https://play.example.com/join/dwarves42";
    let expected_lines = vec![
        (crate::owner::SERVER_NAME.to_vec(), expected.to_vec()),
        (
            crate::owner::SERVER_NAME.to_vec(),
            BOT_WELCOME_CHAT.as_bytes().to_vec(),
        ),
    ];
    let (addr, signal, handle) = spawn_test_lobby(Some(invite));
    let clock = Instant::now();

    let mut alric = Endpoint::join(addr, test_join_request(b"Alric"), 0).unwrap();
    let chats_1 = pump_until_chat(&mut [&mut alric], &[2], clock, Duration::from_millis(40));
    assert_eq!(chats_1[0], expected_lines);

    let mut balin = Endpoint::join(addr, test_join_request(b"Balin"), 0).unwrap();
    let chats_2 = pump_until_chat(
        &mut [&mut alric, &mut balin],
        &[0, 2],
        clock,
        Duration::from_millis(80),
    );
    assert!(
        chats_2[0].is_empty(),
        "existing player should not receive duplicate welcome chat when another player joins"
    );
    assert_eq!(chats_2[1], expected_lines);

    signal.stop.store(true, Ordering::Release);
    alric.leave();
    balin.leave();
    assert!(handle.join().unwrap().is_ok());
}

#[test]
fn lobby_joiner_receives_fallback_invite_without_public_host() {
    let invite = RoomInviteInfo {
        room: "thrall-7319".to_owned(),
        public_host: None,
    };
    let expected = b"Room \"thrall-7319\" - share room code \"thrall-7319\" (/join/thrall-7319)";
    let (addr, signal, handle) = spawn_test_lobby(Some(invite));
    let clock = Instant::now();

    let mut alric = Endpoint::join(addr, test_join_request(b"Alric"), 0).unwrap();
    let chats = pump_until_chat(&mut [&mut alric], &[2], clock, Duration::from_millis(40));
    assert_eq!(
        chats[0],
        vec![
            (crate::owner::SERVER_NAME.to_vec(), expected.to_vec()),
            (
                crate::owner::SERVER_NAME.to_vec(),
                BOT_WELCOME_CHAT.as_bytes().to_vec(),
            ),
        ]
    );

    signal.stop.store(true, Ordering::Release);
    alric.leave();
    assert!(handle.join().unwrap().is_ok());
}

#[test]
fn lobby_joiner_receives_no_room_invite_in_single_room_mode() {
    let (addr, signal, handle) = spawn_test_lobby(None);
    let clock = Instant::now();

    let mut alric = Endpoint::join(addr, test_join_request(b"Alric"), 0).unwrap();
    let chats = pump_until_chat(&mut [&mut alric], &[1], clock, Duration::from_millis(120));
    assert_eq!(
        chats[0],
        vec![(
            crate::owner::SERVER_NAME.to_vec(),
            BOT_WELCOME_CHAT.as_bytes().to_vec(),
        )],
        "single-room Myth II mode must send only BOT_WELCOME_CHAT without a room invite"
    );

    signal.stop.store(true, Ordering::Release);
    alric.leave();
    assert!(handle.join().unwrap().is_ok());
}

#[test]
fn non_myth2_lobbies_and_bot_seats_do_not_receive_bot_welcome_chat() {
    fn collect_for_kind(
        kind_toml: &str,
        kind: GameKind,
        room_invite: Option<RoomInviteInfo>,
        expected_count: usize,
    ) -> Vec<(Vec<u8>, Vec<u8>)> {
        let signal = Arc::new(RoomSignal::default());
        let mut server = test_server(room_invite, Arc::clone(&signal));
        let mut cfg = Config::parse(
            &format!("game_kind = {kind_toml:?}\ndata_dir = \".\"\n"),
            Path::new("/"),
        )
        .unwrap();
        cfg.plugins.allow_peer_uploads = false;
        server.description = cfg.description().unwrap();
        server.config = cfg;
        let handle = std::thread::spawn(move || {
            server.host_one(
                SocketAddr::from((Ipv4Addr::LOCALHOST, 0)),
                Some(Duration::from_secs(5)),
            )
        });
        let deadline = Instant::now() + Duration::from_secs(2);
        while !signal.ready.load(Ordering::Acquire) {
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(2));
        }
        let addr = SocketAddr::from((
            Ipv4Addr::LOCALHOST,
            signal.bound_port.load(Ordering::Acquire),
        ));
        let clock = Instant::now();
        let mut req = test_join_request(b"Joiner");
        match kind {
            GameKind::Tfl => {
                req.player.version = mandrake_net::player_data::TFL_PLAYER_VERSION;
                req.player.build = mandrake_net::player_data::TFL_BUILD_NUMBER;
            }
            GameKind::Myth3 => {
                req.player.version = mandrake_net::player_data::M3_PLAYER_VERSION;
                req.player.build = mandrake_net::player_data::M3_BUILD_NUMBER;
            }
            GameKind::Myth2 => {}
        }
        let mut joiner = Endpoint::join_as(kind, addr, req, 0).unwrap();
        let mut chats = pump_until_chat(
            &mut [&mut joiner],
            &[expected_count],
            clock,
            Duration::from_millis(120),
        );
        signal.stop.store(true, Ordering::Release);
        joiner.leave();
        assert!(handle.join().unwrap().is_ok());
        chats.remove(0)
    }

    assert_eq!(
        collect_for_kind("tfl", GameKind::Tfl, None, 1),
        vec![(
            crate::owner::SERVER_NAME.to_vec(),
            BOT_WELCOME_CHAT.as_bytes().to_vec(),
        )],
        "TFL lobby must send BOT_WELCOME_CHAT"
    );
    let m3_invite = RoomInviteInfo {
        room: "wolfage".to_owned(),
        public_host: Some("play.example.com".to_owned()),
    };
    assert_eq!(
        collect_for_kind("myth3", GameKind::Myth3, Some(m3_invite), 2),
        vec![
            (
                crate::owner::SERVER_NAME.to_vec(),
                b"Room \"wolfage\" - invite friends: https://play.example.com/join/wolfage"
                    .to_vec(),
            ),
            (
                crate::owner::SERVER_NAME.to_vec(),
                BOT_WELCOME_CHAT.as_bytes().to_vec(),
            ),
        ],
        "Myth III lobby must send room invite followed by BOT_WELCOME_CHAT"
    );

    let signal = Arc::new(RoomSignal::default());
    let server = test_server(
        Some(RoomInviteInfo {
            room: "botcheck".to_owned(),
            public_host: Some("play.example.com".to_owned()),
        }),
        signal,
    );
    let mut server_player = PlayerData::new(b"Server", b"Server", [0; 8]);
    server_player.field_22 = mandrake_net::ours::SERVER_MARK;
    let mut host = mandrake_net::endpoint::Host::new(
        HostOptions {
            player: JoinRequest {
                name: b"Server".to_vec(),
                password: Vec::new(),
                player: server_player,
            },
            password: Vec::new(),
            description: server.description.clone(),
        },
        0xa635,
        0,
    );
    let _ = host.poll(0);
    host.set_bot_evict_cap(Some(4));
    let bot_id = host.add_bot(BOT_NAMES[0], BOT_COLORS[0], 10).unwrap();
    assert!(host.is_bot(bot_id));
    let bot_events = host.take_events();
    assert!(
        bot_events
            .iter()
            .any(|e| matches!(e, HostEvent::Joined { id, .. } if *id == bot_id)),
        "add_bot emits HostEvent::Joined for the virtual bot seat"
    );
    for e in bot_events {
        if let HostEvent::Joined { id, .. } = e {
            server.send_lobby_welcome(&mut host, id);
        }
    }
    let host_local_events = host.poll(20);
    assert!(
        !host_local_events
            .iter()
            .any(|ev| matches!(ev, Event::Chat { .. })),
        "bot seats must never be whispered room_invite or BOT_WELCOME_CHAT: {host_local_events:?}"
    );
}

#[test]
fn lobby_suppresses_default_downloads_hint_unless_enabled_or_custom_url() {
    fn collect_downloads(config_toml: &str) -> Vec<Vec<u8>> {
        let signal = Arc::new(RoomSignal::default());
        let mut server = test_server(None, Arc::clone(&signal));
        server.config = Config::parse(config_toml, Path::new("/")).unwrap();
        server.config.plugins.allow_peer_uploads = false;
        let handle = std::thread::spawn(move || {
            server.host_one(
                SocketAddr::from((Ipv4Addr::LOCALHOST, 0)),
                Some(Duration::from_secs(5)),
            )
        });
        let deadline = Instant::now() + Duration::from_secs(2);
        while !signal.ready.load(Ordering::Acquire) {
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(2));
        }
        let addr = SocketAddr::from((
            Ipv4Addr::LOCALHOST,
            signal.bound_port.load(Ordering::Acquire),
        ));
        let clock = Instant::now();
        let mut joiner = Endpoint::join(addr, test_join_request(b"Alric"), 0).unwrap();
        let mut downloads = Vec::new();
        let mut owned_at: Option<Instant> = None;
        let wait_deadline = Instant::now() + Duration::from_secs(3);
        while Instant::now() < wait_deadline {
            for ev in joiner.poll(clock.elapsed().as_millis() as u64) {
                match ev {
                    Event::Owner => {
                        owned_at.get_or_insert_with(Instant::now);
                    }
                    Event::Downloads(url) => downloads.push(url),
                    _ => {}
                }
            }
            if owned_at
                .is_some_and(|t| !downloads.is_empty() || t.elapsed() >= Duration::from_millis(80))
            {
                break;
            }
            std::thread::sleep(Duration::from_millis(4));
        }
        signal.stop.store(true, Ordering::Release);
        joiner.leave();
        assert!(handle.join().unwrap().is_ok());
        downloads
    }

    assert!(
        collect_downloads("data_dir = \".\"\n[game]\nmap = \"85gi\"\n").is_empty(),
        "default allow_downloads=false must not advertise DEFAULT_DOWNLOAD_URL"
    );
    assert_eq!(
        collect_downloads(
            "data_dir = \".\"\n[game]\nmap = \"85gi\"\n[plugins]\nallow_downloads = true\n"
        ),
        vec![crate::config::DEFAULT_DOWNLOAD_URL.as_bytes().to_vec()]
    );
    assert_eq!(
        collect_downloads(
            "data_dir = \".\"\ndownload_url = \"https://cdn.example.com/plugins/\"\n[game]\nmap = \"85gi\"\n"
        ),
        vec![b"https://cdn.example.com/plugins/".to_vec()]
    );
}

#[test]
fn server_new_auto_attaches_default_maps_plugin_when_map_is_in_default_maps() {
    use mandrake_net::game_description::Plugin;
    use mandrake_tag::header::{SBEntryTag, SBMonoHeader, SBTagHeader, encode_c_string};
    use mandrake_tag::tag_files::{TYPE_PATCH, TYPE_PLUGIN};
    use mandrake_tag::tagset::TYPE_FOUNDATION;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn write_synth_archive(
        path: &Path,
        file_type: i16,
        version: u16,
        name: &str,
        description: &str,
        checksum: u32,
        mesh: Option<(&[u8; 4], &str)>,
    ) {
        let entry_count = u16::from(mesh.is_some());
        let header = SBMonoHeader {
            r#type: file_type,
            version,
            name: encode_c_string(name),
            description: encode_c_string(description),
            entry_tag_count: entry_count,
            tag_list_count: entry_count,
            checksum: checksum.to_be_bytes(),
            flags: 1,
            size: 0,
            header_checksum: [0; 4],
            padding: [0; 4],
            signature: SBMonoHeader::SIG_MTH2,
        };
        let mut out = Vec::new();
        header.write(&mut out).unwrap();
        if let Some((id, title)) = mesh {
            let mut display_name = [0u8; 32];
            display_name[..title.len()].copy_from_slice(title.as_bytes());
            SBEntryTag {
                tag_id: FourCC(*id),
                reserved1: [0; 12],
                internal_name: encode_c_string(title),
                display_name,
                description: [0; 32],
            }
            .write(&mut out)
            .unwrap();
            let mut mesh_bytes = vec![0u8; 0x400];
            mesh_bytes[0x4c..0x50].copy_from_slice(&0x0010_0001u32.to_be_bytes());
            let offset = SBMonoHeader::SIZE + SBEntryTag::SIZE + SBTagHeader::SIZE;
            SBTagHeader {
                identifier: 0,
                flags: 0,
                tag_type_idx: file_type as i8,
                name: encode_c_string(title),
                tag_type: FourCC(*b"mesh"),
                tag_id: FourCC(*id),
                tag_data_offset: offset as i32,
                tag_data_size: mesh_bytes.len() as i32,
                user_data: 0,
                version: 1,
                destination: 0,
                owner_index: 0,
                signature: SBTagHeader::SIGNATURE,
            }
            .write(&mut out)
            .unwrap();
            out.extend_from_slice(&mesh_bytes);
        }
        std::fs::write(path, out).unwrap();
    }

    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!(
        "mandrake-server-default-maps-{}-{stamp}",
        std::process::id()
    ));
    let tags_dir = dir.join("tags");
    let plugins_dir = dir.join("plugins");
    let films_dir = dir.join("films");
    std::fs::create_dir_all(&tags_dir).unwrap();
    std::fs::create_dir_all(&plugins_dir).unwrap();

    write_synth_archive(
        &tags_dir.join("small install"),
        TYPE_FOUNDATION,
        0,
        "small install",
        "",
        0x1122_3344,
        Some((b"85gi", "Gimble in the Wabe")),
    );
    for (version, patch_name, csum) in [
        (2u16, "Patch 1.2", 0x2200_0002u32),
        (3u16, "Patch 1.3", 0x2200_0003u32),
        (4u16, "Patch 1.4", 0x2200_0004u32),
        (5u16, "Patch 1.5", 0x2200_0005u32),
    ] {
        write_synth_archive(
            &plugins_dir.join(patch_name),
            TYPE_PATCH,
            version,
            patch_name,
            "",
            csum,
            None,
        );
    }
    let default_maps_checksum: u32 = 0x3377_99bb;
    let default_maps_url = "www.projectmagma.net";
    write_synth_archive(
        &plugins_dir.join(mandrake_session::catalog::DEFAULT_MAPS),
        TYPE_PLUGIN,
        0,
        mandrake_session::catalog::DEFAULT_MAPS,
        default_maps_url,
        default_maps_checksum,
        Some((b"50gu", "Going to Town")),
    );

    let stock_cfg = Config::parse(
        &format!(
            "data_dir = {:?}\nfilms_dir = {:?}\nname = \"Dedicated\"\n[game]\nmap = \"85gi\"\n",
            dir.display(),
            films_dir.display()
        ),
        Path::new("/"),
    )
    .unwrap();
    let stock_server = Server::new(stock_cfg).expect("stock map server");
    assert_eq!(stock_server.description.parameters.mesh, *b"85gi");
    assert_eq!(stock_server.description.map_name, b"Gimble in the Wabe");
    assert_eq!(stock_server.description.plugins.0.len(), 1);

    let default_cfg = Config::parse(
        &format!(
            "data_dir = {:?}\nfilms_dir = {:?}\nname = \"Dedicated\"\n[game]\nmap = \"50gu\"\n",
            dir.display(),
            films_dir.display()
        ),
        Path::new("/"),
    )
    .unwrap();
    let default_server = Server::new(default_cfg).expect("Patch 1.8.5 Maps server");
    assert_eq!(default_server.description.parameters.mesh, *b"50gu");
    assert_eq!(default_server.description.map_name, b"Going to Town");
    assert_eq!(default_server.description.parameters.plugin_count, 2);
    assert!(default_server.description.plugins.0.contains(&Plugin {
        checksum: default_maps_checksum,
        name: mandrake_session::catalog::DEFAULT_MAPS.as_bytes().to_vec(),
        url: default_maps_url.as_bytes().to_vec(),
    }));

    let _ = std::fs::remove_dir_all(&dir);
}

fn setup_veteran_test_lobby(
    kind: GameKind,
    cooperative: bool,
    player_names: &[&[u8]],
) -> (Server, Endpoint, Vec<Endpoint>) {
    let kind_line = match kind {
        GameKind::Myth2 => "game_kind = \"myth2\"",
        GameKind::Tfl => "game_kind = \"tfl\"",
        GameKind::Myth3 => "game_kind = \"myth3\"",
    };
    let map_line = if kind == GameKind::Myth2 {
        "map = \"85gi\""
    } else {
        ""
    };
    let config = Config::parse(
        &format!(
            "{kind_line}\ndata_dir = \".\"\n[game]\n{map_line}\ncooperative = {cooperative}\nveterans = true\n"
        ),
        Path::new("/"),
    )
    .unwrap();
    let description = config.description().unwrap();
    let server = Server {
        config,
        game_dir: PathBuf::from("."),
        description,
        games: 0,
        stop_at_tick: None,
        max_games: None,
        autohost_restart: AUTOHOST_RESTART,
        ownerless: false,
        table: Vec::new(),
        tfl_sync_counter: 0,
        tfl_survivors: Vec::new(),
        last_players: Vec::new(),
        m3_foundation_checksum: 0,
        m3_sync_counter: 0,
        m3_veterans: Vec::new(),
        m3_in_m2_catalog: None,
        metaserver: None,
        spectator: None,
        film_prefix: None,
        room_signal: None,
        room_invite: None,
        bot_difficulty: crate::bot::BotDifficulty::Normal,
        bot_fill_max: false,
        trades: Default::default(),
        control: None,
        peer_hash_cache: mandrake_net::plugin_transfer::HostPluginHashCache::default(),
        rotation_index: 0,
    };
    let mode = HostMode::LAN.with_kind(kind);
    let mut host_ep = Endpoint::host_at_with_mode(
        SocketAddr::from((Ipv4Addr::LOCALHOST, 0)),
        server.options(),
        mode,
        0,
    )
    .unwrap();
    let addr = host_ep.listen_addr().unwrap();
    let mut peers = Vec::new();
    for &name in player_names {
        let mut req = test_join_request(name);
        if kind == GameKind::Myth3 {
            req.player.version = mandrake_net::player_data::M3_PLAYER_VERSION;
            req.player.build = mandrake_net::player_data::M3_BUILD_NUMBER;
        }
        let peer = Endpoint::join_as(kind, addr, req, 0).unwrap();
        peers.push(peer);
    }
    let deadline = Instant::now() + Duration::from_secs(3);
    let expected_players = player_names.len() + 1;
    while host_ep.as_host().unwrap().topology().joined().count() < expected_players
        || peers.iter().any(|p| p.joiner().local_id().is_none())
    {
        assert!(Instant::now() < deadline, "timed out joining test lobby");
        let _ = host_ep.poll(0);
        for p in &mut peers {
            let _ = p.poll(0);
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    (server, host_ep, peers)
}

fn pump_start_and_collect_vets(
    host_ep: &mut Endpoint,
    peers: &mut [Endpoint],
) -> (Vec<u32>, Vec<Option<Vec<u8>>>) {
    let mut started = vec![false; peers.len()];
    let mut received_vets: Vec<Option<Vec<u8>>> = vec![None; peers.len()];
    let deadline = Instant::now() + Duration::from_secs(3);
    while started.iter().any(|s| !*s) {
        assert!(Instant::now() < deadline, "timed out waiting for start");
        let _ = host_ep.poll(100);
        for (i, p) in peers.iter_mut().enumerate() {
            for ev in p.poll(100) {
                match ev {
                    Event::Vets(v) => received_vets[i] = Some(v),
                    Event::Configuration {
                        code: code::START, ..
                    } => started[i] = true,
                    _ => {}
                }
            }
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    let options = peers
        .iter()
        .map(|p| p.joiner().description().unwrap().parameters.options)
        .collect();
    (options, received_vets)
}

#[test]
fn non_coop_myth2_rematch_same_roster_keeps_carried_veterans() {
    let (mut server, mut host_ep, mut peers) =
        setup_veteran_test_lobby(GameKind::Myth2, false, &[b"PlayerOne", b"PlayerTwo"]);
    server.record_last_players(&host_ep);
    let vets = vec![0x11, 0x22, 0x33, 0x44];
    {
        let host = host_ep.as_host_mut().unwrap();
        server.prepare_start_veterans(host, &Some(vets.clone()));
        host.start(100);
    }
    let (peer_options, peer_vets) = pump_start_and_collect_vets(&mut host_ep, &mut peers);
    for opts in peer_options {
        assert_ne!(
            opts & CARRY_VETERANS,
            0,
            "same-roster non-coop rematch should keep CARRY_VETERANS"
        );
    }
    assert_eq!(
        host_ep.as_host().unwrap().lobby().kept_vets(),
        Some(vets.as_slice())
    );
    assert!(
        peer_vets.iter().all(Option::is_none),
        "non-coop rematch does not broadcast Body::Vets"
    );
}

#[test]
fn non_coop_myth2_rematch_after_join_clears_carried_veterans() {
    let (mut server, mut host_ep, mut peers) =
        setup_veteran_test_lobby(GameKind::Myth2, false, &[b"PlayerOne", b"PlayerTwo"]);
    server.record_last_players(&host_ep);

    let addr = host_ep.listen_addr().unwrap();
    peers.push(
        Endpoint::join_as(GameKind::Myth2, addr, test_join_request(b"PlayerThree"), 0).unwrap(),
    );
    let deadline = Instant::now() + Duration::from_secs(3);
    while host_ep.as_host().unwrap().topology().joined().count() < 4 {
        assert!(Instant::now() < deadline, "timed out joining PlayerThree");
        let _ = host_ep.poll(0);
        for p in &mut peers {
            let _ = p.poll(0);
        }
        std::thread::sleep(Duration::from_millis(2));
    }

    let vets = vec![0x11, 0x22, 0x33, 0x44];
    {
        let host = host_ep.as_host_mut().unwrap();
        server.prepare_start_veterans(host, &Some(vets));
        host.start(100);
    }
    let (peer_options, peer_vets) = pump_start_and_collect_vets(&mut host_ep, &mut peers);
    for opts in peer_options {
        assert_eq!(
            opts & CARRY_VETERANS,
            0,
            "non-coop rematch after player join must clear CARRY_VETERANS"
        );
    }
    assert_eq!(host_ep.as_host().unwrap().lobby().kept_vets(), None);
    assert!(peer_vets.iter().all(Option::is_none));
}

#[test]
fn non_coop_myth2_rematch_after_leave_clears_carried_veterans() {
    let (mut server, mut host_ep, mut peers) =
        setup_veteran_test_lobby(GameKind::Myth2, false, &[b"PlayerOne", b"PlayerTwo"]);
    server.record_last_players(&host_ep);

    let leaving = peers.pop().unwrap();
    let leaving_id = leaving.joiner().local_id().unwrap();
    host_ep.as_host_mut().unwrap().kick(leaving_id);
    let _ = host_ep.poll(0);

    let vets = vec![0x11, 0x22, 0x33, 0x44];
    {
        let host = host_ep.as_host_mut().unwrap();
        server.prepare_start_veterans(host, &Some(vets));
        host.start(100);
    }
    let (peer_options, peer_vets) = pump_start_and_collect_vets(&mut host_ep, &mut peers);
    for opts in peer_options {
        assert_eq!(
            opts & CARRY_VETERANS,
            0,
            "non-coop rematch after player leave must clear CARRY_VETERANS"
        );
    }
    assert_eq!(host_ep.as_host().unwrap().lobby().kept_vets(), None);
    assert!(peer_vets.iter().all(Option::is_none));
}

#[test]
fn coop_myth2_rematch_after_join_still_broadcasts_vets() {
    let (mut server, mut host_ep, mut peers) =
        setup_veteran_test_lobby(GameKind::Myth2, true, &[b"PlayerOne"]);
    server.record_last_players(&host_ep);

    let addr = host_ep.listen_addr().unwrap();
    peers.push(
        Endpoint::join_as(GameKind::Myth2, addr, test_join_request(b"PlayerTwo"), 0).unwrap(),
    );
    let deadline = Instant::now() + Duration::from_secs(3);
    while host_ep.as_host().unwrap().topology().joined().count() < 3 {
        assert!(Instant::now() < deadline, "timed out joining PlayerTwo");
        let _ = host_ep.poll(0);
        for p in &mut peers {
            let _ = p.poll(0);
        }
        std::thread::sleep(Duration::from_millis(2));
    }

    let vets = vec![0xaa, 0xbb, 0xcc, 0xdd];
    {
        let host = host_ep.as_host_mut().unwrap();
        server.prepare_start_veterans(host, &Some(vets.clone()));
        host.start(100);
    }
    let (peer_options, peer_vets) = pump_start_and_collect_vets(&mut host_ep, &mut peers);
    for opts in peer_options {
        assert_ne!(
            opts & CARRY_VETERANS,
            0,
            "co-op rematch must keep CARRY_VETERANS across roster changes"
        );
    }
    assert_eq!(
        host_ep.as_host().unwrap().lobby().kept_vets(),
        Some(vets.as_slice())
    );
    assert_eq!(peer_vets, vec![Some(vets.clone()), Some(vets)]);
}

#[test]
fn non_coop_myth3_rematch_after_join_clears_carried_veterans() {
    let (mut server, mut host_ep, mut peers) =
        setup_veteran_test_lobby(GameKind::Myth3, false, &[b"PlayerOne", b"PlayerTwo"]);
    server.record_last_players(&host_ep);

    let addr = host_ep.listen_addr().unwrap();
    let mut req = test_join_request(b"PlayerThree");
    req.player.version = mandrake_net::player_data::M3_PLAYER_VERSION;
    req.player.build = mandrake_net::player_data::M3_BUILD_NUMBER;
    peers.push(Endpoint::join_as(GameKind::Myth3, addr, req, 0).unwrap());
    let deadline = Instant::now() + Duration::from_secs(3);
    while host_ep.as_host().unwrap().topology().joined().count() < 4 {
        assert!(Instant::now() < deadline, "timed out joining PlayerThree");
        let _ = host_ep.poll(0);
        for p in &mut peers {
            let _ = p.poll(0);
        }
        std::thread::sleep(Duration::from_millis(2));
    }

    let vets = vec![0x11, 0x22, 0x33, 0x44];
    {
        let host = host_ep.as_host_mut().unwrap();
        server.prepare_start_veterans(host, &Some(vets));
        host.start(100);
    }
    let (peer_options, peer_vets) = pump_start_and_collect_vets(&mut host_ep, &mut peers);
    for opts in peer_options {
        assert_eq!(
            opts & CARRY_VETERANS,
            0,
            "Myth III non-coop rematch after player join must clear CARRY_VETERANS"
        );
    }
    assert_eq!(host_ep.as_host().unwrap().lobby().kept_vets(), None);
    assert!(peer_vets.iter().all(Option::is_none));
}

#[test]
fn rotation_advancement_switches_between_mod_plugins_and_vanilla() {
    use mandrake_tag::header::{SBEntryTag, SBMonoHeader, SBTagHeader, encode_c_string};
    use mandrake_tag::tag_files::{TYPE_PATCH, TYPE_PLUGIN};
    use mandrake_tag::tagset::TYPE_FOUNDATION;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn write_synth_archive(
        path: &Path,
        file_type: i16,
        version: u16,
        name: &str,
        checksum: u32,
        mesh: Option<(&[u8; 4], &str)>,
    ) {
        let entry_count = u16::from(mesh.is_some());
        let header = SBMonoHeader {
            r#type: file_type,
            version,
            name: encode_c_string(name),
            description: [0; 64],
            entry_tag_count: entry_count,
            tag_list_count: entry_count,
            checksum: checksum.to_be_bytes(),
            flags: 1,
            size: 0,
            header_checksum: [0; 4],
            padding: [0; 4],
            signature: SBMonoHeader::SIG_MTH2,
        };
        let mut out = Vec::new();
        header.write(&mut out).unwrap();
        if let Some((id, title)) = mesh {
            let mut display_name = [0u8; 32];
            display_name[..title.len()].copy_from_slice(title.as_bytes());
            SBEntryTag {
                tag_id: FourCC(*id),
                reserved1: [0; 12],
                internal_name: encode_c_string(title),
                display_name,
                description: [0; 32],
            }
            .write(&mut out)
            .unwrap();
            let mut mesh_bytes = vec![0u8; 0x400];
            mesh_bytes[0x4c..0x50].copy_from_slice(&0x0010_0001u32.to_be_bytes());
            let offset = SBMonoHeader::SIZE + SBEntryTag::SIZE + SBTagHeader::SIZE;
            SBTagHeader {
                identifier: 0,
                flags: 0,
                tag_type_idx: file_type as i8,
                name: encode_c_string(title),
                tag_type: FourCC(*b"mesh"),
                tag_id: FourCC(*id),
                tag_data_offset: offset as i32,
                tag_data_size: mesh_bytes.len() as i32,
                user_data: 0,
                version: 1,
                destination: 0,
                owner_index: 0,
                signature: SBTagHeader::SIGNATURE,
            }
            .write(&mut out)
            .unwrap();
            out.extend_from_slice(&mesh_bytes);
        }
        std::fs::write(path, out).unwrap();
    }

    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let root = std::env::temp_dir().join(format!(
        "mandrake_rot_plugins_{}_{}",
        std::process::id(),
        stamp
    ));
    let tags_dir = root.join("tags");
    let plugins_dir = root.join("plugins");
    let films_dir = root.join("films");
    std::fs::create_dir_all(&tags_dir).unwrap();
    std::fs::create_dir_all(&plugins_dir).unwrap();

    write_synth_archive(
        &tags_dir.join("small install"),
        TYPE_FOUNDATION,
        1,
        "small install",
        0x0102_0304,
        Some((b"85gi", "Gimble in the Wabe")),
    );
    for (idx, patch) in mandrake_tag::tag_files::REQUIRED_PATCHES.iter().enumerate() {
        write_synth_archive(
            &plugins_dir.join(patch),
            TYPE_PATCH,
            (idx + 2) as u16,
            patch,
            0x2000 + idx as u32,
            None,
        );
    }
    write_synth_archive(
        &plugins_dir.join("Mod Alpha"),
        TYPE_PLUGIN,
        1,
        "Mod Alpha",
        0xaaaa_1111,
        Some((b"mod1", "Alpha Map")),
    );
    write_synth_archive(
        &plugins_dir.join("Mod Beta"),
        TYPE_PLUGIN,
        1,
        "Mod Beta",
        0xbbbb_2222,
        Some((b"mod2", "Beta Map")),
    );

    let cfg = Config::parse(
        &format!(
            "data_dir = {:?}\n\
             films_dir = {:?}\n\
             [game]\n\
             game_type = 0\n\
             time_limit_minutes = 10\n\
             plugins = [\"Mod Alpha\"]\n\
             [[game.rotation]]\n\
             map = \"mod1\"\n\
             [[game.rotation]]\n\
             map = \"mod2\"\n\
             plugins = [\"Mod Beta\"]\n\
             [[game.rotation]]\n\
             map = \"85gi\"\n\
             plugins = []\n",
            root.to_str().unwrap(),
            films_dir.to_str().unwrap(),
        ),
        Path::new("."),
    )
    .unwrap();

    let mut server = Server::new(cfg).unwrap();
    let active_names = |d: &GameDescription| -> Vec<(Vec<u8>, u32)> {
        let mut list = d.plugins.clone();
        list.remove_gameplay_versions();
        list.0.into_iter().map(|p| (p.name, p.checksum)).collect()
    };

    assert_eq!(&server.description.parameters.mesh, b"mod1");
    assert_eq!(
        active_names(&server.description),
        vec![(b"Mod Alpha".to_vec(), 0xaaaa_1111)]
    );

    let mut host_ep = Endpoint::host_at_with_mode(
        SocketAddr::from((Ipv4Addr::LOCALHOST, 0)),
        server.options(),
        HostMode::LAN,
        0,
    )
    .unwrap();

    {
        let host = host_ep.as_host_mut().unwrap();
        let summary = server.advance_rotation(host).unwrap();
        assert!(summary.contains("Beta Map"), "{summary}");
        assert_eq!(&server.description.parameters.mesh, b"mod2");
        assert_eq!(
            active_names(&server.description),
            vec![(b"Mod Beta".to_vec(), 0xbbbb_2222)]
        );
        assert_eq!(
            server.description.parameters.plugin_count as usize,
            server.description.plugins.0.len()
        );

        let summary = server.advance_rotation(host).unwrap();
        assert!(summary.contains("Gimble in the Wabe"), "{summary}");
        assert_eq!(&server.description.parameters.mesh, b"85gi");
        assert!(active_names(&server.description).is_empty());
        assert_eq!(
            server.description.parameters.plugin_count as usize,
            server.description.plugins.0.len()
        );

        let summary = server.advance_rotation(host).unwrap();
        assert!(summary.contains("Alpha Map"), "{summary}");
        assert_eq!(&server.description.parameters.mesh, b"mod1");
        assert_eq!(
            active_names(&server.description),
            vec![(b"Mod Alpha".to_vec(), 0xaaaa_1111)]
        );
    }

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn default_maps_auto_attach_strip_failed_rotation_index_and_control_bots_error() {
    use crate::autohost::Autohost;
    use crate::control::Command;
    use crate::owner::Owner;
    use mandrake_tag::header::{SBEntryTag, SBMonoHeader, SBTagHeader, encode_c_string};
    use mandrake_tag::tag_files::{TYPE_PATCH, TYPE_PLUGIN};
    use mandrake_tag::tagset::TYPE_FOUNDATION;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn write_archive(
        path: &Path,
        file_type: i16,
        version: u16,
        name: &str,
        checksum: u32,
        mesh: Option<(&[u8; 4], &str)>,
    ) {
        let entry_count = u16::from(mesh.is_some());
        let header = SBMonoHeader {
            r#type: file_type,
            version,
            name: encode_c_string(name),
            description: [0; 64],
            entry_tag_count: entry_count,
            tag_list_count: entry_count,
            checksum: checksum.to_be_bytes(),
            flags: 1,
            size: 0,
            header_checksum: [0; 4],
            padding: [0; 4],
            signature: SBMonoHeader::SIG_MTH2,
        };
        let mut out = Vec::new();
        header.write(&mut out).unwrap();
        if let Some((id, title)) = mesh {
            let mut display_name = [0u8; 32];
            display_name[..title.len()].copy_from_slice(title.as_bytes());
            SBEntryTag {
                tag_id: FourCC(*id),
                reserved1: [0; 12],
                internal_name: encode_c_string(title),
                display_name,
                description: [0; 32],
            }
            .write(&mut out)
            .unwrap();
            let mut mesh_bytes = vec![0u8; 0x400];
            mesh_bytes[0x4c..0x50].copy_from_slice(&0x0010_0001u32.to_be_bytes());
            let offset = SBMonoHeader::SIZE + SBEntryTag::SIZE + SBTagHeader::SIZE;
            SBTagHeader {
                identifier: 0,
                flags: 0,
                tag_type_idx: file_type as i8,
                name: encode_c_string(title),
                tag_type: FourCC(*b"mesh"),
                tag_id: FourCC(*id),
                tag_data_offset: offset as i32,
                tag_data_size: mesh_bytes.len() as i32,
                user_data: 0,
                version: 1,
                destination: 0,
                owner_index: 0,
                signature: SBTagHeader::SIGNATURE,
            }
            .write(&mut out)
            .unwrap();
            out.extend_from_slice(&mesh_bytes);
        }
        std::fs::write(path, out).unwrap();
    }

    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let root = std::env::temp_dir().join(format!(
        "mandrake_default_maps_rot_{}_{}",
        std::process::id(),
        stamp
    ));
    let tags_dir = root.join("tags");
    let plugins_dir = root.join("plugins");
    std::fs::create_dir_all(&tags_dir).unwrap();
    std::fs::create_dir_all(&plugins_dir).unwrap();

    write_archive(
        &tags_dir.join("small install"),
        TYPE_FOUNDATION,
        1,
        "small install",
        0x1111_2222,
        Some((b"85gi", "Gimble in the Wabe")),
    );
    for (idx, patch) in mandrake_tag::tag_files::REQUIRED_PATCHES.iter().enumerate() {
        write_archive(
            &plugins_dir.join(patch),
            TYPE_PATCH,
            (idx + 2) as u16,
            patch,
            0x3000 + idx as u32,
            None,
        );
    }
    write_archive(
        &plugins_dir.join(mandrake_session::catalog::DEFAULT_MAPS),
        TYPE_PLUGIN,
        1,
        mandrake_session::catalog::DEFAULT_MAPS,
        0x5050_8585,
        Some((b"50gu", "Gungnir")),
    );

    let cfg = Config::parse(
        &format!(
            "data_dir = {:?}\n\
             [game]\n\
             [[game.rotation]]\n\
             map = \"50gu\"\n\
             [[game.rotation]]\n\
             map = \"nope\"\n\
             [[game.rotation]]\n\
             map = \"85gi\"\n",
            root.to_str().unwrap(),
        ),
        Path::new("."),
    )
    .unwrap();
    let mut server = Server::new(cfg).unwrap();
    let non_version_plugins = |d: &GameDescription| -> Vec<Vec<u8>> {
        let mut list = d.plugins.clone();
        list.remove_gameplay_versions();
        list.0.into_iter().map(|p| p.name).collect()
    };
    assert_eq!(&server.description.parameters.mesh, b"50gu");
    assert_eq!(
        non_version_plugins(&server.description),
        vec![mandrake_session::catalog::DEFAULT_MAPS.as_bytes().to_vec()]
    );

    let mut host_ep = Endpoint::host_at_with_mode(
        SocketAddr::from((Ipv4Addr::LOCALHOST, 0)),
        server.options(),
        HostMode::LAN,
        0,
    )
    .unwrap();
    let addr = host_ep.listen_addr().unwrap();
    let mut human_ep = Endpoint::join(
        addr,
        JoinRequest {
            name: b"Owner".to_vec(),
            password: Vec::new(),
            player: PlayerData::new(b"Owner", b"Owner", [0; 8]),
        },
        0,
    )
    .unwrap();
    while host_ep.as_host().unwrap().topology().joined().count() < 2 {
        let _ = host_ep.poll(0);
        let _ = human_ep.poll(0);
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
    let human_id = host_ep
        .as_host()
        .unwrap()
        .topology()
        .joined()
        .find(|p| p.id != 0)
        .unwrap()
        .id as u8;

    let owner = Owner::default();
    let mut autohost = Autohost::new(0);
    {
        let host = host_ep.as_host_mut().unwrap();
        assert!(server.advance_rotation(host).is_err());
        assert_eq!(
            server.rotation_index, 0,
            "failed rotation validation must not advance rotation_index"
        );

        assert!(server.handle_lobby_map_chat(host, &owner, &mut autohost, human_id, "85gi"));
        assert_eq!(&server.description.parameters.mesh, b"85gi");
        assert!(
            non_version_plugins(&server.description).is_empty(),
            "switching back to stock 85gi must strip Patch 1.8.5 Maps"
        );

        assert!(server.handle_lobby_map_chat(host, &owner, &mut autohost, human_id, "50gu"));
        assert_eq!(&server.description.parameters.mesh, b"50gu");
        assert_eq!(
            non_version_plugins(&server.description),
            vec![mandrake_session::catalog::DEFAULT_MAPS.as_bytes().to_vec()]
        );

        let bad_bot = server.handle_lobby_bot_command(host, &owner, None, "potato", 0);
        assert!(
            bad_bot.is_err(),
            "invalid controller Command::Bots arg must return Err"
        );
        let _ = Command::Bots {
            player: None,
            arg: "potato".to_owned(),
        };
    }

    server.auto_advance_rotation(&mut host_ep);
    assert_eq!(server.rotation_index, 2);
    assert_eq!(&server.description.parameters.mesh, b"85gi");
    assert!(non_version_plugins(&server.description).is_empty());

    human_ep.leave();
    host_ep.leave();
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn lobby_removes_booted_player_from_trades_asked_and_clears_on_exit() {
    let signal = Arc::new(RoomSignal::default());
    let mut server = test_server(None, Arc::clone(&signal));
    server.ownerless = true;
    let mut host_ep = Endpoint::host_at_with_mode(
        SocketAddr::from((Ipv4Addr::LOCALHOST, 0)),
        server.options(),
        HostMode::LAN,
        0,
    )
    .unwrap();
    let addr = host_ep.listen_addr().unwrap();
    let mut alice = Endpoint::join(addr, test_join_request(b"Alice"), 0).unwrap();
    let mut carol = Endpoint::join(addr, test_join_request(b"Carol"), 0).unwrap();

    let deadline = Instant::now() + Duration::from_secs(3);
    while host_ep.as_host().unwrap().topology().joined().count() < 3 {
        assert!(Instant::now() < deadline, "timed out waiting for joiners");
        let _ = host_ep.poll(0);
        let _ = alice.poll(0);
        let _ = carol.poll(0);
        host_ep.flush();
        alice.flush();
        carol.flush();
        std::thread::sleep(Duration::from_millis(2));
    }
    let find_id = |host: &mandrake_net::endpoint::Host, name: &[u8]| -> u8 {
        host.topology()
            .joined()
            .find(|p| mandrake_net::player_data::until_nul(&p.data.appearance.name) == name)
            .unwrap()
            .id as u8
    };
    let alice_id = find_id(host_ep.as_host().unwrap(), b"Alice");
    let carol_id = find_id(host_ep.as_host().unwrap(), b"Carol");

    server.trades.asked.insert(alice_id);
    server.trades.asked.insert(carol_id);
    let mut owner = Owner::default();
    server
        .lobby_command(
            host_ep.as_host_mut().unwrap(),
            &mut owner,
            &crate::control::Command::Boot { player: alice_id },
        )
        .unwrap();
    assert!(!server.trades.asked.contains(&alice_id));
    assert!(server.trades.asked.contains(&carol_id));

    alice.leave();
    let clock = Instant::now();
    let stop_signal = Arc::clone(&signal);
    let handle = std::thread::spawn(move || {
        let mut refused = Vec::new();
        let end = server
            .lobby(
                &mut host_ep,
                clock,
                Some(Duration::from_secs(5)),
                &mut owner,
                &LobbyCarry::default(),
                &mut refused,
            )
            .unwrap();
        host_ep.leave();
        (end, server.trades.asked)
    });

    // Carol asks for /autotrade in the live lobby, then the lobby shuts down; `asked` must be cleared.
    let deadline = Instant::now() + Duration::from_secs(3);
    while !carol
        .joiner_mut()
        .chat(mandrake_net::lobby::ChatTo::All, b"/autotrade")
    {
        assert!(Instant::now() < deadline, "Carol could not send chat");
        let _ = carol.poll(clock.elapsed().as_millis() as u64);
        carol.flush();
        std::thread::sleep(Duration::from_millis(2));
    }
    carol.flush();
    let deadline = Instant::now() + Duration::from_secs(3);
    let mut saw_reply = false;
    let mut seen_events = Vec::new();
    while !saw_reply {
        assert!(
            Instant::now() < deadline,
            "Carol did not receive ASKED_IN_LOBBY (alice_id={alice_id}, carol_id={carol_id}); seen={seen_events:?}"
        );
        for ev in carol.poll(clock.elapsed().as_millis() as u64) {
            seen_events.push(format!("{ev:?}"));
            if let Event::Chat { chat, .. } = ev
                && mandrake_net::player_data::until_nul(&chat.text)
                    == crate::trades::ASKED_IN_LOBBY.as_bytes()
            {
                saw_reply = true;
            }
        }
        carol.flush();
        std::thread::sleep(Duration::from_millis(2));
    }
    stop_signal.stop.store(true, Ordering::Release);
    carol.leave();

    let (end, asked) = handle.join().unwrap();
    assert!(matches!(end, LobbyEnd::Shutdown));
    assert!(
        asked.is_empty(),
        "lobby exit must clear trades.asked, got {asked:?}"
    );
}
