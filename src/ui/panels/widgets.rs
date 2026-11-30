//! Widgets panel: the stamp-kind rows, the armed-row highlight and the
//! panel scrollbar.

use ratatui::{
    style::Style,
    text::{Line, Span},
    widgets::Paragraph,
    Frame,
};

use omaframe::theme;

use crate::app::App;
use crate::ui::frame::{disp_w, paint_bar, panel_frame, tool_var, truncate_to};
use crate::ui::geometry::{
    contains, hit_bar, outer_of, scrollbar_geom, BarHit, LayoutAreas,
};

/// Widgets panel: stamp-kind rows from [`widget_kinds`], click to arm
/// (Shift keeps it armed for repeats — see [`App::arm_widget`]). The armed
/// row is a full-bleed accent block; the list scrolls under the same
/// overflow-only bar as the layers panel.
pub(crate) fn render_widgets_panel(
    f: &mut Frame,
    areas: &LayoutAreas,
    app: &App,
    t: &theme::Theme,
) {
    let outer = outer_of(areas.widget_rows);
    let w = areas.widget_rows.width as usize;
    if outer.height < 3 || w == 0 {
        return;
    }
    panel_frame(f, outer, "Widgets", false, t);
    let kinds = crate::app::widget_kinds();
    let total = kinds.len();
    let gh = areas.widget_rows.height as usize;
    let bar_here = scrollbar_geom(total, app.widgets_scroll, gh).is_some();
    let cw = if bar_here { w.saturating_sub(1) } else { w };
    // Clamp the window so a shrink never strands blank rows on screen.
    let scroll = app.widgets_scroll.min(total.saturating_sub(gh.max(1)));
    let mut lines: Vec<Line> = Vec::new();
    for r in 0..gh {
        let Some(kind) = kinds.get(scroll + r) else {
            lines.push(Line::from(""));
            continue;
        };
        let armed = app.pending_widget.as_deref() == Some(kind.as_str());
        if armed {
            let paint = Style::default().bg(t.accent).fg(tool_var(t, "background"));
            let filler = Style::default().fg(t.accent).bg(t.accent);
            let name = truncate_to(kind, cw.saturating_sub(2));
            let used = 2 + disp_w(&name);
            let mut spans = vec![
                Span::styled("  ".to_string(), filler),
                Span::styled(name, paint),
            ];
            if used < cw {
                spans.push(Span::styled(" ".repeat(cw - used), filler));
            }
            lines.push(Line::from(spans));
            continue;
        }
        let text = truncate_to(&format!("  {kind}"), cw);
        let used = disp_w(&text);
        let mut line = Line::from(vec![Span::styled(
            text,
            Style::default().fg(tool_var(t, "foreground")),
        )]);
        if used < cw {
            line.spans
                .push(Span::styled(" ".repeat(cw - used), Style::default()));
        }
        lines.push(line);
    }
    if bar_here {
        paint_bar(
            &mut lines,
            gh,
            scrollbar_geom(total, scroll, gh),
            Style::default().fg(tool_var(t, "light_foreground")),
            Style::default().fg(tool_var(t, "selection")),
        );
    }
    f.render_widget(Paragraph::new(lines), areas.widget_rows);
}

/// Map a click in the Widgets panel to a stamp-kind index (scroll
/// window aware). Bar-column clicks miss here (callers consult the bar
/// first, mirroring the other panels).
pub fn hit_widgets(
    areas: &LayoutAreas,
    n_kinds: usize,
    content_w: usize,
    scroll: usize,
    col: u16,
    row: u16,
) -> Option<usize> {
    if !contains(areas.widget_rows, col, row) {
        return None;
    }
    let off = col.saturating_sub(areas.widget_rows.x) as usize;
    if off >= content_w {
        return None;
    }
    let idx = scroll + (row - areas.widget_rows.y) as usize;
    if idx < n_kinds {
        Some(idx)
    } else {
        None
    }
}

/// Content width of the Widgets panel (inner width minus the scrollbar
/// column when visible). Shared by render and hit-testing.
pub fn widgets_content_w(areas: &LayoutAreas, n_kinds: usize, scroll: usize) -> usize {
    let w = areas.widget_rows.width as usize;
    let gh = areas.widget_rows.height as usize;
    if scrollbar_geom(n_kinds, scroll, gh).is_some() {
        w.saturating_sub(1)
    } else {
        w
    }
}

/// Widgets-panel scrollbar clicks.
pub fn hit_widgets_bar(
    areas: &LayoutAreas,
    n_kinds: usize,
    scroll: usize,
    col: u16,
    row: u16,
) -> Option<BarHit> {
    hit_bar(areas.widget_rows, n_kinds, scroll, col, row)
}

pub fn over_widgets(areas: &LayoutAreas, col: u16, row: u16) -> bool {
    contains(areas.widget_rows, col, row)
}

#[cfg(test)]
mod tests {
    use super::*;

    use ratatui::layout::Rect;

    use crate::ui::geometry::compute_layout;
    use crate::ui::test_support::{harness, render_to_buf, screen_text};

    #[test]
    fn widgets_panel_arms_and_scrolls() {
        use crate::app::widget_kinds;
        let (mut app, t) = harness();
        let kinds = widget_kinds();
        let buf = render_to_buf(&mut app, &t);
        let areas = compute_layout(Rect::new(0, 0, 80, 24), 3, app.palette_tab);
        let screen = screen_text(&buf);
        assert!(screen.contains("╭─┐Widgets┌"), "frame:\n{screen}");
        assert!(screen.contains("window"), "kinds render:\n{screen}");
        let n = kinds.len();
        let cw = widgets_content_w(&areas, n, 0);
        let y0 = areas.widget_rows.y;
        assert_eq!(
            hit_widgets(&areas, n, cw, 0, areas.widget_rows.x + 2, y0),
            Some(0)
        );
        assert_eq!(
            hit_widgets(&areas, n, cw, 0, areas.widget_rows.x + cw as u16 - 1, y0),
            Some(0),
            "trailing spacer still hits its row"
        );
        // Armed row renders an accent block.
        app.arm_widget("window");
        let buf = render_to_buf(&mut app, &t);
        assert_eq!(buf[(areas.widget_rows.x, y0)].bg, t.accent);
        // Wheel math clamps like the layers list.
        app.scroll_widgets(9999, n, areas.widget_rows.height as usize);
        let max = n.saturating_sub((areas.widget_rows.height as usize).max(1));
        assert_eq!(app.widgets_scroll, max);
        app.scroll_widgets(-9999, n, areas.widget_rows.height as usize);
        assert_eq!(app.widgets_scroll, 0);
    }
}
