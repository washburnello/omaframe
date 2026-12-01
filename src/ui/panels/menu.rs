//! Menu bar: the action row in the top border of the center column, plus the
//! Edit dropdown.

use ratatui::{
    layout::Rect,
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::{Clear, Paragraph},
    Frame,
};

use omaframe::theme;

use crate::app::{App, EditItem, EDIT_ITEMS};
use crate::ui::frame::{disp_w, draw_box, fit_to, tool_var, tools_bottom, truncate_to};
use crate::ui::geometry::{contains, edit_menu_rect, menu_layout, outer_of, LayoutAreas, MenuLayout};

/// Menu bar actions (top border of the center column).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum MenuAction {
    New,
    Save,
    SaveAs,
    Load,
    Edit,
    Settings,
    Quit,
}

/// Map a click in the menu top border to an action. Right-aligned tails never
/// overlap the left-anchored items.
pub fn hit_menu(areas: &LayoutAreas, col: u16, row: u16) -> Option<MenuAction> {
    if contains(areas.menu_quit, col, row) {
        Some(MenuAction::Quit)
    } else if contains(areas.menu_settings, col, row) {
        Some(MenuAction::Settings)
    } else if contains(areas.menu_edit, col, row) {
        Some(MenuAction::Edit)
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

/// Build the menu top border from the resolved layout. Labels keep their
/// roles: write actions carry accent, navigate actions foreground.
fn menu_top_line(ml: &MenuLayout, t: &theme::Theme) -> Line<'static> {
    let edge = Style::default().fg(tool_var(t, "yellow"));
    let nav = Style::default()
        .fg(tool_var(t, "foreground"))
        .add_modifier(Modifier::BOLD);
    // The accent field directly, not the `accent` theme variable: the
    // variable falls back to the foreground on themes without the key.
    let write = Style::default().fg(t.accent).add_modifier(Modifier::BOLD);
    let sep = if ml.sep_full { "┌─┐" } else { "┌┐" };
    let mut spans = vec![Span::styled("╭─┐", edge)];
    for (i, x) in ml.item_x.iter().enumerate() {
        if x.is_none() {
            continue;
        }
        if i > 0 {
            spans.push(Span::styled(sep, edge));
        }
        match i {
            0 => spans.push(Span::styled("New", nav)),
            1 => spans.push(Span::styled("Save", write)),
            2 => {
                spans.push(Span::styled("Save", nav));
                spans.push(Span::styled("As", write));
            }
            3 => spans.push(Span::styled("Open", nav)),
            4 => spans.push(Span::styled("Edit", nav)),
            _ => {}
        }
    }
    spans.push(Span::styled("┌", edge));
    Line::from(spans)
}

pub(crate) fn render_menu(f: &mut Frame, areas: &LayoutAreas, app: &App, t: &theme::Theme) {
    let outer = outer_of(areas.menu_top);
    let w = outer.width as usize;
    let ml = menu_layout(w);
    let mut line = menu_top_line(&ml, t);
    let edge = Style::default().fg(tool_var(t, "yellow"));
    let quit_rest = Style::default()
        .fg(tool_var(t, "foreground"))
        .add_modifier(Modifier::BOLD);
    if let Some(start) = ml.settings_start {
        let fill = start.saturating_sub(ml.group_len);
        if fill > 0 {
            line.spans.push(Span::styled("─".repeat(fill), edge));
        }
        line.spans.push(Span::styled("┐", edge));
        if ml.settings_gear {
            line.spans.push(Span::styled(
                "\u{2699}",
                Style::default().fg(tool_var(t, "foreground")),
            ));
        } else {
            line.spans.push(Span::styled(
                "Settings",
                Style::default()
                    .fg(tool_var(t, "foreground"))
                    .add_modifier(Modifier::BOLD),
            ));
        }
        line.spans.push(Span::styled("┌", edge));
    }
    if let Some(start) = ml.quit_start {
        let anchor = ml
            .settings_start
            .map(|s| s + 1 + if ml.settings_gear { 1 } else { 8 } + 1)
            .unwrap_or(ml.group_len);
        let fill = start.saturating_sub(anchor);
        if fill > 0 {
            line.spans.push(Span::styled("─".repeat(fill), edge));
        }
        line.spans.push(Span::styled("┐", edge));
        if ml.quit_glyph {
            line.spans.push(Span::styled("✕", quit_rest));
            line.spans.push(Span::styled("┌", edge));
            line.spans.push(Span::styled("╮", edge));
        } else {
            line.spans.push(Span::styled("Quit", quit_rest));
            line.spans.push(Span::styled("┌", edge));
            line.spans.push(Span::styled("─", edge));
            line.spans.push(Span::styled("╮", edge));
        }
    } else {
        line.spans.push(Span::styled("╮", edge));
    }
    debug_assert_eq!(
        w,
        line.spans.iter().map(|s| disp_w(&s.content)).sum::<usize>(),
        "menu spans drifted from compute_layout"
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

/// Dropdown row under `(col, row)`, if any (dividers included; the caller
/// ignores divider presses).
pub fn hit_edit_menu(areas: &LayoutAreas, col: u16, row: u16) -> Option<usize> {
    let rect = edit_menu_rect(areas, EDIT_ITEMS.len() as u16);
    if !contains(rect, col, row) {
        return None;
    }
    let off = row - rect.y;
    if off == 0 || off as usize > EDIT_ITEMS.len() {
        return None;
    }
    Some(off as usize - 1)
}

pub(crate) fn render_edit_menu(f: &mut Frame, areas: &LayoutAreas, app: &App, t: &theme::Theme) {
    let Some(menu) = app.edit_menu.as_ref() else {
        return;
    };
    let rect = edit_menu_rect(areas, EDIT_ITEMS.len() as u16);
    if rect.width < 4 || rect.height < 4 {
        return;
    }
    f.render_widget(Clear, rect);
    let edge = Style::default().fg(tool_var(t, "yellow"));
    let title = Style::default()
        .fg(tool_var(t, "light_foreground"))
        .add_modifier(Modifier::BOLD);
    let inner_w = rect.width.saturating_sub(2) as usize;
    let spans = vec![
        Span::styled("╭─┐", edge),
        Span::styled("Edit", title),
        Span::styled("┌", edge),
        Span::styled("─".repeat(rect.width.saturating_sub(9) as usize), edge),
        Span::styled("╮", edge),
    ];
    let mut lines = vec![Line::from(spans)];
    let hover = menu.hover;
    for (i, item) in EDIT_ITEMS.iter().enumerate() {
        if *item == EditItem::Divider {
            lines.push(Line::from(vec![
                Span::styled("├", edge),
                Span::styled(
                    "─".repeat(inner_w),
                    Style::default().fg(tool_var(t, "selection")),
                ),
                Span::styled("┤", edge),
            ]));
            continue;
        }
        let enabled = item.enabled(app);
        let text = fit_to(&format!(" {} ", item.label()), inner_w);
        let style = if !enabled {
            Style::default().fg(tool_var(t, "dark_foreground"))
        } else if hover == Some(i) {
            Style::default().fg(tool_var(t, "background")).bg(t.accent)
        } else {
            Style::default().fg(tool_var(t, "foreground"))
        };
        lines.push(Line::from(vec![
            Span::styled("│", edge),
            Span::styled(text, style),
            Span::styled("│", edge),
        ]));
    }
    lines.push(Line::from(vec![
        Span::styled("╰", edge),
        Span::styled(
            "─".repeat(inner_w),
            Style::default().fg(tool_var(t, "yellow")),
        ),
        Span::styled("╯", edge),
    ]));
    f.render_widget(Paragraph::new(lines), rect);
}

/// Edit-menu hover: the row index under the pointer (dividers included).
pub fn edit_menu_hover(areas: &LayoutAreas, col: u16, row: u16) -> Option<Option<usize>> {
    let rect = edit_menu_rect(areas, EDIT_ITEMS.len() as u16);
    if contains(rect, col, row) {
        Some(hit_edit_menu(areas, col, row))
    } else {
        None
    }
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
        for r in [a.menu_new, a.menu_save, a.menu_saveas, a.menu_load, a.menu_edit] {
            assert!(r.x >= a.menu_top.x, "menu rect left of menu_top: {r:?}");
            assert!(r.x + r.width <= end, "menu rect overflows: {r:?}");
        }
        assert!(a.menu_top.width < 33, "test needs a narrow menu");
        assert_eq!(a.menu_edit.width, 0, "Edit clips away");
        assert_eq!(
            hit_menu(&a, a.menu_new.x, a.menu_new.y),
            Some(MenuAction::New)
        );
        let (mut app, t) = harness();
        let _ = render_to_buf_sized(&mut app, &t, 60, 24);
        // Wide bar: every label rect hit-maps back to its action.
        let wide = compute_layout_mode(Rect::new(0, 0, 80, 24), 3, 3, false);
        let at = |r: Rect| hit_menu(&wide, r.x, r.y);
        assert_eq!(wide.menu_quit.width, 1, "Quit falls back to its glyph");
        assert_eq!(wide.menu_settings.width, 1, "Settings falls back to a gear");
        assert_eq!(at(wide.menu_new), Some(MenuAction::New));
        assert_eq!(at(wide.menu_save), Some(MenuAction::Save));
        assert_eq!(at(wide.menu_saveas), Some(MenuAction::SaveAs));
        assert_eq!(at(wide.menu_load), Some(MenuAction::Load));
        assert_eq!(at(wide.menu_edit), Some(MenuAction::Edit));
        assert_eq!(at(wide.menu_settings), Some(MenuAction::Settings));
        assert_eq!(at(wide.menu_quit), Some(MenuAction::Quit));
        assert_eq!(hit_menu(&wide, 0, 0), None);
    }

}
