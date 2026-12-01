# omaframe tools — algorithm notes

How the shipped tools rasterize, snap and commit. The tool list is
`Tool` in `src/app.rs`; rasterizers live in `src/draw.rs`, entity
detection in `src/entity.rs`, and per-tool gesture state in `src/app.rs`.
Shape nodes draw through the same rasterizers in `src/render.rs` (§9.1): a
file can carry boxes, ovals and lines before any tool creates them.

## 0. Cross-tool contract

Every drawing tool follows the same protocol:

- `start` anchors the gesture and paints the first preview. `move` rebuilds
  the whole scratch layer from `(anchor, cursor, modifiers)` on every call,
  so a preview is idempotent: two `move` calls to the same cell produce the
  same scratch. `end` commits at most one undo entry.
- `move` never touches committed state. The scratch layer renders above the
  document and is committed only on release.
- One gesture is at most one undo entry. An empty diff pushes nothing
  (a 1×1 box, an unmoved drag, an Esc cancel). Any commit clears redo.
- The undo stack is capped at 50 entries (`MAX_UNDO`); older entries drop.
- All drawing, erasing and snapping act on the **active canvas only**: the
  active layer, or — while inside an object — that object's interior (§14).
  Selection moves are the exception and may touch several layers (§7.6).
  Compose preview always shows the full visible stack.
- Coordinates are `(i32, i32)` document cells with y growing downward.
  Negative and off-grid coordinates are legal; the viewport clips at render.
  Tools never clamp to `Document.grid`.
- `Esc` cancels a live gesture: drop the scratch and the drag state, push
  nothing. With a live text session, `Esc` commits instead (see §5).
- A secondary (right) click never switches tools. Per tool: Pencil picks the
  cell's character; Box/Line start with the square/axis-first constraint
  applied; Dropper picks the background pot; every other tool copies
  foreground and background.

## 1. Pencil

- Paints the active character with the foreground pot and background pot as
  a raw cell; a drag accumulates dabs.
- No snap pass. Pencil writes raw cells even when the character is a
  box-drawing glyph; junctions appear only when a later box/line/entity
  gesture snaps those cells.
- A single click paints exactly one cell.
- Painting on a wide glyph's continuation guard is redirected to its anchor.

## 2. Eraser

- Each dab deletes one cell on the active layer; dabs accumulate along the
  drag, and the whole drag is one undo entry.
- Commit runs the snap pass over the patch, so a junction whose stem was
  erased downgrades (`┼` → `┬`/`┴`/`├`/`┤`, and so on).
- Erasing a widget's art does nothing to the object; the status line says
  `widget · select and Delete, or flatten`.
- Lower layers show through the deleted cell; erasing only ever touches the
  active layer.

## 3. Box

`draw_box` normalizes the anchor/cursor rect (`left/right/top/bottom`), then:

1. When `w > 1`, fill the top and bottom rows with the horizontal edge
   glyph.
2. When `h > 1`, fill the left and right columns with the vertical edge
   glyph.
3. When both exceed 1, overwrite the four corners.

The style sets the glyphs:

| Style | Horiz | Vert | Corners TL TR BR BL |
|---|---|---|---|
| light | `─` | `│` | `┌ ┐ ┘ └` |
| heavy | `━` | `┃` | `┏ ┓ ┛ ┗` |
| double | `═` | `║` | `╔ ╗ ╝ ╚` |
| rounded | `─` | `│` | `╭ ╮ ╯ ╰` |
| ascii | `-` | `|` | `+ + + +` |

Degenerate cases:

| Gesture | Result |
|---|---|
| 1×1 | empty patch; commit is a no-op |
| N×1 | one row of the horizontal glyph, no corners |
| 1×N | one column of the vertical glyph, no corners |
| 2×2 | four corners only |

`Shift`, where the terminal passes it, or the sticky square lock keeps the
rect square: the longer delta wins and the shorter axis expands away from
the anchor, which stays fixed.

After rasterizing, the patch is tinted with the pots and snapped (§9).

## 4. Line / Arrow

### 4.1 Geometry

`draw_line(start, end, horizontal_first)`:

- Axis-aligned input (same x or same y) draws one straight run: `│` or `─`.
- Otherwise it draws a two-leg polyline. The bend is `(end.x, start.y)` when
  `horizontal_first`, else `(start.x, end.y)`. Legs are straight runs; the
  bend cell takes the corner glyph whose two arms point back at start and
  end:

```
horizontalFirst, dx>0, dy>0 → ┐      verticalFirst, dy>0, dx>0 → └
horizontalFirst, dx>0, dy<0 → ┘      verticalFirst, dy>0, dx<0 → ┘
horizontalFirst, dx<0, dy>0 → ┌      verticalFirst, dy<0, dx>0 → ┌
horizontalFirst, dx<0, dy<0 → └      verticalFirst, dy<0, dx<0 → ┐
```

- A zero-length line is a single `│` (the x-equal branch wins). In arrow
  mode it becomes `▼`.

### 4.2 Axis choice

Vertical-first is the default. `Shift`, where the terminal passes it, or the
sticky axis-first lock flips the bend axis for the whole gesture. There is no
context-sensitive axis inference and no 45° routing.

