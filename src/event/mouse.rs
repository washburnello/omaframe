//! Mouse routing: panel hit-tests in precedence order, canvas gestures,
//! wheel scrolling and live scrollbar drags.

use std::time::Instant;

use crossterm::event::{KeyModifiers, MouseButton, MouseEventKind};
use ratatui::layout::Rect;

use omaframe::model::PaintColor;
use omaframe::theme;

use crate::app::{self, App, PickerRow, Tool};
use crate::ui::{self, LayoutAreas};

use super::dialogs::handle_modal_mouse;

/// A canvas gesture while renaming commits the pending name first.
fn handle_canvas_press(app: &mut App, doc_pos: (i32, i32), shift: bool, alt: bool) {
    if app.is_renaming_layer() {
        app.commit_layer_rename();
    }
    if app.style_edit_active() {
        app.commit_style_edit();
    }
    app.start_stroke_mods(doc_pos.0, doc_pos.1, shift, alt);
}

/// Swatch colour for a [`theme::ColorRow::Entry`] address. `None` only when
/// the address is stale (theme reloaded mid-click). Callers build the groups
/// once per event and share them across every lookup.
fn color_at(groups: &[theme::ColorGroup], group: usize, index: usize) -> Option<PaintColor> {
    groups
        .get(group)?
        .entries
        .get(index)
        .map(|e| e.color.clone())
}

/// Pointer cell during a live drag. Past a canvas edge the cell clamps to
/// that edge and the viewport scrolls one cell in the overshoot direction,
/// so a drag never freezes when the pointer leaves the canvas.
fn drag_canvas_pos(
    app: &mut App,
    areas: &LayoutAreas,
    col: u16,
    row: u16,
) -> Option<(i32, i32)> {
    if let Some(pos) = ui::hit_canvas(areas, app, col, row) {
        return Some(pos);
    }
    if !app.is_drawing() && !app.right_drawing {
        return None;
    }
    let c = areas.canvas;
    if c.width == 0 || c.height == 0 {
        return None;
    }
    let cx = c.x.saturating_add(c.width - 1);
    let cy = c.y.saturating_add(c.height - 1);
    let step_x = if col < c.x {
        -1
    } else if col > cx {
        1
    } else {
        0
    };
    let step_y = if row < c.y {
        -1
    } else if row > cy {
        1
    } else {
        0
    };
    app.viewport.0 = app.viewport.0.saturating_add(step_x);
    app.viewport.1 = app.viewport.1.saturating_add(step_y);
    Some((
        app.viewport.0 + col.clamp(c.x, cx) as i32 - c.x as i32,
        app.viewport.1 + row.clamp(c.y, cy) as i32 - c.y as i32,
    ))
}

/// Thumb press grabs the thumb (with its grab offset) instead of running the
/// panel's click action. Consulted after the menu and before every panel
/// click handler: a thumb press must not pick a colour, stamp a char, or
/// select a layer on its way into a drag.
fn check_scroll_thumbs(
    app: &App,
    areas: &LayoutAreas,
    col: u16,
    row: u16,
) -> Option<app::ScrollDrag> {
    let grab = |kind, rect: Rect, total: usize, scroll: usize| -> Option<app::ScrollDrag> {
        ui::bar_thumb_grab(rect, total, scroll, col, row).map(|grab| app::ScrollDrag {
            kind,
            grab,
            from: scroll,
            tr0: row.saturating_sub(rect.y).saturating_sub(1) as usize,
        })
    };
    if let Some(d) = grab(
        app::ScrollBar::Colors,
        areas.colors,
        ui::colors_total_rows(),
        app.colors_scroll,
    ) {
        return Some(d);
    }
    let cols = ui::palette_grid_cols(areas).max(1);
    let palette_rows = app.palette_visible().len().div_ceil(cols);
    if let Some(d) = grab(
        app::ScrollBar::Palette,
        areas.palette_grid,
        palette_rows,
        ui::palette_scroll_clamped(areas, app),
    ) {
        return Some(d);
    }
    if let Some(d) = grab(
        app::ScrollBar::Layers,
        areas.layer_rows,
        app.layer_panel_rows().len(),
        app.layers_scroll,
    ) {
        return Some(d);
    }
    if app.builder.is_some() {
        let (rect, total, scroll) = ui::builder_bar(areas, app);
        return grab(app::ScrollBar::Builder, rect, total, scroll);
    }
    if app.template.is_some() {
        let (rect, total, scroll) = ui::template_bar(areas, app);
        return grab(app::ScrollBar::Template, rect, total, scroll);
    }
    if app.timeline_visible() {
        if let Some(g) = ui::timeline_geom(areas, app) {
            if let Some(d) = grab(app::ScrollBar::Timeline, g.rows, g.total_rows, g.first_row) {
                return Some(d);
            }
        }
    }
    if app.inspected_widget_id().is_some() {
        grab(
            app::ScrollBar::Widgets,
            areas.widget_rows,
            app.inspector_rows().len(),
            app.inspector_scroll(),
        )
    } else {
        grab(
            app::ScrollBar::Widgets,
            ui::widgets_list_rect(areas),
            ui::widgets_bar_total(app),
            ui::widgets_bar_start(areas, app),
        )
    }
}

/// Live thumb drag for a panel bar (dialog drags run through the modal gate
/// instead). Totals and geometry are recomputed per event so a resize or list
/// change mid-drag cannot strand the mapping; a vanished bar keeps the scroll.
fn apply_scroll_drag(app: &mut App, areas: &LayoutAreas, row: u16) {
    let Some(drag) = app.scroll_drag else { return };
    let cols = ui::palette_grid_cols(areas).max(1);
    let palette_rows = app.palette_visible().len().div_ceil(cols);
    let inspecting = app.inspected_widget_id().is_some();
    let (total, rect) = match drag.kind {
        app::ScrollBar::Colors => (ui::colors_total_rows(), areas.colors),
        app::ScrollBar::Palette => (palette_rows, areas.palette_grid),
        app::ScrollBar::Layers => (app.layer_panel_rows().len(), areas.layer_rows),
        app::ScrollBar::Builder => {
            let (rect, total, _) = ui::builder_bar(areas, app);
            (total, rect)
        }
        app::ScrollBar::Template => {
            let (rect, total, _) = ui::template_bar(areas, app);
            (total, rect)
        }
        app::ScrollBar::Widgets if inspecting => (app.inspector_rows().len(), areas.widget_rows),
        app::ScrollBar::Widgets => (ui::widgets_bar_total(app), ui::widgets_list_rect(areas)),
        app::ScrollBar::Timeline => match ui::timeline_geom(areas, app) {
            Some(g) => (g.total_rows, g.rows),
            None => return,
        },
        app::ScrollBar::Dialog => return,
    };
    // Signed track row below the ▲ (overshoot clamps inside the math).
    let tr = row as i32 - rect.y as i32 - 1;
    let Some(scroll) =
        ui::scrollbar_drag_scroll(total, rect.height as usize, tr, drag.grab)
    else {
        return;
    };
    match drag.kind {
        app::ScrollBar::Colors => app.colors_scroll = scroll,
        app::ScrollBar::Palette => app.palette_scroll = scroll,
        app::ScrollBar::Layers => app.layers_scroll = scroll,
        app::ScrollBar::Builder => {
            if let Some(b) = app.builder.as_mut() {
                b.scroll = scroll;
            }
        }
        app::ScrollBar::Template => app.template_scroll = scroll,
        app::ScrollBar::Widgets if inspecting => app.set_inspector_scroll(scroll),
        app::ScrollBar::Widgets => app.set_widgets_scroll(scroll, rect.height as usize),
        app::ScrollBar::Timeline => app.timeline_rows_scroll = scroll,
        app::ScrollBar::Dialog => {}
    }
}

