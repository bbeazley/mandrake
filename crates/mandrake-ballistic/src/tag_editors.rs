use anyhow::Result;
use egui::{ColorImage, RichText, TextureHandle, TextureOptions, Vec2};
use mandrake_common::FourCC;
use mandrake_tag::m3::{
    GlliTag, GrspTag, LoliTag, M3AmsoTag, M3MediTag, M3TempTag, M3TextTag, M3WindTag,
};
use mandrake_tag::stli::StringListTag;

use crate::catalog::{TagCatalog, TagKey};
use crate::mesh_header_editor::render_tag_picker;
use crate::project::PluginProject;
use crate::theme::BallisticPalette;
use crate::txst_editor::{TxstEditorState, TxstUiAction};

#[path = "gameplay_editors.rs"]
pub mod gameplay_editors;

pub use gameplay_editors::{
    LpgrEditorState, MonsterEditorState, ProjectileEditorState, ProjectileGroupEditorState,
    SceneryEditorState, TagEditUndo, UnitEditorState,
};

const FIXED_ONE: f32 = 65536.0;
const SHORT_FIXED_ONE: f32 = 256.0;
const WU_FIXED_ONE: f32 = 512.0;
const ANGLE_DEG_SCALE: f32 = 360.0 / 65536.0;

pub const MEDI_FLAG_DOES_NOT_REFLECT: u32 = 1 << 0;

pub const MEDI_PROJ_GROUP_LABELS: &[&str] = &[
    "Small Splash",
    "Medium Splash",
    "Large Splash",
    "Bloody Splash",
    "Floating Splash",
    "Steam Splash",
    "Disturbance",
];

pub const AMSO_SOUND_LABELS: &[&str] = &[
    "Background Sound",
    "Random Sound",
    "Extra Sound 3",
    "Extra Sound 4",
    "Extra Sound 5",
    "Extra Sound 6",
];

fn rgb16_to_f32(c: [u16; 3]) -> [f32; 3] {
    [
        f32::from(c[0]) / 65535.0,
        f32::from(c[1]) / 65535.0,
        f32::from(c[2]) / 65535.0,
    ]
}

fn f32_to_rgb16(c: [f32; 3]) -> [u16; 3] {
    [
        (c[0].clamp(0.0, 1.0) * 65535.0).round() as u16,
        (c[1].clamp(0.0, 1.0) * 65535.0).round() as u16,
        (c[2].clamp(0.0, 1.0) * 65535.0).round() as u16,
    ]
}

fn vec3_normalize(v: [f32; 3]) -> [f32; 3] {
    let len = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
    if len <= 1e-6 {
        [0.0, 0.0, 1.0]
    } else {
        [v[0] / len, v[1] / len, v[2] / len]
    }
}

fn dir_to_az_el_deg(v: [f32; 3]) -> (f32, f32) {
    let n = vec3_normalize(v);
    let az = n[1].atan2(n[0]).to_degrees();
    let el = n[2].clamp(-1.0, 1.0).asin().to_degrees();
    (az, el)
}

fn az_el_deg_to_dir(az_deg: f32, el_deg: f32) -> [f32; 3] {
    let az = az_deg.to_radians();
    let el = el_deg.to_radians();
    let cos_el = el.cos();
    [az.cos() * cos_el, az.sin() * cos_el, el.sin()]
}

#[derive(Clone, Debug, PartialEq)]
pub struct LoliFields {
    pub flags: u16,
    pub fade_in_ticks: i16,
    pub sustain_ticks: i16,
    pub fade_out_ticks: i16,
    pub radius_wu: f32,
    pub dim_color: [u16; 3],
    pub dim_color_flags: u16,
    pub bright_color: [u16; 3],
    pub bright_color_flags: u16,
    pub flicker_speed_0: u16,
    pub flicker_speed_1: u16,
    pub flicker_amplitude_0: u16,
    pub flicker_amplitude_1: u16,
    pub jitter_speed: [u16; 3],
    pub jitter_size_wu: [f32; 3],
    pub extension: Option<[u32; 3]>,
}

impl LoliFields {
    pub fn from_tag(tag: &LoliTag) -> Self {
        let flags = (tag.flags >> 16) as u16;
        let fade_in_ticks = (tag.flags & 0xffff) as u16 as i16;
        let radius_raw = ((u32::from(tag.words[2]) << 16) | u32::from(tag.words[3])) as i32;
        Self {
            flags,
            fade_in_ticks,
            sustain_ticks: tag.words[0] as i16,
            fade_out_ticks: tag.words[1] as i16,
            radius_wu: (radius_raw as f32) / WU_FIXED_ONE,
            dim_color: [tag.words[4], tag.words[5], tag.words[6]],
            dim_color_flags: tag.words[7],
            bright_color: [tag.words[8], tag.words[9], tag.words[10]],
            bright_color_flags: tag.words[11],
            flicker_speed_0: tag.words[12],
            flicker_speed_1: tag.words[13],
            flicker_amplitude_0: tag.words[14],
            flicker_amplitude_1: tag.words[15],
            jitter_speed: [tag.words[16], tag.words[18], tag.words[20]],
            jitter_size_wu: [
                f32::from(tag.words[17] as i16) / WU_FIXED_ONE,
                f32::from(tag.words[19] as i16) / WU_FIXED_ONE,
                f32::from(tag.words[21] as i16) / WU_FIXED_ONE,
            ],
            extension: tag.extension,
        }
    }

    pub fn to_tag(&self) -> LoliTag {
        let flags = (u32::from(self.flags) << 16) | u32::from(self.fade_in_ticks as u16);
        let radius_raw = (self.radius_wu * WU_FIXED_ONE).round() as i32 as u32;
        let jitter_fixed = |wu: f32| {
            (wu * WU_FIXED_ONE)
                .round()
                .clamp(f32::from(i16::MIN), f32::from(i16::MAX)) as i16 as u16
        };
        let words = [
            self.sustain_ticks as u16,
            self.fade_out_ticks as u16,
            (radius_raw >> 16) as u16,
            (radius_raw & 0xffff) as u16,
            self.dim_color[0],
            self.dim_color[1],
            self.dim_color[2],
            self.dim_color_flags,
            self.bright_color[0],
            self.bright_color[1],
            self.bright_color[2],
            self.bright_color_flags,
            self.flicker_speed_0,
            self.flicker_speed_1,
            self.flicker_amplitude_0,
            self.flicker_amplitude_1,
            self.jitter_speed[0],
            jitter_fixed(self.jitter_size_wu[0]),
            self.jitter_speed[1],
            jitter_fixed(self.jitter_size_wu[1]),
            self.jitter_speed[2],
            jitter_fixed(self.jitter_size_wu[2]),
        ];
        LoliTag {
            flags,
            words,
            extension: self.extension,
        }
    }
}

#[derive(Clone, Debug)]
pub enum TagEditorAction {
    Apply { bytes: Vec<u8>, status: String },
    Revert,
    CopyToPlugin,
    GrspPickMask { slot_idx: usize },
    Txst(TxstUiAction),
    Error(String),
}

#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct EditorBarClicks {
    pub undo: bool,
    pub redo: bool,
}

