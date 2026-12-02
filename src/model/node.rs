//! The object model: one flat node list in z-order, with nested bodies.
//!
//! Shapes and widgets are the same kind of object: a [`Node`] with an id, a
//! layer, a parent, a [`Body`] and optional interior cels. The list is flat
//! in memory (a child always follows its parent) and nested in the file
//! (children live in their parent's `nodes`). Runtime coordinates stay
//! absolute in P1; the types carry what a parent-interior-local pass needs
//! later without a format change.

use std::collections::BTreeMap;
use std::sync::OnceLock;

use super::{Document, frames, Cel, Layer, PropValue, Rect};

/// One side of an object's rect, as a line end can attach to it.
#[derive(Clone, Copy, PartialEq, Eq, Debug, PartialOrd, Ord)]
pub enum Side {
    Top,
    Right,
    Bottom,
    Left,
}

impl Side {
    /// Wire spelling (`"t" | "r" | "b" | "l"`).
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Top => "t",
            Self::Right => "r",
            Self::Bottom => "b",
            Self::Left => "l",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "t" | "top" => Some(Self::Top),
            "r" | "right" => Some(Self::Right),
            "b" | "bottom" => Some(Self::Bottom),
            "l" | "left" => Some(Self::Left),
            _ => None,
        }
    }

    /// One-cell step away from the object.
    pub fn outward(self) -> (i32, i32) {
        match self {
            Self::Top => (0, -1),
            Self::Right => (1, 0),
            Self::Bottom => (0, 1),
            Self::Left => (-1, 0),
        }
    }

    /// True when the side runs vertically, so a line leaves it horizontally.
    pub fn horizontal(self) -> bool {
        matches!(self, Self::Left | Self::Right)
    }
}

/// One end of a line: a free grid cell or an attachment to an object's side.
/// An attached end carries the side and an offset along it, so moving or
/// resizing the target re-routes the line instead of moving its stored end.
#[derive(Clone, Copy, PartialEq, Eq, Debug, PartialOrd, Ord)]
pub enum LineEnd {
    Free { x: i32, y: i32 },
    Attached { node: u32, side: Side, offset: i32 },
}

/// A resolved end: the cell the line draws to, and — when attached — the
/// outward direction of the side it leaves.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct ResolvedEnd {
    pub pos: (i32, i32),
    pub dir: Option<(i32, i32)>,
}

impl LineEnd {
    /// A free end at a grid cell.
    pub fn new(x: i32, y: i32) -> Self {
        Self::Free { x, y }
    }

    pub fn free_pos(&self) -> Option<(i32, i32)> {
        match self {
            Self::Free { x, y } => Some((*x, *y)),
            Self::Attached { .. } => None,
        }
    }

    /// Attach to `node`'s `side` at `offset` cells from the side's start.
    pub fn attached(node: u32, side: Side, offset: i32) -> Self {
        Self::Attached {
            node,
            side,
            offset,
        }
    }

    /// The cell and outward direction this end resolves to against `doc`.
    /// `None` when an attachment's target no longer exists (or has no rect).
    pub fn resolve(&self, doc: &Document) -> Option<ResolvedEnd> {
        match self {
            Self::Free { x, y } => Some(ResolvedEnd {
                pos: (*x, *y),
                dir: None,
            }),
            Self::Attached { node, side, offset } => {
                let rect = doc.node(*node)?.body.rect()?;
                let cell = side_cell(&rect, *side, *offset);
                let out = side.outward();
                Some(ResolvedEnd {
                    pos: (
                        cell.0.saturating_add(out.0),
                        cell.1.saturating_add(out.1),
                    ),
                    dir: Some(out),
                })
            }
        }
    }

    /// Attachment target id, if any.
    pub fn target(&self) -> Option<u32> {
        match self {
            Self::Attached { node, .. } => Some(*node),
            Self::Free { .. } => None,
        }
    }
}

