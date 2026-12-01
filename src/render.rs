//! Derived art: the one per-frame node render walk.
//!
//! One frame index drives the canvas, the exports, the clipboard and the
//! select-tool picks. `render_frame` builds one overlay per document layer
//! from that frame's nodes, in z-order:
//!
//! - `Folder` draws nothing (it only carries children).
//! - `Box`/`Oval` rasterize their outline with [`crate::draw::draw_box`] /
//!   [`crate::draw::draw_ellipse`] (`style` names the box glyph set).
//! - `Line` routes its two ends with [`crate::draw::draw_line`] and puts an
//!   arrowhead on its far end.
//! - `Widget` renders the kit art with its props sampled at the frame.
//! - An object with an interior canvas (`Body::interior_inset`) paints its
//!   interior cel after its own art, and its children after that, clipped to
//!   the interior. Local interior coords are relative to the interior origin,
//!   so moving or resizing the object carries its content.
//!
//! A derived light-glyph pass then joins the shape cells of each layer (see
//! [`junctions`]). Layer cels are never folded in here: callers compose them
//! on top, so hand paint still wins over node art.

use std::collections::{BTreeMap, HashMap};

use crate::draw::{self, BoxStyle};
use crate::model::{
    Body, Cell, Document, Interp, Keyframe, Layer, LineEnd, Node, PropValue, Rect, ResolvedEnd,
    Route, Track, WidgetBody,
};
use crate::widgets::{Anim, StyleSource, widget_cells_styled_anim};

/// Four-neighbour steps, ordered up, down, left, right (the order
/// [`draw::connection_glyph`] takes its arms in).
const DIRS: [(i32, i32); 4] = [(0, -1), (0, 1), (-1, 0), (1, 0)];

/// Per-layer node art on `frame`: `overlays[i]` is layer `i`'s shapes and
/// widgets, drawn in z-order. Never persisted.
///
/// `preview` replaces a widget's rect while it is dragged, and `anim` is the
/// live clock for the canvas cache; exports, clipboard, flatten and picks pass
/// `None` so they stay hermetic.
pub fn render_frame(
    doc: &Document,
    frame: u32,
    source: StyleSource<'_>,
    preview: &[(u32, Rect)],
    anim: Option<Anim>,
) -> Vec<Layer> {
    let mut layers = vec![Layer::new(); doc.layers.len()];
    // The glyph each layer's topmost shape put at a cell. A cell a later node
    // paints over loses its shape owner, so junction rewriting can never
    // touch widget art.
    let mut owners: Vec<HashMap<(i32, i32), String>> = vec![HashMap::new(); doc.layers.len()];
    for node in doc.nodes.iter().filter(|n| node_visible(doc, n)) {
        let Some(target) = layers.get_mut(node.layer) else {
            continue;
        };
        // A child draws inside every ancestor interior, and an object's own
        // interior content inside its rect.
        let clip = node_clip(doc, node);
        if clip.is_some_and(|r| r.is_empty()) {
            continue;
        }
        let owned = &mut owners[node.layer];
        match &node.body {
            Body::Folder => {}
            Body::Box { rect, style } => {
                stamp(target, owned, &draw::draw_box(*rect, box_style(style)), clip);
            }
            Body::Oval { rect, .. } => {
                stamp(target, owned, &draw::draw_ellipse(*rect), clip);
            }
            Body::Line {
                ends,
                arrow,
                route,
                ..
            } => {
                if let Some(line) = line_layer(doc, *ends, *arrow, *route) {
                    stamp(target, owned, &line, clip);
                }
            }
            Body::Widget(body) => {
                let rect = preview
                    .iter()
                    .find(|(id, _)| *id == node.id)
                    .map_or(body.rect, |(_, r)| *r);
                let sampled = sampled_props(body, frame);
                let inst = match (&sampled, rect == body.rect) {
                    (None, true) => None,
                    _ => {
                        let mut inst = node.clone();
                        if let Some(r) = inst.rect_mut() {
                            *r = rect;
                        }
                        if let Some(props) = sampled {
                            if let Some(p) = inst.props_mut() {
                                *p = props;
                            }
                        }
                        Some(inst)
                    }
                };
                let art = widget_cells_styled_anim(
                    inst.as_ref().unwrap_or(node),
                    source.for_widget(node),
                    anim,
                );
                for ((x, y), cell) in art {
                    if !clip_allows(clip, x, y) {
                        continue;
                    }
                    target.set(x, y, cell);
                    owned.remove(&(x, y));
                }
            }
        }
        // The object's own canvas: its interior cel, in local coords, clipped
        // to the interior and to every ancestor interior. Interior content is
        // paint, never a junction source.
        if let Some(rect) = node.interior_rect() {
            let region = match clip {
                Some(c) => intersect_rects(c, rect),
                None => rect,
            };
            for ((cx, cy), cell) in node.cel(frame).entries() {
                let x = rect.x.saturating_add(cx);
                let y = rect.y.saturating_add(cy);
                if !clip_allows(Some(region), x, y) {
                    continue;
                }
                target.set(x, y, cell);
                owned.remove(&(x, y));
            }
        }
    }
    for (idx, target) in layers.iter_mut().enumerate() {
        junctions(target, &owners[idx]);
    }
    layers
}

