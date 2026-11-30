//! Ratatui layout and rendering for the menu, tools rail, canvas, palette,
//! widgets, layers, colors and the modal overlays.
//!
//! [`compute_layout`] returns the inner content rects; render functions draw
//! the surrounding box in the rows and columns around them, and every mouse
//! hit-test takes the same [`LayoutAreas`] so clicks land on the rects that
//! were drawn. Small terminals fall back to a one-line guard instead of a
//! broken layout.

use ratatui::{
    layout::{Constraint, Direction, Layout, Rect},
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, Clear, Paragraph},
    Frame,
};

use crate::app::{
    fs_glyphs, App, DialogPurpose, FileDialog, Handle, LayerHit, PickerRow, Toggle, Tool,
    GLYPH_CATEGORIES, GLYPH_TAB, PALETTE_TABS,
};
use omaframe::model::{self, PaintColor};
use omaframe::theme;
use omaframe::theme::ColorRow;
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

// ---------------------------------------------------------------------------
// Layout
// ---------------------------------------------------------------------------

pub const MIN_W: u16 = 60;
pub const MIN_H: u16 = 16;
/// Left rail width: 17 outer, 15 inner (4 pre-label cells + label + padding).
const LEFT_W: u16 = 17;
/// Right column: 20 outer, 18 inner — tab rows, the search magnifier plus
/// count, an 8-wide glyph grid beside the scrollbar, the category stepper.
const PALETTE_W: u16 = 20;
const TOOLS_N: u16 = 20;
const MENU_H: u16 = 3;

/// Menu bar actions (top border of the center column).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum MenuAction {
    New,
    Save,
    SaveAs,
    Load,
    Quit,
}

/// 1-cell breathing gaps between the panel columns.
const GAP_W: u16 = 1;

/// Screen rects. `tools`, `colors`, `canvas`, `palette_*`, `widget_rows`,
/// `layer_rows` are inner rects (inside their panel borders); render draws
/// the box around them. Clicks in the gaps belong to no panel.
#[derive(Clone, Copy, Debug, Default)]
pub struct LayoutAreas {
    pub menu_top: Rect,
    pub menu_new: Rect,
    pub menu_save: Rect,
    pub menu_saveas: Rect,
    pub menu_load: Rect,
    pub menu_quit: Rect,
    pub tools: Rect,
    pub colors: Rect,
    pub canvas: Rect,
    pub palette_tabs: Rect,
    pub palette_groups: Rect,
    pub palette_search: Rect,
    pub palette_grid: Rect,
    /// Current-character caption under the glyph grid (height 0 off the
    /// Glyphs tab).
    pub palette_name: Rect,
    pub widget_rows: Rect,
    pub layer_rows: Rect,
    pub too_small: bool,
}

/// Pure layout: identical rects for rendering and mouse mapping.
///
/// Left column: tools box on top, colors box taking the rest. Center: menu
/// block over the canvas. Right: palette box, then widgets, then layers.
/// `tab` is kept for call-site stability; only the Glyphs tab varies the
/// palette box (category stepper + current-character caption).
pub fn compute_layout(area: Rect, n_layers: usize, tab: usize) -> LayoutAreas {
    if area.width < MIN_W || area.height < MIN_H {
        return LayoutAreas {
            too_small: true,
            ..Default::default()
        };
    }
    let h = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([
            Constraint::Length(LEFT_W),
            Constraint::Length(GAP_W),
            Constraint::Min(10),
            Constraint::Length(GAP_W),
            Constraint::Length(PALETTE_W),
        ])
        .split(area);
    let left_outer = h[0];
    let center_outer = h[2];
    let palette_outer = h[4];

    // Tools box is capped so the colors box keeps at least 5 outer rows;
    // overflow tools scroll inside a window instead of crushing colors.
    const MIN_COLORS_BOX_H: u16 = 5;
    let tools_outer_h = ((TOOLS_N + 2).min(left_outer.height.saturating_sub(MIN_COLORS_BOX_H)))
        .max(3)
        .min(left_outer.height);
    let tools_outer = Rect::new(left_outer.x, left_outer.y, left_outer.width, tools_outer_h);
    let tools = inset1(tools_outer);
    let colors_outer = Rect::new(
        left_outer.x,
        tools_outer.y + tools_outer.height,
        left_outer.width,
        left_outer.height.saturating_sub(tools_outer.height),
    );
    let colors = inset1(colors_outer);

    let menu_outer = Rect::new(
        center_outer.x,
        center_outer.y,
        center_outer.width,
        MENU_H.min(center_outer.height),
    );
    let menu_top = Rect::new(
        menu_outer.x + 1,
        menu_outer.y,
        menu_outer.width.saturating_sub(2),
        1,
    );
    // Menu items live in the top border at fixed offsets, clipped to
    // `menu_top` so a narrow center column never spills into the palette.
    // Clipped-away items become zero-width rects, which simply never hit.
    let clip_menu = |x: u16, w: u16| -> Rect {
        let end = menu_top.x.saturating_add(menu_top.width);
        let x = x.max(menu_top.x).min(end);
        let mw = end.saturating_sub(x).min(w);
        Rect::new(x, menu_top.y, mw, 1)
    };
    let menu_new = clip_menu(menu_outer.x + 3, 3);
    let menu_save = clip_menu(menu_outer.x + 9, 4);
    let menu_saveas = clip_menu(menu_outer.x + 16, 6);
    let menu_load = clip_menu(menu_outer.x + 25, 4);
    // Quit is right-aligned and all-or-nothing: it exists only when the full
    // `┐Quit┌─╮` tail fits. Ctrl+Q works regardless.
    let menu_quit = {
        let end = menu_top.x.saturating_add(menu_top.width);
        if menu_top.width as usize + 2 >= MENU_USED + MENU_QUIT_TAIL {
            Rect::new(end.saturating_sub(6), menu_top.y, 4, 1)
        } else {
            Rect::new(end, menu_top.y, 0, 1)
        }
    };
    let canvas_outer = Rect::new(
        center_outer.x,
        menu_outer.y + menu_outer.height,
        center_outer.width,
        center_outer.height.saturating_sub(menu_outer.height),
    );
    let canvas = inset1(canvas_outer);

    // Right column, bottom up: the layers box is capped so the palette box
    // keeps its minimum chrome (with many layers the list windows instead of
    // overlapping `palette_tabs`), then the widgets box, then the palette
    // gets the remainder.
    const MIN_PALETTE_BOX_H: u16 = 8;
    const MAX_LAYERS_BOX_H: u16 = 7;
    const MAX_WIDGETS_BOX_H: u16 = 7;
    let glyphs = tab == GLYPH_TAB;
    let name_h: u16 = if glyphs { 1 } else { 0 };
    let min_palette_box_h = MIN_PALETTE_BOX_H + if glyphs { 2 } else { 0 } + name_h;
    let layer_box_h = ((n_layers as u16 + 1 + 2)
        .min(MAX_LAYERS_BOX_H)
        .min(palette_outer.height.saturating_sub(min_palette_box_h)))
    .min(palette_outer.height);
    let layers_outer = Rect::new(
        palette_outer.x,
        palette_outer.y + palette_outer.height.saturating_sub(layer_box_h),
        palette_outer.width,
        layer_box_h,
    );
    let layer_rows = inset1(layers_outer);
    let above_layers_h = palette_outer.height.saturating_sub(layers_outer.height);
    let widgets_box_h = MAX_WIDGETS_BOX_H
        .min(above_layers_h.saturating_sub(min_palette_box_h))
        .min(above_layers_h);
    let widgets_outer = Rect::new(
        palette_outer.x,
        layers_outer.y.saturating_sub(widgets_box_h),
        palette_outer.width,
        widgets_box_h,
    );
    let widget_rows = inset1(widgets_outer);
    let palette_box_h = above_layers_h.saturating_sub(widgets_box_h);
    let palette_tabs = Rect::new(
        palette_outer.x + 1,
        palette_outer.y + 1,
        palette_outer.width.saturating_sub(2),
        2,
    );
    // Dividers (render-only rows) separate the tabs, the category stepper on
    // the Glyphs tab, and the search row.
    let palette_groups = Rect::new(
        palette_outer.x + 1,
        palette_tabs.y + palette_tabs.height + 1,
        palette_outer.width.saturating_sub(2),
        if glyphs { 1 } else { 0 },
    );
    let palette_search = Rect::new(
        palette_outer.x + 1,
        palette_groups.y + palette_groups.height + if glyphs { 1 } else { 0 },
        palette_outer.width.saturating_sub(2),
        1,
    );
    let palette_grid = Rect::new(
        palette_outer.x + 1,
        palette_search.y + 1 + 1,
        palette_outer.width.saturating_sub(2),
        // top, tabs, divider, [group, divider,] search, divider, [name,] bottom
        palette_box_h.saturating_sub((1 + 2 + 1 + 1 + 1 + 1) + if glyphs { 2 } else { 0 } + name_h),
    );
    let palette_name = Rect::new(
        palette_outer.x + 1,
        palette_outer.y + palette_box_h.saturating_sub(2),
        palette_outer.width.saturating_sub(2),
        name_h,
    );

    LayoutAreas {
        menu_top,
        menu_new,
        menu_save,
        menu_saveas,
        menu_load,
        menu_quit,
        tools,
        colors,
        canvas,
        palette_tabs,
        palette_groups,
        palette_search,
        palette_grid,
        palette_name,
        widget_rows,
        layer_rows,
        too_small: false,
    }
}

/// Shrink a panel outer rect by its 1-cell border.
fn inset1(r: Rect) -> Rect {
    Rect::new(
        r.x.saturating_add(1),
        r.y.saturating_add(1),
        r.width.saturating_sub(2),
        r.height.saturating_sub(2),
    )
}

/// Windowed list offset: render and hit-testing share it, so a stale scroll
/// after the box grows can neither paint blank rows nor map the wrong item.
fn clamp_scroll(scroll: usize, total: usize, visible: usize) -> usize {
    scroll.min(total.saturating_sub(visible.max(1)))
}

// ---------------------------------------------------------------------------
// Hit-testing (screen → action)
// ---------------------------------------------------------------------------

fn contains(r: Rect, col: u16, row: u16) -> bool {
    col >= r.x && row >= r.y && col < r.x + r.width && row < r.y + r.height
}

pub fn hit_tool(areas: &LayoutAreas, scroll: usize, col: u16, row: u16) -> Option<PickerRow> {
    if !contains(areas.tools, col, row) {
        return None;
    }
    let total = PickerRow::ROWS.len();
    let gh = areas.tools.height as usize;
    let scroll = clamp_scroll(scroll, total, gh);
    let off = (col - areas.tools.x) as usize;
    // Overflow only: the bar owns the rail's last column.
    if scrollbar_geom(total, scroll, gh).is_some() && off + 1 >= areas.tools.width as usize {
        return None;
    }
    let idx = scroll + (row - areas.tools.y) as usize;
    match PickerRow::ROWS.get(idx).copied() {
        Some(PickerRow::Sep) | None => None,
        some => some,
    }
}

/// Shared scrollbar hit over a panel's inner content rect: `▲` steps up, `▼`
/// steps down, a track click reports its 0-based row below the `▲`. The thumb
/// itself is a miss — presses there start a drag ([`bar_thumb_grab`]).
fn hit_bar(rect: Rect, total: usize, scroll: usize, col: u16, row: u16) -> Option<ColorBarHit> {
    let gh = rect.height as usize;
    let (tstart, tlen) = scrollbar_geom(total, scroll, gh)?;
    if !contains(rect, col, row) {
        return None;
    }
    if col != rect.x + rect.width.saturating_sub(1) {
        return None;
    }
    let r = (row - rect.y) as usize;
    if r == 0 {
        return Some(ColorBarHit::Up);
    }
    if r + 1 == gh {
        return Some(ColorBarHit::Down);
    }
    let tr = r - 1;
    if tr >= tstart && tr < tstart + tlen {
        return None;
    }
    Some(ColorBarHit::Jump(tr))
}

/// Tools-rail scrollbar clicks. Overflow only.
pub fn hit_tools_bar(
    areas: &LayoutAreas,
    scroll: usize,
    col: u16,
    row: u16,
) -> Option<ColorBarHit> {
    hit_bar(areas.tools, PickerRow::ROWS.len(), scroll, col, row)
}

/// Shift the tools rail just enough to show the active tool. Called once per
/// tool change by the event loop, never per frame, so a wheel scroll sticks.
pub fn follow_active_tool(app: &mut App, visible: usize) {
    let total = PickerRow::ROWS.len();
    let gh = visible.max(1);
    let max_scroll = total.saturating_sub(gh);
    let Some(ai) = PickerRow::ROWS
        .iter()
        .position(|r| *r == PickerRow::Tool(app.tool))
    else {
        return;
    };
    let scroll = app.tools_scroll.min(max_scroll);
    let next = if ai < scroll {
        ai
    } else if ai >= scroll + gh {
        ai + 1 - gh
    } else {
        scroll
    };
    app.tools_scroll = next.min(max_scroll);
}

pub fn over_tools(areas: &LayoutAreas, col: u16, row: u16) -> bool {
    contains(areas.tools, col, row)
}

/// Map a click in the 2×2 tab grid: row 0 → Basic | Blocks, row 1 →
/// Symbols | Glyphs. The midpoint splits each row's halves.
pub fn hit_palette_tab(areas: &LayoutAreas, col: u16, row: u16) -> Option<usize> {
    if !contains(areas.palette_tabs, col, row) {
        return None;
    }
    let r = (row - areas.palette_tabs.y) as usize;
    if r >= 2 {
        return None;
    }
    let mid = areas.palette_tabs.x + areas.palette_tabs.width / 2;
    let idx = r * 2 + usize::from(col >= mid);
    (idx < PALETTE_TABS.len()).then_some(idx)
}

/// Search field hit (every tab): focuses the filter for typing.
pub fn hit_search_field(areas: &LayoutAreas, col: u16, row: u16) -> bool {
    contains(areas.palette_search, col, row)
}

/// Glyph-category stepper halves (`◀ {category} ▶`, Glyphs tab only): left
/// half steps back, right half forward. The rect is zero-height elsewhere.
pub fn hit_palette_groups(areas: &LayoutAreas, col: u16, row: u16) -> Option<i32> {
    if !contains(areas.palette_groups, col, row) {
        return None;
    }
    let mid = areas.palette_groups.x + areas.palette_groups.width / 2;
    Some(if col < mid { -1 } else { 1 })
}

/// Grid columns: a 1-cell left pad plus the reserved last column for the
/// scrollbar leave `(width - 2) / 2` two-wide slots. [`hit_palette_grid`] and
/// the renderer agree on this.
pub fn palette_grid_cols(areas: &LayoutAreas, _tab: usize) -> usize {
    ((areas.palette_grid.width.saturating_sub(2) / 2).max(1)) as usize
}

/// Palette scroll clamped to the visible window.
fn palette_scroll_clamped(areas: &LayoutAreas, app: &App) -> usize {
    let gh = areas.palette_grid.height as usize;
    let cols = palette_grid_cols(areas, app.palette_tab).max(1);
    let rows = app.palette_visible().len().div_ceil(cols);
    clamp_scroll(app.palette_scroll, rows, gh)
}

/// `(thumb_start, thumb_len)` for the palette grid, in track rows. `None`
/// when the grid fits or there is no room for a bar (`gh < 3`).
fn palette_bar_geom(areas: &LayoutAreas, app: &App) -> Option<(usize, usize)> {
    let gh = areas.palette_grid.height as usize;
    let cols = palette_grid_cols(areas, app.palette_tab).max(1);
    let rows = app.palette_visible().len().div_ceil(cols);
    scrollbar_geom(rows, palette_scroll_clamped(areas, app), gh)
}

/// Whether more rows exist above/below the visible window. Render and
/// hit-testing share it so the arrows always agree with clicks.
pub fn palette_scroll_hint(areas: &LayoutAreas, app: &App) -> (bool, bool) {
    let gh = areas.palette_grid.height as usize;
    if gh == 0 {
        return (false, false);
    }
    let len = app.palette_visible().len();
    let cols = palette_grid_cols(areas, app.palette_tab);
    let scroll = palette_scroll_clamped(areas, app);
    (scroll > 0, (scroll + gh) * cols < len)
}

/// Map a click on the palette scrollbar to its direction (`-1` up, `+1`
/// down). Callers must consult this before [`hit_palette_grid`]: the bar owns
/// its cells. With room for the bar (`gh >= 3`) the reserved last column
/// scrolls: `▲` up, `▼` down, a track click steps toward the click. The thumb
/// is a miss (see [`bar_thumb_grab`]). Without room, the last slot of the
/// first and last row act as arrows; on a single-row grid up wins because
/// there is only one slot.
pub fn hit_palette_scroll(areas: &LayoutAreas, app: &App, col: u16, row: u16) -> Option<i32> {
    if !contains(areas.palette_grid, col, row) {
        return None;
    }
    let gh = areas.palette_grid.height as usize;
    if gh == 0 {
        return None;
    }
    let rel_row = (row - areas.palette_grid.y) as usize;
    if let Some((tstart, tlen)) = palette_bar_geom(areas, app) {
        if col != areas.palette_grid.x + areas.palette_grid.width.saturating_sub(1) {
            return None;
        }
        if rel_row == 0 {
            return Some(-1);
        }
        if rel_row + 1 == gh {
            return Some(1);
        }
        let tr = rel_row - 1;
        if tr >= tstart && tr < tstart + tlen {
            return None;
        }
        return Some(if tr < tstart { -1 } else { 1 });
    }
    let (up, down) = palette_scroll_hint(areas, app);
    if !up && !down {
        return None;
    }
    // Arrows own the last 2-wide slot (content starts after the left pad).
    if col == areas.palette_grid.x {
        return None;
    }
    let cols = palette_grid_cols(areas, app.palette_tab);
    let rel_col = ((col - areas.palette_grid.x - 1) / 2) as usize;
    if rel_col + 1 != cols {
        return None;
    }
    if up && rel_row == 0 {
        return Some(-1);
    }
    if down && rel_row == gh - 1 && !(gh == 1 && up) {
        return Some(1);
    }
    None
}

