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
//!
//! A derived light-glyph pass then joins the shape cells of each layer (see
//! [`junctions`]). Layer cels are never folded in here: callers compose them
//! on top, so hand paint still wins over node art.

use std::collections::{BTreeMap, HashMap};

use crate::draw::{self, BoxStyle};
use crate::model::{
    Body, Cell, Document, Interp, Keyframe, Layer, LineEnd, PropValue, Rect, Route, Track,
    WidgetBody,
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
    for node in doc.nodes.iter().filter(|n| n.visible) {
        let Some(target) = layers.get_mut(node.layer) else {
            continue;
        };
        let owned = &mut owners[node.layer];
        match &node.body {
            Body::Folder => {}
            Body::Box { rect, style } => {
                stamp(target, owned, &draw::draw_box(*rect, box_style(style)));
            }
            Body::Oval { rect, .. } => {
                stamp(target, owned, &draw::draw_ellipse(*rect));
            }
            Body::Line {
                ends,
                arrow,
                route,
                ..
            } => {
                stamp(target, owned, &line_layer(*ends, *arrow, *route));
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
                    target.set(x, y, cell);
                    owned.remove(&(x, y));
                }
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

/// Paint a pure patch into a layer and record which cells its topmost shape
/// now owns.
fn stamp(target: &mut Layer, owned: &mut HashMap<(i32, i32), String>, patch: &Layer) {
    for ((x, y), cell) in patch.entries() {
        owned.insert((x, y), cell.ch.clone());
        target.set(x, y, cell);
    }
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

/// One line node's cells: the elbow between its ends plus an optional
/// arrowhead on the second end.
///
/// An orthogonal route turns along the longer axis first, which makes the
/// bend independent of the end order. A `straight` route between ends that
/// differ on both axes falls back to that elbow: the light glyph set has no
/// 45° characters.
fn line_layer(ends: [LineEnd; 2], arrow: bool, route: Route) -> Layer {
    let (a, b) = (ends[0], ends[1]);
    let horizontal_first = match route {
        Route::Orthogonal | Route::Straight => {
            (b.x as i64 - a.x as i64).abs() >= (b.y as i64 - a.y as i64).abs()
        }
    };
    let mut out = draw::draw_line(a.x, a.y, b.x, b.y, horizontal_first);
    if arrow {
        let ch = arrow_head(a, b, horizontal_first);
        out.set(b.x, b.y, Cell::new(ch, draw::draw_fg(), draw::DRAW_BG));
    }
    out
}

/// Arrowhead for the approach into `b` (tools-spec §4.3): a bend turns the
/// head along the last leg, a zero-length line points down like a dot.
fn arrow_head(a: LineEnd, b: LineEnd, horizontal_first: bool) -> &'static str {
    if a.x == b.x && a.y == b.y {
        return "▼";
    }
    let vertical = if a.x == b.x {
        true
    } else if a.y == b.y {
        false
    } else {
        horizontal_first
    };
    if vertical {
        if b.y < a.y { "▲" } else { "▼" }
    } else if b.x < a.x {
        "◄"
    } else {
        "►"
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
                let Some(adj) =
                    shape_cell(overlay, owned, x.saturating_add(d.0), y.saturating_add(d.1))
                else {
                    continue;
                };
                arms[i] = draw::connects(&adj.ch, (-d.0, -d.1));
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
