//! Ratatui layout and rendering: `geometry` owns the shared rects and
//! scrollbar math, `frame` the chrome and text helpers, `panels` one module
//! per panel (render and hit-tests together).

use ratatui::{
    widgets::{Clear, Paragraph},
    Frame,
};

use omaframe::theme;

use crate::app::App;

mod browser;
mod dialog;
mod frame;
mod geometry;
mod overlays;
mod panels;
mod status;
#[cfg(test)]
mod test_support;

pub(crate) use browser::*;
pub(crate) use dialog::*;
pub(crate) use geometry::*;
pub(crate) use overlays::*;
pub(crate) use panels::*;

/// Top-level render. Never panics on small terminals: below the minimum it
/// shows a one-line guard message instead of the full layout.
pub fn render(f: &mut Frame, app: &App, t: &theme::Theme) {
    let area = f.area();
    // Clear first: panel gaps belong to no widget and must not smear on
    // resize.
    f.render_widget(Clear, area);
    let areas = compute_layout_sized(
        area,
        app.doc.layers.len(),
        app.palette_tab,
        app.builder_active(),
        &app.options.panel_sizes(),
    );
    if areas.too_small {
        let msg = format!(
            "terminal too small: need {}x{}, have {}x{} — enlarge to draw",
            MIN_W, MIN_H, area.width, area.height
        );
        f.render_widget(Paragraph::new(msg), area);
        return;
    }
    render_menu(f, &areas, app, t);
    render_tools(f, &areas, app, t);
    render_colors(f, &areas, app, t);
    render_canvas(f, &areas, app, t);
    render_palette(f, &areas, app, t);
    render_widgets_panel(f, &areas, app, t);
    render_layers_panel(f, &areas, app, t);
    // A hovered or dragged panel border lights up in accent; the glyphs stay
    // the box frames, only the ink changes.
    if let Some(edge) = app.resize_drag.or(app.resize_hover) {
        frame::highlight_border(f, areas.resize_rect(edge), t);
    }
    // Reserved bottom row, under every panel. Modals and keyboard overlays
    // render after it and may cover it (they own the screen while open).
    status::render_status(f, areas.status, app, t);
    // Modal file dialog / unsaved choice on top (nothing when closed
    // or too small). The unsaved modal renders through `render_dialog`
    // even with no file dialog open.
    if app.file_dialog.is_some() || app.unsaved.is_some() {
        render_dialog(f, area, app, t);
    }
    if app.browser.is_some() {
        render_browser(f, area, app, t);
    }
    // Keyboard overlays render on top of everything (they own the keyboard
    // while open, see `event::keys`).
    if app.options_open {
        render_options_overlay(f, area, app, t);
    }
    if app.command.is_some() {
        render_command_overlay(f, area, app, t);
    }
    if app.help_open {
        render_help_overlay(f, area, t);
    }
}
