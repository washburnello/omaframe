//! Screen rects, the pure layout and the shared scrollbar math every panel
//! and hit-test agrees on.

use ratatui::layout::Rect;

use crate::app::GLYPH_TAB;

pub const MIN_W: u16 = 60;
/// Minimum height includes the one-row status line at the bottom.
pub const MIN_H: u16 = 17;
/// Left rail default width: 17 outer, 15 inner (4 pre-label cells + label +
/// padding).
const LEFT_W_DEFAULT: u16 = 17;
/// Drag bounds for the two side columns.
const LEFT_W_MIN: u16 = 15;
const LEFT_W_MAX: u16 = 40;
const RIGHT_W_MIN: u16 = 20;
const RIGHT_W_MAX: u16 = 60;
/// Today's default right-column ceiling: a quarter of the terminal, so
/// 80-column terminals keep the full menu bar and wide ones get room.
const RIGHT_W_DEFAULT_MAX: u16 = 28;
/// The canvas never drops below this many columns: a user width that would
/// squeeze it gives way at the column bounds instead of breaking the layout.
const MIN_CANVAS_W: u16 = 21;
const TOOLS_N: u16 = 20;
const MENU_H: u16 = 3;

/// 1-cell breathing gaps between the panel columns.
const GAP_W: u16 = 1;

/// Box minimums (outer rows) and the stale-terminal fallback cap.
const TOOLS_BOX_MIN_H: u16 = 5;
const COLORS_BOX_MIN_H: u16 = 5;
const WIDGETS_BOX_MIN_H: u16 = 7;
const LAYERS_BOX_MIN_H: u16 = 4;
/// The legacy auto split caps the layers box until the whole column fits.
const LAYERS_BOX_MAX_H: u16 = 7;
const MIN_PALETTE_BOX_H: u16 = 8;
const MIN_BUILDER_BOX_H: u16 = 9;
/// Timeline box minimum (outer rows: borders, toolbar, header, one row).
const MIN_TIMELINE_BOX_H: u16 = 6;
/// Canvas box minimum while the timeline shares the column.
const MIN_CANVAS_BOX_H: u16 = 5;

/// Default height weights (permille of the column). The right column splits
/// 40 / 35 / 25 so the layers list gets more room than the old 7-row cap; the
/// left rail's default is the auto "whole rail above a minimum colors box",
/// with this weight used once the user drags that border.
const DEFAULT_TOOLS_H: u16 = 600;
const DEFAULT_PALETTE_H: u16 = 400;
const DEFAULT_WIDGETS_H: u16 = 350;
const DEFAULT_LAYERS_H: u16 = 250;
/// Canvas / timeline split (permille of the canvas column).
const DEFAULT_TIMELINE_H: u16 = 350;

/// Persisted panel proportions (permille). `0` means "use the default", so an
/// options file written before panels were resizable loads unchanged.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PanelSizes {
    /// Left column width, permille of the terminal width.
    pub left_w: u16,
    /// Right column width, permille of the terminal width.
    pub right_w: u16,
    /// Tools / Colors split, permille of the left column height.
    pub tools: u16,
    /// Palette / Widgets / Layers split, permille of the right column.
    pub palette: u16,
    pub widgets: u16,
    pub layers: u16,
    /// Canvas / timeline split, permille of the canvas column.
    pub timeline: u16,
}

/// One draggable border between two boxes (or a column edge).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ResizeEdge {
    LeftWidth,
    RightWidth,
    Tools,
    Palette,
    Widgets,
    Timeline,
}

/// Screen rects. `tools`, `colors`, `canvas`, `palette_*`, `widget_rows`,
/// `layer_rows` are inner rects (inside their panel borders); render draws
/// the box around them. Clicks in the gaps belong to no panel. The
/// `*_edge` rects are the draggable borders (the border row/column itself).
#[derive(Clone, Copy, Debug, Default)]
pub struct LayoutAreas {
    pub menu_top: Rect,
    pub menu_new: Rect,
    pub menu_save: Rect,
    pub menu_saveas: Rect,
    pub menu_load: Rect,
    pub menu_edit: Rect,
    pub menu_settings: Rect,
    pub menu_quit: Rect,
    /// The File row (menu panel's middle row, inside the borders): the
    /// editable title.
    pub menu_file: Rect,
    pub tools: Rect,
    pub colors: Rect,
    pub canvas: Rect,
    /// Timeline panel inner rect (empty while the panel is closed).
    pub timeline: Rect,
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
    /// Everything above the status line: the space the panels share.
    pub body: Rect,
    /// Left column's right border, the right column's left border and the
    /// three horizontal box borders (empty when the border is not there).
    pub left_edge: Rect,
    pub right_edge: Rect,
    pub tools_edge: Rect,
    pub palette_edge: Rect,
    pub widgets_edge: Rect,
    /// The canvas / timeline seam (empty while the panel is closed).
    pub timeline_edge: Rect,
    pub too_small: bool,
}

