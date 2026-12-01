//! Widget builder mode: draw a freeform widget on the normal canvas, mark its
//! repeat lines and text slots in the right-hand panel, and save it into a
//! style's `widgets` map.
//!
//! The builder document is a normal two-layer document (`Art` + `Guides`) and
//! is never written as an `.oframe`: Save writes the style instead. Only the
//! `Art` layer is read back, so the drawing frame, slot outlines and repeat
//! gutters stay guides.

use std::path::Path;
use std::time::Instant;

use omaframe::model::{Cel, Cell, Document, Frame, Frames, History, Layer, NamedLayer, Rect, Sel};
use omaframe::widgets::{
    self, freeform, style, FreeformCell, FreeformDef, FreeformFrame, FreeformLoop, FreeformSize,
    FreeformSlot, SlotAlign,
};

use super::{AfterSave, App, DELETE_ARM_TIMEOUT_MS};

pub const ART_LAYER: &str = "Art";
pub const GUIDE_LAYER: &str = "Guides";

/// Inline builder editor: which field is being typed.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum BuilderEditKind {
    Name,
    Category,
    SaveAs,
    SlotName,
    SlotRename,
}

#[derive(Clone, Debug)]
pub struct BuilderEdit {
    pub kind: BuilderEditKind,
    pub buffer: String,
    pub suggested: bool,
    /// Slot index for rename, or the pending new slot's rect.
    pub slot: Option<usize>,
    pub rect: Option<Rect>,
}

/// What opening a builder was asked to do (parked behind the unsaved guard).
#[derive(Clone, Debug)]
pub enum BuilderStart {
    New,
    Selection(Rect),
    Edit { style: String, name: String },
    /// An imported `.cast`, already parsed into frames.
    Cast { def: FreeformDef, name: String },
}

/// Live builder session.
#[derive(Clone, Debug)]
pub struct WidgetBuilder {
    pub name: String,
    pub category: String,
    /// Library style the widget will be saved into.
    pub style: String,
    pub repeat_rows: Vec<usize>,
    pub repeat_cols: Vec<usize>,
    pub slots: Vec<FreeformSlot>,
    pub editing: Option<String>,
    pub edit: Option<BuilderEdit>,
    /// Slot row selected by a panel click.
    pub slot_sel: Option<usize>,
    pub scroll: usize,
    /// First save onto an existing widget name is armed here.
    pub pending_overwrite: Option<(String, String, Instant)>,
    /// A save is waiting for the duplicate-the-builtin-style step.
    pub pending_style_save: bool,
    /// Frame-preview clock; `Some` while the preview plays.
    pub preview_since: Option<Instant>,
    /// First frame shown in the panel's frame strip.
    pub strip: usize,
}

impl WidgetBuilder {
    fn new(style: String, name: String) -> Self {
        Self {
            name,
            category: "Custom".to_string(),
            style,
            repeat_rows: Vec::new(),
            repeat_cols: Vec::new(),
            slots: Vec::new(),
            editing: None,
            edit: None,
            slot_sel: None,
            scroll: 0,
            pending_overwrite: None,
            pending_style_save: false,
            preview_since: None,
            strip: 0,
        }
    }
}

impl App {
    pub fn builder_active(&self) -> bool {
        self.builder.is_some()
    }

    pub fn builder_edit_active(&self) -> bool {
        self.builder.as_ref().is_some_and(|b| b.edit.is_some())
    }

    /// New widget (browser button or Edit menu): blank builder on a fresh name.
    pub fn new_widget_request(&mut self) {
        self.start_builder(BuilderStart::New);
    }

    /// Save selection as widget (Edit menu): needs a selection, then opens the
    /// builder prefilled with the composed cells.
    pub fn selection_widget_request(&mut self) {
        let Some(rect) = self.selection_bbox() else {
            self.set_error("save selection as widget · select something first");
            return;
        };
        self.start_builder(BuilderStart::Selection(rect));
    }

