# omaframe tools — algorithm notes

How the shipped tools rasterize, snap and commit. The tool list is
`Tool` in `src/app/tools.rs`; rasterizers live in `src/draw.rs`, entity
detection in `src/entity.rs`, and per-tool gesture state in
`src/app/gesture.rs`. Shape nodes draw through the same rasterizers in
`src/render.rs` (§9.1): a file can carry boxes, ovals and lines before any
tool creates them.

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
  active layer, or — while inside an object — that object's interior.
  Cell moves stay on that canvas too (§7.6). Compose preview always shows
  the full visible stack.
- Box and Line draw **shape objects** by default and raster patches in
  `characters` mode (each tool's own `chars` rail toggle). A shape gesture
  creates one node and commits it with a `nodes_before` snapshot; a characters
  gesture commits the cell patch as above. Object moves, resizes and
  conversions likewise commit with the node snapshot, one entry per gesture.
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
- Erasing over an object's art does nothing to the object; the status line
  says `object · Edit ▸ Delete or Convert to characters`. Objects live in the
  node list, never in layer cells.
- Lower layers show through the deleted cell; erasing only ever touches the
  active layer.

## 3. Box

The Box tool's default `shape` mode creates one `Body::Box` node on the
active layer, or as a child of the entered object, named `box 1`, `box 2`, …
The live preview is the exact art the node will draw; the style comes from
the sharp/round/hollow radios (or a cycled heavy/ascii style) and is stored
as the node's `style` string. A 1×1 drag and an empty rect create nothing.
`Shift` or a right-button drag constrains it to a square. One node, one undo
entry. The tool draws rectangles only — the rail has no oval mode, and no
UI path creates a `Body::Oval` (files can still contain one).

The rail's `chars` toggle switches this tool to `characters` mode; it is off
by default and remembered per tool (Box and Line each carry their own). In
that mode the tool rasterizes the outline into the layer instead:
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

The Line tool's default `shape` mode creates one `Body::Line` node with two
ends, the arrowheads state (Edit ▸ Toggle arrowheads), the current outline
style and an `Auto` route (Shift / right-button sets `HorizontalFirst`). An
end that starts or ends on (or one cell outside) a box/oval/widget edge is
created attached to that side (§7.8); everything else is a free cell. A
zero-length drag creates nothing. One node, one undo entry.

In `characters` mode (the rail's own `chars` toggle, off by default) the
tool rasterizes the run into the layer instead.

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

A line node resolves both ends against the document at render time
(`src/render.rs::line_layer`), so an attached end follows its target. The
path is built from orthogonal waypoints: one attached end turns its first (or
last) leg perpendicular to that side; two ends attached on parallel sides
route as a three-leg Z (mid-axis), so both ends still meet their side
head-on; `HorizontalFirst`/`VerticalFirst` pin the free/mixed elbow. An
attached far end points its arrowhead back at the target. The junction pass
(§9.1) joins the touched border cell (`├ ┤ ┬ ┴`), and a styled neighbour
(rounded corner, heavy run, arrow) keeps its arm instead of being normalized
away, which is what makes a connector read as attached.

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

## 7. Select and Move

Two separate tools, two separate selection kinds:

```rust
enum Sel {
    None,
    Cells { canvas: CanvasId, cells: Vec<(i32, i32)> }, // Select
    Objects(Vec<u32>),                                  // Move
}
```

`src/model/mod.rs` owns `Sel` because undo snapshots it; `App::sel` is the
only live copy and `History` mirrors it on every change. `CanvasId` names the
canvas a cell selection belongs to, so an interior that vanished can drop it.
Entity detection (`src/entity.rs`) is used only by Convert to shape (§7.7),
never by a pick.

### 7.1 Select (cells)

Select is the manual cell tool. Every gesture acts on the **current canvas**
only: the active layer, or the entered object's interior.

1. A click on painted cells grabs the **run** — the 4-way connected set of
   non-transparent cells under the pointer on that canvas, capped at
   `MAX_RUN_CELLS` (1000). Empty in, nothing out.
2. A plain band from empty space selects every painted cell inside it.
3. A press on a selected cell (with no movement) keeps the selection; a drag
   moves exactly those cells. A press on a cell that is not selected replaces
   the selection with its run and drags it.
4. Shift-click toggles the run under the pointer in or out of the selection;
   Shift-marquee unions into the selection captured at press.
5. There are no handles and no entity picks: a word is just its cells, a box
   is just its border and interior cells.

`Select all` (Edit menu) takes every painted cell of the current canvas.

### 7.2 Move (objects)

Move is exclusively about objects — boxes, ovals, lines, widgets and a
folder's contents. Folders carry no art and are never picked; a child answers
for itself.

1. **Pick** = the deepest visible node under the pointer on a visible layer,
   topmost in z-order on a tie. A box/oval/widget answers anywhere inside its
   rect (art or interior area); a line answers on its drawn cells. Inside an
   entered interior only that object's descendants answer.
2. A press on an unselected object replaces the object selection with it and
   starts a move; a press on a selected object drags the whole selection.
   Shift-click toggles an object in or out (no drag).
3. A plain band from empty space selects every object **fully inside** it;
   Shift-marquee unions.
4. Double-click an object with an interior enters it (the P3 enter). A press
   outside the entered interior is inert and reports the interior hint.
5. A drag translates the selection's whole families — rects and free line
   ends — and its interiors/children follow, since an object's interior is
   local to it. One gesture is one undo entry, stored as a `nodes_before`
   snapshot; the node list is re-applied from that snapshot on every update,
   so the preview is the real render.
6. `Delete` (Edit menu) removes the selected objects with their descendants;
   a line end attached to a removed node falls free at the cell it resolved
   to. Lines *inside* the removed family go with it.

### 7.3 Handles and resize (Move)

Exactly one selected object shows handles. A box, oval or widget shows `◆`
one cell outside each corner and `■` one cell outside each side midpoint; a
line shows `◆` on its two resolved ends instead of a rect. Hit-testing is
Chebyshev distance ≤ 1 (exact handle first, nearest otherwise), and a cell
inside the object's rect is never a handle.

- Rect handles resize with the opposite corner/edge fixed, clamped to the
  object's minimum (box/oval 2×2, widgets by `widgets::min_size`); `Shift`
  square-constrains corners. A single-row widget kind locks the vertical
  axis.
- A resize from a W/N edge translates the object's descendants by the origin
  delta, so contents move with that edge (an interior is local and follows
  its object already). The node list is re-applied from the press snapshot on
  every update; release commits one `nodes_before` entry (an unchanged rect
  commits nothing).
- A line-end handle drags that end. Releasing on (or one cell outside) a
  box/oval/widget edge attaches it (`Attached { node, side, offset }`);
  releasing anywhere else leaves it free at the cursor.
- No handle ever sits on, or commits to, the object's own cells.

### 7.4 Selection rendering and hover

Every selected cell renders REVERSED; object selections resolve their own
rendered art and reverse exactly those cells (never a bbox). The rubber band
is a faint accent underline on its border cells.

Hover tints the cells a press would grab — accent fg + BOLD, no underline,
outline, dash or inversion: Select tints the run under the pointer, Move
tints the object's own glyphs plus its interior contents and children (the
whole selection while the pointer is over a handle or a multi-selection). A
hovered handle is a solid accent block. The hover is memoized on the document
generation, cell, tool and selection epoch, and freezes while a drag is in
flight.

`s.move_hover_pick` resolves a press and the hover with the same value
(handle → object → inside selection → empty), so preview and action cannot
disagree.

### 7.5 Copy, cut, delete

`Copy`/`Cut`/`Delete` act on exactly the selected cells. For a cell selection
that is the canvas's own paint at those positions; for an object selection
it is the objects' rendered art (interiors and children included). Copy lays
the cells out in their bbox with gaps, so pasting cannot duplicate unselected
content. Cut is copy plus the exact delete. Delete on a cell selection erases
those cells on their canvas; on an object selection it removes the objects
and their descendants. No selection → Delete removes one cell at the cursor.

`Edit ▸ Export to clipboard` writes the same exact selection as plain text:
a cell selection exports only its cells, an object selection only the
selected objects' art, and every other position in their bbox is a space.
With no selection it exports the whole canvas at the playhead.

### 7.6 Moving cells

A cell move builds one canvas patch: every selected cell is erased at its
origin and painted translated, then the patch snaps against the canvas. The
moved cells stay selected at their landing positions and the press-time
selection is stored in the undo entry. A moved cell overwrites whatever was
at the destination, exactly like painting it there.

Dragging past a canvas edge clamps the pointer cell to that edge and scrolls
the viewport one cell per drag event, so a move or band keeps updating
outside the visible rectangle.

### 7.7 Convert

The Edit menu carries both directions; nothing converts automatically and
old files stay characters until one is run.

- **Convert to characters** (object selection): the selected objects and
  their families are rendered into their layer's paint (interiors and
  children included, junctions resolved), the nodes are dropped and any line
  end attached to a dropped node falls free at its last position. One undo
  entry (cell patches + `nodes_before`).
