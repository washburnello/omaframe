//! Tools rail: the picker rows, the active-tool window and its scrollbar.

use ratatui::{
    style::Style,
    text::{Line, Span},
    widgets::Paragraph,
    Frame,
};

use omaframe::theme;

use crate::app::{App, PickerRow, Toggle, Tool};
use crate::ui::frame::{
    clip_spans, disp_w, divider_over_bar, draw_scrollbar, panel_frame, tool_var, BarInk,
};
use crate::ui::geometry::{
    bar_column, clamp_scroll, contains, hit_bar, outer_of, LayoutAreas, BarHit,
};

pub fn hit_tool(
    areas: &LayoutAreas,
    tool: Tool,
    scroll: usize,
    col: u16,
    row: u16,
) -> Option<PickerRow> {
    if !contains(areas.tools, col, row) {
        return None;
    }
    let rows = PickerRow::rows(tool);
    let total = rows.len();
    let gh = areas.tools.height as usize;
    let scroll = clamp_scroll(scroll, total, gh);
    // The bar owns the rail's last column unconditionally.
    if bar_column(areas.tools, col) {
        return None;
    }
    let idx = scroll + (row - areas.tools.y) as usize;
    match rows.get(idx).copied() {
        Some(PickerRow::Sep) | None => None,
        some => some,
    }
}

/// Tools-rail scrollbar clicks. Overflow only.
pub fn hit_tools_bar(
    areas: &LayoutAreas,
    tool: Tool,
    scroll: usize,
    col: u16,
    row: u16,
) -> Option<BarHit> {
    hit_bar(
        areas.tools,
        PickerRow::rows(tool).len(),
        scroll,
        col,
        row,
    )
}

/// Shift the tools rail just enough to show the active tool and its option
/// rows. Called once per tool change by the event loop, never per frame, so a
/// wheel scroll sticks.
pub fn follow_active_tool(app: &mut App, visible: usize) {
    let rows = PickerRow::rows(app.tool);
    let gh = visible.max(1);
    let max_scroll = rows.len().saturating_sub(gh);
    let Some(ai) = rows
        .iter()
        .position(|r| *r == PickerRow::Tool(app.tool))
    else {
        return;
    };
    let scroll = app.tools_scroll.min(max_scroll);
    // The option block under the tool travels with it; a block taller than
    // the rail still starts at the tool row.
    let end = ai + 1 + app.tool.options().len();
    let next = if ai < scroll {
        ai
    } else if end > scroll + gh {
        (end - gh).max(ai)
    } else {
        scroll
    };
    app.tools_scroll = next.min(max_scroll);
}

pub fn over_tools(areas: &LayoutAreas, col: u16, row: u16) -> bool {
    contains(areas.tools, col, row)
}

/// Tool icon column: one Nerd glyph per tool so labels align, except Text,
/// whose two-cell `Tt` icon is literal text.
fn tool_icon(tool: Tool) -> &'static str {
    match tool {
        Tool::Pencil => "\u{F040}",
        Tool::Erase => "\u{F12D}",
        Tool::Box => "\u{F096}",
        Tool::Line => "\u{EF0F}",
        Tool::Color => "\u{EE72}",
        Tool::Fill => "\u{EE3F}",
        Tool::Dropper => "\u{F1FB}",
        Tool::Text => "Tt",
        Tool::Select => "\u{EFA5}",
        Tool::Move => "\u{F047}",
        Tool::Pan => "\u{F256}",
    }
}