    /// Import `.cast` (browser and builder): pick the file first.
    pub fn import_cast_request(&mut self) {
        self.commit_text();
        self.cancel_active_gesture();
        self.title_cancel();
        let start = self.dialog_start_dir();
        self.file_dialog = Some(super::FileDialog::new(
            super::DialogMode::Open,
            super::DialogPurpose::ImportCast,
            start,
            self.dialog_recent(),
        ));
        self.set_status("import cast · double-click a .cast file");
    }

    /// Read and replay a cast into a builder start. Errors stay on the status
    /// line and keep the picker open.
    pub fn cast_start(&mut self, path: &Path) -> Option<BuilderStart> {
        let text = match std::fs::read_to_string(path) {
            Ok(text) => text,
            Err(e) => {
                self.set_error(format!(
                    "can't read {} ({}) · pick another cast",
                    Self::short_path(path),
                    super::files::io_text(&e)
                ));
                return None;
            }
        };
        let def = match widgets::cast::import(&text) {
            Ok(def) => def,
            Err(msg) => {
                self.set_error(format!(
                    "can't import {}: {msg} · pick another cast",
                    Self::short_path(path)
                ));
                return None;
            }
        };
        let stem = path
            .file_stem()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| "cast".to_string());
        let name = sanitize_widget_name(&stem);
        Some(BuilderStart::Cast { def, name })
    }

    /// Open a parsed cast in the builder and report it.
    pub fn open_cast_builder(&mut self, start: BuilderStart, path: &Path) {
        let frames = match &start {
            BuilderStart::Cast { def, .. } => def.frame_count(),
            _ => 0,
        };
        self.start_builder(start);
        if self.builder.is_some() {
            self.set_status(format!(
                "imported {frames} frame(s) from {} · set repeats and slots, then Save",
                Self::short_path(path)
            ));
        }
    }

    /// `E` on a freeform widget in the browser, or the palette command.
    pub fn edit_widget_request(&mut self, style: &str, name: &str) {
        if !self.style_names().iter().any(|n| n == style) {
            self.set_error(format!("style '{style}' is not in the library"));
            return;
        }
        if self.style_for_name(style).freeform(&freeform::kind_for(name)).is_none() {
            self.set_error(format!("widget '{name}' is not in style '{style}'"));
            return;
        }
        self.start_builder(BuilderStart::Edit {
            style: style.to_string(),
            name: name.to_string(),
        });
    }

    /// Enter (or leave) builder mode through the unsaved-work guard.
    fn start_builder(&mut self, start: BuilderStart) {
        self.commit_text();
        if self.dirty {
            self.pending_builder = Some(start);
            self.unsaved = Some(AfterSave::WidgetBuilder);
            return;
        }
        self.open_builder(start);
    }

    pub(super) fn open_builder(&mut self, start: BuilderStart) {
        let prefill = match &start {
            BuilderStart::Selection(rect) => Some(self.composed_cells(*rect)),
            _ => None,
        };
        let (style, name, def, editing) = match &start {
            BuilderStart::New => {
                let style = self.widget_style.clone();
                let name = self.free_widget_name(&style, "widget");
                (style, name, None, None)
            }
            BuilderStart::Selection(_) => {
                let style = self.widget_style.clone();
                let name = self.free_widget_name(&style, "widget");
                (style, name, None, None)
            }
            BuilderStart::Edit { style, name } => {
                let found = self.style_for_name(style).freeform(&freeform::kind_for(name)).cloned();
                match found {
                    Some(def) => (style.clone(), name.clone(), Some(def), Some(name.clone())),
                    None => {
                        self.set_error(format!("widget '{name}' is not in style '{style}'"));
                        return;
                    }
                }
            }
            BuilderStart::Cast { def, name } => {
                (self.widget_style.clone(), name.clone(), Some(def.clone()), None)
            }
        };
        let mut builder = WidgetBuilder::new(style, name.clone());
        builder.editing = editing;
        if let Some(def) = &def {
            builder.category = def.category.clone();
            // Prefilled art sits at ART_AT, so the definition's
            // indices shift to canvas coordinates.
            builder.repeat_rows = def.repeat_rows.iter().map(|r| r + ART_AT as usize).collect();
            builder.repeat_cols = def.repeat_cols.iter().map(|c| c + ART_AT as usize).collect();
            builder.slots = def
                .slots
                .iter()
                .map(|s| FreeformSlot {
                    x: s.x + ART_AT as u32,
                    y: s.y + ART_AT as u32,
                    ..s.clone()
                })
                .collect();
        }
        // One canvas frame per widget frame; the Art layer's cels are the
        // frames, so switching and editing them reuses the timeline model.
        let frame_count = def.as_ref().map_or(1, FreeformDef::frame_count);
        let mut art_frames: Vec<Vec<((i32, i32), Cell)>> = Vec::with_capacity(frame_count);
        for idx in 0..frame_count {
            let cells = match &def {
                Some(def) => def_frame_cells(def, idx),
                None => prefill.clone().unwrap_or_default(),
            };
            art_frames.push(cells);
        }
        // Frame: a comfortable working area, grown for larger art.
        let mut fw = 40u32;
        let mut fh = 10u32;
        for cells in &art_frames {
            for ((x, y), _) in cells {
                fw = fw.max(*x as u32 + 3);
                fh = fh.max(*y as u32 + 3);
            }
        }
        let art_cels: Vec<Cel> = art_frames
            .iter()
            .map(|cells| {
                let mut art = Layer::new();
                for ((x, y), cell) in cells {
                    art.set(x + ART_AT, y + ART_AT, cell.clone());
                }
                Cel::Own(art)
            })
            .collect();
        let mut guide_cels = vec![Cel::Own({
            let mut guides = Layer::new();
            draw_frame(&mut guides, fw, fh);
            guides
        })];
        guide_cels.resize_with(frame_count, || Cel::Hold);
        let mut doc = Document::new(
            format!("widget {name}"),
            (fw + FRAME_AT as u32 + 4).max(80),
            (fh + FRAME_AT as u32 + 4).max(24),
        );
        doc.layers = vec![
            NamedLayer {
                name: ART_LAYER.to_string(),
                visible: true,
                cels: art_cels,
            },
            NamedLayer {
                name: GUIDE_LAYER.to_string(),
                visible: true,
                cels: guide_cels,
            },
        ];
        if let Some(def) = &def {
            doc.frames = Frames {
                list: (0..def.frame_count())
                    .map(|i| Frame::new(def.frame_ms(i)))
                    .collect(),
                fps: def.fps.max(1),
                loop_mode: def.loop_mode.to_loop_mode(),
            };
        }
        doc.set_active(0);
        self.doc = doc;
        self.frame = 0;
        // The panel's own frame strip owns animation editing here; the
        // timeline panel would duplicate it and squeeze the canvas.
        self.timeline_shown = Some(false);
        self.sync_timeline();
        self.overlay_cache.invalidate();
        self.history = History::new();
        self.scratch.clear();
        self.cursor = (1, 1);
        self.viewport = (0, 0);
        self.palette_scroll = 0;
        self.layers_scroll = 0;
        self.file_path = None;
        self.dirty = false;
        self.template = None;
        self.sel = Sel::None;
        self.select_drag = None;
        self.marquee = None;
        self.gesture_sel = Sel::None;
        self.anchor = None;
        self.drawing = false;
        self.right_drawing = false;
        self.scroll_drag = None;
        self.pending_widget = None;
        self.tool = super::Tool::Pencil;
        self.builder = Some(builder);
        self.set_status(
            "widget builder · draw the art · panel buttons mark repeats and save",
        );
    }

    /// A name not taken in `style`.
    fn free_widget_name(&self, style: &str, base: &str) -> String {
        let resolved = self.style_for_name(style);
        for i in 1..100 {
            let name = if i == 1 {
                base.to_string()
            } else {
                format!("{base}{i}")
            };
            if !resolved.widgets.contains_key(&name) {
                return name;
            }
        }
        base.to_string()
    }

    /// Composed cells inside `rect` (layers + widget overlays + scratch),
    /// translated to a zero origin.
    fn composed_cells(&self, rect: Rect) -> Vec<((i32, i32), Cell)> {
        let overlays = self.styled_overlays();
        let mut out = Vec::new();
        for y in rect.y..=rect.bottom() {
            for x in rect.x..=rect.right() {
                if let Some(cell) = self.doc.compose_with_at(self.frame, &overlays, &self.scratch, x, y) {
                    if !cell.is_transparent() {
                        out.push(((x - rect.x, y - rect.y), cell));
                    }
                }
            }
        }
        out
    }

    /// The builder's art-only readback: the widget definition the current
    /// canvas describes (no writes). Every canvas frame becomes a widget
    /// frame; all share the art union's size, repeats and slots.
    pub fn builder_def(&self) -> Option<FreeformDef> {
        let builder = self.builder.as_ref()?;
        let layer = self.doc.layers.iter().find(|l| l.name == ART_LAYER)?;
        let count = self.doc.frames.len().max(1);
        let mut x0 = i32::MAX;
        let mut y0 = i32::MAX;
        let mut x1 = i32::MIN;
        let mut y1 = i32::MIN;
        for idx in 0..count {
            for ((x, y), cell) in layer.cel(idx as u32).entries() {
                if cell.is_transparent() {
                    continue;
                }
                x0 = x0.min(x);
                y0 = y0.min(y);
                x1 = x1.max(x);
                y1 = y1.max(y);
            }
        }
        if x0 > x1 || y0 > y1 {
            return None;
        }
        let w = (x1 - x0 + 1) as u32;
        let h = (y1 - y0 + 1) as u32;
        let mut frames: Vec<FreeformFrame> = Vec::with_capacity(count);
        for idx in 0..count {
            let mut cells = vec![vec![None; w as usize]; h as usize];
            for ((x, y), cell) in layer.cel(idx as u32).entries() {
                let (cx, cy) = (x - x0, y - y0);
                if cx < 0 || cy < 0 || cx >= w as i32 || cy >= h as i32 || cell.is_transparent() {
                    continue;
                }
                cells[cy as usize][cx as usize] = Some(FreeformCell::from_cell(&cell));
            }
            frames.push(FreeformFrame {
                cells,
                ms: self.doc.frames.frame(idx).map_or(0, |f| f.ms),
            });
        }
        let repeat_rows = builder
            .repeat_rows
            .iter()
            .filter_map(|r| {
                let rel = *r as i32 - y0;
                (rel >= 0 && rel < h as i32).then_some(rel as usize)
            })
            .collect();
        let repeat_cols = builder
            .repeat_cols
            .iter()
            .filter_map(|c| {
                let rel = *c as i32 - x0;
                (rel >= 0 && rel < w as i32).then_some(rel as usize)
            })
            .collect();
        let slots = builder
            .slots
            .iter()
            .filter_map(|slot| {
                let sx = slot.x as i32 - x0;
                let sy = slot.y as i32 - y0;
                let ex = (slot.x + slot.w) as i32 - x0;
                let ey = (slot.y + slot.h) as i32 - y0;
                let (sx, sy, ex, ey) = (sx.max(0), sy.max(0), ex.min(w as i32), ey.min(h as i32));
                if ex <= sx || ey <= sy {
                    return None;
                }
                Some(FreeformSlot {
                    name: slot.name.clone(),
                    x: sx as u32,
                    y: sy as u32,
                    w: (ex - sx) as u32,
                    h: (ey - sy) as u32,
                    align: slot.align,
                })
            })
            .collect();
        let cells = frames[0].cells.clone();
        let animated = frames.len() > 1;
        Some(FreeformDef {
            category: if builder.category.trim().is_empty() {
                "Custom".to_string()
            } else {
                builder.category.trim().to_string()
            },
            size: FreeformSize { w, h },
            cells,
            repeat_rows,
            repeat_cols,
            slots,
            fps: self.doc.frames.fps.max(1),
            loop_mode: FreeformLoop::from_loop_mode(self.doc.frames.loop_mode),
            frames: if animated { frames } else { Vec::new() },
        })
    }

    /// Frame the builder panel's preview shows: the playhead while paused,
    /// the widget's own clock while playing.
    pub fn builder_preview_frame(&self) -> usize {
        let Some(builder) = self.builder.as_ref() else {
            return 0;
        };
        let def = self.builder_def();
        match (&builder.preview_since, def) {
            (Some(since), Some(def)) => {
                def.frame_at(since.elapsed().as_millis() as u64)
            }
            _ => self.frame as usize,
        }
    }

    pub fn toggle_builder_preview(&mut self) {
        let Some(builder) = self.builder.as_mut() else {
            return;
        };
        builder.preview_since = if builder.preview_since.is_some() {
            None
        } else {
            Some(Instant::now())
        };
        let playing = builder.preview_since.is_some();
        self.set_status(if playing {
            "preview playing"
        } else {
            "preview paused"
        });
    }

    /// Poll cadence while the builder preview runs (its shortest frame).
    pub fn builder_preview_poll_ms(&self) -> Option<u64> {
        let builder = self.builder.as_ref()?;
        builder.preview_since?;
        let def = self.builder_def()?;
        def.is_animated().then(|| def.min_frame_ms().clamp(16, 120))
    }

    /// Show `idx` in the frame strip, scrolling it into the resized window.
    pub fn builder_show_frame(&mut self, idx: usize, visible: usize) {
        if let Some(b) = self.builder.as_mut() {
            if idx < b.strip {
                b.strip = idx;
            } else if visible > 0 && idx >= b.strip + visible {
                b.strip = idx + 1 - visible;
            }
        }
    }

    /// Page the frame strip's window without moving the playhead.
    pub fn builder_page(&mut self, dir: i32, visible: usize, count: usize) {
        let Some(b) = self.builder.as_mut() else {
            return;
        };
        let page = visible.max(1);
        if dir < 0 {
            b.strip = b.strip.saturating_sub(page);
        } else {
            let max = count.saturating_sub(page);
            b.strip = (b.strip + page).min(max);
        }
    }

    /// Save in the builder: write the widget into its target style.
    pub fn save_builder(&mut self) -> bool {
        let Some(builder) = self.builder.as_ref() else {
            return false;
        };
        let style_name = builder.style.clone();
        let name = builder.name.trim().to_string();
        if !style::valid_widget_name(&name) {
            self.set_error("widget name: no ':' (at most 40 chars)");
            return false;
        }
        if style_name == widgets::BUILTIN_STYLE || !self.styles.contains(&style_name) {
            // The built-in style is read-only: ask for a copy, then retry.
            let mut buffer = format!("{style_name}_copy");
            if buffer.len() > 32 {
                buffer.truncate(32);
            }
            self.start_style_edit(super::StyleEditKind::Duplicate, style_name.clone(), buffer);
            if let Some(b) = self.builder.as_mut() {
                b.pending_style_save = true;
            }
            self.set_status(
                "the built-in style is read-only · name the style to create · Enter saves the widget",
            );
            return false;
        }
        let existing = self
            .style_for_name(&style_name)
            .widgets
            .contains_key(&name);
        let editing_same = builder
            .editing
            .as_deref()
            .is_some_and(|e| e == name);
        if existing && !editing_same {
            let armed = self.builder.as_ref().and_then(|b| b.pending_overwrite.as_ref()).is_some_and(
                |(s, n, at)| {
                    s == &style_name && n == &name && at.elapsed().as_millis() < DELETE_ARM_TIMEOUT_MS
                },
            );
            if !armed {
                if let Some(b) = self.builder.as_mut() {
                    b.pending_overwrite = Some((style_name.clone(), name.clone(), Instant::now()));
                }
                self.set_status(format!(
                    "widget '{name}' exists in '{style_name}' · click Save again to overwrite"
                ));
                return false;
            }
        }
        let Some(def) = self.builder_def() else {
            self.set_error("widget builder · draw something first");
            return false;
        };
        match style::put_widget(&style_name, &name, &def) {
            Ok(_) => {
                self.reload_styles(false);
                if let Some(b) = self.builder.as_mut() {
                    b.name = name.clone();
                    b.editing = Some(name.clone());
                    b.pending_overwrite = None;
                    b.pending_style_save = false;
                }
                self.dirty = false;
                self.widget_style = style_name.clone();
                self.set_status(format!("saved widget {name} in {style_name}"));
                true
            }
            Err(e) => {
                self.set_error(format!("save widget failed: {e}"));
                false
            }
        }
    }

    /// Save As in the builder: save under a new name.
    pub fn builder_save_as_request(&mut self) {
        let Some(builder) = self.builder.as_ref() else {
            return;
        };
        let buffer = builder.name.clone();
        let mut edit = BuilderEdit {
            kind: BuilderEditKind::SaveAs,
            buffer,
            suggested: false,
            slot: None,
            rect: None,
        };
        edit.buffer.push_str("_copy");
        if let Some(b) = self.builder.as_mut() {
            b.edit = Some(edit);
        }
        self.set_status("save widget as · type a new name · Enter writes it · Esc cancels");
    }

    /// Toggle a repeat line at the cursor.
    pub fn toggle_repeat_row(&mut self) {
        if self.builder.is_none() {
            self.set_status("repeat rows · open the widget builder");
            return;
        }
        let y = self.cursor.1;
        if let Some(b) = self.builder.as_mut() {
            if let Some(pos) = b.repeat_rows.iter().position(|r| *r == y as usize) {
                b.repeat_rows.remove(pos);
                self.set_status(format!("row {y} repeats · off"));
            } else {
                b.repeat_rows.push(y as usize);
                b.repeat_rows.sort_unstable();
                self.set_status(format!("row {y} repeats · on"));
            }
        }
    }

    pub fn toggle_repeat_col(&mut self) {
        if self.builder.is_none() {
            self.set_status("repeat columns · open the widget builder");
            return;
        }
        let x = self.cursor.0;
        if let Some(b) = self.builder.as_mut() {
            if let Some(pos) = b.repeat_cols.iter().position(|c| *c == x as usize) {
                b.repeat_cols.remove(pos);
                self.set_status(format!("column {x} repeats · off"));
            } else {
                b.repeat_cols.push(x as usize);
                b.repeat_cols.sort_unstable();
                self.set_status(format!("column {x} repeats · on"));
            }
        }
    }

    /// Prompt for a new slot name over the current selection.
    pub fn add_text_slot_request(&mut self) {
        let Some(builder) = self.builder.as_ref() else {
            self.set_status("text slots · open the widget builder");
            return;
        };
        let Some(rect) = self.selection_bbox() else {
            self.set_error("add text slot · select a cell range first");
            return;
        };
        let mut buffer = "title".to_string();
        if builder.slots.iter().any(|s| s.name == buffer) {
            buffer = "text".to_string();
        }
        if let Some(b) = self.builder.as_mut() {
            b.edit = Some(BuilderEdit {
                kind: BuilderEditKind::SlotName,
                buffer,
                suggested: true,
                slot: None,
                rect: Some(rect),
            });
        }
        self.set_status("add text slot · name it · Enter adds · Esc cancels");
    }

    pub fn builder_rename_slot_request(&mut self, idx: usize) {
        let Some(builder) = self.builder.as_mut() else {
            return;
        };
        let Some(slot) = builder.slots.get(idx) else {
            return;
        };
        let buffer = slot.name.clone();
        builder.edit = Some(BuilderEdit {
            kind: BuilderEditKind::SlotRename,
            buffer,
            suggested: true,
            slot: Some(idx),
            rect: None,
        });
        self.set_status("rename text slot · Enter commits · Esc cancels");
    }

    pub fn builder_delete_slot(&mut self, idx: usize) {
        if let Some(b) = self.builder.as_mut() {
            if idx < b.slots.len() {
                b.slots.remove(idx);
                b.slot_sel = None;
                self.set_status("text slot removed");
            }
        }
    }

    pub fn builder_cycle_slot_align(&mut self, idx: usize, dir: i32) {
        let message = {
            let Some(b) = self.builder.as_mut() else {
                return;
            };
            let Some(slot) = b.slots.get_mut(idx) else {
                return;
            };
            slot.align = slot.align.next(dir);
            format!("slot '{}' · {}", slot.name, slot.align.label())
        };
        self.set_status(message);
    }

    // -----------------------------------------------------------------------
    // Inline editor
    // -----------------------------------------------------------------------

    pub fn builder_edit_push(&mut self, c: char) {
        let Some(edit) = self.builder.as_mut().and_then(|b| b.edit.as_mut()) else {
            return;
        };
        if c.is_control() {
            return;
        }
        if std::mem::take(&mut edit.suggested) {
            edit.buffer.clear();
        }
        if edit.buffer.len() < 48 {
            edit.buffer.push(c);
        }
    }

    pub fn builder_edit_pop(&mut self) {
        let Some(edit) = self.builder.as_mut().and_then(|b| b.edit.as_mut()) else {
            return;
        };
        if std::mem::take(&mut edit.suggested) {
            edit.buffer.clear();
        } else {
            edit.buffer.pop();
        }
    }

    pub fn builder_edit_cancel(&mut self) {        if let Some(b) = self.builder.as_mut() {
            b.edit = None;
        }
        self.set_status("builder edit cancelled");
    }

    pub fn builder_edit_commit(&mut self) -> bool {
        let Some(edit) = self
            .builder
            .as_mut()
            .and_then(|b| b.edit.take())
        else {
            return false;
        };
        let value = edit.buffer.trim().to_string();
        let save_as = edit.kind == BuilderEditKind::SaveAs;
        let committed = match edit.kind {
            BuilderEditKind::Name | BuilderEditKind::SaveAs => {
                if value.is_empty() {
                    self.set_error("widget name: cannot be empty");
                    return false;
                }
                if let Some(b) = self.builder.as_mut() {
                    b.name = value;
                }
                true
            }
            BuilderEditKind::Category => {
                if let Some(b) = self.builder.as_mut() {
                    b.category = if value.is_empty() { "Custom".to_string() } else { value };
                }
                true
            }
            BuilderEditKind::SlotName | BuilderEditKind::SlotRename => {
                if value.is_empty() {
                    self.set_error("slot name: cannot be empty");
                    return false;
                }
                let Some(b) = self.builder.as_mut() else {
                    return false;
                };
                if b.slots.iter().enumerate().any(|(i, s)| s.name == value && Some(i) != edit.slot) {
                    self.set_error(format!("slot '{value}' already exists"));
                    return false;
                }
                if let Some(idx) = edit.slot {
                    if let Some(slot) = b.slots.get_mut(idx) {
                        slot.name = value;
                    }
                } else if let Some(rect) = edit.rect {
                    b.slots.push(FreeformSlot {
                        name: value,
                        x: rect.x.max(0) as u32,
                        y: rect.y.max(0) as u32,
                        w: rect.w,
                        h: rect.h,
                        align: SlotAlign::Left,
                    });
                    self.set_status("text slot added");
                }
                true
            }
        };
        if committed && save_as {
            self.save_builder();
        }
        committed
    }

    /// Cycle the target style (panel row click).
    pub fn builder_cycle_style(&mut self, dir: i32) {
        self.reload_styles(false);
        let names: Vec<String> = self
            .style_names()
            .into_iter()
            .filter(|n| self.styles.contains(n))
            .collect();
        let Some(b) = self.builder.as_mut() else {
            return;
        };
        if names.is_empty() {
            self.set_error("no writable style · duplicate the built-in style first");
            return;
        }
        let cur = names.iter().position(|n| *n == b.style).unwrap_or(0) as i32;
        let next = (cur + dir).rem_euclid(names.len() as i32) as usize;
        b.style = names[next].clone();
        b.pending_overwrite = None;
        let style = b.style.clone();
        self.set_status(format!("widget style '{style}'"));
    }

    pub fn scroll_builder(&mut self, dir: i32) {
        if let Some(b) = self.builder.as_mut() {
            b.scroll = (b.scroll as i32 + dir).max(0) as usize;
        }
    }
}

