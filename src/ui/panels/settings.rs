//! Settings panel: replaces the canvas box while open. Sections on the left
//! and the selected section's rows on the right; narrow canvases turn the
//! section column into a wrapped tab strip. Every row is mouse-operable and
//! applied by `App` (see `crate::options`).

use ratatui::{
    layout::Rect,
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::Paragraph,
    Frame,
};

use omaframe::theme;

use crate::app::App;
use crate::options::{RowKind, SettingDef, SECTIONS};
use crate::ui::frame::{
    disp_w, draw_box, draw_scrollbar, fit_to, tool_var, tools_bottom, truncate_ellipsis,
    truncate_to, BarInk,
};
use crate::ui::geometry::{
    bar_column, clamp_scroll, contains, hit_bar, outer_of, BarHit, LayoutAreas,
};
use crate::ui::left_ellipsis;

/// Section column: ` Widgets ` plus one divider cell.
const SECTIONS_W: u16 = 9;
/// Below this inner width the column would leave too little room for a label
/// and its value, so the sections become a wrapped header tab strip.
const COLUMN_MIN_W: u16 = 48;
/// The `close` button in the top border.
const CLOSE: &str = "close";
/// Cells the top border spends outside the dash fill: `╭─┐Settings┌`, `┐close┌╮`.
const TOP_FIXED: usize = 3 + 8 + 1 + 1 + 5 + 1 + 1;

/// Resolved panel geometry: sections (column or tabs), the rows' scroll area
/// and the top-border close button. Render and hit-testing share it.
pub struct SettingsLayout {
    pub outer: Rect,
    pub inner: Rect,
    /// Section items: rows of the column, or tabs of the wrapped strip.
    pub sections: Vec<(usize, Rect)>,
    /// Section items are a left column (`true`) or a header tab strip.
    pub column: bool,
    /// Tab-strip rows (0 in column mode).
    pub tabs_h: u16,
    /// Rows area, scrollbar column included.
    pub rows: Rect,
    /// Top-border `close` cells (zero width when the panel is too narrow).
    pub close: Rect,
}

pub fn settings_layout(areas: &LayoutAreas) -> Option<SettingsLayout> {
    let inner = areas.canvas;
    if inner.width < 6 || inner.height < 3 {
        return None;
    }
    let outer = outer_of(inner);
    let close = close_rect(inner);
    if inner.width >= COLUMN_MIN_W {
        let sections = SECTIONS
            .iter()
            .enumerate()
            .take(inner.height as usize)
            .map(|(i, _)| {
                (
                    i,
                    Rect::new(inner.x, inner.y + i as u16, SECTIONS_W, 1),
                )
            })
            .collect();
        let rows = Rect::new(
            inner.x + SECTIONS_W + 1,
            inner.y,
            inner.width - SECTIONS_W - 1,
            inner.height,
        );
        return Some(SettingsLayout {
            outer,
            inner,
            sections,
            column: true,
            tabs_h: 0,
            rows,
            close,
        });
    }
    // Tab strip: two-cell prefix on every tab keeps the item widths stable
    // whichever section is active, and wrapping keeps every section reachable
    // by mouse on a narrow canvas.
    let max_rows = inner.height.saturating_sub(2).max(1);
    let mut sections = Vec::new();
    let (mut x, mut row) = (0u16, 0u16);
    for (i, title) in SECTIONS.iter().enumerate() {
        // `> Name ` (or `  Name `) plus a one-cell gap between tabs.
        let w = (3 + disp_w(title) as u16).min(inner.width);
        if x > 0 && x + w > inner.width {
            x = 0;
            row += 1;
        }
        if row >= max_rows {
            break;
        }
        sections.push((i, Rect::new(inner.x + x, inner.y + row, w, 1)));
        x += w;
    }
    let tabs_h = row + 1;
    let rows = Rect::new(
        inner.x,
        inner.y + tabs_h + 1,
        inner.width,
        inner.height.saturating_sub(tabs_h + 1),
    );
    if rows.height == 0 {
        return None;
    }
    Some(SettingsLayout {
        outer,
        inner,
        sections,
        column: false,
        tabs_h,
        rows,
        close,
    })
}

