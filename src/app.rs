//! Application state: document + history + scratch preview, tools, gestures,
//! selection, palette, and the modal file dialog.
//!
//! Key invariants:
//! - `doc` + `history` are the source of truth; `scratch` is a live gesture
//!   preview rendered above the stack and committed on release, so a gesture
//!   yields at most one undo entry.
//! - `anchor`/`drawing` track a stroke, `select_drag` an entity drag, and
//!   `right_drawing` keeps a right-button stroke separate from the left one.
//! - A text session (`text_start` + `text_buffer`) owns `scratch` until
//!   [`App::commit_text`].
//! - Paint pots are truecolor-capable: [`App::fg`] defaults to a theme
//!   variable, [`App::bg`] is `None` for transparent.

use std::collections::HashSet;
use std::path::PathBuf;
use std::time::{Instant, SystemTime};

use omaframe::chars;
use omaframe::draw;
use omaframe::entity;
use omaframe::model::{Cell, Document, History, Layer, PaintColor, Rect, Widget};

use crate::keys::{CommandPalette, Options};
use unicode_width::UnicodeWidthChar;
use unicode_width::UnicodeWidthStr;

/// Cycle light → heavy → double → rounded → ascii (`L` key).
pub fn box_style_next(s: draw::BoxStyle) -> draw::BoxStyle {
    match s {
        draw::BoxStyle::Light => draw::BoxStyle::Heavy,
        draw::BoxStyle::Heavy => draw::BoxStyle::Double,
        draw::BoxStyle::Double => draw::BoxStyle::Rounded,
        draw::BoxStyle::Rounded => draw::BoxStyle::Ascii,
        draw::BoxStyle::Ascii => draw::BoxStyle::Light,
    }
}

/// Short label for the status bar.
pub fn box_style_label(s: draw::BoxStyle) -> &'static str {
    match s {
        draw::BoxStyle::Light => "light",
        draw::BoxStyle::Heavy => "heavy",
        draw::BoxStyle::Double => "double",
        draw::BoxStyle::Rounded => "rounded",
        draw::BoxStyle::Ascii => "ascii",
    }
}

// ---------------------------------------------------------------------------
// Palette data
// ---------------------------------------------------------------------------

/// Palette tab titles, in display order.
pub const PALETTE_TABS: [&str; 4] = ["Basic", "Blocks", "Symbols", "Glyphs"];
/// Index of the Glyphs tab, the only one with the category stepper row.
pub const GLYPH_TAB: usize = 3;

/// Stable lowercase tab ids (persisted in config / per-file `paletteTab`).
pub const PALETTE_TAB_IDS: [&str; 4] = ["basic", "blocks", "symbols", "nerds"];

/// Map a stored `paletteTab` id to a tab index. Older ids alias onto the four
/// current tabs. An unknown id displays as Basic but the stored string is
/// left alone (callers only overwrite it when the user picks a tab).
pub fn palette_tab_index(id: &str) -> usize {
    let lower = id.to_ascii_lowercase();
    if let Some(i) = PALETTE_TAB_IDS.iter().position(|t| *t == lower) {
        return i;
    }
    match lower.as_str() {
        "letters" | "numbers" | "widgets" => 0,
        "outlines" | "blocks" => 1,
        "symbols" => 2,
        "nerds" => 3,
        _ => {
            eprintln!("warning: unknown paletteTab '{id}', showing Basic");
            0
        }
    }
}

/// First column of `assets/nerd.txt`, parsed once.
fn nerd_glyphs() -> &'static Vec<String> {
    static CACHE: std::sync::OnceLock<Vec<String>> = std::sync::OnceLock::new();
    CACHE.get_or_init(|| {
        const NERD_SRC: &str = include_str!("../assets/nerd.txt");
        let mut out = Vec::new();
        for line in NERD_SRC.lines() {
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            if let Some(first) = line.split_whitespace().next() {
                out.push(first.to_string());
            }
        }
        out
    })
}

// ---------------------------------------------------------------------------
// Glyph palette
// ---------------------------------------------------------------------------

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Glyph {
    pub ch: String,
    pub name: String,
    pub category: String,
}

/// Display name of a palette character: the catalog glyph's name with
/// `_`/`-` as spaces, or the character itself when it is not catalogued.
pub fn glyph_title(ch: &str) -> String {
    all_glyphs()
        .iter()
        .find(|g| g.ch == ch)
        .map(|g| g.name.replace(['_', '-'], " "))
        .unwrap_or_else(|| ch.to_string())
}

/// Glyph category stepper order (`All` first, then alphabetical).
pub const GLYPH_CATEGORIES: [&str; 21] = [
    "All",
    "Arrows",
    "Brands",
    "Commerce",
    "Communication",
    "Culture & Faith",
    "Development",
    "Devices",
    "Editing",
    "Files & Folders",
    "Food & Drink",
    "Home",
    "Interface",
    "Media",
    "Medical",
    "Misc",
    "Nature",
    "Octicons",
    "People",
    "Travel",
    "Weather & Time",
];

/// Full glyph list parsed once. Format per line:
/// `<glyph>  <name>  <U+CODE>  <Category…>` (category runs to EOL).
pub fn all_glyphs() -> &'static Vec<Glyph> {
    static CACHE: std::sync::OnceLock<Vec<Glyph>> = std::sync::OnceLock::new();
    CACHE.get_or_init(|| {
        const SRC: &str = include_str!("../assets/glyphs.txt");
        let mut out = Vec::new();
        for line in SRC.lines() {
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let mut parts = line.split_whitespace();
            let (Some(ch), Some(name), Some(code)) =
                (parts.next(), parts.next(), parts.next())
            else {
                continue;
            };
            if !code.starts_with('U') {
                continue;
            }
            // Category runs to end of line (`Files & Folders` has spaces).
            let category: String = parts.collect::<Vec<_>>().join(" ");
            if category.is_empty() {
                continue;
            }
            out.push(Glyph {
                ch: ch.to_string(),
                name: name.to_string(),
                category: category.to_string(),
            });
        }
        out
    })
}

/// Widget kinds listed in the Widgets panel, in display order.
pub fn widget_kinds() -> Vec<String> {
    [
        "button",
        "button-focused",
        "input",
        "dropdown",
        "radio-on",
        "radio-off",
        "checkbox-on",
        "checkbox-off",
        "toggle",
        "close",
        "scrollbar",
        "progress",
        "divider",
        "panel",
        "tabs",
    ]
    .iter()
    .map(|s| s.to_string())
    .collect()
}

/// Palette contents per tab. Tab 3 is the Nerd icon column; UI code must use
/// [`App::palette_visible`] for the category/search-filtered view.
pub fn palette_chars(tab: usize) -> Vec<String> {
    debug_assert!(
        tab < PALETTE_TABS.len(),
        "palette_chars: tab {tab} out of range, falling back to Basic"
    );
    match tab {
        0 => chars::basic_tab(),
        1 => {
            let mut out = chars::blocks_tab();
            out.extend(chars::outlines_tab());
            out
        }
        2 => chars::symbols_tab(),
        3 => nerd_glyphs().clone(),
        _ => chars::basic_tab(),
    }
}

// ---------------------------------------------------------------------------
// Selection handles and entity drags
// ---------------------------------------------------------------------------

/// Selection handle positions: corners + edge midpoints.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Handle {
    NW,
    N,
    NE,
    E,
    SE,
    S,
    SW,
    W,
}

impl Handle {
    pub fn is_corner(self) -> bool {
        matches!(
            self,
            Handle::NW | Handle::NE | Handle::SE | Handle::SW
        )
    }

    /// Cell of this handle within `r` (`None` for empty rects). Degenerate
    /// rects merge handles: 1-wide rects collapse E/W into the corners and
    /// N/S onto the column; 1-tall likewise. Callers should dedupe.
    pub fn pos(self, r: &Rect) -> Option<(i32, i32)> {
        if r.w == 0 || r.h == 0 {
            return None;
        }
        let (x0, y0) = (r.x, r.y);
        let (x1, y1) = (r.right(), r.bottom());
        let mx = (r.x as i64 + r.w as i64 / 2).clamp(i32::MIN as i64, i32::MAX as i64) as i32;
        let my = (r.y as i64 + r.h as i64 / 2).clamp(i32::MIN as i64, i32::MAX as i64) as i32;
        Some(match self {
            Handle::NW => (x0, y0),
            Handle::N => (mx, y0),
            Handle::NE => (x1, y0),
            Handle::E => (x1, my),
            Handle::SE => (x1, y1),
            Handle::S => (mx, y1),
            Handle::SW => (x0, y1),
            Handle::W => (x0, my),
        })
    }

    /// All handle positions for `r`, deduped, corners first.
    ///
    /// On degenerate rects coincident handles collapse (a 1-wide column
    /// keeps NW, E, SE), so hit-testing prefers corners there and
    /// edge-midpoint drags are unavailable by design.
    pub fn all(r: &Rect) -> Vec<(Handle, (i32, i32))> {
        let mut out = Vec::new();
        let mut seen = std::collections::HashSet::new();
        for h in [
            Handle::NW,
            Handle::NE,
            Handle::SE,
            Handle::SW,
            Handle::N,
            Handle::E,
            Handle::S,
            Handle::W,
        ] {
            if let Some(p) = h.pos(r) {
                if seen.insert(p) {
                    out.push((h, p));
                }
            }
        }
        out
    }

    /// Handle occupying doc cell `(x, y)` in `r`.
    pub fn at(r: &Rect, x: i32, y: i32) -> Option<Handle> {
        Self::all(r)
            .into_iter()
            .find(|(_, p)| *p == (x, y))
            .map(|(h, _)| h)
    }

    /// Opposite corner, the fixed anchor of a rubber-adjust drag.
    pub fn opposite_corner(self, r: &Rect) -> (i32, i32) {
        let (x0, y0) = (r.x, r.y);
        let (x1, y1) = (r.right(), r.bottom());
        match self {
            Handle::NW => (x1, y1),
            Handle::N => (x1, y1),
            Handle::NE => (x0, y1),
            Handle::E => (x0, y1),
            Handle::SE => (x0, y0),
            Handle::S => (x0, y0),
            Handle::SW => (x1, y0),
            Handle::W => (x1, y0),
        }
    }
}

/// In-progress select-tool drag. A rubber-band selection uses the
/// anchor/drawing flow with `select_drag == None`.
#[derive(Clone, Debug)]
pub enum SelectDrag {
    /// Block move: `origin` rect on the active layer, grab offset from the
    /// press point to the origin top-left, `moved` once the cursor leaves
    /// the press cell. `widget` is the moved entity, if any.
    Move {
        origin: Rect,
        grab_dx: i32,
        grab_dy: i32,
        moved: bool,
        widget: Option<usize>,
    },
    /// Widget corner resize: fixed `start` rect, dragged corner. `current`
    /// is the constrained preview rect (Shift applied at drag time), so the
    /// commit uses exactly what the user saw (mouse-up carries no modifiers).
    ResizeWidget {
        idx: usize,
        corner: Handle,
        start: Rect,
        current: Rect,
    },
    /// Selection-rect rubber-adjust: a non-entity handle press resizes the
    /// selection itself without moving content. No undo entry.
    ResizeSel {
        corner: Handle,
        start: Rect,
        current: Rect,
    },
    /// Line-tip reshape: `tip` follows the cursor, redrawn from `anchor`.
    /// `cells` is the stale segment (tip through the anchor, inclusive) to
    /// erase; `arrow` re-points an arrowhead at the cursor, matching the
    /// redrawn line's vertical-first approach.
    Tip {
        tip: (i32, i32),
        anchor: (i32, i32),
        cells: Vec<(i32, i32)>,
        arrow: bool,
    },
    /// Drawn-box entity move with attached-line reflow: `origin` is the
    /// detected box rect, `attachments` traced at drag start.
    MoveBox {
        origin: Rect,
        grab_dx: i32,
        grab_dy: i32,
        moved: bool,
        attachments: Vec<entity::Attachment>,
    },
    /// Drawn-box resize: fixed `start` rect, dragged corner/edge handle,
    /// rebaked in `style` on commit. `current` is the preview rect.
    ResizeBox {
        corner: Handle,
        start: Rect,
        style: draw::BoxStyle,
        current: Rect,
    },
    /// Line-run perpendicular slide: `run` traced at press.
    MoveLine {
        run: entity::LineRun,
        moved: bool,
    },
    Stamp {
        kind: String,
    },
}

// ---------------------------------------------------------------------------
// Tools + App state
// ---------------------------------------------------------------------------

/// The tools on the left rail. Toggle options live in [`Toggle`]: they flip
/// paint options and never take gestures.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Tool {
    Pencil,
    Erase,
    Box,
    Line,
    Color,
    Fill,
    Dropper,
    Text,
    Select,
    Move,
    Pan,
}

impl Tool {
    pub fn label(self) -> &'static str {
        match self {
            Tool::Pencil => "pencil",
            Tool::Erase => "erase",
            Tool::Box => "box",
            Tool::Line => "line",
            Tool::Color => "color",
            Tool::Fill => "fill",
            Tool::Dropper => "dropper",
            Tool::Text => "text",
            Tool::Select => "select",
            Tool::Move => "move",
            Tool::Pan => "pan",
        }
    }

    /// Picker-focus hotkey (`Ctrl-T` then this key). Box takes `x` because
    /// `b` is the Bold toggle; Pan has no letter (space/`_` select it).
    pub fn shortcut(self) -> Option<char> {
        match self {
            Tool::Pencil => Some('p'),
            Tool::Erase => Some('e'),
            Tool::Box => Some('x'),
            Tool::Line => Some('l'),
            Tool::Color => Some('c'),
            Tool::Fill => Some('f'),
            Tool::Dropper => Some('d'),
            Tool::Text => Some('t'),
            Tool::Select => Some('s'),
            Tool::Move => Some('m'),
            Tool::Pan => None,
        }
    }

    pub fn from_shortcut(c: char) -> Option<Tool> {
        match c.to_ascii_lowercase() {
            'p' => Some(Tool::Pencil),
            'e' => Some(Tool::Erase),
            'x' => Some(Tool::Box),
            'l' => Some(Tool::Line),
            'c' => Some(Tool::Color),
            'f' => Some(Tool::Fill),
            'd' => Some(Tool::Dropper),
            't' => Some(Tool::Text),
            'v' | 's' => Some(Tool::Select),
            'm' => Some(Tool::Move),
            '_' => Some(Tool::Pan),
            _ => None,
        }
    }
}

/// Toggleable rail options. Sharp / Round / Hollow are radio buttons over
/// the outline style: exactly one is live, and a cycled Heavy/Ascii style
/// leaves all radios off. Bold/Italic are independent toggles for Text.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Toggle {
    Sharp,
    Round,
    Hollow,
    Bold,
    Italic,
}

impl Toggle {
    pub fn label(self) -> &'static str {
        match self {
            Toggle::Sharp => "sharp",
            Toggle::Round => "round",
            Toggle::Hollow => "hollow",
            Toggle::Bold => "bold",
            Toggle::Italic => "italic",
        }
    }

    /// Picker-focus hotkey. Sharp has none (click only); the rest use their
    /// first letter.
    pub fn shortcut(self) -> Option<char> {
        match self {
            Toggle::Sharp => None,
            Toggle::Round => Some('r'),
            Toggle::Hollow => Some('h'),
            Toggle::Bold => Some('b'),
            Toggle::Italic => Some('i'),
        }
    }

    pub fn icon(self) -> &'static str {
        match self {
            Toggle::Sharp => "\u{F067}",
            Toggle::Round => "\u{F1DB}",
            Toggle::Hollow => "\u{F066}",
            Toggle::Bold => "\u{F49D}",
            Toggle::Italic => "\u{F49F}",
        }
    }

    /// Outline style this shape radio selects (`None` for the text
    /// toggles, which carry no style).
    pub fn box_style(self) -> Option<draw::BoxStyle> {
        match self {
            Toggle::Sharp => Some(draw::BoxStyle::Light),
            Toggle::Round => Some(draw::BoxStyle::Rounded),
            Toggle::Hollow => Some(draw::BoxStyle::Double),
            Toggle::Bold | Toggle::Italic => None,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum PickerRow {
    Tool(Tool),
    Toggle(Toggle),
    Sep,
}

impl PickerRow {
    /// Rail rows in display order.
    pub const ROWS: [PickerRow; 20] = [
        PickerRow::Tool(Tool::Pencil),
        PickerRow::Tool(Tool::Erase),
        PickerRow::Sep,
        PickerRow::Tool(Tool::Box),
        PickerRow::Tool(Tool::Line),
        PickerRow::Toggle(Toggle::Sharp),
        PickerRow::Toggle(Toggle::Round),
        PickerRow::Toggle(Toggle::Hollow),
        PickerRow::Sep,
        PickerRow::Tool(Tool::Color),
        PickerRow::Tool(Tool::Fill),
        PickerRow::Tool(Tool::Dropper),
        PickerRow::Sep,
        PickerRow::Tool(Tool::Text),
        PickerRow::Toggle(Toggle::Bold),
        PickerRow::Toggle(Toggle::Italic),
        PickerRow::Sep,
        PickerRow::Tool(Tool::Select),
        PickerRow::Tool(Tool::Move),
        PickerRow::Tool(Tool::Pan),
    ];
}

/// What a click in the Layers panel hit: the add row, a layer's eye
/// (visibility), its body (activate / rename), or the red x on the active
/// row (two-step delete).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum LayerHit {
    Add,
    Eye(usize),
    Body(usize),
    Delete(usize),
}

/// One paste token: glyph plus full paint. Gaps are `None` (never painted,
/// never stored).
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct StyledChar {
    pub ch: String,
    pub fg: PaintColor,
    pub bg: Option<PaintColor>,
    pub bold: bool,
    pub italic: bool,
}

/// Session clipboard: grid rows of optional styled tokens, positions
/// preserved. Copy keeps colors intact; paste stamps it at the cursor or
/// reflows it into a selection. Mirrored to the system clipboard as plain
/// text for pasting outside omaframe.
#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub struct Clipboard {
    pub lines: Vec<Vec<Option<StyledChar>>>,
}

impl Clipboard {
    pub fn is_empty(&self) -> bool {
        self.lines.iter().all(|l| l.iter().all(|c| c.is_none()))
    }
}

// ---------------------------------------------------------------------------
// File dialog
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum DialogMode {
    Open,
    Save,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum DialogPurpose {
    Load,
    SaveAs,
}

/// Pending intent behind an unsaved-work choice. `unsaved` parks it while
/// the Save/Discard/Cancel modal is up; `after_save` parks it again while a
/// pathless Save chains through the SaveAs dialog.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum AfterSave {
    Load,
    New,
    Quit,
}

pub struct DirEntry {
    pub name: String,
    pub is_dir: bool,
    pub size: u64,
    pub modified: String,
}

/// Byte index of char `at` in `s`, clamped to the end so a stale cursor can
/// never split a glyph.
fn char_byte(s: &str, at: usize) -> usize {
    s.char_indices().nth(at).map(|(i, _)| i).unwrap_or(s.len())
}

fn same_dir(a: &std::path::Path, b: &std::path::Path) -> bool {
    fn norm(p: &std::path::Path) -> String {
        let s = p.to_string_lossy();
        let s = s.trim_end_matches('/');
        if s.is_empty() {
            "/".to_string()
        } else {
            s.to_string()
        }
    }
    norm(a) == norm(b)
}

/// Modal file picker state. `ui.rs` renders it while `App::file_dialog` is
/// `Some`; `main.rs` forwards keys/mouse to the `dialog_*` delegates.
pub struct FileDialog {
    pub mode: DialogMode,
    pub purpose: DialogPurpose,
    pub cwd: PathBuf,
    pub entries: Vec<DirEntry>,
    pub selected: Option<usize>,
    pub filename: String,
    /// Cursor into `filename`, in chars (names may hold wide glyphs). Always
    /// clamped on use, so writes that leave it stale stay safe.
    pub filename_cursor: usize,
    /// `(label, icon, path)` sidebar shortcuts: existing user dirs plus Root.
    pub sidebar: Vec<(String, String, PathBuf)>,
    /// Inline failure line (failed load/save, unreadable folder); `None`
    /// shows the contextual hint. Cleared on navigation/typing/confirm.
    pub error: Option<String>,
    /// Editable path field while the path row is being edited; `None` shows
    /// the derived path. Enter resolves it (folder → navigate, file → target).
    pub path_edit: Option<(String, usize)>,
    /// Uncommitted completion of the typed prefix, rendered after the cursor;
    /// Tab inserts it.
    pub path_ghost: Option<String>,
    /// Last entry name a prefix matched, so a later miss stays put instead of
    /// jumping to `..`.
    pub last_path_match: Option<String>,
}

/// `(folder, file)` row glyphs from `assets/nerd.txt`, with ASCII fallbacks
/// when the parse fails.
pub fn fs_glyphs() -> (String, String) {
    const NERD_SRC: &str = include_str!("../assets/nerd.txt");
    let mut folder: Option<String> = None;
    let mut file: Option<String> = None;
    for line in NERD_SRC.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let mut parts = line.split_whitespace();
        let (Some(glyph), Some(name)) = (parts.next(), parts.next()) else {
            continue;
        };
        let lname = name.to_ascii_lowercase();
        if folder.is_none() && lname.contains("folder") {
            folder = Some(glyph.to_string());
        }
        if file.is_none() && lname.contains("file") {
            file = Some(glyph.to_string());
        }
        if folder.is_some() && file.is_some() {
            break;
        }
    }
    (
        folder.unwrap_or_else(|| "D".to_string()),
        file.unwrap_or_else(|| "F".to_string()),
    )
}

/// Calendar date label `YYYY-MM-DD` (UTC) for the dialog Modified column;
/// pre-epoch timestamps fall back to the epoch date.
fn date_label(mtime: SystemTime) -> String {
    let days = mtime
        .duration_since(SystemTime::UNIX_EPOCH)
        .map(|d| d.as_secs() / 86400)
        .unwrap_or(0) as i64;
    // Days-to-civil (proleptic Gregorian): Howard Hinnant's algorithm.
    let z = days + 719468;
    let era = if z >= 0 { z } else { z - 146096 } / 146097;
    let doe = (z - era * 146097) as u64; // [0, 146096]
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365; // [0, 399]
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100); // [0, 365]
    let mp = (5 * doy + 2) / 153; // [0, 11]
    let d = doy - (153 * mp + 2) / 5 + 1; // [1, 31]
    let m = if mp < 10 { mp + 3 } else { mp - 9 }; // [1, 12]
    format!("{:04}-{:02}-{:02}", if m <= 2 { y + 1 } else { y }, m, d)
}

/// Nerd icon for a known sidebar place; `None` when unknown so callers can
/// fall back to the generic folder glyph.
pub fn place_icon(label: &str) -> Option<String> {
    let g = match label {
        "Root" => "/",
        "Home" => "\u{f015}",
        "Documents" => "\u{f15c}",
        "Downloads" => "\u{f409}",
        "Music" => "\u{f2eb}",
        "Pictures" => "\u{f00f}",
        "Videos" => "\u{f008}",
        "Work" => "\u{ee0d}",
        "concepts" => "\u{f501}",
        _ => return None,
    };
    Some(g.to_string())
}

fn default_sidebar() -> Vec<(String, String, PathBuf)> {
    let (folder_icon, _) = fs_glyphs();
    let icon = |label: &str| place_icon(label).unwrap_or_else(|| folder_icon.clone());
    let home: Option<PathBuf> = std::env::var("HOME").map(PathBuf::from).ok();
    let mut out = Vec::new();
    // Root first, then Home and the usual user folders.
    out.push(("Root".to_string(), icon("Root"), PathBuf::from("/")));
    if let Some(h) = &home {
        if h.is_dir() {
            out.push(("Home".to_string(), icon("Home"), h.clone()));
        }
    }
    if let Some(h) = &home {
        for sub in ["Documents", "Downloads", "Music", "Pictures", "Videos", "Work"] {
            let p = h.join(sub);
            if p.is_dir() {
                out.push((sub.to_string(), icon(sub), p));
            }
        }
    }
    out
}

impl FileDialog {
    /// Build a dialog over `start`, absolutized against the process cwd. A
    /// file path starts in its parent; anything else is used as the folder.
    pub fn new(mode: DialogMode, purpose: DialogPurpose, start: PathBuf) -> Self {
        let start = if start.is_absolute() {
            start
        } else if let Ok(cwd) = std::env::current_dir() {
            cwd.join(&start)
        } else {
            start
        };
        let cwd = if start.is_dir() {
            start
        } else {
            start
                .parent()
                .map(|p| p.to_path_buf())
                .unwrap_or(start)
        };
        let mut d = Self {
            mode,
            purpose,
            cwd,
            entries: Vec::new(),
            selected: None,
            filename: String::new(),
            filename_cursor: 0,
            sidebar: Vec::new(),
            error: None,
            path_edit: None,
            path_ghost: None,
            last_path_match: None,
        };
        d.refresh();
        d
    }

    /// Re-read `cwd`: directories first, then `*.oframe` files, each sorted
    /// case-insensitively; other files are hidden. An out-of-range selection
    /// resets, and an unreadable `cwd` yields an empty list plus an inline
    /// error rather than panicking.
    pub fn refresh(&mut self) {
        self.sidebar = default_sidebar();
        let Ok(rd) = std::fs::read_dir(&self.cwd) else {
            self.entries = Vec::new();
            self.selected = None;
            self.error = Some(format!(
                "cannot read {}",
                self.cwd.display()
            ));
            return;
        };
        let mut dirs: Vec<DirEntry> = Vec::new();
        let mut files: Vec<DirEntry> = Vec::new();
        self.error = None;
        for ent in rd.flatten() {
            let name = ent.file_name().to_string_lossy().into_owned();
            // Follow symlinks: a linked directory must stay navigable.
            let is_dir = ent.path().is_dir();
            if is_dir {
                dirs.push(DirEntry {
                    name,
                    is_dir: true,
                    size: 0,
                    modified: ent
                        .metadata()
                        .ok()
                        .and_then(|m| m.modified().ok())
                        .map(date_label)
                        .unwrap_or_default(),
                });
            } else if name.to_ascii_lowercase().ends_with(".oframe") {
                let (size, modified) = ent
                    .metadata()
                    .ok()
                    .map(|m| {
                        (
                            m.len(),
                            m.modified().ok().map(date_label).unwrap_or_default(),
                        )
                    })
                    .unwrap_or((0, String::new()));
                files.push(DirEntry {
                    name,
                    is_dir: false,
                    size,
                    modified,
                });
            }
        }
        dirs.sort_by(|a, b| {
            a.name
                .to_lowercase()
                .cmp(&b.name.to_lowercase())
        });
        files.sort_by(|a, b| {
            a.name
                .to_lowercase()
                .cmp(&b.name.to_lowercase())
        });
        // Conventional virtual parent row, first, except at the root. It is
        // a normal directory entry for selection/enter; `enter_selected`
        // special-cases the name to climb out instead of joining "..".
        if self.cwd.parent().is_some() {
            dirs.insert(
                0,
                DirEntry {
                    name: "..".to_string(),
                    is_dir: true,
                    size: 0,
                    modified: String::new(),
                },
            );
        }
        dirs.extend(files);
        self.entries = dirs;
        if self
            .selected
            .is_some_and(|s| s >= self.entries.len())
        {
            self.selected = None;
        }
    }

    // --- editable path field -------------------------------------------

    /// Path shown in the path row: `cwd/selected` (Open) or `cwd/filename`.
    pub fn current_path_display(&self) -> String {
        let cwd = self.cwd.display().to_string();
        match self.mode {
            DialogMode::Open => match self.selected.and_then(|s| self.entries.get(s)) {
                Some(e) => format!("{cwd}/{}", e.name),
                None => cwd,
            },
            DialogMode::Save => {
                let name = self.filename.trim();
                if name.is_empty() {
                    cwd
                } else {
                    format!("{cwd}/{name}")
                }
            }
        }
    }

    /// Start editing the path row (no-op if already editing). `append`
    /// types the key that opened the editor; with nothing selected the
    /// display is the folder itself, so a new path component is started
    /// instead of gluing the char onto the directory name.
    pub fn path_begin(&mut self, append: Option<char>) {
        if self.path_edit.is_none() {
            let mut buf = self.current_path_display();
            if let Some(c) = append {
                if !c.is_control() {
                    if self.selected.is_none() && !buf.ends_with('/') {
                        buf.push('/');
                    }
                    buf.push(c);
                }
            }
            let cur = buf.chars().count();
            self.path_edit = Some((buf, cur));
            self.error = None;
            self.sync_path_match();
        } else if let Some(c) = append {
            self.path_insert(c);
        }
    }

    pub fn path_editing(&self) -> bool {
        self.path_edit.is_some()
    }

    pub fn path_cancel(&mut self) {
        self.path_edit = None;
        self.path_ghost = None;
    }

    pub fn path_insert(&mut self, c: char) {
        if self.path_insert_raw(c) {
            self.error = None;
            self.sync_path_match();
        }
    }

    pub fn path_backspace(&mut self) {
        if let Some((buf, cur)) = self.path_edit.as_mut() {
            let at = (*cur).min(buf.chars().count());
            if at == 0 {
                return;
            }
            let start = char_byte(buf, at - 1);
            let end = char_byte(buf, at);
            buf.replace_range(start..end, "");
            *cur = at - 1;
            self.error = None;
            self.sync_path_match();
        }
    }

