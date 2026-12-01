//! Keyboard control: one key map, a universal action layer, an options panel,
//! and the command palette.
//!
//! Non-modifier keys resolve to an [`Action`]; `apply` runs it against
//! [`App`]. Ctrl/Alt/Super combos are deliberately NOT resolved here: they
//! fall through to the native handler in `main.rs`, so Ctrl-S / Ctrl-Z /
//! Ctrl-K / Ctrl-Q keep their meanings.

use crossterm::event::{KeyCode, KeyModifiers};

use crate::app::{App, Tool};

// ---------------------------------------------------------------------------
// Actions
// ---------------------------------------------------------------------------

/// One keyboard-reachable operation. The key map and the command palette use
/// these; the palette lists the whole set.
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
    FlattenWidget,
    // widget styles
    BrowseWidgets,
    NextWidgetStyle,
    PrevWidgetStyle,
    DuplicateStyle,
    RenameStyle,
    DeleteStyle,
    EditWidgetStyle,
    UpdateStylesFromLibrary,
    NewWidget,
    SaveSelectionAsWidget,
    EditWidget,
    ToggleRepeatRow,
    ToggleRepeatCol,
    AddTextSlot,
    RenameTextSlot,
    DeleteTextSlot,
    CycleSlotAlign,
    SaveWidgetAs,
    // files
    New,
    Open,
    Save,
    SaveAs,
    Export,
    Quit,
    // view / panels
    TogglePreview,
    ToggleWidgetAnimation,
    OpenOptions,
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
        Action::FlattenWidget => "flatten widget",
        Action::BrowseWidgets => "browse widgets",
        Action::NextWidgetStyle => "next widget style",
        Action::PrevWidgetStyle => "previous widget style",
        Action::DuplicateStyle => "duplicate style",
        Action::RenameStyle => "rename style",
        Action::DeleteStyle => "delete style",
        Action::EditWidgetStyle => "edit widget style",
        Action::UpdateStylesFromLibrary => "update widget styles from library",
        Action::NewWidget => "new widget",
        Action::SaveSelectionAsWidget => "save selection as widget",
        Action::EditWidget => "edit widget",
        Action::ToggleRepeatRow => "toggle repeat row",
        Action::ToggleRepeatCol => "toggle repeat column",
        Action::AddTextSlot => "add text slot",
        Action::RenameTextSlot => "rename text slot",
        Action::DeleteTextSlot => "delete text slot",
        Action::CycleSlotAlign => "cycle slot align",
        Action::SaveWidgetAs => "save widget as",
        Action::New => "new file",
        Action::Open => "open file",
        Action::Save => "save",
        Action::SaveAs => "save as",
        Action::Export => "export to clipboard",
        Action::Quit => "quit",
        Action::TogglePreview => "toggle dark/light preview",
        Action::ToggleWidgetAnimation => "toggle widget animation",
        Action::OpenOptions => "open options",
        Action::OpenHelp => "keyboard cheat sheet",
    }
}

/// Cheat-sheet rows `(keys, meaning)`: the universal chords first, then the
/// one key map's movement, tool and palette vocabulary.
pub fn cheat_sheet() -> Vec<(&'static str, &'static str)> {
    vec![
        ("F1 / Ctrl-K", "command palette"),
        ("F2 / Ctrl-,", "options"),
        ("F3", "this cheat sheet"),
        ("Ctrl-S", "save"),
        ("Ctrl-Shift-S", "save as"),
        ("Ctrl-O / Ctrl-N", "open / new"),
        ("Ctrl-Q", "quit"),
        ("Ctrl-Z / Ctrl-Y", "undo / redo"),
        ("Ctrl-Shift-Z", "also redo"),
        ("Ctrl-A", "select all"),
        ("Ctrl-C / Ctrl-X", "copy / cut"),
        ("Ctrl-V", "paste"),
        ("Ctrl-E", "export to clipboard"),
        ("Ctrl-P", "toggle preview"),
        ("Ctrl-T", "highlight tool keys"),
        ("Tab / Shift-Tab", "next / prev layer"),
        ("Arrows", "move cursor"),
        ("Space / Enter", "primary click (start / finish)"),
        ("Shift-Space", "secondary click"),
        ("Esc", "cancel / clear selection"),
        ("Delete / Backspace", "delete cell / selection"),
        ("p e b l f i", "pencil erase box line fill dropper"),
        ("t s c h", "text select color pan"),
        ("[ ]", "previous / next palette tab"),
        ("/", "focus palette search"),
        ("B", "box: toggle square lock"),
        ("L", "line: toggle axis-first lock"),
        ("r v (builder)", "toggle repeat row / column"),
        ("n (builder)", "add text slot from selection"),
    ]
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
        Action::Tool(Tool::Select), Action::Tool(Tool::Pan),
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
        Action::FlattenWidget,
        Action::BrowseWidgets, Action::NextWidgetStyle, Action::PrevWidgetStyle,
        Action::DuplicateStyle, Action::RenameStyle, Action::DeleteStyle,
        Action::EditWidgetStyle,
        Action::UpdateStylesFromLibrary,
        Action::NewWidget, Action::SaveSelectionAsWidget, Action::EditWidget,
        Action::ToggleRepeatRow, Action::ToggleRepeatCol,
        Action::AddTextSlot, Action::RenameTextSlot, Action::DeleteTextSlot,
        Action::CycleSlotAlign, Action::SaveWidgetAs,
        Action::New, Action::Open, Action::Save, Action::SaveAs, Action::Export,
        Action::Quit, Action::TogglePreview, Action::ToggleWidgetAnimation,
        Action::OpenOptions, Action::OpenHelp,
    ]
}

