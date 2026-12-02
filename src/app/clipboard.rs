//! Session clipboard: styled copy/cut/paste and plain-text mirroring to the
//! system clipboard, including paste reflow into a selection.

use std::time::Instant;

use omaframe::model::Cell;
use unicode_width::UnicodeWidthStr;

use super::*;

/// One paste token: glyph plus full paint. Gaps are `None` (never painted,
/// never stored).
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct StyledChar {
    pub ch: String,
    pub fg: PaintColor,
    pub bg: Option<PaintColor>,
    pub bold: bool,
    pub italic: bool,
}

/// Session clipboard: grid rows of optional styled tokens, positions
/// preserved. Copy keeps colors intact; paste stamps it at the cursor or
/// reflows it into a selection. Mirrored to the system clipboard as plain
/// text for pasting outside omaframe.
#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub struct Clipboard {
    pub lines: Vec<Vec<Option<StyledChar>>>,
}

impl Clipboard {
    pub fn is_empty(&self) -> bool {
        self.lines.iter().all(|l| l.iter().all(|c| c.is_none()))
    }
}

/// Clipboard copy cap (cells): `content_bounds` can report a `u32::MAX`-wide
/// span for a crafted file; the copy walk is clamped so it can never
/// allocate or loop unbounded.
pub const MAX_COPY_CELLS: usize = 1_000_000;

/// How long a successful copy flashes its selection BOLD.
pub const COPY_FLASH_MS: u128 = 750;

impl App {
    /// Copy the live selection into the session clipboard (colors, both
    /// pots, RGB included), mirrored to the system clipboard as plain
    /// text. No selection → the whole content bounds. Commits a pending
    /// text session first; pushes no undo entry.
    pub fn copy_to_clipboard(&mut self) {
        self.commit_text();
        let from_selection = !self.sel.is_empty();
        // Exactly the selected cells' paint; a selection that resolves to no
        // cells is an empty copy, never a bbox bag.
        let selected: Vec<((i32, i32), Cell)> = if from_selection {
            self.selection_cells()
        } else {
            Vec::new()
        };
        let mut lookup: std::collections::HashMap<(i32, i32), Cell> =
            std::collections::HashMap::new();
        for (pos, cell) in selected {
            lookup.entry(pos).or_insert(cell);
        }
        let bbox = if from_selection {
            match lookup.keys().copied().fold(None, |b: Option<Rect>, p| {
                Some(match b {
                    None => Rect::new(p.0, p.1, 1, 1),
                    Some(r) => Rect::from_points(
                        r.x.min(p.0),
                        r.y.min(p.1),
                        r.right().max(p.0),
                        r.bottom().max(p.1),
                    ),
                })
            }) {
                Some(b) => b,
                None => {
                    self.set_status("nothing to copy");
                    return;
                }
            }
        } else {
            let bounds = match self.entered_id() {
                Some(_) => self.canvas_bounds(),
                None => omaframe::model::content_bounds(&self.doc, self.frame),
            };
            match bounds {
                Some(b) => b,
                None => {
                    self.set_status("nothing to copy");
                    return;
                }
            }
        };
        // Clamp the walked area: a crafted file can report absurd bounds.
        let w = (bbox.w as usize).min(MAX_COPY_CELLS);
        let h = (bbox.h as usize).min(MAX_COPY_CELLS / w.max(1));
        let x_end = bbox.x.saturating_add(w as i32);
        let y_end = bbox.y.saturating_add(h as i32);
        let overlays = self.styled_overlays();
        let mut lines = Vec::new();
        for y in bbox.y..y_end {
            let mut line = Vec::new();
            for x in bbox.x..x_end {
                let picked = lookup.get(&(x, y)).cloned().or_else(|| {
                    (!from_selection)
                        .then(|| self.doc.cell_with_at(self.frame, &overlays, x, y))
                        .flatten()
                });
                line.push(picked.map(|c| StyledChar {
                    ch: c.ch.clone(),
                    fg: c.fg.clone(),
                    bg: c.bg.clone(),
                    bold: c.bold,
                    italic: c.italic,
                }));
            }
            lines.push(line);
        }
        // Plain-text mirror for pasting outside omaframe (gaps → space,
        // trailing blanks trimmed per row).
        let mut text_rows = Vec::with_capacity(lines.len());
        for line in &lines {
            let mut s = String::new();
            for opt in line {
                s.push_str(opt.as_ref().map(|c| c.ch.as_str()).unwrap_or(" "));
            }
            text_rows.push(s.trim_end().to_string());
        }
        while text_rows.last().is_some_and(|l| l.is_empty()) {
            text_rows.pop();
        }
        self.clipboard = Clipboard { lines };
        // Flash only selection copies (whole-canvas copies have no
        // selection to light up).
        if from_selection {
            self.copy_flash_until = Some(Instant::now());
        }
        match omaframe::clipboard::copy_text(&text_rows.join("\n")) {
            Ok(method) => self.set_status(format!("copied ({method})")),
            Err(e) => self.set_error(e),
        }
    }

