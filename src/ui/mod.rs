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
mod panels;
mod status;
#[cfg(test)]
mod test_support;

pub(crate) use browser::*;
pub(crate) use dialog::*;
pub(crate) use geometry::*;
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
        app.timeline_visible(),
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
    // The Settings panel replaces the canvas box (and owns its clicks) while
    // it is open; every other panel keeps working.
    if app.options_open {
        render_settings(f, &areas, app, t);
    } else {
        render_canvas(f, &areas, app, t);
    }
    // The timeline shares the canvas column; it stays live while Settings
    // replaces the canvas box above it.
    if app.timeline_visible() {
        render_timeline(f, &areas, app, t);
    }
    render_palette(f, &areas, app, t);
    render_widgets_panel(f, &areas, app, t);
    render_layers_panel(f, &areas, app, t);
    // A hovered or dragged panel border lights up in accent; the glyphs stay
    // the box frames, only the ink changes. With pointer shapes live the
    // resize cursor replaces the hover recolour (the drag keeps it).
    let hover = app
        .resize_hover
        .filter(|_| !crate::pointer::effective(app.options.pointer_shapes));
    if let Some(edge) = app.resize_drag.or(hover) {
        frame::highlight_border(f, areas.resize_rect(edge), t);
    }
    // Reserved bottom row, under every panel. Modals render after it and may
    // cover it (they own the screen while open).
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
    render_edit_menu(f, &areas, app, t);
}
