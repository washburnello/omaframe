//! Document model: grid + sparse color layers + diff-stack undo.
//!
//! Compose is top-wins (invisible layers skipped, scratch above all), and a
//! cell is transparent when absent or when `ch` is empty/space/NUL, so lower
//! layers show through. [`Layer::set`] stores cells verbatim so eraser
//! scratch can express deletions; committed layers stay sparse because
//! [`Layer::apply`] and load/save drop transparent entries. A wide char
//! lives at its anchor with a skipped continuation guard at `(x + 1, y)`.
//! Undo is a diff stack capped at [`MAX_UNDO`], one entry per gesture.
//!
//! The file format (`skills/omaframe/schema.json`) loads tolerantly
//! (unknown keys ignored, out-of-grid coordinates preserved) but fails
//! loudly on bad versions, colors, cell shapes, layers and grids.

use std::collections::{BTreeMap, HashMap};
use std::fmt::{self, Write as _};
use std::path::Path;

use serde::{Deserialize, Serialize};
use unicode_width::UnicodeWidthStr;

use crate::widgets::{Style, StyleDef};

/// Undo depth cap. Older entries are dropped on push.
pub const MAX_UNDO: usize = 50;

/// Wireframe file extension; the loader rejects anything else.
pub const FILE_EXTENSION: &str = "oframe";

/// Current `.oframe` format version. Older versions still load.
pub const FILE_VERSION: u32 = 3;

/// Oldest readable format version: v1 stored integer ANSI slots and `-1` for
/// a transparent background; the loader converts both.
const MIN_FILE_VERSION: u32 = 1;

// ---------------------------------------------------------------------------
// Errors
// ---------------------------------------------------------------------------

/// All model failures. Colors/shapes report the offending values so agents
/// see their mistakes (CLI maps any `Err` to a non-zero exit).
#[derive(Debug)]
pub enum ModelError {
    /// `version` field was outside [`MIN_FILE_VERSION`]..=[`FILE_VERSION`].
    BadVersion(u32),
    /// `fg`/`bg` fail validation (bad slot, hex colour, unknown spelling).
    BadColor(String),
    /// `ch` holds more than one spacing character.
    BadChar(String),
    /// Zero grid dimension, empty layer list, or similar document problem.
    BadGrid(String),
    /// Path does not end in the `.oframe` extension.
    BadExtension(String),
    /// Zero-size widget, oversized export rect, or similar geometry problem.
    BadGeometry(String),
    /// Malformed JSON / wrong JSON types.
    Json(serde_json::Error),
    /// File I/O failure in [`load_file`] / [`save_file`].
    Io(std::io::Error),
}

impl fmt::Display for ModelError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::BadVersion(v) => write!(
                f,
                "unsupported .oframe version {v} (want {MIN_FILE_VERSION} or {FILE_VERSION})"
            ),
            Self::BadColor(msg) => write!(f, "bad color {msg}"),
            Self::BadChar(ch) => write!(f, "bad ch {ch:?} (want a single character)"),
            Self::BadGrid(msg) => write!(f, "bad grid: {msg}"),
            Self::BadExtension(path) => {
                write!(f, "not a .{FILE_EXTENSION} file: {path}")
            }
            Self::BadGeometry(msg) => write!(f, "bad geometry: {msg}"),
            Self::Json(e) => write!(f, "bad JSON: {e}"),
            Self::Io(e) => write!(f, "i/o error: {e}"),
        }
    }
}

impl std::error::Error for ModelError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Json(e) => Some(e),
            Self::Io(e) => Some(e),
            _ => None,
        }
    }
}

impl From<serde_json::Error> for ModelError {
    fn from(e: serde_json::Error) -> Self {
        Self::Json(e)
    }
}

impl From<std::io::Error> for ModelError {
    fn from(e: std::io::Error) -> Self {
        Self::Io(e)
    }
}

// ---------------------------------------------------------------------------
// Width helpers
// ---------------------------------------------------------------------------

/// Display width in terminal cells (`unicode-width`): 0 for empty or
/// zero-width strings, 2 for CJK and some Nerd glyphs, 1 otherwise
/// (including box drawing).
pub fn width_of(s: &str) -> usize {
    s.width()
}

/// True when `s` also occupies the continuation guard cell to its right.
pub fn is_wide(s: &str) -> bool {
    width_of(s) >= 2
}

/// True for the transparent spellings: empty (erased), space, NUL.
pub fn is_transparent_ch(s: &str) -> bool {
    s.is_empty() || s == " " || s == "\0"
}

/// A paint color: a live Omarchy theme variable (`"red"`, `"foreground"`,
/// `"accent"`, …), resolved against the current theme at render and export so
/// wireframes re-tint on theme switch. Lowercase `key` spellings only; unknown
/// names fall back to the theme foreground.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum PaintColor {
    Theme(String),
}

impl PaintColor {
    /// Live theme variable `name`.
    pub fn theme(name: impl Into<String>) -> Self {
        Self::Theme(name.into())
    }

    /// The theme variable name.
    pub fn name(&self) -> &str {
        let Self::Theme(name) = self;
        name
    }
}

// ---------------------------------------------------------------------------
// Cell
// ---------------------------------------------------------------------------

/// One painted cell.
///
/// `ch` holds a single grapheme: one `char`, a wide char, or a base char
/// plus one combining mark. Empty / `" "` / `"\0"` mean transparent (see
/// [`Cell::is_transparent`]). `bg` is `None` when transparent. `bold` /
/// `italic` are text attributes that ride along through compose, undo,
/// save/load and ANSI export.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Cell {
    pub ch: String,
    pub fg: PaintColor,
    pub bg: Option<PaintColor>,
    pub bold: bool,
    pub italic: bool,
}

impl Cell {
    /// Build an unstyled cell. Does not validate; boundary checks live in
    /// [`Cell::validate`], which load/save call.
    pub fn new(ch: impl Into<String>, fg: PaintColor, bg: Option<PaintColor>) -> Self {
        Self {
            ch: ch.into(),
            fg,
            bg,
            bold: false,
            italic: false,
        }
    }

    /// Build a cell with explicit text attributes.
    pub fn styled(
        ch: impl Into<String>,
        fg: PaintColor,
        bg: Option<PaintColor>,
        bold: bool,
        italic: bool,
    ) -> Self {
        Self {
            ch: ch.into(),
            fg,
            bg,
            bold,
            italic,
        }
    }

    /// The erased cell: transparent, no colors. Its fg is an empty name (no
    /// heap allocation); transparent cells are never rendered or saved.
    pub fn erased() -> Self {
        Self {
            ch: String::new(),
            fg: PaintColor::Theme(String::new()),
            bg: None,
            bold: false,
            italic: false,
        }
    }

    /// Transparent iff `ch` is empty, a space, or NUL. Space-filled and
    /// erased tails therefore export identically.
    pub fn is_transparent(&self) -> bool {
        is_transparent_ch(&self.ch)
    }

    /// Display width in terminal cells (0, 1 or 2 for well-formed cells).
    pub fn width(&self) -> usize {
        width_of(&self.ch)
    }

    /// Boundary check: colours are theme names and `ch` is at most one
    /// spacing character (a lone base char, a wide char, or base + one
    /// combining mark). Transparent and zero-width cells are valid and
    /// canonicalize away. Control characters are rejected: they would inject
    /// terminal escapes or break line-oriented exports.
    pub fn validate(&self) -> Result<(), ModelError> {
        validate_paint(&self.fg, "fg")?;
        if let Some(bg) = &self.bg {
            validate_paint(bg, "bg")?;
        }
        validate_cell_shape(&self.ch)
    }
}

impl Default for Cell {
    /// Defaults to [`Cell::erased`].
    fn default() -> Self {
        Self::erased()
    }
}

// ---------------------------------------------------------------------------
// Layer
// ---------------------------------------------------------------------------

/// Sparse layer: maps `(x, y)` grid coords to cells.
///
/// `set` stores values verbatim, including transparent deletion markers —
/// that is how eraser scratch expresses deletions. `get`/`has`/compose
/// treat markers as absent; [`Layer::apply`] turns them into removals;
/// load and save never store or write them.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Layer {
    cells: HashMap<(i32, i32), Cell>,
}

impl Layer {
    /// Empty layer.
    pub fn new() -> Self {
        Self::default()
    }

    /// Cell at `(x, y)`, or `None` when absent or transparent.
    pub fn get(&self, x: i32, y: i32) -> Option<Cell> {
        self.cells
            .get(&(x, y))
            .filter(|c| !c.is_transparent())
            .cloned()
    }

    /// Stored cell verbatim, including transparent deletion markers. Used
    /// by the renderer for eraser-ghost previews; never used for compose.
    pub fn get_raw(&self, x: i32, y: i32) -> Option<&Cell> {
        self.cells.get(&(x, y))
    }

    /// Store a cell verbatim, including transparent deletion markers.
    pub fn set(&mut self, x: i32, y: i32, c: Cell) {
        self.cells.insert((x, y), c);
    }