    /// True while the copy flash is live (see `copy_flash_until`).
    pub fn copy_flash_live(&self) -> bool {
        self.copy_flash_until
            .is_some_and(|t| t.elapsed().as_millis() < COPY_FLASH_MS)
    }

    /// Clear a spent copy flash (called every event-loop tick).
    pub fn expire_copy_flash(&mut self) {
        if !self.copy_flash_live() {
            self.copy_flash_until = None;
        }
    }

    /// Cut = copy, then delete the live selection (one undo entry for
    /// the delete; the copy pushes none). No selection → no-op.
    pub fn cut_selection(&mut self) {
        self.commit_text();
        if self.sel.is_empty() {
            self.set_status("nothing to cut");
            return;
        }
        self.copy_to_clipboard();
        self.delete_at_cursor();
    }

    /// Paste the session clipboard (colors intact). No selection →
    /// stamp at the cursor, newlines honored. Live selection → stamp
    /// from its top-left, word-wrapped to its width, clipped to its
    /// height. Falls back to the system clipboard (plain text in the
    /// pots) when the session buffer is empty. One undo entry.
    pub fn paste_clipboard(&mut self) {
        self.commit_text();
        if !self.clipboard.is_empty() {
            let lines = self.clipboard.lines.clone();
            self.stamp_paste(lines);
            return;
        }
        match omaframe::clipboard::paste_text() {
            Ok(s) if !s.trim().is_empty() => self.paste_plain_text(&s),
            _ => self.set_status("clipboard empty"),
        }
    }

    /// Stamp plain text (system clipboard / bracketed terminal paste):
    /// `\r\n` and `\n` break lines, `\t` is four gaps, other controls
    /// are skipped. Paints in the pots + Bold/Italic toggles.
    pub fn paste_plain_text(&mut self, s: &str) {
        self.commit_text();
        let mut lines: Vec<Vec<Option<StyledChar>>> = Vec::new();
        for raw in s.split('\n') {
            let mut line = Vec::new();
            for c in raw.chars() {
                if c == '\r' {
                    continue;
                }
                if c == '\t' {
                    line.extend([None, None, None, None]);
                    continue;
                }
                if c.is_control() {
                    continue;
                }
                let ch = c.to_string();
                if ch.width() == 0 {
                    continue;
                }
                // Spaces stay gaps (transparent): a stored space would
                // canonicalize away on save, so blanks can't hold paint.
                if c == ' ' {
                    line.push(None);
                    continue;
                }
                line.push(Some(StyledChar {
                    ch,
                    fg: self.ink(),
                    bg: self.bg.clone(),
                    bold: self.bold,
                    italic: self.italic,
                }));
            }
            lines.push(line);
        }
        self.stamp_paste(lines);
    }

    /// Stamp paste lines: at the cursor (laid out as-is, infinite
    /// canvas) or reflowed into the live selection (word-wrap at its
    /// width, hard-break overlong words, truncate past its height).
    /// Gaps never paint. Empty result commits nothing; otherwise one
    /// undo entry.
    fn stamp_paste(&mut self, lines: Vec<Vec<Option<StyledChar>>>) {
        let patch = match self.selection_bbox() {
            Some(r) => Self::layout_into_rect(lines, &r),
            None => Self::layout_at_cursor(lines, self.cursor),
        };
        if patch.is_empty() {
            self.set_status("nothing to paste");
            return;
        }
        if self.commit_canvas_patch(&patch, Sel::None) {
            self.dirty = true;
            self.set_status("pasted");
        }
    }

