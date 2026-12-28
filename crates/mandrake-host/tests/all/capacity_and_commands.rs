use std::net::{Ipv4Addr, SocketAddr};
use std::path::Path;

use mandrake_bot::BotDifficulty;
use mandrake_common::game_options::{HOST_OBSERVER, TEAMS};
use mandrake_host::autohost::AUTOHOST_RESTART_LINE;
use mandrake_host::capacity::{
    Policy, PolicyKind, active_human_count, active_human_team_count, effective_playable_cap,
    effective_playable_cap_for_policy, guest_human_count, host_seat_is_observer, m3_map_army_slots,
    map_army_slots, max_bots_for_lobby, non_bot_joined_count, playable_seat_cap,
    reconcile_bots_for_description, tfl_map_army_slots,
};
use mandrake_host::commands::{
    BOT_READY_UP_AUTOHOST_CHAT, BOT_READY_UP_HOST_CHAT, BOT_READY_UP_OWNER_CHAT, BOT_USAGE_CHAT,
    BOT_WELCOME_CHAT, BOTS_HOST_ONLY_LINE, BOTS_MYTH2_ONLY_LINE, BOTS_OWNER_ONLY_LINE,
    BOTS_REMOVED_MODE_LINE, BOTS_TEAMS_DISABLED_LINE, BOTS_UNSUPPORTED_MODE_LINE,
    CLIENT_HOST_WELCOME_CHAT, CommandPermission, HostCommandContext, HostTextCommand,
    LOBBY_HELP_CHAT, RotationProvider, boot_player_or_bot, format_bot_status_chat,
    handle_host_command, parse_bot_chat_command, parse_help_chat_command, parse_map_chat_command,
    parse_maps_chat_command, parse_mode_chat_command, parse_next_chat_command,
    try_handle_bot_command,
};
use mandrake_host::plugins::{
    PluginResolutionMode, RoomPluginRef, list_installed_multiplayer_maps, resolve_m3_plugin_list,
    resolve_myth2_plugin_list, sync_host_endpoint_peer_plugins, sync_host_peer_plugins,
    validate_lobby_description,
};
use mandrake_net::endpoint::{Endpoint, Event, Host, HostMode, HostOptions, Joiner};
use mandrake_net::game_description::GameDescription;
use mandrake_net::game_kind::GameKind;
use mandrake_net::lobby::chat as lobby_chat;
use mandrake_net::m3::M3_HOST_OBSERVER;
use mandrake_net::ours::CLIENT_MARK;
use mandrake_net::player_data::{JoinRequest, PlayerData, until_nul};
use mandrake_net::plugin_transfer::HostPluginHashCache;
use mandrake_net::wire::Chat;

use crate::support::{
    SynthM2Dir, SynthM3Dir, SynthTflDir, connect_guest, m2_description, m3_description, make_host,
    tfl_description,
};

fn take_guest_chats(host: &mut Host, guest_id: u8, guest: &mut Joiner, now_ms: u64) -> Vec<String> {
    let _ = host.poll(now_ms);
    let _ = host.poll(now_ms + 1);
    guest.receive(&host.take_outgoing(guest_id));
    guest
        .poll(now_ms + 1)
        .into_iter()
        .filter_map(|e| match e {
            Event::Chat { chat, .. } => {
                Some(mandrake_rec::mac_roman::decode(until_nul(&chat.text)))
            }
            _ => None,
        })
        .collect()
}

fn non_version_plugin_names(d: &GameDescription) -> Vec<String> {
    let mut list = d.plugins.clone();
    list.remove_gameplay_versions();
    list.0
        .into_iter()
        .filter(|p| !p.name.is_empty() && p.checksum != u32::MAX)
        .map(|p| mandrake_rec::mac_roman::decode(until_nul(&p.name)))
        .collect()
}

