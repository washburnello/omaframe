//! Layers panel: the add row, the windowed layer list, visibility eyes,
//! the delete-x column, title-bar reorder arrows and the scrollbar.

use ratatui::{
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::Paragraph,
    Frame,
};

use omaframe::model::{Body, Node, PaintColor};
use omaframe::theme;

use crate::app::{fs_glyphs, App, PanelRow, TreeHit, TreeRow};
use crate::ui::frame::{
    disp_w, draw_box, draw_scrollbar, tool_var, tools_bottom, tools_top, truncate_to, BarInk,
};
use crate::ui::geometry::{
    clamp_scroll, contains, hit_bar, outer_of, BarHit, LayoutAreas,
};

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

/// Indentation of a tree row: two cells per depth (layers are depth 0, their
/// root objects depth 1), capped at four levels. Deeper rows keep the cap and
/// mark themselves with `›` instead of indenting further.
#[derive(Clone, Copy)]
struct RowGeom {
    lead: usize,
    base: usize,
    deep: bool,
}

fn row_geom(app: &App, row: PanelRow) -> RowGeom {
    let depth = match row {
        PanelRow::Node(id) => app.doc.node_depth(id) + 1,
        _ => 0,
    };
    let deep = depth > 4;
    let lead = depth.min(4) * 2;
    RowGeom {
        lead,
        base: lead + if deep { 2 } else { 0 },
        deep,
    }
}

/// Column the row's name starts in: `expander eye name` on a layer row,
/// `expander eye kind name` on an object row.
fn row_name_x(app: &App, row: PanelRow) -> usize {
    let base = row_geom(app, row).base;
    match row {
        PanelRow::Layer(_) => base + 3,
        PanelRow::Node(_) => base + 5,
        PanelRow::AddLayer | PanelRow::AddFolder => 0,
    }
}

/// The visible row under `(col, row)` (no content-width check: drag targets
/// and hover use the whole row). Render and hit-testing share the row map.
pub fn layer_row_at(areas: &LayoutAreas, app: &App, col: u16, row: u16) -> Option<PanelRow> {
    if !contains(areas.layer_rows, col, row) {
        return None;
    }
    let rows = app.layer_panel_rows();
    let gh = areas.layer_rows.height as usize;
    let scroll = clamp_scroll(app.layers_scroll, rows.len(), gh);
    let c = scroll + (row - areas.layer_rows.y) as usize;
    rows.get(c).copied()
}

/// Map a click in the Layers tree to its row part. The expander owns one
/// cell, the eye the two cells after it, the red x the two cells ending at
/// `content_w - 2`, the name starts after the kind glyph and the rest is the
/// row body. Bar-column clicks belong to [`hit_layers_bar`].
pub fn hit_layer_panel(
    areas: &LayoutAreas,
    app: &App,
    content_w: usize,
    col: u16,
    row: u16,
) -> Option<TreeHit> {
    let target = layer_row_at(areas, app, col, row)?;
    let off = col.saturating_sub(areas.layer_rows.x) as usize;
    if off >= content_w {
        return None;
    }
    let del = content_w.saturating_sub(2);
    let on_delete = off == del || off == del.saturating_add(1);
    let geom = row_geom(app, target);
    match target {
        PanelRow::AddLayer => Some(TreeHit::AddLayer),
        PanelRow::AddFolder => Some(TreeHit::AddFolder),
        PanelRow::Layer(idx) => {
            if app.layer_has_nodes(idx) && off == geom.base {
                Some(TreeHit::ExpandLayer(idx))
            } else if off == geom.base.saturating_add(1) || off == geom.base.saturating_add(2) {
                Some(TreeHit::EyeLayer(idx))
            } else if on_delete && idx == app.doc.active() && !app.is_protected_layer(idx) {
                Some(TreeHit::DeleteLayer(idx))
            } else if off >= row_name_x(app, target) {
                Some(TreeHit::NameLayer(idx))
            } else {
                Some(TreeHit::BodyLayer(idx))
            }
        }
        PanelRow::Node(id) => {
            if app.node_has_children(id) && off == geom.base {
                Some(TreeHit::ExpandNode(id))
            } else if off == geom.base.saturating_add(1) || off == geom.base.saturating_add(2) {
                Some(TreeHit::EyeNode(id))
            } else if on_delete {
                Some(TreeHit::DeleteNode(id))
            } else if off >= row_name_x(app, target) {
                Some(TreeHit::NameNode(id))
            } else {
                Some(TreeHit::BodyNode(id))
            }
        }
    }
}

