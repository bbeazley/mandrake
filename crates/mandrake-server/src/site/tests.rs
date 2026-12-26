use std::fs;
use std::time::{Duration, Instant};

use super::files::{M3CacheKey, m3_plugin_cache, read_bounded_balance_overlay};
use super::*;
use crate::http::percent_decode;

fn answer(
    config: &SiteConfig,
    path: &str,
    if_none_match: Option<&str>,
    accept_encoding: Option<&str>,
) -> Option<Reply> {
    answer_range(config, path, if_none_match, accept_encoding, None)
}

fn site(tag: &str) -> (SiteConfig, PathBuf) {
    let base = std::env::temp_dir().join(format!("m2-site-{}-{tag}", std::process::id()));
    let _ = fs::remove_dir_all(&base);
    for d in ["web/pkg", "web/js", "game/tags", "plugins"] {
        fs::create_dir_all(base.join(d)).unwrap();
    }
    fs::write(base.join("web/index.html"), "<!doctype html>").unwrap();
    fs::write(base.join("web/client.js"), "1").unwrap();
    fs::write(base.join("web/pkg/mandrake_web_bg.wasm"), "\0asm").unwrap();
    fs::write(base.join("game/tags/small install"), "tags").unwrap();
    fs::write(base.join("game/secret.txt"), "no").unwrap();
    fs::write(base.join("plugins/Patch 1.2"), "p").unwrap();
    fs::write(base.join("plugins/.hidden"), "h").unwrap();
    fs::create_dir_all(base.join("plugins/folder")).unwrap();
    (
        SiteConfig {
            web_root: Some(base.join("web")),
            game_dir: Some(base.join("game")),
            plugins_dir: Some(base.join("plugins")),
            ..SiteConfig::default()
        },
        base,
    )
}

fn text(r: &Reply) -> String {
    match r {
        Reply::File { head, .. } | Reply::Bytes { head, .. } | Reply::Part { head, .. } => {
            String::from_utf8_lossy(head).into_owned()
        }
    }
}

#[test]
fn the_site_serves_the_client_and_the_mounted_game_only() {
    let (c, base) = site("plain");
    let page = answer(&c, "/", None, None).unwrap();
    assert_eq!(page.status(), "200");
    assert!(text(&page).contains("Content-Type: text/html"));
    assert!(text(&page).contains("Cache-Control: no-cache"));
    let wasm = answer(&c, "/pkg/mandrake_web_bg.wasm", None, None).unwrap();
    assert!(text(&wasm).contains("Content-Type: application/wasm"));
    let js = answer(&c, "/client.js?x=1", None, None).unwrap();
    assert!(text(&js).contains("text/javascript"));
    let tags = answer(&c, "/game/tags/small%20install", None, None).unwrap();
    assert_eq!(tags.status(), "200");
    assert!(text(&tags).contains("Cache-Control: no-store"));
    assert!(matches!(&tags, Reply::File { path, .. } if path.ends_with("tags/small install")));
    let etag = text(&tags)
        .lines()
        .find_map(|l| l.strip_prefix("ETag: ").map(str::to_string))
        .unwrap();
    let again = answer(&c, "/game/tags/small%20install", Some(&etag), None).unwrap();
    assert_eq!(again.status(), "304");
    for bad in [
        "/game/tags/..%2Fsecret.txt",
        "/game/tags/../secret.txt",
        "/game/secret.txt",
        "/game/plugins/.hidden",
        "/game/plugins/folder",
        "/game/plugins/%2e%2e",
        "/game/tags/%zz",
        "/pkg/..",
    ] {
        assert_eq!(
            answer(&c, bad, None, None)
                .map(|r| r.status().to_string())
                .as_deref(),
            Some("404"),
            "{bad}"
        );
    }
    assert_eq!(answer(&c, "/myth2-ws", None, None), None);
    assert_eq!(answer(&c, "/healthz", None, None), None);
    assert_eq!(answer(&c, "/a/b/c", None, None), None);
    let list = game_list(&c);
    assert!(
        list.starts_with("[{\"path\":\"tags/small install\",\"size\":4,\"version\":\""),
        "{list}"
    );
    assert!(
        list.contains("{\"path\":\"plugins/Patch 1.2\",\"size\":1,"),
        "{list}"
    );
    assert!(!list.contains("hidden") && !list.contains("folder") && !list.contains("secret"));
    assert_eq!(answer(&SiteConfig::default(), "/", None, None), None);
    assert_eq!(
        answer(&SiteConfig::default(), "/game/list", None, None),
        None
    );
    fs::remove_dir_all(base).unwrap();
}

#[test]
fn the_site_serves_tfl_tags_and_local_groups_but_not_its_films() {
    let (mut c, base) = site("tfl");
    for no in ["/game/tfl/list", "/game/tfl/tags/TAGS.GOR"] {
        assert_eq!(answer(&c, no, None, None).unwrap().status(), "404", "{no}");
    }
    let tfl = base.join("tfl");
    for d in ["tags/Local/stli", "tags/Local/RECO"] {
        fs::create_dir_all(tfl.join(d)).unwrap();
    }
    fs::write(tfl.join("tags/TAGS.GOR"), "gor").unwrap();
    fs::write(tfl.join("tags/Local/stli/inns"), "stli").unwrap();
    fs::write(tfl.join("tags/Local/RECO/LAST RECORDING"), "film").unwrap();
    fs::write(tfl.join("secret.txt"), "no").unwrap();
    c.tfl_dir = Some(tfl);
    let list = answer(&c, "/game/tfl/list", None, None).unwrap();
    let Reply::Bytes { body, .. } = &list else {
        panic!("{list:?}")
    };
    let body = String::from_utf8_lossy(body);
    assert!(body.contains("\"tags/TAGS.GOR\""), "{body}");
    assert!(body.contains("\"tags/Local/stli/inns\""), "{body}");
    assert!(!body.contains("RECO"), "{body}");
    for ok in ["/game/tfl/tags/TAGS.GOR", "/game/tfl/tags/Local/stli/inns"] {
        assert_eq!(answer(&c, ok, None, None).unwrap().status(), "200", "{ok}");
    }
    for no in [
        "/game/tfl/tags/Local/RECO/LAST%20RECORDING",
        "/game/tfl/tags/..%2Fsecret.txt",
        "/game/tfl/tags/Local/..%2F..%2F/secret.txt",
        "/game/tfl/secret.txt",
        "/game/tfl/tags/Local",
    ] {
        assert_eq!(answer(&c, no, None, None).unwrap().status(), "404", "{no}");
    }
    let Reply::Bytes { body, .. } = answer(&c, "/game/list", None, None).unwrap() else {
        panic!()
    };
    assert!(!String::from_utf8_lossy(&body).contains("GOR"));
    let _ = fs::remove_dir_all(&base);
}

