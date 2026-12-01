# Input

omaframe is **mouse-only for now**. Every action lives on a clickable control:
the tools rail, the palette, the colors and layers panels, the menu bar, and
the right-hand widget panels. There is no global key map, no command palette
and no keyboard cursor.

A coherent keyboard scheme will be designed once the feature set settles and
reapplied then. Until that happens, keys only work inside a focused text
field.

## Field editing

A focused field keeps normal text-entry keys:

| Key | Action |
|---|---|
| characters | type into the field |
| `Backspace` / `Delete` | edit the field |
| `Left` / `Right` | move the caret (or step an int field) |
| `Enter` | confirm the field / finish the action |
| `Esc` | cancel the field (or close an overlay) |

A live Text tool session is a field too: `Enter` commits, `Shift-Enter` starts
a new line, `Esc` cancels the session. Terminal (bracketed) paste goes into
whichever field has focus, and nowhere else.

Fields include the Text tool session, the file dialog's path field and
inline `New Folder` row, the File row's inline name/folder/rename field, the
palette and Widgets searches, inspector text/int edits, layer rename, style
names, builder names/categories/slot names and its frame ms/fps fields, the
timeline's fps and per-frame duration fields, and any other inline editor.

The timeline is mouse-only like everything else: there is no play/pause key,
no frame-stepping key and no scrub key. Play, transport, fps, loop, frame
duration and the structural frame buttons are all clicks on the panel and
its Edit-menu items.

## Timeline fields

Clicking `{n} fps` or right-clicking a frame number opens an inline numeric
field on the timeline toolbar:

| Key | Action |
|---|---|
| digits | type the value (the first digit replaces it) |
| `Backspace` / `Delete` | clear the value |
| `Left` / `Right` | step it (fps 1–60, duration 16–10000 ms) |
| `Enter` | confirm |
| `Esc` | cancel the edit |

Nothing outside a focused field responds to keys. Clicking a field focuses it
with the caret where clicked; clicking anywhere else unfocuses it (and
cancels a live File-row edit).

`Esc` has one global job when no field, session or drag owns the keyboard: it
leaves the object interior the canvas is inside, one level per press. The
breadcrumb in the canvas top border is the mouse route to the same levels.

## File dialog

The dialog has ONE path field, and it always shows exactly the path that will
be written (an omitted `.oframe` is shown appended in dim text). Clicking the
field focuses it with the caret where clicked; clicking a list row selects
that row and puts its path in the field; clicking anywhere else unfocuses the
field, so typing never lands in a field you are not looking at.

| Key | Action |
|---|---|
| characters | type into the field |
| `Backspace` / `Delete` | edit the field |
| `Left` / `Right` | move the caret |
| `Enter` | confirm the field (a folder path navigates into it) |
| `Esc` | close the dialog (or cancel the inline `New Folder` row) |

A Save picker opens with its field focused and the prefilled stem selected, so
the first keystroke replaces the suggestion. A real double-click (≤ 500 ms on
the same row) opens the folder/file; a single click only selects.

## Menu bar

The top border carries `New`, `Save`, `SaveAs`, `Open`, `Edit`, `Settings` and
`Quit`. Clicking `Edit` opens a dropdown with Undo, Redo, Cut, Copy, Paste,
Delete, Select all, Export to clipboard, Add frame, Show timeline, Hide
timeline, Flatten widget, Convert to characters, Convert to shape, Save
selection as widget, Cycle box style, Toggle arrowheads, Swap pots, Toggle
preview and Update styles. Rows that cannot do anything right now are
dimmed. Hover
highlights a row, a click runs it, and a click outside (or `Esc`) closes the
dropdown.

`Settings` (a gear glyph on narrow bars) shows active while its panel is
open and toggles it; the panel's ` close ` word or `Esc` closes it too. See
"Settings panel" below.

The menu bar adapts to its width. On wide terminals all labels and both
`Settings` and `Quit` words show; on narrower bars the separators tighten,
`Settings` becomes a gear glyph and `Quit` becomes a close glyph, and the
trailing file actions clip before the tails do.

## Settings panel

`Settings` replaces the canvas box with the settings panel; menu, side panels
and status line keep working. Rows are mouse-only: click flips a toggle,
cycles a choice forward or runs an action, right-click cycles a choice back,
the wheel scrolls the rows (and steps a number row under the pointer), and
hovering a row puts its hint on the status line.

A numeric row is a field while it is open:

| Key | Action |
|---|---|
| digits | type the value (the first digit replaces it) |
| `Backspace` | edit the value |
| `Left` / `Right` | step the value within its range |
| `Enter` | confirm |
| `Esc` | cancel the edit (or close the panel when no field is open) |

Everything else on the panel is a click; keys belong to a side-panel field
whenever one holds the keyboard, and `Esc` only closes the panel when none
does.

## Pointer shapes

On terminals that speak `OSC 22` the mouse pointer gains a shape per region,
so the affordance is visible before the click: `crosshair` on the canvas for
the drawing tools, `text` over the Text tool and every field, `move` /
`grabbing` over a cell run (Select) or an object (Move), the matching resize
arrow over a selection handle or a panel seam, `pointer` over clickable chrome
and scrollbars, and `not-allowed` when the Erase tool is over an object. Everywhere else the
pointer is `default`.

Support is detected once at startup by querying `OSC 22` (a short read before
the event loop starts, so the terminal's reply is never mistaken for typing).
When no reply comes, known terminals are recognised from the environment
(kitty, Ghostty, foot, WezTerm, xterm) while Alacritty is known-bad; inside a
multiplexer (`tmux`, `zellij`, `screen`) or an unknown `TERM_PROGRAM` only a
real reply counts. Settings ▸ General ▸ `pointer shapes` overrides detection
with `auto` / `on` / `off`, and Settings ▸ About reports what was detected.

The pointer is always reset to the terminal's own shape on exit (including the
panic path). Terminals without `OSC 22` keep the older language: hovered panel
seams and rows light up with the theme accent instead.

## See also

- `docs/design-dock.md` — the menu bar, dropdown and Settings panel contract.
- `docs/tools-spec.md` — what each tool does when you drag it.