pub(crate) fn render_editor_bar_with_undo(
    ui: &mut egui::Ui,
    read_only: bool,
    dirty: bool,
    undo_len: usize,
    redo_len: usize,
    actions: &mut Vec<TagEditorAction>,
    on_apply: impl FnOnce() -> Result<(Vec<u8>, String)>,
) -> EditorBarClicks {
    let palette = BallisticPalette::for_ui(ui);
    let mut clicks = EditorBarClicks::default();
    ui.horizontal_wrapped(|ui| {
        if read_only {
            if ui
                .add(
                    egui::Button::new(
                        RichText::new("Copy to Active Plugin to Edit")
                            .strong()
                            .color(palette.primary_btn_text),
                    )
                    .fill(palette.primary_btn_bg),
                )
                .clicked()
            {
                actions.push(TagEditorAction::CopyToPlugin);
            }
            ui.label(
                RichText::new("Read-only")
                    .small()
                    .color(palette.readonly_banner_text),
            );
        } else {
            let apply_btn = if dirty {
                egui::Button::new(
                    RichText::new("Apply")
                        .strong()
                        .color(palette.primary_btn_text),
                )
                .fill(palette.primary_btn_bg)
            } else {
                egui::Button::new("Apply")
            };
            if ui.add_enabled(dirty, apply_btn).clicked() {
                match on_apply() {
                    Ok((bytes, status)) => actions.push(TagEditorAction::Apply { bytes, status }),
                    Err(e) => actions.push(TagEditorAction::Error(format!("{e}"))),
                }
            }
            if ui.add_enabled(dirty, egui::Button::new("Revert")).clicked() {
                actions.push(TagEditorAction::Revert);
            }
            ui.separator();
            let undo_label = if undo_len > 0 {
                format!("Undo ({undo_len})")
            } else {
                "Undo".to_owned()
            };
            if ui
                .add_enabled(undo_len > 0, egui::Button::new(undo_label))
                .on_hover_text("Undo (Ctrl+Z)")
                .clicked()
            {
                clicks.undo = true;
            }
            let redo_label = if redo_len > 0 {
                format!("Redo ({redo_len})")
            } else {
                "Redo".to_owned()
            };
            if ui
                .add_enabled(redo_len > 0, egui::Button::new(redo_label))
                .on_hover_text("Redo (Ctrl+Y / Ctrl+Shift+Z)")
                .clicked()
            {
                clicks.redo = true;
            }
        }
        if dirty {
            ui.colored_label(palette.status_warn_text, "Modified");
        } else if !read_only {
            ui.label(RichText::new("Saved").small().color(palette.muted_text));
        }
    });
    ui.separator();
    clicks
}

pub struct GlliEditorState {
    pub glli: GlliTag,
    pub undo: TagEditUndo<GlliTag>,
    pub dirty: bool,
    sphere_tex: Option<TextureHandle>,
    sphere_rev: u64,
    rev: u64,
}

impl GlliEditorState {
    pub fn from_bytes(data: &[u8]) -> Result<Self> {
        Ok(Self {
            glli: GlliTag::from_bytes(data)?,
            undo: TagEditUndo::default(),
            dirty: false,
            sphere_tex: None,
            sphere_rev: 0,
            rev: 1,
        })
    }

    pub fn undo(&mut self) -> bool {
        if self.undo.undo(&mut self.glli) {
            self.dirty = true;
            self.rev = self.rev.wrapping_add(1);
            true
        } else {
            false
        }
    }

    pub fn redo(&mut self) -> bool {
        if self.undo.redo(&mut self.glli) {
            self.dirty = true;
            self.rev = self.rev.wrapping_add(1);
            true
        } else {
            false
        }
    }

    fn build_sphere_preview(&self) -> ColorImage {
        const SIZE: usize = 96;
        let amb = rgb16_to_f32([
            self.glli.colors[0][0],
            self.glli.colors[0][1],
            self.glli.colors[0][2],
        ]);
        let sky = rgb16_to_f32([
            self.glli.colors[1][0],
            self.glli.colors[1][1],
            self.glli.colors[1][2],
        ]);
        let key = rgb16_to_f32([
            self.glli.colors[2][0],
            self.glli.colors[2][1],
            self.glli.colors[2][2],
        ]);
        let fill = rgb16_to_f32([
            self.glli.colors[3][0],
            self.glli.colors[3][1],
            self.glli.colors[3][2],
        ]);
        let kd = vec3_normalize([
            self.glli.vectors[0] as f32 / FIXED_ONE,
            self.glli.vectors[1] as f32 / FIXED_ONE,
            self.glli.vectors[2] as f32 / FIXED_ONE,
        ]);
        let fd = vec3_normalize([
            self.glli.vectors[3] as f32 / FIXED_ONE,
            self.glli.vectors[4] as f32 / FIXED_ONE,
            self.glli.vectors[5] as f32 / FIXED_ONE,
        ]);
        let mut rgba = vec![0u8; SIZE * SIZE * 4];
        for y in 0..SIZE {
            let fy = 1.0 - (y as f32 + 0.5) * (2.0 / SIZE as f32);
            for x in 0..SIZE {
                let fx = (x as f32 + 0.5) * (2.0 / SIZE as f32) - 1.0;
                let r2 = fx * fx + fy * fy;
                let off = (y * SIZE + x) * 4;
                if r2 <= 1.0 {
                    let fz = (1.0 - r2).sqrt();
                    let n = [fx, fy, fz];
                    let sky_w = (0.5 + 0.5 * fz).clamp(0.0, 1.0);
                    let key_w = (n[0] * kd[0] + n[1] * kd[1] + n[2] * kd[2]).max(0.0);
                    let fill_w = (n[0] * fd[0] + n[1] * fd[1] + n[2] * fd[2]).max(0.0);
                    for c in 0..3 {
                        let v = (amb[c] + sky[c] * sky_w + key[c] * key_w + fill[c] * fill_w)
                            .clamp(0.0, 1.0);
                        rgba[off + c] = (v * 255.0).round() as u8;
                    }
                    rgba[off + 3] = 255;
                } else {
                    rgba[off..off + 4].copy_from_slice(&[24, 27, 34, 255]);
                }
            }
        }
        ColorImage::from_rgba_unmultiplied([SIZE, SIZE], &rgba)
    }

    pub fn render_ui(
        &mut self,
        ui: &mut egui::Ui,
        key: TagKey,
        read_only: bool,
        actions: &mut Vec<TagEditorAction>,
    ) {
        let glli_clone = self.glli.clone();
        let bar = render_editor_bar_with_undo(
            ui,
            read_only,
            self.dirty,
            self.undo.undo_len(),
            self.undo.redo_len(),
            actions,
            || Ok((glli_clone.to_bytes(), format!("Saved glli {key}"))),
        );
        if bar.undo {
            self.undo();
        }
        if bar.redo {
            self.redo();
        }
        let before = self.glli.clone();

        if self.sphere_rev != self.rev {
            let img = self.build_sphere_preview();
            self.sphere_tex = Some(ui.ctx().load_texture(
                format!("glli_sphere_{}_{}", key.id, self.rev),
                img,
                TextureOptions::LINEAR,
            ));
            self.sphere_rev = self.rev;
        }

        let mut changed = false;
        ui.horizontal_top(|ui| {
            ui.vertical(|ui| {
                ui.label(RichText::new("Global Light Colors").strong());
                let labels = [
                    "Shadow / Ambient",
                    "Sky / Hemisphere",
                    "Key Light (Sun)",
                    "Fill Light",
                ];
                ui.add_enabled_ui(!read_only, |ui| {
                    egui::Grid::new(("glli_colors", key.id.0))
                        .num_columns(2)
                        .spacing([12.0, 6.0])
                        .show(ui, |ui| {
                            for (i, label) in labels.iter().enumerate() {
                                ui.label(*label);
                                let mut rgb = rgb16_to_f32([
                                    self.glli.colors[i][0],
                                    self.glli.colors[i][1],
                                    self.glli.colors[i][2],
                                ]);
                                if ui.color_edit_button_rgb(&mut rgb).changed() {
                                    let out = f32_to_rgb16(rgb);
                                    self.glli.colors[i][0] = out[0];
                                    self.glli.colors[i][1] = out[1];
                                    self.glli.colors[i][2] = out[2];
                                    changed = true;
                                }
                                ui.end_row();
                            }
                        });
                });
            });

            ui.add_space(20.0);
            if let Some(handle) = &self.sphere_tex {
                ui.vertical(|ui| {
                    ui.label(RichText::new("Shading Preview").strong());
                    ui.image(egui::load::SizedTexture::new(
                        handle.id(),
                        Vec2::splat(112.0),
                    ));
                });
            }
        });

        ui.add_space(10.0);
        ui.separator();

        ui.add_enabled_ui(!read_only, |ui| {
            let vec_specs = [
                ("Key Light (Sun) Direction", 0usize),
                ("Fill Light Direction", 3usize),
            ];
            for (title, base) in vec_specs {
                ui.label(RichText::new(title).strong());
                let mut v = [
                    self.glli.vectors[base] as f32 / FIXED_ONE,
                    self.glli.vectors[base + 1] as f32 / FIXED_ONE,
                    self.glli.vectors[base + 2] as f32 / FIXED_ONE,
                ];
                let (mut az, mut el) = dir_to_az_el_deg(v);
                let mut vec_changed = false;
                let mut angle_changed = false;

                ui.horizontal(|ui| {
                    ui.label("X");
                    vec_changed |= ui
                        .add(egui::Slider::new(&mut v[0], -1.0..=1.0).fixed_decimals(3))
                        .changed();
                    ui.label("Y");
                    vec_changed |= ui
                        .add(egui::Slider::new(&mut v[1], -1.0..=1.0).fixed_decimals(3))
                        .changed();
                    ui.label("Z");
                    vec_changed |= ui
                        .add(egui::Slider::new(&mut v[2], -1.0..=1.0).fixed_decimals(3))
                        .changed();
                });
                ui.horizontal(|ui| {
                    ui.label("Azimuth");
                    angle_changed |= ui
                        .add(egui::Slider::new(&mut az, -180.0..=180.0).suffix("°"))
                        .changed();
                    ui.label("Elevation");
                    angle_changed |= ui
                        .add(egui::Slider::new(&mut el, -90.0..=90.0).suffix("°"))
                        .changed();
                    if ui.small_button("Normalize").clicked() {
                        v = vec3_normalize(v);
                        vec_changed = true;
                    }
                });

                if angle_changed {
                    v = az_el_deg_to_dir(az, el);
                    vec_changed = true;
                }
                if vec_changed {
                    for c in 0..3 {
                        self.glli.vectors[base + c] = (v[c] * FIXED_ONE).round() as i32;
                    }
                    changed = true;
                }
                let norm = vec3_normalize(v);
                ui.label(
                    RichText::new(format!(
                        "Normalized: ({:.3}, {:.3}, {:.3})",
                        norm[0], norm[1], norm[2]
                    ))
                    .small()
                    .monospace(),
                );
                ui.add_space(6.0);
            }
        });

        if changed {
            self.undo.record(before, &self.glli);
            self.dirty = true;
            self.rev = self.rev.wrapping_add(1);
        }
    }
}