fn header(r: &Reply, name: &str) -> Option<String> {
    text(r)
        .lines()
        .find_map(|l| l.strip_prefix(name).map(str::to_string))
}

#[test]
fn a_pre_compressed_copy_goes_to_a_client_that_accepts_it_and_the_plain_file_otherwise() {
    let (c, base) = site("coded");
    let pkg = base.join("web/pkg");
    fs::write(pkg.join("mandrake_web_bg.wasm.gz"), "gz").unwrap();
    fs::write(pkg.join("mandrake_web_bg.wasm.br"), "b").unwrap();
    let wasm = "/pkg/mandrake_web_bg.wasm";
    let sent = |r: &Reply| match r {
        Reply::File { path, .. } => path.file_name().unwrap().to_string_lossy().into_owned(),
        _ => panic!("not a file"),
    };
    let br = answer(&c, wasm, None, Some("gzip, deflate, br, zstd")).unwrap();
    assert_eq!(sent(&br), "mandrake_web_bg.wasm.br");
    assert_eq!(header(&br, "Content-Encoding: ").as_deref(), Some("br"));
    assert_eq!(
        header(&br, "Content-Type: ").as_deref(),
        Some("application/wasm")
    );
    assert_eq!(header(&br, "Content-Length: ").as_deref(), Some("1"));
    assert_eq!(header(&br, "Vary: ").as_deref(), Some("Accept-Encoding"));
    let gz = answer(&c, wasm, None, Some("gzip;q=1.0, br;q=0")).unwrap();
    assert_eq!(sent(&gz), "mandrake_web_bg.wasm.gz");
    assert_eq!(header(&gz, "Content-Encoding: ").as_deref(), Some("gzip"));
    assert_eq!(header(&gz, "Content-Length: ").as_deref(), Some("2"));
    assert_eq!(
        sent(&answer(&c, wasm, None, Some("*")).unwrap()),
        "mandrake_web_bg.wasm.br"
    );
    for ae in [
        None,
        Some("identity"),
        Some("deflate"),
        Some("br;q=0, gzip;q=0"),
    ] {
        let plain = answer(&c, wasm, None, ae).unwrap();
        assert_eq!(sent(&plain), "mandrake_web_bg.wasm", "{ae:?}");
        assert_eq!(header(&plain, "Content-Encoding: "), None);
        assert_eq!(header(&plain, "Content-Length: ").as_deref(), Some("4"));
        assert_eq!(header(&plain, "Vary: ").as_deref(), Some("Accept-Encoding"));
    }
    let etag = header(&br, "ETag: ").unwrap();
    assert!(etag.ends_with("-br\""), "{etag}");
    assert_eq!(
        answer(&c, wasm, Some(&etag), Some("br")).unwrap().status(),
        "304"
    );
    assert_eq!(
        answer(&c, wasm, Some(&etag), Some("gzip"))
            .unwrap()
            .status(),
        "200"
    );
    assert_eq!(answer(&c, wasm, Some(&etag), None).unwrap().status(), "200");
    let js = answer(&c, "/client.js", None, Some("br, gzip")).unwrap();
    assert_eq!(header(&js, "Content-Encoding: "), None);
    assert_eq!(header(&js, "Vary: "), None);
    let old = std::time::SystemTime::now() - std::time::Duration::from_secs(3600);
    for copy in ["mandrake_web_bg.wasm.br", "mandrake_web_bg.wasm.gz"] {
        fs::File::options()
            .write(true)
            .open(pkg.join(copy))
            .unwrap()
            .set_modified(old)
            .unwrap();
    }
    let stale = answer(&c, wasm, None, Some("br, gzip")).unwrap();
    assert_eq!(sent(&stale), "mandrake_web_bg.wasm");
    assert_eq!(header(&stale, "Vary: "), None);
    fs::remove_dir_all(base).unwrap();
}

fn plugin(path: &Path, checksum: u32, body: &[u8]) {
    let mut b = vec![0u8; 128];
    b[0..2].copy_from_slice(&1i16.to_be_bytes());
    b[0x68..0x6c].copy_from_slice(&checksum.to_be_bytes());
    b[124..128].copy_from_slice(b"mth2");
    b.extend_from_slice(body);
    fs::write(path, b).unwrap();
}

