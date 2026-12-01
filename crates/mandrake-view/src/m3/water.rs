use mandrake_tag::m3::TxstTag;

use super::skinning::{be_i16, be_u16};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct M3WaterLayerParams {
    pub seed: f32,
    pub wobble_amp: f32,
    pub wobble_speed: f32,
    pub scale_u: f32,
    pub scale_v: f32,
    pub scroll_u_speed: f32,
    pub scroll_v_speed: f32,
}
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct M3WaterParams {
    pub min_alpha: f32,
    pub max_alpha: f32,
    pub max_depth_cells: f32,
    pub spec_min: f32,
    pub spec_max: f32,
    pub layers: [M3WaterLayerParams; 4],
}

impl Default for M3WaterParams {
    fn default() -> Self {
        let layer = |seed: f32| M3WaterLayerParams {
            seed,
            wobble_amp: 0.0,
            wobble_speed: 0.0,
            scale_u: 0.1,
            scale_v: 0.1,
            scroll_u_speed: 0.0,
            scroll_v_speed: 0.0,
        };
        Self {
            min_alpha: 0.2,
            max_alpha: 0.8,
            max_depth_cells: 4.0,
            spec_min: 0.5,
            spec_max: 1.0,
            layers: [layer(19.0), layer(72.0), layer(31.0), layer(45.0)],
        }
    }
}

impl M3WaterParams {
    pub fn from_medi_bytes(raw: &[u8]) -> Option<Self> {
        if raw.len() < 0xb6 {
            return None;
        }
        let min_alpha = f32::from(be_i16(raw, 0x7a)?) / 256.0;
        let max_alpha = f32::from(be_i16(raw, 0x7c)?) / 256.0;
        let max_depth_cells = f32::from(be_i16(raw, 0x7e)?) / 256.0;
        let spec_min = f32::from(be_u16(raw, 0x80)?) / 65536.0;
        let spec_max = f32::from(be_u16(raw, 0x82)?) / 65536.0;

        let parse_layer = |off: usize, seed: f32| -> Option<M3WaterLayerParams> {
            let w0 = f32::from(be_i16(raw, off)?);
            let w1 = f32::from(be_i16(raw, off + 2)?);
            let scale_u = f32::from(be_i16(raw, off + 4)?) / 256.0;
            let scale_v = f32::from(be_i16(raw, off + 6)?) / 256.0;
            let w4 = f32::from(be_i16(raw, off + 8)?) / 256.0;
            let w5 = f32::from(be_i16(raw, off + 10)?) / 256.0;
            Some(M3WaterLayerParams {
                seed,
                wobble_amp: (w0 / 512.0) * scale_u,
                wobble_speed: w1 * 2.0,
                scale_u,
                scale_v,
                scroll_u_speed: w4 * scale_u,
                scroll_v_speed: w5 * scale_v,
            })
        };

        Some(Self {
            min_alpha,
            max_alpha,
            max_depth_cells,
            spec_min,
            spec_max,
            layers: [
                parse_layer(0x86, 19.0)?,
                parse_layer(0x92, 72.0)?,
                parse_layer(0x9e, 31.0)?,
                parse_layer(0xaa, 45.0)?,
            ],
        })
    }
}

#[derive(Clone, Debug)]
pub struct M3WaterTexture {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

pub fn extract_m3_water_textures(txst: &TxstTag) -> [Option<M3WaterTexture>; 4] {
    let mut base: [Option<M3WaterTexture>; 2] = [None, None];
    let mut spec: [Option<M3WaterTexture>; 2] = [None, None];
    let mut base_n = 0usize;
    let mut spec_n = 0usize;

    for stack in &txst.stacks {
        for tex in &stack.textures {
            let hi = tex.format.to_raw() >> 8;
            if hi == 3
                && base_n < 2
                && let Ok(rgba) = tex.decode_rgba()
            {
                base[base_n] = Some(M3WaterTexture {
                    width: u32::from(tex.width),
                    height: u32::from(tex.height),
                    rgba,
                });
                base_n += 1;
            } else if hi == 1
                && spec_n < 2
                && let Ok(rgba) = tex.decode_rgba()
            {
                spec[spec_n] = Some(M3WaterTexture {
                    width: u32::from(tex.width),
                    height: u32::from(tex.height),
                    rgba,
                });
                spec_n += 1;
            }
        }
    }

    let [b0, b1] = base;
    let [s0, s1] = spec;
    [b0, b1, s0, s1]
}
