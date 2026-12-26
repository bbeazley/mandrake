use mandrake_common::FourCC;
use mandrake_session::net::{JoinFailure, NetNotice, NetScreen};
use mandrake_session::{Action, Screen, Text};

use super::widgets::{open_okdi, open_progress_modal, update_progress_modal};
use super::*;
use crate::core::{DialogStack, format_one};
use crate::m3::modals::close_if_top;
use crate::m3::{DIBA, open_panel};
use crate::resources::Resources;
use crate::screens::{OpenScreen, ScreenFrame};

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum ModalKind {
    Joining,
    Error(Vec<u8>),
}

pub(super) struct JoinModalState {
    pub(super) modal: Option<ModalKind>,
    pub(super) dialog: Option<FourCC>,
    pub(super) text_id: i16,
    pub(super) bar_id: i16,
    pub(super) cancel_id: i16,
    pub(super) joining_since: Option<u64>,
}

impl JoinModalState {
    pub(super) const fn new() -> Self {
        Self {
            modal: None,
            dialog: None,
            text_id: PROG_TEXT,
            bar_id: PROG_BAR,
            cancel_id: PROG_CANCEL,
            joining_since: None,
        }
    }

    pub(super) fn close(&mut self, stack: &mut DialogStack) {
        if let Some(id) = self.dialog.take() {
            close_if_top(stack, id);
        }
        self.modal = None;
    }

    pub(super) fn sync(
        &mut self,
        net: &NetScreen<'_>,
        direct: bool,
        frame: &mut ScreenFrame<'_>,
    ) -> bool {
        let now = frame.input.now_ms;
        let joining_ms = match net {
            NetScreen::Joining(_) => now.saturating_sub(*self.joining_since.get_or_insert(now)),
            _ => {
                self.joining_since = None;
                0
            }
        };
        let wanted = if direct && matches!(net, NetScreen::Joining(_)) {
            Some(ModalKind::Joining)
        } else {
            failure_message(net, joining_ms, frame.res)
        };
        if wanted != self.modal {
            self.close(frame.stack);
            match &wanted {
                Some(ModalKind::Joining) => {
                    let msg = frame.res.string_line(STLI_INNS, INNS_ATTEMPTING).to_vec();
                    let msg = if msg.is_empty() {
                        b"Attempting to join game...".to_vec()
                    } else {
                        msg
                    };
                    if let Some((id, text_id, bar_id, cancel_id)) =
                        open_progress_modal(&msg, true, true, frame.res, frame.stack)
                    {
                        self.dialog = Some(id);
                        self.text_id = text_id;
                        self.bar_id = bar_id;
                        self.cancel_id = cancel_id;
                    }
                }
                Some(ModalKind::Error(msg)) => {
                    if let Some(id) = open_okdi(b"MULTIPLAY", msg, frame.res, frame.stack) {
                        self.dialog = Some(id);
                    }
                }
                None => {}
            }
            self.modal = wanted;
        }
        let Some(modal) = &self.modal else {
            return false;
        };
        let Some(dlg_id) = self.dialog else {
            return false;
        };
        match modal {
            ModalKind::Joining => {
                let frac = i16::try_from(joining_ms * 0x100 / JOIN_WAIT_MS)
                    .unwrap_or(0x100)
                    .min(0x100);
                update_progress_modal(
                    frame.stack,
                    dlg_id,
                    self.text_id,
                    self.bar_id,
                    None,
                    Some(frac),
                );
                if frame
                    .hits
                    .iter()
                    .any(|h| h.dialog == dlg_id && h.item == self.cancel_id)
                {
                    frame.out.actions.push(Action::Cancel);
                }
            }
            ModalKind::Error(_) => {
                let ok_item = if dlg_id == OKDI { OKDI_OK } else { PRDB_CANCEL };
                if frame
                    .hits
                    .iter()
                    .any(|h| h.dialog == dlg_id && h.item == ok_item)
                {
                    frame.out.actions.push(Action::Ok);
                }
            }
        }
        true
    }
}

pub(super) fn open_direct_joining(
    res: &mut Resources,
    stack: &mut DialogStack,
) -> Option<Box<dyn OpenScreen>> {
    if let Some(diba) = open_panel(DIBA, Some(BG_ART), 0, res) {
        stack.push(diba);
    }
    Some(Box::new(DirectJoiningScreen {
        modal: JoinModalState::new(),
    }))
}

pub(super) struct DirectJoiningScreen {
    pub(super) modal: JoinModalState,
}

impl OpenScreen for DirectJoiningScreen {
    fn frame(&mut self, screen: &Screen<'_>, frame: &mut ScreenFrame<'_>) {
        let Screen::Net(net) = screen else {
            return;
        };
        let _ = self.modal.sync(net, true, frame);
    }
}

