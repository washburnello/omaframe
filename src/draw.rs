//! Pure rasterization + light-weight junction logic.
//!
//! Port of the drawing geometry from `client/draw/box.ts`,
//! `client/draw/line.ts`, `client/draw/utils.ts`, plus junction handling from
//! `client/characters.ts` and `client/snap.ts` (behavior only, not code).
//!
//! Manager rulings (see `docs/decisions.md`) applied here:
//!
//! - **Light-only junctions.** Only the light set
//!   (`─ │ ┌ ┐ └ ┘ ├ ┤ ┬ ┴ ┼`) auto-connects. Styled boxes
//!   (heavy/double/rounded/ascii) are draw-only and never merge; arrows and
//!   text never participate.
//! - **No 45° routing.** Lines are axis-aligned or single-bend polylines;
//!   `╱ ╲ ╳` stay pencil-only.
//! - **Slope-picked oval.** Ellipse outline cells are `─` where the tangent is
//!   more horizontal (`|dy/dx| < 1`) and `│` elsewhere (ties go vertical); no
//!   corners, no snap.
//! - **Pencil raw.** [`paint_cells`] writes exactly what it is given; any
//!   junction fix-up happens later via [`snap_patch`].
//!
//! All `draw_*` builders are pure: they return an outline/patch [`Layer`]
//! without touching the [`Document`]. The TUI commits via
//! `History::commit_layer` (one gesture = one undo entry; empty patch = no
//! entry). [`snap_patch`] folds junction auto-connect + 2-pass normalization
//! into a scratch layer in place.
//!
//! Default colors: `draw_box` / `draw_line` / `draw_ellipse` emit cells with
//! `fg = draw_fg()` (the live `"foreground"` theme variable) and `bg = None`
//! (transparent background). The caller (pots/tools) recolors by rewriting
//! the patch cells before commit; [`snap_patch`] preserves each cell's
//! existing colors when it re-glyphs. [`paint_cells`] uses the
//! caller-supplied `fg`/`bg` verbatim, except that transparent spellings
//! (`""`, `" "`, `"\0"`) become [`Cell::erased`].

use std::collections::HashSet;

use crate::model::{Cell, Document, Layer, PaintColor, Rect, is_transparent_ch, width_of};

/// Default foreground for `draw_*` builders (the live theme foreground).
pub fn draw_fg() -> PaintColor {
    PaintColor::theme("foreground")
}
/// Default background for `draw_*` builders (transparent).
pub const DRAW_BG: Option<PaintColor> = None;

/// Largest per-axis span (in cells) that the rasterizers in this module will
/// emit. [`draw_box`], [`rect_cells`], [`ellipse_cells`] and [`draw_ellipse`]
/// iterate a rect's rows/columns, so a pathologically huge (but valid) rect
/// like `Rect::new(0, 0, 4_000_000, 3)` is refused instead of looping millions
/// of times. The span is measured after saturation to the `i32` grid, so a
/// rect pinned at the coordinate extremes with a huge size still rasterizes
/// its small clamped footprint.
pub const MAX_SHAPE_SPAN: u32 = 1_000_000;

/// Effective per-axis span of `origin..origin+size-1` after saturation.
fn effective_span(origin: i32, size: u32) -> u32 {
    let far = saturated_far(origin, size) as i64;
    (far - origin as i64 + 1).clamp(0, u32::MAX as i64) as u32
}

/// True when both axes of `r` fit within [`MAX_SHAPE_SPAN`] after saturation,
/// i.e. rasterizing it is bounded work.
fn within_shape_span(r: &Rect) -> bool {
    effective_span(r.x, r.w) <= MAX_SHAPE_SPAN && effective_span(r.y, r.h) <= MAX_SHAPE_SPAN
}

/// Outline style for [`draw_box`].
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum BoxStyle {
    Light,
    Heavy,
    Double,
    Rounded,
    Ascii,
}

fn box_chars(style: BoxStyle) -> (&'static str, &'static str, [&'static str; 4]) {
    match style {
        BoxStyle::Light => ("─", "│", ["┌", "┐", "┘", "└"]),
        BoxStyle::Heavy => ("━", "┃", ["┏", "┓", "┛", "┗"]),
        BoxStyle::Double => ("═", "║", ["╔", "╗", "╝", "╚"]),
        BoxStyle::Rounded => ("─", "│", ["╭", "╮", "╯", "╰"]),
        BoxStyle::Ascii => ("-", "|", ["+", "+", "+", "+"]),
    }
}

/// Inclusive far edge of a rect side (`origin + size - 1`) saturated to the
/// `i32` range.
///
/// `Rect` origins are `i32` (always in range); only `origin + size` can
/// overflow, so the saturated edge never inverts the range by itself.
/// Callers iterate in `i64` and cast back — every yielded coordinate is a
/// valid `i32`, never a wrapped value. Rects pinned at `i32::MAX` with a
/// huge size simply clamp to the boundary instead of wrapping around the
/// grid.
fn saturated_far(origin: i32, size: u32) -> i32 {
    (origin as i64 + size as i64 - 1).clamp(i32::MIN as i64, i32::MAX as i64) as i32
}

/// Draw a box outline patch for a normalized [`Rect`].
///
/// Mirrors `client/draw/box.ts`: horizontal edges when `w > 1`, vertical
/// edges when `h > 1`, corners only when both exceed 1 (corners overwrite
/// edges, so 2×2 is four corners). Degenerate cases per tools-spec §2:
///
/// - 1×1 (or empty) → empty [`Layer`] (commit is a no-op, no undo entry).
/// - N×1 → single row of the horizontal edge char, no corners.
/// - 1×N → single column of the vertical edge char, no corners.
///
/// No snap pass here; the caller runs [`snap_patch`] afterwards.
pub fn draw_box(r: Rect, style: BoxStyle) -> Layer {
    let mut out = Layer::new();
    if r.w == 0 || r.h == 0 {
        return out;
    }
    if !within_shape_span(&r) {
        return out;
    }
    if r.w == 1 && r.h == 1 {
        return out;
    }
    let (hch, vch, corners) = box_chars(style);
    // i64 iteration with a saturated far edge: extreme coords clamp to the
    // i32 range instead of wrapping; every emitted coordinate fits in i32.
    let left = r.x as i64;
    let top = r.y as i64;
    let right = saturated_far(r.x, r.w) as i64;
    let bottom = saturated_far(r.y, r.h) as i64;
    if r.w > 1 {
        for x in left..=right {
            out.set(x as i32, top as i32, Cell::new(hch, draw_fg(), None));
            // Avoid double-insert when h == 1 (single row).
            if bottom != top {
                out.set(x as i32, bottom as i32, Cell::new(hch, draw_fg(), None));
            }
        }
    }
    if r.h > 1 {
        for y in top..=bottom {
            out.set(left as i32, y as i32, Cell::new(vch, draw_fg(), None));
            if right != left {
                out.set(right as i32, y as i32, Cell::new(vch, draw_fg(), None));
            }
        }
    }
    if r.w > 1 && r.h > 1 {
        out.set(
            left as i32,
            top as i32,
            Cell::new(corners[0], draw_fg(), None),
        );
        out.set(
            right as i32,
            top as i32,
            Cell::new(corners[1], draw_fg(), None),
        );
        out.set(
            right as i32,
            bottom as i32,
            Cell::new(corners[2], draw_fg(), None),
        );
        out.set(
            left as i32,
            bottom as i32,
            Cell::new(corners[3], draw_fg(), None),
        );
    }
    out
}

/// Corner glyph for a single-bend polyline (tools-spec §3.1).
///
/// `dx = end.x - start.x`, `dy = end.y - start.y`. Returns the glyph whose
/// two arms point back at `start` and `end`. Degenerate (straight) inputs
/// return the straight glyph (`─` for horizontal, `│` for vertical,
/// including the zero-length dot → `│` per §3.5).
pub fn line_corner_for(horiz_first: bool, dx: i32, dy: i32) -> &'static str {
    if dx == 0 && dy == 0 {
        return "│";
    }
    if dx == 0 {
        return "│";
    }
    if dy == 0 {
        return "─";
    }
    if horiz_first {
        match (dx > 0, dy > 0) {
            (true, true) => "┐",
            (true, false) => "┘",
            (false, true) => "┌",
            (false, false) => "└",
        }
    } else {
        match (dy > 0, dx > 0) {
            (true, true) => "└",
            (true, false) => "┘",
            (false, true) => "┌",
            (false, false) => "┐",
        }
    }
}

