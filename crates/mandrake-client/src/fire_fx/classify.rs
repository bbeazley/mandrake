use crate::lighting::projectiles::{GlowMode, ProjectileLightingConfig};
use mandrake_common::FourCC;
use mandrake_tag::LandscapeShading;
use mandrake_tag::tfl::Game;
use mandrake_view::billboard::{
    BILLBOARD_FLAG_FIRE_CONTRAIL, BILLBOARD_FLAG_FIRE_EXPLOSION, BILLBOARD_FLAG_FIRE_FLAME,
    BILLBOARD_FLAG_FIRE_SMOKE, BILLBOARD_FLAG_LIGHTNING_GLOW, BILLBOARD_FLAG_MAGIC_GLOW,
};

const DWARF_EXPLOSION_MIN_SCALE: i32 = 180;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum FireKind {
    None,
    Flame,
    Contrail,
    Explosion,
    Smoke,
    MagicGlow,
    LightningGlow,
}

impl FireKind {
    pub(crate) fn billboard_flag(self) -> u32 {
        match self {
            Self::None => 0,
            Self::Flame => BILLBOARD_FLAG_FIRE_FLAME,
            Self::Contrail => BILLBOARD_FLAG_FIRE_CONTRAIL,
            Self::Explosion => BILLBOARD_FLAG_FIRE_EXPLOSION,
            Self::Smoke => BILLBOARD_FLAG_FIRE_SMOKE,
            Self::MagicGlow => BILLBOARD_FLAG_MAGIC_GLOW,
            Self::LightningGlow => BILLBOARD_FLAG_LIGHTNING_GLOW,
        }
    }
}

pub(crate) fn lightning_glow_flag(definition: FourCC, config: &ProjectileLightingConfig) -> u32 {
    match config.resolve_lightning_glow(Game::Myth2, definition) {
        GlowMode::None => 0,
        GlowMode::Fire => BILLBOARD_FLAG_FIRE_EXPLOSION,
        GlowMode::Magic => BILLBOARD_FLAG_MAGIC_GLOW,
        GlowMode::Lightning => BILLBOARD_FLAG_LIGHTNING_GLOW,
    }
}

pub(crate) fn is_fiery_explosion(definition: FourCC, damage_type: i16) -> bool {
    match damage_type {
        9 => true,
        0 => !matches!(
            &definition.0,
            b"wiex"
                | b"wipp"
                | b"deex"
                | b"10dd"
                | b"10wd"
                | b"10ww"
                | b"25st"
                | b"23st"
                | b"shrv"
                | b"shdu"
                | b"shdr"
                | b"mylf"
                | b"mysv"
        ),
        _ => false,
    }
}

pub(super) fn is_continuous_fire_source(tag: FourCC, sequence: u8) -> bool {
    match &tag.0 {
        b"fire" | b"11cf" => sequence == 0,
        b"mafi" | b"labu" => true,
        _ => false,
    }
}

pub(crate) fn classify_local_surface(
    collection_reference: FourCC,
    sequence: u8,
    is_lighten: bool,
) -> FireKind {
    match &collection_reference.0 {
        b"inme" | b"effe" | b"07wm" | b"16gs" if matches!(sequence, 11 | 12) => FireKind::Smoke,
        b"dwnt" if sequence == 26 => FireKind::Smoke,
        b"dwar" if sequence == 28 => FireKind::Smoke,
        b"dwmo" if sequence == 24 => FireKind::Smoke,
        b"ligh" if sequence == 4 => FireKind::Smoke,
        b"fire" | b"11cf" if sequence == 0 => FireKind::Flame,
        b"mafi" | b"labu" => FireKind::Flame,
        b"dwnt" | b"dwar" if matches!(sequence, 24 | 29) => FireKind::Explosion,
        b"dwmo" if sequence == 23 => FireKind::Explosion,
        b"maud" if sequence == 10 => FireKind::Explosion,
        b"maud" if matches!(sequence, 24 | 26) => FireKind::Flame,
        b"albo" if matches!(sequence, 0..=2) => FireKind::MagicGlow,
        b"shad" | b"Shad" if matches!(sequence, 12 | 13) => FireKind::MagicGlow,
        b"sorc" if matches!(sequence, 10 | 12) => FireKind::MagicGlow,
        b"ligh" | b"13mw" if sequence == 3 => FireKind::LightningGlow,
        _ if is_lighten => FireKind::Contrail,
        _ => FireKind::None,
    }
}

