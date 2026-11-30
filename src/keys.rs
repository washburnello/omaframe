//! Keyboard control: alternate key schemes, a universal action layer, an
//! options panel, and the command palette.
//!
//! Every scheme resolves non-modifier keys to an [`Action`]; `apply` runs it
//! against [`App`]. Ctrl/Alt/Super combos are deliberately NOT resolved here:
//! they fall through to the native handler in `main.rs`, so Ctrl-S / Ctrl-Z /
//! Ctrl-K / Ctrl-Q work identically in every scheme.
//!
//! The active scheme lives in [`Options`], toggled from the Options panel
//! (`Ctrl-,`) and persisted to `~/.config/omaframe/options`.

use crossterm::event::{KeyCode, KeyModifiers};

use crate::app::{App, Tool};

// ---------------------------------------------------------------------------
// Schemes
// ---------------------------------------------------------------------------

/// Standardized keyboard control styles. `Omaframe` is the historical
/// mouse-first mapping (no bare-letter overrides); the others layer a
/// familiar editor/emulator vocabulary on top of the same [`Action`]s.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum KeyScheme {
    /// Native omaframe bindings (bare letters keep the pencil/text meaning).
    Omaframe,
    /// Arrow keys + obvious letters; the "no advanced editor" default.
    Simple,
    /// hjkl movement, insert/visual modes, `:` palette.
    Vim,
    /// QAOP movement + fire (ZX Spectrum / 8-bit emulator style).
    Retro,
    /// Aseprite/Photoshop-style tool letters for drawing.
    Drawing,
}

impl KeyScheme {
    pub const ALL: [KeyScheme; 5] = [
        KeyScheme::Omaframe,
        KeyScheme::Simple,
        KeyScheme::Vim,
        KeyScheme::Retro,
        KeyScheme::Drawing,
    ];

    pub fn label(self) -> &'static str {
        match self {
            KeyScheme::Omaframe => "omaframe",
            KeyScheme::Simple => "simple",
            KeyScheme::Vim => "vim",
            KeyScheme::Retro => "retro",
            KeyScheme::Drawing => "drawing",
        }
    }

    pub fn blurb(self) -> &'static str {
        match self {
            KeyScheme::Omaframe => "native mouse-first bindings",
            KeyScheme::Simple => "arrows move, Space draws, letters pick tools",
            KeyScheme::Vim => "hjkl move, i insert, v visual, : palette",
            KeyScheme::Retro => "QAOP move, Space fire, arrows too",
            KeyScheme::Drawing => "B/E/G/L/U/T/I/M/V tool letters",
        }
    }

    pub fn id(self) -> &'static str {
        self.label()
    }

    pub fn from_id(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|s| s.id() == id.trim().to_ascii_lowercase())
    }

    pub fn next(self) -> Self {
        let i = Self::ALL.iter().position(|s| *s == self).unwrap_or(0);
        Self::ALL[(i + 1) % Self::ALL.len()]
    }

    pub fn prev(self) -> Self {
        let i = Self::ALL.iter().position(|s| *s == self).unwrap_or(0);
        Self::ALL[(i + Self::ALL.len() - 1) % Self::ALL.len()]
    }
}

// ---------------------------------------------------------------------------
// Actions
// ---------------------------------------------------------------------------

/// One keyboard-reachable operation. Schemes map keys onto these; the
/// command palette lists the whole set.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Action {
    // cursor / viewport
    MoveUp,
    MoveDown,
    MoveLeft,
    MoveRight,
    MoveLineStart,
    MoveLineEnd,
    MoveDocStart,
    PageUp,
    PageDown,
    ScrollUp,
    ScrollDown,
    ScrollLeft,
    ScrollRight,
    CenterCursor,
    // drawing
    Draw,
    DrawSecondary,
    Cancel,
    // tools / styles
    Tool(Tool),
    NextTool,
    PrevTool,
    CycleBoxStyle,
    ToggleArrow,
    ToggleSquareLock,
    ToggleHFirst,
    ToggleBold,
    ToggleItalic,
    // paint
    CycleFg,
    CycleBg,
    SwapPots,
    // palette
    PaletteNextTab,
    PalettePrevTab,
    PaletteNextChar,
    PalettePrevChar,
    FocusSearch,
    // history / selection / clipboard
    Undo,
    Redo,
    SelectAll,
    ClearSelection,
    DeleteSelection,
    Copy,
    Cut,
    Paste,
    // layers
    LayerNext,
    LayerPrev,
    LayerToggleVisible,
    LayerAdd,
    LayerDelete,
    LayerRename,
    // widgets
    WidgetNext,
    WidgetPrev,
    WidgetStamp,
    // files
    New,
    Open,
    Save,
    SaveAs,
    Export,
    Quit,
    // view / panels
    TogglePreview,
    OpenOptions,
    OpenCommandPalette,
    OpenHelp,
}

