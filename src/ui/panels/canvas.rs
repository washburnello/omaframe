//! Canvas: the document grid, its guides, selection handles and the boxed
//! origin/cursor/size borders.

use ratatui::{
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::Paragraph,
    Frame,
};

use omaframe::model::{self, PaintColor};
use omaframe::theme;

use crate::app::{App, Handle, Pick};
use crate::ui::frame::{disp_w, draw_box, tool_var, truncate_to};
use crate::ui::geometry::{contains, outer_of, LayoutAreas};

/// Map a canvas click to a document cell (viewport-adjusted).
pub fn hit_canvas(areas: &LayoutAreas, app: &App, col: u16, row: u16) -> Option<(i32, i32)> {
    if !contains(areas.canvas, col, row) {
        return None;
    }
    let dx = (col - areas.canvas.x) as i32;
    let dy = (row - areas.canvas.y) as i32;
    Some((app.viewport.0 + dx, app.viewport.1 + dy))
}

pub fn over_canvas(areas: &LayoutAreas, col: u16, row: u16) -> bool {
    contains(areas.canvas, col, row)
}

/// Canvas top border: `╭─┐Origin:{ox},{oy}┌──…──┐Cursor:{cx},{cy}┌─╮`,
/// exactly `w + 2` cells. Falls back to plain truncated text when the canvas
/// is too narrow for both labels.
fn canvas_top(w: usize, ox: i32, oy: i32, cx: i32, cy: i32, t: &theme::Theme) -> Line<'static> {
    let edge = Style::default().fg(tool_var(t, "yellow"));
    let word = Style::default().fg(tool_var(t, "dark_foreground"));
    let sep = Style::default().fg(tool_var(t, "selection"));
    let digits = Style::default().fg(tool_var(t, "dark_foreground"));
    let total = w + 2;
    // Number spans + cell width.
    fn num<'a>(n: i32, digits: Style, spans: &mut Vec<Span<'a>>, len: &mut usize) {
        let s = n.to_string();
        *len += s.len();
        spans.push(Span::styled(s, digits));
    }
    let mut head: Vec<Span> = vec![
        Span::styled("╭─┐".to_string(), edge),
        Span::styled("Origin".to_string(), word),
        Span::styled(":".to_string(), sep),
    ];
    let mut head_len = 3 + 6 + 1;
    num(ox, digits, &mut head, &mut head_len);
    head.push(Span::styled(",".to_string(), sep));
    head_len += 1;
    num(oy, digits, &mut head, &mut head_len);
    head.push(Span::styled("┌".to_string(), edge));
    head_len += 1;
    let (tail, tail_len) = cursor_tail(cx, cy, t);
    if head_len + tail_len > total {
        let plain = format!("╭─┐Origin:{ox},{oy}┌Cursor:{cx},{cy}┌─╮");
        return Line::from(Span::styled(truncate_to(&plain, total), edge));
    }
    let mut spans = head;
    spans.push(Span::styled("─".repeat(total - head_len - tail_len), edge));
    spans.extend(tail);
    Line::from(spans)
}

/// Right-hand `┐Cursor:x,y┌─╮` and its width.
fn cursor_tail(cx: i32, cy: i32, t: &theme::Theme) -> (Vec<Span<'static>>, usize) {
    let edge = Style::default().fg(tool_var(t, "yellow"));
    let word = Style::default().fg(tool_var(t, "dark_foreground"));
    let sep = Style::default().fg(tool_var(t, "selection"));
    let digits = Style::default().fg(tool_var(t, "dark_foreground"));
    let mut tail: Vec<Span> = vec![
        Span::styled("┐".to_string(), edge),
        Span::styled("Cursor".to_string(), word),
        Span::styled(":".to_string(), sep),
    ];
    let len = 1 + 6 + 1 + cx.to_string().len() + 1 + cy.to_string().len() + 3;
    tail.push(Span::styled(cx.to_string(), digits));
    tail.push(Span::styled(",".to_string(), sep));
    tail.push(Span::styled(cy.to_string(), digits));
    for s in ["┌", "─", "╮"] {
        tail.push(Span::styled(s.to_string(), edge));
    }
    (tail, len)
}