    pub fn path_delete(&mut self) {
        if let Some((buf, cur)) = self.path_edit.as_mut() {
            let chars = buf.chars().count();
            let at = (*cur).min(chars);
            if at >= chars {
                return;
            }
            let start = char_byte(buf, at);
            let end = char_byte(buf, at + 1);
            buf.replace_range(start..end, "");
            self.error = None;
            self.sync_path_match();
        }
    }

    pub fn path_move_cursor(&mut self, dir: i32) {
        if let Some((buf, cur)) = self.path_edit.as_mut() {
            let len = buf.chars().count() as i32;
            *cur = ((*cur as i32) + dir).clamp(0, len) as usize;
            self.sync_path_match();
        }
    }

    pub fn path_cursor_home(&mut self) {
        if let Some((_, cur)) = self.path_edit.as_mut() {
            *cur = 0;
        }
        self.sync_path_match();
    }

    pub fn path_cursor_end(&mut self) {
        if let Some((buf, cur)) = self.path_edit.as_mut() {
            *cur = buf.chars().count();
        }
        self.sync_path_match();
    }

    /// Insert `c` at the cursor without re-matching. False when filtered out
    /// or not editing.
    fn path_insert_raw(&mut self, c: char) -> bool {
        if c.is_control() {
            return false;
        }
        let Some((buf, cur)) = self.path_edit.as_mut() else {
            return false;
        };
        let at = (*cur).min(buf.chars().count());
        let byte = char_byte(buf, at);
        buf.insert(byte, c);
        *cur = at + 1;
        true
    }

    /// Tab: insert the ghost suffix. A matched directory also gains a
    /// trailing `/` so the next match is inside it.
    pub fn path_accept_completion(&mut self) {
        if self.path_edit.is_none() {
            return;
        }
        if let Some(ghost) = self.path_ghost.clone() {
            for c in ghost.chars() {
                self.path_insert_raw(c);
            }
        }
        let enter = self
            .selected
            .and_then(|i| self.entries.get(i))
            .is_some_and(|e| e.is_dir && e.name != "..");
        if enter {
            let ends = self
                .path_edit
                .as_ref()
                .is_some_and(|(buf, cur)| buf.chars().take(*cur).last() == Some('/'));
            if !ends {
                self.path_insert_raw('/');
            }
        }
        self.sync_path_match();
    }

    /// Match the text before the cursor against the folder it names. A hit
    /// highlights that row and sets `path_ghost` to the untyped remainder; a
    /// miss keeps the last real match, else highlights `..`.
    pub fn sync_path_match(&mut self) {
        let Some((buf, cur)) = self.path_edit.clone() else {
            self.path_ghost = None;
            return;
        };
        let at = cur.min(buf.chars().count());
        let typed: String = buf.chars().take(at).collect();
        let trimmed = typed.trim();
        if trimmed.is_empty() {
            self.path_ghost = None;
            self.focus_unmatched();
            return;
        }
        let expanded = App::expand_path(trimmed);
        let path = if expanded.is_absolute() {
            expanded
        } else {
            self.cwd.join(expanded)
        };
        let ends_slash = trimmed.ends_with('/');
        let (dir, prefix) = if ends_slash {
            (path, String::new())
        } else {
            let prefix = path
                .file_name()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_default();
            let dir = path
                .parent()
                .filter(|p| !p.as_os_str().is_empty())
                .map(|p| p.to_path_buf())
                .unwrap_or_else(|| self.cwd.clone());
            (dir, prefix)
        };
        if dir.is_dir() && !same_dir(&dir, &self.cwd) {
            self.cwd = dir;
            self.refresh();
        }
        if prefix.is_empty() {
            self.path_ghost = None;
            self.focus_unmatched();
            return;
        }
        if let Some(idx) = self
            .entries
            .iter()
            .position(|e| e.name != ".." && e.name.starts_with(&prefix))
        {
            self.selected = Some(idx);
            self.last_path_match = Some(self.entries[idx].name.clone());
            let ghost: String = self.entries[idx]
                .name
                .chars()
                .skip(prefix.chars().count())
                .collect();
            self.path_ghost = if ghost.is_empty() { None } else { Some(ghost) };
            self.error = None;
        } else {
            self.path_ghost = None;
            self.focus_unmatched();
        }
    }

    /// No prefix hit: stay on the last real match, else `..`.
    fn focus_unmatched(&mut self) {
        if let Some(name) = self.last_path_match.clone() {
            if let Some(idx) = self.entries.iter().position(|e| e.name == name) {
                self.selected = Some(idx);
                return;
            }
        }
        self.selected = self.entries.iter().position(|e| e.name == "..");
    }

    /// Resolve the edited path. A directory navigates there; an existing
    /// file navigates to its parent and (Open) selects it so the caller can
    /// confirm/load it (returns true) or (Save) targets it as the filename.
    /// Missing paths error in Open, become the Save target otherwise.
    pub fn path_commit(&mut self) -> bool {
        let Some((buf, _)) = self.path_edit.take() else {
            return false;
        };
        self.path_ghost = None;
        let raw = buf.trim().to_string();
        if raw.is_empty() {
            self.error = Some("enter a path".to_string());
            return false;
        }
        let expanded = App::expand_path(&raw);
        let path = if expanded.is_absolute() {
            expanded
        } else {
            self.cwd.join(expanded)
        };
        if path.is_dir() {
            self.cwd = path;
            self.refresh();
            self.selected = None;
            return false;
        }
        let name = path
            .file_name()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_default();
        let parent = path.parent().map(|p| p.to_path_buf());
        let exists = path.is_file();
        if let Some(parent) = parent {
            if parent.is_dir() {
                self.cwd = parent;
                self.refresh();
            }
        }
        self.selected = self
            .entries
            .iter()
            .position(|e| !e.is_dir && e.name == name);
        if exists && self.mode == DialogMode::Open {
            if self.selected.is_some() {
                self.error = None;
                return true;
            }
            self.error = Some(format!("not an .oframe file: {name}"));
            return false;
        }
        if self.mode == DialogMode::Save {
            self.filename = name;
            self.filename_cursor = self.filename.chars().count();
            self.error = None;
            return false;
        }
        self.error = Some(format!("not found: {raw}"));
        false
    }

    /// Move the highlight by `dir` rows, wrapping. Empty list → `None`; no
    /// selection yet → first (or last for `dir < 0`).
    pub fn move_selection(&mut self, dir: i32) {
        if self.entries.is_empty() {
            self.selected = None;
            return;
        }
        let n = self.entries.len();
        let next = match self.selected {
            None => {
                if dir < 0 {
                    n - 1
                } else {
                    0
                }
            }
            Some(s) => (s as i32 + dir).rem_euclid(n as i32) as usize,
        };
        self.selected = Some(next);
    }

    /// Move the highlight without wrapping, so one wheel notch never
    /// teleports across the list.
    pub fn move_selection_clamped(&mut self, dir: i32) {
        if self.entries.is_empty() {
            self.selected = None;
            return;
        }
        let n = self.entries.len() as i32;
        let next = match self.selected {
            None => {
                if dir < 0 {
                    n - 1
                } else {
                    0
                }
            }
            Some(s) => (s as i32 + dir).clamp(0, n - 1),
        };
        self.selected = Some(next as usize);
    }

    /// Descend into the selected directory (selection resets). No-op when
    /// nothing or a file is selected.
    pub fn enter_selected(&mut self) {
        let Some(s) = self.selected else { return };
        let Some(e) = self.entries.get(s) else { return };
        if !e.is_dir {
            return;
        }
        // ".." is a virtual row: climb rather than joining a literal "..".
        if e.name == ".." {
            self.go_up();
            return;
        }
        self.cwd = self.cwd.join(&e.name);
        self.refresh();
        self.selected = None;
    }

    /// Go to the parent directory (selection resets). No-op at the root.
    pub fn go_up(&mut self) {
        if let Some(p) = self.cwd.parent().map(|p| p.to_path_buf()) {
            self.cwd = p;
            self.refresh();
            self.selected = None;
        }
    }

    /// Jump to `path`: directories become `cwd`; a file path jumps to its
    /// parent and selects the file when it is listed.
    pub fn goto(&mut self, path: PathBuf) {
        if path.is_dir() {
            self.cwd = path;
            self.refresh();
            self.selected = None;
        } else if let Some(parent) = path.parent().map(|p| p.to_path_buf()) {
            if parent.is_dir() {
                let name = path
                    .file_name()
                    .map(|s| s.to_string_lossy().into_owned());
                self.cwd = parent;
                self.refresh();
                self.selected = name
                    .and_then(|n| {
                        self.entries
                            .iter()
                            .position(|e| !e.is_dir && e.name == n)
                    });
            }
        }
    }

    /// Type into the Save filename box at the cursor; control chars are
    /// ignored.
    pub fn type_char(&mut self, c: char) {
        if !c.is_control() {
            let at = self.filename_cursor.min(self.filename.chars().count());
            let byte = char_byte(&self.filename, at);
            self.filename.insert(byte, c);
            self.filename_cursor = at + 1;
            self.error = None;
        }
    }

    pub fn backspace(&mut self) {
        let at = self.filename_cursor.min(self.filename.chars().count());
        if at == 0 {
            return;
        }
        let start = char_byte(&self.filename, at - 1);
        let end = char_byte(&self.filename, at);
        self.filename.drain(start..end);
        self.filename_cursor = at - 1;
        self.error = None;
    }

    pub fn delete_char(&mut self) {
        let chars = self.filename.chars().count();
        let at = self.filename_cursor.min(chars);
        if at >= chars {
            return;
        }
        let start = char_byte(&self.filename, at);
        let end = char_byte(&self.filename, at + 1);
        self.filename.drain(start..end);
        self.error = None;
    }

    pub fn move_filename_cursor(&mut self, dir: i32) {
        let len = self.filename.chars().count();
        let at = self.filename_cursor.min(len) as i32;
        self.filename_cursor = (at + dir).clamp(0, len as i32) as usize;
    }

    pub fn filename_cursor_home(&mut self) {
        self.filename_cursor = 0;
    }

    pub fn filename_cursor_end(&mut self) {
        self.filename_cursor = self.filename.chars().count();
    }

    /// Create `New Folder`, `New Folder 2`, …, then refresh and select it.
    pub fn make_folder(&mut self) {
        let mut n = 1u32;
        let name = loop {
            let cand = if n == 1 {
                "New Folder".to_string()
            } else {
                format!("New Folder {n}")
            };
            if !self.cwd.join(&cand).exists() {
                break cand;
            }
            n += 1;
        };
        let _ = std::fs::create_dir(self.cwd.join(&name));
        self.refresh();
        self.selected = self
            .entries
            .iter()
            .position(|e| e.is_dir && e.name == name);
    }

