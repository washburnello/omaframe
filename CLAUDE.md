# omaframe

Native terminal TUI app for sketching TUI wireframes — with real terminal
characters, real ANSI colors, and real terminal constraints (fixed cell grid,
monospace, Nerd Font glyphs). Omarchy-first. Mouse-friendly. No vim bindings.

> Fork of [lewish/asciiflow](https://github.com/lewish/asciiflow),
> reimagined from a web app as a native terminal wireframing tool.
> See [`plan.md`](./plan.md) for the full vision, architecture, and phased
> build plan. `plan.md` is the source of truth for scope and phases.

## Stack

- **Language:** Rust (edition 2021, MSRV 1.88 — see `Cargo.toml`)
- **TUI:** Ratatui 0.30 + crossterm 0.29 (mouse drag/scroll, keys, resize;
  no vim bindings, command palette on `Ctrl-K`)
- **Files:** `.oframe` JSON wireframes (schema:
  `skills/omaframe/schema.json`); text export via `omaframe-export`
- **Legacy web only:** TypeScript + Bazel 8 (via Bazelisk) + Electron —
  see "Legacy `client/`" below

## Build & Dev (primary: Cargo)

```bash
cargo test                          # Rust unit + snapshot tests (lib + bins)
cargo clippy --all-targets -- -D warnings   # must stay clean
cargo build                         # debug build
cargo run --bin omaframe            # TUI (needs a TTY)
cargo run --bin omaframe-export -- --open testdata/demo.oframe --export txt
```

Bazel targets below are **legacy web only** (`bazel test //client:all` etc.).

## Project Structure

```
src/                   # Rust TUI (primary code)
  main.rs              # `omaframe` binary: TUI event loop + Ratatui rendering
  bin/omaframe.rs      # `omaframe-export` binary: headless --export/--import CLI
  lib.rs               # library root (re-exports modules for tests)
  model.rs             # document model: grid + sparse layers + undo + export
  app.rs               # app state, tools, gestures, file dialogs
  ui.rs                # layout + rendering (toolbar, canvas, palette, dialogs)
  draw.rs              # rasterization: boxes, lines, ellipses, snap/junction
  widgets.rs           # parametric widget stamps (bake to cells)
  chars.rs             # palette character sets
  theme.rs             # Omarchy colors.toml theme provider
  clipboard.rs         # wl-copy + OSC52 clipboard
testdata/              # `*.oframe` fixtures + `expected/*.txt` golden snapshots
assets/                # glyphs.txt (palette data), nerd.txt, widgets.toml
skills/omaframe/       # agent skill: SKILL.md + schema.json for .oframe files
docs/                  # model-api.md, tools-spec.md, palette-spec.md, decisions.md
client/                # LEGACY asciiflow web app (Bazel; untouched by rewrite)
```

`.oframe` files live anywhere on disk (explicit Save/Save As, no autosave);
`testdata/` holds the fixtures. New files default to an 80×24 grid with
`Background`/`Frames`/`Text` layers; `testdata/demo.oframe` is an older
two-layer (`wireframe`/`labels`) fixture kept for the golden export test.

## Architecture

- **State:** `App` (`src/app.rs`) owns the `Document`, scratch layer,
  selection, undo `History`, and dialogs. Tools rebuild a scratch preview
  on every `move()` and commit at most one undo entry per gesture.
- **Model:** sparse layers (`HashMap<(x,y), Cell>`, top-wins compose),
  diff-stack undo (cap 50), `Cell{ch,fg,bg}` with ANSI slots / theme
  variables / frozen RGB. Details: `docs/model-api.md`; known spec deltas
  are listed in the `DIVERGENCES` header of `src/model.rs`.
- **Rendering:** Ratatui `Buffer`, one cell per grid position; canvas cells
  resolve wireframe colors, chrome follows the live Omarchy theme.
- **Persistence:** explicit-save `.oframe` JSON only (no autosave, no
  localStorage, no share URLs).
- **Agents:** `skills/omaframe/SKILL.md` reads/writes the same schema —
  no parallel format.

## Conventions

- Rust with clippy-clean code (`cargo clippy --all-targets -- -D warnings`)
- Every fix gets a unit/regression test where feasible
- Snapshot tests: `testdata/*.oframe → expected/*.txt` golden files
- File-disjoint workstreams (see `todo.md`): don't edit another WS's files
- Workflow per workstream: **Assess > Fix > Test > Repeat**

## Docs map

- `plan.md` — vision, architecture, UX, phased build (source of truth)
- `todo.md` — per-workstream fix checklists + ownership
- `docs/model-api.md` — model API proposal + conformance notes vs `model.rs`
- `docs/tools-spec.md` — all 9 tools (ported behavior + NEW algorithms)
- `docs/palette-spec.md` — palette tabs/pots/test-page spec
- `docs/decisions.md` — manager decisions resolving spec open questions
- `skills/omaframe/SKILL.md` — agent guide to reading/patching `.oframe`

## Legacy `client/` (web app — untouched, Bazel only)

`client/` is the original asciiflow React/TypeScript app, kept for reference.
The Rust rewrite does not use it, and TUI work must not modify it.

```bash
bazel build client:bundle      # Legacy production build (esbuild)
bazel build client:site         # Legacy full site with static assets
bazel test //common:all         # Legacy common tests only
bazel test //client:all         # Legacy client tests only
bazel test //e2e:all            # Legacy Playwright e2e tests
```

Requires Node 22.x (managed by Bazel toolchain) and Bazel 8.x (via Bazelisk).

### Legacy layout (reference only)

```
client/                # Legacy frontend app (Zustand, React, HTML5 canvas)
common/                # Legacy shared utilities
testing/               # Legacy test infrastructure (localStorage/window shim)
bazel/                 # Bazel build infrastructure
e2e/                   # Legacy Playwright e2e tests
electron/              # Legacy Electron desktop wrapper
site/                  # Legacy static site assets
```

## Issue Priority List (WEB-ONLY archive)

The table below is the **legacy web app's** triage (asciiflow.com, July 2026).
It tracks TypeScript/`client/` issues and does **not** apply to the Rust TUI.
TUI work is tracked in `todo.md` + `plan.md` instead.

Re-triaged July 13, 2026 after the v1.1.0 production release and the merge of PR #368. See GitHub issues for full details.

### Recently shipped and closed in v1.1.0

These were previously labelled `fixed-in-staging`. The fixes are in tag `v1.1.0`, are live on asciiflow.com, and the issues have been closed or had the stale label removed.

| Issue | Summary |
|-------|---------|
| #28 | Pan/zoom UX, scroll pans and Cmd/Ctrl+scroll zooms |
| #129 | Two-finger swipe panning |
| #187 | Line breaks in paste and export normalization |
| #189 | Ctrl/Cmd+Z browser undo prevention |
| #193 | Backspace in text mode moves and clears correctly |
| #195 | Space-to-pan in text mode conflict |
| #246 | Visible gridlines toggle in view panel |
| #258 | Blurry canvas on HiDPI/Retina displays |
| #297 | Space and Delete in text mode |
| #307 | Delete works for the first scene |
| #321 | Side-scroll wheel behaviour |
| #332 | Undo while typing no longer reverts previous drawing action |
| #338 | Copy/paste on macOS Safari/Firefox via native clipboard events |

### Merged to main, pending next production release

| Issue / PR | Summary |
|------------|---------|
| #368 | Entity-aware select/move tool and smarter snapping. Boxes move from their interior, attached lines reflow, line tips reshape, words move, rubber-band selections keep connected lines tidier. |
| #58 | Partially addressed by #368, but still open because a full object model for arbitrary element manipulation is broader than the current select-tool work. |

### Open bugs

| Issue | Summary |
|-------|---------|
| #202 | Firefox Quick Find still reported for apostrophe/slash after the original v1.1.0 fix, needs fresh repro on current production |
| #211 | Spaces broken during export |
| #85 | CJK character support, fullwidth characters and IME input |

### Feature Requests, High Priority

| Issue | Summary |
|-------|---------|
| #241 | Customisable line/border/corner styles, including Unicode variants, rounded corners, ASCII mode, dashed lines |
| #361 | Different characters for boxes and lines, likely folds into #241 |
| #43 | Diagonal lines |
| #54 | Export selected area only |
| #346 | PWA support for offline/installable use, likely replaces Electron |

### Feature Requests, Moderate Priority

| Issue | Summary |
|-------|---------|
| #162 | Vertical/horizontal flip and 90-degree rotation |
| #76 | Auto-centre text within boxes |
| #324 | Remember cursor position across select/text tool switches |
| #240 | Text tool insert mode in addition to overwrite |
| #303 | Ctrl+arrow for word navigation in text mode |
| #337 | Distinguishing crossing arrows, for example ╫ or similar |
| #259 | Table generator with specified rows/columns |
| #200 | Drag/move with arrow keys |
| #197 | Set exact size for lines/boxes |

### Feature Requests, Lower Priority / Longer Term

| Issue | Summary |
|-------|---------|
| #44 | Configurable or limited drawing area |
| #229 | Circle/ellipse support |
| #134 | Trapezoid/mux shapes |
| #336 | Colour support |
| #273 | Pixel-perfect freeform lines |
| #219 | Copy/paste characters in freeform mode |

### Non-action / community

| Issue | Summary |
|-------|---------|
| #369 | Thank-you issue. Needs a friendly reply and can probably be closed afterwards. |