### 4.3 Arrowheads

In arrow mode the end cell is overwritten by a head that points along the
last leg:

```
same x   → end above start ? ▲ : ▼
same y   → end left of start ? ◄ : ►
one bend + horizontal-first → end above start ? ▲ : ▼
one bend + vertical-first   → end left of start ? ◄ : ►
```

### 4.4 Style

The active outline style only reshapes the gesture's own glyphs: rounded
turns corners into `╭ ╮ ╯ ╰`, hollow rewrites light runs to `═ ║ ╔ ╗ ╝ ╚`.
Junction tables know the light set only, so any snapped junctions stay light.

The finished patch is tinted with the pots and snapped (§9).

## 5. Text

An overwrite session, not a text object.

- A click places the caret and starts a session; a second click elsewhere
  commits the pending session first.
- A printable character writes one cell at the caret with the pots and the
  Bold/Italic toggles, then advances the caret by the glyph's display width.
  A typed space is stored as a transparent cell when there is no background
  pot; with a background pot it is stored as `█` with the pots swapped, so
  the gap reads as background.
- `Enter` commits. `Shift-Enter` starts a new line at the session's start
  column.
- `Esc` and a tool switch both commit; typed characters are never discarded.
  The whole session is one undo entry, with the background resolved to the
  pot so the preview's `selection` background never reaches the file.
- `Backspace` steps back by the popped glyph's width and erases only the
  session scratch. At the session origin it refuses; on a wrapped line's
  left edge it pops the newline and rejoins the previous line. Pre-existing
  drawing under the caret is never erased.
- `Delete` erases at the caret without moving.
- Text never snaps. Typing over box glyphs overwrites them raw; neighbours
  are tidied only by a later erase or cut.

## 6. Color, Fill, Dropper

- **Color** rewrites the cell under the cursor with the pots without changing
  its glyph. Over empty space it paints a `█` block. Lower-layer content is
  stamped up onto the active layer with the new colors. A drag accumulates
  and commits as one entry.
- **Fill** is click-only. It floods four-connected cells whose foreground
  matches the seed and whose glyph is either identical or in the same
  border/non-border class; on empty space it floods the connected empty
  area. The flood is confined to the visible viewport and capped at 20,000
  cells per fill. It commits one entry immediately; an empty result commits
  nothing.
- **Dropper** is click-only and never paints, commits or switches tools. A
  primary click copies the composed cell's foreground into the fg pot; a
  secondary click copies its background into the bg pot.

## 7. Select

One tool, `s`. The live selection is a **set of entities**, not a cell bag:
`Sel::Set(Vec<Ent>)` with one variant per entity kind —

| Ent | Meaning |
|---|---|
| `Box { layer, rect }` | a detected drawn box: border + interior cells |
| `Word { layer, rect }` | a maximal horizontal text run |
| `Line { layer, cells }` | a whole polyline: runs, bends, junctions, stubs |
| `Widget { id, rect }` | a live widget object by stable id; its art is rendered, not stored |
| `Cells { layer, cells }` | loose raw art owned by no entity |

`src/model.rs` owns `Sel`/`Ent` because undo snapshots the selection; `App::sel`
is the only live copy and `History` mirrors it on every change. History can
still store a selection in an undo entry, but it is the same `Sel` value, so
undo/redo can never widen a set into "everything in the bbox".

Picking is one pure function — `pick(doc, sel_state, cell, mods) -> Pick` in
`src/app/gesture.rs` — shared by the press dispatcher and the hover preview,
so the preview and the action cannot disagree. Detection is re-run on every
press and hover cell, so undo/redo can never strand a drag on a vanished
entity.

### 7.1 Press semantics

1. **Handle** — only a single selected `Box` or `Widget` offers handles (a set
   has none; words, lines and loose cells move from any of their cells).
   Handles are one cell outside the entity's rect (corners + side midpoints)
   and hit-test with one cell of slop, never stealing the entity's own
   interior or border cells; a press on the body still moves. Widgets resize
   by corners and edges within `widgets::min_size` (a single-row kind resizes
   horizontally only). A box resize rebakes its outline in the box's own
   glyph classes, reflows attached connectors and stops at its interior
   content (§7.10).
2. **Alt inside the selection bbox** — grabs and moves the whole set,
   whatever is underneath.
3. **Shift-click an entity** — toggles that entity in or out of the set (box,
   word, whole polyline, widget). It never starts a move. Shift on empty space
   starts an adding rubber band instead.
4. **Plain click an entity** — replaces the selection with that entity and
   starts its move drag.
5. **Plain click empty space** — starts a rubber band; a click without a drag
   clears the selection.

### 7.2 Pick priority

1. **Widget** body: the innermost widget object under the pointer on a visible
   layer (deepest child in the parent chain, newest on a tie). Widget art is
   derived, so it is never re-detected as a word, box or line.
2. **Line tip**: a `─`, `│` or arrow head that connects to a body on exactly
   one side; dragging reshapes the last segment from the traced anchor.