pub(super) fn failure_message(
    screen: &NetScreen<'_>,
    joining_ms: u64,
    res: &mut Resources,
) -> Option<ModalKind> {
    match screen {
        NetScreen::Joining(_) => (joining_ms >= JOINING_BOX_MS).then_some(ModalKind::Joining),
        NetScreen::HostOrJoin(h) => h.host_failed.as_ref().map(|reason| {
            ModalKind::Error(format_one(
                res.string_line(STLI_INMN, INMN_CREATE_FAILED),
                &reason.0,
            ))
        }),
        NetScreen::JoinFailed(f) => Some(ModalKind::Error(match &f.reason {
            JoinFailure::Denied(reason) => reason.0.clone(),
            JoinFailure::TimedOut | JoinFailure::HostLost => {
                res.string_line(STLI_INNS, INNS_TIMED_OUT).to_vec()
            }
            JoinFailure::Cancelled => res.string_line(STLI_INNS, INNS_CANCELLED).to_vec(),
            JoinFailure::Unreachable(err) => format_one(
                res.string_line(STLI_INNS, INNS_UNABLE),
                err.to_string().as_bytes(),
            ),
            JoinFailure::InProgress => format_one(res.string_line(STLI_INNS, INNS_UNABLE), b"0"),
            JoinFailure::InvalidGame => f.text.0.clone(),
        })),
        _ => None,
    }
}

pub(super) fn open_notice(
    notice: NetNotice,
    res: &mut Resources,
    stack: &mut DialogStack,
) -> Option<Box<dyn OpenScreen>> {
    if let Some(diba) = open_panel(DIBA, Some(BG_ART), 0, res) {
        stack.push(diba);
    }
    let message = match notice {
        NetNotice::HostLost => {
            let line = res.string_line(STLI_INMN, INMN_HOST_LOST);
            if line.is_empty() {
                b"Myth has lost its connection to the person who hosted this game.".to_vec()
            } else {
                line.to_vec()
            }
        }
        NetNotice::LoadFailed => b"Failed to load map.".to_vec(),
    };
    let dialog_id = open_okdi(b"MULTIPLAY", &message, res, stack)?;
    Some(Box::new(NoticeScreen { dialog_id }))
}

pub(super) struct NoticeScreen {
    pub(super) dialog_id: FourCC,
}

impl OpenScreen for NoticeScreen {
    fn frame(&mut self, screen: &Screen<'_>, frame: &mut ScreenFrame<'_>) {
        if !matches!(screen, Screen::Net(NetScreen::Notice(_))) {
            return;
        }
        let ok_item = if self.dialog_id == OKDI {
            OKDI_OK
        } else {
            PRDB_CANCEL
        };
        if frame
            .hits
            .iter()
            .any(|h| h.dialog == self.dialog_id && h.item == ok_item)
        {
            frame.out.actions.push(Action::Ok);
        }
    }
}

pub(super) fn barrier_text(waiting: Option<&Text>, res: &mut Resources) -> Vec<u8> {
    match waiting {
        Some(name) => {
            let fmt = res.string_line(STLI_INMN, INMN_WAITING_FOR);
            if fmt.is_empty() {
                let mut msg = b"Waiting for ".to_vec();
                msg.extend_from_slice(&name.0);
                msg.extend_from_slice(b"...");
                msg
            } else {
                format_one(fmt, &name.0)
            }
        }
        None => {
            let line = res.string_line(STLI_INMN, INMN_WAITING_OTHERS);
            if line.is_empty() {
                b"Waiting for the other players...".to_vec()
            } else {
                line.to_vec()
            }
        }
    }
}

pub(super) fn open_end_barrier(
    screen: &NetScreen<'_>,
    res: &mut Resources,
    stack: &mut DialogStack,
) -> Option<Box<dyn OpenScreen>> {
    let NetScreen::EndBarrier { waiting } = *screen else {
        return None;
    };
    if let Some(diba) = open_panel(DIBA, Some(LOBBY_BG), 0, res) {
        stack.push(diba);
    }
    let msg = barrier_text(waiting, res);
    let (dialog_id, text_id, _bar_id, cancel_id) =
        open_progress_modal(&msg, false, true, res, stack)?;
    Some(Box::new(EndBarrierScreen {
        dialog_id,
        text_id,
        cancel_id,
        last_waiting: waiting.cloned(),
    }))
}

pub(super) struct EndBarrierScreen {
    pub(super) dialog_id: FourCC,
    pub(super) text_id: i16,
    pub(super) cancel_id: i16,
    pub(super) last_waiting: Option<Text>,
}

impl OpenScreen for EndBarrierScreen {
    fn frame(&mut self, screen: &Screen<'_>, frame: &mut ScreenFrame<'_>) {
        let Screen::Net(NetScreen::EndBarrier { waiting }) = *screen else {
            return;
        };
        if self.last_waiting.as_ref() != waiting {
            self.last_waiting = waiting.cloned();
            let msg = barrier_text(waiting, frame.res);
            update_progress_modal(
                frame.stack,
                self.dialog_id,
                self.text_id,
                PROG_BAR,
                Some(&msg),
                None,
            );
        }
        if frame
            .hits
            .iter()
            .any(|h| h.dialog == self.dialog_id && h.item == self.cancel_id)
        {
            frame.out.actions.push(Action::Cancel);
        }
    }
}
