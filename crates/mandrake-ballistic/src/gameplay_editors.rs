use std::collections::VecDeque;

use anyhow::Result;
use egui::{Color32, CornerRadius, Margin, RichText, Sense, Stroke, Vec2};
use mandrake_common::FourCC;
use mandrake_tag::m3::{
    M3EditableDamage, M3EditableLpgrTag, M3EditableMonsterAttack, M3EditableMonsterTag,
    M3EditableProjectileGroupPart, M3EditableProjectileGroupTag, M3EditableProjectileTag,
    M3EditableSceneryTag, M3EditableUnitTag,
};
use mandrake_tag::projectile::{
    DAMAGE_FLAG_AREA, DAMAGE_FLAG_DELAYED_EXPLOSION, DAMAGE_FLAG_PROJECTILE,
    PROJECTILE_FLAG_DETONATES_AT_CREATION, PROJECTILE_FLAG_DETONATES_WITHOUT_TARGET,
};
use mandrake_tag::scenery::SceneryTag;
use mandrake_tag::unit::{MONSTER_FLAG_FLYING, MONSTER_FLAG_SPEED_DECIDES_IMPASSABLE};

use crate::catalog::{TagCatalog, TagKey};
use crate::mesh_header_editor::render_tag_picker;
use crate::overlays::TERRAIN_TYPES;
use crate::project::PluginProject;
use crate::tag_editors::{TagEditorAction, render_editor_bar_with_undo};
use crate::theme::BallisticPalette;

const MONSTER_FLAG_DEFS: &[(u32, &str)] = &[
    (MONSTER_FLAG_FLYING, "Flying"),
    (
        MONSTER_FLAG_SPEED_DECIDES_IMPASSABLE,
        "Terrain Speed Decides Impassable",
    ),
];

const PROJECTILE_FLAG_DEFS: &[(u32, &str)] = &[
    (
        PROJECTILE_FLAG_DETONATES_AT_CREATION,
        "Detonates at Creation",
    ),
    (
        PROJECTILE_FLAG_DETONATES_WITHOUT_TARGET,
        "Detonates Without Target",
    ),
];

const DAMAGE_FLAG_DEFS: &[(u16, &str)] = &[
    (DAMAGE_FLAG_DELAYED_EXPLOSION, "Delayed Explosion"),
    (DAMAGE_FLAG_PROJECTILE, "Projectile"),
    (DAMAGE_FLAG_AREA, "Area Damage"),
];

const SCENERY_FLAG_DEFS: &[(u32, &str)] = &[(
    SceneryTag::FLAG_MARKS_CELLS_IMPASSABLE,
    "Marks Cells Impassable",
)];

const DAMAGE_TYPE_OPTIONS: &[(i16, &str)] = &[
    (-1, "None (-1)"),
    (0, "Explosive (0)"),
    (1, "Electrical (1)"),
    (2, "Fire (2)"),
    (3, "Kinetic (3)"),
    (4, "Slashing (4)"),
    (5, "Stoning (5)"),
    (6, "Piercing (6)"),
    (7, "Paralysis (7)"),
    (8, "Healing (8)"),
];

const UNIT_TXST_LABELS: [&str; M3EditableUnitTag::TXST_SLOT_COUNT] = [
    "Portrait / Slot 0 (txst)",
    "Variant Slot 1 (txst)",
    "Variant Slot 2 (txst)",
    "Variant Slot 3 (txst)",
];

const MONSTER_STLI_LABELS: [&str; M3EditableMonsterTag::STLI_REF_COUNT] = [
    "Unit Name List (stli)",
    "Description List (stli)",
    "Flavor Text List (stli)",
    "Extra String List (stli)",
];

const MONSTER_EXTRA_PRGR_LABELS: [&str; M3EditableMonsterTag::EXTRA_PRGR_COUNT] = [
    "Extra Group 1 (prgr)",
    "Extra Group 2 (prgr)",
    "Extra Group 3 (prgr)",
    "Extra Group 4 (prgr)",
];

const MONSTER_SOUND_LABELS: [&str; M3EditableMonsterTag::SOUND_COUNT] = [
    "Attack Order (soun)",
    "Move Order (soun)",
    "Selection (soun)",
    "Hit / Pain (soun)",
    "Death (soun)",
    "Melee / Action (soun)",
    "Special 1 (soun)",
    "Special 2 (soun)",
    "Ambient 1 (soun)",
    "Ambient 2 (soun)",
];

const PROJECTILE_SOUND_LABELS: [&str; M3EditableProjectileTag::SOUND_COUNT] = [
    "Flight Sound (soun)",
    "Rebound Sound (soun)",
    "Extra Sound (soun)",
];

const SCENERY_SKMD_LABELS: [&str; M3EditableSceneryTag::SKMD_COUNT] = [
    "Intact Model (skmd)",
    "Destroyed Model (skmd)",
    "Extra Model (skmd)",
];

const SCENERY_PRGR_LABELS: [&str; M3EditableSceneryTag::PRGR_COUNT] = [
    "Impact Group (prgr)",
    "Destroyed Group (prgr)",
    "Extra Group 3 (prgr)",
    "Extra Group 4 (prgr)",
];

#[derive(Clone, Debug)]
pub struct TagEditUndo<T> {
    undo_stack: VecDeque<T>,
    redo_stack: VecDeque<T>,
    max_entries: usize,
}

impl<T> Default for TagEditUndo<T> {
    fn default() -> Self {
        Self::with_capacity(Self::DEFAULT_MAX_ENTRIES)
    }
}

impl<T> TagEditUndo<T> {
    pub const DEFAULT_MAX_ENTRIES: usize = 128;

    pub fn with_capacity(max_entries: usize) -> Self {
        Self {
            undo_stack: VecDeque::new(),
            redo_stack: VecDeque::new(),
            max_entries: max_entries.max(1),
        }
    }

    pub fn can_undo(&self) -> bool {
        !self.undo_stack.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo_stack.is_empty()
    }

    pub fn undo_len(&self) -> usize {
        self.undo_stack.len()
    }

    pub fn redo_len(&self) -> usize {
        self.redo_stack.len()
    }

    pub fn clear(&mut self) {
        self.undo_stack.clear();
        self.redo_stack.clear();
    }
}

impl<T: Clone + PartialEq> TagEditUndo<T> {
    pub fn record(&mut self, before: T, after: &T) {
        if before == *after {
            return;
        }
        if self.undo_stack.len() >= self.max_entries {
            self.undo_stack.pop_front();
        }
        self.undo_stack.push_back(before);
        self.redo_stack.clear();
    }

    pub fn undo(&mut self, current: &mut T) -> bool {
        let Some(prev) = self.undo_stack.pop_back() else {
            return false;
        };
        if self.redo_stack.len() >= self.max_entries {
            self.redo_stack.pop_front();
        }
        self.redo_stack.push_back(current.clone());
        *current = prev;
        true
    }

    pub fn redo(&mut self, current: &mut T) -> bool {
        let Some(next) = self.redo_stack.pop_back() else {
            return false;
        };
        if self.undo_stack.len() >= self.max_entries {
            self.undo_stack.pop_front();
        }
        self.undo_stack.push_back(current.clone());
        *current = next;
        true
    }
}

fn rgb16_to_srgb(c: [u16; 3]) -> [u8; 3] {
    [(c[0] >> 8) as u8, (c[1] >> 8) as u8, (c[2] >> 8) as u8]
}

fn srgb_to_rgb16(c: [u8; 3]) -> [u16; 3] {
    [
        u16::from(c[0]) * 257,
        u16::from(c[1]) * 257,
        u16::from(c[2]) * 257,
    ]
}

fn rgb16_to_color32(c: [u16; 3]) -> Color32 {
    let [r, g, b] = rgb16_to_srgb(c);
    Color32::from_rgb(r, g, b)
}

fn rgb16_hex_string(c: [u16; 3]) -> String {
    format!("#{:02X}{:02X}{:02X}", c[0] >> 8, c[1] >> 8, c[2] >> 8)
}

fn section_card(
    ui: &mut egui::Ui,
    title: &str,
    subtitle: Option<&str>,
    body: impl FnOnce(&mut egui::Ui),
) {
    let palette = BallisticPalette::for_ui(ui);
    let inner_w = (ui.available_width() - 28.0).max(240.0);
    egui::Frame::new()
        .fill(palette.card_bg)
        .stroke(Stroke::new(1.0, palette.card_border))
        .corner_radius(CornerRadius::same(6))
        .inner_margin(Margin::same(12))
        .show(ui, |ui| {
            ui.set_width(inner_w);
            ui.set_max_width(inner_w);
            ui.label(RichText::new(title).strong().color(palette.heading_text));
            if let Some(sub) = subtitle {
                ui.add(
                    egui::Label::new(RichText::new(sub).small().color(palette.muted_text)).wrap(),
                );
            }
            ui.add_space(6.0);
            body(ui);
        });
    ui.add_space(8.0);
}

fn warn_banner(ui: &mut egui::Ui, message: &str) {
    let palette = BallisticPalette::for_ui(ui);
    let inner_w = (ui.available_width() - 24.0).max(240.0);
    egui::Frame::new()
        .fill(palette.warn_banner_bg)
        .stroke(Stroke::new(1.0, palette.warn_banner_border))
        .corner_radius(CornerRadius::same(5))
        .inner_margin(Margin::symmetric(10, 6))
        .show(ui, |ui| {
            ui.set_width(inner_w);
            ui.set_max_width(inner_w);
            ui.add(
                egui::Label::new(
                    RichText::new(message)
                        .small()
                        .strong()
                        .color(palette.warn_banner_text),
                )
                .wrap(),
            );
        });
    ui.add_space(6.0);
}

