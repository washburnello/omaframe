# Omarchy theme color variables

Source: union of `colors.toml` across all 22 themes in the local Omarchy
collection (`~/omarchy/themes/*/colors.toml`). Every theme defines the
same core variables; a few carry rare extras.

## Core roles (22/22 themes)

| Variable | Intended use |
|---|---|
| `mode` | `"dark"` or `"light"` — tells apps which variant this is |
| `background` | Primary app/window surface |
| `foreground` | Primary text on `background` |
| `accent` | The theme's signature color — active states, selected items, links, focused controls, highlights |
| `selection` | Selected-text / selected-row background |
| `muted` | De-emphasized chrome — dim text, borders, inactive elements, placeholders |

## Surface ramp (22/22)

| Variable | Intended use |
|---|---|
| `lighter_background` | Raised surfaces — panels, sidebars, hover states, inputs |
| `dark_background` | Recessed/sunken areas — terminal body, code blocks, inset wells |
| `darker_background` | Deepest layer — behind everything, window gaps, fullscreen backdrops |

## Text ramp (22/22)

| Variable | Intended use |
|---|---|
| `bright_foreground` | Emphasized text — headings, bold, maximum-contrast text on dark surfaces |
| `light_foreground` | Secondary text on light surfaces / light-canvas backgrounds |
| `dark_foreground` | Faint text — captions, metadata, disabled labels |

## ANSI hues (22/22, except `brown`/`orange` at 19/22)

`red yellow green cyan blue magenta` + `orange brown` — the standard
terminal palette: syntax highlighting, diffs (red/green), warnings
(yellow), errors (red), success (green), info (blue). `orange`/`brown`
are optional warm extras with no ANSI slot; the 3 themes that skip them
just don't offer those tones.

## Bright variants (22/22)

`bright_red bright_yellow bright_green bright_cyan bright_blue bright_magenta bright_foreground`
— high-intensity versions for bold/bright terminal text, intense
highlights, and anything that must pop against a dark background.

## Rare extras (only 2–3 themes)

| Variable | Use |
|---|---|
| `hyprland_active_border` / `hyprland_inactive_border` | Window border colors for the compositor |
| `active_border_color` / `active_tab_background` | Per-app overrides (browser tabs, focused borders) |

## Mental model

Three ramps (surfaces, text, hues) plus three roles (`accent`,
`selection`, `muted`) plus `mode`. When authoring a theme, nail
`background` / `foreground` / `accent` first — everything else is
gradation around them.