/// [`render_frame`] through the document's own embedded styles only: the
/// hermetic path exporters, the CLI and tests use.
pub fn overlays(doc: &Document, frame: u32) -> Vec<Layer> {
    render_frame(
        doc,
        frame,
        StyleSource {
            embedded: &doc.styles,
            library: None,
        },
        &[],
        None,
    )
}

/// Art of exactly `ids` (and their descendants) on `frame`, one layer per
/// document layer. Every other object is dropped first, so the result is
/// what those objects paint and nothing else — the hover tint, the object
/// highlight and the flatten path all read it.
pub fn render_nodes(
    doc: &Document,
    frame: u32,
    source: StyleSource<'_>,
    ids: &[u32],
    preview: &[(u32, Rect)],
    anim: Option<Anim>,
) -> Vec<Layer> {
    let mut family: Vec<u32> = Vec::new();
    for id in ids {
        for member in doc.node_family(*id) {
            if !family.contains(&member) {
                family.push(member);
            }
        }
    }
    let mut scoped = doc.clone();
    scoped.nodes.retain(|n| family.contains(&n.id));
    render_frame(&scoped, frame, source, preview, anim)
}

/// Paint a pure patch into a layer and record which cells its topmost shape
/// now owns. Cells outside `clip` are skipped.
fn stamp(
    target: &mut Layer,
    owned: &mut HashMap<(i32, i32), String>,
    patch: &Layer,
    clip: Option<Rect>,
) {
    for ((x, y), cell) in patch.entries() {
        if !clip_allows(clip, x, y) {
            continue;
        }
        owned.insert((x, y), cell.ch.clone());
        target.set(x, y, cell);
    }
}

/// A node draws only when it and every ancestor are visible: hiding a folder
/// or an object hides its whole family (the eye is a subtree switch).
pub fn node_visible(doc: &Document, node: &Node) -> bool {
    if !node.visible {
        return false;
    }
    let mut cur = node.parent;
    let mut guard = 0usize;
    while let Some(pid) = cur {
        guard += 1;
        if guard > doc.nodes.len() {
            break;
        }
        let Some(parent) = doc.node(pid) else {
            break;
        };
        if !parent.visible {
            return false;
        }
        cur = parent.parent;
    }
    true
}

