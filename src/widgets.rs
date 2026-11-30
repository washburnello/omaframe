//! Widget objects: registry-driven live rendering plus legacy migration.
//!
//! A widget is a [`WidgetInstance`] in [`Document::widgets`]; its art is built
//! at compose time, never stored in layers. [`render`] derives one overlay
//! layer per document layer (a child's art wins over its parent's because the
//! widget list is z-ordered). Hand paint on a layer always wins over that
//! layer's overlay.
//!
//! Kinds come from the catalog in `assets/widgets.toml` (labels, defaults and
//! style templates). [`WidgetKind`] adds the render function, minimum size,
//! resize axes and container flag. Kind state lives in
//! [`WidgetInstance::props`] (`checked`, `on`, `focused`, `value`, …).
//!
//! v1/v2 files stored widget art as layer cells. [`migrate_legacy`] bakes the
//! old shape again, finds the layer holding that art, deletes only cells that
//! still match and turns each record into an instance.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::OnceLock;

use crate::model::{
    Cell, Document, Layer, LegacyWidget, NamedLayer, PaintColor, PropValue, Rect, WidgetInstance,
    width_of,
};

/// Maximum bake dimension (cells). Rendering clamps `w`/`h` here so a hostile
/// or runaway resize (or a malicious `default_w/h` in the catalog) can never
/// allocate a `256×256`-plus cell vec.
pub const MAX_BAKE_DIM: u32 = 256;

/// One catalog entry: identity + defaults + style templates.
#[derive(Clone, Debug)]
pub struct WidgetSpec {
    pub kind: String,
    pub label: String,
    pub default_w: u32,
    pub default_h: u32,
    pub styles: Vec<String>,
    /// `template_<style>` values keyed by style name.
    pub templates: HashMap<String, String>,
}

impl WidgetSpec {
    /// Template for `style`, else the first listed style's template, else
    /// any template, else empty.
    pub fn template(&self, style: &str) -> &str {
        if let Some(t) = self.templates.get(style) {
            return t;
        }
        if let Some(first) = self.styles.first() {
            if let Some(t) = self.templates.get(first.as_str()) {
                return t;
            }
        }
        self.templates.values().next().map(String::as_str).unwrap_or("")
    }
}

/// Parsed catalog, sorted by kind.
pub fn catalog() -> &'static Vec<WidgetSpec> {
    static CACHE: OnceLock<Vec<WidgetSpec>> = OnceLock::new();
    CACHE.get_or_init(|| {
        let mut specs = parse_catalog(include_str!("../assets/widgets.toml"));
        specs.sort_by(|a, b| a.kind.cmp(&b.kind));
        specs
    })
}

/// Look up one kind's catalog entry by name.
pub fn spec(kind: &str) -> Option<&'static WidgetSpec> {
    catalog().iter().find(|s| s.kind == kind)
}

/// Cell output of one render function, relative to the widget rect.
pub type RenderFn = fn(&RenderCtx, &mut Vec<((i32, i32), Cell)>);

/// One renderable widget kind. `render` writes relative `(x, y)` cells at the
/// instance's own colours.
pub struct WidgetKind {
    pub key: &'static str,
    pub container: bool,
    pub min_w: u32,
    pub min_h: u32,
    pub default_w: u32,
    pub default_h: u32,
    /// Offer the vertical resize axis (single-row kinds lock it).
    pub resize_y: bool,
    pub render: RenderFn,
}

/// Render context: geometry, resolved label/style and paint.
pub struct RenderCtx<'a> {
    w: usize,
    h: usize,
    label: &'a str,
    style: &'a str,
    props: &'a BTreeMap<String, PropValue>,
    fg: PaintColor,
    bg: Option<PaintColor>,
}

impl RenderCtx<'_> {
    fn push(&self, out: &mut Vec<((i32, i32), Cell)>, cells: Vec<(usize, usize, String)>) {
        for (x, y, ch) in cells {
            out.push((
                (x as i32, y as i32),
                Cell::new(ch, self.fg.clone(), self.bg.clone()),
            ));
        }
    }

    fn integer(&self, key: &str) -> Option<i64> {
        self.props.get(key).and_then(PropValue::as_int)
    }
}

/// Per-kind render shims: each looks up its catalog entry and the shared
/// template machinery, so art matches the historic bake exactly.
macro_rules! generic_render {
    ($name:ident, $kind:literal) => {
        fn $name(ctx: &RenderCtx, out: &mut Vec<((i32, i32), Cell)>) {
            if let Some(spec) = spec($kind) {
                let cells = bake_generic(spec, ctx.style, ctx.w, ctx.h, ctx.label);
                ctx.push(out, cells);
            }
        }
    };
}

generic_render!(render_button, "button");
generic_render!(render_input, "input");
generic_render!(render_dropdown, "dropdown");
generic_render!(render_radio, "radio");
generic_render!(render_checkbox, "checkbox");
generic_render!(render_toggle, "toggle");
generic_render!(render_close, "close");
generic_render!(render_tabs, "tabs");

fn render_panel(ctx: &RenderCtx, out: &mut Vec<((i32, i32), Cell)>) {
    if let Some(spec) = spec("panel") {
        ctx.push(out, bake_panel(spec, ctx.style, ctx.w, ctx.h, ctx.label));
    }
}

fn render_scrollbar(ctx: &RenderCtx, out: &mut Vec<((i32, i32), Cell)>) {
    if let Some(spec) = spec("scrollbar") {
        ctx.push(out, bake_scrollbar(spec, ctx.style, ctx.w, ctx.h));
    }
}

fn render_divider(ctx: &RenderCtx, out: &mut Vec<((i32, i32), Cell)>) {
    if let Some(spec) = spec("divider") {
        ctx.push(out, bake_divider(spec, ctx.style, ctx.w, ctx.h));
    }
}

fn render_progress(ctx: &RenderCtx, out: &mut Vec<((i32, i32), Cell)>) {
    let pct = ctx.integer("value").map(|v| (v as f64 / 100.0).clamp(0.0, 1.0));
    ctx.push(out, bake_progress(ctx.style, ctx.w, ctx.h, ctx.label, pct));
}

