# omaframe TUI — Model API (proposal)

> Small, practical Rust model API for the scaffold agent to expose.
> Extends `client/layer.ts` (`Map<Vector,string>` + `apply→[new,undo]` +
> `LayerView` top-wins) from `Cell=char` to `Cell{ch,fg,bg}` with ANSI-16
> colors, per plan §3.2. **Proposal, not law** — keep the shape, rename
> freely, but preserve the semantics (transparency, diff-stack undo,
> top-wins compose, width handling) so tools-spec and the agent skill hold.

## 1. Core types (normative semantics)

```rust
/// One painted cell. `Cell::erased()` (empty `ch`) == transparent (see §3).
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Cell {
    // One grapheme: a single char, or a base char plus one combining
    // mark (schema `maxLength: 2`, e.g. "é"). `""`/`" "`/`"\0"` mean
    // transparent. `Clone` but not `Copy`.
    pub ch: String,
    pub fg: PaintColor,
    pub bg: Option<PaintColor>, // None = transparent
}

/// Paint color: a live ANSI slot (re-tints with the Omarchy theme), a live
/// theme variable (`"red"`, `"background"`, `"accent"`, …), or a frozen
/// truecolor hex (legacy files only — the UI never creates these).
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum PaintColor {
    Ansi(u8),      // 0..=15
    Theme(String), // lowercase theme variable name
    Rgb(u8, u8, u8),
}

impl Cell {
    pub fn new(ch: impl Into<String>, fg: PaintColor, bg: Option<PaintColor>) -> Self;
    pub fn erased() -> Self;              // { "", Ansi(0), None }
    pub fn is_transparent(&self) -> bool; // ch empty, ' ', or '\0'
}

/// Sparse layer: only non-transparent cells stored (like TS `Layer.map`).
#[derive(Clone, Default, Debug)]
pub struct Layer {
    cells: HashMap<(i32, i32), Cell>,
}

/// Ordered stack, index 0 = bottom.
#[derive(Clone, Debug)]
pub struct Document {
    pub grid: (u32, u32),        // (w, h); new files default 80x24; soft cap 500x200
    pub layers: Vec<NamedLayer>, // >= 1; defaults: ["wireframe", "labels"]
    pub active: usize,           // index into layers; tools paint here
    pub widgets: Vec<Widget>,    // parametric stamps (see §6)
    pub preview_dark: bool,      // ☾/☀ toggle (chrome only, not serialized into cells)
}

#[derive(Clone, Debug)]
pub struct NamedLayer {
    pub name: String,
    pub visible: bool,
    pub layer: Layer,
}
```

Validation (load + API boundary): `fg` must be an `Ansi` slot `0..=15`,
a valid theme name, or `#rrggbb`; `bg` the same or transparent (`None`,
spelled `-1` on disk for legacy stability); `ch` at most one spacing
character (a lone base/wide char, or base + one combining mark).
Out-of-range colors → `Err(ModelError::BadColor)` (CLI exit non-zero), never
silent clamp — agents must see their mistakes. Multi-char `ch` →
`Err(ModelError::BadChar)`; transparent/zero-width entries are dropped on
load (they compose identically to absent).

## 2. Layer ops (port of `client/layer.ts:59-106`)

```rust
impl Layer {
    pub fn get(&self, x: i32, y: i32) -> Option<Cell>;   // None = absent OR transparent
    pub fn set(&mut self, x: i32, y: i32, c: Cell);      // stores verbatim (see note)
    pub fn has(&self, x: i32, y: i32) -> bool;
    pub fn keys(&self) -> impl Iterator<Item = (i32, i32)> + '_;
    pub fn entries(&self) -> impl Iterator<Item = ((i32,i32), Cell)> + '_;
    pub fn clear(&mut self);
    pub fn len(&self) -> usize;                           // raw entries, markers incl.
    pub fn compact(&mut self);                            // drop transparent markers

    /// Merge another layer's entries (scratch builders, snap buffers).
    pub fn set_from(&mut self, other: &Layer);

    /// Commit semantics: fold `patch` into self, return the inverse diff.
    /// Deletion chars (transparent cells in patch) remove keys.
    /// Undo diff records `old.unwrap_or(erased)` per touched key whose value changed.
    /// Returns None when the diff is empty (=> push NOTHING on undo stack).
    pub fn apply(&mut self, patch: &Layer) -> Option<Layer>;
}
```

Note: `set` stores values verbatim **including** transparent deletion
markers (TS `Layer.set` semantics — the eraser builds scratch this way).
Committed layers stay sparse because `apply` turns transparent patch values
into key removals and `load_json` drops transparent file entries. `get` /
`has` / compose filter markers out; `keys` / `entries` / `len` count raw
entries (markers included, as in TS `map.size`).

