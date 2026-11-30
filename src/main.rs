//! omaframe — native terminal TUI wireframing app.
//!
//! `omaframe [FILE]` opens the file or starts an 80×24 document bound to that
//! path. Routing precedence is strict: modal file dialog / unsaved choice,
//! then keyboard overlays, then the alternate key scheme, then the inline
//! layer rename, then native bindings. Terminal state is restored on exit and
//! on panic.

mod app;
mod keys;
mod ui;

use std::io::{self, Write};
use std::path::PathBuf;
use std::time::Instant;

use crossterm::{
    cursor::{Hide, Show},
    event::{
        self, DisableBracketedPaste, DisableMouseCapture, EnableBracketedPaste,
        EnableMouseCapture, Event, KeyCode, KeyEventKind, KeyModifiers, MouseButton,
        MouseEventKind,
    },
    execute,
    terminal::{self, EnterAlternateScreen, LeaveAlternateScreen},
};
use omaframe::model::{Document, PaintColor, load_file};
use omaframe::{clipboard, theme};
use ratatui::{Terminal, backend::CrosstermBackend, layout::Rect};

use app::{App, DialogMode, LayerHit, PickerRow, Tool};
use ui::LayoutAreas;

fn doc_name_for(path: &std::path::Path) -> String {
    let file_name = path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("");
    let stripped = file_name
        .strip_suffix(".oframe")
        .unwrap_or(file_name);
    if stripped.is_empty() {
        "untitled".to_string()
    } else {
        stripped.to_string()
    }
}

/// Tilde-expand a CLI path without forcing UTF-8: `~/x` and `~` resolve
/// against `$HOME`, everything else passes through. UTF-8 paths defer to
/// [`App::expand_path`] so the `~` rule lives in one place.
fn expand_path_os(raw: &std::path::Path) -> PathBuf {
    if let Some(s) = raw.to_str() {
        return App::expand_path(s);
    }
    let bytes = raw.as_os_str().as_encoded_bytes();
    let is_tilde =
        bytes.first() == Some(&b'~') && (bytes.len() == 1 || bytes[1] == b'/');
    if !is_tilde {
        return raw.to_path_buf();
    }
    let Some(home) = std::env::var_os("HOME") else {
        return raw.to_path_buf();
    };
    let mut out = PathBuf::from(home);
    if bytes.len() > 2 {
        #[cfg(unix)]
        {
            use std::os::unix::ffi::OsStrExt;
            out.push(std::ffi::OsStr::from_bytes(&bytes[2..]));
        }
        #[cfg(not(unix))]
        {
            out.push(&raw.to_string_lossy()[2..]);
        }
    }
    out
}

fn open_or_create(path: Option<PathBuf>) -> (Document, Option<PathBuf>) {
    // Absolutize against the startup cwd so the bound path (and every
    // Save/SaveAs dialog seeded from it) survives later navigation.
    let path = path.map(|p| expand_path_os(&p)).map(|p| {
        if p.is_absolute() {
            p
        } else if let Ok(cwd) = std::env::current_dir() {
            cwd.join(p)
        } else {
            p
        }
    });
    match path {
        Some(p) => {
            if p.exists() {
                match load_file(&p) {
                    Ok(doc) => (doc, Some(p)),
                    Err(e) => {
                        eprintln!("omaframe: cannot load {}: {e}", p.display());
                        std::process::exit(1);
                    }
                }
            } else {
                let doc = Document::new(doc_name_for(&p), 80, 24);
                (doc, Some(p))
            }
        }
        None => (Document::new("untitled", 80, 24), None),
    }
}

fn restore_terminal() {
    let _ = terminal::disable_raw_mode();
    let mut out = io::stdout();
    // Release the Shift-modifier mouse request before leaving the screen.
    let _ = out.write_all(shift_mouse_seq(false).as_bytes());
    let _ = execute!(
        out,
        LeaveAlternateScreen,
        DisableMouseCapture,
        DisableBracketedPaste,
        Show
    );
    let _ = out.flush();
}

/// XTSHIFTESCAPE: ask the terminal to pass Shift-modified mouse reports
/// through instead of using them for text selection (Ghostty, foot and kitty
/// swallow Shift+drag by default, which freezes Box/Line shift gestures).
/// Terminals that ignore it behave as before; the sticky square/h-first locks
/// cover those. Requested on startup, released on exit.
fn shift_mouse_seq(enable: bool) -> &'static str {
    if enable {
        "\x1b[>1s"
    } else {
        "\x1b[>0s"
    }
}

fn request_shift_mouse(out: &mut impl Write) {
    let _ = out.write_all(shift_mouse_seq(true).as_bytes());
    let _ = out.flush();
}

/// Panic while the alternate screen is up must still restore the terminal
/// before the default hook prints the backtrace.
fn install_panic_hook() {
    let prev = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        restore_terminal();
        prev(info);
    }));
}

/// Terminal rect for mouse mapping (refreshed on resize).
fn term_area(w: u16, h: u16) -> Rect {
    Rect::new(0, 0, w, h)
}

/// A canvas gesture while renaming commits the pending name first.
fn handle_canvas_press(app: &mut App, doc_pos: (i32, i32), shift: bool) {
    if app.is_renaming_layer() {
        app.commit_layer_rename();
    }
    app.start_stroke(doc_pos.0, doc_pos.1, shift);
}

/// True when the open dialog is an Open picker (vs a save picker).
fn dialog_is_open_mode(app: &App) -> bool {
    app.file_dialog
        .as_ref()
        .is_some_and(|d| d.mode == DialogMode::Open)
}

fn dialog_selected_entry(app: &App) -> Option<&app::DirEntry> {
    let d = app.file_dialog.as_ref()?;
    d.entries.get(d.selected?)
}

fn dialog_selected_is_file(app: &App) -> bool {
    dialog_selected_entry(app).is_some_and(|e| !e.is_dir)
}

fn dialog_selected_is_dir(app: &App) -> bool {
    dialog_selected_entry(app).is_some_and(|e| e.is_dir)
}

/// Swatch colour for a [`theme::ColorRow::Entry`] address. `None` only when
/// the address is stale (theme reloaded mid-click). Callers build the groups
/// once per event and share them across every lookup.
fn color_at(groups: &[theme::ColorGroup], group: usize, index: usize) -> Option<PaintColor> {
    groups
        .get(group)?
        .entries
        .get(index)
        .map(|e| e.color.clone())
}

// ---------------------------------------------------------------------------
// Keyboard
// ---------------------------------------------------------------------------

/// Unsaved-work choice: owns every key. `S` saves, `D` discards, `C`/Esc
/// cancel, Enter takes the safe default (Save); anything else is swallowed.
fn handle_unsaved_key(app: &mut App, code: KeyCode, mods: KeyModifiers) -> bool {
    if mods.intersects(KeyModifiers::CONTROL | KeyModifiers::ALT | KeyModifiers::SUPER) {
        // Ctrl-C / Ctrl-Q cancel; no chord may reach the canvas behind.
        if mods.contains(KeyModifiers::CONTROL) {
            if let KeyCode::Char(c) = code {
                if c.eq_ignore_ascii_case(&'q') || c.eq_ignore_ascii_case(&'c') {
                    app.unsaved_cancel();
                }
            }
        }
        return true;
    }
    match code {
        KeyCode::Esc => app.unsaved_cancel(),
        KeyCode::Enter => app.unsaved_save(),
        KeyCode::Char(c) => match c.to_ascii_lowercase() {
            's' => app.unsaved_save(),
            'd' => app.unsaved_discard(),
            'c' => app.unsaved_cancel(),
            _ => {}
        },
        _ => {}
    }
    true
}

/// Modal file dialog: owns every key. Typing only feeds the Save filename box
/// — Open pickers ignore it (their target is the highlighted entry).
fn handle_dialog_key(app: &mut App, code: KeyCode, mods: KeyModifiers) -> bool {
    if app.unsaved.is_some() {
        return handle_unsaved_key(app, code, mods);
    }
    if app.file_dialog.is_none() {
        return false;
    }
    let ctrl = mods.contains(KeyModifiers::CONTROL);
    let alt = mods.contains(KeyModifiers::ALT);

    if alt && code == KeyCode::Up {
        app.dialog_up();
        return true;
    }
    if ctrl {
        // Every Ctrl chord is consumed: Ctrl-Q/C cancel, Ctrl-L focuses the
        // path field, Ctrl-S stays on its normal save path, the rest no-op.
        match code {
            KeyCode::Char('q' | 'Q' | 'c' | 'C') => app.dialog_cancel(),
            KeyCode::Char('s' | 'S') => app.menu_save(),
            KeyCode::Up => app.dialog_up(),
            KeyCode::Char('l' | 'L') => app.dialog_path_begin(None),
            _ => {}
        }
        return true;
    }
    if app.dialog_path_editing() {
        handle_dialog_path_key(app, code, alt);
        return true;
    }
    handle_dialog_list_key(app, code, alt);
    true
}

