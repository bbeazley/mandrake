use super::*;

impl BallisticApp {
    pub(super) fn active_mesh_tab_info(&self) -> Option<(TagKey, bool)> {
        let tab = self.active_tab.and_then(|i| self.open_tabs.get(i))?;
        if tab.key.group != FourCC(*b"mesh") {
            return None;
        }
        Some((tab.key, tab.origin.is_read_only()))
    }

    pub(super) fn ensure_mesh_session(&mut self, key: TagKey) -> bool {
        if self.mesh_sessions.contains_key(&key) {
            return true;
        }
        match self.project.resolve_tag(self.catalog.as_ref(), key) {
            Ok((_, _, bytes)) => match MeshEditorSession::from_bytes(&bytes) {
                Ok(session) => {
                    self.mesh_sessions.insert(key, session);
                    true
                }
                Err(e) => {
                    self.error_banner = Some(format!("Failed to parse editable mesh {key}: {e}"));
                    false
                }
            },
            Err(e) => {
                self.error_banner = Some(format!("Failed to resolve mesh {key}: {e}"));
                false
            }
        }
    }

    pub(super) fn ensure_tag_editor(&mut self, key: TagKey) -> bool {
        if self.tag_editors.contains_key(&key) {
            return true;
        }
        if !TagEditorSession::supports_group(key.group) {
            return false;
        }
        match self.project.resolve_tag(self.catalog.as_ref(), key) {
            Ok((_, _, bytes)) => match TagEditorSession::from_bytes(key.group, &bytes) {
                Ok(Some(editor)) => {
                    self.tag_editors.insert(key, editor);
                    true
                }
                Ok(None) => false,
                Err(e) => {
                    self.error_banner = Some(format!("Failed to parse {key} for editing: {e}"));
                    false
                }
            },
            Err(e) => {
                self.error_banner = Some(format!("Failed to resolve {key}: {e}"));
                false
            }
        }
    }