/// Small kind glyph for an object row; widgets share one kit mark.
fn kind_glyph(node: &Node) -> String {
    match &node.body {
        Body::Folder => fs_glyphs().0,
        Body::Box { .. } => "\u{F096}".to_string(),
        Body::Oval { .. } => "○".to_string(),
        Body::Line { .. } => "\u{EF0F}".to_string(),
        Body::Widget(_) => "▦".to_string(),
    }
}

/// Layers-panel scrollbar clicks over the whole visible row list.
pub fn hit_layers_bar(
    areas: &LayoutAreas,
    total: usize,
    scroll: usize,
    col: u16,
    row: u16,
) -> Option<BarHit> {
    hit_bar(areas.layer_rows, total, scroll, col, row)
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

fn layer_row(
    app: &App,
    t: &theme::Theme,
    idx: usize,
    cw: usize,
    del_off: usize,
    active: bool,
    hovered: bool,
) -> Line<'static> {
    let background = tool_var(t, "background");
    let foreground = tool_var(t, "foreground");
    let dim = tool_var(t, "dark_foreground");
    let accent = tool_var(t, "accent");
    let red = theme::resolve(PaintColor::Theme("red".to_string()), t);
    let ink = |c: Color| {
        let s = Style::default().fg(c);
        if active {
            s.bg(t.accent)
        } else {
            s
        }
    };
    let fill = || {
        if active {
            Style::default().fg(t.accent).bg(t.accent)
        } else {
            Style::default()
        }
    };
    let nl = &app.doc.layers[idx];
    let geom = row_geom(app, PanelRow::Layer(idx));
    let has = app.layer_has_nodes(idx);
    let collapsed = app.collapsed_layers.contains(&idx);
    let expander = if has {
        if collapsed { "▸" } else { "▾" }
    } else {
        " "
    };
    let eye = if nl.visible { "\u{F06E}" } else { "\u{F070}" };
    let renaming = app
        .renaming_layer
        .as_ref()
        .filter(|(i, _)| *i == idx);
    let name_x = row_name_x(app, PanelRow::Layer(idx));
    let avail = del_off.saturating_sub(name_x);
    let name = match renaming {
        Some((_, buf)) => truncate_to(buf, avail.saturating_sub(1)),
        None => truncate_to(&nl.name, avail),
    };
    let name_ink = if active {
        background
    } else if hovered {
        accent
    } else {
        foreground
    };
    let glyph_ink = if active { background } else { foreground };
    let mut spans = Vec::new();
    spans.push(Span::styled(" ".repeat(geom.lead), fill()));
    if geom.deep {
        spans.push(Span::styled("›".to_string(), ink(dim)));
        spans.push(Span::styled(" ".to_string(), fill()));
    }
    spans.push(Span::styled(expander.to_string(), ink(glyph_ink)));
    spans.push(Span::styled(eye.to_string(), ink(glyph_ink)));
    spans.push(Span::styled(" ".to_string(), fill()));
    // A fresh rename shows the old name selected: typing replaces it.
    let name_style = if renaming.is_some() && app.rename_fresh {
        ink(name_ink).add_modifier(Modifier::REVERSED)
    } else {
        ink(name_ink)
    };
    spans.push(Span::styled(name.clone(), name_style));
    let mut used = name_x + disp_w(&name);
    if renaming.is_some() {
        spans.push(Span::styled(
            " ".to_string(),
            ink(name_ink).add_modifier(Modifier::REVERSED),
        ));
        used += 1;
    }
    while used < del_off {
        spans.push(Span::styled(" ".to_string(), fill()));
        used += 1;
    }
    let show_delete = idx == app.doc.active() && !app.is_protected_layer(idx);
    let armed = app.pending_delete_layer == Some(idx);
    if show_delete {
        let mut style = Style::default().fg(red);
        if active {
            style = style.bg(t.accent);
        }
        if armed {
            style = style.add_modifier(Modifier::REVERSED);
        }
        spans.push(Span::styled("\u{F52F}".to_string(), style));
    } else {
        spans.push(Span::styled(" ".to_string(), fill()));
    }
    used += 1;
    while used < cw {
        let style = if armed && used == del_off.saturating_add(1) {
            Style::default().fg(red).bg(t.accent)
        } else {
            fill()
        };
        spans.push(Span::styled(" ".to_string(), style));
        used += 1;
    }
    Line::from(spans)
}

