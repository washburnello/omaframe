//! Terminal input routing: keys, mouse, paste and resize.

mod dialogs;
mod keys;
mod mouse;
mod paste;
#[cfg(test)]
mod test_support;

use crossterm::event::{Event, KeyEventKind, MouseEventKind};
use ratatui::layout::Rect;

use crate::app::App;

pub(crate) use keys::handle_key;
pub(crate) use mouse::{handle_mouse, MouseInput};
pub(crate) use paste::handle_paste;

/// Route one terminal event. Returns the new terminal size on resize.
pub(crate) fn dispatch(app: &mut App, term: Rect, ev: Event) -> Option<(u16, u16)> {
    match ev {
        // Only Press/Repeat act: terminals that report Release after the real
        // key must not double-fire held arrows.
        Event::Key(k) if k.kind != KeyEventKind::Release => {
            let areas = crate::ui::compute_layout_sized(
                term,
                app.doc.layers.len(),
                app.palette_tab,
                app.builder_active(),
                &app.options.panel_sizes(),
                app.timeline_visible(),
            );
            app.inspector_visible = areas.widget_rows.height as usize;
            app.widgets_visible = crate::ui::widgets_list_visible(&areas).max(1);
            handle_key(app, k.code, k.modifiers)
        }
        Event::Key(_) => {}
        Event::Paste(s) => handle_paste(app, &s),
        Event::Mouse(m) => {
            if matches!(m.kind, MouseEventKind::Down(_)) {
                app.dismiss_error();
            }
            let areas = crate::ui::compute_layout_sized(
                term,
                app.doc.layers.len(),
                app.palette_tab,
                app.builder_active(),
                &app.options.panel_sizes(),
                app.timeline_visible(),
            );
            app.widgets_visible = crate::ui::widgets_list_visible(&areas).max(1);
            handle_mouse(
                app,
                &areas,
                term,
                MouseInput {
                    kind: m.kind,
                    col: m.column,
                    row: m.row,
                    mods: m.modifiers,
                },
            );
            // Hover state is settled for this cell: emit the matching mouse
            // pointer shape (OSC 22), cached until it changes.
            crate::pointer::update(app, &areas, m.column, m.row);
        }
        Event::Resize(w, h) => return Some((w, h)),
        _ => {}
    }
    None
}
