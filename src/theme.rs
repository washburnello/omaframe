//! Theme provider: Omarchy `colors.toml` → Ratatui styles.
//!
//! The live theme file is read on start and on every watcher tick; canvas
//! cells store theme variable names and resolve them against it, so a theme
//! switch re-tints hues without remapping structure. Parsing is hand-rolled
//! and tolerant: unknown or malformed keys keep their defaults rather than
//! failing the load.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use ratatui::style::{Color, Style};

use crate::model::PaintColor;

/// App-chrome theme plus the 16 named-slot colours.
///
/// `bg/fg/accent/dim/highlight` paint chrome; `ansi[0..16]` is filled from the
/// `SLOT_FOR_NAME` roles so a theme variable like `"red"` resolves even when
/// `colors.toml` names roles instead of numbering slots. All colors are opaque
/// [`Color::Rgb`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Theme {
    /// Omarchy `background` (app bg, dark preview canvas bg).
    pub bg: Color,
    /// Omarchy `foreground` (app text, light preview canvas bg).
    pub fg: Color,
    /// Omarchy `accent` (active/selected).
    pub accent: Color,
    /// Omarchy `muted` (dim/borders).
    pub dim: Color,
    /// Omarchy `selection` (highlight).
    pub highlight: Color,
    /// Omarchy `color0–15` (fallbacks for the named slots).
    pub ansi: [Color; 16],
    /// RGB snapshots of the extended role keys, keyed by lowercase TOML name
    /// (`"dark_background"`, `"bright_red"`, …). Missing keys are absent;
    /// [`color_groups`] and [`resolve`] fall back to the role fields.
    pub snapshots: HashMap<String, Color>,
}

/// Built-in dark fallback (non-Omarchy machines, tests). Catppuccin Mocha
/// values, deliberately generic; live systems override them via [`load`].
pub fn defaults() -> Theme {
    Theme {
        bg: Color::Rgb(0x1e, 0x1e, 0x2e),
        fg: Color::Rgb(0xcd, 0xd6, 0xf4),
        accent: Color::Rgb(0x89, 0xb4, 0xfa),
        dim: Color::Rgb(0x58, 0x5b, 0x70),
        highlight: Color::Rgb(0x45, 0x47, 0x5a),
        ansi: [
            Color::Rgb(0x45, 0x47, 0x5a), // 0  Surface1
            Color::Rgb(0xf3, 0x8b, 0xa8), // 1  Red
            Color::Rgb(0xa6, 0xe3, 0xa1), // 2  Green
            Color::Rgb(0xf9, 0xe2, 0xaf), // 3  Yellow
            Color::Rgb(0x89, 0xb4, 0xfa), // 4  Blue
            Color::Rgb(0xcb, 0xa6, 0xf7), // 5  Mauve
            Color::Rgb(0x94, 0xe2, 0xd5), // 6  Teal
            Color::Rgb(0xba, 0xc2, 0xde), // 7  Subtext1
            Color::Rgb(0x58, 0x5b, 0x70), // 8  Surface2
            Color::Rgb(0xeb, 0xa0, 0xac), // 9  Maroon
            Color::Rgb(0xfa, 0xb3, 0x87), // 10 Peach
            Color::Rgb(0xf5, 0xe0, 0xdc), // 11 Rosewater
            Color::Rgb(0x74, 0xc7, 0xec), // 12 Sapphire
            Color::Rgb(0xf5, 0xc2, 0xe7), // 13 Pink
            Color::Rgb(0x89, 0xdc, 0xeb), // 14 Sky
            Color::Rgb(0xcd, 0xd6, 0xf4), // 15 Text (= fg)
        ],
        snapshots: HashMap::new(),
    }
}

