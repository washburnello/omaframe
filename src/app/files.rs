//! File dialog types and path helpers: the picker's single path field, its
//! navigation and inline new-folder row, recent files, `~`/config/last-dir
//! path resolution, and the File-row title parts.

use std::path::{Path, PathBuf};
use std::time::{Instant, SystemTime};

use omaframe::model::{width_of, FILE_EXTENSION};

use super::*;

/// Recent-files cap (newest first, missing files skipped).
pub const RECENT_MAX: usize = 5;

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
    /// Open a file picker limited to `.cast` recordings.
    ImportCast,
}

/// Pending intent behind an unsaved-work choice. `unsaved` parks it while
/// the Save/Discard/Cancel modal is up; `after_save` / `after_discard` park
/// it again while a picker chains to it.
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

/// One Places row: a group header, a recent file or a folder shortcut. A
/// header carries no path and is never clickable.
#[derive(Clone, Debug)]
pub struct Place {
    pub label: String,
    pub icon: String,
    pub path: Option<PathBuf>,
    pub is_dir: bool,
}

/// Inline new-folder name row in a Save picker.
#[derive(Clone, Debug)]
pub struct NewFolderRow {
    pub buf: String,
    pub cursor: usize,
    /// The buffer still holds the suggestion: the first keystroke replaces it.
    pub suggested: bool,
}

/// The path field as rendered: the visible text, how many display cells were
/// dropped from its head, the char index it starts at and the caret's cell
/// offset inside it.
#[derive(Clone, Debug, Default)]
pub struct PathView {
    pub text: String,
    pub start: usize,
    pub skip: usize,
    /// Char index of the caret inside `text`.
    pub caret_char: usize,
}

/// Byte index of char `at` in `s`, clamped to the end so a stale cursor can
/// never split a glyph.
fn char_byte(s: &str, at: usize) -> usize {
    s.char_indices().nth(at).map(|(i, _)| i).unwrap_or(s.len())
}

