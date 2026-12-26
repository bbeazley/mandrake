use super::http::download_all;
use super::*;
use mandrake_common::report::{Sha256, hex_encode};
use std::io::{BufRead, BufReader, Write};
use std::net::{IpAddr, Ipv4Addr, TcpListener};
use std::sync::atomic::AtomicUsize;

fn temp_dir(tag: &str) -> PathBuf {
    static SEQ: AtomicUsize = AtomicUsize::new(0);
    let n = SEQ.fetch_add(1, Ordering::Relaxed);
    let dir =
        std::env::temp_dir().join(format!("mandrake-net-dl-{tag}-{}-{n}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn sha256_hex(data: &[u8]) -> String {
    let mut h = Sha256::new();
    h.update(data);
    hex_encode(&h.finalize())
}

#[test]
fn plain_names_decode_mac_roman_and_reject_unsafe() {
    for good in ["Creep MWC2020 v1.1", "JG's Tower Defense B12"] {
        assert_eq!(plain_file_name(good.as_bytes()).as_deref(), Some(good));
    }
    let mac_mazz = mandrake_rec::mac_roman::encode("Mazzarin’s Demise");
    assert_eq!(mac_mazz, b"Mazzarin\xd5s Demise");
    assert_eq!(
        plain_file_name(&mac_mazz).as_deref(),
        Some("Mazzarin’s Demise")
    );
    assert_eq!(
        sanitize_download_plugin_name(b"Mazzarin\xd5s Demise\0\0").unwrap(),
        "Mazzarin’s Demise"
    );
    assert!(sanitize_download_plugin_name(b"Patch 1.5").is_err());
    assert!(sanitize_download_plugin_name(b"small install").is_err());

    for bad in [
        "",
        ".",
        "..",
        "../x",
        "a/b",
        "a\\b",
        "/etc/passwd",
        "C:x",
        "x\0y",
        "x\ny",
        "trailing\r",
        ".hidden",
        "trailing.",
        "a name that is longer than 31 bytes",
    ] {
        assert_eq!(plain_file_name(bad.as_bytes()), None, "{bad:?}");
    }
}

#[test]
fn the_host_of_a_join_address() {
    assert_eq!(host_of("myth.example:3453"), "myth.example");
    assert_eq!(host_of("127.0.0.1:3453"), "127.0.0.1");
    assert_eq!(host_of("[::1]:3453"), "[::1]");
    assert_eq!(host_of("myth.example"), "myth.example");
    assert_eq!(
        plugin_url("http://myth.example:8080/plugins/", 0x0bad_f00d),
        "http://myth.example:8080/plugins/0badf00d"
    );
}

#[test]
fn check_expected_length_saturates_on_overflow() {
    assert!(check_expected_length(100, u64::MAX, 1 << 20).is_err());
    assert!(check_expected_length(u64::MAX, 1, 1 << 20).is_err());
    assert!(check_expected_length(512, 512, 1024).is_ok());
    assert!(check_expected_length(512, 513, 1024).is_err());
}

fn synthetic_monolith(kind: i16, name: &str, checksum: u32) -> Vec<u8> {
    let header = SBMonoHeader {
        r#type: kind,
        version: 1,
        name: mandrake_tag::encode_c_string(name),
        description: [0; 64],
        entry_tag_count: 0,
        tag_list_count: 1,
        checksum: checksum.to_be_bytes(),
        flags: 0,
        size: 0,
        header_checksum: [0; 4],
        padding: [0; 4],
        signature: SBMonoHeader::SIG_MTH2,
    };
    let tag = mandrake_tag::MonolithTag {
        header: mandrake_tag::SBTagHeader {
            identifier: 0,
            flags: 0,
            tag_type_idx: 0,
            name: mandrake_tag::encode_c_string("test"),
            tag_type: mandrake_common::FourCC(*b"stli"),
            tag_id: mandrake_common::FourCC(*b"test"),
            tag_data_offset: 0,
            tag_data_size: 0,
            user_data: 0,
            version: 1,
            destination: -1,
            owner_index: -1,
            signature: mandrake_tag::SBTagHeader::SIGNATURE,
        },
        data: b"payload".to_vec(),
    };
    mandrake_tag::write_monolith(&header, &[], &[tag]).unwrap()
}

#[test]
fn browser_base_rewrites_same_origin_and_blocks_mixed_content() {
    assert_eq!(
        resolve_browser_plugin_base(
            "http://{host}:8080/plugins/",
            Some("play.example.com"),
            true
        )
        .unwrap(),
        "/plugins/"
    );
    assert_eq!(
        resolve_browser_plugin_base(
            "https://play.example.com:8443/api/plugins",
            Some("play.example.com"),
            true
        )
        .unwrap(),
        "/api/plugins/"
    );
    assert_eq!(
        resolve_browser_plugin_base("", Some("localhost:8080"), false).unwrap(),
        "/plugins/"
    );
    assert!(
        resolve_browser_plugin_base(
            "http://cdn.other.example/plugins/",
            Some("play.example.com"),
            true
        )
        .is_err()
    );
}

#[test]
fn verify_myth2_plugin_bytes_and_disk_check_enforce_type_checksum_and_stock_guards() {
    let valid = synthetic_monolith(
        mandrake_tag::tag_files::TYPE_PLUGIN,
        "Custom Pack",
        0x1234_5678,
    );
    let verified = verify_myth2_plugin_bytes(&valid, "Custom Pack", 0x1234_5678, 1 << 20).unwrap();
    assert_eq!(verified.checksum, 0x1234_5678);
    assert_eq!(verified.header_type, mandrake_tag::tag_files::TYPE_PLUGIN);

    assert!(verify_myth2_plugin_bytes(&valid, "Patch 1.5", 0x1234_5678, 1 << 20).is_err());
    assert!(verify_myth2_plugin_bytes(&valid, "Custom Pack", 0x9999_9999, 1 << 20).is_err());
    assert!(verify_myth2_plugin_bytes(&valid, "Custom Pack", 0, 1 << 20).is_err());

    let patch = synthetic_monolith(
        mandrake_tag::tag_files::TYPE_PATCH,
        "Custom Patch",
        0x1234_5678,
    );
    assert!(verify_myth2_plugin_bytes(&patch, "Custom Patch", 0x1234_5678, 1 << 20).is_err());
}

#[test]
fn ours_downloads_ssrf_blocks_loopback_from_public_peer_and_fails_fast_on_head() {
    let dir = temp_dir("ssrf-head");
    let public_peer = Some(SocketAddr::new(
        IpAddr::V4(Ipv4Addr::new(203, 0, 113, 10)),
        3453,
    ));
    let (allow_local, allow_ll) = download_ip_policy(public_peer, "203.0.113.10:3453");
    assert!(!allow_local);
    assert!(!allow_ll);

    let plug = Plugin {
        checksum: 0x1122_3344,
        name: mandrake_rec::mac_roman::encode("Mazzarin’s Demise"),
        url: Vec::new(),
    };
    let cancel = AtomicBool::new(false);
    let ssrf_err = download_all(
        "http://127.0.0.1:9/plugins/",
        std::slice::from_ref(&plug),
        &dir,
        1 << 20,
        allow_local,
        allow_ll,
        None,
        &cancel,
        &|_| {},
    )
    .unwrap_err();
    assert!(
        ssrf_err.contains("private or reserved"),
        "expected SSRF rejection, got: {ssrf_err}"
    );

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let accepts = Arc::new(AtomicUsize::new(0));
    let accepts_clone = Arc::clone(&accepts);
    let server = std::thread::spawn(move || {
        if let Ok((stream, _)) = listener.accept() {
            accepts_clone.fetch_add(1, Ordering::SeqCst);
            drop(stream);
        }
    });
    let head_err = download_all(
        &format!("http://{addr}/plugins/"),
        &[plug],
        &dir,
        1 << 20,
        true,
        false,
        None,
        &cancel,
        &|_| {},
    )
    .unwrap_err();
    let _ = server.join();
    assert!(!head_err.is_empty());
    assert_eq!(
        accepts.load(Ordering::SeqCst),
        1,
        "HEAD transport failure must fail fast without a second GET request"
    );

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn ours_downloads_verifies_sha256_supports_if_range_and_416_restart_and_refuses_overwrite() {
    let dir = temp_dir("if-range-sha");
    let valid = synthetic_monolith(
        mandrake_tag::tag_files::TYPE_PLUGIN,
        "Mazzarin",
        0xAABB_CCDD,
    );
    let valid_sha = sha256_hex(&valid);
    let wrong_sha = "f".repeat(64);
    let plug = Plugin {
        checksum: 0xAABB_CCDD,
        name: mandrake_rec::mac_roman::encode("Mazzarin’s Demise"),
        url: Vec::new(),
    };
    let cancel = AtomicBool::new(false);

    let listener_bad_sha = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr_bad = listener_bad_sha.local_addr().unwrap();
    let body_bad = valid.clone();
    let t_bad = std::thread::spawn(move || {
        for i in 0..2 {
            let (mut s, _) = listener_bad_sha.accept().unwrap();
            let mut r = BufReader::new(s.try_clone().unwrap());
            loop {
                let mut line = String::new();
                if r.read_line(&mut line).unwrap_or(0) == 0 || line == "\r\n" {
                    break;
                }
            }
            let head = format!(
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nX-Plugin-Sha256: {wrong_sha}\r\nConnection: close\r\n\r\n",
                body_bad.len()
            );
            s.write_all(head.as_bytes()).unwrap();
            if i == 1 {
                s.write_all(&body_bad).unwrap();
            }
        }
    });
    let sha_err = download_all(
        &format!("http://{addr_bad}/plugins/"),
        std::slice::from_ref(&plug),
        &dir,
        1 << 20,
        true,
        false,
        None,
        &cancel,
        &|_| {},
    )
    .unwrap_err();
    let _ = t_bad.join();
    assert!(sha_err.contains("SHA-256"), "{sha_err}");
    assert!(!dir.join("aabbccdd.part").exists());

    let part_path = dir.join("aabbccdd.part");
    let etag_path = part_etag_path(&part_path);
    fs::write(&part_path, vec![0x99u8; valid.len() + 32]).unwrap();
    fs::write(&etag_path, b"\"v1\"").unwrap();

    let listener_416 = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr_416 = listener_416.local_addr().unwrap();
    let body_ok = valid.clone();
    let sha_ok = valid_sha.clone();
    let saw_if_range = Arc::new(AtomicBool::new(false));
    let saw_if_range_clone = Arc::clone(&saw_if_range);
    let t_416 = std::thread::spawn(move || {
        for req_idx in 0..3 {
            let (mut s, _) = listener_416.accept().unwrap();
            let mut r = BufReader::new(s.try_clone().unwrap());
            let mut headers = Vec::new();
            loop {
                let mut line = String::new();
                if r.read_line(&mut line).unwrap_or(0) == 0 || line == "\r\n" {
                    break;
                }
                headers.push(line);
            }
            if headers
                .iter()
                .any(|h| h.to_ascii_lowercase().starts_with("if-range:"))
            {
                saw_if_range_clone.store(true, Ordering::SeqCst);
            }
            if req_idx == 0 {
                let head = format!(
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nETag: \"v1\"\r\nX-Plugin-Sha256: {sha_ok}\r\nConnection: close\r\n\r\n",
                    body_ok.len()
                );
                s.write_all(head.as_bytes()).unwrap();
            } else if req_idx == 1 {
                s.write_all(b"HTTP/1.1 416 Range Not Satisfiable\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
                    .unwrap();
            } else {
                let head = format!(
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nETag: \"v1\"\r\nX-Plugin-Sha256: {sha_ok}\r\nConnection: close\r\n\r\n",
                    body_ok.len()
                );
                s.write_all(head.as_bytes()).unwrap();
                s.write_all(&body_ok).unwrap();
            }
        }
    });

    download_all(
        &format!("http://{addr_416}/plugins/"),
        std::slice::from_ref(&plug),
        &dir,
        1 << 20,
        true,
        false,
        None,
        &cancel,
        &|_| {},
    )
    .expect("416 should restart from byte 0 and install verified MacRoman plugin");
    let _ = t_416.join();
    assert!(saw_if_range.load(Ordering::SeqCst));
    let installed_path = dir.join("Mazzarin’s Demise");
    assert!(installed_path.is_file());
    assert!(!etag_path.exists());

    let conflicting = Plugin {
        checksum: 0xDEAD_BEEF,
        name: mandrake_rec::mac_roman::encode("mazzarin’s demise"),
        url: Vec::new(),
    };
    let conflict_err = download_all(
        "http://127.0.0.1:9/plugins/",
        &[conflicting],
        &dir,
        1 << 20,
        true,
        false,
        None,
        &cancel,
        &|_| {},
    )
    .unwrap_err();
    assert!(conflict_err.contains("overwrite"), "{conflict_err}");
    assert_eq!(fs::read(&installed_path).unwrap(), valid);

    let _ = fs::remove_dir_all(&dir);
}