    pub(super) fn process_tag_editor_actions(
        &mut self,
        ctx: &egui::Context,
        key: TagKey,
        actions: Vec<TagEditorAction>,
    ) {
        for action in actions {
            match action {
                TagEditorAction::CopyToPlugin => {
                    self.copy_tag_to_project(ctx, key);
                }
                TagEditorAction::Revert => {
                    self.tag_editors.remove(&key);
                    self.ensure_tag_editor(key);
                    self.status_message = format!("Reverted edits to {key}");
                }
                TagEditorAction::Apply { bytes, status } => {
                    let byte_len = bytes.len();
                    if !self.project.replace_tag_data(key, bytes.clone()) {
                        self.error_banner = Some(
                            "Tag is not in the active plugin. Copy it to the active plugin first."
                                .to_owned(),
                        );
                        continue;
                    }
                    if let Some(editor) = self.tag_editors.get_mut(&key) {
                        editor.mark_clean();
                    }
                    if let Some(tab_idx) = self.open_tabs.iter().position(|t| t.key == key)
                        && let Some(tag) = self.project.get_tag(key)
                    {
                        self.open_tabs[tab_idx].byte_len = byte_len;
                        self.open_tabs[tab_idx].inspection = inspect_tag(key.group, &tag.data);
                    }
                    self.bump_scene_revision();
                    let project = &self.project;
                    let catalog = self.catalog.as_ref();
                    let _ = self.viewport.sync_live_tag_edit(
                        key,
                        &bytes,
                        || project.effective_archive(catalog),
                        self.game_dir.as_deref(),
                    );
                    self.error_banner = None;
                    self.status_message = status;
                    ctx.request_repaint();
                }
                TagEditorAction::GrspPickMask { slot_idx } => {
                    let start = self
                        .project
                        .path
                        .as_deref()
                        .and_then(Path::parent)
                        .map(Path::to_path_buf);
                    self.spawn_picker(ctx, move || PickerRequest::GrspPickMask {
                        grsp_key: key,
                        slot_idx,
                        path: pick_open_image_file(
                            "Select Ground Sprite Density Mask",
                            start.as_deref(),
                        ),
                    });
                }
                TagEditorAction::Txst(tx_act) => match tx_act {
                    TxstUiAction::ImportReplaceLayer {
                        stack_idx,
                        layer_idx,
                    } => {
                        let start = self
                            .project
                            .path
                            .as_deref()
                            .and_then(Path::parent)
                            .map(Path::to_path_buf);
                        self.spawn_picker(ctx, move || PickerRequest::TxstImportLayer {
                            txst_key: key,
                            stack_idx,
                            layer_idx,
                            path: pick_open_image_file(
                                "Import Texture Layer (PNG/JPEG)",
                                start.as_deref(),
                            ),
                        });
                    }
                    TxstUiAction::ExportLayerPng {
                        stack_idx,
                        layer_idx,
                    } => {
                        let start = self
                            .project
                            .path
                            .as_deref()
                            .and_then(Path::parent)
                            .map(Path::to_path_buf);
                        let default_name = format!("{}_{}_{}.png", key.id, stack_idx, layer_idx);
                        self.spawn_picker(ctx, move || PickerRequest::TxstExportLayer {
                            txst_key: key,
                            stack_idx,
                            layer_idx,
                            path: pick_save_file(
                                "Export Texture Layer as PNG",
                                start.as_deref(),
                                &default_name,
                                "PNG Image",
                                "png",
                            ),
                        });
                    }
                    TxstUiAction::SplitRgbaPng {
                        stack_idx,
                        layer_idx,
                    } => {
                        let start = self
                            .project
                            .path
                            .as_deref()
                            .and_then(Path::parent)
                            .map(Path::to_path_buf);
                        let default_name =
                            format!("{}_{}_{}_rgb.png", key.id, stack_idx, layer_idx);
                        self.spawn_picker(ctx, move || PickerRequest::TxstSplitRgba {
                            txst_key: key,
                            stack_idx,
                            layer_idx,
                            rgb_path: pick_save_file(
                                "Save Split RGB PNG (Alpha saved alongside)",
                                start.as_deref(),
                                &default_name,
                                "PNG Image",
                                "png",
                            ),
                        });
                    }
                    TxstUiAction::MergeRgbAlpha {
                        stack_idx,
                        layer_idx,
                    } => {
                        self.modal = Some(ModalDialog::MergeTxstRgbAlpha {
                            txst_key: key,
                            stack_idx,
                            layer_idx,
                            rgb_path: None,
                            alpha_path: None,
                            use_jpeg: true,
                            quality: 85,
                            error: None,
                        });
                    }
                    TxstUiAction::OpenCollapseDetailDialog => {
                        self.open_collapse_detail_modal(Some(key.id));
                    }
                    TxstUiAction::Apply { .. }
                    | TxstUiAction::Revert
                    | TxstUiAction::CopyToPlugin
                    | TxstUiAction::Error(_) => {}
                },
                TagEditorAction::Error(err) => {
                    self.error_banner = Some(err);
                }
            }
        }
    }

    pub(super) fn open_mesh_header_modal(&mut self, mesh_key: TagKey) {
        if self.ensure_mesh_session(mesh_key)
            && let Some(session) = self.mesh_sessions.get(&mesh_key)
        {
            self.modal = Some(ModalDialog::MeshHeader(Box::new(
                MeshHeaderModalState::new(mesh_key, &session.editable),
            )));
        }
    }

    pub(super) fn open_collapse_detail_modal(&mut self, default_terrain: Option<FourCC>) {
        let active_mesh_tags = self.active_mesh_tab_info().and_then(|(key, _)| {
            self.mesh_sessions.get(&key).map(|s| {
                (
                    s.editable.header.terrain_txst,
                    s.editable.header.detail_txst,
                )
            })
        });
        let terrain_id = default_terrain.or_else(|| active_mesh_tags.and_then(|(t, _)| t));
        let detail_id = active_mesh_tags.and_then(|(_, d)| d);
        let output_id = terrain_id
            .map(|id| {
                let mut arr = id.0;
                arr[0] = b'c';
                FourCC(arr).to_string()
            })
            .unwrap_or_else(|| "cdet".to_owned());
        self.modal = Some(ModalDialog::CollapseTerrainDetail {
            terrain_id,
            detail_id,
            output_id,
            output_name: "Collapsed Terrain Detail".to_owned(),
            quality: 85,
            error: None,
        });
    }

