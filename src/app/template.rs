//! Style-template mode: opening a style's canvas, the slot-panel readouts,
//! and saving an edited template back into the style library.
//!
//! A style is a group of widgets: opening one lays every kind out at its
//! standard size as plain paint, so the normal drawing tools can edit it.
//! Save reads the sample cells back through the in-memory provenance map and
//! writes an overrides-only `<name>.json`; the `.oframe` document the canvas
//! shows is never written.

use omaframe::model::{Cel, Document, History, Layer, NamedLayer, Sel};
use omaframe::widgets::template;
use omaframe::widgets::{self, style};

use super::{AfterSave, App, StyleEditKind, StyleNameEdit};

/// Result of reading one template back: warnings plus the text-edit count.
pub(super) struct TemplateSaved {
    pub warnings: Vec<String>,
    pub text_edits: usize,
}

impl App {
    /// Command palette / browser "edit style": open `name` as a template,
    /// replacing the current document through the unsaved-work guard. The
    /// built-in style is read-only, so it asks for a copy's name first.
    pub fn edit_style_request(&mut self, name: &str) {
        let name = name.trim();
        if name.is_empty() {
            self.set_error("edit style · no style selected");
            return;
        }
        if let Some(current) = self.template.as_ref().map(|t| t.style.clone()) {
            if current == name {
                self.set_status(format!("already editing style '{name}'"));
                return;
            }
            if self.dirty {
                self.set_error(
                    "template has unsaved edits · Save writes the style",
                );
                return;
            }
        }
        if name == widgets::BUILTIN_STYLE {
            let mut buffer = format!("{name}_copy");
            if buffer.len() > 32 {
                buffer.truncate(32);
            }
            self.start_style_edit(StyleEditKind::Duplicate, name.to_string(), buffer);
            if let Some(edit) = self.style_edit.as_mut() {
                edit.then_edit = true;
            }
            self.set_status(
                "the built-in style is read-only · name the copy to edit · Enter creates · Esc cancels",
            );
            return;
        }
        if self.dirty {
            self.pending_template = Some(name.to_string());
            self.unsaved = Some(AfterSave::StyleTemplate);
            return;
        }
        self.open_style_template(name);
    }

    /// Build and install the template document for `name`. No unsaved guard:
    /// callers have already settled it.
    pub(super) fn open_style_template(&mut self, name: &str) {
        let style = self.style_for_name(name).clone();
        let built = template::build(&style);
        let mut art = Layer::new();
        for ((x, y), cell) in built.art {
            art.set(x, y, cell);
        }
        let mut labels = Layer::new();
        for ((x, y), cell) in built.labels {
            labels.set(x, y, cell);
        }
        let mut doc = Document::new(
            format!("style {name}"),
            built.template.width.max(1) as u32,
            built.template.height.max(1) as u32,
        );
        doc.layers = vec![
            NamedLayer {
                name: template::TEMPLATE_LAYER.to_string(),
                visible: true,
                cels: vec![Cel::Own(art)],
            },
            NamedLayer {
                name: template::LABELS_LAYER.to_string(),
                visible: true,
                cels: vec![Cel::Own(labels)],
            },
        ];
        doc.set_active(0);
        doc.nodes.clear();
        doc.styles.clear();
        self.preview_dark = doc.preview_dark;
        self.palette_tab = super::palette_tab_index(&doc.palette_tab);
        self.doc = doc;
        self.frame = 0;
        self.sync_timeline();
        self.overlay_cache.invalidate();
        self.history = History::new();
        self.scratch.clear();
        self.cursor = (0, 0);
        self.viewport = (0, 0);
        self.palette_scroll = 0;
        self.layers_scroll = 0;
        self.file_path = None;
        self.dirty = false;
        self.sel = Sel::None;
        self.select_drag = None;
        self.marquee = None;
        self.gesture_sel = Sel::None;
        self.anchor = None;
        self.drawing = false;
        self.right_drawing = false;
        self.scroll_drag = None;
        self.pending_widget = None;
        self.template_scroll = 0;
        self.template_hover = None;
        self.template = Some(built.template);
        self.set_status(format!(
            "editing style '{name}' · draw with the normal tools · Save writes the style"
        ));
    }

    /// Menu Save in template mode: read the template back and write
    /// the style file. Returns false on a write failure.
    pub fn save_template(&mut self) -> bool {
        let Some(name) = self.template.as_ref().map(|t| t.style.clone()) else {
            return false;
        };
        match self.write_template(&name) {
            Ok(saved) => {
                self.finish_template_save(&name, saved);
                true
            }
            Err(e) => {
                self.set_error(format!("save style failed: {e}"));
                false
            }
        }
    }

    /// Template Save As: write the style under a new name.
    pub fn template_save_as_request(&mut self) {
        let Some(current) = self.template.as_ref().map(|t| t.style.clone()) else {
            return;
        };
        let mut buffer = format!("{current}_copy");
        if buffer.len() > 32 {
            buffer.truncate(32);
        }
        self.start_style_edit(StyleEditKind::Duplicate, current, buffer);
        if let Some(edit) = self.style_edit.as_mut() {
            edit.template_save = true;
        }
        self.set_status("save style as · type a new name · Enter writes the style · Esc cancels");
    }