    /// Raw stored keys, including deletion-marker keys.
    pub fn keys(&self) -> impl Iterator<Item = (i32, i32)> + '_ {
        self.cells.keys().copied()
    }

    /// Raw stored entries, including deletion markers.
    pub fn entries(&self) -> impl Iterator<Item = ((i32, i32), Cell)> + '_ {
        self.cells.iter().map(|(k, v)| (*k, v.clone()))
    }

    /// Drop all entries, markers included.
    pub fn clear(&mut self) {
        self.cells.clear();
    }

    /// Number of raw stored entries, markers included.
    pub fn len(&self) -> usize {
        self.cells.len()
    }

    /// True when no entries at all are stored.
    pub fn is_empty(&self) -> bool {
        self.cells.is_empty()
    }

    /// Merge another layer's raw entries into this one (scratch builders,
    /// snap buffers). Markers overwrite content and vice versa.
    pub fn set_from(&mut self, other: &Layer) {
        for (k, v) in &other.cells {
            self.cells.insert(*k, v.clone());
        }
    }

    /// Paint one non-transparent cell, maintaining the wide-char invariant:
    /// a paint landing on a continuation guard clears the wide anchor to
    /// its left (no orphans), and a wide paint clears the cell it covers to
    /// its right (last-writer-wins). Transparent paints just remove the key
    /// and never touch neighbours.
    fn paint_one(&mut self, x: i32, y: i32, c: &Cell) {
        if c.is_transparent() {
            self.cells.remove(&(x, y));
            return;
        }
        // A coordinate at the i32 edge simply has no neighbour.
        if let Some(lx) = x.checked_sub(1) {
            if let Some(left) = self.cells.get(&(lx, y)) {
                if !left.is_transparent() && left.width() >= 2 {
                    self.cells.remove(&(lx, y));
                }
            }
        }
        self.cells.insert((x, y), c.clone());
        if c.width() >= 2 {
            if let Some(rx) = x.checked_add(1) {
                self.cells.remove(&(rx, y));
            }
        }
    }

    /// Commit semantics: fold `patch` into `self`, returning the inverse
    /// diff, or `None` when nothing changed so no undo entry is pushed.
    /// Transparent patch values delete keys; an identical repaint or an
    /// erasure over empty space contributes nothing. Neighbour clearing
    /// from wide chars is part of the fold and is captured in the diff.
    /// Patch entries are applied in `(y, x)` order for determinism.
    pub fn apply(&mut self, patch: &Layer) -> Option<Layer> {
        if patch.cells.is_empty() {
            return None;
        }
        // Snapshot every key the fold could touch: patch keys plus the
        // one-step neighbours a paint can clear.
        let mut affected: Vec<(i32, i32)> = Vec::with_capacity(patch.cells.len() * 2);
        for ((x, y), c) in &patch.cells {
            affected.push((*x, *y));
            if !c.is_transparent() {
                if let Some(lx) = x.checked_sub(1) {
                    affected.push((lx, *y));
                }
                if c.width() >= 2 {
                    if let Some(rx) = x.checked_add(1) {
                        affected.push((rx, *y));
                    }
                }
            }
        }
        affected.sort_unstable();
        affected.dedup();
        let before: Vec<Option<Cell>> = affected.iter().map(|(x, y)| self.get(*x, *y)).collect();

        let mut order: Vec<(i32, i32)> = patch.cells.keys().copied().collect();
        order.sort_unstable_by_key(|(x, y)| (*y, *x));
        for (x, y) in order {
            if let Some(c) = patch.cells.get(&(x, y)) {
                self.paint_one(x, y, c);
            }
        }

        let mut undo = Layer::new();
        for (&(x, y), old) in affected.iter().zip(before) {
            if self.get(x, y) != old {
                undo.cells.insert((x, y), old.unwrap_or_else(Cell::erased));
            }
        }
        if undo.cells.is_empty() {
            None
        } else {
            Some(undo)
        }
    }
}

// ---------------------------------------------------------------------------
// Rect
// ---------------------------------------------------------------------------

/// Cell bounding box: origin plus size. Used for selections, widget bounds
/// and exports.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub w: u32,
    pub h: u32,
}

impl Rect {
    /// Build from origin plus size.
    pub fn new(x: i32, y: i32, w: u32, h: u32) -> Self {
        Self { x, y, w, h }
    }

    /// Build from two inclusive corners in any order, normalized to the
    /// top-left origin: `from_points(2, 2, 2, 2)` is a 1×1 rect.
    pub fn from_points(x0: i32, y0: i32, x1: i32, y1: i32) -> Self {
        // i64 keeps opposite extremes (`i32::MIN`..`i32::MAX`) from
        // overflowing; saturate to `u32::MAX`.
        let w = (x0 as i64 - x1 as i64)
            .unsigned_abs()
            .saturating_add(1)
            .min(u32::MAX as u64) as u32;
        let h = (y0 as i64 - y1 as i64)
            .unsigned_abs()
            .saturating_add(1)
            .min(u32::MAX as u64) as u32;
        Self {
            x: x0.min(x1),
            y: y0.min(y1),
            w,
            h,
        }
    }

    /// Inclusive right edge (`x + w - 1`), or `x` for an empty rect. i64
    /// math saturates instead of overflowing.
    pub fn right(&self) -> i32 {
        if self.w == 0 {
            return self.x;
        }
        (self.x as i64 + self.w as i64 - 1).clamp(i32::MIN as i64, i32::MAX as i64) as i32
    }

    /// Inclusive bottom edge (`y + h - 1`), or `y` for an empty rect. i64
    /// math saturates instead of overflowing.
    pub fn bottom(&self) -> i32 {
        if self.h == 0 {
            return self.y;
        }
        (self.y as i64 + self.h as i64 - 1).clamp(i32::MIN as i64, i32::MAX as i64) as i32
    }

    /// True when `(x, y)` lies in `[x, x + w) × [y, y + h)`.
    pub fn contains(&self, x: i32, y: i32) -> bool {
        x >= self.x
            && y >= self.y
            && (x as i64) < self.x as i64 + self.w as i64
            && (y as i64) < self.y as i64 + self.h as i64
    }

    /// True when either dimension is zero.
    pub fn is_empty(&self) -> bool {
        self.w == 0 || self.h == 0
    }
}

// ---------------------------------------------------------------------------
// Selection
// ---------------------------------------------------------------------------

/// One selected entity. Entities are geometry references, not cell bags:
/// resolving them against the document yields exactly the cells they own.
/// A `Box`/`Word` covers every cell of its rect (border + interior text);
/// a `Line` is the whole detected polyline; a `Widget` rides on its stable
/// id and rect; `Cells` is loose raw art that belongs to no entity.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Ent {
    Box { layer: usize, rect: Rect },
    Word { layer: usize, rect: Rect },
    Line { layer: usize, cells: Vec<(i32, i32)> },
    Widget { id: u32, rect: Rect },
    Cells { layer: usize, cells: Vec<(i32, i32)> },
}

/// One layer-qualified loose cell.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct CellRef {
    pub layer: usize,
    pub pos: (i32, i32),
}

/// The live selection: the single source of truth for every selected
/// entity. Empty (`None`) or a uniform set of entities and loose cells.
#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub enum Sel {
    #[default]
    None,
    Set(Vec<Ent>),
}

impl Sel {
    pub fn is_empty(&self) -> bool {
        matches!(self, Sel::None) || self.len() == 0
    }

    /// Number of selected entities (a loose-cell run counts as one).
    pub fn len(&self) -> usize {
        self.ents().len()
    }

    /// Number of cells the selection resolves to.
    pub fn cell_count(&self) -> usize {
        self.ents().iter().map(Ent::cell_count).sum()
    }

    pub fn ents(&self) -> &[Ent] {
        match self {
            Sel::None => &[],
            Sel::Set(ents) => ents,
        }
    }

    pub fn single(&self) -> Option<&Ent> {
        match self {
            Sel::Set(ents) if ents.len() == 1 => ents.first(),
            _ => None,
        }
    }

    /// Geometry bbox; `None` when nothing is selected.
    pub fn bbox(&self) -> Option<Rect> {
        let mut b: Option<Rect> = None;
        for e in self.ents() {
            let r = e.rect()?;
            b = Some(match b {
                None => r,
                Some(p) => union_rect(&p, &r),
            });
        }
        b
    }

    pub fn contains(&self, cell: (i32, i32)) -> bool {
        self.ents().iter().any(|e| match e {
            Ent::Widget { rect, .. } | Ent::Box { rect, .. } | Ent::Word { rect, .. } => {
                rect.contains(cell.0, cell.1)
            }
            Ent::Line { cells, .. } | Ent::Cells { cells, .. } => cells.contains(&cell),
        })
    }
}

impl Ent {
    /// Cell count this entity contributes (widgets count their rect area).
    pub fn cell_count(&self) -> usize {
        match self {
            Ent::Box { rect, .. } | Ent::Word { rect, .. } | Ent::Widget { rect, .. } => {
                (rect.w as usize).saturating_mul(rect.h as usize)
            }
            Ent::Line { cells, .. } | Ent::Cells { cells, .. } => cells.len(),
        }
    }

    pub fn rect(&self) -> Option<Rect> {
        match self {
            Ent::Box { rect, .. } | Ent::Word { rect, .. } | Ent::Widget { rect, .. } => {
                Some(*rect)
            }
            Ent::Line { cells, .. } | Ent::Cells { cells, .. } => cells_bbox(cells),
        }
    }

    pub fn layer(&self) -> Option<usize> {
        match self {
            Ent::Box { layer, .. }
            | Ent::Word { layer, .. }
            | Ent::Line { layer, .. }
            | Ent::Cells { layer, .. } => Some(*layer),
            Ent::Widget { .. } => None,
        }
    }

    /// Translate the entity's geometry (widgets stay at the same index).
    pub fn translated(&self, dx: i32, dy: i32) -> Ent {
        let move_rect = |r: &Rect| {
            Rect::new(
                r.x.saturating_add(dx),
                r.y.saturating_add(dy),
                r.w,
                r.h,
            )
        };
        let move_cells = |cells: &[(i32, i32)]| -> Vec<(i32, i32)> {
            cells
                .iter()
                .map(|(x, y)| (x.saturating_add(dx), y.saturating_add(dy)))
                .collect()
        };
        match self {
            Ent::Box { layer, rect } => Ent::Box {
                layer: *layer,
                rect: move_rect(rect),
            },
            Ent::Word { layer, rect } => Ent::Word {
                layer: *layer,
                rect: move_rect(rect),
            },
            Ent::Line { layer, cells } => Ent::Line {
                layer: *layer,
                cells: move_cells(cells),
            },
            Ent::Widget { id, rect } => Ent::Widget {
                id: *id,
                rect: move_rect(rect),
            },
            Ent::Cells { layer, cells } => Ent::Cells {
                layer: *layer,
                cells: move_cells(cells),
            },
        }
    }
}

fn cells_bbox(cells: &[(i32, i32)]) -> Option<Rect> {
    let (&(x, y), rest) = cells.split_first()?;
    let (mut x0, mut y0, mut x1, mut y1) = (x, y, x, y);
    for &(cx, cy) in rest {
        x0 = x0.min(cx);
        y0 = y0.min(cy);
        x1 = x1.max(cx);
        y1 = y1.max(cy);
    }
    Some(Rect::from_points(x0, y0, x1, y1))
}

fn union_rect(a: &Rect, b: &Rect) -> Rect {
    let x0 = a.x.min(b.x);
    let y0 = a.y.min(b.y);
    let x1 = a.right().max(b.right());
    let y1 = a.bottom().max(b.bottom());
    Rect::from_points(x0, y0, x1, y1)
}

/// One widget property value. Kind state (checked, focused, value) is data,
/// not a style string; colours and labels stay strings. `List` holds string
/// items or records (objects), which is how table rows, menus and segment
/// bars are stored.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(untagged)]
pub enum PropValue {
    Bool(bool),
    Int(i64),
    Text(String),
    List(Vec<PropValue>),
    Record(BTreeMap<String, PropValue>),
}

impl PropValue {
    pub fn as_str(&self) -> Option<&str> {
        match self {
            Self::Text(s) => Some(s),
            _ => None,
        }
    }

    pub fn as_bool(&self) -> Option<bool> {
        match self {
            Self::Bool(b) => Some(*b),
            _ => None,
        }
    }

    pub fn as_int(&self) -> Option<i64> {
        match self {
            Self::Int(n) => Some(*n),
            _ => None,
        }
    }

    pub fn as_list(&self) -> Option<&[Self]> {
        match self {
            Self::List(items) => Some(items),
            _ => None,
        }
    }

