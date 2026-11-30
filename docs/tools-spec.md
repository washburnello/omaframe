# omaframe tools — algorithm notes

How the shipped tools rasterize, snap and commit. The tool list is
`Tool` in `src/app.rs`; rasterizers live in `src/draw.rs`, entity
detection in `src/entity.rs`, and per-tool gesture state in `src/app.rs`.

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
- All drawing, erasing and snapping act on the **active layer only**.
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
- Erasing a widget's last baked cell drops the widget entity with it.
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

One tool, `s`. A press picks the entity under the pointer, even inside an
existing selection, so a second box is re-picked as a box and moves with its
own attached-line reflow. `Alt`-drag always block-moves the live selection,
whatever is underneath.

Picking is one pure function — `pick(doc, sel_state, cell, mods) -> Pick` in
`src/app/gesture.rs` — shared by the press dispatcher and the hover preview,
so the preview and the action cannot disagree. Detection is re-run on every
press and hover cell, so undo/redo can never strand a drag on a vanished
entity.

### 7.1 Pick priority

1. **Handle** on the live selection (single rect selections only; a multi-cell
   selection offers none): a corner on a selected widget resizes the widget,
   a widget edge handle falls through to its body move, a handle on a detected
   drawn box with a known outline style resizes the box, and any other handle
   rubber-adjusts the selection itself (opposite corner fixed, no undo entry).
2. **Widget** body: the topmost widget entity whose cells are on a visible
   layer. Its baked cells are not re-detected as words, boxes or lines.
3. **Line tip**: a `─`, `│` or arrow head that connects to a body on exactly
   one side; dragging reshapes the last segment from the traced anchor.
4. **Box**: the smallest box enclosing the seed (border or interior) over
   light, heavy, double, rounded and ASCII outlines. A snapped junction or an
   arrow on the perimeter still verifies, so a corner or junction on a box's
   border picks the box.
5. **Word**: a maximal horizontal run of text characters. Stepping follows
   display width, so `日本語` picks as one word; a lone glyph is a one-cell
   word.
6. **Line run**: a straight `─`/`│` run. A corner or junction seed (`┐ ├ ┼`)
   picks the leg it starts or belongs to instead of returning nothing.
7. **Empty**: rubber-band select. Content cells inside the band become the
   selection; a click without a drag clears it.

Every visible layer is searched topmost first (render order). `Alt` inside the
live selection short-circuits to an inside-selection pick, which block-moves
the selection. Shift-click adds a widget, word or box to the current
selection.

A pick also switches the **active layer** to the picked entity's layer:
painting still targets the active layer and undo commits one layer per entry.
Leaving Select for another tool clears the selection.

### 7.2 Hover preview

Select tool only. The hover is memoized on the document generation, the cell,
the modifiers and the selection state; a box-border pick costs ~100–500 µs,
so a stale-key check is the whole optimisation. It freezes while a drag is in
flight and is recomputed on pointer moves, keyboard cursor moves, tool
changes, selection changes, layer visibility, undo/redo and document edits.

Rendering: the picked entity's cells get `accent` foreground + UNDERLINED (no
inversion); a picked handle cell is a solid accent block (`accent` background,
`background` foreground). A live selection keeps its look and hover only adds
the outline. The canvas bottom readout shows a short hint (`Box 9×5 · drag`,
`Word · drag`, `Line tip · drag to reshape`, `Widget button 8×1 · drag`, …)
in place of `Size:`; with nothing hovered the size readout returns.

### 7.3 Word and block moves

Moves are committed in two passes, erase all then paint all, so an
overlapping origin and target resolve deterministically. The moved cells are
protected from the snap pass; only the cells left behind are tidied. A
widget moves with its cells and its `widgets[]` rect is updated in the same
entry.

### 7.4 Box move with attached-line reflow

A detected box drags as an entity: the box content moves, and every traced
attachment is redrawn from its border anchor to its fixed far end as an
L-shaped connector. An arrowhead pointing into the box rides along and keeps
pointing in. The moved box cells are never re-glyphed; only connectors and
their surroundings are snapped.

### 7.5 Line-tip reshape

The tip plus the walk to the first bend is erased, and a new line is drawn
from the anchor to the cursor with vertical-first bending. An arrowhead is
re-pointed along the drawn approach. Releasing on the original cell commits
nothing.

### 7.6 Line slide

A line run slides perpendicular by whole cells, clamped to the attachment
bounds. Connectors on the push side are cleared and on the trail side
extended. The slide patch is snapped, so the run re-junctions at its new
home and its old neighbours unsnap.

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
- Moved entities (box content, line slide, block moves) are protected as
  described in §7.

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
| Box move / resize | 1 (unchanged → 0) |
| Line-tip reshape | 1 (unmoved → 0) |
| Line slide | 1 (unmoved → 0) |
| Block / word move | 1 (unmoved → 0) |
| Selection-handle rubber adjust (no content) | 0 |
| Rubber-band selection alone | 0 |
| Dropper / pencil pick | 0 |
| Delete / cut selection | 1 (empty selection → 0) |
| Layer add / delete / rename / reorder | 1 |
| Pan | 0 |
| Esc cancel | 0 |