- **Convert to shape** (cell selection on the current canvas): every selected
  run is scanned with `entity::find_box` / `entity::trace_line_entity`. A
  verified box whose whole perimeter is selected becomes a `Box` node: its
  border leaves the paint and its interior characters move into the node's
  interior cel (local coordinates). A line trace left outside every box
  becomes a `Line` node (ends at the trace's farthest pair, arrow on the tip
  that carried one), its cells leaving the paint. A line end that touched a
  box edge is created attached. One undo entry; status
  `convert · no box or line in the selection` when nothing is detected.

### 7.8 Attachments

`LineEnd` is `Free { x, y }` or `Attached { node, side, offset }` (§ model-api).
The shape Line tool attaches an end whose stroke starts or ends on (or one
cell outside) a box/oval/widget edge; an end dragged onto an edge attaches,
an end dragged off detaches. The stored end is the *side plus offset*; the
drawn cell is one cell outside that border, resolved at render time, so moving
or resizing the target re-routes the line. The renderer turns the elbow along
the attached side's perpendicular (`Route::Auto`), routes a three-leg Z when
both ends sit on parallel sides, or pins the first axis with
`HorizontalFirst`/`VerticalFirst`, and puts an arrowhead pointing back at the
target when the far end is attached. The existing junction pass binds the
touched border cell with `├ ┤ ┬ ┴`, so a connector reads as a branch of its box.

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

