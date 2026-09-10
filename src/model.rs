//! Document model for omaframe: grid + sparse layers + diff-stack undo.
//!
//! Port of `client/layer.ts` (`Layer` map + `apply` + `LayerView` top-wins)
//! and `client/store/canvas.ts` (`commitScratch` / undo / redo / selection
//! snapshots), extended from `Cell = char` to `Cell { ch, fg, bg }` with
//! ANSI-16 colors per `plan.md` §3.2 and `docs/model-api.md`.
//!
//! Key semantics (normative for the tools/TUI/export waves):
//!
//! - A composed cell is **transparent** iff its key is absent, its `ch` is
//!   empty (erased), a space, or NUL. Space and erased show lower layers
//!   through; the eraser writes [`Cell::erased`].
//! - Compose is **top-wins**: `layers[0]` is bottom, `layers[last]` is top,
//!   invisible layers are skipped, and the `scratch` argument renders above
//!   everything (no blend modes in v1).
//! - [`Layer::set`] stores exactly what it is given, **including**
//!   transparent (deletion-marker) cells — this is how eraser/text-backspace
//!   scratch layers express deletions, exactly like TS `Layer.set` storing
//!   `""`. Committed layers stay sparse because [`Layer::apply`] turns
//!   transparent patch values into key removals and [`load_json`] drops
//!   transparent file entries. Use [`Layer::compact`] to canonicalize any
//!   layer. (This differs from model-api §2's "transparent => remove key";
//!   see DIVERGENCE note below.)
//! - [`Layer::apply`] folds a patch into a layer and returns the inverse
//!   diff, or `None` when nothing changed (=> push nothing on the undo
//!   stack). A repaint with an identical cell and an erasure over empty
//!   space are both no-ops.
//! - Wide chars (width 2 via `unicode-width`): stored once at the anchor
//!   cell; `(x+1, y)` is a continuation guard. Painting a cell that is
//!   currently a continuation clears the wide anchor (no orphans); painting
//!   a wide char clears the covered `(x+1, y)` cell (last-writer-wins).
//!   Export skips guards; the cursor jumps over them via
//!   [`Document::cursor_step_x`].
//!
//! DIVERGENCES from `docs/model-api.md` (docs intentionally untouched):
//!
//! 1. `Cell.ch` is a `String`, not `Option<char>`, so one grapheme with a
//!    combining mark (schema `maxLength: 2`, e.g. `"e\u{301}"`) survives a
//!    load/save round-trip. `""`/`" "`/`"\0"` mean transparent; [`Cell`]
//!    is `Clone` but not `Copy`.
//! 2. `Layer::set` stores transparent markers (see above); sparse form for
//!    committed layers is enforced by `apply`/`load_json`, not by `set`.
//!    `keys`/`entries`/`len` therefore count raw entries (markers included,
//!    as in TS `map.size`); `get`/`has`/`compose` filter markers out.
//! 3. `Document` additionally carries `name` and `palette_tab` (both in the
//!    schema, needed for a faithful round-trip). The file's `active` layer
//!    is runtime-only: the schema's `activeLayer` field round-trips it, so
//!    saves write it and loads preserve it (clamped to the top layer when
//!    out of range, defaulting to the top layer when absent). `name` is
//!    sanitized on load/save (see [`sanitize_doc_name`]).
//! 4. `Widget` keeps schema-faithful `kind`/`label`/`style` strings instead
//!    of strict `WidgetKind`/`WidgetStyle`/`WidgetState` enums (the schema's
//!    `style` values such as `"checked"` are state, not a border style, so
//!    enums would lose data). Widgets are stored and round-tripped but NOT
//!    rendered by the model: export uses the baked cells already present in
//!    `layers`. Parametric bake-on-resize belongs to the widget-stamp tool.
//! 5. `History` additionally owns the live `selection` (mirrors TS
//!    `CanvasStore._selection`, which has no model-api home) so undo/redo
//!    can stash/restore it. `commit` returns `bool` (true when an entry was
//!    pushed) and any commit clears redo even when the diff is empty (both
//!    match TS `commitScratch`).
//! 6. `export_txt` skips fully-empty trailing rows (model-api §9); the skill
//!    doc's "emit all `grid.h` lines" differs there. The demo is unaffected
//!    (no trailing empty rows). `render_to_text` is a one-line alias.
//! 7. Loader tolerance (never silently lose data, never invent content):
//!    unknown keys ignored; grids beyond the 500×200 soft cap accepted;
//!    out-of-grid and negative coordinates preserved (render clips);
//!    `""`/space/NUL/zero-width entries dropped (they compose identically
//!    to absent). Loud errors (`Err`, never silent clamp) for: wrong
//!    `version`, out-of-range colors, multi-char `ch`, empty layers,
//!    zero grid dimensions, zero-size widgets.

use std::collections::HashMap;
use std::fmt;
use std::path::Path;

use serde::{Deserialize, Serialize};
use unicode_width::UnicodeWidthStr;

/// Undo depth cap (`MAX_UNDO`, tools-spec §0). TS grows unbounded in
/// practice; Rust truncates to 50 on every push to the undo stack.
pub const MAX_UNDO: usize = 50;

/// Soft grid caps (plan §3.2). Advisory only — never enforced by the
/// loader or the model: files beyond these load fine and the viewport
/// clips at render time. Kept as named constants so tools can warn
/// (see [`exceeds_soft_grid_cap`]); do not treat them as limits.
pub const MAX_GRID_W: u32 = 500;
/// Soft grid caps (plan §3.2). Advisory only — never enforced by the
/// loader or the model: files beyond these load fine and the viewport
/// clips at render time. Kept as named constants so tools can warn
/// (see [`exceeds_soft_grid_cap`]); do not treat them as limits.
pub const MAX_GRID_H: u32 = 200;

/// True when `w`×`h` exceeds the advisory soft caps ([`MAX_GRID_W`] /
/// [`MAX_GRID_H`]). The loader accepts such files; callers may use this
/// to warn instead of failing.
pub fn exceeds_soft_grid_cap(w: u32, h: u32) -> bool {
    w > MAX_GRID_W || h > MAX_GRID_H
}

/// File extension for wireframe documents (hard cutover: the loader
/// refuses anything else).
pub const FILE_EXTENSION: &str = "oframe";

/// Current `.oframe` format version. Anything else fails to load.
pub const FILE_VERSION: u32 = 1;

// ---------------------------------------------------------------------------
// Errors
// ---------------------------------------------------------------------------

/// All model failures. Colors/shapes report the offending values so agents
/// see their mistakes (CLI maps any `Err` to a non-zero exit).
#[derive(Debug)]
pub enum ModelError {
    /// `version` field was not [`FILE_VERSION`].
    BadVersion(u32),
    /// `fg`/`bg` fail validation (bad index, bad hex, wrong JSON type).
    BadColor(String),
    /// `ch` holds more than one spacing character.
    BadChar(String),
    /// Zero grid dimension, empty layer list, or similar document problem.
    BadGrid(String),
    /// Zero-size widget or similar geometry problem.
    BadGeometry(String),
    /// Malformed JSON / wrong JSON types.
    Json(serde_json::Error),
    /// File I/O failure in [`load_file`] / [`save_file`].
    Io(std::io::Error),
}

impl fmt::Display for ModelError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::BadVersion(v) => write!(f, "unsupported .oframe version {v} (want 1)"),
            Self::BadColor(msg) => {
                write!(f, "bad color {msg} (want fg 0-15 or #rrggbb, bg -1-15 or #rrggbb)")
            }
            Self::BadChar(ch) => write!(f, "bad ch {ch:?} (want a single character)"),
            Self::BadGrid(msg) => write!(f, "bad grid: {msg}"),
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

/// Display width of a string in terminal cells (`unicode-width`).
/// Returns 0 for empty/zero-width strings, 1 for normal glyphs (including
/// box drawing and most symbols), 2 for CJK and some Nerd glyphs.
pub fn width_of(s: &str) -> usize {
    s.width()
}

/// True when `s` occupies a continuation guard cell as well as its anchor
/// (display width >= 2).
pub fn is_wide(s: &str) -> bool {
    width_of(s) >= 2
}

/// True for the transparent spellings: empty (erased), space, NUL.
pub fn is_transparent_ch(s: &str) -> bool {
    s.is_empty() || s == " " || s == "\0"
}

// ---------------------------------------------------------------------------
// Cell
// ---------------------------------------------------------------------------

// ---------------------------------------------------------------------------
// Paint colors (ANSI slots + truecolor)
// ---------------------------------------------------------------------------

/// A paint color, mirroring btop's `$variable` discipline.
///
/// - `Ansi(u8)`: a live terminal slot (legacy files + the fg/bg cycle).
///   Resolves through the theme's 16-slot ramp.
/// - `Theme(String)`: a live Omarchy theme variable (`"red"`,
///   `"background"`, `"accent"`, …). Resolves through the CURRENT theme at
///   render/export, so wireframes re-tint on theme switch. Lowercase
///   `key` spellings (`[a-z][a-z0-9_]*`); unknown names fall back to the
///   theme foreground instead of crashing.
/// - `Rgb(u8,u8,u8)`: frozen truecolor (legacy files only — no UI path
///   creates these anymore; the bonus palettes were removed).
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum PaintColor {
    Ansi(u8),
    Theme(String),
    Rgb(u8, u8, u8),
}

impl PaintColor {
    /// Parse `#rrggbb` (with or without `#`, any case). `None` on garbage.
    pub fn from_hex(s: &str) -> Option<Self> {
        let hex = s.trim().strip_prefix('#').unwrap_or(s.trim());
        if hex.len() != 6 {
            return None;
        }
        let r = u8::from_str_radix(hex.get(0..2)?, 16).ok()?;
        let g = u8::from_str_radix(hex.get(2..4)?, 16).ok()?;
        let b = u8::from_str_radix(hex.get(4..6)?, 16).ok()?;
        Some(PaintColor::Rgb(r, g, b))
    }

    /// Canonical `#rrggbb` (lowercase) for file serialization. Theme
    /// variables serialize as their bare name (`"red"`); ANSI slots never
    /// reach this path (they save as integers).
    pub fn to_hex(&self) -> String {
        match self {
            PaintColor::Ansi(i) => format!("ansi{i}"),
            PaintColor::Theme(name) => name.clone(),
            PaintColor::Rgb(r, g, b) => format!("#{r:02x}{g:02x}{b:02x}"),
        }
    }

