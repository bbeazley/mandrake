#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LocalRandom {
    pub seed: u32,
}

impl LocalRandom {
    pub fn new(seed: u32) -> Self {
        Self { seed }
    }

    pub fn next_u16(&mut self) -> u16 {
        self.seed = self.seed.wrapping_mul(0x19660d).wrapping_add(0x3c6e_f35f);
        (self.seed >> 16) as u16
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct WorldPoint {
    pub x: i32,
    pub y: i32,
    pub z: i32,
}

impl WorldPoint {
    pub const fn new(x: i32, y: i32, z: i32) -> Self {
        Self { x, y, z }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ChannelObject {
    pub index: i32,
    pub identifier: i16,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ObjectPlace {
    At(WorldPoint, [i16; 3]),
    Deleted,
    Unknown,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn local_random_lcg_sequence() {
        let mut r = LocalRandom::new(0);
        assert_eq!(r.next_u16(), 0x3c6e);
        assert_eq!(r.seed, 0x3c6e_f35f);
    }

    #[test]
    fn world_point_const_new() {
        const P: WorldPoint = WorldPoint::new(1, -2, 3);
        assert_eq!((P.x, P.y, P.z), (1, -2, 3));
        assert_eq!(WorldPoint::default(), WorldPoint::new(0, 0, 0));
    }
}
