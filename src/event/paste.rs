//! Terminal paste: delivered into the focused text field only.

use crate::app::App;

use super::dialogs::dialog_is_open_mode;

fn printable(s: &str) -> impl Iterator<Item = char> + '_ {
    s.chars().filter(|c| !c.is_control())
}

/// Bracketed paste feeds whatever field currently owns the keyboard; with no
/// field focused it is ignored (there is no keyboard canvas path).
pub(crate) fn handle_paste(app: &mut App, s: &str) {
    if app.options_open || app.edit_menu.is_some() || app.browser.is_some() || app.unsaved.is_some() {
        return;
    }
    if app.file_dialog.is_some() {
        if app.dialog_path_editing() {
            for c in printable(s) {
                app.dialog_path_insert(c);
            }
        } else if !dialog_is_open_mode(app) {
            for c in printable(s) {
                app.dialog_type(c);
            }
        }
        return;
    }
    if app.is_renaming_layer() {
        for c in printable(s) {
            app.rename_push(c);
        }
        return;
    }
    if app.title_edit_active() {
        for c in printable(s) {
            app.title_insert(c);
        }
        return;
    }
    if app.style_edit_active() {
        for c in printable(s) {
            app.style_edit_push(c);
        }
        return;
    }
    if app.builder_edit_active() {
        for c in printable(s) {
            app.builder_edit_push(c);
        }
        return;
    }
    if app.tool == crate::app::Tool::Text && app.is_text_session() {
        for c in s.chars() {
            match c {
                '\r' => {}
                '\n' => app.text_newline(),
                c if !c.is_control() => app.type_char(c),
                _ => {}
            }
        }
        return;
    }
    if app.widgets_search_focused {
        for c in printable(s) {
            app.push_widgets_search(c);
        }
        return;
    }
    if app.search_focused {
        for c in printable(s) {
            app.push_search(c);
        }
        return;
    }
    if app.inspector_edit().is_some() {
        for c in printable(s) {
            app.inspector_push_char(c);
        }
    }
}
