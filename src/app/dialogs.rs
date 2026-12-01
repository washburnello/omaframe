//! File lifecycle state machine: save, load, new and quit, the unsaved-work
//! choice, the overwrite guard and every `dialog_*` delegate to `FileDialog`.

use std::time::SystemTime;

use omaframe::model::ModelError;

use super::*;
use crate::app::files::io_text;

/// One-step next-step advice for a failed write, keyed off the I/O kind.
fn write_error(path: &std::path::Path, e: &ModelError) -> String {
    let detail = match e {
        ModelError::Io(io) => io_text(io),
        _ => "not written as a valid .oframe file",
    };
    format!(
        "can't write {} ({detail}) · use Save as",
        App::short_path(path)
    )
}

/// One-step next-step advice for a failed read.
fn load_error(path: &std::path::Path, e: &ModelError) -> String {
    let detail = match e {
        ModelError::Io(io) => io_text(io),
        ModelError::Json(_) => "not valid .oframe JSON",
        _ => "not a valid .oframe file",
    };
    format!(
        "can't open {} ({detail}) · pick another file",
        App::short_path(path)
    )
}

impl App {
    /// Mark `path` saved: clean, remember it (folder + recent), report it.
    fn mark_saved(&mut self, path: &std::path::Path) {
        self.dirty = false;
        let abs = self.absolutize(path);
        self.saved_at = Some(SystemTime::now());
        if let Some(parent) = abs.parent() {
            let parent = parent.to_path_buf();
            self.remember_dir(&parent);
        }
        self.record_recent(&abs);
        self.set_status(format!("saved {}", Self::short_path(&abs)));
    }

    /// Explicit save: writes to the bound path, or opens a SaveAs dialog
    /// when pathless (returns false in that case). A write failure keeps the
    /// work dirty and offers Save As with the reason inline.
    pub fn save(&mut self) -> bool {
        if self.builder.is_some() {
            return self.save_builder();
        }
        if self.template.is_some() {
            return self.save_template();
        }
        let Some(path) = self.file_path.clone() else {
            self.open_save_as_dialog();
            self.set_error("not saved yet · pick a folder and a name");
            return false;
        };
        self.sync_embedded_styles();
        match omaframe::model::save_file(&self.doc, &path) {
            Ok(()) => {
                self.mark_saved(&path);
                true
            }
            Err(e) => {
                let msg = write_error(&path, &e);
                self.open_save_as_dialog_with_error(Some(msg.clone()));
                self.set_error(msg);
                false
            }
        }
    }

    /// Quit guard: clean docs quit immediately (or confirm, per options);
    /// dirty docs park a Save / Don't save / Cancel choice (no silent
    /// autosave, no silent loss).
    pub fn request_quit(&mut self) {
        // Typed-but-uncommitted text is unsaved work: commit it so the
        // guard sees it instead of quitting over the preview.
        self.commit_text();
        self.title_cancel();
        if !self.dirty && !self.options.confirm_quit {
            self.should_quit = true;
            return;
        }
        self.unsaved = Some(AfterSave::Quit);
    }

    /// Menu → Open: dirty work parks the unsaved choice first; clean docs
    /// open the picker directly.
    pub fn open_load_dialog(&mut self) {
        // A live text session is unsaved work: commit before the gesture
        // cancel wipes its preview.
        self.commit_text();
        self.cancel_active_gesture();
        self.title_cancel();
        if self.dirty {
            self.unsaved = Some(AfterSave::Load);
            return;
        }
        self.open_load_dialog_now();
    }

    /// Open the picker without the dirty guard; the discard path has already
    /// accepted losing the current document.
    fn open_load_dialog_now(&mut self) {
        let start = self.dialog_start_dir();
        self.file_dialog = Some(FileDialog::new(
            DialogMode::Open,
            DialogPurpose::Load,
            start,
            self.dialog_recent(),
        ));
        self.set_status("open · double-click a file");
    }

    /// Menu → New: dirty work parks the unsaved choice first; clean docs
    /// blank immediately.
    pub fn new_file_request(&mut self) {
        self.commit_text();
        self.title_cancel();
        if self.dirty {
            self.unsaved = Some(AfterSave::New);
            return;
        }
        self.new_blank();
    }

