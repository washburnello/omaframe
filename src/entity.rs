//! Pure entity detection for Convert to shape: boxes and line nets.
//!
//! No IO and no mutation of the input layer. Coordinate arithmetic saturates
//! at the `i32` bounds, so extreme coordinates clamp instead of wrapping.

use std::collections::HashSet;

use crate::draw::{BoxStyle, MAX_SHAPE_SPAN, is_light_box};
use crate::model::{Layer, Rect};

/// Ray-cast distance cap for [`find_box`].
pub const RAY_LIMIT: usize = 400;
/// Cell cap for the border flood fill in [`find_box`].
pub const COMPONENT_LIMIT: usize = 4000;

// Unit direction vectors.
pub const UP: (i32, i32) = (0, -1);
pub const DOWN: (i32, i32) = (0, 1);
pub const LEFT: (i32, i32) = (-1, 0);
pub const RIGHT: (i32, i32) = (1, 0);

const ALL_DIRS: [(i32, i32); 4] = [UP, DOWN, LEFT, RIGHT];
const DIAGONALS: [(i32, i32); 4] = [(-1, -1), (1, -1), (-1, 1), (1, 1)];

fn opposite(d: (i32, i32)) -> (i32, i32) {
    (-d.0, -d.1)
}

fn add_sat(p: (i32, i32), d: (i32, i32)) -> (i32, i32) {
    (p.0.saturating_add(d.0), p.1.saturating_add(d.1))
}

/// Inclusive far edge of `origin + size - 1`, saturated to `i32`.
fn far_edge(origin: i32, size: u32) -> i32 {
    (origin as i64 + size as i64 - 1).clamp(i32::MIN as i64, i32::MAX as i64) as i32
}

/// Effective length of a rect axis after `i32` saturation.
fn span_len(origin: i32, size: u32) -> u64 {
    (far_edge(origin, size) as i64 - origin as i64 + 1).max(0) as u64
}

/// Build a [`Rect`] from inclusive corners, saturating at the `i32` bounds.
fn rect_from_corners(x0: i32, y0: i32, x1: i32, y1: i32) -> Rect {
    let w = ((x1 as i64 - x0 as i64 + 1).clamp(0, u32::MAX as i64)) as u32;
    let h = ((y1 as i64 - y0 as i64 + 1).clamp(0, u32::MAX as i64)) as u32;
    Rect::new(x0, y0, w, h)
}

/// Cell contents as a string: `""` when absent or transparent.
fn ch_at(layer: &Layer, p: (i32, i32)) -> String {
    layer.get(p.0, p.1).map(|c| c.ch).unwrap_or_default()
}

// --- Character classes ------------------------------------------------------

/// True for the four arrow heads `◄ ► ▲ ▼`.
pub fn is_arrow(ch: &str) -> bool {
    matches!(ch, "◄" | "►" | "▲" | "▼")
}

/// True for every border glyph: the light set, heavy, double, rounded and
/// ascii (`-` `|` `+`) boxes. Arrows are not borders.
pub fn is_border_glyph(ch: &str) -> bool {
    matches!(
        ch,
        "─" | "│"
            | "┌"
            | "┐"
            | "┘"
            | "└"
            | "┬"
            | "┴"
            | "┤"
            | "├"
            | "┼"
            | "━"
            | "┃"
            | "┏"
            | "┓"
            | "┛"
            | "┗"
            | "═"
            | "║"
            | "╔"
            | "╗"
            | "╝"
            | "╚"
            | "╭"
            | "╮"
            | "╯"
            | "╰"
            | "-"
            | "|"
            | "+"
    )
}

/// Connection table for every border glyph and arrow. Styled corners and
/// straights connect like their light counterparts; `+` connects all four
/// sides like `┼`; each arrow connects on the side its line attaches to.
fn econnects(ch: &str, dir: (i32, i32)) -> bool {
    let sides = dir == UP || dir == DOWN || dir == LEFT || dir == RIGHT;
    match ch {
        "─" | "━" | "═" | "-" => dir == LEFT || dir == RIGHT,
        "│" | "┃" | "║" | "|" => dir == UP || dir == DOWN,
        "┌" | "┏" | "╔" | "╭" => dir == DOWN || dir == RIGHT,
        "┐" | "┓" | "╗" | "╮" => dir == DOWN || dir == LEFT,
        "┘" | "┛" | "╝" | "╯" => dir == UP || dir == LEFT,
        "└" | "┗" | "╚" | "╰" => dir == UP || dir == RIGHT,
        "┬" => dir == DOWN || dir == LEFT || dir == RIGHT,
        "┴" => dir == UP || dir == LEFT || dir == RIGHT,
        "┤" => dir == UP || dir == DOWN || dir == LEFT,
        "├" => dir == UP || dir == DOWN || dir == RIGHT,
        "┼" | "+" => sides,
        "◄" => dir == RIGHT,
        "►" => dir == LEFT,
        "▲" => dir == DOWN,
        "▼" => dir == UP,
        _ => false,
    }
}

