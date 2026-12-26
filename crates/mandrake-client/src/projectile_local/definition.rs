use mandrake_common::FourCC;

pub(super) const FLAG_ONE_SHOT: u32 = 1;
pub(super) const FLAG_WIND: u32 = 2;
pub(super) const FLAG_GROUND: u32 = 4;
pub(super) const FLAG_LIFETIME: u32 = 8;
pub(super) const FLAG_DELETE_ON_WRAP: u32 = 0x10;
pub(super) const FLAG_NO_ANIMATION: u32 = 0x20;
pub(super) const FLAG_START_PERIOD: u32 = 0x40;
pub(super) const FLAG_ON_DURATION: u32 = 0x80;
pub(super) const FLAG_END_PERIOD: u32 = 0x100;
pub(super) const FLAG_START_OPACITY: u32 = 0x200;
pub(super) const FLAG_START_COUNT: u32 = 0x400;
pub(super) const FLAG_UPDATE_UNSEEN: u32 = 0x800;
pub(super) const FLAG_FOLLOW: u32 = 0x1000;
pub(super) const FLAG_END_OPACITY: u32 = 0x2000;
pub(super) const FLAG_END_COUNT: u32 = 0x4000;
pub(super) const FLAG_END_NONE: u32 = 0x8000;
pub(super) const FLAG_END_WHEN_EMPTY: u32 = 0x10000;
pub(super) const FLAG_START_SCALE_X: u32 = 0x20000;
pub(super) const FLAG_START_SCALE_Y: u32 = 0x40000;
pub(super) const FLAG_END_SCALE_X: u32 = 0x80000;
pub(super) const FLAG_END_SCALE_Y: u32 = 0x100000;
pub(super) const FLAG_EVEN_ANGLES: u32 = 0x200000;
pub(super) const FLAG_BELOW_GROUND: u32 = 0x400000;
pub(super) const FLAG_FIRST_FRAME: u32 = 0x800000;
pub(super) const FLAG_REFLECTED: u32 = 0x100_0000;
pub(super) const FLAG_MEDIA_SURFACE: u32 = 0x200_0000;
pub(super) const FLAG_TICK_BY_TICK: u32 = 0x400_0000;
pub(super) const FLAG_INHERIT_COLOR_TABLE: u32 = 0x0800_0000;