- Two drivers reach renderers as `RenderCtx.anim`; `None` is the static render.
  On a one-frame document it is the clock, `Anim { now_ms }`, elapsed session
  time, while `animate widgets` is on and nothing plays. On an animation
  (more than one frame) the playhead drives it instead — `Anim { now_ms: 0,
  frame }`, paused on the timeline as well as during playback — so a frame
  always draws the same cells. Renderers fold both into their stored state
  (`spinner` = `(frame + now_ms / interval + timeline frame) % frames.len()`,
  caret = `(now_ms / 530) % 2 == 0` while focused) and do nothing when both
  are zero/absent. Intervals are per preset: braille 80 ms, dots/line 100 ms,
  arc 120 ms; the caret half-period is 530 ms.
- Animation is view-only: `omaframe-export` and clipboard copy use the static
  render from `render`/`styled_overlays` (a spinner shows its stored `frame`,
  the caret is always shown), so nothing here can change a file, dirty the
  document or push an undo entry. Flatten and picks/hover read art through the
  same deterministic frame/time mapping as the canvas: on a multi-frame
  document the playhead maps through each widget's own timing, a one-frame
  document reads frame 0. Flatten bakes that art into the layer's frame-0 cel;
  the CLI's `--flatten` always reads frame 0.
- The canvas overlay cache adds the animation phase to its key, but only while
  something moves: on an animation the phase is the playhead (the cache key
  already carries the frame), on a single frame `document_animation_step`
  returns the fastest step among widgets on visible layers (document presence,
  not viewport intersection — hiding the layer stops it) and the key carries
  `now_ms / step`, so a static document never rebuilds overlays between frames.
- The event loop polls at the fastest animated step (80–120 ms) while a
  one-frame document animates and at the idle 250 ms otherwise (an animation
  already ticks with the playhead), so no animated widget means no extra
  wake-ups.
- The switch is the Options row `animate widgets` (default on), persisted as
  `animate_widgets=` in the options file and mirrored by the palette action
  `toggle widget animation`. Off renders every widget statically.
- The Widgets panel snippets and the browser previews render through the same
  anim-aware path (`widgets::cells_for_style_anim`) on the wall clock, so a
  spinner or an animated freeform widget moves there too while `animate
  widgets` is on and stays static when it is off. The loop only shortens its
  poll while an animated preview is actually visible: the widgets list's
  visible window or the browser's visible cards.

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
- `was`: the cell's glyph at build time, so text edits can be told apart;
- `ramp`: a slot painted one character per cell (`glyph_token`), i.e. a
  sequence such as sparkline levels or spinner frames.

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
  `max(sample width, kind-name width, ramp-row width) + 3`; wrapping (or a
  new category) starts a new row with two blank rows; groups are Containers,
  Data, Controls in that order.
