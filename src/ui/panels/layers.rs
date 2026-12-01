//! Layers panel: the add row, the windowed layer list, visibility eyes,
//! the delete-x column, title-bar reorder arrows and the scrollbar.

use ratatui::{
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::Paragraph,
    Frame,
};

use omaframe::model::PaintColor;
use omaframe::theme;

use crate::app::{App, LayerHit};
use crate::ui::frame::{
    disp_w, draw_box, draw_scrollbar, tool_var, tools_bottom, tools_top, truncate_to, BarInk,
};
use crate::ui::geometry::{
    clamp_scroll, contains, hit_bar, outer_of, BarHit, LayoutAreas,
};

/// Map a click in the Layers panel: content row 0 is `~add_layer~`, then one
/// row per layer, topmost first, windowed by `scroll`. The eye owns the row's
/// first two columns (Nerd glyphs are two cells wide), the delete x owns the
/// two cells ending at `content_w - 2` (spacers included), and the rest is the
/// row body. Bar-column clicks belong to [`hit_layers_bar`].
pub fn hit_layers(
    areas: &LayoutAreas,
    n_layers: usize,
    content_w: usize,
    scroll: usize,
    col: u16,
    row: u16,
) -> Option<LayerHit> {
    if !contains(areas.layer_rows, col, row) {
        return None;
    }
    let off = col.saturating_sub(areas.layer_rows.x) as usize;
    if off >= content_w {
        return None;
    }
    let gh = areas.layer_rows.height as usize;
    let scroll = clamp_scroll(scroll, 1 + n_layers, gh);
    let c = scroll + (row - areas.layer_rows.y) as usize;
    if c == 0 {
        return Some(LayerHit::Add);
    }
    let lr = c - 1;
    if lr >= n_layers {
        return None;
    }
    let idx = n_layers - 1 - lr;
    if off <= 1 {
        return Some(LayerHit::Eye(idx));
    }
    let del = content_w.saturating_sub(2);
    if off == del || off == del.saturating_add(1) {
        return Some(LayerHit::Delete(idx));
    }
    Some(LayerHit::Body(idx))
}

/// Title-bar onion-skin button, left of the reorder arrows. One cell plus
/// the cell to its right, like the arrows.
pub fn hit_layer_onion(areas: &LayoutAreas, col: u16, row: u16) -> bool {
    if areas.layer_rows.height == 0 {
        return false;
    }
    let top_y = areas.layer_rows.y.saturating_sub(1);
    if row != top_y {
        return false;
    }
    let left = areas.layer_rows.x.saturating_sub(1);
    let total = areas.layer_rows.width.saturating_add(2);
    if total < 20 {
        return false;
    }
    let onion_x = left + total - 8;
    col == onion_x || col == onion_x.saturating_add(1)
}

/// Title-bar reorder arrows: `Some(1)` moves the active layer up the stack,
/// `Some(-1)` down. Each glyph's hit includes the cell to its right.
pub fn hit_layer_reorder(areas: &LayoutAreas, col: u16, row: u16) -> Option<i32> {
    if areas.layer_rows.height == 0 {
        return None;
    }
    let top_y = areas.layer_rows.y.saturating_sub(1);
    if row != top_y {
        return None;
    }
    let left = areas.layer_rows.x.saturating_sub(1);
    let width = areas.layer_rows.width.saturating_add(2);
    if width < 20 {
        return None;
    }
    let up_x = left + width - 6;
    let down_x = left + width - 4;
    if col == up_x || col == up_x.saturating_add(1) {
        Some(1)
    } else if col == down_x || col == down_x.saturating_add(1) {
        Some(-1)
    } else {
        None
    }
}

/// Layers-panel scrollbar clicks.
pub fn hit_layers_bar(
    areas: &LayoutAreas,
    n_layers: usize,
    scroll: usize,
    col: u16,
    row: u16,
) -> Option<BarHit> {
    hit_bar(areas.layer_rows, 1 + n_layers, scroll, col, row)
}

pub fn over_layers(areas: &LayoutAreas, col: u16, row: u16) -> bool {
    contains(areas.layer_rows, col, row)
}

/// Content width of the Layers panel: the inner width minus the reserved
/// scrollbar column. Shared by render and hit-testing so the delete-x column
/// agrees with what is drawn.
pub fn layers_content_w(areas: &LayoutAreas, _n_layers: usize) -> usize {
    (areas.layer_rows.width as usize).saturating_sub(1)
}