/// The editable path field owns the keyboard while focused.
fn handle_dialog_path_key(app: &mut App, code: KeyCode, alt: bool) {
    match code {
        KeyCode::Esc => app.dialog_path_cancel(),
        KeyCode::Enter => {
            if app.dialog_path_commit() {
                app.dialog_confirm();
            }
        }
        KeyCode::Backspace => app.dialog_path_backspace(),
        KeyCode::Delete => app.dialog_path_delete(),
        KeyCode::Left => app.dialog_path_move(-1),
        KeyCode::Right => app.dialog_path_move(1),
        KeyCode::Home => app.dialog_path_home(),
        KeyCode::End => app.dialog_path_end(),
        KeyCode::Tab => app.dialog_path_tab(),
        KeyCode::Char(c) if !alt => app.dialog_path_insert(c),
        _ => {}
    }
}

fn handle_dialog_list_key(app: &mut App, code: KeyCode, alt: bool) {
    let open_mode = dialog_is_open_mode(app);
    match code {
        KeyCode::Esc => app.dialog_cancel(),
        KeyCode::Enter => {
            // Files confirm (Open picks, Save creates); highlighted folders
            // descend. Save pickers also confirm with no highlight, since the
            // filename box is then the target.
            if dialog_selected_is_dir(app) {
                app.dialog_enter();
            } else {
                app.dialog_confirm();
            }
        }
        KeyCode::Up => app.dialog_move_selection(-1),
        KeyCode::Down => app.dialog_move_selection(1),
        // Open pickers have no filename box, so Backspace/Left climb.
        KeyCode::Backspace if open_mode => app.dialog_up(),
        KeyCode::Backspace => app.dialog_backspace(),
        // Save pickers type the filename; Open pickers start an editable path.
        KeyCode::Char(c) if !alt && !open_mode => app.dialog_type(c),
        KeyCode::Char(c) if !alt => app.dialog_path_begin(Some(c)),
        KeyCode::Left if open_mode => app.dialog_up(),
        KeyCode::Left => app.dialog_cursor_move(-1),
        KeyCode::Right if !open_mode => app.dialog_cursor_move(1),
        KeyCode::Home if !open_mode => app.dialog_cursor_home(),
        KeyCode::End if !open_mode => app.dialog_cursor_end(),
        KeyCode::Delete if !open_mode => app.dialog_delete_char(),
        _ => {}
    }
}

/// Command palette: type to filter, Up/Down (or Ctrl-P/Ctrl-N) move, Enter
/// runs, Esc closes.
fn handle_command_key(app: &mut App, code: KeyCode, mods: KeyModifiers) -> bool {
    let ctrl = mods.contains(KeyModifiers::CONTROL);
    let alt = mods.contains(KeyModifiers::ALT);
    match code {
        KeyCode::Esc => app.command_close(),
        KeyCode::Enter => app.command_run(),
        KeyCode::Up => {
            if let Some(c) = app.command.as_mut() {
                c.move_sel(-1);
            }
        }
        KeyCode::Down => {
            if let Some(c) = app.command.as_mut() {
                c.move_sel(1);
            }
        }
        KeyCode::Char('p' | 'P') if ctrl => {
            if let Some(c) = app.command.as_mut() {
                c.move_sel(-1);
            }
        }
        KeyCode::Char('n' | 'N') if ctrl => {
            if let Some(c) = app.command.as_mut() {
                c.move_sel(1);
            }
        }
        KeyCode::Backspace => {
            if let Some(c) = app.command.as_mut() {
                c.pop();
            }
        }
        KeyCode::Char(ch) if !ctrl && !alt => {
            if let Some(c) = app.command.as_mut() {
                c.push(ch);
            }
        }
        _ => {}
    }
    true
}

/// Options panel: Up/Down pick a row, Left/Right/Enter/Space cycle it, Esc
/// (or Ctrl-,/Ctrl-Q) closes. Changes persist immediately.
fn handle_options_key(app: &mut App, code: KeyCode, mods: KeyModifiers) -> bool {
    if mods.contains(KeyModifiers::CONTROL) {
        if matches!(code, KeyCode::Char(',') | KeyCode::Char('q') | KeyCode::Char('Q')) {
            app.options_close();
        }
        return true;
    }
    match code {
        KeyCode::Esc => app.options_close(),
        KeyCode::Up | KeyCode::BackTab | KeyCode::Char('k' | 'K') => app.options_move(-1),
        KeyCode::Down | KeyCode::Tab | KeyCode::Char('j' | 'J') => app.options_move(1),
        KeyCode::Left => app.options_cycle(-1),
        KeyCode::Right | KeyCode::Enter | KeyCode::Char(' ') => app.options_cycle(1),
        _ => {}
    }
    true
}

/// Cheat sheet: F3/Esc close it; everything else is swallowed.
fn handle_help_key(app: &mut App, code: KeyCode) -> bool {
    if matches!(
        code,
        KeyCode::Esc | KeyCode::F(3) | KeyCode::Enter | KeyCode::Char('q')
    ) {
        app.help_close();
    }
    true
}

fn handle_key(app: &mut App, code: KeyCode, mods: KeyModifiers) -> bool {
    if app.file_dialog.is_some() || app.unsaved.is_some() {
        return handle_dialog_key(app, code, mods);
    }
    if app.command.is_some() {
        return handle_command_key(app, code, mods);
    }
    if app.options_open {
        return handle_options_key(app, code, mods);
    }
    if app.help_open {
        return handle_help_key(app, code);
    }
    // Alternate schemes resolve bare keys before native pencil/text handling.
    // Search and tool focus own their input, and a live rename editor owns
    // its keys, so the scheme stays out of those.
    if keys::active(app.options.key_scheme, app)
        && !app.search_focused
        && !app.tools_focused
        && !app.is_renaming_layer()
        && handle_scheme_key(app, code, mods)
    {
        return true;
    }
    if app.is_renaming_layer() && handle_rename_key(app, code, mods) {
        return true;
    }
    if mods.contains(KeyModifiers::CONTROL) {
        return handle_ctrl_key(app, code, mods);
    }
    if mods.contains(KeyModifiers::SUPER) {
        return handle_super_key(app, code);
    }
    if mods.contains(KeyModifiers::ALT) {
        return handle_alt_key(app, code);
    }
    handle_bare_key(app, code, mods)
}

fn handle_scheme_key(app: &mut App, code: KeyCode, mods: KeyModifiers) -> bool {
    if let Some(action) = keys::resolve(app.options.key_scheme, code, mods) {
        keys::apply(app, action);
        return true;
    }
    // A scheme owns its bare letters: an unmapped one is consumed rather than
    // leaking into the pencil-char / text handlers. Modifier chords fall
    // through to the native bindings.
    !mods.intersects(KeyModifiers::CONTROL | KeyModifiers::ALT | KeyModifiers::SUPER)
        && matches!(code, KeyCode::Char(_))
}

/// Inline layer rename: plain keys feed the buffer; modifier chords fall
/// through to their normal bindings.
fn handle_rename_key(app: &mut App, code: KeyCode, mods: KeyModifiers) -> bool {
    if mods.intersects(KeyModifiers::CONTROL | KeyModifiers::ALT | KeyModifiers::SUPER) {
        return false;
    }
    match code {
        KeyCode::Esc => app.cancel_layer_rename(),
        KeyCode::Enter => {
            app.commit_layer_rename();
        }
        KeyCode::Backspace => app.rename_pop(),
        KeyCode::Char(c) => app.rename_push(c),
        _ => {}
    }
    true
}

