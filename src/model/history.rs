//! Diff-stack undo, qualified by canvas (layer or object interior) and frame.
//!
//! One gesture pushes at most one entry. Cell diffs are inverse patches;
//! structural gestures (widget list, layer stack, styles, timeline) snapshot
//! what they replaced. Keeping them in one struct means the cell diff, the
//! selection and the snapshots can never desync.

use std::collections::BTreeMap;

use super::{Document, Frame, Frames, Layer, NamedLayer, Node, Sel, Style};

/// Which canvas a diff applies to.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub enum Owner {
    /// Index into [`Document::layers`].
    Layer(usize),
    /// Object id whose interior canvas holds the cells.
    Interior(u32),
}

/// A canvas and the frame it was edited on.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub struct CanvasId {
    pub owner: Owner,
    pub frame: u32,
}

impl CanvasId {
    /// The layer canvas on one frame (frame 0 for the app today).
    pub fn layer(idx: usize, frame: u32) -> Self {
        Self {
            owner: Owner::Layer(idx),
            frame,
        }
    }

    /// An object's interior canvas on one frame.
    pub fn interior(id: u32, frame: u32) -> Self {
        Self {
            owner: Owner::Interior(id),
            frame,
        }
    }

    /// True when the canvas still exists in `doc`.
    pub fn exists(&self, doc: &Document) -> bool {
        match self.owner {
            Owner::Layer(idx) => idx < doc.layers.len(),
            Owner::Interior(id) => doc.node(id).is_some(),
        }
    }

    fn resolve_mut<'a>(&self, doc: &'a mut Document) -> Option<&'a mut Layer> {
        match self.owner {
            Owner::Layer(idx) => doc
                .layers
                .get_mut(idx)
                .map(|nl: &mut NamedLayer| nl.cel_mut(self.frame)),
            Owner::Interior(id) => doc.node_mut(id).map(|n| n.cel_mut(self.frame)),
        }
    }
}

/// A timeline change, with the state undo needs. Frame-structure edits move
/// every canvas's cels, so a whole-timeline swap is the honest unit.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FramesOp {
    /// Restore the whole timeline to this state.
    Timeline { frames: Frames },
    /// One frame inserted at `at`; undo removes it.
    Insert { at: usize, frame: Frame },
    /// One frame removed at `at`; undo inserts it back.
    Remove { at: usize, frame: Frame },
}

impl FramesOp {
    /// Apply this op to `frames` and return the op that reverses it.
    pub fn apply(&self, frames: &mut Frames) -> FramesOp {
        match self {
            Self::Timeline { frames: restore } => {
                Self::Timeline {
                    frames: std::mem::replace(frames, restore.clone()),
                }
            }
            Self::Insert { at, frame } => {
                let at = (*at).min(frames.list.len());
                frames.list.insert(at, frame.clone());
                Self::Remove {
                    at,
                    frame: frame.clone(),
                }
            }
            Self::Remove { at, frame } => {
                if *at < frames.list.len() {
                    frames.list.remove(*at);
                }
                Self::Insert {
                    at: *at,
                    frame: frame.clone(),
                }
            }
        }
    }
}

/// One undo entry: the inverse patches, the selection captured before the
/// gesture, and optional whole-list snapshots for gestures that change
/// objects, the layer stack, the styles or the timeline.
#[derive(Clone, Debug)]
pub struct HistoryEntry {
    /// Inverse patches, one per touched canvas: `apply` each to undo. A
    /// multi-layer gesture distance is still one entry.
    pub diffs: Vec<(CanvasId, Layer)>,
    /// Selection captured before the gesture (restored on undo).
    pub selection: Sel,
    /// Object list before the gesture (`None` = untouched by it).
    pub nodes_before: Option<Vec<Node>>,
    /// Layer stack and active index before the gesture (`None` = untouched).
    /// Structural ops swap the whole vec, so each is one entry.
    pub layers_before: Option<(Vec<NamedLayer>, usize)>,
    /// Embedded style map before the change (`None` = untouched).
    pub styles_before: Option<BTreeMap<String, Style>>,
    /// Timeline change (`None` = untouched). The op is the inverse.
    pub frames_op: Option<FramesOp>,
}

/// Diff-stack undo/redo plus the live selection and the pending
/// gesture-start selection.
#[derive(Clone, Debug, Default)]
pub struct History {
    undo: Vec<HistoryEntry>,
    redo: Vec<HistoryEntry>,
    pending_selection: Sel,
    selection: Sel,
    /// Bumped on every applied commit/undo/redo. Cheap invalidation key for
    /// derived state that scans the document (the select-tool hover pick).
    generation: u64,
}

impl History {
    /// Empty history with no selection.
    pub fn new() -> Self {
        Self::default()
    }

