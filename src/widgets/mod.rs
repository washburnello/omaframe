//! Widget objects: registry-driven live rendering plus legacy migration.
//!
//! A widget is a [`Node`] with a `Body::Widget` in [`Document::nodes`]; its
//! art is built at compose time, never stored in layers. [`render`] derives
//! one overlay layer per document layer (a child's art wins over its parent's
//! because the node list is z-ordered). Hand paint on a layer always wins over
//! that layer's overlay.
//!
//! Kinds are declared in [`kinds`] with their field schema ([`schema`]),
//! glyph/role skin ([`skin`]) and render function. Kind state lives in
//! [`WidgetBody::props`]; colour roles resolve instance `roles` → skin
//! roles → style roles → kind defaults.
//!
//! v1/v2 files stored widget art as layer cells. [`migrate_legacy`] bakes the
//! old shape again, finds the layer holding that art, deletes only cells that
//! still match and turns each record into a node.

mod cellbuf;
pub mod cast;
pub mod freeform;
mod kinds;
mod migrate;
pub mod schema;
pub mod skin;
pub mod style;
pub mod template;

use std::collections::{BTreeMap, HashSet};

use crate::model::{Cell, Document, Layer, Node, PaintColor, PropValue, WidgetBody};

use cellbuf::{Border, CellBuf};
use skin::Skin;

pub(crate) use migrate::migrate_legacy;
pub use cellbuf::{Cells, Piece, Prov, ProvMap};
pub use freeform::{
    FreeformCell, FreeformDef, FreeformFrame, FreeformLoop, FreeformSize, FreeformSlot, SlotAlign,
};
pub use schema::{
    default_props as schema_default_props, fields, normalize_props, ColType, DefaultValue, Field,
    FieldType, ListItem, RecordCol, Scalar,
};
pub use skin::{builtin_omarchy, default_style, Style};
pub use style::{StyleDef, StyleLibrary, StyleSource, BUILTIN_STYLE};

/// Maximum bake dimension (cells). Rendering clamps `w`/`h` here so a hostile
/// or runaway resize can never allocate a `256×256`-plus cell vec.
pub const MAX_BAKE_DIM: u32 = 256;

/// Live render clock: elapsed milliseconds since the app opened. View-only —
/// never stored, never part of the document, an export or an undo entry.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Anim {
    pub now_ms: u64,
    /// Timeline frame the canvas is showing. A spinner folds it into its
    /// stored frame, so on an animation the art is a pure function of the
    /// playhead instead of the clock.
    pub frame: u32,
}

/// Input caret blink half-period (ms).
pub const CARET_BLINK_MS: u64 = 530;

/// Spinner glyph advance per preset (ms): braille is the densest cycle, arc
/// the slowest.
pub(super) fn spinner_interval_ms(preset: &str) -> u64 {
    match preset {
        "dots" | "line" => 100,
        "arc" => 120,
        _ => 80,
    }
}

/// True when this input's render actually paints the caret: a placeholder
/// hides it in every style but `fill`, so such a field would tick without
/// changing.
fn input_paints_caret(widget: &Node) -> bool {
    if widget.text("style").unwrap_or("fill") == "fill" {
        return true;
    }
    widget.text("value").is_some_and(|v| !v.is_empty())
}

/// Live motion step of one widget (ms): the spinner's glyph interval, or the
/// caret blink half-period for a focused input that shows a cursor. `None`
/// for every kind that renders the same at every instant.
pub fn animation_step_ms(widget: &Node) -> Option<u64> {
    match widget.kind() {
        "spinner" => Some(spinner_interval_ms(widget.text("preset").unwrap_or(""))),
        "input"
            if widget.flag("cursor").unwrap_or(false)
                && widget.flag("focused").unwrap_or(false)
                && input_paints_caret(widget) =>
        {
            Some(CARET_BLINK_MS)
        }
        _ => None,
    }
}

/// [`animation_step_ms`] with the widget's style, so an animated freeform
/// widget ticks at its own shortest frame.
pub fn animation_step_ms_with(widget: &Node, source: StyleSource<'_>) -> Option<u64> {
    if let Some(body) = widget.widget_body() {
        if let Some(def) = source.for_widget(widget).freeform(&body.kind) {
            return def.is_animated().then(|| def.min_frame_ms());
        }
    }
    animation_step_ms(widget)
}

/// Fastest live motion among the widgets on visible layers (ms), or `None`
/// when the document renders the same at every instant. Hidden layers do not
/// tick: their art never reaches the screen. Only a one-frame document runs
/// on this clock; an animation advances widget motion with the playhead.
pub fn document_animation_step(doc: &Document) -> Option<u64> {
    let source = StyleSource {
        embedded: &doc.styles,
        library: None,
    };
    document_animation_step_with(doc, source)
}

/// [`document_animation_step`] resolved through a style source, so a freeform
/// widget owned by the user library ticks too.
pub fn document_animation_step_with(doc: &Document, source: StyleSource<'_>) -> Option<u64> {
    doc.nodes
        .iter()
        .filter(|n| n.is_widget() && n.visible)
        .filter(|n| doc.layers.get(n.layer).is_some_and(|l| l.visible))
        .filter_map(|n| animation_step_ms_with(n, source))
        .min()
}

/// Cell output of one render function.
pub type RenderFn = fn(&RenderCtx, &mut CellBuf);

/// One renderable widget kind.
pub struct WidgetKind {
    pub key: &'static str,
    pub container: bool,
    pub min_w: u32,
    pub min_h: u32,
    pub default_w: u32,
    pub default_h: u32,
    /// Offer the vertical resize axis (single-row kinds lock it).
    pub resize_y: bool,
    /// Last-resort role map when a loaded style omits a role.
    pub roles: &'static [(&'static str, &'static str)],
    pub render: RenderFn,
}

