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
- Menu exception: the File panel's four actions live IN the top border
  (`╭─┐New┌─┐Save┌─┐SaveAs┌─┐Open┌──…──╮`); the title role is carried by the
  `File:` row label instead (§8).
- Canvas exception: the top/bottom borders carry readouts, not a title
  (`╭─┐Origin:{ox},{oy}┌──…──┐Cursor:{cx},{cy}┌─╮`,
  `╰─┘Size:{WxH}└──…──╯`); right end of the top is the fixed `┌─╮` break.
- Status exception: the very bottom terminal row is one borderless,
  full-width status line, below every panel (§10). All other layout lives
  in the rows above it.
- Dialog exception: modal dialogs recede (dark-foreground outer
  chrome, no panel title). The file dialog's middle band (header, rule,
  data rows) uses lighter-background borders/dividers; its sidebar
  places are accent rows and the path row is light-foreground.
  Unsaved is a fixed 41×8 box: title, blank, one message line, blank,
  three 11×3 rounded button boxes (Save | Discard | Cancel).

## 2. Color roles (theme var → usage)

| Theme var | Used for |
|---|---|
| `yellow` | Panel frames: top/bottom borders, `│` sides, `├ ┤` divider ends, menu border breaks, tools/palette tabs dividers |
| `dark_foreground` | Modal dialog frames (file + unsaved: borders, sides, button boxes), `~Group~` headers, canvas label words + numbers (`Origin`, `Cursor`, `Size` digits), inactive-row hotkey letters, status-line hover hint |
| `lighter_background` | File-dialog middle band (header/rule/data borders + column dividers) |
| `light_foreground` | Panel titles (`Tools`, `Colors`, `Layers`, `File:` label), scrollbar `▲ ▼` ends and `┃` thumb, dialog path row + caret ink |
| `foreground` | Body text and glyphs: inactive tool rows, layer names/eyes, add row, pot radios (`○ ● ◉`), dialog rows/buttons/message, unsaved title + button labels |
| `background` | Text sitting ON an accent block (active-row glyphs/labels) |
| `accent` (field `t.accent` for block fills; resolved var for dialog chrome) | Active/selected full-bleed blocks (active tool, active tab, active layer, selected dialog rows), dialog sidebar places + confirm frame, Save-family menu actions, `-empty-` row text, search magnifier + caret, scroll arrows in palette grid, stepper label |
| `red` | Hotkey letter on an active block, layer delete `x`, dirty `*` on File/Save, status-line errors (text + `▏` marker) |
| `selection` | Divider `─` runs, scrollbar `│` track, `:` separators in readouts, status-line info/hint marker |
| `lighter_background` | Canvas doc −1 guides (`┊`/`┄`, vertical wins the crossing) |
| `dim` | Legacy value, no longer used in chrome (palette + dialogs migrated to the dock standard) |
| `highlight` (field) | Cursor cell background (`bg`, with `bg`-colored fg + BOLD) |
| `muted` | `File:` colon, Quit hotkey `Q`, status-line info message text |

Notes:

- Structural block fills use the `Theme` struct fields (`t.accent`,
  `t.bg`, …) directly — they always exist (built-in defaults), while a
  named variable falls back to `foreground` on themes that lack the key.
  Hue roles (frame yellow, radios, readouts) go through `tool_var`.
- Hotkeys are color-only (btop discipline): the highlighted letter IS the
  picker-focus key, capitalized in the label, never underlined.
- `orange` / `brown` have no ANSI slot: they resolve via snapshots, else
  `foreground`.

## 3. Spacing / width rules

- Left rail is 17 outer = 15 inner (`LEFT_W`), matching both concept
  pickers. Tool rows use 4 pre-label cells (`␣<icon>␣␣`; the two-cell `Tt`
  Text icon takes one gap cell, so the label still starts at offset 4).
- Toggle state indicator sits at inner offset 13 with one trailing space.
- Colors rows: radio at x1, 12-cell swatch (`█` for Background, `▇`
  elsewhere) at x2..13, spacer at x14, scrollbar (when present) in the last
  column. Content pads to full width so the bar lands in its column.