macro_rules! kind {
    ($key:literal, $container:expr, $min:expr, $default:expr, $resize_y:expr, $render:ident) => {
        WidgetKind {
            key: $key,
            container: $container,
            min_w: $min.0,
            min_h: $min.1,
            default_w: $default.0,
            default_h: $default.1,
            resize_y: $resize_y,
            render: $render,
        }
    };
}

/// Every renderable kind, in display order (the Widgets panel order).
pub fn kinds() -> &'static [WidgetKind] {
    static KINDS: &[WidgetKind] = &[
        kind!("button", false, (4, 1), (8, 1), false, render_button),
        kind!("input", false, (3, 1), (12, 1), false, render_input),
        kind!("dropdown", false, (4, 1), (14, 1), false, render_dropdown),
        kind!("radio", false, (3, 1), (8, 1), false, render_radio),
        kind!("checkbox", false, (3, 1), (9, 1), false, render_checkbox),
        kind!("toggle", false, (2, 1), (6, 1), false, render_toggle),
        kind!("close", false, (3, 1), (3, 1), false, render_close),
        kind!("scrollbar", false, (1, 1), (1, 5), true, render_scrollbar),
        kind!("progress", false, (3, 1), (14, 1), false, render_progress),
        kind!("divider", false, (2, 1), (16, 1), false, render_divider),
        kind!("panel", true, (2, 2), (24, 5), true, render_panel),
        kind!("tabs", false, (3, 1), (16, 1), false, render_tabs),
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

/// True for kinds a widget can be nested inside (panels today).
pub fn is_container(kind: &str) -> bool {
    kind_for(kind).is_some_and(|k| k.container)
}

fn text_prop<'a>(props: &'a BTreeMap<String, PropValue>, key: &str) -> Option<&'a str> {
    props.get(key).and_then(PropValue::as_str)
}

fn flag_prop(props: &BTreeMap<String, PropValue>, key: &str) -> bool {
    props.get(key).and_then(PropValue::as_bool).unwrap_or(false)
}

/// Resolved display label (empty falls back to the catalog default).
fn label_of<'a>(kind: &str, props: &'a BTreeMap<String, PropValue>) -> &'a str {
    let label = text_prop(props, "label").unwrap_or("");
    if label.is_empty() {
        spec(kind).map(|s| s.label.as_str()).unwrap_or("")
    } else {
        label
    }
}

/// Resolved template style, with state props overriding state words.
fn style_of(kind: &str, props: &BTreeMap<String, PropValue>) -> String {
    let base = text_prop(props, "style")
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .or_else(|| spec(kind).and_then(|s| s.styles.first().cloned()))
        .unwrap_or_default();
    match kind {
        "button" | "dropdown" | "tabs" => {
            if flag_prop(props, "focused") {
                "focused".to_string()
            } else {
                base
            }
        }
        "radio" => {
            let on = flag_prop(props, "on");
            let ascii = flag_prop(props, "ascii");
            match (ascii, on) {
                (true, true) => "ascii_on".to_string(),
                (true, false) => "ascii_off".to_string(),
                (false, true) => "on".to_string(),
                (false, false) => "off".to_string(),
            }
        }
        "checkbox" => {
            if flag_prop(props, "checked") {
                "checked".to_string()
            } else {
                "unchecked".to_string()
            }
        }
        "toggle" => match (flag_prop(props, "ascii"), flag_prop(props, "on")) {
            (true, true) => "ascii_on".to_string(),
            (true, false) => "ascii_off".to_string(),
            (false, true) => "on".to_string(),
            (false, false) => "off".to_string(),
        },
        _ => base,
    }
}

fn paint_of(props: &BTreeMap<String, PropValue>) -> (PaintColor, Option<PaintColor>) {
    let fg = text_prop(props, "fg")
        .map(PaintColor::theme)
        .unwrap_or_else(|| PaintColor::theme("foreground"));
    let bg = text_prop(props, "bg")
        .filter(|s| !s.is_empty())
        .map(PaintColor::theme);
    (fg, bg)
}

/// Default props for a freshly armed kind: catalog label/style plus its state
/// defaults. The caller overrides `fg`/`bg` with the current pots.
pub fn default_props(kind: &str) -> BTreeMap<String, PropValue> {
    let mut props = BTreeMap::new();
    let label = spec(kind).map(|s| s.label.clone()).unwrap_or_default();
    props.insert("label".to_string(), PropValue::Text(label));
    if let Some(style) = spec(kind).and_then(|s| s.styles.first()) {
        props.insert("style".to_string(), PropValue::Text(style.clone()));
    }
    // State kinds render from their state prop; keep the stored style word
    // consistent with the default state.
    let state_style = match kind {
        "checkbox" => Some("unchecked"),
        "radio" | "toggle" => Some("off"),
        _ => None,
    };
    if let Some(style) = state_style {
        props.insert("style".to_string(), PropValue::Text(style.to_string()));
    }
    for key in ["focused", "on", "checked", "ascii"] {
        let applies = match key {
            "focused" => matches!(kind, "button" | "dropdown" | "tabs"),
            "on" => matches!(kind, "radio" | "toggle"),
            "checked" => kind == "checkbox",
            "ascii" => matches!(kind, "radio" | "toggle"),
            _ => false,
        };
        if applies {
            props.insert(key.to_string(), PropValue::Bool(false));
        }
    }
    props
}

/// Relative cells for `kind` at `w × h`, painted from `props`.
pub fn cells_for(
    kind: &str,
    w: u32,
    h: u32,
    props: &BTreeMap<String, PropValue>,
) -> Vec<((i32, i32), Cell)> {
    let Some(entry) = kind_for(kind) else {
        return Vec::new();
    };
    let (fg, bg) = paint_of(props);
    let style = style_of(kind, props);
    let ctx = RenderCtx {
        w: w.clamp(1, MAX_BAKE_DIM) as usize,
        h: h.clamp(1, MAX_BAKE_DIM) as usize,
        label: label_of(kind, props),
        style: &style,
        props,
        fg,
        bg,
    };
    let mut out = Vec::new();
    (entry.render)(&ctx, &mut out);
    out
}

