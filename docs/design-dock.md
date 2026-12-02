# Design dock — UI standard (contract for all panels)

Extracted from the four approved concept mockups (`concepts/*.oframe`;
view with `cargo run -q --bin omaframe-export -- --open concepts/<name>.oframe
--export txt`): `tool_picker.oframe`, `color_picker.oframe`,
`canvas.oframe`, `layers.oframe`. (`palette.oframe` exists but is not one of
the four approved concepts.)

This doc is the contract every panel follows. All colors are live theme
variables (`PaintColor::Theme`, resolved per render via `tool_var` /
`theme::resolve`) — never frozen RGB in chrome (see "Live-theme law").

## 1. Frame language

- Outer corners are rounded (`╭ ╮ ╰ ╯`); every place a title or label
  interrupts a border uses square breaks (`┐ ┌ ┘ └`).
  Concept tops: `╭─┐Title┌──…──╮`. Concept bottoms: `╰──…──╯`.
- Side borders are `│` in frame color. Group dividers inside a frame are
  `├<run>┤`: the `├ ┤` ends in frame color, the `─` run in `selection`.
- Borders are exactly `w + 2` cells wide (`w` = inner content width);
  measure with `disp_w` (display cells, never `chars().count()`), truncate
  with `truncate_to` (never splits a wide char: a wide glyph with 1 cell
  left is skipped, not pushed).
- Menu exception: the File panel's actions live IN the top border
  (`╭─┐New┌─┐Save┌─┐SaveAs┌─┐Open┌─┐Edit┌──…──┐Settings┌─┐Quit┌─╮`); the
  title role is carried by the `File:` row label instead (§8).
- Dropdown exception: the Edit menu is a framed popup hanging under the menu
  block at the Edit button's left edge (§8). It uses the normal yellow frame,
  a title-role `Edit` in the top border, full-bleed accent hover rows, dim
  disabled rows, and `├─┤` dividers in the group-divider roles.
- Canvas exception: the top/bottom borders carry readouts, not a title
  (`╭─┐Origin:{ox},{oy}┌──…──┐Cursor:{cx},{cy}┌─╮`,
  `╰─┘Size:{WxH}└──…──╯`); right end of the top is the fixed `┌─╮` break.
  Inside an object's interior the top border carries the breadcrumb instead of
  `Origin` (§6). While the Settings panel is open it takes the canvas box and
  carries the `Settings` title instead (§13).
- Status exception: the very bottom terminal row is one borderless,
  full-width status line, below every panel (§10). All other layout lives
  in the rows above it.
- Dialog exception: modal dialogs recede over a dim backdrop — the whole
  layout behind them is cleared to the app background (the bottom status
  line stays readable). The file dialog names its verb in the top border
  (`Open`, `Save as`, `Save and quit`, `Save and open…`, `Save and new`) on
  dark-foreground chrome. Its middle band (header, rule, data rows) uses
  lighter-background borders/dividers; its sidebar places are accent rows
  (plus an optional `~Recent~` group header) and the path row is
  light-foreground. Unsaved is a fixed 47×10 box titled `Save changes?`
  (`Quit omaframe?` when nothing is dirty): title, blank, subject, pending
  action, blank, three 13×3 rounded button boxes (Save | Don't save | Cancel,
  or Quit | Cancel on a clean doc).

## 2. Color roles (theme var → usage)

| Theme var | Used for |
|---|---|
| `yellow` | Panel frames: top/bottom borders, `│` sides, `├ ┤` divider ends, menu border breaks, tools/palette tabs dividers |
| `dark_foreground` | Modal dialog frames (file + unsaved: borders, sides, button boxes), `~Group~` headers, the File row's dim folder + right-aligned note + dim `.oframe` suffix, canvas label words + numbers (`Origin`, `Cursor`, `Size` digits), status-line hover hint, resting scrollbar ends and thumb, the Layers onion button while off, onion-skin dim ink (every layer but the active one, and every ghost frame) |
| `lighter_background` | File-dialog middle band (header/rule/data borders + column dividers) |
| `light_foreground` | Panel titles (`Tools`, `Colors`, `Layers`, `File:` label), scrollbar `▲ ▼` ends and `┃` thumb, dialog path row + caret ink, inspector field values / resolved colour names |
| `foreground` | Body text and glyphs: inactive tool rows, layer names/eyes, add row, pot radios (`○ ● ◉`), dialog rows/buttons/message, unsaved title + button labels |
| `background` | Text sitting ON an accent block (active-row glyphs/labels) |
| `accent` (field `t.accent` for block fills; resolved var for dialog chrome) | Active/selected full-bleed blocks (active tool, active tab, active layer, selected dialog rows, inline File-row field buffer), dialog sidebar places + confirm frame + `create folder` affordance, the primary Save button of the unsaved modal, Save-family menu actions, `-empty-` row text, search magnifier + caret, scroll arrows in palette grid, stepper label, inspector type header / expanders / `+ add` / overridden colour names / edit buffer block, the last (active) canvas breadcrumb segment, the entered canvas's object origin guide (dimmed) |
| `red` | Hotkey letter on an active block, layer delete `x`, inspector list-item delete `x`, dirty `*` on File/Save, the armed `Overwrite` confirm frame + label, status-line errors (text + `▏` marker) |
| `selection` | Divider `─` runs, scrollbar `│` track, `:` separators in readouts, status-line info/hint marker |
| `lighter_background` | Canvas doc −1 guides (`┊`/`┄`, vertical wins the crossing) |
| `dim` | Legacy value, no longer used in chrome (palette + dialogs migrated to the dock standard) |
| `highlight` (field) | Cursor cell background (`bg`, with `bg`-colored fg + BOLD) |
| `muted` | `File:` colon, status-line info message text |

Notes:

- Structural block fills use the `Theme` struct fields (`t.accent`,
  `t.bg`, …) directly — they always exist (built-in defaults), while a
  named variable falls back to `foreground` on themes that lack the key.
  Hue roles (frame yellow, radios, readouts) go through `tool_var`.
- The app is mouse-only for now: labels carry no hotkey letters and chrome
  never highlights one.
- `orange` / `brown` have no ANSI slot: they resolve via snapshots, else
  `foreground`.

## 3. Spacing / width rules

- Left rail defaults to 17 outer = 15 inner (`LEFT_W_DEFAULT`), matching both
  concept pickers; it can be dragged to 15–40 outer. Tool rows use 4
  pre-label cells (`␣<icon>␣␣`; the two-cell `Tt` Text icon takes one gap
  cell, so the label still starts at offset 4). Every tool row is always
  listed; a tool's option rows appear indented under it only while that tool
  is active: Box and Line → `chars` (shape objects off, raster characters
  on) then `sharp`/`round`/`hollow`; Text → `bold`/`italic`. Dividers keep
  the tool groups apart (pencil+erase | box+line | color+fill+dropper | text |
  select+move+pan). That is 15 rows with a plain tool active and 19 at most
  (Box or Line), so the default 20-row rail never scrolls; a tool change
  still scrolls its tool and option block into view, the wheel still scrolls.
- Toggle state indicator sits two cells before the scrollbar column (inner
  offset 13 at the 17-wide default) with one trailing space.
- Colors rows: radio at x1, then the swatch fills the rest of the content
  (inner width − radio − the reserved bar column), so a wider left rail shows
  longer names. The swatch is solid, not glyph-filled: every cell carries the
  entry's resolved theme colour as its background, and the label starts at the
  swatch's second cell (one swatch-coloured cell to its left). Background and
  Foreground label their entries with 1-based indices (`1`–`4`); Accent,
  Colors and Brights use the entry names (`accent`, `selection`, `muted`;
  `red`, `orange`, …; Brights drops the `bright ` prefix its header already
  carries). Labels truncate by display width and never reach the bar column;
  their ink is picked per render for contrast (§9). Rows pad to the content
  width so the bar lands in its column.