/// Render context: geometry, normalized props, skin and role resolution.
pub struct RenderCtx<'a> {
    pub kind: &'static str,
    pub w: usize,
    pub h: usize,
    /// Live clock on the canvas path; `None` for every static render (export,
    /// clipboard, flatten, pick).
    pub anim: Option<Anim>,
    props: &'a BTreeMap<String, PropValue>,
    roles: &'a BTreeMap<String, String>,
    skin: &'a Skin,
    style_roles: &'a BTreeMap<String, String>,
    kind_roles: &'static [(&'static str, &'static str)],
}

impl RenderCtx<'_> {
    pub fn text(&self, key: &str) -> &str {
        self.props
            .get(key)
            .and_then(PropValue::as_str)
            .unwrap_or("")
    }

    pub fn int(&self, key: &str) -> i64 {
        self.props.get(key).and_then(PropValue::as_int).unwrap_or(0)
    }

    pub fn flag(&self, key: &str) -> bool {
        self.props
            .get(key)
            .and_then(PropValue::as_bool)
            .unwrap_or(false)
    }

    pub fn list(&self, key: &str) -> &[PropValue] {
        static EMPTY: &[PropValue] = &[];
        self.props
            .get(key)
            .and_then(PropValue::as_list)
            .unwrap_or(EMPTY)
    }

    /// Steps elapsed at one glyph interval, or `None` while static. Renderers
    /// fold this into their stored frame so exports keep that frame.
    pub fn anim_step(&self, interval_ms: u64) -> Option<u64> {
        self.anim.map(|a| a.now_ms / interval_ms.max(1))
    }

    /// The timeline frame the canvas shows (0 when nothing is timed). A
    /// renderer that loops glyphs adds it to the clock step.
    pub fn timeline_frame(&self) -> u32 {
        self.anim.map_or(0, |a| a.frame)
    }

    /// Input caret visibility: always on while static or unfocused, blinking
    /// at [`CARET_BLINK_MS`] while a focused field animates.
    pub fn caret_on(&self, focused: bool) -> bool {
        match self.anim_step(CARET_BLINK_MS) {
            Some(step) => !focused || step % 2 == 0,
            None => true,
        }
    }

    pub fn glyph(&self, slot: &str) -> &str {
        self.skin.glyph(slot)
    }

    pub fn border(&self, style: &str) -> Border<'_> {
        cellbuf::border(self.skin, style)
    }

    /// Foreground paint for a role.
    pub fn fg(&self, role: &str) -> PaintColor {
        if let Some(name) = self.roles.get(role) {
            return PaintColor::theme(name);
        }
        if role == "text" {
            if let Some(name) = self.props.get("fg").and_then(PropValue::as_str) {
                return PaintColor::theme(name);
            }
        }
        if let Some(name) = self.skin.role(role) {
            return PaintColor::theme(name);
        }
        if let Some(name) = self.style_roles.get(role) {
            return PaintColor::theme(name);
        }
        if let Some((_, name)) = self.kind_roles.iter().find(|(r, _)| *r == role) {
            return PaintColor::theme(*name);
        }
        PaintColor::theme("foreground")
    }

    /// Background paint for a role, when the role names a background.
    pub fn bg(&self, role: &str) -> Option<PaintColor> {
        if let Some(name) = self.roles.get(role) {
            return Some(PaintColor::theme(name));
        }
        if let Some(name) = self.skin.role(role) {
            return Some(PaintColor::theme(name));
        }
        if let Some(name) = self.style_roles.get(role) {
            return Some(PaintColor::theme(name));
        }
        self.kind_roles
            .iter()
            .find(|(r, _)| *r == role)
            .map(|(_, name)| PaintColor::theme(*name))
    }

    /// The instance's `bg` prop, painted under every cell.
    pub fn base_bg(&self) -> Option<PaintColor> {
        self.props
            .get("bg")
            .and_then(PropValue::as_str)
            .map(PaintColor::theme)
    }

    pub fn paint(&self, role: &str) -> (PaintColor, Option<PaintColor>) {
        (self.fg(role), self.base_bg())
    }

    pub fn paint_on(&self, fg_role: &str, bg_role: &str) -> (PaintColor, Option<PaintColor>) {
        (
            self.fg(fg_role),
            self.bg(bg_role).or_else(|| self.base_bg()),
        )
    }

    pub fn paint_bar(&self, role: &str) -> (PaintColor, Option<PaintColor>) {
        (self.fg(role), self.bg("bar_bg").or_else(|| self.base_bg()))
    }
}

pub(super) fn record_text<'a>(rec: &'a BTreeMap<String, PropValue>, key: &str) -> &'a str {
    rec.get(key).and_then(PropValue::as_str).unwrap_or("")
}

pub(super) fn record_int(rec: &BTreeMap<String, PropValue>, key: &str) -> i64 {
    rec.get(key).and_then(PropValue::as_int).unwrap_or(0)
}

pub(super) fn record_bool(rec: &BTreeMap<String, PropValue>, key: &str) -> bool {
    rec.get(key).and_then(PropValue::as_bool).unwrap_or(false)
}

const CONTAINER_ROLES: &[(&str, &str)] = &[
    ("border", "yellow"),
    ("title", "light_foreground"),
    ("text", "foreground"),
    ("dim", "dark_foreground"),
    ("err", "red"),
];

const DATA_ROLES: &[(&str, &str)] = &[
    ("border", "yellow"),
    ("title", "light_foreground"),
    ("text", "foreground"),
    ("dim", "dark_foreground"),
    ("selected_fg", "background"),
    ("selected_bg", "accent"),
    ("hotkey", "red"),
    ("header", "light_foreground"),
];

const BAR_ROLES: &[(&str, &str)] = &[
    ("text", "foreground"),
    ("dim", "dark_foreground"),
    ("accent", "accent"),
    ("selected_fg", "background"),
    ("selected_bg", "accent"),
    ("hotkey", "red"),
    ("mode_fg", "background"),
    ("mode_bg", "accent"),
    ("bar_bg", "lighter_background"),
];

const CONTROL_ROLES: &[(&str, &str)] = &[
    ("text", "foreground"),
    ("border", "light_foreground"),
    ("accent", "accent"),
    ("dim", "dark_foreground"),
    ("ok", "green"),
    ("err", "red"),
    ("fill", "green"),
    ("empty", "dark_foreground"),
];

