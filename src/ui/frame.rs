//! Panel and modal chrome: border lines, boxes, scrollbar cells and the
//! display-width text helpers every panel measures with.

use ratatui::{
    layout::Rect,
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::Paragraph,
    Frame,
};

use omaframe::model::PaintColor;
use omaframe::theme;
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

use crate::ui::geometry::scrollbar_geom;

/// Draw a boxed panel: top border line, side borders, bottom border line.
pub(crate) fn draw_box(
    f: &mut Frame,
    outer: Rect,
    top: Line<'static>,
    side: Style,
    bottom: Line<'static>,
) {
    f.render_widget(
        Paragraph::new(top),
        Rect::new(outer.x, outer.y, outer.width, 1),
    );
    if outer.width >= 2 && outer.height >= 3 {
        for y in (outer.y + 1)..(outer.y + outer.height - 1) {
            f.render_widget(Paragraph::new("│").style(side), Rect::new(outer.x, y, 1, 1));
            f.render_widget(
                Paragraph::new("│").style(side),
                Rect::new(outer.x + outer.width - 1, y, 1, 1),
            );
        }
    }
    f.render_widget(
        Paragraph::new(bottom),
        Rect::new(outer.x, outer.y + outer.height - 1, outer.width, 1),
    );
}

/// Panel box: yellow frame, light-foreground title (`accent` while focused).
pub(crate) fn panel_frame(
    f: &mut Frame,
    outer: Rect,
    title: &str,
    focused: bool,
    t: &theme::Theme,
) {
    let w = outer.width.saturating_sub(2) as usize;
    draw_box(
        f,
        outer,
        tools_top(w, title, focused, t),
        Style::default().fg(tool_var(t, "yellow")),
        tools_bottom(w, t),
    );
}

/// Modal box: dark frame, foreground title. Dialogs recede while panels pop.
pub(crate) fn modal_frame(f: &mut Frame, outer: Rect, title: &str, t: &theme::Theme) {
    let w = outer.width.saturating_sub(2) as usize;
    draw_box(
        f,
        outer,
        modal_top(w, title, t),
        Style::default().fg(tool_var(t, "dark_foreground")),
        modal_bottom(w, t),
    );
}

/// Panel top border: `╭─┐Tools┌──…──╮`, exactly `w + 2` cells. `Ctrl-T`
/// highlights the title while the tool keys are shown; too-narrow frames fall
/// back to plain truncated text.
pub(crate) fn tools_top(w: usize, title: &str, focused: bool, t: &theme::Theme) -> Line<'static> {
    let edge = Style::default().fg(tool_var(t, "yellow"));
    let mut title_style = Style::default().fg(tool_var(t, "light_foreground"));
    if focused {
        title_style = Style::default()
            .fg(tool_var(t, "accent"))
            .add_modifier(Modifier::BOLD);
    }
    let total = w + 2;
    let head = "╭─┐".to_string();
    let mid = "┌".to_string();
    let tail = "╮".to_string();
    // Fixed cells: head(3) + title + mid(1) + tail(1).
    let tw = disp_w(title);
    if 3 + tw + 1 + 1 >= total {
        let s = truncate_to(&format!("{head}{title}{mid}{tail}"), total);
        return Line::from(Span::styled(s, edge));
    }
    let fill = total - (3 + tw + 1 + 1);
    Line::from(vec![
        Span::styled(head, edge),
        Span::styled(title.to_string(), title_style),
        Span::styled(mid + &"─".repeat(fill) + &tail, edge),
    ])
}

/// Panel bottom border: `╰──…──╯`, exactly `w + 2` cells.
pub(crate) fn tools_bottom(w: usize, t: &theme::Theme) -> Line<'static> {
    let edge = Style::default().fg(tool_var(t, "yellow"));
    Line::from(Span::styled(format!("╰{}╯", "─".repeat(w)), edge))
}

