use super::*;
use mandrake_session::{FrameOutput, UiKey};
use std::cell::RefCell;
use std::rc::Rc;
use winit::event::{DeviceId, MouseButton, MouseScrollDelta};
use winit::keyboard::{KeyCode, PhysicalKey};

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum FrontEndCall {
    Frame(String),
    Draw,
}

#[derive(Default)]
pub(super) struct Seen {
    pub(super) shift: Vec<bool>,
    pub(super) sizes: Vec<(u32, u32)>,
    pub(super) events: Vec<UiEvent>,
    pub(super) answers: Vec<Action>,
    pub(super) calls: Vec<FrontEndCall>,
    pub(super) metaserver_host_port: Option<u16>,
    pub(super) metaserver_game_name: Option<mandrake_session::Text>,
}
pub(super) struct Fake(pub(super) Rc<RefCell<Seen>>);
impl FrontEnd for Fake {
    fn frame(&mut self, screen: &Screen<'_>, input: &FrameInput<'_>) -> FrameOutput {
        let screen_name = match screen {
            Screen::Loading(_) => "loading",
            Screen::Playing {
                overlay: Some(Overlay::Hints(_)),
            } => "hints",
            Screen::Playing { .. } => "playing",
            _ => "other",
        };
        let mut seen = self.0.borrow_mut();
        seen.calls
            .push(FrontEndCall::Frame(screen_name.to_string()));
        seen.shift.push(input.shift_held);
        seen.sizes.push(input.size);
        seen.events.extend_from_slice(input.events);
        FrameOutput {
            actions: std::mem::take(&mut seen.answers),
            sounds: Vec::new(),
        }
    }
}
impl DrawInterface for Fake {
    fn draw(&mut self, _frame: &mut InterfaceFrame<'_>) {
        self.0.borrow_mut().calls.push(FrontEndCall::Draw);
    }
}
impl WindowFrontEnd for Fake {
    fn set_metaserver_host_port(&mut self, port: u16) {
        self.0.borrow_mut().metaserver_host_port = Some(port);
    }

    fn set_metaserver_game_name(&mut self, name: mandrake_session::Text) {
        self.0.borrow_mut().metaserver_game_name = Some(name);
    }
}

pub(super) fn menu() -> (Menu, Rc<RefCell<Seen>>) {
    let seen = Rc::new(RefCell::new(Seen::default()));
    let menu = Menu::with(
        Box::new(Fake(seen.clone())),
        Catalog::default(),
        Progress::default(),
    );
    (menu, seen)
}

#[test]
fn budget_step_centers_click_for_screen_size() {
    let (mut m, seen) = menu();
    for _ in 0..15 {
        m.budget_step((1920, 1080), BudgetOverlay::Hints);
    }
    let pointer = seen
        .borrow()
        .events
        .iter()
        .find_map(|e| match *e {
            UiEvent::PointerMoved { x, y } => Some((x, y)),
            _ => None,
        })
        .expect("pointer event at frame 15");
    assert_eq!(pointer, (1205, 719));

    let (mut m, seen) = menu();
    for _ in 0..15 {
        m.budget_step((800, 600), BudgetOverlay::Hints);
    }
    let pointer = seen
        .borrow()
        .events
        .iter()
        .find_map(|e| match *e {
            UiEvent::PointerMoved { x, y } => Some((x, y)),
            _ => None,
        })
        .expect("pointer event at frame 15");
    assert_eq!(pointer, (645, 479));

    let (mut m, seen) = menu();
    for _ in 0..15 {
        m.budget_step((640, 480), BudgetOverlay::Hints);
    }
    let pointer = seen
        .borrow()
        .events
        .iter()
        .find_map(|e| match *e {
            UiEvent::PointerMoved { x, y } => Some((x, y)),
            _ => None,
        })
        .expect("pointer event at frame 15");
    assert_eq!(pointer, (483, 359));
}

#[test]
fn quit_asks_the_shell_to_leave() {
    let (mut menu, seen) = menu();
    assert!(menu.has_input());
    assert_eq!(menu.step((800, 600), false, false, None), []);
    seen.borrow_mut().answers.push(Action::Quit);
    assert_eq!(menu.step((800, 600), false, false, None), [Request::Exit]);
}

#[test]
fn new_game_opens() {
    let (mut menu, seen) = menu();
    seen.borrow_mut().answers.push(Action::NewGame {
        all_levels: true,
        include_secret: false,
    });
    assert_eq!(menu.step((800, 600), true, false, None), []);
    assert!(matches!(menu.session.screen(), Screen::NewGame(_)));
}

