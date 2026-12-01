use crate::M3Sim;
use crate::commands::M3PlayerCommand;

pub const SITE_SNIF_TIMEOUT: u32 = 111;

pub const ACTION_ORBIT_LEFT: u16 = 0;
pub const ACTION_ORBIT_RIGHT: u16 = 1;
pub const ACTION_MOVE_FORWARD: u16 = 2;
pub const ACTION_MOVE_BACKWARD: u16 = 3;
pub const ACTION_TURN_LEFT: u16 = 4;
pub const ACTION_TURN_RIGHT: u16 = 5;
pub const ACTION_PAN_LEFT: u16 = 6;
pub const ACTION_PAN_RIGHT: u16 = 7;
pub const ACTION_ZOOM_IN: u16 = 8;
pub const ACTION_ZOOM_OUT: u16 = 9;
pub const ACTION_DESELECT: u16 = 10;
pub const ACTION_OVERHEAD_MAP: u16 = 0x1e;

const OBJ_FLAG_SELECTED: u32 = 0x1_0000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct M3InputAction {
    pub flags: [u32; 4],
    pub key: i16,
}

impl Default for M3InputAction {
    fn default() -> Self {
        Self {
            flags: [0; 4],
            key: -1,
        }
    }
}

impl M3InputAction {
    pub fn with_actions(actions: &[u16]) -> Self {
        let mut a = Self::default();
        for &f in actions {
            a.set_flag(f);
        }
        a
    }

    pub fn set_flag(&mut self, f: u16) {
        if let Some(w) = self.flags.get_mut(usize::from(f >> 5)) {
            *w |= 1 << (f & 31);
        }
    }

    pub fn flag(&self, f: u16) -> bool {
        self.flags
            .get(usize::from(f >> 5))
            .is_some_and(|w| w & (1 << (f & 31)) != 0)
    }

