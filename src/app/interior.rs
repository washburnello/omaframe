//! Object interiors: entering a box, oval or container so tools paint on its
//! own canvas, the breadcrumb path, and the document/local cell mapping.
//!
//! `entered` is a session path of node ids, outermost first — never saved.
//! Interior cells live in `Node.cels` in local coordinates, so the object's
//! origin carries them and shrinking only clips.

use std::time::Instant;

use omaframe::model::{CanvasId, Layer, Node, Rect, Sel};

use super::*;

/// Second press window that enters an object's interior.
pub const CANVAS_DBLCLICK_MS: u128 = 400;

impl App {
    /// Innermost entered object, `None` at layer level.
    pub fn entered_id(&self) -> Option<u32> {
        self.entered.last().copied()
    }

    pub fn entered_node(&self) -> Option<&Node> {
        self.doc.node(self.entered_id()?)
    }

    /// The entered canvas's own rect, before any ancestor clip: the frame
    /// interior-local coordinates are measured from.
    fn canvas_rect(&self) -> Option<Rect> {
        self.entered_node()?.interior_rect()
    }

    /// Where the entered canvas draws, clipped by every ancestor interior.
    /// `None` at layer level (and for an object whose interior is hidden).
    pub fn entered_rect(&self) -> Option<Rect> {
        let node = self.entered_node()?;
        let rect = node.interior_rect()?;
        let clip = omaframe::render::node_clip(&self.doc, node);
        let region = match clip {
            Some(c) => omaframe::render::intersect_rects(c, rect),
            None => rect,
        };
        (!region.is_empty()).then_some(region)
    }

    /// The canvas tools paint into, on the frame commits write (0).
    pub fn active_canvas(&self) -> CanvasId {
        match self.entered_id() {
            Some(id) => CanvasId::interior(id, 0),
            None => CanvasId::layer(self.doc.active(), 0),
        }
    }

    /// The current canvas's cells in document coordinates: the active layer's
    /// own cel, or the entered interior shifted onto the grid.
    pub fn canvas_cells(&self) -> Layer {
        if self.entered_id().is_none() {
            return self
                .doc
                .canvas(self.active_canvas())
                .cloned()
                .unwrap_or_default();
        }
        let (Some(origin), Some(visible)) = (self.canvas_rect(), self.entered_rect()) else {
            return Layer::new();
        };
        let Some(node) = self.entered_node() else {
            return Layer::new();
        };
        let mut out = Layer::new();
        for ((cx, cy), cell) in node.cel(self.frame).entries() {
            let x = origin.x.saturating_add(cx);
            let y = origin.y.saturating_add(cy);
            if visible.contains(x, y) {
                out.set(x, y, cell);
            }
        }
        out
    }

    /// One layer's content in document coordinates, seen through the current
    /// canvas: inside an object, its own layer reads as the interior view.
    pub fn layer_cells_doc(&self, layer: usize) -> Layer {
        if self.entered_id().is_some() && layer == self.doc.active() {
            return self.canvas_cells();
        }
        self.doc
            .layers
            .get(layer)
            .map(|nl| nl.cel(self.frame).clone())
            .unwrap_or_default()
    }

    /// A document-coordinate patch reduced to the current canvas: clipped to
    /// the interior and made local. A layer canvas is unbounded, so the patch
    /// passes through.
    pub fn to_canvas_patch(&self, patch: &Layer) -> Layer {
        if self.entered_id().is_none() {
            return patch.clone();
        }
        let Some(rect) = self.canvas_rect() else {
            return Layer::new();
        };
        let mut out = Layer::new();
        for ((x, y), cell) in patch.entries() {
            if rect.contains(x, y) {
                out.set(x.saturating_sub(rect.x), y.saturating_sub(rect.y), cell);
            }
        }
        out
    }

    /// The current canvas's content bounds in document coordinates.
    pub fn canvas_bounds(&self) -> Option<Rect> {
        let mut b: Option<Rect> = None;
        for (x, y) in self.canvas_cells().keys() {
            let p = Rect::new(x, y, 1, 1);
            b = Some(match b {
                None => p,
                Some(prev) => Rect::from_points(
                    prev.x.min(p.x),
                    prev.y.min(p.y),
                    prev.right().max(p.right()),
                    prev.bottom().max(p.bottom()),
                ),
            });
        }
        b
    }

