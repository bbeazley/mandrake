use std::f32::consts::TAU;

use crate::billboard::{AtlasFrame, BillboardInstance};

use super::*;

impl LpgrGroup {
    pub fn emit_billboards<'a, F, G>(
        &self,
        spri: &SpriDef,
        frame_for_layer: F,
        fixed_to_world: G,
        render_alpha: f32,
        out: &mut Vec<BillboardInstance>,
    ) where
        F: FnMut(usize) -> Option<&'a AtlasFrame>,
        G: FnMut(f32, f32, f32) -> [f32; 3],
    {
        self.emit_billboards_oriented(
            spri,
            frame_for_layer,
            fixed_to_world,
            None,
            render_alpha,
            out,
        );
    }

    pub fn emit_billboards_oriented<'a, F, G>(
        &self,
        spri: &SpriDef,
        mut frame_for_layer: F,
        mut fixed_to_world: G,
        camera_basis: Option<([f32; 3], [f32; 3])>,
        render_alpha: f32,
        out: &mut Vec<BillboardInstance>,
    ) where
        F: FnMut(usize) -> Option<&'a AtlasFrame>,
        G: FnMut(f32, f32, f32) -> [f32; 3],
    {
        if self.state == LpgrGroupState::Dead || self.particles.is_empty() {
            return;
        }
        let alpha = render_alpha.clamp(0.0, 1.0);
        let group_fade = self.group_fade;
        let [or, og, ob] = self.owner_color;
        let radial_rot = (self.def.flags & LPGR_FLAG_RADIAL_ROTATION) != 0;

        for p in &self.particles {
            let Some(anim) = spri.anims.get(p.anim_idx) else {
                continue;
            };
            if anim.colors.is_empty() {
                continue;
            }
            let kf = p.kf_idx.min(anim.colors.len() - 1);
            let next_kf = if kf + 1 < anim.colors.len() {
                kf + 1
            } else if (anim.flags & 2) != 0 && p.anim_loops_left < 2 {
                kf
            } else {
                0
            };
            let dur = anim.durations.get(kf).copied().unwrap_or(0);
            let frac = if dur <= 0 {
                0.0
            } else {
                (1.0 - (p.kf_ticks_left as f32 + (1.0 - alpha)) / dur as f32).clamp(0.0, 1.0)
            };

            let c0 = anim.colors[kf];
            let c1 = anim.colors[next_kf];
            let tint = [
                ((c0[0] + (c1[0] - c0[0]) * frac) * or * group_fade).clamp(0.0, 1.0),
                ((c0[1] + (c1[1] - c0[1]) * frac) * og * group_fade).clamp(0.0, 1.0),
                ((c0[2] + (c1[2] - c0[2]) * frac) * ob * group_fade).clamp(0.0, 1.0),
                ((c0[3] + (c1[3] - c0[3]) * frac) * group_fade).clamp(0.0, 1.0),
            ];

            let s0 = anim.scales.get(kf).copied().unwrap_or(1.0);
            let s1 = anim.scales.get(next_kf).copied().unwrap_or(s0);
            let kf_scale = s0 + (s1 - s0) * frac;
            let eff_scale_q8 = self.scale_override.unwrap_or(p.scale_q8);
            let total_scale = (f32::from(eff_scale_q8) / 256.0) * kf_scale;
            if total_scale <= 1e-4 {
                continue;
            }

            let cur = p.world_fixed();
            let prev = p.prev_world_fixed;
            let ix = prev[0] as f32 + (cur[0] - prev[0]) as f32 * alpha;
            let iy = prev[1] as f32 + (cur[1] - prev[1]) as f32 * alpha;
            let iz = prev[2] as f32 + (cur[2] - prev[2]) as f32 * alpha;
            let position = fixed_to_world(ix, iy, iz);

            let r0 = anim.rotations_rad.get(kf).copied().unwrap_or(0.0);
            let r1 = anim.rotations_rad.get(next_kf).copied().unwrap_or(r0);
            let mut rot_rad = -(r0 + (r1 - r0) * frac);
            if radial_rot && let Some((cam_right, cam_up)) = camera_basis {
                let d_world = [
                    -(p.offset_fixed[0] as f32) / 512.0,
                    p.offset_fixed[2] as f32 / 512.0,
                    p.offset_fixed[1] as f32 / 512.0,
                ];
                let rx = d_world[0] * cam_right[0]
                    + d_world[1] * cam_right[1]
                    + d_world[2] * cam_right[2];
                let ry = d_world[0] * cam_up[0] + d_world[1] * cam_up[1] + d_world[2] * cam_up[2];
                if rx * rx + ry * ry > 1e-8 {
                    rot_rad += (-rx).atan2(ry);
                }
            }
            rot_rad = rot_rad.rem_euclid(TAU);

            let layer_idx = anim.layer_indices.get(kf).copied().unwrap_or(0);
            let Some(layer) = spri.layers.get(layer_idx).or_else(|| spri.layers.first()) else {
                continue;
            };
            let Some(frame) = frame_for_layer(layer_idx.min(spri.layers.len().saturating_sub(1)))
            else {
                continue;
            };

            out.push(
                BillboardInstance {
                    position,
                    flags: M3_BILLBOARD_FLAG_PREMULT_ADDITIVE,
                    size: [
                        layer.base_size[0] * total_scale,
                        layer.base_size[1] * total_scale,
                    ],
                    uv_min: frame.uv_min,
                    uv_max: frame.uv_max,
                    tint,
                    anchor: layer.anchor,
                    media: [rot_rad, 0.0, 0.0, 0.0],
                    shade_kpqr: [1.0, 0.0, 0.0, 0.0],
                    shade_xyz: [0.0; 4],
                }
                .with_layer(frame.layer)
                .with_atlas_shard(frame.shard),
            );
        }
    }
}