    pub(super) fn trigger_modal_image_pick(
        &mut self,
        ctx: &egui::Context,
        target: ImageModalPickTarget,
        title: &'static str,
    ) {
        let start = self
            .project
            .path
            .as_deref()
            .and_then(Path::parent)
            .map(Path::to_path_buf);
        self.spawn_picker(ctx, move || PickerRequest::ModalImage {
            target,
            path: pick_open_image_file(title, start.as_deref()),
        });
    }

    pub(super) fn persist_and_sync_mesh(
        &mut self,
        ctx: &egui::Context,
        key: TagKey,
        scope: MeshSyncScope,
        status: String,
    ) {
        let serialized = match self.mesh_sessions.get(&key) {
            Some(session) => match session.editable.to_bytes() {
                Ok(b) => b,
                Err(e) => {
                    self.error_banner = Some(format!("Failed to serialize mesh {key}: {e}"));
                    return;
                }
            },
            None => return,
        };
        let byte_len = serialized.len();
        if !self.project.replace_tag_data(key, serialized) {
            self.error_banner = Some(
                "Mesh is not in the active plugin. Click 'Copy Mesh to Active Plugin to Edit' first."
                    .to_owned(),
            );
            return;
        }
        if let Some(session) = self.mesh_sessions.get(&key) {
            let project = &self.project;
            let catalog = self.catalog.as_ref();
            self.viewport.sync_editable_mesh(
                scope,
                &session.editable,
                || project.effective_archive(catalog),
                self.game_dir.as_deref(),
            );
            self.viewport
                .mark_active_revision(key, self.catalog_revision);
        }
        if let Some(tab_idx) = self.open_tabs.iter().position(|t| t.key == key)
            && let Some(tag) = self.project.get_tag(key)
        {
            self.open_tabs[tab_idx].byte_len = byte_len;
            self.open_tabs[tab_idx].inspection = inspect_tag(key.group, &tag.data);
        }
        self.error_banner = None;
        self.status_message = status;
        ctx.request_repaint();
    }

    pub(super) fn process_mesh_actions(
        &mut self,
        ctx: &egui::Context,
        key: TagKey,
        actions: Vec<MeshUiAction>,
    ) {
        for action in actions {
            match action {
                MeshUiAction::CopyMeshToPlugin => {
                    self.copy_tag_to_project(ctx, key);
                }
                MeshUiAction::PersistAndSync { scope, status } => {
                    self.persist_and_sync_mesh(ctx, key, scope, status);
                }
                MeshUiAction::LiveSync(scope) => {
                    if let Some(session) = self.mesh_sessions.get(&key) {
                        self.viewport
                            .sync_editable_mesh_live(scope, &session.editable);
                    }
                    ctx.request_repaint();
                }
                MeshUiAction::OpenEditMarkerDialog => {
                    self.open_edit_marker_modal(key);
                }
                MeshUiAction::OpenNewPaletteDialog => {
                    self.open_palette_modal(key, None);
                }
                MeshUiAction::OpenEditPaletteDialog(idx) => {
                    self.open_palette_modal(key, Some(idx));
                }
                MeshUiAction::ImportMapActions => {
                    self.trigger_import_map_actions(ctx, key);
                }
                MeshUiAction::ExportMapActions => {
                    self.trigger_export_map_actions(ctx, key);
                }
                MeshUiAction::StatusMessage(msg) => {
                    self.status_message = msg;
                }
                MeshUiAction::ReadOnlyBlocked => {
                    self.status_message =
                        "Read-only base/patch mesh: click 'Copy Mesh to Active Plugin to Edit' to modify."
                            .to_owned();
                }
            }
        }
    }

    pub(super) fn open_new_mesh_modal(&mut self) {
        self.modal = Some(ModalDialog::NewMesh {
            id_input: "map1".to_owned(),
            name_input: "New Map".to_owned(),
            pixel_width: 504,
            pixel_height: 504,
            error: None,
        });
    }

