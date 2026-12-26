use super::parsers::{parse_force_end, parse_script_step};
use super::*;
use clap::Parser;
use std::path::PathBuf;

#[cfg(test)]
mod fog_tests {
    use super::*;

    fn mode(extra: &[&str]) -> Fog {
        let mut argv = vec!["mandrake"];
        argv.extend_from_slice(extra);
        let a = Args::try_parse_from(argv).unwrap();
        fog_mode(a.fog, a.sampling)
    }

    #[test]
    fn fog_follows_sampling_and_the_flag_beats_it() {
        assert_eq!(mode(&[]), Fog::On, "software is the default sampling");
        assert_eq!(mode(&["--sampling", "software"]), Fog::On);
        assert_eq!(mode(&["--sampling", "bicubic"]), Fog::On);
        assert_eq!(mode(&["--sampling", "sharp"]), Fog::On);
        assert_eq!(mode(&["--sampling", "linear"]), Fog::Engine);
        assert_eq!(mode(&["--sampling", "linear", "--fog", "on"]), Fog::On);
        assert_eq!(mode(&["--sampling", "linear", "--fog", "off"]), Fog::Off);
        assert_eq!(mode(&["--fog", "engine"]), Fog::Engine);
        assert_eq!(mode(&["--fog", "off"]), Fog::Off);
        assert!(Args::try_parse_from(["mandrake", "--fog", "maybe"]).is_err());
    }

    #[test]
    fn fog_flags_have_no_values_of_their_own() {
        let a = Args::try_parse_from(["mandrake"]).unwrap();
        assert_eq!(a.fog_opacity, None);
        assert_eq!(a.fog_falloff, None);
        assert_eq!(a.fog_base, None);
        assert_eq!(a.fog_color, None);
        assert_eq!(a.fog_patchiness, None);
        assert_eq!(a.fog_patch_size, None);
        assert_eq!(a.fog_speed, None);
        assert_eq!(a.fog_coverage, None);
        assert_eq!(a.fog_softness, None);
    }

    #[test]
    fn cutscene_filter_flag_parses() {
        use crate::interface_config::CutsceneFilter;
        let parse = |extra: &[&str]| {
            Args::try_parse_from(std::iter::once("mandrake").chain(extra.iter().copied()))
                .map(|a| a.cutscene_filter)
        };
        assert_eq!(parse(&[]).unwrap(), None);
        for (value, filter) in [
            ("fsr1", CutsceneFilter::Fsr1),
            ("sharp", CutsceneFilter::Sharp),
            ("lanczos2", CutsceneFilter::Lanczos2),
            ("linear", CutsceneFilter::Linear),
            ("nearest", CutsceneFilter::Nearest),
        ] {
            assert_eq!(parse(&["--cutscene-filter", value]).unwrap(), Some(filter));
        }
        assert!(parse(&["--cutscene-filter", "fsr2"]).is_err());
        let hd = |args: &[&str]| {
            Args::try_parse_from(std::iter::once("mandrake").chain(args.iter().copied()))
                .map(|a| a.cutscene_hd)
        };
        assert_eq!(hd(&[]).unwrap(), None);
        assert_eq!(hd(&["--cutscene-hd", "on"]).unwrap(), Some(CutsceneHd::On));
        assert_eq!(
            hd(&["--cutscene-hd", "off"]).unwrap(),
            Some(CutsceneHd::Off)
        );
        assert!(hd(&["--cutscene-hd", "yes"]).is_err());
        use crate::interface_config::SelectionChoice;
        let selection = |args: &[&str]| {
            Args::try_parse_from(std::iter::once("mandrake").chain(args.iter().copied()))
                .map(|a| a.selection)
        };
        assert_eq!(selection(&[]).unwrap(), None);
        assert_eq!(
            selection(&["--selection", "myth2"]).unwrap(),
            Some(SelectionChoice::Myth2)
        );
        assert_eq!(
            selection(&["--selection", "tfl"]).unwrap(),
            Some(SelectionChoice::Tfl)
        );
        assert!(selection(&["--selection", "tfl15"]).is_err());

        use crate::interface_config::MenuArt;
        let menu_art = |args: &[&str]| {
            Args::try_parse_from(std::iter::once("mandrake").chain(args.iter().copied()))
                .map(|a| a.menu_art)
        };
        assert_eq!(menu_art(&[]).unwrap(), None);
        assert_eq!(
            menu_art(&["--menu-art", "800x600"]).unwrap(),
            Some(MenuArt::Interface800x600)
        );
        assert_eq!(
            menu_art(&["--menu-art", "stock"]).unwrap(),
            Some(MenuArt::Stock)
        );
        assert_eq!(
            menu_art(&["--menu-art", "Expansive Interface 1024x768"]).unwrap(),
            Some(MenuArt::Plugin("Expansive Interface 1024x768".to_owned()))
        );
        assert!(menu_art(&["--menu-art", ""]).is_err());
        assert!(menu_art(&["--menu-art", "   "]).is_err());
        let hdr = |args: &[&str]| {
            Args::try_parse_from(std::iter::once("mandrake").chain(args.iter().copied()))
                .map(|a| a.hdr)
        };
        assert_eq!(hdr(&[]).unwrap(), None);
        assert_eq!(hdr(&["--hdr", "auto"]).unwrap(), Some(HdrMode::Auto));
        assert_eq!(hdr(&["--hdr", "on"]).unwrap(), Some(HdrMode::On));
        assert_eq!(hdr(&["--hdr", "off"]).unwrap(), Some(HdrMode::Off));
        assert!(hdr(&["--hdr", "sdr"]).is_err());
        assert_eq!(hdr_wanted(None, None), (HdrMode::Auto, "the default"));
        assert_eq!(
            hdr_wanted(None, Some(HdrMode::Off)),
            (HdrMode::Off, "the settings file")
        );
        assert_eq!(
            hdr_wanted(Some(HdrMode::On), Some(HdrMode::Off)),
            (HdrMode::On, "--hdr")
        );
    }