#[test]
fn plugins_download_by_checksum_with_ranges() {
    let (mut c, base) = site("downloads");
    let dir = base.join("plugins");
    plugin(&dir.join("Wanted"), 0x1234_abcd, b"0123456789");
    plugin(&dir.join("Other"), 0x0bad_f00d, b"x");
    c.downloads_dir = Some(dir.clone());
    assert_eq!(answer(&c, "/plugins/1234abcd", None, None), None);
    c.allow_downloads = Some(true);
    let whole = answer(&c, "/plugins/1234abcd", None, None).unwrap();
    assert_eq!(whole.status(), "200");
    assert!(
        matches!(&whole, Reply::Part { path, start: 0, len: 138, .. } if path.ends_with("Wanted"))
    );
    assert_eq!(header(&whole, "Accept-Ranges: ").as_deref(), Some("bytes"));
    assert_eq!(header(&whole, "Content-Length: ").as_deref(), Some("138"));
    let r = |range: &str| answer_range(&c, "/plugins/1234ABCD", None, None, Some(range)).unwrap();
    let part = r("bytes=100-");
    assert_eq!(part.status(), "206");
    assert!(matches!(
        part,
        Reply::Part {
            start: 100,
            len: 38,
            ..
        }
    ));
    assert_eq!(
        header(&part, "Content-Range: ").as_deref(),
        Some("bytes 100-137/138")
    );
    assert!(matches!(
        r("bytes=0-9"),
        Reply::Part {
            start: 0,
            len: 10,
            ..
        }
    ));
    assert_eq!(r("bytes=138-").status(), "416");
    assert_eq!(
        header(&r("bytes=500-"), "Content-Range: ").as_deref(),
        Some("bytes */138")
    );
    assert_eq!(r("bytes=-5").status(), "200");
    for bad in [
        "/plugins/00000000",
        "/plugins/1234abc",
        "/plugins/zzzzzzzz",
        "/plugins/..",
        "/plugins/a/b",
    ] {
        assert_ne!(
            answer(&c, bad, None, None)
                .map(|r| r.status().to_string())
                .as_deref(),
            Some("200"),
            "{bad}"
        );
    }
    assert_eq!(
        answer(&c, "/plugins/00000000", None, None)
            .unwrap()
            .status(),
        "404"
    );
    c.offered_plugins = Some(vec!["Other".into()]);
    assert_eq!(
        answer(&c, "/plugins/1234abcd", None, None)
            .unwrap()
            .status(),
        "404"
    );
    assert_eq!(
        answer(&c, "/plugins/0badf00d", None, None)
            .unwrap()
            .status(),
        "200"
    );
    c.downloads_dir = None;
    assert_eq!(answer(&c, "/plugins/0badf00d", None, None), None);
    fs::remove_dir_all(base).unwrap();
}

#[test]
fn api_plugins_alias_serves_custom_and_excludes_stock_or_patch_archives() {
    let (mut c, base) = site("api-plugins");
    let dir = base.join("plugins");
    plugin(&dir.join("Custom Map"), 0x1234_abcd, b"payload-data");
    plugin(&dir.join("Patch 1.5"), 0xa45c_5dba, b"patch");
    plugin(&dir.join("small install"), 0x2222_3333, b"foundation");
    plugin(&dir.join("Patch 1.8.5 Unity"), 0x4444_5555, b"unity");

    let mut disguised_hdr = vec![0u8; 138];
    disguised_hdr[0..2].copy_from_slice(&1i16.to_be_bytes());
    disguised_hdr[0x04..0x0d].copy_from_slice(b"Patch 1.4");
    disguised_hdr[0x68..0x6c].copy_from_slice(&0x7777_8888u32.to_be_bytes());
    disguised_hdr[124..128].copy_from_slice(b"mth2");
    fs::write(dir.join("Renamed Patch"), disguised_hdr).unwrap();

    c.downloads_dir = Some(dir);
    assert_eq!(answer(&c, "/api/plugins/1234abcd", None, None), None);
    c.allow_downloads = Some(true);
    let api_ok = answer(&c, "/api/plugins/1234abcd", None, None).unwrap();
    assert_eq!(api_ok.status(), "200");
    assert!(header(&api_ok, "X-Plugin-Sha256: ").is_some());
    assert_eq!(
        header(&api_ok, "X-Plugin-Name: ").as_deref(),
        Some("Custom Map")
    );

    let api_part =
        answer_range(&c, "/api/plugins/1234abcd", None, None, Some("bytes=0-3")).unwrap();
    assert_eq!(api_part.status(), "206");

    for blocked in [
        "a45c5dba", "22223333", "44445555", "77778888", "ffffffff", "00000000",
    ] {
        assert_eq!(
            answer(&c, &format!("/plugins/{blocked}"), None, None)
                .unwrap()
                .status(),
            "404",
            "stock/patch checksum {blocked} must be refused on /plugins/"
        );
        assert_eq!(
            answer(&c, &format!("/api/plugins/{blocked}"), None, None)
                .unwrap()
                .status(),
            "404",
            "stock/patch checksum {blocked} must be refused on /api/plugins/"
        );
    }

    c.allow_downloads = Some(false);
    assert_eq!(answer(&c, "/api/plugins/1234abcd", None, None), None);
    fs::remove_dir_all(base).unwrap();
}

#[cfg(unix)]
#[test]
fn dangling_symlink_does_not_empty_lists_or_break_plugins() {
    let (mut c, base) = site("dangling");
    std::os::unix::fs::symlink(base.join("missing"), base.join("game/tags/broken")).unwrap();
    std::os::unix::fs::symlink(base.join("missing"), base.join("plugins/broken")).unwrap();
    plugin(&base.join("plugins/Good"), 0xfeed_beef, b"ok");
    c.downloads_dir = Some(base.join("plugins"));
    c.allow_downloads = Some(true);
    let list = game_list(&c);
    assert!(list.contains("\"tags/small install\""), "{list}");
    assert!(list.contains("\"plugins/Patch 1.2\""), "{list}");
    assert!(!list.contains("broken"), "{list}");
    let dl = answer(&c, "/plugins/feedbeef", None, None).unwrap();
    assert_eq!(dl.status(), "200");
    fs::remove_dir_all(base).unwrap();
}

