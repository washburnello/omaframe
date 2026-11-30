//! File lifecycle state machine: save, load, new and quit, the unsaved-work
//! choice, the overwrite guard and every `dialog_*` delegate to `FileDialog`.

use super::*;

impl App {
    /// Mark `path` saved: clean, remember its folder, report it.
    fn mark_saved(&mut self, path: &std::path::Path) {
        self.dirty = false;
        let abs = self.absolutize(path);
        if let Some(parent) = abs.parent() {
            let parent = parent.to_path_buf();
            self.remember_dir(&parent);
        }
        self.set_status(format!("saved {}", path.display()));
    }

    /// Explicit save (Ctrl-S): writes to the bound path, or opens a SaveAs
    /// dialog when pathless (returns false in that case). In a style
    /// template it writes the style file instead of a document.
    pub fn save(&mut self) -> bool {
        if self.builder.is_some() {
            return self.save_builder();
        }
        if self.template.is_some() {
            return self.save_template();
        }
        let Some(path) = self.file_path.clone() else {
            self.open_save_as_dialog();
            return false;
        };
        self.sync_embedded_styles();
        match omaframe::model::save_file(&self.doc, &path) {
            Ok(()) => {
                self.mark_saved(&path);
                true
            }
            Err(e) => {
                self.set_error(format!("save failed: {e}"));
                false
            }
        }
    }

    /// Quit guard: clean docs quit immediately; dirty docs park a
    /// Save / Discard / Cancel choice in the dialog chrome (no silent
    /// autosave, no silent loss).
    pub fn request_quit(&mut self) {
        // Typed-but-uncommitted text is unsaved work: commit it so the
        // guard sees it instead of quitting over the preview.
        self.commit_text();
        if !self.dirty && !self.options.confirm_quit {
            self.should_quit = true;
            return;
        }
        self.unsaved = Some(AfterSave::Quit);
    }

    /// Menu → Load: dirty work parks a Save / Discard / Cancel choice first;
    /// clean docs open the Load dialog directly.
    pub fn open_load_dialog(&mut self) {
        // A live text session is unsaved work: commit before the gesture
        // cancel wipes its preview.
        self.commit_text();
        self.cancel_active_gesture();
        if self.dirty {
            self.unsaved = Some(AfterSave::Load);
            return;
        }
        self.open_load_dialog_now();
    }

    /// Open the Load picker without the dirty guard; the discard path has
    /// already accepted losing the current document.
    fn open_load_dialog_now(&mut self) {
        let start = self.dialog_start_dir();
        self.pending_overwrite = None;
        self.file_dialog = Some(FileDialog::new(
            DialogMode::Open,
            DialogPurpose::Load,
            start,
        ));
        self.set_status("load: pick a .oframe file");
    }

    /// Menu → New: dirty work parks a Save / Discard / Cancel choice in
    /// the dialog chrome first; clean docs blank immediately.
    pub fn new_file_request(&mut self) {
        self.commit_text();
        if self.dirty {
            self.unsaved = Some(AfterSave::New);
            return;
        }
        self.new_blank();
    }

    /// Fresh blank 80×24 canvas: unbound (save later via Save/SaveAs),
    /// clean, cursor home, no selection. Also leaves style-template mode.
    pub fn new_blank(&mut self) {
        self.doc = Document::new("untitled", 80, 24);
        self.overlay_cache.invalidate();
        self.preview_dark = self.doc.preview_dark;
        self.palette_tab = palette_tab_index(&self.doc.palette_tab);
        self.history = History::new();
        self.scratch.clear();
        self.cursor = (0, 0);
        self.viewport = (0, 0);
        self.palette_scroll = 0;
        self.file_path = None;
        self.dirty = false;
        self.template = None;
        self.pending_template = None;
        self.template_scroll = 0;
        self.template_hover = None;
        self.builder = None;
        self.pending_builder = None;
        self.sel = Sel::None;
        self.select_drag = None;
        self.marquee = None;
        self.gesture_sel = Sel::None;
        self.anchor = None;
        self.drawing = false;
        self.right_drawing = false;
        self.scroll_drag = None;
        self.set_status("new blank canvas");
    }