/// Parse `#rrggbb` / `#rgb` (with or without `#`, any case). Anything else
/// yields `None` so callers keep their default.
fn parse_hex_color(s: &str) -> Option<Color> {
    let t = s.trim().trim_matches(',').trim();
    let hex = t.strip_prefix('#').unwrap_or(t);
    match hex.len() {
        3 => {
            let mut v = [0u8; 3];
            for (i, ch) in hex.chars().enumerate() {
                let d = ch.to_digit(16)? as u8;
                v[i] = d * 17; // expand single nibble: 0xA -> 0xAA
            }
            Some(Color::Rgb(v[0], v[1], v[2]))
        }
        6 => {
            // Byte-aligned ASCII hex, so byte slicing is safe.
            let r = u8::from_str_radix(hex.get(0..2)?, 16).ok()?;
            let g = u8::from_str_radix(hex.get(2..4)?, 16).ok()?;
            let b = u8::from_str_radix(hex.get(4..6)?, 16).ok()?;
            Some(Color::Rgb(r, g, b))
        }
        _ => None,
    }
}

/// Minimal TOML-subset parse: collects simple `key = "value"` lines.
///
/// Tolerant by design: skips blanks, `#` comments, `[sections]`, lines
/// without `=`, unterminated quotes, and bare values it cannot use. Keys are
/// lowercased; last occurrence wins. Never panics.
fn parse_toml_kv(text: &str) -> HashMap<String, String> {
    let mut map = HashMap::new();
    for raw in text.lines() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') || line.starts_with('[') {
            continue;
        }
        let Some(eq) = line.find('=') else {
            continue;
        };
        let key_part = line.get(..eq).unwrap_or("").trim();
        let key = key_part
            .trim_matches('"')
            .trim_matches('\'')
            .trim()
            .to_ascii_lowercase();
        if key.is_empty() {
            continue;
        }
        let val_raw = line.get(eq + 1..).unwrap_or("").trim();
        if val_raw.is_empty() {
            continue;
        }
        let parsed: Option<String> = match val_raw.chars().next() {
            Some(quote @ ('"' | '\'')) => {
                let rest = val_raw.get(1..).unwrap_or("");
                match rest.find(quote).and_then(|end| rest.get(..end)) {
                    Some(value) => Some(value.to_string()),
                    None => continue,
                }
            }
            _ => {
                // Bare value (`true`, `42`, unquoted hex): take the first
                // whitespace/comma-separated token and cut a trailing
                // `#comment`, unless the token itself is a `#hex` color.
                let token = val_raw.split_whitespace().next().unwrap_or("");
                let token = token.trim_end_matches(',').trim();
                if token.is_empty() {
                    continue;
                }
                let value = if token.starts_with('#') {
                    token
                } else if let Some(hash) = token.find('#') {
                    token.get(..hash).unwrap_or("").trim_end_matches(',').trim()
                } else {
                    token.trim_matches('"').trim_matches('\'').trim()
                };
                if value.is_empty() {
                    continue;
                }
                Some(value.to_string())
            }
        };
        if let Some(v) = parsed {
            map.insert(key, v);
        }
    }
    map
}

/// Overlay parsed keys onto a theme; missing or malformed keys keep their
/// current values.
fn apply_kv(theme: &mut Theme, kv: &HashMap<String, String>) {
    let get = |k: &str| kv.get(k).and_then(|v| parse_hex_color(v));
    if let Some(c) = get("background") {
        theme.bg = c;
    }
    if let Some(c) = get("foreground") {
        theme.fg = c;
    }
    if let Some(c) = get("accent") {
        theme.accent = c;
    }
    if let Some(c) = get("muted") {
        theme.dim = c;
    }
    if let Some(c) = get("selection") {
        theme.highlight = c;
    }
    // Omarchy themes name their palette roles instead of using color0–15: a
    // well-formed `colorN` wins, the named role fills the slot otherwise.
    for (name, slot) in SLOT_FOR_NAME {
        let slot = slot as usize;
        if let Some(c) = get(&format!("color{slot}")) {
            theme.ansi[slot] = c;
        } else if let Some(c) = get(name) {
            theme.ansi[slot] = c;
        }
    }
}