    #[test]
    fn a_bare_run_is_the_menu_and_a_named_map_or_tool_is_not() {
        let menu = |extra: &[&str]| {
            let argv = std::iter::once("mandrake").chain(extra.iter().copied());
            wants_menu(&Args::try_parse_from(argv).unwrap())
        };
        assert!(menu(&[]));
        for extra in [
            &["--width", "800", "--height", "600"][..],
            &["--mute"],
            &["--archive", "elsewhere/tags/small install"],
            &["--ui-scale", "768p"],
            &["--ui-filter", "lanczos2"],
            &["--cutscene-filter", "sharp"],
            &["--conf", "a.toml"],
        ] {
            assert!(menu(extra), "{extra:?}");
        }
        for extra in [
            &["--mesh", "00tm"][..],
            &["--play", "le3e"],
            &["--replay", "a.m2rec"],
            &["--headless"],
            &["--screenshot", "a.png"],
            &["--replay", "a.m2rec", "--film-report", "a"],
            &["--film-report", "a"],
            &["--frame-budget", "5"],
        ] {
            assert!(!menu(extra), "{extra:?}");
        }
    }

    #[test]
    fn session_goes_to_the_menus_route_and_the_tools_refuse_the_test_hooks() {
        let parse = |extra: &[&str]| {
            Args::try_parse_from(std::iter::once("mandrake").chain(extra.iter().copied()))
        };
        assert!(wants_menu(
            &parse(&["--session", "--play", "le3e"]).unwrap()
        ));
        assert!(parse(&["--session"]).is_err(), "needs --play or --replay");
        for tool in [
            &["--headless"][..],
            &["--screenshot", "a.png"],
            &["--film-report", "a"],
        ] {
            let with = |flags: &[&str]| parse(&[flags, &["--play", "le3e"], tool].concat());
            let refused = with(&["--session"]).map_or(true, |a| session_error(&a).is_some());
            assert!(refused, "--session {tool:?}");
            assert!(with(&["--force-end", "win@401"]).is_err(), "{tool:?}");
            assert!(with(&["--session-script", "menu"]).is_err(), "{tool:?}");
        }
        let budget = parse(&["--session", "--play", "le3e", "--frame-budget", "5"]).unwrap();
        assert!(wants_menu(&budget) && session_error(&budget).is_none());
        let budget_film =
            parse(&["--session", "--replay", "a.m2rec", "--frame-budget", "5"]).unwrap();
        assert!(wants_menu(&budget_film) && session_error(&budget_film).is_none());
        assert!(
            parse(&[
                "--force-end",
                "win@401",
                "--play",
                "le3e",
                "--frame-budget",
                "5"
            ])
            .is_err()
        );
        assert!(
            parse(&[
                "--session-script",
                "menu",
                "--play",
                "le3e",
                "--frame-budget",
                "5"
            ])
            .is_err()
        );
        let film = parse(&["--session", "--replay", "a.m2rec", "--film-report", "r"]).unwrap();
        assert!(wants_menu(&film) && session_error(&film).is_none());
        assert!(parse(&["--session", "--replay", "a", "--play", "le3e"]).is_err());
        assert!(parse(&["--rebuild-first", "le3e", "--headless"]).is_err());
        assert!(
            parse(&[
                "--rebuild-first",
                "le3e",
                "--replay",
                "a",
                "--film-report",
                "b"
            ])
            .is_ok()
        );
    }

    #[test]
    fn force_end_and_the_script_read_their_words() {
        let end = |text| parse_force_end(text);
        assert_eq!(
            end("win@401"),
            Ok(ForceEnd {
                win: true,
                tick: 401
            })
        );
        assert_eq!(
            end("loss@7"),
            Ok(ForceEnd {
                win: false,
                tick: 7
            })
        );
        assert!(end("win").is_err() && end("draw@1").is_err() && end("win@x").is_err());
        assert_eq!(parse_script_step("intro"), Ok(ScriptStep::Intro));
        assert_eq!(parse_script_step("next"), Ok(ScriptStep::Next));
        assert_eq!(parse_script_step("pause@40"), Ok(ScriptStep::Pause(40)));
        assert_eq!(
            parse_script_step("pause-quit@9"),
            Ok(ScriptStep::PauseQuit(9))
        );
        assert!(parse_script_step("next@9").is_err());
        assert!(parse_script_step("pause-quit").is_err());
    }

    #[test]
    fn conf_takes_a_path() {
        let a = Args::try_parse_from(["mandrake"]).unwrap();
        assert_eq!(a.conf, None);
        let a = Args::try_parse_from(["mandrake", "--conf", "a.toml"]).unwrap();
        assert_eq!(a.conf, Some(PathBuf::from("a.toml")));
    }

    #[test]
    fn plugin_may_be_given_more_than_once() {
        let a = Args::try_parse_from(["mandrake", "--plugin", "A", "--plugin", "B c"]).unwrap();
        assert_eq!(a.plugin, ["A", "B c"]);
        assert!(
            Args::try_parse_from(["mandrake"])
                .unwrap()
                .plugin
                .is_empty()
        );
    }

    #[test]
    fn fog_color_takes_three_numbers_from_0_to_1() {
        let color =
            |text| Args::try_parse_from(["mandrake", "--fog-color", text]).map(|a| a.fog_color);
        assert_eq!(color("0.28,0.38,0.32").unwrap(), Some([0.28, 0.38, 0.32]));
        assert!(color("0.28,0.38").is_err());
        assert!(color("0.28,0.38,1.5").is_err());
        assert!(color("grey").is_err());
    }

    #[test]
    fn reflection_soft_edge_follows_sampling_and_the_flag_beats_it() {
        let enabled = |extra: &[&str]| {
            let mut argv = vec!["mandrake"];
            argv.extend_from_slice(extra);
            let a = Args::try_parse_from(argv).unwrap();
            reflection_soft_edge_enabled(a.reflection_soft_edge, a.sampling)
        };
        assert!(enabled(&[]));
        assert!(enabled(&["--sampling", "software"]));
        assert!(enabled(&["--sampling", "bicubic"]));
        assert!(enabled(&["--sampling", "sharp"]));
        assert!(!enabled(&["--sampling", "linear"]));
        assert!(enabled(&[
            "--sampling",
            "linear",
            "--reflection-soft-edge",
            "on"
        ]));
        assert!(!enabled(&["--reflection-soft-edge", "off"]));
        assert!(Args::try_parse_from(["mandrake", "--reflection-soft-edge", "maybe"]).is_err());
    }

    #[test]
    fn hd_sprites_is_off_by_default_and_flag_overrides_saved() {
        let enabled = |extra: &[&str], saved: Option<bool>| {
            let mut argv = vec!["mandrake"];
            argv.extend_from_slice(extra);
            let a = Args::try_parse_from(argv).unwrap();
            hd_sprites_enabled(a.hd_sprites, saved)
        };
        assert!(!enabled(&[], None));
        assert!(enabled(&[], Some(true)));
        assert!(!enabled(&[], Some(false)));
        assert!(enabled(&["--hd-sprites", "on"], Some(false)));
        assert!(!enabled(&["--hd-sprites", "off"], Some(true)));
        assert!(Args::try_parse_from(["mandrake", "--hd-sprites", "maybe"]).is_err());
    }

