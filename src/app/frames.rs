//! The timeline: frame editing, per-canvas cels, playback and the panel's
//! session state.
//!
//! A file becomes an animation when it has more than one frame. Every
//! structural edit moves all canvases' cel lists together and commits ONE
//! `FramesOp` undo entry carrying the cels it touched, so undo restores
//! content and timing together. Playback and the playhead are view state:
//! never saved, never undoable.

use std::time::Instant;

use omaframe::model::{Cel, Frame, FramesOp, LoopMode, Owner, Sel};

use super::*;

/// Frames-per-second bounds the toolbar field accepts.
pub const FPS_MIN: u32 = 1;
pub const FPS_MAX: u32 = 60;
/// Per-frame duration bounds (ms).
pub const FRAME_MS_MIN: i32 = 16;
pub const FRAME_MS_MAX: i32 = 10_000;
/// Longest a single poll may sleep while playing: frames always tick at least
/// this often so a slow frame is still responsive to input.
pub const PLAYBACK_POLL_MAX_MS: u64 = 33;
/// Frames advanced in one tick before the clock is resynced (a suspended
/// terminal must not replay the whole timeline).
const PLAYBACK_MAX_STEPS: u32 = 8;

/// Live playback: the playhead, the elapsed share of the current frame and
/// the clock the last tick was measured from. `dir` is the pingpong
/// direction (1 forward, -1 backward).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Playback {
    pub playing: bool,
    pub frame: u32,
    pub acc_ms: u64,
    pub dir: i32,
    pub last: Option<Instant>,
}

impl Default for Playback {
    fn default() -> Self {
        Self {
            playing: false,
            frame: 0,
            acc_ms: 0,
            dir: 1,
            last: None,
        }
    }
}

/// One inline toolbar field: frames per second, or one frame's duration.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum TimelineEditKind {
    Fps,
    Duration(usize),
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct TimelineEdit {
    pub kind: TimelineEditKind,
    pub buffer: String,
    pub fresh: bool,
}

/// One clickable timeline toolbar control. `Readout` is the frame counter
/// (not a button); the rest run on a press.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum TimelineButton {
    First,
    Prev,
    PlayPause,
    Next,
    Last,
    Readout,
    Fps,
    Loop,
    Add,
    Duplicate,
    Hold,
    Delete,
}

impl TimelineButton {
    pub fn clickable(self) -> bool {
        !matches!(self, Self::Readout)
    }
}

/// One canvas row in the timeline grid (the Layers tree's canvas leaves), or
/// one animated property of a widget (`Track(id, prop)`), indented under it.
#[derive(Clone, PartialEq, Eq, Debug, Hash)]
pub enum TimelineRow {
    Layer(usize),
    Node(u32),
    Track(u32, String),
}

/// What a cel shows in the grid.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum CelMark {
    /// Owns content.
    Own,
    /// Owns an empty canvas (it exists and is blank).
    Empty,
    /// Holds the previous owning frame.
    Hold,
}

impl App {
    /// The timeline is shown when the user opened it, or when the document is
    /// an animation and nobody hid it.
    pub fn timeline_visible(&self) -> bool {
        self.timeline_shown
            .unwrap_or(self.doc.frames.len() > 1)
    }

    pub fn show_timeline(&mut self) {
        self.timeline_shown = Some(true);
        self.set_status("timeline shown");
    }

    pub fn hide_timeline(&mut self) {
        self.pause_playback();
        self.timeline_shown = Some(false);
        self.set_status("timeline hidden");
    }

    pub fn toggle_timeline(&mut self) {
        if self.timeline_visible() {
            self.hide_timeline();
        } else {
            self.show_timeline();
        }
    }

    /// The frame count the toolbar and status line read.
    pub fn frame_count(&self) -> usize {
        self.doc.frames.len()
    }

