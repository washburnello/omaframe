//! Layer stack operations: add, delete, rename, reorder, visibility, undo/redo
//! and the layers-panel scroll and rename state.

use std::time::Instant;

use super::*;

/// How long a layer-delete arm stays live (the x stays lit awaiting
/// its confirm click) before reverting on its own.
pub const DELETE_ARM_TIMEOUT_MS: u128 = 3000;

impl App {
    /// Toggle onion skinning. View-only: it never touches the document, an
    /// export, the clipboard, flatten or a pick. Persisted as `onion_skin` in
    /// the options file, so the Settings row and this button share one state.
    pub fn toggle_onion(&mut self) {
        self.options.onion_skin = !self.options.onion_skin;
        if !cfg!(test) {
            self.options.save();
        }
        self.set_status(if self.options.onion_skin {
            "onion skin on · other layers dimmed"
        } else {
            "onion skin off"
        });
    }

    pub fn set_active_layer(&mut self, idx: usize) {
        // Entities carry their own layer, so the selection survives a paint
        // target change.
        self.doc.set_active(idx);
    }

    pub fn toggle_layer_visible(&mut self, idx: usize) {
        let (name, visible) = match self.doc.layers.get_mut(idx) {
            Some(nl) => {
                nl.visible = !nl.visible;
                (nl.name.clone(), nl.visible)
            }
            None => return,
        };
        self.set_status(format!(
            "layer {} {}",
            name,
            if visible { "shown" } else { "hidden" }
        ));
        // Visibility changes what picking sees, without an undo entry.
        self.history.touch();
    }

    /// True for the bottom layer (index 0, the `Background`): it can
    /// neither be renamed nor deleted, so the stack never empties and
    /// the base paint surface always exists.
    pub fn is_protected_layer(&self, idx: usize) -> bool {
        idx == 0
    }

    /// Add a layer on top (`Layer N`, smallest unused N), visible, and
    /// make it active. One undo entry.
    pub fn add_layer(&mut self) {
        let mut n = 1u32;
        let name = loop {
            let cand = format!("Layer {n}");
            if !self.doc.layers.iter().any(|l| l.name == cand) {
                break cand;
            }
            n += 1;
        };
        let before = (self.doc.layers.clone(), self.doc.active());
        self.doc.layers.push(omaframe::model::NamedLayer::new(name.clone()));
        self.doc.set_active(self.doc.layers.len() - 1);
        // The selection belongs to the layer it was made on.
        self.clear_selection_state();
        self.pending_delete_layer = None;
        self.pending_delete_at = None;
        self.history.commit_structure(&mut self.doc, before.0, before.1, Sel::None);
        self.dirty = true;
        self.set_status(format!("layer added: {name}"));
    }

    /// Move the active layer one step in the stack. `dir > 0` moves it up
    /// (drawn later); `dir < 0` down. The protected bottom layer never moves
    /// and nothing swaps past it. One undo entry; false when it is a no-op.
    pub fn move_active_layer(&mut self, dir: i32) -> bool {
        if dir == 0 || self.doc.layers.len() < 2 {
            return false;
        }
        let idx = self.doc.active();
        if self.is_protected_layer(idx) {
            return false;
        }
        let target = if dir > 0 {
            idx.checked_add(1).filter(|t| *t < self.doc.layers.len())
        } else {
            idx.checked_sub(1).filter(|t| *t >= 1)
        };
        let Some(target) = target else {
            return false;
        };
        let before = (self.doc.layers.clone(), self.doc.active());
        let nodes_before = self.doc.nodes.clone();
        self.doc.layers.swap(idx, target);
        self.doc.set_active(target);
        for w in &mut self.doc.nodes {
            if w.layer == idx {
                w.layer = target;
            } else if w.layer == target {
                w.layer = idx;
            }
        }
        if self.pending_delete_layer == Some(idx) {
            self.pending_delete_layer = Some(target);
        }
        self.history.commit_structure_full(
            &mut self.doc,
            before.0,
            before.1,
            Sel::None,
            Some(nodes_before),
        );
        self.dirty = true;
        self.set_status(format!(
            "layer moved {}",
            if dir > 0 { "up" } else { "down" }
        ));
        true
    }