    #[test]
    fn detail_textures_is_off_by_default_and_ignores_sampling() {
        let enabled = |extra: &[&str], saved: Option<bool>| {
            let mut argv = vec!["mandrake"];
            argv.extend_from_slice(extra);
            let a = Args::try_parse_from(argv).unwrap();
            detail_textures_enabled(a.detail_textures, saved)
        };
        assert!(!enabled(&[], None));
        for sampling in ["software", "linear", "bicubic", "sharp"] {
            assert!(!enabled(&["--sampling", sampling], None));
            assert!(enabled(
                &["--sampling", sampling, "--detail-textures", "on"],
                None
            ));
            assert!(enabled(&["--sampling", sampling], Some(true)));
        }
        assert!(enabled(&["--detail-textures", "on"], Some(false)));
        assert!(!enabled(&["--detail-textures", "off"], Some(true)));
        assert!(!enabled(&[], Some(false)));
        assert!(Args::try_parse_from(["mandrake", "--detail-textures", "maybe"]).is_err());
    }

    #[test]
    fn vsync_is_off_by_default_and_the_flag_wins() {
        let wanted = |extra: &[&str], saved: Option<bool>| {
            let mut argv = vec!["mandrake"];
            argv.extend_from_slice(extra);
            let a = Args::try_parse_from(argv).unwrap();
            vsync_wanted(a.vsync, saved)
        };
        assert_eq!(wanted(&[], None), (false, "the default"));
        assert_eq!(wanted(&[], Some(true)), (true, "the settings file"));
        assert_eq!(wanted(&[], Some(false)), (false, "the settings file"));
        assert_eq!(wanted(&["--vsync", "on"], None), (true, "--vsync"));
        assert_eq!(wanted(&["--vsync", "on"], Some(false)), (true, "--vsync"));
        assert_eq!(wanted(&["--vsync", "off"], Some(true)), (false, "--vsync"));
        assert!(Args::try_parse_from(["mandrake", "--vsync", "maybe"]).is_err());
        assert!(Args::try_parse_from(["mandrake", "--vsync"]).is_err());
    }

    #[test]
    fn ten_bit_is_on_by_default_and_the_flag_wins() {
        let wanted = |extra: &[&str], saved: Option<bool>| {
            let mut argv = vec!["mandrake"];
            argv.extend_from_slice(extra);
            let a = Args::try_parse_from(argv).unwrap();
            ten_bit_wanted(a.ten_bit, saved)
        };
        assert_eq!(wanted(&[], None), (true, "the default"));
        assert_eq!(wanted(&[], Some(false)), (false, "the settings file"));
        assert_eq!(
            wanted(&["--ten-bit", "off"], Some(true)),
            (false, "--ten-bit")
        );
        assert_eq!(
            wanted(&["--ten-bit", "on"], Some(false)),
            (true, "--ten-bit")
        );
        assert!(Args::try_parse_from(["mandrake", "--ten-bit", "maybe"]).is_err());
    }

    #[test]
    fn fps_cap_parses() {
        use crate::app::fps_cap::FpsCap;
        let cap = |argv: &[&str]| {
            let argv = [&["mandrake"], argv].concat();
            Args::try_parse_from(argv).map(|a| a.fps_cap)
        };
        assert_eq!(cap(&[]).unwrap(), None);
        assert_eq!(cap(&["--fps-cap", "auto"]).unwrap(), Some(FpsCap::Auto));
        assert_eq!(
            cap(&["--fps-cap", "120"]).unwrap(),
            Some(FpsCap::Fixed(120))
        );
        assert_eq!(cap(&["--fps-cap", "off"]).unwrap(), Some(FpsCap::Off));
        assert_eq!(cap(&["--fps-cap", "0"]).unwrap(), Some(FpsCap::Off));
        assert!(cap(&["--fps-cap", "fast"]).is_err());
        assert!(cap(&["--fps-cap"]).is_err());
        let a = Args::try_parse_from(["mandrake", "--fps-report", "10"]).unwrap();
        assert_eq!(a.fps_report, Some(10.0));
    }

    #[test]
    fn lighting_args_default_and_flags() {
        let a = Args::try_parse_from(["mandrake"]).unwrap();
        assert_eq!(a.lighting, None);
        assert_eq!(a.lighting.unwrap_or_default(), Lighting::On);
        assert_eq!(a.lighting_darkness, None);
        assert_eq!(a.lighting_ambient_color, None);
        assert_eq!(a.lighting_light_intensity, None);
        assert_eq!(a.lighting_sun_softness, None);

        let a = Args::try_parse_from([
            "mandrake",
            "--lighting",
            "on",
            "--lighting-darkness",
            "0.2",
            "--lighting-ambient-color",
            "0.25,0.32,0.45",
            "--lighting-light-intensity",
            "0.85",
            "--lighting-sun-softness",
            "1.5",
        ])
        .unwrap();
        assert_eq!(a.lighting, Some(Lighting::On));
        assert_eq!(a.lighting_darkness, Some(0.2));
        assert_eq!(a.lighting_ambient_color, Some([0.25, 0.32, 0.45]));
        assert_eq!(a.lighting_light_intensity, Some(0.85));
        assert_eq!(a.lighting_sun_softness, Some(1.5));
        assert_eq!(a.night_brightness, None);
        assert!(Args::try_parse_from(["mandrake", "--lighting-sun-softness", "0"]).is_ok());
        assert!(Args::try_parse_from(["mandrake", "--lighting-sun-softness", "3.0"]).is_ok());
        assert!(Args::try_parse_from(["mandrake", "--lighting-sun-softness", "3.5"]).is_err());
        assert!(Args::try_parse_from(["mandrake", "--lighting-sun-softness", "-0.1"]).is_err());

        for (raw, expected) in [
            ("-50", -50),
            ("-30", -30),
            ("0", 0),
            ("40", 40),
            ("+50%", 50),
            ("100", 100),
            ("default", 0),
        ] {
            let parsed = Args::try_parse_from(["mandrake", "--night-brightness", raw]).unwrap();
            assert_eq!(parsed.night_brightness, Some(expected), "{raw}");
        }
        for bad in ["-51", "101", "bright"] {
            assert!(
                Args::try_parse_from(["mandrake", "--night-brightness", bad]).is_err(),
                "{bad}"
            );
        }
    }
}

#[cfg(test)]
mod water_maps_tests {
    use super::*;

