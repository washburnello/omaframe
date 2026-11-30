//! Pure entity detection and move geometry for the select/move tools:
//! words, boxes, line tips, box attachments and line runs.
//!
//! No IO and no mutation of the input layer. Coordinate arithmetic saturates
//! at the `i32` bounds, so extreme drags clamp instead of wrapping.

use std::collections::{HashMap, HashSet};

use crate::draw::{BoxStyle, MAX_SHAPE_SPAN, is_light_box};
use crate::model::{Cell, Layer, PaintColor, Rect, is_transparent_ch, width_of};

/// Ray-cast distance cap for [`find_box`].
pub const RAY_LIMIT: usize = 400;
/// Cell cap for the border flood fill in [`find_box`].
pub const COMPONENT_LIMIT: usize = 4000;
/// Step cap for line-tip and box-attachment walks.
pub const TRACE_LIMIT: usize = 1000;

/// Foreground for redrawn connector cells without a known source color.
fn conn_fg() -> PaintColor {
    PaintColor::theme("foreground")
}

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

/// `p + d * n` in `i64`, saturated back to the `i32` range.
fn step_n(p: (i32, i32), d: (i32, i32), n: i32) -> (i32, i32) {
    (
        (p.0 as i64 + d.0 as i64 * n as i64).clamp(i32::MIN as i64, i32::MAX as i64) as i32,
        (p.1 as i64 + d.1 as i64 * n as i64).clamp(i32::MIN as i64, i32::MAX as i64) as i32,
    )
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
/// so a box with connectors still verifies. [`is_border_glyph`] and
/// [`is_text_ch`] deliberately exclude arrows and junctions.
fn is_perimeter_glyph(ch: &str) -> bool {
    is_border_glyph(ch) || is_arrow(ch) || matches!(ch, "┬" | "┴" | "┤" | "├" | "┼")
}

/// True for printable label/text content: non-transparent, not a border or
/// arrow glyph, and non-zero display width (zero-width marks are not text).
pub fn is_text_ch(ch: &str) -> bool {
    !is_transparent_ch(ch) && !is_border_glyph(ch) && !is_arrow(ch) && width_of(ch) != 0
}

// --- Word detection ---------------------------------------------------------

/// Maximal horizontal run of text characters through `(x, y)`, or `None`
/// when the seed cell is not text. Returns the glyph anchors left to right;
/// stepping follows display width, so a wide run (`日本語`) stays one word and
/// its continuation guards are skipped.
pub fn detect_word(layer: &Layer, x: i32, y: i32) -> Option<Vec<(i32, i32)>> {
    if !is_text_ch(&ch_at(layer, (x, y))) {
        return None;
    }
    let mut left = x;
    while let Some(prev) = word_prev(layer, left, y) {
        left = prev;
    }
    let mut right = x;
    while let Some(next) = word_next(layer, right, y) {
        right = next;
    }
    let mut out = Vec::new();
    let mut cx = left;
    loop {
        out.push((cx, y));
        if cx >= right {
            break;
        }
        let w = layer.get(cx, y).map(|c| c.width()).unwrap_or(1).max(1) as i32;
        let next = cx.saturating_add(w);
        if next <= cx {
            break;
        }
        cx = next;
    }
    Some(out)
}

/// Next glyph anchor to the right of `x`, skipping `x`'s continuation guard.
fn word_next(layer: &Layer, x: i32, y: i32) -> Option<i32> {
    let w = layer.get(x, y).map(|c| c.width()).unwrap_or(1).max(1) as i32;
    let nx = x.checked_add(w)?;
    is_text_ch(&ch_at(layer, (nx, y))).then_some(nx)
}

/// Previous glyph anchor to the left of `x`; a wide glyph's guard resolves to
/// its anchor.
fn word_prev(layer: &Layer, x: i32, y: i32) -> Option<i32> {
    let nx = x.checked_sub(1)?;
    if is_text_ch(&ch_at(layer, (nx, y))) {
        return Some(nx);
    }
    let anchor = nx.checked_sub(1)?;
    (layer.get(anchor, y).is_some_and(|c| c.width() >= 2)).then_some(anchor)
}

/// Tight rect of a detected word: its anchors plus the display width of the
/// rightmost glyph, so a wide run covers its continuation guards.
pub fn word_rect(layer: &Layer, cells: &[(i32, i32)]) -> Option<Rect> {
    let first = *cells.first()?;
    let last = *cells.last()?;
    let w = layer.get(last.0, last.1).map(|c| c.width()).unwrap_or(1).max(1);
    let span = (last.0 as i64 - first.0 as i64).max(0) + w as i64;
    Some(Rect::new(
        first.0,
        first.1,
        span.min(u32::MAX as i64) as u32,
        1,
    ))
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
/// by `(y, x)` for deterministic moves.
pub fn cells_in_box(layer: &Layer, rect: &Rect) -> Vec<(i32, i32)> {
    let mut out: Vec<(i32, i32)> = layer
        .keys()
        .filter(|(x, y)| rect.contains(*x, *y) && layer.get(*x, *y).is_some())
        .collect();
    out.sort_by_key(|(x, y)| (*y, *x));
    out
}

// --- Line-tip detection -----------------------------------------------------

/// The free end of a line/arrow, with its anchor traced back to the first
/// bend (the pivot) or the far end of a straight run.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct LineTipHit {
    /// The tip cell itself (`─`, `│`, or an arrow head).
    pub tip: (i32, i32),
    /// First bend back along the body, or the far end of a straight run.
    pub anchor: (i32, i32),
    /// True for `─` / `◄` / `►` tips, false for `│` / `▲` / `▼`.
    pub horizontal: bool,
    /// Arrow head character at the tip, if any.
    pub arrow: Option<String>,
}

/// Tip seed info: the glyph, its axis, and the one side it connects to.
/// `None` when the seed is not `─`/`│`/an arrow or does not connect to the
/// body on exactly one side.
fn tip_seed(layer: &Layer, x: i32, y: i32) -> Option<(String, bool, (i32, i32))> {
    let pos = (x, y);
    let value = ch_at(layer, pos);
    let horizontal = match value.as_str() {
        "─" | "◄" | "►" => true,
        "│" | "▲" | "▼" => false,
        _ => return None,
    };
    let dirs = if horizontal { [LEFT, RIGHT] } else { [UP, DOWN] };
    let mut body = None;
    for d in dirs {
        let n = add_sat(pos, d);
        if n != pos && econnects(&ch_at(layer, n), opposite(d)) {
            if body.is_some() {
                return None;
            }
            body = Some(d);
        }
    }
    Some((value, horizontal, body?))
}

/// Walk from `tip` along the body to the first bend (included) or the far end
/// of a straight run. Only light corners turn; anything else (junction,
/// arrow, box, empty, styled corner) ends the walk without being included.
fn tip_segment(layer: &Layer, tip: (i32, i32), body: (i32, i32)) -> Vec<(i32, i32)> {
    const BENDS: [&str; 4] = ["┌", "┐", "┘", "└"];
    let straight = straight_for(body);
    let mut cells = vec![tip];
    let mut current = add_sat(tip, body);
    if current == tip {
        return cells;
    }
    for _ in 0..TRACE_LIMIT {
        let value = ch_at(layer, current);
        if value == straight {
            cells.push(current);
            let next = add_sat(current, body);
            if next == current {
                break;
            }
            current = next;
        } else if BENDS.contains(&value.as_str()) && econnects(&value, opposite(body)) {
            cells.push(current);
            break;
        } else {
            break;
        }
    }
    cells
}

/// Detect a line tip at `(x, y)`: the seed must be `─`, `│` or an arrow and
/// connect to the body on exactly one side. Middles, junctions, corners,
/// text and empty cells yield `None`.
pub fn detect_line_tip(layer: &Layer, x: i32, y: i32) -> Option<LineTipHit> {
    let (value, horizontal, body) = tip_seed(layer, x, y)?;
    let cells = tip_segment(layer, (x, y), body);
    Some(LineTipHit {
        tip: (x, y),
        anchor: cells.last().copied().unwrap_or((x, y)),
        horizontal,
        arrow: is_arrow(&value).then_some(value),
    })
}

/// Cells of the reshape segment for the tip at `(x, y)`: the tip plus the
/// walk to [`detect_line_tip`]'s anchor, inclusive on both ends. A reshape
/// erases exactly these cells (minus whatever the new line covers) so no
/// stray run is left behind. Empty when `(x, y)` is not a tip.
pub fn tip_cells(layer: &Layer, x: i32, y: i32) -> Vec<(i32, i32)> {
    match tip_seed(layer, x, y) {
        Some((_, _, body)) => tip_segment(layer, (x, y), body),
        None => Vec::new(),
    }
}

// --- Box attachments ----------------------------------------------------------

/// A line leaving a box, traced through any corners to its fixed terminal.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Attachment {
    /// Border cell of the box the line attaches to.
    pub anchor: (i32, i32),
    /// Outward direction, away from the box.
    pub out: (i32, i32),
    /// Fixed endpoint the redrawn connector must still reach
    /// (arrow / junction / other box / free end).
    pub far: (i32, i32),
    /// Connector cells between the box and `far`, including corners and a
    /// leading arrow-into-box head (erased and redrawn on a move).
    pub run: Vec<(i32, i32)>,
    /// The line ends in an arrow head pointing *into* the box, which rides
    /// along on a move.
    pub arrow_into_box: bool,
}

