//! Keyboard overlays that own input while open: the cheat sheet, the
//! options panel and the command palette.

use ratatui::{
    layout::Rect,
    style::Style,
    text::{Line, Span},
    widgets::{Block, Borders, Paragraph},
    Frame,
};

use omaframe::theme;

use crate::app::App;
use crate::ui::frame::{clear_modal_rect, fit_to};
use crate::ui::geometry::centered_rect;

/// Keyboard cheat-sheet overlay: the universal chords plus the one key map's
/// vocabulary, in one or two columns depending on width.
pub(crate) fn render_help_overlay(f: &mut Frame, area: Rect, t: &theme::Theme) {
    let entries = crate::keys::cheat_sheet();
    let w = 78u16.min(area.width);
    let cols: usize = if w >= 64 { 2 } else { 1 };
    let rows = entries.len().div_ceil(cols).max(1);
    let h = ((rows as u16) + 4).min(area.height);
    let rect = centered_rect(area, w, h);
    clear_modal_rect(f, rect, t);
    let block = Block::default()
        .borders(Borders::ALL)
        .title(" Keyboard cheat sheet \u{b7} F3/Esc close ")
        .style(Style::default().fg(t.accent).bg(t.bg));
    let inner = block.inner(rect);
    f.render_widget(block, rect);
    let colw = inner.width as usize / cols;
    let keyw = 20usize.min(colw.saturating_sub(3));
    for c in 0..cols {
        let start = c * rows;
        let end = ((c + 1) * rows).min(entries.len());
        if start >= end {
            continue;
        }
        let x = inner.x + (c as u16) * colw as u16;
        let cw = (inner.width as usize).saturating_sub(c * colw).max(1);
        let mut lines: Vec<Line> = Vec::new();
        for (k, v) in &entries[start..end] {
            let text = format!(" {}  {}", fit_to(k, keyw), v);
            lines.push(Line::from(Span::styled(
                fit_to(&text, cw),
                Style::default().fg(t.fg).bg(t.bg),
            )));
        }
        f.render_widget(
            Paragraph::new(lines),
            Rect::new(x, inner.y, cw as u16, inner.height),
        );
    }
}

/// Options overlay: the editable rows from [`crate::keys::Options`].
pub(crate) fn render_options_overlay(f: &mut Frame, area: Rect, app: &App, t: &theme::Theme) {
    let rows = app.options.rows();
    let w = 52u16.min(area.width);
    let h = (rows.len() as u16 + 4).min(area.height);
    let rect = centered_rect(area, w, h);
    clear_modal_rect(f, rect, t);
    let block = Block::default()
        .borders(Borders::ALL)
        .title(" Options · ↑↓ move · ←→ change · Esc close ")
        .style(Style::default().fg(t.accent).bg(t.bg));
    let inner = block.inner(rect);
    f.render_widget(block, rect);
    let iw = inner.width as usize;
    let mut lines: Vec<Line> = Vec::new();
    for (i, r) in rows.iter().enumerate() {
        let sel = i == app.options_sel;
        let text = format!(" {}  {}", fit_to(r.label, 26), r.value);
        let style = if sel {
            Style::default().fg(t.bg).bg(t.accent)
        } else {
            Style::default().fg(t.fg).bg(t.bg)
        };
        lines.push(Line::from(Span::styled(fit_to(&text, iw), style)));
    }
    f.render_widget(Paragraph::new(lines), inner);
}

/// Command-palette overlay: filter line plus the matching actions.
pub(crate) fn render_command_overlay(f: &mut Frame, area: Rect, app: &App, t: &theme::Theme) {
    let Some(cp) = app.command.as_ref() else {
        return;
    };
    let filtered = cp.filtered();
    let w = 62u16.min(area.width);
    let h = ((filtered.len().min(12)) as u16 + 4).min(area.height);
    let rect = centered_rect(area, w, h);
    clear_modal_rect(f, rect, t);
    let block = Block::default()
        .borders(Borders::ALL)
        .title(" Command palette · type to filter · Enter run · Esc close ")
        .style(Style::default().fg(t.accent).bg(t.bg));
    let inner = block.inner(rect);
    f.render_widget(block, rect);
    let iw = inner.width as usize;
    let mut lines: Vec<Line> = Vec::new();
    lines.push(Line::from(Span::styled(
        fit_to(&format!("> {}", cp.query), iw),
        Style::default().fg(t.fg).bg(t.bg),
    )));
    lines.push(Line::from(Span::styled(
        " ".repeat(iw),
        Style::default().bg(t.bg),
    )));
    let room = (inner.height as usize).saturating_sub(2);
    let last = filtered.len().saturating_sub(1);
    let start = cp.sel.saturating_sub(room.saturating_sub(1)).min(last);
    for (i, a) in filtered.iter().enumerate().skip(start).take(room) {
        let sel = i == cp.sel;
        let label = format!(" {}", crate::keys::action_label(*a));
        let style = if sel {
            Style::default().fg(t.bg).bg(t.accent)
        } else {
            Style::default().fg(t.fg).bg(t.bg)
        };
        lines.push(Line::from(Span::styled(fit_to(&label, iw), style)));
    }
    f.render_widget(Paragraph::new(lines), inner);
}

#[cfg(test)]
mod tests {
    use crate::ui::test_support::{harness, render_to_buf_sized, screen_text};

    #[test]
    fn keyboard_overlays_render() {
        let (mut app, t) = harness();
        app.open_options();
        let screen = screen_text(&render_to_buf_sized(&mut app, &t, 100, 40));
        assert!(screen.contains("Options"), "title:\n{screen}");
        assert!(screen.contains("wrap cursor"), "row:\n{screen}");
        app.options_close();
        app.open_command_palette();
        if let Some(c) = app.command.as_mut() {
            for ch in "undo".chars() {
                c.push(ch);
            }
        }
        let screen = screen_text(&render_to_buf_sized(&mut app, &t, 100, 40));
        assert!(screen.contains("Command palette"), "title:\n{screen}");
        assert!(screen.contains("undo"), "match:\n{screen}");
        assert!(!screen.contains("paste"), "filtered out:\n{screen}");
        app.command = None;
        app.toggle_help();
        let screen = screen_text(&render_to_buf_sized(&mut app, &t, 100, 40));
        assert!(screen.contains("cheat sheet"), "title:\n{screen}");
    }
}
