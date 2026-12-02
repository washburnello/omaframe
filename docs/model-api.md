# Model API

The document model in `src/model/` (`mod.rs`, `frames.rs`, `node.rs`,
`history.rs`, `io.rs`, `export.rs`): cells, layers, cels and frames, compose,
nodes, undo, unicode width, the `.oframe` schema and text export.

## 1. Core types

```rust
/// One painted cell. `Cell::erased()` (empty `ch`) == transparent (§3).
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Cell {
    // One grapheme: a single char, a wide char, or a base char plus one
    // combining mark. `""` / `" "` / `"\0"` are transparent unless `bg` is
    // set, which paints a coloured blank.
    pub ch: String,
    pub fg: PaintColor,
    pub bg: Option<PaintColor>, // Some + a space = coloured blank
    pub bold: bool,
    pub italic: bool,
}

/// A live Omarchy theme variable (`"red"`, `"foreground"`, `"accent"`, …),
/// resolved against the current theme at render/export so the wireframe
/// re-tints on theme switch.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum PaintColor {
    Theme(String), // lowercase theme variable name
}

/// Sparse layer: only non-transparent cells stored.
#[derive(Clone, Default, Debug)]
pub struct Layer {
    cells: HashMap<(i32, i32), Cell>,
}

/// Ordered stack, index 0 = bottom.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Document {
    pub name: String,
    pub grid: (u32, u32),        // (w, h); new files default 80x24
    pub layers: Vec<NamedLayer>, // >= 1
    active: usize,               // private; read with active()
    pub nodes: Vec<Node>,        // objects in z-order (§6)
    pub frames: Frames,          // document timeline (§5.1)
    pub styles: BTreeMap<String, Style>, // embedded non-built-in style defs
    pub preview_dark: bool,      // background-surface hint, never cells
    pub palette_tab: String,     // last-active tab id, informative
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NamedLayer {
    pub name: String,
    pub visible: bool,
    pub cels: Vec<Cel>,          // one per frame
}

/// One canvas's content on one frame: its own cells, or a hold.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Cel { #[default] Hold, Own(Layer) }
```

`Document::new` creates `Background` / `Frames` / `Text` with `Frames`
active (index 1). `active` is private: `active()` clamps the reported index,
`set_active()` clamps the write, and `active_layer()`/`active_layer_mut()`
never panic. `layers` stays public; every add/remove/reorder path clamps the
active index through `set_active`.

Layer content is read through cels:

```rust
impl NamedLayer {
    pub fn cel(&self, frame: u32) -> &Layer;          // resolves a hold
    pub fn cel_mut(&mut self, frame: u32) -> &mut Layer; // materializes a hold
    pub fn cel_source_frame(&self, frame: u32) -> Option<usize>;
}
```

