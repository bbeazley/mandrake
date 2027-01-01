use mandrake_common::FourCC;
use mandrake_common::plugin_registry::browser_url_for_missing_plugin;
use mandrake_session::net::{NetScreen, Plugin};
use mandrake_session::{Action, Screen, Text};
use mandrake_tag::Rect;

use super::{OpenScreen, ScreenFrame, lobby};
use crate::controls::mpll::MissingPluginRow;
use crate::core::{Dialog, DialogStack, Hit, dialog_flags};
use crate::resources::Resources;

pub const SRSW: FourCC = FourCC(*b"srsw");
const MPLL: FourCC = FourCC(*b"mpll");
const BUTT: FourCC = FourCC(*b"butt");
pub const OK: i16 = 1;
const SECOND_BUTTON: i16 = 2;
const LIST_SLOT: i16 = 3;
const TITLE: i16 = 4;
pub const LIST: i16 = 5;
pub const RELOAD: i16 = 6;
pub const FIND: i16 = 7;
pub const DOWNLOAD: i16 = FIND;
const LIST_HEIGHT: i32 = 0xcc;
const TITLE_DOWN: i32 = 8;
const RELOAD_RECT: Rect = Rect::new(0xfd, 0x1a, 0xfd + 0x16, 0x1a + 0x3c);
const FIND_RECT: Rect = Rect::new(0xfd, 0x62, 0xfd + 0x16, 0x62 + 0x58);
const TITLE_TEXT: &[u8] = b"Missing Plugins:";
const LIST_NAME: &[u8] = b"Plugins";
const RELOAD_NAME: &[u8] = b"Reload";
const FIND_NAME: &[u8] = b"Download";

fn until_nul(b: &[u8]) -> &[u8] {
    b.split(|&c| c == 0).next().unwrap_or_default()
}

pub fn rows_of(plugins: &[Plugin]) -> Vec<MissingPluginRow> {
    plugins
        .iter()
        .map(|p| MissingPluginRow::new(until_nul(&p.name), until_nul(&p.url), p.checksum))
        .collect()
}

pub enum MissingPluginDialogEvent {
    Ok,
    Reload,
    Download,
    OpenUrl(Text),
}

pub struct MissingPluginsDialog {
    rows: Vec<MissingPluginRow>,
}

impl MissingPluginsDialog {
    pub fn open(plugins: &[Plugin], res: &mut Resources, stack: &mut DialogStack) -> Option<Self> {
        let def = res.dialog(SRSW)?;
        let mut dialog = Dialog::new(&def, SRSW, dialog_flags::MODAL, res);
        dialog.set_default_item(OK);
        dialog.set_visible(SECOND_BUTTON, false);
        let slot = dialog.control(LIST_SLOT).map(|c| c.item.rect)?;
        dialog.set_visible(LIST_SLOT, false);
        let ok = dialog.control(OK).map(|c| c.item.rect)?;
        let rect = Rect::new(slot.top, slot.left, slot.top + LIST_HEIGHT, ok.right);
        dialog.add_control(MPLL, LIST, rect, LIST_NAME, res);
        if let Some(c) = dialog.control_mut(TITLE) {
            c.item.rect = Rect::new(
                c.item.rect.top + TITLE_DOWN,
                c.item.rect.left,
                c.item.rect.bottom + TITLE_DOWN,
                c.item.rect.right,
            );
        }
        if let Some((item, t)) = dialog.control_mut(TITLE).and_then(|c| c.static_text_mut()) {
            t.set_text(item, TITLE_TEXT);
        }
        dialog.add_control(BUTT, RELOAD, RELOAD_RECT, RELOAD_NAME, res);
        dialog.add_control(BUTT, FIND, FIND_RECT, FIND_NAME, res);
        let rows = rows_of(plugins);
        if let Some(list) = dialog.control_mut(LIST).and_then(|c| c.list_mut()) {
            list.set_missing_plugin_rows(rows.clone());
        }
        stack.push(dialog);
        Some(Self { rows })
    }

    pub fn sync_and_poll(
        &mut self,
        plugins: &[Plugin],
        stack: &mut DialogStack,
        hits: &[Hit],
    ) -> Vec<MissingPluginDialogEvent> {
        let mut events = Vec::new();
        let rows = rows_of(plugins);
        if rows != self.rows
            && let Some(c) = stack.find_mut(SRSW).and_then(|d| d.control_mut(LIST))
        {
            if let Some(list) = c.list_mut() {
                list.set_missing_plugin_rows(rows.clone());
            }
            c.item.dirty = true;
            self.rows = rows;
        }
        if let Some(idx) = stack
            .find_mut(SRSW)
            .and_then(|d| d.control_mut(LIST))
            .and_then(|c| c.list_mut())
            .and_then(|l| l.take_missing_plugin_url_click())
            && let Some(plugin) = plugins.get(idx)
        {
            let name = mandrake_common::mac_roman::decode(until_nul(&plugin.name));
            let url = mandrake_common::mac_roman::decode(until_nul(&plugin.url));
            if let Some(browser_url) = browser_url_for_missing_plugin(&name, &url) {
                events.push(MissingPluginDialogEvent::OpenUrl(Text(
                    browser_url.into_bytes(),
                )));
            }
        }
        for item in hits.iter().filter(|h| h.dialog == SRSW).map(|h| h.item) {
            match item {
                OK => events.push(MissingPluginDialogEvent::Ok),
                RELOAD => events.push(MissingPluginDialogEvent::Reload),
                FIND => events.push(MissingPluginDialogEvent::Download),
                _ => {}
            }
        }
        events
    }
}

pub fn open(
    screen: &NetScreen<'_>,
    res: &mut Resources,
    stack: &mut DialogStack,
) -> Option<Box<dyn OpenScreen>> {
    let NetScreen::MissingPlugins(lobby, plugins) = screen else {
        return None;
    };
    let under = lobby::open(&NetScreen::Lobby(*lobby), res, stack);
    let dialog = MissingPluginsDialog::open(plugins, res, stack)?;
    Some(Box::new(Open { under, dialog }))
}

struct Open {
    under: Option<Box<dyn OpenScreen>>,
    dialog: MissingPluginsDialog,
}

impl OpenScreen for Open {
    fn frame(&mut self, screen: &Screen<'_>, frame: &mut ScreenFrame<'_>) {
        let Screen::Net(NetScreen::MissingPlugins(lobby, plugins)) = screen else {
            return;
        };
        if let Some(under) = &mut self.under {
            under.frame(&Screen::Net(NetScreen::Lobby(*lobby)), frame);
        }
        for event in self.dialog.sync_and_poll(plugins, frame.stack, frame.hits) {
            match event {
                MissingPluginDialogEvent::Ok => frame.out.actions.push(Action::Ok),
                MissingPluginDialogEvent::Reload => frame.out.actions.push(Action::ReloadPlugins),
                MissingPluginDialogEvent::Download => {
                    frame.out.actions.push(Action::FindMissingPlugins);
                }
                MissingPluginDialogEvent::OpenUrl(url) => {
                    frame.out.actions.push(Action::OpenPluginUrl(url));
                }
            }
        }
    }
}