    /// The path to confirm, or `None` when there is nothing valid: Open →
    /// the selected file (directories and empty selection give `None`); Save
    /// → `cwd/filename`, appending `.oframe` when the extension differs.
    pub fn confirm_path(&self) -> Option<PathBuf> {
        use omaframe::model::FILE_EXTENSION;
        match self.mode {
            DialogMode::Open => self
                .selected
                .and_then(|s| self.entries.get(s))
                .filter(|e| !e.is_dir)
                .map(|e| self.cwd.join(&e.name)),
            DialogMode::Save => {
                let name = self.filename.trim();
                if name.is_empty() {
                    None
                } else {
                    let mut p = PathBuf::from(name);
                    if p.extension().and_then(|e| e.to_str())
                        != Some(FILE_EXTENSION)
                    {
                        p.set_extension(FILE_EXTENSION);
                    }
                    Some(self.cwd.join(p))
                }
            }
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ScrollBar {
    Colors,
    Palette,
    Layers,
    Widgets,
    Dialog,
}

/// Live scrollbar-thumb drag. `grab` is the press pointer's offset into
/// the thumb (stored-scroll panels move absolutely, so the thumb never
/// jumps); `from`/`tr0` are the press-time value + track row (the dialog
/// list follows the selection, so it moves relatively instead).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct ScrollDrag {
    pub kind: ScrollBar,
    pub grab: usize,
    pub from: usize,
    pub tr0: usize,
}

/// Interactive state: `doc` + `history` are the source of truth; `scratch`
/// is the live preview drawn above the stack and committed on release.
pub struct App {
    pub doc: Document,
    pub history: History,
    pub scratch: Layer,
    pub tool: Tool,
    pub ch: String,
    pub fg: PaintColor,
    /// Foreground pot is the colors-panel empty row (`-empty-`). Painting
    /// then uses the live theme foreground; the pot itself is empty.
    pub fg_empty: bool,
    pub bg: Option<PaintColor>,
    /// Session clipboard for Super+C/X/V (colors intact; see
    /// [`Clipboard`]). Empty until the first copy/cut.
    pub clipboard: Clipboard,
    /// Copy flash: while live, the copied selection renders BOLD so the
    /// copy is visible (the canvas bottom shows no status line).
    /// Set on every successful copy; cleared by [`App::expire_copy_flash`].
    pub copy_flash_until: Option<Instant>,
    pub box_style: draw::BoxStyle,
    pub arrow: bool,
    pub cursor: (i32, i32),
    pub viewport: (i32, i32),
    /// Last rendered canvas size in cells (refreshed every frame by
    /// [`App::ensure_cursor_visible`]): the fill bucket's screen clamp.
    pub visible: (i32, i32),
    pub palette_tab: usize,
    pub palette_scroll: usize,
    pub glyph_category: usize,
    pub palette_search: String,
    pub search_focused: bool,
    /// Tool-picker focus (`Ctrl-T`): single letters select tools instead of
    /// typing or drawing, so plain keys stay free for text.
    pub tools_focused: bool,
    /// Bold/Italic style Text input; the outline shape is `box_style`.
    pub bold: bool,
    pub italic: bool,
    /// Sticky gesture locks, a fallback for held Shift which many terminals
    /// hijack for text selection: square-lock constrains Box drags, h-first
    /// lock flips Line bends. Cleared on tool switch.
    pub square_lock: bool,
    pub hfirst_lock: bool,
    pub colors_scroll: usize,
    pub preview_dark: bool,
    pub file_dialog: Option<FileDialog>,
    pub status_msg: String,
    pub text_buffer: String,
    pub file_path: Option<PathBuf>,
    pub dirty: bool,
    pub should_quit: bool,
    pub last_dir: Option<PathBuf>,
    /// Armed layer-delete confirm: first click on the red x arms, a second
    /// click on the same x deletes. Goes stale after
    /// [`DELETE_ARM_TIMEOUT_MS`].
    pub pending_delete_layer: Option<usize>,
    pub pending_delete_at: Option<Instant>,
    /// Inline layer rename from a double-click: `(layer idx, buffer)`.
    /// While `Some`, all non-Ctrl keys feed the buffer.
    pub renaming_layer: Option<(usize, String)>,
    /// Scroll offset of the layers list (the add row is content row 0).
    pub layers_scroll: usize,
    /// Scroll offset of the tools rail (a window over [`PickerRow::ROWS`]).
    pub tools_scroll: usize,
    pub widgets_scroll: usize,
    /// Last layers-panel click for double-click rename detection.
    pub last_layer_click: Option<(LayerHit, Instant)>,
    /// Process working directory captured at startup: a pathless Save/Load
    /// dialog starts here rather than in a stale `last_dir`.
    pub startup_dir: Option<PathBuf>,
    /// Directory remembered during this session (successful load/save or
    /// dialog confirm). Beats `startup_dir`; the bound file's parent beats
    /// both.
    pub session_dir: Option<PathBuf>,
    pending_overwrite: Option<PathBuf>,
    /// Unsaved-work choice modal (Save / Discard / Cancel), set when Load,
    /// New, or Quit is requested with a dirty document. Rendered in the
    /// dialog chrome; the parked intent runs on Save/Discard.
    pub unsaved: Option<AfterSave>,
    /// SaveAs-chain return: a pathless Save parks the intent here while the
    /// SaveAs dialog runs; a successful confirm resumes it.
    pub after_save: Option<AfterSave>,
    /// Stroke anchor on the document grid (press cell for drag tools).
    anchor: Option<(i32, i32)>,
    /// A left-button stroke is in flight.
    drawing: bool,
    /// Right-button Box/Line gesture in flight (forced square / axis-first).
    /// Kept separate from `drawing` so right strokes never tangle with left.
    pub right_drawing: bool,
    /// Scrollbar-thumb drag in flight (every panel bar + the dialog list):
    /// a thumb press grabs it, drag moves the scroll/selection.
    pub scroll_drag: Option<ScrollDrag>,
    /// Origin of a live text session (typing moves the cursor away from it).
    text_start: Option<(i32, i32)>,
    /// Screen cell + viewport origin captured at middle-drag pan start.
    pan_anchor: Option<(u16, u16, (i32, i32))>,
    /// Armed widget kind from the Widgets panel (next canvas drag stamps it;
    /// Shift keeps it armed for repeats).
    pub pending_widget: Option<String>,
    pub selected_widget: Option<usize>,
    /// In-progress select/stamp drag (a rubber-band uses anchor + `None`).
    select_drag: Option<SelectDrag>,
    /// Selection captured at press time (move-begin detection + rubber
    /// adjust from the opposite corner).
    sel_at_press: Option<Rect>,
    /// Selection captured at gesture start and committed into the undo entry,
    /// so undo restores what the user had before the gesture.
    gesture_sel: Option<Rect>,
    /// Exact cells of a multi-entity selection (Shift-click accumulation).
    /// `None` means a plain rect whose move takes every active-layer cell
    /// inside it.
    sel_cells: Option<HashSet<(i32, i32)>>,
    /// Widget entities in a multi-selection; their rects move with the cells.
    pub sel_widgets: Vec<usize>,
    /// User options (keyboard scheme + panel toggles), persisted on change.
    pub options: Options,
    /// Command-palette overlay (`Ctrl-K` / `:` in vim).
    pub command: Option<CommandPalette>,
    /// Options overlay (`Ctrl-,`).
    pub options_open: bool,
    pub options_sel: usize,
    /// Keyboard cheat-sheet overlay (F3).
    pub help_open: bool,
}

/// Widget span cap: crafted `.oframe` files can carry absurd widget rects;
/// scanning/erasing more than this many cells per axis is refused so a load
/// can never allocate unbounded memory or loop for seconds.
pub const MAX_WIDGET_SPAN: u32 = 4096;

/// Clipboard copy cap (cells): `content_bounds` can report a `u32::MAX`-wide
/// span for a crafted file; the copy walk is clamped so it can never
/// allocate or loop unbounded.
pub const MAX_COPY_CELLS: usize = 1_000_000;

/// How long a successful copy flashes its selection BOLD.
pub const COPY_FLASH_MS: u128 = 750;

/// How long a layer-delete arm stays live (the x stays lit awaiting
/// its confirm click) before reverting on its own.
pub const DELETE_ARM_TIMEOUT_MS: u128 = 3000;

/// Path to `name` inside the omaframe config dir (`~/.config/omaframe`,
/// `XDG_CONFIG_HOME`-aware). `None` when no config dir is resolvable.
pub fn config_file(name: &str) -> Option<PathBuf> {
    App::config_dir().map(|d| d.join(name))
}

impl App {
    pub fn new(doc: Document, file_path: Option<PathBuf>) -> Self {
        let palette_tab = palette_tab_index(&doc.palette_tab);
        let preview_dark = doc.preview_dark;
        let startup_dir = std::env::current_dir()
            .ok()
            .filter(|p| p.is_dir());
        Self {
            doc,
            history: History::new(),
            scratch: Layer::new(),
            tool: Tool::Pencil,
            ch: "─".to_string(),
            fg: PaintColor::Theme("foreground".to_string()),
            fg_empty: false,
            bg: None,
            clipboard: Clipboard::default(),
            copy_flash_until: None,
            box_style: draw::BoxStyle::Light,
            arrow: false,
            cursor: (0, 0),
            viewport: (0, 0),
            visible: (80, 24),
            palette_tab,
            palette_scroll: 0,
            glyph_category: 0,
            palette_search: String::new(),
            search_focused: false,
            tools_focused: false,
            bold: false,
            italic: false,
            square_lock: false,
            hfirst_lock: false,
            colors_scroll: 0,
            preview_dark,
            file_dialog: None,
            status_msg: "click-drag draws · wheel scrolls · middle-drag pans · right-click picks · Ctrl-S saves"
                .to_string(),
            text_buffer: String::new(),
            file_path,
            dirty: false,
            should_quit: false,
            last_dir: Self::read_lastdir(),
            pending_delete_layer: None,
            pending_delete_at: None,
            renaming_layer: None,
            layers_scroll: 0,
            tools_scroll: 0,
            widgets_scroll: 0,
            last_layer_click: None,
            startup_dir,
            session_dir: None,
            pending_overwrite: None,
            unsaved: None,
            after_save: None,
            anchor: None,
            drawing: false,
            right_drawing: false,
            scroll_drag: None,
            text_start: None,
            pan_anchor: None,
            pending_widget: None,
            selected_widget: None,
            select_drag: None,
            sel_at_press: None,
            gesture_sel: None,
            sel_cells: None,
            sel_widgets: Vec::new(),
            options: Options::load(),
            command: None,
            options_open: false,
            options_sel: 0,
            help_open: false,
        }
    }

    pub fn set_status(&mut self, msg: impl Into<String>) {
        self.status_msg = msg.into();
    }

    /// `File: …` menu row: full path (`~`-shortened) with dirty star.
    pub fn full_path_label(&self) -> String {
        let base = match &self.file_path {
            Some(p) => {
                let s = p.display().to_string();
                // Only a real home prefix abbreviates: `/home/u2/x` under
                // `/home/u` is not `~2/x`.
                match std::env::var("HOME")
                    .ok()
                    .and_then(|home| s.strip_prefix(&home).map(str::to_string))
                {
                    Some(rest) if rest.is_empty() || rest.starts_with('/') => {
                        format!("~{rest}")
                    }
                    _ => s,
                }
            }
            None => "untitled".to_string(),
        };
        format!("{base}{}", if self.dirty { "*" } else { "" })
    }

    pub fn fg_label(&self) -> String {
        if self.fg_empty {
            "empty".to_string()
        } else {
            Self::paint_label(&self.fg)
        }
    }

    /// Color actually painted while the fg pot is empty: the live theme
    /// foreground, so a stroke is still visible.
    pub fn ink(&self) -> PaintColor {
        if self.fg_empty {
            PaintColor::Theme("foreground".to_string())
        } else {
            self.fg.clone()
        }
    }

    /// Background pot label for the status bar (`None` → `"-"`).
    pub fn bg_label(&self) -> String {
        self.bg
            .as_ref()
            .map(Self::paint_label)
            .unwrap_or_else(|| "-".to_string())
    }

    // --- cursor / viewport ---

    /// Resolve the cursor off wide-char continuation guards. The canvas is
    /// infinite: no grid clamping, the cursor roams free.
    pub fn clamp_cursor(&mut self) {
        if self.doc.is_continuation(self.cursor.0, self.cursor.1) && self.cursor.0 > 0 {
            self.cursor.0 -= 1;
        }
    }

    /// Wide-aware step (horizontal skips continuation guards via the model).
    pub fn move_cursor(&mut self, dx: i32, dy: i32) {
        if dx != 0 {
            self.cursor.0 = self.doc.cursor_step_x(self.cursor.0, self.cursor.1, dx);
        }
        if dy != 0 {
            self.cursor.1 += dy;
        }
        self.clamp_cursor();
    }

    /// Scroll the viewport just enough to keep the cursor visible.
    pub fn ensure_cursor_visible(&mut self, canvas_w: i32, canvas_h: i32) {
        if canvas_w <= 0 || canvas_h <= 0 {
            return;
        }
        // Refresh the known screen size (fill-bucket clamp).
        self.visible = (canvas_w, canvas_h);
        let (cx, cy) = self.cursor;
        let (ox, oy) = self.viewport;
        let mut nox = ox;
        let mut noy = oy;
        if cx < ox {
            nox = cx;
        } else if cx >= ox + canvas_w {
            nox = cx - canvas_w + 1;
        }
        if cy < oy {
            noy = cy;
        } else if cy >= oy + canvas_h {
            noy = cy - canvas_h + 1;
        }
        // Infinite canvas: the viewport roams free (may go negative).
        self.viewport = (nox, noy);
    }

    // --- middle-drag pan ---

    pub fn start_pan(&mut self, col: u16, row: u16) {
        self.pan_anchor = Some((col, row, self.viewport));
    }

    /// Drag the viewport by the screen delta from the pan anchor.
    pub fn update_pan(&mut self, col: u16, row: u16) {
        if let Some((c0, r0, (ox, oy))) = self.pan_anchor {
            self.viewport = (
                ox - (col as i32 - c0 as i32),
                oy - (row as i32 - r0 as i32),
            );
        }
    }

    pub fn end_pan(&mut self) {
        self.pan_anchor = None;
    }

    // --- palette / pots / chrome toggles ---

    pub fn cycle_palette_tab(&mut self, dir: i32) {
        let n = PALETTE_TABS.len() as i32;
        self.palette_tab = (self.palette_tab as i32 + dir).rem_euclid(n) as usize;
        self.clear_search();
        self.doc.palette_tab = PALETTE_TAB_IDS[self.palette_tab].to_string();
        self.set_status(format!("palette: {}", PALETTE_TABS[self.palette_tab]));
    }

    pub fn set_palette_tab(&mut self, idx: usize) {
        if idx < PALETTE_TABS.len() {
            self.palette_tab = idx;
            self.palette_scroll = 0;
            self.clear_search();
            self.doc.palette_tab = PALETTE_TAB_IDS[idx].to_string();
        }
    }

    /// Step the Glyphs-tab category: wraps, resets the scroll (the window
    /// would otherwise strand), and persists across tab switches since it
    /// only filters the Glyphs tab.
    pub fn step_glyph_category(&mut self, dir: i32) {
        let n = GLYPH_CATEGORIES.len() as i32;
        self.glyph_category = (self.glyph_category as i32 + dir).rem_euclid(n) as usize;
        self.palette_scroll = 0;
        self.set_status(format!("glyphs: {}", GLYPH_CATEGORIES[self.glyph_category]));
    }

    // --- glyph categories + palette search ---

    /// Category + search predicate for one glyph.
    fn glyph_matches(&self, g: &Glyph, query: &str) -> bool {
        if self.glyph_category > 0 {
            let want = GLYPH_CATEGORIES
                .get(self.glyph_category)
                .copied()
                .unwrap_or("All");
            if g.category != want {
                return false;
            }
        }
        query.is_empty()
            || g.name.to_lowercase().contains(query)
            || g.ch.to_lowercase().contains(query)
    }

    /// Glyphs passing the current category + search filters: the single
    /// source for rendering, hit-testing and scroll math.
    pub fn visible_glyphs(&self) -> Vec<Glyph> {
        let query = self.palette_search.to_lowercase();
        all_glyphs()
            .iter()
            .filter(|g| self.glyph_matches(g, &query))
            .cloned()
            .collect()
    }

    /// Items the palette grid shows for the active tab. The Glyphs tab uses
    /// the category + search filters; other tabs filter their display strings
    /// by the search query.
    pub fn palette_visible(&self) -> Vec<String> {
        if self.palette_tab == GLYPH_TAB {
            return self.visible_glyphs().into_iter().map(|g| g.ch).collect();
        }
        let items = palette_chars(self.palette_tab);
        let query = self.palette_search.to_lowercase();
        if query.is_empty() {
            return items;
        }
        items
            .into_iter()
            .filter(|s| s.to_lowercase().contains(query.as_str()))
            .collect()
    }

    /// Unfiltered item count for the active tab.
    pub fn palette_total(&self) -> usize {
        if self.palette_tab == GLYPH_TAB {
            all_glyphs().len()
        } else {
            palette_chars(self.palette_tab).len()
        }
    }

    /// `palette_visible().len()` without building the display vector.
    fn palette_visible_count(&self) -> usize {
        if self.palette_tab == GLYPH_TAB {
            let query = self.palette_search.to_lowercase();
            all_glyphs()
                .iter()
                .filter(|g| self.glyph_matches(g, &query))
                .count()
        } else {
            let query = self.palette_search.to_lowercase();
            if query.is_empty() {
                palette_chars(self.palette_tab).len()
            } else {
                palette_chars(self.palette_tab)
                    .iter()
                    .filter(|s| s.to_lowercase().contains(query.as_str()))
                    .count()
            }
        }
    }

    pub fn focus_search(&mut self) {
        self.search_focused = true;
    }

    pub fn unfocus_search(&mut self) {
        self.search_focused = false;
    }

    /// Enter tool-picker focus (`Ctrl-T`): the next key selects a tool by its
    /// highlighted hotkey letter.
    pub fn focus_tools(&mut self) {
        // Only one focus flag is authoritative: the tool picker wins.
        self.unfocus_search();
        self.tools_focused = true;
        self.set_status("tools: press <key> (space = pan, Esc cancels)");
    }

    pub fn unfocus_tools(&mut self) {
        self.tools_focused = false;
    }

    /// A key pressed while the picker is focused. Space/`_` selects Pan,
    /// `r`/`h` the Round/Hollow outline styles, `b`/`i` flip Bold/Italic,
    /// other letters go through the tool map. A tool selection exits focus;
    /// an unmapped key stays focused and reports itself. Always consumes.
    pub fn select_focused_tool(&mut self, c: char) -> bool {
        if c == ' ' || c == '_' {
            self.set_tool(Tool::Pan);
            return true;
        }
        match c.to_ascii_lowercase() {
            'r' => {
                self.set_outline_style(draw::BoxStyle::Rounded);
                return true;
            }
            'h' => {
                self.set_outline_style(draw::BoxStyle::Double);
                return true;
            }
            'b' => {
                self.toggle_bold();
                return true;
            }
            'i' => {
                self.toggle_italic();
                return true;
            }
            _ => {}
        }
        if let Some(t) = Tool::from_shortcut(c) {
            self.set_tool(t);
            return true;
        }
        self.set_status(format!("tools: no tool on {c:?} (Esc cancels)"));
        true
    }

    /// Live state of a rail option row (drives its radio/square indicator).
    pub fn toggle_on(&self, tg: Toggle) -> bool {
        match tg {
            Toggle::Sharp => self.box_style == draw::BoxStyle::Light,
            Toggle::Round => self.box_style == draw::BoxStyle::Rounded,
            Toggle::Hollow => self.box_style == draw::BoxStyle::Double,
            Toggle::Bold => self.bold,
            Toggle::Italic => self.italic,
        }
    }

    /// Flip a rail option row. Shape radios set the outline style and pull
    /// in Box unless Box/Line is already active; Bold/Italic flip their flags
    /// and pull in Text the same way.
    pub fn toggle_option(&mut self, tg: Toggle) {
        match tg {
            Toggle::Sharp | Toggle::Round | Toggle::Hollow => {
                if let Some(style) = tg.box_style() {
                    self.set_outline_style(style);
                }
                if !matches!(self.tool, Tool::Box | Tool::Line) {
                    self.set_tool(Tool::Box);
                }
            }
            Toggle::Bold => {
                self.toggle_bold();
                if self.tool != Tool::Text {
                    self.set_tool(Tool::Text);
                }
            }
            Toggle::Italic => {
                self.toggle_italic();
                if self.tool != Tool::Text {
                    self.set_tool(Tool::Text);
                }
            }
        }
    }

    /// Set the outline style for Box/Line; both the shape radios and the `L`
    /// style cycler route here.
    pub fn set_outline_style(&mut self, style: draw::BoxStyle) {
        self.box_style = style;
        self.set_status(format!("outline style: {}", box_style_label(style)));
    }

    pub fn toggle_bold(&mut self) {
        self.bold = !self.bold;
        self.set_status(if self.bold { "bold: on" } else { "bold: off" });
    }

    pub fn toggle_italic(&mut self) {
        self.italic = !self.italic;
        self.set_status(if self.italic {
            "italic: on"
        } else {
            "italic: off"
        });
    }

    /// Flip the Box square-lock (key `s` under the Box tool).
    pub fn toggle_square_lock(&mut self) {
        self.square_lock = !self.square_lock;
        self.set_status(if self.square_lock {
            "square lock: on"
        } else {
            "square lock: off"
        });
    }

    /// Flip the Line horizontal-first lock (key `h` under the Line tool).
    pub fn toggle_hfirst_lock(&mut self) {
        self.hfirst_lock = !self.hfirst_lock;
        self.set_status(if self.hfirst_lock {
            "h-first lock: on"
        } else {
            "h-first lock: off"
        });
    }

    pub fn clear_search(&mut self) {
        self.palette_search.clear();
        self.search_focused = false;
        self.palette_scroll = 0;
    }

    pub fn push_search(&mut self, c: char) {
        if !c.is_control() {
            self.palette_search.push(c);
            self.palette_scroll = 0;
        }
    }

    pub fn pop_search(&mut self) {
        self.palette_search.pop();
        self.palette_scroll = 0;
    }

    /// Scroll the palette grid by `dir` rows. `cols`/`visible` describe the
    /// on-screen grid (row count = ceil(items / cols)); the scroll clamps so
    /// the last content row stays reachable without scrolling into the void.
    pub fn scroll_palette(&mut self, dir: i32, cols: usize, visible: usize) {
        let len = self.palette_visible_count();
        let total_rows = len.div_ceil(cols.max(1)).max(1);
        let max = total_rows.saturating_sub(visible.max(1));
        let next = self.palette_scroll as i32 + dir;
        self.palette_scroll = next.clamp(0, max as i32) as usize;
    }

    pub fn cycle_box_style(&mut self) {
        self.box_style = box_style_next(self.box_style);
        self.set_status(format!("box style: {}", box_style_label(self.box_style)));
    }

    pub fn toggle_arrow(&mut self) {
        self.arrow = !self.arrow;
        self.set_status(if self.arrow {
            "arrowheads: on"
        } else {
            "arrowheads: off"
        });
    }

    pub fn toggle_preview(&mut self) {
        self.preview_dark = !self.preview_dark;
        self.doc.preview_dark = self.preview_dark;
        self.set_status(if self.preview_dark {
            "preview: dark"
        } else {
            "preview: light"
        });
    }

    /// Cycle the foreground pot through ANSI slots 0–15 (a non-slot pot
    /// resets into the ANSI cycle at 0).
    pub fn cycle_fg(&mut self) {
        let next = match self.fg {
            PaintColor::Ansi(i) if !self.fg_empty => (i + 1) % 16,
            _ => 0,
        };
        self.fg_empty = false;
        self.fg = PaintColor::Ansi(next);
        self.set_status(format!("fg: {}", self.fg_label()));
    }

    /// Cycle the background pot `None → Ansi(0..15) → None` (a truecolor
    /// pot steps to `None`, the end of the cycle).
    pub fn cycle_bg(&mut self) {
        self.bg = match self.bg {
            None => Some(PaintColor::Ansi(0)),
            Some(PaintColor::Ansi(i)) if i >= 15 => None,
            Some(PaintColor::Ansi(i)) => Some(PaintColor::Ansi(i + 1)),
            _ => None,
        };
        self.set_status(format!("bg: {}", self.bg_label()));
    }

    pub fn set_tool(&mut self, t: Tool) {
        // Any explicit selection leaves picker-focus mode and drops the
        // sticky gesture locks (they belong to their tool).
        self.tools_focused = false;
        self.square_lock = false;
        self.hfirst_lock = false;
        if self.tool == t {
            return;
        }
        // Switching away from text commits the live session.
        if self.tool == Tool::Text && self.text_start.is_some() {
            self.commit_text();
        } else if self.drawing {
            self.scratch.clear();
            self.anchor = None;
            self.drawing = false;
        }
        // Leaving the selection tools drops the selection and every entity
        // gesture; switching between Select and Move keeps it.
        let was_selection = matches!(self.tool, Tool::Select | Tool::Move);
        let is_selection = matches!(t, Tool::Select | Tool::Move);
        if was_selection && !is_selection {
            self.clear_selection_state();
        }
        // Any in-progress gesture never survives a tool switch.
        self.select_drag = None;
        self.sel_at_press = None;
        self.gesture_sel = None;
        self.pending_widget = None;
        self.tool = t;
        self.set_status(format!("tool: {}", t.label()));
    }

    /// Cycle the active tool through the rail's tool rows (`keys::NextTool`).
    pub fn cycle_tool(&mut self, dir: i32) {
        let tools: Vec<Tool> = PickerRow::ROWS
            .iter()
            .filter_map(|r| match r {
                PickerRow::Tool(t) => Some(*t),
                _ => None,
            })
            .collect();
        if tools.is_empty() {
            return;
        }
        let n = tools.len() as i32;
        let cur = tools.iter().position(|t| *t == self.tool).unwrap_or(0) as i32;
        let next = (cur + dir).rem_euclid(n) as usize;
        self.set_tool(tools[next]);
    }

    /// Drop the live selection, its widget back-ref, and any pending entity
    /// gesture. Used on tool change and when another tool takes over.
    fn clear_selection_state(&mut self) {
        self.history.clear_selection();
        self.selected_widget = None;
        self.select_drag = None;
        self.sel_at_press = None;
        self.gesture_sel = None;
        self.clear_cell_selection();
    }

    /// Drop the exact-cell multi-selection (a plain rect selection is
    /// unaffected).
    fn clear_cell_selection(&mut self) {
        self.sel_cells = None;
        self.sel_widgets.clear();
    }

    /// Non-transparent active-layer cells inside `r`.
    fn content_cells_in(&self, r: &Rect) -> Vec<((i32, i32), Cell)> {
        self.doc
            .active_layer()
            .entries()
            .filter(|((x, y), c)| !c.is_transparent() && r.contains(*x, *y))
            .collect()
    }

    /// Cells of the current selection for an exact-content move: the
    /// accumulated multi-select set, or the active-layer content inside the
    /// live selection rect.
    fn selected_content_cells(&self) -> Vec<((i32, i32), Cell)> {
        if let Some(cells) = &self.sel_cells {
            let layer = self.doc.active_layer();
            return cells
                .iter()
                .filter_map(|&(x, y)| layer.get(x, y).map(|c| ((x, y), c)))
                .collect();
        }
        self.history
            .selection()
            .map(|r| self.content_cells_in(&r))
            .unwrap_or_default()
    }

    /// Seed cell set for a Shift-add: the existing multi-selection, or the
    /// active-layer content inside the live selection rect.
    fn selection_seed_cells(&self) -> HashSet<(i32, i32)> {
        if let Some(cells) = &self.sel_cells {
            return cells.clone();
        }
        self.history
            .selection()
            .map(|r| {
                self.content_cells_in(&r)
                    .into_iter()
                    .map(|(p, _)| p)
                    .collect()
            })
            .unwrap_or_default()
    }

    /// Recompute the selection bbox from `sel_cells` and store it. Clears a
    /// multi-selection that has become empty.
    fn refresh_selection_bbox(&mut self) {
        let Some(cells) = &self.sel_cells else {
            return;
        };
        let (mut x0, mut y0, mut x1, mut y1) =
            (i32::MAX, i32::MAX, i32::MIN, i32::MIN);
        for &(x, y) in cells {
            x0 = x0.min(x);
            y0 = y0.min(y);
            x1 = x1.max(x);
            y1 = y1.max(y);
        }
        if x0 <= x1 && y0 <= y1 {
            self.history.set_selection(Some(Rect::from_points(x0, y0, x1, y1)));
        } else {
            self.clear_cell_selection();
            self.history.clear_selection();
        }
    }

    /// Abort any in-progress canvas gesture. Modal dialogs swallow the
    /// mouse-up, so the gesture must be cancelled when a dialog opens or it
    /// would hijack the next press.
    fn cancel_active_gesture(&mut self) {
        self.scratch.clear();
        self.select_drag = None;
        self.sel_at_press = None;
        self.gesture_sel = None;
        self.anchor = None;
        self.drawing = false;
        self.right_drawing = false;
        self.scroll_drag = None;
        self.pan_anchor = None;
    }

    pub fn set_active_layer(&mut self, idx: usize) {
        if self.doc.set_active(idx) {
            // A selection (and especially a multi-select cell set) is tied to
            // the layer it was made on; drop it rather than let it drift.
            self.clear_selection_state();
            self.set_status(format!("layer: {}", self.doc.layers[idx].name));
        }
    }

    pub fn cycle_layer(&mut self, dir: i32) {
        let n = self.doc.layers.len() as i32;
        if n == 0 {
            return;
        }
        let next = (self.doc.active as i32 + dir).rem_euclid(n) as usize;
        self.set_active_layer(next);
    }

    pub fn toggle_layer_visible(&mut self, idx: usize) {
        let (name, visible) = match self.doc.layers.get_mut(idx) {
            Some(nl) => {
                nl.visible = !nl.visible;
                (nl.name.clone(), nl.visible)
            }
            None => return,
        };
        self.set_status(format!(
            "layer {} {}",
            name,
            if visible { "shown" } else { "hidden" }
        ));
    }

    /// True for the bottom layer (index 0, the `Background`): it can
    /// neither be renamed nor deleted, so the stack never empties and
    /// the base paint surface always exists.
    pub fn is_protected_layer(&self, idx: usize) -> bool {
        idx == 0
    }

    /// Add a layer on top (`Layer N`, smallest unused N), visible, and
    /// make it active. One undo entry.
    pub fn add_layer(&mut self) {
        let mut n = 1u32;
        let name = loop {
            let cand = format!("Layer {n}");
            if !self.doc.layers.iter().any(|l| l.name == cand) {
                break cand;
            }
            n += 1;
        };
        let before = (self.doc.layers.clone(), self.doc.active);
        self.doc.layers.push(omaframe::model::NamedLayer {
            name: name.clone(),
            visible: true,
            layer: Layer::new(),
        });
        self.doc.active = self.doc.layers.len() - 1;
        // The selection belongs to the layer it was made on.
        self.clear_selection_state();
        self.pending_delete_layer = None;
        self.pending_delete_at = None;
        self.history.commit_structure(&mut self.doc, before.0, before.1, None);
        self.dirty = true;
        self.set_status(format!("layer added: {name}"));
    }

    /// Move the active layer one step in the stack. `dir > 0` moves it up
    /// (drawn later); `dir < 0` down. The protected bottom layer never moves
    /// and nothing swaps past it. One undo entry; false when it is a no-op.
    pub fn move_active_layer(&mut self, dir: i32) -> bool {
        if dir == 0 || self.doc.layers.len() < 2 {
            return false;
        }
        let idx = self.doc.active;
        if self.is_protected_layer(idx) {
            return false;
        }
        let target = if dir > 0 {
            idx.checked_add(1).filter(|t| *t < self.doc.layers.len())
        } else {
            idx.checked_sub(1).filter(|t| *t >= 1)
        };
        let Some(target) = target else {
            return false;
        };
        let before = (self.doc.layers.clone(), self.doc.active);
        self.doc.layers.swap(idx, target);
        self.doc.active = target;
        if self.pending_delete_layer == Some(idx) {
            self.pending_delete_layer = Some(target);
        }
        self.history
            .commit_structure(&mut self.doc, before.0, before.1, None);
        self.dirty = true;
        self.set_status(format!(
            "layer moved {}",
            if dir > 0 { "up" } else { "down" }
        ));
        true
    }

    /// Click the red x on a layer row: first click arms, second click on
    /// the same row deletes. Returns true when a delete happened. A stale
    /// arm (older than [`DELETE_ARM_TIMEOUT_MS`]) counts as a fresh
    /// first click. The bottom layer is protected; deleting a sole layer
    /// is refused. Active falls back to the topmost layer. One undo entry.
    pub fn arm_or_delete_layer(&mut self, idx: usize) -> bool {
        if idx >= self.doc.layers.len() || self.is_protected_layer(idx) {
            self.pending_delete_layer = None;
            self.pending_delete_at = None;
            return false;
        }
        // Stale arm? Re-arm from scratch (the lit x already reverted).
        if self.pending_delete_layer == Some(idx)
            && self
                .pending_delete_at
                .is_some_and(|t| t.elapsed().as_millis() < DELETE_ARM_TIMEOUT_MS)
        {
            self.pending_delete_layer = None;
            self.pending_delete_at = None;
            let before = (self.doc.layers.clone(), self.doc.active);
            self.doc.layers.remove(idx);
            if self.doc.layers.is_empty() {
                // Unreachable (index 0 is protected, so len >= 1 always has
                // a survivor) — restore rather than break the invariant.
                self.doc.layers = before.0;
                return false;
            }
            let top = self.doc.layers.len() - 1;
            if self.doc.active >= self.doc.layers.len() {
                self.doc.active = top;
            } else if self.doc.active > idx {
                self.doc.active -= 1;
            }
            self.clear_selection_state();
            self.history.commit_structure(&mut self.doc, before.0, before.1, None);
            self.dirty = true;
            self.set_status("layer deleted");
            return true;
        }
        self.pending_delete_layer = Some(idx);
        self.pending_delete_at = Some(Instant::now());
        self.set_status(format!(
            "delete layer '{}'? click x again to confirm",
            self.doc.layers[idx].name
        ));
        false
    }

    /// Revert a stale delete arm (called every event-loop tick so the lit
    /// x goes out on its own after [`DELETE_ARM_TIMEOUT_MS`]).
    pub fn expire_delete_arm(&mut self) {
        if self
            .pending_delete_at
            .is_some_and(|t| t.elapsed().as_millis() >= DELETE_ARM_TIMEOUT_MS)
        {
            self.pending_delete_layer = None;
            self.pending_delete_at = None;
        }
    }

    /// Clamp a stored scroll offset after moving it `dir` rows. `visible` is
    /// the on-screen row count, so the last content row stays reachable.
    fn scroll_rows(scroll: &mut usize, dir: i32, total_rows: usize, visible: usize) {
        let max = total_rows.saturating_sub(visible.max(1));
        let next = *scroll as i32 + dir;
        *scroll = next.clamp(0, max as i32) as usize;
    }

    /// Scroll the layers list; `total_rows` includes the add row.
    pub fn scroll_layers(&mut self, dir: i32, total_rows: usize, visible: usize) {
        Self::scroll_rows(&mut self.layers_scroll, dir, total_rows, visible);
    }

    pub fn scroll_tools(&mut self, dir: i32, total_rows: usize, visible: usize) {
        Self::scroll_rows(&mut self.tools_scroll, dir, total_rows, visible);
    }

    pub fn scroll_widgets(&mut self, dir: i32, total_rows: usize, visible: usize) {
        Self::scroll_rows(&mut self.widgets_scroll, dir, total_rows, visible);
    }

    /// Begin an inline rename from a double-click. False on the
    /// protected bottom layer (or a bad index): nothing starts.
    pub fn start_layer_rename(&mut self, idx: usize) -> bool {
        if idx >= self.doc.layers.len() || self.is_protected_layer(idx) {
            return false;
        }
        self.pending_delete_layer = None;
        self.pending_delete_at = None;
        self.renaming_layer = Some((idx, self.doc.layers[idx].name.clone()));
        true
    }

    /// True while a layer rename is capturing keys.
    pub fn is_renaming_layer(&self) -> bool {
        self.renaming_layer.is_some()
    }

    /// Type into the rename buffer (control chars ignored, cap 32).
    pub fn rename_push(&mut self, c: char) {
        if let Some((_, buf)) = self.renaming_layer.as_mut() {
            if !c.is_control() && buf.len() < 32 {
                buf.push(c);
            }
        }
    }

    /// Delete the last rename-buffer char.
    pub fn rename_pop(&mut self) {
        if let Some((_, buf)) = self.renaming_layer.as_mut() {
            buf.pop();
        }
    }

    /// Commit the rename (blank names cancel instead). One undo entry.
    /// Returns true when a rename happened.
    pub fn commit_layer_rename(&mut self) -> bool {
        let Some((idx, buf)) = self.renaming_layer.take() else {
            return false;
        };
        let name = buf.trim().to_string();
        if name.is_empty() || idx >= self.doc.layers.len() || self.is_protected_layer(idx) {
            return false;
        }
        if self.doc.layers[idx].name == name {
            return false;
        }
        let before = (self.doc.layers.clone(), self.doc.active);
        self.doc.layers[idx].name = name;
        self.history.commit_structure(&mut self.doc, before.0, before.1, None);
        self.dirty = true;
        self.set_status("layer renamed");
        true
    }

    /// Dismiss the rename without applying.
    pub fn cancel_layer_rename(&mut self) {
        self.renaming_layer = None;
    }

    // --- undo / save ---

    pub fn undo(&mut self) {
        // A live session is an uncommitted edit: commit it first so Ctrl-Z
        // undoes the text itself, not an earlier entry under its preview.
        self.commit_text();
        // A restored selection bbox cannot be trusted to match the stale
        // multi-select cell set; drop it.
        self.clear_cell_selection();
        if self.history.undo(&mut self.doc) {
            self.dirty = true;
            self.set_status("undo");
        } else {
            self.set_status("nothing to undo");
        }
    }

    pub fn redo(&mut self) {
        // Never replay an entry under a live text preview.
        self.commit_text();
        self.clear_cell_selection();
        if self.history.redo(&mut self.doc) {
            self.dirty = true;
            self.set_status("redo");
        } else {
            self.set_status("nothing to redo");
        }
    }

    /// Mark `path` saved: clean, remember its folder, report it.
    fn mark_saved(&mut self, path: &std::path::Path) {
        self.dirty = false;
        let abs = self.absolutize(path);
        if let Some(parent) = abs.parent() {
            let parent = parent.to_path_buf();
            self.remember_dir(&parent);
        }
        self.set_status(format!("saved {}", path.display()));
    }

    /// Explicit save (Ctrl-S): writes to the bound path, or opens a SaveAs
    /// dialog when pathless (returns false in that case).
    pub fn save(&mut self) -> bool {
        let Some(path) = self.file_path.clone() else {
            self.open_save_as_dialog();
            return false;
        };
        match omaframe::model::save_file(&self.doc, &path) {
            Ok(()) => {
                self.mark_saved(&path);
                true
            }
            Err(e) => {
                self.set_status(format!("save failed: {e}"));
                false
            }
        }
    }

    /// Quit guard: clean docs quit immediately; dirty docs park a
    /// Save / Discard / Cancel choice in the dialog chrome (no silent
    /// autosave, no silent loss).
    pub fn request_quit(&mut self) {
        // Typed-but-uncommitted text is unsaved work: commit it so the
        // guard sees it instead of quitting over the preview.
        self.commit_text();
        if !self.dirty && !self.options.confirm_quit {
            self.should_quit = true;
            return;
        }
        self.unsaved = Some(AfterSave::Quit);
    }

    // --- colors panel (direct fg/bg pots) ---

    /// Set the foreground pot (left-click a swatch or a truecolor pick).
    pub fn set_fg(&mut self, fg: PaintColor) {
        self.fg = fg;
        self.fg_empty = false;
        self.set_status(format!("fg: {}", self.fg_label()));
    }

    /// Left-click the colors-panel empty row: the fg pot is empty.
    pub fn set_fg_empty(&mut self) {
        self.fg_empty = true;
        self.set_status("fg: empty");
    }

    /// Set the background pot (right-click a swatch). `None` = transparent.
    pub fn set_bg(&mut self, bg: Option<PaintColor>) {
        self.bg = bg;
        self.set_status(format!("bg: {}", self.bg_label()));
    }

    /// Scroll the colors list; `total_rows` covers ANSI slots, group headers
    /// and bonus palettes (the caller computes it).
    pub fn scroll_colors(&mut self, dir: i32, total_rows: usize, visible: usize) {
        Self::scroll_rows(&mut self.colors_scroll, dir, total_rows, visible);
    }

    // --- menu file ops + file dialog ---

    /// Expand `~` and relative paths against the current directory.
    /// Only a lone `~` or a `~/...` prefix expands to `$HOME`; other
    /// `~user/...` forms are returned verbatim (no other-user lookup).
    pub fn expand_path(raw: &str) -> PathBuf {
        let s = raw.trim();
        if s == "~" {
            if let Ok(home) = std::env::var("HOME") {
                return PathBuf::from(home);
            }
        } else if let Some(rest) = s.strip_prefix("~/") {
            if let Ok(home) = std::env::var("HOME") {
                return PathBuf::from(home).join(rest.trim_start_matches('/'));
            }
        }
        PathBuf::from(s)
    }

    /// Own config dir (`~/.config/omaframe`, `XDG_CONFIG_HOME`-aware).
    fn config_dir() -> Option<PathBuf> {
        std::env::var("XDG_CONFIG_HOME")
            .ok()
            .map(PathBuf::from)
            .or_else(|| {
                std::env::var("HOME")
                    .ok()
                    .map(|h| PathBuf::from(h).join(".config"))
            })
            .map(|d| d.join("omaframe"))
    }

    fn lastdir_file() -> Option<PathBuf> {
        Self::config_dir().map(|d| d.join("lastdir"))
    }

    fn read_lastdir() -> Option<PathBuf> {
        let p = Self::lastdir_file()?;
        let s = std::fs::read_to_string(p).ok()?;
        let dir = PathBuf::from(s.trim());
        dir.is_dir().then_some(dir)
    }

    fn write_lastdir(dir: &std::path::Path) {
        if let Some(f) = Self::lastdir_file() {
            if let Some(parent) = f.parent() {
                let _ = std::fs::create_dir_all(parent);
            }
            let _ = std::fs::write(f, dir.to_string_lossy().as_bytes());
        }
    }

    /// Make `path` absolute against the startup cwd (CLI/relative paths
    /// stay valid no matter where dialogs navigate afterwards).
    fn absolutize(&self, path: &std::path::Path) -> PathBuf {
        if path.is_absolute() {
            return path.to_path_buf();
        }
        if let Some(base) = self
            .startup_dir
            .clone()
            .or_else(|| std::env::current_dir().ok())
        {
            return base.join(path);
        }
        path.to_path_buf()
    }

    /// Remember a directory for future dialogs (this session + persisted).
    fn remember_dir(&mut self, dir: &std::path::Path) {
        if dir.as_os_str().is_empty() || !dir.is_dir() {
            return;
        }
        let dir = dir.to_path_buf();
        self.session_dir = Some(dir.clone());
        self.last_dir = Some(dir.clone());
        Self::write_lastdir(&dir);
    }

    /// Dialog start dir: the bound file's parent (absolutized), else the
    /// directory used earlier this session, else the startup cwd, else the
    /// persisted last dir, else `~/Documents` or `~`, else `.`.
    fn dialog_start_dir(&self) -> PathBuf {
        let bound = self.file_path.as_ref().and_then(|p| {
            let abs = self.absolutize(p);
            abs.parent()
                .filter(|p| !p.as_os_str().is_empty() && p.is_dir())
                .map(std::path::Path::to_path_buf)
        });
        bound
            .or_else(|| self.session_dir.clone().filter(|d| d.is_dir()))
            .or_else(|| self.startup_dir.clone().filter(|d| d.is_dir()))
            .or_else(|| std::env::current_dir().ok().filter(|d| d.is_dir()))
            .or_else(|| self.last_dir.clone().filter(|d| d.is_dir()))
            .or_else(|| {
                std::env::var("HOME").ok().map(|home| {
                    let docs = PathBuf::from(&home).join("Documents");
                    if docs.is_dir() {
                        docs
                    } else {
                        PathBuf::from(home)
                    }
                })
            })
            .unwrap_or_else(|| PathBuf::from("."))
    }

    /// SaveAs filename: the bound file's actual name when bound (so a
    /// SaveAs on `concepts/tool_picker.oframe` proposes that, not
    /// `untitled.oframe`), else `<doc name>.oframe`.
    fn save_dialog_filename(&self) -> String {
        if let Some(p) = &self.file_path {
            if let Some(name) = p.file_name().and_then(|n| n.to_str()) {
                if !name.is_empty() {
                    return name.to_string();
                }
            }
        }
        format!("{}.oframe", self.doc.name)
    }

    /// Menu → Load: dirty work parks a Save / Discard / Cancel choice first;
    /// clean docs open the Load dialog directly.
    pub fn open_load_dialog(&mut self) {
        // A live text session is unsaved work: commit before the gesture
        // cancel wipes its preview.
        self.commit_text();
        self.cancel_active_gesture();
        if self.dirty {
            self.unsaved = Some(AfterSave::Load);
            return;
        }
        self.open_load_dialog_now();
    }

    /// Open the Load picker without the dirty guard; the discard path has
    /// already accepted losing the current document.
    fn open_load_dialog_now(&mut self) {
        let start = self.dialog_start_dir();
        self.pending_overwrite = None;
        self.file_dialog = Some(FileDialog::new(
            DialogMode::Open,
            DialogPurpose::Load,
            start,
        ));
        self.set_status("load: pick a .oframe file");
    }

    /// Menu → New: dirty work parks a Save / Discard / Cancel choice in
    /// the dialog chrome first; clean docs blank immediately.
    pub fn new_file_request(&mut self) {
        self.commit_text();
        if self.dirty {
            self.unsaved = Some(AfterSave::New);
            return;
        }
        self.new_blank();
    }

    /// Fresh blank 80×24 canvas: unbound (save later via Save/SaveAs),
    /// clean, cursor home, no selection.
    pub fn new_blank(&mut self) {
        self.doc = Document::new("untitled", 80, 24);
        self.preview_dark = self.doc.preview_dark;
        self.palette_tab = palette_tab_index(&self.doc.palette_tab);
        self.history = History::new();
        self.scratch.clear();
        self.cursor = (0, 0);
        self.viewport = (0, 0);
        self.palette_scroll = 0;
        self.file_path = None;
        self.dirty = false;
        self.selected_widget = None;
        self.select_drag = None;
        self.sel_at_press = None;
        self.clear_cell_selection();
        self.gesture_sel = None;
        self.anchor = None;
        self.drawing = false;
        self.right_drawing = false;
        self.scroll_drag = None;
        self.set_status("new blank canvas");
    }

    /// Open the SaveAs dialog (re-bind the current document on confirm).
    /// Never clears [`Self::after_save`]: a pathless Save choice chains
    /// through here and resumes afterwards.
    pub fn open_save_as_dialog(&mut self) {
        // Commit typed text before the gesture cancel clears its preview.
        self.commit_text();
        self.cancel_active_gesture();
        let start = self.dialog_start_dir();
        let mut d = FileDialog::new(DialogMode::Save, DialogPurpose::SaveAs, start);
        d.filename = self.save_dialog_filename();
        // Prefilled name edits from the end (append/trim-then-type).
        d.filename_cursor_end();
        self.file_dialog = Some(d);
        self.set_status("save as: pick a folder + name");
    }

    /// Menu → Load / dialog Load confirm: replaces the document on success,
    /// keeps the old one + status on failure. Binds the absolute path and
    /// remembers its folder for future dialogs.
    pub fn load_file_path(&mut self, path: PathBuf) -> bool {
        let abs = self.absolutize(&path);
        match omaframe::model::load_file(&abs) {
            Ok(doc) => {
                self.preview_dark = doc.preview_dark;
                self.palette_tab = palette_tab_index(&doc.palette_tab);
                self.doc = doc;
                self.file_path = Some(abs.clone());
                if let Some(parent) = abs.parent() {
                    let parent = parent.to_path_buf();
                    self.remember_dir(&parent);
                }
                self.history = History::new();
                self.scratch.clear();
                self.selected_widget = None;
                self.select_drag = None;
                self.sel_at_press = None;
                self.clear_cell_selection();
                self.gesture_sel = None;
                self.cursor = (0, 0);
                self.viewport = (0, 0);
                self.palette_scroll = 0;
                self.dirty = false;
                self.set_status(format!("loaded {}", abs.display()));
                true
            }
            Err(e) => {
                self.set_status(format!("load failed: {e}"));
                false
            }
        }
    }

    /// Save under a new path (dialog SaveAs confirm) and bind it.
    pub fn save_as_path(&mut self, path: PathBuf) -> bool {
        let abs = self.absolutize(&path);
        match omaframe::model::save_file(&self.doc, &abs) {
            Ok(()) => {
                self.file_path = Some(abs.clone());
                self.mark_saved(&abs);
                true
            }
            Err(e) => {
                self.set_status(format!("save failed: {e}"));
                false
            }
        }
    }

    /// Menu → Save: normal save, or a SaveAs dialog when pathless.
    pub fn menu_save(&mut self) {
        if self.file_path.is_some() {
            self.save();
        } else {
            self.open_save_as_dialog();
        }
    }

    /// Whether the overwrite guard is armed for the dialog's live target
    /// (pending path equals the confirm path). Changing the target disarms
    /// the display without touching the stored path.
    pub fn overwrite_armed(&self) -> Option<PathBuf> {
        let dlg = self.file_dialog.as_ref()?;
        if dlg.purpose != DialogPurpose::SaveAs {
            return None;
        }
        let path = dlg.confirm_path()?;
        if self.pending_overwrite.as_ref() == Some(&path) {
            Some(path)
        } else {
            None
        }
    }

    /// Unpark the intent behind the unsaved-work choice: Load re-enters
    /// the (now clean or saved) Load path, New blanks, Quit quits.
    fn finish_after_save(&mut self, next: AfterSave) {
        match next {
            AfterSave::Load => self.open_load_dialog(),
            AfterSave::New => self.new_blank(),
            AfterSave::Quit => {
                self.should_quit = true;
            }
        }
    }

    /// Unsaved choice → Save: bound docs save in place; pathless docs chain
    /// through SaveAs and resume the parked intent on confirm.
    pub fn unsaved_save(&mut self) {
        let Some(next) = self.unsaved else {
            return;
        };
        let Some(path) = self.file_path.clone() else {
            self.unsaved = None;
            self.after_save = Some(next);
            self.open_save_as_dialog();
            return;
        };
        match omaframe::model::save_file(&self.doc, &path) {
            Ok(()) => {
                self.mark_saved(&path);
                self.unsaved = None;
                self.after_save = None;
                self.finish_after_save(next);
            }
            Err(e) => {
                // No error row in the modal: reroute to SaveAs so the user
                // can pick a working path; `after_save` keeps the intent.
                self.unsaved = None;
                self.after_save = Some(next);
                self.set_status(format!("save failed: {e}"));
                self.open_save_as_dialog();
            }
        }
    }

    /// Unsaved choice → Discard: run the intent. The document stays marked
    /// dirty until the replacement is installed, so cancelling a follow-up
    /// dialog cannot leave unsaved work looking clean.
    pub fn unsaved_discard(&mut self) {
        let Some(next) = self.unsaved else {
            return;
        };
        self.unsaved = None;
        self.after_save = None;
        self.pending_overwrite = None;
        self.set_status("discarded unsaved changes");
        match next {
            // Bypass the dirty guard: the discard already accepted the loss.
            AfterSave::Load => self.open_load_dialog_now(),
            other => self.finish_after_save(other),
        }
    }

    /// Unsaved choice → Cancel: stay exactly where we were.
    pub fn unsaved_cancel(&mut self) {
        self.unsaved = None;
        self.set_status("cancelled");
    }

    /// Confirm the open dialog. SaveAs onto an existing file needs two
    /// consecutive confirms (overwrite guard). Success closes the dialog and
    /// resumes any parked intent; a failure stays in the dialog's error line.
    pub fn dialog_confirm(&mut self) {
        let Some(dlg) = self.file_dialog.as_ref() else {
            return;
        };
        let purpose = dlg.purpose;
        let Some(path) = dlg.confirm_path() else {
            let hint = match purpose {
                DialogPurpose::Load => "load: pick a .oframe file to open",
                _ => "save: type a file name to save",
            };
            // Inline first (there is no status line to host it); status
            // mirrors it for headless callers.
            if let Some(d) = self.file_dialog.as_mut() {
                d.error = Some(hint.to_string());
            }
            self.set_status(hint);
            return;
        };
        if purpose == DialogPurpose::SaveAs
            && path.exists()
            && self.pending_overwrite.as_ref() != Some(&path)
        {
            self.pending_overwrite = Some(path);
            self.set_status("exists — Enter again to overwrite");
            return;
        }
        self.pending_overwrite = None;
        let ok = match purpose {
            DialogPurpose::Load => self.load_file_path(path),
            DialogPurpose::SaveAs => self.save_as_path(path),
        };
        if ok {
            if let Some(dlg) = self.file_dialog.as_ref() {
                let cwd = dlg.cwd.clone();
                self.remember_dir(&cwd);
            }
            self.file_dialog = None;
            if let Some(next) = self.after_save.take() {
                self.finish_after_save(next);
            }
        } else if let Some(d) = self.file_dialog.as_mut() {
            d.error = Some(self.status_msg.clone());
        }
    }

    /// Dismiss the open dialog (no action). Also drops the overwrite arm
    /// and any chained SaveAs return — cancelling the chain cancels the
    /// whole intent, never half of it.
    pub fn dialog_cancel(&mut self) {
        self.pending_overwrite = None;
        self.after_save = None;
        self.file_dialog = None;
        self.set_status("cancelled");
    }

    pub fn dialog_move_selection(&mut self, dir: i32) {
        if let Some(d) = self.file_dialog.as_mut() {
            d.move_selection(dir);
        }
    }

    /// Wheel stepping: clamps instead of wrapping.
    pub fn dialog_move_selection_clamped(&mut self, dir: i32) {
        if let Some(d) = self.file_dialog.as_mut() {
            d.move_selection_clamped(dir);
        }
    }

    pub fn dialog_path_editing(&self) -> bool {
        self.file_dialog.as_ref().is_some_and(|d| d.path_editing())
    }

    pub fn dialog_path_begin(&mut self, append: Option<char>) {
        if let Some(d) = self.file_dialog.as_mut() {
            d.path_begin(append);
        }
    }

    pub fn dialog_path_insert(&mut self, c: char) {
        if let Some(d) = self.file_dialog.as_mut() {
            d.path_insert(c);
        }
    }

    pub fn dialog_path_backspace(&mut self) {
        if let Some(d) = self.file_dialog.as_mut() {
            d.path_backspace();
        }
    }

    pub fn dialog_path_delete(&mut self) {
        if let Some(d) = self.file_dialog.as_mut() {
            d.path_delete();
        }
    }

    pub fn dialog_path_move(&mut self, dir: i32) {
        if let Some(d) = self.file_dialog.as_mut() {
            d.path_move_cursor(dir);
        }
    }

    pub fn dialog_path_home(&mut self) {
        if let Some(d) = self.file_dialog.as_mut() {
            d.path_cursor_home();
        }
    }

    pub fn dialog_path_end(&mut self) {
        if let Some(d) = self.file_dialog.as_mut() {
            d.path_cursor_end();
        }
    }

    pub fn dialog_path_cancel(&mut self) {
        if let Some(d) = self.file_dialog.as_mut() {
            d.path_cancel();
        }
    }

    /// Resolve the edited path. True when an existing file was selected in
    /// an Open picker, so the caller confirms to load it.
    pub fn dialog_path_commit(&mut self) -> bool {
        self.file_dialog
            .as_mut()
            .is_some_and(|d| d.path_commit())
    }

    pub fn dialog_path_tab(&mut self) {
        if let Some(d) = self.file_dialog.as_mut() {
            d.path_accept_completion();
        }
    }

    pub fn dialog_type(&mut self, c: char) {
        if let Some(d) = self.file_dialog.as_mut() {
            d.type_char(c);
        }
    }

    pub fn dialog_backspace(&mut self) {
        if let Some(d) = self.file_dialog.as_mut() {
            d.backspace();
        }
    }

    pub fn dialog_delete_char(&mut self) {
        if let Some(d) = self.file_dialog.as_mut() {
            d.delete_char();
        }
    }

    pub fn dialog_cursor_move(&mut self, dir: i32) {
        if let Some(d) = self.file_dialog.as_mut() {
            d.move_filename_cursor(dir);
        }
    }

    pub fn dialog_cursor_home(&mut self) {
        if let Some(d) = self.file_dialog.as_mut() {
            d.filename_cursor_home();
        }
    }

    pub fn dialog_cursor_end(&mut self) {
        if let Some(d) = self.file_dialog.as_mut() {
            d.filename_cursor_end();
        }
    }

    /// Descend into the selected folder; a file selected in Open mode
    /// confirms immediately.
    pub fn dialog_enter(&mut self) {
        let confirm_now = match self.file_dialog.as_mut() {
            Some(d) => {
                d.enter_selected();
                d.mode == DialogMode::Open && d.confirm_path().is_some()
            }
            None => return,
        };
        if confirm_now {
            self.dialog_confirm();
        }
    }

    pub fn dialog_up(&mut self) {
        if let Some(d) = self.file_dialog.as_mut() {
            d.go_up();
        }
    }

    pub fn dialog_goto_sidebar(&mut self, i: usize) {
        let path = self
            .file_dialog
            .as_ref()
            .and_then(|d| d.sidebar.get(i))
            .map(|(_, _, p)| p.clone());
        if let Some(p) = path {
            if let Some(d) = self.file_dialog.as_mut() {
                d.goto(p);
            }
        }
    }

    pub fn dialog_make_folder(&mut self) {
        if let Some(d) = self.file_dialog.as_mut() {
            d.make_folder();
        }
    }

    // --- shift-constrain helpers ---

    /// Square constraint, anchor corner fixed: expand the shorter axis away
    /// from the anchor.
    pub fn constrain_square_anchor(
        anchor: (i32, i32),
        cur: (i32, i32),
    ) -> (i32, i32) {
        let dx = cur.0 - anchor.0;
        let dy = cur.1 - anchor.1;
        let side = dx.abs().max(dy.abs());
        let nx = anchor.0 + side * dx.signum();
        let ny = anchor.1 + side * dy.signum();
        (nx, ny)
    }

    /// Square constraint around a fixed corner: expand the shorter axis.
    /// Unlike the draw-tool [`App::constrain_square_anchor`], an on-axis
    /// drag (delta 0) grows in the positive direction instead of collapsing
    /// to a line, so resize never produces a zero-area rect.
    fn square_from_corner(
        start: &Rect,
        corner: Handle,
        cur: (i32, i32),
    ) -> (i32, i32) {
        let (fx, fy) = corner.opposite_corner(start);
        Self::square_from_fixed((fx, fy), cur)
    }

    fn square_from_fixed(fixed: (i32, i32), cur: (i32, i32)) -> (i32, i32) {
        let dx = cur.0 - fixed.0;
        let dy = cur.1 - fixed.1;
        let side = dx.abs().max(dy.abs());
        let sx = if dx == 0 { 1 } else { dx.signum() };
        let sy = if dy == 0 { 1 } else { dy.signum() };
        (
            fixed.0.saturating_add(side.saturating_mul(sx)),
            fixed.1.saturating_add(side.saturating_mul(sy)),
        )
    }

    fn resolve_guard(&self, x: i32, y: i32) -> (i32, i32) {
        if x > 0 && self.doc.is_continuation(x, y) {
            (x - 1, y)
        } else {
            (x, y)
        }
    }

    /// Paint for a redrawn line run: the old run's own colors (tip cell,
    /// else first live stale cell), falling back to the pots. Keeps tip
    /// reshapes from recoloring existing art into whatever the pots
    /// happen to hold.
    fn reshape_paint(
        &self,
        tip: (i32, i32),
        cells: &[(i32, i32)],
    ) -> (PaintColor, Option<PaintColor>, bool, bool) {
        let layer = &self.doc.layers[self.doc.active].layer;
        if let Some(c) = layer.get(tip.0, tip.1) {
            return (c.fg, c.bg, c.bold, c.italic);
        }
        for (x, y) in cells {
            if let Some(c) = layer.get(*x, *y) {
                return (c.fg, c.bg, c.bold, c.italic);
            }
        }
        (self.ink(), self.bg.clone(), false, false)
    }

    /// Recolor every painted (non-transparent) cell of a scratch patch
    /// in place. Markers pass through as erasures.
    fn recolor_patch(
        patch: &mut Layer,
        fg: &PaintColor,
        bg: &Option<PaintColor>,
        bold: bool,
        italic: bool,
    ) {
        for ((x, y), c) in patch.entries().collect::<Vec<_>>() {
            if c.is_transparent() {
                continue;
            }
            patch.set(x, y, Cell::styled(c.ch, fg.clone(), bg.clone(), bold, italic));
        }
    }

    /// Recolor a `draw_*` patch (placeholder `DRAW_FG` cells) to the fg/bg
    /// pots; transparent markers pass through as erasures. Takes the patch
    /// by reference (hot path per gesture update; avoids moving the
    /// caller's layer).
    fn tint(&self, layer: &Layer) -> Layer {
        if layer.is_empty() {
            return Layer::new();
        }
        let entries: Vec<((i32, i32), Cell)> = layer.entries().collect();
        let mut tinted = Layer::new();
        for ((x, y), c) in entries {
            if c.is_transparent() {
                tinted.set(x, y, Cell::erased());
            } else {
                tinted.set(x, y, Cell::new(c.ch, self.ink(), self.bg.clone()));
            }
        }
        tinted
    }

    fn arrowhead_for(x0: i32, y0: i32, x1: i32, y1: i32, horizontal_first: bool) -> &'static str {
        if x0 == x1 {
            if y1 < y0 {
                "▲"
            } else {
                "▼"
            }
        } else if y0 == y1 {
            if x1 < x0 { "◄" } else { "►" }
        } else if horizontal_first {
            if y1 < y0 { "▲" } else { "▼" }
        } else if x1 < x0 {
            "◄"
        } else {
            "►"
        }
    }

    // --- gestures ---

    // --- widgets ---

    /// Topmost widget entity containing `(x, y)`, if any.
    pub fn widget_at(&self, x: i32, y: i32) -> Option<usize> {
        // `Rect::contains` is i64-based, so a crafted huge rect cannot wrap.
        self.doc
            .widgets
            .iter()
            .rposition(|w| w.rect.contains(x, y))
    }

    /// The selected widget, when the live selection is exactly its rect.
    fn selected_widget_for(&self, sel: &Rect) -> Option<usize> {
        self.selected_widget.filter(|idx| {
            self.doc
                .widgets
                .get(*idx)
                .is_some_and(|w| w.rect == *sel)
        })
    }

    /// Palette label → catalog kind + optional style. The Widgets panel
    /// lists state variants (`button-focused`, `radio-on`) that the catalog
    /// models as styles of one kind (`assets/widgets.toml`).
    fn widget_variant(label: &str) -> Option<(&str, Option<&str>)> {
        let mapped = match label {
            "button-focused" => Some(("button", Some("focused"))),
            "radio-on" => Some(("radio", Some("on"))),
            "radio-off" => Some(("radio", Some("off"))),
            "checkbox-on" => Some(("checkbox", Some("checked"))),
            "checkbox-off" => Some(("checkbox", Some("unchecked"))),
            _ => None,
        };
        mapped.or_else(|| omaframe::widgets::spec(label).map(|_| (label, None)))
    }

    /// Armed kind's catalog name (variants resolve to their base kind).
    fn widget_base(label: &str) -> &str {
        Self::widget_variant(label).map(|(k, _)| k).unwrap_or(label)
    }

    /// Stamp rect for an anchor→cursor drag: a click falls back to the
    /// catalog default size, and the result grows right/down to the kind's
    /// minimum (a 2×1 panel would bake a broken widget).
    fn stamp_rect(anchor: (i32, i32), cursor: (i32, i32), label: &str) -> Rect {
        let kind = Self::widget_base(label);
        let mut r = Rect::from_points(anchor.0, anchor.1, cursor.0, cursor.1);
        if r.w <= 1 && r.h <= 1 {
            if let Some(spec) = omaframe::widgets::spec(kind) {
                r = Rect::new(anchor.0, anchor.1, spec.default_w, spec.default_h);
            }
        }
        let (min_w, min_h) = omaframe::widgets::min_size(kind);
        r.w = r.w.max(min_w);
        r.h = r.h.max(min_h);
        r
    }

    /// Arm a widget kind from the Widgets tab: the next canvas drag stamps
    /// it (click = default size). Shift keeps it armed for repeats.
    pub fn arm_widget(&mut self, kind: &str) {
        if Self::widget_variant(kind).is_none() {
            // Never leave a previous kind armed behind a failed lookup.
            self.pending_widget = None;
            self.set_status(format!("widget '{kind}': unknown kind"));
            return;
        }
        self.pending_widget = Some(kind.to_string());
        self.set_status(format!(
            "widget '{kind}': drag on canvas to stamp (Shift keeps it armed)"
        ));
    }

    /// Begin a widget stamp drag at a document cell. `keep_armed` (Shift)
    /// leaves the kind armed for another stamp.
    pub fn start_stamp(&mut self, x: i32, y: i32, keep_armed: bool) {
        let Some(kind) = self.pending_widget.clone() else {
            return;
        };
        if !keep_armed {
            self.pending_widget = None;
        }
        let (x, y) = self.resolve_guard(x, y);
        self.cursor = (x, y);
        self.clamp_cursor();
        // Snapshot the selection for the stamp's undo entry.
        self.gesture_sel = self.history.selection();
        self.anchor = Some((x, y));
        self.drawing = true;
        self.scratch.clear();
        self.select_drag = Some(SelectDrag::Stamp { kind });
        self.history.clear_selection();
        self.clear_cell_selection();
        self.selected_widget = None;
        self.update_stamp(x, y);
    }

    /// Rebuild the stamp preview for `kind` over the anchor→cursor rect.
    /// Clicks (1×1) fall back to the catalog default size.
    fn update_stamp(&mut self, x: i32, y: i32) {
        let Some(SelectDrag::Stamp { kind }) = self.select_drag.clone() else {
            return;
        };
        let Some(a) = self.anchor else { return };
        self.cursor = (x, y);
        let r = Self::stamp_rect(a, (x, y), &kind);
        self.scratch = self.bake_widget_layer(&kind, &r);
    }

    /// Bake a palette label into a scratch layer over `r` with the current
    /// pots. Variants bake their base kind in the mapped style.
    fn bake_widget_layer(&self, label: &str, r: &Rect) -> Layer {
        let Some((kind, style)) = Self::widget_variant(label) else {
            return Layer::new();
        };
        let spec = match omaframe::widgets::spec(kind) {
            Some(s) => s,
            None => return Layer::new(),
        };
        let style = style
            .map(str::to_string)
            .or_else(|| spec.styles.first().cloned())
            .unwrap_or_default();
        let baked = omaframe::widgets::bake(
            kind,
            r.w,
            r.h,
            &spec.label,
            &style,
            self.ink(),
            self.bg.clone(),
        )
        .unwrap_or_default();
        let mut layer = Layer::new();
        for ((dx, dy), cell) in baked {
            layer.set(r.x + dx, r.y + dy, cell);
        }
        layer
    }

    /// Outline style for resizing the live selection as a drawn box: the
    /// detected box must equal `sel` and carry a known style (mixed-style
    /// outlines fall back to rubber-adjust). Stateless re-detection, so
    /// undo/redo can never strand a resize on a vanished box.
    fn box_style_at(
        &self,
        layer_idx: usize,
        sel: &Rect,
        x: i32,
        y: i32,
    ) -> Option<draw::BoxStyle> {
        let layer = &self.doc.layers.get(layer_idx)?.layer;
        let hit = entity::find_box(layer, x, y)?;
        if hit.rect == *sel {
            hit.style
        } else {
            None
        }
    }

    /// Tight bbox of a cell list (words are single-row runs; the rect is
    /// what the selection layer stores).
    fn cells_bbox(cells: &[(i32, i32)]) -> Rect {
        let Some(first) = cells.first().copied() else {
            return Rect::new(0, 0, 1, 1);
        };
        let (mut x0, mut y0, mut x1, mut y1) = (first.0, first.1, first.0, first.1);
        for &(x, y) in &cells[1..] {
            x0 = x0.min(x);
            y0 = y0.min(y);
            x1 = x1.max(x);
            y1 = y1.max(y);
        }
        Rect::from_points(x0, y0, x1, y1)
    }

    /// Preview layer for resizing widget `idx` to `r` (own colors, never the
    /// pots — resize must not recolor).
    fn bake_widget_preview(&self, idx: usize, r: &Rect) -> Layer {
        let (kind, label, style, fg, bg) = match self.doc.widgets.get(idx) {
            Some(w) => {
                let (fg, bg) = self.widget_colors(idx);
                (w.kind.clone(), w.label.clone(), w.style.clone(), fg, bg)
            }
            None => return Layer::new(),
        };
        let baked = omaframe::widgets::bake(&kind, r.w, r.h, &label, &style, fg, bg)
            .unwrap_or_default();
        let mut layer = Layer::new();
        for ((dx, dy), cell) in baked {
            layer.set(r.x + dx, r.y + dy, cell);
        }
        layer
    }

    /// Commit a finished stamp: one undo entry for cells + widget entity.
    /// An empty bake pushes nothing (no cell-less entity, no undo entry).
    fn commit_stamp(&mut self, palette: String, r: Rect) {
        let Some((kind, style)) = Self::widget_variant(&palette) else {
            self.set_status(format!("widget '{palette}': unknown kind"));
            return;
        };
        let Some(spec) = omaframe::widgets::spec(kind) else {
            self.set_status(format!("widget '{palette}': unknown kind"));
            return;
        };
        let patch = self.bake_widget_layer(&palette, &r);
        if patch.is_empty() {
            self.set_status(format!("widget '{palette}': nothing to stamp"));
            return;
        }
        let style = style
            .map(str::to_string)
            .or_else(|| spec.styles.first().cloned())
            .unwrap_or_default();
        let widgets_before = Some(self.doc.widgets.clone());
        let rect = Rect::new(r.x, r.y, r.w.max(1), r.h.max(1));
        self.doc.widgets.push(Widget {
            kind: kind.to_string(),
            rect,
            label: spec.label.clone(),
            style,
        });
        let idx = self.doc.widgets.len() - 1;
        let layer_idx = self.doc.active;
        if self.history.commit_full(
            &mut self.doc,
            layer_idx,
            &patch,
            self.gesture_sel,
            widgets_before,
        ) {
            self.dirty = true;
        }
        self.history.set_selection(Some(rect));
        self.selected_widget = Some(idx);
        self.set_status(format!("stamped {kind} {}x{}", rect.w, rect.h));
    }

    /// Non-transparent active-layer cells of the widget's current bake, used
    /// to erase exactly the widget on move/resize.
    fn widget_baked_cells(&self, idx: usize) -> Vec<((i32, i32), Cell)> {
        let Some(w) = self.doc.widgets.get(idx) else {
            return Vec::new();
        };
        // Guard crafted/huge widget rects: never scan an unbounded area.
        if w.rect.w > MAX_WIDGET_SPAN || w.rect.h > MAX_WIDGET_SPAN {
            return Vec::new();
        }
        let layer = self.doc.active_layer();
        let mut out = Vec::new();
        let x1 = w.rect.right();
        let y1 = w.rect.bottom();
        let mut y = w.rect.y;
        while y <= y1 {
            let mut x = w.rect.x;
            while x <= x1 {
                if let Some(c) = layer.get(x, y) {
                    out.push(((x, y), c));
                }
                if x == i32::MAX {
                    break;
                }
                x += 1;
            }
            if y == i32::MAX {
                break;
            }
            y += 1;
        }
        out
    }

    /// Drop widget entities whose painted cells `patch` erases entirely.
    /// Returns the pre-prune list for the undo entry (`None` when nothing
    /// was removed). Cell-less entities and crafted huge rects are kept.
    fn prune_erased_widgets(&mut self, patch: &Layer) -> Option<Vec<Widget>> {
        if self.doc.widgets.is_empty() {
            return None;
        }
        let mut kept: Vec<Widget> = Vec::with_capacity(self.doc.widgets.len());
        let mut removed = false;
        for idx in 0..self.doc.widgets.len() {
            let cells = self.widget_baked_cells(idx);
            let gone = !cells.is_empty()
                && cells.iter().all(|((x, y), _)| {
                    patch
                        .get_raw(*x, *y)
                        .is_some_and(|p| p.is_transparent())
                });
            if gone {
                removed = true;
            } else {
                kept.push(self.doc.widgets[idx].clone());
            }
        }
        if !removed {
            return None;
        }
        // Entity indices shifted: selections backed by them are stale.
        self.selected_widget = None;
        self.sel_widgets.clear();
        Some(std::mem::replace(&mut self.doc.widgets, kept))
    }

    /// Colors for re-baking widget `idx`: first baked cell's pots, else the
    /// current pots.
    fn widget_colors(&self, idx: usize) -> (PaintColor, Option<PaintColor>) {
        if let Some((_, c)) = self.widget_baked_cells(idx).into_iter().next() {
            (c.fg, c.bg)
        } else {
            (self.ink(), self.bg.clone())
        }
    }

    /// Begin a canvas drag at `(x, y)`: anchor it, mark drawing, drop any
    /// stale preview.
    fn begin_canvas_drag(&mut self, x: i32, y: i32) {
        self.anchor = Some((x, y));
        self.drawing = true;
        self.scratch.clear();
    }

    /// Select `r` as a plain rect entity selection (not a cell set).
    fn select_rect(&mut self, r: Rect) {
        self.history.set_selection(Some(r));
        self.clear_cell_selection();
        self.sel_at_press = Some(r);
    }

    /// Snap a patch against the active layer.
    fn snap_active(&self, patch: &mut Layer) {
        draw::snap_patch(&self.doc, self.doc.active, patch);
    }

    /// Begin a left-drag gesture at a document cell.
    pub fn start_stroke(&mut self, x: i32, y: i32, shift: bool) {
        self.pending_delete_layer = None;
        self.pending_delete_at = None;
        let (x, y) = self.resolve_guard(x, y);
        self.cursor = (x, y);
        self.clamp_cursor();
        // Snapshot the selection for the undo entry (restored on undo).
        self.gesture_sel = self.history.selection();
        match self.tool {
            Tool::Move | Tool::Select => {
                // Detection is stateless (re-run per press), so undo/redo
                // cannot strand an entity.
                self.begin_entity_press(x, y, shift);
            }
            Tool::Text => {
                // A new click commits the pending session rather than
                // silently discarding typed cells.
                self.commit_text();
                self.scratch.clear();
                self.text_buffer.clear();
                self.text_start = Some(self.cursor);
                self.anchor = None;
                self.drawing = false;
                self.set_status("text: type, Enter commits, Esc commits, Shift+Enter newline");
            }

            Tool::Pan => {
                // Pan works in screen coords, so there is nothing to anchor
                // on the document grid.
                self.anchor = None;
                self.drawing = false;
            }
            Tool::Fill => {
                // Click-only: one fill, one undo entry; dragging does nothing.
                self.anchor = None;
                self.drawing = false;
                self.flood_fill(x, y);
            }
            Tool::Dropper => {
                // Click-only fg pick: no commit, no gesture, no tool switch.
                self.anchor = None;
                self.drawing = false;
                self.pick_fg_at(x, y);
            }
            _ => {
                // Paint the anchor immediately so a single click leaves a
                // mark; shape previews that are legitimately empty (1×1 box)
                // stay empty.
                self.begin_canvas_drag(x, y);
                self.update_stroke(x, y, shift);
            }
        }
    }

    /// Shared Move/Select press dispatch. Detection order:
    /// handle → Shift-add → widget → inside-selection move → line tip →
    /// word → box → line body → rubber-band.
    ///
    /// A handle press starts an explicit resize drag, so it can never be
    /// mistaken for a move by the inside-selection check.
    fn begin_entity_press(&mut self, x: i32, y: i32, shift: bool) {
        let layer_idx = self.doc.active;
        self.sel_at_press = self.history.selection();
        self.selected_widget = self
            .sel_at_press
            .as_ref()
            .and_then(|r| self.selected_widget_for(r));

        if let Some(sel) = self.sel_at_press {
            if self.sel_cells.is_some() {
                // Multi-selection: its bbox corners are pinned by selected
                // cells, so handles are not offered; fall through to move.
            } else if let Some(h) = Handle::at(&sel, x, y) {
                // Widget corner: resize the entity.
                if h.is_corner() {
                    if let Some(idx) = self.selected_widget {
                        if let Some(start) = self.doc.widgets.get(idx).map(|w| w.rect) {
                            self.begin_canvas_drag(x, y);
                            self.select_drag = Some(SelectDrag::ResizeWidget {
                                idx,
                                corner: h,
                                start,
                                current: start,
                            });
                            self.set_status("resize: drag a corner");
                            return;
                        }
                        self.selected_widget = None;
                    }
                }
                // Only widgets resize by their corners; an edge-handle press
                // on a widget (1-tall rects always have one) falls through to
                // the body-move path rather than rubber-adjusting.
                if self.selected_widget.is_none() {
                    // Detected drawn box with a known outline style: rebake.
                    if let Some(style) = self.box_style_at(layer_idx, &sel, x, y) {
                        self.begin_canvas_drag(x, y);
                        self.select_drag = Some(SelectDrag::ResizeBox {
                            corner: h,
                            start: sel,
                            style,
                            current: sel,
                        });
                        self.set_status("resize: drag a handle");
                        return;
                    }
                    // Plain selection: rubber-adjust the selection rectangle.
                    self.begin_canvas_drag(x, y);
                    self.clear_cell_selection();
                    self.select_drag = Some(SelectDrag::ResizeSel {
                        corner: h,
                        start: sel,
                        current: sel,
                    });
                    self.set_status("resize selection: drag a handle");
                    return;
                }
            }
        }

        // Shift-click adds an entity (widget/word/box) to the current
        // selection. Handles above already returned, so Shift still
        // square-constrains a handle resize.
        if shift {
            let mut added_widget: Option<usize> = None;
            let cells: Option<Vec<(i32, i32)>> = if let Some(idx) = self.widget_at(x, y) {
                added_widget = Some(idx);
                Some(
                    self.widget_baked_cells(idx)
                        .into_iter()
                        .map(|((cx, cy), _)| (cx, cy))
                        .collect(),
                )
            } else {
                let layer = &self.doc.layers[layer_idx].layer;
                if let Some(word) = entity::detect_word(layer, x, y) {
                    Some(word)
                } else {
                    entity::find_box(layer, x, y)
                        .map(|hit| entity::cells_in_box(layer, &hit.rect))
                }
            };
            if let Some(cells) = cells.filter(|c| !c.is_empty()) {
                let mut acc = self.selection_seed_cells();
                acc.extend(cells);
                self.sel_cells = Some(acc);
                if let Some(idx) = added_widget {
                    if !self.sel_widgets.contains(&idx) {
                        self.sel_widgets.push(idx);
                    }
                }
                self.refresh_selection_bbox();
                self.selected_widget = None;
                self.sel_at_press = self.history.selection();
                self.begin_canvas_drag(x, y);
                self.set_status("added to selection");
                return;
            }
        }

        // Widget body next: a widget is an explicit entity and its baked
        // cells (`[X]`, a divider run, a panel outline) must not be
        // re-detected as a word/box/line. Checking it before the
        // inside-selection move means clicking an overlapping widget
        // selects that widget rather than dragging the older selection.
        if let Some(idx) = self.widget_at(x, y) {
            let Some((rect, kind)) = self
                .doc
                .widgets
                .get(idx)
                .map(|w| (w.rect, w.kind.clone()))
            else {
                return;
            };
            self.select_rect(rect);
            self.selected_widget = Some(idx);
            self.begin_canvas_drag(x, y);
            self.set_status(format!(
                "widget '{kind}' selected: drag to move, corners resize"
            ));
            return;
        }

        // Inside the live selection: pending move, confirmed once the
        // cursor leaves the press cell.
        if let Some(sel) = self.sel_at_press {
            if sel.contains(x, y) {
                let widget = self.selected_widget;
                self.begin_canvas_drag(x, y);
                self.select_drag = Some(SelectDrag::Move {
                    origin: sel,
                    grab_dx: x - sel.x,
                    grab_dy: y - sel.y,
                    moved: false,
                    widget,
                });
                return;
            }
        }

        // Line tip (arrows included): reshape from the traced anchor.
        let tip_hit = {
            let layer = &self.doc.layers[layer_idx].layer;
            entity::detect_line_tip(layer, x, y).map(|hit| {
                let cells = entity::tip_cells(layer, x, y);
                (hit, cells)
            })
        };
        if let Some((hit, cells)) = tip_hit {
            self.begin_canvas_drag(x, y);
            self.select_drag = Some(SelectDrag::Tip {
                tip: hit.tip,
                anchor: hit.anchor,
                cells,
                arrow: hit.arrow.is_some(),
            });
            self.set_status("line tip: drag to reshape");
            return;
        }

        // Word of text, including a lone glyph: select it, drag to move.
        let word = {
            let layer = &self.doc.layers[layer_idx].layer;
            entity::detect_word(layer, x, y)
        };
        if let Some(cells) = word {
            let r = Self::cells_bbox(&cells);
            self.select_rect(r);
            self.selected_widget = None;
            self.begin_canvas_drag(x, y);
            self.set_status("word: drag to move");
            return;
        }

        // Drawn box, border or (empty) interior: select the entity. A
        // follow-up drag moves it with attached-line reflow.
        let box_hit = {
            let layer = &self.doc.layers[layer_idx].layer;
            entity::find_box(layer, x, y)
        };
        if let Some(hit) = box_hit {
            self.select_rect(hit.rect);
            self.selected_widget = None;
            self.begin_canvas_drag(x, y);
            self.set_status("box: drag to move, handles resize");
            return;
        }

        // Free line body: perpendicular slide.
        let run = {
            let layer = &self.doc.layers[layer_idx].layer;
            entity::trace_line_run(layer, x, y)
        };
        if let Some(run) = run {
            self.begin_canvas_drag(x, y);
            self.clear_cell_selection();
            self.select_drag = Some(SelectDrag::MoveLine { run, moved: false });
            self.set_status("line: drag to slide");
            return;
        }

        // Plain content under Move/Select: rubber-band.
        self.selected_widget = None;
        self.sel_at_press = None;
        self.clear_cell_selection();
        self.begin_canvas_drag(x, y);
    }

    /// Extend the live gesture. Shape previews rebuild from anchor+cursor;
    /// pencil dabs accumulate.
    pub fn update_stroke(&mut self, x: i32, y: i32, shift: bool) {
        let (x, y) = self.resolve_guard(x, y);
        self.cursor = (x, y);
        // No clamp here: drawing off-grid is legal and the viewport clips at
        // render. The keyboard cursor stays clamped in `move_cursor`.
        let Some(a) = self.anchor else {
            return;
        };
        if !self.drawing {
            return;
        }
        // A stamp bypasses the active tool: it is armed from the Widgets
        // panel under any tool.
        if matches!(self.select_drag, Some(SelectDrag::Stamp { .. })) {
            self.update_stamp(x, y);
            return;
        }
        match self.tool {
            Tool::Pencil => {
                let dab = draw::paint_cells(&[(x, y)], &self.ch, self.ink(), self.bg.clone());
                self.scratch.set_from(&dab);
            }
            Tool::Erase => {
                // Single-cell eraser dabs accumulate across the drag; the
                // committed gesture becomes one undo entry and runs the
                // junction unsnap pass.
                let mut dab = Layer::new();
                dab.set(x, y, Cell::erased());
                self.scratch.set_from(&dab);
            }
            Tool::Color => {
                // Recolor dab: paints the pots onto the cell under the
                // cursor without touching its glyph. Lower-layer content is
                // stamped up with the new colors so what you see is what
                // paints.
                if let Some(dab) = self.recolor_dab(x, y) {
                    self.scratch.set_from(&dab);
                }
            }
            Tool::Box => {
                // Shift (where the terminal passes it) or the sticky
                // square lock constrains to squares, anchor fixed.
                let c = if shift || self.square_lock {
                    Self::constrain_square_anchor(a, (x, y))
                } else {
                    (x, y)
                };
                let r = Rect::from_points(a.0, a.1, c.0, c.1);
                let mut patch = self.tint(&draw::draw_box(r, self.box_style));
                self.snap_active(&mut patch);
                self.scratch = patch;
            }
            Tool::Line => {
                // Shift flips the bend axis (where the terminal passes it);
                // the sticky h-first lock does the same without a modifier.
                // Default draws vertical first.
                let horizontal_first = shift || self.hfirst_lock;
                let mut patch = self.tint(&draw::draw_line(a.0, a.1, x, y, horizontal_first));
                if self.arrow {
                    let head = Self::arrowhead_for(a.0, a.1, x, y, horizontal_first);
                    patch.set(x, y, Cell::new(head, self.ink(), self.bg.clone()));
                }
                // Outline style shapes the line: rounded bends or hollow
                // double runs. Junction tables only know light corners, so
                // snapped junctions stay sharp.
                match self.box_style {
                    draw::BoxStyle::Rounded => Self::round_corners(&mut patch),
                    draw::BoxStyle::Double => Self::hollow_runs(&mut patch),
                    _ => {}
                }
                self.snap_active(&mut patch);
                self.scratch = patch;
            }
            Tool::Move | Tool::Select => {
                // Active entity drag: update its preview.
                if self.select_drag.is_some() {
                    self.update_select_drag(x, y, shift);
                    return;
                }
                // A press selected an entity (box/word/widget): leaving the
                // press cell begins a move — a reflow move when the press
                // re-detects the selected box, a plain block move otherwise.
                if let Some(origin) = self.sel_at_press {
                    if let Some(a) = self.anchor {
                        if (x, y) != a && origin.contains(a.0, a.1) {
                            let widget = self.selected_widget;
                            let mut began = false;
                            if widget.is_none() {
                                let layer_idx = self.doc.active;
                                let box_hit = {
                                    let layer = &self.doc.layers[layer_idx].layer;
                                    entity::find_box(layer, a.0, a.1)
                                };
                                if box_hit.is_some_and(|hit| hit.rect == origin) {
                                    let attachments = {
                                        let layer =
                                            &self.doc.layers[layer_idx].layer;
                                        entity::trace_box_attachments(layer, &origin)
                                    };
                                    self.select_drag = Some(SelectDrag::MoveBox {
                                        origin,
                                        grab_dx: a.0 - origin.x,
                                        grab_dy: a.1 - origin.y,
                                        moved: false,
                                        attachments,
                                    });
                                    began = true;
                                }
                            }
                            if !began {
                                self.select_drag = Some(SelectDrag::Move {
                                    origin,
                                    grab_dx: a.0 - origin.x,
                                    grab_dy: a.1 - origin.y,
                                    moved: false,
                                    widget,
                                });
                            }
                            self.update_select_drag(x, y, shift);
                            return;
                        }
                    }
                    return; // entity selected, no drag yet
                }
                // Rubber-band update.
                let r = Rect::from_points(a.0, a.1, x, y);
                self.history.set_selection(Some(r));
                let verb = if self.tool == Tool::Move { "move" } else { "select" };
                self.set_status(format!("{verb} {}x{}", r.w, r.h));
            }
            Tool::Fill | Tool::Dropper | Tool::Text | Tool::Pan => {}
        }
    }

    /// Rewrite light line glyphs to their double counterparts (Hollow
    /// style). Only the gesture's own glyphs remap; later junctions stay
    /// light.
    fn hollow_runs(patch: &mut Layer) {
        for ((x, y), c) in patch.entries().collect::<Vec<_>>() {
            let hollow = match c.ch.as_str() {
                "─" => "═",
                "│" => "║",
                "┌" => "╔",
                "┐" => "╗",
                "┘" => "╝",
                "└" => "╚",
                _ => continue,
            };
            patch.set(
                x,
                y,
                Cell::styled(hollow, c.fg.clone(), c.bg.clone(), c.bold, c.italic),
            );
        }
    }

    /// Rewrite sharp corners to their rounded counterparts (Round style).
    /// Junctions added later by snapping stay sharp.
    fn round_corners(patch: &mut Layer) {
        for ((x, y), c) in patch.entries().collect::<Vec<_>>() {
            let rounded = match c.ch.as_str() {
                "┌" => "╭",
                "┐" => "╮",
                "┘" => "╯",
                "└" => "╰",
                _ => continue,
            };
            patch.set(
                x,
                y,
                Cell::styled(rounded, c.fg.clone(), c.bg.clone(), c.bold, c.italic),
            );
        }
    }

    /// One recolor dab for the Color tool: the active-layer cell recolored,
    /// composed lower-layer content stamped up with the pots, or — over
    /// empty space — a full block in the pots (a space cell is transparent
    /// whatever its colors). Existing modifiers ride along; new blocks have
    /// none.
    fn recolor_dab(&self, x: i32, y: i32) -> Option<Layer> {
        let idx = self.doc.active;
        let active = self.doc.layers.get(idx)?.layer.get(x, y);
        let mut dab = Layer::new();
        if let Some(c) = active {
            dab.set(
                x,
                y,
                Cell::styled(c.ch.clone(), self.ink(), self.bg.clone(), c.bold, c.italic),
            );
            return Some(dab);
        }
        if let Some(composed) = self.doc.compose(&self.scratch, x, y) {
            dab.set(
                x,
                y,
                Cell::styled(
                    composed.ch.clone(),
                    self.ink(),
                    self.bg.clone(),
                    composed.bold,
                    composed.italic,
                ),
            );
            return Some(dab);
        }
        dab.set(
            x,
            y,
            Cell::styled("█", self.ink(), self.bg.clone(), false, false),
        );
        Some(dab)
    }

    /// Flood-fill cap: a single fill never paints more than this many cells,
    /// so a pick on a huge empty canvas cannot run away.
    const MAX_FILL_CELLS: usize = 20_000;

    /// Fill bucket: connected empty space (clamped to the visible viewport)
    /// or connected same-color content takes the pots. Commits one undo entry
    /// immediately; an empty result commits nothing.
    pub fn flood_fill(&mut self, x: i32, y: i32) {
        let (x, y) = self.resolve_guard(x, y);
        let (ox, oy) = self.viewport;
        let (vw, vh) = self.visible;
        let x1 = ox.saturating_add(vw.max(1));
        let y1 = oy.saturating_add(vh.max(1));
        if x < ox || x >= x1 || y < oy || y >= y1 {
            self.set_status("fill: outside the viewport");
            return;
        }
        let seed = self.doc.compose(&self.scratch, x, y);
        let same_fg = seed.as_ref().map(|c| c.fg.clone());
        let same_ch = seed.as_ref().map(|c| c.ch.clone());
        let seed_border = seed
            .as_ref()
            .is_some_and(|c| entity::is_border_glyph(&c.ch));
        // Text seeds fill whole words: any same-fg, non-border content
        // matches (word bounds are spaces, empties, and borders).
        let seed_is_text = seed
            .as_ref()
            .is_some_and(|c| !entity::is_border_glyph(&c.ch));
        let mut patch = Layer::new();
        let mut stack = vec![(x, y)];
        let mut seen = std::collections::HashSet::new();
        while let Some((cx, cy)) = stack.pop() {
            if cx < ox || cx >= x1 || cy < oy || cy >= y1 {
                continue;
            }
            if !seen.insert((cx, cy)) {
                continue;
            }
            if patch.len() >= Self::MAX_FILL_CELLS {
                break;
            }
            let cur = self.doc.compose(&self.scratch, cx, cy);
            let hit = match (&cur, &same_fg) {
                (None, None) => true,
                (Some(c), Some(fg)) => {
                    c.fg == *fg
                        && (Some(&c.ch) == same_ch.as_ref()
                            || (seed_border && entity::is_border_glyph(&c.ch))
                            || (seed_is_text && !entity::is_border_glyph(&c.ch)))
                }
                _ => false,
            };
            if !hit {
                continue;
            }
            // Content keeps its glyph (recolored); empties take a full
            // block (a space cell is transparent no matter its colors,
            // so the bucket needs a cell-sized swatch to land paint).
            let (glyph, bold, italic) = match &cur {
                Some(c) => (c.ch.clone(), c.bold, c.italic),
                None => ("█".to_string(), false, false),
            };
            patch.set(
                cx,
                cy,
                Cell::styled(glyph, self.ink(), self.bg.clone(), bold, italic),
            );
            stack.push((cx + 1, cy));
            stack.push((cx - 1, cy));
            stack.push((cx, cy + 1));
            stack.push((cx, cy - 1));
        }
        if patch.is_empty() {
            self.set_status("fill: nothing to fill");
            return;
        }
        let n = patch.len();
        self.history.set_pending_selection(self.gesture_sel);
        if self.history.commit(&mut self.doc, &patch) {
            self.dirty = true;
            self.set_status(format!("fill: {n} cells"));
        }
    }

    /// Short label for a paint color in statuses (`7`, `red`, `#rrggbb`).
    fn paint_label(p: &PaintColor) -> String {
        match p {
            PaintColor::Ansi(i) => i.to_string(),
            PaintColor::Theme(name) => name.clone(),
            rgb => rgb.to_hex(),
        }
    }

    /// Dropper pick: copy the committed cell's fg+bg into the pots verbatim
    /// (transparent bg included). Never paints, commits, or switches tools;
    /// false over empty space (pots untouched).
    pub fn pick_at(&mut self, x: i32, y: i32) -> bool {
        let (x, y) = self.resolve_guard(x, y);
        match self.doc.cell(x, y) {
            Some(c) => {
                self.fg = c.fg;
                self.fg_empty = false;
                self.bg = c.bg;
                let bg = self.bg_label();
                self.set_status(format!(
                    "picked '{}' fg {} bg {bg}",
                    self.ch_name(&c.ch),
                    Self::paint_label(&self.fg)
                ));
                true
            }
            None => {
                self.set_status("dropper: empty");
                false
            }
        }
    }

    /// Pencil right-click pick: the cell's character into the pencil, pots
    /// untouched.
    pub fn pick_char_at(&mut self, x: i32, y: i32) -> bool {
        let (x, y) = self.resolve_guard(x, y);
        match self.doc.cell(x, y) {
            Some(c) => {
                self.ch = c.ch.clone();
                self.set_status(format!("picked '{}' char", self.ch_name(&c.ch)));
                true
            }
            None => {
                self.set_status("pick: empty");
                false
            }
        }
    }

    /// Dropper left-click pick: the cell's fg into the fg pot (bg pot
    /// and pencil char untouched).
    pub fn pick_fg_at(&mut self, x: i32, y: i32) -> bool {
        let (x, y) = self.resolve_guard(x, y);
        match self.doc.cell(x, y) {
            Some(c) => {
                self.fg = c.fg;
                self.fg_empty = false;
                self.set_status(format!(
                    "picked '{}' fg {}",
                    self.ch_name(&c.ch),
                    Self::paint_label(&self.fg)
                ));
                true
            }
            None => {
                self.set_status("dropper: empty");
                false
            }
        }
    }

    /// Dropper right-click pick: the cell's bg into the bg pot
    /// (transparent stays transparent; fg pot and pencil untouched).
    pub fn pick_bg_at(&mut self, x: i32, y: i32) -> bool {
        let (x, y) = self.resolve_guard(x, y);
        match self.doc.cell(x, y) {
            Some(c) => {
                self.bg = c.bg;
                let bg = self.bg_label();
                self.set_status(format!("picked '{}' bg {bg}", self.ch_name(&c.ch)));
                true
            }
            None => {
                self.set_status("dropper: empty");
                false
            }
        }
    }

    /// Display name for a picked glyph (control chars become `?`).
    fn ch_name(&self, ch: &str) -> String {
        if ch.chars().any(|c| c.is_control()) {
            return "?".to_string();
        }
        ch.to_string()
    }

    /// Patch for a line-tip reshape to `cur`: the redrawn run in the old
    /// run's own colors, the stale segment erased where uncovered, and the
    /// arrowhead re-pointed. Preview and commit share it so they match.
    fn tip_patch(
        &self,
        tip: (i32, i32),
        anchor: (i32, i32),
        cells: &[(i32, i32)],
        arrow: bool,
        cur: (i32, i32),
    ) -> Layer {
        let mut patch = self.tint(&draw::draw_line(anchor.0, anchor.1, cur.0, cur.1, false));
        let (fg, bg, bold, italic) = self.reshape_paint(tip, cells);
        Self::recolor_patch(&mut patch, &fg, &bg, bold, italic);
        for (sx, sy) in cells {
            if patch.get(*sx, *sy).is_none() {
                patch.set(*sx, *sy, Cell::erased());
            }
        }
        if arrow {
            // The head follows the redrawn line's vertical-first approach.
            let head = Self::arrowhead_for(anchor.0, anchor.1, cur.0, cur.1, false);
            patch.set(cur.0, cur.1, Cell::styled(head, fg, bg, bold, italic));
        }
        self.snap_active(&mut patch);
        patch
    }

    /// Preview layer of the non-transparent cells in `cells`.
    fn paint_preview(cells: impl Iterator<Item = ((i32, i32), Cell)>) -> Layer {
        let mut preview = Layer::new();
        for ((cx, cy), cell) in cells {
            if !cell.is_transparent() {
                preview.set(cx, cy, cell);
            }
        }
        preview
    }

    /// Extend the live entity drag (move / resize / tip / stamp).
    fn update_select_drag(&mut self, x: i32, y: i32, shift: bool) {
        let (x, y) = self.resolve_guard(x, y);
        self.cursor = (x, y);
        let drag = match self.select_drag.clone() {
            Some(d) => d,
            None => return,
        };
        match drag {
            SelectDrag::Move {
                origin,
                grab_dx,
                grab_dy,
                widget,
                ..
            } => {
                let dx = x - (origin.x + grab_dx);
                let dy = y - (origin.y + grab_dy);
                let moved = dx != 0 || dy != 0;
                self.select_drag = Some(SelectDrag::Move {
                    origin,
                    grab_dx,
                    grab_dy,
                    moved,
                    widget,
                });
                if !moved {
                    self.scratch.clear();
                    return;
                }
                // Ghost preview: translated selection cells (the accumulated
                // multi-select set, or the rect contents).
                let mut preview = Layer::new();
                for ((cx, cy), cell) in self.selected_content_cells() {
                    preview.set(
                        cx.saturating_add(dx),
                        cy.saturating_add(dy),
                        cell,
                    );
                }
                self.scratch = preview;
                self.set_status(format!("move {dx:+},{dy:+} · release to drop"));
            }
            SelectDrag::ResizeWidget {
                idx,
                corner,
                start,
                ..
            } => {
                let kind = self
                    .doc
                    .widgets
                    .get(idx)
                    .map(|w| w.kind.clone())
                    .unwrap_or_default();
                let r =
                    Self::widget_resize_rect(&start, &kind, corner, (x, y), shift);
                self.select_drag = Some(SelectDrag::ResizeWidget {
                    idx,
                    corner,
                    start,
                    current: r,
                });
                self.scratch = self.bake_widget_preview(idx, &r);
                self.set_status(format!("resize {}x{}", r.w, r.h));
            }
            SelectDrag::ResizeSel {
                corner,
                start,
                ..
            } => {
                let r = Self::sel_resize_rect(&start, corner, (x, y), shift);
                self.select_drag = Some(SelectDrag::ResizeSel {
                    corner,
                    start,
                    current: r,
                });
                self.history.set_selection(Some(r));
                self.scratch.clear();
                self.set_status(format!("selection {}x{}", r.w, r.h));
            }
            SelectDrag::Tip {
                tip,
                anchor,
                cells,
                arrow,
            } => {
                self.scratch = self.tip_patch(tip, anchor, &cells, arrow, (x, y));
                self.set_status("line tip: release to commit");
            }
            SelectDrag::MoveBox {
                origin,
                grab_dx,
                grab_dy,
                moved: _,
                attachments,
            } => {
                let dx = x - (origin.x + grab_dx);
                let dy = y - (origin.y + grab_dy);
                let moved = dx != 0 || dy != 0;
                self.select_drag = Some(SelectDrag::MoveBox {
                    origin,
                    grab_dx,
                    grab_dy,
                    moved,
                    attachments: attachments.clone(),
                });
                if !moved {
                    self.scratch.clear();
                    return;
                }
                // Ghost preview: moved box content plus reflowed connectors;
                // the origin stays visible until drop.
                let idx = self.doc.active;
                let (box_part, conn_part) = entity::move_box_parts(
                    &self.doc.layers[idx].layer,
                    &origin,
                    &attachments,
                    dx,
                    dy,
                );
                self.scratch = Self::paint_preview(
                    box_part.entries().chain(conn_part.entries()),
                );
                self.set_status(format!("move box {dx:+},{dy:+} · release to drop"));
            }
            SelectDrag::ResizeBox {
                corner,
                start,
                style,
                ..
            } => {
                let r = Self::box_resize_rect(&start, corner, (x, y), shift);
                self.select_drag = Some(SelectDrag::ResizeBox {
                    corner,
                    start,
                    style,
                    current: r,
                });
                let mut patch = self.box_outline_patch(&start, style, &r);
                self.snap_active(&mut patch);
                self.scratch = patch;
                self.set_status(format!("resize {}x{}", r.w, r.h));
            }
            SelectDrag::MoveLine { run, moved: _ } => {
                let (dir, units) = entity::line_drag_delta(&run, (x, y));
                let moved = units != 0;
                self.select_drag = Some(SelectDrag::MoveLine {
                    run: run.clone(),
                    moved,
                });
                if !moved {
                    self.scratch.clear();
                    return;
                }
                let idx = self.doc.active;
                let patch = entity::move_line_patch(
                    &self.doc.layers[idx].layer,
                    &run,
                    dir,
                    units,
                );
                self.scratch = Self::paint_preview(patch.entries());
                self.set_status(format!("slide line {units} · release to drop"));
            }
            SelectDrag::Stamp { .. } => {
                self.update_stamp(x, y);
            }
        }
    }

    /// Release an entity drag: exactly one undo entry per gesture.
    fn end_select_drag(&mut self) {
        let drag = match self.select_drag.take() {
            Some(d) => d,
            None => return,
        };
        self.scratch.clear();
        match drag {
            SelectDrag::Move {
                origin,
                grab_dx,
                grab_dy,
                moved,
                widget,
            } => {
                if !moved {
                    // Click without drag: keep the selection.
                    self.set_status("select: kept");
                    return;
                }
                let dx = self.cursor.0 - (origin.x + grab_dx);
                let dy = self.cursor.1 - (origin.y + grab_dy);
                self.commit_move(origin, dx, dy, widget);
            }
            SelectDrag::ResizeWidget { idx, current, start, .. } => {
                if current == start {
                    self.set_status("resize: unchanged");
                    return;
                }
                self.commit_widget_resize(idx, current);
            }
            SelectDrag::ResizeSel { current, .. } => {
                // Selection-only resize: no content moves, no undo entry.
                self.history.set_selection(Some(current));
                self.set_status(format!("selection {}x{}", current.w, current.h));
            }
            SelectDrag::Tip {
                tip,
                anchor,
                cells,
                arrow,
            } => {
                let cur = self.cursor;
                if cur == tip {
                    self.set_status("line tip: unchanged");
                    return;
                }
                let patch = self.tip_patch(tip, anchor, &cells, arrow, cur);
                self.history.set_pending_selection(self.gesture_sel);
                if self.history.commit(&mut self.doc, &patch) {
                    self.dirty = true;
                }
                self.history.clear_selection();
                self.selected_widget = None;
                self.set_status("line reshaped");
            }
            SelectDrag::MoveBox {
                origin,
                grab_dx,
                grab_dy,
                moved,
                attachments,
            } => {
                if !moved {
                    // Click without drag: keep the selection.
                    self.set_status("grab: kept");
                    return;
                }
                let dx = self.cursor.0 - (origin.x + grab_dx);
                let dy = self.cursor.1 - (origin.y + grab_dy);
                self.commit_move_box(&origin, &attachments, dx, dy);
            }
            SelectDrag::ResizeBox { start, style, current, .. } => {
                if current == start {
                    self.set_status("resize: unchanged");
                    return;
                }
                self.commit_box_resize(&start, style, &current);
            }
            SelectDrag::MoveLine { run, moved } => {
                if !moved {
                    self.set_status("grab: kept");
                    return;
                }
                let (dir, units) = entity::line_drag_delta(
                    &run,
                    (self.cursor.0, self.cursor.1),
                );
                if units == 0 {
                    self.set_status("grab: kept");
                    return;
                }
                let idx = self.doc.active;
                let mut patch = entity::move_line_patch(
                    &self.doc.layers[idx].layer,
                    &run,
                    dir,
                    units,
                );
                self.snap_active(&mut patch);
                self.history.set_pending_selection(self.gesture_sel);
                if self.history.commit(&mut self.doc, &patch) {
                    self.dirty = true;
                }
                // Selection follows the run to its new home.
                let (mut x0, mut y0, mut x1, mut y1) =
                    (i32::MAX, i32::MAX, i32::MIN, i32::MIN);
                for pos in &run.positions {
                    let nx = pos.0.saturating_add(dir.0.saturating_mul(units));
                    let ny = pos.1.saturating_add(dir.1.saturating_mul(units));
                    x0 = x0.min(nx);
                    y0 = y0.min(ny);
                    x1 = x1.max(nx);
                    y1 = y1.max(ny);
                }
                if x0 <= x1 && y0 <= y1 {
                    self.history.set_selection(Some(Rect::from_points(x0, y0, x1, y1)));
                }
                self.set_status(format!("line slid {units}"));
            }
            SelectDrag::Stamp { kind } => {
                let Some(a) = self.anchor else { return };
                let r = Self::stamp_rect(a, (self.cursor.0, self.cursor.1), &kind);
                self.commit_stamp(kind, r);
            }
        }
    }

    /// Resize `start` by dragging `corner` to `cursor`, keeping the opposite
    /// corner/edge fixed. The moving edge is clamped to stay at least
    /// `min_w`/`min_h` cells from the fixed edge, so the fixed corner never
    /// moves and the rect never flips (dragging past it just stops).
    /// `square` expands the shorter axis; `lock_h` pins the vertical span
    /// (single-row widgets). Edge handles only move one axis.
    fn resize_rect_fixed(
        start: &Rect,
        corner: Handle,
        cursor: (i32, i32),
        square: bool,
        min_w: u32,
        min_h: u32,
        lock_h: bool,
    ) -> Rect {
        let (x0, y0) = (start.x, start.y);
        let x1 = start.right();
        let y1 = start.bottom();
        // The corner/edge that stays put: spans must be anchored here, not at
        // the top-left, or W/N/NW/NE/SW handlers move the wrong edge.
        let (fx, fy) = corner.opposite_corner(start);
        let moves_x = corner.is_corner() || matches!(corner, Handle::E | Handle::W);
        // `lock_h` pins single-row widgets vertically but must not lock x.
        let moves_y = !lock_h && (corner.is_corner() || matches!(corner, Handle::N | Handle::S));

        let (mut nx, mut ny) = if square && corner.is_corner() {
            Self::square_from_corner(start, corner, cursor)
        } else {
            cursor
        };

        let min_w = min_w.max(1) as i64;
        let min_h = min_h.max(1) as i64;
        let nxi = nx as i64;
        let nyi = ny as i64;
        match corner {
            Handle::NW => {
                nx = nxi.min(x1 as i64 - (min_w - 1)).max(i32::MIN as i64) as i32;
                ny = nyi.min(y1 as i64 - (min_h - 1)).max(i32::MIN as i64) as i32;
            }
            Handle::NE => {
                nx = nxi.max(x0 as i64 + (min_w - 1)).min(i32::MAX as i64) as i32;
                ny = nyi.min(y1 as i64 - (min_h - 1)).max(i32::MIN as i64) as i32;
            }
            Handle::SE => {
                nx = nxi.max(x0 as i64 + (min_w - 1)).min(i32::MAX as i64) as i32;
                ny = nyi.max(y0 as i64 + (min_h - 1)).min(i32::MAX as i64) as i32;
            }
            Handle::SW => {
                nx = nxi.min(x1 as i64 - (min_w - 1)).max(i32::MIN as i64) as i32;
                ny = nyi.max(y0 as i64 + (min_h - 1)).min(i32::MAX as i64) as i32;
            }
            Handle::N => {
                ny = nyi.min(y1 as i64 - (min_h - 1)).max(i32::MIN as i64) as i32;
            }
            Handle::S => {
                ny = nyi.max(y0 as i64 + (min_h - 1)).min(i32::MAX as i64) as i32;
            }
            Handle::W => {
                nx = nxi.min(x1 as i64 - (min_w - 1)).max(i32::MIN as i64) as i32;
            }
            Handle::E => {
                nx = nxi.max(x0 as i64 + (min_w - 1)).min(i32::MAX as i64) as i32;
            }
        }

        let (mut rx, mut rw) = if moves_x {
            let lo = (fx as i64).min(nx as i64);
            let hi = (fx as i64).max(nx as i64);
            (
                lo as i32,
                (hi - lo + 1).clamp(0, u32::MAX as i64) as u32,
            )
        } else {
            (start.x, start.w)
        };
        let (mut ry, mut rh) = if moves_y {
            let lo = (fy as i64).min(ny as i64);
            let hi = (fy as i64).max(ny as i64);
            (
                lo as i32,
                (hi - lo + 1).clamp(0, u32::MAX as i64) as u32,
            )
        } else {
            (start.y, start.h)
        };
        // Guard against a zero span at the coordinate extremes.
        if rw == 0 {
            rx = fx;
            rw = 1;
        }
        if rh == 0 {
            ry = fy;
            rh = 1;
        }
        Rect::new(rx, ry, rw, rh)
    }

    /// Resize rect for a drawn-box handle drag: corners resize both axes
    /// (shift constrains to square); edge handles resize one axis. Minimum
    /// 2×2 so a rebaked outline keeps its corners.
    fn box_resize_rect(
        start: &Rect,
        corner: Handle,
        cursor: (i32, i32),
        square: bool,
    ) -> Rect {
        Self::resize_rect_fixed(start, corner, cursor, square, 2, 2, false)
    }

    /// Resize rect for a widget handle drag. `shift` square-constrains
    /// corners; single-row kinds lock the vertical span. Minimums come from
    /// the widget catalog so a shrink cannot flatten the widget.
    fn widget_resize_rect(
        start: &Rect,
        kind: &str,
        corner: Handle,
        cursor: (i32, i32),
        square: bool,
    ) -> Rect {
        let (min_w, min_h) = omaframe::widgets::min_size(kind);
        let single_row = omaframe::widgets::spec(kind).is_some_and(|s| s.default_h <= 1);
        Self::resize_rect_fixed(
            start,
            corner,
            cursor,
            square,
            min_w,
            min_h,
            single_row,
        )
    }

    /// Resize rect for the selection itself (rubber-adjust): the selection
    /// can be as small as 1×1 (no content is moved).
    fn sel_resize_rect(
        start: &Rect,
        corner: Handle,
        cursor: (i32, i32),
        square: bool,
    ) -> Rect {
        Self::resize_rect_fixed(start, corner, cursor, square, 1, 1, false)
    }

    /// Outline patch for resizing the drawn box `start` to `r`: erase the
    /// old perimeter border glyphs (interior text is never touched) and paint
    /// the new outline. The new outline inherits each cell's nearest old
    /// outline colors, so a uniform box rebakes exactly.
    fn box_outline_patch(
        &self,
        start: &Rect,
        style: draw::BoxStyle,
        r: &Rect,
    ) -> Layer {
        let idx = self.doc.active;
        let committed = &self.doc.layers[idx].layer;
        let mut patch = Layer::new();
        let x1 = start.x as i64 + start.w as i64 - 1;
        let y1 = start.y as i64 + start.h as i64 - 1;
        // Old outline colors, so the rebake preserves them instead of
        // normalizing to one pot color (see below).
        let mut old_outline: Vec<((i32, i32), Cell)> = Vec::new();
        for x in start.x as i64..=x1.min(i32::MAX as i64) {
            for &y in &[start.y as i64, y1] {
                if y > i32::MAX as i64 {
                    continue;
                }
                if let Some(c) = committed.get(x as i32, y as i32) {
                    if entity::is_border_glyph(&c.ch) {
                        patch.set(x as i32, y as i32, Cell::erased());
                        old_outline.push(((x as i32, y as i32), c));
                    }
                }
            }
        }
        for y in start.y as i64..=y1.min(i32::MAX as i64) {
            for &x in &[start.x as i64, x1] {
                if x > i32::MAX as i64 {
                    continue;
                }
                if let Some(c) = committed.get(x as i32, y as i32) {
                    if entity::is_border_glyph(&c.ch) {
                        patch.set(x as i32, y as i32, Cell::erased());
                        old_outline.push(((x as i32, y as i32), c));
                    }
                }
            }
        }
        // Fallback when the old outline has no usable color (e.g. the
        // selection corner held no border cell): old top-left, else pots.
        let fallback = committed
            .get(start.x, start.y)
            .map(|c| (c.fg.clone(), c.bg.clone(), c.bold, c.italic))
            .unwrap_or((PaintColor::Ansi(7), None, false, false));
        // Nearest-neighbor sampling, capped: gigantic outlines fall back
        // to the uniform color instead of an O(P·Q) scan per mousemove.
        const MAX_SAMPLE_CELLS: usize = 4000;
        let sample = |x: i32, y: i32| -> (PaintColor, Option<PaintColor>, bool, bool) {
            if old_outline.len() > MAX_SAMPLE_CELLS {
                return fallback.clone();
            }
            let mut best: Option<(u64, &Cell)> = None;
            for (pos, cell) in &old_outline {
                if pos.0 == x && pos.1 == y {
                    return (
                        cell.fg.clone(),
                        cell.bg.clone(),
                        cell.bold,
                        cell.italic,
                    );
                }
                let d = pos.0.abs_diff(x) as u64 + pos.1.abs_diff(y) as u64;
                if best.is_none_or(|(bd, _)| d < bd) {
                    best = Some((d, cell));
                }
            }
            best.map(|(_, c)| {
                (c.fg.clone(), c.bg.clone(), c.bold, c.italic)
            })
            .unwrap_or_else(|| fallback.clone())
        };
        for ((dx, dy), cell) in draw::draw_box(*r, style).entries() {
            let (fg, bg, bold, italic) = sample(dx, dy);
            patch.set(dx, dy, Cell::styled(cell.ch, fg, bg, bold, italic));
        }
        patch
    }

    /// Commit a drawn-box move: box cells + reflowed connectors in one undo
    /// entry. The whole diff is snapped so the vacated perimeter unsnaps its
    /// neighbours, then the moved cells are restored so snapping never
    /// re-glyphs them.
    fn commit_move_box(
        &mut self,
        origin: &Rect,
        attachments: &[entity::Attachment],
        dx: i32,
        dy: i32,
    ) {
        let idx = self.doc.active;
        let (box_part, conn_part) = entity::move_box_parts(
            &self.doc.layers[idx].layer,
            origin,
            attachments,
            dx,
            dy,
        );
        // Moved box content, restored after snapping.
        let protected: Vec<((i32, i32), Cell)> = box_part
            .entries()
            .filter(|(_, c)| !c.is_transparent())
            .collect();
        let mut patch = box_part;
        patch.set_from(&conn_part);
        self.snap_active(&mut patch);
        for ((px, py), c) in protected {
            patch.set(px, py, c);
        }
        self.history.set_pending_selection(self.gesture_sel);
        if self.history.commit(&mut self.doc, &patch) {
            self.dirty = true;
        }
        let new_sel = Rect::new(
            origin.x.saturating_add(dx),
            origin.y.saturating_add(dy),
            origin.w,
            origin.h,
        );
        self.history.set_selection(Some(new_sel));
        self.set_status(format!("moved box {dx:+},{dy:+}"));
    }

    /// Commit a drawn-box resize: rebaked outline in one undo entry, with
    /// the selection following the new rect.
    fn commit_box_resize(
        &mut self,
        start: &Rect,
        style: draw::BoxStyle,
        r: &Rect,
    ) {
        let mut patch = self.box_outline_patch(start, style, r);
        self.snap_active(&mut patch);
        self.history.set_pending_selection(self.gesture_sel);
        if self.history.commit(&mut self.doc, &patch) {
            self.dirty = true;
        }
        self.history.set_selection(Some(*r));
        self.set_status(format!("resized {}x{}", r.w, r.h));
    }

    /// Commit a block move: erase the origin cells, paint them translated,
    /// then snap. Two passes (erase all, then paint all) so an overlapping
    /// target always wins regardless of `HashMap` iteration order.
    fn commit_move(&mut self, origin: Rect, dx: i32, dy: i32, widget: Option<usize>) {
        let moves_widgets = widget.is_some() || !self.sel_widgets.is_empty();
        let widgets_before = moves_widgets.then(|| self.doc.widgets.clone());
        // Exact selection cells (multi-select) or the active-layer content
        // inside the selection rect.
        let moving: Vec<((i32, i32), Cell)> = self.selected_content_cells();
        let mut patch = Layer::new();
        for ((cx, cy), _) in &moving {
            patch.set(*cx, *cy, Cell::erased());
        }
        // Remember the translated cells so snapping can never re-glyph the
        // moved content; only the structure left behind gets tidied.
        let mut protected: Vec<((i32, i32), Cell)> = Vec::with_capacity(moving.len());
        for ((cx, cy), cell) in &moving {
            let (tx, ty) = (cx.saturating_add(dx), cy.saturating_add(dy));
            patch.set(tx, ty, cell.clone());
            protected.push(((tx, ty), cell.clone()));
        }
        // Widget entities ride along with their cells (single select plus
        // every widget in a multi-selection).
        for idx in widget.into_iter().chain(self.sel_widgets.iter().copied()) {
            if let Some(w) = self.doc.widgets.get_mut(idx) {
                w.rect.x = w.rect.x.saturating_add(dx);
                w.rect.y = w.rect.y.saturating_add(dy);
            }
        }
        let layer_idx = self.doc.active;
        self.snap_active(&mut patch);
        for ((px, py), c) in protected {
            patch.set(px, py, c);
        }
        if self.history.commit_full(
            &mut self.doc,
            layer_idx,
            &patch,
            self.gesture_sel,
            widgets_before,
        ) {
            self.dirty = true;
        }
        if let Some(cells) = self.sel_cells.take() {
            // Multi-selection follows its cells to their new home.
            self.sel_cells = Some(
                cells
                    .into_iter()
                    .map(|(x, y)| (x.saturating_add(dx), y.saturating_add(dy)))
                    .collect(),
            );
            self.refresh_selection_bbox();
        } else {
            let new_sel = Rect::new(
                origin.x.saturating_add(dx),
                origin.y.saturating_add(dy),
                origin.w,
                origin.h,
            );
            self.history.set_selection(Some(new_sel));
        }
        self.set_status(format!("moved {dx:+},{dy:+}"));
    }

    /// Erase exactly the cells `bake` painted at `rect`, never neighbours.
    fn erase_baked(
        &self,
        patch: &mut Layer,
        bake: &[((i32, i32), Cell)],
        rect: &Rect,
    ) {
        let layer = self.doc.active_layer();
        for ((dx, dy), cell) in bake {
            let (x, y) = (rect.x + dx, rect.y + dy);
            if layer.get(x, y).is_some_and(|c| c == *cell) {
                patch.set(x, y, Cell::erased());
            }
        }
    }

    /// Commit a widget corner resize: erase the old bake exactly, bake the
    /// new rect with the widget's own colors.
    fn commit_widget_resize(&mut self, idx: usize, r: Rect) {
        let (kind, label, style, old_rect) = match self.doc.widgets.get(idx) {
            Some(w) => (
                w.kind.clone(),
                w.label.clone(),
                w.style.clone(),
                w.rect,
            ),
            None => return,
        };
        // A no-op resize must not touch history: a pure handle click cannot
        // wipe the redo stack.
        if r == old_rect {
            return;
        }
        let (fg, bg) = self.widget_colors(idx);
        let widgets_before = Some(self.doc.widgets.clone());
        let old_bake = omaframe::widgets::bake(
            &kind,
            old_rect.w,
            old_rect.h,
            &label,
            &style,
            fg.clone(),
            bg.clone(),
        )
        .unwrap_or_default();
        let mut patch = Layer::new();
        self.erase_baked(&mut patch, &old_bake, &old_rect);
        let new_bake = omaframe::widgets::bake(
            &kind, r.w, r.h, &label, &style, fg, bg,
        )
        .unwrap_or_default();
        for ((dx, dy), cell) in new_bake {
            patch.set(r.x + dx, r.y + dy, cell);
        }
        if let Some(w) = self.doc.widgets.get_mut(idx) {
            w.rect = Rect::new(r.x, r.y, r.w.max(1), r.h.max(1));
        }
        let layer_idx = self.doc.active;
        if self.history.commit_full(
            &mut self.doc,
            layer_idx,
            &patch,
            self.gesture_sel,
            widgets_before,
        ) {
            self.dirty = true;
        }
        // The widget may have been undone mid-drag: use `get` so a stale
        // drag id cleanly no-ops.
        let Some(rect) = self.doc.widgets.get(idx).map(|w| w.rect) else {
            return;
        };
        self.history.set_selection(Some(rect));
        self.selected_widget = Some(idx);
        self.set_status(format!("resized {}x{}", rect.w, rect.h));
    }

    /// Release: commit one undo entry (or nothing for no-ops).
    pub fn end_stroke(&mut self) {
        // A release also ends a right-button gesture; leaving the flag set
        // would gate every later left-button commit.
        self.right_drawing = false;
        if !self.drawing {
            return;
        }
        // Entity drags commit through their own paths.
        if self.select_drag.is_some() {
            self.end_select_drag();
            self.anchor = None;
            self.drawing = false;
            self.sel_at_press = None;
            return;
        }
        match self.tool {
            Tool::Pencil | Tool::Erase | Tool::Box | Tool::Line | Tool::Color => {
                if self.scratch.is_empty() {
                    self.anchor = None;
                    self.drawing = false;
                    return;
                }
                let mut patch = std::mem::take(&mut self.scratch);
                if self.tool == Tool::Erase {
                    // Erasing a line stem must unsnap the junction it left.
                    self.snap_active(&mut patch);
                }
                // Erasing a widget's last cells drops its entity with the
                // cells; invisible entities would stay clickable and saved.
                let widgets_before = if self.tool == Tool::Erase {
                    self.prune_erased_widgets(&patch)
                } else {
                    None
                };
                let layer_idx = self.doc.active;
                self.history.set_pending_selection(None);
                if self.history.commit_full(
                    &mut self.doc,
                    layer_idx,
                    &patch,
                    self.gesture_sel,
                    widgets_before,
                ) {
                    self.dirty = true;
                }
                self.anchor = None;
                self.drawing = false;
            }
            Tool::Select | Tool::Move => {
                // A click without drag clears, unless the press began inside
                // a selection or on a widget (then it keeps it); a
                // rubber-band keeps its rect and commits nothing.
                if self.sel_at_press.is_none() {
                    if let Some(a) = self.anchor {
                        if a == self.cursor {
                            self.history.clear_selection();
                            self.selected_widget = None;
                            let verb = if self.tool == Tool::Move {
                                "move"
                            } else {
                                "select"
                            };
                            self.set_status(format!("{verb}: cleared"));
                        }
                    }
                }
                self.anchor = None;
                self.drawing = false;
                self.sel_at_press = None;
            }
            Tool::Fill | Tool::Dropper | Tool::Text | Tool::Pan => {
                self.anchor = None;
                self.drawing = false;
            }
        }
    }

    /// Esc: cancel a shape gesture, commit pending text, else clear drag
    /// state / disarm a widget / clear the selection.
    pub fn cancel_stroke(&mut self) {
        self.right_drawing = false;
        if self.text_start.is_some() {
            // Commit before `gesture_sel` is cleared: the undo entry must
            // restore the selection the session started from.
            self.commit_text();
            self.gesture_sel = None;
            self.pending_delete_layer = None;
            self.pending_delete_at = None;
            return;
        }
        self.gesture_sel = None;
        self.pending_delete_layer = None;
        self.pending_delete_at = None;
        if self.select_drag.is_some() {
            self.select_drag = None;
            self.scratch.clear();
            self.anchor = None;
            self.drawing = false;
            self.sel_at_press = None;
            self.set_status("cancelled");
            return;
        }
        if self.drawing {
            self.scratch.clear();
            self.anchor = None;
            self.drawing = false;
            self.set_status("cancelled");
            return;
        }
        if self.pending_widget.take().is_some() {
            self.set_status("widget disarmed");
            return;
        }
        if self.history.selection().is_some() {
            // Full clear: also drop any multi-select cell set so a later
            // Shift-click cannot seed itself from an Esc'd selection.
            self.clear_selection_state();
            self.set_status("select: cleared");
        }
    }

    /// Right-click eyedropper: the same fg+bg pick as the Dropper tool.
    pub fn grab_at(&mut self, x: i32, y: i32) -> bool {
        self.pick_at(x, y)
    }

    // --- text tool ---

    pub fn type_char(&mut self, c: char) {
        if self.tool != Tool::Text {
            return;
        }
        if c.is_control() {
            return;
        }
        if self.text_start.is_none() {
            self.text_start = Some(self.cursor);
            self.text_buffer.clear();
        }
        let s = c.to_string();
        if s.width() == 0 {
            return;
        }
        // Typed spaces become inverted swatches: a space shows the
        // background, so the pots swap. With no background pot there is
        // nothing to show, so the cell stays transparent. Either way the
        // cursor advances one cell.
        let (stored, fg, bg) = if c == ' ' {
            match &self.bg {
                Some(bg) => (
                    "█".to_string(),
                    bg.clone(),
                    if self.fg_empty {
                        None
                    } else {
                        Some(self.fg.clone())
                    },
                ),
                None => (" ".to_string(), self.ink(), None),
            }
        } else {
            // Preview the cell exactly as it will stamp: fg pot, bg pot or
            // the `selection` color while the pot is transparent, plus the
            // Bold/Italic toggles.
            (
                s.clone(),
                self.ink(),
                self.bg
                    .clone()
                    .or(Some(PaintColor::Theme("selection".to_string()))),
            )
        };
        let mut dab = Layer::new();
        dab.set(
            self.cursor.0,
            self.cursor.1,
            Cell::styled(stored, fg, bg, self.bold, self.italic),
        );
        self.scratch.set_from(&dab);
        self.text_buffer.push(c);
        self.cursor.0 += s.width().max(1) as i32;
        self.clamp_cursor();
    }

    pub fn text_newline(&mut self) {
        if self.tool != Tool::Text || self.text_start.is_none() {
            return;
        }
        let sx = self.text_start.unwrap().0;
        self.cursor.1 += 1;
        self.cursor.0 = sx;
        self.clamp_cursor();
        self.text_buffer.push('\n');
    }

    /// Backspace erases one typed char left of the cursor and clamps at the
    /// session origin. At the start of a continuation line it pops the
    /// pending `'\n'` and rejoins the previous line. Only session-typed
    /// cells are erased; drawing under the cursor is never touched beyond
    /// the session's own scratch.
    pub fn text_backspace(&mut self) {
        let Some(start) = self.text_start else {
            return;
        };
        // At the left edge of a continuation line: rejoin the previous line
        // (pop the '\n' pushed by text_newline).
        if self.cursor.0 <= start.0 && self.cursor.1 > start.1 {
            let bridged = self.text_buffer.ends_with('\n');
            if bridged {
                self.text_buffer.pop();
            } else if self.text_buffer.is_empty() {
                self.set_status("text: at session start");
                return;
            }
            // Width of the line being rejoined, not the current one. After
            // popping the separator it is the buffer's last line; a
            // partially typed continuation line still follows the separator
            // we are crossing, so measure the segment before it.
            let prev = if bridged {
                self.text_buffer.rsplit('\n').next().unwrap_or("")
            } else {
                self.text_buffer
                    .rsplit_once('\n')
                    .map(|(before, _)| before.rsplit('\n').next().unwrap_or(""))
                    .unwrap_or("")
            };
            let w: usize = prev.chars().map(|c| c.width().unwrap_or(0)).sum();
            self.cursor.1 -= 1;
            self.cursor.0 = start.0 + w as i32;
            self.clamp_cursor();
            return;
        }
        if self.cursor.0 <= start.0 {
            self.set_status("text: at session start");
            return;
        }
        // Step back by the popped char's display width: its cells live in
        // the session scratch only, so `cursor_step_x` cannot see them (a
        // wide glyph would leave its anchor behind).
        match self.text_buffer.pop() {
            Some(c) => {
                let w = c.width().unwrap_or(0).max(1) as i32;
                let nx = (self.cursor.0 - w).max(start.0);
                self.scratch.set(nx, self.cursor.1, Cell::erased());
                self.cursor.0 = nx;
            }
            None => {
                self.cursor.0 = self
                    .doc
                    .cursor_step_x(self.cursor.0, self.cursor.1, -1);
                if self.cursor.0 < start.0 {
                    self.cursor.0 = start.0;
                }
                self.scratch
                    .set(self.cursor.0, self.cursor.1, Cell::erased());
            }
        }
    }

    /// Delete erases at the cursor without moving it.
    pub fn text_delete(&mut self) {
        if self.text_start.is_none() {
            return;
        }
        self.scratch
            .set(self.cursor.0, self.cursor.1, Cell::erased());
    }

    /// Commit the live session (Enter and Esc both do): one undo entry for
    /// the whole session. The stamp keeps each glyph, fg and modifiers but
    /// resolves the background to the bg pot, so the `selection` preview bg
    /// never reaches the file.
    pub fn commit_text(&mut self) {
        // Only a live session owns the scratch: copy/cut/paste call this
        // mid shape gesture and must never commit someone else's preview.
        if self.text_start.is_none() {
            return;
        }
        self.text_start = None;
        self.text_buffer.clear();
        if self.scratch.is_empty() {
            return;
        }
        let raw = std::mem::take(&mut self.scratch);
        let mut patch = Layer::new();
        for ((x, y), c) in raw.entries().collect::<Vec<_>>() {
            patch.set(
                x,
                y,
                Cell::styled(c.ch, c.fg, self.bg.clone(), c.bold, c.italic),
            );
        }
        self.history.set_pending_selection(self.gesture_sel);
        if self.history.commit(&mut self.doc, &patch) {
            self.dirty = true;
            self.set_status("text committed");
        }
    }

    // --- erase / selection cut ---

    /// Delete clears the live selection if any, else one cell at the cursor.
    pub fn delete_at_cursor(&mut self) {
        if self.tool == Tool::Text && self.text_start.is_some() {
            self.text_delete();
            return;
        }
        if let Some(r) = self.history.selection() {
            let mut patch = Layer::new();
            if let Some(cells) = self.sel_cells.clone() {
                // Exact multi-select cells.
                for (x, y) in cells {
                    patch.set(x, y, Cell::erased());
                }
            } else {
                // Walk the layer's own cells: a crafted selection rect can
                // claim a `u32::MAX` span, and erasing empty space is a
                // no-op in the diff anyway.
                let layer = self.doc.active_layer();
                for ((x, y), _) in layer.entries() {
                    if r.contains(x, y) {
                        patch.set(x, y, Cell::erased());
                    }
                }
            }
            // Snapping downgrades junctions the cut disconnected.
            let idx = self.doc.active;
            self.snap_active(&mut patch);
            // Cutting a widget clear drops its entity with its cells.
            let widgets_before = self.prune_erased_widgets(&patch);
            // Undo must restore the selection the cut removed.
            self.history.set_pending_selection(None);
            if self
                .history
                .commit_full(&mut self.doc, idx, &patch, Some(r), widgets_before)
            {
                self.dirty = true;
                self.set_status("selection cut");
            }
            self.history.clear_selection();
            self.selected_widget = None;
            self.clear_cell_selection();
            return;
        }
        let mut patch = Layer::new();
        patch.set(self.cursor.0, self.cursor.1, Cell::erased());
        // Match the eraser/cut paths: unsnap the junction this removal
        // disconnects.
        let idx = self.doc.active;
        self.snap_active(&mut patch);
        // Deleting a widget's last cell drops its entity with it.
        let widgets_before = self.prune_erased_widgets(&patch);
        // Keyboard delete is not a canvas gesture: there is no selection to
        // restore, so never reuse a stale `gesture_sel`.
        self.history.set_pending_selection(None);
        if self
            .history
            .commit_full(&mut self.doc, idx, &patch, None, widgets_before)
        {
            self.dirty = true;
            self.set_status("cleared 1 cell");
        }
    }

    // --- copy / cut / paste (Super+C/X/V, selection-driven) ---

    /// Copy the live selection into the session clipboard (colors, both
    /// pots, RGB included), mirrored to the system clipboard as plain
    /// text. No selection → the whole content bounds. Commits a pending
    /// text session first; pushes no undo entry.
    pub fn copy_to_clipboard(&mut self) {
        self.commit_text();
        let from_selection = self.history.selection().is_some();
        let rect = match self.history.selection() {
            Some(r) => r,
            None => match omaframe::model::content_bounds(&self.doc) {
                Some(b) => b,
                None => {
                    self.set_status("nothing to copy");
                    return;
                }
            },
        };
        // Clamp the walked area: a crafted file can report absurd bounds.
        let w = (rect.w as usize).min(MAX_COPY_CELLS);
        let h = (rect.h as usize).min(MAX_COPY_CELLS / w.max(1));
        let x_end = rect.x.saturating_add(w as i32);
        let y_end = rect.y.saturating_add(h as i32);
        let mut lines = Vec::new();
        for y in rect.y..y_end {
            let mut line = Vec::new();
            for x in rect.x..x_end {
                line.push(self.doc.cell(x, y).map(|c| StyledChar {
                    ch: c.ch.clone(),
                    fg: c.fg.clone(),
                    bg: c.bg.clone(),
                    bold: c.bold,
                    italic: c.italic,
                }));
            }
            lines.push(line);
        }
        // Plain-text mirror for pasting outside omaframe (gaps → space,
        // trailing blanks trimmed per row).
        let mut text_rows = Vec::with_capacity(lines.len());
        for line in &lines {
            let mut s = String::new();
            for opt in line {
                s.push_str(opt.as_ref().map(|c| c.ch.as_str()).unwrap_or(" "));
            }
            text_rows.push(s.trim_end().to_string());
        }
        while text_rows.last().is_some_and(|l| l.is_empty()) {
            text_rows.pop();
        }
        self.clipboard = Clipboard { lines };
        // Flash only selection copies (whole-canvas copies have no
        // selection to light up).
        if from_selection {
            self.copy_flash_until = Some(Instant::now());
        }
        match omaframe::clipboard::copy_text(&text_rows.join("\n")) {
            Ok(method) => self.set_status(format!("copied ({method})")),
            Err(e) => self.set_status(e),
        }
    }

    /// True while the copy flash is live (see `copy_flash_until`).
    pub fn copy_flash_live(&self) -> bool {
        self.copy_flash_until
            .is_some_and(|t| t.elapsed().as_millis() < COPY_FLASH_MS)
    }

    /// Clear a spent copy flash (called every event-loop tick).
    pub fn expire_copy_flash(&mut self) {
        if !self.copy_flash_live() {
            self.copy_flash_until = None;
        }
    }

    /// Cut = copy, then delete the live selection (one undo entry for
    /// the delete; the copy pushes none). No selection → no-op.
    pub fn cut_selection(&mut self) {
        self.commit_text();
        if self.history.selection().is_none() {
            self.set_status("nothing to cut");
            return;
        }
        self.copy_to_clipboard();
        self.delete_at_cursor();
    }

    /// Paste the session clipboard (colors intact). No selection →
    /// stamp at the cursor, newlines honored. Live selection → stamp
    /// from its top-left, word-wrapped to its width, clipped to its
    /// height. Falls back to the system clipboard (plain text in the
    /// pots) when the session buffer is empty. One undo entry.
    pub fn paste_clipboard(&mut self) {
        self.commit_text();
        if !self.clipboard.is_empty() {
            let lines = self.clipboard.lines.clone();
            self.stamp_paste(lines);
            return;
        }
        match omaframe::clipboard::paste_text() {
            Ok(s) if !s.trim().is_empty() => self.paste_plain_text(&s),
            _ => self.set_status("clipboard empty"),
        }
    }

    /// Stamp plain text (system clipboard / bracketed terminal paste):
    /// `\r\n` and `\n` break lines, `\t` is four gaps, other controls
    /// are skipped. Paints in the pots + Bold/Italic toggles.
    pub fn paste_plain_text(&mut self, s: &str) {
        self.commit_text();
        let mut lines: Vec<Vec<Option<StyledChar>>> = Vec::new();
        for raw in s.split('\n') {
            let mut line = Vec::new();
            for c in raw.chars() {
                if c == '\r' {
                    continue;
                }
                if c == '\t' {
                    line.extend([None, None, None, None]);
                    continue;
                }
                if c.is_control() {
                    continue;
                }
                let ch = c.to_string();
                if ch.width() == 0 {
                    continue;
                }
                // Spaces stay gaps (transparent): a stored space would
                // canonicalize away on save, so blanks can't hold paint.
                if c == ' ' {
                    line.push(None);
                    continue;
                }
                line.push(Some(StyledChar {
                    ch,
                    fg: self.ink(),
                    bg: self.bg.clone(),
                    bold: self.bold,
                    italic: self.italic,
                }));
            }
            lines.push(line);
        }
        self.stamp_paste(lines);
    }

    /// Stamp paste lines: at the cursor (laid out as-is, infinite
    /// canvas) or reflowed into the live selection (word-wrap at its
    /// width, hard-break overlong words, truncate past its height).
    /// Gaps never paint. Empty result commits nothing; otherwise one
    /// undo entry.
    fn stamp_paste(&mut self, lines: Vec<Vec<Option<StyledChar>>>) {
        let patch = match self.history.selection() {
            Some(r) => Self::layout_into_rect(lines, &r),
            None => Self::layout_at_cursor(lines, self.cursor),
        };
        if patch.is_empty() {
            self.set_status("nothing to paste");
            return;
        }
        self.history.set_pending_selection(None);
        if self.history.commit(&mut self.doc, &patch) {
            self.dirty = true;
            self.set_status("pasted");
        }
    }

    /// Session glyph + its paint as a document cell.
    fn styled_cell(sc: &StyledChar) -> Cell {
        Cell::styled(
            sc.ch.clone(),
            sc.fg.clone(),
            sc.bg.clone(),
            sc.bold,
            sc.italic,
        )
    }

    /// Paste layout without bounds: rows stamped verbatim at `cursor`.
    fn layout_at_cursor(
        lines: Vec<Vec<Option<StyledChar>>>,
        cursor: (i32, i32),
    ) -> Layer {
        let mut patch = Layer::new();
        for (dy, line) in lines.iter().enumerate() {
            let dy = i32::try_from(dy).unwrap_or(i32::MAX);
            for (dx, opt) in line.iter().enumerate() {
                let dx = i32::try_from(dx).unwrap_or(i32::MAX);
                if let Some(sc) = opt {
                    patch.set(
                        cursor.0.saturating_add(dx),
                        cursor.1.saturating_add(dy),
                        Self::styled_cell(sc),
                    );
                }
            }
        }
        patch
    }

    /// Paste layout into `rect`: lines that fit stamp as-is; longer
    /// lines word-wrap (overlong words hard-break); lines past the
    /// height are truncated. Gap runs collapse to one separator column
    /// when reflowing; blank input lines still consume a row.
    fn layout_into_rect(
        lines: Vec<Vec<Option<StyledChar>>>,
        rect: &Rect,
    ) -> Layer {
        let w = (rect.w as usize).max(1);
        let h = rect.h as usize;
        // Placed rows: each a vec of (col, token), cols recomputed in
        // target flow (source cols only split words, never position).
        let mut out: Vec<Vec<(usize, StyledChar)>> = Vec::new();
        fn row_used(row: &[(usize, StyledChar)]) -> usize {
            row.last().map(|(c, _)| c + 1).unwrap_or(0)
        }
        // The current last row is sealed (explicit newline or blank):
        // the next token must open a fresh row, never reuse it. This
        // keeps leading blanks (["", "ab"] → row 0 stays empty).
        let mut sealed = true;
        for line in &lines {
            if out.len() >= h {
                break;
            }
            // Split the row on gaps into words.
            let mut words: Vec<Vec<StyledChar>> = Vec::new();
            let mut word: Vec<StyledChar> = Vec::new();
            for opt in line {
                if let Some(sc) = opt {
                    word.push(sc.clone());
                } else if !word.is_empty() {
                    words.push(std::mem::take(&mut word));
                }
            }
            if !word.is_empty() {
                words.push(word);
            }
            if words.is_empty() {
                // Blank input line consumes a row when one remains.
                if out.len() < h {
                    out.push(Vec::new());
                }
                sealed = true;
                continue;
            }
            for word in &words {
                // Hard-break words wider than the target.
                for chunk in word.chunks(w) {
                    if out.is_empty() {
                        out.push(Vec::new());
                    } else if sealed {
                        // Sealed rows are never reused (a blank line's
                        // reservation keeps its row); need room to open
                        // a fresh one, else the rest is truncated.
                        if out.len() >= h {
                            break;
                        }
                        out.push(Vec::new());
                    } else {
                        let used = out.last().map(|l| row_used(l)).unwrap_or(0);
                        if used > 0 && used + 1 + chunk.len() > w {
                            if out.len() >= h {
                                break;
                            }
                            out.push(Vec::new());
                        }
                    }
                    let base = {
                        let l = out.last().expect("row exists");
                        if l.is_empty() { 0 } else { row_used(l) + 1 }
                    };
                    for (i, sc) in chunk.iter().enumerate() {
                        out.last_mut()
                            .expect("row exists")
                            .push((base + i, sc.clone()));
                    }
                    sealed = false;
                }
            }
            sealed = true; // explicit newline seals the line
        }
        // Drop a single trailing empty row (a final newline is not a row).
        while out.len() > 1 && out.last().is_some_and(|l| l.is_empty()) {
            out.pop();
        }
        out.truncate(h);
        let mut patch = Layer::new();
        for (ly, row) in out.iter().enumerate() {
            for (col, sc) in row {
                patch.set(
                    rect.x.saturating_add(*col as i32),
                    rect.y.saturating_add(ly as i32),
                    Self::styled_cell(sc),
                );
            }
        }
        patch
    }

    /// Palette click: load the char into the pencil (pots unchanged).
    pub fn pick_palette_char(&mut self, s: &str) {
        self.ch = s.to_string();
        if self.tool != Tool::Pencil {
            self.clear_selection_state();
            // Route through the tool switch so a live text session commits.
            self.set_tool(Tool::Pencil);
        }
        if !self.options.keep_search {
            self.unfocus_search();
        }
        self.set_status(format!(
            "ch '{s}' fg {} tab {}",
            self.fg_label(),
            PALETTE_TABS[self.palette_tab]
        ));
    }

    pub fn is_text_session(&self) -> bool {
        self.text_start.is_some()
    }

    // -----------------------------------------------------------------------
    // Keyboard control (keys::apply): cursor, drawing, options, palette.
    // -----------------------------------------------------------------------

    /// Move the cursor by `(dx, dy)`; a live gesture follows the cursor, so
    /// keyboard drawing (Box/Line sizing, pencil freehand, rubber-band
    /// selection) behaves like a mouse drag.
    pub fn key_move(&mut self, dx: i32, dy: i32) {
        if self.options.wrap_cursor {
            let gw = self.doc.grid.0.max(1) as i32;
            let gh = self.doc.grid.1.max(1) as i32;
            self.cursor.0 = (self.cursor.0 + dx).rem_euclid(gw);
            self.cursor.1 = (self.cursor.1 + dy).rem_euclid(gh);
        } else {
            self.move_cursor(dx, dy);
        }
        if self.drawing {
            let (x, y) = self.cursor;
            self.update_stroke(x, y, false);
        }
    }

    /// Jump the cursor to the first column of the visible row.
    pub fn key_move_to_home(&mut self) {
        self.cursor.0 = self.viewport.0;
        self.clamp_cursor();
    }

    /// Jump the cursor to the last visible column.
    pub fn key_move_to_end(&mut self) {
        self.cursor.0 = self.viewport.0 + self.visible.0.max(1) - 1;
        self.clamp_cursor();
    }

    /// Jump to the top-left of the viewport.
    pub fn key_move_to_origin(&mut self) {
        self.cursor = self.viewport;
    }

    /// Pan the viewport by one step (3 cells) in `(dx, dy)`.
    pub fn scroll_viewport(&mut self, dx: i32, dy: i32) {
        self.viewport.0 += 3 * dx;
        self.viewport.1 += 3 * dy;
    }

    /// Center the viewport on the cursor.
    pub fn center_cursor(&mut self) {
        self.viewport.0 = self.cursor.0 - self.visible.0.max(1) / 2;
        self.viewport.1 = self.cursor.1 - self.visible.1.max(1) / 2;
    }

    /// Keyboard primary/secondary click. Primary starts (or ends) a stroke at
    /// the cursor; secondary mirrors right-click semantics per tool.
    pub fn key_draw(&mut self, secondary: bool) {
        if self.drawing {
            self.end_stroke();
            return;
        }
        if self.is_renaming_layer() {
            self.commit_layer_rename();
        }
        let (x, y) = self.cursor;
        if secondary {
            match self.tool {
                Tool::Pencil => {
                    self.pick_char_at(x, y);
                }
                Tool::Box | Tool::Line => {
                    self.start_stroke(x, y, true);
                    self.right_drawing = true;
                }
                Tool::Dropper => {
                    self.pick_bg_at(x, y);
                }
                _ => {
                    self.grab_at(x, y);
                }
            }
            return;
        }
        if self.pending_widget.is_some() {
            self.start_stamp(x, y, false);
            self.end_stroke();
        } else {
            self.start_stroke(x, y, false);
        }
    }

    /// Cancel: end a live stroke without committing, else drop the selection.
    pub fn key_cancel(&mut self) {
        if self.drawing {
            self.cancel_stroke();
        } else {
            self.clear_selection_state();
            self.set_status("cancelled");
        }
    }

    /// Swap the fg/bg pots. An empty pot stays empty on the other side
    /// (transparent bg becomes an empty fg, and the reverse).
    pub fn swap_pots(&mut self) {
        let fg = self.ink();
        let fg_empty = self.fg_empty;
        match self.bg.clone() {
            Some(bg) => {
                self.fg = bg;
                self.fg_empty = false;
            }
            None => self.fg_empty = true,
        }
        self.bg = if fg_empty { None } else { Some(fg) };
        self.set_status(format!(
            "swapped pots: fg {} bg {}",
            self.fg_label(),
            self.bg_label()
        ));
    }

    /// Select the whole document content (or the full grid when empty).
    pub fn select_all(&mut self) {
        let b = omaframe::model::content_bounds(&self.doc).unwrap_or_else(|| {
            Rect::new(0, 0, self.doc.grid.0.max(1), self.doc.grid.1.max(1))
        });
        self.history.set_selection(Some(b));
        self.set_status(format!(
            "selected {}x{} at {},{}",
            b.w, b.h, b.x, b.y
        ));
    }

    /// Drop the selection (keyboard Esc / `v` toggle).
    pub fn clear_selection(&mut self) {
        self.clear_selection_state();
    }

    /// Step the pencil character through the current palette view.
    pub fn cycle_pencil_char(&mut self, dir: i32) {
        let items = self.palette_visible();
        if items.is_empty() {
            return;
        }
        let cur = items.iter().position(|s| s == &self.ch).unwrap_or(0) as i32;
        let n = items.len() as i32;
        let next = (cur + dir).rem_euclid(n) as usize;
        self.ch = items[next].clone();
        self.set_status(format!("ch '{}'", self.ch));
    }

    /// Arm the next/previous widget kind (Space then stamps at the cursor).
    pub fn cycle_widget_kind(&mut self, dir: i32) {
        let kinds: Vec<String> = widget_kinds()
            .into_iter()
            .filter(|k| Self::widget_variant(k).is_some())
            .collect();
        if kinds.is_empty() {
            return;
        }
        let n = kinds.len() as i32;
        let cur = self
            .pending_widget
            .as_ref()
            .and_then(|k| kinds.iter().position(|x| x == k))
            .map(|i| i as i32);
        let next = match cur {
            Some(i) => (i + dir).rem_euclid(n) as usize,
            None => {
                if dir < 0 {
                    kinds.len() - 1
                } else {
                    0
                }
            }
        };
        self.pending_widget = Some(kinds[next].clone());
        self.set_status(format!("widget '{}': Space stamps it", kinds[next]));
    }

    /// Stamp the armed widget at the cursor (default size).
    pub fn stamp_armed_widget_at_cursor(&mut self) {
        if self.pending_widget.is_none() {
            self.set_status("no widget armed (use options > widget, or the Widgets panel)");
            return;
        }
        let (x, y) = self.cursor;
        self.start_stamp(x, y, false);
        self.end_stroke();
    }

    /// Export the selection (or whole doc) as plain text to the clipboard —
    /// the keyboard equivalent of the Ctrl-E export.
    pub fn export_clipboard_text(&mut self) {
        let txt = match self.history.selection() {
            Some(r) => omaframe::model::export_selection(&self.doc, &r),
            None => omaframe::model::export_txt(&self.doc),
        };
        self.set_status(omaframe::clipboard::copy_text(&txt).unwrap_or_else(|e| e));
    }

    pub fn open_options(&mut self) {
        self.options_open = true;
        self.options_sel = 0;
    }

    pub fn options_close(&mut self) {
        self.options_open = false;
    }

    pub fn options_move(&mut self, dir: i32) {
        let n = self.options.rows().len();
        if n == 0 {
            return;
        }
        self.options_sel = ((self.options_sel as i32 + dir).rem_euclid(n as i32)) as usize;
    }

    /// Cycle the highlighted option and persist it.
    pub fn options_cycle(&mut self, dir: i32) {
        let rows = self.options.rows();
        if rows.is_empty() {
            return;
        }
        self.options_sel = self.options_sel.min(rows.len() - 1);
        let id = rows[self.options_sel].id;
        self.options.cycle(id, dir);
        // Tests skip the write so they never touch the developer's config.
        if !cfg!(test) {
            self.options.save();
        }
    }

    pub fn open_command_palette(&mut self) {
        self.command = Some(CommandPalette::new());
    }

    pub fn toggle_help(&mut self) {
        self.help_open = !self.help_open;
    }

    pub fn help_close(&mut self) {
        self.help_open = false;
    }

    pub fn command_close(&mut self) {
        self.command = None;
    }

    pub fn command_run(&mut self) {
        let Some(cp) = self.command.as_ref() else {
            return;
        };
        let filtered = cp.filtered();
        let action = filtered.get(cp.sel).copied();
        self.command = None;
        if let Some(a) = action {
            crate::keys::apply(self, a);
        }
    }
}

// ---------------------------------------------------------------------------
// Tests (no TTY required)
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use omaframe::chars;

