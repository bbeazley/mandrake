use crate::corpse;
use crate::fast_hash::FxHashMap;
use crate::media::{self, CoreRef};
use crate::scenery_billboards::{ObjectShadow, local_projectile_overlay};
use crate::unit_anim::{SequenceVisual, ShadowSprite};
use mandrake_common::FourCC;
use mandrake_render::billboard::TextureAtlas;
use mandrake_tag::collection::INSTANCE_FLAG_VELOCITY_ALIGNED;
use mandrake_tag::mesh::MarkerEntry;
use mandrake_view::billboard::{
    BILLBOARD_FLAG_MEDIA_EFFECT, BILLBOARD_FLAG_MIRROR_Y, BillboardInstance,
};
use mandrake_view::media::{ShadingSlot, build_tinting_shader};
use mandrake_view::model_surfaces::WorldFrame;
use mandrake_view::projectile::{EngineViewRows, InstanceRect, VelocityQuad};

use super::system::LocalSurface;

pub struct LocalInstanceContext<'a> {
    pub atlas: &'a TextureAtlas,
    pub frame: WorldFrame,
    pub axes: ([f32; 3], [f32; 3], [f32; 3]),
    pub permuted: &'a dyn Fn(FourCC, usize, i16) -> usize,
    pub tints: (media::CoreTint, &'a dyn Fn(CoreRef) -> [u8; 8]),
    pub fire_enhanced: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct LocalBitmap {
    pub(crate) atlas_index: usize,
    pub(crate) world_size: [f32; 2],
    pub(crate) rect: InstanceRect,
    pub(crate) flags: u32,
}

#[derive(Clone, Debug)]
struct LocalSequenceEntry {
    bitmaps: Vec<Option<LocalBitmap>>,
    frames: usize,
    core: CoreRef,
    lighten_frames: Vec<bool>,
}

#[derive(Clone, Debug, Default)]
pub struct LocalSprites {
    sequences: FxHashMap<(FourCC, u8), LocalSequenceEntry>,
    pub(super) overlays: FxHashMap<(FourCC, u8), Vec<Option<ShadowSprite>>>,
}

impl LocalSprites {
    pub fn add(
        &mut self,
        key: (FourCC, u8),
        visual: &SequenceVisual,
        core: CoreRef,
        flags: impl Fn(usize, usize) -> u32,
        anchor: impl Fn(usize) -> [f32; 2],
    ) {
        self.add_scaled(key, visual, core, flags, anchor, 1.0);
    }

    pub fn add_scaled(
        &mut self,
        key: (FourCC, u8),
        visual: &SequenceVisual,
        core: CoreRef,
        flags: impl Fn(usize, usize) -> u32,
        anchor: impl Fn(usize) -> [f32; 2],
        pixel_scale: f32,
    ) {
        let frames = visual.frames.len();
        let views = usize::from(visual.sequence.num_views).max(1);
        let mut bitmaps = Vec::with_capacity(views * frames);
        for view in 0..views {
            #[allow(clippy::needless_range_loop)]
            for frame in 0..frames {
                let sprite = visual.frames[frame]
                    .views
                    .get(view)
                    .and_then(Option::as_ref);
                bitmaps.push(sprite.map(|s| {
                    let world_size = s.world_size.map(|v| v * pixel_scale);
                    LocalBitmap {
                        atlas_index: s.atlas_index,
                        world_size,
                        rect: InstanceRect::from_sprite(world_size, anchor(s.atlas_index)),
                        flags: flags(view, frame),
                    }
                }));
            }
        }
        let lighten_frames: Vec<bool> = visual
            .frames
            .iter()
            .map(|f| f.shadow.as_ref().is_some_and(|s| s.flags & 1 != 0))
            .collect();
        self.sequences.insert(
            key,
            LocalSequenceEntry {
                bitmaps,
                frames,
                core,
                lighten_frames,
            },
        );
        if visual.frames.iter().any(|f| f.shadow.is_some()) {
            self.overlays.insert(
                key,
                visual.frames.iter().map(|f| f.shadow.clone()).collect(),
            );
        }
    }

    pub(crate) fn bitmap(&self, key: &(FourCC, u8), at: usize) -> Option<(LocalBitmap, CoreRef)> {
        let entry = self.sequences.get(key)?;
        Some(((*entry.bitmaps.get(at)?)?, entry.core))
    }

    pub(crate) fn refresh_atlas_entries(
        &mut self,
        upgraded: &std::collections::BTreeMap<usize, [f32; 2]>,
        anchor: impl Fn(usize) -> [f32; 2],
    ) {
        for entry in self.sequences.values_mut() {
            for bitmap in entry.bitmaps.iter_mut().flatten() {
                if let Some(&[rx, ry]) = upgraded.get(&bitmap.atlas_index) {
                    bitmap.world_size[0] *= rx;
                    bitmap.world_size[1] *= ry;
                    bitmap.rect =
                        InstanceRect::from_sprite(bitmap.world_size, anchor(bitmap.atlas_index));
                }
            }
        }
    }

    pub(crate) fn overlay(&self, key: &(FourCC, u8), frame: usize) -> Option<&ShadowSprite> {
        self.overlays.get(key)?.get(frame)?.as_ref()
    }

    pub fn has_overlays(&self) -> bool {
        !self.overlays.is_empty()
    }

    pub fn is_lighten_overlay(&self, key: &(FourCC, u8), frame: usize) -> bool {
        self.overlays
            .get(key)
            .and_then(|frames| frames.get(frame))
            .and_then(|opt| opt.as_ref())
            .is_some_and(|shadow| shadow.flags & 1 != 0)
    }

    #[cfg(test)]
    pub fn overlays(
        &self,
        surfaces: &[LocalSurface],
        eye: [i32; 3],
        depth_row: [i16; 3],
    ) -> Vec<ObjectShadow> {
        let mut out = Vec::new();
        self.overlays_into(surfaces, eye, depth_row, &mut out);
        out
    }

    pub fn overlays_into(
        &self,
        surfaces: &[LocalSurface],
        eye: [i32; 3],
        depth_row: [i16; 3],
        out: &mut Vec<ObjectShadow>,
    ) {
        const IN_FRONT: i32 = -0x23;
        let mut cached_key: Option<(FourCC, u8)> = None;
        let mut cached_frames: Option<&[Option<ShadowSprite>]> = None;
        for s in surfaces {
            if s.reflection.is_some() || s.media_surface {
                continue;
            }
            let depth = (0..3).fold(0i32, |sum, i| {
                sum.wrapping_add(
                    s.world[i]
                        .wrapping_sub(eye[i])
                        .wrapping_mul(i32::from(depth_row[i])),
                )
            }) >> 14;
            if depth > IN_FRONT {
                continue;
            }
            let key = (s.collection_reference, s.sequence);
            let frames = if cached_key == Some(key) {
                cached_frames
            } else {
                let f = self.overlays.get(&key).map(Vec::as_slice);
                cached_key = Some(key);
                cached_frames = f;
                f
            };
            let Some(frames) = frames else {
                continue;
            };
            let Some(frame_idx) = usize::try_from(s.frame).ok() else {
                continue;
            };
            let Some(Some(shadow)) = frames.get(frame_idx) else {
                continue;
            };
            if let Some(ovl) = local_projectile_overlay(
                shadow,
                (s.world[0], s.world[1]),
                s.above_ground,
                !s.transparency,
            ) {
                out.push(ovl);
            }
        }
    }

    pub fn instances(
        &self,
        surfaces: &[LocalSurface],
        atlas: &TextureAtlas,
        frame: WorldFrame,
        axes: ([f32; 3], [f32; 3], [f32; 3]),
        permuted: &dyn Fn(FourCC, usize, i16) -> usize,
        tints: (media::CoreTint, &dyn Fn(CoreRef) -> [u8; 8]),
    ) -> Vec<BillboardInstance> {
        let mut out = Vec::with_capacity(surfaces.len());
        self.instances_into(
            surfaces,
            &LocalInstanceContext {
                atlas,
                frame,
                axes,
                permuted,
                tints,
                fire_enhanced: false,
            },
            &mut out,
        );
        out
    }

    pub fn instances_into(
        &self,
        surfaces: &[LocalSurface],
        ctx: &LocalInstanceContext<'_>,
        out: &mut Vec<BillboardInstance>,
    ) -> bool {
        let LocalInstanceContext {
            atlas,
            frame,
            axes,
            permuted,
            tints: (global_tint, reflection_tint),
            fire_enhanced,
        } = *ctx;
        let rows = EngineViewRows::from_camera_axes(axes.0, axes.1, axes.2);
        out.reserve(surfaces.len());
        let mut used_velocity_aligned = false;
        type CachedLocalSeq<'a> = (&'a LocalSequenceEntry, Option<[u8; 8]>, [u8; 8]);
        let mut last_key: Option<(FourCC, u8)> = None;
        let mut last_entry: Option<CachedLocalSeq<'_>> = None;
        for s in surfaces {
            let key = (s.collection_reference, s.sequence);
            let resolved = if last_key == Some(key) {
                last_entry
            } else {
                let next = self.sequences.get(&key).map(|entry| {
                    let tint = entry.core.resolve(global_tint);
                    let shade = (tint.fraction != 0).then(|| {
                        let slot = ShadingSlot {
                            kind: -1,
                            ..ShadingSlot::default()
                        };
                        build_tinting_shader(slot, tint.fraction, tint.color, slot)
                    });
                    let refl_tint = reflection_tint(entry.core);
                    (entry, shade, refl_tint)
                });
                last_key = Some(key);
                last_entry = next;
                next
            };
            let Some((entry, shade, refl_tint)) = resolved else {
                continue;
            };
            let at = usize::try_from(s.view).unwrap_or(0) * entry.frames
                + usize::try_from(s.frame).unwrap_or(0);
            let Some(Some(bitmap)) = entry.bitmaps.get(at) else {
                continue;
            };
            let position = frame.from_engine(s.world.map(|c| c as f32));
            let k = [s.scale_x, s.scale_y].map(|v| f32::from(v) / 256.0);
            let velocity_aligned = bitmap.flags & INSTANCE_FLAG_VELOCITY_ALIGNED != 0;
            let Some(mut instance) = atlas.create_instance_with_world_size(
                permuted(s.collection_reference, bitmap.atlas_index, s.permutation),
                position,
                [bitmap.world_size[0] * k[0], bitmap.world_size[1] * k[1]],
                bitmap.flags & 1 != 0,
            ) else {
                continue;
            };
            if velocity_aligned {
                used_velocity_aligned = true;
                let reflection = s.reflection.is_some();
                let base = match s.reflection {
                    Some(surface) => corpse::reflected_origin(instance, surface, axes.1),
                    None => instance,
                };
                instance = VelocityQuad::new(
                    &rows,
                    s.velocity,
                    bitmap.rect,
                    i32::from(s.scale_x),
                    reflection,
                )
                .instance(base, reflection);
            } else if bitmap.flags & 2 != 0 {
                instance.flags |= BILLBOARD_FLAG_MIRROR_Y;
            }
            if s.transparency != 0 {
                instance.tint[3] *= mandrake_view::media::surface_opacity(s.transparency);
            }
            if let Some(shade) = shade {
                instance = instance.with_shade(shade);
            }
            if s.media_surface {
                instance.flags |= BILLBOARD_FLAG_MEDIA_EFFECT;
            }
            if let Some(surface) = s.reflection {
                instance = if velocity_aligned {
                    instance.with_shade(refl_tint)
                } else {
                    instance.reflection(
                        f32::from(surface) / MarkerEntry::WORLD_ONE,
                        0.0,
                        false,
                        refl_tint,
                    )
                };
            }
            if fire_enhanced && s.reflection.is_none() && !s.media_surface {
                let is_lighten = usize::try_from(s.frame)
                    .ok()
                    .and_then(|f| entry.lighten_frames.get(f))
                    .copied()
                    .unwrap_or(false);
                let kind = crate::fire_fx::classify_local_surface(
                    s.collection_reference,
                    s.sequence,
                    is_lighten,
                );
                instance.flags |= kind.billboard_flag();
            }
            out.push(instance);
        }
        used_velocity_aligned
    }
}
