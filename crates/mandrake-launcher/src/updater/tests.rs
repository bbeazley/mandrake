use std::fs;
use std::io::{Cursor, Read, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};

use flate2::Compression;
use flate2::Crc;
use flate2::read::GzDecoder;
use flate2::write::GzEncoder;

use super::github::is_allowed_github_download_url;
use super::install::{
    install_linux_tar_gz_with_hook, install_windows_zip_with_hook, validate_macos_zip_archive,
};
#[cfg(unix)]
use super::location::is_executable_release_file;
use super::location::{STAGE_DIR_PREFIX, next_temp_seq};
use super::tar::{MAX_TAR_ENTRIES, TAR_BLOCK_SIZE};
use super::*;

fn fresh_temp_dir(label: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "mandrake-updater-{label}-{}-{}",
        std::process::id(),
        next_temp_seq()
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

fn write_octal(buf: &mut [u8], val: u64) {
    let width = buf.len() - 1;
    let s = format!("{val:0width$o}");
    let bytes = s.as_bytes();
    let copy_len = bytes.len().min(width);
    buf[..copy_len].copy_from_slice(&bytes[bytes.len() - copy_len..]);
    buf[width] = 0;
}

fn build_tar_entry(
    name: &str,
    mode: u32,
    typeflag: u8,
    data: &[u8],
    prefix: Option<&str>,
) -> Vec<u8> {
    let mut header = [0u8; TAR_BLOCK_SIZE];
    let name_bytes = name.as_bytes();
    header[..name_bytes.len()].copy_from_slice(name_bytes);
    write_octal(&mut header[100..108], u64::from(mode));
    write_octal(&mut header[108..116], 0);
    write_octal(&mut header[116..124], 0);
    write_octal(&mut header[124..136], data.len() as u64);
    write_octal(&mut header[136..148], 0);
    header[148..156].fill(b' ');
    header[156] = typeflag;
    header[257..263].copy_from_slice(b"ustar\0");
    header[263..265].copy_from_slice(b"00");
    if let Some(p) = prefix {
        let pb = p.as_bytes();
        header[345..345 + pb.len()].copy_from_slice(pb);
    }
    let checksum: u64 = header.iter().map(|&b| u64::from(b)).sum();
    write_octal(&mut header[148..155], checksum);
    header[155] = b' ';

    let mut out = Vec::with_capacity(TAR_BLOCK_SIZE + data.len() + TAR_BLOCK_SIZE);
    out.extend_from_slice(&header);
    out.extend_from_slice(data);
    let pad = (TAR_BLOCK_SIZE - (data.len() % TAR_BLOCK_SIZE)) % TAR_BLOCK_SIZE;
    out.resize(out.len() + pad, 0);
    out
}

fn gzip_tar_bytes(entries: &[Vec<u8>]) -> Vec<u8> {
    let mut tar = Vec::new();
    for e in entries {
        tar.extend_from_slice(e);
    }
    tar.resize(tar.len() + TAR_BLOCK_SIZE * 2, 0);
    let mut gz = GzEncoder::new(Vec::new(), Compression::default());
    gz.write_all(&tar).expect("write tar to gz");
    gz.finish().expect("finish gz")
}

fn build_stored_zip(entries: &[(&str, &[u8])]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut cd = Vec::new();

    for (name, data) in entries {
        let local_offset = out.len() as u32;
        let mut crc = Crc::new();
        crc.update(data);
        let crc32 = crc.sum();
        let size = data.len() as u32;
        let name_bytes = name.as_bytes();

        out.extend_from_slice(&0x0403_4b50u32.to_le_bytes());
        out.extend_from_slice(&20u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&crc32.to_le_bytes());
        out.extend_from_slice(&size.to_le_bytes());
        out.extend_from_slice(&size.to_le_bytes());
        out.extend_from_slice(&(name_bytes.len() as u16).to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(name_bytes);
        out.extend_from_slice(data);

        cd.extend_from_slice(&0x0201_4b50u32.to_le_bytes());
        cd.extend_from_slice(&20u16.to_le_bytes());
        cd.extend_from_slice(&20u16.to_le_bytes());
        cd.extend_from_slice(&0u16.to_le_bytes());
        cd.extend_from_slice(&0u16.to_le_bytes());
        cd.extend_from_slice(&0u16.to_le_bytes());
        cd.extend_from_slice(&0u16.to_le_bytes());
        cd.extend_from_slice(&crc32.to_le_bytes());
        cd.extend_from_slice(&size.to_le_bytes());
        cd.extend_from_slice(&size.to_le_bytes());
        cd.extend_from_slice(&(name_bytes.len() as u16).to_le_bytes());
        cd.extend_from_slice(&0u16.to_le_bytes());
        cd.extend_from_slice(&0u16.to_le_bytes());
        cd.extend_from_slice(&0u16.to_le_bytes());
        cd.extend_from_slice(&0u16.to_le_bytes());
        cd.extend_from_slice(&0u32.to_le_bytes());
        cd.extend_from_slice(&local_offset.to_le_bytes());
        cd.extend_from_slice(name_bytes);
    }

    let cd_offset = out.len() as u32;
    let cd_size = cd.len() as u32;
    out.extend_from_slice(&cd);

    let count = entries.len() as u16;
    out.extend_from_slice(&0x0605_4b50u32.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&count.to_le_bytes());
    out.extend_from_slice(&count.to_le_bytes());
    out.extend_from_slice(&cd_size.to_le_bytes());
    out.extend_from_slice(&cd_offset.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out
}

#[test]
fn semver_parsing_and_comparison_handles_v_prefix_numeric_and_prerelease() {
    assert_eq!(
        SemVer::parse("v0.2.1"),
        Some(SemVer {
            major: 0,
            minor: 2,
            patch: 1,
            prerelease: None,
        })
    );
    assert_eq!(SemVer::parse("V1.10.0+build42"), SemVer::parse("1.10.0"));
    assert_eq!(SemVer::parse("0.2"), SemVer::parse("0.2.0"));

    assert_eq!(is_newer_version("0.1.0", "v0.2.0"), Some(true));
    assert_eq!(is_newer_version("0.2.0", "v0.10.0"), Some(true));
    assert_eq!(is_newer_version("0.2.0", "v0.2.0"), Some(false));
    assert_eq!(is_newer_version("0.2.1", "v0.2.0"), Some(false));
    assert_eq!(is_newer_version("0.2.0-rc.1", "v0.2.0"), Some(true));
    assert_eq!(
        is_newer_version("0.2.0-beta.2", "v0.2.0-beta.10"),
        Some(true)
    );
    assert_eq!(is_newer_version("0.2.0", "v0.2.0-rc.1"), Some(false));

    assert_eq!(SemVer::parse(""), None);
    assert_eq!(SemVer::parse("dev-abcdef12"), None);
    assert_eq!(SemVer::parse("v1.2.3.4"), None);
    assert_eq!(SemVer::parse("v1.a.0"), None);
    assert_eq!(SemVer::parse("v1.0.0-"), None);
}

#[test]
fn github_release_json_matches_all_six_shipped_targets_and_checksums() {
    let tag = "v0.3.2";
    let payload = serde_json::json!({
        "tag_name": tag,
        "html_url": "https://github.com/bbeazley/mandrake/releases/tag/v0.3.2",
        "body": "## Changes\n- Improved renderer\n- Fixed launcher bug",
        "assets": [
            {
                "name": "mandrake-v0.3.2-windows-x86_64.zip",
                "browser_download_url": "https://github.com/bbeazley/mandrake/releases/download/v0.3.2/mandrake-v0.3.2-windows-x86_64.zip",
                "size": 1001
            },
            {
                "name": "mandrake-v0.3.2-windows-arm64.zip",
                "browser_download_url": "https://github.com/bbeazley/mandrake/releases/download/v0.3.2/mandrake-v0.3.2-windows-arm64.zip",
                "size": 1002
            },
            {
                "name": "mandrake-v0.3.2-macos-arm64.zip",
                "browser_download_url": "https://github.com/bbeazley/mandrake/releases/download/v0.3.2/mandrake-v0.3.2-macos-arm64.zip",
                "size": 1003
            },
            {
                "name": "mandrake-v0.3.2-macos-x86_64.zip",
                "browser_download_url": "https://github.com/bbeazley/mandrake/releases/download/v0.3.2/mandrake-v0.3.2-macos-x86_64.zip",
                "size": 1004
            },
            {
                "name": "mandrake-v0.3.2-linux-x86_64.tar.gz",
                "browser_download_url": "https://github.com/bbeazley/mandrake/releases/download/v0.3.2/mandrake-v0.3.2-linux-x86_64.tar.gz",
                "size": 1005
            },
            {
                "name": "mandrake-v0.3.2-linux-arm64.tar.gz",
                "browser_download_url": "https://github.com/bbeazley/mandrake/releases/download/v0.3.2/mandrake-v0.3.2-linux-arm64.tar.gz",
                "size": 1006
            },
            {
                "name": "SHA256SUMS.txt",
                "browser_download_url": "https://github.com/bbeazley/mandrake/releases/download/v0.3.2/SHA256SUMS.txt",
                "size": 512
            }
        ]
    });
    let bytes = serde_json::to_vec(&payload).expect("serialize release json");

    let cases = [
        (
            ReleaseTarget {
                os: "windows",
                arch: "x86_64",
            },
            "mandrake-v0.3.2-windows-x86_64.zip",
            ArchiveFormat::Zip,
            1001u64,
        ),
        (
            ReleaseTarget {
                os: "windows",
                arch: "aarch64",
            },
            "mandrake-v0.3.2-windows-arm64.zip",
            ArchiveFormat::Zip,
            1002u64,
        ),
        (
            ReleaseTarget {
                os: "macos",
                arch: "aarch64",
            },
            "mandrake-v0.3.2-macos-arm64.zip",
            ArchiveFormat::Zip,
            1003u64,
        ),
        (
            ReleaseTarget {
                os: "macos",
                arch: "x86_64",
            },
            "mandrake-v0.3.2-macos-x86_64.zip",
            ArchiveFormat::Zip,
            1004u64,
        ),
        (
            ReleaseTarget {
                os: "linux",
                arch: "x86_64",
            },
            "mandrake-v0.3.2-linux-x86_64.tar.gz",
            ArchiveFormat::TarGz,
            1005u64,
        ),
        (
            ReleaseTarget {
                os: "linux",
                arch: "aarch64",
            },
            "mandrake-v0.3.2-linux-arm64.tar.gz",
            ArchiveFormat::TarGz,
            1006u64,
        ),
    ];

    for (target, expected_name, expected_fmt, expected_size) in cases {
        let info = parse_github_release(&bytes, target).expect("parse release");
        assert_eq!(info.tag_name, tag);
        assert_eq!(info.version, SemVer::parse(tag).unwrap());
        assert_eq!(
            info.html_url,
            "https://github.com/bbeazley/mandrake/releases/tag/v0.3.2"
        );
        assert!(info.body.contains("Improved renderer"));
        let asset = info.asset.expect("matched asset");
        assert_eq!(asset.name, expected_name);
        assert_eq!(asset.size, expected_size);
        assert_eq!(info.archive_format, Some(expected_fmt));
        assert_eq!(
            info.checksums_asset.as_ref().map(|a| a.name.as_str()),
            Some("SHA256SUMS.txt")
        );
    }

    let unsupported = parse_github_release(
        &bytes,
        ReleaseTarget {
            os: "freebsd",
            arch: "x86_64",
        },
    )
    .expect("parse release for unsupported target");
    assert!(unsupported.asset.is_none());
    assert!(unsupported.archive_format.is_none());
}

#[test]
fn sha256_nist_vectors_and_sha256sums_parsing_and_rejection() {
    assert_eq!(
        sha256_hex(b""),
        "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
    );
    assert_eq!(
        sha256_hex(b"abc"),
        "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
    );
    assert_eq!(
        sha256_hex(b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq"),
        "248d6a61d20638b8e5c026930c3e6039a33ce45964ff2167f6ecedd419db06c1"
    );

    let dir = fresh_temp_dir("sha256-file");
    let path = dir.join("payload.bin");
    fs::write(&path, b"abc").expect("write payload");
    assert_eq!(
        sha256_file_hex(&path).expect("hash file"),
        "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
    );
    let _ = fs::remove_dir_all(&dir);

    let sums = "\
# comment line
BA7816BF8F01CFEA414140DE5DAE2223B00361A396177A9CB410FF61F20015AD  mandrake-v0.2.0-linux-x86_64.tar.gz\r
e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855 *./mandrake-v0.2.0-windows-x86_64.zip
not-a-valid-hash  ignored.bin
";
    let linux_sum =
        lookup_sha256sum(sums, "mandrake-v0.2.0-linux-x86_64.tar.gz").expect("find linux sum");
    assert_eq!(
        linux_sum,
        "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
    );
    let win_sum =
        lookup_sha256sum(sums, "mandrake-v0.2.0-windows-x86_64.zip").expect("find windows sum");
    assert_eq!(
        win_sum,
        "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
    );
    assert!(lookup_sha256sum(sums, "missing.zip").is_none());

    assert!(verify_sha256_digest(&linux_sum, &linux_sum, "linux.tar.gz").is_ok());
    let err =
        verify_sha256_digest(&win_sum, &linux_sum, "linux.tar.gz").expect_err("mismatch must fail");
    assert!(err.contains("mismatch"));
}

#[test]
fn tar_gz_ustar_extraction_strips_top_dir_preserves_modes_and_rejects_traversal() {
    let dir = fresh_temp_dir("tar-extract");
    let archive_path = dir.join("release.tar.gz");
    let out_dir = dir.join("out");

    let gz = gzip_tar_bytes(&[
        build_tar_entry("mandrake/", 0o755, b'5', b"", None),
        build_tar_entry(
            "mandrake/mandrake-launcher",
            0o755,
            b'0',
            b"ELF-LAUNCHER",
            None,
        ),
        build_tar_entry("mandrake/mandrake.sh", 0o755, b'0', b"#!/bin/sh\n", None),
        build_tar_entry("mandrake/README.txt", 0o644, b'0', b"hello mandrake", None),
        build_tar_entry(
            "README-ustar.txt",
            0o644,
            b'0',
            b"prefix test",
            Some("mandrake"),
        ),
    ]);
    fs::write(&archive_path, &gz).expect("write tar.gz");

    let entries =
        extract_tar_gz_to_dir(&archive_path, &out_dir, Some("mandrake")).expect("extract");
    assert_eq!(entries.len(), 4);
    assert_eq!(
        fs::read(out_dir.join("mandrake-launcher")).expect("read launcher"),
        b"ELF-LAUNCHER"
    );
    assert_eq!(
        fs::read_to_string(out_dir.join("README.txt")).expect("read readme"),
        "hello mandrake"
    );
    assert_eq!(
        fs::read_to_string(out_dir.join("README-ustar.txt")).expect("read ustar"),
        "prefix test"
    );

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let launcher_mode = fs::metadata(out_dir.join("mandrake-launcher"))
            .expect("meta")
            .permissions()
            .mode()
            & 0o777;
        let script_mode = fs::metadata(out_dir.join("mandrake.sh"))
            .expect("meta")
            .permissions()
            .mode()
            & 0o777;
        let readme_mode = fs::metadata(out_dir.join("README.txt"))
            .expect("meta")
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(launcher_mode, 0o755);
        assert_eq!(script_mode, 0o755);
        assert_eq!(readme_mode, 0o644);
    }

    for evil_path in [
        "../escape.txt",
        "mandrake/../../etc/passwd",
        "/etc/passwd",
        "C:/windows/evil.exe",
        "mandrake\\evil.txt",
    ] {
        let bad_gz = gzip_tar_bytes(&[build_tar_entry(evil_path, 0o644, b'0', b"bad", None)]);
        let mut dec = GzDecoder::new(Cursor::new(bad_gz));
        let err = extract_tar_reader_to_dir(&mut dec, &dir.join("bad_out"), Some("mandrake"))
            .expect_err("unsafe path must be rejected");
        assert!(
            err.contains("Refused"),
            "unexpected error for {evil_path}: {err}"
        );
    }

    let symlink_gz = gzip_tar_bytes(&[build_tar_entry("mandrake/link", 0o777, b'2', b"", None)]);
    let mut dec = GzDecoder::new(Cursor::new(symlink_gz));
    let err = extract_tar_reader_to_dir(&mut dec, &dir.join("bad_link"), Some("mandrake"))
        .expect_err("symlink entry must be rejected");
    assert!(err.contains("unsupported tar entry"));

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn linux_tar_gz_install_replaces_release_files_and_preserves_user_config() {
    let dir = fresh_temp_dir("linux-install");
    let install_root = dir.join("install");
    fs::create_dir_all(&install_root).expect("create install root");
    fs::write(install_root.join("mandrake-launcher"), b"old-launcher").expect("old launcher");
    fs::write(install_root.join("mandrake"), b"old-game").expect("old game");
    fs::write(install_root.join("mandrake.toml"), b"user_setting = true\n").expect("user config");
    fs::create_dir_all(install_root.join("plugins")).expect("plugins dir");
    fs::write(install_root.join("plugins/custom.plugin"), b"my-mod").expect("user mod");

    let archive = dir.join("mandrake-v0.2.0-linux-x86_64.tar.gz");
    let gz = gzip_tar_bytes(&[
        build_tar_entry("mandrake/", 0o755, b'5', b"", None),
        build_tar_entry(
            "mandrake/mandrake-launcher",
            0o755,
            b'0',
            b"new-launcher",
            None,
        ),
        build_tar_entry("mandrake/mandrake", 0o755, b'0', b"new-game", None),
        build_tar_entry(
            "mandrake/mandrake-ballistic",
            0o755,
            b'0',
            b"new-ballistic",
            None,
        ),
        build_tar_entry("mandrake/mandrake-server", 0o644, b'0', b"new-server", None),
        build_tar_entry(
            "mandrake/server.example.toml",
            0o644,
            b'0',
            b"port = 3453\n",
            None,
        ),
        build_tar_entry(
            "mandrake/server.toml",
            0o644,
            b'0',
            b"SHOULD_NOT_OVERWRITE_SERVER_TOML",
            None,
        ),
        build_tar_entry("mandrake/mandrake.sh", 0o755, b'0', b"#!/bin/sh\n", None),
        build_tar_entry(
            "mandrake/mandrake.original.toml",
            0o644,
            b'0',
            b"orig = 1\n",
            None,
        ),
        build_tar_entry(
            "mandrake/mandrake.toml",
            0o644,
            b'0',
            b"SHOULD_NOT_OVERWRITE",
            None,
        ),
        build_tar_entry("mandrake/README.txt", 0o644, b'0', b"v0.2.0 readme", None),
        build_tar_entry("mandrake/LICENSE-MIT", 0o644, b'0', b"MIT", None),
    ]);
    fs::write(&archive, &gz).expect("write archive");

    fs::write(install_root.join("server.toml"), b"custom_port = 3453\n")
        .expect("user server config");
    let updated = install_linux_tar_gz(&archive, &install_root).expect("install linux");
    assert!(updated.contains(&"mandrake-launcher".to_owned()));
    assert!(updated.contains(&"mandrake".to_owned()));
    assert!(updated.contains(&"mandrake-ballistic".to_owned()));
    assert!(updated.contains(&"mandrake-server".to_owned()));
    assert!(updated.contains(&"server.example.toml".to_owned()));
    assert!(!updated.contains(&"mandrake.toml".to_owned()));
    assert!(!updated.contains(&"server.toml".to_owned()));
    assert!(!install_root.join("mandrake-launcher.old").exists());
    assert!(!install_root.join("mandrake.old").exists());

    assert!(is_allowed_release_file("mandrake-server"));
    assert!(is_allowed_release_file("mandrake-server.exe"));
    assert!(is_allowed_release_file("server.example.toml"));
    assert!(!is_allowed_release_file("server.toml"));

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let server_mode = fs::metadata(install_root.join("mandrake-server"))
            .expect("server meta")
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(server_mode, 0o755);
    }

    assert_eq!(
        fs::read_to_string(install_root.join("server.toml")).expect("user server toml"),
        "custom_port = 3453\n"
    );

    assert_eq!(
        fs::read(install_root.join("mandrake-launcher")).expect("new launcher"),
        b"new-launcher"
    );
    assert_eq!(
        fs::read(install_root.join("mandrake")).expect("new game"),
        b"new-game"
    );
    assert_eq!(
        fs::read_to_string(install_root.join("mandrake.toml")).expect("user toml"),
        "user_setting = true\n"
    );
    assert_eq!(
        fs::read(install_root.join("plugins/custom.plugin")).expect("user mod"),
        b"my-mod"
    );

    let leftover_stage = fs::read_dir(&install_root)
        .expect("read install")
        .flatten()
        .any(|e| {
            e.file_name()
                .to_string_lossy()
                .starts_with(STAGE_DIR_PREFIX)
        });
    assert!(!leftover_stage, "staging directory must be cleaned up");

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn windows_zip_install_swaps_launcher_to_old_preserves_config_and_cleans_up_on_startup() {
    let dir = fresh_temp_dir("win-install");
    let install_root = dir.join("install");
    fs::create_dir_all(&install_root).expect("create install");
    fs::write(
        install_root.join("mandrake-launcher.exe"),
        b"old-win-launcher",
    )
    .unwrap();
    fs::write(install_root.join("mandrake.exe"), b"old-win-game").unwrap();
    fs::write(install_root.join("mandrake.toml"), b"keep_me = 1\n").unwrap();
    fs::write(install_root.join("user_notes.old"), b"do-not-delete").unwrap();

    let zip_bytes = build_stored_zip(&[
        ("mandrake-launcher.exe", b"new-win-launcher"),
        ("mandrake.exe", b"new-win-game"),
        ("mandrake-ballistic.exe", b"new-win-ballistic"),
        ("mandrake-server.exe", b"new-win-server"),
        ("server.example.toml", b"port = 3453\n"),
        ("server.toml", b"CLOBBER_SERVER_TOML"),
        ("README.txt", b"windows readme"),
        ("mandrake.toml", b"CLOBBER_ATTEMPT"),
    ]);
    let zip_path = dir.join("mandrake-v0.2.0-windows-x86_64.zip");
    fs::write(&zip_path, &zip_bytes).unwrap();
    fs::write(install_root.join("server.toml"), b"keep_server = 1\n").unwrap();

    let updated = install_windows_zip(&zip_path, &install_root).expect("install win zip");
    assert!(updated.contains(&"mandrake-launcher.exe".to_owned()));
    assert!(updated.contains(&"mandrake-server.exe".to_owned()));
    assert!(updated.contains(&"server.example.toml".to_owned()));
    assert!(!updated.contains(&"mandrake.toml".to_owned()));
    assert!(!updated.contains(&"server.toml".to_owned()));
    assert_eq!(
        fs::read_to_string(install_root.join("server.toml")).unwrap(),
        "keep_server = 1\n"
    );

    assert_eq!(
        fs::read(install_root.join("mandrake-launcher.exe")).unwrap(),
        b"new-win-launcher"
    );
    assert_eq!(
        fs::read(install_root.join("mandrake-launcher.exe.old")).unwrap(),
        b"old-win-launcher"
    );
    assert!(!install_root.join("mandrake.exe.old").exists());
    assert_eq!(
        fs::read_to_string(install_root.join("mandrake.toml")).unwrap(),
        "keep_me = 1\n"
    );

    let removed = cleanup_stale_backups_in(&install_root);
    assert_eq!(removed, 1);
    assert!(!install_root.join("mandrake-launcher.exe.old").exists());
    assert!(install_root.join("user_notes.old").exists());

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn linux_and_windows_transactional_swap_rolls_back_all_files_on_mid_update_failure() {
    let dir = fresh_temp_dir("swap-rollback");

    let linux_root = dir.join("linux_install");
    fs::create_dir_all(&linux_root).unwrap();
    fs::write(linux_root.join("mandrake-launcher"), b"v1-launcher").unwrap();
    fs::write(linux_root.join("mandrake"), b"v1-game").unwrap();
    fs::write(linux_root.join("mandrake.toml"), b"user = true\n").unwrap();

    let linux_archive = dir.join("mandrake-v0.3.0-linux-x86_64.tar.gz");
    let gz = gzip_tar_bytes(&[
        build_tar_entry("mandrake/", 0o755, b'5', b"", None),
        build_tar_entry(
            "mandrake/mandrake-launcher",
            0o755,
            b'0',
            b"v2-launcher",
            None,
        ),
        build_tar_entry("mandrake/mandrake", 0o755, b'0', b"v2-game", None),
        build_tar_entry(
            "mandrake/mandrake-ballistic",
            0o755,
            b'0',
            b"v2-ballistic",
            None,
        ),
        build_tar_entry("mandrake/mandrake-server", 0o755, b'0', b"v2-server", None),
    ]);
    fs::write(&linux_archive, &gz).unwrap();

    let err = install_linux_tar_gz_with_hook(&linux_archive, &linux_root, |name| {
        if name == "mandrake-server" {
            Err("injected failure swapping mandrake-server".to_owned())
        } else {
            Ok(())
        }
    })
    .expect_err("injected mid-swap failure must abort Linux install");
    assert!(err.contains("injected failure"));
    assert_eq!(
        fs::read(linux_root.join("mandrake-launcher")).unwrap(),
        b"v1-launcher",
        "mandrake-launcher must roll back to v1"
    );
    assert_eq!(
        fs::read(linux_root.join("mandrake")).unwrap(),
        b"v1-game",
        "mandrake must roll back to v1"
    );
    assert!(
        !linux_root.join("mandrake-ballistic").exists(),
        "newly added file must be removed on rollback"
    );
    assert!(
        !linux_root.join("mandrake-launcher.old").exists()
            && !linux_root.join("mandrake.old").exists(),
        "no .old backups left behind after rollback"
    );

    let win_root = dir.join("win_install");
    fs::create_dir_all(&win_root).unwrap();
    fs::write(win_root.join("mandrake-launcher.exe"), b"v1-win-launcher").unwrap();
    fs::write(win_root.join("mandrake.exe"), b"v1-win-game").unwrap();

    let win_zip = build_stored_zip(&[
        ("mandrake-launcher.exe", b"v2-win-launcher"),
        ("mandrake.exe", b"v2-win-game"),
        ("mandrake-ballistic.exe", b"v2-win-ballistic"),
        ("mandrake-server.exe", b"v2-win-server"),
    ]);
    let win_archive = dir.join("mandrake-v0.3.0-windows-x86_64.zip");
    fs::write(&win_archive, &win_zip).unwrap();

    let err = install_windows_zip_with_hook(&win_archive, &win_root, |name| {
        if name == "mandrake-server.exe" {
            Err("injected failure swapping mandrake-server.exe".to_owned())
        } else {
            Ok(())
        }
    })
    .expect_err("injected mid-swap failure must abort Windows install");
    assert!(err.contains("injected failure"));
    assert_eq!(
        fs::read(win_root.join("mandrake-launcher.exe")).unwrap(),
        b"v1-win-launcher",
        "mandrake-launcher.exe must roll back to v1"
    );
    assert_eq!(
        fs::read(win_root.join("mandrake.exe")).unwrap(),
        b"v1-win-game",
        "mandrake.exe must roll back to v1"
    );
    assert!(
        !win_root.join("mandrake-ballistic.exe").exists(),
        "newly added Windows exe must be removed on rollback"
    );
    assert!(
        !win_root.join("mandrake-launcher.exe.old").exists()
            && !win_root.join("mandrake.exe.old").exists(),
        "temporary .old files must be restored during Windows rollback"
    );

    // Also test a real OS rename error on the final file (non-empty directory at target.old).
    let obstacle_old = win_root.join("mandrake-server.exe.old");
    let blocker = obstacle_old.join("locked");
    fs::create_dir_all(&obstacle_old).unwrap();
    fs::write(&blocker, b"busy").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if std::env::var("USER").as_deref() != Ok("root") {
            fs::set_permissions(&obstacle_old, fs::Permissions::from_mode(0o555)).unwrap();
            let fs_err = install_windows_zip(&win_archive, &win_root)
                .expect_err("unremovable .old obstacle must fail and roll back");
            fs::set_permissions(&obstacle_old, fs::Permissions::from_mode(0o755)).unwrap();
            assert!(fs_err.contains("mandrake-server.exe.old"), "{fs_err}");
            assert_eq!(
                fs::read(win_root.join("mandrake-launcher.exe")).unwrap(),
                b"v1-win-launcher"
            );
            assert_eq!(
                fs::read(win_root.join("mandrake.exe")).unwrap(),
                b"v1-win-game"
            );
            assert!(!win_root.join("mandrake-ballistic.exe").exists());
        }
    }

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn macos_bundle_swap_preserves_config_and_cleans_up_old_bundles() {
    let dir = fresh_temp_dir("macos-install");
    let install_root = dir.join("Applications");
    let stage_dir = dir.join("stage");

    let old_launcher = install_root.join("Mandrake.app/Contents/MacOS/mandrake-launcher");
    fs::create_dir_all(old_launcher.parent().unwrap()).unwrap();
    fs::write(&old_launcher, b"old-mac-launcher").unwrap();
    fs::write(install_root.join("mandrake.toml"), b"mac_user = true\n").unwrap();

    let new_launcher = stage_dir.join("Mandrake.app/Contents/MacOS/mandrake-launcher");
    fs::create_dir_all(new_launcher.parent().unwrap()).unwrap();
    fs::write(&new_launcher, b"new-mac-launcher").unwrap();
    let new_ballistic = stage_dir.join("Mandrake Ballistic.app/Contents/MacOS/mandrake-ballistic");
    fs::create_dir_all(new_ballistic.parent().unwrap()).unwrap();
    fs::write(&new_ballistic, b"new-mac-ballistic").unwrap();
    fs::write(stage_dir.join("README.txt"), b"mac readme").unwrap();
    fs::write(stage_dir.join("mandrake.toml"), b"CLOBBER").unwrap();

    let installed = install_macos_staged(&stage_dir, &install_root).expect("macos swap");
    assert!(installed.contains(&"Mandrake.app".to_owned()));
    assert!(installed.contains(&"Mandrake Ballistic.app".to_owned()));
    assert!(installed.contains(&"README.txt".to_owned()));
    assert!(!installed.contains(&"mandrake.toml".to_owned()));

    assert_eq!(
        fs::read(install_root.join("Mandrake.app/Contents/MacOS/mandrake-launcher")).unwrap(),
        b"new-mac-launcher"
    );
    assert_eq!(
        fs::read(install_root.join("Mandrake.app.old/Contents/MacOS/mandrake-launcher")).unwrap(),
        b"old-mac-launcher"
    );
    assert_eq!(
        fs::read_to_string(install_root.join("mandrake.toml")).unwrap(),
        "mac_user = true\n"
    );

    let removed = cleanup_stale_backups_in(&install_root);
    assert_eq!(removed, 1);
    assert!(!install_root.join("Mandrake.app.old").exists());

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn install_location_detection_and_dev_build_and_readonly_guards() {
    assert!(looks_like_dev_build(Path::new(
        "/opt/dev/mandrake/target/debug/mandrake-launcher"
    )));
    assert!(looks_like_dev_build(Path::new(
        "/opt/dev/mandrake/target/x86_64-unknown-linux-gnu/release/mandrake-launcher"
    )));
    assert!(!looks_like_dev_build(Path::new(
        "/opt/mandrake/mandrake-launcher"
    )));
    assert!(!looks_like_dev_build(Path::new(
        "/Applications/Mandrake.app/Contents/MacOS/mandrake-launcher"
    )));

    let mac_loc = detect_install_location(
        Path::new("/Applications/Mandrake.app/Contents/MacOS/mandrake-launcher"),
        "macos",
    )
    .expect("macos loc");
    assert!(mac_loc.is_macos_bundle);
    assert_eq!(mac_loc.install_root, PathBuf::from("/Applications"));
    assert_eq!(
        mac_loc.launcher_exe,
        PathBuf::from("/Applications/Mandrake.app/Contents/MacOS/mandrake-launcher")
    );

    let linux_loc = detect_install_location(Path::new("/opt/mandrake/mandrake-launcher"), "linux")
        .expect("linux loc");
    assert!(!linux_loc.is_macos_bundle);
    assert_eq!(linux_loc.install_root, PathBuf::from("/opt/mandrake"));

    let dev_err = check_can_self_update(
        Path::new("/opt/dev/project/target/release/mandrake-launcher"),
        "linux",
    )
    .expect_err("dev build must be refused");
    assert!(dev_err.contains("target/"));

    let mac_non_bundle =
        check_can_self_update(Path::new("/usr/local/bin/mandrake-launcher"), "macos")
            .expect_err("macos non-bundle must be refused");
    assert!(mac_non_bundle.contains("Mandrake.app"));

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let dir = fresh_temp_dir("readonly-guard");
        let ro_dir = dir.join("ro_install");
        fs::create_dir_all(&ro_dir).unwrap();
        fs::set_permissions(&ro_dir, fs::Permissions::from_mode(0o555)).unwrap();

        let ro_res = check_install_writable(&ro_dir);
        fs::set_permissions(&ro_dir, fs::Permissions::from_mode(0o755)).unwrap();
        let _ = fs::remove_dir_all(&dir);

        if std::env::var("USER").as_deref() != Ok("root") {
            let err = ro_res.expect_err("read-only dir must be refused");
            assert!(err.contains("not writable"), "unexpected err: {err}");
        }
    }
}

#[test]
fn forwarded_relaunch_args_keeps_config_and_theme_and_drops_oneshot_flags() {
    let args = vec![
        "mandrake-launcher".to_owned(),
        "--config-dir".to_owned(),
        "/tmp/cfg".to_owned(),
        "--capture-tabs".to_owned(),
        "/tmp/shots".to_owned(),
        "--theme".to_owned(),
        "dark".to_owned(),
        "--scale".to_owned(),
        "150".to_owned(),
        "--report-crash".to_owned(),
        "/tmp/crash.json".to_owned(),
    ];
    assert_eq!(
        forwarded_relaunch_args(args),
        vec![
            "--config-dir",
            "/tmp/cfg",
            "--theme",
            "dark",
            "--scale",
            "150"
        ]
    );
}

#[test]
fn streaming_http_download_verifies_sha256_reports_progress_and_blocks_ssrf_redirects() {
    let payload = vec![b'M'; 128 * 1024 + 37];
    let expected_sha = sha256_hex(&payload);
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
    let addr = listener.local_addr().expect("local addr");

    let server_payload = payload.clone();
    let handle = std::thread::spawn(move || {
        for _ in 0..2 {
            if let Ok((mut stream, _)) = listener.accept() {
                let mut req_buf = [0u8; 1024];
                let n = stream.read(&mut req_buf).unwrap_or(0);
                let req = String::from_utf8_lossy(&req_buf[..n]);
                if req.starts_with("GET /redirect ") {
                    let resp = format!(
                        "HTTP/1.1 302 Found\r\nLocation: http://{addr}/final.tar.gz\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                    );
                    let _ = stream.write_all(resp.as_bytes());
                } else {
                    let header = format!(
                        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        server_payload.len()
                    );
                    let _ = stream.write_all(header.as_bytes());
                    let _ = stream.write_all(&server_payload);
                }
                let _ = stream.flush();
            }
        }
    });

    let dir = fresh_temp_dir("http-stream");
    let dest = dir.join("downloaded.bin");
    let mut progress_events = Vec::new();
    let (bytes, actual_sha) =
        download_file_with_sha256(&format!("http://{addr}/redirect"), &dest, None, |d, t| {
            progress_events.push((d, t))
        })
        .expect("download following validated loopback redirect");
    handle.join().expect("server thread");

    assert_eq!(bytes, payload.len() as u64);
    assert_eq!(actual_sha, expected_sha);
    assert_eq!(fs::read(&dest).unwrap(), payload);
    assert!(progress_events.len() >= 2);
    assert_eq!(
        progress_events.first(),
        Some(&(0, Some(payload.len() as u64)))
    );
    assert_eq!(
        progress_events.last(),
        Some(&(payload.len() as u64, Some(payload.len() as u64)))
    );

    let bad_listener = TcpListener::bind("127.0.0.1:0").expect("bind bad redirect");
    let bad_addr = bad_listener.local_addr().expect("bad addr");
    let bad_handle = std::thread::spawn(move || {
        for loc in [
            "http://169.254.169.254/latest/meta-data",
            "https://evil.example/SHA256SUMS.txt",
        ] {
            if let Ok((mut stream, _)) = bad_listener.accept() {
                let mut req_buf = [0u8; 1024];
                let _ = stream.read(&mut req_buf);
                let resp = format!(
                    "HTTP/1.1 302 Found\r\nLocation: {loc}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                );
                let _ = stream.write_all(resp.as_bytes());
                let _ = stream.flush();
            }
        }
    });
    assert!(fetch_checksums_text(&format!("http://{bad_addr}/SHA256SUMS.txt")).is_err());
    assert!(
        download_file_with_sha256(
            &format!("http://{bad_addr}/release.tar.gz"),
            &dir.join("blocked.bin"),
            None,
            |_, _| {}
        )
        .is_err()
    );
    bad_handle.join().unwrap();

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn download_verify_and_install_verifies_checksum_and_aborts_on_mismatch() {
    let gz = gzip_tar_bytes(&[
        build_tar_entry("mandrake/", 0o755, b'5', b"", None),
        build_tar_entry(
            "mandrake/mandrake-launcher",
            0o755,
            b'0',
            b"v2-launcher",
            None,
        ),
        build_tar_entry("mandrake/mandrake", 0o755, b'0', b"v2-game", None),
    ]);
    let good_sha = sha256_hex(&gz);
    let asset_name = "mandrake-v0.2.0-linux-x86_64.tar.gz";
    let good_sums = format!("{good_sha}  {asset_name}\n");
    let bad_sums = format!("{}  {asset_name}\n", "0".repeat(64));

    let spawn_server = |archive_body: Vec<u8>, sums_body: Vec<u8>| {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
        let addr = listener.local_addr().expect("addr");
        let handle = std::thread::spawn(move || {
            for _ in 0..2 {
                if let Ok((mut stream, _)) = listener.accept() {
                    let mut req = [0u8; 2048];
                    let n = stream.read(&mut req).unwrap_or(0);
                    let req_str = String::from_utf8_lossy(&req[..n]);
                    let body = if req_str.contains("SHA256SUMS.txt") {
                        &sums_body
                    } else {
                        &archive_body
                    };
                    let hdr = format!(
                        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        body.len()
                    );
                    let _ = stream.write_all(hdr.as_bytes());
                    let _ = stream.write_all(body);
                    let _ = stream.flush();
                }
            }
        });
        (addr, handle)
    };

    let target = ReleaseTarget {
        os: "linux",
        arch: "x86_64",
    };

    let dir = fresh_temp_dir("e2e-verify");
    let install_root = dir.join("install");
    fs::create_dir_all(&install_root).unwrap();
    fs::write(install_root.join("mandrake-launcher"), b"v1-launcher").unwrap();
    fs::write(install_root.join("mandrake.toml"), b"user = 1\n").unwrap();

    let location = InstallLocation {
        install_root: install_root.clone(),
        launcher_exe: install_root.join("mandrake-launcher"),
        is_macos_bundle: false,
    };

    let (bad_addr, bad_handle) = spawn_server(gz.clone(), bad_sums.into_bytes());
    let bad_release = ReleaseInfo {
        tag_name: "v0.2.0".to_owned(),
        version: SemVer::parse("v0.2.0").unwrap(),
        html_url: GITHUB_RELEASES_PAGE_URL.to_owned(),
        body: String::new(),
        asset: Some(ReleaseAsset {
            name: asset_name.to_owned(),
            download_url: format!("http://{bad_addr}/{asset_name}"),
            size: gz.len() as u64,
        }),
        archive_format: Some(ArchiveFormat::TarGz),
        checksums_asset: Some(ReleaseAsset {
            name: "SHA256SUMS.txt".to_owned(),
            download_url: format!("http://{bad_addr}/SHA256SUMS.txt"),
            size: 100,
        }),
    };

    let mut stages = Vec::new();
    let err = download_verify_and_install(
        &bad_release,
        &location,
        target,
        |_, _| {},
        |s| stages.push(s.to_owned()),
    )
    .expect_err("checksum mismatch must abort");
    bad_handle.join().unwrap();
    assert!(err.contains("mismatch"));
    assert_eq!(stages, vec!["verifying"]);
    assert_eq!(
        fs::read(install_root.join("mandrake-launcher")).unwrap(),
        b"v1-launcher"
    );

    let (good_addr, good_handle) = spawn_server(gz.clone(), good_sums.into_bytes());
    let good_release = ReleaseInfo {
        asset: Some(ReleaseAsset {
            name: asset_name.to_owned(),
            download_url: format!("http://{good_addr}/{asset_name}"),
            size: gz.len() as u64,
        }),
        checksums_asset: Some(ReleaseAsset {
            name: "SHA256SUMS.txt".to_owned(),
            download_url: format!("http://{good_addr}/SHA256SUMS.txt"),
            size: 100,
        }),
        ..bad_release
    };

    stages.clear();
    let outcome = download_verify_and_install(
        &good_release,
        &location,
        target,
        |_, _| {},
        |s| stages.push(s.to_owned()),
    )
    .expect("matching checksum installs cleanly");
    good_handle.join().unwrap();
    assert_eq!(stages, vec!["verifying", "installing"]);
    assert!(
        outcome
            .updated_files
            .contains(&"mandrake-launcher".to_owned())
    );
    assert_eq!(
        fs::read(install_root.join("mandrake-launcher")).unwrap(),
        b"v2-launcher"
    );
    assert_eq!(
        fs::read_to_string(install_root.join("mandrake.toml")).unwrap(),
        "user = 1\n"
    );

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn missing_checksums_asset_and_missing_entry_abort_before_archive_download() {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    let target = ReleaseTarget {
        os: "linux",
        arch: "x86_64",
    };
    let asset_name = "mandrake-v0.2.0-linux-x86_64.tar.gz";
    let dir = fresh_temp_dir("missing-sums");
    let install_root = dir.join("install");
    fs::create_dir_all(&install_root).unwrap();
    let location = InstallLocation {
        install_root: install_root.clone(),
        launcher_exe: install_root.join("mandrake-launcher"),
        is_macos_bundle: false,
    };

    let no_sums_release = ReleaseInfo {
        tag_name: "v0.2.0".to_owned(),
        version: SemVer::parse("v0.2.0").unwrap(),
        html_url: GITHUB_RELEASES_PAGE_URL.to_owned(),
        body: String::new(),
        asset: Some(ReleaseAsset {
            name: asset_name.to_owned(),
            download_url: "https://github.com/bbeazley/mandrake/releases/download/v0.2.0/mandrake-v0.2.0-linux-x86_64.tar.gz".to_owned(),
            size: 100,
        }),
        archive_format: Some(ArchiveFormat::TarGz),
        checksums_asset: None,
    };
    let err = download_verify_and_install(&no_sums_release, &location, target, |_, _| {}, |_| {})
        .expect_err("missing SHA256SUMS.txt must be rejected");
    assert!(err.contains("SHA256SUMS.txt"));

    let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
    let addr = listener.local_addr().expect("addr");
    let archive_hits = Arc::new(AtomicUsize::new(0));
    let archive_hits_bg = Arc::clone(&archive_hits);
    let handle = std::thread::spawn(move || {
        if let Ok((mut stream, _)) = listener.accept() {
            let mut req = [0u8; 2048];
            let n = stream.read(&mut req).unwrap_or(0);
            let req_str = String::from_utf8_lossy(&req[..n]);
            if !req_str.contains("SHA256SUMS.txt") {
                archive_hits_bg.fetch_add(1, Ordering::Relaxed);
            }
            let body = format!("{}  other-platform.zip\n", "a".repeat(64));
            let hdr = format!(
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                body.len()
            );
            let _ = stream.write_all(hdr.as_bytes());
            let _ = stream.write_all(body.as_bytes());
            let _ = stream.flush();
        }
    });

    let missing_entry_release = ReleaseInfo {
        asset: Some(ReleaseAsset {
            name: asset_name.to_owned(),
            download_url: format!("http://{addr}/{asset_name}"),
            size: 100,
        }),
        checksums_asset: Some(ReleaseAsset {
            name: "SHA256SUMS.txt".to_owned(),
            download_url: format!("http://{addr}/SHA256SUMS.txt"),
            size: 100,
        }),
        ..no_sums_release
    };
    let err =
        download_verify_and_install(&missing_entry_release, &location, target, |_, _| {}, |_| {})
            .expect_err("missing asset entry in SHA256SUMS.txt must fail fast");
    handle.join().unwrap();
    assert!(err.contains("does not contain a checksum entry"));
    assert_eq!(
        archive_hits.load(Ordering::Relaxed),
        0,
        "archive must not be downloaded when SHA256SUMS.txt lacks the target entry"
    );

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn github_host_allowlist_and_non_loopback_http_rejected() {
    let spoofed_userinfo_url = format!("https://{}@evil.example/SHA256SUMS.txt", "github.com");
    let payload = serde_json::json!({
        "tag_name": "v0.4.0",
        "html_url": "https://evil.example/releases/v0.4.0",
        "body": "",
        "assets": [
            {
                "name": "mandrake-v0.4.0-linux-x86_64.tar.gz",
                "browser_download_url": "https://evil.example/mandrake-v0.4.0-linux-x86_64.tar.gz",
                "size": 123
            },
            {
                "name": "mandrake-v0.4.0-windows-x86_64.zip",
                "browser_download_url": "https://objects.githubusercontent.com/bucket/mandrake-v0.4.0-windows-x86_64.zip",
                "size": 456
            },
            {
                "name": "mandrake-v0.4.0-macos-arm64.zip",
                "browser_download_url": "https://release-assets.githubusercontent.com/item/mandrake-v0.4.0-macos-arm64.zip",
                "size": 789
            },
            {
                "name": "SHA256SUMS.txt",
                "browser_download_url": spoofed_userinfo_url,
                "size": 64
            }
        ]
    });
    let bytes = serde_json::to_vec(&payload).unwrap();

    let linux_info = parse_github_release(
        &bytes,
        ReleaseTarget {
            os: "linux",
            arch: "x86_64",
        },
    )
    .expect("parse");
    assert_eq!(linux_info.html_url, GITHUB_RELEASES_PAGE_URL);
    assert!(linux_info.asset.is_none());
    assert!(linux_info.checksums_asset.is_none());

    let win_info = parse_github_release(
        &bytes,
        ReleaseTarget {
            os: "windows",
            arch: "x86_64",
        },
    )
    .expect("parse win");
    assert!(win_info.asset.is_some());

    let mac_info = parse_github_release(
        &bytes,
        ReleaseTarget {
            os: "macos",
            arch: "aarch64",
        },
    )
    .expect("parse mac");
    assert!(mac_info.asset.is_some());

    for bad_url in [
        "http://github.com/bbeazley/mandrake/releases/download/v0.4.0/SHA256SUMS.txt",
        "https://github.com.evil.example/SHA256SUMS.txt",
        spoofed_userinfo_url.as_str(),
        "http://192.168.1.50/SHA256SUMS.txt",
    ] {
        assert!(
            !is_allowed_github_download_url(bad_url),
            "expected rejection for {bad_url}"
        );
        assert!(fetch_checksums_text(bad_url).is_err());
    }
}

#[test]
fn tar_hardening_rejects_overflow_dir_payload_dir_cap_and_duplicate_entries() {
    let dir = fresh_temp_dir("tar-hardening");

    let pax_record = format!("29 size={}\n", u64::MAX);
    assert_eq!(pax_record.len(), 29);
    let overflow_gz = gzip_tar_bytes(&[
        build_tar_entry("PaxHeader", 0o644, b'x', pax_record.as_bytes(), None),
        build_tar_entry("mandrake/", 0o755, b'5', b"", None),
    ]);
    let mut dec = GzDecoder::new(Cursor::new(overflow_gz));
    let err = extract_tar_reader_to_dir(&mut dec, &dir.join("overflow"), Some("mandrake"))
        .expect_err("u64::MAX size + pad must fail with overflow");
    assert!(err.contains("overflow"), "unexpected err: {err}");

    let nonzero_dir_gz = gzip_tar_bytes(&[build_tar_entry(
        "mandrake/subdir",
        0o755,
        b'5',
        b"bad-dir-payload",
        None,
    )]);
    let mut dec = GzDecoder::new(Cursor::new(nonzero_dir_gz));
    let err = extract_tar_reader_to_dir(&mut dec, &dir.join("dir_payload"), Some("mandrake"))
        .expect_err("non-zero size on b'5' dir must fail");
    assert!(err.contains("non-zero size"), "unexpected err: {err}");

    let many_dirs: Vec<Vec<u8>> = (0..=MAX_TAR_ENTRIES)
        .map(|i| build_tar_entry(&format!("mandrake/d{i}"), 0o755, b'5', b"", None))
        .collect();
    let cap_gz = gzip_tar_bytes(&many_dirs);
    let mut dec = GzDecoder::new(Cursor::new(cap_gz));
    let err = extract_tar_reader_to_dir(&mut dec, &dir.join("dir_cap"), Some("mandrake"))
        .expect_err("excessive b'5' dirs must exceed entry cap");
    assert!(err.contains("maximum entry limit"), "unexpected err: {err}");

    let dup_tar_gz = gzip_tar_bytes(&[
        build_tar_entry("mandrake/mandrake-launcher", 0o755, b'0', b"one", None),
        build_tar_entry("mandrake/./mandrake-launcher", 0o755, b'0', b"two", None),
    ]);
    let mut dec = GzDecoder::new(Cursor::new(dup_tar_gz));
    let err = extract_tar_reader_to_dir(&mut dec, &dir.join("dup_tar"), Some("mandrake"))
        .expect_err("duplicate normalized tar paths must be rejected");
    assert!(err.contains("duplicate"), "unexpected err: {err}");

    let dup_zip_bytes = build_stored_zip(&[
        ("mandrake/mandrake-launcher.exe", b"one"),
        ("mandrake-launcher.exe", b"two"),
    ]);
    let dup_zip_path = dir.join("dup.zip");
    fs::write(&dup_zip_path, &dup_zip_bytes).unwrap();
    let win_root = dir.join("win_install");
    fs::create_dir_all(&win_root).unwrap();
    let err = install_windows_zip(&dup_zip_path, &win_root)
        .expect_err("duplicate normalized zip paths must be rejected");
    assert!(err.contains("duplicate"), "unexpected err: {err}");

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn macos_zip_prevalidation_symlink_checks_and_rollback() {
    let dir = fresh_temp_dir("macos-hardening");

    let bad_zip = build_stored_zip(&[("../escape.txt", b"evil")]);
    let bad_zip_path = dir.join("bad-mac.zip");
    fs::write(&bad_zip_path, &bad_zip).unwrap();
    let err = validate_macos_zip_archive(&bad_zip_path)
        .expect_err("unsafe path in macOS zip must be rejected before ditto");
    assert!(err.contains("unsafe") || err.contains("Refused"));

    let good_zip = build_stored_zip(&[
        ("Mandrake.app/Contents/MacOS/mandrake-launcher", b"bin"),
        ("README.txt", b"readme"),
    ]);
    let good_zip_path = dir.join("good-mac.zip");
    fs::write(&good_zip_path, &good_zip).unwrap();
    assert!(validate_macos_zip_archive(&good_zip_path).is_ok());

    #[cfg(unix)]
    {
        use std::os::unix::fs::{PermissionsExt, symlink};

        let install_root = dir.join("apps_sym");
        fs::create_dir_all(&install_root).unwrap();
        let stage_top = dir.join("stage_top_sym");
        let launcher = stage_top.join("Mandrake.app/Contents/MacOS/mandrake-launcher");
        fs::create_dir_all(launcher.parent().unwrap()).unwrap();
        fs::write(&launcher, b"bin").unwrap();
        symlink("/etc/hosts", stage_top.join("README.txt")).unwrap();
        let err = install_macos_staged(&stage_top, &install_root)
            .expect_err("top-level symlink must be rejected");
        assert!(err.contains("symlink"), "unexpected err: {err}");

        let stage_esc = dir.join("stage_esc_sym");
        let launcher = stage_esc.join("Mandrake.app/Contents/MacOS/mandrake-launcher");
        fs::create_dir_all(launcher.parent().unwrap()).unwrap();
        fs::write(&launcher, b"bin").unwrap();
        symlink(
            "../../../outside",
            stage_esc.join("Mandrake.app/Contents/escape"),
        )
        .unwrap();
        let err = install_macos_staged(&stage_esc, &install_root)
            .expect_err("bundle-escaping symlink must be rejected");
        assert!(err.contains("escaping"), "unexpected err: {err}");

        let stage_ok = dir.join("stage_ok_sym");
        let launcher = stage_ok.join("Mandrake.app/Contents/MacOS/mandrake-launcher");
        fs::create_dir_all(launcher.parent().unwrap()).unwrap();
        fs::write(&launcher, b"bin-ok").unwrap();
        let res_dir = stage_ok.join("Mandrake.app/Contents/Resources");
        fs::create_dir_all(&res_dir).unwrap();
        symlink("../MacOS/mandrake-launcher", res_dir.join("launcher-link")).unwrap();
        let ok_install_root = dir.join("apps_ok_sym");
        fs::create_dir_all(&ok_install_root).unwrap();
        assert!(install_macos_staged(&stage_ok, &ok_install_root).is_ok());

        if std::env::var("USER").as_deref() != Ok("root") {
            let rb_root = dir.join("apps_rollback");
            let old_m = rb_root.join("Mandrake.app/Contents/MacOS/mandrake-launcher");
            fs::create_dir_all(old_m.parent().unwrap()).unwrap();
            fs::write(&old_m, b"v1-launcher").unwrap();
            let old_b = rb_root.join("Mandrake Ballistic.app/Contents/MacOS/mandrake-ballistic");
            fs::create_dir_all(old_b.parent().unwrap()).unwrap();
            fs::write(&old_b, b"v1-ballistic").unwrap();

            let locked_parent = rb_root.join("Mandrake Ballistic.app.old/locked");
            fs::create_dir_all(&locked_parent).unwrap();
            fs::write(locked_parent.join("blocker"), b"x").unwrap();
            fs::set_permissions(&locked_parent, fs::Permissions::from_mode(0o555)).unwrap();

            let rb_stage = dir.join("stage_rollback");
            let new_m = rb_stage.join("Mandrake.app/Contents/MacOS/mandrake-launcher");
            fs::create_dir_all(new_m.parent().unwrap()).unwrap();
            fs::write(&new_m, b"v2-launcher").unwrap();
            let new_b = rb_stage.join("Mandrake Ballistic.app/Contents/MacOS/mandrake-ballistic");
            fs::create_dir_all(new_b.parent().unwrap()).unwrap();
            fs::write(&new_b, b"v2-ballistic").unwrap();

            let err = install_macos_staged(&rb_stage, &rb_root)
                .expect_err("blocked second bundle backup removal must trigger rollback");
            fs::set_permissions(&locked_parent, fs::Permissions::from_mode(0o755)).unwrap();
            assert!(err.contains("Mandrake Ballistic.app.old"), "err: {err}");
            assert_eq!(
                fs::read(rb_root.join("Mandrake.app/Contents/MacOS/mandrake-launcher")).unwrap(),
                b"v1-launcher",
                "Mandrake.app must be rolled back to v1 on partial failure"
            );
            assert!(
                !rb_root.join("Mandrake.app.old").exists(),
                "Mandrake.app.old must be restored during rollback"
            );
        }
    }

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn forwarded_relaunch_args_omits_stale_cli_theme_or_scale_when_changed_in_session() {
    let raw: Vec<String> = [
        "mandrake-launcher",
        "--config-dir",
        "/tmp/cfg",
        "--theme",
        "dark",
        "--scale",
        "175%",
        "--capture-tabs",
        "/tmp/shots",
    ]
    .into_iter()
    .map(str::to_owned)
    .collect();

    assert_eq!(
        forwarded_relaunch_args_with_overrides(raw.clone(), true, true),
        vec![
            "--config-dir",
            "/tmp/cfg",
            "--theme",
            "dark",
            "--scale",
            "175%"
        ]
    );
    assert_eq!(
        forwarded_relaunch_args_with_overrides(raw.clone(), false, true),
        vec!["--config-dir", "/tmp/cfg", "--scale", "175%"]
    );
    assert_eq!(
        forwarded_relaunch_args_with_overrides(raw.clone(), true, false),
        vec!["--config-dir", "/tmp/cfg", "--theme", "dark"]
    );
    assert_eq!(
        forwarded_relaunch_args_with_overrides(raw, false, false),
        vec!["--config-dir", "/tmp/cfg"]
    );

    let raw_eq: Vec<String> = [
        "mandrake-launcher",
        "--config-dir=/tmp/cfg",
        "--theme=light",
        "--scale=150%",
    ]
    .into_iter()
    .map(str::to_owned)
    .collect();
    assert_eq!(
        forwarded_relaunch_args_with_overrides(raw_eq, false, false),
        vec!["--config-dir=/tmp/cfg"]
    );
}

#[test]
fn future_proof_release_file_and_executable_and_macos_bundle_allowlists() {
    for allowed in [
        "mandrake",
        "mandrake.exe",
        "mandrake.sh",
        "mandrake-launcher",
        "mandrake-launcher.exe",
        "mandrake-ballistic",
        "mandrake-ballistic.exe",
        "mandrake-server",
        "mandrake-server.exe",
        "mandrake-replay_tool",
        "mandrake-replay_tool.exe",
        "mandrake-0tool-2",
        "mandrake.original.toml",
        "server.example.toml",
        "future.tool.example.toml",
        "custom_cfg.original.toml",
        "README.txt",
        "THIRD_PARTY_NOTICES.md",
        "LICENSE-MIT",
        "LICENSE-APACHE-2.0",
    ] {
        assert!(
            is_allowed_release_file(allowed),
            "expected allowed release file: {allowed}"
        );
    }

    for rejected in [
        "",
        ".hidden",
        ".example.toml",
        ".mandrake-server",
        "mandrake-",
        "mandrake-.exe",
        "mandrake--bad",
        "mandrake-_bad",
        "mandrake-Server",
        "mandrake-server.toml",
        "mandrake-server.exe.exe",
        "mandrake-server.old",
        "mandrake-server.dll",
        "mandrake.toml",
        "server.toml",
        "launcher.toml",
        "controls.toml",
        "presets.toml",
        "evil.exe",
        "foo..bar.example.toml",
        ".foo.example.toml",
        "sub/mandrake-server",
        "sub\\mandrake-server.exe",
        "LICENSE-",
        "LICENSE-../evil",
    ] {
        assert!(
            !is_allowed_release_file(rejected),
            "expected rejected release file: {rejected}"
        );
    }

    #[cfg(unix)]
    {
        for exec in [
            "mandrake",
            "mandrake.sh",
            "mandrake-launcher",
            "mandrake-ballistic",
            "mandrake-server",
            "mandrake-future_tool2",
        ] {
            assert!(
                is_executable_release_file(exec),
                "expected executable: {exec}"
            );
        }
        for non_exec in [
            "mandrake.exe",
            "mandrake-server.exe",
            "mandrake-server.toml",
            "server.example.toml",
            "README.txt",
            "mandrake-",
            "mandrake--bad",
        ] {
            assert!(
                !is_executable_release_file(non_exec),
                "expected non-executable: {non_exec}"
            );
        }
    }

    for bundle in [
        "Mandrake.app",
        "Mandrake Ballistic.app",
        "Mandrake Server.app",
        "Mandrake Dedicated_Server-2.app",
    ] {
        assert!(
            is_allowed_macos_bundle(bundle),
            "expected allowed macOS bundle: {bundle}"
        );
    }

    for bad_bundle in [
        "Mandrake .app",
        "Mandrake  .app",
        "Mandrake  Server.app",
        "Mandrake Server .app",
        "Mandrake ../Evil.app",
        "Mandrake Foo/Bar.app",
        "Other.app",
        "Mandrake.app.old",
        "",
    ] {
        assert!(
            !is_allowed_macos_bundle(bad_bundle),
            "expected rejected macOS bundle: {bad_bundle}"
        );
    }
}

#[test]
fn macos_staged_install_discovers_future_bundles_and_companion_binaries() {
    let dir = fresh_temp_dir("macos-future-bundles");
    let install_root = dir.join("Applications");
    let stage_dir = dir.join("stage");
    fs::create_dir_all(&install_root).unwrap();

    let new_launcher = stage_dir.join("Mandrake.app/Contents/MacOS/mandrake-launcher");
    fs::create_dir_all(new_launcher.parent().unwrap()).unwrap();
    fs::write(&new_launcher, b"mac-launcher").unwrap();

    let new_server_app = stage_dir.join("Mandrake Server.app/Contents/MacOS/mandrake-server");
    fs::create_dir_all(new_server_app.parent().unwrap()).unwrap();
    fs::write(&new_server_app, b"mac-server-app").unwrap();

    let ignored_app = stage_dir.join("Other.app/Contents/MacOS/other");
    fs::create_dir_all(ignored_app.parent().unwrap()).unwrap();
    fs::write(&ignored_app, b"ignored").unwrap();

    fs::write(stage_dir.join("mandrake-server"), b"cli-server").unwrap();
    fs::write(stage_dir.join("server.example.toml"), b"port = 3453\n").unwrap();
    fs::write(stage_dir.join("server.toml"), b"DO_NOT_INSTALL").unwrap();

    let installed = install_macos_staged(&stage_dir, &install_root).expect("macos install");
    assert_eq!(installed.first().map(String::as_str), Some("Mandrake.app"));
    assert!(installed.contains(&"Mandrake Server.app".to_owned()));
    assert!(installed.contains(&"mandrake-server".to_owned()));
    assert!(installed.contains(&"server.example.toml".to_owned()));
    assert!(!installed.contains(&"Other.app".to_owned()));
    assert!(!installed.contains(&"server.toml".to_owned()));

    assert_eq!(
        fs::read(install_root.join("Mandrake Server.app/Contents/MacOS/mandrake-server")).unwrap(),
        b"mac-server-app"
    );
    assert_eq!(
        fs::read(install_root.join("mandrake-server")).unwrap(),
        b"cli-server"
    );
    assert!(!install_root.join("Other.app").exists());
    assert!(!install_root.join("server.toml").exists());

    let _ = fs::remove_dir_all(&dir);
}
