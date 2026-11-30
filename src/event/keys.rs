//! Keyboard routing: modal and overlay precedence, then the one key map,
//! the inline rename editor and the native chord bindings.

use crossterm::event::{KeyCode, KeyModifiers};

use omaframe::clipboard;

use crate::app::{App, Tool};
use crate::keys;

use super::dialogs::handle_dialog_key;

/// Command palette: type to filter, Up/Down (or Ctrl-P/Ctrl-N) move, Enter
/// runs, Esc closes.
fn handle_command_key(app: &mut App, code: KeyCode, mods: KeyModifiers) {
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
}

/// Options panel: Up/Down pick a row, Left/Right/Enter/Space cycle it, Esc
/// (or Ctrl-,/Ctrl-Q) closes. Changes persist immediately.
fn handle_options_key(app: &mut App, code: KeyCode, mods: KeyModifiers) {
    if mods.contains(KeyModifiers::CONTROL) {
        if matches!(code, KeyCode::Char(',') | KeyCode::Char('q') | KeyCode::Char('Q')) {
            app.options_close();
        }
        return;
    }
    match code {
        KeyCode::Esc => app.options_close(),
        KeyCode::Up | KeyCode::BackTab | KeyCode::Char('k' | 'K') => app.options_move(-1),
        KeyCode::Down | KeyCode::Tab | KeyCode::Char('j' | 'J') => app.options_move(1),
        KeyCode::Left => app.options_cycle(-1),
        KeyCode::Right | KeyCode::Enter | KeyCode::Char(' ') => app.options_cycle(1),
        _ => {}
    }
}

/// Cheat sheet: F3/Esc close it; everything else is swallowed.
fn handle_help_key(app: &mut App, code: KeyCode) {
    if matches!(
        code,
        KeyCode::Esc | KeyCode::F(3) | KeyCode::Enter | KeyCode::Char('q')
    ) {
        app.help_close();
    }
}

/// Widgets-panel search: type to filter, Backspace pops, Esc clears and
/// leaves, Enter leaves. Modifier chords fall through to their bindings.
fn handle_widgets_search_key(app: &mut App, code: KeyCode, mods: KeyModifiers) -> bool {
    if mods.intersects(KeyModifiers::CONTROL | KeyModifiers::ALT | KeyModifiers::SUPER) {
        return false;
    }
    match code {
        KeyCode::Esc => app.clear_widgets_search(),
        KeyCode::Enter => app.unfocus_widgets_search(),
        KeyCode::Backspace => app.pop_widgets_search(),
        KeyCode::Char(c) => app.push_widgets_search(c),
        _ => {}
    }
    true
}

/// Inspector keys while it owns focus: Esc cancels/leaves, Enter commits or
/// activates, Tab moves columns/rows, Alt+Up/Down reorders a list item.
fn handle_inspector_key(app: &mut App, code: KeyCode, mods: KeyModifiers) -> bool {
    if mods.intersects(KeyModifiers::CONTROL | KeyModifiers::SUPER) {
        return false;
    }
    let alt = mods.contains(KeyModifiers::ALT);
    let editing = app.inspector_edit().is_some();
    match code {
        KeyCode::Esc => app.cancel_inspector_edit(),
        KeyCode::Enter => {
            if editing {
                app.commit_inspector_edit();
            } else {
                app.inspector_activate();
            }
        }
        KeyCode::Tab => app.inspector_tab(),
        KeyCode::BackTab => app.inspector_move_focus(-1),
        KeyCode::Up if alt => app.inspector_reorder(-1),
        KeyCode::Down if alt => app.inspector_reorder(1),
        KeyCode::Up => app.inspector_move_focus(-1),
        KeyCode::Down => app.inspector_move_focus(1),
        KeyCode::Left if editing => app.inspector_cursor(-1),
        KeyCode::Right if editing => app.inspector_cursor(1),
        KeyCode::Backspace if editing => app.inspector_pop_char(),
        KeyCode::Char(c) if !alt && editing => app.inspector_push_char(c),
        _ => return false,
    }
    true
}