/// One mouse event, already mapped to screen cells.
#[derive(Clone, Copy)]
pub(crate) struct MouseInput {
    pub(crate) kind: MouseEventKind,
    pub(crate) col: u16,
    pub(crate) row: u16,
    pub(crate) mods: KeyModifiers,
}

pub(crate) fn handle_mouse(
    app: &mut App,
    areas: &LayoutAreas,
    term: Rect,
    m: MouseInput,
) {
    let MouseInput { kind, col, row, mods } = m;
    if app.edit_menu.is_some() {
        handle_edit_menu_mouse(app, areas, kind, col, row);
        return;
    }
    if app.browser.is_some() {
        handle_browser_mouse(app, term, kind, col, row);
        return;
    }
    if app.file_dialog.is_some() || app.unsaved.is_some() {
        handle_modal_mouse(app, term, kind, col, row);
        return;
    }
    // The Settings panel replaces the canvas box: it owns presses there while
    // every side panel keeps its own clicks.
    if app.options_open && handle_settings_mouse(app, areas, kind, col, row) {
        return;
    }
    app.sync_inspector();
    if matches!(kind, MouseEventKind::Down(_)) {
        let inside = app.inspected_widget_id().is_some() && ui::over_widgets(areas, col, row);
        app.inspector_blur_outside(inside);
    }
    let shift = mods.contains(KeyModifiers::SHIFT);
    let alt = mods.contains(KeyModifiers::ALT);
    // Built once per event: allocating the groups per swatch lookup is not.
    let groups = theme::color_groups();
    match kind {
        MouseEventKind::Down(MouseButton::Left) => {
            handle_left_down(app, areas, &groups, col, row, shift, alt)
        }
        MouseEventKind::Drag(MouseButton::Left) => {
            if app.key_drag.is_some() {
                if let Some(frame) = ui::timeline_frame_under(areas, app, col) {
                    app.track_drag(frame);
                }
                return;
            }
            if app.scrub_drag {
                if let Some(frame) = ui::timeline_frame_under(areas, app, col) {
                    app.set_frame(frame);
                }
                return;
            }
            if app.layer_drag.is_some() {
                app.layer_hover =
                    ui::layer_row_at(areas, app, col, row).and_then(|r| r.tree_row());
            } else if app.resize_drag.is_some() {
                app.resize_to(areas, col, row);
            } else if app.scroll_drag.is_some() {
                apply_scroll_drag(app, areas, row);
            } else if app.tool == Tool::Pan {
                app.update_pan(col, row);
            } else if let Some(pos) = drag_canvas_pos(app, areas, col, row) {
                app.update_stroke(pos.0, pos.1, shift);
            }
        }
        MouseEventKind::Up(MouseButton::Left) => {
            if app.track_release() {
                return;
            }
            if app.scrub_drag {
                app.scrub_drag = false;
                return;
            }
            if let Some(from) = app.reorder_drag.take() {
                if let Some(to) = ui::timeline_frame_under(areas, app, col) {
                    if to != from {
                        app.move_frame(from, to);
                    }
                }
                return;
            }
            if app.layer_drag.is_some() {
                finish_tree_drag(app, areas, col, row);
                return;
            }
            if app.resize_drag.is_some() {
                app.resize_release(areas, col, row);
                return;
            }
            if app.scroll_drag.take().is_some() {
                return;
            }
            app.end_pan();
            // A right-button Box/Line gesture owns its own release.
            if !app.right_drawing {
                app.end_stroke();
            }
        }
        MouseEventKind::Down(MouseButton::Right) => {
            handle_right_down(app, areas, &groups, col, row)
        }
        MouseEventKind::Drag(MouseButton::Right) => {
            if app.right_drawing {
                if let Some(pos) = drag_canvas_pos(app, areas, col, row) {
                    app.update_stroke(pos.0, pos.1, true);
                }
            }
        }
        MouseEventKind::Up(MouseButton::Right) => {
            if app.right_drawing {
                app.right_drawing = false;
                app.end_stroke();
            }
        }
        // Middle-drag pans anywhere, not just over the canvas.
        MouseEventKind::Down(MouseButton::Middle) => app.start_pan(col, row),
        MouseEventKind::Drag(MouseButton::Middle) => app.update_pan(col, row),
        MouseEventKind::Up(MouseButton::Middle) => app.end_pan(),
        MouseEventKind::ScrollDown => handle_wheel(app, areas, col, row, 1, shift),
        MouseEventKind::ScrollUp => handle_wheel(app, areas, col, row, -1, shift),
        MouseEventKind::Moved => {
            app.resize_hover = areas.resize_at(col, row).filter(|_| {
                ui::hit_layer_reorder(areas, col, row).is_none()
                    && !ui::hit_layer_onion(areas, col, row)
            });
            app.file_hover = ui::hit_file_row(areas, app, col, row).is_some();
            app.onion_hover = ui::hit_layer_onion(areas, col, row);
            set_timeline_hover(app, areas, col, row);
            if app.layer_drag.is_none() {
                app.layer_hover =
                    ui::layer_row_at(areas, app, col, row).and_then(|r| r.tree_row());
            }
            if app.is_drawing() || app.is_text_session() {
                return;
            }
            app.widgets_hover = ui::hit_widgets(areas, app, col, row);
            app.colors_hover = ui::hit_colors_swatch(areas, app, col, row)
                .and_then(|(g, i)| groups.get(g)?.entries.get(i))
                .map(|e| e.color.name().to_string());
            match ui::hit_canvas(areas, app, col, row) {
                Some(pos) => {
                    app.set_template_hover(Some(pos));
                    app.hover_to(pos, alt);
                }
                None => {
                    app.set_template_hover(None);
                    app.hide_hover();
                }
            }
        }
        _ => {}
    }
}

/// Left press on the File row (the editable title). The name opens the name
/// field (Save As), the dim folder opens the folder field, `create folder`
/// makes a missing folder, and the template/builder modes run their rename.
/// True when the row owned the click.
fn handle_file_row_click(app: &mut App, areas: &LayoutAreas, col: u16, row: u16) -> bool {
    let Some(hit) = ui::hit_file_row(areas, app, col, row) else {
        return false;
    };
    if hit == ui::FileRowHit::CreateFolder {
        app.title_create_folder();
        return true;
    }
    // A click inside the live field keeps the editor (the title is the field).
    if app.title_edit_active() {
        return true;
    }
    if app.template.is_some() {
        if !app.style_edit_active() {
            app.template_save_as_request();
        }
        return true;
    }
    if app.builder.is_some() {
        if let Some(b) = app.builder.as_mut() {
            b.edit = Some(crate::app::BuilderEdit {
                kind: crate::app::BuilderEditKind::Name,
                buffer: b.name.clone(),
                suggested: false,
                slot: None,
                rect: None,
            });
        }
        return true;
    }
    match hit {
        ui::FileRowHit::Dir => app.title_begin_folder(),
        ui::FileRowHit::Name | ui::FileRowHit::CreateFolder => app.title_begin_name(),
    }
    true
}