    /// Session glyph + its paint as a document cell.
    fn styled_cell(sc: &StyledChar) -> Cell {
        Cell::styled(
            sc.ch.clone(),
            sc.fg.clone(),
            sc.bg.clone(),
            sc.bold,
            sc.italic,
        )
    }

    /// Paste layout without bounds: rows stamped verbatim at `cursor`.
    fn layout_at_cursor(
        lines: Vec<Vec<Option<StyledChar>>>,
        cursor: (i32, i32),
    ) -> Layer {
        let mut patch = Layer::new();
        for (dy, line) in lines.iter().enumerate() {
            let dy = i32::try_from(dy).unwrap_or(i32::MAX);
            for (dx, opt) in line.iter().enumerate() {
                let dx = i32::try_from(dx).unwrap_or(i32::MAX);
                if let Some(sc) = opt {
                    patch.set(
                        cursor.0.saturating_add(dx),
                        cursor.1.saturating_add(dy),
                        Self::styled_cell(sc),
                    );
                }
            }
        }
        patch
    }

    /// Paste layout into `rect`: lines that fit stamp as-is; longer
    /// lines word-wrap (overlong words hard-break); lines past the
    /// height are truncated. Gap runs collapse to one separator column
    /// when reflowing; blank input lines still consume a row.
    fn layout_into_rect(
        lines: Vec<Vec<Option<StyledChar>>>,
        rect: &Rect,
    ) -> Layer {
        let w = (rect.w as usize).max(1);
        let h = rect.h as usize;
        // Placed rows: each a vec of (col, token), cols recomputed in
        // target flow (source cols only split words, never position).
        let mut out: Vec<Vec<(usize, StyledChar)>> = Vec::new();
        fn row_used(row: &[(usize, StyledChar)]) -> usize {
            row.last().map(|(c, _)| c + 1).unwrap_or(0)
        }
        // The current last row is sealed (explicit newline or blank):
        // the next token must open a fresh row, never reuse it. This
        // keeps leading blanks (["", "ab"] → row 0 stays empty).
        let mut sealed = true;
        for line in &lines {
            if out.len() >= h {
                break;
            }
            // Split the row on gaps into words.
            let mut words: Vec<Vec<StyledChar>> = Vec::new();
            let mut word: Vec<StyledChar> = Vec::new();
            for opt in line {
                if let Some(sc) = opt {
                    word.push(sc.clone());
                } else if !word.is_empty() {
                    words.push(std::mem::take(&mut word));
                }
            }
            if !word.is_empty() {
                words.push(word);
            }
            if words.is_empty() {
                // Blank input line consumes a row when one remains.
                if out.len() < h {
                    out.push(Vec::new());
                }
                sealed = true;
                continue;
            }
            for word in &words {
                // Hard-break words wider than the target.
                for chunk in word.chunks(w) {
                    if out.is_empty() {
                        out.push(Vec::new());
                    } else if sealed {
                        // Sealed rows are never reused (a blank line's
                        // reservation keeps its row); need room to open
                        // a fresh one, else the rest is truncated.
                        if out.len() >= h {
                            break;
                        }
                        out.push(Vec::new());
                    } else {
                        let used = out.last().map(|l| row_used(l)).unwrap_or(0);
                        if used > 0 && used + 1 + chunk.len() > w {
                            if out.len() >= h {
                                break;
                            }
                            out.push(Vec::new());
                        }
                    }
                    let base = {
                        let l = out.last().expect("row exists");
                        if l.is_empty() { 0 } else { row_used(l) + 1 }
                    };
                    for (i, sc) in chunk.iter().enumerate() {
                        out.last_mut()
                            .expect("row exists")
                            .push((base + i, sc.clone()));
                    }
                    sealed = false;
                }
            }
            sealed = true; // explicit newline seals the line
        }
        // Drop a single trailing empty row (a final newline is not a row).
        while out.len() > 1 && out.last().is_some_and(|l| l.is_empty()) {
            out.pop();
        }
        out.truncate(h);
        let mut patch = Layer::new();
        for (ly, row) in out.iter().enumerate() {
            for (col, sc) in row {
                patch.set(
                    rect.x.saturating_add(*col as i32),
                    rect.y.saturating_add(ly as i32),
                    Self::styled_cell(sc),
                );
            }
        }
        patch
    }