#[test]
fn game_and_plugin_files_never_use_precompressed_siblings() {
    let (mut c, base) = site("no-game-gz");
    let tfl = base.join("tfl");
    fs::create_dir_all(tfl.join("tags")).unwrap();
    fs::write(tfl.join("tags/TAGS.GOR"), "plain").unwrap();
    fs::write(tfl.join("tags/TAGS.GOR.gz"), "gz").unwrap();
    fs::write(base.join("game/tags/small install.br"), "br").unwrap();
    fs::write(base.join("plugins/Patch 1.2.gz"), "gz").unwrap();
    c.tfl_dir = Some(tfl);
    for (url, expected_name) in [
        ("/game/tags/small%20install", "small install"),
        ("/game/plugins/Patch%201.2", "Patch 1.2"),
        ("/game/tfl/tags/TAGS.GOR", "TAGS.GOR"),
    ] {
        let reply = answer(&c, url, None, Some("br, gzip")).unwrap();
        assert_eq!(reply.status(), "200", "{url}");
        assert_eq!(header(&reply, "Content-Encoding: "), None, "{url}");
        assert_eq!(header(&reply, "Vary: "), None, "{url}");
        assert!(
            matches!(&reply, Reply::File { path, .. } if path.file_name().and_then(|n| n.to_str()) == Some(expected_name)),
            "{url}: {reply:?}"
        );
    }
    fs::remove_dir_all(base).unwrap();
}

#[test]
fn percent_decode_rejects_signed_hex() {
    assert_eq!(percent_decode("%20").as_deref(), Some(" "));
    assert_eq!(percent_decode("%+1"), None);
    assert_eq!(percent_decode("%-1"), None);
    let (c, base) = site("signed-pct");
    assert_eq!(
        answer(&c, "/game/tags/%+1", None, None).unwrap().status(),
        "404"
    );
    fs::remove_dir_all(base).unwrap();
}

#[test]
fn plugin_cache_invalidates_on_replace_and_removal() {
    let (mut c, base) = site("plugin-cache");
    let dir = base.join("plugins");
    let p = dir.join("Pack");
    plugin(&p, 0x1122_3344, b"first");
    c.downloads_dir = Some(dir.clone());
    assert_eq!(offered_plugin(&c, 0x1122_3344), None);
    c.allow_downloads = Some(true);
    assert_eq!(offered_plugin(&c, 0x1122_3344), Some(p.clone()));
    assert_eq!(offered_plugin(&c, 0x1122_3344), Some(p.clone()));
    plugin(&p, 0x5566_7788, b"second-longer");
    assert_eq!(offered_plugin(&c, 0x1122_3344), None);
    assert_eq!(offered_plugin(&c, 0x5566_7788), Some(p.clone()));
    fs::remove_file(&p).unwrap();
    assert_eq!(offered_plugin(&c, 0x5566_7788), None);
    fs::remove_dir_all(base).unwrap();
}

fn synthetic_tfl_gor(name: &str, tags: &[(&[u8; 4], &[u8; 4], &[u8])]) -> Vec<u8> {
    let mut out = vec![0u8; mandrake_tag::tfl::gor::GorHeader::DATA_START as usize];
    let mut dir = Vec::new();
    for (group, id, data) in tags {
        let mut e = [0u8; mandrake_tag::tfl::gor::GorTagHeader::SIZE];
        e[..4].copy_from_slice(&id[..]);
        e[0x20..0x24].copy_from_slice(&group[..]);
        e[0x24..0x28].copy_from_slice(&id[..]);
        e[0x2a..0x2c].copy_from_slice(&1u16.to_be_bytes());
        e[0x30..0x34].copy_from_slice(&(out.len() as u32).to_be_bytes());
        e[0x34..0x38].copy_from_slice(&(data.len() as u32).to_be_bytes());
        e[0x3c..0x40].copy_from_slice(b"myth");
        out.extend_from_slice(data);
        dir.extend_from_slice(&e);
    }
    let dir_off = out.len() as u32;
    out[0..2].copy_from_slice(&1u16.to_be_bytes());
    out[2..4].copy_from_slice(&1u16.to_be_bytes());
    let nb = name.as_bytes();
    let n = nb.len().min(31);
    out[4..4 + n].copy_from_slice(&nb[..n]);
    out[0x28..0x2c].copy_from_slice(&dir_off.to_be_bytes());
    out[0x2c..0x2e].copy_from_slice(&(tags.len() as u16).to_be_bytes());
    out[0x2e..0x30].copy_from_slice(&64u16.to_be_bytes());
    out.extend_from_slice(&dir);
    out
}

#[test]
fn the_site_lists_and_serves_valid_tfl_plugins_safely() {
    let (mut c, base) = site("tfl-plugins");
    let tfl = base.join("tfl");
    let plugins_dir = tfl.join("tags/plugins");
    fs::create_dir_all(plugins_dir.join("nested")).unwrap();
    let valid = synthetic_tfl_gor("Custom Pack", &[(b"mesh", b"cust", b"payload")]);
    fs::write(plugins_dir.join("Custom Pack.gor"), &valid).unwrap();
    fs::write(plugins_dir.join("UPPER.GOR"), &valid).unwrap();
    fs::write(plugins_dir.join(".hidden.gor"), &valid).unwrap();
    fs::write(plugins_dir.join("not_a_gor.gor"), b"garbage").unwrap();
    fs::write(plugins_dir.join("no_ext"), &valid).unwrap();
    fs::write(plugins_dir.join("partial.gor.part"), &valid).unwrap();
    fs::write(tfl.join("tags/secret.gor"), &valid).unwrap();
    c.tfl_dir = Some(tfl);

    let Reply::Bytes { body, .. } = answer(&c, "/game/tfl/list", None, None).unwrap() else {
        panic!("expected list bytes");
    };
    let list = String::from_utf8_lossy(&body);
    assert!(list.contains("\"tags/plugins/Custom Pack.gor\""), "{list}");
    assert!(list.contains("\"tags/plugins/UPPER.GOR\""), "{list}");
    assert!(!list.contains(".hidden.gor"), "{list}");
    assert!(!list.contains("not_a_gor.gor"), "{list}");
    assert!(!list.contains("no_ext"), "{list}");
    assert!(!list.contains("partial.gor.part"), "{list}");

    let ok = answer(&c, "/game/tfl/tags/plugins/Custom%20Pack.gor", None, None).unwrap();
    assert_eq!(ok.status(), "200");
    assert!(text(&ok).contains("Cache-Control: no-store"));
    assert!(
        matches!(&ok, Reply::File { path, .. } if path.ends_with("tags/plugins/Custom Pack.gor"))
    );

    let upper = answer(&c, "/game/tfl/tags/plugins/UPPER.GOR", None, None).unwrap();
    assert_eq!(upper.status(), "200");

    for bad in [
        "/game/tfl/tags/plugins/..%2Fsecret.gor",
        "/game/tfl/tags/plugins/../secret.gor",
        "/game/tfl/tags/plugins/%2e%2e",
        "/game/tfl/tags/plugins/.hidden.gor",
        "/game/tfl/tags/plugins/not_a_gor.gor",
        "/game/tfl/tags/plugins/no_ext",
        "/game/tfl/tags/plugins/partial.gor.part",
        "/game/tfl/tags/plugins/nested",
    ] {
        assert_eq!(
            answer(&c, bad, None, None).unwrap().status(),
            "404",
            "{bad}"
        );
    }
    fs::remove_dir_all(base).unwrap();
}