// ---------------------------------------------------------------------------
// Options
// ---------------------------------------------------------------------------

/// User options, toggled from the Options panel and persisted to the config
/// dir. Unknown file keys are ignored (forward-compatible).
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Options {
    /// Cursor wraps at the grid edges instead of stopping.
    pub wrap_cursor: bool,
    /// Ask before quitting even when the document is clean.
    pub confirm_quit: bool,
    /// Process mouse events (keyboard stays fully available either way).
    pub mouse_enabled: bool,
    /// Keep the palette search focused after picking a glyph.
    pub keep_search: bool,
    /// Widgets with live motion (spinner, focused input caret) animate on the
    /// canvas while editing. Off renders every widget statically.
    pub animate_widgets: bool,
    /// Panel proportions dragged by the user (permille; `0` = default): the
    /// two column widths and the box splits they share.
    pub panel_left_w: u16,
    pub panel_right_w: u16,
    pub panel_tools_h: u16,
    pub panel_palette_h: u16,
    pub panel_widgets_h: u16,
    pub panel_layers_h: u16,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            wrap_cursor: false,
            confirm_quit: false,
            mouse_enabled: true,
            keep_search: false,
            animate_widgets: true,
            panel_left_w: 0,
            panel_right_w: 0,
            panel_tools_h: 0,
            panel_palette_h: 0,
            panel_widgets_h: 0,
            panel_layers_h: 0,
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
            OptionRow { id: "wrap", label: "wrap cursor at edges", value: onoff(self.wrap_cursor) },
            OptionRow { id: "confirm_quit", label: "confirm quit when clean", value: onoff(self.confirm_quit) },
            OptionRow { id: "mouse", label: "mouse enabled", value: onoff(self.mouse_enabled) },
            OptionRow { id: "keep_search", label: "keep search focused", value: onoff(self.keep_search) },
            OptionRow { id: "animate_widgets", label: "animate widgets", value: onoff(self.animate_widgets) },
        ]
    }

    /// Cycle the option with `id` in `dir` (+1/-1). Unknown ids are no-ops.
    pub fn cycle(&mut self, id: &str, _dir: i32) {
        match id {
            "wrap" => self.wrap_cursor = !self.wrap_cursor,
            "confirm_quit" => self.confirm_quit = !self.confirm_quit,
            "mouse" => self.mouse_enabled = !self.mouse_enabled,
            "keep_search" => self.keep_search = !self.keep_search,
            "animate_widgets" => self.animate_widgets = !self.animate_widgets,
            _ => {}
        }
    }

    fn to_text(&self) -> String {
        format!(
            "wrap_cursor={}\nconfirm_quit={}\nmouse_enabled={}\nkeep_search={}\nanimate_widgets={}\npanel_left_w={}\npanel_right_w={}\npanel_tools_h={}\npanel_palette_h={}\npanel_widgets_h={}\npanel_layers_h={}\n",
            self.wrap_cursor as u8,
            self.confirm_quit as u8,
            self.mouse_enabled as u8,
            self.keep_search as u8,
            self.animate_widgets as u8,
            self.panel_left_w,
            self.panel_right_w,
            self.panel_tools_h,
            self.panel_palette_h,
            self.panel_widgets_h,
            self.panel_layers_h,
        )
    }

    fn from_text(s: &str) -> Self {
        let mut o = Options::default();
        for line in s.lines() {
            let Some((k, v)) = line.split_once('=') else { continue };
            let k = k.trim();
            let v = v.trim();
            let b = || matches!(v, "1" | "true" | "yes" | "on");
            let pct = || v.parse::<u16>().map(|n| n.min(1000)).unwrap_or(0);
            match k {
                "wrap_cursor" => o.wrap_cursor = b(),
                "confirm_quit" => o.confirm_quit = b(),
                "mouse_enabled" => o.mouse_enabled = b(),
                "keep_search" => o.keep_search = b(),
                "animate_widgets" => o.animate_widgets = b(),
                "panel_left_w" => o.panel_left_w = pct(),
                "panel_right_w" => o.panel_right_w = pct(),
                "panel_tools_h" => o.panel_tools_h = pct(),
                "panel_palette_h" => o.panel_palette_h = pct(),
                "panel_widgets_h" => o.panel_widgets_h = pct(),
                "panel_layers_h" => o.panel_layers_h = pct(),
                _ => {}
            }
        }
        o
    }

    /// The layout proportions as the pure layout takes them.
    pub fn panel_sizes(&self) -> crate::ui::PanelSizes {
        crate::ui::PanelSizes {
            left_w: self.panel_left_w,
            right_w: self.panel_right_w,
            tools: self.panel_tools_h,
            palette: self.panel_palette_h,
            widgets: self.panel_widgets_h,
            layers: self.panel_layers_h,
        }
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

/// True when the one key map should intercept bare keys. A live Text session
/// owns its typing, so the map stays out of the way.
pub fn active(app: &App) -> bool {
    !(app.tool == Tool::Text && app.is_text_session())
}

/// Map a non-modifier key to an [`Action`]. Returns `None` when the key is
/// unbound (the caller may fall through). Ctrl/Alt/Super combos are never
/// resolved (native bindings).
pub fn resolve(code: KeyCode, mods: KeyModifiers) -> Option<Action> {
    if mods.intersects(KeyModifiers::CONTROL | KeyModifiers::ALT | KeyModifiers::SUPER) {
        return None;
    }
    let KeyCode::Char(ch) = code else {
        return None;
    };
    let shift = mods.contains(KeyModifiers::SHIFT);
    if ch == ' ' {
        return Some(if shift {
            Action::DrawSecondary
        } else {
            Action::Draw
        });
    }
    if shift {
        return match ch.to_ascii_uppercase() {
            'B' => Some(Action::ToggleSquareLock),
            'L' => Some(Action::ToggleHFirst),
            _ => None,
        };
    }
    match ch {
        'p' => Some(Action::Tool(Tool::Pencil)),
        'e' => Some(Action::Tool(Tool::Erase)),
        'b' => Some(Action::Tool(Tool::Box)),
        'l' => Some(Action::Tool(Tool::Line)),
        'f' => Some(Action::Tool(Tool::Fill)),
        'i' => Some(Action::Tool(Tool::Dropper)),
        't' => Some(Action::Tool(Tool::Text)),
        's' => Some(Action::Tool(Tool::Select)),
        'c' => Some(Action::Tool(Tool::Color)),
        'h' => Some(Action::Tool(Tool::Pan)),
        '[' => Some(Action::PalettePrevTab),
        ']' => Some(Action::PaletteNextTab),
        '/' => Some(Action::FocusSearch),
        _ => None,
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
            app.toggle_layer_visible(app.doc.active());
        }
        Action::LayerAdd => app.add_layer(),
        Action::LayerDelete => {
            if !app.is_protected_layer(app.doc.active()) {
                app.arm_or_delete_layer(app.doc.active());
            }
        }
        Action::LayerRename => {
            let idx = app.doc.active();
            app.start_layer_rename(idx);
        }
        Action::WidgetNext => app.cycle_widget_kind(1),
        Action::WidgetPrev => app.cycle_widget_kind(-1),
        Action::WidgetStamp => app.stamp_armed_widget_at_cursor(),
        Action::FlattenWidget => app.flatten_selected_widgets(),
        Action::BrowseWidgets => app.open_widget_browser(),
        Action::NextWidgetStyle => app.cycle_widget_style(1),
        Action::PrevWidgetStyle => app.cycle_widget_style(-1),
        Action::DuplicateStyle => app.duplicate_style_request(),
        Action::RenameStyle => app.rename_style_request(),
        Action::DeleteStyle => {
            let name = app.widget_style.clone();
            app.delete_style_request(&name);
        }
        Action::EditWidgetStyle => {
            let name = app.widget_style.clone();
            app.edit_style_request(&name);
        }
        Action::UpdateStylesFromLibrary => app.update_styles_from_library(),
        Action::NewWidget => app.new_widget_request(),
        Action::SaveSelectionAsWidget => app.selection_widget_request(),
        Action::EditWidget => app.edit_selected_widget_request(),
        Action::ToggleRepeatRow => app.toggle_repeat_row(),
        Action::ToggleRepeatCol => app.toggle_repeat_col(),
        Action::AddTextSlot => app.add_text_slot_request(),
        Action::RenameTextSlot => app.rename_selected_slot_request(),
        Action::DeleteTextSlot => app.delete_selected_slot(),
        Action::CycleSlotAlign => app.cycle_selected_slot_align(1),
        Action::SaveWidgetAs => app.builder_save_as_request(),
        Action::New => app.new_file_request(),
        Action::Open => app.open_load_dialog(),
        Action::Save => app.menu_save(),
        Action::SaveAs => app.open_save_as_dialog(),
        Action::Export => app.export_clipboard_text(),
        Action::Quit => app.request_quit(),
        Action::TogglePreview => app.toggle_preview(),
        Action::ToggleWidgetAnimation => app.toggle_widget_animation(),
        Action::OpenOptions => app.open_options(),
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
    fn ctrl_and_alt_are_never_resolved() {
        assert_eq!(resolve(KeyCode::Char('s'), KeyModifiers::CONTROL), None);
        assert_eq!(resolve(KeyCode::Char('k'), KeyModifiers::ALT), None);
    }

    #[test]
    fn tool_letters_and_space() {
        let none = KeyModifiers::empty();
        assert_eq!(resolve(KeyCode::Char('b'), none), Some(Action::Tool(Tool::Box)));
        assert_eq!(resolve(KeyCode::Char('i'), none), Some(Action::Tool(Tool::Dropper)));
        assert_eq!(resolve(KeyCode::Char('h'), none), Some(Action::Tool(Tool::Pan)));
        assert_eq!(resolve(KeyCode::Char(' '), none), Some(Action::Draw));
        assert_eq!(resolve(KeyCode::Char('2'), none), None);
    }

    #[test]
    fn shift_space_is_secondary_click() {
        assert_eq!(
            resolve(KeyCode::Char(' '), KeyModifiers::empty()),
            Some(Action::Draw)
        );
        assert_eq!(
            resolve(KeyCode::Char(' '), KeyModifiers::SHIFT),
            Some(Action::DrawSecondary)
        );
    }

    #[test]
    fn shift_letters_toggle_gesture_locks() {
        let shift = KeyModifiers::SHIFT;
        assert_eq!(
            resolve(KeyCode::Char('B'), shift),
            Some(Action::ToggleSquareLock)
        );
        assert_eq!(
            resolve(KeyCode::Char('L'), shift),
            Some(Action::ToggleHFirst)
        );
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
        a.fg = PaintColor::theme("yellow");
        a.bg = Some(PaintColor::theme("magenta"));
        apply(&mut a, Action::SwapPots);
        assert_eq!(a.fg, PaintColor::theme("magenta"));
        assert_eq!(a.bg, Some(PaintColor::theme("yellow")));
    }

    #[test]
    fn cheat_sheet_has_universal_and_tool_rows() {
        let sheet = cheat_sheet();
        assert!(sheet.iter().any(|(k, _)| k.contains("Ctrl-K")));
        assert!(sheet.iter().any(|(k, v)| k.contains("p e b l") && v.contains("pencil")));
        assert!(sheet.iter().any(|(_, v)| v.contains("cheat sheet")));
    }

    #[test]
    fn options_text_round_trips() {
        let o = Options {
            wrap_cursor: true,
            mouse_enabled: false,
            keep_search: true,
            panel_left_w: 213,
            panel_right_w: 0,
            panel_tools_h: 620,
            panel_palette_h: 410,
            panel_widgets_h: 340,
            panel_layers_h: 250,
            ..Options::default()
        };
        let t = o.to_text();
        assert_eq!(Options::from_text(&t), o);
        // Old files with a key_scheme line still load; unknown keys are ignored.
        assert_eq!(Options::from_text(&(t + "key_scheme=vim\nfuture_key=1\n")), o);
    }

    #[test]
    fn options_cycle_toggles() {
        let mut o = Options::default();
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