/// Theme variable → named slot (the inverse of the named fallback in
/// [`apply_kv`]). Names without a slot (`orange`, `brown`, …) resolve purely
/// through snapshots, else the foreground.
///
/// Must pair every `ansi` slot with the role that fills it: `apply_kv` uses
/// this table as its only fill path. Slot 0 tracks `muted` and slot 7 tracks
/// `foreground`, so re-tinting those roles re-tints the wireframe slots.
/// Also the exact mapping the loader uses for legacy v1 integer colours.
const SLOT_FOR_NAME: [(&str, u8); 16] = [
    ("muted", 0),
    ("red", 1),
    ("green", 2),
    ("yellow", 3),
    ("blue", 4),
    ("magenta", 5),
    ("cyan", 6),
    ("foreground", 7),
    ("dark_foreground", 8),
    ("bright_red", 9),
    ("bright_green", 10),
    ("bright_yellow", 11),
    ("bright_blue", 12),
    ("bright_magenta", 13),
    ("bright_cyan", 14),
    ("bright_foreground", 15),
];

/// Slot for a theme variable name, if it has one.
pub fn slot_for_name(name: &str) -> Option<u8> {
    SLOT_FOR_NAME
        .iter()
        .find(|(n, _)| *n == name)
        .map(|(_, s)| *s)
}

/// Theme variable name for a slot (`0..=15`), if any. This is the exact
/// slot↔name table the legacy loader converts integer colours with.
pub fn name_for_slot(slot: u8) -> Option<&'static str> {
    SLOT_FOR_NAME
        .iter()
        .find(|(_, s)| *s == slot)
        .map(|(n, _)| *n)
}

/// Build a theme from a `colors.toml` string over the built-in defaults.
pub fn from_toml_str(s: &str) -> Theme {
    let mut theme = defaults();
    let kv = parse_toml_kv(s);
    apply_kv(&mut theme, &kv);
    theme.snapshots = capture_snapshots(&kv);
    theme
}

/// Resolve the active `colors.toml` path, if any (`None` when `$HOME` is
/// unset or no theme is found).
pub fn resolved_path() -> Option<PathBuf> {
    let home = std::env::var("HOME").ok()?;
    find_theme_path(Path::new(&home))
}

fn colors_in(dir: &Path) -> Option<PathBuf> {
    let cand = dir.join("colors.toml");
    cand.is_file().then_some(cand)
}

fn theme_named(base: &Path, name: &str) -> Option<PathBuf> {
    colors_in(&base.join("themes").join(name))
}

/// Theme name stored in a pointer file: the first line, when it is not a
/// `key = value` line.
fn pointer_name(path: &Path) -> Option<String> {
    let content = std::fs::read_to_string(path).ok()?;
    let first = content.lines().next().unwrap_or("").trim();
    let name = first.trim_matches('"').trim_matches('\'').trim();
    if name.is_empty() || name.contains('=') {
        None
    } else {
        Some(name.to_string())
    }
}

/// Pure core of [`resolved_path`] (testable without touching `$HOME`).
fn find_theme_path(home: &Path) -> Option<PathBuf> {
    // Live state dir first: regenerated on every theme switch, so it tracks
    // the ACTIVE theme rather than the first-sorted file.
    let live = home.join(".local/state/omarchy/current/theme/colors.toml");
    if live.is_file() {
        return Some(live);
    }
    let base = home.join(".config/omarchy");
    let cur = base.join("current/theme");

    if let Ok(meta) = std::fs::symlink_metadata(&cur) {
        if meta.file_type().is_symlink() {
            if let Ok(target) = std::fs::read_link(&cur) {
                let abs = if target.is_absolute() {
                    target
                } else if let Some(parent) = cur.parent() {
                    parent.join(&target)
                } else {
                    base.join(&target)
                };
                if let Some(found) = colors_in(&abs) {
                    return Some(found);
                }
                if abs.is_file() {
                    return Some(abs);
                }
                // Target names a theme that has since moved.
                if let Some(name) = abs.file_name().and_then(|n| n.to_str()) {
                    if let Some(found) = theme_named(&base, name) {
                        return Some(found);
                    }
                }
            }
        }
        // The link may still resolve through the filesystem, and a plain path
        // is inspected directly.
        if let Ok(md) = std::fs::metadata(&cur) {
            if md.is_dir() {
                if let Some(found) = colors_in(&cur) {
                    return Some(found);
                }
            } else if md.is_file() {
                if cur.file_name().and_then(|n| n.to_str()) == Some("colors.toml") {
                    return Some(cur.clone());
                }
                if let Some(found) = pointer_name(&cur).and_then(|n| theme_named(&base, &n)) {
                    return Some(found);
                }
            }
        }
    }

    let mut cands: Vec<PathBuf> = std::fs::read_dir(base.join("themes"))
        .ok()?
        .flatten()
        .filter_map(|entry| {
            let p = entry.path();
            colors_in(&p).or_else(|| {
                (p.is_file()
                    && p.file_name().and_then(|n| n.to_str()) == Some("colors.toml"))
                .then_some(p)
            })
        })
        .collect();
    cands.sort();
    cands.into_iter().next()
}