#[test]
fn site_serves_m3_maps_only_when_opted_in_and_keeps_plugins_endpoint_blocked() {
    use mandrake_common::FourCC;
    use mandrake_m3_in_m2::{
        COMPACT_BASE_ARCHIVE_NAME, M3M2_MANIFEST_TAG_GROUP, M3M2_MANIFEST_TAG_ID, M3M2Manifest,
        M3MapsetCatalog, discover_m3_assets_strict,
    };
    use mandrake_tag::m3::M3TextTag;
    use mandrake_tag::{MonolithTag, SBMonoHeader, SBTagHeader, encode_c_string, write_monolith};

    let (mut c, base) = site("m3-maps-opt-in");
    let m3_maps = base.join("m3_maps");
    fs::create_dir_all(&m3_maps).unwrap();

    let mut mesh = vec![0u8; 0x400];
    mesh[0x4c..0x50].copy_from_slice(&0x0010_0001u32.to_be_bytes());
    let manifest = M3M2Manifest {
        native_m2_units: false,
        requires_m3_base: false,
        redistributable: false,
        name: Some("Myth III Stock".to_owned()),
        ..M3M2Manifest::default()
    };
    let mut text_bytes = M3TextTag {
        text: manifest.to_toml(),
    }
    .to_bytes();
    if text_bytes.is_empty() {
        text_bytes.push(0);
    }
    let header = SBMonoHeader {
        r#type: 0,
        version: 1,
        name: encode_c_string("Myth III Stock"),
        description: [0; 64],
        entry_tag_count: 0,
        tag_list_count: 0,
        checksum: [0x11, 0x22, 0x33, 0x44],
        flags: 0,
        size: 0,
        header_checksum: [0; 4],
        padding: [0; 4],
        signature: SBMonoHeader::SIG_DNG2,
    };
    let tags = [
        MonolithTag {
            header: SBTagHeader {
                identifier: 0,
                flags: 0,
                tag_type_idx: 0,
                name: encode_c_string("10 Pepper Heights"),
                tag_type: FourCC(*b"mesh"),
                tag_id: FourCC(*b"10ph"),
                tag_data_offset: 0,
                tag_data_size: mesh.len() as i32,
                user_data: 0,
                version: 1,
                destination: 0,
                owner_index: 0,
                signature: SBTagHeader::SIGNATURE,
            },
            data: mesh,
        },
        MonolithTag {
            header: SBTagHeader {
                identifier: 0,
                flags: 0,
                tag_type_idx: 0,
                name: encode_c_string("m3m2"),
                tag_type: M3M2_MANIFEST_TAG_GROUP,
                tag_id: M3M2_MANIFEST_TAG_ID,
                tag_data_offset: 0,
                tag_data_size: text_bytes.len() as i32,
                user_data: 0,
                version: 1,
                destination: 0,
                owner_index: 0,
                signature: SBTagHeader::SIGNATURE,
            },
            data: text_bytes,
        },
    ];
    let base_bytes = write_monolith(&header, &[], &tags).unwrap();
    let base_tag_path = m3_maps.join(COMPACT_BASE_ARCHIVE_NAME);
    fs::write(&base_tag_path, &base_bytes).unwrap();
    fs::write(
        m3_maps.join("league.m3m2.toml"),
        "schema = 1\nname = \"L\"\ntarget = \"base\"\n",
    )
    .unwrap();
    fs::write(m3_maps.join("notes.txt"), "not served").unwrap();
    fs::write(m3_maps.join(".hidden.tag"), "not served").unwrap();

    let catalog =
        M3MapsetCatalog::build(discover_m3_assets_strict(&base, None)).expect("build catalog");
    let virtual_checksum = catalog
        .stock_mapset()
        .expect("stock mapset")
        .plugin
        .checksum;

    c.experimental_m3_maps = true;
    c.m3_maps_dir = Some(m3_maps.clone());
    c.serve_m3_maps = false;
    let list_off = game_list(&c);
    assert!(!list_off.contains("m3_maps/"), "{list_off}");
    assert_eq!(
        answer(&c, "/game/m3_maps/myth3_mp_base.tag", None, None)
            .unwrap()
            .status(),
        "404"
    );

    c.serve_m3_maps = true;
    let list_on = game_list(&c);
    assert!(
        list_on.contains("\"m3_maps/myth3_mp_base.tag\""),
        "{list_on}"
    );
    assert!(
        list_on.contains("\"m3_maps/league.m3m2.toml\""),
        "{list_on}"
    );
    assert!(!list_on.contains("notes.txt"), "{list_on}");
    assert!(!list_on.contains(".hidden.tag"), "{list_on}");

    let served = answer(&c, "/game/m3_maps/myth3_mp_base.tag", None, None).unwrap();
    assert_eq!(served.status(), "200");
    assert!(text(&served).contains("Cache-Control: no-store"));
    let Reply::File { path, .. } = served else {
        panic!("expected Reply::File");
    };
    assert_eq!(fs::read(path).unwrap(), base_bytes);

    let bal = answer(&c, "/game/m3_maps/league.m3m2.toml", None, None).unwrap();
    assert_eq!(bal.status(), "200");

    for bad in [
        "/game/m3_maps/..%2Fgame%2Fsecret.txt",
        "/game/m3_maps/../secret.txt",
        "/game/m3_maps/notes.txt",
        "/game/m3_maps/.hidden.tag",
        "/game/m3_maps/%2e%2e",
    ] {
        assert_eq!(
            answer(&c, bad, None, None).unwrap().status(),
            "404",
            "{bad}"
        );
    }

    let plugin_url = format!("/plugins/{virtual_checksum:08x}");
    c.allow_downloads = Some(true);
    assert_eq!(
        answer(&c, &plugin_url, None, None).unwrap().status(),
        "404",
        "/plugins/<checksum> must stay 404 for non-redistributable myth3_mp_base.tag"
    );
    assert_eq!(offered_plugin(&c, virtual_checksum), None);

    fs::remove_dir_all(base).unwrap();
}

