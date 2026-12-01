//! Widget builder panel: name/category/target style, repeat-line commands,
//! slot list and a live stretched preview. Replaces the Widgets box (and the
//! layers box) while a builder document is open.

use ratatui::{
    layout::Rect,
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::Paragraph,
    Frame,
};

use omaframe::theme;
use omaframe::widgets::freeform;

use crate::app::{App, BuilderEditKind};
use crate::ui::frame::{
    clip_spans, disp_w, draw_scrollbar, fit_to, panel_frame, tool_var, truncate_ellipsis,
    truncate_to, BarInk,
};
use crate::ui::geometry::{clamp_scroll, contains, hit_bar, outer_of, BarHit, LayoutAreas};

/// Fixed header rows before the slot list: name, category, style, repeats,
/// add slot, import, save buttons, frame strip, timing row.
pub const HEADER_ROWS: usize = 9;
/// Preview block at the bottom: header + two rendered rows.
pub const PREVIEW_ROWS: usize = 3;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BuilderHit {
    Name,
    Category,
    StylePrev,
    StyleNext,
    ToggleRow,
    ToggleCol,
    AddSlot,
    ImportCast,
    Save,
    SaveAs,
    Frame(usize),
    FramePrev,
    FrameNext,
    FrameAdd,
    FrameDelete,
    FrameMs,
    Fps,
    Loop,
    PreviewPlay,
    Slot(usize),
    SlotAlign(usize),
    SlotDelete(usize),
}

/// Clickable frame buttons in the strip's content width: `(frame, x, width)`,
/// plus the paging arrows and the `+`/`x` tail cells. Shared by render and
/// hit-testing so they can never disagree.
fn frame_strip(
    builder: &crate::app::WidgetBuilder,
    count: usize,
    cw: usize,
) -> Vec<(usize, usize, usize)> {
    let start = builder.strip.min(count.saturating_sub(1));
    let end = cw.saturating_sub(4);
    let mut out = Vec::new();
    let mut x = 2usize;
    for idx in start..count {
        let w = idx.to_string().len() + 1;
        if x + w > end {
            break;
        }
        out.push((idx, x, w));
        x += w;
    }
    out
}

/// Frame buttons the strip currently shows (the paging window's size).
pub fn builder_frame_visible(areas: &LayoutAreas, app: &App) -> usize {
    let Some(builder) = app.builder.as_ref() else {
        return 0;
    };
    frame_strip(builder, app.doc.frames.len().max(1), content_w(areas)).len()
}

/// Slot list viewport: rows between the header and the preview block.
fn slot_rect(areas: &LayoutAreas) -> Rect {
    let h = areas.widget_rows.height as usize;
    let top = HEADER_ROWS.min(h);
    Rect::new(
        areas.widget_rows.x,
        areas.widget_rows.y + top as u16,
        areas.widget_rows.width,
        h.saturating_sub(top + PREVIEW_ROWS) as u16,
    )
}

fn preview_rect(areas: &LayoutAreas) -> Rect {
    let h = areas.widget_rows.height as usize;
    let top = h.saturating_sub(PREVIEW_ROWS);
    Rect::new(
        areas.widget_rows.x,
        areas.widget_rows.y + top as u16,
        areas.widget_rows.width,
        (h - top) as u16,
    )
}

/// Content width of the builder panel: the inner width minus the reserved
/// scrollbar column.
fn content_w(areas: &LayoutAreas) -> usize {
    (areas.widget_rows.width as usize).saturating_sub(1)
}

/// Slot-list scrollbar clicks.
pub fn hit_builder_bar(
    areas: &LayoutAreas,
    app: &App,
    col: u16,
    row: u16,
) -> Option<BarHit> {
    let (rect, total, scroll) = builder_bar(areas, app);
    hit_bar(rect, total, scroll, col, row)
}

/// Bar rect, total slot rows and scroll offset of the builder's slot list.
pub fn builder_bar(areas: &LayoutAreas, app: &App) -> (Rect, usize, usize) {
    let (total, scroll) = app
        .builder
        .as_ref()
        .map(|b| (b.slots.len(), b.scroll))
        .unwrap_or((0, 0));
    (slot_rect(areas), total, scroll)
}