    /// `1000 / fps`, at least 1 ms: the duration a frame carries when it is
    /// not given its own.
    pub fn nominal_frame_ms(&self) -> u32 {
        (1000 / self.doc.frames.fps.max(1)).max(1)
    }

    /// A frame's own duration; a stored 0 reads as the nominal one.
    pub fn frame_ms(&self, idx: usize) -> u32 {
        self.doc
            .frames
            .frame(idx)
            .map(|f| if f.ms == 0 { self.nominal_frame_ms() } else { f.ms })
            .unwrap_or_else(|| self.nominal_frame_ms())
    }

    /// True when this frame carries a duration of its own.
    pub fn frame_ms_custom(&self, idx: usize) -> bool {
        self.doc
            .frames
            .frame(idx)
            .is_some_and(|f| f.ms != 0 && f.ms != self.nominal_frame_ms())
    }

    /// Canvas rows topmost first: every layer, then its objects with an
    /// interior (indented like the Layers tree), each followed by a row per
    /// animated property.
    pub fn timeline_rows(&self) -> Vec<TimelineRow> {
        let mut rows = Vec::new();
        for idx in (0..self.doc.layers.len()).rev() {
            rows.push(TimelineRow::Layer(idx));
            self.push_timeline_nodes(&mut rows, idx, None);
        }
        rows
    }

    fn push_timeline_nodes(&self, rows: &mut Vec<TimelineRow>, layer: usize, parent: Option<u32>) {
        let mut children: Vec<u32> = self
            .doc
            .nodes
            .iter()
            .filter(|n| n.parent == parent && n.layer == layer)
            .map(|n| n.id)
            .collect();
        children.reverse();
        for id in children {
            if self
                .doc
                .node(id)
                .is_some_and(|n| n.interior_rect().is_some())
            {
                rows.push(TimelineRow::Node(id));
            }
            for prop in self
                .doc
                .node(id)
                .and_then(|n| n.tracks())
                .map(|tracks| tracks.props.keys().cloned().collect::<Vec<_>>())
                .unwrap_or_default()
            {
                rows.push(TimelineRow::Track(id, prop));
            }
            self.push_timeline_nodes(rows, layer, Some(id));
        }
    }

    fn row_owner(&self, row: &TimelineRow) -> Option<Owner> {
        match row {
            TimelineRow::Layer(idx) => Some(Owner::Layer(*idx)),
            TimelineRow::Node(id) => Some(Owner::Interior(*id)),
            TimelineRow::Track(..) => None,
        }
    }

    /// Canvas row under the pointer's active state: the active layer's row,
    /// or the entered object's.
    pub fn timeline_row_active(&self, row: &TimelineRow) -> bool {
        match row {
            TimelineRow::Layer(idx) => self.entered_id().is_none() && *idx == self.doc.active(),
            TimelineRow::Node(id) => self.entered_id() == Some(*id),
            TimelineRow::Track(..) => false,
        }
    }

    /// Label and indentation for a row (two cells per tree depth; a track row
    /// sits one step in from its object and names its property).
    pub fn timeline_row_label(&self, row: &TimelineRow) -> (usize, String) {
        match row {
            TimelineRow::Layer(idx) => (
                0,
                self.doc
                    .layers
                    .get(*idx)
                    .map(|l| l.name.clone())
                    .unwrap_or_default(),
            ),
            TimelineRow::Node(id) => {
                let depth = self.doc.node_depth(*id) + 1;
                (
                    depth.min(4) * 2,
                    self.doc.node(*id).map(Self::node_label).unwrap_or_default(),
                )
            }
            TimelineRow::Track(id, prop) => {
                let depth = self.doc.node_depth(*id) + 1;
                let field = self
                    .doc
                    .node(*id)
                    .map(|node| prop_label(node, prop))
                    .unwrap_or_else(|| prop.clone());
                // A track row nests under its object's canvas row; an object
                // without one is named here instead.
                let label = match self.doc.node(*id) {
                    Some(node) if node.interior_rect().is_none() => {
                        format!("{} {field} ◆", Self::node_label(node))
                    }
                    _ => format!("{field} ◆"),
                };
                ((depth.min(4) * 2) + 2, label)
            }
        }
    }

