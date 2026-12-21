use crate::clock::Instant;
use crate::media;
use crate::myth2_rig::Myth2RenderRig;
use crate::object_history;
use crate::scenery;
use crate::sprite_manager::ClientSpriteManager;
use crate::unit_anim::ShadowSprite;
use mandrake_tag::{ConnectorTag, MarkerEntry, MeshConnectorList, MeshTag};
use mandrake_view::landscape::{
    OverlayMode, ShadeOverlay, map_overlay_intensity, map_overlay_intensity_of,
};
use mandrake_view::{
    billboard::{BILLBOARD_FLAG_SCREEN_ALIGNED, BillboardInstance},
    connector::{ConnectorStrip, connector_chain_spans, connector_span_instances},
};
use tracing::{debug, info, trace};

#[derive(Clone, Copy)]
pub(crate) struct SceneryView<'a> {
    pub(crate) camera: (i32, i32),
    pub(crate) animator: &'a scenery::SceneryAnimator,
    pub(crate) history_shape: bool,
}

impl<'a> SceneryView<'a> {
    pub(crate) fn new(
        mesh_tag: &MeshTag,
        camera_eye: [f32; 3],
        animator: &'a scenery::SceneryAnimator,
        fraction: i32,
    ) -> Self {
        Self {
            camera: scenery::engine_ground_point(mesh_tag, [camera_eye[0], camera_eye[2]]),
            animator,
            history_shape: object_history::shows_history_shape(fraction),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SceneryPart {
    All,
    Static,
    Dynamic,
}

impl SceneryPart {
    fn includes(self, dynamic: bool) -> bool {
        match self {
            Self::All => true,
            Self::Static => !dynamic,
            Self::Dynamic => dynamic,
        }
    }
}

fn scenery_object_shape<'a>(
    mesh_tag: &'a MeshTag,
    sprite_mgr: &'a ClientSpriteManager,
    index: usize,
    history_shape: bool,
) -> Option<(
    &'a MarkerEntry,
    &'a scenery::SceneryVisual,
    scenery::SceneryObject,
)> {
    let marker = mesh_tag.markers.get(index)?;
    let visual = sprite_mgr
        .scenery_visuals
        .get(&mesh_tag.palette_tag_for_marker(marker)?)?;
    let object = sprite_mgr
        .scenery_objects
        .drawn(index, visual.base_scale, history_shape)?;
    Some((marker, visual.shape(&object)?, object))
}

#[allow(clippy::too_many_arguments)]
fn scenery_instance_from(
    mesh_tag: &MeshTag,
    sprite_mgr: &ClientSpriteManager,
    index: usize,
    marker: &MarkerEntry,
    visual: &scenery::SceneryVisual,
    object: scenery::SceneryObject,
    view: SceneryView<'_>,
    compute_shadow: bool,
) -> Option<(
    Option<scenery::ScenerySprite>,
    Option<ShadowSprite>,
    bool,
    scenery::SceneryObject,
)> {
    let frame = view.animator.frame(index, &object);
    let relative =
        scenery::camera_relative_angle((marker.x, marker.y), marker.yaw as u16, view.camera);
    let drawn_view = visual.view(&object, relative);
    let frame_visual = visual.frame(frame);
    let is_lighten = frame_visual
        .and_then(|f| f.shadow.as_ref())
        .is_some_and(|s| OverlayMode::from_descriptor_flags(s.flags) == OverlayMode::Lighten);
    let shadow = if compute_shadow {
        frame_visual.and_then(|f| {
            crate::shadowgen::drawn_shadow(
                &visual.sequence,
                f,
                &crate::shadowgen::ShadowObject {
                    facing: marker.yaw as u16,
                    stored_view: object.view,
                    scale: object.scale,
                    flags: 0,
                },
            )
        })
    } else {
        None
    };
    let scen = mesh_tag.palette_tag_for_marker(marker)?;
    let core = sprite_mgr.scenery_core_ids.get(&scen);
    let sprite = visual.sprite(&object, frame, drawn_view).map(|mut s| {
        s.atlas_index = object
            .flag_team
            .and_then(|team| sprite_mgr.flag_sprite(scen, s.atlas_index, team))
            .unwrap_or_else(|| sprite_mgr.permuted(core, s.atlas_index, object.permutation));
        s
    });
    Some((sprite, shadow, is_lighten, object))
}

pub(crate) const DEFAULT_BAKED_SHADOW_SCALE_256: u16 = 256;
pub(crate) const SUN_BAKED_SHADOW_MAX_ATTENUATION: f32 = 0.84;
pub(crate) const SUN_BAKED_SHADOW_FULL_AT_STRENGTH: f32 = 0.32;

pub(crate) fn baked_shadow_scale_for_sun(sun_shadow_strength: Option<f32>) -> u16 {
    let s = sun_shadow_strength
        .filter(|v| v.is_finite())
        .unwrap_or(0.0)
        .clamp(0.0, 1.0);
    let t = (s / SUN_BAKED_SHADOW_FULL_AT_STRENGTH).clamp(0.0, 1.0);
    let smooth = t * t * (3.0 - 2.0 * t);
    ((1.0 - SUN_BAKED_SHADOW_MAX_ATTENUATION * smooth) * 256.0)
        .round()
        .clamp(0.0, 256.0) as u16
}

pub(crate) fn scale_darken_overlay(
    mut ov: ShadeOverlay<'_>,
    darken_scale_256: u16,
) -> ShadeOverlay<'_> {
    if ov.mode == OverlayMode::Darken && darken_scale_256 < DEFAULT_BAKED_SHADOW_SCALE_256 {
        ov.intensity = ((u32::from(ov.intensity) * u32::from(darken_scale_256)) >> 8) as u16;
    }
    ov
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) struct ObjectShadow {
    x: i32,
    y: i32,
    intensity: u16,
    shadow: ShadowSprite,
}

impl ObjectShadow {
    pub(crate) fn same_shadow(&self, other: &Self) -> bool {
        self.x == other.x
            && self.y == other.y
            && self.intensity == other.intensity
            && self.shadow.flags == other.shadow.flags
            && self.shadow.offset_x == other.shadow.offset_x
            && self.shadow.offset_y == other.shadow.offset_y
            && self.shadow.width == other.shadow.width
            && self.shadow.height == other.shadow.height
            && (std::sync::Arc::ptr_eq(&self.shadow.pixels, &other.shadow.pixels)
                || self.shadow.pixels == other.shadow.pixels)
    }

    pub(crate) fn is_lighten(&self) -> bool {
        OverlayMode::from_descriptor_flags(self.shadow.flags) == OverlayMode::Lighten
    }

    pub(crate) fn origin(&self) -> (i32, i32) {
        (
            self.x + (self.shadow.offset_x >> 10),
            self.y + (self.shadow.offset_y >> 10),
        )
    }

    pub(crate) fn overlay(&self) -> ShadeOverlay<'_> {
        ShadeOverlay {
            x: self.x,
            y: self.y,
            pixels: &self.shadow.pixels,
            width: self.shadow.width as i16,
            height: self.shadow.height as i16,
            row_bytes: self.shadow.width as i16,
            intensity: self.intensity,
            mode: OverlayMode::from_descriptor_flags(self.shadow.flags),
        }
    }

    pub(crate) fn overlay_scaled(&self, darken_scale_256: u16) -> ShadeOverlay<'_> {
        scale_darken_overlay(self.overlay(), darken_scale_256)
    }
}

pub(crate) fn object_shadow(
    mesh_tag: &MeshTag,
    map_media: Option<&media::MapMedia>,
    shadow: &ShadowSprite,
    (x, y, z): (i32, i32, i32),
    top: i32,
) -> Option<ObjectShadow> {
    if let Some(surface) = map_media.and_then(|m| m.submerged_surface(x, y))
        && z + top <= i32::from(surface)
    {
        return None;
    }
    placed_shadow(mesh_tag, shadow, (x, y, z), (0, 0))
}

pub(crate) fn placed_shadow(
    mesh_tag: &MeshTag,
    shadow: &ShadowSprite,
    (x, y, z): (i32, i32, i32),
    (mode, phase): (i8, i16),
) -> Option<ObjectShadow> {
    let height = z - mesh_tag.mesh_height(x, y, mandrake_tag::MeshHeightMode::Surface);
    ObjectShadow::above_ground(shadow, (x, y), height, (mode, phase))
}

impl ObjectShadow {
    pub(crate) fn above_ground(
        shadow: &ShadowSprite,
        (x, y): (i32, i32),
        height: i32,
        (mode, phase): (i8, i16),
    ) -> Option<Self> {
        let (intensity, shift) = map_overlay_intensity(height, shadow.flags & 1 != 0, mode, phase)?;
        Some(Self::at((x + shift, y + shift), intensity, shadow))
    }

    pub(crate) fn at((x, y): (i32, i32), intensity: u16, shadow: &ShadowSprite) -> Self {
        Self {
            x: x - (shadow.offset_x >> 10),
            y: y - (shadow.offset_y >> 10),
            intensity,
            shadow: shadow.clone(),
        }
    }
}

