use std::path::Path;

use mandrake_common::FourCC;
use mandrake_dialogs::canvas::CanvasFit;
use mandrake_dialogs::screens::{game_options, lobby, net_postgame, plugins_missing};
use mandrake_dialogs::{EngineDialogs, InterfacePicture};
use mandrake_session::net::{BackLog, Lobby, LobbyScreen, NetPostgame, Plugin, host_description};
use mandrake_session::{
    Action, FrameInput, FrontEnd, NetScreen, PostgameReport, Screen, Text, UiEvent,
};
use mandrake_tag::header::{SBMonoHeader, SBTagHeader, encode_c_string};
use mandrake_tag::tag_files::TYPE_INTERFACE;
use mandrake_tag::{EngineTagFiles, TagLookup};

fn encode_bina(width: i16, height: i16, items: &[(FourCC, i16, [i16; 4], &str)]) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(&1u16.to_be_bytes());
    out.extend_from_slice(&(items.len() as u16).to_be_bytes());
    out.extend_from_slice(&0i16.to_be_bytes());
    out.extend_from_slice(&0i16.to_be_bytes());
    out.extend_from_slice(&height.to_be_bytes());
    out.extend_from_slice(&width.to_be_bytes());
    for &(kind, id, [top, left, bottom, right], _) in items {
        out.extend_from_slice(&kind.0);
        out.extend_from_slice(&0i16.to_be_bytes());
        out.extend_from_slice(&id.to_be_bytes());
        out.extend_from_slice(&0i16.to_be_bytes());
        out.extend_from_slice(&0i16.to_be_bytes());
        out.extend_from_slice(&0i16.to_be_bytes());
        out.extend_from_slice(&0i16.to_be_bytes());
        out.extend_from_slice(&top.to_be_bytes());
        out.extend_from_slice(&left.to_be_bytes());
        out.extend_from_slice(&bottom.to_be_bytes());
        out.extend_from_slice(&right.to_be_bytes());
    }
    for &(_, _, _, name) in items {
        out.extend_from_slice(name.as_bytes());
        out.push(0);
    }
    out
}

fn write_synthetic_monolith(path: &Path, tags: &[(FourCC, FourCC, Vec<u8>)]) {
    let mut buf = Vec::new();
    let data_start = SBMonoHeader::SIZE + tags.len() * SBTagHeader::SIZE;
    let mut offsets = Vec::with_capacity(tags.len());
    let mut cursor = data_start as u32;
    for (_, _, payload) in tags {
        offsets.push(cursor);
        cursor += payload.len() as u32;
    }
    let mono = SBMonoHeader {
        r#type: TYPE_INTERFACE,
        version: 0,
        name: encode_c_string("Synthetic Interface"),
        description: encode_c_string("Synthetic Interface"),
        entry_tag_count: 0,
        tag_list_count: tags.len() as u16,
        checksum: [0; 4],
        flags: 0,
        size: cursor,
        header_checksum: [0; 4],
        padding: [0; 4],
        signature: SBMonoHeader::SIG_MTH2,
    };
    mono.write(&mut buf).unwrap();
    for ((tag_type, tag_id, payload), offset) in tags.iter().zip(offsets) {
        let th = SBTagHeader {
            identifier: -1,
            flags: 0,
            tag_type_idx: 0,
            name: encode_c_string("synthetic"),
            tag_type: *tag_type,
            tag_id: *tag_id,
            tag_data_offset: offset as i32,
            tag_data_size: payload.len() as i32,
            user_data: 0,
            version: 1,
            destination: -1,
            owner_index: -1,
            signature: SBTagHeader::SIGNATURE,
        };
        th.write(&mut buf).unwrap();
    }
    for (_, _, payload) in tags {
        buf.extend_from_slice(payload);
    }
    std::fs::write(path, buf).unwrap();
}