fn status_pill(ui: &mut egui::Ui, text: &str, fill: Color32, fg: Color32) {
    egui::Frame::new()
        .fill(fill)
        .corner_radius(CornerRadius::same(4))
        .inner_margin(Margin::symmetric(6, 2))
        .show(ui, |ui| {
            ui.label(RichText::new(text).small().strong().color(fg));
        });
}

fn draw_color_swatch(ui: &mut egui::Ui, color: Color32, size: Vec2) {
    let palette = BallisticPalette::for_ui(ui);
    let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
    ui.painter().rect(
        rect,
        CornerRadius::same(4),
        color,
        Stroke::new(1.0, palette.card_border),
        egui::StrokeKind::Inside,
    );
}

fn render_hex_u32_field(ui: &mut egui::Ui, value: &mut u32, read_only: bool) {
    ui.add_enabled(
        !read_only,
        egui::DragValue::new(value)
            .hexadecimal(8, false, false)
            .prefix("0x"),
    );
}

fn render_hex_u16_field(ui: &mut egui::Ui, value: &mut u16, read_only: bool) {
    ui.add_enabled(
        !read_only,
        egui::DragValue::new(value)
            .hexadecimal(4, false, false)
            .prefix("0x"),
    );
}

fn render_flag_bits_u32(ui: &mut egui::Ui, flags: &mut u32, defs: &[(u32, &str)], read_only: bool) {
    ui.horizontal_wrapped(|ui| {
        ui.label("Raw Flags");
        render_hex_u32_field(ui, flags, read_only);
    });
    if !defs.is_empty() {
        ui.add_space(4.0);
        ui.add_enabled_ui(!read_only, |ui| {
            ui.horizontal_wrapped(|ui| {
                for &(bit, label) in defs {
                    let mut active = (*flags & bit) != 0;
                    if ui.checkbox(&mut active, label).changed() {
                        if active {
                            *flags |= bit;
                        } else {
                            *flags &= !bit;
                        }
                    }
                }
            });
        });
    }
}

fn render_flag_bits_u16(ui: &mut egui::Ui, flags: &mut u16, defs: &[(u16, &str)], read_only: bool) {
    ui.horizontal_wrapped(|ui| {
        ui.label("Raw Flags");
        render_hex_u16_field(ui, flags, read_only);
    });
    if !defs.is_empty() {
        ui.add_space(4.0);
        ui.add_enabled_ui(!read_only, |ui| {
            ui.horizontal_wrapped(|ui| {
                for &(bit, label) in defs {
                    let mut active = (*flags & bit) != 0;
                    if ui.checkbox(&mut active, label).changed() {
                        if active {
                            *flags |= bit;
                        } else {
                            *flags &= !bit;
                        }
                    }
                }
            });
        });
    }
}

fn render_rgb16_color_row(ui: &mut egui::Ui, label: &str, color: &mut [u16; 3], read_only: bool) {
    let palette = BallisticPalette::for_ui(ui);
    ui.label(RichText::new(label).color(palette.secondary_text));
    ui.horizontal_wrapped(|ui| {
        draw_color_swatch(ui, rgb16_to_color32(*color), Vec2::new(42.0, 20.0));
        ui.add_enabled_ui(!read_only, |ui| {
            let mut srgb = rgb16_to_srgb(*color);
            if ui.color_edit_button_srgb(&mut srgb).changed() {
                *color = srgb_to_rgb16(srgb);
            }
            ui.label(RichText::new("R").small().color(palette.muted_text));
            ui.add(egui::DragValue::new(&mut color[0]).speed(256.0));
            ui.label(RichText::new("G").small().color(palette.muted_text));
            ui.add(egui::DragValue::new(&mut color[1]).speed(256.0));
            ui.label(RichText::new("B").small().color(palette.muted_text));
            ui.add(egui::DragValue::new(&mut color[2]).speed(256.0));
            if ui.small_button("Clear").clicked() {
                *color = [0, 0, 0];
            }
        });
        ui.label(
            RichText::new(rgb16_hex_string(*color))
                .small()
                .monospace()
                .color(palette.muted_text),
        );
    });
}

fn damage_type_label(ty: i16) -> String {
    DAMAGE_TYPE_OPTIONS
        .iter()
        .find(|&&(id, _)| id == ty)
        .map_or_else(|| format!("Custom ({ty})"), |&(_, name)| name.to_owned())
}

pub struct UnitEditorState {
    pub unit: M3EditableUnitTag,
    saved: M3EditableUnitTag,
    pub undo: TagEditUndo<M3EditableUnitTag>,
    pub dirty: bool,
    edit_epoch: u64,
}

impl UnitEditorState {
    pub fn from_bytes(data: &[u8]) -> Result<Self> {
        let unit = M3EditableUnitTag::from_bytes(data)?;
        let saved = unit.clone();
        Ok(Self {
            unit,
            saved,
            undo: TagEditUndo::default(),
            dirty: false,
            edit_epoch: 0,
        })
    }

    pub fn to_bytes(&self) -> Vec<u8> {
        self.unit.to_bytes()
    }

    pub fn mark_clean(&mut self) {
        self.saved = self.unit.clone();
        self.dirty = false;
    }

    pub fn can_undo(&self) -> bool {
        self.undo.can_undo()
    }

    pub fn can_redo(&self) -> bool {
        self.undo.can_redo()
    }

    pub fn apply_edit(&mut self, edit: impl FnOnce(&mut M3EditableUnitTag)) {
        let before = self.unit.clone();
        edit(&mut self.unit);
        if self.unit != before {
            self.undo.record(before, &self.unit);
            self.dirty = self.unit != self.saved;
        }
    }

    pub fn undo(&mut self) -> bool {
        if self.undo.undo(&mut self.unit) {
            self.edit_epoch = self.edit_epoch.wrapping_add(1);
            self.dirty = self.unit != self.saved;
            true
        } else {
            false
        }
    }

    pub fn redo(&mut self) -> bool {
        if self.undo.redo(&mut self.unit) {
            self.edit_epoch = self.edit_epoch.wrapping_add(1);
            self.dirty = self.unit != self.saved;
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
        let serialized = self.unit.to_bytes();
        let bar = render_editor_bar_with_undo(
            ui,
            read_only,
            self.dirty,
            self.undo.undo_len(),
            self.undo.redo_len(),
            actions,
            || Ok((serialized, format!("Saved unit {key}"))),
        );
        if bar.undo {
            self.undo();
        }
        if bar.redo {
            self.redo();
        }

        let before = self.unit.clone();
        let epoch = self.edit_epoch;

        if self.unit.monster_tag.is_none() {
            warn_banner(
                ui,
                "Monster reference (mons) is unset — placed markers of this unit will not resolve a model or stats.",
            );
        }

        section_card(
            ui,
            "Unit Identity & Flags",
            Some("Links this unit archetype to its Monster definition"),
            |ui| {
                egui::Grid::new(("unit_core", key.id.0))
                    .num_columns(2)
                    .spacing([14.0, 6.0])
                    .show(ui, |ui| {
                        render_tag_picker(
                            ui,
                            &format!("unit_mons_{}_{epoch}", key.id),
                            "Monster Definition (mons)",
                            &mut self.unit.monster_tag,
                            &[FourCC(*b"mons")],
                            project,
                            catalog,
                            read_only,
                        );
                        ui.end_row();

                        ui.label("Flags");
                        render_hex_u32_field(ui, &mut self.unit.flags, read_only);
                        ui.end_row();
                    });
            },
        );

        section_card(
            ui,
            "Team & Armor Colors (RGB16)",
            Some("Live preview of primary and secondary tint channels"),
            |ui| {
                let palette = BallisticPalette::for_ui(ui);
                ui.horizontal_wrapped(|ui| {
                    ui.label(
                        RichText::new("Combined Preview")
                            .small()
                            .color(palette.muted_text),
                    );
                    draw_color_swatch(
                        ui,
                        rgb16_to_color32(self.unit.primary_color),
                        Vec2::new(64.0, 22.0),
                    );
                    draw_color_swatch(
                        ui,
                        rgb16_to_color32(self.unit.secondary_color),
                        Vec2::new(64.0, 22.0),
                    );
                    ui.label(
                        RichText::new(format!(
                            "Primary {}  /  Secondary {}",
                            rgb16_hex_string(self.unit.primary_color),
                            rgb16_hex_string(self.unit.secondary_color)
                        ))
                        .small()
                        .monospace()
                        .color(palette.secondary_text),
                    );
                });
                ui.add_space(6.0);
                egui::Grid::new(("unit_colors", key.id.0))
                    .num_columns(2)
                    .spacing([14.0, 6.0])
                    .show(ui, |ui| {
                        render_rgb16_color_row(
                            ui,
                            "Primary Color",
                            &mut self.unit.primary_color,
                            read_only,
                        );
                        ui.end_row();
                        render_rgb16_color_row(
                            ui,
                            "Secondary Color",
                            &mut self.unit.secondary_color,
                            read_only,
                        );
                        ui.end_row();
                    });
            },
        );

        section_card(
            ui,
            "Texture Stack Slots (4x txst)",
            Some("Portrait and skin variant overrides"),
            |ui| {
                egui::Grid::new(("unit_txst", key.id.0))
                    .num_columns(2)
                    .spacing([14.0, 6.0])
                    .show(ui, |ui| {
                        for (i, slot) in self.unit.txst_slots.iter_mut().enumerate() {
                            render_tag_picker(
                                ui,
                                &format!("unit_txst_{}_{i}_{epoch}", key.id),
                                UNIT_TXST_LABELS[i],
                                slot,
                                &[FourCC(*b"txst")],
                                project,
                                catalog,
                                read_only,
                            );
                            ui.end_row();
                        }
                    });
            },
        );

        if self.unit != before {
            self.undo.record(before, &self.unit);
            self.dirty = self.unit != self.saved;
        }
    }
}

pub struct MonsterEditorState {
    pub monster: M3EditableMonsterTag,
    saved: M3EditableMonsterTag,
    pub undo: TagEditUndo<M3EditableMonsterTag>,
    pub dirty: bool,
    edit_epoch: u64,
}

impl MonsterEditorState {
    pub fn from_bytes(data: &[u8]) -> Result<Self> {
        let monster = M3EditableMonsterTag::from_bytes(data)?;
        let saved = monster.clone();
        Ok(Self {
            monster,
            saved,
            undo: TagEditUndo::default(),
            dirty: false,
            edit_epoch: 0,
        })
    }