3. **Box**: the smallest box enclosing the seed (border or interior) over
   light, heavy, double, rounded and ASCII outlines. A snapped junction or an
   arrow on the perimeter still verifies, so a corner or junction on a box's
   border picks the box.
4. **Word**: a maximal horizontal run of text characters. Stepping follows
   display width, so `日本語` picks as one word.
5. **Line**: the whole connected polyline through the seed — straight runs,
   bends, junctions, arrows and perpendicular stubs — with detected box
   footprints blocked so a connector stops at the box it attaches to. A corner
   or junction therefore moves its entire line, not one straight leg.
6. **Empty**: rubber-band select.

Every visible layer is searched topmost first (render order). A pick switches
the **active layer** to the picked entity's layer: painting still targets the
active layer. Switching tools or clicking a palette swatch never clears the
selection; only Esc, a new pick, a layer add/delete or a reorder does.

### 7.3 Rubber band and select all

A band selects every entity **fully inside** it (widgets, boxes, words and
whole polylines by their cell extent) and then the loose cells inside it that
belong to no entity, grouped per layer. Cells of an entity that only partially
overlaps the band belong to that entity and are not selected as loose art.
`Shift`-drag unions the band result into the selection captured at press.

The Edit menu's `Select all` selects every entity on the visible layers plus
loose cells, using the union of content bounds and widget rects as the band.

### 7.4 Selection rendering

Each selected entity's own cells render REVERSED (the selection role); a set
is highlighted entity by entity, never as one bbox. The live rubber band is a
faint accent underline on its border cells. Only a single box/widget shows
handles: `◆` at each outside corner and `■` at each outside side midpoint in
accent (BOLD), drawn as an overlay one cell outside the entity (clipped at the
canvas edge, never committed). A hovered handle is a solid accent block. The
cursor cell composes so a selection never disappears under it; a live copy
flash adds BOLD.

### 7.5 Copy, cut, delete

The Edit menu's `Copy`, `Cut` and `Delete` resolve the set to **exactly its
entities' cells** — box border + interior, word cells, polyline cells, widget art
(rendered, not stored), loose cells. Copy lays those cells out in their bbox
with gaps for positions that belong to no selected entity, so pasting cannot
duplicate unselected content (A M B with A and B selected pastes A and B, no
M). Cut is exact copy plus the exact delete. Delete removes selected widget
objects (family included) and builds one patch per touched layer for the other
entities, snaps each, and commits a single undo entry. A selection with no
resolved cells deletes nothing; with no selection Delete removes one cell at
the cursor.

### 7.6 Moves

One gesture is one undo entry, even when it spans layers: the entry holds a
per-layer inverse diff list. The planner builds one patch per touched layer:

1. Erase every selected cell at its origin and paint it translated. Paints are
   applied last, so moved content wins over connectors and the vacated space.
2. Each selected box carries its connectors: every traced attachment is
   redrawn from the box's new border anchor to its far end. A connector whose
   own cells are selected (a selected line between two selected boxes) is not
   reflowed; it simply moves with the set. A connector whose far end is another
   selected box is redrawn to that box's moved far cell.
3. A selected polyline moves as a whole. An endpoint that touched an
   unselected box gets a connector redrawn from that box to the moved endpoint,
   so it stays attached instead of floating.
4. Widget objects translate their rects (the whole family for a selected
   parent) with no cell patches at all.

Every touched layer is then snapped against the pre-move document. The patch
contains both the vacated and the landed cells, so the two-pass one-ring snap
unsnaps the old perimeter and re-junctions the new one; carried `├`/`┼`
glyphs normalize to the branches that actually exist. The preview is the same
snapped patch merged bottom-up, so drop paints exactly what the ghost showed.

The selection translates with the content (a box/word rect, polyline cells,
widget rect) and the gesture-start set is stored in the undo entry; undo
restores that set, redo restores the moved set.

### 7.7 Line-tip reshape

The tip plus the walk to the first bend is erased, and a new line is drawn
from the anchor to the cursor with vertical-first bending. An arrowhead is
re-pointed along the drawn approach. Releasing on the original cell commits
nothing.

### 7.8 Dragging past the canvas

A live drag past a canvas edge clamps the pointer cell to that edge and
scrolls the viewport one cell per drag event in the overshoot direction, so a
move or rubber band keeps updating outside the visible rectangle.

### 7.9 Hover preview

Select tool only. The hover is memoized on the document generation, the cell,
the modifiers and the selection state (handle rect + bbox); a box-border pick
costs ~100–500 µs, so a stale-key check is the whole optimisation. It freezes
while a drag is in flight and is recomputed on pointer moves, tool changes, selection changes, layer visibility, undo/redo and
document edits.

Rendering: the picked entity's glyphs are tinted `accent` + BOLD (no underline,
no inversion); a picked handle is a solid accent block at the handle's own
outside cell. Inside a live selection hover only adds BOLD.
The status line shows a short hint (`Box 9×5 · drag`, `Word · drag`,
`Line · drag`, `Line tip · drag to reshape`, `Widget button 8×1 · drag`, …).

### 7.10 Handles and resize