    /// Fresh blank canvas at the size and preview the Options ask for:
    /// unbound (save later via Save/SaveAs), clean, cursor home, no
    /// selection. Also leaves style-template mode.
    pub fn new_blank(&mut self) {
        self.doc = Document::new(
            "untitled",
            self.options.new_file_w as u32,
            self.options.new_file_h as u32,
        );
        self.doc.preview_dark = self.options.new_preview_dark;
        self.frame = 0;
        self.sync_timeline();
        self.overlay_cache.invalidate();
        self.preview_dark = self.doc.preview_dark;
        self.palette_tab = palette_tab_index(&self.doc.palette_tab);
        self.history = History::new();
        self.scratch.clear();
        self.cursor = (0, 0);
        self.viewport = (0, 0);
        self.palette_scroll = 0;
        self.file_path = None;
        self.saved_at = None;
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
        self.open_save_as_dialog_with_error(None);
    }

    fn open_save_as_dialog_with_error(&mut self, error: Option<String>) {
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
        self.title_cancel();
        let start = self.dialog_start_dir();
        let mut d = FileDialog::new(
            DialogMode::Save,
            DialogPurpose::SaveAs,
            start,
            self.dialog_recent(),
        );
        let name = self.save_dialog_filename();
        d.set_target(&name);
        // The field owns the keyboard on open, stem selected: the first
        // keystroke replaces the suggestion instead of appending to it.
        d.focused = true;
        if matches!(self.file_path, Some(ref p) if p.exists()) {
            d.selected = d
                .entries
                .iter()
                .position(|e| !e.is_dir && e.name == name);
        }
        d.error = error;
        self.file_dialog = Some(d);
        self.set_status("save as · shown path is what gets written");
    }