`apply` is the undo atom (`canvas.ts:219-238`): `commitScratch` calls
`committed.apply(scratch)`; empty diff → no history entry, redo cleared
regardless.

## 3. Transparency (normative — plan §3.2)

A composed cell is transparent iff **any** of: key absent, `ch.is_none()`,
`ch == ' '`. (TS treats `""` and `" "` identically as deletion,
`layer.ts:96-104`, and space shows lower layers through.) Consequences:

- Eraser writes `Cell::erased()` (key removal) — plan: "eraser writes null".
- Text Backspace writes `Cell::erased()` (TS wrote `" "`; identical compose).
- Export trims trailing transparent cells per row (so space-filled tails and
  erased tails export identically — issue #211 stays fixed).

## 4. Compose — top-wins (port of `LayerView`, `layer.ts:109-136`)

```rust
impl Document {
    /// Topmost visible non-transparent cell at (x,y), scratch on top.
    pub fn compose(&self, scratch: &Layer, x: i32, y: i32) -> Option<Cell>;
    /// Full-row render helper for exporters/preview.
    pub fn compose_row(&self, scratch: &Layer, y: i32) -> Vec<Option<Cell>>;
}
```

Order: `layers[0]` bottom → `layers[last]` top → `scratch` topmost.
Invisible layers skipped. First (from top) non-transparent cell wins.
No blend modes in v1 (plan §4.5).

## 5. Undo — diff stack (port of `client/store/canvas.ts:219-278`)

```rust#[derive(Default)]
pub struct History {
    undo: Vec<HistoryEntry>, // capped at 50 (MAX_UNDO)
    redo: Vec<HistoryEntry>,
    pending_selection: Option<Rect>, // captured when scratch goes empty->non-empty
}

pub struct HistoryEntry {
    pub layer_idx: usize, // which layer the diff applies to (per-layer aware)
    pub diff: Layer,      // inverse patch: apply() to undo
    pub selection: Option<Rect>,
}

impl History {
    pub fn commit(&mut self, doc: &mut Document, patch: &Layer) -> bool; // apply+push+clear redo; true iff an entry was pushed
    pub fn undo(&mut self, doc: &mut Document) -> bool;
    pub fn redo(&mut self, doc: &mut Document) -> bool;
}
```

Rules: `commit` pushes only when `apply` returns `Some` (non-empty) but
**always clears redo, even for no-op commits** (matches TS `commitScratch`);
truncate to 50 (`drain(..len-50)`); any commit clears redo; selection
snapshots ride alongside (restore pre-gesture selection on undo, stash
current for redo — `canvas.ts:240-278`). Multi-layer gestures (box move
touches one layer in v1 — keep `layer_idx`; cross-layer move is a
`Ctrl-K` op that commits one entry per affected layer, ordered bottom-up).

## 6. Widgets (parametric records + baked fallback, plan §4.4)

```rust
#[derive(Clone, Debug)]
pub struct Widget {
    pub kind: String,  // e.g. "button", "panel" (opaque; strict enums would
    pub rect: Rect,    //   lose schema `style` values like "checked")
    pub label: String, //   which mix border style with widget state
    pub style: String, // e.g. "rounded", "checked" (opaque string)
}
```

Widgets round-trip through load/save (zero-size widgets are a loud
`Err`, never a silent accept) but are NOT rendered by the model: export
uses the baked cells already present in `layers`.

Bake rule: widget owns its `rect` — bake writes widget cells into a reserved
`widgets` contribution consulted **above** top layer but **below** scratch in
`compose` (so pencil can annotate over widgets, and select can still grab
them by hit-testing `widgets[]` first). Re-bake on move/resize/relabel.
Hand edits to baked cells are overlay, never back-propagated (one-way).

## 7. Unicode width (from day one, plan §3.2)

- Use the `unicode-width` crate: `width(ch) = 0 | 1 | 2`.
- Width-2 chars occupy `(x,y)` + continuation guard at `(x+1,y)`: renderer
  skips the next cell; cursor jumps over it; export pads correctly.
- Zero-width (combining) chars: reject at input boundary (status-bar notice)
  — canvas stores spacing chars only.
- Painting any cell whose position is currently a continuation clears the
  wide anchor (no orphans). Loading a file with overlapping wide anchors:
  last-writer-wins in file order, drop the orphaned anchor (document + test).

## 8. `.oframe` schema (v1, normative — plan §3.2 + §4.4)

```jsonc
{
  "version": 1,
  "name": "settings-screen",
  "grid": { "w": 80, "h": 24 },
  "layers": [
    { "name": "wireframe", "visible": true,
      "cells": [{ "x": 2, "y": 1, "ch": "╭", "fg": 4, "bg": -1 }] },
    { "name": "labels", "visible": true, "cells": [] }
  ],
  "widgets": [
    { "kind": "button", "x": 4, "y": 5, "w": 8, "h": 1,
      "label": "OK", "style": "default" }
  ],
  "preview": { "dark": true },
  "paletteTab": "outlines",
  "activeLayer": 1
}
```

Field rules: `version: 1` required (reject others with a clear CLI error);
`grid.w/h` integers, soft cap 500×200 (warn + accept above, render clips);
`fg: 0–15`, `bg: -1–15`; `ch`: single-char string (a `" "` entry is legal
but composes transparent — exporters may drop them on load with a warning);
`cells` order insignificant, duplicate `(x,y)` = last wins; `widgets`
optional (default `[]`); `preview`/`paletteTab` optional hints (defaults
`{dark:true}` / `"outlines"`); `activeLayer` optional paint-target index
(bottom-first): absent in older files (loads with the top layer active),
out-of-range values clamp to the top, saves always write it; unknown
top-level keys **ignored** (forward-compat, same tolerant policy as
config/theme parsing). Out-of-grid and negative coordinates are
**preserved** on load (render clips); grids beyond the 500×200 soft cap
are accepted with a warning.

Canonical file ops: explicit save anywhere (Ctrl-S / menu Save / Save As);
no autosave — the dirty dot marks unwritten changes (plan §5).
CLI: `--open F --export {txt,md,ansi} --to OUT [--selection x,y,w,h]`.

## 9. Export (character view of compose)

- `.txt`: per row `y in 0..h`: collect `compose()` chars (`None` → `' '`),
  trim trailing spaces, skip fully-empty trailing rows. No ANSI.
- `.md`: fenced block + optional title (`# name` + ```` ```text ````).
- `.txt+ansi` / clipboard: same text with SGR escapes from fg/bg slots
  (`30–37/90–97`, bg `40–47/100–107`, `-1` = no code). Prefer `wl-copy`,
  fallback OSC52 (plan §5).
- Snapshot tests: `testdata/*.oframe → expected/*.txt` golden files
  (plan §9) — the model crate must expose `export_txt(&Document) -> String`
  pure of all TUI state so tests don't boot Ratatui.

## 10. Minimal surface checklist (keep it small)

Types: `Cell Cell::erased Layer NamedLayer Document Rect Widget
History HistoryEntry ModelError PaintColor`. Methods: `get/get_raw/set/has/keys/entries/set_from/apply/compact`
(Layer); `compose/compose_row/active_layer/active_layer_mut` (Document);
`commit/undo/redo` (History); `export_txt/export_md/export_ansi` (free fns);
`load_json/save_json` (free fns, schema §8); `width_of` (width helper).
Target: **~300 lines** of model code + tests. Everything else (tools, snap,
entity, palette, theme, CLI) builds on these primitives — if a tool needs a
method that isn't here, add it to the tool's module, not the model.

## 11. Conformance notes (WS1 audit, 2026-09-10)

`src/model.rs` carries a `DIVERGENCES` header (7 entries) written when the
docs were still a proposal. Audited against the current model — status:

1. **`Cell.ch` is `String`, not `Option<char>`** — still true (§1 updated
   above to match). Combining-mark graphemes round-trip.
2. **`Layer::set` stores transparent markers** — still true (§2 updated).
3. **`Document` carries `name`/`palette_tab`; `active` persistence** —
   SUPERSEDED. The schema now HAS `activeLayer` (optional): saves write
   it, loads preserve `min(stored, top)` and default absent to the top.
   `§8` updated; the model header note claiming "the schema has no such
   field" is stale (WS1 cannot edit `src/` — flagging for the model owner).
4. **`Widget` keeps opaque strings, not enums** — still true (§6 updated).
5. **`History` owns the live selection; `commit` returns `bool`; any commit
   clears redo even when empty** — still true (§5 updated).
6. **`export_txt` skips fully-empty trailing rows** — still true (§9 as
   written); `SKILL.md §2` fixed to match (it previously said "emit all
   `grid.h` lines").
7. **Loader tolerance vs loud errors** — still true (§8 updated with the
   preserved-coordinates and soft-cap rules).

Unlisted delta, now folded into §1: **colors are `PaintColor`
(`Ansi`/`Theme`/`Rgb`), not `i8` slots.** Theme variables re-tint on theme
switch; frozen `#rrggbb` never does; `bg: None` (spelled `-1` on disk)
means transparent. `SKILL.md` already documented this shape; this file was
behind and is now aligned.
