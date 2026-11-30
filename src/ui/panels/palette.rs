//! Palette column: tabs, category stepper, search row, glyph grid, its
//! scrollbar and the current-character caption.

use ratatui::{
    layout::Rect,
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::Paragraph,
    Frame,
};

use omaframe::theme;

use crate::app::{App, GLYPH_CATEGORIES, GLYPH_TAB, PALETTE_TABS};
use crate::ui::frame::{bar_cell, disp_w, panel_frame, tool_var, truncate_ellipsis};
use crate::ui::geometry::{clamp_scroll, contains, frame_around, scrollbar_geom, LayoutAreas};

/// Map a click in the 2×2 tab grid: row 0 → Basic | Blocks, row 1 →
/// Symbols | Glyphs. The midpoint splits each row's halves.
pub fn hit_palette_tab(areas: &LayoutAreas, col: u16, row: u16) -> Option<usize> {
    if !contains(areas.palette_tabs, col, row) {
        return None;
    }
    let r = (row - areas.palette_tabs.y) as usize;
    if r >= 2 {
        return None;
    }
    let mid = areas.palette_tabs.x + areas.palette_tabs.width / 2;
    let idx = r * 2 + usize::from(col >= mid);
    (idx < PALETTE_TABS.len()).then_some(idx)
}

/// Search field hit (every tab): focuses the filter for typing.
pub fn hit_search_field(areas: &LayoutAreas, col: u16, row: u16) -> bool {
    contains(areas.palette_search, col, row)
}

/// Glyph-category stepper halves (`◀ {category} ▶`, Glyphs tab only): left
/// half steps back, right half forward. The rect is zero-height elsewhere.
pub fn hit_palette_groups(areas: &LayoutAreas, col: u16, row: u16) -> Option<i32> {
    if !contains(areas.palette_groups, col, row) {
        return None;
    }
    let mid = areas.palette_groups.x + areas.palette_groups.width / 2;
    Some(if col < mid { -1 } else { 1 })
}

/// Grid columns: a 1-cell left pad plus the reserved last column for the
/// scrollbar leave `(width - 2) / 2` two-wide slots. [`hit_palette_grid`] and
/// the renderer agree on this.
pub fn palette_grid_cols(areas: &LayoutAreas) -> usize {
    ((areas.palette_grid.width.saturating_sub(2) / 2).max(1)) as usize
}

/// Palette scroll clamped to the visible window.
fn palette_scroll_clamped(areas: &LayoutAreas, app: &App) -> usize {
    let gh = areas.palette_grid.height as usize;
    let cols = palette_grid_cols(areas).max(1);
    let rows = app.palette_visible().len().div_ceil(cols);
    clamp_scroll(app.palette_scroll, rows, gh)
}

/// `(thumb_start, thumb_len)` for the palette grid, in track rows. `None`
/// when the grid fits or there is no room for a bar (`gh < 3`).
fn palette_bar_geom(areas: &LayoutAreas, app: &App) -> Option<(usize, usize)> {
    let gh = areas.palette_grid.height as usize;
    let cols = palette_grid_cols(areas).max(1);
    let rows = app.palette_visible().len().div_ceil(cols);
    scrollbar_geom(rows, palette_scroll_clamped(areas, app), gh)
}

/// Whether more rows exist above/below the visible window. Render and
/// hit-testing share it so the arrows always agree with clicks.
pub fn palette_scroll_hint(areas: &LayoutAreas, app: &App) -> (bool, bool) {
    let gh = areas.palette_grid.height as usize;
    if gh == 0 {
        return (false, false);
    }
    let len = app.palette_visible().len();
    let cols = palette_grid_cols(areas);
    let scroll = palette_scroll_clamped(areas, app);
    (scroll > 0, (scroll + gh) * cols < len)
}