/// True for every glyph allowed on a box perimeter: the border set, the four
/// arrow heads, and the junctions a snapped line leaves behind (`├ ┤ ┬ ┴ ┼`),
/// so a box with connectors still verifies. [`is_border_glyph`] deliberately
/// excludes arrows and junctions.
fn is_perimeter_glyph(ch: &str) -> bool {
    is_border_glyph(ch) || is_arrow(ch) || matches!(ch, "┬" | "┴" | "┤" | "├" | "┼")
}

// --- Box detection ----------------------------------------------------------

/// A detected box: its rectangle plus the outline style (`None` for mixed
/// or junction-decorated perimeters that match no single [`BoxStyle`]).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct BoxHit {
    pub rect: Rect,
    pub style: Option<BoxStyle>,
}

fn is_vertical_border(ch: &str) -> bool {
    is_perimeter_glyph(ch) && (econnects(ch, UP) || econnects(ch, DOWN))
}

fn is_horizontal_border(ch: &str) -> bool {
    is_perimeter_glyph(ch) && (econnects(ch, LEFT) || econnects(ch, RIGHT))
}

/// True when `rect`'s saturated span fits the public [`MAX_SHAPE_SPAN`] cap.
/// Detection scans a rect perimeter cell by cell, so an oversized rect is
/// rejected rather than iterated.
fn within_shape_span(rect: &Rect) -> bool {
    span_len(rect.x, rect.w) <= MAX_SHAPE_SPAN as u64
        && span_len(rect.y, rect.h) <= MAX_SHAPE_SPAN as u64
}

fn ray(
    layer: &Layer,
    from: (i32, i32),
    dir: (i32, i32),
    pred: fn(&str) -> bool,
) -> Option<(i32, i32)> {
    let mut p = from;
    for _ in 0..RAY_LIMIT {
        let n = add_sat(p, dir);
        if n == p {
            return None;
        }
        p = n;
        if pred(&ch_at(layer, p)) {
            return Some(p);
        }
    }
    None
}

fn verify_perimeter(layer: &Layer, rect: &Rect) -> bool {
    if rect.w == 0 || rect.h == 0 {
        return false;
    }
    if !within_shape_span(rect) {
        return false;
    }
    let left = rect.x as i64;
    let top = rect.y as i64;
    let right = far_edge(rect.x, rect.w) as i64;
    let bottom = far_edge(rect.y, rect.h) as i64;
    let mut x = left;
    while x <= right {
        if !is_perimeter_glyph(&ch_at(layer, (x as i32, top as i32))) {
            return false;
        }
        if !is_perimeter_glyph(&ch_at(layer, (x as i32, bottom as i32))) {
            return false;
        }
        x += 1;
    }
    let mut y = top;
    while y <= bottom {
        if !is_perimeter_glyph(&ch_at(layer, (left as i32, y as i32))) {
            return false;
        }
        if !is_perimeter_glyph(&ch_at(layer, (right as i32, y as i32))) {
            return false;
        }
        y += 1;
    }
    true
}

/// Ray-cast a rectangle from an interior seed cell. `None` when any ray
/// misses, the box has no area, or the perimeter is not clean.
fn box_from_seed(layer: &Layer, seed: (i32, i32)) -> Option<Rect> {
    let l = ray(layer, seed, LEFT, is_vertical_border)?;
    let r = ray(layer, seed, RIGHT, is_vertical_border)?;
    let u = ray(layer, seed, UP, is_horizontal_border)?;
    let d = ray(layer, seed, DOWN, is_horizontal_border)?;
    if (r.0 as i64 - l.0 as i64) < 1 || (d.1 as i64 - u.1 as i64) < 1 {
        return None;
    }
    let rect = rect_from_corners(l.0, u.1, r.0, d.1);
    if !verify_perimeter(layer, &rect) {
        return None;
    }
    Some(rect)
}