pub(crate) fn render_tools(f: &mut Frame, areas: &LayoutAreas, app: &App, t: &theme::Theme) {
    let outer = outer_of(areas.tools);
    let iw = areas.tools.width as usize;
    panel_frame(f, outer, "Tools", t);
    let mut lines: Vec<Line> = Vec::new();
    // Clamp only: the event loop follows the active tool once per change
    // (`follow_active_tool`), so a wheel scroll sticks.
    let rows = PickerRow::rows(app.tool);
    let total = rows.len();
    let gh = areas.tools.height as usize;
    let scroll = clamp_scroll(app.tools_scroll, total, gh);
    // The scrollbar column is reserved on every row, overflow or not.
    let cw = iw.saturating_sub(1);
    // Separator rows overpaint the frame width (`├──…─│`), so they render
    // after the content paragraph; their inner cells are blanked here to
    // clear the previous frame.
    let mut seps: Vec<u16> = Vec::new();
    for r in 0..gh {
        let Some(row) = rows.get(scroll + r).copied() else {
            lines.push(Line::from(Span::styled(" ".repeat(cw), Style::default())));
            continue;
        };
        let y = areas.tools.y + r as u16;
        if row == PickerRow::Sep {
            lines.push(Line::from(Span::styled(" ".repeat(cw), Style::default())));
            seps.push(y);
            continue;
        }
        let (icon, label, active, indicator) = match row {
            PickerRow::Tool(tool) => (tool_icon(tool), tool.label(), tool == app.tool, None),
            PickerRow::Toggle(tg) => (
                tg.icon(),
                tg.label(),
                false,
                Some((tg, app.toggle_on(tg))),
            ),
            PickerRow::Sep => unreachable!(),
        };
        // Rows: 4 pre-label cells (`␣<icon>␣␣`, or `␣Tt␣` for the
        // two-cell Text icon) padded full-bleed. Active is an accent block
        // (`background` glyphs); inactive is transparent.
        let (glyph_fg, row_bg) = if active {
            // Accent role directly (not the `accent` variable: themes
            // without that key would fall back to the foreground).
            (tool_var(t, "background"), Some(t.accent))
        } else {
            (tool_var(t, "foreground"), None)
        };
        let paint = |fg: ratatui::style::Color| {
            let mut s = Style::default().fg(fg);
            if let Some(bg) = row_bg {
                s = s.bg(bg);
            }
            s
        };
        // Accent filler block so the highlight spans the full inner width.
        let filler = match row_bg {
            Some(bg) => Style::default().fg(bg).bg(bg),
            None => Style::default(),
        };
        // Gap after the icon keeps 4 pre-label cells total (the
        // two-cell `Tt` icon takes one).
        let gap_w = 3usize.saturating_sub(disp_w(icon));
        let mut spans = vec![
            Span::styled(" ", filler),
            Span::styled(icon, paint(glyph_fg)),
            Span::styled(" ".repeat(gap_w), filler),
        ];
        // Cell width consumed so far: pad + icon + gaps.
        let mut used = 1 + disp_w(icon) + gap_w;
        spans.push(Span::styled(label.to_string(), paint(glyph_fg)));
        used += disp_w(label);
        // Option indicator ahead of the bar (or border when no bar);
        // tool rows without one just pad full-bleed. Shape radios read
        // as radio buttons (filled dot on, hollow dot off); the mode and
        // text toggles read as square checkboxes (checked on, empty off).
        if let Some((tg, on)) = indicator {
            let mark = match tg {
                Toggle::Chars | Toggle::Bold | Toggle::Italic => {
                    if on {
                        "\u{F046}"
                    } else {
                        "\u{F096}"
                    }
                }
                _ => {
                    if on {
                        "\u{F192}"
                    } else {
                        "\u{F10C}"
                    }
                }
            };
            while used < cw.saturating_sub(2) {
                spans.push(Span::styled(" ", filler));
                used += 1;
            }
            spans.push(Span::styled(mark, paint(glyph_fg)));
            used += disp_w(mark);
        }
        if used < cw {
            spans.push(Span::styled(" ".repeat(cw - used), filler));
        }
        clip_spans(&mut spans, cw);
        lines.push(Line::from(spans));
    }
    f.render_widget(Paragraph::new(lines), areas.tools);
    // Group dividers stop at the bar's column, then the bar paints over it.
    let edge = Style::default().fg(tool_var(t, "yellow"));
    let run = Style::default().fg(tool_var(t, "selection"));
    for y in seps {
        divider_over_bar(f, outer, y, cw, edge, run);
    }
    draw_scrollbar(f, areas.tools, total, scroll, &BarInk::panel(t));
}