/// Human label for the command palette and tests.
pub fn action_label(a: Action) -> &'static str {
    match a {
        Action::MoveUp => "cursor up",
        Action::MoveDown => "cursor down",
        Action::MoveLeft => "cursor left",
        Action::MoveRight => "cursor right",
        Action::MoveLineStart => "cursor line start",
        Action::MoveLineEnd => "cursor line end",
        Action::MoveDocStart => "cursor to origin",
        Action::PageUp => "cursor page up",
        Action::PageDown => "cursor page down",
        Action::ScrollUp => "scroll up",
        Action::ScrollDown => "scroll down",
        Action::ScrollLeft => "scroll left",
        Action::ScrollRight => "scroll right",
        Action::CenterCursor => "center cursor",
        Action::Draw => "draw / primary click",
        Action::DrawSecondary => "secondary click",
        Action::Cancel => "cancel / clear",
        Action::Tool(t) => match t {
            Tool::Pencil => "tool: pencil",
            Tool::Erase => "tool: erase",
            Tool::Box => "tool: box",
            Tool::Line => "tool: line",
            Tool::Color => "tool: color",
            Tool::Fill => "tool: fill",
            Tool::Dropper => "tool: dropper",
            Tool::Text => "tool: text",
            Tool::Select => "tool: select",
            Tool::Move => "tool: move",
            Tool::Pan => "tool: pan",
        },
        Action::NextTool => "next tool",
        Action::PrevTool => "previous tool",
        Action::CycleBoxStyle => "cycle box style",
        Action::ToggleArrow => "toggle arrowheads",
        Action::ToggleSquareLock => "toggle square lock",
        Action::ToggleHFirst => "toggle axis-first lock",
        Action::ToggleBold => "toggle bold",
        Action::ToggleItalic => "toggle italic",
        Action::CycleFg => "cycle foreground",
        Action::CycleBg => "cycle background",
        Action::SwapPots => "swap fg/bg pots",
        Action::PaletteNextTab => "next palette tab",
        Action::PalettePrevTab => "previous palette tab",
        Action::PaletteNextChar => "next palette char",
        Action::PalettePrevChar => "previous palette char",
        Action::FocusSearch => "focus palette search",
        Action::Undo => "undo",
        Action::Redo => "redo",
        Action::SelectAll => "select all",
        Action::ClearSelection => "clear selection",
        Action::DeleteSelection => "delete selection / cell",
        Action::Copy => "copy",
        Action::Cut => "cut",
        Action::Paste => "paste",
        Action::LayerNext => "next layer",
        Action::LayerPrev => "previous layer",
        Action::LayerToggleVisible => "toggle layer visibility",
        Action::LayerAdd => "add layer",
        Action::LayerDelete => "delete active layer",
        Action::LayerRename => "rename active layer",
        Action::WidgetNext => "next widget kind",
        Action::WidgetPrev => "previous widget kind",
        Action::WidgetStamp => "stamp armed widget",
        Action::New => "new file",
        Action::Open => "open file",
        Action::Save => "save",
        Action::SaveAs => "save as",
        Action::Export => "export to clipboard",
        Action::Quit => "quit",
        Action::TogglePreview => "toggle dark/light preview",
        Action::OpenOptions => "open options",
        Action::OpenCommandPalette => "open command palette",
        Action::OpenHelp => "keyboard cheat sheet",
    }
}

/// Cheat-sheet rows `(keys, meaning)` for the active scheme: the universal
/// chords first, then that scheme's movement/tool vocabulary.
pub fn cheat_sheet(scheme: KeyScheme) -> Vec<(&'static str, &'static str)> {
    let mut v: Vec<(&'static str, &'static str)> = vec![
        ("F1 / Ctrl-K", "command palette"),
        ("F2 / Ctrl-,", "options"),
        ("F3", "this cheat sheet"),
        ("Ctrl-S", "save"),
        ("Ctrl-Shift-S", "save as"),
        ("Ctrl-O / Ctrl-N", "open / new"),
        ("Ctrl-Q", "quit"),
        ("Ctrl-Z / Ctrl-Y", "undo / redo"),
        ("Ctrl-A", "select all"),
        ("Ctrl-C / Ctrl-X", "copy / cut"),
        ("Ctrl-V", "paste"),
        ("Ctrl-E", "export to clipboard"),
        ("Ctrl-P", "toggle preview"),
        ("Ctrl-T", "tool picker"),
        ("Tab / Shift-Tab", "next / prev layer"),
        ("Arrows", "move cursor"),
        ("Space", "draw / primary click"),
        ("Shift-Space", "secondary click"),
        ("Esc", "cancel / clear selection"),
        ("Delete", "delete cell / selection"),
    ];
    match scheme {
        KeyScheme::Omaframe => v.extend([
            ("L", "cycle box style"),
            ("A", "toggle arrowheads"),
            ("[ ]", "palette tab"),
            ("Space / Enter", "primary click (except text, pencil)"),
            ("Shift-Space", "secondary click (except text, pencil)"),
            ("Space (pencil)", "blank/transparent char"),
        ]),
        KeyScheme::Simple => v.extend([
            ("p e b l c f d t s m", "tools (pencil…move)"),
            ("1-9 0", "tools by number"),
            ("r", "cycle box style"),
            ("h", "axis-first lock"),
            ("= -", "cycle fg / bg"),
            ("\\", "swap fg/bg pots"),
            ("[ ]", "palette tab"),
            (", .", "palette char"),
            ("w / W", "next / prev widget"),
            ("g", "toggle preview"),
            ("u / U", "undo / redo"),
        ]),
        KeyScheme::Vim => v.extend([
            ("h j k l", "move left/down/up/right"),
            ("i", "pencil (insert)"),
            ("x", "delete"),
            ("r", "box"),
            ("v", "select"),
            ("t", "text"),
            ("y d p", "copy / cut / paste"),
            ("u / U", "undo / redo"),
            ("a / c", "select all / clear"),
            ("n / N", "next / prev layer"),
            ("f", "cycle box style"),
            ("g / G", "origin / center"),
            ("0 / $", "line start / end"),
            ("1-9", "tools by number"),
            ("/", "palette search"),
            (":", "command palette"),
        ]),
        KeyScheme::Retro => v.extend([
            ("Q A O P", "up / down / left / right"),
            ("Space", "fire (draw / commit)"),
            ("n e b l f d t s m c", "tools"),
            ("x", "swap pots"),
        ]),
        KeyScheme::Drawing => v.extend([
            ("B", "pencil (brush)"),
            ("E", "eraser"),
            ("G", "fill (paint bucket)"),
            ("L", "line"),
            ("U / R", "rectangle (box)"),
            ("T", "text"),
            ("I", "eyedropper"),
            ("M", "marquee (select)"),
            ("V", "move"),
            ("X", "swap fg/bg"),
            ("[ ]", "palette char"),
        ]),
    }
    v
}