/// Char index whose cells contain `cell` (clamped to the end).
fn char_at_cells(s: &str, cell: usize) -> usize {
    let mut used = 0;
    for (i, c) in s.chars().enumerate() {
        let w = width_of(&c.to_string()).max(1);
        if used + w > cell {
            return i;
        }
        used += w;
    }
    s.chars().count()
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

/// `.oframe` name for a typed stem, or why it cannot be one. A foreign
/// extension is refused instead of rewritten.
pub fn oframe_name(raw: &str) -> Result<String, String> {
    let name = raw.trim();
    if name.is_empty() {
        return Err("type a file name".to_string());
    }
    if name.contains('/') {
        return Err("a file name cannot contain /".to_string());
    }
    match Path::new(name).extension().and_then(|e| e.to_str()) {
        None => Ok(format!("{name}.{FILE_EXTENSION}")),
        Some(e) if e.eq_ignore_ascii_case(FILE_EXTENSION) => {
            let stem = Path::new(name)
                .file_stem()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_default();
            Ok(format!("{stem}.{FILE_EXTENSION}"))
        }
        Some(e) => Err(format!("only .{FILE_EXTENSION} files · remove .{e}")),
    }
}

/// Local wall clock `HH:MM` (UTC when the platform has no local-time call).
fn clock_label(t: SystemTime) -> String {
    let secs = t
        .duration_since(SystemTime::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    #[cfg(unix)]
    {
        let mut tm: libc::tm = unsafe { std::mem::zeroed() };
        // SAFETY: `tm` is writable storage of the right type and
        // `localtime_r` only writes through it.
        let p = unsafe { libc::localtime_r(&(secs as libc::time_t), &mut tm) };
        if !p.is_null() {
            return format!("{:02}:{:02}", tm.tm_hour, tm.tm_min);
        }
    }
    let mins = (secs / 60) % (24 * 60);
    format!("{:02}:{:02}", mins / 60, mins % 60)
}

/// One-line reason for an I/O failure, lowercase and free of Rust's wrapper
/// text, so status messages can carry a next step.
pub fn io_text(e: &std::io::Error) -> &'static str {
    use std::io::ErrorKind as K;
    match e.kind() {
        K::NotFound => "folder no longer exists",
        K::PermissionDenied => "permission denied",
        K::AlreadyExists => "already exists",
        K::InvalidInput | K::InvalidFilename => "name not allowed",
        K::IsADirectory => "that is a folder",
        _ => "i/o error",
    }
}

/// Modal file picker state. `ui/dialog.rs` renders it while
/// `App::file_dialog` is `Some`; `event/dialogs.rs` routes keys and mouse.
pub struct FileDialog {
    pub mode: DialogMode,
    pub purpose: DialogPurpose,
    pub cwd: PathBuf,
    pub entries: Vec<DirEntry>,
    pub selected: Option<usize>,
    /// The exact target, `~`-shortened. The single source of truth: the list,
    /// the field and the confirm button all read it.
    pub path: String,
    /// Caret into `path`, in chars (always clamped on use).
    pub cursor: usize,
    /// Selected char range; a prefilled stem starts selected so the first
    /// keystroke replaces it.
    pub select: Option<(usize, usize)>,
    /// The field owns the keyboard while focused.
    pub focused: bool,
    /// Places: optional `Recent` header + recent files, then folder shortcuts.
    pub sidebar: Vec<Place>,
    /// Recent files snapshot (newest first) the Places list is built from.
    pub recent: Vec<PathBuf>,
    /// Inline failure line; its row is always reserved.
    pub error: Option<String>,
    /// Inline new-folder row (Save pickers only).
    pub new_folder: Option<NewFolderRow>,
    /// Armed overwrite: the exact path and the field epoch it was armed at.
    pub overwrite: Option<(PathBuf, u64)>,
    /// Bumped by every field change, so re-typing the same text cannot carry
    /// an arm across an edit.
    pub epoch: u64,
    /// Last list-row press, for the real double-click window.
    pub last_click: Option<(usize, Instant)>,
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

impl FileDialog {
    /// Build a dialog over `start`, absolutized against the process cwd. A
    /// file path starts in its parent; anything else is used as the folder.
    pub fn new(mode: DialogMode, purpose: DialogPurpose, start: PathBuf, recent: Vec<PathBuf>) -> Self {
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
            path: App::short_path(&cwd),
            cwd,
            entries: Vec::new(),
            selected: None,
            cursor: 0,
            select: None,
            focused: false,
            sidebar: Vec::new(),
            error: None,
            new_folder: None,
            overwrite: None,
            epoch: 0,
            last_click: None,
            recent,
        };
        d.cursor = d.path.chars().count();
        d.refresh();
        d
    }

    /// Point the field at `cwd/name` with the file stem selected, so typing
    /// replaces the suggestion instead of appending to it.
    pub fn set_target(&mut self, name: &str) {
        self.path = format!(
            "{}/{}",
            App::short_path(&self.cwd),
            name.trim_start_matches('/')
        );
        self.cursor = self.path.chars().count();
        self.select_stem();
    }

    /// Select the file stem of the field's path (extension left out).
    fn select_stem(&mut self) {
        let name_start = self
            .path
            .rfind('/')
            .map(|i| self.path[..=i].chars().count())
            .unwrap_or(0);
        let name: String = self.path.chars().skip(name_start).collect();
        let stem = match name.rfind('.') {
            Some(i) if name[i..].eq_ignore_ascii_case(&format!(".{FILE_EXTENSION}")) => {
                name[..i].chars().count()
            }
            Some(_) if !name.starts_with('.') => name[..name.rfind('.').unwrap()].chars().count(),
            _ => name.chars().count(),
        };
        self.select = Some((name_start, name_start + stem));
        self.cursor = name_start + stem;
    }

    /// Re-read `cwd`: directories first, then `*.oframe` files, each sorted
    /// case-insensitively; other files are hidden. An unreadable `cwd` yields
    /// an empty list plus an inline error rather than panicking.
    pub fn refresh(&mut self) {
        self.rebuild_sidebar();
        let Ok(rd) = std::fs::read_dir(&self.cwd) else {
            self.entries = Vec::new();
            self.selected = None;
            self.error = Some(format!(
                "can't read {} · pick another folder",
                App::short_path(&self.cwd)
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
            } else if name
                .to_ascii_lowercase()
                .ends_with(self.file_extension())
            {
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
        dirs.sort_by_key(|a| a.name.to_lowercase());
        files.sort_by_key(|a| a.name.to_lowercase());
        // Conventional virtual parent row, first, except at the root.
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
        if self.selected.is_some_and(|s| s >= self.entries.len()) {
            self.selected = None;
        }
    }

    fn rebuild_sidebar(&mut self) {
        let (folder_icon, file_icon) = fs_glyphs();
        let icon = |label: &str| place_icon(label).unwrap_or_else(|| folder_icon.clone());
        let mut out = Vec::new();
        let recent: Vec<PathBuf> = self
            .recent
            .iter()
            .filter(|p| p.is_file())
            .filter(|p| {
                self.purpose != DialogPurpose::ImportCast
                    || p.extension()
                        .and_then(|e| e.to_str())
                        .is_some_and(|e| e.eq_ignore_ascii_case("cast"))
            })
            .take(RECENT_MAX)
            .cloned()
            .collect();
        if !recent.is_empty() {
            out.push(Place {
                label: "Recent".to_string(),
                icon: String::new(),
                path: None,
                is_dir: false,
            });
            for p in recent {
                let label = p
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_else(|| App::short_path(&p));
                out.push(Place {
                    label,
                    icon: file_icon.clone(),
                    path: Some(p),
                    is_dir: false,
                });
            }
        }
        out.push(Place {
            label: "Root".to_string(),
            icon: icon("Root"),
            path: Some(PathBuf::from("/")),
            is_dir: true,
        });
        if let Some(home) = std::env::var("HOME").ok().map(PathBuf::from) {
            if home.is_dir() {
                out.push(Place {
                    label: "Home".to_string(),
                    icon: icon("Home"),
                    path: Some(home.clone()),
                    is_dir: true,
                });
            }
            for sub in ["Documents", "Downloads", "Music", "Pictures", "Videos", "Work"] {
                let p = home.join(sub);
                if p.is_dir() {
                    out.push(Place {
                        label: sub.to_string(),
                        icon: icon(sub),
                        path: Some(p),
                        is_dir: true,
                    });
                }
            }
        }
        self.sidebar = out;
    }

    // --- the single path field ------------------------------------------

    /// Extension the list shows for this purpose.
    fn file_extension(&self) -> &'static str {
        match self.purpose {
            DialogPurpose::ImportCast => ".cast",
            _ => ".oframe",
        }
    }

    pub fn editing(&self) -> bool {
        self.focused
    }

    pub fn begin_edit(&mut self, at: Option<usize>) {
        self.focused = true;
        if let Some(at) = at {
            self.cursor = at;
            self.select = None;
        }
    }

    pub fn blur(&mut self) {
        self.focused = false;
    }

    /// The typed path expanded and made absolute against `cwd`.
    pub fn resolved_path(&self) -> PathBuf {
        let raw = App::expand_path(self.path.trim());
        if raw.is_absolute() {
            raw
        } else {
            self.cwd.join(raw)
        }
    }

    /// Path shown as written when the field omits the `.oframe` extension.
    pub fn implied_extension(&self) -> Option<&'static str> {
        if self.mode == DialogMode::Open || self.path.trim().is_empty() {
            return None;
        }
        let path = self.resolved_path();
        // A folder is never written as a file, so it grows no suffix.
        if path.is_dir() {
            return None;
        }
        let name = path.file_name()?.to_string_lossy().into_owned();
        if name.starts_with('.') && !name[1..].contains('.') {
            return None;
        }
        match Path::new(&name).extension() {
            None => Some(FILE_EXTENSION),
            Some(e) if e.eq_ignore_ascii_case(FILE_EXTENSION) => None,
            Some(_) => None,
        }
    }

    /// The exact target, or the inline reason the field is not usable yet.
    pub fn target(&self) -> Result<PathBuf, String> {
        let raw = self.path.trim();
        if raw.is_empty() {
            return Err("type a path".to_string());
        }
        let path = self.resolved_path();
        let label = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| App::short_path(&path));
        if path.is_dir() {
            return Err(match self.mode {
                DialogMode::Open => format!("{label} is a folder · open it first"),
                DialogMode::Save => format!("{label} is a folder · add a file name"),
            });
        }
        match self.mode {
            DialogMode::Open => {
                if path.is_file() {
                    Ok(path)
                } else {
                    Err(format!("{} not found · pick a file", App::short_path(&path)))
                }
            }
            DialogMode::Save => {
                if let Some(ext) = path.extension().and_then(|e| e.to_str()) {
                    if !ext.eq_ignore_ascii_case(FILE_EXTENSION) {
                        return Err(format!(
                            "only .{FILE_EXTENSION} files · remove .{ext}"
                        ));
                    }
                }
                Ok(match self.implied_extension() {
                    Some(ext) => PathBuf::from(format!("{}.{ext}", path.display())),
                    None => path,
                })
            }
        }
    }

    pub fn confirm_path(&self) -> Option<PathBuf> {
        self.target().ok()
    }

    /// True while the confirm button would replace an existing file.
    pub fn target_exists(&self) -> bool {
        self.target().is_ok_and(|p| p.exists())
    }

    /// Arm the overwrite for the exact target at the current field epoch.
    pub fn arm_overwrite(&mut self) {
        if let Ok(path) = self.target() {
            self.overwrite = Some((path, self.epoch));
        }
    }

    pub fn overwrite_armed(&self) -> Option<PathBuf> {
        let (path, epoch) = self.overwrite.as_ref()?;
        if *epoch != self.epoch {
            return None;
        }
        let target = self.target().ok()?;
        (target == *path).then(|| path.clone())
    }

    /// Any field change disarm the guard, drops the selection and follows
    /// the typed folder into view.
    fn changed(&mut self) {
        self.epoch = self.epoch.wrapping_add(1);
        self.overwrite = None;
        self.select = None;
        self.error = None;
        self.sync_cwd();
    }

    /// Follow the field's directory: typing (or pasting) a path into an
    /// existing folder lists it without rewriting what was typed.
    fn sync_cwd(&mut self) {
        let path = self.resolved_path();
        let dir = if path.is_dir() {
            Some(path)
        } else {
            path.parent().map(|p| p.to_path_buf())
        };
        if let Some(dir) = dir {
            if dir.is_dir() && !same_dir(&dir, &self.cwd) {
                self.cwd = dir;
                self.selected = None;
                self.refresh();
            }
        }
    }

    fn delete_selection(&mut self) -> bool {
        let Some((a, b)) = self.select.take() else {
            return false;
        };
        let chars = self.path.chars().count();
        let (a, b) = (a.min(chars), b.min(chars));
        let (start, end) = (char_byte(&self.path, a), char_byte(&self.path, b));
        self.path.replace_range(start..end, "");
        self.cursor = a;
        true
    }

    pub fn insert(&mut self, c: char) {
        if c.is_control() || !self.focused {
            return;
        }
        self.delete_selection();
        let at = self.cursor.min(self.path.chars().count());
        let byte = char_byte(&self.path, at);
        self.path.insert(byte, c);
        self.cursor = at + 1;
        self.changed();
    }

    pub fn backspace(&mut self) {
        if !self.focused {
            return;
        }
        if self.delete_selection() {
            self.changed();
            return;
        }
        let at = self.cursor.min(self.path.chars().count());
        if at == 0 {
            return;
        }
        let (start, end) = (char_byte(&self.path, at - 1), char_byte(&self.path, at));
        self.path.replace_range(start..end, "");
        self.cursor = at - 1;
        self.changed();
    }

    pub fn delete(&mut self) {
        if !self.focused {
            return;
        }
        if self.delete_selection() {
            self.changed();
            return;
        }
        let chars = self.path.chars().count();
        let at = self.cursor.min(chars);
        if at >= chars {
            return;
        }
        let (start, end) = (char_byte(&self.path, at), char_byte(&self.path, at + 1));
        self.path.replace_range(start..end, "");
        self.changed();
    }

    pub fn move_cursor(&mut self, dir: i32) {
        self.select = None;
        let len = self.path.chars().count();
        let at = self.cursor.min(len) as i32;
        self.cursor = (at + dir).clamp(0, len as i32) as usize;
    }

    /// The visible slice of the field for a `budget`-wide row: the head drops
    /// (left truncation) only as far as the caret needs it to.
    pub fn path_view(&self, budget: usize) -> PathView {
        let chars: Vec<char> = self.path.chars().collect();
        let at = self.cursor.min(chars.len());
        let head: String = chars[..at].iter().collect();
        let head_w = width_of(&head);
        let total = width_of(&self.path);
        let want = if total > budget {
            (total - budget).min(head_w)
        } else {
            0
        };
        let start = char_at_cells(&self.path, want);
        let skip: usize = chars[..start].iter().map(|c| width_of(&c.to_string())).sum();
        let text: String = chars[start..].iter().collect();
        let caret_cells = head_w.saturating_sub(skip);
        PathView {
            caret_char: char_at_cells(&text, caret_cells),
            text,
            start,
            skip,
        }
    }

    /// Char index of the caret for a click `off` cells into a `budget`-wide
    /// field.
    pub fn caret_at(&self, budget: usize, off: usize) -> usize {
        let view = self.path_view(budget);
        char_at_cells(&self.path, view.skip + off)
    }

    // --- list and navigation --------------------------------------------

    /// Move the highlight by `dir` rows, wrapping. Empty list → `None`.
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

    /// Single click: select the row and put its path in the field. Folders
    /// are not entered and files are not confirmed until a real double-click
    /// (or the confirm button).
    pub fn click_row(&mut self, idx: usize) {
        self.selected = Some(idx);
        self.focused = false;
        self.new_folder = None;
        self.error = None;
        self.select = None;
        self.overwrite = None;
        self.epoch = self.epoch.wrapping_add(1);
        let Some(entry) = self.entries.get(idx) else {
            return;
        };
        let name = entry.name.clone();
        let is_dir = entry.is_dir;
        if name == ".." {
            if let Some(parent) = self.cwd.parent() {
                self.path = App::short_path(parent);
            }
        } else {
            let path = self.cwd.join(&name);
            self.path = App::short_path(&path);
            if is_dir {
                self.path.push('/');
            }
        }
        self.cursor = self.path.chars().count();
    }

    /// True when this press is a real double-click on the same row (≤ 500 ms).
    pub fn row_press(&mut self, idx: usize) -> bool {
        let double = matches!(
            self.last_click,
            Some((prev, at)) if prev == idx && at.elapsed().as_millis() <= 500
        );
        self.last_click = Some((idx, Instant::now()));
        double
    }

    /// Clear the double-click latch (navigation and field edits break it).
    pub fn reset_click(&mut self) {
        self.last_click = None;
    }

    /// Navigate into the selected folder. No-op on a file.
    pub fn enter_selected(&mut self) -> bool {
        let Some(entry) = self.selected.and_then(|s| self.entries.get(s)) else {
            return false;
        };
        let name = entry.name.clone();
        if !entry.is_dir {
            return false;
        }
        if name == ".." {
            self.go_up();
        } else {
            self.set_cwd(self.cwd.join(&name), true);
        }
        true
    }

    /// Go to the parent directory (selection resets). No-op at the root.
    pub fn go_up(&mut self) {
        if let Some(parent) = self.cwd.parent().map(|p| p.to_path_buf()) {
            self.set_cwd(parent, true);
        }
    }

    /// Jump to `path`: directories become `cwd`; a file path jumps to its
    /// parent and selects the file when it is listed.
    pub fn goto(&mut self, path: PathBuf) {
        if path.is_dir() {
            self.set_cwd(path, true);
        } else if let Some(parent) = path.parent().map(|p| p.to_path_buf()) {
            if parent.is_dir() {
                let name = path
                    .file_name()
                    .map(|s| s.to_string_lossy().into_owned());
                self.cwd = parent;
                self.refresh();
                self.selected = name.and_then(|n| {
                    self.entries
                        .iter()
                        .position(|e| !e.is_dir && e.name == n)
                });
                self.path = App::short_path(&path);
                self.cursor = self.path.chars().count();
            }
        }
    }

    /// Change folders, keeping the field's file name so Save keeps its target.
    fn set_cwd(&mut self, dir: PathBuf, keep_name: bool) {
        let name = if keep_name {
            let resolved = self.resolved_path();
            (!resolved.is_dir())
                .then(|| resolved.file_name().map(|n| n.to_string_lossy().into_owned()))
                .flatten()
        } else {
            None
        };
        self.cwd = dir;
        self.refresh();
        self.selected = None;
        let kept_name = name.is_some();
        self.path = match name {
            Some(name) => format!("{}/{}", App::short_path(&self.cwd), name),
            None => App::short_path(&self.cwd),
        };
        self.cursor = self.path.chars().count();
        self.select = None;
        if kept_name && self.mode == DialogMode::Save {
            self.select_stem();
        }
        self.epoch = self.epoch.wrapping_add(1);
        self.overwrite = None;
        self.error = None;
        self.reset_click();
    }

    /// Sidebar click: a folder jumps there, a recent file becomes the target.
    pub fn goto_place(&mut self, idx: usize) {
        let Some(place) = self.sidebar.get(idx).cloned() else {
            return;
        };
        let Some(path) = place.path else {
            return;
        };
        if place.is_dir {
            self.set_cwd(path, true);
        } else {
            self.goto(path);
            self.focused = false;
        }
    }

    // --- inline new folder ----------------------------------------------

    pub fn begin_new_folder(&mut self) {
        if self.mode != DialogMode::Save || self.new_folder.is_some() {
            return;
        }
        self.new_folder = Some(NewFolderRow {
            buf: "New Folder".to_string(),
            cursor: 10,
            suggested: true,
        });
        self.focused = false;
        self.error = None;
    }

    pub fn new_folder_push(&mut self, c: char) {
        let Some(row) = self.new_folder.as_mut() else {
            return;
        };
        if c.is_control() {
            return;
        }
        if std::mem::take(&mut row.suggested) {
            row.buf.clear();
            row.cursor = 0;
        }
        let at = row.cursor.min(row.buf.chars().count());
        let byte = char_byte(&row.buf, at);
        row.buf.insert(byte, c);
        row.cursor = at + 1;
    }

    pub fn new_folder_pop(&mut self) {
        let Some(row) = self.new_folder.as_mut() else {
            return;
        };
        if std::mem::take(&mut row.suggested) {
            row.buf.clear();
            row.cursor = 0;
            return;
        }
        let at = row.cursor.min(row.buf.chars().count());
        if at == 0 {
            return;
        }
        let (start, end) = (char_byte(&row.buf, at - 1), char_byte(&row.buf, at));
        row.buf.replace_range(start..end, "");
        row.cursor = at - 1;
    }

    pub fn new_folder_move(&mut self, dir: i32) {
        let Some(row) = self.new_folder.as_mut() else {
            return;
        };
        let len = row.buf.chars().count();
        let at = row.cursor.min(len) as i32;
        row.cursor = (at + dir).clamp(0, len as i32) as usize;
    }

    pub fn new_folder_cancel(&mut self) {
        self.new_folder = None;
    }

    /// Create and enter the named folder. False keeps the row so the typed
    /// name is not lost.
    pub fn new_folder_commit(&mut self) -> bool {
        let Some(row) = self.new_folder.take() else {
            return false;
        };
        let name = row.buf.trim().to_string();
        if name.is_empty() || name.contains('/') {
            self.new_folder = Some(row);
            self.error = Some("folder name: not empty, no slashes".to_string());
            return false;
        }
        let path = self.cwd.join(&name);
        if path.exists() {
            self.new_folder = Some(row);
            self.error = Some(format!("{name} already exists · pick another name"));
            return false;
        }
        match std::fs::create_dir(&path) {
            Ok(()) => {
                self.set_cwd(path, true);
                // Back to the name: the folder is ready for it.
                self.focused = true;
                true
            }
            Err(e) => {
                self.new_folder = Some(row);
                self.error = Some(format!("can't create {name} ({})", io_text(&e)));
                false
            }
        }
    }
}

/// Path to `name` inside the omaframe config dir (`~/.config/omaframe`,
/// `XDG_CONFIG_HOME`-aware). `None` when no config dir is resolvable.
pub fn config_file(name: &str) -> Option<PathBuf> {
    App::config_dir().map(|d| d.join(name))
}

/// File-row title parts: the label role, the dim folder, the name, a dim
/// suffix and the right-aligned note.
pub struct FileTitle {
    pub label: &'static str,
    pub dir: String,
    pub name: String,
    pub suffix: String,
    pub star: bool,
    pub note: String,
}

/// Inline File-row editor kind.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum TitleEditKind {
    /// Rename the target (Save As into the same folder).
    Name,
    /// Type the whole `~`-shortened folder path.
    Folder,
    /// Rename the file on disk (Edit menu).
    Rename,
}