const PROGRESS_ROLES: &[(&str, &str)] = &[
    ("text", "foreground"),
    ("dim", "dark_foreground"),
    ("fill", "green"),
    ("empty", "dark_foreground"),
];

const DIVIDER_ROLES: &[(&str, &str)] = &[("border", "selection"), ("title", "light_foreground")];

macro_rules! kind {
    ($key:literal, $container:expr, $min:expr, $default:expr, $resize_y:expr, $roles:expr, $render:path) => {
        WidgetKind {
            key: $key,
            container: $container,
            min_w: $min.0,
            min_h: $min.1,
            default_w: $default.0,
            default_h: $default.1,
            resize_y: $resize_y,
            roles: $roles,
            render: $render,
        }
    };
}

/// Every renderable kind, in Widgets-panel order.
pub fn kinds() -> &'static [WidgetKind] {
    static KINDS: &[WidgetKind] = &[
        kind!(
            "window",
            true,
            (2, 2),
            (24, 5),
            true,
            CONTAINER_ROLES,
            kinds::containers::render_window
        ),
        kind!(
            "dialog",
            true,
            (12, 5),
            (30, 7),
            true,
            CONTAINER_ROLES,
            kinds::containers::render_dialog
        ),
        kind!(
            "tabs",
            true,
            (3, 1),
            (16, 1),
            false,
            CONTAINER_ROLES,
            kinds::containers::render_tabs
        ),
        kind!(
            "group",
            true,
            (2, 1),
            (20, 3),
            true,
            CONTAINER_ROLES,
            kinds::containers::render_group
        ),
        kind!(
            "list",
            false,
            (3, 1),
            (20, 6),
            true,
            DATA_ROLES,
            kinds::data::render_list
        ),
        kind!(
            "table",
            false,
            (4, 2),
            (30, 6),
            true,
            DATA_ROLES,
            kinds::data::render_table
        ),
        kind!(
            "tree",
            false,
            (4, 2),
            (24, 6),
            true,
            DATA_ROLES,
            kinds::data::render_tree
        ),
        kind!(
            "menu",
            false,
            (6, 3),
            (18, 7),
            true,
            DATA_ROLES,
            kinds::data::render_menu
        ),
        kind!(
            "menubar",
            false,
            (4, 1),
            (30, 1),
            false,
            BAR_ROLES,
            kinds::data::render_menubar
        ),
        kind!(
            "statusbar",
            false,
            (3, 1),
            (40, 1),
            false,
            BAR_ROLES,
            kinds::data::render_statusbar
        ),
        kind!(
            "keyhints",
            false,
            (3, 1),
            (40, 1),
            false,
            BAR_ROLES,
            kinds::data::render_keyhints
        ),
        kind!(
            "breadcrumb",
            false,
            (3, 1),
            (30, 1),
            false,
            BAR_ROLES,
            kinds::data::render_breadcrumb
        ),
        kind!(
            "input",
            false,
            (3, 1),
            (12, 1),
            false,
            CONTROL_ROLES,
            kinds::controls::render_input
        ),
        kind!(
            "button",
            false,
            (4, 1),
            (8, 1),
            false,
            CONTROL_ROLES,
            kinds::controls::render_button
        ),
        kind!(
            "checkbox",
            false,
            (3, 1),
            (9, 1),
            false,
            CONTROL_ROLES,
            kinds::controls::render_checkbox
        ),
        kind!(
            "radio",
            false,
            (3, 1),
            (8, 1),
            false,
            CONTROL_ROLES,
            kinds::controls::render_radio
        ),
        kind!(
            "toggle",
            false,
            (2, 1),
            (6, 1),
            false,
            CONTROL_ROLES,
            kinds::controls::render_toggle
        ),
        kind!(
            "dropdown",
            false,
            (4, 1),
            (14, 1),
            false,
            CONTROL_ROLES,
            kinds::controls::render_dropdown
        ),
        kind!(
            "slider",
            false,
            (3, 1),
            (20, 1),
            false,
            CONTROL_ROLES,
            kinds::controls::render_slider
        ),
        kind!(
            "progress",
            false,
            (3, 1),
            (14, 1),
            false,
            PROGRESS_ROLES,
            kinds::controls::render_progress
        ),
        kind!(
            "sparkline",
            false,
            (2, 1),
            (20, 1),
            false,
            PROGRESS_ROLES,
            kinds::controls::render_sparkline
        ),
        kind!(
            "spinner",
            false,
            (1, 1),
            (12, 1),
            false,
            CONTROL_ROLES,
            kinds::controls::render_spinner
        ),
        kind!(
            "scrollbar",
            false,
            (1, 1),
            (1, 5),
            true,
            CONTROL_ROLES,
            kinds::controls::render_scrollbar
        ),
        kind!(
            "divider",
            false,
            (2, 1),
            (16, 1),
            true,
            DIVIDER_ROLES,
            kinds::controls::render_divider
        ),
    ];
    KINDS
}

/// Registry lookup by kind key.
pub fn kind_for(key: &str) -> Option<&'static WidgetKind> {
    kinds().iter().find(|k| k.key == key)
}

/// Smallest sensible `(w, h)` for a widget kind (cells). Unknown kinds →
/// `(1, 1)`.
pub fn min_size(kind: &str) -> (u32, u32) {
    kind_for(kind).map_or((1, 1), |k| (k.min_w, k.min_h))
}

/// Default stamp size for a widget kind (cells).
pub fn default_size(kind: &str) -> (u32, u32) {
    kind_for(kind).map_or((8, 1), |k| (k.default_w, k.default_h))
}

/// True when a kind can be resized vertically (multi-row bakes).
pub fn resizes_vertically(kind: &str) -> bool {
    kind_for(kind).is_some_and(|k| k.resize_y)
}

/// True for kinds a widget can be nested inside.
pub fn is_container(kind: &str) -> bool {
    kind_for(kind).is_some_and(|k| k.container)
}