/// Map a click in the palette grid to an index into
/// [`App::palette_visible`].
pub fn hit_palette_grid(areas: &LayoutAreas, app: &App, col: u16, row: u16) -> Option<usize> {
    if !contains(areas.palette_grid, col, row) {
        return None;
    }
    let cols = palette_grid_cols(areas, app.palette_tab);
    let items = app.palette_visible();
    // The bar owns the last column whenever there is room for its ends.
    let gh = areas.palette_grid.height as usize;
    if gh >= 2 && col == areas.palette_grid.x + areas.palette_grid.width.saturating_sub(1) {
        return None;
    }
    // The 1-cell left pad never picks.
    let off = col.saturating_sub(areas.palette_grid.x);
    if off == 0 {
        return None;
    }
    let rel_row = (row - areas.palette_grid.y) as usize;
    let rel_col = ((off - 1) / 2) as usize;
    if rel_col >= cols {
        return None;
    }
    let idx = (palette_scroll_clamped(areas, app) + rel_row) * cols + rel_col;
    (idx < items.len()).then_some(idx)
}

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
) -> Option<ColorBarHit> {
    hit_bar(areas.layer_rows, 1 + n_layers, scroll, col, row)
}

pub fn over_layers(areas: &LayoutAreas, col: u16, row: u16) -> bool {
    contains(areas.layer_rows, col, row)
}

pub fn over_widgets(areas: &LayoutAreas, col: u16, row: u16) -> bool {
    contains(areas.widget_rows, col, row)
}

/// Content width of the Layers panel (inner width minus the scrollbar column
/// when visible). Shared by render and hit-testing so the delete-x column
/// agrees with what is drawn.
pub fn layers_content_w(areas: &LayoutAreas, n_layers: usize) -> usize {
    let w = areas.layer_rows.width as usize;
    let gh = areas.layer_rows.height as usize;
    if scrollbar_geom(1 + n_layers, 0, gh).is_some() {
        w.saturating_sub(1)
    } else {
        w
    }
}

/// Map a click in the menu top border to New/Save/SaveAs/Load/Quit. Quit is
/// right-aligned and never overlaps the left-anchored items.
pub fn hit_menu(areas: &LayoutAreas, col: u16, row: u16) -> Option<MenuAction> {
    if contains(areas.menu_quit, col, row) {
        Some(MenuAction::Quit)
    } else if contains(areas.menu_new, col, row) {
        Some(MenuAction::New)
    } else if contains(areas.menu_save, col, row) {
        Some(MenuAction::Save)
    } else if contains(areas.menu_saveas, col, row) {
        Some(MenuAction::SaveAs)
    } else if contains(areas.menu_load, col, row) {
        Some(MenuAction::Load)
    } else {
        None
    }
}

/// Total grouped Colors-panel rows (see `theme::color_rows`). The group
/// structure is theme-independent, so the default theme gives the count.
pub fn colors_total_rows() -> usize {
    theme::color_rows(&theme::defaults()).len()
}

/// Colors scroll clamped to the visible window.
fn colors_scroll_clamped(areas: &LayoutAreas, app: &App) -> usize {
    clamp_scroll(
        app.colors_scroll,
        colors_total_rows(),
        areas.colors.height as usize,
    )
}

/// Scrollbar geometry: `(thumb_start, thumb_len)` in track coordinates (the
/// track is the inner height minus the `▲▼` rows). `None` when everything
/// fits or there is no room for a bar.
pub fn scrollbar_geom(total: usize, scroll: usize, visible: usize) -> Option<(usize, usize)> {
    if total <= visible || visible < 3 {
        return None;
    }
    let track = visible - 2;
    let max_scroll = total - visible;
    let start = scroll.min(max_scroll);
    let thumb_len = ((visible * track) / total).max(1).min(track);
    let thumb_start = if max_scroll == 0 || track <= thumb_len {
        0
    } else {
        start * (track - thumb_len) / max_scroll
    };
    Some((thumb_start, thumb_len))
}

/// Colors-panel scrollbar clicks. `Jump` carries the 0-based track row.
pub enum ColorBarHit {
    Up,
    Down,
    Jump(usize),
}

pub fn hit_colors_bar(areas: &LayoutAreas, app: &App, col: u16, row: u16) -> Option<ColorBarHit> {
    hit_bar(
        areas.colors,
        colors_total_rows(),
        app.colors_scroll,
        col,
        row,
    )
}

/// Target scroll for a track click at `track_row`: proportional position,
/// ends exact.
pub fn colors_bar_target(total: usize, visible: usize, track_row: usize) -> usize {
    let max = total.saturating_sub(visible.max(1));
    let track = visible.saturating_sub(2);
    if track <= 1 {
        return if track_row == 0 { 0 } else { max };
    }
    (track_row * max / (track - 1)).min(max)
}

/// Thumb grab offset for a press on a scrollbar thumb: `rect` is the bar's
/// full-height rect (arrows included), `total`/`scroll` the same pair
/// [`scrollbar_geom`] takes. Returns the pointer's offset into the thumb so a
/// drag holds it instead of jumping. `None` on arrows, track, missing bars,
/// and anywhere outside the bar column. Shared by every draggable bar.
pub fn bar_thumb_grab(
    rect: Rect,
    total: usize,
    scroll: usize,
    col: u16,
    row: u16,
) -> Option<usize> {
    let gh = rect.height as usize;
    if !contains(rect, col, row) {
        return None;
    }
    if col != rect.x + rect.width.saturating_sub(1) {
        return None;
    }
    let r = (row - rect.y) as usize;
    if r == 0 || r + 1 >= gh {
        return None;
    }
    let (tstart, tlen) = scrollbar_geom(total, scroll, gh)?;
    let tr = r - 1;
    (tr >= tstart && tr < tstart + tlen).then_some(tr - tstart)
}

/// Scroll offset for a thumb drag held with `grab` at signed track-row `tr`
/// (below the `▲`; overshoot clamps to the ends). Exact inverse of the
/// [`scrollbar_geom`] thumb placement, so the thumb follows the pointer.
/// `None` when no bar applies (the list shrank mid-drag).
pub fn scrollbar_drag_scroll(total: usize, visible: usize, tr: i32, grab: usize) -> Option<usize> {
    let track = visible.checked_sub(2)? as i32;
    let max = total.checked_sub(visible.max(1))? as i32;
    let (_, tlen) = scrollbar_geom(total, 0, visible)?;
    let span = track - tlen as i32;
    if span <= 0 {
        return Some(0);
    }
    let tstart = (tr - grab as i32).clamp(0, span);
    Some((tstart * max / span) as usize)
}

/// Map a click in the Colors panel to a row index into `theme::color_rows`
/// (scroll-adjusted). `main.rs` maps the row: headers are not clickable,
/// `Transparent` clears the pot, `Entry` sets it.
pub fn hit_colors(areas: &LayoutAreas, app: &App, col: u16, row: u16) -> Option<usize> {
    if !contains(areas.colors, col, row) {
        return None;
    }
    // The scrollbar owns the last column when visible.
    let total = colors_total_rows();
    let gh = areas.colors.height as usize;
    let scroll = colors_scroll_clamped(areas, app);
    if scrollbar_geom(total, scroll, gh).is_some() && col >= areas.colors.x + areas.colors.width - 1
    {
        return None;
    }
    let idx = scroll + (row - areas.colors.y) as usize;
    (idx < total).then_some(idx)
}

pub fn over_colors(areas: &LayoutAreas, col: u16, row: u16) -> bool {
    contains(areas.colors, col, row)
}

/// Map a canvas click to a document cell (viewport-adjusted).
pub fn hit_canvas(areas: &LayoutAreas, app: &App, col: u16, row: u16) -> Option<(i32, i32)> {
    if !contains(areas.canvas, col, row) {
        return None;
    }
    let dx = (col - areas.canvas.x) as i32;
    let dy = (row - areas.canvas.y) as i32;
    Some((app.viewport.0 + dx, app.viewport.1 + dy))
}

pub fn over_palette_grid(areas: &LayoutAreas, col: u16, row: u16) -> bool {
    contains(areas.palette_grid, col, row)
}

pub fn over_canvas(areas: &LayoutAreas, col: u16, row: u16) -> bool {
    contains(areas.canvas, col, row)
}

// ---------------------------------------------------------------------------
// File dialog overlay (pure geometry shared by render + main.rs clicks)
// ---------------------------------------------------------------------------

/// Modal cap sizes: the dialog is `min(75, w-4)` × `min(28, h-2)`.
pub const DLG_MAX_W: u16 = 75;
pub const DLG_MAX_H: u16 = 28;
/// Places-sidebar width (inner columns, icon + label).
pub const DLG_SIDEBAR_W: u16 = 19;
/// All three bottom button boxes are 11 wide × 3 tall rounded boxes.
pub const DLG_BTN_W: u16 = 11;
/// Size column content width (right-aligned, e.g. `"   14kb"`).
pub const DLG_SIZE_W: u16 = 7;
/// Modified column content width (`" "` + 10-char date).
pub const DLG_MOD_W: u16 = 11;
/// Minimum outer width: chrome (45) + an 8-wide name column.
const DLG_MIN_W: u16 = 53;
/// Minimum outer height: 10 chrome rows + 3 data rows.
const DLG_MIN_H: u16 = 13;

/// Screen rects for the modal file dialog. There is no title row — the
/// confirm button label (`Open` vs `Save`) carries the purpose. `msg_row` is
/// zero-height unless a message is showing (it borrows one list row).
#[derive(Clone, Copy, Debug)]
pub struct DialogLayout {
    pub outer: Rect,
    pub cancel: Rect,
    pub folder: Rect,
    pub save: Rect,
    pub path_row: Rect,
    pub msg_row: Rect,
    pub sidebar: Rect,
    pub list: Rect,
}

/// Centered modal `min(75, w-4)` × `min(28, h-2)`; `None` when the area is
/// below the 60×16 minimum or the dialog would shrink past 53×13.
///
/// `msg` must come from [`dialog_messaging`] for the live dialog: the message
/// row only exists while an error/alarm shows, so render and hit-testing must
/// agree on it — event code should call [`dialog_layout_for`] instead.
///
/// At 75×28 (`nm = dw-45` the name column): `path_row` at `y+1`; header at
/// `y+3`; rule at `y+4`; data rows `y+5..y+5+data` with `data = dh-10`
/// (`dh-11` while messaging); `sidebar` at `x+1`; `list` at `x+20`;
/// message row at `y+5+data`; bottom divider at `y+dh-5`; button boxes at
/// `y+dh-4` (`Cancel` at `x+2`, confirm right-aligned at `x+dw-2`,
/// `+Folder` in the 3-gap before it). Column dividers at `x+20`, `x+dw-24`
/// and `x+dw-15`; the list's last column is the scrollbar.
pub fn dialog_layout(area: Rect, msg: bool) -> Option<DialogLayout> {
    if area.width < MIN_W || area.height < MIN_H {
        return None;
    }
    let dw = DLG_MAX_W.min(area.width.saturating_sub(4));
    let dh = DLG_MAX_H.min(area.height.saturating_sub(2));
    if dw < DLG_MIN_W || dh < DLG_MIN_H {
        return None;
    }
    let x = area.x + (area.width - dw) / 2;
    let y = area.y + (area.height - dh) / 2;
    let data_h = dh - 10 - u16::from(msg);
    let save_x = x + dw - 2 - DLG_BTN_W;
    let btn_y = y + dh - 4;
    let msg_y = y + 5 + data_h;
    Some(DialogLayout {
        outer: Rect::new(x, y, dw, dh),
        cancel: Rect::new(x + 2, btn_y, DLG_BTN_W, 3),
        folder: Rect::new(save_x - DLG_BTN_W - 3, btn_y, DLG_BTN_W, 3),
        save: Rect::new(save_x, btn_y, DLG_BTN_W, 3),
        path_row: Rect::new(x, y + 1, dw, 1),
        msg_row: Rect::new(x, msg_y, dw, u16::from(msg)),
        sidebar: Rect::new(x + 1, y + 4, DLG_SIDEBAR_W, data_h + 1),
        list: Rect::new(x + 20, y + 5, dw.saturating_sub(21), data_h),
    })
}

/// Layout for the live dialog: derives the message-row flag from the dialog
/// state so render and hit-testing agree.
pub fn dialog_layout_for(app: &App, area: Rect) -> Option<DialogLayout> {
    let msg = app
        .file_dialog
        .as_ref()
        .map(|d| dialog_messaging(d, app.overwrite_armed().is_some()))
        .unwrap_or(false);
    dialog_layout(area, msg)
}

/// Whether the dialog shows its inline message row: failures and the
/// overwrite alarm only.
pub fn dialog_messaging(dlg: &FileDialog, armed: bool) -> bool {
    dlg.error.is_some() || armed
}

/// Which bottom-row button a click hit, if any.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum DialogButton {
    Cancel,
    Folder,
    Save,
}

/// Map a click to a bottom button box (full 11×3 boxes). Consult before the
/// list scrollbar, sidebar, and list: the boxes own their rows.
pub fn hit_dialog_button(layout: &DialogLayout, col: u16, row: u16) -> Option<DialogButton> {
    if contains(layout.cancel, col, row) {
        Some(DialogButton::Cancel)
    } else if contains(layout.folder, col, row) {
        Some(DialogButton::Folder)
    } else if contains(layout.save, col, row) {
        Some(DialogButton::Save)
    } else {
        None
    }
}

/// Map a click on the file-list scrollbar. The bar owns the list's last
/// column on every data row: `▲`/`▼` always step, middle rows jump once the
/// list overflows and fall through to the list while it fits. Consult after
/// [`hit_dialog_button`] and before [`hit_dialog_list`]; `start` is the
/// [`dialog_list_start`] window offset render and hit-testing share.
pub fn hit_dialog_bar(
    layout: &DialogLayout,
    total: usize,
    start: usize,
    col: u16,
    row: u16,
) -> Option<ColorBarHit> {
    let gh = layout.list.height as usize;
    if gh == 0 || !contains(layout.list, col, row) {
        return None;
    }
    if col != layout.list.x + layout.list.width - 1 {
        return None;
    }
    let r = (row - layout.list.y) as usize;
    if r == 0 {
        return Some(ColorBarHit::Up);
    }
    if r + 1 == gh {
        return Some(ColorBarHit::Down);
    }
    let (tstart, tlen) = scrollbar_geom(total, start, gh)?;
    let tr = r - 1;
    if tr >= tstart && tr < tstart + tlen {
        return None;
    }
    Some(ColorBarHit::Jump(tr))
}

/// Target selection index for a list-scrollbar track click.
pub fn dialog_bar_target(total: usize, visible: usize, track_row: usize) -> usize {
    colors_bar_target(total, visible, track_row)
}

/// True when the cell is inside the dialog list (data rows including the bar
/// column): wheel events there scroll the file list.
pub fn over_dialog_list(layout: &DialogLayout, col: u16, row: u16) -> bool {
    contains(layout.list, col, row)
}

/// True when the cell is on the path row: clicking it focuses the path field.
pub fn hit_dialog_path(layout: &DialogLayout, col: u16, row: u16) -> bool {
    contains(layout.path_row, col, row)
}

/// Map a click in the Places sidebar to a `FileDialog::sidebar` index.
pub fn hit_dialog_sidebar(
    layout: &DialogLayout,
    dlg: &FileDialog,
    col: u16,
    row: u16,
) -> Option<usize> {
    if !contains(layout.sidebar, col, row) {
        return None;
    }
    let idx = (row - layout.sidebar.y) as usize;
    (idx < dlg.sidebar.len()).then_some(idx)
}

/// First visible file-list row. Derived from `(selected, height)` rather than
/// a stored offset so the window follows the highlight (last-row-pinned) and
/// render and hit-testing cannot disagree.
pub fn dialog_list_start(dlg: &FileDialog, height: u16) -> usize {
    let h = height as usize;
    if h == 0 {
        return 0;
    }
    let sel = dlg.selected.unwrap_or(0);
    let max_start = dlg.entries.len().saturating_sub(h);
    sel.saturating_sub(h.saturating_sub(1)).min(max_start)
}

/// Map a click in the file list to a `FileDialog::entries` index. The
/// scrollbar owns the last column when visible, so check the bar first.
pub fn hit_dialog_list(
    layout: &DialogLayout,
    dlg: &FileDialog,
    col: u16,
    row: u16,
) -> Option<usize> {
    if !contains(layout.list, col, row) {
        return None;
    }
    let start = dialog_list_start(dlg, layout.list.height);
    let gh = layout.list.height as usize;
    if scrollbar_geom(dlg.entries.len(), start, gh).is_some()
        && col >= layout.list.x + layout.list.width - 1
    {
        return None;
    }
    let idx = start + (row - layout.list.y) as usize;
    (idx < dlg.entries.len()).then_some(idx)
}

/// Fixed unsaved-changes modal: title, blank, one message line, blank, then
/// three 11-wide rounded button boxes with 2-cell margins and 1-cell gaps.
pub const UNSAVED_W: u16 = 41;
pub const UNSAVED_H: u16 = 8;

/// Screen rects for the unsaved-work modal.
#[derive(Clone, Copy, Debug)]
pub struct UnsavedLayout {
    pub outer: Rect,
    pub save: Rect,
    pub discard: Rect,
    pub cancel: Rect,
}