    /// Commit a document-coordinate patch into the current canvas as one
    /// undo entry.
    pub fn commit_canvas_patch(&mut self, patch: &Layer, selection: Sel) -> bool {
        let canvas = self.active_canvas();
        let local = self.to_canvas_patch(patch);
        self.history
            .commit_canvas(&mut self.doc, canvas, &local, selection)
    }

    /// Commit per-layer document-coordinate patches as one entry, routing the
    /// active layer's patch to the entered interior when there is one.
    pub fn commit_layer_patches(
        &mut self,
        patches: &[(usize, Layer)],
        selection: Sel,
        nodes_before: Option<Vec<Node>>,
    ) -> bool {
        let active = self.doc.active();
        let inside = self.entered_id().is_some();
        let canvases: Vec<(CanvasId, Layer)> = patches
            .iter()
            .map(|(layer, patch)| {
                if inside && *layer == active {
                    (self.active_canvas(), self.to_canvas_patch(patch))
                } else {
                    (CanvasId::layer(*layer, 0), patch.clone())
                }
            })
            .collect();
        self.history
            .commit_canvases(&mut self.doc, &canvases, selection, nodes_before)
    }

    /// Wide-char guard check inside the current canvas.
    pub fn canvas_is_continuation(&self, x: i32, y: i32) -> bool {
        let Some(px) = x.checked_sub(1) else {
            return false;
        };
        let Some(node) = self.entered_node() else {
            return self.doc.is_continuation(x, y);
        };
        let Some(rect) = self.canvas_rect() else {
            return self.doc.is_continuation(x, y);
        };
        node.cel(self.frame)
            .get(px.saturating_sub(rect.x), y.saturating_sub(rect.y))
            .is_some_and(|c| c.width() >= 2)
    }

    /// Snap a document-coordinate patch against the current canvas.
    pub fn snap_canvas(&self, patch: &mut Layer) {
        match self.entered_id() {
            Some(_) => omaframe::draw::snap_patch_with(&self.canvas_cells(), patch),
            None => omaframe::draw::snap_patch(&self.doc, self.doc.active(), patch),
        }
    }

    /// Enter an object's interior: it becomes the paint target, its layer the
    /// active one, and the path becomes its real containment chain.
    pub fn enter_node(&mut self, id: u32) -> bool {
        let Some(node) = self.doc.node(id) else {
            return false;
        };
        let Some(rect) = node.interior_rect() else {
            return false;
        };
        if rect.is_empty() {
            return false;
        }
        let layer = node.layer;
        self.commit_text();
        self.cancel_active_gesture();
        self.clear_selection_state();
        self.doc.set_active(layer);
        let mut path: Vec<u32> = Vec::new();
        let mut cur = Some(id);
        let mut guard = 0usize;
        while let Some(nid) = cur {
            guard += 1;
            if guard > self.doc.nodes.len() {
                break;
            }
            let Some(n) = self.doc.node(nid) else {
                break;
            };
            if n.interior_rect().is_some() {
                path.push(nid);
            }
            cur = n.parent;
        }
        path.reverse();
        self.entered = path;
        if let Some(r) = self.entered_rect() {
            self.cursor = (r.x, r.y);
        }
        self.history.touch();
        self.set_status(self.interior_hint());
        true
    }

    /// Esc / breadcrumb: pop one level. False at layer level.
    pub fn exit_canvas(&mut self) -> bool {
        if self.entered.pop().is_none() {
            return false;
        }
        self.after_canvas_change();
        true
    }

    /// Breadcrumb jump: keep `level` entered objects (`0` is the layer).
    pub fn jump_to_level(&mut self, level: usize) {
        let level = level.min(self.entered.len());
        if level == self.entered.len() {
            return;
        }
        self.entered.truncate(level);
        self.after_canvas_change();
    }

    fn after_canvas_change(&mut self) {
        self.commit_text();
        self.cancel_active_gesture();
        self.clear_selection_state();
        let layer = self
            .entered_id()
            .and_then(|id| self.doc.node(id))
            .map(|n| n.layer);
        if let Some(layer) = layer {
            self.doc.set_active(layer);
        }
        if let Some(r) = self.entered_rect() {
            self.cursor = (r.x, r.y);
        }
        self.history.touch();
        if self.entered.is_empty() {
            self.set_status("layer canvas");
        } else {
            self.set_status(self.interior_hint());
        }
    }

