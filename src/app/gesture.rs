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

/// Resize axes a selected entity can move. Single-row widget kinds lock the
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

/// The live selection's handles: a single drawn box or widget rect plus the
/// axes its resize may move.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct HandleSet {
    pub rect: Rect,
    pub axes: ResizeAxes,
}

impl HandleSet {
    /// Handle positions, corners first, then edge midpoints (axis-filtered).
    pub fn positions(&self) -> Vec<(Handle, (i32, i32))> {
        Handle::all(&self.rect, self.axes)
    }

    /// Handle a press at `(x, y)` grabs. Handles sit one cell outside the
    /// entity; slop is one cell (Chebyshev), nearest wins and an exact handle
    /// cell beats a slip. Cells inside the entity are never handles: its own
    /// interior and border keep their move grab, so a short label stays
    /// draggable.
    pub fn at(&self, x: i32, y: i32) -> Option<Handle> {
        if self.rect.contains(x, y) {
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
        matches!(
            self,
            Handle::NW | Handle::NE | Handle::SE | Handle::SW
        )
    }

    /// Cell of this handle: one cell outside `r`'s corner or side midpoint
    /// (`None` for empty rects). Positions never coincide, so degenerate
    /// rects simply offer fewer meaningful handles via [`Handle::all`].
    pub fn pos(self, r: &Rect) -> Option<(i32, i32)> {
        if r.w == 0 || r.h == 0 {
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
        })
    }

    /// Handles a resize on `axes` offers: all eight for a two-axis entity,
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
        }
    }
}

/// In-progress select-tool drag. A rubber-band selection uses the
/// anchor/drawing flow with `select_drag == None`.
#[derive(Clone, Debug)]
pub enum SelectDrag {
    /// Move the whole live selection: `grab` is the press cell, `moved` once
    /// the cursor leaves it. Boxes carry their connectors, polylines reroute
    /// attached ends, words and widgets move whole.
    MoveSet { grab: (i32, i32), moved: bool },
    /// Rubber band over empty space. `add` unions the result into the
    /// selection captured at press (Shift-marquee).
    Marquee { add: bool },
    /// Widget resize: fixed `start` rect, dragged handle, press cell `grab`
    /// (whose outside offset is subtracted so the edge follows the pointer
    /// delta). `current` is the constrained preview rect (Shift applied at
    /// drag time), so the commit uses exactly what the user saw (mouse-up
    /// carries no modifiers).
    ResizeWidget {
        id: u32,
        corner: Handle,
        start: Rect,
        grab: (i32, i32),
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
    /// Drawn-box resize: fixed `start` rect, dragged handle, press cell
    /// `grab`, the box's own layer and its interior content bounds (the
    /// shrink floor). `current` is the preview rect.
    ResizeBox {
        layer: usize,
        corner: Handle,
        start: Rect,
        grab: (i32, i32),
        content: Option<Rect>,
        current: Rect,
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
    /// Drag-handle set (a single box or widget only); `None` for sets.
    pub handles: Option<HandleSet>,
    /// Selection bbox: where `Alt` may grab the set.
    pub bbox: Option<Rect>,
}

/// Memo key for the hover pick: document generation, cell, modifiers and the
/// selection state the pick depends on.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct HoverKey {
    generation: u64,
    cell: (i32, i32),
    alt: bool,
    handles: Option<HandleSet>,
    bbox: Option<Rect>,
    /// Whether a hover applies at all (Select tool, no text/rename session).
    active: bool,
}

/// What a press at a cell acts on. Produced by [`pick`] and consumed by both
/// the press dispatcher and the hover preview, so they cannot disagree.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Pick {
    /// A resize handle of the live selection.
    Handle(Handle),
    /// A widget object, newest/deepest first, with its own layer.
    Widget { id: u32, layer: usize },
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
    /// A whole polyline; a corner or junction pick includes every leg.
    Line { layer: usize, cells: Vec<(i32, i32)> },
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
            Pick::Widget { id, .. } => doc.widget(*id).is_some_and(|w| w.rect.contains(x, y)),
            Pick::LineTip { cells, .. } => cells.contains(&(x, y)),
            // Boxes outline their perimeter: a label inside stays legible.
            Pick::Box { rect, .. } => {
                rect.contains(x, y)
                    && (x == rect.x || x == rect.right() || y == rect.y || y == rect.bottom())
            }
            Pick::Word { rect, .. } => rect.contains(x, y),
            Pick::Line { cells, .. } => cells.contains(&(x, y)),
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

/// Innermost widget under `cell` on a visible layer: the deepest child in the
/// parent chain, newest (topmost) on a tie.
fn widget_pick(doc: &Document, x: i32, y: i32) -> Option<(u32, usize)> {
    let mut best: Option<(usize, u32, usize)> = None;
    for w in &doc.widgets {
        if !w.rect.contains(x, y) {
            continue;
        }
        if !doc.layers.get(w.layer).is_some_and(|nl| nl.visible) {
            continue;
        }
        let depth = doc.widget_depth(w.id);
        if best.is_none_or(|(d, _, _)| depth >= d) {
            best = Some((depth, w.id, w.layer));
        }
    }
    best.map(|(_, id, layer)| (id, layer))
}

/// The pure pick: what a press at `cell` would act on, without touching any
/// state. Priority is handle → widget → line tip → box (smallest) → word →
/// line run → empty; `Alt` inside the live selection short-circuits to a
/// selection move. Each class is searched topmost visible layer first.
pub fn pick(doc: &Document, sel: SelState, cell: (i32, i32), mods: PickMods) -> Pick {
    let (x, y) = cell;
    if mods.alt && sel.bbox.is_some_and(|r| r.contains(x, y)) {
        return Pick::InsideSelection;
    }
    if let Some(hs) = sel.handles {
        if let Some(h) = hs.at(x, y) {
            return Pick::Handle(h);
        }
    }
    if let Some((id, layer)) = widget_pick(doc, x, y) {
        return Pick::Widget { id, layer };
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
        if let Some(cells) = entity::trace_line_entity(&nl.layer, x, y) {
            return Pick::Line { layer, cells };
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
        let handles = self.selection_handles();
        let bbox = self.sel.bbox();
        let active = self.tool == Tool::Select
            && !self.is_text_session()
            && !self.is_renaming_layer();
        let key = HoverKey {
            generation: self.history.generation(),
            cell: self.cursor,
            alt: self.hover_alt,
            handles,
            bbox,
            active,
        };
        if self.hover_key == Some(key) {
            return;
        }
        self.hover_key = Some(key);
        self.hover = active.then(|| {
            let state = SelState { handles, bbox };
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
            Pick::Widget { id, .. } => {
                let w = self.doc.widget(*id)?;
                let label = omaframe::widgets::freeform::name_of(&w.kind).unwrap_or(&w.kind);
                format!("Widget {label} {}×{} · drag", w.rect.w, w.rect.h)
            }
            Pick::LineTip { .. } => "Line tip · drag to reshape".to_string(),
            Pick::Box { rect, .. } => format!("Box {}×{} · drag", rect.w, rect.h),
            Pick::Word { .. } => "Word · drag".to_string(),
            Pick::Line { .. } => "Line · drag".to_string(),
            Pick::InsideSelection => {
                let r = self.sel.bbox()?;
                format!("Selection {}×{} · drag", r.w, r.h)
            }
            Pick::Empty => return None,
        })
    }
}

/// Glyph class of one box border side, inferred from the box being resized
/// so a rebake never restyles it.
#[derive(Clone, Copy, PartialEq, Eq)]
enum GlyphClass {
    Light,
    Heavy,
    Double,
    Ascii,
    Rounded,
}

impl GlyphClass {
    fn of(ch: &str) -> Option<Self> {
        match ch {
            "─" | "│" | "┌" | "┐" | "┘" | "└" | "┬" | "┴" | "┤" | "├" | "┼" => {
                Some(Self::Light)
            }
            "━" | "┃" | "┏" | "┓" | "┛" | "┗" => Some(Self::Heavy),
            "═" | "║" | "╔" | "╗" | "╝" | "╚" => Some(Self::Double),
            "-" | "|" | "+" => Some(Self::Ascii),
            "╭" | "╮" | "╯" | "╰" => Some(Self::Rounded),
            _ => None,
        }
    }

    fn corner_of(ch: &str) -> Option<Self> {
        match ch {
            "┌" | "┐" | "┘" | "└" => Some(Self::Light),
            "┏" | "┓" | "┛" | "┗" => Some(Self::Heavy),
            "╔" | "╗" | "╝" | "╚" => Some(Self::Double),
            "+" => Some(Self::Ascii),
            "╭" | "╮" | "╯" | "╰" => Some(Self::Rounded),
            _ => None,
        }
    }

    fn index(self) -> usize {
        match self {
            Self::Light => 0,
            Self::Heavy => 1,
            Self::Double => 2,
            Self::Ascii => 3,
            Self::Rounded => 4,
        }
    }

    fn horizontal(self) -> &'static str {
        match self {
            Self::Light | Self::Rounded => "─",
            Self::Heavy => "━",
            Self::Double => "═",
            Self::Ascii => "-",
        }
    }

    fn vertical(self) -> &'static str {
        match self {
            Self::Light | Self::Rounded => "│",
            Self::Heavy => "┃",
            Self::Double => "║",
            Self::Ascii => "|",
        }
    }