/// Modal dialog top border: same geometry as [`tools_top`] but dark edges
/// with a foreground title, so dialogs recede while panels pop.
pub(crate) fn modal_top(w: usize, title: &str, t: &theme::Theme) -> Line<'static> {
    let edge = Style::default().fg(tool_var(t, "dark_foreground"));
    let title_style = Style::default().fg(tool_var(t, "foreground"));
    let total = w + 2;
    let head = "╭─┐".to_string();
    let mid = "┌".to_string();
    let tail = "╮".to_string();
    let tw = disp_w(title);
    if 3 + tw + 1 + 1 >= total {
        let s = truncate_to(&format!("{head}{title}{mid}{tail}"), total);
        return Line::from(Span::styled(s, edge));
    }
    let fill = total - (3 + tw + 1 + 1);
    Line::from(vec![
        Span::styled(head, edge),
        Span::styled(title.to_string(), title_style),
        Span::styled(mid + &"─".repeat(fill) + &tail, edge),
    ])
}

/// Modal dialog bottom border, in dark foreground.
pub(crate) fn modal_bottom(w: usize, t: &theme::Theme) -> Line<'static> {
    let edge = Style::default().fg(tool_var(t, "dark_foreground"));
    Line::from(Span::styled(format!("╰{}╯", "─".repeat(w)), edge))
}

/// Display width of `s` in terminal cells (`unicode-width`: CJK = 2). All
/// chrome measuring goes through here — `chars().count()` undercounts wide
/// characters.
pub(crate) fn disp_w(s: &str) -> usize {
    s.width()
}

/// Fit `s` in `w` cells, appending `…` when it has to be cut.
pub(crate) fn truncate_ellipsis(s: &str, w: usize) -> String {
    if disp_w(s) <= w {
        return s.to_string();
    }
    const ELL: &str = "…";
    let ell_w = disp_w(ELL);
    if w <= ell_w {
        return truncate_to(ELL, w);
    }
    let mut out = truncate_to(s, w - ell_w);
    out.push('…');
    out
}

pub(crate) fn truncate_to(s: &str, w: usize) -> String {
    if w == 0 {
        return String::new();
    }
    let mut out = String::new();
    let mut used = 0;
    for c in s.chars() {
        let cw = c.width().unwrap_or(0);
        if used + cw > w {
            break;
        }
        // A wide char with only 1 cell left is skipped rather than split:
        // pushing it would overflow the row by a cell.
        out.push(c);
        used += cw;
    }
    out
}

/// Clip a span run to at most `width` display cells, trimming or dropping
/// trailing spans so a row can never reach the scrollbar column.
pub(crate) fn clip_spans(spans: &mut Vec<Span<'static>>, width: usize) {
    let mut used = 0usize;
    let mut cut = None;
    for (i, span) in spans.iter_mut().enumerate() {
        let w = disp_w(&span.content);
        if used + w > width {
            span.content = truncate_to(&span.content, width.saturating_sub(used)).into();
            cut = Some(i + 1);
            break;
        }
        used += w;
    }
    if let Some(n) = cut {
        spans.truncate(n);
    }
}

/// Pad/truncate `s` to exactly `w` display columns (display-width, not
/// char count, so CJK content lines up with the panel borders).
pub(crate) fn fit_to(s: &str, w: usize) -> String {
    let mut out = truncate_to(s, w);
    let mut used = disp_w(&out);
    while used < w {
        out.push(' ');
        used += 1;
    }
    out
}

/// Resolve a live theme variable for chrome, so a theme switch re-tints it.
pub(crate) fn tool_var(t: &theme::Theme, name: &str) -> ratatui::style::Color {
    theme::resolve(PaintColor::Theme(name.to_string()), t)
}

/// Inks for the shared scrollbar: `live` for the `▲ ▼` ends and the `┃`
/// thumb, `track` for the `│` run, `idle` for a bar with nothing to scroll.
pub(crate) struct BarInk {
    live: ratatui::style::Color,
    track: ratatui::style::Color,
    idle: ratatui::style::Color,
}

impl BarInk {
    /// Panel bars: light-foreground ends and thumb, `selection` track.
    pub(crate) fn panel(t: &theme::Theme) -> Self {
        Self {
            live: tool_var(t, "light_foreground"),
            track: tool_var(t, "selection"),
            idle: tool_var(t, "dark_foreground"),
        }
    }