/// The command palette's full, ordered action list.
pub fn catalog() -> Vec<Action> {
    vec![
        Action::Draw, Action::DrawSecondary, Action::Cancel, Action::Undo, Action::Redo,
        Action::MoveUp, Action::MoveDown, Action::MoveLeft, Action::MoveRight,
        Action::MoveLineStart, Action::MoveLineEnd, Action::MoveDocStart,
        Action::PageUp, Action::PageDown,
        Action::ScrollUp, Action::ScrollDown, Action::ScrollLeft, Action::ScrollRight,
        Action::CenterCursor,
        Action::Tool(Tool::Pencil), Action::Tool(Tool::Erase), Action::Tool(Tool::Box),
        Action::Tool(Tool::Line), Action::Tool(Tool::Color), Action::Tool(Tool::Fill),
        Action::Tool(Tool::Dropper), Action::Tool(Tool::Text),
        Action::Tool(Tool::Select), Action::Tool(Tool::Move), Action::Tool(Tool::Pan),
        Action::NextTool, Action::PrevTool,
        Action::CycleBoxStyle, Action::ToggleArrow, Action::ToggleSquareLock,
        Action::ToggleHFirst, Action::ToggleBold, Action::ToggleItalic,
        Action::CycleFg, Action::CycleBg, Action::SwapPots,
        Action::PaletteNextTab, Action::PalettePrevTab, Action::PaletteNextChar,
        Action::PalettePrevChar, Action::FocusSearch,
        Action::SelectAll, Action::ClearSelection, Action::DeleteSelection,
        Action::Copy, Action::Cut, Action::Paste,
        Action::LayerNext, Action::LayerPrev, Action::LayerToggleVisible,
        Action::LayerAdd, Action::LayerDelete, Action::LayerRename,
        Action::WidgetNext, Action::WidgetPrev, Action::WidgetStamp,
        Action::New, Action::Open, Action::Save, Action::SaveAs, Action::Export,
        Action::Quit, Action::TogglePreview, Action::OpenOptions, Action::OpenHelp,
    ]
}

// ---------------------------------------------------------------------------
// Options
// ---------------------------------------------------------------------------

/// User options, toggled from the Options panel and persisted to the config
/// dir. Unknown file keys are ignored (forward-compatible).
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Options {
    pub key_scheme: KeyScheme,
    /// Cursor wraps at the grid edges instead of stopping.
    pub wrap_cursor: bool,
    /// Ask before quitting even when the document is clean.
    pub confirm_quit: bool,
    /// Process mouse events (keyboard stays fully available either way).
    pub mouse_enabled: bool,
    /// In the native scheme, arrow keys follow/update a live stroke too
    /// (keyboard drawing without switching schemes).
    pub arrow_draws: bool,
    /// Keep the palette search focused after picking a glyph.
    pub keep_search: bool,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            key_scheme: KeyScheme::Omaframe,
            wrap_cursor: false,
            confirm_quit: false,
            mouse_enabled: true,
            arrow_draws: false,
            keep_search: false,
        }
    }
}

/// One editable option row: stable id, label, current value string.
pub struct OptionRow {
    pub id: &'static str,
    pub label: &'static str,
    pub value: String,
}

