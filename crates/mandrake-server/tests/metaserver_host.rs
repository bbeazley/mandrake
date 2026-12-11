mod support;

use std::path::Path;

use mandrake_net::metaserver::wire::DEFAULT_LOGIN_PORT;
use mandrake_server::config::Config;

#[test]
fn config_parsing_validation_and_password_redaction() {
    let base = Path::new(".");

    let plain = Config::parse("data_dir = \"d\"\n", base).unwrap();
    assert!(plain.metaserver.is_none());

    let defaults = Config::parse(
        "data_dir = \"d\"\n[metaserver]\nhost = \"127.0.0.1\"\n",
        base,
    )
    .unwrap();
    let meta = defaults.metaserver.as_ref().unwrap();
    assert_eq!(meta.host, "127.0.0.1");
    assert_eq!(meta.port, DEFAULT_LOGIN_PORT);
    assert_eq!(meta.login, "");
    assert_eq!(meta.password, "");
    assert_eq!(meta.room_id, 0);
    assert_eq!(meta.advertised_port, None);
    assert!(!meta.allow_private_proxy_connect);

    let host_port = Config::parse(
        "data_dir = \"d\"\n[metaserver]\nhost = \"127.0.0.1:7777\"\n\
         login = \"bot\"\npassword = \"super-secret-password\"\nroom_id = 3\n\
         advertised_port = 4000\nallow_private_proxy_connect = true\n",
        base,
    )
    .unwrap();
    let meta = host_port.metaserver.as_ref().unwrap();
    assert_eq!(meta.host, "127.0.0.1");
    assert_eq!(meta.port, 7777);
    assert_eq!(meta.login, "bot");
    assert_eq!(meta.password, "super-secret-password");
    assert_eq!(meta.room_id, 3);
    assert_eq!(meta.advertised_port, Some(4000));
    assert!(meta.allow_private_proxy_connect);

    let dbg_cfg = format!("{host_port:?}");
    let dbg_meta = format!("{meta:?}");
    assert!(!dbg_cfg.contains("super-secret-password"));
    assert!(!dbg_meta.contains("super-secret-password"));
    assert!(dbg_meta.contains("<redacted>"));

    let port_override = Config::parse(
        "data_dir = \"d\"\n[metaserver]\nhost = \"127.0.0.1\"\nport = 8888\n",
        base,
    )
    .unwrap();
    assert_eq!(port_override.metaserver.as_ref().unwrap().port, 8888);

    assert!(
        Config::parse(
            "game_kind = \"tfl\"\ndata_dir = \"d\"\n[metaserver]\nhost = \"127.0.0.1\"\n",
            base
        )
        .is_err(),
        "TFL must reject [metaserver]"
    );
    assert!(
        Config::parse(
            "game_kind = \"myth3\"\ndata_dir = \"d\"\n[metaserver]\nhost = \"127.0.0.1\"\n",
            base
        )
        .is_err(),
        "Myth III must reject [metaserver]"
    );
    assert!(
        Config::parse("data_dir = \"d\"\n[metaserver]\nhost = \"\"\n", base).is_err(),
        "empty host must be rejected"
    );
    assert!(
        Config::parse("data_dir = \"d\"\n[metaserver]\nhost = \"   \"\n", base).is_err(),
        "whitespace host must be rejected"
    );
    assert!(
        Config::parse("data_dir = \"d\"\n[metaserver]\nroom_id = 0\n", base).is_err(),
        "missing host must be rejected"
    );
    assert!(
        Config::parse(
            "data_dir = \"d\"\n[metaserver]\nhost = \"127.0.0.1\"\nport = 0\n",
            base
        )
        .is_err()
    );
    assert!(
        Config::parse(
            "data_dir = \"d\"\n[metaserver]\nhost = \"127.0.0.1\"\nadvertised_port = 0\n",
            base
        )
        .is_err()
    );
    assert!(
        Config::parse(
            "data_dir = \"d\"\n[metaserver]\nhost = \"127.0.0.1\"\nunknown_key = 1\n",
            base
        )
        .is_err()
    );
}
