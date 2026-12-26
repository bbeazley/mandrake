use std::ops::{Deref, DerefMut};

use anyhow::Result;
use egui::{Color32, RichText, Vec2};
use mandrake_common::FourCC;
use mandrake_tag::m3::{M3EditableMonsterAttack, M3EditableMonsterTag};
use mandrake_tag::unit::{MONSTER_FLAG_FLYING, MONSTER_FLAG_SPEED_DECIDES_IMPASSABLE};

use super::EditableTagBuffer;
use super::widgets::{
    draw_color_swatch, render_flag_bits, render_hex_flag_field, section_card, status_pill,
    warn_banner,
};
use crate::catalog::{TagCatalog, TagKey};
use crate::mesh_header_editor::render_tag_picker;
use crate::overlays::TERRAIN_TYPES;
use crate::project::PluginProject;
use crate::tag_editors::{TagEditorAction, impl_buffered_editor_deref};
use crate::theme::BallisticPalette;

const MONSTER_FLAG_DEFS: &[(u32, &str)] = &[
    (MONSTER_FLAG_FLYING, "Flying"),
    (
        MONSTER_FLAG_SPEED_DECIDES_IMPASSABLE,
        "Terrain Speed Decides Impassable",
    ),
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

pub struct MonsterEditorState {
    pub buf: EditableTagBuffer<M3EditableMonsterTag>,
}

impl_buffered_editor_deref!(MonsterEditorState => M3EditableMonsterTag);

impl MonsterEditorState {
    pub fn from_bytes(data: &[u8]) -> Result<Self> {
        Ok(Self {
            buf: EditableTagBuffer::new(M3EditableMonsterTag::from_bytes(data)?),
        })
    }

    pub fn to_bytes(&self) -> Vec<u8> {
        self.buf.value.to_bytes()
    }

    pub fn to_bytes_result(&self) -> Result<Vec<u8>> {
        Ok(self.to_bytes())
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
        self.buf.render_bar(ui, read_only, actions, |monster| {
            Ok((monster.to_bytes(), format!("Saved mons {key}")))
        });

        let before = self.buf.value.clone();
        let epoch = self.buf.edit_epoch;
        let palette = BallisticPalette::for_ui(ui);

        if self.buf.value.skmd_tag.is_none() {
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
                render_flag_bits(ui, &mut self.buf.value.flags, MONSTER_FLAG_DEFS, read_only);
                ui.add_space(8.0);
                ui.add_enabled_ui(!read_only, |ui| {
                    egui::Grid::new(("mons_stats", key.id.0))
                        .num_columns(4)
                        .spacing([14.0, 6.0])
                        .show(ui, |ui| {
                            ui.label("Sight Range");
                            ui.add(egui::DragValue::new(&mut self.buf.value.sight_range));
                            ui.label("Movement Speed");
                            ui.add(egui::DragValue::new(&mut self.buf.value.movement_speed));
                            ui.end_row();

                            ui.label("Turn Rate");
                            ui.add(egui::DragValue::new(&mut self.buf.value.turn_rate));
                            ui.label("Left-Handed Fraction");
                            ui.add(egui::DragValue::new(
                                &mut self.buf.value.left_handed_fraction,
                            ));
                            ui.end_row();

                            ui.label("Radius");
                            ui.add(egui::DragValue::new(&mut self.buf.value.radius));
                            ui.label("Height");
                            ui.add(egui::DragValue::new(&mut self.buf.value.height));
                            ui.end_row();

                            ui.label("Monster Class");
                            ui.add(egui::DragValue::new(&mut self.buf.value.monster_class));
                            ui.label("Carry Class");
                            ui.add(egui::DragValue::new(&mut self.buf.value.carry_class));
                            ui.end_row();

                            ui.label("Ammo Min / Delta");
                            ui.horizontal(|ui| {
                                ui.add(egui::DragValue::new(&mut self.buf.value.ammo_min));
                                ui.label("±");
                                ui.add(egui::DragValue::new(&mut self.buf.value.ammo_delta));
                            });
                            ui.label("Max Ammo");
                            ui.add(egui::DragValue::new(&mut self.buf.value.max_ammo));
                            ui.end_row();

                            ui.label("Max Mana");
                            ui.add(egui::DragValue::new(&mut self.buf.value.max_mana));
                            ui.label("Mana Regen");
                            ui.add(egui::DragValue::new(&mut self.buf.value.mana_regen));
                            ui.end_row();

                            ui.label("Explode Threshold");
                            ui.add(egui::DragValue::new(&mut self.buf.value.explode_threshold));
                            ui.label("Flinch Threshold");
                            ui.add(egui::DragValue::new(&mut self.buf.value.flinch_threshold));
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
                            &mut self.buf.value.skmd_tag,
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
                            &mut self.buf.value.object_tag,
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
                            &mut self.buf.value.lpgr_tag,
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
                            &mut self.buf.value.proj_ammo,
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
                            &mut self.buf.value.ammo_icon_tag,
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
                            &mut self.buf.value.prgr_exploding,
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
                            &mut self.buf.value.prgr_dying,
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
                            &mut self.buf.value.prgr_melee_death,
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
                                for (i, stli) in self.buf.value.stli_refs.iter_mut().enumerate() {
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
                                for (i, prgr) in
                                    self.buf.value.extra_prgr_refs.iter_mut().enumerate()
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
                    .buf
                    .value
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
                                for (i, snd) in self.buf.value.sound_tags.iter_mut().enumerate() {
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
            .buf
            .value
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
                            let speed = self.buf.value.terrain_speed_factors[i];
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
                                egui::DragValue::new(&mut self.buf.value.terrain_costs[i]),
                            );
                            ui.add_enabled(
                                !read_only,
                                egui::DragValue::new(&mut self.buf.value.terrain_speed_factors[i]),
                            );

                            let updated_speed = self.buf.value.terrain_speed_factors[i];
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

        let active_attacks = self.buf.value.clamped_attack_count();
        section_card(
            ui,
            "Attacks (up to 4)",
            Some(&format!("{active_attacks} active")),
            |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.label("Active Attack Count");
                    ui.add_enabled(
                        !read_only,
                        egui::DragValue::new(&mut self.buf.value.attack_count)
                            .range(0..=M3EditableMonsterTag::MAX_ATTACKS as i16),
                    );
                });
                ui.add_space(6.0);

                let active_count = self.buf.value.clamped_attack_count();
                for (i, atk) in self.buf.value.attacks.iter_mut().enumerate() {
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
                                        self.buf.value.anim_states.iter_mut().enumerate()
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

        self.buf.record_with_ui(ui.ctx(), before);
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
                render_hex_flag_field(ui, &mut atk.flags, read_only);
                ui.label("Extra Flags");
                render_hex_flag_field(ui, &mut atk.flags_3c, read_only);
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
