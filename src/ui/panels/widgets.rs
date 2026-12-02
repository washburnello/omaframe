//! Widgets panel: the style picker, the search row, category headers, entry
//! titles over a live snippet of each kind, entry dividers and the panel
//! scrollbar. With exactly one widget selected the same box becomes the
//! Inspector (see `panels/inspector.rs`).

use ratatui::{
    layout::Rect,
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::Paragraph,
    Frame,
};

use omaframe::model::Cell;
use omaframe::theme;
use omaframe::widgets;

use crate::app::{App, StyleEditKind, WidgetsRow};
use crate::ui::frame::{
    clip_spans, disp_w, divider_over_bar, draw_scrollbar, panel_frame, tool_var,
    truncate_ellipsis, truncate_to, BarInk,
};
use crate::ui::geometry::{
    clamp_scroll, contains, hit_bar, outer_of, LayoutAreas, BarHit,
};

/// Style picker row (0), search row (1), divider (2), then the kind list.
const LIST_TOP: u16 = 3;
/// Slot panel readout rows (0-2), then its slot list.
const SLOTS_HEADER_ROWS: u16 = 3;

/// Which part of the style picker row a click hit.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum StylePickHit {
    Prev,
    Next,
    Browse,
}

/// Inner rect of the kind list, below the picker, search row and divider.
pub fn widgets_list_rect(areas: &LayoutAreas) -> Rect {
    Rect::new(
        areas.widget_rows.x,
        areas.widget_rows.y.saturating_add(LIST_TOP),
        areas.widget_rows.width,
        areas.widget_rows.height.saturating_sub(LIST_TOP),
    )
}

/// Visible list rows (the search row and divider are chrome).
pub fn widgets_list_visible(areas: &LayoutAreas) -> usize {
    areas.widget_rows.height.saturating_sub(LIST_TOP) as usize
}

/// Scrollbar cells for the kind list.
pub fn widgets_bar_total(app: &App) -> usize {
    app.widgets_rows().len()
}

/// Content width of the kind list: the inner width minus the reserved
/// scrollbar column. Shared by render and hit-testing.
pub fn widgets_content_w(areas: &LayoutAreas, _app: &App) -> usize {
    (widgets_list_rect(areas).width as usize).saturating_sub(1)
}

/// List offset the scrollbar draws from: the same normalized window start the
/// renderer and the row map use.
pub fn widgets_bar_start(areas: &LayoutAreas, app: &App) -> usize {
    app.widgets_window(widgets_list_visible(areas)).start
}

/// Map a click in the Widgets panel's kind list to its kind key.
pub fn hit_widgets(areas: &LayoutAreas, app: &App, col: u16, row: u16) -> Option<String> {
    let list = widgets_list_rect(areas);
    if !contains(list, col, row) {
        return None;
    }
    let window = app.widgets_window(widgets_list_visible(areas));
    let cw = widgets_content_w(areas, app);
    if col.saturating_sub(list.x) as usize >= cw {
        return None;
    }
    let idx = window.start + (row - list.y) as usize;
    match window.rows.get(idx) {
        Some(WidgetsRow::Kind(kind) | WidgetsRow::Snippet(kind, _)) => Some(kind.clone()),
        _ => None,
    }
}

/// Search-field click (every state): focuses the filter for typing.
pub fn hit_widgets_search(areas: &LayoutAreas, col: u16, row: u16) -> bool {
    let search = Rect::new(
        areas.widget_rows.x,
        areas.widget_rows.y.saturating_add(1),
        areas.widget_rows.width,
        1,
    );
    contains(search, col, row)
}

/// Style-picker row click: `◂` steps back, `▸` steps forward, the name (and
/// the right-hand grid affordance) opens the widget browser.
pub fn hit_style_picker(areas: &LayoutAreas, col: u16, row: u16) -> Option<StylePickHit> {
    let w = areas.widget_rows.width;
    if w == 0 || row != areas.widget_rows.y {
        return None;
    }
    let off = col.saturating_sub(areas.widget_rows.x);
    if off >= w {
        return None;
    }
    if off == 0 {
        return Some(StylePickHit::Prev);
    }
    if w >= 4 && off + 3 == w {
        return Some(StylePickHit::Next);
    }
    Some(StylePickHit::Browse)
}

/// Widgets-list scrollbar clicks.
pub fn hit_widgets_bar(areas: &LayoutAreas, app: &App, col: u16, row: u16) -> Option<BarHit> {
    hit_bar(
        widgets_list_rect(areas),
        widgets_bar_total(app),
        widgets_bar_start(areas, app),
        col,
        row,
    )
}