/// Widget browser: arrows move in the focused pane, Tab switches columns,
/// Enter arms the widget, d/r/x act on the selected style, Esc closes.
fn handle_browser_key(app: &mut App, code: KeyCode, mods: KeyModifiers) {
    if mods.contains(KeyModifiers::CONTROL) {
        if matches!(code, KeyCode::Char('q' | 'Q')) {
            app.close_widget_browser();
        }
        return;
    }
    match code {
        KeyCode::Esc => app.close_widget_browser(),
        KeyCode::Tab => app.browser_switch_focus(1),
        KeyCode::BackTab => app.browser_switch_focus(-1),
        KeyCode::Up => app.browser_move(0, -1),
        KeyCode::Down => app.browser_move(0, 1),
        KeyCode::Left => app.browser_move(-1, 0),
        KeyCode::Right => app.browser_move(1, 0),
        KeyCode::PageUp => app.browser_wheel(-1),
        KeyCode::PageDown => app.browser_wheel(1),
        KeyCode::Enter => app.browser_activate(),
        KeyCode::Char('n' | 'N') => app.browser_new_widget(),
        KeyCode::Char('d' | 'D') => app.browser_duplicate(),
        KeyCode::Char('r' | 'R') => app.browser_rename(),
        KeyCode::Char('x' | 'X') => app.browser_delete_widget(),
        KeyCode::Char('e' | 'E') => app.browser_edit(),
        _ => {}
    }
}

/// Inline style duplicate/rename editor: type a name, Enter commits, Esc
/// cancels. Modifier chords fall through to their normal bindings.
fn handle_style_edit_key(app: &mut App, code: KeyCode, mods: KeyModifiers) -> bool {
    if mods.intersects(KeyModifiers::CONTROL | KeyModifiers::ALT | KeyModifiers::SUPER) {
        return false;
    }
    match code {
        KeyCode::Esc => app.cancel_style_edit(),
        KeyCode::Enter => {
            app.commit_style_edit();
        }
        KeyCode::Backspace => app.style_edit_pop(),
        KeyCode::Char(c) => app.style_edit_push(c),
        _ => {}
    }
    true
}

/// Widget-builder inline editor (name, category, slot name, save-as):
/// plain keys feed the buffer, Enter commits, Esc cancels.
fn handle_builder_edit_key(app: &mut App, code: KeyCode, mods: KeyModifiers) -> bool {
    if mods.intersects(KeyModifiers::CONTROL | KeyModifiers::ALT | KeyModifiers::SUPER) {
        return false;
    }
    match code {
        KeyCode::Esc => app.builder_edit_cancel(),
        KeyCode::Enter => {
            app.builder_edit_commit();
        }
        KeyCode::Backspace => app.builder_edit_pop(),
        KeyCode::Char(c) => app.builder_edit_push(c),
        _ => {}
    }
    true
}

/// Builder commands on bare keys (never while a Text session owns typing).
fn handle_builder_key(app: &mut App, code: KeyCode, mods: KeyModifiers) -> bool {
    if mods.intersects(KeyModifiers::CONTROL | KeyModifiers::ALT | KeyModifiers::SUPER) {
        return false;
    }
    match code {
        KeyCode::Char('r') => app.toggle_repeat_row(),
        KeyCode::Char('v') => app.toggle_repeat_col(),
        KeyCode::Char('n') => app.add_text_slot_request(),
        _ => return false,
    }
    true
}