    /// Open the SaveAs dialog (re-bind the current document on confirm).
    /// Never clears [`Self::after_save`]: a pathless Save choice chains
    /// through here and resumes afterwards. In a style template it asks for
    /// a new style name instead.
    pub fn open_save_as_dialog(&mut self) {
        if self.builder.is_some() {
            self.builder_save_as_request();
            return;
        }
        if self.template.is_some() {
            self.template_save_as_request();
            return;
        }
        // Commit typed text before the gesture cancel clears its preview.
        self.commit_text();
        self.cancel_active_gesture();
        let start = self.dialog_start_dir();
        let mut d = FileDialog::new(DialogMode::Save, DialogPurpose::SaveAs, start);
        d.filename = self.save_dialog_filename();
        // Prefilled name edits from the end (append/trim-then-type).
        d.filename_cursor_end();
        self.file_dialog = Some(d);
        self.set_status("save as · pick a folder and name");
    }

    /// Menu → Load / dialog Load confirm: replaces the document on success,
    /// keeps the old one + status on failure. Binds the absolute path and
    /// remembers its folder for future dialogs.
    pub fn load_file_path(&mut self, path: PathBuf) -> bool {
        let abs = self.absolutize(&path);
        match omaframe::model::load_file(&abs) {
            Ok(doc) => {
                self.preview_dark = doc.preview_dark;
                self.palette_tab = palette_tab_index(&doc.palette_tab);
                self.doc = doc;
                self.overlay_cache.invalidate();
                self.file_path = Some(abs.clone());
                self.template = None;
                self.pending_template = None;
                self.template_scroll = 0;
                self.template_hover = None;
                self.builder = None;
                self.pending_builder = None;
                if let Some(parent) = abs.parent() {
                    let parent = parent.to_path_buf();
                    self.remember_dir(&parent);
                }
                self.history = History::new();
                self.scratch.clear();
                self.sel = Sel::None;
                self.select_drag = None;
                self.marquee = None;
                self.gesture_sel = Sel::None;
                self.cursor = (0, 0);
                self.viewport = (0, 0);
                self.palette_scroll = 0;
                self.dirty = false;
                self.set_status(format!("loaded {}", abs.display()));
                true
            }
            Err(e) => {
                self.set_error(format!("load failed: {e}"));
                false
            }
        }
    }

    /// Save under a new path (dialog SaveAs confirm) and bind it.
    pub fn save_as_path(&mut self, path: PathBuf) -> bool {
        let abs = self.absolutize(&path);
        self.sync_embedded_styles();
        match omaframe::model::save_file(&self.doc, &abs) {
            Ok(()) => {
                self.file_path = Some(abs.clone());
                self.mark_saved(&abs);
                true
            }
            Err(e) => {
                self.set_error(format!("save failed: {e}"));
                false
            }
        }
    }

    /// Menu → Save: normal save, or a SaveAs dialog when pathless.
    pub fn menu_save(&mut self) {
        if self.file_path.is_some() || self.template.is_some() || self.builder.is_some() {
            self.save();
        } else {
            self.open_save_as_dialog();
        }
    }

    /// Whether the overwrite guard is armed for the dialog's live target
    /// (pending path equals the confirm path). Changing the target disarms
    /// the display without touching the stored path.
    pub fn overwrite_armed(&self) -> Option<PathBuf> {
        let dlg = self.file_dialog.as_ref()?;
        if dlg.purpose != DialogPurpose::SaveAs {
            return None;
        }
        let path = dlg.confirm_path()?;
        if self.pending_overwrite.as_ref() == Some(&path) {
            Some(path)
        } else {
            None
        }
    }

    /// Unpark the intent behind the unsaved-work choice: Load re-enters
    /// the (now clean or saved) Load path, New blanks, Quit quits, and a
    /// parked style template opens its canvas.
    fn finish_after_save(&mut self, next: AfterSave) {
        match next {
            AfterSave::Load => self.open_load_dialog(),
            AfterSave::New => self.new_blank(),
            AfterSave::Quit => {
                self.should_quit = true;
            }
            AfterSave::StyleTemplate => {
                if let Some(name) = self.pending_template.take() {
                    self.open_style_template(&name);
                }
            }
            AfterSave::WidgetBuilder => {
                if let Some(start) = self.pending_builder.take() {
                    self.open_builder(start);
                }
            }
        }
    }