pub fn over_widgets(areas: &LayoutAreas, col: u16, row: u16) -> bool {
    contains(areas.widget_rows, col, row)
}

pub(crate) fn render_widgets_panel(
    f: &mut Frame,
    areas: &LayoutAreas,
    app: &App,
    t: &theme::Theme,
) {
    if app.builder.is_some() {
        super::builder::render_builder(f, areas, app, t);
        return;
    }
    if app.template.is_some() {
        render_slots(f, areas, app, t);
        return;
    }
    if app.inspected_widget_id().is_some() {
        super::inspector::render_inspector(f, areas, app, t);
        return;
    }
    let outer = outer_of(areas.widget_rows);
    let w = areas.widget_rows.width as usize;
    if outer.height < 3 || w == 0 {
        return;
    }
    panel_frame(f, outer, "Widgets", t);
    let inner_h = areas.widget_rows.height;
    if inner_h == 0 {
        return;
    }
    render_style_picker(f, areas, app, t);
    if inner_h < 2 {
        return;
    }
    render_search(f, areas, app, t);
    if inner_h < 3 {
        return;
    }
    // Divider under the search row, same language as the palette column.
    let edge = Style::default().fg(tool_var(t, "yellow"));
    f.render_widget(
        Paragraph::new(Line::from(vec![
            Span::styled("├", edge),
            Span::styled(
                "─".repeat(outer.width.saturating_sub(2) as usize),
                Style::default().fg(tool_var(t, "selection")),
            ),
            Span::styled("┤", edge),
        ])),
        Rect::new(
            outer.x,
            areas.widget_rows.y.saturating_add(2),
            outer.width,
            1,
        ),
    );
    render_list(f, areas, app, t);
}

/// Top row: the current style with cycle arrows and the browser affordance.
/// While a duplicate/rename is live the row becomes its inline editor.
fn render_style_picker(f: &mut Frame, areas: &LayoutAreas, app: &App, t: &theme::Theme) {
    let w = areas.widget_rows.width as usize;
    if w < 4 {
        return;
    }
    let name_style = Style::default().fg(tool_var(t, "foreground"));
    let edit_style = Style::default()
        .fg(tool_var(t, "background"))
        .bg(tool_var(t, "accent"))
        .add_modifier(Modifier::BOLD);
    let mut spans: Vec<Span> = Vec::new();
    if let Some(edit) = &app.style_edit {
        let label = match edit.kind {
            StyleEditKind::Duplicate => " dup ",
            StyleEditKind::Rename => " ren ",
        };
        let label_style = Style::default().fg(tool_var(t, "dark_foreground"));
        spans.push(Span::styled(label.to_string(), label_style));
        let mut used = disp_w(label);
        let room = w.saturating_sub(used + 2);
        let buffer = truncate_ellipsis(&edit.buffer, room);
        used += disp_w(&buffer);
        spans.push(Span::styled(buffer, name_style));
        if used < w {
            spans.push(Span::styled("█", edit_style));
            used += 1;
        }
        if used < w {
            spans.push(Span::styled(" ".repeat(w - used), Style::default()));
        }
        f.render_widget(
            Paragraph::new(Line::from(spans)),
            Rect::new(areas.widget_rows.x, areas.widget_rows.y, w as u16, 1),
        );
        return;
    }
    let arrow = Style::default().fg(tool_var(t, "light_foreground"));
    let browse = Style::default().fg(tool_var(t, "accent"));
    spans.push(Span::styled("◂", arrow));
    let name_room = w.saturating_sub(4);
    let name = truncate_ellipsis(&format!(" {}", app.widget_style), name_room);
    spans.push(Span::styled(name.clone(), name_style));
    let cur = 1 + disp_w(&name);
    if cur < w.saturating_sub(3) {
        spans.push(Span::styled(
            " ".repeat(w.saturating_sub(3) - cur),
            Style::default(),
        ));
    }
    spans.push(Span::styled("▸", arrow));
    spans.push(Span::styled(" ▦", browse));
    f.render_widget(
        Paragraph::new(Line::from(spans)),
        Rect::new(areas.widget_rows.x, areas.widget_rows.y, w as u16, 1),
    );
}