    pub fn as_record(&self) -> Option<&BTreeMap<String, Self>> {
        match self {
            Self::Record(map) => Some(map),
            _ => None,
        }
    }
}

/// A live widget object. The model never stores its art in layers: renderers
/// draw it from `kind`, `rect` and `props` at compose time.
///
/// `layer` is a runtime index into [`Document::layers`], persisted by layer
/// name. `parent` groups a child under a container; a child always follows
/// its parent in [`Document::widgets`] (which is the z-order). `style_set`
/// names the widget style the object draws with (`omarchy` when unset); the
/// kind's own `style` prop is unrelated and controls its shape.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct WidgetInstance {
    pub id: u32,
    pub kind: String,
    pub layer: usize,
    pub rect: Rect,
    pub props: BTreeMap<String, PropValue>,
    pub roles: BTreeMap<String, String>,
    pub parent: Option<u32>,
    pub style_set: String,
}

impl WidgetInstance {
    pub fn new(
        id: u32,
        kind: impl Into<String>,
        layer: usize,
        rect: Rect,
        props: BTreeMap<String, PropValue>,
    ) -> Self {
        Self {
            id,
            kind: kind.into(),
            layer,
            rect,
            props,
            roles: BTreeMap::new(),
            parent: None,
            style_set: crate::widgets::BUILTIN_STYLE.to_string(),
        }
    }

    pub fn prop(&self, key: &str) -> Option<&PropValue> {
        self.props.get(key)
    }

    pub fn text(&self, key: &str) -> Option<&str> {
        self.prop(key).and_then(PropValue::as_str)
    }

    pub fn flag(&self, key: &str) -> Option<bool> {
        self.prop(key).and_then(PropValue::as_bool)
    }

    pub fn int(&self, key: &str) -> Option<i64> {
        self.prop(key).and_then(PropValue::as_int)
    }
}

/// A v1/v2 widget record as it appeared on disk: art lived in layer cells, so
/// migration needs the old kind/rect/label/style to find and delete its bake.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct LegacyWidget {
    pub kind: String,
    pub rect: Rect,
    pub label: String,
    pub style: String,
}

// ---------------------------------------------------------------------------
// Document
// ---------------------------------------------------------------------------

/// One named layer in the ordered stack (`layers[0]` is bottom).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NamedLayer {
    pub name: String,
    pub visible: bool,
    pub layer: Layer,
}

/// Ordered layer stack plus grid, widgets and preview hints.
///
/// `layers` is non-empty in normal operation. `active` is private and every
/// accessor clamps it; removal/reorder paths call [`Document::set_active`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Document {
    /// Wireframe name (schema `name`).
    pub name: String,
    /// Grid size `(w, h)`; the new-file default is 80×24.
    pub grid: (u32, u32),
    /// Layer stack, index 0 = bottom.
    pub layers: Vec<NamedLayer>,
    /// Index of the layer tools paint into (read with [`Document::active`]).
    /// Persisted as the schema's `activeLayer`, clamped on load.
    active: usize,
    /// Live widget objects in z-order (a child always follows its parent).
    pub widgets: Vec<WidgetInstance>,
    /// Full style definitions embedded in (and loaded from) this document,
    /// keyed by name. Non-built-in styles only; document truth beats the
    /// user library.
    pub styles: BTreeMap<String, Style>,
    /// Dark/light canvas-background hint (chrome only, never cells).
    pub preview_dark: bool,
    /// Last-active palette tab hint (default `"outlines"`).
    pub palette_tab: String,
}

impl Document {
    /// New `w`×`h` document with empty `Background`, `Frames` and `Text`
    /// layers (painting starts on Frames), dark preview and the `outlines`
    /// palette tab. Zero dimensions clamp to 1.
    pub fn new(name: impl Into<String>, w: u32, h: u32) -> Self {
        let layer = |name: &str| NamedLayer {
            name: name.to_string(),
            visible: true,
            layer: Layer::new(),
        };
        Self {
            name: name.into(),
            grid: (w.max(1), h.max(1)),
            layers: vec![layer("Background"), layer("Frames"), layer("Text")],
            active: 1,
            widgets: Vec::new(),
            styles: BTreeMap::new(),
            preview_dark: true,
            palette_tab: "outlines".to_string(),
        }
    }

    /// Active paint-target layer index, clamped to the stack so it is always
    /// a valid `layers` index whenever the stack is non-empty.
    pub fn active(&self) -> usize {
        self.active.min(self.layers.len().saturating_sub(1))
    }

    /// The layer tools paint into. Never panics: an empty stack (only
    /// reachable by mutating the public `layers` field directly) yields an
    /// empty placeholder layer.
    pub fn active_layer(&self) -> &Layer {
        static EMPTY: std::sync::OnceLock<Layer> = std::sync::OnceLock::new();
        self.layers
            .get(self.active())
            .map(|nl| &nl.layer)
            .unwrap_or_else(|| EMPTY.get_or_init(Layer::new))
    }

    /// Mutable form of [`Document::active_layer`]. Self-heals an emptied
    /// stack with one layer instead of panicking.
    pub fn active_layer_mut(&mut self) -> &mut Layer {
        if self.layers.is_empty() {
            self.layers.push(NamedLayer {
                name: "Layer 1".to_string(),
                visible: true,
                layer: Layer::new(),
            });
            self.active = 0;
        }
        let idx = self.active();
        &mut self.layers[idx].layer
    }

    /// `None` instead of panicking when `layers` is empty or `active` is
    /// out of range.
    pub fn try_active_layer(&self) -> Option<&Layer> {
        self.layers.get(self.active()).map(|nl| &nl.layer)
    }

    /// Mutable form of [`Document::try_active_layer`].
    pub fn try_active_layer_mut(&mut self) -> Option<&mut Layer> {
        let idx = self.active();
        self.layers.get_mut(idx).map(|nl| &mut nl.layer)
    }

    /// Select the active layer, clamping `idx` to the stack. Returns whether
    /// `idx` was already in range (an out-of-range value lands on the top).
    pub fn set_active(&mut self, idx: usize) -> bool {
        let top = self.layers.len().saturating_sub(1);
        self.active = idx.min(top);
        self.active == idx
    }

    /// Topmost visible non-transparent cell in the committed stack.
    fn committed(&self, x: i32, y: i32) -> Option<Cell> {
        for nl in self.layers.iter().rev() {
            if !nl.visible {
                continue;
            }
            if let Some(c) = nl.layer.get(x, y) {
                return Some(c);
            }
        }
        None
    }

    /// Topmost visible cell including a derived widget overlay per layer.
    /// The overlay sits UNDER that layer's stored cells and ABOVE the layer
    /// beneath, so hand paint always wins over a widget.
    pub fn committed_with(&self, overlays: &[Layer], x: i32, y: i32) -> Option<Cell> {
        for (idx, nl) in self.layers.iter().enumerate().rev() {
            if !nl.visible {
                continue;
            }
            if let Some(c) = nl.layer.get(x, y) {
                return Some(c);
            }
            if let Some(c) = overlays.get(idx).and_then(|l| l.get(x, y)) {
                return Some(c);
            }
        }
        None
    }

    /// Topmost visible non-transparent cell at `(x, y)`, with `scratch`
    /// rendering above the top layer.
    pub fn compose(&self, scratch: &Layer, x: i32, y: i32) -> Option<Cell> {
        if let Some(c) = scratch.get(x, y) {
            return Some(c);
        }
        self.committed(x, y)
    }

    /// [`Document::compose`] with the derived widget overlays included.
    pub fn compose_with(
        &self,
        overlays: &[Layer],
        scratch: &Layer,
        x: i32,
        y: i32,
    ) -> Option<Cell> {
        if let Some(c) = scratch.get(x, y) {
            return Some(c);
        }
        self.committed_with(overlays, x, y)
    }

    /// Committed cell without scratch: what exporters and the eyedropper
    /// read when no gesture is in flight.
    pub fn cell(&self, x: i32, y: i32) -> Option<Cell> {
        self.committed(x, y)
    }

    /// [`Document::cell`] with the derived widget overlays included.
    pub fn cell_with(&self, overlays: &[Layer], x: i32, y: i32) -> Option<Cell> {
        self.committed_with(overlays, x, y)
    }

    /// True when `(x, y)` is the continuation guard of a wide char anchored
    /// at `(x - 1, y)` in the committed view.
    pub fn is_continuation(&self, x: i32, y: i32) -> bool {
        x.checked_sub(1)
            .is_some_and(|px| matches!(self.committed(px, y), Some(c) if c.width() >= 2))
    }

    /// Overlay-aware form of [`Document::is_continuation`].
    pub fn is_continuation_with(&self, overlays: &[Layer], x: i32, y: i32) -> bool {
        x.checked_sub(1).is_some_and(|px| {
            matches!(self.committed_with(overlays, px, y), Some(c) if c.width() >= 2)
        })
    }

    /// Widget with stable id `id`.
    pub fn widget(&self, id: u32) -> Option<&WidgetInstance> {
        self.widgets.iter().find(|w| w.id == id)
    }

    pub fn widget_mut(&mut self, id: u32) -> Option<&mut WidgetInstance> {
        self.widgets.iter_mut().find(|w| w.id == id)
    }

    /// Next unused widget id (first free positive integer).
    pub fn next_widget_id(&self) -> u32 {
        let mut id = 1u32;
        while self.widgets.iter().any(|w| w.id == id) {
            match id.checked_add(1) {
                Some(next) => id = next,
                None => break,
            }
        }
        id
    }

    /// Parent chain length (0 for a root widget).
    pub fn widget_depth(&self, id: u32) -> usize {
        let mut depth = 0;
        let mut cur = self.widget(id).and_then(|w| w.parent);
        while let Some(pid) = cur {
            depth += 1;
            if depth > self.widgets.len() {
                break;
            }
            cur = self.widget(pid).and_then(|w| w.parent);
        }
        depth
    }

    /// True when `ancestor` is `id` or one of its ancestors.
    fn is_ancestor_of(&self, ancestor: u32, id: u32) -> bool {
        if ancestor == id {
            return true;
        }
        let mut cur = self.widget(id).and_then(|w| w.parent);
        let mut guard = 0;
        while let Some(pid) = cur {
            if pid == ancestor {
                return true;
            }
            guard += 1;
            if guard > self.widgets.len() {
                break;
            }
            cur = self.widget(pid).and_then(|w| w.parent);
        }
        false
    }

    /// Every descendant of `id` (children, grandchildren, …) in z-order.
    pub fn widget_descendants(&self, id: u32) -> Vec<u32> {
        self.widgets
            .iter()
            .filter(|w| self.is_ancestor_of(id, w.id) && w.id != id)
            .map(|w| w.id)
            .collect()
    }

