# Model API

The document model in `src/model.rs`: cells, layers, compose, undo,
unicode width, the `.oframe` schema and text export.

## 1. Core types

```rust
/// One painted cell. `Cell::erased()` (empty `ch`) == transparent (§3).
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Cell {
    // One grapheme: a single char, a wide char, or a base char plus one
    // combining mark. `""` / `" "` / `"\0"` mean transparent.
    pub ch: String,
    pub fg: PaintColor,
    pub bg: Option<PaintColor>, // None = transparent
    pub bold: bool,
    pub italic: bool,
}

/// A live Omarchy theme variable (`"red"`, `"foreground"`, `"accent"`, …),
/// resolved against the current theme at render/export so the wireframe
/// re-tints on theme switch.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum PaintColor {
    Theme(String), // lowercase theme variable name
}

/// Sparse layer: only non-transparent cells stored.
#[derive(Clone, Default, Debug)]
pub struct Layer {
    cells: HashMap<(i32, i32), Cell>,
}

/// Ordered stack, index 0 = bottom.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Document {
    pub name: String,
    pub grid: (u32, u32),        // (w, h); new files default 80x24
    pub layers: Vec<NamedLayer>, // >= 1
    active: usize,               // private; read with active()
    pub widgets: Vec<Widget>,    // parametric stamps (§6)
    pub preview_dark: bool,      // background-surface hint, never cells
    pub palette_tab: String,     // last-active tab id, informative
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NamedLayer {
    pub name: String,
    pub visible: bool,
    pub layer: Layer,
}
```

`Document::new` creates `Background` / `Frames` / `Text` with `Frames`
active (index 1). `active` is private: `active()` clamps the reported index,
`set_active()` clamps the write, and `active_layer()`/`active_layer_mut()`
never panic. `layers` stays public; every add/remove/reorder path clamps the
active index through `set_active`.

Validation: `fg` is a theme variable name (`[a-z][a-z0-9_]*`); `bg` is the
same or transparent (`None`, written as `null`); `ch` is at most one spacing
character (a lone base/wide char, or base + one combining mark). Legacy v1
integer slots are converted on load. Hex colours and invalid names are a loud
error, never a silent clamp.

## 2. Layer ops

```rust
impl Layer {
    pub fn get(&self, x: i32, y: i32) -> Option<Cell>;   // None = absent OR transparent
    pub fn get_raw(&self, x: i32, y: i32) -> Option<&Cell>; // markers included
    pub fn set(&mut self, x: i32, y: i32, c: Cell);      // stores verbatim
    pub fn has(&self, x: i32, y: i32) -> bool;
    pub fn keys(&self) -> impl Iterator<Item = (i32, i32)> + '_;
    pub fn entries(&self) -> impl Iterator<Item = ((i32,i32), Cell)> + '_;
    pub fn len(&self) -> usize;                         // raw entries, markers incl.
    pub fn clear(&mut self);
    pub fn compact(&mut self);                          // drop transparent markers
    pub fn set_from(&mut self, other: &Layer);          // merge raw entries
    pub fn apply(&mut self, patch: &Layer) -> Option<Layer>;
}
```

`set` stores cells verbatim, including transparent deletion markers, so the
eraser can build scratch layers this way. Committed layers stay sparse
because `apply` turns transparent patch values into key removals and load
drops transparent entries. `get` / `has` / compose filter markers out;
`keys` / `entries` / `len` count raw entries.

`apply` is the undo atom: fold `patch` into the layer and return the inverse
diff of every key whose value changed (patch keys plus the one-step
neighbours a wide-char paint can clear). `None` means nothing changed, so no
undo entry is pushed. Patch entries are applied in `(y, x)` order.

## 3. Transparency

A composed cell is transparent iff the key is absent or `ch` is empty, space
or NUL. Consequences:

- Eraser writes `Cell::erased()` (key removal).
- Text backspace and delete write `Cell::erased()`.
- Export trims trailing transparent cells per row, so space-filled and
  erased tails export identically.

## 4. Compose — top-wins

```rust
impl Document {
    pub fn compose(&self, scratch: &Layer, x: i32, y: i32) -> Option<Cell>;
    pub fn cell(&self, x: i32, y: i32) -> Option<Cell>; // committed only
}
```

Order: `layers[0]` bottom → top layer → `scratch` topmost. Invisible layers
are skipped. The first non-transparent cell from the top wins. There are no
blend modes.

## 5. Undo

```rust
pub struct HistoryEntry {
    pub diffs: Vec<(usize, Layer)>,   // inverse patches, one per touched layer
    pub selection: Sel,               // pre-gesture selection (same value)
    pub widgets_before: Option<Vec<Widget>>,
    pub layers_before: Option<(Vec<NamedLayer>, usize)>,
}

pub struct History {
    undo: Vec<HistoryEntry>,          // capped at 50 (MAX_UNDO)
    redo: Vec<HistoryEntry>,
    pending_selection: Sel,
    selection: Sel,
    generation: u64,                  // bumped on commit/undo/redo
}
```

- `commit(doc, patch)` commits to the active layer.
- `commit_layer(doc, idx, patch, selection)` commits to one layer.
- `commit_multi(doc, patches, selection, widgets_before)` commits one patch
  per layer as a single entry (a move can span layers).
- `commit_full(..., widgets_before)` is the one-layer form and also snapshots
  the widget list.
- `commit_structure(doc, layers_before, active_before, selection)` records a
  whole-stack change (layer add/delete/rename/reorder) with an empty diff.