/// The `close` cells in the top border, right-aligned before the frame end.
fn close_rect(inner: Rect) -> Rect {
    let total = inner.width as usize + 2;
    if total < TOP_FIXED {
        return Rect::new(inner.x, inner.y.saturating_sub(1), 0, 1);
    }
    Rect::new(
        inner.x + inner.width - 6,
        inner.y.saturating_sub(1),
        CLOSE.len() as u16,
        1,
    )
}

pub fn hit_settings_close(layout: &SettingsLayout, col: u16, row: u16) -> bool {
    contains(layout.close, col, row)
}

/// Section item under the pointer (a column row or a tab).
pub fn hit_settings_section(layout: &SettingsLayout, col: u16, row: u16) -> Option<usize> {
    layout
        .sections
        .iter()
        .find(|(_, r)| contains(*r, col, row))
        .map(|(i, _)| *i)
}

/// The section's row under the pointer, if any. The scrollbar column never
/// maps to a row, so render and hit-testing agree.
pub fn hit_settings_row(
    areas: &LayoutAreas,
    app: &App,
    col: u16,
    row: u16,
) -> Option<&'static SettingDef> {
    let layout = settings_layout(areas)?;
    if !contains(layout.rows, col, row) || bar_column(layout.rows, col) {
        return None;
    }
    let defs = app.settings_rows();
    let visible = layout.rows.height as usize;
    let scroll = clamp_scroll(app.settings_scroll, defs.len(), visible);
    let idx = scroll + (row - layout.rows.y) as usize;
    defs.get(idx).copied()
}

/// Shared scrollbar hits over the rows area.
pub fn hit_settings_bar(areas: &LayoutAreas, app: &App, col: u16, row: u16) -> Option<BarHit> {
    let layout = settings_layout(areas)?;
    hit_bar(
        layout.rows,
        app.settings_rows().len(),
        app.settings_scroll,
        col,
        row,
    )
}

/// Top border: `╭─┐Settings┌──…──┐close┌╮` (the close word is the panel's exit).
fn settings_top(w: usize, t: &theme::Theme) -> Line<'static> {
    let edge = Style::default().fg(tool_var(t, "yellow"));
    let title = Style::default()
        .fg(tool_var(t, "light_foreground"))
        .add_modifier(Modifier::BOLD);
    let close = Style::default()
        .fg(tool_var(t, "accent"))
        .add_modifier(Modifier::BOLD);
    let total = w + 2;
    if total < TOP_FIXED {
        return Line::from(Span::styled(
            truncate_to("╭─┐Settings┌╮", total),
            edge,
        ));
    }
    let fill = total - TOP_FIXED;
    Line::from(vec![
        Span::styled("╭─┐", edge),
        Span::styled("Settings", title),
        Span::styled("┌", edge),
        Span::styled("─".repeat(fill), edge),
        Span::styled("┐", edge),
        Span::styled(CLOSE, close),
        Span::styled("┌", edge),
        Span::styled("╮", edge),
    ])
}