/// Layers title with the onion button and the reorder arrows:
/// `╭─┐Layers┌───┐◧ ↑ ↓┌─╮`. The onion button is `accent` while skinning is
/// on and dim (`dark_foreground`) while off; each button's following cell is
/// painted so its right half is not a hole. Narrow frames fall back to the
/// plain title.
fn layers_top(w: usize, t: &theme::Theme, onion: bool) -> Line<'static> {
    let total = w + 2;
    if total < 20 {
        return tools_top(w, "Layers", t);
    }
    let edge = Style::default().fg(tool_var(t, "yellow"));
    let title_style = Style::default().fg(tool_var(t, "light_foreground"));
    let button = |fg: Style| fg.bg(tool_var(t, "background"));
    let arrow = button(Style::default().fg(tool_var(t, "foreground")));
    let onion_ink = if onion {
        Style::default().fg(t.accent)
    } else {
        Style::default().fg(tool_var(t, "dark_foreground"))
    };
    let onion_style = button(onion_ink);
    let edge_bg = edge.bg(tool_var(t, "background"));
    let title = "Layers";
    let close_at = total - 9;
    let fill_n = close_at.saturating_sub(3 + title.len() + 1);
    Line::from(vec![
        Span::styled("╭─┐", edge),
        Span::styled(title, title_style),
        Span::styled(format!("┌{}┐", "─".repeat(fill_n)), edge),
        Span::styled("\u{F24D}", onion_style),
        Span::styled(" ", onion_style),
        Span::styled("\u{F062}", arrow),
        Span::styled(" ", arrow),
        Span::styled("\u{F063}", arrow),
        Span::styled("┌", edge_bg),
        Span::styled("─╮", edge),
    ])
}

/// Layers panel: `~add_layer~` action row, then one row per layer, topmost
/// first. Eye icons mark visibility; the active row is a full accent block
/// with the red delete x (reversed while armed).
pub(crate) fn render_layers_panel(f: &mut Frame, areas: &LayoutAreas, app: &App, t: &theme::Theme) {
    let outer = outer_of(areas.layer_rows);
    let w = areas.layer_rows.width as usize;
    if outer.height < 3 || w == 0 {
        return;
    }
    draw_box(
        f,
        outer,
        layers_top(w, t, app.options.onion_skin),
        Style::default().fg(tool_var(t, "yellow")),
        tools_bottom(w, t),
    );
    let n = app.doc.layers.len();
    // Content width reserves the scrollbar column on every row.
    let total_rows = 1 + n;
    let gh = areas.layer_rows.height as usize;
    let cw = layers_content_w(areas, n);
    // The delete x sits two cells before the content end: `x ␣ ┃`.
    let del_off = cw.saturating_sub(2);
    // Scroll window over the 1+n content rows (add row is content 0);
    // clamped so a shrink never strands blank rows on screen.
    // Same clamp as `hit_layers`: a stale scroll (box grew) must not
    // paint a different window than clicks land on.
    let scroll = app.layers_scroll.min(total_rows.saturating_sub(gh.max(1)));
    let mut lines: Vec<Line> = Vec::new();
    for r in 0..gh {
        let c = scroll + r;
        if c == 0 {
            let text = truncate_to("  ~add_layer~", cw);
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
            continue;
        }
        let lr = c - 1;
        if lr >= n {
            lines.push(Line::from(Span::styled(" ".repeat(cw), Style::default())));
            continue;
        }
        let idx = n - 1 - lr;
        let nl = &app.doc.layers[idx];
        let active = idx == app.doc.active();
        let eye = if nl.visible { "\u{F06E}" } else { "\u{F070}" };
        if !active {
            let mut spans = vec![
                Span::styled(
                    eye.to_string(),
                    Style::default().fg(tool_var(t, "foreground")),
                ),
                Span::styled(" ".to_string(), Style::default()),
                Span::styled(
                    truncate_to(&nl.name, cw.saturating_sub(2)),
                    Style::default().fg(tool_var(t, "foreground")),
                ),
            ];
            let used = 2 + disp_w(&truncate_to(&nl.name, cw.saturating_sub(2)));
            if used < cw {
                spans.push(Span::styled(" ".repeat(cw - used), Style::default()));
            }
            // Inline rename captures this row: buffer + caret.
            if let Some((ridx, buf)) = app.renaming_layer.as_ref() {
                if *ridx == idx {
                    spans = vec![
                        Span::styled(
                            eye.to_string(),
                            Style::default().fg(tool_var(t, "foreground")),
                        ),
                        Span::styled(" ".to_string(), Style::default()),
                        Span::styled(
                            truncate_to(buf, cw.saturating_sub(3)),
                            Style::default().fg(tool_var(t, "foreground")),
                        ),
                        Span::styled(
                            " ".to_string(),
                            Style::default().add_modifier(Modifier::REVERSED),
                        ),
                    ];
                }
            }
            lines.push(Line::from(spans));
            continue;
        }
        // Active row: full-bleed accent block, name in background,
        // red delete x (reversed while armed), one trailing spacer.
        let abg = Some(t.accent);
        let paint = |fg: ratatui::style::Color| {
            let mut s = Style::default().fg(fg);
            if let Some(bg) = abg {
                s = s.bg(bg);
            }
            s
        };
        let filler = Style::default().fg(t.accent).bg(t.accent);
        let show_delete = !app.is_protected_layer(idx);
        let armed = app.pending_delete_layer == Some(idx);
        let mut x_style = Style::default()
            .fg(theme::resolve(PaintColor::Theme("red".to_string()), t))
            .bg(t.accent);
        if armed {
            x_style = x_style.add_modifier(Modifier::REVERSED);
        }
        let renaming_here = app
            .renaming_layer
            .as_ref()
            .is_some_and(|(ridx, _)| *ridx == idx);
        let name = match app.renaming_layer.as_ref() {
            Some((ridx, buf)) if *ridx == idx => truncate_to(buf, del_off.saturating_sub(3)),
            _ => truncate_to(&nl.name, del_off.saturating_sub(2)),
        };
        let used = 1 + 1 + disp_w(&name);
        let mut spans = vec![
            Span::styled(eye.to_string(), paint(tool_var(t, "background"))),
            Span::styled(" ".to_string(), filler),
            Span::styled(name.clone(), paint(tool_var(t, "background"))),
        ];
        if renaming_here {
            spans.push(Span::styled(
                " ".to_string(),
                paint(tool_var(t, "background")).add_modifier(Modifier::REVERSED),
            ));
        }
        let mut cur = used + usize::from(renaming_here);
        while cur < del_off {
            spans.push(Span::styled(" ".to_string(), filler));
            cur += 1;
        }
        if show_delete {
            spans.push(Span::styled("\u{F52F}".to_string(), x_style));
            cur += 1;
        } else {
            spans.push(Span::styled(" ".to_string(), filler));
            cur += 1;
        }
        // Armed confirm lights the spacer right of the x too (red block
        // on accent), so the two-cell button reads lit as one.
        let mut first_spacer = true;
        while cur < cw {
            let st = if armed && first_spacer {
                Style::default()
                    .fg(theme::resolve(PaintColor::Theme("red".to_string()), t))
                    .bg(t.accent)
            } else {
                filler
            };
            spans.push(Span::styled(" ".to_string(), st));
            cur += 1;
            first_spacer = false;
        }
        lines.push(Line::from(spans));
    }
    f.render_widget(Paragraph::new(lines), areas.layer_rows);
    draw_scrollbar(f, areas.layer_rows, total_rows, scroll, &BarInk::panel(t));
}

