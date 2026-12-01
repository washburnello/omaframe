//! Modal routing: the unsaved-work choice owns every key and click, then the
//! picker's single path field, buttons, places and list.

use crossterm::event::{KeyCode, KeyModifiers, MouseButton, MouseEventKind};
use ratatui::layout::Rect;

use crate::app::{App, DialogMode, ScrollBar, ScrollDrag};
use crate::ui;

/// True when the open dialog is an Open picker (vs a save picker).
pub(super) fn dialog_is_open_mode(app: &App) -> bool {
    app.file_dialog
        .as_ref()
        .is_some_and(|d| d.mode == DialogMode::Open)
}

/// Unsaved-work choice: no field, so only Esc cancels; the buttons are
/// clicked.
fn handle_unsaved_key(app: &mut App, code: KeyCode) {
    if code == KeyCode::Esc {
        app.unsaved_cancel();
    }
}

/// File-row inline field: ordinary field editing. Enter commits (Save As,
/// folder, or the on-disk rename), Esc cancels.
pub(super) fn handle_title_key(app: &mut App, code: KeyCode, mods: KeyModifiers) {
    if mods.intersects(KeyModifiers::CONTROL | KeyModifiers::ALT | KeyModifiers::SUPER) {
        return;
    }
    match code {
        KeyCode::Esc => app.title_cancel(),
        KeyCode::Enter => {
            app.title_commit();
        }
        KeyCode::Backspace => app.title_pop(),
        KeyCode::Delete => app.title_delete(),
        KeyCode::Left => app.title_move_cursor(-1),
        KeyCode::Right => app.title_move_cursor(1),
        KeyCode::Char(c) => app.title_insert(c),
        _ => {}
    }
}

/// Modal keys only reach the focused field. With nothing focused, Esc closes
/// the picker (mouse-only app, no keyboard actions).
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
    if !app.dialog_path_editing() {
        if code == KeyCode::Esc {
            app.dialog_cancel();
        }
        return;
    }
    match code {
        KeyCode::Esc => {
            // The new-folder row cancels on its own; otherwise Esc closes the
            // whole picker (the path is dialog state, not a scratch edit).
            if app
                .file_dialog
                .as_ref()
                .is_some_and(|d| d.new_folder.is_some())
            {
                app.dialog_new_folder_cancel();
            } else {
                app.dialog_cancel();
            }
        }
        KeyCode::Enter => app.dialog_path_enter(),
        KeyCode::Backspace => app.dialog_backspace(),
        KeyCode::Delete => app.dialog_delete(),
        KeyCode::Left => app.dialog_cursor_move(-1),
        KeyCode::Right => app.dialog_cursor_move(1),
        KeyCode::Char(c) => app.dialog_path_insert(c),
        _ => {}
    }
}