/// Load the active Omarchy theme (see [`resolved_path`]).
///
/// Tolerant: any IO/parse failure keeps the previous layer of defaults,
/// ending at [`defaults`]. Never panics.
pub fn load() -> Theme {
    let mut theme = defaults();
    if let Some(path) = resolved_path() {
        if let Ok(text) = std::fs::read_to_string(&path) {
            let kv = parse_toml_kv(&text);
            apply_kv(&mut theme, &kv);
            theme.snapshots = capture_snapshots(&kv);
        }
    }
    theme
}

/// Tracks the active theme file across event-loop iterations: a changed
/// resolved path or mtime (theme switch or edit) reports so the app can
/// reload.
pub struct ThemeWatch {
    path: Option<PathBuf>,
    mtime: Option<std::time::SystemTime>,
}

impl ThemeWatch {
    /// Seed from the current state (no spurious reload on first check).
    pub fn new() -> Self {
        let mut w = ThemeWatch {
            path: None,
            mtime: None,
        };
        let _ = w.check();
        w
    }

    /// Poll the filesystem; returns the path when it changed since the last
    /// check.
    pub fn check(&mut self) -> Option<PathBuf> {
        Self::check_path(self, resolved_path())
    }

    /// Testable core: compare and latch a candidate path.
    pub fn check_path(&mut self, path: Option<PathBuf>) -> Option<PathBuf> {
        let mtime = path
            .as_ref()
            .and_then(|p| std::fs::metadata(p).ok())
            .and_then(|m| m.modified().ok());
        if path != self.path || mtime != self.mtime {
            self.path = path.clone();
            self.mtime = mtime;
            path
        } else {
            None
        }
    }
}

impl Default for ThemeWatch {
    fn default() -> Self {
        ThemeWatch::new()
    }
}

/// Human theme name for status messages: the theme directory name
/// (`…/themes/gruvbox/colors.toml` → `gruvbox`); the live state dir reports
/// its sibling `theme.name` file; otherwise `"custom"`.
pub fn theme_name(path: &Path) -> String {
    let parent_name = path
        .parent()
        .and_then(|p| p.file_name())
        .and_then(|n| n.to_str())
        .unwrap_or("");
    if parent_name == "theme" {
        if let Some(current) = path.parent().and_then(|p| p.parent()) {
            if let Ok(name) = std::fs::read_to_string(current.join("theme.name")) {
                let name = name.trim();
                if !name.is_empty() {
                    return name.to_string();
                }
            }
        }
    } else if !parent_name.is_empty() {
        return parent_name.to_string();
    }
    "custom".to_string()
}

/// Ratatui style for a canvas cell.
///
/// `bg == None` means transparent: the preview surface (theme bg, or the
/// light-mode stand-in from [`preview_light_bg`]) shows through.
///
/// Contrast note: the light-preview background is a *foreground* role, so
/// cells painted in `foreground`/slot 7 or slot 15 are inherently low-contrast
/// there. Paint an explicit background when legibility matters.
pub fn cell_style(
    fg: &PaintColor,
    bg: Option<&PaintColor>,
    theme: &Theme,
    preview_dark: bool,
) -> Style {
    let preview_bg = if preview_dark {
        theme.bg
    } else {
        preview_light_bg(theme)
    };
    let bg_color = bg.map(|c| resolve(c, theme)).unwrap_or(preview_bg);
    Style::default().fg(resolve(fg, theme)).bg(bg_color)
}