impl LayoutAreas {
    /// The draggable border under `(col, row)`, if any. Horizontal borders win
    /// their corner cells so a corner drag resizes heights.
    pub fn resize_at(&self, col: u16, row: u16) -> Option<ResizeEdge> {
        let rows = [
            (ResizeEdge::Tools, self.tools_edge),
            (ResizeEdge::Palette, self.palette_edge),
            (ResizeEdge::Widgets, self.widgets_edge),
            (ResizeEdge::Timeline, self.timeline_edge),
        ];
        for (edge, r) in rows {
            if r.height > 0 && contains(r, col, row) {
                return Some(edge);
            }
        }
        let cols = [
            (ResizeEdge::LeftWidth, self.left_edge),
            (ResizeEdge::RightWidth, self.right_edge),
        ];
        for (edge, r) in cols {
            if r.width > 0 && contains(r, col, row) {
                return Some(edge);
            }
        }
        None
    }

    /// The border rect a hover/drag highlight paints.
    pub fn resize_rect(&self, edge: ResizeEdge) -> Rect {
        match edge {
            ResizeEdge::LeftWidth => self.left_edge,
            ResizeEdge::RightWidth => self.right_edge,
            ResizeEdge::Tools => self.tools_edge,
            ResizeEdge::Palette => self.palette_edge,
            ResizeEdge::Widgets => self.widgets_edge,
            ResizeEdge::Timeline => self.timeline_edge,
        }
    }
}

/// [`compute_layout_sized`] with the default panel proportions (tests).
#[cfg(test)]
pub fn compute_layout_mode(area: Rect, n_layers: usize, tab: usize, builder: bool) -> LayoutAreas {
    compute_layout_sized(area, n_layers, tab, builder, &PanelSizes::default(), false)
}

