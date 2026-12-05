use mandrake_dialogs::m3::{self, M3Dialogs};
use mandrake_dialogs::resources::Resources;
use mandrake_session::{FrameInput, FrameOutput, FrontEnd, MainMenu, Screen};

const CANVAS: (u32, u32) = m3::CANVAS;

#[path = "../../mandrake-common/tests/support/require_data.rs"]
mod test_data;

#[test]
fn fits_frontend_box_with_empty_resources() {
    let mut fe: Box<dyn FrontEnd> =
        Box::new(M3Dialogs::with_resources(Resources::from_source(|_, _| {
            None
        })));
    let menu = MainMenu::default();
    let out = fe.frame(
        &Screen::MainMenu(&menu),
        &FrameInput {
            now_ms: 0,
            size: CANVAS,
            events: &[],
            sound_busy: false,
            shift_held: false,
            ctrl_held: false,
        },
    );
    assert_eq!(out, FrameOutput::default());
}