#[test]
fn chat_lines_have_no_pipe_escapes_or_square_brackets() {
    let lines = [
        BOT_WELCOME_CHAT.to_owned(),
        CLIENT_HOST_WELCOME_CHAT.to_owned(),
        BOT_USAGE_CHAT.to_owned(),
        BOT_READY_UP_AUTOHOST_CHAT.to_owned(),
        BOT_READY_UP_OWNER_CHAT.to_owned(),
        BOT_READY_UP_HOST_CHAT.to_owned(),
        LOBBY_HELP_CHAT.to_owned(),
        format_bot_status_chat(0, 15, BotDifficulty::Normal, false),
        format_bot_status_chat(3, 15, BotDifficulty::Hard, true),
        String::from_utf8(AUTOHOST_RESTART_LINE.to_vec()).unwrap(),
        String::from_utf8(BOTS_MYTH2_ONLY_LINE.to_vec()).unwrap(),
        String::from_utf8(BOTS_OWNER_ONLY_LINE.to_vec()).unwrap(),
        String::from_utf8(BOTS_HOST_ONLY_LINE.to_vec()).unwrap(),
        String::from_utf8(BOTS_UNSUPPORTED_MODE_LINE.to_vec()).unwrap(),
        String::from_utf8(BOTS_REMOVED_MODE_LINE.to_vec()).unwrap(),
        String::from_utf8(BOTS_TEAMS_DISABLED_LINE.to_vec()).unwrap(),
    ];
    for line in &lines {
        assert!(!line.contains('|'), "pipe in chat line: {line}");
        assert!(
            !line.contains('[') && !line.contains(']'),
            "square bracket in chat line: {line}"
        );
    }
}

