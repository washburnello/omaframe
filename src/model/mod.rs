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
//! Objects (shapes, folders and widgets) live in one flat [`Node`] list in
//! z-order. Each layer canvas keeps one [`Cel`] per frame, so a document is a
//! timeline from the start; the app edits frame 0.
//!
//! The file format (`skills/omaframe/schema.json`) loads tolerantly
//! (unknown keys ignored, out-of-grid coordinates preserved) but fails
//! loudly on bad versions, colors, cell shapes, layers and grids.

use std::collections::{BTreeMap, HashMap};
use std::fmt;
use std::path::Path;

use serde::{Deserialize, Serialize};
use unicode_width::UnicodeWidthStr;

use crate::widgets::Style;

mod anim_export;
mod export;
mod frames;
mod history;
mod io;
mod node;

pub use anim_export::{ansi_play, cast, frame_ms, frame_sequence, union_rect};
pub use export::{
    EXPORT_MAX_CELLS, content_bounds, ensure_export_area, export_ansi, export_ansi_in_rect,
    export_cells, export_frame, export_md, export_selection, export_txt, push_cell_escape,
};
pub use frames::{Cel, DEFAULT_FPS, Frame, Frames, LoopMode};
pub use history::{CanvasId, FramesOp, History, HistoryEntry, Owner, TrackKeys};
pub use io::{
    load_file, load_file_with_warnings, load_json, load_json_with_warnings, save_file, save_json,
};
pub use node::{
    Body, Interp, Keyframe, LegacyWidget, LineEnd, Node, ResolvedEnd, Route, Side, Track, Tracks,
    WidgetBody, attach_point, side_cell,
};

/// Undo depth cap. Older entries are dropped on push.
pub const MAX_UNDO: usize = 50;

/// Wireframe file extension; the loader rejects anything else.
pub const FILE_EXTENSION: &str = "oframe";

/// Current `.oframe` format version. Older versions still load.
pub const FILE_VERSION: u32 = 4;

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
    /// Zero-size object, broken id/parent reference, or similar problem.
    BadGeometry(String),
    /// Malformed JSON / wrong JSON types.
    Json(serde_json::Error),
    /// File I/O failure in `load_file` / `save_file`.
    Io(std::io::Error),
}