    /// Corner glyph by index (TL, TR, BR, BL).
    fn corner(self, idx: usize) -> &'static str {
        let set = match self {
            Self::Light => ["┌", "┐", "┘", "└"],
            Self::Heavy => ["┏", "┓", "┛", "┗"],
            Self::Double => ["╔", "╗", "╝", "╚"],
            Self::Ascii => ["+", "+", "+", "+"],
            Self::Rounded => ["╭", "╮", "╯", "╰"],
        };
        set[idx]
    }
}

/// A corner keeps its own class when the old perimeter had a real corner
/// glyph; otherwise the sides decide (mixed light/styled falls back to light).
fn corner_class(ch: &str, horizontal: GlyphClass, vertical: GlyphClass) -> GlyphClass {
    if let Some(class) = GlyphClass::corner_of(ch) {
        return class;
    }
    if horizontal == vertical {
        horizontal
    } else if horizontal == GlyphClass::Ascii || vertical == GlyphClass::Ascii {
        GlyphClass::Ascii
    } else {
        GlyphClass::Light
    }
}

/// Per-side glyph classes of a box outline, inferred from its committed
/// perimeter.
#[derive(Clone, Copy)]
struct OutlineSpec {
    top: GlyphClass,
    bottom: GlyphClass,
    left: GlyphClass,
    right: GlyphClass,
    corners: [GlyphClass; 4],
}

impl OutlineSpec {
    fn detect(layer: &Layer, r: &Rect) -> Self {
        let side_class = |cells: Vec<(i32, i32)>| {
            let mut counts = [0usize; 5];
            for (x, y) in cells {
                if let Some(c) = layer.get(x, y) {
                    if entity::is_border_glyph(&c.ch) {
                        if let Some(class) = GlyphClass::of(&c.ch) {
                            counts[class.index()] += 1;
                        }
                    }
                }
            }
            let mut class = GlyphClass::Light;
            let mut best = 0;
            for candidate in [
                GlyphClass::Light,
                GlyphClass::Heavy,
                GlyphClass::Double,
                GlyphClass::Ascii,
                GlyphClass::Rounded,
            ] {
                let n = counts[candidate.index()];
                if n > best {
                    best = n;
                    class = candidate;
                }
            }
            class
        };
        let (x0, y0, x1, y1) = (r.x, r.y, r.right(), r.bottom());
        let mut top = Vec::new();
        let mut bottom = Vec::new();
        let mut left = Vec::new();
        let mut right = Vec::new();
        for x in x0..=x1 {
            top.push((x, y0));
            bottom.push((x, y1));
        }
        for y in y0..=y1 {
            left.push((x0, y));
            right.push((x1, y));
        }
        let (top_c, bottom_c) = (side_class(top), side_class(bottom));
        let (left_c, right_c) = (side_class(left), side_class(right));
        let at = |x: i32, y: i32| layer.get(x, y).map(|c| c.ch).unwrap_or_default();
        let corners = [
            corner_class(&at(x0, y0), top_c, left_c),
            corner_class(&at(x1, y0), top_c, right_c),
            corner_class(&at(x1, y1), bottom_c, right_c),
            corner_class(&at(x0, y1), bottom_c, left_c),
        ];
        Self {
            top: top_c,
            bottom: bottom_c,
            left: left_c,
            right: right_c,
            corners,
        }
    }
}

impl App {
    /// Drop the live selection and any pending entity gesture. Used by Esc,
    /// layer changes and modal transitions — never by a tool switch.
    pub(super) fn clear_selection_state(&mut self) {
        self.commit_inspector_edit();
        self.inspector.widget = None;
        self.inspector.focus = None;
        self.inspector.edit = None;
        self.sel = Sel::None;
        self.history.clear_selection();
        self.select_drag = None;
        self.gesture_sel = Sel::None;
        self.marquee = None;
    }

    /// The single selected widget id, if the selection is exactly one.
    fn selected_widget(&self) -> Option<u32> {
        match self.sel.single()? {
            Ent::Widget { id, .. } => Some(*id),
            _ => None,
        }
    }

    /// Drag-handle set: a single drawn box or widget only. Widget kinds that
    /// render one row offer the horizontal axis only.
    pub fn selection_handles(&self) -> Option<HandleSet> {
        let (rect, axes) = match self.sel.single()? {
            Ent::Box { rect, .. } => (*rect, ResizeAxes::default()),
            Ent::Widget { id, rect } => {
                let w = self.doc.widget(*id)?;
                let (_, _, stretch_x, stretch_y) =
                    self.kind_geometry_in(&w.kind, &w.style_set);
                (
                    *rect,
                    ResizeAxes {
                        x: stretch_x,
                        y: stretch_y,
                    },
                )
            }
            _ => return None,
        };
        (rect.w > 0 && rect.h > 0).then_some(HandleSet { rect, axes })
    }

    /// Resolve one entity to its own cells, layer-qualified.
    fn ent_cells(&self, ent: &Ent) -> Vec<(usize, (i32, i32), Cell)> {
        let layer_cells = |layer: usize, rect: Option<&Rect>, cells: Option<&[(i32, i32)]>| {
            let Some(nl) = self.doc.layers.get(layer) else {
                return Vec::new();
            };
            let wanted: Option<std::collections::HashSet<(i32, i32)>> =
                cells.map(|cs| cs.iter().copied().collect());
            nl.layer
                .entries()
                .filter(|((x, y), c)| {
                    !c.is_transparent()
                        && match (rect, &wanted) {
                            (Some(r), _) => r.contains(*x, *y),
                            (None, Some(cs)) => cs.contains(&(*x, *y)),
                            _ => true,
                        }
                })
                .map(|((x, y), c)| (layer, (x, y), c))
                .collect()
        };
        match ent {
            Ent::Box { layer, rect } | Ent::Word { layer, rect } => {
                layer_cells(*layer, Some(rect), None)
            }
            Ent::Line { layer, cells } => layer_cells(*layer, None, Some(cells)),
            Ent::Cells { layer, cells } => layer_cells(*layer, None, Some(cells)),
            Ent::Widget { id, .. } => {
                let Some(w) = self.doc.widget(*id) else {
                    return Vec::new();
                };
                omaframe::widgets::widget_cells_with(w, self.style_source())
                    .into_iter()
                    .map(|(pos, c)| (w.layer, pos, c))
                    .collect()
            }
        }
    }

    /// Exactly the selected entities' cells, layer-qualified. This is what
    /// copy and the highlight read — never a bbox bag.
    pub(super) fn selection_cells(&self) -> Vec<(usize, (i32, i32), Cell)> {
        let mut cells: Vec<(usize, (i32, i32), Cell)> = Vec::new();
        for ent in self.sel.ents() {
            cells.extend(self.ent_cells(ent));
        }
        cells.sort_by_key(|(layer, (x, y), _)| (*y, *x, std::cmp::Reverse(*layer)));
        cells
    }