impl Options {
    pub fn rows(&self) -> Vec<OptionRow> {
        vec![
            OptionRow { id: "scheme", label: "keyboard scheme", value: self.key_scheme.label().to_string() },
            OptionRow { id: "wrap", label: "wrap cursor at edges", value: onoff(self.wrap_cursor) },
            OptionRow { id: "confirm_quit", label: "confirm quit when clean", value: onoff(self.confirm_quit) },
            OptionRow { id: "mouse", label: "mouse enabled", value: onoff(self.mouse_enabled) },
            OptionRow { id: "arrow_draws", label: "arrows draw (native scheme)", value: onoff(self.arrow_draws) },
            OptionRow { id: "keep_search", label: "keep search focused", value: onoff(self.keep_search) },
        ]
    }

    /// Cycle the option with `id` in `dir` (+1/-1). Unknown ids are no-ops.
    pub fn cycle(&mut self, id: &str, dir: i32) {
        match id {
            "scheme" => {
                self.key_scheme = if dir < 0 { self.key_scheme.prev() } else { self.key_scheme.next() };
            }
            "wrap" => self.wrap_cursor = !self.wrap_cursor,
            "confirm_quit" => self.confirm_quit = !self.confirm_quit,
            "mouse" => self.mouse_enabled = !self.mouse_enabled,
            "arrow_draws" => self.arrow_draws = !self.arrow_draws,
            "keep_search" => self.keep_search = !self.keep_search,
            _ => {}
        }
    }

    fn to_text(&self) -> String {
        format!(
            "key_scheme={}\nwrap_cursor={}\nconfirm_quit={}\nmouse_enabled={}\narrow_draws={}\nkeep_search={}\n",
            self.key_scheme.id(),
            self.wrap_cursor as u8,
            self.confirm_quit as u8,
            self.mouse_enabled as u8,
            self.arrow_draws as u8,
            self.keep_search as u8,
        )
    }

    fn from_text(s: &str) -> Self {
        let mut o = Options::default();
        for line in s.lines() {
            let Some((k, v)) = line.split_once('=') else { continue };
            let k = k.trim();
            let v = v.trim();
            let b = || matches!(v, "1" | "true" | "yes" | "on");
            match k {
                "key_scheme" => {
                    if let Some(s) = KeyScheme::from_id(v) {
                        o.key_scheme = s;
                    }
                }
                "wrap_cursor" => o.wrap_cursor = b(),
                "confirm_quit" => o.confirm_quit = b(),
                "mouse_enabled" => o.mouse_enabled = b(),
                "arrow_draws" => o.arrow_draws = b(),
                "keep_search" => o.keep_search = b(),
                _ => {}
            }
        }
        o
    }

    /// Load from `~/.config/omaframe/options` (defaults when missing).
    pub fn load() -> Self {
        let Some(path) = crate::app::config_file("options") else {
            return Self::default();
        };
        match std::fs::read_to_string(path) {
            Ok(s) => Self::from_text(&s),
            Err(_) => Self::default(),
        }
    }

    /// Persist best-effort (never fails the app on IO errors).
    pub fn save(&self) {
        let Some(path) = crate::app::config_file("options") else {
            return;
        };
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let _ = std::fs::write(path, self.to_text());
    }
}

fn onoff(b: bool) -> String {
    if b { "on".to_string() } else { "off".to_string() }
}

// ---------------------------------------------------------------------------
// Command palette state
// ---------------------------------------------------------------------------

/// Command-palette overlay state: a filter query and a cursor into the
/// filtered action list.
#[derive(Clone, Debug, Default)]
pub struct CommandPalette {
    pub query: String,
    pub sel: usize,
}

impl CommandPalette {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn filtered(&self) -> Vec<Action> {
        let q = self.query.trim().to_ascii_lowercase();
        catalog()
            .into_iter()
            .filter(|a| q.is_empty() || action_label(*a).to_ascii_lowercase().contains(&q))
            .collect()
    }

    pub fn move_sel(&mut self, dir: i32) {
        let n = self.filtered().len();
        if n == 0 {
            self.sel = 0;
            return;
        }
        let cur = self.sel.min(n - 1) as i32;
        self.sel = (cur + dir).rem_euclid(n as i32) as usize;
    }

    pub fn push(&mut self, c: char) {
        if !c.is_control() {
            self.query.push(c);
            self.sel = 0;
        }
    }

    pub fn pop(&mut self) {
        self.query.pop();
        self.sel = 0;
    }
}

// ---------------------------------------------------------------------------
// Resolve
// ---------------------------------------------------------------------------

/// True when a scheme should intercept bare keys. Omaframe keeps its native
/// handling; a live Text session always wins so typing is never hijacked.
pub fn active(scheme: KeyScheme, app: &App) -> bool {
    scheme != KeyScheme::Omaframe && !(app.tool == Tool::Text && app.is_text_session())
}