fn node_row(
    app: &App,
    t: &theme::Theme,
    id: u32,
    cw: usize,
    del_off: usize,
    active: bool,
    hovered: bool,
) -> Line<'static> {
    let Some(node) = app.doc.node(id) else {
        return Line::from(Span::styled(" ".repeat(cw), Style::default()));
    };
    let background = tool_var(t, "background");
    let foreground = tool_var(t, "foreground");
    let dim = tool_var(t, "dark_foreground");
    let accent = tool_var(t, "accent");
    let red = theme::resolve(PaintColor::Theme("red".to_string()), t);
    let ink = |c: Color| {
        let s = Style::default().fg(c);
        if active {
            s.bg(t.accent)
        } else {
            s
        }
    };
    let fill = || {
        if active {
            Style::default().fg(t.accent).bg(t.accent)
        } else {
            Style::default()
        }
    };
    let geom = row_geom(app, PanelRow::Node(id));
    let collapsed = app.collapsed_nodes.contains(&id);
    let expander = if app.node_has_children(id) {
        if collapsed { "▸" } else { "▾" }
    } else {
        " "
    };
    let eye = if node.visible {
        "\u{F06E}"
    } else {
        "\u{F070}"
    };
    let kind = kind_glyph(node);
    let renaming = app.renaming_node.as_ref().filter(|(n, _)| *n == id);
    let name_x = row_name_x(app, PanelRow::Node(id));
    let avail = del_off.saturating_sub(name_x);
    let label = match renaming {
        Some((_, buf)) => truncate_to(buf, avail.saturating_sub(1)),
        None => truncate_to(&App::node_label(node), avail),
    };
    let name_ink = if active {
        background
    } else if hovered {
        accent
    } else {
        foreground
    };
    let glyph_ink = if active { background } else { foreground };
    let mut spans = Vec::new();
    spans.push(Span::styled(" ".repeat(geom.lead), fill()));
    if geom.deep {
        spans.push(Span::styled("›".to_string(), ink(dim)));
        spans.push(Span::styled(" ".to_string(), fill()));
    }
    spans.push(Span::styled(expander.to_string(), ink(glyph_ink)));
    spans.push(Span::styled(eye.to_string(), ink(glyph_ink)));
    spans.push(Span::styled(" ".to_string(), fill()));
    spans.push(Span::styled(kind, ink(dim)));
    spans.push(Span::styled(" ".to_string(), fill()));
    // A fresh rename shows the old name selected: typing replaces it.
    let name_style = if renaming.is_some() && app.rename_fresh {
        ink(name_ink).add_modifier(Modifier::REVERSED)
    } else {
        ink(name_ink)
    };
    spans.push(Span::styled(label.clone(), name_style));
    let mut used = name_x + disp_w(&label);
    if renaming.is_some() {
        spans.push(Span::styled(
            " ".to_string(),
            ink(name_ink).add_modifier(Modifier::REVERSED),
        ));
        used += 1;
    }
    while used < del_off {
        spans.push(Span::styled(" ".to_string(), fill()));
        used += 1;
    }
    let armed = app.pending_delete_node == Some(id);
    let mut style = Style::default().fg(red);
    if active {
        style = style.bg(t.accent);
    }
    if armed {
        style = style.add_modifier(Modifier::REVERSED);
    }
    spans.push(Span::styled("\u{F52F}".to_string(), style));
    used += 1;
    while used < cw {
        let style = if armed && used == del_off.saturating_add(1) {
            Style::default().fg(red).bg(t.accent)
        } else {
            fill()
        };
        spans.push(Span::styled(" ".to_string(), style));
        used += 1;
    }
    Line::from(spans)
}

