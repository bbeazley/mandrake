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