pub(crate) fn handle_key(app: &mut App, code: KeyCode, mods: KeyModifiers) {
    if app.file_dialog.is_some() || app.unsaved.is_some() {
        handle_dialog_key(app, code, mods);
        return;
    }
    if app.browser.is_some() {
        handle_browser_key(app, code, mods);
        return;
    }
    if app.command.is_some() {
        handle_command_key(app, code, mods);
        return;
    }
    if app.options_open {
        handle_options_key(app, code, mods);
        return;
    }
    if app.help_open {
        handle_help_key(app, code);
        return;
    }
    if app.style_edit_active() && handle_style_edit_key(app, code, mods) {
        return;
    }
    if app.builder_edit_active() && handle_builder_edit_key(app, code, mods) {
        return;
    }
    app.sync_inspector();
    if app.widgets_search_focused && handle_widgets_search_key(app, code, mods) {
        return;
    }
    if app.inspector_owns_keys() && handle_inspector_key(app, code, mods) {
        return;
    }
    if app.builder.is_some()
        && !(app.tool == Tool::Text && app.is_text_session())
        && handle_builder_key(app, code, mods)
    {
        return;
    }
    // The one key map resolves bare keys before native pencil/text handling.
    // Search, tool hints and a live rename editor own their keys, so the map
    // stays out of those.
    if keys::active(app)
        && !app.search_focused
        && !app.is_renaming_layer()
        && handle_key_map(app, code, mods)
    {
        return;
    }
    if app.is_renaming_layer() && handle_rename_key(app, code, mods) {
        return;
    }
    if mods.contains(KeyModifiers::CONTROL) {
        handle_ctrl_key(app, code, mods);
        return;
    }
    if mods.contains(KeyModifiers::SUPER) {
        handle_super_key(app, code);
        return;
    }
    if mods.contains(KeyModifiers::ALT) {
        handle_alt_key(app, code);
        return;
    }
    handle_bare_key(app, code, mods);
}

fn handle_key_map(app: &mut App, code: KeyCode, mods: KeyModifiers) -> bool {
    let handled = if let Some(action) = keys::resolve(code, mods) {
        keys::apply(app, action);
        true
    } else {
        // Bare letters belong to the key map: an unmapped one is consumed
        // rather than leaking into the text/pencil handlers. Modifier chords
        // and named keys fall through to the native bindings.
        !mods.intersects(KeyModifiers::CONTROL | KeyModifiers::ALT | KeyModifiers::SUPER)
            && matches!(code, KeyCode::Char(_))
    };
    if handled && app.tools_focused {
        app.unfocus_tools();
    }
    handled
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

fn handle_ctrl_key(app: &mut App, code: KeyCode, mods: KeyModifiers) {
    let shift = mods.contains(KeyModifiers::SHIFT);
    // Undo/redo discards a live edit; every other chord settles it first so
    // saves, exports and selection changes see the committed value.
    if matches!(code, KeyCode::Char('z' | 'Z' | 'y' | 'Y')) {
        app.cancel_inspector_edit();
    } else {
        app.commit_inspector_edit();
    }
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
            if !app.sel.is_empty() {
                app.cut_selection();
            }
        }
        KeyCode::Char('v' | 'V') => app.paste_clipboard(),
        KeyCode::Char('p' | 'P') => app.toggle_preview(),
        KeyCode::Char('f' | 'F') => app.cycle_fg(),
        KeyCode::Char('w' | 'W') => app.focus_widgets_search(),
        KeyCode::Char('b' | 'B') => app.cycle_bg(),
        KeyCode::Char('e' | 'E') => export_clipboard(app),
        KeyCode::Char('h' | 'H') => {
            let idx = app.doc.active();
            app.toggle_layer_visible(idx);
        }
        KeyCode::Char('t' | 'T') => {
            app.focus_tools();
            app.set_status("tools: p e b l f i t s c h · Esc closes");
        }
        _ => {}
    }
}

fn handle_super_key(app: &mut App, code: KeyCode) {
    let KeyCode::Char(c) = code else {
        return;
    };
    match c.to_ascii_lowercase() {
        'c' => app.copy_to_clipboard(),
        'x' => app.cut_selection(),
        'v' => app.paste_clipboard(),
        _ => {}
    }
}

fn handle_alt_key(app: &mut App, code: KeyCode) {
    let KeyCode::Char(c) = code else {
        return;
    };
    match c.to_ascii_lowercase() {
        'f' => app.cycle_fg(),
        'c' => app.cycle_bg(),
        _ => {}
    }
}