fn handle_ctrl_key(app: &mut App, code: KeyCode, mods: KeyModifiers) -> bool {
    let shift = mods.contains(KeyModifiers::SHIFT);
    match code {
        KeyCode::Char('s' | 'S') => {
            if shift {
                app.open_save_as_dialog();
            } else {
                app.menu_save();
            }
        }
        KeyCode::Char('z' | 'Z') => {
            if shift {
                app.redo();
            } else {
                app.undo();
            }
        }
        KeyCode::Char('y' | 'Y') => app.redo(),
        KeyCode::Char('k' | 'K') => app.open_command_palette(),
        KeyCode::Char(',') => app.open_options(),
        KeyCode::Char('a' | 'A') => app.select_all(),
        KeyCode::Char('o' | 'O') => app.open_load_dialog(),
        KeyCode::Char('n' | 'N') => app.new_file_request(),
        KeyCode::Char('q' | 'Q') => app.request_quit(),
        KeyCode::Char('c' | 'C') => app.copy_to_clipboard(),
        // No selection → consumed no-op, never a typed character.
        KeyCode::Char('x' | 'X') => {
            if app.history.selection().is_some() {
                app.cut_selection();
            }
        }
        KeyCode::Char('v' | 'V') => app.paste_clipboard(),
        KeyCode::Char('p' | 'P') => app.toggle_preview(),
        KeyCode::Char('f' | 'F') => app.cycle_fg(),
        KeyCode::Char('b' | 'B') => app.cycle_bg(),
        KeyCode::Char('e' | 'E') => export_clipboard(app),
        KeyCode::Char('h' | 'H') => {
            let idx = app.doc.active;
            app.toggle_layer_visible(idx);
        }
        KeyCode::Char('t' | 'T') => app.focus_tools(),
        _ => return false,
    }
    true
}

fn handle_super_key(app: &mut App, code: KeyCode) -> bool {
    let KeyCode::Char(c) = code else {
        return false;
    };
    match c.to_ascii_lowercase() {
        'c' => app.copy_to_clipboard(),
        'x' => app.cut_selection(),
        'v' => app.paste_clipboard(),
        _ => return false,
    }
    true
}

fn handle_alt_key(app: &mut App, code: KeyCode) -> bool {
    let KeyCode::Char(c) = code else {
        return false;
    };
    match c.to_ascii_lowercase() {
        'f' => app.cycle_fg(),
        'c' => app.cycle_bg(),
        _ => return false,
    }
    true
}

fn handle_bare_key(app: &mut App, code: KeyCode, mods: KeyModifiers) -> bool {
    let shift = mods.contains(KeyModifiers::SHIFT);
    match code {
        KeyCode::Esc => {
            if app.tools_focused {
                app.unfocus_tools();
            }
            if app.search_focused {
                app.clear_search();
            } else {
                app.cancel_stroke();
            }
            true
        }
        // Function keys are delivered reliably everywhere, so they back up
        // Ctrl-K / Ctrl-, (which some terminals cannot encode).
        KeyCode::F(1) => {
            app.open_command_palette();
            true
        }
        KeyCode::F(2) => {
            app.open_options();
            true
        }
        KeyCode::F(3) => {
            app.toggle_help();
            true
        }
        KeyCode::Enter => {
            if app.search_focused {
                app.unfocus_search();
                return true;
            }
            if app.tool == Tool::Text && app.is_text_session() {
                if shift {
                    app.text_newline();
                } else {
                    app.commit_text();
                }
                return true;
            }
            // Keyboard primary click for every other tool.
            app.key_draw(false);
            true
        }
        KeyCode::Tab => {
            app.cycle_layer(1);
            true
        }
        KeyCode::BackTab => {
            app.cycle_layer(-1);
            true
        }
        KeyCode::Left => arrow_key(app, -1, 0),
        KeyCode::Right => arrow_key(app, 1, 0),
        KeyCode::Up => arrow_key(app, 0, -1),
        KeyCode::Down => arrow_key(app, 0, 1),
        KeyCode::Delete => edit_key(app, true),
        KeyCode::Backspace => edit_key(app, false),
        KeyCode::PageUp => {
            app.cycle_palette_tab(-1);
            true
        }
        KeyCode::PageDown => {
            app.cycle_palette_tab(1);
            true
        }
        KeyCode::Char(c) => handle_char_key(app, c, shift),
        _ => false,
    }
}

fn arrow_key(app: &mut App, dx: i32, dy: i32) -> bool {
    if app.options.arrow_draws {
        app.key_move(dx, dy);
    } else {
        app.move_cursor(dx, dy);
    }
    true
}

/// Delete/Backspace: search pops, a live Text session edits its line,
/// everything else deletes at the cursor.
fn edit_key(app: &mut App, forward: bool) -> bool {
    if app.search_focused {
        app.pop_search();
    } else if app.tool == Tool::Text && app.is_text_session() {
        if forward {
            app.text_delete();
        } else {
            app.text_backspace();
        }
    } else {
        app.delete_at_cursor();
    }
    true
}

/// Single-char keys: focused search captures everything, picker focus
/// (`Ctrl-T`) captures letters as tool hotkeys, Text types, Pencil captures
/// chars as its paint character.
fn handle_char_key(app: &mut App, c: char, shift: bool) -> bool {
    if app.search_focused {
        app.push_search(c);
        return true;
    }
    if app.tools_focused {
        return app.select_focused_tool(c);
    }
    // Space is the keyboard primary click (Shift+Space the secondary) for
    // every tool that does not own it: Text types, Pencil picks a blank char.
    if c == ' ' && app.tool != Tool::Pencil && app.tool != Tool::Text {
        app.key_draw(shift);
        return true;
    }
    if app.tool == Tool::Text {
        app.type_char(c);
        return true;
    }
    if c == '/' {
        app.focus_search();
        return true;
    }
    if app.tool == Tool::Pencil {
        if palette_command(app, c) {
            return true;
        }
        app.pick_palette_char(&c.to_string());
        return true;
    }
    // Sticky gesture locks: the shift-free fallback for terminals that
    // hijack Shift+mouse for text selection.
    if app.tool == Tool::Box && c.eq_ignore_ascii_case(&'s') {
        app.toggle_square_lock();
        return true;
    }
    if app.tool == Tool::Line && c.eq_ignore_ascii_case(&'h') {
        app.toggle_hfirst_lock();
        return true;
    }
    palette_command(app, c)
}

/// `L` / `A` / `[` / `]`: box style, arrow, palette tab.
fn palette_command(app: &mut App, c: char) -> bool {
    match c {
        'L' => app.cycle_box_style(),
        'A' => app.toggle_arrow(),
        '[' => app.cycle_palette_tab(-1),
        ']' => app.cycle_palette_tab(1),
        _ => return false,
    }
    true
}

fn export_clipboard(app: &mut App) {
    let txt = match app.history.selection() {
        Some(r) => omaframe::model::export_selection(&app.doc, &r),
        None => omaframe::model::export_txt(&app.doc),
    };
    let msg = match clipboard::copy_text(&txt) {
        Ok(msg) | Err(msg) => msg,
    };
    app.set_status(msg);
}

// ---------------------------------------------------------------------------
// Mouse
// ---------------------------------------------------------------------------

/// Thumb press grabs the thumb (with its grab offset) instead of running the
/// panel's click action. Consulted after the menu and before every panel
/// click handler: a thumb press must not pick a colour, stamp a char, or
/// select a layer on its way into a drag.
fn check_scroll_thumbs(
    app: &App,
    areas: &LayoutAreas,
    col: u16,
    row: u16,
) -> Option<app::ScrollDrag> {
    let grab = |kind, rect: Rect, total: usize, scroll: usize| -> Option<app::ScrollDrag> {
        ui::bar_thumb_grab(rect, total, scroll, col, row).map(|grab| app::ScrollDrag {
            kind,
            grab,
            from: scroll,
            tr0: row.saturating_sub(rect.y).saturating_sub(1) as usize,
        })
    };
    if let Some(d) = grab(
        app::ScrollBar::Colors,
        areas.colors,
        ui::colors_total_rows(),
        app.colors_scroll,
    ) {
        return Some(d);
    }
    let cols = ui::palette_grid_cols(areas, app.palette_tab).max(1);
    let palette_rows = app.palette_visible().len().div_ceil(cols);
    if let Some(d) = grab(
        app::ScrollBar::Palette,
        areas.palette_grid,
        palette_rows,
        app.palette_scroll,
    ) {
        return Some(d);
    }
    if let Some(d) = grab(
        app::ScrollBar::Layers,
        areas.layer_rows,
        1 + app.doc.layers.len(),
        app.layers_scroll,
    ) {
        return Some(d);
    }
    grab(
        app::ScrollBar::Widgets,
        areas.widget_rows,
        app::widget_kinds().len(),
        app.widgets_scroll,
    )
}