    /// Breadcrumb labels: the active layer, then every entered object.
    pub fn breadcrumb(&self) -> Vec<String> {
        let mut out = vec![self
            .doc
            .layers
            .get(self.doc.active())
            .map(|nl| nl.name.clone())
            .unwrap_or_default()];
        for id in &self.entered {
            if let Some(node) = self.doc.node(*id) {
                out.push(Self::node_label(node));
            }
        }
        out
    }

    /// Short name for an object: its name, else its kind, else its type.
    pub fn node_label(node: &Node) -> String {
        if !node.name.is_empty() {
            return node.name.clone();
        }
        match &node.body {
            omaframe::model::Body::Box { .. } => "box".to_string(),
            omaframe::model::Body::Oval { .. } => "oval".to_string(),
            omaframe::model::Body::Widget(w) => w.kind.clone(),
            omaframe::model::Body::Folder => "folder".to_string(),
            omaframe::model::Body::Line { .. } => "line".to_string(),
        }
    }

    pub fn interior_hint(&self) -> String {
        let label = self
            .entered_node()
            .map(Self::node_label)
            .unwrap_or_default();
        format!("inside {label} · Esc or click the breadcrumb to exit")
    }

    /// Drop entered ids that vanished (undo, delete, layer ops).
    pub fn sync_entered(&mut self) {
        let mut valid = 0usize;
        for id in &self.entered {
            match self.doc.node(*id) {
                Some(n) if n.interior_rect().is_some() => valid += 1,
                _ => break,
            }
        }
        if valid < self.entered.len() {
            self.entered.truncate(valid);
            self.clear_selection_state();
            self.history.touch();
        }
        if let Some(layer) = self
            .entered_id()
            .and_then(|id| self.doc.node(id))
            .map(|n| n.layer)
        {
            self.doc.set_active(layer);
        }
    }

    /// Onion skinning: inside an object only its interior stays bright.
    pub fn dim_cell(&self, layer: usize, x: i32, y: i32) -> bool {
        if !self.options.onion_skin {
            return false;
        }
        match self.entered_rect() {
            Some(r) => !r.contains(x, y),
            None => layer != self.doc.active(),
        }
    }

    /// The live scratch clipped to the entered interior; `None` at layer
    /// level, where nothing needs clipping.
    pub fn clipped_scratch(&self) -> Option<Layer> {
        let rect = self.entered_rect()?;
        let mut out = Layer::new();
        for ((x, y), cell) in self.scratch.entries() {
            if rect.contains(x, y) {
                out.set(x, y, cell);
            }
        }
        Some(out)
    }

    /// Innermost visible object with an interior under `(x, y)`.
    fn node_with_interior_at(&self, x: i32, y: i32) -> Option<u32> {
        let mut best: Option<(usize, u32)> = None;
        for node in self.doc.nodes.iter().filter(|n| n.visible) {
            if !node.interior_rect().is_some_and(|r| r.contains(x, y)) {
                continue;
            }
            if !self.doc.layers.get(node.layer).is_some_and(|nl| nl.visible) {
                continue;
            }
            if omaframe::render::node_clip(&self.doc, node).is_some_and(|r| r.is_empty()) {
                continue;
            }
            let depth = self.doc.node_depth(node.id);
            if best.is_none_or(|(d, _)| depth >= d) {
                best = Some((depth, node.id));
            }
        }
        best.map(|(_, id)| id)
    }

    /// Select-tool press: a second press on the same cell enters the object
    /// there. True when it did (the press is then consumed).
    pub fn press_enters(&mut self, x: i32, y: i32) -> bool {
        let double = matches!(
            self.last_canvas_click,
            Some((p, at)) if p == (x, y) && at.elapsed().as_millis() < CANVAS_DBLCLICK_MS
        );
        self.last_canvas_click = Some(((x, y), Instant::now()));
        if !double {
            return false;
        }
        // Inside a canvas only its own contents answer; a press outside the
        // entered interior stays inert.
        if self.entered_id().is_some() && self.entered_rect().is_none_or(|r| !r.contains(x, y)) {
            return false;
        }
        let Some(id) = self.node_with_interior_at(x, y) else {
            return false;
        };
        if self.entered_id() == Some(id) {
            return false;
        }
        self.enter_node(id)
    }
}
