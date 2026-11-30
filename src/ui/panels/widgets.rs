//! Widgets panel: the style picker, the search row, category headers, kind
//! rows with a live mini preview, and the panel scrollbar. With exactly one
//! widget selected the same box becomes the Inspector (see
//! `panels/inspector.rs`).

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
use crate::ui::frame::{disp_w, paint_bar, panel_frame, tool_var, truncate_ellipsis, truncate_to};
use crate::ui::geometry::{
    clamp_scroll, contains, hit_bar, outer_of, scrollbar_geom, BarHit, LayoutAreas,
};

/// Style picker row (0), search row (1), divider (2), then the kind list.
const LIST_TOP: u16 = 3;
/// Kind-name column, leading space included (previews take the rest).
const NAME_W: usize = 10;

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

/// Content width of the kind list (inner width minus the scrollbar column
/// when visible). Shared by render and hit-testing.
pub fn widgets_content_w(areas: &LayoutAreas, app: &App) -> usize {
    let w = widgets_list_rect(areas).width as usize;
    let gh = widgets_list_visible(areas);
    let scroll = clamp_scroll(app.widgets_scroll, widgets_bar_total(app), gh);
    if scrollbar_geom(widgets_bar_total(app), scroll, gh).is_some() {
        w.saturating_sub(1)
    } else {
        w
    }
}