- Layers delete `x` sits two cells before the content end (one spacer
  before the bar): `x ␣ ┃`.
- Layers title bar: `╭─┐Layers┌───┐◧ ↑ ↓┌─╮`. The onion button sits one cell
  group left of the reorder arrows (each button owns its glyph plus the cell
  to its right, so its right half is never a dead cell). Onion on = `accent`,
  off = `dark_foreground`; the arrows stay `foreground`. Below 20 outer cells
  the title falls back to plain `Layers` and the buttons are not drawn (or
  clickable).

### Layers panel tree

- The list is a tree of z-order rows, topmost first: `~add_layer~` and
  `~add_folder~` action rows, then every layer with its objects nested beneath
  it by parent link. Siblings read topmost first; the active layer (or, while
  inside an object, the entered object) is the full-bleed `accent` row, the
  selected row uses the same block, and a hovered row tints its name `accent`
  (colour only, never an outline).
- Row anatomy: expander `▾` expanded / `▸` folded (only when the row has
  children), eye `F06E`/`F070`, then the layer name, or on an object a kind
  glyph (folder, box, oval, line, `▦` widget) and the object name. The red
  `x` sits on the content's last two cells: layers as today (active,
  unprotected row only), objects on every row. Object `x` deletes the object
  and its descendants; both use the two-step arm.
- Indentation is two cells per depth (layers depth 0, their root objects
  depth 1); past four levels the indent stops and a `›` marks the depth. The
  scrollbar is the shared persistent bar over the whole row list.
- Collapsed state belongs to the session (never the file): a folded layer or
  object hides its subtree, and the fold survives selection and undo.
- Clicks: a layer row activates that layer and leaves any entered interior; an
  object row selects it as an object (`Sel::Objects`) and, when it has an
  interior, enters it so drawing tools target it. A double-click on a name
  starts the inline rename (layer or object, one undo entry). The eye toggles
  visibility without an undo entry; the `x` arms, then deletes with one undo
  entry. `~add_folder~` creates a folder on the active layer, inside the
  entered object when one is open.
- Dragging an object row: dropping onto a folder or an object with an
  interior makes it that object's child; dropping onto any other object row
  makes it that row's sibling, directly above it in z-order; dropping onto a
  layer row moves it to that layer at the root. A node can never land inside
  its own subtree. Runtime rects stay absolute, so reparenting never moves art
  on screen. One structural undo entry per drop.
- The title-bar reorder arrows move the selected object among its siblings
  (keeping its descendants together); with a layer row selected (or nothing
  selected) they move the active layer in the stack.

- Onion skin (view only, never in the document file, an export, a copy, a
  flatten or a pick): while on, every layer except the active one — and, once
  the document has more than one frame, the previous and next frames under the
  current one — is re-inked to `dark_foreground` with its glyph kept and its
  background dropped, so only the ghost outline reads. The active layer on the
  current frame renders normally. With one layer and one frame the toggle has
  nothing to dim, which is the resting state. The title-bar button and the
  Settings row (Canvas ▸ `onion skin`) share one persisted state
  (`onion_skin` in the options file, off by default).
- The document origin guides (`┊`/`┄` at the −1 row and column) follow
  Settings ▸ Canvas ▸ `show origin guides` (on by default, persisted as
  `origin_guides`); off draws empty cells, nothing else.
- Inside an object its **object origin guide** uses the same glyphs at the
  interior's own −1 row and column (`interior_rect.x - 1`,
  `interior_rect.y - 1`), in `accent` with the DIM modifier — a different role
  from the canvas guide so the two levels never read alike. Same gate, same
  empty-cell rule, vertical wins the crossing; at layer level only the canvas
  guide exists.
- Panel columns are separated by 1-cell breathing gaps (`GAP_W`) that
  belong to no panel (clicks there do nothing).
- Menu: `MENU_H = 3` rows (item border, File row, bottom border); item hit
  rects follow the rendered border at fixed offsets from the outer left edge
  — see §8. The bar picks the richest style that fits: full `┌─┐` separators
  with `Settings` and `Quit` words, then tight `┌┐` separators, then a gear
  glyph for Settings, then a close glyph for Quit. Narrow centers clip
  trailing items (possibly to zero width) instead of spilling; a zero-width
  rect is not clickable, and the right-aligned tails are reserved before the
  label group clips.
- Dialog is 75×28 max (`min(75, w-4)` × `min(28, h-2)`, min 53×13);
  places sidebar 19 wide (accent rows) then ONE path row; the top border
  carries the verb; header underline rule across the data columns; a
  permanently reserved message row (errors, overwrite alarm; blank while
  clean) so the list never jumps between states; three 11×3 bottom button
  boxes (`Cancel` left, `+Folder` beside the confirm — Save pickers only,
  `Open`/`Save`/red `Overwrite` right) at exact hit rects. Under 69 columns
  the Size and Modified columns are dropped so the name column keeps at
  least 24 cells. The inline `New Folder` naming row borrows the first list
  row and the entries scroll under it.
- Unsaved modal is fixed 47×10 centered over the dim backdrop: title, blank,
  subject, pending action, blank, three 13×3 rounded button boxes
  (Save | Don't save | Cancel; Quit | Cancel when the doc is clean).
- The right column defaults to a quarter of the terminal width, 20–28 outer
  (18–26 inner) and can be dragged to 20–60 outer; 80 columns keep 20 so the
  menu bar keeps Quit, wide terminals get room. Both column widths are stored
  as fractions of the terminal width. The canvas keeps at least 21 inner
  columns: an over-wide stored proportion gives way at the column bounds
  instead of squeezing the canvas below that. Palette: 2 tab rows, divider,
  search row, divider, then the grid; on the Glyphs tab a `◀ {category} ▶`
  stepper row + divider insert above search (search + grid shift down two,
  box minimum 8 → 10 → 11 with the caption). The widgets box sits between
  palette and layers (see §11 for its list and inspector contracts).
- Right-column heights default to palette 40% / widgets 35% / layers 25% of
  the column, held above the minimums (palette chrome, widgets 7 outer,
  layers 4 outer); the layers box is no longer capped at 7 rows, it scrolls
  when the layer list outgrows its share. When even the minimums do not fit
  (a very short terminal) the legacy auto split takes over — palette
  minimum, widgets half of what remains, layers capped at 7 and dropped
  first — so boxes never overlap.
- Left-column heights default to the whole tools rail above a five-row
  colors minimum (the pre-resize shape); once dragged they follow the stored
  proportion, with tools and colors both holding at least 5 outer rows.
- In the list/inspector modes the widgets box keeps its proportional share
  of the right column (default 35%, at least 7 outer rows), never squeezing
  the palette below its minimum chrome. The kind list and the Inspector
  scroll inside it (see §11). In the widget builder the palette keeps its
  share and the builder box takes the rest of the column; the layers box is
  hidden (§11.5).
- Resizable borders: the horizontal border row (the upper box's `╰──╯`
  bottom edge) between Tools|Colors, Palette|Widgets and Widgets|Layers, the
  canvas/timeline seam while the timeline is open (§15), and the two inner
  vertical column edges. The hit zone is that border
  row/column itself. Hovering or dragging paints it `accent` and shows
  `drag to resize · double-click resets` on the status line; a double-click
  clears that border's stored proportion (the box it moves returns to its
  default). Drags update the layout live and write
  the options once on release. Sizes persist as permille fractions
  (`panel_left_w`, `panel_right_w`, `panel_tools_h`, `panel_palette_h`,
  `panel_widgets_h`, `panel_layers_h`, `panel_timeline_h`; `0` = default), so
  they scale with the terminal and old options files load unchanged. When pointer shapes are
  effective (§14) a hovered seam does not take the accent recolour: the
  resize cursor (`ns-resize` on horizontal seams, `ew-resize` on column
  edges) carries the affordance instead; the accent hover stays the fallback
  everywhere else.