/// Live thumb drag for a panel bar (dialog drags run through the modal gate
/// instead). Totals and geometry are recomputed per event so a resize or list
/// change mid-drag cannot strand the mapping; a vanished bar keeps the scroll.
fn apply_scroll_drag(app: &mut App, areas: &LayoutAreas, row: u16) {
    let Some(drag) = app.scroll_drag else { return };
    let cols = ui::palette_grid_cols(areas, app.palette_tab).max(1);
    let palette_rows = app.palette_visible().len().div_ceil(cols);
    let (total, rect) = match drag.kind {
        app::ScrollBar::Colors => (ui::colors_total_rows(), areas.colors),
        app::ScrollBar::Palette => (palette_rows, areas.palette_grid),
        app::ScrollBar::Layers => (1 + app.doc.layers.len(), areas.layer_rows),
        app::ScrollBar::Widgets => (app::widget_kinds().len(), areas.widget_rows),
        app::ScrollBar::Dialog => return,
    };
    // Signed track row below the ▲ (overshoot clamps inside the math).
    let tr = row as i32 - rect.y as i32 - 1;
    let Some(scroll) =
        ui::scrollbar_drag_scroll(total, rect.height as usize, tr, drag.grab)
    else {
        return;
    };
    match drag.kind {
        app::ScrollBar::Colors => app.colors_scroll = scroll,
        app::ScrollBar::Palette => app.palette_scroll = scroll,
        app::ScrollBar::Layers => app.layers_scroll = scroll,
        app::ScrollBar::Widgets => app.widgets_scroll = scroll,
        app::ScrollBar::Dialog => {}
    }
}

/// One mouse event, already mapped to screen cells.
#[derive(Clone, Copy)]
struct MouseInput {
    kind: MouseEventKind,
    col: u16,
    row: u16,
    mods: KeyModifiers,
}

fn handle_mouse(
    app: &mut App,
    areas: &LayoutAreas,
    term: Rect,
    theme: &theme::Theme,
    m: MouseInput,
) {
    let MouseInput { kind, col, row, mods } = m;
    if app.command.is_some() || app.options_open || app.help_open || !app.options.mouse_enabled {
        return;
    }
    if app.file_dialog.is_some() || app.unsaved.is_some() {
        handle_modal_mouse(app, term, kind, col, row);
        return;
    }
    let shift = mods.contains(KeyModifiers::SHIFT);
    // Built once per event: allocating the groups per swatch lookup is not.
    let groups = theme::color_groups(theme);
    match kind {
        MouseEventKind::Down(MouseButton::Left) => {
            handle_left_down(app, areas, theme, &groups, col, row, shift)
        }
        MouseEventKind::Drag(MouseButton::Left) => {
            if app.scroll_drag.is_some() {
                apply_scroll_drag(app, areas, row);
            } else if app.tool == Tool::Pan {
                app.update_pan(col, row);
            } else if let Some(pos) = ui::hit_canvas(areas, app, col, row) {
                app.update_stroke(pos.0, pos.1, shift);
            }
        }
        MouseEventKind::Up(MouseButton::Left) => {
            if app.scroll_drag.take().is_some() {
                return;
            }
            app.end_pan();
            // A right-button Box/Line gesture owns its own release.
            if !app.right_drawing {
                app.end_stroke();
            }
        }
        MouseEventKind::Down(MouseButton::Right) => {
            handle_right_down(app, areas, theme, &groups, col, row)
        }
        MouseEventKind::Drag(MouseButton::Right) => {
            if app.right_drawing {
                if let Some(pos) = ui::hit_canvas(areas, app, col, row) {
                    app.update_stroke(pos.0, pos.1, true);
                }
            }
        }
        MouseEventKind::Up(MouseButton::Right) => {
            if app.right_drawing {
                app.right_drawing = false;
                app.end_stroke();
            }
        }
        // Middle-drag pans anywhere, not just over the canvas.
        MouseEventKind::Down(MouseButton::Middle) => app.start_pan(col, row),
        MouseEventKind::Drag(MouseButton::Middle) => app.update_pan(col, row),
        MouseEventKind::Up(MouseButton::Middle) => app.end_pan(),
        MouseEventKind::ScrollDown => handle_wheel(app, areas, theme, col, row, 1, shift),
        MouseEventKind::ScrollUp => handle_wheel(app, areas, theme, col, row, -1, shift),
        MouseEventKind::Moved => {
            if let Some(pos) = ui::hit_canvas(areas, app, col, row) {
                if !stroke_active(app) {
                    app.cursor = pos;
                    app.clamp_cursor();
                }
            }
        }
        _ => {}
    }
}

/// Left press, in precedence order. Each panel handler reports whether it
/// owned the click, so the first hit wins and canvas comes last.
fn handle_left_down(
    app: &mut App,
    areas: &LayoutAreas,
    theme: &theme::Theme,
    groups: &[theme::ColorGroup],
    col: u16,
    row: u16,
    shift: bool,
) {
    if let Some(action) = ui::hit_menu(areas, col, row) {
        menu_action(app, action);
        return;
    }
    if let Some(drag) = check_scroll_thumbs(app, areas, col, row) {
        app.scroll_drag = Some(drag);
        return;
    }
    if handle_colors_click(app, areas, theme, groups, col, row) {
        return;
    }
    if handle_tools_click(app, areas, col, row) {
        return;
    }
    if handle_palette_left(app, areas, col, row) {
        return;
    }
    if handle_widgets_click(app, areas, col, row) {
        return;
    }
    if handle_layers_click(app, areas, col, row) {
        return;
    }
    if let Some(pos) = ui::hit_canvas(areas, app, col, row) {
        handle_canvas_click(app, pos, col, row, shift);
    }
}

fn handle_canvas_click(
    app: &mut App,
    pos: (i32, i32),
    col: u16,
    row: u16,
    shift: bool,
) {
    if app.tool == Tool::Pan {
        app.start_pan(col, row);
    } else if app.pending_widget.is_some() {
        // An armed widget stamp bypasses the active tool.
        app.start_stamp(pos.0, pos.1, shift);
    } else {
        handle_canvas_press(app, pos, shift);
    }
}

fn handle_colors_click(
    app: &mut App,
    areas: &LayoutAreas,
    theme: &theme::Theme,
    groups: &[theme::ColorGroup],
    col: u16,
    row: u16,
) -> bool {
    let total = ui::colors_total_rows();
    let visible = areas.colors.height as usize;
    match ui::hit_colors_bar(areas, app, col, row) {
        Some(ui::ColorBarHit::Up) => app.scroll_colors(-1, total, visible),
        Some(ui::ColorBarHit::Down) => app.scroll_colors(1, total, visible),
        Some(ui::ColorBarHit::Jump(tr)) => {
            app.colors_scroll = ui::colors_bar_target(total, visible, tr);
        }
        None => match ui::hit_colors(areas, app, col, row) {
            Some(row_idx) => handle_colors_left(app, groups, theme, row_idx),
            None => return false,
        },
    }
    true
}

fn handle_tools_click(app: &mut App, areas: &LayoutAreas, col: u16, row: u16) -> bool {
    let total = PickerRow::ROWS.len();
    let visible = areas.tools.height as usize;
    if let Some(bar) = ui::hit_tools_bar(areas, app.tools_scroll, col, row) {
        match bar {
            ui::ColorBarHit::Up => app.scroll_tools(-1, total, visible),
            ui::ColorBarHit::Down => app.scroll_tools(1, total, visible),
            ui::ColorBarHit::Jump(tr) => {
                app.tools_scroll = ui::colors_bar_target(total, visible, tr);
            }
        }
        return true;
    }
    if let Some(hit) = ui::hit_tool(areas, app.tools_scroll, col, row) {
        match hit {
            PickerRow::Tool(t) => app.set_tool(t),
            PickerRow::Toggle(tg) => app.toggle_option(tg),
            PickerRow::Sep => {}
        }
        return true;
    }
    false
}

fn handle_widgets_click(app: &mut App, areas: &LayoutAreas, col: u16, row: u16) -> bool {
    let kinds = app::widget_kinds();
    let n = kinds.len();
    let cw = ui::widgets_content_w(areas, n, app.widgets_scroll);
    let visible = areas.widget_rows.height as usize;
    if let Some(idx) = ui::hit_widgets(areas, n, cw, app.widgets_scroll, col, row) {
        if let Some(kind) = kinds.get(idx) {
            app.arm_widget(kind);
        }
        return true;
    }
    if let Some(bar) = ui::hit_widgets_bar(areas, n, app.widgets_scroll, col, row) {
        match bar {
            ui::ColorBarHit::Up => app.scroll_widgets(-1, n, visible),
            ui::ColorBarHit::Down => app.scroll_widgets(1, n, visible),
            ui::ColorBarHit::Jump(tr) => {
                app.widgets_scroll = ui::colors_bar_target(n, visible, tr);
            }
        }
        return true;
    }
    false
}

