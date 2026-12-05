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