pub struct LoliEditorState {
    pub fields: LoliFields,
    pub undo: TagEditUndo<LoliFields>,
    pub dirty: bool,
}

impl LoliEditorState {
    pub fn from_bytes(data: &[u8]) -> Result<Self> {
        let tag = LoliTag::from_bytes(data)?;
        Ok(Self {
            fields: LoliFields::from_tag(&tag),
            undo: TagEditUndo::default(),
            dirty: false,
        })
    }

    pub fn undo(&mut self) -> bool {
        if self.undo.undo(&mut self.fields) {
            self.dirty = true;
            true
        } else {
            false
        }
    }

    pub fn redo(&mut self) -> bool {
        if self.undo.redo(&mut self.fields) {
            self.dirty = true;
            true
        } else {
            false
        }
    }

    pub fn render_ui(
        &mut self,
        ui: &mut egui::Ui,
        key: TagKey,
        read_only: bool,
        actions: &mut Vec<TagEditorAction>,
    ) {
        let serialized = self.fields.to_tag().to_bytes();
        let bar = render_editor_bar_with_undo(
            ui,
            read_only,
            self.dirty,
            self.undo.undo_len(),
            self.undo.redo_len(),
            actions,
            || Ok((serialized, format!("Saved loli {key}"))),
        );
        if bar.undo {
            self.undo();
        }
        if bar.redo {
            self.redo();
        }
        let before = self.fields.clone();

        let mut changed = false;
        ui.add_enabled_ui(!read_only, |ui| {
            egui::Grid::new(("loli_grid", key.id.0))
                .num_columns(2)
                .spacing([12.0, 6.0])
                .show(ui, |ui| {
                    ui.label("Flags");
                    changed |= ui
                        .add(egui::DragValue::new(&mut self.fields.flags))
                        .changed();
                    ui.end_row();

                    ui.label("Radius (WU)");
                    changed |= ui
                        .add(
                            egui::DragValue::new(&mut self.fields.radius_wu)
                                .speed(0.1)
                                .range(0.0..=256.0),
                        )
                        .changed();
                    ui.end_row();

                    ui.label("Fade In (ticks)");
                    changed |= ui
                        .add(egui::DragValue::new(&mut self.fields.fade_in_ticks))
                        .changed();
                    ui.end_row();

                    ui.label("Sustain (ticks, -1 = forever)");
                    changed |= ui
                        .add(egui::DragValue::new(&mut self.fields.sustain_ticks))
                        .changed();
                    ui.end_row();

                    ui.label("Fade Out (ticks)");
                    changed |= ui
                        .add(egui::DragValue::new(&mut self.fields.fade_out_ticks))
                        .changed();
                    ui.end_row();

                    ui.label("Color A (Dim)");
                    let mut dim = rgb16_to_f32(self.fields.dim_color);
                    if ui.color_edit_button_rgb(&mut dim).changed() {
                        self.fields.dim_color = f32_to_rgb16(dim);
                        changed = true;
                    }
                    ui.end_row();

                    ui.label("Color B (Bright)");
                    let mut bright = rgb16_to_f32(self.fields.bright_color);
                    if ui.color_edit_button_rgb(&mut bright).changed() {
                        self.fields.bright_color = f32_to_rgb16(bright);
                        changed = true;
                    }
                    ui.end_row();
                });

            ui.add_space(8.0);
            ui.label(RichText::new("Flicker").strong());
            egui::Grid::new(("loli_flicker", key.id.0))
                .num_columns(4)
                .spacing([10.0, 6.0])
                .show(ui, |ui| {
                    let mut f0_deg = f32::from(self.fields.flicker_speed_0) * ANGLE_DEG_SCALE;
                    ui.label("Wave 0 Speed (deg/tick)");
                    if ui
                        .add(
                            egui::DragValue::new(&mut f0_deg)
                                .speed(0.5)
                                .range(0.0..=360.0),
                        )
                        .changed()
                    {
                        self.fields.flicker_speed_0 =
                            (f0_deg / ANGLE_DEG_SCALE).round().clamp(0.0, 65535.0) as u16;
                        changed = true;
                    }
                    ui.label("Amplitude 0");
                    changed |= ui
                        .add(egui::DragValue::new(&mut self.fields.flicker_amplitude_0))
                        .changed();
                    ui.end_row();

                    let mut f1_deg = f32::from(self.fields.flicker_speed_1) * ANGLE_DEG_SCALE;
                    ui.label("Wave 1 Speed (deg/tick)");
                    if ui
                        .add(
                            egui::DragValue::new(&mut f1_deg)
                                .speed(0.5)
                                .range(0.0..=360.0),
                        )
                        .changed()
                    {
                        self.fields.flicker_speed_1 =
                            (f1_deg / ANGLE_DEG_SCALE).round().clamp(0.0, 65535.0) as u16;
                        changed = true;
                    }
                    ui.label("Amplitude 1");
                    changed |= ui
                        .add(egui::DragValue::new(&mut self.fields.flicker_amplitude_1))
                        .changed();
                    ui.end_row();
                });

            ui.add_space(8.0);
            ui.label(RichText::new("Position Jitter").strong());
            egui::Grid::new(("loli_jitter", key.id.0))
                .num_columns(4)
                .spacing([10.0, 6.0])
                .show(ui, |ui| {
                    for (axis, name) in ["X", "Y", "Z"].iter().enumerate() {
                        ui.label(format!("{name} Amplitude (WU)"));
                        changed |= ui
                            .add(
                                egui::DragValue::new(&mut self.fields.jitter_size_wu[axis])
                                    .speed(0.02)
                                    .range(-63.0..=63.0),
                            )
                            .changed();
                        ui.label(format!("{name} Speed (deg/tick)"));
                        let mut deg = f32::from(self.fields.jitter_speed[axis]) * ANGLE_DEG_SCALE;
                        if ui
                            .add(egui::DragValue::new(&mut deg).speed(0.5).range(0.0..=360.0))
                            .changed()
                        {
                            self.fields.jitter_speed[axis] =
                                (deg / ANGLE_DEG_SCALE).round().clamp(0.0, 65535.0) as u16;
                            changed = true;
                        }
                        ui.end_row();
                    }
                });
        });

        if changed {
            self.undo.record(before, &self.fields);
            self.dirty = true;
        }
    }
}