fn straight_for(out: (i32, i32)) -> &'static str {
    if out == LEFT || out == RIGHT {
        "─"
    } else {
        "│"
    }
}

fn arrow_for(dir: (i32, i32)) -> &'static str {
    if dir == LEFT {
        "◄"
    } else if dir == RIGHT {
        "►"
    } else if dir == UP {
        "▲"
    } else {
        "▼"
    }
}

/// Where a corner turns to, given the direction of travel on arrival:
/// the connected side that is not the side we came from.
fn turn_from(value: &str, dir: (i32, i32)) -> Option<(i32, i32)> {
    ALL_DIRS
        .into_iter()
        .find(|&d| econnects(value, d) && d != opposite(dir))
}

/// Perimeter cells of a rect paired with their outward direction(s);
/// corners appear twice (once per side).
fn perimeter(rect: &Rect) -> Vec<((i32, i32), (i32, i32))> {
    let mut out = Vec::new();
    if rect.w == 0 || rect.h == 0 || !within_shape_span(rect) {
        return out;
    }
    let left = rect.x as i64;
    let top = rect.y as i64;
    let right = far_edge(rect.x, rect.w) as i64;
    let bottom = far_edge(rect.y, rect.h) as i64;
    let mut x = left;
    while x <= right {
        out.push(((x as i32, top as i32), UP));
        out.push(((x as i32, bottom as i32), DOWN));
        x += 1;
    }
    let mut y = top;
    while y <= bottom {
        out.push(((left as i32, y as i32), LEFT));
        out.push(((right as i32, y as i32), RIGHT));
        y += 1;
    }
    out
}

