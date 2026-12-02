//! Diff-stack undo, qualified by canvas (layer or object interior) and frame.
//!
//! One gesture pushes at most one entry. Cell diffs are inverse patches;
//! structural gestures (widget list, layer stack, styles, timeline) snapshot
//! what they replaced. Keeping them in one struct means the cell diff, the
//! selection and the snapshots can never desync.

use std::collections::BTreeMap;

use super::{Cel, Document, Frame, Frames, Interp, Keyframe, Layer, NamedLayer, Node, Sel, Style};

/// Which canvas a diff applies to.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub enum Owner {
    /// Index into [`Document::layers`].
    Layer(usize),
    /// Object id whose interior canvas holds the cells.
    Interior(u32),
}

/// One widget track's keys dropped at a frame, with the track's
/// interpolation so undo can rebuild a track that lost its last key. Carried
/// by a [`FramesOp`] so undo restores keyframes along with the frame's cels.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TrackKeys {
    /// Object id of the widget that owns the track.
    pub id: u32,
    /// Property name.
    pub prop: String,
    /// The track's interpolation, which survives only if the track does.
    pub interp: Interp,
    /// The dropped keys, in frame order.
    pub keys: Vec<Keyframe>,
}

/// A canvas and the frame it was edited on.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub struct CanvasId {
    pub owner: Owner,
    pub frame: u32,
}

impl CanvasId {
    /// The layer canvas on one frame (the edited frame in the app).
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

    /// True when the cel at this address is a hold (or missing), so an edit
    /// materializes a copy-on-write cel.
    pub fn cel_is_hold(&self, doc: &Document) -> bool {
        let cel = match self.owner {
            Owner::Layer(idx) => doc
                .layers
                .get(idx)
                .and_then(|nl| nl.cels.get(self.frame as usize)),
            Owner::Interior(id) => doc.node(id).and_then(|n| n.cels.get(self.frame as usize)),
        };
        !matches!(cel, Some(Cel::Own(_)))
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
/// every canvas's cels and every widget track's keys, so each op carries the
/// cels and keys it inserted or dropped alongside the frame list; undo
/// restores content, not just timing.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FramesOp {
    /// One frame inserted at `at`, with the cel each canvas gained there and
    /// the keys its tracks gained.
    Insert {
        at: usize,
        frame: Frame,
        cels: Vec<(Owner, Cel)>,
        keys: Vec<TrackKeys>,
    },
    /// One frame removed at `at`, with the cel and keys each track lost there.
    Remove {
        at: usize,
        frame: Frame,
        cels: Vec<(Owner, Cel)>,
        keys: Vec<TrackKeys>,
    },
    /// One frame moved; undo moves it back.
    Move { from: usize, to: usize },
    /// Set these cels (own <-> hold). Undo swaps the previous state back.
    Cels { entries: Vec<(Owner, usize, Cel)> },
    /// Restore the whole timing state (fps, loop, per-frame ms and names).
    Timeline { frames: Frames },
}

impl FramesOp {
    /// Apply this op to `doc` and return the op that reverses it. Cels are
    /// restored by owner, so an object deleted since the edit is skipped
    /// instead of misaligned.
    pub fn apply(&self, doc: &mut super::Document) -> FramesOp {
        match self {
            Self::Timeline { frames: restore } => Self::Timeline {
                frames: std::mem::replace(&mut doc.frames, restore.clone()),
            },
            Self::Insert {
                at,
                frame,
                cels,
                keys,
            } => {
                let at = (*at).min(doc.frames.list.len());
                doc.insert_frame(at, frame.clone(), cels);
                doc.shift_track_keys(at as u32, 1);
                doc.restore_track_keys(keys);
                let placed: Vec<(Owner, Cel)> = doc
                    .canvas_owners()
                    .into_iter()
                    .map(|owner| (owner, doc.cel_at(owner, at)))
                    .collect();
                Self::Remove {
                    at,
                    frame: frame.clone(),
                    cels: placed,
                    keys: keys.clone(),
                }
            }
            Self::Remove {
                at,
                frame,
                cels,
                keys,
            } => {
                let dropped = doc
                    .remove_frame(*at)
                    .map(|(_, cels)| cels)
                    .unwrap_or_else(|| cels.clone());
                let mut dropped_keys = doc.take_track_keys(*at as u32);
                if dropped_keys.is_empty() {
                    dropped_keys = keys.clone();
                }
                doc.shift_track_keys(*at as u32, -1);
                Self::Insert {
                    at: *at,
                    frame: frame.clone(),
                    cels: dropped,
                    keys: dropped_keys,
                }
            }
            Self::Move { from, to } => {
                doc.move_frame(*from, *to);
                Self::Move {
                    from: *to,
                    to: *from,
                }
            }
            Self::Cels { entries } => {
                let mut previous = Vec::with_capacity(entries.len());
                for (owner, at, cel) in entries {
                    let before = doc.set_cel(*owner, *at, cel.clone());
                    previous.push((*owner, *at, before));
                }
                Self::Cels { entries: previous }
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
            0,
        )
    }

    /// Commit one patch per touched layer as a single undo entry. Out-of-range
    /// layer indices are ignored. A gesture that changes nothing pushes no
    /// entry, but still clears redo. Cels are addressed on `frame`.
    pub fn commit_multi(
        &mut self,
        doc: &mut Document,
        patches: &[(usize, Layer)],
        selection: Sel,
        nodes_before: Option<Vec<Node>>,
        frame: u32,
    ) -> bool {
        let canvases: Vec<(CanvasId, Layer)> = patches
            .iter()
            .map(|(idx, patch)| (CanvasId::layer(*idx, frame), patch.clone()))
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
        // Copy-on-write: editing a held cel materializes its own copy. The
        // entry restores the hold, so undo puts the cel back as it was.
        let mut holds: Vec<(Owner, usize, Cel)> = Vec::new();
        for (canvas, patch) in patches {
            if canvas.cel_is_hold(doc) && !patch.is_empty() && !holds.iter().any(|(o, f, _)| {
                *o == canvas.owner && *f == canvas.frame as usize
            }) {
                holds.push((canvas.owner, canvas.frame as usize, Cel::Hold));
            }
        }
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
        let frames_op = (!holds.is_empty()).then_some(FramesOp::Cels { entries: holds });
        self.push_undo(HistoryEntry {
            diffs,
            selection,
            nodes_before,
            layers_before: None,
            styles_before: None,
            frames_op,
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
    /// the document's timeline. One entry; `op` carries the cels it restores.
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
        let frames_swap = entry.frames_op.map(|op| op.apply(doc));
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

