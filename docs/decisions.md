# Decisions

Current product decisions, grouped by topic. Each is enforced by the code.

## Canvas and model

- The canvas is infinite: coordinates are unbounded and may be negative. `Document.grid` is only the new-file hint and the minimum export frame, which expands to fit content around it.
- Layers are sparse and compose top-wins. A cell is transparent when it is absent, its glyph is zero-width, or its `ch` is empty, space or NUL with no `bg`; a space carrying a `bg` is a coloured blank and composes normally. There are no blend modes.
- Painting, erasing and snapping act on the active layer only. A selection move may touch several layers; it is still one undo entry with a per-layer inverse diff.
- A wide glyph lives at its anchor with a derived continuation guard; painting on the guard clears the anchor, so no orphan half-glyph survives.
- Undo is one diff-stack entry per gesture, capped at 50. A new commit clears redo, even when it changed nothing.
- `Document.active` is private: `active()` clamps the report, `set_active()` clamps the write, and `active_layer()`/`active_layer_mut()` cannot panic (a directly emptied public `layers` stack heals with one layer). Every layer add/remove/reorder path goes through the accessor.

## Junctions and shapes

- Auto-junctioning is light-glyph only (`─ │ ┌ ┐ └ ┘ ├ ┤ ┬ ┴ ┼`). Heavy, double, rounded and ASCII boxes draw their own corners but never junction with neighbours.
- No 45° diagonals: lines are axis-aligned or a single-bend polyline. `╱ ╲ ╳` are palette characters only.
- The oval rasterizer picks `─` / `│` by local slope; it emits no corner glyphs and does not snap.
- Snap normalization is local: two passes over the patch and its one-ring neighbours, so a junction chain further away settles on a later stroke.
- Shape nodes (box, oval, line) meet the same way, but their junctions are derived by the render walk, never stored: line ends bind to whatever light perimeter they touch, crossing lines draw `┼`, and light borders that abut merge. Widget art and painted cels never take part.

## Tools

- Pencil writes raw cells from the pots and never snaps; junctions appear only when a box, line or entity gesture runs the snap pass.
- Box uses the active outline style (light, heavy, double, rounded, ascii). Shift or the square lock keeps it square with the anchor corner fixed.
- Line is vertical-first by default; Shift or the axis-first lock flips the bend. An arrowhead points along the last leg's direction.
- Text is an overwrite session. Enter, Esc and a tool switch commit it as one undo entry; Shift-Enter starts a new line. Backspace clamps at the session origin and rejoins a wrapped line; Delete erases at the cursor.
- Eraser paints single-cell deletions along the drag and unsnaps the junctions it disconnects on commit. It never erases widget art: the status line says `widget · select and Delete, or flatten`.
- Fill floods connected same-colour content, or empty space, inside the visible viewport; one fill is capped at 20,000 cells and commits immediately.
- Dropper picks the foreground pot on a click and the background pot on a secondary click. It never paints or switches tools.
- Select is one tool (`s`) and its selection is a set of entities (`Sel::Set(Vec<Ent>)`: box, word, whole polyline, widget, or loose cells), never a cell bag or a bbox. `Alt`-drag moves the set; `Shift`-click toggles an entity in or out and `Shift`-drag adds a band; a plain band takes entities fully inside plus loose pencil cells. The Edit menu's `Select all` selects everything visible. Copy and cut act on exactly the selected entities' cells (a widget contributes its rendered art, and cut removes the object); Delete removes selected widget objects and erases the other entities' cells, so pasting can never duplicate unselected content. A pick switches the active layer to the picked entity's layer because painting targets it. Switching tools or clicking a palette swatch keeps the selection; moves commit one undo entry across every touched layer and undo restores the same set. Handles are chrome one cell outside a single selected box or widget (never on its art), hit-test with one cell of slop, and are the only resize entry point: a drawn box keeps its own border glyph classes, reflows attached connectors, refuses to shrink past its interior content, and one resize is one undo entry. A single-row widget resizes horizontally only; multi-selections and non-box entities have no handles.

## Widgets

