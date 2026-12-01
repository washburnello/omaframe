//! Canvas gestures.
//!
//! The Select tool works on raw cells of the current canvas (a click grabs a
//! run, a band grabs every cell inside, drags move exactly those cells); the
//! Move tool works on objects by id (deepest pick, drag moves the family,
//! handles resize, a line's ends drag between free and attached). The shape
//! tools create object nodes; their characters mode is the raster drawing
//! path. Fills and dropper picks read the composed document.

use omaframe::model::{Body, CanvasId, Cell, LineEnd, Node, Route, Side};
use omaframe::render;

use super::*;

// ---------------------------------------------------------------------------
// Selection handles
// ---------------------------------------------------------------------------

/// A resize handle on a selected object. `EndA`/`EndB` are a line's two
/// endpoint handles (they drag the ends, never a rect).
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
    EndA,
    EndB,
}

/// Resize axes a selected object can move. Single-row widget kinds lock the
/// vertical axis, so they offer W/E only.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct ResizeAxes {
    pub x: bool,
    pub y: bool,
}

impl Default for ResizeAxes {
    fn default() -> Self {
        Self { x: true, y: true }
    }
}

/// The live selection's handles: a rect (box/oval/widget) or a line's two
/// endpoint cells.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct HandleSet {
    pub rect: Option<Rect>,
    pub axes: ResizeAxes,
    /// Endpoint handles in order (`EndA`, `EndB`), resolved cells.
    pub ends: [Option<(i32, i32)>; 2],
}

impl HandleSet {
    pub fn rect(rect: Rect, axes: ResizeAxes) -> Self {
        Self {
            rect: Some(rect),
            axes,
            ends: [None, None],
        }
    }

    pub fn line(ends: [(i32, i32); 2]) -> Self {
        Self {
            rect: None,
            axes: ResizeAxes::default(),
            ends: [Some(ends[0]), Some(ends[1])],
        }
    }

    /// Handle positions in draw order (corners first, then edge midpoints).
    pub fn positions(&self) -> Vec<(Handle, (i32, i32))> {
        let mut out = Vec::new();
        for (i, cell) in self.ends.iter().enumerate() {
            if let Some(cell) = cell {
                out.push((if i == 0 { Handle::EndA } else { Handle::EndB }, *cell));
            }
        }
        if let Some(rect) = self.rect {
            out.extend(Handle::all(&rect, self.axes));
        }
        out
    }

    /// Handle a press at `(x, y)` grabs: exact cell first, then one cell of
    /// slop (nearest wins). A rect's own cells are never handles.
    pub fn at(&self, x: i32, y: i32) -> Option<Handle> {
        if self.rect.is_some_and(|r| r.contains(x, y)) {
            return None;
        }
        let mut best: Option<(i64, Handle)> = None;
        for (h, p) in self.positions() {
            let d = (p.0 as i64 - x as i64)
                .abs()
                .max((p.1 as i64 - y as i64).abs());
            if d <= 1 && best.is_none_or(|(bd, _)| d < bd) {
                best = Some((d, h));
            }
        }
        best.map(|(_, h)| h)
    }
}

/// Halfway coordinate, saturating at the i32 edges.
fn mid(start: i32, len: u32) -> i32 {
    (start as i64 + len as i64 / 2).clamp(i32::MIN as i64, i32::MAX as i64) as i32
}

impl Handle {
    pub fn is_corner(self) -> bool {
        matches!(self, Handle::NW | Handle::NE | Handle::SE | Handle::SW)
    }

    pub fn is_end(self) -> bool {
        matches!(self, Handle::EndA | Handle::EndB)
    }

    /// Cell of this handle: one cell outside `r`'s corner or side midpoint
    /// (`None` for endpoint handles and empty rects).
    pub fn pos(self, r: &Rect) -> Option<(i32, i32)> {
        if r.w == 0 || r.h == 0 || self.is_end() {
            return None;
        }
        let (x0, y0) = (r.x, r.y);
        let x1 = r.right();
        let y1 = r.bottom();
        let mx = mid(x0, r.w);
        let my = mid(y0, r.h);
        Some(match self {
            Handle::NW => (x0.saturating_sub(1), y0.saturating_sub(1)),
            Handle::N => (mx, y0.saturating_sub(1)),
            Handle::NE => (x1.saturating_add(1), y0.saturating_sub(1)),
            Handle::E => (x1.saturating_add(1), my),
            Handle::SE => (x1.saturating_add(1), y1.saturating_add(1)),
            Handle::S => (mx, y1.saturating_add(1)),
            Handle::SW => (x0.saturating_sub(1), y1.saturating_add(1)),
            Handle::W => (x0.saturating_sub(1), my),
            Handle::EndA | Handle::EndB => return None,
        })
    }

    /// Handles a resize on `axes` offers: all eight for a two-axis object,
    /// the two edge midpoints on a single-axis one.
    pub fn all(r: &Rect, axes: ResizeAxes) -> Vec<(Handle, (i32, i32))> {
        let order: &[Handle] = if axes.x && axes.y {
            &[
                Handle::NW,
                Handle::NE,
                Handle::SE,
                Handle::SW,
                Handle::N,
                Handle::E,
                Handle::S,
                Handle::W,
            ]
        } else if axes.x {
            &[Handle::E, Handle::W]
        } else if axes.y {
            &[Handle::N, Handle::S]
        } else {
            &[]
        };
        order
            .iter()
            .filter_map(|h| h.pos(r).map(|p| (*h, p)))
            .collect()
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
            Handle::EndA | Handle::EndB => (x0, y0),
        }
    }
}

/// In-progress canvas drag. A rubber band reuses the anchor/drawing flow with
/// `select_drag == Marquee`.
#[derive(Clone, Debug)]
pub enum SelectDrag {
    /// Move the selected cells of the current canvas: `grab` is the press
    /// cell.
    Cells {
        grab: (i32, i32),
        moved: bool,
    },
    /// Rubber band over empty space. `add` unions into the press-time
    /// selection (Shift-marquee).
    Marquee { add: bool },
    /// Object move: the node list as it was at press, for one undo entry and
    /// for the live re-apply on every drag update.
    NodeMove {
        grab: (i32, i32),
        before: Vec<Node>,
        moved: bool,
    },
    /// Object resize from a handle: fixed start rect plus the press snapshot.
    NodeResize {
        id: u32,
        handle: Handle,
        start: Rect,
        grab: (i32, i32),
        before: Vec<Node>,
    },
    /// Line endpoint drag (`end` is 0 for a, 1 for b).
    LineEnd {
        id: u32,
        end: usize,
        before: Vec<Node>,
    },
    Stamp {
        kind: String,
    },
}

/// What a press at a canvas cell acts on. The hover preview and the press
/// dispatch read the same value, so they cannot disagree.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Pick {
    /// A resize or line-end handle of the live object selection.
    Handle(Handle),
    /// An object under the pointer (deepest, topmost).
    Object(u32),
    /// The press would grab this run of cells (Select tool).
    CellRun(Vec<(i32, i32)>),
    /// The press is inside the live selection and moves it.
    InsideSelection,
    /// Nothing pickable.
    Empty,
}

/// Select-tool hover: the cell, the pick a press would make, and the cells
/// that pick tints.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Hover {
    pub cell: (i32, i32),
    pub pick: Pick,
    pub tint: Vec<(i32, i32)>,
}

/// Flood cap for a clicked cell run, so a click on a huge painted sheet stays
/// bounded.
const MAX_RUN_CELLS: usize = 1000;

/// The style string a shape node stores for a rail outline style.
pub fn style_name(style: draw::BoxStyle) -> &'static str {
    match style {
        draw::BoxStyle::Light => "light",
        draw::BoxStyle::Heavy => "heavy",
        draw::BoxStyle::Double => "double",
        draw::BoxStyle::Rounded => "rounded",
        draw::BoxStyle::Ascii => "ascii",
    }
}

impl App {
    /// Recompute the tool hover pick and its tint, memoized on the document
    /// generation, the cell, the tool and the selection epoch. Frozen while a
    /// drag is in flight.
    pub fn refresh_hover(&mut self) {
        self.sync_entered();
        if self.is_drawing() || !self.hover_on_canvas {
            self.hover = None;
            self.hover_key = None;
            return;
        }
        let key = (
            self.history.generation(),
            self.cursor,
            self.tool,
            self.sel_epoch,
        );
        if self.hover_key == Some(key) {
            return;
        }
        self.hover_key = Some(key);
        self.hover = self.hover_pick();
    }

    fn hover_pick(&self) -> Option<Hover> {
        let cell = self.cursor;
        let (pick, tint) = match self.tool {
            Tool::Select => {
                if matches!(self.sel, Sel::Cells { .. }) && self.sel.contains_cell(cell) {
                    (Pick::InsideSelection, self.sel.cells().to_vec())
                } else {
                    let run = self.cell_run(cell);
                    if run.is_empty() {
                        (Pick::Empty, Vec::new())
                    } else {
                        (Pick::CellRun(run.clone()), run)
                    }
                }
            }
            Tool::Move => {
                let pick = self.move_hover_pick(cell);
                let tint = match &pick {
                    Pick::Object(id) => self.hover_object_cells(*id, &self.sel),
                    Pick::InsideSelection | Pick::Handle(_) => self.selection_positions(),
                    Pick::CellRun(_) | Pick::Empty => Vec::new(),
                };
                (pick, tint)
            }
            _ => return None,
        };
        Some(Hover { cell, pick, tint })
    }

    /// True when `cell` lies on (or in the rect of) any selected object.
    fn cell_in_selection(&self, cell: (i32, i32)) -> bool {
        self.sel.ids().iter().any(|id| {
            self.doc
                .node(*id)
                .is_some_and(|n| self.object_hit(n, cell))
        })
    }