#[test]
fn playing_vs_observer_vs_dedicated_seat_math_and_reconcile_across_titles() {
    let m2_dir = SynthM2Dir::new("seat-math");
    let m2_policy = Policy {
        password: Vec::new(),
        max_players: 16,
        kind: PolicyKind::Myth2,
        m3_in_m2_catalog: None,
    };

    let playing_desc = m2_description(*b"16ar", b"Sixteen Armies", 16, TEAMS);
    let mut playing_host = make_host(GameKind::Myth2, false, playing_desc.clone());
    assert!(!host_seat_is_observer(&playing_host, &playing_desc));
    assert_eq!(playable_seat_cap(&playing_host, &playing_desc), 16);
    assert_eq!(guest_human_count(&playing_host), 0);
    assert_eq!(active_human_count(&playing_host, &playing_desc), 1);
    assert_eq!(active_human_team_count(&playing_host, &playing_desc), 1);
    assert_eq!(non_bot_joined_count(&playing_host), 1);
    assert_eq!(
        map_army_slots(&m2_dir.root, &playing_desc, None).unwrap(),
        16
    );
    assert_eq!(
        effective_playable_cap(&playing_host, &m2_dir.root, &playing_desc, None),
        16
    );
    assert_eq!(
        max_bots_for_lobby(
            &playing_host,
            &m2_dir.root,
            &playing_desc,
            &m2_policy,
            false
        ),
        15
    );

    let mut diff = BotDifficulty::Normal;
    let mut fill_max = false;
    let mut ctx = HostCommandContext {
        game_dir: &m2_dir.root,
        policy: &m2_policy,
        plugin_mode: PluginResolutionMode::PreserveActive {
            plugins_dir: &m2_dir.plugins_dir,
        },
        permission: CommandPermission::ClientHost { autohost: false },
        bot_difficulty: &mut diff,
        bot_fill_max: &mut fill_max,
        autohost: None,
        rotation: None,
        now_ms: 10,
    };
    let out = handle_host_command(
        &mut playing_host,
        &mut ctx,
        None,
        &HostTextCommand::parse(".bot max").unwrap(),
    );
    assert!(out.changed && out.meta_dirty);
    assert_eq!(playing_host.bot_ids().len(), 15);
    assert_eq!(playing_host.topology().joined_ids().len(), 16);
    assert_eq!(playing_host.bot_evict_cap(), Some(16));
    assert!(*ctx.bot_fill_max);

    assert!(!reconcile_bots_for_description(
        &mut playing_host,
        &m2_dir.root,
        &playing_desc,
        &m2_policy,
        &mut fill_max,
        20,
        false,
        false,
    ));
    assert_eq!(
        playing_host.bot_ids().len(),
        15,
        "client host with 0 guests retains all 15 bots when clear_when_no_guests is false"
    );

    let (_g1, _j1) = connect_guest(&mut playing_host, GameKind::Myth2, b"Guest1", 30);
    reconcile_bots_for_description(
        &mut playing_host,
        &m2_dir.root,
        &playing_desc,
        &m2_policy,
        &mut fill_max,
        35,
        false,
        false,
    );
    assert_eq!(playing_host.bot_ids().len(), 14);
    assert_eq!(playing_host.topology().joined_ids().len(), 16);

    let obs_desc = m2_description(*b"16ar", b"Sixteen Armies", 16, HOST_OBSERVER | TEAMS);
    let mut obs_host = make_host(GameKind::Myth2, false, obs_desc.clone());
    assert!(host_seat_is_observer(&obs_host, &obs_desc));
    assert_eq!(playable_seat_cap(&obs_host, &obs_desc), 15);
    assert_eq!(active_human_count(&obs_host, &obs_desc), 0);
    assert_eq!(active_human_team_count(&obs_host, &obs_desc), 0);
    assert_eq!(
        max_bots_for_lobby(&obs_host, &m2_dir.root, &obs_desc, &m2_policy, false),
        15
    );
    let mut obs_fill = true;
    assert!(reconcile_bots_for_description(
        &mut obs_host,
        &m2_dir.root,
        &obs_desc,
        &m2_policy,
        &mut obs_fill,
        10,
        false,
        false,
    ));
    assert_eq!(
        obs_host.bot_ids().len(),
        15,
        "observer client host can fill 15 bots with 0 humans for AI-vs-AI spectating"
    );

    let mut dedicated_host = make_host(GameKind::Myth2, true, obs_desc.clone());
    let mut ded_fill = true;
    assert!(!reconcile_bots_for_description(
        &mut dedicated_host,
        &m2_dir.root,
        &obs_desc,
        &m2_policy,
        &mut ded_fill,
        10,
        false,
        true,
    ));
    assert!(!ded_fill);
    assert!(dedicated_host.bot_ids().is_empty());

    let tfl_dir = SynthTflDir::new("seat-math");
    let tfl_policy = Policy {
        password: Vec::new(),
        max_players: 16,
        kind: PolicyKind::Tfl(tfl_dir.words),
        m3_in_m2_catalog: None,
    };
    let tfl_desc = tfl_description(*b"4arm", b"Four Armies", 16, TEAMS, tfl_dir.words);
    assert_eq!(
        tfl_map_army_slots(&tfl_dir.root, tfl_dir.words[1], &tfl_desc).unwrap(),
        4
    );
    let tfl_playing = make_host(GameKind::Tfl, false, tfl_desc.clone());
    assert!(!host_seat_is_observer(&tfl_playing, &tfl_desc));
    assert_eq!(
        effective_playable_cap_for_policy(&tfl_playing, &tfl_dir.root, &tfl_desc, &tfl_policy),
        4
    );
    assert_eq!(
        max_bots_for_lobby(&tfl_playing, &tfl_dir.root, &tfl_desc, &tfl_policy, false),
        3
    );
    let tfl_obs = make_host(GameKind::Tfl, true, tfl_desc.clone());
    assert!(host_seat_is_observer(&tfl_obs, &tfl_desc));
    assert_eq!(
        max_bots_for_lobby(&tfl_obs, &tfl_dir.root, &tfl_desc, &tfl_policy, false),
        4
    );

    let m3_dir = SynthM3Dir::new("seat-math");
    let m3_policy = Policy {
        password: Vec::new(),
        max_players: 16,
        kind: PolicyKind::Myth3(m3_dir.foundation_checksum),
        m3_in_m2_catalog: None,
    };
    let m3_resv = m3_description(
        *b"resv",
        b"Reserved Army",
        16,
        TEAMS,
        m3_dir.foundation_checksum,
    );
    assert_eq!(m3_map_army_slots(&m3_dir.root, &m3_resv).unwrap(), 3);
    let m3_playing = make_host(GameKind::Myth3, false, m3_resv.clone());
    assert!(!host_seat_is_observer(&m3_playing, &m3_resv));
    assert_eq!(
        max_bots_for_lobby(&m3_playing, &m3_dir.root, &m3_resv, &m3_policy, false),
        2
    );
    let m3_obs_desc = m3_description(
        *b"resv",
        b"Reserved Army",
        16,
        M3_HOST_OBSERVER | TEAMS,
        m3_dir.foundation_checksum,
    );
    let m3_obs = make_host(GameKind::Myth3, false, m3_obs_desc.clone());
    assert!(host_seat_is_observer(&m3_obs, &m3_obs_desc));
    assert_eq!(
        max_bots_for_lobby(&m3_obs, &m3_dir.root, &m3_obs_desc, &m3_policy, false),
        3
    );
}