/// Where a node may draw: the intersection of every ancestor's interior rect.
/// `None` means no ancestor has an interior (the whole canvas); an empty rect
/// means nothing of it is visible.
pub fn node_clip(doc: &Document, node: &Node) -> Option<Rect> {
    let mut clip: Option<Rect> = None;
    let mut cur = node.parent;
    let mut guard = 0usize;
    while let Some(pid) = cur {
        guard += 1;
        if guard > doc.nodes.len() {
            break;
        }
        let Some(parent) = doc.node(pid) else {
            break;
        };
        if let Some(interior) = parent.interior_rect() {
            clip = Some(match clip {
                None => interior,
                Some(c) => intersect_rects(c, interior),
            });
        }
        cur = parent.parent;
    }
    clip
}

/// True when `(x, y)` survives `clip` (`None` clips nothing).
pub(crate) fn clip_allows(clip: Option<Rect>, x: i32, y: i32) -> bool {
    clip.is_none_or(|r| r.contains(x, y))
}

/// Two rects' overlap; empty (zero-sized) when they do not meet.
pub fn intersect_rects(a: Rect, b: Rect) -> Rect {
    let x0 = a.x.max(b.x);
    let y0 = a.y.max(b.y);
    let x1 = a.right().min(b.right());
    let y1 = a.bottom().min(b.bottom());
    if x1 < x0 || y1 < y0 {
        return Rect::new(x0, y0, 0, 0);
    }
    Rect::from_points(x0, y0, x1, y1)
}

/// Glyph set for a box/oval `style` string; an unknown or empty name is the
/// light set (the file default).
fn box_style(name: &str) -> BoxStyle {
    match name.trim().to_ascii_lowercase().as_str() {
        "heavy" | "bold" => BoxStyle::Heavy,
        "double" | "hollow" => BoxStyle::Double,
        "rounded" | "round" => BoxStyle::Rounded,
        "ascii" => BoxStyle::Ascii,
        _ => BoxStyle::Light,
    }
}

/// One line node's cells: the orthogonal route between its resolved ends plus
/// an optional arrowhead on the second end. `None` when an attached end's
/// target vanished (the line has nowhere to go).
///
/// An elbow leaves an attached side perpendicular to it; two attached ends on
/// parallel sides route as a three-leg Z so both ends still meet their side
/// head-on. Between two free ends the longer axis turns first; `Route` can pin
/// that first axis.
pub fn line_layer(doc: &Document, ends: [LineEnd; 2], arrow: bool, route: Route) -> Option<Layer> {
    let a = ends[0].resolve(doc)?;
    let b = ends[1].resolve(doc)?;
    let points = line_waypoints(a, b, route);
    let mut cells: std::collections::HashSet<(i32, i32)> = std::collections::HashSet::new();
    for pair in points.windows(2) {
        let (x0, y0) = pair[0];
        let (x1, y1) = pair[1];
        if x0 == x1 {
            for y in y0.min(y1)..=y0.max(y1) {
                cells.insert((x0, y));
            }
        } else {
            for x in x0.min(x1)..=x0.max(x1) {
                cells.insert((x, y0));
            }
        }
    }
    let mut out = Layer::new();
    let mut sorted: Vec<(i32, i32)> = cells.iter().copied().collect();
    sorted.sort_unstable();
    for (x, y) in sorted {
        let arm = |dx: i32, dy: i32| cells.contains(&(x.saturating_add(dx), y.saturating_add(dy)));
        let (up, down, left, right) = (arm(0, -1), arm(0, 1), arm(-1, 0), arm(1, 0));
        let ch = draw::connection_glyph(up, down, left, right).unwrap_or(if up || down {
            "│"
        } else {
            "─"
        });
        out.set(x, y, Cell::new(ch, draw::draw_fg(), draw::DRAW_BG));
    }
    if arrow {
        let ch = match b.dir {
            Some(d) if d.0 > 0 => "◄",
            Some(d) if d.0 < 0 => "►",
            Some(d) if d.1 > 0 => "▲",
            Some(_) => "▼",
            // A free end points along the last leg's approach.
            None => {
                let prev = points
                    .get(points.len().saturating_sub(2))
                    .copied()
                    .unwrap_or(a.pos);
                if prev == b.pos {
                    "▼"
                } else if prev.0 == b.pos.0 {
                    if b.pos.1 < prev.1 { "▲" } else { "▼" }
                } else if b.pos.0 < prev.0 {
                    "◄"
                } else {
                    "►"
                }
            }
        };
        out.set(b.pos.0, b.pos.1, Cell::new(ch, draw::draw_fg(), draw::DRAW_BG));
    }
    Some(out)
}