/// The border cell of `rect` on `side` at `offset` cells from the side's
/// start, clamped into the side's span.
pub fn side_cell(rect: &Rect, side: Side, offset: i32) -> (i32, i32) {
    let off = offset.max(0);
    let span_x = rect.w.saturating_sub(1) as i32;
    let span_y = rect.h.saturating_sub(1) as i32;
    match side {
        Side::Top => (rect.x.saturating_add(off.min(span_x)), rect.y),
        Side::Bottom => (rect.x.saturating_add(off.min(span_x)), rect.bottom()),
        Side::Left => (rect.x, rect.y.saturating_add(off.min(span_y))),
        Side::Right => (rect.right(), rect.y.saturating_add(off.min(span_y))),
    }
}

/// Where an end sits relative to the object it attaches to: the side, the
/// offset along it and the border cell.
pub fn attach_point(rect: &Rect, cell: (i32, i32)) -> Option<(Side, i32)> {
    if rect.w == 0 || rect.h == 0 || !rect.contains(cell.0, cell.1) {
        return None;
    }
    let (x, y) = cell;
    if y == rect.y {
        return Some((Side::Top, x.saturating_sub(rect.x)));
    }
    if y == rect.bottom() {
        return Some((Side::Bottom, x.saturating_sub(rect.x)));
    }
    if x == rect.x {
        return Some((Side::Left, y.saturating_sub(rect.y)));
    }
    if x == rect.right() {
        return Some((Side::Right, y.saturating_sub(rect.y)));
    }
    None
}

/// How a line travels between its ends.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Route {
    /// Turn along the attached side's perpendicular, else the longer axis.
    #[default]
    Auto,
    /// Horizontal leg first.
    HorizontalFirst,
    /// Vertical leg first.
    VerticalFirst,
}

impl Route {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::HorizontalFirst => "horizontal",
            Self::VerticalFirst => "vertical",
        }
    }

    /// Parse a wire route; the v4 `orthogonal`/`straight` spellings both load
    /// as `auto`.
    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "auto" | "orthogonal" | "straight" => Some(Self::Auto),
            "horizontal" | "horizontal_first" | "h" => Some(Self::HorizontalFirst),
            "vertical" | "vertical_first" | "v" => Some(Self::VerticalFirst),
            _ => None,
        }
    }

    /// True when the elbow leaves horizontally. An attached end decides it
    /// first (the line leaves perpendicular to its side); two free ends fall
    /// back to the longer axis.
    pub fn horizontal_first(self, a: ResolvedEnd, b: ResolvedEnd, horizontal: bool) -> bool {
        match self {
            Self::HorizontalFirst => true,
            Self::VerticalFirst => false,
            Self::Auto => match a.dir {
                Some(d) => d.0 != 0,
                None => match b.dir {
                    Some(d) => d.0 == 0,
                    None => horizontal,
                },
            },
        }
    }
}

/// One animated property: keyframes plus how to get between them. Keys are
/// kept ascending by frame, so [`Track::sample`] can walk them in order.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Track {
    pub keys: Vec<Keyframe>,
    pub interp: Interp,
}

impl Track {
    /// Index of the key at `frame`.
    pub fn key_index(&self, frame: u32) -> Option<usize> {
        self.keys.iter().position(|k| k.frame == frame)
    }

    /// The value this track shows at `frame`: the nearest earlier key on a
    /// hold, the ramp between neighbours on a linear track. Only integers
    /// interpolate; text, flags and lists hold. `None` while the track is
    /// empty.
    pub fn sample(&self, frame: u32) -> Option<PropValue> {
        let first = self.keys.first()?;
        if frame <= first.frame {
            return Some(first.value.clone());
        }
        let mut prev = first;
        for key in self.keys.iter().skip(1) {
            if key.frame > frame {
                return Some(match self.interp {
                    Interp::Hold => prev.value.clone(),
                    Interp::Linear => lerp(
                        &prev.value,
                        &key.value,
                        frame - prev.frame,
                        key.frame - prev.frame,
                    ),
                });
            }
            prev = key;
        }
        Some(prev.value.clone())
    }