    /// Unsaved choice → Save: bound docs save in place; pathless docs chain
    /// through SaveAs and resume the parked intent on confirm. A style
    /// template saves its style file.
    pub fn unsaved_save(&mut self) {
        let Some(next) = self.unsaved else {
            return;
        };
        if self.builder.is_some() {
            if self.save_builder() {
                self.unsaved = None;
                self.after_save = None;
                self.finish_after_save(next);
            }
            return;
        }
        if self.template.is_some() {
            if self.save_template() {
                self.unsaved = None;
                self.after_save = None;
                self.finish_after_save(next);
            }
            return;
        }
        let Some(path) = self.file_path.clone() else {
            self.unsaved = None;
            self.after_save = Some(next);
            self.open_save_as_dialog();
            return;
        };
        match omaframe::model::save_file(&self.doc, &path) {
            Ok(()) => {
                self.mark_saved(&path);
                self.unsaved = None;
                self.after_save = None;
                self.finish_after_save(next);
            }
            Err(e) => {
                // No error row in the modal: reroute to SaveAs so the user
                // can pick a working path; `after_save` keeps the intent.
                self.unsaved = None;
                self.after_save = Some(next);
                self.open_save_as_dialog();
                // Last, so the reroute's info message cannot bury it.
                self.set_error(format!("save failed: {e}"));
            }
        }
    }

    /// Unsaved choice → Discard: run the intent. The document stays marked
    /// dirty until the replacement is installed, so cancelling a follow-up
    /// dialog cannot leave unsaved work looking clean.
    pub fn unsaved_discard(&mut self) {
        let Some(next) = self.unsaved else {
            return;
        };
        self.unsaved = None;
        self.after_save = None;
        self.pending_overwrite = None;
        self.set_status("discarded unsaved changes");
        match next {
            // Bypass the dirty guard: the discard already accepted the loss.
            AfterSave::Load => self.open_load_dialog_now(),
            other => self.finish_after_save(other),
        }
    }

    /// Unsaved choice → Cancel: stay exactly where we were.
    pub fn unsaved_cancel(&mut self) {
        self.unsaved = None;
        self.pending_template = None;
        self.pending_builder = None;
        self.set_status("cancelled");
    }

    /// Confirm the open dialog. SaveAs onto an existing file needs two
    /// consecutive confirms (overwrite guard). Success closes the dialog and
    /// resumes any parked intent; a failure stays in the dialog's error line.
    pub fn dialog_confirm(&mut self) {
        let Some(dlg) = self.file_dialog.as_ref() else {
            return;
        };
        let purpose = dlg.purpose;
        let Some(path) = dlg.confirm_path() else {
            let hint = match purpose {
                DialogPurpose::Load => "load: pick a .oframe file to open",
                _ => "save: type a file name to save",
            };
            // Inline first (there is no status line to host it); status
            // mirrors it for headless callers.
            if let Some(d) = self.file_dialog.as_mut() {
                d.error = Some(hint.to_string());
            }
            self.set_status(hint);
            return;
        };
        if purpose == DialogPurpose::SaveAs
            && path.exists()
            && self.pending_overwrite.as_ref() != Some(&path)
        {
            self.pending_overwrite = Some(path);
            self.set_status("exists · Enter again to overwrite");
            return;
        }
        self.pending_overwrite = None;
        let ok = match purpose {
            DialogPurpose::Load => self.load_file_path(path),
            DialogPurpose::SaveAs => self.save_as_path(path),
        };
        if ok {
            if let Some(dlg) = self.file_dialog.as_ref() {
                let cwd = dlg.cwd.clone();
                self.remember_dir(&cwd);
            }
            self.file_dialog = None;
            if let Some(next) = self.after_save.take() {
                self.finish_after_save(next);
            }
        } else if let Some(d) = self.file_dialog.as_mut() {
            d.error = Some(self.status_msg.clone());
        }
    }

    /// Dismiss the open dialog (no action). Also drops the overwrite arm
    /// and any chained SaveAs return — cancelling the chain cancels the
    /// whole intent, never half of it.
    pub fn dialog_cancel(&mut self) {
        self.pending_overwrite = None;
        self.after_save = None;
        self.file_dialog = None;
        self.set_status("cancelled");
    }

    pub fn dialog_move_selection(&mut self, dir: i32) {
        if let Some(d) = self.file_dialog.as_mut() {
            d.move_selection(dir);
        }
    }

    /// Wheel stepping: clamps instead of wrapping.
    pub fn dialog_move_selection_clamped(&mut self, dir: i32) {
        if let Some(d) = self.file_dialog.as_mut() {
            d.move_selection_clamped(dir);
        }
    }

    pub fn dialog_path_editing(&self) -> bool {
        self.file_dialog.as_ref().is_some_and(|d| d.path_editing())
    }