pub struct GrspEditorState {
    pub grsp: GrspTag,
    pub undo: TagEditUndo<GrspTag>,
    pub dirty: bool,
    pub mask_quality: u8,
    mask_textures: [Option<TextureHandle>; 4],
    mask_dims: [Option<(u16, u16)>; 4],
    mask_revs: [u64; 4],
    slot_revs: [u64; 4],
}

impl GrspEditorState {
    pub fn from_bytes(data: &[u8]) -> Result<Self> {
        Ok(Self {
            grsp: GrspTag::from_bytes(data)?,
            undo: TagEditUndo::default(),
            dirty: false,
            mask_quality: 85,
            mask_textures: [None, None, None, None],
            mask_dims: [None; 4],
            mask_revs: [0; 4],
            slot_revs: [1; 4],
        })
    }

    pub fn undo(&mut self) -> bool {
        if self.undo.undo(&mut self.grsp) {
            self.dirty = true;
            for r in &mut self.slot_revs {
                *r = r.wrapping_add(1);
            }
            true
        } else {
            false
        }
    }

    pub fn redo(&mut self) -> bool {
        if self.undo.redo(&mut self.grsp) {
            self.dirty = true;
            for r in &mut self.slot_revs {
                *r = r.wrapping_add(1);
            }
            true
        } else {
            false
        }
    }

    pub fn set_slot_mask_luma(
        &mut self,
        slot_idx: usize,
        width: u16,
        height: u16,
        luma: &[u8],
        filename: String,
    ) -> Result<()> {
        let before = self.grsp.clone();
        if let Some(slot) = self.grsp.slots.get_mut(slot_idx) {
            slot.set_density_mask_luma(width, height, luma, self.mask_quality)?;
            slot.mask_filename = filename;
            self.undo.record(before, &self.grsp);
            self.dirty = true;
            self.slot_revs[slot_idx] = self.slot_revs[slot_idx].wrapping_add(1);
        }
        Ok(())
    }

    pub fn clear_slot_mask(&mut self, slot_idx: usize) {
        let before = self.grsp.clone();
        if let Some(slot) = self.grsp.slots.get_mut(slot_idx) {
            slot.mask_jfif.clear();
            slot.mask_filename.clear();
            self.undo.record(before, &self.grsp);
            self.dirty = true;
            self.slot_revs[slot_idx] = self.slot_revs[slot_idx].wrapping_add(1);
        }
    }

    fn ensure_slot_preview(&mut self, ctx: &egui::Context, key: TagKey, idx: usize) {
        if self.mask_revs[idx] == self.slot_revs[idx] {
            return;
        }
        self.mask_revs[idx] = self.slot_revs[idx];
        self.mask_textures[idx] = None;
        self.mask_dims[idx] = None;
        if let Ok(Some(decoded)) = self.grsp.slots[idx].decode_density_mask() {
            let mut rgba = Vec::with_capacity(decoded.pixels.len() * 4);
            for v in decoded.pixels {
                rgba.extend_from_slice(&[v, v, v, 255]);
            }
            let image = ColorImage::from_rgba_unmultiplied(
                [usize::from(decoded.width), usize::from(decoded.height)],
                &rgba,
            );
            let handle = ctx.load_texture(
                format!("grsp_mask_{}_{}_{}", key.id, idx, self.slot_revs[idx]),
                image,
                TextureOptions::LINEAR,
            );
            self.mask_textures[idx] = Some(handle);
            self.mask_dims[idx] = Some((decoded.width, decoded.height));
        }
    }

    pub fn render_ui(
        &mut self,
        ui: &mut egui::Ui,
        key: TagKey,
        project: &PluginProject,
        catalog: Option<&TagCatalog>,
        read_only: bool,
        actions: &mut Vec<TagEditorAction>,
    ) {
        let grsp_clone = self.grsp.clone();
        let bar = render_editor_bar_with_undo(
            ui,
            read_only,
            self.dirty,
            self.undo.undo_len(),
            self.undo.redo_len(),
            actions,
            || Ok((grsp_clone.to_bytes()?, format!("Saved grsp {key}"))),
        );
        if bar.undo {
            self.undo();
        }
        if bar.redo {
            self.redo();
        }
        let before = self.grsp.clone();

        ui.horizontal(|ui| {
            ui.label("Mask JPEG Quality");
            ui.add(egui::Slider::new(&mut self.mask_quality, 1..=100));
        });
        ui.add_space(6.0);

        let ctx = ui.ctx().clone();
        let mut changed = false;
        for idx in 0..4 {
            self.ensure_slot_preview(&ctx, key, idx);
            egui::Frame::group(ui.style()).show(ui, |ui| {
                ui.label(RichText::new(format!("Sprite Set {}", idx + 1)).strong());
                ui.horizontal_top(|ui| {
                    ui.vertical(|ui| {
                        egui::Grid::new(("grsp_slot", key.id.0, idx))
                            .num_columns(2)
                            .spacing([10.0, 6.0])
                            .show(ui, |ui| {
                                changed |= render_tag_picker(
                                    ui,
                                    &format!("grsp_{}_{idx}", key.id),
                                    "Sprite / Model (spri / skmd)",
                                    &mut self.grsp.slots[idx].sprite_or_model_tag,
                                    &[FourCC(*b"spri"), FourCC(*b"skmd")],
                                    project,
                                    catalog,
                                    read_only,
                                );
                                ui.end_row();

                                ui.label("Density");
                                ui.add_enabled_ui(!read_only, |ui| {
                                    changed |= ui
                                        .add(egui::Slider::new(
                                            &mut self.grsp.slots[idx].density,
                                            0..=65535,
                                        ))
                                        .changed();
                                });
                                ui.end_row();
                            });

                        ui.horizontal(|ui| {
                            if ui
                                .add_enabled(!read_only, egui::Button::new("Get Mask..."))
                                .clicked()
                            {
                                actions.push(TagEditorAction::GrspPickMask { slot_idx: idx });
                            }
                            if ui
                                .add_enabled(
                                    !read_only && !self.grsp.slots[idx].mask_jfif.is_empty(),
                                    egui::Button::new("Clear Mask"),
                                )
                                .clicked()
                            {
                                self.clear_slot_mask(idx);
                            }
                            let mask_info = if self.grsp.slots[idx].mask_jfif.is_empty() {
                                "No mask".to_owned()
                            } else if let Some((w, h)) = self.mask_dims[idx] {
                                format!(
                                    "{} ({w}x{h}, {} B)",
                                    self.grsp.slots[idx].mask_filename,
                                    self.grsp.slots[idx].mask_jfif.len()
                                )
                            } else {
                                format!("{} B", self.grsp.slots[idx].mask_jfif.len())
                            };
                            ui.label(RichText::new(mask_info).small());
                        });
                    });

                    if let Some(handle) = &self.mask_textures[idx] {
                        ui.add_space(12.0);
                        ui.image(egui::load::SizedTexture::new(
                            handle.id(),
                            Vec2::splat(96.0),
                        ));
                    }
                });
            });
            ui.add_space(4.0);
        }

        if changed {
            self.undo.record(before, &self.grsp);
            self.dirty = true;
        }
    }
}

pub struct MediEditorState {
    pub medi: M3MediTag,
    pub undo: TagEditUndo<M3MediTag>,
    pub dirty: bool,
}

impl MediEditorState {
    pub fn from_bytes(data: &[u8]) -> Result<Self> {
        Ok(Self {
            medi: M3MediTag::from_bytes(data)?,
            undo: TagEditUndo::default(),
            dirty: false,
        })
    }

    pub fn undo(&mut self) -> bool {
        if self.undo.undo(&mut self.medi) {
            self.dirty = true;
            true
        } else {
            false
        }
    }

