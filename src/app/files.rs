//! File dialog types and path helpers: the modal picker's own state and
//! navigation, `~`/config/last-dir path resolution, and the File menu label.

use std::time::SystemTime;

use super::*;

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
    /// Open a style template; the style name waits in
    /// `App::pending_template`.
    StyleTemplate,
    /// Open the widget builder; the request waits in `App::pending_builder`.
    WidgetBuilder,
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
    const NERD_SRC: &str = include_str!("../../assets/nerd.txt");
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

/// Path to `name` inside the omaframe config dir (`~/.config/omaframe`,
/// `XDG_CONFIG_HOME`-aware). `None` when no config dir is resolvable.
pub fn config_file(name: &str) -> Option<PathBuf> {
    App::config_dir().map(|d| d.join(name))
}

impl App {
    /// `File: …` menu row: full path (`~`-shortened) with dirty star. In
    /// style-template mode it names the style and the mode instead.
    pub fn full_path_label(&self) -> String {
        if let Some(builder) = &self.builder {
            return format!(
                "widget: {} → {} (builder){}",
                builder.name,
                builder.style,
                if self.dirty { "*" } else { "" }
            );
        }
        if let Some(template) = &self.template {
            return format!(
                "style: {} (template){}",
                template.style,
                if self.dirty { "*" } else { "" }
            );
        }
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
        omaframe::config::config_dir()
    }

    fn lastdir_file() -> Option<PathBuf> {
        Self::config_dir().map(|d| d.join("lastdir"))
    }

    pub(super) fn read_lastdir() -> Option<PathBuf> {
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
    pub(super) fn absolutize(&self, path: &std::path::Path) -> PathBuf {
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
    pub(super) fn remember_dir(&mut self, dir: &std::path::Path) {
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
    pub(super) fn dialog_start_dir(&self) -> PathBuf {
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
    pub(super) fn save_dialog_filename(&self) -> String {
        if let Some(p) = &self.file_path {
            if let Some(name) = p.file_name().and_then(|n| n.to_str()) {
                if !name.is_empty() {
                    return name.to_string();
                }
            }
        }
        format!("{}.oframe", self.doc.name)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::test_support::*;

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
}
