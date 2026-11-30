//! Widget stamps (Phase 3): parametric ASCII UI kit baked to cells.
//!
//! The catalog lives in `assets/widgets.toml` (`[[widget]]` tables with
//! `kind`, `label`, `default_w/h`, `styles`, and `template_<style>`
//! renderings; `{label}` and `{bar}` placeholders; `"""` triple-quoted
//! multi-line templates). This module parses that file with a tiny
//! purpose-built reader (no new dependencies) and bakes widgets to cell
//! patches at any size:
//!
//! - 1-row widgets stretch by extending the last horizontal-rule run
//!   (`─ ━ ═ -`) or padding/truncating; the label recenters where the
//!   template centers it (kept simple: left-anchored, padded).
//! - `panel` rebuilds its border box at the target size (rounded / light /
//!   double / ascii corner sets) with title + `[X]`.
//! - `scrollbar` scales its track (`█`/`░`, `#`/`-`) to the target
//!   height (vertical) or width (horizontal).
//! - `divider` repeats its rule char across the width (× height rows).
//! - `progress` recomputes `{bar}` fill from the label's trailing `%`
//!   (default 50%) across the bracket width.
//! - Anything else falls back to pad/truncate per line (last line repeats
//!   when `h` exceeds the template).
//!
//! Bake output is relative `(x, y)` cells with the caller's colors; the
//! caller (TUI stamp/move/resize) offsets them into the document and owns
//! undo. Unknown kinds bake to nothing (`None`).

use std::collections::HashMap;
use std::sync::OnceLock;

use crate::model::{Cell, PaintColor, width_of};

/// Maximum bake dimension (cells). `bake` clamps `w`/`h` here so a hostile
/// or runaway resize (or a malicious `default_w/h` in the catalog) can never
/// allocate a `256×256`-plus cell vec; every per-kind loop below is bounded
/// by this clamp at the single `bake` entry point.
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

/// Look up one kind by name.
pub fn spec(kind: &str) -> Option<&'static WidgetSpec> {
    catalog().iter().find(|s| s.kind == kind)
}

/// Smallest sensible `(w, h)` for a widget kind (cells).
///
/// Prevents a stamp/resize from collapsing a widget to a meaningless 1×1:
/// `panel` needs 2×2 for its four corners, bracket widgets need room for
/// their `[`/`]` caps, and single-row controls stay 1 tall. Accepts both the
/// catalog kinds (`radio`, `checkbox`) and the palette variant names
/// (`radio-on`, `checkbox-off`, `button-focused`). Unknown kinds → `(1, 1)`.
pub fn min_size(kind: &str) -> (u32, u32) {
    match kind {
        "panel" => (2, 2),
        "button" | "button-focused" => (4, 1),
        "input" => (3, 1),
        "dropdown" => (4, 1),
        "tabs" => (3, 1),
        "progress" => (3, 1),
        "divider" => (2, 1),
        "scrollbar" => (1, 1),
        "close" => (3, 1),
        "radio" | "radio-on" | "radio-off" => (3, 1),
        "checkbox" | "checkbox-on" | "checkbox-off" => (3, 1),
        "toggle" => (2, 1),
        _ => (1, 1),
    }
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

/// Bake `kind` at `w × h` with `label` (falls back to the spec default
/// when empty and the template needs one) in style `style`. Returns
/// relative `(x, y, ch)` cells, or `None` for unknown kinds. Colors come
/// from the caller (`fg`, `bg`).
///
/// `w`/`h` are clamped to `1..=MAX_BAKE_DIM` (256), so `bake_divider`'s
/// `w×h` fill and `bake_generic`'s line-repeat loop are always bounded
/// (≤ 64K cells) no matter what the caller passes.
pub fn bake(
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
        "progress" => bake_progress(spec, style, w, h, label),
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

/// Build the panel title row (`╭─ Title ──────[X]─╮`) as exactly `w` chars:
/// leading corner + rule, label, rule fill, `[X]` close box, trailing corner.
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
        // Honor w: center the 1-wide track in wider bakes (was: always x=0,
        // ignoring w entirely).
        let x = if w > 1 { w / 2 } else { 0 };
        col.into_iter()
            .enumerate()
            .map(|(y, ch)| (x, y, ch.to_string()))
            .collect()
    }
}

