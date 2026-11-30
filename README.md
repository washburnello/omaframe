# omaframe

**omaframe** is a native terminal TUI app for sketching TUI wireframes —
with real terminal characters, real ANSI colors, and real terminal
constraints (fixed cell grid, monospace, Nerd Font glyphs).

Omarchy-first. Mouse-friendly. No vim bindings. Clean, simple, intuitive.

> Fork of [lewish/asciiflow](https://github.com/lewish/asciiflow),
> reimagined from a web app as a native terminal wireframing tool.
> See [`AGENTS.md`](./AGENTS.md) for the stack, build and project map.

## Vision

What you draw is what the terminal renders: 1 cell = 1 character. No pixel
canvas, no fake zoom, no proportional fonts on the canvas.

- **Omarchy-first, canvas-exempt.** App chrome follows the live Omarchy
  theme; the canvas shows your wireframe's own ANSI-16 colors, with a
  light/dark preview toggle to check contrast.
- **Paint-program mental model, not CAD.** Foreground pot + background pot,
  pencil, eyedropper, big scrolling palette.
- **Mouse-first.** Click, drag, handles, scroll. Keyboard is shortcuts plus
  a command palette (`Ctrl-K`) — never modal vim bindings.
- **Agent-native.** Every wireframe is a `.oframe` file an agent can
  read, diff, generate, and modify, plus one-shot text export for pasting
  into a chat window.

## Status

The native TUI ships today: pencil, erase, box, line/arrow, color, fill,
dropper, text and select/move tools plus pan; a palette with Basic, Blocks,
Symbols and Glyphs tabs; live Omarchy theme colours; layers; parametric
widget stamps; explicit `.oframe` open/save with unsaved-work guards; and
text, Markdown and ANSI export with clipboard support.

```bash
cargo build                         # debug build
cargo run --bin omaframe            # TUI (needs a TTY)
cargo run --bin omaframe-export -- --open testdata/demo.oframe --export txt
cargo test
cargo clippy --all-targets -- -D warnings
```

`omaframe-export` is the headless CLI: `--export {txt|md|ansi}`, `--to OUT`,
`--selection x,y,w,h`, `--copy`, and `--theme {default|live|PATH}` /
`--no-theme`.

## Repo layout

- `AGENTS.md` — stack, build commands, architecture and the docs map.
- `assets/` — glyph data (`glyphs.txt`, `nerd.txt`) and `widgets.toml`.
- `docs/` — UI contract (`design-dock.md`, `keyboard.md`), model and tools
  notes, and current decisions.
- `client/` — legacy asciiflow web app (Bazel). Not used by the TUI.

## License

MIT. Upstream license retained as-is — copyright © 2021 Lewis Hemens
(see [`LICENSE`](./LICENSE)). Attribution to the original project:
[lewish/asciiflow](https://github.com/lewish/asciiflow).
