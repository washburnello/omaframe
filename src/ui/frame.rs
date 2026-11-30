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

/// Scrollbar cell for rendered row `row`: the glyph plus whether it is the
/// `▲`/`▼` end or the `┃` thumb (callers ink those `on`, the `│` track `off`).
/// Without overflow geometry the thumb spans the whole track.
pub(crate) fn bar_cell(
    row: usize,
    visible: usize,
    geom: Option<(usize, usize)>,
) -> (&'static str, bool) {
    if row == 0 {
        return ("▲", true);
    }
    if row + 1 == visible {
        return ("▼", true);
    }
    let (tstart, tlen) = geom.unwrap_or((0, visible.saturating_sub(2)));
    let tr = row - 1;
    if tr >= tstart && tr < tstart + tlen {
        ("┃", true)
    } else {
        ("│", false)
    }
}

/// Append a scrollbar cell to every content line of a panel.
pub(crate) fn paint_bar(
    lines: &mut [Line],
    visible: usize,
    geom: Option<(usize, usize)>,
    on: Style,
    off: Style,
) {
    for (r, line) in lines.iter_mut().enumerate() {
        let (cell, active) = bar_cell(r, visible, geom);
        line.spans
            .push(Span::styled(cell, if active { on } else { off }));
    }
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