    pub(super) fn open_edit_marker_modal(&mut self, mesh_key: TagKey) {
        let Some(session) = self.mesh_sessions.get(&mesh_key) else {
            return;
        };
        let mut selected: Vec<usize> = session
            .selected_markers
            .iter()
            .copied()
            .filter(|&i| i < session.editable.mesh.markers.len())
            .collect();
        selected.sort_unstable();
        if selected.is_empty() {
            return;
        }
        let single = selected.len() == 1;
        let first = &session.editable.mesh.markers[selected[0]];
        let first_h = session.editable.marker_height(selected[0]);
        let first_roll = session
            .editable
            .marker_roll(selected[0])
            .unwrap_or(first.roll);
        let x_world = first.x as f32 / 512.0;
        let y_world = first.y as f32 / 512.0;
        let z_world = first.z as f32 / 512.0;
        let elevation_world = f32::from(first_h) / 512.0;
        let ground_y = session.editable.mesh.terrain_height_at(x_world, y_world);

        let flag_bits = [
            MARKER_FLAG_INVISIBLE,
            MARKER_FLAG_STONE,
            MARKER_FLAG_DETONATES_IMMEDIATELY,
            MARKER_FLAG_INVISIBLE_OBSERVER,
            MARKER_FLAG_NETGAME_TARGET,
        ];
        let mut flags = [None; 5];
        for (fi, &bit) in flag_bits.iter().enumerate() {
            let all_on = selected
                .iter()
                .all(|&i| (session.editable.mesh.markers[i].flags & bit) != 0);
            let all_off = selected
                .iter()
                .all(|&i| (session.editable.mesh.markers[i].flags & bit) == 0);
            if all_on {
                flags[fi] = Some(true);
            } else if all_off {
                flags[fi] = Some(false);
            }
        }

        let diff_bucket = if first.difficulty_flags <= 1 {
            0
        } else if first.difficulty_flags <= 3 {
            2
        } else {
            4
        };

        self.modal = Some(ModalDialog::EditMarker {
            mesh_key,
            selected,
            single,
            x_world,
            y_world,
            z_world,
            elevation_world,
            ground_y,
            lock_mode: HeightLockMode::LockElevation,
            apply_z: single,
            apply_elev: false,
            yaw_deg: angle_to_degrees(first.yaw),
            apply_yaw: single,
            pitch_deg: angle_to_degrees(first.pitch),
            apply_pitch: single,
            roll_deg: angle_to_degrees(first_roll),
            apply_roll: single,
            difficulty: diff_bucket,
            apply_difficulty: single,
            flags,
        });
    }

    pub(super) fn open_palette_modal(&mut self, mesh_key: TagKey, edit_index: Option<usize>) {
        let Some(session) = self.mesh_sessions.get(&mesh_key) else {
            return;
        };
        if let Some(idx) = edit_index {
            let Some(entry) = session.editable.mesh.palettes.get(idx) else {
                return;
            };
            let tag_id_input = if u32::from_be_bytes(entry.tag_id.0) == u32::MAX {
                String::new()
            } else {
                entry.tag_id.to_string()
            };
            self.modal = Some(ModalDialog::EditMarkerPalette {
                mesh_key,
                edit_index: Some(idx),
                marker_type: entry.marker_type,
                tag_id_input,
                tag_filter: String::new(),
                team_index: entry.team_index(),
                flags: entry.flags,
                extra_flags: palette_extra_flags(entry),
                error: None,
            });
        } else {
            let default_ty = session
                .palette_type_filter
                .unwrap_or(mandrake_tag::mesh::MarkerPaletteEntry::TYPE_UNIT);
            let default_tag = palette_type_tag_group(default_ty)
                .and_then(|grp| self.first_tag_id_for_group(grp))
                .map(|id| id.to_string())
                .unwrap_or_default();
            self.modal = Some(ModalDialog::EditMarkerPalette {
                mesh_key,
                edit_index: None,
                marker_type: default_ty,
                tag_id_input: default_tag,
                tag_filter: String::new(),
                team_index: 0,
                flags: 0,
                extra_flags: 0,
                error: None,
            });
        }
    }

    pub(super) fn first_tag_id_for_group(&self, group: FourCC) -> Option<FourCC> {
        if let Some(t) = self
            .project
            .tags
            .iter()
            .find(|t| t.header.tag_type == group)
        {
            return Some(t.header.tag_id);
        }
        self.catalog.as_ref().and_then(|c| {
            c.filter_tags("", Some(group), None)
                .first()
                .map(|e| e.key.id)
        })
    }