One frame index drives every read: `App.frame` (the playhead — the frame the
tools paint into) is passed to compose, the node render walk, exports, picks,
flatten and the clipboard. Picks and flatten resolve freeform art through the
same frame/time mapping as the canvas (the playhead's document time), never
the wall clock. A hold at index 0 resolves to an empty canvas. The timeline
panel (§5.1) moves the playhead; playback moves it on a clock.

Validation: `fg` is a theme variable name (`[a-z][a-z0-9_]*`); `bg` is the
same or transparent (`None`, written as `null`); `ch` is at most one spacing
character (a lone base/wide char, or base + one combining mark). Legacy v1
integer slots are converted on load. Hex colours and invalid names are a loud
error, never a silent clamp.

## 2. Layer ops

```rust
impl Layer {
    pub fn get(&self, x: i32, y: i32) -> Option<Cell>;   // None = absent OR transparent
    pub fn get_raw(&self, x: i32, y: i32) -> Option<&Cell>; // markers included
    pub fn set(&mut self, x: i32, y: i32, c: Cell);      // stores verbatim
    pub fn keys(&self) -> impl Iterator<Item = (i32, i32)> + '_;
    pub fn entries(&self) -> impl Iterator<Item = ((i32,i32), Cell)> + '_;
    pub fn entries_ref(&self) -> impl Iterator<Item = ((i32,i32), &Cell)> + '_;
    pub fn len(&self) -> usize;                         // raw entries, markers incl.
    pub fn clear(&mut self);
    pub fn set_from(&mut self, other: &Layer);          // merge raw entries
    pub fn apply(&mut self, patch: &Layer) -> Option<Layer>;
}
```

`set` stores cells verbatim, including transparent deletion markers, so the
eraser can build scratch layers this way. Committed layers stay sparse
because `apply` turns transparent patch values into key removals and load
drops transparent entries. `get` / compose filter markers out;
`keys` / `entries` / `len` count raw entries.

`apply` is the undo atom: fold `patch` into the layer and return the inverse
diff of every key whose value changed (patch keys plus the one-step
neighbours a wide-char paint can clear). `None` means nothing changed, so no
undo entry is pushed. Patch entries are applied in `(y, x)` order.

## 3. Transparency

A composed cell is transparent iff the key is absent, its glyph is
zero-width, or `ch` is empty, space or NUL with no `bg`. A space carrying a
`bg` is a **coloured blank** (a filled panel from a `.cast` import, or a
widget's accent block): it composes, exports and renders like any other cell.
Consequences:

- Eraser writes `Cell::erased()` (key removal); a space with `bg` is not an
  erasure.
- Text backspace and delete write `Cell::erased()`.
- Export trims trailing transparent cells per row, so space-filled and
  erased tails export identically; a trailing coloured blank keeps its cells.

## 4. Compose — top-wins

```rust
impl Document {
    pub fn compose(&self, scratch: &Layer, x: i32, y: i32) -> Option<Cell>;        // frame 0
    pub fn compose_at(&self, frame: u32, scratch: &Layer, x, y) -> Option<Cell>;
    pub fn compose_with(&self, overlays: &[Layer], scratch: &Layer, x, y) -> Option<Cell>; // frame 0
    pub fn compose_with_at(&self, frame: u32, overlays: &[Layer], scratch: &Layer, x, y) -> Option<Cell>;
    /// The winning cell plus the layer it came from (scratch = active layer).
    pub fn compose_layer_with_at(&self, frame: u32, overlays, scratch, x, y) -> Option<(usize, Cell)>;
    pub fn cell(&self, x: i32, y: i32) -> Option<Cell>;                    // committed, frame 0
    pub fn cell_at(&self, frame: u32, x: i32, y: i32) -> Option<Cell>;
    pub fn cell_with(&self, overlays: &[Layer], x: i32, y: i32) -> Option<Cell>;      // frame 0
    pub fn cell_with_at(&self, frame: u32, overlays: &[Layer], x, y) -> Option<Cell>;
    pub fn is_continuation(&self, x, y) -> bool;                           // frame 0
    pub fn is_continuation_with_at(&self, frame: u32, overlays, x, y) -> bool;
}
```

Order: `layers[0]` bottom → top layer → `scratch` topmost. Invisible layers
are skipped. The first non-transparent cell from the top wins. There are no
blend modes. Every layer read goes through its cel for the frame asked for
(`cel(frame)`, which resolves holds).

Node art is a derived overlay: `render::render_frame(doc, frame, source,
preview, anim)` (§6) builds one `Layer` per document layer, and the `*_with`
readers insert it under that layer's own cells and above the layer beneath —
hand paint wins over a shape or a widget. An object's interior content (§6.1)
is part of that overlay too, at document coordinates. The TUI caches the
overlay on the history generation, the frame, the live resize previews, the
style-library generation and the animation phase; exporters, the clipboard,
flatten and picks build it per call. Node art is never stored in cels; an
interior cel is stored inside its node and only ever painted through the walk.

## 5. Undo

```rust
/// Which canvas a diff applies to, and on which frame.
pub enum Owner { Layer(usize), Interior(u32) }
pub struct CanvasId { pub owner: Owner, pub frame: u32 }

pub enum FramesOp {
    Timeline { frames: Frames },            // restore this state (self-inverse)
    Insert { at: usize, frame: Frame,
             cels: Vec<(Owner, Cel)>, keys: Vec<TrackKeys> },
    Remove { at: usize, frame: Frame,
             cels: Vec<(Owner, Cel)>, keys: Vec<TrackKeys> },
    Move { from: usize, to: usize },        // self-inverse
    Cels { entries: Vec<(Owner, usize, Cel)> },
}

// One track's keys dropped at a frame, with its interp for exact undo.
pub struct TrackKeys {
    pub id: u32, pub prop: String, pub interp: Interp, pub keys: Vec<Keyframe>,
}

pub struct HistoryEntry {
    pub diffs: Vec<(CanvasId, Layer)>, // inverse patches, one per touched canvas
    pub selection: Sel,                // pre-gesture selection (same value)
    pub nodes_before: Option<Vec<Node>>,
    pub layers_before: Option<(Vec<NamedLayer>, usize)>,
    pub styles_before: Option<BTreeMap<String, Style>>,
    pub frames_op: Option<FramesOp>,   // inverse timeline change
}

pub struct History {
    undo: Vec<HistoryEntry>,          // capped at 50 (MAX_UNDO)
    redo: Vec<HistoryEntry>,
    pending_selection: Sel,
    selection: Sel,
    generation: u64,                  // bumped on commit/undo/redo
}
```

- `commit(doc, patch)` commits to the active layer on frame 0 (convenience).
- `commit_layer(doc, idx, patch, selection)` commits to one layer on frame 0.
- `commit_canvas(doc, canvas, patch, selection)` commits to one canvas — a
  layer or an object's interior, on the named frame — and `commit_canvases(
  doc, patches, selection, nodes_before)` does several in one entry. Interior
  edits are always canvas-qualified this way (`CanvasId::Interior(id)`), so
  undo can never land them on a layer that shares the frame.
- `commit_multi(doc, patches, selection, nodes_before, frame)` commits one
  patch per layer as a single entry on `frame` (a move can span layers).
- `commit_full(..., nodes_before)` is the one-layer form and also snapshots
  the object list.
- `commit_structure(doc, layers_before, active_before, selection)` records a
  whole-stack change (layer add/delete/rename/reorder) with an empty diff;
  `commit_structure_full` also snapshots the object list (layer delete/reorder
  remap or drop objects, so their indices must revert with the stack).
- `commit_styles` snapshots the embedded style map (update-from-library).
- `commit_frames(op, selection)` records a timeline change. The change is
  applied to the document first; `op` is the inverse, and
  `FramesOp::apply(doc)` applies it and returns the reverse for redo.
- Committing a patch to a **held** cel materializes its copy-on-write `Own`
  cel; the same entry also carries `FramesOp::Cels` restoring the hold, so
  undo puts the cel back as it was (content and own/hold state together).
- `generation()` is the cheap invalidation key for derived state that scans
  the document (the canvas hover pick); `touch()` bumps it for structural
  toggles that change what is drawn without an undo entry (layer visibility)
  and for the live object drags that rewrite the node list per update.
- `CanvasId` resolve: `Owner::Layer(i)` reads `layers[i].cel_mut(frame)`,
  `Owner::Interior(id)` reads `node(id).cel_mut(frame)`. `Document::canvas`
  is the read-only read of the same address. An entry whose canvas vanished
  stays on the stack and the undo reports false.

Rules: an entry is pushed only when the diff is non-empty — except an object
change with identical cells, which still needs an entry. Any commit clears
redo, even a no-op one. The stack is truncated to 50 (`drain(..len-50)`).
Undo restores the captured selection, objects, stack, styles and timeline.
`selection` is a `Sel` (see `tools-spec.md` §7), so a selection never widens
into its bbox across an undo. Cells carry the `CanvasId` they were selected
on; objects carry stable node ids.

```rust
pub enum Sel {
    None,
    Cells { canvas: CanvasId, cells: Vec<(i32, i32)> }, // Select tool
    Objects(Vec<u32>),                                  // Move tool
}
```

## 5.1 Timeline

```rust
pub enum LoopMode { Once, Loop, PingPong }       // "once" | "loop" | "pingpong"
pub struct Frame { pub ms: u32, pub name: String }
pub struct Frames { pub list: Vec<Frame>, pub fps: u32, pub loop_mode: LoopMode }
```

`Frames::default()` is one frame at `1000/12 = 83 ms`, 12 fps, loop once. A
cel holds (reuses the nearest earlier `Own` cel); a hold at frame 0 resolves
to an empty canvas. A document with more than one frame is an animation.

Structural timeline edits move every canvas's cel list and every widget
track's keys in step, so each op carries the cels and keys it inserted or
dropped and undo restores content, not just timing. `Document::insert_frame`
/ `remove_frame` / `move_frame` / `set_cel` are the shared primitives, with
`shift_track_keys` / `copy_track_keys` / `move_track_keys` /
`take_track_keys` / `restore_track_keys` moving keys the same way; missing
canvases get holds so every canvas stays one cel per frame. Inserting at `i`
shifts keys at or after `i`; duplicating copies the source frame's key onto
the new frame; deleting `i` drops the keys at `i` and shifts later ones
down; reordering carries each key with its frame. The playhead (`App.frame`)
and playback are view state: they never push an undo entry and never dirty
the document. The loader pads a short `cels` list with holds and
truncates a long one, reporting it as a load warning rather than failing.
`load_json` / `load_file` discard warnings; `load_json_with_warnings` /
`load_file_with_warnings` return them (the CLI prints them to stderr).

## 6. Objects and widgets

```rust
pub struct Node {
    pub id: u32,               // stable, unique across the doc (>= 1)
    pub layer: usize,          // runtime index; the file nests by layer
    pub parent: Option<u32>,   // runtime id; the file nests by array position
    pub name: String,
    pub visible: bool,
    pub locked: bool,
    pub body: Body,
    pub cels: Vec<Cel>,        // interior canvases, one per frame (§6.1)
}

pub enum Body {
    Folder,
    Box  { rect: Rect, style: String },
    Oval { rect: Rect, style: String },
    Line { ends: [LineEnd; 2], arrow: bool, style: String, route: Route },
    Widget(WidgetBody),
}

pub enum LineEnd {
    Free { x: i32, y: i32 },
    Attached { node: u32, side: Side, offset: i32 },
}
pub enum Side { Top, Right, Bottom, Left }   // wire: t r b l
pub enum Route { Auto, HorizontalFirst, VerticalFirst }

impl Body {
    pub fn has_interior(&self) -> bool;
    pub fn interior_inset(&self) -> Option<(i32, i32)>; // top-left inset
    pub fn interior_rect(&self) -> Option<Rect>;        // rect minus the inset
}

pub struct WidgetBody {
    pub kind: String,                        // registry key ("button", …)
    pub rect: Rect,
    pub props: BTreeMap<String, PropValue>,  // kind fields + fg/bg
    pub roles: BTreeMap<String, String>,     // role -> theme-name overrides
    pub style_set: String,                   // style name; "omarchy" default
    pub anim: Tracks,                        // property keyframes
}

pub struct Tracks { pub props: BTreeMap<String, Track> }
pub struct Track { pub keys: Vec<Keyframe>, pub interp: Interp }
pub struct Keyframe { pub frame: u32, pub value: PropValue }
pub enum Interp { Hold, Linear }

pub enum PropValue {
    Bool(bool),
    Int(i64),
    Text(String),
    List(Vec<PropValue>),                    // strings or records
    Record(BTreeMap<String, PropValue>),
}
```

Objects live in `Document::nodes`, flat, in z-order: a child always follows
its parent (preorder). The file nests them instead — a layer's `nodes` array
holds its roots, and each object's `nodes` array holds its children. Ids are
unique across shapes, folders and widgets; `Document::node(id)` /
`node_mut(id)` / `next_node_id()` and `node_depth` / `node_descendants` /
`node_family` work on that one space. `Node::widget_body()` /
`widget_body_mut()` are the typed access into a widget; `kind()`, `rect()`,
`props()`, `roles()`, `style_set()`, `tracks()` and the `prop`/`text`/`flag`/
`int` readers are conveniences that answer for widget nodes and are empty /
zero for the rest. Node coordinates (`x`, `y`, `w`, `h`, line ends) are
absolute document cells; only an object's interior cel is local to its own
interior (§6.1), so parent-interior-local node coordinates can still land
without changing the file format.

Widgets are live objects. Their art is rendered at compose time from the kind
registry in `src/widgets/` and is never written into cels.

- **Kinds.** The 24-kind kit: `window`, `dialog`, `tabs`, `group` (containers);
  `list`, `table`, `tree`, `menu`, `menubar`, `statusbar`, `keyhints`,
  `breadcrumb` (data); `input`, `button`, `checkbox`, `radio`, `toggle`,
  `dropdown`, `slider`, `progress`, `sparkline`, `spinner`, `scrollbar`,
  `divider` (controls). `panel` loads as `window` (its `style` becomes
  `border`); `close` loads as `button` with `{label:"X", style:"compact"}`.
- **Schema.** Each kind declares `fields: &[Field { key, label, ty, default }]`
  in `widgets/schema.rs`, with `ty` one of `Text`, `Int{min,max}`,
  `Enum(&[..])`, `Bool`, or `List(Text | Int | Record(cols) | TextOrRecord)`.
  `normalize_props` fills missing fields with defaults, replaces wrong types
  with the default, clamps integers, truncates lists at 4096 and keeps unknown
  keys (ignored). It runs on load and on stamp, so renderers never see a
  missing or mistyped field. Legacy aliases (`on` for radio, `ascii` for a
  style, `style` for a window border) are translated first.
- **Skins and roles.** `widgets/skin.rs` holds `Skin { glyphs, roles }` and
  `Style { name, skins, roles, widgets }`. The built-in `omarchy` style
  keeps the historic glyphs and colours them like a real TUI: muted borders,
  accent titles, accent selection bars. Renderers read every glyph from the
  skin and every colour from a role. Resolution is instance `roles` → kind
  skin → style roles → kind default roles → `foreground`; `props.fg` paints
  body text and `props.bg` paints the whole background. `cells_for_style` and
  `widget_cells_styled` take an explicit `Style`.
- **Freeform widgets.** `widgets/freeform.rs` defines `FreeformDef`
  (`category`, `size`, `cells`, `repeat_rows`, `repeat_cols`, `slots`) and
  the stretch renderer. A style's `widgets` map owns them; an instance kind
  `custom:<name>` resolves there, so its art and slot defaults never leave
  the style. `render` uses the drawn cell inks directly (no roles).
- **Styles.** `widgets/style.rs` defines `StyleDef` (override-only on-disk
  shape), `StyleLibrary` (`~/.config/omaframe/styles/*.json`, rescanned on
  startup and picker/browser open) and `StyleSource`. Each instance's
  `style_set` resolves **document `styles` map → library → built-in
  `omarchy`**; missing/empty means `omarchy`. Stamping copies the picker
  style's full definition into `doc.styles`; on save every non-built-in style
  an instance uses is embedded under the top-level `styles` map. Exports
  resolve embedded styles only. `render::render_frame` with the app's
  `StyleSource` (embedded + library) is the canvas path; `render::overlays`
  is the hermetic embedded-only path exporters and the CLI use.
- History entries also snapshot `styles_before` for the
  `update widget styles from library` action (`History::commit_styles`).
- A stamp creates one widget node on the active layer and, when a container
  (`window`, `dialog`, `tabs`, `group`) on that layer fully contains its rect,
  sets `parent` to the innermost such container. One undo entry. Saving
  nests the node under that parent.
- Moving a selected widget translates its rect and every descendant's rect in
  the same entry. Resizing changes only the object's rect (a parent's frame
  re-renders; children keep absolute rects). Single-row kinds resize
  horizontally only.
- Deleting or flattening a parent takes its whole family with it.
- `widgets::flatten_patches` reads art at the frame passed in (the editor
  passes the playhead; the CLI passes 0) and bakes it into the layer's frame-0
  cel; the editor commits those patches and the object-list snapshot as one
  entry, so undo restores both. The CLI exposes the same operation as
  `--flatten`.
- The eraser only deletes layer cells; widget art survives and the status line
  suggests selecting and deleting or flattening.
- `Ent::Widget { id, rect }` references the stable id, so undo/redo and
  pruning can never point at a shifted Vec index. A pick resolves the
  innermost widget (deepest child, newest on a tie) on a visible layer.
- Zero-size box/oval/widget bodies, duplicate ids and id 0 are loud load
  errors. A v3 `parent` that does not precede its child is one too; v4
  nesting makes parentage structural (children are inside their parent).
- Rendering clamps `w`/`h` at `MAX_BAKE_DIM` (256) and caps list walks, so a
  hostile rect or list cannot allocate or loop without bound; 1×1 and huge
  rects render without panicking.

### 6.1 Object interiors

Some bodies own a drawable canvas inside themselves:

| Body | Interior | Inset |
|---|---|---|
| `Box`, `Oval` | yes | `(1, 1)` |
| widget `window`, `dialog`, `tabs` | yes | `(1, 1)` |
| widget `group` | yes | `(1, 1)` when its `border` prop is `box`, else `(0, 0)` |
| widget `custom:*` | yes | `(0, 0)` |
| other widgets, `Folder`, `Line` | none | — |

`Body::interior_rect()` is `rect` shrunk by the inset on both sides. Interior
cells are stored per frame in `Node.cels` (same `Cel` grammar as a layer,
hold resolution included), sparse and unbounded, in **interior-local**
coordinates: local `(0, 0)` is the interior's top-left, so a document cell is
`(rect.x + ox + cx, rect.y + oy + cy)`. Because the coordinates are relative
to the interior origin, moving the object carries its content and resizing
from a W/N edge moves the origin with the edge — no cell ever has to be
rewritten. Shrinking only clips (the rendered region is
`interior_rect ∩ every ancestor interior`); growing reveals the cells again.
Cells outside the region stay stored.

The app enters an interior by double-clicking an object with the Select tool
(`App::entered: Vec<u32>`, a node-id path, session-only, never saved) or from
a breadcrumb click. `App::active_canvas()` then names the entered object's
interior, and every tool reads and commits through that canvas; leaving
(Esc, or the layer segment of the breadcrumb) returns to the layer canvas.

### 6.2 Render walk

`render::render_frame` is the one walk every reader shares (canvas, export,
clipboard copy, picks, content bounds). Per layer it draws the layer's nodes
in z-order into the layer's overlay:

- `Folder` draws nothing; it only carries children.
- `Box` → `draw::draw_box(rect, style)`: `style` is `light` (default),
  `heavy`, `double`, `rounded` or `ascii`; an unknown name is `light`.
- `Oval` → `draw::draw_ellipse(rect)`: the slope-picked light ring, no
  corners. The stored `style` is kept for a styled oval glyph set later.
- `Line` → both ends resolve against the document first (`LineEnd::resolve`):
  a free end is its cell, an attached end is one cell outside its target's
  side at the stored offset. The renderer walks orthogonal waypoints between
  the resolved cells: `route: auto` leaves an attached side perpendicular to
  it (a three-leg Z when both ends sit on parallel sides) and falls back to
  the longer axis between two free ends; `horizontal`/`vertical` pin the first
  leg. `arrow: true` puts a head on the far end (`b`) pointing
  along the last leg (`▲ ▼ ◄ ►`, `▼` for a zero-length line); an attached far
  end points the head back at its target. A line whose target vanished
  renders nothing (deletion turns its ends free first).
- `Widget` → the kit art at its rect, with every property track sampled at
  the frame: `hold` keeps the previous keyframe, `linear` ramps integer
  values and holds everything else.
- An object with an interior then paints its interior cel (clipped to
  `interior_rect ∩ every ancestor interior`), and its children draw after
  that, inside the same clip, in z-order. Interior paint is not a shape, so it
  never feeds the junction pass.

A derived junction pass then joins the layer's shape cells (§9 of
`tools-spec.md`). Layer cels are not part of the walk: callers compose them on
top, so paint always wins, and a cel cell never feeds the junction pass.

Shapes are still authored by hand in the file (no tool creates them yet —
shape tools are a later phase), but they render and export like any other
node. Zero-size bodies, duplicate ids and id 0 are loud load errors.

### 6.3 Keyframes

`WidgetBody.anim` animates props; everything that reads a widget reads it
through the sampled value:

```rust
pub struct Tracks { pub props: BTreeMap<String, Track> }
pub struct Track { pub keys: Vec<Keyframe>, pub interp: Interp } // keys ascending
pub struct Keyframe { pub frame: u32, pub value: PropValue }
pub enum Interp { Hold, Linear }                                // default Hold

impl Track {
    pub fn key_index(&self, frame: u32) -> Option<usize>;
    pub fn sample(&self, frame: u32) -> Option<PropValue>;
    pub fn set_key(&mut self, frame: u32, value: PropValue);
    pub fn remove_key(&mut self, frame: u32) -> bool;
    pub fn move_key(&mut self, from: u32, to: u32) -> bool;      // refused on a key
    pub fn shift_keys(&mut self, at: u32, delta: i32);           // frame insert/delete
    pub fn take_keys_at(&mut self, at: u32) -> Vec<Keyframe>;    // deleted frame
    pub fn restore_keys(&mut self, keys: &[Keyframe]);           // undo of a delete
    pub fn copy_key(&mut self, from: u32, to: u32);              // frame duplicate
    pub fn reorder_keys(&mut self, from: u32, to: u32);          // frame reorder
    pub fn cycle_interp(&mut self) -> Interp;
}

impl Tracks {
    pub fn animated(&self, prop: &str) -> bool;
    pub fn key_at(&self, prop: &str, frame: u32) -> bool;
    pub fn sample(&self, prop: &str, frame: u32) -> Option<PropValue>;
    pub fn key_frames(&self, prop: &str) -> Vec<u32>;
    pub fn set_key(&mut self, prop: &str, frame: u32, value: PropValue); // creates
    pub fn remove_key(&mut self, prop: &str, frame: u32) -> bool; // last key drops it
    pub fn move_key(&mut self, prop: &str, from: u32, to: u32) -> bool;
    pub fn cycle_interp(&mut self, prop: &str) -> Option<Interp>;
}

impl WidgetBody {
    pub fn prop_at(&self, key: &str, frame: u32) -> Option<PropValue>;
}
```

Sampling rules, shared by the render walk, the inspector and the timeline:

- No keys → the track shows nothing and the base `props` value is used.
- `frame <= first key.frame` → the first key's value.
- Between two keys → `hold` keeps the earlier key's value; `linear`
  interpolates only `Int` values (`a + (b - a) * step / span`, integer
  division, clamped to `i64`) and holds everything else.
- `frame >= last key.frame` → the last key's value (it holds to the end of
  the timeline).
- The spinner is not a track: its glyph advances with the timeline frame
  (`render::Anim.frame`), so a frame is a pure function of its index.

A key is the unit of edit: the inspector's diamond keys or unkeys the current
frame, and editing a tracked property writes its key at the playhead instead
of the base prop. Frame structure edits (`insert_frame` / `remove_frame` /
`move_frame`) move cels and keys together, so a key stays on its content: a
key at or after an inserted frame shifts right (a duplicate also copies the
source frame's key), a deleted frame's keys are dropped and carried in the
undo op, and a reorder carries each key with its frame.

## 7. Unicode width

- Width comes from the `unicode-width` crate: 0, 1 or 2 cells.
- A width-2 glyph lives at its anchor; `Document::is_continuation(x, y)` is
  derived from the committed view, not stored. Renderers skip the guard,
  the cursor steps over it, and export emits nothing for it.
- `Layer` painting maintains the invariant: a paint landing on a
  continuation guard clears the wide anchor to its left; a wide paint clears
  the cell it covers to its right. Last writer wins.
- The loader feeds cells through the same paint path, so overlapping wide
  anchors resolve in file order without orphans.
- Zero-width cells are not stored.

## 8. `.oframe` schema

```jsonc
{
  "version": 4,
  "name": "settings-screen",
  "grid": { "w": 80, "h": 24 },
  "fps": 12,
  "loop": "once",
  "frames": [
    { "ms": 500, "name": "empty" },
    { "ms": 500 }
  ],
  "layers": [
    { "name": "Background", "visible": true,
      "cels": [ [ /* cells of frame 0 */ ], "hold" ] },
    { "name": "Frames", "visible": true,
      "cels": [ "hold", [ /* cells of frame 1 */ ] ],
      "nodes": [
        { "type": "folder", "id": 10, "name": "Form", "nodes": [
          { "type": "box", "id": 11, "x": 2, "y": 1, "w": 40, "h": 12,
            "style": "rounded" },
          { "type": "widget", "id": 12, "kind": "window",
            "x": 2, "y": 1, "w": 40, "h": 12,
            "props": { "label": "Settings", "border": "rounded" },
            "nodes": [
              { "type": "widget", "id": 13, "kind": "button",
                "x": 4, "y": 3, "w": 8, "h": 1,
                "props": { "label": "OK", "style": "bracket" },
                "roles": {},
                "anim": { "focused": {
                  "keys": [ { "frame": 0, "value": false },
                            { "frame": 1, "value": true } ] } } }
            ] }
        ] }
      ] },
    { "name": "Text", "visible": true, "cels": [ [ /* cells */ ], "hold" ] }
  ],
  "preview": { "dark": true },
  "paletteTab": "basic",
  "activeLayer": 1
}
```

Field rules:

- `version` is `4` when written; `1`–`3` load. A v1 file's integer colour
  slots convert to exact theme names. v1/v2 widgets migrate to live objects
  first: the historic bake is compared cell-by-cell against every layer, the
  best-matching layer is chosen (lowest index on a tie), only cells that still
  equal the bake are removed (hand edits stay as paint) and the matched art's
  colours become `props.fg`/`bg`. v1–v3 then take the v3 path: flat
  `layers[].cells` become `cels[0]`, the `widgets` list becomes widget nodes on
  the same layers in the same z-order, and `frames` is absent so the document
  has one frame. Any other version is a loud error.
- `grid.w`/`grid.h` must be at least 1. `500×200` is an advisory soft cap
  only: larger grids load and clip at render.
- `fps` defaults to 12 (a stored 0 reads as 12); `loop` defaults to `once`
  and rejects unknown spellings; `frames` absent means one frame of
  `1000/fps` ms. A frame whose `ms` is 0 reads as the nominal duration.
- `cels` is one entry per frame: either a cell array or the string `"hold"`.
  Short lists pad with holds; extra entries are truncated; both are reported
  as load warnings, never failures. Any other string is a loud error.
- Cells: `fg` is a theme variable name; `bg` is a theme variable name or
  `null` for transparent. v1 integer slots `0–15` and `bg: -1` are
  legacy-on-read only. Hex colours are rejected (theme colours resolve live,
  so a frozen value has no faithful match). Invalid colours and
  multi-character cells are loud errors.
- Cell order within a cel is insignificant except that duplicate `(x, y)` and
  overlapping wide anchors resolve last-wins in file order. Transparent and
  zero-width entries are dropped on load (they compose as absent).
- `nodes` is optional per layer/object. Ids are unique across the whole
  document and must be >= 1; nesting is parentage, so a parent always precedes
  its descendants. Box/oval/widget bodies need `x,y,w,h` (at least 1x1);
  lines need `a`,`b`; widgets need `kind`. `style` names a shape glyph set
  (`light` default); `route` is `auto` (default), `horizontal` or `vertical`
  (the v4 spellings `orthogonal`/`straight` load as `auto`).
- A line end is `{x, y}` (free) or `{attach: id, side: "t"|"r"|"b"|"l",
  offset: n}` (attached to that object's side, `n` cells from the side's
  start). On load an attachment must name an existing object with a rect
  that is neither the line itself nor one of its descendants; a broken
  attachment is a loud error.
- Widget nodes: `props` are validated and defaulted against the kind's field
  schema on load (missing → default, wrong type → default, ints clamp); list
  fields are JSON arrays of strings/ints or of records (objects). `roles` maps
  role names to theme names. `style_set` names a widget style (absent =
  `omarchy`); it is unrelated to the kind's `style` prop. `anim` maps a
  property to `{keys, interp}`; keys sort by frame on load. `cels` on a node
  is its interior canvas, same grammar as a layer's (one entry per frame, a
  cell array or `"hold"`), holding coordinates local to the interior (§6.1).
  Only box, oval, `window`, `dialog`, `tabs`, `group` and `custom:*` bodies
  draw one; on another body the cel is kept but never rendered.
- `styles` is an optional map of full style definitions for the non-built-in
  styles the document uses; embedded copies are document truth and take
  precedence over the user library. `preview` and `paletteTab` are optional
  hints. `activeLayer` is optional (absent means the top layer; out-of-range
  clamps to the top; saves always write it).
- Unknown top-level keys are ignored for forward compatibility.
- Out-of-grid and negative coordinates are preserved on load; the viewport
  clips at render. Nothing is clamped into the grid.
- Writes are canonical: schema field order, cells sorted by `(y, x)`, one cel
  per frame, objects nested under their parent.

`omaframe-export --convert` loads any readable version and writes v4.

File ops are explicit save anywhere (menu Save / Save As); there is
no autosave. The `.oframe` extension is enforced before reading.

## 9. Export

The canvas is infinite: the export frame is `Document.grid` expanded to the
content bounds (stored cells plus rendered node art), never shrunk below it.
Every exporter takes the frame index it reads:

- `.txt` (`export_txt(doc, frame)`): for each row in the frame, compose each
  column (`None` → space), emit nothing for a wide char's continuation guard,
  trim trailing spaces, and drop fully empty trailing rows. No ANSI.
- `.md` (`export_md(doc, frame)`): `# name` plus a fenced `text` block of the
  same text.
