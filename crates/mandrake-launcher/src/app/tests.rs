use super::*;

#[test]
fn menu_art_options_deduplicates_800x600_and_preserves_missing_selection() {
    let installed = vec![
        "Expansive Interface 1024x768".to_owned(),
        mandrake_tag::tag_files::INTERFACE_800X600.to_owned(),
        "Zeta HUD".to_owned(),
    ];

    let opts = menu_art_options(&installed, &MenuArtPref::Art800x600);
    assert_eq!(
        opts,
        vec![
            MenuArtPref::Art800x600,
            MenuArtPref::Stock,
            MenuArtPref::Plugin("Expansive Interface 1024x768".to_owned()),
            MenuArtPref::Plugin("Zeta HUD".to_owned()),
        ]
    );

    let missing = MenuArtPref::Plugin("Uninstalled Interface".to_owned());
    let opts = menu_art_options(&installed, &missing);
    assert_eq!(opts.last(), Some(&missing));
}

#[test]
fn cli_theme_override_applies_without_clobbering_saved_preference() {
    let dir = std::env::temp_dir().join(format!(
        "mandrake-launcher-theme-override-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("create temp dir");

    let saved = LauncherState {
        theme: LauncherTheme::Dark,
        ..LauncherState::default()
    };
    saved.save(&dir).expect("save dark theme");

    let ctx = egui::Context::default();
    LauncherApp::configure_style(&ctx);

    let mut app = LauncherApp::new(dir.clone(), None, Some(LauncherTheme::Light));
    app.apply_active_theme(&ctx);
    assert_eq!(app.active_theme, LauncherTheme::Light);
    assert_eq!(app.state.theme, LauncherTheme::Dark);
    assert_eq!(ctx.theme(), egui::Theme::Light);

    app.save_launcher_state();
    assert_eq!(LauncherState::load(&dir).theme, LauncherTheme::Dark);

    app.select_theme(&ctx, LauncherTheme::Light);
    assert_eq!(app.active_theme, LauncherTheme::Light);
    assert_eq!(app.state.theme, LauncherTheme::Light);
    assert_eq!(LauncherState::load(&dir).theme, LauncherTheme::Light);

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn launch_preview_reflects_saved_plugin_profiles_for_each_game() {
    use mandrake_conf::plugins::{AddonChoice, EnhancementMode, PluginProfilesConfig};

    let dir = std::env::temp_dir().join(format!(
        "mandrake-launcher-plugin-preview-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("create temp dir");

    let mut cfg = PluginProfilesConfig::default();
    cfg.active_myth2_mut().formation_addon = AddonChoice::Stock;
    cfg.active_myth2_mut().disabled_plugins = vec!["HiddenMod".to_owned()];
    cfg.active_tfl_mut().enhancement_mode = EnhancementMode::Custom;
    cfg.active_tfl_mut().enhancement_packs = vec!["TFL Detail".to_owned()];
    cfg.active_myth3_mut().plugins = vec!["wolf.tag".to_owned()];
    cfg.active_myth3_mut().local_overrides = true;
    cfg.save_to_config_dir(&dir).expect("save plugins.toml");

    let mut app = LauncherApp::new(dir.clone(), None, None);

    app.state.game = Game::Myth2;
    let m2_preview = app.launch_preview_result().expect("m2 preview");
    assert!(m2_preview.contains("--formation-addon stock"));
    assert!(m2_preview.contains("--disabled-plugins HiddenMod"));

    app.state.game = Game::Tfl;
    let tfl_preview = app.launch_preview_result().expect("tfl preview");
    assert!(tfl_preview.contains("--enhancement-pack \"TFL Detail\""));

    app.state.game = Game::Myth3;
    let m3_preview = app.launch_preview_result().expect("m3 preview");
    assert!(m3_preview.contains("--plugin wolf.tag"));
    assert!(m3_preview.contains("--m3-local"));

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn can_play_blocks_only_tfl_while_tfl_sprite_cache_job_is_active() {
    let dir = std::env::temp_dir().join(format!(
        "mandrake-launcher-tfl-cache-guard-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    let m2_dir = dir.join("myth2");
    let tfl_dir = dir.join("tfl");
    let m3_dir = dir.join("myth3");

    let mut dng2 = vec![0u8; 128];
    dng2[0..2].copy_from_slice(&2u16.to_be_bytes());
    dng2[124..128].copy_from_slice(b"dng2");

    let mut gor = vec![0u8; 0x80];
    gor[0x00..0x02].copy_from_slice(&1u16.to_be_bytes());
    gor[0x02..0x04].copy_from_slice(&1u16.to_be_bytes());
    gor[0x28..0x2c].copy_from_slice(&0x80u32.to_be_bytes());
    gor[0x2c..0x2e].copy_from_slice(&1u16.to_be_bytes());
    gor[0x2e..0x30].copy_from_slice(&64u16.to_be_bytes());
    let mut tag_hdr = vec![0u8; 64];
    tag_hdr[0x20..0x24].copy_from_slice(b"mesh");
    tag_hdr[0x24..0x28].copy_from_slice(b"00tm");
    tag_hdr[0x30..0x34].copy_from_slice(&0x80u32.to_be_bytes());
    tag_hdr[0x3c..0x40].copy_from_slice(b"myth");
    gor.extend_from_slice(&tag_hdr);

    std::fs::create_dir_all(m2_dir.join("tags")).expect("create m2 tags");
    std::fs::write(m2_dir.join("tags/small install"), &dng2).expect("write m2 tag");
    std::fs::create_dir_all(tfl_dir.join("tags")).expect("create tfl tags");
    std::fs::write(tfl_dir.join("tags/TAGS.GOR"), &gor).expect("write tfl tag");
    std::fs::create_dir_all(m3_dir.join("tags")).expect("create m3 tags");
    std::fs::write(m3_dir.join("tags/small.tag"), &dng2).expect("write m3 tag");

    let mut app = LauncherApp::new(dir.clone(), None, None);
    app.folders
        .set_dir(&dir, Game::Myth2, &m2_dir)
        .expect("set m2 dir");
    app.folders
        .set_dir(&dir, Game::Tfl, &tfl_dir)
        .expect("set tfl dir");
    app.folders
        .set_dir(&dir, Game::Myth3, &m3_dir)
        .expect("set m3 dir");

    app.state.game = Game::Tfl;
    assert!(app.can_play().is_ok());

    app.tfl_sprite_cache
        .set_busy_for_test(TflCacheJobKind::Build);
    let err = app.can_play().expect_err("TFL blocked during cache build");
    assert!(err.contains("TFL sprite cache"));

    app.state.game = Game::Myth2;
    assert!(app.can_play().is_ok());

    app.state.game = Game::Myth3;
    assert!(app.can_play().is_ok());

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn night_brightness_launcher_controls_step_clamp_reset_and_persist() {
    let dir = std::env::temp_dir().join(format!(
        "mandrake-launcher-night-brightness-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("create temp dir");

    let mut app = LauncherApp::new(dir.clone(), None, None);
    assert_eq!(app.prefs.night_brightness, NIGHT_BRIGHTNESS_DEFAULT);
    assert!(!app.shipped_modified);

    assert!(app.adjust_night_brightness(NIGHT_BRIGHTNESS_STEP));
    assert_eq!(app.prefs.night_brightness, 10);
    assert!(app.shipped_modified);

    assert!(app.adjust_night_brightness(200));
    assert_eq!(app.prefs.night_brightness, NIGHT_BRIGHTNESS_MAX);
    assert!(!app.adjust_night_brightness(NIGHT_BRIGHTNESS_STEP));

    assert!(app.adjust_night_brightness(-300));
    assert_eq!(app.prefs.night_brightness, NIGHT_BRIGHTNESS_MIN);
    assert!(!app.adjust_night_brightness(-NIGHT_BRIGHTNESS_STEP));

    assert!(app.reset_night_brightness());
    assert_eq!(app.prefs.night_brightness, NIGHT_BRIGHTNESS_DEFAULT);
    assert!(!app.reset_night_brightness());

    app.store
        .clone_preset(
            &PresetId::Shipped(ShippedPreset::ModernRetro),
            "NightTest",
            None,
            None,
            None,
        )
        .expect("clone preset");
    app.select_preset(PresetId::Custom("NightTest".to_owned()));
    assert_eq!(app.prefs.night_brightness, 0);

    assert!(app.adjust_night_brightness(30));
    assert_eq!(app.prefs.night_brightness, 30);
    let reloaded = app
        .store
        .load(&PresetId::Custom("NightTest".to_owned()))
        .expect("reload custom");
    assert_eq!(reloaded.preferences.night_brightness, 30);

    app.select_preset(PresetId::Shipped(ShippedPreset::Original));
    assert_eq!(app.prefs.night_brightness, 0);

    let _ = std::fs::remove_dir_all(&dir);
}

fn sample_release_info() -> ReleaseInfo {
    use crate::updater::{ArchiveFormat, ReleaseAsset, SemVer};
    ReleaseInfo {
        tag_name: "v0.2.0".to_owned(),
        version: SemVer::parse("v0.2.0").expect("valid semver"),
        html_url: "https://github.com/bbeazley/mandrake/releases/tag/v0.2.0".to_owned(),
        body: "## Highlights\n- Self-updating launcher\n- Bug fixes".to_owned(),
        asset: Some(ReleaseAsset {
            name: "mandrake-v0.2.0-linux-x86_64.tar.gz".to_owned(),
            download_url:
                "https://github.com/bbeazley/mandrake/releases/download/v0.2.0/mandrake-v0.2.0-linux-x86_64.tar.gz"
                    .to_owned(),
            size: 18 * 1024 * 1024,
        }),
        archive_format: Some(ArchiveFormat::TarGz),
        checksums_asset: Some(ReleaseAsset {
            name: "SHA256SUMS.txt".to_owned(),
            download_url:
                "https://github.com/bbeazley/mandrake/releases/download/v0.2.0/SHA256SUMS.txt"
                    .to_owned(),
            size: 512,
        }),
    }
}

#[test]
fn update_modal_state_transitions_and_play_and_running_guards() {
    let dir = std::env::temp_dir().join(format!(
        "mandrake-launcher-update-modal-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    let m2_dir = dir.join("myth2");
    let mut dng2 = vec![0u8; 128];
    dng2[0..2].copy_from_slice(&2u16.to_be_bytes());
    dng2[124..128].copy_from_slice(b"dng2");
    std::fs::create_dir_all(m2_dir.join("tags")).expect("create m2 tags");
    std::fs::write(m2_dir.join("tags/small install"), &dng2).expect("write m2 tag");

    let mut app = LauncherApp::new(dir.clone(), None, None);
    app.folders
        .set_dir(&dir, Game::Myth2, &m2_dir)
        .expect("set m2 dir");
    assert!(app.update_modal.is_none());
    assert!(app.can_play().is_ok());

    let release = sample_release_info();
    let loc = InstallLocation {
        install_root: dir.join("install"),
        launcher_exe: dir.join("install/mandrake-launcher"),
        is_macos_bundle: false,
    };

    app.update_modal = Some(UpdateModalState {
        phase: UpdatePhase::Checking,
        target: ReleaseTarget {
            os: "linux",
            arch: "x86_64",
        },
        open: true,
    });

    app.apply_update_event(UpdateWorkerEvent::CheckCompleted(Ok(Box::new(
        UpdateCheckOutcome {
            release: release.clone(),
            is_newer: false,
            install_check: None,
        },
    ))));
    assert!(matches!(
        app.update_modal.as_ref().map(|m| &m.phase),
        Some(UpdatePhase::UpToDate { .. })
    ));

    app.apply_update_event(UpdateWorkerEvent::CheckCompleted(Ok(Box::new(
        UpdateCheckOutcome {
            release: release.clone(),
            is_newer: true,
            install_check: Some(Ok(loc.clone())),
        },
    ))));
    assert!(matches!(
        app.update_modal.as_ref().map(|m| &m.phase),
        Some(UpdatePhase::Available {
            install_check: Ok(_),
            ..
        })
    ));

    let (_tx_game, rx_game) = mpsc::channel();
    app.running_rx = Some(rx_game);
    app.start_update_install(None);
    assert!(
        matches!(
            app.update_modal.as_ref().map(|m| &m.phase),
            Some(UpdatePhase::Available { .. })
        ),
        "install must not start while a game session is running"
    );
    app.running_rx = None;

    app.apply_update_event(UpdateWorkerEvent::DownloadProgress {
        downloaded: 4 * 1024 * 1024,
        total: Some(18 * 1024 * 1024),
    });
    assert!(app.is_update_installing());
    assert!(
        app.can_play()
            .expect_err("play must be blocked during update download")
            .contains("update")
    );

    app.apply_update_event(UpdateWorkerEvent::Verifying);
    assert!(matches!(
        app.update_modal.as_ref().map(|m| &m.phase),
        Some(UpdatePhase::Verifying { .. })
    ));
    assert!(app.is_update_installing());

    app.apply_update_event(UpdateWorkerEvent::Installing);
    assert!(matches!(
        app.update_modal.as_ref().map(|m| &m.phase),
        Some(UpdatePhase::Installing { .. })
    ));
    assert!(app.is_update_installing());

    app.apply_update_event(UpdateWorkerEvent::InstallCompleted(Ok(InstallOutcome {
        launcher_exe: loc.launcher_exe.clone(),
        is_macos_bundle: false,
        updated_files: vec!["mandrake-launcher".to_owned(), "mandrake".to_owned()],
    })));
    assert!(matches!(
        app.update_modal.as_ref().map(|m| &m.phase),
        Some(UpdatePhase::Installed { .. })
    ));
    assert!(!app.is_update_installing());
    assert!(app.can_play().is_ok());
    assert!(
        app.status_notice
            .as_deref()
            .is_some_and(|s| s.contains("v0.2.0"))
    );

    app.update_modal.as_mut().unwrap().open = false;
    app.open_update_modal(None);
    assert!(app.update_modal.as_ref().unwrap().open);
    assert!(matches!(
        app.update_modal.as_ref().map(|m| &m.phase),
        Some(UpdatePhase::Installed { .. })
    ));

    app.apply_update_event(UpdateWorkerEvent::InstallCompleted(Err(
        "SHA-256 checksum mismatch".to_owned(),
    )));
    assert!(matches!(
        app.update_modal.as_ref().map(|m| &m.phase),
        Some(UpdatePhase::Error {
            release: Some(_),
            ..
        })
    ));

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn update_modal_renders_all_phases_in_dark_and_light_themes() {
    let dir = std::env::temp_dir().join(format!(
        "mandrake-launcher-update-render-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("create temp dir");

    let release = sample_release_info();
    let loc = InstallLocation {
        install_root: dir.join("install"),
        launcher_exe: dir.join("install/mandrake-launcher"),
        is_macos_bundle: false,
    };

    let phases = vec![
        UpdatePhase::Checking,
        UpdatePhase::UpToDate {
            release: release.clone(),
        },
        UpdatePhase::Available {
            release: release.clone(),
            install_check: Ok(loc.clone()),
        },
        UpdatePhase::Available {
            release: release.clone(),
            install_check: Err("Self-update disabled for Cargo dev build".to_owned()),
        },
        UpdatePhase::Downloading {
            release: release.clone(),
            downloaded: 9 * 1024 * 1024,
            total: Some(18 * 1024 * 1024),
        },
        UpdatePhase::Verifying {
            release: release.clone(),
        },
        UpdatePhase::Installing {
            release: release.clone(),
        },
        UpdatePhase::Installed {
            release: release.clone(),
            outcome: InstallOutcome {
                launcher_exe: loc.launcher_exe,
                is_macos_bundle: false,
                updated_files: vec!["mandrake-launcher".to_owned(), "mandrake".to_owned()],
            },
        },
        UpdatePhase::Error {
            message: "Could not reach GitHub Releases".to_owned(),
            release: Some(release),
        },
    ];

    for theme in [LauncherTheme::Dark, LauncherTheme::Light] {
        let ctx = egui::Context::default();
        LauncherApp::configure_style(&ctx);
        let mut app = LauncherApp::new(dir.clone(), None, Some(theme));
        app.apply_active_theme(&ctx);

        for phase in &phases {
            app.update_modal = Some(UpdateModalState {
                phase: phase.clone(),
                target: ReleaseTarget {
                    os: "linux",
                    arch: "x86_64",
                },
                open: true,
            });
            let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
                app.render_header(ui);
                app.render_update_modal(ui.ctx());
            });
            output.textures_delta.clear();
        }
    }

    let _ = std::fs::remove_dir_all(&dir);
}

fn sample_release_with_tag(tag: &str) -> ReleaseInfo {
    use crate::updater::{ArchiveFormat, ReleaseAsset, SemVer};
    ReleaseInfo {
        tag_name: tag.to_owned(),
        version: SemVer::parse(tag).expect("valid semver"),
        html_url: format!("https://github.com/bbeazley/mandrake/releases/tag/{tag}"),
        body: format!("## Highlights for {tag}\n- Self-updating launcher\n- Bug fixes"),
        asset: Some(ReleaseAsset {
            name: format!("mandrake-{tag}-linux-x86_64.tar.gz"),
            download_url: format!(
                "https://github.com/bbeazley/mandrake/releases/download/{tag}/mandrake-{tag}-linux-x86_64.tar.gz"
            ),
            size: 18 * 1024 * 1024,
        }),
        archive_format: Some(ArchiveFormat::TarGz),
        checksums_asset: Some(ReleaseAsset {
            name: "SHA256SUMS.txt".to_owned(),
            download_url: format!(
                "https://github.com/bbeazley/mandrake/releases/download/{tag}/SHA256SUMS.txt"
            ),
            size: 512,
        }),
    }
}

#[test]
fn silent_update_check_populates_clears_and_ignores_errors_silently() {
    let dir = std::env::temp_dir().join(format!(
        "mandrake-launcher-silent-update-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("create temp dir");

    let mut app = LauncherApp::new(dir.clone(), None, None);
    assert!(app.update_rx.is_none());
    assert!(app.update_modal.is_none());
    assert!(app.available_update.is_none());
    assert!(app.visible_update_banner_release().is_none());

    let release = sample_release_with_tag("v0.2.0");
    let loc = InstallLocation {
        install_root: dir.join("install"),
        launcher_exe: dir.join("install/mandrake-launcher"),
        is_macos_bundle: false,
    };

    let (_tx_err, rx_err) = mpsc::channel();
    app.update_rx = Some(rx_err);
    app.apply_update_event(UpdateWorkerEvent::CheckCompleted(Err(
        "network timeout".to_owned()
    )));
    assert!(app.update_rx.is_none());
    assert!(app.update_modal.is_none());
    assert!(app.available_update.is_none());
    assert!(app.error_notice.is_none());
    assert!(app.status_notice.is_none());

    let (_tx_avail, rx_avail) = mpsc::channel();
    app.update_rx = Some(rx_avail);
    app.apply_update_event(UpdateWorkerEvent::CheckCompleted(Ok(Box::new(
        UpdateCheckOutcome {
            release: release.clone(),
            is_newer: true,
            install_check: Some(Ok(loc.clone())),
        },
    ))));
    assert!(app.update_rx.is_none());
    assert!(app.update_modal.is_none());
    assert!(app.error_notice.is_none());
    assert!(app.status_notice.is_none());
    assert_eq!(
        app.available_update
            .as_ref()
            .map(|o| o.release.tag_name.as_str()),
        Some("v0.2.0")
    );
    assert_eq!(
        app.visible_update_banner_release()
            .map(|r| r.tag_name.as_str()),
        Some("v0.2.0")
    );

    let (_tx_up, rx_up) = mpsc::channel();
    app.update_rx = Some(rx_up);
    app.apply_update_event(UpdateWorkerEvent::CheckCompleted(Ok(Box::new(
        UpdateCheckOutcome {
            release,
            is_newer: false,
            install_check: None,
        },
    ))));
    assert!(app.update_rx.is_none());
    assert!(app.update_modal.is_none());
    assert!(app.available_update.is_none());
    assert!(app.visible_update_banner_release().is_none());

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn clicking_update_upgrades_inflight_silent_check_and_reuses_cached_available_outcome() {
    let dir = std::env::temp_dir().join(format!(
        "mandrake-launcher-upgrade-silent-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("create temp dir");

    let mut app = LauncherApp::new(dir.clone(), None, None);
    let release = sample_release_with_tag("v0.2.0");
    let loc = InstallLocation {
        install_root: dir.join("install"),
        launcher_exe: dir.join("install/mandrake-launcher"),
        is_macos_bundle: false,
    };

    let (tx, rx) = mpsc::channel();
    app.update_rx = Some(rx);
    app.open_update_modal(None);
    assert!(matches!(
        app.update_modal.as_ref().map(|m| (&m.phase, m.open)),
        Some((UpdatePhase::Checking, true))
    ));
    assert!(app.update_rx.is_some());

    tx.send(UpdateWorkerEvent::CheckCompleted(Ok(Box::new(
        UpdateCheckOutcome {
            release: release.clone(),
            is_newer: true,
            install_check: Some(Ok(loc.clone())),
        },
    ))))
    .expect("send on existing silent-check channel");
    app.poll_update_events();
    assert!(app.update_rx.is_none());
    assert!(matches!(
        app.update_modal.as_ref().map(|m| &m.phase),
        Some(UpdatePhase::Available { .. })
    ));
    assert_eq!(
        app.available_update
            .as_ref()
            .map(|o| o.release.tag_name.as_str()),
        Some("v0.2.0")
    );

    app.update_modal = None;
    assert_eq!(
        app.available_update
            .as_ref()
            .map(|o| o.release.tag_name.as_str()),
        Some("v0.2.0")
    );

    app.open_update_modal(None);
    assert!(
        app.update_rx.is_none(),
        "opening modal with cached available_update must not spawn a second check"
    );
    match app.update_modal.as_ref().map(|m| (&m.phase, m.open)) {
        Some((
            UpdatePhase::Available {
                release: rel,
                install_check: Ok(_),
            },
            true,
        )) => {
            assert_eq!(rel.tag_name, "v0.2.0");
            assert_eq!(rel.body, release.body);
        }
        other => panic!("expected immediate Available modal, got {other:?}"),
    }

    app.apply_update_event(UpdateWorkerEvent::DownloadProgress {
        downloaded: 1024,
        total: Some(2048),
    });
    assert!(app.visible_update_banner_release().is_none());

    app.apply_update_event(UpdateWorkerEvent::InstallCompleted(Ok(InstallOutcome {
        launcher_exe: loc.launcher_exe,
        is_macos_bundle: false,
        updated_files: vec!["mandrake-launcher".to_owned()],
    })));
    assert!(app.available_update.is_none());
    assert!(app.visible_update_banner_release().is_none());

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn dismissing_update_banner_persists_tag_keeps_header_available_and_reappears_for_newer_tag() {
    let dir = std::env::temp_dir().join(format!(
        "mandrake-launcher-dismiss-banner-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("create temp dir");

    let mut app = LauncherApp::new(dir.clone(), None, None);
    let loc = InstallLocation {
        install_root: dir.join("install"),
        launcher_exe: dir.join("install/mandrake-launcher"),
        is_macos_bundle: false,
    };

    app.apply_update_event(UpdateWorkerEvent::CheckCompleted(Ok(Box::new(
        UpdateCheckOutcome {
            release: sample_release_with_tag("v0.2.0"),
            is_newer: true,
            install_check: Some(Ok(loc.clone())),
        },
    ))));
    assert_eq!(
        app.visible_update_banner_release()
            .map(|r| r.tag_name.as_str()),
        Some("v0.2.0")
    );

    app.dismiss_update_banner();
    assert!(app.visible_update_banner_release().is_none());
    assert_eq!(app.state.dismissed_update_tag.as_deref(), Some("v0.2.0"));
    assert_eq!(
        LauncherState::load(&dir).dismissed_update_tag.as_deref(),
        Some("v0.2.0")
    );
    assert_eq!(
        app.available_update
            .as_ref()
            .map(|o| o.release.tag_name.as_str()),
        Some("v0.2.0")
    );

    let mut reloaded_app = LauncherApp::new(dir.clone(), None, None);
    reloaded_app.apply_update_event(UpdateWorkerEvent::CheckCompleted(Ok(Box::new(
        UpdateCheckOutcome {
            release: sample_release_with_tag("v0.2.0"),
            is_newer: true,
            install_check: Some(Ok(loc.clone())),
        },
    ))));
    assert!(reloaded_app.visible_update_banner_release().is_none());
    assert!(reloaded_app.available_update.is_some());

    reloaded_app.apply_update_event(UpdateWorkerEvent::CheckCompleted(Ok(Box::new(
        UpdateCheckOutcome {
            release: sample_release_with_tag("v0.3.0"),
            is_newer: true,
            install_check: Some(Ok(loc)),
        },
    ))));
    assert_eq!(
        reloaded_app
            .visible_update_banner_release()
            .map(|r| r.tag_name.as_str()),
        Some("v0.3.0")
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn update_banner_and_accented_header_button_render_in_dark_and_light_and_min_width() {
    let dir = std::env::temp_dir().join(format!(
        "mandrake-launcher-update-banner-render-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("create temp dir");

    let release = sample_release_with_tag("v0.2.0");
    let loc = InstallLocation {
        install_root: dir.join("install"),
        launcher_exe: dir.join("install/mandrake-launcher"),
        is_macos_bundle: false,
    };

    for theme in [LauncherTheme::Dark, LauncherTheme::Light] {
        let ctx = egui::Context::default();
        LauncherApp::configure_style(&ctx);
        let mut app = LauncherApp::new(dir.clone(), None, Some(theme));
        app.apply_active_theme(&ctx);

        app.available_update = Some(UpdateCheckOutcome {
            release: release.clone(),
            is_newer: true,
            install_check: Some(Ok(loc.clone())),
        });

        for width in [980.0_f32, 780.0_f32] {
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::Vec2::new(width, 560.0),
                )),
                ..Default::default()
            };
            let mut output = ctx.run_ui(input, |ui| {
                egui::Panel::top("test_header")
                    .frame(egui::Frame::new().inner_margin(Margin::symmetric(16, 10)))
                    .show(ui, |ui| {
                        app.render_header(ui);
                    });
                egui::CentralPanel::default().show(ui, |ui| {
                    app.render_banners(ui);
                    app.render_advanced_tab(ui);
                });
            });
            output.textures_delta.clear();
        }

        app.dismiss_update_banner();
        assert!(app.visible_update_banner_release().is_none());
        let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
            app.render_header(ui);
            app.render_banners(ui);
        });
        output.textures_delta.clear();

        app.update_modal = Some(UpdateModalState {
            phase: UpdatePhase::Installed {
                release: release.clone(),
                outcome: InstallOutcome {
                    launcher_exe: loc.launcher_exe.clone(),
                    is_macos_bundle: false,
                    updated_files: vec!["mandrake-launcher".to_owned()],
                },
            },
            target: ReleaseTarget {
                os: "linux",
                arch: "x86_64",
            },
            open: false,
        });
        let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
            app.render_header(ui);
            app.render_banners(ui);
        });
        output.textures_delta.clear();
    }

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn update_check_skips_write_check_when_up_to_date_and_rechecks_err_on_reopen_and_blocks_missing_checksums()
 {
    let dir = std::env::temp_dir().join(format!(
        "mandrake-launcher-update-c1-c11-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("create temp dir");

    let mut checked = false;
    let up_to_date =
        LauncherApp::build_update_check_outcome(sample_release_with_tag("v0.2.0"), "0.2.0", || {
            checked = true;
            Err("should not be called".to_owned())
        });
    assert!(!up_to_date.is_newer);
    assert!(up_to_date.install_check.is_none());
    assert!(
        !checked,
        "install write check must not run when release is not newer"
    );

    let newer =
        LauncherApp::build_update_check_outcome(sample_release_with_tag("v0.3.0"), "0.2.0", || {
            checked = true;
            Err("stale permission error".to_owned())
        });
    assert!(newer.is_newer);
    assert!(checked);
    assert!(matches!(newer.install_check, Some(Err(_))));

    let mut app = LauncherApp::new(dir.clone(), None, None);
    let mut no_sums_release = sample_release_with_tag("v0.3.0");
    no_sums_release.checksums_asset = None;
    let loc = InstallLocation {
        install_root: dir.join("install"),
        launcher_exe: dir.join("install/mandrake-launcher"),
        is_macos_bundle: false,
    };
    app.update_modal = Some(UpdateModalState {
        phase: UpdatePhase::Available {
            release: no_sums_release,
            install_check: Ok(loc),
        },
        target: ReleaseTarget {
            os: "linux",
            arch: "x86_64",
        },
        open: true,
    });
    app.start_update_install(None);
    assert!(
        matches!(
            app.update_modal.as_ref().map(|m| &m.phase),
            Some(UpdatePhase::Available { .. })
        ),
        "start_update_install must refuse release without SHA256SUMS.txt"
    );

    let ctx = egui::Context::default();
    LauncherApp::configure_style(&ctx);
    let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
        app.render_update_modal(ui.ctx());
    });
    output.textures_delta.clear();

    app.update_modal = None;
    app.available_update = Some(UpdateCheckOutcome {
        release: sample_release_with_tag("v0.3.0"),
        is_newer: true,
        install_check: Some(Err("old error".to_owned())),
    });
    app.open_update_modal(None);
    match app.update_modal.as_ref().map(|m| &m.phase) {
        Some(UpdatePhase::Available {
            install_check: Err(msg),
            ..
        }) => {
            assert_ne!(
                msg, "old error",
                "reopening Available modal after Err must re-check install permissions"
            );
        }
        Some(UpdatePhase::Available {
            install_check: Ok(_),
            ..
        }) => {}
        other => panic!("expected Available modal on reopen, got {other:?}"),
    }

    let _ = std::fs::remove_dir_all(&dir);
}