/// Layers panel: title-bar reorder arrows, then the scrollbar, then rows.
fn handle_layers_click(app: &mut App, areas: &LayoutAreas, col: u16, row: u16) -> bool {
    let n = app.doc.layers.len();
    if let Some(dir) = ui::hit_layer_reorder(areas, col, row) {
        app.move_active_layer(dir);
        return true;
    }
    let total = 1 + n;
    let visible = areas.layer_rows.height as usize;
    if let Some(bar) = ui::hit_layers_bar(areas, n, app.layers_scroll, col, row) {
        match bar {
            ui::ColorBarHit::Up => app.scroll_layers(-1, total, visible),
            ui::ColorBarHit::Down => app.scroll_layers(1, total, visible),
            ui::ColorBarHit::Jump(tr) => {
                app.layers_scroll = ui::colors_bar_target(total, visible, tr);
            }
        }
        return true;
    }
    let content_w = ui::layers_content_w(areas, n);
    if let Some(hit) = ui::hit_layers(areas, n, content_w, app.layers_scroll, col, row) {
        handle_layer_hit(app, hit);
        return true;
    }
    false
}

/// Double-click interval for layer rename (second press on the same body row
/// starts the inline editor).
const LAYER_DBLCLICK_MS: u128 = 500;

/// Layers-panel clicks: add row, eye toggle, body activate (double-click
/// renames unless the layer is the protected bottom one), red-x two-step
/// delete (active, unprotected rows only — elsewhere the click activates).
/// A pending rename commits first so clicking around never strands the editor.
fn handle_layer_hit(app: &mut App, hit: LayerHit) {
    if app.is_renaming_layer() {
        app.commit_layer_rename();
    }
    let dbl = matches!(app.last_layer_click, Some((prev, t)) if prev == hit && t.elapsed().as_millis() < LAYER_DBLCLICK_MS);
    app.last_layer_click = Some((hit, Instant::now()));
    match hit {
        LayerHit::Add => app.add_layer(),
        LayerHit::Eye(idx) => app.toggle_layer_visible(idx),
        LayerHit::Delete(idx)
            if idx == app.doc.active && !app.is_protected_layer(idx) =>
        {
            app.arm_or_delete_layer(idx);
        }
        LayerHit::Delete(idx) | LayerHit::Body(idx) => {
            if dbl && matches!(hit, LayerHit::Body(_)) && app.start_layer_rename(idx) {
                return;
            }
            app.set_active_layer(idx);
        }
    }
}

fn menu_action(app: &mut App, action: ui::MenuAction) {
    match action {
        ui::MenuAction::New => app.new_file_request(),
        ui::MenuAction::Save => app.menu_save(),
        ui::MenuAction::SaveAs => app.open_save_as_dialog(),
        ui::MenuAction::Load => app.open_load_dialog(),
        ui::MenuAction::Quit => app.request_quit(),
    }
}

/// Left-click in the Colors panel: headers hint, the empty row clears the fg
/// pot, entries set the fg pot.
fn handle_colors_left(
    app: &mut App,
    groups: &[theme::ColorGroup],
    theme: &theme::Theme,
    row_idx: usize,
) {
    match theme::color_rows(theme).get(row_idx) {
        Some(theme::ColorRow::Header(name)) => {
            app.set_status(format!(
                "{name}: left-click sets fg, right-click sets bg"
            ));
        }
        Some(theme::ColorRow::Transparent) => {
            app.set_fg_empty();
        }
        Some(theme::ColorRow::Entry { group, index }) => {
            if let Some(color) = color_at(groups, *group, *index) {
                app.set_fg(color);
            }
        }
        None => {}
    }
}

/// Left-clicks in the palette column: tabs, glyph-category stepper, search
/// field, scroll arrows, then the grid. True when the panel consumed the
/// click. Arrows are checked before the grid because they overwrite item
/// cells (the `debug_assert` below locks that order).
fn handle_palette_left(
    app: &mut App,
    areas: &LayoutAreas,
    col: u16,
    row: u16,
) -> bool {
    if let Some(tab) = ui::hit_palette_tab(areas, col, row) {
        app.set_palette_tab(tab);
        app.set_status(format!("palette: {}", app::PALETTE_TABS[tab]));
        return true;
    }
    if let Some(dir) = ui::hit_palette_groups(areas, col, row) {
        app.step_glyph_category(dir);
        return true;
    }
    if ui::hit_search_field(areas, col, row) {
        app.focus_search();
        return true;
    }
    if let Some(dir) = ui::hit_palette_scroll(areas, app, col, row) {
        // Scroll arrows page by nearly a full grid height.
        let gh = areas.palette_grid.height as usize;
        let page = gh.saturating_sub(1).max(1) as i32;
        let cols = ui::palette_grid_cols(areas, app.palette_tab);
        app.scroll_palette(dir * page, cols, gh);
        return true;
    }
    if let Some(idx) = ui::hit_palette_grid(areas, app, col, row) {
        debug_assert!(
            ui::hit_palette_scroll(areas, app, col, row).is_none(),
            "scroll arrows must be checked before the palette grid"
        );
        let items = app.palette_visible();
        if let Some(s) = items.get(idx) {
            app.pick_palette_char(s);
        }
        return true;
    }
    false
}

/// Right-clicks, per tool: the Colors panel sets the background pot; on the
/// canvas Pencil picks the character (pots untouched), Box/Line start a
/// shift-forced draw, Dropper picks the bg pot, and every other tool picks
/// fg+bg. No right-click ever switches tools.
fn handle_right_down(
    app: &mut App,
    areas: &LayoutAreas,
    theme: &theme::Theme,
    groups: &[theme::ColorGroup],
    col: u16,
    row: u16,
) {
    if let Some(row_idx) = ui::hit_colors(areas, app, col, row) {
        match theme::color_rows(theme).get(row_idx) {
            Some(theme::ColorRow::Transparent) => app.set_bg(None),
            Some(theme::ColorRow::Entry { group, index }) => {
                if let Some(color) = color_at(groups, *group, *index) {
                    app.set_bg(Some(color));
                }
            }
            Some(theme::ColorRow::Header(_)) | None => {}
        }
        return;
    }
    if let Some(pos) = ui::hit_canvas(areas, app, col, row) {
        match app.tool {
            Tool::Pencil => {
                app.pick_char_at(pos.0, pos.1);
            }
            Tool::Box | Tool::Line => {
                // Draw as if Shift were held: square boxes, axis-first lines.
                if app.is_renaming_layer() {
                    app.commit_layer_rename();
                }
                app.start_stroke(pos.0, pos.1, true);
                app.right_drawing = true;
            }
            Tool::Dropper => {
                app.pick_bg_at(pos.0, pos.1);
            }
            _ => {
                app.grab_at(pos.0, pos.1);
            }
        }
    } else if let Some(idx) = ui::hit_palette_grid(areas, app, col, row) {
        let items = app.palette_visible();
        if let Some(s) = items.get(idx) {
            app.set_status(format!(
                "pencil char '{s}': left-click the palette to load it"
            ));
        }
    }
}

/// Wheel: `dir` is +1 (down) or -1 (up). The palette grid and the panels
/// scroll; over the canvas the wheel pans (Shift+wheel is horizontal).
fn handle_wheel(
    app: &mut App,
    areas: &LayoutAreas,
    theme: &theme::Theme,
    col: u16,
    row: u16,
    dir: i32,
    shift: bool,
) {
    if ui::over_palette_grid(areas, col, row) {
        app.scroll_palette(
            dir,
            ui::palette_grid_cols(areas, app.palette_tab),
            areas.palette_grid.height as usize,
        );
    } else if ui::over_tools(areas, col, row) {
        app.scroll_tools(
            dir,
            PickerRow::ROWS.len(),
            areas.tools.height as usize,
        );
    } else if ui::over_layers(areas, col, row) {
        app.scroll_layers(
            dir,
            1 + app.doc.layers.len(),
            areas.layer_rows.height as usize,
        );
    } else if ui::over_widgets(areas, col, row) {
        app.scroll_widgets(
            dir,
            app::widget_kinds().len(),
            areas.widget_rows.height as usize,
        );
    } else if ui::over_colors(areas, col, row) {
        app.scroll_colors(
            dir,
            theme::color_rows(theme).len(),
            areas.colors.height as usize,
        );
    } else if ui::over_canvas(areas, col, row) {
        if shift {
            app.viewport.0 += 3 * dir;
        } else {
            app.viewport.1 += 3 * dir;
        }
    }
}