- Layers delete `x` sits two cells before the content end (one spacer
  before the bar/edge), matching the `x ␣ ┃` rhythm.
- Panel columns are separated by 1-cell breathing gaps (`GAP_W`) that
  belong to no panel (clicks there do nothing).
- Menu: `MENU_H = 3` rows (item border, File row, bottom border); item hit
  rects at fixed offsets from the outer left edge — see §8. Narrow centers
  clip trailing rects (possibly to zero width) instead of spilling; a
  zero-width rect is not clickable.
- Dialog is 75×28 max (`min(75, w-4)` × `min(28, h-2)`, min 53×13);
  places sidebar 19 wide (accent rows); no title row (confirm label
  carries Open vs Save); header underline rule across the data columns;
  three 11×3 bottom button boxes (`Cancel` left, `+Folder` beside
  confirm, `Open`/`Save` right) at exact hit rects; conditional message
  row (errors/overwrite alarm only) borrows one list row.
- Unsaved modal is fixed 41×8 centered: title, blank, one generic message
  line, blank, three 11×3 rounded button boxes (Save | Discard | Cancel).
- Palette column is 18 wide: 2 tab rows, divider, search row, divider,
  then the grid; on the Glyphs tab a `◀ {category} ▶` stepper row +
  divider insert above search (search + grid shift down two, box
  minimum 8 → 10); widgets panel (own box, capped like layers) sits
  between palette and layers and lists the 24 base kinds — kind state
  (`checked`, `selected`, `on`, `focused`, `value`, …) is a property of the
  stamped instance, not a separate palette row.
- Layers box caps at 7 outer rows; overflow scrolls (topmost-first
  windowing), never squeezes the palette below its 8-row minimum chrome.
- Minimum terminal 60×17 (`MIN_W`/`MIN_H`): the last row is the status
  line, the body above it is the old 60×16. Below the minimum a one-line
  guard message replaces the whole layout, and the dialog renders nothing.
- Status line: one full-width row on the very bottom terminal row, outside
  every panel (`LayoutAreas::status`); no frame, app background. Panels
  lose one row of height relative to an un-reserved screen.

## 4. Iconography (Nerd Font glyphs; fall back gracefully, never panic)

- Tools: pencil `F040`, erase `F12D`, box `F096`, line `EF0F`,
  color `EE72`, fill `EE3F`, dropper `F1FB`, text literal `Tt` (not a
  glyph), select `EFA5`, pan `F256`.
- Toggles: round `F1DB`, bold `F49D`, italic `F49F`; state `F49E` on /
  `F10C` off.
- Layers: eye `F06E` / eye-off `F070`; delete `F52F` (red on accent,
  REVERSED + red spacer block while armed).
- Dialog: folder glyph for dirs + sidebar places (`assets/nerd.txt`,
  `D` fallback); file rows are bare names; `+Folder`, `Cancel`,
  `Open` / `Save` wording in rounded boxes (confirm accent, dark while
  invalid, red while the overwrite guard is armed).
- Tabs: active tab is `> Name` in a full-bleed accent block; inactive tabs
  are `  Name` in plain foreground.
- Stepper: `◀ {category}` left + `▶` right-aligned (left half steps
  back, right half forward; category name in `dark_foreground`, arrows
  `light_foreground`); search ``, caret `█`, empty grid `no match`.
- Swatches: `█` / `▇`; radios `○ ● ◉` (§6).

## 5. Scrollbar spec

- Glyphs: `▲ ▼` ends in `light_foreground` (BOLD in the palette grid,
  where they sit in content cells), `┃` thumb in `light_foreground`,
  `│` track in `selection`.
- Dialog exception: the file-list bar is always visible in its own
  column (▲ first row, ▼ last), ends + thumb in `foreground`, track in
  `lighter_background`; full-track thumb while everything fits,
  proportional once the entries overflow. Wheel over the list scrolls
  three rows a notch.