/// Map a non-modifier key to an [`Action`] for the active scheme. Returns
/// `None` when the key is unbound (the caller may fall through). Ctrl/Alt/
/// Super combos are never resolved (native bindings).
pub fn resolve(scheme: KeyScheme, code: KeyCode, mods: KeyModifiers) -> Option<Action> {
    if mods.intersects(KeyModifiers::CONTROL | KeyModifiers::ALT | KeyModifiers::SUPER) {
        return None;
    }
    // Arrows work in every alternate scheme.
    if let Some(a) = arrow_action(code) {
        return Some(a);
    }
    let ch = match code {
        KeyCode::Char(c) => c,
        KeyCode::Enter => '\n',
        KeyCode::Backspace => return Some(Action::DeleteSelection),
        KeyCode::Delete => return Some(Action::DeleteSelection),
        KeyCode::Home => return Some(Action::MoveLineStart),
        KeyCode::End => return Some(Action::MoveLineEnd),
        KeyCode::PageUp => return Some(Action::PageUp),
        KeyCode::PageDown => return Some(Action::PageDown),
        _ => return None,
    };
    // Space is the primary click in every alternate scheme; Shift+Space is
    // the secondary click (native keeps its pencil-space meaning).
    if scheme != KeyScheme::Omaframe && ch == ' ' {
        return Some(if mods.contains(KeyModifiers::SHIFT) {
            Action::DrawSecondary
        } else {
            Action::Draw
        });
    }
    match scheme {
        KeyScheme::Omaframe => None,
        KeyScheme::Simple => simple(ch, mods),
        KeyScheme::Vim => vim(ch),
        KeyScheme::Retro => retro(ch),
        KeyScheme::Drawing => drawing(ch),
    }
}

fn arrow_action(code: KeyCode) -> Option<Action> {
    match code {
        KeyCode::Up => Some(Action::MoveUp),
        KeyCode::Down => Some(Action::MoveDown),
        KeyCode::Left => Some(Action::MoveLeft),
        KeyCode::Right => Some(Action::MoveRight),
        _ => None,
    }
}

fn tool_by_index(ch: char) -> Option<Action> {
    let idx = match ch {
        '1' => 0,
        '2' => 1,
        '3' => 2,
        '4' => 3,
        '5' => 4,
        '6' => 5,
        '7' => 6,
        '8' => 7,
        '9' => 8,
        '0' => 9,
        _ => return None,
    };
    const TOOLS: [Tool; 10] = [
        Tool::Pencil, Tool::Erase, Tool::Box, Tool::Line, Tool::Color,
        Tool::Fill, Tool::Dropper, Tool::Text, Tool::Select, Tool::Move,
    ];
    Some(Action::Tool(TOOLS[idx]))
}

fn simple(ch: char, mods: KeyModifiers) -> Option<Action> {
    if let Some(a) = tool_by_index(ch) {
        return Some(a);
    }
    let shift = mods.contains(KeyModifiers::SHIFT);
    match ch {
        ' ' => Some(Action::Draw),
        '\n' => Some(Action::Draw),
        '[' => Some(Action::PalettePrevTab),
        ']' => Some(Action::PaletteNextTab),
        ',' => Some(Action::PalettePrevChar),
        '.' => Some(Action::PaletteNextChar),
        '=' => Some(Action::CycleFg),
        '-' => Some(Action::CycleBg),
        '\\' => Some(Action::SwapPots),
        'x' => Some(Action::ToggleSquareLock),
        _ => match ch.to_ascii_lowercase() {
            'p' => Some(Action::Tool(Tool::Pencil)),
            'e' => Some(Action::Tool(Tool::Erase)),
            'b' => Some(Action::Tool(Tool::Box)),
            'l' => Some(Action::Tool(Tool::Line)),
            'c' => Some(Action::Tool(Tool::Color)),
            'f' => Some(Action::Tool(Tool::Fill)),
            'd' => Some(Action::Tool(Tool::Dropper)),
            't' => Some(Action::Tool(Tool::Text)),
            's' => Some(Action::Tool(Tool::Select)),
            'm' => Some(Action::Tool(Tool::Move)),
            'a' => Some(Action::SelectAll),
            'g' => Some(Action::TogglePreview),
            'h' => Some(Action::ToggleHFirst),
            'r' => Some(Action::CycleBoxStyle),
            'w' if shift => Some(Action::WidgetPrev),
            'w' => Some(Action::WidgetNext),
            'u' if shift => Some(Action::Redo),
            'u' => Some(Action::Undo),
            _ => None,
        },
    }
}