Handle geometry: one cell outside each corner and side midpoint of a single
selected drawn box or widget. Corners (`◆`) and edges (`■`) are always
distinct; a single-axis entity offers just the two edge midpoints (a
single-row widget kind → W/E). Hit-testing is Chebyshev distance ≤ 1, exact
handle first, nearest otherwise; a cell inside the entity is never a handle,
so its own body keeps the move grab. `pick` returns `Pick::Handle` for both
hover and press, so they cannot disagree.

Press/release:
- A press on a handle starts a resize with the opposite corner/edge fixed;
  `Shift` square-constrains corners (edge handles move one axis only). The
  drag uses the pointer DELTA from the press cell (edge = pointer − press−edge
  offset), so the handle's outside offset and any slop never enlarge the jump:
  pressing E at `right + 1` and dragging +3 grows the width by exactly 3, and
  a press with no movement leaves the rect unchanged.
- Drawn-box minimum is 2×2 so the rebaked outline keeps its corners. The
  outline keeps each side's glyph class from the old perimeter (light, heavy,
  double, rounded, ASCII; mixed/mis-matched corners fall back to light or
  ASCII) and re-runs the snap pass, so a junction that had an attached
  connector stays a junction after the edge moves. Words and interior content
  are never erased and are never overwritten by the new border.
- A box shrink clamps at the bounding box of its interior content plus one
  cell on each side, so the border can never land on (or orphan) the text it
  frames; the status line says `resize · stops at interior content` while
  clamped.
