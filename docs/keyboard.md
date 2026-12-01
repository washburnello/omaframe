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

Fields include the Text tool session, the file dialog filename and path rows,
the palette and Widgets searches, inspector text/int edits, layer rename, style
names, builder names/categories/slot names, and any other inline editor.

Nothing outside a focused field responds to keys.

## Menu bar

The top border carries `New`, `Save`, `SaveAs`, `Open`, `Edit`, `Settings` and
`Quit`. Clicking `Edit` opens a dropdown with Undo, Redo, Cut, Copy, Paste,
Delete, Select all, Export to clipboard, Flatten widget, Save selection as
widget, Cycle box style, Toggle arrowheads, Swap pots, Toggle preview and
Update styles. Rows that cannot do anything right now are dimmed. Hover
highlights a row, a click runs it, and a click outside (or `Esc`) closes the
dropdown.

`Settings` opens the options overlay: click a row to toggle it, right-click
cycles it back, the ` close ` row (or `Esc`) closes it. Changes save
immediately.

The menu bar adapts to its width. On wide terminals all labels and both
`Settings` and `Quit` words show; on narrower bars the separators tighten,
`Settings` becomes a gear glyph and `Quit` becomes a close glyph, and the
trailing file actions clip before the tails do.

## See also

- `docs/design-dock.md` — the menu bar and dropdown contract.
- `docs/tools-spec.md` — what each tool does when you drag it.
