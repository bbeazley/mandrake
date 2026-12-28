use mandrake_common::FourCC;
use mandrake_dialogs::controls::{Behaviour, Control};
use mandrake_dialogs::resources::Resources;
use mandrake_tag::{DialogItem, Rect};

#[test]
fn controls_map_plig_to_list_and_logo_to_inline_icon_popup() {
    let mut res = Resources::from_source(|_, _| None);
    let make = |kind: &[u8; 4], id: u32, rect: Rect| DialogItem {
        kind: FourCC(*kind),
        field_04: 0,
        id,
        fields_08: [0; 4],
        rect,
        name: Vec::new(),
    };
    let plig = Control::new(&make(b"plig", 4010, Rect::new(0, 0, 500, 308)), &mut res);
    assert!(matches!(plig.behaviour, Behaviour::List(_)));
    let roli = Control::new(&make(b"roli", 777, Rect::new(0, 0, 921, 570)), &mut res);
    assert!(matches!(roli.behaviour, Behaviour::List(_)));
    let logo = Control::new(
        &make(b"logo", 4000, Rect::new(665, 780, 929, 1552)),
        &mut res,
    );
    assert!(matches!(logo.behaviour, Behaviour::IconPopup(_)));
}

#[test]
fn m3_tcp_host_button_sets_autohost_from_shift_held() {
    use mandrake_dialogs::m3::net::{LANN, LANN_HOST, LANN_IP_EDIT, LANN_LAN_LIST, MUTI, TOBA};
    use mandrake_dialogs::m3::{DIBA, M3Dialogs};
    use mandrake_session::net::{HostOrJoin, NetPlayer, NetScreen};
    use mandrake_session::{Action, FrameInput, FrontEnd, Screen, Text, UiEvent};
    use mandrake_tag::DialogDefinition;
    use mandrake_tag::dialog::{DIALOG_HEADER_SIZE, DIALOG_ITEM_SIZE};

    let make = |kind: &[u8; 4], id: i16, rect: Rect| DialogItem {
        kind: FourCC(*kind),
        field_04: 0,
        id: id as u32,
        fields_08: [0; 4],
        rect,
        name: Vec::new(),
    };
    let encode = |def: &DialogDefinition| -> Vec<u8> {
        let mut out = vec![0u8; DIALOG_HEADER_SIZE + def.items.len() * DIALOG_ITEM_SIZE];
        out[0..2].copy_from_slice(&def.version.to_be_bytes());
        out[2..4].copy_from_slice(&(def.items.len() as i16).to_be_bytes());
        out[4..6].copy_from_slice(&(def.rect.top as i16).to_be_bytes());
        out[6..8].copy_from_slice(&(def.rect.left as i16).to_be_bytes());
        out[8..10].copy_from_slice(&(def.rect.bottom as i16).to_be_bytes());
        out[10..12].copy_from_slice(&(def.rect.right as i16).to_be_bytes());
        for (idx, item) in def.items.iter().enumerate() {
            let o = DIALOG_HEADER_SIZE + idx * DIALOG_ITEM_SIZE;
            out[o..o + 4].copy_from_slice(&item.kind.0);
            out[o + 4..o + 6].copy_from_slice(&item.field_04.to_be_bytes());
            out[o + 6..o + 8].copy_from_slice(&(item.id as u16).to_be_bytes());
            out[o + 16..o + 18].copy_from_slice(&(item.rect.top as i16).to_be_bytes());
            out[o + 18..o + 20].copy_from_slice(&(item.rect.left as i16).to_be_bytes());
            out[o + 20..o + 22].copy_from_slice(&(item.rect.bottom as i16).to_be_bytes());
            out[o + 22..o + 24].copy_from_slice(&(item.rect.right as i16).to_be_bytes());
            out.push(0);
        }
        out
    };

    let empty_bytes = encode(&DialogDefinition {
        version: 1,
        rect: Rect::new(0, 0, 1200, 1600),
        items: Vec::new(),
    });
    let lann_bytes = encode(&DialogDefinition {
        version: 1,
        rect: Rect::new(0, 0, 1200, 1600),
        items: vec![
            make(b"butt", LANN_HOST, Rect::new(100, 100, 160, 260)),
            make(b"edit", LANN_IP_EDIT, Rect::new(200, 100, 240, 300)),
            make(b"gaml", LANN_LAN_LIST, Rect::new(300, 100, 500, 400)),
        ],
    });

    for shift_held in [false, true] {
        let lann = lann_bytes.clone();
        let empty = empty_bytes.clone();
        let res = Resources::from_source(move |group, id| {
            if group != FourCC(*b"bina") {
                return None;
            }
            if id == LANN {
                Some(lann.clone())
            } else if id == DIBA || id == MUTI || id == TOBA {
                Some(empty.clone())
            } else {
                None
            }
        });
        let mut dialogs = M3Dialogs::with_resources(res);
        let player = NetPlayer {
            name: Text(b"Connacht".to_vec()),
            metaserver: false,
            ..NetPlayer::default()
        };
        let hoj = HostOrJoin {
            port: 3457,
            ..HostOrJoin::default()
        };

        let _ = dialogs.frame(
            &Screen::Net(NetScreen::Player(&player)),
            &FrameInput {
                now_ms: 0,
                size: (1600, 1200),
                events: &[],
                sound_busy: false,
                shift_held: false,
                ctrl_held: false,
            },
        );
        let click_events = [
            UiEvent::PointerMoved { x: 180, y: 130 },
            UiEvent::Button {
                left: true,
                pressed: true,
            },
            UiEvent::Button {
                left: true,
                pressed: false,
            },
        ];
        let mut step1 = dialogs.frame(
            &Screen::Net(NetScreen::Player(&player)),
            &FrameInput {
                now_ms: 50,
                size: (1600, 1200),
                events: &click_events,
                sound_busy: false,
                shift_held,
                ctrl_held: false,
            },
        );
        let step1_after_flash = dialogs.frame(
            &Screen::Net(NetScreen::Player(&player)),
            &FrameInput {
                now_ms: 250,
                size: (1600, 1200),
                events: &[],
                sound_busy: false,
                shift_held,
                ctrl_held: false,
            },
        );
        step1.actions.extend(step1_after_flash.actions);
        assert!(step1.actions.contains(&Action::Ok));

        let step2 = dialogs.frame(
            &Screen::Net(NetScreen::HostOrJoin(&hoj)),
            &FrameInput {
                now_ms: 300,
                size: (1600, 1200),
                events: &[],
                sound_busy: false,
                shift_held: false,
                ctrl_held: false,
            },
        );
        assert_eq!(
            step2.actions,
            [Action::HostGame {
                name: Text(b"Stinky Thrall Feet".to_vec()),
                password: Text::default(),
                port: 3457,
                autohost: shift_held,
            }]
        );
    }
}