/// Orthogonal waypoints between two resolved ends. Consecutive points always
/// share one axis, so the path is axis-aligned runs.
fn line_waypoints(a: ResolvedEnd, b: ResolvedEnd, route: Route) -> Vec<(i32, i32)> {
    let horizontal = (b.pos.0 as i64 - a.pos.0 as i64).abs()
        >= (b.pos.1 as i64 - a.pos.1 as i64).abs();
    let a_h = a.dir.is_some_and(|d| d.0 != 0);
    let b_h = b.dir.is_some_and(|d| d.0 != 0);
    match (a.dir.is_some(), b.dir.is_some()) {
        // Both attached on horizontal sides: a Z, so each end meets its side
        // head-on.
        (true, true) if a_h && b_h => {
            if a.pos.1 == b.pos.1 {
                vec![a.pos, b.pos]
            } else {
                let mx = (a.pos.0 as i64 + b.pos.0 as i64) / 2;
                let mx = mx.clamp(i32::MIN as i64, i32::MAX as i64) as i32;
                vec![a.pos, (mx, a.pos.1), (mx, b.pos.1), b.pos]
            }
        }
        // Both attached on vertical sides.
        (true, true) if !a_h && !b_h => {
            if a.pos.0 == b.pos.0 {
                vec![a.pos, b.pos]
            } else {
                let my = (a.pos.1 as i64 + b.pos.1 as i64) / 2;
                let my = my.clamp(i32::MIN as i64, i32::MAX as i64) as i32;
                vec![a.pos, (a.pos.0, my), (b.pos.0, my), b.pos]
            }
        }
        _ => {
            let horizontal_first = route.horizontal_first(a, b, horizontal);
            if a.pos.1 == b.pos.1 || a.pos.0 == b.pos.0 {
                vec![a.pos, b.pos]
            } else if horizontal_first {
                vec![a.pos, (b.pos.0, a.pos.1), b.pos]
            } else {
                vec![a.pos, (a.pos.0, b.pos.1), b.pos]
            }
        }
    }
}

/// Join the shape cells of one layer: line ends bind to whatever light
/// perimeter they touch, and crossing or abutting light glyphs merge into
/// `├ ┤ ┬ ┴ ┼`.
///
/// Derived, never stored: only cells whose topmost contributor is a shape
/// node take part, so widget art and painted cels are never re-glyphed. The
/// connection tables are `draw`'s, so this agrees with the pencil's
/// `snap_patch` rule for the light set. Heavy, double, rounded and ASCII
/// corners and arrowheads are not in the light set and stay as drawn.
fn junctions(overlay: &mut Layer, owned: &HashMap<(i32, i32), String>) {
    if owned.is_empty() {
        return;
    }
    let mut cells: Vec<(i32, i32)> = owned.keys().copied().collect();
    cells.sort_unstable();

    // Connect: a side that points across gains the arm the other side already
    // offers, one step at a time so a chain of shapes settles in order.
    for &(x, y) in &cells {
        for d in DIRS {
            let Some(cur) = shape_cell(overlay, owned, x, y) else {
                break;
            };
            let (nx, ny) = (x.saturating_add(d.0), y.saturating_add(d.1));
            let Some(adj) = shape_cell(overlay, owned, nx, ny) else {
                continue;
            };
            let back = (-d.0, -d.1);
            if draw::connects(&adj.ch, back) && !draw::connects(&cur.ch, d) {
                set_glyph(overlay, x, y, draw::connect(&cur.ch, d));
            }
            if draw::connects(&cur.ch, d) && !draw::connects(&adj.ch, back) {
                set_glyph(overlay, nx, ny, draw::connect(&adj.ch, back));
            }
        }
    }

    // Normalize: the glyph that matches the arms pointing back at this cell,
    // twice so a run settles regardless of iteration order.
    for _ in 0..2 {
        for &(x, y) in &cells {
            let Some(cur) = shape_cell(overlay, owned, x, y) else {
                continue;
            };
            let mut arms = [false; 4];
            for (i, d) in DIRS.iter().enumerate() {
                let (nx, ny) = (x.saturating_add(d.0), y.saturating_add(d.1));
                if let Some(adj) = shape_cell(overlay, owned, nx, ny) {
                    arms[i] = draw::connects(&adj.ch, (-d.0, -d.1));
                } else if owned.contains_key(&(nx, ny)) {
                    // A styled neighbour (rounded corner, heavy run, arrow)
                    // still abuts this cell: keep the arm instead of
                    // normalizing it away.
                    arms[i] = true;
                }
            }
            if let Some(glyph) = draw::connection_glyph(arms[0], arms[1], arms[2], arms[3]) {
                if glyph != cur.ch {
                    set_glyph(overlay, x, y, glyph.to_string());
                }
            }
        }
    }
}

