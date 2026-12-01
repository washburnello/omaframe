//! Widget objects: arming, stamping, resize previews, flattening and the
//! create/delete helpers shared with selection gestures.

use omaframe::model::{PropValue, Rect, Sel, WidgetInstance};
use omaframe::widgets;

use super::*;

/// Tallest snippet the Widgets panel draws under an entry's title.
pub const SNIPPET_MAX_H: u32 = 4;

/// One Widgets-panel list row: a category header, a kind's title row, one of
/// its snippet rows, or the divider between entries.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WidgetsRow {
    Header(String),
    Kind(String),
    /// `(kind, snippet row)` — part of that kind's entry.
    Snippet(String, u16),
    Divider,
}

/// Leaf controls whose art reads at the catalog width instead of filling a
/// wider box.
fn natural_width(kind: &str) -> bool {
    matches!(
        kind,
        "button" | "checkbox" | "radio" | "toggle" | "dropdown" | "spinner" | "scrollbar"
    )
}

/// A Widgets-list window: the rows plus the start offset render, hit-testing,
/// the wheel and the bar all agree on. The start never lands on an entry
/// divider, so the list never opens with a rule under the search divider.
pub struct WidgetsWindow {
    pub rows: Vec<WidgetsRow>,
    pub start: usize,
}

/// One scroll notch from `from` in `step` direction, stepping past offsets
/// that would open the window on a divider.
fn widgets_step(rows: &[WidgetsRow], from: usize, step: i32, max: usize) -> usize {
    let mut target = from;
    loop {
        let next = if step < 0 {
            if target == 0 {
                break;
            }
            target - 1
        } else {
            if target >= max {
                break;
            }
            target + 1
        };
        target = next;
        if rows.get(target) != Some(&WidgetsRow::Divider) {
            break;
        }
    }
    target
}

/// Clamp `requested` into the scroll range, then step past a leading divider.
/// A divider at the maximum offset advances one more row, so the last entry
/// stays reachable (the window simply ends one row earlier).
fn widgets_window_start(rows: &[WidgetsRow], requested: usize, visible: usize) -> usize {
    let total = rows.len();
    let max = total.saturating_sub(visible.max(1));
    let mut start = requested.min(max);
    while start + 1 < total && rows[start] == WidgetsRow::Divider {
        start += 1;
    }
    start
}

impl App {
    /// Active built-in widget kinds in panel order.
    fn widget_kind_list() -> Vec<String> {
        widgets::kinds().iter().map(|k| k.key.to_string()).collect()
    }

    /// Filtered Widgets-panel rows: category headers over the built-in kinds
    /// and the current style's freeform widgets, in registry order. Freeform
    /// widgets follow, grouped by their own category then name.
    pub fn widgets_rows(&self) -> Vec<WidgetsRow> {
        let query = self.widgets_search.trim().to_lowercase();
        let style = self.current_style();
        let mut entries: Vec<(String, String, String)> = widgets::kinds()
            .iter()
            .map(|k| {
                (
                    widgets::category(k.key).to_string(),
                    k.key.to_string(),
                    k.key.to_string(),
                )
            })
            .collect();
        let mut custom: Vec<(String, String)> = style
            .widgets
            .iter()
            .map(|(name, def)| (def.category.clone(), name.clone()))
            .collect();
        custom.sort();
        entries.extend(custom.into_iter().map(|(category, name)| {
            (
                category,
                widgets::freeform::kind_for(&name),
                name,
            )
        }));
        let mut rows = Vec::new();
        let mut current = String::new();
        let mut first = true;
        for (category, kind, label) in entries {
            let matches = query.is_empty()
                || label.to_lowercase().contains(&query)
                || kind.to_lowercase().contains(&query)
                || category.to_lowercase().contains(&query);
            if !matches {
                continue;
            }
            // One divider between blocks, never doubled and never in front of
            // the first one (the search row's divider is already there).
            if !first {
                rows.push(WidgetsRow::Divider);
            }
            if category != current {
                rows.push(WidgetsRow::Header(category.clone()));
                current = category;
            }
            rows.push(WidgetsRow::Kind(kind.clone()));
            for row in 0..self.widget_snippet_h(&kind) {
                rows.push(WidgetsRow::Snippet(kind.clone(), row));
            }
            first = false;
        }
        rows
    }