    pub(super) fn list_tags_for_group(&self, group: FourCC, filter: &str) -> Vec<(FourCC, String)> {
        let needle = filter.trim().to_ascii_lowercase();
        let mut map: HashMap<FourCC, String> = HashMap::new();
        if let Some(cat) = self.catalog.as_ref() {
            for e in cat.filter_tags("", Some(group), None) {
                map.insert(e.key.id, e.name.clone());
            }
        }
        for t in &self.project.tags {
            if t.header.tag_type == group {
                map.insert(t.header.tag_id, t.header.name_as_str().into_owned());
            }
        }
        let mut out: Vec<(FourCC, String)> = map
            .into_iter()
            .filter(|(id, name)| {
                needle.is_empty()
                    || id.as_str().to_ascii_lowercase().contains(&needle)
                    || name.to_ascii_lowercase().contains(&needle)
            })
            .collect();
        out.sort_by(|a, b| {
            a.1.to_ascii_lowercase()
                .cmp(&b.1.to_ascii_lowercase())
                .then_with(|| a.0.0.cmp(&b.0.0))
        });
        out
    }

    pub(super) fn trigger_import_map_actions(&mut self, ctx: &egui::Context, mesh_key: TagKey) {
        let start = self
            .project
            .path
            .as_deref()
            .and_then(Path::parent)
            .map(Path::to_path_buf)
            .or_else(|| self.game_dir.clone());
        self.spawn_picker(ctx, move || {
            let picked = pick_open_file(
                "Import Map Actions Script",
                start.as_deref(),
                "Map Actions Script",
                "txt",
            );
            PickerRequest::ImportMapActions {
                mesh_key,
                path: picked,
            }
        });
    }

    pub(super) fn trigger_export_map_actions(&mut self, ctx: &egui::Context, mesh_key: TagKey) {
        let start = self
            .project
            .path
            .as_deref()
            .and_then(Path::parent)
            .map(Path::to_path_buf)
            .or_else(|| self.game_dir.clone());
        let default_name = format!("{}_map_actions.txt", mesh_key.id);
        self.spawn_picker(ctx, move || {
            let picked = pick_save_file(
                "Export Map Actions Script",
                start.as_deref(),
                &default_name,
                "Map Actions Script",
                "txt",
            );
            PickerRequest::ExportMapActions {
                mesh_key,
                path: picked,
            }
        });
    }