    fn on(extra: &[&str], mesh: &str) -> bool {
        let mut argv = vec!["mandrake"];
        argv.extend_from_slice(extra);
        water_enhanced_on(&Args::try_parse_from(argv).unwrap(), mesh)
    }

    #[test]
    fn water_maps_narrow_the_enhanced_water() {
        assert!(!on(&[], "85tl"), "off by default");
        assert!(on(&["--water", "enhanced"], "85tl"));
        assert!(
            on(&["--water", "enhanced"], "01bt"),
            "every map without a list"
        );
        let listed = ["--water", "enhanced", "--water-maps", "85tl,85gs"];
        assert!(on(&listed, "85tl") && on(&listed, "85gs"));
        assert!(!on(&listed, "01bt"));
        assert!(
            !on(&["--water-maps", "85tl"], "85tl"),
            "the list alone draws nothing"
        );
        assert!(!on(&["--water", "off", "--water-maps", "85tl"], "85tl"));
        assert!(on(&["--water", "low"], "85tl"));
        assert!(on(&["--water", "low"], "01bt"));
        let low_listed = ["--water", "low", "--water-maps", "85tl,85gs"];
        assert!(on(&low_listed, "85tl") && on(&low_listed, "85gs"));
        assert!(!on(&low_listed, "01bt"));
        assert_eq!(
            Args::try_parse_from(["mandrake", "--water", "low"])
                .unwrap()
                .water,
            Some(Water::Low)
        );
    }

    #[test]
    fn fire_flag_defaults_to_off_and_accepts_enhanced() {
        let def = Args::try_parse_from(["mandrake"]).unwrap();
        assert_eq!(def.fire, None);
        assert_eq!(def.fire.unwrap_or_default(), Fire::Off);

        let enh = Args::try_parse_from(["mandrake", "--fire", "enhanced"]).unwrap();
        assert_eq!(enh.fire, Some(Fire::Enhanced));

        let off = Args::try_parse_from(["mandrake", "--fire", "off"]).unwrap();
        assert_eq!(off.fire, Some(Fire::Off));
    }

    #[test]
    fn water_shore_waves_flag_validates_unit_range() {
        let def = Args::try_parse_from(["mandrake"]).unwrap();
        assert_eq!(def.water_shore_waves, None);

        let zero = Args::try_parse_from(["mandrake", "--water-shore-waves", "0"]).unwrap();
        assert_eq!(zero.water_shore_waves, Some(0.0));

        let mid = Args::try_parse_from(["mandrake", "--water-shore-waves", "0.65"]).unwrap();
        assert_eq!(mid.water_shore_waves, Some(0.65));

        let one = Args::try_parse_from(["mandrake", "--water-shore-waves", "1.0"]).unwrap();
        assert_eq!(one.water_shore_waves, Some(1.0));

        for bad in ["-0.1", "1.2", "NaN", "inf", "abc"] {
            assert!(
                Args::try_parse_from(["mandrake", "--water-shore-waves", bad]).is_err(),
                "{bad}"
            );
        }
    }
}

#[cfg(test)]
mod resolution_scale_tests {
    use super::*;

    fn parse(extra: &[&str]) -> Result<f32, clap::Error> {
        let mut argv = vec!["mandrake"];
        argv.extend_from_slice(extra);
        Args::try_parse_from(argv).map(|a| a.resolution_scale)
    }

    #[test]
    fn resolution_scale_parses_valid_values() {
        assert!((parse(&[]).unwrap() - 1.0).abs() < 1e-6);
        assert!((parse(&["--resolution-scale", "100"]).unwrap() - 1.0).abs() < 1e-6);
        assert!((parse(&["--resolution-scale", "100%"]).unwrap() - 1.0).abs() < 1e-6);
        assert!((parse(&["--resolution-scale", "native"]).unwrap() - 1.0).abs() < 1e-6);
        assert!((parse(&["--resolution-scale", "NATIVE"]).unwrap() - 1.0).abs() < 1e-6);
        assert!((parse(&["--resolution-scale", "75"]).unwrap() - 0.75).abs() < 1e-6);
        assert!((parse(&["--resolution-scale", "50%"]).unwrap() - 0.5).abs() < 1e-6);
        assert!((parse(&["--resolution-scale", "0.5"]).unwrap() - 0.5).abs() < 1e-6);
        assert!((parse(&["--resolution-scale", "0.25"]).unwrap() - 0.25).abs() < 1e-6);
        assert!((parse(&["--resolution-scale", "25"]).unwrap() - 0.25).abs() < 1e-6);
        assert!((parse(&["--resolution-scale", "25%"]).unwrap() - 0.25).abs() < 1e-6);
        assert!((parse(&["--resolution-scale", "1.0"]).unwrap() - 1.0).abs() < 1e-6);
        assert!((parse(&["--resolution-scale", "1.5"]).unwrap() - 1.5).abs() < 1e-6);
        assert!((parse(&["--resolution-scale", "150%"]).unwrap() - 1.5).abs() < 1e-6);
        assert!((parse(&["--resolution-scale", "200"]).unwrap() - 2.0).abs() < 1e-6);
        assert!((parse(&["--resolution-scale", "200%"]).unwrap() - 2.0).abs() < 1e-6);
        assert!((parse(&["--resolution-scale", "2.0"]).unwrap() - 2.0).abs() < 1e-6);
    }

    #[test]
    fn resolution_scale_rejects_out_of_range_and_invalid() {
        for bad in [
            "0", "0.1", "0.24", "2.01", "3", "24", "24%", "201", "201%", "0.5%", "2%", "-50",
            "NaN", "inf", "half", "",
        ] {
            assert!(
                parse(&["--resolution-scale", bad]).is_err(),
                "expected '{bad}' to be rejected"
            );
        }
    }
}

#[cfg(test)]
mod sound_flag_tests {
    use super::*;

    fn parse(extra: &[&str]) -> Result<Args, clap::Error> {
        let mut argv = vec!["mandrake"];
        argv.extend_from_slice(extra);
        Args::try_parse_from(argv)
    }