    /// Rows an entry's snippet occupies: the kind's default height capped at
    /// [`SNIPPET_MAX_H`], raised to its minimum (also capped) when the kind
    /// can stretch vertically, so frames still close at snippet size.
    pub fn widget_snippet_h(&self, kind: &str) -> u16 {
        let ((_, def_h), (_, min_h), _, stretch_y) = self.kind_geometry(kind);
        let want = def_h.min(SNIPPET_MAX_H);
        let h = if stretch_y {
            want.max(min_h.min(SNIPPET_MAX_H))
        } else {
            want
        };
        h.max(1) as u16
    }

    /// Snippet width: the panel's content width for kinds that fill a box, the
    /// catalog/drawn width (left-aligned, clipped to the panel) for leaf
    /// controls and freeform widgets without repeat columns.
    pub fn widget_snippet_w(&self, kind: &str, content_w: usize) -> u32 {
        let ((def_w, _), _, stretch_x, _) = self.kind_geometry(kind);
        let natural = !stretch_x || natural_width(kind);
        let w = if natural { def_w } else { content_w as u32 };
        w.clamp(1, content_w.max(1) as u32)
    }

    /// The Widgets list's current window: rows plus the shared start offset.
    pub fn widgets_window(&self, visible: usize) -> WidgetsWindow {
        let rows = self.widgets_rows();
        let start = widgets_window_start(&rows, self.widgets_scroll, visible);
        WidgetsWindow { rows, start }
    }

    /// Store a requested list offset, normalized so the window never opens on
    /// a divider.
    pub fn set_widgets_scroll(&mut self, requested: usize, visible: usize) {
        let rows = self.widgets_rows();
        self.widgets_scroll = widgets_window_start(&rows, requested, visible);
    }

    /// Scroll the armed entry's title row into the visible window.
    pub fn reveal_armed_widget(&mut self) {
        let Some(kind) = self.pending_widget.clone() else {
            return;
        };
        let visible = self.widgets_visible.max(1);
        let rows = self.widgets_rows();
        let Some(idx) = rows
            .iter()
            .position(|r| matches!(r, WidgetsRow::Kind(k) if *k == kind))
        else {
            return;
        };
        let start = self.widgets_scroll;
        let target = if idx < start {
            idx
        } else if idx >= start + visible {
            idx + 1 - visible
        } else {
            start
        };
        self.widgets_scroll = widgets_window_start(&rows, target, visible);
    }

    pub fn focus_widgets_search(&mut self) {
        if self.template.is_some() {
            self.set_status("style template · the slot panel owns this box · Ctrl-S saves");
            return;
        }
        if self.inspected_widget_id().is_some() {
            self.set_status("widget search · clear the selection to filter the list");
            return;
        }
        self.widgets_search_focused = true;
        self.set_status("widget search · type to filter · Esc clears");
    }

    pub fn unfocus_widgets_search(&mut self) {
        self.widgets_search_focused = false;
    }

    pub fn clear_widgets_search(&mut self) {
        self.widgets_search.clear();
        self.widgets_search_focused = false;
        self.widgets_scroll = 0;
    }

    pub fn push_widgets_search(&mut self, c: char) {
        if !c.is_control() {
            self.widgets_search.push(c);
            self.widgets_scroll = 0;
        }
    }

    pub fn pop_widgets_search(&mut self) {
        self.widgets_search.pop();
        self.widgets_scroll = 0;
    }

    /// Default and minimum `(w, h)` plus the stretchable axes for a kind under
    /// one style (freeform sizes come from that style's definition).
    pub(super) fn kind_geometry_in(
        &self,
        kind: &str,
        style: &str,
    ) -> ((u32, u32), (u32, u32), bool, bool) {
        if let Some(def) = self.style_for_name(style).freeform(kind) {
            return (def.default_size(), def.min_size(), def.stretches_x(), def.stretches_y());
        }
        (
            widgets::default_size(kind),
            widgets::min_size(kind),
            true,
            widgets::resizes_vertically(kind),
        )
    }

    /// [`kind_geometry_in`] in the picker's style.
    pub(super) fn kind_geometry(&self, kind: &str) -> ((u32, u32), (u32, u32), bool, bool) {
        self.kind_geometry_in(kind, &self.widget_style)
    }