/// Connected component of border cells reachable from `start` (4-way
/// adjacency). `None` past [`COMPONENT_LIMIT`] cells.
fn border_component(layer: &Layer, start: (i32, i32)) -> Option<Vec<(i32, i32)>> {
    let mut seen: HashSet<(i32, i32)> = HashSet::new();
    let mut stack = vec![start];
    seen.insert(start);
    let mut cells = Vec::new();
    while let Some(cur) = stack.pop() {
        cells.push(cur);
        if cells.len() > COMPONENT_LIMIT {
            return None;
        }
        for d in ALL_DIRS {
            let n = add_sat(cur, d);
            if n != cur && !seen.contains(&n) && is_perimeter_glyph(&ch_at(layer, n)) {
                seen.insert(n);
                stack.push(n);
            }
        }
    }
    Some(cells)
}

fn bounding_box(cells: &[(i32, i32)]) -> Option<Rect> {
    if cells.is_empty() {
        return None;
    }
    let mut min_x = i32::MAX;
    let mut min_y = i32::MAX;
    let mut max_x = i32::MIN;
    let mut max_y = i32::MIN;
    for (x, y) in cells.iter().copied() {
        if x < min_x {
            min_x = x;
        }
        if y < min_y {
            min_y = y;
        }
        if x > max_x {
            max_x = x;
        }
        if y > max_y {
            max_y = y;
        }
    }
    Some(rect_from_corners(min_x, min_y, max_x, max_y))
}

fn box_area(rect: &Rect) -> i64 {
    if rect.w == 0 || rect.h == 0 {
        return 0;
    }
    let right = far_edge(rect.x, rect.w) as i64;
    let bottom = far_edge(rect.y, rect.h) as i64;
    (right - rect.x as i64).saturating_mul(bottom - rect.y as i64)
}

/// Classify a verified box perimeter: uniform heavy/double/ascii runs,
/// rounded (`─`/`│` edges with at least one `╭╮╯╰` corner), or the light
/// set; anything mixed yields `None`.
fn detect_style(layer: &Layer, rect: &Rect) -> Option<BoxStyle> {
    if !within_shape_span(rect) {
        return None;
    }
    let mut all_light = true;
    let mut all_heavy = true;
    let mut all_double = true;
    let mut all_ascii = true;
    let mut all_rounded = true;
    let mut saw_rounded_corner = false;
    let mut classify = |ch: &str| {
        if !is_border_glyph(ch) {
            return false;
        }
        all_light &= is_light_box(ch);
        all_heavy &= matches!(ch, "━" | "┃" | "┏" | "┓" | "┛" | "┗");
        all_double &= matches!(ch, "═" | "║" | "╔" | "╗" | "╝" | "╚");
        all_ascii &= matches!(ch, "-" | "|" | "+");
        all_rounded &= matches!(ch, "─" | "│" | "╭" | "╮" | "╯" | "╰");
        saw_rounded_corner |= matches!(ch, "╭" | "╮" | "╯" | "╰");
        true
    };

    let left = rect.x as i64;
    let top = rect.y as i64;
    let right = far_edge(rect.x, rect.w) as i64;
    let bottom = far_edge(rect.y, rect.h) as i64;
    for x in left..=right {
        for y in [top, bottom] {
            if !classify(&ch_at(layer, (x as i32, y as i32))) {
                return None;
            }
        }
    }
    for y in top..=bottom {
        for x in [left, right] {
            if !classify(&ch_at(layer, (x as i32, y as i32))) {
                return None;
            }
        }
    }
    if all_ascii {
        Some(BoxStyle::Ascii)
    } else if all_heavy {
        Some(BoxStyle::Heavy)
    } else if all_double {
        Some(BoxStyle::Double)
    } else if all_rounded && saw_rounded_corner {
        Some(BoxStyle::Rounded)
    } else if all_light {
        Some(BoxStyle::Light)
    } else {
        None
    }
}

/// Find the closed box enclosing `(x, y)`, whether the seed is on the border
/// or in the interior, including boxes with no interior. Combines interior
/// ray-casts with connected-border tracing (the latter handles thin boxes
/// whose bbox over-grows when lines attach; the perimeter check rejects
/// those). When boxes nest, the smallest enclosing one wins.
pub fn find_box(layer: &Layer, x: i32, y: i32) -> Option<BoxHit> {
    let pos = (x, y);
    let seed_is_border = is_perimeter_glyph(&ch_at(layer, pos));
    let mut candidates: Vec<Rect> = Vec::new();

    let mut seeds: Vec<(i32, i32)> = Vec::new();
    if !seed_is_border {
        seeds.push(pos);
    } else {
        for d in ALL_DIRS.iter().copied().chain(DIAGONALS.iter().copied()) {
            let n = add_sat(pos, d);
            if n != pos && !is_perimeter_glyph(&ch_at(layer, n)) {
                seeds.push(n);
            }
        }
    }
    for seed in seeds {
        if let Some(rect) = box_from_seed(layer, seed) {
            if rect.contains(x, y) {
                candidates.push(rect);
            }
        }
    }

    if seed_is_border {
        if let Some(component) = border_component(layer, pos) {
            if let Some(bounds) = bounding_box(&component) {
                let big_enough = span_len(bounds.x, bounds.w) >= 2
                    && span_len(bounds.y, bounds.h) >= 2;
                if big_enough && bounds.contains(x, y) && verify_perimeter(layer, &bounds) {
                    candidates.push(bounds);
                }
            }
        }
    }

    let best = candidates.into_iter().min_by_key(box_area);
    best.map(|rect| {
        let style = detect_style(layer, &rect);
        BoxHit { rect, style }
    })
}