    /// Add or replace the key at `frame`.
    pub fn set_key(&mut self, frame: u32, value: PropValue) {
        match self.key_index(frame) {
            Some(idx) => self.keys[idx].value = value,
            None => {
                self.keys.push(Keyframe { frame, value });
                self.keys.sort_by_key(|k| k.frame);
            }
        }
    }

    pub fn remove_key(&mut self, frame: u32) -> bool {
        match self.key_index(frame) {
            Some(idx) => {
                self.keys.remove(idx);
                true
            }
            None => false,
        }
    }

    /// Move the key at `from` to `to`. Refused when `to` already holds a key.
    pub fn move_key(&mut self, from: u32, to: u32) -> bool {
        if from == to {
            return false;
        }
        let Some(idx) = self.key_index(from) else {
            return false;
        };
        if self.key_index(to).is_some() {
            return false;
        }
        let mut key = self.keys.remove(idx);
        key.frame = to;
        self.keys.push(key);
        self.keys.sort_by_key(|k| k.frame);
        true
    }

    /// Shift every key at or after `at` by `delta` frames (a frame inserted
    /// or deleted under the timeline).
    pub fn shift_keys(&mut self, at: u32, delta: i32) {
        if delta == 0 {
            return;
        }
        for key in &mut self.keys {
            if key.frame >= at {
                key.frame =
                    (key.frame as i64 + delta as i64).clamp(0, u32::MAX as i64) as u32;
            }
        }
        self.keys.sort_by_key(|k| k.frame);
    }

    /// Remove and return the keys at `at` (a deleted frame's keys, kept for
    /// undo).
    pub fn take_keys_at(&mut self, at: u32) -> Vec<Keyframe> {
        let mut out = Vec::new();
        self.keys.retain(|key| {
            let keep = key.frame != at;
            if !keep {
                out.push(key.clone());
            }
            keep
        });
        out
    }

    /// Put captured keys back, replacing any key already at their frames.
    pub fn restore_keys(&mut self, keys: &[Keyframe]) {
        for key in keys {
            self.set_key(key.frame, key.value.clone());
        }
    }

    /// Copy the key at `from` onto `to` (a duplicated frame).
    pub fn copy_key(&mut self, from: u32, to: u32) {
        let Some(idx) = self.key_index(from) else {
            return;
        };
        let value = self.keys[idx].value.clone();
        self.set_key(to, value);
    }

    /// Remap every key for a frame reorder: the key at `from` lands on `to`
    /// and keys between the two shift one step toward the vacated slot.
    pub fn reorder_keys(&mut self, from: u32, to: u32) {
        if from == to {
            return;
        }
        for key in &mut self.keys {
            key.frame = if key.frame == from {
                to
            } else if from < to && key.frame > from && key.frame <= to {
                key.frame - 1
            } else if to < from && key.frame >= to && key.frame < from {
                key.frame + 1
            } else {
                key.frame
            };
        }
        self.keys.sort_by_key(|k| k.frame);
    }

    /// Flip hold/linear.
    pub fn cycle_interp(&mut self) -> Interp {
        self.interp = match self.interp {
            Interp::Hold => Interp::Linear,
            Interp::Linear => Interp::Hold,
        };
        self.interp
    }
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

/// One keyframe: the value a property holds from `frame` on.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Keyframe {
    pub frame: u32,
    pub value: PropValue,
}

/// Interpolation between keyframes. Integers hold unless asked to ramp.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Interp {
    #[default]
    Hold,
    Linear,
}

impl Interp {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Hold => "hold",
            Self::Linear => "linear",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "hold" | "step" => Some(Self::Hold),
            "linear" => Some(Self::Linear),
            _ => None,
        }
    }
}

/// Widget property animation tracks, keyed by property name. Empty until a
/// document animates a property.
#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub struct Tracks {
    pub props: BTreeMap<String, Track>,
}

impl Tracks {
    pub fn is_empty(&self) -> bool {
        self.props.is_empty()
    }