    /// Click the red x on a layer row: first click arms, second click on
    /// the same row deletes. Returns true when a delete happened. A stale
    /// arm (older than [`DELETE_ARM_TIMEOUT_MS`]) counts as a fresh
    /// first click. The bottom layer is protected; deleting a sole layer
    /// is refused. Active falls back to the topmost layer. One undo entry.
    pub fn arm_or_delete_layer(&mut self, idx: usize) -> bool {
        if idx >= self.doc.layers.len() || self.is_protected_layer(idx) {
            self.pending_delete_layer = None;
            self.pending_delete_at = None;
            return false;
        }
        // Stale arm? Re-arm from scratch (the lit x already reverted).
        if self.pending_delete_layer == Some(idx)
            && self
                .pending_delete_at
                .is_some_and(|t| t.elapsed().as_millis() < DELETE_ARM_TIMEOUT_MS)
        {
            self.pending_delete_layer = None;
            self.pending_delete_at = None;
            let before = (self.doc.layers.clone(), self.doc.active());
            let nodes_before = self.doc.nodes.clone();
            self.doc.layers.remove(idx);
            if self.doc.layers.is_empty() {
                // Unreachable (index 0 is protected, so len >= 1 always has
                // a survivor) — restore rather than break the invariant.
                self.doc.layers = before.0;
                return false;
            }
            // Widgets live on their layer: drop that layer's objects (and
            // their descendants), then shift the indices above it.
            let dropped: Vec<u32> = self
                .doc
                .nodes
                .iter()
                .filter(|w| w.layer == idx)
                .map(|w| w.id)
                .collect();
            let mut remove = std::collections::HashSet::new();
            for id in dropped {
                for member in self.doc.node_family(id) {
                    remove.insert(member);
                }
            }
            self.doc.nodes.retain(|w| !remove.contains(&w.id));
            for w in &mut self.doc.nodes {
                if w.layer > idx {
                    w.layer -= 1;
                }
            }
            let top = self.doc.layers.len() - 1;
            let mut next = before.1;
            if next > idx {
                next -= 1;
            }
            self.doc.set_active(next.min(top));
            self.clear_selection_state();
            self.history.commit_structure_full(
                &mut self.doc,
                before.0,
                before.1,
                Sel::None,
                Some(nodes_before),
            );
            self.dirty = true;
            self.set_status("layer deleted");
            return true;
        }
        self.pending_delete_layer = Some(idx);
        self.pending_delete_at = Some(Instant::now());
        self.set_status(format!(
            "delete layer '{}'? click x again to confirm",
            self.doc.layers[idx].name
        ));
        false
    }

    /// Revert a stale delete arm (called every event-loop tick so the lit
    /// x goes out on its own after [`DELETE_ARM_TIMEOUT_MS`]).
    pub fn expire_delete_arm(&mut self) {
        if self
            .pending_delete_at
            .is_some_and(|t| t.elapsed().as_millis() >= DELETE_ARM_TIMEOUT_MS)
        {
            self.pending_delete_layer = None;
            self.pending_delete_at = None;
        }
    }

    /// Scroll the layers list; `total_rows` includes the add row.
    pub fn scroll_layers(&mut self, dir: i32, total_rows: usize, visible: usize) {
        Self::scroll_rows(&mut self.layers_scroll, dir, total_rows, visible);
    }

    /// Begin an inline rename from a double-click. False on the
    /// protected bottom layer (or a bad index): nothing starts.
    pub fn start_layer_rename(&mut self, idx: usize) -> bool {
        if idx >= self.doc.layers.len() || self.is_protected_layer(idx) {
            return false;
        }
        self.pending_delete_layer = None;
        self.pending_delete_at = None;
        self.renaming_layer = Some((idx, self.doc.layers[idx].name.clone()));
        true
    }

