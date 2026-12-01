//! Text tool session: typed characters, newline/backspace/delete, the live
//! preview and the commit that turns the session into one undo entry.

use omaframe::model::Cell;
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

use super::*;

impl App {
    pub fn type_char(&mut self, c: char) {
        if self.tool != Tool::Text {
            return;
        }
        if c.is_control() {
            return;
        }
        if self.text_start.is_none() {
            self.text_start = Some(self.cursor);
            self.text_buffer.clear();
        }
        let s = c.to_string();
        if s.width() == 0 {
            return;
        }
        // Typed spaces become inverted swatches: a space shows the
        // background, so the pots swap. With no background pot there is
        // nothing to show, so the cell stays transparent. Either way the
        // cursor advances one cell.
        let (stored, fg, bg) = if c == ' ' {
            match &self.bg {
                Some(bg) => (
                    "█".to_string(),
                    bg.clone(),
                    if self.fg_empty {
                        None
                    } else {
                        Some(self.fg.clone())
                    },
                ),
                None => (" ".to_string(), self.ink(), None),
            }
        } else {
            // Preview the cell exactly as it will stamp: fg pot, bg pot or
            // the `selection` color while the pot is transparent, plus the
            // Bold/Italic toggles.
            (
                s.clone(),
                self.ink(),
                self.bg
                    .clone()
                    .or(Some(PaintColor::Theme("selection".to_string()))),
            )
        };
        let mut dab = Layer::new();
        dab.set(
            self.cursor.0,
            self.cursor.1,
            Cell::styled(stored, fg, bg, self.bold, self.italic),
        );
        self.scratch.set_from(&dab);
        self.text_buffer.push(c);
        self.cursor.0 += s.width().max(1) as i32;
        self.clamp_cursor();
    }

    pub fn text_newline(&mut self) {
        if self.tool != Tool::Text || self.text_start.is_none() {
            return;
        }
        let sx = self.text_start.unwrap().0;
        self.cursor.1 += 1;
        self.cursor.0 = sx;
        self.clamp_cursor();
        self.text_buffer.push('\n');
    }

    /// Backspace erases one typed char left of the cursor and clamps at the
    /// session origin. At the start of a continuation line it pops the
    /// pending `'\n'` and rejoins the previous line. Only session-typed
    /// cells are erased; drawing under the cursor is never touched beyond
    /// the session's own scratch.
    pub fn text_backspace(&mut self) {
        let Some(start) = self.text_start else {
            return;
        };
        // At the left edge of a continuation line: rejoin the previous line
        // (pop the '\n' pushed by text_newline).
        if self.cursor.0 <= start.0 && self.cursor.1 > start.1 {
            let bridged = self.text_buffer.ends_with('\n');
            if bridged {
                self.text_buffer.pop();
            } else if self.text_buffer.is_empty() {
                self.set_status("text: at session start");
                return;
            }
            // Width of the line being rejoined, not the current one. After
            // popping the separator it is the buffer's last line; a
            // partially typed continuation line still follows the separator
            // we are crossing, so measure the segment before it.
            let prev = if bridged {
                self.text_buffer.rsplit('\n').next().unwrap_or("")
            } else {
                self.text_buffer
                    .rsplit_once('\n')
                    .map(|(before, _)| before.rsplit('\n').next().unwrap_or(""))
                    .unwrap_or("")
            };
            let w: usize = prev.chars().map(|c| c.width().unwrap_or(0)).sum();
            self.cursor.1 -= 1;
            self.cursor.0 = start.0 + w as i32;
            self.clamp_cursor();
            return;
        }
        if self.cursor.0 <= start.0 {
            self.set_status("text: at session start");
            return;
        }
        // Step back by the popped char's display width: its cells live in
        // the session scratch only, so `cursor_step_x` cannot see them (a
        // wide glyph would leave its anchor behind).
        match self.text_buffer.pop() {
            Some(c) => {
                let w = c.width().unwrap_or(0).max(1) as i32;
                let nx = (self.cursor.0 - w).max(start.0);
                self.scratch.set(nx, self.cursor.1, Cell::erased());
                self.cursor.0 = nx;
            }
            None => {
                self.cursor.0 = self
                    .doc
                    .cursor_step_x(self.cursor.0, self.cursor.1, -1);
                if self.cursor.0 < start.0 {
                    self.cursor.0 = start.0;
                }
                self.scratch
                    .set(self.cursor.0, self.cursor.1, Cell::erased());
            }
        }
    }