    /// Stamp rect for an anchor→cursor drag: a click falls back to the
    /// widget's default size, and the result grows right/down to its minimum.
    pub(super) fn stamp_rect(&self, anchor: (i32, i32), cursor: (i32, i32), kind: &str) -> Rect {
        let mut r = Rect::from_points(anchor.0, anchor.1, cursor.0, cursor.1);
        let ((def_w, def_h), (min_w, min_h), _, _) = self.kind_geometry(kind);
        if r.w <= 1 && r.h <= 1 {
            r = Rect::new(anchor.0, anchor.1, def_w, def_h);
        }
        r.w = r.w.max(min_w);
        r.h = r.h.max(min_h);
        r
    }

    /// Arm a widget kind from the Widgets tab: the next canvas drag stamps
    /// it (click = default size). Shift keeps it armed for repeats.
    pub fn arm_widget(&mut self, kind: &str) {
        if self.builder.is_some() {
            self.set_status("widget builder · draw the art · Ctrl-S saves the widget");
            return;
        }
        if self.template.is_some() {
            self.set_status("style template · draw with the normal tools · Ctrl-S saves the style");
            return;
        }
        if widgets::kind_for(kind).is_none() && self.current_style().freeform(kind).is_none() {
            // Never leave a previous kind armed behind a failed lookup.
            self.pending_widget = None;
            self.set_status(format!("widget '{kind}' · unknown kind"));
            return;
        }
        self.pending_widget = Some(kind.to_string());
        self.reveal_armed_widget();
        let label = widgets::freeform::name_of(kind).unwrap_or(kind);
        self.set_status(format!(
            "widget '{label}' · drag on canvas to stamp · Shift keeps it armed"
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
        self.gesture_sel = self.sel.clone();
        self.anchor = Some((x, y));
        self.drawing = true;
        self.scratch.clear();
        self.select_drag = Some(SelectDrag::Stamp { kind });
        self.set_sel(Sel::None);
        self.update_stamp(x, y);
    }

    /// Rebuild the stamp preview for the armed kind over the anchor→cursor
    /// rect. Clicks (1×1) fall back to the catalog default size.
    pub(super) fn update_stamp(&mut self, x: i32, y: i32) {
        let Some(SelectDrag::Stamp { kind }) = self.select_drag.clone() else {
            return;
        };
        let Some(a) = self.anchor else { return };
        self.cursor = (x, y);
        let r = self.stamp_rect(a, (x, y), &kind);
        self.scratch = self.preview_layer(&kind, &r);
    }

    /// Stamp paints: default props with the current pots, laid into a scratch
    /// layer for the live preview, in the picker's style.
    fn preview_layer(&self, kind: &str, r: &Rect) -> Layer {
        let mut layer = Layer::new();
        let props = self.stamp_props(kind);
        for ((dx, dy), cell) in
            widgets::cells_for_style(kind, r.w, r.h, &props, self.current_style())
        {
            layer.set(r.x + dx, r.y + dy, cell);
        }
        layer
    }

    /// Props for a fresh instance: catalog defaults plus state defaults.
    /// No `fg`/`bg`: the style's roles decide a widget's colours, and
    /// per-instance changes go through the inspector's `roles` overrides.
    /// Freeform widgets start with their slots' drawn text.
    fn stamp_props(&self, kind: &str) -> std::collections::BTreeMap<String, PropValue> {
        match self.current_style().freeform(kind) {
            Some(def) => def.default_props(),
            None => widgets::default_props(kind),
        }
    }

    /// Innermost container on `layer` fully enclosing `rect`.
    fn container_for(&self, rect: Rect, layer: usize) -> Option<u32> {
        let mut best: Option<(usize, u32)> = None;
        for w in self.doc.widgets.iter().rev() {
            if w.layer != layer || !widgets::is_container(&w.kind) {
                continue;
            }
            if w.rect.x > rect.x
                || w.rect.y > rect.y
                || w.rect.right() < rect.right()
                || w.rect.bottom() < rect.bottom()
            {
                continue;
            }
            let depth = self.doc.widget_depth(w.id);
            if best.is_none_or(|(d, _)| depth > d) {
                best = Some((depth, w.id));
            }
        }
        best.map(|(_, id)| id)
    }

    /// Commit a finished stamp: one undo entry for the new object. An empty
    /// bake pushes nothing (no invisible entity, no undo entry).
    pub(super) fn commit_stamp(&mut self, kind: String, r: Rect) {
        if widgets::kind_for(&kind).is_none() && self.current_style().freeform(&kind).is_none() {
            self.set_status(format!("widget '{kind}' · unknown kind"));
            return;
        }
        let props = self.stamp_props(&kind);
        if widgets::cells_for_style(&kind, r.w, r.h, &props, self.current_style()).is_empty() {
            self.set_status(format!("widget '{kind}' · nothing to stamp"));
            return;
        }
        let rect = Rect::new(r.x, r.y, r.w.max(1), r.h.max(1));
        let layer = self.doc.active();
        let parent = self.container_for(rect, layer);
        let id = self.doc.next_widget_id();
        let mut widget = WidgetInstance::new(id, kind.clone(), layer, rect, props);
        widget.parent = parent;
        widget.style_set = self.widget_style.clone();
        let style = self.widget_style.clone();
        self.embed_style_for(&style);
        let widgets_before = Some(self.doc.widgets.clone());
        self.doc.widgets.push(widget);
        if self
            .history
            .commit_multi(&mut self.doc, &[], self.gesture_sel.clone(), widgets_before)
        {
            self.dirty = true;
        }
        self.set_sel(Sel::Set(vec![Ent::Widget { id, rect }]));
        self.set_status(format!("stamped {kind} {}x{}", rect.w, rect.h));
    }

    /// Resize rect for a widget handle drag. `shift` square-constrains
    /// corners; axes the kind cannot stretch are pinned.
    pub(super) fn widget_resize_rect(
        &self,
        start: &Rect,
        kind: &str,
        style_name: &str,
        corner: Handle,
        cursor: (i32, i32),
        square: bool,
    ) -> Rect {
        let (_, (min_w, min_h), stretch_x, stretch_y) =
            self.kind_geometry_in(kind, style_name);
        let mut cursor = cursor;
        if !stretch_x {
            cursor.0 = if matches!(corner, Handle::W | Handle::NW | Handle::SW) {
                start.x
            } else {
                start.right()
            };
        }
        if !stretch_y {
            cursor.1 = if matches!(corner, Handle::N | Handle::NW | Handle::NE) {
                start.y
            } else {
                start.bottom()
            };
        }
        Self::resize_rect_fixed(
            start,
            corner,
            cursor,
            square,
            min_w,
            min_h,
            !stretch_y,
        )
    }

    /// Commit a widget resize: the object's rect changes, nothing else. A
    /// no-op resize must not touch history.
    pub(super) fn commit_widget_resize(&mut self, id: u32, r: Rect) {
        let Some(old_rect) = self.doc.widget(id).map(|w| w.rect) else {
            return;
        };
        if r == old_rect {
            return;
        }
        let widgets_before = Some(self.doc.widgets.clone());
        if let Some(w) = self.doc.widget_mut(id) {
            w.rect = Rect::new(r.x, r.y, r.w.max(1), r.h.max(1));
        }
        if self
            .history
            .commit_multi(&mut self.doc, &[], self.gesture_sel.clone(), widgets_before)
        {
            self.dirty = true;
        }
        let Some(rect) = self.doc.widget(id).map(|w| w.rect) else {
            return;
        };
        self.set_sel(Sel::Set(vec![Ent::Widget { id, rect }]));
        self.set_status(format!("resized {}x{}", rect.w, rect.h));
    }

    /// Bake every selected widget (and its descendants) into its layer and
    /// drop the instances. One undo entry when something changed.
    pub fn flatten_selected_widgets(&mut self) {
        let mut ids: Vec<u32> = self
            .sel
            .ents()
            .iter()
            .filter_map(|e| match e {
                Ent::Widget { id, .. } => Some(*id),
                _ => None,
            })
            .collect();
        if ids.is_empty() {
            if let Some(w) = self.widget_at_cursor() {
                ids.push(w);
            }
        }
        if ids.is_empty() {
            self.set_status("flatten · no widget selected");
            return;
        }
        let patches = widgets::flatten_patches_with(&self.doc, &ids, self.style_source());
        let mut remove = std::collections::HashSet::new();
        for id in &ids {
            for member in self.doc.widget_family(*id) {
                remove.insert(member);
            }
        }
        let removed = remove.len();
        let widgets_before = Some(self.doc.widgets.clone());
        self.doc.widgets.retain(|w| !remove.contains(&w.id));
        let selection = self.sel.clone();
        if self
            .history
            .commit_multi(&mut self.doc, &patches, selection, widgets_before)
        {
            self.dirty = true;
        }
        self.set_sel(Sel::None);
        self.set_status(format!("flattened {removed} widget(s) into paint"));
    }

    /// Widget id under the cursor, using the select tool's pick order.
    fn widget_at_cursor(&self) -> Option<u32> {
        match super::gesture::pick(
            &self.doc,
            SelState::default(),
            self.cursor,
            PickMods::default(),
        ) {
            Pick::Widget { id, .. } => Some(id),
            _ => None,
        }
    }

    /// Status hint while erasing over widget art: the eraser only touches the
    /// layer's own cells, so the widget survives by design.
    pub(super) fn erase_widget_hint(&mut self, x: i32, y: i32) {
        if widgets::widget_art_at_with(
            &self.doc,
            self.style_source(),
            x,
            y,
            Some(self.doc.active()),
        )
        .is_some()
        {
            self.set_status("widget · select and Delete, or flatten");
        }
    }

    pub fn scroll_widgets(&mut self, dir: i32, visible: usize) {
        let rows = self.widgets_rows();
        let max = rows.len().saturating_sub(visible.max(1));
        let step = if dir < 0 { -1 } else { 1 };
        let mut target = widgets_window_start(&rows, self.widgets_scroll, visible);
        for _ in 0..dir.unsigned_abs() {
            target = widgets_step(&rows, target, step, max);
        }
        self.widgets_scroll = widgets_window_start(&rows, target, visible);
    }

    /// Arm the next/previous widget kind (Space then stamps at the cursor).
    pub fn cycle_widget_kind(&mut self, dir: i32) {
        let mut kinds = Self::widget_kind_list();
        kinds.extend(
            self.current_style()
                .widgets
                .keys()
                .map(|name| widgets::freeform::kind_for(name)),
        );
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
        self.reveal_armed_widget();
        self.set_status(format!("widget '{}' · Space stamps it", kinds[next]));
    }

    /// Stamp the armed widget at the cursor (default size).
    pub fn stamp_armed_widget_at_cursor(&mut self) {
        if self.pending_widget.is_none() {
            self.set_status("no widget armed · pick one in the Widgets panel");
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
    fn stamp_creates_live_widget_in_one_undo_entry() {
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
        assert_eq!(w.layer, app.doc.active());
        assert_eq!(w.props.get("label").and_then(PropValue::as_str), Some("OK"));
        // Art is derived, never stored: the layer stays empty.
        assert_eq!(app.doc.cell(0, 0), None);
        let overlays = app.styled_overlays();
        assert_eq!(
            overlays[app.doc.active()].get(0, 0).map(|c| c.ch),
            Some("[".to_string())
        );
        assert_eq!(app.history.selection().bbox(), Some(w.rect));
        assert!(matches!(app.sel.single(), Some(Ent::Widget { .. })));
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
        app3.arm_widget("toggle");
        app3.start_stamp(0, 0, true);
        app3.end_stroke();
        assert_eq!(app3.pending_widget, Some("toggle".to_string()));
        // Undo removes the object; redo restores it.
        app.undo();
        assert!(app.doc.widgets.is_empty());
        app.redo();
        assert_eq!(app.doc.widgets.len(), 1);
    }

    #[test]
    fn widget_resize_moves_rect_without_touching_cells() {
        let mut app = App::new(test_doc(), None);
        app.set_tool(Tool::Select);
        app.arm_widget("button");
        app.start_stamp(0, 0, false);
        app.update_stroke(7, 0, false);
        app.end_stroke();
        let r = app.doc.widgets[0].rect;
        app.start_stroke(r.x + r.w as i32, r.y + r.h as i32, false);
        app.update_stroke(11, 0, false);
        let undo_before = app.history.undo_len();
        app.end_stroke();
        assert_eq!(app.history.undo_len(), undo_before + 1, "single entry");
        assert_eq!(app.doc.widgets[0].rect.w, 11);
        assert_eq!(app.doc.layers[app.doc.active()].layer.len(), 0);
        let r = app.doc.widgets[0].rect;
        app.start_stroke(r.x + 2, r.y, false);
        app.update_stroke(r.x + 4, r.y + 2, false);
        app.end_stroke();
        assert_eq!((app.doc.widgets[0].rect.x, app.doc.widgets[0].rect.y), (r.x + 2, r.y + 2));
        app.undo();
        assert_eq!(app.doc.widgets[0].rect, r, "undo restores rect");
    }
}