fn synthetic_front_end(tag: &str, imm6_size: (i16, i16)) -> (EngineDialogs, std::path::PathBuf) {
    let dir = std::env::temp_dir().join(format!(
        "mandrake-dialogs-synth-{tag}-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let archive_path = dir.join("synthetic-interface");
    let srsw_items = [
        (
            FourCC(*b"butt"),
            plugins_missing::OK,
            [240, 200, 262, 260],
            "OK",
        ),
        (FourCC(*b"butt"), 2, [240, 120, 262, 180], "Cancel"),
        (FourCC(*b"list"), 3, [40, 20, 120, 200], "Slot"),
        (FourCC(*b"stat"), 4, [10, 20, 30, 200], "Title"),
    ];
    write_synthetic_monolith(
        &archive_path,
        &[
            (
                FourCC(*b"bina"),
                FourCC(*b"imm6"),
                encode_bina(imm6_size.0, imm6_size.1, &[]),
            ),
            (FourCC(*b"bina"), lobby::NE1, encode_bina(800, 600, &[])),
            (
                FourCC(*b"bina"),
                plugins_missing::SRSW,
                encode_bina(400, 300, &srsw_items),
            ),
            (
                FourCC(*b"bina"),
                game_options::NGP,
                encode_bina(800, 600, &[]),
            ),
            (
                FourCC(*b"bina"),
                net_postgame::ENDI,
                encode_bina(640, 480, &[]),
            ),
        ],
    );
    let files = EngineTagFiles {
        paths: vec![archive_path],
        missing_patches: Vec::new(),
        missing_plugins: Vec::new(),
    };
    (EngineDialogs::new(TagLookup::open(&files)), dir)
}

fn minimal_lobby() -> Lobby {
    let description = host_description(&Text(b"Test".to_vec()), &Text::default(), 0);
    Lobby {
        host: false,
        owner: false,
        local_id: 1,
        players: Vec::new(),
        details: None,
        description,
        chat: BackLog::default(),
        locked: false,
        can_start: false,
        host_controls: false,
    }
}

fn lobby_screen<'a>(lobby: &'a Lobby, replies: &'a BackLog) -> LobbyScreen<'a> {
    LobbyScreen {
        lobby,
        latencies: &[],
        replies,
        show_ping: false,
    }
}

fn menu_size(picture: InterfacePicture<'_>) -> (u32, u32) {
    match picture {
        InterfacePicture::Menu(m) => m.size,
        InterfacePicture::Layers { .. } => panic!("expected Menu picture"),
    }
}

#[test]
fn full_art_fitting_for_1024x768_and_stacked_modals_and_loading() {
    let (mut fe, dir) = synthetic_front_end("1024", (1024, 768));
    assert_eq!(fe.canvas_size(), (1024, 768));
    let win = (1920, 1080);

    let step = |fe: &mut EngineDialogs,
                now_ms: u64,
                size: (u32, u32),
                screen: &Screen<'_>,
                events: &[UiEvent]| {
        fe.frame(
            screen,
            &FrameInput {
                now_ms,
                size,
                events,
                sound_busy: false,
                shift_held: false,
                ctrl_held: false,
            },
        )
    };

    let lobby_state = minimal_lobby();
    let replies = BackLog::default();
    let lscreen = Screen::Net(NetScreen::Lobby(lobby_screen(&lobby_state, &replies)));
    step(&mut fe, 0, win, &lscreen, &[]);
    assert_eq!(menu_size(fe.picture(win)), (800, 600));
    let layers = fe.layers();
    assert_eq!(layers.len(), 1);
    assert_eq!(layers[0].dst, [240, 0, 1440, 1080]);
    assert_eq!(
        fe.stack().bottom().unwrap().bounds(),
        mandrake_tag::Rect::new(0, 0, 600, 800)
    );

    let missing_plugins = vec![Plugin {
        name: b"Missing Mod".to_vec(),
        url: Vec::new(),
        checksum: 0,
    }];
    let missing_screen = Screen::Net(NetScreen::MissingPlugins(
        lobby_screen(&lobby_state, &replies),
        &missing_plugins,
    ));
    step(&mut fe, 34, win, &missing_screen, &[]);
    assert_eq!(menu_size(fe.picture(win)), (800, 600));
    let srsw_bounds = fe.stack().top().unwrap().bounds();
    assert_eq!(srsw_bounds, mandrake_tag::Rect::new(150, 200, 450, 600));

    let ok_rect = fe
        .stack()
        .top()
        .unwrap()
        .control(plugins_missing::OK)
        .unwrap()
        .item
        .rect
        .offset(srsw_bounds.left, srsw_bounds.top);
    let ok_canvas = (
        (ok_rect.left + ok_rect.right) / 2,
        (ok_rect.top + ok_rect.bottom) / 2,
    );
    let fit = CanvasFit::new(win, (800, 600));
    let win_x = fit.origin.0 + ((ok_canvas.0 as f64 + 0.5) * fit.size.0 as f64 / 800.0) as i32;
    let win_y = fit.origin.1 + ((ok_canvas.1 as f64 + 0.5) * fit.size.1 as f64 / 600.0) as i32;

    step(
        &mut fe,
        68,
        win,
        &missing_screen,
        &[
            UiEvent::PointerMoved { x: win_x, y: win_y },
            UiEvent::Button {
                left: true,
                pressed: true,
            },
        ],
    );
    let mut actions = step(
        &mut fe,
        102,
        win,
        &missing_screen,
        &[UiEvent::Button {
            left: true,
            pressed: false,
        }],
    )
    .actions;
    for t in 1..=5 {
        actions.extend(step(&mut fe, 102 + t * 34, win, &missing_screen, &[]).actions);
    }
    assert!(
        actions.contains(&Action::Ok),
        "clicking OK on MissingPlugins over 800x600 Lobby in 1920x1080 window should fire Ok, got {actions:?}"
    );

    step(&mut fe, 300, win, &lscreen, &[]);
    let loading = mandrake_session::Loading::default();
    step(&mut fe, 334, win, &Screen::Loading(&loading), &[]);
    assert_eq!(menu_size(fe.picture(win)), (800, 600));
    assert_eq!(fe.layers()[0].dst, [240, 0, 1440, 1080]);

    let postgame = NetPostgame {
        report: PostgameReport::default(),
        can_restart: false,
        can_chat: false,
    };
    let postgame_screen = Screen::Net(NetScreen::Postgame(
        &postgame,
        lobby_screen(&lobby_state, &replies),
    ));
    step(&mut fe, 400, win, &postgame_screen, &[]);
    assert_eq!(menu_size(fe.picture(win)), (640, 480));
    assert_eq!(fe.layers()[0].dst, [240, 0, 1440, 1080]);

    step(&mut fe, 434, win, &Screen::Loading(&loading), &[]);
    assert_eq!(menu_size(fe.picture(win)), (640, 480));
    assert_eq!(fe.layers()[0].dst, [240, 0, 1440, 1080]);

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn full_art_larger_than_canvas_expands_and_parity_800x600_stays_unchanged() {
    let (mut fe_small, dir_small) = synthetic_front_end("640", (640, 480));
    assert_eq!(fe_small.canvas_size(), (640, 480));
    let lobby_state = minimal_lobby();
    let replies = BackLog::default();
    let lscreen = Screen::Net(NetScreen::Lobby(lobby_screen(&lobby_state, &replies)));
    fe_small.frame(
        &lscreen,
        &FrameInput {
            now_ms: 0,
            size: (640, 480),
            events: &[],
            sound_busy: false,
            shift_held: false,
            ctrl_held: false,
        },
    );
    assert_eq!(menu_size(fe_small.picture((640, 480))), (800, 600));
    assert_eq!(fe_small.layers()[0].dst, [0, 0, 640, 480]);
    let _ = std::fs::remove_dir_all(&dir_small);

    let (mut fe_800, dir_800) = synthetic_front_end("800", (800, 600));
    assert_eq!(fe_800.canvas_size(), (800, 600));
    let postgame = NetPostgame {
        report: PostgameReport::default(),
        can_restart: false,
        can_chat: false,
    };
    let postgame_screen = Screen::Net(NetScreen::Postgame(
        &postgame,
        lobby_screen(&lobby_state, &replies),
    ));
    fe_800.frame(
        &postgame_screen,
        &FrameInput {
            now_ms: 0,
            size: (800, 600),
            events: &[],
            sound_busy: false,
            shift_held: false,
            ctrl_held: false,
        },
    );
    assert_eq!(menu_size(fe_800.picture((800, 600))), (800, 600));
    assert_eq!(
        fe_800.stack().bottom().unwrap().bounds(),
        mandrake_tag::Rect::new(60, 80, 540, 720)
    );
    let _ = std::fs::remove_dir_all(&dir_800);
}
