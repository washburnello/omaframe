//! Canvas gestures: selection handles, stroke start/update/end/cancel, entity
//! picks and drags, resize math, fills, dropper picks and keyboard drawing.

use omaframe::entity;
use omaframe::model::Cell;

use super::*;

// ---------------------------------------------------------------------------
// Selection handles and entity drags
// ---------------------------------------------------------------------------

/// Selection handle positions: corners + edge midpoints.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Handle {
    NW,
    N,
    NE,
    E,
    SE,
    S,
    SW,
    W,
}

impl Handle {
    pub fn is_corner(self) -> bool {
        matches!(
            self,
            Handle::NW | Handle::NE | Handle::SE | Handle::SW
        )
    }

    /// Cell of this handle within `r` (`None` for empty rects). Degenerate
    /// rects merge handles: 1-wide rects collapse E/W into the corners and
    /// N/S onto the column; 1-tall likewise. Callers should dedupe.
    pub fn pos(self, r: &Rect) -> Option<(i32, i32)> {
        if r.w == 0 || r.h == 0 {
            return None;
        }
        let (x0, y0) = (r.x, r.y);
        let (x1, y1) = (r.right(), r.bottom());
        let mx = (r.x as i64 + r.w as i64 / 2).clamp(i32::MIN as i64, i32::MAX as i64) as i32;
        let my = (r.y as i64 + r.h as i64 / 2).clamp(i32::MIN as i64, i32::MAX as i64) as i32;
        Some(match self {
            Handle::NW => (x0, y0),
            Handle::N => (mx, y0),
            Handle::NE => (x1, y0),
            Handle::E => (x1, my),
            Handle::SE => (x1, y1),
            Handle::S => (mx, y1),
            Handle::SW => (x0, y1),
            Handle::W => (x0, my),
        })
    }

    /// All handle positions for `r`, deduped, corners first.
    ///
    /// On degenerate rects coincident handles collapse (a 1-wide column
    /// keeps NW, E, SE), so hit-testing prefers corners there and
    /// edge-midpoint drags are unavailable by design.
    pub fn all(r: &Rect) -> Vec<(Handle, (i32, i32))> {
        let mut out = Vec::new();
        let mut seen = std::collections::HashSet::new();
        for h in [
            Handle::NW,
            Handle::NE,
            Handle::SE,
            Handle::SW,
            Handle::N,
            Handle::E,
            Handle::S,
            Handle::W,
        ] {
            if let Some(p) = h.pos(r) {
                if seen.insert(p) {
                    out.push((h, p));
                }
            }
        }
        out
    }

    /// Handle occupying doc cell `(x, y)` in `r`.
    pub fn at(r: &Rect, x: i32, y: i32) -> Option<Handle> {
        Self::all(r)
            .into_iter()
            .find(|(_, p)| *p == (x, y))
            .map(|(h, _)| h)
    }

    /// Opposite corner, the fixed anchor of a rubber-adjust drag.
    pub fn opposite_corner(self, r: &Rect) -> (i32, i32) {
        let (x0, y0) = (r.x, r.y);
        let (x1, y1) = (r.right(), r.bottom());
        match self {
            Handle::NW => (x1, y1),
            Handle::N => (x1, y1),
            Handle::NE => (x0, y1),
            Handle::E => (x0, y1),
            Handle::SE => (x0, y0),
            Handle::S => (x0, y0),
            Handle::SW => (x1, y0),
            Handle::W => (x1, y0),
        }
    }
}

/// In-progress select-tool drag. A rubber-band selection uses the
/// anchor/drawing flow with `select_drag == None`.
#[derive(Clone, Debug)]
pub enum SelectDrag {
    /// Block move: `origin` rect on the active layer, grab offset from the
    /// press point to the origin top-left, `moved` once the cursor leaves
    /// the press cell. `widget` is the moved entity, if any.
    Move {
        origin: Rect,
        grab_dx: i32,
        grab_dy: i32,
        moved: bool,
        widget: Option<usize>,
    },
    /// Widget corner resize: fixed `start` rect, dragged corner. `current`
    /// is the constrained preview rect (Shift applied at drag time), so the
    /// commit uses exactly what the user saw (mouse-up carries no modifiers).
    ResizeWidget {
        idx: usize,
        corner: Handle,
        start: Rect,
        current: Rect,
    },
    /// Selection-rect rubber-adjust: a non-entity handle press resizes the
    /// selection itself without moving content. No undo entry.
    ResizeSel {
        corner: Handle,
        start: Rect,
        current: Rect,
    },
    /// Line-tip reshape: `tip` follows the cursor, redrawn from `anchor`.
    /// `cells` is the stale segment (tip through the anchor, inclusive) to
    /// erase; `arrow` re-points an arrowhead at the cursor, matching the
    /// redrawn line's vertical-first approach.
    Tip {
        tip: (i32, i32),
        anchor: (i32, i32),
        cells: Vec<(i32, i32)>,
        arrow: bool,
    },
    /// Drawn-box entity move with attached-line reflow: `origin` is the
    /// detected box rect, `attachments` traced at drag start.
    MoveBox {
        origin: Rect,
        grab_dx: i32,
        grab_dy: i32,
        moved: bool,
        attachments: Vec<entity::Attachment>,
    },
    /// Drawn-box resize: fixed `start` rect, dragged corner/edge handle,
    /// rebaked in `style` on commit. `current` is the preview rect.
    ResizeBox {
        corner: Handle,
        start: Rect,
        style: draw::BoxStyle,
        current: Rect,
    },
    /// Line-run perpendicular slide: `run` traced at press.
    MoveLine {
        run: entity::LineRun,
        moved: bool,
    },
    Stamp {
        kind: String,
    },
}

// ---------------------------------------------------------------------------
// Picking (pure)
// ---------------------------------------------------------------------------

/// Modifier state shared by the press dispatcher and the hover.
#[derive(Clone, Copy, PartialEq, Eq, Default, Debug)]
pub struct PickMods {
    pub alt: bool,
}

/// Selection state a pick reads. `Copy + Eq` so it can sit in the memo key.
#[derive(Clone, Copy, PartialEq, Eq, Default, Debug)]
pub struct SelState {
    pub rect: Option<Rect>,
    pub widget: Option<usize>,
    pub multi: bool,
}

/// Memo key for the hover pick: document generation, cell, modifiers and the
/// selection state the pick depends on.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct HoverKey {
    generation: u64,
    cell: (i32, i32),
    alt: bool,
    sel: Option<Rect>,
    widget: Option<usize>,
    multi: bool,
    /// Whether a hover applies at all (Select tool, no text/rename session).
    active: bool,
}

/// What a press at a cell acts on. Produced by [`pick`] and consumed by both
/// the press dispatcher and the hover preview, so they cannot disagree.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Pick {
    /// A resize handle of the live selection.
    Handle(Handle),
    /// A widget entity, with the visible layer its cells sit on.
    Widget { idx: usize, layer: usize },
    /// A line/arrow tip, already traced for the reshape drag.
    LineTip {
        layer: usize,
        tip: (i32, i32),
        anchor: (i32, i32),
        cells: Vec<(i32, i32)>,
        arrow: bool,
    },
    /// A drawn box (border or interior), smallest enclosing.
    Box { layer: usize, rect: Rect },
    /// A word of text.
    Word { layer: usize, rect: Rect },
    /// A straight line run; a corner or junction seeds the leg it belongs to.
    LineRun { layer: usize, run: entity::LineRun },
    /// The press is inside the live selection (reachable with Alt only): the
    /// selection itself moves, whatever is underneath.
    InsideSelection,
    /// Nothing pickable.
    Empty,
}

impl Pick {
    /// True when the hover outline covers `(x, y)`.
    pub fn covers(&self, doc: &Document, x: i32, y: i32) -> bool {
        match self {
            Pick::Widget { idx, .. } => doc
                .widgets
                .get(*idx)
                .is_some_and(|w| w.rect.contains(x, y)),
            Pick::LineTip { cells, .. } => cells.contains(&(x, y)),
            // Boxes outline their perimeter: a label inside stays legible.
            Pick::Box { rect, .. } => {
                rect.contains(x, y)
                    && (x == rect.x || x == rect.right() || y == rect.y || y == rect.bottom())
            }
            Pick::Word { rect, .. } => rect.contains(x, y),
            Pick::LineRun { run, .. } => run.positions.contains(&(x, y)),
            Pick::Handle(_) | Pick::InsideSelection | Pick::Empty => false,
        }
    }
}

/// Visible named layers, topmost first: the order rendering composes.
fn visible_layers(
    doc: &Document,
) -> impl Iterator<Item = (usize, &omaframe::model::NamedLayer)> + '_ {
    doc.layers
        .iter()
        .enumerate()
        .rev()
        .filter(|(_, nl)| nl.visible)
}

/// Topmost widget containing `cell` whose cells live on a visible layer, and
/// that layer.
fn widget_pick(doc: &Document, x: i32, y: i32) -> Option<(usize, usize)> {
    let idx = doc.widgets.iter().rposition(|w| w.rect.contains(x, y))?;
    let rect = doc.widgets[idx].rect;
    widget_layer(doc, &rect).map(|layer| (idx, layer))
}

