//! `.oframe` read/write.
//!
//! v4 nests objects under their layer (and their parent), stores one cel per
//! frame per canvas and carries the one frame index that shapes drawing,
//! export and playback. v1–v3 files load as a single-frame v4 document: their
//! flat layer cells become `cels[0]` and their widget list becomes widget
//! nodes in the same z-order. Saving always writes v4.

use std::collections::{BTreeMap, BTreeSet, HashSet};

use serde::{Deserialize, Serialize};

use super::frames::DEFAULT_FPS;
use super::{
    Body, Cel, Document, FILE_VERSION, Frame, Frames, Interp, Keyframe, Layer, LegacyWidget,
    LineEnd, LoopMode, MIN_FILE_VERSION, ModelError, NamedLayer, Node, PropValue, Rect, Route,
    Side, Track, Tracks, has_oframe_extension, is_theme_name, looks_like_hex,
    sanitize_doc_name, validate_cell_shape,
};
use crate::widgets::StyleDef;

/// Wire color. `Int` is the legacy v1 ANSI slot (converted to its theme name
/// on load); `Name` is a theme variable. Hex is not a colour here: it is
/// rejected with a loud error.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(untagged)]
enum FileColor {
    Int(i8),
    Name(String),
}

/// Wire cell: schema `{x, y, ch, fg, bg}` plus optional text attributes.
/// `bold`/`italic` default false and are omitted on save when off. `fg`/`bg`
/// are theme variable names; `bg` is `null` for transparent. Legacy v1
/// integer slots are converted on load. Bad values become
/// [`ModelError::BadColor`], never a silent clamp.
#[derive(Debug, Serialize, Deserialize)]
struct FileCell {
    x: i32,
    y: i32,
    ch: String,
    fg: FileColor,
    bg: Option<FileColor>,
    #[serde(default, skip_serializing_if = "is_false")]
    bold: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    italic: bool,
}

/// One canvas's content on one frame: a cell array or the literal `"hold"`.
#[derive(Debug, Serialize, Deserialize)]
#[serde(untagged)]
enum FileCels {
    Hold(String),
    Cells(Vec<FileCell>),
}