    /// A canvas's cel on one frame, as the grid draws it; `None` for a track
    /// row, which has no canvas.
    pub fn cel_mark(&self, row: &TimelineRow, frame: usize) -> Option<CelMark> {
        let owner = self.row_owner(row)?;
        Some(match self.doc.cel_at(owner, frame) {
            Cel::Own(layer) => {
                if layer.is_empty() {
                    CelMark::Empty
                } else {
                    CelMark::Own
                }
            }
            Cel::Hold => CelMark::Hold,
        })
    }

    /// Move the playhead (view state: no undo, no dirty). Clamps to the
    /// timeline; pauses playback unless `keep_playing`.
    pub fn set_frame(&mut self, frame: usize) {
        self.set_frame_keep(frame, false);
    }

    fn set_frame_keep(&mut self, frame: usize, keep_playing: bool) {
        if !keep_playing {
            self.pause_playback();
        }
        let max = self.doc.frames.len().saturating_sub(1);
        let frame = frame.min(max) as u32;
        if frame != self.frame && matches!(self.sel, Sel::Cells { .. }) {
            // A cell selection belongs to the frame it was made on.
            self.sel = Sel::None;
            self.history.clear_selection();
            self.sel_epoch = self.sel_epoch.wrapping_add(1);
        }
        self.frame = frame;
        self.playback.frame = frame;
        self.history.touch();
    }

    /// Step the playhead by `dir` frames (no wrap; the transport clamps).
    pub fn step_frame(&mut self, dir: i32) {
        let next = (self.frame as i32 + dir).clamp(0, self.frame_count().saturating_sub(1) as i32);
        self.set_frame(next as usize);
    }

    /// Click a cel: the playhead to that frame and that canvas active. A
    /// track row selects the object that owns it.
    pub fn timeline_pick_canvas(&mut self, row: &TimelineRow, frame: usize) {
        self.set_frame(frame);
        match row {
            TimelineRow::Layer(idx) => {
                if *idx < self.doc.layers.len() {
                    self.jump_to_level(0);
                    self.selected_row = Some(crate::app::TreeRow::Layer(*idx));
                    self.doc.set_active(*idx);
                }
            }
            TimelineRow::Node(id) => {
                self.selected_row = Some(crate::app::TreeRow::Node(*id));
                if !self.enter_node(*id) {
                    self.select_tree_node(*id);
                }
            }
            TimelineRow::Track(id, _) => {
                self.selected_row = Some(crate::app::TreeRow::Node(*id));
                self.select_tree_node(*id);
            }
        }
        self.history.touch();
    }

    /// Invert a cel between own and hold. Own -> hold drops this frame's
    /// content; hold -> own materializes the copy it showed. One entry.
    pub fn toggle_cel(&mut self, row: &TimelineRow, frame: usize) {
        if frame >= self.frame_count() {
            return;
        }
        let Some(owner) = self.row_owner(row) else {
            return;
        };
        let before = self.doc.cel_at(owner, frame);
        let after = match &before {
            Cel::Own(_) => Cel::Hold,
            Cel::Hold => Cel::Own(
                self.doc
                    .canvas(omaframe::model::CanvasId {
                        owner,
                        frame: frame as u32,
                    })
                    .cloned()
                    .unwrap_or_default(),
            ),
        };
        self.doc.set_cel(owner, frame, after.clone());
        self.history.commit_frames(
            FramesOp::Cels {
                entries: vec![(owner, frame, before)],
            },
            self.sel.clone(),
        );
        self.dirty = true;
        self.history.touch();
        let label = self.row_label_for(owner);
        self.set_status(format!(
            "{label} · frame {} {}",
            frame + 1,
            if matches!(after, Cel::Hold) {
                "holds"
            } else {
                "owns its own"
            }
        ));
    }

