//! Widget entities: arming, stamping, preview and rebake, resize commits and
//! pruning entities whose baked cells have been erased.

use omaframe::model::{Cell, Widget};

use super::*;

/// Widget span cap: crafted `.oframe` files can carry absurd widget rects;
/// scanning/erasing more than this many cells per axis is refused so a load
/// can never allocate unbounded memory or loop for seconds.
pub const MAX_WIDGET_SPAN: u32 = 4096;

impl App {
    /// Topmost widget entity containing `(x, y)`, if any.
    pub fn widget_at(&self, x: i32, y: i32) -> Option<usize> {
        // `Rect::contains` is i64-based, so a crafted huge rect cannot wrap.
        self.doc
            .widgets
            .iter()
            .rposition(|w| w.rect.contains(x, y))
    }

    /// The selected widget, when the live selection is exactly its rect.
    pub(super) fn selected_widget_for(&self, sel: &Rect) -> Option<usize> {
        self.selected_widget.filter(|idx| {
            self.doc
                .widgets
                .get(*idx)
                .is_some_and(|w| w.rect == *sel)
        })
    }

    /// Palette label → catalog kind + optional style. The Widgets panel
    /// lists state variants (`button-focused`, `radio-on`) that the catalog
    /// models as styles of one kind (`assets/widgets.toml`).
    fn widget_variant(label: &str) -> Option<(&str, Option<&str>)> {
        let mapped = match label {
            "button-focused" => Some(("button", Some("focused"))),
            "radio-on" => Some(("radio", Some("on"))),
            "radio-off" => Some(("radio", Some("off"))),
            "checkbox-on" => Some(("checkbox", Some("checked"))),
            "checkbox-off" => Some(("checkbox", Some("unchecked"))),
            _ => None,
        };
        mapped.or_else(|| omaframe::widgets::spec(label).map(|_| (label, None)))
    }

    /// Armed kind's catalog name (variants resolve to their base kind).
    fn widget_base(label: &str) -> &str {
        Self::widget_variant(label).map(|(k, _)| k).unwrap_or(label)
    }

    /// Stamp rect for an anchor→cursor drag: a click falls back to the
    /// catalog default size, and the result grows right/down to the kind's
    /// minimum (a 2×1 panel would bake a broken widget).
    pub(super) fn stamp_rect(anchor: (i32, i32), cursor: (i32, i32), label: &str) -> Rect {
        let kind = Self::widget_base(label);
        let mut r = Rect::from_points(anchor.0, anchor.1, cursor.0, cursor.1);
        if r.w <= 1 && r.h <= 1 {
            if let Some(spec) = omaframe::widgets::spec(kind) {
                r = Rect::new(anchor.0, anchor.1, spec.default_w, spec.default_h);
            }
        }
        let (min_w, min_h) = omaframe::widgets::min_size(kind);
        r.w = r.w.max(min_w);
        r.h = r.h.max(min_h);
        r
    }

    /// Arm a widget kind from the Widgets tab: the next canvas drag stamps
    /// it (click = default size). Shift keeps it armed for repeats.
    pub fn arm_widget(&mut self, kind: &str) {
        if Self::widget_variant(kind).is_none() {
            // Never leave a previous kind armed behind a failed lookup.
            self.pending_widget = None;
            self.set_status(format!("widget '{kind}': unknown kind"));
            return;
        }
        self.pending_widget = Some(kind.to_string());
        self.set_status(format!(
            "widget '{kind}': drag on canvas to stamp (Shift keeps it armed)"
        ));
    }

    /// Begin a widget stamp drag at a document cell. `keep_armed` (Shift)
    /// leaves the kind armed for another stamp.
    pub fn start_stamp(&mut self, x: i32, y: i32, keep_armed: bool) {
        let Some(kind) = self.pending_widget.clone() else {
            return;
        };
        if !keep_armed {
            self.pending_widget = None;
        }
        let (x, y) = self.resolve_guard(x, y);
        self.cursor = (x, y);
        self.clamp_cursor();
        // Snapshot the selection for the stamp's undo entry.
        self.gesture_sel = self.history.selection();
        self.anchor = Some((x, y));
        self.drawing = true;
        self.scratch.clear();
        self.select_drag = Some(SelectDrag::Stamp { kind });
        self.history.clear_selection();
        self.clear_cell_selection();
        self.selected_widget = None;
        self.update_stamp(x, y);
    }

    /// Rebuild the stamp preview for `kind` over the anchor→cursor rect.
    /// Clicks (1×1) fall back to the catalog default size.
    pub(super) fn update_stamp(&mut self, x: i32, y: i32) {
        let Some(SelectDrag::Stamp { kind }) = self.select_drag.clone() else {
            return;
        };
        let Some(a) = self.anchor else { return };
        self.cursor = (x, y);
        let r = Self::stamp_rect(a, (x, y), &kind);
        self.scratch = self.bake_widget_layer(&kind, &r);
    }