/// Search row: magnifier + query/caret or placeholder, plus the match count.
fn render_search(f: &mut Frame, areas: &LayoutAreas, app: &App, t: &theme::Theme) {
    let w = areas.widget_rows.width as usize;
    let total = app.widgets_rows().iter().filter(|r| matches!(r, WidgetsRow::Kind(_))).count();
    let icon = Style::default().fg(tool_var(t, "accent"));
    let query = Style::default().fg(tool_var(t, "foreground"));
    let secondary = Style::default().fg(tool_var(t, "dark_foreground"));
    let placeholder = Style::default().fg(tool_var(t, "selection"));
    let spans = if app.widgets_search_focused {
        vec![
            Span::styled(" ", icon),
            Span::styled(app.widgets_search.clone(), query),
            Span::styled("█", icon),
            Span::styled(format!(" {total}"), secondary),
        ]
    } else if app.widgets_search.is_empty() {
        vec![
            Span::styled(" ", icon),
            Span::styled("search...", placeholder),
            Span::styled(format!(" {total}"), placeholder),
        ]
    } else {
        vec![
            Span::styled(" ", icon),
            Span::styled(app.widgets_search.clone(), query),
            Span::styled(format!(" {total}"), secondary),
        ]
    };
    let mut line = Line::from(spans);
    let mut width: usize = line.spans.iter().map(|s| disp_w(&s.content)).sum();
    while width > w && line.spans.len() > 1 {
        if let Some(last) = line.spans.pop() {
            width -= disp_w(&last.content);
        }
    }
    f.render_widget(
        Paragraph::new(line),
        Rect::new(
            areas.widget_rows.x,
            areas.widget_rows.y.saturating_add(1),
            w as u16,
            1,
        ),
    );
}

fn render_list(f: &mut Frame, areas: &LayoutAreas, app: &App, t: &theme::Theme) {
    let list = widgets_list_rect(areas);
    let gh = list.height as usize;
    if gh == 0 {
        return;
    }
    let window = app.widgets_window(gh);
    let rows = window.rows;
    let scroll = window.start;
    let cw = widgets_content_w(areas, app);
    let armed = app.pending_widget.as_deref();    let hovered = app.widgets_hover.as_deref();
    let kind_style = Style::default().fg(tool_var(t, "foreground"));
    let hover_style = Style::default().fg(tool_var(t, "selection"));
    let header_style = Style::default().fg(tool_var(t, "dark_foreground"));
    let block_fill = Style::default()
        .fg(tool_var(t, "background"))
        .bg(t.accent);
    let mut lines: Vec<Line> = Vec::new();
    let mut dividers: Vec<u16> = Vec::new();
    if rows.is_empty() {
        lines.push(Line::from(Span::styled(
            truncate_to(" no match", cw),
            Style::default().fg(tool_var(t, "dark_foreground")),
        )));
    }
    let visible_rows = if rows.is_empty() { 0 } else { gh };
    for r in 0..visible_rows {
        let Some(row) = rows.get(scroll + r) else {
            lines.push(Line::from(Span::styled(
                " ".repeat(cw),
                Style::default(),
            )));
            continue;
        };
        match row {
            WidgetsRow::Header(name) => {
                let text = truncate_to(&format!(" ~{name}~"), cw);
                let used = disp_w(&text);
                let mut line = Line::from(Span::styled(text, header_style));
                if used < cw {
                    line.spans
                        .push(Span::styled(" ".repeat(cw - used), Style::default()));
                }
                lines.push(line);
            }
            WidgetsRow::Divider => {
                dividers.push(list.y + r as u16);
                lines.push(Line::from(""));
            }
            WidgetsRow::Kind(kind) => {
                let is_armed = armed == Some(kind.as_str());
                let label = widgets::freeform::name_of(kind).unwrap_or(kind);
                let name = truncate_ellipsis(&format!(" {label}"), cw);
                if is_armed {
                    let used = disp_w(&name);
                    let mut spans = vec![Span::styled(name, block_fill)];
                    if used < cw {
                        spans.push(Span::styled(
                            " ".repeat(cw - used),
                            Style::default().fg(tool_var(t, "background")).bg(t.accent),
                        ));
                    }
                    lines.push(Line::from(spans));
                    continue;
                }
                let style = if hovered == Some(kind.as_str()) {
                    hover_style
                } else {
                    kind_style
                };
                let used = disp_w(&name);
                let mut line = Line::from(Span::styled(name, style));
                if used < cw {
                    line.spans
                        .push(Span::styled(" ".repeat(cw - used), Style::default()));
                }
                lines.push(line);
            }
            WidgetsRow::Snippet(kind, snip_row) => {
                let w = app.widget_snippet_w(kind, cw);
                let h = app.widget_snippet_h(kind) as u32;
                let mut spans = snippet_spans(
                    kind,
                    w,
                    h,
                    *snip_row,
                    app.current_style(),
                    app.preview_anim(),
                    t,
                );
                if (w as usize) < cw {
                    spans.push(Span::styled(" ".repeat(cw - w as usize), Style::default()));
                }
                lines.push(Line::from(spans));
            }
        }
    }
    f.render_widget(Paragraph::new(lines), list);
    // Entry dividers join the left border and stop at the scrollbar column;
    // the bar paints over that cell last.
    let outer = outer_of(areas.widget_rows);
    if outer.width >= 2 {
        let edge = Style::default().fg(tool_var(t, "yellow"));
        let run = Style::default().fg(tool_var(t, "selection"));
        for y in dividers {
            divider_over_bar(f, outer, y, cw, edge, run);
        }
    }
    draw_scrollbar(f, list, rows.len(), scroll, &BarInk::panel(t));
}