    pub fn redo(&mut self) -> bool {
        if self.undo.redo(&mut self.medi) {
            self.dirty = true;
            true
        } else {
            false
        }
    }

    pub fn render_ui(
        &mut self,
        ui: &mut egui::Ui,
        key: TagKey,
        project: &PluginProject,
        catalog: Option<&TagCatalog>,
        read_only: bool,
        actions: &mut Vec<TagEditorAction>,
    ) {
        let medi_clone = self.medi.clone();
        let bar = render_editor_bar_with_undo(
            ui,
            read_only,
            self.dirty,
            self.undo.undo_len(),
            self.undo.redo_len(),
            actions,
            || Ok((medi_clone.to_bytes(), format!("Saved medi {key}"))),
        );
        if bar.undo {
            self.undo();
        }
        if bar.redo {
            self.redo();
        }
        let before = self.medi.clone();

        let mut changed = false;
        ui.add_enabled_ui(!read_only, |ui| {
            let mut no_reflect = (self.medi.flags & MEDI_FLAG_DOES_NOT_REFLECT) != 0;
            if ui.checkbox(&mut no_reflect, "Does Not Reflect").changed() {
                if no_reflect {
                    self.medi.flags |= MEDI_FLAG_DOES_NOT_REFLECT;
                } else {
                    self.medi.flags &= !MEDI_FLAG_DOES_NOT_REFLECT;
                }
                changed = true;
            }
        });

        egui::Grid::new(("medi_tags", key.id.0))
            .num_columns(2)
            .spacing([12.0, 6.0])
            .show(ui, |ui| {
                changed |= render_tag_picker(
                    ui,
                    &format!("medi_txst_{}", key.id),
                    "Surface Texture Stack (txst)",
                    &mut self.medi.texture_stack,
                    &[FourCC(*b"txst")],
                    project,
                    catalog,
                    read_only,
                );
                ui.end_row();
                changed |= render_tag_picker(
                    ui,
                    &format!("medi_lpgr_{}", key.id),
                    "Surface Effect (lpgr)",
                    &mut self.medi.surface_effect_lpgr,
                    &[FourCC(*b"lpgr")],
                    project,
                    catalog,
                    read_only,
                );
                ui.end_row();
            });

        ui.add_space(6.0);
        ui.add_enabled_ui(!read_only, |ui| {
            ui.label(RichText::new("Surface & Reflection Parameters").strong());
            egui::Grid::new(("medi_params", key.id.0))
                .num_columns(4)
                .spacing([10.0, 5.0])
                .show(ui, |ui| {
                    ui.label("Reflection Tint Color");
                    let mut tint = rgb16_to_f32(self.medi.reflection_tint_color);
                    if ui.color_edit_button_rgb(&mut tint).changed() {
                        self.medi.reflection_tint_color = f32_to_rgb16(tint);
                        changed = true;
                    }
                    ui.label("Tint Fraction");
                    let mut tint_f =
                        f32::from(self.medi.reflection_tint_fraction) / SHORT_FIXED_ONE;
                    if ui
                        .add(
                            egui::DragValue::new(&mut tint_f)
                                .speed(0.01)
                                .range(0.0..=1.0),
                        )
                        .changed()
                    {
                        self.medi.reflection_tint_fraction =
                            (tint_f * SHORT_FIXED_ONE).round() as i16;
                        changed = true;
                    }
                    ui.end_row();

                    ui.label("Reflection Transparency");
                    changed |= ui
                        .add(egui::DragValue::new(&mut self.medi.reflection_transparency))
                        .changed();
                    ui.label("Surface Effect Density");
                    changed |= ui
                        .add(egui::DragValue::new(&mut self.medi.surface_effect_density))
                        .changed();
                    ui.end_row();

                    ui.label("Min Opacity");
                    changed |= ui
                        .add(egui::DragValue::new(&mut self.medi.min_opacity))
                        .changed();
                    ui.label("Max Opacity");
                    changed |= ui
                        .add(egui::DragValue::new(&mut self.medi.max_opacity))
                        .changed();
                    ui.end_row();

                    ui.label("Max Opacity Depth");
                    changed |= ui
                        .add(egui::DragValue::new(&mut self.medi.max_opacity_depth))
                        .changed();
                    ui.label("Emboss Fraction");
                    changed |= ui
                        .add(egui::DragValue::new(&mut self.medi.emboss_fraction))
                        .changed();
                    ui.end_row();

                    ui.label("Specular Min");
                    changed |= ui
                        .add(egui::DragValue::new(&mut self.medi.spec_min))
                        .changed();
                    ui.label("Specular Max");
                    changed |= ui
                        .add(egui::DragValue::new(&mut self.medi.spec_max))
                        .changed();
                    ui.end_row();

                    ui.label("Effects Per Cell");
                    changed |= ui
                        .add(egui::DragValue::new(&mut self.medi.effects_per_cell))
                        .changed();
                    ui.label("Time Between Building Effects");
                    changed |= ui
                        .add(egui::DragValue::new(
                            &mut self.medi.time_between_building_effects,
                        ))
                        .changed();
                    ui.end_row();
                });

            ui.add_space(6.0);
            ui.label(RichText::new("Wobble (X / Y / Z)").strong());
            ui.horizontal(|ui| {
                ui.label("Magnitude:");
                for v in &mut self.medi.wobble_magnitude {
                    changed |= ui.add(egui::DragValue::new(v)).changed();
                }
                ui.label("Phase:");
                for v in &mut self.medi.wobble_phase_multiplier {
                    changed |= ui.add(egui::DragValue::new(v)).changed();
                }
            });

            ui.add_space(6.0);
            egui::CollapsingHeader::new("Texture Layers (4)")
                .default_open(false)
                .show(ui, |ui| {
                    for (i, layer) in self.medi.tex_layers.iter_mut().enumerate() {
                        ui.horizontal(|ui| {
                            ui.label(format!("Layer {i}:"));
                            ui.label("Wobble S/Spd");
                            changed |= ui
                                .add(egui::DragValue::new(&mut layer.wobble_scale))
                                .changed();
                            changed |= ui
                                .add(egui::DragValue::new(&mut layer.wobble_speed))
                                .changed();
                            ui.label("Scale");
                            changed |= ui
                                .add(egui::DragValue::new(&mut layer.base_scale[0]))
                                .changed();
                            changed |= ui
                                .add(egui::DragValue::new(&mut layer.base_scale[1]))
                                .changed();
                            ui.label("Speed");
                            changed |= ui
                                .add(egui::DragValue::new(&mut layer.base_speed[0]))
                                .changed();
                            changed |= ui
                                .add(egui::DragValue::new(&mut layer.base_speed[1]))
                                .changed();
                        });
                    }
                });
        });

        ui.add_space(6.0);
        egui::CollapsingHeader::new("Splash Projectile Groups (prgr)")
            .default_open(false)
            .show(ui, |ui| {
                egui::Grid::new(("medi_prgrs", key.id.0))
                    .num_columns(2)
                    .spacing([10.0, 4.0])
                    .show(ui, |ui| {
                        for (i, pg) in self.medi.projectile_groups.iter_mut().enumerate() {
                            let label = MEDI_PROJ_GROUP_LABELS
                                .get(i)
                                .copied()
                                .unwrap_or("Extra Splash");
                            changed |= render_tag_picker(
                                ui,
                                &format!("medi_pg_{}_{i}", key.id),
                                &format!("[{i}] {label}"),
                                pg,
                                &[FourCC(*b"prgr")],
                                project,
                                catalog,
                                read_only,
                            );
                            ui.end_row();
                        }
                    });
            });

        if changed {
            self.undo.record(before, &self.medi);
            self.dirty = true;
        }
    }
}

pub struct AmsoEditorState {
    pub amso: M3AmsoTag,
    pub undo: TagEditUndo<M3AmsoTag>,
    pub dirty: bool,
}

impl AmsoEditorState {
    pub fn from_bytes(data: &[u8]) -> Result<Self> {
        Ok(Self {
            amso: M3AmsoTag::from_bytes(data)?,
            undo: TagEditUndo::default(),
            dirty: false,
        })
    }

