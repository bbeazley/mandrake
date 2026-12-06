use mandrake_common::FourCC;
use mandrake_session::{Loading as LoadingData, Screen, SoundCue};

use super::{OpenScreen, ScreenFrame};
use crate::core::{Dialog, DialogStack, format_one};
use crate::resources::Resources;

pub const SOUND_FADE_TICKS: u16 = 60;
pub const PRDB: FourCC = FourCC(*b"prdb");
const BACKGROUND: FourCC = FourCC(*b"inbp");
const FLAGS: u16 = 0x58;
const STRINGS: FourCC = FourCC(*b"in05");
const TEXT_STRING: usize = 0;
pub const TEXT: i16 = 1;
pub const CANCEL: i16 = 2;
pub const BAR: i16 = 3;

fn format_name(format: &[u8], name: &[u8]) -> Vec<u8> {
    if name.is_empty() {
        return Vec::new();
    }
    format_one(format, name)
}

pub fn open(
    data: &LoadingData,
    res: &mut Resources,
    stack: &mut DialogStack,
) -> Option<Box<dyn OpenScreen>> {
    let mut screen = Loading {
        faded: false,
        shown: false,
        name: Vec::new(),
        fraction: -1,
    };
    screen.sync(data, res, stack);
    Some(Box::new(screen))
}

struct Loading {
    faded: bool,
    shown: bool,
    name: Vec<u8>,
    fraction: i16,
}

impl Loading {
    fn sync(&mut self, data: &LoadingData, res: &mut Resources, stack: &mut DialogStack) {
        if data.visible && !self.shown {
            let Some(def) = res.dialog(PRDB) else {
                return;
            };
            let format = res.string_line(STRINGS, TEXT_STRING).to_vec();
            let mut dialog = Dialog::new(&def, PRDB, FLAGS, res);
            dialog.set_static_text(TEXT, &format_name(&format, &data.name.0));
            dialog.set_background(res.art(BACKGROUND), 0);
            dialog.set_visible(CANCEL, false);
            if let Some((item, bar)) = dialog.control_mut(BAR).and_then(|c| c.progress_mut()) {
                bar.set_fraction(item, data.fraction);
            }
            stack.push(dialog);
            self.shown = true;
            self.name.clone_from(&data.name.0);
            self.fraction = data.fraction;
        } else if data.visible && self.shown {
            if let Some(dialog) = stack.find_mut(PRDB) {
                if self.name != data.name.0 {
                    let format = res.string_line(STRINGS, TEXT_STRING).to_vec();
                    dialog.set_static_text(TEXT, &format_name(&format, &data.name.0));
                    self.name.clone_from(&data.name.0);
                }
                if self.fraction != data.fraction {
                    self.fraction = data.fraction;
                    if let Some((item, bar)) =
                        dialog.control_mut(BAR).and_then(|c| c.progress_mut())
                    {
                        bar.set_fraction(item, data.fraction);
                    }
                }
            }
        } else if !data.visible && self.shown {
            stack.clear();
            self.shown = false;
            self.fraction = -1;
        }
    }
}

impl OpenScreen for Loading {
    fn frame(&mut self, screen: &Screen<'_>, frame: &mut ScreenFrame<'_>) {
        if !self.faded {
            self.faded = true;
            frame.out.sounds.push(SoundCue::FadeOut {
                ticks: SOUND_FADE_TICKS,
            });
        }
        if let Screen::Loading(data) = screen {
            self.sync(data, frame.res, frame.stack);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_level_name_and_empty_name() {
        assert_eq!(
            format_name(b"|bLoading \"%s\"|p", b"Mazzarin's Demise VI"),
            b"|bLoading \"Mazzarin's Demise VI\"|p"
        );
        assert!(format_name(b"|bLoading \"%s\"|p", b"").is_empty());
    }
}