    /// Commit `patch` to the active layer, capturing the pending
    /// gesture-start selection. Returns true when an entry was pushed.
    /// Any commit clears redo, even a no-op one.
    pub fn commit(&mut self, doc: &mut Document, patch: &Layer) -> bool {
        let layer_idx = doc.active();
        let selection = std::mem::take(&mut self.pending_selection);
        self.commit_layer(doc, layer_idx, patch, selection)
    }

    /// Commit `patch` to one layer with an explicit selection snapshot.
    /// Returns false, touching nothing, when `layer_idx` is out of range.
    pub fn commit_layer(
        &mut self,
        doc: &mut Document,
        layer_idx: usize,
        patch: &Layer,
        selection: Sel,
    ) -> bool {
        self.commit_full(doc, layer_idx, patch, selection, None)
    }

    /// Like [`History::commit_layer`], but additionally snapshots the object
    /// list when the gesture changed it (`nodes_before`).
    pub fn commit_full(
        &mut self,
        doc: &mut Document,
        layer_idx: usize,
        patch: &Layer,
        selection: Sel,
        nodes_before: Option<Vec<Node>>,
    ) -> bool {
        self.commit_multi(
            doc,
            &[(layer_idx, patch.clone())],
            selection,
            nodes_before,
        )
    }

    /// Commit one patch per touched layer as a single undo entry. Out-of-range
    /// layer indices are ignored. A gesture that changes nothing pushes no
    /// entry, but still clears redo.
    pub fn commit_multi(
        &mut self,
        doc: &mut Document,
        patches: &[(usize, Layer)],
        selection: Sel,
        nodes_before: Option<Vec<Node>>,
    ) -> bool {
        let canvases: Vec<(CanvasId, Layer)> = patches
            .iter()
            .map(|(idx, patch)| (CanvasId::layer(*idx, 0), patch.clone()))
            .collect();
        self.commit_canvases(doc, &canvases, selection, nodes_before)
    }

    /// Commit `patch` to one canvas (a layer, or an object's interior) as one
    /// undo entry. The diff is canvas-qualified, so undo cannot land it on a
    /// layer that merely shares a frame.
    pub fn commit_canvas(
        &mut self,
        doc: &mut Document,
        canvas: CanvasId,
        patch: &Layer,
        selection: Sel,
    ) -> bool {
        self.commit_canvases(doc, &[(canvas, patch.clone())], selection, None)
    }

    /// Commit one patch per touched canvas as a single entry. Canvases that
    /// vanished are skipped; a gesture that changes nothing pushes no entry
    /// but still clears redo.
    pub fn commit_canvases(
        &mut self,
        doc: &mut Document,
        patches: &[(CanvasId, Layer)],
        selection: Sel,
        nodes_before: Option<Vec<Node>>,
    ) -> bool {
        self.redo.clear();
        let mut diffs = Vec::new();
        for (canvas, patch) in patches {
            let Some(diff) = canvas.resolve_mut(doc).and_then(|l| l.apply(patch)) else {
                continue;
            };
            diffs.push((*canvas, diff));
        }
        // No cell change but an object change still needs an entry (e.g. a
        // stamp whose cells matched, or a pure relabel).
        if diffs.is_empty() && nodes_before.is_none() {
            return false;
        }
        self.push_undo(HistoryEntry {
            diffs,
            selection,
            nodes_before,
            layers_before: None,
            styles_before: None,
            frames_op: None,
        });
        true
    }

    /// Structural commit: layer add/delete/rename. Snapshots the whole
    /// stack plus the active index; the cell diff is always empty.
    pub fn commit_structure(
        &mut self,
        doc: &mut Document,
        layers_before: Vec<NamedLayer>,
        active_before: usize,
        selection: Sel,
    ) -> bool {
        self.commit_structure_full(doc, layers_before, active_before, selection, None)
    }

    /// [`History::commit_structure`] that also snapshots the object list,
    /// for stack edits that remap or drop object layers.
    pub fn commit_structure_full(
        &mut self,
        doc: &mut Document,
        layers_before: Vec<NamedLayer>,
        active_before: usize,
        selection: Sel,
        nodes_before: Option<Vec<Node>>,
    ) -> bool {
        if doc.layers.is_empty() {
            return false;
        }
        let selection = match std::mem::take(&mut self.pending_selection) {
            Sel::None => selection,
            pending => pending,
        };
        self.push_undo(HistoryEntry {
            // The stack swap does the work; the cell diff stays empty.
            diffs: Vec::new(),
            selection,
            nodes_before,
            layers_before: Some((layers_before, active_before)),
            styles_before: None,
            frames_op: None,
        });
        self.redo.clear();
        true
    }

    /// Document-level commit: the embedded style map was replaced. One
    /// entry, no cell diff (used by "update widget styles from library").
    pub fn commit_styles(&mut self, before: BTreeMap<String, Style>, selection: Sel) -> bool {
        self.push_undo(HistoryEntry {
            diffs: Vec::new(),
            selection,
            nodes_before: None,
            layers_before: None,
            styles_before: Some(before),
            frames_op: None,
        });
        self.redo.clear();
        true
    }

