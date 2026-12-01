# Keyboard control

omaframe can be driven entirely from the keyboard with one built-in key map.
There are no modal editing modes: letters pick tools, the Text tool owns typing
while a text session is live, and the command palette runs everything else. The
mouse stays available.

Press `Ctrl-K` any time for the command palette, which lists every action
including each tool. Press `F3` for the in-app cheat sheet.

Messages and hover hints appear on the status line along the bottom row:
info messages clear after about four seconds, while errors stay red until
the next key press or mouse press.

Modifier chords (`Ctrl-…`) always work. Some terminals (e.g. `foot`) cannot
encode `Ctrl-,`; use `F2` for Options there.

## Core keys

| Key | Action |
|---|---|
| `Ctrl-K` / `F1` | command palette (run anything) |
| `Ctrl-,` / `F2` | options panel |
| `F3` | keyboard cheat sheet |
| `Ctrl-S` / `Ctrl-Shift-S` | save / save as |
| `Ctrl-O` / `Ctrl-N` | open / new |
| `Ctrl-E` | export selection (or whole doc) to clipboard |
| `Ctrl-Z` / `Ctrl-Shift-Z` / `Ctrl-Y` | undo / redo |
| `Ctrl-C` / `Ctrl-X` / `Ctrl-V` | copy / cut / paste (selection) |
| `Ctrl-A` | select all |
| `Ctrl-P` | toggle dark/light preview |
| `Ctrl-T` | highlight the Tools panel and its keys |
| `Ctrl-W` | focus the Widgets panel search (kind list) |
| `Ctrl-Q` | quit |
| `Tab` / `Shift-Tab` | next / previous layer |
| `PageUp` / `PageDown` | previous / next palette tab |
| `Arrows` | move the cursor |
| `Space` / `Enter` | primary click (start / finish a stroke) |
| `Shift-Space` | secondary click (same as right-click) |
| `Esc` | cancel a gesture / end a text session |
| `Delete` / `Backspace` | delete cell / selection |

Directional keys and `Shift`-modified mouse both work everywhere.

## Tools

One lowercase letter per tool, always:

| Key | Tool |
|---|---|
| `p` | pencil |
| `e` | erase |
| `b` | box |
| `l` | line |
| `f` | fill |
| `i` | dropper |
| `t` | text |
| `s` | select |
| `c` | color |
| `h` | pan |

| Keys | Action |
|---|---|
| `B` | box: toggle square lock |
| `L` | line: toggle axis-first lock |
| `[` `]` | previous / next palette tab |
| `/` | focus palette search |

Typed letters never set the pencil character. Choose it by clicking the
palette or with `/` search.

While a Text session is live the whole keyboard belongs to the text: letters,
digits and `Space` type, `Enter` commits, `Shift-Enter` inserts a newline, and
`Esc` ends the session.

## Widget inspector

With exactly one widget selected the right-hand Widgets panel becomes the
Inspector for that widget. Fields follow the kind's schema, list props
expand inline, and a Colours section lists the kind's roles with their
resolved theme names. Deselect or select something else to get the widget
list back.

| Key / click | Action |
|---|---|
| click a field, or `Enter` on a focused row | edit a text/int value, toggle a bool, cycle an enum |
| typing | edit inline; the canvas and panel preview live |
| `Left` / `Right` | move the text caret; step an int within its range (the wheel steps too) |
| `Enter` / click elsewhere | commit the edit as one undo entry |
| `Esc` | cancel the edit and leave the row |
| `Up` / `Down` | move between rows |
| `Tab` / `Shift-Tab` | next / previous record column (wraps); plain items move to the next row |
| `Alt-Up` / `Alt-Down` | reorder the focused list item |
| right-click | cycle an enum or colour backwards; reset a colour role override |
| `style` row | left-click cycles the widget's style (undo entry); right-click cycles back |
| list-item `x` | remove that item |
| `+ add` row | append an item |

Clicking a bool toggles it; an enum cycles forward on left-click and
backwards on right-click. Every committed change is one undo entry. The
`text` colour row also covers a legacy `fg` prop (art migrated from v1/v2
files): editing it moves the ink into `roles.text`, and resetting it clears
both, so the widget follows its style again.
`Ctrl-Z` / `Ctrl-Y` discard a live edit before undoing/redoing; other
`Ctrl` chords commit it first.

The widget list's style picker is the top row: click `◂`/`▸` to cycle the
style used for previews and new stamps, or click the name / `▦` to open the
widget browser. Its search row is below the picker: click it or press
`Ctrl-W`, type to filter by kind or category, `Enter` leaves, `Esc` clears
and leaves. (`/` still belongs to the palette search.)

## Widget browser

`Ctrl-K` → `browse widgets`, or click `▦` in the style picker.

