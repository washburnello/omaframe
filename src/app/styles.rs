//! Widget styles: the user library, the stamp/picker style, the inline
//! duplicate/rename editor, and the document-level embed/refresh actions.

use std::time::Instant;

use omaframe::model::Sel;
use omaframe::widgets::{self, style, Style, StyleLibrary};

use super::{App, DELETE_ARM_TIMEOUT_MS};

/// Inline style-name edit: duplicate or rename, with the style it started
/// from and the live buffer (same interaction as a layer rename).
#[derive(Clone, Debug)]
pub struct StyleNameEdit {
    pub kind: StyleEditKind,
    pub source: String,
    pub buffer: String,
    /// Commit writes the open style template under this name (template
    /// "Save As") instead of copying a style.
    pub template_save: bool,
    /// Commit opens the new style's template (editing the built-in style
    /// duplicates first, then edits the copy).
    pub then_edit: bool,
    /// The buffer still holds the suggested name: the first keystroke
    /// replaces it instead of appending.
    pub suggested: bool,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum StyleEditKind {
    Duplicate,
    Rename,
}

impl App {
    /// Rescan the style library. `report` surfaces bad files on the status
    /// line; startup loads silently.
    pub fn reload_styles(&mut self, report: bool) {
        let library = StyleLibrary::load();
        self.styles = library;
        self.style_generation = self.style_generation.wrapping_add(1);
        if report {
            if let Some(err) = self.styles.errors.first() {
                let more = self.styles.errors.len().saturating_sub(1);
                let suffix = if more > 0 {
                    format!(" (+{more} more)")
                } else {
                    String::new()
                };
                self.set_error(format!("style library: {err}{suffix}"));
            }
        }
    }

    /// Built-in first, then library styles A–Z.
    pub fn style_names(&self) -> Vec<String> {
        let mut names = vec![widgets::BUILTIN_STYLE.to_string()];
        names.extend(self.styles.names().map(str::to_string));
        names
    }

    /// Style names an instance may take: built-in, library, then any styles
    /// the document itself embeds.
    pub fn widget_style_names(&self) -> Vec<String> {
        let mut names = self.style_names();
        for name in self.doc.styles.keys() {
            if !names.iter().any(|n| n == name) {
                names.push(name.clone());
            }
        }
        names
    }

    /// Resolved style for a name at the picker/render boundary (embedded,
    /// library, built-in).
    pub fn style_for_name(&self, name: &str) -> &Style {
        self.style_source().resolve(name)
    }

    pub fn style_source(&self) -> widgets::StyleSource<'_> {
        widgets::StyleSource {
            embedded: &self.doc.styles,
            library: Some(&self.styles),
        }
    }

    /// The style new stamps and panel previews use.
    pub fn current_style(&self) -> &Style {
        self.style_for_name(&self.widget_style)
    }

    /// Cycle the picker style (reloading the library first, like opening it).
    pub fn cycle_widget_style(&mut self, dir: i32) {
        if self.builder.is_some() {
            self.set_status("widget builder · the panel cycles the target style");
            return;
        }
        if self.template.is_some() {
            self.set_status("style template · Save writes the style");
            return;
        }
        self.reload_styles(true);
        let names = self.style_names();
        if names.is_empty() {
            return;
        }
        let cur = names
            .iter()
            .position(|n| n == &self.widget_style)
            .map_or(0, |i| i as i32);
        let next = (cur + dir).rem_euclid(names.len() as i32) as usize;
        self.widget_style = names[next].clone();
        if self.styles.errors.is_empty() {
            self.set_status(format!(
                "widget style '{}' · {} widgets",
                self.widget_style,
                widgets::kinds().len()
            ));
        }
    }

    /// Copy a style definition into the document so a save can embed it.
    pub(super) fn embed_style_for(&mut self, name: &str) {
        if name == widgets::BUILTIN_STYLE || self.doc.styles.contains_key(name) {
            return;
        }
        if let Some(style) = self.styles.get(name) {
            self.doc.styles.insert(name.to_string(), style.clone());
        }
    }

    /// Ensure every non-built-in instance style has an embedded definition
    /// in the document before it is written to disk.
    pub fn sync_embedded_styles(&mut self) {
        let names: Vec<String> = self
            .doc
            .nodes
            .iter()
            .filter_map(|n| n.widget_body())
            .map(|w| w.style_set.clone())
            .filter(|n| n != widgets::BUILTIN_STYLE)
            .collect();
        for name in names {
            self.embed_style_for(&name);
        }
    }