    /// Left/Right inside the session: move the caret, never before the
    /// session origin.
    pub fn text_caret(&mut self, dir: i32) {
        let Some(start) = self.text_start else {
            return;
        };
        let before = self.cursor;
        self.move_cursor(dir, 0);
        if self.cursor.0 < start.0 {
            self.cursor = before;
        }
    }

    /// Esc: drop the live session and its preview without committing.
    pub fn cancel_text(&mut self) {
        if self.text_start.is_none() {
            return;
        }
        self.text_start = None;
        self.text_buffer.clear();
        self.scratch.clear();
        self.set_status("text cancelled");
    }

    /// Delete erases at the cursor without moving it.
    pub fn text_delete(&mut self) {
        if self.text_start.is_none() {
            return;
        }
        self.scratch
            .set(self.cursor.0, self.cursor.1, Cell::erased());
    }

    /// Commit the live session (Enter and Esc both do): one undo entry for
    /// the whole session. The stamp keeps each glyph, fg and modifiers but
    /// resolves the background to the bg pot, so the `selection` preview bg
    /// never reaches the file.
    pub fn commit_text(&mut self) {
        // Only a live session owns the scratch: copy/cut/paste call this
        // mid shape gesture and must never commit someone else's preview.
        if self.text_start.is_none() {
            return;
        }
        self.text_start = None;
        self.text_buffer.clear();
        if self.scratch.is_empty() {
            return;
        }
        let raw = std::mem::take(&mut self.scratch);
        let mut patch = Layer::new();
        for ((x, y), c) in raw.entries().collect::<Vec<_>>() {
            patch.set(
                x,
                y,
                Cell::styled(c.ch, c.fg, self.bg.clone(), c.bold, c.italic),
            );
        }
        self.history.set_pending_selection(self.gesture_sel.clone());
        if self.history.commit(&mut self.doc, &patch) {
            self.dirty = true;
            self.set_status("text committed");
        }
    }

    pub fn is_text_session(&self) -> bool {
        self.text_start.is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::test_support::*;

    #[test]
    fn text_click_commits_pending_session_without_loss() {
        let mut app = App::new(test_doc(), None);
        app.set_tool(Tool::Text);
        app.start_stroke(2, 2, false);
        app.type_char('h');
        app.type_char('i');
        assert!(!app.scratch.is_empty());
        let undo_before = app.history.undo_len();
        app.start_stroke(10, 10, false);
        assert!(app.history.undo_len() >= undo_before);
        assert_eq!(app.doc.cell(2, 2).unwrap().ch, "h", "session committed");
        assert_eq!(app.text_start, Some((10, 10)));
        app.type_char('z');
        app.commit_text();
        assert_eq!(app.doc.cell(10, 10).unwrap().ch, "z");
    }

    #[test]
    fn text_backspace_crosses_newline() {
        let mut app = App::new(test_doc(), None);
        app.set_tool(Tool::Text);
        app.start_stroke(5, 5, false);
        app.type_char('h');
        app.type_char('i');
        app.text_newline();
        app.type_char('a');
        assert_eq!(app.cursor, (6, 6));
        assert_eq!(app.text_buffer, "hi\na");
        app.text_backspace();
        assert_eq!(app.cursor, (5, 6));
        app.text_backspace();
        assert_eq!(app.cursor, (7, 5), "rejoins end of previous line");
        assert_eq!(app.text_buffer, "hi");
        app.text_backspace();
        assert_eq!(app.cursor, (6, 5));
        app.commit_text();
        assert_eq!(app.doc.cell(5, 5).unwrap().ch, "h");
        assert_eq!(app.doc.cell(6, 5), None, "'i' was backspaced in-session");
    }

    #[test]
    fn text_applies_bold_italic_and_selection_bg_preview() {
        let mut app = App::new(test_doc(), None);
        app.set_tool(Tool::Text);
        app.toggle_bold();
        app.toggle_italic();
        app.start_stroke(0, 0, false);
        app.type_char('A');
        let preview = app.scratch.get(0, 0).expect("preview");
        assert!(preview.bold && preview.italic);
        assert_eq!(
            preview.bg,
            Some(PaintColor::Theme("selection".to_string()))
        );
        app.commit_text();
        let c = app.doc.cell(0, 0).expect("stamped");
        assert_eq!(c.ch, "A");
        assert!(c.bold && c.italic, "stamp keeps attributes");
        assert_eq!(c.bg, None, "stamp respects the bg pot, not the preview");
        app.bg = Some(theme_name(2));
        app.start_stroke(2, 0, false);
        app.type_char('B');
        app.commit_text();
        assert_eq!(app.doc.cell(2, 0).unwrap().bg, Some(theme_name(2)));
    }
}