| Key / click | Action |
|---|---|
| `↑` / `↓` | move in the focused column (one widget in the grid) |
| `←` / `→` | step widget cards; from the style column, `→` enters the grid |
| `Tab` / `Shift-Tab` | switch columns |
| `Enter` / double-click | arm the selected widget and close |
| `Esc` | close |
| `n` | new freeform widget in the selected style (opens the builder) |
| `d` / `r` / `x` | duplicate / rename / delete the selected style (on a freeform widget, `x` deletes that widget instead; press twice) |
| `e` | edit the selected freeform widget in the builder; on a built-in kind, edit the style template (`Ctrl-K` → `edit widget style` does the same) |
| `PageUp` / `PageDown` | page the focused pane |
| click a style | select it (previews and the stamp style follow) |
| wheel | scroll the pane under the pointer |

The built-in `omarchy` style cannot be renamed or deleted. Delete is a
two-step action: the action row turns red until `x` is pressed again
(timeout ~3 s).

## Widget styles

A style is a named group of widget skins: per-kind glyphs and colour roles,
resolved on top of `omarchy`. Styles live in
`~/.config/omaframe/styles/<name>.json`.

| Action | How |
|---|---|
| cycle the stamp style | click `◂` / `▸` on the style picker |
| open the browser | click the style name or `▦` |
| edit the style on the canvas | `Ctrl-K` → `edit widget style`, or `e` in the browser (see below) |
| duplicate the current style | `Ctrl-K` → `duplicate style` (inline name editor) |
| rename a library style | `Ctrl-K` → `rename style` |
| delete a library style | `Ctrl-K` → `delete style` (press twice) |
| refresh embedded copies | `Ctrl-K` → `update widget styles from library` |

The inline name editor uses the same keys as a layer rename: type, Backspace
edits, `Enter` commits, `Esc` cancels. A document embeds every non-built-in
style it uses, so it still renders when the library file is gone; the
refresh action replaces those embedded copies with the library versions as
one undo entry.

### Editing a style on the canvas

`edit widget style` (palette or `e` in the browser) opens a **template
document**: every kit kind laid out at its standard size as plain paint,
with the kind names above the samples on a `Labels` layer. The built-in
`omarchy` is read-only, so it asks for a copy's name first; that duplicate
opens once the name is committed.

The canvas is a normal document while the template is open: every drawing
tool, the palette, colors, undo and layers work as usual. The right-hand box
becomes the `Slots` panel and reads out the kind, glyph slot and role of the
cell under the pointer or keyboard cursor.

| Key / action | Meaning |
|---|---|
| `Ctrl-S` / menu Save | write the style file (glyph slots and role inks read back from the samples) |
| `Ctrl-Shift-S` / SaveAs | write the style under a new name |
| `Ctrl-N` / `Ctrl-O` / `Ctrl-Q` | leave the template through the usual unsaved-work guard |
| drawing tools | edit the sample art directly; text edits are ignored on save |
| wheel over `Slots` | scroll the sample's slot list |

A save reports the majority result when slot positions disagree
(`style {name}: {kind} · {slot}: N different glyphs, used X`). Ramp slots
(sparkline levels, spinner frames) cannot be reconstructed from single cells
and are left alone; edit the JSON for those.

## Widget builder

`Ctrl-K` → `new widget`, `Ctrl-K` → `save selection as widget` (needs a
selection), or `e` on a freeform widget in the browser. The canvas draws the
art with the normal tools; the right-hand box is the builder panel.

| Key / action | Meaning |
|---|---|
| `r` | toggle a repeat row at the cursor |
| `v` | toggle a repeat column at the cursor |
| `n` | add a text slot over the current selection (prompts for a name) |
| `Ctrl-S` / menu Save | write the widget into the target style |
| `Ctrl-Shift-S` / SaveAs | write it under a new name |
| `Ctrl-N` / `Ctrl-O` / `Ctrl-Q` | leave through the unsaved-work guard |
| click `name` / `category` | inline edit (Enter commits, Esc cancels) |
| click `◂` / `▸` | cycle the target style |
| click the repeat row | left half toggles a repeat row, right half a column |
| click `+ text slot` | add a slot over the selection |
| click a slot / its align / its `x` | select (double-click renames) / cycle align / delete |
| wheel over the panel | scroll the slot list |

The first save while the target is the built-in `omarchy` asks for a copy's
name (inline editor), duplicates the style, then writes the widget into the
copy. Saving onto an existing widget name asks for a second `Ctrl-S`.

## Palette-only actions

These have no bare key; use `Ctrl-K`, the rail, or the palette panel:

- cycle box style and toggle arrowheads
- bold / italic text toggles
- previous / next palette character
- next / previous widget kind, stamp armed widget
- new widget, save selection as widget, edit widget (freeform)
- toggle repeat row / column, add / rename / delete text slot, cycle slot
  align, save widget as
