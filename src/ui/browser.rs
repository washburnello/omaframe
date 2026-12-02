//! Widget browser modal: style list on the left, cross-style widget
//! previews on the right, action row at the bottom, plus its hit-tests.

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

use crate::app::{
    browser_lines, browser_scroll, browser_style_start, App, BrowserFocus, BrowserItem,
    BrowserLine,
};
use crate::ui::frame::{
    clear_modal_rect, disp_w, draw_scrollbar, fit_to, modal_frame, tool_var, truncate_to, BarInk,
};
use crate::ui::geometry::{bar_column, contains, MIN_H, MIN_W};

pub const BROWSER_MAX_W: u16 = 75;
pub const BROWSER_MAX_H: u16 = 28;
const BROWSER_MIN_W: u16 = 53;
const BROWSER_MIN_H: u16 = 13;
/// Style list column width (inner columns; a divider follows it).
const STYLE_COL_W: u16 = 18;

#[derive(Clone, Copy, Debug)]
pub struct BrowserLayout {
    pub outer: Rect,
    pub styles: Rect,
    pub widgets: Rect,
    pub actions: Rect,
}

/// Same cap and minimum as the file dialog: centered, `min(75, w-4)` ×
/// `min(28, h-2)`, at least 53×13.
pub fn browser_layout(area: Rect) -> Option<BrowserLayout> {
    if area.width < MIN_W || area.height < MIN_H {
        return None;
    }
    let dw = BROWSER_MAX_W.min(area.width.saturating_sub(4));
    let dh = BROWSER_MAX_H.min(area.height.saturating_sub(2));
    if dw < BROWSER_MIN_W || dh < BROWSER_MIN_H {
        return None;
    }
    let x = area.x + (area.width - dw) / 2;
    let y = area.y + (area.height - dh) / 2;
    let inner_h = dh.saturating_sub(3);
    Some(BrowserLayout {
        outer: Rect::new(x, y, dw, dh),
        styles: Rect::new(x + 1, y + 1, STYLE_COL_W, inner_h),
        widgets: Rect::new(
            x + 1 + STYLE_COL_W + 1,
            y + 1,
            dw.saturating_sub(2 + STYLE_COL_W + 1),
            inner_h,
        ),
        actions: Rect::new(x + 1, y + dh - 2, dw.saturating_sub(2), 1),
    })
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum BrowserAction {
    Stamp,
    Duplicate,
    Rename,
    Delete,
    Edit,
    NewWidget,
    ImportCast,
}

/// Action-row buttons `(action, label)`. Render and hit-testing share it.
pub const BROWSER_ACTIONS: &[(BrowserAction, &str)] = &[
    (BrowserAction::Stamp, "stamp"),
    (BrowserAction::NewWidget, "new widget"),
    (BrowserAction::ImportCast, "import .cast"),
    (BrowserAction::Duplicate, "duplicate"),
    (BrowserAction::Rename, "rename"),
    (BrowserAction::Delete, "delete"),
    (BrowserAction::Edit, "edit"),
];

fn action_visible(app: &App, action: BrowserAction) -> bool {
    let style = app.browser_style_name().unwrap_or("");
    match action {
        BrowserAction::NewWidget | BrowserAction::ImportCast | BrowserAction::Stamp => true,
        BrowserAction::Duplicate | BrowserAction::Rename => style != widgets::BUILTIN_STYLE,
        BrowserAction::Delete => {
            style != widgets::BUILTIN_STYLE
        }
        BrowserAction::Edit => true,
    }
}

fn action_rects(layout: &BrowserLayout, app: &App) -> Vec<(BrowserAction, Rect)> {
    let mut out = Vec::new();
    let mut x = layout.actions.x;
    let end = layout.actions.x + layout.actions.width;
    for (action, label) in BROWSER_ACTIONS {
        if !action_visible(app, *action) {
            continue;
        }
        let text = format!(" {label}");
        let w = disp_w(&text) as u16;
        if x + w > end {
            break;
        }
        out.push((*action, Rect::new(x, layout.actions.y, w, 1)));
        x += w + 1;
    }
    out
}

/// Click on the action row (keys shown like the file dialog's buttons).
pub fn hit_browser_action(
    layout: &BrowserLayout,
    app: &App,
    col: u16,
    row: u16,
) -> Option<BrowserAction> {
    action_rects(layout, app)
        .into_iter()
        .find(|(_, r)| contains(*r, col, row))
        .map(|(a, _)| a)
}

/// Click on the style list.
pub fn hit_browser_style(layout: &BrowserLayout, app: &App, col: u16, row: u16) -> Option<usize> {
    let browser = app.browser.as_ref()?;
    if !contains(layout.styles, col, row) || bar_column(layout.styles, col) {
        return None;
    }
    let idx = browser_style_start(browser.style_sel, layout.styles.height as usize)
        + (row - layout.styles.y) as usize;
    (idx < browser.styles.len()).then_some(idx)
}

/// Content lines of the widget pane, its window start and its content width.
pub fn browser_pane(
    layout: &BrowserLayout,
    app: &App,
) -> (Vec<BrowserLine>, usize, usize) {
    let width = (layout.widgets.width as usize).saturating_sub(1);
    let Some(browser) = app.browser.as_ref() else {
        return (Vec::new(), 0, width);
    };
    let lines = browser_lines(&browser.items, width);
    let scroll = browser_scroll(browser.kind_sel, &lines, layout.widgets.height as usize);
    (lines, scroll, width)
}

/// Click on a widget card (name row or preview row).
pub fn hit_browser_widget(layout: &BrowserLayout, app: &App, col: u16, row: u16) -> Option<usize> {
    if !contains(layout.widgets, col, row) || bar_column(layout.widgets, col) {
        return None;
    }
    let (lines, scroll, _) = browser_pane(layout, app);
    let idx = scroll + (row - layout.widgets.y) as usize;
    let local = col.saturating_sub(layout.widgets.x) as usize;
    lines
        .get(idx)
        .and_then(|line| line.cells.iter().find(|c| local >= c.x && local < c.x + c.w))
        .and_then(|c| c.item)
}

/// True when the cell is in the style list column (wheel scrolls it).
pub fn browser_style_hit_area(layout: &BrowserLayout, col: u16, row: u16) -> bool {
    contains(layout.styles, col, row)
}

/// True for the widget-pane scroll wheel / drag area.
pub fn over_browser_widgets(layout: &BrowserLayout, col: u16, row: u16) -> bool {
    contains(layout.widgets, col, row)
}

pub(crate) fn render_browser(f: &mut Frame, area: Rect, app: &App, t: &theme::Theme) {
    let Some(layout) = browser_layout(area) else {
        return;
    };
    clear_modal_rect(f, layout.outer, t);
    modal_frame(f, layout.outer, "Browse widgets", t);
    render_styles(f, &layout, app, t);
    render_divider(f, &layout, t);
    render_widgets(f, &layout, app, t);
    render_actions(f, &layout, app, t);
}

fn render_styles(f: &mut Frame, layout: &BrowserLayout, app: &App, t: &theme::Theme) {
    let Some(browser) = app.browser.as_ref() else {
        return;
    };
    let h = layout.styles.height as usize;
    let cw = (layout.styles.width as usize).saturating_sub(1);
    let start = browser_style_start(browser.style_sel, h);
    let mut lines: Vec<Line> = Vec::new();
    for r in 0..h {
        let idx = start + r;
        let Some(name) = browser.styles.get(idx) else {
            lines.push(Line::from(Span::styled(" ".repeat(cw), Style::default())));
            continue;
        };
        let selected = idx == browser.style_sel;
        let text = fit_to(&format!(" {name}"), cw);
        let style = if selected {
            Style::default()
                .fg(tool_var(t, "background"))
                .bg(tool_var(t, "accent"))
        } else {
            Style::default().fg(tool_var(t, "foreground"))
        };
        let mut line = Line::from(Span::styled(text, style));
        if selected && browser.focus == BrowserFocus::Widgets {
            line = line.style(Modifier::BOLD);
        }
        lines.push(line);
    }
    f.render_widget(Paragraph::new(lines), layout.styles);
    draw_scrollbar(f, layout.styles, browser.styles.len(), start, &BarInk::modal(t));
}

fn render_divider(f: &mut Frame, layout: &BrowserLayout, t: &theme::Theme) {
    let x = layout.styles.x + layout.styles.width;
    let style = Style::default().fg(tool_var(t, "lighter_background"));
    let lines: Vec<Line> = (0..layout.styles.height)
        .map(|_| Line::from(Span::styled("│", style)))
        .collect();
    f.render_widget(Paragraph::new(lines), Rect::new(x, layout.styles.y, 1, layout.styles.height));
}

fn render_widgets(f: &mut Frame, layout: &BrowserLayout, app: &App, t: &theme::Theme) {
    let Some(browser) = app.browser.as_ref() else {
        return;
    };
    let (lines, scroll, width) = browser_pane(layout, app);
    let height = layout.widgets.height as usize;
    let style_name = app.browser_style_name().unwrap_or(widgets::BUILTIN_STYLE);
    let style = app.style_for_name(style_name);
    let anim = app.preview_anim();
    let mut out: Vec<Line> = Vec::with_capacity(height);
    for r in 0..height {
        let Some(line) = lines.get(scroll + r) else {
            out.push(Line::from(Span::styled(" ".repeat(width), Style::default())));
            continue;
        };
        out.push(render_widget_line(
            line,
            width,
            browser.kind_sel,
            &browser.items,
            style,
            anim,
            t,
        ));
    }
    f.render_widget(Paragraph::new(out), layout.widgets);
    draw_scrollbar(f, layout.widgets, lines.len(), scroll, &BarInk::modal(t));
}

#[allow(clippy::too_many_arguments)]
fn render_widget_line(
    line: &BrowserLine,
    width: usize,
    selected: usize,
    items: &[BrowserItem],
    style: &widgets::Style,
    anim: Option<widgets::Anim>,
    t: &theme::Theme,
) -> Line<'static> {
    if line.header {
        let text = truncate_to(
            &format!(" ~{}~", line.label.as_deref().unwrap_or("")),
            width,
        );
        return Line::from(Span::styled(
            text,
            Style::default().fg(tool_var(t, "dark_foreground")),
        ));
    }
    let mut spans: Vec<Span<'static>> = Vec::new();
    let mut used = 0usize;
    for cell in &line.cells {
        if cell.x > used {
            spans.push(Span::styled(" ".repeat(cell.x - used), Style::default()));
            used = cell.x;
        }
        match cell.item {
            None => {}
            Some(item) => {
                let Some(entry) = items.get(item) else {
                    continue;
                };
                let is_selected = item == selected;
                match cell.row {
                    None => {
                        let text = fit_to(&format!(" {}", entry.label), cell.w);
                        let ink = if is_selected {
                            Style::default()
                                .fg(tool_var(t, "background"))
                                .bg(tool_var(t, "accent"))
                                .add_modifier(Modifier::BOLD)
                        } else {
                            Style::default().fg(tool_var(t, "foreground"))
                        };
                        spans.push(Span::styled(text, ink));
                        used += cell.w;
                    }
                    Some(row) => {
                        let preview = preview_line(entry, style, cell.w, row, anim, t);
                        used += cell.w;
                        spans.extend(preview);
                    }
                }
            }
        }
    }
    if used < width {
        spans.push(Span::styled(" ".repeat(width - used), Style::default()));
    }
    Line::from(spans)
}

