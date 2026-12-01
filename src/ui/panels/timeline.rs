//! Timeline panel: transport and frame controls in a toolbar, the frame
//! header, and one row per canvas with its cel state per frame.
//!
//! The panel shares the canvas column, so its geometry is computed from
//! `areas.timeline` (already inset). Render and hit-testing read the same
//! [`TimelineGeom`], so a click always lands on the column it was drawn in.

use ratatui::{
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::Paragraph,
    Frame,
};

use omaframe::theme;

use crate::app::{App, CelMark, TimelineButton, TimelineRow};
use crate::ui::frame::{
    disp_w, draw_box, draw_scrollbar, fit_to, tool_var, tools_bottom, tools_top, truncate_to,
    BarInk,
};
use crate::ui::geometry::{
    bar_track_target, clamp_scroll, contains, hit_bar, outer_of, BarHit, LayoutAreas,
};

/// One frame column's width in cells: the index or duration plus a
/// separating cell, so columns never touch.
const FRAME_W: u16 = 5;
/// Below this inner height the panel draws its frame only.
const MIN_INNER_H: u16 = 3;

/// Geometry shared by the render and the hit-test.
#[derive(Clone, Copy, Debug)]
pub struct TimelineGeom {
    pub outer: ratatui::layout::Rect,
    pub toolbar: ratatui::layout::Rect,
    pub header: ratatui::layout::Rect,
    pub rows: ratatui::layout::Rect,
    pub gutter: u16,
    pub first_frame: usize,
    pub visible_frames: usize,
    pub first_row: usize,
    pub visible_rows: usize,
    pub total_rows: usize,
}

fn pack(rect: ratatui::layout::Rect, y: u16, h: u16) -> ratatui::layout::Rect {
    ratatui::layout::Rect::new(rect.x, y, rect.width, h)
}

/// Resolve the panel's rects, the horizontal frame window and the row window.
/// `None` while the panel is closed or too small to address a cell.
pub fn timeline_geom(areas: &LayoutAreas, app: &App) -> Option<TimelineGeom> {
    let inner = areas.timeline;
    if inner.width < 4 || inner.height < MIN_INNER_H {
        return None;
    }
    let outer = outer_of(inner);
    let toolbar = pack(inner, inner.y, 1);
    let header = pack(inner, inner.y + 2, 1);
    let row_y = inner.y.saturating_add(3);
    let rows_h = inner.height.saturating_sub(3);
    let rows = pack(inner, row_y, rows_h);

    let total_rows = app.timeline_rows().len();
    let frame_area = inner.width.saturating_sub(1); // reserved scrollbar column
    // The gutter keeps at least one frame column and the bar visible.
    let widest = app
        .timeline_rows()
        .iter()
        .map(|row| {
            let (indent, label) = app.timeline_row_label(row);
            indent + disp_w(&label)
        })
        .max()
        .unwrap_or(0) as u16;
    let gutter = (widest + 3)
        .min(inner.width.saturating_sub(FRAME_W + 1))
        .max(3);
    let columns = frame_area.saturating_sub(gutter) / FRAME_W;
    let len = app.frame_count();
    let visible_frames = columns.max(1) as usize;
    let first_frame = app
        .timeline_scroll_x
        .min(len.saturating_sub(visible_frames));
    let visible_rows = rows_h as usize;
    let first_row = clamp_scroll(app.timeline_rows_scroll, total_rows, visible_rows);
    Some(TimelineGeom {
        outer,
        toolbar,
        header,
        rows,
        gutter,
        first_frame,
        visible_frames,
        first_row,
        visible_rows,
        total_rows,
    })
}

/// Number of frame columns the panel can show at the current width.
pub fn timeline_visible_frames(areas: &LayoutAreas, app: &App) -> usize {
    timeline_geom(areas, app)
        .map(|g| g.visible_frames)
        .unwrap_or(1)
}

fn button_selected(button: TimelineButton, app: &App) -> bool {
    matches!(button, TimelineButton::PlayPause) && app.is_playing()
}