#[test]
fn command_permissions_and_active_plugin_preserving_map_switches() {
    let dir = SynthM2Dir::new("commands-and-plugins");
    dir.add_ambiguous_map_plugins();
    let policy = Policy {
        password: Vec::new(),
        max_players: 16,
        kind: PolicyKind::Myth2,
        m3_in_m2_catalog: None,
    };

    let mut desc = m2_description(*b"4arm", b"Four Armies", 16, TEAMS);
    desc.plugins = resolve_myth2_plugin_list(&dir.plugins_dir, &[String::from("UnitMod")]).unwrap();
    desc.parameters.plugin_count = desc.plugins.0.len() as u16;
    assert_eq!(
        validate_lobby_description(&dir.root, &policy, &desc).unwrap(),
        b"Four Armies"
    );

    let mut host = make_host(GameKind::Myth2, false, desc);
    let (guest_id, mut guest) = connect_guest(&mut host, GameKind::Myth2, b"Guest", 10);
    let _ = take_guest_chats(&mut host, guest_id, &mut guest, 15);

    let mut diff = BotDifficulty::Normal;
    let mut fill_max = false;

    for (raw, want_prefix) in [
        (".help", "Commands: .bot"),
        (".bot", "Bots in lobby: 0 / 2"),
        (".mode", "Current mode: Body Count."),
        (".modes", "Current mode: Body Count."),
        (".map ?", "Current map: Four Armies (4arm)."),
        (
            ".maps basin",
            "Maps matching \"basin\" (1): Custom Basin (carb).",
        ),
    ] {
        let mut ctx = HostCommandContext {
            game_dir: &dir.root,
            policy: &policy,
            plugin_mode: PluginResolutionMode::PreserveActive {
                plugins_dir: &dir.plugins_dir,
            },
            permission: CommandPermission::ClientHost { autohost: false },
            bot_difficulty: &mut diff,
            bot_fill_max: &mut fill_max,
            autohost: None,
            rotation: None,
            now_ms: 20,
        };
        let out = handle_host_command(
            &mut host,
            &mut ctx,
            Some(guest_id),
            &HostTextCommand::parse(raw).unwrap(),
        );
        assert!(!out.changed && out.local_replies.is_empty());
        let chats = take_guest_chats(&mut host, guest_id, &mut guest, 25);
        assert!(
            chats.iter().any(|c| c.starts_with(want_prefix)),
            "query {raw} expected {want_prefix:?}, got {chats:?}"
        );
    }

    for (raw, want_denial) in [
        (".bot 2", "Only the game host can change bots."),
        (".mode koth", "Only the game host can change the game mode."),
        (".map 2arm", "Only the game host can change the map."),
        (".next", "Only the game host can advance the map rotation."),
    ] {
        let mut ctx = HostCommandContext {
            game_dir: &dir.root,
            policy: &policy,
            plugin_mode: PluginResolutionMode::PreserveActive {
                plugins_dir: &dir.plugins_dir,
            },
            permission: CommandPermission::ClientHost { autohost: false },
            bot_difficulty: &mut diff,
            bot_fill_max: &mut fill_max,
            autohost: None,
            rotation: None,
            now_ms: 30,
        };
        let out = handle_host_command(
            &mut host,
            &mut ctx,
            Some(guest_id),
            &HostTextCommand::parse(raw).unwrap(),
        );
        assert!(!out.changed);
        let chats = take_guest_chats(&mut host, guest_id, &mut guest, 35);
        assert_eq!(chats, vec![want_denial.to_owned()]);
    }

    {
        let mut ctx = HostCommandContext {
            game_dir: &dir.root,
            policy: &policy,
            plugin_mode: PluginResolutionMode::PreserveActive {
                plugins_dir: &dir.plugins_dir,
            },
            permission: CommandPermission::ClientHost { autohost: false },
            bot_difficulty: &mut diff,
            bot_fill_max: &mut fill_max,
            autohost: None,
            rotation: None,
            now_ms: 40,
        };
        let query_out = handle_host_command(
            &mut host,
            &mut ctx,
            None,
            &HostTextCommand::parse(".bot").unwrap(),
        );
        assert_eq!(query_out.local_replies.len(), 1);
        assert!(query_out.local_replies[0].starts_with("Bots in lobby: 0 / 2"));
        assert!(
            take_guest_chats(&mut host, guest_id, &mut guest, 45).is_empty(),
            "local client host status query must not whisper or broadcast to guests"
        );

        let bad_map = handle_host_command(
            &mut host,
            &mut ctx,
            None,
            &HostTextCommand::parse(".map bad").unwrap(),
        );
        assert_eq!(
            bad_map.local_replies,
            vec!["Usage: .map <4cc> (4-character map tag, e.g. 85gi, 10ph, 50gu, 87lb)."]
        );

        let set_bots = handle_host_command(
            &mut host,
            &mut ctx,
            None,
            &HostTextCommand::parse(".bot 2 hard").unwrap(),
        );
        assert!(set_bots.changed && set_bots.meta_dirty);
        assert_eq!(host.bot_ids().len(), 2);
        let chats = take_guest_chats(&mut host, guest_id, &mut guest, 50);
        assert!(chats.contains(&String::from("Bots set to 2 (hard).")));
        assert!(chats.contains(&String::from(BOT_READY_UP_HOST_CHAT)));

        let to_patch_map = handle_host_command(
            &mut host,
            &mut ctx,
            None,
            &HostTextCommand::parse(".map 50gu").unwrap(),
        );
        assert!(to_patch_map.changed && to_patch_map.plugins_dirty);
        let d1 = to_patch_map.new_description.unwrap();
        assert_eq!(&d1.parameters.mesh, b"50gu");
        assert_eq!(
            non_version_plugin_names(&d1),
            vec![String::from("UnitMod"), String::from("Patch 1.8.5 Maps")]
        );
        let _ = take_guest_chats(&mut host, guest_id, &mut guest, 55);

        let to_custom = handle_host_command(
            &mut host,
            &mut ctx,
            None,
            &HostTextCommand::parse(".map cara").unwrap(),
        );
        assert!(to_custom.changed);
        let d2 = to_custom.new_description.unwrap();
        assert_eq!(&d2.parameters.mesh, b"cara");
        assert_eq!(
            non_version_plugin_names(&d2),
            vec![String::from("UnitMod"), String::from("CustomArena")],
            "auto-attaching CustomArena must detach Patch 1.8.5 Maps while preserving UnitMod"
        );
        let _ = take_guest_chats(&mut host, guest_id, &mut guest, 60);

        let same_plugin_other_map = handle_host_command(
            &mut host,
            &mut ctx,
            None,
            &HostTextCommand::parse(".map custom basin").unwrap(),
        );
        assert!(same_plugin_other_map.changed);
        let d3 = same_plugin_other_map.new_description.unwrap();
        assert_eq!(&d3.parameters.mesh, b"carb");
        assert_eq!(
            non_version_plugin_names(&d3),
            vec![String::from("UnitMod"), String::from("CustomArena")]
        );
        let _ = take_guest_chats(&mut host, guest_id, &mut guest, 65);

        let dup_res = handle_host_command(
            &mut host,
            &mut ctx,
            None,
            &HostTextCommand::parse(".map dupm").unwrap(),
        );
        assert!(!dup_res.changed);
        assert!(
            dup_res.local_replies[0].contains("multiple installed plugins"),
            "got: {:?}",
            dup_res.local_replies
        );

        let back_to_stock = handle_host_command(
            &mut host,
            &mut ctx,
            None,
            &HostTextCommand::parse(".map Two Armies").unwrap(),
        );
        assert!(back_to_stock.changed);
        let d4 = back_to_stock.new_description.unwrap();
        assert_eq!(&d4.parameters.mesh, b"2arm");
        assert_eq!(
            non_version_plugin_names(&d4),
            vec![String::from("UnitMod")],
            "switching back to stock Two Armies must detach CustomArena while preserving UnitMod"
        );
        assert_eq!(
            host.bot_ids().len(),
            0,
            "2arm with 1 playing host + 1 guest reconciles 2 bots down to 0"
        );
        let _ = take_guest_chats(&mut host, guest_id, &mut guest, 70);
    }

    {
        let mut ctx = HostCommandContext {
            game_dir: &dir.root,
            policy: &policy,
            plugin_mode: PluginResolutionMode::PreserveActive {
                plugins_dir: &dir.plugins_dir,
            },
            permission: CommandPermission::ClientHost { autohost: true },
            bot_difficulty: &mut diff,
            bot_fill_max: &mut fill_max,
            autohost: None,
            rotation: None,
            now_ms: 80,
        };
        let guest_map = handle_host_command(
            &mut host,
            &mut ctx,
            Some(guest_id),
            &HostTextCommand::parse("!map 4arm").unwrap(),
        );
        assert!(guest_map.changed);
        let guest_bot = handle_host_command(
            &mut host,
            &mut ctx,
            Some(guest_id),
            &HostTextCommand::parse("!bot max").unwrap(),
        );
        assert!(guest_bot.changed);
        assert_eq!(host.bot_ids().len(), 2);
        assert!(*ctx.bot_fill_max);
    }

    let first_bot = host.bot_ids()[0];
    assert!(!boot_player_or_bot(&mut host, 0, &mut fill_max));
    assert!(boot_player_or_bot(&mut host, first_bot, &mut fill_max));
    assert!(!fill_max);
    assert_eq!(host.bot_ids().len(), 1);

    let err = try_handle_bot_command(
        &mut host,
        &dir.root,
        &policy,
        CommandPermission::Dedicated {
            owner_id: None,
            has_controller: true,
        },
        &mut diff,
        &mut fill_max,
        None,
        "invalid_arg",
        90,
    );
    assert_eq!(err, Err(BOT_USAGE_CHAT.to_owned()));
}

