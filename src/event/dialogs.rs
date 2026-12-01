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

/// Unsaved-work choice: no field, so only Esc cancels; the buttons are
/// clicked.
fn handle_unsaved_key(app: &mut App, code: KeyCode) {
    if code == KeyCode::Esc {
        app.unsaved_cancel();
    }
}

/// Modal file dialog: only its editable fields take keys. Save pickers keep
/// their filename box focused; Open pickers edit the path row after a click.
pub(super) fn handle_dialog_key(app: &mut App, code: KeyCode, mods: KeyModifiers) {
    if app.unsaved.is_some() {
        handle_unsaved_key(app, code);
        return;
    }
    if app.file_dialog.is_none() {
        return;
    }
    if mods.intersects(KeyModifiers::CONTROL | KeyModifiers::ALT | KeyModifiers::SUPER) {
        return;
    }
    if app.dialog_path_editing() {
        handle_dialog_path_key(app, code);
        return;
    }
    if !dialog_is_open_mode(app) {
        handle_dialog_filename_key(app, code);
    } else if code == KeyCode::Esc {
        app.dialog_cancel();
    }
}

/// The editable path field owns the keyboard while focused.
fn handle_dialog_path_key(app: &mut App, code: KeyCode) {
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
        KeyCode::Char(c) => app.dialog_path_insert(c),
        _ => {}
    }
}

/// Save-picker filename box: ordinary field editing plus Enter to confirm.
fn handle_dialog_filename_key(app: &mut App, code: KeyCode) {
    match code {
        KeyCode::Esc => app.dialog_cancel(),
        KeyCode::Enter => app.dialog_confirm(),
        KeyCode::Backspace => app.dialog_backspace(),
        KeyCode::Delete => app.dialog_delete_char(),
        KeyCode::Left => app.dialog_cursor_move(-1),
        KeyCode::Right => app.dialog_cursor_move(1),
        KeyCode::Char(c) => app.dialog_type(c),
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