- Attached connectors reflow exactly as in a move: the old run is erased and
  redrawn from one cell outside the new perimeter anchor (clamped into that
  side's span) to its fixed far end; the new footprint is blocked and a far
  arrow is re-pointed.
- Widgets resize by corners and edges within `widgets::min_size`; a kind whose
  default render is one row locks the vertical axis. Only the object's rect
  changes (a parent's frame re-renders; children keep absolute rects), and the
  live preview is the derived overlay at the new rect.
- One gesture is one undo entry (unchanged release → none); the selection
  follows the new rect.

## 8. Pan

Pan moves the viewport only: no document change, no undo entry. Middle-drag
and the wheel also pan anywhere on the canvas; `Shift`-wheel pans
horizontally.

## 9. Junction and snap rules

`snap_patch(doc, layer_idx, patch)` is the only normalization pass:

1. **Connect.** Each light scratch cell gains connections toward light
   committed neighbours that point back, and vice versa. Scratch-to-scratch
   adjacency is skipped.
2. **Unsnap.** Neighbours of deleted cells lose the connection facing the
   deletion.
3. **Normalize.** Every touched cell and its one-ring neighbours are
   re-glyphed to exactly the neighbour set that connects back.

Limits and scope:

- Light glyph set only: `─ │ ┌ ┐ └ ┘ ├ ┤ ┬ ┴ ┼`. Heavy, double, rounded,
  ASCII, arrows and text are never rewritten.
- Only the active layer is snapped; content on other layers shows through
  but never junctions.
- Two passes over a one-ring neighbourhood. A junction chain extending two
  or more cells past the patch edge settles on a later stroke; that
  locality is intended.
- A set move snaps every touched layer against the pre-move document. The
  moved cells are not protected: normalization re-glyphs carried junctions
  around both the vacated and landed perimeters (§7.6).

### 9.1 Derived node junctions

Shape nodes (boxes, ovals, lines) meet each other in the render walk, not in
the document: `render::render_frame` derives the junction glyphs per layer
after drawing that layer's nodes, so nothing here is ever stored. The same
`connect` / `connection_glyph` tables as §9 are used.

- **Scope.** Only cells whose topmost contributor is a shape node take part.
  A cell a widget painted over, and every painted cel, is never re-glyphed;
  layer cels are composed on top afterwards and paint wins.
- **Crossings.** Two lines crossing on the same cell normalize to `┼` (a T
  join when one ends there: `┬ ┴ ├ ┤`).
- **Lines are shapes.** A line end that touches (is adjacent to, or lands on)
  a box/oval/line perimeter binds on that perimeter cell: the perimeter gains
  the arm facing the line and becomes `├ ┤ ┬ ┴` (or part of `┼`). A line end
  that merely points at another line's middle binds the same way.
- **Borders merge.** Light borders that abut merge exactly like the pencil's
  snap: perpendicular light glyphs that touch join; two parallel runs one
  cell apart stay doubled.
- **Never rewritten.** Heavy, double, rounded and ASCII glyphs and arrowheads
  are outside the light set, so they keep their shape. Attachments are
  geometric: a line's ends are plain coordinates, so "attached" simply means
  the end cell touches the perimeter on that frame.

## 10. Undo commit points

One gesture pushes at most one entry, at release (or on commit keys).

| Gesture | Entries |
|---|---|
| Pencil / erase / color drag, including a single click | 1 |
| Box / line drag | 1 (empty patch → 0) |
| Text session (Enter, Esc, tool switch, next click) | 1 |
| Fill click | 1 (empty result → 0) |
| Widget stamp | 1 |
| Widget move / resize | 1 (unchanged → 0) |
| Widget property edit (click toggle/cycle, or a whole inline text edit) | 1 (unchanged → 0) |
| Widget live edit cancelled (Esc) | 0 |
| Flatten widget | 1 |
| Box move / resize | 1 (unchanged → 0) |
| Line-tip reshape | 1 (unmoved → 0) |
| Selection move (any set, any number of layers) | 1 (unmoved → 0) |
| Rubber-band selection alone | 0 |
| Dropper / pencil pick | 0 |
| Delete / cut selection | 1 (empty selection → 0) |
| Layer add / delete / rename / reorder | 1 |
| Pan | 0 |
| Esc cancel | 0 |
| Enter / leave an object's interior | 0 (session state, never saved) |

Every cell commit is canvas-qualified (`CanvasId`): a layer canvas or an
object's interior. An interior edit is one entry per gesture exactly as a
layer edit is, and undo can only ever restore it into that interior.

## 11. Widgets

A widget is a live object, not paint: a `Node { id, layer, parent, name,
visible, locked, body: Body::Widget(WidgetBody { kind, rect, props, roles,
style_set, anim }), cels }`. Its art is rendered at compose time by the kind
registry in `src/widgets/`; the model stores no widget cells. Paint on the
object's layer wins over its art. Undo snapshots the whole node list.
`style_set` names the widget style (default `omarchy`); the kind's own
`style` prop is unrelated shape state.

### 11.1 Module layout

```
src/widgets/
  mod.rs        registry + public API (cells_for, widget cells, flatten, aliases)
  schema.rs     Field/FieldType/ListItem, per-kind field tables, normalize_props
  skin.rs       Skin (glyph slots + role map), Style, built-in "omarchy"
  style.rs      StyleDef (on-disk overrides), StyleLibrary, StyleSource resolver
  cellbuf.rs    CellBuf, display-width text/clip, fit_line, border glyphs
  kinds/        containers.rs, data.rs, controls.rs (the render fns)
  migrate.rs    legacy catalog + bake, v1/v2 record migration
```

Public paths (`omaframe::widgets::widget_cells_with`, `cells_for`,
`default_props`, `min_size`, …) are re-exported from `mod.rs`. The per-layer
overlay walk itself lives in `omaframe::render` (§9.1).

### 11.2 The kit

| group | kinds |
|---|---|
| containers | `window`, `dialog`, `tabs`, `group` |
| data | `list`, `table`, `tree`, `menu`, `menubar`, `statusbar`, `keyhints`, `breadcrumb` |
| controls | `input`, `button`, `checkbox`, `radio`, `toggle`, `dropdown`, `slider`, `progress`, `sparkline`, `spinner`, `scrollbar`, `divider` |

`panel` and `close` are load-time aliases (`window`, compact `button`).
Containers parent a widget stamped fully inside them on the same layer.
Single-row kinds resize horizontally only; the rest take both axes.

### 11.3 Field schema

Each kind declares `fields: &[Field { key, label, ty, default }]`:

```rust
enum FieldType { Text, Int { min, max }, Enum(&'static [&'static str]), Bool,
                 List(ListItem) }
enum ListItem  { Text, Int, Record(&'static [RecordCol]),
                 TextOrRecord(&'static [RecordCol]) }
```

`normalize_props` runs on stamp and load: missing fields get their default,
wrong types fall back to the default, integers clamp, lists truncate at 4096
and unknown keys are kept (ignored). Legacy aliases are translated first
(`on` → radio `selected`, `ascii` → style, a panel `style` → window `border`,
`label` → input `value`/dropdown `value`, a progress label's `%` → `value`).
`PropValue` gained `List` (strings/ints/records) and `Record` (object); v3
files that only use Bool/Int/Text load unchanged.

### 11.4 Skins and roles

A `Skin` is a kind's glyph slots (`border.<style>.*`, `close.*`,
`check.*`, `radio.*`, `toggle.*`, `progress.*`, `list.*`, `table.*`,
`tree.*`, `menu.*`, `scroll.*`, `slider.*`, `spinner.*`, `spark.*`, …) plus
a role map. A `Style` is `{ name, skins: kind → Skin, roles }`;
`cells_for_style` and `widget_cells_styled` take one. The built-in `omarchy`
style keeps the historic glyphs and colours them as a real TUI (muted
borders, accent titles, accent selection bars).

Role resolution, highest first: instance `roles` → kind skin → style roles →
kind default roles → `foreground`. `props.fg` paints body text and `props.bg`
paints the background. Roles: `border`, `title`, `text`, `dim`, `accent`,
`selected_fg`, `selected_bg`, `ok`, `warn`, `err`, `separator`, `fill`,
`empty`, `thumb`, `track`, `cursor`, `placeholder`, `hotkey`, `mode_fg`,
`mode_bg`, `bar_bg`, `header`, `close`. Renderers take every glyph from the
skin and every colour from a role; nothing is hardcoded.

### 11.5 Styles: files, library, resolution

A style is a named group of widgets: per-kind skins plus style-wide roles.
The built-in `omarchy` is read-only; users duplicate it and edit the copy.
Style files live at `~/.config/omaframe/styles/<name>.json`
(`XDG_CONFIG_HOME`-aware) and hold **overrides only** — anything missing
resolves on top of `omarchy`:

```json
{
  "name": "amber",
  "version": 1,
  "roles": { "border": "yellow", "selected_bg": "yellow" },
  "skins": {
    "window": {
      "glyphs": { "border.rounded.tl": "┏", "border.rounded.tr": "┓" },
      "roles": { "title": "yellow" }
    }
  }
}
```

`StyleLibrary::load()` scans the directory (cheap; startup, picker open,
browser open and every explicit library action), sorted by path. A bad file
is skipped with a status-line error naming it; a `name` collision with
`omarchy` loses to the built-in; duplicate names keep the first. Names are
letters, digits, `-` and `_`.

Resolution order is **document-embedded styles → user library → built-in
`omarchy`**. `StyleSource { embedded, library }` implements it and
`render::render_frame`, `widget_cells_with` and `flatten_patches_with` take
it. The app overlay cache key includes the style-library generation, so a
reload retints every widget.

Per instance, `style_set` names the style; missing or `omarchy` is the
built-in. Stamping writes the picker's style, pins no `fg`/`bg` props (the
style's roles decide colours; migrated v1/v2 widgets keep their own), and
copies that style's full definition into `doc.styles`; the inspector's `style` row cycles it (one undo
entry), also embedding the definition. On save every non-built-in style any
instance uses is written to the top-level `styles` map (full glyphs/roles).
On load those embedded copies render even if the library differs or is
missing (document truth). `update widget styles from library` replaces the
embedded copies with the library versions as one `commit_styles` entry.

Exports (`omaframe-export`, clipboard text, compose) use
`render(doc)`/`Document`-embedded styles only, so they are hermetic.

### 11.6 Live animation

Widgets can move on their own while editing, through the same render path as
everything else — no UI-side special case. Two kinds animate for now:
`spinner` cycles the glyphs of its `preset` and an `input` whose `focused` and
`cursor` props are set blinks its caret.

- The clock is `Anim { now_ms }`, elapsed session time. It reaches renderers as
  `RenderCtx.anim`; `None` is the static render. Renderers fold it into their
  stored state (`spinner` = `(frame + now_ms / interval) % frames.len()`,
  caret = `(now_ms / 530) % 2 == 0` while focused) and do nothing when it is
  absent. Intervals are per preset: braille 80 ms, dots/line 100 ms, arc
  120 ms; the caret half-period is 530 ms.
- Animation is view-only: the static render is used by `omaframe-export`,
  clipboard copy, flatten, picks/hover and selection highlights, always from
  `render`/`styled_overlays`. A spinner export shows its stored `frame` and the
  caret is always shown, so nothing here can change a file, dirty the document
  or push an undo entry.
- The canvas overlay cache adds the animation phase to its key, but only while
  something moves: `document_animation_step` returns the fastest step among
  widgets on visible layers (document presence, not viewport intersection —
  hiding the layer stops it), the key carries `now_ms / step` (or `None`), so
  a static document never rebuilds overlays between frames.
- The event loop polls at the fastest animated step (80–120 ms) while the
  canvas animates and at the idle 250 ms otherwise, so no animated widget
  means no extra wake-ups.
- The switch is the Options row `animate widgets` (default on), persisted as
  `animate_widgets=` in the options file and mirrored by the palette action
  `toggle widget animation`. Off renders every widget statically.
- The Widgets panel snippets and the browser previews still call
  `cells_for_style` directly, so they stay static; animating them would need a
  UI change.

### 11.7 Inspector and Widgets panel

With exactly one widget selected (`Sel::single() == Ent::Widget`) the
Widgets panel renders the inspector for it; any other selection shows the
kind list. The list's top row is the style picker: `◂ {style} ▸ ▦` cycles
the stamp/preview style (reloads the library) and opens the widget browser;
new stamps carry `style_set = picker`. The row below is the kind search.
The inspector's `style` row cycles the instance's style. The row model is
rebuilt from `fields(kind)` on every render,
so add/delete/reorder cannot desync it. It never shows `layer` (a widget
cannot be reparented from the inspector in this phase).

- Field rows: Text and Int edit inline (Int starts empty, digits type,
  Left/Right or the wheel steps within `min..max`); Bool toggles; Enum
  cycles forward and right-click cycles backwards. Each committed change
  is one `commit_multi` with the pre-change node list as
  `nodes_before`.
- List fields (`items (n)`) expand inline. Items edit like Text; record
  columns edit one at a time with Tab, display compactly
  (`New · ^N`, true bools as their column label), and carry a trailing
  `x` remove cell. `+ add` appends a typed default, Alt+Up/Down swaps a
  focused item.
- Colours: only the roles that kind's renderer actually paints with, in a
  fixed reading order (structure first); the value is the resolved name
  (instance → `fg` for text → skin → style → kind default). Left-click
  cycles `theme::paint_names()`, right-click removes the override.
- Text/int edits snapshot the widget list at edit start, preview by
  mutating props and bumping `history.generation()` (derived overlays
  re-render), and commit on Enter/blur as one entry. Esc restores the
  snapshot, restores the dirty flag and pushes nothing. Edit-menu actions
  commit a live edit first.
- Every prop write goes through `normalize_props`, so a hostile edit
  cannot put a wrong type or an out-of-range integer into the model.

The Widgets list itself has a search row (click to focus), category
headers Containers / Data / Controls, and a one-row live mini preview per
kind rendered from its default props and clipped to the row.

### 11.8 New-widget defaults

Fresh stamps aim at a real TUI app rather than the historic bracket look.
v1/v2 migration pins the old props, so legacy exports stay byte-identical
(`tabs` and `input` force `style: "bracket"` in `legacy_props`).

| kind | field | before | after |
|---|---|---|---|
| `tabs` | `style` | `bracket` | `plain` (active tab shown in the accent role) |
| `input` | `style` | `bracket` | `fill` (field chrome, placeholder in the dim `placeholder` role) |
| `checkbox` | `label` / `checked` | `yes` / `false` | `enable` / `true` |
| `radio` | `label` / `selected` | `on` / `false` | `option` / `true` |
| `toggle` | `on` | `false` | `true` |

### 11.9 Clipping and caps

Rendering clamps `w`/`h` at `MAX_BAKE_DIM` (256). Every line is measured and
truncated by display width (`unicode-width`), never by char count; wide glyphs
are skipped whole. `CellBuf` clips at the rect, and spaces are only stored when
they carry a background, so paint underneath reads through. Lists, tables,
trees and menus show as many rows as fit and put an ellipsis in the last
column when they overflow. 1×1 and hostile huge rects render without
panicking.

## 12. Style templates

A style template is a normal document whose canvas is a style. Opening one
(`edit widget style`, or `e` in the widget browser) builds every kit kind,
flattens it to paint, and remembers what each painted cell meant; Save reads
the paint back and writes the style file.

### 12.1 Provenance

Renderers paint through `CellBuf` (`src/widgets/cellbuf.rs`). When a template
build asks for it (`CellBuf::tracking`), every stored cell also records a
`Prov`:

- `slot`: the skin glyph slot whose glyph was painted (`border.rounded.tl`,
  `button.bracket_l`, …), or `None` for text content (labels, items, numbers);
- `token`: the exact text painted from that slot, so a multi-cell glyph
  (`tree.tee` = `├─`) is read back whole;
- `origin`: the grid cell the token started at (paths clipped by a narrow
  rect record the fragment that was actually painted);
- `fg_role` / `bg_role`: the role names that chose the inks (`border`,
  `selected_bg`, …; `None` for literal or instance ink);
- `was`: the cell's glyph at build time, so text edits can be told apart.

Glyph helpers (`glyph`, `glyph_run`, `glyph_token`), text helpers (`say`,
`say_on`) and the fitted-line painter (`line` with `Piece`s) all record
provenance; normal rendering pays one `Option` check per cell. `fit_line`
tracks the source char of every output cell so a piece-painted line
attributes padding and clipping correctly.

### 12.2 Template layout

`widgets::template::build(style)` in `src/widgets/template.rs`:

- kinds in registry order, each rendered from `default_props(kind)` at its
  default (`default_size`) dimensions. Ink roles come from the style, never
  from instance props, so role edits are observable.
- samples flow left-to-right inside 74 cells, advancing by
  `max(sample width, kind-name width) + 3`; wrapping (or a new category)
  starts a new row with two blank rows; groups are Containers, Data,
  Controls in that order.
- the sample's art goes on the `Template` layer (flattened, plain `Cell`),
  the kind name above it on the `Labels` layer in `dark_foreground`; no slot
  hints are painted (the slot panel shows them). The `Template` layer is
  active so drawing tools edit it.
- the binding (`StyleTemplate`) holds the style name, each sample's origin
  and size, and its provenance map; it lives in `App::template` and is never
  serialized.

### 12.3 Extraction

`widgets::template::extract(template, art, current_style)`:

1. For every provenance cell, read the edited `Template` layer.
2. Glyph slots: group by `(slot, origin)`; each origin is one sample of the
   slot's painted token, read back for the token's char count (an erased
   cell reads as a space). The most common value wins; ties go to the
   built-in glyph, then the lexicographically smallest.
3. A value whose char count differs from the slot's current glyph is a ramp
   sample (sparkline levels, spinner frames) and is skipped — a single cell
   cannot reconstruct a whole ramp. Unchanged ramp cells stay silent; an
   edited one warns.
4. Roles: tally the `fg` theme name of cells a role painted (and the `bg`
   theme name for a background role). Majority as above.
5. Apply to a clone of the current style: a value equal to `omarchy`'s
   removes the override, anything else sets the kind's `skin.glyphs` /
   `skin.roles`. Overrides for slots/roles the template did not exercise are
   left untouched.
6. Text-content cells (no slot) that changed are counted, not applied.

Every disagreement is reported once with the kind and slot/role and the
majority value (`window · border.rounded.h: 2 different glyphs, used ━`).
Clean saves report only `saved style {name}`; text-only edits add
`text edits ignored`.

### 12.4 Writing the style

`template::overrides(style)` diffs the edited style against the built-in
`omarchy` style (style-wide roles, then per-kind glyphs and roles) and emits
a `StyleDef` with only those entries; the style's freeform `widgets` map is
carried through untouched. `style::overwrite_style` writes
`~/.config/omaframe/styles/<name>.json` (replacing the file; SaveAs refuses
an existing name) and the app rescans the library, bumping the style
generation so every open document re-renders. The template document itself is
never written.

## 13. Freeform user widgets

A freeform widget is drawn art plus stretch rules, owned by a style
(`src/widgets/freeform.rs`). An instance's kind is `custom:<name>` and is
resolved inside the instance's own `style_set`.

### 13.1 Data and defaults

`FreeformDef { category, size{w,h}, cells, repeat_rows, repeat_cols, slots }`.
`cells` is `size.h` rows of `size.w` entries (`null` = blank); every cell
carries a glyph and its theme name inks, so rendering never consults a skin or
role map. Instances get one Text prop per slot, defaulting to the text drawn
inside that slot's rect (first non-blank row, trimmed).

### 13.2 Stretch algorithm

For each axis independently, build target index -> source index:

1. Split the drawn axis into **base** lines (not marked) and **repeat**
   lines (marked, in index order).
2. Target length `L`:
   - `L <= base.len()`: take the first `L` base lines (repeat lines already
     gone).
   - otherwise: every base line once, plus `L - base.len()` copies of the
     repeat lines, inserted **in place** at their source positions so content
     after them shifts. Copies are shared evenly (earlier lines get the
     remainder).
3. No repeat lines on an axis: the axis is frozen at the drawn size (`L` is
   ignored); instances get no handles on that axis.
4. Minimum size per axis = base length, at least 1: the drawn size with every
   repeat line removed.

Cells are copied from the mapped source position. A slot's target rect is
the contiguous run of target positions whose source lies inside the slot, so a
slot crossing a repeat line stretches with it. The slot prop is drawn on the
first target row of that rect (one line, `\n` starts a new line that is
ignored), clipped by display width, with left/center/right padding; text
cells keep the ink of the art they cover (blank cells use `foreground`).
Interior spaces in the prop clear the covered art.

### 13.3 Builder mode

`new widget` / `save selection as widget` / `edit widget` open a special
document: `Art` (active) plus `Guides`. The frame, repeat gutters and slot
outlines are chrome/guides, never saved. Save reads the `Art` layer only,
takes its non-blank bounding box as `size`, and converts repeat rows/columns
and slots into bbox-relative indices. `style::put_widget` loads the target
style's file, inserts (or replaces) the named widget, writes it back and the
app rescans the library. Deleting a widget uses `style::remove_widget`
(two-step in the browser). Name collisions prompt once for a second save.

## 14. Object interiors

A box, an oval or a container widget owns a canvas inside itself
(`Body::interior_inset`, model-api §6.1): a box/oval and the `window`,
`dialog` and `tabs` widgets inset one cell for their border, a `group` insets
when its `border` prop is `box`, and a `custom:*` widget takes its whole rect.
Interior cells are stored in `Node.cels`, per frame, in coords local to the
interior's top-left. The nesting is the tool's canvas, not a second document.

- **Enter.** With the Select tool, a second press on the same cell within
  400 ms (`CANVAS_DBLCLICK_MS`) enters the innermost visible object with an
  interior under the pointer (`App::press_enters`). Entering switches the
  active layer to the object's layer, clears the selection and the live
  gesture, and moves the cursor to the interior origin. `App::entered` is a
  node-id path; entering a nested object pushed from inside builds the real
  containment chain, so `Frames › Panel › Inner` is the breadcrumb.
- **Paint target.** `App::active_canvas()` returns `Interior(id)` while
  entered and `Layer(active)` otherwise. Every tool reads the current canvas
  (`App::canvas_cells`, document coords) and commits through it
  (`App::commit_canvas_patch`, which clips the gesture to the interior and
  makes it local): pencil, erase, color, fill, text, box and line in characters
  mode, paste, cut/delete and selection moves.
- **Inert outside.** A press outside the entered interior (or on an interior
  that shrank to nothing) starts no gesture and sets the status hint
  `inside <name> · Esc or click the breadcrumb to exit`.
- **Clip, never delete.** The rendered region is the interior rect
  intersected with every ancestor interior. A shrink hides the cells beyond
  the new edge; a grow shows them again. Nothing rewrites the cel, so a
  W/N resize carries the content with the edge.
- **Fill and erase stay inside.** The bucket walks the entered canvas only:
  an interior fill cannot leak onto the layer, and a layer fill cannot flood
  into an interior. Both are separate canvases.
- **Select sees one canvas.** While entered, picks (`pick_canvas`) and
  rubber bands resolve against that interior's cells only — no widgets, no
  other layers, and no cells outside the interior rect.
- **Preview.** The live scratch renders clipped to the entered interior, so a
  drag that strays past the edge previews exactly what will commit.
- **Exit.** Esc (with no gesture, text session or field focused) pops one
  level; a breadcrumb click jumps to that level, and the layer segment leaves
  fully. Both restore the layer canvas as the paint target.
- **Flatten.** Edit ▸ Flatten widget bakes each flattened object's interior
  cel into its layer at document coordinates, under hand paint, in z-order —
  the same order the render walk paints it.