/// Left press, in precedence order. Each panel handler reports whether it
/// owned the click, so the first hit wins and canvas comes last.
fn handle_left_down(
    app: &mut App,
    areas: &LayoutAreas,
    groups: &[theme::ColorGroup],
    col: u16,
    row: u16,
    shift: bool,
    alt: bool,
) {
    app.resize_hover = None;
    // The canvas bottom border's `▸ frames` affordance opens/closes the
    // timeline and must win over the seam it sits on.
    if ui::hit_canvas_frames(areas, app, col, row) {
        app.commit_timeline_edit();
        app.toggle_timeline();
        return;
    }
    // Title-bar controls on a seam row (onion button, layer reorder) win over
    // the resize.
    if let Some(edge) = areas.resize_at(col, row).filter(|_| {
        ui::hit_layer_reorder(areas, col, row).is_none()
            && !ui::hit_layer_onion(areas, col, row)
    }) {
        app.resize_press(edge);
        return;
    }
    if handle_file_row_click(app, areas, col, row) {
        return;
    }
    // A press anywhere else cancels a live File-row edit.
    app.title_cancel();
    if let Some(action) = ui::hit_menu(areas, col, row) {
        menu_action(app, action);
        return;
    }
    if let Some(drag) = check_scroll_thumbs(app, areas, col, row) {
        app.scroll_drag = Some(drag);
        return;
    }
    if handle_timeline_click(app, areas, col, row, shift) {
        return;
    }
    // A press anywhere else leaves the timeline's inline field.
    if app.timeline_edit_active() {
        app.commit_timeline_edit();
    }
    if handle_colors_click(app, areas, groups, col, row) {
        return;
    }
    if handle_tools_click(app, areas, col, row) {
        return;
    }
    if handle_palette_left(app, areas, col, row) {
        return;
    }
    if handle_widgets_click(app, areas, col, row) {
        return;
    }
    if handle_layers_click(app, areas, col, row) {
        return;
    }
    if let Some(level) = ui::hit_canvas_breadcrumb(areas, app, col, row) {
        app.jump_to_level(level);
        return;
    }
    if let Some(pos) = ui::hit_canvas(areas, app, col, row) {
        handle_canvas_click(app, pos, col, row, shift, alt);
    }
}

/// Settings panel mouse: the close button, the section list/tabs, the rows
/// (click runs, right-click cycles back) and the shared scrollbar. Presses
/// elsewhere blur the live numeric editor and fall through to the panels.
/// Returns true when the event belongs to the panel.
fn handle_settings_mouse(
    app: &mut App,
    areas: &LayoutAreas,
    kind: MouseEventKind,
    col: u16,
    row: u16,
) -> bool {
    let Some(layout) = ui::settings_layout(areas) else {
        return false;
    };
    let inside = ui::contains(layout.outer, col, row);
    let total = app.settings_rows().len();
    let visible = layout.rows.height as usize;
    match kind {
        MouseEventKind::Moved => {
            if !inside {
                app.set_settings_hover(None);
                return false;
            }
            let id = ui::hit_settings_row(areas, app, col, row).map(|d| d.id);
            app.set_settings_hover(id);
            true
        }
        MouseEventKind::ScrollDown | MouseEventKind::ScrollUp if inside => {
            let dir = if matches!(kind, MouseEventKind::ScrollDown) {
                1
            } else {
                -1
            };
            if let Some(bar) = ui::hit_settings_bar(areas, app, col, row) {
                match bar {
                    ui::BarHit::Up => app.scroll_settings(-1, total, visible),
                    ui::BarHit::Down => app.scroll_settings(1, total, visible),
                    ui::BarHit::Jump(tr) => {
                        app.settings_scroll = ui::bar_track_target(total, visible, tr);
                    }
                }
                return true;
            }
            // The wheel steps a number row; everywhere else it scrolls.
            if let Some(def) = ui::hit_settings_row(areas, app, col, row) {
                if matches!(def.kind, crate::options::RowKind::Number { .. }) {
                    app.settings_step_number(def.id, dir);
                    return true;
                }
            }
            app.scroll_settings(dir, total, visible);
            true
        }
        MouseEventKind::Down(MouseButton::Left) if inside => {
            if ui::hit_settings_close(&layout, col, row) {
                app.close_options();
            } else if let Some(section) = ui::hit_settings_section(&layout, col, row) {
                app.settings_blur();
                app.settings_select(section);
            } else if let Some(def) = ui::hit_settings_row(areas, app, col, row) {
                app.settings_activate(def.id, 1);
            } else {
                app.settings_blur();
            }
            true
        }
        MouseEventKind::Down(MouseButton::Right) if inside => {
            if let Some(def) = ui::hit_settings_row(areas, app, col, row) {
                app.settings_activate(def.id, -1);
            }
            true
        }
        // A press elsewhere leaves the editor; the panels below still see it.
        MouseEventKind::Down(_) if !inside => {
            app.settings_blur();
            false
        }
        MouseEventKind::Drag(_) => inside,
        _ => false,
    }
}

/// Edit dropdown owns the mouse: hover highlights, a press runs an enabled
/// row, and any other press closes it.
fn handle_edit_menu_mouse(
    app: &mut App,
    areas: &LayoutAreas,
    kind: MouseEventKind,
    col: u16,
    row: u16,
) {
    match kind {
        MouseEventKind::Moved => {
            app.edit_menu_hover(ui::edit_menu_hover(areas, col, row).unwrap_or(None));
        }
        MouseEventKind::Down(MouseButton::Left) => {
            if let Some(idx) = ui::hit_edit_menu(areas, col, row) {
                app.edit_menu_activate(idx);
            } else {
                // Any other press (including the Edit button again) closes.
                app.close_edit_menu();
            }
        }
        MouseEventKind::Down(MouseButton::Right) => app.close_edit_menu(),
        _ => {}
    }
}