    fn row_label_for(&self, owner: Owner) -> String {
        match owner {
            Owner::Layer(idx) => self
                .doc
                .layers
                .get(idx)
                .map(|l| l.name.clone())
                .unwrap_or_default(),
            Owner::Interior(id) => self
                .doc
                .node(id)
                .map(Self::node_label)
                .unwrap_or_default(),
        }
    }

    /// Add a frame after the current one; every canvas holds. One entry.
    pub fn add_frame_after_current(&mut self) {
        let at = (self.frame as usize + 1).min(self.frame_count());
        self.insert_frame_at(at, false);
        self.set_status(format!("frame {} added · holds", self.frame + 1));
    }

    /// Insert a hold frame just before the current one, keeping the current
    /// frame's content under the playhead. One entry.
    pub fn insert_hold_before_current(&mut self) {
        let at = self.frame as usize;
        self.insert_frame_at(at, false);
        self.set_frame(at + 1);
        self.set_status(format!("hold frame inserted at {}", at + 1));
    }

    /// Duplicate the current frame after it: every canvas owns a copy of what
    /// it showed. One entry.
    pub fn duplicate_current_frame(&mut self) {
        let at = (self.frame as usize + 1).min(self.frame_count());
        self.insert_frame_at(at, true);
        self.set_status(format!("frame {} duplicated", self.frame + 1));
    }

    /// Insert one frame at `at`; `copy` takes own copies of the current frame's
    /// content, otherwise every canvas holds.
    fn insert_frame_at(&mut self, at: usize, copy: bool) {
        if self.is_drawing() {
            self.end_stroke();
        }
        let frame = Frame::new(self.nominal_frame_ms());
        let owners = self.doc.canvas_owners();
        let cels: Vec<(Owner, Cel)> = owners
            .into_iter()
            .map(|owner| {
                let cel = if copy {
                    Cel::Own(
                        self.doc
                            .canvas(omaframe::model::CanvasId {
                                owner,
                                frame: self.frame,
                            })
                            .cloned()
                            .unwrap_or_default(),
                    )
                } else {
                    Cel::Hold
                };
                (owner, cel)
            })
            .collect();
        self.doc.insert_frame(at, frame.clone(), &cels);
        // Keys are frame-indexed: shift them with the cels; a duplicate also
        // copies the source frame's keys onto the new one.
        self.doc.shift_track_keys(at as u32, 1);
        if copy {
            self.doc.copy_track_keys(self.frame, at as u32);
        }
        let keys = self.doc.track_keys_at(at as u32);
        // The stored op is the inverse: drop the frame and the cels/keys it
        // gained.
        self.history.commit_frames(
            FramesOp::Remove {
                at,
                frame,
                cels,
                keys,
            },
            self.sel.clone(),
        );
        self.dirty = true;
        self.set_frame_keep(at, false);
        self.history.touch();
    }

    /// Delete the current frame. Refused on the last frame; two-step armed
    /// like a layer delete. Undo restores the frame's content.
    pub fn arm_or_delete_frame(&mut self) -> bool {
        let idx = self.frame as usize;
        if self.frame_count() <= 1 {
            self.pending_delete_frame = None;
            self.set_status("can't delete the only frame");
            return false;
        }
        let armed = self.pending_delete_frame == Some(idx)
            && self
                .pending_delete_frame_at
                .is_some_and(|t| t.elapsed().as_millis() < DELETE_ARM_TIMEOUT_MS);
        if !armed {
            self.pending_delete_frame = Some(idx);
            self.pending_delete_frame_at = Some(Instant::now());
            self.set_status(format!("delete frame {:02}? click ✕ again", idx + 1));
            return false;
        }
        self.pending_delete_frame = None;
        self.pending_delete_frame_at = None;
        let Some((frame, cels)) = self.doc.remove_frame(idx) else {
            return false;
        };
        // Keys are frame-indexed: the deleted frame's keys go with it and the
        // later ones shift down, exactly like the cels.
        let keys = self.doc.take_track_keys(idx as u32);
        self.doc.shift_track_keys(idx as u32, -1);
        // The stored op is the inverse: put the frame and its cels/keys back.
        self.history.commit_frames(
            FramesOp::Insert {
                at: idx,
                frame,
                cels,
                keys,
            },
            self.sel.clone(),
        );
        self.dirty = true;
        self.set_frame_keep(idx.min(self.frame_count().saturating_sub(1)), false);
        self.sync_entered();
        self.history.touch();
        self.set_status(format!("frame {:02} deleted", idx + 1));
        true
    }