/// Find the lines leaving a box and follow each one — through any light
/// corners — to its terminal (arrow, junction, another box, or free end).
/// Two shapes attach: a straight line leaving the box pointing back at it,
/// or an arrow head pointing into the box with a line behind it. A walk that
/// closes into a cycle (the signature of an adjacent box's perimeter, not a
/// connector) is discarded.
pub fn trace_box_attachments(layer: &Layer, rect: &Rect) -> Vec<Attachment> {
    const BENDS: [&str; 4] = ["┌", "┐", "┘", "└"];
    let mut attachments = Vec::new();
    for (anchor, out) in perimeter(rect) {
        let first = add_sat(anchor, out);
        if first == anchor {
            continue;
        }
        let first_value = ch_at(layer, first);

        let straight_out =
            first_value == straight_for(out) && econnects(&first_value, opposite(out));
        let behind = add_sat(first, out);
        let arrow_into_box = behind != first
            && first_value == arrow_for(opposite(out))
            && ch_at(layer, behind) == straight_for(out)
            && econnects(&ch_at(layer, behind), opposite(out));

        if !straight_out && !arrow_into_box {
            continue;
        }

        let mut run: Vec<(i32, i32)> = Vec::new();
        let mut visited: HashSet<(i32, i32)> = HashSet::new();
        let mut dir = out;
        let mut current = first;
        if arrow_into_box {
            run.push(first);
            visited.insert(first);
            current = behind;
        }
        // A walk that revisits a cell is a closed loop, not a line leaving the
        // box: that is an adjacent box sharing an edge, whose perimeter the
        // flood follows all the way around. Discard such walks.
        let mut cyclic = false;
        for _ in 0..TRACE_LIMIT {
            if visited.contains(&current) {
                cyclic = true;
                break;
            }
            let value = ch_at(layer, current);
            if value == straight_for(dir) {
                visited.insert(current);
                run.push(current);
                let next = add_sat(current, dir);
                if next == current {
                    break;
                }
                current = next;
                continue;
            }
            if BENDS.contains(&value.as_str()) && econnects(&value, opposite(dir)) {
                let Some(next_dir) = turn_from(&value, dir) else {
                    break;
                };
                visited.insert(current);
                run.push(current);
                dir = next_dir;
                let next = add_sat(current, dir);
                if next == current {
                    break;
                }
                current = next;
                continue;
            }
            break;
        }
        if cyclic {
            continue;
        }
        attachments.push(Attachment {
            anchor,
            out,
            far: current,
            run,
            arrow_into_box,
        });
    }
    attachments
}

// --- Box move -----------------------------------------------------------------

/// Draw a straight run of `─`/`│` from `from` to `to` (inclusive unless
/// `exclude_end`). Cells in `blocked` (the moved box footprint) are skipped
/// so the moved box always wins, and each painted cell keeps the color of the
/// original connector cell at that coordinate when one is known
/// (`colors`), falling back to [`conn_fg`].
fn draw_straight_into(
    layer: &mut Layer,
    from: (i32, i32),
    to: (i32, i32),
    exclude_end: bool,
    blocked: &HashSet<(i32, i32)>,
    colors: &HashMap<(i32, i32), Cell>,
) {
    let step = (to.0.cmp(&from.0) as i32, to.1.cmp(&from.1) as i32);
    let ch = if step.0 != 0 { "─" } else { "│" };
    let mut p = from;
    loop {
        if !(exclude_end && p == to) && !blocked.contains(&p) {
            let (fg, bg) = connector_colors(colors, p);
            layer.set(p.0, p.1, Cell::new(ch, fg, bg));
        }
        if p == to {
            break;
        }
        let next = add_sat(p, step);
        if next == p {
            break;
        }
        p = next;
    }
}

/// `(fg, bg)` for a redrawn connector cell: the original run cell's colors
/// when `(x, y)` is a known run coordinate, else the neutral [`conn_fg`].
fn connector_colors(
    colors: &HashMap<(i32, i32), Cell>,
    p: (i32, i32),
) -> (PaintColor, Option<PaintColor>) {
    match colors.get(&p) {
        Some(c) => (c.fg.clone(), c.bg.clone()),
        None => (conn_fg(), None),
    }
}