    #[test]
    fn sound_3d_and_reverb_defaults_and_cli_parsing() {
        let def = parse(&[]).unwrap();
        assert_eq!(def.sound_3d, None);
        assert_eq!(def.reverb, None);
        assert!(def.sound_3d_enabled());
        assert_eq!(def.reverb_mode(), ReverbMode::Auto);

        for (raw, expected) in [
            ("on", Sound3d::On),
            ("true", Sound3d::On),
            ("off", Sound3d::Off),
            ("false", Sound3d::Off),
            ("hrtf", Sound3d::Hrtf),
        ] {
            let a = parse(&["--3d-sound", raw]).unwrap();
            assert_eq!(a.sound_3d, Some(expected), "{raw}");
            assert_eq!(a.sound_3d_enabled(), expected != Sound3d::Off, "{raw}");
            assert_eq!(a.hrtf_enabled(), expected == Sound3d::Hrtf, "{raw}");
        }
        assert!(parse(&["--3d-sound", "maybe"]).is_err());

        assert!(!def.hrtf_enabled());
        let bare_hrtf = parse(&["--hrtf"]).unwrap();
        assert_eq!(bare_hrtf.hrtf, Some(HrtfMode::On));
        assert!(bare_hrtf.hrtf_enabled());
        for (raw, expected) in [
            ("on", HrtfMode::On),
            ("true", HrtfMode::On),
            ("off", HrtfMode::Off),
            ("false", HrtfMode::Off),
        ] {
            let a = parse(&["--hrtf", raw]).unwrap();
            assert_eq!(a.hrtf, Some(expected), "{raw}");
            assert_eq!(a.hrtf_enabled(), expected == HrtfMode::On, "{raw}");
        }
        let hrtf_override_off = parse(&["--3d-sound", "hrtf", "--hrtf", "off"]).unwrap();
        assert!(hrtf_override_off.sound_3d_enabled());
        assert!(!hrtf_override_off.hrtf_enabled());
        assert!(parse(&["--hrtf", "stereo"]).is_err());

        for (raw, expected) in [
            ("auto", ReverbMode::Auto),
            ("on", ReverbMode::On),
            ("off", ReverbMode::Off),
        ] {
            let a = parse(&["--reverb", raw]).unwrap();
            assert_eq!(a.reverb, Some(expected), "{raw}");
            assert_eq!(a.reverb_mode(), expected, "{raw}");
        }
        assert!(parse(&["--reverb", "cave"]).is_err());
    }

    #[test]
    fn m3_ragdolls_defaults_and_cli_parsing() {
        let def = parse(&[]).unwrap();
        assert_eq!(def.m3_ragdolls, None);
        assert!(!def.m3_ragdolls_enabled());

        let bare = parse(&["--m3-ragdolls"]).unwrap();
        assert_eq!(bare.m3_ragdolls, Some(M3Ragdolls::On));
        assert!(bare.m3_ragdolls_enabled());

        let bare_before_flag = parse(&["--m3-ragdolls", "--headless"]).unwrap();
        assert_eq!(bare_before_flag.m3_ragdolls, Some(M3Ragdolls::On));
        assert!(bare_before_flag.m3_ragdolls_enabled());
        assert!(bare_before_flag.headless);

        for (raw, expected) in [
            ("on", M3Ragdolls::On),
            ("true", M3Ragdolls::On),
            ("off", M3Ragdolls::Off),
            ("false", M3Ragdolls::Off),
        ] {
            let a = parse(&["--m3-ragdolls", raw]).unwrap();
            assert_eq!(a.m3_ragdolls, Some(expected), "{raw}");
            assert_eq!(a.m3_ragdolls_enabled(), expected == M3Ragdolls::On, "{raw}");
        }
        let eq_off = parse(&["--m3-ragdolls=off"]).unwrap();
        assert_eq!(eq_off.m3_ragdolls, Some(M3Ragdolls::Off));
        assert!(!eq_off.m3_ragdolls_enabled());

        assert!(parse(&["--m3-ragdolls", "maybe"]).is_err());
    }

    #[test]
    fn fire_mode_defaults_off_and_parses_enhanced() {
        let def = parse(&[]).unwrap();
        assert_eq!(def.fire, None);
        assert!(!def.fire_enhanced_enabled());

        let off = parse(&["--fire", "off"]).unwrap();
        assert_eq!(off.fire, Some(Fire::Off));
        assert!(!off.fire_enhanced_enabled());

        let enh = parse(&["--fire", "enhanced"]).unwrap();
        assert_eq!(enh.fire, Some(Fire::Enhanced));
        assert!(enh.fire_enhanced_enabled());

        assert!(parse(&["--fire", "wild"]).is_err());
    }

    #[test]
    fn ao_mode_defaults_off_and_parses_values() {
        use mandrake_render::AoQuality;
        let def = parse(&[]).unwrap();
        assert_eq!(def.ao, None);
        assert_eq!(def.ao_quality(), AoQuality::Off);

        let lin = parse(&["--sampling", "linear"]).unwrap();
        assert_eq!(lin.ao, None);
        assert_eq!(lin.ao_quality(), AoQuality::Off);

        let low = parse(&["--ao", "low"]).unwrap();
        assert_eq!(low.ao, Some(Ao::Low));
        assert_eq!(low.ao_quality(), AoQuality::Low);

        let lin_high = parse(&["--sampling", "linear", "--ao", "high"]).unwrap();
        assert_eq!(lin_high.ao, Some(Ao::High));
        assert_eq!(lin_high.ao_quality(), AoQuality::High);

        let off = parse(&["--ao", "off"]).unwrap();
        assert_eq!(off.ao, Some(Ao::Off));
        assert_eq!(off.ao_quality(), AoQuality::Off);

        let high = parse(&["--ao", "high"]).unwrap();
        assert_eq!(high.ao, Some(Ao::High));
        assert_eq!(high.ao_quality(), AoQuality::High);

        assert!(parse(&["--ao", "ultra"]).is_err());
    }

    #[test]
    fn no_local_and_legacy_m3_local_flags_parse() {
        let def = parse(&["--game", "myth3"]).unwrap();
        assert!(!def.no_local);
        assert!(def.include_local());
        assert!(!def.m3_local);
        assert!(def.plugin.is_empty());

        let disabled = parse(&["--game", "myth3", "--no-local"]).unwrap();
        assert!(disabled.no_local);
        assert!(!disabled.include_local());

        let with = parse(&[
            "--game",
            "myth3",
            "--plugin",
            "my_mod",
            "--plugin",
            "extra.tag",
            "--m3-local",
            "--mesh",
            "cstm",
        ])
        .unwrap();
        assert!(with.m3_local);
        assert!(with.include_local());
        assert_eq!(with.plugin, ["my_mod", "extra.tag"]);
        assert_eq!(with.mesh.as_deref(), Some("cstm"));

        let both = parse(&["--game", "myth3", "--m3-local", "--no-local"]).unwrap();
        assert!(!both.include_local());
    }

