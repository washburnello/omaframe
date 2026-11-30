# omaframe — Plan

> Fork of [lewish/asciiflow](https://github.com/lewish/asciiflow) reimagined as the best
> wireframing app for building TUI applications. Omarchy-first. Mouse-friendly.
> No vim bindings. Clean, simple, intuitive.

## Vision

**omaframe** is a native terminal application for sketching TUI wireframes with
real terminal characters, real ANSI colors, and real terminal constraints
(fixed cell grid, monospace, Nerd Font glyphs).

Design principles:

1. **What you draw is what the terminal renders.** 1 cell = 1 character. No
   pixel canvas, no fake zoom, no proportional fonts on the canvas.
2. **Omarchy-first, canvas-exempt.** The app chrome follows the live Omarchy
   theme (`colors.toml`). The canvas shows *your wireframe's own* ANSI-16
   colors, plus a light/dark preview toggle so you can check contrast.
3. **Paint-program mental model, not CAD.** Foreground pot + background pot,
   pencil, eyedropper, big scrolling Palette — borrowed from Playscii, not
   from Figma.
4. **Mouse-first.** Click, drag, handles, scroll. Keyboard is shortcuts +
   command palette (`Ctrl-K`), never modal vim bindings.
5. **Agent-native.** Every wireframe is a `.oframe` file an agent can
   read, diff, generate, and modify, plus one-shot text export for pasting
   into a chat window.

## Who it is for

- People designing terminal UIs — settings screens, dashboards, dialogs,
  forms — who want to see the layout in real terminal cells before writing
  application code.
- Anyone sketching a TUI in a text editor today, who wants a mouse, a
  palette and layers instead of counting columns by hand.
- Agents and scripts: a wireframe is plain JSON on disk and plain text on
  export, so generating or patching one is a file edit.

## Mental model

- **A wireframe is a document, not a service.** It is a `.oframe` file
  anywhere on disk; saving is explicit and nothing is uploaded.
- **The cell is the unit.** Everything lives on a character grid: drawing,
  selecting, moving and exporting all speak in cells.
- **Layers are a stack, not modes.** Paint goes to one active layer; the
  screen shows the stack composed top-wins, and transparency is simply the
  absence of a cell.
- **Chrome and canvas are separate colour systems.** Chrome follows the live
  Omarchy theme; canvas cells keep the wireframe's own colours.
- **The canvas is infinite.** Scrolling and panning are unbounded; the
  document's grid is a starting frame and export minimum, not a fence.
- **Text is for agents too.** `.txt` export is the paste-into-a-chat form;
  the JSON file is the round-trip form.

## Non-goals

- No Electron, no Tauri webview, no browser build as a primary target.
- No grid snapping — the character cell *is* the grid.
- No truecolor/RGB canvas in v1. ANSI-16 only (`color0`–`color15` from the
  active Omarchy theme). RGB is an explicitly deferred post-v1 item.
- No multi-user collaboration (PabloDraw-style). Local-first single user.
- No animation/onion-skinning (Playscii-style). Static wireframes only.

## Risks

| Risk | Mitigation |
|---|---|
| Wide-char/Nerd drift across terminals | `unicode-width` throughout, a curated glyph set, and consistent cell measurement. |
| Mouse in tmux/SSH | crossterm mouse events plus full keyboard paths for every action; OSC52 clipboard fallback. |
| Theme churn (Omarchy renames keys) | Tolerant TOML parse with defaults; never crash on a missing key. |
| Scope creep (RGB, animation, collaboration) | Explicit non-goals; deferrals stay out of the tool set. |
| Infinite canvas versus export expectations | Export expands to content bounds and never shrinks below the file grid. |
