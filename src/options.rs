//! User options: the Settings panel's rows and their persistence to the
//! config dir. The panel replaces the canvas while it is open; every change
//! applies live and writes the file immediately. Unknown file keys are
//! ignored (forward-compatible).

use std::path::PathBuf;

use crossterm::event::{KeyCode, KeyModifiers};

use crate::app::App;

/// Section titles of the Settings panel, in display order.
pub const SECTIONS: [&str; 6] = ["General", "Canvas", "Widgets", "Panels", "Files", "About"];

/// Mouse pointer shapes: auto follows OSC 22 detection, on/off override it.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum PointerMode {
    #[default]
    Auto,
    On,
    Off,
}

impl PointerMode {
    pub fn label(self) -> &'static str {
        match self {
            PointerMode::Auto => "auto",
            PointerMode::On => "on",
            PointerMode::Off => "off",
        }
    }

    fn parse(value: &str) -> Self {
        match value {
            "on" => PointerMode::On,
            "off" => PointerMode::Off,
            _ => PointerMode::Auto,
        }
    }

    fn cycle(self, dir: i32) -> Self {
        const ORDER: [PointerMode; 3] = [PointerMode::Auto, PointerMode::On, PointerMode::Off];
        let idx = ORDER.iter().position(|m| *m == self).unwrap_or(0) as i32;
        ORDER[(idx + dir).rem_euclid(ORDER.len() as i32) as usize]
    }
}

/// How a Settings row responds to the mouse.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum RowKind {
    /// Click flips the boolean.
    Toggle,
    /// Click cycles forward, right-click backwards.
    Choice,
    /// Click opens the inline numeric editor, clamped to `min..=max`.
    Number { min: i32, max: i32 },
    /// Click runs it (reset, clear, forget).
    Action,
    /// Read-only readout.
    Info,
}

/// One Settings row: stable id (the options-file key where it has one), the
/// section it belongs to, its label and how it behaves.
pub struct SettingDef {
    pub id: &'static str,
    pub section: usize,
    pub label: &'static str,
    pub kind: RowKind,
    /// Status-line hint while the pointer is over the row.
    pub hint: &'static str,
}