    /// `id` plus every descendant, in z-order.
    pub fn widget_family(&self, id: u32) -> Vec<u32> {
        self.widgets
            .iter()
            .filter(|w| self.is_ancestor_of(id, w.id))
            .map(|w| w.id)
            .collect()
    }

    /// Move the cursor `|dir|` cells, jumping over continuation guards in
    /// either direction. `dir` is a signed step count, so multi-cell jumps
    /// land beside a wide char rather than on its guard. The result is
    /// clamped to `>= 0`; the TUI clamps the upper end to its viewport.
    pub fn cursor_step_x(&self, x: i32, y: i32, dir: i32) -> i32 {
        if dir == 0 {
            return x.max(0);
        }
        let step = dir.signum() as i64;
        let mut nx = x as i64;
        for _ in 0..dir.unsigned_abs() {
            nx += step;
            if self.is_continuation(nx.clamp(i32::MIN as i64, i32::MAX as i64) as i32, y) {
                nx += step;
            }
        }
        nx.clamp(0, i32::MAX as i64) as i32
    }
}

// ---------------------------------------------------------------------------
// History (diff-stack undo)
// ---------------------------------------------------------------------------

/// One undo entry: the inverse patch for a single layer, the selection
/// captured before the gesture, and optional whole-list snapshots for
/// gestures that change widgets or the layer stack. Keeping them in one
/// struct means the cell diff, the selection and the snapshots can never
/// desync.
#[derive(Clone, Debug)]
pub struct HistoryEntry {
    /// Inverse patches, one per touched layer: `apply` each to undo. A
    /// multi-layer gesture (a move spanning layers) is still one entry.
    pub diffs: Vec<(usize, Layer)>,
    /// Selection captured before the gesture (restored on undo).
    pub selection: Sel,
    /// Widget list before the gesture (`None` = untouched by it).
    pub widgets_before: Option<Vec<WidgetInstance>>,
    /// Layer stack and active index before the gesture (`None` = untouched).
    /// Structural ops swap the whole vec, so each is one entry.
    pub layers_before: Option<(Vec<NamedLayer>, usize)>,
    /// Embedded style map before the change (`None` = untouched).
    pub styles_before: Option<BTreeMap<String, Style>>,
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