- the sample's art goes on the `Template` layer (flattened, plain `Cell`),
  the kind name above it on the `Labels` layer in `dark_foreground`; no slot
  hints are painted (the slot panel shows them). The `Template` layer is
  active so drawing tools edit it.
- a **ramp slot** (a glyph sequence painted one character per cell) cannot be
  read from the sample art, so the build lays the whole run out on its own
  row under the sample: the slot name on the `Labels` layer, two cells, then
  one `Template` cell per step in the slot's own ink. Each ramp row also gets
  provenance (marked `ramp`) so the slot panel reports it.
- the binding (`StyleTemplate`) holds the style name, each sample's origin,
  size and ramp rows, and its provenance map; it lives in `App::template` and
  is never serialized.

### 12.3 Extraction

`widgets::template::extract(template, art, current_style)`:

1. For every non-ramp provenance cell, read the edited `Template` layer.
   Ramp provenance is skipped here: those cells are an editor for the run,
   not a sample of the art's ink or text.
2. Glyph slots: group by `(slot, origin)`; each origin is one sample of the
   slot's painted token, read back for the token's char count (an erased
   cell reads as a space). The most common value wins; ties go to the
   built-in glyph, then the lexicographically smallest.
3. Roles: tally the `fg` theme name of cells a role painted (and the `bg`
   theme name for a background role). Majority as above.
4. Ramp slots: read the row under the sample one cell per step, trailing
   blanks trimmed (an internal blank is a real step, e.g. `spark.blocks`
   starts on a space). A blank row keeps the current ramp and warns; a read
   whose step count differs from the current glyph's length is kept and
   warns (`spinner · spinner.braille: 8 steps, base has 10`).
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
role map. A space with no `bg` is transparent; a space with a `bg` is a
coloured blank and renders as one (`.cast` imports keep their filled panels
this way). Instances get one Text prop per slot, defaulting to the text drawn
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
slot crossing a repeat line stretches with it. The slot prop is drawn across
the rect's target rows: word-wrapped by display width (long words hard-break),
a real newline or the literal `\n` escape starts a new line, extra lines are
clipped, and every line takes the slot's left/center/right padding. Text
cells keep the ink of the art they cover (blank cells use `foreground`);
interior spaces in the prop clear the covered art.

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

## 15. Timeline and playback

The timeline panel (§15 of `design-dock.md`) edits frames and plays them. A
document is an animation when `frames.len() > 1`; one-frame documents stay
exactly as they were.

- **The playhead is `App.frame`.** Every tool, pick, the compose walk, the
  clipboard and Edit ▸ Export to clipboard read it. Moving it is view state:
  no undo entry, no dirty flag.
- **Cels.** Each canvas (layer, or object interior) has one cel per frame;
  `hold` reuses the nearest earlier own cel. A click on a canvas row's cel
  sets the playhead and makes that canvas active (a layer row activates the
  layer, an object row enters its interior when it has one).
- **Copy-on-write.** Painting a held cel materializes `Cel::Own` with the
  content it showed, then applies the stroke. The undo entry carries the
  patch and a `FramesOp::Cels` restoring the hold, so undo returns the cel to
  `hold` — content and cel state together. A right-click toggles own/hold
  explicitly with the same copy-on-write materialization.
- **fps** is the document rate: a frame still carrying the old nominal
  duration (`1000/old fps`) is retimed to the new one, while a frame with its
  own ms keeps it. New frames take the current nominal.
