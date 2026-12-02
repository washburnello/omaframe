//! Export: the character view of compose, in text, markdown and ANSI.

use std::collections::HashMap;
use std::fmt::Write as _;

use super::{Cell, Document, PaintColor, Rect, sanitize_doc_name};

/// Hard cap on the cells a single export may walk (`width * height`).
///
/// Far above any real wireframe, but small enough that far-apart cells or an
/// absurd `--selection` cannot loop for hours or exhaust memory. The in-app
/// exporters clamp to it (their callers only handle `String`); the CLI checks
/// it up front with [`ensure_export_area`] and fails loudly instead.
pub const EXPORT_MAX_CELLS: u64 = 4_000_000;

/// Exclusive loop extent of an export rect, clipped to the i32 limit.
fn rect_extent(x0: i32, y0: i32, w: u32, h: u32) -> (i64, i64) {
    let x_end = (x0 as i64 + w as i64).min(i32::MAX as i64).max(x0 as i64);
    let y_end = (y0 as i64 + h as i64).min(i32::MAX as i64).max(y0 as i64);
    (x_end - x0 as i64, y_end - y0 as i64)
}

/// Exclusive loop extent clamped to [`EXPORT_MAX_CELLS`].
fn export_extent(x0: i32, y0: i32, w: u32, h: u32) -> (i32, i32) {
    let (mut cols, mut rows) = rect_extent(x0, y0, w, h);
    let cap = EXPORT_MAX_CELLS as i64;
    if cols.saturating_mul(rows) > cap {
        cols = cols.min(cap);
        rows = cap / cols;
    }
    ((x0 as i64 + cols) as i32, (y0 as i64 + rows) as i32)
}

/// Loud area check for the CLI: `Err` when `rect` needs more than
/// [`EXPORT_MAX_CELLS`] cells. The in-app exporters clamp instead, because
/// their callers only handle a `String`.
pub fn ensure_export_area(rect: &Rect) -> Result<(), super::ModelError> {
    let (cols, rows) = rect_extent(rect.x, rect.y, rect.w, rect.h);
    let cells = cols.saturating_mul(rows) as u64;
    if cells > EXPORT_MAX_CELLS {
        return Err(super::ModelError::BadGeometry(format!(
            "export area {cols}x{rows} = {cells} cells exceeds the \
             {EXPORT_MAX_CELLS} cell cap; narrow the selection or split the file"
        )));
    }
    Ok(())
}

fn export_rows(doc: &Document, frame: u32, x0: i32, y0: i32, w: u32, h: u32) -> Vec<String> {
    // The canvas is infinite: cells outside content are spaces, and
    // `export_extent` bounds the walk and keeps extreme coords panic-free.
    let overlays = crate::render::overlays(doc, frame);
    let (x_end, y_end) = export_extent(x0, y0, w, h);
    let mut lines = Vec::new();
    for y in y0..y_end {
        let mut line = String::new();
        for x in x0..x_end {
            // Continuation guards emit nothing: the wide anchor already
            // occupies both terminal columns.
            if doc.is_continuation_with_at(frame, &overlays, x, y) {
                continue;
            }
            match doc.cell_with_at(frame, &overlays, x, y) {
                Some(c) => line.push_str(&c.ch),
                None => line.push(' '),
            }
        }
        // Export trims trailing transparent cells per row, so space-filled
        // and erased tails export identically.
        line = line.trim_end_matches(' ').to_string();
        lines.push(line);
    }
    trim_empty_rows(&mut lines);
    lines
}

/// Row strings joined into the exported text: `""` when there are none,
/// otherwise one `\n` per row (including the last).
fn join_lines(lines: Vec<String>) -> String {
    if lines.is_empty() {
        String::new()
    } else {
        lines.join("\n") + "\n"
    }
}

/// Drop fully empty trailing rows; leading and interior empty rows stay so
/// the vertical layout is preserved.
fn trim_empty_rows(lines: &mut Vec<String>) {
    while lines.last().is_some_and(|l| l.is_empty()) {
        lines.pop();
    }
}

