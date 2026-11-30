# Keyboard control

omaframe can be driven entirely from the keyboard. The mouse stays available,
but every workflow (cursor, drawing, paint, layers, widgets, files, panels)
has a key path.

The active **keyboard scheme** is chosen in the Options panel (`Ctrl-,`) and
persisted to `~/.config/omaframe/options`. Press `Ctrl-K` any time for the
command palette, which lists every action regardless of scheme. Press `F3`
for an in-app cheat sheet of the universal chords plus the active scheme.

Modifier chords (`Ctrl-…`) always work, in every scheme. Some terminals
(e.g. `foot`) cannot encode `Ctrl-,`; use `F2` for Options there.

## Universal keys (every scheme)

| Key | Action |
|---|---|
| `Ctrl-K` / `F1` | command palette (run anything) |
| `Ctrl-,` / `F2` | options panel (F2 works when a terminal can't send Ctrl-,) |
| `F3` | keyboard cheat sheet (this document, in-app) |
| `Ctrl-S` / `Ctrl-Shift-S` | save / save as |
| `Ctrl-O` / `Ctrl-N` | open / new |
| `Ctrl-E` | export selection (or whole doc) to clipboard |
| `Ctrl-Z` / `Ctrl-Shift-Z` / `Ctrl-Y` | undo / redo |
| `Ctrl-C` / `Ctrl-X` / `Ctrl-V` | copy / cut / paste (selection) |
| `Ctrl-A` | select all |
| `Ctrl-P` | toggle dark/light preview |
| `Ctrl-Q` | quit |
| `Ctrl-T` | tool-picker focus (next letter picks a tool) |
| `Tab` / `Shift-Tab` | next / previous layer |
| `Esc` | cancel a stroke, or clear the selection |
| `Delete` / `Backspace` | delete cell / selection |

Directional keys and `Shift`-modified mouse both work everywhere.

## Schemes

Digits `1`–`9` then `0` select the first ten rail tools in rail order —
pencil, erase, box, line, color, fill, dropper, text, select, move. The
eleventh rail tool, `pan`, has no digit: reach it with `Ctrl-T` or the
command palette. In `vim` the digits stop at `9`, because `0` is line start.

### `simple` — arrow-first, no advanced editor

Arrows move; `Space` or `Enter` is the primary click (draw/commit);
`Shift-Space` is the secondary click (same as right-click: pick char/bg,
square-force a Box/Line); `Delete`/`Backspace` erase.

| Keys | Action |
|---|---|
| `p e b l c f d t s m` | pencil / erase / box / line / color / fill / dropper / text / select / move |
| `1`–`9`, `0` | tools in rail order |
| `[` `]` | previous / next palette tab |
| `,` `.` | previous / next palette character |
| `=` `-` | cycle foreground / background |
| `\` | swap fg/bg pots |
| `r` | cycle box style (light → heavy → double → rounded → ascii) |
| `h` | toggle axis-first lock |
| `g` | toggle preview |
| `w` / `W` | next / previous widget kind |
| `u` / `U` | undo / redo |
| `a` | select all |

### `vim` — hjkl + modes

Arrows also work.

| Keys | Action |
|---|---|
| `h j k l` | move left / down / up / right |
| `i` | pencil (insert) |
| `x` | delete cell/selection |
| `r` | box |
| `v` | select |
| `t` | text |
| `Space` / `Enter` | draw / commit |
| `y` `d` `p` | copy / cut / paste |
| `u` / `U` | undo / redo |
| `a` `c` | select all / clear selection |
| `n` / `N` | next / previous layer |
| `f` | cycle box style |
| `g` / `G` | cursor to origin / center cursor |
| `0` / `$` | line start / line end |
| `1`–`9` | tools by number (rail order) |
| `/` | palette search |
| `:` | command palette |

### `retro` — QAOP + fire (8-bit emulator)

| Keys | Action |
|---|---|
| `Q A O P` | up / down / left / right |
| `Space` / `Enter` | fire (draw / commit) |
| `n e b l f d t s m c` | pencil / erase / box / line / fill / dropper / text / select / move / color |
| `1`–`9`, `0` | tools |
| `x` | swap pots |
| arrows | also move |

### `drawing` — Aseprite/Photoshop letters

| Keys | Action |
|---|---|
| `B` | pencil (brush) |
| `E` | eraser |
| `G` | fill (paint bucket) |
| `L` | line |
| `U` / `R` | rectangle (box) |
| `T` | text |
| `I` | eyedropper |
| `M` | marquee (select) |
| `V` | move |
| `X` | swap fg/bg |
| `[` `]` | previous / next palette character |
| `-` `=` | cycle fg / bg |
| `A` | select all |
| `W` | next widget |
| `Space` / `Enter` | draw / commit |

### `omaframe` — native

The original mouse-first mapping: arrows move the cursor, letters are not
intercepted (pencil chars and text type as before). Set **arrows draw** in
Options to have arrows follow a live stroke for keyboard drawing.

This is the one scheme where `Space` is not always a click: with Text it
types, and with Pencil it picks the blank/transparent character.

| Keys | Action |
|---|---|
| `Space` / `Enter` | primary click (any tool but Text and Pencil) |
| `Shift-Space` | secondary click (any tool but Text and Pencil) |
| `Space` (pencil) | pick the blank/transparent char |
| `L` | cycle box style |
| `A` | toggle arrowheads |
| `[` `]` | previous / next palette tab |

## Workflows

**Draw a box/line:** pick the tool, move to the start, `Space` (anchor),
move with the arrows (the preview follows), `Space` again to commit.

**Pencil/erase freehand:** `Space` starts, arrows paint as you move, `Space`
ends.

**Flood fill / dropper:** pick the tool, move, `Space`.

**Text:** pick text, `Space` to place the caret, type, `Enter` commits
(`Shift-Enter` newline), `Esc` commits.

**Select and move:** pick select/move, `Space` to start the rubber band,
arrows extend it, `Space` ends. `Ctrl-A` selects all, `Ctrl-X` / `Ctrl-V`
move by cut-paste, `Delete` clears.

**Color:** `=`/`-` cycle the pots, `\` (or `X` in drawing) swaps them, the
dropper tool copies fg (`Space`) or bg (`Space` with secondary, see Options).

**Layers:** `Tab`/`Shift-Tab` cycle; command palette has add / delete /
rename / toggle visibility.

**Widgets:** `w`/`W` arm a kind, `Space` stamps it at the cursor.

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
| keyboard scheme | omaframe / simple / vim / retro / drawing |
| wrap cursor at edges | cursor wraps instead of stopping |
| confirm quit when clean | always show Save/Discard/Cancel on quit |
| mouse enabled | process mouse events (keyboard unaffected) |
| arrows draw (native scheme) | native arrows follow a live stroke |
| keep search focused | stay in palette search after picking a glyph |

## Command palette

`Ctrl-K` (or `:` in vim) opens a filter box. Type to filter action names
(`Up`/`Down` or `Ctrl-P`/`Ctrl-N` to move), `Enter` runs the highlighted
action, `Esc` closes. It is the guaranteed path to every operation in every
scheme.