pub(crate) fn classify_drawn_object(
    collection: FourCC,
    sequence: u8,
    scale: i32,
    is_monster: bool,
    is_lighten: bool,
) -> FireKind {
    if is_monster {
        return FireKind::None;
    }
    match &collection.0 {
        b"inme" | b"effe" | b"07wm" | b"16gs" if matches!(sequence, 11 | 12) => FireKind::Smoke,
        b"dwm2" if matches!(sequence, 26 | 28) => FireKind::Smoke,
        b"dwmo" if sequence == 24 => FireKind::Smoke,
        b"ligh" if sequence == 4 => FireKind::Smoke,
        b"fire" | b"11cf" if sequence == 0 => FireKind::Flame,
        b"mafi" | b"labu" => FireKind::Flame,
        b"dwm2" if sequence == 24 && scale >= DWARF_EXPLOSION_MIN_SCALE => FireKind::Explosion,
        b"dwm2" if sequence == 24 => FireKind::Contrail,
        b"dwm2" if sequence == 29 => FireKind::Explosion,
        b"dwmo" if sequence == 23 => FireKind::Explosion,
        b"ma02" if matches!(sequence, 10 | 11) => FireKind::Explosion,
        b"ma02" if matches!(sequence, 23 | 26) => FireKind::Flame,
        b"albo" if matches!(sequence, 0..=2) => FireKind::MagicGlow,
        b"shad" | b"Shad" if matches!(sequence, 12 | 13) => FireKind::MagicGlow,
        b"sorc" if matches!(sequence, 10 | 12) => FireKind::MagicGlow,
        b"ligh" | b"13mw" if sequence == 3 => FireKind::LightningGlow,
        _ if is_lighten => FireKind::Contrail,
        _ => FireKind::None,
    }
}

pub(crate) fn classify_drawn_object_with_config(
    collection: FourCC,
    sequence: u8,
    scale: i32,
    is_monster: bool,
    is_lighten: bool,
    proj_def: Option<FourCC>,
    config: &ProjectileLightingConfig,
) -> FireKind {
    if is_monster {
        return FireKind::None;
    }
    let heuristic = classify_drawn_object(collection, sequence, scale, false, is_lighten);
    let Some(tag) = proj_def else {
        return heuristic;
    };
    match config.resolve_projectile_glow(Game::Myth2, tag) {
        None => heuristic,
        Some(GlowMode::None) => FireKind::None,
        Some(GlowMode::Magic) => FireKind::MagicGlow,
        Some(GlowMode::Lightning) => FireKind::LightningGlow,
        Some(GlowMode::Fire) => match heuristic {
            FireKind::Flame | FireKind::Explosion | FireKind::Contrail | FireKind::Smoke => {
                heuristic
            }
            FireKind::None | FireKind::MagicGlow | FireKind::LightningGlow => FireKind::Explosion,
        },
    }
}

pub(crate) fn classify_scenery(scen_tag: Option<FourCC>, is_lighten: bool) -> FireKind {
    if is_lighten {
        return FireKind::Flame;
    }
    if let Some(tag) = scen_tag
        && matches!(&tag.0, b"17ca" | b"20ca" | b"tito" | b"tofn" | b"cast")
    {
        return FireKind::Flame;
    }
    FireKind::None
}

