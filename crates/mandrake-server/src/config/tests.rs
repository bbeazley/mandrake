use super::*;
use mandrake_net::game_description::{MAX_PLUGINS, Plugin};

#[test]
fn control_is_for_this_machine_and_a_single_myth2_server() {
    let parse = |rest: &str| Config::parse(&format!("data_dir = \"d\"\n{rest}"), Path::new("/"));
    let c = parse("[control]\nbind = \"127.0.0.1:4000\"\n").unwrap();
    assert_eq!(c.control, Some("127.0.0.1:4000".parse().unwrap()));
    assert_eq!(parse("").unwrap().control, None);
    assert!(parse("[control]\n").is_err());
    assert!(parse("[control]\nbind = \"0.0.0.0:4000\"\n").is_err());
    assert!(parse("[control]\nbind = \"127.0.0.1:4000\"\n[rooms]\nenabled = true\n").is_err());
}

#[test]
fn a_config_reads_with_its_defaults_and_paths() {
    let c = Config::parse(
        "data_dir = \"/data/myth2\"\nname = \"Ours\"\n[game]\nmap = \"wabe\"\n\
         time_limit_minutes = 1\ngame_type = 4\n",
        Path::new("/etc/m2"),
    )
    .unwrap();
    assert_eq!(c.data_dir, PathBuf::from("/data/myth2"));
    assert_eq!(c.port, DEFAULT_PORT);
    assert_eq!(c.films_dir, PathBuf::from("/etc/m2/films"));
    assert_eq!(c.m3_maps_dir, PathBuf::from("/etc/m2/m3_maps"));
    assert_eq!(c.m3_assets_dir, PathBuf::from("/etc/m2/m3_assets"));
    assert_eq!(c.download_url.as_deref(), Some(DEFAULT_DOWNLOAD_URL));
    let d = c.description().unwrap();
    assert_eq!(&d.parameters.mesh, b"wabe");
    assert_eq!(d.parameters.time_limit, 1800);
    assert_eq!(d.parameters.game_type, 4);
    assert_eq!(d.game_name, b"Ours");
    assert_ne!(
        d.parameters.options & HOST_OBSERVER,
        0,
        "Server is Observer"
    );
    assert_eq!(d.flags & FLAG_PASSWORD, 0);
}

#[test]
fn unknown_keys_and_bad_values_are_refused() {
    let base = Path::new(".");
    assert!(Config::parse("port = 1\n", base).is_err(), "no data_dir");
    assert!(Config::parse("data_dir = \"d\"\nprot = 1\n", base).is_err());
    assert!(Config::parse("data_dir = \"d\"\nport = 70000\n", base).is_err());
    assert!(Config::parse("data_dir = \"d\"\n[game]\nmap = \"long\"\nx = 1\n", base).is_err());
    assert!(Config::parse("data_dir = \"d\"\n[game]\nmap = \"abc\"\n", base).is_err());
    let url = |u: &str| Config::parse(&format!("data_dir = \"d\"\ndownload_url = \"{u}\"\n"), base);
    assert_eq!(url("").unwrap().download_url, None);
    assert_eq!(
        url("https://myth.example/plugins/")
            .unwrap()
            .download_url
            .as_deref(),
        Some("https://myth.example/plugins/")
    );
    assert!(url("ftp://x/").is_err());
    assert!(url("http://x/plugins").is_err());
    assert!(Config::parse("data_dir = \"d\"\ngame_kind = \"tfl2\"\n", base).is_err());
    assert!(
        Config::parse("data_dir = \"d\"\ntfl_data_words = [1, 2]\n", base).is_err(),
        "a Myth II instance's"
    );
    assert!(
        Config::parse(
            "data_dir = \"d\"\ngame_kind = \"tfl\"\ntfl_data_words = [1]\n",
            base
        )
        .is_err()
    );
    let overflow = Config::parse(
        "data_dir = \"d\"\n[game]\nmap = \"85gi\"\ntime_limit_minutes = 2000000\n",
        base,
    )
    .unwrap();
    assert!(overflow.description().is_err());
}

#[test]
fn a_tfl_instance_offers_tfls_game_with_no_observer() {
    let c = Config::parse(
        "game_kind = \"tfl\"\ndata_dir = \"/data/tfl\"\nplugins_dir = \"/data/plugins\"\n\
         name = \"TFL\"\n[game]\ntime_limit_minutes = 2\n",
        Path::new("/etc/m2"),
    )
    .unwrap();
    assert_eq!(c.kind, GameKind::Tfl);
    assert_eq!(c.tfl_data_words, DEFAULT_TFL_DATA_WORDS);
    assert_eq!(c.download_url, None, "no plugins");
    assert_eq!(c.game_dir().unwrap(), PathBuf::from("/data/tfl"));
    let d = c.description().unwrap();
    assert_eq!(GameKind::of(&d), GameKind::Tfl);
    assert_eq!(&d.parameters.mesh, b"58cm");
    assert_eq!(d.parameters.time_limit, 3600);
    assert_eq!(
        d.parameters.options & HOST_OBSERVER,
        0,
        "TFL has no observer"
    );
    assert_eq!(
        mandrake_net::tfl::check_data(&d, DEFAULT_TFL_DATA_WORDS),
        Ok(()),
        "our TFL clients' data words"
    );
    let words = Config::parse(
        "game_kind = \"tfl\"\ndata_dir = \"d\"\ntfl_data_words = [0x11, 0xffffffff]\n",
        Path::new("."),
    )
    .unwrap();
    assert_eq!(words.tfl_data_words, [0x11, u32::MAX]);
    let d = words.description().unwrap();
    assert_eq!(mandrake_net::tfl::plugin_checksum(&d), None);

    assert_eq!(c.tfl_wire, TflWireMode::Mandrake);
    let wire15 = Config::parse(
        "game_kind = \"tfl\"\ndata_dir = \"d\"\ntfl_wire = \"1.5\"\n",
        Path::new("."),
    )
    .unwrap();
    assert_eq!(wire15.tfl_wire, TflWireMode::Stock15);
    assert!(
        Config::parse(
            "game_kind = \"tfl\"\ndata_dir = \"d\"\ntfl_wire = \"unknown\"\n",
            Path::new("."),
        )
        .is_err()
    );
    assert!(
        Config::parse(
            "game_kind = \"myth2\"\ndata_dir = \"d\"\ntfl_wire = \"1.5\"\n",
            Path::new("."),
        )
        .is_err()
    );
    assert!(
        Config::parse(
            "game_kind = \"myth2\"\ndata_dir = \"d\"\ntfl_plugin = \"ModA\"\n",
            Path::new("."),
        )
        .is_err()
    );
}