fn draw_straight_into(out: &mut Layer, x0: i32, y0: i32, x1: i32, y1: i32) {
    if x0 == x1 {
        let (top, bottom) = (y0.min(y1), y0.max(y1));
        for y in top..=bottom {
            out.set(x0, y, Cell::new("│", draw_fg(), None));
        }
    } else if y0 == y1 {
        let (left, right) = (x0.min(x1), x0.max(x1));
        for x in left..=right {
            out.set(x, y0, Cell::new("─", draw_fg(), None));
        }
    }
    // Non-axis-aligned pairs never reach here (legs always share an axis).
}

/// Draw a light-weight polyline patch (tools-spec §3.1, no snap).
///
/// - Axis-aligned (or zero-length): straight run of `─`/`│`. Zero-length
///   yields a single `│` (spec §3.5; differs from the TS double-`if` which
///   would overwrite with `─` — spec wins).
/// - Otherwise: single-bend polyline via `(x1, y0)` when `horizontal_first`,
///   else `(x0, y1)`; legs drawn straight, bend set per [`line_corner_for`].
/// - No arrowheads, no endpoint connect/disconnect, no snap — the caller
///   runs [`snap_patch`] (endpoint normalization lives there via the
///   2-pass pass, matching `snap.ts` + `line.ts:94-117` effects for plain
///   lines).
pub fn draw_line(x0: i32, y0: i32, x1: i32, y1: i32, horizontal_first: bool) -> Layer {
    let mut out = Layer::new();
    if x0 == x1 || y0 == y1 {
        // Covers the zero-length dot (x-equal arm wins → single │).
        draw_straight_into(&mut out, x0, y0, x1, y1);
        return out;
    }
    let (bx, by) = if horizontal_first {
        (x1, y0)
    } else {
        (x0, y1)
    };
    draw_straight_into(&mut out, x0, y0, bx, by);
    draw_straight_into(&mut out, bx, by, x1, y1);
    let corner = line_corner_for(horizontal_first, x1 - x0, y1 - y0);
    out.set(bx, by, Cell::new(corner, draw_fg(), None));
    out
}

// --- Ellipse helpers --------------------------------------------------------

/// Record one midpoint-ellipse point unless it falls outside the box.
fn plot_offset(pts: &mut HashSet<(i32, i32)>, left: i32, top: i32, a: i128, b: i128, x: i128, y: i128) {
    if (0..=a).contains(&x) && (0..=b).contains(&y) {
        pts.insert((left + x as i32, top + y as i32));
    }
}

/// Outline coordinates for a plain rectangle for the Rect tool. Returns the
/// perimeter cells of a normalized [`Rect`] to paint with the caller's
/// pencil char instead of a fixed glyph set like [`draw_box`]. Degenerate
/// inputs yield just the single cell, row, or column, and empty rects
/// yield no cells.
pub fn rect_cells(r: Rect) -> Vec<(i32, i32)> {
    if r.w == 0 || r.h == 0 {
        return Vec::new();
    }
    if !within_shape_span(&r) {
        return Vec::new();
    }
    let left = r.x as i64;
    let top = r.y as i64;
    let right = saturated_far(r.x, r.w) as i64;
    let bottom = saturated_far(r.y, r.h) as i64;
    let mut pts: HashSet<(i32, i32)> = HashSet::new();
    if r.w > 1 {
        for x in left..=right {
            pts.insert((x as i32, top as i32));
            if bottom != top {
                pts.insert((x as i32, bottom as i32));
            }
        }
    } else if r.h == 1 {
        pts.insert((left as i32, top as i32));
    }
    if r.h > 1 {
        for y in top..=bottom {
            pts.insert((left as i32, y as i32));
            if right != left {
                pts.insert((right as i32, y as i32));
            }
        }
    } else if r.w == 1 {
        pts.insert((left as i32, top as i32));
    }
    let mut out: Vec<(i32, i32)> = pts.into_iter().collect();
    out.sort();
    out
}

/// Ellipse outline coordinates for a normalized [`Rect`] (tools-spec §5): the
/// integer midpoint ellipse over the bounding box, plotted in four quadrants
/// and deduped, without glyph assignment.
///
/// Offsets run in cell steps from the box edges, so even and odd dimensions
/// both land on cells symmetrically (even spans get the 2-cell flat at each
/// extreme). Degenerate cases mirror the box convention: 1×1 → the single
/// cell; 1×N → the column; N×1 → the row. The pinned minimum rings are 2×2
/// (four cells) and 3×3 (all eight border cells). [`draw_ellipse`] assigns
/// slope-picked `─`/`│`; the Oval tool paints these with the pencil char via
/// [`paint_cells`].
pub fn ellipse_cells(r: Rect) -> Vec<(i32, i32)> {
    if r.w == 0 || r.h == 0 {
        return Vec::new();
    }
    if !within_shape_span(&r) {
        return Vec::new();
    }
    let left = r.x;
    let top = r.y;
    // Saturated (no i32 wrap on huge rects; see `saturated_far`).
    let right = saturated_far(r.x, r.w);
    let bottom = saturated_far(r.y, r.h);
    if left == right && top == bottom {
        return vec![(left, top)];
    }
    if left == right {
        return (top..=bottom).map(|y| (left, y)).collect();
    }
    if top == bottom {
        return (left..=right).map(|x| (x, top)).collect();
    }
    let a = (right as i64 - left as i64) as i128;
    let b = (bottom as i64 - top as i64) as i128;

    let mut pts: HashSet<(i32, i32)> = HashSet::new();
    if a == 1 && b == 1 {
        for (x, y) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
            plot_offset(&mut pts, left, top, a, b, x, y);
        }
    } else if a == 2 && b == 2 {
        for (x, y) in [
            (0, 0), (1, 0), (2, 0),
            (0, 1), /* center stays empty */ (2, 1),
            (0, 2), (1, 2), (2, 2),
        ] {
            plot_offset(&mut pts, left, top, a, b, x, y);
        }
    } else {
        // Integer midpoint ellipse (Zingl's bounding-box form): quadrant
        // points stepped from the four edge midpoints. i128 accumulators so a
        // span near MAX_SHAPE_SPAN cannot overflow the squared terms.
        let (mut x0, mut x1) = (0i128, a);
        let (mut y0, mut y1) = ((b + 1) / 2, ((b + 1) / 2) - (b & 1));
        // Step increments cross over: x steps scale with b², y steps with a².
        let step_y = 8 * a * a;
        let step_x = 8 * b * b;
        let mut dx = 4 * (1 - a) * b * b;
        let mut dy = 4 * ((b & 1) + 1) * a * a;
        let mut err = dx + dy + (b & 1) * a * a;
        loop {
            plot_offset(&mut pts, left, top, a, b, x1, y0);
            plot_offset(&mut pts, left, top, a, b, x0, y0);
            plot_offset(&mut pts, left, top, a, b, x0, y1);
            plot_offset(&mut pts, left, top, a, b, x1, y1);
            let e2 = 2 * err;
            if e2 >= dx {
                x0 += 1;
                x1 -= 1;
                dx += step_x;
                err += dx;
            }
            if e2 <= dy {
                y0 += 1;
                y1 -= 1;
                dy += step_y;
                err += dy;
            }
            if x0 > x1 {
                break;
            }
        }
        // Flat ellipses stop early on the long axis; finish the tips row by
        // row so no edge row is left out.
        while y0 - y1 <= b {
            plot_offset(&mut pts, left, top, a, b, x0 - 1, y0);
            plot_offset(&mut pts, left, top, a, b, x1 + 1, y0);
            plot_offset(&mut pts, left, top, a, b, x0 - 1, y1);
            plot_offset(&mut pts, left, top, a, b, x1 + 1, y1);
            y0 += 1;
            y1 -= 1;
        }
    }

    let mut out: Vec<(i32, i32)> = pts.into_iter().collect();
    out.sort();
    out
}