pub(crate) fn local_projectile_overlay(
    shadow: &ShadowSprite,
    (x, y): (i32, i32),
    height: i32,
    opacity: u16,
) -> Option<ObjectShadow> {
    let (intensity, shift) =
        map_overlay_intensity_of(opacity, height, shadow.flags & 1 != 0, 0, 0)?;
    Some(ObjectShadow {
        x: x + shift - (shadow.offset_x >> 10),
        y: y + shift - (shadow.offset_y >> 10),
        intensity,
        shadow: shadow.clone(),
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct ReflectionRipple {
    index: usize,
    x: i32,
    y: i32,
    scale: u16,
}

pub(crate) fn apply_reflection_ripples(
    instances: &mut [BillboardInstance],
    ripples: &[ReflectionRipple],
    media: &media::MapMedia,
    local_time: i32,
) {
    for r in ripples {
        if let Some(inst) = instances.get_mut(r.index) {
            inst.media[2] =
                media::MapMedia::ripple_render(media.ripple(r.x, r.y, local_time), r.scale);
        }
    }
}

pub(crate) fn generate_scenery_billboards_with_fire(
    mesh_tag: &MeshTag,
    sprite_mgr: &ClientSpriteManager,
    local_time: i32,
    view: SceneryView<'_>,
    part: SceneryPart,
    fire_enhanced: bool,
) -> (
    Vec<BillboardInstance>,
    Vec<ReflectionRipple>,
    Vec<ObjectShadow>,
) {
    generate_scenery_billboards_with_options(
        mesh_tag,
        sprite_mgr,
        local_time,
        view,
        part,
        fire_enhanced,
        true,
    )
}

#[allow(clippy::too_many_arguments)]
fn emit_scenery_marker(
    mesh_tag: &MeshTag,
    sprite_mgr: &ClientSpriteManager,
    map_media: Option<&media::MapMedia>,
    local_time: i32,
    view: SceneryView<'_>,
    part: SceneryPart,
    filter_part: bool,
    fire_enhanced: bool,
    compute_shadows: bool,
    index: usize,
    on_shadow: impl FnOnce(ObjectShadow),
    mut on_billboard: impl FnMut(BillboardInstance, Option<(i32, i32, u16)>),
) {
    let in_history = !sprite_mgr.scenery_objects.history.is_empty()
        && sprite_mgr.scenery_objects.history.contains_key(&index);
    let Some((marker, visual, object)) =
        scenery_object_shape(mesh_tag, sprite_mgr, index, view.history_shape)
            .filter(|(_, v, o)| !filter_part || part.includes(in_history || v.is_dynamic(o)))
    else {
        return;
    };
    let Some((sprite, shadow, is_lighten, object)) = scenery_instance_from(
        mesh_tag,
        sprite_mgr,
        index,
        marker,
        visual,
        object,
        view,
        compute_shadows,
    ) else {
        return;
    };
    let (wx, wy, wz) = mesh_tag.marker_world_position(marker, 1.0);
    if compute_shadows {
        let top = media::object_top(visual.object_bounds, object.scale);
        if let Some(s) = shadow.and_then(|s| {
            object_shadow(mesh_tag, map_media, &s, (marker.x, marker.y, marker.z), top)
        }) {
            on_shadow(s);
        }
    }

    if let Some(sprite) = sprite
        && let Some(mut inst) = sprite_mgr.atlas.create_instance_with_world_size(
            sprite.atlas_index,
            [wx, wy, wz],
            sprite.world_size,
            sprite.flip_x,
        )
    {
        let tag = mesh_tag.palette_tag_for_marker(marker);
        let fire_flag = if fire_enhanced {
            crate::fire_fx::classify_scenery(tag, is_lighten).billboard_flag()
        } else {
            0
        };
        debug_assert!(inst.flags & BILLBOARD_FLAG_SCREEN_ALIGNED != 0);
        trace!(
            "Scenery marker {} ({:?}): scale {:#x} frame {} view {} at ({wx:.2}, {wy:.2}, {wz:.2})",
            marker.marker_id, tag, object.scale, object.frame, object.view
        );
        let Some(map_media) = map_media else {
            inst.flags |= fire_flag;
            on_billboard(inst, None);
            return;
        };
        let (x, y, z) = (
            marker.x,
            marker.y,
            (wy * MarkerEntry::WORLD_ONE).round() as i32,
        );
        let obj = media::MediaObject {
            x,
            y,
            z,
            height: media::object_height(visual.object_bounds, object.scale),
            kind: if object.kind == 0 {
                media::ObjectKind::Remains
            } else {
                media::ObjectKind::Scenery
            },
            still: true,
            scale: object.scale,
        };
        let draws = map_media.object_draws(&obj, local_time);
        let core = tag
            .and_then(|t| sprite_mgr.scenery_cores.get(&t))
            .copied()
            .unwrap_or_default();
        let media::MediaInstances {
            copy,
            mut own,
            reflection,
        } = map_media.instances(
            scenery::with_slot0_tint(inst, core, map_media.global_tint),
            &draws,
            object.scale,
            map_media.reflection_tint(core),
        );
        if fire_flag != 0
            && let Some(o) = own.as_mut()
        {
            o.flags |= fire_flag;
        }
        if let Some(c) = copy {
            on_billboard(c, None);
        }
        if let Some(o) = own {
            on_billboard(o, None);
        }
        if let Some(r) = reflection {
            on_billboard(r, Some((x, y, object.scale)));
        }
    }
}

pub(crate) fn generate_scenery_billboards_with_options(
    mesh_tag: &MeshTag,
    sprite_mgr: &ClientSpriteManager,
    local_time: i32,
    view: SceneryView<'_>,
    part: SceneryPart,
    fire_enhanced: bool,
    compute_shadows: bool,
) -> (
    Vec<BillboardInstance>,
    Vec<ReflectionRipple>,
    Vec<ObjectShadow>,
) {
    let mut instances = Vec::new();
    let mut ripples = Vec::new();
    let mut shadows = Vec::new();
    let map_media = sprite_mgr.scenery_objects.media.as_deref();

    let mut emit = |index: usize, filter_part: bool| {
        emit_scenery_marker(
            mesh_tag,
            sprite_mgr,
            map_media,
            local_time,
            view,
            part,
            filter_part,
            fire_enhanced,
            compute_shadows,
            index,
            |s| shadows.push(s),
            |b, refl| {
                if let Some((x, y, scale)) = refl {
                    ripples.push(ReflectionRipple {
                        index: instances.len(),
                        x,
                        y,
                        scale,
                    });
                }
                instances.push(b);
            },
        );
    };

    if part == SceneryPart::Dynamic {
        let generation = sprite_mgr.scenery_objects.generation;
        let rebuild = sprite_mgr
            .dynamic_scenery
            .borrow()
            .as_ref()
            .is_none_or(|(g, _)| *g != generation);
        if rebuild {
            let has_history = !sprite_mgr.scenery_objects.history.is_empty();
            let mut indices = Vec::new();
            for index in scenery::scenery_marker_indices(mesh_tag) {
                let in_history =
                    has_history && sprite_mgr.scenery_objects.history.contains_key(&index);
                if in_history
                    || scenery_object_shape(mesh_tag, sprite_mgr, index, false)
                        .is_some_and(|(_, v, o)| v.is_dynamic(&o))
                {
                    indices.push(index);
                }
            }
            *sprite_mgr.dynamic_scenery.borrow_mut() = Some((generation, indices));
        }
        let cache = sprite_mgr.dynamic_scenery.borrow();
        if let Some((_, indices)) = cache.as_ref() {
            for &index in indices {
                emit(index, false);
            }
        }
    } else {
        for index in scenery::scenery_marker_indices(mesh_tag) {
            emit(index, true);
        }
    }

    if part != SceneryPart::Dynamic {
        debug!(
            "Constructed {} {part:?} scenery billboard instances from original tags ({} reflections)",
            instances.len(),
            ripples.len()
        );
    }
    (instances, ripples, shadows)
}

#[derive(Clone, Copy, Default)]
struct MarkerBillboards {
    items: [BillboardInstance; 3],
    len: u8,
}

impl MarkerBillboards {
    fn push(&mut self, inst: BillboardInstance) {
        let idx = usize::from(self.len);
        self.items[idx] = inst;
        self.len += 1;
    }

    fn as_slice(&self) -> &[BillboardInstance] {
        &self.items[..usize::from(self.len)]
    }
}

impl PartialEq for MarkerBillboards {
    fn eq(&self, other: &Self) -> bool {
        self.as_slice() == other.as_slice()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct MarkerRipple {
    local_index: u8,
    x: i32,
    y: i32,
    scale: u16,
}

#[derive(Clone, Default)]
struct StaticMarkerSlot {
    billboards: MarkerBillboards,
    ripple: Option<MarkerRipple>,
    shadow: Option<ObjectShadow>,
}

fn opt_same_shadow(a: &Option<ObjectShadow>, b: &Option<ObjectShadow>) -> bool {
    match (a, b) {
        (None, None) => true,
        (Some(x), Some(y)) => x.same_shadow(y),
        _ => false,
    }
}

fn opt_has_lighten(s: &Option<ObjectShadow>) -> bool {
    s.as_ref().is_some_and(ObjectShadow::is_lighten)
}

fn build_static_marker_slot(
    mesh_tag: &MeshTag,
    sprite_mgr: &ClientSpriteManager,
    map_media: Option<&media::MapMedia>,
    view: SceneryView<'_>,
    fire_enhanced: bool,
    compute_shadows: bool,
    index: usize,
) -> StaticMarkerSlot {
    let mut slot = StaticMarkerSlot::default();
    emit_scenery_marker(
        mesh_tag,
        sprite_mgr,
        map_media,
        0,
        view,
        SceneryPart::Static,
        true,
        fire_enhanced,
        compute_shadows,
        index,
        |s| slot.shadow = Some(s),
        |b, refl| {
            if let Some((x, y, scale)) = refl {
                slot.ripple = Some(MarkerRipple {
                    local_index: slot.billboards.len,
                    x,
                    y,
                    scale,
                });
            }
            slot.billboards.push(b);
        },
    );
    slot
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct StaticSceneryConfigKey {
    mesh_id: mandrake_common::FourCC,
    marker_count: usize,
    fire_enhanced: bool,
    media_ptr: usize,
    media_revision: u64,
}

impl StaticSceneryConfigKey {
    fn of(
        mesh_tag: &MeshTag,
        sprite_mgr: &ClientSpriteManager,
        fire_enhanced: bool,
        media_revision: u64,
    ) -> Self {
        let media_ptr = sprite_mgr
            .scenery_objects
            .media
            .as_deref()
            .map_or(0, |m| m as *const _ as usize);
        Self {
            mesh_id: mesh_tag.mesh_id,
            marker_count: mesh_tag.markers.len(),
            fire_enhanced,
            media_ptr,
            media_revision,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct StaticSceneryRefreshOutcome {
    pub(crate) billboards_changed: bool,
    pub(crate) ripples_updated: bool,
    pub(crate) shadows_changed: bool,
    pub(crate) lighten_shadows_changed: bool,
}

pub(crate) struct StaticSceneryRefreshInput<'a> {
    pub(crate) mesh_tag: &'a MeshTag,
    pub(crate) connectors: &'a MeshConnectorList,
    pub(crate) sprite_mgr: &'a mut ClientSpriteManager,
    pub(crate) animator: &'a scenery::SceneryAnimator,
    pub(crate) local_time: i32,
    pub(crate) camera_eye: [f32; 3],
    pub(crate) fire_enhanced: bool,
    pub(crate) media_revision: u64,
    pub(crate) landscape_size: Option<(u32, u32)>,
}

#[derive(Default)]
pub(crate) struct StaticSceneryCache {
    config: Option<StaticSceneryConfigKey>,
    marker_to_slot: Vec<u32>,
    scenery_markers: Vec<usize>,
    slots: Vec<StaticMarkerSlot>,
    connector_markers: crate::fast_hash::FxHashSet<usize>,
    connector_billboards: Vec<BillboardInstance>,
    dirty_scratch: Vec<usize>,
}

impl StaticSceneryCache {
    pub(crate) fn invalidate(&mut self) {
        self.config = None;
    }

    fn collect_connector_markers(
        mesh_tag: &MeshTag,
        connectors: &MeshConnectorList,
    ) -> crate::fast_hash::FxHashSet<usize> {
        let mut out = crate::fast_hash::FxHashSet::default();
        if connectors.connectors.is_empty() {
            return out;
        }
        let mut wanted_ids = crate::fast_hash::FxHashSet::default();
        for chain in &connectors.connectors {
            for &id in &chain.marker_identifiers {
                if id != -1 {
                    wanted_ids.insert(id);
                }
            }
        }
        if wanted_ids.is_empty() {
            return out;
        }
        for index in scenery::scenery_marker_indices(mesh_tag) {
            if wanted_ids.contains(&mesh_tag.markers[index].marker_id) {
                out.insert(index);
            }
        }
        out
    }

    fn build_marker_index_tables(mesh_tag: &MeshTag) -> (Vec<u32>, Vec<usize>) {
        let mut marker_to_slot = vec![u32::MAX; mesh_tag.markers.len()];
        let scenery_markers: Vec<usize> = scenery::scenery_marker_indices(mesh_tag).collect();
        for (slot_idx, &marker_idx) in scenery_markers.iter().enumerate() {
            marker_to_slot[marker_idx] = slot_idx as u32;
        }
        (marker_to_slot, scenery_markers)
    }

    fn assemble_billboards_and_ripples(
        &self,
        billboards: &mut Vec<BillboardInstance>,
        ripples: &mut Vec<ReflectionRipple>,
        map_media: Option<&media::MapMedia>,
        local_time: i32,
    ) {
        billboards.clear();
        ripples.clear();
        for slot in &self.slots {
            let base = billboards.len();
            if let Some(r) = slot.ripple {
                ripples.push(ReflectionRipple {
                    index: base + usize::from(r.local_index),
                    x: r.x,
                    y: r.y,
                    scale: r.scale,
                });
            }
            billboards.extend_from_slice(slot.billboards.as_slice());
        }
        billboards.extend_from_slice(&self.connector_billboards);
        if !ripples.is_empty()
            && let Some(media) = map_media
        {
            apply_reflection_ripples(billboards, ripples, media, local_time);
        }
    }

    fn assemble_shadows(&self, shadows: &mut Vec<ObjectShadow>) {
        shadows.clear();
        for slot in &self.slots {
            if let Some(s) = &slot.shadow {
                shadows.push(s.clone());
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn build_initial(
        mesh_tag: &MeshTag,
        connectors: &MeshConnectorList,
        sprite_mgr: &mut ClientSpriteManager,
        animator: &scenery::SceneryAnimator,
        local_time: i32,
        camera_eye: [f32; 3],
        fire_enhanced: bool,
        media_revision: u64,
    ) -> (
        Self,
        Vec<BillboardInstance>,
        Vec<ReflectionRipple>,
        Vec<ObjectShadow>,
    ) {
        sprite_mgr.scenery_objects.clear_dirty_markers();
        let config =
            StaticSceneryConfigKey::of(mesh_tag, sprite_mgr, fire_enhanced, media_revision);
        let (marker_to_slot, scenery_markers) = Self::build_marker_index_tables(mesh_tag);
        let view = SceneryView::new(mesh_tag, camera_eye, animator, 0);
        let map_media = sprite_mgr.scenery_objects.media.as_deref();
        let slots: Vec<StaticMarkerSlot> = scenery_markers
            .iter()
            .map(|&index| {
                build_static_marker_slot(
                    mesh_tag,
                    sprite_mgr,
                    map_media,
                    view,
                    fire_enhanced,
                    true,
                    index,
                )
            })
            .collect();
        let connector_markers = Self::collect_connector_markers(mesh_tag, connectors);
        let connector_billboards = generate_connector_billboards(mesh_tag, connectors, sprite_mgr);
        let cache = Self {
            config: Some(config),
            marker_to_slot,
            scenery_markers,
            slots,
            connector_markers,
            connector_billboards,
            dirty_scratch: Vec::new(),
        };
        let mut billboards = Vec::new();
        let mut ripples = Vec::new();
        let mut shadows = Vec::new();
        cache.assemble_billboards_and_ripples(&mut billboards, &mut ripples, map_media, local_time);
        cache.assemble_shadows(&mut shadows);
        debug!(
            "Constructed {} Static scenery billboard instances from original tags ({} reflections)",
            billboards
                .len()
                .saturating_sub(cache.connector_billboards.len()),
            ripples.len()
        );
        (cache, billboards, ripples, shadows)
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn rebuild_billboards_for_hd_upgrade(
        &mut self,
        mesh_tag: &MeshTag,
        connectors: &MeshConnectorList,
        sprite_mgr: &ClientSpriteManager,
        animator: &scenery::SceneryAnimator,
        local_time: i32,
        camera_eye: [f32; 3],
        fire_enhanced: bool,
        media_revision: u64,
        billboards: &mut Vec<BillboardInstance>,
        ripples: &mut Vec<ReflectionRipple>,
    ) {
        let view = SceneryView::new(mesh_tag, camera_eye, animator, 0);
        let map_media = sprite_mgr.scenery_objects.media.as_deref();
        if self.config.is_some()
            && self.marker_to_slot.len() == mesh_tag.markers.len()
            && self.slots.len() == self.scenery_markers.len()
        {
            for (&index, slot) in self.scenery_markers.iter().zip(self.slots.iter_mut()) {
                let updated = build_static_marker_slot(
                    mesh_tag,
                    sprite_mgr,
                    map_media,
                    view,
                    fire_enhanced,
                    false,
                    index,
                );
                slot.billboards = updated.billboards;
                slot.ripple = updated.ripple;
            }
            self.connector_markers = Self::collect_connector_markers(mesh_tag, connectors);
            self.connector_billboards =
                generate_connector_billboards(mesh_tag, connectors, sprite_mgr);
            self.config = Some(StaticSceneryConfigKey::of(
                mesh_tag,
                sprite_mgr,
                fire_enhanced,
                media_revision,
            ));
            self.assemble_billboards_and_ripples(billboards, ripples, map_media, local_time);
        } else {
            let (mut built_billboards, built_ripples, _) = generate_scenery_billboards_with_options(
                mesh_tag,
                sprite_mgr,
                local_time,
                view,
                SceneryPart::Static,
                fire_enhanced,
                false,
            );
            built_billboards.extend(generate_connector_billboards(
                mesh_tag, connectors, sprite_mgr,
            ));
            *billboards = built_billboards;
            *ripples = built_ripples;
        }
    }

    pub(crate) fn refresh(
        &mut self,
        input: StaticSceneryRefreshInput<'_>,
        scenery_billboards: &mut Vec<BillboardInstance>,
        scenery_ripples: &mut Vec<ReflectionRipple>,
        static_shadows: &mut Vec<ObjectShadow>,
        scenery_shadow_rects: &mut Vec<mandrake_view::landscape::PixelRect>,
    ) -> StaticSceneryRefreshOutcome {
        let desired = StaticSceneryConfigKey::of(
            input.mesh_tag,
            input.sprite_mgr,
            input.fire_enhanced,
            input.media_revision,
        );
        let view = SceneryView::new(input.mesh_tag, input.camera_eye, input.animator, 0);

        if self.config != Some(desired) {
            input.sprite_mgr.scenery_objects.clear_dirty_markers();
            let map_media = input.sprite_mgr.scenery_objects.media.as_deref();
            let (marker_to_slot, scenery_markers) = Self::build_marker_index_tables(input.mesh_tag);
            let new_slots: Vec<StaticMarkerSlot> = scenery_markers
                .iter()
                .map(|&index| {
                    build_static_marker_slot(
                        input.mesh_tag,
                        input.sprite_mgr,
                        map_media,
                        view,
                        input.fire_enhanced,
                        true,
                        index,
                    )
                })
                .collect();

            let mut shadows_changed = false;
            let mut lighten_shadows_changed = false;
            if self.slots.len() == new_slots.len() && self.scenery_markers == scenery_markers {
                let mut gone_rects = Vec::new();
                let mut came_rects = Vec::new();
                for (old_slot, new_slot) in self.slots.iter().zip(&new_slots) {
                    if !opt_same_shadow(&old_slot.shadow, &new_slot.shadow) {
                        shadows_changed = true;
                        lighten_shadows_changed |=
                            opt_has_lighten(&old_slot.shadow) || opt_has_lighten(&new_slot.shadow);
                        if let Some((w, h)) = input.landscape_size {
                            if let Some(r) = old_slot
                                .shadow
                                .as_ref()
                                .and_then(|s| s.overlay().pixel_rect(w, h))
                            {
                                gone_rects.push(r);
                            }
                            if let Some(r) = new_slot
                                .shadow
                                .as_ref()
                                .and_then(|s| s.overlay().pixel_rect(w, h))
                            {
                                came_rects.push(r);
                            }
                        }
                    }
                }
                scenery_shadow_rects.extend(gone_rects);
                scenery_shadow_rects.extend(came_rects);
            } else {
                let new_shadows: Vec<ObjectShadow> =
                    new_slots.iter().filter_map(|s| s.shadow.clone()).collect();
                let same_all = static_shadows.len() == new_shadows.len()
                    && static_shadows
                        .iter()
                        .zip(&new_shadows)
                        .all(|(a, b)| a.same_shadow(b));
                if !same_all {
                    shadows_changed = true;
                    lighten_shadows_changed = true;
                    if let Some((w, h)) = input.landscape_size {
                        scenery_shadow_rects.extend(changed_shadow_rects(
                            static_shadows,
                            &new_shadows,
                            (w, h),
                        ));
                    }
                }
            }

            self.marker_to_slot = marker_to_slot;
            self.scenery_markers = scenery_markers;
            self.slots = new_slots;
            self.connector_markers =
                Self::collect_connector_markers(input.mesh_tag, input.connectors);
            self.connector_billboards =
                generate_connector_billboards(input.mesh_tag, input.connectors, input.sprite_mgr);
            self.config = Some(desired);
            self.assemble_billboards_and_ripples(
                scenery_billboards,
                scenery_ripples,
                map_media,
                input.local_time,
            );
            if shadows_changed {
                self.assemble_shadows(static_shadows);
            }
            return StaticSceneryRefreshOutcome {
                billboards_changed: true,
                ripples_updated: true,
                shadows_changed,
                lighten_shadows_changed,
            };
        }

        let mut dirty = std::mem::take(&mut self.dirty_scratch);
        input
            .sprite_mgr
            .scenery_objects
            .take_dirty_markers_sorted(&mut dirty);
        let map_media = input.sprite_mgr.scenery_objects.media.as_deref();

        let mut billboards_changed = false;
        let mut ripples_changed = false;
        let mut shadows_changed = false;
        let mut lighten_shadows_changed = false;
        let mut connectors_dirty = false;
        let mut gone_rects = Vec::new();
        let mut came_rects = Vec::new();

        for &marker_index in &dirty {
            let Some(&slot_idx) = self
                .marker_to_slot
                .get(marker_index)
                .filter(|&&s| s != u32::MAX)
            else {
                continue;
            };
            if !self.connector_markers.is_empty() && self.connector_markers.contains(&marker_index)
            {
                connectors_dirty = true;
            }
            let new_slot = build_static_marker_slot(
                input.mesh_tag,
                input.sprite_mgr,
                map_media,
                view,
                input.fire_enhanced,
                true,
                marker_index,
            );
            let old_slot = &self.slots[slot_idx as usize];
            if !opt_same_shadow(&old_slot.shadow, &new_slot.shadow) {
                shadows_changed = true;
                lighten_shadows_changed |=
                    opt_has_lighten(&old_slot.shadow) || opt_has_lighten(&new_slot.shadow);
                if let Some((w, h)) = input.landscape_size {
                    if let Some(r) = old_slot
                        .shadow
                        .as_ref()
                        .and_then(|s| s.overlay().pixel_rect(w, h))
                    {
                        gone_rects.push(r);
                    }
                    if let Some(r) = new_slot
                        .shadow
                        .as_ref()
                        .and_then(|s| s.overlay().pixel_rect(w, h))
                    {
                        came_rects.push(r);
                    }
                }
            }
            if old_slot.ripple != new_slot.ripple
                || old_slot.billboards.len != new_slot.billboards.len
            {
                ripples_changed = true;
            }
            if old_slot.billboards != new_slot.billboards {
                billboards_changed = true;
            }
            self.slots[slot_idx as usize] = new_slot;
        }
        self.dirty_scratch = dirty;

        if connectors_dirty {
            let new_connectors =
                generate_connector_billboards(input.mesh_tag, input.connectors, input.sprite_mgr);
            if new_connectors != self.connector_billboards {
                self.connector_billboards = new_connectors;
                billboards_changed = true;
            }
        }

        let rebuild_billboards = billboards_changed || ripples_changed;
        let mut ripples_updated = false;
        if rebuild_billboards {
            self.assemble_billboards_and_ripples(
                scenery_billboards,
                scenery_ripples,
                map_media,
                input.local_time,
            );
            ripples_updated = true;
        } else if !scenery_ripples.is_empty()
            && let Some(media) = map_media
        {
            apply_reflection_ripples(scenery_billboards, scenery_ripples, media, input.local_time);
            ripples_updated = true;
        }

        if shadows_changed {
            scenery_shadow_rects.extend(gone_rects);
            scenery_shadow_rects.extend(came_rects);
            self.assemble_shadows(static_shadows);
        }

        StaticSceneryRefreshOutcome {
            billboards_changed: rebuild_billboards,
            ripples_updated,
            shadows_changed,
            lighten_shadows_changed,
        }
    }
}

pub(crate) fn refresh_static_scenery(
    rig: &mut Myth2RenderRig,
    mesh_tag: &MeshTag,
    connectors: &MeshConnectorList,
    sim: &mandrake_sim::Simulation,
    local_time: i32,
    camera_eye: [f32; 3],
) {
    let start = Instant::now();
    let landscape_size = rig.landscape.as_ref().map(|(t, _)| (t.width, t.height));
    let fire_enhanced = rig.fire.is_some();
    let media_revision = rig.media_revision();
    let outcome = rig.static_scenery_cache.refresh(
        StaticSceneryRefreshInput {
            mesh_tag,
            connectors,
            sprite_mgr: &mut rig.sprite_mgr,
            animator: &rig.scenery_animator,
            local_time,
            camera_eye,
            fire_enhanced,
            media_revision,
            landscape_size,
        },
        &mut rig.scenery_billboards,
        &mut rig.scenery_ripples,
        &mut rig.static_shadows,
        &mut rig.scenery_shadow_rects,
    );
    if outcome.ripples_updated {
        rig.note_static_ripples_updated(local_time);
    }
    if outcome.billboards_changed {
        rig.on_static_scenery_rebuilt(mesh_tag);
    }
    if outcome.shadows_changed {
        rig.invalidate_static_shadow_grid();
        if outcome.lighten_shadows_changed {
            rig.static_lights =
                crate::lighting::extract_static_torch_lights(&rig.static_shadows, sim, mesh_tag);
        }
    }
    if outcome.billboards_changed || outcome.shadows_changed {
        info!(
            "Scenery changed: {} static billboards rebuilt in {:?}",
            rig.scenery_billboards.len(),
            start.elapsed()
        );
    }
}

type ShadowBucketKey = (i32, i32, u16, u16, u16, u32);
type ShadowBucketMap<'a> = crate::fast_hash::FxHashMap<ShadowBucketKey, Vec<&'a ObjectShadow>>;

fn shadow_bucket_key(s: &ObjectShadow) -> ShadowBucketKey {
    (
        s.x,
        s.y,
        s.intensity,
        s.shadow.width,
        s.shadow.height,
        s.shadow.flags,
    )
}

fn changed_shadow_rects(
    old: &[ObjectShadow],
    new: &[ObjectShadow],
    (map_w, map_h): (u32, u32),
) -> Vec<mandrake_view::landscape::PixelRect> {
    let mut old_by_key = ShadowBucketMap::default();
    for s in old {
        old_by_key.entry(shadow_bucket_key(s)).or_default().push(s);
    }
    let mut new_by_key = ShadowBucketMap::default();
    for s in new {
        new_by_key.entry(shadow_bucket_key(s)).or_default().push(s);
    }
    let contains = |map: &ShadowBucketMap<'_>, target: &ObjectShadow| {
        map.get(&shadow_bucket_key(target))
            .is_some_and(|list| list.iter().any(|s| s.same_shadow(target)))
    };
    let gone = old.iter().filter(|s| !contains(&new_by_key, s));
    let came = new.iter().filter(|s| !contains(&old_by_key, s));
    gone.chain(came)
        .filter_map(|s| s.overlay().pixel_rect(map_w, map_h))
        .collect()
}

fn connector_attach_point(
    mesh_tag: &MeshTag,
    sprite_mgr: &ClientSpriteManager,
    definition: &ConnectorTag,
    marker_identifier: i16,
) -> Option<[f32; 3]> {
    if marker_identifier == -1 {
        return None;
    }
    let index = scenery::scenery_marker_indices(mesh_tag)
        .find(|&i| mesh_tag.markers[i].marker_id == marker_identifier)?;
    let (marker, visual, object) = scenery_object_shape(mesh_tag, sprite_mgr, index, false)?;
    let scaled = |bound: i16| ((i32::from(bound) * i32::from(object.scale)) >> 8) as i16;
    let bounds = visual.object_bounds;
    let sum = i32::from(scaled(bounds.bottom)) + i32::from(scaled(bounds.top));
    let height = (sum * i32::from(definition.height_fraction)) >> 8;

    let (wx, _my, wz) = mesh_tag.marker_world_position(marker, 1.0);
    let wy = (marker.z + height) as f32 / MarkerEntry::WORLD_ONE;
    Some([wx, wy, wz])
}

pub(crate) fn generate_connector_billboards(
    mesh_tag: &MeshTag,
    connectors: &MeshConnectorList,
    sprite_mgr: &ClientSpriteManager,
) -> Vec<BillboardInstance> {
    let mut instances = Vec::new();
    let Some(visual) = &sprite_mgr.connector_visual else {
        return instances;
    };
    let Some(frame) = sprite_mgr.atlas.frame(visual.frame_index) else {
        return instances;
    };

    let mut span_count = 0usize;
    for chain in &connectors.connectors {
        let points: Vec<Option<[f32; 3]>> = chain
            .marker_identifiers
            .iter()
            .map(|&id| connector_attach_point(mesh_tag, sprite_mgr, &visual.definition, id))
            .collect();

        for (i, j) in connector_chain_spans(&points) {
            let (Some(p0), Some(p1)) = (points[i], points[j]) else {
                continue;
            };
            let strip =
                ConnectorStrip::from_atlas_frame(frame, visual.rect, MarkerEntry::WORLD_ONE);
            let d = ((p1[0] - p0[0]).powi(2) + (p1[1] - p0[1]).powi(2) + (p1[2] - p0[2]).powi(2))
                .sqrt();
            let segments = visual.definition.segment_count(d);
            instances.extend(connector_span_instances(p0, p1, segments, &strip));
            span_count += 1;
        }
    }

    info!(
        "Constructed {} connector wire spans ({} strip quads) from {} mesh connector chains",
        span_count,
        instances.len(),
        connectors.connectors.len()
    );
    instances
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    #[test]
    fn object_shadow_origin_recovers_world_position() {
        let shadow = ShadowSprite {
            flags: 1,
            offset_x: 32 << 16,
            offset_y: -18 << 16,
            width: 64,
            height: 64,
            pixels: Arc::from([0u8; 4]),
        };
        let placed = ObjectShadow::at((12_345, 67_890), 0x8000, &shadow);
        assert_ne!((placed.x, placed.y), (12_345, 67_890));
        assert_eq!(placed.origin(), (12_345, 67_890));
    }

    #[test]
    fn baked_shadow_scale_attenuates_darken_and_preserves_lighten() {
        assert_eq!(baked_shadow_scale_for_sun(None), 256);
        assert_eq!(baked_shadow_scale_for_sun(Some(0.0)), 256);
        assert_eq!(baked_shadow_scale_for_sun(Some(f32::NAN)), 256);
        let mid = baked_shadow_scale_for_sun(Some(0.16));
        let daylight = baked_shadow_scale_for_sun(Some(0.32));
        let full = baked_shadow_scale_for_sun(Some(1.0));
        assert_eq!(mid, 148);
        assert_eq!(daylight, 41);
        assert_eq!(full, 41);
        assert_eq!(baked_shadow_scale_for_sun(Some(2.0)), full);

        let darken_sprite = ShadowSprite {
            flags: 0,
            offset_x: 0,
            offset_y: 0,
            width: 8,
            height: 8,
            pixels: Arc::from([128u8; 64]),
        };
        let lighten_sprite = ShadowSprite {
            flags: 1,
            ..darken_sprite.clone()
        };
        let darken = ObjectShadow::at((0, 0), 0x8000, &darken_sprite);
        let lighten = ObjectShadow::at((0, 0), 0x8000, &lighten_sprite);

        assert_eq!(darken.overlay().mode, OverlayMode::Darken);
        assert_eq!(lighten.overlay().mode, OverlayMode::Lighten);

        assert_eq!(darken.overlay_scaled(256).intensity, 0x8000);
        assert_eq!(
            darken.overlay_scaled(full).intensity,
            ((0x8000u32 * u32::from(full)) >> 8) as u16
        );
        assert!(darken.overlay_scaled(full).intensity < darken.overlay_scaled(mid).intensity);
        assert_eq!(lighten.overlay_scaled(full).intensity, 0x8000);
        assert_eq!(lighten.overlay_scaled(0).intensity, 0x8000);
    }

    #[test]
    fn same_shadow_and_changed_shadow_rects_match_without_pixel_siphash() {
        let pixels_a: Arc<[u8]> = Arc::from([10u8, 20, 30, 40]);
        let pixels_a_dup: Arc<[u8]> = Arc::from([10u8, 20, 30, 40]);
        let pixels_b: Arc<[u8]> = Arc::from([10u8, 20, 30, 99]);

        let make = |x: i32, y: i32, pixels: Arc<[u8]>| ObjectShadow {
            x,
            y,
            intensity: 0x8000,
            shadow: ShadowSprite {
                flags: 0,
                offset_x: 0,
                offset_y: 0,
                width: 2,
                height: 2,
                pixels,
            },
        };

        let s1 = make(64 * 10, 64 * 12, Arc::clone(&pixels_a));
        let s1_same_arc = make(64 * 10, 64 * 12, Arc::clone(&pixels_a));
        let s1_dup_arc = make(64 * 10, 64 * 12, pixels_a_dup);
        let s1_diff_px = make(64 * 10, 64 * 12, pixels_b);
        let s2 = make(64 * 30, 64 * 40, pixels_a);

        assert!(s1.same_shadow(&s1_same_arc));
        assert!(s1.same_shadow(&s1_dup_arc));
        assert!(!s1.same_shadow(&s1_diff_px));
        assert!(!s1.same_shadow(&s2));

        assert!(
            changed_shadow_rects(
                &[s1.clone(), s2.clone()],
                &[s1_dup_arc, s2.clone()],
                (128, 128)
            )
            .is_empty()
        );

        let rects = changed_shadow_rects(
            &[s1.clone(), s2.clone()],
            std::slice::from_ref(&s1_diff_px),
            (128, 128),
        );
        let expected = vec![
            s1.overlay().pixel_rect(128, 128).unwrap(),
            s2.overlay().pixel_rect(128, 128).unwrap(),
            s1_diff_px.overlay().pixel_rect(128, 128).unwrap(),
        ];
        assert_eq!(rects, expected);
    }

    fn build_synthetic_flag_archive(
        scen_flag: mandrake_common::FourCC,
        core_flag: mandrake_common::FourCC,
        coll_flag: mandrake_common::FourCC,
        scen_tree: mandrake_common::FourCC,
        scen_bush: mandrake_common::FourCC,
        scen_torch: mandrake_common::FourCC,
        conn_id: mandrake_common::FourCC,
    ) -> mandrake_tag::TagArchive {
        use mandrake_tag::tfl::gor::GorTagHeader;

        let hdr = mandrake_tag::CollectionTag::HEADER_SIZE;
        let clut_off = 0usize;
        let hue_off = 0x820usize;
        let bref_off = 0x8a0usize;
        let binst_off = 0xa20usize;
        let seq_off = 0xae0usize;
        let shd_off = 0xbe0usize;
        let bmp0_off = 0xc20usize;
        let bmp_stride = 0x38usize;
        let seq0_data_off = bmp0_off + 3 * bmp_stride;
        let seq1_data_off = seq0_data_off + 64 + 2 * 48;
        let total_body = seq1_data_off + 64 + 48;

        let mut coll = vec![0u8; hdr + total_body];
        coll[0x06..0x08].copy_from_slice(&4i16.to_be_bytes());
        coll[0x40..0x44].copy_from_slice(&1u32.to_be_bytes());
        coll[0x44..0x48].copy_from_slice(&(clut_off as u32).to_be_bytes());
        coll[0x50..0x54].copy_from_slice(&1i32.to_be_bytes());
        coll[0x54..0x58].copy_from_slice(&(hue_off as i32).to_be_bytes());
        coll[0x60..0x64].copy_from_slice(&3i32.to_be_bytes());
        coll[0x64..0x68].copy_from_slice(&(bref_off as i32).to_be_bytes());
        coll[0x70..0x74].copy_from_slice(&3i32.to_be_bytes());
        coll[0x74..0x78].copy_from_slice(&(binst_off as i32).to_be_bytes());
        coll[0x80..0x84].copy_from_slice(&2i32.to_be_bytes());
        coll[0x84..0x88].copy_from_slice(&(seq_off as i32).to_be_bytes());
        coll[0x90..0x94].copy_from_slice(&2u32.to_be_bytes());
        coll[0x94..0x98].copy_from_slice(&(shd_off as u32).to_be_bytes());

        coll[hdr + clut_off..hdr + clut_off + 4].copy_from_slice(&256i32.to_be_bytes());
        for i in 1..256usize {
            let e = hdr + clut_off + 0x20 + i * 8;
            let v = (i as u16) << 8;
            coll[e..e + 2].copy_from_slice(&v.to_be_bytes());
            coll[e + 2..e + 4].copy_from_slice(&(v / 2).to_be_bytes());
            coll[e + 4..e + 6].copy_from_slice(&(v / 4).to_be_bytes());
        }
        let e1 = hdr + clut_off + 0x20 + 8;
        coll[e1..e1 + 2].copy_from_slice(&0xf000u16.to_be_bytes());
        coll[e1 + 2..e1 + 4].copy_from_slice(&0x2000u16.to_be_bytes());
        coll[e1 + 4..e1 + 6].copy_from_slice(&0x2000u16.to_be_bytes());

        let hc = hdr + hue_off;
        coll[hc + 0x40..hc + 0x42].copy_from_slice(&0u16.to_be_bytes());
        coll[hc + 0x42..hc + 0x44].copy_from_slice(&0xffffu16.to_be_bytes());
        coll[hc + 0x44] = 0xff;
        coll[hc + 0x68..hc + 0x6a].copy_from_slice(&1u16.to_be_bytes());

        let bmp_pixels = [[1u8, 1, 1, 1], [2u8, 2, 2, 2], [64u8, 128, 128, 64]];
        for (bi, px) in bmp_pixels.iter().enumerate() {
            let ro = hdr + bref_off + bi * 128;
            let boff = (bmp0_off + bi * bmp_stride) as i32;
            coll[ro + 0x40..ro + 0x44].copy_from_slice(&boff.to_be_bytes());
            coll[ro + 0x44..ro + 0x48].copy_from_slice(&(bmp_stride as i32).to_be_bytes());
            coll[ro + 0x4c..ro + 0x50].copy_from_slice(&((2u32 << 16) | 2u32).to_be_bytes());

            let bo = hdr + boff as usize;
            coll[bo..bo + 2].copy_from_slice(&2i16.to_be_bytes());
            coll[bo + 2..bo + 4].copy_from_slice(&2i16.to_be_bytes());
            coll[bo + 6..bo + 8].copy_from_slice(&0x0022u16.to_be_bytes());
            coll[bo + 0x34..bo + 0x38].copy_from_slice(px);

            let io = hdr + binst_off + bi * 64;
            coll[io + 12..io + 14].copy_from_slice(&1i16.to_be_bytes());
            coll[io + 14..io + 16].copy_from_slice(&2i16.to_be_bytes());
            coll[io + 28..io + 30].copy_from_slice(&(bi as i16).to_be_bytes());
        }

        for (si, flags) in [0u32, 1u32].into_iter().enumerate() {
            let so = hdr + shd_off + si * 32;
            coll[so..so + 4].copy_from_slice(&flags.to_be_bytes());
            coll[so + 12..so + 14].copy_from_slice(&2i16.to_be_bytes());
        }

        let sref0 = hdr + seq_off;
        coll[sref0 + 64..sref0 + 68].copy_from_slice(&(seq0_data_off as i32).to_be_bytes());
        let sh0 = hdr + seq0_data_off;
        coll[sh0..sh0 + 4].copy_from_slice(&4u32.to_be_bytes());
        coll[sh0 + 4..sh0 + 6].copy_from_slice(&4i16.to_be_bytes());
        coll[sh0 + 8..sh0 + 10].copy_from_slice(&1i16.to_be_bytes());
        coll[sh0 + 10..sh0 + 12].copy_from_slice(&2i16.to_be_bytes());
        coll[sh0 + 12..sh0 + 14].copy_from_slice(&2i16.to_be_bytes());
        let f0 = sh0 + 64;
        coll[f0..f0 + 2].copy_from_slice(&0i16.to_be_bytes());
        coll[f0 + 46..f0 + 48].copy_from_slice(&0i16.to_be_bytes());
        let f1 = sh0 + 64 + 48;
        coll[f1..f1 + 2].copy_from_slice(&1i16.to_be_bytes());
        coll[f1 + 46..f1 + 48].copy_from_slice(&1i16.to_be_bytes());

        let sref1 = hdr + seq_off + 128;
        coll[sref1 + 64..sref1 + 68].copy_from_slice(&(seq1_data_off as i32).to_be_bytes());
        let sh1 = hdr + seq1_data_off;
        coll[sh1..sh1 + 4].copy_from_slice(&4u32.to_be_bytes());
        coll[sh1 + 4..sh1 + 6].copy_from_slice(&4i16.to_be_bytes());
        coll[sh1 + 8..sh1 + 10].copy_from_slice(&1i16.to_be_bytes());
        coll[sh1 + 10..sh1 + 12].copy_from_slice(&1i16.to_be_bytes());
        coll[sh1 + 12..sh1 + 14].copy_from_slice(&2i16.to_be_bytes());
        let r0 = sh1 + 64;
        coll[r0..r0 + 2].copy_from_slice(&(-1i16).to_be_bytes());
        coll[r0 + 46..r0 + 48].copy_from_slice(&1i16.to_be_bytes());

        let mut core = vec![0u8; 0x180];
        core[0..4].copy_from_slice(&coll_flag.0);
        core[4..6].copy_from_slice(&1i16.to_be_bytes());
        core[8..10].copy_from_slice(&0xf000u16.to_be_bytes());
        core[10..12].copy_from_slice(&0x2000u16.to_be_bytes());
        core[12..14].copy_from_slice(&0x2000u16.to_be_bytes());

        let make_scen = |flags: u32, seq: i16, remains: i16| {
            let mut s = vec![0u8; 128];
            s[0..4].copy_from_slice(&flags.to_be_bytes());
            s[4..8].copy_from_slice(&core_flag.0);
            s[40..42].copy_from_slice(&seq.to_be_bytes());
            s[42..44].copy_from_slice(&remains.to_be_bytes());
            s
        };

        let mut conn = vec![0u8; 32];
        conn[4..8].copy_from_slice(&core_flag.0);
        conn[8..10].copy_from_slice(&0i16.to_be_bytes());
        conn[10..12].copy_from_slice(&192i16.to_be_bytes());
        conn[12..14].copy_from_slice(&256i16.to_be_bytes());
        conn[14..16].copy_from_slice(&(-1i16).to_be_bytes());

        let tag = |group: &[u8; 4], id: mandrake_common::FourCC, bytes: Vec<u8>| {
            (
                GorTagHeader {
                    name: id.to_string(),
                    name_bytes: [0; 32],
                    group: mandrake_common::FourCC::new(*group),
                    id,
                    reserved: 0,
                    version: 1,
                    unknown_2c: 0,
                    flags: 0,
                    offset: 0,
                    size: bytes.len() as u32,
                    user_data: 0,
                },
                bytes,
            )
        };

        let scen_anim = mandrake_common::FourCC::new(*b"anms");
        mandrake_tag::TagArchive::from_tfl_tags(
            "synthetic_scenery",
            vec![
                tag(b".256", coll_flag, coll),
                tag(b"core", core_flag, core),
                tag(b"scen", scen_flag, make_scen(0, 0, -1)),
                tag(b"scen", scen_tree, make_scen(0, 0, 1)),
                tag(b"scen", scen_bush, make_scen(0, 0, 1)),
                tag(b"scen", scen_torch, make_scen(0, 0, 1)),
                tag(
                    b"scen",
                    scen_anim,
                    make_scen(scenery::SCEN_FLAG_ANIMATING, 0, 1),
                ),
                tag(b"conn", conn_id, conn),
            ],
        )
    }

    #[test]
    fn incremental_refresh_static_scenery_matches_full_rebuild_across_mutations() {
        use crate::fast_hash::FxHashMap;
        use crate::myth2_rig::{Myth2RenderRig, RigBuildMode, RigBuildSpec};
        use crate::team_colours::{FlagTables, TeamColours};
        use crate::world_view::ViewScenery;
        use mandrake_common::FourCC;
        use mandrake_tag::collection::TerrainTexture;
        use mandrake_tag::connector::MeshConnector;
        use mandrake_tag::mesh::{MarkerPaletteEntry, MediaCoverage, Myth2Cell};

        let Some((device, queue)) = crate::tests::test_gpu() else {
            return;
        };

        let scen_flag = FourCC::new(*b"flgs");
        let core_flag = FourCC::new(*b"flgc");
        let coll_flag = FourCC::new(*b"flgb");
        let scen_tree = FourCC::new(*b"tres");
        let scen_bush = FourCC::new(*b"bshs");
        let scen_torch = FourCC::new(*b"trcs");
        let conn_id = FourCC::new(*b"wire");
        let archive = build_synthetic_flag_archive(
            scen_flag, core_flag, coll_flag, scen_tree, scen_bush, scen_torch, conn_id,
        );

        let cell_w = 8u16;
        let cell_h = 8u16;
        let mut cells = vec![Myth2Cell::default(); usize::from(cell_w * cell_h)];
        for r in 5..usize::from(cell_h) {
            for c in 0..usize::from(cell_w) {
                let cell = &mut cells[r * usize::from(cell_w) + c];
                cell.physical_height = -16;
                cell.media_height = 0;
                cell.flags = media::CELL_FLAG_MEDIA | media::CELL_FLAG_REFLECTIVE;
            }
        }

        let make_palette = |marker_type: i16, tag_id: FourCC| MarkerPaletteEntry {
            marker_type,
            flags: 0,
            tag_id,
            user_data: [0; 24],
        };
        let palettes = vec![
            make_palette(MarkerPaletteEntry::TYPE_SCENERY, scen_tree),
            make_palette(MarkerPaletteEntry::TYPE_UNIT, FourCC::new(*b"unit")),
            make_palette(MarkerPaletteEntry::TYPE_SCENERY, scen_bush),
            make_palette(MarkerPaletteEntry::TYPE_SCENERY, scen_flag),
            make_palette(MarkerPaletteEntry::TYPE_SCENERY, scen_torch),
            make_palette(MarkerPaletteEntry::TYPE_SCENERY, FourCC::new(*b"anms")),
        ];

        let make_marker =
            |marker_id: i16, marker_type: i16, palette_index: i16, cx: i32, cy: i32| MarkerEntry {
                flags: 0,
                marker_type,
                palette_index,
                marker_id,
                difficulty_flags: 0,
                x: cx * 512 + 256,
                y: cy * 512 + 256,
                z: 0,
                yaw: 0,
                pitch: 0,
                roll: 0,
                type_data: [0; 32],
            };

        let markers = vec![
            make_marker(10, MarkerPaletteEntry::TYPE_SCENERY, 0, 1, 1),
            make_marker(99, MarkerPaletteEntry::TYPE_UNIT, 0, 2, 1),
            make_marker(11, MarkerPaletteEntry::TYPE_SCENERY, 1, 3, 2),
            make_marker(12, MarkerPaletteEntry::TYPE_SCENERY, 0, 2, 6),
            make_marker(13, MarkerPaletteEntry::TYPE_SCENERY, 2, 5, 2),
            make_marker(14, MarkerPaletteEntry::TYPE_SCENERY, 3, 6, 3),
            make_marker(15, MarkerPaletteEntry::TYPE_SCENERY, 4, 4, 4),
        ];

        let mesh_tag = MeshTag {
            mesh_id: FourCC::new(*b"test"),
            landscape_tag: FourCC::new(*b"test"),
            media_tag: FourCC::new(*b"none"),
            submesh_w: 1,
            submesh_h: 1,
            cell_width: cell_w,
            cell_height: cell_h,
            total_cells: u32::from(cell_w * cell_h),
            mesh_offset: 0,
            mesh_size: 0,
            cells,
            palette_count: palettes.len() as u32,
            palette_offset: 0,
            marker_count: markers.len() as u32,
            marker_offset: 0,
            palettes,
            markers,
            string_list_tag: None,
            overhead_tag: None,
            pregame_story_tag: None,
            postgame_tag: None,
            next_mesh_id: None,
            landscape_shading: mandrake_tag::LandscapeShading::default(),
            reverb: None,
        };

        let cov_w = i32::from(cell_w) * 8;
        let cov_h = i32::from(cell_h) * 8;
        let mut map_media = media::MapMedia::load(&[], &mesh_tag, &[]);
        map_media.coverage = MediaCoverage {
            width: cov_w,
            height: cov_h,
            rows: (0..cov_h)
                .map(|py| {
                    if py >= 5 * 8 {
                        vec![-1, cov_w as i16]
                    } else {
                        vec![cov_w as i16]
                    }
                })
                .collect(),
        };
        map_media.ripple_amplitude = 48;
        map_media.ripple_frequency = 0x180;
        let map_media = Arc::new(map_media);

        let intact = scenery::SceneryObject {
            scale: 0x100,
            frame: 0,
            view: 0,
            tick: 0,
            permutation: 0,
            sequence: 0,
            kind: 1,
            flag_team: None,
        };
        let flag_team0 = scenery::SceneryObject {
            kind: 4,
            flag_team: Some(0),
            ..intact
        };
        let torch_lighten = scenery::SceneryObject { frame: 1, ..intact };
        let initial_objects = FxHashMap::from_iter([
            (0usize, intact),
            (2usize, intact),
            (3usize, intact),
            (4usize, flag_team0),
            (5usize, torch_lighten),
            (6usize, intact),
        ]);

        let team_colours = Arc::new(TeamColours {
            flags: Some(FlagTables {
                scenery: scen_flag,
                teams: vec![
                    Some(([0xf000, 0x1000, 0x1000, 0], [0xf000, 0x1000, 0x1000, 0])),
                    Some(([0x1000, 0x2000, 0xf000, 0], [0x1000, 0x2000, 0xf000, 0])),
                ],
            }),
            ..TeamColours::default()
        });

        let scenery_objects = scenery::SceneryObjects {
            objects: Some(initial_objects.clone()),
            media: Some(Arc::clone(&map_media)),
            history: FxHashMap::default(),
            team_colours,
            generation: 0,
            ..scenery::SceneryObjects::default()
        };

        let tex_w = u32::from(cell_w) * 8;
        let tex_h = u32::from(cell_h) * 8;
        let terrain_tex = TerrainTexture {
            width: tex_w,
            height: tex_h,
            color_index: vec![0u8; (tex_w * tex_h) as usize],
            shadow_map: vec![128u8; (tex_w * tex_h) as usize],
            palette16: [[0x8000, 0x8000, 0x8000]; 256],
            color_count: 256,
            blood_remap: None,
        };

        let connectors = MeshConnectorList {
            connector_tag: Some(conn_id),
            connectors: vec![MeshConnector {
                marker_identifiers: vec![10, 11],
            }],
        };
        let sim = mandrake_sim::Simulation::command_line_game(1);
        let eye = [0.0, 12.0, -8.0];

        let make_rig = |objs: scenery::SceneryObjects| {
            Myth2RenderRig::new(
                device.clone(),
                queue.clone(),
                RigBuildSpec {
                    output_size: (64, 64),
                    scene_format: wgpu::TextureFormat::Rgba8UnormSrgb,
                    interface_format: wgpu::TextureFormat::Rgba8UnormSrgb,
                    resolution_scale: 1.0,
                    reflection_soft_edge: false,
                    fire_enhanced: false,
                    ao_config: mandrake_render::GtaoConfig::default(),
                    sun_shadow_strength: None,
                    water: None,
                    terrain_texture: Some(&terrain_tex),
                    water_color_texture: None,
                    landscape_detail: None,
                    detail_textures: false,
                    detail_packs: &[],
                    hd_sprites: false,
                    hd_sprite_packs: &[],
                    async_streaming: false,
                    stream_budget_mb: 8.0,
                    archive: &archive,
                    large_archive: None,
                    mesh_tag: &mesh_tag,
                    connectors: &connectors,
                    interface_collection: None,
                    interface_colors: None,
                    scenery_objects: objs,
                    sim: &sim,
                    camera_eye: eye,
                    mode: RigBuildMode::Incremental,
                    progress: None,
                    m3_map: None,
                },
                None,
            )
        };

        let mut rig_inc = make_rig(scenery_objects.clone());
        let mut rig_full = make_rig(scenery_objects);

        let assert_rigs_match = |inc: &Myth2RenderRig, full: &Myth2RenderRig, step: &str| {
            assert_eq!(
                inc.scenery_billboards, full.scenery_billboards,
                "{step}: scenery_billboards mismatch"
            );
            assert_eq!(
                inc.scenery_ripples, full.scenery_ripples,
                "{step}: scenery_ripples mismatch"
            );
            assert_eq!(
                inc.static_shadows, full.static_shadows,
                "{step}: static_shadows mismatch"
            );
            assert_eq!(
                inc.scenery_shadow_rects, full.scenery_shadow_rects,
                "{step}: scenery_shadow_rects mismatch"
            );
            assert_eq!(
                inc.static_lights.len(),
                full.static_lights.len(),
                "{step}: static_lights mismatch"
            );
        };

        assert_rigs_match(&rig_inc, &rig_full, "initial");
        assert!(!rig_inc.scenery_ripples.is_empty());
        assert_eq!(rig_inc.static_lights.len(), 1);
        assert!(
            rig_inc
                .scenery_billboards
                .iter()
                .any(|b| b.flags & mandrake_view::billboard::BILLBOARD_FLAG_CONNECTOR != 0)
        );

        let mut live = initial_objects;
        let mut deleted = crate::fast_hash::FxHashSet::default();
        let to_views = |live: &FxHashMap<usize, scenery::SceneryObject>,
                        deleted: &crate::fast_hash::FxHashSet<usize>| {
            [0usize, 2, 3, 4, 5, 6]
                .into_iter()
                .map(|m| ViewScenery {
                    marker: m,
                    deleted: deleted.contains(&m),
                    object: live.get(&m).copied().unwrap_or(intact),
                })
                .collect::<Vec<_>>()
        };

        let step_both = |rig_inc: &mut Myth2RenderRig,
                         rig_full: &mut Myth2RenderRig,
                         views: &[ViewScenery],
                         local_time: i32|
         -> bool {
            rig_inc.scenery_shadow_rects.clear();
            rig_full.scenery_shadow_rects.clear();
            let c_inc = rig_inc
                .sprite_mgr
                .scenery_objects
                .follow(views.iter().copied());
            let c_full = rig_full
                .sprite_mgr
                .scenery_objects
                .follow(views.iter().copied());
            assert_eq!(c_inc, c_full);
            if c_inc {
                refresh_static_scenery(rig_inc, &mesh_tag, &connectors, &sim, local_time, eye);
                rig_full.invalidate_static_scenery_cache();
                refresh_static_scenery(rig_full, &mesh_tag, &connectors, &sim, local_time, eye);
            }
            c_inc
        };

        let before_flag_billboards = rig_inc.scenery_billboards.clone();
        let shadows_ptr_before = rig_inc.static_shadows.as_ptr();
        live.insert(
            4,
            scenery::SceneryObject {
                flag_team: Some(1),
                ..flag_team0
            },
        );
        let views = to_views(&live, &deleted);
        assert!(step_both(&mut rig_inc, &mut rig_full, &views, 5));
        assert_ne!(rig_inc.scenery_billboards, before_flag_billboards);
        assert!(rig_inc.scenery_shadow_rects.is_empty());
        assert_eq!(rig_inc.static_shadows.as_ptr(), shadows_ptr_before);
        assert_rigs_match(&rig_inc, &rig_full, "flag_team_change");
        assert!(!step_both(&mut rig_inc, &mut rig_full, &views, 6));

        deleted.insert(0);
        let views = to_views(&live, &deleted);
        assert!(step_both(&mut rig_inc, &mut rig_full, &views, 10));
        assert_eq!(rig_inc.scenery_shadow_rects.len(), 1);
        assert!(
            !rig_inc
                .scenery_billboards
                .iter()
                .any(|b| b.flags & mandrake_view::billboard::BILLBOARD_FLAG_CONNECTOR != 0)
        );
        assert_rigs_match(&rig_inc, &rig_full, "delete_marker_0_tick_t");
        assert!(!step_both(&mut rig_inc, &mut rig_full, &views, 11));

        live.insert(
            2,
            scenery::SceneryObject {
                sequence: 1,
                frame: 0,
                kind: 0,
                ..intact
            },
        );
        let views = to_views(&live, &deleted);
        assert!(step_both(&mut rig_inc, &mut rig_full, &views, 20));
        assert_eq!(rig_inc.scenery_shadow_rects.len(), 1);
        assert_rigs_match(&rig_inc, &rig_full, "bush_remains_tick_t");

        let shadows_ptr_tick_t = rig_inc.static_shadows.as_ptr();
        assert!(step_both(&mut rig_inc, &mut rig_full, &views, 21));
        assert!(rig_inc.scenery_shadow_rects.is_empty());
        assert_eq!(rig_inc.static_shadows.as_ptr(), shadows_ptr_tick_t);
        assert_rigs_match(&rig_inc, &rig_full, "bush_remains_tick_t_plus_1");
        assert!(!step_both(&mut rig_inc, &mut rig_full, &views, 22));

        live.insert(3, scenery::SceneryObject { frame: 1, ..intact });
        live.insert(
            5,
            scenery::SceneryObject {
                sequence: 1,
                frame: 0,
                kind: 0,
                ..intact
            },
        );
        let views = to_views(&live, &deleted);
        assert!(step_both(&mut rig_inc, &mut rig_full, &views, 33));
        assert_rigs_match(&rig_inc, &rig_full, "multi_mutation_tick_t");
        assert!(step_both(&mut rig_inc, &mut rig_full, &views, 34));
        assert_rigs_match(&rig_inc, &rig_full, "multi_mutation_tick_t_plus_1");

        let shadows_ptr_anim = rig_inc.static_shadows.as_ptr();
        live.insert(6, scenery::SceneryObject { frame: 1, ..intact });
        let views = to_views(&live, &deleted);
        assert!(step_both(&mut rig_inc, &mut rig_full, &views, 40));
        assert!(rig_inc.scenery_shadow_rects.is_empty());
        assert_eq!(rig_inc.static_shadows.as_ptr(), shadows_ptr_anim);
        assert_rigs_match(&rig_inc, &rig_full, "dynamic_only_mutation_tick_t");
        assert!(step_both(&mut rig_inc, &mut rig_full, &views, 41));
        assert!(rig_inc.scenery_shadow_rects.is_empty());
        assert_eq!(rig_inc.static_shadows.as_ptr(), shadows_ptr_anim);
        assert_rigs_match(&rig_inc, &rig_full, "dynamic_only_mutation_tick_t_plus_1");

        live.insert(
            6,
            scenery::SceneryObject {
                sequence: 1,
                frame: 0,
                kind: 0,
                ..intact
            },
        );
        let views = to_views(&live, &deleted);
        assert!(step_both(&mut rig_inc, &mut rig_full, &views, 45));
        assert_rigs_match(&rig_inc, &rig_full, "dynamic_to_static_remains_tick_t");
        assert!(step_both(&mut rig_inc, &mut rig_full, &views, 46));
        assert_rigs_match(
            &rig_inc,
            &rig_full,
            "dynamic_to_static_remains_tick_t_plus_1",
        );

        let (mut direct_billboards, direct_ripples, direct_shadows) =
            generate_scenery_billboards_with_fire(
                &mesh_tag,
                &rig_inc.sprite_mgr,
                46,
                SceneryView::new(&mesh_tag, eye, &rig_inc.scenery_animator, 0),
                SceneryPart::Static,
                false,
            );
        direct_billboards.extend(generate_connector_billboards(
            &mesh_tag,
            &connectors,
            &rig_inc.sprite_mgr,
        ));
        assert_eq!(rig_inc.scenery_billboards, direct_billboards);
        assert_eq!(rig_inc.scenery_ripples, direct_ripples);
        assert_eq!(rig_inc.static_shadows, direct_shadows);
    }
}