    /// Open picker confirm / menu Open: replaces the document on success,
    /// keeps the old one + status on failure. Binds the absolute path and
    /// remembers it.
    pub fn load_file_path(&mut self, path: PathBuf) -> bool {
        let abs = self.absolutize(&path);
        match omaframe::model::load_file(&abs) {
            Ok(doc) => {
                self.preview_dark = doc.preview_dark;
                self.palette_tab = palette_tab_index(&doc.palette_tab);
                self.doc = doc;
                self.sync_timeline();
                self.overlay_cache.invalidate();
                self.file_path = Some(abs.clone());
                self.saved_at = std::fs::metadata(&abs).ok().and_then(|m| m.modified().ok());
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
                self.record_recent(&abs);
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
                self.set_status(format!("opened {}", Self::short_path(&abs)));
                true
            }
            Err(e) => {
                self.set_error(load_error(&abs, &e));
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
                self.set_error(write_error(&abs, &e));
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
    /// (the arm is tied to the field epoch, so any edit disarms it).
    pub fn overwrite_armed(&self) -> Option<PathBuf> {
        let dlg = self.file_dialog.as_ref()?;
        if dlg.purpose != DialogPurpose::SaveAs {
            return None;
        }
        dlg.overwrite_armed()
    }

    /// Unpark the intent behind the unsaved-work choice.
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
    /// through SaveAs and resume the parked intent on confirm. A failed save
    /// chains to SaveAs with the reason inline, keeping the intent.
    pub fn unsaved_save(&mut self) {
        let Some(next) = self.unsaved.take() else {
            return;
        };
        self.after_discard = None;
        self.after_save = Some(next);
        let ok = if self.builder.is_some() {
            self.save_builder()
        } else if self.template.is_some() {
            self.save_template()
        } else if let Some(path) = self.file_path.clone() {
            self.sync_embedded_styles();
            match omaframe::model::save_file(&self.doc, &path) {
                Ok(()) => {
                    self.mark_saved(&path);
                    true
                }
                Err(e) => {
                    let msg = write_error(&path, &e);
                    self.open_save_as_dialog_with_error(Some(msg.clone()));
                    self.set_error(msg);
                    false
                }
            }
        } else {
            self.open_save_as_dialog();
            false
        };
        if ok {
            self.after_save = None;
            self.finish_after_save(next);
        }
    }

    /// Unsaved choice → Don't save: run the intent. Nothing is reported as
    /// discarded until the replacement actually happens; a cancelled picker
    /// keeps the work.
    pub fn unsaved_discard(&mut self) {
        let Some(next) = self.unsaved.take() else {
            return;
        };
        self.after_save = None;
        match next {
            AfterSave::Load => {
                self.after_discard = Some(next);
                self.open_load_dialog_now();
            }
            // New blanks the canvas right away, which is the report.
            AfterSave::New => self.new_blank(),
            AfterSave::Quit => self.should_quit = true,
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

    /// The unsaved modal's primary button: Save when dirty, Quit when the
    /// doc is clean and only the quit confirmation is up.
    pub fn unsaved_primary(&mut self) {
        if self.dirty {
            self.unsaved_save();
        } else {
            self.unsaved = None;
            self.should_quit = true;
        }
    }

    /// The unsaved modal's middle button (`Don't save`).
    pub fn unsaved_secondary(&mut self) {
        if self.dirty {
            self.unsaved_discard();
        }
    }

    /// Title of the open picker: the verb, chained intent included.
    pub fn dialog_title(&self) -> String {
        let Some(dlg) = self.file_dialog.as_ref() else {
            return String::new();
        };
        match dlg.purpose {
            DialogPurpose::Load => "Open".to_string(),
            DialogPurpose::ImportCast => "Import cast".to_string(),
            DialogPurpose::SaveAs => match self.after_save {
                Some(AfterSave::Quit) => "Save and quit".to_string(),
                Some(AfterSave::Load) => "Save and open…".to_string(),
                Some(AfterSave::New) => "Save and new".to_string(),
                _ => "Save as".to_string(),
            },
        }
    }

    /// Subject of the unsaved modal: the file (or mode) the choice is about.
    pub fn unsaved_subject(&self) -> String {
        if let Some(builder) = &self.builder {
            return format!("widget {}", builder.name);
        }
        if let Some(template) = &self.template {
            return format!("style {}", template.style);
        }
        match &self.file_path {
            Some(p) => p
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| "this file".to_string()),
            None => "untitled".to_string(),
        }
    }

    /// Line under the subject: the pending action, named.
    pub fn unsaved_action(&self) -> &'static str {
        match self.unsaved {
            Some(AfterSave::Load) => "Open another file?",
            Some(AfterSave::New) => "Start a new file?",
            Some(AfterSave::StyleTemplate) => "Open another style?",
            Some(AfterSave::WidgetBuilder) => "Open another widget?",
            _ => "Quit omaframe?",
        }
    }

    /// Confirm the open dialog. Save-as onto an existing file needs two
    /// consecutive confirms (overwrite guard, armed to the exact path).
    /// Success closes the dialog and resumes any parked intent; a failure
    /// stays in the dialog's error line with the typed path intact.
    pub fn dialog_confirm(&mut self) {
        let Some(dlg) = self.file_dialog.as_ref() else {
            return;
        };
        let purpose = dlg.purpose;
        let target = match dlg.target() {
            Ok(path) => path,
            Err(msg) => {
                if let Some(d) = self.file_dialog.as_mut() {
                    d.error = Some(msg.clone());
                }
                self.set_error(msg);
                return;
            }
        };
        if purpose == DialogPurpose::SaveAs && target.exists() {
            let armed = self
                .file_dialog
                .as_ref()
                .and_then(|d| d.overwrite_armed());
            if armed.as_ref() != Some(&target) {
                if let Some(d) = self.file_dialog.as_mut() {
                    d.arm_overwrite();
                }
                self.set_status(format!(
                    "{} exists · click Overwrite again",
                    Self::short_path(&target)
                ));
                return;
            }
        }
        if let Some(d) = self.file_dialog.as_mut() {
            d.overwrite = None;
        }
        let ok = match purpose {
            DialogPurpose::Load => self.load_file_path(target.clone()),
            DialogPurpose::SaveAs => self.save_as_path(target.clone()),
            DialogPurpose::ImportCast => match self.cast_start(&target) {
                Some(start) => {
                    // Close first: opening the builder (or its unsaved guard)
                    // must not render under a live picker.
                    self.file_dialog = None;
                    if let Some(parent) = target.parent() {
                        let parent = parent.to_path_buf();
                        self.remember_dir(&parent);
                    }
                    self.open_cast_builder(start, &target);
                    true
                }
                None => false,
            },
        };
        if ok {
            if let Some(dlg) = self.file_dialog.as_ref() {
                let cwd = dlg.cwd.clone();
                self.remember_dir(&cwd);
            }
            self.file_dialog = None;
            let next = self.after_save.take();
            self.after_discard = None;
            if let Some(next) = next {
                self.finish_after_save(next);
            }
        } else if let Some(d) = self.file_dialog.as_mut() {
            d.error = Some(self.status_msg.clone());
        }
    }

    /// Dismiss the open dialog (no action). Cancelling a chain cancels the
    /// whole intent and says so truthfully.
    pub fn dialog_cancel(&mut self) {
        self.file_dialog = None;
        let saved = self.after_save.take();
        let discarded = self.after_discard.take();
        let msg = match (saved, discarded) {
            (Some(AfterSave::Quit), _) => "quit cancelled · nothing saved".to_string(),
            (Some(AfterSave::Load), _) => "open cancelled · nothing saved".to_string(),
            (Some(AfterSave::New), _) => "new cancelled · nothing saved".to_string(),
            (Some(_), _) => "cancelled · nothing saved".to_string(),
            (None, Some(AfterSave::Load)) => "open cancelled · changes kept".to_string(),
            _ => "cancelled".to_string(),
        };
        self.set_status(msg);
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

    /// The picker field (or the new-folder name row) owns the keyboard.
    pub fn dialog_path_editing(&self) -> bool {
        self.file_dialog
            .as_ref()
            .is_some_and(|d| d.editing() || d.new_folder.is_some())
    }

    pub fn dialog_focus(&mut self, at: Option<usize>) {
        if let Some(d) = self.file_dialog.as_mut() {
            d.new_folder = None;
            d.begin_edit(at);
        }
    }

    pub fn dialog_blur(&mut self) {
        if let Some(d) = self.file_dialog.as_mut() {
            d.blur();
        }
    }

    /// Insert into whichever inline editor in the picker has focus.
    pub fn dialog_path_insert(&mut self, c: char) {
        if let Some(d) = self.file_dialog.as_mut() {
            if d.new_folder.is_some() {
                d.new_folder_push(c);
            } else {
                d.insert(c);
            }
        }
    }

    /// Save-mode typing: same single field, no separate filename box.
    pub fn dialog_type(&mut self, c: char) {
        self.dialog_path_insert(c);
    }

    pub fn dialog_backspace(&mut self) {
        if let Some(d) = self.file_dialog.as_mut() {
            if d.new_folder.is_some() {
                d.new_folder_pop();
            } else {
                d.backspace();
            }
        }
    }

    pub fn dialog_delete(&mut self) {
        if let Some(d) = self.file_dialog.as_mut() {
            d.delete();
        }
    }

    pub fn dialog_cursor_move(&mut self, dir: i32) {
        if let Some(d) = self.file_dialog.as_mut() {
            if d.new_folder.is_some() {
                d.new_folder_move(dir);
            } else {
                d.move_cursor(dir);
            }
        }
    }

    /// Enter in the picker: resolve the field. A folder navigates; a usable
    /// file/name confirms.
    pub fn dialog_path_enter(&mut self) {
        let Some(d) = self.file_dialog.as_ref() else {
            return;
        };
        if d.new_folder.is_some() {
            if let Some(d) = self.file_dialog.as_mut() {
                d.new_folder_commit();
            }
            return;
        }
        let resolved = d.resolved_path();
        if resolved.is_dir() {
            if let Some(d) = self.file_dialog.as_mut() {
                d.goto(resolved);
            }
            return;
        }
        self.dialog_confirm();
    }

    /// Single click on a list row: select it and adopt its path.
    pub fn dialog_click_row(&mut self, idx: usize) {
        if let Some(d) = self.file_dialog.as_mut() {
            d.click_row(idx);
        }
    }

    /// Report whether this press is a real double-click on `idx` (render and
    /// event code share the dialog latch).
    pub fn dialog_row_press(&mut self, idx: usize) -> bool {
        self.file_dialog
            .as_mut()
            .is_some_and(|d| d.row_press(idx))
    }

    pub fn dialog_goto_sidebar(&mut self, i: usize) {
        if let Some(d) = self.file_dialog.as_mut() {
            d.goto_place(i);
        }
    }

    pub fn dialog_begin_new_folder(&mut self) {
        if let Some(d) = self.file_dialog.as_mut() {
            d.begin_new_folder();
        }
    }

    pub fn dialog_new_folder_cancel(&mut self) {
        if let Some(d) = self.file_dialog.as_mut() {
            d.new_folder_cancel();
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
        app.file_dialog.as_mut().unwrap().set_target("rt.oframe");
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
        app2.dialog_click_row(idx);
        app2.dialog_path_enter();
        assert!(app2.file_dialog.is_none());
        assert_eq!(app2.file_path, Some(path.clone()));
        assert!(app2.doc.cell(2, 3).is_some());
        assert!(app2.doc.cell(5, 5).is_some());

        app2.menu_save();
        assert!(app2.file_dialog.is_none(), "bound save needs no dialog");
        let mut app3 = App::new(test_doc(), None);
        app3.open_save_as_dialog();
        app3.file_dialog.as_mut().unwrap().goto(root.clone());
        app3.file_dialog.as_mut().unwrap().path = String::new();
        app3.dialog_confirm();
        assert!(app3.file_dialog.is_some(), "empty confirm stays open");
        assert!(app3.status_msg.contains("type a path"));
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