impl fmt::Display for ModelError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::BadVersion(v) => write!(
                f,
                "unsupported .oframe version {v} (want {MIN_FILE_VERSION}-{FILE_VERSION})"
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
/// plus one combining mark. Empty / `" "` / `"\0"` mean transparent unless a
/// `bg` is set, which paints a coloured blank (see
/// [`Cell::is_transparent`]). `bold` / `italic` are text attributes that ride
/// along through compose, undo, save/load and ANSI export.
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

    /// Transparent iff the glyph is zero-width, or `ch` is empty, a space or
    /// NUL with no background painted. A space with a `bg` is a coloured
    /// blank, not a hole.
    pub fn is_transparent(&self) -> bool {
        width_of(&self.ch) == 0 || (is_transparent_ch(&self.ch) && self.bg.is_none())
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

    /// Borrowed form of [`Layer::entries`] for exporters and savers.
    pub fn entries_ref(&self) -> impl Iterator<Item = ((i32, i32), &Cell)> + '_ {
        self.cells.iter().map(|(k, v)| (*k, v))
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
    pub(crate) fn paint_one(&mut self, x: i32, y: i32, c: &Cell) {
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

/// The live selection. The Select tool selects raw cells on the current
/// canvas; the Move tool selects objects by stable id. Never both: a gesture
/// is one kind of thing.
///
/// `cells` are in document coordinates (the canvas they belong to is kept so
/// undo and a vanished interior can drop them); `Objects` lists node ids and
/// never repeats one.
#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub enum Sel {
    #[default]
    None,
    /// Raw cells on one canvas (a layer, or an object's interior).
    Cells {
        canvas: CanvasId,
        cells: Vec<(i32, i32)>,
    },
    /// Object ids.
    Objects(Vec<u32>),
}

impl Sel {
    pub fn is_empty(&self) -> bool {
        match self {
            Sel::None => true,
            Sel::Cells { cells, .. } => cells.is_empty(),
            Sel::Objects(ids) => ids.is_empty(),
        }
    }

    /// Number of selected things: cells for a cell selection, objects for an
    /// object selection.
    pub fn len(&self) -> usize {
        match self {
            Sel::None => 0,
            Sel::Cells { cells, .. } => cells.len(),
            Sel::Objects(ids) => ids.len(),
        }
    }

    /// The selected cells, when this is a cell selection.
    pub fn cells(&self) -> &[(i32, i32)] {
        match self {
            Sel::Cells { cells, .. } => cells,
            _ => &[],
        }
    }

    /// The selected object ids, when this is an object selection.
    pub fn ids(&self) -> &[u32] {
        match self {
            Sel::Objects(ids) => ids,
            _ => &[],
        }
    }

    /// The canvas a cell selection lives on.
    pub fn canvas(&self) -> Option<CanvasId> {
        match self {
            Sel::Cells { canvas, .. } => Some(*canvas),
            _ => None,
        }
    }

    /// The single selected object id, when exactly one is selected.
    pub fn single_object(&self) -> Option<u32> {
        match self {
            Sel::Objects(ids) if ids.len() == 1 => ids.first().copied(),
            _ => None,
        }
    }

    pub fn contains_cell(&self, cell: (i32, i32)) -> bool {
        self.cells().contains(&cell)
    }

    pub fn contains_object(&self, id: u32) -> bool {
        self.ids().contains(&id)
    }

    /// Geometry bbox: the selected cells, or nothing for objects (their art
    /// is resolved against the document by the app).
    pub fn bbox(&self) -> Option<Rect> {
        match self {
            Sel::None | Sel::Objects(_) => None,
            Sel::Cells { cells, .. } => cells_bbox(cells),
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

// ---------------------------------------------------------------------------
// Document
// ---------------------------------------------------------------------------

/// One named layer in the ordered stack (`layers[0]` is bottom).
///
/// `cels` holds one [`Cel`] per frame; `cel(0)` is the canvas the app paints
/// on today.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NamedLayer {
    pub name: String,
    pub visible: bool,
    pub cels: Vec<Cel>,
}

impl NamedLayer {
    /// An empty layer owning its (single) first frame.
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            visible: true,
            cels: vec![Cel::Own(Layer::new())],
        }
    }

    /// The canvas on `frame`, with holds resolved to the frame that owns the
    /// content (empty when the first cel holds).
    pub fn cel(&self, frame: u32) -> &Layer {
        frames::resolve_cel(&self.cels, frame as usize)
    }

    /// Editable canvas on `frame`. A hold is materialized into an owned copy
    /// first, so painting never rewrites an earlier frame.
    pub fn cel_mut(&mut self, frame: u32) -> &mut Layer {
        frames::resolve_cel_mut(&mut self.cels, frame as usize)
    }

    /// The frame whose content `frame` shows, if any frame owns content.
    pub fn cel_source_frame(&self, frame: u32) -> Option<usize> {
        frames::source_frame(&self.cels, frame as usize)
    }
}

/// Ordered layer stack plus grid, objects, timeline and preview hints.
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
    /// Objects in z-order: a child always follows its parent.
    pub nodes: Vec<Node>,
    /// Timeline. One frame until a document authors more.
    pub frames: Frames,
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
        Self {
            name: name.into(),
            grid: (w.max(1), h.max(1)),
            layers: vec![
                NamedLayer::new("Background"),
                NamedLayer::new("Frames"),
                NamedLayer::new("Text"),
            ],
            active: 1,
            nodes: Vec::new(),
            frames: Frames::default(),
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
        match self.layers.get(self.active()) {
            Some(nl) => nl.cel(0),
            None => empty_layer(),
        }
    }

    /// Mutable form of [`Document::active_layer`]. Self-heals an emptied
    /// stack with one layer instead of panicking.
    pub fn active_layer_mut(&mut self) -> &mut Layer {
        if self.layers.is_empty() {
            self.layers.push(NamedLayer::new("Layer 1"));
            self.active = 0;
        }
        let idx = self.active();
        self.layers[idx].cel_mut(0)
    }

    /// `None` instead of panicking when `layers` is empty or `active` is
    /// out of range.
    pub fn try_active_layer(&self) -> Option<&Layer> {
        self.layers.get(self.active()).map(|nl| nl.cel(0))
    }

    /// Mutable form of [`Document::try_active_layer`].
    pub fn try_active_layer_mut(&mut self) -> Option<&mut Layer> {
        let idx = self.active();
        self.layers.get_mut(idx).map(|nl| nl.cel_mut(0))
    }

    /// Select the active layer, clamping `idx` to the stack. Returns whether
    /// `idx` was already in range (an out-of-range value lands on the top).
    pub fn set_active(&mut self, idx: usize) -> bool {
        let top = self.layers.len().saturating_sub(1);
        self.active = idx.min(top);
        self.active == idx
    }

    /// Topmost visible non-transparent cell on `frame` in the committed stack.
    fn committed_at(&self, frame: u32, x: i32, y: i32) -> Option<Cell> {
        for nl in self.layers.iter().rev() {
            if !nl.visible {
                continue;
            }
            if let Some(c) = nl.cel(frame).get(x, y) {
                return Some(c);
            }
        }
        None
    }

    /// [`Document::committed_at`] on frame 0 (the frame tools paint into).
    fn committed(&self, x: i32, y: i32) -> Option<Cell> {
        self.committed_at(0, x, y)
    }

    /// Topmost visible cell on `frame` including the derived node overlays.
    /// The overlay sits UNDER that layer's stored cells and ABOVE the layer
    /// beneath, so hand paint always wins over a shape or widget.
    fn committed_with_at(
        &self,
        frame: u32,
        overlays: &[Layer],
        x: i32,
        y: i32,
    ) -> Option<Cell> {
        for (idx, nl) in self.layers.iter().enumerate().rev() {
            if !nl.visible {
                continue;
            }
            if let Some(c) = nl.cel(frame).get(x, y) {
                return Some(c);
            }
            if let Some(c) = overlays.get(idx).and_then(|l| l.get(x, y)) {
                return Some(c);
            }
        }
        None
    }

    /// [`Document::committed_with_at`] on frame 0.
    fn committed_with(&self, overlays: &[Layer], x: i32, y: i32) -> Option<Cell> {
        self.committed_with_at(0, overlays, x, y)
    }

    /// Topmost visible cell on `frame` at `(x, y)`, with `scratch` rendering
    /// above the top layer.
    pub fn compose_at(&self, frame: u32, scratch: &Layer, x: i32, y: i32) -> Option<Cell> {
        if let Some(c) = scratch.get(x, y) {
            return Some(c);
        }
        self.committed_at(frame, x, y)
    }

    /// [`Document::compose_at`] with the derived node overlays included.
    pub fn compose_with_at(
        &self,
        frame: u32,
        overlays: &[Layer],
        scratch: &Layer,
        x: i32,
        y: i32,
    ) -> Option<Cell> {
        if let Some(c) = scratch.get(x, y) {
            return Some(c);
        }
        self.committed_with_at(frame, overlays, x, y)
    }

    /// Layer-qualified form of [`Document::compose_with_at`]: the layer the
    /// winning cell came from. A scratch cell counts as the active layer's
    /// live paint. Onion skinning reads the index to dim the rest.
    pub fn compose_layer_with_at(
        &self,
        frame: u32,
        overlays: &[Layer],
        scratch: &Layer,
        x: i32,
        y: i32,
    ) -> Option<(usize, Cell)> {
        if let Some(c) = scratch.get(x, y) {
            return Some((self.active(), c));
        }
        for (idx, nl) in self.layers.iter().enumerate().rev() {
            if !nl.visible {
                continue;
            }
            if let Some(c) = nl.cel(frame).get(x, y) {
                return Some((idx, c));
            }
            if let Some(c) = overlays.get(idx).and_then(|l| l.get(x, y)) {
                return Some((idx, c));
            }
        }
        None
    }

    /// Topmost visible non-transparent cell at `(x, y)` on frame 0, with
    /// `scratch` rendering above the top layer.
    pub fn compose(&self, scratch: &Layer, x: i32, y: i32) -> Option<Cell> {
        self.compose_at(0, scratch, x, y)
    }

    /// [`Document::compose`] with the derived node overlays included.
    pub fn compose_with(
        &self,
        overlays: &[Layer],
        scratch: &Layer,
        x: i32,
        y: i32,
    ) -> Option<Cell> {
        self.compose_with_at(0, overlays, scratch, x, y)
    }

    /// Committed cell on frame 0 without scratch: what exporters and the
    /// eyedropper read when no gesture is in flight.
    pub fn cell(&self, x: i32, y: i32) -> Option<Cell> {
        self.committed(x, y)
    }

    /// Committed cell on `frame` without scratch.
    pub fn cell_at(&self, frame: u32, x: i32, y: i32) -> Option<Cell> {
        self.committed_at(frame, x, y)
    }

    /// [`Document::cell_at`] with the derived node overlays included.
    pub fn cell_with_at(&self, frame: u32, overlays: &[Layer], x: i32, y: i32) -> Option<Cell> {
        self.committed_with_at(frame, overlays, x, y)
    }

    /// [`Document::cell`] with the derived node overlays included.
    pub fn cell_with(&self, overlays: &[Layer], x: i32, y: i32) -> Option<Cell> {
        self.committed_with(overlays, x, y)
    }

    /// True when `(x, y)` is the continuation guard of a wide char anchored
    /// at `(x - 1, y)` in the committed view of frame 0.
    pub fn is_continuation(&self, x: i32, y: i32) -> bool {
        x.checked_sub(1)
            .is_some_and(|px| matches!(self.committed(px, y), Some(c) if c.width() >= 2))
    }

    /// Overlay-aware form of [`Document::is_continuation`] on `frame`.
    pub fn is_continuation_with_at(
        &self,
        frame: u32,
        overlays: &[Layer],
        x: i32,
        y: i32,
    ) -> bool {
        x.checked_sub(1).is_some_and(|px| {
            matches!(self.committed_with_at(frame, overlays, px, y), Some(c) if c.width() >= 2)
        })
    }

    /// Overlay-aware form of [`Document::is_continuation`] on frame 0.
    pub fn is_continuation_with(&self, overlays: &[Layer], x: i32, y: i32) -> bool {
        self.is_continuation_with_at(0, overlays, x, y)
    }

    /// Node with stable id `id`.
    pub fn node(&self, id: u32) -> Option<&Node> {
        self.nodes.iter().find(|n| n.id == id)
    }

    pub fn node_mut(&mut self, id: u32) -> Option<&mut Node> {
        self.nodes.iter_mut().find(|n| n.id == id)
    }

    /// The cells of one canvas on the frame it names; `None` when the canvas
    /// no longer exists.
    pub fn canvas(&self, canvas: CanvasId) -> Option<&Layer> {
        match canvas.owner {
            Owner::Layer(idx) => self.layers.get(idx).map(|nl| nl.cel(canvas.frame)),
            Owner::Interior(id) => self.node(id).map(|n| n.cel(canvas.frame)),
        }
    }

    /// Next unused object id (first free positive integer across the one id
    /// space).
    pub fn next_node_id(&self) -> u32 {
        let mut id = 1u32;
        while self.nodes.iter().any(|n| n.id == id) {
            match id.checked_add(1) {
                Some(next) => id = next,
                None => break,
            }
        }
        id
    }

    /// Parent chain length (0 for a root node).
    pub fn node_depth(&self, id: u32) -> usize {
        let mut depth = 0;
        let mut cur = self.node(id).and_then(|n| n.parent);
        while let Some(pid) = cur {
            depth += 1;
            if depth > self.nodes.len() {
                break;
            }
            cur = self.node(pid).and_then(|n| n.parent);
        }
        depth
    }

    /// True when `ancestor` is `id` or one of its ancestors.
    fn is_ancestor_of(&self, ancestor: u32, id: u32) -> bool {
        if ancestor == id {
            return true;
        }
        let mut cur = self.node(id).and_then(|n| n.parent);
        let mut guard = 0;
        while let Some(pid) = cur {
            if pid == ancestor {
                return true;
            }
            guard += 1;
            if guard > self.nodes.len() {
                break;
            }
            cur = self.node(pid).and_then(|n| n.parent);
        }
        false
    }

    /// Every descendant of `id` (children, grandchildren, …) in z-order.
    pub fn node_descendants(&self, id: u32) -> Vec<u32> {
        self.nodes
            .iter()
            .filter(|n| self.is_ancestor_of(id, n.id) && n.id != id)
            .map(|n| n.id)
            .collect()
    }

    /// `id` plus every descendant, in z-order.
    pub fn node_family(&self, id: u32) -> Vec<u32> {
        self.nodes
            .iter()
            .filter(|n| self.is_ancestor_of(id, n.id))
            .map(|n| n.id)
            .collect()
    }

    /// One family vec per id (see [`Document::node_family`]).
    pub fn node_families(&self, ids: &[u32]) -> Vec<Vec<u32>> {
        ids.iter().map(|id| self.node_family(*id)).collect()
    }

    /// True when `id` has at least one child.
    pub fn node_has_children(&self, id: u32) -> bool {
        self.nodes.iter().any(|n| n.parent == Some(id))
    }

    /// Remove a node with every descendant, returning the block in z-order.
    fn take_node_family(&mut self, id: u32) -> Vec<Node> {
        let ids: std::collections::HashSet<u32> = self.node_family(id).into_iter().collect();
        let (block, rest): (Vec<Node>, Vec<Node>) = std::mem::take(&mut self.nodes)
            .into_iter()
            .partition(|n| ids.contains(&n.id));
        self.nodes = rest;
        block
    }

    /// Index just past a node's family block.
    fn node_family_end(&self, id: u32) -> Option<usize> {
        let ids: std::collections::HashSet<u32> = self.node_family(id).into_iter().collect();
        self.nodes
            .iter()
            .rposition(|n| ids.contains(&n.id))
            .map(|i| i + 1)
    }

    fn insert_node_block(&mut self, block: Vec<Node>, index: usize) {
        let index = index.min(self.nodes.len());
        self.nodes.splice(index..index, block);
    }

    /// Move a node and its descendants one sibling step. `dir > 0` moves it
    /// towards the top of the stack; siblings are the nodes sharing its
    /// parent and layer. Whole families move as one block.
    pub fn move_node_family(&mut self, id: u32, dir: i32) -> bool {
        if dir == 0 {
            return false;
        }
        let Some(node) = self.node(id) else {
            return false;
        };
        let (parent, layer) = (node.parent, node.layer);
        let siblings: Vec<u32> = self
            .nodes
            .iter()
            .filter(|n| n.parent == parent && n.layer == layer)
            .map(|n| n.id)
            .collect();
        let Some(pos) = siblings.iter().position(|s| *s == id) else {
            return false;
        };
        let target = pos as i32 + dir.signum();
        if target < 0 || target as usize >= siblings.len() {
            return false;
        }
        let anchor = siblings[target as usize];
        let block = self.take_node_family(id);
        let index = if dir > 0 {
            self.node_family_end(anchor).unwrap_or(self.nodes.len())
        } else {
            self.nodes
                .iter()
                .position(|n| n.id == anchor)
                .unwrap_or(self.nodes.len())
        };
        self.insert_node_block(block, index);
        true
    }

    /// Reparent a node family: `parent` is the new owner (`None` = layer
    /// root), `layer` is the layer it joins, and `above` names the sibling
    /// whose family the block lands above (`None` = top). Child-after-parent
    /// order survives because a block is inserted after its new parent.
    pub fn move_node_family_to(
        &mut self,
        id: u32,
        parent: Option<u32>,
        layer: usize,
        above: Option<u32>,
    ) -> bool {
        if self.node(id).is_none() || Some(id) == parent {
            return false;
        }
        if parent.is_some_and(|p| self.is_ancestor_of(id, p))
            || above.is_some_and(|a| self.is_ancestor_of(id, a))
        {
            return false;
        }
        let mut block = self.take_node_family(id);
        if block.is_empty() {
            return false;
        }
        for n in &mut block {
            n.layer = layer;
        }
        block[0].parent = parent;
        let index = match above {
            Some(anchor) => self.node_family_end(anchor).unwrap_or(self.nodes.len()),
            None => self.nodes.len(),
        };
        self.insert_node_block(block, index);
        true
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

fn empty_layer() -> &'static Layer {
    static EMPTY: std::sync::OnceLock<Layer> = std::sync::OnceLock::new();
    EMPTY.get_or_init(Layer::new)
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

/// True when `path` names a `.oframe` file (case-insensitive extension).
pub(crate) fn has_oframe_extension(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case(FILE_EXTENSION))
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
        assert_eq!(doc.layers[0].cel(0).get(3, 1), Some(cell("a", 1, -1)));
        // Space and erased markers are transparent: lower layers show.
        doc.layers[2].cel_mut(0).set(3, 1, cell(" ", 5, -1));
        assert_eq!(doc.cell(3, 1), Some(cell("b", 2, -1)));
        doc.layers[2].cel_mut(0).set(3, 1, Cell::erased());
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

        // Object and layer-stack snapshots ride in the same entry.
        let mut wpatch = Layer::new();
        wpatch.set(2, 1, cell("w", 1, -1));
        let nodes_before = doc.nodes.clone();
        doc.nodes.push(Node::widget(
            1,
            "button",
            1,
            Rect::new(2, 1, 4, 1),
            crate::widgets::default_props("button"),
        ));
        assert!(hist.commit_full(&mut doc, 1, &wpatch, Sel::None, Some(nodes_before)));
        assert!(hist.undo(&mut doc));
        assert!(doc.nodes.is_empty());
        assert!(hist.redo(&mut doc));
        assert_eq!(doc.nodes.len(), 1);

        let layers_before = doc.layers.clone();
        let active_before = doc.active();
        doc.layers.push(NamedLayer::new("Extra"));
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
        doc.layers[0].cel_mut(0).set(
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
        doc.nodes.push(Node::widget(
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
        // Version 4 writes theme names, one frame index, nested nodes and
        // live widget objects, never slots, frozen hex or baked cells.
        assert!(saved.contains("\"version\": 4"), "version:\n{saved}");
        assert!(saved.contains("\"frames\""), "frames:\n{saved}");
        assert!(saved.contains("\"loop\": \"once\""), "loop:\n{saved}");
        assert!(saved.contains("\"type\": \"widget\""), "node type:\n{saved}");
        assert!(saved.contains("\"kind\": \"button\""), "kind:\n{saved}");
        assert!(saved.contains("\"fg\": \"blue\""), "theme name:\n{saved}");
        assert!(saved.contains("\"bg\": \"green\""), "theme name:\n{saved}");
        assert!(saved.contains("\"bg\": null"), "transparent bg:\n{saved}");
        assert!(!saved.contains('#'), "no hex colours:\n{saved}");

        let back = load_json(&saved).expect("load");
        assert_eq!(doc, back);
        assert_eq!(export_txt(&doc, 0), export_txt(&back, 0));
        let styled = back.cell(1, 2).expect("styled cell");
        assert!(styled.bold && styled.italic);
        assert_eq!(saved, save_json(&back).expect("resave"));
    }

    #[test]
    fn json_rejects_bad_values_loudly() {
        let load = |s: &str| load_json(s);
        let err = load(r#"{"version":5,"name":"x","grid":{"w":5,"h":5},"layers":[]}"#)
            .expect_err("version 5 must fail");
        assert!(matches!(err, ModelError::BadVersion(5)), "got {err:?}");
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
        let txt = export_txt(&doc, 0);
        assert_eq!(txt.lines().nth(1), Some("   漢"));
    }

    #[test]
    fn golden_demo_export_is_byte_identical() {
        let doc = load_json(include_str!("../../testdata/demo.oframe")).expect("demo loads");
        let expected = include_str!("../../testdata/demo.txt");
        assert_eq!(doc.grid, (40, 12));
        assert_eq!(doc.layers.len(), 2);
        assert_eq!(export_txt(&doc, 0), expected);
        let back = load_json(&save_json(&doc).expect("save")).expect("reload");
        assert_eq!(export_txt(&back, 0), expected);
    }

    #[test]
    fn content_bounds_and_expanded_export_frame() {
        let mut doc = Document::new("t", 80, 24);
        assert_eq!(content_bounds(&doc, 0), None);
        doc.active_layer_mut().set(2, 3, cell("x", 7, -1));
        assert_eq!(content_bounds(&doc, 0), Some(Rect::new(2, 3, 1, 1)));
        // Content beyond and before the grid expands the export frame.
        doc.active_layer_mut().set(100, 50, cell("y", 7, -1));
        doc.active_layer_mut().set(-4, -2, cell("z", 7, -1));
        let txt = export_txt(&doc, 0);
        let lines: Vec<&str> = txt.lines().collect();
        assert_eq!(lines.len(), 53, "rows -2..=50");
        assert!(lines[0].starts_with('z'));
        assert!(lines[52].ends_with('y'));
        // Hidden layers contribute nothing.
        for nl in &mut doc.layers {
            nl.visible = false;
        }
        assert_eq!(content_bounds(&doc, 0), None);
    }

    #[test]
    fn ansi_export_strips_back_to_txt() {
        let doc = load_json(include_str!("../../testdata/demo.oframe")).expect("demo");
        let ansi = export_ansi(&doc, 0, &crate::theme::defaults());
        assert!(ansi.contains("\x1b["), "expected SGR codes");
        assert_eq!(strip_sgr(&ansi), export_txt(&doc, 0));
        // Selection export strips to the plain selection.
        let rect = Rect::new(6, 0, 8, 1);
        assert_eq!(
            strip_sgr(&export_ansi_in_rect(&doc, 0, &rect, &crate::theme::defaults())),
            export_selection(&doc, 0, &rect)
        );
        assert_eq!(
            export_ansi_in_rect(&doc, 0, &Rect::new(0, 0, 0, 5), &crate::theme::defaults()),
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
            .cel_mut(0)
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
