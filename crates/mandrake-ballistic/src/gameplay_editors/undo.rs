use std::collections::VecDeque;

use anyhow::Result;

use crate::tag_editors::{TagEditorAction, render_editor_bar_with_undo};

pub fn active_continuous_widget_id(ctx: &egui::Context) -> Option<egui::Id> {
    ctx.dragged_id().or_else(|| {
        if ctx.egui_wants_keyboard_input() {
            ctx.memory(|m| m.focused())
        } else {
            None
        }
    })
}

#[derive(Clone, Debug)]
pub struct TagEditUndo<T> {
    undo_stack: VecDeque<T>,
    redo_stack: VecDeque<T>,
    max_entries: usize,
    active_gesture: Option<egui::Id>,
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
            active_gesture: None,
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

    pub fn end_gesture(&mut self) {
        self.active_gesture = None;
    }

    pub fn clear(&mut self) {
        self.undo_stack.clear();
        self.redo_stack.clear();
        self.active_gesture = None;
    }
}

impl<T: Clone + PartialEq> TagEditUndo<T> {
    pub fn record(&mut self, before: T, after: &T) {
        self.active_gesture = None;
        if before == *after {
            return;
        }
        if self.undo_stack.len() >= self.max_entries {
            self.undo_stack.pop_front();
        }
        self.undo_stack.push_back(before);
        self.redo_stack.clear();
    }

    pub fn record_unchanged_with_ui(&mut self, ctx: &egui::Context, current: &T) {
        let continuous_id = active_continuous_widget_id(ctx);
        if self.active_gesture.is_some() && self.active_gesture != continuous_id {
            self.active_gesture = None;
            if self.undo_stack.back() == Some(current) {
                self.undo_stack.pop_back();
            }
        }
    }

    pub fn record_with_ui(&mut self, ctx: &egui::Context, before: T, after: &T) {
        let continuous_id = active_continuous_widget_id(ctx);
        if before == *after {
            self.record_unchanged_with_ui(ctx, after);
            return;
        }

        if let Some(id) = continuous_id {
            if self.active_gesture == Some(id) && !self.undo_stack.is_empty() {
                self.redo_stack.clear();
                return;
            }
            if self.active_gesture.is_some() && self.undo_stack.back() == Some(&before) {
                self.undo_stack.pop_back();
            }
            self.record(before, after);
            self.active_gesture = Some(id);
            return;
        }

        let stopped_same =
            self.active_gesture.is_some() && ctx.drag_stopped_id() == self.active_gesture;
        if stopped_same && !self.undo_stack.is_empty() {
            self.active_gesture = None;
            self.redo_stack.clear();
            if self.undo_stack.back() == Some(after) {
                self.undo_stack.pop_back();
            }
            return;
        }

        if self.active_gesture.is_some() {
            self.active_gesture = None;
            if self.undo_stack.back() == Some(&before) {
                self.undo_stack.pop_back();
            }
        }
        self.record(before, after);
    }

