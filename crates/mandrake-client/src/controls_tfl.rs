use super::{ControlAction, ControlOptions, Controls};
use mandrake_view::camera::myth_observer::ObserverAxes;
use std::path::{Path, PathBuf};

#[allow(unused_imports)]
pub(crate) use mandrake_conf::controls_tfl::{
    PRESET_OPTIONS, RIGHT_HANDED, SHOWN, TflKey, WITH_VALUE, action, bindings_toml, left_handed,
    shown_actions,
};

pub(crate) fn edge_scroll(
    cursor: Option<(f32, f32)>,
    size: (u32, u32),
    options: &ControlOptions,
    left_down: bool,
) -> ObserverAxes {
    match cursor {
        Some((x, y)) if !left_down => {
            super::edge_scroll_axes(x, y, size.0 as f32, size.1 as f32, options)
        }
        _ => ObserverAxes::default(),
    }
}

pub(crate) fn edge_actions(axes: &ObserverAxes) -> Vec<ControlAction> {
    let mut out = Vec::new();
    if axes.forward > 0.0 {
        out.push(ControlAction::MoveForward);
    } else if axes.forward < 0.0 {
        out.push(ControlAction::MoveBackward);
    }
    if axes.left > 0.0 {
        out.push(ControlAction::MoveLeft);
    } else if axes.left < 0.0 {
        out.push(ControlAction::MoveRight);
    }
    out
}

pub(crate) fn tfl_defaults() -> Controls {
    Controls(mandrake_conf::controls_tfl::tfl_defaults())
}

pub(crate) fn load(conf: Option<&Path>) -> (Controls, Option<PathBuf>) {
    let (controls, path, diagnostics) = crate::conf::load_table(
        crate::conf::to_read(conf, false),
        &["tfl", "controls"],
        tfl_defaults,
        Controls::tfl_with_override,
    );
    for d in &diagnostics {
        eprintln!("controls: {d}");
    }
    (controls, path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::controls::{Controls, HeldKeys, Modifiers, MythKey};

    #[test]
    fn the_right_handed_set() {
        let c = tfl_defaults();
        let press = |name: &str| {
            c.actions_for_press_with(MythKey::from_name(name).unwrap(), Modifiers::default())
        };
        assert!(press("Space").contains(&ControlAction::StopUnits));
        assert!(press("Return").contains(&ControlAction::SelectAll));
        assert!(press("Backquote").contains(&ControlAction::ClearSelection));
        assert!(press("G").contains(&ControlAction::GuardUnits));
        assert!(press("3").contains(&ControlAction::PresetSelection3));
        assert!(press("U").is_empty(), "no taunt");
        assert!(press("I").is_empty(), "no inventory");
        assert!(
            press("F1").contains(&ControlAction::GameSpeedDown),
            "the client's own"
        );
        let mut keys = HeldKeys::default();
        keys.press(MythKey::from_name("W").unwrap());
        assert!(c.is_held(ControlAction::MoveForward, &keys));
        assert_eq!(c.bindings(ControlAction::ZoomIn)[0].key.name(), "C");
        assert_eq!(
            c.bindings(ControlAction::OrbitZoomModifier)[0].key.name(),
            "Keypad 0"
        );
        assert!(c.bindings(ControlAction::RotateUnitsLeft).is_empty());
    }

    #[test]
    fn the_fps_display_is_forward_delete() {
        for c in [
            tfl_defaults(),
            Controls::preset(super::super::TFL_PRESETS[1]).unwrap(),
        ] {
            let toggles = |keys: &[&str], key: &str| {
                let mut held = HeldKeys::default();
                for k in keys {
                    held.press(MythKey::from_name(k).unwrap());
                }
                c.actions_for_press(MythKey::from_name(key).unwrap(), &held)
                    .contains(&ControlAction::ToggleFpsDisplay)
            };
            assert!(toggles(&["Forward Delete"], "Forward Delete"));
            assert!(toggles(&["Shift", "Forward Delete"], "Forward Delete"));
            assert!(toggles(&["Control", "Forward Delete"], "Forward Delete"));
            assert!(!toggles(&["Shift", "Delete"], "Delete"));
        }
    }

    #[test]
    fn a_controls_file_overrides() {
        let (c, d) = Controls::tfl_with_override("[bindings]\nstop_units = \"K\"\n", "test");
        assert!(d.is_empty(), "{d:?}");
        assert_eq!(c.bindings(ControlAction::StopUnits)[0].key.name(), "K");
        assert_eq!(c.bindings(ControlAction::GuardUnits)[0].key.name(), "G");
        assert!(c.bindings(ControlAction::Taunt).is_empty());
        let (c, d) = Controls::tfl_with_override("preset = \"left_handed\"\n", "test");
        assert!(d.is_empty(), "{d:?}");
        assert_eq!(
            c.bindings(ControlAction::MoveForward)[0].key.name(),
            "Keypad 8"
        );
        assert_eq!(c.bindings(ControlAction::StopUnits)[0].key.name(), "Space");
    }

    #[test]
    fn tfl_edge_scroll_is_myth2s() {
        let o = ControlOptions::default();
        let size = (640, 480);
        let at = |o: &ControlOptions, x: f32, y: f32| {
            let a = edge_scroll(Some((x, y)), size, o, false);
            (a.forward, a.left)
        };
        assert_eq!(at(&o, 320.0, 0.0), (1.0, 0.0));
        assert_eq!(at(&o, 320.0, 2.5), (0.5, 0.0));
        assert_eq!(at(&o, 320.0, 5.0), (0.0, 0.0));
        assert_eq!(at(&o, 320.0, 480.0), (-1.0, 0.0));
        assert_eq!(at(&o, 0.0, 240.0), (0.0, 1.0));
        assert_eq!(at(&o, 640.0, 240.0), (0.0, -1.0));
        assert_eq!(
            edge_actions(&edge_scroll(Some((640.0, 480.0)), size, &o, false)),
            [ControlAction::MoveBackward, ControlAction::MoveRight]
        );
        let rev = ControlOptions {
            reverse_axis: true,
            ..o
        };
        assert_eq!(at(&rev, 0.0, 240.0), (0.0, -1.0), "Reverse Axis");
        assert_eq!(
            edge_scroll(Some((0.0, 0.0)), size, &o, true),
            ObserverAxes::default()
        );
        assert_eq!(edge_scroll(None, size, &o, false), ObserverAxes::default());
        let off = ControlOptions {
            enable_mouse_movement: false,
            ..o
        };
        assert_eq!(at(&off, 0.0, 0.0), (0.0, 0.0));
    }

    #[test]
    fn tfl_key_sets_right_click_attack_ground() {
        use crate::controls::RightClick;
        for name in crate::controls::TFL_PRESETS {
            let c = Controls::preset(name).unwrap();
            assert_eq!(c.options.right_click, RightClick::AttackGround, "{name}");
        }
        assert_eq!(
            Controls::defaults().options.right_click,
            RightClick::GestureMove,
            "Myth II's default"
        );
        let (c, d) =
            Controls::tfl_with_override("[options]\nright_click = \"gesture_move\"\n", "test");
        assert!(d.is_empty(), "{d:?}");
        assert_eq!(c.options.right_click, RightClick::GestureMove);
    }
}