    /// What the hover/press pick is for the Move tool: a handle first, then
    /// the live selection, then the object under the pointer.
    pub fn move_hover_pick(&self, cell: (i32, i32)) -> Pick {
        if let Some(hs) = self.selection_handles() {
            if let Some(h) = hs.at(cell.0, cell.1) {
                return Pick::Handle(h);
            }
        }
        match self.object_at(cell) {
            Some(id) if self.sel.contains_object(id) => Pick::InsideSelection,
            Some(id) => Pick::Object(id),
            None if self.cell_in_selection(cell) => Pick::InsideSelection,
            None => Pick::Empty,
        }
    }

    /// The deepest visible object under `cell` on a visible layer, topmost in
    /// z-order on a tie. Folders carry no art and are never picked; their
    /// children answer for themselves. Inside an entered interior only that
    /// object's descendants answer.
    pub fn object_at(&self, cell: (i32, i32)) -> Option<u32> {
        let inside = self.entered_id();
        let mut best: Option<(usize, u32)> = None;
        for node in self.doc.nodes.iter() {
            if !render::node_visible(&self.doc, node) {
                continue;
            }
            if !self
                .doc
                .layers
                .get(node.layer)
                .is_some_and(|nl| nl.visible)
            {
                continue;
            }
            if let Some(entered) = inside {
                if !self.entered_contains(node.id, entered) {
                    continue;
                }
            }
            if !self.object_hit(node, cell) {
                continue;
            }
            if let Some(clip) = render::node_clip(&self.doc, node) {
                if !clip.contains(cell.0, cell.1) {
                    continue;
                }
            }
            // Deeper wins; on a tie the later (top) node wins.
            let depth = self.doc.node_depth(node.id);
            if best.is_none_or(|(d, _)| depth >= d) {
                best = Some((depth, node.id));
            }
        }
        best.map(|(_, id)| id)
    }

    /// True when `id` sits inside `entered`'s subtree (children and below).
    fn entered_contains(&self, id: u32, entered: u32) -> bool {
        if id == entered {
            return false;
        }
        self.doc.node_family(entered).contains(&id)
    }

    /// Where a node answers a pointer: its rect (box/oval/widget) or its drawn
    /// line cells.
    fn object_hit(&self, node: &Node, cell: (i32, i32)) -> bool {
        match &node.body {
            Body::Folder => false,
            Body::Box { rect, .. } | Body::Oval { rect, .. } => rect.contains(cell.0, cell.1),
            Body::Widget(w) => w.rect.contains(cell.0, cell.1),
            Body::Line {
                ends,
                arrow,
                route,
                ..
            } => render::line_layer(&self.doc, *ends, *arrow, *route)
                .is_some_and(|l| l.get(cell.0, cell.1).is_some()),
        }
    }

    /// Cells a hover over `id` tints: the object's own art plus its interior
    /// content and children (its whole family). When `id` is already part of
    /// a multi-object selection the whole selection tints.
    fn hover_object_cells(&self, id: u32, sel: &Sel) -> Vec<(i32, i32)> {
        let ids: Vec<u32> = if sel.contains_object(id) && sel.ids().len() > 1 {
            sel.ids().to_vec()
        } else {
            vec![id]
        };
        self.object_cells(&ids)
    }

    /// The art cells of `ids` and their descendants.
    pub fn object_cells(&self, ids: &[u32]) -> Vec<(i32, i32)> {
        let mut out: Vec<(i32, i32)> = Vec::new();
        for layer in render::render_nodes(
            &self.doc,
            self.frame,
            self.style_source(),
            ids,
            &[],
            None,
        ) {
            for pos in layer.keys() {
                if !out.contains(&pos) {
                    out.push(pos);
                }
            }
        }
        out.sort_unstable_by_key(|(x, y)| (*y, *x));
        out
    }

    /// The pointer left the canvas: drop the outline and forget the memo key.
    pub fn hide_hover(&mut self) {
        self.hover_on_canvas = false;
        self.hover = None;
        self.hover_key = None;
    }

    /// The pointer landed on a canvas cell: move the cursor there and refresh
    /// the hover preview.
    pub fn hover_to(&mut self, cell: (i32, i32), alt: bool) {
        self.cursor = cell;
        self.clamp_cursor();
        self.hover_on_canvas = true;
        let _ = alt;
        self.refresh_hover();
    }

    /// Short hint for the hovered pick, shown on the status line.
    pub fn hover_hint(&self) -> Option<String> {
        if !matches!(self.tool, Tool::Select | Tool::Move) {
            return None;
        }
        let hover = self.hover.as_ref()?;
        Some(match &hover.pick {
            Pick::Handle(_) => "handle · drag to resize".to_string(),
            Pick::Object(id) => {
                let node = self.doc.node(*id)?;
                match &node.body {
                    Body::Line { .. } => "line · drag".to_string(),
                    Body::Widget(w) => {
                        let label =
                            omaframe::widgets::freeform::name_of(&w.kind).unwrap_or(&w.kind);
                        format!("Widget {label} {}×{} · drag", w.rect.w, w.rect.h)
                    }
                    Body::Box { rect, .. } => format!("box {}×{} · drag", rect.w, rect.h),
                    Body::Oval { rect, .. } => format!("oval {}×{} · drag", rect.w, rect.h),
                    Body::Folder => return None,
                }
            }
            Pick::CellRun(cells) => format!("{} cells · drag", cells.len()),
            Pick::InsideSelection => {
                if matches!(self.sel, Sel::Cells { .. }) {
                    format!("{} cells · drag", self.sel.cells().len())
                } else {
                    format!("{} objects · drag", self.sel.ids().len())
                }
            }
            Pick::Empty => return None,
        })
    }

    /// Drop the live selection and any pending gesture. Used by Esc, layer
    /// changes and modal transitions — never by a tool switch.
    pub(super) fn clear_selection_state(&mut self) {
        self.commit_inspector_edit();
        self.inspector.widget = None;
        self.inspector.focus = None;
        self.inspector.edit = None;
        self.restore_drag_snapshot();
        self.sel = Sel::None;
        self.sel_epoch = self.sel_epoch.wrapping_add(1);
        self.history.clear_selection();
        self.select_drag = None;
        self.gesture_sel = Sel::None;
        self.marquee = None;
        self.hover = None;
        self.hover_key = None;
    }

    /// Restore a live node drag's press-time snapshot (cancel paths).
    fn restore_drag_snapshot(&mut self) {
        match self.select_drag.take() {
            Some(SelectDrag::NodeMove { before, .. })
            | Some(SelectDrag::NodeResize { before, .. })
            | Some(SelectDrag::LineEnd { before, .. }) => {
                self.doc.nodes = before;
                self.history.touch();
            }
            _ => {}
        }
    }

    /// Drag-handle set: a single selected box, oval, widget or line.
    pub fn selection_handles(&self) -> Option<HandleSet> {
        let id = self.sel.single_object()?;
        let node = self.doc.node(id)?;
        match &node.body {
            Body::Box { rect, .. } | Body::Oval { rect, .. } => {
                (!rect.is_empty()).then(|| HandleSet::rect(*rect, ResizeAxes::default()))
            }
            Body::Widget(w) => {
                let (_, _, stretch_x, stretch_y) =
                    self.kind_geometry_in(&w.kind, &w.style_set);
                (!w.rect.is_empty()).then(|| {
                    HandleSet::rect(
                        w.rect,
                        ResizeAxes {
                            x: stretch_x,
                            y: stretch_y,
                        },
                    )
                })
            }
            Body::Line { ends, .. } => {
                let a = ends[0].resolve(&self.doc)?.pos;
                let b = ends[1].resolve(&self.doc)?.pos;
                Some(HandleSet::line([a, b]))
            }
            Body::Folder => None,
        }
    }

    /// Exactly the selected cells: the canvas's own cells for a cell
    /// selection, the composed art for an object selection.
    pub fn selection_cells(&self) -> Vec<((i32, i32), Cell)> {
        let mut out: Vec<((i32, i32), Cell)> = match &self.sel {
            Sel::None => Vec::new(),
            Sel::Cells { cells, .. } => {
                let view = self.canvas_cells();
                cells
                    .iter()
                    .filter_map(|p| view.get(p.0, p.1).map(|c| (*p, c)))
                    .collect()
            }
            Sel::Objects(ids) => {
                let mut by_pos: std::collections::HashMap<(i32, i32), Cell> =
                    std::collections::HashMap::new();
                for layer in render::render_nodes(
                    &self.doc,
                    self.frame,
                    self.style_source(),
                    ids,
                    &[],
                    None,
                ) {
                    for (pos, cell) in layer.entries() {
                        by_pos.insert(pos, cell);
                    }
                }
                by_pos.into_iter().collect()
            }
        };
        out.sort_by_key(|((x, y), _)| (*y, *x));
        out
    }

    /// Highlight positions: the selected cells, or every art cell of the
    /// selected objects (cached on the generation, so a static frame does not
    /// re-render the family).
    pub fn selection_positions(&self) -> Vec<(i32, i32)> {
        match &self.sel {
            Sel::None => Vec::new(),
            Sel::Cells { cells, .. } => cells.clone(),
            Sel::Objects(ids) => {
                let generation = self.history.generation();
                if let Some((gen, cached, cells)) = self.sel_cells_cache.borrow().as_ref() {
                    if *gen == generation && cached == ids {
                        return cells.clone();
                    }
                }
                let cells = self.object_cells(ids);
                *self.sel_cells_cache.borrow_mut() =
                    Some((generation, ids.clone(), cells.clone()));
                cells
            }
        }
    }

    /// Selection bbox including object art (clipboard, exports, builder).
    pub fn selection_bbox(&self) -> Option<Rect> {
        match &self.sel {
            Sel::None => None,
            Sel::Cells { .. } => self.sel.bbox(),
            Sel::Objects(_) => {
                let cells = self.selection_positions();
                let (&first, rest) = cells.split_first()?;
                let mut b = Rect::new(first.0, first.1, 1, 1);
                for (x, y) in rest {
                    b = Rect::from_points(
                        b.x.min(*x),
                        b.y.min(*y),
                        b.right().max(*x),
                        b.bottom().max(*y),
                    );
                }
                Some(b)
            }
        }
    }