    /// Dialog and modal-pane bars: `foreground` ends and thumb, `accent`
    /// track, `dark_foreground` while resting.
    pub(crate) fn modal(t: &theme::Theme) -> Self {
        Self {
            live: tool_var(t, "foreground"),
            track: tool_var(t, "accent"),
            idle: tool_var(t, "dark_foreground"),
        }
    }
}

/// Paint the shared scrollbar into the rightmost column of `rect`, every row
/// of it, independently of how many content rows `total` describes. The bar
/// is persistent: while the list fits it renders a resting state (dimmed
/// ends, thumb across the whole track) and its clicks are no-ops. With fewer
/// than three rows there is no room for ends or a track, so the column is a
/// plain thumb. Paint it LAST — it owns its column and nothing may cross it.
pub(crate) fn draw_scrollbar(
    f: &mut Frame,
    rect: Rect,
    total: usize,
    scroll: usize,
    ink: &BarInk,
) {
    let visible = rect.height as usize;
    let area = f.buffer_mut().area;
    if rect.width == 0 || visible == 0 || rect.x >= area.width || rect.y >= area.height {
        return;
    }
    let x = rect.x + rect.width - 1;
    let overflow = total > visible;
    let geom = scrollbar_geom(total, scroll, visible);
    let buf = f.buffer_mut();
    for r in 0..visible {
        let y = rect.y + r as u16;
        if y >= area.height {
            break;
        }
        let (glyph, color) = if visible < 3 {
            ("┃", if overflow { ink.live } else { ink.idle })
        } else if r == 0 {
            ("▲", if overflow { ink.live } else { ink.idle })
        } else if r + 1 == visible {
            ("▼", if overflow { ink.live } else { ink.idle })
        } else {
            let tr = r - 1;
            match geom {
                Some((start, len)) if tr >= start && tr < start + len => ("┃", ink.live),
                Some(_) => ("│", ink.track),
                None => ("┃", ink.idle),
            }
        };
        buf[(x, y)].set_symbol(glyph).set_style(Style::default().fg(color));
    }
}

/// Highlight a draggable panel border in place: keeps every glyph (titles,
/// corners, joins) and its background, only re-inks the cells in `accent`.
pub(crate) fn highlight_border(f: &mut Frame, rect: Rect, t: &theme::Theme) {
    let style = Style::default()
        .fg(t.accent)
        .add_modifier(Modifier::BOLD);
    let buf = f.buffer_mut();
    let area = buf.area;
    for y in rect.y..rect.y.saturating_add(rect.height) {
        for x in rect.x..rect.x.saturating_add(rect.width) {
            if x < area.width && y < area.height {
                buf[(x, y)].set_style(style);
            }
        }
    }
}

/// Divider row that joins the left border and stops at the scrollbar column:
/// `├<run>│`, with the bar cell painted over the run's last cell. Used by
/// panels whose group dividers cross the bar's rows.
pub(crate) fn divider_over_bar(
    f: &mut Frame,
    outer: Rect,
    y: u16,
    content_w: usize,
    edge: Style,
    run: Style,
) {
    if outer.width < 2 {
        return;
    }
    f.render_widget(
        Paragraph::new(Line::from(vec![
            Span::styled("├", edge),
            Span::styled("─".repeat(content_w + 1), run),
            Span::styled("│", edge),
        ])),
        Rect::new(outer.x, y, outer.width, 1),
    );
}

/// Opaque modal base: reset every cell under a modal to the theme
/// ink on the theme background and strip all modifiers. Ratatui merges
/// span styles into whatever the cell already holds, so without this a
/// canvas selection's REVERSED (or bold canvas text) bleeds through the
/// modal's fg-only spans.
pub(crate) fn clear_modal_rect(f: &mut Frame, outer: Rect, t: &theme::Theme) {
    let base = Style::default()
        .fg(t.fg)
        .bg(t.bg)
        .remove_modifier(Modifier::all());
    let buf = f.buffer_mut();
    for y in outer.y..outer.y + outer.height {
        for x in outer.x..outer.x + outer.width {
            buf[(x, y)].set_style(base);
        }
    }
}