/// One widget's absolute cells at its current rect.
pub fn widget_cells(widget: &WidgetInstance) -> Vec<((i32, i32), Cell)> {
    cells_for(&widget.kind, widget.rect.w, widget.rect.h, &widget.props)
        .into_iter()
        .map(|((dx, dy), c)| {
            (
                (widget.rect.x.saturating_add(dx), widget.rect.y.saturating_add(dy)),
                c,
            )
        })
        .collect()
}

/// Derived overlay per document layer: `overlays[i]` holds layer `i`'s
/// widget art. Never persisted.
pub fn render(doc: &Document) -> Vec<Layer> {
    render_with_preview(doc, &[])
}

/// [`render`] with widgets drawn at preview rects instead (live drag).
pub fn render_with_preview(doc: &Document, preview: &[(u32, Rect)]) -> Vec<Layer> {
    let mut layers = vec![Layer::new(); doc.layers.len()];
    for widget in &doc.widgets {
        let rect = preview
            .iter()
            .find(|(id, _)| *id == widget.id)
            .map_or(widget.rect, |(_, r)| *r);
        let Some(target) = layers.get_mut(widget.layer) else {
            continue;
        };
        for ((dx, dy), cell) in cells_for(&widget.kind, rect.w, rect.h, &widget.props) {
            target.set(rect.x.saturating_add(dx), rect.y.saturating_add(dy), cell);
        }
    }
    layers
}

/// Topmost widget whose rendered art covers `(x, y)`, optionally restricted
/// to one layer.
pub fn widget_art_at(doc: &Document, x: i32, y: i32, layer: Option<usize>) -> Option<&WidgetInstance> {
    doc.widgets.iter().rev().find(|w| {
        layer.is_none_or(|l| l == w.layer)
            && cells_for(&w.kind, w.rect.w, w.rect.h, &w.props).iter().any(
                |((dx, dy), _)| w.rect.x.saturating_add(*dx) == x && w.rect.y.saturating_add(*dy) == y,
            )
    })
}

/// One patch per touched layer that bakes `ids` (and every descendant) into
/// plain paint. The instance list is untouched.
pub fn flatten_patches(doc: &Document, ids: &[u32]) -> Vec<(usize, Layer)> {
    let mut wanted: HashSet<u32> = HashSet::new();
    for id in ids {
        for family in doc.widget_family(*id) {
            wanted.insert(family);
        }
    }
    let mut patches: Vec<(usize, Layer)> = Vec::new();
    for widget in doc.widgets.iter().filter(|w| wanted.contains(&w.id)) {
        let slot = match patches.iter().position(|(l, _)| *l == widget.layer) {
            Some(i) => i,
            None => {
                patches.push((widget.layer, Layer::new()));
                patches.len() - 1
            }
        };
        let own = doc.layers.get(widget.layer).map(|nl| &nl.layer);
        for ((x, y), cell) in widget_cells(widget) {
            // Paint wins over widget art on screen, so flattening keeps it.
            if own.and_then(|l| l.get(x, y)).is_some() {
                continue;
            }
            patches[slot].1.set(x, y, cell);
        }
    }
    patches
}

/// Flatten every widget in `doc` into its layer and drop the instances.
pub fn flatten_doc(doc: &mut Document) -> bool {
    let ids: Vec<u32> = doc.widgets.iter().map(|w| w.id).collect();
    if ids.is_empty() {
        return false;
    }
    for (layer, patch) in flatten_patches(doc, &ids) {
        if let Some(nl) = doc.layers.get_mut(layer) {
            nl.layer.apply(&patch);
        }
    }
    doc.widgets.clear();
    true
}

/// Minimal reader for the `assets/widgets.toml` subset: `[[widget]]`
/// tables, `key = "value"`, `key = ["a", "b"]`, and `key = """multi…"""`
/// values. Anything else (comments, blanks) is skipped. Never panics.
fn parse_catalog(src: &str) -> Vec<WidgetSpec> {
    let mut specs = Vec::new();
    let mut cur: HashMap<String, String> = HashMap::new();
    let mut in_widget = false;
    let mut lines = src.lines().peekable();
    while let Some(line) = lines.next() {
        let t = line.trim();
        if t.is_empty() || t.starts_with('#') {
            continue;
        }
        if t == "[[widget]]" {
            if in_widget {
                if let Some(spec) = build_spec(&cur) {
                    specs.push(spec);
                }
            }
            cur = HashMap::new();
            in_widget = true;
            continue;
        }
        if !in_widget {
            continue;
        }
        let Some(eq) = t.find('=') else { continue };
        let key = t[..eq].trim().to_string();
        let mut val = t[eq + 1..].trim().to_string();
        if val.starts_with("\"\"\"") {
            // Triple-quoted: consume until the closing fence.
            let mut acc = val.trim_start_matches("\"\"\"").to_string();
            if acc.ends_with("\"\"\"") && acc.len() > 3 {
                acc.truncate(acc.len() - 3);
                cur.insert(key, acc);
                continue;
            }
            if acc.ends_with("\"\"\"") {
                acc.truncate(acc.len() - 3);
                cur.insert(key, acc);
                continue;
            }
            let mut done = false;
            for next in lines.by_ref() {
                if let Some(end) = next.find("\"\"\"") {
                    acc.push('\n');
                    acc.push_str(&next[..end]);
                    done = true;
                    break;
                }
                acc.push('\n');
                acc.push_str(next);
            }
            if done || !acc.is_empty() {
                cur.insert(key, acc);
            }
            continue;
        }
        if val.starts_with('[') {
            // String list: collect quoted items (single-line in practice).
            // Naive `split('"')` reader: backslash-escaped quotes inside an
            // item (e.g. `"a\"b"`) split the item — the catalog format has
            // no escapes, so such input degrades to extra items rather than
            // failing (see the escaped-quote test below).
            let items: Vec<String> = val
                .split('"')
                .skip(1)
                .step_by(2)
                .map(|s| s.to_string())
                .collect();
            cur.insert(key + "\u{0}list", items.join("\u{0}"));
            continue;
        }
        // Plain value: strip one layer of quotes, or parse a number.
        val = val.trim_matches('"').to_string();
        cur.insert(key, val);
    }
    if in_widget {
        if let Some(spec) = build_spec(&cur) {
            specs.push(spec);
        }
    }
    specs
}