    /// Bake a palette label into a scratch layer over `r` with the current
    /// pots. Variants bake their base kind in the mapped style.
    fn bake_widget_layer(&self, label: &str, r: &Rect) -> Layer {
        let Some((kind, style)) = Self::widget_variant(label) else {
            return Layer::new();
        };
        let spec = match omaframe::widgets::spec(kind) {
            Some(s) => s,
            None => return Layer::new(),
        };
        let style = style
            .map(str::to_string)
            .or_else(|| spec.styles.first().cloned())
            .unwrap_or_default();
        let baked = omaframe::widgets::bake(
            kind,
            r.w,
            r.h,
            &spec.label,
            &style,
            self.ink(),
            self.bg.clone(),
        )
        .unwrap_or_default();
        let mut layer = Layer::new();
        for ((dx, dy), cell) in baked {
            layer.set(r.x + dx, r.y + dy, cell);
        }
        layer
    }

    /// Preview layer for resizing widget `idx` to `r` (own colors, never the
    /// pots — resize must not recolor).
    pub(super) fn bake_widget_preview(&self, idx: usize, r: &Rect) -> Layer {
        let (kind, label, style, fg, bg) = match self.doc.widgets.get(idx) {
            Some(w) => {
                let (fg, bg) = self.widget_colors(idx);
                (w.kind.clone(), w.label.clone(), w.style.clone(), fg, bg)
            }
            None => return Layer::new(),
        };
        let baked = omaframe::widgets::bake(&kind, r.w, r.h, &label, &style, fg, bg)
            .unwrap_or_default();
        let mut layer = Layer::new();
        for ((dx, dy), cell) in baked {
            layer.set(r.x + dx, r.y + dy, cell);
        }
        layer
    }

    /// Commit a finished stamp: one undo entry for cells + widget entity.
    /// An empty bake pushes nothing (no cell-less entity, no undo entry).
    pub(super) fn commit_stamp(&mut self, palette: String, r: Rect) {
        let Some((kind, style)) = Self::widget_variant(&palette) else {
            self.set_status(format!("widget '{palette}': unknown kind"));
            return;
        };
        let Some(spec) = omaframe::widgets::spec(kind) else {
            self.set_status(format!("widget '{palette}': unknown kind"));
            return;
        };
        let patch = self.bake_widget_layer(&palette, &r);
        if patch.is_empty() {
            self.set_status(format!("widget '{palette}': nothing to stamp"));
            return;
        }
        let style = style
            .map(str::to_string)
            .or_else(|| spec.styles.first().cloned())
            .unwrap_or_default();
        let widgets_before = Some(self.doc.widgets.clone());
        let rect = Rect::new(r.x, r.y, r.w.max(1), r.h.max(1));
        self.doc.widgets.push(Widget {
            kind: kind.to_string(),
            rect,
            label: spec.label.clone(),
            style,
        });
        let idx = self.doc.widgets.len() - 1;
        let layer_idx = self.doc.active;
        if self.history.commit_full(
            &mut self.doc,
            layer_idx,
            &patch,
            self.gesture_sel,
            widgets_before,
        ) {
            self.dirty = true;
        }
        self.history.set_selection(Some(rect));
        self.selected_widget = Some(idx);
        self.set_status(format!("stamped {kind} {}x{}", rect.w, rect.h));
    }

    /// Non-transparent active-layer cells of the widget's current bake, used
    /// to erase exactly the widget on move/resize.
    pub(super) fn widget_baked_cells(&self, idx: usize) -> Vec<((i32, i32), Cell)> {
        let Some(w) = self.doc.widgets.get(idx) else {
            return Vec::new();
        };
        // Guard crafted/huge widget rects: never scan an unbounded area.
        if w.rect.w > MAX_WIDGET_SPAN || w.rect.h > MAX_WIDGET_SPAN {
            return Vec::new();
        }
        let layer = self.doc.active_layer();
        let mut out = Vec::new();
        let x1 = w.rect.right();
        let y1 = w.rect.bottom();
        let mut y = w.rect.y;
        while y <= y1 {
            let mut x = w.rect.x;
            while x <= x1 {
                if let Some(c) = layer.get(x, y) {
                    out.push(((x, y), c));
                }
                if x == i32::MAX {
                    break;
                }
                x += 1;
            }
            if y == i32::MAX {
                break;
            }
            y += 1;
        }
        out
    }