#[test]
fn tfl_and_m3_plugin_auto_attach_maps_listing_rotation_and_m2pt_sharing() {
    let tfl_dir = SynthTflDir::new("plugins-and-maps");
    let tfl_policy = Policy {
        password: Vec::new(),
        max_players: 16,
        kind: PolicyKind::Tfl(tfl_dir.words),
        m3_in_m2_catalog: None,
    };
    let tfl_desc = tfl_description(*b"4arm", b"Four Armies", 16, TEAMS, tfl_dir.words);
    let tfl_maps =
        list_installed_multiplayer_maps(&tfl_dir.root, &tfl_policy, Some(&tfl_desc), None);
    let tfl_tags: Vec<[u8; 4]> = tfl_maps.iter().map(|m| m.mesh.0).collect();
    assert!(tfl_tags.contains(b"4arm") && tfl_tags.contains(b"tflp"));

    let mut tfl_host = make_host(GameKind::Tfl, false, tfl_desc);
    let mut diff = BotDifficulty::Normal;
    let mut fill_max = false;
    let tfl_plugins_dir = tfl_dir.root.join("tags").join("plugins");
    let mut ctx = HostCommandContext {
        game_dir: &tfl_dir.root,
        policy: &tfl_policy,
        plugin_mode: PluginResolutionMode::PreserveActive {
            plugins_dir: &tfl_plugins_dir,
        },
        permission: CommandPermission::ClientHost { autohost: false },
        bot_difficulty: &mut diff,
        bot_fill_max: &mut fill_max,
        autohost: None,
        rotation: None,
        now_ms: 10,
    };
    let out_ext = handle_host_command(
        &mut tfl_host,
        &mut ctx,
        None,
        &HostTextCommand::parse(".map tflp").unwrap(),
    );
    assert!(out_ext.changed);
    assert_eq!(
        out_ext.new_description.unwrap().field_230,
        tfl_dir.ext_plugin_checksum
    );
    let out_stock = handle_host_command(
        &mut tfl_host,
        &mut ctx,
        None,
        &HostTextCommand::parse(".map 2arm").unwrap(),
    );
    assert!(out_stock.changed);
    assert_eq!(
        out_stock.new_description.unwrap().field_230,
        tfl_dir.words[1]
    );

    let m3_dir = SynthM3Dir::new("plugins-and-maps");
    let m3_policy = Policy {
        password: Vec::new(),
        max_players: 16,
        kind: PolicyKind::Myth3(m3_dir.foundation_checksum),
        m3_in_m2_catalog: None,
    };
    let mut m3_desc = m3_description(
        *b"4arm",
        b"Four Armies",
        16,
        TEAMS,
        m3_dir.foundation_checksum,
    );
    m3_desc.plugins =
        resolve_m3_plugin_list(&m3_dir.plugins_dir, &[String::from("wolf_units.tag")]).unwrap();
    m3_desc.parameters.plugin_count = m3_desc.plugins.0.len() as u16;
    let m3_maps = list_installed_multiplayer_maps(&m3_dir.root, &m3_policy, Some(&m3_desc), None);
    let m3_tags: Vec<[u8; 4]> = m3_maps.iter().map(|m| m.mesh.0).collect();
    assert!(m3_tags.contains(b"4arm") && m3_tags.contains(b"m3pl"));

    let mut m3_host = make_host(GameKind::Myth3, false, m3_desc);
    let mut m3_ctx = HostCommandContext {
        game_dir: &m3_dir.root,
        policy: &m3_policy,
        plugin_mode: PluginResolutionMode::PreserveActive {
            plugins_dir: &m3_dir.plugins_dir,
        },
        permission: CommandPermission::ClientHost { autohost: false },
        bot_difficulty: &mut diff,
        bot_fill_max: &mut fill_max,
        autohost: None,
        rotation: None,
        now_ms: 20,
    };
    let out_m3_pl = handle_host_command(
        &mut m3_host,
        &mut m3_ctx,
        None,
        &HostTextCommand::parse(".map Wolf Arena").unwrap(),
    );
    assert!(out_m3_pl.changed);
    let m3_d1 = out_m3_pl.new_description.unwrap();
    assert_eq!(&m3_d1.parameters.mesh, b"m3pl");
    assert_eq!(
        non_version_plugin_names(&m3_d1),
        vec![
            String::from("wolf_units.tag"),
            String::from("wolf_arena.tag")
        ]
    );
    let out_m3_stock = handle_host_command(
        &mut m3_host,
        &mut m3_ctx,
        None,
        &HostTextCommand::parse(".map 4arm").unwrap(),
    );
    assert!(out_m3_stock.changed);
    assert_eq!(
        non_version_plugin_names(&out_m3_stock.new_description.unwrap()),
        vec![String::from("wolf_units.tag")]
    );

    struct DummyRotation;
    impl RotationProvider for DummyRotation {
        fn advance(
            &mut self,
            host: &mut Host,
            _game_dir: &Path,
            _policy: &Policy,
            _bot_fill_max: &mut bool,
            _now_ms: u64,
        ) -> Result<(GameDescription, String), String> {
            let mut d = host.lobby().description().clone();
            d.parameters.mesh = *b"resv";
            d.map_name = b"Reserved Army".to_vec();
            host.set_options(d.clone());
            Ok((
                d,
                String::from("Next map: Reserved Army (resv), Body Count."),
            ))
        }
    }
    let mut rot = DummyRotation;
    let mut rot_ctx = HostCommandContext {
        game_dir: &m3_dir.root,
        policy: &m3_policy,
        plugin_mode: PluginResolutionMode::PreserveActive {
            plugins_dir: &m3_dir.plugins_dir,
        },
        permission: CommandPermission::ClientHost { autohost: false },
        bot_difficulty: &mut diff,
        bot_fill_max: &mut fill_max,
        autohost: None,
        rotation: Some(&mut rot),
        now_ms: 30,
    };
    let next_out = handle_host_command(
        &mut m3_host,
        &mut rot_ctx,
        None,
        &HostTextCommand::parse(".next").unwrap(),
    );
    assert!(next_out.changed);
    assert_eq!(&m3_host.lobby().description().parameters.mesh, b"resv");

    let m2_dir = SynthM2Dir::new("m2pt-share");
    let mut m2_desc = m2_description(*b"cara", b"Custom Arena", 8, 0);
    m2_desc.plugins = resolve_myth2_plugin_list(
        &m2_dir.plugins_dir,
        &[String::from("UnitMod"), String::from("CustomArena")],
    )
    .unwrap();
    m2_desc.parameters.plugin_count = m2_desc.plugins.0.len() as u16;
    let mut pd = PlayerData::new(b"Host", b"Host", [0; 8]);
    pd.field_22 = CLIENT_MARK;
    let ep = Endpoint::host_at_with_mode(
        SocketAddr::from((Ipv4Addr::LOCALHOST, 0)),
        HostOptions {
            player: JoinRequest {
                name: b"Host".to_vec(),
                password: Vec::new(),
                player: pd,
            },
            password: Vec::new(),
            description: m2_desc.clone(),
        },
        HostMode::LAN.with_kind(GameKind::Myth2),
        0,
    )
    .unwrap();
    let cache = HostPluginHashCache::default();
    let refs = sync_host_peer_plugins(
        &m2_dir.root,
        GameKind::Myth2,
        true,
        32 * 1024 * 1024,
        None,
        &cache,
        &ep,
        &m2_desc,
    );
    assert_eq!(
        refs,
        vec![
            RoomPluginRef {
                name: String::from("UnitMod"),
                checksum: 0x4400_0001,
            },
            RoomPluginRef {
                name: String::from("CustomArena"),
                checksum: 0x5500_0001,
            },
        ]
    );
    let state = ep.peer_plugins_state().unwrap();
    assert_eq!(state.active_plugins().len(), 2);

    let filtered_refs = sync_host_endpoint_peer_plugins(
        &m2_dir.root,
        GameKind::Myth2,
        true,
        32 * 1024 * 1024,
        Some(&[String::from("CustomArena")]),
        &cache,
        &ep,
        None,
    );
    assert_eq!(filtered_refs.len(), 1);
    assert_eq!(state.active_plugins().len(), 1);
    ep.leave();
}