- Minimum terminal 60×17 (`MIN_W`/`MIN_H`): the last row is the status
  line, the body above it is the old 60×16. Below the minimum a one-line
  guard message replaces the whole layout, and the dialog renders nothing.
- Status line: one full-width row on the very bottom terminal row, outside
  every panel (`LayoutAreas::status`); no frame, app background. Panels
  lose one row of height relative to an un-reserved screen.

## 4. Iconography (Nerd Font glyphs; fall back gracefully, never panic)

- Tools: pencil `F040`, erase `F12D`, box `F096`, line `EF0F`,
  color `EE72`, fill `EE3F`, dropper `F1FB`, text literal `Tt` (not a
  glyph), select `EFA5`, move `F047`, pan `F256`.
- Tool option rows appear only under their active tool, indented like any
  row: `chars` `F040`, and the outline radios (`sharp` / `round` /
  `hollow`) under both Box and Line. Labels name the option so the row reads
  without its glyph (`chars`, `sharp`, `round`, `hollow`, `bold`, `italic`).
- Toggles: round `F1DB`, bold `F49D`, italic `F49F`; state `F49E` on /
  `F10C` off. The shape/characters `chars` row and the text toggles read as
  square checkboxes (`F046` on / `F096` off), the outline radios as radio
  buttons (`F192` / `F10C`).
- Layers: eye `F06E` / eye-off `F070`; delete `F52F` (red on accent,
  REVERSED + red spacer block while armed); onion skin `F24D` (clone/ghost
  copy) in the title bar, `accent` while on and `dark_foreground` while off;
  tree expanders `▾` expanded / `▸` folded / `›` past the indent cap; object
  kind glyphs folder (`assets/nerd.txt`), box `F096`, oval `○`, line `EF0F`,
  widget `▦`.
- Dialog: folder glyph for dirs + sidebar places (`assets/nerd.txt`,
  `D` fallback); file rows are bare names; `+Folder`, `Cancel`,
  `Open` / `Save` wording in rounded boxes (confirm accent, dark while
  invalid, red while the overwrite guard is armed).
- Tabs: active tab is `> Name` in a full-bleed accent block; inactive tabs
  are `  Name` in plain foreground.
- Stepper: `◀ {category}` left + `▶` right-aligned (left half steps
  back, right half forward; category name in `dark_foreground`, arrows
  `light_foreground`); search ``, caret `█`, empty grid `no match`.
- Swatches: solid theme-coloured background runs with an in-swatch label
  (§3), inked by contrast (§9); radios `○ ● ◉` (§7).

## 5. Scrollbar spec

- One shared renderer (`frame::draw_scrollbar`) and one shared hit
  (`geometry::hit_bar`) own every bar. The renderer paints the bar DIRECTLY
  into the buffer at a fixed rect — the rightmost inner column of the panel's
  scroll area, every row of it — independent of how many content rows exist.
  Bar cells are never appended to row spans.
- Glyphs: `▲ ▼` ends, `┃` thumb, `│` track. Panel bars: ends + thumb in
  `light_foreground`, track in `selection`. Dialog and browser bars: ends +
  thumb in `foreground`, track in `accent`.
- Persistent, right-side, own column: every scrolling surface reserves its
  last inner column unconditionally, so content width is always
  `inner width − 1` (it never changes with overflow). The bar is drawn on
  every row, including filler rows below the last content row.
- Resting state (everything fits): ends in `dark_foreground`, thumb `┃`
  across the whole track in `dark_foreground` (a quiet column — nothing
  scrolls). Arrows and track clicks are no-ops then. With fewer than three
  rows there is no room for ends or a track, so the column is a plain `┃`.
- Dividers and full-bleed rows (group rules, entry dividers, active accent
  blocks, selection/hover rows) stop at the content edge: the bar column never
  takes a divider glyph. A box-joining divider crossing the bar reads
  `├──────────┃│` (left joint, rule across the content, bar cell, right
  border); the right end is the plain side border, never a `┤` that would
  replace the bar cell. The bar is painted LAST, so it always wins its column.
- Surfaces: tools rail, Colors, Layers, the widgets list (below the style
  picker, search row and divider), the Inspector (its full inner height), the
  slot panel (below its three readout rows), the widget builder's slot list
  (below the header rows, above the preview), the palette grid, the file
  dialog list, and both widget-browser panes.
- Geometry (`scrollbar_geom`): no proportional thumb while everything fits
  (the resting bar shows the full track); track = visible − 2; thumb length =
  `max(1, visible*track/total)` capped to the track; thumb start scales
  `scroll*(track−thumb)/max_scroll` so both ends land exactly.
- Interaction: arrows step; a track click jumps proportionally, ends exact
  (`bar_track_target`); thumb press grabs for a drag (absolute thumb-follow
  for stored-scroll panels, relative for the selection-following dialog
  list). Release ends with no click action. The slot panel and builder slot
  list drag their stored offsets; the widget-browser panes step/jump their
  selection (single-click only). Single-row legacy palette arrows: up wins,
  down unreachable.
- Hit order: consult the scroll hit BEFORE the item hit; content hit-tests
  reject the bar column unconditionally, so render and hit geometry agree.
- Dialog/palette minimums: the palette grid draws its bar from two rows up;
  below that the legacy last-slot arrows apply instead.

## 6. Number / readout formats

- Canvas: `Origin:{ox},{oy}` left, `Cursor:{cx},{cy}` right (signed ints,
  no padding); bottom `Size:{W}x{H}`, or `Size:empty` when there is no
  content. Label words + digits in `dark_foreground`, `:`/`,` in
  `selection`. The bottom readout always shows the size; Select hover
  hints moved to the status line (§10).
- Canvas breadcrumb (inside an object): `Layer › name › name`, replacing the
  `Origin` readout in the same border slot; the `Cursor` readout stays right.
  Segments are the active layer then the entered objects outermost-first, so
  the last one is the canvas being edited: the ` › ` separators in
  `selection` (the readout separator role), the inactive names in
  `dark_foreground`, the last name in `accent` + BOLD, over the same yellow
  frame. It truncates per segment by display width (a segment that
  does not fit ends the row) and never splits a wide char; every visible
  segment is a click target (jump to that level, the layer segment leaves
  fully). When even one segment does not fit, the border falls back to the
  truncated plain string.
- Search row: ` {query}█ {shown}/{total}` when focused, ` {query}
  {shown}/{total}` when filtering unfocused, ` search… {total}` when
  empty (whole empty row in `selection`, counts `dark_foreground`
  otherwise).
- Dialog list: no type column (Name / Size / Modified; Size and Modified
  drop before the name goes under 24 cells); sizes `—` for dirs,
  `{n} b` / integer-or-1dp `kb` / `mb` / `gb` (`14kb`, `1mb`); modified is a
  `YYYY-MM-DD` UTC date; header `Name ▼`, `Size ▼`, `Modified ▼` (muted,
  static indicators).
- File row: the label follows the document mode (`File`, `Style`,
  `Widget`), then the folder in `dark_foreground` truncated from the LEFT
  with a `…` (the deepest part survives), the name in `foreground` (never
  truncated before the folder), a red `*` straight after the name when
  dirty, and a right-aligned `dark_foreground` note when it fits:
  `saved HH:MM` on a clean written file, `not saved yet` for a bound path
  that has never been written. An unbound document shows `untitled`.
  Directory/name/`*` never push the note below eight folder cells; the note
  gives way first.
- Headers: ` ~{Group}~` (one leading space, tildes, `dark_foreground`);
  `  -empty-` transparent-bg row; `  ~add_layer~` action row.
- Paths everywhere use the same `~`-shortened form (`~` replaces `$HOME`
  only at a real home prefix).

## 7. Radio / toggle / active-row conventions