    pub fn undo(&mut self, current: &mut T) -> bool {
        self.active_gesture = None;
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
        self.active_gesture = None;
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

#[derive(Clone, Debug)]
pub struct EditableTagBuffer<T> {
    pub value: T,
    saved: T,
    pub undo: TagEditUndo<T>,
    pub dirty: bool,
    pub edit_epoch: u64,
}

impl<T: Clone> EditableTagBuffer<T> {
    pub fn new(value: T) -> Self {
        let saved = value.clone();
        Self {
            value,
            saved,
            undo: TagEditUndo::default(),
            dirty: false,
            edit_epoch: 0,
        }
    }

    pub fn mark_clean(&mut self) {
        self.saved = self.value.clone();
        self.dirty = false;
        self.undo.end_gesture();
    }
}

impl<T> EditableTagBuffer<T> {
    pub fn can_undo(&self) -> bool {
        self.undo.can_undo()
    }

    pub fn can_redo(&self) -> bool {
        self.undo.can_redo()
    }

    pub fn undo_len(&self) -> usize {
        self.undo.undo_len()
    }

    pub fn redo_len(&self) -> usize {
        self.undo.redo_len()
    }
}

impl<T: Clone + PartialEq> EditableTagBuffer<T> {
    pub fn apply_edit(&mut self, edit: impl FnOnce(&mut T)) {
        let before = self.value.clone();
        edit(&mut self.value);
        if self.value != before {
            self.undo.record(before, &self.value);
            self.dirty = self.value != self.saved;
        }
    }

    pub fn undo(&mut self) -> bool {
        if self.undo.undo(&mut self.value) {
            self.edit_epoch = self.edit_epoch.wrapping_add(1);
            self.dirty = self.value != self.saved;
            true
        } else {
            false
        }
    }

    pub fn redo(&mut self) -> bool {
        if self.undo.redo(&mut self.value) {
            self.edit_epoch = self.edit_epoch.wrapping_add(1);
            self.dirty = self.value != self.saved;
            true
        } else {
            false
        }
    }

    pub fn record_discrete(&mut self, before: T) {
        self.undo.record(before, &self.value);
        self.dirty = self.value != self.saved;
    }

    pub fn record_with_ui(&mut self, ctx: &egui::Context, before: T) {
        self.undo.record_with_ui(ctx, before, &self.value);
        self.dirty = self.value != self.saved;
    }

    pub fn record_unchanged_with_ui(&mut self, ctx: &egui::Context) {
        self.undo.record_unchanged_with_ui(ctx, &self.value);
        self.dirty = self.value != self.saved;
    }

    pub(crate) fn render_bar(
        &mut self,
        ui: &mut egui::Ui,
        read_only: bool,
        actions: &mut Vec<TagEditorAction>,
        on_apply: impl FnOnce(&T) -> Result<(Vec<u8>, String)>,
    ) -> bool {
        let bar = render_editor_bar_with_undo(
            ui,
            read_only,
            self.dirty,
            self.undo.undo_len(),
            self.undo.redo_len(),
            actions,
        );
        if bar.apply_clicked {
            match on_apply(&self.value) {
                Ok((bytes, status)) => actions.push(TagEditorAction::Apply { bytes, status }),
                Err(e) => actions.push(TagEditorAction::Error(format!("{e}"))),
            }
        }
        let mut history_changed = false;
        if bar.undo {
            history_changed |= self.undo();
        }
        if bar.redo {
            history_changed |= self.redo();
        }
        history_changed
    }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use super::*;

    #[test]
    fn editable_tag_buffer_undo_redo_mark_clean_and_lazy_apply() {
        let mut buf = EditableTagBuffer::new(10i32);
        assert!(!buf.dirty);
        assert!(!buf.can_undo());
        assert!(!buf.can_redo());
        assert_eq!(buf.edit_epoch, 0);

        buf.apply_edit(|v| *v = 42);
        assert!(buf.dirty);
        assert!(buf.can_undo());
        assert_eq!(buf.value, 42);

        let ctx = egui::Context::default();
        let serialized_calls = Cell::new(0usize);
        let mut actions = Vec::new();
        let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
            buf.render_bar(ui, false, &mut actions, |v| {
                serialized_calls.set(serialized_calls.get() + 1);
                Ok((v.to_be_bytes().to_vec(), "saved".to_owned()))
            });
        });
        out.textures_delta.clear();
        assert_eq!(
            serialized_calls.get(),
            0,
            "serializer must not run when Apply is not clicked"
        );
        assert!(actions.is_empty());

        assert!(buf.undo());
        assert_eq!(buf.value, 10);
        assert!(!buf.dirty);
        assert_eq!(buf.edit_epoch, 1);

        assert!(buf.redo());
        assert_eq!(buf.value, 42);
        assert!(buf.dirty);
        assert_eq!(buf.edit_epoch, 2);

        buf.mark_clean();
        assert!(!buf.dirty);
    }
}
