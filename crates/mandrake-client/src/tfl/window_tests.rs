#[cfg(feature = "slow-tests")]
use crate::{tfl_input, tfl_live, tfl_menu, tfl_sound};

#[cfg(feature = "slow-tests")]
use crate::app::game_scene::{FrameScene, SceneSetup};
#[cfg(feature = "slow-tests")]
use crate::app::shell_game::LoadFlow;
#[cfg(feature = "slow-tests")]
use crate::app::view_settings::ViewSettings;
#[cfg(feature = "slow-tests")]
use crate::args::Args;
#[cfg(feature = "slow-tests")]
use crate::camera_control::MotionClock;
#[cfg(feature = "slow-tests")]
use crate::carnage_report::EndStage;
#[cfg(feature = "slow-tests")]
use crate::controls::Controls;
use crate::controls::{ControlAction, HeldKeys};
#[cfg(feature = "slow-tests")]
use crate::move_marker::{LocalSprites, TFL_MAX_LOCAL_SPRITES};
#[cfg(feature = "slow-tests")]
use crate::object_history::{self, FRACTION_ONE};
#[cfg(feature = "slow-tests")]
use crate::tfl::scene::{TflMarkers, TflScene, start_camera};
#[cfg(feature = "slow-tests")]
use crate::tfl_game::TflReplay;
#[cfg(feature = "slow-tests")]
use crate::tfl_hud::{TflHud, TflHudSetup, TflHudView};
#[cfg(feature = "slow-tests")]
use crate::tfl_map::{TflMap, load_tfl_map};
#[cfg(feature = "slow-tests")]
use crate::tfl_objects::TFL_CELL_SIZE;
#[cfg(feature = "slow-tests")]
use crate::ui_scale::UiScale;
#[cfg(feature = "slow-tests")]
use mandrake_common::FourCC;
#[cfg(feature = "slow-tests")]
use mandrake_render::RenderPipelineConfig;
#[cfg(feature = "slow-tests")]
use mandrake_session::UiEvent;
use mandrake_sim::game_speed::GameMode;
#[cfg(feature = "slow-tests")]
use mandrake_view::camera::{Camera, ObserverController};
#[cfg(feature = "slow-tests")]
use mandrake_view::interface_picture::InterfaceFilter;
use std::time::Duration;

#[cfg(feature = "slow-tests")]
use winit::event::{ElementState, MouseButton, WindowEvent};
#[cfg(feature = "slow-tests")]
use winit::keyboard::{KeyCode, ModifiersState};

use super::game_scene::*;
use super::input::*;
use super::shell::*;

#[cfg(test)]
#[cfg(feature = "slow-tests")]
#[path = "../tfl_net_escape_tests.rs"]
mod net_escape_tests;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_sketch_payload_is_flags_count_and_points() {
        assert_eq!(
            sketch_payload(0, &[0x1405, 0]),
            [0, 0, 0, 2, 0x14, 0x05, 0, 0]
        );
        assert_eq!(sketch_payload(2, &[]), [0, 2, 0, 0]);
    }

    #[test]
    fn f5_is_quicksave_in_tfl() {
        let c = crate::controls::tfl::tfl_defaults();
        let f5 = crate::controls::MythKey::from_name("F5").unwrap();
        let mut held = HeldKeys::default();
        held.press(f5);
        assert!(
            c.actions_for_press(f5, &held)
                .contains(&ControlAction::Quicksave)
        );
    }

    #[test]
    fn the_camera_factor_is_the_share_of_the_tick_elapsed() {
        assert_eq!(camera_alpha(Duration::ZERO), 0.0);
        for (us, alpha) in [(8_333, 0.25), (16_666, 0.5), (25_000, 0.75), (30_000, 0.9)] {
            let a = camera_alpha(Duration::from_micros(us));
            assert!((a - alpha).abs() < 1e-4, "{us} us: {a}");
        }
        assert_eq!(camera_alpha(TICK), 1.0);
        assert_eq!(camera_alpha(Duration::from_millis(500)), 1.0);
    }

    #[test]
    fn obmos_subject_target_is_tfls() {
        use crate::camera_control::{ObserverLocation, subject_target, subject_target_as};
        let obs = |x, y| ObserverLocation {
            point: (x, y),
            facing: 0,
        };
        let cells = (64, 64);
        assert_eq!(
            subject_target_as(obs(10000, 4000), (30000, 4000), cells, &TFL_MOVE),
            ((30000 - 0x1400, 4000), 0)
        );
        let near_edge = subject_target_as(obs(66000, 4000), (60000, 4000), cells, &TFL_MOVE);
        assert_eq!(near_edge, ((60000 + 0x1400, 4000), 0x8000));
        let myth2 = subject_target(obs(66000, 4000), (60000, 4000), cells);
        assert_eq!(myth2.0, ((64 << 9) - 1, 4000));
        let past = subject_target_as(obs(70000, 4000), (64000, 4000), cells, &TFL_MOVE);
        assert_eq!(past.0, ((64 << 10) - 1, 4000));
        let (_, f) = subject_target_as(obs(1000, 1000), (9000, 5000), cells, &TFL_MOVE);
        assert_eq!(f, mandrake_tfl_sim::trig::arctangent(8000, 4000));
    }

    #[test]
    fn one_cursor_shows() {
        assert!(!shows_system_cursor(true));
        assert!(shows_system_cursor(false));
    }

    #[test]
    fn the_sims_mode_picks_the_speed_mode() {
        assert_eq!(speed_mode(0), GameMode::Film);
        assert_eq!(speed_mode(NETWORK_GAME_MODE), GameMode::Network);
        assert_eq!(speed_mode(2), GameMode::Solo);
    }
}