/// Modal mouse: the unsaved choice owns the screen while parked (its buttons
/// route first). Otherwise, in order: the bottom button row, the path row,
/// the list scrollbar, the Places sidebar, the file list.
fn handle_modal_mouse(
    app: &mut App,
    term: Rect,
    kind: MouseEventKind,
    col: u16,
    row: u16,
) {
    if app.unsaved.is_some() {
        let Some(u) = ui::unsaved_layout(term) else {
            return;
        };
        if kind == MouseEventKind::Down(MouseButton::Left) {
            match ui::hit_unsaved_button(&u, col, row) {
                Some(ui::UnsavedButton::Save) => app.unsaved_save(),
                Some(ui::UnsavedButton::Discard) => app.unsaved_discard(),
                Some(ui::UnsavedButton::Cancel) => app.unsaved_cancel(),
                None => {}
            }
        }
        return;
    }
    let Some(l) = ui::dialog_layout_for(app, term) else {
        return;
    };
    match kind {
        MouseEventKind::Down(MouseButton::Left) => {
            handle_dialog_left(app, &l, col, row);
        }
        // Wheel over the file list scrolls three rows a notch, clamped (no
        // wrap); anything outside the list is swallowed.
        MouseEventKind::ScrollUp | MouseEventKind::ScrollDown => {
            if ui::over_dialog_list(&l, col, row) {
                let dir = if kind == MouseEventKind::ScrollUp { -1 } else { 1 };
                app.dialog_move_selection_clamped(3 * dir);
            }
        }
        // The dialog list follows the selection, so its thumb drag moves the
        // highlight relatively (absolute mapping would jump on press).
        MouseEventKind::Drag(MouseButton::Left) => {
            let Some(drag) = app.scroll_drag else { return };
            let total = app.file_dialog.as_ref().map(|d| d.entries.len()).unwrap_or(0);
            if drag.kind != app::ScrollBar::Dialog {
                return;
            }
            if total == 0 {
                app.scroll_drag = None;
                return;
            }
            let track = (l.list.height as usize).saturating_sub(2).max(1) as i32;
            let tr = row as i32 - l.list.y as i32 - 1;
            let sel = (drag.from as i32 + (tr - drag.tr0 as i32) * (total as i32 - 1) / track)
                .clamp(0, total as i32 - 1);
            if let Some(dlg) = app.file_dialog.as_mut() {
                dlg.selected = Some(sel as usize);
            }
        }
        MouseEventKind::Up(MouseButton::Left) => app.scroll_drag = None,
        _ => {}
    }
}

fn handle_dialog_left(app: &mut App, l: &ui::DialogLayout, col: u16, row: u16) {
    if let Some(btn) = ui::hit_dialog_button(l, col, row) {
        match btn {
            ui::DialogButton::Cancel => app.dialog_cancel(),
            ui::DialogButton::Folder => app.dialog_make_folder(),
            ui::DialogButton::Save => app.dialog_confirm(),
        }
        return;
    }
    if ui::hit_dialog_path(l, col, row) {
        app.dialog_path_begin(None);
        return;
    }
    let Some(d) = app.file_dialog.as_ref() else {
        return;
    };
    let start = ui::dialog_list_start(d, l.list.height);
    let total = d.entries.len();
    let bar = ui::hit_dialog_bar(l, total, start, col, row);
    let thumb = if app.scroll_drag.is_none() {
        // Thumb press grabs for a drag; while the list fits there is no
        // thumb, so the press falls through to row-select.
        ui::bar_thumb_grab(l.list, total, start, col, row)
    } else {
        None
    };
    let side = ui::hit_dialog_sidebar(l, d, col, row);
    let list_hit = ui::hit_dialog_list(l, d, col, row);
    let selected = d.selected;

    if let Some(bar) = bar {
        match bar {
            ui::ColorBarHit::Up => app.dialog_move_selection(-1),
            ui::ColorBarHit::Down => app.dialog_move_selection(1),
            ui::ColorBarHit::Jump(tr) => {
                let idx = ui::dialog_bar_target(total, l.list.height as usize, tr);
                if let Some(d) = app.file_dialog.as_mut() {
                    d.selected = (idx < total).then_some(idx);
                }
            }
        }
        return;
    }
    if let Some(grab) = thumb {
        app.scroll_drag = Some(app::ScrollDrag {
            kind: app::ScrollBar::Dialog,
            grab,
            from: selected.unwrap_or(0),
            tr0: (row - l.list.y) as usize - 1,
        });
        return;
    }
    if let Some(side) = side {
        app.dialog_goto_sidebar(side);
        return;
    }
    let Some(idx) = list_hit else {
        return;
    };
    if selected != Some(idx) {
        if let Some(d) = app.file_dialog.as_mut() {
            d.selected = Some(idx);
        }
        return;
    }
    // Re-click: files confirm, folders descend. Save pickers adopt the
    // clicked name first because confirm reads the filename box.
    if dialog_selected_is_file(app) {
        if !dialog_is_open_mode(app) {
            dialog_adopt_clicked_name(app);
        }
        app.dialog_confirm();
    } else {
        app.dialog_enter();
    }
}

/// Rewrite the filename box from the highlighted file, but only when the box
/// is empty or already names it: a typed name is the visible target and wins.
fn dialog_adopt_clicked_name(app: &mut App) {
    let Some(d) = app.file_dialog.as_mut() else {
        return;
    };
    let Some(name) = d
        .selected
        .and_then(|s| d.entries.get(s))
        .map(|e| e.name.clone())
    else {
        return;
    };
    if d.filename.trim().is_empty() || d.filename == name {
        d.filename = name;
        d.filename_cursor_end();
    }
}

/// Terminal paste. Modal overlays own input: the dialog's editable fields
/// take the text, the rename editor takes printable chars, anything else that
/// captures keys swallows it. With no modal open the text stamps the canvas.
fn handle_paste(app: &mut App, s: &str) {
    let printable = || s.chars().filter(|c| !c.is_control());
    if app.file_dialog.is_some() && app.unsaved.is_none() {
        if app.dialog_path_editing() {
            for c in printable() {
                app.dialog_path_insert(c);
            }
        } else if dialog_is_open_mode(app) {
            // Open pickers have no filename box: paste starts the path field.
            let mut chars = printable();
            if let Some(first) = chars.next() {
                app.dialog_path_begin(Some(first));
                for c in chars {
                    app.dialog_path_insert(c);
                }
            }
        } else {
            for c in printable() {
                app.dialog_type(c);
            }
        }
        return;
    }
    if app.is_renaming_layer() {
        for c in printable() {
            app.rename_push(c);
        }
        return;
    }
    if app.unsaved.is_none() && app.command.is_none() && !app.options_open && !app.help_open {
        app.paste_plain_text(s);
    }
}

/// Whether a canvas gesture is in flight. `App` keeps `drawing` private, so
/// this infers it from the scratch layer or a live text session.
fn stroke_active(app: &App) -> bool {
    !app.scratch.is_empty() || app.is_text_session()
}