/// Widgets-panel group for a kind.
pub fn category(kind: &str) -> &'static str {
    match kind {
        "window" | "dialog" | "tabs" | "group" => "Containers",
        "list" | "table" | "tree" | "menu" | "menubar" | "statusbar" | "keyhints"
        | "breadcrumb" => "Data",
        _ => "Controls",
    }
}

/// Roles the inspector offers for a kind: only what that renderer actually
/// paints with, in a stable reading order (structure first). The kind's
/// fallback role map stays the resolution table; this is the editable
/// surface.
pub fn kind_roles(kind: &str) -> Vec<&'static str> {
    let roles: &[&str] = match kind {
        "window" => &["border", "title", "dim", "err", "close"],
        "dialog" => &["border", "title", "text", "selected_fg", "selected_bg"],
        "tabs" => &["text", "dim", "selected_fg", "selected_bg", "border"],
        "group" => &["dim", "title", "border"],
        "list" => &["text", "dim", "selected_fg", "selected_bg"],
        "table" => &["header", "border", "dim", "text", "selected_fg", "selected_bg"],
        "tree" => &["text", "dim", "selected_fg", "selected_bg"],
        "menu" => &["border", "text", "dim", "hotkey", "selected_fg", "selected_bg"],
        "menubar" => &["text", "dim", "selected_fg", "selected_bg"],
        "statusbar" => &["text", "bar_bg", "dim", "mode_fg", "mode_bg"],
        "keyhints" => &["hotkey", "dim"],
        "breadcrumb" => &["text", "dim", "title"],
        "input" => &["text", "accent", "placeholder", "dim"],
        "button" => &["text", "selected_fg", "selected_bg"],
        "checkbox" | "radio" | "toggle" => &["text", "ok"],
        "dropdown" => &["text", "accent"],
        "slider" => &["dim", "accent", "fill"],
        "progress" => &["dim", "fill", "empty", "text"],
        "sparkline" => &["fill"],
        "spinner" => &["accent", "text"],
        "scrollbar" => &["thumb", "track"],
        "divider" => &["border", "title"],
        _ => &[],
    };
    roles.to_vec()
}

/// Resolved theme name for one role: instance `roles` → `props.fg` for body
/// text → kind skin → style roles → kind default → `foreground`.
pub fn role_name(widget: &WidgetBody, role: &str) -> String {
    role_name_in(widget, default_style(), role)
}

/// [`role_name`] against an explicit resolved style.
pub fn role_name_in(widget: &WidgetBody, style: &Style, role: &str) -> String {
    if let Some(name) = widget.roles.get(role) {
        return name.clone();
    }
    if role == "text" {
        if let Some(name) = widget.text("fg").filter(|s| !s.is_empty()) {
            return name.to_string();
        }
    }
    if let Some(name) = style.skin(&widget.kind).and_then(|skin| skin.role(role)) {
        return name.to_string();
    }
    if let Some(name) = style.role(role) {
        return name.to_string();
    }
    if let Some(kind) = kind_for(&widget.kind) {
        if let Some((_, name)) = kind.roles.iter().find(|(r, _)| *r == role) {
            return (*name).to_string();
        }
    }
    "foreground".to_string()
}

/// A role's theme name for one kind under a style, ignoring instance props
/// (template samples carry none). Used to tell a new style value from the
/// built-in `omarchy` one.
pub fn resolved_role(kind: &str, role: &str, style: &Style) -> String {
    if let Some(name) = style.skin(kind).and_then(|skin| skin.role(role)) {
        return name.to_string();
    }
    if let Some(name) = style.role(role) {
        return name.to_string();
    }
    if let Some(kind) = kind_for(kind) {
        if let Some((_, name)) = kind.roles.iter().find(|(r, _)| *r == role) {
            return (*name).to_string();
        }
    }
    "foreground".to_string()
}

/// Default props for a freshly armed kind: schema defaults plus the base ink.
pub fn default_props(kind: &str) -> BTreeMap<String, PropValue> {
    let mut props = schema::default_props(kind);
    schema::normalize_props(kind, &mut props);
    props
}

/// Map deprecated kinds to their current name and translate their props.
/// `panel` → `window`, `close` → `button` (compact `[X]`).
pub fn canonicalize(kind: &str, props: &mut BTreeMap<String, PropValue>) -> String {
    match kind {
        "panel" => {
            if !props.contains_key("border") {
                if let Some(style) = props.get("style").and_then(PropValue::as_str) {
                    let style = style.to_string();
                    props.insert("border".to_string(), PropValue::Text(style));
                }
            }
            props.remove("style");
            "window".to_string()
        }
        "close" => {
            let has_label = props
                .get("label")
                .and_then(PropValue::as_str)
                .is_some_and(|s| !s.is_empty());
            if !has_label {
                props.insert("label".to_string(), PropValue::Text("X".to_string()));
            }
            props.insert("style".to_string(), PropValue::Text("compact".to_string()));
            "button".to_string()
        }
        other => other.to_string(),
    }
}

/// Relative cells for `kind` at `w × h`, painted from `props` in the default
/// style.
pub fn cells_for(
    kind: &str,
    w: u32,
    h: u32,
    props: &BTreeMap<String, PropValue>,
) -> Vec<((i32, i32), Cell)> {
    cells_for_style(kind, w, h, props, default_style())
}

/// [`cells_for`] with an explicit style.
pub fn cells_for_style(
    kind: &str,
    w: u32,
    h: u32,
    props: &BTreeMap<String, PropValue>,
    style: &Style,
) -> Vec<((i32, i32), Cell)> {
    cells_for_style_clock(kind, w, h, props, style, None)
}

/// [`cells_for_style`] with a freeform widget's own clock (ms). Built-in kinds
/// ignore it: only freeform definitions carry frames.
pub fn cells_for_style_clock(
    kind: &str,
    w: u32,
    h: u32,
    props: &BTreeMap<String, PropValue>,
    style: &Style,
    clock_ms: Option<u64>,
) -> Vec<((i32, i32), Cell)> {
    if let Some(def) = style.freeform(kind) {
        let frame = clock_ms.map_or(0, |ms| def.frame_at(ms));
        return freeform::render_at(def, props, w, h, frame);
    }
    cells_with_prov(kind, w, h, props, style).0
}