/// Map a click in the Widgets panel's kind list to its kind key.
pub fn hit_widgets(areas: &LayoutAreas, app: &App, col: u16, row: u16) -> Option<String> {
    let list = widgets_list_rect(areas);
    if !contains(list, col, row) {
        return None;
    }
    let rows = app.widgets_rows();
    let cw = widgets_content_w(areas, app);
    if col.saturating_sub(list.x) as usize >= cw {
        return None;
    }
    let scroll = clamp_scroll(app.widgets_scroll, rows.len(), widgets_list_visible(areas));
    let idx = scroll + (row - list.y) as usize;
    match rows.get(idx) {
        Some(WidgetsRow::Kind(kind)) => Some(kind.clone()),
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
        app.widgets_scroll,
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
    panel_frame(f, outer, "Widgets", false, t);
    render_style_picker(f, areas, app, t);
    render_search(f, areas, app, t);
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
    let rows = app.widgets_rows();
    let scroll = clamp_scroll(app.widgets_scroll, rows.len(), gh);
    let cw = widgets_content_w(areas, app);
    let name_w = NAME_W.min(cw.saturating_sub(2));
    let preview_w = cw.saturating_sub(name_w + 2);
    let armed = app.pending_widget.as_deref();
    let kind_style = Style::default().fg(tool_var(t, "foreground"));
    let header_style = Style::default().fg(tool_var(t, "dark_foreground"));
    let block_fill = Style::default()
        .fg(tool_var(t, "background"))
        .bg(t.accent);
    let mut lines: Vec<Line> = Vec::new();
    if rows.is_empty() {
        lines.push(Line::from(Span::styled(
            " no match",
            Style::default().fg(tool_var(t, "dark_foreground")),
        )));
    }
    let visible_rows = if rows.is_empty() { 0 } else { gh };
    for r in 0..visible_rows {
        let Some(row) = rows.get(scroll + r) else {
            lines.push(Line::from(""));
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
            WidgetsRow::Kind(kind) => {
                let is_armed = armed == Some(kind.as_str());
                let label = widgets::freeform::name_of(kind).unwrap_or(kind);
                let name = truncate_ellipsis(&format!(" {label}"), name_w);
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
                let used = disp_w(&name);
                let mut line = Line::from(Span::styled(name, kind_style));
                let mut current = used;
                if preview_w > 0 {
                    line.spans.push(Span::styled(" ", Style::default()));
                    line.spans.extend(preview_spans(
                        kind,
                        preview_w as u32,
                        app.current_style(),
                        t,
                    ));
                    current += 1 + preview_w;
                }
                if current < cw {
                    line.spans
                        .push(Span::styled(" ".repeat(cw - current), Style::default()));
                }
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
    f.render_widget(Paragraph::new(lines), list);
}

/// One-row live preview of a widget at its default props in `style`, clipped
/// to `w`.
fn preview_spans(
    kind: &str,
    w: u32,
    style: &widgets::Style,
    t: &theme::Theme,
) -> Vec<Span<'static>> {
    let props = match style.freeform(kind) {
        Some(def) => def.default_props(),
        None => widgets::default_props(kind),
    };
    let cells = widgets::cells_for_style(kind, w, 1, &props, style);
    let mut grid: Vec<Option<Cell>> = vec![None; w as usize];
    for ((x, y), cell) in cells {
        if y == 0 && x >= 0 && (x as u32) < w {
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
    panel_frame(f, outer, "Slots", false, t);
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
            truncate_ellipsis(&format!(" {}", sample.kind), w.saturating_sub(4)),
            format!("{} ", app.template_slot_rows().len()),
        ),
        None => (truncate_ellipsis(&format!(" {style_name}"), w.saturating_sub(4)), String::new()),
    };
    let used = disp_w(&title);
    let count = if used + disp_w(&count) <= w {
        count
    } else {
        String::new()
    };
    let pad = w.saturating_sub(used + disp_w(&count));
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
                truncate_to(&readout.slot.clone().unwrap(), w.saturating_sub(1)),
                value,
            ));
        }
        Some(_) => {
            slot_line.push(Span::styled("text content", dim));
        }
        None => {
            slot_line.push(Span::styled(
                truncate_to("move over a sample", w.saturating_sub(1)),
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
    lines.push(Line::from(role_line));
    // Remaining rows: the sample's slot list (its current glyph + slot).
    let list_h = gh.saturating_sub(3);
    let rows = app.template_slot_rows();
    let scroll = clamp_scroll(app.template_scroll, rows.len(), list_h);
    let hovered = readout.as_ref().and_then(|r| r.slot.clone());
    for r in 0..list_h {
        let Some((slot, glyph, role)) = rows.get(scroll + r) else {
            lines.push(Line::from(""));
            continue;
        };
        let compact = slot.strip_prefix("border.").unwrap_or(slot);
        let role = role.clone().unwrap_or_else(|| "-".to_string());
        // Glyph + slot left, role right when the row has the room; a border
        // slot falls back to its last segment (`tl`) to keep the role.
        let tail = compact.rsplit('.').next().unwrap_or(compact);
        let mut left = format!(" {glyph} {compact}");
        if disp_w(&left) + 1 + disp_w(&role) > w {
            let shorter = format!(" {glyph} {tail}");
            if disp_w(&shorter) + 1 + disp_w(&role) <= w {
                left = shorter;
            }
        }
        let show_role = disp_w(&left) + 1 + disp_w(&role) <= w;
        let name_style = if hovered.as_deref() == Some(slot.as_str()) {
            accent
        } else {
            body
        };
        let mut spans = vec![Span::styled(left.clone(), name_style)];
        let mut used = disp_w(&left);
        if show_role {
            let pad = w.saturating_sub(used + disp_w(&role));
            spans.push(Span::styled(" ".repeat(pad), Style::default()));
            used += pad;
            spans.push(Span::styled(role.clone(), dim));
            used += disp_w(&role);
        }
        if used < w {
            spans.push(Span::styled(" ".repeat(w - used), Style::default()));
        }
        lines.push(Line::from(spans));
    }
    f.render_widget(Paragraph::new(lines), areas.widget_rows);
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
        // The first list row is the Containers header; `window` follows.
        let list = widgets_list_rect(&areas);
        let cw = widgets_content_w(&areas, &app);
        assert_eq!(hit_widgets(&areas, &app, list.x + 2, list.y), None, "header");
        assert_eq!(
            hit_widgets(&areas, &app, list.x + 2, list.y + 1),
            Some("window".to_string())
        );
        assert_eq!(
            hit_widgets(&areas, &app, list.x + cw as u16 - 1, list.y + 1),
            Some("window".to_string()),
            "trailing cell still hits its row"
        );
        // Search row focuses on click (the style picker owns the row above).
        assert!(hit_widgets_search(
            &areas,
            areas.widget_rows.x,
            areas.widget_rows.y + 1
        ));
        // Armed row renders an accent block.
        app.arm_widget("window");
        let buf = render_to_buf(&mut app, &t);
        assert_eq!(buf[(list.x, list.y + 1)].bg, t.accent);
        // Wheel math clamps like the layers list.
        let total = widgets_bar_total(&app);
        let visible = widgets_list_visible(&areas);
        app.scroll_widgets(9999, total, visible);
        let max = total.saturating_sub(visible.max(1));
        assert_eq!(app.widgets_scroll, max);
        app.scroll_widgets(-9999, total, visible);
        assert_eq!(app.widgets_scroll, 0);
    }
}