    pub fn get(&self, key: &str) -> Option<&Track> {
        self.props.get(key)
    }

    /// True when `prop` has a track.
    pub fn animated(&self, prop: &str) -> bool {
        self.props.contains_key(prop)
    }

    /// True when `prop` has a key exactly at `frame`.
    pub fn key_at(&self, prop: &str, frame: u32) -> bool {
        self.get(prop)
            .is_some_and(|track| track.key_index(frame).is_some())
    }

    /// `prop`'s value at `frame` through its track, or `None` when it has no
    /// track (or the track is empty, which editing never leaves behind).
    pub fn sample(&self, prop: &str, frame: u32) -> Option<PropValue> {
        self.get(prop).and_then(|track| track.sample(frame))
    }

    pub fn key_frames(&self, prop: &str) -> Vec<u32> {
        self.get(prop)
            .map(|track| track.keys.iter().map(|k| k.frame).collect())
            .unwrap_or_default()
    }

    /// Key `prop` at `frame`, creating its track on a first key.
    pub fn set_key(&mut self, prop: &str, frame: u32, value: PropValue) {
        self.props
            .entry(prop.to_string())
            .or_insert_with(|| Track {
                keys: Vec::new(),
                interp: Interp::Hold,
            })
            .set_key(frame, value);
    }

    /// Drop `prop`'s key at `frame`; the track goes with its last key.
    pub fn remove_key(&mut self, prop: &str, frame: u32) -> bool {
        let Some(track) = self.props.get_mut(prop) else {
            return false;
        };
        if !track.remove_key(frame) {
            return false;
        }
        if track.keys.is_empty() {
            self.props.remove(prop);
        }
        true
    }

    pub fn move_key(&mut self, prop: &str, from: u32, to: u32) -> bool {
        self.props
            .get_mut(prop)
            .is_some_and(|track| track.move_key(from, to))
    }

    /// Flip one track's interpolation; `None` when it has no track.
    pub fn cycle_interp(&mut self, prop: &str) -> Option<Interp> {
        self.props.get_mut(prop).map(Track::cycle_interp)
    }
}

/// A widget object: kind, geometry, state props, colour roles, style set and
/// its property tracks.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct WidgetBody {
    pub kind: String,
    pub rect: Rect,
    pub props: BTreeMap<String, PropValue>,
    pub roles: BTreeMap<String, String>,
    pub style_set: String,
    pub anim: Tracks,
}

impl WidgetBody {
    pub fn prop(&self, key: &str) -> Option<&PropValue> {
        self.props.get(key)
    }

    pub fn text(&self, key: &str) -> Option<&str> {
        self.prop(key).and_then(PropValue::as_str)
    }

    pub fn flag(&self, key: &str) -> Option<bool> {
        self.prop(key).and_then(PropValue::as_bool)
    }

    pub fn int(&self, key: &str) -> Option<i64> {
        self.prop(key).and_then(PropValue::as_int)
    }

    /// A property as the canvas shows it on `frame`: its track sampled, else
    /// the stored prop.
    pub fn prop_at(&self, key: &str, frame: u32) -> Option<PropValue> {
        self.anim
            .sample(key, frame)
            .or_else(|| self.props.get(key).cloned())
    }
}

/// What a node is.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Body {
    /// Grouping node: no art of its own, holds children.
    Folder,
    Box { rect: Rect, style: String },
    Oval { rect: Rect, style: String },
    Line {
        ends: [LineEnd; 2],
        arrow: bool,
        style: String,
        route: Route,
    },
    Widget(WidgetBody),
}

impl Body {
    /// The body's rect for box/oval/widget; `None` for folder and line.
    pub fn rect(&self) -> Option<Rect> {
        match self {
            Self::Box { rect, .. } | Self::Oval { rect, .. } => Some(*rect),
            Self::Widget(w) => Some(w.rect),
            Self::Folder | Self::Line { .. } => None,
        }
    }