#[test]
fn wire_chat_and_text_parsers_handle_all_dot_and_bang_commands() {
    let make_chat = |mode: u16, target: u16, text: &[u8]| Chat {
        name: [0; 32],
        words: [0, 0, 0, 0, 0, mode, target, 0],
        text: text.to_vec(),
    };
    assert_eq!(
        parse_bot_chat_command(&make_chat(lobby_chat::PLAYER, 0, b"|i.bot |b2|p hard")),
        Some(String::from("2 hard"))
    );
    assert!(parse_help_chat_command(&make_chat(
        lobby_chat::ALL,
        0,
        b"!help"
    )));
    assert_eq!(
        parse_mode_chat_command(&make_chat(lobby_chat::PLAYER, 0, b".modes")),
        Some(String::new())
    );
    assert_eq!(
        parse_mode_chat_command(&make_chat(lobby_chat::PLAYER, 0, b".modes koth")),
        None
    );
    assert_eq!(
        parse_map_chat_command(&make_chat(lobby_chat::ALL, 0, b"!map 85gi")),
        Some(String::from("85gi"))
    );
    assert_eq!(
        parse_map_chat_command(&make_chat(lobby_chat::ALL, 0, b".maps 85gi")),
        None
    );
    assert_eq!(
        parse_maps_chat_command(&make_chat(lobby_chat::PLAYER, 0, b".maps gimble")),
        Some(String::from("gimble"))
    );
    assert!(parse_next_chat_command(&make_chat(
        lobby_chat::PLAYER,
        0,
        b".next"
    )));
    assert_eq!(
        HostTextCommand::from_chat(&make_chat(lobby_chat::PLAYER, 0, b".maps arena")),
        Some(HostTextCommand::Maps(String::from("arena")))
    );
    assert_eq!(
        HostTextCommand::parse_bytes(b"|i!modes\0"),
        Some(HostTextCommand::Modes)
    );
}
