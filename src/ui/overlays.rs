//! The Settings overlay: the editable option rows, fully mouse-operable.

use ratatui::{
    layout::Rect,
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::{Clear, Paragraph},
    Frame,
};

use omaframe::theme;

use crate::app::App;
use crate::ui::frame::{disp_w, fit_to, tool_var};
use crate::ui::geometry::{contains, centered_rect};

/// Centered Settings box and its clickable rows.
pub struct OptionsLayout {
    pub outer: Rect,
    pub rows: Rect,
    pub close: Rect,
}

pub fn options_layout(area: Rect, row_count: usize) -> Option<OptionsLayout> {
    let w = 56u16.min(area.width);
    let h = ((row_count + 3) as u16).min(area.height);
    if w < 20 || h < 4 {
        return None;
    }
    let outer = centered_rect(area, w, h);
    let inner_w = inner_w(outer);
    let row_h = (h.saturating_sub(3)).min(row_count as u16);
    Some(OptionsLayout {
        outer,
        rows: Rect::new(outer.x + 1, outer.y + 1, inner_w, row_h),
        close: Rect::new(
            outer.x + 1 + inner_w.saturating_sub(7),
            outer.y + 1 + row_h,
            7,
            1,
        ),
    })
}

fn inner_w(outer: Rect) -> u16 {
    outer.width.saturating_sub(2)
}

/// Option row under the pointer.
pub fn hit_options_row(area: Rect, app: &App, col: u16, row: u16) -> Option<usize> {
    let l = options_layout(area, app.options.rows().len())?;
    if !contains(l.rows, col, row) {
        return None;
    }
    let idx = (row - l.rows.y) as usize;
    (idx < app.options.rows().len()).then_some(idx)
}

/// True on the close affordance.
pub fn hit_options_close(area: Rect, app: &App, col: u16, row: u16) -> bool {
    options_layout(area, app.options.rows().len())
        .is_some_and(|l| contains(l.close, col, row))
}

pub(crate) fn render_options_overlay(f: &mut Frame, area: Rect, app: &App, t: &theme::Theme) {
    let rows = app.options.rows();
    let Some(l) = options_layout(area, rows.len()) else {
        return;
    };
    f.render_widget(Clear, l.outer);
    let edge = Style::default().fg(tool_var(t, "yellow"));
    let title = Style::default()
        .fg(tool_var(t, "light_foreground"))
        .add_modifier(Modifier::BOLD);
    let iw = inner_w(l.outer) as usize;
    let title_text = " Options ";
    let mut top = vec![
        Span::styled("╭─┐", edge),
        Span::styled(title_text.to_string(), title),
        Span::styled("┌", edge),
    ];
    let used = 3 + disp_w(title_text) + 1;
    top.push(Span::styled(
        "─".repeat(iw.saturating_sub(used - 1)),
        edge,
    ));
    top.push(Span::styled("╮", edge));
    let mut lines: Vec<Line> = Vec::new();
    for (i, r) in rows.iter().enumerate() {
        let sel = i == app.options_sel;
        let label = truncate_fit(&format!(" {}", r.label), iw);
        let value = truncate_fit(&r.value, 5);
        let pad = iw.saturating_sub(disp_w(&label) + disp_w(&value));
        let style = if sel {
            Style::default()
                .fg(tool_var(t, "background"))
                .bg(tool_var(t, "accent"))
        } else {
            Style::default().fg(tool_var(t, "foreground"))
        };
        let value_style = if sel {
            style
        } else {
            Style::default().fg(tool_var(t, "light_foreground"))
        };
        lines.push(Line::from(vec![
            Span::styled("│", edge),
            Span::styled(label, style),
            Span::styled(" ".repeat(pad), style),
            Span::styled(value, value_style),
            Span::styled("│", edge),
        ]));
    }
    // Close affordance, right-aligned under the rows.
    let gap = l.rows.height.saturating_sub(rows.len() as u16) as usize;
    for _ in 0..gap {
        lines.push(Line::from(vec![
            Span::styled("│", edge),
            Span::styled(" ".repeat(iw), Style::default()),
            Span::styled("│", edge),
        ]));
    }
    let close = " close ";
    let pad = iw.saturating_sub(disp_w(close));
    lines.push(Line::from(vec![
        Span::styled("│", edge),
        Span::styled(" ".repeat(pad), Style::default()),
        Span::styled(
            close.to_string(),
            Style::default()
                .fg(tool_var(t, "background"))
                .bg(tool_var(t, "accent"))
                .add_modifier(Modifier::BOLD),
        ),
        Span::styled("│", edge),
    ]));
    lines.push(Line::from(vec![
        Span::styled("╰", edge),
        Span::styled("─".repeat(iw), edge),
        Span::styled("╯", edge),
    ]));
    let mut all = vec![Line::from(top)];
    all.extend(lines);
    // The box is `h` rows; drop any overflow (tiny terminals).
    all.truncate(l.outer.height as usize);
    f.render_widget(Paragraph::new(all), l.outer);
}

fn truncate_fit(s: &str, max: usize) -> String {
    fit_to(s, max).trim_end().to_string()
}

#[cfg(test)]
mod tests {
    use crate::ui::test_support::{harness, render_to_buf_sized, screen_text};

    #[test]
    fn settings_overlay_renders_and_hit_tests() {
        let (mut app, t) = harness();
        app.open_options();
        let area = ratatui::layout::Rect::new(0, 0, 100, 40);
        let l = super::options_layout(area, app.options.rows().len()).expect("fits");
        assert_eq!(super::hit_options_row(area, &app, l.rows.x + 1, l.rows.y + 1), Some(1));
        assert_eq!(super::hit_options_row(area, &app, l.rows.x + 1, l.rows.y + 9), None);
        assert!(super::hit_options_close(area, &app, l.close.x + 1, l.close.y));
        let screen = screen_text(&render_to_buf_sized(&mut app, &t, 100, 40));
        assert!(screen.contains("Options"), "title:\n{screen}");
        assert!(screen.contains("confirm quit"), "row:\n{screen}");
        assert!(screen.contains("close"), "close:\n{screen}");
        assert!(!screen.contains("mouse enabled"), "removed option:\n{screen}");
    }
}