fn button_label(button: TimelineButton, app: &App) -> String {
    match button {
        TimelineButton::First => "⏮".to_string(),
        TimelineButton::Prev => "◀".to_string(),
        TimelineButton::PlayPause => {
            if app.is_playing() {
                "⏸".to_string()
            } else {
                "▶".to_string()
            }
        }
        TimelineButton::Next => "▶".to_string(),
        TimelineButton::Last => "⏭".to_string(),
        TimelineButton::Readout => format!("{:02}/{:02}", app.frame + 1, app.frame_count()),
        TimelineButton::Fps => format!("{} fps", app.doc.frames.fps),
        TimelineButton::Loop => match app.doc.frames.loop_mode {
            omaframe::model::LoopMode::Once => "once".to_string(),
            omaframe::model::LoopMode::Loop => "loop".to_string(),
            omaframe::model::LoopMode::PingPong => "ping".to_string(),
        },
        TimelineButton::Add => "+".to_string(),
        TimelineButton::Duplicate => "⧉".to_string(),
        TimelineButton::Hold => "─".to_string(),
        TimelineButton::Delete => "\u{F52F}".to_string(),
    }
}

/// Toolbar controls with their x offset and label, left-aligned transport
/// first and the structural buttons right-aligned when there is room.
pub fn toolbar_layout(app: &App, width: u16) -> Vec<(TimelineButton, u16, String)> {
    let mut out: Vec<(TimelineButton, u16, String)> = Vec::new();
    let transport = [
        TimelineButton::First,
        TimelineButton::Prev,
        TimelineButton::PlayPause,
        TimelineButton::Next,
        TimelineButton::Last,
    ];
    let mut x: u16 = 1;
    for button in transport {
        let label = button_label(button, app);
        let w = disp_w(&label) as u16;
        if x + w + 1 > width {
            return out;
        }
        out.push((button, x, label));
        x += w + 1;
    }
    // Structural buttons hug the right edge when they fit.
    let structural = [
        TimelineButton::Add,
        TimelineButton::Duplicate,
        TimelineButton::Hold,
        TimelineButton::Delete,
    ];
    let struct_w: u16 = structural
        .iter()
        .map(|b| disp_w(&button_label(*b, app)) as u16 + 1)
        .sum();
    let mut right = width;
    if x + struct_w <= width {
        right = width - struct_w;
        let mut rx = right;
        for button in structural {
            let label = button_label(button, app);
            out.push((button, rx, label));
            rx += disp_w(&button_label(button, app)) as u16 + 1;
        }
    }
    let mut put = |button: TimelineButton, x: &mut u16| {
        let label = button_label(button, app);
        let w = disp_w(&label) as u16;
        if *x + w < right {
            out.push((button, *x, label));
            *x += w + 1;
        }
    };
    x += 1;
    put(TimelineButton::Fps, &mut x);
    put(TimelineButton::Readout, &mut x);
    put(TimelineButton::Loop, &mut x);
    out.sort_by_key(|(_, x, _)| *x);
    out
}

/// Where a click (or hover) in the timeline lands.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum TimelineHit {
    Button(TimelineButton),
    /// Frame header cell (playhead).
    Header(usize),
    /// A row's gutter (activates that canvas, or selects a track's object).
    RowLabel(TimelineRow),
    /// One canvas's cel (or one track's key cell) on one frame.
    Cel(TimelineRow, usize),
    Bar(BarHit),
}

pub fn hit_timeline(
    areas: &LayoutAreas,
    app: &App,
    col: u16,
    row: u16,
) -> Option<TimelineHit> {
    let g = timeline_geom(areas, app)?;
    if !contains(g.outer, col, row) {
        return None;
    }
    // The rows bar owns its column before any cel hit.
    if g.rows.height > 0 {
        if let Some(bar) = hit_bar(g.rows, g.total_rows, g.first_row, col, row) {
            return Some(TimelineHit::Bar(bar));
        }
    }
    if contains(g.toolbar, col, row) {
        for (button, x, label) in toolbar_layout(app, g.toolbar.width) {
            if col >= g.toolbar.x + x && col < g.toolbar.x + x + disp_w(&label) as u16 {
                return Some(TimelineHit::Button(button));
            }
        }
        return None;
    }
    if contains(g.header, col, row) {
        return frame_at(&g, col)
            .filter(|frame| *frame < app.frame_count())
            .map(TimelineHit::Header);
    }
    if contains(g.rows, col, row) && col < g.rows.x + g.rows.width.saturating_sub(1) {
        let index = g.first_row + (row - g.rows.y) as usize;
        let rows = app.timeline_rows();
        let canvas = rows.get(index)?.clone();
        if col < g.rows.x + g.gutter {
            return Some(TimelineHit::RowLabel(canvas));
        }
        return frame_at(&g, col)
            .filter(|frame| *frame < app.frame_count())
            .map(|frame| TimelineHit::Cel(canvas, frame));
    }
    None
}

