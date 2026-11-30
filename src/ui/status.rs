//! The reserved bottom status line: transient messages, sticky errors and
//! the Select hover hint on one full-width row under every panel.

use ratatui::{
    layout::Rect,
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::Paragraph,
    Frame,
};

use omaframe::theme;

use crate::app::App;
use crate::ui::frame::{disp_w, tool_var, truncate_to};

/// One-row status line: `▏ message`. Errors are red and stick around (the
/// app clears them on the next press); info messages fade after a few
/// seconds; the Select hover hint shows while no message is live.
pub(crate) fn render_status(f: &mut Frame, area: Rect, app: &App, t: &theme::Theme) {
    if area.width == 0 || area.height == 0 {
        return;
    }
    let (text, error, hint) = if let Some((msg, error)) = app.status_message() {
        (msg.to_string(), error, false)
    } else if let Some(hint) = app.status_hint() {
        (hint, false, true)
    } else {
        return;
    };
    let red = tool_var(t, "red");
    let (marker_style, text_style) = if error {
        (
            Style::default().fg(red),
            Style::default().fg(red).add_modifier(Modifier::BOLD),
        )
    } else if hint {
        (
            Style::default().fg(tool_var(t, "selection")),
            Style::default().fg(tool_var(t, "dark_foreground")),
        )
    } else {
        (
            Style::default().fg(tool_var(t, "selection")),
            Style::default().fg(tool_var(t, "muted")),
        )
    };
    // Marker + gap take two cells; the text never splits a wide char.
    let budget = (area.width as usize).saturating_sub(2);
    let text = truncate_to(&text, budget);
    let mut spans = vec![Span::styled("▏".to_string(), marker_style)];
    if !text.is_empty() {
        spans.push(Span::styled(" ".to_string(), text_style));
        spans.push(Span::styled(text, text_style));
    }
    debug_assert!(
        spans.iter().map(|s| disp_w(&s.content)).sum::<usize>() <= area.width as usize,
        "status line overflows its row"
    );
    f.render_widget(
        Paragraph::new(Line::from(spans)).style(Style::default().bg(t.bg)),
        area,
    );
}