/// Widget browser modal owns the mouse while open: action row, style list,
/// widget cards (double-click arms), and wheel scrolling in either pane.
fn handle_browser_mouse(
    app: &mut App,
    term: Rect,
    kind: MouseEventKind,
    col: u16,
    row: u16,
) {
    let Some(layout) = ui::browser_layout(term) else {
        return;
    };
    match kind {
        MouseEventKind::Down(MouseButton::Left) => {
            if let Some(action) = ui::hit_browser_action(&layout, app, col, row) {
                match action {
                    ui::BrowserAction::Stamp => app.browser_activate(),
                    ui::BrowserAction::NewWidget => app.browser_new_widget(),
                    ui::BrowserAction::ImportCast => app.browser_import_cast(),
                    ui::BrowserAction::Duplicate => app.browser_duplicate(),
                    ui::BrowserAction::Rename => app.browser_rename(),
                    ui::BrowserAction::Delete => app.browser_delete_widget(),
                    ui::BrowserAction::Edit => app.browser_edit(),
                }
                return;
            }
            // Both pane bars own their column: arrows step the pane's
            // selection, a track click jumps proportionally.
            let styles = app.browser.as_ref().map(|b| b.styles.len()).unwrap_or(0);
            let start = app
                .browser
                .as_ref()
                .map(|b| crate::app::browser_style_start(b.style_sel, layout.styles.height as usize))
                .unwrap_or(0);
            if let Some(bar) = ui::hit_bar(layout.styles, styles, start, col, row) {
                match bar {
                    ui::BarHit::Up => app.browser_move_style(-1),
                    ui::BarHit::Down => app.browser_move_style(1),
                    ui::BarHit::Jump(tr) => {
                        let target =
                            ui::bar_track_target(styles, layout.styles.height as usize, tr);
                        if target < styles {
                            app.browser_select_style(target);
                        }
                    }
                }
                return;
            }
            let (lines, pane_start, _) = ui::browser_pane(&layout, app);
            if let Some(bar) =
                ui::hit_bar(layout.widgets, lines.len(), pane_start, col, row)
            {
                let height = layout.widgets.height as usize;
                let step = |app: &mut App, dir: i32| {
                    let cur = app.browser.as_ref().map(|b| b.kind_sel).unwrap_or(0) as i32;
                    let len = app.browser.as_ref().map(|b| b.items.len()).unwrap_or(0) as i32;
                    app.browser_select_kind((cur + dir).clamp(0, (len - 1).max(0)) as usize);
                };
                match bar {
                    ui::BarHit::Up => step(app, -1),
                    ui::BarHit::Down => step(app, 1),
                    ui::BarHit::Jump(tr) => {
                        let target = ui::bar_track_target(lines.len(), height, tr);
                        let item = lines
                            .iter()
                            .skip(target)
                            .find_map(|l| l.cells.iter().find_map(|c| c.item));
                        if let Some(item) = item {
                            app.browser_select_kind(item);
                        }
                    }
                }
                return;
            }
            if let Some(idx) = ui::hit_browser_style(&layout, app, col, row) {
                app.browser_select_style(idx);
                return;
            }
            if let Some(idx) = ui::hit_browser_widget(&layout, app, col, row) {
                let double = matches!(
                    app.last_browser_click,
                    Some((prev, at)) if prev == idx && at.elapsed().as_millis() < 500
                );
                app.last_browser_click = Some((idx, Instant::now()));
                if double {
                    app.browser_double_click(idx);
                } else {
                    app.browser_select_kind(idx);
                }
            }
        }
        MouseEventKind::ScrollDown => {
            if ui::over_browser_widgets(&layout, col, row) {
                app.browser_wheel(1);
            } else if ui::browser_style_hit_area(&layout, col, row) {
                app.browser_move_style(1);
            }
        }
        MouseEventKind::ScrollUp => {
            if ui::over_browser_widgets(&layout, col, row) {
                app.browser_wheel(-1);
            } else if ui::browser_style_hit_area(&layout, col, row) {
                app.browser_move_style(-1);
            }
        }
        _ => {}
    }
}

fn handle_canvas_click(    app: &mut App,
    pos: (i32, i32),
    col: u16,
    row: u16,
    shift: bool,
    alt: bool,
) {    if app.is_playing() {
        app.pause_playback();
        return;
    }
    if app.template.is_some() {
        app.set_template_hover(Some(pos));
    }
    if app.tool == Tool::Pan {
        app.start_pan(col, row);
    } else if app.pending_widget.is_some() {
        // An armed widget stamp bypasses the active tool.
        app.start_stamp(pos.0, pos.1, shift);
    } else {
        handle_canvas_press(app, pos, shift, alt);
    }
}

fn handle_colors_click(
    app: &mut App,
    areas: &LayoutAreas,
    groups: &[theme::ColorGroup],
    col: u16,
    row: u16,
) -> bool {
    let total = ui::colors_total_rows();
    let visible = areas.colors.height as usize;
    match ui::hit_colors_bar(areas, app, col, row) {
        Some(ui::BarHit::Up) => app.scroll_colors(-1, total, visible),
        Some(ui::BarHit::Down) => app.scroll_colors(1, total, visible),
        Some(ui::BarHit::Jump(tr)) => {
            app.colors_scroll = ui::bar_track_target(total, visible, tr);
        }
        None => match ui::hit_colors(areas, app, col, row) {
            Some(row_idx) => handle_colors_left(app, groups, row_idx),
            None => return false,
        },
    }
    true
}

fn handle_tools_click(app: &mut App, areas: &LayoutAreas, col: u16, row: u16) -> bool {
    let total = PickerRow::rows(app.tool).len();
    let visible = areas.tools.height as usize;
    if let Some(bar) = ui::hit_tools_bar(areas, app.tool, app.tools_scroll, col, row) {
        match bar {
            ui::BarHit::Up => app.scroll_tools(-1, total, visible),
            ui::BarHit::Down => app.scroll_tools(1, total, visible),
            ui::BarHit::Jump(tr) => {
                app.tools_scroll = ui::bar_track_target(total, visible, tr);
            }
        }
        return true;
    }
    if let Some(hit) = ui::hit_tool(areas, app.tool, app.tools_scroll, col, row) {
        match hit {
            PickerRow::Tool(t) => app.set_tool(t),
            PickerRow::Toggle(tg) => app.toggle_option(tg),
            PickerRow::Sep => {}
        }
        return true;
    }
    false
}

