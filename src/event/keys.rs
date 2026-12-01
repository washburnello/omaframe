//! Keyboard routing: the app is mouse-only. A focused text field (or a live
//! Text tool session) keeps normal field editing; nothing else responds to
//! keys, so no action is hidden behind a binding.

use crossterm::event::{KeyCode, KeyModifiers};

use crate::app::App;

use super::dialogs::{handle_dialog_key, handle_title_key};

/// A live Text tool session: type, Backspace/Delete, Left/Right caret, Enter
/// commits (Shift-Enter newline), Esc cancels.
fn handle_text_key(app: &mut App, code: KeyCode, mods: KeyModifiers) {
    if mods.intersects(KeyModifiers::CONTROL | KeyModifiers::ALT | KeyModifiers::SUPER) {
        return;
    }
    match code {
        KeyCode::Esc => app.cancel_text(),
        KeyCode::Enter if mods.contains(KeyModifiers::SHIFT) => app.text_newline(),
        KeyCode::Enter => app.commit_text(),
        KeyCode::Backspace => app.text_backspace(),
        KeyCode::Delete => app.text_delete(),
        KeyCode::Left => app.text_caret(-1),
        KeyCode::Right => app.text_caret(1),
        KeyCode::Char(c) => app.type_char(c),
        _ => {}
    }
}

/// Palette search field: type to filter, Backspace/Delete edit, Enter leaves,
/// Esc clears and leaves.
fn handle_search_key(app: &mut App, code: KeyCode, mods: KeyModifiers) -> bool {
    if mods.intersects(KeyModifiers::CONTROL | KeyModifiers::ALT | KeyModifiers::SUPER) {
        return false;
    }
    match code {
        KeyCode::Esc => app.clear_search(),
        KeyCode::Enter => app.unfocus_search(),
        KeyCode::Backspace | KeyCode::Delete => app.pop_search(),
        KeyCode::Char(c) => app.push_search(c),
        _ => {}
    }
    true
}

/// Widgets-panel search: type to filter, Backspace/Delete pops, Esc clears
/// and leaves, Enter leaves.
fn handle_widgets_search_key(app: &mut App, code: KeyCode, mods: KeyModifiers) -> bool {
    if mods.intersects(KeyModifiers::CONTROL | KeyModifiers::ALT | KeyModifiers::SUPER) {
        return false;
    }
    match code {
        KeyCode::Esc => app.clear_widgets_search(),
        KeyCode::Enter => app.unfocus_widgets_search(),
        KeyCode::Backspace | KeyCode::Delete => app.pop_widgets_search(),
        KeyCode::Char(c) => app.push_widgets_search(c),
        _ => {}
    }
    true
}

/// Inspector value edit: type, Backspace edits, Left/Right caret (or step an
/// int), Enter commits, Esc restores the pre-edit value.
fn handle_inspector_key(app: &mut App, code: KeyCode, mods: KeyModifiers) -> bool {
    if mods.intersects(KeyModifiers::CONTROL | KeyModifiers::ALT | KeyModifiers::SUPER) {
        return false;
    }
    match code {
        KeyCode::Esc => app.cancel_inspector_edit(),
        KeyCode::Enter => app.commit_inspector_edit(),
        KeyCode::Left => app.inspector_cursor(-1),
        KeyCode::Right => app.inspector_cursor(1),
        KeyCode::Backspace => app.inspector_pop_char(),
        KeyCode::Char(c) => app.inspector_push_char(c),
        _ => {}
    }
    true
}

/// Inline style duplicate/rename editor: type a name, Enter commits, Esc
/// cancels.
fn handle_style_edit_key(app: &mut App, code: KeyCode, mods: KeyModifiers) -> bool {
    if mods.intersects(KeyModifiers::CONTROL | KeyModifiers::ALT | KeyModifiers::SUPER) {
        return false;
    }
    match code {
        KeyCode::Esc => app.cancel_style_edit(),
        KeyCode::Enter => {
            app.commit_style_edit();
        }
        KeyCode::Backspace | KeyCode::Delete => app.style_edit_pop(),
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
        KeyCode::Backspace | KeyCode::Delete => app.builder_edit_pop(),
        KeyCode::Char(c) => app.builder_edit_push(c),
        _ => {}
    }
    true
}

/// Timeline toolbar field (fps or one frame's duration): digits replace then
/// extend the value, Backspace edits, Left/Right and the wheel step it,
/// Enter commits, Esc cancels.
fn handle_timeline_edit_key(app: &mut App, code: KeyCode, mods: KeyModifiers) -> bool {
    if mods.intersects(KeyModifiers::CONTROL | KeyModifiers::ALT | KeyModifiers::SUPER) {
        return false;
    }
    match code {
        KeyCode::Esc => app.cancel_timeline_edit(),
        KeyCode::Enter => app.commit_timeline_edit(),
        KeyCode::Backspace | KeyCode::Delete => app.timeline_edit_clear(),
        KeyCode::Left => app.timeline_edit_step(-1),
        KeyCode::Right => app.timeline_edit_step(1),
        KeyCode::Char(c) => app.timeline_edit_push(c),
        _ => {}
    }
    true
}