/// One snippet row of `kind` rendered at `w × h` in `style` on the panel's
/// preview clock, resolved against the live theme.
#[allow(clippy::too_many_arguments)]
fn snippet_spans(
    kind: &str,
    w: u32,
    h: u32,
    row: u16,
    style: &widgets::Style,
    anim: Option<widgets::Anim>,
    t: &theme::Theme,
) -> Vec<Span<'static>> {
    let props = match style.freeform(kind) {
        Some(def) => def.default_props(),
        None => widgets::default_props(kind),
    };
    let cells = widgets::cells_for_style_anim(kind, w, h, &props, style, anim);
    let mut grid: Vec<Option<Cell>> = vec![None; w as usize];
    for ((x, y), cell) in cells {
        if y == row as i32 && x >= 0 && (x as u32) < w {
            grid[x as usize] = Some(cell);
        }
    }
    let mut spans = Vec::new();
    let mut skip = 0usize;
    for (x, cell) in grid.into_iter().enumerate() {
        if skip > 0 {
            skip -= 1;
            continue;
        }
        match cell {
            Some(cell) => {
                let cw = cell.width().max(1);
                let mut style = Style::default().fg(theme::resolve(cell.fg, t));
                if let Some(bg) = &cell.bg {
                    style = style.bg(theme::resolve(bg, t));
                }
                if cell.bold {
                    style = style.add_modifier(Modifier::BOLD);
                }
                if cell.italic {
                    style = style.add_modifier(Modifier::ITALIC);
                }
                spans.push(Span::styled(cell.ch, style));
                if x + cw <= w as usize {
                    skip = cw - 1;
                }
            }
            None => spans.push(Span::styled(" ", Style::default())),
        }
    }
    spans
}

/// Inner rect of the slot panel's scrolling list, below the three readout
/// rows.
pub fn template_list_rect(areas: &LayoutAreas) -> Rect {
    let top = SLOTS_HEADER_ROWS.min(areas.widget_rows.height);
    Rect::new(
        areas.widget_rows.x,
        areas.widget_rows.y.saturating_add(top),
        areas.widget_rows.width,
        areas.widget_rows.height.saturating_sub(top),
    )
}

/// Slot-panel scrollbar clicks over its list sub-rect.
pub fn hit_template_bar(
    areas: &LayoutAreas,
    app: &App,
    col: u16,
    row: u16,
) -> Option<BarHit> {
    let (rect, total, scroll) = template_bar(areas, app);
    hit_bar(rect, total, scroll, col, row)
}

/// Bar rect, total slot rows and scroll offset of the slot panel's list.
pub fn template_bar(areas: &LayoutAreas, app: &App) -> (Rect, usize, usize) {
    (
        template_list_rect(areas),
        app.template_slot_rows().len(),
        app.template_scroll,
    )
}