pub(crate) fn render_settings(f: &mut Frame, areas: &LayoutAreas, app: &App, t: &theme::Theme) {
    let Some(l) = settings_layout(areas) else {
        return;
    };
    let w = l.inner.width as usize;
    draw_box(
        f,
        l.outer,
        settings_top(w, t),
        Style::default().fg(tool_var(t, "yellow")),
        tools_bottom(w, t),
    );
    let edge = Style::default().fg(tool_var(t, "yellow"));
    let run = Style::default().fg(tool_var(t, "selection"));
    // Sections: the column (full-bleed accent on the active one) or the tab
    // strip (`> Name` on the active tab).
    let active_style = Style::default()
        .fg(tool_var(t, "background"))
        .bg(t.accent)
        .add_modifier(Modifier::BOLD);
    let idle_style = Style::default().fg(tool_var(t, "foreground"));
    for (i, r) in &l.sections {
        let active = *i == app.settings_section;
        let text = if l.column {
            fit_to(&format!(" {}", SECTIONS[*i]), r.width as usize)
        } else if active {
            fit_to(&format!("> {} ", SECTIONS[*i]), r.width as usize)
        } else {
            fit_to(&format!("  {} ", SECTIONS[*i]), r.width as usize)
        };
        let style = if active { active_style } else { idle_style };
        f.render_widget(
            Paragraph::new(Line::from(Span::styled(text, style))),
            *r,
        );
    }
    if l.column {
        // Column divider, matching the widget browser's left column.
        let x = l.inner.x + SECTIONS_W;
        let divider = Style::default().fg(tool_var(t, "lighter_background"));
        for y in l.inner.y..l.inner.y + l.inner.height {
            f.render_widget(
                Paragraph::new(Line::from(Span::styled("│", divider))),
                Rect::new(x, y, 1, 1),
            );
        }
    } else {
        // Divider under the tab strip across the whole inner width.
        let y = l.inner.y + l.tabs_h;
        f.render_widget(
            Paragraph::new(Line::from(vec![
                Span::styled("├", edge),
                Span::styled("─".repeat(w.saturating_sub(2)), run),
                Span::styled("┤", edge),
            ])),
            Rect::new(l.inner.x, y, l.inner.width, 1),
        );
    }
    // Rows: the scrollbar owns the last column, so content is one narrower.
    let defs = app.settings_rows();
    let visible = l.rows.height as usize;
    let scroll = clamp_scroll(app.settings_scroll, defs.len(), visible);
    let cw = l.rows.width.saturating_sub(1) as usize;
    let mut lines: Vec<Line> = Vec::with_capacity(visible);
    for r in 0..visible {
        let Some(def) = defs.get(scroll + r) else {
            lines.push(Line::from(Span::styled(" ".repeat(cw), Style::default())));
            continue;
        };
        lines.push(row_line(app, areas, def, cw, t));
    }
    f.render_widget(Paragraph::new(lines), Rect::new(l.rows.x, l.rows.y, cw as u16, l.rows.height));
    draw_scrollbar(f, l.rows, defs.len(), scroll, &BarInk::panel(t));
}

/// One row: ` {label}` left, the value right-aligned (the inline buffer
/// instead while its number is being edited). The value keeps its cells on a
/// narrow panel; the label elides first.
fn row_line(
    app: &App,
    areas: &LayoutAreas,
    def: &SettingDef,
    cw: usize,
    t: &theme::Theme,
) -> Line<'static> {
    let hovered = app.settings_hover == Some(def.id);
    let label_style = Style::default().fg(if hovered {
        t.accent
    } else {
        tool_var(t, "foreground")
    });
    if let Some(edit) = app.settings_edit.as_ref().filter(|e| e.id == def.id) {
        let block = Style::default()
            .fg(tool_var(t, "background"))
            .bg(t.accent)
            .add_modifier(Modifier::BOLD);
        let field = format!("{}█", edit.buffer);
        let field_w = disp_w(&field).min(cw.saturating_sub(2));
        let label = truncate_ellipsis(
            &format!(" {}", def.label),
            cw.saturating_sub(field_w + 1),
        );
        let label_w = disp_w(&label);
        let mut spans = vec![Span::styled(label, label_style)];
        spans.push(Span::styled(" ", Style::default()));
        spans.push(Span::styled(edit.buffer.clone(), block));
        spans.push(Span::styled("█", block));
        let used = label_w + 1 + field_w;
        if used < cw {
            spans.push(Span::styled(" ".repeat(cw - used), Style::default()));
        }
        return Line::from(spans);
    }
    let value = value_for(app, areas, def);
    let value_style = match def.kind {
        RowKind::Toggle if value == "on" => Style::default()
            .fg(t.accent)
            .add_modifier(Modifier::BOLD),
        RowKind::Toggle => Style::default().fg(tool_var(t, "dark_foreground")),
        RowKind::Action => Style::default()
            .fg(tool_var(t, "accent"))
            .add_modifier(Modifier::BOLD),
        RowKind::Info => Style::default().fg(tool_var(t, "dark_foreground")),
        _ => Style::default().fg(tool_var(t, "light_foreground")),
    };
    let text = match def.kind {
        RowKind::Toggle if value == "on" => "\u{F192}".to_string(),
        RowKind::Toggle => "\u{F10C}".to_string(),
        _ => value,
    };
    // The value keeps its full width when it can; otherwise the label keeps a
    // third of the row and both sides elide, so the state never disappears.
    let want = disp_w(&text);
    let label_nat = disp_w(&format!(" {}", def.label));
    let label_keep = label_nat
        .min(cw.saturating_sub(want + 2))
        .max(label_nat.min(cw / 3));
    let value_w = want.min(cw.saturating_sub(label_keep + 2).max(1));
    let value = match def.kind {
        // Read-only paths keep their deepest segment, like the File row.
        RowKind::Info if text.contains('/') => left_ellipsis(&text, value_w),
        _ => truncate_to(&text, value_w),
    };
    let label = truncate_ellipsis(
        &format!(" {}", def.label),
        cw.saturating_sub(value_w + 2),
    );
    let label_w = disp_w(&label);
    let pad = cw.saturating_sub(label_w + value_w + 1);
    Line::from(vec![
        Span::styled(label, label_style),
        Span::styled(" ".repeat(pad), Style::default()),
        Span::styled(value, value_style),
        Span::styled(" ", Style::default()),
    ])
}