- A widget is a live object (a `Node` with a `Body::Widget`) rendered at compose time; its art is never stored in cels. Paint on the same layer wins over the widget, so flattened art and hand edits always read on top.
- Widget layers are persisted by layer name and held at runtime as an index that is remapped on layer reorder and layer delete (deleting a layer deletes its widgets and their descendants).
- Object ids are stable and unique; selections reference the id, never a Vec index. A pick resolves the innermost (deepest) widget on a visible layer.
- The kit is 24 kinds: containers `window`, `dialog`, `tabs`, `group`; data `list`, `table`, `tree`, `menu`, `menubar`, `statusbar`, `keyhints`, `breadcrumb`; controls `input`, `button`, `checkbox`, `radio`, `toggle`, `dropdown`, `slider`, `progress`, `sparkline`, `spinner`, `scrollbar`, `divider`. Deprecated `panel` and `close` map on load (`panel` → `window`, `close` → compact `button`).
- Every kind declares a field schema (`Text`, `Int{min,max}`, `Enum`, `Bool`, `List` of strings/ints/records) with defaults. Props are validated/defaulted on stamp and load: missing → default, wrong type → default, ints clamp, unknown keys are kept but ignored. Lists are arrays of strings or records; `PropValue::List`/`Record` carry them.
- Kinds are drawn from a skin: named glyph slots (borders per style, check/radio/toggle marks, bar fill/empty, list/tree/menu/scrollbar/slider parts) plus a role map. Colours resolve instance `roles` → kind skin → style roles → kind default roles → `foreground`; renderers take every glyph from the skin and every colour from a role. The built-in `omarchy` style is read-only; named styles in `~/.config/omaframe/styles/` override it per kind.
- State lives in `props` (`checked`, `selected`, `on`, `focused`, `value`, `active`, …), not in a style-word variant. Stamping arms a base kind with its schema defaults; the Widgets panel lists the 24 base kinds.
- Nesting: `window`, `dialog`, `tabs` and `group` are containers. Stamping a widget fully inside one on the same layer parents it to the innermost container. Moving a parent moves the whole family in one entry; resizing a parent re-renders its frame only; deleting or flattening a parent takes the family.
- Delete with a widget selected removes the object (family included) in one undo entry. Flatten (Edit menu `Flatten widget`, CLI `omaframe-export --flatten`) bakes the family's art into its layer and removes the objects, one undo entry.
- Undo snapshots the whole widget list per gesture (props and parent included); structural layer edits snapshot both the stack and the widget list.
- A style is a named group of widgets (per-kind skins + roles), not a per-widget variant. The built-in `omarchy` is read-only; users duplicate it. Style files hold overrides on top of `omarchy` and live in `~/.config/omaframe/styles/<name>.json`.
- Rendering resolves each instance's `style_set` as document-embedded → user library → built-in. A document embeds every non-built-in style it uses, so it renders the same without the library; the library copy never silently overrides the document (an explicit palette action refreshes embedded copies in one undo entry).
- Some widgets animate live on the canvas (`spinner` cycles its preset's frames, a focused `input` blinks its caret at ~530 ms). The clock is view state, passed into rendering as an optional `Anim { now_ms }`: the same renderers fold it into their stored prop and stay static without it, so exports, clipboard, flatten, picks and selection highlights read the stored frame and a visible caret. The overlay cache keys on the animation phase only while a widget on a visible layer moves, the event loop polls at that step (80–120 ms) only then (document presence, not viewport intersection — hiding the layer stops it), and an Options row `animate widgets` (default on, `animate_widgets=` in the options file, palette `toggle widget animation`) turns it off. Animation never touches the document, the dirty flag or undo.
- The kind prop `style` is shape state (`bracket`, `rounded`, …); the instance field `style_set` is the skin group. They are deliberately separate names.
- A widget's colours come from its **style**: fresh stamps carry no `fg`/`bg` props (the palette pots do not bleed into new widgets). Per-instance colour changes are the inspector's Colours rows (`roles` overrides). A `fg`/`bg` prop is honoured when present — migrated v1/v2 art pins both so old files look identical — and `normalize_props` never invents them; an absent `fg` means the kind's `text` role, then the style's. Editing the `text` colour row migrates a legacy `fg` into `roles.text`; resetting the row clears the role and the prop.
- Exports and clipboard text use document-embedded styles only (no library scan), keeping output hermetic.
- The Widgets panel's top row is the style picker; the widget browser is the cross-style view (style list + default-size previews) opened from it or the palette.
- Styles are edited **on the normal canvas**, not in a form: opening a style template lays every kit kind out at its standard size as plain paint (kind names on a guide layer above), and the ordinary drawing tools edit it. Menu Save writes the style file; there is no separate template file format.
- A template is an in-memory binding only: the style name plus each sample's origin and per-cell provenance (glyph slot, fg/bg role). The `.oframe` document the canvas shows is never saved, and the binding never enters a file.
- Provenance comes from the render path: `CellBuf` records slot/role per painted cell when a template asks (`CellBuf::tracking`), so text runs, slot glyphs and role inks are distinguished by construction rather than guessed from the art.
- Extraction reads the `Template` layer only, at the cells each slot/role occupied: majority glyph per slot, majority theme per role, with a status warning naming kind+slot/role when positions disagree; text content edits are ignored with one info message; ramp slots (sparkline levels, spinner frames) are skipped because single cells cannot reconstruct them.
- Only values that differ from `omarchy` are written, so style files stay overrides-only; overrides for slots/roles the template did not exercise are preserved. Glyph and role edits land in that kind's skin (edits are per widget kind).
- Leaving template mode (New/Open/quit) uses the normal unsaved-work guard; template edits are ordinary document edits until saved, but Save writes the style, not the document.
- Format v3 is the only writer. v1/v2 widgets migrate deterministically: bake the old shape, pick the layer whose cells match best, delete only cells that still match (hand edits stay as paint), read colours from the matched art, assign ids.
- Rendering clamps dimensions at 256 cells and caps list walks; 1×1 and huge rects never panic, and list/table/tree/menu overflow shows an ellipsis.

## Freeform widgets and the builder

- Styles own widgets, not just skins: a style is a group of widgets, and that group may include **freeform** user widgets (`custom:<name>` in `widgets`) alongside the 24 built-in kinds. A name resolves inside the instance's `style_set`; the same name in two styles is two widgets.
- Freeform widgets are drawn, not parametrized: art cells carry their own theme-name inks, and repeat rows/columns plus named text slots are the only stretch surface. They are not a second render DSL.
- Stretch semantics: repeat lines expand **in place** (content after them shifts) and are shared evenly; shrinking drops repeat lines first. An axis without repeat lines is fixed, so its handles are locked. Minimum size = drawn size minus repeat lines (at least 1×1).
- Text slots become ordinary Text props on the instance (one per slot), defaulting to the text drawn in the slot rect. Slot rects stretch with the repeat lines they cross; text renders on the first mapped row, clipped and aligned.
- Building happens on the normal canvas with all drawing tools: a special `Art` + `Guides` document, guides excluded from the saved art, Save writes the style file instead of an `.oframe`, and leaving goes through the unsaved-work guard. Side-panel commands are the only builder chrome.
- Save targets a writable library style; the built-in `omarchy` is never mutated, so the first save on it asks for a copy's name first (same rule as style templates). Name collisions need a second confirm; deleting a widget is two-step in the browser.
- `save selection as widget` composes the selected cells (widget overlays flattened) and trims to the drawn art's bounding box; `edit widget` reopens the definition with slot/repeat coordinates converted to canvas coordinates.
- Documents keep embedding the full styles they use, `widgets` included, so freeform art renders hermetically when the library file is gone.

## Files

- `.oframe` only: the loader rejects every other extension before reading, and Save appends `.oframe` when the name has none. A name with another extension is refused, never rewritten.
- Saving is explicit, never automatic; the dirty `*` marks unwritten changes and the File row shows `saved HH:MM` after a write.
- A Save As onto an existing path needs a second press (the confirm button reads `Overwrite` and the message row arms to that exact path); any field change disarms it. Plain Save rewrites the bound path directly.
- Quit, New and Open guard unsaved work with Save / Don't save / Cancel. A pathless document diverts to Save As.
- New files use the `Background` / `Frames` / `Text` layers with `Frames` active. `Background` is the protected bottom layer: it cannot be renamed, deleted or reordered.

## Colour and theme

- A cell colour is a live theme variable resolved against the active Omarchy theme; there are no ANSI slots or fixed RGB values in stored files. Chrome is also a live theme variable.
- The Colors panel groups swatches as Background, Foreground, Accent, Colors and Brights.
- App chrome follows the live Omarchy theme; canvas cells keep their own wireframe colours. The preview toggle changes only the canvas background surface.

## Build

- Edition 2021 vs 2024: stay on 2021. Edition 2024 buys this crate nothing and would churn every source file.
- MSRV 1.88, driven by ratatui 0.30. Release builds use LTO and strip for a single static binary.