/// Bounding box of non-transparent cells in visible layers, widget art
/// included, if any.
///
/// The canvas is infinite: [`Document::grid`] is only the new-file hint and
/// the minimum export frame, never a boundary. Export expands the frame to
/// fit content but never shrinks it below the grid.
pub fn content_bounds(doc: &Document, frame: u32) -> Option<Rect> {
    let overlays = crate::render::overlays(doc, frame);
    let mut min_x = i32::MAX;
    let mut min_y = i32::MAX;
    let mut max_x = i32::MIN;
    let mut max_y = i32::MIN;
    let mut scan = |((x, y), c): ((i32, i32), Cell)| {
        if c.is_transparent() || c.width() == 0 {
            return;
        }
        min_x = min_x.min(x);
        min_y = min_y.min(y);
        max_x = max_x.max(x);
        max_y = max_y.max(y);
    };
    for (idx, nl) in doc.layers.iter().enumerate() {
        if !nl.visible {
            continue;
        }
        for e in nl.cel(frame).entries() {
            scan(e);
        }
        if let Some(overlay) = overlays.get(idx) {
            for e in overlay.entries() {
                scan(e);
            }
        }
    }
    if min_x == i32::MAX {
        return None;
    }
    // i64 math keeps pathological coords panic-free; Rect is u32-sized.
    let w = (max_x as i64 - min_x as i64 + 1).clamp(1, u32::MAX as i64) as u32;
    let h = (max_y as i64 - min_y as i64 + 1).clamp(1, u32::MAX as i64) as u32;
    Some(Rect::new(min_x, min_y, w, h))
}

/// Export frame: grid minimum expanded to fit content (infinite canvas).
/// `(x0, y0, w, h)` with `w/h >= 1` whenever the grid is non-empty. Checked
/// by [`ensure_export_area`] on CLI paths; the exporters clamp beyond
/// [`EXPORT_MAX_CELLS`].
pub fn export_frame(doc: &Document, frame: u32) -> (i32, i32, u32, u32) {
    let gw = doc.grid.0.min(i32::MAX as u32) as i64;
    let gh = doc.grid.1.min(i32::MAX as u32) as i64;
    let (mut x0, mut y0) = (0i64, 0i64);
    let (mut x1, mut y1) = (gw, gh);
    if let Some(b) = content_bounds(doc, frame) {
        x0 = x0.min(b.x as i64);
        y0 = y0.min(b.y as i64);
        x1 = x1.max(b.x as i64 + b.w as i64);
        y1 = y1.max(b.y as i64 + b.h as i64);
    }
    let w = (x1 - x0).clamp(0, u32::MAX as i64) as u32;
    let h = (y1 - y0).clamp(0, u32::MAX as i64) as u32;
    (
        x0.clamp(i32::MIN as i64, i32::MAX as i64) as i32,
        y0.clamp(i32::MIN as i64, i32::MAX as i64) as i32,
        w,
        h,
    )
}

/// Plain-text export (`.txt`): characters only. Per row, `None` cells are
/// spaces, trailing spaces are trimmed, fully empty trailing rows are
/// skipped.
pub fn export_txt(doc: &Document, frame: u32) -> String {
    let (x0, y0, w, h) = export_frame(doc, frame);
    join_lines(export_rows(doc, frame, x0, y0, w, h))
}

/// Plain-text export of one rect, unbounded like the infinite canvas (no
/// grid clip); same row rules as [`export_txt`].
pub fn export_selection(doc: &Document, frame: u32, rect: &Rect) -> String {
    join_lines(export_rows(doc, frame, rect.x, rect.y, rect.w, rect.h))
}

/// Plain-text export of exactly `cells`, laid out in `rect`: every other
/// position is a space, so unselected content inside the bbox never leaks
/// into the result. Wide glyphs skip their continuation column; row rules
/// match [`export_txt`].
pub fn export_cells(cells: &[((i32, i32), Cell)], rect: &Rect) -> String {
    let mut lookup: HashMap<(i32, i32), &Cell> = HashMap::new();
    for (pos, cell) in cells {
        lookup.entry(*pos).or_insert(cell);
    }
    let (x_end, y_end) = export_extent(rect.x, rect.y, rect.w, rect.h);
    let mut lines = Vec::new();
    for y in rect.y..y_end {
        let mut line = String::new();
        let mut skip = false;
        for x in rect.x..x_end {
            if skip {
                skip = false;
                continue;
            }
            match lookup.get(&(x, y)) {
                Some(cell) => {
                    line.push_str(&cell.ch);
                    skip = cell.width() > 1;
                }
                None => line.push(' '),
            }
        }
        let keep = line.trim_end_matches(' ').len();
        line.truncate(keep);
        lines.push(line);
    }
    trim_empty_rows(&mut lines);
    join_lines(lines)
}

/// Append `38;2;r;g;b` to `buf` without an intermediate `String`.
fn push_rgb_fg(buf: &mut String, (r, g, b): (u8, u8, u8)) {
    let _ = write!(buf, "38;2;{r};{g};{b}");
}

