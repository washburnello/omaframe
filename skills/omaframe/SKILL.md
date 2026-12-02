---
name: omaframe
description: Read, render, and patch omaframe TUI wireframe files (.oframe): schema, text export via layer compose, edits (move/recolor/label), and guardrails. Use when viewing or modifying wireframes in this repo.
---

# omaframe skill

An `.oframe` file is a complete TUI wireframe: a fixed grid of
character cells plus stacked layers, one cel per frame per layer, and a tree
of objects (folders, shapes and live widgets). Read it, render it to text, or
patch it with small scripts. The app (`omaframe`) reads and writes this same
schema — there is no parallel format.

Reference schema: `skills/omaframe/schema.json` (JSON Schema, draft 2020-12).
Example wireframe + golden text export: `testdata/demo.oframe`,
`testdata/demo.txt`.

## 1. Schema explanation

Top-level object:

| Field | Type | Required | Meaning |
|---|---|---|---|
| `version` | integer | yes | `4` (current). `1`–`3` still load as one-frame documents: flat `layers[].cells` become the first cel, `widgets[]` becomes widget nodes. |
| `name` | string | yes | Wireframe name, e.g. `"settings-panel"`. |
| `grid` | `{w, h}` | yes | Grid size in cells. 1 cell = 1 terminal character. 500x200 is an advisory soft cap; larger files load. |
| `fps` | integer | no | Playback rate (default 12). A frame without `ms` lasts `1000/fps`. |
| `loop` | string | no | `"once"` (default), `"loop"` or `"pingpong"`. |
| `frames` | array | no | Timeline `[{ms, name?}]`. Absent = one frame at `1000/fps`. |
| `layers` | array | yes | Bottom layer first. Default trio: `Background` + `Frames` (structure) + `Text` (labels). |
| `styles` | object | no | Embedded full definitions of the non-built-in widget styles the document uses (`name -> {name, version, roles, skins, widgets}`). Document truth: these render even when the user library differs. See §7. |
| `preview` | `{dark?}` | no | Dark/light canvas-background hint. Flips the background surface only; wireframe colors never change. |
| `paletteTab` | string | no | Last-active Palette tab id (`"basic"`, `"blocks"`, `"symbols"`, `"nerds"`). Informational only. |
| `activeLayer` | integer | no | Paint-target layer index (bottom-first). Absent means the top layer is active. |

Layer: `{name, visible, cels[], nodes[]}`. `visible: false` layers are skipped
when composing. Layer order is meaningful: the first layer is the bottom of
the stack and the last is the top. New files use `Background` (bottom,
protected in the app), `Frames` and `Text`.

`cels` is one entry per frame, in frame order:

```jsonc
"cels": [ [ /* cells of frame 0 */ ], "hold", [ /* cells of frame 2 */ ] ]
```

`"hold"` reuses the nearest earlier owning frame; a leading `"hold"` is an
empty canvas. Short lists pad with holds and long ones are truncated (the
loader reports it, never fails). Every file saved by the app carries exactly
one cel per frame.

`nodes` holds the layer's objects, nested: a child lives in its parent's
`nodes` array. Array order is z-order, so a child always follows its parent.
A folder groups; boxes/ovals/lines are shapes; widgets are live kit objects.
All four share one id space (ids start at 1 and are unique in the document).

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
  transparency character. It never erases widget art.
- Compose order: layers array order, bottom first — the **topmost visible
  layer with a non-transparent cell wins** at each position. Node art (shapes
  and widgets, §2) sits just under its own layer's stored cells and above the
  layer beneath, so hand paint always wins over a node.
- Typical pattern: the `Frames` layer draws full borders and the `Text` layer
  overwrites spans of them with text (e.g. a title sitting on the top border).
  `testdata/demo.oframe` is a legacy two-layer fixture with
  `wireframe`/`labels` in those roles: its widgets are v3 objects on the
  `wireframe` layer, and the `Settings` title cells live in `labels`.

## 2. How to render to text

Plain-text export (`.txt`): characters only, ANSI stripped. The canvas is
infinite, so the export frame is the file's `grid` expanded to the bounding
box of all non-transparent cells (it never shrinks below the grid, and
negative coordinates are included):

```
overlay[i] = layer i's nodes drawn in z-order     # §2.1, empty for no nodes
frame = (0, 0, grid.w, grid.h)
expand frame to include every non-transparent cell in visible layers' frame 0
           and every cell of overlay[i]
for each y from frame.top to frame.bottom:
  for each x from frame.left to frame.right:
    if (x, y) is the continuation cell of a width-2 glyph at (x-1, y):
      emit nothing            # the anchor already occupies both columns
    ch = " "
    for layer in layers (bottom to top):
      if not layer.visible: continue
      if layer's frame-0 cel has entry at (x, y) and it is not space-like:
        ch = that entry            # paint wins
        break
      if overlay[layer] has entry at (x, y):
        ch = that entry            # node art, under this layer's paint
        break
    emit ch
  strip trailing spaces from the line (leading spaces are kept)
skip fully-empty trailing rows
```

