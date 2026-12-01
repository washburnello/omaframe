//! Inspector panel: the single selected widget's schema fields, list items
//! and colour roles, with inline edit display, the shared scrollbar and the
//! row hit map.

use ratatui::{
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::Paragraph,
    Frame,
};

use omaframe::model::PropValue;
use omaframe::theme;
use omaframe::widgets::{self, FieldType};

use crate::app::{
    field_animatable, field_display, field_flag, item_display, App, EditTarget, InspRow, KeyMark,
};
use crate::ui::frame::{
    disp_w, draw_scrollbar, panel_frame, tool_var, truncate_ellipsis, truncate_to, BarInk,
};
use crate::ui::geometry::{
    clamp_scroll, contains, hit_bar, outer_of, LayoutAreas, BarHit,
};

/// One screen row mapped back to its inspector row. `delete` marks the
/// per-item remove affordance in the last content column, `diamond` the
/// keyframe cell at its left, `interp` the hold/linear toggle at its right.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct InspHit {
    pub row: usize,
    pub delete: bool,
    pub diamond: bool,
    pub interp: bool,
}

/// Content width: the inner width minus the reserved scrollbar column.
fn content_w(areas: &LayoutAreas, _rows: usize, _scroll: usize) -> usize {
    (areas.widget_rows.width as usize).saturating_sub(1)
}

fn scroll_clamped(areas: &LayoutAreas, app: &App, rows: usize) -> usize {
    clamp_scroll(
        app.inspector_scroll(),
        rows,
        areas.widget_rows.height as usize,
    )
}

/// Inspector scrollbar hit (the shared bar over the panel's full height).
pub fn hit_inspector_bar(areas: &LayoutAreas, app: &App, col: u16, row: u16) -> Option<BarHit> {
    let rows = app.inspector_rows().len();
    hit_bar(areas.widget_rows, rows, app.inspector_scroll(), col, row)
}

/// Map a click in the inspector to its row.
pub fn hit_inspector(areas: &LayoutAreas, app: &App, col: u16, row: u16) -> Option<InspHit> {
    if !contains(areas.widget_rows, col, row) {
        return None;
    }
    let rows = app.inspector_rows();
    let scroll = scroll_clamped(areas, app, rows.len());
    let cw = content_w(areas, rows.len(), scroll);
    let off = col.saturating_sub(areas.widget_rows.x) as usize;
    if off >= cw {
        return None;
    }
    let idx = scroll + (row - areas.widget_rows.y) as usize;
    let inspector_row = rows.get(idx)?;
    let field = match inspector_row {
        InspRow::Field(field) => Some(*field),
        _ => None,
    };
    let diamond =
        field.is_some_and(field_animatable) && app.frames_ui() && off == 0;
    let interp = field.is_some_and(|field| {
        app.field_interp(field).is_some() && off + 1 == cw
    });
    let delete = matches!(inspector_row, InspRow::ListItem { .. }) && off + 1 == cw;
    Some(InspHit {
        row: idx,
        delete,
        diamond,
        interp,
    })
}

/// Compact label for the Colours column: `_fg`/`_bg` roles are abbreviated so
/// the resolved value still fits the narrow panel.
fn role_label(role: &str) -> &str {
    match role {
        "selected_fg" => "sel fg",
        "selected_bg" => "sel bg",
        "mode_fg" => "mode fg",
        "mode_bg" => "mode bg",
        "bar_bg" => "bar bg",
        _ => role,
    }
}

fn pad_to(spans: &mut Vec<Span>, used: &mut usize, to: usize) {
    if *used < to {
        spans.push(Span::styled(" ".repeat(to - *used), Style::default()));
        *used = to;
    }
}

/// Buffer with the caret drawn at the cursor offset.
fn edit_text(buffer: &str, cursor: usize) -> String {
    let mut out = String::new();
    for (i, ch) in buffer.chars().enumerate() {
        if i == cursor {
            out.push('█');
        }
        out.push(ch);
    }
    if cursor >= buffer.chars().count() {
        out.push('█');
    }
    out
}

