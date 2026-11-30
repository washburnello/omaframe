//! Modal routing: the unsaved-work choice owns every key and click, then the
//! file dialog's fields, buttons, places sidebar and list.

use crossterm::event::{KeyCode, KeyModifiers, MouseButton, MouseEventKind};
use ratatui::layout::Rect;

use crate::app::{App, DialogMode, DirEntry, ScrollBar, ScrollDrag};
use crate::ui;

/// True when the open dialog is an Open picker (vs a save picker).
pub(super) fn dialog_is_open_mode(app: &App) -> bool {
    app.file_dialog
        .as_ref()
        .is_some_and(|d| d.mode == DialogMode::Open)
}

fn dialog_selected_entry(app: &App) -> Option<&DirEntry> {
    let d = app.file_dialog.as_ref()?;
    d.entries.get(d.selected?)
}

fn dialog_selected_is_file(app: &App) -> bool {
    dialog_selected_entry(app).is_some_and(|e| !e.is_dir)
}

fn dialog_selected_is_dir(app: &App) -> bool {
    dialog_selected_entry(app).is_some_and(|e| e.is_dir)
}

/// Unsaved-work choice: owns every key. `S` saves, `D` discards, `C`/Esc
/// cancel, Enter takes the safe default (Save); anything else is swallowed.
fn handle_unsaved_key(app: &mut App, code: KeyCode, mods: KeyModifiers) {
    if mods.intersects(KeyModifiers::CONTROL | KeyModifiers::ALT | KeyModifiers::SUPER) {
        // Ctrl-C / Ctrl-Q cancel; no chord may reach the canvas behind.
        if mods.contains(KeyModifiers::CONTROL) {
            if let KeyCode::Char(c) = code {
                if c.eq_ignore_ascii_case(&'q') || c.eq_ignore_ascii_case(&'c') {
                    app.unsaved_cancel();
                }
            }
        }
        return;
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
}

/// Modal file dialog: owns every key. Typing only feeds the Save filename box
/// — Open pickers ignore it (their target is the highlighted entry).
pub(super) fn handle_dialog_key(app: &mut App, code: KeyCode, mods: KeyModifiers) {
    if app.unsaved.is_some() {
        handle_unsaved_key(app, code, mods);
        return;
    }
    if app.file_dialog.is_none() {
        return;
    }
    let ctrl = mods.contains(KeyModifiers::CONTROL);
    let alt = mods.contains(KeyModifiers::ALT);

    if alt && code == KeyCode::Up {
        app.dialog_up();
        return;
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
        return;
    }
    if app.dialog_path_editing() {
        handle_dialog_path_key(app, code, alt);
        return;
    }
    handle_dialog_list_key(app, code, alt);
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

/// Modal mouse: the unsaved choice owns the screen while parked (its buttons
/// route first). Otherwise, in order: the bottom button row, the path row,
/// the list scrollbar, the Places sidebar, the file list.
pub(super) fn handle_modal_mouse(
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
            if drag.kind != ScrollBar::Dialog {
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
            ui::BarHit::Up => app.dialog_move_selection(-1),
            ui::BarHit::Down => app.dialog_move_selection(1),
            ui::BarHit::Jump(tr) => {
                let idx = ui::bar_track_target(total, l.list.height as usize, tr);
                if let Some(d) = app.file_dialog.as_mut() {
                    d.selected = (idx < total).then_some(idx);
                }
            }
        }
        return;
    }
    if let Some(grab) = thumb {
        app.scroll_drag = Some(ScrollDrag {
            kind: ScrollBar::Dialog,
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
