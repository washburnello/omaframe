//! Tools rail: the picker rows, the active-tool window and its scrollbar.

use ratatui::{
    layout::Rect,
    style::Style,
    text::{Line, Span},
    widgets::Paragraph,
    Frame,
};

use omaframe::theme;

use crate::app::{App, PickerRow, Toggle, Tool};
use crate::ui::frame::{disp_w, panel_frame, tool_var};
use crate::ui::geometry::{
    clamp_scroll, contains, hit_bar, outer_of, scrollbar_geom, BarHit, LayoutAreas,
};

pub fn hit_tool(areas: &LayoutAreas, scroll: usize, col: u16, row: u16) -> Option<PickerRow> {
    if !contains(areas.tools, col, row) {
        return None;
    }
    let total = PickerRow::ROWS.len();
    let gh = areas.tools.height as usize;
    let scroll = clamp_scroll(scroll, total, gh);
    let off = (col - areas.tools.x) as usize;
    // Overflow only: the bar owns the rail's last column.
    if scrollbar_geom(total, scroll, gh).is_some() && off + 1 >= areas.tools.width as usize {
        return None;
    }
    let idx = scroll + (row - areas.tools.y) as usize;
    match PickerRow::ROWS.get(idx).copied() {
        Some(PickerRow::Sep) | None => None,
        some => some,
    }
}

/// Tools-rail scrollbar clicks. Overflow only.
pub fn hit_tools_bar(
    areas: &LayoutAreas,
    scroll: usize,
    col: u16,
    row: u16,
) -> Option<BarHit> {
    hit_bar(areas.tools, PickerRow::ROWS.len(), scroll, col, row)
}