/// Breadcrumb segments laid out in `budget` cells: each label's truncated
/// text, its offset from the breadcrumb start and its width. A label that
/// does not fit ends the row.
fn crumb_layout(labels: &[String], budget: usize) -> Vec<(String, usize, usize)> {
    let mut out: Vec<(String, usize, usize)> = Vec::new();
    let mut used = 0usize;
    for (i, label) in labels.iter().enumerate() {
        if i > 0 {
            if used + 3 > budget {
                break;
            }
            used += 3;
        }
        let avail = budget.saturating_sub(used);
        if avail == 0 {
            break;
        }
        let text = truncate_to(label, avail);
        let w = disp_w(&text);
        out.push((text, used, w));
        used += w;
        if w < disp_w(label) || used >= budget {
            break;
        }
    }
    out
}

/// Top border while inside an object: `╭─┐Frames › Form › name┌──…──┐
/// Cursor:x,y┌─╮`. Every segment keeps its cell range so a click can jump.
fn canvas_top_crumb(
    w: usize,
    labels: &[String],
    cx: i32,
    cy: i32,
    t: &theme::Theme,
) -> Line<'static> {
    let edge = Style::default().fg(tool_var(t, "yellow"));
    let name = Style::default().fg(tool_var(t, "dark_foreground"));
    let sep = Style::default().fg(tool_var(t, "selection"));
    let total = w + 2;
    let (tail, tail_len) = cursor_tail(cx, cy, t);
    let budget = total.saturating_sub(tail_len + 4);
    if budget == 0 {
        let plain = format!("╭─┐{}┌Cursor:{cx},{cy}┌─╮", labels.join(" › "));
        return Line::from(Span::styled(truncate_to(&plain, total), edge));
    }
    let segs = crumb_layout(labels, budget);
    let last = segs.len().saturating_sub(1);
    let mut spans: Vec<Span> = vec![Span::styled("╭─┐".to_string(), edge)];
    let mut used = 3usize;
    for (i, (text, start, width)) in segs.iter().enumerate() {
        let target = 3 + start;
        if i > 0 && used + 3 == target {
            spans.push(Span::styled(" › ".to_string(), sep));
            used += 3;
        }
        while used < target {
            spans.push(Span::styled(" ".to_string(), sep));
            used += 1;
        }
        let style = if i == last {
            Style::default().fg(t.accent).add_modifier(Modifier::BOLD)
        } else {
            name
        };
        spans.push(Span::styled(text.clone(), style));
        used += width;
    }
    spans.push(Span::styled("┌".to_string(), edge));
    used += 1;
    let fill = total.saturating_sub(used + tail_len);
    spans.push(Span::styled("─".repeat(fill), edge));
    spans.extend(tail);
    Line::from(spans)
}

/// A click on the canvas top border while inside an object: the breadcrumb
/// level to jump to (`0` is the layer). `None` outside the breadcrumbs.
pub fn hit_canvas_breadcrumb(areas: &LayoutAreas, app: &App, col: u16, row: u16) -> Option<usize> {
    let labels = app.breadcrumb();
    if labels.len() < 2 || areas.canvas.height == 0 {
        return None;
    }
    let outer = outer_of(areas.canvas);
    if row != outer.y || col < outer.x {
        return None;
    }
    let total = areas.canvas.width as usize + 2;
    let budget = total.saturating_sub(tail_len_for(app) + 4);
    let off = (col - outer.x) as usize;
    for (i, (_, start, width)) in crumb_layout(&labels, budget).into_iter().enumerate() {
        let begin = 3 + start;
        if off >= begin && off < begin + width {
            return Some(i);
        }
    }
    None
}

/// Width of the `Cursor` tail for `app`'s cursor cell, mirroring
/// [`cursor_tail`].
fn tail_len_for(app: &App) -> usize {
    12 + app.cursor.0.to_string().len() + app.cursor.1.to_string().len()
}

/// The timeline affordance group on the canvas bottom border:
/// `┐▸ frames┌` (10 cells), `▾` once the panel is open.
const FRAMES_GROUP_W: usize = 10;

fn frames_label(visible: bool) -> &'static str {
    if visible {
        "▾ frames"
    } else {
        "▸ frames"
    }
}

/// Start column (relative to the border's left edge) of the affordance, or
/// `None` when the border is too narrow for it.
fn frames_group_x(total: usize) -> Option<usize> {
    total.checked_sub(FRAMES_GROUP_W + 1).filter(|x| *x >= 12)
}