/// Background color of the light preview surface: the theme's
/// `light_foreground` snapshot when present, else the plain foreground.
pub fn preview_light_bg(theme: &Theme) -> Color {
    theme
        .snapshots
        .get("light_foreground")
        .copied()
        .unwrap_or(theme.fg)
}

/// Resolve a paint color against the theme: the variable's current value,
/// else its named slot, else the theme foreground.
///
/// Takes the color via `Borrow` so the per-cell render path can pass a
/// reference and skip cloning the heap-allocated `PaintColor::Theme(String)`.
pub fn resolve(p: impl std::borrow::Borrow<PaintColor>, theme: &Theme) -> Color {
    let p: &PaintColor = p.borrow();
    // Re-resolved on every render, so a theme switch re-tints without
    // touching the file.
    let key = p.name().to_ascii_lowercase();
    if let Some(c) = theme.snapshots.get(&key) {
        return *c;
    }
    match slot_for_name(&key) {
        Some(s) => theme.ansi.get(s as usize).copied().unwrap_or(theme.fg),
        None => theme.fg,
    }
}

/// Concrete RGB triple for export: theme variables concretize against the
/// CURRENT theme (export is a snapshot in time). Non-RGB results fall back to
/// white rather than failing the export.
pub fn resolve_rgb(p: &PaintColor, theme: &Theme) -> (u8, u8, u8) {
    match resolve(p, theme) {
        Color::Rgb(r, g, b) => (r, g, b),
        _ => (255, 255, 255),
    }
}

/// One Colors-panel group: live theme-role swatches.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ColorGroup {
    pub name: String,
    pub entries: Vec<ColorEntry>,
}

/// One swatch: display label plus the paint color it applies.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ColorEntry {
    pub label: String,
    pub color: PaintColor,
}

/// One clickable Colors-panel row: a group header, the transparent ("none")
/// background row, or a swatch entry (`group`/`index` address
/// [`color_groups`] output).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ColorRow {
    Header(String),
    Transparent,
    Entry { group: usize, index: usize },
}

/// TOML keys snapshotted for the Colors panel and for theme-variable
/// resolution.
const SNAPSHOT_KEYS: [&str; 25] = [
    "background",
    "dark_background",
    "darker_background",
    "lighter_background",
    "foreground",
    "dark_foreground",
    "light_foreground",
    "bright_foreground",
    "accent",
    "selection",
    "muted",
    "red",
    "orange",
    "yellow",
    "green",
    "cyan",
    "blue",
    "magenta",
    "brown",
    "bright_red",
    "bright_green",
    "bright_yellow",
    "bright_blue",
    "bright_magenta",
    "bright_cyan",
];

/// Collect the parsed RGB snapshots out of a `colors.toml` key map;
/// malformed values are skipped so callers fall back.
fn capture_snapshots(kv: &HashMap<String, String>) -> HashMap<String, Color> {
    let mut out = HashMap::new();
    for key in SNAPSHOT_KEYS {
        if let Some(c) = kv.get(key).and_then(|v| parse_hex_color(v)) {
            out.insert(key.to_string(), c);
        }
    }
    out
}

fn group(name: &str, entries: &[(&str, &str)]) -> ColorGroup {
    ColorGroup {
        name: name.to_string(),
        entries: entries.iter().map(|(label, key)| var(label, key)).collect(),
    }
}