    #[test]
    fn plugin_profile_flags_parse_and_match_mandrake_conf_output() {
        use mandrake_conf::{AddonChoice, EnhancementMode, Myth2PluginProfile, TflPluginProfile};

        let def = parse(&[]).unwrap();
        assert_eq!(
            def.enhancement_pack_selection(),
            EnhancementPackSelection::Auto
        );
        assert_eq!(def.formation_addon, AddonChoice::Auto);
        assert_eq!(def.camera_addon, AddonChoice::Auto);
        assert_eq!(def.metaserver_plugin, None);
        assert!(def.disabled_plugins.is_empty());

        let with_commas = parse(&[
            "--enhancement-pack",
            "Pack One, HD Edition",
            "--enhancement-pack",
            "Pack Two",
        ])
        .unwrap();
        assert_eq!(
            with_commas.enhancement_pack_selection(),
            EnhancementPackSelection::Explicit(vec![
                "Pack One, HD Edition".to_owned(),
                "Pack Two".to_owned(),
            ])
        );

        let merged = parse(&[
            "--enhancement-packs",
            "Pack A,Pack B",
            "--enhancement-pack",
            "Pack C, v2",
        ])
        .unwrap();
        assert_eq!(
            merged.enhancement_pack_selection(),
            EnhancementPackSelection::Explicit(vec![
                "Pack A".to_owned(),
                "Pack B".to_owned(),
                "Pack C, v2".to_owned(),
            ])
        );

        let none = parse(&["--enhancement-pack", "none"]).unwrap();
        assert_eq!(
            none.enhancement_pack_selection(),
            EnhancementPackSelection::None
        );
        assert!(none.explicit_enhancement_pack_names().is_empty());

        let override_none = parse(&[
            "--enhancement-packs",
            "Pack A",
            "--enhancement-pack",
            "NONE",
        ])
        .unwrap();
        assert_eq!(
            override_none.enhancement_pack_selection(),
            EnhancementPackSelection::None
        );

        let profile = Myth2PluginProfile {
            interface: Some("Expansive Interface 1024x768".to_owned()),
            enhancement_mode: EnhancementMode::Custom,
            enhancement_packs: vec!["Pack, Alpha".to_owned(), "Pack Beta".to_owned()],
            formation_addon: AddonChoice::Named("Asmo's Competitive Formations".to_owned()),
            camera_addon: AddonChoice::Stock,
            metaserver: Some("GateofStormsNet".to_owned()),
            disabled_plugins: vec!["Plugin One, v1".to_owned(), "Plugin Two".to_owned()],
            local_overrides: false,
        };
        let profile_args = profile.cli_args();
        let argv: Vec<&str> = std::iter::once("mandrake")
            .chain(profile_args.iter().map(String::as_str))
            .collect();
        let parsed = Args::try_parse_from(argv).unwrap();
        assert_eq!(
            parsed.menu_art,
            Some(crate::interface_config::MenuArt::Plugin(
                "Expansive Interface 1024x768".to_owned()
            ))
        );
        assert_eq!(
            parsed.enhancement_pack_selection(),
            EnhancementPackSelection::Explicit(vec![
                "Pack, Alpha".to_owned(),
                "Pack Beta".to_owned(),
            ])
        );
        assert_eq!(
            parsed.formation_addon,
            AddonChoice::Named("Asmo's Competitive Formations".to_owned())
        );
        assert_eq!(parsed.camera_addon, AddonChoice::Stock);
        assert_eq!(parsed.metaserver_plugin.as_deref(), Some("GateofStormsNet"));
        assert_eq!(parsed.disabled_plugins, ["Plugin One, v1", "Plugin Two"]);
        assert!(parsed.no_local);
        assert!(!parsed.include_local());

        let tfl_none = TflPluginProfile {
            external_plugin: None,
            enhancement_mode: EnhancementMode::None,
            enhancement_packs: vec!["Ignored".to_owned()],
        };
        let tfl_args = tfl_none.cli_args();
        let tfl_argv: Vec<&str> = std::iter::once("mandrake")
            .chain(tfl_args.iter().map(String::as_str))
            .collect();
        let parsed_tfl = Args::try_parse_from(tfl_argv).unwrap();
        assert_eq!(parsed_tfl.tfl_plugin, None);
        assert_eq!(
            parsed_tfl.enhancement_pack_selection(),
            EnhancementPackSelection::None
        );

        let tfl_with_plugin = TflPluginProfile {
            external_plugin: Some("Fallen Campaign.gor".to_owned()),
            enhancement_mode: EnhancementMode::Custom,
            enhancement_packs: vec!["TFL Detail".to_owned()],
        };
        let tfl_plugin_args = tfl_with_plugin.cli_args();
        let tfl_plugin_argv: Vec<&str> = std::iter::once("mandrake")
            .chain(tfl_plugin_args.iter().map(String::as_str))
            .collect();
        let parsed_tfl_plugin = Args::try_parse_from(tfl_plugin_argv).unwrap();
        assert_eq!(
            parsed_tfl_plugin.tfl_plugin.as_deref(),
            Some("Fallen Campaign.gor")
        );
        assert_eq!(
            parsed_tfl_plugin.enhancement_pack_selection(),
            EnhancementPackSelection::Explicit(vec!["TFL Detail".to_owned()])
        );

        assert!(parse(&["--formation-addon", ""]).is_err());
        assert!(parse(&["--camera-addon", "   "]).is_err());
        assert!(parse(&["--metaserver-plugin", ""]).is_err());
        assert!(parse(&["--tfl-plugin", ""]).is_err());
        assert!(parse(&["--tfl-plugin", "   "]).is_err());
    }