/// Draw an oval outline patch for a normalized [`Rect`] (tools-spec §5).
///
/// - 0-size → empty. 1×1 → single `─` (line-dot convention, §5 step 2).
/// - 1-wide column → vertical `│` run; 1-high row → horizontal `─` run.
/// - Otherwise the midpoint outline from [`ellipse_cells`], glyph-picked by
///   local slope: `|dy/dx| < 1` → `─`, else `│` (axis extremes fall out; ties
///   go vertical). The pinned minimum rings (2×2, 3×3) draw their edges `─`
///   and their flanks `│`. No corners, no snap.
pub fn draw_ellipse(r: Rect) -> Layer {
    let mut out = Layer::new();
    if r.w == 0 || r.h == 0 {
        return out;
    }
    if !within_shape_span(&r) {
        return out;
    }
    // w/h >= 1 here.
    if r.w == 1 && r.h == 1 {
        out.set(r.x, r.y, Cell::new("─", draw_fg(), None));
        return out;
    }
    if r.w == 1 {
        let bottom = saturated_far(r.y, r.h) as i64;
        for y in r.y as i64..=bottom {
            out.set(r.x, y as i32, Cell::new("│", draw_fg(), None));
        }
        return out;
    }
    if r.h == 1 {
        let right = saturated_far(r.x, r.w) as i64;
        for x in r.x as i64..=right {
            out.set(x as i32, r.y, Cell::new("─", draw_fg(), None));
        }
        return out;
    }

    let right = saturated_far(r.x, r.w);
    let bottom = saturated_far(r.y, r.h);
    let cx = (r.x as f64 + right as f64) / 2.0;
    let cy = (r.y as f64 + bottom as f64) / 2.0;
    let rx = (right as f64 - r.x as f64) / 2.0;
    let ry = (bottom as f64 - r.y as f64) / 2.0;
    debug_assert!(rx > 0.0 && ry > 0.0);
    let span_w = right as i64 - r.x as i64 + 1;
    let span_h = bottom as i64 - r.y as i64 + 1;
    let ring2 = span_w == 2 && span_h == 2;
    let ring3 = span_w == 3 && span_h == 3;

    for (x, y) in ellipse_cells(r) {
        let adx = (x as f64 - cx).abs();
        let ady = (y as f64 - cy).abs();
        let ch = if ring2 {
            // Smallest ring: four cells, all horizontal (tools-spec §5).
            "─"
        } else if ring3 {
            // No cell reads as a slope here; edges horizontal, flanks vertical.
            if ady == 0.0 { "│" } else { "─" }
        } else {
            // |dy/dx| = (ry²·|x-cx|) / (rx²·|y-cy|); INF on the equator.
            let slope = if ady == 0.0 {
                f64::INFINITY
            } else {
                (ry * ry * adx) / (rx * rx * ady)
            };
            if slope < 1.0 { "─" } else { "│" }
        };
        out.set(x, y, Cell::new(ch, draw_fg(), None));
    }
    out
}

/// Build a pencil patch: one cell per coord with `ch`/`fg`/`bg`.
///
/// Raw semantics (decisions Q7): no junction pass, no normalization — even
/// box-drawing chars are stored verbatim. Transparent spellings (`""`,
/// `" "`, `"\0"`) and zero-width strings (e.g. lone combining marks) become
/// [`Cell::erased`] (eraser dabs), matching the loader's rule in
/// `model.rs` (`is_transparent_ch` or `width == 0`); everything else is
/// `Cell::new(ch, fg, bg)`.
pub fn paint_cells(
    cells: &[(i32, i32)],
    ch: &str,
    fg: PaintColor,
    bg: Option<PaintColor>,
) -> Layer {
    let mut out = Layer::new();
    let erased = is_transparent_ch(ch) || width_of(ch) == 0;
    for (x, y) in cells.iter().copied() {
        if erased {
            out.set(x, y, Cell::erased());
        } else {
            out.set(x, y, Cell::new(ch, fg.clone(), bg.clone()));
        }
    }
    out
}

// --- Junction tables (light set only) ---------------------------------------

const UP: (i32, i32) = (0, -1);
const DOWN: (i32, i32) = (0, 1);
const LEFT: (i32, i32) = (-1, 0);
const RIGHT: (i32, i32) = (1, 0);
const ALL_DIRS: [(i32, i32); 4] = [UP, DOWN, LEFT, RIGHT];

fn opposite(d: (i32, i32)) -> (i32, i32) {
    (-d.0, -d.1)
}

/// True for the 11 light box/junction glyphs. Styled (heavy/double/rounded/
/// ascii), arrows, and text never auto-junction (decisions Q1).
pub fn is_light_box(ch: &str) -> bool {
    matches!(
        ch,
        "─" | "│" | "┌" | "┐" | "┘" | "└" | "┬" | "┴" | "┤" | "├" | "┼"
    )
}

pub(crate) fn connects(ch: &str, dir: (i32, i32)) -> bool {
    match ch {
        "─" => dir == LEFT || dir == RIGHT,
        "│" => dir == UP || dir == DOWN,
        "┌" => dir == DOWN || dir == RIGHT,
        "┐" => dir == DOWN || dir == LEFT,
        "┘" => dir == UP || dir == LEFT,
        "└" => dir == UP || dir == RIGHT,
        "┬" => dir == DOWN || dir == LEFT || dir == RIGHT,
        "┴" => dir == UP || dir == LEFT || dir == RIGHT,
        "┤" => dir == UP || dir == DOWN || dir == LEFT,
        "├" => dir == UP || dir == DOWN || dir == RIGHT,
        "┼" => true,
        _ => false,
    }
}

fn connectable(ch: &str, _dir: (i32, i32)) -> bool {
    // Light set accepts from all four sides (characters.ts); anything else
    // (arrows/text/styled) is not connectable here.
    is_light_box(ch)
}

