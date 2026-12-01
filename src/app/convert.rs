//! Object ↔ paint conversion: flatten the selected objects into their layer
//! (characters), and turn detected characters of a cell selection into shape
//! objects. Both are one undo entry and never convert anything implicitly.

use std::collections::HashSet;

use omaframe::draw::BoxStyle;
use omaframe::entity;
use omaframe::model::{Body, Cell, Layer, Node, Rect, Route};
use omaframe::render;

use super::*;

impl App {
    /// Edit ▸ Convert to characters: bake the selected objects (with their
    /// interiors and children) into their layer's paint and drop the nodes.
    pub fn convert_to_characters(&mut self) {
        let ids = self.sel.ids().to_vec();
        if ids.is_empty() {
            self.set_status("convert · no objects selected");
            return;
        }
        let mut remove: HashSet<u32> = HashSet::new();
        for family in self.doc.node_families(&ids) {
            remove.extend(family);
        }
        let snapshot = Some(self.doc.nodes.clone());
        let overlays = render::render_nodes(
            &self.doc,
            self.frame,
            self.style_source(),
            &ids,
            &[],
            None,
        );
        let patches: Vec<(usize, Layer)> = overlays
            .into_iter()
            .enumerate()
            .filter(|(_, layer)| !layer.is_empty())
            .collect();
        let n = remove.len();
        self.detach_from(&remove);
        self.doc.nodes.retain(|node| !remove.contains(&node.id));
        let selection = self.sel.clone();
        if self.commit_layer_patches(&patches, selection, snapshot) {
            self.dirty = true;
        }
        self.clear_selection_state();
        self.set_status(format!("converted {n} object(s) to characters"));
    }

    /// Edit ▸ Convert to shape: detect boxes and lines among the selected
    /// cells of the current canvas, create shape nodes for them, move the
    /// detected paint into the nodes and attach connector ends.
    pub fn convert_to_shape(&mut self) {
        let selected: HashSet<(i32, i32)> = self.sel.cells().iter().copied().collect();
        if selected.is_empty() {
            self.set_status("convert · no box or line in the selection");
            return;
        }
        let view = self.canvas_cells();
        let snapshot = self.doc.nodes.clone();
        let layer = self.doc.active();
        let parent = self.entered_id();
        let mut patch = Layer::new();
        let mut boxes: Vec<Rect> = Vec::new();
        let mut created = 0usize;

        // Boxes first: a verified perimeter entirely inside the selection.
        let mut seeds: Vec<(i32, i32)> = selected.iter().copied().collect();
        seeds.sort_unstable_by_key(|(x, y)| (*y, *x));
        for (x, y) in &seeds {
            let Some(hit) = entity::find_box(&view, *x, *y) else {
                continue;
            };
            if boxes.contains(&hit.rect) || !Self::perimeter_selected(&hit.rect, &selected) {
                continue;
            }
            let id = self.doc.next_node_id();
            let mut node = Node::shape(
                id,
                layer,
                Body::Box {
                    rect: hit.rect,
                    style: style_word(hit.style.unwrap_or(BoxStyle::Light)).to_string(),
                },
            );
            node.parent = parent;
            node.name = format!("box {}", boxes.len() + 1);
            // Border out of the paint; interior characters into the node's
            // own canvas (local to the interior origin).
            for cell in Self::perimeter_cells(&hit.rect) {
                if view.get(cell.0, cell.1).is_some() {
                    patch.set(cell.0, cell.1, Cell::erased());
                }
            }
            for ((cx, cy), cell) in view.entries() {
                let inside = hit.rect.contains(cx, cy)
                    && !(cx == hit.rect.x
                        || cx == hit.rect.right()
                        || cy == hit.rect.y
                        || cy == hit.rect.bottom());
                if !inside {
                    continue;
                }
                patch.set(cx, cy, Cell::erased());
                node.cel_mut(0).set(
                    cx - (hit.rect.x + 1),
                    cy - (hit.rect.y + 1),
                    cell,
                );
            }
            boxes.push(hit.rect);
            self.doc.nodes.push(node);
            created += 1;
        }

        // Then lines: connected runs of line glyphs left outside every box.
        let mut owned: HashSet<(i32, i32)> = HashSet::new();
        for (x, y) in &seeds {
            if owned.contains(&(*x, *y)) || Self::in_any_box(&boxes, *x, *y) {
                continue;
            }
            let Some(trace) = entity::trace_line_entity(&view, *x, *y) else {
                continue;
            };
            let cells: Vec<(i32, i32)> = trace
                .into_iter()
                .filter(|p| selected.contains(p) && !Self::in_any_box(&boxes, p.0, p.1))
                .collect();
            if cells.len() < 2 || cells.iter().any(|p| owned.contains(p)) {
                continue;
            }
            let Some((a, b, arrow_at_b)) = Self::line_ends(&view, &cells) else {
                continue;
            };
            let id = self.doc.next_node_id();
            let ends = [self.end_at(a, id), self.end_at(b, id)];
            let mut node = Node::shape(
                id,
                layer,
                Body::Line {
                    ends,
                    arrow: arrow_at_b,
                    style: style_word(BoxStyle::Light).to_string(),
                    route: Route::Auto,
                },
            );
            node.parent = parent;
            node.name = format!("line {}", created + 1);
            for p in &cells {
                patch.set(p.0, p.1, Cell::erased());
                owned.insert(*p);
            }
            self.doc.nodes.push(node);
            created += 1;
        }

        if created == 0 {
            self.doc.nodes = snapshot;
            self.set_status("convert · no box or line in the selection");
            return;
        }
        let selection = self.sel.clone();
        let patches: Vec<(usize, Layer)> = vec![(layer, patch)];
        if self.commit_layer_patches(&patches, selection, Some(snapshot)) {
            self.dirty = true;
        }
        self.clear_selection_state();
        self.set_status(format!("converted to {created} shape(s)"));
    }

