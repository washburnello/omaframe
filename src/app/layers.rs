//! Layer stack operations: add, delete, rename, reorder, visibility, undo/redo
//! and the layers-panel scroll and rename state.

use std::time::Instant;

use omaframe::model::{Body, Node};

use super::*;

/// How long a layer-delete arm stays live (the x stays lit awaiting
/// its confirm click) before reverting on its own.
pub const DELETE_ARM_TIMEOUT_MS: u128 = 3000;

/// Second-press window on a Layers-panel name (inline rename).
const TREE_DBLCLICK_MS: u128 = 500;

/// One visible Layers-panel row; the add rows sit above the tree.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub enum PanelRow {
    AddLayer,
    AddFolder,
    Layer(usize),
    Node(u32),
}

/// A selectable tree row (the add rows are actions, not selections).
#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub enum TreeRow {
    Layer(usize),
    Node(u32),
}

/// What a click on the Layers tree hit: expander, eye, name, row body or
/// the red delete x, for a layer or an object.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum TreeHit {
    AddLayer,
    AddFolder,
    ExpandLayer(usize),
    EyeLayer(usize),
    NameLayer(usize),
    BodyLayer(usize),
    DeleteLayer(usize),
    ExpandNode(u32),
    EyeNode(u32),
    NameNode(u32),
    BodyNode(u32),
    DeleteNode(u32),
}