fn handle_widgets_click(app: &mut App, areas: &LayoutAreas, col: u16, row: u16) -> bool {
    // The inline style-name editor owns the panel while it is live.
    if app.style_edit_active() {
        return ui::over_widgets(areas, col, row);
    }
    if app.builder.is_some() {
        let (rect, total, _) = ui::builder_bar(areas, app);
        let visible = rect.height as usize;
        if let Some(bar) = ui::hit_builder_bar(areas, app, col, row) {
            match bar {
                ui::BarHit::Up => app.scroll_builder(-1),
                ui::BarHit::Down => app.scroll_builder(1),
                ui::BarHit::Jump(tr) => {
                    if let Some(b) = app.builder.as_mut() {
                        b.scroll = ui::bar_track_target(total, visible, tr);
                    }
                }
            }
            return true;
        }
        if let Some(hit) = ui::hit_builder(areas, app, col, row) {
            match hit {
                ui::BuilderHit::Name => {
                    if let Some(b) = app.builder.as_mut() {
                        b.edit = Some(crate::app::BuilderEdit {
                            kind: crate::app::BuilderEditKind::Name,
                            buffer: b.name.clone(),
                            suggested: false,
                            slot: None,
                            rect: None,
                        });
                    }
                }
                ui::BuilderHit::Category => {
                    if let Some(b) = app.builder.as_mut() {
                        b.edit = Some(crate::app::BuilderEdit {
                            kind: crate::app::BuilderEditKind::Category,
                            buffer: b.category.clone(),
                            suggested: true,
                            slot: None,
                            rect: None,
                        });
                    }
                }
                ui::BuilderHit::StylePrev => app.builder_cycle_style(-1),
                ui::BuilderHit::StyleNext => app.builder_cycle_style(1),
                ui::BuilderHit::ToggleRow => app.toggle_repeat_row(),
                ui::BuilderHit::ToggleCol => app.toggle_repeat_col(),
                ui::BuilderHit::AddSlot => app.add_text_slot_request(),
                ui::BuilderHit::ImportCast => app.import_cast_request(),
                ui::BuilderHit::Save => app.menu_save(),
                ui::BuilderHit::SaveAs => app.builder_save_as_request(),
                ui::BuilderHit::Frame(idx) => {
                    app.set_frame(idx);
                    app.builder_show_frame(idx, ui::builder_frame_visible(areas, app));
                }
                ui::BuilderHit::FramePrev => app.builder_page(
                    -1,
                    ui::builder_frame_visible(areas, app),
                    app.frame_count(),
                ),
                ui::BuilderHit::FrameNext => app.builder_page(
                    1,
                    ui::builder_frame_visible(areas, app),
                    app.frame_count(),
                ),
                ui::BuilderHit::FrameAdd => {
                    app.duplicate_current_frame();
                    let idx = app.frame as usize;
                    app.builder_show_frame(idx, ui::builder_frame_visible(areas, app));
                }
                ui::BuilderHit::FrameDelete => {
                    app.arm_or_delete_frame();
                    let idx = app.frame as usize;
                    app.builder_show_frame(idx, ui::builder_frame_visible(areas, app));
                }
                ui::BuilderHit::FrameMs => {
                    app.begin_timeline_edit(crate::app::TimelineEditKind::Duration(
                        app.frame as usize,
                    ));
                }
                ui::BuilderHit::Fps => {
                    app.begin_timeline_edit(crate::app::TimelineEditKind::Fps);
                }
                ui::BuilderHit::Loop => app.cycle_loop_mode(),
                ui::BuilderHit::PreviewPlay => app.toggle_builder_preview(),
                ui::BuilderHit::SlotAlign(idx) => app.builder_cycle_slot_align(idx, 1),
                ui::BuilderHit::SlotDelete(idx) => app.builder_delete_slot(idx),
                ui::BuilderHit::Slot(idx) => {
                    let dbl = matches!(
                        app.last_builder_slot,
                        Some((prev, at)) if prev == idx && at.elapsed().as_millis() < 500
                    );
                    app.last_builder_slot = Some((idx, Instant::now()));
                    if let Some(b) = app.builder.as_mut() {
                        b.slot_sel = Some(idx);
                    }
                    if dbl {
                        app.builder_rename_slot_request(idx);
                    }
                }
            }
            return true;
        }
        return ui::over_widgets(areas, col, row);
    }
    // Template mode turns the box into the read-only slot panel.
    if app.template.is_some() {
        let (rect, total, _) = ui::template_bar(areas, app);
        let visible = rect.height as usize;
        if let Some(bar) = ui::hit_template_bar(areas, app, col, row) {
            match bar {
                ui::BarHit::Up => app.scroll_template_slots(-1, visible),
                ui::BarHit::Down => app.scroll_template_slots(1, visible),
                ui::BarHit::Jump(tr) => {
                    app.template_scroll = ui::bar_track_target(total, visible, tr);
                }
            }
            return true;
        }
        return ui::over_widgets(areas, col, row);
    }
    if app.inspected_widget_id().is_some() {
        let total = app.inspector_rows().len();
        let visible = areas.widget_rows.height as usize;
        if let Some(bar) = ui::hit_inspector_bar(areas, app, col, row) {
            match bar {
                ui::BarHit::Up => app.scroll_inspector(-1, total, visible),
                ui::BarHit::Down => app.scroll_inspector(1, total, visible),
                ui::BarHit::Jump(tr) => {
                    app.set_inspector_scroll(ui::bar_track_target(total, visible, tr));
                }
            }
            return true;
        }
        if let Some(hit) = ui::hit_inspector(areas, app, col, row) {
            if let Some(entry) = app.inspector_rows().get(hit.row).cloned() {
                app.inspector_click(
                    entry,
                    app::InspTap {
                        delete: hit.delete,
                        diamond: hit.diamond,
                        interp: hit.interp,
                        ..Default::default()
                    },
                );
            }
            return true;
        }
        return ui::over_widgets(areas, col, row);
    }
    if let Some(hit) = ui::hit_style_picker(areas, col, row) {
        match hit {
            ui::StylePickHit::Prev => app.cycle_widget_style(-1),
            ui::StylePickHit::Next => app.cycle_widget_style(1),
            ui::StylePickHit::Browse => app.open_widget_browser(),
        }
        return true;
    }
    if ui::hit_widgets_search(areas, col, row) {
        app.focus_widgets_search();
        return true;
    }
    let total = ui::widgets_bar_total(app);
    let visible = ui::widgets_list_visible(areas);
    if let Some(bar) = ui::hit_widgets_bar(areas, app, col, row) {
        match bar {
            ui::BarHit::Up => app.scroll_widgets(-1, visible),
            ui::BarHit::Down => app.scroll_widgets(1, visible),
            ui::BarHit::Jump(tr) => {
                app.set_widgets_scroll(ui::bar_track_target(total, visible, tr), visible);
            }
        }
        return true;
    }
    if let Some(kind) = ui::hit_widgets(areas, app, col, row) {
        app.arm_widget(&kind);
        return true;
    }
    ui::over_widgets(areas, col, row)
}

/// Layers panel: title-bar onion button and reorder arrows, then the
/// scrollbar, then the tree rows.
fn handle_layers_click(app: &mut App, areas: &LayoutAreas, col: u16, row: u16) -> bool {
    if ui::hit_layer_onion(areas, col, row) {
        app.toggle_onion();
        return true;
    }
    if let Some(dir) = ui::hit_layer_reorder(areas, col, row) {
        app.move_selected_row(dir);
        return true;
    }
    let total = app.layer_panel_rows().len();
    let visible = areas.layer_rows.height as usize;
    if let Some(bar) = ui::hit_layers_bar(areas, total, app.layers_scroll, col, row) {
        match bar {
            ui::BarHit::Up => app.scroll_layers(-1, total, visible),
            ui::BarHit::Down => app.scroll_layers(1, total, visible),
            ui::BarHit::Jump(tr) => {
                app.layers_scroll = ui::bar_track_target(total, visible, tr);
            }
        }
        return true;
    }
    let content_w = ui::layers_content_w(areas, 0);
    if let Some(hit) = ui::hit_layer_panel(areas, app, content_w, col, row) {
        app.apply_tree_hit(hit);
        return true;
    }
    false
}