    /// Drop widget entities whose painted cells `patch` erases entirely.
    /// Returns the pre-prune list for the undo entry (`None` when nothing
    /// was removed). Cell-less entities and crafted huge rects are kept.
    pub(super) fn prune_erased_widgets(&mut self, patch: &Layer) -> Option<Vec<Widget>> {
        if self.doc.widgets.is_empty() {
            return None;
        }
        let mut kept: Vec<Widget> = Vec::with_capacity(self.doc.widgets.len());
        let mut removed = false;
        for idx in 0..self.doc.widgets.len() {
            let cells = self.widget_baked_cells(idx);
            let gone = !cells.is_empty()
                && cells.iter().all(|((x, y), _)| {
                    patch
                        .get_raw(*x, *y)
                        .is_some_and(|p| p.is_transparent())
                });
            if gone {
                removed = true;
            } else {
                kept.push(self.doc.widgets[idx].clone());
            }
        }
        if !removed {
            return None;
        }
        // Entity indices shifted: selections backed by them are stale.
        self.selected_widget = None;
        self.sel_widgets.clear();
        Some(std::mem::replace(&mut self.doc.widgets, kept))
    }

    /// Colors for re-baking widget `idx`: first baked cell's pots, else the
    /// current pots.
    fn widget_colors(&self, idx: usize) -> (PaintColor, Option<PaintColor>) {
        if let Some((_, c)) = self.widget_baked_cells(idx).into_iter().next() {
            (c.fg, c.bg)
        } else {
            (self.ink(), self.bg.clone())
        }
    }

    /// Resize rect for a widget handle drag. `shift` square-constrains
    /// corners; single-row kinds lock the vertical span. Minimums come from
    /// the widget catalog so a shrink cannot flatten the widget.
    pub(super) fn widget_resize_rect(
        start: &Rect,
        kind: &str,
        corner: Handle,
        cursor: (i32, i32),
        square: bool,
    ) -> Rect {
        let (min_w, min_h) = omaframe::widgets::min_size(kind);
        let single_row = omaframe::widgets::spec(kind).is_some_and(|s| s.default_h <= 1);
        Self::resize_rect_fixed(
            start,
            corner,
            cursor,
            square,
            min_w,
            min_h,
            single_row,
        )
    }

    /// Erase exactly the cells `bake` painted at `rect`, never neighbours.
    fn erase_baked(
        &self,
        patch: &mut Layer,
        bake: &[((i32, i32), Cell)],
        rect: &Rect,
    ) {
        let layer = self.doc.active_layer();
        for ((dx, dy), cell) in bake {
            let (x, y) = (rect.x + dx, rect.y + dy);
            if layer.get(x, y).is_some_and(|c| c == *cell) {
                patch.set(x, y, Cell::erased());
            }
        }
    }

    /// Commit a widget corner resize: erase the old bake exactly, bake the
    /// new rect with the widget's own colors.
    pub(super) fn commit_widget_resize(&mut self, idx: usize, r: Rect) {
        let (kind, label, style, old_rect) = match self.doc.widgets.get(idx) {
            Some(w) => (
                w.kind.clone(),
                w.label.clone(),
                w.style.clone(),
                w.rect,
            ),
            None => return,
        };
        // A no-op resize must not touch history: a pure handle click cannot
        // wipe the redo stack.
        if r == old_rect {
            return;
        }
        let (fg, bg) = self.widget_colors(idx);
        let widgets_before = Some(self.doc.widgets.clone());
        let old_bake = omaframe::widgets::bake(
            &kind,
            old_rect.w,
            old_rect.h,
            &label,
            &style,
            fg.clone(),
            bg.clone(),
        )
        .unwrap_or_default();
        let mut patch = Layer::new();
        self.erase_baked(&mut patch, &old_bake, &old_rect);
        let new_bake = omaframe::widgets::bake(
            &kind, r.w, r.h, &label, &style, fg, bg,
        )
        .unwrap_or_default();
        for ((dx, dy), cell) in new_bake {
            patch.set(r.x + dx, r.y + dy, cell);
        }
        if let Some(w) = self.doc.widgets.get_mut(idx) {
            w.rect = Rect::new(r.x, r.y, r.w.max(1), r.h.max(1));
        }
        let layer_idx = self.doc.active;
        if self.history.commit_full(
            &mut self.doc,
            layer_idx,
            &patch,
            self.gesture_sel,
            widgets_before,
        ) {
            self.dirty = true;
        }
        // The widget may have been undone mid-drag: use `get` so a stale
        // drag id cleanly no-ops.
        let Some(rect) = self.doc.widgets.get(idx).map(|w| w.rect) else {
            return;
        };
        self.history.set_selection(Some(rect));
        self.selected_widget = Some(idx);
        self.set_status(format!("resized {}x{}", rect.w, rect.h));
    }