- browse widgets, next / previous widget style
- edit widget style, duplicate / rename / delete style, update widget styles
  from library
- layer add / delete / rename / visibility
- toggle widget animation (same switch as the Options row)
- file and preview actions

## Workflows

**Draw a box/line:** press `b` or `l`, move to the start, `Space` (anchor),
move with the arrows (the preview follows), `Space` again to commit. `B` locks
a box square; `L` makes a line axis-first.

**Pencil/erase freehand:** `Space` starts, arrows paint as you move, `Space`
ends. Pick the pencil character from the palette first.

**Flood fill / dropper:** press `f` or `i`, move, `Space`.

**Text:** press `t`, `Space` to place the caret, type, `Enter` commits
(`Shift-Enter` for a newline), `Esc` ends the session.

**Select and move:** press `s`. A plain press picks the entity under the
pointer and starts its move drag; `Alt`-drag moves the whole live selection,
whatever is underneath. A single selected box or widget shows handles one cell
outside it — drag a `◆` corner or `■` edge midpoint to resize (a press one
cell off a handle still grabs it). Words, lines, loose cells and
multi-selections have no handles and move from any of their cells.
`Shift`-click toggles one entity (box, word, line,
widget) in or out of the set; `Shift`-drag on empty space adds a rubber band.
A plain rubber band selects every entity fully inside it plus the loose pencil
cells that belong to no entity. From the keyboard, `Space` picks at the cursor,
arrows drag or extend the band, `Space` ends. `Ctrl-A` selects everything on
the visible layers, `Ctrl-C` / `Ctrl-X` copy or cut exactly the selected
entities' cells, `Ctrl-V` pastes, `Delete` clears them. Switching tools or
clicking a palette swatch keeps the selection. Dragging past the canvas edge
clamps to the edge and auto-scrolls the viewport. Hovering shows what a press
would pick on the status line.

**Color:** `Ctrl-F` / `Ctrl-B` cycle the foreground / background pots;
right-click a canvas cell to pick its colors, or use the dropper (`i`).
`Ctrl-K` has swap pots.

**Layers:** `Tab` / `Shift-Tab` cycle; the command palette has add / delete /
rename / toggle visibility.

**Widgets:** arm a kind from the Widgets panel, then `Space` stamps it at the
cursor.

**Files:** `Ctrl-S`, `Ctrl-O`, `Ctrl-N`, `Ctrl-Q`.

## File dialogs (Open / Save)

| Key | Action |
|---|---|
| `Up` / `Down` | move the highlight (wraps) |
| wheel | scroll the highlight (clamps at the ends, never wraps) |
| `Enter` | open the highlighted folder / confirm the file |
| `Backspace` / `Left` | go up one level (Open pickers) |
| `Ctrl-Up` / `Alt-Up` | go up one level (both pickers) |
| `..` row | click or `Enter` to go up one level |
| `Tab` | complete the highlighted name (path field focused) |
| `Esc` | cancel |

The list always shows a virtual `..` parent row first (except at `/`), so
mouse users have the same one-click climb.

**Editable path.** `Ctrl-L` (or clicking the path row) focuses the path
field; in an Open picker, typing a printable character starts editing it
too. While focused: type to edit, `Backspace`/`Delete`/`Left`/`Right`/
`Home`/`End` edit the cursor, `Enter` resolves the path, `Esc` cancels.

While the path is focused, the typed prefix highlights the first
matching name in that folder. The untyped remainder is shown in a
darker color; `Tab` inserts it (a directory also gains a trailing `/`
and the dialog enters it). If nothing matches, the highlight stays on
the last match, or on `..` when there has been none.

On `Enter` the path is resolved (`~` and relative paths are expanded
against the current folder):

- a **folder** → the dialog navigates there;
- an existing **file** → the dialog navigates to its folder and opens it
  (Open pickers load it; Save pickers target it as the filename);
- anything else → an inline error (Open) or a new Save filename (Save).

## Options panel

`Ctrl-,` opens a modal list. `Up`/`Down` (or `j`/`k`) move; `Left`/`Right`
or `Enter`/`Space` change the value; `Esc` closes. Changes persist
immediately.

| Option | Meaning |
|---|---|
| wrap cursor at edges | cursor wraps instead of stopping |
| confirm quit when clean | always show Save/Discard/Cancel on quit |
| mouse enabled | process mouse events (keyboard unaffected) |
| keep search focused | stay in palette search after picking a glyph |
| animate widgets | cycle `spinner` frames and blink a focused `input` caret on the canvas |

## Command palette

`Ctrl-K` (or `F1`) opens a filter box. Type to filter action names
(`Up`/`Down` or `Ctrl-P`/`Ctrl-N` to move), `Enter` runs the highlighted
action, `Esc` closes. It is the guaranteed path to every operation, including
all tools and every action that has no bare key.