- Colors pots: `○` bg pot holds this color, `●` fg pot, `◉` both;
  `-empty-` row shows `○` while the bg pot is transparent, blank otherwise.
- Tool toggles: on/off indicator glyph at inner offset 13 (§3).
- Active row (tools, layers, tabs, dialog rows): full-bleed accent block,
  glyphs in `background`; inactive rows are transparent (`foreground`). A
  hovered Layers row tints its name `accent` instead of drawing anything.
- The two selection tools never mix:
  - **Select** selects raw cells of the current canvas (a layer, or the
    entered interior): a click grabs the run of connected cells under the
    pointer, a band grabs every cell inside, Shift toggles a run in/out, a
    drag moves exactly those cells. Every selected cell renders REVERSED.
    Select never shows handles and never picks words, boxes or objects.
  - **Move** selects objects by id: the deepest node under the pointer
    (box/oval/line/widget art or interior area), topmost in z-order,
    Shift toggles objects, a band from empty space takes objects fully
    inside. Every selected object's own art cells render REVERSED.
- Handles (Move only, exactly one object selected) are screen-space chrome:
  a box/oval/widget shows `◆` at each outside corner and `■` at each outside
  side midpoint (`accent` fg, BOLD); a line shows `◆` on its two resolved
  ends instead of a rect. A hovered handle is a solid accent block (`accent`
  bg, `background` fg). They are overlays: drawn over whatever that cell
  holds, clipped at the canvas edge, never committed to the document. A
  single-row widget (a kind whose default render is one cell tall) offers
  W/E only; multi-object selections show none (they move from any selected
  cell). Hit slop is one cell (Chebyshev, exact handle first); an object's
  own rect cells are never handles.
  The live rubber-band outline is accent fg + UNDERLINED on its border cells,
  not a filled rect. The cursor cell composes (never hides a selection); a
  copy flash adds BOLD to the selected cells.
- Hover tint (both selection tools): the cells a press would grab are tinted
  accent fg + BOLD — no underline, outline, dash or inversion. Select tints
  the cell run (or the live cell selection); Move tints the object's own
  glyphs, its interior contents and children (no outlines), and the whole
  selection when the pointer is over a handle or inside a multi-selection.
  Inside a live selection hover only adds BOLD. A picked handle is a solid
  accent block (`accent` background, `background` foreground).
- Armed delete: the `x` renders REVERSED and the spacer right of it lights
  red-on-accent, so the two cells read as one lit button (3 s timeout).
- Dirty File/Save `*`: red, BOLD.

## 8. Menu contract (File panel + Edit dropdown)

- Items live in the top border, positions relative to the menu block's left
  edge. Full style (`w >= 56`): `New` at 3 (3 wide), `Save` at 9 (4),
  `SaveAs` at 16 (6), `Open` at 25 (4), `Edit` at 32 (4), with `┌─┐`
  separators. Tight style: the same labels with `┌┐` separators at 3, 8, 14,
  22 and 28. Render spans MUST reproduce the resolved offsets exactly;
  `hit_menu` maps the same rects, and narrow terminals clip trailing items.
- `Settings` and `Quit` are right-aligned tails: `┐Settings┌─┐Quit┌─╮` at
  full width; `┐⚙┌` (gear) and `┐✕┌╮` (close) replace the words as room runs
  out. The geometry reserves the tails first, then fits the label group, so
  the menu is never unreachable by mouse at the minimum terminal size.
- Wording (disambiguation: users confuse Save vs SaveAs vs Load):
  `New` (blank doc, two-step when dirty), `Save` (write current path;
  accent BOLD — the primary write), `SaveAs` two-tone (`Save` in
  foreground + `As` in accent BOLD, 6 cells total), `Open` (file picker;
  renamed from `Load` to match the dialog's `Open` button —
  `MenuAction::Load` is unchanged, behavior identical), `Edit` (action
  dropdown), `Settings` (the settings panel, §13), `Quit`.
  Grouping: write actions carry accent, navigate actions (`New`, `Open`,
  `Edit`, `Settings`, `Quit`) carry foreground.
- File row: `│`(yellow frame) `{label}`(title role: `light_foreground`
  BOLD) `:`(`muted`) folder (`dark_foreground`, left-truncated with `…`)
  name (`foreground`) dirty-`*` (`red` BOLD) … `saved HH:MM`
  (`dark_foreground`, right-aligned). The label is `File` normally, `Style`
  in style-template mode and `Widget` in the widget builder, where the mode
  is named after the value (`Style: name (template)`).
- File-row interactions (all mouse): clicking the name edits it in place —
  a one-line field with the stem preselected and the `.oframe` extension
  shown dim after it; `Enter` = Save As that name in the same folder (the
  old file is untouched), `Esc` / click-away cancels. Clicking the dim
  folder edits the whole `~`-shortened path in the same field; `Enter` uses
  it as the document's folder (a bound document is written there under its
  name, an unbound one only remembers it), and a missing folder shows a
  clickable `create folder` affordance instead of failing silently. In
  style-template and builder modes a click runs their style/widget rename.
  Hover shows the full path plus
  `click name to save as · click folder to change folder` on the status
  line. An on-disk rename is the Edit menu's `Rename file on disk…` (moves
  the file and keeps the document bound; refuses to overwrite).
- Frame: yellow concept chrome — `╭─┐` start, `┌─┐` breaks between items,
  `╮` end; yellow `│` sides; `╰──╯` bottom via the shared `tools_bottom`.
- Edge buttons (concept `filebar.oframe`): a button ON a window edge hangs
  its text between angle-down breaks on the top edge (`┐Quit┌─╮`) and
  angle-up breaks on the bottom edge. Interior buttons keep square
  `┌─┐` breaks. At tight widths the separator's single `─` cell is dropped,
  leaving adjacent square notches (`┌┐`).
- Edit dropdown: 32 outer × `items + 2` cells, anchored at the Edit button's
  left edge, 3 rows down (below the menu block). Rows: 1-cell border, one row
  per item, 1-cell border. Item rows pad one leading/trailing space; a hovered
  enabled row is a full-bleed `accent` block with `background` ink; disabled
  rows are `dark_foreground`; dividers are `├`/`┤` yellow ends over a
  `selection` run. A click outside the popup closes it; `Esc` closes it.
  Items: Undo, Redo, Cut, Copy, Paste, Delete, Select all, Export to
  clipboard, Add frame, Show timeline, Hide timeline, divider, Flatten
  widget, Convert to characters, Convert to shape, Save selection as widget,
  Cycle box style, Toggle arrowheads, Swap pots, Toggle preview light/dark,
  Update styles from library, Rename file on disk… (on short terminals the
  trailing items clip; the write/navigate group and the timeline items stay
  reachable at 24 rows).
- Settings: the button toggles the canvas-replacing panel of §13 and reads
  active (`accent`) while it is open; the panel's own ` close ` word and `Esc`
  close it too.

## 9. Live-theme law

- Every chrome color is a live theme variable resolved on every render
  (`tool_var` → `theme::resolve`), or a `Theme` struct field for
  structural fills. No `Color::Rgb` literals, no cached styles in chrome.
- Text sitting on a theme-coloured fill (Colors swatch labels) picks its ink
  per render: `theme::on_color` returns whichever of the theme's `foreground`
  and `background` has the higher WCAG contrast ratio against that fill, so a
  label stays readable on every theme. Non-RGB fills fall back to ANSI 0–7
  dark / 8–15 light.
- A theme switch re-tints all chrome without touching the file; frozen RGB
  cells are untouched by design.
- All chrome measuring goes through `disp_w`; all fitting through
  `truncate_to` / `fit_to` (exact-width pad). Never `chars().count()`.

## 10. Status line (bottom row)

- One borderless, full-width row on the very bottom terminal row, under all
  panels (`LayoutAreas::status`). No title, no frame; the row background is
  the app background (`t.bg`).