/// Corner glyph joining directions `a` and `b` (one horizontal, one
/// vertical).
fn corner_for(a: (i32, i32), b: (i32, i32)) -> &'static str {
    let h = if a.1 == 0 { a } else { b };
    let v = if a.0 == 0 { a } else { b };
    if h == LEFT && v == UP {
        "┘"
    } else if h == LEFT && v == DOWN {
        "┐"
    } else if h == RIGHT && v == UP {
        "└"
    } else if h == RIGHT && v == DOWN {
        "┌"
    } else {
        "┼"
    }
}

/// Draw an L-shaped connector from `from` (just outside the moved box) to
/// the fixed `to`. Cells inside the moved box footprint (`blocked`) are never
/// drawn on, so the box content wins. `to` is never overwritten unless it held
/// an arrow head, which is re-pointed to match the new approach direction
/// (original cell colors preserved in both cases). Straight legs and the bend
/// preserve the color of the original run cell at their coordinate when known
/// (`colors`), falling back to [`conn_fg`].
fn draw_connector(
    layer: &mut Layer,
    from: (i32, i32),
    to: (i32, i32),
    out: (i32, i32),
    far: Option<Cell>,
    blocked: &HashSet<(i32, i32)>,
    colors: &HashMap<(i32, i32), Cell>,
) {
    if from == to {
        return;
    }
    let horizontal_first = out == LEFT || out == RIGHT;
    let bend = if horizontal_first {
        (to.0, from.1)
    } else {
        (from.0, to.1)
    };

    draw_straight_into(layer, from, bend, bend == to, blocked, colors);
    let mut approach = out;
    if bend != to {
        draw_straight_into(layer, bend, to, true, blocked, colors);
        approach = ((to.0.cmp(&bend.0)) as i32, (to.1.cmp(&bend.1)) as i32);
    }
    if bend != from && bend != to && !blocked.contains(&bend) {
        let next = if horizontal_first {
            if to.1 > bend.1 { DOWN } else { UP }
        } else if to.0 > bend.0 {
            RIGHT
        } else {
            LEFT
        };
        let (fg, bg) = connector_colors(colors, bend);
        layer.set(
            bend.0,
            bend.1,
            Cell::new(corner_for(opposite(out), next), fg, bg),
        );
    }
    if let Some(far_cell) = far {
        if is_arrow(&far_cell.ch) && !blocked.contains(&to) {
            layer.set(
                to.0,
                to.1,
                Cell::new(arrow_for(approach), far_cell.fg, far_cell.bg),
            );
        }
    }
}

/// Move a box (border + contents) by `(dx, dy)`, redrawing each attached
/// line so the far end stays put and the connector reflows (bending when the
/// move is not parallel to the line).
///
/// Returns two patch layers: the box layer (old cells erased, content moved
/// verbatim) and the connector layer. Merge the box layer first, then the
/// connectors, so redrawn connectors end up on top. Cells landing on the
/// moved box's new footprint are skipped in the connector layer, so a
/// connector crossing or ending inside the moved box never overwrites it.
/// Redrawn cells keep the original run cell's color where their coordinate is
/// unchanged, falling back to [`conn_fg`]. An arrow pointing into the box
/// rides along; a far-end arrow is re-pointed along the new approach.
pub fn move_box_parts(
    layer: &Layer,
    rect: &Rect,
    atts: &[Attachment],
    dx: i32,
    dy: i32,
) -> (Layer, Layer) {
    let content = cells_in_box(layer, rect);

    let mut box_part = Layer::new();
    for cell in &content {
        box_part.set(cell.0, cell.1, Cell::erased());
    }
    let mut moved: HashSet<(i32, i32)> = HashSet::new();
    for cell in &content {
        if let Some(value) = layer.get(cell.0, cell.1) {
            let target = (
                cell.0.saturating_add(dx),
                cell.1.saturating_add(dy),
            );
            moved.insert(target);
            box_part.set(target.0, target.1, value);
        }
    }
    // Protect the whole new footprint (border + interior), not just the cells
    // that carried content, so a self-loop connector is never drawn across the
    // moved box. Materialize it only for a sane area; detected boxes are
    // small, but `move_box_parts` is public.
    let mut footprint: HashSet<(i32, i32)> = HashSet::new();
    if within_shape_span(rect) {
        let left = rect.x.saturating_add(dx) as i64;
        let top = rect.y.saturating_add(dy) as i64;
        let right = far_edge(rect.x.saturating_add(dx), rect.w) as i64;
        let bottom = far_edge(rect.y.saturating_add(dy), rect.h) as i64;
        let area = (right - left + 1).saturating_mul(bottom - top + 1);
        if area <= MAX_SHAPE_SPAN as i64 {
            for x in left..=right {
                for y in top..=bottom {
                    footprint.insert((x as i32, y as i32));
                }
            }
        }
    }

    // Original colors of the connector runs, keyed by coordinate, so redrawn
    // cells that stay put keep their palette instead of flattening to
    // [`conn_fg`].
    let mut run_colors: HashMap<(i32, i32), Cell> = HashMap::new();
    for att in atts {
        for cell in &att.run {
            if let Some(c) = layer.get(cell.0, cell.1) {
                run_colors.entry(*cell).or_insert(c);
            }
        }
    }

    let mut conn_part = Layer::new();
    for att in atts {
        for cell in &att.run {
            // The moved box already covers these, so omitting the erasure
            // keeps the merge order-independent for box cells.
            if !moved.contains(cell) {
                conn_part.set(cell.0, cell.1, Cell::erased());
            }
        }
        let stepped = add_sat(att.anchor, att.out);
        let new_anchor = (
            stepped.0.saturating_add(dx),
            stepped.1.saturating_add(dy),
        );
        draw_connector(
            &mut conn_part,
            new_anchor,
            att.far,
            att.out,
            layer.get(att.far.0, att.far.1),
            &footprint,
            &run_colors,
        );
        if att.arrow_into_box {
            let (fg, bg) = match att.run.first() {
                Some(head) => match layer.get(head.0, head.1) {
                    Some(c) => (c.fg, c.bg),
                    None => (conn_fg(), None),
                },
                None => (conn_fg(), None),
            };
            if !footprint.contains(&new_anchor) {
                conn_part.set(
                    new_anchor.0,
                    new_anchor.1,
                    Cell::new(arrow_for(opposite(att.out)), fg, bg),
                );
            }
        }
    }
    (box_part, conn_part)
}