/// Pure layout with the user's persisted proportions: identical rects for
/// rendering and mouse mapping.
///
/// Left column: tools box on top, colors box below it. Center: menu block over
/// the canvas. Right: palette box, then widgets, then layers. The bottom row
/// is the status line; every panel is laid out above it. `sizes` carries the
/// user's persisted proportions (all zero = defaults). `tab` only varies the
/// palette box on the Glyphs tab (category stepper + current-character
/// caption). In the widget builder the palette keeps its share and the builder
/// panel takes the rest of the column, hiding the layers box.
pub fn compute_layout_sized(
    area: Rect,
    n_layers: usize,
    tab: usize,
    builder: bool,
    sizes: &PanelSizes,
    timeline_open: bool,
) -> LayoutAreas {
    if area.width < MIN_W || area.height < MIN_H {
        return LayoutAreas {
            too_small: true,
            ..Default::default()
        };
    }
    let status = Rect::new(area.x, area.y + area.height - 1, area.width, 1);
    let body = Rect::new(area.x, area.y, area.width, area.height - 1);
    let (left_w, right_w) = column_widths(body.width, sizes);
    let center_w = body.width.saturating_sub(left_w + right_w + 2 * GAP_W);
    let left_outer = Rect::new(body.x, body.y, left_w, body.height);
    let center_outer = Rect::new(body.x + left_w + GAP_W, body.y, center_w, body.height);
    let right_x = body.x + body.width - right_w;

    // Left column: tools over colors. Default asks for the whole rail above a
    // minimum colors box (today's shape); after a drag the stored proportion
    // scales with the column instead.
    let [tools_box_h, colors_box_h] = if sizes.tools == 0 {
        let tools = (TOOLS_N + 2)
            .min(body.height.saturating_sub(COLORS_BOX_MIN_H))
            .max(TOOLS_BOX_MIN_H)
            .min(body.height);
        [tools, body.height - tools]
    } else {
        let tools_weight = sizes.tools;
        split_heights(
            body.height,
            [TOOLS_BOX_MIN_H, COLORS_BOX_MIN_H],
            [tools_weight, 1000u16.saturating_sub(tools_weight).max(1)],
        )
        .unwrap_or([
            body.height.min(TOOLS_BOX_MIN_H),
            body.height.saturating_sub(TOOLS_BOX_MIN_H),
        ])
    };
    let tools_outer = Rect::new(left_outer.x, left_outer.y, left_w, tools_box_h);
    let tools = inset1(tools_outer);
    let colors_outer = Rect::new(
        left_outer.x,
        left_outer.y + tools_box_h,
        left_w,
        colors_box_h,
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
    // Menu items live in the top border; the layout picks the tightest style
    // that fits and clips trailing items on very narrow bars. Clipped-away
    // items become zero-width rects, which simply never hit.
    let ml = menu_layout(menu_outer.width as usize);
    let clip_menu = |x: u16, w: u16| -> Rect {
        let end = menu_top.x.saturating_add(menu_top.width);
        let x = x.max(menu_top.x).min(end);
        let mw = end.saturating_sub(x).min(w);
        Rect::new(x, menu_top.y, mw, 1)
    };
    let item_rect = |idx: usize, w: u16| -> Rect {
        match ml.item_x.get(idx).copied().flatten() {
            Some(x) => clip_menu(menu_outer.x.saturating_add(x as u16), w),
            None => Rect::new(menu_top.x, menu_top.y, 0, 1),
        }
    };
    let menu_new = item_rect(0, 3);
    let menu_save = item_rect(1, 4);
    let menu_saveas = item_rect(2, 6);
    let menu_load = item_rect(3, 4);
    let menu_edit = item_rect(4, 4);
    let menu_settings = match ml.settings_start {
        Some(x) => clip_menu(
            menu_outer.x.saturating_add(x as u16 + 1),
            if ml.settings_gear { 1 } else { 8 },
        ),
        None => Rect::new(menu_top.x, menu_top.y, 0, 1),
    };
    let menu_quit = match ml.quit_start {
        Some(x) => clip_menu(
            menu_outer.x.saturating_add(x as u16 + 1),
            if ml.quit_glyph { 1 } else { 4 },
        ),
        None => Rect::new(menu_top.x, menu_top.y, 0, 1),
    };
    let menu_file = Rect::new(
        menu_outer.x.saturating_add(1),
        menu_outer.y.saturating_add(1),
        menu_outer.width.saturating_sub(2),
        1,
    );
    let mut canvas_outer = Rect::new(
        center_outer.x,
        menu_outer.y + menu_outer.height,
        center_outer.width,
        center_outer.height.saturating_sub(menu_outer.height),
    );
    // The timeline shares the canvas column: it takes the bottom rows and
    // pushes the canvas box up, while both side columns keep their height.
    let mut timeline_outer = Rect::new(canvas_outer.x, canvas_outer.y, 0, 0);
    let mut timeline_edge = Rect::new(canvas_outer.x, canvas_outer.y, 0, 0);
    if timeline_open && canvas_outer.height > 0 {
        let total = canvas_outer.height;
        let share = resolved_weight(sizes.timeline, DEFAULT_TIMELINE_H);
        let min_canvas = MIN_CANVAS_BOX_H.min(total.saturating_sub(3));
        let max_h = total.saturating_sub(min_canvas).min(total).max(3);
        let min_h = MIN_TIMELINE_BOX_H.min(max_h);
        let want = scale(total, share).clamp(min_h, max_h);
        let canvas_h = total.saturating_sub(want);
        canvas_outer.height = canvas_h;
        timeline_outer = Rect::new(
            canvas_outer.x,
            canvas_outer.y + canvas_h,
            canvas_outer.width,
            total - canvas_h,
        );
        if canvas_h > 0 {
            timeline_edge = Rect::new(
                canvas_outer.x,
                canvas_outer.y + canvas_h - 1,
                canvas_outer.width,
                2,
            );
        }
    }
    let canvas = inset1(canvas_outer);
    let timeline = inset1(timeline_outer);

    // Right column: palette, widgets, layers in stored proportions. The
    // proportion split only applies while every box keeps its minimum; on a
    // too-short terminal the legacy auto split takes over so nothing overlaps.
    let glyphs = tab == GLYPH_TAB;
    let name_h: u16 = if glyphs { 1 } else { 0 };
    let min_palette_box_h = MIN_PALETTE_BOX_H + if glyphs { 2 } else { 0 } + name_h;
    let weights = [
        resolved_weight(sizes.palette, DEFAULT_PALETTE_H),
        resolved_weight(sizes.widgets, DEFAULT_WIDGETS_H),
        resolved_weight(sizes.layers, DEFAULT_LAYERS_H),
    ];
    let builder_mode = builder && body.height >= min_palette_box_h + MIN_BUILDER_BOX_H;
    let (palette_box_h, widgets_box_h, layer_box_h) = if builder_mode {
        // The palette keeps its share (never below its chrome, never starving
        // the builder); the builder box takes the rest and layers is hidden.
        let total_weight = weights.iter().map(|w| *w as u32).sum::<u32>().max(1);
        let share = body.height as u32 * weights[0] as u32 / total_weight;
        let palette_h = (share as u16)
            .clamp(min_palette_box_h, body.height - MIN_BUILDER_BOX_H);
        (palette_h, 0, 0)
    } else {
        match split_heights(
            body.height,
            [min_palette_box_h, WIDGETS_BOX_MIN_H, LAYERS_BOX_MIN_H],
            [weights[0], weights[1], weights[2]],
        ) {
            Some([palette, widgets, layers]) => (palette, widgets, layers),
            None => {
                let layers = (n_layers as u16 + 3)
                    .min(LAYERS_BOX_MAX_H)
                    .min(body.height.saturating_sub(min_palette_box_h))
                    .min(body.height);
                let above = body.height - layers;
                let widgets = (above / 2)
                    .max(WIDGETS_BOX_MIN_H)
                    .min(above.saturating_sub(min_palette_box_h))
                    .min(above);
                (above - widgets, widgets, layers)
            }
        }
    };
    let palette_outer = Rect::new(right_x, body.y, right_w, palette_box_h);
    let below_palette = body.y + palette_box_h;
    let widgets_outer = Rect::new(
        right_x,
        below_palette,
        right_w,
        if builder_mode {
            body.height - palette_box_h
        } else {
            widgets_box_h
        },
    );
    let layers_outer = Rect::new(
        right_x,
        below_palette + widgets_box_h,
        right_w,
        layer_box_h,
    );
    let widget_rows = inset1(widgets_outer);
    let layer_rows = inset1(layers_outer);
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

    // A seam is two frame rows (the upper box's bottom border and the lower
    // box's top border); either one grabs it.
    let edge_row = |y: u16| Rect::new(right_x, y, right_w, 2);
    let palette_edge = if palette_box_h > 1 {
        edge_row(below_palette - 1)
    } else {
        Rect::new(right_x, body.y, 0, 0)
    };
    let widgets_edge = if widgets_box_h > 1 && !builder_mode {
        edge_row(below_palette + widgets_box_h - 1)
    } else {
        Rect::new(right_x, body.y, 0, 0)
    };
    let tools_edge = if tools_box_h > 1 {
        Rect::new(left_outer.x, left_outer.y + tools_box_h - 1, left_w, 2)
    } else {
        Rect::new(left_outer.x, body.y, 0, 0)
    };

    LayoutAreas {
        menu_top,
        menu_new,
        menu_save,
        menu_saveas,
        menu_load,
        menu_edit,
        menu_settings,
        menu_quit,
        menu_file,
        tools,
        colors,
        canvas,
        timeline,
        palette_tabs,
        palette_groups,
        palette_search,
        palette_grid,
        palette_name,
        widget_rows,
        layer_rows,
        status,
        body,
        left_edge: Rect::new(left_outer.x + left_w - 1, body.y, 1, body.height),
        right_edge: Rect::new(right_x, body.y, 1, body.height),
        tools_edge,
        palette_edge,
        widgets_edge,
        timeline_edge,
        too_small: false,
    }
}

/// Resolved permille weight for a stored proportion (`0` = default).
fn resolved_weight(stored: u16, default: u16) -> u16 {
    if stored == 0 {
        default
    } else {
        stored
    }
}

impl PanelSizes {
    /// Materialize the height defaults so drag math works on the same numbers
    /// the layout and the options file use. Widths keep their `0` (auto)
    /// sentinel.
    pub fn resolved(&self) -> PanelSizes {
        PanelSizes {
            left_w: self.left_w,
            right_w: self.right_w,
            tools: resolved_weight(self.tools, DEFAULT_TOOLS_H),
            palette: resolved_weight(self.palette, DEFAULT_PALETTE_H),
            widgets: resolved_weight(self.widgets, DEFAULT_WIDGETS_H),
            layers: resolved_weight(self.layers, DEFAULT_LAYERS_H),
            timeline: resolved_weight(self.timeline, DEFAULT_TIMELINE_H),
        }
    }
}

/// `permille` of `total`, rounded to the nearest cell.
fn scale(total: u16, permille: u16) -> u16 {
    (((total as u32 * permille as u32) + 500) / 1000).min(u16::MAX as u32) as u16
}

/// Side-column widths: stored proportions of the terminal width, clamped to
/// the drag bounds and to what keeps the canvas at [`MIN_CANVAS_W`].
fn column_widths(term_w: u16, sizes: &PanelSizes) -> (u16, u16) {
    let mut left = if sizes.left_w == 0 {
        LEFT_W_DEFAULT
    } else {
        scale(term_w, sizes.left_w).clamp(LEFT_W_MIN, LEFT_W_MAX)
    };
    let mut right = if sizes.right_w == 0 {
        (term_w / 4).clamp(RIGHT_W_MIN, RIGHT_W_DEFAULT_MAX)
    } else {
        scale(term_w, sizes.right_w).clamp(RIGHT_W_MIN, RIGHT_W_MAX)
    };
    // The canvas keeps its minimum: the right column gives way first, then the
    // left, stopping at their own minimums.
    let avail = term_w.saturating_sub(2 * GAP_W + MIN_CANVAS_W);
    if left + right > avail {
        let cut = (left + right - avail).min(right.saturating_sub(RIGHT_W_MIN));
        right -= cut;
        let cut = (left + right - avail).min(left.saturating_sub(LEFT_W_MIN));
        left -= cut;
    }
    (left, right)
}

/// Allocate `total` rows among `N` boxes in proportion to `weights`, raising
/// any box below its minimum. `None` when even the minimums do not fit.
fn split_heights<const N: usize>(
    total: u16,
    mins: [u16; N],
    weights: [u16; N],
) -> Option<[u16; N]> {
    if total < mins.iter().sum::<u16>() {
        return None;
    }
    let mut h = [0u16; N];
    let mut fixed = [false; N];
    loop {
        let fixed_sum: u16 = (0..N).filter(|&i| fixed[i]).map(|i| h[i]).sum();
        let free = total - fixed_sum;
        let free_weight: u32 = (0..N)
            .filter(|&i| !fixed[i])
            .map(|i| weights[i].max(1) as u32)
            .sum();
        if free_weight == 0 {
            return Some(h);
        }
        let mut used = 0u16;
        let mut rem = [0u64; N];
        for i in 0..N {
            if fixed[i] {
                continue;
            }
            let exact = free as u64 * weights[i].max(1) as u64;
            h[i] = (exact / free_weight as u64) as u16;
            used += h[i];
            rem[i] = exact % free_weight as u64;
        }
        // Largest-remainder top-up, so every free row is used.
        for _ in 0..free - used {
            let mut best = None;
            for i in 0..N {
                if fixed[i] {
                    continue;
                }
                best = match best {
                    None => Some(i),
                    Some(b) if (rem[i], weights[i]) > (rem[b], weights[b]) => Some(i),
                    Some(b) => Some(b),
                };
            }
            let Some(b) = best else { break };
            h[b] += 1;
            rem[b] = 0;
        }
        let mut changed = false;
        for i in 0..N {
            if !fixed[i] && h[i] < mins[i] {
                h[i] = mins[i];
                fixed[i] = true;
                changed = true;
            }
        }
        if !changed || fixed.iter().all(|f| *f) {
            return Some(h);
        }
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

/// Menu-bar labels in display order, with their display widths.
pub(crate) const MENU_LABELS: [(&str, usize); 5] = [
    ("New", 3),
    ("Save", 4),
    ("SaveAs", 6),
    ("Open", 4),
    ("Edit", 4),
];

/// Resolved menu-bar layout: the group style that fits, which labels are
/// visible, and the right-aligned tails. Positions are cells relative to the
/// menu block's left edge.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct MenuLayout {
    /// Separator between labels carries its `─` fill (`┌─┐` vs `┌┐`).
    pub sep_full: bool,
    /// Label start per [`MENU_LABELS`] entry; `None` when clipped away.
    pub item_x: [Option<usize>; 5],
    /// Compact separator cells consumed by the rendered group.
    pub group_len: usize,
    /// Settings button start (reserved before the label group).
    pub settings_start: Option<usize>,
    pub settings_gear: bool,
    pub quit_start: Option<usize>,
    pub quit_glyph: bool,
}

/// Pick the richest menu-bar style that fits `width` cells: degrade the
/// separator fills, then the Settings word to a gear glyph, then the Quit
/// word to a close glyph, and finally clip trailing file actions around the
/// reserved tails on very narrow bars.
pub(crate) fn menu_layout(width: usize) -> MenuLayout {
    const PREFIX: usize = 3; // ╭─┐
    const CLOSE: usize = 1; // ┌ after the last label
    const GROUP_LABELS: usize = 3 + 4 + 6 + 4 + 4;
    let group = |sep: usize| PREFIX + GROUP_LABELS + sep * 4 + CLOSE;
    let settings_w = |gear: bool| if gear { 3 } else { 10 };
    let quit_w = |glyph: bool| if glyph { 4 } else { 8 };
    let full = |sep: usize, gear: bool, glyph: bool| {
        group(sep) + 1 + settings_w(gear) + 1 + quit_w(glyph)
    };
    let (sep_full, gear, glyph, gap_before) = if full(3, false, false) <= width {
        (true, false, false, 1)
    } else if full(2, false, false) <= width {
        (false, false, false, 1)
    } else if full(2, true, false) <= width {
        (false, true, false, 1)
    } else if full(2, true, true) <= width {
        (false, true, true, 1)
    } else {
        // Snug: the settings gear sits against the last label, the close
        // glyph stays reachable and the file labels clip around them.
        (false, true, true, 0)
    };
    let sep = if sep_full { 3 } else { 2 };
    let quit_glyph = glyph;
    let quit_start = width.checked_sub(quit_w(quit_glyph));
    let settings_start = quit_start.and_then(|q| q.checked_sub(1 + settings_w(gear)));
    let available = settings_start
        .map(|s| s.saturating_sub(gap_before))
        .unwrap_or(width);
    let mut item_x = [None; 5];
    let mut x = PREFIX;
    for (i, (_, w)) in MENU_LABELS.iter().enumerate() {
        let end = x + w + CLOSE;
        if end > available {
            break;
        }
        item_x[i] = Some(x);
        x = end + (sep - 1);
    }
    let group_len = match item_x.iter().rposition(Option::is_some) {
        Some(last) => item_x[last].unwrap_or(PREFIX) + MENU_LABELS[last].1 + CLOSE,
        None => PREFIX.min(available),
    };
    MenuLayout {
        sep_full,
        item_x,
        group_len,
        settings_start,
        settings_gear: gear,
        quit_start,
        quit_glyph,
    }
}

/// Dropdown rect of the Edit menu: framed popup hanging under the menu block
/// at the Edit button's left edge.
pub(crate) fn edit_menu_rect(areas: &LayoutAreas, rows: u16) -> Rect {
    let x = areas.menu_edit.x.saturating_sub(1);
    let y = areas.menu_top.y.saturating_add(3);
    let w = 32u16.min(areas.body.width.max(1));
    let h = rows.saturating_add(2);
    Rect::new(x, y, w, h)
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
        // Left column: the tools rail keeps its full height above a minimum
        // colors box until the user drags that border.
        assert_eq!(a.tools.height, 16);
        assert_eq!(a.colors.y, a.tools.y + 16 + 2);
        assert_eq!(a.colors.height, 3);
        let tall = compute_layout_mode(Rect::new(0, 0, 80, 30), 3, 3, false);
        assert_eq!(tall.tools.height, 20);
        assert_eq!((tall.status.y, tall.status.height), (29, 1));
        assert!(tall.colors.height >= 3);
        // Right column: palette 11 (Glyphs minimum), widgets 7, layers 5.
        assert_eq!(outer_of(a.layer_rows).height, 5);
        assert_eq!(outer_of(a.widget_rows).height, 7);
        // Glyphs tab: stepper row + caption push search and grid down.
        assert_eq!(a.palette_tabs.height, 2);
        assert_eq!(a.palette_groups.height, 1);
        assert_eq!(a.palette_search.y, a.palette_groups.y + 2);
        assert_eq!(a.palette_grid.y, a.palette_search.y + 2);
        assert_eq!(a.palette_name.height, 1);
        // Basic tab at 80×24 keeps today's palette/widgets/layers shape:
        // palette rows, a widgets snippet row and three layer rows.
        let basic = compute_layout_mode(Rect::new(0, 0, 80, 24), 3, 0, false);
        assert_eq!(outer_of(basic.layer_rows).height, 6);
        assert_eq!(outer_of(basic.widget_rows).height, 8);
        assert_eq!(basic.palette_grid.height, 2);
        // Taller terminals grow the layers box past the old 7-row cap.
        let wide = compute_layout_mode(Rect::new(0, 0, 120, 40), 3, 0, false);
        assert_eq!(outer_of(wide.layer_rows).height, 10);
        assert_eq!(outer_of(wide.widget_rows).height, 14);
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