fn write_m3_test_archive(
    path: &Path,
    archive_type: i16,
    name: &str,
    mesh_id: [u8; 4],
    manifest: &mandrake_m3_in_m2::M3M2Manifest,
) {
    use mandrake_common::FourCC;
    use mandrake_m3_in_m2::{M3M2_MANIFEST_TAG_GROUP, M3M2_MANIFEST_TAG_ID};
    use mandrake_tag::m3::M3TextTag;
    use mandrake_tag::{MonolithTag, SBMonoHeader, SBTagHeader, encode_c_string, write_monolith};

    let mut mesh = vec![0u8; 0x400];
    mesh[0x4c..0x50].copy_from_slice(&0x0010_0001u32.to_be_bytes());
    let mut text_bytes = M3TextTag {
        text: manifest.to_toml(),
    }
    .to_bytes();
    if text_bytes.is_empty() {
        text_bytes.push(0);
    }
    let header = SBMonoHeader {
        r#type: archive_type,
        version: 1,
        name: encode_c_string(name),
        description: [0; 64],
        entry_tag_count: 0,
        tag_list_count: 0,
        checksum: [0xaa, 0xbb, 0xcc, 0xdd],
        flags: 0,
        size: 0,
        header_checksum: [0; 4],
        padding: [0; 4],
        signature: SBMonoHeader::SIG_DNG2,
    };
    let tags = [
        MonolithTag {
            header: SBTagHeader {
                identifier: 0,
                flags: 0,
                tag_type_idx: 0,
                name: encode_c_string(name),
                tag_type: FourCC(*b"mesh"),
                tag_id: FourCC(mesh_id),
                tag_data_offset: 0,
                tag_data_size: mesh.len() as i32,
                user_data: 0,
                version: 1,
                destination: 0,
                owner_index: 0,
                signature: SBTagHeader::SIGNATURE,
            },
            data: mesh,
        },
        MonolithTag {
            header: SBTagHeader {
                identifier: 0,
                flags: 0,
                tag_type_idx: 0,
                name: encode_c_string("m3m2"),
                tag_type: M3M2_MANIFEST_TAG_GROUP,
                tag_id: M3M2_MANIFEST_TAG_ID,
                tag_data_offset: 0,
                tag_data_size: text_bytes.len() as i32,
                user_data: 0,
                version: 1,
                destination: 0,
                owner_index: 0,
                signature: SBTagHeader::SIGNATURE,
            },
            data: text_bytes,
        },
    ];
    fs::write(path, write_monolith(&header, &[], &tags).unwrap()).unwrap();
}

fn m3_cache_scan_count(config: &SiteConfig) -> u64 {
    let key = M3CacheKey::from_config(config);
    m3_plugin_cache()
        .lock()
        .unwrap()
        .get(&key)
        .map_or(0, |entry| entry.scan_gen)
}

fn expire_m3_cache(config: &SiteConfig) {
    let key = M3CacheKey::from_config(config);
    if let Some(entry) = m3_plugin_cache().lock().unwrap().get_mut(&key) {
        entry.last_scan = Instant::now() - PLUGIN_MISS_RESCAN - Duration::from_secs(1);
    }
}

