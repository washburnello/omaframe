//! Menu bar: the action row in the top border of the center column.

use ratatui::{
    layout::Rect,
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::Paragraph,
    Frame,
};

use omaframe::theme;

use crate::app::App;
use crate::ui::frame::{disp_w, draw_box, tool_var, tools_bottom, truncate_to};
use crate::ui::geometry::{contains, outer_of, LayoutAreas, MENU_QUIT_TAIL, MENU_USED};

/// Menu bar actions (top border of the center column).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum MenuAction {
    New,
    Save,
    SaveAs,
    Load,
    Quit,
}

/// Map a click in the menu top border to New/Save/SaveAs/Load/Quit. Quit is
/// right-aligned and never overlaps the left-anchored items.
pub fn hit_menu(areas: &LayoutAreas, col: u16, row: u16) -> Option<MenuAction> {
    if contains(areas.menu_quit, col, row) {
        Some(MenuAction::Quit)
    } else if contains(areas.menu_new, col, row) {
        Some(MenuAction::New)
    } else if contains(areas.menu_save, col, row) {
        Some(MenuAction::Save)
    } else if contains(areas.menu_saveas, col, row) {
        Some(MenuAction::SaveAs)
    } else if contains(areas.menu_load, col, row) {
        Some(MenuAction::Load)
    } else {
        None
    }
}

/// Menu top border: the four actions sit in the border —
/// `╭─┐New┌─┐Save┌─┐SaveAs┌─┐Open┌──…──╮`, exactly `w + 2` cells. Write
/// actions carry accent, navigate actions foreground; `SaveAs` is two-tone
/// and `Load` renders as `Open` (matching the dialog confirm button). The
/// spans reproduce the [`compute_layout`] hit offsets exactly.
fn menu_top_line(t: &theme::Theme) -> Line<'static> {
    let edge = Style::default().fg(tool_var(t, "yellow"));
    let nav = Style::default()
        .fg(tool_var(t, "foreground"))
        .add_modifier(Modifier::BOLD);
    // The accent field directly, not the `accent` theme variable: the
    // variable falls back to the foreground on themes without the key.
    let write = Style::default().fg(t.accent).add_modifier(Modifier::BOLD);
    Line::from(vec![
        Span::styled("╭─┐", edge),
        Span::styled("New", nav),
        Span::styled("┌─┐", edge),
        Span::styled("Save", write),
        Span::styled("┌─┐", edge),
        Span::styled("Save", nav),
        Span::styled("As", write),
        Span::styled("┌─┐", edge),
        Span::styled("Open", nav),
        Span::styled("┌", edge),
    ])
}

pub(crate) fn render_menu(f: &mut Frame, areas: &LayoutAreas, app: &App, t: &theme::Theme) {
    let outer = outer_of(areas.menu_top);
    let w = areas.menu_top.width as usize;
    let mut line = menu_top_line(t);
    let edge = Style::default().fg(tool_var(t, "yellow"));
    let quit_hot = Style::default()
        .fg(tool_var(t, "muted"))
        .add_modifier(Modifier::BOLD);
    let quit_rest = Style::default()
        .fg(tool_var(t, "foreground"))
        .add_modifier(Modifier::BOLD);
    // The Quit tail renders only when it fits whole; narrow bars fall back to
    // fill + `╮`.
    if w + 2 >= MENU_USED + MENU_QUIT_TAIL {
        line.spans.push(Span::styled(
            "─".repeat(w + 2 - MENU_USED - MENU_QUIT_TAIL),
            edge,
        ));
        line.spans.push(Span::styled("┐", edge));
        line.spans.push(Span::styled("Q", quit_hot));
        line.spans.push(Span::styled("uit", quit_rest));
        line.spans.push(Span::styled("┌", edge));
        line.spans.push(Span::styled("─", edge));
        line.spans.push(Span::styled("╮", edge));
    } else if w + 2 > MENU_USED {
        line.spans
            .push(Span::styled("─".repeat(w + 2 - MENU_USED - 1) + "╮", edge));
    } else {
        line.spans.push(Span::styled("╮", edge));
    }
    debug_assert_eq!(
        MENU_USED,
        disp_w("╭─┐New┌─┐Save┌─┐SaveAs┌─┐Open┌"),
        "menu offsets drifted from compute_layout hit rects"
    );
    // File row: title-role label, truncated path, red dirty star.
    let budget = w.saturating_sub(8); // │␣File:(7) + ␣(1)
    let full = app.full_path_label();
    let (path, star) = match (app.dirty, full.strip_suffix('*')) {
        (true, Some(base)) => (truncate_to(base, budget.saturating_sub(1)), true),
        _ => (truncate_to(&full, budget), false),
    };
    let mut file_spans = vec![
        Span::styled("│ ", edge),
        Span::styled(
            "File",
            Style::default()
                .fg(tool_var(t, "light_foreground"))
                .add_modifier(Modifier::BOLD),
        ),
        Span::styled(":", Style::default().fg(tool_var(t, "muted"))),
        Span::styled(" ", edge),
        Span::styled(path, Style::default().fg(tool_var(t, "foreground"))),
    ];
    if star {
        file_spans.push(Span::styled(
            "*",
            Style::default()
                .fg(tool_var(t, "red"))
                .add_modifier(Modifier::BOLD),
        ));
    }
    f.render_widget(
        Paragraph::new(Line::from(file_spans)),
        Rect::new(outer.x, outer.y + 1, outer.width, 1),
    );
    draw_box(
        f,
        outer,
        line,
        Style::default().fg(tool_var(t, "yellow")),
        tools_bottom(w, t),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::ui::geometry::compute_layout_mode;
    use crate::ui::test_support::{harness, render_to_buf_sized};

    #[test]
    fn narrow_layout_clips_menu_and_still_renders() {
        let a = compute_layout_mode(Rect::new(0, 0, 60, 24), 3, 3, false);
        assert!(!a.too_small);
        let end = a.menu_top.x + a.menu_top.width;
        for r in [a.menu_new, a.menu_save, a.menu_saveas, a.menu_load] {
            assert!(r.x >= a.menu_top.x, "menu rect left of menu_top: {r:?}");
            assert!(r.x + r.width <= end, "menu rect overflows: {r:?}");
        }
        assert!(a.menu_top.width < 29, "test needs a narrow menu");
        assert_eq!(a.menu_load.width, 0, "Load clips away");
        assert_eq!(
            hit_menu(&a, a.menu_new.x, a.menu_new.y),
            Some(MenuAction::New)
        );
        let (mut app, t) = harness();
        let _ = render_to_buf_sized(&mut app, &t, 60, 24);
        // Wide bar: every label rect hit-maps back to its action.
        let wide = compute_layout_mode(Rect::new(0, 0, 80, 24), 3, 3, false);
        assert_eq!(wide.menu_quit.width, 4);
        let at = |r: Rect| hit_menu(&wide, r.x + 1, r.y);
        assert_eq!(at(wide.menu_new), Some(MenuAction::New));
        assert_eq!(at(wide.menu_save), Some(MenuAction::Save));
        assert_eq!(at(wide.menu_saveas), Some(MenuAction::SaveAs));
        assert_eq!(at(wide.menu_load), Some(MenuAction::Load));
        assert_eq!(at(wide.menu_quit), Some(MenuAction::Quit));
        assert_eq!(hit_menu(&wide, 0, 0), None);
    }
}