/// Shift the tools rail just enough to show the active tool. Called once per
/// tool change by the event loop, never per frame, so a wheel scroll sticks.
pub fn follow_active_tool(app: &mut App, visible: usize) {
    let total = PickerRow::ROWS.len();
    let gh = visible.max(1);
    let max_scroll = total.saturating_sub(gh);
    let Some(ai) = PickerRow::ROWS
        .iter()
        .position(|r| *r == PickerRow::Tool(app.tool))
    else {
        return;
    };
    let scroll = app.tools_scroll.min(max_scroll);
    let next = if ai < scroll {
        ai
    } else if ai >= scroll + gh {
        ai + 1 - gh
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

/// Hotkey letter to highlight inside a tool label. Toggles are palette-only,
/// so their rows carry no key hint.
fn row_hotkey(row: PickerRow) -> Option<char> {
    let (label, key) = match row {
        PickerRow::Tool(t) => (t.label(), t.shortcut()?),
        PickerRow::Toggle(_) | PickerRow::Sep => return None,
    };
    label.chars().find(|c| c.eq_ignore_ascii_case(&key))
}

pub(crate) fn render_tools(f: &mut Frame, areas: &LayoutAreas, app: &App, t: &theme::Theme) {
    let outer = outer_of(areas.tools);
    let iw = areas.tools.width as usize;
    panel_frame(f, outer, "Tools", app.tools_focused, t);
    let mut lines: Vec<Line> = Vec::new();
    // Clamp only: the event loop follows the active tool once per change
    // (`follow_active_tool`), so a wheel scroll sticks.
    let total = PickerRow::ROWS.len();
    let gh = areas.tools.height as usize;
    let scroll = clamp_scroll(app.tools_scroll, total, gh);
    let bar_here = scrollbar_geom(total, scroll, gh).is_some();
    let cw = if bar_here { iw.saturating_sub(1) } else { iw };
    // Separator rows overpaint the full outer width (`├──…──┤`), so they
    // render after the content paragraph; their inner cells are blanked
    // here to clear the previous frame.
    let mut seps: Vec<u16> = Vec::new();
    for r in 0..gh {
        let Some(row) = PickerRow::ROWS.get(scroll + r).copied() else {
            lines.push(Line::from(""));
            continue;
        };
        let y = areas.tools.y + r as u16;
        if row == PickerRow::Sep {
            lines.push(Line::from(Span::styled(" ".repeat(iw), Style::default())));
            seps.push(y);
            continue;
        }
        let (icon, label, hot, active, indicator) = match row {
            PickerRow::Tool(tool) => (
                tool_icon(tool),
                tool.label(),
                row_hotkey(row),
                tool == app.tool,
                None,
            ),
            PickerRow::Toggle(tg) => (
                tg.icon(),
                tg.label(),
                None,
                false,
                Some((tg, app.toggle_on(tg))),
            ),
            PickerRow::Sep => unreachable!(),
        };
        // Rows: 4 pre-label cells (`␣<icon>␣␣`, or `␣Tt␣` for the
        // two-cell Text icon) padded full-bleed. Active is
        // an accent block (`background` glyphs, `red` hotkey); inactive
        // is transparent (`foreground` glyphs, `dark_foreground` hotkey).
        let (glyph_fg, hot_fg, row_bg) = if active {
            // Accent role directly (not the `accent` variable: themes
            // without that key would fall back to the foreground).
            (
                tool_var(t, "background"),
                tool_var(t, "red"),
                Some(t.accent),
            )
        } else {
            (
                tool_var(t, "foreground"),
                tool_var(t, "dark_foreground"),
                None,
            )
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
        match hot {
            Some(h) => {
                let pos = label
                    .chars()
                    .position(|c| c.eq_ignore_ascii_case(&h))
                    .unwrap_or(0);
                let pre: String = label.chars().take(pos).collect();
                let hot_c: String = label.chars().skip(pos).take(1).collect();
                let post: String = label.chars().skip(pos + 1).collect();
                // Capitalize the hotkey like btop (`Pencil`, `Box`, …).
                spans.push(Span::styled(pre.clone(), paint(glyph_fg)));
                spans.push(Span::styled(hot_c.to_uppercase(), paint(hot_fg)));
                spans.push(Span::styled(post.clone(), paint(glyph_fg)));
                used += disp_w(&pre) + disp_w(&hot_c) + disp_w(&post);
            }
            None => {
                // Every current row has an in-label hotkey; render the
                // label plain rather than dropping the row.
                spans.push(Span::styled(label.to_string(), paint(glyph_fg)));
                used += disp_w(label);
            }
        }
        // Option indicator ahead of the bar (or border when no bar);
        // tool rows without one just pad full-bleed. Shape radios read
        // as radio buttons (filled dot on, hollow dot off); Bold/Italic
        // read as square toggle boxes (checked box on, empty box off).
        if let Some((tg, on)) = indicator {
            let mark = match tg {
                Toggle::Bold | Toggle::Italic => {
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
        // Bar cell (last column) when the list overflows.
        if bar_here {
            let (cell, style) = if r == 0 {
                ("▲", Style::default().fg(tool_var(t, "light_foreground")))
            } else if r + 1 == gh {
                ("▼", Style::default().fg(tool_var(t, "light_foreground")))
            } else if let Some((tstart, tlen)) = scrollbar_geom(total, scroll, gh) {
                let tr = r - 1;
                if tr >= tstart && tr < tstart + tlen {
                    ("┃", Style::default().fg(tool_var(t, "light_foreground")))
                } else {
                    ("│", Style::default().fg(tool_var(t, "selection")))
                }
            } else {
                ("│", Style::default().fg(tool_var(t, "selection")))
            };
            spans.push(Span::styled(cell, style));
        }
        lines.push(Line::from(spans));
    }
    f.render_widget(Paragraph::new(lines), areas.tools);
    // Group dividers: `├`/`┤` in frame yellow, the run in `selection`.
    let edge = Style::default().fg(tool_var(t, "yellow"));
    let run = Style::default().fg(tool_var(t, "selection"));
    for y in seps {
        f.render_widget(
            Paragraph::new(Line::from(vec![
                Span::styled("├", edge),
                Span::styled("─".repeat(iw), run),
                Span::styled("┤", edge),
            ])),
            Rect::new(outer.x, y, outer.width, 1),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::ui::geometry::compute_layout;

    #[test]
    fn picker_rows_hit_tools_toggles_and_skip_dividers() {
        use crate::app::Toggle;
        let a = compute_layout(Rect::new(0, 0, 80, 30), 3, 3);
        let at = |i: u16| hit_tool(&a, 0, a.tools.x + 1, a.tools.y + i);
        // pencil, erase, sep, box, line, sharp, round, hollow, sep, color,
        // fill, dropper, sep, text, bold, italic, sep, select, move, pan.
        assert_eq!(at(0), Some(PickerRow::Tool(Tool::Pencil)));
        assert_eq!(at(1), Some(PickerRow::Tool(Tool::Erase)));
        assert_eq!(at(2), None, "divider is not clickable");
        assert_eq!(at(3), Some(PickerRow::Tool(Tool::Box)));
        assert_eq!(at(5), Some(PickerRow::Toggle(Toggle::Sharp)));
        assert_eq!(at(8), None);
        assert_eq!(at(11), Some(PickerRow::Tool(Tool::Dropper)));
        assert_eq!(at(14), Some(PickerRow::Toggle(Toggle::Bold)));
        assert_eq!(at(15), Some(PickerRow::Toggle(Toggle::Italic)));
        assert_eq!(at(19), Some(PickerRow::Tool(Tool::Pan)));
        assert_eq!(at(20), None, "past the last row");
        assert_eq!(hit_tool(&a, 0, 60, 20), None, "outside the rail");
    }
}