/// Canvas guide geometry for the builder: the art bbox, slot rects in canvas
/// coordinates and the marked repeat rows/columns.
pub struct BuilderGuides {
    pub bbox: Rect,
    pub slots: Vec<Rect>,
    pub rows: Vec<i32>,
    pub cols: Vec<i32>,
}

impl App {
    /// Guides the canvas draws over the builder document (never exported).
    pub fn builder_guides(&self) -> Option<BuilderGuides> {
        let builder = self.builder.as_ref()?;
        let layer = self
            .doc
            .layers
            .iter()
            .find(|l| l.name == ART_LAYER)
            .map(|l| l.cel(self.frame))?;
        let mut x0 = i32::MAX;
        let mut y0 = i32::MAX;
        let mut x1 = i32::MIN;
        let mut y1 = i32::MIN;
        for ((x, y), cell) in layer.entries() {
            if cell.is_transparent() {
                continue;
            }
            x0 = x0.min(x);
            y0 = y0.min(y);
            x1 = x1.max(x);
            y1 = y1.max(y);
        }
        let bbox = if x0 <= x1 && y0 <= y1 {
            Rect::from_points(x0, y0, x1, y1)
        } else {
            Rect::new(1, 1, 1, 1)
        };
        Some(BuilderGuides {
            bbox,
            slots: builder
                .slots
                .iter()
                .map(|s| Rect::new(s.x as i32, s.y as i32, s.w.max(1), s.h.max(1)))
                .collect(),
            rows: builder.repeat_rows.iter().map(|r| *r as i32).collect(),
            cols: builder.repeat_cols.iter().map(|c| *c as i32).collect(),
        })
    }
}