    /// Full SGR escape for one colored cell against `theme`
    /// (`\x1b[…m`, empty for `None`). Legacy ANSI slots keep classic
    /// symbolic codes so pasted output adapts to the viewer's terminal;
    /// theme variables and frozen RGB concretize to `38;2`/`48;2`.
    /// Prefer [`push_cell_escape`](push_cell_escape) in hot
    /// loops to avoid one `String` per color run.
    pub fn cell_escape(
        fg: &PaintColor,
        bg: &Option<PaintColor>,
        theme: &crate::theme::Theme,
    ) -> String {
        let mut buf = String::with_capacity(24);
        push_cell_escape(&mut buf, fg, bg, theme);
        buf
    }
}

// ---------------------------------------------------------------------------
// Cell
// ---------------------------------------------------------------------------

/// One painted cell.
///
/// `ch` holds a single grapheme (usually one `char`; a base char plus one
/// combining mark also round-trips). Empty / `" "` / `"\0"` all mean
/// transparent (see [`Cell::is_transparent`]). `fg` is the paint color;
/// `bg` is `None` = transparent.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Cell {
    pub ch: String,
    pub fg: PaintColor,
    pub bg: Option<PaintColor>,
}

impl Cell {
    /// Build a cell. Accepts `char`, `&str`, or `String`. Like the TS
    /// `Layer.set`, this constructor does not validate; boundary checks
    /// live in [`Cell::validate`] (called by [`load_json`] and
    /// [`save_json`]).
    pub fn new(ch: impl Into<String>, fg: PaintColor, bg: Option<PaintColor>) -> Self {
        Self {
            ch: ch.into(),
            fg,
            bg,
        }
    }

    /// The erased cell: transparent, no colors.
    pub fn erased() -> Self {
        Self {
            ch: String::new(),
            fg: PaintColor::Ansi(0),
            bg: None,
        }
    }

    /// Transparent iff `ch` is empty, a space, or NUL (model-api §3: key
    /// absent, `None`, `' '`, and `'\0'` are all transparent; space-filled
    /// and erased tails therefore export identically).
    pub fn is_transparent(&self) -> bool {
        is_transparent_ch(&self.ch)
    }

    /// Display width in terminal cells (0, 1, or 2 for well-formed cells).
    pub fn width(&self) -> usize {
        width_of(&self.ch)
    }

    /// Boundary check: colors in range, `ch` at most one spacing character
    /// (a lone base char, a wide char, or base + one combining mark).
    /// Transparent and zero-width cells are valid (they canonicalize away).
    /// Control characters (`\x1b`, `\x07`, `\n`, `\r`, …) are rejected —
    /// they would inject terminal escapes or break line-oriented exports.
    pub fn validate(&self) -> Result<(), ModelError> {
        if let PaintColor::Ansi(i) = self.fg {
            if i > 15 {
                return Err(ModelError::BadColor(format!("fg index {i}")));
            }
        }
        if let Some(PaintColor::Ansi(i)) = self.bg {
            if i > 15 {
                return Err(ModelError::BadColor(format!("bg index {i}")));
            }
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
/// `set` stores values verbatim, including transparent deletion markers
/// (TS `Layer.set` semantics — the eraser builds scratch this way). Reads
/// (`get`/`has`) and compose treat markers as transparent; [`Layer::apply`]
/// turns them into removals; [`load_json`] never stores them; [`save_json`]
/// never writes them. [`Layer::compact`] drops them on demand.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Layer {
    cells: HashMap<(i32, i32), Cell>,
}

impl Layer {
    /// Empty layer.
    pub fn new() -> Self {
        Self::default()
    }

    /// Cell at `(x, y)`, or `None` when absent **or transparent**.
    pub fn get(&self, x: i32, y: i32) -> Option<Cell> {
        self.cells.get(&(x, y)).and_then(|c| {
            if c.is_transparent() {
                None
            } else {
                Some(c.clone())
            }
        })
    }

    /// Stored cell verbatim, **including** transparent deletion markers
    /// ([`get`](Self::get) filters those out). Used by the TUI to render
    /// eraser-ghost previews over scratch layers; never used for compose.
    pub fn get_raw(&self, x: i32, y: i32) -> Option<&Cell> {
        self.cells.get(&(x, y))
    }

    /// Store a cell verbatim, including transparent deletion markers used
    /// by scratch/patch layers. (Divergence from model-api §2, see module
    /// docs.)
    pub fn set(&mut self, x: i32, y: i32, c: Cell) {
        self.cells.insert((x, y), c);
    }

    /// True when a non-transparent cell is stored at `(x, y)`.
    pub fn has(&self, x: i32, y: i32) -> bool {
        self.get(x, y).is_some()
    }

    /// Raw stored keys, **including** deletion-marker keys in scratch/patch
    /// layers (mirrors TS `map.keys()`; committed layers canonicalized by
    /// `apply`/`load_json` hold no markers).
    pub fn keys(&self) -> impl Iterator<Item = (i32, i32)> + '_ {
        self.cells.keys().copied()
    }

    /// Raw stored entries, **including** deletion markers (needed by the TUI
    /// to render eraser ghosts and by `apply` to fold deletions).
    pub fn entries(&self) -> impl Iterator<Item = ((i32, i32), Cell)> + '_ {
        self.cells.iter().map(|(k, v)| (*k, v.clone()))
    }

    /// Drop all entries (markers included).
    pub fn clear(&mut self) {
        self.cells.clear();
    }

    /// Number of raw stored entries, markers included (mirrors TS
    /// `map.size`, which is what `setScratchLayer` uses to detect a gesture
    /// start).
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

    /// Drop transparent deletion markers, restoring canonical sparse form.
    pub fn compact(&mut self) {
        self.cells.retain(|_, c| !c.is_transparent());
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
        if let Some(left) = self.cells.get(&(x - 1, y)) {
            if !left.is_transparent() && left.width() >= 2 {
                self.cells.remove(&(x - 1, y));
            }
        }
        self.cells.insert((x, y), c.clone());
        if c.width() >= 2 {
            self.cells.remove(&(x + 1, y));
        }
    }