- Marker: a single `▏` at column 0, then one space. Content truncates by
  display width (`truncate_to`), so the row never wraps or panics at narrow
  widths. An empty line renders nothing.
- Roles: info messages in `muted` with a `selection` marker; errors in
  `red` BOLD with a `red` marker; the Select hover hint in
  `dark_foreground` with a `selection` marker.
- Message lifetime: `App::set_status` shows for `STATUS_MS` (~4 s) and then
  clears. `App::set_error` is sticky — red until the next mouse press — and
  is reserved for failures (save/load/export, clipboard). The event loop
  expires info messages on its 250 ms tick. Keys only dismiss errors while a
  field has focus.
- Timeline: while the timeline plays, and at rest while its panel is open
  (and nothing else has the line), the line carries
  `frame 03/08 · 12 fps · loop` in the hint role.
- Hover hints: on the Select and Move tools, when no message is live and no
  modal/overlay is open, the line carries the hover pick —
  `box 9×5 · drag`, `oval 4×3 · drag`, `line · drag`,
  `Widget button 8×1 · drag`, `handle · drag to resize`,
  `line end · drag to attach or detach`, `12 cells · drag`,
  `2 objects · drag`. Nothing shows when nothing is hovered. A draggable
  panel border takes precedence for any tool and shows
  `drag to resize · double-click resets`.
- Inside an object's interior the idle hint is
  `inside <name> · Esc or click the breadcrumb to exit` (also what a press
  outside the interior reports). A hover pick still wins while one is live;
  the interior hint fills the gap at rest.
- Swatch hover (any tool): a Colors swatch shows its full theme variable
  name — `darker_background · left-click fg · right-click bg` — while no
  message is live and no modal/overlay is open. Resize hover wins over it.
- Onion-button hover (any tool): `onion skin · click to dim other layers`
  while off, `onion skin on · click to show every layer` while on, under the
  same suppression rules. The Colors, onion and File-row hints all give way
  to a live panel-border resize.
- Dialog messages: the file dialog keeps its own inline error row while a
  dialog is open; failures raised there are mirrored to a sticky status
  error, so a message raised behind a modal is never invisible. The press
  that closes the dialog starts the next message lifecycle.
- File paths use one `~`-shortened form everywhere — the File row, hover
  hints and statuses all read `~/Work/x.oframe`. A failed write or read
  names the path and the next step (`can't write ~/ro (permission denied) ·
  use Save as`, `can't open ~/x (not valid .oframe JSON) · pick another
  file`), and a failed plain Save opens the Save As picker with that line
  inline.
- File-row hover: `~/Work/x.oframe · click name to save as · click folder to
  change folder` (template/builder modes: `{name} (template) · click to
  rename`). The hint obeys the usual message/overlay suppression.
- Chained flows keep the final truthful message: a cancelled chained Save As
  says `quit cancelled · nothing saved` (`open cancelled · nothing saved`,
  `new cancelled · nothing saved`); `discarded` is never claimed up front — a
  cancelled Open after Don't save says `open cancelled · changes kept`, and a
  successful replacement just reports `opened …` / `new blank canvas`.
- Wording: short, lowercase, ` · ` between clauses. Do not echo state the
  panels already show (active tool, palette tab, active glyph category,
  active layer); keep onboarding hints and mutation confirmations.

## 11. Widgets panel and inspector

The right-hand box is the Widgets panel normally and the Inspector while
exactly one widget is selected (`Sel::single() == Ent::Widget`). Deselecting
or selecting anything else returns to the list. Multiple widgets keep the
list (no multi-edit).

### 11.1 Widgets list (no single widget selected)

Style-template mode replaces this list with the slot panel (§11.4).

- Same box as before: its share of the right column (default 35%, at least 7
  outer rows) and the right column's width, sitting between palette and
  layers. The list itself scrolls inside it.
- Row 0 is the style picker: `◂ {style} … ▸ ▦` (arrows in
  `light_foreground`, name in `foreground`, browser affordance `▦` in
  `accent`). Clicking `◂`/`▸` cycles the style (`◂` is the first cell, `▸`
  the third-from-last); clicking the name or `▦` opens the widget browser.
- While an inline duplicate/rename runs, row 0 becomes ` dup {buf}█` (or
  ` ren {buf}█`), buffer on an `accent` block with `background` ink, caret
  `█`. A click in the panel does not disturb it; Enter commits, Esc cancels.
- Row 1 is a search field (` search... {n}`, or ` {query}█ {n}` while
  focused) in the palette search's interaction language: click to focus,
  click to focus, typist keys filter by kind name or category,
  Backspace edits, `Enter` or a click elsewhere leaves, `Esc` clears and
  leaves.
- Row 2 is a `├─…─┤` divider (yellow ends, `selection` run), matching the
  palette column.
- Then the entry list: category headers ` ~Containers~`, ` ~Data~`,
  ` ~Controls~` (`dark_foreground`), each followed by its kinds in registry
  order, then the selected style's freeform widgets grouped under their own
  categories (usually `~Custom~`) after the built-in groups. A header is not
  clickable; widget entries are.
- An entry is a title row plus its snippet beneath it:
  - Title row: ` {name}` in `foreground`; a freeform widget shows its bare
    name (no `custom:` prefix). A hovered entry's title takes the `selection`
    role. The armed entry's title row stays the existing full-bleed `accent`
    block with `background` ink.
  - Snippet: the widget rendered **at snippet size** with the kind's default
    props **in the picker's style**. Height is `min(default height, 4)` rows,
    raised to the kind's minimum (also capped at 4, so a 5-row dialog still
    draws 4) and one row for every single-row kind. Frames close at snippet
    size (a window draws its top, body rows and bottom border), never a crop
    of the default-size render. Width is the panel's content width for kinds
    that fill their box; leaf controls (button, checkbox, radio, toggle,
    dropdown, spinner, scrollbar) and freeform widgets without repeat columns
    keep their catalog/drawn width, left-aligned and clipped to the panel.
    Snippet cells keep their resolved live theme colours. A spinner or an
    animated freeform widget animates here on the wall clock while `animate
    widgets` is on (static when it is off), and the loop only ticks while an
    animated snippet is in the visible window.
- Entry dividers: a `├─…─│` row (yellow `├`, `selection` run) spanning the
  list content and stopping at the scrollbar column, which keeps the bar;
  the right end is the plain side border. A category header sits between
  dividers (`divider, header, entry…`), so the sequence never doubles up; no
  divider appears directly under the search divider or at the bottom edge.
  Divider rows are part of the shared row map and are not clickable.
- The list window never opens on a divider: the shared window start clamps the
  offset and steps past a leading divider (wheel notches and bar jumps skip
  those offsets), while a divider at the maximum offset only shortens the
  window by one row so the last entry stays reachable. Render, hit-testing,
  the wheel and the bar all read that one start.
- Clicking anywhere in an entry (title or snippet) arms that widget;
  double-click does the same. `next/previous widget kind` and palette arming
  keep the armed entry's title row scrolled into view.
- Scrolling is by rows (entries have variable height); render and hit-test
  share one row map, so the wheel, the bar's arrows/track/thumb and click
  mapping always agree.
- Scrollbar: the shared persistent bar over the list sub-rect only (the
  picker, search row and divider keep their cells), `▲ ▼` and `┃` as in §5.

### 11.2 Inspector (one widget selected)

- Same minimum-7-outer-row box as the kind list (its share of the column,
  five or more inner rows), so the palette keeps its normal grid; the field
  list scrolls inside it. The shared persistent bar sits in the last inner
  column over the full inner height (§5); content keeps its width whether or
  not the rows overflow.