pub const FIRE_GROUPS: [FourCC; 2] = [FourCC(*b"smff"), FourCC(*b"fire")];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LocalPhysics {
    Drift(DriftPhysics),
    Orbit(OrbitPhysics),
    Wave(WavePhysics),
    Pull(PullPhysics),
    Converge(ConvergePhysics),
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ConvergePhysics {
    pub diverge: bool,
    pub spin: u16,
    pub spin_range: u16,
    pub elevation: u16,
    pub elevation_range: u16,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DriftPhysics {
    pub flags: u16,
    pub acceleration: [i32; 3],
    pub velocity: [i32; 3],
    pub velocity_range: [i32; 3],
    pub jitter: [i32; 3],
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct OrbitPhysics {
    pub spin_acceleration: u16,
    pub spin: u16,
    pub spin_range: u16,
    pub bob_height: i16,
    pub bob_rate: i32,
    pub radial_speed: i32,
    pub rise: i32,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct WavePhysics {
    pub random_phase: bool,
    pub spin: u16,
    pub spin_range: u16,
    pub rate: i32,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PullPhysics {
    pub on_ground: bool,
    pub speed_limit: i32,
    pub pull: i32,
    pub height: i16,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LocalDefinition {
    pub tag: FourCC,
    pub flags: u32,
    pub collection_reference: FourCC,
    pub sequence: u8,
    pub stain_sequence: i16,
    pub physics: Option<LocalPhysics>,
    pub scale: (i16, i16),
    pub speed: (i16, i16),
    pub count: (i16, i16),
    pub outward: (i32, i32),
    pub lifetime: (i32, i32),
    pub transfer: i16,
    pub height: i16,
    pub start_period: (i16, i16),
    pub end_period: (i16, i16),
    pub on_duration: (i32, i32),
    pub start_scale: [(i16, i16); 2],
    pub end_scale: [(i16, i16); 2],
    pub team_rule: u8,
}

impl LocalDefinition {
    pub fn parse(
        tag: FourCC,
        data: &[u8],
        phys: impl Fn(FourCC) -> Option<Vec<u8>>,
    ) -> Option<Self> {
        Self::parse_with_rules(tag, data, phys, Rules::Myth2)
    }

    pub fn parse_with_rules(
        tag: FourCC,
        data: &[u8],
        phys: impl Fn(FourCC) -> Option<Vec<u8>>,
        rules: Rules,
    ) -> Option<Self> {
        let w = |o: usize| Some(i16::from_be_bytes(data.get(o..o + 2)?.try_into().ok()?));
        let d = |o: usize| Some(i32::from_be_bytes(data.get(o..o + 4)?.try_into().ok()?));
        let id = |o: usize| Some(FourCC::new(data.get(o..o + 4)?.try_into().ok()?));
        let physics = if matches!(u32::from_be_bytes(id(8)?.0), 0 | 0xffff_ffff) {
            None
        } else {
            let p = phys(id(8)?)?;
            let pw = |o: usize| Some(i16::from_be_bytes(p.get(o..o + 2)?.try_into().ok()?));
            let pd = |o: usize| Some(i32::from_be_bytes(p.get(o..o + 4)?.try_into().ok()?));
            let triple = |o: usize| Some([pd(o)?, pd(o + 4)?, pd(o + 8)?]);
            let tfl = rules == Rules::Tfl;
            let flags = pd(4)? as u16;
            Some(match pw(0)? {
                0 => LocalPhysics::Drift(DriftPhysics {
                    flags,
                    acceleration: triple(8)?,
                    velocity: triple(0x14)?,
                    velocity_range: triple(0x20)?,
                    jitter: triple(0x2c)?,
                }),
                1 => LocalPhysics::Orbit(OrbitPhysics {
                    spin_acceleration: pw(8)? as u16,
                    spin: pw(0x0a)? as u16,
                    spin_range: pw(0x0c)? as u16,
                    bob_height: pw(0x0e)?,
                    bob_rate: pd(0x10)?,
                    radial_speed: pd(0x14)?,
                    rise: if tfl { 0 } else { pd(0x18)? },
                }),
                2 => LocalPhysics::Wave(WavePhysics {
                    random_phase: flags & 1 != 0,
                    spin: pw(8)? as u16,
                    spin_range: pw(0x0a)? as u16,
                    rate: pd(0x0c)?,
                }),
                3 => LocalPhysics::Pull(PullPhysics {
                    on_ground: flags & 1 != 0,
                    speed_limit: pd(8)?,
                    pull: pd(0x10)?,
                    height: pw(0x14)?,
                }),
                4 => LocalPhysics::Converge(ConvergePhysics {
                    diverge: flags & 1 != 0,
                    spin: pw(8)? as u16,
                    spin_range: pw(0x0a)? as u16,
                    elevation: pw(0x0c)? as u16,
                    elevation_range: pw(0x0e)? as u16,
                }),
                _ => return None,
            })
        };
        Some(Self {
            tag,
            flags: d(0)? as u32,
            collection_reference: id(4)?,
            sequence: w(0x0c)?.max(0) as u8,
            stain_sequence: w(0x0e)?,
            physics,
            scale: (w(0x10)?, w(0x12)?),
            speed: (w(0x14)?, w(0x16)?),
            count: (w(0x18)?, w(0x1a)?),
            outward: (d(0x1c)?, d(0x20)?),
            lifetime: (d(0x24)?, d(0x28)?),
            transfer: w(0x2c)?,
            height: w(0x2e)?,
            start_period: (w(0x30)?, w(0x32)?),
            end_period: (w(0x34)?, w(0x36)?),
            on_duration: (d(0x38)?, d(0x3c)?),
            start_scale: [(w(0x40)?, w(0x42)?), (w(0x44)?, w(0x46)?)],
            end_scale: [(w(0x48)?, w(0x4a)?), (w(0x4c)?, w(0x4e)?)],
            team_rule: *data.get(0x50)?,
        })
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct LocalSequence {
    pub frames: i16,
    pub ticks_per_frame: i16,
    pub key_frame: i16,
    pub loop_frame: i16,
    pub stored_view: bool,
    pub views: i16,
    pub permutations: i16,
    pub sounds: [bool; 3],
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Rules {
    #[default]
    Myth2,
    Tfl,
}