fn vim(ch: char) -> Option<Action> {
    if ch == '0' {
        return Some(Action::MoveLineStart);
    }
    if let Some(a) = tool_by_index(ch) {
        return Some(a);
    }
    match ch {
        ' ' => Some(Action::Draw),
        '\n' => Some(Action::Draw),
        ':' | ';' => Some(Action::OpenCommandPalette),
        '/' => Some(Action::FocusSearch),
        '$' => Some(Action::MoveLineEnd),
        '[' => Some(Action::PalettePrevTab),
        ']' => Some(Action::PaletteNextTab),
        _ => match ch {
            'h' => Some(Action::MoveLeft),
            'j' => Some(Action::MoveDown),
            'k' => Some(Action::MoveUp),
            'l' => Some(Action::MoveRight),
            'g' => Some(Action::MoveDocStart),
            'G' => Some(Action::CenterCursor),
            'i' => Some(Action::Tool(Tool::Pencil)),
            'x' => Some(Action::DeleteSelection),
            'r' => Some(Action::Tool(Tool::Box)),
            'v' | 'V' => Some(Action::Tool(Tool::Select)),
            'y' => Some(Action::Copy),
            'p' => Some(Action::Paste),
            'd' => Some(Action::Cut),
            'U' => Some(Action::Redo),
            'u' => Some(Action::Undo),
            'a' => Some(Action::SelectAll),
            'c' => Some(Action::ClearSelection),
            'n' => Some(Action::LayerNext),
            'N' => Some(Action::LayerPrev),
            'f' => Some(Action::CycleBoxStyle),
            't' => Some(Action::Tool(Tool::Text)),
            _ => None,
        },
    }
}

fn retro(ch: char) -> Option<Action> {
    if let Some(a) = tool_by_index(ch) {
        return Some(a);
    }
    match ch.to_ascii_lowercase() {
        'q' => Some(Action::MoveUp),
        'a' => Some(Action::MoveDown),
        'o' => Some(Action::MoveLeft),
        'p' => Some(Action::MoveRight),
        ' ' => Some(Action::Draw),
        '\n' => Some(Action::Draw),
        'n' => Some(Action::Tool(Tool::Pencil)),
        'e' => Some(Action::Tool(Tool::Erase)),
        'b' => Some(Action::Tool(Tool::Box)),
        'l' => Some(Action::Tool(Tool::Line)),
        'f' => Some(Action::Tool(Tool::Fill)),
        'd' => Some(Action::Tool(Tool::Dropper)),
        't' => Some(Action::Tool(Tool::Text)),
        's' => Some(Action::Tool(Tool::Select)),
        'm' => Some(Action::Tool(Tool::Move)),
        'c' => Some(Action::Tool(Tool::Color)),
        'x' => Some(Action::SwapPots),
        _ => None,
    }
}

fn drawing(ch: char) -> Option<Action> {
    if let Some(a) = tool_by_index(ch) {
        return Some(a);
    }
    match ch {
        ' ' => Some(Action::Draw),
        '\n' => Some(Action::Draw),
        '[' => Some(Action::PalettePrevChar),
        ']' => Some(Action::PaletteNextChar),
        '-' => Some(Action::CycleFg),
        '=' => Some(Action::CycleBg),
        _ => match ch.to_ascii_lowercase() {
            'b' => Some(Action::Tool(Tool::Pencil)),
            'e' => Some(Action::Tool(Tool::Erase)),
            'g' => Some(Action::Tool(Tool::Fill)),
            'l' => Some(Action::Tool(Tool::Line)),
            'u' | 'r' => Some(Action::Tool(Tool::Box)),
            't' => Some(Action::Tool(Tool::Text)),
            'i' => Some(Action::Tool(Tool::Dropper)),
            'm' => Some(Action::Tool(Tool::Select)),
            'v' => Some(Action::Tool(Tool::Move)),
            'x' => Some(Action::SwapPots),
            'a' => Some(Action::SelectAll),
            'w' => Some(Action::WidgetNext),
            _ => None,
        },
    }
}

// ---------------------------------------------------------------------------
// Apply
// ---------------------------------------------------------------------------

