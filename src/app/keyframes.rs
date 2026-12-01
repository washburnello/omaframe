//! Keyframe editing: the inspector's per-field diamond, the timeline's track
//! rows, and the one-entry commits behind them.
//!
//! A property with a track shows values sampled at the playhead; its key at
//! the current frame is what an inspector edit writes. A track is created by
//! keying a field and disappears with its last key. Every edit here funnels
//! through [`App::widget_edit`], so one press or one drag is one undo entry.

use omaframe::model::{Interp, Node, Tracks};
use omaframe::widgets::Field;

use super::*;

/// What an animatable field's diamond says at the current frame.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum KeyMark {
    /// No track on this property.
    Untracked,
    /// The property is animated and has a key exactly here.
    Key,
    /// The property is animated but holds from another frame.
    Animated,
}

/// A key being dragged along a track row. `before` is the document snapshot
/// the release commits as one entry; the drag itself previews live.
#[derive(Clone, Debug)]
pub struct KeyDrag {
    pub row: TimelineRow,
    /// The frame the key sits on right now.
    pub current: usize,
    pub before: Vec<Node>,
}

impl App {
    /// True when the UI offers keyframes: the document is an animation, or
    /// the timeline is open on a one-frame document.
    pub fn frames_ui(&self) -> bool {
        self.doc.frames.len() > 1 || self.timeline_visible()
    }

    /// True when `row` is a property track rather than a canvas.
    pub fn track_row(row: &TimelineRow) -> bool {
        matches!(row, TimelineRow::Track(..))
    }

    /// Diamond state for one field row of the inspected widget.
    pub fn field_key_mark(&self, field: &Field) -> KeyMark {
        let Some(widget) = self.inspected_widget() else {
            return KeyMark::Untracked;
        };
        if widget.anim.key_at(field.key, self.frame) {
            KeyMark::Key
        } else if widget.anim.animated(field.key) {
            KeyMark::Animated
        } else {
            KeyMark::Untracked
        }
    }

    /// The interpolation of an Int field's track; `None` when it has none.
    pub fn field_interp(&self, field: &Field) -> Option<Interp> {
        if !matches!(field.ty, omaframe::widgets::FieldType::Int { .. }) {
            return None;
        }
        self.inspected_widget()?
            .anim
            .get(field.key)
            .map(|track| track.interp)
    }

    /// Click the diamond: key the property here with the value it shows, or
    /// drop its key here (the track goes with its last key).
    pub fn toggle_field_key(&mut self, field: &'static Field) {
        self.commit_inspector_edit();
        let Some(id) = self.inspected_widget_id() else {
            return;
        };
        let frame = self.frame;
        let Some(widget) = self.inspected_widget() else {
            return;
        };
        let keyed = widget.anim.key_at(field.key, frame);
        let value = widget.prop_at(field.key, frame);
        let created = !widget.anim.animated(field.key);
        if keyed {
            if !self.widget_edit(id, |widget| {
                widget.anim.remove_key(field.key, frame);
            }) {
                return;
            }
            let left = self
                .inspected_widget()
                .is_some_and(|w| w.anim.animated(field.key));
            self.set_status(format!(
                "{} · key removed at frame {:02}{}",
                field.label,
                frame + 1,
                if left { "" } else { " · track dropped" }
            ));
            return;
        }
        let Some(value) = value else {
            return;
        };
        if !self.widget_edit(id, |widget| {
            widget.anim.set_key(field.key, frame, value);
        }) {
            return;
        }
        self.set_status(format!(
            "{} · key at frame {:02}{}",
            field.label,
            frame + 1,
            if created { " · track created" } else { "" }
        ));
    }

    /// Flip one Int track between hold and linear.
    pub fn cycle_field_interp(&mut self, field: &'static Field) {
        self.commit_inspector_edit();
        let Some(id) = self.inspected_widget_id() else {
            return;
        };
        let Some(mut next) = self.field_interp(field) else {
            return;
        };
        let changed = self.widget_edit(id, |widget| {
            if let Some(interp) = widget.anim.cycle_interp(field.key) {
                next = interp;
            }
        });
        if changed {
            self.set_status(format!("{} · {}", field.label, next.as_str()));
        }
    }