- `.ansi` (`export_ansi(doc, frame, theme)`,
  `export_ansi_in_rect(doc, frame, rect, theme)`): the same text with SGR
  escapes. Theme variables concretize to `38;2`/`48;2` against the selected
  theme (defaults, live, or `--theme PATH`). Clipboards prefer `wl-copy` and
  fall back to OSC52.
- `export_selection(doc, frame, rect)` uses the same row rules and does not
  clip to the grid.
- `export_cells(cells, rect)` writes exactly `cells`, with every other
  position in `rect` a space; Edit ▸ Export to clipboard uses it so a
  selection never picks up unselected content inside its bbox.
- `content_bounds(doc, frame)` and `export_frame(doc, frame)` walk the same
  frame.

Edit ▸ Export to clipboard exports the whole canvas at the playhead when
nothing is selected. With a selection it exports exactly the selection: the
canvas's own cells for a cell selection, the selected objects' rendered art
(interiors and children included) for an object selection, laid out in their
bbox with the gaps blank — the same cells `Copy` puts on the clipboard.

The CLI exports frame 0 by default; `--frame N` (0-based, matching the file
format) picks another and is an error at or past the frame count. The app's
canvas, Edit ▸ Export to clipboard and the clipboard read `App.frame` (the
playhead). Onion skinning (the persisted `onion_skin` / `onion_frames`
options) is view-only: it never changes an export, a copy, a flatten or a
pick. Playback only moves the playhead.

