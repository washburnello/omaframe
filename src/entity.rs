//! Pure entity detection + move geometry for the select/move tools.
//!
//! Faithful port of the legacy `client/draw/entity.ts` (word / line-tip /
//! box detection, box-with-attachments move) plus the `traceLine` /
//! `traceAttachment` walk and the perpendicular-drag math from
//! `client/draw/move.ts`. Behavior only, not code: coordinates are
//! `(i32, i32)` tuples, layers are [`Layer`], boxes are [`Rect`].
//!
//! All functions are pure (no IO, no mutation of the input layer) and
//! panic-free: every coordinate step uses saturating `i64` math, so
//! increments near the `i32` extremes clamp instead of wrapping.
//!
//! Connection model: [`econnects`] (private) extends the light-set table
//! from [`crate::draw`] with heavy (`━┃┏┓┛┗`), double (`═║╔╗╝╚`),
//! rounded (`╭╮╯╰`), ascii (`-`/`|`/`+`, where `+` connects all four
//! sides like `┼`) and arrow (`◄►▲▼`, single-sided) glyphs.

use std::collections::HashSet;

use crate::draw::{BoxStyle, is_light_box};
use crate::model::{Cell, Layer, PaintColor, Rect, is_transparent_ch, width_of};

/// Ray-cast length cap for [`find_box`] (mirrors `RAY_LIMIT` in `entity.ts`).
pub const RAY_LIMIT: usize = 400;
/// Connected-component cap for [`find_box`] (mirrors `COMPONENT_LIMIT`).
pub const COMPONENT_LIMIT: usize = 4000;
/// Walk cap for line-tip tracing and box-attachment tracing
/// (mirrors the `1000`-step loops in `entity.ts`).
pub const TRACE_LIMIT: usize = 1000;

/// Default foreground for freshly redrawn connector cells (matches the
/// `draw_*` builders in [`crate::draw`]: neutral light-gray).
const CONN_FG: PaintColor = PaintColor::Ansi(7);

/// Unit directions, as `(dx, dy)` tuples.
pub const UP: (i32, i32) = (0, -1);
/// Unit directions, as `(dx, dy)` tuples.
pub const DOWN: (i32, i32) = (0, 1);
/// Unit directions, as `(dx, dy)` tuples.
pub const LEFT: (i32, i32) = (-1, 0);
/// Unit directions, as `(dx, dy)` tuples.
pub const RIGHT: (i32, i32) = (1, 0);

const ALL_DIRS: [(i32, i32); 4] = [UP, DOWN, LEFT, RIGHT];
const DIAGONALS: [(i32, i32); 4] = [(-1, -1), (1, -1), (-1, 1), (1, 1)];

fn opposite(d: (i32, i32)) -> (i32, i32) {
    (-d.0, -d.1)
}