fn splitmix64(state: &mut u64) -> u64 {
    *state = state.wrapping_add(0x9E37_79B9_7F4A_7C15);
    let mut z = *state;
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

pub(super) fn rand_unit(state: &mut u64) -> f32 {
    ((splitmix64(state) >> 40) as f32) * (1.0 / 16_777_216.0)
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct FireLightEnvironment {
    pub(crate) darkness: f32,
    pub(crate) intensity_scale: f32,
}

impl Default for FireLightEnvironment {
    fn default() -> Self {
        Self {
            darkness: 0.0,
            intensity_scale: 1.0,
        }
    }
}

pub(crate) fn lerp_f32(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

pub(crate) fn smoothstep_f32(edge0: f32, edge1: f32, x: f32) -> f32 {
    let t = ((x - edge0) / (edge1 - edge0).max(1e-6)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

pub(crate) fn hash_f32(seed: u32) -> f32 {
    let mut x = seed.wrapping_mul(0x9e37_79b9) ^ 0x85eb_ca6b;
    x ^= x >> 16;
    x = x.wrapping_mul(0x7feb_352d);
    x ^= x >> 15;
    x = x.wrapping_mul(0x846c_a68b);
    x ^= x >> 16;
    (x & 0x00ff_ffff) as f32 / 16_777_216.0
}

pub(crate) fn dot3(a: [f32; 3], b: [f32; 3]) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

pub(crate) fn sub3(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

pub(crate) fn add3(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}

pub(crate) fn scale3(v: [f32; 3], s: f32) -> [f32; 3] {
    [v[0] * s, v[1] * s, v[2] * s]
}

pub(crate) fn lerp3(a: [f32; 3], b: [f32; 3], t: f32) -> [f32; 3] {
    [
        lerp_f32(a[0], b[0], t),
        lerp_f32(a[1], b[1], t),
        lerp_f32(a[2], b[2], t),
    ]
}

pub(crate) fn len3(v: [f32; 3]) -> f32 {
    dot3(v, v).sqrt()
}

pub(crate) fn normalize3(v: [f32; 3], fallback: [f32; 3]) -> [f32; 3] {
    let len_sq = dot3(v, v);
    if len_sq > 1e-6 {
        let inv = len_sq.sqrt().recip();
        scale3(v, inv)
    } else {
        fallback
    }
}

pub(crate) fn baked_map_darkness(shading: &LandscapeShading) -> f32 {
    if shading.transition == 0 {
        return 0.0;
    }
    let transition = (shading.transition as f32 / 65536.0) * 255.0;
    let dark_weight = (f32::from(shading.dark_weight) / 256.0).clamp(0.0, 1.0);
    let light_weight = (f32::from(shading.light_weight) / 256.0).clamp(0.0, 1.0);
    let dark_luma = (f32::from(shading.dark_color[0]) * 0.299
        + f32::from(shading.dark_color[1]) * 0.587
        + f32::from(shading.dark_color[2]) * 0.114)
        / 65535.0;
    let light_luma = (f32::from(shading.light_color[0]) * 0.299
        + f32::from(shading.light_color[1]) * 0.587
        + f32::from(shading.light_color[2]) * 0.114)
        / 65535.0;

    let sample_ratio = |level: f32| -> f32 {
        if level <= transition {
            let t = if transition <= 0.0 {
                0.0
            } else {
                (dark_weight * (transition - level) / transition).clamp(0.0, 1.0)
            };
            (1.0 - t) + 2.0 * t * dark_luma
        } else {
            let denom = (255.0 - transition).max(1.0);
            let t = (light_weight * (level - transition) / denom).clamp(0.0, 1.0);
            (1.0 - t) + 2.0 * t * light_luma
        }
    };

    let avg_ratio = 0.5 * (sample_ratio(240.0) + sample_ratio(255.0));
    ((0.94 - avg_ratio) / 0.54).clamp(0.0, 1.0)
}

impl FireLightEnvironment {
    #[cfg(test)]
    pub(crate) fn from_scene(
        lighting: Option<([f32; 3], bool, f32)>,
        landscape_shading: &LandscapeShading,
    ) -> Self {
        Self::from_scene_blended(
            lighting.map(|(tint, enabled, intensity)| {
                (tint, if enabled { 1.0 } else { 0.0 }, intensity)
            }),
            landscape_shading,
        )
    }

    pub(crate) fn from_scene_blended(
        lighting: Option<([f32; 3], f32, f32)>,
        landscape_shading: &LandscapeShading,
    ) -> Self {
        let (lighting_darkness, intensity_scale) = match lighting {
            Some((ambient_tint, blend, light_intensity)) if blend > 0.0 => {
                let blend = blend.clamp(0.0, 1.0);
                let eff_ambient = lerp3([1.0, 1.0, 1.0], ambient_tint, blend);
                let amb_luma =
                    (eff_ambient[0] * 0.299 + eff_ambient[1] * 0.587 + eff_ambient[2] * 0.114)
                        .clamp(0.0, 1.0);
                let l_dark = ((0.96 - amb_luma) / 0.60).clamp(0.0, 1.0);
                let night_i_scale = if light_intensity <= 0.0 {
                    0.0
                } else {
                    let norm = (light_intensity / 0.70).clamp(0.0, 2.0);
                    (0.45 + 0.55 * norm).clamp(0.70, 1.60)
                };
                let i_scale = lerp_f32(1.0, night_i_scale, blend);
                (l_dark, i_scale)
            }
            _ => (0.0, 1.0),
        };
        let baked_darkness = baked_map_darkness(landscape_shading);
        let darkness = (1.0 - (1.0 - lighting_darkness) * (1.0 - baked_darkness)).clamp(0.0, 1.0);
        Self {
            darkness,
            intensity_scale,
        }
    }
}

pub(super) fn spatial_hash(x: f32, z: f32, salt: f32) -> f32 {
    let v = (x * 12.9898 + z * 78.233 + salt * 37.719).sin() * 43_758.547;
    v - v.floor()
}

pub(crate) fn flicker_factor(time: f32, phase: f32, amplitude: f32) -> f32 {
    let wave = 0.52 * (time * 7.8 + phase).sin()
        + 0.31 * (time * 17.3 + phase * 2.3).sin()
        + 0.17 * (time * 31.1 + phase * 4.1).sin();
    1.0 + amplitude * wave
}

pub(super) fn ember_hdr_color(tint: [f32; 3], gain: f32) -> [f32; 3] {
    let peak = tint[0].max(tint[1]).max(tint[2]).max(1.0e-4);
    [
        (tint[0] / peak).powf(1.7) * gain,
        (tint[1] / peak).powf(1.7) * gain,
        (tint[2] / peak).powf(1.7) * gain,
    ]
}