/// [`cells_for_style`] on the live preview clock: spinners and animated
/// freeform widgets move, every other kind renders exactly as the static
/// path. Panel and browser previews use this; `None` is static.
pub fn cells_for_style_anim(
    kind: &str,
    w: u32,
    h: u32,
    props: &BTreeMap<String, PropValue>,
    style: &Style,
    anim: Option<Anim>,
) -> Vec<((i32, i32), Cell)> {
    if let Some(def) = style.freeform(kind) {
        let frame = anim.map_or(0, |a| def.frame_at(a.now_ms));
        return freeform::render_at(def, props, w, h, frame);
    }
    cells_with_prov_anim(kind, w, h, props, style, anim).0
}

/// Live preview interval of a kind under `style`, if its snippet or browser
/// preview moves on its own: an animated freeform widget's shortest frame, or
/// a spinner's glyph step.
pub fn preview_step_ms(kind: &str, style: &Style) -> Option<u64> {
    if let Some(def) = style.freeform(kind) {
        return def.is_animated().then(|| def.min_frame_ms());
    }
    // Panel snippets render the schema default preset (braille).
    (kind == "spinner").then(|| spinner_interval_ms("braille"))
}

/// One render plus, for every stored cell, the skin glyph slot and role names
/// that produced it. This is the pre-change cell output with provenance
/// switched on; style-template builds use it to remember what each sample
/// cell means before the art becomes plain paint.
pub fn cells_with_prov(
    kind: &str,
    w: u32,
    h: u32,
    props: &BTreeMap<String, PropValue>,
    style: &Style,
) -> (Cells, ProvMap) {
    cells_with_prov_anim(kind, w, h, props, style, None)
}

/// [`cells_with_prov`] on a live clock: spinners and focus carets move;
/// every other kind paints exactly what the static path paints.
pub fn cells_with_prov_anim(
    kind: &str,
    w: u32,
    h: u32,
    props: &BTreeMap<String, PropValue>,
    style: &Style,
    anim: Option<Anim>,
) -> (Cells, ProvMap) {
    let Some(entry) = kind_for(kind) else {
        return (Vec::new(), BTreeMap::new());
    };
    let mut props = props.clone();
    schema::normalize_props(kind, &mut props);
    let fallback = Skin::default();
    let skin = style.skin(kind).unwrap_or(&fallback);
    let ctx = RenderCtx {
        kind: entry.key,
        w: w.clamp(1, MAX_BAKE_DIM) as usize,
        h: h.clamp(1, MAX_BAKE_DIM) as usize,
        anim,
        props: &props,
        roles: &BTreeMap::new(),
        skin,
        style_roles: &style.roles,
        kind_roles: entry.roles,
    };
    let mut buf = CellBuf::tracking(ctx.w, ctx.h);
    (entry.render)(&ctx, &mut buf);
    buf.into_parts()
}

/// One widget node's absolute cells at its current rect (default style).
/// Non-widget nodes render nothing.
pub fn widget_cells(widget: &Node) -> Vec<((i32, i32), Cell)> {
    widget_cells_styled(widget, default_style())
}

/// [`widget_cells`] resolved through a document style source.
pub fn widget_cells_with(widget: &Node, source: StyleSource<'_>) -> Vec<((i32, i32), Cell)> {
    widget_cells_styled(widget, source.for_widget(widget))
}

/// [`widget_cells`] with an explicit style and the instance's role overrides.
pub fn widget_cells_styled(widget: &Node, style: &Style) -> Vec<((i32, i32), Cell)> {
    widget_cells_styled_anim(widget, style, None)
}

/// [`widget_cells_styled`] with a live clock. Only animated kinds look
/// different; every other kind renders exactly as the static path.
pub fn widget_cells_styled_anim(
    widget: &Node,
    style: &Style,
    anim: Option<Anim>,
) -> Vec<((i32, i32), Cell)> {
    let clock = anim.map(|a| a.now_ms);
    widget_cells_styled_clock(widget, style, anim, clock)
}

/// [`widget_cells_styled_anim`] with a separate freeform clock: the render
/// walk turns a multi-frame document's playhead into the widget timeline, so
/// frame N renders the same cells in the app and in every export.
pub(crate) fn widget_cells_styled_clock(
    widget: &Node,
    style: &Style,
    anim: Option<Anim>,
    freeform_ms: Option<u64>,
) -> Vec<((i32, i32), Cell)> {
    let Some(body) = widget.widget_body() else {
        return Vec::new();
    };
    let rect = body.rect;
    if style.freeform(&body.kind).is_some() {
        return cells_for_style_clock(&body.kind, rect.w, rect.h, &body.props, style, freeform_ms)
            .into_iter()
            .map(|((dx, dy), c)| {
                (
                    (
                        rect.x.saturating_add(dx),
                        rect.y.saturating_add(dy),
                    ),
                    c,
                )
            })
            .collect();
    }
    let Some(entry) = kind_for(&body.kind) else {
        return Vec::new();
    };
    let mut props = body.props.clone();
    schema::normalize_props(&body.kind, &mut props);
    let fallback = Skin::default();
    let skin = style.skin(&body.kind).unwrap_or(&fallback);
    let ctx = RenderCtx {
        kind: entry.key,
        w: rect.w.clamp(1, MAX_BAKE_DIM) as usize,
        h: rect.h.clamp(1, MAX_BAKE_DIM) as usize,
        anim,
        props: &props,
        roles: &body.roles,
        skin,
        style_roles: &style.roles,
        kind_roles: entry.roles,
    };
    let mut buf = CellBuf::new(ctx.w, ctx.h);
    (entry.render)(&ctx, &mut buf);
    buf.into_cells()
        .into_iter()
        .map(|((dx, dy), c)| {
            (
                (
                    rect.x.saturating_add(dx),
                    rect.y.saturating_add(dy),
                ),
                c,
            )
        })
        .collect()
}