/// Modal mouse: the unsaved choice owns the screen while parked (its buttons
/// route first). Otherwise, in order: the bottom button row, the path row,
/// then the new-folder row, the list scrollbar, Places and the entries list.
pub(super) fn handle_modal_mouse(
    app: &mut App,
    term: Rect,
    kind: MouseEventKind,
    col: u16,
    row: u16,
) {
    if app.unsaved.is_some() {
        let Some(u) = ui::unsaved_layout(term, app.dirty) else {
            return;
        };
        if kind == MouseEventKind::Down(MouseButton::Left) {
            match ui::hit_unsaved_button(&u, col, row) {
                Some(ui::UnsavedButton::Save) => app.unsaved_primary(),
                Some(ui::UnsavedButton::Discard) => app.unsaved_secondary(),
                Some(ui::UnsavedButton::Cancel) => app.unsaved_cancel(),
                // Click outside the buttons cancels the choice.
                None => app.unsaved_cancel(),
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
        // Wheel over the entries scrolls three rows a notch, clamped (no
        // wrap); anything outside the list is swallowed.
        MouseEventKind::ScrollUp | MouseEventKind::ScrollDown => {
            let over = app
                .file_dialog
                .as_ref()
                .is_some_and(|d| ui::over_dialog_list(&l, d, col, row));
            if over {
                let dir = if kind == MouseEventKind::ScrollUp { -1 } else { 1 };
                app.dialog_move_selection_clamped(3 * dir);
            }
        }
        // The entries follow the selection, so a thumb drag moves the
        // highlight relatively (absolute mapping would jump on press).
        MouseEventKind::Drag(MouseButton::Left) => {
            let Some(drag) = app.scroll_drag else { return };
            if drag.kind != ScrollBar::Dialog {
                return;
            }
            let Some(dlg) = app.file_dialog.as_ref() else {
                return;
            };
            let entries = ui::dialog_entries_rect(&l, dlg);
            let total = dlg.entries.len();
            if total == 0 {
                app.scroll_drag = None;
                return;
            }
            let track = (entries.height as usize).saturating_sub(2).max(1) as i32;
            let tr = row as i32 - entries.y as i32 - 1;
            let sel = (drag.from as i32 + (tr - drag.tr0 as i32) * (total as i32 - 1) / track)
                .clamp(0, total as i32 - 1);
            if let Some(d) = app.file_dialog.as_mut() {
                d.selected = Some(sel as usize);
            }
        }
        MouseEventKind::Up(MouseButton::Left) => app.scroll_drag = None,
        _ => {}
    }
}

fn handle_dialog_left(app: &mut App, l: &ui::DialogLayout, col: u16, row: u16) {
    let Some(mode) = app.file_dialog.as_ref().map(|d| d.mode) else {
        return;
    };
    if let Some(btn) = ui::hit_dialog_button(l, mode, col, row) {
        match btn {
            ui::DialogButton::Cancel => app.dialog_cancel(),
            ui::DialogButton::Folder => app.dialog_begin_new_folder(),
            ui::DialogButton::Save => app.dialog_confirm(),
        }
        return;
    }
    if ui::hit_dialog_path(l, col, row) {
        // Caret where clicked: the field starts two cells in, and the dim
        // implied extension sits after the typed text.
        let at = {
            let Some(dlg) = app.file_dialog.as_ref() else {
                return;
            };
            let budget = l.outer.width.saturating_sub(4) as usize;
            let ext_w = dlg.implied_extension().map_or(0, |e| e.len() + 1);
            let off = col.saturating_sub(l.path_row.x + 2) as usize;
            dlg.caret_at(budget.saturating_sub(ext_w), off)
        };
        app.dialog_new_folder_cancel();
        app.dialog_focus(Some(at));
        return;
    }
    // Any other click drops the field's focus first, so typing never lands in
    // a field the user is not looking at.
    app.dialog_blur();
    let frow = app
        .file_dialog
        .as_ref()
        .and_then(|d| ui::dialog_folder_row_rect(l, d));
    if let Some(frow) = frow {
        if row == frow.y && col >= frow.x && col < frow.x + frow.width {
            return;
        }
    }
    // Clicking anywhere away from the naming row cancels it.
    app.dialog_new_folder_cancel();
    let Some(dlg) = app.file_dialog.as_ref() else {
        return;
    };
    let entries = ui::dialog_entries_rect(l, dlg);
    let total = dlg.entries.len();
    let start = ui::dialog_list_start(dlg, entries.height);
    let thumb = if app.scroll_drag.is_none() {
        ui::bar_thumb_grab(entries, total, start, col, row)
    } else {
        None
    };
    if let Some(bar) = ui::hit_dialog_bar(l, dlg, col, row) {
        match bar {
            ui::BarHit::Up => app.dialog_move_selection(-1),
            ui::BarHit::Down => app.dialog_move_selection(1),
            ui::BarHit::Jump(tr) => {
                let idx = ui::bar_track_target(total, entries.height as usize, tr);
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
            from: dlg.selected.unwrap_or(0),
            tr0: (row - entries.y) as usize - 1,
        });
        return;
    }
    if let Some(side) = ui::hit_dialog_sidebar(l, dlg, col, row) {
        let place = dlg.sidebar.get(side).cloned();
        app.dialog_goto_sidebar(side);
        // Places navigate on one click; a Recent file needs a real
        // double-click to open (keys high above the entry range).
        if let Some(place) = place {
            if place.path.is_some() && !place.is_dir && app.dialog_row_press(10_000 + side) {
                app.dialog_confirm();
            }
        }
        return;
    }
    let Some(idx) = ui::hit_dialog_list(l, dlg, col, row) else {
        return;
    };
    // Single click selects and adopts the path; only a real double-click
    // (≤ 500 ms, same row) opens the folder or confirms the file.
    let double = app.dialog_row_press(idx);
    app.dialog_click_row(idx);
    if !double {
        return;
    }
    let is_dir = app
        .file_dialog
        .as_ref()
        .and_then(|d| d.selected.and_then(|s| d.entries.get(s)))
        .is_some_and(|e| e.is_dir);
    if is_dir {
        if let Some(d) = app.file_dialog.as_mut() {
            d.enter_selected();
        }
    } else {
        app.dialog_confirm();
    }
}