pub(crate) fn render_inspector(f: &mut Frame, areas: &LayoutAreas, app: &App, t: &theme::Theme) {
    let outer = outer_of(areas.widget_rows);
    let w = areas.widget_rows.width as usize;
    if outer.height < 3 || w == 0 {
        return;
    }
    panel_frame(f, outer, "Inspector", t);
    let Some(widget) = app.inspected_widget() else {
        return;
    };
    let rows = app.inspector_rows();
    let gh = areas.widget_rows.height as usize;
    let scroll = scroll_clamped(areas, app, rows.len());
    let cw = content_w(areas, rows.len(), scroll);
    let body = Style::default().fg(tool_var(t, "foreground"));
    let value_style = Style::default().fg(tool_var(t, "light_foreground"));
    let dim_style = Style::default().fg(tool_var(t, "dark_foreground"));
    let accent_style = Style::default().fg(tool_var(t, "accent"));
    let title_style = Style::default()
        .fg(tool_var(t, "accent"))
        .add_modifier(Modifier::BOLD);
    let red_style = Style::default().fg(tool_var(t, "red"));
    let edit_style = Style::default()
        .fg(tool_var(t, "background"))
        .bg(tool_var(t, "accent"))
        .add_modifier(Modifier::BOLD);
    let edit = app.inspector_edit();
    let focus = app.inspector_focus();
    let mut lines: Vec<Line> = Vec::new();
    for r in 0..gh {
        let idx = scroll + r;
        let Some(row) = rows.get(idx) else {
            // Pad filler rows to the content width so the scrollbar cell
            // lands in its right-hand column instead of column 0.
            lines.push(Line::from(Span::styled(" ".repeat(cw), Style::default())));
            continue;
        };
        let focused = focus.is_some_and(|f| f == row);
        let mut spans: Vec<Span> = Vec::new();
        let mut used;
        match row {
            InspRow::Kind => {
                let label =
                    omaframe::widgets::freeform::name_of(&widget.kind).unwrap_or(&widget.kind);
                let text = truncate_to(
                    &format!(" {label} · {}×{}", widget.rect.w, widget.rect.h),
                    cw,
                );
                used = disp_w(&text);
                spans.push(Span::styled(text, title_style));
            }
            InspRow::Style => {
                let label = truncate_ellipsis(" style", 11);
                used = disp_w(&label);
                spans.push(Span::styled(
                    label,
                    if focused { accent_style } else { body },
                ));
                let value = truncate_ellipsis(
                    &widget.style_set,
                    cw.saturating_sub(used + 1),
                );
                pad_to(&mut spans, &mut used, cw.saturating_sub(disp_w(&value)));
                used += disp_w(&value);
                let overridden = widget.style_set != widgets::BUILTIN_STYLE;
                spans.push(Span::styled(
                    value,
                    if overridden {
                        accent_style
                    } else {
                        value_style
                    },
                ));
            }
            InspRow::RolesHeader => {
                let text = truncate_to(" ~Colours~", cw);
                used = disp_w(&text);
                spans.push(Span::styled(text, dim_style));
            }
            InspRow::Role(role) => {
                // A legacy `fg` prop pins body text just like an instance
                // role does, so it reads as an override too.
                let overridden = widget.roles.contains_key(role)
                    || (role == "text"
                        && widget.text("fg").is_some_and(|name| !name.is_empty()));
                let label = truncate_ellipsis(&format!(" {}", role_label(role)), 9);
                let value = truncate_ellipsis(
                    &widgets::role_name(widget, role),
                    cw.saturating_sub(disp_w(&label) + 1),
                );
                used = disp_w(&label);
                spans.push(Span::styled(
                    label,
                    if focused { accent_style } else { body },
                ));
                pad_to(&mut spans, &mut used, cw.saturating_sub(disp_w(&value)));
                used += disp_w(&value);
                spans.push(Span::styled(
                    value,
                    if overridden {
                        accent_style
                    } else {
                        value_style
                    },
                ));
            }
            InspRow::Field(field) => {
                let marked = app.frames_ui() && field_animatable(field);
                used = 0;
                if marked {
                    let (glyph, style) = match app.field_key_mark(field) {
                        KeyMark::Key => ("◆", accent_style),
                        KeyMark::Animated => ("◈", dim_style),
                        KeyMark::Untracked => ("◇", dim_style),
                    };
                    spans.push(Span::styled(glyph.to_string(), style));
                    used = 1;
                }
                let label = truncate_ellipsis(
                    &format!(" {}", field.label),
                    if marked { 9 } else { 11 },
                );
                used += disp_w(&label);
                spans.push(Span::styled(
                    label,
                    if focused { accent_style } else { body },
                ));
                let editing = edit.is_some_and(
                    |e| matches!(&e.target, EditTarget::Field(f) if f.key == field.key),
                );
                if editing {
                    let e = edit.expect("checked");
                    used += 1;
                    spans.push(Span::styled(" ".to_string(), Style::default()));
                    let text =
                        truncate_to(&edit_text(&e.buffer, e.cursor), cw.saturating_sub(used));
                    used += disp_w(&text);
                    spans.push(Span::styled(text, edit_style));
                } else {
                    let display = field_display(widget, field, app.frame);
                    let style = match field.ty {
                        FieldType::Bool => {
                            if field_flag(widget, field, app.frame) {
                                accent_style
                            } else {
                                dim_style
                            }
                        }
                        _ if display == "—" => dim_style,
                        _ => value_style,
                    };
                    // A tracked Int keeps the last content cell for its
                    // hold/linear toggle.
                    let toggle = usize::from(app.field_interp(field).is_some());
                    let room = cw.saturating_sub(used + 1 + toggle);
                    let display = truncate_ellipsis(&display, room);
                    let width = disp_w(&display);
                    pad_to(&mut spans, &mut used, cw.saturating_sub(width + toggle));
                    used += width;
                    spans.push(Span::styled(display, style));
                    if toggle == 1 {
                        let (glyph, style) = match app.field_interp(field) {
                            Some(omaframe::model::Interp::Linear) => ("╱", accent_style),
                            _ => ("━", dim_style),
                        };
                        pad_to(&mut spans, &mut used, cw.saturating_sub(1));
                        used += 1;
                        spans.push(Span::styled(glyph.to_string(), style));
                    }
                }
            }
            InspRow::Slot(name) => {
                let label = truncate_ellipsis(&format!(" {name}"), 11);
                used = disp_w(&label);
                spans.push(Span::styled(
                    label,
                    if focused { accent_style } else { body },
                ));
                let editing = edit
                    .is_some_and(|e| matches!(&e.target, EditTarget::Slot(n) if n == name));
                if editing {
                    let e = edit.expect("checked");
                    used += 1;
                    spans.push(Span::styled(" ".to_string(), Style::default()));
                    let text =
                        truncate_to(&edit_text(&e.buffer, e.cursor), cw.saturating_sub(used));
                    used += disp_w(&text);
                    spans.push(Span::styled(text, edit_style));
                } else {
                    let display = widget.text(name).unwrap_or("");
                    let display = if display.is_empty() {
                        "—".to_string()
                    } else {
                        display.to_string()
                    };
                    let style = if display == "—" { dim_style } else { value_style };
                    let display = truncate_ellipsis(&display, cw.saturating_sub(used + 1));
                    pad_to(&mut spans, &mut used, cw.saturating_sub(disp_w(&display)));
                    used += disp_w(&display);
                    spans.push(Span::styled(display, style));
                }
            }
            InspRow::ListHeader(field) => {
                let marker = if app.inspector_expanded(field.key) {
                    "▾"
                } else {
                    "▸"
                };
                let n = widget
                    .prop(field.key)
                    .and_then(PropValue::as_list)
                    .map_or(0, <[PropValue]>::len);
                spans.push(Span::styled(format!(" {marker} "), accent_style));
                used = 3;
                let label = truncate_to(&format!("{} ({n})", field.label), cw.saturating_sub(3));
                used += disp_w(&label);
                spans.push(Span::styled(
                    label,
                    if focused { accent_style } else { body },
                ));
            }
            InspRow::ListItem { field, item } => {
                let index = format!(" {:>2} ", item + 1);
                used = disp_w(&index);
                spans.push(Span::styled(
                    index,
                    if focused { accent_style } else { dim_style },
                ));
                let editing = edit.is_some_and(|e| {
                    matches!(&e.target,
                        EditTarget::Item { field: f, item: i, col: Some(_) }
                            if f.key == field.key && i == item)
                });
                let (text, style) = if editing {
                    let e = edit.expect("checked");
                    let col = match &e.target {
                        EditTarget::Item { col: Some(col), .. } => col.clone(),
                        _ => String::new(),
                    };
                    (
                        format!("{col}: {}", edit_text(&e.buffer, e.cursor)),
                        edit_style,
                    )
                } else {
                    (
                        item_display(widget, field, *item),
                        if focused { accent_style } else { body },
                    )
                };
                let text = truncate_to(&text, cw.saturating_sub(used + 1));
                used += disp_w(&text);
                spans.push(Span::styled(text, style));
                pad_to(&mut spans, &mut used, cw.saturating_sub(1));
                if cw > 0 {
                    used += 1;
                    spans.push(Span::styled("x".to_string(), red_style));
                }
            }
            InspRow::ListAdd(_) => {
                let text = truncate_to(" + add", cw);
                used = disp_w(&text);
                spans.push(Span::styled(text, accent_style));
            }
        }
        if used < cw {
            spans.push(Span::styled(" ".repeat(cw - used), Style::default()));
        }
        lines.push(Line::from(spans));
    }
    // The bar column is reserved on every row, overflow or not.
    f.render_widget(Paragraph::new(lines), areas.widget_rows);
    draw_scrollbar(f, areas.widget_rows, rows.len(), scroll, &BarInk::panel(t));
}
