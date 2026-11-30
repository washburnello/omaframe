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
    pub widgets: Vec<WidgetInstance>, // live objects in z-order (§6)
    pub styles: BTreeMap<String, Style>, // embedded non-built-in style defs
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
    pub fn compose_with(&self, overlays: &[Layer], scratch: &Layer, x, y) -> Option<Cell>;
    pub fn cell(&self, x: i32, y: i32) -> Option<Cell>; // committed only
    pub fn cell_with(&self, overlays: &[Layer], x: i32, y: i32) -> Option<Cell>;
}
```

Order: `layers[0]` bottom → top layer → `scratch` topmost. Invisible layers
are skipped. The first non-transparent cell from the top wins. There are no
blend modes.

Widget art is a derived overlay: `widgets::render(doc)` builds one `Layer`
per document layer, and `*_with` inserts it under that layer's own cells and
above the layer beneath (hand paint wins over a widget). The TUI caches the
overlay on the history generation plus a live resize preview; exporters build
it per call. Widget art is never stored in `layers`.

## 5. Undo

```rust
pub struct HistoryEntry {
    pub diffs: Vec<(usize, Layer)>,   // inverse patches, one per touched layer
    pub selection: Sel,               // pre-gesture selection (same value)
    pub widgets_before: Option<Vec<WidgetInstance>>,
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
  whole-stack change (layer add/delete/rename/reorder) with an empty diff;
  `commit_structure_full` also snapshots the widget list (layer delete/reorder
  remap or drop widgets, so their indices must revert with the stack).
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
    Widget { id: u32, rect: Rect },
    Cells { layer: usize, cells: Vec<(i32, i32)> },
}
```

## 6. Widgets

```rust
pub struct WidgetInstance {
    pub id: u32,                          // stable, unique in the doc
    pub kind: String,                     // registry key ("button", "window", …)
    pub layer: usize,                     // runtime index; persisted by name
    pub rect: Rect,
    pub props: BTreeMap<String, PropValue>,  // kind fields + fg/bg
    pub roles: BTreeMap<String, String>,     // role -> theme-name overrides
    pub parent: Option<u32>,                 // container id; must precede it
    pub style_set: String,                   // widget style name; "omarchy" default
}

