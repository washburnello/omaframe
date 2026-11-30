//! Colors panel: grouped live-theme swatch rows, their pot radios and the
//! panel scrollbar.

use ratatui::{
    style::Style,
    text::{Line, Span},
    widgets::Paragraph,
    Frame,
};

use omaframe::model::PaintColor;
use omaframe::theme;
use omaframe::theme::ColorRow;

use crate::app::App;
use crate::ui::frame::{disp_w, paint_bar, panel_frame, tool_var, truncate_to};
use crate::ui::geometry::{
    clamp_scroll, contains, hit_bar, outer_of, scrollbar_geom, BarHit, LayoutAreas,
};

/// Total grouped Colors-panel rows (see `theme::color_rows`). The group
/// structure is theme-independent, so no theme is needed for the count.
pub fn colors_total_rows() -> usize {
    theme::color_rows().len()
}

/// Colors scroll clamped to the visible window.
fn colors_scroll_clamped(areas: &LayoutAreas, app: &App) -> usize {
    clamp_scroll(
        app.colors_scroll,
        colors_total_rows(),
        areas.colors.height as usize,
    )
}

pub fn hit_colors_bar(areas: &LayoutAreas, app: &App, col: u16, row: u16) -> Option<BarHit> {
    hit_bar(
        areas.colors,
        colors_total_rows(),
        app.colors_scroll,
        col,
        row,
    )
}

/// Map a click in the Colors panel to a row index into `theme::color_rows`
/// (scroll-adjusted). The event layer maps the row: headers are not clickable,
/// `Transparent` clears the pot, `Entry` sets it.
pub fn hit_colors(areas: &LayoutAreas, app: &App, col: u16, row: u16) -> Option<usize> {
    if !contains(areas.colors, col, row) {
        return None;
    }
    // The scrollbar owns the last column when visible.
    let total = colors_total_rows();
    let gh = areas.colors.height as usize;
    let scroll = colors_scroll_clamped(areas, app);
    if scrollbar_geom(total, scroll, gh).is_some() && col >= areas.colors.x + areas.colors.width - 1
    {
        return None;
    }
    let idx = scroll + (row - areas.colors.y) as usize;
    (idx < total).then_some(idx)
}

pub fn over_colors(areas: &LayoutAreas, col: u16, row: u16) -> bool {
    contains(areas.colors, col, row)
}

/// Colors panel: grouped swatch rows from `theme::color_rows` under a scroll
/// window (`app.colors_scroll`). Left-click sets fg, right-click sets bg
/// (`event::mouse` maps the clicked row via `color_rows`). Headers are not
/// clickable; radios mark the pots (● fg, ○ bg, ◉ both).
pub(crate) fn render_colors(f: &mut Frame, areas: &LayoutAreas, app: &App, t: &theme::Theme) {
    let outer = outer_of(areas.colors);
    let w = areas.colors.width as usize;
    if outer.height < 3 || w == 0 {
        return;
    }
    panel_frame(f, outer, "Colors", false, t);
    let rows = theme::color_rows();
    let groups = theme::color_groups();
    let gh = areas.colors.height as usize;
    // Content width reserves the scrollbar column when visible.
    let scroll = colors_scroll_clamped(areas, app);
    let bar_here = scrollbar_geom(rows.len(), scroll, gh).is_some();
    let cw = if bar_here { w.saturating_sub(1) } else { w };
    // Geometry (inner width `w`, scrollbar last column): radio at x1, a
    // 12-cell swatch, spacer, then the bar. Rows pad to `cw` so the bar lands
    // in its column.
    const SWATCH_W: usize = 12;
    // Pad a content line with spaces to `cw` cells.
    fn pad_to(line: &mut Line, used: usize, cw: usize) {
        if used < cw {
            line.spans
                .push(Span::styled(" ".repeat(cw - used), Style::default()));
        }
    }
    let mut lines: Vec<Line> = Vec::new();
    for r in 0..gh {
        let idx = scroll + r;
        let Some(row) = rows.get(idx) else {
            lines.push(Line::from(""));
            continue;
        };
        match row {
            ColorRow::Header(name) => {
                let text = truncate_to(&format!(" ~{name}~"), cw);
                let used = disp_w(&text);
                let mut line = Line::from(vec![Span::styled(
                    text,
                    Style::default().fg(tool_var(t, "dark_foreground")),
                )]);
                pad_to(&mut line, used, cw);
                lines.push(line);
            }
            ColorRow::Transparent => {
                // Same radios as a swatch: ● fg pot empty, ○ bg pot empty,
                // ◉ both. `-empty-` keeps its own column.
                let mark = match (app.fg_empty, app.bg.is_none()) {
                    (true, true) => "◉",
                    (true, false) => "●",
                    (false, true) => "○",
                    (false, false) => " ",
                };
                let text = truncate_to("  -empty-", cw.saturating_sub(1));
                let used = 1 + disp_w(&text);
                let mut line = Line::from(vec![
                    Span::styled(
                        mark.to_string(),
                        Style::default().fg(tool_var(t, "foreground")),
                    ),
                    Span::styled(text, Style::default().fg(tool_var(t, "accent"))),
                ]);
                pad_to(&mut line, used, cw);
                lines.push(line);
            }
            ColorRow::Entry { group, index } => {
                let (glyph, color) = groups
                    .get(*group)
                    .and_then(|g| {
                        g.entries
                            .get(*index)
                            .map(|e| (theme::swatch_glyph(&g.name), e.color.clone()))
                    })
                    .unwrap_or(("▇", PaintColor::theme("foreground")));
                // Pot radios: ○ the bg pot holds this colour, ● the fg
                // pot, ◉ both.
                let is_fg = app.fg == color;
                let is_bg = matches!(&app.bg, Some(c) if c == &color);
                let mark = match (is_fg, is_bg) {
                    (true, true) => "◉",
                    (true, false) => "●",
                    (false, true) => "○",
                    (false, false) => " ",
                };
                let mut line = Line::from(vec![
                    Span::styled(
                        mark.to_string(),
                        Style::default().fg(tool_var(t, "foreground")),
                    ),
                    Span::styled(
                        glyph.repeat(SWATCH_W),
                        Style::default().fg(theme::resolve(color, t)),
                    ),
                ]);
                pad_to(&mut line, 1 + SWATCH_W, cw);
                lines.push(line);
            }
        }
    }
    paint_bar(
        &mut lines,
        gh,
        scrollbar_geom(rows.len(), scroll, gh),
        Style::default().fg(tool_var(t, "light_foreground")),
        Style::default().fg(tool_var(t, "selection")),
    );
    f.render_widget(Paragraph::new(lines), areas.colors);
}

