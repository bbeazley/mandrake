pub const LEFT_HELD: u32 = 0x22;
pub const LEFT_PRESSED: u32 = 0x23;
pub const LEFT_DOUBLE: u32 = 0x24;
pub const RIGHT_HELD: u32 = 0x25;
pub const RIGHT_PRESSED: u32 = 0x26;
pub const RIGHT_DOUBLE: u32 = 0x27;
pub const ALT: u32 = 0x28;
pub const OPTION: u32 = 0x29;
pub const CONTROL: u32 = 0x2a;
pub const SHIFT: u32 = 0x2b;
pub const CLEAR_SELECTION: u32 = 0x0a;

pub const ATTACK_GROUND_HELD: u32 = 0x13;
pub const ATTACK_GROUND_PRESSED: u32 = 0x2e;

pub const GESTURE_DRAG_TARGET: i32 = 4;
pub const DRAG_GROUND: i32 = 8;
pub const SLOW_PRESS_TICKS: i32 = 15;
pub const FAR_DRAG: i32 = 450;
pub const MOVING_SPEED: i32 = 4;
pub const REST_TICKS: i16 = 1;
pub const SELECTION_LIMIT: usize = 0x7e;
const DOUBLE_CLICK_COUNTER: core::ops::RangeInclusive<i16> = 6..=14;
pub const DOUBLE_CLICK_DISTANCE: i32 = 7;
pub const DOUBLE_CLICK_TICKS: i32 = 9;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ActionFlags(u64);

impl ActionFlags {
    pub fn bits(self) -> u64 {
        self.0
    }

    pub fn test(self, flag: u32) -> bool {
        self.0 & (1 << flag) != 0
    }

    pub fn set(&mut self, flag: u32) {
        self.0 |= 1 << flag;
    }

    pub fn clear(&mut self, flag: u32) {
        self.0 &= !(1 << flag);
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct InputAction {
    pub time: i32,
    pub elapsed: i16,
    pub cursor: (i16, i16),
    pub flags: ActionFlags,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PollState {
    pub cursor: (i16, i16),
    pub left: bool,
    pub right: bool,
    pub alt: bool,
    pub option: bool,
    pub control: bool,
    pub shift: bool,
    pub clear_selection: bool,
    pub attack_ground: bool,
}

#[derive(Clone, Copy, Debug)]
struct EdgeRule {
    double_click: bool,
    source: u32,
    target: u32,
    counter: i16,
}

#[derive(Clone, Debug)]
pub struct ActionBuilder {
    time: i32,
    previous_time: Option<i32>,
    rules: [EdgeRule; 6],
}

impl Default for ActionBuilder {
    fn default() -> Self {
        let rule = |double_click, source, target| EdgeRule {
            double_click,
            source,
            target,
            counter: 0,
        };
        Self {
            time: 0,
            previous_time: None,
            rules: [
                rule(true, LEFT_HELD, LEFT_DOUBLE),
                rule(true, RIGHT_HELD, RIGHT_DOUBLE),
                rule(false, LEFT_HELD, LEFT_PRESSED),
                rule(false, RIGHT_HELD, RIGHT_PRESSED),
                rule(false, CLEAR_SELECTION, CLEAR_SELECTION),
                rule(false, ATTACK_GROUND_HELD, ATTACK_GROUND_PRESSED),
            ],
        }
    }
}

impl ActionBuilder {
    pub fn poll(&mut self, state: PollState) -> InputAction {
        let mut flags = ActionFlags::default();
        for (held, flag) in [
            (state.left, LEFT_HELD),
            (state.right, RIGHT_HELD),
            (state.alt, ALT),
            (state.option, OPTION),
            (state.control, CONTROL),
            (state.shift, SHIFT),
            (state.clear_selection, CLEAR_SELECTION),
            (state.attack_ground, ATTACK_GROUND_HELD),
        ] {
            if held {
                flags.set(flag);
            }
        }
        let elapsed = self
            .previous_time
            .map_or(0, |p| (self.time - p).clamp(0, 1)) as i16;
        self.previous_time = Some(self.time);
        let mut action = InputAction {
            time: self.time,
            elapsed,
            cursor: state.cursor,
            flags,
        };
        self.preprocess(&mut action);
        self.time += 1;
        action
    }

    fn preprocess(&mut self, action: &mut InputAction) {
        for rule in &mut self.rules {
            if action.flags.test(rule.source) {
                if rule.double_click {
                    if DOUBLE_CLICK_COUNTER.contains(&rule.counter) {
                        action.flags.set(rule.target);
                    }
                } else if rule.counter == 15 {
                    action.flags.clear(rule.target);
                } else {
                    action.flags.set(rule.target);
                }
                rule.counter = 15;
            } else if rule.counter > 0 {
                rule.counter -= action.elapsed;
            }
        }
    }
}