    /// Read the template layer back and write `<name>.json` (overwriting the
    /// style file). The in-memory session keeps its old art; only the name
    /// changes when `name` differs.
    pub(super) fn write_template(&mut self, name: &str) -> Result<TemplateSaved, String> {
        let Some(template) = self.template.clone() else {
            return Err("not in a style template".to_string());
        };
        let art = self
            .doc
            .layers
            .iter()
            .find(|layer| layer.name == template::TEMPLATE_LAYER)
            .map(|layer| layer.cel(0).clone())
            .ok_or_else(|| "the Template layer is gone".to_string())?;
        let current = self.style_for_name(&template.style).clone();
        let extract = template::extract(&template, &art, &current);
        let mut def = template::overrides(&extract.style);
        def.name = name.trim().to_string();
        style::overwrite_style(&def)?;
        Ok(TemplateSaved {
            warnings: extract.warnings,
            text_edits: extract.text_edits,
        })
    }

    /// Commit a successful template save: rescan the library (which bumps the
    /// overlay generation so open documents re-render), clean the doc, and
    /// report anything the extraction had to guess.
    pub(super) fn finish_template_save(&mut self, name: &str, saved: TemplateSaved) {
        self.reload_styles(false);
        if let Some(template) = self.template.as_mut() {
            template.style = name.to_string();
        }
        self.dirty = false;
        let msg = if let Some(first) = saved.warnings.first() {
            let more = saved.warnings.len().saturating_sub(1);
            let suffix = if more > 0 {
                format!(" (+{more} more)")
            } else {
                String::new()
            };
            format!("style {name}: {first}{suffix}")
        } else if saved.text_edits > 0 {
            format!("saved style {name} · text edits ignored")
        } else {
            format!("saved style {name}")
        };
        self.set_status(msg);
    }

    /// Template "Save As" commit path: `StyleNameEdit` carries the request.
    pub(super) fn commit_template_save_as(&mut self, edit: &StyleNameEdit, name: &str) -> bool {
        if name == edit.source {
            let saved = match self.write_template(name) {
                Ok(saved) => saved,
                Err(e) => {
                    self.set_error(format!("save style failed: {e}"));
                    self.style_edit = Some(edit.clone());
                    return false;
                }
            };
            self.finish_template_save(name, saved);
            return true;
        }
        match self.write_template(name) {
            Ok(saved) => {
                self.finish_template_save(name, saved);
                true
            }
            Err(e) => {
                self.style_edit = Some(edit.clone());
                self.set_error(format!("save style failed: {e}"));
                false
            }
        }
    }

    // -----------------------------------------------------------------------
    // Slot panel readouts
    // -----------------------------------------------------------------------

    /// Cell the slot panel reads: the pointer's cell over the canvas, else
    /// the pointer.
    pub fn template_cell(&self) -> Option<(i32, i32)> {
        self.template.as_ref()?;
        self.template_hover.or(Some(self.cursor))
    }

    /// Sample containing `pos`, when `pos` is set.
    fn sample_at(&self, pos: Option<(i32, i32)>) -> Option<&template::Sample> {
        let (x, y) = pos?;
        self.template.as_ref()?.samples.iter().find(|sample| {
            x >= sample.origin.0
                && y >= sample.origin.1
                && x < sample.origin.0 + sample.total_w()
                && y < sample.origin.1 + sample.total_h()
        })
    }

    /// Pointer moved over the canvas: remember the cell and reset the panel's
    /// slot list when the sample under it changes.
    pub fn set_template_hover(&mut self, pos: Option<(i32, i32)>) {
        if self.template.is_none() {
            self.template_hover = None;
            return;
        }
        let changed = self.sample_at(pos).map(|s| s.origin)
            != self.sample_at(self.template_hover).map(|s| s.origin);
        self.template_hover = pos;
        if changed {
            self.template_scroll = 0;
        }
    }

    /// Provenance readout for the panel's cell: kind, slot, glyph, roles.
    pub fn template_readout(&self) -> Option<template::SlotReadout> {
        let (x, y) = self.template_cell()?;
        template::slot_at(self.template.as_ref()?, x, y)
    }

    /// Sample the panel describes: the one under the pointer/cursor, else
    /// the first sample.
    pub fn template_panel_sample(&self) -> Option<&template::Sample> {
        let sample = self.sample_at(self.template_cell());
        sample.or_else(|| self.template.as_ref()?.samples.first())
    }

    /// Slot list of the panel's sample: `(slot, glyph, role)` in reading
    /// order, resolved through the style being edited.
    pub fn template_slot_rows(&self) -> Vec<(String, String, Option<String>)> {
        let Some(sample) = self.template_panel_sample() else {
            return Vec::new();
        };
        let style = match self.template.as_ref() {
            Some(template) => self.style_for_name(&template.style),
            None => widgets::default_style(),
        };
        template::sample_slots(sample, style)
    }

    /// Wheel scroll of the slot list (clamped to its last row).
    pub fn scroll_template_slots(&mut self, dir: i32, visible: usize) {
        let total = self.template_slot_rows().len();
        let max = total.saturating_sub(visible.max(1));
        let next = self.template_scroll as i32 + dir;
        self.template_scroll = next.clamp(0, max as i32) as usize;
    }
}