/// Map a click on the palette scrollbar to its direction (`-1` up, `+1`
/// down). Callers must consult this before [`hit_palette_grid`]: the bar owns
/// its cells. With room for the bar (`gh >= 3`) the reserved last column
/// scrolls: `▲` up, `▼` down, a track click steps toward the click. The thumb
/// is a miss (see [`bar_thumb_grab`]). Without room, the last slot of the
/// first and last row act as arrows; on a single-row grid up wins because
/// there is only one slot.
pub fn hit_palette_scroll(areas: &LayoutAreas, app: &App, col: u16, row: u16) -> Option<i32> {
    if !contains(areas.palette_grid, col, row) {
        return None;
    }
    let gh = areas.palette_grid.height as usize;
    if gh == 0 {
        return None;
    }
    let rel_row = (row - areas.palette_grid.y) as usize;
    if let Some((tstart, tlen)) = palette_bar_geom(areas, app) {
        if col != areas.palette_grid.x + areas.palette_grid.width.saturating_sub(1) {
            return None;
        }
        if rel_row == 0 {
            return Some(-1);
        }
        if rel_row + 1 == gh {
            return Some(1);
        }
        let tr = rel_row - 1;
        if tr >= tstart && tr < tstart + tlen {
            return None;
        }
        return Some(if tr < tstart { -1 } else { 1 });
    }
    let (up, down) = palette_scroll_hint(areas, app);
    if !up && !down {
        return None;
    }
    // Arrows own the last 2-wide slot (content starts after the left pad).
    if col == areas.palette_grid.x {
        return None;
    }
    let cols = palette_grid_cols(areas);
    let rel_col = ((col - areas.palette_grid.x - 1) / 2) as usize;
    if rel_col + 1 != cols {
        return None;
    }
    if up && rel_row == 0 {
        return Some(-1);
    }
    if down && rel_row == gh - 1 && !(gh == 1 && up) {
        return Some(1);
    }
    None
}

/// Map a click in the palette grid to an index into
/// [`App::palette_visible`].
pub fn hit_palette_grid(areas: &LayoutAreas, app: &App, col: u16, row: u16) -> Option<usize> {
    if !contains(areas.palette_grid, col, row) {
        return None;
    }
    let cols = palette_grid_cols(areas);
    let items = app.palette_visible();
    // The bar owns the last column whenever there is room for its ends.
    let gh = areas.palette_grid.height as usize;
    if gh >= 2 && col == areas.palette_grid.x + areas.palette_grid.width.saturating_sub(1) {
        return None;
    }
    // The 1-cell left pad never picks.
    let off = col.saturating_sub(areas.palette_grid.x);
    if off == 0 {
        return None;
    }
    let rel_row = (row - areas.palette_grid.y) as usize;
    let rel_col = ((off - 1) / 2) as usize;
    if rel_col >= cols {
        return None;
    }
    let idx = (palette_scroll_clamped(areas, app) + rel_row) * cols + rel_col;
    (idx < items.len()).then_some(idx)
}

pub fn over_palette_grid(areas: &LayoutAreas, col: u16, row: u16) -> bool {
    contains(areas.palette_grid, col, row)
}