    /// Commit semantics: fold `patch` into `self`, returning the inverse
    /// diff, or `None` when nothing changed (=> push nothing on the undo
    /// stack). Transparent patch values delete keys. A key whose composed
    /// value is unchanged (identical repaint, erasure over empty space)
    /// contributes nothing to the diff. Wide-char neighbour clearing is
    /// part of the fold and is reflected in the diff, so undo restores the
    /// exact prior state. Patch entries are applied in `(y, x)` order for
    /// determinism.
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
                affected.push((*x - 1, *y));
                if c.width() >= 2 {
                    affected.push((*x + 1, *y));
                }
            }
        }
        affected.sort_unstable();
        affected.dedup();
        let before: Vec<Option<Cell>> = affected.iter().map(|(x, y)| self.get(*x, *y)).collect();

        let mut order: Vec<(i32, i32)> = patch.cells.keys().copied().collect();
        order.sort_unstable_by_key(|(x, y)| (*y, *x));
        for (x, y) in order {
            // `set` stored the patch verbatim, so the value is normally
            // present; skip defensively instead of panicking if a patch
            // was mutated mid-commit.
            let Some(c) = patch.cells.get(&(x, y)) else {
                continue;
            };
            self.paint_one(x, y, c);
        }

        let mut undo = Layer::new();
        for ((x, y), old) in affected.into_iter().zip(before) {
            if self.get(x, y) != old {
                undo.cells.insert(
                    (x, y),
                    old.unwrap_or_else(Cell::erased),
                );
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

/// Cell bounding box: origin `(x, y)` plus size. Used for selections,
/// widget bounds, and [`export_selection`].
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

    /// Build from two corners (e.g. a rubber-band anchor and cursor),
    /// normalized so direction does not matter; both corners are inclusive,
    /// so `from_points(2, 2, 2, 2)` is a 1×1 rect.
    pub fn from_points(x0: i32, y0: i32, x1: i32, y1: i32) -> Self {
        Self {
            x: x0.min(x1),
            y: y0.min(y1),
            w: (x0 - x1).unsigned_abs() + 1,
            h: (y0 - y1).unsigned_abs() + 1,
        }
    }

    /// True when `(x, y)` lies inside (origin inclusive, far edge exclusive
    /// of `x + w` / `y + h`).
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
// Widget
// ---------------------------------------------------------------------------

/// Parametric widget stamp (plan §4.4). Schema-faithful record: `kind`,
/// `label`, and `style` are opaque strings (the schema's `style` values
/// include state words like `"checked"`, so strict enums would lose data).
/// Widgets round-trip through load/save but are NOT rendered by the model;
/// export uses the baked cells in `layers`.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct Widget {
    /// Widget kind, e.g. `"button"`, `"panel"`, `"progress"`.
    pub kind: String,
    /// Cell bounding box.
    #[serde(flatten)]
    pub rect: Rect,
    /// Display label (default `""`).
    #[serde(default)]
    pub label: String,
    /// Style variant, e.g. `"rounded"`, `"checked"` (default `""`).
    #[serde(default)]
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

/// Ordered layer stack plus grid, widgets, and preview hints.
///
/// Invariants (maintained by [`Document::new`] and [`load_json`]):
/// `layers` is non-empty and `active < layers.len()`. Mutating the public
/// fields directly can break these; prefer [`Document::set_active`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Document {
    /// Wireframe name (schema `name`).
    pub name: String,
    /// Grid size `(w, h)`; new files default to 80×24.
    pub grid: (u32, u32),
    /// Layer stack, index 0 = bottom. Defaults: `["Background", "Frames",
    /// "Text"]` (structure goes on Frames, labels on Text).
    pub layers: Vec<NamedLayer>,
    /// Index of the layer tools paint into. Serialized as the schema's
    /// `activeLayer`: saves write it, loads preserve it (clamped to the top
    /// layer when out of range, defaulting to the top when absent).
    pub active: usize,
    /// Parametric widget stamps (stored, not rendered by the model).
    pub widgets: Vec<Widget>,
    /// Dark/light canvas-background hint (chrome only, never cells).
    pub preview_dark: bool,
    /// Last-active palette tab hint (default `"outlines"`).
    pub palette_tab: String,
}

impl Document {
    /// New `w`×`h` document with empty `Background` + `Frames` + `Text`
    /// layers (painting starts on Frames), dark preview, and the `outlines`
    /// palette tab. Zero dimensions clamp to 1.
    pub fn new(name: impl Into<String>, w: u32, h: u32) -> Self {
        Self {
            name: name.into(),
            grid: (w.max(1), h.max(1)),
            layers: vec![
                NamedLayer {
                    name: "Background".to_string(),
                    visible: true,
                    layer: Layer::new(),
                },
                NamedLayer {
                    name: "Frames".to_string(),
                    visible: true,
                    layer: Layer::new(),
                },
                NamedLayer {
                    name: "Text".to_string(),
                    visible: true,
                    layer: Layer::new(),
                },
            ],
            active: 1,
            widgets: Vec::new(),
            preview_dark: true,
            palette_tab: "outlines".to_string(),
        }
    }

    /// The layer tools paint into (panics if the `layers`/`active`
    /// invariant was broken by direct field mutation; see
    /// [`Document::try_active_layer`] for the non-panicking form).
    pub fn active_layer(&self) -> &Layer {
        self.try_active_layer().expect("Document::active out of range")
    }

    /// Mutable access to the layer tools paint into (same invariant as
    /// [`Document::active_layer`]; see [`Document::try_active_layer_mut`]
    /// for the non-panicking form).
    pub fn active_layer_mut(&mut self) -> &mut Layer {
        self.try_active_layer_mut()
            .expect("Document::active out of range")
    }

    /// Non-panicking form of [`Document::active_layer`]: `None` when the
    /// `layers`/`active` invariant was broken by direct field mutation
    /// (`layers` empty or `active >= layers.len()`). Prefer this in new
    /// code; the public `layers`/`active` fields stay public only for
    /// backward compatibility.
    pub fn try_active_layer(&self) -> Option<&Layer> {
        self.layers.get(self.active).map(|nl| &nl.layer)
    }

    /// Non-panicking form of [`Document::active_layer_mut`] (see
    /// [`Document::try_active_layer`]).
    pub fn try_active_layer_mut(&mut self) -> Option<&mut Layer> {
        self.layers.get_mut(self.active).map(|nl| &mut nl.layer)
    }

    /// Select the active layer. Returns false and keeps the old layer when
    /// `idx` is out of range.
    pub fn set_active(&mut self, idx: usize) -> bool {
        if idx < self.layers.len() {
            self.active = idx;
            true
        } else {
            false
        }
    }

    /// Committed top-wins cell: topmost visible non-transparent layer cell.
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

    /// Topmost visible non-transparent cell at `(x, y)`, with `scratch`
    /// consulted above the top layer (port of TS `LayerView.get` over
    /// `[committed, scratch]`).
    pub fn compose(&self, scratch: &Layer, x: i32, y: i32) -> Option<Cell> {
        if let Some(c) = scratch.get(x, y) {
            return Some(c);
        }
        self.committed(x, y)
    }

    /// Committed top-wins cell without scratch (what exporters and the
    /// eyedropper read when no gesture is in flight).
    pub fn cell(&self, x: i32, y: i32) -> Option<Cell> {
        self.committed(x, y)
    }

    /// Full-row render helper for exporters/preview: `compose` for
    /// `x in 0..grid_w`.
    pub fn compose_row(&self, scratch: &Layer, y: i32) -> Vec<Option<Cell>> {
        let w = self.grid.0.min(i32::MAX as u32) as i32;
        (0..w).map(|x| self.compose(scratch, x, y)).collect()
    }

    /// True when `(x, y)` is the continuation guard of a wide char anchored
    /// at `(x-1, y)` in the committed view. The renderer skips guards, the
    /// cursor jumps over them, and export emits nothing for them.
    pub fn is_continuation(&self, x: i32, y: i32) -> bool {
        matches!(self.committed(x - 1, y), Some(c) if c.width() >= 2)
    }

    /// Move the cursor horizontally, skipping continuation guards.
    ///
    /// `dir` is a signed step count, not just a direction: the cursor
    /// advances one cell at a time, `|dir|` times, and each single step
    /// that lands on a continuation guard jumps one further (right steps)
    /// or back to the anchor (left steps, handled by the guard check on
    /// the landing cell). `dir == 0` stays. This keeps multi-cell jumps
    /// (e.g. `move_cursor(dx, dy)` with `|dx| > 1`) guard-correct, and
    /// `|dir| == 1` behaves exactly as before. The result is clamped to
    /// `>= 0`; the TUI clamps the upper end to its viewport. i64 math
    /// keeps extreme coords panic-free.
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

/// One undo entry: the inverse patch for a single layer plus the selection
/// captured before the gesture (port of the parallel `_undoLayers` /
/// `_undoSelections` stacks in `canvas.ts`, kept in one struct so the two
/// can never desync). Widget gestures additionally snapshot the widget
/// list so stamp/move/resize undo as one entry with their cells.
#[derive(Clone, Debug)]
pub struct HistoryEntry {
    /// Which layer the diff applies to (per-layer aware).
    pub layer_idx: usize,
    /// Inverse patch: `apply` it to undo.
    pub diff: Layer,
    /// Selection captured before the gesture (restored on undo).
    pub selection: Option<Rect>,
    /// Widget list before the gesture (`None` = untouched by it).
    pub widgets_before: Option<Vec<Widget>>,
}

/// Diff-stack undo/redo plus the live selection and the pending
/// gesture-start selection (port of `CanvasStore` undo/redo/selection).
#[derive(Clone, Debug, Default)]
pub struct History {
    undo: Vec<HistoryEntry>,
    redo: Vec<HistoryEntry>,
    pending_selection: Option<Rect>,
    selection: Option<Rect>,
}

impl History {
    /// Empty history with no selection.
    pub fn new() -> Self {
        Self::default()
    }

    /// Commit `patch` to the document's active layer, capturing the pending
    /// gesture-start selection. Returns true when a non-empty diff produced
    /// an undo entry. Always clears the redo stack, even for no-op commits
    /// (TS `commitScratch` semantics).
    pub fn commit(&mut self, doc: &mut Document, patch: &Layer) -> bool {
        let layer_idx = doc.active;
        let selection = self.pending_selection.take();
        self.commit_layer(doc, layer_idx, patch, selection)
    }

    /// Commit `patch` to one layer with an explicit selection snapshot.
    /// Cross-layer gestures commit one entry per affected layer, ordered
    /// bottom-up (model-api §5). Returns true when an entry was pushed;
    /// false (and no state touched) when `layer_idx` is out of range.
    pub fn commit_layer(
        &mut self,
        doc: &mut Document,
        layer_idx: usize,
        patch: &Layer,
        selection: Option<Rect>,
    ) -> bool {
        self.commit_full(doc, layer_idx, patch, selection, None)
    }

    /// Full commit: like [`History::commit_layer`] but additionally
    /// snapshots the widget list. `widgets_before` is the list as it was
    /// before the gesture (`None` = the gesture does not touch widgets);
    /// undo/redo swap the whole vec so stamp/move/resize are single-entry.
    pub fn commit_full(
        &mut self,
        doc: &mut Document,
        layer_idx: usize,
        patch: &Layer,
        selection: Option<Rect>,
        widgets_before: Option<Vec<Widget>>,
    ) -> bool {
        if layer_idx >= doc.layers.len() {
            return false;
        }
        let pushed = match doc.layers[layer_idx].layer.apply(patch) {
            Some(diff) => {
                self.undo.push(HistoryEntry {
                    layer_idx,
                    diff,
                    selection,
                    widgets_before,
                });
                if self.undo.len() > MAX_UNDO {
                    self.undo.drain(..self.undo.len() - MAX_UNDO);
                }
                true
            }
            // Empty cell diff but a widget change still deserves an entry
            // (e.g. a stamp whose cells matched, or a pure relabel).
            None if widgets_before.is_some() => {
                self.undo.push(HistoryEntry {
                    layer_idx,
                    diff: Layer::new(),
                    selection,
                    widgets_before,
                });
                if self.undo.len() > MAX_UNDO {
                    self.undo.drain(..self.undo.len() - MAX_UNDO);
                }
                true
            }
            None => false,
        };
        self.redo.clear();
        pushed
    }

    /// Undo the newest entry. Returns false when the stack is empty (or the
    /// entry's layer is gone, in which case the entry is kept).
    pub fn undo(&mut self, doc: &mut Document) -> bool {
        let Some(entry) = self.undo.pop() else {
            return false;
        };
        if entry.layer_idx >= doc.layers.len() {
            self.undo.push(entry);
            return false;
        }
        let redo_diff = doc.layers[entry.layer_idx]
            .layer
            .apply(&entry.diff)
            .unwrap_or_default();
        if entry.widgets_before.is_some() {
            let cur_widgets = std::mem::take(&mut doc.widgets);
            doc.widgets = entry.widgets_before.unwrap_or_default();
            self.redo.push(HistoryEntry {
                layer_idx: entry.layer_idx,
                diff: redo_diff,
                selection: self.selection,
                widgets_before: Some(cur_widgets),
            });
        } else {
            self.redo.push(HistoryEntry {
                layer_idx: entry.layer_idx,
                diff: redo_diff,
                selection: self.selection,
                widgets_before: None,
            });
        }
        self.selection = entry.selection;
        true
    }

    /// Redo the newest undone entry. Returns false when the stack is empty
    /// (or the entry's layer is gone, in which case the entry is kept).
    pub fn redo(&mut self, doc: &mut Document) -> bool {
        let Some(entry) = self.redo.pop() else {
            return false;
        };
        if entry.layer_idx >= doc.layers.len() {
            self.redo.push(entry);
            return false;
        }
        let undo_diff = doc.layers[entry.layer_idx]
            .layer
            .apply(&entry.diff)
            .unwrap_or_default();
        if entry.widgets_before.is_some() {
            let cur_widgets = std::mem::take(&mut doc.widgets);
            doc.widgets = entry.widgets_before.unwrap_or_default();
            self.undo.push(HistoryEntry {
                layer_idx: entry.layer_idx,
                diff: undo_diff,
                selection: self.selection,
                widgets_before: Some(cur_widgets),
            });
        } else {
            self.undo.push(HistoryEntry {
                layer_idx: entry.layer_idx,
                diff: undo_diff,
                selection: self.selection,
                widgets_before: None,
            });
        }
        if self.undo.len() > MAX_UNDO {
            self.undo.drain(..self.undo.len() - MAX_UNDO);
        }
        self.selection = entry.selection;
        true
    }

    /// Capture the live selection as a gesture begins (the TUI calls this
    /// when scratch goes empty → non-empty, `canvas.ts:191-199`). The next
    /// [`History::commit`] stores it in the new entry.
    pub fn set_pending_selection(&mut self, sel: Option<Rect>) {
        self.pending_selection = sel;
    }

    /// Live selection (what the select tool highlights).
    pub fn selection(&self) -> Option<Rect> {
        self.selection
    }

    /// Set the live selection.
    pub fn set_selection(&mut self, sel: Option<Rect>) {
        self.selection = sel;
    }

    /// Clear the live selection (tool switch, `select.ts:401-413`).
    pub fn clear_selection(&mut self) {
        self.selection = None;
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

/// Wire color: an ANSI index or a `#rrggbb` string (untagged, so old
/// integer-only files keep parsing). `bg` additionally allows `-1` =
/// transparent (legacy spelling, still written on save for stability).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(untagged)]
enum FileColor {
    Int(i8),
    Hex(String),
}

/// Wire cell: schema `{x, y, ch, fg, bg}`. `fg` is `0..=15` or `#rrggbb`;
/// `bg` adds `-1` = transparent. Out-of-range values become
/// [`ModelError::BadColor`] (never a bare JSON type error, never a silent
/// clamp).
#[derive(Debug, Serialize, Deserialize)]
struct FileCell {
    x: i32,
    y: i32,
    ch: String,
    fg: FileColor,
    bg: FileColor,
}

#[derive(Debug, Serialize, Deserialize)]
struct FileLayer {
    name: String,
    visible: bool,
    cells: Vec<FileCell>,
}

#[derive(Debug, Serialize, Deserialize)]
struct FileWidget {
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

/// Shadow of the on-disk schema: field order matches `schema.json`
/// (`version, name, grid, layers, widgets, preview, paletteTab,
/// activeLayer`) so saves are deterministic. Unknown keys are ignored on
/// load (forward-compat).
#[derive(Debug, Serialize, Deserialize)]
struct FileDoc {
    version: u32,
    name: String,
    grid: FileGrid,
    layers: Vec<FileLayer>,
    #[serde(default)]
    widgets: Vec<FileWidget>,
    #[serde(default)]
    preview: FilePreview,
    #[serde(default = "default_palette_tab", rename = "paletteTab")]
    palette_tab: String,
    /// Paint-target layer; absent in older files (defaults to top).
    #[serde(default, rename = "activeLayer")]
    active_layer: Option<usize>,
}

/// Single shared cell-shape validator used by [`Cell::validate`], the
/// file loader ([`file_cell_to_validated`]) and the saver
/// ([`document_to_file_doc`]).
///
/// Accepts: empty (erased), `" "`, `"\0"` (transparent spellings that
/// canonicalize away), one spacing character (width 0–2, so zero-width
/// marks are tolerated here and dropped by the caller), or a base char
/// plus one combining mark. Rejects everything else, **including control
/// characters** (`ch.is_control()`: `\x1b`, `\x07`, `\n`, `\r`, …), so
/// neither the loader nor direct construction can smuggle terminal
/// escapes into cells.
pub fn validate_cell_shape(ch: &str) -> Result<(), ModelError> {
    // Transparent spellings canonicalize away; never reject them here.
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
/// Maps `\n`/`\r` to spaces, `` ` `` to `'`, and drops any remaining
/// control characters. Idempotent.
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

fn file_fg_to_paint(fc: &FileColor) -> Result<PaintColor, ModelError> {
    match fc {
        FileColor::Int(i) if (0..=15).contains(i) => Ok(PaintColor::Ansi(*i as u8)),
        FileColor::Int(i) => Err(ModelError::BadColor(format!("fg index {i}"))),
        FileColor::Hex(s) => {
            if let Some(rgb) = PaintColor::from_hex(s) {
                Ok(rgb)
            } else {
                let lower = s.to_ascii_lowercase();
                if is_theme_name(&lower) {
                    Ok(PaintColor::Theme(lower))
                } else {
                    Err(ModelError::BadColor(format!("fg {s:?}")))
                }
            }
        }
    }
}

fn file_bg_to_paint(fc: &FileColor) -> Result<Option<PaintColor>, ModelError> {
    match fc {
        FileColor::Int(-1) => Ok(None),
        FileColor::Int(i) if (0..=15).contains(i) => Ok(Some(PaintColor::Ansi(*i as u8))),
        FileColor::Int(i) => Err(ModelError::BadColor(format!("bg index {i}"))),
        FileColor::Hex(s) => {
            if let Some(rgb) = PaintColor::from_hex(s) {
                Ok(Some(rgb))
            } else {
                let lower = s.to_ascii_lowercase();
                if is_theme_name(&lower) {
                    Ok(Some(PaintColor::Theme(lower)))
                } else {
                    Err(ModelError::BadColor(format!("bg {s:?}")))
                }
            }
        }
    }
}

fn paint_fg_to_file(fg: &PaintColor) -> FileColor {
    match fg {
        PaintColor::Ansi(i) => FileColor::Int(*i as i8),
        PaintColor::Theme(name) => FileColor::Hex(name.clone()),
        PaintColor::Rgb(..) => FileColor::Hex(fg.to_hex()),
    }
}

fn paint_bg_to_file(bg: &Option<PaintColor>) -> FileColor {
    match bg {
        // Legacy `-1` spelling: old files stay byte-stable across resaves.
        None => FileColor::Int(-1),
        Some(c) => paint_fg_to_file(c),
    }
}

fn file_cell_to_validated(fc: &FileCell) -> Result<Option<Cell>, ModelError> {
    let fg = file_fg_to_paint(&fc.fg)?;
    let bg = file_bg_to_paint(&fc.bg)?;
    validate_cell_shape(&fc.ch)?;
    // Canonicalize: transparent and zero-width entries compose identically
    // to absent, so the sparse layer simply omits them.
    if is_transparent_ch(&fc.ch) || width_of(&fc.ch) == 0 {
        return Ok(None);
    }
    Ok(Some(Cell { ch: fc.ch.clone(), fg, bg }))
}

fn file_doc_to_document(fd: FileDoc) -> Result<Document, ModelError> {
    if fd.version != FILE_VERSION {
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
    let mut widgets = Vec::with_capacity(fd.widgets.len());
    for fw in &fd.widgets {
        if fw.w == 0 || fw.h == 0 {
            return Err(ModelError::BadGeometry(format!(
                "widget {:?} is {}x{} (want >= 1x1)",
                fw.kind, fw.w, fw.h
            )));
        }
        widgets.push(Widget {
            kind: fw.kind.clone(),
            rect: Rect::new(fw.x, fw.y, fw.w, fw.h),
            label: fw.label.clone(),
            style: fw.style.clone(),
        });
    }
    // Paint-target layer: stored when present, else the top layer (older
    // files predate the field). Out-of-range values clamp to the top.
    let top = layers.len().saturating_sub(1);
    let active = fd.active_layer.map(|a| a.min(top)).unwrap_or(top);
    Ok(Document {
        name: sanitize_doc_name(&fd.name),
        grid: (fd.grid.w, fd.grid.h),
        layers,
        active,
        widgets,
        preview_dark: fd.preview.dark,
        palette_tab: fd.palette_tab,
    })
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
                fg: paint_fg_to_file(&c.fg),
                bg: paint_bg_to_file(&c.bg),
            });
        }
        layers.push(FileLayer {
            name: nl.name.clone(),
            visible: nl.visible,
            cells: out,
        });
    }
    let widgets = doc
        .widgets
        .iter()
        .map(|w| FileWidget {
            kind: w.kind.clone(),
            x: w.rect.x,
            y: w.rect.y,
            w: w.rect.w,
            h: w.rect.h,
            label: w.label.clone(),
            style: w.style.clone(),
        })
        .collect();
    Ok(FileDoc {
        version: FILE_VERSION,
        name: sanitize_doc_name(&doc.name),
        grid: FileGrid {
            w: doc.grid.0,
            h: doc.grid.1,
        },
        layers,
        widgets,
        preview: FilePreview {
            dark: doc.preview_dark,
        },
        palette_tab: doc.palette_tab.clone(),
        active_layer: Some(doc.active),
    })
}

/// Parse `.oframe` text into a [`Document`] (schema:
/// `skills/omaframe/schema.json`). See the module docs for tolerance
/// (ignored unknown keys, soft grid cap, preserved out-of-grid coords)
/// versus loud errors (version, colors, shapes).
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

/// Load a `.oframe` file from disk. Hard cutover: any other extension is
/// rejected before reading.
pub fn load_file(path: impl AsRef<Path>) -> Result<Document, ModelError> {
    let path = path.as_ref();
    let is_oframe = path
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case(FILE_EXTENSION));
    if !is_oframe {
        return Err(ModelError::BadGrid(format!(
            "not a .{FILE_EXTENSION} file: {}",
            path.display()
        )));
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

fn export_rows(doc: &Document, x0: i32, y0: i32, w: u32, h: u32) -> Vec<String> {
    // Unbounded: the canvas is infinite, `compose`/`cell` return `None`
    // outside content (rendered/exported as spaces). i64 math keeps extreme
    // coords panic-free.
    let x_end = (x0 as i64 + w as i64).min(i32::MAX as i64);
    let y_end = (y0 as i64 + h as i64).min(i32::MAX as i64);
    let mut lines = Vec::new();
    for y in y0..y_end as i32 {
        let mut line = String::new();
        for x in x0..x_end as i32 {
            // Continuation guards emit nothing: the wide anchor already
            // occupies both terminal columns.
            if doc.is_continuation(x, y) {
                continue;
            }
            match doc.cell(x, y) {
                Some(c) => line.push_str(&c.ch),
                None => line.push(' '),
            }
        }
        // Export trims trailing transparent cells per row, so space-filled
        // and erased tails export identically (asciiflow issue #211).
        line = line.trim_end_matches(' ').to_string();
        lines.push(line);
    }
    // Skip fully-empty trailing rows.
    while lines.last().is_some_and(|l| l.is_empty()) {
        lines.pop();
    }
    lines
}

fn join_lines(lines: Vec<String>) -> String {
    if lines.is_empty() {
        String::new()
    } else {
        lines.join("\n") + "\n"
    }
}

/// Bounding box of non-transparent cells in visible layers, if any.
///
/// The canvas is infinite; [`Document::grid`] is only the new-file hint and
/// the minimum export frame — never a boundary. Export expands the frame to
/// fit content but never shrinks it, so files whose content sits inside the
/// grid render byte-identically to before.
pub fn content_bounds(doc: &Document) -> Option<Rect> {
    let mut min_x = i32::MAX;
    let mut min_y = i32::MAX;
    let mut max_x = i32::MIN;
    let mut max_y = i32::MIN;
    for nl in &doc.layers {
        if !nl.visible {
            continue;
        }
        for ((x, y), c) in nl.layer.entries() {
            // Transparent and zero-width entries compose identically to
            // absent, so they never extend the bounds.
            if c.is_transparent() || c.width() == 0 {
                continue;
            }
            min_x = min_x.min(x);
            min_y = min_y.min(y);
            max_x = max_x.max(x);
            max_y = max_y.max(y);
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
/// `(x0, y0, w, h)` with `w/h >= 1` whenever the grid is non-empty.
fn export_frame(doc: &Document) -> (i32, i32, u32, u32) {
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

/// Plain-text export (`.txt`): characters only, ANSI stripped. Per row:
/// `compose` chars (`None` → `' '`), trailing spaces trimmed, fully-empty
/// trailing rows skipped. Pure of all TUI state, so snapshot tests never
/// boot Ratatui.
pub fn export_txt(doc: &Document) -> String {
    let (x0, y0, w, h) = export_frame(doc);
    join_lines(export_rows(doc, x0, y0, w, h))
}

/// Plain-text export of a selection rect (unbounded: the infinite canvas has
/// no grid to clip against; same row rules as [`export_txt`]). Used by
/// copy-selection and the CLI `--selection x,y,w,h` flag.
pub fn export_selection(doc: &Document, rect: &Rect) -> String {
    join_lines(export_rows(doc, rect.x, rect.y, rect.w, rect.h))
}

/// Plain-text export of the full grid (alias of [`export_txt`)).
pub fn render_to_text(doc: &Document) -> String {
    export_txt(doc)
}

use std::fmt::Write as _FmtWrite;

/// Classic SGR foreground code for a legacy ANSI slot (`30–37`/`90–97`)
/// as a `&'static str` — no allocation. Slots intentionally stay symbolic
/// so pasted output adapts to the viewer's own terminal palette.
fn slot_sgr_fg(i: u8) -> &'static str {
    match i {
        0 => "30",
        1 => "31",
        2 => "32",
        3 => "33",
        4 => "34",
        5 => "35",
        6 => "36",
        7 => "37",
        8 => "90",
        9 => "91",
        10 => "92",
        11 => "93",
        12 => "94",
        13 => "95",
        14 => "96",
        15 => "97",
        // Validated colors never reach here (`Cell::validate` caps at 15).
        _ => "39",
    }
}

/// Classic SGR background code for a legacy ANSI slot, or `None` for
/// transparent.
fn slot_sgr_bg(i: u8) -> &'static str {
    match i {
        0 => "40",
        1 => "41",
        2 => "42",
        3 => "43",
        4 => "44",
        5 => "45",
        6 => "46",
        7 => "47",
        8 => "100",
        9 => "101",
        10 => "102",
        11 => "103",
        12 => "104",
        13 => "105",
        14 => "106",
        15 => "107",
        _ => "49",
    }
}

/// Append one truecolor foreground code (`38;2;r;g;b`) to `buf` without
/// an intermediate `String`.
fn push_rgb_fg(buf: &mut String, (r, g, b): (u8, u8, u8)) {
    let _ = write!(buf, "38;2;{r};{g};{b}");
}

/// Append one truecolor background code (`48;2;r;g;b`) to `buf` without
/// an intermediate `String`.
fn push_rgb_bg(buf: &mut String, (r, g, b): (u8, u8, u8)) {
    let _ = write!(buf, "48;2;{r};{g};{b}");
}

/// Append one full SGR escape for a colored cell to `buf` (`\x1b[…m`),
/// writing codes directly instead of building intermediate `String`s per
/// cell. This is the allocation-free core behind
/// [`PaintColor::cell_escape`].
pub fn push_cell_escape(
    buf: &mut String,
    fg: &PaintColor,
    bg: &Option<PaintColor>,
    theme: &crate::theme::Theme,
) {
    buf.push_str("\x1b[");
    match fg {
        PaintColor::Ansi(i) => buf.push_str(slot_sgr_fg(*i)),
        other => push_rgb_fg(buf, crate::theme::resolve_rgb(other, theme)),
    }
    match bg {
        None => {}
        Some(PaintColor::Ansi(i)) => {
            buf.push(';');
            buf.push_str(slot_sgr_bg(*i));
        }
        Some(other) => {
            buf.push(';');
            push_rgb_bg(buf, crate::theme::resolve_rgb(other, theme));
        }
    }
    buf.push('m');
}

/// `.md` export: `# name` title plus a fenced `text` block. The name is
/// sanitized (see [`sanitize_doc_name`]) so neither newlines nor backticks
/// can break out of the ```` ```text ```` fence.
pub fn export_md(doc: &Document) -> String {
    format!(
        "# {}\n```text\n{}```\n",
        sanitize_doc_name(&doc.name),
        export_txt(doc)
    )
}

/// `.txt+ansi` export: like [`export_txt`] but non-transparent cells carry
/// SGR color escapes. Legacy ANSI slots keep classic symbolic codes
/// (`30–37`/`90–97`, `40–47`/`100–107`) so pasted output adapts to the
/// viewer's terminal; theme variables and frozen RGB concretize to
/// `38;2`/`48;2` against `theme`. Transparent bg emits no background code.
/// Lines are reset with `\x1b[0m` after their last colored cell.
pub fn export_ansi(doc: &Document, theme: &crate::theme::Theme) -> String {
    let (fx, fy, fw, fh) = export_frame(doc);
    export_ansi_in_rect(doc, &Rect::new(fx, fy, fw, fh), theme)
}

/// `.txt+ansi` export clipped to `rect` (unbounded like the infinite
/// canvas: no grid clip; same row rules as [`export_ansi`]). Theme
/// variables concretize against `theme`. This is the model-owned
/// implementation the CLI `--selection … --export ansi` path should call,
/// so the duplicate in `src/bin/omaframe.rs` can be deleted. Empty rects
/// export empty.
pub fn export_ansi_in_rect(
    doc: &Document,
    rect: &Rect,
    theme: &crate::theme::Theme,
) -> String {
    if rect.is_empty() {
        return String::new();
    }
    let x_end = (rect.x as i64 + rect.w as i64).min(i32::MAX as i64);
    let y_end = (rect.y as i64 + rect.h as i64).min(i32::MAX as i64);
    let mut lines = Vec::new();
    // Reused across rows: one Vec of cells per row (clones from `cell()`
    // are unavoidable) but no `String` per cell and no SGR `String` per
    // color run — escapes go straight into the line buffer.
    let mut row: Vec<Option<Cell>> = Vec::new();
    for y in rect.y..y_end as i32 {
        row.clear();
        for x in rect.x..x_end as i32 {
            // Continuation guards emit nothing: the wide anchor already
            // occupies both terminal columns.
            if doc.is_continuation(x, y) {
                continue;
            }
            row.push(doc.cell(x, y));
        }
        // Trim trailing transparent cells and empty (zero-width) tails
        // before any escape is emitted, mirroring `export_rows`.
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
        let mut cur: Option<(PaintColor, Option<PaintColor>)> = None;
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
                    let col = (c.fg, c.bg);
                    if Some(&col) != cur.as_ref() {
                        push_cell_escape(&mut line, &col.0, &col.1, theme);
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
    while lines.last().is_some_and(|l| l.is_empty()) {
        lines.pop();
    }
    join_lines(lines)
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    fn cell(ch: &str, fg: i8, bg: i8) -> Cell {
        Cell::new(
            ch,
            PaintColor::Ansi(fg as u8),
            if bg < 0 {
                None
            } else {
                Some(PaintColor::Ansi(bg as u8))
            },
        )
    }

    fn paint(doc: &mut Document, layer_idx: usize, x: i32, y: i32, ch: &str, fg: i8) -> bool {
        let mut patch = Layer::new();
        patch.set(x, y, cell(ch, fg, -1));
        let mut hist = History::new();
        hist.commit_layer(doc, layer_idx, &patch, None)
    }

    #[test]
    fn compose_top_wins() {
        let mut doc = Document::new("t", 10, 5);
        paint(&mut doc, 0, 3, 1, "a", 1);
        paint(&mut doc, 1, 3, 1, "b", 2);
        assert_eq!(doc.cell(3, 1), Some(cell("b", 2, -1)));
        // Lower layer still holds its own value underneath.
        assert_eq!(doc.layers[0].layer.get(3, 1), Some(cell("a", 1, -1)));
        // Invisible top layer shows through.
        doc.layers[1].visible = false;
        assert_eq!(doc.cell(3, 1), Some(cell("a", 1, -1)));
        // Scratch beats everything.
        let mut scratch = Layer::new();
        scratch.set(3, 1, cell("s", 3, -1));
        assert_eq!(doc.compose(&scratch, 3, 1), Some(cell("s", 3, -1)));
        // Empty spot composes to None.
        assert_eq!(doc.cell(0, 0), None);
    }

    #[test]
    fn transparency_space_and_null_show_through() {
        let mut doc = Document::new("t", 10, 5);
        paint(&mut doc, 0, 2, 2, "a", 1);
        // A space marker stored on the top layer is transparent: the bottom
        // layer shows through (markers can reach committed layers via
        // direct `set`, e.g. tool scratch folded by hand).
        doc.layers[1].layer.set(2, 2, cell(" ", 5, -1));
        assert_eq!(doc.cell(2, 2), Some(cell("a", 1, -1)));
        doc.layers[1].layer.set(2, 2, Cell::erased());
        assert_eq!(doc.cell(2, 2), Some(cell("a", 1, -1)));
        // Committing a space over the top layer's own content IS a change
        // for that layer (its cell goes away), even though the composed
        // view still shows the bottom layer.
        paint(&mut doc, 1, 2, 2, "b", 5);
        assert_eq!(doc.cell(2, 2), Some(cell("b", 5, -1)));
        let mut patch = Layer::new();
        patch.set(2, 2, cell(" ", 5, -1));
        let mut hist = History::new();
        assert!(hist.commit_layer(&mut doc, 1, &patch, None));
        assert_eq!(doc.cell(2, 2), Some(cell("a", 1, -1)));
        // Committing transparency over an already-empty spot of that layer
        // is a no-op: nothing observable changed, no undo entry.
        let mut patch2 = Layer::new();
        patch2.set(2, 2, Cell::erased());
        assert!(!hist.commit_layer(&mut doc, 1, &patch2, None));
        // Erasing the bottom layer as well leaves nothing.
        let mut patch3 = Layer::new();
        patch3.set(2, 2, Cell::erased());
        assert!(hist.commit_layer(&mut doc, 0, &patch3, None));
        assert_eq!(doc.cell(2, 2), None);
        // Cell-level transparency spellings.
        assert!(cell("", 0, -1).is_transparent());
        assert!(cell(" ", 0, -1).is_transparent());
        assert!(cell("\0", 0, -1).is_transparent());
        assert!(!cell("a", 0, -1).is_transparent());
    }

    #[test]
    fn undo_redo_round_trip() {
        let mut doc = Document::new("t", 10, 5);
        let mut hist = History::new();
        assert!(!hist.can_undo());
        assert!(!hist.can_redo());
        let mut patch = Layer::new();
        patch.set(1, 1, cell("x", 4, -1));
        assert!(hist.commit(&mut doc, &patch));
        assert_eq!(doc.cell(1, 1), Some(cell("x", 4, -1)));
        assert!(hist.can_undo());
        assert!(hist.undo(&mut doc));
        assert_eq!(doc.cell(1, 1), None);
        assert!(!hist.can_undo());
        assert!(hist.can_redo());
        assert!(hist.redo(&mut doc));
        assert_eq!(doc.cell(1, 1), Some(cell("x", 4, -1)));
        // Undo on an empty stack is a no-op returning false.
        let mut fresh = History::new();
        assert!(!fresh.undo(&mut doc));
        assert!(!fresh.redo(&mut doc));
    }

    #[test]
    fn empty_diff_is_a_no_op_but_clears_redo() {
        let mut doc = Document::new("t", 10, 5);
        let mut hist = History::new();
        let mut patch = Layer::new();
        patch.set(1, 1, cell("x", 4, -1));
        assert!(hist.commit(&mut doc, &patch));
        assert!(hist.undo(&mut doc));
        assert!(hist.can_redo());
        // Re-committing the identical cell is a no-op: no new entry ...
        let mut same = Layer::new();
        same.set(1, 1, cell("x", 4, -1));
        // (cell is currently absent after the undo, so this paints again)
        assert!(hist.commit(&mut doc, &same));
        // ... and an actually-identical repaint pushes nothing ...
        let mut same2 = Layer::new();
        same2.set(1, 1, cell("x", 4, -1));
        assert!(!hist.commit(&mut doc, &same2));
        // ... nor does erasing empty space ...
        let mut erase_empty = Layer::new();
        erase_empty.set(7, 7, Cell::erased());
        assert!(!hist.commit(&mut doc, &erase_empty));
        // ... nor does an empty patch.
        assert!(!hist.commit(&mut doc, &Layer::new()));
        assert_eq!(hist.undo_len(), 1);
        // No-op commits still clear redo (TS commitScratch semantics).
        let mut doc2 = Document::new("t", 10, 5);
        let mut h2 = History::new();
        let mut p = Layer::new();
        p.set(0, 0, cell("a", 1, -1));
        assert!(h2.commit(&mut doc2, &p));
        assert!(h2.undo(&mut doc2));
        assert!(h2.can_redo());
        assert!(!h2.commit(&mut doc2, &Layer::new()));
        assert!(!h2.can_redo());
    }

    #[test]
    fn widget_list_rides_undo_redo() {
        use crate::model::Widget;
        let mut doc = Document::new("t", 10, 5);
        let mut hist = History::new();
        assert!(doc.widgets.is_empty());
        // Stamp: cells + one widget entity in a single entry.
        let mut patch = Layer::new();
        patch.set(0, 0, cell("x", 1, -1));
        let before: Vec<Widget> = doc.widgets.clone();
        doc.widgets.push(Widget {
            kind: "button".to_string(),
            rect: Rect::new(0, 0, 6, 1),
            label: "OK".to_string(),
            style: String::new(),
        });
        assert!(hist.commit_full(&mut doc, 0, &patch, None, Some(before)));
        assert_eq!(doc.widgets.len(), 1);
        assert!(doc.cell(0, 0).is_some());
        // Undo restores cells AND empties the entity list.
        assert!(hist.undo(&mut doc));
        assert!(doc.widgets.is_empty());
        assert_eq!(doc.cell(0, 0), None);
        // Redo brings both back.
        assert!(hist.redo(&mut doc));
        assert_eq!(doc.widgets.len(), 1);
        assert_eq!(doc.widgets[0].kind, "button");
        assert!(doc.cell(0, 0).is_some());
        // Plain cell commits leave widgets_before None (untouched).
        let mut patch2 = Layer::new();
        patch2.set(1, 1, cell("y", 2, -1));
        assert!(hist.commit(&mut doc, &patch2));
        assert!(hist.undo(&mut doc));
        assert_eq!(doc.widgets.len(), 1, "cell undo keeps entities");
    }

    #[test]
    fn new_commit_clears_redo() {        let mut doc = Document::new("t", 10, 5);
        let mut hist = History::new();
        let mut p1 = Layer::new();
        p1.set(0, 0, cell("a", 1, -1));
        assert!(hist.commit(&mut doc, &p1));
        assert!(hist.undo(&mut doc));
        let mut p2 = Layer::new();
        p2.set(1, 0, cell("b", 2, -1));
        assert!(hist.commit(&mut doc, &p2));
        assert!(!hist.can_redo());
        assert!(!hist.redo(&mut doc));
    }

    #[test]
    fn undo_is_capped_at_fifty() {
        let mut doc = Document::new("t", 100, 5);
        let mut hist = History::new();
        for i in 0..55 {
            let mut p = Layer::new();
            p.set(i, 0, cell("x", 1, -1));
            assert!(hist.commit(&mut doc, &p));
        }
        assert_eq!(hist.undo_len(), MAX_UNDO);
        assert_eq!(MAX_UNDO, 50);
        for _ in 0..50 {
            assert!(hist.undo(&mut doc));
        }
        assert!(!hist.can_undo());
        // The five oldest commits were dropped, so their cells survive.
        for x in 0..5 {
            assert_eq!(doc.cell(x, 0), Some(cell("x", 1, -1)));
        }
        for x in 5..55 {
            assert_eq!(doc.cell(x, 0), None);
        }
    }

    #[test]
    fn selection_rides_along_undo_redo() {
        let mut doc = Document::new("t", 10, 10);
        let mut hist = History::new();
        let before = Rect::new(0, 0, 3, 3);
        let after = Rect::new(5, 5, 2, 2);
        let mut p = Layer::new();
        p.set(1, 1, cell("x", 1, -1));
        assert!(hist.commit_layer(&mut doc, 0, &p, Some(before)));
        hist.set_selection(Some(after));
        assert!(hist.undo(&mut doc));
        assert_eq!(hist.selection(), Some(before));
        assert!(hist.redo(&mut doc));
        assert_eq!(hist.selection(), Some(after));
        // commit() consumes the pending gesture-start selection.
        hist.set_pending_selection(Some(before));
        let mut p2 = Layer::new();
        p2.set(2, 2, cell("y", 1, -1));
        assert!(hist.commit(&mut doc, &p2));
        assert!(hist.undo(&mut doc));
        assert_eq!(hist.selection(), Some(before));
    }

    #[test]
    fn json_round_trip_preserves_everything() {
        let mut doc = Document::new("roundtrip", 20, 8);
        paint(&mut doc, 0, 2, 1, "─", 4);
        paint(&mut doc, 1, 4, 3, "O", 7);
        paint(&mut doc, 1, 5, 3, "K", 7);
        // Multi-char ch must fail validation (and therefore saving).
        doc.layers[0].layer.set(0, 0, cell("ab", 1, -1));
        assert!(save_json(&doc).is_err());
        doc.layers[0].layer.cells.remove(&(0, 0));
        doc.widgets.push(Widget {
            kind: "button".to_string(),
            rect: Rect::new(5, 2, 6, 1),
            label: "OK".to_string(),
            style: "default".to_string(),
        });
        doc.preview_dark = false;
        doc.palette_tab = "blocks".to_string();
        let saved = save_json(&doc).expect("save");
        let back = load_json(&saved).expect("load");
        assert_eq!(doc, back);
        assert_eq!(export_txt(&doc), export_txt(&back));
        // Saving twice is stable.
        assert_eq!(saved, save_json(&back).expect("resave"));
    }

    #[test]
    fn json_rejects_bad_values_loudly() {
        // Bad version.
        let err = load_json(r#"{"version":2,"name":"x","grid":{"w":5,"h":5},"layers":[]}"#)
            .expect_err("version 2 must fail");
        assert!(matches!(err, ModelError::BadVersion(2)), "got {err:?}");
        // Bad colors.
        let bad_fg = r#"{"version":1,"name":"x","grid":{"w":5,"h":5},"layers":[{"name":"l","visible":true,"cells":[{"x":0,"y":0,"ch":"a","fg":16,"bg":-1}]}]}"#;
        assert!(matches!(
            load_json(bad_fg).expect_err("fg 16 must fail"),
            ModelError::BadColor(_)
        ));
        let bad_bg = r#"{"version":1,"name":"x","grid":{"w":5,"h":5},"layers":[{"name":"l","visible":true,"cells":[{"x":0,"y":0,"ch":"a","fg":1,"bg":-2}]}]}"#;
        assert!(matches!(
            load_json(bad_bg).expect_err("bg -2 must fail"),
            ModelError::BadColor(_)
        ));
        // Multi-char ch.
        let bad_ch = r#"{"version":1,"name":"x","grid":{"w":5,"h":5},"layers":[{"name":"l","visible":true,"cells":[{"x":0,"y":0,"ch":"ab","fg":1,"bg":-1}]}]}"#;
        assert!(matches!(
            load_json(bad_ch).expect_err("multi-char must fail"),
            ModelError::BadChar(_)
        ));
        // Empty layers.
        let no_layers = r#"{"version":1,"name":"x","grid":{"w":5,"h":5},"layers":[]}"#;
        assert!(matches!(
            load_json(no_layers).expect_err("no layers must fail"),
            ModelError::BadGrid(_)
        ));
        // Unknown top-level keys are ignored (forward-compat).
        let extra = r#"{"version":1,"name":"x","grid":{"w":5,"h":5},"layers":[{"name":"l","visible":true,"cells":[]}],"futureThing":{"a":1}}"#;
        assert!(load_json(extra).is_ok());
        // Space entries load fine and compose transparent.
        let spacey = r#"{"version":1,"name":"x","grid":{"w":5,"h":5},"layers":[{"name":"l","visible":true,"cells":[{"x":1,"y":1,"ch":" ","fg":1,"bg":-1},{"x":2,"y":1,"ch":"b","fg":1,"bg":-1}]}]}"#;
        let doc = load_json(spacey).expect("space entries load");
        assert_eq!(doc.cell(1, 1), None);
        assert_eq!(doc.cell(2, 1), Some(cell("b", 1, -1)));
    }

    #[test]
    fn wide_char_width_and_guard_rules() {
        assert_eq!(width_of("漢"), 2);
        assert_eq!(width_of("─"), 1);
        assert_eq!(width_of("A"), 1);
        assert_eq!(width_of(""), 0);
        assert!(is_wide("漢"));
        assert!(!is_wide("─"));
        assert_eq!(cell("漢", 1, -1).width(), 2);

        // Paint wide, then paint on its continuation: anchor cleared.
        let mut doc = Document::new("t", 10, 5);
        let mut hist = History::new();
        let mut p = Layer::new();
        p.set(3, 1, cell("漢", 1, -1));
        assert!(hist.commit(&mut doc, &p));
        assert!(doc.is_continuation(4, 1));
        assert!(!doc.is_continuation(3, 1));
        assert_eq!(doc.cell(3, 1), Some(cell("漢", 1, -1)));
        let mut p2 = Layer::new();
        p2.set(4, 1, cell("x", 2, -1));
        assert!(hist.commit(&mut doc, &p2));
        assert_eq!(doc.cell(4, 1), Some(cell("x", 2, -1)));
        assert_eq!(doc.cell(3, 1), None);
        assert!(!doc.is_continuation(4, 1));
        // Undo restores the wide anchor exactly.
        assert!(hist.undo(&mut doc));
        assert_eq!(doc.cell(3, 1), Some(cell("漢", 1, -1)));
        assert!(doc.is_continuation(4, 1));

        // Cursor jumps over guards in both directions.
        assert_eq!(doc.cursor_step_x(2, 1, 1), 3); // onto anchor: stop
        assert_eq!(doc.cursor_step_x(3, 1, 1), 5); // onto guard: skip
        assert_eq!(doc.cursor_step_x(5, 1, -1), 3); // onto guard: back to anchor
        assert_eq!(doc.cursor_step_x(3, 1, -1), 2);
        assert_eq!(doc.cursor_step_x(0, 1, -1), 0); // clamped at 0
        assert_eq!(doc.cursor_step_x(2, 1, 0), 2);

        // Export skips the guard (no padding space).
        let txt = export_txt(&doc);
        assert!(txt.contains("漢"), "got {txt:?}");
        let row: String = txt.lines().nth(1).unwrap().to_string();
        assert_eq!(row, "   漢");
    }

    #[test]
    fn golden_demo_export_is_byte_identical() {
        let src = include_str!("../testdata/demo.oframe");
        let expected = include_str!("../testdata/demo.txt");
        let doc = load_json(src).expect("demo loads");
        assert_eq!(doc.grid, (40, 12));
        assert_eq!(doc.layers.len(), 2);
        assert_eq!(export_txt(&doc), expected);
        assert_eq!(render_to_text(&doc), expected);
        // Save -> reload keeps the export stable.
        let back = load_json(&save_json(&doc).expect("save")).expect("reload");
        assert_eq!(export_txt(&back), expected);
    }

    #[test]
    fn selection_export_clips_and_trims() {
        let doc = load_json(include_str!("../testdata/demo.oframe")).expect("demo");
        // The "Settings" title span on the top border.
        let title = export_selection(&doc, &Rect::new(6, 0, 8, 1));
        assert_eq!(title, "Settings\n");
        // A rect covering the buttons row keeps leading spaces, trims the tail.
        let buttons = export_selection(&doc, &Rect::new(0, 2, 40, 1));
        assert_eq!(buttons, "  │  [ OK ]   [ Cancel ]             │\n");
        // Fully clipped rects export empty.
        assert_eq!(export_selection(&doc, &Rect::new(100, 100, 5, 5)), "");
        assert_eq!(export_selection(&doc, &Rect::new(0, 0, 0, 5)), "");
    }

    #[test]
    fn content_bounds_and_expanded_export_frame() {
        let mut doc = Document::new("t", 80, 24);
        assert_eq!(content_bounds(&doc), None);
        // Content inside the grid: frame is the grid (golden-compatible).
        doc.active_layer_mut().set(2, 3, cell("x", 7, -1));
        assert_eq!(
            content_bounds(&doc),
            Some(Rect::new(2, 3, 1, 1))
        );
        // Content beyond (and before) the grid expands the export frame.
        doc.active_layer_mut().set(100, 50, cell("y", 7, -1));
        doc.active_layer_mut().set(-4, -2, cell("z", 7, -1));
        let b = content_bounds(&doc).expect("bounds");
        assert_eq!((b.x, b.y), (-4, -2));
        let txt = export_txt(&doc);
        let lines: Vec<&str> = txt.lines().collect();
        assert_eq!(lines.len(), 53, "rows -2..=50");
        assert!(lines[0].starts_with("z"), "negative-origin row exports");
        assert!(lines[52].ends_with('y'), "far cell exports past grid");
        // Hidden layers don't count.
        for nl in &mut doc.layers {
            nl.visible = false;
        }
        assert_eq!(content_bounds(&doc), None);
    }

    #[test]
    fn truecolor_hex_round_trip_and_sgr() {
        assert_eq!(
            PaintColor::from_hex("#ff004d"),
            Some(PaintColor::Rgb(0xff, 0, 0x4d))
        );
        assert_eq!(
            PaintColor::from_hex("00e436"),
            Some(PaintColor::Rgb(0, 0xe4, 0x36))
        );
        assert_eq!(PaintColor::from_hex("nope"), None);
        assert_eq!(PaintColor::from_hex("#12345"), None);
        // Hex cells round-trip through JSON.
        let mut doc = Document::new("rgb", 10, 5);
        doc.active_layer_mut().set(
            1,
            1,
            Cell::new("x", PaintColor::Rgb(1, 2, 3), Some(PaintColor::Rgb(4, 5, 6))),
        );
        doc.active_layer_mut()
            .set(2, 1, Cell::new("y", PaintColor::Ansi(9), None));
        let saved = save_json(&doc).expect("save");
        assert!(saved.contains("#010203"), "fg hex in file:\n{saved}");
        assert!(saved.contains("#040506"), "bg hex in file:\n{saved}");
        let back = load_json(&saved).expect("load");
        assert_eq!(doc, back);
        // SGR: truecolor uses 38;2/48;2, ANSI keeps classic codes.
        let ansi = export_ansi(&back, &crate::theme::defaults());
        assert!(ansi.contains("\x1b[38;2;1;2;3;48;2;4;5;6m"), "rgb escapes: {ansi:?}");
        assert!(ansi.contains("\x1b[91m"), "ansi bright fg: {ansi:?}");
        // Legacy -1 bg still loads as transparent; hex garbage fails loud.
        let legacy = r#"{"version":1,"name":"x","grid":{"w":5,"h":5},"layers":[{"name":"l","visible":true,"cells":[{"x":0,"y":0,"ch":"a","fg":1,"bg":-1}]}]}"#;
        let doc = load_json(legacy).expect("legacy loads");
        assert_eq!(doc.cell(0, 0).unwrap().bg, None);
        let bad_hex = r##"{"version":1,"name":"x","grid":{"w":5,"h":5},"layers":[{"name":"l","visible":true,"cells":[{"x":0,"y":0,"ch":"a","fg":"#zzzzzz","bg":-1}]}]}"##;
        assert!(matches!(
            load_json(bad_hex).expect_err("bad hex must fail"),
            ModelError::BadColor(_)
        ));
    }

    #[test]
    fn theme_variables_round_trip_and_concretize() {
        use crate::theme;
        // Bare names load as live variables (case-insensitive on input).
        let named = r#"{"version":1,"name":"x","grid":{"w":5,"h":5},"layers":[{"name":"l","visible":true,"cells":[{"x":0,"y":0,"ch":"a","fg":"RED","bg":"background"}]}]}"#;
        let doc = load_json(named).expect("names load");
        assert_eq!(
            doc.cell(0, 0).unwrap().fg,
            PaintColor::Theme("red".to_string())
        );
        assert_eq!(
            doc.cell(0, 0).unwrap().bg,
            Some(PaintColor::Theme("background".to_string()))
        );
        // Round-trip preserves the variable spellings.
        let saved = save_json(&doc).expect("save");
        assert!(saved.contains("\"red\""), "fg name in file:\n{saved}");
        assert!(saved.contains("\"background\""), "bg name in file:\n{saved}");
        assert_eq!(load_json(&saved).expect("reload"), doc);
        // Export concretizes against the given theme…
        let theme = theme::from_toml_str("red = \"#112233\"\nbackground = \"#445566\"\n");
        let ansi = export_ansi(&doc, &theme);
        assert!(
            ansi.contains("\x1b[38;2;17;34;51;48;2;68;85;102m"),
            "concretized: {ansi:?}"
        );
        // …so a theme switch re-tints the same file.
        let theme2 = theme::from_toml_str("red = \"#000001\"\nbackground = \"#000002\"\n");
        let ansi2 = export_ansi(&doc, &theme2);
        assert_ne!(ansi, ansi2);
        assert!(ansi2.contains("\x1b[38;2;0;0;1;48;2;0;0;2m"));
        // Garbage names fail loud, not silent.
        let bad = r#"{"version":1,"name":"x","grid":{"w":5,"h":5},"layers":[{"name":"l","visible":true,"cells":[{"x":0,"y":0,"ch":"a","fg":"not a color!","bg":-1}]}]}"#;
        assert!(matches!(
            load_json(bad).expect_err("bad name must fail"),
            ModelError::BadColor(_)
        ));
    }

    #[test]
    fn markdown_export_wraps_txt() {
        let doc = load_json(include_str!("../testdata/demo.oframe")).expect("demo");
        let md = export_md(&doc);
        assert!(md.starts_with("# settings-panel\n```text\n"));
        assert!(md.ends_with("```\n"));
        assert!(md.contains("Settings"));
    }

    #[test]
    fn ansi_export_strips_back_to_txt() {
        let doc = load_json(include_str!("../testdata/demo.oframe")).expect("demo");
        let ansi = export_ansi(&doc, &crate::theme::defaults());
        assert!(ansi.contains("\x1b["), "expected SGR codes");
        // Strip SGR sequences; what remains must equal plain export.
        let mut stripped = String::new();
        let mut chars = ansi.chars();
        while let Some(c) = chars.next() {
            if c == '\x1b' {
                assert_eq!(chars.next(), Some('['));
                for c2 in chars.by_ref() {
                    if c2 == 'm' {
                        break;
                    }
                }
            } else {
                stripped.push(c);
            }
        }
        assert_eq!(stripped, export_txt(&doc));
    }

    #[test]
    fn rect_helpers() {
        let r = Rect::from_points(5, 5, 2, 2);
        assert_eq!(r, Rect::new(2, 2, 4, 4));
        assert!(r.contains(2, 2));
        assert!(r.contains(5, 5));
        assert!(!r.contains(6, 2));
        assert!(!r.contains(1, 2));
        assert!(Rect::new(0, 0, 0, 3).is_empty());
        assert!(!r.is_empty());
    }

    #[test]
    fn cursor_step_x_handles_multi_cell_jumps() {
        let mut doc = Document::new("t", 10, 5);
        let mut hist = History::new();
        let mut p = Layer::new();
        p.set(3, 1, cell("漢", 1, -1));
        assert!(hist.commit(&mut doc, &p));
        // Single steps behave as before.
        assert_eq!(doc.cursor_step_x(2, 1, 1), 3);
        assert_eq!(doc.cursor_step_x(3, 1, 1), 5);
        assert_eq!(doc.cursor_step_x(5, 1, -1), 3);
        // Multi-cell jumps skip the guard instead of landing on it.
        assert_eq!(doc.cursor_step_x(2, 1, 2), 5);
        assert_eq!(doc.cursor_step_x(2, 1, 3), 6);
        assert_eq!(doc.cursor_step_x(6, 1, -2), 3);
        assert_eq!(doc.cursor_step_x(6, 1, -3), 2);
        // Zero stays; negative results clamp to 0.
        assert_eq!(doc.cursor_step_x(4, 1, 0), 4);
        assert_eq!(doc.cursor_step_x(1, 1, -5), 0);
    }

    #[test]
    fn try_active_layer_returns_none_on_broken_invariant() {
        let mut doc = Document::new("t", 10, 5);
        assert!(doc.try_active_layer().is_some());
        assert!(doc.try_active_layer_mut().is_some());
        doc.active = 99;
        assert!(doc.try_active_layer().is_none());
        assert!(doc.try_active_layer_mut().is_none());
        doc.active = 0;
        doc.layers.clear();
        assert!(doc.try_active_layer().is_none());
    }

    #[test]
    fn active_layer_round_trips_and_clamps() {
        let mut doc = Document::new("t", 10, 5);
        assert!(doc.set_active(2));
        let saved = save_json(&doc).expect("save");
        assert!(saved.contains("\"activeLayer\""), "file:\n{saved}");
        let back = load_json(&saved).expect("load");
        assert_eq!(back.active, 2);
        // Out-of-range values clamp to the top layer instead of failing.
        let clamped = load_json(
            r#"{"version":1,"name":"x","grid":{"w":5,"h":5},"layers":[{"name":"l","visible":true,"cells":[]}],"activeLayer":99}"#,
        )
        .expect("clamped load");
        assert_eq!(clamped.active, 0);
        // Absent field defaults to the top layer.
        let absent = load_json(
            r#"{"version":1,"name":"x","grid":{"w":5,"h":5},"layers":[{"name":"a","visible":true,"cells":[]},{"name":"b","visible":true,"cells":[]}]}"#,
        )
        .expect("absent load");
        assert_eq!(absent.active, 1);
    }

    #[test]
    fn content_bounds_ignores_zero_width_cells() {
        let mut doc = Document::new("t", 80, 24);
        // Zero-width mark stored directly: no bounds on its own.
        doc.layers[0]
            .layer
            .set(10, 10, Cell::new("\u{301}", PaintColor::Ansi(1), None));
        assert_eq!(content_bounds(&doc), None);
        // …and it never extends real content bounds.
        doc.active_layer_mut().set(2, 3, cell("x", 7, -1));
        assert_eq!(
            content_bounds(&doc),
            Some(Rect::new(2, 3, 1, 1)),
            "zero-width cell must not stretch bounds"
        );
    }

    #[test]
    fn control_chars_are_rejected() {
        // Direct validation rejects ESC, BEL, newline, CR.
        for bad in ["\x1b", "\x07", "\n", "\r", "a\x1b", "\x1b[31m"] {
            assert!(
                Cell::new(bad, PaintColor::Ansi(1), None).validate().is_err(),
                "{bad:?} must fail validation"
            );
            assert!(
                validate_cell_shape(bad).is_err(),
                "{bad:?} must fail the shared validator"
            );
        }
        // …and files carrying them fail loudly instead of loading.
        let esc_json = "{\"version\":1,\"name\":\"x\",\"grid\":{\"w\":5,\"h\":5},\"layers\":[{\"name\":\"l\",\"visible\":true,\"cells\":[{\"x\":0,\"y\":0,\"ch\":\"\\u001b\",\"fg\":1,\"bg\":-1}]}]}";
        assert!(matches!(
            load_json(esc_json).expect_err("ESC cell must fail"),
            ModelError::BadChar(_)
        ));
        // The transparent spellings still validate (they canonicalize away).
        for ok in ["", " ", "\0"] {
            assert!(validate_cell_shape(ok).is_ok(), "{ok:?} stays valid");
            assert!(Cell::new(ok, PaintColor::Ansi(1), None).validate().is_ok());
        }
        // The shared validator is the single choke point: save rejects a
        // control char smuggled in via direct `set`.
        let mut doc = Document::new("t", 10, 5);
        doc.layers[0]
            .layer
            .set(0, 0, Cell::new("\x07", PaintColor::Ansi(1), None));
        assert!(save_json(&doc).is_err());
    }

    #[test]
    fn doc_name_is_sanitized_on_load_and_export() {
        let doc = load_json(
            "{\"version\":1,\"name\":\"evil ```\\nname`\",\"grid\":{\"w\":5,\"h\":5},\"layers\":[{\"name\":\"l\",\"visible\":true,\"cells\":[]}]}",
        )
        .expect("load");
        assert!(!doc.name.contains("```"), "got {:?}", doc.name);
        assert!(!doc.name.contains('\n'), "got {:?}", doc.name);
        // Sanitized names cannot break out of the md fence.
        let md = export_md(&doc);
        assert_eq!(md.matches("```").count(), 2, "fence intact: {md:?}");
        assert!(md.starts_with("# "));
        // Save path sanitizes too, and sanitize is idempotent.
        let resaved = save_json(&doc).expect("save");
        assert!(!resaved.contains("```"));
        assert_eq!(sanitize_doc_name(&doc.name), doc.name);
        assert_eq!(sanitize_doc_name("a`b\nc\rd\x01e"), "a'b c de");
    }

    #[test]
    fn ansi_in_rect_matches_full_export_and_clips() {
        let doc = load_json(include_str!("../testdata/demo.oframe")).expect("demo");
        let theme = crate::theme::defaults();
        // Full-frame rect export equals the existing whole-doc export.
        let (fx, fy, fw, fh) = super::export_frame(&doc);
        let full = export_ansi(&doc, &theme);
        assert_eq!(
            export_ansi_in_rect(&doc, &Rect::new(fx, fy, fw, fh), &theme),
            full
        );
        // Selection rects match the CLI's former duplicate semantics: the
        // title span exports bare, and stripping SGR yields plain text.
        let rect = Rect::new(6, 0, 8, 1);
        let ansi_sel = export_ansi_in_rect(&doc, &rect, &theme);
        assert!(ansi_sel.contains("Settings"), "got {ansi_sel:?}");
        let stripped: String = {
            let mut out = String::new();
            let mut chars = ansi_sel.chars();
            while let Some(c) = chars.next() {
                if c == '\x1b' {
                    assert_eq!(chars.next(), Some('['));
                    for c2 in chars.by_ref() {
                        if c2 == 'm' {
                            break;
                        }
                    }
                } else {
                    out.push(c);
                }
            }
            out
        };
        assert_eq!(stripped, export_selection(&doc, &rect));
        // Empty rects export empty (mirrors the CLI guard).
        assert_eq!(
            export_ansi_in_rect(&doc, &Rect::new(0, 0, 0, 5), &theme),
            ""
        );
    }

    #[test]
    fn sgr_helpers_emit_classic_codes_without_alloc_per_cell() {
        assert_eq!(super::slot_sgr_fg(0), "30");
        assert_eq!(super::slot_sgr_fg(7), "37");
        assert_eq!(super::slot_sgr_fg(8), "90");
        assert_eq!(super::slot_sgr_fg(15), "97");
        assert_eq!(super::slot_sgr_bg(0), "40");
        assert_eq!(super::slot_sgr_bg(15), "107");
        // push_cell_escape matches cell_escape byte-for-byte.
        let theme = crate::theme::defaults();
        let fg = PaintColor::Ansi(9);
        let bg = Some(PaintColor::Ansi(2));
        let mut buf = String::new();
        super::push_cell_escape(&mut buf, &fg, &bg, &theme);
        assert_eq!(buf, PaintColor::cell_escape(&fg, &bg, &theme));
        assert_eq!(buf, "\x1b[91;42m");
    }

    #[test]
    fn soft_grid_cap_is_advisory_only() {
        assert!(super::exceeds_soft_grid_cap(501, 24));
        assert!(super::exceeds_soft_grid_cap(80, 201));
        assert!(!super::exceeds_soft_grid_cap(80, 24));
        // Oversized grids still load (viewport clips at render).
        let big = load_json(
            r#"{"version":1,"name":"x","grid":{"w":600,"h":300},"layers":[{"name":"l","visible":true,"cells":[]}]}"#,
        )
        .expect("oversized grid loads");
        assert_eq!(big.grid, (600, 300));
    }
}