    pub(super) fn handle_shortcuts(&mut self, ctx: &egui::Context) {
        if ctx.input(|i| i.viewport().close_requested()) && !self.allow_close && self.project.dirty
        {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            self.modal = Some(ModalDialog::UnsavedChanges {
                pending: PendingAction::Quit,
            });
            return;
        }

        if self.modal.is_some() {
            return;
        }

        let new_sc = KeyboardShortcut::new(Modifiers::COMMAND, Key::N);
        let open_sc = KeyboardShortcut::new(Modifiers::COMMAND, Key::O);
        let save_sc = KeyboardShortcut::new(Modifiers::COMMAND, Key::S);
        let save_as_sc = KeyboardShortcut::new(Modifiers::COMMAND | Modifiers::SHIFT, Key::S);
        let find_sc = KeyboardShortcut::new(Modifiers::COMMAND, Key::F);
        let quit_sc = KeyboardShortcut::new(Modifiers::COMMAND, Key::Q);
        let reload_sc = KeyboardShortcut::new(Modifiers::COMMAND, Key::R);

        let (do_new, do_open, do_save, do_save_as, do_find, do_quit, do_reload) =
            ctx.input_mut(|i| {
                let save_as = i.consume_shortcut(&save_as_sc);
                let save = !save_as && i.consume_shortcut(&save_sc);
                (
                    i.consume_shortcut(&new_sc),
                    i.consume_shortcut(&open_sc),
                    save,
                    save_as,
                    i.consume_shortcut(&find_sc),
                    i.consume_shortcut(&quit_sc),
                    i.consume_shortcut(&reload_sc),
                )
            });

        if do_new {
            self.request_guarded_action(PendingAction::NewPlugin, ctx);
            return;
        } else if do_open {
            self.request_guarded_action(PendingAction::OpenPlugin, ctx);
            return;
        } else if do_save {
            self.trigger_save(ctx, None);
            return;
        } else if do_save_as {
            self.trigger_save_as(ctx, None);
            return;
        } else if do_find {
            self.focus_search = true;
            return;
        } else if do_quit {
            self.request_guarded_action(PendingAction::Quit, ctx);
            return;
        } else if do_reload {
            self.reload_catalog(ctx);
            return;
        }

        if let Some((mesh_key, _)) = self.active_mesh_tab_info()
            && ctx.input(|i| i.key_pressed(Key::Escape))
            && let Some(session) = self.mesh_sessions.get_mut(&mesh_key)
            && session.map_actions_ui.pending_point_pick.is_some()
        {
            session.map_actions_ui.pending_point_pick = None;
            self.status_message = "Cancelled map coordinate pick".to_owned();
            return;
        }

        if ctx.egui_wants_keyboard_input() {
            return;
        }

        let Some((mesh_key, is_read_only)) = self.active_mesh_tab_info() else {
            return;
        };
        if !self.mesh_sessions.contains_key(&mesh_key) {
            return;
        }

        let undo_sc = KeyboardShortcut::new(Modifiers::COMMAND, Key::Z);
        let redo_sc = KeyboardShortcut::new(Modifiers::COMMAND, Key::Y);
        let redo_shift_sc = KeyboardShortcut::new(Modifiers::COMMAND | Modifiers::SHIFT, Key::Z);

        let (
            do_undo,
            do_redo,
            do_cycle_tool,
            brush_dec,
            brush_inc,
            soft_dec,
            soft_inc,
            do_f1,
            do_f2,
            do_f3,
            do_f5,
            do_delete,
        ) = ctx.input_mut(|i| {
            let redo = i.consume_shortcut(&redo_shift_sc) || i.consume_shortcut(&redo_sc);
            let undo = !redo && i.consume_shortcut(&undo_sc);
            let no_cmd = !i.modifiers.command && !i.modifiers.ctrl && !i.modifiers.alt;
            (
                undo,
                redo,
                no_cmd && i.key_pressed(Key::T),
                no_cmd && i.key_pressed(Key::Comma),
                no_cmd && i.key_pressed(Key::Period),
                no_cmd && i.key_pressed(Key::OpenBracket),
                no_cmd && i.key_pressed(Key::CloseBracket),
                i.key_pressed(Key::F1),
                i.key_pressed(Key::F2),
                i.key_pressed(Key::F3),
                i.key_pressed(Key::F5),
                no_cmd && (i.key_pressed(Key::Delete) || i.key_pressed(Key::Backspace)),
            )
        });

        let mut actions = Vec::new();
        if let Some(session) = self.mesh_sessions.get_mut(&mesh_key) {
            if do_cycle_tool {
                session.cycle_tool();
                self.status_message = format!("Active tool: {}", session.tool.label());
            }
            if brush_dec {
                session.brush.adjust_radius(-0.5);
                self.status_message = format!("Brush width: {:.1}", session.brush.radius);
            }
            if brush_inc {
                session.brush.adjust_radius(0.5);
                self.status_message = format!("Brush width: {:.1}", session.brush.radius);
            }
            if soft_dec {
                session.brush.adjust_softness(-0.1);
                self.status_message =
                    format!("Brush softness: {:.0}%", session.brush.softness * 100.0);
            }
            if soft_inc {
                session.brush.adjust_softness(0.1);
                self.status_message =
                    format!("Brush softness: {:.0}%", session.brush.softness * 100.0);
            }
            if !is_read_only {
                if do_undo {
                    session.run_undo(&mut actions);
                } else if do_redo {
                    session.run_redo(&mut actions);
                } else if do_f1 {
                    session.run_f1_render_eq_physical(&mut actions);
                } else if do_f2 {
                    session.run_f2_physical_eq_render(&mut actions);
                } else if do_f3 {
                    session.run_f3_auto_media_terrain(&mut actions);
                } else if do_f5 {
                    session.run_f5_raise_edges(&mut actions);
                } else if do_delete && !session.selected_markers.is_empty() {
                    session.run_delete_selected_markers(&mut actions);
                }
            } else if do_undo || do_redo || do_f1 || do_f2 || do_f3 || do_f5 || do_delete {
                actions.push(MeshUiAction::ReadOnlyBlocked);
            }
        }
        if !actions.is_empty() {
            self.process_mesh_actions(ctx, mesh_key, actions);
        }
    }
}