    #[test]
    fn tfl_sprite_cache_cli_flags_parse_and_mark_headless() {
        let def = parse(&[]).unwrap();
        assert!(!def.tfl_sprite_cache_status);
        assert!(!def.build_tfl_sprite_cache);
        assert!(!def.rebuild_tfl_sprite_cache);
        assert!(!def.clear_tfl_sprite_cache);
        assert!(!def.tfl_sprite_cache_cli_requested());
        assert!(!def.is_headless());

        let status = parse(&["--tfl-data", "/tmp/tfl", "--tfl-sprite-cache-status"]).unwrap();
        assert!(status.tfl_sprite_cache_status);
        assert!(status.tfl_sprite_cache_cli_requested());
        assert!(status.is_headless());
        assert!(!wants_menu(&status));
        assert_eq!(status.tfl_data, Some(PathBuf::from("/tmp/tfl")));

        let build = parse(&["--build-tfl-sprite-cache"]).unwrap();
        assert!(build.build_tfl_sprite_cache);
        assert!(build.tfl_sprite_cache_cli_requested());
        assert!(build.is_headless());
        assert!(!wants_menu(&build));

        let rebuild = parse(&["--rebuild-tfl-sprite-cache"]).unwrap();
        assert!(rebuild.rebuild_tfl_sprite_cache);
        assert!(rebuild.tfl_sprite_cache_cli_requested());
        assert!(rebuild.is_headless());
        assert!(!wants_menu(&rebuild));

        let clear = parse(&["--clear-tfl-sprite-cache"]).unwrap();
        assert!(clear.clear_tfl_sprite_cache);
        assert!(clear.tfl_sprite_cache_cli_requested());
        assert!(clear.is_headless());
        assert!(!wants_menu(&clear));

        assert!(parse(&["--tfl-sprite-cache-status", "--build-tfl-sprite-cache"]).is_err());
        assert!(parse(&["--clear-tfl-sprite-cache", "--rebuild-tfl-sprite-cache"]).is_err());
    }

    #[test]
    fn check_preset_cli_flags_parse_all_forms_and_reject_invalid_uses() {
        let parse_cli = |extra: &[&str]| {
            let mut words: Vec<std::ffi::OsString> = vec!["mandrake".into()];
            words.extend(extra.iter().map(std::ffi::OsString::from));
            crate::parse_command_line(words)
        };

        let single = parse_cli(&["--check-preset", "a.toml"]).unwrap();
        assert!(single.check_preset_requested());
        assert!(!single.strict);
        assert!(single.is_headless());
        assert!(!wants_menu(&single));
        assert_eq!(single.check_preset_paths(), vec![PathBuf::from("a.toml")]);

        let multi_then_strict =
            parse_cli(&["--check-preset", "a.toml", "b.toml", "--strict"]).unwrap();
        assert!(multi_then_strict.strict);
        assert_eq!(
            multi_then_strict.check_preset_paths(),
            vec![PathBuf::from("a.toml"), PathBuf::from("b.toml")]
        );

        let strict_between =
            parse_cli(&["--check-preset", "--strict", "a.toml", "b.toml"]).unwrap();
        assert!(strict_between.strict);
        assert_eq!(
            strict_between.check_preset_paths(),
            vec![PathBuf::from("a.toml"), PathBuf::from("b.toml")]
        );

        let strict_before = parse_cli(&["--strict", "--check-preset", "a.toml", "b.toml"]).unwrap();
        assert!(strict_before.strict);
        assert_eq!(
            strict_before.check_preset_paths(),
            vec![PathBuf::from("a.toml"), PathBuf::from("b.toml")]
        );

        let repeated = parse_cli(&[
            "--check-preset",
            "a.toml",
            "--check-preset",
            "b.toml",
            "--strict",
        ])
        .unwrap();
        assert!(repeated.strict);
        assert_eq!(
            repeated.check_preset_paths(),
            vec![PathBuf::from("a.toml"), PathBuf::from("b.toml")]
        );

        assert!(parse_cli(&["--strict"]).is_err());
        assert!(parse_cli(&["--check-preset"]).is_err());
        assert!(parse_cli(&["--check-preset", "--strict"]).is_err());
        assert!(parse_cli(&["stray.toml"]).is_err());
    }

    #[test]
    fn async_streaming_and_stream_budget_mb_parse_and_validate() {
        let bare = Args::try_parse_from(["mandrake"]).unwrap();
        assert_eq!(bare.async_streaming, None);
        assert!(bare.async_streaming_enabled());
        assert_eq!(bare.stream_budget_mb, None);
        assert!((bare.stream_budget_mb_value() - DEFAULT_STREAM_BUDGET_MB).abs() < 1e-6);

        let off = Args::try_parse_from(["mandrake", "--async-streaming", "off"]).unwrap();
        assert_eq!(off.async_streaming, Some(AsyncStreaming::Off));
        assert!(!off.async_streaming_enabled());

        let false_alias = Args::try_parse_from(["mandrake", "--async-streaming", "false"]).unwrap();
        assert_eq!(false_alias.async_streaming, Some(AsyncStreaming::Off));

        let custom = Args::try_parse_from(["mandrake", "--stream-budget-mb", "12.5"]).unwrap();
        assert_eq!(custom.stream_budget_mb, Some(12.5));
        assert!((custom.stream_budget_mb_value() - 12.5).abs() < 1e-6);

        assert!(Args::try_parse_from(["mandrake", "--stream-budget-mb", "0.1"]).is_err());
        assert!(Args::try_parse_from(["mandrake", "--stream-budget-mb", "65"]).is_err());
        assert!(Args::try_parse_from(["mandrake", "--stream-budget-mb", "nan"]).is_err());
    }

    #[test]
    fn room_and_open_url_validate_and_reject_invalid_inputs() {
        let room = Args::try_parse_from(["mandrake", "--room", "Dwarves_42"]).unwrap();
        assert_eq!(room.room.as_deref(), Some("dwarves_42"));
        assert!(wants_menu(&room));
        assert!(Args::try_parse_from(["mandrake", "--room", "ab"]).is_err());
        assert!(Args::try_parse_from(["mandrake", "--room", "../evil"]).is_err());

        let open = Args::try_parse_from([
            "mandrake",
            "--open-url",
            "mandrake://join/play.example.com/dwarves42",
        ])
        .unwrap();
        assert_eq!(
            open.open_url.as_deref(),
            Some("mandrake://join/play.example.com/dwarves42")
        );
        assert!(wants_menu(&open));
        assert!(
            Args::try_parse_from(["mandrake", "--open-url", "https://example.com/join/abc"])
                .is_err()
        );
        let bad_userinfo = format!("mandrake://join/user{}example.com/abc", '@');
        assert!(Args::try_parse_from(["mandrake", "--open-url", &bad_userinfo]).is_err());
        assert!(
            Args::try_parse_from([
                "mandrake",
                "--open-url",
                "mandrake://join/example.com/abc",
                "--net-join",
                "127.0.0.1:3453"
            ])
            .is_err()
        );
    }