    /// Selected paint cells for a move: widget objects translate as objects,
    /// so their art is excluded here (it is not layer content).
    fn selection_move_cells(&self) -> Vec<(usize, (i32, i32), Cell)> {
        let mut cells: Vec<(usize, (i32, i32), Cell)> = Vec::new();
        for ent in self.sel.ents() {
            if matches!(ent, Ent::Widget { .. }) {
                continue;
            }
            cells.extend(self.ent_cells(ent));
        }
        cells.sort_by_key(|(layer, (x, y), _)| (*y, *x, std::cmp::Reverse(*layer)));
        cells
    }

    /// Highlight positions (layer is irrelevant: the composed glyph at that
    /// position is inverted).
    pub fn selection_positions(&self) -> std::collections::HashSet<(i32, i32)> {
        self.selection_cells()
            .into_iter()
            .map(|(_, pos, _)| pos)
            .collect()
    }

    /// Cells a Shift-click adds for a pick: any entity kind, plus a line's
    /// whole polyline.
    fn ent_for_pick(&self, hit: &Pick) -> Option<Ent> {
        match hit {
            Pick::Widget { id, .. } => {
                let rect = self.doc.widget(*id)?.rect;
                Some(Ent::Widget { id: *id, rect })
            }
            Pick::Box { layer, rect } => Some(Ent::Box {
                layer: *layer,
                rect: *rect,
            }),
            Pick::Word { layer, rect } => Some(Ent::Word {
                layer: *layer,
                rect: *rect,
            }),
            Pick::Line { layer, cells } => Some(Ent::Line {
                layer: *layer,
                cells: cells.clone(),
            }),
            _ => None,
        }
    }

    fn toggle_ent(&mut self, ent: Ent) {
        let mut ents = self.sel.ents().to_vec();
        if let Some(pos) = ents.iter().position(|e| *e == ent) {
            ents.remove(pos);
        } else {
            ents.push(ent);
        }
        self.sel = if ents.is_empty() {
            Sel::None
        } else {
            Sel::Set(ents)
        };
        self.sync_inspector();
    }

    /// True when `r` fully contains `inner`.
    fn rect_inside(outer: &Rect, inner: &Rect) -> bool {
        inner.x >= outer.x
            && inner.y >= outer.y
            && inner.right() <= outer.right()
            && inner.bottom() <= outer.bottom()
    }

    /// Selection from a rubber band: every entity fully inside, plus the
    /// loose cells that belong to no entity. Cells of an entity that only
    /// overlaps the band are owned by that entity and are not selected.
    fn entities_in_rect(&self, band: &Rect) -> Sel {
        let mut ents: Vec<Ent> = Vec::new();
        // Widgets are objects, not cells: a band takes one fully inside.
        for w in &self.doc.widgets {
            if !self.doc.layers.get(w.layer).is_some_and(|nl| nl.visible) {
                continue;
            }
            if !(w.rect.x <= band.right()
                && w.rect.right() >= band.x
                && w.rect.y <= band.bottom()
                && w.rect.bottom() >= band.y)
            {
                continue;
            }
            if Self::rect_inside(band, &w.rect) {
                ents.push(Ent::Widget {
                    id: w.id,
                    rect: w.rect,
                });
            }
        }
        for (layer, nl) in visible_layers(&self.doc) {
            let mut cells: Vec<(i32, i32)> = nl
                .layer
                .entries()
                .filter(|((x, y), c)| !c.is_transparent() && band.contains(*x, *y))
                .map(|((x, y), _)| (x, y))
                .collect();
            cells.sort_unstable_by_key(|(x, y)| (*y, *x));
            let mut boxes: Vec<Rect> = Vec::new();
            let mut owned: std::collections::HashSet<(i32, i32)> =
                std::collections::HashSet::new();
            for (x, y) in &cells {
                let pos = (*x, *y);
                if owned.contains(&pos) {
                    continue;
                }
                let Some(cell) = nl.layer.get(*x, *y) else {
                    continue;
                };
                if entity::is_text_ch(&cell.ch) {
                    if let Some(cells) = entity::detect_word(&nl.layer, *x, *y) {
                        for p in &cells {
                            owned.insert(*p);
                        }
                        if let Some(r) = entity::word_rect(&nl.layer, &cells) {
                            if Self::rect_inside(band, &r) {
                                ents.push(Ent::Word { layer, rect: r });
                            }
                        }
                        continue;
                    }
                }
                if entity::is_border_glyph(&cell.ch) || entity::is_arrow(&cell.ch) {
                    if let Some(hit) = entity::find_box(&nl.layer, *x, *y) {
                        if hit.rect.w >= 2 && hit.rect.h >= 2 {
                            if !boxes.contains(&hit.rect) {
                                for p in entity::cells_in_box(&nl.layer, &hit.rect) {
                                    owned.insert(p);
                                }
                                if Self::rect_inside(band, &hit.rect) {
                                    ents.push(Ent::Box {
                                        layer,
                                        rect: hit.rect,
                                    });
                                }
                                boxes.push(hit.rect);
                            }
                            continue;
                        }
                    }
                    if let Some(cells) = entity::trace_line_entity(&nl.layer, *x, *y) {
                        for p in &cells {
                            owned.insert(*p);
                        }
                        if cells.iter().all(|p| band.contains(p.0, p.1)) {
                            ents.push(Ent::Line { layer, cells });
                        }
                        continue;
                    }
                }
            }
            // Loose cells: inside the band but owned by no entity.
            let loose: Vec<(i32, i32)> = cells
                .into_iter()
                .filter(|p| !owned.contains(p))
                .collect();
            if !loose.is_empty() {
                ents.push(Ent::Cells { layer, cells: loose });
            }
        }
        if ents.is_empty() {
            Sel::None
        } else {
            Sel::Set(ents)
        }
    }

    /// Union a marquee result into an existing selection (Shift-marquee).
    fn union_sel(base: &Sel, add: Sel) -> Sel {
        if matches!(add, Sel::None) {
            return base.clone();
        }
        let mut ents = base.ents().to_vec();
        for ent in add.ents() {
            if !ents.contains(ent) {
                ents.push(ent.clone());
            }
        }
        if ents.is_empty() {
            Sel::None
        } else {
            Sel::Set(ents)
        }
    }