    /// Like [`History::commit_layer`], but additionally snapshots the
    /// widget list when the gesture changed it (`widgets_before`).
    pub fn commit_full(
        &mut self,
        doc: &mut Document,
        layer_idx: usize,
        patch: &Layer,
        selection: Sel,
        widgets_before: Option<Vec<WidgetInstance>>,
    ) -> bool {
        self.commit_multi(
            doc,
            &[(layer_idx, patch.clone())],
            selection,
            widgets_before,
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
        widgets_before: Option<Vec<WidgetInstance>>,
    ) -> bool {
        self.redo.clear();
        let mut diffs = Vec::new();
        for (layer_idx, patch) in patches {
            let Some(layer) = doc.layers.get_mut(*layer_idx) else {
                continue;
            };
            if let Some(diff) = layer.layer.apply(patch) {
                diffs.push((*layer_idx, diff));
            }
        }
        // No cell change but a widget change still needs an entry (e.g. a
        // stamp whose cells matched, or a pure relabel).
        if diffs.is_empty() && widgets_before.is_none() {
            return false;
        }
        self.push_undo(HistoryEntry {
            diffs,
            selection,
            widgets_before,
            layers_before: None,
            styles_before: None,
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

    /// [`History::commit_structure`] that also snapshots the widget list,
    /// for stack edits that remap or drop widget layers.
    pub fn commit_structure_full(
        &mut self,
        doc: &mut Document,
        layers_before: Vec<NamedLayer>,
        active_before: usize,
        selection: Sel,
        widgets_before: Option<Vec<WidgetInstance>>,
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
            widgets_before,
            layers_before: Some((layers_before, active_before)),
            styles_before: None,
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
            widgets_before: None,
            layers_before: None,
            styles_before: Some(before),
        });
        self.redo.clear();
        true
    }

    fn push_undo(&mut self, entry: HistoryEntry) {
        self.undo.push(entry);
        if self.undo.len() > MAX_UNDO {
            self.undo.drain(..self.undo.len() - MAX_UNDO);
        }
        self.generation = self.generation.wrapping_add(1);
    }

    /// Undo the newest entry. Returns false when the stack is empty or the
    /// entry's layer is gone (the entry is kept).
    pub fn undo(&mut self, doc: &mut Document) -> bool {
        self.step(doc, true)
    }

    /// Redo the newest undone entry. Returns false when the stack is empty
    /// or the entry's layer is gone (the entry is kept).
    pub fn redo(&mut self, doc: &mut Document) -> bool {
        self.step(doc, false)
    }

    /// Move the newest entry between the stacks, applying its inverse diff
    /// and swapping any snapshotted widget/layer lists. `from_undo` picks
    /// the direction.
    fn step(&mut self, doc: &mut Document, from_undo: bool) -> bool {
        let (from, to) = if from_undo {
            (&mut self.undo, &mut self.redo)
        } else {
            (&mut self.redo, &mut self.undo)
        };
        let Some(entry) = from.pop() else {
            return false;
        };
        if entry.diffs.iter().any(|(idx, _)| *idx >= doc.layers.len()) {
            from.push(entry);
            return false;
        }
        let mut inverse = Vec::with_capacity(entry.diffs.len());
        for (layer_idx, diff) in &entry.diffs {
            let back = doc.layers[*layer_idx]
                .layer
                .apply(diff)
                .unwrap_or_default();
            inverse.push((*layer_idx, back));
        }
        let layers_swap = entry.layers_before.map(|(layers, active)| {
            let cur_layers = std::mem::replace(&mut doc.layers, layers);
            let cur_active = std::mem::replace(
                &mut doc.active,
                active.min(doc.layers.len().saturating_sub(1)),
            );
            (cur_layers, cur_active)
        });
        let widgets_swap = entry
            .widgets_before
            .map(|before| std::mem::replace(&mut doc.widgets, before));
        let styles_swap = entry
            .styles_before
            .map(|before| std::mem::replace(&mut doc.styles, before));
        to.push(HistoryEntry {
            diffs: inverse,
            selection: self.selection.clone(),
            widgets_before: widgets_swap,
            layers_before: layers_swap,
            styles_before: styles_swap,
        });
        if to.len() > MAX_UNDO {
            to.drain(..to.len() - MAX_UNDO);
        }
        self.selection = entry.selection;
        self.generation = self.generation.wrapping_add(1);
        true
    }

    /// Changes whenever committed content, the widget list or the layer stack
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

// ---------------------------------------------------------------------------
// File format (.oframe read/write)
// ---------------------------------------------------------------------------

/// Wire color. `Int` is the legacy v1 ANSI slot (converted to its theme name
/// on load); `Name` is a theme variable. Hex is not a colour here: it is
/// rejected with a loud error.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(untagged)]
enum FileColor {
    Int(i8),
    Name(String),
}

/// Wire cell: schema `{x, y, ch, fg, bg}` plus optional text attributes.
/// `bold`/`italic` default false and are omitted on save when off. `fg`/`bg`
/// are theme variable names; `bg` is `null` for transparent. Legacy v1
/// integer slots are converted on load. Bad values become
/// [`ModelError::BadColor`], never a silent clamp.
#[derive(Debug, Serialize, Deserialize)]
struct FileCell {
    x: i32,
    y: i32,
    ch: String,
    fg: FileColor,
    bg: Option<FileColor>,
    #[serde(default, skip_serializing_if = "is_false")]
    bold: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    italic: bool,
}

/// Serde helper: omit `false` attribute flags on save.
fn is_false(b: &bool) -> bool {
    !b
}

#[derive(Debug, Serialize, Deserialize)]
struct FileLayer {
    name: String,
    visible: bool,
    cells: Vec<FileCell>,
}

#[derive(Debug, Serialize, Deserialize)]
struct FileWidget {
    id: u32,
    kind: String,
    layer: String,
    x: i32,
    y: i32,
    w: u32,
    h: u32,
    #[serde(default)]
    props: BTreeMap<String, PropValue>,
    #[serde(default)]
    roles: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    parent: Option<u32>,
    /// Widget style name; omitted when the built-in `omarchy` style.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    style_set: Option<String>,
}

/// v1/v2 widget record: art lived in layer cells; `label`/`style` were the
/// parametric source. Read-only legacy shape.
#[derive(Debug, Serialize, Deserialize)]
struct LegacyFileWidget {
    kind: String,
    x: i32,
    y: i32,
    w: u32,
    h: u32,
    #[serde(default)]
    label: String,
    #[serde(default)]
    style: String,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(untagged)]
enum FileWidgetWire {
    V3(FileWidget),
    Legacy(LegacyFileWidget),
}

#[derive(Debug, Serialize, Deserialize)]
struct FileGrid {
    w: u32,
    h: u32,
}

fn default_preview_dark() -> bool {
    true
}

fn default_palette_tab() -> String {
    "outlines".to_string()
}

#[derive(Debug, Serialize, Deserialize)]
struct FilePreview {
    #[serde(default = "default_preview_dark")]
    dark: bool,
}

impl Default for FilePreview {
    fn default() -> Self {
        Self { dark: true }
    }
}

/// Shadow of the on-disk schema. Field order matches `schema.json`
/// (`version, name, grid, layers, widgets, preview, paletteTab,
/// activeLayer`) so saves are deterministic. Unknown keys are ignored on
/// load.
#[derive(Debug, Serialize, Deserialize)]
struct FileDoc {
    version: u32,
    name: String,
    grid: FileGrid,
    layers: Vec<FileLayer>,
    #[serde(default)]
    widgets: Vec<FileWidgetWire>,
    /// Embedded style definitions for non-built-in styles the document uses.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    styles: BTreeMap<String, StyleDef>,
    #[serde(default)]
    preview: FilePreview,
    #[serde(default = "default_palette_tab", rename = "paletteTab")]
    palette_tab: String,
    /// Paint-target layer; absent in older files (defaults to top).
    #[serde(default, rename = "activeLayer")]
    active_layer: Option<usize>,
}

/// The single cell-shape validator used by [`Cell::validate`] and by both
/// file directions.
///
/// Accepts transparent spellings (which canonicalize away), one spacing
/// character (width 0–2; zero-width marks are tolerated here and dropped
/// by the loader), or a base char plus one combining mark. Control
/// characters are rejected so neither the loader nor direct construction
/// can smuggle terminal escapes into cells.
pub fn validate_cell_shape(ch: &str) -> Result<(), ModelError> {
    if is_transparent_ch(ch) {
        return Ok(());
    }
    if ch.chars().any(|c| c.is_control()) {
        return Err(ModelError::BadChar(ch.to_string()));
    }
    let nchars = ch.chars().count();
    if nchars > 2 || (nchars == 2 && width_of(ch) > 1) {
        return Err(ModelError::BadChar(ch.to_string()));
    }
    Ok(())
}

/// Sanitize a document name for load/save/export: newlines and other
/// control characters would break line-oriented formats, and backticks
/// would break out of the ```` ```text ```` fence in [`export_md`].
/// Maps `\n`/`\r` to spaces, `` ` `` to `'`, drops other control
/// characters. Idempotent.
pub fn sanitize_doc_name(name: &str) -> String {
    let mut out = String::with_capacity(name.len());
    for c in name.chars() {
        if c == '`' {
            out.push('\'');
        } else if c == '\n' || c == '\r' {
            out.push(' ');
        } else if c.is_control() {
            continue;
        } else {
            out.push(c);
        }
    }
    out
}

/// A theme variable name: lowercase `key` spelling (`[a-z][a-z0-9_]*`,
/// e.g. `"red"`, `"background"`, `"accent"`). Unknown names resolve to the
/// theme foreground at render (never a crash — custom themes add keys).
pub fn is_theme_name(s: &str) -> bool {
    let mut chars = s.chars();
    match chars.next() {
        Some(c) if c.is_ascii_lowercase() => {}
        _ => return false,
    }
    chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
}

/// A stored colour must be a theme variable name.
fn validate_paint(p: &PaintColor, which: &str) -> Result<(), ModelError> {
    if is_theme_name(p.name()) {
        Ok(())
    } else {
        Err(ModelError::BadColor(format!(
            "{which} {:?} is not a theme name",
            p.name()
        )))
    }
}

/// True for the hex spellings the old format accepted: `#rrggbb` and a bare
/// six-hex-digit token.
fn looks_like_hex(s: &str) -> bool {
    let hex = s.strip_prefix('#').unwrap_or(s);
    s.starts_with('#') || (hex.len() == 6 && hex.chars().all(|c| c.is_ascii_hexdigit()))
}

/// Parse one wire color as `which` (`"fg"` / `"bg"`) for error messages: a
/// legacy v1 slot (converted to its theme name) or a theme variable. Hex is
/// rejected because theme colours resolve live and a fixed value would drift.
fn file_color_to_paint(
    fc: &FileColor,
    which: &str,
    x: i32,
    y: i32,
) -> Result<PaintColor, ModelError> {
    match fc {
        FileColor::Int(slot) if (0..=15).contains(slot) => {
            crate::theme::name_for_slot(*slot as u8)
                .map(PaintColor::theme)
                .ok_or_else(|| {
                    ModelError::BadColor(format!(
                        "{which} of cell ({x}, {y}): slot {slot} has no theme name"
                    ))
                })
        }
        FileColor::Int(slot) => Err(ModelError::BadColor(format!(
            "{which} of cell ({x}, {y}): slot {slot} is not 0-15"
        ))),
        FileColor::Name(s) if looks_like_hex(s) => Err(ModelError::BadColor(format!(
            "{which} of cell ({x}, {y}): hex colour {s:?} is not supported — theme \
             colours resolve against the live theme, so there is no faithful fixed \
             value; use a theme name like \"red\""
        ))),
        FileColor::Name(s) => {
            let lower = s.to_ascii_lowercase();
            if is_theme_name(&lower) {
                Ok(PaintColor::theme(lower))
            } else {
                Err(ModelError::BadColor(format!(
                    "{which} of cell ({x}, {y}): {s:?} is not a theme name"
                )))
            }
        }
    }
}

fn file_fg_to_paint(fc: &FileColor, x: i32, y: i32) -> Result<PaintColor, ModelError> {
    file_color_to_paint(fc, "fg", x, y)
}

fn file_bg_to_paint(
    fc: &Option<FileColor>,
    x: i32,
    y: i32,
) -> Result<Option<PaintColor>, ModelError> {
    match fc {
        None => Ok(None),
        // `-1` is the legacy v1 transparent spelling.
        Some(FileColor::Int(-1)) => Ok(None),
        Some(c) => file_color_to_paint(c, "bg", x, y).map(Some),
    }
}

fn paint_to_file(c: &PaintColor) -> FileColor {
    FileColor::Name(c.name().to_string())
}

fn paint_bg_to_file(bg: &Option<PaintColor>) -> Option<FileColor> {
    bg.as_ref().map(paint_to_file)
}

fn file_cell_to_validated(fc: &FileCell) -> Result<Option<Cell>, ModelError> {
    let fg = file_fg_to_paint(&fc.fg, fc.x, fc.y)?;
    let bg = file_bg_to_paint(&fc.bg, fc.x, fc.y)?;
    validate_cell_shape(&fc.ch)?;
    // Transparent and zero-width entries compose identically to absent, so
    // the sparse layer simply omits them.
    if is_transparent_ch(&fc.ch) || width_of(&fc.ch) == 0 {
        return Ok(None);
    }
    Ok(Some(Cell {
        ch: fc.ch.clone(),
        fg,
        bg,
        bold: fc.bold,
        italic: fc.italic,
    }))
}

fn file_doc_to_document(fd: FileDoc) -> Result<Document, ModelError> {
    if !(MIN_FILE_VERSION..=FILE_VERSION).contains(&fd.version) {
        return Err(ModelError::BadVersion(fd.version));
    }
    if fd.grid.w == 0 || fd.grid.h == 0 {
        return Err(ModelError::BadGrid(format!(
            "grid {}x{} (want >= 1x1)",
            fd.grid.w, fd.grid.h
        )));
    }
    if fd.layers.is_empty() {
        return Err(ModelError::BadGrid("at least one layer is required".to_string()));
    }
    let mut layers = Vec::with_capacity(fd.layers.len());
    for fl in &fd.layers {
        // File order is significant: duplicate (x, y) = last wins, and
        // overlapping wide anchors resolve the same way.
        let mut layer = Layer::new();
        for fc in &fl.cells {
            if let Some(cell) = file_cell_to_validated(fc)? {
                layer.paint_one(fc.x, fc.y, &cell);
            }
        }
        layers.push(NamedLayer {
            name: fl.name.clone(),
            visible: fl.visible,
            layer,
        });
    }
    // Paint-target layer: stored when present, else the top layer (older
    // files predate the field). Out-of-range values clamp to the top.
    let top = layers.len().saturating_sub(1);
    let active = fd.active_layer.map(|a| a.min(top)).unwrap_or(top);
    let mut widgets: Vec<WidgetInstance> = Vec::new();
    let mut legacy: Vec<LegacyWidget> = Vec::new();
    for fw in &fd.widgets {
        match fw {
            FileWidgetWire::V3(w) => {
                let w = file_widget_to_instance(w, &layers, &widgets)?;
                widgets.push(w);
            }
            FileWidgetWire::Legacy(w) => {
                validate_widget_rect(&w.kind, w.w, w.h)?;
                legacy.push(LegacyWidget {
                    kind: w.kind.clone(),
                    rect: Rect::new(w.x, w.y, w.w, w.h),
                    label: w.label.clone(),
                    style: w.style.clone(),
                });
            }
        }
    }
    if !legacy.is_empty() {
        let first = widgets.iter().map(|w| w.id).max().unwrap_or(0).saturating_add(1);
        widgets.extend(crate::widgets::migrate_legacy(
            &mut layers, active, &legacy, first,
        ));
    }
    let mut styles = BTreeMap::new();
    let builtin = crate::widgets::builtin_omarchy();
    for (name, def) in &fd.styles {
        let name = name.trim();
        if name.is_empty() || name == crate::widgets::BUILTIN_STYLE {
            continue;
        }
        styles.insert(name.to_string(), def.resolve_on(&builtin, name));
    }
    Ok(Document {
        name: sanitize_doc_name(&fd.name),
        grid: (fd.grid.w, fd.grid.h),
        layers,
        active,
        widgets,
        styles,
        preview_dark: fd.preview.dark,
        palette_tab: fd.palette_tab,
    })
}

fn validate_widget_rect(kind: &str, w: u32, h: u32) -> Result<(), ModelError> {
    if w == 0 || h == 0 {
        return Err(ModelError::BadGeometry(format!(
            "widget {kind:?} is {w}x{h} (want >= 1x1)"
        )));
    }
    Ok(())
}

/// Validate one v3 widget against the layer stack and the widgets already
/// read (parents must come first, ids must be unique).
fn file_widget_to_instance(
    fw: &FileWidget,
    layers: &[NamedLayer],
    seen: &[WidgetInstance],
) -> Result<WidgetInstance, ModelError> {
    validate_widget_rect(&fw.kind, fw.w, fw.h)?;
    let layer = layers
        .iter()
        .position(|l| l.name == fw.layer)
        .ok_or_else(|| {
            ModelError::BadGrid(format!(
                "widget {:?} refers to missing layer {:?}",
                fw.kind, fw.layer
            ))
        })?;
    if seen.iter().any(|w| w.id == fw.id) {
        return Err(ModelError::BadGeometry(format!(
            "duplicate widget id {}",
            fw.id
        )));
    }
    if let Some(parent) = fw.parent {
        if !seen.iter().any(|w| w.id == parent) {
            return Err(ModelError::BadGeometry(format!(
                "widget {} has parent {parent}, which does not precede it",
                fw.id
            )));
        }
    }
    let mut props = fw.props.clone();
    let kind = crate::widgets::canonicalize(&fw.kind, &mut props);
    crate::widgets::normalize_props(&kind, &mut props);
    for key in ["fg", "bg"] {
        if let Some(name) = props.get(key).and_then(PropValue::as_str) {
            if !is_theme_name(name) {
                return Err(ModelError::BadColor(format!(
                    "widget {} {key} {name:?} is not a theme name",
                    fw.id
                )));
            }
        }
    }
    Ok(WidgetInstance {
        id: fw.id,
        kind,
        layer,
        rect: Rect::new(fw.x, fw.y, fw.w, fw.h),
        props,
        roles: fw.roles.clone(),
        parent: fw.parent,
        style_set: normalize_style_name(fw.style_set.as_deref().unwrap_or("")),
    })
}

/// `omarchy` (or absence) is the built-in style; other names are kept as
/// written so a document can name a style it embeds or will load later.
fn normalize_style_name(raw: &str) -> String {
    let raw = raw.trim();
    if raw.is_empty() || raw == crate::widgets::BUILTIN_STYLE {
        crate::widgets::BUILTIN_STYLE.to_string()
    } else {
        raw.to_string()
    }
}

fn document_to_file_doc(doc: &Document) -> Result<FileDoc, ModelError> {
    if doc.layers.is_empty() {
        return Err(ModelError::BadGrid("at least one layer is required".to_string()));
    }
    if doc.grid.0 == 0 || doc.grid.1 == 0 {
        return Err(ModelError::BadGrid(format!(
            "grid {}x{} (want >= 1x1)",
            doc.grid.0, doc.grid.1
        )));
    }
    let mut layers = Vec::with_capacity(doc.layers.len());
    for nl in &doc.layers {
        let mut cells: Vec<((i32, i32), &Cell)> = nl
            .layer
            .cells
            .iter()
            .filter(|(_, c)| !c.is_transparent() && c.width() != 0)
            .map(|(k, c)| (*k, c))
            .collect();
        cells.sort_unstable_by_key(|((x, y), _)| (*y, *x));
        let mut out = Vec::with_capacity(cells.len());
        for ((x, y), c) in cells {
            c.validate()?;
            out.push(FileCell {
                x,
                y,
                ch: c.ch.clone(),
                fg: paint_to_file(&c.fg),
                bg: paint_bg_to_file(&c.bg),
                bold: c.bold,
                italic: c.italic,
            });
        }
        layers.push(FileLayer {
            name: nl.name.clone(),
            visible: nl.visible,
            cells: out,
        });
    }
    let mut widgets = Vec::with_capacity(doc.widgets.len());
    for w in &doc.widgets {
        validate_widget_rect(&w.kind, w.rect.w, w.rect.h)?;
        let layer = doc
            .layers
            .get(w.layer)
            .map(|l| l.name.clone())
            .ok_or_else(|| {
                ModelError::BadGeometry(format!(
                    "widget {} is on layer index {}, which has no layer",
                    w.id, w.layer
                ))
            })?;
        for key in ["fg", "bg"] {
            if let Some(name) = w.text(key) {
                if !is_theme_name(name) {
                    return Err(ModelError::BadColor(format!(
                        "widget {} {key} {name:?} is not a theme name",
                        w.id
                    )));
                }
            }
        }
        widgets.push(FileWidgetWire::V3(FileWidget {
            id: w.id,
            kind: w.kind.clone(),
            layer,
            x: w.rect.x,
            y: w.rect.y,
            w: w.rect.w,
            h: w.rect.h,
            props: w.props.clone(),
            roles: w.roles.clone(),
            parent: w.parent,
            style_set: (w.style_set != crate::widgets::BUILTIN_STYLE)
                .then(|| w.style_set.clone()),
        }));
    }
    // Embed every non-built-in style any instance uses, so the document
    // renders the same on a machine without the user's style library.
    let mut used = std::collections::BTreeSet::new();
    for w in &doc.widgets {
        if w.style_set != crate::widgets::BUILTIN_STYLE {
            used.insert(w.style_set.as_str());
        }
    }
    let mut styles = BTreeMap::new();
    for name in used {
        if let Some(style) = doc.styles.get(name) {
            styles.insert(name.to_string(), StyleDef::from_style(style));
        }
    }
    Ok(FileDoc {
        version: FILE_VERSION,
        name: sanitize_doc_name(&doc.name),
        grid: FileGrid {
            w: doc.grid.0,
            h: doc.grid.1,
        },
        layers,
        widgets,
        styles,
        preview: FilePreview {
            dark: doc.preview_dark,
        },
        palette_tab: doc.palette_tab.clone(),
        active_layer: Some(doc.active()),
    })
}

/// Parse `.oframe` text into a [`Document`]. Unknown keys are ignored and
/// out-of-grid coordinates are preserved; bad versions, colors, cell shapes,
/// layers and grids are loud errors.
pub fn load_json(s: &str) -> Result<Document, ModelError> {
    let fd: FileDoc = serde_json::from_str(s)?;
    file_doc_to_document(fd)
}

/// Serialize a [`Document`] to canonical pretty `.oframe` text
/// (deterministic: schema field order, cells sorted by `(y, x)`).
pub fn save_json(doc: &Document) -> Result<String, ModelError> {
    let fd = document_to_file_doc(doc)?;
    Ok(serde_json::to_string_pretty(&fd)?)
}

/// Load a `.oframe` file from disk; any other extension is rejected before
/// reading.
pub fn load_file(path: impl AsRef<Path>) -> Result<Document, ModelError> {
    let path = path.as_ref();
    let is_oframe = path
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case(FILE_EXTENSION));
    if !is_oframe {
        return Err(ModelError::BadExtension(path.display().to_string()));
    }
    load_json(&std::fs::read_to_string(path)?)
}

/// Save a [`Document`] to disk as `.oframe`.
pub fn save_file(doc: &Document, path: impl AsRef<Path>) -> Result<(), ModelError> {
    std::fs::write(path, save_json(doc)?)?;
    Ok(())
}

// ---------------------------------------------------------------------------
// Export (character view of compose)
// ---------------------------------------------------------------------------

/// Hard cap on the cells a single export may walk (`width * height`).
///
/// Far above any real wireframe, but small enough that far-apart cells or an
/// absurd `--selection` cannot loop for hours or exhaust memory. The in-app
/// exporters clamp to it (their callers only handle `String`); the CLI checks
/// it up front with [`ensure_export_area`] and fails loudly instead.
pub const EXPORT_MAX_CELLS: u64 = 4_000_000;

/// Exclusive loop extent of an export rect, clipped to the i32 limit.
fn rect_extent(x0: i32, y0: i32, w: u32, h: u32) -> (i64, i64) {
    let x_end = (x0 as i64 + w as i64).min(i32::MAX as i64).max(x0 as i64);
    let y_end = (y0 as i64 + h as i64).min(i32::MAX as i64).max(y0 as i64);
    (x_end - x0 as i64, y_end - y0 as i64)
}

/// Exclusive loop extent clamped to [`EXPORT_MAX_CELLS`].
fn export_extent(x0: i32, y0: i32, w: u32, h: u32) -> (i32, i32) {
    let (mut cols, mut rows) = rect_extent(x0, y0, w, h);
    let cap = EXPORT_MAX_CELLS as i64;
    if cols.saturating_mul(rows) > cap {
        cols = cols.min(cap);
        rows = cap / cols;
    }
    ((x0 as i64 + cols) as i32, (y0 as i64 + rows) as i32)
}

/// Loud area check for the CLI: `Err` when `rect` needs more than
/// [`EXPORT_MAX_CELLS`] cells. The in-app exporters clamp instead, because
/// their callers only handle a `String`.
pub fn ensure_export_area(rect: &Rect) -> Result<(), ModelError> {
    let (cols, rows) = rect_extent(rect.x, rect.y, rect.w, rect.h);
    let cells = cols.saturating_mul(rows) as u64;
    if cells > EXPORT_MAX_CELLS {
        return Err(ModelError::BadGeometry(format!(
            "export area {cols}x{rows} = {cells} cells exceeds the \
             {EXPORT_MAX_CELLS} cell cap; narrow the selection or split the file"
        )));
    }
    Ok(())
}

fn export_rows(doc: &Document, x0: i32, y0: i32, w: u32, h: u32) -> Vec<String> {
    // The canvas is infinite: cells outside content are spaces, and
    // `export_extent` bounds the walk and keeps extreme coords panic-free.
    let overlays = crate::widgets::render(doc);
    let (x_end, y_end) = export_extent(x0, y0, w, h);
    let mut lines = Vec::new();
    for y in y0..y_end {
        let mut line = String::new();
        for x in x0..x_end {
            // Continuation guards emit nothing: the wide anchor already
            // occupies both terminal columns.
            if doc.is_continuation_with(&overlays, x, y) {
                continue;
            }
            match doc.cell_with(&overlays, x, y) {
                Some(c) => line.push_str(&c.ch),
                None => line.push(' '),
            }
        }
        // Export trims trailing transparent cells per row, so space-filled
        // and erased tails export identically.
        line = line.trim_end_matches(' ').to_string();
        lines.push(line);
    }
    trim_empty_rows(&mut lines);
    lines
}

/// Row strings joined into the exported text: `""` when there are none,
/// otherwise one `\n` per row (including the last).
fn join_lines(lines: Vec<String>) -> String {
    if lines.is_empty() {
        String::new()
    } else {
        lines.join("\n") + "\n"
    }
}

/// Drop fully empty trailing rows; leading and interior empty rows stay so
/// the vertical layout is preserved.
fn trim_empty_rows(lines: &mut Vec<String>) {
    while lines.last().is_some_and(|l| l.is_empty()) {
        lines.pop();
    }
}

/// Bounding box of non-transparent cells in visible layers, widget art
/// included, if any.
///
/// The canvas is infinite: [`Document::grid`] is only the new-file hint and
/// the minimum export frame, never a boundary. Export expands the frame to
/// fit content but never shrinks it below the grid.
pub fn content_bounds(doc: &Document) -> Option<Rect> {
    let overlays = crate::widgets::render(doc);
    let mut min_x = i32::MAX;
    let mut min_y = i32::MAX;
    let mut max_x = i32::MIN;
    let mut max_y = i32::MIN;
    let mut scan = |((x, y), c): ((i32, i32), Cell)| {
        if c.is_transparent() || c.width() == 0 {
            return;
        }
        min_x = min_x.min(x);
        min_y = min_y.min(y);
        max_x = max_x.max(x);
        max_y = max_y.max(y);
    };
    for (idx, nl) in doc.layers.iter().enumerate() {
        if !nl.visible {
            continue;
        }
        for e in nl.layer.entries() {
            scan(e);
        }
        if let Some(overlay) = overlays.get(idx) {
            for e in overlay.entries() {
                scan(e);
            }
        }
    }
    if min_x == i32::MAX {
        return None;
    }
    // i64 math keeps pathological coords panic-free; Rect is u32-sized.
    let w = (max_x as i64 - min_x as i64 + 1).clamp(1, u32::MAX as i64) as u32;
    let h = (max_y as i64 - min_y as i64 + 1).clamp(1, u32::MAX as i64) as u32;
    Some(Rect::new(min_x, min_y, w, h))
}

/// Export frame: grid minimum expanded to fit content (infinite canvas).
/// `(x0, y0, w, h)` with `w/h >= 1` whenever the grid is non-empty. Checked
/// by [`ensure_export_area`] on CLI paths; the exporters clamp beyond
/// [`EXPORT_MAX_CELLS`].
pub fn export_frame(doc: &Document) -> (i32, i32, u32, u32) {
    let gw = doc.grid.0.min(i32::MAX as u32) as i64;
    let gh = doc.grid.1.min(i32::MAX as u32) as i64;
    let (mut x0, mut y0) = (0i64, 0i64);
    let (mut x1, mut y1) = (gw, gh);
    if let Some(b) = content_bounds(doc) {
        x0 = x0.min(b.x as i64);
        y0 = y0.min(b.y as i64);
        x1 = x1.max(b.x as i64 + b.w as i64);
        y1 = y1.max(b.y as i64 + b.h as i64);
    }
    let w = (x1 - x0).clamp(0, u32::MAX as i64) as u32;
    let h = (y1 - y0).clamp(0, u32::MAX as i64) as u32;
    (
        x0.clamp(i32::MIN as i64, i32::MAX as i64) as i32,
        y0.clamp(i32::MIN as i64, i32::MAX as i64) as i32,
        w,
        h,
    )
}

/// Plain-text export (`.txt`): characters only. Per row, `None` cells are
/// spaces, trailing spaces are trimmed, fully empty trailing rows are
/// skipped.
pub fn export_txt(doc: &Document) -> String {
    let (x0, y0, w, h) = export_frame(doc);
    join_lines(export_rows(doc, x0, y0, w, h))
}

/// Plain-text export of one rect, unbounded like the infinite canvas (no
/// grid clip); same row rules as [`export_txt`].
pub fn export_selection(doc: &Document, rect: &Rect) -> String {
    join_lines(export_rows(doc, rect.x, rect.y, rect.w, rect.h))
}

/// Append `38;2;r;g;b` to `buf` without an intermediate `String`.
fn push_rgb_fg(buf: &mut String, (r, g, b): (u8, u8, u8)) {
    let _ = write!(buf, "38;2;{r};{g};{b}");
}

/// Append `48;2;r;g;b` to `buf` without an intermediate `String`.
fn push_rgb_bg(buf: &mut String, (r, g, b): (u8, u8, u8)) {
    let _ = write!(buf, "48;2;{r};{g};{b}");
}

/// Append one full SGR escape (`\x1b[…m`) for a colored cell to `buf`,
/// writing codes directly instead of allocating per color run. Bold/italic
/// (`1`/`3`) lead when set. Theme variables concretize through `theme`.
pub fn push_cell_escape(
    buf: &mut String,
    fg: &PaintColor,
    bg: &Option<PaintColor>,
    bold: bool,
    italic: bool,
    theme: &crate::theme::Theme,
) {
    buf.push_str("\x1b[");
    if bold {
        buf.push_str("1;");
    }
    if italic {
        buf.push_str("3;");
    }
    push_rgb_fg(buf, crate::theme::resolve_rgb(fg, theme));
    if let Some(bg) = bg {
        buf.push(';');
        push_rgb_bg(buf, crate::theme::resolve_rgb(bg, theme));
    }
    buf.push('m');
}

/// `.md` export: `# name` title plus a fenced `text` block. The name is
/// sanitized so neither newlines nor backticks can break out of the fence.
pub fn export_md(doc: &Document) -> String {
    format!(
        "# {}\n```text\n{}```\n",
        sanitize_doc_name(&doc.name),
        export_txt(doc)
    )
}

/// `.txt+ansi` export: like [`export_txt`] but colored cells carry SGR
/// escapes. Every theme variable concretizes to `38;2`/`48;2` against
/// `theme` (export is a snapshot in time). Lines reset with `\x1b[0m` after
/// their last colored cell.
pub fn export_ansi(doc: &Document, theme: &crate::theme::Theme) -> String {
    let (fx, fy, fw, fh) = export_frame(doc);
    export_ansi_in_rect(doc, &Rect::new(fx, fy, fw, fh), theme)
}

/// [`export_ansi`] clipped to `rect`, unbounded like the infinite canvas.
/// Empty rects export empty.
pub fn export_ansi_in_rect(
    doc: &Document,
    rect: &Rect,
    theme: &crate::theme::Theme,
) -> String {
    if rect.is_empty() {
        return String::new();
    }
    let (x_end, y_end) = export_extent(rect.x, rect.y, rect.w, rect.h);
    let overlays = crate::widgets::render(doc);
    let mut lines = Vec::new();
    // One reused row buffer: no `String` per cell and no SGR `String` per
    // color run — escapes go straight into the line buffer.
    let mut row: Vec<Option<Cell>> = Vec::new();
    for y in rect.y..y_end {
        row.clear();
        for x in rect.x..x_end {
            // Continuation guards emit nothing: the wide anchor already
            // occupies both terminal columns.
            if doc.is_continuation_with(&overlays, x, y) {
                continue;
            }
            row.push(doc.cell_with(&overlays, x, y));
        }
        // Trim trailing absent and erased cells before any escape is
        // emitted, so no row ends in a color reset.
        while row.last().is_some_and(|c| match c {
            None => true,
            Some(cell) => cell.ch.is_empty(),
        }) {
            row.pop();
        }
        if row.is_empty() {
            lines.push(String::new());
            continue;
        }
        let mut line = String::new();
        let mut cur: Option<(PaintColor, Option<PaintColor>, bool, bool)> = None;
        for opt in row.drain(..) {
            match opt {
                None => {
                    if cur.is_some() {
                        line.push_str("\x1b[0m");
                        cur = None;
                    }
                    line.push(' ');
                }
                Some(c) => {
                    let col = (c.fg, c.bg, c.bold, c.italic);
                    if Some(&col) != cur.as_ref() {
                        // A new SGR run must not inherit bold/italic/bg set
                        // by the previous one: reset before switching style.
                        if cur.is_some() {
                            line.push_str("\x1b[0m");
                        }
                        push_cell_escape(&mut line, &col.0, &col.1, col.2, col.3, theme);
                        cur = Some(col);
                    }
                    line.push_str(&c.ch);
                }
            }
        }
        if cur.is_some() {
            line.push_str("\x1b[0m");
        }
        lines.push(line);
    }
    trim_empty_rows(&mut lines);
    join_lines(lines)
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    /// Theme variable for an ANSI slot, via the same table the loader uses.
    fn theme_name(slot: u8) -> PaintColor {
        PaintColor::theme(crate::theme::name_for_slot(slot).expect("slot 0-15"))
    }

    fn cell(ch: &str, fg: i8, bg: i8) -> Cell {
        Cell::new(
            ch,
            theme_name(fg as u8),
            if bg < 0 {
                None
            } else {
                Some(theme_name(bg as u8))
            },
        )
    }

    fn paint(doc: &mut Document, layer_idx: usize, x: i32, y: i32, ch: &str, fg: i8) -> bool {
        let mut patch = Layer::new();
        patch.set(x, y, cell(ch, fg, -1));
        History::new().commit_layer(doc, layer_idx, &patch, Sel::None)
    }

    fn strip_sgr(s: &str) -> String {
        let mut out = String::new();
        let mut chars = s.chars();
        while let Some(c) = chars.next() {
            if c == '\x1b' {
                assert_eq!(chars.next(), Some('['), "escape must be SGR: {s:?}");
                for c in chars.by_ref() {
                    if c == 'm' {
                        break;
                    }
                }
            } else {
                out.push(c);
            }
        }
        out
    }

    #[test]
    fn compose_top_wins() {
        let mut doc = Document::new("t", 10, 5);
        paint(&mut doc, 0, 3, 1, "a", 1);
        paint(&mut doc, 1, 3, 1, "b", 2);
        assert_eq!(doc.cell(3, 1), Some(cell("b", 2, -1)));
        assert_eq!(doc.layers[0].layer.get(3, 1), Some(cell("a", 1, -1)));
        // Space and erased markers are transparent: lower layers show.
        doc.layers[2].layer.set(3, 1, cell(" ", 5, -1));
        assert_eq!(doc.cell(3, 1), Some(cell("b", 2, -1)));
        doc.layers[2].layer.set(3, 1, Cell::erased());
        assert_eq!(doc.cell(3, 1), Some(cell("b", 2, -1)));
        // Invisible layers are skipped.
        doc.layers[1].visible = false;
        assert_eq!(doc.cell(3, 1), Some(cell("a", 1, -1)));
        // Scratch renders above everything.
        let mut scratch = Layer::new();
        scratch.set(3, 1, cell("s", 3, -1));
        assert_eq!(doc.compose(&scratch, 3, 1), Some(cell("s", 3, -1)));
        assert_eq!(doc.cell(0, 0), None);
    }

    #[test]
    fn undo_redo_round_trip() {
        let mut doc = Document::new("t", 10, 5);
        let mut hist = History::new();
        assert!(!hist.undo(&mut doc));
        assert!(!hist.redo(&mut doc));

        let mut patch = Layer::new();
        patch.set(1, 1, cell("x", 4, -1));
        assert!(hist.commit(&mut doc, &patch));
        assert_eq!(doc.cell(1, 1), Some(cell("x", 4, -1)));

        assert!(hist.undo(&mut doc));
        assert_eq!(doc.cell(1, 1), None);
        assert!(!hist.can_undo());
        assert!(hist.can_redo());
        assert!(hist.redo(&mut doc));
        assert_eq!(doc.cell(1, 1), Some(cell("x", 4, -1)));

        // A no-op commit pushes nothing but still clears redo.
        assert!(hist.undo(&mut doc));
        assert!(hist.can_redo());
        let mut erase_empty = Layer::new();
        erase_empty.set(7, 7, Cell::erased());
        assert!(!hist.commit(&mut doc, &erase_empty));
        assert!(!hist.can_redo());
        assert_eq!(hist.undo_len(), 0);

        // Widget and layer-stack snapshots ride in the same entry.
        let mut wpatch = Layer::new();
        wpatch.set(2, 1, cell("w", 1, -1));
        let widgets_before = doc.widgets.clone();
        doc.widgets.push(WidgetInstance::new(
            1,
            "button",
            1,
            Rect::new(2, 1, 4, 1),
            crate::widgets::default_props("button"),
        ));
        assert!(hist.commit_full(&mut doc, 1, &wpatch, Sel::None, Some(widgets_before)));
        assert!(hist.undo(&mut doc));
        assert!(doc.widgets.is_empty());
        assert!(hist.redo(&mut doc));
        assert_eq!(doc.widgets.len(), 1);

        let layers_before = doc.layers.clone();
        let active_before = doc.active();
        doc.layers.push(NamedLayer {
            name: "Extra".to_string(),
            visible: true,
            layer: Layer::new(),
        });
        assert!(hist.commit_structure(&mut doc, layers_before, active_before, Sel::None));
        assert!(hist.undo(&mut doc));
        assert_eq!(doc.layers.len(), 3);
    }

    #[test]
    fn undo_is_capped_at_fifty() {
        let mut doc = Document::new("t", 100, 5);
        let mut hist = History::new();
        for i in 0..55 {
            let mut patch = Layer::new();
            patch.set(i, 0, cell("x", 1, -1));
            assert!(hist.commit(&mut doc, &patch));
        }
        assert_eq!(hist.undo_len(), MAX_UNDO);
        for _ in 0..MAX_UNDO {
            assert!(hist.undo(&mut doc));
        }
        assert!(!hist.can_undo());
        // The five oldest commits were dropped from the stack, so their
        // cells survive the full undo.
        for x in 0..5 {
            assert_eq!(doc.cell(x, 0), Some(cell("x", 1, -1)));
        }
        for x in 5..55 {
            assert_eq!(doc.cell(x, 0), None);
        }
    }

    #[test]
    fn json_round_trip_preserves_everything() {
        let mut doc = Document::new("roundtrip", 20, 8);
        paint(&mut doc, 0, 2, 1, "─", 4);
        paint(&mut doc, 1, 4, 3, "O", 7);
        doc.layers[0].layer.set(
            1,
            2,
            Cell::styled(
                "A",
                theme_name(7),
                Some(theme_name(2)),
                true,
                true,
            ),
        );
        let mut props = crate::widgets::default_props("button");
        props.insert("label".to_string(), PropValue::Text("OK".to_string()));
        props.insert("style".to_string(), PropValue::Text("bracket".to_string()));
        doc.widgets.push(WidgetInstance::new(
            7,
            "button",
            1,
            Rect::new(5, 2, 6, 1),
            props,
        ));
        doc.preview_dark = false;
        doc.palette_tab = "blocks".to_string();
        assert!(doc.set_active(2));

        let saved = save_json(&doc).expect("save");
        // Off attribute flags are omitted so older files stay byte-stable.
        assert!(saved.contains("\"bold\": true"), "bold saved:\n{saved}");
        assert!(!saved.contains("\"bold\": false"), "off omitted:\n{saved}");
        assert!(saved.contains("\"activeLayer\""), "file:\n{saved}");
        // Version 3 writes theme names and live widget objects, never slots,
        // frozen hex or baked cells.
        assert!(saved.contains("\"version\": 3"), "version:\n{saved}");
        assert!(saved.contains("\"layer\": \"Frames\""), "layer name:\n{saved}");
        assert!(saved.contains("\"fg\": \"blue\""), "theme name:\n{saved}");
        assert!(saved.contains("\"bg\": \"green\""), "theme name:\n{saved}");
        assert!(saved.contains("\"bg\": null"), "transparent bg:\n{saved}");
        assert!(!saved.contains('#'), "no hex colours:\n{saved}");

        let back = load_json(&saved).expect("load");
        assert_eq!(doc, back);
        assert_eq!(export_txt(&doc), export_txt(&back));
        let styled = back.cell(1, 2).expect("styled cell");
        assert!(styled.bold && styled.italic);
        assert_eq!(saved, save_json(&back).expect("resave"));
    }

    #[test]
    fn json_rejects_bad_values_loudly() {
        let load = |s: &str| load_json(s);
        let err = load(r#"{"version":4,"name":"x","grid":{"w":5,"h":5},"layers":[]}"#)
            .expect_err("version 4 must fail");
        assert!(matches!(err, ModelError::BadVersion(4)), "got {err:?}");
        for (json, what) in [
            (
                r#"{"version":1,"name":"x","grid":{"w":5,"h":5},"layers":[{"name":"l","visible":true,"cells":[{"x":0,"y":0,"ch":"a","fg":16,"bg":-1}]}]}"#,
                "fg above 15",
            ),
            (
                r#"{"version":1,"name":"x","grid":{"w":5,"h":5},"layers":[{"name":"l","visible":true,"cells":[{"x":0,"y":0,"ch":"a","fg":1,"bg":-2}]}]}"#,
                "bg below -1",
            ),
            (
                r##"{"version":1,"name":"x","grid":{"w":5,"h":5},"layers":[{"name":"l","visible":true,"cells":[{"x":0,"y":0,"ch":"a","fg":"#ff0000","bg":-1}]}]}"##,
                "hex colour",
            ),
        ] {
            assert!(
                matches!(load(json).expect_err(what), ModelError::BadColor(_)),
                "{what}"
            );
        }
        let hex = r##"{"version":1,"name":"x","grid":{"w":2,"h":2},"layers":[{"name":"l","visible":true,"cells":[{"x":1,"y":1,"ch":"a","fg":1,"bg":"#abcdef"}]}]}"##;
        let err = load(hex).expect_err("hex must fail loudly");
        let msg = err.to_string();
        assert!(msg.contains("hex colour"), "names the problem: {msg}");
        assert!(msg.contains("cell (1, 1)"), "names the cell: {msg}");
        let bad_ch = r#"{"version":1,"name":"x","grid":{"w":5,"h":5},"layers":[{"name":"l","visible":true,"cells":[{"x":0,"y":0,"ch":"ab","fg":1,"bg":-1}]}]}"#;
        assert!(matches!(
            load(bad_ch).expect_err("multi-char ch"),
            ModelError::BadChar(_)
        ));
        let no_layers = r#"{"version":1,"name":"x","grid":{"w":5,"h":5},"layers":[]}"#;
        assert!(matches!(
            load(no_layers).expect_err("no layers"),
            ModelError::BadGrid(_)
        ));
        // v1 integer slots convert to their exact theme name; `-1` bg is
        // transparent. Unknown keys are ignored; space entries compose away.
        let extra = r#"{"version":1,"name":"x","grid":{"w":5,"h":5},"layers":[{"name":"l","visible":true,"cells":[{"x":1,"y":1,"ch":" ","fg":1,"bg":-1},{"x":2,"y":1,"ch":"b","fg":1,"bg":-1}]}],"futureThing":1}"#;
        let doc = load(extra).expect("tolerant load");
        assert_eq!(doc.cell(1, 1), None);
        assert_eq!(doc.cell(2, 1), Some(cell("b", 1, -1)));
        assert_eq!(doc.cell(2, 1).unwrap().fg.name(), "red");
        assert_eq!(doc.cell(2, 1).unwrap().bg, None);
    }

    #[test]
    fn wide_char_width_and_guard_rules() {
        assert_eq!(width_of("漢"), 2);
        assert_eq!(width_of("─"), 1);
        assert_eq!(width_of(""), 0);
        assert!(is_wide("漢"));
        assert!(!is_wide("─"));

        // Painting a wide char, then its guard: the anchor is cleared.
        let mut doc = Document::new("t", 10, 5);
        let mut hist = History::new();
        let mut p = Layer::new();
        p.set(3, 1, cell("漢", 1, -1));
        assert!(hist.commit(&mut doc, &p));
        assert!(doc.is_continuation(4, 1));
        assert!(!doc.is_continuation(3, 1));
        let mut p2 = Layer::new();
        p2.set(4, 1, cell("x", 2, -1));
        assert!(hist.commit(&mut doc, &p2));
        assert_eq!(doc.cell(4, 1), Some(cell("x", 2, -1)));
        assert_eq!(doc.cell(3, 1), None);
        assert!(!doc.is_continuation(4, 1));
        // Undo restores the anchor and its guard.
        assert!(hist.undo(&mut doc));
        assert_eq!(doc.cell(3, 1), Some(cell("漢", 1, -1)));
        assert!(doc.is_continuation(4, 1));

        // Cursor jumps guards in both directions, including multi-cell steps.
        assert_eq!(doc.cursor_step_x(2, 1, 1), 3);
        assert_eq!(doc.cursor_step_x(3, 1, 1), 5);
        assert_eq!(doc.cursor_step_x(5, 1, -1), 3);
        assert_eq!(doc.cursor_step_x(2, 1, 2), 5);
        assert_eq!(doc.cursor_step_x(6, 1, -2), 3);
        assert_eq!(doc.cursor_step_x(0, 1, -1), 0);

        // Export skips the guard rather than padding a space.
        let txt = export_txt(&doc);
        assert_eq!(txt.lines().nth(1), Some("   漢"));
    }

    #[test]
    fn golden_demo_export_is_byte_identical() {
        let doc = load_json(include_str!("../testdata/demo.oframe")).expect("demo loads");
        let expected = include_str!("../testdata/demo.txt");
        assert_eq!(doc.grid, (40, 12));
        assert_eq!(doc.layers.len(), 2);
        assert_eq!(export_txt(&doc), expected);
        let back = load_json(&save_json(&doc).expect("save")).expect("reload");
        assert_eq!(export_txt(&back), expected);
    }

    #[test]
    fn content_bounds_and_expanded_export_frame() {
        let mut doc = Document::new("t", 80, 24);
        assert_eq!(content_bounds(&doc), None);
        doc.active_layer_mut().set(2, 3, cell("x", 7, -1));
        assert_eq!(content_bounds(&doc), Some(Rect::new(2, 3, 1, 1)));
        // Content beyond and before the grid expands the export frame.
        doc.active_layer_mut().set(100, 50, cell("y", 7, -1));
        doc.active_layer_mut().set(-4, -2, cell("z", 7, -1));
        let txt = export_txt(&doc);
        let lines: Vec<&str> = txt.lines().collect();
        assert_eq!(lines.len(), 53, "rows -2..=50");
        assert!(lines[0].starts_with('z'));
        assert!(lines[52].ends_with('y'));
        // Hidden layers contribute nothing.
        for nl in &mut doc.layers {
            nl.visible = false;
        }
        assert_eq!(content_bounds(&doc), None);
    }

    #[test]
    fn ansi_export_strips_back_to_txt() {
        let doc = load_json(include_str!("../testdata/demo.oframe")).expect("demo");
        let ansi = export_ansi(&doc, &crate::theme::defaults());
        assert!(ansi.contains("\x1b["), "expected SGR codes");
        assert_eq!(strip_sgr(&ansi), export_txt(&doc));
        // Selection export strips to the plain selection.
        let rect = Rect::new(6, 0, 8, 1);
        assert_eq!(
            strip_sgr(&export_ansi_in_rect(&doc, &rect, &crate::theme::defaults())),
            export_selection(&doc, &rect)
        );
        assert_eq!(
            export_ansi_in_rect(&doc, &Rect::new(0, 0, 0, 5), &crate::theme::defaults()),
            ""
        );
    }

    #[test]
    fn control_chars_are_rejected() {
        for bad in ["\x1b", "\x07", "\n", "\r", "a\x1b", "\x1b[31m"] {
            assert!(
                Cell::new(bad, theme_name(1), None).validate().is_err(),
                "{bad:?} must fail validation"
            );
            assert!(validate_cell_shape(bad).is_err(), "{bad:?} must be rejected");
        }
        // A control char smuggled in via direct `set` cannot be saved.
        let mut doc = Document::new("t", 10, 5);
        doc.layers[0]
            .layer
            .set(0, 0, Cell::new("\x07", theme_name(1), None));
        assert!(save_json(&doc).is_err());
        // Transparent spellings stay valid.
        for ok in ["", " ", "\0"] {
            assert!(validate_cell_shape(ok).is_ok(), "{ok:?} stays valid");
        }
    }

    #[test]
    fn rect_helpers() {
        let r = Rect::from_points(5, 5, 2, 2);
        assert_eq!(r, Rect::new(2, 2, 4, 4));
        assert!(r.contains(2, 2));
        assert!(r.contains(5, 5));
        assert!(!r.contains(6, 2));
        assert!(Rect::new(0, 0, 0, 3).is_empty());
        assert_eq!(r.right(), 5);
        assert_eq!(r.bottom(), 5);
        assert_eq!(Rect::new(5, 7, 0, 0).right(), 5);
        assert_eq!(Rect::new(5, 7, 0, 0).bottom(), 7);
    }
}