/// Run an [`Action`] against the app. Returns true when it did something.
pub fn apply(app: &mut App, action: Action) -> bool {
    match action {
        Action::MoveUp => app.key_move(0, -1),
        Action::MoveDown => app.key_move(0, 1),
        Action::MoveLeft => app.key_move(-1, 0),
        Action::MoveRight => app.key_move(1, 0),
        Action::MoveLineStart => app.key_move_to_home(),
        Action::MoveLineEnd => app.key_move_to_end(),
        Action::MoveDocStart => app.key_move_to_origin(),
        Action::PageUp => app.key_move(0, -(app.visible.1.max(1))),
        Action::PageDown => app.key_move(0, app.visible.1.max(1)),
        Action::ScrollUp => app.scroll_viewport(0, -1),
        Action::ScrollDown => app.scroll_viewport(0, 1),
        Action::ScrollLeft => app.scroll_viewport(-1, 0),
        Action::ScrollRight => app.scroll_viewport(1, 0),
        Action::CenterCursor => app.center_cursor(),
        Action::Draw => app.key_draw(false),
        Action::DrawSecondary => app.key_draw(true),
        Action::Cancel => app.key_cancel(),
        Action::Tool(t) => {
            app.set_tool(t);
            return true;
        }
        Action::NextTool => {
            app.cycle_tool(1);
            return true;
        }
        Action::PrevTool => {
            app.cycle_tool(-1);
            return true;
        }
        Action::CycleBoxStyle => app.cycle_box_style(),
        Action::ToggleArrow => app.toggle_arrow(),
        Action::ToggleSquareLock => app.toggle_square_lock(),
        Action::ToggleHFirst => app.toggle_hfirst_lock(),
        Action::ToggleBold => app.toggle_bold(),
        Action::ToggleItalic => app.toggle_italic(),
        Action::CycleFg => app.cycle_fg(),
        Action::CycleBg => app.cycle_bg(),
        Action::SwapPots => app.swap_pots(),
        Action::PaletteNextTab => app.cycle_palette_tab(1),
        Action::PalettePrevTab => app.cycle_palette_tab(-1),
        Action::PaletteNextChar => app.cycle_pencil_char(1),
        Action::PalettePrevChar => app.cycle_pencil_char(-1),
        Action::FocusSearch => app.focus_search(),
        Action::Undo => app.undo(),
        Action::Redo => app.redo(),
        Action::SelectAll => app.select_all(),
        Action::ClearSelection => app.clear_selection(),
        Action::DeleteSelection => app.delete_at_cursor(),
        Action::Copy => app.copy_to_clipboard(),
        Action::Cut => app.cut_selection(),
        Action::Paste => app.paste_clipboard(),
        Action::LayerNext => app.cycle_layer(1),
        Action::LayerPrev => app.cycle_layer(-1),
        Action::LayerToggleVisible => {
            app.toggle_layer_visible(app.doc.active);
        }
        Action::LayerAdd => app.add_layer(),
        Action::LayerDelete => {
            if !app.is_protected_layer(app.doc.active) {
                app.arm_or_delete_layer(app.doc.active);
            }
        }
        Action::LayerRename => {
            let idx = app.doc.active;
            app.start_layer_rename(idx);
        }
        Action::WidgetNext => app.cycle_widget_kind(1),
        Action::WidgetPrev => app.cycle_widget_kind(-1),
        Action::WidgetStamp => app.stamp_armed_widget_at_cursor(),
        Action::New => app.new_file_request(),
        Action::Open => app.open_load_dialog(),
        Action::Save => app.menu_save(),
        Action::SaveAs => app.open_save_as_dialog(),
        Action::Export => app.export_clipboard_text(),
        Action::Quit => app.request_quit(),
        Action::TogglePreview => app.toggle_preview(),
        Action::OpenOptions => app.open_options(),
        Action::OpenCommandPalette => app.open_command_palette(),
        Action::OpenHelp => app.toggle_help(),
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::App;
    use omaframe::model::Document;

    fn test_app() -> App {
        let mut a = App::new(Document::new("t", 40, 20), None);
        // Hermetic: never read the developer's real options file.
        a.options = Options::default();
        a
    }

    #[test]
    fn scheme_ids_round_trip_and_cycle() {
        for s in KeyScheme::ALL {
            assert_eq!(KeyScheme::from_id(s.id()), Some(s), "{s:?}");
        }
        assert_eq!(KeyScheme::Omaframe.next(), KeyScheme::Simple);
        assert_eq!(KeyScheme::Omaframe.prev(), KeyScheme::Drawing);
    }

    #[test]
    fn vim_hjkl_and_palette() {
        let none = KeyModifiers::empty();
        for (ch, act) in [
            ('h', Action::MoveLeft),
            ('j', Action::MoveDown),
            ('k', Action::MoveUp),
            ('l', Action::MoveRight),
            ('i', Action::Tool(Tool::Pencil)),
            ('x', Action::DeleteSelection),
            ('v', Action::Tool(Tool::Select)),
            (':', Action::OpenCommandPalette),
        ] {
            assert_eq!(resolve(KeyScheme::Vim, KeyCode::Char(ch), none), Some(act), "{ch}");
        }
    }

    #[test]
    fn ctrl_and_alt_are_never_resolved() {
        for s in KeyScheme::ALL {
            assert_eq!(resolve(s, KeyCode::Char('s'), KeyModifiers::CONTROL), None);
            assert_eq!(resolve(s, KeyCode::Char('k'), KeyModifiers::ALT), None);
        }
    }

    #[test]
    fn simple_letters_numbers_and_space() {
        let none = KeyModifiers::empty();
        assert_eq!(resolve(KeyScheme::Simple, KeyCode::Char('b'), none), Some(Action::Tool(Tool::Box)));
        assert_eq!(resolve(KeyScheme::Simple, KeyCode::Char(' '), none), Some(Action::Draw));
        assert_eq!(resolve(KeyScheme::Simple, KeyCode::Char('2'), none), Some(Action::Tool(Tool::Erase)));
    }

    #[test]
    fn shift_space_is_secondary_click() {
        assert_eq!(
            resolve(KeyScheme::Simple, KeyCode::Char(' '), KeyModifiers::empty()),
            Some(Action::Draw)
        );
        assert_eq!(
            resolve(KeyScheme::Simple, KeyCode::Char(' '), KeyModifiers::SHIFT),
            Some(Action::DrawSecondary)
        );
    }

    #[test]
    fn retro_qaop_and_fire() {
        let none = KeyModifiers::empty();
        assert_eq!(resolve(KeyScheme::Retro, KeyCode::Char('q'), none), Some(Action::MoveUp));
        assert_eq!(resolve(KeyScheme::Retro, KeyCode::Char('a'), none), Some(Action::MoveDown));
        assert_eq!(resolve(KeyScheme::Retro, KeyCode::Char('o'), none), Some(Action::MoveLeft));
        assert_eq!(resolve(KeyScheme::Retro, KeyCode::Char('p'), none), Some(Action::MoveRight));
        assert_eq!(resolve(KeyScheme::Retro, KeyCode::Char(' '), none), Some(Action::Draw));
    }

    #[test]
    fn drawing_scheme_tool_letters() {
        let none = KeyModifiers::empty();
        assert_eq!(resolve(KeyScheme::Drawing, KeyCode::Char('b'), none), Some(Action::Tool(Tool::Pencil)));
        assert_eq!(resolve(KeyScheme::Drawing, KeyCode::Char('g'), none), Some(Action::Tool(Tool::Fill)));
        assert_eq!(resolve(KeyScheme::Drawing, KeyCode::Char('i'), none), Some(Action::Tool(Tool::Dropper)));
        assert_eq!(resolve(KeyScheme::Drawing, KeyCode::Char('x'), none), Some(Action::SwapPots));
    }

    #[test]
    fn keyboard_draw_box_via_actions() {
        let mut a = test_app();
        a.set_tool(Tool::Box);
        a.cursor = (2, 2);
        apply(&mut a, Action::Draw); // anchor
        apply(&mut a, Action::MoveRight);
        apply(&mut a, Action::MoveRight);
        apply(&mut a, Action::MoveDown);
        apply(&mut a, Action::Draw); // commit
        let b = omaframe::model::content_bounds(&a.doc).expect("box drawn");
        assert!(b.w >= 3 && b.h >= 2, "bounds {b:?}");
    }

    #[test]
    fn keyboard_stamps_armed_widget() {
        let mut a = test_app();
        a.cycle_widget_kind(1);
        assert!(a.pending_widget.is_some());
        apply(&mut a, Action::WidgetStamp);
        assert!(omaframe::model::content_bounds(&a.doc).is_some());
    }

    #[test]
    fn swap_pots_reverses() {
        use omaframe::model::PaintColor;
        let mut a = test_app();
        a.fg = PaintColor::Ansi(3);
        a.bg = Some(PaintColor::Ansi(5));
        apply(&mut a, Action::SwapPots);
        assert_eq!(a.fg, PaintColor::Ansi(5));
        assert_eq!(a.bg, Some(PaintColor::Ansi(3)));
    }

    #[test]
    fn cheat_sheet_has_universal_and_scheme_rows() {
        let vim = cheat_sheet(KeyScheme::Vim);
        assert!(vim.iter().any(|(k, _)| k.contains("Ctrl-K")));
        assert!(vim.iter().any(|(k, v)| *k == "h j k l" && v.contains("move")));
        assert!(cheat_sheet(KeyScheme::Simple)
            .iter()
            .any(|(k, _)| *k == "1-9 0"));
        assert!(cheat_sheet(KeyScheme::Drawing)
            .iter()
            .any(|(k, v)| *k == "G" && v.contains("fill")));
        // Every scheme's sheet includes the way out.
        for s in KeyScheme::ALL {
            assert!(cheat_sheet(s).iter().any(|(_, v)| v.contains("cheat sheet")));
        }
    }

    #[test]
    fn options_text_round_trips() {
        let o = Options {
            key_scheme: KeyScheme::Vim,
            wrap_cursor: true,
            mouse_enabled: false,
            arrow_draws: true,
            keep_search: true,
            ..Options::default()
        };
        let t = o.to_text();
        assert_eq!(Options::from_text(&t), o);
        // Unknown keys are ignored (forward-compatible).
        assert_eq!(Options::from_text(&(t + "future_key=1\n")), o);
    }

    #[test]
    fn options_cycle_scheme_and_toggles() {
        let mut o = Options::default();
        assert_eq!(o.key_scheme, KeyScheme::Omaframe);
        o.cycle("scheme", 1);
        assert_eq!(o.key_scheme, KeyScheme::Simple);
        o.cycle("scheme", -1);
        assert_eq!(o.key_scheme, KeyScheme::Omaframe);
        o.cycle("wrap", 1);
        assert!(o.wrap_cursor);
        o.cycle("wrap", 1);
        assert!(!o.wrap_cursor);
    }

    #[test]
    fn command_palette_filters_and_moves() {
        let mut cp = CommandPalette::new();
        for c in "undo".chars() {
            cp.push(c);
        }
        let f = cp.filtered();
        assert!(f.contains(&Action::Undo), "{f:?}");
        assert!(!f.contains(&Action::Paste), "{f:?}");
        cp.move_sel(1);
        assert!(cp.sel < f.len().max(1));
    }

    #[test]
    fn wrap_cursor_option_wraps() {
        let mut a = test_app();
        a.options.wrap_cursor = true;
        a.cursor = (0, 0);
        apply(&mut a, Action::MoveLeft);
        assert_eq!(a.cursor.0, a.doc.grid.0 as i32 - 1);
    }
}