    pub fn has_action_flags(&self) -> bool {
        const WATCHED: [u16; 13] = [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 0x1e, 0x1f, 10];
        WATCHED.iter().any(|&f| self.flag(f)) || (self.key != -1 && !(0..=15).contains(&self.key))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum M3Sniffed {
    Passed,
    Matched,
    Cleared,
}

impl M3Sniffed {
    pub fn survives(self) -> bool {
        self != Self::Cleared
    }
}

impl M3Sim {
    pub fn sniffer_case(&self) -> Option<i16> {
        self.map_actions
            .sniffer
            .filter(|s| s.case != 0)
            .map(|s| s.case)
    }

    pub fn set_overhead_map_visible(&mut self, visible: bool) {
        self.map_actions.overhead_map_visible = visible;
    }

    pub fn set_selected_units(&mut self, selected_ids: &[i16]) {
        for m in &self.monsters {
            if m.identifier == 0 || m.object_index >= self.objects.len() {
                continue;
            }
            if selected_ids.contains(&m.identifier) {
                self.objects[m.object_index].flags |= OBJ_FLAG_SELECTED;
            } else {
                self.objects[m.object_index].flags &= !OBJ_FLAG_SELECTED;
            }
        }
    }

    pub fn handle_action_sniffing(&mut self, action: &M3InputAction) -> M3Sniffed {
        let Some(s) = self.map_actions.sniffer else {
            return M3Sniffed::Passed;
        };
        if !(0x32..=0x38).contains(&s.case) || !action.has_action_flags() {
            return M3Sniffed::Passed;
        }
        let own: &[u16] = match s.case {
            0x32 => &[ACTION_OVERHEAD_MAP],
            0x33 => &[ACTION_ORBIT_LEFT, ACTION_ORBIT_RIGHT],
            0x34 => &[ACTION_MOVE_FORWARD, ACTION_MOVE_BACKWARD],
            0x35 => &[ACTION_TURN_LEFT, ACTION_TURN_RIGHT],
            0x36 => &[ACTION_PAN_LEFT, ACTION_PAN_RIGHT],
            0x37 => &[ACTION_ZOOM_IN, ACTION_ZOOM_OUT],
            _ => &[ACTION_DESELECT],
        };
        if own.iter().any(|&f| action.flag(f)) {
            self.sniffer_matched();
            return M3Sniffed::Matched;
        }
        if (s.flags & 8) != 0 && (self.tick as i32) > s.deadline {
            self.sniffer_timeout();
        }
        M3Sniffed::Cleared
    }

    pub fn sniff_player_command(&mut self, cmd: &M3PlayerCommand) -> bool {
        let Some(s) = self.map_actions.sniffer else {
            return true;
        };
        if !(100..=0xa9).contains(&s.case) {
            return true;
        }
        let matched = match s.case {
            100 => matches!(cmd, M3PlayerCommand::Stop { .. }),
            101 => matches!(cmd, M3PlayerCommand::Scatter { .. }),
            102 => matches!(cmd, M3PlayerCommand::Retreat { .. }),
            103 => matches!(
                cmd,
                M3PlayerCommand::Special {
                    target_id: None,
                    target_pos: None,
                    ..
                }
            ),
            104 => matches!(cmd, M3PlayerCommand::Guard { .. }),
            105 => matches!(
                cmd,
                M3PlayerCommand::Move { .. } | M3PlayerCommand::Formation { .. }
            ),
            106 => matches!(
                cmd,
                M3PlayerCommand::Attack { .. }
                    | M3PlayerCommand::Special {
                        target_id: Some(_),
                        ..
                    }
            ),
            107 => matches!(
                cmd,
                M3PlayerCommand::AttackLocation { .. }
                    | M3PlayerCommand::Special {
                        target_pos: Some(_),
                        ..
                    }
            ),
            109 => matches!(
                cmd,
                M3PlayerCommand::Attack { .. }
                    | M3PlayerCommand::Special {
                        target_id: Some(_),
                        ..
                    }
                    | M3PlayerCommand::Move { .. }
                    | M3PlayerCommand::Formation { .. }
                    | M3PlayerCommand::Stop { .. }
            ),
            150 => matches!(
                cmd,
                M3PlayerCommand::Special {
                    unit_ids,
                    target_id: Some(tid),
                    ..
                } if unit_ids.len() == 1 && unit_ids[0] == *tid
            ),
            151 => matches!(
                cmd,
                M3PlayerCommand::Special {
                    unit_ids,
                    target_id: Some(tid),
                    ..
                } if !(unit_ids.len() == 1 && unit_ids[0] == *tid)
            ),
            152 => matches!(
                cmd,
                M3PlayerCommand::Special {
                    target_id: Some(_),
                    ..
                }
            ),
            160..=169 => {
                let expected = s.case - 160;
                matches!(
                    cmd,
                    M3PlayerCommand::Formation { formation, .. }
                        | M3PlayerCommand::Move { formation, .. }
                        if *formation == expected
                )
            }
            _ => false,
        };
        if matched {
            self.sniffer_matched();
            true
        } else {
            if (s.flags & 8) != 0 && (s.deadline == -1 || (self.tick as i32) > s.deadline) {
                self.sniffer_timeout();
            }
            false
        }
    }

    fn sniffer_matched(&mut self) {
        let Some(mut s) = self.map_actions.sniffer else {
            return;
        };
        if (s.flags & 4) == 0
            && let Some(idx) = self.map_actions.find_by_id(s.action_id)
        {
            self.map_actions
                .set_action_success(idx, self.tick as i32, &mut self.rng);
        }
        if (s.flags & 1) != 0 {
            self.map_actions.sniffer = None;
            return;
        }
        if (s.flags & 2) == 0 {
            s.flags &= !8;
        }
        s.flags |= 4;
        self.map_actions.sniffer = Some(s);
    }

    fn sniffer_timeout(&mut self) {
        let Some(mut s) = self.map_actions.sniffer else {
            return;
        };
        if let Some(idx) = self.map_actions.find_by_id(s.action_id) {
            self.map_actions
                .set_action_error(idx, self.tick as i32, &mut self.rng);
        }
        let extra = if s.range < 1 {
            0
        } else {
            self.rng.draw_scaled(SITE_SNIF_TIMEOUT, s.range)
        };
        s.deadline = (self.tick as i32).wrapping_add(s.delay).wrapping_add(extra);
        self.map_actions.sniffer = Some(s);
    }
}