    /// Replace embedded copies with the library versions. One undo entry.
    pub fn update_styles_from_library(&mut self) {
        self.reload_styles(true);
        let updates: Vec<(String, Style)> = self
            .doc
            .styles
            .keys()
            .filter_map(|name| self.styles.get(name).map(|s| (name.clone(), s.clone())))
            .collect();
        if updates.is_empty() {
            self.set_status("no embedded widget style matches the library");
            return;
        }
        let before = self.doc.styles.clone();
        let mut changed = 0;
        for (name, style) in updates {
            if self.doc.styles.get(&name) != Some(&style) {
                self.doc.styles.insert(name, style);
                changed += 1;
            }
        }
        if changed == 0 {
            self.set_status("embedded widget styles are up to date");
            return;
        }
        self.history
            .commit_styles(before, self.sel.clone());
        self.dirty = true;
        self.set_status(format!("updated {changed} widget style(s) from the library"));
    }

    // -----------------------------------------------------------------------
    // Inline duplicate / rename editor
    // -----------------------------------------------------------------------

    pub fn style_edit_active(&self) -> bool {
        self.style_edit.is_some()
    }

    pub(super) fn start_style_edit(&mut self, kind: StyleEditKind, source: String, buffer: String) {
        self.commit_inspector_edit();
        self.set_sel(Sel::None);
        self.widgets_search_focused = false;
        self.style_edit = Some(StyleNameEdit {
            kind,
            source,
            buffer,
            template_save: false,
            then_edit: false,
            suggested: true,
        });
    }

    pub fn duplicate_style_request(&mut self) {
        if self.style_edit.is_some() {
            return;
        }
        let source = self.widget_style.clone();
        let mut buffer = format!("{source}_copy");
        if buffer.len() > 32 {
            buffer.truncate(32);
        }
        self.start_style_edit(StyleEditKind::Duplicate, source, buffer);
        self.set_status("duplicate style · type a name · Enter creates · Esc cancels");
    }

    pub fn rename_style_request(&mut self) {
        if self.style_edit.is_some() {
            return;
        }
        let name = self.widget_style.clone();
        if name == widgets::BUILTIN_STYLE {
            self.set_error("the built-in style cannot be renamed");
            return;
        }
        if !self.styles.contains(&name) {
            self.set_error(format!("style '{name}' is not in the library"));
            return;
        }
        self.start_style_edit(StyleEditKind::Rename, name.clone(), name);
        self.set_status("rename style · type a name · Enter renames · Esc cancels");
    }

    pub fn style_edit_push(&mut self, c: char) {
        if let Some(edit) = self.style_edit.as_mut() {
            if c.is_control() {
                return;
            }
            if std::mem::take(&mut edit.suggested) {
                edit.buffer.clear();
            }
            if edit.buffer.len() < 32 {
                edit.buffer.push(c);
            }
        }
    }

    pub fn style_edit_pop(&mut self) {
        if let Some(edit) = self.style_edit.as_mut() {
            if std::mem::take(&mut edit.suggested) {
                edit.buffer.clear();
            } else {
                edit.buffer.pop();
            }
        }
    }

    pub fn cancel_style_edit(&mut self) {
        self.style_edit = None;
        self.set_status("style edit cancelled");
    }

    /// Commit the inline editor. Bad names keep the editor open so the user
    /// can fix them instead of losing the typed name.
    pub fn commit_style_edit(&mut self) -> bool {
        let Some(edit) = self.style_edit.take() else {
            return false;
        };
        let name = edit.buffer.trim().to_string();
        if !style::valid_style_name(&name) {
            self.style_edit = Some(StyleNameEdit { buffer: name, ..edit });
            self.set_error("style name: use letters, digits, - and _ (not 'omarchy')");
            return false;
        }
        if name != edit.source
            && (self.styles.contains(&name) || self.doc.styles.contains_key(&name))
        {
            self.set_error(format!("style '{name}' already exists"));
            self.style_edit = Some(StyleNameEdit { buffer: name, ..edit });
            return false;
        }
        if edit.template_save {
            return self.commit_template_save_as(&edit, &name);
        }
        match edit.kind {
            StyleEditKind::Duplicate => {
                let mut copy = self.style_for_name(&edit.source).clone();
                copy.name = name.clone();
                match style::write_style(&copy) {
                    Ok(path) => {
                        self.reload_styles(false);
                        self.widget_style = name.clone();
                        self.set_status(format!("duplicated style as '{name}' ({})", path.display()));
                        if self.builder.as_ref().is_some_and(|b| b.pending_style_save) {
                            if let Some(b) = self.builder.as_mut() {
                                b.style = name.clone();
                            }
                            self.save_builder();
                        } else if edit.then_edit {
                            self.edit_style_request(&name);
                        }
                    }
                    Err(e) => {
                        self.style_edit = Some(StyleNameEdit { buffer: name, ..edit });
                        self.set_error(format!("duplicate style failed: {e}"));
                        return false;
                    }
                }
            }
            StyleEditKind::Rename => {
                let Some(original) = self.styles.get(&edit.source).cloned() else {
                    self.set_error(format!("style '{}' is not in the library", edit.source));
                    return false;
                };
                match style::rename_style(&original, &name) {
                    Ok(_) => {
                        self.reload_styles(false);
                        self.rename_style_in_document(&edit.source, &name);
                        self.widget_style = name.clone();
                        self.set_status(format!("renamed style to '{name}'"));
                    }
                    Err(e) => {
                        self.style_edit =
                            Some(StyleNameEdit { buffer: name, ..edit });
                        self.set_error(format!("rename style failed: {e}"));
                        return false;
                    }
                }
            }
        }
        true
    }