    /// True while a layer rename is capturing keys.
    pub fn is_renaming_layer(&self) -> bool {
        self.renaming_layer.is_some()
    }

    /// Type into the rename buffer (control chars ignored, cap 32).
    pub fn rename_push(&mut self, c: char) {
        if let Some((_, buf)) = self.renaming_layer.as_mut() {
            if !c.is_control() && buf.len() < 32 {
                buf.push(c);
            }
        }
    }

    /// Delete the last rename-buffer char.
    pub fn rename_pop(&mut self) {
        if let Some((_, buf)) = self.renaming_layer.as_mut() {
            buf.pop();
        }
    }

    /// Commit the rename (blank names cancel instead). One undo entry.
    /// Returns true when a rename happened.
    pub fn commit_layer_rename(&mut self) -> bool {
        let Some((idx, buf)) = self.renaming_layer.take() else {
            return false;
        };
        let name = buf.trim().to_string();
        if name.is_empty() || idx >= self.doc.layers.len() || self.is_protected_layer(idx) {
            return false;
        }
        if self.doc.layers[idx].name == name {
            return false;
        }
        let before = (self.doc.layers.clone(), self.doc.active());
        self.doc.layers[idx].name = name;
        self.history.commit_structure(&mut self.doc, before.0, before.1, Sel::None);
        self.dirty = true;
        self.set_status("layer renamed");
        true
    }

    /// Dismiss the rename without applying.
    pub fn cancel_layer_rename(&mut self) {
        self.renaming_layer = None;
    }

    pub fn undo(&mut self) {
        // A live session is an uncommitted edit: commit it first so undo
        // undoes the text itself, not an earlier entry under its preview.
        self.commit_text();
        if self.history.undo(&mut self.doc) {
            self.sync_entered();
            self.sel = self.history.selection().clone();
            self.dirty = true;
            self.set_status("undo");
        } else {
            self.set_status("nothing to undo");
        }
    }

    pub fn redo(&mut self) {
        // Never replay an entry under a live text preview.
        self.commit_text();
        if self.history.redo(&mut self.doc) {
            self.sync_entered();
            self.sel = self.history.selection().clone();
            self.dirty = true;
            self.set_status("redo");
        } else {
            self.set_status("nothing to redo");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::test_support::*;

    #[test]
    fn layers_add_delete_rename_with_undo_and_protection() {
        let mut app = App::new(test_doc(), None);
        let n = app.doc.layers.len();
        let active0 = app.doc.active();
        app.add_layer();
        assert_eq!(app.doc.layers.len(), n + 1);
        assert_eq!(app.doc.layers[n].name, "Layer 1");
        assert!(app.doc.layers[n].visible);
        assert_eq!(app.doc.active(), n);
        assert_eq!(app.history.undo_len(), 1);
        app.undo();
        assert_eq!(app.doc.layers.len(), n);
        assert_eq!(app.doc.active(), active0);
        app.redo();
        assert_eq!(app.doc.layers[n].name, "Layer 1");
        assert!(app.start_layer_rename(n));
        for _ in 0.."Layer 1".len() {
            app.rename_pop();
        }
        for c in "Fx".chars() {
            app.rename_push(c);
        }
        assert!(app.commit_layer_rename());
        assert_eq!(app.doc.layers[n].name, "Fx");
        app.undo();
        assert_eq!(app.doc.layers[n].name, "Layer 1");
        assert!(app.is_protected_layer(0));
        assert!(!app.start_layer_rename(0));
        assert!(!app.arm_or_delete_layer(0));
        assert_eq!(app.doc.layers.len(), n + 1);
        assert!(!app.arm_or_delete_layer(n), "first click only arms");
        assert_eq!(app.pending_delete_layer, Some(n));
        assert!(app.arm_or_delete_layer(n), "second click deletes");
        assert_eq!(app.doc.layers.len(), n);
        app.undo();
        assert_eq!(app.doc.layers.len(), n + 1, "delete undone");
        assert_eq!(app.doc.layers[n].name, "Layer 1");
    }
}