    /// True when `r` fully contains `inner`.
    fn rect_inside(outer: &Rect, inner: &Rect) -> bool {
        inner.x >= outer.x
            && inner.y >= outer.y
            && inner.right() <= outer.right()
            && inner.bottom() <= outer.bottom()
    }

    /// Select-tool press: the cell run under `(x, y)` on the current canvas,
    /// or nothing on an empty cell.
    fn cell_run(&self, cell: (i32, i32)) -> Vec<(i32, i32)> {
        let view = self.canvas_cells();
        if view.get(cell.0, cell.1).is_none() {
            return Vec::new();
        }
        let mut seen: std::collections::HashSet<(i32, i32)> = std::collections::HashSet::new();
        let mut stack = vec![cell];
        seen.insert(cell);
        let mut out = Vec::new();
        while let Some(cur) = stack.pop() {
            out.push(cur);
            if out.len() >= MAX_RUN_CELLS {
                break;
            }
            for (dx, dy) in [(1, 0), (-1, 0), (0, 1), (0, -1)] {
                let n = (cur.0.saturating_add(dx), cur.1.saturating_add(dy));
                if seen.contains(&n) || view.get(n.0, n.1).is_none() {
                    continue;
                }
                seen.insert(n);
                stack.push(n);
            }
        }
        out.sort_unstable_by_key(|(x, y)| (*y, *x));
        out
    }

    /// Cells of the current canvas inside a rubber band.
    fn cells_in_rect(&self, band: &Rect) -> Vec<(i32, i32)> {
        let view = self.canvas_cells();
        let mut cells: Vec<(i32, i32)> = view
            .entries()
            .filter(|((x, y), _)| band.contains(*x, *y))
            .map(|((x, y), _)| (x, y))
            .collect();
        cells.sort_unstable_by_key(|(x, y)| (*y, *x));
        cells
    }

    /// Union a marquee result into an existing cell selection.
    fn union_cells(base: &Sel, add: Vec<(i32, i32)>) -> Sel {
        let mut cells = base.cells().to_vec();
        for cell in add {
            if !cells.contains(&cell) {
                cells.push(cell);
            }
        }
        cells.sort_unstable_by_key(|(x, y)| (*y, *x));
        if cells.is_empty() {
            Sel::None
        } else {
            Sel::Cells {
                canvas: base.canvas().unwrap_or(CanvasId::layer(0, 0)),
                cells,
            }
        }
    }

    /// Objects fully inside a rubber band, deepest/topmost as picked.
    fn objects_in_rect(&self, band: &Rect) -> Vec<u32> {
        let inside = self.entered_id();
        let mut out: Vec<u32> = Vec::new();
        for node in self.doc.nodes.iter() {
            if !render::node_visible(&self.doc, node)
                || !self
                    .doc
                    .layers
                    .get(node.layer)
                    .is_some_and(|nl| nl.visible)
            {
                continue;
            }
            if let Some(entered) = inside {
                if !self.entered_contains(node.id, entered) {
                    continue;
                }
            }
            let rect = match &node.body {
                Body::Folder => continue,
                Body::Box { rect, .. } | Body::Oval { rect, .. } => *rect,
                Body::Widget(w) => w.rect,
                Body::Line {
                    ends,
                    arrow,
                    route,
                    ..
                } => match line_bounds(&self.doc, *ends, *arrow, *route) {
                    Some(r) => r,
                    None => continue,
                },
            };
            if Self::rect_inside(band, &rect) {
                out.push(node.id);
            }
        }
        out
    }

    /// Abort any in-progress canvas gesture (modals swallow the mouse-up, so
    /// leaving one live would hijack the next press).
    pub(super) fn cancel_active_gesture(&mut self) {
        self.restore_drag_snapshot();
        self.scratch.clear();
        self.select_drag = None;
        self.marquee = None;
        self.gesture_sel = Sel::None;
        self.anchor = None;
        self.drawing = false;
        self.right_drawing = false;
        self.scroll_drag = None;
        self.pan_anchor = None;
    }

    /// Square constraint, anchor corner fixed: expand the shorter axis away
    /// from the anchor.
    pub fn constrain_square_anchor(anchor: (i32, i32), cur: (i32, i32)) -> (i32, i32) {
        let dx = cur.0 - anchor.0;
        let dy = cur.1 - anchor.1;
        let side = dx.abs().max(dy.abs());
        let nx = anchor.0 + side * dx.signum();
        let ny = anchor.1 + side * dy.signum();
        (nx, ny)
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
        if x > 0 && self.canvas_is_continuation(x, y) {
            (x - 1, y)
        } else {
            (x, y)
        }
    }

    /// Recolor a `draw_*` patch (placeholder `draw_fg()` cells) to the fg/bg
    /// pots; transparent markers pass through as erasures.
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

    /// Begin a canvas drag at `(x, y)`: anchor it, mark drawing, drop any
    /// stale preview.
    fn begin_canvas_drag(&mut self, x: i32, y: i32) {
        self.anchor = Some((x, y));
        self.drawing = true;
        self.scratch.clear();
    }

    /// Replace the live selection and mirror it into history.
    pub(crate) fn set_sel(&mut self, sel: Sel) {
        self.sel_epoch = self.sel_epoch.wrapping_add(1);
        self.history.set_selection(sel.clone());
        // The Layers tree follows an object selection (Move tool). A cell
        // selection leaves the tree's own row alone.
        match &sel {
            Sel::Objects(ids) if ids.len() == 1 => {
                self.selected_row = Some(TreeRow::Node(ids[0]));
            }
            Sel::Objects(_) | Sel::None => self.selected_row = None,
            Sel::Cells { .. } => {}
        }
        self.sel = sel;
        self.sync_inspector();
        // The hover tint depends on what is selected.
        self.hover_key = None;
        self.refresh_hover();
    }

    /// Status hint while erasing over object art: the eraser only touches the
    /// layer's own cells, so objects survive by design.
    fn erase_object_hint(&mut self, x: i32, y: i32) {
        if self.object_at((x, y)).is_some() {
            self.set_status("object · Edit ▸ Delete or Convert to characters");
        }
    }

    /// Snap a patch against the active canvas.
    fn snap_active(&self, patch: &mut Layer) {
        self.snap_canvas(patch);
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
        // A second press on an object with an interior enters it.
        if matches!(self.tool, Tool::Select | Tool::Move) && self.press_enters(x, y) {
            return;
        }
        if self.entered_id().is_some()
            && self.entered_rect().is_none_or(|rect| !rect.contains(x, y))
        {
            self.set_status(self.interior_hint());
            return;
        }
        // Snapshot the selection for the undo entry (restored on undo).
        self.gesture_sel = self.sel.clone();
        match self.tool {
            Tool::Select => self.begin_cell_press(x, y, shift),
            Tool::Move => self.begin_object_press(x, y, shift),
            Tool::Text => {
                // A new click commits the pending session rather than
                // silently discarding typed cells.
                self.commit_text();
                self.scratch.clear();
                self.text_buffer.clear();
                self.text_start = Some(self.cursor);
                self.anchor = None;
                self.drawing = false;
                self.set_status("text: type · Enter commits · Esc cancels · Shift+Enter newline");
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
                // mark; shape previews that are legitimately empty stay empty.
                self.begin_canvas_drag(x, y);
                self.update_stroke(x, y, shift);
                let _ = alt;
            }
        }
    }

    // -- Select tool ------------------------------------------------------

    /// Cell press: grab the run under the pointer (Shift toggles it), drag a
    /// live cell selection, or start a rubber band on empty space.
    fn begin_cell_press(&mut self, x: i32, y: i32, shift: bool) {
        let in_sel = matches!(self.sel, Sel::Cells { .. }) && self.sel.contains_cell((x, y));
        if shift {
            let run = if in_sel {
                vec![(x, y)]
            } else {
                self.cell_run((x, y))
            };
            if !run.is_empty() {
                let mut cells = self.sel.cells().to_vec();
                for cell in run {
                    match cells.iter().position(|c| *c == cell) {
                        Some(i) => {
                            cells.remove(i);
                        }
                        None => cells.push(cell),
                    }
                }
                let canvas = self.active_canvas();
                let sel = if cells.is_empty() {
                    Sel::None
                } else {
                    Sel::Cells { canvas, cells }
                };
                self.set_sel(sel);
                self.drawing = false;
                self.set_status(format!("toggled · {} cells", self.sel.len()));
                return;
            }
            self.begin_canvas_drag(x, y);
            self.marquee = Some(Rect::from_points(x, y, x, y));
            self.select_drag = Some(SelectDrag::Marquee { add: true });
            self.set_status("add selection · drag a band");
            return;
        }
        if in_sel {
            self.begin_canvas_drag(x, y);
            self.select_drag = Some(SelectDrag::Cells {
                grab: (x, y),
                moved: false,
            });
            return;
        }
        let run = self.cell_run((x, y));
        if run.is_empty() {
            self.set_sel(Sel::None);
            self.begin_canvas_drag(x, y);
            self.marquee = Some(Rect::from_points(x, y, x, y));
            self.select_drag = Some(SelectDrag::Marquee { add: false });
            return;
        }
        self.set_sel(Sel::Cells {
            canvas: self.active_canvas(),
            cells: run,
        });
        self.gesture_sel = self.sel.clone();
        self.begin_canvas_drag(x, y);
        self.select_drag = Some(SelectDrag::Cells {
            grab: (x, y),
            moved: false,
        });
        self.set_status(format!("{} cells · drag to move", self.sel.len()));
    }

    // -- Move tool --------------------------------------------------------