/// Release a dragged tree row: the row under the pointer adopts it (folder or
/// interior), takes it as a sibling, or a layer row becomes its root.
fn finish_tree_drag(app: &mut App, areas: &LayoutAreas, col: u16, row: u16) -> bool {
    let Some(from) = app.layer_drag.take() else {
        return false;
    };
    app.layer_hover = None;
    if let Some(target) = ui::layer_row_at(areas, app, col, row) {
        app.drop_tree_row(from, target);
    }
    true
}

/// Timeline hover state: the toolbar control, header frame, canvas row and
/// cel under the pointer, cleared anywhere else.
fn set_timeline_hover(app: &mut App, areas: &LayoutAreas, col: u16, row: u16) {
    app.timeline_button_hover = None;
    app.timeline_header_hover = None;
    app.timeline_cel_hover = None;
    app.timeline_hover = None;
    match ui::hit_timeline(areas, app, col, row) {
        Some(ui::TimelineHit::Button(button)) => app.timeline_button_hover = Some(button),
        Some(ui::TimelineHit::Header(frame)) => app.timeline_header_hover = Some(frame),
        Some(ui::TimelineHit::RowLabel(canvas)) => app.timeline_hover = Some(canvas),
        Some(ui::TimelineHit::Cel(canvas, frame)) => {
            app.timeline_cel_hover = Some((canvas.clone(), frame));
            app.timeline_hover = Some(canvas);
        }
        Some(ui::TimelineHit::Bar(_)) | None => {}
    }
}

/// Left press on the timeline: toolbar transport and structural buttons,
/// header scrub / Shift-drag reorder, canvas rows and cels. True when the
/// panel owned the press.
fn handle_timeline_click(
    app: &mut App,
    areas: &LayoutAreas,
    col: u16,
    row: u16,
    shift: bool,
) -> bool {
    if !app.timeline_visible() || !ui::over_timeline(areas, col, row) {
        return false;
    }
    let Some(hit) = ui::hit_timeline(areas, app, col, row) else {
        return true;
    };
    app.commit_timeline_edit();
    match hit {
        ui::TimelineHit::Bar(bar) => {
            let Some(g) = ui::timeline_geom(areas, app) else {
                return true;
            };
            match bar {
                ui::BarHit::Up => app.scroll_timeline_rows(-1, g.total_rows, g.visible_rows),
                ui::BarHit::Down => app.scroll_timeline_rows(1, g.total_rows, g.visible_rows),
                ui::BarHit::Jump(tr) => {
                    app.timeline_rows_scroll =
                        ui::bar_track_target(g.total_rows, g.visible_rows, tr);
                }
            }
        }
        ui::TimelineHit::Button(button) => timeline_button(app, button),
        ui::TimelineHit::Header(frame) => {
            if shift {
                app.reorder_drag = Some(frame);
            } else {
                app.set_frame(frame);
                app.scrub_drag = true;
            }
        }
        ui::TimelineHit::RowLabel(canvas) => {
            app.timeline_pick_canvas(&canvas, app.frame as usize)
        }
        ui::TimelineHit::Cel(canvas, frame) => {
            if app::App::track_row(&canvas) {
                app.track_press(canvas, frame);
            } else {
                app.timeline_pick_canvas(&canvas, frame);
            }
        }
    }
    true
}

fn timeline_button(app: &mut App, button: app::TimelineButton) {
    match button {
        app::TimelineButton::First => app.set_frame(0),
        app::TimelineButton::Prev => app.step_frame(-1),
        app::TimelineButton::PlayPause => app.toggle_playback(),
        app::TimelineButton::Next => app.step_frame(1),
        app::TimelineButton::Last => app.set_frame(usize::MAX),
        app::TimelineButton::Fps => {
            app.begin_timeline_edit(app::TimelineEditKind::Fps);
        }
        app::TimelineButton::Loop => app.cycle_loop_mode(),
        app::TimelineButton::Add => app.add_frame_after_current(),
        app::TimelineButton::Duplicate => app.duplicate_current_frame(),
        app::TimelineButton::Hold => app.insert_hold_before_current(),
        app::TimelineButton::Delete => {
            app.arm_or_delete_frame();
        }
        app::TimelineButton::Readout => {}
    }
}

/// Right press on the timeline: a cel toggles own/hold, a frame header opens
/// the per-frame duration field. True when the panel owned the press.
fn handle_timeline_right(app: &mut App, areas: &LayoutAreas, col: u16, row: u16) -> bool {
    if !app.timeline_visible() || !ui::over_timeline(areas, col, row) {
        return false;
    }
    app.pause_playback();
    match ui::hit_timeline(areas, app, col, row) {
        Some(ui::TimelineHit::Cel(canvas, frame)) => {
            if app::App::track_row(&canvas) {
                app.track_delete_key(&canvas, frame);
            } else {
                app.set_frame(frame);
                app.toggle_cel(&canvas, frame);
            }
        }
        Some(ui::TimelineHit::Header(frame)) => {
            app.set_frame(frame);
            app.begin_timeline_edit(app::TimelineEditKind::Duration(frame));
        }
        Some(ui::TimelineHit::RowLabel(canvas)) => {
            app.timeline_pick_canvas(&canvas, app.frame as usize)
        }
        _ => {}
    }
    true
}

fn menu_action(app: &mut App, action: ui::MenuAction) {
    match action {
        ui::MenuAction::New => app.new_file_request(),
        ui::MenuAction::Save => app.menu_save(),
        ui::MenuAction::SaveAs => app.open_save_as_dialog(),
        ui::MenuAction::Load => app.open_load_dialog(),
        ui::MenuAction::Edit => app.open_edit_menu(),
        ui::MenuAction::Settings => app.toggle_options(),
        ui::MenuAction::Quit => app.request_quit(),
    }
}

/// Left-click in the Colors panel: headers hint, the empty row clears the fg
/// pot, entries set the fg pot.
fn handle_colors_left(
    app: &mut App,
    groups: &[theme::ColorGroup],
    row_idx: usize,
) {
    match theme::color_rows().get(row_idx) {
        Some(theme::ColorRow::Header(name)) => {
            app.set_status(format!(
                "{name} · left-click fg · right-click bg"
            ));
        }
        Some(theme::ColorRow::Transparent) => {
            app.set_fg_empty();
        }
        Some(theme::ColorRow::Entry { group, index }) => {
            if let Some(color) = color_at(groups, *group, *index) {
                app.set_fg(color);
            }
        }
        None => {}
    }
}