fn real_main() -> Result<(), Box<dyn std::error::Error>> {
    use std::io::IsTerminal as _;
    if !io::stdout().is_terminal() {
        return Err("needs a terminal to run (try `omaframe-export` for headless export)".into());
    }
    let arg_path = std::env::args().nth(1).map(PathBuf::from);
    let (doc, file_path) = open_or_create(arg_path);
    let mut app = App::new(doc, file_path);
    // Watcher first: it seeds the disk state, so a change between the seed
    // and the load below is still caught on the next check.
    let mut watch = theme::ThemeWatch::new();
    let mut theme = theme::load();

    terminal::enable_raw_mode()?;
    let mut stdout = io::stdout();
    // Ratatui draws its own cursor cell: hide the terminal cursor so it never
    // double-renders over the canvas cursor.
    execute!(stdout, EnterAlternateScreen, EnableMouseCapture, Hide)?;
    request_shift_mouse(&mut stdout);
    // Bracketed paste delivers terminal pastes as one `Event::Paste`.
    execute!(stdout, EnableBracketedPaste)?;
    let backend = CrosstermBackend::new(stdout);
    let mut terminal = Terminal::new(backend)?;

    let (mut tw, mut th) = terminal::size().unwrap_or((80, 24));
    // Follow the rail only when the active tool changes, and re-clamp the
    // viewport only when the cursor moves: wheel/pan scrolling must keep its
    // position instead of snapping back to a stationary cursor.
    let mut followed_tool = app.tool;
    let mut tracked_cursor = app.cursor;

    loop {
        // The live frame's own area drives the cursor clamp, before render,
        // so the same frame already shows the correct window.
        let mut cur = (tw, th);
        terminal.draw(|f| {
            let area = f.area();
            cur = (area.width, area.height);
            let areas =
                ui::compute_layout(area, app.doc.layers.len(), app.palette_tab);
            if app.tool != followed_tool {
                followed_tool = app.tool;
                ui::follow_active_tool(&mut app, areas.tools.height as usize);
            }
            if app.cursor != tracked_cursor {
                tracked_cursor = app.cursor;
                app.ensure_cursor_visible(
                    areas.canvas.width as i32,
                    areas.canvas.height as i32,
                );
            } else {
                app.visible = (areas.canvas.width as i32, areas.canvas.height as i32);
            }
            ui::render(f, &app, &theme);
        })?;
        (tw, th) = cur;
        if app.should_quit {
            break;
        }
        // Timed states (delete arm, copy flash) expire without input.
        app.expire_delete_arm();
        app.expire_copy_flash();
        // Poll (don't block) so the theme watcher gets a timeslice.
        if event::poll(std::time::Duration::from_millis(250))? {
            let ev = event::read()?;
            match ev {
                // Only Press/Repeat act: terminals that report Release after
                // the real key must not double-fire held arrows.
                Event::Key(k) if k.kind != KeyEventKind::Release => {
                    let _ = handle_key(&mut app, k.code, k.modifiers);
                }
                Event::Key(_) => {}
                Event::Paste(s) => handle_paste(&mut app, &s),
                Event::Mouse(m) => {
                    let term = term_area(tw, th);
                    let areas =
                        ui::compute_layout(term, app.doc.layers.len(), app.palette_tab);
                    handle_mouse(
                        &mut app,
                        &areas,
                        term,
                        &theme,
                        MouseInput {
                            kind: m.kind,
                            col: m.column,
                            row: m.row,
                            mods: m.modifiers,
                        },
                    );
                }
                Event::Resize(w, h) => {
                    tw = w;
                    th = h;
                }
                _ => {}
            }
        }
        // Live theme reload: re-tints chrome, ANSI slots and panel swatches;
        // frozen RGB cells are untouched by design.
        if let Some(path) = watch.check() {
            theme = theme::load();
            app.set_status(format!("theme: {}", theme::theme_name(&path)));
        }
    }

    restore_terminal();
    Ok(())
}

