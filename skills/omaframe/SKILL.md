---
name: omaframe
description: Read, render, and patch omaframe TUI wireframe files (.oframe): schema, text export via layer compose, edits (move/recolor/label), and guardrails. Use when viewing or modifying wireframes in this repo.
---

# omaframe skill

An `.oframe` file is a complete TUI wireframe: a fixed grid of
character cells plus stacked layers. Read it, render it to text, or patch it
with small scripts. The app (`omaframe`) reads and writes this same schema —
there is no parallel format.

Reference schema: `skills/omaframe/schema.json` (JSON Schema, draft 2020-12).
Example wireframe + golden text export: `testdata/demo.oframe`,
`testdata/demo.txt`.

## 1. Schema explanation

Top-level object:

| Field | Type | Required | Meaning |
|---|---|---|---|
| `version` | integer | yes | `2` (current). `1` still loads: integer colour slots become theme names. |
| `name` | string | yes | Wireframe name, e.g. `"settings-panel"`. |
| `grid` | `{w, h}` | yes | Grid size in cells. 1 cell = 1 terminal character. 500x200 is an advisory soft cap; larger files load. |
| `layers` | array | yes | Bottom layer first. Default trio: `Background` + `Frames` (structure) + `Text` (labels). |
| `widgets` | array | no | Parametric entities (`{kind, x, y, w, h, label?, style?}`); each rect is the move/resize source of truth. `layers` holds the baked cells used for export. |
| `preview` | `{dark?}` | no | Dark/light canvas-background hint. Flips the background surface only; wireframe colors never change. |
| `paletteTab` | string | no | Last-active Palette tab id (`"basic"`, `"blocks"`, `"symbols"`, `"nerds"`). Informational only. |
| `activeLayer` | integer | no | Paint-target layer index (bottom-first). Absent means the top layer is active. |

Layer: `{name, visible, cells[]}`. `visible: false` layers are skipped when
composing. Layer order is meaningful: the first layer is the bottom of the
stack and the last is the top. New files use `Background` (bottom, protected
in the app), `Frames` and `Text`.

Cell: `{x, y, ch, fg, bg}`.

- `x`, `y`: 0-based, origin top-left. New cells should satisfy
  `0 <= x < grid.w`, `0 <= y < grid.h`. The loader *preserves*
  out-of-grid and negative coordinates (the viewport clips at render),
  so never "fix" them by deleting or clamping unless asked — and never
  wrap coordinates.
- `ch`: exactly one character, or a base character plus one combining mark.
  Never store `null`, `""`, or `" "` — a missing
  entry already means "transparent" (sparse storage, like a map; at most one
  entry per `(x, y)` per layer).
- `fg`: a live Omarchy theme variable name (`"red"`, `"foreground"`,
  `"background"`, `"accent"`, …), resolved against the active theme at
  render/export so the wireframe re-tints on theme switch. That is the only
  colour form: no hex, no raw ANSI slots.
- `bg`: `null` = transparent (no background paint), else a theme variable
  name like `fg`.
- Legacy v1 files may hold integer slots `0`–`15` (and `bg: -1`): the loader
  converts them to exact theme names and the next save writes v2. Do not
  write integers or hex.
- `bold` / `italic`: optional text attributes (text tool toggles).
  Omitted = false; omit them on write unless true.

Transparency and compose ("top-wins"):

- A cell is transparent when its layer is hidden, when it has no entry at
  `(x, y)`, or when the entry's `ch` is a space (spaces are never stored, so
  in practice: missing entry = transparent).
- The eraser writes transparency (deletes the entry); there is no magic
  transparency character.
- Compose order: layers array order, bottom first — the **topmost visible
  layer with a non-transparent cell wins** at each position.
- Typical pattern: the `Frames` layer draws full borders and widget frames and
  the `Text` layer overwrites spans of them with text (e.g. a title sitting
  on the top border). `testdata/demo.oframe` is a legacy two-layer fixture
  with `wireframe`/`labels` in those roles: the panel border and its baked
  widget cells (including `[X]`) live in `wireframe`, and the `Settings`
  title cells live in `labels`.

## 2. How to render to text

Plain-text export (`.txt`): characters only, ANSI stripped. The canvas is
infinite, so the export frame is the file's `grid` expanded to the bounding
box of all non-transparent cells (it never shrinks below the grid, and
negative coordinates are included):

```
frame = (0, 0, grid.w, grid.h)
expand frame to include every non-transparent cell in visible layers
for each y from frame.top to frame.bottom:
  for each x from frame.left to frame.right:
    if (x, y) is the continuation cell of a width-2 glyph at (x-1, y):
      emit nothing            # the anchor already occupies both columns
    ch = " "
    for layer in layers (bottom to top):
      if layer.visible and layer has entry at (x, y)
         and entry.ch is not space-like:
        ch = entry.ch
    emit ch
  strip trailing spaces from the line (leading spaces are kept)
skip fully-empty trailing rows
```

Width rule: terminals are monospace, but some glyphs (CJK, some Nerd icons)
are 2 cells wide. A wide glyph is stored once at its anchor; the next column
is its continuation and emits nothing. Never split a wide char across
columns. The demo files use width-1 glyphs only.

The CLI equivalent is the `omaframe-export` binary:

```bash
cargo run --bin omaframe-export -- \
  --open testdata/demo.oframe --export txt --to /tmp/demo.txt
```

Flags: `--export {txt|md|ansi}`, `--to OUT` (default stdout),
`--selection x,y,w,h`, `--copy`, `--theme {default|live|PATH}`, `--no-theme`.

## 3. How to modify

