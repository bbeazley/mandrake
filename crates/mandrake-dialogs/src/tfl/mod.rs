mod dialogs;
pub mod endi;
pub mod lobby;
pub mod metaserver;
pub mod net;
pub mod notice;
pub mod options;
mod prompts;
mod quit;
mod tags;

use mandrake_common::FourCC;
#[cfg(test)]
use mandrake_session::tfl::TflGame;
#[cfg(test)]
use mandrake_session::{Action, Session, Text};
#[cfg(test)]
use mandrake_tag::TagArchive;
#[cfg(test)]
use std::sync::Arc;

use crate::core::CANVAS_BLACK;

pub(crate) use self::dialogs::push_main_menu_behind;
pub use self::dialogs::{MenuInput, MenuOutput, TflDialogs, VERSION_TEXT};
pub use self::prompts::{SpriteCachePromptChoice, TflProgressScreen, TflSpriteCachePrompt};
pub use self::quit::{QUDI, TflQuitDialog};

pub const CANVAS: (u32, u32) = (640, 480);
const BLACK: u32 = CANVAS_BLACK;

pub const MAIN: FourCC = FourCC(*b"main");
pub const NEGA: FourCC = FourCC(*b"nega");
pub const SERD: FourCC = FourCC(*b"serd");
pub const PRDI: FourCC = FourCC(*b"prdi");

#[cfg(test)]
mod tests {
    use super::*;
    use crate::screens::main_menu::BUTTONS;

    use mandrake_tag::tfl::menus::TFL_MAIN_MENU;

    #[test]
    fn tfls_buttons_are_myth_iis() {
        let tfl: Vec<(i16, i32, char)> = TFL_MAIN_MENU
            .iter()
            .map(|b| (b.item as i16, i32::from(b.art), b.key as char))
            .collect();
        assert_eq!(tfl, BUTTONS);
    }