/// One row of a widget's default-size preview, clipped to `w`.
#[allow(clippy::too_many_arguments)]
fn preview_line(
    item: &BrowserItem,
    style: &widgets::Style,
    w: usize,
    row: usize,
    anim: Option<widgets::Anim>,
    t: &theme::Theme,
) -> Vec<Span<'static>> {
    let h = item.size.1;
    let props = match style.freeform(&item.kind) {
        Some(def) => def.default_props(),
        None => widgets::default_props(&item.kind),
    };
    let cells = widgets::cells_for_style_anim(&item.kind, w as u32, h, &props, style, anim);
    let mut grid: Vec<Option<Cell>> = vec![None; w];
    for ((x, y), cell) in cells {
        if y == row as i32 && x >= 0 && (x as usize) < w {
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
                let mut ink = Style::default().fg(theme::resolve(cell.fg, t));
                if let Some(bg) = &cell.bg {
                    ink = ink.bg(theme::resolve(bg, t));
                }
                if cell.bold {
                    ink = ink.add_modifier(Modifier::BOLD);
                }
                if cell.italic {
                    ink = ink.add_modifier(Modifier::ITALIC);
                }
                spans.push(Span::styled(cell.ch, ink));
                if x + cw <= w {
                    skip = cw - 1;
                }
            }
            None => spans.push(Span::styled(" ", Style::default())),
        }
    }
    spans
}