    pub fn dialog_path_begin(&mut self, append: Option<char>) {
        if let Some(d) = self.file_dialog.as_mut() {
            d.path_begin(append);
        }
    }

    pub fn dialog_path_insert(&mut self, c: char) {
        if let Some(d) = self.file_dialog.as_mut() {
            d.path_insert(c);
        }
    }

    pub fn dialog_path_backspace(&mut self) {
        if let Some(d) = self.file_dialog.as_mut() {
            d.path_backspace();
        }
    }

    pub fn dialog_path_delete(&mut self) {
        if let Some(d) = self.file_dialog.as_mut() {
            d.path_delete();
        }
    }

    pub fn dialog_path_move(&mut self, dir: i32) {
        if let Some(d) = self.file_dialog.as_mut() {
            d.path_move_cursor(dir);
        }
    }

    pub fn dialog_path_home(&mut self) {
        if let Some(d) = self.file_dialog.as_mut() {
            d.path_cursor_home();
        }
    }

    pub fn dialog_path_end(&mut self) {
        if let Some(d) = self.file_dialog.as_mut() {
            d.path_cursor_end();
        }
    }

    pub fn dialog_path_cancel(&mut self) {
        if let Some(d) = self.file_dialog.as_mut() {
            d.path_cancel();
        }
    }

    /// Resolve the edited path. True when an existing file was selected in
    /// an Open picker, so the caller confirms to load it.
    pub fn dialog_path_commit(&mut self) -> bool {
        self.file_dialog
            .as_mut()
            .is_some_and(|d| d.path_commit())
    }

    pub fn dialog_path_tab(&mut self) {
        if let Some(d) = self.file_dialog.as_mut() {
            d.path_accept_completion();
        }
    }

    pub fn dialog_type(&mut self, c: char) {
        if let Some(d) = self.file_dialog.as_mut() {
            d.type_char(c);
        }
    }

    pub fn dialog_backspace(&mut self) {
        if let Some(d) = self.file_dialog.as_mut() {
            d.backspace();
        }
    }

    pub fn dialog_delete_char(&mut self) {
        if let Some(d) = self.file_dialog.as_mut() {
            d.delete_char();
        }
    }

    pub fn dialog_cursor_move(&mut self, dir: i32) {
        if let Some(d) = self.file_dialog.as_mut() {
            d.move_filename_cursor(dir);
        }
    }

    pub fn dialog_cursor_home(&mut self) {
        if let Some(d) = self.file_dialog.as_mut() {
            d.filename_cursor_home();
        }
    }

    pub fn dialog_cursor_end(&mut self) {
        if let Some(d) = self.file_dialog.as_mut() {
            d.filename_cursor_end();
        }
    }

    /// Descend into the selected folder; a file selected in Open mode
    /// confirms immediately.
    pub fn dialog_enter(&mut self) {
        let confirm_now = match self.file_dialog.as_mut() {
            Some(d) => {
                d.enter_selected();
                d.mode == DialogMode::Open && d.confirm_path().is_some()
            }
            None => return,
        };
        if confirm_now {
            self.dialog_confirm();
        }
    }

    pub fn dialog_up(&mut self) {
        if let Some(d) = self.file_dialog.as_mut() {
            d.go_up();
        }
    }

    pub fn dialog_goto_sidebar(&mut self, i: usize) {
        let path = self
            .file_dialog
            .as_ref()
            .and_then(|d| d.sidebar.get(i))
            .map(|(_, _, p)| p.clone());
        if let Some(p) = path {
            if let Some(d) = self.file_dialog.as_mut() {
                d.goto(p);
            }
        }
    }