    pub fn rect_mut(&mut self) -> Option<&mut Rect> {
        match self {
            Self::Box { rect, .. } | Self::Oval { rect, .. } => Some(rect),
            Self::Widget(w) => Some(&mut w.rect),
            Self::Folder | Self::Line { .. } => None,
        }
    }

    /// Top-left inset of this body's interior canvas, or `None` when it has
    /// none. Boxes, ovals and the window/dialog/tabs containers inset one
    /// cell for their border; a group insets when its border prop is `box`
    /// and takes its whole rect otherwise, and a freeform `custom:*` widget
    /// has no border to skip.
    pub fn interior_inset(&self) -> Option<(i32, i32)> {
        match self {
            Self::Box { .. } | Self::Oval { .. } => Some((1, 1)),
            Self::Widget(w) => match w.kind.as_str() {
                "window" | "dialog" | "tabs" => Some((1, 1)),
                "group" => Some(if w.text("border") == Some("box") {
                    (1, 1)
                } else {
                    (0, 0)
                }),
                kind if kind.starts_with("custom:") => Some((0, 0)),
                _ => None,
            },
            Self::Folder | Self::Line { .. } => None,
        }
    }

    pub fn has_interior(&self) -> bool {
        self.interior_inset().is_some()
    }

    /// The interior canvas in document coordinates: `rect` shrunk by
    /// [`Body::interior_inset`]. `None` when the body has no interior or no
    /// rect; the result may be empty (a degenerate body).
    pub fn interior_rect(&self) -> Option<Rect> {
        let (ox, oy) = self.interior_inset()?;
        let r = self.rect()?;
        let shrink_x = (ox.max(0) as u32).saturating_mul(2);
        let shrink_y = (oy.max(0) as u32).saturating_mul(2);
        Some(Rect::new(
            r.x.saturating_add(ox),
            r.y.saturating_add(oy),
            r.w.saturating_sub(shrink_x),
            r.h.saturating_sub(shrink_y),
        ))
    }
}

/// One object: shapes, folders and widgets share the id space.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Node {
    pub id: u32,
    /// Runtime index into [`Document::layers`](crate::model::Document::layers).
    pub layer: usize,
    /// Runtime parent id; the file nests children under their parent.
    pub parent: Option<u32>,
    /// Author name; empty for the common case.
    pub name: String,
    pub visible: bool,
    pub locked: bool,
    pub body: Body,
    /// Interior canvases, one cel per frame. Empty when the node has no
    /// interior (every node in P1).
    pub cels: Vec<Cel>,
}

fn empty_canvas() -> &'static Layer {
    static EMPTY: OnceLock<Layer> = OnceLock::new();
    EMPTY.get_or_init(Layer::new)
}

impl Node {
    /// A fresh widget node in the built-in style.
    pub fn widget(
        id: u32,
        kind: impl Into<String>,
        layer: usize,
        rect: Rect,
        props: BTreeMap<String, PropValue>,
    ) -> Self {
        Self {
            id,
            layer,
            parent: None,
            name: String::new(),
            visible: true,
            locked: false,
            body: Body::Widget(WidgetBody {
                kind: kind.into(),
                rect,
                props,
                roles: BTreeMap::new(),
                style_set: crate::widgets::BUILTIN_STYLE.to_string(),
                anim: Tracks::default(),
            }),
            cels: Vec::new(),
        }
    }

    /// A bare folder node.
    pub fn folder(id: u32, layer: usize) -> Self {
        Self::empty(id, layer, Body::Folder)
    }

    /// A shape node (box, oval or line) with no interior content.
    pub fn shape(id: u32, layer: usize, body: Body) -> Self {
        Self::empty(id, layer, body)
    }

    fn empty(id: u32, layer: usize, body: Body) -> Self {
        Self {
            id,
            layer,
            parent: None,
            name: String::new(),
            visible: true,
            locked: false,
            body,
            cels: Vec::new(),
        }
    }

    pub fn is_widget(&self) -> bool {
        matches!(self.body, Body::Widget(_))
    }