/// Topmost widget whose rendered art covers `(x, y)` on `frame`, optionally
/// restricted to one layer.
pub fn widget_art_at(
    doc: &Document,
    frame: u32,
    x: i32,
    y: i32,
    layer: Option<usize>,
) -> Option<&Node> {
    widget_art_at_with(
        doc,
        StyleSource {
            embedded: &doc.styles,
            library: None,
        },
        frame,
        x,
        y,
        layer,
    )
}

/// [`widget_art_at`] resolved through a style source. Art is read at the same
/// deterministic frame/time the canvas uses: a multi-frame document maps the
/// playhead through each widget's own timing, a one-frame document reads
/// frame 0 (the static render).
pub fn widget_art_at_with<'a>(
    doc: &'a Document,
    source: StyleSource<'_>,
    frame: u32,
    x: i32,
    y: i32,
    layer: Option<usize>,
) -> Option<&'a Node> {
    let freeform_ms = (doc.frames.len() > 1).then(|| doc.frames.time_at(frame as usize));
    doc.nodes.iter().rev().find(|w| {
        if w.widget_body().is_none() {
            return false;
        }
        w.visible
            && layer.is_none_or(|l| l == w.layer)
            && widget_cells_styled_clock(w, source.for_widget(w), None, freeform_ms)
                .iter()
                .any(|((cx, cy), _)| *cx == x && *cy == y)
    })
}

/// One patch per touched layer that bakes `ids` (and every descendant) into
/// plain paint on `frame`. The instance list is untouched.
pub fn flatten_patches(doc: &Document, ids: &[u32], frame: u32) -> Vec<(usize, Layer)> {
    flatten_patches_with(
        doc,
        ids,
        StyleSource {
            embedded: &doc.styles,
            library: None,
        },
        frame,
    )
}

/// [`flatten_patches`] resolved through a style source. Art is read at the
/// same deterministic frame/time the canvas uses, then baked into the layer's
/// frame-0 cel: a widget is one object across every frame, so the playhead's
/// look is what becomes paint. A one-frame document reads frame 0.
pub fn flatten_patches_with(
    doc: &Document,
    ids: &[u32],
    source: StyleSource<'_>,
    frame: u32,
) -> Vec<(usize, Layer)> {
    let freeform_ms = (doc.frames.len() > 1).then(|| doc.frames.time_at(frame as usize));
    let mut wanted: HashSet<u32> = HashSet::new();
    for id in ids {
        for family in doc.node_family(*id) {
            wanted.insert(family);
        }
    }
    let mut patches: Vec<(usize, Layer)> = Vec::new();
    for widget in doc.nodes.iter().filter(|w| wanted.contains(&w.id)) {
        let slot = match patches.iter().position(|(l, _)| *l == widget.layer) {
            Some(i) => i,
            None => {
                patches.push((widget.layer, Layer::new()));
                patches.len() - 1
            }
        };
        let own = doc.layers.get(widget.layer).map(|nl| nl.cel(0));
        for ((x, y), cell) in
            widget_cells_styled_clock(widget, source.for_widget(widget), None, freeform_ms)
        {
            // Paint wins over widget art on screen, so flattening keeps it.
            if own.and_then(|l| l.get(x, y)).is_some() {
                continue;
            }
            patches[slot].1.set(x, y, cell);
        }
        // The object's own canvas bakes too, clipped like the render walk and
        // under any hand paint on its layer.
        if let Some(rect) = widget.interior_rect() {
            let clip = crate::render::node_clip(doc, widget);
            let region = match clip {
                Some(c) => crate::render::intersect_rects(c, rect),
                None => rect,
            };
            for ((cx, cy), cell) in widget.cel(0).entries() {
                let (x, y) = (rect.x.saturating_add(cx), rect.y.saturating_add(cy));
                if !region.contains(x, y) || own.and_then(|l| l.get(x, y)).is_some() {
                    continue;
                }
                patches[slot].1.set(x, y, cell);
            }
        }
    }
    patches
}