    /// Timeline commit: `op` is the inverse of the change already applied to
    /// `doc.frames`. One entry, no cell diff.
    pub fn commit_frames(&mut self, op: FramesOp, selection: Sel) -> bool {
        self.push_undo(HistoryEntry {
            diffs: Vec::new(),
            selection,
            nodes_before: None,
            layers_before: None,
            styles_before: None,
            frames_op: Some(op),
        });
        self.redo.clear();
        true
    }

    fn push_undo(&mut self, entry: HistoryEntry) {
        self.undo.push(entry);
        if self.undo.len() > super::MAX_UNDO {
            self.undo.drain(..self.undo.len() - super::MAX_UNDO);
        }
        self.generation = self.generation.wrapping_add(1);
    }

    /// Undo the newest entry. Returns false when the stack is empty or the
    /// entry's canvas is gone (the entry is kept).
    pub fn undo(&mut self, doc: &mut Document) -> bool {
        self.step(doc, true)
    }

    /// Redo the newest undone entry. Returns false when the stack is empty
    /// or the entry's canvas is gone (the entry is kept).
    pub fn redo(&mut self, doc: &mut Document) -> bool {
        self.step(doc, false)
    }

    /// Move the newest entry between the stacks, applying its inverse diff
    /// and swapping any snapshotted object/layer/style lists. `from_undo`
    /// picks the direction.
    fn step(&mut self, doc: &mut Document, from_undo: bool) -> bool {
        let (from, to) = if from_undo {
            (&mut self.undo, &mut self.redo)
        } else {
            (&mut self.redo, &mut self.undo)
        };
        let Some(entry) = from.pop() else {
            return false;
        };
        if !entry.diffs.iter().all(|(canvas, _)| canvas.exists(doc)) {
            from.push(entry);
            return false;
        }
        let mut inverse = Vec::with_capacity(entry.diffs.len());
        for (canvas, diff) in &entry.diffs {
            let back = canvas
                .resolve_mut(doc)
                .and_then(|layer| layer.apply(diff))
                .unwrap_or_default();
            inverse.push((*canvas, back));
        }
        let layers_swap = entry.layers_before.map(|(layers, active)| {
            let cur_layers = std::mem::replace(&mut doc.layers, layers);
            let cur_active = std::mem::replace(
                &mut doc.active,
                active.min(doc.layers.len().saturating_sub(1)),
            );
            (cur_layers, cur_active)
        });
        let nodes_swap = entry
            .nodes_before
            .map(|before| std::mem::replace(&mut doc.nodes, before));
        let styles_swap = entry
            .styles_before
            .map(|before| std::mem::replace(&mut doc.styles, before));
        let frames_swap = entry.frames_op.map(|op| op.apply(&mut doc.frames));
        to.push(HistoryEntry {
            diffs: inverse,
            selection: self.selection.clone(),
            nodes_before: nodes_swap,
            layers_before: layers_swap,
            styles_before: styles_swap,
            frames_op: frames_swap,
        });
        if to.len() > super::MAX_UNDO {
            to.drain(..to.len() - super::MAX_UNDO);
        }
        self.selection = entry.selection;
        self.generation = self.generation.wrapping_add(1);
        true
    }

    /// Changes whenever committed content, the object list or the layer stack
    /// changes (commit, undo, redo). Structural non-cell toggles that affect
    /// what is drawn bump it through their own paths.
    pub fn generation(&self) -> u64 {
        self.generation
    }

    /// Mark derived document state stale without touching the stacks.
    pub fn touch(&mut self) {
        self.generation = self.generation.wrapping_add(1);
    }

    /// Capture the live selection as a gesture begins; the next
    /// [`History::commit`] stores it in the new entry.
    pub fn set_pending_selection(&mut self, sel: Sel) {
        self.pending_selection = sel;
    }

    /// Live selection (what the select tool highlights).
    pub fn selection(&self) -> &Sel {
        &self.selection
    }

    /// Mutable live selection.
    pub fn selection_mut(&mut self) -> &mut Sel {
        &mut self.selection
    }

    /// Set the live selection.
    pub fn set_selection(&mut self, sel: Sel) {
        self.selection = sel;
    }

    /// Clear the live selection.
    pub fn clear_selection(&mut self) {
        self.selection = Sel::None;
    }

    /// Number of undo entries.
    pub fn undo_len(&self) -> usize {
        self.undo.len()
    }

    /// Number of redo entries.
    pub fn redo_len(&self) -> usize {
        self.redo.len()
    }

    /// True when [`History::undo`] would do something.
    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    /// True when [`History::redo`] would do something.
    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }
}