    pub fn dialog_make_folder(&mut self) {
        if let Some(d) = self.file_dialog.as_mut() {
            d.make_folder();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::test_support::*;

    #[test]
    fn new_file_request_parks_three_way_choice() {
        let mut app = App::new(test_doc(), None);
        app.new_file_request();
        assert_eq!(app.unsaved, None);
        assert_eq!(app.file_path, None);
        assert!(!app.dirty);
        assert_eq!(app.doc.name, "untitled");
        assert_eq!(app.cursor, (0, 0));
        app.start_stroke(2, 2, false);
        app.end_stroke();
        assert!(app.dirty);
        app.new_file_request();
        assert_eq!(app.unsaved, Some(AfterSave::New));
        assert!(app.dirty, "work kept while parked");
        assert!(app.doc.cell(2, 2).is_some());
        app.unsaved_cancel();
        assert_eq!(app.unsaved, None);
        assert!(app.dirty, "work kept after cancel");
        assert!(app.doc.cell(2, 2).is_some());
        app.new_file_request();
        app.unsaved_discard();
        assert_eq!(app.unsaved, None);
        assert_eq!(app.file_path, None);
        assert!(!app.dirty);
        assert_eq!(app.doc.cell(2, 2), None, "blanked");
        assert!(app.history.selection().is_empty());
    }

    #[test]
    fn save_as_flow_and_load_round_trip() {
        let root = tempdir("dlg-rt");
        let mut app = App::new(test_doc(), None);
        app.start_stroke(2, 3, false);
        app.update_stroke(4, 3, false);
        app.end_stroke();
        app.open_save_as_dialog();
        assert!(app.file_dialog.is_some());
        assert_eq!(
            app.file_dialog.as_ref().unwrap().purpose,
            DialogPurpose::SaveAs
        );
        app.file_dialog.as_mut().unwrap().goto(root.clone());
        app.file_dialog.as_mut().unwrap().filename.clear();
        for c in "rt.oframe".chars() {
            app.dialog_type(c);
        }
        app.dialog_confirm();
        assert!(app.file_dialog.is_none(), "dialog closes on success");
        let path = root.join("rt.oframe");
        assert_eq!(app.file_path, Some(path.clone()));
        assert!(path.exists(), "save_as writes immediately");

        // Explicit save model: a stroke marks dirty without writing.
        app.start_stroke(5, 5, false);
        app.update_stroke(6, 5, false);
        app.end_stroke();
        assert!(app.dirty, "stroke marks dirty");
        let on_disk = omaframe::model::load_file(&path).unwrap();
        assert!(on_disk.cell(5, 5).is_none(), "no autosave");
        assert!(app.save(), "explicit save writes");
        let on_disk = omaframe::model::load_file(&path).unwrap();
        assert!(on_disk.cell(5, 5).is_some());

        let mut app2 = App::new(test_doc(), None);
        app2.open_load_dialog();
        app2.file_dialog.as_mut().unwrap().goto(root.clone());
        let idx = app2
            .file_dialog
            .as_ref()
            .unwrap()
            .entries
            .iter()
            .position(|e| !e.is_dir && e.name == "rt.oframe")
            .unwrap();
        app2.file_dialog.as_mut().unwrap().selected = Some(idx);
        app2.dialog_enter();
        assert!(app2.file_dialog.is_none());
        assert_eq!(app2.file_path, Some(path.clone()));
        assert!(app2.doc.cell(2, 3).is_some());
        assert!(app2.doc.cell(5, 5).is_some());

        app2.menu_save();
        assert!(app2.file_dialog.is_none(), "bound save needs no dialog");
        let mut app3 = App::new(test_doc(), None);
        app3.open_save_as_dialog();
        app3.file_dialog.as_mut().unwrap().goto(root.clone());
        app3.file_dialog.as_mut().unwrap().filename.clear();
        app3.dialog_confirm();
        assert!(app3.file_dialog.is_some(), "empty confirm stays open");
        assert!(app3.status_msg.starts_with("save:"));
        app3.dialog_cancel();
        assert!(app3.file_dialog.is_none());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn strokes_mark_dirty_without_autosave() {
        let root = tempdir("autosave");
        let path = root.join("a.oframe");
        let mut app = App::new(test_doc(), Some(path.clone()));
        assert!(!path.exists());
        app.start_stroke(1, 1, false);
        app.update_stroke(2, 1, false);
        app.end_stroke();
        assert!(app.dirty, "stroke marks dirty");
        assert!(!path.exists(), "no autosave on commit");
        app.undo();
        assert!(app.dirty);
        assert!(!path.exists());
        app.redo();
        assert!(!path.exists());
        assert!(app.save());
        assert!(!app.dirty);
        let doc = omaframe::model::load_file(&path).unwrap();
        assert!(doc.cell(1, 1).is_some());
        assert!(doc.cell(2, 1).is_some());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn dialog_open_cancels_active_drag() {
        let mut app = App::new(test_doc(), None);
        app.set_tool(Tool::Pencil);
        app.start_stroke(1, 1, false);
        app.update_stroke(3, 3, false);
        assert!(app.drawing);
        app.open_save_as_dialog();
        assert!(!app.drawing, "drag cancelled");
        assert!(app.select_drag.is_none());
        assert!(app.scratch.is_empty());
        assert!(app.anchor.is_none());
    }
}