pub fn unsaved_layout(area: Rect) -> Option<UnsavedLayout> {
    if area.width < MIN_W || area.height < MIN_H {
        return None;
    }
    let (w, h) = (UNSAVED_W, UNSAVED_H);
    if area.width < w + 2 || area.height < h + 2 {
        return None;
    }
    let x = area.x + (area.width - w) / 2;
    let y = area.y + (area.height - h) / 2;
    Some(UnsavedLayout {
        outer: Rect::new(x, y, w, h),
        save: Rect::new(x + 3, y + 4, 11, 3),
        discard: Rect::new(x + 15, y + 4, 11, 3),
        cancel: Rect::new(x + 27, y + 4, 11, 3),
    })
}

/// Which unsaved-modal button a click hit, if any.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum UnsavedButton {
    Save,
    Discard,
    Cancel,
}

/// Map a click to an unsaved-modal button. It owns the screen while open.
pub fn hit_unsaved_button(layout: &UnsavedLayout, col: u16, row: u16) -> Option<UnsavedButton> {
    if contains(layout.save, col, row) {
        Some(UnsavedButton::Save)
    } else if contains(layout.discard, col, row) {
        Some(UnsavedButton::Discard)
    } else if contains(layout.cancel, col, row) {
        Some(UnsavedButton::Cancel)
    } else {
        None
    }
}

// ---------------------------------------------------------------------------
// Rendering
// ---------------------------------------------------------------------------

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
    let mut tail: Vec<Span> = vec![
        Span::styled("┐".to_string(), edge),
        Span::styled("Cursor".to_string(), word),
        Span::styled(":".to_string(), sep),
    ];
    let mut tail_len = 1 + 6 + 1;
    num(cx, digits, &mut tail, &mut tail_len);
    tail.push(Span::styled(",".to_string(), sep));
    tail_len += 1;
    num(cy, digits, &mut tail, &mut tail_len);
    // Right end: `┌─╮` (square break, one dash, rounded corner).
    for s in ["┌", "─", "╮"] {
        tail.push(Span::styled(s.to_string(), edge));
        tail_len += 1;
    }
    if head_len + tail_len > total {
        let plain = format!("╭─┐Origin:{ox},{oy}┌Cursor:{cx},{cy}┌─╮");
        return Line::from(Span::styled(truncate_to(&plain, total), edge));
    }
    let mut spans = head;
    spans.push(Span::styled("─".repeat(total - head_len - tail_len), edge));
    spans.extend(tail);
    Line::from(spans)
}

/// Canvas bottom border: `╰─┘Size:{WxH}└──…──╯` (`"empty"` when there is no
/// content), exactly `w + 2` cells.
fn canvas_bottom(w: usize, size: Option<(u32, u32)>, t: &theme::Theme) -> Line<'static> {
    let edge = Style::default().fg(tool_var(t, "yellow"));
    let word = Style::default().fg(tool_var(t, "dark_foreground"));
    let sep = Style::default().fg(tool_var(t, "selection"));
    let digits = Style::default().fg(tool_var(t, "dark_foreground"));
    let mut head: Vec<Span> = vec![
        Span::styled("╰─┘".to_string(), edge),
        Span::styled("Size".to_string(), word),
        Span::styled(":".to_string(), sep),
    ];
    let mut head_len = 3 + 4 + 1;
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
    spans.push(Span::styled("─".repeat(total - head_len - 1), edge));
    spans.push(Span::styled("╯".to_string(), edge));
    Line::from(spans)
}

/// Outer rect around an inner content rect (inverse of `inset1`).
fn outer_of(inner: Rect) -> Rect {
    frame_around(inner, inner.height)
}

/// Frame rect around stacked inner rows starting at `inner` (top-aligned):
/// inverse of `inset1` with an overridden content height, for panels whose
/// outer box spans several stacked inner rects (the palette column).
fn frame_around(inner: Rect, inner_h: u16) -> Rect {
    Rect::new(
        inner.x.saturating_sub(1),
        inner.y.saturating_sub(1),
        inner.width.saturating_add(2),
        inner_h.saturating_add(2),
    )
}

/// Draw a boxed panel: top border line, side borders, bottom border line.
fn draw_box(f: &mut Frame, outer: Rect, top: Line<'static>, side: Style, bottom: Line<'static>) {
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
fn panel_frame(f: &mut Frame, outer: Rect, title: &str, focused: bool, t: &theme::Theme) {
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
fn modal_frame(f: &mut Frame, outer: Rect, title: &str, t: &theme::Theme) {
    let w = outer.width.saturating_sub(2) as usize;
    draw_box(
        f,
        outer,
        modal_top(w, title, t),
        Style::default().fg(tool_var(t, "dark_foreground")),
        modal_bottom(w, t),
    );
}

/// Menu top border: the four actions sit in the border —
/// `╭─┐New┌─┐Save┌─┐SaveAs┌─┐Open┌──…──╮`, exactly `w + 2` cells. Write
/// actions carry accent, navigate actions foreground; `SaveAs` is two-tone
/// and `Load` renders as `Open` (matching the dialog confirm button). The
/// spans reproduce the [`compute_layout`] hit offsets exactly.
fn menu_top_line(t: &theme::Theme) -> Line<'static> {
    let edge = Style::default().fg(tool_var(t, "yellow"));
    let nav = Style::default()
        .fg(tool_var(t, "foreground"))
        .add_modifier(Modifier::BOLD);
    // The accent field directly, not the `accent` theme variable: the
    // variable falls back to the foreground on themes without the key.
    let write = Style::default().fg(t.accent).add_modifier(Modifier::BOLD);
    Line::from(vec![
        Span::styled("╭─┐", edge),
        Span::styled("New", nav),
        Span::styled("┌─┐", edge),
        Span::styled("Save", write),
        Span::styled("┌─┐", edge),
        Span::styled("Save", nav),
        Span::styled("As", write),
        Span::styled("┌─┐", edge),
        Span::styled("Open", nav),
        Span::styled("┌", edge),
    ])
}

/// Display cells consumed by [`menu_top_line`] before the fill run.
const MENU_USED: usize = 30; // ╭─┐(3) New(3) ┌─┐(3) Save(4) ┌─┐(3) SaveAs(6) ┌─┐(3) Open(4) ┌(1)
/// Display cells consumed by the right-aligned Quit tail (`┐Quit┌─╮`).
const MENU_QUIT_TAIL: usize = 8; // ┐(1) Quit(4) ┌(1) ─(1) ╮(1)

fn render_menu(f: &mut Frame, areas: &LayoutAreas, app: &App, t: &theme::Theme) {
    let outer = outer_of(areas.menu_top);
    let w = areas.menu_top.width as usize;
    let mut line = menu_top_line(t);
    let edge = Style::default().fg(tool_var(t, "yellow"));
    let quit_hot = Style::default()
        .fg(tool_var(t, "muted"))
        .add_modifier(Modifier::BOLD);
    let quit_rest = Style::default()
        .fg(tool_var(t, "foreground"))
        .add_modifier(Modifier::BOLD);
    // The Quit tail renders only when it fits whole; narrow bars fall back to
    // fill + `╮`.
    if w + 2 >= MENU_USED + MENU_QUIT_TAIL {
        line.spans.push(Span::styled(
            "─".repeat(w + 2 - MENU_USED - MENU_QUIT_TAIL),
            edge,
        ));
        line.spans.push(Span::styled("┐", edge));
        line.spans.push(Span::styled("Q", quit_hot));
        line.spans.push(Span::styled("uit", quit_rest));
        line.spans.push(Span::styled("┌", edge));
        line.spans.push(Span::styled("─", edge));
        line.spans.push(Span::styled("╮", edge));
    } else if w + 2 > MENU_USED {
        line.spans
            .push(Span::styled("─".repeat(w + 2 - MENU_USED - 1) + "╮", edge));
    } else {
        line.spans.push(Span::styled("╮", edge));
    }
    debug_assert_eq!(
        MENU_USED,
        disp_w("╭─┐New┌─┐Save┌─┐SaveAs┌─┐Open┌"),
        "menu offsets drifted from compute_layout hit rects"
    );
    // File row: title-role label, truncated path, red dirty star.
    let budget = w.saturating_sub(8); // │␣File:(7) + ␣(1)
    let full = app.full_path_label();
    let (path, star) = match (app.dirty, full.strip_suffix('*')) {
        (true, Some(base)) => (truncate_to(base, budget.saturating_sub(1)), true),
        _ => (truncate_to(&full, budget), false),
    };
    let mut file_spans = vec![
        Span::styled("│ ", edge),
        Span::styled(
            "File",
            Style::default()
                .fg(tool_var(t, "light_foreground"))
                .add_modifier(Modifier::BOLD),
        ),
        Span::styled(":", Style::default().fg(tool_var(t, "muted"))),
        Span::styled(" ", edge),
        Span::styled(path, Style::default().fg(tool_var(t, "foreground"))),
    ];
    if star {
        file_spans.push(Span::styled(
            "*",
            Style::default()
                .fg(tool_var(t, "red"))
                .add_modifier(Modifier::BOLD),
        ));
    }
    f.render_widget(
        Paragraph::new(Line::from(file_spans)),
        Rect::new(outer.x, outer.y + 1, outer.width, 1),
    );
    draw_box(
        f,
        outer,
        line,
        Style::default().fg(tool_var(t, "yellow")),
        tools_bottom(w, t),
    );
}

/// Display width of `s` in terminal cells (`unicode-width`: CJK = 2). All
/// chrome measuring goes through here — `chars().count()` undercounts wide
/// characters.
fn disp_w(s: &str) -> usize {
    s.width()
}

/// Fit `s` in `w` cells, appending `…` when it has to be cut.
fn truncate_ellipsis(s: &str, w: usize) -> String {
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

fn truncate_to(s: &str, w: usize) -> String {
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

/// Tool icon column: one Nerd glyph per tool so labels align, except Text,
/// whose two-cell `Tt` icon is literal text.
fn tool_icon(tool: Tool) -> &'static str {
    match tool {
        Tool::Pencil => "\u{F040}",
        Tool::Erase => "\u{F12D}",
        Tool::Box => "\u{F096}",
        Tool::Line => "\u{EF0F}",
        Tool::Color => "\u{EE72}",
        Tool::Fill => "\u{EE3F}",
        Tool::Dropper => "\u{F1FB}",
        Tool::Text => "Tt",
        Tool::Select => "\u{EFA5}",
        Tool::Move => "\u{F047}",
        Tool::Pan => "\u{F256}",
    }
}

/// Hotkey letter to highlight inside the label: the highlighted letter is
/// the picker-focus key. Pan shares `p` with Pencil (focus resolves to
/// Pencil; space still selects Pan).
fn row_hotkey(row: PickerRow) -> Option<char> {
    let (label, key) = match row {
        PickerRow::Tool(Tool::Pan) => ("pan", 'p'),
        PickerRow::Tool(t) => (t.label(), t.shortcut()?),
        PickerRow::Toggle(tg) => (tg.label(), tg.shortcut()?),
        PickerRow::Sep => return None,
    };
    label.chars().find(|c| c.eq_ignore_ascii_case(&key))
}

/// Resolve a live theme variable for chrome, so a theme switch re-tints it.
fn tool_var(t: &theme::Theme, name: &str) -> ratatui::style::Color {
    theme::resolve(PaintColor::Theme(name.to_string()), t)
}

/// Layers title with the reorder arrows: `╭─┐Layers┌───┐↑ ↓┌─╮`. Each arrow's
/// following cell is painted so the wide right half is not a hole. Narrow
/// frames fall back to the plain title.
fn layers_top(w: usize, t: &theme::Theme) -> Line<'static> {
    let total = w + 2;
    if total < 20 {
        return tools_top(w, "Layers", false, t);
    }
    let edge = Style::default().fg(tool_var(t, "yellow"));
    let title_style = Style::default().fg(tool_var(t, "light_foreground"));
    let arrow = Style::default()
        .fg(tool_var(t, "foreground"))
        .bg(tool_var(t, "background"));
    let edge_bg = edge.bg(tool_var(t, "background"));
    let title = "Layers";
    let close_at = total - 7;
    let fill_n = close_at.saturating_sub(3 + title.len() + 1);
    Line::from(vec![
        Span::styled("╭─┐", edge),
        Span::styled(title, title_style),
        Span::styled(format!("┌{}┐", "─".repeat(fill_n)), edge),
        Span::styled("\u{F062}", arrow),
        Span::styled(" ", arrow),
        Span::styled("\u{F063}", arrow),
        Span::styled("┌", edge_bg),
        Span::styled("─╮", edge),
    ])
}

/// Panel top border: `╭─┐Tools┌──…──╮`, exactly `w + 2` cells. A focused
/// picker (`Ctrl-T`) draws the title in accent so the modal state reads at a
/// glance; too-narrow frames fall back to plain truncated text.
fn tools_top(w: usize, title: &str, focused: bool, t: &theme::Theme) -> Line<'static> {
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
fn tools_bottom(w: usize, t: &theme::Theme) -> Line<'static> {
    let edge = Style::default().fg(tool_var(t, "yellow"));
    Line::from(Span::styled(format!("╰{}╯", "─".repeat(w)), edge))
}

/// Modal dialog top border: same geometry as [`tools_top`] but dark edges
/// with a foreground title, so dialogs recede while panels pop.
fn modal_top(w: usize, title: &str, t: &theme::Theme) -> Line<'static> {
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
fn modal_bottom(w: usize, t: &theme::Theme) -> Line<'static> {
    let edge = Style::default().fg(tool_var(t, "dark_foreground"));
    Line::from(Span::styled(format!("╰{}╯", "─".repeat(w)), edge))
}

