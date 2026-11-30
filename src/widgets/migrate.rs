//! Legacy v1/v2 widget migration.
//!
//! Those files stored widget art as layer cells. Migration bakes the historic
//! shape again, picks the layer whose cells match it best, deletes only cells
//! that still match (hand edits stay as paint) and turns the record into a
//! live instance of the current kind.

use std::collections::HashMap;

use crate::model::{Cell, Layer, LegacyWidget, NamedLayer, PaintColor, PropValue, WidgetInstance};

use super::cellbuf::fit_line;
use super::schema;
use super::{canonicalize, MAX_BAKE_DIM};

/// One legacy catalog entry: identity + defaults + style templates.
#[derive(Clone, Debug)]
pub struct WidgetSpec {
    pub kind: String,
    pub label: String,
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
        self.templates
            .values()
            .next()
            .map(String::as_str)
            .unwrap_or("")
    }
}

/// Parsed legacy catalog, sorted by kind.
pub fn catalog() -> &'static Vec<WidgetSpec> {
    static CACHE: std::sync::OnceLock<Vec<WidgetSpec>> = std::sync::OnceLock::new();
    CACHE.get_or_init(|| {
        let mut specs = parse_catalog(include_str!("../../assets/widgets.toml"));
        specs.sort_by(|a, b| a.kind.cmp(&b.kind));
        specs
    })
}

/// Look up one legacy kind's catalog entry by name.
pub fn spec(kind: &str) -> Option<&'static WidgetSpec> {
    catalog().iter().find(|s| s.kind == kind)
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
            let items: Vec<String> = val
                .split('"')
                .skip(1)
                .step_by(2)
                .map(|s| s.to_string())
                .collect();
            cur.insert(key + "\u{0}list", items.join("\u{0}"));
            continue;
        }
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

#[cfg(test)]
fn get_u32(map: &HashMap<String, String>, key: &str, fallback: u32) -> u32 {
    map.get(key)
        .and_then(|s| s.parse::<u32>().ok())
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
/// relative `(x, y, ch)` cells.
pub(super) fn legacy_bake(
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
            .map(|(x, y, ch)| ((x as i32, y as i32), Cell::new(ch, fg.clone(), bg.clone())))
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
        let (kind, props) = legacy_props(&old.kind, &old.label, &old.style, &fg, bg.as_ref());
        out.push(WidgetInstance::new(next_id, kind, layer, old.rect, props));
    }
    out
}

/// Map an old `{label, style}` (and the colours read from its art) onto the
/// current kind and property set.
fn legacy_props(
    kind: &str,
    label: &str,
    style: &str,
    fg: &PaintColor,
    bg: Option<&PaintColor>,
) -> (String, std::collections::BTreeMap<String, PropValue>) {
    let label = if label.is_empty() {
        spec(kind).map(|s| s.label.clone()).unwrap_or_default()
    } else {
        label.to_string()
    };
    let mut props = match kind {
        "panel" => {
            let mut p = schema::default_props("window");
            p.insert("label".to_string(), PropValue::Text(label));
            if !style.is_empty() {
                p.insert("border".to_string(), PropValue::Text(style.to_string()));
            }
            p
        }
        "close" => {
            let mut p = schema::default_props("button");
            p.insert("label".to_string(), PropValue::Text("X".to_string()));
            p.insert("style".to_string(), PropValue::Text("compact".to_string()));
            p
        }
        "input" => {
            let mut p = schema::default_props("input");
            if style == "typing" {
                p.insert("value".to_string(), PropValue::Text(label));
            }
            // Old files baked the bracket shape; keep it byte-identical.
            p.insert("style".to_string(), PropValue::Text("bracket".to_string()));
            p
        }
        "dropdown" => {
            let mut p = schema::default_props("dropdown");
            p.insert("value".to_string(), PropValue::Text(label));
            p
        }
        "radio" => {
            let mut p = schema::default_props("radio");
            let ascii = style.starts_with("ascii_");
            p.insert("label".to_string(), PropValue::Text(label));
            p.insert(
                "selected".to_string(),
                PropValue::Bool(style == "on" || style == "ascii_on"),
            );
            p.insert(
                "style".to_string(),
                PropValue::Text(if ascii { "ascii" } else { "unicode" }.to_string()),
            );
            p
        }
        "checkbox" => {
            let mut p = schema::default_props("checkbox");
            p.insert("label".to_string(), PropValue::Text(label));
            p.insert("checked".to_string(), PropValue::Bool(style == "checked"));
            p
        }
        "toggle" => {
            let mut p = schema::default_props("toggle");
            let ascii = style.starts_with("ascii_");
            p.insert(
                "on".to_string(),
                PropValue::Bool(style == "on" || style == "ascii_on"),
            );
            p.insert(
                "style".to_string(),
                PropValue::Text(if ascii { "ascii" } else { "unicode" }.to_string()),
            );
            p
        }
        "tabs" => {
            let mut p = schema::default_props("tabs");
            p.insert(
                "items".to_string(),
                PropValue::List(vec![
                    PropValue::Text(label),
                    PropValue::Text("Tab2".to_string()),
                ]),
            );
            // Old files baked the bracket shape; keep it byte-identical.
            p.insert("style".to_string(), PropValue::Text("bracket".to_string()));
            p
        }
        "progress" => {
            let mut p = schema::default_props("progress");
            let pct = label
                .trim_end_matches('%')
                .trim()
                .parse::<i64>()
                .ok()
                .map(|n| n.clamp(0, 100));
            if let Some(n) = pct {
                p.insert("value".to_string(), PropValue::Int(n));
            }
            p.insert("text".to_string(), PropValue::Text(label));
            p
        }
        "divider" => {
            let mut p = schema::default_props("divider");
            if !style.is_empty() {
                p.insert("style".to_string(), PropValue::Text(style.to_string()));
            }
            p
        }
        "scrollbar" => {
            let mut p = schema::default_props("scrollbar");
            if style.contains("horizontal") {
                p.insert(
                    "axis".to_string(),
                    PropValue::Text("horizontal".to_string()),
                );
            }
            p.insert(
                "style".to_string(),
                PropValue::Text(
                    if style.contains("ascii") {
                        "ascii"
                    } else {
                        "unicode"
                    }
                    .to_string(),
                ),
            );
            p
        }
        _ => {
            let mut p = schema::default_props(kind);
            p.insert("label".to_string(), PropValue::Text(label));
            if !style.is_empty() {
                p.insert("style".to_string(), PropValue::Text(style.to_string()));
            }
            if style == "focused" {
                p.insert("focused".to_string(), PropValue::Bool(true));
            }
            p
        }
    };
    props.insert("fg".to_string(), PropValue::Text(fg.name().to_string()));
    if let Some(bg) = bg {
        props.insert("bg".to_string(), PropValue::Text(bg.name().to_string()));
    }
    let kind = canonicalize(kind, &mut props);
    schema::normalize_props(&kind, &mut props);
    (kind, props)
}