/// Left-clicks in the palette column: tabs, glyph-category stepper, search
/// field, scroll arrows, then the grid. True when the panel consumed the
/// click. Arrows are checked before the grid because they overwrite item
/// cells (the `debug_assert` below locks that order).
fn handle_palette_left(
    app: &mut App,
    areas: &LayoutAreas,
    col: u16,
    row: u16,
) -> bool {
    if let Some(tab) = ui::hit_palette_tab(areas, col, row) {
        app.set_palette_tab(tab);
        return true;
    }
    if let Some(dir) = ui::hit_palette_groups(areas, col, row) {
        app.step_glyph_category(dir);
        return true;
    }
    if ui::hit_search_field(areas, col, row) {
        app.focus_search();
        return true;
    }
    if let Some(bar) = ui::hit_palette_scroll(areas, app, col, row) {
        // Scroll arrows page by nearly a full grid height; a track click
        // jumps proportionally (ends exact).
        let gh = areas.palette_grid.height as usize;
        let page = gh.saturating_sub(1).max(1) as i32;
        let cols = ui::palette_grid_cols(areas);
        match bar {
            ui::BarHit::Up => app.scroll_palette(-page, cols, gh),
            ui::BarHit::Down => app.scroll_palette(page, cols, gh),
            ui::BarHit::Jump(tr) => {
                let rows = app.palette_visible().len().div_ceil(cols.max(1));
                app.palette_scroll = ui::bar_track_target(rows, gh, tr);
            }
        }
        return true;
    }
    if let Some(idx) = ui::hit_palette_grid(areas, app, col, row) {
        debug_assert!(
            ui::hit_palette_scroll(areas, app, col, row).is_none(),
            "scroll arrows must be checked before the palette grid"
        );
        let items = app.palette_visible();
        if let Some(s) = items.get(idx) {
            app.pick_palette_char(s);
        }
        return true;
    }
    false
}

/// Right-clicks, per tool: the Colors panel sets the background pot; on the
/// canvas Pencil picks the character (pots untouched), Box/Line start a
/// shift-forced draw, Dropper picks the bg pot, and every other tool picks
/// fg+bg. No right-click ever switches tools.
fn handle_right_down(
    app: &mut App,
    areas: &LayoutAreas,
    groups: &[theme::ColorGroup],
    col: u16,
    row: u16,
) {
    app.resize_hover = None;
    if handle_timeline_right(app, areas, col, row) {
        return;
    }
    if app.is_playing() && ui::hit_canvas(areas, app, col, row).is_some() {
        app.pause_playback();
        return;
    }
    if app.timeline_edit_active() {
        app.commit_timeline_edit();
    }
    if let Some(row_idx) = ui::hit_colors(areas, app, col, row) {
        match theme::color_rows().get(row_idx) {
            Some(theme::ColorRow::Transparent) => app.set_bg(None),
            Some(theme::ColorRow::Entry { group, index }) => {
                if let Some(color) = color_at(groups, *group, *index) {
                    app.set_bg(Some(color));
                }
            }
            Some(theme::ColorRow::Header(_)) | None => {}
        }
        return;
    }
    if app.inspected_widget_id().is_some() {
        if let Some(hit) = ui::hit_inspector(areas, app, col, row) {
            if let Some(entry) = app.inspector_rows().get(hit.row).cloned() {
                app.inspector_click(
                    entry,
                    app::InspTap {
                        right: true,
                        delete: hit.delete,
                        ..Default::default()
                    },
                );
            }
            return;
        }
    }
    if let Some(pos) = ui::hit_canvas(areas, app, col, row) {
        match app.tool {
            Tool::Pencil => {
                app.pick_char_at(pos.0, pos.1);
            }
            Tool::Box | Tool::Line => {
                // Draw as if Shift were held: square boxes, axis-first lines.
                if app.is_renaming_layer() {
                    app.commit_layer_rename();
                }
                app.start_stroke(pos.0, pos.1, true);
                app.right_drawing = true;
            }
            Tool::Dropper => {
                app.pick_bg_at(pos.0, pos.1);
            }
            _ => {
                app.grab_at(pos.0, pos.1);
            }
        }
    } else if let Some(idx) = ui::hit_palette_grid(areas, app, col, row) {
        let items = app.palette_visible();
        if let Some(s) = items.get(idx) {
            app.set_status(format!(
                "pencil char '{s}' · click the palette to load it"
            ));
        }
    }
}