fn render_actions(f: &mut Frame, layout: &BrowserLayout, app: &App, t: &theme::Theme) {
    let Some(name) = app.browser_style_name() else {
        return;
    };
    let armed = app.style_delete_armed(name);
    let widget_armed = app.browser_delete_armed();
    let button = Style::default()
        .fg(tool_var(t, "accent"))
        .add_modifier(Modifier::BOLD);
    let mut spans: Vec<Span> = Vec::new();
    let mut used = 0usize;
    let width = layout.actions.width as usize;
    if widget_armed {
        if let Some((style, widget)) = app.browser.as_ref().and_then(|b| b.pending_delete.clone()) {
            let text = truncate_to(
                &format!(" press delete again to remove '{widget}' from '{style}' · Esc cancels"),
                width,
            );
            used = disp_w(&text);
            spans.push(Span::styled(
                text,
                Style::default()
                    .fg(tool_var(t, "red"))
                    .add_modifier(Modifier::BOLD),
            ));
            let _ = used;
            if used < width {
                spans.push(Span::styled(" ".repeat(width - used), Style::default()));
            }
            f.render_widget(Paragraph::new(Line::from(spans)), layout.actions);
        }
        return;
    }
    if armed {
        let text = truncate_to(
            &format!(" press delete again to remove '{name}' · Esc cancels"),
            width,
        );
        used = disp_w(&text);
        spans.push(Span::styled(
            text,
            Style::default()
                .fg(tool_var(t, "red"))
                .add_modifier(Modifier::BOLD),
        ));
    } else {
        for (action, label_text) in BROWSER_ACTIONS {
            if !action_visible(app, *action) {
                continue;
            }
            let text = format!(" {label_text}");
            let w = disp_w(&text);
            if used + w + 1 > width {
                break;
            }
            used += w + 1;
            spans.push(Span::styled(text, button));
            spans.push(Span::styled(" ", Style::default()));
        }
    }
    if used < width {
        spans.push(Span::styled(" ".repeat(width - used), Style::default()));
    }
    f.render_widget(Paragraph::new(Line::from(spans)), layout.actions);
}