    pub fn expire_frame_delete(&mut self) {
        if self
            .pending_delete_frame_at
            .is_some_and(|t| t.elapsed().as_millis() >= DELETE_ARM_TIMEOUT_MS)
        {
            self.pending_delete_frame = None;
            self.pending_delete_frame_at = None;
        }
    }

    /// Move a frame (and every canvas's cel) for the drag-reorder. One entry.
    pub fn move_frame(&mut self, from: usize, to: usize) -> bool {
        if !self.doc.move_frame(from, to) {
            return false;
        }
        self.history.commit_frames(
            FramesOp::Move { from: to, to: from },
            self.sel.clone(),
        );
        self.dirty = true;
        self.set_frame_keep(to, false);
        self.history.touch();
        self.set_status(format!("frame {} moved to {}", from + 1, to + 1));
        true
    }

    /// Set the timeline's frame rate. Frames still carrying the old nominal
    /// duration follow it; a frame with its own ms keeps it. One entry.
    pub fn set_fps(&mut self, fps: u32) {
        let fps = fps.clamp(FPS_MIN, FPS_MAX);
        if fps == self.doc.frames.fps {
            return;
        }
        let old_nominal = self.nominal_frame_ms();
        let new_nominal = (1000 / fps).max(1);
        self.commit_timing(&format!("{fps} fps"), |frames| {
            frames.fps = fps;
            for frame in &mut frames.list {
                if frame.ms == 0 || frame.ms == old_nominal {
                    frame.ms = new_nominal;
                }
            }
        });
    }

    pub fn cycle_loop_mode(&mut self) {
        let next = match self.doc.frames.loop_mode {
            LoopMode::Once => LoopMode::Loop,
            LoopMode::Loop => LoopMode::PingPong,
            LoopMode::PingPong => LoopMode::Once,
        };
        self.commit_timing(next.as_str(), |frames| frames.loop_mode = next);
    }

    /// Give one frame a duration of its own. One entry.
    pub fn set_frame_ms(&mut self, idx: usize, ms: u32) {
        let ms = ms.clamp(FRAME_MS_MIN as u32, FRAME_MS_MAX as u32);
        if idx >= self.frame_count() || self.frame_ms(idx) == ms {
            return;
        }
        self.commit_timing(&format!("frame {:02} · {ms} ms", idx + 1), |frames| {
            if let Some(frame) = frames.list.get_mut(idx) {
                frame.ms = ms;
            }
        });
    }

    /// Whole-timing change (fps, loop, one frame's ms) as one FramesOp entry.
    fn commit_timing(&mut self, msg: &str, change: impl FnOnce(&mut omaframe::model::Frames)) {
        let before = self.doc.frames.clone();
        change(&mut self.doc.frames);
        self.history.commit_frames(
            FramesOp::Timeline { frames: before },
            self.sel.clone(),
        );
        self.dirty = true;
        self.history.touch();
        self.set_status(msg);
    }

    // -- inline toolbar fields ------------------------------------------------

    pub fn timeline_edit_active(&self) -> bool {
        self.timeline_edit.is_some()
    }