/// A cell's light cell, only while it still belongs to a shape node.
fn shape_cell(
    overlay: &Layer,
    owned: &HashMap<(i32, i32), String>,
    x: i32,
    y: i32,
) -> Option<Cell> {
    if !owned.contains_key(&(x, y)) {
        return None;
    }
    overlay.get(x, y).filter(|c| draw::is_light_box(&c.ch))
}

/// Re-glyph one cell, keeping its colour and text attributes.
fn set_glyph(layer: &mut Layer, x: i32, y: i32, ch: String) {
    if let Some(mut cell) = layer.get(x, y) {
        if cell.ch != ch {
            cell.ch = ch;
            layer.set(x, y, cell);
        }
    }
}

/// Widget props with every track sampled at `frame`. `None` when the widget
/// animates nothing, so the common node renders exactly as stored.
fn sampled_props(body: &WidgetBody, frame: u32) -> Option<BTreeMap<String, PropValue>> {
    if body.anim.is_empty() {
        return None;
    }
    let mut props = body.props.clone();
    for (key, track) in &body.anim.props {
        if let Some(value) = sample_track(track, frame) {
            props.insert(key.clone(), value);
        }
    }
    Some(props)
}

/// One track's value at `frame`: the nearest earlier keyframe on a hold, the
/// interpolation between neighbours on a linear track. Only integers ramp;
/// text, flags and list values hold.
fn sample_track(track: &Track, frame: u32) -> Option<PropValue> {
    let mut keys: Vec<&Keyframe> = track.keys.iter().collect();
    keys.sort_by_key(|k| k.frame);
    let first = keys.first()?;
    if frame <= first.frame {
        return Some(first.value.clone());
    }
    let mut prev = first;
    for key in keys.iter().skip(1) {
        if key.frame > frame {
            return Some(match track.interp {
                Interp::Hold => prev.value.clone(),
                Interp::Linear => lerp(&prev.value, &key.value, frame - prev.frame, key.frame - prev.frame),
            });
        }
        prev = key;
    }
    Some(prev.value.clone())
}

fn lerp(a: &PropValue, b: &PropValue, step: u32, span: u32) -> PropValue {
    match (a, b) {
        (PropValue::Int(x), PropValue::Int(y)) => {
            let span = span.max(1) as i128;
            let delta = *y as i128 - *x as i128;
            let value = *x as i128 + delta * step as i128 / span;
            PropValue::Int(value.clamp(i64::MIN as i128, i64::MAX as i128) as i64)
        }
        _ => a.clone(),
    }
}