/// Turn one saved frame back into canvas cells at (0,0).
fn def_frame_cells(def: &FreeformDef, frame: usize) -> Vec<((i32, i32), Cell)> {
    let mut out = Vec::new();
    for (y, row) in def.frame_cells(frame).iter().enumerate() {
        for (x, cell) in row.iter().enumerate() {
            if let Some(cell) = cell.as_ref().and_then(FreeformCell::to_cell) {
                out.push(((x as i32, y as i32), cell));
            }
        }
    }
    out
}

/// A scheme-free widget name from a file stem: no `:` or control characters,
/// bounded length, never empty.
fn sanitize_widget_name(stem: &str) -> String {
    let mut out: String = stem
        .chars()
        .map(|c| if c == ':' || c.is_control() { '-' } else { c })
        .filter(|c| !c.is_whitespace())
        .take(40)
        .collect();
    if out.is_empty() {
        out = "cast".to_string();
    }
    out
}

/// Light box outline for the builder's drawing frame (guide only).
/// The frame sits in from the canvas edge so the repeat gutters, drawn two
/// cells left of and above the art, stay on screen.
const FRAME_AT: i32 = 3;
/// Prefilled art origin: one cell inside the frame.
const ART_AT: i32 = FRAME_AT + 1;

fn draw_frame(layer: &mut Layer, w: u32, h: u32) {
    for ((x, y), cell) in frame_cells(w, h) {
        layer.set(x + FRAME_AT, y + FRAME_AT, cell);
    }
}

/// Guide cells: the drawing frame outline (`┌─┐` / `│` / `└─┘`).
pub(crate) fn frame_cells(w: u32, h: u32) -> Vec<((i32, i32), Cell)> {
    let mut out = Vec::new();
    let fg = omaframe::model::PaintColor::theme("dark_foreground");
    let put = |x: i32, y: i32, ch: &str, out: &mut Vec<((i32, i32), Cell)>| {
        out.push(((x, y), Cell::new(ch, fg.clone(), None)));
    };
    for x in 1..w as i32 - 1 {
        put(x, 0, "─", &mut out);
        put(x, h as i32 - 1, "─", &mut out);
    }
    for y in 1..h as i32 - 1 {
        put(0, y, "│", &mut out);
        put(w as i32 - 1, y, "│", &mut out);
    }
    put(0, 0, "┌", &mut out);
    put(w as i32 - 1, 0, "┐", &mut out);
    put(0, h as i32 - 1, "└", &mut out);
    put(w as i32 - 1, h as i32 - 1, "┘", &mut out);
    out
}