/// One line end on the wire: `{x, y}` (free) or `{attach, side, offset}`
/// (bound to an object's side).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(untagged)]
enum FileEnd {
    Point(FilePoint),
    Attached(FileAttach),
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
struct FilePoint {
    x: i32,
    y: i32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct FileAttach {
    attach: u32,
    side: String,
    #[serde(default)]
    offset: i32,
}

/// One keyframe on the wire.
#[derive(Debug, Serialize, Deserialize)]
struct FileKey {
    frame: u32,
    value: PropValue,
}

/// One property's keyframes on the wire.
#[derive(Debug, Serialize, Deserialize)]
struct FileTrack {
    #[serde(default)]
    keys: Vec<FileKey>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    interp: Option<String>,
}

/// One object on the wire. Fields not used by a node's `type` are omitted.
#[derive(Debug, Default, Serialize, Deserialize)]
struct FileNode {
    id: u32,
    #[serde(rename = "type")]
    node_type: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    name: String,
    #[serde(default = "default_true", skip_serializing_if = "is_true")]
    visible: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    locked: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    x: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    y: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    w: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    h: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    a: Option<FileEnd>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    b: Option<FileEnd>,
    #[serde(default, skip_serializing_if = "is_false")]
    arrow: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    route: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    style: Option<String>,
    #[serde(rename = "kind", default, skip_serializing_if = "Option::is_none")]
    widget_kind: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    props: Option<BTreeMap<String, PropValue>>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    roles: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    style_set: Option<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    anim: BTreeMap<String, FileTrack>,
    /// Interior canvases (one cel per frame), omitted when the node has none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    cels: Option<Vec<FileCels>>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    nodes: Vec<FileNode>,
}

#[derive(Debug, Serialize, Deserialize)]
struct FileLayer {
    name: String,
    visible: bool,
    /// v4 per-frame content, one entry per frame.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    cels: Vec<FileCels>,
    /// v4 nested objects for this layer.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    nodes: Vec<FileNode>,
    /// v1–v3 flat cells (frame 0).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    cells: Vec<FileCell>,
}

#[derive(Debug, Serialize, Deserialize)]
struct FileFrame {
    ms: u32,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    name: String,
}

/// A v3 widget record.
#[derive(Debug, Serialize, Deserialize)]
struct FileWidget {
    id: u32,
    kind: String,
    layer: String,
    x: i32,
    y: i32,
    w: u32,
    h: u32,
    #[serde(default)]
    props: BTreeMap<String, PropValue>,
    #[serde(default)]
    roles: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    parent: Option<u32>,
    /// Widget style name; omitted when the built-in `omarchy` style.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    style_set: Option<String>,
}

/// v1/v2 widget record: art lived in layer cells; `label`/`style` were the
/// parametric source. Read-only legacy shape.
#[derive(Debug, Serialize, Deserialize)]
struct LegacyFileWidget {
    kind: String,
    x: i32,
    y: i32,
    w: u32,
    h: u32,
    #[serde(default)]
    label: String,
    #[serde(default)]
    style: String,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(untagged)]
enum FileWidgetWire {
    V3(FileWidget),
    Legacy(LegacyFileWidget),
}

#[derive(Debug, Serialize, Deserialize)]
struct FileGrid {
    w: u32,
    h: u32,
}

fn default_true() -> bool {
    true
}

fn is_true(b: &bool) -> bool {
    *b
}

fn is_false(b: &bool) -> bool {
    !b
}

fn default_fps() -> u32 {
    DEFAULT_FPS
}

fn default_palette_tab() -> String {
    "outlines".to_string()
}

#[derive(Debug, Serialize, Deserialize)]
struct FilePreview {
    #[serde(default = "default_true")]
    dark: bool,
}

impl Default for FilePreview {
    fn default() -> Self {
        Self { dark: true }
    }
}

/// Shadow of the on-disk schema. Field order matches `schema.json`
/// (`version, name, grid, fps, loop, frames, layers, widgets, styles,
/// preview, paletteTab, activeLayer`) so saves are deterministic. Unknown
/// keys are ignored on load; v1–v3 fields stay readable (`layers[].cells`,
/// `widgets`).
#[derive(Debug, Serialize, Deserialize)]
struct FileDoc {
    version: u32,
    name: String,
    grid: FileGrid,
    #[serde(default = "default_fps")]
    fps: u32,
    #[serde(rename = "loop", default, skip_serializing_if = "Option::is_none")]
    loop_mode: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    frames: Vec<FileFrame>,
    layers: Vec<FileLayer>,
    /// v1–v3 widget list; v4 nests widget nodes under their layer.
    #[serde(default, skip_serializing)]
    widgets: Vec<FileWidgetWire>,
    /// Embedded style definitions for non-built-in styles the document uses.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    styles: BTreeMap<String, StyleDef>,
    #[serde(default)]
    preview: FilePreview,
    #[serde(default = "default_palette_tab", rename = "paletteTab")]
    palette_tab: String,
    /// Paint-target layer; absent in older files (defaults to top).
    #[serde(default, rename = "activeLayer")]
    active_layer: Option<usize>,
}

// ---------------------------------------------------------------------------
// Colors and cells
// ---------------------------------------------------------------------------

/// Parse one wire color as `which` (`"fg"` / `"bg"`) for error messages: a
/// legacy v1 slot (converted to its theme name) or a theme variable. Hex is
/// rejected because theme colours resolve live and a fixed value would drift.
fn file_color_to_paint(
    fc: &FileColor,
    which: &str,
    x: i32,
    y: i32,
) -> Result<super::PaintColor, ModelError> {
    match fc {
        FileColor::Int(slot) if (0..=15).contains(slot) => crate::theme::name_for_slot(*slot as u8)
            .map(super::PaintColor::theme)
            .ok_or_else(|| {
                ModelError::BadColor(format!(
                    "{which} of cell ({x}, {y}): slot {slot} has no theme name"
                ))
            }),
        FileColor::Int(slot) => Err(ModelError::BadColor(format!(
            "{which} of cell ({x}, {y}): slot {slot} is not 0-15"
        ))),
        FileColor::Name(s) if looks_like_hex(s) => Err(ModelError::BadColor(format!(
            "{which} of cell ({x}, {y}): hex colour {s:?} is not supported — theme \
             colours resolve against the live theme, so there is no faithful fixed \
             value; use a theme name like \"red\""
        ))),
        FileColor::Name(s) => {
            let lower = s.to_ascii_lowercase();
            if is_theme_name(&lower) {
                Ok(super::PaintColor::theme(lower))
            } else {
                Err(ModelError::BadColor(format!(
                    "{which} of cell ({x}, {y}): {s:?} is not a theme name"
                )))
            }
        }
    }
}

fn file_cell_to_validated(fc: &FileCell) -> Result<Option<super::Cell>, ModelError> {
    let fg = file_color_to_paint(&fc.fg, "fg", fc.x, fc.y)?;
    let bg = match &fc.bg {
        None => None,
        // `-1` is the legacy v1 transparent spelling.
        Some(FileColor::Int(-1)) => None,
        Some(c) => Some(file_color_to_paint(c, "bg", fc.x, fc.y)?),
    };
    validate_cell_shape(&fc.ch)?;
    // Transparent and zero-width entries compose identically to absent, so
    // the sparse layer simply omits them — unless a background paints a
    // coloured blank.
    if super::width_of(&fc.ch) == 0 || (super::is_transparent_ch(&fc.ch) && bg.is_none()) {
        return Ok(None);
    }
    Ok(Some(super::Cell {
        ch: fc.ch.clone(),
        fg,
        bg,
        bold: fc.bold,
        italic: fc.italic,
    }))
}

fn paint_to_file(c: &super::PaintColor) -> FileColor {
    FileColor::Name(c.name().to_string())
}

fn paint_bg_to_file(bg: &Option<super::PaintColor>) -> Option<FileColor> {
    bg.as_ref().map(paint_to_file)
}

/// File cells → a sparse layer. File order is significant: duplicate
/// `(x, y)` = last wins, and overlapping wide anchors resolve the same way.
fn cells_to_layer(cells: &[FileCell]) -> Result<Layer, ModelError> {
    let mut layer = Layer::new();
    for fc in cells {
        if let Some(cell) = file_cell_to_validated(fc)? {
            layer.paint_one(fc.x, fc.y, &cell);
        }
    }
    Ok(layer)
}

/// A sparse layer → file cells sorted by `(y, x)`, validating every cell.
fn layer_to_cells(layer: &Layer) -> Result<Vec<FileCell>, ModelError> {
    let mut cells: Vec<((i32, i32), &super::Cell)> = layer
        .entries_ref()
        .filter(|(_, c)| !c.is_transparent() && c.width() != 0)
        .collect();
    cells.sort_unstable_by_key(|((x, y), _)| (*y, *x));
    let mut out = Vec::with_capacity(cells.len());
    for ((x, y), c) in cells {
        c.validate()?;
        out.push(FileCell {
            x,
            y,
            ch: c.ch.clone(),
            fg: paint_to_file(&c.fg),
            bg: paint_bg_to_file(&c.bg),
            bold: c.bold,
            italic: c.italic,
        });
    }
    Ok(out)
}

// ---------------------------------------------------------------------------
// Cels
// ---------------------------------------------------------------------------

/// Decode one layer/node cel list into exactly `nframes` cels: short lists
/// pad with holds, long ones truncate (reported, never fatal).
fn cels_from_wire(
    wire: &[FileCels],
    nframes: usize,
    what: &str,
    warnings: &mut Vec<String>,
) -> Result<Vec<Cel>, ModelError> {
    if wire.len() != nframes {
        warnings.push(format!(
            "{what}: {} cels for {nframes} frame(s); {}",
            wire.len(),
            if wire.len() > nframes {
                "extra cels ignored"
            } else {
                "missing cels hold"
            }
        ));
    }
    let mut cels = Vec::with_capacity(nframes);
    for entry in wire.iter().take(nframes) {
        cels.push(match entry {
            FileCels::Hold(word) if word.eq_ignore_ascii_case("hold") => Cel::Hold,
            FileCels::Hold(word) => {
                return Err(ModelError::BadGeometry(format!(
                    "{what}: cel value {word:?} is not \"hold\""
                )))
            }
            FileCels::Cells(cells) => Cel::Own(cells_to_layer(cells)?),
        });
    }
    while cels.len() < nframes {
        cels.push(Cel::Hold);
    }
    Ok(cels)
}

/// Encode exactly one cel per frame (`hold` reuses the nearest earlier own).
fn cels_to_wire(cels: &[Cel], nframes: usize) -> Result<Vec<FileCels>, ModelError> {
    let mut out = Vec::with_capacity(nframes);
    for idx in 0..nframes {
        out.push(match cels.get(idx) {
            Some(Cel::Own(layer)) => FileCels::Cells(layer_to_cells(layer)?),
            _ => FileCels::Hold("hold".to_string()),
        });
    }
    Ok(out)
}

// ---------------------------------------------------------------------------
// Load
// ---------------------------------------------------------------------------

fn validate_rect(what: &str, w: u32, h: u32) -> Result<(), ModelError> {
    if w == 0 || h == 0 {
        return Err(ModelError::BadGeometry(format!(
            "{what} is {w}x{h} (want >= 1x1)"
        )));
    }
    Ok(())
}

fn node_rect(f: &FileNode) -> Result<Rect, ModelError> {
    match (f.x, f.y, f.w, f.h) {
        (Some(x), Some(y), Some(w), Some(h)) => {
            validate_rect(&format!("{} node {}", f.node_type, f.id), w, h)?;
            Ok(Rect::new(x, y, w, h))
        }
        _ => Err(ModelError::BadGeometry(format!(
            "{} node {} needs x, y, w and h",
            f.node_type, f.id
        ))),
    }
}

fn shape_style(style: Option<&String>) -> String {
    match style.map(|s| s.trim()) {
        Some(s) if !s.is_empty() => s.to_string(),
        _ => "light".to_string(),
    }
}

fn tracks_from_wire(f: &FileNode) -> Result<Tracks, ModelError> {
    let mut props = BTreeMap::new();
    for (key, track) in &f.anim {
        let interp = match track.interp.as_deref() {
            None => Interp::Hold,
            Some(s) => Interp::parse(s).ok_or_else(|| {
                ModelError::BadGeometry(format!(
                    "widget {} track {key:?}: bad interp {:?} (want hold or linear)",
                    f.id, s
                ))
            })?,
        };
        let mut keys: Vec<Keyframe> = track
            .keys
            .iter()
            .map(|k| Keyframe {
                frame: k.frame,
                value: k.value.clone(),
            })
            .collect();
        keys.sort_by_key(|k| k.frame);
        props.insert(key.clone(), Track { keys, interp });
    }
    Ok(Tracks { props })
}

fn file_body(f: &FileNode) -> Result<Body, ModelError> {
    match f.node_type.as_str() {
        "folder" => Ok(Body::Folder),
        "box" | "oval" => {
            let rect = node_rect(f)?;
            let style = shape_style(f.style.as_ref());
            Ok(if f.node_type == "box" {
                Body::Box { rect, style }
            } else {
                Body::Oval { rect, style }
            })
        }
        "line" => {
            let (Some(a), Some(b)) = (f.a.as_ref(), f.b.as_ref()) else {
                return Err(ModelError::BadGeometry(format!(
                    "line node {} needs a and b ends",
                    f.id
                )));
            };
            let route = match f.route.as_deref() {
                None => Route::Auto,
                Some(s) => Route::parse(s).ok_or_else(|| {
                    ModelError::BadGeometry(format!(
                        "line node {}: bad route {:?} (want auto, horizontal or vertical)",
                        f.id, s
                    ))
                })?,
            };
            Ok(Body::Line {
                ends: [file_end(a, f.id)?, file_end(b, f.id)?],
                arrow: f.arrow,
                style: shape_style(f.style.as_ref()),
                route,
            })
        }
        "widget" => {
            let rect = node_rect(f)?;
            let raw_kind = f.widget_kind.clone().ok_or_else(|| {
                ModelError::BadGeometry(format!("widget node {} needs a kind", f.id))
            })?;
            let mut props = f.props.clone().unwrap_or_default();
            let kind = crate::widgets::canonicalize(&raw_kind, &mut props);
            crate::widgets::normalize_props(&kind, &mut props);
            for key in ["fg", "bg"] {
                if let Some(name) = props.get(key).and_then(PropValue::as_str) {
                    if !is_theme_name(name) {
                        return Err(ModelError::BadColor(format!(
                            "widget {} {key} {name:?} is not a theme name",
                            f.id
                        )));
                    }
                }
            }
            Ok(Body::Widget(super::WidgetBody {
                kind,
                rect,
                props,
                roles: f.roles.clone(),
                style_set: normalize_style_name(f.style_set.as_deref().unwrap_or("")),
                anim: tracks_from_wire(f)?,
            }))
        }
        other => Err(ModelError::BadGeometry(format!(
            "node {} has unknown type {other:?}",
            f.id
        ))),
    }
}

/// One wire end → a model end. Attachment targets are validated once the
/// whole node list is loaded (a target may precede its line in any order).
fn file_end(f: &FileEnd, line: u32) -> Result<LineEnd, ModelError> {
    match f {
        FileEnd::Point(p) => Ok(LineEnd::new(p.x, p.y)),
        FileEnd::Attached(a) => {
            let side = Side::parse(&a.side).ok_or_else(|| {
                ModelError::BadGeometry(format!(
                    "line node {line}: bad attach side {:?} (want t, r, b or l)",
                    a.side
                ))
            })?;
            Ok(LineEnd::attached(a.attach, side, a.offset))
        }
    }
}

fn end_to_file(end: &LineEnd) -> FileEnd {
    match end {
        LineEnd::Free { x, y } => FileEnd::Point(FilePoint { x: *x, y: *y }),
        LineEnd::Attached { node, side, offset } => FileEnd::Attached(FileAttach {
            attach: *node,
            side: side.as_str().to_string(),
            offset: *offset,
        }),
    }
}

/// `omarchy` (or absence) is the built-in style; other names are kept as
/// written so a document can name a style it embeds or will load later.
fn normalize_style_name(raw: &str) -> String {    let raw = raw.trim();
    if raw.is_empty() || raw == crate::widgets::BUILTIN_STYLE {
        crate::widgets::BUILTIN_STYLE.to_string()
    } else {
        raw.to_string()
    }
}

/// Attached line ends must name an object that exists, is not the line itself
/// and is not one of its descendants. An end that cannot resolve would render
/// a line into nowhere, so loading fails loudly (never a silent clamp).
fn validate_attachments(nodes: &[Node]) -> Result<(), ModelError> {
    for node in nodes {
        let Body::Line { ends, .. } = &node.body else {
            continue;
        };
        for end in ends {
            let Some(target) = end.target() else { continue };
            if target == node.id {
                return Err(ModelError::BadGeometry(format!(
                    "line node {} attaches to itself",
                    node.id
                )));
            }
            let Some(t) = nodes.iter().find(|n| n.id == target) else {
                return Err(ModelError::BadGeometry(format!(
                    "line node {} attaches to missing node {target}",
                    node.id
                )));
            };
            if descendant_of(nodes, node.id, target) {
                return Err(ModelError::BadGeometry(format!(
                    "line node {} attaches to its own descendant {target}",
                    node.id
                )));
            }
            if t.body.rect().is_none() {
                return Err(ModelError::BadGeometry(format!(
                    "line node {} attaches to node {target}, which has no rect",
                    node.id
                )));
            }
        }
    }
    Ok(())
}

/// True when `id` sits below `ancestor` in the parent chain.
fn descendant_of(nodes: &[Node], ancestor: u32, id: u32) -> bool {
    let mut cur = nodes.iter().find(|n| n.id == id).and_then(|n| n.parent);
    let mut guard = 0usize;
    while let Some(pid) = cur {
        if pid == ancestor {
            return true;
        }
        guard += 1;
        if guard > nodes.len() {
            break;
        }
        cur = nodes.iter().find(|n| n.id == pid).and_then(|n| n.parent);
    }
    false
}

fn file_node_to_node(
    f: &FileNode,
    layer: usize,
    parent: Option<u32>,
    ids: &mut HashSet<u32>,
    nframes: usize,
    warnings: &mut Vec<String>,
) -> Result<Node, ModelError> {
    if f.id == 0 {
        return Err(ModelError::BadGeometry(
            "node id 0 is reserved (ids start at 1)".to_string(),
        ));
    }
    if !ids.insert(f.id) {
        return Err(ModelError::BadGeometry(format!(
            "duplicate node id {}",
            f.id
        )));
    }
    let body = file_body(f)?;
    let cels = match &f.cels {
        Some(wire) if !wire.is_empty() => {
            cels_from_wire(wire, nframes, &format!("node {}", f.id), warnings)?
        }
        _ => Vec::new(),
    };
    Ok(Node {
        id: f.id,
        layer,
        parent,
        name: sanitize_node_name(&f.name),
        visible: f.visible,
        locked: f.locked,
        body,
        cels,
    })
}

/// Node names reach the status line and the layers panel, so control
/// characters are stripped on load.
fn sanitize_node_name(name: &str) -> String {
    name.chars().filter(|c| !c.is_control()).collect()
}

/// Flatten one layer's nested objects into preorder (a node, then its
/// descendants), which is the z-order invariant.
fn push_file_nodes(
    file_nodes: &[FileNode],
    layer: usize,
    parent: Option<u32>,
    flat: &mut Vec<Node>,
    ids: &mut HashSet<u32>,
    nframes: usize,
    warnings: &mut Vec<String>,
) -> Result<(), ModelError> {
    for f in file_nodes {
        let node = file_node_to_node(f, layer, parent, ids, nframes, warnings)?;
        let id = node.id;
        flat.push(node);
        push_file_nodes(&f.nodes, layer, Some(id), flat, ids, nframes, warnings)?;
    }
    Ok(())
}

/// One v3 widget record → a widget node.
fn file_widget_to_node(
    fw: &FileWidget,
    layers: &[NamedLayer],
    seen: &[Node],
) -> Result<Node, ModelError> {
    validate_rect(&format!("widget {:?}", fw.kind), fw.w, fw.h)?;
    let layer = layers
        .iter()
        .position(|l| l.name == fw.layer)
        .ok_or_else(|| {
            ModelError::BadGrid(format!(
                "widget {:?} refers to missing layer {:?}",
                fw.kind, fw.layer
            ))
        })?;
    if seen.iter().any(|n| n.id == fw.id) {
        return Err(ModelError::BadGeometry(format!(
            "duplicate widget id {}",
            fw.id
        )));
    }
    if fw.id == 0 {
        return Err(ModelError::BadGeometry(
            "widget id 0 is reserved (ids start at 1)".to_string(),
        ));
    }
    if let Some(parent) = fw.parent {
        if !seen.iter().any(|n| n.id == parent) {
            return Err(ModelError::BadGeometry(format!(
                "widget {} has parent {parent}, which does not precede it",
                fw.id
            )));
        }
    }
    let mut props = fw.props.clone();
    let kind = crate::widgets::canonicalize(&fw.kind, &mut props);
    crate::widgets::normalize_props(&kind, &mut props);
    for key in ["fg", "bg"] {
        if let Some(name) = props.get(key).and_then(PropValue::as_str) {
            if !is_theme_name(name) {
                return Err(ModelError::BadColor(format!(
                    "widget {} {key} {name:?} is not a theme name",
                    fw.id
                )));
            }
        }
    }
    Ok(Node::widget(
        fw.id,
        kind,
        layer,
        Rect::new(fw.x, fw.y, fw.w, fw.h),
        props,
    )
    .with_roles(fw.roles.clone())
    .with_parent(fw.parent)
    .with_style_set(normalize_style_name(fw.style_set.as_deref().unwrap_or(""))))
}

fn file_doc_to_document(
    fd: FileDoc,
    warnings: &mut Vec<String>,
) -> Result<Document, ModelError> {
    if !(MIN_FILE_VERSION..=FILE_VERSION).contains(&fd.version) {
        return Err(ModelError::BadVersion(fd.version));
    }
    if fd.grid.w == 0 || fd.grid.h == 0 {
        return Err(ModelError::BadGrid(format!(
            "grid {}x{} (want >= 1x1)",
            fd.grid.w, fd.grid.h
        )));
    }
    if fd.layers.is_empty() {
        return Err(ModelError::BadGrid("at least one layer is required".to_string()));
    }
    let fps = fd.fps.max(1);
    let loop_mode = match fd.loop_mode.as_deref() {
        None => LoopMode::Once,
        Some(s) => LoopMode::parse(s).ok_or_else(|| {
            ModelError::BadGeometry(format!(
                "loop {s:?} is not once, loop or pingpong"
            ))
        })?,
    };
    let nominal = (1000 / fps).max(1);
    let list: Vec<Frame> = if fd.frames.is_empty() {
        vec![Frame::new(nominal)]
    } else {
        fd.frames
            .iter()
            .map(|f| Frame {
                ms: if f.ms == 0 { nominal } else { f.ms },
                name: sanitize_node_name(&f.name),
            })
            .collect()
    };
    let frames = Frames {
        list,
        fps,
        loop_mode,
    };
    let nframes = frames.len();

    let mut layers = Vec::with_capacity(fd.layers.len());
    for fl in &fd.layers {
        let cels = if fl.cels.is_empty() {
            // v1–v3: flat cells are frame 0's own content.
            let mut cels = vec![Cel::Own(cells_to_layer(&fl.cells)?)];
            while cels.len() < nframes {
                cels.push(Cel::Hold);
            }
            cels
        } else {
            cels_from_wire(
                &fl.cels,
                nframes,
                &format!("layer {:?}", fl.name),
                warnings,
            )?
        };
        layers.push(NamedLayer {
            name: fl.name.clone(),
            visible: fl.visible,
            cels,
        });
    }
    // Paint-target layer: stored when present, else the top layer (older
    // files predate the field). Out-of-range values clamp to the top.
    let top = layers.len().saturating_sub(1);
    let active = fd.active_layer.map(|a| a.min(top)).unwrap_or(top);

    let mut nodes: Vec<Node> = Vec::new();
    let mut ids: HashSet<u32> = HashSet::new();
    if fd.version >= 4 {
        for (idx, fl) in fd.layers.iter().enumerate() {
            push_file_nodes(
                &fl.nodes,
                idx,
                None,
                &mut nodes,
                &mut ids,
                nframes,
                warnings,
            )?;
        }
        if !fd.widgets.is_empty() {
            warnings.push("v4 file also carries a legacy widgets list; ignored".to_string());
        }
    } else {
        let mut legacy: Vec<LegacyWidget> = Vec::new();
        for fw in &fd.widgets {
            match fw {
                FileWidgetWire::V3(w) => {
                    let node = file_widget_to_node(w, &layers, &nodes)?;
                    ids.insert(node.id);
                    nodes.push(node);
                }
                FileWidgetWire::Legacy(w) => {
                    validate_rect(&format!("widget {:?}", w.kind), w.w, w.h)?;
                    legacy.push(LegacyWidget {
                        kind: w.kind.clone(),
                        rect: Rect::new(w.x, w.y, w.w, w.h),
                        label: w.label.clone(),
                        style: w.style.clone(),
                    });
                }
            }
        }
        if !legacy.is_empty() {
            let first = nodes.iter().map(|n| n.id).max().unwrap_or(0).saturating_add(1);
            nodes.extend(crate::widgets::migrate_legacy(
                &mut layers, active, &legacy, first,
            ));
        }
    }
    validate_attachments(&nodes)?;
    let mut styles = BTreeMap::new();
    let builtin = crate::widgets::builtin_omarchy();
    for (name, def) in &fd.styles {
        let name = name.trim();
        if name.is_empty() || name == crate::widgets::BUILTIN_STYLE {
            continue;
        }
        styles.insert(name.to_string(), def.resolve_on(&builtin, name));
    }
    Ok(Document {
        name: sanitize_doc_name(&fd.name),
        grid: (fd.grid.w, fd.grid.h),
        layers,
        active,
        nodes,
        frames,
        styles,
        preview_dark: fd.preview.dark,
        palette_tab: fd.palette_tab,
    })
}

// ---------------------------------------------------------------------------
// Save
// ---------------------------------------------------------------------------

fn node_to_file(
    node: &Node,
    children: &BTreeMap<u32, Vec<&Node>>,
    nframes: usize,
    visited: &mut BTreeSet<u32>,
) -> Result<FileNode, ModelError> {
    if !visited.insert(node.id) {
        return Err(ModelError::BadGeometry(format!(
            "node {} is its own ancestor",
            node.id
        )));
    }
    let mut f = FileNode {
        id: node.id,
        name: sanitize_node_name(&node.name),
        visible: node.visible,
        locked: node.locked,
        ..FileNode::default()
    };
    match &node.body {
        Body::Folder => f.node_type = "folder".to_string(),
        Body::Box { rect, style } => {
            validate_rect("box", rect.w, rect.h)?;
            f.node_type = "box".to_string();
            f.x = Some(rect.x);
            f.y = Some(rect.y);
            f.w = Some(rect.w);
            f.h = Some(rect.h);
            f.style = Some(style.clone());
        }
        Body::Oval { rect, style } => {
            validate_rect("oval", rect.w, rect.h)?;
            f.node_type = "oval".to_string();
            f.x = Some(rect.x);
            f.y = Some(rect.y);
            f.w = Some(rect.w);
            f.h = Some(rect.h);
            f.style = Some(style.clone());
        }
        Body::Line {
            ends,
            arrow,
            style,
            route,
        } => {
            f.node_type = "line".to_string();
            f.a = Some(end_to_file(&ends[0]));
            f.b = Some(end_to_file(&ends[1]));
            f.arrow = *arrow;
            f.style = Some(style.clone());
            if *route != Route::Auto {
                f.route = Some(route.as_str().to_string());
            }
        }
        Body::Widget(w) => {
            validate_rect(&format!("widget {:?}", w.kind), w.rect.w, w.rect.h)?;
            for key in ["fg", "bg"] {
                if let Some(name) = w.props.get(key).and_then(PropValue::as_str) {
                    if !is_theme_name(name) {
                        return Err(ModelError::BadColor(format!(
                            "widget {} {key} {name:?} is not a theme name",
                            node.id
                        )));
                    }
                }
            }
            f.node_type = "widget".to_string();
            f.x = Some(w.rect.x);
            f.y = Some(w.rect.y);
            f.w = Some(w.rect.w);
            f.h = Some(w.rect.h);
            f.widget_kind = Some(w.kind.clone());
            f.props = Some(w.props.clone());
            f.roles = w.roles.clone();
            if w.style_set != crate::widgets::BUILTIN_STYLE {
                f.style_set = Some(w.style_set.clone());
            }
            for (key, track) in &w.anim.props {
                let keys = track
                    .keys
                    .iter()
                    .map(|k| FileKey {
                        frame: k.frame,
                        value: k.value.clone(),
                    })
                    .collect();
                f.anim.insert(
                    key.clone(),
                    FileTrack {
                        keys,
                        interp: (track.interp != Interp::Hold)
                            .then(|| track.interp.as_str().to_string()),
                    },
                );
            }
        }
    }
    if !node.cels.is_empty() {
        f.cels = Some(cels_to_wire(&node.cels, nframes)?);
    }
    if let Some(kids) = children.get(&node.id) {
        for kid in kids {
            f.nodes.push(node_to_file(kid, children, nframes, visited)?);
        }
    }
    Ok(f)
}

/// One layer's objects, nested under their parents, in z-order.
fn layer_nodes(
    doc: &Document,
    layer: usize,
    nframes: usize,
) -> Result<Vec<FileNode>, ModelError> {
    let members: Vec<&Node> = doc.nodes.iter().filter(|n| n.layer == layer).collect();
    let mut children: BTreeMap<u32, Vec<&Node>> = BTreeMap::new();
    let mut roots: Vec<&Node> = Vec::new();
    for node in &members {
        match node.parent.filter(|p| members.iter().any(|m| m.id == *p)) {
            Some(parent) => children.entry(parent).or_default().push(node),
            None => roots.push(node),
        }
    }
    let mut visited = BTreeSet::new();
    let mut out = Vec::with_capacity(roots.len());
    for root in roots {
        out.push(node_to_file(root, &children, nframes, &mut visited)?);
    }
    Ok(out)
}

fn document_to_file_doc(doc: &Document) -> Result<FileDoc, ModelError> {
    if doc.layers.is_empty() {
        return Err(ModelError::BadGrid("at least one layer is required".to_string()));
    }
    if doc.grid.0 == 0 || doc.grid.1 == 0 {
        return Err(ModelError::BadGrid(format!(
            "grid {}x{} (want >= 1x1)",
            doc.grid.0, doc.grid.1
        )));
    }
    let nframes = doc.frames.len().max(1);
    let mut layers = Vec::with_capacity(doc.layers.len());
    for (idx, nl) in doc.layers.iter().enumerate() {
        layers.push(FileLayer {
            name: nl.name.clone(),
            visible: nl.visible,
            cels: cels_to_wire(&nl.cels, nframes)?,
            nodes: layer_nodes(doc, idx, nframes)?,
            cells: Vec::new(),
        });
    }
    // Embed every non-built-in style any widget uses, so the document
    // renders the same on a machine without the user's style library.
    let mut used = BTreeSet::new();
    for node in &doc.nodes {
        if let Some(w) = node.widget_body() {
            if w.style_set != crate::widgets::BUILTIN_STYLE {
                used.insert(w.style_set.as_str());
            }
        }
    }
    let mut styles = BTreeMap::new();
    for name in used {
        if let Some(style) = doc.styles.get(name) {
            styles.insert(name.to_string(), StyleDef::from_style(style));
        }
    }
    let frames = doc
        .frames
        .list
        .iter()
        .map(|f| FileFrame {
            ms: f.ms,
            name: sanitize_node_name(&f.name),
        })
        .collect();
    Ok(FileDoc {
        version: FILE_VERSION,
        name: sanitize_doc_name(&doc.name),
        grid: FileGrid {
            w: doc.grid.0,
            h: doc.grid.1,
        },
        fps: doc.frames.fps.max(1),
        loop_mode: Some(doc.frames.loop_mode.as_str().to_string()),
        frames,
        layers,
        widgets: Vec::new(),
        styles,
        preview: FilePreview {
            dark: doc.preview_dark,
        },
        palette_tab: doc.palette_tab.clone(),
        active_layer: Some(doc.active()),
    })
}

// ---------------------------------------------------------------------------
// Public entry points
// ---------------------------------------------------------------------------

/// Parse `.oframe` text into a [`Document`]. Unknown keys are ignored and
/// out-of-grid coordinates are preserved; bad versions, colors, cell shapes,
/// layers and grids are loud errors.
pub fn load_json(s: &str) -> Result<Document, ModelError> {
    load_json_with_warnings(s).map(|(doc, _)| doc)
}

/// [`load_json`] plus the tolerated-problem report (cel-count mismatches
/// today), so a caller with somewhere to show it can.
pub fn load_json_with_warnings(s: &str) -> Result<(Document, Vec<String>), ModelError> {
    let fd: FileDoc = serde_json::from_str(s)?;
    let mut warnings = Vec::new();
    let doc = file_doc_to_document(fd, &mut warnings)?;
    Ok((doc, warnings))
}

/// Serialize a [`Document`] to canonical pretty `.oframe` text
/// (deterministic: schema field order, cells sorted by `(y, x)`).
pub fn save_json(doc: &Document) -> Result<String, ModelError> {
    let fd = document_to_file_doc(doc)?;
    Ok(serde_json::to_string_pretty(&fd)?)
}

/// Load a `.oframe` file from disk; any other extension is rejected before
/// reading.
pub fn load_file(path: impl AsRef<std::path::Path>) -> Result<Document, ModelError> {
    load_file_with_warnings(path).map(|(doc, _)| doc)
}

/// [`load_file`] plus its tolerated-problem report.
pub fn load_file_with_warnings(
    path: impl AsRef<std::path::Path>,
) -> Result<(Document, Vec<String>), ModelError> {
    let path = path.as_ref();
    if !has_oframe_extension(path) {
        return Err(ModelError::BadExtension(path.display().to_string()));
    }
    load_json_with_warnings(&std::fs::read_to_string(path)?)
}

/// Save a [`Document`] to disk as `.oframe`.
pub fn save_file(doc: &Document, path: impl AsRef<std::path::Path>) -> Result<(), ModelError> {
    std::fs::write(path, save_json(doc)?)?;
    Ok(())
}

// ---------------------------------------------------------------------------
// Small builders used by the loaders
// ---------------------------------------------------------------------------

impl Node {
    fn with_roles(mut self, roles: BTreeMap<String, String>) -> Self {
        if let Some(w) = self.widget_body_mut() {
            w.roles = roles;
        }
        self
    }

    fn with_parent(mut self, parent: Option<u32>) -> Self {
        self.parent = parent;
        self
    }

    fn with_style_set(mut self, style_set: String) -> Self {
        self.set_style_set(&style_set);
        self
    }
}