pub(crate) fn connect(ch: &str, dir: (i32, i32)) -> String {
    if connects(ch, dir) {
        return ch.to_string();
    }
    if dir == UP {
        match ch {
            "─" => "┴".to_string(),
            "┌" => "├".to_string(),
            "┐" => "┤".to_string(),
            "┬" => "┼".to_string(),
            _ => ch.to_string(),
        }
    } else if dir == DOWN {
        match ch {
            "─" => "┬".to_string(),
            "└" => "├".to_string(),
            "┘" => "┤".to_string(),
            "┴" => "┼".to_string(),
            _ => ch.to_string(),
        }
    } else if dir == LEFT {
        match ch {
            "│" => "┤".to_string(),
            "┌" => "┬".to_string(),
            "└" => "┴".to_string(),
            "├" => "┼".to_string(),
            _ => ch.to_string(),
        }
    } else if dir == RIGHT {
        match ch {
            "│" => "├".to_string(),
            "┐" => "┬".to_string(),
            "┘" => "┴".to_string(),
            "┤" => "┼".to_string(),
            _ => ch.to_string(),
        }
    } else {
        ch.to_string()
    }
}

pub(crate) fn disconnect(ch: &str, dir: (i32, i32)) -> String {
    if !connects(ch, dir) {
        return ch.to_string();
    }
    if dir == UP {
        match ch {
            "┴" => "─".to_string(),
            "├" => "┌".to_string(),
            "┤" => "┐".to_string(),
            "┼" => "┬".to_string(),
            _ => ch.to_string(),
        }
    } else if dir == DOWN {
        match ch {
            "┬" => "─".to_string(),
            "├" => "└".to_string(),
            "┤" => "┘".to_string(),
            "┼" => "┴".to_string(),
            _ => ch.to_string(),
        }
    } else if dir == LEFT {
        match ch {
            "┤" => "│".to_string(),
            "┬" => "┌".to_string(),
            "┴" => "└".to_string(),
            "┼" => "├".to_string(),
            _ => ch.to_string(),
        }
    } else if dir == RIGHT {
        match ch {
            "├" => "│".to_string(),
            "┬" => "┐".to_string(),
            "┴" => "┘".to_string(),
            "┼" => "┤".to_string(),
            _ => ch.to_string(),
        }
    } else {
        ch.to_string()
    }
}

/// Glyph connecting exactly `dirs` (order-free), or `None` when no clean
/// light glyph exists (empty / singleton sets, e.g. isolated stubs).
pub(crate) fn connection_glyph(
    up: bool,
    down: bool,
    left: bool,
    right: bool,
) -> Option<&'static str> {
    match (up, down, left, right) {
        (false, true, false, true) => Some("┌"),
        (false, true, true, false) => Some("┐"),
        (true, false, true, false) => Some("┘"),
        (true, false, false, true) => Some("└"),
        (false, false, true, true) => Some("─"),
        (true, true, false, false) => Some("│"),
        (false, true, true, true) => Some("┬"),
        (true, false, true, true) => Some("┴"),
        (true, true, true, false) => Some("┤"),
        (true, true, false, true) => Some("├"),
        (true, true, true, true) => Some("┼"),
        _ => None,
    }
}

/// Mutual-connection directions of the committed light-box cell at
/// `(x, y)`: a direction counts when the neighbour is a light-box cell
/// that connects back AND this cell connects toward it (mirrors the
/// `snap_patch` connect rule). Empty for non-line cells.
fn mutual_dirs(layer: &Layer, x: i32, y: i32) -> Vec<(i32, i32)> {
    let Some(cell) = layer.get(x, y) else {
        return Vec::new();
    };
    if !is_light_box(&cell.ch) {
        return Vec::new();
    }
    let mut out = Vec::new();
    for d in ALL_DIRS {
        let (ax, ay) = (x.saturating_add(d.0), y.saturating_add(d.1));
        let Some(adj) = layer.get(ax, ay) else {
            continue;
        };
        if !is_light_box(&adj.ch) {
            continue;
        }
        if connects(&cell.ch, d) && connects(&adj.ch, opposite(d)) {
            out.push(d);
        }
    }
    out
}

/// Line endpoint at `(x, y)` in `doc` layer `layer_idx`: `Some((tip,
/// anchor))` when the committed cell is a light-box cell with exactly one
/// mutual connection (a draggable tip; `anchor` is the neighbour to redraw
/// from). `None` for junctions, isolated stubs, text, arrows, and styled
/// cells. Out-of-range layers yield `None`.
///
/// Corner-tip behavior: a corner glyph (e.g. `┌` joining a right arm and a
/// down arm) has *two* mutual connections, so it is NOT an endpoint — it
/// reads as a bend, not a draggable tip. Only straight runs (`─`/`│`) and
/// T/cross downgrades with a single live neighbour qualify.
pub fn line_endpoint(
    doc: &Document,
    layer_idx: usize,
    x: i32,
    y: i32,
) -> Option<((i32, i32), (i32, i32))> {
    if layer_idx >= doc.layers.len() {
        return None;
    }
    let dirs = mutual_dirs(doc.layers[layer_idx].cel(0), x, y);
    if dirs.len() == 1 {
        let d = dirs[0];
        Some(((x, y), (x.saturating_add(d.0), y.saturating_add(d.1))))
    } else {
        None
    }
}
///
/// Port of `client/snap.ts` restricted to the light set:
///
/// 1. **Connect pass.** Each light scratch cell gains connections toward
///    light committed neighbours that point back (and vice versa), skipping
///    scratch-to-scratch adjacency. Colors preserved per cell.
/// 2. **Unsnap pass.** Neighbours of deleted (transparent-marker) scratch
///    cells lose the connection facing the deletion.
/// 3. **Two normalization passes.** Every touched cell + its neighbours is
///    re-glyphed to exactly the neighbour set that connects back
///    (`connection_glyph`); arrows/text/styled cells are never rewritten.
///
/// **2-pass 1-ring limit (matches TS `snap.ts`).** Normalization only visits
/// the scratch cells plus their immediate (1-ring) neighbours, and runs
/// exactly 2 passes. A junction chain extending 2+ cells past the patch edge
/// therefore may not fully settle in one stroke — e.g. a stale corner glyph
/// two cells away keeps its shape until a later stroke touches it. This is
/// intended single-gesture locality, not a bug (see
/// `snap_two_pass_one_ring_limit` test).
///
/// `layer_idx` selects the committed layer to snap against (active layer;
/// other layers show through but never junction). Out-of-range `layer_idx`
/// is a no-op. Like TS, this mutates via an accumulating buffer then
/// `set_from`s it into `scratch`.
///
/// **Moved-box cells are NOT normalized**: the caller passes only
/// connector/scratch cells (cf. `snap(..., protect=movedBoxCells)` in
/// tools-spec §9.5). This function normalizes everything it is given.
pub fn snap_patch(doc: &Document, layer_idx: usize, scratch: &mut Layer) {
    if layer_idx >= doc.layers.len() {
        return;
    }
    snap_patch_with(doc.layers[layer_idx].cel(0), scratch);
}