#[cfg(test)]
mod tests {
    use super::*;

    use ratatui::layout::Rect;

    use crate::ui::geometry::compute_layout_mode;
    use crate::ui::test_support::{harness, render_to_buf, screen_text};

    #[test]
    fn layers_panel_maps_add_then_topmost_first() {
        let (mut app, t) = harness();
        let n = app.doc.layers.len();
        let active = app.doc.active();
        let a = compute_layout_mode(Rect::new(0, 0, 80, 24), n, 0, false);
        let y0 = a.layer_rows.y;
        let cw = layers_content_w(&a, n);
        let hit = |c: u16, r: u16| hit_layers(&a, n, cw, 0, c, r);
        assert_eq!(hit(a.layer_rows.x + 5, y0), Some(LayerHit::Add));
        assert_eq!(hit(a.layer_rows.x + 5, y0 + 1), Some(LayerHit::Body(n - 1)));
        assert_eq!(
            hit(a.layer_rows.x + 5, y0 + n as u16),
            Some(LayerHit::Body(0))
        );
        // Eye and delete own their wide-glyph pairs; delete only on the
        // active row.
        assert_eq!(hit(a.layer_rows.x + 1, y0 + 2), Some(LayerHit::Eye(n - 2)));
        let del_col = a.layer_rows.x + cw as u16 - 2;
        let active_row = y0 + 1 + (n as u16 - 1 - active as u16);
        assert_eq!(hit(del_col, active_row), Some(LayerHit::Delete(active)));
        assert_eq!(hit(del_col + 1, active_row), Some(LayerHit::Delete(active)));
        // Title-bar reorder arrows, including each glyph's right half.
        let title_y = a.layer_rows.y - 1;
        let left = a.layer_rows.x - 1;
        let width = a.layer_rows.width + 2;
        assert_eq!(hit_layer_reorder(&a, left + width - 6, title_y), Some(1));
        assert_eq!(hit_layer_reorder(&a, left + width - 5, title_y), Some(1));
        assert_eq!(hit_layer_reorder(&a, left + width - 4, title_y), Some(-1));
        assert_eq!(hit(a.layer_rows.x, y0 + n as u16 + 1), None);
        // Chrome: frame, add row, layer names.
        let screen = screen_text(&render_to_buf(&mut app, &t));
        assert!(screen.contains("╭─┐Layers┌"), "frame:\n{screen}");
        assert!(screen.contains("~add_layer~"), "add row:\n{screen}");
        assert!(screen.contains("Background"), "rows:\n{screen}");
    }
}