/// The frame index of a screen column in the header window, for scrubbing and
/// Shift-drag reordering.
pub fn timeline_frame_under(areas: &LayoutAreas, app: &App, col: u16) -> Option<usize> {
    let g = timeline_geom(areas, app)?;
    frame_at(&g, col).filter(|f| *f < app.frame_count())
}

/// The frame index of a column inside the frame grid, if it is one.
pub fn frame_at(g: &TimelineGeom, col: u16) -> Option<usize> {
    let start = g.header.x + g.gutter;
    if col < start {
        return None;
    }
    let col_in = col - start;
    if col_in as usize >= g.visible_frames * FRAME_W as usize {
        return None;
    }
    Some(g.first_frame + (col_in / FRAME_W) as usize)
}

fn cel_cell(mark: CelMark) -> (&'static str, bool) {
    match mark {
        CelMark::Own => ("●", false),
        CelMark::Empty => ("○", true),
        CelMark::Hold => ("─", true),
    }
}

fn header_text(app: &App, idx: usize) -> String {
    // One cell stays blank at the end (fit_to pads), so a `·250` duration
    // never runs into the next frame number.
    if app.frame_ms_custom(idx) {
        truncate_to(
            &format!("·{}", app.frame_ms(idx)),
            FRAME_W.saturating_sub(1) as usize,
        )
    } else {
        truncate_to(
            &format!("{:02}", idx + 1),
            FRAME_W.saturating_sub(1) as usize,
        )
    }
}

/// One toolbar row: transport, fps field, frame counter, loop mode and the
/// structural buttons. A live fps/duration field takes the row over.
fn toolbar_line(app: &App, t: &theme::Theme, width: usize) -> Line<'static> {
    let foreground = Style::default().fg(tool_var(t, "foreground"));
    let dim = Style::default().fg(tool_var(t, "dark_foreground"));
    let accent = Style::default().fg(t.accent).add_modifier(Modifier::BOLD);
    let red = theme::resolve(omaframe::model::PaintColor::theme("red"), t);
    if let Some(edit) = app.timeline_edit.as_ref() {
        let label = match edit.kind {
            crate::app::TimelineEditKind::Fps => "fps".to_string(),
            crate::app::TimelineEditKind::Duration(idx) => format!("frame {:02} ms", idx + 1),
        };
        let mut text = format!(" {label} ");
        let prefix_w = disp_w(&text);
        let mut spans = vec![
            Span::styled(" ".to_string(), Style::default()),
            Span::styled(text.clone(), dim),
        ];
        let room = width.saturating_sub(prefix_w + 1);
        text = truncate_to(&edit.buffer, room);
        let used = disp_w(&text);
        spans.push(Span::styled(
            text,
            Style::default().fg(tool_var(t, "background")).bg(t.accent),
        ));
        spans.push(Span::styled(
            "█".to_string(),
            Style::default().fg(t.accent).add_modifier(Modifier::BOLD),
        ));
        let used = prefix_w + used + 1;
        if used < width {
            spans.push(Span::styled(" ".repeat(width - used), Style::default()));
        }
        return Line::from(spans);
    }
    let mut spans: Vec<Span<'static>> = vec![Span::styled(" ".to_string(), Style::default())];
    let mut used = 1usize;
    for (button, x, label) in toolbar_layout(app, width as u16) {
        let target = x as usize;
        if target < used {
            continue;
        }
        // Pad to the control's cell so render and hit-test agree exactly.
        spans.push(Span::styled(" ".repeat(target - used), Style::default()));
        used = target;
        let hovered = app.timeline_button_hover == Some(button);
        let mut style = if button == TimelineButton::Delete {
            Style::default().fg(red)
        } else if !button.clickable() {
            dim
        } else if button_selected(button, app) {
            accent
        } else {
            foreground
        };
        if hovered && button.clickable() {
            style = style.fg(t.accent);
        }
        if button == TimelineButton::Delete
            && app.pending_delete_frame == Some(app.frame as usize)
        {
            style = style.add_modifier(Modifier::REVERSED);
        }
        let w = disp_w(&label);
        spans.push(Span::styled(label, style));
        used += w;
    }
    if used < width {
        spans.push(Span::styled(" ".repeat(width - used), Style::default()));
    }
    Line::from(spans)
}