// --- Line drag ------------------------------------------------------------------

/// A perpendicular attachment leaving a dragged line.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct LineAttachment {
    /// First cell off the line.
    pub source: (i32, i32),
    /// Last straight cell of the attachment arm.
    pub end: (i32, i32),
    /// Direction from the line toward `end`.
    pub direction: (i32, i32),
}

/// A straight line run with its perpendicular attachments.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct LineRun {
    /// The straight run cells (may include a terminal arrow head).
    pub positions: Vec<(i32, i32)>,
    /// True for `─` seeds (dragged vertically), false for `│`.
    pub horizontal: bool,
    /// Perpendicular arms leaving the run.
    pub attachments: Vec<LineAttachment>,
}

fn trace_attachment(layer: &Layer, pos: (i32, i32), dir: (i32, i32)) -> LineAttachment {
    let straight = straight_for(dir);
    let mut end = pos;
    loop {
        let next = add_sat(end, dir);
        if next == end || ch_at(layer, next) != straight {
            break;
        }
        end = next;
    }
    LineAttachment {
        source: pos,
        end,
        direction: dir,
    }
}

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

/// Connector patch from `anchor` (the first cell outside a box, in `out`
/// direction) to a fixed `far` cell. Used when a moved line endpoint must
/// stay attached to an unselected box.
pub fn connector_patch(
    anchor: (i32, i32),
    out: (i32, i32),
    far: (i32, i32),
    far_cell: Option<Cell>,
    blocked: &HashSet<(i32, i32)>,
    colors: &HashMap<(i32, i32), Cell>,
) -> Layer {
    let mut patch = Layer::new();
    draw_connector(&mut patch, anchor, far, out, far_cell, blocked, colors);
    patch
}

/// Trace the straight run through a `─`/`│` seed plus its perpendicular
/// attachments. A corner or junction seed (`┐ ├ ┼` …) traces the horizontal
/// leg when it has one, else the vertical leg, so those cells pick their line
/// instead of nothing. Text, arrows without a body, and empty cells yield
/// `None`.
pub fn trace_line_run(layer: &Layer, x: i32, y: i32) -> Option<LineRun> {
    let value = ch_at(layer, (x, y));
    let horizontal = match value.as_str() {
        "─" => true,
        "│" => false,
        _ if is_border_glyph(&value)
            && (econnects(&value, LEFT) || econnects(&value, RIGHT)) =>
        {
            true
        }
        _ if is_border_glyph(&value)
            && (econnects(&value, UP) || econnects(&value, DOWN)) =>
        {
            false
        }
        _ => return None,
    };
    let dirs = if horizontal { [LEFT, RIGHT] } else { [UP, DOWN] };
    let att_dirs = if horizontal { [UP, DOWN] } else { [LEFT, RIGHT] };

    let mut positions = vec![(x, y)];
    for d in dirs {
        let mut current = (x, y);
        loop {
            let next = add_sat(current, d);
            if next == current {
                break;
            }
            if econnects(&ch_at(layer, current), d)
                && econnects(&ch_at(layer, next), opposite(d))
            {
                current = next;
                positions.push(current);
            } else {
                break;
            }
        }
    }

    let mut attachments = Vec::new();
    let mut i = 0;
    while i < positions.len() {
        let pos = positions[i];
        for ad in att_dirs {
            let n1 = add_sat(pos, ad);
            if n1 == pos {
                continue;
            }
            if econnects(&ch_at(layer, pos), ad)
                && econnects(&ch_at(layer, n1), opposite(ad))
            {
                attachments.push(trace_attachment(layer, n1, ad));
            } else if is_arrow(&ch_at(layer, n1)) {
                let n2 = add_sat(n1, ad);
                if n2 != n1 && econnects(&ch_at(layer, n2), opposite(ad)) {
                    positions.push(n1);
                    attachments.push(trace_attachment(layer, n2, ad));
                }
            }
        }
        i += 1;
    }

    Some(LineRun {
        positions,
        horizontal,
        attachments,
    })
}