    /// Object press: a handle resizes, a line end drags, an object moves (with
    /// Shift toggling it into the selection), empty space bands objects.
    fn begin_object_press(&mut self, x: i32, y: i32, shift: bool) {
        let pick = self.move_hover_pick((x, y));
        if let Pick::Handle(h) = pick {
            self.begin_handle_drag(h, x, y);
            return;
        }
        if shift {
            if let Pick::Object(id) = pick {
                let mut ids = self.sel.ids().to_vec();
                match ids.iter().position(|i| *i == id) {
                    Some(i) => {
                        ids.remove(i);
                    }
                    None => ids.push(id),
                }
                self.set_sel(if ids.is_empty() {
                    Sel::None
                } else {
                    Sel::Objects(ids)
                });
                self.drawing = false;
                self.set_status(format!("toggled · {} objects", self.sel.ids().len()));
                return;
            }
            self.begin_canvas_drag(x, y);
            self.marquee = Some(Rect::from_points(x, y, x, y));
            self.select_drag = Some(SelectDrag::Marquee { add: true });
            self.set_status("add selection · drag a band");
            return;
        }
        match pick {
            Pick::Object(id) => {
                if let Some(layer) = self.doc.node(id).map(|n| n.layer) {
                    self.switch_pick_layer(layer);
                }
                if !self.sel.contains_object(id) {
                    self.set_sel(Sel::Objects(vec![id]));
                }
                self.gesture_sel = self.sel.clone();
                self.begin_node_move(x, y);
                if let Some(node) = self.doc.node(id) {
                    self.set_status(format!("{} · drag to move", Self::node_label(node)));
                }
            }
            Pick::InsideSelection => {
                self.gesture_sel = self.sel.clone();
                self.begin_node_move(x, y);
            }
            Pick::Empty | Pick::CellRun(_) => {
                self.set_sel(Sel::None);
                self.begin_canvas_drag(x, y);
                self.marquee = Some(Rect::from_points(x, y, x, y));
                self.select_drag = Some(SelectDrag::Marquee { add: false });
            }
            Pick::Handle(_) => {}
        }
    }

    fn begin_node_move(&mut self, x: i32, y: i32) {
        let before = self.doc.nodes.clone();
        self.begin_canvas_drag(x, y);
        self.select_drag = Some(SelectDrag::NodeMove {
            grab: (x, y),
            before,
            moved: false,
        });
    }

    /// Begin an object resize (or a line-end drag) from a handle.
    fn begin_handle_drag(&mut self, h: Handle, x: i32, y: i32) {
        let Some(id) = self.sel.single_object() else {
            return;
        };
        let Some(node) = self.doc.node(id) else {
            return;
        };
        if h.is_end() {
            let end = if h == Handle::EndA { 0 } else { 1 };
            let before = self.doc.nodes.clone();
            self.begin_canvas_drag(x, y);
            self.select_drag = Some(SelectDrag::LineEnd { id, end, before });
            self.set_status("line end · drag to attach or detach");
            return;
        }
        let Some(start) = node.body.rect() else {
            return;
        };
        let before = self.doc.nodes.clone();
        self.begin_canvas_drag(x, y);
        self.select_drag = Some(SelectDrag::NodeResize {
            id,
            handle: h,
            start,
            grab: (x, y),
            before,
        });
        self.set_status("resize · drag a handle");
    }

    /// Painting targets the picked object's layer, so a pick switches the
    /// active layer.
    fn switch_pick_layer(&mut self, layer: usize) {
        self.doc.set_active(layer);
    }