Frame 0 is the cel at index 0, or the nearest earlier owning frame when it
holds. Author and read frame 0 for a static wireframe; later frames are the
animation. The CLI exports frame 0 by default and any other with `--frame N`
(0-based); the app's timeline (§2.3) edits any frame and plays them.

Width rule: terminals are monospace, but some glyphs (CJK, some Nerd icons)
are 2 cells wide. A wide glyph is stored once at its anchor; the next column
is its continuation and emits nothing. Never split a wide char across
columns. The demo files use width-1 glyphs only.

Node art is derived, not stored. When composing layer `i`, that layer's own
cells win over its nodes' art, and its nodes' art wins over layer `i-1`. The
export frame also expands to include it.

### 2.1 Nodes render: shapes and widgets

`render::render_frame` draws each layer's `nodes` in z-order into that
layer's overlay. Nothing about it is stored, so an agent never writes outline
glyphs into `cels` for an object — write the object.

- `folder` draws nothing; it groups children.
- `box` draws its outline with `style` = `light` (default), `heavy`,
  `double`, `rounded` or `ascii`. A `1×1` box draws nothing; `N×1`/`1×N`
  draws a bare run.
- `oval` draws the slope-picked light ring (`─`/`│`, no corners) over
  `{x, y, w, h}`; `style` is accepted but the ring is light in this phase.
- `line` draws between `a` and `b`:
  `{"type":"line","id":7,"a":{"x":22,"y":4},"b":{"attach":3,"side":"r","offset":1},
    "arrow":true,"route":"auto","style":"light"}`
  - `route` (default `auto`) is the L-bend: it leaves an attached side
    perpendicular to it, else turns along the longer axis. `horizontal` /
    `vertical` pin the first leg; the older `orthogonal` / `straight`
    spellings load as `auto`. There are no 45° line glyphs.
  - `arrow: true` puts a head on the `b` end: `▲ ▼` on a vertical approach,
    `◄ ►` on a horizontal one, `▼` for a zero-length line. An attached `b`
    points the head back at its target.
  - Axis-aligned ends give a straight run; anything else gives one bend.
- `widget` draws the kit art at its rect, with `anim` tracks sampled at the
  frame (`hold` keeps the key before it, `linear` ramps integers).
- Junction glyphs are **derived**: line ends bind to whatever light perimeter
  they touch or land on (`├ ┤ ┬ ┴ ┼`), crossing lines draw `┼`, and light
  borders that abut merge. They are never written to the file — never store
  `├`-style joins on an object.
- Attachments: an end is either a free cell `{x, y}` or an attachment
  `{attach: <node id>, side: "t"|"r"|"b"|"l", offset: n}`. An attached end
  stores the side and an offset along it (from the rect's origin; clamped
  into the side's span) and draws one cell **outside** that border, so moving
  or resizing the target re-routes the line instead of dragging its end. Use
  an attachment rather than a coordinate when the line should follow an
  object; use a free cell when it should not. The target must exist, have a
  rect, and be neither the line itself nor one of its descendants — the
  loader rejects anything else.
- The junction pass binds an attached end's border cell with `├ ┤ ┬ ┴`, so a
  connector reads as a branch of its box. `convert to shape` (the app's Edit
  menu) is how a hand-drawn connector becomes an attachment.
- A widget drawn over a shape sits on top in z-order; a cel cell painted over
  either one wins (paint is composed above node art).
- An object with an **interior** (see §2.2) paints its own `cels` after its
  art, then its children clipped inside it.

### 2.2 Object interiors

Some objects own a drawable canvas inside themselves. Writing cells there is
how you put content in a box or container without touching the layer:

| Object | Interior | Local `(0,0)` at |
|---|---|---|
| `box`, `oval` | yes | `(x+1, y+1)` |
| widget `window`, `dialog`, `tabs` | yes | `(x+1, y+1)` |
| widget `group` (`border: "box"`) | yes | `(x+1, y+1)` |
| widget `group` (other borders) | yes | `(x, y)` — the whole rect |
| widget `custom:*` | yes | `(x, y)` — the whole rect |
| any other object | none | — |

Cells live in the object's `cels`, one entry per frame, exactly like a layer's
(`[cells]` or `"hold"`), and in **interior-local** coordinates: add the
object's `{x, y}` plus the inset to get the document cell, and subtract them
to place a cell. The two coordinate spaces are why moving or resizing the
object never requires rewriting the interior:

```jsonc
{ "type": "box", "id": 11, "x": 2, "y": 1, "w": 20, "h": 6, "style": "rounded",
  "cels": [ [
    { "x": 0, "y": 0, "ch": "S", "fg": "foreground", "bg": null },
    { "x": 1, "y": 0, "ch": "e", "fg": "foreground", "bg": null },
    { "x": 2, "y": 0, "ch": "t", "fg": "foreground", "bg": null }
  ] ] }
```

Those cells render at `(3,2)`, `(4,2)`, `(5,2)` — inside the box's border.
Move the box to `x: 6` and the text moves with it, untouched. Shrink `w` and
the cells past the new right edge stop rendering (they are kept, not deleted);
grow it again and they reappear. Interior content is clipped by every ancestor
interior too, so a child box's text cannot spill out of its container.

Rules:

- Never write an object's interior cells onto a layer cel: they are separate
  canvases, and layer paint wins over the interior at render.
- A container's children are separate objects in its `nodes` array (z-order
  after the parent); their content lives in their own `cels`, not in the
  parent's.