    /// Follow a library rename with the instances and embedded copy that
    /// already used the old name. One undo entry for the widget relabel.
    fn rename_style_in_document(&mut self, old: &str, new: &str) {
        let before = self.doc.nodes.clone();
        let mut changed = false;
        for widget in &mut self.doc.nodes {
            if widget.style_set() == old && widget.set_style_set(new) {
                changed = true;
            }
        }
        if let Some(style) = self.doc.styles.get(old).cloned() {
            // Keep the old embedded copy: undo restores the old name and it
            // must still resolve even though the library file was renamed.
            let mut renamed = style;
            renamed.name = new.to_string();
            self.doc.styles.insert(new.to_string(), renamed);
        }
        if changed {
            self.history
                .commit_multi(
                    &mut self.doc,
                    &[],
                    self.sel.clone(),
                    Some(before),
                    self.frame,
                );
            self.dirty = true;
        }
    }

    /// Two-step delete (same arm timeout as layer delete). The built-in
    /// style is never deletable.
    pub fn delete_style_request(&mut self, name: &str) {
        if name == widgets::BUILTIN_STYLE {
            self.set_error("the built-in style cannot be deleted");
            return;
        }
        if !self.styles.contains(name) {
            self.set_error(format!("style '{name}' is not in the library"));
            return;
        }
        let armed = self.pending_delete_style.as_ref().is_some_and(|(n, at)| {
            n == name && at.elapsed().as_millis() < DELETE_ARM_TIMEOUT_MS
        });
        if !armed {
            self.pending_delete_style = Some((name.to_string(), Instant::now()));
            self.set_status(format!("delete style '{name}' · repeat to confirm"));
            return;
        }
        self.pending_delete_style = None;
        match style::remove_style_file(name) {
            Ok(path) => {
                self.reload_styles(false);
                if self.widget_style == name {
                    self.widget_style = widgets::BUILTIN_STYLE.to_string();
                }
                self.refresh_browser_styles();
                self.set_status(format!("deleted style '{name}' ({})", path.display()));
            }
            Err(e) => self.set_error(format!("delete style failed: {e}")),
        }
    }

    /// Rebuild the open browser's style snapshot after a library change.
    fn refresh_browser_styles(&mut self) {
        if self.browser.is_none() {
            return;
        }
        let names = self.style_names();
        if let Some(b) = self.browser.as_mut() {
            b.style_sel = b.style_sel.min(names.len().saturating_sub(1));
            b.styles = names;
        }
    }

    /// True while a delete is armed for `name` (browser render hint).
    pub fn style_delete_armed(&self, name: &str) -> bool {
        self.pending_delete_style.as_ref().is_some_and(|(n, at)| {
            n == name && at.elapsed().as_millis() < DELETE_ARM_TIMEOUT_MS
        })
    }

    /// Cycle one instance's style (inspector enum row). One undo entry.
    pub fn cycle_instance_style(&mut self, id: u32, dir: i32) {
        let names = self.widget_style_names();
        if names.is_empty() {
            return;
        }
        let current = self
            .doc
            .node(id)
            .map(|w| w.style_set().to_string())
            .unwrap_or_default();
        let idx = names
            .iter()
            .position(|n| *n == current)
            .map_or(0, |i| i as i32);
        let next = (idx + dir).rem_euclid(names.len() as i32) as usize;
        let name = names[next].clone();
        if self.widget_edit(id, |w| w.style_set = name.clone()) {
            self.embed_style_for(&name);
        }
    }
}