    pub fn undo(&mut self) -> bool {
        if self.undo.undo(&mut self.amso) {
            self.dirty = true;
            true
        } else {
            false
        }
    }

    pub fn redo(&mut self) -> bool {
        if self.undo.redo(&mut self.amso) {
            self.dirty = true;
            true
        } else {
            false
        }
    }

    pub fn render_ui(
        &mut self,
        ui: &mut egui::Ui,
        key: TagKey,
        project: &PluginProject,
        catalog: Option<&TagCatalog>,
        read_only: bool,
        actions: &mut Vec<TagEditorAction>,
    ) {
        let amso_clone = self.amso.clone();
        let bar = render_editor_bar_with_undo(
            ui,
            read_only,
            self.dirty,
            self.undo.undo_len(),
            self.undo.redo_len(),
            actions,
            || Ok((amso_clone.to_bytes(), format!("Saved amso {key}"))),
        );
        if bar.undo {
            self.undo();
        }
        if bar.redo {
            self.redo();
        }
        let before = self.amso.clone();

        let mut changed = false;
        ui.add_enabled_ui(!read_only, |ui| {
            egui::Grid::new(("amso_grid", key.id.0))
                .num_columns(2)
                .spacing([12.0, 6.0])
                .show(ui, |ui| {
                    ui.label("Flags");
                    changed |= ui.add(egui::DragValue::new(&mut self.amso.flags)).changed();
                    ui.end_row();

                    ui.label("Inner Radius (WU)");
                    let mut inner_wu = f32::from(self.amso.inner_radius) / WU_FIXED_ONE;
                    if ui
                        .add(
                            egui::DragValue::new(&mut inner_wu)
                                .speed(0.1)
                                .range(0.0..=63.0),
                        )
                        .changed()
                    {
                        self.amso.inner_radius = (inner_wu * WU_FIXED_ONE).round() as i16;
                        changed = true;
                    }
                    ui.end_row();

                    ui.label("Outer Radius (WU)");
                    let mut outer_wu = f32::from(self.amso.outer_radius) / WU_FIXED_ONE;
                    if ui
                        .add(
                            egui::DragValue::new(&mut outer_wu)
                                .speed(0.1)
                                .range(0.0..=63.0),
                        )
                        .changed()
                    {
                        self.amso.outer_radius = (outer_wu * WU_FIXED_ONE).round() as i16;
                        changed = true;
                    }
                    ui.end_row();

                    ui.label("Random Sound Radius (WU)");
                    let mut rand_wu = f32::from(self.amso.random_sound_radius) / WU_FIXED_ONE;
                    if ui
                        .add(
                            egui::DragValue::new(&mut rand_wu)
                                .speed(0.1)
                                .range(0.0..=63.0),
                        )
                        .changed()
                    {
                        self.amso.random_sound_radius = (rand_wu * WU_FIXED_ONE).round() as i16;
                        changed = true;
                    }
                    ui.end_row();

                    ui.label("Period Lower Bound (ticks)");
                    changed |= ui
                        .add(egui::DragValue::new(&mut self.amso.period_lower_bound))
                        .changed();
                    ui.end_row();

                    ui.label("Period Delta (ticks)");
                    changed |= ui
                        .add(egui::DragValue::new(&mut self.amso.period_delta))
                        .changed();
                    ui.end_row();
                });
        });

        ui.add_space(8.0);
        ui.label(RichText::new("Sound References (soun)").strong());
        egui::Grid::new(("amso_sounds", key.id.0))
            .num_columns(2)
            .spacing([12.0, 6.0])
            .show(ui, |ui| {
                for (i, snd) in self.amso.sound_tags.iter_mut().enumerate() {
                    let label = AMSO_SOUND_LABELS.get(i).copied().unwrap_or("Sound");
                    changed |= render_tag_picker(
                        ui,
                        &format!("amso_snd_{}_{i}", key.id),
                        label,
                        snd,
                        &[FourCC(*b"soun")],
                        project,
                        catalog,
                        read_only,
                    );
                    ui.end_row();
                }
            });

        if changed {
            self.undo.record(before, &self.amso);
            self.dirty = true;
        }
    }
}

pub struct WindEditorState {
    pub wind: M3WindTag,
    pub undo: TagEditUndo<M3WindTag>,
    pub dirty: bool,
}

impl WindEditorState {
    pub fn from_bytes(data: &[u8]) -> Result<Self> {
        Ok(Self {
            wind: M3WindTag::from_bytes(data)?,
            undo: TagEditUndo::default(),
            dirty: false,
        })
    }

    pub fn undo(&mut self) -> bool {
        if self.undo.undo(&mut self.wind) {
            self.dirty = true;
            true
        } else {
            false
        }
    }

    pub fn redo(&mut self) -> bool {
        if self.undo.redo(&mut self.wind) {
            self.dirty = true;
            true
        } else {
            false
        }
    }

    pub fn render_ui(
        &mut self,
        ui: &mut egui::Ui,
        key: TagKey,
        read_only: bool,
        actions: &mut Vec<TagEditorAction>,
    ) {
        let wind_clone = self.wind.clone();
        let bar = render_editor_bar_with_undo(
            ui,
            read_only,
            self.dirty,
            self.undo.undo_len(),
            self.undo.redo_len(),
            actions,
            || Ok((wind_clone.to_bytes(), format!("Saved wind {key}"))),
        );
        if bar.undo {
            self.undo();
        }
        if bar.redo {
            self.redo();
        }
        let before = self.wind.clone();

        let mut changed = false;
        ui.add_enabled_ui(!read_only, |ui| {
            egui::Grid::new(("wind_grid", key.id.0))
                .num_columns(2)
                .spacing([12.0, 6.0])
                .show(ui, |ui| {
                    ui.label("Flags");
                    changed |= ui.add(egui::DragValue::new(&mut self.wind.flags)).changed();
                    ui.end_row();

                    ui.label("Time Between Adjustments (Lower Bound ticks)");
                    changed |= ui
                        .add(egui::DragValue::new(
                            &mut self.wind.time_between_adjustments_lower_bound,
                        ))
                        .changed();
                    ui.end_row();

                    ui.label("Time Between Adjustments (Delta ticks)");
                    changed |= ui
                        .add(egui::DragValue::new(
                            &mut self.wind.time_between_adjustments_delta,
                        ))
                        .changed();
                    ui.end_row();

                    ui.label("Max Adjustment / Tick");
                    let mut adj = self.wind.maximum_adjustment_per_tick as f32 / FIXED_ONE;
                    if ui
                        .add(egui::DragValue::new(&mut adj).speed(0.005))
                        .changed()
                    {
                        self.wind.maximum_adjustment_per_tick = (adj * FIXED_ONE).round() as i32;
                        changed = true;
                    }
                    ui.end_row();

                    ui.label("Velocity Lower Bound (X / Y / Z)");
                    ui.horizontal(|ui| {
                        for slot in &mut self.wind.velocity_lower_bound {
                            let mut val = *slot as f32 / FIXED_ONE;
                            if ui.add(egui::DragValue::new(&mut val).speed(0.01)).changed() {
                                *slot = (val * FIXED_ONE).round() as i32;
                                changed = true;
                            }
                        }
                    });
                    ui.end_row();

                    ui.label("Velocity Delta (X / Y / Z)");
                    ui.horizontal(|ui| {
                        for slot in &mut self.wind.velocity_delta {
                            let mut val = *slot as f32 / FIXED_ONE;
                            if ui.add(egui::DragValue::new(&mut val).speed(0.01)).changed() {
                                *slot = (val * FIXED_ONE).round() as i32;
                                changed = true;
                            }
                        }
                    });
                    ui.end_row();
                });
        });

        if changed {
            self.undo.record(before, &self.wind);
            self.dirty = true;
        }
    }
}

pub struct StliEditorState {
    pub stli: StringListTag,
    pub undo: TagEditUndo<StringListTag>,
    pub dirty: bool,
}

impl StliEditorState {
    pub fn from_bytes(data: &[u8]) -> Result<Self> {
        Ok(Self {
            stli: StringListTag::from_bytes(data)?,
            undo: TagEditUndo::default(),
            dirty: false,
        })
    }