/// Template mode's box: the cell under the pointer/cursor on a sample, and
/// the sample's slot list. Read-only — the canvas is the editor while a
/// template is open.
pub(crate) fn render_slots(f: &mut Frame, areas: &LayoutAreas, app: &App, t: &theme::Theme) {
    let outer = outer_of(areas.widget_rows);
    let w = areas.widget_rows.width as usize;
    let gh = areas.widget_rows.height as usize;
    if outer.height < 3 || w == 0 {
        return;
    }
    panel_frame(f, outer, "Slots", t);
    let cw = w.saturating_sub(1);
    let accent = Style::default()
        .fg(tool_var(t, "accent"))
        .add_modifier(Modifier::BOLD);
    let body = Style::default().fg(tool_var(t, "foreground"));
    let value = Style::default().fg(tool_var(t, "light_foreground"));
    let dim = Style::default().fg(tool_var(t, "dark_foreground"));
    let readout = app.template_readout();
    let sample = app.template_panel_sample();
    let style_name = app
        .template
        .as_ref()
        .map(|t| t.style.clone())
        .unwrap_or_default();
    let mut lines: Vec<Line> = Vec::new();
    // Row 0: the sample under the pointer (or the first one).
    let (title, count) = match sample {
        Some(sample) => (
            truncate_ellipsis(&format!(" {}", sample.kind), cw.saturating_sub(4)),
            format!("{} ", app.template_slot_rows().len()),
        ),
        None => (truncate_ellipsis(&format!(" {style_name}"), cw.saturating_sub(4)), String::new()),
    };
    let used = disp_w(&title);
    let count = if used + disp_w(&count) <= cw {
        count
    } else {
        String::new()
    };
    let pad = cw.saturating_sub(used + disp_w(&count));
    lines.push(Line::from(vec![
        Span::styled(title, accent),
        Span::styled(" ".repeat(pad), Style::default()),
        Span::styled(count, dim),
    ]));
    // Rows 1-2: the hovered cell's slot, glyph and roles.
    let mut slot_line = vec![Span::styled(" ", Style::default())];
    match &readout {
        Some(readout) if readout.slot.is_some() => {
            slot_line.push(Span::styled(
                truncate_to(&readout.slot.clone().unwrap(), cw.saturating_sub(1)),
                value,
            ));
        }
        Some(_) => {
            slot_line.push(Span::styled("text content", dim));
        }
        None => {
            slot_line.push(Span::styled(
                truncate_to("move over a sample", cw.saturating_sub(1)),
                dim,
            ));
        }
    }
    lines.push(Line::from(slot_line));
    let mut role_line = vec![Span::styled(" ", Style::default())];
    if let Some(readout) = &readout {
        if let Some(glyph) = &readout.glyph {
            role_line.push(Span::styled(format!("{glyph} "), value));
        }
        let role = readout.fg_role.clone().unwrap_or_else(|| "ink".to_string());
        role_line.push(Span::styled(truncate_to(&role, 8), body));
        if let Some(bg) = &readout.bg_role {
            role_line.push(Span::styled(" on ", dim));
            role_line.push(Span::styled(truncate_to(bg, 5), body));
        }
    }
    clip_spans(&mut role_line, cw);
    lines.push(Line::from(role_line));
    // Remaining rows: the sample's slot list (its current glyph + slot).
    let list_h = gh.saturating_sub(SLOTS_HEADER_ROWS as usize);
    let rows = app.template_slot_rows();
    let scroll = clamp_scroll(app.template_scroll, rows.len(), list_h);
    let hovered = readout.as_ref().and_then(|r| r.slot.clone());
    for r in 0..list_h {
        let Some((slot, glyph, role)) = rows.get(scroll + r) else {
            lines.push(Line::from(Span::styled(
                " ".repeat(cw),
                Style::default(),
            )));
            continue;
        };
        let compact = slot.strip_prefix("border.").unwrap_or(slot);
        let role = role.clone().unwrap_or_else(|| "-".to_string());
        // Glyph + slot left, role right when the row has the room; a border
        // slot falls back to its last segment (`tl`) to keep the role.
        let tail = compact.rsplit('.').next().unwrap_or(compact);
        let mut left = format!(" {glyph} {compact}");
        if disp_w(&left) + 1 + disp_w(&role) > cw {
            let shorter = format!(" {glyph} {tail}");
            if disp_w(&shorter) + 1 + disp_w(&role) <= cw {
                left = shorter;
            }
        }
        let show_role = disp_w(&left) + 1 + disp_w(&role) <= cw;
        let name_style = if hovered.as_deref() == Some(slot.as_str()) {
            accent
        } else {
            body
        };
        let mut spans = vec![Span::styled(left.clone(), name_style)];
        let mut used = disp_w(&left);
        if show_role {
            let pad = cw.saturating_sub(used + disp_w(&role));
            spans.push(Span::styled(" ".repeat(pad), Style::default()));
            used += pad;
            spans.push(Span::styled(role.clone(), dim));
            used += disp_w(&role);
        }
        if used < cw {
            spans.push(Span::styled(" ".repeat(cw - used), Style::default()));
        }
        lines.push(Line::from(spans));
    }
    f.render_widget(Paragraph::new(lines), areas.widget_rows);
    draw_scrollbar(
        f,
        template_list_rect(areas),
        rows.len(),
        scroll,
        &BarInk::panel(t),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    use ratatui::layout::Rect as TRect;

    use crate::ui::geometry::compute_layout_mode;
    use crate::ui::test_support::{harness, render_to_buf, screen_text};

    #[test]
    fn widgets_panel_arms_and_scrolls() {
        let (mut app, t) = harness();
        let buf = render_to_buf(&mut app, &t);
        let areas = compute_layout_mode(TRect::new(0, 0, 80, 24), 3, app.palette_tab, false);
        let screen = screen_text(&buf);
        assert!(screen.contains("╭─┐Widgets┌"), "frame:\n{screen}");
        assert!(screen.contains("~Containers~"), "headers:\n{screen}");
        // The first list row is the Containers header; `window` follows and
        // its snippet rows below still belong to its entry.
        let list = widgets_list_rect(&areas);
        let cw = widgets_content_w(&areas, &app);
        let rows = app.widgets_rows();
        assert!(matches!(rows[0], crate::app::WidgetsRow::Header(_)));
        assert_eq!(rows[1], crate::app::WidgetsRow::Kind("window".to_string()));
        assert_eq!(app.widget_snippet_h("window"), 4);
        assert_eq!(app.widget_snippet_h("tabs"), 1, "one-row kinds stay one row");
        assert_eq!(hit_widgets(&areas, &app, list.x + 2, list.y), None, "header");
        assert_eq!(
            hit_widgets(&areas, &app, list.x + 2, list.y + 1),
            Some("window".to_string())
        );
        assert_eq!(
            hit_widgets(&areas, &app, list.x + 2, list.y + 2),
            Some("window".to_string()),
            "snippet row is part of the entry"
        );
        assert_eq!(
            hit_widgets(&areas, &app, list.x + cw as u16 - 1, list.y + 2),
            Some("window".to_string()),
            "trailing cell still hits its entry"
        );
        // Entry dividers are chrome: they map to no entry and never double up.
        let tall = compute_layout_mode(TRect::new(0, 0, 120, 40), 3, app.palette_tab, false);
        let tall_list = widgets_list_rect(&tall);
        let tall_rows = app.widgets_rows();
        let div = tall_rows
            .iter()
            .position(|r| *r == crate::app::WidgetsRow::Divider)
            .expect("entry divider");
        assert!(div < tall_list.height as usize, "divider visible");
        assert_eq!(
            hit_widgets(&tall, &app, tall_list.x + 2, tall_list.y + div as u16),
            None
        );
        assert!(
            !tall_rows.windows(2).any(|w| w[0] == crate::app::WidgetsRow::Divider
                && w[1] == crate::app::WidgetsRow::Divider),
            "no doubled dividers"
        );
        // Search row focuses on click (the style picker owns the row above).
        assert!(hit_widgets_search(
            &areas,
            areas.widget_rows.x,
            areas.widget_rows.y + 1
        ));
        // Armed entry renders an accent block on its title row.
        app.arm_widget("window");
        let buf = render_to_buf(&mut app, &t);
        assert_eq!(buf[(list.x, list.y + 1)].bg, t.accent);
        // A window never opens on a divider, whichever path set the offset.
        app.set_widgets_scroll(div, tall_list.height as usize);
        assert_ne!(app.widgets_scroll, div, "divider offset steps past itself");
        // Wheel math clamps like the layers list, and the window never starts
        // on a divider while the last entry stays reachable.
        let total = widgets_bar_total(&app);
        let visible = widgets_list_visible(&areas);
        app.set_widgets_scroll(0, visible);
        app.scroll_widgets(9999, visible);
        let max = total.saturating_sub(visible.max(1));
        assert!(app.widgets_scroll >= max, "bottom reachable");
        assert!(app.widgets_scroll + visible >= total, "last row in the window");
        assert!(!matches!(
            app.widgets_rows().get(app.widgets_scroll),
            Some(crate::app::WidgetsRow::Divider)
        ));
        app.scroll_widgets(-9999, visible);
        assert_eq!(app.widgets_scroll, 0);
    }
}