- The app enters an interior by double-clicking the object with the Select
  tool (Esc or the breadcrumb leaves). Every tool then paints that canvas;
  undo is canvas-qualified and never crosses over.
- `flatten` bakes each flattened object's interior into its layer at document
  coordinates, so a flattened box keeps its content.

The CLI equivalent is the `omaframe-export` binary:

```bash
cargo run --bin omaframe-export -- \
  --open testdata/demo.oframe --export txt --to /tmp/demo.txt
```

Flags: `--export {txt|md|ansi|cast|ansi-play}`, `--to OUT` (default stdout),
`--frame N` (0-based, default 0; must be below the frame count),
`--selection x,y,w,h`, `--copy`, `--theme {default|live|PATH}`, `--no-theme`,
`--flatten` (write a `.oframe` with every widget baked into paint instead of
a text export), `--convert` (rewrite the canonically formatted `.oframe`;
upgrades v1–v3 to v4). Exports compose **frame 0** unless `--frame` names
another one; the app's timeline edits and plays the other frames.

Animation exports read the whole timeline:

- `--frames DIR --export txt|ansi` writes one file per frame
  (`f000.txt`/`f000.ansi`, zero-padded to the frame count's width, min 3).
  The directory is created when missing, and a non-empty one is refused
  without `--force`. `--to` and `--copy` do not apply.
- `--export cast --to OUT.cast` writes an asciinema v2 recording: one header
  line (`version`, `width`/`height` of the union export frame, `timestamp`,
  `title`, `TERM`), then `[t, "o", data]` events carrying cursor-home,
  clear-to-end and the frame's ANSI rows at cumulative `ms` (a frame's `ms`
  of 0 means `1000/fps`). The cursor hides in the first event and shows in a
  final event at the total duration.
- `--export ansi-play --to OUT.sh` writes an executable POSIX `sh` script
  that plays the same payloads with `sleep` (fractional, whole-second
  fallback), on the alternate screen, restoring the screen and cursor on
  exit and on Ctrl-C.

Loop mode shapes one pass: `once` and `loop` play the frames once (players
loop a cast themselves; the script wraps `loop` in `while :; do … done`),
`pingpong` goes forward then back without repeating the end frames. Selections
and `EXPORT_MAX_CELLS` apply exactly as in the single-frame exporters.

### 2.3 Frames as authored data

A document is an animation when `frames` has more than one entry. `fps`
sizes the default frame duration (`1000/fps`); `frames[].ms` overrides it for
one frame; `loop` is `once` (default), `loop` or `pingpong`. Author each
canvas's `cels` as one entry per frame — a cell array for a frame that owns
its content, `"hold"` to reuse the nearest earlier owning frame. Agents edit
the JSON only; the app's timeline (click a cel, draw, `+`/`⧉`/`─`/`✕`/
Shift-drag to reorder) does copy-on-write when you paint a hold frame, a
behaviour worth mirroring in scripts: copy the resolved cells into the new
frame's cel rather than leaving a hold where content should change.

Widget properties animate through `anim` (one track per prop, `{"frame": n,
"value": …}` keys, `interp` `hold` or `linear`); a value holds from its key
and an `Int` may ramp between keys. Scripts that animate a widget should key
the value on the frames it changes instead of writing several widget copies;
a key is per frame index, so inserting frames later does not shift it.

## 3. How to modify