    /// Abort any in-progress canvas gesture. Modal dialogs swallow the
    /// mouse-up, so the gesture must be cancelled when a dialog opens or it
    /// would hijack the next press.
    pub(super) fn cancel_active_gesture(&mut self) {
        self.scratch.clear();
        self.select_drag = None;
        self.widget_preview.clear();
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
        let layer = self.doc.active_layer();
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

    /// Begin a canvas drag at `(x, y)`: anchor it, mark drawing, drop any
    /// stale preview.
    fn begin_canvas_drag(&mut self, x: i32, y: i32) {
        self.anchor = Some((x, y));
        self.drawing = true;
        self.scratch.clear();
    }

    /// Replace the live selection and mirror it into history.
    pub(crate) fn set_sel(&mut self, sel: Sel) {
        self.history.set_selection(sel.clone());
        self.sel = sel;
        self.sync_inspector();
    }

    /// Snap a patch against one named layer.
    fn snap_layer(&self, layer: usize, patch: &mut Layer) {
        draw::snap_patch(&self.doc, layer, patch);
    }

    /// Snap a patch against the active layer.
    fn snap_active(&self, patch: &mut Layer) {
        self.snap_layer(self.doc.active(), patch);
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
        self.gesture_sel = self.sel.clone();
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
        let state = SelState {
            handles: self.selection_handles(),
            bbox: self.sel.bbox(),
        };
        let hit = pick(&self.doc, state, (x, y), PickMods { alt });

        if let Pick::Handle(h) = hit {
            self.begin_handle_drag(h, x, y);
            return;
        }

        // Shift toggles one entity in or out; on empty space it starts an
        // adding rubber band instead.
        if shift {
            let ent = self.ent_for_pick(&hit).or_else(|| match &hit {
                Pick::LineTip { layer, tip, .. } => {
                    let cells =
                        entity::trace_line_entity(&self.doc.layers[*layer].layer, tip.0, tip.1)?;
                    Some(Ent::Line {
                        layer: *layer,
                        cells,
                    })
                }
                _ => None,
            });
            if let Some(ent) = ent {
                self.toggle_ent(ent);
                self.history.set_selection(self.sel.clone());
                self.marquee = None;
                self.drawing = false;
                self.set_status(format!("toggled · {} selected", self.sel.len()));
                return;
            }
            self.begin_canvas_drag(x, y);
            self.marquee = Some(Rect::from_points(x, y, x, y));
            self.select_drag = Some(SelectDrag::Marquee { add: true });
            self.set_status("add selection · drag a band");
            return;
        }

        match hit {
            Pick::Handle(_) => {}
            Pick::Widget { id, layer } => {
                self.switch_pick_layer(layer);
                let Some(rect) = self.doc.widget(id).map(|w| w.rect) else {
                    return;
                };
                let kind = self.doc.widget(id).map(|w| w.kind.clone()).unwrap_or_default();
                self.set_sel(Sel::Set(vec![Ent::Widget { id, rect }]));
                self.gesture_sel = self.sel.clone();
                self.begin_canvas_drag(x, y);
                self.select_drag = Some(SelectDrag::MoveSet {
                    grab: (x, y),
                    moved: false,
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
                self.set_sel(Sel::Set(vec![Ent::Box { layer, rect }]));
                self.gesture_sel = self.sel.clone();
                self.begin_canvas_drag(x, y);
                self.select_drag = Some(SelectDrag::MoveSet {
                    grab: (x, y),
                    moved: false,
                });
                self.set_status(format!(
                    "box {}x{} · drag to move · handles resize",
                    rect.w, rect.h
                ));
            }
            Pick::Word { layer, rect } => {
                self.switch_pick_layer(layer);
                self.set_sel(Sel::Set(vec![Ent::Word { layer, rect }]));
                self.gesture_sel = self.sel.clone();
                self.begin_canvas_drag(x, y);
                self.select_drag = Some(SelectDrag::MoveSet {
                    grab: (x, y),
                    moved: false,
                });
                self.set_status("word · drag to move");
            }
            Pick::Line { layer, cells } => {
                self.switch_pick_layer(layer);
                self.set_sel(Sel::Set(vec![Ent::Line { layer, cells }]));
                self.gesture_sel = self.sel.clone();
                self.begin_canvas_drag(x, y);
                self.select_drag = Some(SelectDrag::MoveSet {
                    grab: (x, y),
                    moved: false,
                });
                self.set_status("line · drag to move");
            }
            Pick::InsideSelection => {
                self.gesture_sel = self.sel.clone();
                self.begin_canvas_drag(x, y);
                self.select_drag = Some(SelectDrag::MoveSet {
                    grab: (x, y),
                    moved: false,
                });
            }
            Pick::Empty => {
                self.set_sel(Sel::None);
                self.begin_canvas_drag(x, y);
                self.marquee = Some(Rect::from_points(x, y, x, y));
                self.select_drag = Some(SelectDrag::Marquee { add: false });
            }
        }
    }

    /// Begin a resize drag from a selection handle. Only a single box or
    /// widget offers handles; both resize from any offered handle (edge
    /// handles move one axis).
    fn begin_handle_drag(&mut self, h: Handle, x: i32, y: i32) {
        if let Some(id) = self.selected_widget() {
            let Some(start) = self.doc.widget(id).map(|w| w.rect) else {
                return;
            };
            if let Some(layer) = self.doc.widget(id).map(|w| w.layer) {
                self.switch_pick_layer(layer);
            }
            self.begin_canvas_drag(x, y);
            self.widget_preview = vec![(id, start)];
            self.select_drag = Some(SelectDrag::ResizeWidget {
                id,
                corner: h,
                start,
                grab: (x, y),
                current: start,
            });
            self.set_status("resize · drag a handle");
            return;
        }
        let Some(Ent::Box { layer, rect }) = self.sel.single().cloned() else {
            return;
        };
        // A box may sit on a non-active layer; the rebake targets its own.
        self.switch_pick_layer(layer);
        let content = self.box_interior_bounds(&rect);
        self.begin_canvas_drag(x, y);
        self.select_drag = Some(SelectDrag::ResizeBox {
            layer,
            corner: h,
            start: rect,
            grab: (x, y),
            content,
            current: rect,
        });
        self.set_status("resize · drag a handle");
    }

    /// Bounding box of a box's interior content: non-transparent cells
    /// strictly inside `rect` on every visible layer. A shrink stops here so
    /// it cannot orphan text or clip what the box frames.
    fn box_interior_bounds(&self, rect: &Rect) -> Option<Rect> {
        let mut min = (i32::MAX, i32::MAX);
        let mut max = (i32::MIN, i32::MIN);
        for (_, nl) in visible_layers(&self.doc) {
            for ((x, y), c) in nl.layer.entries() {
                if c.is_transparent() || !rect.contains(x, y) {
                    continue;
                }
                if x == rect.x || x == rect.right() || y == rect.y || y == rect.bottom() {
                    continue;
                }
                min = (min.0.min(x), min.1.min(y));
                max = (max.0.max(x), max.1.max(y));
            }
        }
        (min.0 <= max.0).then(|| Rect::from_points(min.0, min.1, max.0, max.1))
    }

    /// Painting targets the picked entity's layer, so a pick switches the
    /// active layer.
    fn switch_pick_layer(&mut self, layer: usize) {
        self.doc.set_active(layer);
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
                self.erase_widget_hint(x, y);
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
                if self.select_drag.is_some() {
                    self.update_select_drag(x, y, shift);
                }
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
        let idx = self.doc.active();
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
        if let Some(composed) = self
            .doc
            .compose_with(&self.styled_overlays(), &self.scratch, x, y)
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
        let overlays = self.styled_overlays();
        let seed = self.doc.compose_with(&overlays, &self.scratch, x, y);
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
            let cur = self.doc.compose_with(&overlays, &self.scratch, cx, cy);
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
        self.history.set_pending_selection(self.gesture_sel.clone());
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
        let overlays = self.styled_overlays();
        match self.doc.cell_with(&overlays, x, y) {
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
        let overlays = self.styled_overlays();
        match self.doc.cell_with(&overlays, x, y) {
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
        let overlays = self.styled_overlays();
        match self.doc.cell_with(&overlays, x, y) {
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
        let overlays = self.styled_overlays();
        match self.doc.cell_with(&overlays, x, y) {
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

    /// Extend the live entity drag (move / resize / tip / stamp).
    fn update_select_drag(&mut self, x: i32, y: i32, shift: bool) {
        let (x, y) = self.resolve_guard(x, y);
        self.cursor = (x, y);
        let drag = match self.select_drag.clone() {
            Some(d) => d,
            None => return,
        };
        match drag {
            SelectDrag::MoveSet { grab, .. } => {
                let dx = x - grab.0;
                let dy = y - grab.1;
                let moved = dx != 0 || dy != 0;
                self.select_drag = Some(SelectDrag::MoveSet { grab, moved });
                if !moved {
                    self.scratch.clear();
                    self.widget_preview.clear();
                    return;
                }
                self.scratch = self.move_preview(dx, dy);
                self.widget_preview = self.widget_move_preview(dx, dy);
                self.set_status(format!("move {dx:+},{dy:+} · release to drop"));
            }
            SelectDrag::Marquee { add } => {
                let a = self.anchor.unwrap_or((x, y));
                let band = Rect::from_points(a.0, a.1, x, y);
                self.marquee = Some(band);
                let band_sel = self.entities_in_rect(&band);
                let sel = if add {
                    Self::union_sel(&self.gesture_sel, band_sel)
                } else {
                    band_sel
                };
                self.set_sel(sel);
                self.set_status(format!(
                    "select {}×{} · {} selected",
                    band.w,
                    band.h,
                    self.sel.len()
                ));
            }
            SelectDrag::ResizeWidget {
                id,
                corner,
                start,
                grab,
                ..
            } => {
                let (kind, style_set) = self
                    .doc
                    .widget(id)
                    .map(|w| (w.kind.clone(), w.style_set.clone()))
                    .unwrap_or_default();
                let target = Self::drag_cursor(&start, corner, grab, (x, y));
                let r = self.widget_resize_rect(&start, &kind, &style_set, corner, target, shift);
                self.select_drag = Some(SelectDrag::ResizeWidget {
                    id,
                    corner,
                    start,
                    grab,
                    current: r,
                });
                self.widget_preview = vec![(id, r)];
                self.set_status(format!("resize {}x{}", r.w, r.h));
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
            SelectDrag::ResizeBox {
                layer,
                corner,
                start,
                grab,
                content,
                ..
            } => {
                let target = Self::drag_cursor(&start, corner, grab, (x, y));
                let (r, clamped) =
                    Self::box_resize_rect(&start, corner, target, shift, content.as_ref());
                self.select_drag = Some(SelectDrag::ResizeBox {
                    layer,
                    corner,
                    start,
                    grab,
                    content,
                    current: r,
                });
                let mut patch = self.box_outline_patch(layer, &start, &r);
                self.snap_layer(layer, &mut patch);
                self.scratch = patch;
                if clamped {
                    self.set_status("resize · stops at interior content");
                } else {
                    self.set_status(format!("resize {}x{}", r.w, r.h));
                }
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
        self.widget_preview.clear();
        match drag {
            SelectDrag::MoveSet { grab, moved } => {
                if !moved {
                    // Click without drag: keep the selection.
                    self.set_status("select · kept");
                    return;
                }
                let dx = self.cursor.0 - grab.0;
                let dy = self.cursor.1 - grab.1;
                self.commit_move_set(dx, dy);
            }
            SelectDrag::Marquee { add } => {
                let a = self.anchor.unwrap_or(self.cursor);
                let band = Rect::from_points(a.0, a.1, self.cursor.0, self.cursor.1);
                let band_sel = self.entities_in_rect(&band);
                let sel = if add {
                    Self::union_sel(&self.gesture_sel, band_sel)
                } else {
                    band_sel
                };
                self.set_sel(sel);
                self.marquee = None;
                self.set_status(format!("{} selected", self.sel.len()));
            }
            SelectDrag::ResizeWidget { id, current, start, .. } => {
                if current == start {
                    self.set_status("resize · unchanged");
                    return;
                }
                self.commit_widget_resize(id, current);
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
                self.history.set_pending_selection(self.gesture_sel.clone());
                if self.history.commit(&mut self.doc, &patch) {
                    self.dirty = true;
                }
                self.set_sel(Sel::None);
                self.set_status("line reshaped");
            }
            SelectDrag::ResizeBox {
                layer, start, current, ..
            } => {
                if current == start {
                    self.set_status("resize · unchanged");
                    return;
                }
                self.commit_box_resize(layer, &start, &current);
            }
            SelectDrag::Stamp { kind } => {
                let Some(a) = self.anchor else { return };
                let r = self.stamp_rect(a, (self.cursor.0, self.cursor.1), &kind);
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

    /// Pointer cell adjusted for a handle drag: the press cell sits outside
    /// the edge(s) the handle controls, so only the pointer delta may move
    /// that edge. Without this a press on the drawn handle would grow the box
    /// by the handle's outside offset (and by the slop distance).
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

    /// Resize rect for a drawn-box handle drag: corners resize both axes
    /// (Shift constrains to square); edge handles resize one axis. Minimum
    /// 2×2 so a rebaked outline keeps its corners. The moving edge stops at
    /// `content` (the box's interior) so a shrink cannot orphan it.
    fn box_resize_rect(
        start: &Rect,
        corner: Handle,
        cursor: (i32, i32),
        square: bool,
        content: Option<&Rect>,
    ) -> (Rect, bool) {
        let mut r = Self::resize_rect_fixed(start, corner, cursor, square, 2, 2, false);
        let Some(c) = content else {
            return (r, false);
        };
        let mut clamped = false;
        let moves_x = corner.is_corner() || matches!(corner, Handle::E | Handle::W);
        let moves_y = corner.is_corner() || matches!(corner, Handle::N | Handle::S);
        if moves_x {
            if matches!(corner, Handle::NW | Handle::SW) {
                let want = r.x.min(c.x.saturating_sub(1));
                clamped |= want != r.x;
                r.x = want;
                r.w = (start.right() as i64 - want as i64 + 1)
                    .clamp(1, u32::MAX as i64) as u32;
            } else {
                let want = r.right().max(c.right().saturating_add(1));
                clamped |= want != r.right();
                r.w = (want as i64 - start.x as i64 + 1)
                    .clamp(1, u32::MAX as i64) as u32;
            }
        }
        if moves_y {
            if matches!(corner, Handle::NW | Handle::NE) {
                let want = r.y.min(c.y.saturating_sub(1));
                clamped |= want != r.y;
                r.y = want;
                r.h = (start.bottom() as i64 - want as i64 + 1)
                    .clamp(1, u32::MAX as i64) as u32;
            } else {
                let want = r.bottom().max(c.bottom().saturating_add(1));
                clamped |= want != r.bottom();
                r.h = (want as i64 - start.y as i64 + 1)
                    .clamp(1, u32::MAX as i64) as u32;
            }
        }
        (r, clamped)
    }

    /// Cells of a rect's perimeter (corners repeat; callers only read).
    fn perimeter_cells(r: &Rect) -> Vec<(i32, i32)> {
        let mut out = Vec::new();
        if r.w == 0 || r.h == 0 {
            return out;
        }
        let (x0, y0, x1, y1) = (r.x, r.y, r.right(), r.bottom());
        for x in x0..=x1 {
            out.push((x, y0));
            if y1 != y0 {
                out.push((x, y1));
            }
        }
        for y in y0..=y1 {
            out.push((x0, y));
            if x1 != x0 {
                out.push((x1, y));
            }
        }
        out
    }

    fn on_perimeter(r: &Rect, x: i32, y: i32) -> bool {
        r.contains(x, y)
            && (x == r.x || x == r.right() || y == r.y || y == r.bottom())
    }

    /// Footprint cells of a sane rect (empty for crafted oversized ones).
    fn rect_cells(r: &Rect) -> Vec<(i32, i32)> {
        const CAP: u32 = 512;
        if r.w == 0 || r.h == 0 || r.w.max(r.h) > CAP {
            return Vec::new();
        }
        let mut out = Vec::with_capacity(r.w as usize * r.h as usize);
        for y in r.y..=r.bottom() {
            for x in r.x..=r.right() {
                out.push((x, y));
            }
        }
        out
    }

    /// New outside-the-box anchor for an attachment of `old` after the box
    /// became `new`: the same side, clamped into the side's span.
    fn resize_anchor(new: &Rect, att: &entity::Attachment) -> (i32, i32) {
        match att.out {
            entity::UP => (
                att.anchor.0.clamp(new.x, new.right()),
                new.y.saturating_sub(1),
            ),
            entity::DOWN => (
                att.anchor.0.clamp(new.x, new.right()),
                new.bottom().saturating_add(1),
            ),
            entity::LEFT => (
                new.x.saturating_sub(1),
                att.anchor.1.clamp(new.y, new.bottom()),
            ),
            entity::RIGHT => (
                new.right().saturating_add(1),
                att.anchor.1.clamp(new.y, new.bottom()),
            ),
            _ => att.anchor,
        }
    }

    /// Erase/draw halves of a resize's connector reflow. Each attachment
    /// keeps its fixed far end and redraws from one cell outside the new
    /// perimeter, as a move does; the new footprint stays blocked so a
    /// connector never crosses the box.
    fn box_connector_reflow(
        &self,
        layer_idx: usize,
        old: &Rect,
        new: &Rect,
    ) -> (Layer, Layer) {
        use std::collections::{HashMap, HashSet};

        let Some(nl) = self.doc.layers.get(layer_idx) else {
            return (Layer::new(), Layer::new());
        };
        let atts = entity::trace_box_attachments(&nl.layer, old);
        let mut erase = Layer::new();
        let mut draw = Layer::new();
        if atts.is_empty() {
            return (erase, draw);
        }
        let blocked: HashSet<(i32, i32)> = Self::rect_cells(new).into_iter().collect();
        let mut run_colors: HashMap<(i32, i32), Cell> = HashMap::new();
        for att in &atts {
            for p in &att.run {
                if let Some(c) = nl.layer.get(p.0, p.1) {
                    run_colors.entry(*p).or_insert(c);
                }
            }
        }
        for att in &atts {
            let before = (
                att.anchor.0.saturating_add(att.out.0),
                att.anchor.1.saturating_add(att.out.1),
            );
            let after = Self::resize_anchor(new, att);
            if after == before {
                continue;
            }
            for p in &att.run {
                erase.set(p.0, p.1, Cell::erased());
            }
            draw.set_from(&entity::connector_patch(
                after,
                att.out,
                att.far,
                nl.layer.get(att.far.0, att.far.1),
                &blocked,
                &run_colors,
            ));
            if att.arrow_into_box && !blocked.contains(&after) {
                let (fg, bg) = match att.run.first().and_then(|p| nl.layer.get(p.0, p.1)) {
                    Some(c) => (c.fg, c.bg),
                    None => (PaintColor::theme("foreground"), None),
                };
                let head = match att.out {
                    entity::LEFT => "◄",
                    entity::RIGHT => "►",
                    entity::UP => "▼",
                    _ => "▲",
                };
                draw.set(after.0, after.1, Cell::new(head, fg, bg));
            }
        }
        (erase, draw)
    }

    /// Outline patch for resizing the drawn box `start` to `r`: erase the old
    /// perimeter and its connector runs (interior content is never touched),
    /// paint the new outline in the old box's own glyph classes, keep
    /// perimeter junctions that did not move, and reflow attached connectors
    /// exactly as a move does.
    fn box_outline_patch(&self, layer_idx: usize, start: &Rect, r: &Rect) -> Layer {
        let Some(nl) = self.doc.layers.get(layer_idx) else {
            return Layer::new();
        };
        let committed = &nl.layer;
        let spec = OutlineSpec::detect(committed, start);
        let mut patch = Layer::new();
        let mut old_outline: Vec<((i32, i32), Cell)> = Vec::new();
        let mut old_junctions: Vec<((i32, i32), Cell)> = Vec::new();
        for p in Self::perimeter_cells(start) {
            if let Some(c) = committed.get(p.0, p.1) {
                if entity::is_border_glyph(&c.ch) {
                    patch.set(p.0, p.1, Cell::erased());
                    old_outline.push((p, c.clone()));
                    if matches!(c.ch.as_str(), "┬" | "┴" | "├" | "┤" | "┼") {
                        old_junctions.push((p, c));
                    }
                }
            }
        }
        let (conn_erase, conn_draw) = self.box_connector_reflow(layer_idx, start, r);
        patch.set_from(&conn_erase);
        // Fallback when the old outline has no usable color: old top-left,
        // else the pots.
        let fallback = committed
            .get(start.x, start.y)
            .map(|c| (c.fg.clone(), c.bg.clone(), c.bold, c.italic))
            .unwrap_or((PaintColor::theme("foreground"), None, false, false));
        // Nearest-neighbor sampling, capped: gigantic outlines fall back to
        // the uniform color instead of an O(P·Q) scan per mousemove.
        const MAX_SAMPLE_CELLS: usize = 4000;
        let sample = |x: i32, y: i32| -> (PaintColor, Option<PaintColor>, bool, bool) {
            if old_outline.len() > MAX_SAMPLE_CELLS {
                return fallback.clone();
            }
            let mut best: Option<(u64, &Cell)> = None;
            for (pos, cell) in &old_outline {
                if pos.0 == x && pos.1 == y {
                    return (cell.fg.clone(), cell.bg.clone(), cell.bold, cell.italic);
                }
                let d = pos.0.abs_diff(x) as u64 + pos.1.abs_diff(y) as u64;
                if best.is_none_or(|(bd, _)| d < bd) {
                    best = Some((d, cell));
                }
            }
            best.map(|(_, c)| (c.fg.clone(), c.bg.clone(), c.bold, c.italic))
                .unwrap_or_else(|| fallback.clone())
        };
        let (x0, y0, x1, y1) = (r.x, r.y, r.right(), r.bottom());
        let mut glyphs: Vec<((i32, i32), &'static str)> = Vec::new();
        for x in x0..=x1 {
            glyphs.push(((x, y0), spec.top.horizontal()));
            if y1 != y0 {
                glyphs.push(((x, y1), spec.bottom.horizontal()));
            }
        }
        if y1 != y0 {
            for y in y0..=y1 {
                glyphs.push(((x0, y), spec.left.vertical()));
                if x1 != x0 {
                    glyphs.push(((x1, y), spec.right.vertical()));
                }
            }
        }
        if x1 != x0 && y1 != y0 {
            glyphs.push(((x0, y0), spec.corners[0].corner(0)));
            glyphs.push(((x1, y0), spec.corners[1].corner(1)));
            glyphs.push(((x1, y1), spec.corners[2].corner(2)));
            glyphs.push(((x0, y1), spec.corners[3].corner(3)));
        }
        for (p, ch) in glyphs {
            let (fg, bg, bold, italic) = sample(p.0, p.1);
            patch.set(p.0, p.1, Cell::styled(ch, fg, bg, bold, italic));
        }
        // A junction that did not move off the perimeter keeps its branches.
        for (p, c) in old_junctions {
            if Self::on_perimeter(r, p.0, p.1) {
                patch.set(p.0, p.1, c);
            }
        }
        patch.set_from(&conn_draw);
        patch
    }

    /// Commit a drawn-box resize: rebaked outline plus connector reflow in
    /// one undo entry, with the selection following the new rect.
    fn commit_box_resize(&mut self, layer: usize, start: &Rect, r: &Rect) {
        let mut patch = self.box_outline_patch(layer, start, r);
        self.snap_layer(layer, &mut patch);
        self.history.set_pending_selection(Sel::None);
        if self
            .history
            .commit_layer(&mut self.doc, layer, &patch, self.gesture_sel.clone())
        {
            self.dirty = true;
        }
        self.set_sel(Sel::Set(vec![Ent::Box { layer, rect: *r }]));
        self.set_status(format!("resized {}x{}", r.w, r.h));
    }

    /// One merged, snapped patch per touched layer for translating the live
    /// selection by `(dx, dy)`. Selected boxes carry their connectors,
    /// selected polylines reroute attached ends, and the translated cells are
    /// painted last so they win over both connectors and the vacated origin.
    fn move_patches(&self, dx: i32, dy: i32) -> Vec<(usize, Layer)> {
        use std::collections::{HashMap, HashSet};

        type RunKey = (usize, (i32, i32), (i32, i32));

        let selected = self.selection_move_cells();
        let selected_pos: HashSet<(usize, (i32, i32))> = selected
            .iter()
            .map(|(layer, pos, _)| (*layer, *pos))
            .collect();
        let mut erase: HashMap<usize, Layer> = HashMap::new();
        let mut paint: HashMap<usize, Layer> = HashMap::new();
        let mut conn: HashMap<usize, Layer> = HashMap::new();
        let mut dest: HashSet<(usize, (i32, i32))> = HashSet::new();

        for (layer, pos, cell) in &selected {
            let (tx, ty) = (
                pos.0.saturating_add(dx),
                pos.1.saturating_add(dy),
            );
            erase
                .entry(*layer)
                .or_default()
                .set(pos.0, pos.1, Cell::erased());
            paint
                .entry(*layer)
                .or_default()
                .set(tx, ty, cell.clone());
            dest.insert((*layer, (tx, ty)));
        }

        let sel_boxes: HashMap<usize, Vec<Rect>> = {
            let mut m: HashMap<usize, Vec<Rect>> = HashMap::new();
            for ent in self.sel.ents() {
                if let Ent::Box { layer, rect } = ent {
                    m.entry(*layer).or_default().push(*rect);
                }
            }
            m
        };
        let blocked_on = |layer: usize, dest: &HashSet<(usize, (i32, i32))>| {
            let mut blocked: HashSet<(i32, i32)> = dest
                .iter()
                .filter(|(l, _)| *l == layer)
                .map(|(_, p)| *p)
                .collect();
            if let Some(rects) = sel_boxes.get(&layer) {
                for r in rects {
                    if r.w.max(r.h) > 512 {
                        continue;
                    }
                    for y in r.y..=r.bottom() {
                        for x in r.x..=r.right() {
                            blocked.insert((
                                x.saturating_add(dx),
                                y.saturating_add(dy),
                            ));
                        }
                    }
                }
            }
            blocked
        };

        // Two selected boxes trace the same connector from both ends; the
        // first reflow owns it, so the second does not draw a second L.
        let mut handled_runs: HashSet<RunKey> = HashSet::new();
        // Boxes: reflow every traced connector unless the connector's own
        // cells are part of the selection (a selected line moves whole).
        for ent in self.sel.ents() {
            let Ent::Box { layer, rect } = ent else {
                continue;
            };
            let Some(nl) = self.doc.layers.get(*layer) else {
                continue;
            };
            let blocked = blocked_on(*layer, &dest);
            for att in entity::trace_box_attachments(&nl.layer, rect) {
                if att
                    .run
                    .iter()
                    .any(|p| selected_pos.contains(&(*layer, *p)))
                {
                    continue;
                }
                let far_in_sel_box = sel_boxes
                    .get(layer)
                    .is_some_and(|rs| rs.iter().any(|r| r.contains(att.far.0, att.far.1)));
                if far_in_sel_box {
                    let run_bounds = att.run.iter().fold(
                        (i32::MAX, i32::MAX, i32::MIN, i32::MIN),
                        |(x0, y0, x1, y1), p| {
                            (x0.min(p.0), y0.min(p.1), x1.max(p.0), y1.max(p.1))
                        },
                    );
                    let key = (
                        *layer,
                        (run_bounds.0, run_bounds.1),
                        (run_bounds.2, run_bounds.3),
                    );
                    if !handled_runs.insert(key) {
                        continue;
                    }
                }
                let target = if far_in_sel_box {
                    (
                        att.far.0.saturating_add(dx),
                        att.far.1.saturating_add(dy),
                    )
                } else {
                    att.far
                };
                let new_anchor = (
                    att.anchor.0.saturating_add(att.out.0).saturating_add(dx),
                    att.anchor.1.saturating_add(att.out.1).saturating_add(dy),
                );
                let colors: HashMap<(i32, i32), Cell> = att
                    .run
                    .iter()
                    .filter_map(|p| nl.layer.get(p.0, p.1).map(|c| (*p, c)))
                    .collect();
                let layer_conn = conn.entry(*layer).or_default();
                for p in &att.run {
                    erase.entry(*layer).or_default().set(p.0, p.1, Cell::erased());
                }
                layer_conn.set_from(&entity::connector_patch(
                    new_anchor,
                    att.out,
                    target,
                    nl.layer.get(att.far.0, att.far.1),
                    &blocked,
                    &colors,
                ));
                if att.arrow_into_box && !blocked.contains(&new_anchor) {
                    let (fg, bg) = match att.run.first().and_then(|p| nl.layer.get(p.0, p.1)) {
                        Some(c) => (c.fg, c.bg),
                        None => (PaintColor::theme("foreground"), None),
                    };
                    let head = match att.out {
                        entity::LEFT => "◄",
                        entity::RIGHT => "►",
                        entity::UP => "▼",
                        _ => "▲",
                    };
                    layer_conn.set(new_anchor.0, new_anchor.1, Cell::new(head, fg, bg));
                }
            }
        }

        // Selected polylines: an endpoint that touched an unselected box
        // stays attached — a connector is redrawn to the moved end.
        let empty_colors: HashMap<(i32, i32), Cell> = HashMap::new();
        for ent in self.sel.ents() {
            let Ent::Line { layer, cells } = ent else {
                continue;
            };
            let Some(nl) = self.doc.layers.get(*layer) else {
                continue;
            };
            let set: HashSet<(i32, i32)> = cells.iter().copied().collect();
            let blocked = blocked_on(*layer, &dest);
            for &e in cells {
                let degree = [(1, 0), (-1, 0), (0, 1), (0, -1)]
                    .iter()
                    .filter(|(ax, ay)| set.contains(&(e.0 + ax, e.1 + ay)))
                    .count();
                if degree != 1 {
                    continue;
                }
                for (ax, ay) in [(1, 0), (-1, 0), (0, 1), (0, -1)] {
                    let n = (e.0 + ax, e.1 + ay);
                    if set.contains(&n) {
                        continue;
                    }
                    let Some(box_ch) = nl.layer.get(n.0, n.1) else {
                        continue;
                    };
                    if !entity::is_border_glyph(&box_ch.ch) {
                        continue;
                    }
                    let Some(hit) = entity::find_box(&nl.layer, n.0, n.1) else {
                        continue;
                    };
                    if hit.rect.w < 2
                        || hit.rect.h < 2
                        || sel_boxes
                            .get(layer)
                            .is_some_and(|rs| rs.contains(&hit.rect))
                    {
                        continue;
                    }
                    let out = (e.0 - n.0, e.1 - n.1);
                    let far = (
                        e.0.saturating_add(dx),
                        e.1.saturating_add(dy),
                    );
                    conn.entry(*layer).or_default().set_from(&entity::connector_patch(
                        e,
                        out,
                        far,
                        nl.layer.get(e.0, e.1),
                        &blocked,
                        &empty_colors,
                    ));
                }
            }
        }

        let mut layers: Vec<usize> = erase
            .keys()
            .chain(paint.keys())
            .chain(conn.keys())
            .copied()
            .collect();
        layers.sort_unstable();
        layers.dedup();
        let mut out = Vec::new();
        for layer in layers {
            let mut patch = erase.remove(&layer).unwrap_or_default();
            if let Some(c) = conn.remove(&layer) {
                patch.set_from(&c);
            }
            if let Some(p) = paint.remove(&layer) {
                patch.set_from(&p);
            }
            draw::snap_patch(&self.doc, layer, &mut patch);
            if !patch.is_empty() {
                out.push((layer, patch));
            }
        }
        out
    }

    /// Ghost preview of a set move: the same snapped patches the commit
    /// applies, merged bottom-up so the landing is exactly what drop paints.
    fn move_preview(&self, dx: i32, dy: i32) -> Layer {
        let mut preview = Layer::new();
        for (_, patch) in self.move_patches(dx, dy) {
            preview.set_from(&patch);
        }
        preview
    }

    /// Widget rects at their landing positions for a live set move (selected
    /// widgets plus every descendant).
    fn widget_move_preview(&self, dx: i32, dy: i32) -> Vec<(u32, Rect)> {
        let mut ids: Vec<u32> = Vec::new();
        for ent in self.sel.ents() {
            if let Ent::Widget { id, .. } = ent {
                for member in self.doc.widget_family(*id) {
                    if !ids.contains(&member) {
                        ids.push(member);
                    }
                }
            }
        }
        ids.into_iter()
            .filter_map(|id| {
                self.doc.widget(id).map(|w| {
                    (
                        id,
                        Rect::new(
                            w.rect.x.saturating_add(dx),
                            w.rect.y.saturating_add(dy),
                            w.rect.w,
                            w.rect.h,
                        ),
                    )
                })
            })
            .collect()
    }

    /// Commit a selection move as one undo entry covering every touched
    /// layer; the translated entities stay selected. A selected widget moves
    /// with all of its descendants.
    fn commit_move_set(&mut self, dx: i32, dy: i32) {
        let patches = self.move_patches(dx, dy);
        let selected_widgets: Vec<u32> = self
            .sel
            .ents()
            .iter()
            .filter_map(|e| match e {
                Ent::Widget { id, .. } => Some(*id),
                _ => None,
            })
            .collect();
        let mut moving: Vec<u32> = Vec::new();
        for id in &selected_widgets {
            for member in self.doc.widget_family(*id) {
                if !moving.contains(&member) {
                    moving.push(member);
                }
            }
        }
        let widgets_before = (!moving.is_empty()).then(|| self.doc.widgets.clone());
        if patches.is_empty() && widgets_before.is_none() {
            self.set_status("move · nothing to move");
            return;
        }
        for id in &moving {
            if let Some(w) = self.doc.widget_mut(*id) {
                w.rect.x = w.rect.x.saturating_add(dx);
                w.rect.y = w.rect.y.saturating_add(dy);
            }
        }
        let before = self.gesture_sel.clone();
        if self
            .history
            .commit_multi(&mut self.doc, &patches, before, widgets_before)
        {
            self.dirty = true;
        }
        let moved: Vec<Ent> = self
            .sel
            .ents()
            .iter()
            .map(|e| e.translated(dx, dy))
            .collect();
        self.set_sel(Sel::Set(moved));
        self.set_status(format!(
            "moved {dx:+},{dy:+} · {} selected",
            self.sel.len()
        ));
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
                let layer_idx = self.doc.active();
                self.history.set_pending_selection(Sel::None);
                if self.history.commit_full(
                    &mut self.doc,
                    layer_idx,
                    &patch,
                    self.gesture_sel.clone(),
                    None,
                ) {
                    self.dirty = true;
                }
                self.anchor = None;
                self.drawing = false;
            }
            Tool::Select => {
                self.anchor = None;
                self.drawing = false;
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
            self.gesture_sel = Sel::None;
            self.pending_delete_layer = None;
            self.pending_delete_at = None;
            return;
        }
        let base_sel = self.gesture_sel.clone();
        self.gesture_sel = Sel::None;
        self.pending_delete_layer = None;
        self.pending_delete_at = None;
        if let Some(drag) = self.select_drag.take() {
            // A cancelled band restores the selection it started from.
            if matches!(drag, SelectDrag::Marquee { .. }) {
                self.set_sel(base_sel);
            }
            self.scratch.clear();
            self.widget_preview.clear();
            self.anchor = None;
            self.drawing = false;
            self.marquee = None;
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
        if !self.sel.is_empty() {
            self.clear_selection_state();
            self.set_status("select · cleared");
        }
    }

    /// Right-click eyedropper: the same fg+bg pick as the Dropper tool.
    pub fn grab_at(&mut self, x: i32, y: i32) -> bool {
        self.pick_at(x, y)
    }

    /// Delete clears exactly the live selection: widget objects are removed
    /// (with descendants), other entities lose their cells. No selection →
    /// one cell at the cursor.
    pub fn delete_at_cursor(&mut self) {
        if self.tool == Tool::Text && self.text_start.is_some() {
            self.text_delete();
            return;
        }
        if !self.sel.is_empty() {
            let before = self.sel.clone();
            let mut patches: Vec<(usize, Layer)> = Vec::new();
            for ent in self.sel.ents() {
                if matches!(ent, Ent::Widget { .. }) {
                    continue;
                }
                for (layer, (x, y), _) in self.ent_cells(ent) {
                    let idx = match patches.iter().position(|(l, _)| *l == layer) {
                        Some(i) => i,
                        None => {
                            patches.push((layer, Layer::new()));
                            patches.len() - 1
                        }
                    };
                    patches[idx].1.set(x, y, Cell::erased());
                }
            }
            for (layer, patch) in &mut patches {
                draw::snap_patch(&self.doc, *layer, patch);
            }
            let mut remove = std::collections::HashSet::new();
            for ent in self.sel.ents() {
                if let Ent::Widget { id, .. } = ent {
                    for member in self.doc.widget_family(*id) {
                        remove.insert(member);
                    }
                }
            }
            let widgets_before = (!remove.is_empty()).then(|| self.doc.widgets.clone());
            if patches.is_empty() && widgets_before.is_none() {
                self.set_status("nothing to delete");
                self.clear_selection_state();
                return;
            }
            self.doc.widgets.retain(|w| !remove.contains(&w.id));
            if self
                .history
                .commit_multi(&mut self.doc, &patches, before, widgets_before)
            {
                self.dirty = true;
                self.set_status("selection cut");
            }
            self.clear_selection_state();
            return;
        }
        let mut patch = Layer::new();
        patch.set(self.cursor.0, self.cursor.1, Cell::erased());
        // Match the eraser/cut paths: unsnap the junction this removal
        // disconnects.
        let idx = self.doc.active();
        self.snap_active(&mut patch);
        self.history.set_pending_selection(Sel::None);
        if self
            .history
            .commit_full(&mut self.doc, idx, &patch, Sel::None, None)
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

    /// Select every entity on the visible layers, plus loose cells.
    pub fn select_all(&mut self) {
        let mut bounds = omaframe::model::content_bounds(&self.doc);
        for w in &self.doc.widgets {
            let r = w.rect;
            bounds = Some(match bounds {
                None => r,
                Some(b) => Rect::from_points(
                    b.x.min(r.x),
                    b.y.min(r.y),
                    b.right().max(r.right()),
                    b.bottom().max(r.bottom()),
                ),
            });
        }
        let Some(b) = bounds else {
            self.set_sel(Sel::None);
            self.set_status("select all · empty");
            return;
        };
        let sel = self.entities_in_rect(&b);
        let n = sel.len();
        self.set_sel(sel);
        self.set_status(format!("selected all · {n}"));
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
        let sel = app.history.selection().bbox().expect("rubber selection");
        assert_eq!((sel.x, sel.y, sel.w, sel.h), (2, 2, 2, 2));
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
        assert_eq!(
            app.history.selection().bbox(),
            Some(Rect::new(3, 3, 2, 2))
        );
        app.undo();
        assert!(app.doc.cell(2, 2).is_some(), "undo restores origin");
        assert_eq!(app.doc.cell(4, 4), None, "undo removes the move");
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
        assert!(!app.history.selection().is_empty());
        let undo_before = app.history.undo_len();
        // A plain press on empty space clears; Alt inside the bbox keeps it.
        app.start_stroke(4, 4, false);
        app.end_stroke();
        assert!(app.history.selection().is_empty(), "re-pick clears the empty");
        app.start_stroke(0, 0, false);
        app.update_stroke(5, 5, false);
        app.end_stroke();
        app.start_stroke_mods(2, 2, false, true);
        app.end_stroke();
        assert_eq!(app.history.undo_len(), undo_before);
        assert!(!app.history.selection().is_empty(), "Alt click keeps it");
        app.start_stroke(50, 50, false);
        app.end_stroke();
        assert!(app.history.selection().is_empty(), "outside click clears");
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
            app.history.selection().bbox(),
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
        assert_eq!(app.history.selection().bbox(), Some(Rect::new(3, 1, 5, 3)));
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
        app.arm_widget("window");
        app.start_stamp(2, 2, false);
        app.update_stroke(8, 5, false);
        app.end_stroke();
        let start = app.doc.widgets[0].rect;
        let (se_x, se_y) = (start.right() + 1, start.bottom() + 1);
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
        app.start_stroke(6, 4, false);
        app.update_stroke(9, 4, true);
        let current = match &app.select_drag {
            Some(SelectDrag::ResizeBox { current, .. }) => *current,
            other => panic!("expected box resize, got {other:?}"),
        };
        app.end_stroke();
        assert_eq!(
            app.history.selection().bbox(),
            Some(current),
            "box preview == commit"
        );
    }

    #[test]
    fn handle_geometry_outside_with_slop() {
        let r = Rect::new(2, 3, 5, 4);
        let hs = HandleSet {
            rect: r,
            axes: ResizeAxes::default(),
        };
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
        assert_eq!(hs.at(4, 4), None, "the entity interior is never a handle");
        assert_eq!(hs.at(3, 3), None, "the entity border is never a handle");
        assert_eq!(hs.at(0, 0), None, "past the slop is no handle");
        assert_eq!(Handle::all(&r, ResizeAxes::default()).len(), 8);
        // Single-axis entities offer only the two edge midpoints.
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
        app.start_stroke(6, 4, false);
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