    pub fn scroll_widgets(&mut self, dir: i32, total_rows: usize, visible: usize) {
        Self::scroll_rows(&mut self.widgets_scroll, dir, total_rows, visible);
    }

    /// Arm the next/previous widget kind (Space then stamps at the cursor).
    pub fn cycle_widget_kind(&mut self, dir: i32) {
        let kinds: Vec<String> = widget_kinds()
            .into_iter()
            .filter(|k| Self::widget_variant(k).is_some())
            .collect();
        if kinds.is_empty() {
            return;
        }
        let n = kinds.len() as i32;
        let cur = self
            .pending_widget
            .as_ref()
            .and_then(|k| kinds.iter().position(|x| x == k))
            .map(|i| i as i32);
        let next = match cur {
            Some(i) => (i + dir).rem_euclid(n) as usize,
            None => {
                if dir < 0 {
                    kinds.len() - 1
                } else {
                    0
                }
            }
        };
        self.pending_widget = Some(kinds[next].clone());
        self.set_status(format!("widget '{}': Space stamps it", kinds[next]));
    }

    /// Stamp the armed widget at the cursor (default size).
    pub fn stamp_armed_widget_at_cursor(&mut self) {
        if self.pending_widget.is_none() {
            self.set_status("no widget armed (use options > widget, or the Widgets panel)");
            return;
        }
        let (x, y) = self.cursor;
        self.start_stamp(x, y, false);
        self.end_stroke();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::test_support::*;

    #[test]
    fn stamp_places_widget_in_one_undo_entry() {
        let mut app = App::new(test_doc(), None);
        app.set_tool(Tool::Select);
        app.arm_widget("button");
        assert_eq!(app.pending_widget, Some("button".to_string()));
        app.start_stamp(0, 0, false);
        assert!(app.pending_widget.is_none(), "disarmed after stamp");
        app.update_stroke(11, 0, false);
        let before = app.history.undo_len();
        app.end_stroke();
        assert_eq!(app.history.undo_len(), before + 1, "single entry");
        assert_eq!(app.doc.widgets.len(), 1);
        let w = &app.doc.widgets[0];
        assert_eq!(w.kind, "button");
        assert_eq!((w.rect.x, w.rect.y, w.rect.w), (0, 0, 12));
        assert!(app.doc.cell(0, 0).is_some());
        assert_eq!(app.doc.cell(0, 0).unwrap().ch, "[");
        assert_eq!(app.history.selection(), Some(w.rect));
        assert_eq!(app.selected_widget, Some(0));
        // A click (no drag) falls back to the catalog default size, and
        // Shift keeps the kind armed.
        let mut app2 = App::new(test_doc(), None);
        app2.arm_widget("checkbox");
        app2.start_stamp(5, 5, false);
        app2.end_stroke();
        assert_eq!(
            (app2.doc.widgets[0].rect.w, app2.doc.widgets[0].rect.h),
            (9, 1)
        );
        let mut app3 = App::new(test_doc(), None);
        app3.arm_widget("close");
        app3.start_stamp(0, 0, true);
        app3.end_stroke();
        assert_eq!(app3.pending_widget, Some("close".to_string()));
        // Undo removes cells AND the entity together.
        app.undo();
        assert!(app.doc.widgets.is_empty());
        assert_eq!(app.doc.cell(0, 0), None);
        app.redo();
        assert_eq!(app.doc.widgets.len(), 1);
        assert!(app.doc.cell(0, 0).is_some());
    }

    #[test]
    fn widget_resize_rebakes_and_moves_track_rect() {
        let mut app = App::new(test_doc(), None);
        app.set_tool(Tool::Select);
        app.arm_widget("button");
        app.start_stamp(0, 0, false);
        app.update_stroke(7, 0, false);
        app.end_stroke();
        assert_eq!(app.selected_widget, Some(0));
        let r = app.doc.widgets[0].rect;
        app.start_stroke(r.x + r.w as i32 - 1, r.y + r.h as i32 - 1, false);
        app.update_stroke(11, 0, false);
        let undo_before = app.history.undo_len();
        app.end_stroke();
        assert_eq!(app.history.undo_len(), undo_before + 1, "single entry");
        assert_eq!(app.doc.widgets[0].rect.w, 12);
        let r = app.doc.widgets[0].rect;
        app.start_stroke(r.x + 2, r.y, false);
        app.update_stroke(r.x + 4, r.y + 2, false);
        app.end_stroke();
        assert_eq!(app.doc.widgets[0].rect.x, r.x + 2);
        assert_eq!(app.doc.widgets[0].rect.y, r.y + 2);
        assert_eq!(app.history.selection(), Some(app.doc.widgets[0].rect));
        app.undo();
        assert_eq!(app.doc.widgets[0].rect, r, "undo restores rect");
    }
}