    /// True when every perimeter cell of `rect` is part of the selection.
    fn perimeter_selected(rect: &Rect, selected: &HashSet<(i32, i32)>) -> bool {
        Self::perimeter_cells(rect)
            .into_iter()
            .all(|p| selected.contains(&p))
    }

    /// Border cells of a rect (no repeats).
    fn perimeter_cells(rect: &Rect) -> Vec<(i32, i32)> {
        let mut out = Vec::new();
        if rect.w == 0 || rect.h == 0 {
            return out;
        }
        for x in rect.x..=rect.right() {
            out.push((x, rect.y));
            if rect.h > 1 {
                out.push((x, rect.bottom()));
            }
        }
        for y in rect.y..=rect.bottom() {
            out.push((rect.x, y));
            if rect.w > 1 {
                out.push((rect.right(), y));
            }
        }
        out.sort_unstable();
        out.dedup();
        out
    }

    fn in_any_box(boxes: &[Rect], x: i32, y: i32) -> bool {
        boxes.iter().any(|r| r.contains(x, y))
    }

    /// The two extreme cells of a traced run, as line ends: the pair farthest
    /// apart. The arrow tip (if any) is always the second end.
    fn line_ends(view: &Layer, cells: &[(i32, i32)]) -> Option<LineEnds> {
        let mut best: Option<(LineEnds, i64)> = None;
        for (i, a) in cells.iter().enumerate() {
            for b in cells.iter().skip(i + 1) {
                let d = (a.0 as i64 - b.0 as i64).abs() + (a.1 as i64 - b.1 as i64).abs();
                if best.is_none_or(|(_, bd)| d > bd) {
                    best = Some(((*a, *b, false), d));
                }
            }
        }
        let ((a, b, _), _) = best?;
        let is_arrow = |p: (i32, i32)| {
            view.get(p.0, p.1)
                .is_some_and(|c| entity::is_arrow(&c.ch))
        };
        if is_arrow(a) && !is_arrow(b) {
            Some((b, a, true))
        } else {
            Some((a, b, is_arrow(b)))
        }
    }
}

/// One detected line: end a, end b, and whether b carries the arrowhead.
type LineEnds = ((i32, i32), (i32, i32), bool);

/// Wire style word for a detected box style.
fn style_word(style: BoxStyle) -> &'static str {
    match style {
        BoxStyle::Light => "light",
        BoxStyle::Heavy => "heavy",
        BoxStyle::Double => "double",
        BoxStyle::Rounded => "rounded",
        BoxStyle::Ascii => "ascii",
    }
}