/// Scrollbar cell for rendered row `row`: the glyph plus whether it is the
/// `▲`/`▼` end or the `┃` thumb (callers ink those `on`, the `│` track `off`).
/// Without overflow geometry the thumb spans the whole track.
fn bar_cell(row: usize, visible: usize, geom: Option<(usize, usize)>) -> (&'static str, bool) {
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
fn paint_bar(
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

fn render_tools(f: &mut Frame, areas: &LayoutAreas, app: &App, t: &theme::Theme) {
    let outer = outer_of(areas.tools);
    let iw = areas.tools.width as usize;
    panel_frame(f, outer, "Tools", app.tools_focused, t);
    let mut lines: Vec<Line> = Vec::new();
    // Clamp only: the event loop follows the active tool once per change
    // (`follow_active_tool`), so a wheel scroll sticks.
    let total = PickerRow::ROWS.len();
    let gh = areas.tools.height as usize;
    let scroll = clamp_scroll(app.tools_scroll, total, gh);
    let bar_here = scrollbar_geom(total, scroll, gh).is_some();
    let cw = if bar_here { iw.saturating_sub(1) } else { iw };
    // Separator rows overpaint the full outer width (`├──…──┤`), so they
    // render after the content paragraph; their inner cells are blanked
    // here to clear the previous frame.
    let mut seps: Vec<u16> = Vec::new();
    for r in 0..gh {
        let Some(row) = PickerRow::ROWS.get(scroll + r).copied() else {
            lines.push(Line::from(""));
            continue;
        };
        let y = areas.tools.y + r as u16;
        if row == PickerRow::Sep {
            lines.push(Line::from(Span::styled(" ".repeat(iw), Style::default())));
            seps.push(y);
            continue;
        }
        let (icon, label, hot, active, indicator) = match row {
            PickerRow::Tool(tool) => (
                tool_icon(tool),
                tool.label(),
                row_hotkey(row),
                tool == app.tool,
                None,
            ),
            PickerRow::Toggle(tg) => (
                tg.icon(),
                tg.label(),
                row_hotkey(row),
                false,
                Some((tg, app.toggle_on(tg))),
            ),
            PickerRow::Sep => unreachable!(),
        };
        // Rows: 4 pre-label cells (`␣<icon>␣␣`, or `␣Tt␣` for the
        // two-cell Text icon) padded full-bleed. Active is
        // an accent block (`background` glyphs, `red` hotkey); inactive
        // is transparent (`foreground` glyphs, `dark_foreground` hotkey).
        let (glyph_fg, hot_fg, row_bg) = if active {
            // Accent role directly (not the `accent` variable: themes
            // without that key would fall back to the foreground).
            (
                tool_var(t, "background"),
                tool_var(t, "red"),
                Some(t.accent),
            )
        } else {
            (
                tool_var(t, "foreground"),
                tool_var(t, "dark_foreground"),
                None,
            )
        };
        let paint = |fg: ratatui::style::Color| {
            let mut s = Style::default().fg(fg);
            if let Some(bg) = row_bg {
                s = s.bg(bg);
            }
            s
        };
        // Accent filler block so the highlight spans the full inner width.
        let filler = match row_bg {
            Some(bg) => Style::default().fg(bg).bg(bg),
            None => Style::default(),
        };
        // Gap after the icon keeps 4 pre-label cells total (the
        // two-cell `Tt` icon takes one).
        let gap_w = 3usize.saturating_sub(disp_w(icon));
        let mut spans = vec![
            Span::styled(" ", filler),
            Span::styled(icon, paint(glyph_fg)),
            Span::styled(" ".repeat(gap_w), filler),
        ];
        // Cell width consumed so far: pad + icon + gaps.
        let mut used = 1 + disp_w(icon) + gap_w;
        match hot {
            Some(h) => {
                let pos = label
                    .chars()
                    .position(|c| c.eq_ignore_ascii_case(&h))
                    .unwrap_or(0);
                let pre: String = label.chars().take(pos).collect();
                let hot_c: String = label.chars().skip(pos).take(1).collect();
                let post: String = label.chars().skip(pos + 1).collect();
                // Capitalize the hotkey like btop (`Pencil`, `Box`, …).
                spans.push(Span::styled(pre.clone(), paint(glyph_fg)));
                spans.push(Span::styled(hot_c.to_uppercase(), paint(hot_fg)));
                spans.push(Span::styled(post.clone(), paint(glyph_fg)));
                used += disp_w(&pre) + disp_w(&hot_c) + disp_w(&post);
            }
            None => {
                // Every current row has an in-label hotkey; render the
                // label plain rather than dropping the row.
                spans.push(Span::styled(label.to_string(), paint(glyph_fg)));
                used += disp_w(label);
            }
        }
        // Option indicator ahead of the bar (or border when no bar);
        // tool rows without one just pad full-bleed. Shape radios read
        // as radio buttons (filled dot on, hollow dot off); Bold/Italic
        // read as square toggle boxes (checked box on, empty box off).
        if let Some((tg, on)) = indicator {
            let mark = match tg {
                Toggle::Bold | Toggle::Italic => {
                    if on {
                        "\u{F046}"
                    } else {
                        "\u{F096}"
                    }
                }
                _ => {
                    if on {
                        "\u{F192}"
                    } else {
                        "\u{F10C}"
                    }
                }
            };
            while used < cw.saturating_sub(2) {
                spans.push(Span::styled(" ", filler));
                used += 1;
            }
            spans.push(Span::styled(mark, paint(glyph_fg)));
            used += disp_w(mark);
        }
        if used < cw {
            spans.push(Span::styled(" ".repeat(cw - used), filler));
        }
        // Bar cell (last column) when the list overflows.
        if bar_here {
            let (cell, style) = if r == 0 {
                ("▲", Style::default().fg(tool_var(t, "light_foreground")))
            } else if r + 1 == gh {
                ("▼", Style::default().fg(tool_var(t, "light_foreground")))
            } else if let Some((tstart, tlen)) = scrollbar_geom(total, scroll, gh) {
                let tr = r - 1;
                if tr >= tstart && tr < tstart + tlen {
                    ("┃", Style::default().fg(tool_var(t, "light_foreground")))
                } else {
                    ("│", Style::default().fg(tool_var(t, "selection")))
                }
            } else {
                ("│", Style::default().fg(tool_var(t, "selection")))
            };
            spans.push(Span::styled(cell, style));
        }
        lines.push(Line::from(spans));
    }
    f.render_widget(Paragraph::new(lines), areas.tools);
    // Group dividers: `├`/`┤` in frame yellow, the run in `selection`.
    let edge = Style::default().fg(tool_var(t, "yellow"));
    let run = Style::default().fg(tool_var(t, "selection"));
    for y in seps {
        f.render_widget(
            Paragraph::new(Line::from(vec![
                Span::styled("├", edge),
                Span::styled("─".repeat(iw), run),
                Span::styled("┤", edge),
            ])),
            Rect::new(outer.x, y, outer.width, 1),
        );
    }
}

fn is_guard(
    doc: &omaframe::model::Document,
    scratch: &omaframe::model::Layer,
    x: i32,
    y: i32,
) -> bool {
    if doc.is_continuation(x, y) {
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

fn render_canvas(f: &mut Frame, areas: &LayoutAreas, app: &App, t: &theme::Theme) {
    let cw = areas.canvas.width as i32;
    let ch = areas.canvas.height as i32;
    if cw <= 0 || ch <= 0 {
        return;
    }
    // Boxed canvas: viewport origin in the left border, cursor cell right.
    let outer = outer_of(areas.canvas);
    let w = areas.canvas.width as usize;
    // Empty cells preview on the same surface as transparent-styled cells.
    let empty_style = theme::cell_style(PaintColor::Ansi(7), None, t, app.preview_dark);
    // Doc -1 guides: the -1 row/column render ┄/┊ in `lighter_background`
    // under content, empty cells only, hidden when off-screen.
    let ruler_style = Style::default().fg(tool_var(t, "lighter_background"));
    let v_rule = -1i64 - app.viewport.0 as i64;
    let h_rule = -1i64 - app.viewport.1 as i64;
    let cursor_style = Style::default()
        .bg(t.highlight)
        .fg(t.bg)
        .add_modifier(Modifier::BOLD);
    let sel = app.history.selection();
    // Handle cells (corners + edge midpoints) render distinct from the body.
    let handles: std::collections::HashSet<(i32, i32)> = sel
        .map(|r| Handle::all(&r).into_iter().map(|(_, p)| p).collect())
        .unwrap_or_default();
    let mut lines: Vec<Line> = Vec::with_capacity(ch as usize);
    for dy in 0..ch {
        let doc_y = app.viewport.1 + dy;
        let mut spans: Vec<Span> = Vec::new();
        for dx in 0..cw {
            let doc_x = app.viewport.0 + dx;
            if is_guard(&app.doc, &app.scratch, doc_x, doc_y) {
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
            let in_sel = sel.is_some_and(|r| r.contains(doc_x, doc_y));
            // Erased markers compose as transparent, so flag them for
            // inversion or the drag rectangle would be invisible until
            // commit. (`get` filters markers out, hence the raw read.)
            let erased_preview = app
                .scratch
                .get_raw(doc_x, doc_y)
                .is_some_and(|c| c.is_transparent());
            let composed = app.doc.compose(&app.scratch, doc_x, doc_y);
            let mut st = match &composed {
                Some(c) => theme::cell_style(c.fg.clone(), c.bg.clone(), t, app.preview_dark),
                None => empty_style,
            };
            // Text-tool attributes (Bold/Italic toggles) ride on the cell.
            if let Some(c) = &composed {
                if c.bold {
                    st = st.add_modifier(Modifier::BOLD);
                }
                if c.italic {
                    st = st.add_modifier(Modifier::ITALIC);
                }
            }
            // Guides show through only where the cell is empty; vertical
            // wins the crossing.
            let glyph = match &composed {
                Some(c) => c.ch.clone(),
                None => {
                    if dx as i64 == v_rule && v_rule >= 0 && v_rule < cw as i64 {
                        st = ruler_style;
                        "┊".to_string()
                    } else if dy as i64 == h_rule && h_rule >= 0 && h_rule < ch as i64 {
                        st = ruler_style;
                        "┄".to_string()
                    } else {
                        " ".to_string()
                    }
                }
            };
            // Right-edge wide char (`dx == cw-1`): a width-2 glyph would
            // clip into the panel border / wrap the row, so ellipsize it
            // to a single-cell `…` (styles preserved).
            let glyph = if dx == cw - 1 && model::is_wide(&glyph) {
                "…".to_string()
            } else {
                glyph
            };
            if on_cursor {
                st = cursor_style;
            }
            if in_sel || erased_preview {
                // Rubber-band selections (select tool, eraser rect) render
                // inverted: swap fg/bg at the terminal level, glyph kept.
                // Handle cells add BOLD + the accent color so the 8 drag
                // points read distinct from the selection body. The cursor
                // cell composes too, so a selection never disappears under
                // the cursor. A live copy flash adds BOLD to the body so
                // a copy reads as a pulse (no status line exists).
                st = st.add_modifier(Modifier::REVERSED);
                if in_sel && handles.contains(&(doc_x, doc_y)) {
                    st = st.fg(t.accent).add_modifier(Modifier::BOLD);
                } else if in_sel && app.copy_flash_live() {
                    st = st.add_modifier(Modifier::BOLD);
                }
            }
            spans.push(Span::styled(glyph, st));
        }
        lines.push(Line::from(spans));
    }
    f.render_widget(Paragraph::new(lines), areas.canvas);
    let size = model::content_bounds(&app.doc).map(|b| (b.w, b.h));
    draw_box(
        f,
        outer,
        canvas_top(
            w,
            app.viewport.0,
            app.viewport.1,
            app.cursor.0,
            app.cursor.1,
            t,
        ),
        Style::default().fg(tool_var(t, "yellow")),
        canvas_bottom(w, size, t),
    );
}

fn render_palette(f: &mut Frame, areas: &LayoutAreas, app: &App, t: &theme::Theme) {
    // One frame around the stacked rows: tabs, dividers, search, grid, and
    // the current-character caption on the Glyphs tab.
    let glyphs = app.palette_tab == GLYPH_TAB;
    let chrome_rows = areas.palette_tabs.height + 1 + 1 + 1 + if glyphs { 2 } else { 0 };
    let outer = frame_around(
        areas.palette_tabs,
        chrome_rows + areas.palette_grid.height + areas.palette_name.height,
    );
    panel_frame(f, outer, "Palette", false, t);
    let w = outer.width.saturating_sub(2) as usize;
    // Tabs: 2×2 grid — Basic | Blocks, Symbols | Glyphs. The active tab is an
    // accent block over its column cell; inactive tabs are one leading space
    // plus the name in foreground.
    let tab_w = (areas.palette_tabs.width / 2).max(1) as usize;
    let mut tab_lines = Vec::new();
    for r in 0..2 {
        let mut spans = Vec::new();
        for c in 0..2 {
            let i = r * 2 + c;
            let Some(name) = PALETTE_TABS.get(i) else {
                spans.push(Span::styled(" ".repeat(tab_w), Style::default()));
                continue;
            };
            let active = i == app.palette_tab;
            let label = format!(" {name}");
            let pad = " ".repeat(tab_w.saturating_sub(disp_w(&label)));
            if active {
                let block = Style::default().bg(t.accent).fg(tool_var(t, "background"));
                spans.push(Span::styled(label, block));
                spans.push(Span::styled(
                    pad,
                    Style::default().fg(t.accent).bg(t.accent),
                ));
            } else {
                spans.push(Span::styled(
                    label + &pad,
                    Style::default().fg(tool_var(t, "foreground")),
                ));
            }
        }
        tab_lines.push(Line::from(spans));
    }
    f.render_widget(Paragraph::new(tab_lines), areas.palette_tabs);
    // Dividers below the tabs, the group row (Glyphs only) and the search
    // row; all three rows are reserved in layout.
    let div_edge = Style::default().fg(tool_var(t, "yellow"));
    let div_run = Style::default().fg(tool_var(t, "selection"));
    let mut div_dys = vec![areas.palette_tabs.height];
    if areas.palette_groups.height > 0 {
        div_dys.push(areas.palette_groups.y - areas.palette_tabs.y + 1);
    }
    div_dys.push(areas.palette_search.y - areas.palette_tabs.y + 1);
    for dy in div_dys {
        let y = areas.palette_tabs.y + dy;
        f.render_widget(
            Paragraph::new(Line::from(vec![
                Span::styled("├", div_edge),
                Span::styled("─".repeat(w), div_run),
                Span::styled("┤", div_edge),
            ])),
            Rect::new(outer.x, y, outer.width, 1),
        );
    }
    // Glyph-category stepper (Glyphs tab only): `◀ {category}` left, `▶`
    // right-aligned. Halves step the category; the row pushes search and the
    // grid down two rows while active.
    if areas.palette_groups.height > 0 {
        let gw = areas.palette_groups.width as usize;
        let name = GLYPH_CATEGORIES
            .get(app.glyph_category)
            .copied()
            .unwrap_or("All");
        // `◀ {name} ▶` — truncate the name so the right arrow always fits.
        let reserved = disp_w("◀") + 1 + 1 + disp_w("▶");
        let shown = truncate_ellipsis(name, gw.saturating_sub(reserved));
        let pad = " ".repeat(gw.saturating_sub(disp_w("◀") + 1 + disp_w(&shown) + disp_w("▶")));
        f.render_widget(
            Paragraph::new(Line::from(vec![
                Span::styled("◀", Style::default().fg(tool_var(t, "light_foreground"))),
                Span::styled(
                    format!(" {shown}"),
                    Style::default().fg(tool_var(t, "dark_foreground")),
                ),
                Span::styled(pad, Style::default().fg(tool_var(t, "dark_foreground"))),
                Span::styled("▶", Style::default().fg(tool_var(t, "light_foreground"))),
            ])),
            areas.palette_groups,
        );
    }
    // Search row: magnifier + `search...` placeholder in selection when
    // empty and unfocused; query + caret when focused, query + counts
    // otherwise.
    {
        let w = areas.palette_search.width as usize;
        let shown = app.palette_visible().len();
        let total = app.palette_total();
        let icon = Style::default().fg(tool_var(t, "accent"));
        let query = Style::default().fg(tool_var(t, "foreground"));
        let secondary = Style::default().fg(tool_var(t, "dark_foreground"));
        let placeholder = Style::default().fg(tool_var(t, "selection"));
        let spans = if app.search_focused {
            vec![
                Span::styled(" ", icon),
                Span::styled(app.palette_search.clone(), query),
                Span::styled("█", icon),
                Span::styled(format!(" {shown}/{total}"), secondary),
            ]
        } else if app.palette_search.is_empty() {
            // The magnifier stays even when the field is empty.
            vec![
                Span::styled(" ", icon),
                Span::styled("search...", placeholder),
                Span::styled(format!(" {total}"), placeholder),
            ]
        } else {
            vec![
                Span::styled(" ", icon),
                Span::styled(app.palette_search.clone(), query),
                Span::styled(format!(" {shown}/{total}"), secondary),
            ]
        };
        // Truncate to the row width by dropping tail spans first (count last).
        let mut line = Line::from(spans);
        let mut width: usize = line.spans.iter().map(|s| disp_w(&s.content)).sum();
        while width > w && line.spans.len() > 1 {
            if let Some(last) = line.spans.pop() {
                width -= disp_w(&last.content);
            }
        }
        f.render_widget(Paragraph::new(line), areas.palette_search);
    }
    // Grid: 1-cell left pad, content slots, then the persistent
    // scrollbar column (room for ends at gh >= 2). The bar always
    // shows: ▲▼ ends, ┃ thumb (proportional on overflow, full-track
    // while everything fits), │ track. Without room the last-slot arrows
    // still page (see `hit_palette_scroll`).
    let items = app.palette_visible();
    let no_match = items.is_empty() && !app.palette_search.is_empty();
    let cols = palette_grid_cols(areas, app.palette_tab);
    let gh = areas.palette_grid.height as usize;
    let gw = areas.palette_grid.width as usize;
    let scroll = palette_scroll_clamped(areas, app);
    let (up, down) = palette_scroll_hint(areas, app);
    let down_row_only = down && !(gh == 1 && up);
    let bar = palette_bar_geom(areas, app);
    // Scrollbar roles, same as the colors/layers panels.
    let bar_on = Style::default().fg(tool_var(t, "light_foreground"));
    let bar_off = Style::default().fg(tool_var(t, "selection"));
    let no_match_style = Style::default().fg(tool_var(t, "dark_foreground"));
    let item_style = Style::default().fg(tool_var(t, "foreground"));
    // Selected char: accent block, like the active tool-rail row.
    let active_style = Style::default()
        .bg(t.accent)
        .fg(tool_var(t, "background"))
        .add_modifier(Modifier::BOLD);
    let mut lines: Vec<Line> = Vec::new();
    for r in 0..gh {
        if no_match && r == 0 {
            lines.push(Line::from(vec![Span::styled(" no match", no_match_style)]));
            continue;
        }
        let mut spans: Vec<Span> = Vec::new();
        spans.push(Span::styled(" ", item_style));
        let mut used = 1usize;
        if gh >= 2 {
            // Persistent bar: content slots, padding, then the bar cell.
            for c in 0..cols {
                let idx = (scroll + r) * cols + c;
                if idx >= items.len() {
                    break;
                }
                let style = if items[idx] == app.ch {
                    active_style
                } else {
                    item_style
                };
                // Each char in a 2-wide cell so clicks map 1:1.
                spans.push(Span::styled(format!("{:<2}", items[idx]), style));
                used += 2;
            }
            while used + 1 < gw {
                spans.push(Span::styled(" ", item_style));
                used += 1;
            }
            let (cell, active) = bar_cell(r, gh, bar);
            if gw > 0 {
                spans.push(Span::styled(cell, if active { bar_on } else { bar_off }));
            }
        } else {
            // No room for a bar: last-slot arrows when hinted.
            let arrow_row = (up && r == 0) || (down_row_only && r == gh - 1);
            for c in 0..cols {
                if arrow_row && c + 1 == cols {
                    spans.push(Span::styled(if up && r == 0 { "▲ " } else { "▼ " }, bar_on));
                    continue;
                }
                let idx = (scroll + r) * cols + c;
                if idx >= items.len() {
                    // Partial last row: pad the empty slot so a
                    // trailing arrow slot still renders (breaking
                    // here would swallow it).
                    spans.push(Span::styled("  ", item_style));
                    continue;
                }
                let style = if items[idx] == app.ch {
                    active_style
                } else {
                    item_style
                };
                // Each char in a 2-wide cell so clicks map 1:1.
                spans.push(Span::styled(format!("{:<2}", items[idx]), style));
            }
        }
        lines.push(Line::from(spans));
    }
    f.render_widget(Paragraph::new(lines), areas.palette_grid);
    if areas.palette_name.height > 0 {
        let nw = areas.palette_name.width as usize;
        let title = crate::app::glyph_title(&app.ch);
        let shown = truncate_ellipsis(&title, nw.saturating_sub(1));
        f.render_widget(
            Paragraph::new(Line::from(Span::styled(
                format!(" {shown}"),
                Style::default().fg(tool_var(t, "foreground")),
            ))),
            areas.palette_name,
        );
    }
}

/// Colors panel: grouped swatch rows from `theme::color_rows` under a scroll
/// window (`app.colors_scroll`). Left-click sets fg, right-click sets bg
/// (`main.rs` maps the clicked row via `color_rows`). Headers are not
/// clickable; radios mark the pots (● fg, ○ bg, ◉ both).
fn render_colors(f: &mut Frame, areas: &LayoutAreas, app: &App, t: &theme::Theme) {
    let outer = outer_of(areas.colors);
    let w = areas.colors.width as usize;
    if outer.height < 3 || w == 0 {
        return;
    }
    panel_frame(f, outer, "Colors", false, t);
    let rows = theme::color_rows(t);
    let groups = theme::color_groups(t);
    let gh = areas.colors.height as usize;
    // Content width reserves the scrollbar column when visible.
    let scroll = colors_scroll_clamped(areas, app);
    let bar_here = scrollbar_geom(rows.len(), scroll, gh).is_some();
    let cw = if bar_here { w.saturating_sub(1) } else { w };
    // Geometry (inner width `w`, scrollbar last column): radio at x1, a
    // 12-cell swatch, spacer, then the bar. Rows pad to `cw` so the bar lands
    // in its column.
    const SWATCH_W: usize = 12;
    // Pad a content line with spaces to `cw` cells.
    fn pad_to(line: &mut Line, used: usize, cw: usize) {
        if used < cw {
            line.spans
                .push(Span::styled(" ".repeat(cw - used), Style::default()));
        }
    }
    let mut lines: Vec<Line> = Vec::new();
    for r in 0..gh {
        let idx = scroll + r;
        let Some(row) = rows.get(idx) else {
            lines.push(Line::from(""));
            continue;
        };
        match row {
            ColorRow::Header(name) => {
                let text = truncate_to(&format!(" ~{name}~"), cw);
                let used = disp_w(&text);
                let mut line = Line::from(vec![Span::styled(
                    text,
                    Style::default().fg(tool_var(t, "dark_foreground")),
                )]);
                pad_to(&mut line, used, cw);
                lines.push(line);
            }
            ColorRow::Transparent => {
                // Same radios as a swatch: ● fg pot empty, ○ bg pot empty,
                // ◉ both. `-empty-` keeps its own column.
                let mark = match (app.fg_empty, app.bg.is_none()) {
                    (true, true) => "◉",
                    (true, false) => "●",
                    (false, true) => "○",
                    (false, false) => " ",
                };
                let text = truncate_to("  -empty-", cw.saturating_sub(1));
                let used = 1 + disp_w(&text);
                let mut line = Line::from(vec![
                    Span::styled(
                        mark.to_string(),
                        Style::default().fg(tool_var(t, "foreground")),
                    ),
                    Span::styled(text, Style::default().fg(tool_var(t, "accent"))),
                ]);
                pad_to(&mut line, used, cw);
                lines.push(line);
            }
            ColorRow::Entry { group, index } => {
                let (glyph, color) = groups
                    .get(*group)
                    .and_then(|g| {
                        g.entries
                            .get(*index)
                            .map(|e| (theme::swatch_glyph(&g.name), e.color.clone()))
                    })
                    .unwrap_or(("▇", PaintColor::Ansi(7)));
                // Pot radios: ○ the bg pot holds this colour, ● the fg
                // pot, ◉ both.
                let is_fg = app.fg == color;
                let is_bg = matches!(&app.bg, Some(c) if c == &color);
                let mark = match (is_fg, is_bg) {
                    (true, true) => "◉",
                    (true, false) => "●",
                    (false, true) => "○",
                    (false, false) => " ",
                };
                let mut line = Line::from(vec![
                    Span::styled(
                        mark.to_string(),
                        Style::default().fg(tool_var(t, "foreground")),
                    ),
                    Span::styled(
                        glyph.repeat(SWATCH_W),
                        Style::default().fg(theme::resolve(color, t)),
                    ),
                ]);
                pad_to(&mut line, 1 + SWATCH_W, cw);
                lines.push(line);
            }
        }
    }
    paint_bar(
        &mut lines,
        gh,
        scrollbar_geom(rows.len(), scroll, gh),
        Style::default().fg(tool_var(t, "light_foreground")),
        Style::default().fg(tool_var(t, "selection")),
    );
    f.render_widget(Paragraph::new(lines), areas.colors);
}

/// Layers panel: `~add_layer~` action row, then one row per layer, topmost
/// first. Eye icons mark visibility; the active row is a full accent block
/// with the red delete x (reversed while armed).
fn render_layers_panel(f: &mut Frame, areas: &LayoutAreas, app: &App, t: &theme::Theme) {
    let outer = outer_of(areas.layer_rows);
    let w = areas.layer_rows.width as usize;
    if outer.height < 3 || w == 0 {
        return;
    }
    draw_box(
        f,
        outer,
        layers_top(w, t),
        Style::default().fg(tool_var(t, "yellow")),
        tools_bottom(w, t),
    );
    let n = app.doc.layers.len();
    // Content width reserves the scrollbar column when visible (same
    // rule as the colors panel: overflow only).
    let total_rows = 1 + n;
    let gh = areas.layer_rows.height as usize;
    let cw = layers_content_w(areas, n);
    let bar_here = cw < w;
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
            lines.push(Line::from(""));
            continue;
        }
        let idx = n - 1 - lr;
        let nl = &app.doc.layers[idx];
        let active = idx == app.doc.active;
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
    if bar_here {
        paint_bar(
            &mut lines,
            gh,
            scrollbar_geom(total_rows, scroll, gh),
            Style::default().fg(tool_var(t, "light_foreground")),
            Style::default().fg(tool_var(t, "selection")),
        );
    }
    f.render_widget(Paragraph::new(lines), areas.layer_rows);
}

/// Widgets panel: stamp-kind rows from [`widget_kinds`], click to arm
/// (Shift keeps it armed for repeats — see [`App::arm_widget`]). The armed
/// row is a full-bleed accent block; the list scrolls under the same
/// overflow-only bar as the layers panel.
fn render_widgets_panel(f: &mut Frame, areas: &LayoutAreas, app: &App, t: &theme::Theme) {
    let outer = outer_of(areas.widget_rows);
    let w = areas.widget_rows.width as usize;
    if outer.height < 3 || w == 0 {
        return;
    }
    panel_frame(f, outer, "Widgets", false, t);
    let kinds = crate::app::widget_kinds();
    let total = kinds.len();
    let gh = areas.widget_rows.height as usize;
    let bar_here = scrollbar_geom(total, app.widgets_scroll, gh).is_some();
    let cw = if bar_here { w.saturating_sub(1) } else { w };
    // Clamp the window so a shrink never strands blank rows on screen.
    let scroll = app.widgets_scroll.min(total.saturating_sub(gh.max(1)));
    let mut lines: Vec<Line> = Vec::new();
    for r in 0..gh {
        let Some(kind) = kinds.get(scroll + r) else {
            lines.push(Line::from(""));
            continue;
        };
        let armed = app.pending_widget.as_deref() == Some(kind.as_str());
        if armed {
            let paint = Style::default().bg(t.accent).fg(tool_var(t, "background"));
            let filler = Style::default().fg(t.accent).bg(t.accent);
            let name = truncate_to(kind, cw.saturating_sub(2));
            let used = 2 + disp_w(&name);
            let mut spans = vec![
                Span::styled("  ".to_string(), filler),
                Span::styled(name, paint),
            ];
            if used < cw {
                spans.push(Span::styled(" ".repeat(cw - used), filler));
            }
            lines.push(Line::from(spans));
            continue;
        }
        let text = truncate_to(&format!("  {kind}"), cw);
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
    }
    if bar_here {
        paint_bar(
            &mut lines,
            gh,
            scrollbar_geom(total, scroll, gh),
            Style::default().fg(tool_var(t, "light_foreground")),
            Style::default().fg(tool_var(t, "selection")),
        );
    }
    f.render_widget(Paragraph::new(lines), areas.widget_rows);
}

/// Map a click in the Widgets panel to a stamp-kind index (scroll
/// window aware). Bar-column clicks miss here (callers consult the bar
/// first, mirroring the other panels).
pub fn hit_widgets(
    areas: &LayoutAreas,
    n_kinds: usize,
    content_w: usize,
    scroll: usize,
    col: u16,
    row: u16,
) -> Option<usize> {
    if !contains(areas.widget_rows, col, row) {
        return None;
    }
    let off = col.saturating_sub(areas.widget_rows.x) as usize;
    if off >= content_w {
        return None;
    }
    let idx = scroll + (row - areas.widget_rows.y) as usize;
    if idx < n_kinds {
        Some(idx)
    } else {
        None
    }
}

/// Content width of the Widgets panel (inner width minus the scrollbar
/// column when visible). Shared by render and hit-testing.
pub fn widgets_content_w(areas: &LayoutAreas, n_kinds: usize, scroll: usize) -> usize {
    let w = areas.widget_rows.width as usize;
    let gh = areas.widget_rows.height as usize;
    if scrollbar_geom(n_kinds, scroll, gh).is_some() {
        w.saturating_sub(1)
    } else {
        w
    }
}

/// Widgets-panel scrollbar clicks: arrows step, track jumps (same
/// [`ColorBarHit`] shape as the layers panel).
pub fn hit_widgets_bar(
    areas: &LayoutAreas,
    n_kinds: usize,
    scroll: usize,
    col: u16,
    row: u16,
) -> Option<ColorBarHit> {
    let gh = areas.widget_rows.height as usize;
    let geom = scrollbar_geom(n_kinds, scroll, gh)?;
    if !contains(areas.widget_rows, col, row) {
        return None;
    }
    if col != areas.widget_rows.x + areas.widget_rows.width - 1 {
        return None;
    }
    let r = (row - areas.widget_rows.y) as usize;
    if r == 0 {
        return Some(ColorBarHit::Up);
    }
    if r + 1 == gh {
        return Some(ColorBarHit::Down);
    }
    let (tstart, tlen) = geom;
    let tr = r - 1;
    if tr >= tstart && tr < tstart + tlen {
        return None;
    }
    Some(ColorBarHit::Jump(tr))
}

/// Top-level render. Never panics on small terminals: below the minimum it
/// shows a one-line guard message instead of the full layout.
pub fn render(f: &mut Frame, app: &App, t: &theme::Theme) {
    let area = f.area();
    // Clear first: panel gaps belong to no widget and must not smear on
    // resize.
    f.render_widget(Clear, area);
    let areas = compute_layout(area, app.doc.layers.len(), app.palette_tab);
    if areas.too_small {
        let msg = format!(
            "terminal too small: need {}x{}, have {}x{} — enlarge to draw",
            MIN_W, MIN_H, area.width, area.height
        );
        f.render_widget(Paragraph::new(msg), area);
        return;
    }
    render_menu(f, &areas, app, t);
    render_tools(f, &areas, app, t);
    render_colors(f, &areas, app, t);
    render_canvas(f, &areas, app, t);
    render_palette(f, &areas, app, t);
    render_widgets_panel(f, &areas, app, t);
    render_layers_panel(f, &areas, app, t);
    // Modal file dialog / unsaved choice on top (nothing when closed
    // or too small). The unsaved modal renders through `render_dialog`
    // even with no file dialog open.
    if app.file_dialog.is_some() || app.unsaved.is_some() {
        render_dialog(f, area, app, t);
    }
    // Keyboard overlays render on top of everything (they own the keyboard
    // while open, see `main.rs`).
    if app.options_open {
        render_options_overlay(f, area, app, t);
    }
    if app.command.is_some() {
        render_command_overlay(f, area, app, t);
    }
    if app.help_open {
        render_help_overlay(f, area, app, t);
    }
}

/// Keyboard cheat-sheet overlay: universal chords plus the active scheme's
/// vocabulary, in one or two columns depending on width.
fn render_help_overlay(f: &mut Frame, area: Rect, app: &App, t: &theme::Theme) {
    let mut entries = crate::keys::cheat_sheet(app.options.key_scheme);
    // Native schemes start a stroke from the keyboard (Space/Enter); the
    // alternate schemes already map Enter to Draw, so only list it here.
    if app.options.key_scheme == crate::keys::KeyScheme::Omaframe {
        entries.push(("Enter", "primary click (start / finish)"));
    }
    let w = 78u16.min(area.width);
    let cols: usize = if w >= 64 { 2 } else { 1 };
    let rows = entries.len().div_ceil(cols).max(1);
    let h = ((rows as u16) + 4).min(area.height);
    let rect = centered_rect(area, w, h);
    clear_modal_rect(f, rect, t);
    let title = format!(
        " Keyboard cheat sheet \u{b7} {} \u{b7} F3/Esc close ",
        app.options.key_scheme.label()
    );
    let block = Block::default()
        .borders(Borders::ALL)
        .title(title)
        .style(Style::default().fg(t.accent).bg(t.bg));
    let inner = block.inner(rect);
    f.render_widget(block, rect);
    let colw = inner.width as usize / cols;
    let keyw = 20usize.min(colw.saturating_sub(3));
    for c in 0..cols {
        let start = c * rows;
        let end = ((c + 1) * rows).min(entries.len());
        if start >= end {
            continue;
        }
        let x = inner.x + (c as u16) * colw as u16;
        let cw = (inner.width as usize).saturating_sub(c * colw).max(1);
        let mut lines: Vec<Line> = Vec::new();
        for (k, v) in &entries[start..end] {
            let text = format!(" {}  {}", fit_to(k, keyw), v);
            lines.push(Line::from(Span::styled(
                fit_to(&text, cw),
                Style::default().fg(t.fg).bg(t.bg),
            )));
        }
        f.render_widget(
            Paragraph::new(lines),
            Rect::new(x, inner.y, cw as u16, inner.height),
        );
    }
}

/// Centered `w`x`h` rect inside `area` (clamped to fit).
fn centered_rect(area: Rect, w: u16, h: u16) -> Rect {
    let w = w.min(area.width);
    let h = h.min(area.height);
    Rect::new(
        area.x + (area.width - w) / 2,
        area.y + (area.height - h) / 2,
        w,
        h,
    )
}

/// Options overlay: the editable rows from [`crate::keys::Options`].
fn render_options_overlay(f: &mut Frame, area: Rect, app: &App, t: &theme::Theme) {
    let rows = app.options.rows();
    let w = 52u16.min(area.width);
    let h = (rows.len() as u16 + 4).min(area.height);
    let rect = centered_rect(area, w, h);
    clear_modal_rect(f, rect, t);
    let block = Block::default()
        .borders(Borders::ALL)
        .title(" Options · ↑↓ move · ←→ change · Esc close ")
        .style(Style::default().fg(t.accent).bg(t.bg));
    let inner = block.inner(rect);
    f.render_widget(block, rect);
    let iw = inner.width as usize;
    let mut lines: Vec<Line> = Vec::new();
    for (i, r) in rows.iter().enumerate() {
        let sel = i == app.options_sel;
        let text = format!(" {}  {}", fit_to(r.label, 26), r.value);
        let style = if sel {
            Style::default().fg(t.bg).bg(t.accent)
        } else {
            Style::default().fg(t.fg).bg(t.bg)
        };
        lines.push(Line::from(Span::styled(fit_to(&text, iw), style)));
    }
    lines.push(Line::from(Span::styled(
        fit_to(&format!(" {}", app.options.key_scheme.blurb()), iw),
        Style::default().fg(t.dim).bg(t.bg),
    )));
    f.render_widget(Paragraph::new(lines), inner);
}

/// Command-palette overlay: filter line plus the matching actions.
fn render_command_overlay(f: &mut Frame, area: Rect, app: &App, t: &theme::Theme) {
    let Some(cp) = app.command.as_ref() else {
        return;
    };
    let filtered = cp.filtered();
    let w = 62u16.min(area.width);
    let h = ((filtered.len().min(12)) as u16 + 4).min(area.height);
    let rect = centered_rect(area, w, h);
    clear_modal_rect(f, rect, t);
    let block = Block::default()
        .borders(Borders::ALL)
        .title(" Command palette · type to filter · Enter run · Esc close ")
        .style(Style::default().fg(t.accent).bg(t.bg));
    let inner = block.inner(rect);
    f.render_widget(block, rect);
    let iw = inner.width as usize;
    let mut lines: Vec<Line> = Vec::new();
    lines.push(Line::from(Span::styled(
        fit_to(&format!("> {}", cp.query), iw),
        Style::default().fg(t.fg).bg(t.bg),
    )));
    lines.push(Line::from(Span::styled(
        " ".repeat(iw),
        Style::default().bg(t.bg),
    )));
    let room = (inner.height as usize).saturating_sub(2);
    let last = filtered.len().saturating_sub(1);
    let start = cp.sel.saturating_sub(room.saturating_sub(1)).min(last);
    for (i, a) in filtered.iter().enumerate().skip(start).take(room) {
        let sel = i == cp.sel;
        let label = format!(" {}", crate::keys::action_label(*a));
        let style = if sel {
            Style::default().fg(t.bg).bg(t.accent)
        } else {
            Style::default().fg(t.fg).bg(t.bg)
        };
        lines.push(Line::from(Span::styled(fit_to(&label, iw), style)));
    }
    f.render_widget(Paragraph::new(lines), inner);
}

// ---------------------------------------------------------------------------
// File dialog render (modal overlay; rects mirror `dialog_layout` exactly)
// ---------------------------------------------------------------------------

/// Pad/truncate `s` to exactly `w` display columns (display-width, not
/// char count, so CJK content lines up with the panel borders).
fn fit_to(s: &str, w: usize) -> String {
    let mut out = truncate_to(s, w);
    let mut used = disp_w(&out);
    while used < w {
        out.push(' ');
        used += 1;
    }
    out
}

/// Size cell for the dialog list: blank for dirs, then lowercase
/// `b`/`kb`/`mb`/`gb`, integer when exact and one decimal otherwise.
fn human_size(size: u64, is_dir: bool) -> String {
    if is_dir {
        return String::new();
    }
    const KB: u64 = 1024;
    const MB: u64 = 1024 * 1024;
    const GB: u64 = 1024 * 1024 * 1024;
    if size < KB {
        format!("{size} b")
    } else if size < MB {
        exact_or_1dp(size, KB, "kb")
    } else if size < GB {
        exact_or_1dp(size, MB, "mb")
    } else {
        exact_or_1dp(size, GB, "gb")
    }
}

/// Integer size when the bytes are an exact multiple of the unit,
/// else one decimal (`14336 → "14kb"`, `1536 → "1.5kb"`).
fn exact_or_1dp(size: u64, unit: u64, suffix: &str) -> String {
    if size.is_multiple_of(unit) {
        format!("{}{suffix}", size / unit)
    } else {
        format!("{:.1}{suffix}", size as f64 / unit as f64)
    }
}

/// Inline message for the dialog's conditional message row: failures first,
/// then the overwrite alarm. `None` = no row.
fn dialog_message(dlg: &FileDialog, armed_name: Option<&str>) -> Option<(String, bool)> {
    if let Some(err) = dlg.error.as_deref() {
        return Some((err.to_string(), true));
    }
    armed_name.map(|name| {
        (
            format!("'{name}' exists — Enter/[Save] again overwrites · Esc cancels"),
            true,
        )
    })
}

/// Center `label` in a `w`-wide box interior (leading floor, e.g.
/// `"Cancel"` in 9 → `" Cancel  "`, `"Save"` → `"  Save   "`).
fn center_label(label: &str, w: usize) -> String {
    let lw = disp_w(label);
    let lead = w.saturating_sub(lw) / 2;
    let mut out = " ".repeat(lead) + label;
    while disp_w(&out) < w {
        out.push(' ');
    }
    truncate_to(&out, w).to_string()
}

/// Opaque modal base: reset every cell under a modal to the theme
/// ink on the theme background and strip all modifiers. Ratatui merges
/// span styles into whatever the cell already holds, so without this a
/// canvas selection's REVERSED (or bold canvas text) bleeds through the
/// modal's fg-only spans.
fn clear_modal_rect(f: &mut Frame, outer: Rect, t: &theme::Theme) {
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

fn render_dialog(f: &mut Frame, area: Rect, app: &App, t: &theme::Theme) {
    // The unsaved-work choice owns the screen while parked: it renders
    // instead of (never under) the file dialog.
    if app.unsaved.is_some() {
        render_unsaved(f, area, app, t);
        return;
    }
    let Some(dlg) = app.file_dialog.as_ref() else {
        return;
    };
    let armed = app.overwrite_armed().is_some();
    let armed_name: Option<String> = app.overwrite_armed().as_ref().and_then(|p| {
        p.file_name()
            .and_then(|n| n.to_str())
            .map(|s| s.to_string())
    });
    let msg = dialog_message(dlg, armed_name.as_deref());
    let Some(l) = dialog_layout(area, msg.is_some()) else {
        return;
    };
    let ox = l.outer.x as usize;
    let oy = l.outer.y as usize;
    let dw = l.outer.width as usize;
    let dh = l.outer.height as usize;
    let nm = dw.saturating_sub(45); // name-column content width (30 at 75)
    let data_h = l.list.height as usize;
    // Column divider x positions (absolute): sidebar divider fixed,
    // size/modified right-anchored (x+20 / x+dw-24 / x+dw-15 at 75).
    let side_div = ox + 20;
    let size_div = ox + dw - 24;
    let mod_div = ox + dw - 15;
    debug_assert_eq!(l.list.y as usize, oy + 5);
    debug_assert_eq!(side_div, l.list.x as usize);
    debug_assert_eq!(l.sidebar.width as usize, DLG_SIDEBAR_W as usize);
    // Opaque base first: canvas selection/bold must not bleed through
    // the fg-only dialog spans (Ratatui merges styles into the cell).
    clear_modal_rect(f, l.outer, t);

    let dark = Style::default().fg(tool_var(t, "dark_foreground"));
    let edge = dark;
    let faint = Style::default().fg(tool_var(t, "muted"));
    let text = Style::default().fg(tool_var(t, "foreground"));
    let light = Style::default().fg(tool_var(t, "light_foreground"));
    let place = Style::default().fg(tool_var(t, "accent"));
    let hl = Style::default()
        .bg(t.accent)
        .fg(t.bg)
        .add_modifier(Modifier::BOLD);
    let alarm = Style::default()
        .fg(tool_var(t, "red"))
        .add_modifier(Modifier::BOLD);
    let row_at = |dy: usize| Rect::new(ox as u16, (oy + dy) as u16, dw as u16, 1);

    // Top border is plain: the confirm button label carries Open vs Save.
    f.render_widget(
        Paragraph::new(Line::from(vec![
            Span::styled("╭", dark),
            Span::styled("─".repeat(dw - 2), dark),
            Span::styled("╮", dark),
        ])),
        row_at(0),
    );
    // Bottom border.
    f.render_widget(
        Paragraph::new(Line::from(vec![
            Span::styled("╰", dark),
            Span::styled("─".repeat(dw - 2), dark),
            Span::styled("╯", dark),
        ])),
        row_at(dh - 1),
    );
    // Full-width dividers with column joints (┬ up top, ┴ above the
    // buttons), dark chrome.
    for (dy, joint) in [(2usize, "┬"), (dh - 5, "┴")] {
        let j = Span::styled(joint, dark);
        // The bottom divider's closing ┤ rides in the lighter middle band;
        // the top one stays dark.
        let end = if dy == 2 { dark } else { edge };
        f.render_widget(
            Paragraph::new(Line::from(vec![
                Span::styled("├", dark),
                Span::styled("─".repeat(side_div - ox - 1), dark),
                j.clone(),
                Span::styled("─".repeat(size_div - side_div - 1), dark),
                j.clone(),
                Span::styled("─".repeat(mod_div - size_div - 1), dark),
                j,
                Span::styled("─".repeat(ox + dw - 1 - mod_div - 1), dark),
                Span::styled("┤", end),
            ])),
            row_at(dy),
        );
    }

    // Path row: `│ {cwd}/{filename or selected} │`, all light-foreground
    // (the `~/` included). Save mode gets a live caret: an accent block
    // behind the char under the cursor, or a trailing block at the end. Long
    // paths truncate from the left so the caret stays visible.
    let cwd = dlg.cwd.display().to_string();
    let budget = dw.saturating_sub(4); // `│ ` + ` │` borders
    let caret_style = Style::default()
        .fg(tool_var(t, "light_foreground"))
        .bg(tool_var(t, "accent"));
    // The field text plus an optional caret position (in chars): the
    // editable path buffer when focused, else the derived Save path, else
    // the read-only Open path (no caret).
    let (field_text, field_cursor): (String, Option<usize>) =
        if let Some((buf, cur)) = dlg.path_edit.as_ref() {
            (buf.clone(), Some(*cur))
        } else if matches!(dlg.purpose, DialogPurpose::Load) {
            let content = match dlg.selected.and_then(|s| dlg.entries.get(s)) {
                Some(e) if e.is_dir => format!("{cwd}/{}/", e.name),
                Some(e) => format!("{cwd}/{}", e.name),
                None => cwd.clone(),
            };
            (content, None)
        } else {
            let at = dlg.filename_cursor.min(dlg.filename.chars().count());
            (
                format!("{cwd}/{}", dlg.filename),
                Some(cwd.chars().count() + 1 + at),
            )
        };
    let ghost = dlg.path_ghost.clone().unwrap_or_default();
    let ghost_style = Style::default().fg(tool_var(t, "selection"));
    // Tab-complete caret: the last typed char sits on light-foreground and
    // the untyped remainder in `selection`.
    let complete_caret = Style::default()
        .fg(tool_var(t, "background"))
        .bg(tool_var(t, "light_foreground"));
    let path_line = if let Some(at) = field_cursor {
        let chars: Vec<char> = field_text.chars().collect();
        let at = at.min(chars.len());
        let completing = !ghost.is_empty();
        // With a ghost, the caret is the char just before the cursor;
        // otherwise it is the char under the cursor, or a trailing block.
        let (head, caret_span, post) = if completing {
            let caret_at = at.saturating_sub(1);
            let head: String = chars[..caret_at].iter().collect();
            let caret_span = chars
                .get(caret_at)
                .map(|c| Span::styled(c.to_string(), complete_caret));
            let post: String = chars[at..].iter().collect();
            (head, caret_span, post)
        } else {
            let head: String = chars[..at].iter().collect();
            let caret_span = Some(match chars.get(at) {
                Some(c) => Span::styled(c.to_string(), caret_style),
                None => Span::styled("█", light),
            });
            let post: String = chars.get(at + 1..).unwrap_or(&[]).iter().collect();
            (head, caret_span, post)
        };
        let caret_w = caret_span.as_ref().map(|s| disp_w(&s.content)).unwrap_or(0);
        let ghost_w = disp_w(&ghost);
        let post_w = disp_w(&post);
        let tail_w = caret_w + ghost_w + post_w;
        let head_budget = budget.saturating_sub(tail_w);
        let mut head = head;
        let mut head_w = disp_w(&head);
        while head_w > head_budget {
            match head.chars().next() {
                Some(c) => {
                    head_w -= disp_w(&c.to_string());
                    head = head[c.len_utf8()..].to_string();
                }
                None => break,
            }
        }
        let mut spans = vec![Span::styled("│ ", dark), Span::styled(head, light)];
        if let Some(caret_span) = caret_span {
            spans.push(caret_span);
        }
        if ghost_w > 0 {
            spans.push(Span::styled(ghost.clone(), ghost_style));
        }
        spans.push(Span::styled(post, light));
        // Pad to the full inner width: short rows would leave unpainted
        // cells (background bleed), long heads were already trimmed left.
        let used = head_w + tail_w;
        spans.push(Span::styled(" ".repeat(budget.saturating_sub(used)), light));
        spans.push(Span::styled(" │", dark));
        Line::from(spans)
    } else {
        Line::from(vec![
            Span::styled("│ ", dark),
            Span::styled(fit_to(&field_text, budget), light),
            Span::styled(" │", dark),
        ])
    };
    f.render_widget(Paragraph::new(path_line), l.path_row);

    // Column header: `│   Places │  Name ▼ │  Size ▼ │  Modified ▼ │`, muted
    // titles with lighter column joints. The middle band (header, rule, data)
    // carries lighter outer borders: dialogs recede, panels pop.
    f.render_widget(
        Paragraph::new(Line::from(vec![
            Span::styled("│", edge),
            Span::styled(fit_to(" Places", DLG_SIDEBAR_W as usize), faint),
            Span::styled("│", edge),
            Span::styled(fit_to("   Name", nm.saturating_sub(2)) + "▼ ", faint),
            Span::styled("│", edge),
            Span::styled(fit_to(" Size", DLG_SIZE_W as usize - 1) + "▼ ", faint),
            Span::styled("│", edge),
            Span::styled(fit_to(" Modified", DLG_MOD_W as usize - 1) + "▼ ", faint),
            Span::styled(" ", faint),
            Span::styled("│", edge),
        ])),
        row_at(3),
    );

    // Rule row: the first sidebar place plus a header underline (`├─┼─┼─┤`).
    let (folder_glyph, _) = fs_glyphs();
    let side0 = match dlg.sidebar.first() {
        Some((label, icon, _)) => fit_to(&format!(" {icon}  {label}"), DLG_SIDEBAR_W as usize),
        None => fit_to("", DLG_SIDEBAR_W as usize),
    };
    f.render_widget(
        Paragraph::new(Line::from(vec![
            Span::styled("│", edge),
            Span::styled(side0, place),
            Span::styled("├", edge),
            Span::styled("─".repeat(nm), edge),
            Span::styled("┼", edge),
            Span::styled("─".repeat(DLG_SIZE_W as usize + 1), edge),
            Span::styled("┼", edge),
            Span::styled("─".repeat(DLG_MOD_W as usize + 2), edge),
            Span::styled("┤", edge),
        ])),
        row_at(4),
    );

    // Data rows: accent sidebar places, then the entry grid: name (files
    // bare, dirs with a folder glyph), right-aligned size, `YYYY-MM-DD`
    // date. The scroll window follows the selection via `dialog_list_start`.
    // The bar owns the trailing gap column before the border on every row.
    let list_start = dialog_list_start(dlg, l.list.height);
    let list_total = dlg.entries.len();
    let bar_geom = scrollbar_geom(list_total, list_start, data_h);
    for i in 0..data_h {
        let y = l.list.y + i as u16;
        let side_text = match dlg.sidebar.get(1 + i) {
            Some((label, icon, _)) => fit_to(&format!(" {icon}  {label}"), DLG_SIDEBAR_W as usize),
            None => fit_to("", DLG_SIDEBAR_W as usize),
        };
        let list_idx = list_start + i;
        let (name_text, size_text, mod_text, selected) = match dlg.entries.get(list_idx) {
            Some(e) => {
                // Dirs: `glyph  name`; files: three leading spaces so names
                // line up under the dir names.
                let name = if e.is_dir {
                    format!(
                        "{folder_glyph}  {}",
                        truncate_to(&e.name, nm.saturating_sub(3))
                    )
                } else {
                    format!("   {}", truncate_to(&e.name, nm.saturating_sub(3)))
                };
                (
                    fit_to(&name, nm),
                    format!(
                        "{:>width$}",
                        human_size(e.size, e.is_dir),
                        width = DLG_SIZE_W as usize
                    ),
                    fit_to(&format!(" {}", e.modified), DLG_MOD_W as usize),
                    dlg.selected == Some(list_idx),
                )
            }
            None => (
                fit_to("", nm),
                " ".repeat(DLG_SIZE_W as usize),
                fit_to("", DLG_MOD_W as usize),
                false,
            ),
        };
        let row_style = if selected { hl } else { text };
        let mut spans = vec![
            Span::styled("│", edge),
            Span::styled(side_text, place),
            Span::styled("│", edge),
            Span::styled(name_text, row_style),
            Span::styled("│", edge),
            Span::styled(size_text, row_style),
            Span::styled(" ", row_style),
            Span::styled("│", edge),
            Span::styled(mod_text, row_style),
            Span::styled(" ", row_style),
        ];
        // Bar column: ends/thumb in the foreground ink, track in accent.
        let (cell, active) = bar_cell(i, data_h, bar_geom);
        spans.push(Span::styled(cell, if active { text } else { place }));
        spans.push(Span::styled("│", edge));
        f.render_widget(
            Paragraph::new(Line::from(spans)),
            Rect::new(ox as u16, y, dw as u16, 1),
        );
    }

    // Conditional message row (failures + overwrite alarm, red): it
    // borrows the last list row, so the clean dialog is one row taller.
    if let Some((message, _)) = msg {
        let line = Line::from(vec![
            Span::styled("│", edge),
            Span::styled(" ", alarm),
            Span::styled(fit_to(&message, dw.saturating_sub(4)), alarm),
            Span::styled(" ", alarm),
            Span::styled("│", edge),
        ]);
        f.render_widget(Paragraph::new(line), l.msg_row);
    }

    // Bottom button boxes: Cancel left, +Folder in the 3-gap left of
    // confirm, Open/Save right. The confirm box is accent while valid,
    // dark while there is nothing to confirm, red while the overwrite
    // guard is armed. Labels are centered (` Cancel  `, ` +Folder `,
    // `  Save   ` / `  Open   `).
    {
        let save_label = if matches!(dlg.purpose, DialogPurpose::Load) {
            "Open"
        } else {
            "Save"
        };
        let confirm_on = dlg.confirm_path().is_some();
        let (save_frame, save_text) = if armed {
            (
                Style::default().fg(tool_var(t, "red")),
                Style::default()
                    .fg(tool_var(t, "red"))
                    .add_modifier(Modifier::BOLD),
            )
        } else if confirm_on {
            (Style::default().fg(tool_var(t, "accent")), text)
        } else {
            (dark, Style::default().fg(tool_var(t, "dark_foreground")))
        };
        let quiet = Style::default().fg(tool_var(t, "light_foreground"));
        let buttons: [(Rect, &str, Style, Style); 3] = [
            (l.cancel, "Cancel", dark, quiet),
            (l.folder, "+Folder", dark, quiet),
            (l.save, save_label, save_frame, save_text),
        ];
        for dy in 0..3u16 {
            let mut spans: Vec<Span> = vec![Span::styled("│", dark)];
            let mut cx = ox + 1; // next unwritten interior cell
            for (rect, label, frame, txt_style) in &buttons {
                let bx = rect.x as usize;
                if bx > cx {
                    spans.push(Span::styled(" ".repeat(bx - cx), dark));
                    cx = bx;
                }
                let w = rect.width as usize; // 11
                let inner = w - 2; // 9
                if dy == 1 {
                    spans.push(Span::styled("│", *frame));
                    spans.push(Span::styled(center_label(label, inner), *txt_style));
                    spans.push(Span::styled("│", *frame));
                } else {
                    let (left, right) = if dy == 0 {
                        ("╭", "╮")
                    } else {
                        ("╰", "╯")
                    };
                    spans.push(Span::styled(left, *frame));
                    spans.push(Span::styled("─".repeat(inner), *frame));
                    spans.push(Span::styled(right, *frame));
                }
                cx += w;
            }
            let tail = ox + dw - 1 - cx;
            if tail > 0 {
                spans.push(Span::styled(" ".repeat(tail), dark));
            }
            spans.push(Span::styled("│", dark));
            f.render_widget(
                Paragraph::new(Line::from(spans)),
                Rect::new(ox as u16, l.cancel.y + dy, dw as u16, 1),
            );
        }
    }
}

/// Unsaved-work choice modal: the parked Load / New / Quit intent behind one
/// message line plus Save / Discard / Cancel rounded button boxes (`S` / `D` /
/// `C` keys, Enter = Save, Esc = Cancel).
fn render_unsaved(f: &mut Frame, area: Rect, app: &App, t: &theme::Theme) {
    if app.unsaved.is_none() {
        return;
    }
    let Some(u) = unsaved_layout(area) else {
        return;
    };
    let w = u.outer.width as usize;
    let edge = Style::default().fg(tool_var(t, "dark_foreground"));
    let text = Style::default().fg(tool_var(t, "foreground"));

    let iw = w.saturating_sub(2);
    // Opaque base: same bleed-through guard as the file dialog.
    clear_modal_rect(f, u.outer, t);
    modal_frame(f, u.outer, "Unsaved Changes", t);

    // Blank, message, blank. Content spans the full inner width: short rows
    // would leave unpainted cells that read as seams.
    for (dy, content) in [
        (1u16, String::new()),
        (2u16, "  This file has unsaved changes.".to_string()),
        (3u16, String::new()),
    ] {
        f.render_widget(
            Paragraph::new(Line::from(vec![
                Span::styled("│", edge),
                Span::styled(fit_to(&content, iw), text),
                Span::styled("│", edge),
            ])),
            Rect::new(u.outer.x, u.outer.y + dy, u.outer.width, 1),
        );
    }

    // Button boxes share full-width rows (one Paragraph per row, never
    // narrower than the modal: narrow rects clip Ratatui lines and shear the
    // boxes). 2-space margins, 11-wide boxes, 1-space gaps. Cancel renders
    // bright (foreground frame) while Save/Discard recede (dark frame).
    let dark = Style::default().fg(tool_var(t, "dark_foreground"));
    let bright = Style::default().fg(tool_var(t, "foreground"));
    let labels = ["Save", "Discard", "Cancel"];
    let edges = [dark, dark, bright];
    // One span per visual run so box separators keep edge styling
    // (a single text-styled string would light the │ separators).
    let mut top_spans = vec![Span::styled("│", dark), Span::styled("  ", text)];
    let mut mid_spans = vec![Span::styled("│", dark), Span::styled("  ", text)];
    let mut bot_spans = vec![Span::styled("│", dark), Span::styled("  ", text)];
    for (i, name) in labels.iter().enumerate() {
        let edge = edges[i];
        let inner = format!(" {name}");
        let pad = " ".repeat(9usize.saturating_sub(disp_w(inner.as_str())));
        let inner = inner + &pad;
        top_spans.push(Span::styled(format!("╭{}╮", "─".repeat(9)), edge));
        mid_spans.push(Span::styled("│", edge));
        mid_spans.push(Span::styled(inner, text));
        mid_spans.push(Span::styled("│", edge));
        bot_spans.push(Span::styled(format!("╰{}╯", "─".repeat(9)), edge));
        if i < 2 {
            top_spans.push(Span::styled(" ", text));
            mid_spans.push(Span::styled(" ", text));
            bot_spans.push(Span::styled(" ", text));
        }
    }
    for span in [Span::styled("  ", text), Span::styled("│", dark)] {
        top_spans.push(span.clone());
        mid_spans.push(span.clone());
        bot_spans.push(span);
    }
    // Width sentinels (41 cells each — geometry bugs clip in Ratatui).
    debug_assert_eq!(
        top_spans.iter().map(|s| disp_w(&s.content)).sum::<usize>(),
        41
    );
    debug_assert_eq!(
        mid_spans.iter().map(|s| disp_w(&s.content)).sum::<usize>(),
        41
    );
    debug_assert_eq!(
        bot_spans.iter().map(|s| disp_w(&s.content)).sum::<usize>(),
        41
    );
    for (dy, spans) in [(4u16, top_spans), (5u16, mid_spans), (6u16, bot_spans)] {
        f.render_widget(
            Paragraph::new(Line::from(spans)),
            Rect::new(u.outer.x, u.outer.y + dy, u.outer.width, 1),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::{DialogMode, DialogPurpose, DirEntry};
    use omaframe::model::{Cell, Document};
    use ratatui::{backend::TestBackend, Terminal};
    use std::path::PathBuf;

    fn harness() -> (App, theme::Theme) {
        let mut doc = Document::new("t", 80, 24);
        doc.active_layer_mut()
            .set(2, 1, Cell::new("x", PaintColor::Ansi(7), None));
        (App::new(doc, None), theme::defaults())
    }

    fn render_to_buf(app: &mut App, t: &theme::Theme) -> ratatui::buffer::Buffer {
        render_to_buf_sized(app, t, 80, 24)
    }

    fn render_to_buf_sized(
        app: &mut App,
        t: &theme::Theme,
        w: u16,
        h: u16,
    ) -> ratatui::buffer::Buffer {
        let backend = TestBackend::new(w, h);
        let mut term = Terminal::new(backend).unwrap();
        term.draw(|f| render(f, app, t)).unwrap();
        term.backend().buffer().clone()
    }

    fn screen_text(buf: &ratatui::buffer::Buffer) -> String {
        let (w, h) = (buf.area.width, buf.area.height);
        (0..h)
            .map(|y| {
                (0..w)
                    .map(|x| buf[(x, y)].symbol().to_string())
                    .collect::<String>()
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    fn fake_dialog(purpose: DialogPurpose) -> FileDialog {
        FileDialog {
            mode: match purpose {
                DialogPurpose::Load => DialogMode::Open,
                _ => DialogMode::Save,
            },
            purpose,
            cwd: PathBuf::from("/tmp/oma"),
            entries: vec![
                DirEntry {
                    name: "docs".to_string(),
                    is_dir: true,
                    size: 0,
                    modified: "2026-11-11".to_string(),
                },
                DirEntry {
                    name: "a.oframe".to_string(),
                    is_dir: false,
                    size: 2048,
                    modified: "2026-09-02".to_string(),
                },
            ],
            selected: Some(1),
            filename: "new.oframe".to_string(),
            filename_cursor: 10,
            sidebar: vec![
                (
                    "Home".to_string(),
                    "D".to_string(),
                    PathBuf::from("/home/u"),
                ),
                ("Root".to_string(), "D".to_string(), PathBuf::from("/")),
            ],
            error: None,
            path_edit: None,
            path_ghost: None,
            last_path_match: None,
        }
    }

    fn many_entry_dialog(n: usize, selected: Option<usize>) -> FileDialog {
        FileDialog {
            mode: DialogMode::Open,
            purpose: DialogPurpose::Load,
            cwd: PathBuf::from("/tmp/oma"),
            entries: (0..n)
                .map(|i| DirEntry {
                    name: format!("file{i:02}.oframe"),
                    is_dir: false,
                    size: 100,
                    modified: "2026-01-01".to_string(),
                })
                .collect(),
            selected,
            filename: String::new(),
            filename_cursor: 0,
            sidebar: vec![("Root".to_string(), "D".to_string(), PathBuf::from("/"))],
            error: None,
            path_edit: None,
            path_ghost: None,
            last_path_match: None,
        }
    }

    #[test]
    fn layout_at_two_terminal_sizes() {
        let a = compute_layout(Rect::new(0, 0, 80, 24), 3, 3);
        assert!(!a.too_small);
        // Left column: tools capped to keep colors usable.
        assert_eq!(a.tools.height, 17);
        assert_eq!(a.colors.y, a.tools.y + 17 + 2);
        assert_eq!(a.colors.height, 3);
        let tall = compute_layout(Rect::new(0, 0, 80, 30), 3, 3);
        assert_eq!(tall.tools.height, 20);
        assert!(tall.colors.height >= 3);
        // Glyphs tab: stepper row + caption push search and grid down.
        assert_eq!(a.palette_tabs.height, 2);
        assert_eq!(a.palette_groups.height, 1);
        assert_eq!(a.palette_search.y, a.palette_groups.y + 2);
        assert_eq!(a.palette_grid.y, a.palette_search.y + 2);
        assert_eq!(a.palette_name.height, 1);
        // Many layers never overlap the palette chrome.
        let many = compute_layout(Rect::new(0, 0, 80, 24), 50, 3);
        assert!(
            outer_of(many.layer_rows).y >= many.palette_tabs.y + many.palette_tabs.height,
            "layers overlap tabs: {many:?}"
        );
        assert!(many.palette_grid.height >= 1);
    }

    #[test]
    fn narrow_layout_clips_menu_and_still_renders() {
        let a = compute_layout(Rect::new(0, 0, 60, 24), 3, 3);
        assert!(!a.too_small);
        let end = a.menu_top.x + a.menu_top.width;
        for r in [a.menu_new, a.menu_save, a.menu_saveas, a.menu_load] {
            assert!(r.x >= a.menu_top.x, "menu rect left of menu_top: {r:?}");
            assert!(r.x + r.width <= end, "menu rect overflows: {r:?}");
        }
        assert!(a.menu_top.width < 29, "test needs a narrow menu");
        assert_eq!(a.menu_load.width, 0, "Load clips away");
        assert_eq!(
            hit_menu(&a, a.menu_new.x, a.menu_new.y),
            Some(MenuAction::New)
        );
        let (mut app, t) = harness();
        let _ = render_to_buf_sized(&mut app, &t, 60, 24);
        // Wide bar: every label rect hit-maps back to its action.
        let wide = compute_layout(Rect::new(0, 0, 80, 24), 3, 3);
        assert_eq!(wide.menu_quit.width, 4);
        let at = |r: Rect| hit_menu(&wide, r.x + 1, r.y);
        assert_eq!(at(wide.menu_new), Some(MenuAction::New));
        assert_eq!(at(wide.menu_save), Some(MenuAction::Save));
        assert_eq!(at(wide.menu_saveas), Some(MenuAction::SaveAs));
        assert_eq!(at(wide.menu_load), Some(MenuAction::Load));
        assert_eq!(at(wide.menu_quit), Some(MenuAction::Quit));
        assert_eq!(hit_menu(&wide, 0, 0), None);
    }

    #[test]
    fn picker_rows_hit_tools_toggles_and_skip_dividers() {
        use crate::app::Toggle;
        let a = compute_layout(Rect::new(0, 0, 80, 30), 3, 3);
        let at = |i: u16| hit_tool(&a, 0, a.tools.x + 1, a.tools.y + i);
        // pencil, erase, sep, box, line, sharp, round, hollow, sep, color,
        // fill, dropper, sep, text, bold, italic, sep, select, move, pan.
        assert_eq!(at(0), Some(PickerRow::Tool(Tool::Pencil)));
        assert_eq!(at(1), Some(PickerRow::Tool(Tool::Erase)));
        assert_eq!(at(2), None, "divider is not clickable");
        assert_eq!(at(3), Some(PickerRow::Tool(Tool::Box)));
        assert_eq!(at(5), Some(PickerRow::Toggle(Toggle::Sharp)));
        assert_eq!(at(8), None);
        assert_eq!(at(11), Some(PickerRow::Tool(Tool::Dropper)));
        assert_eq!(at(14), Some(PickerRow::Toggle(Toggle::Bold)));
        assert_eq!(at(15), Some(PickerRow::Toggle(Toggle::Italic)));
        assert_eq!(at(19), Some(PickerRow::Tool(Tool::Pan)));
        assert_eq!(at(20), None, "past the last row");
        assert_eq!(hit_tool(&a, 0, 60, 20), None, "outside the rail");
    }

    #[test]
    fn palette_tabs_hit_and_render() {
        let (mut app, t) = harness();
        app.set_palette_tab(2); // Symbols: row 1, left half.
        let buf = render_to_buf(&mut app, &t);
        let areas = compute_layout(Rect::new(0, 0, 80, 24), 3, 2);
        let row_text = |y: u16| -> String {
            (0..areas.palette_tabs.width)
                .map(|x| buf[(areas.palette_tabs.x + x, y)].symbol().to_string())
                .collect()
        };
        assert!(row_text(areas.palette_tabs.y).starts_with(" Basic"));
        assert!(row_text(areas.palette_tabs.y + 1).contains("Glyphs"));
        let active = &buf[(areas.palette_tabs.x, areas.palette_tabs.y + 1)];
        assert_eq!(active.bg, t.accent, "active tab block");
        // Hit mapping matches the halves; past the rows misses.
        let hit = |c: u16, r: u16| hit_palette_tab(&areas, c, r);
        let (tx, ty) = (areas.palette_tabs.x, areas.palette_tabs.y);
        let mid = tx + areas.palette_tabs.width / 2;
        assert_eq!(hit(tx + 1, ty), Some(0));
        assert_eq!(hit(mid + 1, ty), Some(1));
        assert_eq!(hit(tx + 1, ty + 1), Some(2));
        assert_eq!(hit(mid + 1, ty + 1), Some(3));
        assert_eq!(hit(tx + 1, ty + 2), None);
        // Search row: placeholder and magnifier; the whole row focuses search.
        assert!(hit_search_field(
            &areas,
            areas.palette_search.x,
            areas.palette_search.y
        ));
        let stext: String = (0..areas.palette_search.width)
            .map(|x| {
                buf[(areas.palette_search.x + x, areas.palette_search.y)]
                    .symbol()
                    .to_string()
            })
            .collect();
        assert!(stext.contains("search..."), "placeholder: {stext:?}");
    }

    #[test]
    fn palette_bar_maps_render_to_hits() {
        let (mut app, t) = harness();
        app.set_palette_tab(3); // Glyphs overflows every grid height.
        let areas = compute_layout(Rect::new(0, 0, 80, 40), 3, 3);
        let gh = areas.palette_grid.height as usize;
        assert!(gh >= 3, "tall grid fits a bar");
        let cols = palette_grid_cols(&areas, 3);
        let len = app.palette_visible().len();
        assert!(palette_bar_geom(&areas, &app).is_some(), "bar on overflow");
        let bar_x = areas.palette_grid.x + areas.palette_grid.width - 1;
        let first_y = areas.palette_grid.y;
        let last_y = first_y + areas.palette_grid.height - 1;
        let buf = render_to_buf_sized(&mut app, &t, 80, 40);
        assert_eq!(buf[(bar_x, first_y)].symbol(), "▲");
        assert_eq!(buf[(bar_x, last_y)].symbol(), "▼");
        assert_eq!(buf[(bar_x, first_y + 1)].symbol(), "┃", "thumb at top");
        // Ends step, the thumb is inert, the track steps toward the click.
        assert_eq!(hit_palette_scroll(&areas, &app, bar_x, first_y), Some(-1));
        assert_eq!(hit_palette_scroll(&areas, &app, bar_x, last_y), Some(1));
        assert_eq!(hit_palette_scroll(&areas, &app, bar_x, first_y + 1), None);
        assert_eq!(hit_palette_scroll(&areas, &app, bar_x, last_y - 1), Some(1));
        // Every content cell maps back to its item, past the left pad; the
        // bar column never picks.
        assert_eq!(hit_palette_grid(&areas, &app, bar_x, first_y + 1), None);
        for r in 0..gh {
            for c in 0..cols {
                let idx = (app.palette_scroll + r) * cols + c;
                if idx >= len {
                    break;
                }
                for dx in [0, 1] {
                    assert_eq!(
                        hit_palette_grid(
                            &areas,
                            &app,
                            areas.palette_grid.x + 1 + (c * 2) as u16 + dx,
                            areas.palette_grid.y + r as u16
                        ),
                        Some(idx),
                        "cell ({c},{r}) picks item {idx}"
                    );
                }
            }
        }
        // Scrolled to the bottom the thumb pins to the track end.
        app.scroll_palette(1_000_000, cols, gh);
        let max = len.div_ceil(cols).saturating_sub(gh);
        assert_eq!(app.palette_scroll, max, "scroll clamps");
        let buf = render_to_buf_sized(&mut app, &t, 80, 40);
        assert_eq!(buf[(bar_x, last_y - 1)].symbol(), "┃", "thumb pinned");
        assert_eq!(buf[(bar_x, first_y + 1)].symbol(), "│", "track above");
        assert_eq!(
            hit_palette_scroll(&areas, &app, bar_x, first_y + 1),
            Some(-1)
        );
    }

    #[test]
    fn palette_search_filters_and_empty_grid() {
        let (mut app, _) = harness();
        app.set_palette_tab(2);
        app.palette_search = "⇒".to_string();
        app.palette_scroll = 0;
        assert!(app.palette_visible().contains(&"⇒".to_string()));
        app.palette_search = "zzz-no-such-glyph".to_string();
        app.palette_scroll = 0;
        assert!(app.palette_visible().is_empty());
        let areas = compute_layout(Rect::new(0, 0, 80, 24), 3, 3);
        assert_eq!(
            hit_palette_grid(&areas, &app, areas.palette_grid.x + 1, areas.palette_grid.y),
            None
        );
        assert_eq!(
            hit_palette_scroll(&areas, &app, areas.palette_grid.x, areas.palette_grid.y),
            None
        );
        let buf = render_to_buf(&mut app, &theme::defaults());
        assert!(screen_text(&buf).contains("no match"));
    }

    #[test]
    fn layers_panel_maps_add_then_topmost_first() {
        let (mut app, t) = harness();
        let n = app.doc.layers.len();
        let active = app.doc.active;
        let a = compute_layout(Rect::new(0, 0, 80, 24), n, 3);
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

    #[test]
    fn widgets_panel_arms_and_scrolls() {
        use crate::app::widget_kinds;
        let (mut app, t) = harness();
        let kinds = widget_kinds();
        let buf = render_to_buf(&mut app, &t);
        let areas = compute_layout(Rect::new(0, 0, 80, 24), 3, 3);
        let screen = screen_text(&buf);
        assert!(screen.contains("╭─┐Widgets┌"), "frame:\n{screen}");
        assert!(screen.contains("button"), "kinds render:\n{screen}");
        let n = kinds.len();
        let cw = widgets_content_w(&areas, n, 0);
        let y0 = areas.widget_rows.y;
        assert_eq!(
            hit_widgets(&areas, n, cw, 0, areas.widget_rows.x + 2, y0),
            Some(0)
        );
        assert_eq!(
            hit_widgets(&areas, n, cw, 0, areas.widget_rows.x + cw as u16 - 1, y0),
            Some(0),
            "trailing spacer still hits its row"
        );
        // Armed row renders an accent block.
        app.arm_widget("button");
        let buf = render_to_buf(&mut app, &t);
        assert_eq!(buf[(areas.widget_rows.x, y0)].bg, t.accent);
        // Wheel math clamps like the layers list.
        app.scroll_widgets(9999, n, areas.widget_rows.height as usize);
        let max = n.saturating_sub((areas.widget_rows.height as usize).max(1));
        assert_eq!(app.widgets_scroll, max);
        app.scroll_widgets(-9999, n, areas.widget_rows.height as usize);
        assert_eq!(app.widgets_scroll, 0);
    }

    #[test]
    fn colors_rows_render_markers_and_hit() {
        let t = theme::defaults();
        let rows = theme::color_rows(&t);
        let colors = rows
            .iter()
            .position(|r| matches!(r, ColorRow::Header(n) if n == "Colors"))
            .expect("Colors header present");
        let (mut app, t) = (App::new(Document::new("t", 80, 24), None), t);
        app.colors_scroll = colors;
        let screen = screen_text(&render_to_buf(&mut app, &t));
        assert!(screen.contains("~Colors~"), "header:\n{screen}");
        // Transparent row: `○` while the bg pot is empty.
        let transp = rows
            .iter()
            .position(|r| matches!(r, ColorRow::Transparent))
            .expect("transparent row present");
        app.colors_scroll = transp;
        let areas = compute_layout(Rect::new(0, 0, 80, 24), 3, 3);
        app.bg = None;
        let buf = render_to_buf(&mut app, &t);
        assert_eq!(buf[(areas.colors.x, areas.colors.y)].symbol(), "○");
        // Entry row: hit maps, `●` marks the fg pot, swatch is 12 blocks.
        let (entry_idx, entry_color) = rows
            .iter()
            .enumerate()
            .find_map(|(i, r)| match r {
                ColorRow::Entry { group, index } => theme::color_groups(&t)
                    .get(*group)
                    .and_then(|g| g.entries.get(*index))
                    .map(|e| (i, e.color.clone())),
                _ => None,
            })
            .expect("at least one entry row");
        app.fg = entry_color.clone();
        app.bg = None;
        app.colors_scroll = entry_idx;
        assert_eq!(
            hit_colors(&areas, &app, areas.colors.x, areas.colors.y),
            Some(entry_idx)
        );
        let buf = render_to_buf(&mut app, &t);
        assert_eq!(buf[(areas.colors.x, areas.colors.y)].symbol(), "●");
        let row_text: String = (0..areas.colors.width)
            .map(|x| {
                buf[(areas.colors.x + x, areas.colors.y)]
                    .symbol()
                    .to_string()
            })
            .collect();
        assert!(row_text.contains("████████████"), "12-swatch: {row_text:?}");
        // Both pots → `◉`.
        app.bg = Some(entry_color);
        let buf = render_to_buf(&mut app, &t);
        assert_eq!(buf[(areas.colors.x, areas.colors.y)].symbol(), "◉");
    }

    #[test]
    fn scrollbar_geometry_and_drag_math() {
        // Fits, or no room for arrows + track: no bar.
        assert_eq!(scrollbar_geom(5, 0, 9), None);
        assert_eq!(scrollbar_geom(40, 0, 2), None);
        // 40 rows in 9: track 7, thumb 1, pinned at both ends.
        assert_eq!(scrollbar_geom(40, 0, 9), Some((0, 1)));
        assert_eq!(scrollbar_geom(40, 31, 9), Some((6, 1)));
        assert_eq!(scrollbar_geom(40, 15, 9), Some((2, 1)));
        assert_eq!(colors_bar_target(40, 9, 0), 0);
        assert_eq!(colors_bar_target(40, 9, 6), 31);
        // Thumb grabs hold their offset; arrows, track and other columns miss.
        let rect = Rect::new(10, 5, 4, 9);
        assert_eq!(bar_thumb_grab(rect, 40, 0, 13, 5), None, "arrow");
        assert_eq!(bar_thumb_grab(rect, 40, 0, 12, 6), None, "off the bar");
        assert_eq!(bar_thumb_grab(rect, 40, 0, 13, 6), Some(0));
        assert_eq!(bar_thumb_grab(rect, 40, 0, 13, 8), None, "track");
        assert_eq!(bar_thumb_grab(rect, 5, 0, 13, 6), None, "fits");
        // Drag math is the exact inverse; overshoot clamps.
        assert_eq!(scrollbar_drag_scroll(40, 9, 0, 0), Some(0));
        assert_eq!(scrollbar_drag_scroll(40, 9, 6, 0), Some(31));
        assert_eq!(scrollbar_drag_scroll(40, 9, 3, 0), Some(15));
        assert_eq!(scrollbar_drag_scroll(40, 9, -5, 0), Some(0));
        assert_eq!(scrollbar_drag_scroll(40, 9, 99, 0), Some(31));
        assert_eq!(scrollbar_drag_scroll(5, 9, 0, 0), None);
    }

    #[test]
    fn dialog_layout_geometry_and_hits() {
        let area = Rect::new(0, 0, 80, 24);
        let l = dialog_layout(area, false).expect("80x24 fits a dialog");
        // Centered 75×22 at (2,1); no message row while clean.
        assert_eq!(
            (l.outer.x, l.outer.y, l.outer.width, l.outer.height),
            (2, 1, 75, 22)
        );
        assert_eq!(
            (l.list.x, l.list.y, l.list.width, l.list.height),
            (22, 6, 54, 12)
        );
        assert_eq!((l.sidebar.x, l.sidebar.y, l.sidebar.width), (3, 5, 19));
        assert_eq!(l.msg_row.height, 0);
        // Button boxes own all three of their rows.
        assert_eq!(hit_dialog_button(&l, 4, 19), Some(DialogButton::Cancel));
        assert_eq!(hit_dialog_button(&l, 50, 20), Some(DialogButton::Folder));
        assert_eq!(hit_dialog_button(&l, 64, 21), Some(DialogButton::Save));
        assert_eq!(hit_dialog_button(&l, 30, 20), None);
        assert_eq!(hit_dialog_button(&l, 4, 18), None);
        // Sidebar covers the rule row + data; the list only data rows.
        let dlg = fake_dialog(DialogPurpose::SaveAs);
        assert_eq!(hit_dialog_sidebar(&l, &dlg, 3, 5), Some(0));
        assert_eq!(hit_dialog_sidebar(&l, &dlg, 3, 7), None);
        assert_eq!(hit_dialog_list(&l, &dlg, 22, 6), Some(0));
        assert_eq!(hit_dialog_list(&l, &dlg, 22, 5), None, "rule row");
        // Messaging borrows one list row and adds the message row.
        let m = dialog_layout(area, true).expect("fits while messaging");
        assert_eq!(m.list.height, 11);
        assert_eq!(
            (m.msg_row.x, m.msg_row.y, m.msg_row.width, m.msg_row.height),
            (2, 17, 75, 1)
        );
        assert!(dialog_layout(Rect::new(0, 0, 56, 24), false).is_none());
        assert!(dialog_layout(Rect::new(0, 0, 80, 12), false).is_none());
    }

    #[test]
    fn dialog_buttons_render_on_their_hit_rects() {
        let (mut app, t) = harness();
        app.file_dialog = Some(fake_dialog(DialogPurpose::SaveAs));
        let area = Rect::new(0, 0, 80, 24);
        let l = dialog_layout(area, false).expect("layout");
        let buf = render_to_buf(&mut app, &t);
        let label_row: String = (l.outer.x..l.outer.x + l.outer.width)
            .map(|x| buf[(x, l.cancel.y + 1)].symbol().to_string())
            .collect();
        for needle in ["Cancel", "+Folder", "Save"] {
            assert!(
                label_row.contains(needle),
                "missing {needle:?}: {label_row}"
            );
        }
        for b in [&l.cancel, &l.folder, &l.save] {
            let expect = if b.x == l.cancel.x {
                Some(DialogButton::Cancel)
            } else if b.x == l.folder.x {
                Some(DialogButton::Folder)
            } else {
                Some(DialogButton::Save)
            };
            for dy in 0..b.height {
                for dx in 0..b.width {
                    assert_eq!(hit_dialog_button(&l, b.x + dx, b.y + dy), expect);
                }
            }
        }
        // Load labels the confirm button Open.
        app.file_dialog = Some(fake_dialog(DialogPurpose::Load));
        let buf = render_to_buf(&mut app, &t);
        let label: String = (l.save.x..l.save.x + l.save.width)
            .map(|x| buf[(x, l.save.y + 1)].symbol().to_string())
            .collect();
        assert!(label.contains("Open"), "open label: {label}");
    }

    #[test]
    fn dialog_list_window_follows_selection() {
        let area = Rect::new(0, 0, 60, 16);
        let l = dialog_layout(area, false).expect("60x16 fits");
        assert_eq!(l.list.height, 4);
        let dlg = many_entry_dialog(20, Some(15));
        assert_eq!(dialog_list_start(&dlg, l.list.height), 12);
        assert_eq!(hit_dialog_list(&l, &dlg, l.list.x, l.list.y), Some(12));
        assert_eq!(hit_dialog_list(&l, &dlg, l.list.x, l.list.y + 3), Some(15));
        // Near the end the window clamps instead of running past the list.
        let dlg = many_entry_dialog(20, Some(19));
        assert_eq!(dialog_list_start(&dlg, l.list.height), 16);
        // The bar owns the last list column; list hits miss there.
        let dlg = many_entry_dialog(20, Some(15));
        let start = dialog_list_start(&dlg, l.list.height);
        let bar_x = l.list.x + l.list.width - 1;
        assert!(matches!(
            hit_dialog_bar(&l, 20, start, bar_x, l.list.y),
            Some(ColorBarHit::Up)
        ));
        assert_eq!(hit_dialog_list(&l, &dlg, bar_x, l.list.y + 3), None);
        let gh = l.list.height as usize;
        assert_eq!(dialog_bar_target(20, gh, 0), 0);
        assert_eq!(dialog_bar_target(20, gh, gh - 3), 20 - gh);
    }

    #[test]
    fn unsaved_modal_geometry_and_hits() {
        let area = Rect::new(0, 0, 80, 24);
        let u = unsaved_layout(area).expect("80x24 fits unsaved modal");
        assert_eq!((u.outer.width, u.outer.height), (41, 8));
        assert_eq!((u.save.x, u.save.y), (u.outer.x + 3, u.outer.y + 4));
        assert_eq!(u.discard.x, u.outer.x + 15);
        assert_eq!(u.cancel.x, u.outer.x + 27);
        assert_eq!(
            hit_unsaved_button(&u, u.save.x + 5, u.save.y + 1),
            Some(UnsavedButton::Save)
        );
        assert_eq!(
            hit_unsaved_button(&u, u.discard.x + 5, u.discard.y + 2),
            Some(UnsavedButton::Discard)
        );
        assert_eq!(
            hit_unsaved_button(&u, u.cancel.x + 10, u.cancel.y),
            Some(UnsavedButton::Cancel)
        );
        assert_eq!(
            hit_unsaved_button(&u, u.outer.x + 14, u.save.y),
            None,
            "gap misses"
        );
        assert!(unsaved_layout(Rect::new(0, 0, 59, 24)).is_none());
        let (mut app, t) = harness();
        app.unsaved = Some(crate::app::AfterSave::Load);
        let screen = screen_text(&render_to_buf(&mut app, &t));
        for needle in ["Unsaved Changes", "Save", "Discard", "Cancel"] {
            assert!(screen.contains(needle), "missing {needle:?}:\n{screen}");
        }
    }

    #[test]
    fn modals_cover_canvas_selection_without_bleed() {
        // Ratatui merges span styles into the cell, so an opaque modal base
        // is what keeps a canvas selection's REVERSED out of the dialog.
        use ratatui::style::Modifier;
        let (mut app, t) = harness();
        app.set_tool(Tool::Move);
        app.start_stroke(0, 0, false);
        app.update_stroke(10, 10, false);
        app.end_stroke();
        assert!(app.history.selection().is_some(), "selection live");
        let area = Rect::new(0, 0, 80, 24);
        let clear_of = |buf: &ratatui::buffer::Buffer, outer: Rect| {
            for dy in 0..outer.height {
                for dx in 0..outer.width {
                    assert!(
                        !buf[(outer.x + dx, outer.y + dy)]
                            .modifier
                            .contains(Modifier::REVERSED),
                        "selection bleed at modal ({dx},{dy})"
                    );
                }
            }
        };
        app.file_dialog = Some(fake_dialog(DialogPurpose::SaveAs));
        let buf = render_to_buf(&mut app, &t);
        clear_of(&buf, dialog_layout_for(&app, area).expect("fits").outer);
        app.file_dialog = None;
        app.unsaved = Some(crate::app::AfterSave::Load);
        let buf = render_to_buf(&mut app, &t);
        clear_of(&buf, unsaved_layout(area).expect("fits").outer);
    }

    #[test]
    fn canvas_frame_and_guides() {
        let (mut app, t) = harness();
        app.viewport = (-8, -4);
        app.cursor = (12, 10);
        let buf = render_to_buf_sized(&mut app, &t, 100, 30);
        let areas = compute_layout(Rect::new(0, 0, 100, 30), 3, 3);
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
    fn selection_handles_render_distinct_and_hit_map() {
        let (mut app, t) = harness();
        app.set_tool(Tool::Select);
        app.start_stroke(0, 0, false);
        app.update_stroke(6, 4, false);
        app.end_stroke();
        let sel = app.history.selection().expect("selection");
        let buf = render_to_buf(&mut app, &t);
        let areas = compute_layout(Rect::new(0, 0, 80, 24), 3, 3);
        let at = |x: i32, y: i32| (areas.canvas.x + x as u16, areas.canvas.y + y as u16);
        // Handle cells: REVERSED + BOLD + accent. Body: REVERSED only.
        let (hx, hy) = at(sel.x, sel.y);
        let hcell = &buf[(hx, hy)];
        assert!(hcell.modifier.contains(Modifier::REVERSED));
        assert!(hcell.modifier.contains(Modifier::BOLD));
        assert_eq!(hcell.fg, t.accent);
        let (bx, by) = at(sel.x + 1, sel.y + 1);
        let bcell = &buf[(bx, by)];
        assert!(bcell.modifier.contains(Modifier::REVERSED));
        assert!(!bcell.modifier.contains(Modifier::BOLD));
        // Screen mapping round-trips through hit_canvas + Handle::at.
        let (cx, cy) = at(sel.x + sel.w as i32 - 1, sel.y);
        let pos = hit_canvas(&areas, &app, cx, cy).expect("on canvas");
        assert_eq!(Handle::at(&sel, pos.0, pos.1), Some(Handle::NE));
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
        assert_eq!(canvas_bottom(20, Some((1, 1)), &t).width(), 22);
        assert_eq!(canvas_top(20, 0, 0, 3, 4, &t).width(), 22);
        // A wide char on the canvas's last column ellipsizes rather than
        // bleeding into the border.
        let mut doc = Document::new("t", 80, 24);
        let areas = compute_layout(Rect::new(0, 0, 80, 24), 3, 3);
        doc.active_layer_mut().set(
            areas.canvas.width as i32 - 1,
            0,
            Cell::new("漢", PaintColor::Ansi(7), None),
        );
        let mut app = App::new(doc, None);
        let buf = render_to_buf(&mut app, &t);
        let sx = areas.canvas.x + areas.canvas.width - 1;
        assert_eq!(buf[(sx, areas.canvas.y)].symbol(), "…");
        // A wide anchor clipped off the left edge still keeps columns aligned.
        let mut doc = Document::new("t", 80, 24);
        doc.active_layer_mut()
            .set(0, 5, Cell::new("漢", PaintColor::Ansi(7), None));
        doc.active_layer_mut()
            .set(2, 5, Cell::new("B", PaintColor::Ansi(7), None));
        let mut app = App::new(doc, None);
        app.viewport = (1, 0);
        let buf = render_to_buf(&mut app, &t);
        let (sx, sy) = (areas.canvas.x + 1, areas.canvas.y + 5);
        assert_eq!(buf[(sx, sy)].symbol(), "B");
        assert_eq!(hit_canvas(&areas, &app, sx, sy), Some((2, 5)));
    }

    #[test]
    fn keyboard_overlays_render() {
        let (mut app, t) = harness();
        app.open_options();
        let screen = screen_text(&render_to_buf_sized(&mut app, &t, 100, 40));
        assert!(screen.contains("Options"), "title:\n{screen}");
        assert!(screen.contains("keyboard scheme"), "row:\n{screen}");
        app.options_close();
        app.open_command_palette();
        if let Some(c) = app.command.as_mut() {
            for ch in "undo".chars() {
                c.push(ch);
            }
        }
        let screen = screen_text(&render_to_buf_sized(&mut app, &t, 100, 40));
        assert!(screen.contains("Command palette"), "title:\n{screen}");
        assert!(screen.contains("undo"), "match:\n{screen}");
        assert!(!screen.contains("paste"), "filtered out:\n{screen}");
        app.command = None;
        app.toggle_help();
        let screen = screen_text(&render_to_buf_sized(&mut app, &t, 100, 40));
        assert!(screen.contains("cheat sheet"), "title:\n{screen}");
    }
}