/// Frame header row: frame numbers (or a `·ms` duration when a frame has its
/// own) with the current frame as an accent block.
fn header_line(app: &App, g: &TimelineGeom, t: &theme::Theme, width: usize) -> Line<'static> {
    let dim = Style::default().fg(tool_var(t, "dark_foreground"));
    let foreground = Style::default().fg(tool_var(t, "foreground"));
    let mut spans: Vec<Span<'static>> = Vec::new();
    let gutter = g.gutter as usize;
    spans.push(Span::styled(" ".repeat(gutter.min(width)), dim));
    let mut used = gutter.min(width);
    for col in 0..g.visible_frames {
        let idx = g.first_frame + col;
        if idx >= app.frame_count() {
            let w = FRAME_W as usize;
            if used + w > width {
                break;
            }
            spans.push(Span::styled(" ".repeat(w), Style::default()));
            used += w;
            continue;
        }
        let text = fit_to(&header_text(app, idx), FRAME_W as usize);
        let current = idx == app.frame as usize;
        let hovered = app.timeline_header_hover == Some(idx);
        let style = if current {
            Style::default().fg(tool_var(t, "background")).bg(t.accent)
        } else if hovered {
            Style::default().fg(t.accent)
        } else {
            foreground
        };
        spans.push(Span::styled(text, style));
        used += FRAME_W as usize;
    }
    if used < width {
        spans.push(Span::styled(" ".repeat(width - used), Style::default()));
    }
    Line::from(spans)
}

/// One grid row: a canvas's name and its cel per frame, or a property track's
/// name and its key cells. A track shows `◆` where it has a key and `─` over
/// the frames it holds or ramps from its first key; frames before that are
/// blank.
fn row_line(
    app: &App,
    g: &TimelineGeom,
    t: &theme::Theme,
    width: usize,
    canvas: TimelineRow,
) -> Line<'static> {
    let foreground = Style::default().fg(tool_var(t, "foreground"));
    let dim = Style::default().fg(tool_var(t, "dark_foreground"));
    let background = tool_var(t, "background");
    let track = App::track_row(&canvas);
    let active = app.timeline_row_active(&canvas);
    let hovered = app.timeline_hover.as_ref() == Some(&canvas);
    let (indent, label) = app.timeline_row_label(&canvas);
    let gutter = g.gutter as usize;
    let name_room = gutter.saturating_sub(1 + indent);
    let text = format!(" {}{}", " ".repeat(indent), truncate_to(&label, name_room));
    let keys = app.track_key_frames(&canvas);
    let first_key = keys.first().copied();
    let mut spans: Vec<Span<'static>> = Vec::new();
    let name_style = if active {
        Style::default().fg(background).bg(t.accent)
    } else if hovered {
        Style::default().fg(t.accent)
    } else if track {
        dim
    } else {
        foreground
    };
    let used = disp_w(&text).min(gutter);
    spans.push(Span::styled(text, name_style));
    if used < gutter {
        let pad = " ".repeat(gutter - used);
        let style = if active {
            Style::default().fg(t.accent).bg(t.accent)
        } else {
            Style::default()
        };
        spans.push(Span::styled(pad, style));
    }
    let mut used = gutter;
    let mut frame = g.first_frame;
    while used + FRAME_W as usize <= width {
        let (glyph, soft) = if frame >= app.frame_count() {
            (" ", true)
        } else if track {
            if keys.binary_search(&(frame as u32)).is_ok() {
                ("◆", false)
            } else if first_key.is_some_and(|first| frame >= first as usize) {
                ("─", true)
            } else {
                (" ", true)
            }
        } else {
            let mark = app.cel_mark(&canvas, frame).unwrap_or(CelMark::Hold);
            cel_cell(mark)
        };
        let current = frame == app.frame as usize;
        let cel_hovered = app
            .timeline_cel_hover
            .as_ref()
            .is_some_and(|(row, f)| *row == canvas && *f == frame);
        let mut style = if current {
            Style::default().fg(background).bg(t.accent)
        } else if soft {
            dim
        } else {
            foreground
        };
        if cel_hovered && !current {
            style = style.fg(t.accent).add_modifier(Modifier::BOLD);
        }
        if track && !soft && !current {
            style = style.add_modifier(Modifier::BOLD);
        }
        let mut cell = format!(" {glyph} ");
        while disp_w(&cell) < FRAME_W as usize {
            cell.push(' ');
        }
        spans.push(Span::styled(cell, style));
        used += FRAME_W as usize;
        frame += 1;
        if frame >= g.first_frame + g.visible_frames {
            break;
        }
    }
    if used < width {
        spans.push(Span::styled(" ".repeat(width - used), Style::default()));
    }
    Line::from(spans)
}