    #[test]
    fn tfl_dialogs_refreshes_resources_after_plugin_switch() {
        use mandrake_session::net::{NetEvent, Networking};
        use mandrake_session::{GameEvent, Progress};
        use mandrake_tag::tfl::gor::{GorHeader, GorTagHeader};

        type GorTagSpec<'a> = ([u8; 4], [u8; 4], &'a str, &'a [u8]);

        fn build_gor(name: &str, checksum: u32, gor_type: u16, tags: &[GorTagSpec<'_>]) -> Vec<u8> {
            let mut out = vec![0u8; GorHeader::DATA_START as usize];
            let mut dir = Vec::new();
            for &(group, id, tag_name, payload) in tags {
                let mut entry = [0u8; GorTagHeader::SIZE];
                let nb = tag_name.as_bytes();
                let nlen = nb.len().min(31);
                entry[..nlen].copy_from_slice(&nb[..nlen]);
                entry[0x20..0x24].copy_from_slice(&group);
                entry[0x24..0x28].copy_from_slice(&id);
                entry[0x2a..0x2c].copy_from_slice(&1u16.to_be_bytes());
                entry[0x30..0x34].copy_from_slice(&(out.len() as u32).to_be_bytes());
                entry[0x34..0x38].copy_from_slice(&(payload.len() as u32).to_be_bytes());
                entry[0x3c..0x40].copy_from_slice(&GorTagHeader::SIGNATURE.0);
                out.extend_from_slice(payload);
                dir.extend_from_slice(&entry);
            }
            let dir_off = out.len() as u32;
            out[0..2].copy_from_slice(&gor_type.to_be_bytes());
            out[2..4].copy_from_slice(&1u16.to_be_bytes());
            let nb = name.as_bytes();
            let nlen = nb.len().min(31);
            out[4..4 + nlen].copy_from_slice(&nb[..nlen]);
            out[0x24..0x28].copy_from_slice(&checksum.to_be_bytes());
            out[0x28..0x2c].copy_from_slice(&dir_off.to_be_bytes());
            out[0x2c..0x2e].copy_from_slice(&(tags.len() as u16).to_be_bytes());
            out[0x2e..0x30].copy_from_slice(&(GorTagHeader::SIZE as u16).to_be_bytes());
            out.extend_from_slice(&dir);
            out
        }

        let tmp = std::env::temp_dir().join(format!(
            "mandrake_tfl_dialogs_archive_refresh_{}_{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let tags_dir = tmp.join("tags");
        let plugins_dir = tags_dir.join("plugins");
        std::fs::create_dir_all(&plugins_dir).unwrap();

        let mut base_mesh = vec![0u8; 0x110];
        base_mesh[0x4c..0x50].copy_from_slice(&0x1u32.to_be_bytes());
        std::fs::write(
            tags_dir.join("ARTSOUND.GOR"),
            build_gor(
                "ARTSOUND",
                0x1111_0000,
                0,
                &[(*b"soun", *b"s001", "snd", &[1, 2, 3, 4])],
            ),
        )
        .unwrap();
        std::fs::write(
            tags_dir.join("TAGS.GOR"),
            build_gor(
                "TAGS",
                0x0000_2222,
                0,
                &[(*b"mesh", *b"58cm", "51 base", &base_mesh)],
            ),
        )
        .unwrap();
        std::fs::write(
            tags_dir.join("PRIVATE.GOR"),
            build_gor(
                "PRIVATE",
                0x22cb_50e1,
                0,
                &[(*b"text", *b"t001", "priv", b"hi")],
            ),
        )
        .unwrap();
        std::fs::write(
            plugins_dir.join("mod_art.gor"),
            build_gor(
                "Art Plugin",
                0xdead_beef,
                1,
                &[(*b".256", *b"zp00", "zp00 pregame", b"PLUGIN_ART")],
            ),
        )
        .unwrap();

        let checksums = mandrake_tag::tag_files::tfl_data_checksums(&tmp, None).unwrap();
        let game = TflGame::new(&tmp, None).unwrap();
        let initial_archive = Arc::clone(&game.archive);
        let mut dialogs = TflDialogs::with_shared_archive(initial_archive);
        let mut session = Session::new_tfl(game, Some(Progress::default()), checksums);
        session.game_event(GameEvent::Net(NetEvent::Available(Box::new(Networking {
            settings: mandrake_session::net::NetSettings {
                name: Text(b"Host".to_vec()),
                ..Default::default()
            },
            plugins: Vec::new(),
            foundation_checksum: 0,
            allow_downloads: false,
            server: None,
        }))));
        session.act(Action::Multiplayer);
        session.act(Action::Ok);
        session.act(Action::HostGame {
            name: Text(b"Game".to_vec()),
            password: Text::default(),
            port: 3453,
            autohost: false,
        });
        session.game_event(GameEvent::Net(NetEvent::Listening));
        session.act(Action::OpenOptions);

        let input = MenuInput {
            events: &[],
            now_ms: 0,
            shift: false,
            ctrl: false,
            g_held: false,
            music_busy: false,
        };
        dialogs.frame(&session, &input);
        assert!(
            dialogs
                .res
                .tag(FourCC(*b".256"), FourCC(*b"zp00"))
                .is_none()
        );

        session.act(Action::SelectTflPlugin(0xdead_beef));
        dialogs.frame(&session, &input);
        assert_eq!(
            dialogs
                .res
                .tag(FourCC(*b".256"), FourCC(*b"zp00"))
                .as_deref(),
            Some(&b"PLUGIN_ART"[..])
        );

        session.act(Action::SelectTflPlugin(0x22cb_50e1));
        dialogs.frame(&session, &input);
        assert!(
            dialogs
                .res
                .tag(FourCC(*b".256"), FourCC(*b"zp00"))
                .is_none()
        );

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn set_metaserver_room_art_overrides_only_inrg_and_survives_sync_archive() {
        use mandrake_tag::tfl::GorTagHeader;

        let make_tag = |group: [u8; 4], id: [u8; 4], data: &[u8]| {
            (
                GorTagHeader {
                    name: String::new(),
                    name_bytes: [0; 32],
                    group: FourCC(group),
                    id: FourCC(id),
                    reserved: 0,
                    version: 1,
                    unknown_2c: 0,
                    flags: 0,
                    offset: 0,
                    size: data.len() as u32,
                    user_data: 0,
                },
                data.to_vec(),
            )
        };

        let archive_a = Arc::new(TagArchive::from_tfl_tags(
            "tfl-a",
            vec![
                make_tag(*b".256", *b"inrg", b"STOCK_INRG"),
                make_tag(*b".256", *b"megr", b"STOCK_MEGR"),
                make_tag(*b".256", *b"nepi", b"STOCK_NEPI"),
                make_tag(*b"bina", *b"medi", b"STOCK_MEDI"),
                make_tag(*b"bina", *b"ne#1", b"STOCK_NE#1"),
                make_tag(*b"bina", *b"nesp", b"STOCK_NESP"),
                make_tag(*b"stli", *b"inms", b"STOCK_INMS\0"),
                make_tag(*b"stli", *b"inmn", b"STOCK_INMN\0"),
            ],
        ));
        let archive_b = Arc::new(TagArchive::from_tfl_tags(
            "tfl-b",
            vec![
                make_tag(*b".256", *b"inrg", b"OTHER_INRG"),
                make_tag(*b"bina", *b"medi", b"OTHER_MEDI"),
            ],
        ));

        let mut dialogs = TflDialogs::with_shared_archive(Arc::clone(&archive_a));
        assert_eq!(
            dialogs
                .res
                .tag(FourCC(*b".256"), FourCC(*b"inrg"))
                .as_deref(),
            Some(&b"STOCK_INRG"[..])
        );

        dialogs.set_metaserver_room_art(Some(b"PLUGIN_INRG".to_vec()));
        assert_eq!(
            dialogs
                .res
                .tag(FourCC(*b".256"), FourCC(*b"inrg"))
                .as_deref(),
            Some(&b"PLUGIN_INRG"[..])
        );
        assert_eq!(
            dialogs
                .res
                .tag(FourCC(*b".256"), FourCC(*b"megr"))
                .as_deref(),
            Some(&b"STOCK_MEGR"[..])
        );
        assert_eq!(
            dialogs
                .res
                .tag(FourCC(*b".256"), FourCC(*b"nepi"))
                .as_deref(),
            Some(&b"STOCK_NEPI"[..])
        );
        assert_eq!(
            dialogs
                .res
                .tag(FourCC(*b"bina"), FourCC(*b"medi"))
                .as_deref(),
            Some(&b"STOCK_MEDI"[..])
        );
        assert_eq!(
            dialogs
                .res
                .tag(FourCC(*b"bina"), FourCC(*b"ne#1"))
                .as_deref(),
            Some(&b"STOCK_NE#1"[..])
        );
        assert_eq!(
            dialogs
                .res
                .tag(FourCC(*b"bina"), FourCC(*b"nesp"))
                .as_deref(),
            Some(&b"STOCK_NESP"[..])
        );
        assert_eq!(
            dialogs
                .res
                .tag(FourCC(*b"stli"), FourCC(*b"inms"))
                .as_deref(),
            Some(&b"STOCK_INMS\0"[..])
        );
        assert_eq!(
            dialogs
                .res
                .tag(FourCC(*b"stli"), FourCC(*b"inmn"))
                .as_deref(),
            Some(&b"STOCK_INMN\0"[..])
        );

        assert!(dialogs.sync_archive(&archive_b));
        assert_eq!(
            dialogs
                .res
                .tag(FourCC(*b".256"), FourCC(*b"inrg"))
                .as_deref(),
            Some(&b"PLUGIN_INRG"[..])
        );
        assert_eq!(
            dialogs
                .res
                .tag(FourCC(*b"bina"), FourCC(*b"medi"))
                .as_deref(),
            Some(&b"OTHER_MEDI"[..])
        );

        dialogs.set_metaserver_room_art(None);
        assert_eq!(
            dialogs
                .res
                .tag(FourCC(*b".256"), FourCC(*b"inrg"))
                .as_deref(),
            Some(&b"OTHER_INRG"[..])
        );
    }
}