/// All non-transparent cells within a box (border + interior text), sorted
/// by `(y, x)` for deterministic walks.
pub fn cells_in_box(layer: &Layer, rect: &Rect) -> Vec<(i32, i32)> {
    let mut out: Vec<(i32, i32)> = layer
        .keys()
        .filter(|(x, y)| rect.contains(*x, *y) && layer.get(*x, *y).is_some())
        .collect();
    out.sort_by_key(|(x, y)| (*y, *x));
    out
}

// --- Line nets --------------------------------------------------------------

/// Trace the whole connected polyline through a line seed: straight runs,
/// bends, junctions, arrows and perpendicular stubs, following only mutually
/// connecting glyphs. `blocked` cells (a box's footprint) terminate the walk,
/// so a connector stops at the box it attaches to instead of absorbing it.
/// Returns the cells sorted by `(y, x)`.
pub fn trace_line_net(
    layer: &Layer,
    x: i32,
    y: i32,
    blocked: &HashSet<(i32, i32)>,
) -> Option<Vec<(i32, i32)>> {
    let line_ch = |ch: &str| is_border_glyph(ch) || is_arrow(ch);
    if blocked.contains(&(x, y)) || !line_ch(&ch_at(layer, (x, y))) {
        return None;
    }
    let mut seen: HashSet<(i32, i32)> = HashSet::new();
    let mut stack = vec![(x, y)];
    let mut out = Vec::new();
    while let Some(p) = stack.pop() {
        if !seen.insert(p) || blocked.contains(&p) {
            continue;
        }
        let ch = ch_at(layer, p);
        if !line_ch(&ch) {
            continue;
        }
        out.push(p);
        for d in ALL_DIRS {
            let n = add_sat(p, d);
            if n == p || seen.contains(&n) {
                continue;
            }
            let nch = ch_at(layer, n);
            if line_ch(&nch) && econnects(&ch, d) && econnects(&nch, opposite(d)) {
                stack.push(n);
            }
        }
    }
    out.sort_unstable();
    // One isolated glyph is raw art, not a line: a polyline needs at least
    // one mutual connection.
    (out.len() >= 2).then_some(out)
}