/// Map a click in the builder panel to its affordance.
pub fn hit_builder(areas: &LayoutAreas, app: &App, col: u16, row: u16) -> Option<BuilderHit> {
    let builder = app.builder.as_ref()?;
    if !contains(areas.widget_rows, col, row) {
        return None;
    }
    let cw = content_w(areas);
    let off = col.saturating_sub(areas.widget_rows.x) as usize;
    // The bar column belongs to the scrollbar on every row.
    if off >= cw {
        return None;
    }
    let line = (row - areas.widget_rows.y) as usize;
    match line {
        0 => return Some(BuilderHit::Name),
        1 => return Some(BuilderHit::Category),
        2 => {
            return Some(if off == 0 {
                BuilderHit::StylePrev
            } else {
                BuilderHit::StyleNext
            })
        }
        3 => {
            // Row button, then the column button beside it.
            return Some(if off < 6 {
                BuilderHit::ToggleRow
            } else {
                BuilderHit::ToggleCol
            });
        }
        4 => return Some(BuilderHit::AddSlot),
        5 => return Some(BuilderHit::ImportCast),
        6 => {
            return Some(if off < 5 {
                BuilderHit::Save
            } else {
                BuilderHit::SaveAs
            })
        }
        7 => {
            if off == 0 {
                return Some(BuilderHit::FramePrev);
            }
            if off == 1 {
                return Some(BuilderHit::FrameNext);
            }
            if off + 4 >= cw {
                return Some(if off + 1 == cw {
                    BuilderHit::FrameDelete
                } else {
                    BuilderHit::FrameAdd
                });
            }
            let count = app.doc.frames.len().max(1);
            return frame_strip(builder, count, cw)
                .into_iter()
                .find(|(_, x, w)| off >= *x && off < x + w)
                .map(|(idx, _, _)| BuilderHit::Frame(idx));
        }
        8 => {
            let ms_w = format!(" {}ms", app.frame_ms(app.frame as usize)).len();
            let fps_w = format!("{}fps", app.doc.frames.fps).len();
            return Some(if off < ms_w {
                BuilderHit::FrameMs
            } else if off > ms_w && off < ms_w + 1 + fps_w {
                BuilderHit::Fps
            } else {
                BuilderHit::Loop
            });
        }
        _ => {}
    }
    let preview = preview_rect(areas);
    if contains(preview, col, row) && row == preview.y && off >= 10 {
        return Some(BuilderHit::PreviewPlay);
    }
    let list = slot_rect(areas);
    if !contains(list, col, row) {
        return None;
    }
    let scroll = clamp_scroll(builder.scroll, builder.slots.len(), list.height as usize);
    let idx = scroll + (row - list.y) as usize;
    if idx >= builder.slots.len() {
        return None;
    }
    if off + 1 == cw {
        Some(BuilderHit::SlotDelete(idx))
    } else if off >= cw.saturating_sub(8) {
        Some(BuilderHit::SlotAlign(idx))
    } else {
        Some(BuilderHit::Slot(idx))
    }
}

