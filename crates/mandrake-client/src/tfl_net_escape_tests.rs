use std::path::{Path, PathBuf};

use mandrake_dialogs::controls::item_flags;
use mandrake_dialogs::screens::paused as qudi;
use mandrake_dialogs::tfl::lobby;
use mandrake_dialogs::tfl::net as tfl_net_screens;
use mandrake_session::net::NetScreen;
use mandrake_session::{Action, Screen};

use super::*;

#[test]
fn tfls_key_sets_give_escape_to_the_quit_dialog() {
    use crate::controls::MythKey;
    for preset in crate::controls::TFL_PRESETS {
        let controls = Controls::preset(preset).expect("the preset");
        let actions = controls.actions_for_press(MythKey(0), &HeldKeys::default());
        assert!(
            actions.contains(&ControlAction::PauseGame),
            "{preset}: {actions:?}"
        );
    }
}