    pub fn undo(&mut self) -> bool {
        if self.undo.undo(&mut self.stli) {
            self.dirty = true;
            true
        } else {
            false
        }
    }

    pub fn redo(&mut self) -> bool {
        if self.undo.redo(&mut self.stli) {
            self.dirty = true;
            true
        } else {
            false
        }
    }

    pub fn render_ui(
        &mut self,
        ui: &mut egui::Ui,
        key: TagKey,
        read_only: bool,
        actions: &mut Vec<TagEditorAction>,
    ) {
        let stli_clone = self.stli.clone();
        let bar = render_editor_bar_with_undo(
            ui,
            read_only,
            self.dirty,
            self.undo.undo_len(),
            self.undo.redo_len(),
            actions,
            || Ok((stli_clone.to_bytes(), format!("Saved stli {key}"))),
        );
        if bar.undo {
            self.undo();
        }
        if bar.redo {
            self.redo();
        }
        let before = self.stli.clone();

        let mut changed = false;
        let mut remove_idx: Option<usize> = None;
        let mut swap_pair: Option<(usize, usize)> = None;

        ui.horizontal(|ui| {
            ui.label(RichText::new(format!("Entries ({})", self.stli.strings.len())).strong());
            if !read_only && ui.button("+ Add String").clicked() {
                self.stli.strings.push(String::new());
                changed = true;
            }
        });
        ui.add_space(4.0);

        let len = self.stli.strings.len();
        for (i, line) in self.stli.strings.iter_mut().enumerate() {
            ui.horizontal(|ui| {
                ui.label(RichText::new(format!("[{i:02}]")).monospace());
                ui.add_enabled_ui(!read_only, |ui| {
                    if ui
                        .add(
                            egui::TextEdit::singleline(line)
                                .desired_width((ui.available_width() - 120.0).max(180.0)),
                        )
                        .changed()
                    {
                        changed = true;
                    }
                    if ui
                        .add_enabled(i > 0, egui::Button::new("Up").small())
                        .clicked()
                    {
                        swap_pair = Some((i, i - 1));
                    }
                    if ui
                        .add_enabled(i + 1 < len, egui::Button::new("Dn").small())
                        .clicked()
                    {
                        swap_pair = Some((i, i + 1));
                    }
                    if ui.small_button("Del").clicked() {
                        remove_idx = Some(i);
                    }
                });
            });
        }

        if let Some((a, b)) = swap_pair {
            self.stli.strings.swap(a, b);
            changed = true;
        }
        if let Some(idx) = remove_idx {
            self.stli.strings.remove(idx);
            changed = true;
        }
        if changed {
            self.undo.record(before, &self.stli);
            self.dirty = true;
        }
    }
}

pub struct TextEditorState {
    pub text: String,
    pub undo: TagEditUndo<String>,
    pub is_temp: bool,
    pub dirty: bool,
}

impl TextEditorState {
    pub fn from_bytes(data: &[u8], is_temp: bool) -> Self {
        let text = if is_temp {
            M3TempTag::from_bytes(data).text
        } else {
            M3TextTag::from_bytes(data).text
        };
        Self {
            text,
            undo: TagEditUndo::default(),
            is_temp,
            dirty: false,
        }
    }

    pub fn undo(&mut self) -> bool {
        if self.undo.undo(&mut self.text) {
            self.dirty = true;
            true
        } else {
            false
        }
    }

    pub fn redo(&mut self) -> bool {
        if self.undo.redo(&mut self.text) {
            self.dirty = true;
            true
        } else {
            false
        }
    }

    pub fn serialize(&self) -> Vec<u8> {
        if self.is_temp {
            M3TempTag {
                text: self.text.clone(),
            }
            .to_bytes()
        } else {
            M3TextTag {
                text: self.text.clone(),
            }
            .to_bytes()
        }
    }

    pub fn render_ui(
        &mut self,
        ui: &mut egui::Ui,
        key: TagKey,
        read_only: bool,
        actions: &mut Vec<TagEditorAction>,
    ) {
        let bytes = self.serialize();
        let kind = if self.is_temp { "temp" } else { "text" };
        let bar = render_editor_bar_with_undo(
            ui,
            read_only,
            self.dirty,
            self.undo.undo_len(),
            self.undo.redo_len(),
            actions,
            || Ok((bytes, format!("Saved {kind} {key}"))),
        );
        if bar.undo {
            self.undo();
        }
        if bar.redo {
            self.redo();
        }
        let before = self.text.clone();

        let line_count = self.text.lines().count().max(1);
        ui.label(
            RichText::new(format!(
                "{} characters, {} lines",
                self.text.chars().count(),
                line_count
            ))
            .small(),
        );
        ui.add_space(4.0);

        ui.add_enabled_ui(!read_only, |ui| {
            let resp = ui.add(
                egui::TextEdit::multiline(&mut self.text)
                    .code_editor()
                    .desired_width(f32::INFINITY)
                    .desired_rows(24),
            );
            if resp.changed() {
                self.undo.record(before, &self.text);
                self.dirty = true;
            }
        });
    }
}

pub enum TagEditorSession {
    Txst(TxstEditorState),
    Glli(GlliEditorState),
    Loli(LoliEditorState),
    Grsp(GrspEditorState),
    Medi(MediEditorState),
    Amso(AmsoEditorState),
    Wind(WindEditorState),
    Stli(StliEditorState),
    Text(TextEditorState),
    Unit(Box<UnitEditorState>),
    Monster(Box<MonsterEditorState>),
    Projectile(Box<ProjectileEditorState>),
    ProjectileGroup(Box<ProjectileGroupEditorState>),
    Lpgr(Box<LpgrEditorState>),
    Scenery(Box<SceneryEditorState>),
}

impl TagEditorSession {
    pub fn supports_group(group: FourCC) -> bool {
        matches!(
            &group.0,
            b"txst"
                | b"glli"
                | b"loli"
                | b"grsp"
                | b"medi"
                | b"amso"
                | b"wind"
                | b"stli"
                | b"text"
                | b"temp"
                | b"unit"
                | b"mons"
                | b"proj"
                | b"prgr"
                | b"lpgr"
                | b"scen"
        )
    }

    pub fn from_bytes(group: FourCC, data: &[u8]) -> Result<Option<Self>> {
        let state = match &group.0 {
            b"txst" => Some(Self::Txst(TxstEditorState::from_bytes(data)?)),
            b"glli" => Some(Self::Glli(GlliEditorState::from_bytes(data)?)),
            b"loli" => Some(Self::Loli(LoliEditorState::from_bytes(data)?)),
            b"grsp" => Some(Self::Grsp(GrspEditorState::from_bytes(data)?)),
            b"medi" => Some(Self::Medi(MediEditorState::from_bytes(data)?)),
            b"amso" => Some(Self::Amso(AmsoEditorState::from_bytes(data)?)),
            b"wind" => Some(Self::Wind(WindEditorState::from_bytes(data)?)),
            b"stli" => Some(Self::Stli(StliEditorState::from_bytes(data)?)),
            b"text" => Some(Self::Text(TextEditorState::from_bytes(data, false))),
            b"temp" => Some(Self::Text(TextEditorState::from_bytes(data, true))),
            b"unit" => Some(Self::Unit(Box::new(UnitEditorState::from_bytes(data)?))),
            b"mons" => Some(Self::Monster(Box::new(MonsterEditorState::from_bytes(
                data,
            )?))),
            b"proj" => Some(Self::Projectile(Box::new(
                ProjectileEditorState::from_bytes(data)?,
            ))),
            b"prgr" => Some(Self::ProjectileGroup(Box::new(
                ProjectileGroupEditorState::from_bytes(data)?,
            ))),
            b"lpgr" => Some(Self::Lpgr(Box::new(LpgrEditorState::from_bytes(data)?))),
            b"scen" => Some(Self::Scenery(Box::new(SceneryEditorState::from_bytes(
                data,
            )?))),
            _ => None,
        };
        Ok(state)
    }