    pub fn to_bytes(&self) -> Vec<u8> {
        self.monster.to_bytes()
    }

    pub fn mark_clean(&mut self) {
        self.saved = self.monster.clone();
        self.dirty = false;
    }

    pub fn can_undo(&self) -> bool {
        self.undo.can_undo()
    }

    pub fn can_redo(&self) -> bool {
        self.undo.can_redo()
    }

    pub fn apply_edit(&mut self, edit: impl FnOnce(&mut M3EditableMonsterTag)) {
        let before = self.monster.clone();
        edit(&mut self.monster);
        if self.monster != before {
            self.undo.record(before, &self.monster);
            self.dirty = self.monster != self.saved;
        }
    }

    pub fn undo(&mut self) -> bool {
        if self.undo.undo(&mut self.monster) {
            self.edit_epoch = self.edit_epoch.wrapping_add(1);
            self.dirty = self.monster != self.saved;
            true
        } else {
            false
        }
    }

    pub fn redo(&mut self) -> bool {
        if self.undo.redo(&mut self.monster) {
            self.edit_epoch = self.edit_epoch.wrapping_add(1);
            self.dirty = self.monster != self.saved;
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
        let serialized = self.monster.to_bytes();
        let bar = render_editor_bar_with_undo(
            ui,
            read_only,
            self.dirty,
            self.undo.undo_len(),
            self.undo.redo_len(),
            actions,
            || Ok((serialized, format!("Saved mons {key}"))),
        );
        if bar.undo {
            self.undo();
        }
        if bar.redo {
            self.redo();
        }

        let before = self.monster.clone();
        let epoch = self.edit_epoch;
        let palette = BallisticPalette::for_ui(ui);

        if self.monster.skmd_tag.is_none() {
            warn_banner(
                ui,
                "Skeletal model (skmd) is unset — this monster will have no 3D mesh in the viewport or game.",
            );
        }

        section_card(
            ui,
            "Flags & Core Stats",
            Some("Movement, vision, physical bounds, ammo, mana, and combat thresholds"),
            |ui| {
                render_flag_bits_u32(ui, &mut self.monster.flags, MONSTER_FLAG_DEFS, read_only);
                ui.add_space(8.0);
                ui.add_enabled_ui(!read_only, |ui| {
                    egui::Grid::new(("mons_stats", key.id.0))
                        .num_columns(4)
                        .spacing([14.0, 6.0])
                        .show(ui, |ui| {
                            ui.label("Sight Range");
                            ui.add(egui::DragValue::new(&mut self.monster.sight_range));
                            ui.label("Movement Speed");
                            ui.add(egui::DragValue::new(&mut self.monster.movement_speed));
                            ui.end_row();

                            ui.label("Turn Rate");
                            ui.add(egui::DragValue::new(&mut self.monster.turn_rate));
                            ui.label("Left-Handed Fraction");
                            ui.add(egui::DragValue::new(&mut self.monster.left_handed_fraction));
                            ui.end_row();

                            ui.label("Radius");
                            ui.add(egui::DragValue::new(&mut self.monster.radius));
                            ui.label("Height");
                            ui.add(egui::DragValue::new(&mut self.monster.height));
                            ui.end_row();

                            ui.label("Monster Class");
                            ui.add(egui::DragValue::new(&mut self.monster.monster_class));
                            ui.label("Carry Class");
                            ui.add(egui::DragValue::new(&mut self.monster.carry_class));
                            ui.end_row();

                            ui.label("Ammo Min / Delta");
                            ui.horizontal(|ui| {
                                ui.add(egui::DragValue::new(&mut self.monster.ammo_min));
                                ui.label("±");
                                ui.add(egui::DragValue::new(&mut self.monster.ammo_delta));
                            });
                            ui.label("Max Ammo");
                            ui.add(egui::DragValue::new(&mut self.monster.max_ammo));
                            ui.end_row();

                            ui.label("Max Mana");
                            ui.add(egui::DragValue::new(&mut self.monster.max_mana));
                            ui.label("Mana Regen");
                            ui.add(egui::DragValue::new(&mut self.monster.mana_regen));
                            ui.end_row();

                            ui.label("Explode Threshold");
                            ui.add(egui::DragValue::new(&mut self.monster.explode_threshold));
                            ui.label("Flinch Threshold");
                            ui.add(egui::DragValue::new(&mut self.monster.flinch_threshold));
                            ui.end_row();
                        });
                });
            },
        );

        section_card(
            ui,
            "Model, Physics & Linked Tags",
            Some("Core visual, physics, effect, string list, and death projectile groups"),
            |ui| {
                egui::Grid::new(("mons_refs", key.id.0))
                    .num_columns(2)
                    .spacing([14.0, 6.0])
                    .show(ui, |ui| {
                        render_tag_picker(
                            ui,
                            &format!("mons_skmd_{}_{epoch}", key.id),
                            "Skeletal Model (skmd)",
                            &mut self.monster.skmd_tag,
                            &[FourCC(*b"skmd")],
                            project,
                            catalog,
                            read_only,
                        );
                        ui.end_row();

                        render_tag_picker(
                            ui,
                            &format!("mons_obje_{}_{epoch}", key.id),
                            "Object Physics (obje)",
                            &mut self.monster.object_tag,
                            &[FourCC(*b"obje")],
                            project,
                            catalog,
                            read_only,
                        );
                        ui.end_row();

                        render_tag_picker(
                            ui,
                            &format!("mons_lpgr_{}_{epoch}", key.id),
                            "Local Effect (lpgr)",
                            &mut self.monster.lpgr_tag,
                            &[FourCC(*b"lpgr")],
                            project,
                            catalog,
                            read_only,
                        );
                        ui.end_row();

                        render_tag_picker(
                            ui,
                            &format!("mons_proj_ammo_{}_{epoch}", key.id),
                            "Ammo Projectile (proj)",
                            &mut self.monster.proj_ammo,
                            &[FourCC(*b"proj")],
                            project,
                            catalog,
                            read_only,
                        );
                        ui.end_row();

                        render_tag_picker(
                            ui,
                            &format!("mons_ammo_icon_{}_{epoch}", key.id),
                            "Ammo Icon (txst / spri / .256)",
                            &mut self.monster.ammo_icon_tag,
                            &[FourCC(*b"txst"), FourCC(*b"spri"), FourCC(*b".256")],
                            project,
                            catalog,
                            read_only,
                        );
                        ui.end_row();

                        render_tag_picker(
                            ui,
                            &format!("mons_prgr_exp_{}_{epoch}", key.id),
                            "Exploding Group (prgr)",
                            &mut self.monster.prgr_exploding,
                            &[FourCC(*b"prgr")],
                            project,
                            catalog,
                            read_only,
                        );
                        ui.end_row();

                        render_tag_picker(
                            ui,
                            &format!("mons_prgr_die_{}_{epoch}", key.id),
                            "Dying Group (prgr)",
                            &mut self.monster.prgr_dying,
                            &[FourCC(*b"prgr")],
                            project,
                            catalog,
                            read_only,
                        );
                        ui.end_row();

                        render_tag_picker(
                            ui,
                            &format!("mons_prgr_mel_{}_{epoch}", key.id),
                            "Melee Death Group (prgr)",
                            &mut self.monster.prgr_melee_death,
                            &[FourCC(*b"prgr")],
                            project,
                            catalog,
                            read_only,
                        );
                        ui.end_row();
                    });

                ui.add_space(6.0);
                egui::CollapsingHeader::new("String Lists (4x stli) & Extra Groups (4x prgr)")
                    .id_salt(("mons_stli_extra", key.id.0))
                    .default_open(false)
                    .show(ui, |ui| {
                        egui::Grid::new(("mons_stli_grid", key.id.0))
                            .num_columns(2)
                            .spacing([14.0, 5.0])
                            .show(ui, |ui| {
                                for (i, stli) in self.monster.stli_refs.iter_mut().enumerate() {
                                    render_tag_picker(
                                        ui,
                                        &format!("mons_stli_{}_{i}_{epoch}", key.id),
                                        MONSTER_STLI_LABELS[i],
                                        stli,
                                        &[FourCC(*b"stli")],
                                        project,
                                        catalog,
                                        read_only,
                                    );
                                    ui.end_row();
                                }
                                for (i, prgr) in self.monster.extra_prgr_refs.iter_mut().enumerate()
                                {
                                    render_tag_picker(
                                        ui,
                                        &format!("mons_xprgr_{}_{i}_{epoch}", key.id),
                                        MONSTER_EXTRA_PRGR_LABELS[i],
                                        prgr,
                                        &[FourCC(*b"prgr")],
                                        project,
                                        catalog,
                                        read_only,
                                    );
                                    ui.end_row();
                                }
                            });
                    });

                ui.add_space(4.0);
                let set_sounds = self
                    .monster
                    .sound_tags
                    .iter()
                    .filter(|s| s.is_some())
                    .count();
                egui::CollapsingHeader::new(format!("Sound References ({set_sounds} / 10 set)"))
                    .id_salt(("mons_sounds_hdr", key.id.0))
                    .default_open(false)
                    .show(ui, |ui| {
                        egui::Grid::new(("mons_sounds_grid", key.id.0))
                            .num_columns(2)
                            .spacing([14.0, 5.0])
                            .show(ui, |ui| {
                                for (i, snd) in self.monster.sound_tags.iter_mut().enumerate() {
                                    render_tag_picker(
                                        ui,
                                        &format!("mons_snd_{}_{i}_{epoch}", key.id),
                                        MONSTER_SOUND_LABELS[i],
                                        snd,
                                        &[FourCC(*b"soun")],
                                        project,
                                        catalog,
                                        read_only,
                                    );
                                    ui.end_row();
                                }
                            });
                    });
            },
        );

        let impassable_count = self
            .monster
            .terrain_speed_factors
            .iter()
            .filter(|&&sf| sf == 0)
            .count();
        section_card(
            ui,
            "Terrain Passability & Speed Table (16 Types)",
            Some(&format!(
                "Speed factor 0 = impassable ({impassable_count} / 16 impassable)"
            )),
            |ui| {
                egui::Grid::new(("mons_terrain", key.id.0))
                    .num_columns(5)
                    .spacing([14.0, 4.0])
                    .striped(true)
                    .show(ui, |ui| {
                        ui.label(
                            RichText::new("Terrain Type")
                                .strong()
                                .color(palette.secondary_text),
                        );
                        ui.label(
                            RichText::new("Path Cost")
                                .strong()
                                .color(palette.secondary_text),
                        );
                        ui.label(
                            RichText::new("Speed Factor")
                                .strong()
                                .color(palette.secondary_text),
                        );
                        ui.label(RichText::new("Rate").strong().color(palette.secondary_text));
                        ui.label(
                            RichText::new("Passability")
                                .strong()
                                .color(palette.secondary_text),
                        );
                        ui.end_row();

                        for (i, info) in TERRAIN_TYPES.iter().enumerate() {
                            let speed = self.monster.terrain_speed_factors[i];
                            let impassable = speed == 0;
                            ui.horizontal(|ui| {
                                let swatch = Color32::from_rgb(
                                    (info.color[0] * 255.0).round() as u8,
                                    (info.color[1] * 255.0).round() as u8,
                                    (info.color[2] * 255.0).round() as u8,
                                );
                                draw_color_swatch(ui, swatch, Vec2::new(12.0, 12.0));
                                let name_color = if impassable {
                                    palette.status_error_text
                                } else {
                                    palette.body_text
                                };
                                ui.label(
                                    RichText::new(format!("[{i:02}] {}", info.name))
                                        .color(name_color),
                                );
                            });

                            ui.add_enabled(
                                !read_only,
                                egui::DragValue::new(&mut self.monster.terrain_costs[i]),
                            );
                            ui.add_enabled(
                                !read_only,
                                egui::DragValue::new(&mut self.monster.terrain_speed_factors[i]),
                            );

                            let updated_speed = self.monster.terrain_speed_factors[i];
                            if updated_speed == 0 {
                                ui.label(
                                    RichText::new("0%")
                                        .monospace()
                                        .color(palette.status_error_text),
                                );
                                status_pill(
                                    ui,
                                    "Impassable",
                                    palette.badge_invalid_bg,
                                    palette.badge_text,
                                );
                            } else {
                                let pct = (f32::from(updated_speed) / 255.0) * 100.0;
                                ui.label(
                                    RichText::new(format!("{pct:.0}%"))
                                        .monospace()
                                        .color(palette.secondary_text),
                                );
                                status_pill(
                                    ui,
                                    "Passable",
                                    palette.badge_valid_bg,
                                    palette.badge_text,
                                );
                            }
                            ui.end_row();
                        }
                    });
            },
        );

        let active_attacks = self.monster.clamped_attack_count();
        section_card(
            ui,
            "Attacks (up to 4)",
            Some(&format!("{active_attacks} active")),
            |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.label("Active Attack Count");
                    ui.add_enabled(
                        !read_only,
                        egui::DragValue::new(&mut self.monster.attack_count)
                            .range(0..=M3EditableMonsterTag::MAX_ATTACKS as i16),
                    );
                });
                ui.add_space(6.0);

                let active_count = self.monster.clamped_attack_count();
                for (i, atk) in self.monster.attacks.iter_mut().enumerate() {
                    let is_active = i < active_count;
                    let proj_text = atk
                        .projectile_tag
                        .map_or_else(|| "none".to_owned(), |id| id.to_string());
                    let header_title = format!(
                        "Attack {} — proj: {}  |  range {}..{}  |  {}",
                        i + 1,
                        proj_text,
                        atk.min_range,
                        atk.max_range,
                        if is_active { "Active" } else { "Inactive" }
                    );
                    egui::CollapsingHeader::new(header_title)
                        .id_salt(("mons_atk", key.id.0, i))
                        .default_open(is_active)
                        .show(ui, |ui| {
                            render_monster_attack_editor(
                                ui, key, i, epoch, atk, project, catalog, read_only,
                            );
                        });
                    ui.add_space(4.0);
                }
            },
        );