/// `p + d`, saturated to the `i32` range (never wraps).
fn add_sat(p: (i32, i32), d: (i32, i32)) -> (i32, i32) {
    (
        p.0.saturating_add(d.0),
        p.1.saturating_add(d.1),
    )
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

/// Build a [`Rect`] from inclusive corners. The span can cover the whole
/// `i32` range (`u32::MAX` wide); saturate instead of wrapping.
fn rect_from_corners(x0: i32, y0: i32, x1: i32, y1: i32) -> Rect {
    let w = ((x1 as i64 - x0 as i64 + 1).clamp(0, u32::MAX as i64)) as u32;
    let h = ((y1 as i64 - y0 as i64 + 1).clamp(0, u32::MAX as i64)) as u32;
    Rect::new(x0, y0, w, h)
}

/// Cell contents as a string: `""` when absent or transparent (mirrors the
/// TS `Layer.get` empty spellings).
fn ch_at(layer: &Layer, p: (i32, i32)) -> String {
    layer.get(p.0, p.1).map(|c| c.ch).unwrap_or_default()
}

// --- Character classes ------------------------------------------------------

/// True for the four arrow heads `◄ ► ▲ ▼`.
pub fn is_arrow(ch: &str) -> bool {
    matches!(ch, "◄" | "►" | "▲" | "▼")
}

/// True for every border glyph: the 11 light box/junction glyphs plus the
/// styled sets — heavy `━┃┏┓┛┗`, double `═║╔╗╝╚`, rounded `╭╮╯╰` and ascii
/// `-` `|` `+`. Arrows are *not* borders (see [`is_arrow`]).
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

/// Connection table for every border glyph and arrow (port of `connects`
/// from `characters.ts`, extended to the styled sets). Styled corners and
/// straights connect exactly like their light counterparts; `+` connects
/// all four sides like `┼`; each arrow connects on one side only (the side
/// its line attaches to: `◄` connects RIGHT, and so on).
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

/// True for printable label/text content: non-transparent, not a border
/// glyph, not an arrow, and non-zero display width (mirrors TS `isText`,
/// extended to the styled border sets and zero-width marks).
pub fn is_text_ch(ch: &str) -> bool {
    !is_transparent_ch(ch) && !is_border_glyph(ch) && !is_arrow(ch) && width_of(ch) != 0
}

// --- Word detection ---------------------------------------------------------

/// Maximal horizontal run of text characters through `(x, y)` (port of
/// `detectWord`). `None` when the seed cell is not text.
pub fn detect_word(layer: &Layer, x: i32, y: i32) -> Option<Vec<(i32, i32)>> {
    if !is_text_ch(&ch_at(layer, (x, y))) {
        return None;
    }
    let mut left = x;
    loop {
        let nx = left.saturating_add(-1);
        if nx == left || !is_text_ch(&ch_at(layer, (nx, y))) {
            break;
        }
        left = nx;
    }
    let mut right = x;
    loop {
        let nx = right.saturating_add(1);
        if nx == right || !is_text_ch(&ch_at(layer, (nx, y))) {
            break;
        }
        right = nx;
    }
    let mut out = Vec::new();
    let mut cx = left as i64;
    while cx <= right as i64 {
        out.push((cx as i32, y));
        cx += 1;
    }
    Some(out)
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
    is_border_glyph(ch) && (econnects(ch, UP) || econnects(ch, DOWN))
}

fn is_horizontal_border(ch: &str) -> bool {
    is_border_glyph(ch) && (econnects(ch, LEFT) || econnects(ch, RIGHT))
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
    let left = rect.x as i64;
    let top = rect.y as i64;
    let right = far_edge(rect.x, rect.w) as i64;
    let bottom = far_edge(rect.y, rect.h) as i64;
    let mut x = left;
    while x <= right {
        if !is_border_glyph(&ch_at(layer, (x as i32, top as i32))) {
            return false;
        }
        if !is_border_glyph(&ch_at(layer, (x as i32, bottom as i32))) {
            return false;
        }
        x += 1;
    }
    let mut y = top;
    while y <= bottom {
        if !is_border_glyph(&ch_at(layer, (left as i32, y as i32))) {
            return false;
        }
        if !is_border_glyph(&ch_at(layer, (right as i32, y as i32))) {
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
            if n != cur && !seen.contains(&n) && is_border_glyph(&ch_at(layer, n)) {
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
/// set count as their style; anything mixed yields `None`.
fn detect_style(layer: &Layer, rect: &Rect) -> Option<BoxStyle> {
    let left = rect.x as i64;
    let top = rect.y as i64;
    let right = far_edge(rect.x, rect.w) as i64;
    let bottom = far_edge(rect.y, rect.h) as i64;
    let mut all_light = true;
    let mut all_heavy = true;
    let mut all_double = true;
    let mut all_ascii = true;
    let mut all_rounded_set = true;
    let mut saw_rounded_corner = false;
    let mut x = left;
    while x <= right {
        for y in [top, bottom] {
            let ch = ch_at(layer, (x as i32, y as i32));
            if !is_border_glyph(&ch) {
                return None;
            }
            all_light = all_light && is_light_box(&ch);
            all_heavy = all_heavy && matches!(ch.as_str(), "━" | "┃" | "┏" | "┓" | "┛" | "┗");
            all_double = all_double && matches!(ch.as_str(), "═" | "║" | "╔" | "╗" | "╝" | "╚");
            all_ascii = all_ascii && matches!(ch.as_str(), "-" | "|" | "+");
            all_rounded_set =
                all_rounded_set && matches!(ch.as_str(), "─" | "│" | "╭" | "╮" | "╯" | "╰");
            saw_rounded_corner =
                saw_rounded_corner || matches!(ch.as_str(), "╭" | "╮" | "╯" | "╰");
        }
        x += 1;
    }
    let mut y = top;
    while y <= bottom {
        for x in [left, right] {
            let ch = ch_at(layer, (x as i32, y as i32));
            if !is_border_glyph(&ch) {
                return None;
            }
            all_light = all_light && is_light_box(&ch);
            all_heavy = all_heavy && matches!(ch.as_str(), "━" | "┃" | "┏" | "┓" | "┛" | "┗");
            all_double = all_double && matches!(ch.as_str(), "═" | "║" | "╔" | "╗" | "╝" | "╚");
            all_ascii = all_ascii && matches!(ch.as_str(), "-" | "|" | "+");
            all_rounded_set =
                all_rounded_set && matches!(ch.as_str(), "─" | "│" | "╭" | "╮" | "╯" | "╰");
            saw_rounded_corner =
                saw_rounded_corner || matches!(ch.as_str(), "╭" | "╮" | "╯" | "╰");
        }
        y += 1;
    }
    if all_ascii {
        Some(BoxStyle::Ascii)
    } else if all_heavy {
        Some(BoxStyle::Heavy)
    } else if all_double {
        Some(BoxStyle::Double)
    } else if all_rounded_set && saw_rounded_corner {
        Some(BoxStyle::Rounded)
    } else if all_light {
        Some(BoxStyle::Light)
    } else {
        None
    }
}

/// Find the closed box enclosing `(x, y)`, whether the seed is on the
/// border (corner or edge) or in the interior, and for boxes with no
/// interior. `None` when there is no clean rectangle. Combines interior
/// ray-casts with connected-border tracing (robust for thin boxes whose
/// bbox over-grows when lines attach — the perimeter check rejects those);
/// when boxes nest, the smallest enclosing one wins.
pub fn find_box(layer: &Layer, x: i32, y: i32) -> Option<BoxHit> {
    let pos = (x, y);
    let mut candidates: Vec<Rect> = Vec::new();

    let mut seeds: Vec<(i32, i32)> = Vec::new();
    if !is_border_glyph(&ch_at(layer, pos)) {
        seeds.push(pos);
    } else {
        for d in ALL_DIRS.iter().copied().chain(DIAGONALS.iter().copied()) {
            let n = add_sat(pos, d);
            if n != pos && !is_border_glyph(&ch_at(layer, n)) {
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

    if is_border_glyph(&ch_at(layer, pos)) {
        if let Some(component) = border_component(layer, pos) {
            if let Some(bounds) = bounding_box(&component) {
                let w = far_edge(bounds.x, bounds.w) as i64 - bounds.x as i64;
                let h = far_edge(bounds.y, bounds.h) as i64 - bounds.y as i64;
                if w >= 1 && h >= 1 && bounds.contains(x, y) && verify_perimeter(layer, &bounds)
                {
                    candidates.push(bounds);
                }
            }
        }
    }

    let mut best: Option<Rect> = None;
    for rect in candidates {
        let smaller = match best {
            None => true,
            Some(b) => box_area(&rect) < box_area(&b),
        };
        if smaller {
            best = Some(rect);
        }
    }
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

/// Detect a line tip at `(x, y)` (port of `detectLineTip` + the anchor half
/// of `traceLineFromTip`): the seed must be `─`, `│` or an arrow, and it
/// must connect to the line body on exactly one side (the neighbour check
/// includes arrows, mirroring TS `connects`). Middles, junctions, corners,
/// text and empty cells yield `None`.
pub fn detect_line_tip(layer: &Layer, x: i32, y: i32) -> Option<LineTipHit> {
    let value = ch_at(layer, (x, y));
    let horizontal = match value.as_str() {
        "─" => true,
        "│" => false,
        "◄" | "►" => true,
        "▲" | "▼" => false,
        _ => return None,
    };
    let dirs = if horizontal { [LEFT, RIGHT] } else { [UP, DOWN] };
    let mut connected = Vec::new();
    for d in dirs {
        let n = add_sat((x, y), d);
        if n != (x, y) && econnects(&ch_at(layer, n), opposite(d)) {
            connected.push(d);
        }
    }
    if connected.len() != 1 {
        return None;
    }
    let body = connected[0];
    let anchor = trace_tip_anchor(layer, (x, y), body);
    Some(LineTipHit {
        tip: (x, y),
        anchor,
        horizontal,
        arrow: if is_arrow(&value) { Some(value) } else { None },
    })
}

/// Cells of the reshape segment for the tip at `(x, y)`: the tip plus the
/// walk to [`detect_line_tip`]'s anchor, inclusive on both ends. A reshape
/// erases exactly these cells (minus whatever the new line covers) so no
/// stray run is left behind. Empty when `(x, y)` is not a tip.
pub fn tip_cells(layer: &Layer, x: i32, y: i32) -> Vec<(i32, i32)> {
    let value = ch_at(layer, (x, y));
    let horizontal = match value.as_str() {
        "─" => true,
        "│" => false,
        "◄" | "►" => true,
        "▲" | "▼" => false,
        _ => return Vec::new(),
    };
    let dirs = if horizontal { [LEFT, RIGHT] } else { [UP, DOWN] };
    let mut body = None;
    for d in dirs {
        let n = add_sat((x, y), d);
        if n != (x, y) && econnects(&ch_at(layer, n), opposite(d)) {
            if body.is_some() {
                return Vec::new();
            }
            body = Some(d);
        }
    }
    let Some(body) = body else {
        return Vec::new();
    };
    const BENDS: [&str; 4] = ["┌", "┐", "┘", "└"];
    let straight = if body == LEFT || body == RIGHT {
        "─"
    } else {
        "│"
    };
    let mut cells = vec![(x, y)];
    let mut current = add_sat((x, y), body);
    if current == (x, y) {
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
            continue;
        }
        if BENDS.contains(&value.as_str()) && econnects(&value, opposite(body)) {
            cells.push(current);
            return cells;
        }
        break;
    }
    cells
}

/// Walk from `tip` toward the body, stopping at the first bend (the pivot,
/// included) or the far end of a straight run. Only light corners (`┌┐┘└`)
/// turn; anything else (junction, arrow, box, empty, styled corner) ends
/// the walk without being included.
fn trace_tip_anchor(
    layer: &Layer,
    tip: (i32, i32),
    body: (i32, i32),
) -> (i32, i32) {
    const BENDS: [&str; 4] = ["┌", "┐", "┘", "└"];
    let straight = if body == LEFT || body == RIGHT {
        "─"
    } else {
        "│"
    };
    let mut anchor = tip;
    let mut current = add_sat(tip, body);
    if current == tip {
        return anchor;
    }
    for _ in 0..TRACE_LIMIT {
        let value = ch_at(layer, current);
        if value == straight {
            anchor = current;
            let next = add_sat(current, body);
            if next == current {
                break;
            }
            current = next;
            continue;
        }
        if BENDS.contains(&value.as_str()) && econnects(&value, opposite(body)) {
            anchor = current;
            return anchor;
        }
        break;
    }
    anchor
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
/// corners appear twice (once per side), mirroring `entity.ts`.
fn perimeter(rect: &Rect) -> Vec<((i32, i32), (i32, i32))> {
    let mut out = Vec::new();
    let left = rect.x as i64;
    let top = rect.y as i64;
    let right = far_edge(rect.x, rect.w) as i64;
    let bottom = far_edge(rect.y, rect.h) as i64;
    if rect.w == 0 || rect.h == 0 {
        return out;
    }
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
/// or an arrow head pointing into the box with a line behind it.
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
        let mut dir = out;
        let mut current = first;
        if arrow_into_box {
            run.push(first);
            current = behind;
        }
        for _ in 0..TRACE_LIMIT {
            let value = ch_at(layer, current);
            if value == straight_for(dir) {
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

fn draw_straight_into(layer: &mut Layer, from: (i32, i32), to: (i32, i32), exclude_end: bool) {
    let step = (
        (to.0.cmp(&from.0) as i32),
        (to.1.cmp(&from.1) as i32),
    );
    let ch = if step.0 != 0 { "─" } else { "│" };
    let mut p = from;
    loop {
        if !(exclude_end && p == to) {
            layer.set(p.0, p.1, Cell::new(ch, CONN_FG.clone(), None));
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

/// Corner glyph joining directions `a` and `b` (one horizontal, one
/// vertical), mirroring the `CORNERS` table in `entity.ts`.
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
/// the fixed `to`. `to` is never overwritten unless it held an arrow head,
/// which is re-pointed to match the new approach direction (original cell
/// colors preserved in both cases).
fn draw_connector(
    layer: &mut Layer,
    from: (i32, i32),
    to: (i32, i32),
    out: (i32, i32),
    far: Option<Cell>,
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

    draw_straight_into(layer, from, bend, bend == to);
    let mut approach = out;
    if bend != to {
        draw_straight_into(layer, bend, to, true);
        approach = ((to.0.cmp(&bend.0)) as i32, (to.1.cmp(&bend.1)) as i32);
    }
    if bend != from && bend != to {
        let next = if horizontal_first {
            if to.1 > bend.1 { DOWN } else { UP }
        } else if to.0 > bend.0 {
            RIGHT
        } else {
            LEFT
        };
        layer.set(
            bend.0,
            bend.1,
            Cell::new(corner_for(opposite(out), next), CONN_FG.clone(), None),
        );
    }
    if let Some(far_cell) = far {
        if is_arrow(&far_cell.ch) {
            layer.set(
                to.0,
                to.1,
                Cell::new(arrow_for(approach), far_cell.fg, far_cell.bg),
            );
        }
    }
}

/// Move a box (border + contents) by `(dx, dy)`, redrawing each attached
/// line so it stays connected: the far end stays put and the connector
/// reflows (with a bend when the move is not parallel to the line).
///
/// Returns two patch layers (merge the box layer first, then the
/// connectors, so redrawn connectors end up on top — matching the TS
/// erase-box / erase-runs / redraw-box / reconnect order — and pass the
/// moved box cells as the snap `protect` set):
///
/// - box layer: erasures over the old box cells plus the moved box content
///   (original cells verbatim, colors included);
/// - connector layer: erasures over the old connector runs plus the
///   reflowed L-shaped connectors. Run erasures that would land on moved
///   box content are omitted (the redrawn box covers them, as in TS).
///   An arrow terminating into the box rides along, still pointing in; a
///   far-end arrow is re-pointed to the new approach direction.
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

    let mut conn_part = Layer::new();
    for att in atts {
        for cell in &att.run {
            // The redrawn box already covers these (TS draws the box after
            // erasing the runs), so omitting the marker keeps the merge
            // order-independent for box cells.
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
        );
        if att.arrow_into_box {
            let (fg, bg) = match att.run.first() {
                Some(head) => match layer.get(head.0, head.1) {
                    Some(c) => (c.fg, c.bg),
                    None => (CONN_FG.clone(), None),
                },
                None => (CONN_FG.clone(), None),
            };
            conn_part.set(
                new_anchor.0,
                new_anchor.1,
                Cell::new(arrow_for(opposite(att.out)), fg, bg),
            );
        }
    }
    (box_part, conn_part)
}

// --- Line drag (move.ts port) ---------------------------------------------------

/// A perpendicular attachment leaving a dragged line: traced straight out
/// to its end (port of `traceAttachment` in `move.ts`).
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct LineAttachment {
    /// First cell off the line.
    pub source: (i32, i32),
    /// Last straight cell of the attachment arm.
    pub end: (i32, i32),
    /// Direction from the line toward `end`.
    pub direction: (i32, i32),
}

/// A straight line run with its perpendicular attachments (port of
/// `traceLine` in `move.ts`).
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
    let trace_value = if dir == LEFT || dir == RIGHT {
        "─"
    } else {
        "│"
    };
    let mut end = pos;
    loop {
        let next = add_sat(end, dir);
        if next == end || ch_at(layer, next) != trace_value {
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

/// Trace the straight run through a `─`/`│` seed plus its perpendicular
/// attachments (port of `traceLine`). Anything else (text, corner,
/// junction, arrow, empty) yields `None` — no panics, unlike the TS
/// `throw`.
pub fn trace_line_run(layer: &Layer, x: i32, y: i32) -> Option<LineRun> {
    let value = ch_at(layer, (x, y));
    let horizontal = match value.as_str() {
        "─" => true,
        "│" => false,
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

/// Perpendicular-drag math for a line run (port of `DrawMove.move` bounds
/// plus direction logic).
///
/// The cursor is clamped by the attachment ends: a LEFT arm pins the drag
/// to stay right of its end, and so on, while directions with no arms are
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

/// Build the drag patch for moving a line run `(dir, units)`: clear
/// in-way attachments, clear the line, redraw it shifted (original cells
/// verbatim), and extend opposite-side attachments to fill the gap (port
/// of the `DrawMove.move` layer building; no snapping here — the caller
/// runs the snap pass). Negative units behave as zero.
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
            let ch = if att.direction == LEFT || att.direction == RIGHT {
                "─"
            } else {
                "│"
            };
            for i in 1..=units {
                let p = step_n(att.source, dir, i);
                patch.set(p.0, p.1, Cell::new(ch, CONN_FG.clone(), None));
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
                    Cell::new(ch.to_string(), PaintColor::Ansi(7), None),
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
    fn arrows_and_borders_classified() {
        for a in ["◄", "►", "▲", "▼"] {
            assert!(is_arrow(a), "{a}");
            assert!(!is_border_glyph(a), "{a}");
            assert!(!is_text_ch(a), "{a}");
        }
        // 11 light + heavy + double + rounded + ascii.
        let borders = [
            "─", "│", "┌", "┐", "┘", "└", "┬", "┴", "┤", "├", "┼", "━", "┃",
            "┏", "┓", "┛", "┗", "═", "║", "╔", "╗", "╝", "╚", "╭", "╮",
            "╯", "╰", "-", "|", "+",
        ];
        assert_eq!(borders.len(), 30);
        for b in borders {
            assert!(is_border_glyph(b), "{b}");
            assert!(!is_arrow(b), "{b}");
            assert!(!is_text_ch(b), "{b}");
        }
        // Text: letters, digits, punctuation, CJK.
        for t in ["h", "x", "A", "5", ".", "系"] {
            assert!(is_text_ch(t), "{t}");
        }
        // Transparent spellings, NUL and zero-width marks are not text.
        assert!(!is_text_ch(""));
        assert!(!is_text_ch(" "));
        assert!(!is_text_ch("\0"));
        assert!(!is_text_ch("́"));
    }

    #[test]
    fn econnects_covers_styled_sets_and_arrows() {
        // Styled straights/corners mirror the light set.
        assert!(econnects("━", LEFT) && econnects("━", RIGHT));
        assert!(!econnects("━", UP));
        assert!(econnects("┃", UP) && econnects("┃", DOWN));
        assert!(econnects("═", LEFT) && econnects("║", DOWN));
        assert!(econnects("┏", DOWN) && econnects("┏", RIGHT));
        assert!(econnects("╝", UP) && econnects("╝", LEFT));
        assert!(econnects("╭", DOWN) && econnects("╭", RIGHT));
        assert!(econnects("╯", UP) && econnects("╯", LEFT));
        assert!(econnects("-", LEFT) && econnects("|", DOWN));
        assert!(econnects("+", UP) && econnects("+", LEFT));
        // Arrows are single-sided.
        assert!(econnects("◄", RIGHT) && !econnects("◄", LEFT));
        assert!(econnects("►", LEFT) && !econnects("►", RIGHT));
        assert!(econnects("▲", DOWN) && !econnects("▲", UP));
        assert!(econnects("▼", UP) && !econnects("▼", DOWN));
        assert!(!econnects("x", LEFT));
        assert!(!econnects("", UP));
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
    fn detect_word_null_on_border_and_empty() {
        let layer = layer_from_text(&["┌─┐"]);
        assert_eq!(detect_word(&layer, 0, 0), None);
        assert_eq!(detect_word(&layer, 50, 50), None);
        assert_eq!(detect_word(&layer, 1, 1), None);
        let arrows = layer_from_text(&["──►"]);
        assert_eq!(detect_word(&arrows, 2, 0), None);
    }

    #[test]
    fn find_box_from_interior() {
        let layer = layer_from_text(&["┌───┐", "│ x │", "└───┘"]);
        let hit = find_box(&layer, 3, 1).expect("box");
        assert_eq!(hit.rect, Rect::new(0, 0, 5, 3));
        assert_eq!(hit.style, Some(BoxStyle::Light));
    }

    #[test]
    fn find_box_from_corner_and_edge() {
        let layer = layer_from_text(&["┌───┐", "│ x │", "└───┘"]);
        for (x, y) in [(0, 0), (2, 0), (4, 2), (0, 1)] {
            let hit = find_box(&layer, x, y).expect("box");
            assert_eq!(hit.rect, Rect::new(0, 0, 5, 3), "from ({x},{y})");
        }
    }

    #[test]
    fn find_box_null_without_rectangle() {
        let text = layer_from_text(&["hello"]);
        assert_eq!(find_box(&text, 2, 0), None);
        let layer = layer_from_text(&["┌───┐", "│ x │", "└───┘"]);
        assert_eq!(find_box(&layer, 40, 40), None);
        // Open corner: no clean perimeter.
        let open = layer_from_text(&["┌──", "│ x"]);
        assert_eq!(find_box(&open, 1, 1), None);
    }

    #[test]
    fn find_box_nested_smallest_wins() {
        // Concentric boxes with a gap: grabbing the inner border seeds both
        // the ring (outer candidate) and the interior (inner candidate), so
        // the smallest enclosing rectangle must win.
        let layer = layer_from_text(&[
            "┌───────┐",
            "│       │",
            "│  ┌─┐  │",
            "│  └─┘  │",
            "│       │",
            "└───────┘",
        ]);
        let hit = find_box(&layer, 4, 2).expect("inner");
        assert_eq!(hit.rect, Rect::new(3, 2, 3, 2));
        // A ring point finds the outer box.
        let outer = find_box(&layer, 1, 1).expect("outer");
        assert_eq!(outer.rect, Rect::new(0, 0, 9, 6));
    }

    #[test]
    fn find_box_styles_rounded_heavy_double_ascii() {
        let rrect = layer_from_text(&["╭───╮", "│ x │", "╰───╯"]);
        let hit = find_box(&rrect, 2, 1).expect("rrect");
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
    fn find_box_thin_two_row_box() {
        // No interior: border-component path must still find it.
        let layer = layer_from_text(&["┌──┐", "└──┘"]);
        let hit = find_box(&layer, 1, 0).expect("thin");
        assert_eq!(hit.rect, Rect::new(0, 0, 4, 2));
    }

    #[test]
    fn cells_in_box_holds_border_and_text() {
        let layer = layer_from_text(&["┌───┐", "│ x │", "└───┘"]);
        let rect = Rect::new(0, 0, 5, 3);
        let cells = cells_in_box(&layer, &rect);
        // 12 border cells + the "x" = 13.
        assert_eq!(cells.len(), 13);
        assert!(cells.contains(&(2, 1)));
        assert!(cells.contains(&(0, 0)));
        assert!(cells_in_box(&layer, &Rect::new(40, 40, 2, 2)).is_empty());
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
    }

    #[test]
    fn line_tip_vertical_arrow() {
        let layer = layer_from_text(&["▼", "│", "│"]);
        let tip = detect_line_tip(&layer, 0, 0).expect("tip");
        assert!(!tip.horizontal);
        assert_eq!(tip.arrow.as_deref(), Some("▼"));
        assert_eq!(tip.anchor, (0, 2));
        // (0,1) reads as a tip too: the ▲/▼ above never connects back, so
        // only the downward side counts (TS checks the neighbour side only).
        let mid = detect_line_tip(&layer, 0, 1).expect("one-sided tip");
        assert_eq!(mid.anchor, (0, 2));
        // A plain run's middle has two live sides: not a tip.
        let plain = layer_from_text(&["│", "│", "│"]);
        assert_eq!(detect_line_tip(&plain, 0, 1), None);
    }

    #[test]
    fn line_tip_stops_at_first_bend() {
        // ► tip at (3,0) → left along the top → first corner ┌ at (0,0);
        // the vertical leg below is left alone.
        let layer = layer_from_text(&["┌──►", "│"]);
        let tip = detect_line_tip(&layer, 3, 0).expect("tip");
        assert_eq!(tip.anchor, (0, 0));
        // Plain ─ tip traces the same way.
        let plain = layer_from_text(&["┌───", "│"]);
        let tip = detect_line_tip(&plain, 3, 0).expect("tip");
        assert_eq!(tip.anchor, (0, 0));
        assert_eq!(tip.arrow, None);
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
    fn line_tip_none_for_junction_corner_text_empty() {        let layer = layer_from_text(&["──┼──", "  │"]);
        assert_eq!(detect_line_tip(&layer, 2, 0), None, "junction");
        let corner = layer_from_text(&["─┐", " │"]);
        assert_eq!(detect_line_tip(&corner, 1, 0), None, "corner");
        let text = layer_from_text(&["hello"]);
        assert_eq!(detect_line_tip(&text, 2, 0), None, "text");
        assert_eq!(detect_line_tip(&text, 9, 9), None, "empty");
    }

    #[test]
    fn box_attachments_straight_to_arrow_far_end() {
        // Box with a line leaving the right edge to a ► terminal.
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
    fn box_attachments_follow_corners() {
        // Line leaves the right edge, turns at ┘, and meets the dangling ┐
        // at (7,0) — which the walk follows one cell further (faithful to
        // the TS corner-following loop) before stopping at empty space.
        let layer = layer_from_text(&["┌───┐  ┐", "│ x │──┘", "└───┘"]);
        let rect = Rect::new(0, 0, 5, 3);
        let atts = trace_box_attachments(&layer, &rect);
        assert_eq!(atts.len(), 1);
        let att = &atts[0];
        assert_eq!(att.anchor, (4, 1));
        assert_eq!(att.out, RIGHT);
        assert_eq!(att.run, vec![(5, 1), (6, 1), (7, 1), (7, 0)]);
        assert_eq!(att.far, (6, 0));
    }

    #[test]
    fn box_attachments_arrow_into_box() {
        // ◄ head against the box edge with a line behind it.
        let layer = layer_from_text(&["┌───┐", "│ x │◄──", "└───┘"]);
        let rect = Rect::new(0, 0, 5, 3);
        let atts = trace_box_attachments(&layer, &rect);
        assert_eq!(atts.len(), 1);
        let att = &atts[0];
        assert_eq!(att.anchor, (4, 1));
        assert_eq!(att.out, RIGHT);
        assert!(att.arrow_into_box);
        assert_eq!(att.run[0], (5, 1));
        assert_eq!(att.run, vec![(5, 1), (6, 1), (7, 1)]);
        assert_eq!(att.far, (8, 1));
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
        // Far arrow end stays put positionally...
        assert_eq!(ch(&next, 7, 0).as_deref(), Some("▲"));
        // ...and the connector reflows with a bend: a ─ leg along y=2 plus
        // the vertical leg up to the far end. The head is re-pointed along
        // the new (vertical) approach, per the TS drawConnector rule.
        assert_eq!(ch(&next, 7, 2).as_deref(), Some("┘"));
        assert_eq!(ch(&next, 5, 2).as_deref(), Some("─"));
        assert_eq!(ch(&next, 6, 2).as_deref(), Some("─"));
        assert_eq!(ch(&next, 7, 1).as_deref(), Some("│"));
        // Old run cells are erased in the connector layer.
        assert_eq!(ch(&conn_part, 5, 0), None);
    }

    #[test]
    fn move_box_parts_arrow_into_box_rides_along() {
        let layer = layer_from_text(&["┌───┐", "│ x │◄───", "└───┘"]);
        let rect = Rect::new(0, 0, 5, 3);
        let atts = trace_box_attachments(&layer, &rect);
        assert!(atts[0].arrow_into_box);
        let (box_part, conn_part) = move_box_parts(&layer, &rect, &atts, 2, 0);
        let next = merged(&box_part, &conn_part);
        // Arrow still points into the moved box edge.
        assert_eq!(ch(&next, 7, 1).as_deref(), Some("◄"));
        assert_eq!(ch(&next, 6, 1).as_deref(), Some("│"));
        // Connector continues to the fixed far end.
        assert_eq!(ch(&next, 8, 1).as_deref(), Some("─"));
    }

    #[test]
    fn move_box_parts_far_arrow_parallel_vs_repoint() {
        // Line leaves the TOP edge going up, ending in ▲.
        let layer = layer_from_text(&["  ▲", "  │", "┌───┐", "│ x │", "└───┘"]);
        let rect = Rect::new(0, 2, 5, 3);
        let atts = trace_box_attachments(&layer, &rect);
        assert_eq!(atts.len(), 1);
        // A parallel move (straight down) keeps the vertical approach, so ▲
        // survives at its fixed position with │ legs re-laid underneath.
        let (box_part, conn_part) = move_box_parts(&layer, &rect, &atts, 0, 1);
        let next = merged(&box_part, &conn_part);
        assert_eq!(ch(&next, 2, 0).as_deref(), Some("▲"));
        assert_eq!(ch(&next, 2, 1).as_deref(), Some("│"));
        assert_eq!(ch(&next, 2, 2).as_deref(), Some("│"));
        assert_eq!(ch(&next, 0, 3).as_deref(), Some("┌"));
        // An off-axis move bends the connector; the head is re-pointed
        // along the new (horizontal) approach: ▲ becomes ◄.
        let (box_part, conn_part) = move_box_parts(&layer, &rect, &atts, 2, 0);
        let next = merged(&box_part, &conn_part);
        assert_eq!(ch(&next, 2, 0).as_deref(), Some("◄"));
        assert_eq!(ch(&next, 3, 0).as_deref(), Some("─"));
        assert_eq!(ch(&next, 4, 0).as_deref(), Some("┐"));
        assert_eq!(ch(&next, 2, 2).as_deref(), Some("┌"));
    }

    #[test]
    fn trace_line_run_seeds_and_attachments() {
        // Plain run: no arms.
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
        // Non-line seeds yield None (TS throws; Rust returns None).
        assert_eq!(trace_line_run(&t, 2, 0), None, "junction");
        assert_eq!(trace_line_run(&t, 0, 5), None, "empty");
        let text = layer_from_text(&["hello"]);
        assert_eq!(trace_line_run(&text, 1, 0), None, "text");
    }

    #[test]
    fn line_drag_delta_clamps_and_reports_perpendicular() {
        // Horizontal run with LEFT/RIGHT arms: dragging moves it vertically.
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
        // Dragging a horizontal line moves it vertically.
        assert_eq!(line_drag_delta(&run, (2, 5)), (DOWN, 2));
        assert_eq!(line_drag_delta(&run, (2, 1)), (UP, 2));
        // A DOWN arm ending at y=6 pins downward drags at y=6.
        let run = LineRun {
            positions: vec![(2, 3)],
            horizontal: false,
            attachments: vec![LineAttachment {
                source: (2, 4),
                end: (2, 6),
                direction: DOWN,
            }],
        };
        // Vertical line drags horizontally; the DOWN arm does not clamp x.
        assert_eq!(line_drag_delta(&run, (5, 3)), (RIGHT, 3));
        let run = LineRun {
            positions: vec![(2, 3), (3, 3)],
            horizontal: true,
            attachments: vec![LineAttachment {
                source: (2, 4),
                end: (2, 4),
                direction: DOWN,
            }],
        };
        // Cursor past the arm end clamps to y=4 → 1 unit down.
        assert_eq!(line_drag_delta(&run, (2, 9)), (DOWN, 1));
    }

    #[test]
    fn move_line_patch_clears_moves_and_extends() {
        // Bare run: old cells cleared, shifted cells redrawn.
        let flat = layer_from_text(&["─────"]);
        let run = trace_line_run(&flat, 2, 0).expect("run");
        let patch = move_line_patch(&flat, &run, DOWN, 1);
        assert_eq!(ch(&patch, 0, 0), None);
        assert_eq!(ch(&patch, 2, 1).as_deref(), Some("─"));

        // Run with a DOWN arm: dragging UP extends the opposite side to
        // fill the gap, dragging DOWN clears the in-way arm cells.
        let mut layer2 = Layer::new();
        for x in 0..=4 {
            layer2.set(x, 3, Cell::new("─", PaintColor::Ansi(7), None));
        }
        layer2.set(2, 4, Cell::new("│", PaintColor::Ansi(7), None));
        layer2.set(2, 5, Cell::new("│", PaintColor::Ansi(7), None));
        let run = LineRun {
            positions: vec![(0, 3), (1, 3), (2, 3), (3, 3), (4, 3)],
            horizontal: true,
            attachments: vec![LineAttachment {
                source: (2, 4),
                end: (2, 5),
                direction: DOWN,
            }],
        };
        let patch = move_line_patch(&layer2, &run, UP, 1);
        assert_eq!(ch(&patch, 3, 2).as_deref(), Some("─"), "line moved up");
        assert_eq!(ch(&patch, 2, 3).as_deref(), Some("│"), "gap extended");
        let patch = move_line_patch(&layer2, &run, DOWN, 2);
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
        edge.set(
            i32::MAX,
            0,
            Cell::new("z", PaintColor::Ansi(7), None),
        );
        assert_eq!(detect_word(&edge, i32::MAX, 0), Some(vec![(i32::MAX, 0)]));
        // Box moves with huge deltas clamp instead of wrapping.
        let layer = layer_from_text(&["┌─┐", "│x│", "└─┘"]);
        let rect = Rect::new(0, 0, 3, 3);
        let (box_part, conn_part) =
            move_box_parts(&layer, &rect, &[], i32::MAX, i32::MAX);
        assert_eq!(ch(&box_part, i32::MAX, i32::MAX).as_deref(), Some("┘"));
        assert_eq!(ch(&conn_part, i32::MAX, i32::MAX), None);
        // Line drag math at extremes.
        let run = LineRun {
            positions: vec![(i32::MAX, 0)],
            horizontal: true,
            attachments: vec![],
        };
        let (dir, units) = line_drag_delta(&run, (i32::MAX, i32::MAX));
        assert_eq!(dir, DOWN);
        assert_eq!(units, i32::MAX);
        // Erasure markers still land on valid cells at the extremes.
        let patch = move_line_patch(&empty, &run, DOWN, i32::MAX);
        assert!(patch.keys().any(|k| k == (i32::MAX, 0)));
        // Negative units behave as zero: line cleared and redrawn in place.
        let flat = layer_from_text(&["──"]);
        let run = trace_line_run(&flat, 0, 0).expect("run");
        let patch = move_line_patch(&flat, &run, DOWN, -5);
        assert_eq!(ch(&patch, 0, 0).as_deref(), Some("─"));
    }

    #[test]
    fn empty_layer_yields_nulls() {
        let empty = Layer::new();
        assert_eq!(detect_word(&empty, 0, 0), None);
        assert_eq!(find_box(&empty, 0, 0), None);
        assert!(cells_in_box(&empty, &Rect::new(0, 0, 5, 5)).is_empty());
        assert_eq!(detect_line_tip(&empty, 0, 0), None);
        assert_eq!(trace_line_run(&empty, 0, 0), None);
        assert!(trace_box_attachments(&empty, &Rect::new(0, 0, 5, 5)).is_empty());
        let run = LineRun {
            positions: vec![],
            horizontal: true,
            attachments: vec![],
        };
        assert_eq!(line_drag_delta(&run, (3, 3)), (DOWN, 0));
    }
}