    /// Export the selection (or whole doc) as plain text to the clipboard —
    /// the Edit menu export.
    pub fn export_clipboard_text(&mut self) {
        let Some(txt) = self.export_selection_text() else {
            self.set_status("nothing to export");
            return;
        };
        match omaframe::clipboard::copy_text(&txt) {
            Ok(method) => self.set_status(format!("exported ({method})")),
            Err(e) => self.set_error(e),
        }
    }

    /// Plain text Edit ▸ Export copies: the whole canvas at the playhead with
    /// no selection; otherwise exactly the selected cells — the canvas's own
    /// paint for a cell selection, the objects' rendered art for an object
    /// selection — with the gaps in their bbox blank. `None` when the
    /// selection resolves to no cells.
    pub fn export_selection_text(&self) -> Option<String> {
        if self.sel.is_empty() {
            return Some(omaframe::model::export_txt(&self.doc, self.frame));
        }
        let cells = self.selection_cells();
        let rect = Self::cells_bbox(&cells)?;
        Some(omaframe::model::export_cells(&cells, &rect))
    }

    /// Tight bbox of painted cells; gaps never extend it.
    fn cells_bbox(cells: &[((i32, i32), Cell)]) -> Option<Rect> {
        let mut b: Option<Rect> = None;
        for &(x, y) in cells.iter().map(|(pos, _)| pos) {
            let p = Rect::new(x, y, 1, 1);
            b = Some(match b {
                None => p,
                Some(prev) => Rect::from_points(
                    prev.x.min(x),
                    prev.y.min(y),
                    prev.right().max(x),
                    prev.bottom().max(y),
                ),
            });
        }
        b
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::test_support::*;

    #[test]
    fn copy_paste_round_trips_colors_through_selection() {
        let mut doc = test_doc();
        doc.active_layer_mut().set(
            2,
            2,
            Cell::styled("A", theme_name(1), Some(theme_name(2)), true, false),
        );
        doc.active_layer_mut().set(
            4,
            2,
            Cell::new("B", PaintColor::theme("bright_cyan"), None),
        );
        let mut app = App::new(doc, None);
        app.set_sel(Sel::Cells {
            canvas: app.active_canvas(),
            cells: vec![(2, 2), (4, 2)],
        });
        app.copy_to_clipboard();
        assert!(!app.clipboard.is_empty());
        assert_eq!(app.history.undo_len(), 0, "copy pushes nothing");
        app.set_sel(Sel::None);
        app.cursor = (0, 5);
        app.paste_clipboard();
        let a = app.doc.cell(0, 5).expect("pasted A");
        assert_eq!(a.ch, "A");
        assert_eq!(a.fg, theme_name(1));
        assert_eq!(a.bg, Some(theme_name(2)));
        assert!(a.bold && !a.italic, "attributes ride along");
        let b = app.doc.cell(2, 5).expect("pasted B");
        assert_eq!(b.ch, "B");
        assert_eq!(b.fg, PaintColor::theme("bright_cyan"), "theme name survives");
        assert_eq!(app.history.undo_len(), 1, "one gesture, one entry");
        app.undo();
        assert_eq!(app.doc.cell(0, 5), None);
    }

    #[test]
    fn cut_copies_then_deletes_in_one_undo_entry() {
        let mut doc = test_doc();
        doc.active_layer_mut()
            .set(1, 1, Cell::new("Z", theme_name(4), None));
        let mut app = App::new(doc, None);
        app.set_sel(Sel::Cells {
            canvas: app.active_canvas(),
            cells: vec![(1, 1)],
        });
        app.cut_selection();
        assert_eq!(app.doc.cell(1, 1), None, "cut removes");
        assert_eq!(app.history.undo_len(), 1);
        app.cursor = (7, 7);
        app.paste_clipboard();
        let z = app.doc.cell(7, 7).expect("pasted cut");
        assert_eq!(z.ch, "Z");
        assert_eq!(z.fg, theme_name(4));
        let mut app = App::new(test_doc(), None);
        app.cut_selection();
        assert!(app.clipboard.is_empty());
        assert_eq!(app.history.undo_len(), 0);
    }
}