/// Wheel: `dir` is +1 (down) or -1 (up). The palette grid and the panels
/// scroll; over the canvas the wheel pans (Shift+wheel is horizontal).
fn handle_wheel(
    app: &mut App,
    areas: &LayoutAreas,
    col: u16,
    row: u16,
    dir: i32,
    shift: bool,
) {
    if app.timeline_visible() && ui::timeline_wheel(app, areas, col, row, dir, shift) {
        return;
    }
    if ui::over_palette_grid(areas, col, row) {
        app.scroll_palette(
            dir,
            ui::palette_grid_cols(areas),
            areas.palette_grid.height as usize,
        );
    } else if ui::over_tools(areas, col, row) {
        app.scroll_tools(
            dir,
            PickerRow::rows(app.tool).len(),
            areas.tools.height as usize,
        );
    } else if ui::over_layers(areas, col, row) {
        app.scroll_layers(
            dir,
            app.layer_panel_rows().len(),
            areas.layer_rows.height as usize,
        );
    } else if ui::over_widgets(areas, col, row) {
        if app.builder.is_some() {
            app.scroll_builder(dir);
        } else if app.template.is_some() {
            let visible = areas.widget_rows.height.saturating_sub(3) as usize;
            app.scroll_template_slots(dir, visible);
        } else if app.inspected_widget_id().is_some() {
            if app.inspector_edit_is_int() {
                app.inspector_cursor(dir);
            } else {
                let total = app.inspector_rows().len();
                app.scroll_inspector(dir, total, areas.widget_rows.height as usize);
            }
        } else {
            app.scroll_widgets(dir, ui::widgets_list_visible(areas));
        }
    } else if ui::over_colors(areas, col, row) {
        app.scroll_colors(
            dir,
            theme::color_rows().len(),
            areas.colors.height as usize,
        );
    } else if ui::over_canvas(areas, col, row) {
        if shift {
            app.viewport.0 += 3 * dir;
        } else {
            app.viewport.1 += 3 * dir;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use crossterm::event::KeyCode;
    use omaframe::model::{Document, PaintColor};

    use crate::event::handle_key;
    use crate::event::test_support::{dirty_app, isolated_root, mouse};
    use crate::term_area;

    #[test]
    fn unsaved_modal_owns_mouse() {
        let term = term_area(80, 24);
        let root = isolated_root("unsaved-mouse");
        let mut app = dirty_app(Some(root.join("m.oframe")));
        app.new_file_request();
        assert!(app.unsaved.is_some());
        let u = ui::unsaved_layout(term, app.dirty).expect("fits");
        let areas = ui::compute_layout_mode(term, app.doc.layers.len(), app.palette_tab, app.builder_active());
        handle_mouse(
            &mut app,
            &areas,
            term,
            mouse(MouseEventKind::Down(MouseButton::Left), 0, 0),
        );
        assert!(app.unsaved.is_none(), "click-away cancels the choice");
        assert!(app.dirty, "cancelling keeps the work");
        app.new_file_request();
        handle_mouse(
            &mut app,
            &areas,
            term,
            mouse(MouseEventKind::Down(MouseButton::Left), u.discard.x + 4, u.discard.y),
        );
        assert!(app.unsaved.is_none() && !app.dirty);
        assert_eq!(app.doc.cell(2, 2), None, "discard blanks the canvas");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn layer_panel_rename_and_delete_own_keys() {
        let mut app = App::new(Document::new("t", 80, 24), None);
        let n = app.doc.layers.len();
        app.apply_tree_hit(app::TreeHit::AddLayer);
        assert_eq!(app.doc.layers.len(), n + 1);
        assert_eq!(app.doc.active(), n, "add creates on top and activates");
        // A name click activates; an immediate second click renames.
        app.apply_tree_hit(app::TreeHit::NameLayer(1));
        app.apply_tree_hit(app::TreeHit::NameLayer(1));
        assert!(app.is_renaming_layer(), "double-click renames");
        handle_key(&mut app, KeyCode::Char('Z'), KeyModifiers::empty());
        handle_key(&mut app, KeyCode::Enter, KeyModifiers::empty());
        assert_eq!(app.doc.layers[1].name, "Z", "typing replaces the selected old name");
        // Delete x arms, then deletes.
        let top = app.doc.layers.len() - 1;
        app.select_tree_layer(top);
        app.apply_tree_hit(app::TreeHit::DeleteLayer(top));
        assert_eq!(app.pending_delete_layer, Some(top));
        app.apply_tree_hit(app::TreeHit::DeleteLayer(top));
        assert_eq!(app.doc.layers.len(), n);
    }

    #[test]
    fn canvas_mouse_stroke_round_trip() {
        let term = term_area(80, 24);
        let mut app = App::new(Document::new("t", 80, 24), None);
        let areas = ui::compute_layout_mode(term, app.doc.layers.len(), app.palette_tab, app.builder_active());
        let (x, y) = (areas.canvas.x + 3, areas.canvas.y + 4);
        assert_eq!(ui::hit_canvas(&areas, &app, x, y), Some((3, 4)));
        handle_mouse(&mut app, &areas, term, mouse(MouseEventKind::Down(MouseButton::Left), x, y));
        handle_mouse(&mut app, &areas, term, mouse(MouseEventKind::Drag(MouseButton::Left), x + 4, y));
        handle_mouse(&mut app, &areas, term, mouse(MouseEventKind::Up(MouseButton::Left), x + 4, y));
        assert!(app.doc.cell(3, 4).is_some(), "press painted");
        assert!(app.doc.cell(7, 4).is_some(), "drag painted");
        // Hover maps the same way without drawing.
        handle_mouse(&mut app, &areas, term, mouse(MouseEventKind::Moved, x + 1, y + 1));
        assert_eq!(app.cursor, (4, 5));
    }

    #[test]
    fn right_click_routes_per_tool() {
        let term = term_area(80, 24);
        let mut app = App::new(Document::new("t", 80, 24), None);
        // Known cell (5,5): `X` fg 9, bg 2.
        app.set_tool(Tool::Pencil);
        app.set_fg(PaintColor::theme("bright_red"));
        app.set_bg(Some(PaintColor::theme("green")));
        app.ch = "X".to_string();
        app.start_stroke(5, 5, false);
        app.end_stroke();
        let areas = ui::compute_layout_mode(term, app.doc.layers.len(), app.palette_tab, app.builder_active());
        let (x, y) = (areas.canvas.x + 5, areas.canvas.y + 5);
        let right = |app: &mut App, col: u16, row: u16| {
            handle_mouse(app, &areas, term, mouse(MouseEventKind::Down(MouseButton::Right), col, row));
        };
        // Pencil: character only, pots kept.
        app.ch = "o".to_string();
        app.set_fg(PaintColor::theme("yellow"));
        app.set_bg(None);
        right(&mut app, x, y);
        assert_eq!((app.ch.as_str(), &app.fg, &app.bg), ("X", &PaintColor::theme("yellow"), &None));
        // Dropper: bg only.
        app.set_tool(Tool::Dropper);
        app.set_fg(PaintColor::theme("red"));
        right(&mut app, x, y);
        assert_eq!((&app.fg, &app.bg), (&PaintColor::theme("red"), &Some(PaintColor::theme("green"))));
        // Text: fg+bg.
        app.set_tool(Tool::Text);
        app.set_fg(PaintColor::theme("magenta"));
        app.set_bg(None);
        right(&mut app, x, y);
        assert_eq!((&app.fg, &app.bg), (&PaintColor::theme("bright_red"), &Some(PaintColor::theme("green"))));
        assert!(!app.is_text_session());
        // Box: shift-forced square on press-drag-release. Characters mode, so
        // the gesture leaves cells; shape mode leaves one node instead.
        app.set_tool(Tool::Box);
        app.set_box_shapes(false);
        let (bx, by) = (areas.canvas.x + 10, areas.canvas.y + 10);
        right(&mut app, bx, by);
        assert!(app.right_drawing, "right gesture live");
        handle_mouse(&mut app, &areas, term, mouse(MouseEventKind::Drag(MouseButton::Right), bx + 3, by + 1));
        handle_mouse(&mut app, &areas, term, mouse(MouseEventKind::Up(MouseButton::Right), bx + 3, by + 1));
        assert!(!app.right_drawing, "released");
        assert_eq!(app.doc.cell(10, 10).unwrap().ch, "┌");
        assert_eq!(app.doc.cell(13, 10).unwrap().ch, "┐", "square, not 4x2");
        // Shape mode: the same gesture creates one box object, no cells.
        app.set_box_shapes(true);
        let (sx, sy) = (areas.canvas.x + 20, areas.canvas.y + 10);
        right(&mut app, sx, sy);
        handle_mouse(&mut app, &areas, term, mouse(MouseEventKind::Drag(MouseButton::Right), sx + 3, sy + 1));
        handle_mouse(&mut app, &areas, term, mouse(MouseEventKind::Up(MouseButton::Right), sx + 3, sy + 1));
        let node = app.doc.nodes.last().expect("box node");
        match &node.body {
            omaframe::model::Body::Box { rect, .. } => {
                assert_eq!(rect.w, rect.h, "square, not 4x2");
            }
            other => panic!("expected a box node, got {other:?}"),
        }
    }

    #[test]
    fn menu_click_routes_and_clips() {
        let mut app = App::new(Document::new("t", 80, 24), None);
        let areas = ui::compute_layout_mode(Rect::new(0, 0, 80, 24), 3, 3, false);
        let q = areas.menu_quit;
        assert_eq!(q.width, 1, "Quit falls back to its glyph: {q:?}");
        assert_eq!(ui::hit_menu(&areas, q.x, q.y), Some(ui::MenuAction::Quit));
        menu_action(&mut app, ui::MenuAction::Quit);
        assert!(app.should_quit, "Quit button quits a clean doc");
        // Narrow bars clip Edit and Settings but keep New and the close
        // glyph reachable.
        let narrow = ui::compute_layout_mode(Rect::new(0, 0, 60, 24), 3, 3, false);
        assert_eq!(narrow.menu_edit.width, 0);
        assert_eq!(narrow.menu_settings.width, 1, "Settings stays reachable");
        assert_eq!(narrow.menu_quit.width, 1);
        assert_eq!(
            ui::hit_menu(&narrow, narrow.menu_new.x, narrow.menu_new.y),
            Some(ui::MenuAction::New)
        );
    }
}