/// Perpendicular-drag math for a line run.
///
/// The cursor is clamped by the attachment ends: a LEFT arm pins the drag to
/// stay right of its end, and so on, while directions with no arms are
/// unconstrained. Returns the perpendicular drag direction and cell count
/// relative to `positions[0]`. An empty run yields `(DOWN, 0)`.
pub fn line_drag_delta(run: &LineRun, cursor: (i32, i32)) -> ((i32, i32), i32) {
    let mut min_x = i32::MIN;
    let mut max_x = i32::MAX;
    let mut min_y = i32::MIN;
    let mut max_y = i32::MAX;
    for att in &run.attachments {
        if att.direction == LEFT {
            min_x = min_x.max(att.end.0);
        } else if att.direction == RIGHT {
            max_x = max_x.min(att.end.0);
        } else if att.direction == UP {
            min_y = min_y.max(att.end.1);
        } else if att.direction == DOWN {
            max_y = max_y.min(att.end.1);
        }
    }
    let eff = (
        cursor.0.max(min_x).min(max_x),
        cursor.1.max(min_y).min(max_y),
    );
    let Some(base) = run.positions.first().copied() else {
        return (DOWN, 0);
    };
    if run.horizontal {
        let dir = if eff.1 < base.1 { UP } else { DOWN };
        let units = (eff.1 as i64 - base.1 as i64).abs().min(i32::MAX as i64) as i32;
        (dir, units)
    } else {
        let dir = if eff.0 < base.0 { LEFT } else { RIGHT };
        let units = (eff.0 as i64 - base.0 as i64).abs().min(i32::MAX as i64) as i32;
        (dir, units)
    }
}