pub enum PropValue {
    Bool(bool),
    Int(i64),
    Text(String),
    List(Vec<PropValue>),                    // strings or records
    Record(BTreeMap<String, PropValue>),
}
```

Widgets are live objects in `widgets[]`, in z-order (a child always follows
its parent). Their art is rendered at compose time from the kind registry in
`src/widgets/` and is never written into layers.

- **Kinds.** The 24-kind kit: `window`, `dialog`, `tabs`, `group` (containers);
  `list`, `table`, `tree`, `menu`, `menubar`, `statusbar`, `keyhints`,
  `breadcrumb` (data); `input`, `button`, `checkbox`, `radio`, `toggle`,
  `dropdown`, `slider`, `progress`, `sparkline`, `spinner`, `scrollbar`,
  `divider` (controls). `panel` loads as `window` (its `style` becomes
  `border`); `close` loads as `button` with `{label:"X", style:"compact"}`.
- **Schema.** Each kind declares `fields: &[Field { key, label, ty, default }]`
  in `widgets/schema.rs`, with `ty` one of `Text`, `Int{min,max}`,
  `Enum(&[..])`, `Bool`, or `List(Text | Int | Record(cols) | TextOrRecord)`.
  `normalize_props` fills missing fields with defaults, replaces wrong types
  with the default, clamps integers, truncates lists at 4096 and keeps unknown
  keys (ignored). It runs on load and on stamp, so renderers never see a
  missing or mistyped field. Legacy aliases (`on` for radio, `ascii` for a
  style, `style` for a window border) are translated first.
- **Skins and roles.** `widgets/skin.rs` holds `Skin { glyphs, roles }` and
  `Style { name, skins, roles, widgets }`. The built-in `omarchy` style
  keeps the historic glyphs and colours them like a real TUI: muted borders,
  accent titles, accent selection bars. Renderers read every glyph from the
  skin and every colour from a role. Resolution is instance `roles` → kind
  skin → style roles → kind default roles → `foreground`; `props.fg` paints
  body text and `props.bg` paints the whole background. `cells_for_style` and
  `widget_cells_styled` take an explicit `Style`.
- **Freeform widgets.** `widgets/freeform.rs` defines `FreeformDef`
  (`category`, `size`, `cells`, `repeat_rows`, `repeat_cols`, `slots`) and
  the stretch renderer. A style's `widgets` map owns them; an instance kind
  `custom:<name>` resolves there, so its art and slot defaults never leave
  the style. `render` uses the drawn cell inks directly (no roles).
- **Styles.** `widgets/style.rs` defines `StyleDef` (override-only on-disk
  shape), `StyleLibrary` (`~/.config/omaframe/styles/*.json`, rescanned on
  startup and picker/browser open) and `StyleSource`. Each instance's
  `style_set` resolves **document `styles` map → library → built-in
  `omarchy`**; missing/empty means `omarchy`. Stamping copies the picker
  style's full definition into `doc.styles`; on save every non-built-in style
  an instance uses is embedded under the top-level `styles` map. Exports
  resolve embedded styles only. `widgets::render_with_library` is the app
  path; `widgets::render` is the hermetic document path.
- History entries also snapshot `styles_before` for the
  `update widget styles from library` action (`History::commit_styles`).
- A stamp creates one instance on the active layer and, when a container
  (`window`, `dialog`, `tabs`, `group`) on that layer fully contains its rect,
  sets `parent` to the innermost such container. One undo entry.
- Moving a selected widget translates its rect and every descendant's rect in
  the same entry. Resizing changes only the object's rect (a parent's frame
  re-renders; children keep absolute rects). Single-row kinds resize
  horizontally only.
- Deleting or flattening a parent takes its whole family with it.
- `widgets::flatten_patches` bakes art into layer cells; the editor commits
  those patches and the widget-list snapshot as one entry, so undo restores
  both. The CLI exposes the same operation as `--flatten`.
- The eraser only deletes layer cells; widget art survives and the status line
  suggests selecting and deleting or flattening.
- `Ent::Widget { id, rect }` references the stable id, so undo/redo and
  pruning can never point at a shifted Vec index. A pick resolves the
  innermost widget (deepest child, newest on a tie) on a visible layer.
- Zero-size widgets and duplicate ids are loud load errors; a `parent` that
  does not precede its child is one too.
- Rendering clamps `w`/`h` at `MAX_BAKE_DIM` (256) and caps list walks, so a
  hostile rect or list cannot allocate or loop without bound; 1×1 and huge
  rects render without panicking.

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
  "version": 3,
  "name": "settings-screen",
  "grid": { "w": 80, "h": 24 },
  "layers": [
    { "name": "Background", "visible": true, "cells": [] },
    { "name": "Frames", "visible": true,
      "cells": [{ "x": 2, "y": 1, "ch": "╭", "fg": "blue", "bg": null }] },
    { "name": "Text", "visible": true, "cells": [] }
  ],
  "widgets": [
    { "id": 1, "kind": "window", "layer": "Frames", "x": 2, "y": 1,
      "w": 40, "h": 12,
      "props": { "label": "Settings", "border": "rounded", "fg": "blue" },
      "roles": {} },
    { "id": 2, "kind": "button", "layer": "Frames", "x": 4, "y": 3,
      "w": 8, "h": 1,
      "props": { "label": "OK", "style": "bracket", "fg": "foreground",
                 "focused": false },
      "roles": {}, "parent": 1 },
    { "id": 3, "kind": "list", "layer": "Frames", "x": 4, "y": 5,
      "w": 20, "h": 5,
      "props": { "items": ["Alpha", "Beta", "Gamma"], "selected": 1 },
      "roles": { "selected_bg": "green" }, "parent": 1 }
  ],
  "preview": { "dark": true },
  "paletteTab": "basic",
  "activeLayer": 1
}
```

Field rules:

- `version` is `3` when written; `1`, `2` and `3` load. A v1 file's integer
  colour slots convert to exact theme names on load. v1/v2 widgets migrate to
  live objects: the historic bake is compared cell-by-cell against every
  layer, the best-matching layer is chosen (lowest index on a tie), only cells
  that still equal the bake are removed (hand edits stay as paint) and the
  matched art's colours become `props.fg`/`bg`. Any other version is a loud
  error.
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
- `widgets` is optional (default `[]`). Each entry is `{id, kind, layer, x, y,
  w, h, props?, roles?, parent?, style_set?}`; `layer` is a layer name, ids
  must be unique, `parent` must refer to an earlier entry, and `fg`/`bg` props
  must be theme names. `style_set` names a widget style (absent = `omarchy`);
  it is unrelated to the kind's `style` prop. `styles` is an optional map of
  full style definitions for the non-built-in styles the document uses; embedded
  copies are document truth and take precedence over the user library.
  `props` are validated and defaulted against the kind's field schema
  on load (missing → default, wrong type → default, ints clamp); list fields
  are JSON arrays of strings/ints or of records (objects). `roles` maps role
  names to theme names. `preview` and `paletteTab` are optional hints.
  `activeLayer` is optional (absent means the top layer; out-of-range clamps
  to the top; saves always write it).
- Unknown top-level keys are ignored for forward compatibility.
- Out-of-grid and negative coordinates are preserved on load; the viewport
  clips at render. Nothing is clamped into the grid.
- Writes are canonical: schema field order, cells sorted by `(y, x)`.

File ops are explicit save anywhere (Ctrl-S / menu Save / Save As); there is
no autosave. The `.oframe` extension is enforced before reading.

## 9. Export

The canvas is infinite: the export frame is `Document.grid` expanded to the
content bounds (stored cells plus rendered widget art), never shrunk below it.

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