#[test]
fn m3_plugin_cache_throttles_misses_and_deduplicates_concurrent_scans() {
    use mandrake_m3_in_m2::{M3M2Manifest, M3MapsetCatalog, discover_m3_assets_with_dirs};
    use std::sync::{Arc, Barrier};

    let (mut c, base) = site("m3-cache-throttle");
    let m3_maps = base.join("m3_maps");
    let downloads = base.join("downloads");
    fs::create_dir_all(&m3_maps).unwrap();
    fs::create_dir_all(&downloads).unwrap();

    let pack_a = m3_maps.join("arena_a.tag");
    write_m3_test_archive(
        &pack_a,
        1,
        "Arena A",
        *b"99aa",
        &M3M2Manifest {
            native_m2_units: true,
            requires_m3_base: false,
            redistributable: true,
            name: Some("Arena A".to_owned()),
            ..M3M2Manifest::default()
        },
    );
    let pack_b = downloads.join("arena_b.tag");
    write_m3_test_archive(
        &pack_b,
        1,
        "Arena B",
        *b"99bb",
        &M3M2Manifest {
            native_m2_units: true,
            requires_m3_base: false,
            redistributable: true,
            name: Some("Arena B".to_owned()),
            ..M3M2Manifest::default()
        },
    );

    let cat_a =
        M3MapsetCatalog::build(discover_m3_assets_with_dirs(None, Some(&m3_maps), None)).unwrap();
    let checksum_a = cat_a
        .mapsets
        .iter()
        .find(|m| m.plugin.name.contains("Arena A"))
        .unwrap()
        .plugin
        .checksum;
    let cat_b =
        M3MapsetCatalog::build(discover_m3_assets_with_dirs(None, Some(&downloads), None)).unwrap();
    let checksum_b = cat_b
        .mapsets
        .iter()
        .find(|m| m.plugin.name.contains("Arena B"))
        .unwrap()
        .plugin
        .checksum;

    c.experimental_m3_maps = true;
    c.m3_maps_dir = Some(m3_maps.clone());
    c.downloads_dir = Some(downloads.clone());
    c.allow_downloads = Some(true);

    let threads = 8;
    let barrier = Arc::new(Barrier::new(threads));
    let mut handles = Vec::new();
    for i in 0..threads {
        let cfg = c.clone();
        let b = Arc::clone(&barrier);
        handles.push(std::thread::spawn(move || {
            b.wait();
            offered_plugin(&cfg, 0xdead_0000 + i as u32)
        }));
    }
    for h in handles {
        assert_eq!(h.join().unwrap(), None);
    }
    assert_eq!(m3_cache_scan_count(&c), 1);

    for miss in [0x1111_1111, 0x2222_2222, 0x3333_3333] {
        assert_eq!(offered_plugin(&c, miss), None);
    }
    assert_eq!(m3_cache_scan_count(&c), 1);

    assert_eq!(offered_plugin(&c, checksum_a), Some(pack_a.clone()));
    assert_eq!(offered_plugin(&c, checksum_b), Some(pack_b.clone()));
    assert_eq!(m3_cache_scan_count(&c), 1);

    c.offered_plugins = Some(vec!["arena_b.tag".to_owned()]);
    assert_eq!(offered_plugin(&c, checksum_a), None);
    assert_eq!(offered_plugin(&c, checksum_b), Some(pack_b.clone()));
    assert_eq!(m3_cache_scan_count(&c), 1);
    c.offered_plugins = None;

    fs::remove_file(&pack_a).unwrap();
    assert_eq!(offered_plugin(&c, checksum_a), None);
    assert_eq!(m3_cache_scan_count(&c), 2);

    expire_m3_cache(&c);
    let barrier = Arc::new(Barrier::new(threads));
    let mut handles = Vec::new();
    for i in 0..threads {
        let cfg = c.clone();
        let b = Arc::clone(&barrier);
        handles.push(std::thread::spawn(move || {
            b.wait();
            offered_plugin(&cfg, 0xbeef_0000 + i as u32)
        }));
    }
    for h in handles {
        assert_eq!(h.join().unwrap(), None);
    }
    assert_eq!(m3_cache_scan_count(&c), 3);

    fs::remove_dir_all(base).unwrap();
}

#[test]
fn m3_balance_overlay_oversized_toml_is_rejected() {
    use mandrake_m3_in_m2::{
        COMPACT_BASE_ARCHIVE_NAME, M3BalanceOverlay, M3M2Manifest, M3MapsetCatalog, PATCH_SCHEMA_V,
        derive_virtual_checksum, discover_m3_assets_with_dirs,
    };

    let (mut c, base) = site("m3-oversized-balance");
    let m3_maps = base.join("m3_maps");
    let downloads = base.join("downloads");
    fs::create_dir_all(&m3_maps).unwrap();
    fs::create_dir_all(&downloads).unwrap();

    let base_tag = m3_maps.join(COMPACT_BASE_ARCHIVE_NAME);
    write_m3_test_archive(
        &base_tag,
        0,
        "Myth III Stock",
        *b"10ph",
        &M3M2Manifest {
            native_m2_units: false,
            requires_m3_base: false,
            redistributable: false,
            name: Some("Myth III Stock".to_owned()),
            ..M3M2Manifest::default()
        },
    );

    let base_cat =
        M3MapsetCatalog::build(discover_m3_assets_with_dirs(None, Some(&m3_maps), None)).unwrap();
    let stock_crc = base_cat.stock_mp_content_crc.expect("stock crc");

    let ok_maps_toml = "schema = 1\nname = \"Maps Ok\"\ntarget = \"base\"\n";
    let ok_maps_path = m3_maps.join("ok_maps.m3m2.toml");
    fs::write(&ok_maps_path, ok_maps_toml).unwrap();
    let ok_maps_cksum = derive_virtual_checksum(
        PATCH_SCHEMA_V,
        stock_crc
            ^ M3BalanceOverlay::from_toml(ok_maps_toml)
                .unwrap()
                .canonical_crc32(),
    );

    let ok_dl_toml = "schema = 1\nname = \"Downloads Ok\"\ntarget = \"base\"\n";
    let ok_dl_path = downloads.join("ok_dl.m3m2.toml");
    fs::write(&ok_dl_path, ok_dl_toml).unwrap();
    let ok_dl_cksum = derive_virtual_checksum(
        PATCH_SCHEMA_V,
        stock_crc
            ^ M3BalanceOverlay::from_toml(ok_dl_toml)
                .unwrap()
                .canonical_crc32(),
    );

    let make_padded = |name: &str, total_len: usize| -> String {
        let mut s = format!("schema = 1\nname = \"{name}\"\ntarget = \"base\"\n# ");
        assert!(total_len > s.len());
        s.extend(std::iter::repeat_n('x', total_len - s.len()));
        assert_eq!(s.len(), total_len);
        s
    };

    let exact_cap_path = m3_maps.join("exact_cap.m3m2.toml");
    let exact_cap_toml = make_padded("Exact Cap", MAX_M3_BALANCE_BYTES as usize);
    fs::write(&exact_cap_path, &exact_cap_toml).unwrap();
    assert!(read_bounded_balance_overlay(&exact_cap_path).is_some());

    let big_maps_toml = make_padded("Big Maps", MAX_M3_BALANCE_BYTES as usize + 1);
    let big_maps_path = m3_maps.join("big_maps.m3m2.toml");
    fs::write(&big_maps_path, &big_maps_toml).unwrap();
    let big_maps_cksum = derive_virtual_checksum(
        PATCH_SCHEMA_V,
        stock_crc
            ^ M3BalanceOverlay::from_toml(&big_maps_toml)
                .unwrap()
                .canonical_crc32(),
    );

    let big_dl_toml = make_padded("Big Downloads", MAX_M3_BALANCE_BYTES as usize + 1);
    let big_dl_path = downloads.join("big_dl.m3m2.toml");
    fs::write(&big_dl_path, &big_dl_toml).unwrap();
    let big_dl_cksum = derive_virtual_checksum(
        PATCH_SCHEMA_V,
        stock_crc
            ^ M3BalanceOverlay::from_toml(&big_dl_toml)
                .unwrap()
                .canonical_crc32(),
    );

    assert!(read_bounded_balance_overlay(&big_maps_path).is_none());
    assert!(read_bounded_balance_overlay(&big_dl_path).is_none());

    c.experimental_m3_maps = true;
    c.m3_maps_dir = Some(m3_maps);
    c.downloads_dir = Some(downloads);
    c.allow_downloads = Some(true);

    assert_eq!(offered_plugin(&c, ok_maps_cksum), Some(ok_maps_path));
    assert_eq!(offered_plugin(&c, ok_dl_cksum), Some(ok_dl_path));
    assert_eq!(offered_plugin(&c, big_maps_cksum), None);
    assert_eq!(offered_plugin(&c, big_dl_cksum), None);
    assert_eq!(
        answer(&c, &format!("/plugins/{big_maps_cksum:08x}"), None, None)
            .unwrap()
            .status(),
        "404"
    );
    assert_eq!(
        answer(&c, &format!("/plugins/{big_dl_cksum:08x}"), None, None)
            .unwrap()
            .status(),
        "404"
    );

    fs::remove_dir_all(base).unwrap();
}