/// Every Settings row, section by section, in display order.
pub const ROWS: &[SettingDef] = &[
    SettingDef {
        id: "confirm_quit",
        section: 0,
        label: "confirm quit when clean",
        kind: RowKind::Toggle,
        hint: "ask before quitting even when nothing changed",
    },
    SettingDef {
        id: "keep_search",
        section: 0,
        label: "keep search focused",
        kind: RowKind::Toggle,
        hint: "leave the palette search focused after a pick",
    },
    SettingDef {
        id: "pointer_shapes",
        section: 0,
        label: "pointer shapes",
        kind: RowKind::Choice,
        hint: "terminal mouse pointer shapes · auto, on or off · click cycles",
    },
    SettingDef {
        id: "new_w",
        section: 1,
        label: "new file width",
        kind: RowKind::Number { min: 1, max: 400 },
        hint: "grid width for New · 1..400 · click to type, wheel steps",
    },
    SettingDef {
        id: "new_h",
        section: 1,
        label: "new file height",
        kind: RowKind::Number { min: 1, max: 200 },
        hint: "grid height for New · 1..200 · click to type, wheel steps",
    },
    SettingDef {
        id: "new_preview_dark",
        section: 1,
        label: "preview for new files",
        kind: RowKind::Choice,
        hint: "dark or light canvas behind new files · click cycles",
    },
    SettingDef {
        id: "origin_guides",
        section: 1,
        label: "show origin guides",
        kind: RowKind::Toggle,
        hint: "the guides at the document origin",
    },
    SettingDef {
        id: "onion_skin",
        section: 1,
        label: "onion skin",
        kind: RowKind::Toggle,
        hint: "dim every layer but the active one while editing",
    },
    SettingDef {
        id: "onion_frames",
        section: 1,
        label: "onion frames",
        kind: RowKind::Number { min: 0, max: 3 },
        hint: "ghost frames on each side of the playhead · 0..3",
    },
    SettingDef {
        id: "animate_widgets",
        section: 2,
        label: "animate widgets",
        kind: RowKind::Toggle,
        hint: "spinners and carets move while editing",
    },
    SettingDef {
        id: "widget_style",
        section: 2,
        label: "default widget style",
        kind: RowKind::Choice,
        hint: "style the picker stamps · click cycles · right-click back",
    },
    SettingDef {
        id: "panel_reset",
        section: 3,
        label: "reset panel sizes",
        kind: RowKind::Action,
        hint: "clear every stored column width and box split",
    },
    SettingDef {
        id: "panel_left",
        section: 3,
        label: "left column",
        kind: RowKind::Info,
        hint: "read-only · left column width",
    },
    SettingDef {
        id: "panel_right",
        section: 3,
        label: "right column",
        kind: RowKind::Info,
        hint: "read-only · right column width",
    },
    SettingDef {
        id: "panel_split",
        section: 3,
        label: "right column split",
        kind: RowKind::Info,
        hint: "read-only · palette / widgets / layers",
    },
    SettingDef {
        id: "show_recent",
        section: 4,
        label: "show recent files",
        kind: RowKind::Toggle,
        hint: "list recent files in the file dialogs",
    },
    SettingDef {
        id: "recent_clear",
        section: 4,
        label: "clear recent files",
        kind: RowKind::Action,
        hint: "forget the recent-files list",
    },
    SettingDef {
        id: "save_folder",
        section: 4,
        label: "default save folder",
        kind: RowKind::Info,
        hint: "read-only · folder new saves start in",
    },
    SettingDef {
        id: "forget_folder",
        section: 4,
        label: "forget save folder",
        kind: RowKind::Action,
        hint: "drop the remembered save folder",
    },
    SettingDef {
        id: "version",
        section: 5,
        label: "omaframe version",
        kind: RowKind::Info,
        hint: "read-only",
    },
    SettingDef {
        id: "config_dir",
        section: 5,
        label: "config folder",
        kind: RowKind::Info,
        hint: "read-only · options, recent files, styles",
    },
    SettingDef {
        id: "theme",
        section: 5,
        label: "omarchy theme",
        kind: RowKind::Info,
        hint: "read-only · the live Omarchy theme",
    },
    SettingDef {
        id: "theme_path",
        section: 5,
        label: "theme file",
        kind: RowKind::Info,
        hint: "read-only · colors.toml the theme resolves to",
    },
    SettingDef {
        id: "file_format",
        section: 5,
        label: "file format",
        kind: RowKind::Info,
        hint: "read-only · .oframe schema version",
    },
    SettingDef {
        id: "frames",
        section: 5,
        label: "frames",
        kind: RowKind::Info,
        hint: "read-only · timeline length",
    },
    SettingDef {
        id: "pointer_support",
        section: 5,
        label: "pointer shapes",
        kind: RowKind::Info,
        hint: "read-only · detection and the effective setting",
    },
];

/// Live inline numeric edit: the row's id, its buffer, and whether the buffer
/// is still the untouched value (the first typed digit replaces it).
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct SettingsEdit {
    pub id: &'static str,
    pub fresh: bool,
    pub buffer: String,
}

/// User options, edited from the Settings panel and persisted to the config
/// dir.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Options {
    /// Ask before quitting even when the document is clean.
    pub confirm_quit: bool,
    /// Keep the palette search focused after picking a glyph.
    pub keep_search: bool,
    /// Mouse pointer shapes: auto (OSC 22 detection), forced on or off.
    pub pointer_shapes: PointerMode,
    /// Widgets with live motion (spinner, focused input caret) animate on the
    /// canvas while editing. Off renders every widget statically.
    pub animate_widgets: bool,
    /// Grid of a new blank document.
    pub new_file_w: u16,
    pub new_file_h: u16,
    /// Dark canvas preview behind new files.
    pub new_preview_dark: bool,
    /// Guides at the document origin (the -1 row and column).
    pub origin_guides: bool,
    /// Onion skinning on the canvas: every layer but the active one is
    /// dimmed. View-only; exports, copies and picks never see it.
    pub onion_skin: bool,
    /// Ghost frames on each side of the playhead (0 disables frame ghosts).
    pub onion_frames: u16,
    /// Style the widget picker stamps new widgets in.
    pub widget_style: String,
    /// List recent files in the file dialogs.
    pub show_recent: bool,
    /// Panel proportions dragged by the user (permille; `0` = default): the
    /// two column widths and the box splits they share.
    pub panel_left_w: u16,
    pub panel_right_w: u16,
    pub panel_tools_h: u16,
    pub panel_palette_h: u16,
    pub panel_widgets_h: u16,
    pub panel_layers_h: u16,
    /// Canvas / timeline split, permille of the canvas column.
    pub panel_timeline_h: u16,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            confirm_quit: false,
            keep_search: false,
            pointer_shapes: PointerMode::Auto,
            animate_widgets: true,
            new_file_w: 80,
            new_file_h: 24,
            new_preview_dark: true,
            origin_guides: true,
            onion_skin: false,
            onion_frames: 1,
            widget_style: omaframe::widgets::BUILTIN_STYLE.to_string(),
            show_recent: true,
            panel_left_w: 0,
            panel_right_w: 0,
            panel_tools_h: 0,
            panel_palette_h: 0,
            panel_widgets_h: 0,
            panel_layers_h: 0,
            panel_timeline_h: 0,
        }
    }
}

