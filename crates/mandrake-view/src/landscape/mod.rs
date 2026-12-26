mod grid;
mod raster;
#[cfg(test)]
mod tests;
mod texels;

pub use grid::{
    OverlayDiffScratch, OverlayGrid, changed_overlay_rects, changed_overlay_rects_into,
};
pub use texels::{LandscapeTexels, StainBitmap};

pub const WORLD_UNITS_PER_PIXEL_SHIFT: u32 = 6;
pub(super) const SUBMESH_PIXELS: u32 = 256;

pub const DARKEN_FLOOR: i32 = 0x40;
pub const MYTH2_FOOTSTEP_SHADE: u8 = 0x50;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OverlayMode {
    Darken,
    Lighten,
    Min,
}

impl OverlayMode {
    pub fn from_descriptor_flags(flags: u32) -> Self {
        if flags & 1 != 0 {
            Self::Lighten
        } else {
            Self::Darken
        }
    }

    pub(super) fn drawn_last(self) -> bool {
        self == Self::Lighten
    }
}

#[derive(Clone, Copy, Debug)]
pub struct ShadeOverlay<'a> {
    pub x: i32,
    pub y: i32,
    pub pixels: &'a [u8],
    pub width: i16,
    pub height: i16,
    pub row_bytes: i16,
    pub intensity: u16,
    pub mode: OverlayMode,
}

impl PartialEq for ShadeOverlay<'_> {
    fn eq(&self, other: &Self) -> bool {
        self.x == other.x
            && self.y == other.y
            && self.intensity == other.intensity
            && self.width == other.width
            && self.height == other.height
            && self.row_bytes == other.row_bytes
            && self.mode == other.mode
            && self.pixels.len() == other.pixels.len()
            && (self.pixels.as_ptr() == other.pixels.as_ptr() || self.pixels == other.pixels)
    }
}

impl Eq for ShadeOverlay<'_> {}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PixelRect {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

impl PixelRect {
    #[cfg(test)]
    pub(super) fn contains(&self, x: i32, y: i32) -> bool {
        x >= self.x as i32
            && y >= self.y as i32
            && x < (self.x + self.width) as i32
            && y < (self.y + self.height) as i32
    }

    pub(super) fn intersects(&self, o: &PixelRect) -> bool {
        self.x < o.x + o.width
            && o.x < self.x + self.width
            && self.y < o.y + o.height
            && o.y < self.y + self.height
    }
}

impl ShadeOverlay<'_> {
    pub fn pixel_rect(&self, map_w: u32, map_h: u32) -> Option<PixelRect> {
        let x0 = self.x >> WORLD_UNITS_PER_PIXEL_SHIFT;
        let y0 = self.y >> WORLD_UNITS_PER_PIXEL_SHIFT;
        let x1 = (x0 + i32::from(self.width)).min(map_w as i32);
        let y1 = (y0 + i32::from(self.height)).min(map_h as i32);
        let (x0, y0) = (x0.max(0), y0.max(0));
        (x1 > x0 && y1 > y0).then(|| PixelRect {
            x: x0 as u32,
            y: y0 as u32,
            width: (x1 - x0) as u32,
            height: (y1 - y0) as u32,
        })
    }
}

pub fn map_overlay_intensity(
    height: i32,
    light: bool,
    transfer_mode: i8,
    transfer_phase: i16,
) -> Option<(u16, i32)> {
    map_overlay_intensity_of(0xffff, height, light, transfer_mode, transfer_phase)
}

pub fn map_overlay_intensity_of(
    opacity: u16,
    height: i32,
    light: bool,
    transfer_mode: i8,
    transfer_phase: i16,
) -> Option<(u16, i32)> {
    let caller = i32::from(opacity);
    let (base, shift) = if height > 0 {
        let h = height << 16;
        let (fade, shift) = if light {
            let h = if h < 0 { h + 0x3ff } else { h };
            (h >> 10, 0)
        } else {
            let fade = ((i64::from(h) * 0x2aaa_aaab) >> 32) as i32;
            let fade = (fade >> 9) - (h >> 31);
            (fade, ((fade * 3) << 9) >> 16)
        };
        ((0x10000 - fade).min(0xffff), shift)
    } else if height < 0 {
        let h = (-height) << 16;
        if h <= 0x1ff {
            (0xffff, 0)
        } else {
            let h = if h < 0 { h + 0x1ff } else { h };
            (0x10000 - (h >> 9), 0)
        }
    } else {
        (0xffff, 0)
    };
    let mut intensity = (((caller >> 8) & 0xff) * base) >> 8;
    if intensity <= 0 {
        return None;
    }
    let phase = i32::from(transfer_phase);
    let hi = (intensity as u16 >> 8) as i32;
    intensity = match transfer_mode {
        1 => hi * ((!phase) >> 8),
        2 => hi * (phase >> 8),
        5 => hi * (0xff - ((0xffff - (phase >> 1)) >> 8)),
        6 => hi * (0xff - (((phase >> 1) + 0x7fff) >> 8)),
        _ => intensity,
    };
    Some((intensity as u16, shift))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TflShadowPlace {
    pub above_ground: i16,
    pub drawn_height: i32,
    pub in_water_top: Option<i32>,
    pub transfer: (u8, u16),
}

pub fn tfl_shadow_intensity(place: &TflShadowPlace) -> Option<u16> {
    let fade = match place.in_water_top {
        Some(top) if top <= 0 => return None,
        Some(_) if (place.drawn_height as i16) < 0 => {
            (i32::from(place.drawn_height as i16) + 0x200) << 7
        }
        Some(_) => (0x800 - i32::from(place.above_ground.max(0))) << 5,
        None => (0x800 - i32::from(place.above_ground)) << 5,
    };
    let intensity = if fade >= 0x10000 {
        0xffff
    } else if fade <= 0 {
        return None;
    } else {
        fade
    };
    let (mode, ratio) = place.transfer;
    let ratio = u32::from(ratio);
    let scaled = |r: u32| (((r as i32) >> 8).wrapping_mul(intensity >> 8)) as u16;
    Some(match mode {
        1 => scaled(!ratio),
        2 => scaled(ratio),
        _ => intensity as u16,
    })
}