        section_card(
            ui,
            "Animation States (32 Slots)",
            Some("Sequence indices mapped to skeletal animation states (-1 = unset)"),
            |ui| {
                egui::CollapsingHeader::new("Edit 32 Animation State Indices")
                    .id_salt(("mons_anims", key.id.0))
                    .default_open(false)
                    .show(ui, |ui| {
                        ui.add_enabled_ui(!read_only, |ui| {
                            egui::Grid::new(("mons_anim_grid", key.id.0))
                                .num_columns(8)
                                .spacing([8.0, 4.0])
                                .show(ui, |ui| {
                                    for (i, state) in
                                        self.monster.anim_states.iter_mut().enumerate()
                                    {
                                        ui.label(
                                            RichText::new(format!("[{i:02}]"))
                                                .small()
                                                .monospace()
                                                .color(palette.muted_text),
                                        );
                                        ui.add(egui::DragValue::new(state));
                                        if (i + 1) % 4 == 0 {
                                            ui.end_row();
                                        }
                                    }
                                });
                        });
                    });
            },
        );

        if self.monster != before {
            self.undo.record(before, &self.monster);
            self.dirty = self.monster != self.saved;
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn render_monster_attack_editor(
    ui: &mut egui::Ui,
    key: TagKey,
    attack_idx: usize,
    epoch: u64,
    atk: &mut M3EditableMonsterAttack,
    project: &PluginProject,
    catalog: Option<&TagCatalog>,
    read_only: bool,
) {
    egui::Grid::new(("mons_atk_ref", key.id.0, attack_idx))
        .num_columns(2)
        .spacing([12.0, 5.0])
        .show(ui, |ui| {
            render_tag_picker(
                ui,
                &format!("mons_atk_proj_{}_{attack_idx}_{epoch}", key.id),
                "Projectile (proj)",
                &mut atk.projectile_tag,
                &[FourCC(*b"proj")],
                project,
                catalog,
                read_only,
            );
            ui.end_row();
        });
    ui.add_space(4.0);
    ui.add_enabled_ui(!read_only, |ui| {
        egui::Grid::new(("mons_atk_fields", key.id.0, attack_idx))
            .num_columns(4)
            .spacing([12.0, 5.0])
            .show(ui, |ui| {
                ui.label("Flags");
                render_hex_u16_field(ui, &mut atk.flags, read_only);
                ui.label("Extra Flags");
                render_hex_u16_field(ui, &mut atk.flags_3c, read_only);
                ui.end_row();

                ui.label("Min Range");
                ui.add(egui::DragValue::new(&mut atk.min_range));
                ui.label("Max Range");
                ui.add(egui::DragValue::new(&mut atk.max_range));
                ui.end_row();

                ui.label("Velocity Min");
                ui.add(egui::DragValue::new(&mut atk.velocity_min));
                ui.label("Velocity Delta");
                ui.add(egui::DragValue::new(&mut atk.velocity_delta));
                ui.end_row();

                ui.label("Repetitions");
                ui.add(egui::DragValue::new(&mut atk.repetitions));
                ui.label("Miss Fraction");
                ui.add(egui::DragValue::new(&mut atk.miss_fraction));
                ui.end_row();

                ui.label("Aim Error");
                ui.add(egui::DragValue::new(&mut atk.error));
                ui.label("Mana Cost");
                ui.add(egui::DragValue::new(&mut atk.mana_cost));
                ui.end_row();

                ui.label("Recovery Time");
                ui.add(egui::DragValue::new(&mut atk.recovery_time));
                ui.label("Recovery Exp");
                ui.add(egui::DragValue::new(&mut atk.recovery_exp));
                ui.end_row();
            });
    });
}

pub struct ProjectileEditorState {
    pub projectile: M3EditableProjectileTag,
    saved: M3EditableProjectileTag,
    pub undo: TagEditUndo<M3EditableProjectileTag>,
    pub dirty: bool,
    edit_epoch: u64,
}

impl ProjectileEditorState {
    pub fn from_bytes(data: &[u8]) -> Result<Self> {
        let projectile = M3EditableProjectileTag::from_bytes(data)?;
        let saved = projectile.clone();
        Ok(Self {
            projectile,
            saved,
            undo: TagEditUndo::default(),
            dirty: false,
            edit_epoch: 0,
        })
    }

    pub fn to_bytes(&self) -> Vec<u8> {
        self.projectile.to_bytes()
    }

    pub fn mark_clean(&mut self) {
        self.saved = self.projectile.clone();
        self.dirty = false;
    }

    pub fn can_undo(&self) -> bool {
        self.undo.can_undo()
    }

    pub fn can_redo(&self) -> bool {
        self.undo.can_redo()
    }

    pub fn apply_edit(&mut self, edit: impl FnOnce(&mut M3EditableProjectileTag)) {
        let before = self.projectile.clone();
        edit(&mut self.projectile);
        if self.projectile != before {
            self.undo.record(before, &self.projectile);
            self.dirty = self.projectile != self.saved;
        }
    }

    pub fn undo(&mut self) -> bool {
        if self.undo.undo(&mut self.projectile) {
            self.edit_epoch = self.edit_epoch.wrapping_add(1);
            self.dirty = self.projectile != self.saved;
            true
        } else {
            false
        }
    }

    pub fn redo(&mut self) -> bool {
        if self.undo.redo(&mut self.projectile) {
            self.edit_epoch = self.edit_epoch.wrapping_add(1);
            self.dirty = self.projectile != self.saved;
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
        let serialized = self.projectile.to_bytes();
        let bar = render_editor_bar_with_undo(
            ui,
            read_only,
            self.dirty,
            self.undo.undo_len(),
            self.undo.redo_len(),
            actions,
            || Ok((serialized, format!("Saved proj {key}"))),
        );
        if bar.undo {
            self.undo();
        }
        if bar.redo {
            self.redo();
        }

        let before = self.projectile.clone();
        let epoch = self.edit_epoch;

        section_card(
            ui,
            "Flags, Classification & Sequences",
            Some("Behavior flags, class IDs, scale, and visual sequence slots"),
            |ui| {
                render_flag_bits_u32(
                    ui,
                    &mut self.projectile.flags,
                    PROJECTILE_FLAG_DEFS,
                    read_only,
                );
                ui.add_space(6.0);
                ui.add_enabled_ui(!read_only, |ui| {
                    egui::Grid::new(("proj_class", key.id.0))
                        .num_columns(4)
                        .spacing([10.0, 5.0])
                        .show(ui, |ui| {
                            ui.label("Class");
                            ui.add(egui::DragValue::new(&mut self.projectile.class));
                            ui.label("Carry Class");
                            ui.add(egui::DragValue::new(&mut self.projectile.carry_class));
                            ui.end_row();

                            ui.label("Media Group");
                            ui.add(egui::DragValue::new(&mut self.projectile.media_group_type));
                            ui.label("Group / Extra Scale");
                            ui.horizontal(|ui| {
                                ui.add(egui::DragValue::new(&mut self.projectile.group_scale));
                                ui.label("/");
                                ui.add(egui::DragValue::new(&mut self.projectile.extra_scale));
                            });
                            ui.end_row();

                            ui.label("Sequences (0/1/2)");
                            ui.horizontal(|ui| {
                                for seq in &mut self.projectile.sequences {
                                    ui.add(egui::DragValue::new(seq));
                                }
                            });
                            ui.label("Anim Speed ± Δ");
                            ui.horizontal(|ui| {
                                ui.add(egui::DragValue::new(&mut self.projectile.anim_speed));
                                ui.label("±");
                                ui.add(egui::DragValue::new(&mut self.projectile.anim_speed_delta));
                            });
                            ui.end_row();
                        });
                });
            },
        );

        section_card(
            ui,
            "Flight, Homing & Contrail Dynamics",
            Some("Speed, lifespan, delay, homing turn rate, contrail emission, and impact chances"),
            |ui| {
                ui.add_enabled_ui(!read_only, |ui| {
                    egui::Grid::new(("proj_flight", key.id.0))
                        .num_columns(4)
                        .spacing([10.0, 5.0])
                        .show(ui, |ui| {
                            ui.label("Speed ± Δ");
                            ui.horizontal(|ui| {
                                ui.add(egui::DragValue::new(&mut self.projectile.speed));
                                ui.label("±");
                                ui.add(egui::DragValue::new(&mut self.projectile.speed_delta));
                            });
                            ui.label("Velocity Error");
                            ui.add(egui::DragValue::new(&mut self.projectile.velocity_error));
                            ui.end_row();

                            ui.label("Lifespan ± Δ");
                            ui.horizontal(|ui| {
                                ui.add(egui::DragValue::new(&mut self.projectile.lifespan));
                                ui.label("±");
                                ui.add(egui::DragValue::new(&mut self.projectile.lifespan_delta));
                            });
                            ui.label("Delay ± Δ");
                            ui.horizontal(|ui| {
                                ui.add(egui::DragValue::new(&mut self.projectile.delay));
                                ui.label("±");
                                ui.add(egui::DragValue::new(&mut self.projectile.delay_delta));
                            });
                            ui.end_row();

                            ui.label("Homing Turn Rate");
                            ui.add(egui::DragValue::new(&mut self.projectile.turn_rate));
                            ui.label("Contrail Ticks / #");
                            ui.horizontal(|ui| {
                                ui.add(egui::DragValue::new(&mut self.projectile.contrail_ticks));
                                ui.label("/");
                                ui.add(egui::DragValue::new(&mut self.projectile.contrail_count));
                            });
                            ui.end_row();

                            ui.label("Contrail Fraction");
                            ui.add(egui::DragValue::new(&mut self.projectile.contrail_fraction));
                            ui.label("Target / Step");
                            ui.horizontal(|ui| {
                                ui.add(egui::DragValue::new(
                                    &mut self.projectile.contrail_fraction_target,
                                ));
                                ui.label("/");
                                ui.add(egui::DragValue::new(
                                    &mut self.projectile.contrail_fraction_step,
                                ));
                            });
                            ui.end_row();

                            ui.label("Impact / Coll.");
                            ui.horizontal(|ui| {
                                ui.add(egui::DragValue::new(&mut self.projectile.impact_chance));
                                ui.label("/");
                                ui.add(egui::DragValue::new(&mut self.projectile.collision_chance));
                            });
                            ui.label("Media Chance");
                            ui.add(egui::DragValue::new(&mut self.projectile.media_chance));
                            ui.end_row();
                        });
                });
            },
        );

        section_card(
            ui,
            "Damage Definition (16 B)",
            Some("Damage type, flags, rolled amount, blast radius, expansion, and velocity scale"),
            |ui| {
                render_damage_definition_editor(ui, key, &mut self.projectile.damage, read_only);
            },
        );

        section_card(
            ui,
            "Visuals, Detonation, Effects & Audio",
            Some("Referenced models, physics, detonation/secondary groups, contrails, and sounds"),
            |ui| {
                egui::Grid::new(("proj_refs", key.id.0))
                    .num_columns(2)
                    .spacing([14.0, 6.0])
                    .show(ui, |ui| {
                        render_tag_picker(
                            ui,
                            &format!("proj_vis_{}_{epoch}", key.id),
                            "Visual (skmd / spri / .256)",
                            &mut self.projectile.visual_tag,
                            &[FourCC(*b"skmd"), FourCC(*b"spri"), FourCC(*b".256")],
                            project,
                            catalog,
                            read_only,
                        );
                        ui.end_row();

                        render_tag_picker(
                            ui,
                            &format!("proj_obje_{}_{epoch}", key.id),
                            "Object Physics (obje)",
                            &mut self.projectile.object_tag,
                            &[FourCC(*b"obje")],
                            project,
                            catalog,
                            read_only,
                        );
                        ui.end_row();

                        render_tag_picker(
                            ui,
                            &format!("proj_det_{}_{epoch}", key.id),
                            "Detonation Group (prgr)",
                            &mut self.projectile.detonation_group,
                            &[FourCC(*b"prgr")],
                            project,
                            catalog,
                            read_only,
                        );
                        ui.end_row();

                        render_tag_picker(
                            ui,
                            &format!("proj_ctrail_{}_{epoch}", key.id),
                            "Contrail (proj / lpgr / spri)",
                            &mut self.projectile.contrail_tag,
                            &[FourCC(*b"proj"), FourCC(*b"lpgr"), FourCC(*b"spri")],
                            project,
                            catalog,
                            read_only,
                        );
                        ui.end_row();

                        render_tag_picker(
                            ui,
                            &format!("proj_ligh_{}_{epoch}", key.id),
                            "Lightning (ligh)",
                            &mut self.projectile.lightning_tag,
                            &[FourCC(*b"ligh")],
                            project,
                            catalog,
                            read_only,
                        );
                        ui.end_row();

                        render_tag_picker(
                            ui,
                            &format!("proj_secp_{}_{epoch}", key.id),
                            "Secondary Projectile (proj)",
                            &mut self.projectile.secondary_projectile,
                            &[FourCC(*b"proj")],
                            project,
                            catalog,
                            read_only,
                        );
                        ui.end_row();

                        render_tag_picker(
                            ui,
                            &format!("proj_secg_{}_{epoch}", key.id),
                            "Secondary Group (prgr)",
                            &mut self.projectile.secondary_group,
                            &[FourCC(*b"prgr")],
                            project,
                            catalog,
                            read_only,
                        );
                        ui.end_row();

                        render_tag_picker(
                            ui,
                            &format!("proj_prgr7c_{}_{epoch}", key.id),
                            "Extra Group (prgr)",
                            &mut self.projectile.prgr_7c,
                            &[FourCC(*b"prgr")],
                            project,
                            catalog,
                            read_only,
                        );
                        ui.end_row();

                        render_tag_picker(
                            ui,
                            &format!("proj_lpgr_{}_{epoch}", key.id),
                            "Local Group (lpgr)",
                            &mut self.projectile.lpgr_tag,
                            &[FourCC(*b"lpgr")],
                            project,
                            catalog,
                            read_only,
                        );
                        ui.end_row();

                        render_tag_picker(
                            ui,
                            &format!("proj_txst64_{}_{epoch}", key.id),
                            "Primary Texture Stack (txst)",
                            &mut self.projectile.txst_64,
                            &[FourCC(*b"txst")],
                            project,
                            catalog,
                            read_only,
                        );
                        ui.end_row();

                        render_tag_picker(
                            ui,
                            &format!("proj_txst80_{}_{epoch}", key.id),
                            "Effect Texture Stack (txst)",
                            &mut self.projectile.texture_stack,
                            &[FourCC(*b"txst")],
                            project,
                            catalog,
                            read_only,
                        );
                        ui.end_row();

                        render_tag_picker(
                            ui,
                            &format!("proj_arti_{}_{epoch}", key.id),
                            "Artifact (arti)",
                            &mut self.projectile.artifact_tag,
                            &[FourCC(*b"arti")],
                            project,
                            catalog,
                            read_only,
                        );
                        ui.end_row();

                        for (i, snd) in self.projectile.sounds.iter_mut().enumerate() {
                            render_tag_picker(
                                ui,
                                &format!("proj_snd_{}_{i}_{epoch}", key.id),
                                PROJECTILE_SOUND_LABELS[i],
                                snd,
                                &[FourCC(*b"soun")],
                                project,
                                catalog,
                                read_only,
                            );
                            ui.end_row();
                        }
                    });
            },
        );

        if self.projectile != before {
            self.undo.record(before, &self.projectile);
            self.dirty = self.projectile != self.saved;
        }
    }
}

fn render_damage_definition_editor(
    ui: &mut egui::Ui,
    key: TagKey,
    dmg: &mut M3EditableDamage,
    read_only: bool,
) {
    render_flag_bits_u16(ui, &mut dmg.flags, DAMAGE_FLAG_DEFS, read_only);
    ui.add_space(6.0);
    ui.add_enabled_ui(!read_only, |ui| {
        egui::Grid::new(("proj_dmg_grid", key.id.0))
            .num_columns(4)
            .spacing([14.0, 6.0])
            .show(ui, |ui| {
                ui.label("Damage Type");
                ui.horizontal(|ui| {
                    egui::ComboBox::from_id_salt(("proj_dmg_type", key.id.0))
                        .width(140.0)
                        .selected_text(damage_type_label(dmg.damage_type))
                        .show_ui(ui, |ui| {
                            for &(val, name) in DAMAGE_TYPE_OPTIONS {
                                ui.selectable_value(&mut dmg.damage_type, val, name);
                            }
                        });
                    ui.add(egui::DragValue::new(&mut dmg.damage_type));
                });
                ui.label("Velocity Scale");
                ui.add(egui::DragValue::new(&mut dmg.velocity_scale));
                ui.end_row();

                ui.label("Damage Min");
                ui.add(egui::DragValue::new(&mut dmg.damage_min));
                ui.label("Damage Delta");
                ui.add(egui::DragValue::new(&mut dmg.damage_delta));
                ui.end_row();

                ui.label("Radius Min");
                ui.add(egui::DragValue::new(&mut dmg.radius_min));
                ui.label("Radius Delta");
                ui.add(egui::DragValue::new(&mut dmg.radius_delta));
                ui.end_row();

                ui.label("Rate of Expansion");
                ui.add(egui::DragValue::new(&mut dmg.rate_of_expansion));
                ui.label("");
                ui.label("");
                ui.end_row();
            });
    });
}

pub struct ProjectileGroupEditorState {
    pub group: M3EditableProjectileGroupTag,
    saved: M3EditableProjectileGroupTag,
    pub undo: TagEditUndo<M3EditableProjectileGroupTag>,
    pub dirty: bool,
    edit_epoch: u64,
}

impl ProjectileGroupEditorState {
    pub fn from_bytes(data: &[u8]) -> Result<Self> {
        let group = M3EditableProjectileGroupTag::from_bytes(data)?;
        let saved = group.clone();
        Ok(Self {
            group,
            saved,
            undo: TagEditUndo::default(),
            dirty: false,
            edit_epoch: 0,
        })
    }

    pub fn to_bytes(&self) -> Vec<u8> {
        self.group.to_bytes()
    }

    pub fn mark_clean(&mut self) {
        self.saved = self.group.clone();
        self.dirty = false;
    }

    pub fn can_undo(&self) -> bool {
        self.undo.can_undo()
    }

    pub fn can_redo(&self) -> bool {
        self.undo.can_redo()
    }

    pub fn apply_edit(&mut self, edit: impl FnOnce(&mut M3EditableProjectileGroupTag)) {
        let before = self.group.clone();
        edit(&mut self.group);
        if self.group != before {
            self.undo.record(before, &self.group);
            self.dirty = self.group != self.saved;
        }
    }

    pub fn add_part(&mut self) -> bool {
        if self.group.parts.len() >= M3EditableProjectileGroupTag::MAX_PARTS {
            return false;
        }
        self.apply_edit(|g| g.parts.push(M3EditableProjectileGroupPart::default()));
        self.edit_epoch = self.edit_epoch.wrapping_add(1);
        true
    }

    pub fn duplicate_part(&mut self, index: usize) -> bool {
        if index >= self.group.parts.len()
            || self.group.parts.len() >= M3EditableProjectileGroupTag::MAX_PARTS
        {
            return false;
        }
        self.apply_edit(|g| {
            let copy = g.parts[index].clone();
            g.parts.insert(index + 1, copy);
        });
        self.edit_epoch = self.edit_epoch.wrapping_add(1);
        true
    }

    pub fn remove_part(&mut self, index: usize) -> bool {
        if index >= self.group.parts.len() {
            return false;
        }
        self.apply_edit(|g| {
            g.parts.remove(index);
        });
        self.edit_epoch = self.edit_epoch.wrapping_add(1);
        true
    }

    pub fn move_part_up(&mut self, index: usize) -> bool {
        if index == 0 || index >= self.group.parts.len() {
            return false;
        }
        self.apply_edit(|g| g.parts.swap(index, index - 1));
        self.edit_epoch = self.edit_epoch.wrapping_add(1);
        true
    }

    pub fn move_part_down(&mut self, index: usize) -> bool {
        if index + 1 >= self.group.parts.len() {
            return false;
        }
        self.apply_edit(|g| g.parts.swap(index, index + 1));
        self.edit_epoch = self.edit_epoch.wrapping_add(1);
        true
    }

    pub fn undo(&mut self) -> bool {
        if self.undo.undo(&mut self.group) {
            self.edit_epoch = self.edit_epoch.wrapping_add(1);
            self.dirty = self.group != self.saved;
            true
        } else {
            false
        }
    }

    pub fn redo(&mut self) -> bool {
        if self.undo.redo(&mut self.group) {
            self.edit_epoch = self.edit_epoch.wrapping_add(1);
            self.dirty = self.group != self.saved;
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
        let serialized = self.group.to_bytes();
        let bar = render_editor_bar_with_undo(
            ui,
            read_only,
            self.dirty,
            self.undo.undo_len(),
            self.undo.redo_len(),
            actions,
            || Ok((serialized, format!("Saved prgr {key}"))),
        );
        if bar.undo {
            self.undo();
        }
        if bar.redo {
            self.redo();
        }

        let before = self.group.clone();
        let epoch = self.edit_epoch;
        let palette = BallisticPalette::for_ui(ui);

        section_card(
            ui,
            "Group Flags & Linked Effects",
            Some("Triggered mesh effect, sound, and local projectile group"),
            |ui| {
                egui::Grid::new(("prgr_hdr", key.id.0))
                    .num_columns(2)
                    .spacing([14.0, 6.0])
                    .show(ui, |ui| {
                        ui.label("Flags");
                        render_hex_u32_field(ui, &mut self.group.flags, read_only);
                        ui.end_row();

                        render_tag_picker(
                            ui,
                            &format!("prgr_meef_{}_{epoch}", key.id),
                            "Mesh Effect (meef)",
                            &mut self.group.mesh_effect,
                            &[FourCC(*b"meef")],
                            project,
                            catalog,
                            read_only,
                        );
                        ui.end_row();

                        render_tag_picker(
                            ui,
                            &format!("prgr_soun_{}_{epoch}", key.id),
                            "Sound (soun)",
                            &mut self.group.sound,
                            &[FourCC(*b"soun")],
                            project,
                            catalog,
                            read_only,
                        );
                        ui.end_row();

                        render_tag_picker(
                            ui,
                            &format!("prgr_lpgr_{}_{epoch}", key.id),
                            "Local Group (lpgr)",
                            &mut self.group.local_group,
                            &[FourCC(*b"lpgr")],
                            project,
                            catalog,
                            read_only,
                        );
                        ui.end_row();
                    });
            },
        );

        enum PartListOp {
            Add,
            Duplicate(usize),
            Delete(usize),
            MoveUp(usize),
            MoveDown(usize),
        }
        let mut pending_op: Option<PartListOp> = None;

        let part_count = self.group.parts.len();
        let can_add = !read_only && part_count < M3EditableProjectileGroupTag::MAX_PARTS;
        section_card(
            ui,
            &format!(
                "Projectile Parts ({part_count} / {})",
                M3EditableProjectileGroupTag::MAX_PARTS
            ),
            Some("Add, duplicate, delete, or reorder up to 15 spawned projectile parts"),
            |ui| {
                ui.horizontal(|ui| {
                    if ui
                        .add_enabled(
                            can_add,
                            egui::Button::new(RichText::new("+ Add Part").color(if can_add {
                                palette.primary_btn_text
                            } else {
                                palette.muted_text
                            }))
                            .fill(if can_add {
                                palette.primary_btn_bg
                            } else {
                                palette.meta_badge_bg
                            }),
                        )
                        .clicked()
                    {
                        pending_op = Some(PartListOp::Add);
                    }
                    if part_count >= M3EditableProjectileGroupTag::MAX_PARTS {
                        ui.label(
                            RichText::new("Maximum 15 parts reached")
                                .small()
                                .color(palette.status_warn_text),
                        );
                    }
                });
                ui.add_space(6.0);

                if self.group.parts.is_empty() {
                    ui.label(
                        RichText::new("No parts configured. Click '+ Add Part' to add one.")
                            .color(palette.muted_text),
                    );
                }

                for (idx, part) in self.group.parts.iter_mut().enumerate() {
                    let sub_w = (ui.available_width() - 28.0).max(220.0);
                    egui::Frame::new()
                        .fill(palette.panel_bg)
                        .stroke(Stroke::new(1.0, palette.panel_border))
                        .corner_radius(CornerRadius::same(5))
                        .inner_margin(Margin::same(10))
                        .show(ui, |ui| {
                            ui.set_width(sub_w);
                            ui.set_max_width(sub_w);
                            ui.horizontal(|ui| {
                                let proj_lbl = part
                                    .projectile_tag
                                    .map_or_else(|| "(none)".to_owned(), |id| id.to_string());
                                ui.label(
                                    RichText::new(format!("Part #{idx}"))
                                        .strong()
                                        .color(palette.heading_text),
                                );
                                status_pill(
                                    ui,
                                    &format!("proj: {proj_lbl}"),
                                    palette.meta_badge_bg,
                                    palette.meta_badge_text,
                                );
                                ui.label(
                                    RichText::new(format!(
                                        "count {} ± {}",
                                        part.count_min, part.count_delta
                                    ))
                                    .small()
                                    .color(palette.secondary_text),
                                );

                                ui.with_layout(
                                    egui::Layout::right_to_left(egui::Align::Center),
                                    |ui| {
                                        ui.add_space(4.0);
                                        if ui
                                            .add_enabled(
                                                !read_only,
                                                egui::Button::new(
                                                    RichText::new("Delete")
                                                        .small()
                                                        .color(palette.danger_btn_text),
                                                )
                                                .fill(palette.danger_btn_bg),
                                            )
                                            .clicked()
                                        {
                                            pending_op = Some(PartListOp::Delete(idx));
                                        }
                                        if ui
                                            .add_enabled(
                                                can_add,
                                                egui::Button::new("Duplicate").small(),
                                            )
                                            .clicked()
                                        {
                                            pending_op = Some(PartListOp::Duplicate(idx));
                                        }
                                        if ui
                                            .add_enabled(
                                                !read_only && idx + 1 < part_count,
                                                egui::Button::new("Down").small(),
                                            )
                                            .clicked()
                                        {
                                            pending_op = Some(PartListOp::MoveDown(idx));
                                        }
                                        if ui
                                            .add_enabled(
                                                !read_only && idx > 0,
                                                egui::Button::new("Up").small(),
                                            )
                                            .clicked()
                                        {
                                            pending_op = Some(PartListOp::MoveUp(idx));
                                        }
                                    },
                                );
                            });
                            ui.add_space(6.0);

                            egui::Grid::new(("prgr_part_refs", key.id.0, idx))
                                .num_columns(2)
                                .spacing([12.0, 5.0])
                                .show(ui, |ui| {
                                    render_tag_picker(
                                        ui,
                                        &format!("prgr_p_{}_{idx}_{epoch}", key.id),
                                        "Projectile (proj)",
                                        &mut part.projectile_tag,
                                        &[FourCC(*b"proj")],
                                        project,
                                        catalog,
                                        read_only,
                                    );
                                    ui.end_row();
                                    render_tag_picker(
                                        ui,
                                        &format!("prgr_ap_{}_{idx}_{epoch}", key.id),
                                        "Alt Projectile (proj)",
                                        &mut part.alt_projectile_tag,
                                        &[FourCC(*b"proj")],
                                        project,
                                        catalog,
                                        read_only,
                                    );
                                    ui.end_row();
                                });
                            ui.add_space(4.0);
                            ui.add_enabled_ui(!read_only, |ui| {
                                egui::Grid::new(("prgr_part_vals", key.id.0, idx))
                                    .num_columns(4)
                                    .spacing([12.0, 5.0])
                                    .show(ui, |ui| {
                                        ui.label("Part Flags");
                                        render_hex_u32_field(ui, &mut part.flags, read_only);
                                        ui.label("Threshold");
                                        ui.add(egui::DragValue::new(&mut part.threshold));
                                        ui.end_row();

                                        ui.label("Count Min");
                                        ui.add(egui::DragValue::new(&mut part.count_min));
                                        ui.label("Count Delta");
                                        ui.add(egui::DragValue::new(&mut part.count_delta));
                                        ui.end_row();

                                        ui.label("Height Min");
                                        ui.add(egui::DragValue::new(&mut part.height_min));
                                        ui.label("Height Delta");
                                        ui.add(egui::DragValue::new(&mut part.height_delta));
                                        ui.end_row();
                                    });
                            });
                        });
                    ui.add_space(6.0);
                }
            },
        );

        let mut list_mutated = false;
        if let Some(op) = pending_op {
            match op {
                PartListOp::Add => {
                    if self.group.parts.len() < M3EditableProjectileGroupTag::MAX_PARTS {
                        self.group
                            .parts
                            .push(M3EditableProjectileGroupPart::default());
                        list_mutated = true;
                    }
                }
                PartListOp::Duplicate(i) => {
                    if i < self.group.parts.len()
                        && self.group.parts.len() < M3EditableProjectileGroupTag::MAX_PARTS
                    {
                        let copy = self.group.parts[i].clone();
                        self.group.parts.insert(i + 1, copy);
                        list_mutated = true;
                    }
                }
                PartListOp::Delete(i) => {
                    if i < self.group.parts.len() {
                        self.group.parts.remove(i);
                        list_mutated = true;
                    }
                }
                PartListOp::MoveUp(i) => {
                    if i > 0 && i < self.group.parts.len() {
                        self.group.parts.swap(i, i - 1);
                        list_mutated = true;
                    }
                }
                PartListOp::MoveDown(i) => {
                    if i + 1 < self.group.parts.len() {
                        self.group.parts.swap(i, i + 1);
                        list_mutated = true;
                    }
                }
            }
        }
        if list_mutated {
            self.edit_epoch = self.edit_epoch.wrapping_add(1);
        }

        if self.group != before {
            self.undo.record(before, &self.group);
            self.dirty = self.group != self.saved;
        }
    }
}

pub struct LpgrEditorState {
    pub lpgr: M3EditableLpgrTag,
    saved: M3EditableLpgrTag,
    pub undo: TagEditUndo<M3EditableLpgrTag>,
    pub dirty: bool,
    edit_epoch: u64,
}

impl LpgrEditorState {
    pub fn from_bytes(data: &[u8]) -> Result<Self> {
        let lpgr = M3EditableLpgrTag::from_bytes(data)?;
        let saved = lpgr.clone();
        Ok(Self {
            lpgr,
            saved,
            undo: TagEditUndo::default(),
            dirty: false,
            edit_epoch: 0,
        })
    }

    pub fn to_bytes(&self) -> Vec<u8> {
        self.lpgr.to_bytes()
    }

    pub fn mark_clean(&mut self) {
        self.saved = self.lpgr.clone();
        self.dirty = false;
    }

    pub fn can_undo(&self) -> bool {
        self.undo.can_undo()
    }

    pub fn can_redo(&self) -> bool {
        self.undo.can_redo()
    }

    pub fn apply_edit(&mut self, edit: impl FnOnce(&mut M3EditableLpgrTag)) {
        let before = self.lpgr.clone();
        edit(&mut self.lpgr);
        if self.lpgr != before {
            self.undo.record(before, &self.lpgr);
            self.dirty = self.lpgr != self.saved;
        }
    }

    pub fn undo(&mut self) -> bool {
        if self.undo.undo(&mut self.lpgr) {
            self.edit_epoch = self.edit_epoch.wrapping_add(1);
            self.dirty = self.lpgr != self.saved;
            true
        } else {
            false
        }
    }

    pub fn redo(&mut self) -> bool {
        if self.undo.redo(&mut self.lpgr) {
            self.edit_epoch = self.edit_epoch.wrapping_add(1);
            self.dirty = self.lpgr != self.saved;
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
        let serialized = self.lpgr.to_bytes();
        let bar = render_editor_bar_with_undo(
            ui,
            read_only,
            self.dirty,
            self.undo.undo_len(),
            self.undo.redo_len(),
            actions,
            || Ok((serialized, format!("Saved lpgr {key}"))),
        );
        if bar.undo {
            self.undo();
        }
        if bar.redo {
            self.redo();
        }

        let before = self.lpgr.clone();
        let epoch = self.edit_epoch;

        section_card(
            ui,
            "Flags & References",
            Some("Sprite visual, particle physics, chained LPGR, and local light"),
            |ui| {
                egui::Grid::new(("lpgr_refs", key.id.0))
                    .num_columns(2)
                    .spacing([14.0, 6.0])
                    .show(ui, |ui| {
                        ui.label("Flags");
                        render_hex_u32_field(ui, &mut self.lpgr.flags, read_only);
                        ui.end_row();

                        render_tag_picker(
                            ui,
                            &format!("lpgr_spri_{}_{epoch}", key.id),
                            "Sprite (spri / .256)",
                            &mut self.lpgr.sprite_tag,
                            &[FourCC(*b"spri"), FourCC(*b".256")],
                            project,
                            catalog,
                            read_only,
                        );
                        ui.end_row();

                        render_tag_picker(
                            ui,
                            &format!("lpgr_phys_{}_{epoch}", key.id),
                            "Physics (phys)",
                            &mut self.lpgr.physics_tag,
                            &[FourCC(*b"phys")],
                            project,
                            catalog,
                            read_only,
                        );
                        ui.end_row();

                        render_tag_picker(
                            ui,
                            &format!("lpgr_next_{}_{epoch}", key.id),
                            "Next Chained LPGR (lpgr)",
                            &mut self.lpgr.next_lpgr_tag,
                            &[FourCC(*b"lpgr")],
                            project,
                            catalog,
                            read_only,
                        );
                        ui.end_row();

                        render_tag_picker(
                            ui,
                            &format!("lpgr_loli_{}_{epoch}", key.id),
                            "Local Light (loli)",
                            &mut self.lpgr.local_light_tag,
                            &[FourCC(*b"loli")],
                            project,
                            catalog,
                            read_only,
                        );
                        ui.end_row();
                    });
            },
        );

        section_card(
            ui,
            "Scale, Count, Radius & Timing (Base ± Delta)",
            Some("Particle emitter distribution, duration, fade envelope, and delay"),
            |ui| {
                ui.add_enabled_ui(!read_only, |ui| {
                    egui::Grid::new(("lpgr_params", key.id.0))
                        .num_columns(4)
                        .spacing([14.0, 6.0])
                        .show(ui, |ui| {
                            ui.label("Scale Base");
                            ui.add(egui::DragValue::new(&mut self.lpgr.scale_base));
                            ui.label("Scale Delta");
                            ui.add(egui::DragValue::new(&mut self.lpgr.scale_delta));
                            ui.end_row();

                            ui.label("Target Count Base");
                            ui.add(egui::DragValue::new(&mut self.lpgr.target_count_base));
                            ui.label("Target Count Delta");
                            ui.add(egui::DragValue::new(&mut self.lpgr.target_count_delta));
                            ui.end_row();

                            ui.label("Initial Radius Base");
                            ui.add(egui::DragValue::new(&mut self.lpgr.initial_radius_base));
                            ui.label("Initial Radius Delta");
                            ui.add(egui::DragValue::new(&mut self.lpgr.initial_radius_delta));
                            ui.end_row();

                            ui.label("Lifespan Base");
                            ui.add(egui::DragValue::new(&mut self.lpgr.lifespan_base));
                            ui.label("Lifespan Delta");
                            ui.add(egui::DragValue::new(&mut self.lpgr.lifespan_delta));
                            ui.end_row();

                            ui.label("Duration Base");
                            ui.add(egui::DragValue::new(&mut self.lpgr.duration_base));
                            ui.label("Duration Delta");
                            ui.add(egui::DragValue::new(&mut self.lpgr.duration_delta));
                            ui.end_row();

                            ui.label("Fade In Base");
                            ui.add(egui::DragValue::new(&mut self.lpgr.fade_in_base));
                            ui.label("Fade In Delta");
                            ui.add(egui::DragValue::new(&mut self.lpgr.fade_in_delta));
                            ui.end_row();

                            ui.label("Fade Out Base");
                            ui.add(egui::DragValue::new(&mut self.lpgr.fade_out_base));
                            ui.label("Fade Out Delta");
                            ui.add(egui::DragValue::new(&mut self.lpgr.fade_out_delta));
                            ui.end_row();

                            ui.label("Delay Base");
                            ui.add(egui::DragValue::new(&mut self.lpgr.delay_base));
                            ui.label("Delay Delta");
                            ui.add(egui::DragValue::new(&mut self.lpgr.delay_delta));
                            ui.end_row();
                        });
                });
            },
        );

        section_card(
            ui,
            "Vertical Motion (Z Axis)",
            Some("Spawn altitude offset, initial vertical velocity, and vertical acceleration"),
            |ui| {
                ui.add_enabled_ui(!read_only, |ui| {
                    egui::Grid::new(("lpgr_z", key.id.0))
                        .num_columns(6)
                        .spacing([12.0, 6.0])
                        .show(ui, |ui| {
                            ui.label("Z Offset");
                            ui.add(egui::DragValue::new(&mut self.lpgr.z_offset));
                            ui.label("Z Velocity");
                            ui.add(egui::DragValue::new(&mut self.lpgr.z_vel));
                            ui.label("Z Accel");
                            ui.add(egui::DragValue::new(&mut self.lpgr.z_accel));
                            ui.end_row();
                        });
                });
            },
        );

        if self.lpgr != before {
            self.undo.record(before, &self.lpgr);
            self.dirty = self.lpgr != self.saved;
        }
    }
}

pub struct SceneryEditorState {
    pub scenery: M3EditableSceneryTag,
    saved: M3EditableSceneryTag,
    pub undo: TagEditUndo<M3EditableSceneryTag>,
    pub dirty: bool,
    edit_epoch: u64,
}

impl SceneryEditorState {
    pub fn from_bytes(data: &[u8]) -> Result<Self> {
        let scenery = M3EditableSceneryTag::from_bytes(data)?;
        let saved = scenery.clone();
        Ok(Self {
            scenery,
            saved,
            undo: TagEditUndo::default(),
            dirty: false,
            edit_epoch: 0,
        })
    }

    pub fn to_bytes(&self) -> Vec<u8> {
        self.scenery.to_bytes()
    }

    pub fn mark_clean(&mut self) {
        self.saved = self.scenery.clone();
        self.dirty = false;
    }

    pub fn can_undo(&self) -> bool {
        self.undo.can_undo()
    }

    pub fn can_redo(&self) -> bool {
        self.undo.can_redo()
    }

    pub fn apply_edit(&mut self, edit: impl FnOnce(&mut M3EditableSceneryTag)) {
        let before = self.scenery.clone();
        edit(&mut self.scenery);
        if self.scenery != before {
            self.undo.record(before, &self.scenery);
            self.dirty = self.scenery != self.saved;
        }
    }

    pub fn undo(&mut self) -> bool {
        if self.undo.undo(&mut self.scenery) {
            self.edit_epoch = self.edit_epoch.wrapping_add(1);
            self.dirty = self.scenery != self.saved;
            true
        } else {
            false
        }
    }

    pub fn redo(&mut self) -> bool {
        if self.undo.redo(&mut self.scenery) {
            self.edit_epoch = self.edit_epoch.wrapping_add(1);
            self.dirty = self.scenery != self.saved;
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
        let serialized = self.scenery.to_bytes();
        let bar = render_editor_bar_with_undo(
            ui,
            read_only,
            self.dirty,
            self.undo.undo_len(),
            self.undo.redo_len(),
            actions,
            || Ok((serialized, format!("Saved scen {key}"))),
        );
        if bar.undo {
            self.undo();
        }
        if bar.redo {
            self.redo();
        }

        let before = self.scenery.clone();
        let epoch = self.edit_epoch;

        section_card(
            ui,
            "Flags & Animation Sequences",
            Some("Passability behavior and intact/destroyed sequence indices (-1 = unset)"),
            |ui| {
                render_flag_bits_u32(ui, &mut self.scenery.flags, SCENERY_FLAG_DEFS, read_only);
                ui.add_space(6.0);
                ui.add_enabled_ui(!read_only, |ui| {
                    egui::Grid::new(("scen_seq", key.id.0))
                        .num_columns(4)
                        .spacing([14.0, 6.0])
                        .show(ui, |ui| {
                            ui.label("Intact Sequence");
                            ui.add(egui::DragValue::new(&mut self.scenery.sequence_index));
                            ui.label("Destroyed Sequence");
                            ui.add(egui::DragValue::new(
                                &mut self.scenery.destroyed_sequence_index,
                            ));
                            ui.end_row();
                        });
                });
            },
        );

        section_card(
            ui,
            "Skeletal Models (3x skmd)",
            Some("Intact, destroyed, and extra scenery models"),
            |ui| {
                egui::Grid::new(("scen_skmd", key.id.0))
                    .num_columns(2)
                    .spacing([14.0, 6.0])
                    .show(ui, |ui| {
                        for (i, skmd) in self.scenery.skmd_tags.iter_mut().enumerate() {
                            render_tag_picker(
                                ui,
                                &format!("scen_skmd_{}_{i}_{epoch}", key.id),
                                SCENERY_SKMD_LABELS[i],
                                skmd,
                                &[FourCC(*b"skmd")],
                                project,
                                catalog,
                                read_only,
                            );
                            ui.end_row();
                        }
                    });
            },
        );

        section_card(
            ui,
            "Object Physics, Projectile & Audio / Collection",
            Some("Collision object, triggered projectile, and sound or collection reference"),
            |ui| {
                egui::Grid::new(("scen_refs", key.id.0))
                    .num_columns(2)
                    .spacing([14.0, 6.0])
                    .show(ui, |ui| {
                        render_tag_picker(
                            ui,
                            &format!("scen_core_{}_{epoch}", key.id),
                            "Sound / Collection Ref (soun / core / .256)",
                            &mut self.scenery.sound_or_core_tag,
                            &[FourCC(*b"soun"), FourCC(*b"core"), FourCC(*b".256")],
                            project,
                            catalog,
                            read_only,
                        );
                        ui.end_row();

                        render_tag_picker(
                            ui,
                            &format!("scen_obje_{}_{epoch}", key.id),
                            "Object Physics (obje)",
                            &mut self.scenery.object_tag,
                            &[FourCC(*b"obje")],
                            project,
                            catalog,
                            read_only,
                        );
                        ui.end_row();

                        render_tag_picker(
                            ui,
                            &format!("scen_proj_{}_{epoch}", key.id),
                            "Projectile (proj)",
                            &mut self.scenery.projectile_tag,
                            &[FourCC(*b"proj")],
                            project,
                            catalog,
                            read_only,
                        );
                        ui.end_row();
                    });
            },
        );

        section_card(
            ui,
            "Projectile Groups (4x prgr)",
            Some("Debris and effects spawned on impact or destruction"),
            |ui| {
                egui::Grid::new(("scen_prgr", key.id.0))
                    .num_columns(2)
                    .spacing([14.0, 6.0])
                    .show(ui, |ui| {
                        for (i, prgr) in self.scenery.prgr_tags.iter_mut().enumerate() {
                            render_tag_picker(
                                ui,
                                &format!("scen_prgr_{}_{i}_{epoch}", key.id),
                                SCENERY_PRGR_LABELS[i],
                                prgr,
                                &[FourCC(*b"prgr")],
                                project,
                                catalog,
                                read_only,
                            );
                            ui.end_row();
                        }
                    });
            },
        );

        if self.scenery != before {
            self.undo.record(before, &self.scenery);
            self.dirty = self.scenery != self.saved;
        }
    }
}