/// Divider: the template's first rule char repeated across `w` (× `h`).
/// Loop is bounded by the `bake` entry clamp (`w,h ≤ MAX_BAKE_DIM`).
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

/// Progress: `{bar}` recomputed from the label's trailing `%` (default
/// 50%) across the bracket interior; label appended after `]`.
fn bake_progress(
    _spec: &WidgetSpec,
    _style: &str,
    w: usize,
    h: usize,
    label: &str,
) -> Vec<(usize, usize, String)> {
    let pct: f64 = label
        .trim_end_matches('%')
        .split_whitespace()
        .last()
        .and_then(|s| s.parse::<f64>().ok())
        .map(|n| (n / 100.0).clamp(0.0, 1.0))
        .unwrap_or(0.5);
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

    #[test]
    fn catalog_parses_all_kinds() {
        let cat = catalog();
        assert!(cat.len() >= 12, "kinds: {}", cat.len());
        for kind in [
            "button", "input", "dropdown", "radio", "checkbox", "toggle",
            "close", "scrollbar", "progress", "divider", "panel", "tabs",
        ] {
            assert!(spec(kind).is_some(), "missing {kind}");
        }
    }

    #[test]
    fn bake_button_exact_and_scaled() {
        let fg = PaintColor::theme("foreground");
        // Default 8×1 renders `[ OK ]` verbatim.
        let cells = bake("button", 8, 1, "OK", "light", fg.clone(), None).unwrap();
        let row: String = {
            let mut s = vec![' '; 8];
            for ((x, _), c) in &cells {
                s[*x as usize] = c.ch.chars().next().unwrap();
            }
            s.into_iter().collect()
        };
        assert_eq!(row, "[ OK ]  ");
        // Wider keeps the label and grows (rule or padding).
        let cells = bake("button", 12, 1, "OK", "light", fg.clone(), None).unwrap();
        assert!(cells.iter().all(|((x, _), _)| *x < 12));
        assert!(cells.iter().any(|(_, c)| c.ch == "O"));
        // Unknown kind → None.
        assert!(bake("nope", 8, 1, "", "light", fg, None).is_none());
    }

    #[test]
    fn bake_progress_fill_math() {
        let fg = PaintColor::theme("foreground");
        let cells = bake("progress", 14, 1, "60%", "light", fg, None).unwrap();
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
    fn bake_panel_reflow() {
        let fg = PaintColor::theme("foreground");
        let cells = bake("panel", 24, 5, "Title", "rounded", fg.clone(), None).unwrap();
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
        let cells = bake("panel", 10, 3, "T", "ascii", fg, None).unwrap();
        let corners = cells
            .iter()
            .filter(|(_, c)| c.ch == "+")
            .count();
        assert_eq!(corners, 4);
    }

    #[test]
    fn bake_scrollbar_and_divider_scale() {
        let fg = PaintColor::theme("foreground");
        let cells = bake("scrollbar", 1, 8, "", "vertical", fg.clone(), None).unwrap();
        assert_eq!(cells.len(), 8);
        assert_eq!(cells[0].1.ch, "▲");
        assert_eq!(cells[7].1.ch, "▼");
        let cells = bake("divider", 20, 1, "", "light", fg, None).unwrap();
        assert_eq!(cells.len(), 20);
        assert!(cells.iter().all(|(_, c)| c.ch == "─"));
    }

    #[test]
    fn parse_catalog_escaped_quote_never_panics() {
        // The subset list reader is a naive split('"'): a backslash-escaped
        // quote inside an item degrades to extra items instead of failing.
        let src = "[[widget]]\nkind = \"x\"\nlabel = \"L\"\ndefault_w = \"8\"\ndefault_h = \"1\"\nstyles = [\"a\\\"b\", \"c\"]\ntemplate_light = \"\"\"hi\"\"\"\n";
        let specs = parse_catalog(src);
        assert_eq!(specs.len(), 1);
        assert_eq!(specs[0].kind, "x");
        assert!(
            !specs[0].styles.iter().any(|s| s == "a\"b"),
            "escaped quotes split naively: {:?}",
            specs[0].styles
        );
        // Fuzz: hostile fragments must never panic, with or without widgets.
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
        // 漢 is width 2: padding and truncation measure cells, not chars.
        assert_eq!(fit_line("漢", 4), "漢  ");
        assert_eq!(width_of(&fit_line("漢", 4)), 4);
        assert_eq!(fit_line("漢漢漢", 4), "漢漢");
        // Truncation never splits a wide char: a漢b is 1+2+1 wide; width 3
        // keeps a漢 and drops b whole.
        assert_eq!(fit_line("a漢b", 3), "a漢");
        // Rule extension still counts display width.
        assert_eq!(fit_line("[ OK ]", 8), "[ OK ]  ");
        assert_eq!(fit_line("─", 3), "───");
    }

    #[test]
    fn bake_scrollbar_vertical_honors_w() {
        let fg = PaintColor::theme("foreground");
        // Narrow: single column at x=0.
        let cells = bake("scrollbar", 1, 8, "", "vertical", fg.clone(), None).unwrap();
        assert_eq!(cells.len(), 8);
        assert!(cells.iter().all(|((x, _), _)| *x == 0));
        assert_eq!(cells[0].1.ch, "▲");
        assert_eq!(cells[7].1.ch, "▼");
        // Wide: track centered at w/2 with every row present.
        let cells = bake("scrollbar", 3, 8, "", "vertical", fg.clone(), None).unwrap();
        assert_eq!(cells.len(), 8);
        assert!(
            cells.iter().all(|((x, _), _)| *x == 1),
            "centered: {:?}",
            cells.iter().map(|((x, _), _)| x).collect::<Vec<_>>()
        );
        for y in 0..8 {
            assert!(cells.iter().any(|((_, cy), _)| *cy == y), "row {y}");
        }
        assert_eq!(cells[0].1.ch, "▲");
        assert_eq!(cells[7].1.ch, "▼");
        // Even width centers at w/2 as well.
        let cells = bake("scrollbar", 4, 6, "", "vertical", fg, None).unwrap();
        assert_eq!(cells.len(), 6);
        assert!(cells.iter().all(|((x, _), _)| *x == 2));
    }

    #[test]
    fn bake_scrollbar_horizontal_tiny() {
        let fg = PaintColor::theme("foreground");
        let row = |w: u32, style: &str| -> String {
            let cells = bake("scrollbar", w, 1, "", style, fg.clone(), None).unwrap();
            let mut s = vec![' '; w as usize];
            for ((x, _), c) in &cells {
                s[*x as usize] = c.ch.chars().next().unwrap();
            }
            s.into_iter().collect()
        };
        // w=1: single left cap.
        assert_eq!(row(1, "horizontal"), "◄");
        // w=2: both caps survive (regression: right cap was dropped).
        assert_eq!(row(2, "horizontal"), "◄►");
        // w=3: both caps plus the thumb.
        assert_eq!(row(3, "horizontal"), "◄█►");
        // Normal width unchanged: caps + thumb + track.
        assert_eq!(row(5, "horizontal"), "◄█░░►");
        // ASCII variant.
        assert_eq!(row(2, "ascii_horizontal"), "<>");
        assert_eq!(row(4, "ascii_horizontal"), "<#->");
    }

    #[test]
    fn bake_scrollbar_vertical_tiny() {
        let fg = PaintColor::theme("foreground");
        let col = |h: u32, style: &str| -> String {
            let cells = bake("scrollbar", 1, h, "", style, fg.clone(), None).unwrap();
            let mut s = vec![' '; h as usize];
            for ((_, y), c) in &cells {
                s[*y as usize] = c.ch.chars().next().unwrap();
            }
            s.into_iter().collect()
        };
        // h=1: top cap only (no room for the bottom cap).
        assert_eq!(col(1, "vertical"), "▲");
        // h=2: both caps.
        assert_eq!(col(2, "vertical"), "▲▼");
        // h=3: top cap + thumb + bottom cap.
        assert_eq!(col(3, "vertical"), "▲█▼");
        // ASCII variant keeps its own caps.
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
        let fg = PaintColor::theme("foreground");
        for (kind, w, h) in expected {
            assert_eq!(min_size(kind), (*w, *h), "min for {kind}");
            let cells = bake(kind, *w, *h, "", "light", fg.clone(), None).unwrap();
            assert!(!cells.is_empty(), "{kind} empty at min");
            for ((x, y), _) in &cells {
                assert!(
                    (0..(*w as i32)).contains(x) && (0..(*h as i32)).contains(y),
                    "{kind} cell ({x},{y}) outside {w}x{h}"
                );
            }
        }
        // Unknown kinds fall back to 1×1.
        assert_eq!(min_size("nope"), (1, 1));
        assert_eq!(min_size(""), (1, 1));
        // Palette variant names share their base kind's minimum.
        assert_eq!(min_size("button-focused"), min_size("button"));
        assert_eq!(min_size("radio-on"), min_size("radio"));
        assert_eq!(min_size("radio-off"), min_size("radio"));
        assert_eq!(min_size("checkbox-on"), min_size("checkbox"));
        assert_eq!(min_size("checkbox-off"), min_size("checkbox"));
    }

    #[test]
    fn min_size_bakes_keep_structure() {
        let fg = PaintColor::theme("foreground");
        let glyphs = |kind: &str| -> Vec<char> {
            let (w, h) = min_size(kind);
            bake(kind, w, h, "", "light", fg.clone(), None)
                .unwrap()
                .into_iter()
                .map(|(_, c)| c.ch.chars().next().unwrap())
                .collect()
        };
        // Panel 2×2 keeps all four corners.
        let panel: Vec<char> = bake("panel", 2, 2, "", "rounded", fg.clone(), None)
            .unwrap()
            .into_iter()
            .map(|(_, c)| c.ch.chars().next().unwrap())
            .collect();
        for corner in ['╭', '╮', '╰', '╯'] {
            assert!(panel.contains(&corner), "panel lacks {corner}: {panel:?}");
        }
        // Bracket widgets keep both caps at their minimum.
        for kind in ["button", "input", "dropdown", "tabs", "progress"] {
            let g = glyphs(kind);
            assert!(g.contains(&'['), "{kind} lost [");
            assert!(g.contains(&']'), "{kind} lost ]");
        }
        assert!(glyphs("close").contains(&'[') && glyphs("close").contains(&']'));
        assert!(glyphs("progress").contains(&'█'));
        // Radio/checkbox keep their structural parens/brackets.
        let radio = glyphs("radio");
        assert!(radio.contains(&'(') && radio.contains(&')'));
        let check = glyphs("checkbox");
        assert!(check.contains(&'[') && check.contains(&']'));
        // Divider is a solid rule at its minimum.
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
    fn bake_clamps_huge_dims() {
        let fg = PaintColor::theme("foreground");
        // u32::MAX dims clamp to 256×256: bounded, terminating, in range.
        let cells = bake("divider", u32::MAX, u32::MAX, "", "light", fg.clone(), None).unwrap();
        assert_eq!(cells.len(), 256 * 256);
        let cells = bake("panel", 10000, 10000, "T", "light", fg.clone(), None).unwrap();
        assert!(cells.len() <= 256 * 256);
        assert!(
            cells
                .iter()
                .all(|((x, y), _)| (0..256).contains(x) && (0..256).contains(y))
        );
        let cells = bake("button", 0, 0, "OK", "light", fg, None).unwrap();
        assert!(!cells.is_empty(), "zero dims clamp to 1, not empty");
    }

    #[test]
    fn panel_title_row_property() {
        // Title helper: exactly w chars with both corners intact for every
        // width 2..40, every style, short and overflowing labels.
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
        // Full bake keeps 4 corners across the range too.
        let fg = PaintColor::theme("foreground");
        for w in [2u32, 3, 4, 10, 39] {
            let cells = bake("panel", w, 3, "Title", "rounded", fg.clone(), None).unwrap();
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
    fn bake_label_and_colors() {
        let fg = PaintColor::Theme("red".to_string());
        let cells = bake("checkbox", 9, 1, "no", "unchecked", fg.clone(), None).unwrap();
        let text: String = {
            let mut s = vec![' '; 9];
            for ((x, _), c) in &cells {
                s[*x as usize] = c.ch.chars().next().unwrap();
            }
            s.into_iter().collect()
        };
        assert_eq!(text, "[ ] no   ");
        assert!(cells.iter().all(|(_, c)| c.fg == fg && c.bg.is_none()));
    }
}