    #[test]
    fn metaserver_startup_cli_flags_parse_validate_and_enforce_conflicts() {
        let def = parse(&[]).unwrap();
        assert!(!def.metaserver_startup_requested());
        assert_eq!(def.metaserver_room(), None);
        assert_eq!(def.metaserver_join_host(), None);
        assert_eq!(def.metaserver_join_game(), None);
        assert!(!def.metaserver_host_game());
        assert!(!def.metaserver_guest());

        let room0 = parse(&["--metaserver-room", "0"]).unwrap();
        assert!(room0.metaserver_startup_requested());
        assert_eq!(room0.metaserver_room(), Some(0));
        assert!(wants_menu(&room0));

        let combined_join = parse(&[
            "--metaserver-room",
            "12",
            "--metaserver-join-host",
            "4242",
            "--metaserver-join-game",
            "  Bagrada FFA  ",
            "--metaserver-guest",
        ])
        .unwrap();
        assert!(combined_join.metaserver_startup_requested());
        assert_eq!(combined_join.metaserver_room(), Some(12));
        assert_eq!(combined_join.metaserver_join_host(), Some(4242));
        assert_eq!(combined_join.metaserver_join_game(), Some("Bagrada FFA"));
        assert!(combined_join.metaserver_guest());
        assert!(!combined_join.metaserver_host_game());
        assert!(wants_menu(&combined_join));

        let host_in_room = parse(&["--metaserver-room", "3", "--metaserver-host-game"]).unwrap();
        assert!(host_in_room.metaserver_startup_requested());
        assert_eq!(host_in_room.metaserver_room(), Some(3));
        assert!(host_in_room.metaserver_host_game());
        assert!(wants_menu(&host_in_room));

        for bad in [
            &["--metaserver-room", "-1"][..],
            &["--metaserver-room=-1"],
            &["--metaserver-room", "40000"],
            &["--metaserver-room", "abc"],
            &["--metaserver-join-host", "0"],
            &["--metaserver-join-host", "-5"],
            &["--metaserver-join-host", "abc"],
            &["--metaserver-join-game", ""],
            &["--metaserver-join-game", "   "],
            &["--metaserver-host-game", "--metaserver-join-host", "42"],
            &["--metaserver-host-game", "--metaserver-join-game", "FFA"],
        ] {
            assert!(parse(bad).is_err(), "expected error for {bad:?}");
        }

        for startup_flag in [
            &["--metaserver-room", "1"][..],
            &["--metaserver-join-host", "7"],
            &["--metaserver-join-game", "Match"],
            &["--metaserver-host-game"],
            &["--metaserver-guest"],
        ] {
            for conflicting in [
                &["--replay", "a.m2rec"][..],
                &["--play", "cr01"],
                &["--mesh", "00tm"],
                &["--m3-map", "dorf"],
                &["--net-host", "3453"],
                &["--net-join", "127.0.0.1:3453"],
                &["--room", "Dwarves42"],
                &["--open-url", "mandrake://join/play.example.com/abc"],
                &["--headless"],
                &["--write-default-conf", "out.toml"],
                &["--check-preset", "a.toml"],
                &["--import-m3-mp-assets", "/tmp/src"],
                &["--export-menu-music", "out.wav"],
                &["--screenshot", "out.png"],
                &["--film-report", "out.draws"],
                &["--unit-draw-log", "out.log"],
                &["--tfl-sprite-cache-status"],
            ] {
                let argv = [startup_flag, conflicting].concat();
                assert!(parse(&argv).is_err(), "expected conflict for {argv:?}");
            }
        }
    }

    #[test]
    fn join_lobby_parses_wants_menu_and_enforces_conflicts() {
        let join = parse(&["--join-lobby", " 127.0.0.1:3453 "]).unwrap();
        assert_eq!(join.join_lobby.as_deref(), Some("127.0.0.1:3453"));
        assert_eq!(join.interactive_join_address(), Some("127.0.0.1:3453"));
        assert!(wants_menu(&join));

        let with_pw = parse(&[
            "--join-lobby",
            "127.0.0.1:3453",
            "--net-password",
            "secret pw",
        ])
        .unwrap();
        assert_eq!(with_pw.interactive_join_address(), Some("127.0.0.1:3453"));
        assert_eq!(with_pw.net_password.as_deref(), Some("secret pw"));
        assert!(wants_menu(&with_pw));

        assert!(parse(&["--join-lobby", ""]).is_err());
        assert!(parse(&["--join-lobby", "   "]).is_err());

        for conflicting in [
            &["--replay", "a.m2rec"][..],
            &["--play", "cr01"],
            &["--mesh", "00tm"],
            &["--m3-map", "dorf"],
            &["--net-host", "3453"],
            &["--net-join", "127.0.0.1:3453"],
            &["--room", "Dwarves42"],
            &["--open-url", "mandrake://join/play.example.com/abc"],
            &["--metaserver-room", "0"],
            &["--metaserver-join-host", "7"],
            &["--metaserver-join-game", "Match"],
            &["--metaserver-host-game"],
            &["--metaserver-guest"],
        ] {
            let argv = [&["--join-lobby", "127.0.0.1:3453"][..], conflicting].concat();
            assert!(parse(&argv).is_err(), "expected conflict for {argv:?}");
        }
    }

    #[test]
    fn hyphen_prefixed_game_names_and_passwords_and_frame_budget_validation() {
        let hyphen_game = parse(&["--metaserver-join-game", "- FFA -"]).unwrap();
        assert_eq!(hyphen_game.metaserver_join_game(), Some("- FFA -"));
        let double_hyphen_game = parse(&["--metaserver-join-game", "--test"]).unwrap();
        assert_eq!(double_hyphen_game.metaserver_join_game(), Some("--test"));
        let hyphen_pw = parse(&["--net-password", "-secret-123"]).unwrap();
        assert_eq!(hyphen_pw.net_password.as_deref(), Some("-secret-123"));

        let write_conf = parse(&["--write-default-conf", "out.toml"]).unwrap();
        assert!(write_conf.is_headless());

        for bad_budget in ["0", "-1", "NaN", "inf", "-inf"] {
            assert!(
                parse(&["--frame-budget", bad_budget]).is_err(),
                "expected rejection for --frame-budget {bad_budget}"
            );
        }
        assert!(parse(&["--frame-budget", "5", "--headless"]).is_err());
        assert!(
            parse(&[
                "--frame-budget",
                "5",
                "--frame-budget-scan",
                "30",
                "--frame-budget-csv",
                "out.csv",
            ])
            .is_err()
        );
        for conflicting in [
            &["--mesh", "00tm"][..],
            &["--m3-map", "dorf"],
            &["--join-lobby", "127.0.0.1:3453"],
            &["--screenshot", "out.png"],
            &["--write-default-conf", "out.toml"],
        ] {
            let argv = [&["--room", "Dwarves42"][..], conflicting].concat();
            assert!(
                parse(&argv).is_err(),
                "expected --room conflict for {argv:?}"
            );
        }
    }
}