/// [`snap_patch`] against an explicit committed view (a layer's cel, or an
/// object's interior resolved to document coordinates).
pub fn snap_patch_with(committed: &Layer, scratch: &mut Layer) {
    // Snapshot scratch keys (raw, markers included) — we mutate at the end.
    let raw_keys: Vec<(i32, i32)> = scratch.keys().collect();
    if raw_keys.is_empty() {
        return;
    }
    let raw_set: HashSet<(i32, i32)> = raw_keys.iter().copied().collect();

    let mut extra = Layer::new();

    // Helper: accumulated scratch value (extra overrides scratch).
    let scratch_cur = |x: i32, y: i32, scratch: &Layer, extra: &Layer| -> Option<Cell> {
        if let Some(c) = extra.get(x, y) {
            Some(c)
        } else {
            scratch.get(x, y)
        }
    };

    // ---- Pass 1: connect -------------------------------------------------
    for (x, y) in &raw_keys {
        let Some(scell) = scratch.get(*x, *y) else {
            continue; // deletion marker → handled in pass 2
        };
        if !is_light_box(&scell.ch) {
            continue;
        }
        for d in ALL_DIRS {
            let (ax, ay) = (x.saturating_add(d.0), y.saturating_add(d.1));
            if raw_set.contains(&(ax, ay)) {
                continue; // never snap to other scratch cells
            }
            let Some(adj) = committed.get(ax, ay) else {
                continue;
            };
            if !is_light_box(&adj.ch) {
                continue;
            }
            let opp = opposite(d);
            // Scratch gains d when the neighbour points back.
            if connects(&adj.ch, opp) && !connects(&scell.ch, d) && connectable(&scell.ch, d)
            {
                let cur = scratch_cur(*x, *y, scratch, &extra).unwrap_or_else(|| scell.clone());
                let ng = connect(&cur.ch, d);
                extra.set(*x, *y, Cell::new(ng, cur.fg, cur.bg));
            }
            // Neighbour gains opp when scratch points at it.
            let cur_adj = extra.get(ax, ay).unwrap_or(adj.clone());
            if connects(&scell.ch, d)
                && !connects(&cur_adj.ch, opp)
                && connectable(&cur_adj.ch, opp)
            {
                let ng = connect(&cur_adj.ch, opp);
                extra.set(ax, ay, Cell::new(ng, cur_adj.fg, cur_adj.bg));
            }
        }
    }

    // ---- Pass 2: unsnap deletions ----------------------------------------
    {
        // Raw transparent keys in scratch.
        let mut deleted: Vec<(i32, i32)> = Vec::new();
        for (k, cell) in scratch.entries() {
            if cell.is_transparent() {
                deleted.push(k);
            }
        }
        for (x, y) in deleted {
            for d in ALL_DIRS {
                // Saturating: a deletion at the i32 edge must not wrap.
                let (ax, ay) = (x.saturating_add(d.0), y.saturating_add(d.1));
                if raw_set.contains(&(ax, ay)) {
                    continue;
                }
                let Some(adj) = committed.get(ax, ay) else {
                    continue;
                };
                if !is_light_box(&adj.ch) {
                    continue;
                }
                let cur_adj = extra.get(ax, ay).unwrap_or(adj);
                let opp = opposite(d);
                if connects(&cur_adj.ch, opp) {
                    let ng = disconnect(&cur_adj.ch, opp);
                    // disconnect() returns the original spelling when no
                    // clean downgrade exists (e.g. ─ losing LEFT stays ─);
                    // still write it only when it actually changed so the
                    // patch stays minimal.
                    if ng != cur_adj.ch {
                        extra.set(ax, ay, Cell::new(ng, cur_adj.fg, cur_adj.bg));
                    }
                }
            }
        }
    }

    // ---- Pass 3: two-pass normalization ----------------------------------
    // stateAt(pos): extra > scratch (markers = deleted = None) > committed.
    let state_at = |x: i32, y: i32, scratch: &Layer, extra: &Layer, committed: &Layer| -> Option<Cell> {
        if let Some(c) = extra.get(x, y) {
            return Some(c);
        }
        if raw_set.contains(&(x, y)) {
            return scratch.get(x, y); // None for deletion markers
        }
        committed.get(x, y)
    };

    let mut candidates: HashSet<(i32, i32)> = HashSet::new();
    for (x, y) in &raw_keys {
        candidates.insert((*x, *y));
        for d in ALL_DIRS {
            candidates.insert((x.saturating_add(d.0), y.saturating_add(d.1)));
        }
    }

    for _ in 0..2 {
        // Snapshot candidate list for deterministic iteration.
        let mut order: Vec<(i32, i32)> = candidates.iter().copied().collect();
        order.sort_unstable();
        // Buffer this pass's writes so intra-pass reads see a stable view
        // except via `extra` accumulation like TS (TS reads `layer` live).
        // We write live into `extra` to match TS exactly.
        for (x, y) in order {
            let Some(cur) = state_at(x, y, scratch, &extra, committed) else {
                continue;
            };
            if !is_light_box(&cur.ch) {
                continue; // never arrows/text/styled
            }
            let mut up = false;
            let mut down = false;
            let mut left = false;
            let mut right = false;
            for d in ALL_DIRS {
                let (nx, ny) = (x.saturating_add(d.0), y.saturating_add(d.1));
                if let Some(n) = state_at(nx, ny, scratch, &extra, committed) {
                    if is_light_box(&n.ch) && connects(&n.ch, opposite(d)) {
                        match d {
                            UP => up = true,
                            DOWN => down = true,
                            LEFT => left = true,
                            _ => right = true,
                        }
                    }
                }
            }
            if let Some(g) = connection_glyph(up, down, left, right) {
                if g != cur.ch {
                    extra.set(x, y, Cell::new(g, cur.fg, cur.bg));
                }
            }
        }
    }

    scratch.set_from(&extra);
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;
    use crate::model::{Document, History, Sel};

    fn ch(layer: &Layer, x: i32, y: i32) -> Option<String> {
        layer.get(x, y).map(|c| c.ch.clone())
    }

    /// Theme variable for an ANSI slot, for legible test colours.
    fn paint(slot: u8) -> PaintColor {
        PaintColor::theme(crate::theme::name_for_slot(slot).expect("slot 0-15"))
    }

    fn commit_scratch(doc: &mut Document, hist: &mut History, scratch: &Layer) -> bool {
        hist.commit(doc, scratch)
    }

    fn committed_doc(cells: &[((i32, i32), &str)]) -> Document {
        let mut doc = Document::new("t", 80, 24);
        let mut patch = Layer::new();
        for ((x, y), ch) in cells {
            patch.set(*x, *y, Cell::new(*ch, draw_fg(), DRAW_BG.clone()));
        }
        let mut hist = History::new();
        hist.commit_layer(&mut doc, 0, &patch, Sel::None);
        doc
    }

    #[test]
    fn line_endpoint_detects_tips_not_junctions() {
        // L-shape: (0,0)──(2,0) with leg down to (2,2). Tips at (0,0)
        // (anchor (1,0)) and (2,2) (anchor (2,1)); corner + middle are not.
        let doc = committed_doc(&[
            ((0, 0), "─"),
            ((1, 0), "─"),
            ((2, 0), "┐"),
            ((2, 1), "│"),
            ((2, 2), "│"),
        ]);
        // Note: (2,2) │ has only an UP mutual connection → endpoint.
        assert_eq!(
            line_endpoint(&doc, 0, 0, 0),
            Some(((0, 0), (1, 0)))
        );
        assert_eq!(
            line_endpoint(&doc, 0, 2, 2),
            Some(((2, 2), (2, 1)))
        );
        assert_eq!(line_endpoint(&doc, 0, 2, 0), None, "corner");
        assert_eq!(line_endpoint(&doc, 0, 1, 0), None, "middle");
        assert_eq!(line_endpoint(&doc, 0, 9, 9), None, "empty");
        // Text and arrows never qualify.
        let doc = committed_doc(&[((0, 0), "x"), ((5, 5), "►")]);
        assert_eq!(line_endpoint(&doc, 0, 0, 0), None);
        assert_eq!(line_endpoint(&doc, 0, 5, 5), None);
        // Out-of-range layer.
        assert_eq!(line_endpoint(&doc, 9, 0, 0), None);
    }

    #[test]
    fn box_1x1_is_empty() {
        for style in [
            BoxStyle::Light,
            BoxStyle::Heavy,
            BoxStyle::Double,
            BoxStyle::Rounded,
            BoxStyle::Ascii,
        ] {
            let l = draw_box(Rect::new(5, 5, 1, 1), style);
            assert!(l.is_empty(), "1x1 {style:?} must be empty");
        }
        assert!(draw_box(Rect::new(0, 0, 0, 3), BoxStyle::Light).is_empty());
        assert!(draw_box(Rect::new(0, 0, 3, 0), BoxStyle::Light).is_empty());
    }

    #[test]
    fn box_1wide_rows_are_bare() {
        let row = draw_box(Rect::new(0, 0, 4, 1), BoxStyle::Light);
        assert_eq!(row.len(), 4);
        for x in 0..4 {
            assert_eq!(ch(&row, x, 0).as_deref(), Some("─"), "x={x}");
        }
        let col = draw_box(Rect::new(2, 2, 1, 3), BoxStyle::Light);
        assert_eq!(col.len(), 3);
        for y in 2..5 {
            assert_eq!(ch(&col, 2, y).as_deref(), Some("│"), "y={y}");
        }
        // 2x2 = four corners only.
        let tiny = draw_box(Rect::new(0, 0, 2, 2), BoxStyle::Light);
        assert_eq!(ch(&tiny, 0, 0).as_deref(), Some("┌"));
        assert_eq!(ch(&tiny, 1, 0).as_deref(), Some("┐"));
        assert_eq!(ch(&tiny, 1, 1).as_deref(), Some("┘"));
        assert_eq!(ch(&tiny, 0, 1).as_deref(), Some("└"));
        assert_eq!(tiny.len(), 4);
    }

    #[test]
    fn box_corners_per_style() {
        // 4x3 boxes: check TL/TR/BR/BL + edges.
        let cases: &[(BoxStyle, &str, &str, [&str; 4])] = &[
            (BoxStyle::Light, "─", "│", ["┌", "┐", "┘", "└"]),
            (BoxStyle::Heavy, "━", "┃", ["┏", "┓", "┛", "┗"]),
            (BoxStyle::Double, "═", "║", ["╔", "╗", "╝", "╚"]),
            (BoxStyle::Rounded, "─", "│", ["╭", "╮", "╯", "╰"]),
            (BoxStyle::Ascii, "-", "|", ["+", "+", "+", "+"]),
        ];
        for (style, h, v, corners) in cases {
            let b = draw_box(Rect::new(0, 0, 4, 3), *style);
            assert_eq!(ch(&b, 0, 0).as_deref(), Some(corners[0]), "{style:?} TL");
            assert_eq!(ch(&b, 3, 0).as_deref(), Some(corners[1]), "{style:?} TR");
            assert_eq!(ch(&b, 3, 2).as_deref(), Some(corners[2]), "{style:?} BR");
            assert_eq!(ch(&b, 0, 2).as_deref(), Some(corners[3]), "{style:?} BL");
            assert_eq!(ch(&b, 1, 0).as_deref(), Some(*h), "{style:?} top edge");
            assert_eq!(ch(&b, 2, 2).as_deref(), Some(*h), "{style:?} bottom edge");
            assert_eq!(ch(&b, 0, 1).as_deref(), Some(*v), "{style:?} left edge");
            assert_eq!(ch(&b, 3, 1).as_deref(), Some(*v), "{style:?} right edge");
            // Interior stays empty.
            assert_eq!(ch(&b, 1, 1), None, "{style:?} interior");
        }
    }

    #[test]
    fn line_orientations_and_corners() {
        // Horizontal.
        let h = draw_line(0, 0, 3, 0, true);
        for x in 0..=3 {
            assert_eq!(ch(&h, x, 0).as_deref(), Some("─"));
        }
        // Vertical.
        let v = draw_line(1, 1, 1, 4, false);
        for y in 1..=4 {
            assert_eq!(ch(&v, 1, y).as_deref(), Some("│"));
        }
        // Zero-length dot.
        let dot = draw_line(2, 2, 2, 2, false);
        assert_eq!(ch(&dot, 2, 2).as_deref(), Some("│"));
        assert_eq!(dot.len(), 1);

        // All 8 bend orientations (tools-spec §3.1 table).
        assert_eq!(line_corner_for(true, 2, 1), "┐");
        assert_eq!(line_corner_for(true, 2, -1), "┘");
        assert_eq!(line_corner_for(true, -2, 1), "┌");
        assert_eq!(line_corner_for(true, -2, -1), "└");
        assert_eq!(line_corner_for(false, 2, 1), "└");
        assert_eq!(line_corner_for(false, -2, 1), "┘");
        assert_eq!(line_corner_for(false, 2, -1), "┌");
        assert_eq!(line_corner_for(false, -2, -1), "┐");

        // Bend cell lands in the patch with legs attached.
        let bent = draw_line(0, 0, 2, 1, true); // bend at (2,0) → ┐
        assert_eq!(ch(&bent, 2, 0).as_deref(), Some("┐"));
        assert_eq!(ch(&bent, 0, 0).as_deref(), Some("─"));
        assert_eq!(ch(&bent, 1, 0).as_deref(), Some("─"));
        assert_eq!(ch(&bent, 2, 1).as_deref(), Some("│"));
        let bent_v = draw_line(0, 0, 2, 1, false); // bend at (0,1) → └
        assert_eq!(ch(&bent_v, 0, 1).as_deref(), Some("└"));
    }

    #[test]
    fn rect_cells_perimeter_and_degenerates() {
        // 4x3 perimeter: 2*4 + 2*3 - 4 corners double-counted.
        let r = rect_cells(Rect::new(0, 0, 4, 3));
        assert_eq!(r.len(), 10);
        assert!(r.contains(&(0, 0)) && r.contains(&(3, 0)));
        assert!(r.contains(&(0, 2)) && r.contains(&(3, 2)));
        // Interior stays empty.
        assert!(!r.contains(&(1, 1)) && !r.contains(&(2, 1)));
        // Degenerates mirror the box convention.
        assert_eq!(rect_cells(Rect::new(5, 5, 1, 1)), vec![(5, 5)]);
        assert_eq!(
            rect_cells(Rect::new(0, 0, 1, 3)),
            vec![(0, 0), (0, 1), (0, 2)]
        );
        assert_eq!(
            rect_cells(Rect::new(0, 0, 3, 1)),
            vec![(0, 0), (1, 0), (2, 0)]
        );
        assert!(rect_cells(Rect::new(0, 0, 0, 5)).is_empty());
    }

    #[test]
    fn ellipse_cells_match_draw_ellipse_keys() {
        // Degenerates.
        assert_eq!(ellipse_cells(Rect::new(3, 3, 1, 1)), vec![(3, 3)]);
        assert_eq!(
            ellipse_cells(Rect::new(0, 0, 1, 3)),
            vec![(0, 0), (0, 1), (0, 2)]
        );
        // Key-set parity with the glyph-assigned builder across sizes.
        for w in 2..=12u32 {
            for h in 2..=8u32 {
                let r = Rect::new(0, 0, w, h);
                let mut from_cells = ellipse_cells(r);
                from_cells.sort();
                let mut from_layer: Vec<(i32, i32)> =
                    draw_ellipse(r).keys().collect();
                from_layer.sort();
                assert_eq!(from_cells, from_layer, "parity w={w} h={h}");
            }
        }
    }

    #[test]
    fn ellipse_degenerates_and_symmetry() {
        // Degenerates.
        let dot = draw_ellipse(Rect::new(3, 3, 1, 1));
        assert_eq!(ch(&dot, 3, 3).as_deref(), Some("─"));
        assert_eq!(dot.len(), 1);
        let col = draw_ellipse(Rect::new(0, 0, 1, 4));
        for y in 0..4 {
            assert_eq!(ch(&col, 0, y).as_deref(), Some("│"));
        }
        let row = draw_ellipse(Rect::new(0, 0, 4, 1));
        for x in 0..4 {
            assert_eq!(ch(&row, x, 0).as_deref(), Some("─"));
        }
        // Minimum rings.
        let two = draw_ellipse(Rect::new(0, 0, 2, 2));
        assert_eq!(two.len(), 4, "2x2 ring");
        let three = draw_ellipse(Rect::new(0, 0, 3, 3));
        assert_eq!(three.len(), 8, "3x3 ring, center empty");
        assert_eq!(ch(&three, 1, 1), None);

        // Mirror symmetry for a sweep of sizes (chars included; ─/│ are
        // mirror-invariant so direct equality holds).
        for w in 1..=30u32 {
            for h in 1..=12u32 {
                let e = draw_ellipse(Rect::new(0, 0, w, h));
                if w == 1 && h == 1 {
                    continue;
                }
                let left = 0;
                let right = w as i32 - 1;
                let top = 0;
                let bottom = h as i32 - 1;
                let mut cells: HashMap<(i32, i32), String> = HashMap::new();
                for ((x, y), c) in e.entries() {
                    if c.is_transparent() {
                        continue;
                    }
                    cells.insert((x, y), c.ch.clone());
                }
                for ((x, y), c) in &cells {
                    let mx = left + right - x;
                    let my = top + bottom - y;
                    assert_eq!(
                        cells.get(&(mx, *y)),
                        Some(c),
                        "mirror-x w={w} h={h} ({x},{y})"
                    );
                    assert_eq!(
                        cells.get(&(*x, my)),
                        Some(c),
                        "mirror-y w={w} h={h} ({x},{y})"
                    );
                }
                // Outline uses only slope-picked chars, never corners.
                for c in cells.values() {
                    assert!(
                        c == "─" || c == "│",
                        "oval glyph must be ─/│, got {c:?} w={w} h={h}"
                    );
                }
            }
        }
    }

    #[test]
    fn snap_connects_t_junction() {
        // Committed horizontal run; scratch vertical leg drops onto its middle.
        let mut doc = Document::new("t", 20, 10);
        let mut hist = History::new();
        let mut base = Layer::new();
        for x in 0..=2 {
            base.set(x, 0, Cell::new("─", paint(7), None));
        }
        assert!(hist.commit_layer(&mut doc, 0, &base, Sel::None));

        let mut scratch = draw_line(1, -2, 1, 0, false);
        snap_patch(&doc, 0, &mut scratch);
        // The leg's foot + the run's middle normalize to ┴ (UP+LEFT+RIGHT).
        assert_eq!(ch(&scratch, 1, 0).as_deref(), Some("┴"));

        // Commit and verify the composed view.
        assert!(commit_scratch(&mut doc, &mut hist, &scratch));
        assert_eq!(
            doc.cell(1, 0).map(|c| c.ch.clone()).as_deref(),
            Some("┴")
        );

        // Horizontal onto vertical → ┤.
        let mut doc2 = Document::new("t2", 20, 10);
        let mut h2 = History::new();
        let mut col = Layer::new();
        for y in 0..=2 {
            col.set(0, y, Cell::new("│", paint(7), None));
        }
        assert!(h2.commit_layer(&mut doc2, 0, &col, Sel::None));
        let mut s2 = draw_line(-2, 1, 0, 1, true);
        snap_patch(&doc2, 0, &mut s2);
        // Foot of the horizontal run meets the vertical wall.
        let foot = s2.get(0, 1).map(|c| c.ch.clone());
        let wall_via_compose = {
            // s2 holds the neighbour override when the wall upgrades.
            s2.get(0, 1).map(|c| c.ch.clone())
        };
        assert!(
            foot.as_deref() == Some("┤") || wall_via_compose.as_deref() == Some("┤"),
            "expected ┤ at (0,1), got {foot:?}"
        );
    }

    #[test]
    fn snap_unsnaps_on_delete() {
        // ┼ with all four arms; erase the right arm's neighbour cell content
        // by deleting the stem cell to the right.
        let mut doc = Document::new("u", 20, 10);
        // Work explicitly on layer 0 (new docs paint into Frames/1).
        doc.set_active(0);
        let mut hist = History::new();
        let mut cross = Layer::new();
        cross.set(1, 1, Cell::new("┼", paint(7), None));
        cross.set(0, 1, Cell::new("─", paint(7), None));
        cross.set(2, 1, Cell::new("─", paint(7), None));
        cross.set(1, 0, Cell::new("│", paint(7), None));
        cross.set(1, 2, Cell::new("│", paint(7), None));
        assert!(hist.commit_layer(&mut doc, 0, &cross, Sel::None));

        // Eraser scratch deletes (2,1) (right arm).
        let mut scratch = paint_cells(&[(2, 1)], "", paint(0), None);
        snap_patch(&doc, 0, &mut scratch);
        // Neighbour (1,1) must lose RIGHT: ┼ → ┤.
        assert_eq!(ch(&scratch, 1, 1).as_deref(), Some("┤"));
        assert!(commit_scratch(&mut doc, &mut hist, &scratch));
        assert_eq!(
            doc.cell(1, 1).map(|c| c.ch.clone()).as_deref(),
            Some("┤")
        );
        assert_eq!(doc.cell(2, 1), None);
    }

    #[test]
    fn pencil_is_raw_no_normalization() {
        // paint_cells stores verbatim even when a junction would form.
        let dab = paint_cells(&[(0, 0)], "─", paint(3), None);
        assert_eq!(ch(&dab, 0, 0).as_deref(), Some("─"));
        assert_eq!(dab.get(0, 0).map(|c| (c.fg, c.bg)), Some((paint(3), None)));
        // Eraser spellings become Cell::erased markers (transparent).
        for spelling in ["", " "] {
            let e = paint_cells(&[(1, 1)], spelling, paint(0), None);
            assert_eq!(e.get(1, 1), None, "eraser {spelling:?} composes empty");
            // Raw entry exists as a deletion marker.
            assert!(!e.is_empty());
            assert!(e.keys().any(|k| k == (1, 1)));
        }
        // A pencil box char next to a line does NOT auto-junction on its own:
        // the patch holds exactly the requested cells, nothing more.
        let two = paint_cells(&[(5, 5), (6, 5)], "─", paint(7), None);
        assert_eq!(two.len(), 2);
        assert_eq!(ch(&two, 5, 5).as_deref(), Some("─"));
    }

    #[test]
    fn snap_ignores_arrows_text_and_styled() {
        let mut doc = Document::new("s", 20, 10);
        let mut hist = History::new();
        let mut base = Layer::new();
        base.set(1, 1, Cell::new("►", paint(7), None));
        base.set(3, 1, Cell::new("A", paint(7), None));
        base.set(5, 1, Cell::new("━", paint(7), None)); // heavy: no junction
        assert!(hist.commit_layer(&mut doc, 0, &base, Sel::None));

        let mut scratch = draw_line(1, 0, 1, 2, false);
        let before = scratch.get(1, 1).map(|c| c.ch.clone());
        snap_patch(&doc, 0, &mut scratch);
        // Arrow/text/styled neighbours are never rewritten...
        assert_eq!(doc.cell(1, 1).map(|c| c.ch.clone()).as_deref(), Some("►"));
        // ...and normalization never turns plain cells into arrows.
        for (_, c) in scratch.entries() {
            assert!(!matches!(c.ch.as_str(), "◄" | "►" | "▲" | "▼"), "no arrows");
        }
        let _ = before;
    }

    #[test]
    fn extreme_rects_saturate_no_wrap() {
        // Pinned at i32::MAX with u32::MAX size: the far edge saturates to
        // i32::MAX, loops stay tiny, and nothing wraps to negative coords.
        let r = Rect::new(i32::MAX - 1, 5, u32::MAX, 3);
        let b = draw_box(r, BoxStyle::Light);
        assert_eq!(b.len(), 2 * 3, "2 clamped columns x 3 rows");
        for ((x, y), _) in b.entries() {
            assert!(
                (i32::MAX - 1..=i32::MAX).contains(&x),
                "no wrap: x={x}"
            );
            assert!((5..=7).contains(&y), "y={y}");
        }
        let cells = rect_cells(r);
        assert_eq!(cells.len(), 6);
        for (x, y) in &cells {
            assert!((i32::MAX - 1..=i32::MAX).contains(x));
            assert!((5..=7).contains(y));
        }
        // Ellipse paths agree: saturated edges, i64 mirror math, no panic.
        let e = ellipse_cells(r);
        assert!(!e.is_empty());
        for (x, y) in &e {
            assert!((i32::MAX - 1..=i32::MAX).contains(x), "x={x}");
            assert!((5..=7).contains(y), "y={y}");
        }
        let layer = draw_ellipse(r);
        for ((x, y), _) in layer.entries() {
            assert!((i32::MAX - 1..=i32::MAX).contains(&x), "x={x}");
            assert!((5..=7).contains(&y), "y={y}");
        }
        // Degenerate 1-wide column saturates its bottom edge at i32::MAX.
        let col = draw_ellipse(Rect::new(7, i32::MAX - 1, 1, 10));
        assert_eq!(col.len(), 2);
    }

    #[test]
    fn huge_ellipse_steps_capped() {
        // 5000×5000 must complete fast: the midpoint loop steps per axis
        // (~2·(w+h)), never over the whole area. Outline stays inside the
        // rect.
        let r = Rect::new(0, 0, 5000, 5000);
        let pts = ellipse_cells(r);
        assert!(!pts.is_empty());
        assert!(pts.len() < 60_000, "bounded sampling, len={}", pts.len());
        for (x, y) in &pts {
            assert!(
                (0..5000).contains(x) && (0..5000).contains(y),
                "({x},{y}) inside rect"
            );
        }
    }

    #[test]
    fn paint_cells_zero_width_erases() {
        // Lone combining mark (display width 0) erases, matching the loader
        // rule (model.rs: transparent OR width == 0).
        let e = paint_cells(&[(2, 2)], "\u{301}", paint(0), None);
        assert!(!e.is_empty(), "deletion marker retained");
        assert_eq!(e.get(2, 2), None, "zero-width composes empty");
        // NUL spelling still erases via shared is_transparent_ch.
        let n = paint_cells(&[(3, 3)], "\0", paint(0), None);
        assert_eq!(n.get(3, 3), None);
    }

    #[test]
    fn line_endpoint_corners_are_not_tips() {
        // A corner glyph joining two arms has two mutual connections: it
        // reads as a bend, not a draggable tip.
        let doc = committed_doc(&[
            ((0, 0), "─"),
            ((1, 0), "┐"),
            ((1, 1), "│"),
        ]);
        assert_eq!(
            line_endpoint(&doc, 0, 1, 0),
            None,
            "corner is a bend, not a tip"
        );
        assert_eq!(
            line_endpoint(&doc, 0, 0, 0),
            Some(((0, 0), (1, 0))),
            "straight run tip"
        );
        assert_eq!(
            line_endpoint(&doc, 0, 1, 1),
            Some(((1, 1), (1, 0))),
            "straight run tip"
        );
    }

    #[test]
    fn snap_two_pass_one_ring_limit() {
        // Committed row with a stale corner glyph at (3,0): a full solve
        // would normalize it to ─, but it sits 2 cells past the patch edge.
        let doc = committed_doc(&[
            ((0, 0), "─"),
            ((1, 0), "─"),
            ((2, 0), "─"),
            ((3, 0), "┐"), // stale: straight run, should be ─
            ((4, 0), "─"),
            ((5, 0), "─"),
        ]);
        let mut scratch = draw_line(1, -2, 1, 0, false); // foot at (1,0)
        snap_patch(&doc, 0, &mut scratch);
        // Local junction settles: the foot becomes ┴.
        assert_eq!(ch(&scratch, 1, 0).as_deref(), Some("┴"));
        // Far stale corner untouched: outside the 1-ring, no patch entry.
        assert_eq!(scratch.get(3, 0), None, "2-pass 1-ring limit");
    }

    #[test]
    fn draw_box_extreme_span_is_bounded() {
        // A span well past MAX_SHAPE_SPAN is refused instead of looping
        // millions of times; the call returns promptly and draws nothing.
        let r = Rect::new(0, 0, 4_000_000, 3);
        let started = std::time::Instant::now();
        let b = draw_box(r, BoxStyle::Light);
        assert!(b.is_empty(), "oversized box refused");
        assert!(started.elapsed() < std::time::Duration::from_secs(1));
        // A rect pinned at the coordinate extremes with a huge size still
        // rasterizes its small clamped footprint (no false refusal).
        let saturated = draw_box(Rect::new(i32::MAX - 1, 5, u32::MAX, 3), BoxStyle::Light);
        assert_eq!(saturated.len(), 6);
    }

    #[test]
    fn ellipse_extreme_span_is_bounded() {
        // Oversized ovals are refused before the outline loop runs.
        let r = Rect::new(0, 0, 4_000_000, 3);
        let started = std::time::Instant::now();
        assert!(ellipse_cells(r).is_empty());
        assert!(draw_ellipse(r).is_empty());
        assert!(started.elapsed() < std::time::Duration::from_secs(1));
        // A saturated-at-i32::MAX rect keeps its tiny clamped span.
        let saturated = Rect::new(i32::MAX - 1, 5, u32::MAX, 3);
        assert!(!ellipse_cells(saturated).is_empty());
    }
}