/// Colors-panel groups in display order with their display labels and theme
/// keys. Entries are live theme variables, never frozen values, so swatches
/// and painted cells re-tint on theme switch.
const PANEL: [(&str, &[(&str, &str)]); 5] = [
    (
        "Background",
        &[
            ("background", "background"),
            ("dark background", "dark_background"),
            ("darker background", "darker_background"),
            ("lighter background", "lighter_background"),
        ],
    ),
    (
        "Foreground",
        &[
            ("foreground", "foreground"),
            ("dark foreground", "dark_foreground"),
            ("light foreground", "light_foreground"),
            ("bright foreground", "bright_foreground"),
        ],
    ),
    (
        "Accent",
        &[
            ("accent", "accent"),
            ("selection", "selection"),
            ("muted", "muted"),
        ],
    ),
    (
        "Colors",
        &[
            ("red", "red"),
            ("orange", "orange"),
            ("yellow", "yellow"),
            ("green", "green"),
            ("cyan", "cyan"),
            ("blue", "blue"),
            ("magenta", "magenta"),
            ("brown", "brown"),
        ],
    ),
    (
        "Brights",
        &[
            ("bright red", "bright_red"),
            ("bright green", "bright_green"),
            ("bright yellow", "bright_yellow"),
            ("bright blue", "bright_blue"),
            ("bright magenta", "bright_magenta"),
            ("bright cyan", "bright_cyan"),
        ],
    ),
];

/// Colors-panel groups in display order: Background, Foreground, Accent,
/// Colors, Brights. The group structure is fixed, so no theme is needed.
pub fn color_groups() -> Vec<ColorGroup> {
    PANEL
        .iter()
        .map(|(name, entries)| group(name, entries))
        .collect()
}

/// Every Colors-panel paint name in display order; the fg/bg pots cycle
/// through these.
pub fn paint_names() -> Vec<String> {
    PANEL
        .iter()
        .flat_map(|(_, entries)| entries.iter().map(|(_, key)| (*key).to_string()))
        .collect()
}

/// Label drawn inside a swatch: a 1-based index for the background and
/// foreground ramps, the entry name elsewhere. The Brights header already
/// carries the word, so those entries drop their `bright ` prefix.
pub fn swatch_label(group_name: &str, index: usize, entry: &ColorEntry) -> String {
    match group_name {
        "Background" | "Foreground" => (index + 1).to_string(),
        "Brights" => entry
            .label
            .strip_prefix("bright ")
            .unwrap_or(&entry.label)
            .to_string(),
        _ => entry.label.clone(),
    }
}