#[test]
fn front_end_syncs_before_drawing_when_screen_transitions_mid_frame() {
    let seen = Rc::new(RefCell::new(Seen::default()));
    let catalog = Catalog {
        levels: vec![mandrake_session::catalog::Level::new(
            mandrake_session::rules::TUTORIAL,
        )],
        ..Catalog::default()
    };
    let mut menu = Menu::with(Box::new(Fake(seen.clone())), catalog, Progress::default());
    seen.borrow_mut().answers.push(Action::Tutorial);
    let _ = menu.step((800, 600), false, false, None);
    assert!(matches!(menu.session.screen(), Screen::Loading(_)));

    let _ = menu.step((800, 600), false, false, None);
    assert_eq!(
        seen.borrow().calls.last(),
        Some(&FrontEndCall::Frame("loading".to_string()))
    );
    assert!(!menu.front_end_dirty);

    menu.game_event(GameEvent::Loaded);
    assert!(menu.hints_open());
    assert!(menu.overlay_open());
    assert!(menu.front_end_dirty);

    if let Some((device, queue)) = crate::tests::test_gpu() {
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: None,
            size: wgpu::Extent3d {
                width: 800,
                height: 600,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Bgra8Unorm,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            view_formats: &[],
        });
        let target = texture.create_view(&Default::default());
        let mut encoder = device.create_command_encoder(&Default::default());
        let mut frame = InterfaceFrame {
            device: &device,
            queue: &queue,
            encoder: &mut encoder,
            target: &target,
            format: wgpu::TextureFormat::Bgra8Unorm,
            size: (800, 600),
        };
        menu.front_end().draw(&mut frame);
        assert!(!menu.front_end_dirty);

        let calls = &seen.borrow().calls;
        let len = calls.len();
        assert!(len >= 2);
        assert_eq!(calls[len - 2], FrontEndCall::Frame("hints".to_string()));
        assert_eq!(calls[len - 1], FrontEndCall::Draw);
    } else {
        menu.sync_front_end((800, 600));
        assert!(!menu.front_end_dirty);
        assert_eq!(
            seen.borrow().calls.last(),
            Some(&FrontEndCall::Frame("hints".to_string()))
        );
    }
}

#[test]
fn the_script_waits_for_its_screen_and_its_tick() {
    let (mut menu, seen) = menu();
    menu.script = [ScriptStep::PauseQuit(5), ScriptStep::Quit]
        .into_iter()
        .collect();
    assert_eq!(menu.step((800, 600), false, false, None), []);
    seen.borrow_mut().answers.push(Action::Tutorial);
    menu.step((800, 600), false, false, None);
    assert_eq!(
        menu.game_event(GameEvent::Loaded).first(),
        Some(&Request::BeginPlay)
    );
    menu.act(Action::CloseHints);
    menu.step((800, 600), false, false, Some(4));
    assert_eq!(menu.script.len(), 2);
    let requests = menu.step((800, 600), false, false, Some(5));
    assert_eq!(requests, [Request::SetPaused(true), Request::DropGame]);
    assert_eq!(menu.step((800, 600), false, false, None), [Request::Exit]);
}

#[test]
fn progress_that_wont_read_isnt_saved_over() {
    let dir = std::env::temp_dir().join(format!("m2-menu-progress-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("progress.txt");
    let game = dir.join("no game");
    assert_eq!(
        read_progress(Some(&path), &game),
        (Progress::default(), true)
    );
    std::fs::write(&path, "difficulty hard\n").unwrap();
    assert!(!read_progress(Some(&path), &game).1);
    std::fs::create_dir(path.with_extension("dir")).unwrap();
    assert!(!read_progress(Some(&path.with_extension("dir")), &game).1);
    assert_eq!(read_progress(None, &game), (Progress::default(), false));
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn the_live_shift_and_the_size_reach_the_front_end() {
    let (mut menu, seen) = menu();
    menu.step((1920, 1080), false, false, None);
    menu.step((1920, 1080), true, false, None);
    assert_eq!(seen.borrow().shift, [false, true]);
    assert_eq!(seen.borrow().sizes[1], (1920, 1080));
}

#[test]
fn window_events_are_queued_in_window_pixels_until_the_frame() {
    let (mut menu, seen) = menu();
    let device_id = DeviceId::dummy();
    for event in [
        WindowEvent::CursorMoved {
            device_id,
            position: winit::dpi::PhysicalPosition::new(844.75, 298.5),
        },
        WindowEvent::MouseInput {
            device_id,
            state: ElementState::Pressed,
            button: MouseButton::Left,
        },
        WindowEvent::MouseInput {
            device_id,
            state: ElementState::Released,
            button: MouseButton::Middle,
        },
        WindowEvent::MouseWheel {
            device_id,
            delta: MouseScrollDelta::LineDelta(0.0, -2.0),
            phase: winit::event::TouchPhase::Moved,
        },
    ] {
        menu.window_event(&event, ModifiersState::empty());
    }
    assert!(seen.borrow().events.is_empty());
    menu.step((3840, 2160), false, false, None);
    assert_eq!(
        seen.borrow().events,
        [
            UiEvent::PointerMoved { x: 844, y: 298 },
            UiEvent::Button {
                left: true,
                pressed: true
            },
            UiEvent::Wheel(-1),
        ]
    );
}

#[test]
fn keys_carry_their_modifiers_and_only_plain_ones_type() {
    let key = |code, text, held| {
        let mut out = Vec::new();
        key_events(PhysicalKey::Code(code), true, false, text, held, &mut out);
        out
    };
    let alt_q = UiEvent::Key {
        key: UiKey::Char('q'),
        pressed: true,
        repeat: false,
        shift: false,
        alt: true,
    };
    assert_eq!(key(KeyCode::KeyQ, Some("q"), ModifiersState::ALT), [alt_q]);
    let shift_a = key(KeyCode::KeyA, Some("A"), ModifiersState::SHIFT);
    assert_eq!(shift_a[1], UiEvent::Text('A'));
    assert_eq!(
        key(KeyCode::Escape, Some("\u{1b}"), ModifiersState::empty()).len(),
        1
    );
    assert!(key(KeyCode::F1, None, ModifiersState::empty()).is_empty());
    assert_eq!(ui_key(KeyCode::NumpadEnter), Some(UiKey::Return));
}