pub(crate) fn render_palette(f: &mut Frame, areas: &LayoutAreas, app: &App, t: &theme::Theme) {
    // One frame around the stacked rows: tabs, dividers, search, grid, and
    // the current-character caption on the Glyphs tab.
    let glyphs = app.palette_tab == GLYPH_TAB;
    let chrome_rows = areas.palette_tabs.height + 1 + 1 + 1 + if glyphs { 2 } else { 0 };
    let outer = frame_around(
        areas.palette_tabs,
        chrome_rows + areas.palette_grid.height + areas.palette_name.height,
    );
    panel_frame(f, outer, "Palette", false, t);
    let w = outer.width.saturating_sub(2) as usize;
    // Tabs: 2×2 grid — Basic | Blocks, Symbols | Glyphs. The active tab is an
    // accent block over its column cell; inactive tabs are one leading space
    // plus the name in foreground.
    let tab_w = (areas.palette_tabs.width / 2).max(1) as usize;
    let mut tab_lines = Vec::new();
    for r in 0..2 {
        let mut spans = Vec::new();
        for c in 0..2 {
            let i = r * 2 + c;
            let Some(name) = PALETTE_TABS.get(i) else {
                spans.push(Span::styled(" ".repeat(tab_w), Style::default()));
                continue;
            };
            let active = i == app.palette_tab;
            let label = format!(" {name}");
            let pad = " ".repeat(tab_w.saturating_sub(disp_w(&label)));
            if active {
                let block = Style::default().bg(t.accent).fg(tool_var(t, "background"));
                spans.push(Span::styled(label, block));
                spans.push(Span::styled(
                    pad,
                    Style::default().fg(t.accent).bg(t.accent),
                ));
            } else {
                spans.push(Span::styled(
                    label + &pad,
                    Style::default().fg(tool_var(t, "foreground")),
                ));
            }
        }
        tab_lines.push(Line::from(spans));
    }
    f.render_widget(Paragraph::new(tab_lines), areas.palette_tabs);
    // Dividers below the tabs, the group row (Glyphs only) and the search
    // row; all three rows are reserved in layout.
    let div_edge = Style::default().fg(tool_var(t, "yellow"));
    let div_run = Style::default().fg(tool_var(t, "selection"));
    let mut div_dys = vec![areas.palette_tabs.height];
    if areas.palette_groups.height > 0 {
        div_dys.push(areas.palette_groups.y - areas.palette_tabs.y + 1);
    }
    div_dys.push(areas.palette_search.y - areas.palette_tabs.y + 1);
    for dy in div_dys {
        let y = areas.palette_tabs.y + dy;
        f.render_widget(
            Paragraph::new(Line::from(vec![
                Span::styled("├", div_edge),
                Span::styled("─".repeat(w), div_run),
                Span::styled("┤", div_edge),
            ])),
            Rect::new(outer.x, y, outer.width, 1),
        );
    }
    // Glyph-category stepper (Glyphs tab only): `◀ {category}` left, `▶`
    // right-aligned. Halves step the category; the row pushes search and the
    // grid down two rows while active.
    if areas.palette_groups.height > 0 {
        let gw = areas.palette_groups.width as usize;
        let name = GLYPH_CATEGORIES
            .get(app.glyph_category)
            .copied()
            .unwrap_or("All");
        // `◀ {name} ▶` — truncate the name so the right arrow always fits.
        let reserved = disp_w("◀") + 1 + 1 + disp_w("▶");
        let shown = truncate_ellipsis(name, gw.saturating_sub(reserved));
        let pad = " ".repeat(gw.saturating_sub(disp_w("◀") + 1 + disp_w(&shown) + disp_w("▶")));
        f.render_widget(
            Paragraph::new(Line::from(vec![
                Span::styled("◀", Style::default().fg(tool_var(t, "light_foreground"))),
                Span::styled(
                    format!(" {shown}"),
                    Style::default().fg(tool_var(t, "dark_foreground")),
                ),
                Span::styled(pad, Style::default().fg(tool_var(t, "dark_foreground"))),
                Span::styled("▶", Style::default().fg(tool_var(t, "light_foreground"))),
            ])),
            areas.palette_groups,
        );
    }
    // Search row: magnifier + `search...` placeholder in selection when
    // empty and unfocused; query + caret when focused, query + counts
    // otherwise.
    {
        let w = areas.palette_search.width as usize;
        let shown = app.palette_visible().len();
        let total = app.palette_total();
        let icon = Style::default().fg(tool_var(t, "accent"));
        let query = Style::default().fg(tool_var(t, "foreground"));
        let secondary = Style::default().fg(tool_var(t, "dark_foreground"));
        let placeholder = Style::default().fg(tool_var(t, "selection"));
        let spans = if app.search_focused {
            vec![
                Span::styled(" ", icon),
                Span::styled(app.palette_search.clone(), query),
                Span::styled("█", icon),
                Span::styled(format!(" {shown}/{total}"), secondary),
            ]
        } else if app.palette_search.is_empty() {
            // The magnifier stays even when the field is empty.
            vec![
                Span::styled(" ", icon),
                Span::styled("search...", placeholder),
                Span::styled(format!(" {total}"), placeholder),
            ]
        } else {
            vec![
                Span::styled(" ", icon),
                Span::styled(app.palette_search.clone(), query),
                Span::styled(format!(" {shown}/{total}"), secondary),
            ]
        };
        // Truncate to the row width by dropping tail spans first (count last).
        let mut line = Line::from(spans);
        let mut width: usize = line.spans.iter().map(|s| disp_w(&s.content)).sum();
        while width > w && line.spans.len() > 1 {
            if let Some(last) = line.spans.pop() {
                width -= disp_w(&last.content);
            }
        }
        f.render_widget(Paragraph::new(line), areas.palette_search);
    }
    // Grid: 1-cell left pad, content slots, then the persistent
    // scrollbar column (room for ends at gh >= 2). The bar always
    // shows: ▲▼ ends, ┃ thumb (proportional on overflow, full-track
    // while everything fits), │ track. Without room the last-slot arrows
    // still page (see `hit_palette_scroll`).
    let items = app.palette_visible();
    let no_match = items.is_empty() && !app.palette_search.is_empty();
    let cols = palette_grid_cols(areas);
    let gh = areas.palette_grid.height as usize;
    let gw = areas.palette_grid.width as usize;
    let scroll = palette_scroll_clamped(areas, app);
    let (up, down) = palette_scroll_hint(areas, app);
    let down_row_only = down && !(gh == 1 && up);
    let bar = palette_bar_geom(areas, app);
    // Scrollbar roles, same as the colors/layers panels.
    let bar_on = Style::default().fg(tool_var(t, "light_foreground"));
    let bar_off = Style::default().fg(tool_var(t, "selection"));
    let no_match_style = Style::default().fg(tool_var(t, "dark_foreground"));
    let item_style = Style::default().fg(tool_var(t, "foreground"));
    // Selected char: accent block, like the active tool-rail row.
    let active_style = Style::default()
        .bg(t.accent)
        .fg(tool_var(t, "background"))
        .add_modifier(Modifier::BOLD);
    let mut lines: Vec<Line> = Vec::new();
    for r in 0..gh {
        if no_match && r == 0 {
            lines.push(Line::from(vec![Span::styled(" no match", no_match_style)]));
            continue;
        }
        let mut spans: Vec<Span> = Vec::new();
        spans.push(Span::styled(" ", item_style));
        let mut used = 1usize;
        if gh >= 2 {
            // Persistent bar: content slots, padding, then the bar cell.
            for c in 0..cols {
                let idx = (scroll + r) * cols + c;
                if idx >= items.len() {
                    break;
                }
                let style = if items[idx] == app.ch {
                    active_style
                } else {
                    item_style
                };
                // Each char in a 2-wide cell so clicks map 1:1.
                spans.push(Span::styled(format!("{:<2}", items[idx]), style));
                used += 2;
            }
            while used + 1 < gw {
                spans.push(Span::styled(" ", item_style));
                used += 1;
            }
            let (cell, active) = bar_cell(r, gh, bar);
            if gw > 0 {
                spans.push(Span::styled(cell, if active { bar_on } else { bar_off }));
            }
        } else {
            // No room for a bar: last-slot arrows when hinted.
            let arrow_row = (up && r == 0) || (down_row_only && r == gh - 1);
            for c in 0..cols {
                if arrow_row && c + 1 == cols {
                    spans.push(Span::styled(if up && r == 0 { "▲ " } else { "▼ " }, bar_on));
                    continue;
                }
                let idx = (scroll + r) * cols + c;
                if idx >= items.len() {
                    // Partial last row: pad the empty slot so a
                    // trailing arrow slot still renders (breaking
                    // here would swallow it).
                    spans.push(Span::styled("  ", item_style));
                    continue;
                }
                let style = if items[idx] == app.ch {
                    active_style
                } else {
                    item_style
                };
                // Each char in a 2-wide cell so clicks map 1:1.
                spans.push(Span::styled(format!("{:<2}", items[idx]), style));
            }
        }
        lines.push(Line::from(spans));
    }
    f.render_widget(Paragraph::new(lines), areas.palette_grid);
    if areas.palette_name.height > 0 {
        let nw = areas.palette_name.width as usize;
        let title = crate::app::glyph_title(&app.ch);
        let shown = truncate_ellipsis(&title, nw.saturating_sub(1));
        f.render_widget(
            Paragraph::new(Line::from(Span::styled(
                format!(" {shown}"),
                Style::default().fg(tool_var(t, "foreground")),
            ))),
            areas.palette_name,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::ui::geometry::compute_layout_mode;
    use crate::ui::test_support::{
        harness, render_to_buf, render_to_buf_sized, screen_text,
    };

    #[test]
    fn palette_tabs_hit_and_render() {
        let (mut app, t) = harness();
        app.set_palette_tab(2); // Symbols: row 1, left half.
        let buf = render_to_buf(&mut app, &t);
        let areas = compute_layout_mode(Rect::new(0, 0, 80, 24), 3, 2, false);
        let row_text = |y: u16| -> String {
            (0..areas.palette_tabs.width)
                .map(|x| buf[(areas.palette_tabs.x + x, y)].symbol().to_string())
                .collect()
        };
        assert!(row_text(areas.palette_tabs.y).starts_with(" Basic"));
        assert!(row_text(areas.palette_tabs.y + 1).contains("Glyphs"));
        let active = &buf[(areas.palette_tabs.x, areas.palette_tabs.y + 1)];
        assert_eq!(active.bg, t.accent, "active tab block");
        // Hit mapping matches the halves; past the rows misses.
        let hit = |c: u16, r: u16| hit_palette_tab(&areas, c, r);
        let (tx, ty) = (areas.palette_tabs.x, areas.palette_tabs.y);
        let mid = tx + areas.palette_tabs.width / 2;
        assert_eq!(hit(tx + 1, ty), Some(0));
        assert_eq!(hit(mid + 1, ty), Some(1));
        assert_eq!(hit(tx + 1, ty + 1), Some(2));
        assert_eq!(hit(mid + 1, ty + 1), Some(3));
        assert_eq!(hit(tx + 1, ty + 2), None);
        // Search row: placeholder and magnifier; the whole row focuses search.
        assert!(hit_search_field(
            &areas,
            areas.palette_search.x,
            areas.palette_search.y
        ));
        let stext: String = (0..areas.palette_search.width)
            .map(|x| {
                buf[(areas.palette_search.x + x, areas.palette_search.y)]
                    .symbol()
                    .to_string()
            })
            .collect();
        assert!(stext.contains("search..."), "placeholder: {stext:?}");
    }

    #[test]
    fn palette_bar_maps_render_to_hits() {
        let (mut app, t) = harness();
        app.set_palette_tab(3); // Glyphs overflows every grid height.
        let areas = compute_layout_mode(Rect::new(0, 0, 80, 40), 3, 3, false);
        let gh = areas.palette_grid.height as usize;
        assert!(gh >= 3, "tall grid fits a bar");
        let cols = palette_grid_cols(&areas);
        let len = app.palette_visible().len();
        assert!(palette_bar_geom(&areas, &app).is_some(), "bar on overflow");
        let bar_x = areas.palette_grid.x + areas.palette_grid.width - 1;
        let first_y = areas.palette_grid.y;
        let last_y = first_y + areas.palette_grid.height - 1;
        let buf = render_to_buf_sized(&mut app, &t, 80, 40);
        assert_eq!(buf[(bar_x, first_y)].symbol(), "▲");
        assert_eq!(buf[(bar_x, last_y)].symbol(), "▼");
        assert_eq!(buf[(bar_x, first_y + 1)].symbol(), "┃", "thumb at top");
        // Ends step, the thumb is inert, the track steps toward the click.
        assert_eq!(hit_palette_scroll(&areas, &app, bar_x, first_y), Some(-1));
        assert_eq!(hit_palette_scroll(&areas, &app, bar_x, last_y), Some(1));
        assert_eq!(hit_palette_scroll(&areas, &app, bar_x, first_y + 1), None);
        assert_eq!(hit_palette_scroll(&areas, &app, bar_x, last_y - 1), Some(1));
        // Every content cell maps back to its item, past the left pad; the
        // bar column never picks.
        assert_eq!(hit_palette_grid(&areas, &app, bar_x, first_y + 1), None);
        for r in 0..gh {
            for c in 0..cols {
                let idx = (app.palette_scroll + r) * cols + c;
                if idx >= len {
                    break;
                }
                for dx in [0, 1] {
                    assert_eq!(
                        hit_palette_grid(
                            &areas,
                            &app,
                            areas.palette_grid.x + 1 + (c * 2) as u16 + dx,
                            areas.palette_grid.y + r as u16
                        ),
                        Some(idx),
                        "cell ({c},{r}) picks item {idx}"
                    );
                }
            }
        }
        // Scrolled to the bottom the thumb pins to the track end.
        app.scroll_palette(1_000_000, cols, gh);
        let max = len.div_ceil(cols).saturating_sub(gh);
        assert_eq!(app.palette_scroll, max, "scroll clamps");
        let buf = render_to_buf_sized(&mut app, &t, 80, 40);
        assert_eq!(buf[(bar_x, last_y - 1)].symbol(), "┃", "thumb pinned");
        assert_eq!(buf[(bar_x, first_y + 1)].symbol(), "│", "track above");
        assert_eq!(
            hit_palette_scroll(&areas, &app, bar_x, first_y + 1),
            Some(-1)
        );
    }

    #[test]
    fn palette_search_filters_and_empty_grid() {
        let (mut app, _) = harness();
        app.set_palette_tab(2);
        app.palette_search = "⇒".to_string();
        app.palette_scroll = 0;
        assert!(app.palette_visible().contains(&"⇒".to_string()));
        app.palette_search = "zzz-no-such-glyph".to_string();
        app.palette_scroll = 0;
        assert!(app.palette_visible().is_empty());
        let areas = compute_layout_mode(Rect::new(0, 0, 80, 24), 3, 3, false);
        assert_eq!(
            hit_palette_grid(&areas, &app, areas.palette_grid.x + 1, areas.palette_grid.y),
            None
        );
        assert_eq!(
            hit_palette_scroll(&areas, &app, areas.palette_grid.x, areas.palette_grid.y),
            None
        );
        let buf = render_to_buf(&mut app, &theme::defaults());
        assert!(screen_text(&buf).contains("no match"));
    }
}