/// Topmost visible layer holding any cell of `rect`. Crafted oversized rects
/// fall back to the active layer instead of scanning unbounded area.
fn widget_layer(doc: &Document, rect: &Rect) -> Option<usize> {
    if rect.w == 0 || rect.h == 0 {
        return None;
    }
    let scan = rect.w <= MAX_WIDGET_SPAN
        && rect.h <= MAX_WIDGET_SPAN
        && rect.w as u64 * rect.h as u64 <= 65_536;
    if !scan {
        return Some(doc.active);
    }
    let (x1, y1) = (rect.right(), rect.bottom());
    for (idx, nl) in visible_layers(doc) {
        let mut y = rect.y;
        while y <= y1 {
            let mut x = rect.x;
            while x <= x1 {
                if nl.layer.get(x, y).is_some() {
                    return Some(idx);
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
    }
    None
}

/// The pure pick: what a press at `cell` would act on, without touching any
/// state. Priority is handle → widget → line tip → box (smallest) → word →
/// line run → empty; `Alt` inside the live selection short-circuits to a
/// selection move. Each class is searched topmost visible layer first.
pub fn pick(doc: &Document, sel: SelState, cell: (i32, i32), mods: PickMods) -> Pick {
    let (x, y) = cell;
    if mods.alt && sel.rect.is_some_and(|r| r.contains(x, y)) {
        return Pick::InsideSelection;
    }
    if !sel.multi {
        if let Some(r) = sel.rect {
            if let Some(h) = Handle::at(&r, x, y) {
                return Pick::Handle(h);
            }
        }
    }
    if let Some((idx, layer)) = widget_pick(doc, x, y) {
        return Pick::Widget { idx, layer };
    }
    for (layer, nl) in visible_layers(doc) {
        if let Some(hit) = entity::detect_line_tip(&nl.layer, x, y) {
            return Pick::LineTip {
                layer,
                tip: hit.tip,
                anchor: hit.anchor,
                cells: entity::tip_cells(&nl.layer, x, y),
                arrow: hit.arrow.is_some(),
            };
        }
    }
    for (layer, nl) in visible_layers(doc) {
        if let Some(hit) = entity::find_box(&nl.layer, x, y) {
            return Pick::Box {
                layer,
                rect: hit.rect,
            };
        }
    }
    for (layer, nl) in visible_layers(doc) {
        if let Some(cells) = entity::detect_word(&nl.layer, x, y) {
            if let Some(rect) = entity::word_rect(&nl.layer, &cells) {
                return Pick::Word { layer, rect };
            }
        }
    }
    for (layer, nl) in visible_layers(doc) {
        if let Some(run) = entity::trace_line_run(&nl.layer, x, y) {
            return Pick::LineRun { layer, run };
        }
    }
    Pick::Empty
}

impl App {
    /// Recompute the Select-tool hover pick, memoized on the document
    /// generation, cell, modifiers and selection state. Cheap to call every
    /// frame; frozen while a drag is in flight.
    pub fn refresh_hover(&mut self) {
        if self.is_drawing() {
            return;
        }
        if !self.hover_on_canvas {
            self.hover = None;
            self.hover_key = None;
            return;
        }
        let sel = self.history.selection();
        let widget = self.selected_widget;
        let multi = self.sel_cells.is_some();
        let active = self.tool == Tool::Select
            && !self.is_text_session()
            && !self.is_renaming_layer();
        let key = HoverKey {
            generation: self.history.generation(),
            cell: self.cursor,
            alt: self.hover_alt,
            sel,
            widget,
            multi,
            active,
        };
        if self.hover_key == Some(key) {
            return;
        }
        self.hover_key = Some(key);
        self.hover = active.then(|| {
            let state = SelState {
                rect: sel,
                widget,
                multi,
            };
            (
                self.cursor,
                pick(&self.doc, state, self.cursor, PickMods { alt: self.hover_alt }),
            )
        });
    }

    /// The pointer left the canvas: drop the outline and forget the memo key.
    pub fn hide_hover(&mut self) {
        self.hover_on_canvas = false;
        self.hover = None;
        self.hover_key = None;
    }

    /// Pointer (or keyboard cursor) landed on a canvas cell: move the cursor
    /// there and refresh the hover preview.
    pub fn hover_to(&mut self, cell: (i32, i32), alt: bool) {
        self.cursor = cell;
        self.clamp_cursor();
        self.hover_on_canvas = true;
        self.hover_alt = alt;
        self.refresh_hover();
    }

    /// Short hint for the hovered entity, shown in the canvas bottom readout.
    pub fn hover_hint(&self) -> Option<String> {
        if self.tool != Tool::Select {
            return None;
        }
        let (_, p) = self.hover.as_ref()?;
        Some(match p {
            Pick::Handle(_) => "Handle · drag to resize".to_string(),
            Pick::Widget { idx, .. } => {
                let w = self.doc.widgets.get(*idx)?;
                format!("Widget {} {}×{} · drag", w.kind, w.rect.w, w.rect.h)
            }
            Pick::LineTip { .. } => "Line tip · drag to reshape".to_string(),
            Pick::Box { rect, .. } => format!("Box {}×{} · drag", rect.w, rect.h),
            Pick::Word { .. } => "Word · drag".to_string(),
            Pick::LineRun { .. } => "Line · drag to slide".to_string(),
            Pick::InsideSelection => {
                let r = self.history.selection()?;
                format!("Selection {}×{} · drag", r.w, r.h)
            }
            Pick::Empty => return None,
        })
    }
}

impl App {
    /// Drop the live selection, its widget back-ref, and any pending entity
    /// gesture. Used on tool change and when another tool takes over.
    pub(super) fn clear_selection_state(&mut self) {
        self.history.clear_selection();
        self.selected_widget = None;
        self.select_drag = None;
        self.sel_at_press = None;
        self.gesture_sel = None;
        self.clear_cell_selection();
    }

    /// Drop the exact-cell multi-selection (a plain rect selection is
    /// unaffected).
    pub(super) fn clear_cell_selection(&mut self) {
        self.sel_cells = None;
        self.sel_widgets.clear();
    }

    /// Non-transparent active-layer cells inside `r`.
    fn content_cells_in(&self, r: &Rect) -> Vec<((i32, i32), Cell)> {
        self.doc
            .active_layer()
            .entries()
            .filter(|((x, y), c)| !c.is_transparent() && r.contains(*x, *y))
            .collect()
    }

    /// Cells of the current selection for an exact-content move: the
    /// accumulated multi-select set, or the active-layer content inside the
    /// live selection rect.
    fn selected_content_cells(&self) -> Vec<((i32, i32), Cell)> {
        if let Some(cells) = &self.sel_cells {
            let layer = self.doc.active_layer();
            return cells
                .iter()
                .filter_map(|&(x, y)| layer.get(x, y).map(|c| ((x, y), c)))
                .collect();
        }
        self.history
            .selection()
            .map(|r| self.content_cells_in(&r))
            .unwrap_or_default()
    }

    /// Seed cell set for a Shift-add: the existing multi-selection, or the
    /// active-layer content inside the live selection rect.
    fn selection_seed_cells(&self) -> HashSet<(i32, i32)> {
        if let Some(cells) = &self.sel_cells {
            return cells.clone();
        }
        self.history
            .selection()
            .map(|r| {
                self.content_cells_in(&r)
                    .into_iter()
                    .map(|(p, _)| p)
                    .collect()
            })
            .unwrap_or_default()
    }

    /// Recompute the selection bbox from `sel_cells` and store it. Clears a
    /// multi-selection that has become empty.
    fn refresh_selection_bbox(&mut self) {
        let Some(cells) = &self.sel_cells else {
            return;
        };
        let (mut x0, mut y0, mut x1, mut y1) =
            (i32::MAX, i32::MAX, i32::MIN, i32::MIN);
        for &(x, y) in cells {
            x0 = x0.min(x);
            y0 = y0.min(y);
            x1 = x1.max(x);
            y1 = y1.max(y);
        }
        if x0 <= x1 && y0 <= y1 {
            self.history.set_selection(Some(Rect::from_points(x0, y0, x1, y1)));
        } else {
            self.clear_cell_selection();
            self.history.clear_selection();
        }
    }

    /// Abort any in-progress canvas gesture. Modal dialogs swallow the
    /// mouse-up, so the gesture must be cancelled when a dialog opens or it
    /// would hijack the next press.
    pub(super) fn cancel_active_gesture(&mut self) {
        self.scratch.clear();
        self.select_drag = None;
        self.sel_at_press = None;
        self.gesture_sel = None;
        self.anchor = None;
        self.drawing = false;
        self.right_drawing = false;
        self.scroll_drag = None;
        self.pan_anchor = None;
    }

    /// Square constraint, anchor corner fixed: expand the shorter axis away
    /// from the anchor.
    pub fn constrain_square_anchor(
        anchor: (i32, i32),
        cur: (i32, i32),
    ) -> (i32, i32) {
        let dx = cur.0 - anchor.0;
        let dy = cur.1 - anchor.1;
        let side = dx.abs().max(dy.abs());
        let nx = anchor.0 + side * dx.signum();
        let ny = anchor.1 + side * dy.signum();
        (nx, ny)
    }

    /// Square constraint around a fixed corner: expand the shorter axis.
    /// Unlike the draw-tool [`App::constrain_square_anchor`], an on-axis
    /// drag (delta 0) grows in the positive direction instead of collapsing
    /// to a line, so resize never produces a zero-area rect.
    fn square_from_corner(
        start: &Rect,
        corner: Handle,
        cur: (i32, i32),
    ) -> (i32, i32) {
        let (fx, fy) = corner.opposite_corner(start);
        Self::square_from_fixed((fx, fy), cur)
    }

    fn square_from_fixed(fixed: (i32, i32), cur: (i32, i32)) -> (i32, i32) {
        let dx = cur.0 - fixed.0;
        let dy = cur.1 - fixed.1;
        let side = dx.abs().max(dy.abs());
        let sx = if dx == 0 { 1 } else { dx.signum() };
        let sy = if dy == 0 { 1 } else { dy.signum() };
        (
            fixed.0.saturating_add(side.saturating_mul(sx)),
            fixed.1.saturating_add(side.saturating_mul(sy)),
        )
    }

    pub(super) fn resolve_guard(&self, x: i32, y: i32) -> (i32, i32) {
        if x > 0 && self.doc.is_continuation(x, y) {
            (x - 1, y)
        } else {
            (x, y)
        }
    }

    /// Paint for a redrawn line run: the old run's own colors (tip cell,
    /// else first live stale cell), falling back to the pots. Keeps tip
    /// reshapes from recoloring existing art into whatever the pots
    /// happen to hold.
    fn reshape_paint(
        &self,
        tip: (i32, i32),
        cells: &[(i32, i32)],
    ) -> (PaintColor, Option<PaintColor>, bool, bool) {
        let layer = &self.doc.layers[self.doc.active].layer;
        if let Some(c) = layer.get(tip.0, tip.1) {
            return (c.fg, c.bg, c.bold, c.italic);
        }
        for (x, y) in cells {
            if let Some(c) = layer.get(*x, *y) {
                return (c.fg, c.bg, c.bold, c.italic);
            }
        }
        (self.ink(), self.bg.clone(), false, false)
    }

    /// Recolor every painted (non-transparent) cell of a scratch patch
    /// in place. Markers pass through as erasures.
    fn recolor_patch(
        patch: &mut Layer,
        fg: &PaintColor,
        bg: &Option<PaintColor>,
        bold: bool,
        italic: bool,
    ) {
        for ((x, y), c) in patch.entries().collect::<Vec<_>>() {
            if c.is_transparent() {
                continue;
            }
            patch.set(x, y, Cell::styled(c.ch, fg.clone(), bg.clone(), bold, italic));
        }
    }

    /// Recolor a `draw_*` patch (placeholder `draw_fg()` cells) to the fg/bg
    /// pots; transparent markers pass through as erasures. Takes the patch
    /// by reference (hot path per gesture update; avoids moving the
    /// caller's layer).
    fn tint(&self, layer: &Layer) -> Layer {
        if layer.is_empty() {
            return Layer::new();
        }
        let entries: Vec<((i32, i32), Cell)> = layer.entries().collect();
        let mut tinted = Layer::new();
        for ((x, y), c) in entries {
            if c.is_transparent() {
                tinted.set(x, y, Cell::erased());
            } else {
                tinted.set(x, y, Cell::new(c.ch, self.ink(), self.bg.clone()));
            }
        }
        tinted
    }

    fn arrowhead_for(x0: i32, y0: i32, x1: i32, y1: i32, horizontal_first: bool) -> &'static str {
        if x0 == x1 {
            if y1 < y0 {
                "▲"
            } else {
                "▼"
            }
        } else if y0 == y1 {
            if x1 < x0 { "◄" } else { "►" }
        } else if horizontal_first {
            if y1 < y0 { "▲" } else { "▼" }
        } else if x1 < x0 {
            "◄"
        } else {
            "►"
        }
    }

    /// Outline style for resizing the live selection as a drawn box: the
    /// detected box must equal `sel` and carry a known style (mixed-style
    /// outlines fall back to rubber-adjust). Stateless re-detection, so
    /// undo/redo can never strand a resize on a vanished box.
    fn box_style_at(
        &self,
        layer_idx: usize,
        sel: &Rect,
        x: i32,
        y: i32,
    ) -> Option<draw::BoxStyle> {
        let layer = &self.doc.layers.get(layer_idx)?.layer;
        let hit = entity::find_box(layer, x, y)?;
        if hit.rect == *sel {
            hit.style
        } else {
            None
        }
    }

    /// Begin a canvas drag at `(x, y)`: anchor it, mark drawing, drop any
    /// stale preview.
    fn begin_canvas_drag(&mut self, x: i32, y: i32) {
        self.anchor = Some((x, y));
        self.drawing = true;
        self.scratch.clear();
    }

    /// Select `r` as a plain rect entity selection (not a cell set).
    fn select_rect(&mut self, r: Rect) {
        self.history.set_selection(Some(r));
        self.clear_cell_selection();
        self.sel_at_press = Some(r);
    }

    /// Snap a patch against the active layer.
    fn snap_active(&self, patch: &mut Layer) {
        draw::snap_patch(&self.doc, self.doc.active, patch);
    }

    /// Begin a left-drag gesture at a document cell.
    pub fn start_stroke(&mut self, x: i32, y: i32, shift: bool) {
        self.start_stroke_mods(x, y, shift, false);
    }

    /// [`App::start_stroke`] with the modifier set a mouse press carries.
    pub fn start_stroke_mods(&mut self, x: i32, y: i32, shift: bool, alt: bool) {
        self.pending_delete_layer = None;
        self.pending_delete_at = None;
        let (x, y) = self.resolve_guard(x, y);
        self.cursor = (x, y);
        self.clamp_cursor();
        // Snapshot the selection for the undo entry (restored on undo).
        self.gesture_sel = self.history.selection();
        match self.tool {
            Tool::Select => {
                // Detection is stateless (re-run per press), so undo/redo
                // cannot strand an entity.
                self.begin_entity_press(x, y, shift, alt);
            }
            Tool::Text => {
                // A new click commits the pending session rather than
                // silently discarding typed cells.
                self.commit_text();
                self.scratch.clear();
                self.text_buffer.clear();
                self.text_start = Some(self.cursor);
                self.anchor = None;
                self.drawing = false;
                self.set_status("text: type · Enter commits · Esc ends · Shift+Enter newline");
            }

            Tool::Pan => {
                // Pan works in screen coords, so there is nothing to anchor
                // on the document grid.
                self.anchor = None;
                self.drawing = false;
            }
            Tool::Fill => {
                // Click-only: one fill, one undo entry; dragging does nothing.
                self.anchor = None;
                self.drawing = false;
                self.flood_fill(x, y);
            }
            Tool::Dropper => {
                // Click-only fg pick: no commit, no gesture, no tool switch.
                self.anchor = None;
                self.drawing = false;
                self.pick_fg_at(x, y);
            }
            _ => {
                // Paint the anchor immediately so a single click leaves a
                // mark; shape previews that are legitimately empty (1×1 box)
                // stay empty.
                self.begin_canvas_drag(x, y);
                self.update_stroke(x, y, shift);
            }
        }
    }

    /// Select-tool press dispatch. The pure [`pick`] decides what is under
    /// the pointer, so the hover preview and the press cannot disagree.
    fn begin_entity_press(&mut self, x: i32, y: i32, shift: bool, alt: bool) {
        self.sel_at_press = self.history.selection();
        self.selected_widget = self
            .sel_at_press
            .as_ref()
            .and_then(|r| self.selected_widget_for(r));
        let state = SelState {
            rect: self.sel_at_press,
            widget: self.selected_widget,
            multi: self.sel_cells.is_some(),
        };
        let hit = pick(&self.doc, state, (x, y), PickMods { alt });

        if let Pick::Handle(h) = hit {
            self.begin_handle_drag(h, x, y);
            return;
        }

        // Shift-click adds an entity (widget/word/box) to the current
        // selection. Handles above already returned, so Shift still
        // square-constrains a handle resize.
        if shift {
            if let Some(cells) = self.pick_entity_cells(&hit) {
                let mut acc = self.selection_seed_cells();
                acc.extend(cells);
                if let Pick::Widget { idx, .. } = hit {
                    if !self.sel_widgets.contains(&idx) {
                        self.sel_widgets.push(idx);
                    }
                }
                self.sel_cells = Some(acc);
                self.refresh_selection_bbox();
                self.selected_widget = None;
                self.sel_at_press = self.history.selection();
                self.begin_canvas_drag(x, y);
                self.set_status("added to selection");
                return;
            }
        }

        match hit {
            Pick::Handle(_) => {}
            Pick::Widget { idx, layer } => {
                self.switch_pick_layer(layer);
                let Some(rect) = self.doc.widgets.get(idx).map(|w| w.rect) else {
                    return;
                };
                let kind = self.doc.widgets[idx].kind.clone();
                self.select_rect(rect);
                self.selected_widget = Some(idx);
                self.begin_canvas_drag(x, y);
                self.select_drag = Some(SelectDrag::Move {
                    origin: rect,
                    grab_dx: x - rect.x,
                    grab_dy: y - rect.y,
                    moved: false,
                    widget: Some(idx),
                });
                self.set_status(format!(
                    "widget '{kind}' selected · drag to move · corners resize"
                ));
            }
            Pick::LineTip {
                layer,
                tip,
                anchor,
                cells,
                arrow,
            } => {
                self.switch_pick_layer(layer);
                self.begin_canvas_drag(x, y);
                self.select_drag = Some(SelectDrag::Tip {
                    tip,
                    anchor,
                    cells,
                    arrow,
                });
                self.set_status("line tip · drag to reshape");
            }
            Pick::Box { layer, rect } => {
                self.switch_pick_layer(layer);
                let attachments = {
                    let layer = &self.doc.layers[layer].layer;
                    entity::trace_box_attachments(layer, &rect)
                };
                self.select_rect(rect);
                self.selected_widget = None;
                self.begin_canvas_drag(x, y);
                self.select_drag = Some(SelectDrag::MoveBox {
                    origin: rect,
                    grab_dx: x - rect.x,
                    grab_dy: y - rect.y,
                    moved: false,
                    attachments,
                });
                self.set_status(format!(
                    "box {}x{} · drag to move · handles resize",
                    rect.w, rect.h
                ));
            }
            Pick::Word { layer, rect } => {
                self.switch_pick_layer(layer);
                self.select_rect(rect);
                self.selected_widget = None;
                self.begin_canvas_drag(x, y);
                self.select_drag = Some(SelectDrag::Move {
                    origin: rect,
                    grab_dx: x - rect.x,
                    grab_dy: y - rect.y,
                    moved: false,
                    widget: None,
                });
                self.set_status("word · drag to move");
            }
            Pick::LineRun { layer, run } => {
                self.switch_pick_layer(layer);
                self.begin_canvas_drag(x, y);
                self.clear_cell_selection();
                self.select_drag = Some(SelectDrag::MoveLine { run, moved: false });
                self.set_status("line · drag to slide");
            }
            Pick::InsideSelection => {
                let Some(origin) = self.sel_at_press else {
                    return;
                };
                let widget = self.selected_widget;
                self.begin_canvas_drag(x, y);
                self.select_drag = Some(SelectDrag::Move {
                    origin,
                    grab_dx: x - origin.x,
                    grab_dy: y - origin.y,
                    moved: false,
                    widget,
                });
            }
            Pick::Empty => {
                self.selected_widget = None;
                self.sel_at_press = None;
                self.clear_cell_selection();
                self.begin_canvas_drag(x, y);
            }
        }
    }

    /// Begin a resize drag from a selection handle: widget corner, drawn-box
    /// handle, or a plain rubber-adjust of the selection.
    fn begin_handle_drag(&mut self, h: Handle, x: i32, y: i32) {
        let Some(sel) = self.sel_at_press else {
            return;
        };
        let layer_idx = self.doc.active;
        // Widget corner: resize the entity.
        if h.is_corner() {
            if let Some(idx) = self.selected_widget {
                if let Some(start) = self.doc.widgets.get(idx).map(|w| w.rect) {
                    self.begin_canvas_drag(x, y);
                    self.select_drag = Some(SelectDrag::ResizeWidget {
                        idx,
                        corner: h,
                        start,
                        current: start,
                    });
                    self.set_status("resize · drag a corner");
                    return;
                }
                self.selected_widget = None;
            }
        }
        // Only widgets resize by their corners; an edge-handle press on a
        // widget (1-tall rects always have one) falls through to the
        // body-move path rather than rubber-adjusting.
        if self.selected_widget.is_none() {
            // Detected drawn box with a known outline style: rebake.
            if let Some(style) = self.box_style_at(layer_idx, &sel, x, y) {
                self.begin_canvas_drag(x, y);
                self.select_drag = Some(SelectDrag::ResizeBox {
                    corner: h,
                    start: sel,
                    style,
                    current: sel,
                });
                self.set_status("resize · drag a handle");
                return;
            }
            // Plain selection: rubber-adjust the selection rectangle.
            self.begin_canvas_drag(x, y);
            self.clear_cell_selection();
            self.select_drag = Some(SelectDrag::ResizeSel {
                corner: h,
                start: sel,
                current: sel,
            });
            self.set_status("resize selection · drag a handle");
        }
    }

    /// Painting targets the picked entity's layer (undo commits one layer
    /// per entry), so a pick switches the active layer.
    fn switch_pick_layer(&mut self, layer: usize) {
        self.doc.set_active(layer);
    }

    /// Cells a Shift-click adds for a pick: widgets, words and boxes only.
    fn pick_entity_cells(&mut self, hit: &Pick) -> Option<Vec<(i32, i32)>> {
        let (layer, rect) = match hit {
            Pick::Widget { idx, layer } => {
                self.switch_pick_layer(*layer);
                let cells: Vec<(i32, i32)> = self
                    .widget_baked_cells(*idx)
                    .into_iter()
                    .map(|((x, y), _)| (x, y))
                    .collect();
                return (!cells.is_empty()).then_some(cells);
            }
            Pick::Word { layer, rect } | Pick::Box { layer, rect } => (*layer, *rect),
            _ => return None,
        };
        self.switch_pick_layer(layer);
        let cells = entity::cells_in_box(&self.doc.layers[layer].layer, &rect);
        (!cells.is_empty()).then_some(cells)
    }

    /// Extend the live gesture. Shape previews rebuild from anchor+cursor;
    /// pencil dabs accumulate.
    pub fn update_stroke(&mut self, x: i32, y: i32, shift: bool) {
        let (x, y) = self.resolve_guard(x, y);
        self.cursor = (x, y);
        // No clamp here: drawing off-grid is legal and the viewport clips at
        // render. The keyboard cursor stays clamped in `move_cursor`.
        let Some(a) = self.anchor else {
            return;
        };
        if !self.drawing {
            return;
        }
        // A stamp bypasses the active tool: it is armed from the Widgets
        // panel under any tool.
        if matches!(self.select_drag, Some(SelectDrag::Stamp { .. })) {
            self.update_stamp(x, y);
            return;
        }
        match self.tool {
            Tool::Pencil => {
                let dab = draw::paint_cells(&[(x, y)], &self.ch, self.ink(), self.bg.clone());
                self.scratch.set_from(&dab);
            }
            Tool::Erase => {
                // Single-cell eraser dabs accumulate across the drag; the
                // committed gesture becomes one undo entry and runs the
                // junction unsnap pass.
                let mut dab = Layer::new();
                dab.set(x, y, Cell::erased());
                self.scratch.set_from(&dab);
            }
            Tool::Color => {
                // Recolor dab: paints the pots onto the cell under the
                // cursor without touching its glyph. Lower-layer content is
                // stamped up with the new colors so what you see is what
                // paints.
                if let Some(dab) = self.recolor_dab(x, y) {
                    self.scratch.set_from(&dab);
                }
            }
            Tool::Box => {
                // Shift (where the terminal passes it) or the sticky
                // square lock constrains to squares, anchor fixed.
                let c = if shift || self.square_lock {
                    Self::constrain_square_anchor(a, (x, y))
                } else {
                    (x, y)
                };
                let r = Rect::from_points(a.0, a.1, c.0, c.1);
                let mut patch = self.tint(&draw::draw_box(r, self.box_style));
                self.snap_active(&mut patch);
                self.scratch = patch;
            }
            Tool::Line => {
                // Shift flips the bend axis (where the terminal passes it);
                // the sticky h-first lock does the same without a modifier.
                // Default draws vertical first.
                let horizontal_first = shift || self.hfirst_lock;
                let mut patch = self.tint(&draw::draw_line(a.0, a.1, x, y, horizontal_first));
                if self.arrow {
                    let head = Self::arrowhead_for(a.0, a.1, x, y, horizontal_first);
                    patch.set(x, y, Cell::new(head, self.ink(), self.bg.clone()));
                }
                // Outline style shapes the line: rounded bends or hollow
                // double runs. Junction tables only know light corners, so
                // snapped junctions stay sharp.
                match self.box_style {
                    draw::BoxStyle::Rounded => Self::round_corners(&mut patch),
                    draw::BoxStyle::Double => Self::hollow_runs(&mut patch),
                    _ => {}
                }
                self.snap_active(&mut patch);
                self.scratch = patch;
            }
            Tool::Select => {
                // Active entity drag: update its preview.
                if self.select_drag.is_some() {
                    self.update_select_drag(x, y, shift);
                    return;
                }
                // Nothing pickable at the press: rubber-band update.
                let r = Rect::from_points(a.0, a.1, x, y);
                self.history.set_selection(Some(r));
                self.set_status(format!("select {}x{}", r.w, r.h));
            }
            Tool::Fill | Tool::Dropper | Tool::Text | Tool::Pan => {}
        }
    }

    /// Rewrite light line glyphs to their double counterparts (Hollow
    /// style). Only the gesture's own glyphs remap; later junctions stay
    /// light.
    fn hollow_runs(patch: &mut Layer) {
        for ((x, y), c) in patch.entries().collect::<Vec<_>>() {
            let hollow = match c.ch.as_str() {
                "─" => "═",
                "│" => "║",
                "┌" => "╔",
                "┐" => "╗",
                "┘" => "╝",
                "└" => "╚",
                _ => continue,
            };
            patch.set(
                x,
                y,
                Cell::styled(hollow, c.fg.clone(), c.bg.clone(), c.bold, c.italic),
            );
        }
    }

    /// Rewrite sharp corners to their rounded counterparts (Round style).
    /// Junctions added later by snapping stay sharp.
    fn round_corners(patch: &mut Layer) {
        for ((x, y), c) in patch.entries().collect::<Vec<_>>() {
            let rounded = match c.ch.as_str() {
                "┌" => "╭",
                "┐" => "╮",
                "┘" => "╯",
                "└" => "╰",
                _ => continue,
            };
            patch.set(
                x,
                y,
                Cell::styled(rounded, c.fg.clone(), c.bg.clone(), c.bold, c.italic),
            );
        }
    }

    /// One recolor dab for the Color tool: the active-layer cell recolored,
    /// composed lower-layer content stamped up with the pots, or — over
    /// empty space — a full block in the pots (a space cell is transparent
    /// whatever its colors). Existing modifiers ride along; new blocks have
    /// none.
    fn recolor_dab(&self, x: i32, y: i32) -> Option<Layer> {
        let idx = self.doc.active;
        let active = self.doc.layers.get(idx)?.layer.get(x, y);
        let mut dab = Layer::new();
        if let Some(c) = active {
            dab.set(
                x,
                y,
                Cell::styled(c.ch.clone(), self.ink(), self.bg.clone(), c.bold, c.italic),
            );
            return Some(dab);
        }
        if let Some(composed) = self.doc.compose(&self.scratch, x, y) {
            dab.set(
                x,
                y,
                Cell::styled(
                    composed.ch.clone(),
                    self.ink(),
                    self.bg.clone(),
                    composed.bold,
                    composed.italic,
                ),
            );
            return Some(dab);
        }
        dab.set(
            x,
            y,
            Cell::styled("█", self.ink(), self.bg.clone(), false, false),
        );
        Some(dab)
    }

    /// Flood-fill cap: a single fill never paints more than this many cells,
    /// so a pick on a huge empty canvas cannot run away.
    const MAX_FILL_CELLS: usize = 20_000;

    /// Fill bucket: connected empty space (clamped to the visible viewport)
    /// or connected same-color content takes the pots. Commits one undo entry
    /// immediately; an empty result commits nothing.
    pub fn flood_fill(&mut self, x: i32, y: i32) {
        let (x, y) = self.resolve_guard(x, y);
        let (ox, oy) = self.viewport;
        let (vw, vh) = self.visible;
        let x1 = ox.saturating_add(vw.max(1));
        let y1 = oy.saturating_add(vh.max(1));
        if x < ox || x >= x1 || y < oy || y >= y1 {
            self.set_status("fill: outside the viewport");
            return;
        }
        let seed = self.doc.compose(&self.scratch, x, y);
        let same_fg = seed.as_ref().map(|c| c.fg.clone());
        let same_ch = seed.as_ref().map(|c| c.ch.clone());
        let seed_border = seed
            .as_ref()
            .is_some_and(|c| entity::is_border_glyph(&c.ch));
        // Text seeds fill whole words: any same-fg, non-border content
        // matches (word bounds are spaces, empties, and borders).
        let seed_is_text = seed
            .as_ref()
            .is_some_and(|c| !entity::is_border_glyph(&c.ch));
        let mut patch = Layer::new();
        let mut stack = vec![(x, y)];
        let mut seen = std::collections::HashSet::new();
        while let Some((cx, cy)) = stack.pop() {
            if cx < ox || cx >= x1 || cy < oy || cy >= y1 {
                continue;
            }
            if !seen.insert((cx, cy)) {
                continue;
            }
            if patch.len() >= Self::MAX_FILL_CELLS {
                break;
            }
            let cur = self.doc.compose(&self.scratch, cx, cy);
            let hit = match (&cur, &same_fg) {
                (None, None) => true,
                (Some(c), Some(fg)) => {
                    c.fg == *fg
                        && (Some(&c.ch) == same_ch.as_ref()
                            || (seed_border && entity::is_border_glyph(&c.ch))
                            || (seed_is_text && !entity::is_border_glyph(&c.ch)))
                }
                _ => false,
            };
            if !hit {
                continue;
            }
            // Content keeps its glyph (recolored); empties take a full
            // block (a space cell is transparent no matter its colors,
            // so the bucket needs a cell-sized swatch to land paint).
            let (glyph, bold, italic) = match &cur {
                Some(c) => (c.ch.clone(), c.bold, c.italic),
                None => ("█".to_string(), false, false),
            };
            patch.set(
                cx,
                cy,
                Cell::styled(glyph, self.ink(), self.bg.clone(), bold, italic),
            );
            stack.push((cx + 1, cy));
            stack.push((cx - 1, cy));
            stack.push((cx, cy + 1));
            stack.push((cx, cy - 1));
        }
        if patch.is_empty() {
            self.set_status("fill: nothing to fill");
            return;
        }
        let n = patch.len();
        self.history.set_pending_selection(self.gesture_sel);
        if self.history.commit(&mut self.doc, &patch) {
            self.dirty = true;
            self.set_status(format!("fill: {n} cells"));
        }
    }

    /// Dropper pick: copy the committed cell's fg+bg into the pots verbatim
    /// (transparent bg included). Never paints, commits, or switches tools;
    /// false over empty space (pots untouched).
    pub fn pick_at(&mut self, x: i32, y: i32) -> bool {
        let (x, y) = self.resolve_guard(x, y);
        match self.doc.cell(x, y) {
            Some(c) => {
                self.fg = c.fg;
                self.fg_empty = false;
                self.bg = c.bg;
                let bg = self.bg_label();
                self.set_status(format!(
                    "picked '{}' · fg {} · bg {bg}",
                    self.ch_name(&c.ch),
                    Self::paint_label(&self.fg)
                ));
                true
            }
            None => {
                self.set_status("dropper: empty");
                false
            }
        }
    }

    /// Pencil right-click pick: the cell's character into the pencil, pots
    /// untouched.
    pub fn pick_char_at(&mut self, x: i32, y: i32) -> bool {
        let (x, y) = self.resolve_guard(x, y);
        match self.doc.cell(x, y) {
            Some(c) => {
                self.ch = c.ch.clone();
                self.set_status(format!("picked '{}' char", self.ch_name(&c.ch)));
                true
            }
            None => {
                self.set_status("pick: empty");
                false
            }
        }
    }

    /// Dropper left-click pick: the cell's fg into the fg pot (bg pot
    /// and pencil char untouched).
    pub fn pick_fg_at(&mut self, x: i32, y: i32) -> bool {
        let (x, y) = self.resolve_guard(x, y);
        match self.doc.cell(x, y) {
            Some(c) => {
                self.fg = c.fg;
                self.fg_empty = false;
                self.set_status(format!(
                    "picked '{}' · fg {}",
                    self.ch_name(&c.ch),
                    Self::paint_label(&self.fg)
                ));
                true
            }
            None => {
                self.set_status("dropper: empty");
                false
            }
        }
    }

    /// Dropper right-click pick: the cell's bg into the bg pot
    /// (transparent stays transparent; fg pot and pencil untouched).
    pub fn pick_bg_at(&mut self, x: i32, y: i32) -> bool {
        let (x, y) = self.resolve_guard(x, y);
        match self.doc.cell(x, y) {
            Some(c) => {
                self.bg = c.bg;
                let bg = self.bg_label();
                self.set_status(format!("picked '{}' bg {bg}", self.ch_name(&c.ch)));
                true
            }
            None => {
                self.set_status("dropper: empty");
                false
            }
        }
    }

    /// Display name for a picked glyph (control chars become `?`).
    fn ch_name(&self, ch: &str) -> String {
        if ch.chars().any(|c| c.is_control()) {
            return "?".to_string();
        }
        ch.to_string()
    }

    /// Patch for a line-tip reshape to `cur`: the redrawn run in the old
    /// run's own colors, the stale segment erased where uncovered, and the
    /// arrowhead re-pointed. Preview and commit share it so they match.
    fn tip_patch(
        &self,
        tip: (i32, i32),
        anchor: (i32, i32),
        cells: &[(i32, i32)],
        arrow: bool,
        cur: (i32, i32),
    ) -> Layer {
        let mut patch = self.tint(&draw::draw_line(anchor.0, anchor.1, cur.0, cur.1, false));
        let (fg, bg, bold, italic) = self.reshape_paint(tip, cells);
        Self::recolor_patch(&mut patch, &fg, &bg, bold, italic);
        for (sx, sy) in cells {
            if patch.get(*sx, *sy).is_none() {
                patch.set(*sx, *sy, Cell::erased());
            }
        }
        if arrow {
            // The head follows the redrawn line's vertical-first approach.
            let head = Self::arrowhead_for(anchor.0, anchor.1, cur.0, cur.1, false);
            patch.set(cur.0, cur.1, Cell::styled(head, fg, bg, bold, italic));
        }
        self.snap_active(&mut patch);
        patch
    }

    /// Preview layer of the non-transparent cells in `cells`.
    fn paint_preview(cells: impl Iterator<Item = ((i32, i32), Cell)>) -> Layer {
        let mut preview = Layer::new();
        for ((cx, cy), cell) in cells {
            if !cell.is_transparent() {
                preview.set(cx, cy, cell);
            }
        }
        preview
    }

    /// Extend the live entity drag (move / resize / tip / stamp).
    fn update_select_drag(&mut self, x: i32, y: i32, shift: bool) {
        let (x, y) = self.resolve_guard(x, y);
        self.cursor = (x, y);
        let drag = match self.select_drag.clone() {
            Some(d) => d,
            None => return,
        };
        match drag {
            SelectDrag::Move {
                origin,
                grab_dx,
                grab_dy,
                widget,
                ..
            } => {
                let dx = x - (origin.x + grab_dx);
                let dy = y - (origin.y + grab_dy);
                let moved = dx != 0 || dy != 0;
                self.select_drag = Some(SelectDrag::Move {
                    origin,
                    grab_dx,
                    grab_dy,
                    moved,
                    widget,
                });
                if !moved {
                    self.scratch.clear();
                    return;
                }
                // Ghost preview: translated selection cells (the accumulated
                // multi-select set, or the rect contents).
                let mut preview = Layer::new();
                for ((cx, cy), cell) in self.selected_content_cells() {
                    preview.set(
                        cx.saturating_add(dx),
                        cy.saturating_add(dy),
                        cell,
                    );
                }
                self.scratch = preview;
                self.set_status(format!("move {dx:+},{dy:+} · release to drop"));
            }
            SelectDrag::ResizeWidget {
                idx,
                corner,
                start,
                ..
            } => {
                let kind = self
                    .doc
                    .widgets
                    .get(idx)
                    .map(|w| w.kind.clone())
                    .unwrap_or_default();
                let r =
                    Self::widget_resize_rect(&start, &kind, corner, (x, y), shift);
                self.select_drag = Some(SelectDrag::ResizeWidget {
                    idx,
                    corner,
                    start,
                    current: r,
                });
                self.scratch = self.bake_widget_preview(idx, &r);
                self.set_status(format!("resize {}x{}", r.w, r.h));
            }
            SelectDrag::ResizeSel {
                corner,
                start,
                ..
            } => {
                let r = Self::sel_resize_rect(&start, corner, (x, y), shift);
                self.select_drag = Some(SelectDrag::ResizeSel {
                    corner,
                    start,
                    current: r,
                });
                self.history.set_selection(Some(r));
                self.scratch.clear();
                self.set_status(format!("selection {}x{}", r.w, r.h));
            }
            SelectDrag::Tip {
                tip,
                anchor,
                cells,
                arrow,
            } => {
                self.scratch = self.tip_patch(tip, anchor, &cells, arrow, (x, y));
                self.set_status("line tip · release to commit");
            }
            SelectDrag::MoveBox {
                origin,
                grab_dx,
                grab_dy,
                moved: _,
                attachments,
            } => {
                let dx = x - (origin.x + grab_dx);
                let dy = y - (origin.y + grab_dy);
                let moved = dx != 0 || dy != 0;
                self.select_drag = Some(SelectDrag::MoveBox {
                    origin,
                    grab_dx,
                    grab_dy,
                    moved,
                    attachments: attachments.clone(),
                });
                if !moved {
                    self.scratch.clear();
                    return;
                }
                // Ghost preview: moved box content plus reflowed connectors;
                // the origin stays visible until drop.
                let idx = self.doc.active;
                let (box_part, conn_part) = entity::move_box_parts(
                    &self.doc.layers[idx].layer,
                    &origin,
                    &attachments,
                    dx,
                    dy,
                );
                self.scratch = Self::paint_preview(
                    box_part.entries().chain(conn_part.entries()),
                );
                self.set_status(format!("move box {dx:+},{dy:+} · release to drop"));
            }
            SelectDrag::ResizeBox {
                corner,
                start,
                style,
                ..
            } => {
                let r = Self::box_resize_rect(&start, corner, (x, y), shift);
                self.select_drag = Some(SelectDrag::ResizeBox {
                    corner,
                    start,
                    style,
                    current: r,
                });
                let mut patch = self.box_outline_patch(&start, style, &r);
                self.snap_active(&mut patch);
                self.scratch = patch;
                self.set_status(format!("resize {}x{}", r.w, r.h));
            }
            SelectDrag::MoveLine { run, moved: _ } => {
                let (dir, units) = entity::line_drag_delta(&run, (x, y));
                let moved = units != 0;
                self.select_drag = Some(SelectDrag::MoveLine {
                    run: run.clone(),
                    moved,
                });
                if !moved {
                    self.scratch.clear();
                    return;
                }
                let idx = self.doc.active;
                let patch = entity::move_line_patch(
                    &self.doc.layers[idx].layer,
                    &run,
                    dir,
                    units,
                );
                self.scratch = Self::paint_preview(patch.entries());
                self.set_status(format!("slide line {units} · release to drop"));
            }
            SelectDrag::Stamp { .. } => {
                self.update_stamp(x, y);
            }
        }
    }

    /// Release an entity drag: exactly one undo entry per gesture.
    fn end_select_drag(&mut self) {
        let drag = match self.select_drag.take() {
            Some(d) => d,
            None => return,
        };
        self.scratch.clear();
        match drag {
            SelectDrag::Move {
                origin,
                grab_dx,
                grab_dy,
                moved,
                widget,
            } => {
                if !moved {
                    // Click without drag: keep the selection.
                    self.set_status("select · kept");
                    return;
                }
                let dx = self.cursor.0 - (origin.x + grab_dx);
                let dy = self.cursor.1 - (origin.y + grab_dy);
                self.commit_move(origin, dx, dy, widget);
            }
            SelectDrag::ResizeWidget { idx, current, start, .. } => {
                if current == start {
                    self.set_status("resize · unchanged");
                    return;
                }
                self.commit_widget_resize(idx, current);
            }
            SelectDrag::ResizeSel { current, .. } => {
                // Selection-only resize: no content moves, no undo entry.
                self.history.set_selection(Some(current));
                self.set_status(format!("selection {}x{}", current.w, current.h));
            }
            SelectDrag::Tip {
                tip,
                anchor,
                cells,
                arrow,
            } => {
                let cur = self.cursor;
                if cur == tip {
                    self.set_status("line tip · unchanged");
                    return;
                }
                let patch = self.tip_patch(tip, anchor, &cells, arrow, cur);
                self.history.set_pending_selection(self.gesture_sel);
                if self.history.commit(&mut self.doc, &patch) {
                    self.dirty = true;
                }
                self.history.clear_selection();
                self.selected_widget = None;
                self.set_status("line reshaped");
            }
            SelectDrag::MoveBox {
                origin,
                grab_dx,
                grab_dy,
                moved,
                attachments,
            } => {
                if !moved {
                    // Click without drag: keep the selection.
                    self.set_status("grab · kept");
                    return;
                }
                let dx = self.cursor.0 - (origin.x + grab_dx);
                let dy = self.cursor.1 - (origin.y + grab_dy);
                self.commit_move_box(&origin, &attachments, dx, dy);
            }
            SelectDrag::ResizeBox { start, style, current, .. } => {
                if current == start {
                    self.set_status("resize · unchanged");
                    return;
                }
                self.commit_box_resize(&start, style, &current);
            }
            SelectDrag::MoveLine { run, moved } => {
                if !moved {
                    self.set_status("grab · kept");
                    return;
                }
                let (dir, units) = entity::line_drag_delta(
                    &run,
                    (self.cursor.0, self.cursor.1),
                );
                if units == 0 {
                    self.set_status("grab · kept");
                    return;
                }
                let idx = self.doc.active;
                let mut patch = entity::move_line_patch(
                    &self.doc.layers[idx].layer,
                    &run,
                    dir,
                    units,
                );
                self.snap_active(&mut patch);
                self.history.set_pending_selection(self.gesture_sel);
                if self.history.commit(&mut self.doc, &patch) {
                    self.dirty = true;
                }
                // Selection follows the run to its new home.
                let (mut x0, mut y0, mut x1, mut y1) =
                    (i32::MAX, i32::MAX, i32::MIN, i32::MIN);
                for pos in &run.positions {
                    let nx = pos.0.saturating_add(dir.0.saturating_mul(units));
                    let ny = pos.1.saturating_add(dir.1.saturating_mul(units));
                    x0 = x0.min(nx);
                    y0 = y0.min(ny);
                    x1 = x1.max(nx);
                    y1 = y1.max(ny);
                }
                if x0 <= x1 && y0 <= y1 {
                    self.history.set_selection(Some(Rect::from_points(x0, y0, x1, y1)));
                }
                self.set_status(format!("line slid {units}"));
            }
            SelectDrag::Stamp { kind } => {
                let Some(a) = self.anchor else { return };
                let r = Self::stamp_rect(a, (self.cursor.0, self.cursor.1), &kind);
                self.commit_stamp(kind, r);
            }
        }
    }

    /// Resize `start` by dragging `corner` to `cursor`, keeping the opposite
    /// corner/edge fixed. The moving edge is clamped to stay at least
    /// `min_w`/`min_h` cells from the fixed edge, so the fixed corner never
    /// moves and the rect never flips (dragging past it just stops).
    /// `square` expands the shorter axis; `lock_h` pins the vertical span
    /// (single-row widgets). Edge handles only move one axis.
    pub(super) fn resize_rect_fixed(
        start: &Rect,
        corner: Handle,
        cursor: (i32, i32),
        square: bool,
        min_w: u32,
        min_h: u32,
        lock_h: bool,
    ) -> Rect {
        let (x0, y0) = (start.x, start.y);
        let x1 = start.right();
        let y1 = start.bottom();
        // The corner/edge that stays put: spans must be anchored here, not at
        // the top-left, or W/N/NW/NE/SW handlers move the wrong edge.
        let (fx, fy) = corner.opposite_corner(start);
        let moves_x = corner.is_corner() || matches!(corner, Handle::E | Handle::W);
        // `lock_h` pins single-row widgets vertically but must not lock x.
        let moves_y = !lock_h && (corner.is_corner() || matches!(corner, Handle::N | Handle::S));

        let (mut nx, mut ny) = if square && corner.is_corner() {
            Self::square_from_corner(start, corner, cursor)
        } else {
            cursor
        };

        let min_w = min_w.max(1) as i64;
        let min_h = min_h.max(1) as i64;
        let nxi = nx as i64;
        let nyi = ny as i64;
        match corner {
            Handle::NW => {
                nx = nxi.min(x1 as i64 - (min_w - 1)).max(i32::MIN as i64) as i32;
                ny = nyi.min(y1 as i64 - (min_h - 1)).max(i32::MIN as i64) as i32;
            }
            Handle::NE => {
                nx = nxi.max(x0 as i64 + (min_w - 1)).min(i32::MAX as i64) as i32;
                ny = nyi.min(y1 as i64 - (min_h - 1)).max(i32::MIN as i64) as i32;
            }
            Handle::SE => {
                nx = nxi.max(x0 as i64 + (min_w - 1)).min(i32::MAX as i64) as i32;
                ny = nyi.max(y0 as i64 + (min_h - 1)).min(i32::MAX as i64) as i32;
            }
            Handle::SW => {
                nx = nxi.min(x1 as i64 - (min_w - 1)).max(i32::MIN as i64) as i32;
                ny = nyi.max(y0 as i64 + (min_h - 1)).min(i32::MAX as i64) as i32;
            }
            Handle::N => {
                ny = nyi.min(y1 as i64 - (min_h - 1)).max(i32::MIN as i64) as i32;
            }
            Handle::S => {
                ny = nyi.max(y0 as i64 + (min_h - 1)).min(i32::MAX as i64) as i32;
            }
            Handle::W => {
                nx = nxi.min(x1 as i64 - (min_w - 1)).max(i32::MIN as i64) as i32;
            }
            Handle::E => {
                nx = nxi.max(x0 as i64 + (min_w - 1)).min(i32::MAX as i64) as i32;
            }
        }

        let (mut rx, mut rw) = if moves_x {
            let lo = (fx as i64).min(nx as i64);
            let hi = (fx as i64).max(nx as i64);
            (
                lo as i32,
                (hi - lo + 1).clamp(0, u32::MAX as i64) as u32,
            )
        } else {
            (start.x, start.w)
        };
        let (mut ry, mut rh) = if moves_y {
            let lo = (fy as i64).min(ny as i64);
            let hi = (fy as i64).max(ny as i64);
            (
                lo as i32,
                (hi - lo + 1).clamp(0, u32::MAX as i64) as u32,
            )
        } else {
            (start.y, start.h)
        };
        // Guard against a zero span at the coordinate extremes.
        if rw == 0 {
            rx = fx;
            rw = 1;
        }
        if rh == 0 {
            ry = fy;
            rh = 1;
        }
        Rect::new(rx, ry, rw, rh)
    }

    /// Resize rect for a drawn-box handle drag: corners resize both axes
    /// (shift constrains to square); edge handles resize one axis. Minimum
    /// 2×2 so a rebaked outline keeps its corners.
    fn box_resize_rect(
        start: &Rect,
        corner: Handle,
        cursor: (i32, i32),
        square: bool,
    ) -> Rect {
        Self::resize_rect_fixed(start, corner, cursor, square, 2, 2, false)
    }

    /// Resize rect for the selection itself (rubber-adjust): the selection
    /// can be as small as 1×1 (no content is moved).
    fn sel_resize_rect(
        start: &Rect,
        corner: Handle,
        cursor: (i32, i32),
        square: bool,
    ) -> Rect {
        Self::resize_rect_fixed(start, corner, cursor, square, 1, 1, false)
    }

    /// Outline patch for resizing the drawn box `start` to `r`: erase the
    /// old perimeter border glyphs (interior text is never touched) and paint
    /// the new outline. The new outline inherits each cell's nearest old
    /// outline colors, so a uniform box rebakes exactly.
    fn box_outline_patch(
        &self,
        start: &Rect,
        style: draw::BoxStyle,
        r: &Rect,
    ) -> Layer {
        let idx = self.doc.active;
        let committed = &self.doc.layers[idx].layer;
        let mut patch = Layer::new();
        let x1 = start.x as i64 + start.w as i64 - 1;
        let y1 = start.y as i64 + start.h as i64 - 1;
        // Old outline colors, so the rebake preserves them instead of
        // normalizing to one pot color (see below).
        let mut old_outline: Vec<((i32, i32), Cell)> = Vec::new();
        for x in start.x as i64..=x1.min(i32::MAX as i64) {
            for &y in &[start.y as i64, y1] {
                if y > i32::MAX as i64 {
                    continue;
                }
                if let Some(c) = committed.get(x as i32, y as i32) {
                    if entity::is_border_glyph(&c.ch) {
                        patch.set(x as i32, y as i32, Cell::erased());
                        old_outline.push(((x as i32, y as i32), c));
                    }
                }
            }
        }
        for y in start.y as i64..=y1.min(i32::MAX as i64) {
            for &x in &[start.x as i64, x1] {
                if x > i32::MAX as i64 {
                    continue;
                }
                if let Some(c) = committed.get(x as i32, y as i32) {
                    if entity::is_border_glyph(&c.ch) {
                        patch.set(x as i32, y as i32, Cell::erased());
                        old_outline.push(((x as i32, y as i32), c));
                    }
                }
            }
        }
        // Fallback when the old outline has no usable color (e.g. the
        // selection corner held no border cell): old top-left, else pots.
        let fallback = committed
            .get(start.x, start.y)
            .map(|c| (c.fg.clone(), c.bg.clone(), c.bold, c.italic))
            .unwrap_or((PaintColor::theme("foreground"), None, false, false));
        // Nearest-neighbor sampling, capped: gigantic outlines fall back
        // to the uniform color instead of an O(P·Q) scan per mousemove.
        const MAX_SAMPLE_CELLS: usize = 4000;
        let sample = |x: i32, y: i32| -> (PaintColor, Option<PaintColor>, bool, bool) {
            if old_outline.len() > MAX_SAMPLE_CELLS {
                return fallback.clone();
            }
            let mut best: Option<(u64, &Cell)> = None;
            for (pos, cell) in &old_outline {
                if pos.0 == x && pos.1 == y {
                    return (
                        cell.fg.clone(),
                        cell.bg.clone(),
                        cell.bold,
                        cell.italic,
                    );
                }
                let d = pos.0.abs_diff(x) as u64 + pos.1.abs_diff(y) as u64;
                if best.is_none_or(|(bd, _)| d < bd) {
                    best = Some((d, cell));
                }
            }
            best.map(|(_, c)| {
                (c.fg.clone(), c.bg.clone(), c.bold, c.italic)
            })
            .unwrap_or_else(|| fallback.clone())
        };
        for ((dx, dy), cell) in draw::draw_box(*r, style).entries() {
            let (fg, bg, bold, italic) = sample(dx, dy);
            patch.set(dx, dy, Cell::styled(cell.ch, fg, bg, bold, italic));
        }
        patch
    }

    /// Commit a drawn-box move: box cells + reflowed connectors in one undo
    /// entry. The whole diff is snapped so the vacated perimeter unsnaps its
    /// neighbours, then the moved cells are restored so snapping never
    /// re-glyphs them.
    fn commit_move_box(
        &mut self,
        origin: &Rect,
        attachments: &[entity::Attachment],
        dx: i32,
        dy: i32,
    ) {
        let idx = self.doc.active;
        let (box_part, conn_part) = entity::move_box_parts(
            &self.doc.layers[idx].layer,
            origin,
            attachments,
            dx,
            dy,
        );
        // Moved box content, restored after snapping.
        let protected: Vec<((i32, i32), Cell)> = box_part
            .entries()
            .filter(|(_, c)| !c.is_transparent())
            .collect();
        let mut patch = box_part;
        patch.set_from(&conn_part);
        self.snap_active(&mut patch);
        for ((px, py), c) in protected {
            patch.set(px, py, c);
        }
        self.history.set_pending_selection(self.gesture_sel);
        if self.history.commit(&mut self.doc, &patch) {
            self.dirty = true;
        }
        let new_sel = Rect::new(
            origin.x.saturating_add(dx),
            origin.y.saturating_add(dy),
            origin.w,
            origin.h,
        );
        self.history.set_selection(Some(new_sel));
        self.set_status(format!("moved box {dx:+},{dy:+}"));
    }

    /// Commit a drawn-box resize: rebaked outline in one undo entry, with
    /// the selection following the new rect.
    fn commit_box_resize(
        &mut self,
        start: &Rect,
        style: draw::BoxStyle,
        r: &Rect,
    ) {
        let mut patch = self.box_outline_patch(start, style, r);
        self.snap_active(&mut patch);
        self.history.set_pending_selection(self.gesture_sel);
        if self.history.commit(&mut self.doc, &patch) {
            self.dirty = true;
        }
        self.history.set_selection(Some(*r));
        self.set_status(format!("resized {}x{}", r.w, r.h));
    }

    /// Commit a block move: erase the origin cells, paint them translated,
    /// then snap. Two passes (erase all, then paint all) so an overlapping
    /// target always wins regardless of `HashMap` iteration order.
    fn commit_move(&mut self, origin: Rect, dx: i32, dy: i32, widget: Option<usize>) {
        let moves_widgets = widget.is_some() || !self.sel_widgets.is_empty();
        let widgets_before = moves_widgets.then(|| self.doc.widgets.clone());
        // Exact selection cells (multi-select) or the active-layer content
        // inside the selection rect.
        let moving: Vec<((i32, i32), Cell)> = self.selected_content_cells();
        let mut patch = Layer::new();
        for ((cx, cy), _) in &moving {
            patch.set(*cx, *cy, Cell::erased());
        }
        // Remember the translated cells so snapping can never re-glyph the
        // moved content; only the structure left behind gets tidied.
        let mut protected: Vec<((i32, i32), Cell)> = Vec::with_capacity(moving.len());
        for ((cx, cy), cell) in &moving {
            let (tx, ty) = (cx.saturating_add(dx), cy.saturating_add(dy));
            patch.set(tx, ty, cell.clone());
            protected.push(((tx, ty), cell.clone()));
        }
        // Widget entities ride along with their cells (single select plus
        // every widget in a multi-selection).
        for idx in widget.into_iter().chain(self.sel_widgets.iter().copied()) {
            if let Some(w) = self.doc.widgets.get_mut(idx) {
                w.rect.x = w.rect.x.saturating_add(dx);
                w.rect.y = w.rect.y.saturating_add(dy);
            }
        }
        let layer_idx = self.doc.active;
        self.snap_active(&mut patch);
        for ((px, py), c) in protected {
            patch.set(px, py, c);
        }
        if self.history.commit_full(
            &mut self.doc,
            layer_idx,
            &patch,
            self.gesture_sel,
            widgets_before,
        ) {
            self.dirty = true;
        }
        if let Some(cells) = self.sel_cells.take() {
            // Multi-selection follows its cells to their new home.
            self.sel_cells = Some(
                cells
                    .into_iter()
                    .map(|(x, y)| (x.saturating_add(dx), y.saturating_add(dy)))
                    .collect(),
            );
            self.refresh_selection_bbox();
        } else {
            let new_sel = Rect::new(
                origin.x.saturating_add(dx),
                origin.y.saturating_add(dy),
                origin.w,
                origin.h,
            );
            self.history.set_selection(Some(new_sel));
        }
        self.set_status(format!("moved {dx:+},{dy:+}"));
    }

    /// Release: commit one undo entry (or nothing for no-ops).
    pub fn end_stroke(&mut self) {
        // A release also ends a right-button gesture; leaving the flag set
        // would gate every later left-button commit.
        self.right_drawing = false;
        if !self.drawing {
            return;
        }
        // Entity drags commit through their own paths.
        if self.select_drag.is_some() {
            self.end_select_drag();
            self.anchor = None;
            self.drawing = false;
            self.sel_at_press = None;
            self.refresh_hover();
            return;
        }
        match self.tool {
            Tool::Pencil | Tool::Erase | Tool::Box | Tool::Line | Tool::Color => {
                if self.scratch.is_empty() {
                    self.anchor = None;
                    self.drawing = false;
                    return;
                }
                let mut patch = std::mem::take(&mut self.scratch);
                if self.tool == Tool::Erase {
                    // Erasing a line stem must unsnap the junction it left.
                    self.snap_active(&mut patch);
                }
                // Erasing a widget's last cells drops its entity with the
                // cells; invisible entities would stay clickable and saved.
                let widgets_before = if self.tool == Tool::Erase {
                    self.prune_erased_widgets(&patch)
                } else {
                    None
                };
                let layer_idx = self.doc.active;
                self.history.set_pending_selection(None);
                if self.history.commit_full(
                    &mut self.doc,
                    layer_idx,
                    &patch,
                    self.gesture_sel,
                    widgets_before,
                ) {
                    self.dirty = true;
                }
                self.anchor = None;
                self.drawing = false;
            }
            Tool::Select => {
                // A click without drag clears, unless the press picked an
                // entity (then it keeps it); a rubber-band keeps its rect and
                // commits nothing.
                if self.sel_at_press.is_none() {
                    if let Some(a) = self.anchor {
                        if a == self.cursor {
                            self.history.clear_selection();
                            self.selected_widget = None;
                            self.set_status("select · cleared");
                        }
                    }
                }
                self.anchor = None;
                self.drawing = false;
                self.sel_at_press = None;
            }
            Tool::Fill | Tool::Dropper | Tool::Text | Tool::Pan => {
                self.anchor = None;
                self.drawing = false;
            }
        }
        self.refresh_hover();
    }

    /// Esc: cancel a shape gesture, commit pending text, else clear drag
    /// state / disarm a widget / clear the selection.
    pub fn cancel_stroke(&mut self) {
        self.right_drawing = false;
        if self.text_start.is_some() {
            // Commit before `gesture_sel` is cleared: the undo entry must
            // restore the selection the session started from.
            self.commit_text();
            self.gesture_sel = None;
            self.pending_delete_layer = None;
            self.pending_delete_at = None;
            return;
        }
        self.gesture_sel = None;
        self.pending_delete_layer = None;
        self.pending_delete_at = None;
        if self.select_drag.is_some() {
            self.select_drag = None;
            self.scratch.clear();
            self.anchor = None;
            self.drawing = false;
            self.sel_at_press = None;
            self.set_status("cancelled");
            return;
        }
        if self.drawing {
            self.scratch.clear();
            self.anchor = None;
            self.drawing = false;
            self.set_status("cancelled");
            return;
        }
        if self.pending_widget.take().is_some() {
            self.set_status("widget disarmed");
            return;
        }
        if self.history.selection().is_some() {
            // Full clear: also drop any multi-select cell set so a later
            // Shift-click cannot seed itself from an Esc'd selection.
            self.clear_selection_state();
            self.set_status("select · cleared");
        }
    }

    /// Right-click eyedropper: the same fg+bg pick as the Dropper tool.
    pub fn grab_at(&mut self, x: i32, y: i32) -> bool {
        self.pick_at(x, y)
    }

    /// Delete clears the live selection if any, else one cell at the cursor.
    pub fn delete_at_cursor(&mut self) {
        if self.tool == Tool::Text && self.text_start.is_some() {
            self.text_delete();
            return;
        }
        if let Some(r) = self.history.selection() {
            let mut patch = Layer::new();
            if let Some(cells) = self.sel_cells.clone() {
                // Exact multi-select cells.
                for (x, y) in cells {
                    patch.set(x, y, Cell::erased());
                }
            } else {
                // Walk the layer's own cells: a crafted selection rect can
                // claim a `u32::MAX` span, and erasing empty space is a
                // no-op in the diff anyway.
                let layer = self.doc.active_layer();
                for ((x, y), _) in layer.entries() {
                    if r.contains(x, y) {
                        patch.set(x, y, Cell::erased());
                    }
                }
            }
            // Snapping downgrades junctions the cut disconnected.
            let idx = self.doc.active;
            self.snap_active(&mut patch);
            // Cutting a widget clear drops its entity with its cells.
            let widgets_before = self.prune_erased_widgets(&patch);
            // Undo must restore the selection the cut removed.
            self.history.set_pending_selection(None);
            if self
                .history
                .commit_full(&mut self.doc, idx, &patch, Some(r), widgets_before)
            {
                self.dirty = true;
                self.set_status("selection cut");
            }
            self.history.clear_selection();
            self.selected_widget = None;
            self.clear_cell_selection();
            return;
        }
        let mut patch = Layer::new();
        patch.set(self.cursor.0, self.cursor.1, Cell::erased());
        // Match the eraser/cut paths: unsnap the junction this removal
        // disconnects.
        let idx = self.doc.active;
        self.snap_active(&mut patch);
        // Deleting a widget's last cell drops its entity with it.
        let widgets_before = self.prune_erased_widgets(&patch);
        // Keyboard delete is not a canvas gesture: there is no selection to
        // restore, so never reuse a stale `gesture_sel`.
        self.history.set_pending_selection(None);
        if self
            .history
            .commit_full(&mut self.doc, idx, &patch, None, widgets_before)
        {
            self.dirty = true;
            self.set_status("cleared 1 cell");
        }
    }

    /// Move the cursor by `(dx, dy)`; a live gesture follows the cursor, so
    /// keyboard drawing (Box/Line sizing, pencil freehand, rubber-band
    /// selection) behaves like a mouse drag.
    pub fn key_move(&mut self, dx: i32, dy: i32) {
        if self.options.wrap_cursor {
            let gw = self.doc.grid.0.max(1) as i32;
            let gh = self.doc.grid.1.max(1) as i32;
            self.cursor.0 = (self.cursor.0 + dx).rem_euclid(gw);
            self.cursor.1 = (self.cursor.1 + dy).rem_euclid(gh);
        } else {
            self.move_cursor(dx, dy);
        }
        // The keyboard cursor acts as the pointer for hover previews.
        self.hover_on_canvas = true;
        if self.drawing {
            let (x, y) = self.cursor;
            self.update_stroke(x, y, false);
        }
        self.refresh_hover();
    }

    /// Keyboard primary/secondary click. Primary starts (or ends) a stroke at
    /// the cursor; secondary mirrors right-click semantics per tool.
    pub fn key_draw(&mut self, secondary: bool) {
        if self.drawing {
            self.end_stroke();
            return;
        }
        if self.is_renaming_layer() {
            self.commit_layer_rename();
        }
        let (x, y) = self.cursor;
        if secondary {
            match self.tool {
                Tool::Pencil => {
                    self.pick_char_at(x, y);
                }
                Tool::Box | Tool::Line => {
                    self.start_stroke(x, y, true);
                    self.right_drawing = true;
                }
                Tool::Dropper => {
                    self.pick_bg_at(x, y);
                }
                _ => {
                    self.grab_at(x, y);
                }
            }
            return;
        }
        if self.pending_widget.is_some() {
            self.start_stamp(x, y, false);
            self.end_stroke();
        } else {
            self.start_stroke(x, y, false);
        }
    }

    /// Cancel: end a live stroke without committing, else drop the selection.
    pub fn key_cancel(&mut self) {
        if self.drawing {
            self.cancel_stroke();
        } else {
            self.clear_selection_state();
            self.set_status("cancelled");
        }
    }

    /// Select the whole document content (or the full grid when empty).
    pub fn select_all(&mut self) {
        let b = omaframe::model::content_bounds(&self.doc).unwrap_or_else(|| {
            Rect::new(0, 0, self.doc.grid.0.max(1), self.doc.grid.1.max(1))
        });
        self.history.set_selection(Some(b));
        self.set_status(format!(
            "selected {}x{} at {},{}",
            b.w, b.h, b.x, b.y
        ));
    }

    /// Drop the selection (keyboard Esc / `v` toggle).
    pub fn clear_selection(&mut self) {
        self.clear_selection_state();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::test_support::*;

    #[test]
    fn box_shift_constrains_to_square_gesture() {
        let mut app = App::new(test_doc(), None);
        app.set_tool(Tool::Box);
        app.start_stroke(1, 1, true);
        app.update_stroke(6, 3, true);
        app.end_stroke();
        // 5-wide × 2-tall drag squares to 5×5, anchor fixed.
        assert_eq!(app.doc.cell(1, 1).unwrap().ch, "┌");
        assert_eq!(app.doc.cell(6, 1).unwrap().ch, "┐");
        assert_eq!(app.doc.cell(6, 6).unwrap().ch, "┘");
        assert_eq!(app.doc.cell(1, 6).unwrap().ch, "└");
    }

    #[test]
    fn box_round_toggle_draws_rounded_corners() {
        let mut app = App::new(test_doc(), None);
        app.set_tool(Tool::Box);
        app.start_stroke(0, 0, false);
        app.update_stroke(4, 3, false);
        app.end_stroke();
        assert_eq!(app.doc.cell(0, 0).unwrap().ch, "┌");
        app.toggle_option(Toggle::Round);
        assert!(app.toggle_on(Toggle::Round));
        app.start_stroke(10, 0, false);
        app.update_stroke(14, 3, false);
        app.end_stroke();
        assert_eq!(app.doc.cell(10, 0).unwrap().ch, "╭");
        assert_eq!(app.doc.cell(14, 0).unwrap().ch, "╮");
        assert_eq!(app.doc.cell(14, 3).unwrap().ch, "╯");
        assert_eq!(app.doc.cell(10, 3).unwrap().ch, "╰");
        assert_eq!(app.history.undo_len(), 2);
        app.set_tool(Tool::Line);
        app.start_stroke(0, 10, false);
        app.update_stroke(4, 13, false);
        app.end_stroke();
        let bend = app.doc.cell(0, 13).unwrap();
        assert_eq!(bend.ch, "╰", "rounded bend, got {}", bend.ch);
    }

    #[test]
    fn line_shift_flips_bend_axis() {
        let mut app = App::new(test_doc(), None);
        app.set_tool(Tool::Line);
        app.start_stroke(0, 0, false);
        app.update_stroke(4, 2, false);
        app.end_stroke();
        assert_eq!(app.doc.cell(0, 2).unwrap().ch, "└", "vertical-first bend");
        let mut app = App::new(test_doc(), None);
        app.set_tool(Tool::Line);
        app.start_stroke(0, 0, true);
        app.update_stroke(4, 2, true);
        app.end_stroke();
        assert_eq!(app.doc.cell(4, 0).unwrap().ch, "┐", "horizontal-first bend");
    }

    #[test]
    fn pencil_drag_commits_one_undo_entry_and_undo_clears_it() {
        let mut app = App::new(test_doc(), None);
        app.start_stroke(1, 1, false);
        app.update_stroke(2, 1, false);
        app.update_stroke(3, 1, false);
        assert!(!app.scratch.is_empty());
        app.end_stroke();
        assert!(app.scratch.is_empty());
        assert_eq!(app.history.undo_len(), 1);
        assert!(app.doc.cell(1, 1).is_some());
        assert!(app.doc.cell(3, 1).is_some());
        app.undo();
        assert_eq!(app.doc.cell(1, 1), None);
        assert_eq!(app.doc.cell(3, 1), None);
        app.redo();
        assert!(app.doc.cell(2, 1).is_some());
    }

    #[test]
    fn erase_paints_single_cells_and_unsnaps_on_commit() {
        let mut doc = test_doc();
        doc.active_layer_mut().set(5, 5, Cell::new("x", theme_name(7), None));
        let mut app = App::new(doc, None);
        app.set_tool(Tool::Erase);
        app.start_stroke(5, 5, false);
        app.update_stroke(6, 5, false);
        app.update_stroke(6, 6, false);
        app.end_stroke();
        assert_eq!(app.doc.cell(5, 5), None);
        assert_eq!(app.history.undo_len(), 1);
    }

    #[test]
    fn eraser_unsnaps_junction() {
        let mut app = App::new(test_doc(), None);
        let mut patch = Layer::new();
        patch.set(2, 2, Cell::new("┼", theme_name(7), None));
        patch.set(1, 2, Cell::new("─", theme_name(7), None));
        patch.set(3, 2, Cell::new("─", theme_name(7), None));
        patch.set(2, 1, Cell::new("│", theme_name(7), None));
        patch.set(2, 3, Cell::new("│", theme_name(7), None));
        assert!(app.history.commit(&mut app.doc, &patch));
        app.set_tool(Tool::Erase);
        app.start_stroke(3, 2, false);
        app.end_stroke();
        assert_eq!(app.doc.cell(2, 2).unwrap().ch, "┤", "┼ downgrades");
        assert_eq!(app.doc.cell(3, 2), None);
    }

    #[test]
    fn fill_paints_empty_region_with_blocks_and_recolors_content() {
        let mut app = App::new(test_doc(), None);
        app.fg = theme_name(1);
        app.bg = None;
        app.visible = (20, 10);
        app.set_tool(Tool::Fill);
        app.start_stroke(2, 2, false);
        assert_eq!(app.history.undo_len(), 1, "one click, one entry");
        let c = app.doc.cell(2, 2).expect("filled");
        assert_eq!(c.ch, "█");
        assert_eq!(c.fg, theme_name(1));
        assert_eq!(app.doc.cell(19, 9).unwrap().ch, "█", "viewport edge");
        assert_eq!(app.doc.cell(20, 9), None, "clamped at viewport");
        assert_eq!(app.doc.cell(2, 10), None, "clamped at viewport");
        app.fg = theme_name(2);
        app.start_stroke(2, 2, false);
        assert_eq!(app.doc.cell(2, 2).unwrap().fg, theme_name(2));
        assert_eq!(app.doc.cell(2, 2).unwrap().ch, "█", "glyph kept");
        assert_eq!(app.history.undo_len(), 2);
    }

    #[test]
    fn color_recolors_without_changing_glyphs() {
        let mut doc = test_doc();
        doc.active_layer_mut().set(
            3,
            3,
            Cell::styled("Z", theme_name(1), None, true, false),
        );
        let mut app = App::new(doc, None);
        app.fg = theme_name(4);
        app.bg = Some(theme_name(5));
        app.set_tool(Tool::Color);
        app.start_stroke(3, 3, false);
        app.update_stroke(3, 3, false);
        app.end_stroke();
        let c = app.doc.cell(3, 3).expect("recolored");
        assert_eq!(c.ch, "Z", "glyph kept");
        assert_eq!(c.fg, theme_name(4));
        assert_eq!(c.bg, Some(theme_name(5)));
        assert!(c.bold, "modifiers preserved");
        assert_eq!(app.history.undo_len(), 1);
        app.start_stroke(40, 40, false);
        app.end_stroke();
        assert_eq!(app.history.undo_len(), 2);
        let b = app.doc.cell(40, 40).expect("block painted");
        assert_eq!(b.ch, "█");
        assert_eq!(b.fg, theme_name(4));
        assert!(!b.bold && !b.italic, "new blocks stay unstyled");
    }

    #[test]
    fn dropper_picks_pots_without_switching_or_committing() {
        let mut app = App::new(test_doc(), None);
        app.ch = "█".to_string();
        app.fg = theme_name(2);
        app.set_tool(Tool::Pencil);
        app.start_stroke(5, 5, false);
        app.end_stroke();
        let undo_before = app.history.undo_len();
        app.set_tool(Tool::Dropper);
        app.start_stroke(5, 5, false);
        app.end_stroke();
        assert_eq!(app.tool, Tool::Dropper, "no tool switch");
        assert_eq!(app.fg, theme_name(2), "picked fg");
        assert_eq!(app.history.undo_len(), undo_before, "no commit");
        app.start_stroke(40, 40, false);
        app.end_stroke();
        assert_eq!(app.fg, theme_name(2), "empty space changes nothing");
    }

    #[test]
    fn select_moves_plain_blocks_in_one_entry() {
        let mut app = App::new(test_doc(), None);
        app.set_tool(Tool::Pencil);
        app.ch = "x".to_string();
        app.start_stroke(2, 2, false);
        app.end_stroke();
        app.start_stroke(3, 3, false);
        app.end_stroke();
        app.set_tool(Tool::Select);
        app.start_stroke(1, 1, false);
        app.update_stroke(4, 4, false);
        app.end_stroke();
        let sel = app.history.selection().expect("rubber selection");
        assert_eq!((sel.x, sel.y, sel.w, sel.h), (1, 1, 4, 4));
        let undo_before = app.history.undo_len();
        // (3,2) is interior, not a handle of the 1,1+4x4 rect. Alt-drag moves
        // the live selection; a plain press would re-pick what is there.
        app.start_stroke_mods(3, 2, false, true);
        app.update_stroke(4, 3, false);
        app.end_stroke();
        assert_eq!(app.history.undo_len(), undo_before + 1, "single entry");
        assert!(app.doc.cell(3, 3).is_some());
        assert!(app.doc.cell(4, 4).is_some());
        assert_eq!(app.doc.cell(2, 2), None);
        assert_eq!(app.history.selection(), Some(Rect::new(2, 2, 4, 4)));
        app.undo();
        assert!(app.doc.cell(2, 2).is_some(), "undo restores origin");
        assert_eq!(app.doc.cell(4, 4), None, "undo removes the move");
        assert!(app.doc.cell(3, 3).is_some(), "(3,3) was occupied pre-move");
    }

    #[test]
    fn select_click_without_drag_keeps_selection() {
        let mut app = App::new(test_doc(), None);
        app.set_tool(Tool::Select);
        app.start_stroke(0, 0, false);
        app.update_stroke(5, 5, false);
        app.end_stroke();
        assert!(app.history.selection().is_some());
        let undo_before = app.history.undo_len();
        // A plain press re-picks what is under the pointer (nothing here), so
        // the selection clears; Alt keeps it for a drag.
        app.start_stroke(2, 2, false);
        app.end_stroke();
        assert_eq!(app.history.selection(), None, "re-pick clears the empty");
        app.start_stroke(0, 0, false);
        app.update_stroke(5, 5, false);
        app.end_stroke();
        app.start_stroke_mods(2, 2, false, true);
        app.end_stroke();
        assert_eq!(app.history.undo_len(), undo_before);
        assert!(app.history.selection().is_some(), "Alt click keeps it");
        app.start_stroke(50, 50, false);
        app.end_stroke();
        assert_eq!(app.history.selection(), None, "outside click clears");
    }

    #[test]
    fn grab_box_interior_moves_with_attached_line_reflow() {
        let mut app = App::new(test_doc(), None);
        draw_test_box(&mut app);
        app.set_tool(Tool::Line);
        app.start_stroke(5, 2, false);
        app.update_stroke(9, 2, false);
        app.end_stroke();
        assert_eq!(app.doc.cell(9, 2).unwrap().ch, "─");
        app.set_tool(Tool::Select);
        app.start_stroke(3, 2, false);
        assert_eq!(
            app.history.selection(),
            Some(Rect::new(1, 1, 5, 3)),
            "interior selects the box"
        );
        app.update_stroke(5, 2, false);
        let undo_before = app.history.undo_len();
        app.end_stroke();
        assert_eq!(app.history.undo_len(), undo_before + 1, "single entry");
        assert_eq!(app.doc.cell(3, 1).unwrap().ch, "┌", "box moved");
        assert_eq!(app.doc.cell(1, 1), None, "old corner erased");
        assert_eq!(app.doc.cell(9, 2).unwrap().ch, "─", "far end kept");
        assert_eq!(app.history.selection(), Some(Rect::new(3, 1, 5, 3)));
        app.undo();
        assert_eq!(app.doc.cell(1, 1).unwrap().ch, "┌", "undo restores");
        assert_eq!(app.doc.cell(3, 1).unwrap().ch, "─", "top edge restored");
        assert_eq!(app.doc.cell(9, 2).unwrap().ch, "─", "line restored");
    }

    #[test]
    fn shift_resize_preview_matches_commit_widget_and_box() {
        // The mouse-up carries no modifier state, so the commit must use the
        // shift-constrained rect the preview showed.
        let mut app = App::new(test_doc(), None);
        app.set_tool(Tool::Select);
        app.arm_widget("panel");
        app.start_stamp(2, 2, false);
        app.update_stroke(8, 5, false);
        app.end_stroke();
        let start = app.doc.widgets[0].rect;
        let (se_x, se_y) = (start.right(), start.bottom());
        app.start_stroke(se_x, se_y, false);
        app.update_stroke(se_x + 6, se_y + 2, true);
        let current = match &app.select_drag {
            Some(SelectDrag::ResizeWidget { current, .. }) => *current,
            other => panic!("expected widget resize, got {other:?}"),
        };
        app.end_stroke();
        assert_eq!(app.doc.widgets[0].rect, current, "widget preview == commit");
        assert_eq!(current.w, current.h, "shift made it square");

        let mut app = App::new(test_doc(), None);
        draw_test_box(&mut app);
        app.set_tool(Tool::Select);
        app.start_stroke(3, 2, false);
        app.end_stroke();
        app.start_stroke(5, 3, false);
        app.update_stroke(9, 4, true);
        let current = match &app.select_drag {
            Some(SelectDrag::ResizeBox { current, .. }) => *current,
            other => panic!("expected box resize, got {other:?}"),
        };
        app.end_stroke();
        assert_eq!(app.history.selection().unwrap(), current, "box preview == commit");
    }

    #[test]
    fn handle_geometry_corners_and_degenerate() {
        let r = Rect::new(2, 3, 5, 4);
        assert_eq!(Handle::at(&r, 2, 3), Some(Handle::NW));
        assert_eq!(Handle::at(&r, 6, 3), Some(Handle::NE));
        assert_eq!(Handle::at(&r, 6, 6), Some(Handle::SE));
        assert_eq!(Handle::at(&r, 2, 6), Some(Handle::SW));
        assert_eq!(Handle::at(&r, 4, 3), Some(Handle::N));
        assert_eq!(Handle::at(&r, 6, 5), Some(Handle::E));
        assert_eq!(Handle::at(&r, 4, 6), Some(Handle::S));
        assert_eq!(Handle::at(&r, 2, 5), Some(Handle::W));
        assert_eq!(Handle::at(&r, 4, 4), None, "interior is not a handle");
        assert_eq!(Handle::at(&r, 0, 0), None, "exterior is not a handle");
        assert_eq!(Handle::all(&r).len(), 8);
        // Degenerate rects merge handles; corners win the shared cells.
        let col = Rect::new(0, 0, 1, 5);
        let pts = Handle::all(&col);
        assert!(pts.len() < 8);
        assert_eq!(Handle::at(&col, 0, 0), Some(Handle::NW));
        assert_eq!(Handle::at(&col, 0, 4), Some(Handle::SE));
        assert!(Handle::all(&Rect::new(0, 0, 0, 3)).is_empty());
        assert!(Handle::NW.is_corner());
        assert!(!Handle::N.is_corner());
        assert_eq!(Handle::NW.opposite_corner(&r), (6, 6));
        assert_eq!(Handle::SE.opposite_corner(&r), (2, 3));
    }

    #[test]
    fn resize_rect_fixed_keeps_fixed_edge_all_handles() {
        let start = Rect::new(2, 2, 5, 3);
        let chk = |corner, cursor, want| {
            assert_eq!(
                App::resize_rect_fixed(&start, corner, cursor, false, 1, 1, false),
                want,
                "{corner:?}"
            );
        };
        chk(Handle::NW, (0, 0), Rect::new(0, 0, 7, 5));
        chk(Handle::NE, (9, 0), Rect::new(2, 0, 8, 5));
        chk(Handle::SE, (9, 7), Rect::new(2, 2, 8, 6));
        chk(Handle::SW, (0, 7), Rect::new(0, 2, 7, 6));
        chk(Handle::N, (3, 0), Rect::new(2, 0, 5, 5));
        chk(Handle::S, (3, 7), Rect::new(2, 2, 5, 6));
        chk(Handle::W, (0, 3), Rect::new(0, 2, 7, 3));
        chk(Handle::E, (9, 3), Rect::new(2, 2, 8, 3));
    }

    #[test]
    fn noop_handle_click_preserves_redo() {
        let mut app = App::new(test_doc(), None);
        draw_test_box(&mut app);
        app.set_tool(Tool::Pencil);
        app.ch = "y".to_string();
        app.start_stroke(20, 20, false);
        app.end_stroke();
        app.undo();
        let redo_before = app.history.redo_len();
        assert!(redo_before > 0);
        app.set_tool(Tool::Select);
        app.start_stroke(3, 2, false);
        app.end_stroke();
        app.start_stroke(5, 3, false);
        app.end_stroke();
        assert_eq!(app.history.redo_len(), redo_before, "redo preserved");
    }

    #[test]
    fn undo_restores_selection_before_move() {
        let mut app = App::new(test_doc(), None);
        app.set_tool(Tool::Pencil);
        app.ch = "x".to_string();
        app.start_stroke(2, 2, false);
        app.end_stroke();
        app.set_tool(Tool::Select);
        app.start_stroke(1, 1, false);
        app.update_stroke(3, 3, false);
        app.end_stroke();
        let before = app.history.selection();
        assert_eq!(before, Some(Rect::new(1, 1, 3, 3)));
        app.start_stroke(2, 2, false);
        app.update_stroke(4, 4, false);
        app.end_stroke();
        assert_ne!(app.history.selection(), before);
        app.undo();
        assert_eq!(app.history.selection(), before);
    }
}