/// Width of the `Size:…` head before the affordance, mirroring
/// [`canvas_bottom`]'s span build.
fn bottom_head_len(size: Option<(u32, u32)>) -> usize {
    match size {
        Some((w, h)) => 3 + 5 + w.to_string().len() + 1 + h.to_string().len() + 1,
        None => 3 + 5 + 5 + 1,
    }
}

/// True when `(col, row)` is the `▸ frames` affordance on the canvas bottom
/// border (the timeline's open/close control). The affordance is drawn exactly
/// when the head leaves room for it, so this checks the same length.
pub fn hit_canvas_frames(areas: &LayoutAreas, app: &App, col: u16, row: u16) -> bool {
    if areas.canvas.width == 0 || areas.canvas.height == 0 {
        return false;
    }
    let outer = outer_of(areas.canvas);
    if row != outer.y + outer.height.saturating_sub(1) {
        return false;
    }
    let total = areas.canvas.width as usize + 2;
    let Some(start) = frames_group_x(total) else {
        return false;
    };
    let size = model::content_bounds(&app.doc, app.frame).map(|b| (b.w, b.h));
    if start < bottom_head_len(size) {
        return false;
    }
    let off = col.saturating_sub(outer.x) as usize;
    off >= start && off < start + FRAMES_GROUP_W
}

/// Canvas bottom border: `╰─┘Size:{WxH}└──…──┐▸ frames┌╯` (`"empty"` when
/// there is no content), exactly `w + 2` cells. Hover hints live on the
/// status line.
fn canvas_bottom(
    w: usize,
    size: Option<(u32, u32)>,
    t: &theme::Theme,
    timeline_open: bool,
) -> Line<'static> {
    let edge = Style::default().fg(tool_var(t, "yellow"));
    let word = Style::default().fg(tool_var(t, "dark_foreground"));
    let sep = Style::default().fg(tool_var(t, "selection"));
    let digits = Style::default().fg(tool_var(t, "dark_foreground"));
    let mut head: Vec<Span> = vec![Span::styled("╰─┘".to_string(), edge)];
    let mut head_len = 3;
    head.push(Span::styled("Size".to_string(), word));
    head.push(Span::styled(":".to_string(), sep));
    head_len += 4 + 1;
    match size {
        Some((sw, sh)) => {
            for (n, after) in [(sw, "x"), (sh, "")] {
                let s = n.to_string();
                head_len += s.len();
                head.push(Span::styled(s, digits));
                if !after.is_empty() {
                    head.push(Span::styled(after.to_string(), sep));
                    head_len += 1;
                }
            }
        }
        None => {
            head.push(Span::styled("empty".to_string(), word));
            head_len += 5;
        }
    }
    head.push(Span::styled("└".to_string(), edge));
    head_len += 1;
    // Tail is the rounded corner alone; dashes fill the rest.
    let total = w + 2;
    if head_len + 1 > total {
        let plain = match size {
            Some((sw, sh)) => format!("╰─┘Size:{sw}x{sh}└╯"),
            None => "╰─┘Size:empty└╯".to_string(),
        };
        return Line::from(Span::styled(truncate_to(&plain, total), edge));
    }
    let mut spans = head;
    match frames_group_x(total) {
        Some(start) if start >= head_len => {
            spans.push(Span::styled("─".repeat(start - head_len), edge));
            spans.push(Span::styled("┐".to_string(), edge));
            spans.push(Span::styled(
                frames_label(timeline_open).to_string(),
                Style::default().fg(tool_var(t, "dark_foreground")),
            ));
            spans.push(Span::styled("┌".to_string(), edge));
        }
        _ => spans.push(Span::styled("─".repeat(total - head_len - 1), edge)),
    }
    spans.push(Span::styled("╯".to_string(), edge));
    Line::from(spans)
}

fn is_guard(
    doc: &omaframe::model::Document,
    frame: u32,
    overlays: &[omaframe::model::Layer],
    scratch: &omaframe::model::Layer,
    x: i32,
    y: i32,
) -> bool {
    if doc.is_continuation_with_at(frame, overlays, x, y) {
        return true;
    }
    // Scratch-side wide anchors (pencil typing CJK before commit).
    if x > 0 {
        if let Some(c) = scratch.get(x - 1, y) {
            if c.width() >= 2 {
                return true;
            }
        }
    }
    false
}