/// The File-row field. A name edit writes into `dir`; a folder edit types the
/// whole path; a rename moves the file on disk instead of saving a copy.
#[derive(Clone, Debug)]
pub struct TitleEdit {
    pub kind: TitleEditKind,
    pub buf: String,
    pub cursor: usize,
    /// The whole buffer is selected: the first keystroke replaces it.
    pub select_all: bool,
    pub dir: PathBuf,
}

impl App {
    /// `~`-shortened path for chrome and status messages (one format
    /// everywhere). Only a real home prefix abbreviates: `/home/u2/x` under
    /// `/home/u` is not `~2/x`.
    pub fn short_path(path: &std::path::Path) -> String {
        let s = path.display().to_string();
        match std::env::var("HOME")
            .ok()
            .and_then(|home| s.strip_prefix(&home).map(str::to_string))
        {
            Some(rest) if rest.is_empty() || rest.starts_with('/') => format!("~{rest}"),
            _ => s,
        }
    }

    /// File-row title: the mode's label, the folder (dim), the name, the dim
    /// suffix and the right-aligned note.
    pub fn file_title(&self) -> FileTitle {
        if let Some(builder) = &self.builder {
            return FileTitle {
                label: "Widget",
                dir: String::new(),
                name: builder.name.clone(),
                suffix: " (builder)".to_string(),
                star: self.dirty,
                note: String::new(),
            };
        }
        if let Some(template) = &self.template {
            return FileTitle {
                label: "Style",
                dir: String::new(),
                name: template.style.clone(),
                suffix: " (template)".to_string(),
                star: self.dirty,
                note: String::new(),
            };
        }
        let dir = self
            .file_path
            .as_ref()
            .map(|p| self.absolutize(p))
            .and_then(|p| p.parent().map(|d| d.to_path_buf()))
        .unwrap_or_else(|| self.dialog_start_dir());
        let name = match &self.file_path {
            Some(p) => p
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| "untitled".to_string()),
            None => "untitled".to_string(),
        };
        let written = self.saved_at.is_some();
        let star = self.dirty || (self.file_path.is_some() && !written);
        let note = if !written {
            "not saved yet".to_string()
        } else if self.dirty {
            String::new()
        } else {
            format!("saved {}", clock_label(self.saved_at.unwrap_or(SystemTime::UNIX_EPOCH)))
        };
        FileTitle {
            label: "File",
            dir: format!("{}/", Self::short_path(&dir)),
            name,
            suffix: String::new(),
            star,
            note,
        }
    }

    /// Full `~`-shortened path for hover hints and statuses.
    pub fn title_path(&self) -> String {
        let title = self.file_title();
        if title.label == "File" {
            format!("{}{}", title.dir, title.name)
        } else {
            format!("{}{}", title.name, title.suffix)
        }
    }

    // --- recent files ----------------------------------------------------

    fn recent_file() -> Option<PathBuf> {
        config_file("recent")
    }

    pub(super) fn read_recent() -> Vec<PathBuf> {
        let Some(f) = Self::recent_file() else {
            return Vec::new();
        };
        let Ok(text) = std::fs::read_to_string(f) else {
            return Vec::new();
        };
        text.lines()
            .map(str::trim)
            .filter(|l| !l.is_empty())
            .map(PathBuf::from)
            .filter(|p| p.is_file())
            .take(RECENT_MAX)
            .collect()
    }

    fn write_recent(list: &[PathBuf]) {
        if cfg!(test) {
            return;
        }
        if let Some(f) = Self::recent_file() {
            if let Some(parent) = f.parent() {
                let _ = std::fs::create_dir_all(parent);
            }
            let body: String = list.iter().map(|p| format!("{}\n", p.display())).collect();
            let _ = std::fs::write(f, body);
        }
    }

    /// Newest first, no duplicates, capped; missing files drop out on read.
    pub(super) fn record_recent(&mut self, path: &std::path::Path) {
        let abs = self.absolutize(path);
        self.recent.retain(|p| p != &abs);
        self.recent.insert(0, abs);
        self.recent.truncate(RECENT_MAX);
        Self::write_recent(&self.recent);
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

    /// SaveAs filename: the bound file's actual name when bound, else
    /// `<doc name>.oframe`.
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

    // --- File-row inline editor -----------------------------------------

    pub fn title_edit_active(&self) -> bool {
        self.title_edit.is_some()
    }

    /// Click the title's name: edit the stem, preselected, saving into the
    /// current (or last-used) folder.
    pub fn title_begin_name(&mut self) {
        let (dir, name) = match &self.file_path {
            Some(p) => {
                let abs = self.absolutize(p);
                (
                    abs.parent().map(|d| d.to_path_buf()).unwrap_or_else(|| self.dialog_start_dir()),
                    abs.file_name()
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or_default(),
                )
            }
            None => (self.dialog_start_dir(), String::new()),
        };
        let stem = if self.file_path.is_none() {
            String::new()
        } else {
            Path::new(&name)
                .file_stem()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_default()
        };
        self.title_edit = Some(TitleEdit {
            kind: TitleEditKind::Name,
            buf: stem,
            cursor: 0,
            select_all: true,
            dir,
        });
        self.set_status("name the file · Enter saves as · Esc cancels");
    }

    /// Click the dim folder: edit the whole path, which Save As follows.
    pub fn title_begin_folder(&mut self) {
        let dir = self
            .file_path
            .as_ref()
            .map(|p| {
                self.absolutize(p)
                    .parent()
                    .map(|d| d.to_path_buf())
                    .unwrap_or_else(|| self.dialog_start_dir())
            })
            .unwrap_or_else(|| self.dialog_start_dir());
        let buf = Self::short_path(&dir);
        self.title_edit = Some(TitleEdit {
            kind: TitleEditKind::Folder,
            cursor: buf.chars().count(),
            buf,
            select_all: false,
            dir,
        });
        self.set_status("folder · Enter uses it · Esc cancels");
    }

    /// Edit menu → rename the file on disk (keeps the document bound).
    pub fn title_begin_rename(&mut self) {
        let Some(path) = self.file_path.clone() else {
            self.set_error("not saved yet · save the file first");
            return;
        };
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let stem = name
            .strip_suffix(&format!(".{FILE_EXTENSION}"))
            .unwrap_or(&name)
            .to_string();
        self.title_edit = Some(TitleEdit {
            kind: TitleEditKind::Rename,
            buf: stem,
            cursor: 0,
            select_all: true,
            dir: path.parent().map(|d| d.to_path_buf()).unwrap_or_else(|| self.dialog_start_dir()),
        });
        self.set_status("rename on disk · Enter moves the file · Esc cancels");
    }

    pub fn title_insert(&mut self, c: char) {
        let Some(edit) = self.title_edit.as_mut() else {
            return;
        };
        if c.is_control() {
            return;
        }
        if std::mem::take(&mut edit.select_all) {
            edit.buf.clear();
            edit.cursor = 0;
        }
        let at = edit.cursor.min(edit.buf.chars().count());
        let byte = char_byte(&edit.buf, at);
        edit.buf.insert(byte, c);
        edit.cursor = at + 1;
    }

    pub fn title_pop(&mut self) {
        let Some(edit) = self.title_edit.as_mut() else {
            return;
        };
        if std::mem::take(&mut edit.select_all) {
            edit.buf.clear();
            edit.cursor = 0;
            return;
        }
        let at = edit.cursor.min(edit.buf.chars().count());
        if at == 0 {
            return;
        }
        let (start, end) = (char_byte(&edit.buf, at - 1), char_byte(&edit.buf, at));
        edit.buf.replace_range(start..end, "");
        edit.cursor = at - 1;
    }

    pub fn title_delete(&mut self) {
        let Some(edit) = self.title_edit.as_mut() else {
            return;
        };
        if std::mem::take(&mut edit.select_all) {
            edit.buf.clear();
            edit.cursor = 0;
            return;
        }
        let chars = edit.buf.chars().count();
        let at = edit.cursor.min(chars);
        if at >= chars {
            return;
        }
        let (start, end) = (char_byte(&edit.buf, at), char_byte(&edit.buf, at + 1));
        edit.buf.replace_range(start..end, "");
    }

    pub fn title_move_cursor(&mut self, dir: i32) {
        if let Some(edit) = self.title_edit.as_mut() {
            edit.select_all = false;
            let len = edit.buf.chars().count();
            let at = edit.cursor.min(len) as i32;
            edit.cursor = (at + dir).clamp(0, len as i32) as usize;
        }
    }

    pub fn title_cancel(&mut self) {
        if self.title_edit.take().is_some() {
            self.set_status("cancelled");
        }
    }

    /// Commit the File-row field: name → Save As, folder → use it, rename →
    /// move the file. Failures keep the typed text in the field.
    pub fn title_commit(&mut self) -> bool {
        let Some(edit) = self.title_edit.take() else {
            return false;
        };
        match edit.kind {
            TitleEditKind::Name => self.title_name_commit(edit),
            TitleEditKind::Folder => self.title_folder_commit(edit),
            TitleEditKind::Rename => self.title_rename_commit(edit),
        }
    }

    fn title_name_commit(&mut self, edit: TitleEdit) -> bool {
        let name = match oframe_name(&edit.buf) {
            Ok(name) => name,
            Err(msg) => {
                self.title_edit = Some(edit);
                self.set_error(msg);
                return false;
            }
        };
        let target = edit.dir.join(&name);
        if self.save_as_path(target) {
            true
        } else {
            self.title_edit = Some(edit);
            false
        }
    }

    fn title_folder_commit(&mut self, edit: TitleEdit) -> bool {
        let dir = self.absolutize(&App::expand_path(edit.buf.trim()));
        if !dir.is_dir() {
            self.title_edit = Some(edit);
            self.set_error(format!(
                "{} does not exist · click create folder",
                Self::short_path(&dir)
            ));
            return false;
        }
        if self.use_folder(dir) {
            true
        } else {
            self.title_edit = Some(edit);
            false
        }
    }

    /// Make `dir` the document's folder: an unbound document only remembers
    /// it; a bound one is written there under its current name (Save As).
    fn use_folder(&mut self, dir: PathBuf) -> bool {
        self.remember_dir(&dir);
        let Some(path) = self.file_path.clone() else {
            self.set_status(format!(
                "folder set to {} · click the name to save",
                Self::short_path(&dir)
            ));
            return true;
        };
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let target = dir.join(&name);
        if target == path {
            self.set_status(format!("folder {} · unchanged", Self::short_path(&dir)));
            return true;
        }
        if target.exists() {
            self.set_error(format!(
                "{} exists there · use Save as",
                Self::short_path(&target)
            ));
            return false;
        }
        self.save_as_path(target)
    }

    fn title_rename_commit(&mut self, edit: TitleEdit) -> bool {
        let Some(current) = self.file_path.clone() else {
            self.set_error("not saved yet · nothing to rename");
            return false;
        };
        let name = match oframe_name(&edit.buf) {
            Ok(name) => name,
            Err(msg) => {
                self.title_edit = Some(edit);
                self.set_error(msg);
                return false;
            }
        };
        let target = edit.dir.join(&name);
        if target == current {
            self.set_status("file name unchanged");
            return true;
        }
        if target.exists() {
            self.title_edit = Some(edit);
            self.set_error(format!(
                "{} exists · rename cancelled",
                Self::short_path(&target)
            ));
            return false;
        }
        match std::fs::rename(&current, &target) {
            Ok(()) => {
                self.file_path = Some(target.clone());
                self.remember_dir(&edit.dir);
                self.record_recent(&target);
                self.set_status(format!("renamed to {}", Self::short_path(&target)));
                true
            }
            Err(e) => {
                self.title_edit = Some(edit);
                self.set_error(format!(
                    "can't rename {} ({}) · still {}",
                    Self::short_path(&current),
                    io_text(&e),
                    Self::short_path(&current)
                ));
                false
            }
        }
    }

    /// Inline `create folder` affordance: make the typed folder, then use it.
    pub fn title_create_folder(&mut self) {
        let Some(edit) = self.title_edit.clone() else {
            return;
        };
        if edit.kind != TitleEditKind::Folder {
            return;
        }
        let dir = self.absolutize(&App::expand_path(edit.buf.trim()));
        if dir.as_os_str().is_empty() {
            return;
        }
        match std::fs::create_dir_all(&dir) {
            Ok(()) => {
                self.title_edit = None;
                self.use_folder(dir);
            }
            Err(e) => {
                self.set_error(format!(
                    "can't create {} ({})",
                    Self::short_path(&dir),
                    io_text(&e)
                ));
            }
        }
    }

    /// True when the folder the File-row editor names does not exist yet.
    pub fn title_folder_missing(&self) -> bool {
        match &self.title_edit {
            Some(edit) if edit.kind == TitleEditKind::Folder => {
                let dir = self.absolutize(&App::expand_path(edit.buf.trim()));
                !dir.as_os_str().is_empty() && !dir.is_dir()
            }
            _ => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::test_support::*;

    #[test]
    fn dialog_navigation_and_targets() {
        let root = tempdir("dlg");
        std::fs::create_dir_all(root.join("sub").join("nested")).unwrap();
        std::fs::write(root.join("sub").join("a.oframe"), "{}").unwrap();
        std::fs::write(root.join("b.oframe"), "{}").unwrap();
        std::fs::write(root.join("ignore.txt"), "x").unwrap();

        let mut d = FileDialog::new(DialogMode::Open, DialogPurpose::Load, root.clone(), Vec::new());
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
        assert!(d.sidebar.iter().any(|p| p.label == "Root"));
        assert_eq!(d.selected, None);
        d.move_selection(1);
        assert_eq!(d.selected, Some(0));
        let sub_idx = d.entries.iter().position(|e| e.name == "sub").unwrap();
        d.selected = Some(sub_idx);
        assert!(d.enter_selected());
        assert_eq!(d.cwd, root.join("sub"));
        assert_eq!(d.selected, None);
        d.go_up();
        assert_eq!(d.cwd, root);
        d.goto(root.join("sub").join("a.oframe"));
        assert_eq!(d.cwd, root.join("sub"));
        assert_eq!(d.selected, Some(2));
        d.goto(root.clone());

        let file_idx = d
            .entries
            .iter()
            .position(|e| !e.is_dir && e.name == "b.oframe")
            .unwrap();
        d.click_row(file_idx);
        assert_eq!(d.target(), Ok(root.join("b.oframe")));
        let dir_idx = d
            .entries
            .iter()
            .position(|e| e.is_dir && e.name == "sub")
            .unwrap();
        d.click_row(dir_idx);
        assert!(d.target().is_err(), "a folder is never the target");

        // New folders are a Save-mode affordance only.
        d.begin_new_folder();
        assert!(d.new_folder.is_none(), "Open pickers never create folders");

        let mut s = FileDialog::new(DialogMode::Save, DialogPurpose::SaveAs, root.clone(), Vec::new());
        s.begin_new_folder();
        assert!(s.new_folder.is_some());
        s.new_folder_cancel();
        assert!(s.new_folder.is_none());
        assert!(s.confirm_path().is_none(), "a folder is not a target");
        s.set_target("n.oframe");
        s.begin_edit(None);
        assert_eq!(s.confirm_path(), Some(root.join("n.oframe")));
        assert_eq!(s.path, App::short_path(&root.join("n.oframe")));
        // The prefilled stem is selected, so typing replaces it.
        s.insert('x');
        assert_eq!(s.path, App::short_path(&root.join("x.oframe")));
        s.backspace();
        assert_eq!(s.path, App::short_path(&root.join(".oframe")));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn oframe_names_refuse_foreign_extensions() {
        assert_eq!(oframe_name("notes").unwrap(), "notes.oframe");
        assert_eq!(oframe_name("notes.oframe").unwrap(), "notes.oframe");
        assert_eq!(oframe_name("notes.OFRAME").unwrap(), "notes.oframe");
        assert!(oframe_name("notes.txt").is_err());
        assert!(oframe_name("  ").is_err());
        assert!(oframe_name("a/b").is_err());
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
        let d = FileDialog::new(DialogMode::Open, DialogPurpose::Load, root.clone(), Vec::new());
        let names: Vec<&str> = d.entries.iter().map(|e| e.name.as_str()).collect();
        assert!(names.contains(&"lower.oframe"));
        assert!(names.contains(&"upper.OFRAME"));
        assert!(names.contains(&"mixed.OfRaMe"));
        assert!(!names.contains(&"notes.txt"));
        let _ = std::fs::remove_dir_all(&root);
    }
}