- Title role: `Inspector` (the box is 20 outer / 18 inner; longer titles
  do not fit the `╭─┐Title┌…╮` budget). Row 0 carries the identity:
  ` {kind} · {w}×{h}` in `accent` BOLD. Row 1 is the instance style
  (` style` left, name right-aligned; a non-built-in style is `accent`,
  `omarchy` is `light_foreground`): left-click cycles forward, right-click
  backwards, one undo entry.
- Then the kind's schema fields in declaration order, then a
  ` ~Colours~` header and one row per role that kind's renderer actually
  reads (a button gets `text`, `selected_fg`, `selected_bg` — not
  `ok`/`err`/`fill`/`empty`). `layer` is never shown.
- Field rows: ` {label}` (`foreground`) left, value right-aligned
  (`light_foreground`). Bool values are `[x]` in `accent` / `[ ]` in
  `dark_foreground`; empty text values are `—` in `dark_foreground`.
  While editing a value the row shows ` {label} {buffer}█` with the
  buffer on an `accent` block (`background` ink, BOLD); the caret is `█`.
- Keyframe diamonds: when the document has more than one frame or the
  timeline is open, every scalar field row (Int, Bool, Enum, Text — never a
  list) starts with a one-cell diamond in column 0 and the label moves to
  column 2: `◇` no track (`dark_foreground`), `◆` a key at the current frame
  (`accent`), `◈` animated but holding from another frame
  (`dark_foreground`). The value shown is the value sampled at the playhead.
  A press on the diamond keys what the row shows at the playhead, or removes
  that key; the last key takes the track with it. On a one-frame document with
  the timeline closed the diamonds are absent and rows keep ` {label}`.
- An Int track keeps the row's last content cell for its interpolation:
  `━` hold (`dark_foreground`), `╱` linear (`accent`); a press cycles it.
  The value right-aligns one cell in from that toggle.
- List fields: ` {▸|▾} {label} ({n})` header, expander in `accent`.
  Expanded, each item is ` {n} {display}` with a trailing `x` in `red`
  (remove). Records render their columns compactly
  (`New · ^N`, booleans as their column label when true). The last
  expanded row is ` + add` in `accent`.
- Colours rows: ` {role}` left, the resolved theme name right-aligned.
  Overridden names are `accent`; resolved (not overridden) names are
  `light_foreground`. Left-click cycles through `theme::paint_names()`
  (the Colors panel list), right-click removes the instance override.
  A legacy `fg` prop (migrated v1/v2 art) reads and inks as an override on
  the `text` row; editing that row migrates the prop into `roles.text`,
  and right-click reset clears both so the style's `text` role shows.
- The last clicked row paints its label in `accent`.

### 11.3 Editing and undo

- Text/Int edit inline: clicking a field opens the editor; typing
  previews live; `Enter`/blur commits **one** undo entry, `Esc` restores
  the pre-edit snapshot. Int fields show their current value and the first
  typed digit replaces it; `Left`/`Right` or the wheel step within
  `min..max`. The field is always one row: a freeform slot's text wraps
  across the slot's rows on the canvas, and typing the two characters `\n`
  starts a new line there (the buffer shows the literal `\n`, never a
  break).
- Bool clicks toggle; Enum left-click cycles forward, right-click
  backwards. Each is one entry. Every value passes through
  `normalize_props` before it is committed.
- List items edit like Text; add/remove are one entry each. A record row
  edits its first column; the inspector has no keyboard column walk.
- A property with a keyframe track writes its edit as a key at the playhead
  (never to the base prop), so typing at frame 5 changes frame 5 and leaves
  the other frames holding their own keys. The diamond and the interp toggle
  are one entry each.
- Edit-menu actions commit a live edit before they run.

### 11.4 Style-template mode (slot panel)