/// Append `48;2;r;g;b` to `buf` without an intermediate `String`.
fn push_rgb_bg(buf: &mut String, (r, g, b): (u8, u8, u8)) {
    let _ = write!(buf, "48;2;{r};{g};{b}");
}

/// Append one full SGR escape (`\x1b[…m`) for a colored cell to `buf`,
/// writing codes directly instead of allocating per color run. Bold/italic
/// (`1`/`3`) lead when set. Theme variables concretize through `theme`.
pub fn push_cell_escape(
    buf: &mut String,
    fg: &PaintColor,
    bg: &Option<PaintColor>,
    bold: bool,
    italic: bool,
    theme: &crate::theme::Theme,
) {
    buf.push_str("\x1b[");
    if bold {
        buf.push_str("1;");
    }
    if italic {
        buf.push_str("3;");
    }
    push_rgb_fg(buf, crate::theme::resolve_rgb(fg, theme));
    if let Some(bg) = bg {
        buf.push(';');
        push_rgb_bg(buf, crate::theme::resolve_rgb(bg, theme));
    }
    buf.push('m');
}

/// `.md` export: `# name` title plus a fenced `text` block. The name is
/// sanitized so neither newlines nor backticks can break out of the fence.
pub fn export_md(doc: &Document, frame: u32) -> String {
    format!(
        "# {}\n```text\n{}```\n",
        sanitize_doc_name(&doc.name),
        export_txt(doc, frame)
    )
}

/// `.txt+ansi` export: like [`export_txt`] but colored cells carry SGR
/// escapes. Every theme variable concretizes to `38;2`/`48;2` against
/// `theme` (export is a snapshot in time). Lines reset with `\x1b[0m` after
/// their last colored cell.
pub fn export_ansi(doc: &Document, frame: u32, theme: &crate::theme::Theme) -> String {
    let (fx, fy, fw, fh) = export_frame(doc, frame);
    export_ansi_in_rect(doc, frame, &Rect::new(fx, fy, fw, fh), theme)
}

/// [`export_ansi`] clipped to `rect`, unbounded like the infinite canvas.
/// Empty rects export empty.
pub fn export_ansi_in_rect(
    doc: &Document,
    frame: u32,
    rect: &Rect,
    theme: &crate::theme::Theme,
) -> String {
    if rect.is_empty() {
        return String::new();
    }
    let (x_end, y_end) = export_extent(rect.x, rect.y, rect.w, rect.h);
    let overlays = crate::render::overlays(doc, frame);
    let mut lines = Vec::new();
    // One reused row buffer: no `String` per cell and no SGR `String` per
    // color run — escapes go straight into the line buffer.
    let mut row: Vec<Option<Cell>> = Vec::new();
    for y in rect.y..y_end {
        row.clear();
        for x in rect.x..x_end {
            // Continuation guards emit nothing: the wide anchor already
            // occupies both terminal columns.
            if doc.is_continuation_with_at(frame, &overlays, x, y) {
                continue;
            }
            row.push(doc.cell_with_at(frame, &overlays, x, y));
        }
        // Trim trailing absent and erased cells before any escape is
        // emitted, so no row ends in a color reset.
        while row.last().is_some_and(|c| match c {
            None => true,
            Some(cell) => cell.ch.is_empty(),
        }) {
            row.pop();
        }
        if row.is_empty() {
            lines.push(String::new());
            continue;
        }
        let mut line = String::new();
        let mut cur: Option<(PaintColor, Option<PaintColor>, bool, bool)> = None;
        for opt in row.drain(..) {
            match opt {
                None => {
                    if cur.is_some() {
                        line.push_str("\x1b[0m");
                        cur = None;
                    }
                    line.push(' ');
                }
                Some(c) => {
                    let col = (c.fg, c.bg, c.bold, c.italic);
                    if Some(&col) != cur.as_ref() {
                        // A new SGR run must not inherit bold/italic/bg set
                        // by the previous one: reset before switching style.
                        if cur.is_some() {
                            line.push_str("\x1b[0m");
                        }
                        push_cell_escape(&mut line, &col.0, &col.1, col.2, col.3, theme);
                        cur = Some(col);
                    }
                    line.push_str(&c.ch);
                }
            }
        }
        if cur.is_some() {
            line.push_str("\x1b[0m");
        }
        lines.push(line);
    }
    trim_empty_rows(&mut lines);
    join_lines(lines)
}
