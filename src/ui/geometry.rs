//! Screen rects, the pure layout and the shared scrollbar math every panel
//! and hit-test agrees on.

use ratatui::layout::{Constraint, Direction, Layout, Rect};

use crate::app::GLYPH_TAB;

pub const MIN_W: u16 = 60;
/// Minimum height includes the one-row status line at the bottom.
pub const MIN_H: u16 = 17;
/// Left rail width: 17 outer, 15 inner (4 pre-label cells + label + padding).
const LEFT_W: u16 = 17;
/// Right column: 20 outer, 18 inner — tab rows, the search magnifier plus
/// count, an 8-wide glyph grid beside the scrollbar, the category stepper.
/// Right column width: a quarter of the terminal, between these bounds, so
/// 80-column terminals keep the full menu bar and wide ones get room.
const PALETTE_W_MIN: u16 = 20;
const PALETTE_W_MAX: u16 = 28;
const TOOLS_N: u16 = 20;
const MENU_H: u16 = 3;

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
    /// The reserved one-row status line across the very bottom of the
    /// terminal, below every panel (never inside one).
    pub status: Rect,
    pub too_small: bool,
}

/// Pure layout: identical rects for rendering and mouse mapping.
///
/// Left column: tools box on top, colors box taking the rest. Center: menu
/// block over the canvas. Right: palette box, then widgets, then layers.
/// The bottom row is the status line; every panel is laid out above it.
/// `tab` is kept for call-site stability; only the Glyphs tab varies the
/// palette box (category stepper + current-character caption).
/// [`compute_layout`] with the widget builder's right column: the palette
/// keeps its minimum chrome and the builder panel takes the rest of the
/// column, hiding the layers box while a widget is being built.
pub fn compute_layout_mode(
    area: Rect,
    n_layers: usize,
    tab: usize,
    builder: bool,
) -> LayoutAreas {
    if area.width < MIN_W || area.height < MIN_H {
        return LayoutAreas {
            too_small: true,
            ..Default::default()
        };
    }
    let status = Rect::new(area.x, area.y + area.height - 1, area.width, 1);
    let body = Rect::new(area.x, area.y, area.width, area.height - 1);
    let h = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([
            Constraint::Length(LEFT_W),
            Constraint::Length(GAP_W),
            Constraint::Min(10),
            Constraint::Length(GAP_W),
            Constraint::Length((area.width / 4).clamp(PALETTE_W_MIN, PALETTE_W_MAX)),
        ])
        .split(body);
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
    // overlapping `palette_tabs`); the widgets box and the palette split the
    // rest.
    const MIN_PALETTE_BOX_H: u16 = 8;
    const MAX_LAYERS_BOX_H: u16 = 7;
    const MIN_WIDGETS_BOX_H: u16 = 7;
    let glyphs = tab == GLYPH_TAB;
    let name_h: u16 = if glyphs { 1 } else { 0 };
    let min_palette_box_h = MIN_PALETTE_BOX_H + if glyphs { 2 } else { 0 } + name_h;
    let builder_mode = builder && palette_outer.height >= min_palette_box_h + 9;
    let layer_box_h = if builder_mode {
        0
    } else {
        ((n_layers as u16 + 1 + 2)
            .min(MAX_LAYERS_BOX_H)
            .min(palette_outer.height.saturating_sub(min_palette_box_h)))
        .min(palette_outer.height)
    };
    let layers_outer = Rect::new(
        palette_outer.x,
        palette_outer.y + palette_outer.height.saturating_sub(layer_box_h),
        palette_outer.width,
        layer_box_h,
    );
    let layer_rows = inset1(layers_outer);
    let above_layers_h = palette_outer.height.saturating_sub(layers_outer.height);
    let widgets_box_h = if builder_mode {
        above_layers_h.saturating_sub(min_palette_box_h)
    } else {
        // Palette and widgets split the space evenly, the widgets box never
        // dropping below its minimum nor squeezing the palette below its own.
        (above_layers_h / 2)
            .max(MIN_WIDGETS_BOX_H)
            .min(above_layers_h.saturating_sub(min_palette_box_h))
            .min(above_layers_h)
    };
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
        status,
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
pub(crate) fn clamp_scroll(scroll: usize, total: usize, visible: usize) -> usize {
    scroll.min(total.saturating_sub(visible.max(1)))
}

pub(crate) fn contains(r: Rect, col: u16, row: u16) -> bool {
    col >= r.x && row >= r.y && col < r.x + r.width && row < r.y + r.height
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

/// The scrollbar column of `rect`: its rightmost cell. Scroll areas reserve
/// this column unconditionally (content width is `width − 1`), so content
/// hit-tests reject it whether or not the list overflows.
pub(crate) fn bar_column(rect: Rect, col: u16) -> bool {
    rect.width > 0 && col == rect.x + rect.width - 1
}

/// Shared scrollbar hit over a panel's inner content rect: `▲` steps up, `▼`
/// steps down, a track click reports its 0-based row below the `▲`. The thumb
/// itself is a miss — presses there start a drag ([`bar_thumb_grab`]). A list
/// that fits has no bar (`None`), so its arrows and track are no-ops.
pub(crate) fn hit_bar(
    rect: Rect,
    total: usize,
    scroll: usize,
    col: u16,
    row: u16,
) -> Option<BarHit> {
    let gh = rect.height as usize;
    let (tstart, tlen) = scrollbar_geom(total, scroll, gh)?;
    if !contains(rect, col, row) {
        return None;
    }
    if !bar_column(rect, col) {
        return None;
    }
    let r = (row - rect.y) as usize;
    if r == 0 {
        return Some(BarHit::Up);
    }
    if r + 1 == gh {
        return Some(BarHit::Down);
    }
    let tr = r - 1;
    if tr >= tstart && tr < tstart + tlen {
        return None;
    }
    Some(BarHit::Jump(tr))
}

/// A scrollbar click: step one row, or jump to a 0-based track row.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BarHit {
    Up,
    Down,
    Jump(usize),
}

/// Target scroll for a track click at `track_row`: proportional position,
/// ends exact.
pub fn bar_track_target(total: usize, visible: usize, track_row: usize) -> usize {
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
    if !bar_column(rect, col) {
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
pub fn scrollbar_drag_scroll(
    total: usize,
    visible: usize,
    tr: i32,
    grab: usize,
) -> Option<usize> {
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

/// Outer rect around an inner content rect (inverse of `inset1`).
pub(crate) fn outer_of(inner: Rect) -> Rect {
    frame_around(inner, inner.height)
}

/// Frame rect around stacked inner rows starting at `inner` (top-aligned):
/// inverse of `inset1` with an overridden content height, for panels whose
/// outer box spans several stacked inner rects (the palette column).
pub(crate) fn frame_around(inner: Rect, inner_h: u16) -> Rect {
    Rect::new(
        inner.x.saturating_sub(1),
        inner.y.saturating_sub(1),
        inner.width.saturating_add(2),
        inner_h.saturating_add(2),
    )
}

/// Display cells consumed by [`menu_top_line`] before the fill run.
pub(crate) const MENU_USED: usize = 30; // ╭─┐(3) New(3) ┌─┐(3) Save(4) ┌─┐(3) SaveAs(6) ┌─┐(3) Open(4) ┌(1)
/// Display cells consumed by the right-aligned Quit tail (`┐Quit┌─╮`).
pub(crate) const MENU_QUIT_TAIL: usize = 8; // ┐(1) Quit(4) ┌(1) ─(1) ╮(1)

/// Centered `w`x`h` rect inside `area` (clamped to fit).
pub(crate) fn centered_rect(area: Rect, w: u16, h: u16) -> Rect {
    let w = w.min(area.width);
    let h = h.min(area.height);
    Rect::new(
        area.x + (area.width - w) / 2,
        area.y + (area.height - h) / 2,
        w,
        h,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn layout_at_two_terminal_sizes() {
        let a = compute_layout_mode(Rect::new(0, 0, 80, 24), 3, 3, false);
        assert!(!a.too_small);
        // The bottom row is reserved for the status line.
        assert_eq!((a.status.y, a.status.height), (23, 1));
        // Left column: tools capped to keep colors usable.
        assert_eq!(a.tools.height, 16);
        assert_eq!(a.colors.y, a.tools.y + 16 + 2);
        assert_eq!(a.colors.height, 3);
        let tall = compute_layout_mode(Rect::new(0, 0, 80, 30), 3, 3, false);
        assert_eq!(tall.tools.height, 20);
        assert_eq!((tall.status.y, tall.status.height), (29, 1));
        assert!(tall.colors.height >= 3);
        // Glyphs tab: stepper row + caption push search and grid down.
        assert_eq!(a.palette_tabs.height, 2);
        assert_eq!(a.palette_groups.height, 1);
        assert_eq!(a.palette_search.y, a.palette_groups.y + 2);
        assert_eq!(a.palette_grid.y, a.palette_search.y + 2);
        assert_eq!(a.palette_name.height, 1);
        // Many layers never overlap the palette chrome.
        let many = compute_layout_mode(Rect::new(0, 0, 80, 24), 50, 3, false);
        assert!(
            outer_of(many.layer_rows).y >= many.palette_tabs.y + many.palette_tabs.height,
            "layers overlap tabs: {many:?}"
        );
        assert!(many.palette_grid.height >= 1);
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
        assert_eq!(bar_track_target(40, 9, 0), 0);
        assert_eq!(bar_track_target(40, 9, 6), 31);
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
}