Edit the JSON (or the file via the app), keeping `widgets[]` and baked cells
in sync: if a widget moves or relabels, update its `widgets[]` entry **and**
its baked cells.

- **Move** = recompute coordinates. Shift every affected cell by `(dx, dy)`
  and update the matching `widgets[]` `{x, y}`. Touch all layers that
  contain parts of the moved object (e.g. brackets in `Frames`, letters in
  `Text`). A move is a rigid shift: never wrap, clamp or delete cells, even
  when they end up outside `grid` — the canvas is infinite and the loader
  preserves out-of-grid cells.
- **Recolor** = change `fg` (or `bg`) in place. Coordinates and `ch`
  stay identical. Example: selected-state highlight = `"foreground"` ->
  `"cyan"`. Use theme variable names only; never slots or hex.
- **Label** = append cells to the topmost text layer (`Text`): one cell per
  character, starting at the label's `(x, y)`, skipping spaces (transparent —
  do not store them). Overwriting border cells underneath is expected and
  correct (top-wins).

After any patch: re-render to text and diff against the previous rendering to
confirm only the intended lines changed.

## 4. Guardrails

1. **Stay in the grid.** New cells go at `0 <= x < w`, `0 <= y < h`.
    No wrapping, no negative coordinates, no resizing the grid to fit a
    misplaced edit. Cells already outside the grid (preserved by the
    loader, clipped at render) are not yours to delete — leave them
    unless asked.
2. **Keep layer names.** Never rename, delete, or reorder layers unless asked.
   Paint into the layer that owns the object kind (in a new file: structure ->
   `Frames`, words -> `Text`).
3. **Only Palette codepoints.** Use characters from the Palette tabs
   (Basic, Blocks, Symbols, Glyphs) or a widget stamp. Never invent
   codepoints, emoji, or lookalike glyphs. Box drawing:
   light `─ │ ┌ ┐ └ ┘ ├ ┤ ┬ ┴ ┼`, rounded `╭ ╮ ╯ ╰`, heavy `━ ┃`, double
   `═ ║ ╔ ╗`; blocks `█ ▓ ▒ ░ ▀ ▄ ▌ ▐`; symbols `[]()|/\<>+-:.%#*`.
4. **Nerd availability.** Nerd Font glyphs render only where a Nerd Font is
   installed. Prefer plain glyphs; if you must use a Nerd icon, use one from
   the curated set, say so explicitly, and never use it for load-bearing
   structure (borders, alignment).
5. **One entry per (x, y) per layer.** A layer is a map. Duplicates are a bug.
6. **Colours are theme variables.** `fg` is a theme variable name
    (`"red"`, `"foreground"`, …); `bg` is the same or `null` for
    transparent. Colours re-tint with the active theme. Never write
    integer slots or hex — v1 integers are read-only legacy. `bg: null`
    unless you mean to paint a background swatch.
7. **Round-trip check.** After patching, validate the JSON parses, re-export
   text, and confirm the diff is exactly what you intended.

## 5. Worked example

Goal: inspect the demo, move the `[ OK ]` button one cell right, and verify
via the golden export. Paths are relative to the repo root.

Read (shape of the file — grid, layers, widgets):

```python
import json
doc = json.load(open("testdata/demo.oframe"))
print(doc["grid"], [l["name"] for l in doc["layers"]], len(doc["widgets"]))
```

Patch (move the OK button at `(5, 2)` right by 1: brackets in the structure
layer, letters in the text layer — `wireframe`/`labels` in this demo file
(a legacy two-layer fixture; new files use the `Background`/`Frames`/`Text`
trio, structure → `Frames`, words → `Text`) — plus the `widgets[]` entry):

```python
import json
p = "testdata/demo.oframe"
doc = json.load(open(p))
ok = {"x0": 5, "x1": 10, "y": 2}          # button span in baked cells
for layer in doc["layers"]:               # shift baked cells in both layers
    for c in layer["cells"]:
        if c["y"] == ok["y"] and ok["x0"] <= c["x"] <= ok["x1"]:
            c["x"] += 1                   # recompute: rigid shift, no wrap
doc["widgets"][1]["x"] += 1               # keep the parametric entry in sync
json.dump(doc, open(p, "w"), indent=2, ensure_ascii=False)
```

Export round-trip (frame expanded to content bounds per section 2, diff
against the golden snapshot; the demo is width-1 only):

```python
import json
doc = json.load(open("testdata/demo.oframe"))
cells = [c for l in doc["layers"] if l["visible"] for c in l["cells"]]
x0 = min([0] + [c["x"] for c in cells])
y0 = min([0] + [c["y"] for c in cells])
x1 = max([doc["grid"]["w"]] + [c["x"] + 1 for c in cells])
y1 = max([doc["grid"]["h"]] + [c["y"] + 1 for c in cells])
grid = [[" "] * (x1 - x0) for _ in range(y1 - y0)]
for layer in doc["layers"]:
    if layer["visible"]:
        for c in layer["cells"]:
            if c["ch"].strip():
                grid[c["y"] - y0][c["x"] - x0] = c["ch"]
lines = ["".join(row).rstrip() for row in grid]
while lines and not lines[-1]:
    lines.pop()
open("/tmp/roundtrip.txt", "w").write("\n".join(lines) + "\n")
```

```bash
diff /tmp/roundtrip.txt testdata/demo.txt && echo EXPORT-OK
```

For the unmodified demo the diff is empty (`EXPORT-OK`). After the patch
above, the diff shows exactly one changed line (the buttons row) — that
single-line diff is the signal the move was clean and nothing else shifted.