- `generation()` is the cheap invalidation key for derived state that scans
  the document (the select-tool hover pick); `touch()` bumps it for structural
  toggles that change what is drawn without an undo entry (layer visibility).

Rules: an entry is pushed only when the diff is non-empty — except a widget
change with identical cells, which still needs an entry. Any commit clears
redo, even a no-op one. The stack is truncated to 50 (`drain(..len-50)`).
Undo restores the captured selection, widgets and stack. `selection` is a
`Sel` (a set of entities/loose cells, see `tools-spec.md` §7), so a set never
widens into its bbox across an undo.

```rust
pub enum Sel { None, Set(Vec<Ent>) }
pub enum Ent {
    Box { layer: usize, rect: Rect },
    Word { layer: usize, rect: Rect },
    Line { layer: usize, cells: Vec<(i32, i32)> },
    Widget { idx: usize, rect: Rect },
    Cells { layer: usize, cells: Vec<(i32, i32)> },
}
```

## 6. Widgets

```rust
#[derive(Clone, Debug)]
pub struct Widget {
    pub kind: String,   // e.g. "button", "panel" (opaque strings: a style
    pub rect: Rect,     //   may be a state word like "checked")
    pub label: String,
    pub style: String,
}
```

Widgets are parametric entities stored in `widgets[]`, but the model does not
render them: a stamp bakes its cells into the **active document layer**, and
export reads those cells. Moving a widget translates its baked cells and its
`widgets[]` rect in one undo entry. Resizing re-bakes it into the same layer:
the old bake is erased cell-by-cell (only cells still matching the old bake,
so unrelated hand edits survive) and the new bake painted in the widget's own
colours, again with the rect update in the same entry. Zero-size widgets are
a loud load error.

## 7. Unicode width

- Width comes from the `unicode-width` crate: 0, 1 or 2 cells.
- A width-2 glyph lives at its anchor; `Document::is_continuation(x, y)` is
  derived from the committed view, not stored. Renderers skip the guard,
  the cursor steps over it, and export emits nothing for it.
- `Layer` painting maintains the invariant: a paint landing on a
  continuation guard clears the wide anchor to its left; a wide paint clears
  the cell it covers to its right. Last writer wins.
- The loader feeds cells through the same paint path, so overlapping wide
  anchors resolve in file order without orphans.
- Zero-width cells are not stored.

## 8. `.oframe` schema

```jsonc
{
  "version": 2,
  "name": "settings-screen",
  "grid": { "w": 80, "h": 24 },
  "layers": [
    { "name": "Background", "visible": true, "cells": [] },
    { "name": "Frames", "visible": true,
      "cells": [{ "x": 2, "y": 1, "ch": "╭", "fg": "blue", "bg": null }] },
    { "name": "Text", "visible": true, "cells": [] }
  ],
  "widgets": [
    { "kind": "button", "x": 4, "y": 5, "w": 8, "h": 1,
      "label": "OK", "style": "default" }
  ],
  "preview": { "dark": true },
  "paletteTab": "basic",
  "activeLayer": 1
}
```

Field rules:

- `version` is `2` when written; `1` and `2` load. A v1 file's integer colour
  slots convert to exact theme names on load, and the next save writes v2.
  Any other version is a loud error.
- `grid.w`/`grid.h` must be at least 1. `500×200` is an advisory soft cap
  only: larger grids load and clip at render.
- `fg` is a theme variable name; `bg` is a theme variable name or `null` for
  transparent. v1 integer slots `0–15` and `bg: -1` are legacy-on-read only.
  Hex colours are rejected (theme colours resolve live, so a frozen value has
  no faithful match). Invalid colours and multi-character cells are loud
  errors.
- `cells` order is insignificant except that duplicate `(x, y)` and
  overlapping wide anchors resolve last-wins in file order. Transparent and
  zero-width entries are dropped on load (they compose as absent).
- `widgets` is optional (default `[]`). `preview` and `paletteTab` are
  optional hints. `activeLayer` is optional (absent means the top layer;
  out-of-range clamps to the top; saves always write it).
- Unknown top-level keys are ignored for forward compatibility.
- Out-of-grid and negative coordinates are preserved on load; the viewport
  clips at render. Nothing is clamped into the grid.
- Writes are canonical: schema field order, cells sorted by `(y, x)`.

File ops are explicit save anywhere (Ctrl-S / menu Save / Save As); there is
no autosave. The `.oframe` extension is enforced before reading.

## 9. Export

The canvas is infinite: the export frame is `Document.grid` expanded to the
content bounds, never shrunk below it.

- `.txt` (`export_txt`): for each row in the frame, compose each column
  (`None` → space), emit nothing for a wide char's continuation guard, trim
  trailing spaces, and drop fully empty trailing rows. No ANSI.
- `.md` (`export_md`): `# name` plus a fenced `text` block of the same text.
- `.ansi` (`export_ansi`): the same text with SGR escapes. Theme variables
  concretize to `38;2`/`48;2` against the selected theme (defaults, live, or
  `--theme PATH`). Clipboards prefer `wl-copy` and fall back to OSC52.
- `export_selection(doc, rect)` uses the same row rules and does not clip to
  the grid.

`EXPORT_MAX_CELLS` bounds a single export walk. The CLI checks it up front
and fails loudly; the in-app exporters clamp.

Snapshot tests: `testdata/*.oframe → expected/*.txt` golden files.
`export_txt(&Document) -> String` is pure of TUI state, so tests never boot
Ratatui.