/// WCAG relative luminance. A colour that is not RGB has no channels to
/// measure, so ANSI 0–7 count as dark and 8–15 as light.
fn relative_luminance(c: Color) -> f64 {
    let (r, g, b) = match c {
        Color::Rgb(r, g, b) => (r, g, b),
        Color::Indexed(n) => return if n < 8 { 0.0 } else { 1.0 },
        _ => return 0.0,
    };
    let channel = |v: u8| {
        let v = v as f64 / 255.0;
        if v <= 0.03928 {
            v / 12.92
        } else {
            ((v + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * channel(r) + 0.7152 * channel(g) + 0.0722 * channel(b)
}

/// WCAG contrast ratio (1.0–21.0) between two resolved colours.
pub fn contrast_ratio(a: Color, b: Color) -> f64 {
    let (la, lb) = (relative_luminance(a), relative_luminance(b));
    let (hi, lo) = if la >= lb { (la, lb) } else { (lb, la) };
    (hi + 0.05) / (lo + 0.05)
}

/// Ink for a label sitting on `bg`: the theme's `foreground` or
/// `background`, whichever contrasts more, so a swatch stays readable on
/// every theme.
pub fn on_color(bg: Color, theme: &Theme) -> Color {
    if contrast_ratio(theme.bg, bg) > contrast_ratio(theme.fg, bg) {
        theme.bg
    } else {
        theme.fg
    }
}

/// One live-variable palette entry: display `label`, paint `key`.
fn var(label: &str, key: &str) -> ColorEntry {
    ColorEntry {
        label: label.to_string(),
        color: PaintColor::Theme(key.to_string()),
    }
}

/// Clickable Colors-panel rows in display order: each group's header and
/// entries, plus the transparent ("none") background row directly under the
/// Background header.
pub fn color_rows() -> Vec<ColorRow> {
    let mut rows = Vec::new();
    for (gi, g) in color_groups().iter().enumerate() {
        rows.push(ColorRow::Header(g.name.clone()));
        if gi == 0 {
            rows.push(ColorRow::Transparent);
        }
        rows.extend(
            (0..g.entries.len()).map(|index| ColorRow::Entry { group: gi, index }),
        );
    }
    rows
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_are_sane() {
        let t = defaults();
        assert_eq!(t.bg, Color::Rgb(0x1e, 0x1e, 0x2e));
        assert_eq!(t.fg, Color::Rgb(0xcd, 0xd6, 0xf4));
        assert_eq!(t.accent, Color::Rgb(0x89, 0xb4, 0xfa));
        assert_eq!(t.dim, Color::Rgb(0x58, 0x5b, 0x70));
        // Every slot must be an opaque Rgb (no Indexed/Reset leaks).
        for c in &t.ansi {
            assert!(matches!(c, Color::Rgb(_, _, _)), "ansi slot not Rgb: {c:?}");
        }
    }

    #[test]
    fn tolerant_parse_of_sample_colors_toml() {
        let sample = r##"
# sample omarchy colors.toml
background = "#1d2b53"
foreground = '#fff1e8'
accent= "#00a5a1"
selection = "#432932"
muted = "#5f574f"
color0 = "#000000"
color1 = "#ff004d"
color7 = "#fff1e8"
color15="#ffccaa"

[ignored-section]
foo = "bar"

this line has no equals and is skipped
badcolor = "not-a-color"
unterminated = "oops
color3 = "#008751" # trailing comment
"##;
        let t = from_toml_str(sample);
        assert_eq!(t.bg, Color::Rgb(0x1d, 0x2b, 0x53));
        assert_eq!(t.fg, Color::Rgb(0xff, 0xf1, 0xe8));
        assert_eq!(t.accent, Color::Rgb(0x00, 0xa5, 0xa1));
        assert_eq!(t.highlight, Color::Rgb(0x43, 0x29, 0x32));
        assert_eq!(t.dim, Color::Rgb(0x5f, 0x57, 0x4f));
        assert_eq!(t.ansi[0], Color::Rgb(0x00, 0x00, 0x00));
        assert_eq!(t.ansi[1], Color::Rgb(0xff, 0x00, 0x4d));
        assert_eq!(t.ansi[3], Color::Rgb(0x00, 0x87, 0x51));
        assert_eq!(t.ansi[7], Color::Rgb(0xff, 0xf1, 0xe8));
        assert_eq!(t.ansi[15], Color::Rgb(0xff, 0xcc, 0xaa));
        // Untouched slots keep defaults; garbage input degrades to defaults.
        let d = defaults();
        assert_eq!(t.ansi[2], d.ansi[2]);
        assert_eq!(from_toml_str(""), d);
        assert_eq!(from_toml_str("###\n[[[\n=\n"), d);

        // Named roles fill their slots; explicit colorN always wins.
        let named = from_toml_str("red = \"#ff0000\"\nblue = \"#0000ff\"\nmuted = \"#111111\"\n");
        assert_eq!(named.ansi[1], Color::Rgb(0xff, 0, 0));
        assert_eq!(named.ansi[4], Color::Rgb(0, 0, 0xff));
        assert_eq!(named.ansi[0], Color::Rgb(0x11, 0x11, 0x11));
        let explicit = from_toml_str("color1 = \"#00ff00\"\nred = \"#ff0000\"\n");
        assert_eq!(explicit.ansi[1], Color::Rgb(0, 0xff, 0));
    }

    #[test]
    fn hex_forms_resolve_and_cell_style() {
        assert_eq!(parse_hex_color("#fff"), Some(Color::Rgb(0xff, 0xff, 0xff)));
        assert_eq!(parse_hex_color("89b4fa"), Some(Color::Rgb(0x89, 0xb4, 0xfa)));
        assert_eq!(parse_hex_color("not-a-color"), None);
        assert_eq!(parse_hex_color("#zzzzzz"), None);
        // The slot↔name table is exact in both directions.
        assert_eq!(name_for_slot(7), Some("foreground"));
        assert_eq!(slot_for_name("bright_red"), Some(9));
        assert_eq!(name_for_slot(16), None);

        let t = defaults();
        // Theme variables resolve through snapshots, then their named slot.
        let v = from_toml_str("red = \"#ff004d\"\n");
        assert_eq!(
            resolve(PaintColor::Theme("RED".into()), &v),
            Color::Rgb(0xff, 0, 0x4d)
        );
        assert_eq!(resolve(PaintColor::Theme("green".into()), &v), v.ansi[2]);
        assert_eq!(resolve(PaintColor::Theme("orange".into()), &v), v.fg);
        assert_eq!(
            resolve_rgb(&PaintColor::Theme("red".into()), &v),
            (0xff, 0, 0x4d)
        );
        // Unknown names fall back to the theme foreground.
        assert_eq!(resolve(PaintColor::Theme("nonsense".into()), &t), t.fg);

        // Transparent bg follows the preview flag.
        let s = cell_style(&PaintColor::Theme("blue".into()), None, &t, true);
        assert_eq!(s.fg, Some(t.ansi[4]));
        assert_eq!(s.bg, Some(t.bg));
        assert_eq!(
            cell_style(&PaintColor::Theme("blue".into()), None, &t, false).bg,
            Some(t.fg)
        );
        // light_foreground is the light-mode canvas stand-in when present.
        let light = from_toml_str("light_foreground = \"#ffffff\"\n");
        assert_eq!(preview_light_bg(&light), Color::Rgb(0xff, 0xff, 0xff));
        assert_eq!(
            cell_style(&PaintColor::Theme("blue".into()), None, &light, false).bg,
            Some(Color::Rgb(0xff, 0xff, 0xff))
        );
        // Explicit bg beats the preview surface in both modes.
        let s = cell_style(
            &PaintColor::Theme("red".into()),
            Some(&PaintColor::Theme("green".into())),
            &t,
            false,
        );
        assert_eq!(s.bg, Some(t.ansi[2]));
    }

    #[test]
    fn color_rows_shape() {
        let rows = color_rows();
        // 5 headers + Transparent + 25 entries.
        assert_eq!(rows.len(), 5 + 1 + 25);
        assert_eq!(rows[0], ColorRow::Header("Background".to_string()));
        assert_eq!(rows[1], ColorRow::Transparent);
        assert_eq!(rows[2], ColorRow::Entry { group: 0, index: 0 });
        let groups = color_groups();
        for r in &rows {
            if let ColorRow::Entry { group, index } = r {
                assert!(
                    groups.get(*group).and_then(|g| g.entries.get(*index)).is_some(),
                    "dangling entry {group}/{index}"
                );
            }
        }
        let headers: Vec<&str> = rows
            .iter()
            .filter_map(|r| match r {
                ColorRow::Header(n) => Some(n.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(
            headers,
            ["Background", "Foreground", "Accent", "Colors", "Brights"]
        );
    }

    #[test]
    fn resolution_prefers_live_state_dir() {
        let root = std::env::temp_dir().join("omaframe-resolve-test");
        let _ = std::fs::remove_dir_all(&root);
        let decoy = root.join(".config/omarchy/themes/aaa/colors.toml");
        std::fs::create_dir_all(decoy.parent().unwrap()).unwrap();
        std::fs::write(&decoy, "accent = \"#111111\"\n").unwrap();
        // No state dir yet → first-sorted theme dir.
        assert_eq!(find_theme_path(&root), Some(decoy.clone()));
        // The live state dir wins regardless of sort order.
        let live = root.join(".local/state/omarchy/current/theme/colors.toml");
        std::fs::create_dir_all(live.parent().unwrap()).unwrap();
        std::fs::write(&live, "accent = \"#222222\"\n").unwrap();
        std::fs::write(
            root.join(".local/state/omarchy/current/theme.name"),
            "osaka-jade\n",
        )
        .unwrap();
        assert_eq!(find_theme_path(&root), Some(live.clone()));
        assert_eq!(theme_name(&live), "osaka-jade");
        // Nothing anywhere → None.
        let empty = root.join("empty-home");
        std::fs::create_dir_all(&empty).unwrap();
        assert_eq!(find_theme_path(&empty), None);
        assert_eq!(
            theme_name(&PathBuf::from("/x/themes/gruvbox/colors.toml")),
            "gruvbox"
        );
        let _ = std::fs::remove_dir_all(&root);
    }
}