/// Inline layer rename: plain keys feed the buffer; Enter commits, Esc
/// cancels.
fn handle_rename_key(app: &mut App, code: KeyCode, mods: KeyModifiers) -> bool {
    if mods.intersects(KeyModifiers::CONTROL | KeyModifiers::ALT | KeyModifiers::SUPER) {
        return false;
    }
    match code {
        KeyCode::Esc => app.cancel_layer_rename(),
        KeyCode::Enter => {
            app.commit_layer_rename();
        }
        KeyCode::Backspace | KeyCode::Delete => app.rename_pop(),
        KeyCode::Char(c) => app.rename_push(c),
        _ => {}
    }
    true
}

pub(crate) fn handle_key(app: &mut App, code: KeyCode, mods: KeyModifiers) {
    if app.file_dialog.is_some() || app.unsaved.is_some() {
        handle_dialog_key(app, code, mods);
        return;
    }
    if app.browser.is_some() {
        if code == KeyCode::Esc {
            app.close_widget_browser();
        }
        return;
    }
    if app.edit_menu.is_some() {
        if code == KeyCode::Esc {
            app.close_edit_menu();
        }
        return;
    }
    if app.options_open && app.settings_key(code, mods) {
        return;
    }
    if app.timeline_edit_active() && handle_timeline_edit_key(app, code, mods) {
        return;
    }
    if app.title_edit_active() {
        handle_title_key(app, code, mods);
        return;
    }
    if app.style_edit_active() {
        handle_style_edit_key(app, code, mods);
        return;
    }
    if app.builder_edit_active() {
        handle_builder_edit_key(app, code, mods);
        return;
    }
    app.sync_inspector();
    if app.widgets_search_focused {
        handle_widgets_search_key(app, code, mods);
        return;
    }
    if app.is_renaming_layer() {
        handle_rename_key(app, code, mods);
        return;
    }
    if app.search_focused {
        handle_search_key(app, code, mods);
        return;
    }
    if app.inspector_edit().is_some() && handle_inspector_key(app, code, mods) {
        return;
    }
    if app.tool == crate::app::Tool::Text && app.is_text_session() {
        handle_text_key(app, code, mods);
        return;
    }
    // Esc leaves an object's interior, one level per press.
    if code == KeyCode::Esc && !app.is_drawing() {
        app.exit_canvas();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use KeyCode::{Backspace, Enter, Esc};

    use omaframe::model::Document;

    use crate::event::test_support::{dirty_app, isolated_root};

    #[test]
    fn unsaved_modal_swallows_keys() {
        let root = isolated_root("unsaved-keys");
        let path = root.join("k.oframe");
        let mut app = dirty_app(Some(path.clone()));
        app.open_load_dialog();
        assert!(app.unsaved.is_some() && app.file_dialog.is_none());
        handle_key(&mut app, KeyCode::Char('d'), KeyModifiers::empty());
        assert!(app.unsaved.is_some(), "letters do nothing");
        handle_key(&mut app, Enter, KeyModifiers::empty());
        assert!(app.unsaved.is_some(), "Enter does nothing");
        handle_key(&mut app, Esc, KeyModifiers::empty());
        assert!(app.unsaved.is_none() && app.file_dialog.is_none());
        assert!(app.dirty, "cancel keeps the work");
        assert!(!path.exists());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn save_dialog_field_still_edits() {
        let root = isolated_root("dialog-keys");
        let mut app = App::new(Document::new("t", 80, 24), None);
        app.open_save_as_dialog();
        app.file_dialog.as_mut().unwrap().goto(root.clone());
        // The prefilled stem stays selected, so typing replaces it.
        for c in "n".chars() {
            handle_key(&mut app, KeyCode::Char(c), KeyModifiers::empty());
        }
        let path = app.file_dialog.as_ref().unwrap().path.clone();
        assert!(path.ends_with("/n.oframe"), "typed path: {path}");
        handle_key(&mut app, KeyCode::Char('x'), KeyModifiers::empty());
        let path = app.file_dialog.as_ref().unwrap().path.clone();
        assert!(path.ends_with("/nx.oframe"), "edited path: {path}");
        handle_key(&mut app, Backspace, KeyModifiers::empty());
        handle_key(&mut app, Enter, KeyModifiers::empty());
        assert!(app.file_dialog.is_none(), "Enter confirms");
        let path = app.file_path.clone().expect("bound");
        assert_eq!(path, root.join("n.oframe"));
        assert!(path.exists(), "file created");
        let _ = std::fs::remove_dir_all(&root);
    }


    #[test]
    fn bare_keys_only_feed_focused_fields() {
        let mut app = App::new(Document::new("t", 40, 20), None);
        let before = app.ch.clone();
        let tool = app.tool;
        handle_key(&mut app, KeyCode::Char('z'), KeyModifiers::empty());
        assert_eq!(app.ch, before, "an unfocused letter does nothing");
        assert_eq!(app.tool, tool);
        assert_eq!(app.history.undo_len(), 0);

        // Palette search owns the keyboard once focused by a click.
        app.focus_search();
        handle_key(&mut app, KeyCode::Char('b'), KeyModifiers::empty());
        assert_eq!(app.palette_search, "b");
        assert_eq!(app.tool, tool, "still no tool shortcut");
        handle_key(&mut app, Esc, KeyModifiers::empty());
        assert!(app.palette_search.is_empty() && !app.search_focused);
    }

}
