use mandrake_common::FourCC;
use mandrake_tag::TagArchive;
use mandrake_tag::m3::{SkanTag, SkmdPart, SkmdTag};
use mandrake_view::m3::{PreparedSkmdPart, resolve_skan_state_anim};
use mandrake_view::model::ModelVertex;

use crate::model::{M3GpuStaticPart, M3ModelRenderer};
use crate::textures::{TxstBindGroupCache, tag_data};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct M3LocalBounds {
    pub min: [f32; 3],
    pub max: [f32; 3],
    pub center: [f32; 3],
    pub radius: f32,
}

impl M3LocalBounds {
    pub fn from_vertices(verts: &[ModelVertex]) -> Option<Self> {
        if verts.is_empty() {
            return None;
        }
        let mut min = [f32::INFINITY; 3];
        let mut max = [f32::NEG_INFINITY; 3];
        for v in verts {
            for axis in 0..3 {
                min[axis] = min[axis].min(v.position[axis]);
                max[axis] = max[axis].max(v.position[axis]);
            }
        }
        let center = [
            (min[0] + max[0]) * 0.5,
            (min[1] + max[1]) * 0.5,
            (min[2] + max[2]) * 0.5,
        ];
        let dx = (max[0] - min[0]) * 0.5;
        let dy = (max[1] - min[1]) * 0.5;
        let dz = (max[2] - min[2]) * 0.5;
        let radius = (dx * dx + dy * dy + dz * dz).sqrt();
        Some(Self {
            min,
            max,
            center,
            radius,
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum M3BoneEffectTag {
    Lpgr(FourCC),
    Loli(FourCC),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct M3BoneAttachment {
    pub local_pos: [f32; 3],
    pub tag: M3BoneEffectTag,
}

pub struct M3StaticSkmdPart {
    pub gpu: M3GpuStaticPart,
    pub vertex_buffer: wgpu::Buffer,
    pub bounds: Option<M3LocalBounds>,
    pub weight: u32,
    pub scale: f32,
    pub skmd_attachments: Vec<(usize, FourCC)>,
    pub attach_bones: Vec<[[f32; 4]; 4]>,
}

pub struct M3StaticSkmd {
    pub parts: Vec<M3StaticSkmdPart>,
    pub attachments: Vec<M3BoneAttachment>,
}

impl M3StaticSkmd {
    pub fn pick_part_index(&self, sequence_index: i16, seed: usize) -> usize {
        if self.parts.len() <= 1 {
            return 0;
        }
        if sequence_index >= 0 && (sequence_index as usize) < self.parts.len() {
            return sequence_index as usize;
        }
        let total: u32 = self.parts.iter().map(|p| p.weight).sum();
        if total == 0 {
            return seed % self.parts.len();
        }
        let mut target = (seed.wrapping_mul(2_654_435_761) as u32) % total;
        for (i, part) in self.parts.iter().enumerate() {
            if target < part.weight {
                return i;
            }
            target -= part.weight;
        }
        0
    }

    pub fn part_bounds(&self, part_idx: usize) -> Option<M3LocalBounds> {
        self.parts.get(part_idx).and_then(|p| p.bounds)
    }
}

pub struct UploadedSkmdPart {
    pub prepared: PreparedSkmdPart,
    pub gpu: M3GpuStaticPart,
    pub vertex_buffer: wgpu::Buffer,
    pub bones: Vec<[[f32; 4]; 4]>,
    pub bounds: Option<M3LocalBounds>,
}

#[allow(clippy::too_many_arguments)]
pub fn upload_skmd_part_pose(
    archive: &TagArchive,
    part: &SkmdPart,
    skan: Option<&SkanTag>,
    anim_index: usize,
    frame_index: usize,
    primary_color: Option<[u8; 3]>,
    secondary_color: Option<[u8; 3]>,
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    renderer: &M3ModelRenderer,
    txst_cache: &mut TxstBindGroupCache,
) -> Option<UploadedSkmdPart> {
    let prepared = PreparedSkmdPart::from_part(part)?;
    let (verts, bones) = prepared.skin_frame_with_bones(skan, anim_index, frame_index);
    let bounds = M3LocalBounds::from_vertices(&verts);
    let (tex_bg, alpha_tested) = txst_cache.get_or_load(
        archive,
        part.texture_stack,
        primary_color,
        secondary_color,
        device,
        queue,
        renderer,
    );
    let gpu =
        renderer.upload_static_part_with_alpha(device, prepared.indices(), tex_bg, alpha_tested);
    let vertex_buffer = renderer.upload_vertices(device, &verts);
    Some(UploadedSkmdPart {
        prepared,
        gpu,
        vertex_buffer,
        bones,
        bounds,
    })
}

#[allow(clippy::too_many_arguments)]
pub fn load_static_skmd_cached(
    archive: &TagArchive,
    skmd_id: FourCC,
    preferred_state: &str,
    primary_color: Option<[u8; 3]>,
    secondary_color: Option<[u8; 3]>,
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    renderer: &M3ModelRenderer,
    txst_cache: &mut TxstBindGroupCache,
) -> Option<M3StaticSkmd> {
    let raw = tag_data(archive, b"skmd", skmd_id)?;
    let skmd = SkmdTag::from_bytes(&raw).ok()?;
    let skan = skmd
        .skan_tag
        .and_then(|id| tag_data(archive, b"skan", id))
        .and_then(|d| SkanTag::from_bytes(&d).ok());

    let default_anim = skan
        .as_ref()
        .and_then(|s| resolve_skan_state_anim(s, preferred_state))
        .unwrap_or(0);

    let mut parts = Vec::new();
    let mut attachments = Vec::new();

    for part in &skmd.parts {
        let scale = if part.scale.is_finite() && part.scale > 0.0 {
            part.scale
        } else {
            1.0
        };
        let mut skmd_attachments = Vec::new();
        for (bi, bone) in part.bones.iter().enumerate() {
            if let Some(loli_tag) = bone.loli_tag {
                let bp = bone.bind_position;
                attachments.push(M3BoneAttachment {
                    local_pos: [bp[0] * scale, bp[2] * scale, -bp[1] * scale],
                    tag: M3BoneEffectTag::Loli(loli_tag),
                });
            }
            if let Some(lpgr_tag) = bone.lpgr_tag {
                let bp = bone.bind_position;
                attachments.push(M3BoneAttachment {
                    local_pos: [bp[0] * scale, bp[2] * scale, -bp[1] * scale],
                    tag: M3BoneEffectTag::Lpgr(lpgr_tag),
                });
            }
            if let Some(child_skmd) = bone.skmd_tag {
                skmd_attachments.push((bi, child_skmd));
            }
        }
        let Some(uploaded) = upload_skmd_part_pose(
            archive,
            part,
            skan.as_ref(),
            default_anim,
            0,
            primary_color,
            secondary_color,
            device,
            queue,
            renderer,
            txst_cache,
        ) else {
            continue;
        };
        let attach_bones = skmd_attachments
            .iter()
            .filter_map(|&(bi, _)| uploaded.bones.get(bi).copied())
            .collect();
        parts.push(M3StaticSkmdPart {
            gpu: uploaded.gpu,
            vertex_buffer: uploaded.vertex_buffer,
            bounds: uploaded.bounds,
            weight: part.permutation_weight(),
            scale,
            skmd_attachments,
            attach_bones,
        });
    }

    if parts.is_empty() && attachments.is_empty() {
        return None;
    }

    Some(M3StaticSkmd { parts, attachments })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn local_bounds_computes_extents_center_and_radius() {
        let verts = [
            ModelVertex {
                position: [-1.0, 0.0, -2.0],
                normal: [0.0, 1.0, 0.0],
                uv: [0.0, 0.0],
                alpha: 1.0,
            },
            ModelVertex {
                position: [3.0, 4.0, 2.0],
                normal: [0.0, 1.0, 0.0],
                uv: [1.0, 1.0],
                alpha: 1.0,
            },
        ];
        let b = M3LocalBounds::from_vertices(&verts).expect("bounds");
        assert_eq!(b.min, [-1.0, 0.0, -2.0]);
        assert_eq!(b.max, [3.0, 4.0, 2.0]);
        assert_eq!(b.center, [1.0, 2.0, 0.0]);
        assert!((b.radius - (4.0f32 + 4.0 + 4.0).sqrt()).abs() < 1e-5);
        assert!(M3LocalBounds::from_vertices(&[]).is_none());
    }
}