pub(crate) fn render_builder(f: &mut Frame, areas: &LayoutAreas, app: &App, t: &theme::Theme) {
    let outer = outer_of(areas.widget_rows);
    let w = areas.widget_rows.width as usize;
    if outer.height < 3 || w == 0 {
        return;
    }
    let Some(builder) = app.builder.as_ref() else {
        return;
    };
    let cw = content_w(areas);
    panel_frame(f, outer, "Widget", t);
    let accent = Style::default()
        .fg(tool_var(t, "accent"))
        .add_modifier(Modifier::BOLD);
    let body = Style::default().fg(tool_var(t, "foreground"));
    let value = Style::default().fg(tool_var(t, "light_foreground"));
    let dim = Style::default().fg(tool_var(t, "dark_foreground"));
    let red = Style::default().fg(tool_var(t, "red"));
    let edit_ink = Style::default()
        .fg(tool_var(t, "background"))
        .bg(tool_var(t, "accent"))
        .add_modifier(Modifier::BOLD);
    let editing = builder.edit.as_ref().map(|e| e.kind);
    let edit_text = |buffer: &str| format!("{buffer}█");
    let mut lines: Vec<Line> = Vec::new();
    // 0: name.
    let name_value = match editing {
        Some(BuilderEditKind::Name | BuilderEditKind::SaveAs) => {
            (edit_text(&builder.edit.as_ref().expect("checked").buffer), edit_ink)
        }
        _ => (builder.name.clone(), value),
    };
    lines.push(label_value("name", &name_value.0, name_value.1, cw, body));
    // 1: category.
    let category = match editing {
        Some(BuilderEditKind::Category) => (
            edit_text(&builder.edit.as_ref().expect("checked").buffer),
            edit_ink,
        ),
        _ => (builder.category.clone(), value),
    };
    lines.push(label_value("category", &category.0, category.1, cw, body));
    // 2: target style picker.
    let style_row = format!("◂ {} ▸", builder.style);
    let style_text = truncate_ellipsis(&style_row, cw);
    lines.push(Line::from(Span::styled(style_text, value)));
    // 3: repeat commands as two clickable buttons.
    let mut repeat = vec![
        Span::styled(" + row", accent),
        Span::styled("  + col", accent),
        Span::styled(" · ", dim),
        Span::styled(
            format!("r{} c{}", builder.repeat_rows.len(), builder.repeat_cols.len()),
            dim,
        ),
    ];
    let used: usize = repeat.iter().map(|s| disp_w(&s.content)).sum();
    clip_spans(&mut repeat, cw);
    if used < cw {
        repeat.push(Span::styled(" ".repeat(cw - used), Style::default()));
    }
    lines.push(Line::from(repeat));
    // 4: add slot.
    lines.push(Line::from(Span::styled(truncate_to(" + text slot", cw), accent)));
    // 5: import a cast.
    lines.push(Line::from(Span::styled(truncate_to(" import .cast", cw), accent)));
    // 6: save buttons.
    let mut save = vec![
        Span::styled(" Save", accent),
        Span::styled("  Save As", accent),
    ];
    let used: usize = save.iter().map(|s| disp_w(&s.content)).sum();
    clip_spans(&mut save, cw);
    if used < cw {
        save.push(Span::styled(" ".repeat(cw - used), Style::default()));
    }
    lines.push(Line::from(save));
    // 7: frame strip. Arrows page, the numbers select a frame, `+` copies the
    // current one and `x` deletes (two-step, red while armed).
    let count = app.doc.frames.len().max(1);
    let frames = frame_strip(builder, count, cw);
    let mut strip: Vec<Span> = Vec::new();
    let mut used = 0usize;
    strip.push(Span::styled("‹›", dim));
    used += 2;
    for (idx, x, w) in &frames {
        if *x > used {
            strip.push(Span::styled(" ".repeat(x - used), Style::default()));
            used = *x;
        }
        let label = format!(" {}", idx + 1);
        let ink = if app.frame as usize == *idx { edit_ink } else { body };
        strip.push(Span::styled(fit_to(&label, *w), ink));
        used += *w;
    }
    if used < cw.saturating_sub(4) {
        strip.push(Span::styled(" ".repeat(cw - 4 - used), Style::default()));
    }
    strip.push(Span::styled(" + ", accent));
    let armed = app.pending_delete_frame == Some(app.frame as usize);
    strip.push(Span::styled("x", if armed { Style::default().fg(tool_var(t, "red")).add_modifier(Modifier::REVERSED) } else { red }));
    lines.push(Line::from(strip));
    // 8: timing row: per-frame ms, fps and loop, all clickable fields.
    let timing = match &app.timeline_edit {
        Some(edit) => match edit.kind {
            crate::app::TimelineEditKind::Fps => {
                format!(" fps {}█", edit.buffer)
            }
            crate::app::TimelineEditKind::Duration(_) => {
                format!(" frame {:02} ms {}█", app.frame + 1, edit.buffer)
            }
        },
        None => format!(
            " {}ms {}fps {}",
            app.frame_ms(app.frame as usize),
            app.doc.frames.fps,
            app.doc.frames.loop_mode.as_str()
        ),
    };
    let timing_ink = if app.timeline_edit.is_some() { edit_ink } else { value };
    lines.push(Line::from(Span::styled(truncate_to(&timing, cw), timing_ink)));
    // Slot list.
    let list = slot_rect(areas);
    let gh = list.height as usize;
    let scroll = clamp_scroll(builder.scroll, builder.slots.len(), gh);
    for r in 0..gh {
        let Some(idx) = builder.slots.get(scroll + r).map(|_| scroll + r) else {
            lines.push(Line::from(Span::styled(
                " ".repeat(cw),
                Style::default(),
            )));
            continue;
        };
        let slot = &builder.slots[idx];
        let renaming = editing == Some(BuilderEditKind::SlotRename) && builder.edit.as_ref().map(|e| e.slot) == Some(Some(idx));
        let (name, ink) = if renaming {
            (
                edit_text(&builder.edit.as_ref().expect("checked").buffer),
                edit_ink,
            )
        } else {
            (slot.name.clone(), if builder.slot_sel == Some(idx) { accent } else { body })
        };
        let tail = format!("{} ", slot.align.label());
        let mut spans = vec![Span::styled(
            truncate_ellipsis(&format!(" {name}"), cw.saturating_sub(disp_w(&tail) + 1)),
            ink,
        )];
        let mut used: usize = spans.iter().map(|s| disp_w(&s.content)).sum();
        let pad = cw.saturating_sub(used + disp_w(&tail) + 1);
        spans.push(Span::styled(" ".repeat(pad), Style::default()));
        used += pad + disp_w(&tail);
        spans.push(Span::styled(tail, dim));
        if used < cw {
            spans.push(Span::styled("x", red));
        }
        lines.push(Line::from(spans));
    }
    // Preview: the current art stretched +6 cols / +2 rows.
    let preview = preview_rect(areas);
    if areas.widget_rows.height as usize > HEADER_ROWS + PREVIEW_ROWS && preview.height >= 2 {
        let playing = builder.preview_since.is_some();
        lines.push(Line::from(vec![
            Span::styled(" ~Preview~ ", dim),
            Span::styled(if playing { "⏸ pause" } else { "▶ play" }, accent),
        ]));
        let frame = app.builder_preview_frame();
        let def = app.builder_def();
        let cells = def
            .as_ref()
            .map(|def| {
                let (dw, dh) = def.default_size();
                freeform::render_at(def, &def.default_props(), dw + 6, dh + 2, frame)
            })
            .unwrap_or_default();
        let height = (preview.height as usize).saturating_sub(1).min(2);
        for row in 0..height {
            let mut spans: Vec<Span> = Vec::new();
            let mut col = 0usize;
            let mut skip = 0usize;
            while col < cw {
                if skip > 0 {
                    skip -= 1;
                    col += 1;
                    continue;
                }
                let cell = cells
                    .iter()
                    .find(|((x, y), _)| *y == row as i32 && *x == col as i32)
                    .map(|(_, c)| c);
                match cell {
                    Some(cell) => {
                        let cw = cell.width().max(1);
                        let mut ink = Style::default().fg(theme::resolve(cell.fg.clone(), t));
                        if let Some(bg) = &cell.bg {
                            ink = ink.bg(theme::resolve(bg, t));
                        }
                        if cell.bold {
                            ink = ink.add_modifier(Modifier::BOLD);
                        }
                        if cell.italic {
                            ink = ink.add_modifier(Modifier::ITALIC);
                        }
                        spans.push(Span::styled(cell.ch.clone(), ink));
                        skip = cw.saturating_sub(1);
                        col += 1;
                    }
                    None => {
                        spans.push(Span::styled(" ", Style::default()));
                        col += 1;
                    }
                }
            }
            lines.push(Line::from(spans));
        }
    }
    f.render_widget(Paragraph::new(lines), areas.widget_rows);
    draw_scrollbar(f, list, builder.slots.len(), scroll, &BarInk::panel(t));
}

fn label_value(label: &str, text: &str, ink: Style, w: usize, body: Style) -> Line<'static> {
    let label = truncate_ellipsis(&format!(" {label}"), 10);
    let mut spans = vec![Span::styled(label.clone(), body)];
    let used = disp_w(&label);
    let text = truncate_ellipsis(text, w.saturating_sub(used + 1));
    let pad = w.saturating_sub(used + disp_w(&text));
    spans.push(Span::styled(" ".repeat(pad), Style::default()));
    spans.push(Span::styled(text, ink));
    Line::from(spans)
}