`EXPORT_MAX_CELLS` bounds one export walk. The CLI checks it up front and
fails loudly; the in-app exporters clamp. Per-frame exports check every
frame they walk.

### 9.1 Animation exports (`src/model/anim_export.rs`)

Both animation formats share one payload per frame: `\x1b[H\x1b[J` (cursor
home, clear to end) followed by [`export_ansi_in_rect`] of that frame, with
`\n` turned into `\r\n`. They render in `union_rect(doc, selection)`: the
union of every frame's [`export_frame`] (or the selection), so the canvas
never resizes mid-playback. Theme resolution is the ansi one. A frame's
duration is its `ms`, or `1000/fps` when `ms` is 0. `frame_sequence` gives
one pass: `once` and `loop` are forward only (players loop a cast), and
`pingpong` adds the interior frames in reverse (the end frames are not
repeated at the turn).

- `.cast` (`cast(doc, rect, theme, timestamp)`): asciicast v2. The header
  line is `{"version":2,"width":W,"height":H,"timestamp":<unix>,
  "title":<name>,"env":{"TERM":"xterm-256color"}}`, then `[t, "o", data]`
  event lines where `t` is the cumulative start time in seconds. The first
  event's data begins with `\x1b[?25l`; a final event at the total duration
  carries `\x1b[?25h`.
- `.sh` (`ansi_play(doc, rect, theme)`): `#!/bin/sh` with one `printf '%b'`
  function per frame, `_omaframe_sleep <seconds> <whole>` (fractional `sleep`
  with a whole-second fallback), alternate screen on entry and a trap that
  resets SGR, shows the cursor and leaves the alternate screen on exit, INT,
  HUP and TERM. `once` runs the pass straight through, `loop`/`pingpong` wrap
  it in `while :; do … done`. The CLI sets the executable bit on `--to`.

`--frames DIR` writes `f000.txt` / `f000.ansi` … (zero-padded to the frame
count's width, min 3), creating `DIR` and refusing a non-empty one without
`--force`. `--copy` is single-payload only, so it does not combine with
`--frames`, `cast` or `ansi-play`.

Snapshot tests: `testdata/*.oframe → expected/*.txt` golden files.
`export_txt(&Document) -> String` is pure of TUI state, so tests never boot
Ratatui.