    /// Extend the live gesture. Shape previews rebuild from anchor+cursor;
    /// pencil dabs accumulate.
    pub fn update_stroke(&mut self, x: i32, y: i32, shift: bool) {
        let (x, y) = self.resolve_guard(x, y);
        self.cursor = (x, y);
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
                self.erase_object_hint(x, y);
            }
            Tool::Color => {
                // Recolor dab: paints the pots onto the cell under the
                // cursor without touching its glyph.
                if let Some(dab) = self.recolor_dab(x, y) {
                    self.scratch.set_from(&dab);
                }
            }
            Tool::Box if self.box_shapes => {
                self.shape_square = shift;
                self.scratch = self.shape_box_preview(a, (x, y), shift);
            }
            Tool::Box => {
                // Shift (where the terminal passes it) or the sticky square
                // lock constrains to squares, anchor fixed.
                let c = if shift {
                    Self::constrain_square_anchor(a, (x, y))
                } else {
                    (x, y)
                };
                let r = Rect::from_points(a.0, a.1, c.0, c.1);
                let mut patch = self.tint(&draw::draw_box(r, self.box_style));
                self.snap_active(&mut patch);
                self.scratch = patch;
            }
            Tool::Line if self.line_shapes => {
                self.shape_square = shift;
                self.scratch = self.shape_line_preview(a, (x, y), shift);
            }
            Tool::Line => {
                // Shift flips the bend axis (where the terminal passes it);
                // the sticky h-first lock does the same without a modifier.
                // Default draws vertical first.
                let horizontal_first = shift;
                let mut patch = self.tint(&draw::draw_line(a.0, a.1, x, y, horizontal_first));
                if self.arrow {
                    let head = Self::arrowhead_for(a.0, a.1, x, y, horizontal_first);
                    patch.set(x, y, Cell::new(head, self.ink(), self.bg.clone()));
                }
                // Outline style shapes the line: rounded bends or hollow
                // double runs.
                match self.box_style {
                    draw::BoxStyle::Rounded => Self::round_corners(&mut patch),
                    draw::BoxStyle::Double => Self::hollow_runs(&mut patch),
                    _ => {}
                }
                self.snap_active(&mut patch);
                self.scratch = patch;
            }
            Tool::Select | Tool::Move => {
                if self.select_drag.is_some() {
                    self.update_select_drag(x, y, shift);
                }
            }
            Tool::Fill | Tool::Dropper | Tool::Text | Tool::Pan => {}
        }
    }

    /// Shape-tool preview: the exact art the new node will draw.
    fn shape_box_preview(&self, anchor: (i32, i32), cur: (i32, i32), shift: bool) -> Layer {
        let c = if shift {
            Self::constrain_square_anchor(anchor, cur)
        } else {
            cur
        };
        let r = Rect::from_points(anchor.0, anchor.1, c.0, c.1);
        if self.oval {
            draw::draw_ellipse(r)
        } else {
            draw::draw_box(r, self.box_style)
        }
    }

    fn shape_line_preview(&self, anchor: (i32, i32), cur: (i32, i32), shift: bool) -> Layer {
        let route = if shift {
            Route::HorizontalFirst
        } else {
            Route::Auto
        };
        let ends = [LineEnd::new(anchor.0, anchor.1), LineEnd::new(cur.0, cur.1)];
        render::line_layer(&self.doc, ends, self.arrow, route).unwrap_or_default()
    }

    /// Rewrite light line glyphs to their double counterparts (Hollow style).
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
    /// composed lower-layer content stamped up with the pots, or — over empty
    /// space — a full block in the pots.
    fn recolor_dab(&self, x: i32, y: i32) -> Option<Layer> {
        let active = self.canvas_cells().get(x, y);
        let mut dab = Layer::new();
        if let Some(c) = active {
            dab.set(
                x,
                y,
                Cell::styled(c.ch.clone(), self.ink(), self.bg.clone(), c.bold, c.italic),
            );
            return Some(dab);
        }
        if let Some(composed) = self
            .doc
            .compose_with_at(self.frame, &self.styled_overlays(), &self.scratch, x, y)
        {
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

    /// Flood-fill cap: a single fill never paints more than this many cells.
    const MAX_FILL_CELLS: usize = 20_000;

    /// Fill bucket: connected empty space (clamped to the visible viewport)
    /// or connected same-color content takes the pots. Commits one undo entry
    /// immediately; an empty result commits nothing.
    pub fn flood_fill(&mut self, x: i32, y: i32) {
        let (x, y) = self.resolve_guard(x, y);
        // Inside an object the fill walks that interior only.
        let inside = self.entered_id().is_some();
        let view = inside.then(|| self.canvas_cells());
        let overlays = if inside {
            Vec::new()
        } else {
            self.styled_overlays()
        };
        let at = |cx: i32, cy: i32| match &view {
            Some(v) => v.get(cx, cy),
            None => self
                .doc
                .compose_with_at(self.frame, &overlays, &self.scratch, cx, cy),
        };
        let (ox, oy) = self.viewport;
        let (vw, vh) = self.visible;
        let mut x1 = ox.saturating_add(vw.max(1));
        let mut y1 = oy.saturating_add(vh.max(1));
        if inside {
            let Some(rect) = self.entered_rect() else {
                self.set_status(self.interior_hint());
                return;
            };
            if !rect.contains(x, y) {
                self.set_status(self.interior_hint());
                return;
            }
            x1 = x1.min(rect.right().saturating_add(1));
            y1 = y1.min(rect.bottom().saturating_add(1));
        }
        if x < ox || x >= x1 || y < oy || y >= y1 {
            self.set_status("fill: outside the viewport");
            return;
        }
        let seed = at(x, y);
        let same_fg = seed.as_ref().map(|c| c.fg.clone());
        let same_ch = seed.as_ref().map(|c| c.ch.clone());
        let seed_border = seed
            .as_ref()
            .is_some_and(|c| omaframe::entity::is_border_glyph(&c.ch));
        // Text seeds fill whole words: any same-fg, non-border content
        // matches (word bounds are spaces, empties, and borders).
        let seed_is_text = seed
            .as_ref()
            .is_some_and(|c| !omaframe::entity::is_border_glyph(&c.ch));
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
            let cur = at(cx, cy);
            let hit = match (&cur, &same_fg) {
                (None, None) => true,
                (Some(c), Some(fg)) => {
                    c.fg == *fg
                        && (Some(&c.ch) == same_ch.as_ref()
                            || (seed_border && omaframe::entity::is_border_glyph(&c.ch))
                            || (seed_is_text && !omaframe::entity::is_border_glyph(&c.ch)))
                }
                _ => false,
            };
            if !hit {
                continue;
            }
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
        if self.commit_canvas_patch(&patch, self.gesture_sel.clone()) {
            self.dirty = true;
            self.set_status(format!("fill: {n} cells"));
        }
    }

    /// Dropper pick: copy the committed cell's fg+bg into the pots verbatim.
    pub fn pick_at(&mut self, x: i32, y: i32) -> bool {
        let (x, y) = self.resolve_guard(x, y);
        let overlays = self.styled_overlays();
        match self.doc.cell_with_at(self.frame, &overlays, x, y) {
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

    /// Pencil right-click pick: the cell's character into the pencil.
    pub fn pick_char_at(&mut self, x: i32, y: i32) -> bool {
        let (x, y) = self.resolve_guard(x, y);
        let overlays = self.styled_overlays();
        match self.doc.cell_with_at(self.frame, &overlays, x, y) {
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

    /// Dropper left-click pick: the cell's fg into the fg pot.
    pub fn pick_fg_at(&mut self, x: i32, y: i32) -> bool {
        let (x, y) = self.resolve_guard(x, y);
        let overlays = self.styled_overlays();
        match self.doc.cell_with_at(self.frame, &overlays, x, y) {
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

    /// Dropper right-click pick: the cell's bg into the bg pot.
    pub fn pick_bg_at(&mut self, x: i32, y: i32) -> bool {
        let (x, y) = self.resolve_guard(x, y);
        let overlays = self.styled_overlays();
        match self.doc.cell_with_at(self.frame, &overlays, x, y) {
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

    /// Extend the live drag (cells, marquee, object move/resize, line end).
    fn update_select_drag(&mut self, x: i32, y: i32, shift: bool) {
        let (x, y) = self.resolve_guard(x, y);
        self.cursor = (x, y);
        let drag = match self.select_drag.clone() {
            Some(d) => d,
            None => return,
        };
        match drag {
            SelectDrag::Cells { grab, .. } => {
                let dx = x - grab.0;
                let dy = y - grab.1;
                let moved = dx != 0 || dy != 0;
                self.select_drag = Some(SelectDrag::Cells { grab, moved });
                if !moved {
                    self.scratch.clear();
                    return;
                }
                self.scratch = self.cells_move_patch(dx, dy);
                self.set_status(format!("move {dx:+},{dy:+} · release to drop"));
            }
            SelectDrag::Marquee { add } => {
                let a = self.anchor.unwrap_or((x, y));
                let band = Rect::from_points(a.0, a.1, x, y);
                self.marquee = Some(band);
                let sel = match self.tool {
                    Tool::Move => {
                        let band_ids = self.objects_in_rect(&band);
                        if add {
                            let mut ids = self.gesture_sel.ids().to_vec();
                            for id in band_ids {
                                if !ids.contains(&id) {
                                    ids.push(id);
                                }
                            }
                            if ids.is_empty() {
                                Sel::None
                            } else {
                                Sel::Objects(ids)
                            }
                        } else if band_ids.is_empty() {
                            Sel::None
                        } else {
                            Sel::Objects(band_ids)
                        }
                    }
                    _ => {
                        let cells = self.cells_in_rect(&band);
                        if add {
                            Self::union_cells(&self.gesture_sel, cells)
                        } else if cells.is_empty() {
                            Sel::None
                        } else {
                            Sel::Cells {
                                canvas: self.active_canvas(),
                                cells,
                            }
                        }
                    }
                };
                self.set_sel(sel);
                self.set_status(format!(
                    "select {}×{} · {} selected",
                    band.w,
                    band.h,
                    self.sel.len()
                ));
            }
            SelectDrag::NodeMove { grab, before, .. } => {
                let dx = x - grab.0;
                let dy = y - grab.1;
                let moved = dx != 0 || dy != 0;
                self.select_drag = Some(SelectDrag::NodeMove {
                    grab,
                    before: before.clone(),
                    moved,
                });
                self.doc.nodes = before;
                if moved {
                    let ids = self.sel.ids().to_vec();
                    let families = self.doc.node_families(&ids);
                    Self::translate_family(&mut self.doc.nodes, &families, dx, dy);
                }
                self.history.touch();
                if moved {
                    self.set_status(format!("move {dx:+},{dy:+} · release to drop"));
                }
            }
            SelectDrag::NodeResize {
                id,
                handle,
                start,
                grab,
                before,
            } => {
                let target = Self::drag_cursor(&start, handle, grab, (x, y));
                let Some(kind) = self.node_kind(id) else {
                    return;
                };
                let r = match &kind.1 {
                    Body::Box { .. } | Body::Oval { .. } => {
                        Self::resize_rect_fixed(&start, handle, target, shift, 2, 2, false)
                    }
                    Body::Widget(w) => {
                        let style = w.style_set.clone();
                        let kind_name = w.kind.clone();
                        self.widget_resize_rect(
                            &start,
                            &kind_name,
                            &style,
                            handle,
                            target,
                            shift,
                        )
                    }
                    _ => return,
                };
                let mut nodes = before.clone();
                if let Some(node) = nodes.iter_mut().find(|n| n.id == id) {
                    if let Some(rect) = node.rect_mut() {
                        *rect = r;
                    }
                }
                let families = self.doc.node_families(&[id]);
                Self::translate_origins(&mut nodes, &families, id, r.x - start.x, r.y - start.y);
                self.doc.nodes = nodes;
                self.history.touch();
                self.set_status(format!("resize {}x{}", r.w, r.h));
            }
            SelectDrag::LineEnd { id, end, before } => {
                let new_end = self.end_at((x, y), id);
                let mut nodes = before.clone();
                if let Some(node) = nodes.iter_mut().find(|n| n.id == id) {
                    if let Body::Line { ends, .. } = &mut node.body {
                        ends[end] = new_end;
                    }
                }
                self.doc.nodes = nodes;
                self.history.touch();
                self.set_status(match new_end {
                    LineEnd::Attached { .. } => "line end · attached",
                    LineEnd::Free { .. } => "line end · drag onto an edge to attach",
                });
            }
            SelectDrag::Stamp { .. } => {
                self.update_stamp(x, y);
            }
        }
    }

    /// Translate the selected cells by `(dx, dy)` as one canvas patch.
    fn cells_move_patch(&self, dx: i32, dy: i32) -> Layer {
        let view = self.canvas_cells();
        let mut patch = Layer::new();
        for (x, y) in self.sel.cells() {
            if let Some(c) = view.get(*x, *y) {
                patch.set(*x, *y, Cell::erased());
                patch.set(x.saturating_add(dx), y.saturating_add(dy), c);
            }
        }
        self.snap_canvas(&mut patch);
        patch
    }

    /// Move `members` (ids) by `(dx, dy)` in a node list: rects and free line
    /// ends translate; attachments are relative, so they follow their target.
    fn translate_family(nodes: &mut [Node], families: &[Vec<u32>], dx: i32, dy: i32) {
        let members: std::collections::HashSet<u32> =
            families.iter().flatten().copied().collect();
        for node in nodes.iter_mut() {
            if !members.contains(&node.id) {
                continue;
            }
            if let Some(rect) = node.rect_mut() {
                rect.x = rect.x.saturating_add(dx);
                rect.y = rect.y.saturating_add(dy);
            }
            if let Body::Line { ends, .. } = &mut node.body {
                for end in ends.iter_mut() {
                    if let LineEnd::Free { x, y } = end {
                        *x = x.saturating_add(dx);
                        *y = y.saturating_add(dy);
                    }
                }
            }
        }
    }

    /// Translate a resized object's descendants so contents move with the
    /// W/N edges (interiors are local and follow their object already).
    fn translate_origins(
        nodes: &mut [Node],
        families: &[Vec<u32>],
        root: u32,
        dx: i32,
        dy: i32,
    ) {
        if dx == 0 && dy == 0 {
            return;
        }
        let members: std::collections::HashSet<u32> = families
            .iter()
            .flatten()
            .copied()
            .filter(|id| *id != root)
            .collect();
        for node in nodes.iter_mut() {
            if !members.contains(&node.id) {
                continue;
            }
            if let Some(rect) = node.rect_mut() {
                rect.x = rect.x.saturating_add(dx);
                rect.y = rect.y.saturating_add(dy);
            }
            if let Body::Line { ends, .. } = &mut node.body {
                for end in ends.iter_mut() {
                    if let LineEnd::Free { x, y } = end {
                        *x = x.saturating_add(dx);
                        *y = y.saturating_add(dy);
                    }
                }
            }
        }
    }

    fn node_kind(&self, id: u32) -> Option<(u32, Body)> {
        self.doc.node(id).map(|n| (n.id, n.body.clone()))
    }

    /// The end an object attaches to at `cell`: the nearest box/oval/widget
    /// edge within one cell (on the edge or just outside it). `exclude` is the
    /// line itself (and its subtree), which must never attach to itself.
    pub fn attach_target(&self, cell: (i32, i32), exclude: u32) -> Option<(u32, Side, i32)> {
        let mut best: Option<(i32, std::cmp::Reverse<usize>, u32, Side, i32)> = None;
        for node in self.doc.nodes.iter() {
            if node.id == exclude || !render::node_visible(&self.doc, node) {
                continue;
            }
            if !self
                .doc
                .layers
                .get(node.layer)
                .is_some_and(|nl| nl.visible)
            {
                continue;
            }
            let Some(rect) = node.body.rect() else {
                continue;
            };
            if node.body.has_interior()
                && cell.0 > rect.x
                && cell.0 < rect.right()
                && cell.1 > rect.y
                && cell.1 < rect.bottom()
            {
                // Strictly inside the interior is a separate canvas, not an
                // edge to attach to.
                continue;
            }
            let Some((side, offset, dist)) = Self::side_hit(&rect, cell) else {
                continue;
            };
            let depth = self.doc.node_depth(node.id);
            let cand = (dist, std::cmp::Reverse(depth), node.id, side, offset);
            if best
                .as_ref()
                .is_none_or(|b| (b.0, b.1) > (cand.0, cand.1))
            {
                best = Some(cand);
            }
        }
        best.map(|(_, _, id, side, offset)| (id, side, offset))
    }

    /// Nearest side of `rect` to `cell`, when the cell is on or one cell
    /// outside that side's span. The side must point at the cell (a cell to
    /// the right of the rect is Right, never Top), so a cell beside a corner
    /// still binds the edge it actually sits outside of.
    fn side_hit(rect: &Rect, cell: (i32, i32)) -> Option<(Side, i32, i32)> {
        if rect.w == 0 || rect.h == 0 {
            return None;
        }
        let (x, y) = cell;
        let in_x = x >= rect.x.saturating_sub(1) && x <= rect.right().saturating_add(1);
        let in_y = y >= rect.y.saturating_sub(1) && y <= rect.bottom().saturating_add(1);
        let (side, offset, dist) = if y < rect.y {
            if !in_x {
                return None;
            }
            (Side::Top, x - rect.x, rect.y - y)
        } else if y > rect.bottom() {
            if !in_x {
                return None;
            }
            (Side::Bottom, x - rect.x, y - rect.bottom())
        } else if x < rect.x {
            if !in_y {
                return None;
            }
            (Side::Left, y - rect.y, rect.x - x)
        } else if x > rect.right() {
            if !in_y {
                return None;
            }
            (Side::Right, y - rect.y, x - rect.right())
        } else if y == rect.y {
            (Side::Top, x - rect.x, 0)
        } else if y == rect.bottom() {
            (Side::Bottom, x - rect.x, 0)
        } else if x == rect.x {
            (Side::Left, y - rect.y, 0)
        } else if x == rect.right() {
            (Side::Right, y - rect.y, 0)
        } else {
            return None;
        };
        let clamped = match side {
            Side::Top | Side::Bottom => offset.clamp(0, rect.w.saturating_sub(1) as i32),
            Side::Left | Side::Right => offset.clamp(0, rect.h.saturating_sub(1) as i32),
        };
        Some((side, clamped, dist))
    }

    /// The end a line end lands on for a drag at `cell`: attach when the
    /// cell is on/next to an object's edge, else free.
    pub fn end_at(&self, cell: (i32, i32), line: u32) -> LineEnd {
        match self.attach_target(cell, line) {
            Some((node, side, offset)) => LineEnd::attached(node, side, offset),
            None => LineEnd::new(cell.0, cell.1),
        }
    }

    /// Release: exactly one undo entry per gesture.
    fn end_select_drag(&mut self) {
        let drag = match self.select_drag.take() {
            Some(d) => d,
            None => return,
        };
        self.scratch.clear();
        match drag {
            SelectDrag::Cells { grab, moved, .. } => {
                if !moved {
                    self.set_status("select · kept");
                    return;
                }
                let dx = self.cursor.0 - grab.0;
                let dy = self.cursor.1 - grab.1;
                self.commit_cells_move(dx, dy);
            }
            SelectDrag::Marquee { add } => {
                let a = self.anchor.unwrap_or(self.cursor);
                let band = Rect::from_points(a.0, a.1, self.cursor.0, self.cursor.1);
                let sel = match self.tool {
                    Tool::Move => {
                        let band_ids = self.objects_in_rect(&band);
                        if add {
                            let mut ids = self.gesture_sel.ids().to_vec();
                            for id in band_ids {
                                if !ids.contains(&id) {
                                    ids.push(id);
                                }
                            }
                            if ids.is_empty() {
                                Sel::None
                            } else {
                                Sel::Objects(ids)
                            }
                        } else if band_ids.is_empty() {
                            Sel::None
                        } else {
                            Sel::Objects(band_ids)
                        }
                    }
                    _ => {
                        let cells = self.cells_in_rect(&band);
                        if add {
                            Self::union_cells(&self.gesture_sel, cells)
                        } else if cells.is_empty() {
                            Sel::None
                        } else {
                            Sel::Cells {
                                canvas: self.active_canvas(),
                                cells,
                            }
                        }
                    }
                };
                self.set_sel(sel);
                self.marquee = None;
                self.set_status(format!("{} selected", self.sel.len()));
            }
            SelectDrag::NodeMove {
                before, moved, ..
            } => {
                if !moved {
                    self.doc.nodes = before;
                    self.history.touch();
                    self.set_status("select · kept");
                    return;
                }
                let ids = self.sel.ids().to_vec();
                if ids.is_empty() {
                    self.doc.nodes = before;
                    return;
                }
                self.sel_epoch = self.sel_epoch.wrapping_add(1);
                if self
                    .history
                    .commit_multi(
                        &mut self.doc,
                        &[],
                        self.gesture_sel.clone(),
                        Some(before),
                        self.frame,
                    )
                {
                    self.dirty = true;
                }
                self.set_status(format!("moved {} object(s)", ids.len()));
            }
            SelectDrag::NodeResize {
                id,
                start,
                before,
                ..
            } => {
                let current = self.doc.node(id).and_then(|n| n.body.rect());
                if current == Some(start) || current.is_none() {
                    self.doc.nodes = before;
                    self.history.touch();
                    self.set_status("resize · unchanged");
                    return;
                }
                self.sel_epoch = self.sel_epoch.wrapping_add(1);
                if self
                    .history
                    .commit_multi(
                        &mut self.doc,
                        &[],
                        self.gesture_sel.clone(),
                        Some(before),
                        self.frame,
                    )
                {
                    self.dirty = true;
                }
                if let Some(rect) = current {
                    self.set_status(format!("resized {}x{}", rect.w, rect.h));
                }
            }
            SelectDrag::LineEnd { id, before, .. } => {
                let unchanged = self
                    .doc
                    .node(id)
                    .map(|n| n.body.clone())
                    == before
                        .iter()
                        .find(|n| n.id == id)
                        .map(|n| n.body.clone());
                if unchanged {
                    self.doc.nodes = before;
                    self.history.touch();
                    self.set_status("line end · unchanged");
                    return;
                }
                self.sel_epoch = self.sel_epoch.wrapping_add(1);
                if self
                    .history
                    .commit_multi(
                        &mut self.doc,
                        &[],
                        self.gesture_sel.clone(),
                        Some(before),
                        self.frame,
                    )
                {
                    self.dirty = true;
                }
                self.set_status("line reshape · committed");
            }
            SelectDrag::Stamp { kind } => {
                let Some(a) = self.anchor else { return };
                let r = self.stamp_rect(a, (self.cursor.0, self.cursor.1), &kind);
                self.commit_stamp(kind, r);
            }
        }
    }

    /// Commit a cell-set move as one canvas entry; the moved cells stay
    /// selected at their landing positions.
    fn commit_cells_move(&mut self, dx: i32, dy: i32) {
        let patch = self.cells_move_patch(dx, dy);
        let canvas = self.active_canvas();
        let local = self.to_canvas_patch(&patch);
        if local.is_empty() {
            self.set_status("move · nothing to move");
            return;
        }
        if self.history.commit_canvas(
            &mut self.doc,
            canvas,
            &local,
            self.gesture_sel.clone(),
        ) {
            self.dirty = true;
        }
        let moved: Vec<(i32, i32)> = self
            .sel
            .cells()
            .iter()
            .map(|(x, y)| (x.saturating_add(dx), y.saturating_add(dy)))
            .collect();
        self.set_sel(Sel::Cells {
            canvas,
            cells: moved,
        });
        self.set_status(format!("moved {dx:+},{dy:+} · {} cells", self.sel.len()));
    }

    /// Resize `start` by dragging `corner` to `cursor`, keeping the opposite
    /// corner/edge fixed. The moving edge is clamped to stay at least
    /// `min_w`/`min_h` cells from the fixed edge, so the fixed corner never
    /// moves and the rect never flips.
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
        let (fx, fy) = corner.opposite_corner(start);
        let moves_x = corner.is_corner() || matches!(corner, Handle::E | Handle::W);
        let moves_y = !lock_h && (corner.is_corner() || matches!(corner, Handle::N | Handle::S));

        let (mut nx, mut ny) = if square && corner.is_corner() {
            Self::square_from_fixed((fx, fy), cursor)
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
            Handle::EndA | Handle::EndB => {}
        }

        let (mut rx, mut rw) = if moves_x {
            let lo = (fx as i64).min(nx as i64);
            let hi = (fx as i64).max(nx as i64);
            (lo as i32, (hi - lo + 1).clamp(0, u32::MAX as i64) as u32)
        } else {
            (start.x, start.w)
        };
        let (mut ry, mut rh) = if moves_y {
            let lo = (fy as i64).min(ny as i64);
            let hi = (fy as i64).max(ny as i64);
            (lo as i32, (hi - lo + 1).clamp(0, u32::MAX as i64) as u32)
        } else {
            (start.y, start.h)
        };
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

    /// Pointer cell adjusted for a handle drag: the press cell sits outside
    /// the edge(s) the handle controls, so only the pointer delta may move
    /// that edge.
    fn drag_cursor(
        start: &Rect,
        corner: Handle,
        grab: (i32, i32),
        cursor: (i32, i32),
    ) -> (i32, i32) {
        let moves_x = corner.is_corner() || matches!(corner, Handle::E | Handle::W);
        let moves_y = corner.is_corner() || matches!(corner, Handle::N | Handle::S);
        let edge_x = if matches!(corner, Handle::W | Handle::NW | Handle::SW) {
            start.x
        } else {
            start.right()
        };
        let edge_y = if matches!(corner, Handle::N | Handle::NW | Handle::NE) {
            start.y
        } else {
            start.bottom()
        };
        (
            if moves_x {
                cursor.0.saturating_sub(grab.0.saturating_sub(edge_x))
            } else {
                cursor.0
            },
            if moves_y {
                cursor.1.saturating_sub(grab.1.saturating_sub(edge_y))
            } else {
                cursor.1
            },
        )
    }

    /// Release: commit one undo entry (or nothing for no-ops).
    pub fn end_stroke(&mut self) {
        // A release also ends a right-button gesture.
        self.right_drawing = false;
        if !self.drawing {
            return;
        }
        // Object/cell drags commit through their own paths.
        if self.select_drag.is_some() {
            self.end_select_drag();
            self.anchor = None;
            self.drawing = false;
            self.refresh_hover();
            return;
        }
        match self.tool {
            Tool::Fill | Tool::Dropper | Tool::Text | Tool::Pan => {
                self.anchor = None;
                self.drawing = false;
            }
            Tool::Box if self.box_shapes => self.commit_shape_box(),
            Tool::Line if self.line_shapes => self.commit_shape_line(),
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
                let layer_idx = self.doc.active();
                if self.commit_layer_patches(
                    &[(layer_idx, patch)],
                    self.gesture_sel.clone(),
                    None,
                ) {
                    self.dirty = true;
                }
                self.anchor = None;
                self.drawing = false;
            }
            Tool::Select | Tool::Move => {
                self.anchor = None;
                self.drawing = false;
            }
        }
        self.refresh_hover();
    }

    /// Finish a Box/oval shape drag: one node, one undo entry.
    fn commit_shape_box(&mut self) {
        let Some(a) = self.anchor else {
            self.drawing = false;
            return;
        };
        let b = self.cursor;
        let c = if self.shape_square {
            Self::constrain_square_anchor(a, b)
        } else {
            b
        };
        self.shape_square = false;
        let r = Rect::from_points(a.0, a.1, c.0, c.1);
        self.anchor = None;
        self.drawing = false;
        self.scratch.clear();
        if r.is_empty() || (r.w == 1 && r.h == 1) {
            self.set_status("shape · drag a larger rect");
            return;
        }
        let body = if self.oval {
            Body::Oval {
                rect: r,
                style: style_name(self.box_style).to_string(),
            }
        } else {
            Body::Box {
                rect: r,
                style: style_name(self.box_style).to_string(),
            }
        };
        let label = if self.oval { "oval" } else { "box" };
        self.push_shape(body, label, format!("{label} {}x{} · created", r.w, r.h));
    }

    /// Finish a Line shape drag: one line node, ends attached where the
    /// stroke touched an edge, one undo entry.
    fn commit_shape_line(&mut self) {
        let Some(a) = self.anchor else {
            self.drawing = false;
            return;
        };
        let b = self.cursor;
        let shift = self.shape_square;
        self.shape_square = false;
        self.anchor = None;
        self.drawing = false;
        self.scratch.clear();
        if a == b {
            self.set_status("shape · drag to draw a line");
            return;
        }
        let id = self.doc.next_node_id();
        let ends = [self.end_at(a, id), self.end_at(b, id)];
        let route = if shift {
            Route::HorizontalFirst
        } else {
            Route::Auto
        };
        let body = Body::Line {
            ends,
            arrow: self.arrow,
            style: style_name(self.box_style).to_string(),
            route,
        };
        let attached = ends.iter().filter(|e| e.target().is_some()).count();
        let msg = if attached > 0 {
            format!("line · created · {attached} end(s) attached")
        } else {
            "line · created".to_string()
        };
        self.push_shape_with_id(body, id, "line", msg);
    }

    /// Add a new shape node on the active layer (or as a child of the entered
    /// object) as one undo entry and report it.
    fn push_shape(&mut self, body: Body, kind: &str, status: String) {
        let id = self.doc.next_node_id();
        self.push_shape_with_id(body, id, kind, status);
    }

    fn push_shape_with_id(&mut self, body: Body, id: u32, kind: &str, status: String) {
        let layer = self.doc.active();
        let mut node = Node::shape(id, layer, body);
        node.parent = self.entered_id();
        node.name = self.shape_name(kind);
        let before = Some(self.doc.nodes.clone());
        self.doc.nodes.push(node);
        if self
            .history
            .commit_multi(&mut self.doc, &[], self.gesture_sel.clone(), before, self.frame)
        {
            self.dirty = true;
        }
        self.set_status(status);
    }

    /// Unused ordinal of a kind: `box 1`, `line 2`, …
    fn shape_name(&self, kind: &str) -> String {
        let n = self
            .doc
            .nodes
            .iter()
            .filter(|node| {
                matches!(
                    (&node.body, kind),
                    (Body::Box { .. }, "box")
                        | (Body::Oval { .. }, "oval")
                        | (Body::Line { .. }, "line")
                )
            })
            .count();
        format!("{kind} {}", n + 1)
    }

    /// Right-click eyedropper: the same fg+bg pick as the Dropper tool.
    pub fn grab_at(&mut self, x: i32, y: i32) -> bool {
        self.pick_at(x, y)
    }

    /// Delete clears exactly the live selection. Objects are removed with
    /// their descendants (their attached ends fall free); cells lose their
    /// paint. No selection → one cell at the cursor.
    pub fn delete_at_cursor(&mut self) {
        if self.tool == Tool::Text && self.text_start.is_some() {
            self.text_delete();
            return;
        }
        match &self.sel {
            Sel::None => {}
            Sel::Cells { canvas, cells } => {
                let before = self.sel.clone();
                let mut patch = Layer::new();
                for (x, y) in cells {
                    patch.set(*x, *y, Cell::erased());
                }
                self.snap_canvas(&mut patch);
                let canvas = *canvas;
                let local = self.to_canvas_patch(&patch);
                if self
                    .history
                    .commit_canvas(&mut self.doc, canvas, &local, before)
                {
                    self.dirty = true;
                    self.set_status("selection cut");
                }
                self.clear_selection_state();
                return;
            }
            Sel::Objects(ids) => {
                let ids = ids.clone();
                let before = self.sel.clone();
                let family = self.doc.node_families(&ids);
                let mut remove: std::collections::HashSet<u32> = std::collections::HashSet::new();
                for id in family.iter().flatten() {
                    remove.insert(*id);
                }
                let snapshot = Some(self.doc.nodes.clone());
                self.detach_from(&remove);
                self.doc.nodes.retain(|n| !remove.contains(&n.id));
                let n = remove.len();
                if self
                    .history
                    .commit_multi(&mut self.doc, &[], before, snapshot, self.frame)
                {
                    self.dirty = true;
                    self.set_status(format!("deleted {n} object(s)"));
                }
                self.clear_selection_state();
                return;
            }
        }
        let mut patch = Layer::new();
        patch.set(self.cursor.0, self.cursor.1, Cell::erased());
        let idx = self.doc.active();
        self.snap_active(&mut patch);
        if self.commit_layer_patches(&[(idx, patch)], Sel::None, None) {
            self.dirty = true;
            self.set_status("cleared 1 cell");
        }
    }

    /// Turn attached ends pointing at any removed id into free ends at the
    /// cell they resolved to, so a connector survives its box's removal.
    pub fn detach_from(&mut self, remove: &std::collections::HashSet<u32>) {
        let mut fixes: Vec<(u32, usize, LineEnd)> = Vec::new();
        for node in &self.doc.nodes {
            if remove.contains(&node.id) {
                continue;
            }
            let Body::Line { ends, .. } = &node.body else {
                continue;
            };
            for (i, end) in ends.iter().enumerate() {
                let Some(target) = end.target() else { continue };
                if !remove.contains(&target) {
                    continue;
                }
                if let Some(resolved) = end.resolve(&self.doc) {
                    fixes.push((node.id, i, LineEnd::new(resolved.pos.0, resolved.pos.1)));
                }
            }
        }
        for (id, idx, end) in fixes {
            if let Some(node) = self.doc.node_mut(id) {
                if let Body::Line { ends, .. } = &mut node.body {
                    ends[idx] = end;
                }
            }
        }
    }

    /// Select every cell of the current canvas (Select), or every object on
    /// it (Move).
    pub fn select_all(&mut self) {
        if self.tool == Tool::Move {
            let band = match self.entered_rect() {
                Some(r) => r,
                None => match omaframe::model::content_bounds(&self.doc, self.frame) {
                    Some(b) => b,
                    None => {
                        self.set_sel(Sel::None);
                        self.set_status("select all · empty");
                        return;
                    }
                },
            };
            let ids = self.objects_in_rect(&band);
            if ids.is_empty() {
                self.set_sel(Sel::None);
                self.set_status("select all · empty");
                return;
            }
            let n = ids.len();
            self.set_sel(Sel::Objects(ids));
            self.set_status(format!("selected all · {n} objects"));
            return;
        }
        let view = self.canvas_cells();
        let mut cells: Vec<(i32, i32)> = view.keys().collect();
        cells.sort_unstable_by_key(|(x, y)| (*y, *x));
        if cells.is_empty() {
            self.set_sel(Sel::None);
            self.set_status("select all · empty");
            return;
        }
        let n = cells.len();
        self.set_sel(Sel::Cells {
            canvas: self.active_canvas(),
            cells,
        });
        self.set_status(format!("selected all · {n} cells"));
    }
}

/// Bounds of a line node's drawn cells.
fn line_bounds(
    doc: &Document,
    ends: [LineEnd; 2],
    arrow: bool,
    route: Route,
) -> Option<Rect> {
    let layer = render::line_layer(doc, ends, arrow, route)?;
    let mut b: Option<Rect> = None;
    for (x, y) in layer.keys() {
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::test_support::*;

    /// Drag a box shape on the canvas via the Box tool's default shape mode.
    fn draw_box_shape(app: &mut App, a: (i32, i32), b: (i32, i32)) {
        app.set_tool(Tool::Box);
        app.start_stroke(a.0, a.1, false);
        app.update_stroke(b.0, b.1, false);
        app.end_stroke();
    }

    #[test]
    fn box_shift_constrains_to_square_gesture() {
        let mut app = App::new(test_doc(), None);
        app.set_tool(Tool::Box);
        app.set_box_shapes(false);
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
    fn box_shape_drag_creates_one_node() {
        let mut app = App::new(test_doc(), None);
        draw_box_shape(&mut app, (2, 2), (6, 4));
        assert_eq!(app.doc.nodes.len(), 1);
        let node = &app.doc.nodes[0];
        match &node.body {
            Body::Box { rect, style } => {
                assert_eq!((rect.x, rect.y, rect.w, rect.h), (2, 2, 5, 3));
                assert_eq!(style, "light");
            }
            other => panic!("expected a box node, got {other:?}"),
        }
        assert_eq!(node.layer, app.doc.active());
        assert_eq!(node.name, "box 1");
        // Art is derived, never stored.
        assert_eq!(app.doc.cell(2, 2), None);
        let overlays = app.styled_overlays();
        assert_eq!(
            overlays[app.doc.active()].get(2, 2).map(|c| c.ch),
            Some("┌".to_string())
        );
        assert_eq!(app.history.undo_len(), 1);
    }

    #[test]
    fn oval_toggle_draws_an_oval_node() {
        let mut app = App::new(test_doc(), None);
        app.toggle_option(Toggle::Oval);
        assert!(app.oval && app.box_shapes);
        app.start_stroke(0, 0, false);
        app.update_stroke(8, 4, false);
        app.end_stroke();
        assert!(matches!(app.doc.nodes[0].body, Body::Oval { .. }));
    }

    #[test]
    fn box_round_toggle_draws_rounded_corners() {
        let mut app = App::new(test_doc(), None);
        app.set_tool(Tool::Box);
        app.set_box_shapes(false);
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
        app.set_line_shapes(false);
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
        app.set_line_shapes(false);
        app.start_stroke(0, 0, false);
        app.update_stroke(4, 2, false);
        app.end_stroke();
        assert_eq!(app.doc.cell(0, 2).unwrap().ch, "└", "vertical-first bend");
        let mut app = App::new(test_doc(), None);
        app.set_tool(Tool::Line);
        app.set_line_shapes(false);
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
    fn select_moves_plain_cells_in_one_entry() {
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
        assert_eq!(app.sel.bbox(), Some(Rect::new(2, 2, 2, 2)));
        let undo_before = app.history.undo_len();
        // A press inside the live cell selection drags it.
        app.start_stroke(2, 2, false);
        app.update_stroke(4, 3, false);
        app.end_stroke();
        assert_eq!(app.history.undo_len(), undo_before + 1, "single entry");
        assert!(app.doc.cell(4, 3).is_some());
        assert!(app.doc.cell(5, 4).is_some());
        assert_eq!(app.doc.cell(2, 2), None);
        assert_eq!(app.sel.bbox(), Some(Rect::new(4, 3, 2, 2)));
        app.undo();
        assert!(app.doc.cell(2, 2).is_some(), "undo restores origin");
        assert_eq!(app.doc.cell(4, 3), None, "undo removes the move");
        assert!(app.doc.cell(3, 3).is_some(), "(3,3) was occupied pre-move");
    }

    #[test]
    fn select_click_without_drag_keeps_selection() {
        let mut app = App::new(test_doc(), None);
        app.set_tool(Tool::Pencil);
        app.ch = "z".to_string();
        app.start_stroke(2, 2, false);
        app.end_stroke();
        app.set_tool(Tool::Select);
        app.start_stroke(0, 0, false);
        app.update_stroke(5, 5, false);
        app.end_stroke();
        assert!(!app.sel.is_empty());
        let undo_before = app.history.undo_len();
        // A click on a selected cell without a drag keeps it.
        app.start_stroke(2, 2, false);
        app.end_stroke();
        assert_eq!(app.history.undo_len(), undo_before);
        assert!(!app.sel.is_empty(), "click keeps it");
        // A press on empty space bands nothing and clears.
        app.start_stroke(50, 50, false);
        app.end_stroke();
        assert!(app.sel.is_empty(), "empty click clears");
    }

    #[test]
    fn move_drags_a_box_and_keeps_attached_line_ends() {
        let mut app = App::new(test_doc(), None);
        draw_box_shape(&mut app, (1, 1), (5, 3));
        draw_box_shape(&mut app, (9, 1), (13, 3));
        app.set_tool(Tool::Line);
        app.start_stroke(5, 2, false);
        app.update_stroke(9, 2, false);
        app.end_stroke();
        let line_id = app
            .doc
            .nodes
            .iter()
            .find(|n| matches!(n.body, Body::Line { .. }))
            .map(|n| n.id)
            .expect("line node");
        let box_ids: Vec<u32> = app
            .doc
            .nodes
            .iter()
            .filter(|n| matches!(n.body, Body::Box { .. }))
            .map(|n| n.id)
            .collect();
        let ends = match &app.doc.node(line_id).unwrap().body {
            Body::Line { ends, .. } => *ends,
            _ => unreachable!(),
        };
        assert_eq!(ends[0].target(), Some(box_ids[0]), "start attaches");
        assert_eq!(ends[1].target(), Some(box_ids[1]), "end attaches");
        app.set_tool(Tool::Move);
        let undo_before = app.history.undo_len();
        // Grab the first box by its interior and drag it down two rows.
        app.start_stroke(3, 2, false);
        app.update_stroke(3, 4, false);
        app.end_stroke();
        assert_eq!(app.history.undo_len(), undo_before + 1, "single entry");
        let rect = app.doc.node(box_ids[0]).unwrap().rect();
        assert_eq!((rect.y, rect.h), (3, 3), "box moved");
        let ends = match &app.doc.node(line_id).unwrap().body {
            Body::Line { ends, .. } => *ends,
            _ => unreachable!(),
        };
        assert_eq!(ends[0].target(), Some(box_ids[0]), "still attached");
        let resolved = ends[0].resolve(&app.doc).expect("resolved");
        assert_eq!(
            resolved.pos,
            (rect.right() + 1, rect.y + 1),
            "the line leaves the moved box's right side"
        );
        app.undo();
        assert_eq!(app.doc.node(box_ids[0]).unwrap().rect().y, 1, "undo moves it back");
    }

    #[test]
    fn move_resize_follows_the_handle_and_commits_once() {
        let mut app = App::new(test_doc(), None);
        draw_box_shape(&mut app, (2, 2), (8, 6));
        app.set_tool(Tool::Move);
        app.start_stroke(5, 4, false);
        app.end_stroke();
        let rect = app.doc.nodes[0].rect();
        assert_eq!((rect.x, rect.y, rect.w, rect.h), (2, 2, 7, 5));
        let undo_before = app.history.undo_len();
        // SE handle sits one cell outside the bottom-right corner.
        app.start_stroke(9, 7, false);
        app.update_stroke(12, 9, true);
        app.end_stroke();
        assert_eq!(app.history.undo_len(), undo_before + 1);
        let r = app.doc.nodes[0].rect();
        assert_eq!(r.w, r.h, "shift made the resize square");
        assert_eq!((r.x, r.y), (2, 2), "the opposite corner stays put");
    }

    #[test]
    fn widget_resize_preview_matches_commit() {
        let mut app = App::new(test_doc(), None);
        app.arm_widget("window");
        app.start_stamp(2, 2, false);
        app.update_stroke(8, 5, false);
        app.end_stroke();
        let id = app.doc.nodes[0].id;
        let start = app.doc.nodes[0].rect();
        app.set_tool(Tool::Move);
        app.start_stroke(5, 3, false);
        app.end_stroke();
        app.start_stroke(start.right() + 1, start.bottom() + 1, false);
        app.update_stroke(start.right() + 7, start.bottom() + 3, false);
        let preview = app.doc.node(id).unwrap().rect();
        app.end_stroke();
        assert_eq!(app.doc.node(id).unwrap().rect(), preview, "preview == commit");
    }

    #[test]
    fn handle_geometry_outside_with_slop() {
        let r = Rect::new(2, 3, 5, 4);
        let hs = HandleSet::rect(r, ResizeAxes::default());
        // Handles sit one cell outside each corner and side midpoint.
        assert_eq!(Handle::NW.pos(&r), Some((1, 2)));
        assert_eq!(Handle::N.pos(&r), Some((4, 2)));
        assert_eq!(Handle::NE.pos(&r), Some((7, 2)));
        assert_eq!(Handle::E.pos(&r), Some((7, 5)));
        assert_eq!(Handle::SE.pos(&r), Some((7, 7)));
        assert_eq!(Handle::S.pos(&r), Some((4, 7)));
        assert_eq!(Handle::SW.pos(&r), Some((1, 7)));
        assert_eq!(Handle::W.pos(&r), Some((1, 5)));
        assert_eq!(hs.at(1, 2), Some(Handle::NW));
        assert_eq!(hs.at(1, 1), Some(Handle::NW), "one cell of slop");
        assert_eq!(hs.at(6, 2), Some(Handle::NE), "nearest handle wins");
        assert_eq!(hs.at(7, 7), Some(Handle::SE));
        assert_eq!(hs.at(4, 4), None, "the object interior is never a handle");
        assert_eq!(hs.at(3, 3), None, "the object border is never a handle");
        assert_eq!(hs.at(0, 0), None, "past the slop is no handle");
        assert_eq!(Handle::all(&r, ResizeAxes::default()).len(), 8);
        // Single-axis objects offer only the two edge midpoints.
        let row = Rect::new(0, 0, 1, 5);
        let handles = Handle::all(
            &row,
            ResizeAxes {
                x: true,
                y: false,
            },
        );
        assert_eq!(
            handles.iter().map(|(h, _)| *h).collect::<Vec<_>>(),
            vec![Handle::E, Handle::W]
        );
        assert!(Handle::all(&Rect::new(0, 0, 0, 3), ResizeAxes::default()).is_empty());
        assert!(Handle::NW.is_corner());
        assert!(!Handle::N.is_corner());
        assert_eq!(Handle::NW.opposite_corner(&r), (6, 6));
        assert_eq!(Handle::SE.opposite_corner(&r), (2, 3));
        // A line offers its two ends instead of a rect.
        let line = HandleSet::line([(1, 1), (5, 1)]);
        assert_eq!(line.at(1, 1), Some(Handle::EndA));
        assert_eq!(line.at(6, 1), Some(Handle::EndB), "one cell of slop");
        assert!(line.rect.is_none());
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
        draw_box_shape(&mut app, (2, 2), (8, 6));
        app.set_tool(Tool::Pencil);
        app.ch = "y".to_string();
        app.start_stroke(20, 20, false);
        app.end_stroke();
        app.undo();
        let redo_before = app.history.redo_len();
        assert!(redo_before > 0);
        app.set_tool(Tool::Move);
        app.start_stroke(5, 4, false);
        app.end_stroke();
        app.start_stroke(9, 7, false);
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
        let before = app.history.selection().clone();
        assert_eq!(before.bbox(), Some(Rect::new(2, 2, 1, 1)));
        app.start_stroke(2, 2, false);
        app.update_stroke(4, 4, false);
        app.end_stroke();
        assert_ne!(app.history.selection(), &before);
        app.undo();
        assert_eq!(app.history.selection(), &before);
    }
}