/// Flatten every widget in `doc` into its layer and drop the widget nodes.
/// Reads frame 0: the CLI's flatten is deterministic and `.oframe` files are
/// not playhead-bound.
pub fn flatten_doc(doc: &mut Document) -> bool {
    let ids: Vec<u32> = doc
        .nodes
        .iter()
        .filter(|n| n.is_widget())
        .map(|n| n.id)
        .collect();
    if ids.is_empty() {
        return false;
    }
    for (layer, patch) in flatten_patches(doc, &ids, 0) {
        if let Some(nl) = doc.layers.get_mut(layer) {
            nl.cel_mut(0).apply(&patch);
        }
    }
    doc.nodes.retain(|n| !ids.contains(&n.id));
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    fn props(kind: &str, label: &str, style: &str) -> BTreeMap<String, PropValue> {
        let mut props = default_props(kind);
        props.insert("label".to_string(), PropValue::Text(label.to_string()));
        props.insert("style".to_string(), PropValue::Text(style.to_string()));
        props
    }

    fn row_of(kind: &str, w: u32, h: u32, p: &BTreeMap<String, PropValue>) -> String {
        let mut s = vec![' '; w as usize];
        for ((x, _), c) in cells_for(kind, w, h, p) {
            if let Some(ch) = c.ch.chars().next() {
                s[x as usize] = ch;
            }
        }
        s.into_iter().collect()
    }

    #[test]
    fn catalog_parses_all_kinds() {
        assert!(kinds().len() >= 24, "kinds: {}", kinds().len());
        for kind in [
            "window",
            "dialog",
            "tabs",
            "group",
            "list",
            "table",
            "tree",
            "menu",
            "menubar",
            "statusbar",
            "keyhints",
            "breadcrumb",
            "input",
            "button",
            "checkbox",
            "radio",
            "toggle",
            "dropdown",
            "slider",
            "progress",
            "sparkline",
            "spinner",
            "scrollbar",
            "divider",
        ] {
            assert!(kind_for(kind).is_some(), "missing {kind}");
        }
        // The legacy catalog still exists for v1/v2 migration.
        assert!(migrate::spec("panel").is_some());
        assert!(migrate::spec("close").is_some());
    }

    #[test]
    fn render_button_exact_and_scaled() {
        assert_eq!(
            row_of("button", 8, 1, &props("button", "OK", "light")),
            "[ OK ]  "
        );
        // Wider keeps the label and grows.
        let cells = cells_for("button", 12, 1, &props("button", "OK", "light"));
        assert!(cells.iter().all(|((x, _), _)| *x < 12));
        assert!(cells.iter().any(|(_, c)| c.ch == "O"));
        // Unknown kind → no art.
        assert!(cells_for("nope", 8, 1, &BTreeMap::new()).is_empty());
    }

    #[test]
    fn render_progress_fill_math() {
        let mut p = props("progress", "", "light");
        p.insert("value".to_string(), PropValue::Int(60));
        let row = row_of("progress", 14, 1, &p);
        assert_eq!(&row[..1], "[");
        let fill = row.chars().filter(|c| *c == '█').count();
        let track = row.chars().filter(|c| *c == '░').count();
        assert_eq!(fill + track, 8);
        assert!((fill as i32 - 5).abs() <= 1, "fill={fill} row={row}");
        assert!(row.ends_with("60%"));
    }

    #[test]
    fn render_window_reflow() {
        let p = props("window", "Title", "rounded");
        let cells = cells_for("window", 24, 5, &p);
        let at = |x: usize, y: usize| -> Option<char> {
            cells
                .iter()
                .find(|((cx, cy), _)| *cx as usize == x && *cy as usize == y)
                .and_then(|(_, c)| c.ch.chars().next())
        };
        assert_eq!(at(0, 0), Some('╭'));
        assert_eq!(at(23, 0), Some('╮'));
        assert_eq!(at(0, 4), Some('╰'));
        assert_eq!(at(23, 4), Some('╯'));
        assert_eq!(at(0, 2), Some('│'));
        assert_eq!(at(23, 2), Some('│'));
        // Narrow window still has four corners.
        let mut ascii = props("window", "T", "");
        ascii.insert("border".to_string(), PropValue::Text("ascii".to_string()));
        let cells = cells_for("window", 10, 3, &ascii);
        let corners = cells.iter().filter(|(_, c)| c.ch == "+").count();
        assert_eq!(corners, 4);
    }

    #[test]
    fn render_scrollbar_and_divider_scale() {
        let cells = cells_for("scrollbar", 1, 8, &props("scrollbar", "", "vertical"));
        assert_eq!(cells.len(), 8);
        assert_eq!(cells[0].1.ch, "▲");
        assert_eq!(cells[7].1.ch, "▼");
        let cells = cells_for("divider", 20, 1, &props("divider", "", "light"));
        assert_eq!(cells.len(), 20);
        assert!(cells.iter().all(|(_, c)| c.ch == "─"));
    }

    #[test]
    fn fit_line_uses_display_width() {
        assert_eq!(cellbuf::fit_line("漢", 4), "漢  ");
        assert_eq!(crate::model::width_of(&cellbuf::fit_line("漢", 4)), 4);
        assert_eq!(cellbuf::fit_line("漢漢漢", 4), "漢漢");
        assert_eq!(cellbuf::fit_line("a漢b", 3), "a漢");
        assert_eq!(cellbuf::fit_line("[ OK ]", 8), "[ OK ]  ");
        assert_eq!(cellbuf::fit_line("─", 3), "───");
    }

    #[test]
    fn render_scrollbar_vertical_honors_w() {
        let narrow = cells_for("scrollbar", 1, 8, &props("scrollbar", "", "vertical"));
        assert_eq!(narrow.len(), 8);
        assert!(narrow.iter().all(|((x, _), _)| *x == 0));
        assert_eq!(narrow[0].1.ch, "▲");
        assert_eq!(narrow[7].1.ch, "▼");
        let wide = cells_for("scrollbar", 3, 8, &props("scrollbar", "", "vertical"));
        assert_eq!(wide.len(), 8);
        assert!(
            wide.iter().all(|((x, _), _)| *x == 1),
            "centered: {:?}",
            wide.iter().map(|((x, _), _)| x).collect::<Vec<_>>()
        );
    }

    #[test]
    fn render_scrollbar_horizontal_tiny() {
        let row = |w: u32, style: &str| -> String {
            row_of("scrollbar", w, 1, &props("scrollbar", "", style))
        };
        assert_eq!(row(1, "horizontal"), "◄");
        assert_eq!(row(2, "horizontal"), "◄►");
        assert_eq!(row(3, "horizontal"), "◄█►");
        assert_eq!(row(5, "horizontal"), "◄█░░►");
        assert_eq!(row(2, "ascii_horizontal"), "<>");
        assert_eq!(row(4, "ascii_horizontal"), "<#->");
    }

    #[test]
    fn render_scrollbar_vertical_tiny() {
        let col = |h: u32, style: &str| -> String {
            let mut s = vec![' '; h as usize];
            for ((_, y), c) in cells_for("scrollbar", 1, h, &props("scrollbar", "", style)) {
                s[y as usize] = c.ch.chars().next().unwrap();
            }
            s.into_iter().collect()
        };
        assert_eq!(col(1, "vertical"), "▲");
        assert_eq!(col(2, "vertical"), "▲▼");
        assert_eq!(col(3, "vertical"), "▲█▼");
        assert_eq!(col(3, "ascii_vertical"), "^#v");
    }

    #[test]
    fn min_size_covers_every_kind() {
        let expected: &[(&str, u32, u32)] = &[
            ("window", 2, 2),
            ("dialog", 12, 5),
            ("tabs", 3, 1),
            ("group", 2, 1),
            ("list", 3, 1),
            ("table", 4, 2),
            ("tree", 4, 2),
            ("menu", 6, 3),
            ("menubar", 4, 1),
            ("statusbar", 3, 1),
            ("keyhints", 3, 1),
            ("breadcrumb", 3, 1),
            ("input", 3, 1),
            ("button", 4, 1),
            ("checkbox", 3, 1),
            ("radio", 3, 1),
            ("toggle", 2, 1),
            ("dropdown", 4, 1),
            ("slider", 3, 1),
            ("progress", 3, 1),
            ("sparkline", 2, 1),
            ("spinner", 1, 1),
            ("scrollbar", 1, 1),
            ("divider", 2, 1),
        ];
        for (kind, w, h) in expected {
            assert_eq!(min_size(kind), (*w, *h), "min for {kind}");
            let cells = cells_for(kind, *w, *h, &default_props(kind));
            assert!(!cells.is_empty(), "{kind} empty at min");
            for ((x, y), _) in &cells {
                assert!(
                    (0..(*w as i32)).contains(x) && (0..(*h as i32)).contains(y),
                    "{kind} cell ({x},{y}) outside {w}x{h}"
                );
            }
        }
        assert_eq!(min_size("nope"), (1, 1));
        assert_eq!(min_size(""), (1, 1));
    }

    #[test]
    fn min_size_bakes_keep_structure() {
        let glyphs = |kind: &str| -> Vec<char> {
            let (w, h) = min_size(kind);
            cells_for(kind, w, h, &default_props(kind))
                .into_iter()
                .map(|(_, c)| c.ch.chars().next().unwrap())
                .collect()
        };
        let window: Vec<char> = cells_for("window", 2, 2, &props("window", "", "rounded"))
            .into_iter()
            .map(|(_, c)| c.ch.chars().next().unwrap())
            .collect();
        for corner in ['╭', '╮', '╰', '╯'] {
            assert!(
                window.contains(&corner),
                "window lacks {corner}: {window:?}"
            );
        }
        for kind in ["button", "input", "dropdown", "progress"] {
            let g = glyphs(kind);
            assert!(g.contains(&'['), "{kind} lost [");
            assert!(g.contains(&']'), "{kind} lost ]");
        }
        // Bracket tabs are opt-in now; the shape still survives the min size.
        let mut tabs = default_props("tabs");
        tabs.insert("style".to_string(), PropValue::Text("bracket".to_string()));
        let (tw, th) = min_size("tabs");
        let g: Vec<char> = cells_for("tabs", tw, th, &tabs)
            .into_iter()
            .map(|(_, c)| c.ch.chars().next().unwrap())
            .collect();
        assert!(g.contains(&'[') && g.contains(&']'), "bracket tabs: {g:?}");
        assert!(glyphs("progress").contains(&'█'));
        let radio = glyphs("radio");
        assert!(radio.contains(&'(') && radio.contains(&')'));
        let check = glyphs("checkbox");
        assert!(check.contains(&'[') && check.contains(&']'));
        assert!(glyphs("divider").iter().all(|c| *c == '─'));
    }

    #[test]
    fn render_clamps_huge_dims() {
        let cells = cells_for("divider", u32::MAX, u32::MAX, &default_props("divider"));
        assert_eq!(cells.len(), 256 * 256);
        let cells = cells_for("window", 10000, 10000, &default_props("window"));
        assert!(cells.len() <= 256 * 256);
        assert!(cells
            .iter()
            .all(|((x, y), _)| (0..256).contains(x) && (0..256).contains(y)));
        let cells = cells_for("button", 0, 0, &default_props("button"));
        assert!(!cells.is_empty(), "zero dims clamp to 1, not empty");
    }

    #[test]
    fn window_title_row_property() {
        for style in ["rounded", "light", "heavy", "double", "ascii"] {
            for w in 2..40u32 {
                let mut p = default_props("window");
                p.insert("border".to_string(), PropValue::Text(style.to_string()));
                p.insert("label".to_string(), PropValue::Text("Title".to_string()));
                let cells = cells_for("window", w, 3, &p);
                assert!(
                    cells.iter().all(|((x, _), _)| (*x as u32) < w),
                    "w={w} style={style}"
                );
                let corners = cells
                    .iter()
                    .filter(|(_, c)| {
                        matches!(
                            c.ch.as_str(),
                            "╭" | "╮"
                                | "╰"
                                | "╯"
                                | "┌"
                                | "┐"
                                | "└"
                                | "┘"
                                | "┏"
                                | "┓"
                                | "┗"
                                | "┛"
                                | "╔"
                                | "╗"
                                | "╚"
                                | "╝"
                                | "+"
                        )
                    })
                    .count();
                assert!(corners >= 4, "corners w={w} style={style}: {corners}");
            }
        }
    }

    #[test]
    fn render_label_and_colors() {
        let mut p = props("checkbox", "no", "unchecked");
        p.insert("fg".to_string(), PropValue::Text("red".to_string()));
        p.insert("checked".to_string(), PropValue::Bool(false));
        let cells = cells_for("checkbox", 9, 1, &p);
        assert_eq!(row_of("checkbox", 9, 1, &p), "[ ] no   ");
        // The ink prop paints body text; structure keeps its role colour.
        let label = cells
            .iter()
            .find(|((x, _), c)| *x == 4 && c.ch == "n")
            .map(|(_, c)| c.fg.clone());
        assert_eq!(label, Some(PaintColor::theme("red")));
        let fg = PaintColor::theme("red");
        assert!(cells.iter().any(|(_, c)| c.fg == fg));
        // State props pick the glyphs.
        let mut checked = props("checkbox", "no", "unchecked");
        checked.insert("checked".to_string(), PropValue::Bool(true));
        assert_eq!(row_of("checkbox", 9, 1, &checked), "[x] no   ");
        let mut radio = props("radio", "on", "");
        radio.insert("on".to_string(), PropValue::Bool(true));
        let radio = row_of("radio", 9, 1, &radio);
        assert!(radio.starts_with("(◉)"), "{radio}");
        let mut button = props("button", "OK", "light");
        button.insert("focused".to_string(), PropValue::Bool(true));
        assert_eq!(row_of("button", 9, 1, &button), "[>OK<]   ");
    }
}