/// Row value: option-backed rows come from the options, panel readouts from
/// the live layout, the rest from the app.
fn value_for(app: &App, areas: &LayoutAreas, def: &SettingDef) -> String {
    match def.id {
        "panel_left" => format!("{} cells", left_column_w(areas)),
        "panel_right" => format!("{} cells", right_column_w(areas)),
        "panel_split" => {
            let sizes = app.options.panel_sizes().resolved();
            let pct = |p: u16| (p + 5) / 10;
            format!(
                "{}% / {}% / {}%",
                pct(sizes.palette),
                pct(sizes.widgets),
                pct(sizes.layers)
            )
        }
        _ => app.settings_value(def.id),
    }
}

fn left_column_w(areas: &LayoutAreas) -> u16 {
    areas.left_edge.x.saturating_sub(areas.body.x) + 1
}

fn right_column_w(areas: &LayoutAreas) -> u16 {
    (areas.body.x + areas.body.width).saturating_sub(areas.right_edge.x)
}

#[cfg(test)]
mod tests {
    use ratatui::layout::Rect;

    use crate::ui::geometry::compute_layout_mode;
    use crate::ui::test_support::{harness, render_to_buf_sized, screen_text};

    #[test]
    fn settings_panel_renders_sections_rows_and_close() {
        let (mut app, t) = harness();
        app.open_options();
        let areas = compute_layout_mode(Rect::new(0, 0, 120, 40), 3, 3, false);
        let l = super::settings_layout(&areas).expect("panel fits");
        assert!(l.column, "wide canvas keeps the section column");
        assert_eq!(l.sections.len(), super::SECTIONS.len());
        // The close button and the section list both hit-map.
        assert!(super::hit_settings_close(&l, l.close.x + 1, l.close.y));
        assert_eq!(super::hit_settings_section(&l, l.sections[2].1.x + 2, l.sections[2].1.y), Some(2));
        // Rows of the selected section hit-map, the bar column does not.
        let first = super::hit_settings_row(&areas, &app, l.rows.x + 1, l.rows.y).expect("row 0");
        assert_eq!(first.id, "confirm_quit");
        let bar = l.rows.x + l.rows.width - 1;
        assert!(super::hit_settings_row(&areas, &app, bar, l.rows.y).is_none());
        let screen = screen_text(&render_to_buf_sized(&mut app, &t, 120, 40));
        assert!(screen.contains("Settings"), "title:\n{screen}");
        assert!(screen.contains("confirm quit when clean"), "row:\n{screen}");
        assert!(screen.contains("close"), "close:\n{screen}");
        // A narrow canvas turns the sections into a wrapped tab strip.
        let narrow = compute_layout_mode(Rect::new(0, 0, 80, 24), 3, 3, false);
        let n = super::settings_layout(&narrow).expect("tabs fit");
        assert!(!n.column);
        assert_eq!(n.sections.len(), super::SECTIONS.len());
    }
}