Edit the JSON (or the file via the app). Widgets are objects inside their
layer's `nodes` tree: move/resize their `{x, y, w, h}` or change `props`; do
not add their art to `cels`/cells. Content drawn *inside* an object belongs in
that object's own `cels`, never on a layer (§2.2). The same holds for `box`, `oval` and
`line` nodes: move them by editing `{x, y, w, h}` (or a line's `a`/`b`), never
by repainting their outline chars. Node ids start at 1 and are unique across
shapes, folders and widgets; children live in their parent's `nodes` array.

- **Move** = recompute coordinates. Shift every affected cell by `(dx, dy)`
  and, for a widget, update the object's `{x, y}`. Touch all layers whose cel
  contains parts of the moved hand-drawn object (e.g. brackets in `Frames`,
  letters in `Text`). A move is a rigid shift: never wrap, clamp or delete
  cells, even when they end up outside `grid` — the canvas is infinite and the
  loader preserves out-of-grid cells. Edit the frame that owns the content
  (`"hold"` frames are not yours to rewrite; copy the cells into that frame
  first if the change belongs there).
- **Widget label** = set `props.label`. **Widget state** = `props.checked`
  (checkbox), `props.focused` (button/input/dropdown), `props.on` (toggle),
  `props.selected` (radio/list/table/tree/menu), `props.value` (progress,
  slider), `props.active` (tabs/menubar/breadcrumb).
  **Widget colour** = `props.fg` / `props.bg` (theme names; omit `bg` for
  transparent).
- **Recolor** = change `fg` (or `bg`) in place. Coordinates and `ch`
  stay identical. Example: selected-state highlight = `"foreground"` ->
  `"cyan"`. Use theme variable names only; never slots or hex.
- **Animation is not state.** A file stores `spinner.frame` and whether an
  `input` shows a `cursor`; the app fills in the live motion (spinner cycles,
  a focused input's caret blinks) and Options has an `animate widgets` switch.
  Exports, clipboard and flatten always render the stored `frame` with the
  caret shown, so animation never changes the file.
- **Label** (hand-drawn text) = append cells to the topmost text layer
  (`Text`): one cell per character, starting at the label's `(x, y)`,
  skipping spaces (transparent — do not store them). Overwriting border cells
  underneath is expected and correct (top-wins).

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
7. **Widgets are objects.** Move/resize/relabel a widget through its
   `{x,y,w,h,props}` node; never write its art into a layer's cels. The legacy
   `{kind,x,y,w,h,label,style}` + baked-cell shape is read-only and migrates
   on load.
8. **Round-trip check.** After patching, validate the JSON parses, re-export
   text, and confirm the diff is exactly what you intended.

## 5. Worked example

Goal: inspect the demo, move the `[ OK ]` button one cell right, and verify
via the golden export. Paths are relative to the repo root.

Read (shape of the file — grid, layers, objects):

```python
import json
doc = json.load(open("testdata/demo.oframe"))
print(doc["grid"], [l["name"] for l in doc["layers"]])
objects = [n for layer in doc["layers"] for n in layer.get("nodes", [])]
print([(n["id"], n["type"], n.get("kind")) for n in objects])
```

Patch (the demo's `OK` button is a `type: "widget"` node on the `wireframe`
layer; its art is derived, so only its rect moves):

```python
import json
p = "testdata/demo.oframe"
doc = json.load(open(p))
layer = next(l for l in doc["layers"] if l["name"] == "wireframe")
ok = next(n for n in layer["nodes"]
          if n["type"] == "widget" and n.get("kind") == "button"
          and n["props"].get("label") == "OK")
ok["x"] += 1                              # recompute: rigid shift, no wrap
json.dump(doc, open(p, "w"), indent=2, ensure_ascii=False)
```

Export round-trip (frame expanded to content bounds per section 2, widget art
included, diff against the golden snapshot; the demo is width-1 only):

```bash
cargo run --quiet --bin omaframe-export -- \
  --open testdata/demo.oframe --export txt --to /tmp/roundtrip.txt
diff /tmp/roundtrip.txt testdata/demo.txt && echo EXPORT-OK
```

For the unmodified demo the diff is empty (`EXPORT-OK`). After the patch
above, the diff shows exactly one changed line (the buttons row) — that
single-line diff is the signal the move was clean and nothing else shifted.

## 6. Widget objects

Widgets are `type: "widget"` nodes nested in their layer's `nodes` tree (and,
for a child, inside its parent's `nodes`). Nothing about a widget's art is
stored: the loader/save round-trip only carries the object, and every
renderer composes its art from `kind`, `rect`, `props` and `roles`.

```jsonc
{ "type": "widget", "id": 2, "kind": "checkbox",
  "x": 3, "y": 5, "w": 12, "h": 1,
  "props": { "label": "Dark mode", "fg": "yellow", "checked": true },
  "roles": {} }
```

- `id`: stable, unique across the whole document; selection uses it.
- Nesting: an object placed inside a container's `nodes` array is that
  container's child. Moving the parent moves the family in the editor;
  deleting/flattening it takes the family.
- `props`: validated against the kind's field schema on load and stamp.
  Missing fields get defaults, wrong types fall back to the default, integers
  clamp, unknown keys are kept but ignored. `fg` (theme name) and `bg` (theme
  name) are **optional** ink props: omit them and the style's roles decide
  the colours (`fg` absence means the `text` role). Fresh app stamps omit
  both; migrated v1/v2 widgets pin them to keep their old look. Per-instance
  colour changes belong in `roles`, not `props`.
- `roles`: per-instance role overrides (`role -> theme name`). Roles: `border`,
  `title`, `text`, `dim`, `accent`, `selected_fg`, `selected_bg`, `ok`,
  `warn`, `err`, `separator`, `fill`, `empty`, `thumb`, `track`, `cursor`,
  `placeholder`, `hotkey`, `mode_fg`, `mode_bg`, `bar_bg`, `header`,
  `close`. Resolution is instance `roles` → kind skin → style roles → kind
  defaults; the built-in style is `omarchy` (muted borders, accent titles,
  accent selection bars).
- `parent`: id of a containing `window`, `dialog`, `tabs` or `group` that
  precedes it. A child always comes after its parent in the array (array order
  is z-order). Moving the parent moves the family in the editor;
  deleting/flattening it takes the family.
- `style_set`: widget style name (absent = `omarchy`). Independent of the
  kind's `style` prop, which is shape state (`bracket`, `rounded`, …). See §7.
- `anim`: property keyframes (`{ "prop": { "keys": [{"frame":0,"value":…}],
  "interp": "hold" | "linear" } }`), sampled at the app's current frame:
  values hold from the previous key, `linear` ramps integers between keys, and
  only scalar props (text, int, bool, enum) animate in this version (never a
  list). The timeline plays them by frame index; a spinner advances with the
  playhead too, so a frame's output depends only on its index. Omit a key's
  `interp` for `hold`; text and flags hold even on a `linear` track.
- Deprecated aliases map on load: `panel` → `window` (its `style` becomes
  `border`), `close` → `button` with `{label:"X", style:"compact"}`.

### 6.1 Kind fields

Lists are JSON arrays of strings, or arrays of records (objects with named
Text/Int/Bool columns). Defaults are what a fresh stamp gets.

| kind | fields (default) |
|---|---|
| `window` | `label` ("Title"), `border` rounded\|light\|heavy\|double\|ascii ("rounded"), `close` box\|glyph\|none ("box"), `footer` (""), `padding` 0–8 (0) |
| `dialog` | `label` ("Dialog"), `message` ("Are you sure?"), `border` ("rounded"), `buttons` [{label:"OK",focused:true},{label:"Cancel",focused:false}] |
| `tabs` | `items` ["Tab1","Tab2"], `active` (0), `position` top\|bottom ("top"), `separator` pipe\|space\|none ("pipe"), `style` bracket\|plain\|boxed ("plain", active tab highlighted) |
| `group` | `label` ("Group"), `border` none\|rule\|box ("rule"), `collapsed` (false) |
| `list` | `items` (5 sample files), `selected` (-1 = none), `scroll` (0), `marker` (true), `numbered` (false) |
| `table` | `columns` [{title,w,align}], `rows` (strings split by `col_sep`, or records keyed by column title), `col_sep` ("|"), `header_rule` (true), `selected` (0) |
| `tree` | `items` [{depth,label,expanded}], `selected` (0), `icons` (true) |
| `menu` | `items` [{label,hotkey,sep}], `selected` (0), `border` (true) |
| `menubar` | `items` ["File","Edit","View","Help"], `active` (0) |
| `statusbar` | `segments` [{text,role}], `separator` ("│"), `mode` (true) |
| `keyhints` | `hints` [{key,label}], `separator` ("  "), `align` left\|center\|right ("left") |
| `breadcrumb` | `segments` ["src","widgets","mod.rs"], `active` (2), `separator` ("›") |
| `input` | `value` (""), `placeholder` (""), `cursor` (true), `focused` (false), `style` bracket\|fill\|box\|plain ("fill", placeholder in the dim role) |
| `button` | `label` ("OK"), `focused` (false), `style` bracket\|rounded\|block\|compact ("bracket") |
| `checkbox` | `label` ("enable"), `checked` (true) |
| `radio` | `label` ("option"), `selected` (true), `style` unicode\|ascii ("unicode") |
| `toggle` | `label` (""), `on` (true), `style` unicode\|ascii ("unicode") |
| `dropdown` | `value` ("option"), `open` (false), `focused` (false) |
| `slider` | `value` 0–100 (50), `thumb` block\|circle\|bar ("circle"), `ends` (true) |
| `progress` | `value` 0–100 (50), `label` none\|percent\|inline ("inline"), `style` bar\|block\|segmented ("bar"), `text` ("") |
| `sparkline` | `values` (ints), `style` blocks\|braille ("blocks") |
| `spinner` | `preset` braille\|dots\|line\|arc ("braille"), `frame` (0), `label` ("") |
| `scrollbar` | `axis` vertical\|horizontal ("vertical"), `thumb_pos` 0–100 (0), `thumb_len` 1–100 (20), `style` unicode\|ascii ("unicode") |
| `divider` | `orientation` horizontal\|vertical ("horizontal"), `style` light\|heavy\|double\|ascii ("light"), `label` ("") |

Sizes: `window` 24×5 (min 2×2), `dialog` 30×7 (12×5), `tabs` 16×1 (3×1),
`group` 20×3 (2×1), `list` 20×6 (3×1), `table` 30×6 (4×2), `tree` 24×6
(4×2), `menu` 18×7 (6×3), `menubar` 30×1 (4×1), `statusbar`/`keyhints` 40×1
(3×1), `breadcrumb` 30×1 (3×1), `input` 12×1 (3×1), `button` 8×1 (4×1),
`checkbox` 9×1 (3×1), `radio` 8×1 (3×1), `toggle` 6×1 (2×1), `dropdown`
14×1 (4×1), `slider` 20×1 (3×1), `progress` 14×1 (3×1), `sparkline` 20×1
(2×1), `spinner` 12×1 (1×1), `scrollbar` 1×5 (1×1), `divider` 16×1 (2×1).
Single-row kinds resize horizontally only.

Legacy v1/v2 files still load: each old `{kind,x,y,w,h,label,style}` record
is baked with the historical renderer, the layer whose cells match that bake
best is chosen, only matching cells are deleted (hand edits stay as paint),
and the colours are read from the matched art. Migration also pins the
historic `tabs`/`input` `style: "bracket"`, so old files keep their exact
look while fresh stamps use the newer defaults above. `omaframe-export
--open FILE --flatten` writes a version with every widget baked into paint.

## 7. Widget styles

A **style** is a named group of widget skins: per-kind glyph slots plus
colour roles, with style-wide roles. The app ships one read-only style,
`omarchy`. Users duplicate it and edit the copy; each widget instance names
its style in `style_set`.

Reference schema: `skills/omaframe/styles.schema.json`.

Style files live in `~/.config/omaframe/styles/<name>.json`
(`XDG_CONFIG_HOME`-aware) and hold **overrides only**: anything omitted
falls back to `omarchy`.

```json
{
  "name": "amber",
  "version": 1,
  "roles": { "border": "yellow", "selected_bg": "yellow" },
  "skins": {
    "window": {
      "glyphs": {
        "border.rounded.tl": "┏",
        "border.rounded.tr": "┓",
        "border.rounded.bl": "┗",
        "border.rounded.br": "┛"
      },
      "roles": { "title": "yellow" }
    },
    "button": {
      "glyphs": { "button.bracket_l": "(", "button.bracket_r": ")" }
    }
  }
}
```

- `name` is the style name and the file stem (letters, digits, `-`, `_`);
  `omarchy` is reserved. `version` is `1`.
- `roles`: any of the style roles (`border`, `title`, `text`, `dim`,
  `accent`, `selected_fg`, `selected_bg`, `ok`, `warn`, `err`, `separator`,
  `fill`, `empty`, `thumb`, `track`, `cursor`, `placeholder`, `hotkey`,
  `mode_fg`, `mode_bg`, `bar_bg`, `header`, `close`) to a live theme name.
- `skins`: kind → `{glyphs: slot → string, roles: role → theme name}`. The
  kit kinds are `window`, `dialog`, `tabs`, `group`, `list`, `table`, `tree`,
  `menu`, `menubar`, `statusbar`, `keyhints`, `breadcrumb`, `input`,
  `button`, `checkbox`, `radio`, `toggle`, `dropdown`, `slider`, `progress`,
  `sparkline`, `spinner`, `scrollbar`, `divider`. Glyph slots are named
  `<kind>.<part>` (e.g. `button.bracket_l`, `border.rounded.tl`,
  `check.on`, `progress.fill`); an unknown slot is ignored, a missing one
  falls back to the built-in glyph.

Rendering resolution: document-embedded styles → user library → built-in
`omarchy`. A `.oframe` file embeds the full definitions of every non-built-in
style its widgets use in the top-level `styles` map:

```jsonc
{
  "version": 4,
  "styles": {
    "amber": {
      "name": "amber", "version": 1,
      "roles": { "...": "..." },
      "skins": { "window": { "glyphs": { "...": "..." }, "roles": {} } }
    }
  },
  "layers": [
    { "name": "Frames", "visible": true,
      "cels": [ [ /* cells */ ] ],
      "nodes": [
        { "id": 1, "type": "widget", "kind": "window", "style_set": "amber", "...": "..." }
      ] }
  ]
}
```

The embedded copy always wins over the library, so the document renders the
same on another machine. When editing a file by hand, prefer changing the
embedded `styles` entry; adding `style_set` without an embedded definition
falls back to `omarchy` when the library lacks that name. `omaframe-export`
also resolves embedded styles only (no library scan).

Library actions in the app: duplicate (writes a full copy), rename, delete
(two-step), and `update widget styles from library` (replaces embedded copies
with the library versions, one undo entry). Bad files are skipped with a
status-line error naming them; a file named `omarchy` loses to the built-in.

### 7.1 Editing a style from the app (canvas template)

The widget browser's `edit` button opens the selected style as a
**template document**: every kit kind at its default size
flattened to plain paint on the `Template` layer, kind names above the samples
on the `Labels` layer. The built-in `omarchy` first asks for a copy's name
(duplicate, then its template opens). Tools, palette, colors and undo all work
normally; the right-hand box becomes the read-only `Slots` panel showing the
kind, glyph slot and role under the pointer/cursor.

Menu `Save` reads the edited samples back and writes the style file, not an
`.oframe`; menu `SaveAs` writes it under a new name. Leaving (New/Open/quit)
goes through the unsaved-work guard. Extraction rules worth knowing as an
agent:

- each glyph slot takes the majority glyph from the cells it occupied
  (disagreement warns `kind · slot: N different glyphs, used X`);
- each role takes the majority theme name from the ink of the cells it
  painted; background roles are extracted too;
- edits to text content (labels, items) are ignored (one info message);
- ramp slots (`spark.blocks`, `spark.braille`, `spinner.*`) are laid out as
  one labelled row under their sample (one cell per step, trailing blanks
  trimmed); editing that row changes the ramp, and a step count that differs
  from the current one warns;
- only values that differ from `omarchy` are written; overrides for slots the
  template did not exercise are kept;
- glyph and role edits land in that kind's skin, so editing the `window`
  sample never changes a `dialog`.

### 7.2 Editing the JSON directly

Agents can bypass the canvas and write the file (it is the same resolved
format Save produces):

1. Start from `omarchy` plus the overrides you want; omitted slots/roles fall
   back, so a one-line style is valid.
2. Use the exact slot names from §6/§7 (`border.rounded.tl`,
   `button.bracket_l`, `check.on`, `progress.fill`, …); unknown slots are
   ignored. Border slots follow the kind's `border` prop
   (`border.rounded.h`, `border.heavy.tl`, …).
3. Role values must be live theme names (`border`, `title`, `text`, `dim`,
   `accent`, `selected_fg`, `selected_bg`, `ok`, `warn`, `err`, `foreground`,
   `dark_foreground`, `light_foreground`, `background`, `accent`, …).
4. Write `~/.config/omaframe/styles/<name>.json` with `"version": 1`; a
   document that uses the style embeds a full copy in its `styles` map, so a
   `.oframe` edited by hand should change that embedded copy too (or drop it
   and re-stamp/reload).
5. Multi-glyph values are allowed (`tree.tee` = `├─`, `toggle.ascii_on` =
   `ON`, ramps like `spark.blocks` = `" ▁▂▃▄▅▆▇█"`). The template editor
   shows each ramp as a labelled row of its steps, so both paths work.

### 7.3 Freeform user widgets

A style may also **own widgets**: drawn art with repeat rows/columns and
named text slots. A freeform instance uses the kind `custom:<name>` and is
resolved in the instance's own `style_set`, so the same name in two styles is
two different widgets. The built-in `omarchy` has none.

```jsonc
"widgets": {
  "card": {
    "category": "Custom",
    "size": { "w": 12, "h": 4 },
    "cells": [
      [{"ch":"┌"},{"ch":"─"}, /* … */ null, {"ch":"┐"}],
      [{"ch":"│"}, null, /* … */ {"ch":"│"}],
      [{"ch":"│"}, null, /* … */ {"ch":"│"}],
      [{"ch":"└"},{"ch":"─"}, /* … */ {"ch":"┘"}]
    ],
    "repeat_rows": [2],
    "repeat_cols": [6],
    "slots": [
      {"name": "title", "x": 1, "y": 0, "w": 10, "h": 1, "align": "center"},
      {"name": "body",  "x": 1, "y": 1, "w": 10, "h": 1}
    ]
  }
}
```

- `cells` is `size.h` rows of `size.w` entries; `null` is a blank cell.
  Cell fields: `ch` (one spacing character), `fg` (theme name, default
  `foreground`), `bg` (theme name, optional), `bold`, `italic`. Colours are
  taken straight from the drawn cells; there are no roles. A space with no
  `bg` is transparent; a space with a `bg` is a coloured blank (a `.cast`
  import keeps its filled panels this way).
- `repeat_rows` / `repeat_cols` are 0-based lines inside `size` that tile
  when the instance is stretched. A repeat line expands **in place** (content
  after it shifts), extra space is shared evenly across repeat lines, and
  shrinking removes repeat lines first. An axis with no repeat lines is fixed
  at the drawn size and its instances cannot be resized on that axis. The
  minimum size is the drawn size with every repeat line removed (at least 1×1).
- `slots` each become a Text field on the instance (same name), defaulting to
  the text drawn inside the rect. The prop is drawn across the slot's mapped
  rows: word-wrapped by display width (long words hard-break), a real newline
  or the literal two-character `\n` escape starts a new line, extra lines are
  clipped, and each line is aligned left/center/right; the rect stretches when
  it crosses a repeat line. A Text field is one row of input — type `\n` to
  break a slot line.
- Instances are stamped from the Widgets panel/browser under the widget's
  `category`, or written by hand as `"kind": "custom:card"` with
  `"style_set": "<style>"` (the style must be embedded in the document).
- In the app, the widget browser's `new widget` button (or the Edit menu's
  `Save selection as widget`) opens a **widget builder**: draw the art on the
  normal canvas, mark repeat lines and add slots with the panel buttons, then
  `Save` writes it into the target style. See `docs/tools-spec.md` for the
  stretch algorithm.

#### Animated freeform widgets

A widget may carry its own animation. `frames` is the full ordered frame list:
`frames[0].cells` mirrors `cells` (frame 0 is always read from `cells`, so the
mirror may be left empty), and `frames[1..]` follow. Every frame shares
`size`, `repeat_rows`, `repeat_cols` and `slots`; only cells and timing
change. Omit `frames` for a static widget.

```jsonc
"spinner": {
  "category": "Custom",
  "size": { "w": 1, "h": 1 },
  "cells": [[{"ch":"⠋","fg":"cyan","bold":true}]],
  "frames": [
    {"cells": [[{"ch":"⠋","fg":"cyan","bold":true}]], "ms": 100},
    {"cells": [[{"ch":"⠙","fg":"cyan","bold":true}]], "ms": 100},
    {"cells": [[{"ch":"⠹","fg":"cyan","bold":true}]], "ms": 100},
    {"cells": [[{"ch":"⠸","fg":"cyan","bold":true}]], "ms": 100}
  ],
  "fps": 10,
  "loop": "loop"
}
```

- `fps` (1–60, default 12) is the nominal rate; a frame whose `ms` is `0`
  uses `1000 / fps`. Per-frame `ms` wins.
- `loop` is `once` (hold the last frame), `loop` (restart) or `pingpong`
  (reverse without repeating either end). Default `loop`.
- Canvas: in a one-frame document the widget advances on wall-clock while
  Options ▸ Widgets ▸ `animate widgets` is on (frame 0 when off). In a
  document with a timeline the playhead is the clock: each document frame's
  accumulated ms maps through the widget's own timings, so a given document
  frame always renders the same widget frame. Exports use the same mapping.
- The builder's frame strip (`1 2 3 +`, `+` copies the current frame, `x`
  deletes after a second press) edits frames on the canvas; the timing row
  carries the per-frame `ms`, `fps` and `loop`, and `~Preview~ play` runs the
  animation without touching the document.
- Import an asciinema v2 recording with the browser's `import .cast` button or
  the builder's ` import .cast`: the replay is sampled per event time (up to
  120 frames, cropped to the content union) and opened in the builder. ANSI
  0–15 colours become theme names; 256-colour and truecolor cells snap to the
  nearest slot of the built-in palette. Background-only spaces carry no
  freeform art and are dropped.