impl PanelRow {
    pub fn tree_row(self) -> Option<TreeRow> {
        match self {
            Self::Layer(idx) => Some(TreeRow::Layer(idx)),
            Self::Node(id) => Some(TreeRow::Node(id)),
            Self::AddLayer | Self::AddFolder => None,
        }
    }
}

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

    /// Visible panel rows: the two action rows, then layers topmost first,
    /// each followed by its nodes (topmost first) nested by parent links.
    /// Collapsed layers and objects hide their subtree for this session only.
    pub fn layer_panel_rows(&self) -> Vec<PanelRow> {
        let mut rows = vec![PanelRow::AddLayer, PanelRow::AddFolder];
        for idx in (0..self.doc.layers.len()).rev() {
            rows.push(PanelRow::Layer(idx));
            if !self.collapsed_layers.contains(&idx) {
                self.push_node_rows(&mut rows, idx, None);
            }
        }
        rows
    }

    fn push_node_rows(&self, rows: &mut Vec<PanelRow>, layer: usize, parent: Option<u32>) {
        let mut children: Vec<u32> = self
            .doc
            .nodes
            .iter()
            .filter(|n| n.parent == parent && n.layer == layer)
            .map(|n| n.id)
            .collect();
        children.reverse();
        for id in children {
            rows.push(PanelRow::Node(id));
            if !self.collapsed_nodes.contains(&id) {
                self.push_node_rows(rows, layer, Some(id));
            }
        }
    }

    /// True when any object is rooted on `layer` (its layer row can fold).
    pub fn layer_has_nodes(&self, layer: usize) -> bool {
        self.doc
            .nodes
            .iter()
            .any(|n| n.parent.is_none() && n.layer == layer)
    }

    pub fn node_has_children(&self, id: u32) -> bool {
        self.doc.node_has_children(id)
    }

    pub fn toggle_layer_collapsed(&mut self, idx: usize) {
        if !self.collapsed_layers.remove(&idx) {
            self.collapsed_layers.insert(idx);
        }
    }

    pub fn toggle_node_collapsed(&mut self, id: u32) {
        if !self.collapsed_nodes.remove(&id) {
            self.collapsed_nodes.insert(id);
        }
    }

    /// Activate a layer row: leave any entered interior and make it the
    /// paint target.
    pub fn select_tree_layer(&mut self, idx: usize) {
        if idx >= self.doc.layers.len() {
            return;
        }
        if !self.entered.is_empty() {
            self.jump_to_level(0);
        }
        self.selected_row = Some(TreeRow::Layer(idx));
        self.doc.set_active(idx);
        self.history.touch();
        self.set_status(format!("layer {}", self.doc.layers[idx].name));
    }

    /// Select an object row: it becomes the live object selection and, when
    /// it has an interior, the paint target for the drawing tools.
    pub fn select_tree_node(&mut self, id: u32) {
        let Some(node) = self.doc.node(id) else {
            return;
        };
        let (interior, layer) = (
            node.interior_rect().is_some_and(|r| !r.is_empty()),
            node.layer,
        );
        let label = Self::node_label(node);
        self.selected_row = Some(TreeRow::Node(id));
        if interior {
            self.enter_node(id);
        } else if self.entered_id().is_some() && layer != self.doc.active() {
            self.jump_to_level(0);
        }
        self.set_sel(Sel::Objects(vec![id]));
        self.history.touch();
        self.set_status(format!("{label} selected"));
    }

    /// Add a folder on the active layer, inside the entered object when one
    /// is open, at the top of the sibling stack. One undo entry.
    pub fn add_folder(&mut self) {
        let mut n = 1u32;
        let name = loop {
            let cand = format!("folder {n}");
            if !self.doc.nodes.iter().any(|x| x.name == cand) {
                break cand;
            }
            n += 1;
        };
        let id = self.doc.next_node_id();
        let before = self.doc.nodes.clone();
        let layers = self.doc.layers.clone();
        let active = self.doc.active();
        let mut node = Node::folder(id, active);
        node.parent = self.entered_id();
        node.name = name.clone();
        self.doc.nodes.push(node);
        self.selected_row = Some(TreeRow::Node(id));
        self.pending_delete_node = None;
        self.history.commit_structure_full(
            &mut self.doc,
            layers,
            active,
            self.sel.clone(),
            Some(before),
        );
        self.dirty = true;
        self.set_status(format!("folder added: {name}"));
    }

    pub fn toggle_node_visible(&mut self, id: u32) {
        let label = match self.doc.node_mut(id) {
            Some(n) => {
                n.visible = !n.visible;
                (Self::node_label(n), n.visible)
            }
            None => return,
        };
        self.set_status(format!(
            "{} {}",
            label.0,
            if label.1 { "shown" } else { "hidden" }
        ));
        // Visibility changes picking and rendering without an undo entry.
        self.history.touch();
    }

    /// Click the red x on a node row: first click arms, second click deletes
    /// the object with its descendants. One undo entry.
    pub fn arm_or_delete_node(&mut self, id: u32) -> bool {
        let Some(label) = self.doc.node(id).map(Self::node_label) else {
            self.pending_delete_node = None;
            self.pending_delete_node_at = None;
            return false;
        };
        let armed = self.pending_delete_node == Some(id)
            && self
                .pending_delete_node_at
                .is_some_and(|t| t.elapsed().as_millis() < DELETE_ARM_TIMEOUT_MS);
        if !armed {
            self.pending_delete_node = Some(id);
            self.pending_delete_node_at = Some(Instant::now());
            self.set_status(format!("delete '{label}'? click x again to confirm"));
            return false;
        }
        self.pending_delete_node = None;
        self.pending_delete_node_at = None;
        let before = self.doc.nodes.clone();
        let layers = self.doc.layers.clone();
        let active = self.doc.active();
        let family = self.doc.node_family(id);
        self.doc.nodes.retain(|n| !family.contains(&n.id));
        if matches!(self.selected_row, Some(TreeRow::Node(sel)) if sel == id) {
            self.selected_row = None;
        }
        self.clear_selection_state();
        self.sync_entered();
        self.history.commit_structure_full(
            &mut self.doc,
            layers,
            active,
            Sel::None,
            Some(before),
        );
        self.dirty = true;
        self.set_status("object deleted");
        true
    }

    /// Begin an inline object rename from a double-click.
    pub fn start_node_rename(&mut self, id: u32) -> bool {
        let Some(node) = self.doc.node(id) else {
            return false;
        };
        self.pending_delete_layer = None;
        self.pending_delete_at = None;
        self.renaming_layer = None;
        self.rename_fresh = true;
        self.renaming_node = Some((
            id,
            if node.name.is_empty() {
                Self::node_label(node)
            } else {
                node.name.clone()
            },
        ));
        true
    }

    /// Title-bar reorder: the selected object moves among its siblings, a
    /// selected layer (or nothing) moves the active layer in the stack.
    pub fn move_selected_row(&mut self, dir: i32) -> bool {
        let Some(TreeRow::Node(id)) = self.selected_row else {
            return self.move_active_layer(dir);
        };
        let before = self.doc.nodes.clone();
        if !self.doc.move_node_family(id, dir) {
            return false;
        }
        let layers = self.doc.layers.clone();
        let active = self.doc.active();
        self.history.commit_structure_full(
            &mut self.doc,
            layers,
            active,
            self.sel.clone(),
            Some(before),
        );
        self.dirty = true;
        self.set_status(format!(
            "object moved {}",
            if dir > 0 { "up" } else { "down" }
        ));
        true
    }

    /// Drop a dragged object row onto `target`: a folder or an object with an
    /// interior adopts it, any other object row makes it a sibling just above
    /// that row, and a layer row moves it to that layer at the root. Art does
    /// not move on screen (runtime rects stay absolute). One undo entry.
    pub fn drop_tree_row(&mut self, from: TreeRow, target: PanelRow) -> bool {
        let TreeRow::Node(id) = from else {
            return false;
        };
        let Some(label) = self.doc.node(id).map(Self::node_label) else {
            return false;
        };
        let (parent, layer, above, into) = match target {
            PanelRow::Layer(l) => {
                let Some(nl) = self.doc.layers.get(l) else {
                    return false;
                };
                (None, l, None, nl.name.clone())
            }
            PanelRow::Node(t) if t != id => {
                let (parent, layer, adopts) = match self.doc.node(t) {
                    Some(n) => (
                        n.parent,
                        n.layer,
                        matches!(n.body, Body::Folder) || n.interior_rect().is_some(),
                    ),
                    None => return false,
                };
                let name = self
                    .doc
                    .node(t)
                    .map(Self::node_label)
                    .unwrap_or_default();
                if adopts {
                    (Some(t), layer, Some(t), name)
                } else {
                    (parent, layer, Some(t), name)
                }
            }
            _ => return false,
        };
        if parent.is_some_and(|p| self.doc.node_family(id).contains(&p)) {
            self.set_status("can't drop an object into its own contents");
            return false;
        }
        let before = self.doc.nodes.clone();
        if !self.doc.move_node_family_to(id, parent, layer, above) {
            return false;
        }
        let layers = self.doc.layers.clone();
        let active = self.doc.active();
        self.selected_row = Some(TreeRow::Node(id));
        self.history.commit_structure_full(
            &mut self.doc,
            layers,
            active,
            self.sel.clone(),
            Some(before),
        );
        self.dirty = true;
        self.set_status(format!("{label} moved into {into}"));
        true
    }

    /// Route one Layers-tree click. A double-click on a name starts the
    /// inline rename; activating a row leaves any other inline edit first.
    pub fn apply_tree_hit(&mut self, hit: TreeHit) {
        if self.is_renaming_layer() {
            self.commit_layer_rename();
        }
        let dbl = matches!(
            self.last_tree_click,
            Some((prev, at)) if prev == hit && at.elapsed().as_millis() < TREE_DBLCLICK_MS
        );
        self.last_tree_click = Some((hit, Instant::now()));
        match hit {
            TreeHit::AddLayer => self.add_layer(),
            TreeHit::AddFolder => self.add_folder(),
            TreeHit::ExpandLayer(idx) => self.toggle_layer_collapsed(idx),
            TreeHit::EyeLayer(idx) => self.toggle_layer_visible(idx),
            TreeHit::NameLayer(idx) => {
                if dbl && self.start_layer_rename(idx) {
                    return;
                }
                self.select_tree_layer(idx);
                self.layer_drag = None;
            }
            TreeHit::BodyLayer(idx) => {
                self.select_tree_layer(idx);
                self.selected_row = Some(TreeRow::Layer(idx));
            }
            TreeHit::DeleteLayer(idx) => {
                if idx == self.doc.active() && !self.is_protected_layer(idx) {
                    self.arm_or_delete_layer(idx);
                } else {
                    self.select_tree_layer(idx);
                }
            }
            TreeHit::ExpandNode(id) => self.toggle_node_collapsed(id),
            TreeHit::EyeNode(id) => self.toggle_node_visible(id),
            TreeHit::NameNode(id) => {
                if dbl && self.start_node_rename(id) {
                    return;
                }
                self.select_tree_node(id);
                self.layer_drag = Some(TreeRow::Node(id));
            }
            TreeHit::BodyNode(id) => {
                self.select_tree_node(id);
                self.layer_drag = Some(TreeRow::Node(id));
            }
            TreeHit::DeleteNode(id) => {
                self.arm_or_delete_node(id);
            }
        }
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
        self.selected_row = Some(TreeRow::Layer(self.doc.active()));
        // The selection belongs to the layer it was made on.
        self.clear_selection_state();
        self.pending_delete_layer = None;
        self.pending_delete_at = None;
        self.pending_delete_node = None;
        self.pending_delete_node_at = None;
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
        self.selected_row = match self.selected_row {
            Some(TreeRow::Layer(sel)) if sel == idx => Some(TreeRow::Layer(target)),
            Some(TreeRow::Layer(sel)) if sel == target => Some(TreeRow::Layer(idx)),
            other => other,
        };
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
        self.pending_delete_node = None;
        self.pending_delete_node_at = None;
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
            self.detach_from(&remove);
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
            self.selected_row = match self.selected_row {
                Some(TreeRow::Layer(sel)) if sel == idx => {
                    Some(TreeRow::Layer(self.doc.active()))
                }
                Some(TreeRow::Layer(sel)) if sel > idx => Some(TreeRow::Layer(sel - 1)),
                Some(TreeRow::Node(sel)) if remove.contains(&sel) => None,
                other => other,
            };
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
        let stale = |at: Option<Instant>| {
            at.is_some_and(|t| t.elapsed().as_millis() >= DELETE_ARM_TIMEOUT_MS)
        };
        if stale(self.pending_delete_at) {
            self.pending_delete_layer = None;
            self.pending_delete_at = None;
        }
        if stale(self.pending_delete_node_at) {
            self.pending_delete_node = None;
            self.pending_delete_node_at = None;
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
        self.renaming_node = None;
        self.rename_fresh = true;
        true
    }

    /// True while a rename (layer or object) is capturing keys.
    pub fn is_renaming_layer(&self) -> bool {
        self.renaming_layer.is_some() || self.renaming_node.is_some()
    }

    /// Type into the rename buffer (control chars ignored, cap 32).
    pub fn rename_push(&mut self, c: char) {
        let buf = match self.renaming_node.as_mut() {
            Some((_, buf)) => buf,
            None => match self.renaming_layer.as_mut() {
                Some((_, buf)) => buf,
                None => return,
            },
        };
        if c.is_control() {
            return;
        }
        if std::mem::take(&mut self.rename_fresh) {
            buf.clear();
        }
        if buf.len() < 32 {
            buf.push(c);
        }
    }

    /// Delete the last rename-buffer char.
    pub fn rename_pop(&mut self) {
        let fresh = std::mem::take(&mut self.rename_fresh);
        let buf = match (self.renaming_node.as_mut(), self.renaming_layer.as_mut()) {
            (Some((_, buf)), _) | (None, Some((_, buf))) => buf,
            (None, None) => return,
        };
        if fresh {
            buf.clear();
        } else {
            buf.pop();
        }
    }

    /// Commit the rename (blank names cancel instead). One undo entry.
    /// Returns true when a rename happened.
    pub fn commit_layer_rename(&mut self) -> bool {
        if let Some((id, buf)) = self.renaming_node.take() {
            let name = buf.trim().to_string();
            if name.is_empty() || self.doc.node(id).is_none() {
                return false;
            }
            if self.doc.node(id).is_some_and(|n| n.name == name) {
                return false;
            }
            let before = self.doc.nodes.clone();
            let layers = self.doc.layers.clone();
            let active = self.doc.active();
            if let Some(n) = self.doc.node_mut(id) {
                n.name = name;
            }
            self.history.commit_structure_full(
                &mut self.doc,
                layers,
                active,
                self.sel.clone(),
                Some(before),
            );
            self.dirty = true;
            self.set_status("object renamed");
            return true;
        }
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
        self.renaming_node = None;
    }

    pub fn undo(&mut self) {
        // A live session is an uncommitted edit: commit it first so undo
        // undoes the text itself, not an earlier entry under its preview.
        self.commit_text();
        if self.history.undo(&mut self.doc) {
            self.sync_entered();
            self.sync_timeline();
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
            self.sync_timeline();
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