fn get_list(map: &HashMap<String, String>, key: &str) -> Vec<String> {
    map.get(&(key.to_string() + "\u{0}list"))
        .map(|s| s.split('\u{0}').map(|s| s.to_string()).collect())
        .unwrap_or_default()
}

fn get_u32(map: &HashMap<String, String>, key: &str, fallback: u32) -> u32 {
    map.get(key)
        .and_then(|s| s.parse::<u32>().ok())
        // Clamp hostile catalog values (e.g. default_w = 999999999) so
        // callers sizing from spec defaults stay within bake bounds.
        .map(|n| n.min(MAX_BAKE_DIM))
        .filter(|n| *n > 0)
        .unwrap_or(fallback)
}

fn build_spec(map: &HashMap<String, String>) -> Option<WidgetSpec> {
    let kind = map.get("kind")?.clone();
    if kind.is_empty() {
        return None;
    }
    let mut templates = HashMap::new();
    for (k, v) in map {
        if let Some(style) = k.strip_prefix("template_") {
            templates.insert(style.to_string(), v.clone());
        }
    }
    if templates.is_empty() {
        return None;
    }
    Some(WidgetSpec {
        label: map.get("label").cloned().unwrap_or_default(),
        default_w: get_u32(map, "default_w", 8),
        default_h: get_u32(map, "default_h", 1),
        styles: get_list(map, "styles"),
        templates,
        kind,
    })
}

/// Horizontal rule characters a 1-row template can stretch.
fn is_rule(ch: char) -> bool {
    matches!(ch, '─' | '━' | '═' | '-')
}

/// Legacy (v1/v2) bake at `w × h` with `label` in style `style`, returning
/// relative `(x, y, ch)` cells. Migration only; live rendering goes through
/// the registry.
pub(crate) fn legacy_bake(
    kind: &str,
    w: u32,
    h: u32,
    label: &str,
    style: &str,
    fg: PaintColor,
    bg: Option<PaintColor>,
) -> Option<Vec<((i32, i32), Cell)>> {
    let spec = spec(kind)?;
    let w = w.clamp(1, MAX_BAKE_DIM) as usize;
    let h = h.clamp(1, MAX_BAKE_DIM) as usize;
    let label = if label.is_empty() {
        spec.label.as_str()
    } else {
        label
    };
    let cells: Vec<(usize, usize, String)> = match kind {
        "panel" => bake_panel(spec, style, w, h, label),
        "scrollbar" => bake_scrollbar(spec, style, w, h),
        "divider" => bake_divider(spec, style, w, h),
        "progress" => bake_progress(style, w, h, label, None),
        _ => bake_generic(spec, style, w, h, label),
    };
    Some(
        cells
            .into_iter()
            .map(|(x, y, ch)| {
                (
                    (x as i32, y as i32),
                    Cell::new(ch, fg.clone(), bg.clone()),
                )
            })
            .collect(),
    )
}

/// Turn v1/v2 records into live instances: bake the old art, pick the layer
/// holding the best match, delete only cells that still equal that bake (hand
/// edits stay as paint), and read the widget's colours from the matched art.
pub(crate) fn migrate_legacy(
    layers: &mut [NamedLayer],
    active: usize,
    legacy: &[LegacyWidget],
    first_id: u32,
) -> Vec<WidgetInstance> {
    let mut out = Vec::new();
    for (next_id, old) in (first_id..).zip(legacy.iter()) {
        let bake = legacy_bake(
            &old.kind,
            old.rect.w,
            old.rect.h,
            &old.label,
            &old.style,
            PaintColor::theme("foreground"),
            None,
        );
        let mut best: Option<(usize, usize)> = None; // (score, layer)
        if let Some(cells) = &bake {
            for (idx, nl) in layers.iter().enumerate() {
                let score = cells
                    .iter()
                    .filter(|((dx, dy), c)| {
                        nl.layer
                            .get(old.rect.x + dx, old.rect.y + dy)
                            .is_some_and(|lc| lc.ch == c.ch)
                    })
                    .count();
                if score > 0 && best.is_none_or(|(bs, _)| score > bs) {
                    best = Some((score, idx));
                }
            }
        }
        let layer = best
            .map(|(_, idx)| idx)
            .unwrap_or_else(|| active.min(layers.len().saturating_sub(1)));
        let mut fg = PaintColor::theme("foreground");
        let mut bg = None;
        if let (Some(cells), Some(nl)) = (&bake, layers.get_mut(layer)) {
            let mut erase = Layer::new();
            let mut first: Option<(PaintColor, Option<PaintColor>)> = None;
            for ((dx, dy), baked) in cells {
                let (x, y) = (old.rect.x + dx, old.rect.y + dy);
                if let Some(live) = nl.layer.get(x, y) {
                    if live.ch == baked.ch {
                        erase.set(x, y, Cell::erased());
                        if first.is_none() {
                            first = Some((live.fg.clone(), live.bg.clone()));
                        }
                    }
                }
            }
            if let Some((f, b)) = first {
                fg = f;
                bg = b;
            }
            if !erase.is_empty() {
                nl.layer.apply(&erase);
            }
        }
        let props = legacy_props(&old.kind, &old.label, &old.style, &fg, bg.as_ref());
        out.push(WidgetInstance::new(
            next_id,
            &old.kind,
            layer,
            old.rect,
            props,
        ));
    }
    out
}