#[test]
fn join_page_html_escapes_untrusted_values() {
    let html = render_join_page(
        "dwarves42",
        true,
        2,
        16,
        "https://example.com/join/dwarves42?x=<tag>",
        "mandrake://join/example.com/dwarves42",
        "example.com:3453",
    );
    assert!(html.contains("<meta name=\"robots\" content=\"noindex, nofollow\">"));
    assert!(html.contains("Room dwarves42"));
    assert!(html.contains("Play in Browser (WebGPU)"));
    assert!(html.contains("href=\"/?room=dwarves42\""));
    assert!(html.contains("href=\"mandrake://join/example.com/dwarves42\""));
    assert!(html.contains("example.com:3453"));
    assert!(html.contains(".bot &lt;num&gt; (easy/normal/hard)"));
    assert!(html.contains("add AI bots"));
    assert!(!html.contains("<tag>"));
    assert!(html.contains("&lt;tag&gt;"));

    let err = render_join_error_page("Server Full", "All <rooms> busy");
    assert!(err.contains("<meta name=\"robots\" content=\"noindex, nofollow\">"));
    assert!(err.contains("Server Full"));
    assert!(err.contains("All &lt;rooms&gt; busy"));
}

#[test]
fn plugin_download_reply_rejects_crlf_and_non_ascii_plugin_name_headers() {
    let (_, base) = site("plugin-name-header");
    let dir = base.join("plugins");
    fs::create_dir_all(&dir).unwrap();

    let ascii_file = dir.join("  Clean Map  ");
    plugin(&ascii_file, 0x1111_2222, b"ok");
    let rep = plugin_download_reply(ascii_file, None, 1024 * 1024);
    assert_eq!(
        header(&rep, "X-Plugin-Name: ").as_deref(),
        Some("Clean Map")
    );

    let unicode_file = dir.join("Café Arena");
    plugin(&unicode_file, 0x3333_4444, b"ok");
    let rep_unicode = plugin_download_reply(unicode_file, None, 1024 * 1024);
    assert_eq!(rep_unicode.status(), "200");
    assert_eq!(header(&rep_unicode, "X-Plugin-Name: "), None);

    #[cfg(unix)]
    {
        use std::ffi::OsString;
        use std::os::unix::ffi::OsStringExt;
        let crlf_name = OsString::from_vec(b"Evil\r\nX-Injected: pwned".to_vec());
        let crlf_file = dir.join(crlf_name);
        if fs::write(&crlf_file, b"payload").is_ok() {
            let rep_crlf = plugin_download_reply(crlf_file, None, 1024 * 1024);
            assert_eq!(header(&rep_crlf, "X-Plugin-Name: "), None);
            assert_eq!(header(&rep_crlf, "X-Injected: "), None);
        }
    }

    fs::remove_dir_all(base).unwrap();
}

#[test]
fn extensionless_html_fallback_serves_html_and_respects_exact_files() {
    let (c, base) = site("extless-html");
    let web = base.join("web");
    fs::write(
        web.join("bot-stats.html"),
        "<!doctype html><title>Stats</title>",
    )
    .unwrap();
    fs::write(web.join("bot-stats.json"), r#"{"ok":true}"#).unwrap();
    fs::write(web.join("plain"), "raw-bytes").unwrap();
    fs::write(web.join("plain.html"), "<!doctype html>").unwrap();

    let page = answer(&c, "/bot-stats", None, None).unwrap();
    assert_eq!(page.status(), "200");
    assert_eq!(
        header(&page, "Content-Type: ").as_deref(),
        Some("text/html; charset=utf-8")
    );
    assert!(matches!(&page, Reply::File { path, .. } if path.ends_with("bot-stats.html")));

    let json = answer(&c, "/bot-stats.json", None, None).unwrap();
    assert_eq!(json.status(), "200");
    assert_eq!(
        header(&json, "Content-Type: ").as_deref(),
        Some("application/json")
    );
    assert!(matches!(&json, Reply::File { path, .. } if path.ends_with("bot-stats.json")));

    let exact = answer(&c, "/plain", None, None).unwrap();
    assert_eq!(exact.status(), "200");
    assert_eq!(
        header(&exact, "Content-Type: ").as_deref(),
        Some("application/octet-stream")
    );
    assert!(matches!(&exact, Reply::File { path, .. } if path.ends_with("plain")));

    assert!(answer(&c, "/missing-page", None, None).is_none());
    assert!(answer(&c, "/missing.json", None, None).is_none());

    fs::remove_dir_all(base).unwrap();
}