impl Options {
    /// Rows of `section` in display order.
    pub fn section_rows(section: usize) -> impl Iterator<Item = &'static SettingDef> {
        ROWS.iter().filter(move |r| r.section == section)
    }

    /// The row with this stable id, if any.
    pub fn row(id: &str) -> Option<&'static SettingDef> {
        ROWS.iter().find(|r| r.id == id)
    }

    /// Display value of an option-backed row. `None` for rows the app fills
    /// in (panel readouts, About, the save folder).
    pub fn value(&self, id: &str) -> Option<String> {
        Some(match id {
            "confirm_quit" => onoff(self.confirm_quit),
            "keep_search" => onoff(self.keep_search),
            "pointer_shapes" => self.pointer_shapes.label().to_string(),
            "animate_widgets" => onoff(self.animate_widgets),
            "new_w" => self.new_file_w.to_string(),
            "new_h" => self.new_file_h.to_string(),
            "new_preview_dark" => preview_label(self.new_preview_dark).to_string(),
            "origin_guides" => onoff(self.origin_guides),
            "onion_skin" => onoff(self.onion_skin),
            "onion_frames" => self.onion_frames.to_string(),
            "show_recent" => onoff(self.show_recent),
            "panel_reset" => "reset".to_string(),
            "recent_clear" => "clear".to_string(),
            "forget_folder" => "forget".to_string(),
            _ => return None,
        })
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
            timeline: self.panel_timeline_h,
        }
    }

    fn to_text(&self) -> String {
        format!(
            "confirm_quit={}\nkeep_search={}\npointer_shapes={}\nanimate_widgets={}\nnew_file_w={}\nnew_file_h={}\nnew_preview_dark={}\norigin_guides={}\nonion_skin={}\nonion_frames={}\nwidget_style={}\nshow_recent={}\npanel_left_w={}\npanel_right_w={}\npanel_tools_h={}\npanel_palette_h={}\npanel_widgets_h={}\npanel_layers_h={}\npanel_timeline_h={}\n",
            self.confirm_quit as u8,
            self.keep_search as u8,
            self.pointer_shapes.label(),
            self.animate_widgets as u8,
            self.new_file_w,
            self.new_file_h,
            self.new_preview_dark as u8,
            self.origin_guides as u8,
            self.onion_skin as u8,
            self.onion_frames,
            self.widget_style,
            self.show_recent as u8,
            self.panel_left_w,
            self.panel_right_w,
            self.panel_tools_h,
            self.panel_palette_h,
            self.panel_widgets_h,
            self.panel_layers_h,
            self.panel_timeline_h,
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
            let size = |default: u16, max: u16| {
                v.parse::<u16>()
                    .ok()
                    .filter(|n| *n > 0)
                    .map(|n| n.min(max))
                    .unwrap_or(default)
            };
            match k {
                "confirm_quit" => o.confirm_quit = b(),
                "keep_search" => o.keep_search = b(),
                "pointer_shapes" => o.pointer_shapes = PointerMode::parse(v),
                "animate_widgets" => o.animate_widgets = b(),
                "new_file_w" => o.new_file_w = size(80, 400),
                "new_file_h" => o.new_file_h = size(24, 200),
                "new_preview_dark" => o.new_preview_dark = b(),
                "origin_guides" => o.origin_guides = b(),
                "onion_skin" => o.onion_skin = b(),
                "onion_frames" => o.onion_frames = v.parse::<u16>().unwrap_or(1).min(3),
                "widget_style" if !v.is_empty() => o.widget_style = v.to_string(),
                "show_recent" => o.show_recent = b(),
                "panel_left_w" => o.panel_left_w = pct(),
                "panel_right_w" => o.panel_right_w = pct(),
                "panel_tools_h" => o.panel_tools_h = pct(),
                "panel_palette_h" => o.panel_palette_h = pct(),
                "panel_widgets_h" => o.panel_widgets_h = pct(),
                "panel_layers_h" => o.panel_layers_h = pct(),
                "panel_timeline_h" => o.panel_timeline_h = pct(),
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

fn preview_label(dark: bool) -> &'static str {
    if dark {
        "dark"
    } else {
        "light"
    }
}

/// Settings-panel behaviour: section selection, row activation, the inline
/// numeric editor and row scrolling. Kept next to the row table it reads.
impl App {
    /// Menu button / Settings toggle: open the panel, or close it.
    pub fn toggle_options(&mut self) {
        if self.options_open {
            self.close_options();
        } else {
            self.open_options();
        }
    }

    pub fn open_options(&mut self) {
        if self.is_drawing() {
            self.end_stroke();
        }
        self.right_drawing = false;
        self.scroll_drag = None;
        self.resize_drag = None;
        self.options_open = true;
        self.settings_edit = None;
        self.settings_hover = None;
    }

    pub fn close_options(&mut self) {
        self.options_open = false;
        self.settings_edit = None;
        self.settings_hover = None;
    }

    /// Rows of the selected section, in display order.
    pub fn settings_rows(&self) -> Vec<&'static SettingDef> {
        Options::section_rows(self.settings_section).collect()
    }

    /// The row under the pointer, for the status-line hint.
    pub fn set_settings_hover(&mut self, id: Option<&'static str>) {
        self.settings_hover = id;
    }

    pub fn settings_hint(&self) -> Option<&'static str> {
        self.settings_hover.and_then(Options::row).map(|r| r.hint)
    }

    pub fn settings_select(&mut self, section: usize) {
        if section < SECTIONS.len() && section != self.settings_section {
            self.settings_section = section;
            self.settings_scroll = 0;
            self.settings_edit = None;
        }
    }

    pub fn scroll_settings(&mut self, dir: i32, total: usize, visible: usize) {
        let max = total.saturating_sub(visible.max(1));
        let next = self.settings_scroll as i32 + dir;
        self.settings_scroll = next.clamp(0, max as i32) as usize;
    }

    /// Display value for a row the app fills in (panel readouts are resolved
    /// by the panel itself, from the live layout).
    pub fn settings_value(&self, id: &str) -> String {
        match id {
            "widget_style" => self.widget_style.clone(),
            "version" => env!("CARGO_PKG_VERSION").to_string(),
            "config_dir" => omaframe::config::config_dir()
                .map(|d| Self::short_path(&d))
                .unwrap_or_else(|| "unset".to_string()),
            "theme" => theme_name_value(),
            "theme_path" => theme_path_value(),
            "file_format" => format!("v{}", omaframe::model::FILE_VERSION),
            "frames" => format!(
                "{} · {} fps · {}",
                self.doc.frames.len(),
                self.doc.frames.fps,
                self.doc.frames.loop_mode.as_str()
            ),
            "pointer_support" => crate::pointer::status_text(self.options.pointer_shapes),
            "save_folder" => self
                .last_dir
                .as_ref()
                .or(self.session_dir.as_ref())
                .map(|d| Self::short_path(d))
                .unwrap_or_else(|| "not set".to_string()),
            _ => self.options.value(id).unwrap_or_default(),
        }
    }

    /// Run the row's press: toggles flip, choices cycle in `dir`, numbers open
    /// their editor, actions run. Info rows do nothing.
    pub fn settings_activate(&mut self, id: &str, dir: i32) {
        let Some(def) = Options::row(id) else { return };
        self.settings_commit_number();
        match def.kind {
            RowKind::Toggle => {
                match id {
                    "confirm_quit" => self.options.confirm_quit = !self.options.confirm_quit,
                    "keep_search" => self.options.keep_search = !self.options.keep_search,
                    "origin_guides" => self.options.origin_guides = !self.options.origin_guides,
                    "onion_skin" => self.options.onion_skin = !self.options.onion_skin,
                    "animate_widgets" => self.options.animate_widgets = !self.options.animate_widgets,
                    "show_recent" => self.options.show_recent = !self.options.show_recent,
                    _ => {}
                }
            }
            RowKind::Choice => match id {
                "new_preview_dark" => {
                    self.options.new_preview_dark = !self.options.new_preview_dark;
                }
                "pointer_shapes" => {
                    self.options.pointer_shapes = self.options.pointer_shapes.cycle(dir);
                }
                "widget_style" => {
                    let names = self.style_names();
                    if names.is_empty() {
                        return;
                    }
                    let cur = names
                        .iter()
                        .position(|n| n == &self.widget_style)
                        .map_or(0, |i| i as i32);
                    let next = (cur + dir).rem_euclid(names.len() as i32) as usize;
                    self.widget_style = names[next].clone();
                    self.options.widget_style = self.widget_style.clone();
                }
                _ => {}
            },
            RowKind::Number { .. } => {
                self.settings_begin_number(id);
                return;
            }
            RowKind::Action => match id {
                "panel_reset" => {
                    self.options.panel_left_w = 0;
                    self.options.panel_right_w = 0;
                    self.options.panel_tools_h = 0;
                    self.options.panel_palette_h = 0;
                    self.options.panel_widgets_h = 0;
                    self.options.panel_layers_h = 0;
                    self.set_status("panel sizes reset");
                }
                "recent_clear" => {
                    self.recent.clear();
                    if let Some(path) = crate::app::config_file("recent") {
                        let _ = std::fs::remove_file(path);
                    }
                    self.set_status("recent files cleared");
                }
                "forget_folder" => {
                    self.session_dir = None;
                    self.last_dir = None;
                    if let Some(path) = crate::app::config_file("lastdir") {
                        let _ = std::fs::remove_file(path);
                    }
                    self.set_status("save folder forgotten");
                }
                _ => {}
            },
            RowKind::Info => return,
        }
        if !cfg!(test) {
            self.options.save();
        }
        crate::pointer::sync(&self.options);
    }

    pub fn settings_number(&self, id: &str) -> Option<i32> {
        match id {
            "new_w" => Some(self.options.new_file_w as i32),
            "new_h" => Some(self.options.new_file_h as i32),
            "onion_frames" => Some(self.options.onion_frames as i32),
            _ => None,
        }
    }

    fn settings_range(id: &str) -> Option<(i32, i32)> {
        match Options::row(id)?.kind {
            RowKind::Number { min, max } => Some((min, max)),
            _ => None,
        }
    }

    fn settings_apply_number(&mut self, id: &str, value: i32) {
        let Some((min, max)) = Self::settings_range(id) else { return };
        let v = value.clamp(min, max) as u16;
        match id {
            "new_w" => self.options.new_file_w = v,
            "new_h" => self.options.new_file_h = v,
            "onion_frames" => {
                self.options.onion_frames = v.min(3);
                // Frame ghosts are view-only: re-render, no undo entry.
                self.history.touch();
            }
            _ => return,
        }
        if !cfg!(test) {
            self.options.save();
        }
    }

    /// Click on a number row: open the inline editor on its current value.
    pub fn settings_begin_number(&mut self, id: &str) {
        let (Some(def), Some(value)) = (Options::row(id), self.settings_number(id)) else {
            return;
        };
        self.settings_edit = Some(SettingsEdit {
            id: def.id,
            fresh: true,
            buffer: value.to_string(),
        });
    }

    /// Wheel over a number row steps it by one (committing a live edit first,
    /// like any other blur).
    pub fn settings_step_number(&mut self, id: &str, dir: i32) {
        self.settings_commit_number();
        let Some(value) = self.settings_number(id) else { return };
        self.settings_apply_number(id, value + dir);
    }

    /// Leave the numeric editor, keeping what it holds.
    pub fn settings_commit_number(&mut self) {
        let Some(edit) = self.settings_edit.take() else { return };
        let Some(value) = self.settings_number(edit.id) else { return };
        let next = edit.buffer.parse::<i32>().unwrap_or(value);
        self.settings_apply_number(edit.id, next);
    }

    /// A press outside the panel (or on another row) commits the editor.
    pub fn settings_blur(&mut self) {
        self.settings_commit_number();
        self.set_settings_hover(None);
    }

    /// True while a side panel holds a text field (keys belong to it, never
    /// to the Settings panel).
    fn side_field_focused(&self) -> bool {
        self.title_edit_active()
            || self.style_edit_active()
            || self.builder_edit_active()
            || self.is_renaming_layer()
            || self.widgets_search_focused
            || self.search_focused
            || self.inspector_edit().is_some()
            || self.timeline_edit_active()
            || (self.tool == crate::app::Tool::Text && self.is_text_session())
    }

    /// Keys while the panel is open: the numeric editor owns them; Esc cancels
    /// the edit, or closes the panel when nothing is being edited and no side
    /// panel field has the keyboard. Returns false to fall through.
    pub fn settings_key(&mut self, code: KeyCode, mods: KeyModifiers) -> bool {
        if mods.intersects(KeyModifiers::CONTROL | KeyModifiers::ALT | KeyModifiers::SUPER) {
            return false;
        }
        let Some(edit) = self.settings_edit.clone() else {
            if code == KeyCode::Esc && !self.side_field_focused() {
                self.close_options();
                return true;
            }
            return false;
        };
        let (min, max) = Self::settings_range(edit.id).unwrap_or((1, 400));
        let stepped = |dir: i32| -> Option<i32> {
            let cur = edit.buffer.parse::<i32>().unwrap_or(min);
            Some((cur + dir).clamp(min, max))
        };
        match code {
            KeyCode::Esc => self.settings_edit = None,
            KeyCode::Enter => self.settings_commit_number(),
            KeyCode::Backspace => {
                if let Some(edit) = self.settings_edit.as_mut() {
                    edit.buffer.pop();
                    edit.fresh = false;
                }
            }
            KeyCode::Left | KeyCode::Right => {
                let dir = if code == KeyCode::Left { -1 } else { 1 };
                if let Some(edit) = self.settings_edit.as_mut() {
                    edit.buffer = stepped(dir).unwrap_or(min).to_string();
                    edit.fresh = false;
                }
            }
            KeyCode::Char(c) if c.is_ascii_digit() => {
                if let Some(edit) = self.settings_edit.as_mut() {
                    if edit.fresh || edit.buffer.is_empty() {
                        edit.buffer = c.to_string();
                    } else {
                        edit.buffer.push(c);
                    }
                    edit.fresh = false;
                }
            }
            _ => {}
        }
        true
    }

    /// Recent files as the file dialogs may show them.
    pub fn dialog_recent(&self) -> Vec<PathBuf> {
        if self.options.show_recent {
            self.recent.clone()
        } else {
            Vec::new()
        }
    }
}