pub(crate) fn render_timeline(f: &mut Frame, areas: &LayoutAreas, app: &App, t: &theme::Theme) {
    let inner = areas.timeline;
    if inner.width < 2 || inner.height < 2 {
        return;
    }
    let outer = outer_of(inner);
    let w = outer.width.saturating_sub(2) as usize;
    draw_box(
        f,
        outer,
        tools_top(w, "Timeline", t),
        Style::default().fg(tool_var(t, "yellow")),
        tools_bottom(w, t),
    );
    let Some(g) = timeline_geom(areas, app) else {
        return;
    };
    let inner_w = areas.timeline.width as usize;
    let mut lines: Vec<Line> = Vec::new();
    lines.push(toolbar_line(app, t, inner_w));
    // Divider under the toolbar: yellow ends over a selection run.
    lines.push(Line::from(vec![
        Span::styled("├", Style::default().fg(tool_var(t, "yellow"))),
        Span::styled(
            "─".repeat(inner_w.saturating_sub(2)),
            Style::default().fg(tool_var(t, "selection")),
        ),
        Span::styled("┤", Style::default().fg(tool_var(t, "yellow"))),
    ]));
    lines.push(header_line(app, &g, t, inner_w));
    let rows = app.timeline_rows();
    for r in 0..g.visible_rows {
        let index = g.first_row + r;
        match rows.get(index).cloned() {
            Some(canvas) => lines.push(row_line(app, &g, t, inner_w, canvas)),
            None => lines.push(Line::from(Span::styled(
                " ".repeat(inner_w),
                Style::default(),
            ))),
        }
    }
    f.render_widget(Paragraph::new(lines), areas.timeline);
    if g.rows.height > 0 {
        draw_scrollbar(
            f,
            g.rows,
            g.total_rows,
            g.first_row,
            &BarInk::panel(t),
        );
    }
}

/// Scroll the frame window / the row window from the wheel: Shift scrolls
/// frames, plain scrolls rows. Returns true when the timeline owned it.
pub fn timeline_wheel(
    app: &mut App,
    areas: &LayoutAreas,
    col: u16,
    row: u16,
    dir: i32,
    shift: bool,
) -> bool {
    if !contains(areas.timeline, col, row) {
        return false;
    }
    if shift {
        let vis = timeline_visible_frames(areas, app).max(1);
        let max = app.frame_count().saturating_sub(vis);
        let next = (app.timeline_scroll_x as i32 + dir * 2).clamp(0, max as i32);
        app.timeline_scroll_x = next as usize;
        return true;
    }
    // The fps field steps on the wheel, live edit or not.
    if app.timeline_edit_active() {
        if let Some(g) = timeline_geom(areas, app) {
            if contains(g.toolbar, col, row) {
                app.timeline_edit_step(dir);
                return true;
            }
        }
    }
    if matches!(hit_timeline(areas, app, col, row), Some(TimelineHit::Button(TimelineButton::Fps)))
    {
        let next = app.doc.frames.fps as i32 + dir;
        app.set_fps(next.clamp(crate::app::FPS_MIN as i32, crate::app::FPS_MAX as i32) as u32);
        return true;
    }
    if let Some(g) = timeline_geom(areas, app) {
        if g.rows.height > 0 && contains(g.rows, col, row) {
            if let Some(bar) = hit_bar(g.rows, g.total_rows, g.first_row, col, row) {
                match bar {
                    BarHit::Up => app.scroll_timeline_rows(-1, g.total_rows, g.visible_rows),
                    BarHit::Down => app.scroll_timeline_rows(1, g.total_rows, g.visible_rows),
                    BarHit::Jump(tr) => {
                        app.timeline_rows_scroll =
                            bar_track_target(g.total_rows, g.visible_rows, tr);
                    }
                }
                return true;
            }
            app.scroll_timeline_rows(dir, g.total_rows, g.visible_rows);
            return true;
        }
    }
    true
}

impl App {
    pub fn scroll_timeline_rows(&mut self, dir: i32, total: usize, visible: usize) {
        let max = total.saturating_sub(visible.max(1));
        self.timeline_rows_scroll =
            (self.timeline_rows_scroll as i32 + dir).clamp(0, max as i32) as usize;
    }
}

/// Open the timeline when its `▸ frames` affordance on the canvas bottom
/// border is clicked; the caller checks the rect.
pub fn over_timeline(areas: &LayoutAreas, col: u16, row: u16) -> bool {
    contains(areas.timeline, col, row) || contains(areas.timeline_edge, col, row)
}