/// Map an old `{label, style}` (and the colours read from its art) onto the
/// current property set.
fn legacy_props(
    kind: &str,
    label: &str,
    style: &str,
    fg: &PaintColor,
    bg: Option<&PaintColor>,
) -> BTreeMap<String, PropValue> {
    let mut props = default_props(kind);
    let label = if label.is_empty() {
        spec(kind).map(|s| s.label.clone()).unwrap_or_default()
    } else {
        label.to_string()
    };
    props.insert("label".to_string(), PropValue::Text(label));
    if !style.is_empty() {
        props.insert("style".to_string(), PropValue::Text(style.to_string()));
    }
    match kind {
        "button" | "dropdown" | "tabs" => {
            props.insert(
                "focused".to_string(),
                PropValue::Bool(style == "focused"),
            );
        }
        "radio" => {
            let ascii = style.starts_with("ascii_");
            let on = style == "on" || style == "ascii_on";
            props.insert("ascii".to_string(), PropValue::Bool(ascii));
            props.insert("on".to_string(), PropValue::Bool(on));
        }
        "checkbox" => {
            props.insert(
                "checked".to_string(),
                PropValue::Bool(style == "checked"),
            );
        }
        "toggle" => {
            let ascii = style.starts_with("ascii_");
            let on = style == "on" || style == "ascii_on";
            props.insert("ascii".to_string(), PropValue::Bool(ascii));
            props.insert("on".to_string(), PropValue::Bool(on));
        }
        _ => {}
    }
    props.insert(
        "fg".to_string(),
        PropValue::Text(fg.name().to_string()),
    );
    if let Some(bg) = bg {
        props.insert("bg".to_string(), PropValue::Text(bg.name().to_string()));
    }
    props
}

/// Substitute `{label}` (caller-resolved default) into a template.
fn with_label(template: &str, label: &str) -> String {
    template.replace("{label}", label)
}

/// Fit one template line to display width `w`: extend the LAST
/// horizontal-rule run when the line is short, else pad with spaces;
/// truncate when long.
///
/// All measuring uses terminal display width (`unicode-width`), not
/// `chars().count()`, so CJK (width 2) lines wrap/pad correctly. Truncation
/// never splits a wide char — a char that would overflow is dropped whole.
/// A line whose ends are `[` / `]` keeps both caps: the interior gives way,
/// so a narrow control never loses its closing bracket.
/// Rule-run extension and space padding are width-1, so `need` extra cells
/// is exactly `need` chars.
fn fit_line(line: &str, w: usize) -> String {
    /// Display width of one char without allocating.
    fn char_width(ch: char) -> usize {
        let mut buf = [0u8; 4];
        width_of(ch.encode_utf8(&mut buf))
    }
    let dw = width_of(line);
    let chars: Vec<char> = line.chars().collect();
    if dw > w {
        let capped = w >= 2 && chars.first() == Some(&'[') && chars.last() == Some(&']');
        let (start, end) = if capped {
            (1, chars.len() - 1)
        } else {
            (0, chars.len())
        };
        let mut out = String::new();
        let mut acc = 0;
        if capped {
            out.push('[');
            acc = 2;
        }
        for ch in &chars[start..end] {
            let cw = char_width(*ch);
            if acc + cw > w {
                break;
            }
            out.push(*ch);
            acc += cw;
        }
        if capped {
            out.push(']');
        }
        return out;
    }
    if dw == w {
        return line.to_string();
    }
    // Find the last rule run and extend it.
    let mut run_start: Option<usize> = None;
    let mut run_end = 0;
    let mut i = 0;
    while i < chars.len() {
        if is_rule(chars[i]) {
            let s = i;
            while i < chars.len() && chars[i] == chars[s] {
                i += 1;
            }
            run_start = Some(s);
            run_end = i;
        } else {
            i += 1;
        }
    }
    if let Some(s) = run_start {
        let need = w - dw;
        let fill = chars[s];
        let mut out = Vec::with_capacity(w);
        out.extend_from_slice(&chars[..run_end]);
        out.extend(std::iter::repeat_n(fill, need));
        out.extend_from_slice(&chars[run_end..]);
        out.into_iter().collect()
    } else {
        let mut s = line.to_string();
        while width_of(&s) < w {
            s.push(' ');
        }
        s
    }
}

/// Emit one fitted row as `(x, y, ch)` cells, advancing `x` by display
/// width so wide (CJK) chars don't overlap their neighbour's guard cell.
fn push_row(out: &mut Vec<(usize, usize, String)>, line: &str, y: usize) {
    let mut x = 0;
    for ch in line.chars() {
        if ch != ' ' {
            out.push((x, y, ch.to_string()));
        }
        let mut buf = [0u8; 4];
        x += width_of(ch.encode_utf8(&mut buf));
    }
}

/// Generic bake: substitute the label, fit every line to `w`, repeat the
/// last line while short, truncate while tall. Line count is bounded by the
/// `bake` entry clamp (`h ≤ MAX_BAKE_DIM`).
fn bake_generic(
    spec: &WidgetSpec,
    style: &str,
    w: usize,
    h: usize,
    label: &str,
) -> Vec<(usize, usize, String)> {
    let rendered = with_label(spec.template(style), label);
    let mut lines: Vec<String> = rendered.lines().map(|l| fit_line(l, w)).collect();
    if lines.is_empty() {
        lines.push(" ".repeat(w));
    }
    while lines.len() < h {
        lines.push(lines.last().cloned().unwrap_or_else(|| " ".repeat(w)));
    }
    lines.truncate(h);
    let mut out = Vec::new();
    for (y, line) in lines.iter().enumerate() {
        push_row(&mut out, line, y);
    }
    out
}