/// Live Omarchy theme name, or the built-in fallback.
fn theme_name_value() -> String {
    match omaframe::theme::resolved_path() {
        Some(path) => omaframe::theme::theme_name(&path),
        None => "built-in fallback".to_string(),
    }
}

/// The `colors.toml` the theme resolves to.
fn theme_path_value() -> String {
    omaframe::theme::resolved_path()
        .map(|p| App::short_path(&p))
        .unwrap_or_else(|| "none".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    use omaframe::model::Document;

    #[test]
    fn options_text_round_trips() {
        let o = Options {
            keep_search: true,
            new_file_w: 120,
            new_file_h: 40,
            new_preview_dark: false,
            origin_guides: false,
            widget_style: "dracula".to_string(),
            show_recent: false,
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
        // Old files still load; unknown keys are ignored.
        assert_eq!(
            Options::from_text(&(t + "mouse_enabled=1\nwrap_cursor=1\nfuture_key=1\n")),
            o
        );
    }

    #[test]
    fn settings_rows_toggle_and_cycle() {
        let mut app = App::new(Document::new("t", 80, 24), None);
        assert_eq!(Options::section_rows(0).count(), 3);
        app.settings_activate("confirm_quit", 1);
        assert!(app.options.confirm_quit);
        app.settings_activate("confirm_quit", 1);
        assert!(!app.options.confirm_quit);
        let dark = app.options.new_preview_dark;
        app.settings_activate("new_preview_dark", 1);
        assert_ne!(app.options.new_preview_dark, dark);
        // Numbers clamp to their range and open the inline editor.
        app.settings_activate("new_w", 1);
        assert!(app.settings_edit.is_some());
        app.settings_edit.as_mut().unwrap().buffer = "9999".to_string();
        app.settings_commit_number();
        assert_eq!(app.options.new_file_w, 400);
        assert_eq!(app.settings_number("new_h"), Some(24));
    }
}