- **Structural edits** (insert, duplicate, insert-hold, delete, reorder,
  fps, loop mode, one frame's ms) are each one undo entry. Insert/remove
  carry the per-canvas cel and the widget keys they added or dropped, so
  undo restores content. Frame reordering moves every canvas's cel list and
  every widget track's keys with the frame list.
- **Keys are frame-indexed, so they move with the cels.** Inserting at `i`
  shifts keys at or after `i` by one; duplicating also copies the
  duplicated frame's key onto the new frame; deleting `i` drops the keys at
  `i` (carried in the undo op) and shifts later keys down; reordering
  carries each key with its frame.
- **Insert semantics.** `+` inserts a hold frame after the current one and
  moves the playhead there; `─` inserts a hold before the current one and
  keeps the current content under the playhead; `⧉` duplicates the current
  frame after it with every canvas owning a copy; `✕` deletes the current
  frame (never the last one) after a two-step arm like layer delete.
- **Scrub and reorder.** A press on the frame header sets the playhead;
  dragging along the header scrubs it. Shift-dragging a frame number moves
  that frame to the drop column (one undo entry). Scrubbing never dirties.
- **Flatten is not frame-aware yet.** Widgets are document-global objects, so
  Edit ▸ Flatten widget bakes their frame-0 art into frame 0 and drops the
  nodes.
- **Playback.** `Playback { playing, frame, acc_ms, dir, last }` accumulates
  real time between ticks. A tick advances while the accumulated time covers
  the current frame's `ms`: `once` stops on the last frame, `loop` wraps to
  the first, `pingpong` reverses at either end. At most 8 frames advance per
  tick (a suspended terminal does not replay the timeline); the event loop
  polls for the time left on the current frame, capped at 33 ms, and 250 ms
  when idle. While playing the canvas is read-only (a press pauses), onion
  ghosts are hidden and the widget live clock is off, so the rendered
  frame depends only on its index.

## 16. Keyframes

Widget properties animate on the timeline. A property with a track shows its
value **sampled at the playhead** and holds the last value between keys; an
`Int` may ramp linearly instead.

- **Data.** `WidgetBody.anim: Tracks` maps a prop key to
  `Track { keys: Vec<Keyframe { frame, value }>, interp }`. Keys are kept
  ascending. `interp` is `hold` (default) or `linear`. Wire form:
  `"anim": { "<prop>": { "keys": [{ "frame": 0, "value": 0 }],
  "interp": "linear" } }`; a missing `interp` is `hold`, an unknown one is a
  loud load error. Lists are not animatable in v1.
- **Sampling** (`Track::sample`, `WidgetBody::prop_at`): before the first key
  the first key's value; at or after the last key the last key's value; between
  two keys `hold` keeps the earlier one and `linear` interpolates integers
  (`a + (b - a) * step / span`, truncated toward zero, clamped to `i64`). A
  `linear` track still holds for text, flags and lists — only integers ramp.
  Renderers see sampled props, so `label`, `value`, `progress`, `focused` and
  the rest all animate without per-kind code (`render::sampled_props`).
- **The spinner** rides the playhead: on an animation its glyph is
  `(stored frame + timeline frame) % glyphs`, paused or playing, and the live
  clock is not used. A one-frame document keeps phase-1 live animation (clock,
  paused, `animate widgets` on).
- **Inspector.** When the document has more than one frame or the timeline is
  open, every scalar field row (Int, Bool, Enum, Text) starts with a diamond:
  `◇` no track (`dark_foreground`), `◆` the property has a key at the
  playhead (`accent`), `◈` animated but holding from another frame
  (`dark_foreground`). A press on the diamond keys the value the row shows at
  the playhead (creating the track) or removes that key (the last key drops
  the track). An Int track shows `━` (hold, dim) or `╱` (linear, accent) in
  the row's last content cell; a press cycles it.
- **Editing a tracked property** writes (or updates) its key at the playhead
  instead of the base prop — text and int edits, bool toggles and enum cycles
  alike. The base prop stays as the value frames without a track show.
- **Timeline rows.** Every widget with at least one track gets one row per
  animated property under its object row (or in its place when it has no
  canvas), indented two more cells, labelled `{field label} ◆`. A cell shows
  `◆` where the track has a key, `─` over the frames it holds or ramps from
  its first key, and blank before the first key; the current frame column is
  the usual accent block.
- **Track mouse.** A press on a track cell sets the playhead; a press on a key
  starts a horizontal drag that previews live and commits **one** undo entry on
  release (refused onto a frame that already holds a key); a right-click on a
  key removes it (one entry). Each inspector diamond/toggle/interp change is
  one entry too, from the pre-change node list (`nodes_before`).
- **Undo** restores the whole node list, so keys, tracks and interp travel
  with the widget they belong to. Frame structure edits move keys exactly
  like cels: insert shifts them at or after the insert point, duplicate
  copies the duplicated frame's key, delete drops the keys at the frame
  (the undo op carries them back) and shifts later ones down, and reorder
  carries each key with its frame.