/// Build the panel title row (`╭─ Title ──────[X]─╮`) as exactly `w` chars.
///
/// Degrades without ever dropping a corner or half a widget: the whole close
/// box goes first, then the label shrinks; below a label's width the row is
/// just `corner + rule fill + corner`. Every rule cell uses the style's
/// horizontal char, matching the catalog templates.
fn panel_title_row(tl: char, tr: char, horiz: char, w: usize, label: &str) -> Vec<char> {
    debug_assert!(w >= 2);
    if w < 6 {
        let mut row = vec![tl];
        row.extend(std::iter::repeat_n(horiz, w - 2));
        row.push(tr);
        return row;
    }
    let label_len = label.chars().count();
    // Full decoration: `tl horiz ' ' label ' ' fill [X][horiz] tr` = 8 + label.
    let with_close = w >= 8 + label_len;
    let mut row: Vec<char> = Vec::with_capacity(w);
    row.push(tl);
    row.push(horiz);
    row.push(' ');
    // 5 + label is the no-close floor, so the label keeps at least one cell.
    let budget = if with_close {
        w - 8
    } else {
        (w - 5).min(label_len)
    };
    row.extend(label.chars().take(budget));
    row.push(' ');
    if with_close {
        let fill = w - row.len() - 4; // `[X]` + corner, rule fill on top
        let post = usize::from(fill > 0);
        row.extend(std::iter::repeat_n(horiz, fill - post));
        row.extend(['[', 'X', ']']);
        row.extend(std::iter::repeat_n(horiz, post));
    } else {
        let fill = w - row.len() - 1;
        row.extend(std::iter::repeat_n(horiz, fill));
    }
    row.push(tr);
    debug_assert_eq!(row.len(), w);
    row
}

/// Panel: rebuilt border box (`╭─ {label} ──[X]─╮` / style set) with
/// repeating `│ │` body rows.
fn bake_panel(
    _spec: &WidgetSpec,
    style: &str,
    w: usize,
    h: usize,
    label: &str,
) -> Vec<(usize, usize, String)> {
    let (tl, tr, bl, br, horiz, vert): (char, char, char, char, char, char) =
        match style {
            "double" => ('╔', '╗', '╚', '╝', '═', '║'),
            "ascii" => ('+', '+', '+', '+', '-', '|'),
            "light" => ('┌', '┐', '└', '┘', '─', '│'),
            _ => ('╭', '╮', '╰', '╯', '─', '│'), // rounded + default
        };
    let mut out = Vec::new();
    if w == 1 {
        for y in 0..h {
            out.push((0, y, vert.to_string()));
        }
        return out;
    }
    // Title row via the shared helper (exactly w chars, corners intact).
    let top = panel_title_row(tl, tr, horiz, w, label);
    for (x, ch) in top.into_iter().enumerate() {
        out.push((x, 0, ch.to_string()));
    }
    for y in 1..h.saturating_sub(1) {
        out.push((0, y, vert.to_string()));
        if w > 1 {
            out.push((w - 1, y, vert.to_string()));
        }
    }
    if h > 1 {
        out.push((0, h - 1, bl.to_string()));
        for x in 1..w.saturating_sub(1) {
            out.push((x, h - 1, horiz.to_string()));
        }
        if w > 1 {
            out.push((w - 1, h - 1, br.to_string()));
        }
    }
    // Drop spaces (corners/edges are never spaces here anyway).
    out.into_iter()
        .filter(|(_, _, ch)| ch != " ")
        .collect()
}

/// Scrollbar: vertical column (`▲ █ ░… ▼`) fitted to `h`, or horizontal
/// row (`◄ █ ░… ►`) fitted to `w` when the style or geometry is wide.
fn bake_scrollbar(
    spec: &WidgetSpec,
    style: &str,
    w: usize,
    h: usize,
) -> Vec<(usize, usize, String)> {
    let horizontal = style.contains("horizontal") || (w > h && w > 1);
    if horizontal {
        let (l, thumb, track, r): (char, char, char, char) = if style.contains("ascii") {
            ('<', '#', '-', '>')
        } else {
            ('◄', '█', '░', '►')
        };
        // Reserve both end caps whenever they fit (`w >= 2`) so tiny widths
        // don't drop the right arrowhead; the thumb takes the first interior
        // cell and the track fills the rest. Normal widths are unchanged.
        let mut row: Vec<char> = Vec::with_capacity(w);
        if w == 1 {
            row.push(l);
        } else if w > 1 {
            row.push(l);
            for i in 0..w - 2 {
                row.push(if i == 0 { thumb } else { track });
            }
            row.push(r);
        }
        row.truncate(w);
        row.into_iter()
            .enumerate()
            .map(|(x, ch)| (x, 0, ch.to_string()))
            .collect()
    } else {
        let tpl = with_label(spec.template(style), "");
        let mut glyphs: Vec<char> = tpl.lines().flat_map(|l| l.chars()).collect();
        if glyphs.is_empty() {
            glyphs = vec!['▲', '█', '░', '▼'];
        }
        // Never index: empty glyphs fall back to the default arrowheads.
        let top = glyphs.first().copied().unwrap_or('▲');
        let bottom = glyphs.last().copied().unwrap_or('▼');
        let mid: Vec<char> = if glyphs.len() > 2 {
            glyphs[1..glyphs.len() - 1].to_vec()
        } else {
            vec!['█', '░']
        };
        let mut col = vec![top];
        let mut mi = 0;
        while col.len() + 1 < h {
            col.push(mid[mi % mid.len()]);
            mi += 1;
        }
        if h > 1 {
            col.push(bottom);
        }
        col.truncate(h);
        // Honor w: center the 1-wide track in wider bakes.
        let x = if w > 1 { w / 2 } else { 0 };
        col.into_iter()
            .enumerate()
            .map(|(y, ch)| (x, y, ch.to_string()))
            .collect()
    }
}

/// Divider: the template's first rule char repeated across `w` (× `h`).
fn bake_divider(
    spec: &WidgetSpec,
    style: &str,
    w: usize,
    h: usize,
) -> Vec<(usize, usize, String)> {
    let tpl = with_label(spec.template(style), "");
    let rule = tpl.chars().find(|c| is_rule(*c)).unwrap_or('─');
    let mut out = Vec::new();
    for y in 0..h {
        for x in 0..w {
            out.push((x, y, rule.to_string()));
        }
    }
    out
}

