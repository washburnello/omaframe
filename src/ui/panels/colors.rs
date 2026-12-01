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
use crate::ui::frame::{
    disp_w, draw_scrollbar, panel_frame, tool_var, truncate_to, BarInk,
};
use crate::ui::geometry::{
    bar_column, clamp_scroll, contains, hit_bar, outer_of, BarHit, LayoutAreas,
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
    if !contains(areas.colors, col, row) || bar_column(areas.colors, col) {
        return None;
    }
    let total = colors_total_rows();
    let scroll = colors_scroll_clamped(areas, app);
    let idx = scroll + (row - areas.colors.y) as usize;
    (idx < total).then_some(idx)
}

pub fn over_colors(areas: &LayoutAreas, col: u16, row: u16) -> bool {
    contains(areas.colors, col, row)
}

/// Entry swatch under `(col, row)` as `(group, index)` into
/// `theme::color_groups`, for the status-line hover hint. The radio cell and
/// the bar column are not swatch; headers and `-empty-` are not entries.
pub fn hit_colors_swatch(
    areas: &LayoutAreas,
    app: &App,
    col: u16,
    row: u16,
) -> Option<(usize, usize)> {
    if col == areas.colors.x {
        return None;
    }
    let idx = hit_colors(areas, app, col, row)?;
    match theme::color_rows().get(idx) {
        Some(ColorRow::Entry { group, index }) => Some((*group, *index)),
        _ => None,
    }
}

/// Colors panel: grouped swatch rows from `theme::color_rows` under a scroll
/// window (`app.colors_scroll`). Left-click sets fg, right-click sets bg
/// (`event::mouse` maps the clicked row via `color_rows`). Headers are not
/// clickable; radios mark the pots (● fg, ○ bg, ◉ both). A swatch is a solid
/// run of its own live colour with the entry label inked for contrast.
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
    // The scrollbar owns the last inner column unconditionally; content is
    // clipped to `cw` so nothing can reach it.
    let scroll = colors_scroll_clamped(areas, app);
    let cw = w.saturating_sub(1);
    // Geometry (inner width `w`, scrollbar last column): radio at x1, then a
    // swatch filling the rest of the content, then the bar. Rows pad to `cw`.
    let swatch_w = cw.saturating_sub(1);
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
            lines.push(Line::from(Span::styled(
                " ".repeat(cw),
                Style::default(),
            )));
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
                let entry = groups.get(*group).and_then(|g| g.entries.get(*index));
                let (label, color) = match entry {
                    Some(e) => (
                        theme::swatch_label(&groups[*group].name, *index, e),
                        e.color.clone(),
                    ),
                    None => (String::new(), PaintColor::theme("foreground")),
                };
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
                // The swatch is solid: resolved theme colour as the cell
                // background, the label one cell in, in the more legible of
                // the theme's foreground/background.
                let swatch = theme::resolve(&color, t);
                let label_ink = theme::on_color(swatch, t);
                let mut spans = vec![Span::styled(
                    mark.to_string(),
                    Style::default().fg(tool_var(t, "foreground")),
                )];
                if swatch_w > 0 {
                    spans.push(Span::styled(" ", Style::default().bg(swatch)));
                }
                if swatch_w > 1 {
                    let text = truncate_to(&label, swatch_w - 1);
                    let used = disp_w(&text);
                    let style = Style::default().fg(label_ink).bg(swatch);
                    spans.push(Span::styled(text, style));
                    if used < swatch_w - 1 {
                        spans.push(Span::styled(
                            " ".repeat(swatch_w - 1 - used),
                            Style::default().bg(swatch),
                        ));
                    }
                }
                let mut line = Line::from(spans);
                pad_to(&mut line, 1 + swatch_w, cw);
                lines.push(line);
            }
        }
    }
    f.render_widget(Paragraph::new(lines), areas.colors);
    draw_scrollbar(
        f,
        areas.colors,
        rows.len(),
        scroll,
        &BarInk::panel(t),
    );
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
        // The swatch is a solid run of the entry's live colour: one blank
        // cell, the label (Background entries are numbered), then fill.
        let swatch = theme::resolve(&entry_color, &t);
        let x = areas.colors.x + 1;
        assert_eq!(buf[(x, areas.colors.y)].symbol(), " ");
        assert_eq!(buf[(x, areas.colors.y)].bg, swatch);
        assert_eq!(buf[(x + 1, areas.colors.y)].symbol(), "1");
        assert_eq!(buf[(x + 2, areas.colors.y)].bg, swatch);
        // Both pots → `◉`.
        app.bg = Some(entry_color);
        let buf = render_to_buf(&mut app, &t);
        assert_eq!(buf[(areas.colors.x, areas.colors.y)].symbol(), "◉");
    }
}