    /// One widget-track mutation as one undo entry; true when it landed.
    fn track_edit<F: FnOnce(&mut Tracks)>(&mut self, id: u32, f: F) -> bool {
        self.widget_edit(id, |widget| f(&mut widget.anim))
    }

    /// Key frames of a track row, ascending; empty for a canvas row.
    pub fn track_key_frames(&self, row: &TimelineRow) -> Vec<u32> {
        let TimelineRow::Track(id, prop) = row else {
            return Vec::new();
        };
        self.doc
            .node(*id)
            .and_then(|node| node.tracks())
            .map(|tracks| tracks.key_frames(prop))
            .unwrap_or_default()
    }

    /// Press on a track cell: the playhead moves there and, when the cell
    /// holds a key, that key starts a drag.
    pub fn track_press(&mut self, row: TimelineRow, frame: usize) {
        self.set_frame(frame);
        if !matches!(row, TimelineRow::Track(..)) {
            return;
        }
        if !self.track_key_frames(&row).contains(&(frame as u32)) {
            return;
        }
        self.key_drag = Some(KeyDrag {
            row,
            current: frame,
            before: self.doc.nodes.clone(),
        });
    }

    /// Drag a pressed key to `frame`. Refused onto a frame that already holds
    /// a key, so a collision never destroys one silently.
    pub fn track_drag(&mut self, frame: usize) -> bool {
        let Some(drag) = self.key_drag.as_ref() else {
            return false;
        };
        let TimelineRow::Track(id, prop) = &drag.row else {
            return false;
        };
        let (id, prop) = (*id, prop.clone());
        let from = drag.current;
        if from == frame {
            return false;
        }
        let moved = self
            .doc
            .node_mut(id)
            .and_then(|node| node.widget_body_mut())
            .map(|widget| widget.anim.move_key(&prop, from as u32, frame as u32))
            .unwrap_or(false);
        if !moved {
            return false;
        }
        if let Some(drag) = self.key_drag.as_mut() {
            drag.current = frame;
        }
        self.history.touch();
        self.dirty = true;
        true
    }

    /// Release a dragged key: one undo entry covering the whole drag.
    pub fn track_release(&mut self) -> bool {
        let Some(drag) = self.key_drag.take() else {
            return false;
        };
        if drag.before == self.doc.nodes {
            return false;
        }
        self.history.commit_multi(
            &mut self.doc,
            &[],
            self.sel.clone(),
            Some(drag.before),
            self.frame,
        );
        self.dirty = true;
        self.history.touch();
        if let TimelineRow::Track(_, prop) = &drag.row {
            self.set_status(format!(
                "{prop} · key moved to frame {:02}",
                drag.current + 1
            ));
        }
        true
    }

    /// Drop a track's key at `frame` (right-click). One entry.
    pub fn track_delete_key(&mut self, row: &TimelineRow, frame: usize) {
        let TimelineRow::Track(id, prop) = row else {
            return;
        };
        let (id, prop) = (*id, prop.clone());
        let keyed = self.doc.node(id).is_some_and(|node| {
            node.tracks()
                .is_some_and(|tracks| tracks.key_at(&prop, frame as u32))
        });
        if !keyed {
            return;
        }
        self.set_frame(frame);
        if !self.track_edit(id, |anim| {
            anim.remove_key(&prop, frame as u32);
        }) {
            return;
        }
        self.set_status(format!("{prop} · key removed at frame {:02}", frame + 1));
    }

    /// Abandon a key drag (document swap): restore the snapshot it held.
    pub fn cancel_track_drag(&mut self) {
        if let Some(drag) = self.key_drag.take() {
            self.doc.nodes = drag.before;
            self.history.touch();
        }
    }
}