/// Substitute `{label}` (caller-resolved default) into a template.
fn with_label(template: &str, label: &str) -> String {
    template.replace("{label}", label)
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
        x += crate::model::width_of(ch.encode_utf8(&mut buf));
    }
}

/// Generic bake: substitute the label, fit every line to `w`, repeat the
/// last line while short, truncate while tall.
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

/// Build the historic panel title row (`╭─ Title ──────[X]─╮`) as exactly
/// `w` chars.
fn panel_title_row(tl: char, tr: char, horiz: char, w: usize, label: &str) -> Vec<char> {
    debug_assert!(w >= 2);
    if w < 6 {
        let mut row = vec![tl];
        row.extend(std::iter::repeat_n(horiz, w - 2));
        row.push(tr);
        return row;
    }
    let label_len = label.chars().count();
    let with_close = w >= 8 + label_len;
    let mut row: Vec<char> = Vec::with_capacity(w);
    row.push(tl);
    row.push(horiz);
    row.push(' ');
    let budget = if with_close {
        w - 8
    } else {
        (w - 5).min(label_len)
    };
    row.extend(label.chars().take(budget));
    row.push(' ');
    if with_close {
        let fill = w - row.len() - 4;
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

/// Historic panel bake (`╭─ {label} ──[X]─╮` / style set) with repeating
/// `│ │` body rows.
fn bake_panel(
    _spec: &WidgetSpec,
    style: &str,
    w: usize,
    h: usize,
    label: &str,
) -> Vec<(usize, usize, String)> {
    let (tl, tr, bl, br, horiz, vert): (char, char, char, char, char, char) = match style {
        "double" => ('╔', '╗', '╚', '╝', '═', '║'),
        "ascii" => ('+', '+', '+', '+', '-', '|'),
        "light" => ('┌', '┐', '└', '┘', '─', '│'),
        _ => ('╭', '╮', '╰', '╯', '─', '│'),
    };
    let mut out = Vec::new();
    if w == 1 {
        for y in 0..h {
            out.push((0, y, vert.to_string()));
        }
        return out;
    }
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
    out.into_iter().filter(|(_, _, ch)| ch != " ").collect()
}

/// Historic scrollbar bake: vertical column (`▲ █ ░… ▼`) fitted to `h`, or
/// horizontal row (`◄ █ ░… ►`) fitted to `w`.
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
        let x = if w > 1 { w / 2 } else { 0 };
        col.into_iter()
            .enumerate()
            .map(|(y, ch)| (x, y, ch.to_string()))
            .collect()
    }
}

/// Historic divider bake: the template's first rule char repeated across
/// `w` (× `h`).
fn bake_divider(spec: &WidgetSpec, style: &str, w: usize, h: usize) -> Vec<(usize, usize, String)> {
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

/// Historic progress bake: `{bar}` recomputed from the label's trailing `%`
/// (default 50%) across the bracket interior; label appended after `]`.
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
    for y in 1..h {
        push_row(&mut out, &row, y);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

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
}