/// Layers panel: the add rows, then the layer/object tree. An expanded row
/// shows `▾`, a folded one `▸`; the active layer (or the entered object) is a
/// full accent block, a hovered row tints its name.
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
    let rows = app.layer_panel_rows();
    let total_rows = rows.len();
    let gh = areas.layer_rows.height as usize;
    let cw = layers_content_w(areas, 0);
    // The delete x sits two cells before the content end: `x ␣ ┃`.
    let del_off = cw.saturating_sub(2);
    let scroll = app
        .layers_scroll
        .min(total_rows.saturating_sub(gh.max(1)));
    let entered = app.entered_id();
    let mut lines: Vec<Line> = Vec::new();
    for r in 0..gh {
        let Some(row) = rows.get(scroll + r).copied() else {
            lines.push(Line::from(Span::styled(
                " ".repeat(cw),
                Style::default(),
            )));
            continue;
        };
        match row {
            PanelRow::AddLayer | PanelRow::AddFolder => {
                let label = if matches!(row, PanelRow::AddLayer) {
                    "  ~add_layer~"
                } else {
                    "  ~add_folder~"
                };
                let text = truncate_to(label, cw);
                let used = disp_w(&text);
                let mut spans = vec![Span::styled(
                    text,
                    Style::default().fg(tool_var(t, "foreground")),
                )];
                if used < cw {
                    spans.push(Span::styled(" ".repeat(cw - used), Style::default()));
                }
                lines.push(Line::from(spans));
            }
            PanelRow::Layer(idx) => {
                let active = match entered {
                    Some(_) => false,
                    None => idx == app.doc.active(),
                } || app.selected_row == Some(TreeRow::Layer(idx));
                let hovered = app.layer_hover == Some(TreeRow::Layer(idx));
                lines.push(layer_row(app, t, idx, cw, del_off, active, hovered));
            }
            PanelRow::Node(id) => {
                let active =
                    entered == Some(id) || app.selected_row == Some(TreeRow::Node(id));
                let hovered = app.layer_hover == Some(TreeRow::Node(id));
                lines.push(node_row(app, t, id, cw, del_off, active, hovered));
            }
        }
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
        let hit = |c: u16, r: u16| hit_layer_panel(&a, &app, cw, c, r);
        assert_eq!(hit(a.layer_rows.x + 5, y0), Some(TreeHit::AddLayer));
        assert_eq!(hit(a.layer_rows.x + 5, y0 + 1), Some(TreeHit::AddFolder));
        assert_eq!(
            hit(a.layer_rows.x + 5, y0 + 2),
            Some(TreeHit::NameLayer(n - 1))
        );
        // Eye and delete own their cell pairs; delete only on the active row.
        assert_eq!(
            hit(a.layer_rows.x + 1, y0 + 2),
            Some(TreeHit::EyeLayer(n - 1))
        );
        let del_col = a.layer_rows.x + cw as u16 - 2;
        let active_row = y0 + 2 + (n as u16 - 1 - active as u16);
        assert_eq!(hit(del_col, active_row), Some(TreeHit::DeleteLayer(active)));
        assert_eq!(
            hit(del_col + 1, active_row),
            Some(TreeHit::DeleteLayer(active))
        );
        // Title-bar reorder arrows, including each glyph's right half.
        let title_y = a.layer_rows.y - 1;
        let left = a.layer_rows.x - 1;
        let width = a.layer_rows.width + 2;
        assert_eq!(hit_layer_reorder(&a, left + width - 6, title_y), Some(1));
        assert_eq!(hit_layer_reorder(&a, left + width - 5, title_y), Some(1));
        assert_eq!(hit_layer_reorder(&a, left + width - 4, title_y), Some(-1));
        assert_eq!(hit(a.layer_rows.x, y0 + n as u16 + 2), None);
        // Chrome: frame, add rows, layer names.
        let screen = screen_text(&render_to_buf(&mut app, &t));
        assert!(screen.contains("╭─┐Layers┌"), "frame:\n{screen}");
        assert!(screen.contains("~add_layer~"), "add row:\n{screen}");
        assert!(screen.contains("~add_folder~"), "add folder row:\n{screen}");
        assert!(screen.contains("Background"), "rows:\n{screen}");
    }
}
