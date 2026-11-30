//! Cell buffer and display-width helpers shared by every kind renderer.
//!
//! All measuring goes through `unicode-width`; a wide glyph that does not
//! fit is skipped whole, never split. Spaces are not stored unless a
//! background is painted, so widget art stays transparent between glyphs
//! (paint underneath reads through).

use std::collections::BTreeMap;

use crate::model::{width_of, Cell, PaintColor};

use super::skin::Skin;

/// Sparse cell output of one widget render, clipped to its rect.
pub struct CellBuf {
    w: usize,
    h: usize,
    cells: BTreeMap<(i32, i32), Cell>,
}

impl CellBuf {
    pub fn new(w: usize, h: usize) -> Self {
        Self {
            w,
            h,
            cells: BTreeMap::new(),
        }
    }

    fn inside(&self, x: i32, y: i32) -> bool {
        x >= 0 && y >= 0 && (x as usize) < self.w && (y as usize) < self.h
    }

    /// Put one glyph at `(x, y)`. A space is only stored when it carries a
    /// background; a wide glyph needs its guard cell inside the rect.
    pub fn put(&mut self, x: i32, y: i32, ch: &str, fg: PaintColor, bg: Option<PaintColor>) {
        if !self.inside(x, y) {
            return;
        }
        let cw = width_of(ch);
        if cw == 0 {
            return;
        }
        if cw == 2 && !self.inside(x + 1, y) {
            return;
        }
        if ch == " " && bg.is_none() {
            return;
        }
        self.cells.insert((x, y), Cell::new(ch.to_string(), fg, bg));
    }

    /// Write `s` at `(x, y)`, clipped to `max` display cells. Returns the
    /// number of cells consumed.
    pub fn text(
        &mut self,
        x: i32,
        y: i32,
        max: usize,
        s: &str,
        fg: PaintColor,
        bg: Option<PaintColor>,
    ) -> usize {
        let mut used = 0;
        for ch in s.chars() {
            let mut buf = [0u8; 4];
            let cw = width_of(ch.encode_utf8(&mut buf));
            if cw == 0 {
                continue;
            }
            if used + cw > max {
                break;
            }
            self.put(x + used as i32, y, &ch.to_string(), fg.clone(), bg.clone());
            used += cw;
        }
        used
    }

    /// Fill `w` cells with one glyph. Returns the cells consumed.
    pub fn fill(
        &mut self,
        x: i32,
        y: i32,
        w: usize,
        ch: &str,
        fg: PaintColor,
        bg: Option<PaintColor>,
    ) -> usize {
        let cw = width_of(ch).max(1);
        let mut i = 0;
        while i < w {
            self.put(x + i as i32, y, ch, fg.clone(), bg.clone());
            i += cw;
        }
        i.min(w)
    }

    pub fn into_cells(self) -> Vec<((i32, i32), Cell)> {
        self.cells.into_iter().collect()
    }

    /// Remove any cells in a span, leaving it transparent (used where a
    /// painted rule must be interrupted by a label's spaces).
    pub fn blank(&mut self, x: i32, y: i32, w: usize) {
        for i in 0..w {
            self.cells.remove(&(x + i as i32, y));
        }
    }
}

/// Border glyphs for one style, resolved from a skin.
#[derive(Clone, Copy)]
pub struct Border<'a> {
    pub tl: &'a str,
    pub tr: &'a str,
    pub bl: &'a str,
    pub br: &'a str,
    pub h: &'a str,
    pub v: &'a str,
    pub tee_l: &'a str,
    pub tee_r: &'a str,
    pub cross: &'a str,
}

/// Resolve a border style name (unknown names fall back to light).
pub fn border<'a>(skin: &'a Skin, style: &str) -> Border<'a> {
    let style = match style {
        "rounded" | "light" | "heavy" | "double" | "ascii" => style,
        _ => "light",
    };
    Border {
        tl: skin.glyph(&format!("border.{style}.tl")),
        tr: skin.glyph(&format!("border.{style}.tr")),
        bl: skin.glyph(&format!("border.{style}.bl")),
        br: skin.glyph(&format!("border.{style}.br")),
        h: skin.glyph(&format!("border.{style}.h")),
        v: skin.glyph(&format!("border.{style}.v")),
        tee_l: skin.glyph(&format!("border.{style}.tee_l")),
        tee_r: skin.glyph(&format!("border.{style}.tee_r")),
        cross: skin.glyph(&format!("border.{style}.cross")),
    }
}

fn char_width(ch: char) -> usize {
    let mut buf = [0u8; 4];
    width_of(ch.encode_utf8(&mut buf))
}

fn is_rule(ch: char) -> bool {
    matches!(ch, '─' | '━' | '═' | '-')
}

/// Fit one line to display width `w`: extend the last rule run when short,
/// pad with spaces otherwise, truncate when long. Bracketed controls keep
/// both caps when they are clipped (`[`/`]` survive a narrow bake).
pub fn fit_line(line: &str, w: usize) -> String {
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

/// Truncate `s` to `w` display cells with a trailing `…` when it does not
/// fit. Wide glyphs are never split.
pub fn ellipsize(s: &str, w: usize) -> String {
    if w == 0 {
        return String::new();
    }
    if width_of(s) <= w {
        return s.to_string();
    }
    if w == 1 {
        return "…".to_string();
    }
    let mut out = String::new();
    let mut acc = 0;
    for ch in s.chars() {
        let cw = char_width(ch);
        if acc + cw > w - 1 {
            break;
        }
        out.push(ch);
        acc += cw;
    }
    out.push('…');
    out
}

/// Greedy word wrap by display width. Bounded so a hostile string cannot
/// allocate an unbounded line list.
pub fn wrap(s: &str, w: usize) -> Vec<String> {
    const MAX_LINES: usize = 64;
    if w == 0 {
        return Vec::new();
    }
    let mut lines = Vec::new();
    let mut line = String::new();
    for word in s.split_whitespace() {
        let sep = usize::from(!line.is_empty());
        if width_of(&line) + sep + width_of(word) <= w {
            if sep == 1 {
                line.push(' ');
            }
            line.push_str(word);
            continue;
        }
        if !line.is_empty() {
            lines.push(std::mem::take(&mut line));
            if lines.len() >= MAX_LINES {
                return lines;
            }
        }
        // Hard-break a word wider than the line.
        let mut chunk = String::new();
        let mut acc = 0;
        for ch in word.chars() {
            let cw = char_width(ch);
            if acc + cw > w {
                lines.push(std::mem::take(&mut chunk));
                if lines.len() >= MAX_LINES {
                    return lines;
                }
                acc = 0;
            }
            chunk.push(ch);
            acc += cw;
        }
        line = chunk;
    }
    if !line.is_empty() {
        lines.push(line);
    }
    lines
}