Opening a style template (the browser's `edit` button) turns the canvas into
the style's editor and the Widgets box into the slot panel. The built-in
`omarchy` asks for a copy's name first.

- Canvas: every kit kind is laid out at its standard (default) size as plain
  paint on the `Template` layer, with the kind's name above each sample on
  the `Labels` layer (`dark_foreground` text). A **ramp slot** — a glyph
  sequence painted one character per cell (`spark.blocks`,
  `spinner.braille`, …) — gets one extra row directly under its sample: the
  slot name on the `Labels` layer, two cells, then the run on the `Template`
  layer, one cell per step in the slot's own ink. Samples flow left-to-right
  inside ~74 cells in registry order (a sample's column is wide enough for
  the name, the art and its ramp rows), grouped Containers / Data / Controls
  with a blank row between groups. The drawing tools, palette, colors, layers
  and the rest of the chrome are unchanged.
- File row: `Style: {name} (template){*}`; the dirty `*` marks edits, and
  clicking the row edits the style name (rendered in the File row itself).
  Menu `Save` writes the style file instead of an `.oframe`; menu `SaveAs`
  asks for a new style name. New/Open/quit leave template mode through the
  usual unsaved guard.
- Widgets box: the same box, titled `Slots`, read-only:
  - row 0: the sample under the pointer (` {kind}`, accent BOLD)
    with its slot count right-aligned in `dark_foreground`; the first sample
    when the pointer is off every sample. Inline style editing does not
    apply here.
  - row 1: the hovered cell's slot name in `light_foreground`, `text
    content` in `dark_foreground` for label/item cells, `move over a
    sample` when the pointer is off every sample.
  - row 2: the slot's glyph, then its fg role, then ` on {bg role}` when the
    cell's background came from a role (`╭ border`,
    `NORMAL on mode bg`).
  - rows 3+: the sample's slots, one per row: ` {glyph} {slot}` with the
    `border.` prefix dropped (` ╭ rounded.tl`); the hovered slot is
    `accent`. A ramp slot's glyph is its whole run (` ⠋⠙⠹⠸⠼⠴⠦⠧⠇⠏
    spinner.braille`); edit that row on the canvas, one cell per step. The
    wheel and the shared persistent bar over the list sub-rect (below the
    readouts) scroll this list (§5).
  - No style picker, search row or kind rows; header/readout clicks do
    nothing, and the panel never reports text edits (only slots and role
    inks are extractable).

### 11.5 Widget builder mode

The browser's `new widget` button, the browser's `edit` button on a
freeform widget, or the Edit menu's `Save selection as widget` opens the
builder on a normal canvas. It is a special
document mode like a style template: the document is never saved as an
`.oframe`, Save writes the widget into a style, and New/Open/quit leave it
through the usual unsaved-work guard.

- Canvas: two layers, `Art` (active) and `Guides`. `Guides` carries the
  drawing-frame outline only (`┌─┐`/`│`/`└┘` in `dark_foreground`). Only the
  `Art` layer is read back on save, so the frame never becomes widget art.
- Repeat guides: a marked repeat row shows `▐` in `accent` BOLD two cells
  left of the art bbox; a marked repeat column shows `▄` two rows above it.
  They are screen chrome, never cells.
- Slot guides: each text slot's rect is dashed (`┄`/`┊`, `dark_foreground`)
  only where the cell is otherwise empty, so the art stays readable.
- File row: `Widget: {name} (builder){*}`; clicking the row opens the
  builder's inline name editor.
- Right column: the palette keeps its share of the column (never below its
  minimum chrome); the builder box takes the rest (the layers box is hidden).
  Same 20-outer frame, title `Widget`, inner rows:
  - ` name {value}` and ` category {value}`; a click (or the palette
    `rename text slot` style commands) opens the inline editor — buffer on an
    `accent` block, `background` ink, caret `█`, Enter commits, Esc cancels.
  - `◂ {style} ▸` target-style picker: `◂`/`▸` cycle the writable library
    styles (built-in `omarchy` is never a target: saving on it asks for a
    copy's name first).
  - ` + row  + col · r{n} c{m}`: two accent buttons; the left half
    toggles a repeat row at the pointer, the right half a repeat column.
    Counts are `dark_foreground`.
  - ` + text slot` (`accent`): prompts for a name over the current
    selection, then appends the slot.
  - ` import .cast` (`accent`): opens the Open picker filtered to `*.cast`,
    replays the recording and reopens the builder on its frames.
  - ` Save  Save As` (`accent`): two buttons; the left half writes the
    widget into the target style, the right half prompts for a new name.
  - Frame strip (` ‹ {n}… ›  + x`): `‹`/`›` page the window, a number makes
    that canvas frame current (full-bleed `accent` block), `+` copies the
    current frame after it, `x` deletes the frame on a second press (never
    the last one).
  - Timing row: ` {ms} ms · {fps} fps · {loop}`; each is a click target
    (the ms and fps live fields borrow the timeline editor's buffer), and the
    loop cycles `once`/`loop`/`pingpong`. Saving writes every frame with its
    `ms` plus `fps`/`loop`; a one-frame builder saves no `frames`.
  - Slot list: ` {name}` left, `{align}` right (`dark_foreground`), trailing
    `x` in `red`. Click the name to select (double-click renames), the align
    cell to cycle, the `x` to delete. The selected row's name is `accent`.
    The wheel and the shared persistent bar over the list sub-rect (below
    the header rows, above the preview) scroll this list (§5).
  - ` ~Preview~ ▶ play` / ` ~Preview~ ⏸ pause` (`dark_foreground` label,
    `accent` button) over the widget rendered at its drawn size plus 6
    columns and 2 rows, in the widget's own drawn colours. Playing cycles the
    remembered frame list on its own clock; paused, it shows the current
    canvas frame.
- `Save` (panel button or menu) writes `widgets[<name>]` into the target
  style file and reports `saved widget <name> in <style>`; the library
  generation is bumped so open documents re-render. A name collision asks
  once (`click Save again to overwrite`). `Save As` (panel button or menu)
  prompts for a new name.
  The built-in style is duplicated first (inline style-name editor), then the
  widget saves into the copy.

## 12. Widget browser

A modal across styles, opened from the palette (`browse widgets`) or the
`▦` affordance in the style picker.

- Frame: same rules as the file dialog — centered, `min(75, w-4)` ×
  `min(28, h-2)`, at least 53×13, recedes (dark-foreground chrome, no
  panel title) with `Browse widgets` in the top border.
- Inner rows below the border: content band, then a one-row action band of
  clickable buttons (`stamp`, `new widget`, `import .cast`, `duplicate`,
  `rename`, `delete`, `edit`; labels in `accent` BOLD, padded and separated by
  two cells). `import .cast` opens the Open picker filtered to recordings and
  loads the replay into the widget builder.
  Rename/delete are hidden for the built-in style; `edit` on it asks for a
  copy's name first. On a freeform widget `edit` opens the widget builder and
  `delete` removes that widget from the style (two-step: the action band turns
  red with `press delete again to remove '<widget>' from '<style>' · Esc
  cancels`); on a built-in kind `delete` still deletes the style.
- Left column: 18 inner cells with an `│` divider in
  `lighter_background`. Styles: built-in `omarchy` first, then the library
  A–Z. The selected row is a full-bleed `accent` block; the window follows
  the selection. The shared persistent bar owns the column's last cell.
- Right pane: the selected style's widgets, packed left-to-right at each
  kind's **default** width (clipped only if the pane is narrower) in a
  scrolling document, with the shared persistent bar in the pane's last
  column. Category headers ` ~Containers~` / ` ~Data~` /
  ` ~Controls~` (then the style's own categories, e.g. `~Custom~`) separate
  the groups; each card is ` {kind}` (freeform widgets show their bare name)
  over its preview in that style. The selected card's name is an `accent`
  block.
  Tall previews (window, table, dialog) are never cut mid-card by a fixed
  row height.
- Pane bars step the selection on an arrow click and jump proportionally on
  a track click (single click; the panes are selection-following).
- While a delete is armed the action band is a red BOLD
  `press delete again to remove '{style}' · Esc cancels`.
- Mouse only: click selects, double-click arms (or the action row's
  `stamp`), wheel scrolls the pane under the pointer. `Esc` closes. All
  actions are the action-band buttons above.

## 13. Settings panel

`Settings` in the menu bar (gear glyph on narrow bars) replaces the WHOLE
canvas box — same outer frame, sides and status line, title `Settings` — with
a clickable options panel. Menu, side columns and status line are untouched
and keep working; canvas presses and their gestures are off while it is open.

- Open/close: the menu button (active, `accent`, while open), the panel's own
  ` close ` word, or `Esc`. A press on a side panel commits a live numeric
  edit first. `Esc` closes the panel unless a side panel field holds the
  keyboard.
- Frame: the canvas box (`areas.canvas`) with the yellow concept frame and
  `Settings` in the top border; the exit is an edge button in the same border,
  right-aligned before the frame end:
  `╭─┐Settings┌──…──┐close┌╮`, `close` in `accent` BOLD.
- Layout: a 9-wide sections column (` Widgets `, active row a full-bleed
  `accent` block with `background` ink, others `foreground`) with a `│`
  divider in `lighter_background` on its right (the widget browser's left
  column language), then the selected section's rows. Below 48 inner columns
  the column becomes a wrapped header tab strip: `> Name ` in an accent block
  for the active section, `  Name ` plain, one gap cell after each tab (every
  tab carries the two-cell prefix, so item widths never move with the
  selection), and a `├─┤` divider row under the strip. Tabs wrap onto further
  rows rather than clipping, so every section stays mouse-reachable.
- Rows: ` {label}` left in `foreground` (a hovered row's label in `accent`),
  the value right-aligned with one trailing cell: toggles use the tools-rail
  glyphs (`F192` on in `accent` BOLD, `F10C` off in `dark_foreground`),
  choices and numbers sit in `light_foreground`, action words (`reset`,
  `clear`, `forget`) in `accent` BOLD, read-only values in `dark_foreground`
  (paths left-truncated with `…`, deepest segment kept).
- Inline numeric field: ` {label} {buffer}█` with the buffer on an `accent`
  block (`background` ink, BOLD) and a `█` caret. Digits replace the value and
  then extend it, `Backspace` edits, `Left`/`Right` and the wheel step it
  within the row's range, `Enter` commits, `Esc` cancels, a press anywhere
  else commits.
- Interaction: left-click flips a toggle, cycles a choice forward, opens a
  number, or runs an action; right-click cycles a choice backwards; the wheel
  scrolls the rows and steps a number row under the pointer. Every change
  applies live and writes the options file immediately. Hovering a row puts
  its hint on the status line (`ask before quitting even when nothing
  changed`, `grid width for New · 1..400 · click to type, wheel steps`).
- The rows area reserves the shared persistent bar column (§5) and rests while
  the section's rows fit.
- Rows, by section: **General** `confirm quit when clean`, `keep search
  focused`; **Canvas** `new file width` (1..400), `new file height` (1..200),
  `preview for new files` (`dark`/`light`, the preview behind new documents),
  `show origin guides`, `onion skin`, `onion frames` (ghost frames on each
  side of the playhead, 0..3); **Widgets** `animate widgets`,
  `default widget style`
  (the picker styles: built-in `omarchy` then the library); **Panels** `reset
  panel sizes` (clears every `panel_*` proportion), read-only `left column` /
  `right column` widths in cells and the right-column `palette / widgets /
  layers` split; **Files** `show recent files` in the dialogs, `clear recent
  files`, read-only `default save folder` plus `forget save folder`; **About**
  version (from `Cargo`), config folder, Omarchy theme name, theme file and
  the `.oframe` format version, `frames` (`N · F fps · loop`).

## 14. Pointer shapes (`OSC 22`)

The mouse pointer is part of the chrome on terminals that support `OSC 22`
(`ESC ] 22 ; <name> ESC \`). Support is probed once at startup: the app writes
`ESC ] 22 ; ?__current__ ESC \` and reads the reply for ~120 ms before the
event loop starts, so a reply never reaches crossterm as keypresses. A
terminal that answers supports shapes; otherwise env hints decide for known
terminals (`xterm-kitty` / `KITTY_WINDOW_ID`, Ghostty, `foot*`, WezTerm,
`XTERM_VERSION`), and Alacritty is known-bad. Inside a multiplexer (`TMUX`,
`ZELLIJ`, `STY`) or an unknown `TERM_PROGRAM`, only a real query reply counts.

- Fallback law: with shapes effective, a hovered panel seam keeps its glyph
  and loses only the `accent` hover recolour; every other hover tint (handles,
  selected entities, rows, swatches) is unchanged. Without shapes, every
  existing recolour stays exactly as documented above.
- Settings ▸ General ▸ `pointer shapes`: `auto` (detection, default), `on`,
  `off`; persisted as `pointer_shapes` and applied live. Settings ▸ About
  carries `pointer shapes` with the detection result, e.g.
  `supported (query reply)` or `unsupported (alacritty)`.
- Shapes, by region (one `pointer_for(app, areas, col, row)` map):

| Region | Shape |
|---|---|
| Canvas, Pencil/Erase/Box/Line/Color/Fill/Dropper | `crosshair` |
| Canvas, Text tool | `text` |
| Canvas, Select tool over a cell run / inside the cell selection | `move` (`grabbing` while the drag is live) |
| Canvas, Move tool over an object / inside the object selection | `move` (`grabbing` while the drag is live) |
| Canvas, Move tool over a resize or line-end handle | `nwse-resize` / `nesw-resize` / `ew-resize` / `ns-resize` by handle |
| Canvas, Erase tool over an object | `not-allowed` |
| Panel seams (horizontal seams / column edges, including the canvas/timeline seam) | `ns-resize` / `ew-resize` |
| Clickable chrome (menu, Edit rows, tools, palette cells/tabs/stepper, swatches, layers rows/buttons, widget cards, builder buttons, buttons, scrollbar arrows/thumbs, Settings rows/sections/close, timeline transport/structural buttons, frame numbers, canvas rows, cels, the `▸ frames` affordance) | `pointer` |
| Text fields (File row name/folder, dialog path and New Folder row, palette and Widgets searches, inspector text/int edits, Settings number rows, layer rename, style/builder name fields, builder frame ms/fps fields, timeline fps / per-frame ms field) | `text` |
| Everything else (blank chrome, read-only rows, backdrop) | `default` |

- Writes are change-only (one `current` cache); the app always sends an empty
  `OSC 22` on normal exit and through the panic/terminal-restore path, so the
  shell never inherits a custom pointer.

## 15. Timeline panel

The timeline sits at the bottom of the CANVAS column only, between the side
columns — it pushes the canvas box up and never overtakes the side panels.
It is hidden on a one-frame document until opened; a document with more than
one frame shows it by default. Edit ▸ `Show timeline` / `Hide timeline`,
Edit ▸ `Add frame` (which opens it on a one-frame doc), and the canvas
bottom border's `▸ frames` affordance all control it. Visibility is session
state, never stored in the file.

- Frame: the normal yellow concept frame, title `Timeline`; the resize seam
  above it is the canvas box's bottom border plus this box's top border and
  follows the shared seam rules (§3), persisted as `panel_timeline_h`.
- Inner rows: a **toolbar**, a `├─┤` divider row, the **frame header**, then
  one row per canvas. The canvas rows use the shared persistent scrollbar in
  the rightmost inner column (§5); content width is one cell less.
- Toolbar: `⏮ ◀ ▶/⏸ ▶ ⏭`, `{fps} fps`, `{n}/{N}`, the loop mode
  (`once`/`loop`/`ping`), then `+ ⧉ ─ ✕` right-aligned. Transport, fps and
  loop are `foreground` (the play button `accent` while playing, `⏸`); the
  counter is `dark_foreground`; `✕` is `red` and, while armed, REVERSED with a
  red spacer (the layer-delete language, same 3 s timeout). Hovered controls
  tint `accent`. When the row is narrow the right group of structural buttons
  is reserved first, then `fps`, counter and loop drop out rather than spill.
- A live fps or per-frame duration field takes over the toolbar row:
  ` fps {buffer}█` or ` frame 03 ms {buffer}█`, the buffer on a full-bleed
  `accent` block with `background` ink and a `█` caret (`light_foreground`
  label).
- Frame header: one 5-cell column per frame. A frame number is `01`
  (zero-padded); a frame whose duration differs from `1000/fps` shows
  `·{ms}` instead. The current frame is a full-bleed `accent` block with
  `background` ink; a hovered number is `accent`.
- Canvas rows: every layer topmost first, then each object with an interior
  (indented two cells per tree depth, capped like the Layers tree). A cell
  per frame: `●` own content (`foreground`), `○` own-but-empty
  (`dark_foreground`), `─` hold (`dark_foreground`). The current frame column
  is a solid accent block with `background` ink on every row; the active
  canvas row's gutter is a full-bleed accent block (its name in `background`);
  a hovered cel tints `accent` + BOLD.
- Track rows: a widget with keyframe tracks gets one row per animated property
  directly under its object's row, indented two more cells, labelled
  `{field label} ◆` in `dark_foreground` (hover tints `accent`); an object
  with no canvas row of its own is named in the label (`{object} {field} ◆`).
  A cell shows `◆` where the track has a key (BOLD `foreground`, `accent`
  under the pointer), `─` over the frames it holds or ramps from its first key
  (`dark_foreground`), and blank before the first key; the current frame
  column is the usual accent block. A press on the row label selects the
  object.
- Horizontal window: frames scroll with Shift+wheel when they do not fit;
  playback keeps the playhead's column in view. The row list scrolls with
  the wheel and the bar; the wheel over the `{fps} fps` label (or a live
  field) steps the rate instead.
- Canvas border affordance: the canvas bottom border carries
  `┐▸ frames┌` right-aligned before the closing `╯` (`▾ frames` while the
  panel is open), 10 cells. It is dropped when the border is too narrow or
  the `Size:` head would collide, and it wins over the resize seam it sits on.
- Mouse: a cel press sets the playhead and makes that canvas active (layer,
  or enters the object); a frame number press sets the playhead; dragging
  along the header scrubs (no undo, never dirty); Shift+dragging a number
  reorders that frame (one undo entry); right-clicking a cel toggles
  own/hold (one entry, copy-on-write); right-clicking a number opens its ms
  field; the toolbar buttons run their actions. `+` inserts a holding frame
  after the current one and moves the playhead there, `─` inserts a hold
  before the current one, `⧉` duplicates the current frame (own copies) after
  it, `✕` deletes the current frame (never the last one).
- Track mouse: a press on a track cell sets the playhead; a press on a `◆`
  starts a horizontal key drag that previews live and commits one undo entry
  on release (dropping onto a frame that already has a key is refused);
  right-clicking a `◆` deletes that key (one entry).
- Playback: while playing the canvas is read-only (a press pauses it), onion
  ghosts are hidden and the widget live clock is off; a spinner advances with
  the playhead instead, so a frame is a pure function of the index. The play
  button shows `⏸`; the status line carries the frame readout (§10).
- Every structural edit (insert, duplicate, hold, delete, reorder, one cel's
  own/hold, fps, loop, per-frame ms) is exactly one undo entry; the playhead
  and scrubbing push none.

## 16. Open questions / risks (for the manager)

- Narrow terminals clip trailing menu items to zero width (by design, no
  spill) — clipped actions are undiscoverable; consider overflow affordance.
  Below roughly 80 columns the Edit button clips, while the Settings gear and
  the close glyph stay reserved and reachable.
- `MenuAction::Load` was NOT renamed (behavior owners match on it in
  `src/event/mouse.rs`); only the rendered label is `Open`.