    pub fn mark_clean(&mut self) {
        match self {
            Self::Txst(s) => s.dirty = false,
            Self::Glli(s) => s.dirty = false,
            Self::Loli(s) => s.dirty = false,
            Self::Grsp(s) => s.dirty = false,
            Self::Medi(s) => s.dirty = false,
            Self::Amso(s) => s.dirty = false,
            Self::Wind(s) => s.dirty = false,
            Self::Stli(s) => s.dirty = false,
            Self::Text(s) => s.dirty = false,
            Self::Unit(s) => s.mark_clean(),
            Self::Monster(s) => s.mark_clean(),
            Self::Projectile(s) => s.mark_clean(),
            Self::ProjectileGroup(s) => s.mark_clean(),
            Self::Lpgr(s) => s.mark_clean(),
            Self::Scenery(s) => s.mark_clean(),
        }
    }

    pub fn is_dirty(&self) -> bool {
        match self {
            Self::Txst(s) => s.dirty,
            Self::Glli(s) => s.dirty,
            Self::Loli(s) => s.dirty,
            Self::Grsp(s) => s.dirty,
            Self::Medi(s) => s.dirty,
            Self::Amso(s) => s.dirty,
            Self::Wind(s) => s.dirty,
            Self::Stli(s) => s.dirty,
            Self::Text(s) => s.dirty,
            Self::Unit(s) => s.dirty,
            Self::Monster(s) => s.dirty,
            Self::Projectile(s) => s.dirty,
            Self::ProjectileGroup(s) => s.dirty,
            Self::Lpgr(s) => s.dirty,
            Self::Scenery(s) => s.dirty,
        }
    }

    pub fn can_undo(&self) -> bool {
        match self {
            Self::Txst(_) => false,
            Self::Glli(s) => s.undo.can_undo(),
            Self::Loli(s) => s.undo.can_undo(),
            Self::Grsp(s) => s.undo.can_undo(),
            Self::Medi(s) => s.undo.can_undo(),
            Self::Amso(s) => s.undo.can_undo(),
            Self::Wind(s) => s.undo.can_undo(),
            Self::Stli(s) => s.undo.can_undo(),
            Self::Text(s) => s.undo.can_undo(),
            Self::Unit(s) => s.can_undo(),
            Self::Monster(s) => s.can_undo(),
            Self::Projectile(s) => s.can_undo(),
            Self::ProjectileGroup(s) => s.can_undo(),
            Self::Lpgr(s) => s.can_undo(),
            Self::Scenery(s) => s.can_undo(),
        }
    }

    pub fn can_redo(&self) -> bool {
        match self {
            Self::Txst(_) => false,
            Self::Glli(s) => s.undo.can_redo(),
            Self::Loli(s) => s.undo.can_redo(),
            Self::Grsp(s) => s.undo.can_redo(),
            Self::Medi(s) => s.undo.can_redo(),
            Self::Amso(s) => s.undo.can_redo(),
            Self::Wind(s) => s.undo.can_redo(),
            Self::Stli(s) => s.undo.can_redo(),
            Self::Text(s) => s.undo.can_redo(),
            Self::Unit(s) => s.can_redo(),
            Self::Monster(s) => s.can_redo(),
            Self::Projectile(s) => s.can_redo(),
            Self::ProjectileGroup(s) => s.can_redo(),
            Self::Lpgr(s) => s.can_redo(),
            Self::Scenery(s) => s.can_redo(),
        }
    }

    pub fn undo(&mut self) -> bool {
        match self {
            Self::Txst(_) => false,
            Self::Glli(s) => s.undo(),
            Self::Loli(s) => s.undo(),
            Self::Grsp(s) => s.undo(),
            Self::Medi(s) => s.undo(),
            Self::Amso(s) => s.undo(),
            Self::Wind(s) => s.undo(),
            Self::Stli(s) => s.undo(),
            Self::Text(s) => s.undo(),
            Self::Unit(s) => s.undo(),
            Self::Monster(s) => s.undo(),
            Self::Projectile(s) => s.undo(),
            Self::ProjectileGroup(s) => s.undo(),
            Self::Lpgr(s) => s.undo(),
            Self::Scenery(s) => s.undo(),
        }
    }

    pub fn redo(&mut self) -> bool {
        match self {
            Self::Txst(_) => false,
            Self::Glli(s) => s.redo(),
            Self::Loli(s) => s.redo(),
            Self::Grsp(s) => s.redo(),
            Self::Medi(s) => s.redo(),
            Self::Amso(s) => s.redo(),
            Self::Wind(s) => s.redo(),
            Self::Stli(s) => s.redo(),
            Self::Text(s) => s.redo(),
            Self::Unit(s) => s.redo(),
            Self::Monster(s) => s.redo(),
            Self::Projectile(s) => s.redo(),
            Self::ProjectileGroup(s) => s.redo(),
            Self::Lpgr(s) => s.redo(),
            Self::Scenery(s) => s.redo(),
        }
    }

    pub fn serialize_bytes(&self) -> Result<Vec<u8>> {
        match self {
            Self::Txst(s) => Ok(s.txst.to_bytes()?),
            Self::Glli(s) => Ok(s.glli.to_bytes()),
            Self::Loli(s) => Ok(s.fields.to_tag().to_bytes()),
            Self::Grsp(s) => Ok(s.grsp.to_bytes()?),
            Self::Medi(s) => Ok(s.medi.to_bytes()),
            Self::Amso(s) => Ok(s.amso.to_bytes()),
            Self::Wind(s) => Ok(s.wind.to_bytes()),
            Self::Stli(s) => Ok(s.stli.to_bytes()),
            Self::Text(s) => Ok(s.serialize()),
            Self::Unit(s) => Ok(s.to_bytes()),
            Self::Monster(s) => Ok(s.to_bytes()),
            Self::Projectile(s) => Ok(s.to_bytes()),
            Self::ProjectileGroup(s) => Ok(s.to_bytes()),
            Self::Lpgr(s) => Ok(s.to_bytes()),
            Self::Scenery(s) => Ok(s.to_bytes()),
        }
    }

    pub fn render_ui(
        &mut self,
        ui: &mut egui::Ui,
        key: TagKey,
        project: &PluginProject,
        catalog: Option<&TagCatalog>,
        read_only: bool,
        actions: &mut Vec<TagEditorAction>,
    ) {
        match self {
            Self::Txst(s) => {
                let mut tx_actions = Vec::new();
                s.render_ui(ui, key, read_only, &mut tx_actions);
                for a in tx_actions {
                    match a {
                        TxstUiAction::Apply { bytes, status } => {
                            actions.push(TagEditorAction::Apply { bytes, status });
                        }
                        TxstUiAction::Revert => actions.push(TagEditorAction::Revert),
                        TxstUiAction::CopyToPlugin => actions.push(TagEditorAction::CopyToPlugin),
                        TxstUiAction::Error(e) => actions.push(TagEditorAction::Error(e)),
                        other => actions.push(TagEditorAction::Txst(other)),
                    }
                }
            }
            Self::Glli(s) => s.render_ui(ui, key, read_only, actions),
            Self::Loli(s) => s.render_ui(ui, key, read_only, actions),
            Self::Grsp(s) => s.render_ui(ui, key, project, catalog, read_only, actions),
            Self::Medi(s) => s.render_ui(ui, key, project, catalog, read_only, actions),
            Self::Amso(s) => s.render_ui(ui, key, project, catalog, read_only, actions),
            Self::Wind(s) => s.render_ui(ui, key, read_only, actions),
            Self::Stli(s) => s.render_ui(ui, key, read_only, actions),
            Self::Text(s) => s.render_ui(ui, key, read_only, actions),
            Self::Unit(s) => s.render_ui(ui, key, project, catalog, read_only, actions),
            Self::Monster(s) => s.render_ui(ui, key, project, catalog, read_only, actions),
            Self::Projectile(s) => s.render_ui(ui, key, project, catalog, read_only, actions),
            Self::ProjectileGroup(s) => s.render_ui(ui, key, project, catalog, read_only, actions),
            Self::Lpgr(s) => s.render_ui(ui, key, project, catalog, read_only, actions),
            Self::Scenery(s) => s.render_ui(ui, key, project, catalog, read_only, actions),
        }
    }
}