- Palette exception: the grid bar is persistent like the dialog's
  (own last column whenever the grid fits ends, ▲ first row, ▼ last,
  full-track thumb while fitting); grid content keeps a 1-cell left
  pad, so slots span `(width − 2) / 2` two-wide cells. Below 2 grid
  rows the legacy last-slot arrows apply instead.
- Placement: last content column (colors, layers); palette grid overwrites
  content slots instead (last 2-wide slot of first/last row; widgets tab
  prefixes rows with `▲ `/`▼ ` in the first 2 columns).
- Geometry (`scrollbar_geom`): no bar when everything fits (dialog +
  palette grid excepted — always visible) or fewer than 3
  visible rows; track = visible − 2; thumb length =
  `max(1, visible*track/total)` capped to the track; thumb start scales
  `scroll*(track−thumb)/max_scroll` so both ends land exactly.
- Interaction: arrows step; thumb press grabs for a drag (absolute
  thumb-follow for stored-scroll panels, relative for the
  selection-following dialog list); release ends with no click action.
  Track click jumps proportionally, ends exact
  (`colors_bar_target`). Single-row grid with both arrows live: up
  wins, down unreachable.
- Hit order: consult the scroll hit BEFORE the grid/item hit — arrows
  overwrite item cells.

## 6. Number / readout formats

- Canvas: `Origin:{ox},{oy}` left, `Cursor:{cx},{cy}` right (signed ints,
  no padding); bottom `Size:{W}x{H}`, or `Size:empty` when there is no
  content. Label words + digits in `dark_foreground`, `:`/`,` in
  `selection`. The bottom readout always shows the size; Select hover
  hints moved to the status line (§10).
- Search row: ` {query}█ {shown}/{total}` when focused, ` {query}
  {shown}/{total}` when filtering unfocused, ` search… {total}` when
  empty (whole empty row in `selection`, counts `dark_foreground`
  otherwise).
- Dialog list: no type column (Name / Size / Modified only); sizes
  `—` for dirs, `{n} b` / integer-or-1dp `kb` / `mb` / `gb`
  (`14kb`, `1mb`); modified is a `YYYY-MM-DD` UTC date; header
  `Name ▼`, `Size ▼`, `Modified ▼` (muted, static indicators).
- Headers: ` ~{Group}~` (one leading space, tildes, `dark_foreground`);
  `  -empty-` transparent-bg row; `  ~add_layer~` action row.
- Menu File row: `File: {~shortened path}{*}`, path truncated to fit;
  `untitled` when pathless; `~` shortens `$HOME`.
- Hotkey letters render capitalized (`Pencil`, `Box`) while matching
  case-insensitively.

## 7. Radio / toggle / active-row conventions

- Colors pots: `○` bg pot holds this color, `●` fg pot, `◉` both;
  `-empty-` row shows `○` while the bg pot is transparent, blank otherwise.
- Tool toggles: on/off indicator glyph at inner offset 13 (§3).
- Active row (tools, layers, tabs, dialog rows): full-bleed accent block,
  glyphs in `background`, hotkey in `red`; inactive rows are transparent
  (`foreground` glyphs, `dark_foreground` hotkey).
- Selections on canvas are a set of entities: every selected entity's own
  cells render REVERSED (never one bbox over the whole set). Only a single
  selected drawn box or widget shows drag handles. Handles are screen-space
  chrome one cell OUTSIDE the entity's rect: `◆` at each outside corner and
  `■` at each outside side midpoint, in the `accent` role (accent fg, BOLD);
  a hovered handle is a solid accent block (`accent` bg, `background` fg).
  They are overlays: drawn over whatever that cell holds (art included),
  clipped at the canvas edge, and never committed to the document. A
  single-row widget (a kind whose default render is one cell tall) offers W/E only;
  words, lines, loose cells and multi-selections show none (they move from
  any of their cells). Hit slop is one cell (Chebyshev, exact handle first);
  the entity's own interior/border cells are never handles.
  The live rubber-band outline is accent fg + UNDERLINED on its border cells,
  not a filled rect. The cursor cell composes (never hides a selection); a
  copy flash adds BOLD to the selected cells.