fn main() {
    install_panic_hook();
    if let Err(e) = real_main() {
        restore_terminal();
        eprintln!("omaframe: {e}");
        std::process::exit(1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn isolated_root(tag: &str) -> PathBuf {
        let root = std::env::temp_dir().join(format!(
            "omaframe-routing-{tag}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        root
    }

    fn mouse(kind: MouseEventKind, col: u16, row: u16) -> MouseInput {
        MouseInput {
            kind,
            col,
            row,
            mods: KeyModifiers::empty(),
        }
    }

    fn dirty_app(path: Option<PathBuf>) -> App {
        let mut app = App::new(Document::new("t", 80, 24), path);
        app.start_stroke(2, 2, false);
        app.end_stroke();
        app
    }

    #[test]
    fn unsaved_modal_owns_keys() {
        let root = isolated_root("unsaved-keys");
        let path = root.join("k.oframe");
        let mut app = dirty_app(Some(path.clone()));
        app.open_load_dialog();
        assert!(app.unsaved.is_some() && app.file_dialog.is_none());
        handle_key(&mut app, KeyCode::Char('x'), KeyModifiers::empty());
        assert!(app.unsaved.is_some(), "other keys are swallowed");
        handle_key(&mut app, KeyCode::Char('d'), KeyModifiers::empty());
        assert!(app.unsaved.is_none());
        assert!(app.file_dialog.is_some(), "parked Load opens");
        assert!(!path.exists(), "discard writes nothing");

        let mut app = dirty_app(Some(path.clone()));
        app.open_load_dialog();
        handle_key(&mut app, KeyCode::Esc, KeyModifiers::empty());
        assert!(app.unsaved.is_none() && app.file_dialog.is_none());
        assert!(app.dirty, "cancel keeps the work");

        let mut app = dirty_app(Some(path.clone()));
        app.request_quit();
        handle_key(&mut app, KeyCode::Enter, KeyModifiers::empty());
        assert!(app.should_quit, "Enter takes the safe default and saves");
        assert!(path.exists(), "Enter saved");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn unsaved_modal_owns_mouse() {
        let term = term_area(80, 24);
        let root = isolated_root("unsaved-mouse");
        let mut app = dirty_app(Some(root.join("m.oframe")));
        app.new_file_request();
        assert!(app.unsaved.is_some());
        let u = ui::unsaved_layout(term).expect("fits");
        let areas = ui::compute_layout(term, app.doc.layers.len(), app.palette_tab);
        let t = theme::defaults();
        handle_mouse(
            &mut app,
            &areas,
            term,
            &t,
            mouse(MouseEventKind::Down(MouseButton::Left), 0, 0),
        );
        assert!(app.unsaved.is_some(), "outside the buttons does nothing");
        handle_mouse(
            &mut app,
            &areas,
            term,
            &t,
            mouse(MouseEventKind::Down(MouseButton::Left), u.discard.x + 4, u.discard.y),
        );
        assert!(app.unsaved.is_none() && !app.dirty);
        assert_eq!(app.doc.cell(2, 2), None, "discard blanks the canvas");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn modal_dialog_owns_keys() {
        let root = isolated_root("dialog-keys");
        std::fs::create_dir_all(root.join("sub")).unwrap();

        // Open pickers ignore typing: the target is the highlighted entry.
        let mut app = App::new(Document::new("t", 80, 24), None);
        app.open_load_dialog();
        handle_key(&mut app, KeyCode::Char('x'), KeyModifiers::empty());
        assert_eq!(app.file_dialog.as_ref().unwrap().filename, "");

        // Save pickers type the filename; Enter confirms and creates the file.
        let mut app = App::new(Document::new("t", 80, 24), None);
        app.open_save_as_dialog();
        app.file_dialog.as_mut().unwrap().goto(root.clone());
        app.file_dialog.as_mut().unwrap().filename.clear();
        for c in "n.oframe".chars() {
            handle_key(&mut app, KeyCode::Char(c), KeyModifiers::empty());
        }
        assert_eq!(app.file_dialog.as_ref().unwrap().filename, "n.oframe");
        handle_key(&mut app, KeyCode::Enter, KeyModifiers::empty());
        assert!(app.file_dialog.is_none(), "Enter confirms");
        let path = app.file_path.clone().expect("bound");
        assert_eq!(path, root.join("n.oframe"));
        assert!(path.exists(), "file created");

        // Enter on a highlighted folder descends instead of confirming.
        let mut app = App::new(Document::new("t", 80, 24), None);
        app.open_save_as_dialog();
        app.file_dialog.as_mut().unwrap().goto(root.clone());
        let sub = app
            .file_dialog
            .as_ref()
            .unwrap()
            .entries
            .iter()
            .position(|e| e.name == "sub")
            .unwrap();
        app.file_dialog.as_mut().unwrap().selected = Some(sub);
        handle_key(&mut app, KeyCode::Enter, KeyModifiers::empty());
        assert!(app.file_dialog.is_some(), "dialog stays open");
        assert_eq!(app.file_dialog.as_ref().unwrap().cwd, root.join("sub"));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn command_palette_owns_keys() {
        let mut app = App::new(Document::new("t", 40, 20), None);
        assert!(handle_key(&mut app, KeyCode::Char('k'), KeyModifiers::CONTROL));
        assert!(app.command.is_some(), "Ctrl-K opens the palette");
        // While open, typing filters and a bare letter never reaches tools.
        let tool = app.tool;
        for ch in "toggle dark".chars() {
            handle_key(&mut app, KeyCode::Char(ch), KeyModifiers::empty());
        }
        assert_eq!(app.tool, tool, "overlay swallowed the letters");
        let before = app.preview_dark;
        handle_key(&mut app, KeyCode::Enter, KeyModifiers::empty());
        assert!(app.command.is_none(), "Enter closes");
        assert_ne!(app.preview_dark, before, "Enter ran the action");
    }

    #[test]
    fn alternate_scheme_owns_bare_keys() {
        let mut app = App::new(Document::new("t", 40, 20), None);
        app.options.key_scheme = keys::KeyScheme::Simple;
        app.set_tool(Tool::Pencil);
        let before = app.ch.clone();
        assert!(handle_key(&mut app, KeyCode::Char('p'), KeyModifiers::empty()));
        assert!(handle_key(&mut app, KeyCode::Char('z'), KeyModifiers::empty()));
        assert_eq!(app.ch, before, "an unmapped letter must not paint");
        // Ctrl chords still reach the native bindings.
        assert!(handle_key(&mut app, KeyCode::Char('k'), KeyModifiers::CONTROL));
        assert!(app.command.is_some(), "Ctrl-K works under a scheme");
    }

    #[test]
    fn layer_panel_rename_and_delete_own_keys() {
        let mut app = App::new(Document::new("t", 80, 24), None);
        let n = app.doc.layers.len();
        handle_layer_hit(&mut app, LayerHit::Add);
        assert_eq!(app.doc.layers.len(), n + 1);
        assert_eq!(app.doc.active, n, "add creates on top and activates");
        // Body click activates; an immediate second click renames.
        handle_layer_hit(&mut app, LayerHit::Body(1));
        handle_layer_hit(&mut app, LayerHit::Body(1));
        assert!(app.is_renaming_layer(), "double-click renames");
        handle_key(&mut app, KeyCode::Char('Z'), KeyModifiers::empty());
        handle_key(&mut app, KeyCode::Enter, KeyModifiers::empty());
        assert_eq!(app.doc.layers[1].name, "FramesZ");
        // Delete x arms, then deletes.
        let top = app.doc.layers.len() - 1;
        app.set_active_layer(top);
        handle_layer_hit(&mut app, LayerHit::Delete(top));
        assert_eq!(app.pending_delete_layer, Some(top));
        handle_layer_hit(&mut app, LayerHit::Delete(top));
        assert_eq!(app.doc.layers.len(), n);
    }

    #[test]
    fn clipboard_keys_copy_cut_paste() {
        use omaframe::model::{Cell, PaintColor, Rect as ModelRect};
        let mut doc = Document::new("t", 80, 24);
        doc.active_layer_mut()
            .set(2, 2, Cell::new("W", PaintColor::Ansi(6), None));
        let mut app = App::new(doc, None);
        app.history.set_selection(Some(ModelRect::new(2, 2, 1, 1)));
        let ctrl = KeyModifiers::CONTROL;
        handle_key(&mut app, KeyCode::Char('c'), ctrl);
        assert!(!app.clipboard.is_empty() && !app.should_quit);
        handle_key(&mut app, KeyCode::Char('x'), ctrl);
        assert_eq!(app.doc.cell(2, 2), None, "cut clears the selection");
        app.history.clear_selection();
        app.cursor = (9, 9);
        handle_key(&mut app, KeyCode::Char('v'), ctrl);
        assert_eq!(app.doc.cell(9, 9).unwrap().ch, "W");
        // Super chords route the same way, but never into the rename editor.
        assert!(app.start_layer_rename(1));
        handle_key(&mut app, KeyCode::Char('c'), KeyModifiers::SUPER);
        assert_eq!(
            app.renaming_layer.as_ref().map(|(_, b)| b.as_str()),
            Some("Frames"),
            "rename buffer untouched"
        );
    }

    #[test]
    fn canvas_mouse_stroke_round_trip() {
        let term = term_area(80, 24);
        let t = theme::defaults();
        let mut app = App::new(Document::new("t", 80, 24), None);
        let areas = ui::compute_layout(term, app.doc.layers.len(), app.palette_tab);
        let (x, y) = (areas.canvas.x + 3, areas.canvas.y + 4);
        assert_eq!(ui::hit_canvas(&areas, &app, x, y), Some((3, 4)));
        handle_mouse(&mut app, &areas, term, &t, mouse(MouseEventKind::Down(MouseButton::Left), x, y));
        handle_mouse(&mut app, &areas, term, &t, mouse(MouseEventKind::Drag(MouseButton::Left), x + 4, y));
        handle_mouse(&mut app, &areas, term, &t, mouse(MouseEventKind::Up(MouseButton::Left), x + 4, y));
        assert!(app.doc.cell(3, 4).is_some(), "press painted");
        assert!(app.doc.cell(7, 4).is_some(), "drag painted");
        // Hover maps the same way without drawing.
        handle_mouse(&mut app, &areas, term, &t, mouse(MouseEventKind::Moved, x + 1, y + 1));
        assert_eq!(app.cursor, (4, 5));
    }

    #[test]
    fn right_click_routes_per_tool() {
        let term = term_area(80, 24);
        let theme = theme::defaults();
        let mut app = App::new(Document::new("t", 80, 24), None);
        // Known cell (5,5): `X` fg 9, bg 2.
        app.set_tool(Tool::Pencil);
        app.set_fg(PaintColor::Ansi(9));
        app.set_bg(Some(PaintColor::Ansi(2)));
        app.ch = "X".to_string();
        app.start_stroke(5, 5, false);
        app.end_stroke();
        let areas = ui::compute_layout(term, app.doc.layers.len(), app.palette_tab);
        let (x, y) = (areas.canvas.x + 5, areas.canvas.y + 5);
        let right = |app: &mut App, col: u16, row: u16| {
            handle_mouse(app, &areas, term, &theme, mouse(MouseEventKind::Down(MouseButton::Right), col, row));
        };
        // Pencil: character only, pots kept.
        app.ch = "o".to_string();
        app.set_fg(PaintColor::Ansi(3));
        app.set_bg(None);
        right(&mut app, x, y);
        assert_eq!((app.ch.as_str(), &app.fg, &app.bg), ("X", &PaintColor::Ansi(3), &None));
        // Dropper: bg only.
        app.set_tool(Tool::Dropper);
        app.set_fg(PaintColor::Ansi(1));
        right(&mut app, x, y);
        assert_eq!((&app.fg, &app.bg), (&PaintColor::Ansi(1), &Some(PaintColor::Ansi(2))));
        // Text: fg+bg.
        app.set_tool(Tool::Text);
        app.set_fg(PaintColor::Ansi(5));
        app.set_bg(None);
        right(&mut app, x, y);
        assert_eq!((&app.fg, &app.bg), (&PaintColor::Ansi(9), &Some(PaintColor::Ansi(2))));
        assert!(!app.is_text_session());
        // Box: shift-forced square on press-drag-release.
        app.set_tool(Tool::Box);
        let (bx, by) = (areas.canvas.x + 10, areas.canvas.y + 10);
        right(&mut app, bx, by);
        assert!(app.right_drawing, "right gesture live");
        handle_mouse(&mut app, &areas, term, &theme, mouse(MouseEventKind::Drag(MouseButton::Right), bx + 3, by + 1));
        handle_mouse(&mut app, &areas, term, &theme, mouse(MouseEventKind::Up(MouseButton::Right), bx + 3, by + 1));
        assert!(!app.right_drawing, "released");
        assert_eq!(app.doc.cell(10, 10).unwrap().ch, "┌");
        assert_eq!(app.doc.cell(13, 10).unwrap().ch, "┐", "square, not 4x2");
    }

    #[test]
    fn menu_click_routes_and_clips() {
        let mut app = App::new(Document::new("t", 80, 24), None);
        let areas = ui::compute_layout(Rect::new(0, 0, 80, 24), 3, 3);
        let q = areas.menu_quit;
        assert_eq!(q.width, 4, "full Quit label: {q:?}");
        assert_eq!(ui::hit_menu(&areas, q.x + 1, q.y), Some(ui::MenuAction::Quit));
        menu_action(&mut app, ui::MenuAction::Quit);
        assert!(app.should_quit, "Quit button quits a clean doc");
        // Narrow bars clip the tail away entirely; New stays reachable.
        let narrow = ui::compute_layout(Rect::new(0, 0, 60, 24), 3, 3);
        assert_eq!(narrow.menu_quit.width, 0);
        assert_eq!(
            ui::hit_menu(&narrow, narrow.menu_new.x, narrow.menu_new.y),
            Some(ui::MenuAction::New)
        );
    }
}