    pub fn begin_timeline_edit(&mut self, kind: TimelineEditKind) {
        self.pause_playback();
        let buffer = match kind {
            TimelineEditKind::Fps => self.doc.frames.fps.to_string(),
            TimelineEditKind::Duration(idx) => self.frame_ms(idx).to_string(),
        };
        self.timeline_edit = Some(TimelineEdit {
            kind,
            buffer,
            fresh: true,
        });
    }

    pub fn timeline_edit_push(&mut self, c: char) {
        if !c.is_ascii_digit() {
            return;
        }
        let Some(edit) = self.timeline_edit.as_mut() else {
            return;
        };
        if edit.fresh {
            edit.buffer.clear();
            edit.fresh = false;
        }
        if edit.buffer.len() < 6 {
            edit.buffer.push(c);
        }
    }

    pub fn timeline_edit_clear(&mut self) {
        if let Some(edit) = self.timeline_edit.as_mut() {
            edit.buffer.clear();
            edit.fresh = false;
        }
    }

    pub fn timeline_edit_step(&mut self, dir: i32) {
        let Some(edit) = self.timeline_edit.as_ref() else {
            return;
        };
        let (value, min, max) = match edit.kind {
            TimelineEditKind::Fps => (self.doc.frames.fps as i32, FPS_MIN as i32, FPS_MAX as i32),
            TimelineEditKind::Duration(idx) => (
                self.frame_ms(idx).min(FRAME_MS_MAX as u32) as i32,
                FRAME_MS_MIN,
                FRAME_MS_MAX,
            ),
        };
        let next = (value + dir).clamp(min, max);
        if let Some(edit) = self.timeline_edit.as_mut() {
            edit.buffer = next.to_string();
            edit.fresh = false;
        }
    }

    /// Commit the live field (blur, Enter or a press elsewhere keeps it).
    pub fn commit_timeline_edit(&mut self) {
        let Some(edit) = self.timeline_edit.take() else {
            return;
        };
        let value = edit.buffer.parse::<i32>().unwrap_or(0);
        match edit.kind {
            TimelineEditKind::Fps => self.set_fps(value.max(FPS_MIN as i32) as u32),
            TimelineEditKind::Duration(idx) => {
                self.set_frame_ms(idx, value.max(FRAME_MS_MIN) as u32)
            }
        }
    }

    pub fn cancel_timeline_edit(&mut self) {
        self.timeline_edit = None;
    }

    // -- playback -------------------------------------------------------------

    pub fn is_playing(&self) -> bool {
        self.playback.playing
    }

    pub fn toggle_playback(&mut self) {
        if self.playback.playing {
            self.pause_playback();
        } else {
            self.start_playback();
        }
    }

    pub fn start_playback(&mut self) {
        if self.frame_count() < 2 {
            self.set_status("one frame · add a frame to play");
            return;
        }
        self.commit_timeline_edit();
        self.timeline_edit = None;
        self.scrub_drag = false;
        // A finished timeline restarts from the first frame.
        if self.frame as usize + 1 >= self.frame_count() {
            self.frame = 0;
        }
        self.playback = Playback {
            playing: true,
            frame: self.frame,
            acc_ms: 0,
            dir: 1,
            last: None,
        };
        self.set_status(format!(
            "playing · {} fps · {}",
            self.doc.frames.fps,
            self.doc.frames.loop_mode.as_str()
        ));
    }

    pub fn pause_playback(&mut self) {
        if !self.playback.playing {
            return;
        }
        self.playback.playing = false;
        self.playback.last = None;
        self.playback.acc_ms = 0;
        self.set_status(format!("paused at frame {:02}", self.frame + 1));
    }