/// One canvas cell's paint source: the glyph plus whether onion skinning
/// dims it (a layer that is not the active one, or a ghost frame).
struct Source {
    cell: model::Cell,
    dim: bool,
}

/// Where the canvas paints `(x, y)`: the current frame first, then the onion
/// ghosts under it. `None` outside every frame's content; a ghost's wide
/// character is skipped by the caller's emitted-glyph guard.
fn cell_source(
    app: &App,
    overlays: &[model::Layer],
    ghosts: &[(u32, Vec<model::Layer>)],
    scratch: &model::Layer,
    blank: &model::Layer,
    x: i32,
    y: i32,
) -> Option<Source> {
    if let Some((layer, cell)) = app
        .doc
        .compose_layer_with_at(app.frame, overlays, scratch, x, y)
    {
        return Some(Source {
            cell,
            dim: app.dim_cell(layer, x, y),
        });
    }
    for (frame, ghost) in ghosts {
        if let Some((_, cell)) = app
            .doc
            .compose_layer_with_at(*frame, ghost, blank, x, y)
        {
            return Some(Source { cell, dim: true });
        }
    }
    None
}

pub(crate) fn render_canvas(f: &mut Frame, areas: &LayoutAreas, app: &App, t: &theme::Theme) {
    let cw = areas.canvas.width as i32;
    let ch = areas.canvas.height as i32;
    if cw <= 0 || ch <= 0 {
        return;
    }
    // Boxed canvas: viewport origin in the left border, cursor cell right.
    let outer = outer_of(areas.canvas);
    let w = areas.canvas.width as usize;
    // Empty cells preview on the same surface as transparent-styled cells.
    let empty_style =
        theme::cell_style(&PaintColor::theme("foreground"), None, t, app.preview_dark);
    // Doc -1 guides: the -1 row/column render ┄/┊ in `lighter_background`
    // under content, empty cells only, hidden when off-screen.
    let ruler_style = Style::default().fg(tool_var(t, "lighter_background"));
    let v_rule = -1i64 - app.viewport.0 as i64;
    let h_rule = -1i64 - app.viewport.1 as i64;
    let cursor_style = Style::default()
        .bg(t.highlight)
        .fg(t.bg)
        .add_modifier(Modifier::BOLD);
    // Selected cells render inverted; a single object also shows handles.
    let sel_cells: std::collections::HashSet<(i32, i32)> =
        app.selection_positions().into_iter().collect();
    let marquee = app.marquee;
    // Hover tints the cells a press would grab (Select: a cell run; Move: an
    // object's own glyphs). A picked handle is a solid accent block.
    let hover = app.hover.as_ref();
    let hover_tint: std::collections::HashSet<(i32, i32)> = hover
        .map(|h| h.tint.iter().copied().collect())
        .unwrap_or_default();
    // Handles are chrome drawn one cell outside a single selected object's
    // rect, or on a line's two ends: never on (or committed to) artwork.
    let handles: Vec<(Handle, (i32, i32))> = app
        .selection_handles()
        .map(|hs| hs.positions())
        .unwrap_or_default();
    let hovered_handle = match hover.map(|h| &h.pick) {
        Some(Pick::Handle(h)) => Some(*h),
        _ => None,
    };
    let mut lines: Vec<Line> = Vec::with_capacity(ch as usize);
    let overlays = app.widget_overlays();
    let ghosts = app.onion_ghosts();
    let blank = model::Layer::new();
    let clipped = app.clipped_scratch();
    let scratch: &model::Layer = clipped.as_ref().unwrap_or(&app.scratch);
    // The entered object's own origin guide (`accent`, dimmed) sits behind
    // its canvas content, one row/column outside the interior.
    let object_rule = app
        .entered_rect()
        .map(|r| (r.x - 1 - app.viewport.0, r.y - 1 - app.viewport.1));
    let object_style = Style::default().fg(t.accent).add_modifier(Modifier::DIM);
    // Onion skinning re-inks every cell outside the active layer (and every
    // ghost frame) to this dim role, keeping the glyph.
    let dim_ink = PaintColor::theme("dark_foreground");
    let builder_guides = app.builder_guides();
    for dy in 0..ch {
        let doc_y = app.viewport.1 + dy;
        let mut spans: Vec<Span> = Vec::new();
        // The previous column emitted a wide glyph, so this one is its guard.
        let mut wide_skip = false;
        for dx in 0..cw {
            let doc_x = app.viewport.0 + dx;
            if wide_skip {
                wide_skip = false;
                continue;
            }
            if is_guard(&app.doc, app.frame, &overlays, scratch, doc_x, doc_y) {
                // The wide anchor normally occupies both terminal columns.
                // When that anchor is clipped off the left edge there is no
                // emitted span to cover this column, so render a blank to
                // keep the row aligned with `hit_canvas`.
                if doc_x - 1 < app.viewport.0 {
                    spans.push(Span::styled(" ".to_string(), empty_style));
                }
                continue;
            }
            let on_cursor = (doc_x, doc_y) == app.cursor;
            let in_sel = sel_cells.contains(&(doc_x, doc_y));
            let on_band = marquee.is_some_and(|r| {
                r.contains(doc_x, doc_y)
                    && (doc_x == r.x
                        || doc_x == r.right()
                        || doc_y == r.y
                        || doc_y == r.bottom())
            });
            // Erased markers compose as transparent, so flag them for
            // inversion or the drag rectangle would be invisible until
            // commit. (`get` filters markers out, hence the raw read.)
            let erased_preview = scratch
                .get_raw(doc_x, doc_y)
                .is_some_and(|c| c.is_transparent());
            let source = cell_source(app, &overlays, &ghosts, scratch, &blank, doc_x, doc_y);
            let mut st = match &source {
                Some(src) if src.dim => {
                    theme::cell_style(&dim_ink, None, t, app.preview_dark)
                }
                Some(src) => {
                    theme::cell_style(&src.cell.fg, src.cell.bg.as_ref(), t, app.preview_dark)
                }
                None => empty_style,
            };
            // Text-tool attributes (Bold/Italic toggles) ride on the cell.
            if let Some(src) = &source {
                if src.cell.bold {
                    st = st.add_modifier(Modifier::BOLD);
                }
                if src.cell.italic {
                    st = st.add_modifier(Modifier::ITALIC);
                }
            }
            // Guides show through only where the cell is empty and the
            // origin guides are on; vertical wins the crossing.
            let mut glyph = match &source {
                Some(src) => src.cell.ch.clone(),
                None if !app.options.origin_guides => " ".to_string(),
                None => {
                    let (gx, gy) = (dx as i64, dy as i64);
                    let obj_v =
                        object_rule.is_some_and(|(x, _)| gx == x as i64 && x >= 0 && x < cw);
                    let obj_h =
                        object_rule.is_some_and(|(_, y)| gy == y as i64 && y >= 0 && y < ch);
                    if obj_v {
                        st = object_style;
                        "┊".to_string()
                    } else if obj_h {
                        st = object_style;
                        "┄".to_string()
                    } else if gx == v_rule && v_rule >= 0 && v_rule < cw as i64 {
                        st = ruler_style;
                        "┊".to_string()
                    } else if gy == h_rule && h_rule >= 0 && h_rule < ch as i64 {
                        st = ruler_style;
                        "┄".to_string()
                    } else {
                        " ".to_string()
                    }
                }
            };
            // Builder guides: repeat gutters outside the art bbox, and the
            // text-slot outlines (drawn only where the cell is otherwise
            // empty).
            if let Some(guides) = builder_guides.as_ref() {
                let accent = Style::default().fg(t.accent).add_modifier(Modifier::BOLD);
                let dim = Style::default().fg(tool_var(t, "dark_foreground"));
                let row_hit = guides.rows.contains(&doc_y)
                    && doc_x == guides.bbox.x.saturating_sub(2);
                let col_hit = guides.cols.contains(&doc_x)
                    && doc_y == guides.bbox.y.saturating_sub(2);
                if row_hit && source.is_none() {
                    glyph = "▐".to_string();
                    st = accent;
                } else if col_hit && source.is_none() {
                    glyph = "▄".to_string();
                    st = accent;
                } else if source.is_none() {
                    for slot in &guides.slots {
                        let on_v = (doc_x == slot.x || doc_x == slot.right())
                            && doc_y >= slot.y
                            && doc_y <= slot.bottom();
                        let on_h = (doc_y == slot.y || doc_y == slot.bottom())
                            && doc_x >= slot.x
                            && doc_x <= slot.right();
                        if on_v {
                            glyph = "┊".to_string();
                            st = dim;
                            break;
                        }
                        if on_h {
                            glyph = "┄".to_string();
                            st = dim;
                            break;
                        }
                    }
                }
            }
            if on_cursor {
                st = cursor_style;
            }
            if in_sel || erased_preview {
                // Selected entity cells and eraser rect previews render
                // inverted: swap fg/bg at the terminal level, glyph kept.
                // The cursor cell composes too, so a selection never
                // disappears under the cursor. A live copy flash adds BOLD
                // to the body.
                st = st.add_modifier(Modifier::REVERSED);
                if in_sel && app.copy_flash_live() {
                    st = st.add_modifier(Modifier::BOLD);
                }
            } else if on_band {
                // The live rubber band is a faint accent outline, not a
                // selection bbox: only its edge cells light up.
                st = st.fg(t.accent).add_modifier(Modifier::UNDERLINED);
            }
            // Hover tints the target's own glyphs (no outline, no inversion);
            // inside a live selection it only brightens.
            if hover_tint.contains(&(doc_x, doc_y)) {
                if !(in_sel || erased_preview) {
                    st = st.fg(t.accent);
                }
                st = st.add_modifier(Modifier::BOLD);
            }
            // Handle overlay: a corner diamond or edge square in the accent
            // role, drawn over whatever the cell held. Hovering one turns it
            // into a solid accent block.
            if let Some((h, _)) = handles.iter().find(|(_, p)| *p == (doc_x, doc_y)) {
                glyph = if h.is_corner() || h.is_end() {
                    "◆"
                } else {
                    "■"
                }
                .to_string();
                st = if hovered_handle == Some(*h) {
                    Style::default().bg(t.accent).fg(t.bg)
                } else {
                    Style::default().fg(t.accent).add_modifier(Modifier::BOLD)
                };
            }
            // A width-2 glyph occupies the next column too: skip its guard
            // span, or ellipsize it at the right edge so it cannot clip into
            // the panel border / wrap the row (styles preserved).
            if model::is_wide(&glyph) {
                if dx == cw - 1 {
                    glyph = "…".to_string();
                } else {
                    wide_skip = true;
                }
            }
            spans.push(Span::styled(glyph, st));
        }
        lines.push(Line::from(spans));
    }
    f.render_widget(Paragraph::new(lines), areas.canvas);
    let size = model::content_bounds(&app.doc, app.frame).map(|b| (b.w, b.h));
    let crumb = app.breadcrumb();
    let top = if crumb.len() > 1 {
        canvas_top_crumb(w, &crumb, app.cursor.0, app.cursor.1, t)
    } else {
        canvas_top(
            w,
            app.viewport.0,
            app.viewport.1,
            app.cursor.0,
            app.cursor.1,
            t,
        )
    };
    draw_box(
        f,
        outer,
        top,
        Style::default().fg(tool_var(t, "yellow")),
        canvas_bottom(w, size, t, app.timeline_visible()),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    use ratatui::layout::Rect;

    use omaframe::model::{Cell, Document};

    use crate::app::Tool;
    use crate::ui::frame::fit_to;
    use crate::ui::geometry::compute_layout_mode;
    use crate::ui::test_support::{harness, render_to_buf, render_to_buf_sized, screen_text};

    #[test]
    fn canvas_frame_and_guides() {
        let (mut app, t) = harness();
        app.viewport = (-8, -4);
        app.cursor = (12, 10);
        let buf = render_to_buf_sized(&mut app, &t, 100, 30);
        let areas = compute_layout_mode(Rect::new(0, 0, 100, 30), 3, 3, false);
        let screen = screen_text(&buf);
        assert!(screen.contains("Origin:-8,-4"), "origin:\n{screen}");
        assert!(screen.contains("Cursor:12,10"), "cursor:\n{screen}");
        assert!(screen.contains("Size:1x1"), "size:\n{screen}");
        // Doc -1 guides: vertical at screen col 7, horizontal at row 3;
        // vertical wins the crossing.
        let (ox, oy) = (areas.canvas.x, areas.canvas.y);
        assert_eq!(buf[(ox + 7, oy)].symbol(), "┊");
        assert_eq!(buf[(ox, oy + 3)].symbol(), "┄");
        assert_eq!(buf[(ox + 7, oy + 3)].symbol(), "┊");
        // At origin both guides are off-screen.
        app.viewport = (0, 0);
        let buf = render_to_buf_sized(&mut app, &t, 100, 30);
        assert_eq!(buf[(ox + 7, oy)].symbol(), " ");
        assert_eq!(buf[(ox, oy + 3)].symbol(), " ");
        let empty = screen_text(&render_to_buf(
            &mut App::new(Document::new("t", 80, 24), None),
            &t,
        ));
        assert!(empty.contains("Size:empty"));
    }

    #[test]
    fn selection_handles_render_outside_and_hit_map() {
        let (mut app, t) = harness();
        app.set_tool(Tool::Box);
        app.start_stroke(2, 2, false);
        app.update_stroke(8, 6, false);
        app.end_stroke();
        app.set_tool(Tool::Move);
        app.start_stroke(5, 4, false);
        app.end_stroke();
        let hs = app.selection_handles().expect("box selection");
        let rect = hs.rect.expect("rect handles");
        assert_eq!((rect.x, rect.y, rect.w, rect.h), (2, 2, 7, 5));
        let buf = render_to_buf(&mut app, &t);
        let areas = compute_layout_mode(Rect::new(0, 0, 80, 24), 3, 3, false);
        let at = |x: i32, y: i32| (areas.canvas.x + x as u16, areas.canvas.y + y as u16);
        // Outside corner handle: accent diamond, not on the box's own cell.
        let (hx, hy) = at(1, 1);
        let hcell = &buf[(hx, hy)];
        assert_eq!(hcell.symbol(), "◆");
        assert_eq!(hcell.fg, t.accent);
        assert!(hcell.modifier.contains(Modifier::BOLD));
        let (bx, by) = at(3, 2);
        assert_ne!(buf[(bx, by)].symbol(), "◆");
        // Edge midpoint is a square, one cell outside the top border.
        assert_eq!(buf[at(5, 1)].symbol(), "■");
        // Screen mapping round-trips through hit_canvas + the handle slop.
        let pos = hit_canvas(&areas, &app, at(8, 1).0, at(8, 1).1).expect("on canvas");
        assert_eq!(hs.at(pos.0, pos.1), Some(Handle::NE));
        assert_eq!(
            hs.at(9, 3),
            Some(Handle::E),
            "one cell of slop still grabs the edge"
        );
        assert_eq!(hs.at(5, 4), None, "the box interior is never a handle");
    }

    #[test]
    fn wide_glyph_rendering_and_measuring() {
        // Chrome measuring and truncation cut by cells, never splitting a
        // wide char.
        assert_eq!(truncate_to("漢ab", 2), "漢");
        assert_eq!(truncate_to("漢ab", 3), "漢a");
        assert_eq!(truncate_to("ab", 5), "ab");
        assert_eq!(fit_to("漢", 3), "漢 ");
        let t = theme::defaults();
        assert_eq!(canvas_bottom(20, Some((1, 1)), &t, false).width(), 22);
        assert_eq!(canvas_top(20, 0, 0, 3, 4, &t).width(), 22);
        // A wide char on the canvas's last column ellipsizes rather than
        // bleeding into the border.
        let mut doc = Document::new("t", 80, 24);
        let areas = compute_layout_mode(Rect::new(0, 0, 80, 24), 3, 3, false);
        doc.active_layer_mut().set(
            areas.canvas.width as i32 - 1,
            0,
            Cell::new("漢", PaintColor::theme("foreground"), None),
        );
        let mut app = App::new(doc, None);
        let buf = render_to_buf(&mut app, &t);
        let sx = areas.canvas.x + areas.canvas.width - 1;
        assert_eq!(buf[(sx, areas.canvas.y)].symbol(), "…");
        // A wide anchor clipped off the left edge still keeps columns aligned.
        let mut doc = Document::new("t", 80, 24);
        doc.active_layer_mut()
            .set(0, 5, Cell::new("漢", PaintColor::theme("foreground"), None));
        doc.active_layer_mut()
            .set(2, 5, Cell::new("B", PaintColor::theme("foreground"), None));
        let mut app = App::new(doc, None);
        app.viewport = (1, 0);
        let buf = render_to_buf(&mut app, &t);
        let (sx, sy) = (areas.canvas.x + 1, areas.canvas.y + 5);
        assert_eq!(buf[(sx, sy)].symbol(), "B");
        assert_eq!(hit_canvas(&areas, &app, sx, sy), Some((2, 5)));
    }
}