/// Build the drag patch for moving a line run `(dir, units)`: clear in-way
/// attachments, clear the line, redraw it shifted (original cells verbatim),
/// and extend opposite-side attachments to fill the gap. No snapping here —
/// the caller runs the snap pass. Negative units behave as zero.
pub fn move_line_patch(
    layer: &Layer,
    run: &LineRun,
    dir: (i32, i32),
    units: i32,
) -> Layer {
    let units = units.max(0);
    let mut patch = Layer::new();
    for att in &run.attachments {
        if att.direction == dir {
            for i in 0..units {
                let p = step_n(att.source, dir, i);
                patch.set(p.0, p.1, Cell::erased());
            }
        }
    }
    for pos in &run.positions {
        patch.set(pos.0, pos.1, Cell::erased());
    }
    for pos in &run.positions {
        if let Some(value) = layer.get(pos.0, pos.1) {
            let target = step_n(*pos, dir, units);
            patch.set(target.0, target.1, value);
        }
    }
    let opp = opposite(dir);
    for att in &run.attachments {
        if att.direction == opp {
            for i in 1..=units {
                let p = step_n(att.source, dir, i);
                patch.set(p.0, p.1, Cell::new(straight_for(dir), conn_fg(), None));
            }
        }
    }
    patch
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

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
                    Cell::new(ch.to_string(), conn_fg(), None),
                );
            }
        }
        layer
    }

    fn ch(layer: &Layer, x: i32, y: i32) -> Option<String> {
        layer.get(x, y).map(|c| c.ch.clone())
    }

    fn merged(box_part: &Layer, conn_part: &Layer) -> Layer {
        let mut out = Layer::new();
        out.set_from(box_part);
        out.set_from(conn_part);
        out
    }

    #[test]
    fn glyph_classes_and_connections() {
        for a in ["◄", "►", "▲", "▼"] {
            assert!(is_arrow(a));
            assert!(!is_border_glyph(a));
            assert!(!is_text_ch(a));
        }
        let borders = [
            "─", "│", "┌", "┐", "┘", "└", "┬", "┴", "┤", "├", "┼", "━", "┃",
            "┏", "┓", "┛", "┗", "═", "║", "╔", "╗", "╝", "╚", "╭", "╮",
            "╯", "╰", "-", "|", "+",
        ];
        for b in borders {
            assert!(is_border_glyph(b));
            assert!(!is_arrow(b));
            assert!(!is_text_ch(b));
        }
        for t in ["h", "x", "A", "5", ".", "系"] {
            assert!(is_text_ch(t));
        }
        // Transparent spellings, NUL and zero-width marks are not text.
        for t in ["", " ", "\0", "\u{301}"] {
            assert!(!is_text_ch(t));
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
    fn detect_word_selects_run_stopping_at_spaces() {
        let layer = layer_from_text(&["hi there"]);
        let word = detect_word(&layer, 4, 0).expect("word");
        assert_eq!(word, vec![(3, 0), (4, 0), (5, 0), (6, 0), (7, 0)]);
        assert_eq!(
            detect_word(&layer, 0, 0).expect("hi"),
            vec![(0, 0), (1, 0)]
        );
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
    fn line_tip_detects_arrow_not_middle() {
        let layer = layer_from_text(&["───►"]);
        let tip = detect_line_tip(&layer, 3, 0).expect("tip");
        assert!(tip.horizontal);
        assert_eq!(tip.arrow.as_deref(), Some("►"));
        assert_eq!(tip.tip, (3, 0));
        assert_eq!(tip.anchor, (0, 0));
        assert_eq!(detect_line_tip(&layer, 1, 0), None);

        let vertical = layer_from_text(&["▼", "│", "│"]);
        let tip = detect_line_tip(&vertical, 0, 0).expect("tip");
        assert!(!tip.horizontal);
        assert_eq!(tip.arrow.as_deref(), Some("▼"));
        assert_eq!(tip.anchor, (0, 2));
    }

    #[test]
    fn tip_cells_covers_segment_to_anchor() {
        let layer = layer_from_text(&["┌──►", "│"]);
        assert_eq!(
            tip_cells(&layer, 3, 0),
            vec![(3, 0), (2, 0), (1, 0), (0, 0)],
            "tip through run to the bend pivot"
        );
        let straight = layer_from_text(&["────"]);
        assert_eq!(
            tip_cells(&straight, 3, 0),
            vec![(3, 0), (2, 0), (1, 0), (0, 0)],
            "straight run to the far end"
        );
        assert!(tip_cells(&straight, 1, 0).is_empty(), "middle is no tip");
        assert!(tip_cells(&straight, 9, 9).is_empty(), "empty is no tip");
    }

    #[test]
    fn box_attachments_straight_to_arrow_far_end() {
        let layer = layer_from_text(&["┌───┐──►", "│ x │", "└───┘"]);
        let rect = Rect::new(0, 0, 5, 3);
        let atts = trace_box_attachments(&layer, &rect);
        assert_eq!(atts.len(), 1);
        let att = &atts[0];
        assert_eq!(att.anchor, (4, 0));
        assert_eq!(att.out, RIGHT);
        assert_eq!(att.far, (7, 0));
        assert_eq!(att.run, vec![(5, 0), (6, 0)]);
        assert!(!att.arrow_into_box);
    }

    #[test]
    fn move_box_parts_reflows_and_keeps_far_end() {
        let layer = layer_from_text(&["┌───┐──►", "│ x │", "└───┘"]);
        let rect = Rect::new(0, 0, 5, 3);
        let atts = trace_box_attachments(&layer, &rect);
        let (box_part, conn_part) = move_box_parts(&layer, &rect, &atts, 0, 2);
        let next = merged(&box_part, &conn_part);
        // Box redrawn two rows down, old home erased.
        assert_eq!(ch(&box_part, 0, 2).as_deref(), Some("┌"));
        assert_eq!(ch(&box_part, 2, 3).as_deref(), Some("x"));
        assert_eq!(ch(&next, 0, 0), None);
        // Far arrow end stays put, re-pointed along the new vertical approach.
        assert_eq!(ch(&next, 7, 0).as_deref(), Some("▲"));
        // Connector reflows with a bend.
        assert_eq!(ch(&next, 7, 2).as_deref(), Some("┘"));
        assert_eq!(ch(&next, 5, 2).as_deref(), Some("─"));
        assert_eq!(ch(&next, 6, 2).as_deref(), Some("─"));
        assert_eq!(ch(&next, 7, 1).as_deref(), Some("│"));
        assert_eq!(ch(&conn_part, 5, 0), None);
    }

    #[test]
    fn trace_line_run_seeds_and_attachments() {
        let flat = layer_from_text(&["─────"]);
        let run = trace_line_run(&flat, 2, 0).expect("run");
        assert!(run.horizontal);
        assert_eq!(run.positions.len(), 5);
        assert!(run.attachments.is_empty());

        // A ┬ in the run exposes a DOWN arm (source one cell off the line).
        let t = layer_from_text(&["──┬──", "  │"]);
        let run = trace_line_run(&t, 0, 0).expect("run");
        assert_eq!(run.positions.len(), 5);
        assert_eq!(run.attachments.len(), 1);
        assert_eq!(run.attachments[0].source, (2, 1));
        assert_eq!(run.attachments[0].end, (2, 1));
        assert_eq!(run.attachments[0].direction, DOWN);

        // A junction seeds the horizontal run it sits in, arm included.
        let run = trace_line_run(&t, 2, 0).expect("junction picks its run");
        assert_eq!(run.positions.len(), 5);
        assert_eq!(run.attachments.len(), 1);
        assert_eq!(trace_line_run(&t, 0, 5), None, "empty");
        assert_eq!(trace_line_run(&layer_from_text(&["hello"]), 1, 0), None);
    }

    #[test]
    fn line_drag_delta_clamps_and_reports_perpendicular() {
        let run = LineRun {
            positions: vec![(2, 3), (3, 3), (4, 3)],
            horizontal: true,
            attachments: vec![
                LineAttachment {
                    source: (2, 3),
                    end: (1, 3),
                    direction: LEFT,
                },
                LineAttachment {
                    source: (4, 3),
                    end: (5, 3),
                    direction: RIGHT,
                },
            ],
        };
        // A horizontal line drags vertically.
        assert_eq!(line_drag_delta(&run, (2, 5)), (DOWN, 2));
        assert_eq!(line_drag_delta(&run, (2, 1)), (UP, 2));

        // Vertical line drags horizontally; a DOWN arm does not clamp x.
        let run = LineRun {
            positions: vec![(2, 3)],
            horizontal: false,
            attachments: vec![LineAttachment {
                source: (2, 4),
                end: (2, 6),
                direction: DOWN,
            }],
        };
        assert_eq!(line_drag_delta(&run, (5, 3)), (RIGHT, 3));

        // Cursor past a DOWN arm end clamps to that end.
        let run = LineRun {
            positions: vec![(2, 3), (3, 3)],
            horizontal: true,
            attachments: vec![LineAttachment {
                source: (2, 4),
                end: (2, 4),
                direction: DOWN,
            }],
        };
        assert_eq!(line_drag_delta(&run, (2, 9)), (DOWN, 1));
    }

    #[test]
    fn move_line_patch_clears_moves_and_extends() {
        let flat = layer_from_text(&["─────"]);
        let run = trace_line_run(&flat, 2, 0).expect("run");
        let patch = move_line_patch(&flat, &run, DOWN, 1);
        assert_eq!(ch(&patch, 0, 0), None);
        assert_eq!(ch(&patch, 2, 1).as_deref(), Some("─"));

        // A DOWN arm: dragging UP extends the opposite side, dragging DOWN
        // clears the in-way arm cells.
        let mut layer = Layer::new();
        for x in 0..=4 {
            layer.set(x, 3, Cell::new("─", conn_fg(), None));
        }
        layer.set(2, 4, Cell::new("│", conn_fg(), None));
        layer.set(2, 5, Cell::new("│", conn_fg(), None));
        let run = LineRun {
            positions: vec![(0, 3), (1, 3), (2, 3), (3, 3), (4, 3)],
            horizontal: true,
            attachments: vec![LineAttachment {
                source: (2, 4),
                end: (2, 5),
                direction: DOWN,
            }],
        };
        let patch = move_line_patch(&layer, &run, UP, 1);
        assert_eq!(ch(&patch, 3, 2).as_deref(), Some("─"), "line moved up");
        assert_eq!(ch(&patch, 2, 3).as_deref(), Some("│"), "gap extended");
        let patch = move_line_patch(&layer, &run, DOWN, 2);
        assert_eq!(ch(&patch, 2, 4), None, "in-way arm cleared");
        assert_eq!(ch(&patch, 3, 5).as_deref(), Some("─"), "line moved down");
    }

    #[test]
    fn extremes_saturate_without_panics() {
        let empty = Layer::new();
        assert_eq!(detect_word(&empty, i32::MAX, i32::MAX), None);
        assert_eq!(find_box(&empty, i32::MAX, i32::MAX), None);
        assert_eq!(detect_line_tip(&empty, i32::MIN, i32::MIN), None);
        assert_eq!(trace_line_run(&empty, i32::MAX, 0), None);

        // Text pinned at the extreme edge expands without wrapping.
        let mut edge = Layer::new();
        edge.set(i32::MAX, 0, Cell::new("z", conn_fg(), None));
        assert_eq!(detect_word(&edge, i32::MAX, 0), Some(vec![(i32::MAX, 0)]));

        // Box moves with huge deltas clamp instead of wrapping.
        let layer = layer_from_text(&["┌─┐", "│x│", "└─┘"]);
        let rect = Rect::new(0, 0, 3, 3);
        let (box_part, conn_part) = move_box_parts(&layer, &rect, &[], i32::MAX, i32::MAX);
        assert_eq!(ch(&box_part, i32::MAX, i32::MAX).as_deref(), Some("┘"));
        assert_eq!(ch(&conn_part, i32::MAX, i32::MAX), None);

        // Line drag math at extremes; negative units behave as zero.
        let run = LineRun {
            positions: vec![(i32::MAX, 0)],
            horizontal: true,
            attachments: vec![],
        };
        assert_eq!(line_drag_delta(&run, (i32::MAX, i32::MAX)), (DOWN, i32::MAX));
        let patch = move_line_patch(&empty, &run, DOWN, i32::MAX);
        assert!(patch.keys().any(|k| k == (i32::MAX, 0)));
        let flat = layer_from_text(&["──"]);
        let run = trace_line_run(&flat, 0, 0).expect("run");
        let patch = move_line_patch(&flat, &run, DOWN, -5);
        assert_eq!(ch(&patch, 0, 0).as_deref(), Some("─"));
    }
}