fn handle_bare_key(app: &mut App, code: KeyCode, mods: KeyModifiers) {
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
        }
        // Function keys are delivered reliably everywhere, so they back up
        // Ctrl-K / Ctrl-, (which some terminals cannot encode).
        KeyCode::F(1) => app.open_command_palette(),
        KeyCode::F(2) => app.open_options(),
        KeyCode::F(3) => app.toggle_help(),
        KeyCode::Enter => {
            if app.search_focused {
                app.unfocus_search();
                return;
            }
            if app.tool == Tool::Text && app.is_text_session() {
                if shift {
                    app.text_newline();
                } else {
                    app.commit_text();
                }
                return;
            }
            // Keyboard primary click for every other tool.
            app.key_draw(false);
        }
        KeyCode::Tab => app.cycle_layer(1),
        KeyCode::BackTab => app.cycle_layer(-1),
        KeyCode::Left => arrow_key(app, -1, 0),
        KeyCode::Right => arrow_key(app, 1, 0),
        KeyCode::Up => arrow_key(app, 0, -1),
        KeyCode::Down => arrow_key(app, 0, 1),
        KeyCode::Delete => edit_key(app, true),
        KeyCode::Backspace => edit_key(app, false),
        KeyCode::PageUp => app.cycle_palette_tab(-1),
        KeyCode::PageDown => app.cycle_palette_tab(1),
        KeyCode::Char(c) => handle_char_key(app, c),
        _ => {}
    }
}

fn arrow_key(app: &mut App, dx: i32, dy: i32) {
    app.key_move(dx, dy);
}

/// Delete/Backspace: search pops, a live Text session edits its line,
/// everything else deletes at the cursor.
fn edit_key(app: &mut App, forward: bool) {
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
}

/// Single-char keys outside the key map: focused search captures everything,
/// Text types. Every other bare letter is resolved (or consumed) upstream.
fn handle_char_key(app: &mut App, c: char) {
    if app.search_focused {
        app.push_search(c);
        return;
    }
    if app.tool == Tool::Text {
        app.type_char(c);
    }
}

fn export_clipboard(app: &mut App) {
    let txt = match app.sel.bbox() {
        Some(r) => omaframe::model::export_selection(&app.doc, &r),
        None => omaframe::model::export_txt(&app.doc),
    };
    match clipboard::copy_text(&txt) {
        Ok(method) => app.set_status(format!("exported ({method})")),
        Err(e) => app.set_error(e),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use omaframe::model::Document;

    use crate::event::test_support::{dirty_app, isolated_root};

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
        handle_key(&mut app, KeyCode::Char('k'), KeyModifiers::CONTROL);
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
    fn key_map_owns_bare_keys() {
        let mut app = App::new(Document::new("t", 40, 20), None);
        app.set_tool(Tool::Pencil);
        let before = app.ch.clone();
        handle_key(&mut app, KeyCode::Char('z'), KeyModifiers::empty());
        assert_eq!(app.ch, before, "an unmapped letter must not paint");
        handle_key(&mut app, KeyCode::Char('b'), KeyModifiers::empty());
        assert_eq!(app.tool, Tool::Box);
        // Ctrl chords still reach the native bindings.
        handle_key(&mut app, KeyCode::Char('k'), KeyModifiers::CONTROL);
        assert!(app.command.is_some(), "Ctrl-K works under the key map");
    }

    #[test]
    fn clipboard_keys_copy_cut_paste() {
        use omaframe::model::{Cell, Ent, PaintColor, Sel};
        let mut doc = Document::new("t", 80, 24);
        doc.active_layer_mut()
            .set(2, 2, Cell::new("W", PaintColor::theme("cyan"), None));
        let mut app = App::new(doc, None);
        app.set_sel(Sel::Set(vec![Ent::Cells {
            layer: app.doc.active(),
            cells: vec![(2, 2)],
        }]));
        let ctrl = KeyModifiers::CONTROL;
        handle_key(&mut app, KeyCode::Char('c'), ctrl);
        assert!(!app.clipboard.is_empty() && !app.should_quit);
        handle_key(&mut app, KeyCode::Char('x'), ctrl);
        assert_eq!(app.doc.cell(2, 2), None, "cut clears the selection");
        app.set_sel(Sel::None);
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
}