    fn test_doc() -> Document {
        Document::new("t", 80, 24)
    }

    /// Unique temp dir per test (pid-tagged; removed by the test).
    fn tempdir(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("omaframe-{}-{}", tag, std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn draw_test_box(app: &mut App) {
        app.set_tool(Tool::Box);
        app.start_stroke(1, 1, false);
        app.update_stroke(5, 3, false);
        app.end_stroke();
        assert_eq!(app.doc.cell(1, 1).unwrap().ch, "┌");
    }

    #[test]
    fn cursor_roams_free_and_off_guards() {
        // Infinite canvas: no grid clamping; wide-char guards resolve to the
        // anchor cell.
        let mut app = App::new(test_doc(), None);
        app.cursor = (999, -5);
        app.clamp_cursor();
        assert_eq!(app.cursor, (999, -5));
        app.cursor = (-3, 99);
        app.clamp_cursor();
        assert_eq!(app.cursor, (-3, 99));

        let mut patch = Layer::new();
        patch.set(5, 5, Cell::new("漢", PaintColor::Ansi(1), None));
        assert!(app.history.commit(&mut app.doc, &patch));
        app.cursor = (6, 5);
        app.clamp_cursor();
        assert_eq!(app.cursor, (5, 5));

        assert_eq!(app.doc.cursor_step_x(4, 5, 1), 5);
        assert_eq!(app.doc.cursor_step_x(5, 5, 1), 7);
        assert_eq!(app.doc.cursor_step_x(7, 5, -1), 5);
    }

    #[test]
    fn move_cursor_multi_step_and_palette_scroll_count_agrees() {
        let mut app = App::new(test_doc(), None);
        app.cursor = (0, 0);
        app.move_cursor(5, 3);
        assert_eq!(app.cursor, (5, 3));
        app.move_cursor(-2, -1);
        assert_eq!(app.cursor, (3, 2));
        app.move_cursor(0, 10);
        assert_eq!(app.cursor, (3, 12));

        app.set_palette_tab(0);
        app.palette_search.clear();
        assert_eq!(app.palette_visible_count(), app.palette_visible().len());
        app.palette_search = "a".to_string();
        assert_eq!(app.palette_visible_count(), app.palette_visible().len());
        app.set_palette_tab(3);
        app.palette_search.clear();
        assert_eq!(app.palette_visible_count(), app.palette_visible().len());
        app.palette_search = "arrow".to_string();
        assert_eq!(app.palette_visible_count(), app.palette_visible().len());
        app.palette_search.clear();
        app.scroll_palette(9999, 8, 4);
        app.scroll_palette(-9999, 8, 4);
        assert_eq!(app.palette_scroll, 0);
    }

    #[test]
    fn palette_tabs_cycle_and_wrap() {
        let mut app = App::new(test_doc(), None);
        assert_eq!(app.palette_tab, 1);
        app.cycle_palette_tab(1);
        assert_eq!(app.palette_tab, 2);
        app.cycle_palette_tab(-1);
        assert_eq!(app.palette_tab, 1);
        app.set_palette_tab(3);
        app.cycle_palette_tab(1);
        assert_eq!(app.palette_tab, 0);
        app.cycle_palette_tab(-1);
        assert_eq!(app.palette_tab, 3);
        assert_eq!(palette_chars(0).len(), 52 + 10 + 21);
        assert_eq!(
            palette_chars(1),
            [chars::blocks_tab(), chars::outlines_tab()].concat()
        );
        assert_eq!(palette_chars(2), chars::symbols_tab());
        assert_eq!(palette_chars(3), nerd_glyphs().clone());
        assert!(!palette_chars(2).is_empty());
        assert!(!palette_chars(3).is_empty());
    }

    #[test]
    fn truecolor_pots_cycle_set_and_label() {
        let mut app = App::new(test_doc(), None);
        assert_eq!(app.fg, PaintColor::Theme("foreground".to_string()));
        assert_eq!(app.fg_label(), "foreground");
        assert_eq!(app.bg, None);
        assert_eq!(app.bg_label(), "-");
        app.cycle_fg();
        assert_eq!(app.fg, PaintColor::Ansi(0));
        for _ in 0..15 {
            app.cycle_fg();
        }
        assert_eq!(app.fg, PaintColor::Ansi(15));
        app.cycle_fg();
        assert_eq!(app.fg, PaintColor::Ansi(0));
        app.set_fg(PaintColor::Rgb(200, 100, 50));
        assert_eq!(app.fg, PaintColor::Rgb(200, 100, 50));
        assert_eq!(app.fg_label(), "#c86432");
        app.cycle_fg();
        assert_eq!(app.fg, PaintColor::Ansi(0));
        app.cycle_bg();
        assert_eq!(app.bg, Some(PaintColor::Ansi(0)));
        for _ in 0..15 {
            app.cycle_bg();
        }
        assert_eq!(app.bg, Some(PaintColor::Ansi(15)));
        assert_ne!(app.bg_label(), "-");
        app.cycle_bg();
        assert_eq!(app.bg, None);
        assert_eq!(app.bg_label(), "-");
        app.set_fg(PaintColor::Rgb(1, 2, 3));
        app.set_bg(Some(PaintColor::Rgb(4, 5, 6)));
        assert_eq!(app.fg, PaintColor::Rgb(1, 2, 3));
        assert_eq!(app.bg, Some(PaintColor::Rgb(4, 5, 6)));
        assert_eq!(app.bg_label(), "#040506");
    }

    #[test]
    fn box_shift_constrains_to_square_gesture() {
        let mut app = App::new(test_doc(), None);
        app.set_tool(Tool::Box);
        app.start_stroke(1, 1, true);
        app.update_stroke(6, 3, true);
        app.end_stroke();
        // 5-wide × 2-tall drag squares to 5×5, anchor fixed.
        assert_eq!(app.doc.cell(1, 1).unwrap().ch, "┌");
        assert_eq!(app.doc.cell(6, 1).unwrap().ch, "┐");
        assert_eq!(app.doc.cell(6, 6).unwrap().ch, "┘");
        assert_eq!(app.doc.cell(1, 6).unwrap().ch, "└");
    }

    #[test]
    fn box_round_toggle_draws_rounded_corners() {
        let mut app = App::new(test_doc(), None);
        app.set_tool(Tool::Box);
        app.start_stroke(0, 0, false);
        app.update_stroke(4, 3, false);
        app.end_stroke();
        assert_eq!(app.doc.cell(0, 0).unwrap().ch, "┌");
        app.toggle_option(Toggle::Round);
        assert!(app.toggle_on(Toggle::Round));
        app.start_stroke(10, 0, false);
        app.update_stroke(14, 3, false);
        app.end_stroke();
        assert_eq!(app.doc.cell(10, 0).unwrap().ch, "╭");
        assert_eq!(app.doc.cell(14, 0).unwrap().ch, "╮");
        assert_eq!(app.doc.cell(14, 3).unwrap().ch, "╯");
        assert_eq!(app.doc.cell(10, 3).unwrap().ch, "╰");
        assert_eq!(app.history.undo_len(), 2);
        app.set_tool(Tool::Line);
        app.start_stroke(0, 10, false);
        app.update_stroke(4, 13, false);
        app.end_stroke();
        let bend = app.doc.cell(0, 13).unwrap();
        assert_eq!(bend.ch, "╰", "rounded bend, got {}", bend.ch);
    }

    #[test]
    fn line_shift_flips_bend_axis() {
        let mut app = App::new(test_doc(), None);
        app.set_tool(Tool::Line);
        app.start_stroke(0, 0, false);
        app.update_stroke(4, 2, false);
        app.end_stroke();
        assert_eq!(app.doc.cell(0, 2).unwrap().ch, "└", "vertical-first bend");
        let mut app = App::new(test_doc(), None);
        app.set_tool(Tool::Line);
        app.start_stroke(0, 0, true);
        app.update_stroke(4, 2, true);
        app.end_stroke();
        assert_eq!(app.doc.cell(4, 0).unwrap().ch, "┐", "horizontal-first bend");
    }

    #[test]
    fn pencil_drag_commits_one_undo_entry_and_undo_clears_it() {
        let mut app = App::new(test_doc(), None);
        app.start_stroke(1, 1, false);
        app.update_stroke(2, 1, false);
        app.update_stroke(3, 1, false);
        assert!(!app.scratch.is_empty());
        app.end_stroke();
        assert!(app.scratch.is_empty());
        assert_eq!(app.history.undo_len(), 1);
        assert!(app.doc.cell(1, 1).is_some());
        assert!(app.doc.cell(3, 1).is_some());
        app.undo();
        assert_eq!(app.doc.cell(1, 1), None);
        assert_eq!(app.doc.cell(3, 1), None);
        app.redo();
        assert!(app.doc.cell(2, 1).is_some());
    }

    #[test]
    fn erase_paints_single_cells_and_unsnaps_on_commit() {
        let mut doc = test_doc();
        doc.active_layer_mut().set(5, 5, Cell::new("x", PaintColor::Ansi(7), None));
        let mut app = App::new(doc, None);
        app.set_tool(Tool::Erase);
        app.start_stroke(5, 5, false);
        app.update_stroke(6, 5, false);
        app.update_stroke(6, 6, false);
        app.end_stroke();
        assert_eq!(app.doc.cell(5, 5), None);
        assert_eq!(app.history.undo_len(), 1);
    }

    #[test]
    fn eraser_unsnaps_junction() {
        let mut app = App::new(test_doc(), None);
        let mut patch = Layer::new();
        patch.set(2, 2, Cell::new("┼", PaintColor::Ansi(7), None));
        patch.set(1, 2, Cell::new("─", PaintColor::Ansi(7), None));
        patch.set(3, 2, Cell::new("─", PaintColor::Ansi(7), None));
        patch.set(2, 1, Cell::new("│", PaintColor::Ansi(7), None));
        patch.set(2, 3, Cell::new("│", PaintColor::Ansi(7), None));
        assert!(app.history.commit(&mut app.doc, &patch));
        app.set_tool(Tool::Erase);
        app.start_stroke(3, 2, false);
        app.end_stroke();
        assert_eq!(app.doc.cell(2, 2).unwrap().ch, "┤", "┼ downgrades");
        assert_eq!(app.doc.cell(3, 2), None);
    }

    #[test]
    fn fill_paints_empty_region_with_blocks_and_recolors_content() {
        let mut app = App::new(test_doc(), None);
        app.fg = PaintColor::Ansi(1);
        app.bg = None;
        app.visible = (20, 10);
        app.set_tool(Tool::Fill);
        app.start_stroke(2, 2, false);
        assert_eq!(app.history.undo_len(), 1, "one click, one entry");
        let c = app.doc.cell(2, 2).expect("filled");
        assert_eq!(c.ch, "█");
        assert_eq!(c.fg, PaintColor::Ansi(1));
        assert_eq!(app.doc.cell(19, 9).unwrap().ch, "█", "viewport edge");
        assert_eq!(app.doc.cell(20, 9), None, "clamped at viewport");
        assert_eq!(app.doc.cell(2, 10), None, "clamped at viewport");
        app.fg = PaintColor::Ansi(2);
        app.start_stroke(2, 2, false);
        assert_eq!(app.doc.cell(2, 2).unwrap().fg, PaintColor::Ansi(2));
        assert_eq!(app.doc.cell(2, 2).unwrap().ch, "█", "glyph kept");
        assert_eq!(app.history.undo_len(), 2);
    }

    #[test]
    fn color_recolors_without_changing_glyphs() {
        let mut doc = test_doc();
        doc.active_layer_mut().set(
            3,
            3,
            Cell::styled("Z", PaintColor::Ansi(1), None, true, false),
        );
        let mut app = App::new(doc, None);
        app.fg = PaintColor::Ansi(4);
        app.bg = Some(PaintColor::Ansi(5));
        app.set_tool(Tool::Color);
        app.start_stroke(3, 3, false);
        app.update_stroke(3, 3, false);
        app.end_stroke();
        let c = app.doc.cell(3, 3).expect("recolored");
        assert_eq!(c.ch, "Z", "glyph kept");
        assert_eq!(c.fg, PaintColor::Ansi(4));
        assert_eq!(c.bg, Some(PaintColor::Ansi(5)));
        assert!(c.bold, "modifiers preserved");
        assert_eq!(app.history.undo_len(), 1);
        app.start_stroke(40, 40, false);
        app.end_stroke();
        assert_eq!(app.history.undo_len(), 2);
        let b = app.doc.cell(40, 40).expect("block painted");
        assert_eq!(b.ch, "█");
        assert_eq!(b.fg, PaintColor::Ansi(4));
        assert!(!b.bold && !b.italic, "new blocks stay unstyled");
    }

    #[test]
    fn dropper_picks_pots_without_switching_or_committing() {
        let mut app = App::new(test_doc(), None);
        app.ch = "█".to_string();
        app.fg = PaintColor::Ansi(2);
        app.set_tool(Tool::Pencil);
        app.start_stroke(5, 5, false);
        app.end_stroke();
        let undo_before = app.history.undo_len();
        app.set_tool(Tool::Dropper);
        app.start_stroke(5, 5, false);
        app.end_stroke();
        assert_eq!(app.tool, Tool::Dropper, "no tool switch");
        assert_eq!(app.fg, PaintColor::Ansi(2), "picked fg");
        assert_eq!(app.history.undo_len(), undo_before, "no commit");
        app.start_stroke(40, 40, false);
        app.end_stroke();
        assert_eq!(app.fg, PaintColor::Ansi(2), "empty space changes nothing");
    }

    #[test]
    fn select_moves_plain_blocks_in_one_entry() {
        let mut app = App::new(test_doc(), None);
        app.set_tool(Tool::Pencil);
        app.ch = "x".to_string();
        app.start_stroke(2, 2, false);
        app.end_stroke();
        app.start_stroke(3, 3, false);
        app.end_stroke();
        app.set_tool(Tool::Select);
        app.start_stroke(1, 1, false);
        app.update_stroke(4, 4, false);
        app.end_stroke();
        let sel = app.history.selection().expect("rubber selection");
        assert_eq!((sel.x, sel.y, sel.w, sel.h), (1, 1, 4, 4));
        let undo_before = app.history.undo_len();
        // (3,2) is interior, not a handle of the 1,1+4x4 rect.
        app.start_stroke(3, 2, false);
        app.update_stroke(4, 3, false);
        app.end_stroke();
        assert_eq!(app.history.undo_len(), undo_before + 1, "single entry");
        assert!(app.doc.cell(3, 3).is_some());
        assert!(app.doc.cell(4, 4).is_some());
        assert_eq!(app.doc.cell(2, 2), None);
        assert_eq!(app.history.selection(), Some(Rect::new(2, 2, 4, 4)));
        app.undo();
        assert!(app.doc.cell(2, 2).is_some(), "undo restores origin");
        assert_eq!(app.doc.cell(4, 4), None, "undo removes the move");
        assert!(app.doc.cell(3, 3).is_some(), "(3,3) was occupied pre-move");
    }

    #[test]
    fn select_click_without_drag_keeps_selection() {
        let mut app = App::new(test_doc(), None);
        app.set_tool(Tool::Select);
        app.start_stroke(0, 0, false);
        app.update_stroke(5, 5, false);
        app.end_stroke();
        assert!(app.history.selection().is_some());
        let undo_before = app.history.undo_len();
        app.start_stroke(2, 2, false);
        app.end_stroke();
        assert_eq!(app.history.undo_len(), undo_before);
        assert!(app.history.selection().is_some());
        app.start_stroke(50, 50, false);
        app.end_stroke();
        assert_eq!(app.history.selection(), None, "outside click clears");
    }

    #[test]
    fn grab_box_interior_moves_with_attached_line_reflow() {
        let mut app = App::new(test_doc(), None);
        draw_test_box(&mut app);
        app.set_tool(Tool::Line);
        app.start_stroke(5, 2, false);
        app.update_stroke(9, 2, false);
        app.end_stroke();
        assert_eq!(app.doc.cell(9, 2).unwrap().ch, "─");
        app.set_tool(Tool::Move);
        app.start_stroke(3, 2, false);
        assert_eq!(
            app.history.selection(),
            Some(Rect::new(1, 1, 5, 3)),
            "interior selects the box"
        );
        app.update_stroke(5, 2, false);
        let undo_before = app.history.undo_len();
        app.end_stroke();
        assert_eq!(app.history.undo_len(), undo_before + 1, "single entry");
        assert_eq!(app.doc.cell(3, 1).unwrap().ch, "┌", "box moved");
        assert_eq!(app.doc.cell(1, 1), None, "old corner erased");
        assert_eq!(app.doc.cell(9, 2).unwrap().ch, "─", "far end kept");
        assert_eq!(app.history.selection(), Some(Rect::new(3, 1, 5, 3)));
        app.undo();
        assert_eq!(app.doc.cell(1, 1).unwrap().ch, "┌", "undo restores");
        assert_eq!(app.doc.cell(3, 1).unwrap().ch, "─", "top edge restored");
        assert_eq!(app.doc.cell(9, 2).unwrap().ch, "─", "line restored");
    }

    #[test]
    fn stamp_places_widget_in_one_undo_entry() {
        let mut app = App::new(test_doc(), None);
        app.set_tool(Tool::Select);
        app.arm_widget("button");
        assert_eq!(app.pending_widget, Some("button".to_string()));
        app.start_stamp(0, 0, false);
        assert!(app.pending_widget.is_none(), "disarmed after stamp");
        app.update_stroke(11, 0, false);
        let before = app.history.undo_len();
        app.end_stroke();
        assert_eq!(app.history.undo_len(), before + 1, "single entry");
        assert_eq!(app.doc.widgets.len(), 1);
        let w = &app.doc.widgets[0];
        assert_eq!(w.kind, "button");
        assert_eq!((w.rect.x, w.rect.y, w.rect.w), (0, 0, 12));
        assert!(app.doc.cell(0, 0).is_some());
        assert_eq!(app.doc.cell(0, 0).unwrap().ch, "[");
        assert_eq!(app.history.selection(), Some(w.rect));
        assert_eq!(app.selected_widget, Some(0));
        // A click (no drag) falls back to the catalog default size, and
        // Shift keeps the kind armed.
        let mut app2 = App::new(test_doc(), None);
        app2.arm_widget("checkbox");
        app2.start_stamp(5, 5, false);
        app2.end_stroke();
        assert_eq!(
            (app2.doc.widgets[0].rect.w, app2.doc.widgets[0].rect.h),
            (9, 1)
        );
        let mut app3 = App::new(test_doc(), None);
        app3.arm_widget("close");
        app3.start_stamp(0, 0, true);
        app3.end_stroke();
        assert_eq!(app3.pending_widget, Some("close".to_string()));
        // Undo removes cells AND the entity together.
        app.undo();
        assert!(app.doc.widgets.is_empty());
        assert_eq!(app.doc.cell(0, 0), None);
        app.redo();
        assert_eq!(app.doc.widgets.len(), 1);
        assert!(app.doc.cell(0, 0).is_some());
    }

    #[test]
    fn widget_resize_rebakes_and_moves_track_rect() {
        let mut app = App::new(test_doc(), None);
        app.set_tool(Tool::Select);
        app.arm_widget("button");
        app.start_stamp(0, 0, false);
        app.update_stroke(7, 0, false);
        app.end_stroke();
        assert_eq!(app.selected_widget, Some(0));
        let r = app.doc.widgets[0].rect;
        app.start_stroke(r.x + r.w as i32 - 1, r.y + r.h as i32 - 1, false);
        app.update_stroke(11, 0, false);
        let undo_before = app.history.undo_len();
        app.end_stroke();
        assert_eq!(app.history.undo_len(), undo_before + 1, "single entry");
        assert_eq!(app.doc.widgets[0].rect.w, 12);
        let r = app.doc.widgets[0].rect;
        app.start_stroke(r.x + 2, r.y, false);
        app.update_stroke(r.x + 4, r.y + 2, false);
        app.end_stroke();
        assert_eq!(app.doc.widgets[0].rect.x, r.x + 2);
        assert_eq!(app.doc.widgets[0].rect.y, r.y + 2);
        assert_eq!(app.history.selection(), Some(app.doc.widgets[0].rect));
        app.undo();
        assert_eq!(app.doc.widgets[0].rect, r, "undo restores rect");
    }

    #[test]
    fn shift_resize_preview_matches_commit_widget_and_box() {
        // The mouse-up carries no modifier state, so the commit must use the
        // shift-constrained rect the preview showed.
        let mut app = App::new(test_doc(), None);
        app.set_tool(Tool::Select);
        app.arm_widget("panel");
        app.start_stamp(2, 2, false);
        app.update_stroke(8, 5, false);
        app.end_stroke();
        let start = app.doc.widgets[0].rect;
        let (se_x, se_y) = (start.right(), start.bottom());
        app.start_stroke(se_x, se_y, false);
        app.update_stroke(se_x + 6, se_y + 2, true);
        let current = match &app.select_drag {
            Some(SelectDrag::ResizeWidget { current, .. }) => *current,
            other => panic!("expected widget resize, got {other:?}"),
        };
        app.end_stroke();
        assert_eq!(app.doc.widgets[0].rect, current, "widget preview == commit");
        assert_eq!(current.w, current.h, "shift made it square");

        let mut app = App::new(test_doc(), None);
        draw_test_box(&mut app);
        app.set_tool(Tool::Move);
        app.start_stroke(3, 2, false);
        app.end_stroke();
        app.start_stroke(5, 3, false);
        app.update_stroke(9, 4, true);
        let current = match &app.select_drag {
            Some(SelectDrag::ResizeBox { current, .. }) => *current,
            other => panic!("expected box resize, got {other:?}"),
        };
        app.end_stroke();
        assert_eq!(app.history.selection().unwrap(), current, "box preview == commit");
    }

    #[test]
    fn handle_geometry_corners_and_degenerate() {
        let r = Rect::new(2, 3, 5, 4);
        assert_eq!(Handle::at(&r, 2, 3), Some(Handle::NW));
        assert_eq!(Handle::at(&r, 6, 3), Some(Handle::NE));
        assert_eq!(Handle::at(&r, 6, 6), Some(Handle::SE));
        assert_eq!(Handle::at(&r, 2, 6), Some(Handle::SW));
        assert_eq!(Handle::at(&r, 4, 3), Some(Handle::N));
        assert_eq!(Handle::at(&r, 6, 5), Some(Handle::E));
        assert_eq!(Handle::at(&r, 4, 6), Some(Handle::S));
        assert_eq!(Handle::at(&r, 2, 5), Some(Handle::W));
        assert_eq!(Handle::at(&r, 4, 4), None, "interior is not a handle");
        assert_eq!(Handle::at(&r, 0, 0), None, "exterior is not a handle");
        assert_eq!(Handle::all(&r).len(), 8);
        // Degenerate rects merge handles; corners win the shared cells.
        let col = Rect::new(0, 0, 1, 5);
        let pts = Handle::all(&col);
        assert!(pts.len() < 8);
        assert_eq!(Handle::at(&col, 0, 0), Some(Handle::NW));
        assert_eq!(Handle::at(&col, 0, 4), Some(Handle::SE));
        assert!(Handle::all(&Rect::new(0, 0, 0, 3)).is_empty());
        assert!(Handle::NW.is_corner());
        assert!(!Handle::N.is_corner());
        assert_eq!(Handle::NW.opposite_corner(&r), (6, 6));
        assert_eq!(Handle::SE.opposite_corner(&r), (2, 3));
    }

    #[test]
    fn resize_rect_fixed_keeps_fixed_edge_all_handles() {
        let start = Rect::new(2, 2, 5, 3);
        let chk = |corner, cursor, want| {
            assert_eq!(
                App::resize_rect_fixed(&start, corner, cursor, false, 1, 1, false),
                want,
                "{corner:?}"
            );
        };
        chk(Handle::NW, (0, 0), Rect::new(0, 0, 7, 5));
        chk(Handle::NE, (9, 0), Rect::new(2, 0, 8, 5));
        chk(Handle::SE, (9, 7), Rect::new(2, 2, 8, 6));
        chk(Handle::SW, (0, 7), Rect::new(0, 2, 7, 6));
        chk(Handle::N, (3, 0), Rect::new(2, 0, 5, 5));
        chk(Handle::S, (3, 7), Rect::new(2, 2, 5, 6));
        chk(Handle::W, (0, 3), Rect::new(0, 2, 7, 3));
        chk(Handle::E, (9, 3), Rect::new(2, 2, 8, 3));
    }

    #[test]
    fn noop_handle_click_preserves_redo() {
        let mut app = App::new(test_doc(), None);
        draw_test_box(&mut app);
        app.set_tool(Tool::Pencil);
        app.ch = "y".to_string();
        app.start_stroke(20, 20, false);
        app.end_stroke();
        app.undo();
        let redo_before = app.history.redo_len();
        assert!(redo_before > 0);
        app.set_tool(Tool::Move);
        app.start_stroke(3, 2, false);
        app.end_stroke();
        app.start_stroke(5, 3, false);
        app.end_stroke();
        assert_eq!(app.history.redo_len(), redo_before, "redo preserved");
    }

    #[test]
    fn undo_restores_selection_before_move() {
        let mut app = App::new(test_doc(), None);
        app.set_tool(Tool::Pencil);
        app.ch = "x".to_string();
        app.start_stroke(2, 2, false);
        app.end_stroke();
        app.set_tool(Tool::Select);
        app.start_stroke(1, 1, false);
        app.update_stroke(3, 3, false);
        app.end_stroke();
        let before = app.history.selection();
        assert_eq!(before, Some(Rect::new(1, 1, 3, 3)));
        app.start_stroke(2, 2, false);
        app.update_stroke(4, 4, false);
        app.end_stroke();
        assert_ne!(app.history.selection(), before);
        app.undo();
        assert_eq!(app.history.selection(), before);
    }

    #[test]
    fn copy_paste_round_trips_colors_through_selection() {
        let mut doc = test_doc();
        doc.active_layer_mut().set(
            2,
            2,
            Cell::styled("A", PaintColor::Ansi(1), Some(PaintColor::Ansi(2)), true, false),
        );
        doc.active_layer_mut().set(
            4,
            2,
            Cell::new("B", PaintColor::Rgb(1, 2, 3), None),
        );
        let mut app = App::new(doc, None);
        app.history.set_selection(Some(Rect::new(2, 2, 3, 1)));
        app.copy_to_clipboard();
        assert!(!app.clipboard.is_empty());
        assert_eq!(app.history.undo_len(), 0, "copy pushes nothing");
        app.history.clear_selection();
        app.cursor = (0, 5);
        app.paste_clipboard();
        let a = app.doc.cell(0, 5).expect("pasted A");
        assert_eq!(a.ch, "A");
        assert_eq!(a.fg, PaintColor::Ansi(1));
        assert_eq!(a.bg, Some(PaintColor::Ansi(2)));
        assert!(a.bold && !a.italic, "attributes ride along");
        let b = app.doc.cell(2, 5).expect("pasted B");
        assert_eq!(b.ch, "B");
        assert_eq!(b.fg, PaintColor::Rgb(1, 2, 3), "frozen RGB survives");
        assert_eq!(app.history.undo_len(), 1, "one gesture, one entry");
        app.undo();
        assert_eq!(app.doc.cell(0, 5), None);
    }

    #[test]
    fn cut_copies_then_deletes_in_one_undo_entry() {
        let mut doc = test_doc();
        doc.active_layer_mut()
            .set(1, 1, Cell::new("Z", PaintColor::Ansi(4), None));
        let mut app = App::new(doc, None);
        app.history.set_selection(Some(Rect::new(1, 1, 1, 1)));
        app.cut_selection();
        assert_eq!(app.doc.cell(1, 1), None, "cut removes");
        assert_eq!(app.history.undo_len(), 1);
        app.cursor = (7, 7);
        app.paste_clipboard();
        let z = app.doc.cell(7, 7).expect("pasted cut");
        assert_eq!(z.ch, "Z");
        assert_eq!(z.fg, PaintColor::Ansi(4));
        let mut app = App::new(test_doc(), None);
        app.cut_selection();
        assert!(app.clipboard.is_empty());
        assert_eq!(app.history.undo_len(), 0);
    }

    #[test]
    fn layers_add_delete_rename_with_undo_and_protection() {
        let mut app = App::new(test_doc(), None);
        let n = app.doc.layers.len();
        let active0 = app.doc.active;
        app.add_layer();
        assert_eq!(app.doc.layers.len(), n + 1);
        assert_eq!(app.doc.layers[n].name, "Layer 1");
        assert!(app.doc.layers[n].visible);
        assert_eq!(app.doc.active, n);
        assert_eq!(app.history.undo_len(), 1);
        app.undo();
        assert_eq!(app.doc.layers.len(), n);
        assert_eq!(app.doc.active, active0);
        app.redo();
        assert_eq!(app.doc.layers[n].name, "Layer 1");
        assert!(app.start_layer_rename(n));
        for _ in 0.."Layer 1".len() {
            app.rename_pop();
        }
        for c in "Fx".chars() {
            app.rename_push(c);
        }
        assert!(app.commit_layer_rename());
        assert_eq!(app.doc.layers[n].name, "Fx");
        app.undo();
        assert_eq!(app.doc.layers[n].name, "Layer 1");
        assert!(app.is_protected_layer(0));
        assert!(!app.start_layer_rename(0));
        assert!(!app.arm_or_delete_layer(0));
        assert_eq!(app.doc.layers.len(), n + 1);
        assert!(!app.arm_or_delete_layer(n), "first click only arms");
        assert_eq!(app.pending_delete_layer, Some(n));
        assert!(app.arm_or_delete_layer(n), "second click deletes");
        assert_eq!(app.doc.layers.len(), n);
        app.undo();
        assert_eq!(app.doc.layers.len(), n + 1, "delete undone");
        assert_eq!(app.doc.layers[n].name, "Layer 1");
    }

    #[test]
    fn dialog_navigation_make_folder_and_confirm_paths() {
        let root = tempdir("dlg");
        std::fs::create_dir_all(root.join("sub").join("nested")).unwrap();
        std::fs::write(root.join("sub").join("a.oframe"), "{}").unwrap();
        std::fs::write(root.join("b.oframe"), "{}").unwrap();
        std::fs::write(root.join("ignore.txt"), "x").unwrap();

        let mut d = FileDialog::new(DialogMode::Open, DialogPurpose::Load, root.clone());
        assert_eq!(d.cwd, root);
        let names: Vec<(&str, bool)> = d
            .entries
            .iter()
            .map(|e| (e.name.as_str(), e.is_dir))
            .collect();
        // The virtual ".." row is first; non-.oframe files are hidden.
        assert_eq!(
            names,
            vec![("..", true), ("sub", true), ("b.oframe", false)]
        );
        assert!(d.sidebar.iter().any(|(l, _, _)| l == "Root"));
        assert_eq!(d.selected, None);
        d.move_selection(1);
        assert_eq!(d.selected, Some(0));
        let sub_idx = d.entries.iter().position(|e| e.name == "sub").unwrap();
        d.selected = Some(sub_idx);
        d.enter_selected();
        assert_eq!(d.cwd, root.join("sub"));
        assert_eq!(d.selected, None);
        d.go_up();
        assert_eq!(d.cwd, root);
        d.goto(root.join("sub").join("a.oframe"));
        assert_eq!(d.cwd, root.join("sub"));
        assert_eq!(d.selected, Some(2));
        d.goto(root.clone());

        d.make_folder();
        assert!(root.join("New Folder").is_dir());
        assert_eq!(
            d.selected.and_then(|s| d.entries.get(s)).map(|e| e.name.clone()),
            Some("New Folder".to_string())
        );
        d.make_folder();
        assert!(root.join("New Folder 2").is_dir());

        d.goto(root.clone());
        let file_idx = d
            .entries
            .iter()
            .position(|e| !e.is_dir && e.name == "b.oframe")
            .unwrap();
        d.selected = Some(file_idx);
        assert_eq!(d.confirm_path(), Some(root.join("b.oframe")));
        let dir_idx = d
            .entries
            .iter()
            .position(|e| e.is_dir && e.name == "New Folder")
            .unwrap();
        d.selected = Some(dir_idx);
        assert_eq!(d.confirm_path(), None);
        d.selected = None;
        assert_eq!(d.confirm_path(), None);

        let mut s = FileDialog::new(DialogMode::Save, DialogPurpose::SaveAs, root.clone());
        assert_eq!(s.confirm_path(), None);
        for c in "n.oframe".chars() {
            s.type_char(c);
        }
        assert_eq!(s.filename, "n.oframe");
        assert_eq!(s.confirm_path(), Some(root.join("n.oframe")));
        s.filename.clear();
        for c in "   ".chars() {
            s.type_char(c);
        }
        assert_eq!(s.confirm_path(), None, "blank filename confirms nothing");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn dialog_lists_oframe_case_insensitively() {
        let root = tempdir("dlg-ci");
        std::fs::write(root.join("lower.oframe"), "{}").unwrap();
        std::fs::write(
            root.join("upper.OFRAME"),
            r#"{"version":1,"name":"x","grid":{"w":5,"h":5},"layers":[{"name":"l","visible":true,"cells":[]}]}"#,
        )
        .unwrap();
        std::fs::write(root.join("mixed.OfRaMe"), "{}").unwrap();
        std::fs::write(root.join("notes.txt"), "x").unwrap();
        let d = FileDialog::new(DialogMode::Open, DialogPurpose::Load, root.clone());
        let names: Vec<&str> = d.entries.iter().map(|e| e.name.as_str()).collect();
        assert!(names.contains(&"lower.oframe"));
        assert!(names.contains(&"upper.OFRAME"));
        assert!(names.contains(&"mixed.OfRaMe"));
        assert!(!names.contains(&"notes.txt"));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn new_file_request_parks_three_way_choice() {
        use super::AfterSave;
        let mut app = App::new(test_doc(), None);
        app.new_file_request();
        assert_eq!(app.unsaved, None);
        assert_eq!(app.file_path, None);
        assert!(!app.dirty);
        assert_eq!(app.doc.name, "untitled");
        assert_eq!(app.cursor, (0, 0));
        app.start_stroke(2, 2, false);
        app.end_stroke();
        assert!(app.dirty);
        app.new_file_request();
        assert_eq!(app.unsaved, Some(AfterSave::New));
        assert!(app.dirty, "work kept while parked");
        assert!(app.doc.cell(2, 2).is_some());
        app.unsaved_cancel();
        assert_eq!(app.unsaved, None);
        assert!(app.dirty, "work kept after cancel");
        assert!(app.doc.cell(2, 2).is_some());
        app.new_file_request();
        app.unsaved_discard();
        assert_eq!(app.unsaved, None);
        assert_eq!(app.file_path, None);
        assert!(!app.dirty);
        assert_eq!(app.doc.cell(2, 2), None, "blanked");
        assert_eq!(app.history.selection(), None);
    }

    #[test]
    fn save_as_flow_and_load_round_trip() {
        let root = tempdir("dlg-rt");
        let mut app = App::new(test_doc(), None);
        app.start_stroke(2, 3, false);
        app.update_stroke(4, 3, false);
        app.end_stroke();
        app.open_save_as_dialog();
        assert!(app.file_dialog.is_some());
        assert_eq!(
            app.file_dialog.as_ref().unwrap().purpose,
            DialogPurpose::SaveAs
        );
        app.file_dialog.as_mut().unwrap().goto(root.clone());
        app.file_dialog.as_mut().unwrap().filename.clear();
        for c in "rt.oframe".chars() {
            app.dialog_type(c);
        }
        app.dialog_confirm();
        assert!(app.file_dialog.is_none(), "dialog closes on success");
        let path = root.join("rt.oframe");
        assert_eq!(app.file_path, Some(path.clone()));
        assert!(path.exists(), "save_as writes immediately");

        // Explicit save model: a stroke marks dirty without writing.
        app.start_stroke(5, 5, false);
        app.update_stroke(6, 5, false);
        app.end_stroke();
        assert!(app.dirty, "stroke marks dirty");
        let on_disk = omaframe::model::load_file(&path).unwrap();
        assert!(on_disk.cell(5, 5).is_none(), "no autosave");
        assert!(app.save(), "explicit save writes");
        let on_disk = omaframe::model::load_file(&path).unwrap();
        assert!(on_disk.cell(5, 5).is_some());

        let mut app2 = App::new(test_doc(), None);
        app2.open_load_dialog();
        app2.file_dialog.as_mut().unwrap().goto(root.clone());
        let idx = app2
            .file_dialog
            .as_ref()
            .unwrap()
            .entries
            .iter()
            .position(|e| !e.is_dir && e.name == "rt.oframe")
            .unwrap();
        app2.file_dialog.as_mut().unwrap().selected = Some(idx);
        app2.dialog_enter();
        assert!(app2.file_dialog.is_none());
        assert_eq!(app2.file_path, Some(path.clone()));
        assert!(app2.doc.cell(2, 3).is_some());
        assert!(app2.doc.cell(5, 5).is_some());

        app2.menu_save();
        assert!(app2.file_dialog.is_none(), "bound save needs no dialog");
        let mut app3 = App::new(test_doc(), None);
        app3.open_save_as_dialog();
        app3.file_dialog.as_mut().unwrap().goto(root.clone());
        app3.file_dialog.as_mut().unwrap().filename.clear();
        app3.dialog_confirm();
        assert!(app3.file_dialog.is_some(), "empty confirm stays open");
        assert!(app3.status_msg.starts_with("save:"));
        app3.dialog_cancel();
        assert!(app3.file_dialog.is_none());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn strokes_mark_dirty_without_autosave() {
        let root = tempdir("autosave");
        let path = root.join("a.oframe");
        let mut app = App::new(test_doc(), Some(path.clone()));
        assert!(!path.exists());
        app.start_stroke(1, 1, false);
        app.update_stroke(2, 1, false);
        app.end_stroke();
        assert!(app.dirty, "stroke marks dirty");
        assert!(!path.exists(), "no autosave on commit");
        app.undo();
        assert!(app.dirty);
        assert!(!path.exists());
        app.redo();
        assert!(!path.exists());
        assert!(app.save());
        assert!(!app.dirty);
        let doc = omaframe::model::load_file(&path).unwrap();
        assert!(doc.cell(1, 1).is_some());
        assert!(doc.cell(2, 1).is_some());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn dialog_open_cancels_active_drag() {
        let mut app = App::new(test_doc(), None);
        app.set_tool(Tool::Pencil);
        app.start_stroke(1, 1, false);
        app.update_stroke(3, 3, false);
        assert!(app.drawing);
        app.open_save_as_dialog();
        assert!(!app.drawing, "drag cancelled");
        assert!(app.select_drag.is_none());
        assert!(app.scratch.is_empty());
        assert!(app.anchor.is_none());
    }

    #[test]
    fn text_click_commits_pending_session_without_loss() {
        let mut app = App::new(test_doc(), None);
        app.set_tool(Tool::Text);
        app.start_stroke(2, 2, false);
        app.type_char('h');
        app.type_char('i');
        assert!(!app.scratch.is_empty());
        let undo_before = app.history.undo_len();
        app.start_stroke(10, 10, false);
        assert!(app.history.undo_len() >= undo_before);
        assert_eq!(app.doc.cell(2, 2).unwrap().ch, "h", "session committed");
        assert_eq!(app.text_start, Some((10, 10)));
        app.type_char('z');
        app.commit_text();
        assert_eq!(app.doc.cell(10, 10).unwrap().ch, "z");
    }

    #[test]
    fn text_backspace_crosses_newline() {
        let mut app = App::new(test_doc(), None);
        app.set_tool(Tool::Text);
        app.start_stroke(5, 5, false);
        app.type_char('h');
        app.type_char('i');
        app.text_newline();
        app.type_char('a');
        assert_eq!(app.cursor, (6, 6));
        assert_eq!(app.text_buffer, "hi\na");
        app.text_backspace();
        assert_eq!(app.cursor, (5, 6));
        app.text_backspace();
        assert_eq!(app.cursor, (7, 5), "rejoins end of previous line");
        assert_eq!(app.text_buffer, "hi");
        app.text_backspace();
        assert_eq!(app.cursor, (6, 5));
        app.commit_text();
        assert_eq!(app.doc.cell(5, 5).unwrap().ch, "h");
        assert_eq!(app.doc.cell(6, 5), None, "'i' was backspaced in-session");
    }

    #[test]
    fn text_applies_bold_italic_and_selection_bg_preview() {
        let mut app = App::new(test_doc(), None);
        app.set_tool(Tool::Text);
        app.toggle_bold();
        app.toggle_italic();
        app.start_stroke(0, 0, false);
        app.type_char('A');
        let preview = app.scratch.get(0, 0).expect("preview");
        assert!(preview.bold && preview.italic);
        assert_eq!(
            preview.bg,
            Some(PaintColor::Theme("selection".to_string()))
        );
        app.commit_text();
        let c = app.doc.cell(0, 0).expect("stamped");
        assert_eq!(c.ch, "A");
        assert!(c.bold && c.italic, "stamp keeps attributes");
        assert_eq!(c.bg, None, "stamp respects the bg pot, not the preview");
        app.bg = Some(PaintColor::Ansi(2));
        app.start_stroke(2, 0, false);
        app.type_char('B');
        app.commit_text();
        assert_eq!(app.doc.cell(2, 0).unwrap().bg, Some(PaintColor::Ansi(2)));
    }
}