#[cfg(test)]
mod tests {
    use super::*;

    use ratatui::layout::Rect;

    use omaframe::model::Document;

    use crate::ui::geometry::compute_layout_mode;
    use crate::ui::test_support::{render_to_buf, screen_text};

    #[test]
    fn colors_rows_render_markers_and_hit() {
        let t = theme::defaults();
        let rows = theme::color_rows();
        let colors = rows
            .iter()
            .position(|r| matches!(r, ColorRow::Header(n) if n == "Colors"))
            .expect("Colors header present");
        let (mut app, t) = (App::new(Document::new("t", 80, 24), None), t);
        app.colors_scroll = colors;
        let screen = screen_text(&render_to_buf(&mut app, &t));
        assert!(screen.contains("~Colors~"), "header:\n{screen}");
        // Transparent row: `○` while the bg pot is empty.
        let transp = rows
            .iter()
            .position(|r| matches!(r, ColorRow::Transparent))
            .expect("transparent row present");
        app.colors_scroll = transp;
        let areas = compute_layout_mode(Rect::new(0, 0, 80, 24), 3, 3, false);
        app.bg = None;
        let buf = render_to_buf(&mut app, &t);
        assert_eq!(buf[(areas.colors.x, areas.colors.y)].symbol(), "○");
        // Entry row: hit maps, `●` marks the fg pot, swatch is 12 blocks.
        let (entry_idx, entry_color) = rows
            .iter()
            .enumerate()
            .find_map(|(i, r)| match r {
                ColorRow::Entry { group, index } => theme::color_groups()
                    .get(*group)
                    .and_then(|g| g.entries.get(*index))
                    .map(|e| (i, e.color.clone())),
                _ => None,
            })
            .expect("at least one entry row");
        app.fg = entry_color.clone();
        app.bg = None;
        app.colors_scroll = entry_idx;
        assert_eq!(
            hit_colors(&areas, &app, areas.colors.x, areas.colors.y),
            Some(entry_idx)
        );
        let buf = render_to_buf(&mut app, &t);
        assert_eq!(buf[(areas.colors.x, areas.colors.y)].symbol(), "●");
        let row_text: String = (0..areas.colors.width)
            .map(|x| {
                buf[(areas.colors.x + x, areas.colors.y)]
                    .symbol()
                    .to_string()
            })
            .collect();
        assert!(row_text.contains("████████████"), "12-swatch: {row_text:?}");
        // Both pots → `◉`.
        app.bg = Some(entry_color);
        let buf = render_to_buf(&mut app, &t);
        assert_eq!(buf[(areas.colors.x, areas.colors.y)].symbol(), "◉");
    }
}
