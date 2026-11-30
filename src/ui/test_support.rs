//! Render harness shared by the UI module tests.

use ratatui::{backend::TestBackend, Terminal};

use crate::app::App;
use crate::ui::render;
use omaframe::model::{Cell, Document, PaintColor};
use omaframe::theme;

pub(crate) fn harness() -> (App, theme::Theme) {
    let mut doc = Document::new("t", 80, 24);
    doc.active_layer_mut()
        .set(2, 1, Cell::new("x", PaintColor::theme("foreground"), None));
    (App::new(doc, None), theme::defaults())
}

pub(crate) fn render_to_buf(app: &mut App, t: &theme::Theme) -> ratatui::buffer::Buffer {
    render_to_buf_sized(app, t, 80, 24)
}

pub(crate) fn render_to_buf_sized(
    app: &mut App,
    t: &theme::Theme,
    w: u16,
    h: u16,
) -> ratatui::buffer::Buffer {
    let backend = TestBackend::new(w, h);
    let mut term = Terminal::new(backend).unwrap();
    term.draw(|f| render(f, app, t)).unwrap();
    term.backend().buffer().clone()
}

pub(crate) fn screen_text(buf: &ratatui::buffer::Buffer) -> String {
    let (w, h) = (buf.area.width, buf.area.height);
    (0..h)
        .map(|y| {
            (0..w)
                .map(|x| buf[(x, y)].symbol().to_string())
                .collect::<String>()
        })
        .collect::<Vec<_>>()
        .join("\n")
}
