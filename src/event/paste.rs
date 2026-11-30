//! Terminal paste: modals take the text first, otherwise it stamps the canvas.

use crate::app::App;

use super::dialogs::dialog_is_open_mode;

/// Terminal paste. Modal overlays own input: the dialog's editable fields
/// take the text, the rename editor takes printable chars, anything else that
/// captures keys swallows it. With no modal open the text stamps the canvas.
pub(crate) fn handle_paste(app: &mut App, s: &str) {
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
