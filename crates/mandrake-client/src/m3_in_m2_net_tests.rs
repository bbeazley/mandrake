use std::collections::HashMap;
use std::io::{BufRead, BufReader, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpListener};
use std::path::Path;
use std::time::{Duration, Instant};

use clap::Parser;
use mandrake_common::FourCC;
use mandrake_m3_in_m2::{
    M3_MAPS_SUBDIR, M3M2_MANIFEST_TAG_GROUP, M3M2_MANIFEST_TAG_ID, M3M2Manifest, M3MapsetCatalog,
    discover_m3_assets_strict,
};
use mandrake_net::endpoint::{Endpoint, Event, HostOptions};
use mandrake_net::game_description::{GameDescription, Plugin};
use mandrake_net::lobby::code;
use mandrake_net::player_data::{JoinRequest, PlayerData};
use mandrake_rec::{CommandPayload, Recording};
use mandrake_session::catalog::{Catalog, ENTRY_NET_MASK};
use mandrake_session::m3_in_m2::{
    M3PluginMatch, M3VirtualRefusal, check_m3_net_plugins, virtual_plugin_for_mapset,
};
use mandrake_session::net::{choose_map, host_description, missing_plugins, net_mapsets};
use mandrake_session::net_game::{PollClock, machine_ticks};
use mandrake_sim::Simulation;
use mandrake_sim::game_speed::{GameMode, GameSpeed, NORMAL_INDEX};
use mandrake_tag::m3::M3TextTag;
use mandrake_tag::mesh_links::CampaignTags;
use mandrake_tag::{MonolithTag, SBMonoHeader, SBTagHeader, encode_c_string, write_monolith};

use crate::args::Args;
use crate::net_game::NetPlay;
use crate::net_game::download::{Download, M3DownloadContext};

#[test]
fn m3_in_m2_download_routes_pack_to_m3_maps_and_rejects_non_redistributable() {
    let tmp = std::env::temp_dir().join(format!("m3_in_m2_dl_route_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp);
    let src_dir = tmp.join("server_src");
    let m2_dir = tmp.join("client_m2");
    let mandrake_dir = tmp.join("client_mandrake");
    let dl_dir = tmp.join("client_m2_downloads");
    std::fs::create_dir_all(src_dir.join(M3_MAPS_SUBDIR)).unwrap();
    std::fs::create_dir_all(m2_dir.join("plugins")).unwrap();
    std::fs::create_dir_all(&mandrake_dir).unwrap();
    std::fs::create_dir_all(&dl_dir).unwrap();

    let build_pack =
        |path: &Path, name: &str, mesh_id: [u8; 4], redistributable: bool| -> Vec<u8> {
            let mut mesh = vec![0u8; 0x400];
            mesh[0x4c..0x50].copy_from_slice(&(0x0010_0001u32).to_be_bytes());
            let manifest = M3M2Manifest {
                native_m2_units: true,
                requires_m3_base: false,
                redistributable,
                name: Some(name.to_owned()),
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
                r#type: 1,
                version: 0,
                name: encode_c_string(name),
                description: [0; 64],
                entry_tag_count: 0,
                tag_list_count: 0,
                checksum: [0x22, 0x33, 0x44, 0x55],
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
            let bytes = write_monolith(&header, &[], &tags).unwrap();
            std::fs::write(path, &bytes).unwrap();
            bytes
        };

    let good_bytes = build_pack(
        &src_dir.join(M3_MAPS_SUBDIR).join("sky_arena.tag"),
        "Sky Arena",
        *b"99sa",
        true,
    );
    let bad_bytes = build_pack(
        &src_dir.join(M3_MAPS_SUBDIR).join("blocked.tag"),
        "Blocked Base",
        *b"99bb",
        false,
    );
    let src_catalog = M3MapsetCatalog::build(discover_m3_assets_strict(&src_dir, None)).unwrap();
    let good_entry = src_catalog
        .mapsets
        .iter()
        .find(|m| m.plugin.name.contains("Sky Arena"))
        .unwrap();
    let bad_entry = src_catalog
        .mapsets
        .iter()
        .find(|m| m.plugin.name.contains("Blocked Base"))
        .unwrap();

    let good_plugin: Plugin = virtual_plugin_for_mapset(good_entry);
    let bad_plugin: Plugin = virtual_plugin_for_mapset(bad_entry);

    let files = [
        (good_plugin.checksum, good_bytes.clone()),
        (bad_plugin.checksum, bad_bytes),
    ];
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let base_url = format!(
        "http://{{host}}:{}/plugins/",
        listener.local_addr().unwrap().port()
    );
    let server = std::thread::spawn(move || {
        // 2 requests (HEAD + GET) for good_plugin, 2 requests (HEAD + GET) for bad_plugin.
        for stream in listener.incoming().take(4) {
            let mut s = stream.unwrap();
            let mut reader = BufReader::new(s.try_clone().unwrap());
            let mut first = String::new();
            reader.read_line(&mut first).unwrap();
            loop {
                let mut line = String::new();
                reader.read_line(&mut line).unwrap();
                if line.trim().is_empty() {
                    break;
                }
            }
            let mut words = first.split_whitespace();
            let head = words.next() == Some("HEAD");
            let path = words.next().unwrap_or("");
            let body = files
                .iter()
                .find(|(c, _)| path == format!("/plugins/{c:08x}"))
                .map(|(_, b)| b.as_slice());
            if let Some(body) = body {
                let _ = write!(
                    s,
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                if !head {
                    let _ = s.write_all(body);
                }
            } else {
                let _ = s.write_all(
                    b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                );
            }
        }
    });

    let m3_maps_dir = mandrake_dir.join(M3_MAPS_SUBDIR);
    let m3_ctx = M3DownloadContext {
        m3_maps_dir: m3_maps_dir.clone(),
        base: None,
        stock_mp_content_crc: None,
        catalog: None,
    };

    let mut dl = Download::start_with_m3(
        &base_url,
        "127.0.0.1",
        vec![good_plugin],
        dl_dir.clone(),
        8 << 20,
        Some(m3_ctx.clone()),
    );
    let done = loop {
        if let Some(r) = dl.poll().done {
            break r;
        }
        std::thread::sleep(Duration::from_millis(10));
    };
    assert!(done.is_ok(), "good pack download failed: {done:?}");
    let expected_dest = m3_maps_dir.join("Sky Arena.tag");
    assert_eq!(std::fs::read(&expected_dest).unwrap(), good_bytes);
    assert!(!m2_dir.join(M3_MAPS_SUBDIR).exists());
    assert_eq!(
        std::fs::read_dir(m2_dir.join("plugins")).unwrap().count(),
        0
    );
    assert_eq!(std::fs::read_dir(&dl_dir).unwrap().count(), 0);

    // 2. Non-redistributable pack is rejected by client verifier even if a rogue server serves it.
    let mut dl_bad = Download::start_with_m3(
        &base_url,
        "127.0.0.1",
        vec![bad_plugin],
        dl_dir.clone(),
        8 << 20,
        Some(m3_ctx),
    );
    let err = loop {
        if let Some(r) = dl_bad.poll().done {
            break r.expect_err("non-redistributable pack must be rejected");
        }
        std::thread::sleep(Duration::from_millis(10));
    };
    assert!(
        err.contains("non-redistributable"),
        "unexpected error: {err}"
    );
    assert!(!m3_maps_dir.join("Blocked Base.tag").exists());

    server.join().unwrap();
    let _ = std::fs::remove_dir_all(&tmp);
}