#[test]
fn tfl_config_computes_real_checksums_and_resolves_external_plugin() {
    type SyntheticTag<'a> = ([u8; 4], [u8; 4], &'a str, &'a [u8]);

    fn build_gor(name: &str, checksum: u32, gor_type: i16, tags: &[SyntheticTag<'_>]) -> Vec<u8> {
        use mandrake_tag::tfl::gor::{GorHeader, GorTagHeader};
        let mut out = vec![0u8; GorHeader::DATA_START as usize];
        let mut dir = Vec::new();
        for &(group, id, tag_name, payload) in tags {
            let mut entry = [0u8; GorTagHeader::SIZE];
            let nb = tag_name.as_bytes();
            let nlen = nb.len().min(31);
            entry[..nlen].copy_from_slice(&nb[..nlen]);
            entry[0x20..0x24].copy_from_slice(&group);
            entry[0x24..0x28].copy_from_slice(&id);
            entry[0x2a..0x2c].copy_from_slice(&1u16.to_be_bytes());
            entry[0x30..0x34].copy_from_slice(&(out.len() as u32).to_be_bytes());
            entry[0x34..0x38].copy_from_slice(&(payload.len() as u32).to_be_bytes());
            entry[0x3c..0x40].copy_from_slice(&GorTagHeader::SIGNATURE.0);
            out.extend_from_slice(payload);
            dir.extend_from_slice(&entry);
        }
        let dir_off = out.len() as u32;
        out[0..2].copy_from_slice(&gor_type.to_be_bytes());
        out[2..4].copy_from_slice(&1u16.to_be_bytes());
        let nb = name.as_bytes();
        let nlen = nb.len().min(31);
        out[4..4 + nlen].copy_from_slice(&nb[..nlen]);
        out[0x24..0x28].copy_from_slice(&checksum.to_be_bytes());
        out[0x28..0x2c].copy_from_slice(&dir_off.to_be_bytes());
        out[0x2c..0x2e].copy_from_slice(&(tags.len() as u16).to_be_bytes());
        out[0x2e..0x30].copy_from_slice(&(GorTagHeader::SIZE as u16).to_be_bytes());
        out.extend_from_slice(&dir);
        out
    }

    let tmp = std::env::temp_dir().join(format!(
        "mandrake_server_tfl_cfg_{}_{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let tags_dir = tmp.join("tags");
    let plugins_dir = tags_dir.join("plugins");
    std::fs::create_dir_all(&plugins_dir).unwrap();
    let mut mesh_bytes = vec![0u8; 0x110];
    mesh_bytes[0x4c..0x50].copy_from_slice(&1u32.to_be_bytes());
    std::fs::write(
        tags_dir.join("ARTSOUND.GOR"),
        build_gor(
            "ARTSOUND",
            0x1010_0000,
            0,
            &[(*b"soun", *b"s001", "s", &[1])],
        ),
    )
    .unwrap();
    std::fs::write(
        tags_dir.join("TAGS.GOR"),
        build_gor(
            "TAGS",
            0x0000_2020,
            0,
            &[(*b"mesh", *b"58cm", "base", &mesh_bytes)],
        ),
    )
    .unwrap();
    std::fs::write(
        tags_dir.join("PRIVATE.GOR"),
        build_gor(
            "PRIVATE",
            0x3333_4444,
            0,
            &[(*b"text", *b"t001", "p", b"ok")],
        ),
    )
    .unwrap();
    std::fs::write(
        plugins_dir.join("extra_pack.gor"),
        build_gor(
            "Extra Pack",
            0x5555_6666,
            1,
            &[(*b"mesh", *b"m001", "mod map", &mesh_bytes)],
        ),
    )
    .unwrap();

    let base_cfg = Config::parse(
        &format!(
            "game_kind = \"tfl\"\ndata_dir = {:?}\n",
            tmp.to_str().unwrap()
        ),
        Path::new("."),
    )
    .unwrap();
    assert_eq!(base_cfg.tfl_data_words, [0x1010_2020, 0x3333_4444]);
    let base_desc = base_cfg.description().unwrap();
    assert_eq!(
        mandrake_net::tfl::film_checksums(&base_desc),
        [0x1010_2020, 0x3333_4444]
    );

    let mod_cfg = Config::parse(
        &format!(
            "game_kind = \"tfl\"\ndata_dir = {:?}\ntfl_plugin = \"Extra Pack\"\n\
             [game]\nmap = \"m001\"\n",
            tmp.to_str().unwrap()
        ),
        Path::new("."),
    )
    .unwrap();
    assert_eq!(mod_cfg.tfl_data_words, [0x1010_2020, 0x5555_6666]);
    let mod_desc = mod_cfg.description().unwrap();
    assert_eq!(
        mandrake_net::tfl::film_checksums(&mod_desc),
        [0x1010_2020, 0x5555_6666]
    );
    let name =
        crate::tfl_game::check_description_with_name(&tmp, base_cfg.tfl_data_words, &mod_desc)
            .unwrap();
    assert_eq!(name, b"mod map");
    let mut stock_desc = mod_desc.clone();
    stock_desc.parameters.version = 0;
    assert!(
        crate::tfl_game::check_description_with_name(&tmp, base_cfg.tfl_data_words, &stock_desc)
            .is_ok()
    );
    let mut unknown = mod_desc.clone();
    unknown.field_230 = 0x9999_8888;
    assert!(
        crate::tfl_game::check_description_with_name(&tmp, base_cfg.tfl_data_words, &unknown)
            .is_err()
    );

    let _ = std::fs::remove_dir_all(&tmp);
}

#[test]
fn a_myth3_instance_offers_myth3_game_with_host_observer() {
    let c = Config::parse(
        "game_kind = \"myth3\"\ndata_dir = \"/data/myth3\"\nname = \"M3\"\n\
         [game]\ntime_limit_minutes = 2\n",
        Path::new("/etc/m3"),
    )
    .unwrap();
    assert_eq!(c.kind, GameKind::Myth3);
    let d = c.description().unwrap();
    assert_eq!(GameKind::of(&d), GameKind::Myth3);
    assert_eq!(&d.parameters.mesh, b"20ca");
    assert_eq!(d.parameters.time_limit, 3600);
    assert_ne!(
        d.parameters.options & M3_HOST_OBSERVER,
        0,
        "Myth III dedicated server must act as observer"
    );
    let alias = Config::parse(
        "game = \"myth3\"\ndata_dir = \"/data/myth3\"\n",
        Path::new("."),
    )
    .unwrap();
    assert_eq!(alias.kind, GameKind::Myth3);
    assert_eq!(alias.name, "Myth III Server");
    assert!(
        Config::parse(
            "game_kind = \"myth3\"\ntfl_data_words = [1, 2]\ndata_dir = \"d\"\n",
            Path::new("."),
        )
        .is_err()
    );
    assert!(
        Config::parse(
            "game_kind = \"myth3\"\ngame = \"myth3\"\ndata_dir = \"d\"\n",
            Path::new("."),
        )
        .is_err()
    );
    let with_meta = Config::parse(
        "game_kind = \"myth3\"\ndata_dir = \"/data/myth3\"\nname = \"M3 Meta\"\n\
         [metaserver]\nhost = \"127.0.0.1:6321\"\nlogin = \"m3host\"\n\
         password = \"secret\"\nroom_id = 2\nadvertised_port = 3555\n\
         allow_private_proxy_connect = true\n",
        Path::new("."),
    )
    .unwrap();
    assert_eq!(with_meta.kind, GameKind::Myth3);
    let meta = with_meta.metaserver.as_ref().unwrap();
    assert_eq!(meta.host, "127.0.0.1");
    assert_eq!(meta.port, 6321);
    assert_eq!(meta.login, "m3host");
    assert_eq!(meta.password, "secret");
    assert_eq!(meta.room_id, 2);
    assert_eq!(meta.advertised_port, Some(3555));
    assert!(meta.allow_private_proxy_connect);
}

#[test]
fn rooms_table_defaults_validation_and_limits() {
    let base = Path::new(".");
    let single = Config::parse("data_dir = \"d\"\n", base).unwrap();
    assert!(!single.rooms.enabled);
    assert_eq!(single.rooms.max_rooms, DEFAULT_MAX_ROOMS);
    assert_eq!(single.rooms.port_start, DEFAULT_ROOM_PORT_START);
    assert_eq!(single.rooms.port_end, DEFAULT_ROOM_PORT_END);
    assert_eq!(single.rooms.control_bind, DEFAULT_ROOMS_CONTROL_BIND);

    let multi = Config::parse(
        "data_dir = \"d\"\n[rooms]\nenabled = true\nmax_rooms = 4\nport_start = 4000\n\
         port_end = 4003\ncontrol_bind = \"127.0.0.1:4100\"\nidle_timeout_secs = 90\n\
         empty_reap_secs = 15\ncreate_rate_limit_per_ip = 3\npublic_host = \"play.example.com\"\n",
        base,
    )
    .unwrap();
    assert!(multi.rooms.enabled);
    assert_eq!(multi.rooms.max_rooms, 4);
    assert_eq!(multi.rooms.port_start, 4000);
    assert_eq!(multi.rooms.port_end, 4003);
    assert_eq!(multi.rooms.control_bind, "127.0.0.1:4100");
    assert_eq!(multi.rooms.idle_timeout_secs, 90);
    assert_eq!(multi.rooms.empty_reap_secs, 15);
    assert_eq!(multi.rooms.create_rate_limit_per_ip, 3);
    assert_eq!(multi.rooms.public_host.as_deref(), Some("play.example.com"));

    let clamped = Config::parse(
        "data_dir = \"d\"\n[rooms]\nenabled = true\nmax_rooms = 999\n\
         port_start = 5000\nport_end = 5100\n",
        base,
    )
    .unwrap();
    assert_eq!(clamped.rooms.max_rooms, MAX_ALLOWED_ROOMS);

    for bad in [
        "data_dir = \"d\"\n[rooms]\nenabled = true\nmax_rooms = 0\n",
        "data_dir = \"d\"\n[rooms]\nenabled = true\nmax_rooms = 4\nport_start = 4000\nport_end = 4001\n",
        "data_dir = \"d\"\n[rooms]\nenabled = true\nport_start = 4010\nport_end = 4000\n",
        "data_dir = \"d\"\n[rooms]\nenabled = true\ncontrol_bind = \"0.0.0.0:3452\"\n",
        "data_dir = \"d\"\n[rooms]\nenabled = true\npublic_host = \"https://bad/host\"\n",
        "data_dir = \"d\"\n[rooms]\nunknown = 1\n",
        "data_dir = \"d\"\n[rooms]\nenabled = true\n[metaserver]\nhost = \"127.0.0.1\"\nlogin = \"a\"\npassword = \"b\"\n",
    ] {
        assert!(Config::parse(bad, base).is_err(), "{bad}");
    }
}

#[test]
fn plugins_table_parses_opt_in_and_rejects_stock_and_invalid_values() {
    let base = Path::new(".");
    let def = Config::parse("data_dir = \"d\"\n", base).unwrap();
    assert!(!def.plugins.allow_downloads);
    assert!(!def.plugins.allow_peer_uploads);
    assert_eq!(def.plugins.max_download_mb, DEFAULT_SERVER_MAX_DOWNLOAD_MB);
    assert!(def.plugins.offered_plugins.is_none());

    let enabled = Config::parse(
        "data_dir = \"d\"\n[plugins]\nallow_downloads = true\nallow_peer_uploads = true\nmax_download_mb = 128\noffered_plugins = [\"Desert Arena\"]\n",
        base,
    )
    .unwrap();
    assert!(enabled.plugins.allow_downloads);
    assert!(enabled.plugins.allow_peer_uploads);
    assert_eq!(enabled.plugins.max_download_mb, 128);
    assert_eq!(
        enabled.plugins.offered_plugins.as_deref(),
        Some(&["Desert Arena".to_owned()][..])
    );

    for bad in [
        "data_dir = \"d\"\n[plugins]\nallow_downloads = 1\n",
        "data_dir = \"d\"\n[plugins]\nmax_download_mb = 0\n",
        "data_dir = \"d\"\n[plugins]\noffered_plugins = [\"Patch 1.5\"]\n",
        "data_dir = \"d\"\n[plugins]\noffered_plugins = [\"../secret\"]\n",
        "data_dir = \"d\"\n[plugins]\nunknown = true\n",
    ] {
        assert!(Config::parse(bad, base).is_err(), "{bad}");
    }
}

#[test]
fn effective_download_url_requires_allow_downloads_or_custom_external_url() {
    let base = Path::new(".");
    let default_off = Config::parse("data_dir = \"d\"\n", base).unwrap();
    assert_eq!(default_off.effective_download_url(), None);

    let explicit_default_off = Config::parse(
        "data_dir = \"d\"\ndownload_url = \"http://{host}:8080/plugins/\"\n",
        base,
    )
    .unwrap();
    assert_eq!(explicit_default_off.effective_download_url(), None);

    let self_public_host_off = Config::parse(
        "data_dir = \"d\"\ndownload_url = \"https://play.example.com/plugins/\"\n\
         [rooms]\nenabled = true\npublic_host = \"play.example.com\"\n",
        base,
    )
    .unwrap();
    assert_eq!(self_public_host_off.effective_download_url(), None);

    let default_on = Config::parse(
        "data_dir = \"d\"\n[plugins]\nallow_downloads = true\n",
        base,
    )
    .unwrap();
    assert_eq!(
        default_on.effective_download_url(),
        Some(DEFAULT_DOWNLOAD_URL)
    );

    let external_cdn = Config::parse(
        "data_dir = \"d\"\ndownload_url = \"https://cdn.example.com/myth-plugins/\"\n",
        base,
    )
    .unwrap();
    assert_eq!(
        external_cdn.effective_download_url(),
        Some("https://cdn.example.com/myth-plugins/")
    );
}

fn create_synthetic_myth2_install(dir: &Path) {
    use mandrake_tag::SBMonoHeader;
    use mandrake_tag::tag_files::{REQUIRED_PATCHES, TYPE_PATCH};

    std::fs::create_dir_all(dir.join("tags")).unwrap();
    std::fs::create_dir_all(dir.join("plugins")).unwrap();
    std::fs::write(dir.join("tags").join("small install"), b"synthetic").unwrap();
    let versions = [2u16, 3, 4, 5, 8];
    for (name, version) in REQUIRED_PATCHES.iter().zip(versions) {
        let mut header = vec![0u8; SBMonoHeader::SIZE];
        header[0..2].copy_from_slice(&TYPE_PATCH.to_be_bytes());
        header[2..4].copy_from_slice(&version.to_be_bytes());
        header[124..128].copy_from_slice(b"mth2");
        std::fs::write(dir.join("plugins").join(name), header).unwrap();
    }
}

fn fresh_config_test_dir(label: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "mandrake_server_cfg_{label}_{}_{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn shipped_server_example_toml_parses_cleanly() {
    let cfg = Config::parse(include_str!("../../server.example.toml"), Path::new(".")).unwrap();
    assert_eq!(cfg.kind, GameKind::Myth2);
    assert_eq!(cfg.port, DEFAULT_PORT);
    assert_eq!(cfg.name, DEFAULT_SERVER_NAME);
    assert_eq!(cfg.game.map, Some(DEFAULT_MYTH2_MAP));
    assert_eq!(cfg.game.game_type, Some(DEFAULT_MYTH2_GAME_TYPE));
    assert_eq!(
        cfg.game.time_limit_minutes,
        Some(DEFAULT_MYTH2_TIME_LIMIT_MINUTES)
    );
    assert_eq!(cfg.game.max_players, Some(DEFAULT_MYTH2_MAX_PLAYERS));
    assert_eq!(cfg.game.cooperative, Some(false));
    assert!(cfg.game.password.is_empty());
    assert!(!cfg.plugins.allow_downloads);
    assert!(!cfg.plugins.allow_peer_uploads);
    assert_eq!(cfg.effective_download_url(), None);
    let desc = cfg.description().unwrap();
    assert_eq!(&desc.parameters.mesh, b"85gi");
    assert_ne!(desc.parameters.options & HOST_OBSERVER, 0);
}

#[test]
fn is_complete_myth2_data_dir_requires_foundation_and_patches() {
    let tmp = fresh_config_test_dir("complete_m2");
    assert!(!Config::is_complete_myth2_data_dir(&tmp));

    create_synthetic_myth2_install(&tmp);
    assert!(Config::is_complete_myth2_data_dir(&tmp));

    std::fs::remove_file(tmp.join("plugins").join("Patch 1.4")).unwrap();
    assert!(!Config::is_complete_myth2_data_dir(&tmp));

    create_synthetic_myth2_install(&tmp);
    std::fs::remove_file(tmp.join("tags").join("small install")).unwrap();
    assert!(!Config::is_complete_myth2_data_dir(&tmp));

    let _ = std::fs::remove_dir_all(&tmp);
}

#[test]
fn default_myth2_config_has_expected_fields_and_readonly_fallback() {
    let tmp = fresh_config_test_dir("default_m2");
    let data_dir = tmp.join("myth2_data");
    let writable_base = tmp.join("portable");
    std::fs::create_dir_all(&writable_base).unwrap();

    let cfg = Config::default_myth2(data_dir.clone(), &writable_base);
    assert_eq!(cfg.kind, GameKind::Myth2);
    assert_eq!(cfg.data_dir, data_dir);
    assert_eq!(cfg.plugins_dir, None);
    assert_eq!(cfg.port, DEFAULT_PORT);
    assert_eq!(cfg.name, DEFAULT_SERVER_NAME);
    assert_eq!(cfg.download_url, None);
    assert!(cfg.effective_download_url().is_none());
    assert_eq!(cfg.game.map, Some(*b"85gi"));
    assert_eq!(cfg.game.game_type, Some(0));
    assert_eq!(cfg.game.time_limit_minutes, Some(10));
    assert_eq!(cfg.game.max_players, Some(16));
    assert_eq!(cfg.films_dir, writable_base.join("films"));
    assert_eq!(cfg.work_dir, writable_base.join("work"));
    let desc = cfg.description().unwrap();
    assert_eq!(&desc.parameters.mesh, b"85gi");
    assert_eq!(desc.parameters.game_type, 0);
    assert_eq!(desc.parameters.time_limit, 18000);
    assert_eq!(desc.parameters.max_players, 16);

    let missing_readonly_base = tmp.join("nonexistent_readonly_base");
    let os_cfg_base = tmp.join("os_config");
    std::fs::create_dir_all(&os_cfg_base).unwrap();
    let fallback_cfg =
        Config::default_myth2_with_os_config(data_dir, &missing_readonly_base, Some(&os_cfg_base));
    assert_eq!(
        fallback_cfg.films_dir,
        os_cfg_base.join("mandrake").join("server").join("films")
    );
    assert_eq!(
        fallback_cfg.work_dir,
        std::env::temp_dir().join("mandrake-server").join("work")
    );

    let _ = std::fs::remove_dir_all(&tmp);
}

#[test]
fn implicit_server_toml_prefers_cwd_over_portable_exe_dir() {
    let tmp = fresh_config_test_dir("implicit_toml");
    let cwd = tmp.join("cwd");
    let exe_dir = tmp.join("exe");
    std::fs::create_dir_all(&cwd).unwrap();
    std::fs::create_dir_all(&exe_dir).unwrap();

    std::fs::write(
        exe_dir.join("server.toml"),
        "data_dir = \"exe_data\"\nname = \"Exe Server\"\n[game]\nmap = \"85gi\"\n",
    )
    .unwrap();

    let inputs = DiscoveryInputs {
        cwd: Some(&cwd),
        exe_dir: Some(&exe_dir),
        os_config_base: None,
        home_dir: None,
        env_myth2_data_dir: None,
    };

    match Config::resolve_default_with(&inputs, Config::is_complete_myth2_data_dir).unwrap() {
        ResolvedConfig::LoadedFile { config, path } => {
            assert_eq!(path, exe_dir.join("server.toml"));
            assert_eq!(config.name, "Exe Server");
            assert_eq!(config.data_dir, exe_dir.join("exe_data"));
        }
        other => panic!("expected LoadedFile from exe_dir, got {other:?}"),
    }

    std::fs::write(
        cwd.join("server.toml"),
        "data_dir = \"cwd_data\"\nname = \"Cwd Server\"\n[game]\nmap = \"85gi\"\n",
    )
    .unwrap();

    match Config::resolve_default_with(&inputs, Config::is_complete_myth2_data_dir).unwrap() {
        ResolvedConfig::LoadedFile { config, path } => {
            assert_eq!(path, cwd.join("server.toml"));
            assert_eq!(config.name, "Cwd Server");
            assert_eq!(config.data_dir, cwd.join("cwd_data"));
        }
        other => panic!("expected LoadedFile from cwd, got {other:?}"),
    }

    let _ = std::fs::remove_dir_all(&tmp);
}

#[test]
fn myth2_data_discovery_follows_priority_order_and_reports_actionable_error() {
    let tmp = fresh_config_test_dir("discovery_order");
    let env_m2 = tmp.join("01_env");
    let conf_cwd_m2 = tmp.join("02_conf_cwd");
    let conf_exe_m2 = tmp.join("03_conf_exe");
    let conf_os_m2 = tmp.join("04_conf_os");
    let exe_dir = tmp.join("05_exe");
    let cwd = tmp.join("06_cwd");
    let os_cfg = tmp.join("os_cfg");
    let home = tmp.join("user_home");

    for d in [
        &env_m2,
        &conf_cwd_m2,
        &conf_exe_m2,
        &conf_os_m2,
        &exe_dir,
        &cwd,
        &exe_dir.join("data"),
        &cwd.join("data"),
    ] {
        create_synthetic_myth2_install(d);
    }
    std::fs::create_dir_all(os_cfg.join("mandrake")).unwrap();
    std::fs::create_dir_all(&home).unwrap();

    std::fs::write(
        cwd.join("mandrake.toml"),
        format!("[game]\nmyth2_data = {:?}\n", conf_cwd_m2.to_str().unwrap()),
    )
    .unwrap();
    std::fs::write(
        exe_dir.join("mandrake.toml"),
        format!("[game]\nmyth2_data = {:?}\n", conf_exe_m2.to_str().unwrap()),
    )
    .unwrap();
    std::fs::write(
        os_cfg.join("mandrake").join("mandrake.toml"),
        format!("[game]\nmyth2_data = {:?}\n", conf_os_m2.to_str().unwrap()),
    )
    .unwrap();

    let resolve = |env_override: Option<&Path>| -> PathBuf {
        let inputs = DiscoveryInputs {
            cwd: Some(&cwd),
            exe_dir: Some(&exe_dir),
            os_config_base: Some(&os_cfg),
            home_dir: Some(&home),
            env_myth2_data_dir: env_override,
        };
        match Config::resolve_default_with(&inputs, Config::is_complete_myth2_data_dir).unwrap() {
            ResolvedConfig::AutoDiscovered(cfg) => cfg.data_dir,
            other => panic!("expected AutoDiscovered, got {other:?}"),
        }
    };

    assert_eq!(resolve(Some(&env_m2)), env_m2);

    assert_eq!(resolve(None), conf_cwd_m2);
    std::fs::remove_dir_all(&conf_cwd_m2).unwrap();

    assert_eq!(resolve(None), conf_exe_m2);
    std::fs::remove_dir_all(&conf_exe_m2).unwrap();

    assert_eq!(resolve(None), conf_os_m2);
    std::fs::remove_dir_all(&conf_os_m2).unwrap();

    assert_eq!(resolve(None), exe_dir);
    std::fs::remove_dir_all(exe_dir.join("tags")).unwrap();

    assert_eq!(resolve(None), cwd);
    std::fs::remove_dir_all(cwd.join("tags")).unwrap();

    assert_eq!(resolve(None), exe_dir.join("data"));
    std::fs::remove_dir_all(exe_dir.join("data")).unwrap();

    assert_eq!(resolve(None), cwd.join("data"));
    std::fs::remove_dir_all(cwd.join("data")).unwrap();

    let empty_inputs = DiscoveryInputs {
        cwd: Some(&cwd),
        exe_dir: Some(&exe_dir),
        os_config_base: Some(&os_cfg),
        home_dir: Some(&home),
        env_myth2_data_dir: None,
    };
    let err = Config::resolve_default_with(&empty_inputs, Config::is_complete_myth2_data_dir)
        .unwrap_err()
        .to_string();
    assert!(err.contains("Myth II folder"), "{err}");
    assert!(err.contains("mandrake-launcher"), "{err}");
    assert!(err.contains("server.example.toml"), "{err}");
    assert!(err.contains("server.toml"), "{err}");

    let _ = std::fs::remove_dir_all(&tmp);
}

#[test]
fn bot_params_and_bot_policy_parse_relative_to_config_dir() {
    let base = Path::new("/srv/myth2-cfg");
    let cfg = Config::parse(
        "data_dir = \"/data/myth2\"\nbot_params = \"bots/custom.bot.toml\"\nbot_policy = \"bots/custom.policy.toml\"\n",
        base,
    )
    .unwrap();
    assert_eq!(
        cfg.bot_params,
        Some(PathBuf::from("/srv/myth2-cfg/bots/custom.bot.toml"))
    );
    assert_eq!(
        cfg.bot_policy,
        Some(PathBuf::from("/srv/myth2-cfg/bots/custom.policy.toml"))
    );

    let blank = Config::parse(
        "data_dir = \"/data/myth2\"\nbot_params = \"  \"\nbot_policy = \"\"\n",
        base,
    )
    .unwrap();
    assert_eq!(blank.bot_params, None);
    assert_eq!(blank.bot_policy, None);
}

#[test]
fn game_veterans_option_controls_veterans_bits() {
    let base = Path::new(".");

    for (kind_line, map_line) in [
        ("game_kind = \"myth2\"", "map = \"85gi\""),
        ("game_kind = \"tfl\"", ""),
        ("game_kind = \"myth3\"", ""),
    ] {
        let omitted = Config::parse(
            &format!("{kind_line}\ndata_dir = \"d\"\n[game]\n{map_line}\n"),
            base,
        )
        .unwrap();
        assert_eq!(omitted.game.veterans, None);
        let omitted_desc = omitted.description().unwrap();
        let expected_default = match omitted.kind {
            GameKind::Myth2 => {
                mandrake_session::net::host_description(
                    &mandrake_session::Text(omitted.name.as_bytes().to_vec()),
                    &mandrake_session::Text::default(),
                    0,
                )
                .parameters
                .options
            }
            GameKind::Tfl => {
                mandrake_session::net::tfl_host_description(
                    &mandrake_session::Text(omitted.name.as_bytes().to_vec()),
                    &mandrake_session::Text::default(),
                    omitted.tfl_data_words,
                )
                .parameters
                .options
            }
            GameKind::Myth3 => {
                mandrake_session::net::m3_host_description(
                    &mandrake_session::Text(omitted.name.as_bytes().to_vec()),
                    &mandrake_session::Text::default(),
                    0,
                    None,
                    PluginList::default(),
                )
                .parameters
                .options
            }
        };
        assert_eq!(
            omitted_desc.parameters.options & (VETERANS | CARRY_VETERANS),
            expected_default & (VETERANS | CARRY_VETERANS),
            "omitted veterans must preserve default for {:?}",
            omitted.kind
        );

        let disabled = Config::parse(
            &format!("{kind_line}\ndata_dir = \"d\"\n[game]\n{map_line}\nveterans = false\n"),
            base,
        )
        .unwrap();
        assert_eq!(disabled.game.veterans, Some(false));
        let disabled_desc = disabled.description().unwrap();
        assert_eq!(
            disabled_desc.parameters.options & (VETERANS | CARRY_VETERANS),
            0,
            "veterans = false must clear VETERANS and CARRY_VETERANS for {:?}",
            disabled.kind
        );

        let enabled = Config::parse(
            &format!("{kind_line}\ndata_dir = \"d\"\n[game]\n{map_line}\nveterans = true\n"),
            base,
        )
        .unwrap();
        assert_eq!(enabled.game.veterans, Some(true));
        let enabled_desc = enabled.description().unwrap();
        assert_ne!(
            enabled_desc.parameters.options & VETERANS,
            0,
            "veterans = true must set VETERANS for {:?}",
            enabled.kind
        );
    }

    assert!(
        Config::parse(
            "data_dir = \"d\"\n[game]\nmap = \"85gi\"\nveterans = \"yes\"\n",
            base,
        )
        .is_err()
    );
}

#[test]
fn unit_trading_planning_time_and_lobby_message_parse_and_apply() {
    let base = Path::new(".");

    let default_cfg = Config::parse("data_dir = \"d\"\n[game]\nmap = \"85gi\"\n", base).unwrap();
    assert_eq!(default_cfg.lobby_message, None);
    assert_eq!(default_cfg.game.unit_trading, None);
    assert_eq!(default_cfg.game.planning_time_seconds, None);

    let blank_msg = Config::parse(
        "data_dir = \"d\"\nlobby_message = \"   \"\n[game]\nmap = \"85gi\"\n",
        base,
    )
    .unwrap();
    assert_eq!(blank_msg.lobby_message, None);

    let enabled = Config::parse(
        "data_dir = \"d\"\nlobby_message = \"  Mandrake client: https://example.com  \"\n\
         [game]\nmap = \"85gi\"\nunit_trading = true\nplanning_time_seconds = 45\n",
        base,
    )
    .unwrap();
    assert_eq!(
        enabled.lobby_message.as_deref(),
        Some("Mandrake client: https://example.com")
    );
    assert_eq!(enabled.game.unit_trading, Some(true));
    assert_eq!(enabled.game.planning_time_seconds, Some(45));
    let d_enabled = enabled.description().unwrap();
    assert_ne!(d_enabled.parameters.options & UNIT_TRADING, 0);
    assert_eq!(d_enabled.parameters.planning_time, 45 * 30);

    let disabled = Config::parse(
        "data_dir = \"d\"\n[game]\nmap = \"85gi\"\nunit_trading = false\nplanning_time_seconds = 0\n",
        base,
    )
    .unwrap();
    let d_disabled = disabled.description().unwrap();
    assert_eq!(d_disabled.parameters.options & UNIT_TRADING, 0);
    assert_eq!(d_disabled.parameters.planning_time, 0);

    assert!(
        Config::parse(
            "data_dir = \"d\"\n[game]\nmap = \"85gi\"\nunit_trading = \"yes\"\n",
            base,
        )
        .is_err()
    );
    assert!(
        Config::parse(
            "data_dir = \"d\"\n[game]\nmap = \"85gi\"\nplanning_time_seconds = -1\n",
            base,
        )
        .is_err()
    );
    assert!(
        Config::parse(
            "data_dir = \"d\"\n[game]\nmap = \"85gi\"\nplanning_time_seconds = 601\n",
            base,
        )
        .is_err()
    );
    assert!(
        Config::parse(
            "data_dir = \"d\"\n[game]\nmap = \"85gi\"\nplanning_time_seconds = \"30\"\n",
            base,
        )
        .is_err()
    );
    assert!(Config::parse("data_dir = \"d\"\nlobby_message = 42\n", base).is_err());
}

#[test]
fn game_rotation_parses_valid_entries_and_rejects_invalid_ones() {
    let base = Path::new(".");

    let cfg = Config::parse(
        "data_dir = \"d\"\n\
         [game]\n\
         game_type = 0\n\
         time_limit_minutes = 10\n\
         [[game.rotation]]\n\
         map = \"85gi\"\n\
         game_type = 2\n\
         time_limit_minutes = 15\n\
         [[game.rotation]]\n\
         map = \"10ph\"\n",
        base,
    )
    .unwrap();
    assert_eq!(
        cfg.game.rotation,
        vec![
            RotationEntry {
                map: *b"85gi",
                game_type: Some(2),
                time_limit_minutes: Some(15),
                plugins: None,
            },
            RotationEntry {
                map: *b"10ph",
                game_type: None,
                time_limit_minutes: None,
                plugins: None,
            },
        ]
    );
    let desc = cfg.description().unwrap();
    assert_eq!(&desc.parameters.mesh, b"85gi");
    assert_eq!(desc.parameters.game_type, 2);
    assert_eq!(desc.parameters.time_limit, 15 * 1800);

    let fallback = Config::parse(
        "data_dir = \"d\"\n\
         [game]\n\
         game_type = 9\n\
         time_limit_minutes = 12\n\
         [[game.rotation]]\n\
         map = \"50gu\"\n",
        base,
    )
    .unwrap();
    let fallback_desc = fallback.description().unwrap();
    assert_eq!(&fallback_desc.parameters.mesh, b"50gu");
    assert_eq!(fallback_desc.parameters.game_type, 9);
    assert_eq!(fallback_desc.parameters.time_limit, 12 * 1800);

    let explicit_map = Config::parse(
        "data_dir = \"d\"\n\
         [game]\n\
         map = \"87lb\"\n\
         game_type = 0\n\
         time_limit_minutes = 8\n\
         [[game.rotation]]\n\
         map = \"85gi\"\n\
         game_type = 2\n\
         time_limit_minutes = 15\n",
        base,
    )
    .unwrap();
    let explicit_desc = explicit_map.description().unwrap();
    assert_eq!(&explicit_desc.parameters.mesh, b"87lb");
    assert_eq!(explicit_desc.parameters.game_type, 0);
    assert_eq!(explicit_desc.parameters.time_limit, 8 * 1800);

    for bad in [
        "data_dir = \"d\"\n[game]\nrotation = 123\n",
        "data_dir = \"d\"\n[[game.rotation]]\ngame_type = 0\n",
        "data_dir = \"d\"\n[[game.rotation]]\nmap = \"abc\"\n",
        "data_dir = \"d\"\n[[game.rotation]]\nmap = \"abcde\"\n",
        "data_dir = \"d\"\n[[game.rotation]]\nmap = \"85 g\"\n",
        "data_dir = \"d\"\n[[game.rotation]]\nmap = \"85g\u{00e9}\"\n",
        "data_dir = \"d\"\n[[game.rotation]]\nmap = \"85gi\"\ngame_type = -1\n",
        "data_dir = \"d\"\n[[game.rotation]]\nmap = \"85gi\"\ngame_type = 16\n",
        "data_dir = \"d\"\n[[game.rotation]]\nmap = \"85gi\"\ntime_limit_minutes = 0\n",
        "data_dir = \"d\"\n[[game.rotation]]\nmap = \"85gi\"\ntime_limit_minutes = 241\n",
        "data_dir = \"d\"\n[[game.rotation]]\nmap = \"85gi\"\nunknown = 1\n",
    ] {
        assert!(Config::parse(bad, base).is_err(), "{bad}");
    }
}

fn write_synthetic_myth2_plugin(
    path: &Path,
    header_name: &str,
    url: &str,
    checksum: u32,
    file_type: i16,
) {
    use mandrake_tag::header::{SBMonoHeader, encode_c_string};
    let header = SBMonoHeader {
        r#type: file_type,
        version: 1,
        name: encode_c_string(header_name),
        description: encode_c_string(url),
        entry_tag_count: 0,
        tag_list_count: 0,
        checksum: checksum.to_be_bytes(),
        flags: 1,
        size: 0,
        header_checksum: [0; 4],
        padding: [0; 4],
        signature: SBMonoHeader::SIG_MTH2,
    };
    let mut out = Vec::new();
    header.write(&mut out).unwrap();
    std::fs::write(path, out).unwrap();
}

#[test]
fn game_plugins_and_rotation_plugins_parse_and_validate() {
    let base = Path::new(".");

    let cfg = Config::parse(
        "data_dir = \"d\"\n\
         [game]\n\
         plugins = [\"WWII Heroes 1.5\", \"WWII: Recon Deluxe\"]\n\
         [[game.rotation]]\n\
         map = \"85gi\"\n\
         [[game.rotation]]\n\
         map = \"10ph\"\n\
         plugins = [\"Other Mod\"]\n\
         [[game.rotation]]\n\
         map = \"50gu\"\n\
         plugins = []\n",
        base,
    )
    .unwrap();
    assert_eq!(
        cfg.game.plugins,
        vec![
            "WWII Heroes 1.5".to_owned(),
            "WWII: Recon Deluxe".to_owned()
        ]
    );
    assert_eq!(cfg.game.rotation[0].plugins, None);
    assert_eq!(
        cfg.game.rotation[1].plugins,
        Some(vec!["Other Mod".to_owned()])
    );
    assert_eq!(cfg.game.rotation[2].plugins, Some(Vec::new()));

    let too_many: Vec<String> = (0..MAX_PLUGINS).map(|i| format!("\"P{i}\"")).collect();
    let too_many_toml = format!(
        "data_dir = \"d\"\n[game]\nmap = \"85gi\"\nplugins = [{}]\n",
        too_many.join(", ")
    );
    for bad in [
        "data_dir = \"d\"\n[game]\nmap = \"85gi\"\nplugins = \"ModA\"\n",
        "data_dir = \"d\"\n[game]\nmap = \"85gi\"\nplugins = [123]\n",
        "data_dir = \"d\"\n[game]\nmap = \"85gi\"\nplugins = [\"\"]\n",
        "data_dir = \"d\"\n[game]\nmap = \"85gi\"\nplugins = [\"   \"]\n",
        "data_dir = \"d\"\n[game]\nmap = \"85gi\"\nplugins = [\"Bad\\nName\"]\n",
        too_many_toml.as_str(),
        "data_dir = \"d\"\n[[game.rotation]]\nmap = \"85gi\"\nplugins = \"ModA\"\n",
        "data_dir = \"d\"\n[[game.rotation]]\nmap = \"85gi\"\nplugins = [\"\"]\n",
        "game_kind = \"tfl\"\ndata_dir = \"d\"\n[game]\nplugins = [\"ModA\"]\n",
        "game_kind = \"myth3\"\ndata_dir = \"d\"\n[game]\nplugins = []\n",
        "game_kind = \"tfl\"\ndata_dir = \"d\"\n[[game.rotation]]\nmap = \"58cm\"\nplugins = [\"A\", \"B\"]\n",
    ] {
        assert!(Config::parse(bad, base).is_err(), "{bad}");
    }
}

#[test]
fn game_plugins_resolve_checksums_and_fail_cleanly_when_missing() {
    use mandrake_tag::tag_files::{TYPE_PATCH, TYPE_PLUGIN};

    let tmp = fresh_config_test_dir("game_plugins");
    let plugins_dir = tmp.join("plugins");
    std::fs::create_dir_all(&plugins_dir).unwrap();

    write_synthetic_myth2_plugin(
        &plugins_dir.join("WWII Heroes 1.5"),
        "WWII Heroes Internal",
        "http://example.com/ww2",
        0x1234_5678,
        TYPE_PLUGIN,
    );
    write_synthetic_myth2_plugin(
        &plugins_dir.join("recon_deluxe.tag"),
        "WWII: Recon Deluxe",
        "http://example.com/recon",
        0x9abc_def0,
        TYPE_PLUGIN,
    );
    write_synthetic_myth2_plugin(
        &plugins_dir.join("Patch 1.5"),
        "Patch 1.5",
        "",
        0xdead_beef,
        TYPE_PATCH,
    );

    let cfg = Config::parse(
        &format!(
            "data_dir = {:?}\n\
             [game]\n\
             map = \"85gi\"\n\
             plugins = [\"wwii heroes 1.5\", \"WWII: Recon Deluxe\"]\n",
            tmp.to_str().unwrap()
        ),
        Path::new("."),
    )
    .unwrap();
    let desc = cfg.description().unwrap();
    assert_eq!(desc.parameters.plugin_count as usize, desc.plugins.0.len());
    let mut active = desc.plugins.clone();
    active.remove_gameplay_versions();
    assert_eq!(active.0.len(), 2);
    assert_eq!(active.0[0].name, b"WWII Heroes 1.5");
    assert_eq!(active.0[0].checksum, 0x1234_5678);
    assert_eq!(active.0[0].url, b"http://example.com/ww2");
    assert_eq!(active.0[1].name, b"recon_deluxe.tag");
    assert_eq!(active.0[1].checksum, 0x9abc_def0);
    assert_eq!(active.0[1].url, b"http://example.com/recon");

    let by_stem = Config::parse(
        &format!(
            "data_dir = {:?}\n\
             [game]\n\
             map = \"85gi\"\n\
             plugins = [\"recon_deluxe\"]\n",
            tmp.to_str().unwrap()
        ),
        Path::new("."),
    )
    .unwrap();
    let mut stem_active = by_stem.description().unwrap().plugins;
    stem_active.remove_gameplay_versions();
    assert_eq!(stem_active.0.len(), 1);
    assert_eq!(stem_active.0[0].name, b"recon_deluxe.tag");
    assert_eq!(stem_active.0[0].checksum, 0x9abc_def0);

    let first_rot_vanilla = Config::parse(
        &format!(
            "data_dir = {:?}\n\
             [game]\n\
             plugins = [\"WWII Heroes 1.5\"]\n\
             [[game.rotation]]\n\
             map = \"85gi\"\n\
             plugins = []\n",
            tmp.to_str().unwrap()
        ),
        Path::new("."),
    )
    .unwrap();
    let mut vanilla_active = first_rot_vanilla.description().unwrap().plugins;
    vanilla_active.remove_gameplay_versions();
    assert!(vanilla_active.0.is_empty());

    let missing = Config::parse(
        &format!(
            "data_dir = {:?}\n\
             [game]\n\
             map = \"85gi\"\n\
             plugins = [\"Does Not Exist\"]\n",
            tmp.to_str().unwrap()
        ),
        Path::new("."),
    )
    .unwrap();
    let err = missing.description().unwrap_err().to_string();
    assert!(err.contains("Does Not Exist"), "{err}");

    let patch_only = Config::parse(
        &format!(
            "data_dir = {:?}\n\
             [game]\n\
             map = \"85gi\"\n\
             plugins = [\"Patch 1.5\"]\n",
            tmp.to_str().unwrap()
        ),
        Path::new("."),
    )
    .unwrap();
    assert!(patch_only.description().is_err());

    let mut base_desc = mandrake_session::net::host_description(
        &mandrake_session::Text(b"Base".to_vec()),
        &mandrake_session::Text::default(),
        0,
    );
    base_desc.parameters.mesh = *b"85gi";
    base_desc.plugins = mandrake_session::net::plugins_for_map(&[Plugin {
        checksum: 0x1122_3344,
        name: b"Kept Plugin".to_vec(),
        url: Vec::new(),
    }]);
    base_desc.parameters.plugin_count = base_desc.plugins.0.len() as u16;
    let desc_path = tmp.join("base.desc");
    let wire = mandrake_net::wire::Message::new(0, 0, base_desc.to_body());
    std::fs::write(&desc_path, wire.encode().unwrap()).unwrap();

    let kept_cfg = Config::parse(
        &format!(
            "data_dir = {:?}\n[game]\ndescription_file = {:?}\n",
            tmp.to_str().unwrap(),
            desc_path.to_str().unwrap()
        ),
        Path::new("."),
    )
    .unwrap();
    let mut kept_active = kept_cfg.description().unwrap().plugins;
    kept_active.remove_gameplay_versions();
    assert_eq!(kept_active.0.len(), 1);
    assert_eq!(kept_active.0[0].name, b"Kept Plugin");
    assert_eq!(kept_active.0[0].checksum, 0x1122_3344);

    let _ = std::fs::remove_dir_all(&tmp);
}