/// Progress: `{bar}` recomputed from `pct` (or the label's trailing `%`,
/// default 50%) across the bracket interior; label appended after `]`.
fn bake_progress(
    _style: &str,
    w: usize,
    h: usize,
    label: &str,
    pct: Option<f64>,
) -> Vec<(usize, usize, String)> {
    let pct = pct.unwrap_or_else(|| {
        label
            .trim_end_matches('%')
            .split_whitespace()
            .last()
            .and_then(|s| s.parse::<f64>().ok())
            .map(|n| (n / 100.0).clamp(0.0, 1.0))
            .unwrap_or(0.5)
    });
    let label_part = format!(" {label}");
    // Brackets + space + label must fit; bar takes the rest (min 1).
    let fixed = 2 + label_part.chars().count();
    let bar_w = w.saturating_sub(fixed).max(1);
    let fill = ((pct * bar_w as f64).round() as usize).min(bar_w);
    let mut row = String::from("[");
    for _ in 0..fill {
        row.push('█');
    }
    for _ in fill..bar_w {
        row.push('░');
    }
    row.push(']');
    row.push_str(&label_part);
    let row = fit_line(&row, w);
    let mut out = Vec::new();
    push_row(&mut out, &row, 0);
    // Taller than one row: repeat the bar row (progress is 1-D).
    for y in 1..h {
        push_row(&mut out, &row, y);
    }
    out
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

    #[test]
    fn catalog_parses_all_kinds() {
        let cat = catalog();
        assert!(cat.len() >= 12, "kinds: {}", cat.len());
        for kind in [
            "button", "input", "dropdown", "radio", "checkbox", "toggle",
            "close", "scrollbar", "progress", "divider", "panel", "tabs",
        ] {
            assert!(spec(kind).is_some(), "missing {kind}");
            assert!(kind_for(kind).is_some(), "no renderer for {kind}");
        }
    }

    #[test]
    fn render_button_exact_and_scaled() {
        let cells = cells_for("button", 8, 1, &props("button", "OK", "light"));
        let row: String = {
            let mut s = vec![' '; 8];
            for ((x, _), c) in &cells {
                s[*x as usize] = c.ch.chars().next().unwrap();
            }
            s.into_iter().collect()
        };
        assert_eq!(row, "[ OK ]  ");
        // Wider keeps the label and grows (rule or padding).
        let cells = cells_for("button", 12, 1, &props("button", "OK", "light"));
        assert!(cells.iter().all(|((x, _), _)| *x < 12));
        assert!(cells.iter().any(|(_, c)| c.ch == "O"));
        // Unknown kind → no art.
        assert!(cells_for("nope", 8, 1, &BTreeMap::new()).is_empty());
    }

    #[test]
    fn render_progress_fill_math() {
        let cells = cells_for("progress", 14, 1, &props("progress", "60%", "light"));
        let mut row = vec![' '; 14];
        for ((x, _), c) in &cells {
            row[*x as usize] = c.ch.chars().next().unwrap();
        }
        let row: String = row.into_iter().collect();
        // Interior is 14 - ("[]" + " 60%") = 8 wide; 60% of 8 ≈ 5.
        assert_eq!(&row[..1], "[");
        let fill = row.chars().filter(|c| *c == '█').count();
        let track = row.chars().filter(|c| *c == '░').count();
        assert_eq!(fill + track, 8);
        assert!((fill as i32 - 5).abs() <= 1, "fill={fill} row={row}");
        assert!(row.ends_with("60%"));
    }

    #[test]
    fn render_panel_reflow() {
        let cells = cells_for("panel", 24, 5, &props("panel", "Title", "rounded"));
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
        // Narrow panel still has four corners.
        let cells = cells_for("panel", 10, 3, &props("panel", "T", "ascii"));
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
    fn parse_catalog_escaped_quote_never_panics() {
        let src = "[[widget]]\nkind = \"x\"\nlabel = \"L\"\ndefault_w = \"8\"\ndefault_h = \"1\"\nstyles = [\"a\\\"b\", \"c\"]\ntemplate_light = \"\"\"hi\"\"\"\n";
        let specs = parse_catalog(src);
        assert_eq!(specs.len(), 1);
        assert_eq!(specs[0].kind, "x");
        assert!(
            !specs[0].styles.iter().any(|s| s == "a\"b"),
            "escaped quotes split naively: {:?}",
            specs[0].styles
        );
        for frag in [
            "[[widget]]\nstyles = [\"unterminated\n",
            "[[widget]]\nkey = \"\"\"never closed\nline2\n",
            "[[widget]]\ntemplate_a = \"\"\"x\"\"\"extra\"\"\"\nkind=\"k\"\n",
            "not a widget at all \"\"\" [\n",
            "",
            "[[widget]]\n[[widget]]\nkind=\"k\"\n",
            "[[widget]]\nstyles = []\nkind = \"k\"\ntemplate_s = \"t\"\n",
        ] {
            let _ = parse_catalog(frag);
        }
    }

    #[test]
    fn fit_line_uses_display_width() {
        assert_eq!(fit_line("漢", 4), "漢  ");
        assert_eq!(width_of(&fit_line("漢", 4)), 4);
        assert_eq!(fit_line("漢漢漢", 4), "漢漢");
        assert_eq!(fit_line("a漢b", 3), "a漢");
        assert_eq!(fit_line("[ OK ]", 8), "[ OK ]  ");
        assert_eq!(fit_line("─", 3), "───");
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
            let cells = cells_for("scrollbar", w, 1, &props("scrollbar", "", style));
            let mut s = vec![' '; w as usize];
            for ((x, _), c) in &cells {
                s[*x as usize] = c.ch.chars().next().unwrap();
            }
            s.into_iter().collect()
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
            let cells = cells_for("scrollbar", 1, h, &props("scrollbar", "", style));
            let mut s = vec![' '; h as usize];
            for ((_, y), c) in &cells {
                s[*y as usize] = c.ch.chars().next().unwrap();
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
            ("panel", 2, 2),
            ("button", 4, 1),
            ("input", 3, 1),
            ("dropdown", 4, 1),
            ("tabs", 3, 1),
            ("progress", 3, 1),
            ("divider", 2, 1),
            ("scrollbar", 1, 1),
            ("close", 3, 1),
            ("radio", 3, 1),
            ("checkbox", 3, 1),
            ("toggle", 2, 1),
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
        let panel: Vec<char> = cells_for("panel", 2, 2, &props("panel", "", "rounded"))
            .into_iter()
            .map(|(_, c)| c.ch.chars().next().unwrap())
            .collect();
        for corner in ['╭', '╮', '╰', '╯'] {
            assert!(panel.contains(&corner), "panel lacks {corner}: {panel:?}");
        }
        for kind in ["button", "input", "dropdown", "tabs", "progress"] {
            let g = glyphs(kind);
            assert!(g.contains(&'['), "{kind} lost [");
            assert!(g.contains(&']'), "{kind} lost ]");
        }
        assert!(glyphs("close").contains(&'[') && glyphs("close").contains(&']'));
        assert!(glyphs("progress").contains(&'█'));
        let radio = glyphs("radio");
        assert!(radio.contains(&'(') && radio.contains(&')'));
        let check = glyphs("checkbox");
        assert!(check.contains(&'[') && check.contains(&']'));
        assert!(glyphs("divider").iter().all(|c| *c == '─'));
    }

    #[test]
    fn get_u32_clamps_hostile_values() {
        let mut map = HashMap::new();
        map.insert("default_w".to_string(), "999999999".to_string());
        assert_eq!(get_u32(&map, "default_w", 8), MAX_BAKE_DIM);
        map.insert("zero".to_string(), "0".to_string());
        assert_eq!(get_u32(&map, "zero", 8), 8, "zero falls back");
        assert_eq!(get_u32(&map, "missing", 8), 8);
        map.insert("bad".to_string(), "abc".to_string());
        assert_eq!(get_u32(&map, "bad", 8), 8);
    }

    #[test]
    fn render_clamps_huge_dims() {
        let cells = cells_for("divider", u32::MAX, u32::MAX, &default_props("divider"));
        assert_eq!(cells.len(), 256 * 256);
        let cells = cells_for("panel", 10000, 10000, &default_props("panel"));
        assert!(cells.len() <= 256 * 256);
        assert!(
            cells
                .iter()
                .all(|((x, y), _)| (0..256).contains(x) && (0..256).contains(y))
        );
        let cells = cells_for("button", 0, 0, &default_props("button"));
        assert!(!cells.is_empty(), "zero dims clamp to 1, not empty");
    }

    #[test]
    fn panel_title_row_property() {
        let styles: &[(&str, char, char, char)] = &[
            ("double", '╔', '╗', '═'),
            ("ascii", '+', '+', '-'),
            ("light", '┌', '┐', '─'),
            ("rounded", '╭', '╮', '─'),
        ];
        for (style, tl, tr, horiz) in styles {
            for w in 2..40usize {
                for label in ["", "T", "Title", "a very long label that overflows"] {
                    let row = panel_title_row(*tl, *tr, *horiz, w, label);
                    assert_eq!(row.len(), w, "width {style} w={w} {label:?}");
                    assert_eq!(row[0], *tl, "TL {style} w={w} {label:?}");
                    assert_eq!(row[w - 1], *tr, "TR {style} w={w} {label:?}");
                }
            }
        }
        for w in [2u32, 3, 4, 10, 39] {
            let cells = cells_for("panel", w, 3, &props("panel", "Title", "rounded"));
            assert!(
                cells.iter().all(|((x, _), _)| (*x as u32) < w),
                "w={w}"
            );
            let corners = cells
                .iter()
                .filter(|(_, c)| matches!(c.ch.as_str(), "╭" | "╮" | "╰" | "╯"))
                .count();
            assert_eq!(corners, 4, "4 corners w={w}");
        }
    }

    #[test]
    fn render_label_and_colors() {
        let mut p = props("checkbox", "no", "unchecked");
        p.insert("fg".to_string(), PropValue::Text("red".to_string()));
        let cells = cells_for("checkbox", 9, 1, &p);
        let text: String = {
            let mut s = vec![' '; 9];
            for ((x, _), c) in &cells {
                s[*x as usize] = c.ch.chars().next().unwrap();
            }
            s.into_iter().collect()
        };
        assert_eq!(text, "[ ] no   ");
        let fg = PaintColor::theme("red");
        assert!(cells.iter().all(|(_, c)| c.fg == fg && c.bg.is_none()));
        // State props pick the template; style words no longer do.
        let mut checked = props("checkbox", "no", "unchecked");
        checked.insert("checked".to_string(), PropValue::Bool(true));
        let text: String = cells_for("checkbox", 9, 1, &checked)
            .into_iter()
            .fold(vec![' '; 9], |mut s, ((x, _), c)| {
                s[x as usize] = c.ch.chars().next().unwrap();
                s
            })
            .into_iter()
            .collect();
        assert_eq!(text, "[x] no   ");
        let mut radio = props("radio", "on", "");
        radio.insert("on".to_string(), PropValue::Bool(true));
        let radio: String = cells_for("radio", 9, 1, &radio)
            .into_iter()
            .fold(vec![' '; 9], |mut s, ((x, _), c)| {
                s[x as usize] = c.ch.chars().next().unwrap();
                s
            })
            .into_iter()
            .collect();
        assert!(radio.starts_with("(◉)"), "{radio}");
        let mut button = props("button", "OK", "light");
        button.insert("focused".to_string(), PropValue::Bool(true));
        let button: String = cells_for("button", 9, 1, &button)
            .into_iter()
            .fold(vec![' '; 9], |mut s, ((x, _), c)| {
                s[x as usize] = c.ch.chars().next().unwrap();
                s
            })
            .into_iter()
            .collect();
        assert_eq!(button, "[>OK<]   ");
    }
}