    /// Widget state; `None` for shapes and folders.
    pub fn widget_body(&self) -> Option<&WidgetBody> {
        match &self.body {
            Body::Widget(w) => Some(w),
            _ => None,
        }
    }

    pub fn widget_body_mut(&mut self) -> Option<&mut WidgetBody> {
        match &mut self.body {
            Body::Widget(w) => Some(w),
            _ => None,
        }
    }

    /// Widget kind; empty for non-widget nodes.
    pub fn kind(&self) -> &str {
        self.widget_body().map_or("", |w| w.kind.as_str())
    }

    /// Box/oval/widget rect; an empty rect at the origin for folder and line.
    pub fn rect(&self) -> Rect {
        self.body.rect().unwrap_or_default()
    }

    /// Writable rect for box/oval/widget bodies.
    pub fn rect_mut(&mut self) -> Option<&mut Rect> {
        self.body.rect_mut()
    }

    /// Widget props; `None` for non-widget nodes.
    pub fn props(&self) -> Option<&BTreeMap<String, PropValue>> {
        self.widget_body().map(|w| &w.props)
    }

    pub fn props_mut(&mut self) -> Option<&mut BTreeMap<String, PropValue>> {
        self.widget_body_mut().map(|w| &mut w.props)
    }

    /// Widget colour-role overrides.
    pub fn roles(&self) -> Option<&BTreeMap<String, String>> {
        self.widget_body().map(|w| &w.roles)
    }

    pub fn roles_mut(&mut self) -> Option<&mut BTreeMap<String, String>> {
        self.widget_body_mut().map(|w| &mut w.roles)
    }

    /// Named style set the widget draws with.
    pub fn style_set(&self) -> &str {
        self.widget_body().map_or("", |w| w.style_set.as_str())
    }

    /// Point the widget at another style set.
    pub fn set_style_set(&mut self, name: &str) -> bool {
        match self.widget_body_mut() {
            Some(w) => {
                w.style_set = name.to_string();
                true
            }
            None => false,
        }
    }

    /// Property tracks; empty for non-widget nodes.
    pub fn tracks(&self) -> Option<&Tracks> {
        self.widget_body().map(|w| &w.anim)
    }

    pub fn prop(&self, key: &str) -> Option<&PropValue> {
        self.widget_body().and_then(|w| w.prop(key))
    }

    pub fn text(&self, key: &str) -> Option<&str> {
        self.widget_body().and_then(|w| w.text(key))
    }

    pub fn flag(&self, key: &str) -> Option<bool> {
        self.widget_body().and_then(|w| w.flag(key))
    }

    pub fn int(&self, key: &str) -> Option<i64> {
        self.widget_body().and_then(|w| w.int(key))
    }

    /// The interior canvas in document coordinates, when the body has one.
    pub fn interior_rect(&self) -> Option<Rect> {
        self.body.interior_rect()
    }

    /// The interior canvas on `frame`, resolved through holds. Empty for a
    /// node without an interior.
    pub fn cel(&self, frame: u32) -> &Layer {
        if self.cels.is_empty() {
            return empty_canvas();
        }
        frames::resolve_cel(&self.cels, frame as usize)
    }

    /// Mutable interior canvas on `frame`; materializes the hold (and the
    /// interior itself) so edits stay on that frame.
    pub fn cel_mut(&mut self, frame: u32) -> &mut Layer {
        frames::resolve_cel_mut(&mut self.cels, frame as usize)
    }

    /// The frame this node's interior on `frame` shows content from.
    pub fn cel_source_frame(&self, frame: u32) -> Option<usize> {
        frames::source_frame(&self.cels, frame as usize)
    }
}

/// A v1/v2 widget record as it appeared on disk: art lived in layer cells, so
/// migration needs the old kind/rect/label/style to find and delete its bake.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct LegacyWidget {
    pub kind: String,
    pub rect: Rect,
    pub label: String,
    pub style: String,
}