    /// Advance playback to `now`. Returns true when the frame changed.
    /// Frames are a pure function of the index here: nothing animates on a
    /// clock while playing.
    pub fn tick_playback(&mut self, now: Instant) -> bool {
        if !self.playback.playing {
            return false;
        }
        let Some(elapsed) = self
            .playback
            .last
            .map(|last| now.saturating_duration_since(last).as_millis() as u64)
        else {
            self.playback.last = Some(now);
            return false;
        };
        self.playback.last = Some(now);
        self.playback.acc_ms = self.playback.acc_ms.saturating_add(elapsed);
        let mut steps = 0;
        while self.playback.playing && steps < PLAYBACK_MAX_STEPS {
            let dur = self.frame_ms(self.playback.frame as usize).max(1) as u64;
            if self.playback.acc_ms < dur {
                break;
            }
            self.playback.acc_ms -= dur;
            steps += 1;
            if !self.advance_playback() {
                break;
            }
        }
        if steps >= PLAYBACK_MAX_STEPS {
            self.playback.acc_ms = 0;
        }
        let changed = self.playback.frame != self.frame;
        self.frame = self.playback.frame;
        if changed {
            self.history.touch();
        }
        changed
    }

    /// One frame forward honouring the loop mode; false when playback stopped.
    fn advance_playback(&mut self) -> bool {
        let len = self.frame_count();
        if len < 2 {
            self.playback.playing = false;
            return false;
        }
        let cur = self.playback.frame as i32;
        let next = cur + self.playback.dir;
        if next >= 0 && (next as usize) < len {
            self.playback.frame = next as u32;
            return true;
        }
        match self.doc.frames.loop_mode {
            LoopMode::Once => {
                self.playback.frame = len as u32 - 1;
                self.playback.playing = false;
                false
            }
            LoopMode::Loop => {
                self.playback.frame = if self.playback.dir > 0 { 0 } else { len as u32 - 1 };
                true
            }
            LoopMode::PingPong => {
                self.playback.dir = -self.playback.dir;
                self.playback.frame = (cur + self.playback.dir).clamp(0, len as i32 - 1) as u32;
                true
            }
        }
    }

    /// Poll timeout that wakes the loop in time for the next frame, capped so
    /// input stays responsive. `None` while paused.
    pub fn playback_poll_ms(&self) -> Option<u64> {
        if !self.playback.playing {
            return None;
        }
        let now = Instant::now();
        let elapsed = self
            .playback
            .last
            .map(|last| now.saturating_duration_since(last).as_millis() as u64)
            .unwrap_or(0);
        let dur = self.frame_ms(self.frame as usize).max(1) as u64;
        let left = dur
            .saturating_sub(self.playback.acc_ms)
            .saturating_sub(elapsed)
            .max(1);
        Some(left.min(PLAYBACK_POLL_MAX_MS))
    }

    /// The status-line readout while the timeline plays (and at rest while
    /// the panel is open): `frame 03/08 · 12 fps · loop`.
    pub fn frame_readout(&self) -> String {
        format!(
            "frame {:02}/{:02} · {} fps · {}",
            self.frame + 1,
            self.frame_count(),
            self.doc.frames.fps,
            self.doc.frames.loop_mode.as_str()
        )
    }

    /// Drop the playhead into range and clear panel state after a document
    /// swap, timeline undo or frame removal.
    pub fn sync_timeline(&mut self) {
        let max = self.frame_count().saturating_sub(1);
        if self.frame as usize > max {
            self.frame = max as u32;
        }
        if !self.playback.playing {
            self.playback.frame = self.frame;
        } else if self.playback.frame as usize > max {
            self.playback.frame = max as u32;
            self.frame = max as u32;
        }
        if self.frame_count() <= 1 {
            self.pending_delete_frame = None;
        }
        self.timeline_edit = None;
        self.scrub_drag = false;
        self.reorder_drag = None;
        self.cancel_track_drag();
    }
}

/// Display name of one animated property: its schema label, else its key.
fn prop_label(node: &omaframe::model::Node, prop: &str) -> String {
    omaframe::widgets::fields(node.kind())
        .iter()
        .find(|field| field.key == prop)
        .map(|field| field.label.to_string())
        .unwrap_or_else(|| prop.to_string())
}