/// [`trace_line_net`] that never absorbs a detected box it touches: box
/// cells are blocked and the walk restarted until the net is box-free.
pub fn trace_line_entity(layer: &Layer, x: i32, y: i32) -> Option<Vec<(i32, i32)>> {
    let cornerish = |ch: &str| {
        matches!(
            ch,
            "┌" | "┐" | "└" | "┘" | "╭" | "╮" | "╯" | "╰" | "├" | "┤" | "┬" | "┴"
                | "┼" | "╔" | "╗" | "╚" | "╝" | "┏" | "┓" | "┛" | "┗" | "+"
        )
    };
    let mut blocked: HashSet<(i32, i32)> = HashSet::new();
    for _ in 0..4 {
        let net = trace_line_net(layer, x, y, &blocked)?;
        let mut added = false;
        // A closed box always has a corner/junction cell in the net; testing
        // every net cell would make hover cost linear in box detection.
        for &(cx, cy) in &net {
            if !cornerish(&ch_at(layer, (cx, cy))) {
                continue;
            }
            if let Some(hit) = find_box(layer, cx, cy) {
                if hit.rect.w >= 2 && hit.rect.h >= 2 {
                    for pos in cells_in_box(layer, &hit.rect) {
                        added |= blocked.insert(pos);
                    }
                }
            }
        }
        if !added {
            return Some(net);
        }
    }
    trace_line_net(layer, x, y, &blocked)
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Cell, PaintColor};

    fn layer_from_text(lines: &[&str]) -> Layer {
        let mut layer = Layer::new();
        for (y, line) in lines.iter().enumerate() {
            for (x, ch) in line.chars().enumerate() {
                if ch == ' ' {
                    continue;
                }
                layer.set(
                    x as i32,
                    y as i32,
                    Cell::new(ch.to_string(), PaintColor::theme("foreground"), None),
                );
            }
        }
        layer
    }

    #[test]
    fn glyph_classes_and_connections() {
        for a in ["◄", "►", "▲", "▼"] {
            assert!(is_arrow(a));
            assert!(!is_border_glyph(a));
        }
        let borders = [
            "─", "│", "┌", "┐", "┘", "└", "┬", "┴", "┤", "├", "┼", "━", "┃",
            "┏", "┓", "┛", "┗", "═", "║", "╔", "╗", "╝", "╚", "╭", "╮",
            "╯", "╰", "-", "|", "+",
        ];
        for b in borders {
            assert!(is_border_glyph(b));
            assert!(!is_arrow(b));
        }
        for t in ["h", "x", "A", "5", ".", "系"] {
            assert!(!is_border_glyph(t) && !is_arrow(t));
        }

        // Styled straights/corners mirror the light set; arrows are single-sided.
        assert!(econnects("━", LEFT) && !econnects("━", UP));
        assert!(econnects("┃", UP) && econnects("║", DOWN));
        assert!(econnects("┏", DOWN) && econnects("╝", LEFT));
        assert!(econnects("╭", RIGHT) && econnects("╯", UP));
        assert!(econnects("+", UP) && econnects("-", LEFT) && econnects("|", DOWN));
        assert!(econnects("◄", RIGHT) && !econnects("◄", LEFT));
        assert!(econnects("►", LEFT) && !econnects("►", RIGHT));
        assert!(!econnects("x", LEFT) && !econnects("", UP));
    }

    #[test]
    fn find_box_from_interior_corner_and_edge() {
        let layer = layer_from_text(&["┌───┐", "│ x │", "└───┘"]);
        for (x, y) in [(3, 1), (0, 0), (2, 0), (4, 2), (0, 1)] {
            let hit = find_box(&layer, x, y).expect("box");
            assert_eq!(hit.rect, Rect::new(0, 0, 5, 3), "from ({x},{y})");
            assert_eq!(hit.style, Some(BoxStyle::Light), "from ({x},{y})");
        }
        // No rectangle: text, empty space, open corner.
        assert_eq!(find_box(&layer_from_text(&["hello"]), 2, 0), None);
        assert_eq!(find_box(&layer, 40, 40), None);
        assert_eq!(find_box(&layer_from_text(&["┌──", "│ x"]), 1, 1), None);
    }

    #[test]
    fn find_box_styles_rounded_heavy_double_ascii() {
        let rounded = layer_from_text(&["╭───╮", "│ x │", "╰───╯"]);
        let hit = find_box(&rounded, 2, 1).expect("rounded");
        assert_eq!(hit.rect, Rect::new(0, 0, 5, 3));
        assert_eq!(hit.style, Some(BoxStyle::Rounded));

        let heavy = layer_from_text(&["┏━━━┓", "┃ x ┃", "┗━━━┛"]);
        assert_eq!(
            find_box(&heavy, 2, 1).expect("heavy").style,
            Some(BoxStyle::Heavy)
        );
        let double = layer_from_text(&["╔═══╗", "║ x ║", "╚═══╝"]);
        assert_eq!(
            find_box(&double, 2, 1).expect("double").style,
            Some(BoxStyle::Double)
        );
        let ascii = layer_from_text(&["+---+", "| x |", "+---+"]);
        let hit = find_box(&ascii, 2, 1).expect("ascii");
        assert_eq!(hit.rect, Rect::new(0, 0, 5, 3));
        assert_eq!(hit.style, Some(BoxStyle::Ascii));

        // Mixed perimeters match no single style but still detect.
        let mixed = layer_from_text(&["┌───┓", "│ x ┃", "└───┛"]);
        let hit = find_box(&mixed, 2, 1).expect("mixed box");
        assert_eq!(hit.rect, Rect::new(0, 0, 5, 3));
        assert_eq!(hit.style, None);
    }

    #[test]
    fn extremes_saturate_without_panics() {
        let empty = Layer::new();
        assert_eq!(find_box(&empty, i32::MAX, i32::MAX), None);
        assert_eq!(trace_line_entity(&empty, i32::MAX, 0), None);
        assert!(cells_in_box(&empty, &Rect::new(i32::MIN, i32::MIN, 4, 4)).is_empty());
    }
}