#[cfg(test)]
mod tests {
    use super::*;

    use ratatui::layout::Rect;

    use crate::ui::geometry::compute_layout_mode;

    #[test]
    fn picker_rows_hit_tools_toggles_and_skip_dividers() {
        let a = compute_layout_mode(Rect::new(0, 0, 80, 30), 3, 3, false);
        // The rail can be taller than the panel: scroll so row `i` is
        // visible, exactly as the wheel would.
        let h = a.tools.height as usize;
        let at = |tool: Tool, i: usize| {
            let total = PickerRow::rows(tool).len();
            let scroll = i.saturating_sub(h - 1).min(total.saturating_sub(h));
            let row = i - scroll;
            hit_tool(&a, tool, scroll, a.tools.x + 1, a.tools.y + row as u16)
        };
        // Pencil: tool rows and dividers only — erase, sep, box, line, sep,
        // color, fill, dropper, sep, text, sep, select, move, pan.
        assert_eq!(at(Tool::Pencil, 0), Some(PickerRow::Tool(Tool::Pencil)));
        assert_eq!(at(Tool::Pencil, 1), Some(PickerRow::Tool(Tool::Erase)));
        assert_eq!(at(Tool::Pencil, 2), None, "divider is not clickable");
        assert_eq!(at(Tool::Pencil, 3), Some(PickerRow::Tool(Tool::Box)));
        assert_eq!(at(Tool::Pencil, 4), Some(PickerRow::Tool(Tool::Line)));
        assert_eq!(at(Tool::Pencil, 12), Some(PickerRow::Tool(Tool::Select)));
        assert_eq!(at(Tool::Pencil, 14), Some(PickerRow::Tool(Tool::Pan)));
        assert_eq!(at(Tool::Pencil, 15), None, "past the last row");
        // Box: its option rows open directly under the tool row.
        assert_eq!(at(Tool::Box, 4), Some(PickerRow::Toggle(Toggle::Chars)));
        assert_eq!(at(Tool::Box, 6), Some(PickerRow::Toggle(Toggle::Round)));
        assert_eq!(at(Tool::Box, 7), Some(PickerRow::Toggle(Toggle::Hollow)));
        assert_eq!(at(Tool::Box, 8), Some(PickerRow::Tool(Tool::Line)));
        assert_eq!(at(Tool::Box, 17), Some(PickerRow::Tool(Tool::Move)));
        // Line carries the same four option rows of its own.
        assert_eq!(at(Tool::Line, 5), Some(PickerRow::Toggle(Toggle::Chars)));
        assert_eq!(at(Tool::Line, 8), Some(PickerRow::Toggle(Toggle::Hollow)));
        assert_eq!(at(Tool::Line, 9), None, "divider after the options");
        // Text: bold/italic sit under it, then the divider before Select.
        assert_eq!(at(Tool::Text, 11), Some(PickerRow::Toggle(Toggle::Bold)));
        assert_eq!(at(Tool::Text, 12), Some(PickerRow::Toggle(Toggle::Italic)));
        assert_eq!(at(Tool::Text, 13), None);
        assert_eq!(at(Tool::Text, 14), Some(PickerRow::Tool(Tool::Select)));
        // No option-bearing tool active: no toggle rows exist at all.
        assert!(PickerRow::rows(Tool::Pencil)
            .iter()
            .all(|r| !matches!(r, PickerRow::Toggle(_))));
        assert_eq!(hit_tool(&a, Tool::Pencil, 0, 60, 20), None, "outside the rail");
    }
}