- Select hover (Select tool only): the picked entity's cells take accent fg
  + UNDERLINED (no inversion); a picked handle is a solid accent block
  (`accent` background, `background` foreground). Hover never changes a live
  selection's body, only adds the outline.
- Armed delete: the `x` renders REVERSED and the spacer right of it lights
  red-on-accent, so the two cells read as one lit button (3 s timeout).
- Dirty File/Save `*`: red, BOLD.

## 8. Menu contract (File panel)

- Items live in the top border at fixed offsets (inner cells from
  `menu_top.x`): `New` +2 (3 wide), `Save` +8 (4), `SaveAs` +15 (6),
  `Open` +24 (4). Render spans MUST reproduce these offsets exactly —
  `hit_menu` maps the same rects, and narrow terminals clip them.
- Wording (disambiguation: users confuse Save vs SaveAs vs Load):
  `New` (blank doc, two-step when dirty), `Save` (write current path;
  accent BOLD — the primary write), `SaveAs` two-tone (`Save` in
  foreground + `As` in accent BOLD, 6 cells total), `Open` (file picker;
  renamed from `Load` to match the dialog's `Open` button —
  `MenuAction::Load` is unchanged, behavior identical).
  Grouping: write actions carry accent, navigate actions (`New`, `Open`)
  carry foreground.
- File row: `│`(yellow frame) `File`(title role: `light_foreground` BOLD)
  `:`(`muted`) path (`foreground`, truncated) dirty-`*` (`red` BOLD).
- Frame: yellow concept chrome — `╭─┐` start, `┌─┐` breaks between items,
  `╮` end; yellow `│` sides; `╰──╯` bottom via the shared `tools_bottom`.
- Edge buttons (concept `filebar.oframe`): a button ON a window edge hangs
  its text between angle-down breaks on the top edge (`┐Quit┌─╮`) and
  angle-up breaks on the bottom edge. Interior buttons keep square
  `┌─┐` breaks.
- Quit (top-right): `┐Quit┌─╮` tail (8 cells), `Q` muted BOLD + `uit`
  foreground BOLD; all-or-nothing (renders + hit-maps only when the full
  tail fits, else `Ctrl+Q`). Narrow terminals fall back to fill + `╮`.

## 9. Live-theme law

- Every chrome color is a live theme variable resolved on every render
  (`tool_var` → `theme::resolve`), or a `Theme` struct field for
  structural fills. No `Color::Rgb` literals, no cached styles in chrome.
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
  clears. `App::set_error` is sticky — red until the next key press or
  mouse press — and is reserved for failures (save/load/export, clipboard).
  The event loop expires info messages on its 250 ms tick.
- Hover hints: on the Select tool, when no message is live and no
  modal/overlay is open, the line carries the hover pick — `Box 9×5 · drag`,
  `Word · drag`, `Line tip · drag to reshape`, `Widget button 8×1 · drag`,
  `Line · drag`, `Handle · drag to resize`, `Selection 4×3 · drag`.
  Nothing shows when nothing is hovered.
- Dialog messages: the file dialog keeps its own inline error row while a
  dialog is open; failures raised there are mirrored to a sticky status
  error, so a message raised behind a modal is never invisible. The press
  that closes the dialog starts the next message lifecycle.
- Wording: short, lowercase, ` · ` between clauses. Do not echo state the
  panels already show (active tool, palette tab, active glyph category,
  active layer); keep onboarding hints and mutation confirmations.

## 11. Open questions / risks (for the manager)

- Narrow terminals clip trailing menu items to zero width (by design, no
  spill) — clipped actions are undiscoverable; consider overflow affordance.
- `MenuAction::Load` was NOT renamed (behavior owners match on it in
  `src/event/mouse.rs`); only the rendered label is `Open`.
