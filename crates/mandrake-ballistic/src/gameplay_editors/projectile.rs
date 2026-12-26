use std::ops::{Deref, DerefMut};

use anyhow::Result;
use mandrake_common::FourCC;
use mandrake_tag::m3::{M3EditableDamage, M3EditableProjectileTag};
use mandrake_tag::projectile::{
    DAMAGE_FLAG_AREA, DAMAGE_FLAG_DELAYED_EXPLOSION, DAMAGE_FLAG_PROJECTILE,
    PROJECTILE_FLAG_DETONATES_AT_CREATION, PROJECTILE_FLAG_DETONATES_WITHOUT_TARGET,
};

use super::widgets::{damage_type_label, render_flag_bits, section_card};
use super::{DAMAGE_TYPE_OPTIONS, EditableTagBuffer};
use crate::catalog::{TagCatalog, TagKey};
use crate::mesh_header_editor::render_tag_picker;
use crate::project::PluginProject;
use crate::tag_editors::{TagEditorAction, impl_buffered_editor_deref};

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

const PROJECTILE_SOUND_LABELS: [&str; M3EditableProjectileTag::SOUND_COUNT] = [
    "Flight Sound (soun)",
    "Rebound Sound (soun)",
    "Extra Sound (soun)",
];

pub struct ProjectileEditorState {
    pub buf: EditableTagBuffer<M3EditableProjectileTag>,
}

impl_buffered_editor_deref!(ProjectileEditorState => M3EditableProjectileTag);

impl ProjectileEditorState {
    pub fn from_bytes(data: &[u8]) -> Result<Self> {
        Ok(Self {
            buf: EditableTagBuffer::new(M3EditableProjectileTag::from_bytes(data)?),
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
        self.buf.render_bar(ui, read_only, actions, |projectile| {
            Ok((projectile.to_bytes(), format!("Saved proj {key}")))
        });

        let before = self.buf.value.clone();
        let epoch = self.buf.edit_epoch;

        section_card(
            ui,
            "Flags, Classification & Sequences",
            Some("Behavior flags, class IDs, scale, and visual sequence slots"),
            |ui| {
                render_flag_bits(
                    ui,
                    &mut self.buf.value.flags,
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
                            ui.add(egui::DragValue::new(&mut self.buf.value.class));
                            ui.label("Carry Class");
                            ui.add(egui::DragValue::new(&mut self.buf.value.carry_class));
                            ui.end_row();

                            ui.label("Media Group");
                            ui.add(egui::DragValue::new(&mut self.buf.value.media_group_type));
                            ui.label("Group / Extra Scale");
                            ui.horizontal(|ui| {
                                ui.add(egui::DragValue::new(&mut self.buf.value.group_scale));
                                ui.label("/");
                                ui.add(egui::DragValue::new(&mut self.buf.value.extra_scale));
                            });
                            ui.end_row();

                            ui.label("Sequences (0/1/2)");
                            ui.horizontal(|ui| {
                                for seq in &mut self.buf.value.sequences {
                                    ui.add(egui::DragValue::new(seq));
                                }
                            });
                            ui.label("Anim Speed ± Δ");
                            ui.horizontal(|ui| {
                                ui.add(egui::DragValue::new(&mut self.buf.value.anim_speed));
                                ui.label("±");
                                ui.add(egui::DragValue::new(&mut self.buf.value.anim_speed_delta));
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
                                ui.add(egui::DragValue::new(&mut self.buf.value.speed));
                                ui.label("±");
                                ui.add(egui::DragValue::new(&mut self.buf.value.speed_delta));
                            });
                            ui.label("Velocity Error");
                            ui.add(egui::DragValue::new(&mut self.buf.value.velocity_error));
                            ui.end_row();

                            ui.label("Lifespan ± Δ");
                            ui.horizontal(|ui| {
                                ui.add(egui::DragValue::new(&mut self.buf.value.lifespan));
                                ui.label("±");
                                ui.add(egui::DragValue::new(&mut self.buf.value.lifespan_delta));
                            });
                            ui.label("Delay ± Δ");
                            ui.horizontal(|ui| {
                                ui.add(egui::DragValue::new(&mut self.buf.value.delay));
                                ui.label("±");
                                ui.add(egui::DragValue::new(&mut self.buf.value.delay_delta));
                            });
                            ui.end_row();

                            ui.label("Homing Turn Rate");
                            ui.add(egui::DragValue::new(&mut self.buf.value.turn_rate));
                            ui.label("Contrail Ticks / #");
                            ui.horizontal(|ui| {
                                ui.add(egui::DragValue::new(&mut self.buf.value.contrail_ticks));
                                ui.label("/");
                                ui.add(egui::DragValue::new(&mut self.buf.value.contrail_count));
                            });
                            ui.end_row();

                            ui.label("Contrail Fraction");
                            ui.add(egui::DragValue::new(&mut self.buf.value.contrail_fraction));
                            ui.label("Target / Step");
                            ui.horizontal(|ui| {
                                ui.add(egui::DragValue::new(
                                    &mut self.buf.value.contrail_fraction_target,
                                ));
                                ui.label("/");
                                ui.add(egui::DragValue::new(
                                    &mut self.buf.value.contrail_fraction_step,
                                ));
                            });
                            ui.end_row();

                            ui.label("Impact / Coll.");
                            ui.horizontal(|ui| {
                                ui.add(egui::DragValue::new(&mut self.buf.value.impact_chance));
                                ui.label("/");
                                ui.add(egui::DragValue::new(&mut self.buf.value.collision_chance));
                            });
                            ui.label("Media Chance");
                            ui.add(egui::DragValue::new(&mut self.buf.value.media_chance));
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
                render_damage_definition_editor(ui, key, &mut self.buf.value.damage, read_only);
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
                            &mut self.buf.value.visual_tag,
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
                            &mut self.buf.value.object_tag,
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
                            &mut self.buf.value.detonation_group,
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
                            &mut self.buf.value.contrail_tag,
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
                            &mut self.buf.value.lightning_tag,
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
                            &mut self.buf.value.secondary_projectile,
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
                            &mut self.buf.value.secondary_group,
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
                            &mut self.buf.value.prgr_7c,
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
                            &mut self.buf.value.lpgr_tag,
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
                            &mut self.buf.value.txst_64,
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
                            &mut self.buf.value.texture_stack,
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
                            &mut self.buf.value.artifact_tag,
                            &[FourCC(*b"arti")],
                            project,
                            catalog,
                            read_only,
                        );
                        ui.end_row();

                        for (i, snd) in self.buf.value.sounds.iter_mut().enumerate() {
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

        self.buf.record_with_ui(ui.ctx(), before);
    }
}

fn render_damage_definition_editor(
    ui: &mut egui::Ui,
    key: TagKey,
    dmg: &mut M3EditableDamage,
    read_only: bool,
) {
    render_flag_bits(ui, &mut dmg.flags, DAMAGE_FLAG_DEFS, read_only);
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
