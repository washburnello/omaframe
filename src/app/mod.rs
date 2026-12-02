//! Application state: the `App` struct and the shared state that does not
//! belong to a subsystem — constructor, status labels, cursor/viewport, pan and
//! the overlay toggles. Submodules own everything else and are re-exported here.

mod browser;
mod builder;
mod clipboard;
mod convert;
mod dialogs;
mod files;
mod frames;
mod gesture;
mod inspector;
mod interior;
mod keyframes;
mod layers;
mod menu;
mod palette;
mod styles;
mod template;
mod text;
mod tools;
mod widgets;

use std::path::PathBuf;
use std::time::{Duration, Instant};

use omaframe::draw;
use omaframe::model::{Document, History, Layer, PaintColor, Rect, Sel};
use omaframe::widgets::{Anim, StyleLibrary};

use crate::options::Options;
use crate::ui::{LayoutAreas, ResizeEdge};
// Re-exported so every item keeps its `crate::app::…` path for sibling modules.
#[allow(unused_imports)]
pub use browser::{
    browser_lines, browser_scroll, browser_style_start, BrowserCell, BrowserFocus,
    BrowserItem, BrowserLine, WidgetBrowser,
};
#[allow(unused_imports)]
pub use builder::{BuilderEdit, BuilderEditKind, BuilderStart, WidgetBuilder};
#[allow(unused_imports)]
pub use clipboard::{Clipboard, StyledChar, COPY_FLASH_MS, MAX_COPY_CELLS};
#[allow(unused_imports)]
pub use files::{
    config_file, fs_glyphs, oframe_name, place_icon, AfterSave, DialogMode, DialogPurpose,
    DirEntry, FileDialog, FileTitle, Place, TitleEdit, TitleEditKind, RECENT_MAX,
};
#[allow(unused_imports)]
pub use frames::{
    CelMark, Playback, TimelineButton, TimelineEdit, TimelineEditKind, TimelineRow, FRAME_MS_MAX,
    FRAME_MS_MIN, FPS_MAX, FPS_MIN, PLAYBACK_POLL_MAX_MS,
};
#[allow(unused_imports)]
pub use gesture::{Handle, HandleSet, Hover, Pick, ResizeAxes, SelectDrag};
#[allow(unused_imports)]
pub use inspector::{
    field_animatable, field_display, field_flag, field_value, item_display, Edit, EditTarget,
    InspRow, InspTap, Inspector,
};
#[allow(unused_imports)]
pub use keyframes::{KeyDrag, KeyMark};
#[allow(unused_imports)]
pub use layers::{DELETE_ARM_TIMEOUT_MS, PanelRow, TreeHit, TreeRow};
#[allow(unused_imports)]
pub use menu::{EditItem, EditMenu, EDIT_ITEMS};
#[allow(unused_imports)]
pub use palette::{
    all_glyphs, glyph_title, palette_chars, palette_tab_index, Glyph, GLYPH_CATEGORIES,
    GLYPH_TAB, PALETTE_TABS, PALETTE_TAB_IDS,
};
#[allow(unused_imports)]
pub use tools::{box_style_label, box_style_next, PickerRow, Tool, Toggle};
#[allow(unused_imports)]
pub use styles::{StyleEditKind, StyleNameEdit};
#[allow(unused_imports)]
pub use widgets::WidgetsRow;

/// How long an informational status message lives before it clears itself.
pub const STATUS_MS: u64 = 4000;

/// Second press window on a panel border that resets it to its default.
const RESIZE_DBLCLICK_MS: u128 = 500;

/// Status-line severity. Info messages expire on their own; errors wait for
/// the next key or mouse press.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum StatusKind {
    Info,
    Error,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ScrollBar {
    Colors,
    Palette,
    Layers,
    Widgets,
    Builder,
    Template,
    Timeline,
    Dialog,
}

/// Live scrollbar-thumb drag. `grab` is the press pointer's offset into
/// the thumb (stored-scroll panels move absolutely, so the thumb never
/// jumps); `from`/`tr0` are the press-time value + track row (the dialog
/// list follows the selection, so it moves relatively instead).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct ScrollDrag {
    pub kind: ScrollBar,
    pub grab: usize,
    pub from: usize,
    pub tr0: usize,
}

/// Cached object-selection art: history generation, selected ids, cells.
type SelCellsCache = Option<(u64, Vec<u32>, Vec<(i32, i32)>)>;

/// Cache key: history generation, frame, live widget previews, the style
/// library generation (a reload can retint every widget) and the animation
/// phase (`None` while nothing moves, so a static document never rebuilds).
type OverlayKey = (u64, u32, Vec<(u32, Rect)>, u64, Option<u64>);

/// Derived widget overlays, cached on the history generation and the live
/// widget previews. Rendering only: never saved, never a source of truth.
#[derive(Default)]
pub struct OverlayCache {
    key: std::cell::RefCell<Option<OverlayKey>>,
    layers: std::cell::RefCell<Vec<Layer>>,
}

impl OverlayCache {
    #[allow(clippy::too_many_arguments)]
    fn get(
        &self,
        generation: u64,
        frame: u32,
        style_generation: u64,
        preview: &[(u32, Rect)],
        phase: Option<u64>,
        anim: Option<Anim>,
        doc: &Document,
        styles: &StyleLibrary,
    ) -> std::cell::Ref<'_, Vec<Layer>> {
        let key = Some((generation, frame, preview.to_vec(), style_generation, phase));
        if *self.key.borrow() != key {
            *self.layers.borrow_mut() = omaframe::render::render_frame(
                doc,
                frame,
                omaframe::widgets::StyleSource {
                    embedded: &doc.styles,
                    library: Some(styles),
                },
                preview,
                anim,
            );
            *self.key.borrow_mut() = key;
        }
        self.layers.borrow()
    }

    /// Drop the cached overlays (a new document resets the generation).
    pub fn invalidate(&self) {
        *self.key.borrow_mut() = None;
    }
}

/// Interactive state: `doc` + `history` are the source of truth; `scratch`
/// is the live preview drawn above the stack and committed on release.
pub struct App {
    pub doc: Document,
    pub history: History,
    pub scratch: Layer,
    pub tool: Tool,
    pub ch: String,
    pub fg: PaintColor,
    /// Foreground pot is the colors-panel empty row (`-empty-`). Painting
    /// then uses the live theme foreground; the pot itself is empty.
    pub fg_empty: bool,
    pub bg: Option<PaintColor>,
    /// Session clipboard for Super+C/X/V (colors intact; see
    /// [`Clipboard`]). Empty until the first copy/cut.
    pub clipboard: Clipboard,
    /// Copy flash: while live, the copied selection renders BOLD so the
    /// copy is visible (the canvas bottom shows no status line).
    /// Set on every successful copy; cleared by [`App::expire_copy_flash`].
    pub copy_flash_until: Option<Instant>,
    pub box_style: draw::BoxStyle,
    /// Box tool draws shape objects (true, default) or raster characters.
    pub box_shapes: bool,
    /// Line tool draws shape objects (true, default) or raster characters.
    pub line_shapes: bool,
    /// Square lock of the live shape drag (right-button or Shift press).
    shape_square: bool,
    pub arrow: bool,
    pub cursor: (i32, i32),
    pub viewport: (i32, i32),
    /// Last rendered canvas size in cells (refreshed every frame by
    /// [`App::ensure_cursor_visible`]): the fill bucket's screen clamp.
    pub visible: (i32, i32),
    /// Terminal size the last event/layout saw, for the preview poll cadence.
    pub term: (u16, u16),
    /// Frame index the canvas, exports and picks read; the edited frame. The
    /// timeline's playhead moves it.
    pub frame: u32,
    /// Timeline panel visibility: `None` follows the document (shown once it
    /// has more than one frame), `Some` is the user's explicit choice.
    pub timeline_shown: Option<bool>,
    /// Playback state (view only: never saved, never undoable).
    pub playback: Playback,
    /// Inline fps / duration field in the timeline toolbar.
    pub timeline_edit: Option<TimelineEdit>,
    /// Two-step frame delete arm.
    pub pending_delete_frame: Option<usize>,
    pub pending_delete_frame_at: Option<Instant>,
    /// Timeline row scroll and horizontal first-visible frame.
    pub timeline_rows_scroll: usize,
    pub timeline_scroll_x: usize,
    /// Playhead scrub in flight over the frame header.
    pub scrub_drag: bool,
    /// Frame being dragged to a new index (Shift + drag on its number).
    pub reorder_drag: Option<usize>,
    /// Keyframe being dragged along a timeline track row.
    pub key_drag: Option<KeyDrag>,
    /// Canvas row under the pointer in the timeline (hover tint).
    pub timeline_hover: Option<TimelineRow>,
    /// Toolbar control, frame header and cel under the pointer.
    pub timeline_button_hover: Option<TimelineButton>,
    pub timeline_header_hover: Option<usize>,
    pub timeline_cel_hover: Option<(TimelineRow, usize)>,
    /// Frame columns the timeline can show (refreshed with the layout).
    pub timeline_visible_frames: usize,
    /// Entered object path (node ids, outermost first): tools paint on the
    /// innermost object's interior. Session state, never saved.
    pub entered: Vec<u32>,
    /// Last Select press on the canvas, for double-click enter.
    last_canvas_click: Option<((i32, i32), Instant)>,
    /// Pointer is over the Layers title-bar onion button (status hint).
    /// Onion skinning itself lives in [`Options::onion_skin`](crate::options).
    pub onion_hover: bool,
    pub palette_tab: usize,
    pub palette_scroll: usize,
    pub glyph_category: usize,
    pub palette_search: String,
    pub search_focused: bool,
    /// Bold/Italic style Text input; the outline shape is `box_style`.
    pub bold: bool,
    pub italic: bool,
    pub colors_scroll: usize,
    pub preview_dark: bool,
    pub file_dialog: Option<FileDialog>,
    /// Bottom status-line message; empty shows the Select hover hint or
    /// nothing.
    pub status_msg: String,
    pub status_kind: StatusKind,
    /// When an info message self-clears; `None` for errors (and an empty
    /// message).
    pub status_until: Option<Instant>,
    pub text_buffer: String,
    pub file_path: Option<PathBuf>,
    /// When the bound file was last written (load mtime or save time); the
    /// File row's `saved HH:MM` and the never-written `not saved yet` state.
    pub saved_at: Option<std::time::SystemTime>,
    /// Recent files, newest first (mirrors the config file).
    pub recent: Vec<PathBuf>,
    /// Inline File-row field (name / folder / rename-on-disk).
    pub title_edit: Option<TitleEdit>,
    /// The pointer is over the File row (status hint).
    pub file_hover: bool,
    pub dirty: bool,
    pub should_quit: bool,
    pub last_dir: Option<PathBuf>,
    /// Armed layer-delete confirm: first click on the red x arms, a second
    /// click on the same x deletes. Goes stale after
    /// [`DELETE_ARM_TIMEOUT_MS`].
    pub pending_delete_layer: Option<usize>,
    pub pending_delete_at: Option<Instant>,
    /// Inline layer rename from a double-click: `(layer idx, buffer)`.
    /// While `Some`, printable keys feed the buffer.
    pub renaming_layer: Option<(usize, String)>,
    /// Inline object rename from a double-click: `(node id, buffer)`.
    /// The rename buffer still holds the old name: the first keystroke
    /// replaces it instead of appending.
    pub rename_fresh: bool,
    pub renaming_node: Option<(u32, String)>,
    /// Armed object-delete confirm (same two-step rule as layers).
    pub pending_delete_node: Option<u32>,
    pub pending_delete_node_at: Option<Instant>,
    /// Session view state for the Layers tree: folded layers and objects.
    pub collapsed_layers: std::collections::HashSet<usize>,
    pub collapsed_nodes: std::collections::HashSet<u32>,
    /// Selected tree row (drives the reorder arrows and the row highlight).
    pub selected_row: Option<TreeRow>,
    /// Tree row under the pointer (hover tint) and the row a drag started on.
    pub layer_hover: Option<TreeRow>,
    pub layer_drag: Option<TreeRow>,
    /// Last tree click for double-click rename detection.
    pub last_tree_click: Option<(TreeHit, Instant)>,
    /// Scroll offset of the layers list (the add row is content row 0).
    pub layers_scroll: usize,
    /// Scroll offset of the tools rail (a window over [`PickerRow::rows`]).
    pub tools_scroll: usize,
    pub widgets_scroll: usize,
    /// Widgets-panel search (kind list view only).
    pub widgets_search: String,
    pub widgets_search_focused: bool,
    /// Style new stamps and the panel previews use (library or built-in).
    pub widget_style: String,
    /// User style library, rescanned on startup and whenever the picker or
    /// browser opens. `style_generation` keys the overlay cache.
    pub styles: StyleLibrary,
    pub style_generation: u64,
    /// Inline duplicate/rename editor for a style (the picker row).
    pub style_edit: Option<StyleNameEdit>,
    /// Two-step style delete arm.
    pub pending_delete_style: Option<(String, Instant)>,
    /// Widget browser modal (cross-style previews).
    pub browser: Option<WidgetBrowser>,
    /// Live style-template editing session: the samples, their provenance
    /// and the style name the canvas will save back to. Never saved into an
    /// `.oframe` file; `None` outside template mode.
    pub template: Option<omaframe::widgets::template::StyleTemplate>,
    /// Slot-panel list scroll in template mode.
    pub template_scroll: usize,
    /// Cell over a template sample under the pointer (panel readout).
    pub template_hover: Option<(i32, i32)>,
    /// Style name parked behind an unsaved-work choice (see
    /// [`AfterSave::StyleTemplate`]).
    pub pending_template: Option<String>,
    /// Live freeform-widget builder session (`None` outside the builder).
    pub builder: Option<WidgetBuilder>,
    /// Builder request parked behind an unsaved-work choice.
    pub pending_builder: Option<BuilderStart>,
    /// Last builder slot click, for double-click rename.
    pub last_builder_slot: Option<(usize, Instant)>,
    /// Last widget-browser card click, for double-click arming.
    pub last_browser_click: Option<(usize, Instant)>,
    /// Inspector state for the single selected widget (see [`Inspector`]).
    pub inspector: Inspector,
    /// Last rendered inspector height in rows, so focus can keep
    /// its row in view without the model knowing the layout.
    pub inspector_visible: usize,
    /// Last rendered widgets-list height in rows, so the armed entry can be
    /// scrolled into view when a click picks an entry.
    pub widgets_visible: usize,
    /// Kind under the pointer in the widgets list (title-row hover ink).
    pub widgets_hover: Option<String>,
    /// Theme variable under the pointer in the Colors panel, for the
    /// status-line hint.
    pub colors_hover: Option<String>,
    /// Process working directory captured at startup: a pathless Save/Load
    /// dialog starts here rather than in a stale `last_dir`.
    pub startup_dir: Option<PathBuf>,
    /// Directory remembered during this session (successful load/save or
    /// dialog confirm). Beats `startup_dir`; the bound file's parent beats
    /// both.
    pub session_dir: Option<PathBuf>,
    /// Unsaved-work choice modal (Save / Don't save / Cancel), set when
    /// Open, New, or Quit is requested with a dirty document. Rendered in the
    /// dialog chrome; the parked intent runs on Save/Don't save.
    pub unsaved: Option<AfterSave>,
    /// SaveAs-chain return: a pathless Save parks the intent here while the
    /// SaveAs dialog runs; a successful confirm resumes it.
    pub after_save: Option<AfterSave>,
    /// Discard-chain return: a Don't-save choice parks its picker here, so
    /// cancelling the picker can report that the changes were kept.
    pub after_discard: Option<AfterSave>,
    /// Stroke anchor on the document grid (press cell for drag tools).
    anchor: Option<(i32, i32)>,
    /// A left-button stroke is in flight.
    drawing: bool,
    /// Right-button Box/Line gesture in flight (forced square / axis-first).
    /// Kept separate from `drawing` so right strokes never tangle with left.
    pub right_drawing: bool,
    /// Scrollbar-thumb drag in flight (every panel bar + the dialog list):
    /// a thumb press grabs it, drag moves the scroll/selection.
    pub scroll_drag: Option<ScrollDrag>,
    /// Origin of a live text session (typing moves the cursor away from it).
    text_start: Option<(i32, i32)>,
    /// Screen cell + viewport origin captured at middle-drag pan start.
    pan_anchor: Option<(u16, u16, (i32, i32))>,
    /// Armed widget kind from the Widgets panel (next canvas drag stamps it;
    /// Shift keeps it armed for repeats).
    pub pending_widget: Option<String>,
    /// Cached node art per layer (see [`OverlayCache`]).
    overlay_cache: OverlayCache,
    /// The live selection: raw cells (Select) or object ids (Move). One
    /// source of truth; history snapshots it for undo.
    pub sel: Sel,
    /// Bumped on every selection change, so memoized hover state follows it.
    pub sel_epoch: u64,
    /// Cached art cells of the live object selection (generation, ids).
    sel_cells_cache: std::cell::RefCell<SelCellsCache>,
    /// In-progress select/stamp drag.
    select_drag: Option<SelectDrag>,
    /// Live rubber-band rectangle while dragging over empty space.
    pub marquee: Option<Rect>,
    /// Canvas hover: the cell, the pick a press would make, its tint. Frozen
    /// while a canvas drag is in flight.
    pub hover: Option<Hover>,
    /// Memo key for `hover`: generation, cell, tool and selection epoch.
    hover_key: Option<(u64, (i32, i32), Tool, u64)>,
    /// The pointer is over the canvas.
    hover_on_canvas: bool,
    /// Selection captured at gesture start and committed into the undo entry,
    /// so undo restores what the user had before the gesture.
    gesture_sel: Sel,
    /// User options (panel toggles), persisted on change.
    pub options: Options,
    /// Draggable panel border under the pointer and the one a live drag is
    /// resizing (`None` outside a resize).
    pub resize_hover: Option<ResizeEdge>,
    pub resize_drag: Option<ResizeEdge>,
    /// Last panel-border press for double-click reset detection.
    pub last_resize_click: Option<(ResizeEdge, Instant)>,
    /// Session start: the origin of the widget animation clock. View-only.
    anim_start: Instant,
    /// Edit dropdown (the mouse-only action menu).
    pub edit_menu: Option<EditMenu>,
    /// Settings panel open (it replaces the canvas box).
    pub options_open: bool,
    /// Settings panel state: selected section, row scroll, the live numeric
    /// edit and the hovered row's id (status-line hint).
    pub settings_section: usize,
    pub settings_scroll: usize,
    pub settings_edit: Option<crate::options::SettingsEdit>,
    pub settings_hover: Option<&'static str>,
}

impl App {
    pub fn new(doc: Document, file_path: Option<PathBuf>) -> Self {
        let palette_tab = palette_tab_index(&doc.palette_tab);
        let preview_dark = doc.preview_dark;
        let startup_dir = std::env::current_dir()
            .ok()
            .filter(|p| p.is_dir());
        // A path given on the command line but never written must read as
        // unsaved; a real file shows when it was last written.
        let saved_at = file_path
            .as_ref()
            .and_then(|p| std::fs::metadata(p).ok())
            .and_then(|m| m.modified().ok());
        let status = match &file_path {
            Some(p) if saved_at.is_none() => {
                format!("new file {} · not saved yet", Self::short_path(p))
            }
            Some(p) => format!("opened {}", Self::short_path(p)),
            None => {
                "click-drag draws · wheel scrolls · middle-drag pans · right-click picks".to_string()
            }
        };
        // Tests never read the user's config: stored options, panel sizes or a
        // style library would change layouts and renders under them.
        let options = if cfg!(test) { Options::default() } else { Options::load() };
        Self {
            doc,
            history: History::new(),
            scratch: Layer::new(),
            tool: Tool::Pencil,
            ch: "─".to_string(),
            fg: PaintColor::Theme("foreground".to_string()),
            fg_empty: false,
            bg: None,
            clipboard: Clipboard::default(),
            copy_flash_until: None,
            box_style: draw::BoxStyle::Light,
            box_shapes: true,
            line_shapes: true,
            shape_square: false,
            arrow: false,
            cursor: (0, 0),
            viewport: (0, 0),
            visible: (80, 24),
            term: (80, 24),
            frame: 0,
            timeline_shown: None,
            playback: Playback::default(),
            timeline_edit: None,
            pending_delete_frame: None,
            pending_delete_frame_at: None,
            timeline_rows_scroll: 0,
            timeline_scroll_x: 0,
            scrub_drag: false,
            reorder_drag: None,
            key_drag: None,
            timeline_hover: None,
            timeline_button_hover: None,
            timeline_header_hover: None,
            timeline_cel_hover: None,
            timeline_visible_frames: 8,
            entered: Vec::new(),
            last_canvas_click: None,
            onion_hover: false,
            palette_tab,
            palette_scroll: 0,
            glyph_category: 0,
            palette_search: String::new(),
            search_focused: false,
            bold: false,
            italic: false,
            colors_scroll: 0,
            preview_dark,
            file_dialog: None,
            status_msg: status,
            status_kind: StatusKind::Info,
            status_until: Some(Instant::now() + Duration::from_millis(STATUS_MS)),
            text_buffer: String::new(),
            file_path,
            saved_at,
            recent: if cfg!(test) { Vec::new() } else { Self::read_recent() },
            title_edit: None,
            file_hover: false,
            dirty: false,
            should_quit: false,
            // Tests never read the user's config: stored panel sizes or a
            // style library would change layouts and renders under them.
            last_dir: if cfg!(test) { None } else { Self::read_lastdir() },
            pending_delete_layer: None,
            pending_delete_at: None,
            renaming_layer: None,
            renaming_node: None,
            rename_fresh: false,
            pending_delete_node: None,
            pending_delete_node_at: None,
            collapsed_layers: std::collections::HashSet::new(),
            collapsed_nodes: std::collections::HashSet::new(),
            selected_row: None,
            layer_hover: None,
            layer_drag: None,
            last_tree_click: None,
            layers_scroll: 0,
            tools_scroll: 0,
            widgets_scroll: 0,
            widgets_search: String::new(),
            widgets_search_focused: false,
            widget_style: options.widget_style.clone(),
            styles: if cfg!(test) { StyleLibrary::default() } else { StyleLibrary::load() },
            style_generation: 1,
            style_edit: None,
            pending_delete_style: None,
            browser: None,
            template: None,
            template_scroll: 0,
            template_hover: None,
            pending_template: None,
            builder: None,
            pending_builder: None,
            last_builder_slot: None,
            last_browser_click: None,
            inspector: Inspector::default(),
            inspector_visible: 8,
            widgets_visible: 8,
            widgets_hover: None,
            colors_hover: None,
            startup_dir,
            session_dir: None,
            unsaved: None,
            after_save: None,
            after_discard: None,
            anchor: None,
            drawing: false,
            right_drawing: false,
            scroll_drag: None,
            text_start: None,
            pan_anchor: None,
            pending_widget: None,
            overlay_cache: OverlayCache::default(),
            sel: Sel::None,
            sel_epoch: 0,
            sel_cells_cache: std::cell::RefCell::new(None),
            select_drag: None,
            marquee: None,
            hover: None,
            hover_key: None,
            hover_on_canvas: true,
            gesture_sel: Sel::None,
            options: if cfg!(test) { Options::default() } else { Options::load() },
            resize_hover: None,
            resize_drag: None,
            last_resize_click: None,
            anim_start: Instant::now(),
            edit_menu: None,
            options_open: false,
            settings_section: 0,
            settings_scroll: 0,
            settings_edit: None,
            settings_hover: None,
        }
    }

    /// Show a transient status message for [`STATUS_MS`], then clear it.
    pub fn set_status(&mut self, msg: impl Into<String>) {
        self.status_msg = msg.into();
        self.status_kind = StatusKind::Info;
        self.status_until = Some(Instant::now() + Duration::from_millis(STATUS_MS));
    }

    /// Show an error status: red, and sticky until the next key/mouse press
    /// (`dismiss_error`), so a failure cannot scroll past unnoticed.
    pub fn set_error(&mut self, msg: impl Into<String>) {
        self.status_msg = msg.into();
        self.status_kind = StatusKind::Error;
        self.status_until = None;
    }

    /// Clear a spent info message (called every event-loop tick).
    pub fn expire_status(&mut self) {
        if self.status_until.is_some_and(|until| Instant::now() >= until) {
            self.status_msg.clear();
            self.status_until = None;
        }
    }

    /// A mouse press dismisses a sticky error. Called before the handler, so
    /// the action itself may raise a fresh one.
    pub fn dismiss_error(&mut self) {
        if self.status_kind == StatusKind::Error {
            self.status_msg.clear();
            self.status_kind = StatusKind::Info;
        }
    }

    /// The live status message and whether it is an error. Empty when no
    /// message is showing.
    pub fn status_message(&self) -> Option<(&str, bool)> {
        if self.status_msg.is_empty() {
            return None;
        }
        Some((self.status_msg.as_str(), self.status_kind == StatusKind::Error))
    }

    /// Derived widget art per layer, cached on the history generation, the
    /// style-library generation and (while widgets animate) the animation
    /// phase. `spinner` and a focused `input` caret move on this path; every
    /// static reader (export, clipboard, flatten, pick) uses
    /// [`Self::styled_overlays`] instead.
    pub fn widget_overlays(&self) -> std::cell::Ref<'_, Vec<Layer>> {
        let (phase, anim) = match self.animation_clock() {
            Some((phase, anim, _)) => (Some(phase), Some(anim)),
            None => (None, None),
        };
        self.overlay_cache.get(
            self.history.generation(),
            self.frame,
            self.style_generation,
            &[],
            phase,
            anim,
            &self.doc,
            &self.styles,
        )
    }

    /// Uncached overlays for the current frame resolved through the style
    /// library (composition, picks, copy and flatten).
    pub fn styled_overlays(&self) -> Vec<Layer> {
        omaframe::render::render_frame(
            &self.doc,
            self.frame,
            self.style_source(),
            &[],
            None,
        )
    }

    /// Frames the onion skin ghosts under the current one: nearest previous
    /// frames first, then nearest next ones, up to the Settings `onion frames`
    /// count. Empty while the toggle is off, nothing plays or the document has
    /// a single frame. Each ghost carries its own node overlays.
    pub fn onion_ghosts(&self) -> Vec<(u32, Vec<Layer>)> {
        let count = self.options.onion_frames as u32;
        if !self.options.onion_skin
            || count == 0
            || self.doc.frames.len() < 2
            || self.playback.playing
        {
            return Vec::new();
        }
        let mut frames: Vec<u32> = Vec::new();
        for step in 1..=count {
            if let Some(prev) = self.frame.checked_sub(step) {
                frames.push(prev);
            }
        }
        for step in 1..=count {
            if let Some(next) = self.frame.checked_add(step) {
                frames.push(next);
            }
        }
        let mut out = Vec::new();
        for frame in frames {
            if frame == self.frame || frame as usize >= self.doc.frames.len() {
                continue;
            }
            let overlays = omaframe::render::render_frame(
                &self.doc,
                frame,
                self.style_source(),
                &[],
                None,
            );
            out.push((frame, overlays));
        }
        out
    }

    /// Live canvas animation: the cache phase, the clock and the step it came
    /// from. On an animation the playhead drives widget motion (`now_ms` stays
    /// 0 and no poll is needed); on a single frame the clock does, while the
    /// option is on and nothing plays. `None` when nothing moves.
    fn animation_clock(&self) -> Option<(u64, Anim, Option<u64>)> {
        if self.doc.frames.len() > 1 {
            // The playhead owns the frame: a given frame always draws the same
            // cells, paused on the timeline as well as during playback.
            let anim = Anim {
                now_ms: 0,
                frame: self.frame,
            };
            return Some((self.frame as u64, anim, None));
        }
        // Playback owns the frame: live widget motion would make it
        // non-deterministic, so phase 1 only runs while paused.
        if !self.options.animate_widgets || self.playback.playing {
            return None;
        }
        let step =
            omaframe::widgets::document_animation_step_with(&self.doc, self.style_source())?;
        let now_ms = self.anim_start.elapsed().as_millis() as u64;
        let anim = Anim { now_ms, frame: 0 };
        Some((now_ms / step, anim, Some(step)))
    }

    /// Live clock for panel previews (widgets list, browser): the wall clock
    /// while `animate widgets` is on, `None` for a static preview. Preview art
    /// is view-only and never reaches the document.
    pub fn preview_anim(&self) -> Option<Anim> {
        self.options.animate_widgets.then(|| Anim {
            now_ms: self.anim_start.elapsed().as_millis() as u64,
            frame: 0,
        })
    }

    /// Fastest animated preview on screen (widgets list or the browser), so
    /// the loop only ticks while one is actually visible.
    fn panel_preview_poll_ms(&self) -> Option<u64> {
        self.preview_anim()?;
        if self.browser.is_some() {
            return self.browser_preview_poll_ms();
        }
        if self.builder.is_some()
            || self.template.is_some()
            || self.inspected_widget_id().is_some()
        {
            return None;
        }
        let visible = self.widgets_visible.max(1);
        let window = self.widgets_window(visible);
        let style = self.current_style();
        let mut best: Option<u64> = None;
        for row in window.rows.iter().skip(window.start).take(visible) {
            let kind = match row {
                WidgetsRow::Kind(kind) | WidgetsRow::Snippet(kind, _) => kind,
                _ => continue,
            };
            if let Some(ms) = omaframe::widgets::preview_step_ms(kind, style) {
                best = Some(best.map_or(ms, |b: u64| b.min(ms)));
            }
        }
        best.map(|ms| ms.clamp(16, 120))
    }

    /// Poll cadence for the browser's visible preview cards.
    fn browser_preview_poll_ms(&self) -> Option<u64> {
        let browser = self.browser.as_ref()?;
        let layout = crate::ui::browser_layout(ratatui::layout::Rect::new(
            0,
            0,
            self.term.0,
            self.term.1,
        ))?;
        let height = layout.widgets.height as usize;
        if height == 0 {
            return None;
        }
        let lines = browser_lines(&browser.items, layout.widgets.width as usize);
        let start = browser_scroll(browser.kind_sel, &lines, height);
        let style = self.style_for_name(self.browser_style_name().unwrap_or(""));
        let mut best: Option<u64> = None;
        for line in lines.iter().skip(start).take(height) {
            for cell in &line.cells {
                let Some(item) = cell.item.and_then(|idx| browser.items.get(idx)) else {
                    continue;
                };
                if let Some(ms) = omaframe::widgets::preview_step_ms(&item.kind, style) {
                    best = Some(best.map_or(ms, |b: u64| b.min(ms)));
                }
            }
        }
        best.map(|ms| ms.clamp(16, 120))
    }

    /// Event-loop poll timeout while the canvas animates, `None` for the idle
    /// 250 ms poll. It tracks the fastest moving kind's step (capped so a slow
    /// caret blink still flips soon after its boundary), and only moving
    /// widgets shorten it, so a static document never wakes between events.
    pub fn animation_poll_ms(&self) -> Option<u64> {
        let canvas = self
            .animation_clock()
            .and_then(|(_, _, step)| step)
            .map(|step| step.clamp(16, 120));
        match (canvas, self.builder_preview_poll_ms(), self.panel_preview_poll_ms()) {
            (Some(a), Some(b), Some(c)) => Some(a.min(b).min(c)),
            (Some(a), Some(b), None) | (Some(a), None, Some(b)) => Some(a.min(b)),
            (None, Some(a), Some(b)) => Some(a.min(b)),
            (Some(ms), None, None) | (None, Some(ms), None) | (None, None, Some(ms)) => {
                Some(ms)
            }
            (None, None, None) => None,
        }
    }

    /// Hover hint for the status line, only while nothing else is showing
    /// and no modal/overlay owns the screen.
    pub fn status_hint(&self) -> Option<String> {
        if !self.status_msg.is_empty() || self.overlay_open() {
            return None;
        }
        if self.playback.playing {
            return Some(self.frame_readout());
        }
        if self.resize_hover.is_some() || self.resize_drag.is_some() {
            return Some("drag to resize · double-click resets".to_string());
        }
        // The Settings panel keeps the side panels live, so its own row hints
        // sit alongside theirs.
        if self.options_open {
            if let Some(hint) = self.settings_hint() {
                return Some(hint.to_string());
            }
        }
        if self.file_hover {
            let hint = if self.template.is_some() || self.builder.is_some() {
                "click to rename"
            } else {
                "click name to save as · click folder to change folder"
            };
            return Some(format!("{} · {hint}", self.title_path()));
        }
        if let Some(name) = &self.colors_hover {
            return Some(format!("{name} · left-click fg · right-click bg"));
        }
        if self.onion_hover {
            return Some(if self.options.onion_skin {
                "onion skin on · click to show every layer".to_string()
            } else {
                "onion skin · click to dim other layers".to_string()
            });
        }
        if let Some(hint) = self
            .hover_hint()
            .or_else(|| self.entered_id().map(|_| self.interior_hint()))
        {
            return Some(hint);
        }
        // The timeline keeps its frame readout on the line at rest.
        self.timeline_visible().then(|| self.frame_readout())
    }

    fn overlay_open(&self) -> bool {
        self.file_dialog.is_some()
            || self.unsaved.is_some()
            || self.edit_menu.is_some()
            || self.browser.is_some()
    }

    /// True while a left-button canvas gesture is in flight. Hover previews
    /// freeze during a drag instead of following the pointer.
    pub fn is_drawing(&self) -> bool {
        self.drawing
    }

    pub fn fg_label(&self) -> String {
        if self.fg_empty {
            "empty".to_string()
        } else {
            Self::paint_label(&self.fg)
        }
    }

    /// Color actually painted while the fg pot is empty: the live theme
    /// foreground, so a stroke is still visible.
    pub fn ink(&self) -> PaintColor {
        if self.fg_empty {
            PaintColor::Theme("foreground".to_string())
        } else {
            self.fg.clone()
        }
    }

    /// Background pot label for the status bar (`None` → `"-"`).
    pub fn bg_label(&self) -> String {
        self.bg
            .as_ref()
            .map(Self::paint_label)
            .unwrap_or_else(|| "-".to_string())
    }

    /// Label for a paint colour in statuses (its theme variable name).
    fn paint_label(p: &PaintColor) -> String {
        p.name().to_string()
    }

    /// Resolve the cursor off wide-char continuation guards. The canvas is
    /// infinite: no grid clamping, the cursor roams free.
    pub fn clamp_cursor(&mut self) {
        if self.cursor.0 > 0 && self.canvas_is_continuation(self.cursor.0, self.cursor.1) {
            self.cursor.0 -= 1;
        }
    }

    /// Wide-aware step (horizontal skips continuation guards via the model).
    pub fn move_cursor(&mut self, dx: i32, dy: i32) {
        if dx != 0 {
            self.cursor.0 = self.doc.cursor_step_x(self.cursor.0, self.cursor.1, dx);
        }
        if dy != 0 {
            self.cursor.1 += dy;
        }
        self.clamp_cursor();
    }

    /// Scroll the viewport just enough to keep the cursor visible.
    pub fn ensure_cursor_visible(&mut self, canvas_w: i32, canvas_h: i32) {
        if canvas_w <= 0 || canvas_h <= 0 {
            return;
        }
        // Refresh the known screen size (fill-bucket clamp).
        self.visible = (canvas_w, canvas_h);
        let (cx, cy) = self.cursor;
        let (ox, oy) = self.viewport;
        let mut nox = ox;
        let mut noy = oy;
        if cx < ox {
            nox = cx;
        } else if cx >= ox + canvas_w {
            nox = cx - canvas_w + 1;
        }
        if cy < oy {
            noy = cy;
        } else if cy >= oy + canvas_h {
            noy = cy - canvas_h + 1;
        }
        // Infinite canvas: the viewport roams free (may go negative).
        self.viewport = (nox, noy);
    }

    pub fn start_pan(&mut self, col: u16, row: u16) {
        self.pan_anchor = Some((col, row, self.viewport));
    }

    /// Drag the viewport by the screen delta from the pan anchor.
    pub fn update_pan(&mut self, col: u16, row: u16) {
        if let Some((c0, r0, (ox, oy))) = self.pan_anchor {
            self.viewport = (
                ox - (col as i32 - c0 as i32),
                oy - (row as i32 - r0 as i32),
            );
        }
    }

    pub fn end_pan(&mut self) {
        self.pan_anchor = None;
    }

    /// Clamp a stored scroll offset after moving it `dir` rows. `visible` is
    /// the on-screen row count, so the last content row stays reachable.
    fn scroll_rows(scroll: &mut usize, dir: i32, total_rows: usize, visible: usize) {
        let max = total_rows.saturating_sub(visible.max(1));
        let next = *scroll as i32 + dir;
        *scroll = next.clamp(0, max as i32) as usize;
    }

    /// Press on a draggable panel border. A second press on the same border
    /// inside the double-click window resets that border to its default;
    /// otherwise a resize drag starts.
    pub fn resize_press(&mut self, edge: ResizeEdge) {
        let dbl = matches!(
            self.last_resize_click,
            Some((prev, at)) if prev == edge && at.elapsed().as_millis() < RESIZE_DBLCLICK_MS
        );
        self.last_resize_click = Some((edge, Instant::now()));
        self.resize_hover = Some(edge);
        if dbl {
            self.resize_drag = None;
            self.reset_panel_size(edge);
        } else {
            self.resize_drag = Some(edge);
        }
    }

    fn reset_panel_size(&mut self, edge: ResizeEdge) {
        match edge {
            ResizeEdge::LeftWidth => self.options.panel_left_w = 0,
            ResizeEdge::RightWidth => self.options.panel_right_w = 0,
            ResizeEdge::Tools => self.options.panel_tools_h = 0,
            // The right column's heights are shares of one whole, so either
            // seam restores the default split.
            ResizeEdge::Palette | ResizeEdge::Widgets => {
                self.options.panel_palette_h = 0;
                self.options.panel_widgets_h = 0;
                self.options.panel_layers_h = 0;
            }
            ResizeEdge::Timeline => self.options.panel_timeline_h = 0,
        }
        if !cfg!(test) {
            self.options.save();
        }
        self.set_status("panel size reset");
    }

    /// Store the proportion under the pointer while a resize drag is live.
    /// The layout clamps the result, so the border stops at a box minimum.
    pub fn resize_to(&mut self, areas: &LayoutAreas, col: u16, row: u16) {
        let body = areas.body;
        if body.height == 0 || body.width == 0 {
            return;
        }
        let sizes = self.options.panel_sizes().resolved();
        match self.resize_drag {
            Some(ResizeEdge::LeftWidth) => {
                self.options.panel_left_w = permille(col.saturating_sub(body.x) + 1, body.width);
            }
            Some(ResizeEdge::RightWidth) => {
                self.options.panel_right_w =
                    permille((body.x + body.width).saturating_sub(col), body.width);
            }
            Some(ResizeEdge::Tools) => {
                self.options.panel_tools_h =
                    permille(row.saturating_sub(body.y) + 1, body.height);
            }
            Some(ResizeEdge::Timeline) => {
                // Dragging the seam moves the timeline's top border: whatever
                // sits below the pointer row is the timeline's share.
                let col_bottom = areas.body.y.saturating_add(areas.body.height);
                let column_top = areas.canvas.y.saturating_sub(1);
                let timeline_top = if row <= areas.timeline_edge.y {
                    row.saturating_add(1)
                } else {
                    row
                };
                let timeline_h = col_bottom.saturating_sub(timeline_top);
                let total = col_bottom.saturating_sub(column_top).max(1);
                self.options.panel_timeline_h = permille(timeline_h.max(1), total);
            }
            Some(ResizeEdge::Palette) => {
                let palette = permille(row.saturating_sub(body.y) + 1, body.height);
                self.options.panel_palette_h = palette;
                self.options.panel_layers_h = sizes.layers;
                self.options.panel_widgets_h =
                    1000u16.saturating_sub(palette + sizes.layers).max(1);
            }
            Some(ResizeEdge::Widgets) => {
                // The border sits on the widgets box's bottom row; layers
                // absorbs the change, the palette keeps its share.
                let top = areas.palette_edge.y.saturating_add(1);
                let widgets = permille(row.saturating_sub(top) + 1, body.height);
                self.options.panel_palette_h = sizes.palette;
                self.options.panel_widgets_h = widgets;
                self.options.panel_layers_h =
                    1000u16.saturating_sub(sizes.palette + widgets).max(1);
            }
            None => {}
        }
    }

    /// Release a live resize: one options write per drag.
    pub fn resize_release(&mut self, areas: &LayoutAreas, col: u16, row: u16) {
        if self.resize_drag.take().is_some() && !cfg!(test) {
            self.options.save();
        }
        self.resize_hover = areas.resize_at(col, row);
    }

}

/// Number of permille `part` is of `total`, kept in 1..=1000 so `0` stays the
/// "default" sentinel in the options file.
fn permille(part: u16, total: u16) -> u16 {
    if total == 0 {
        return 1;
    }
    (((part as u32 * 1000 + total as u32 / 2) / total as u32).clamp(1, 1000)) as u16
}

#[cfg(test)]
pub(super) mod test_support {
    use std::path::PathBuf;

    use omaframe::model::{Document, PaintColor};

    pub fn test_doc() -> Document {
        Document::new("t", 80, 24)
    }

    /// Theme variable for an ANSI slot, for legible test colours.
    pub fn theme_name(slot: u8) -> PaintColor {
        PaintColor::theme(omaframe::theme::name_for_slot(slot).expect("slot 0-15"))
    }

    /// Unique temp dir per test (pid-tagged; removed by the test).
    pub fn tempdir(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("omaframe-{}-{}", tag, std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use omaframe::model::Cell;
    use crate::app::test_support::*;

    #[test]
    fn cursor_roams_free_and_off_guards() {
        // Infinite canvas: no grid clamping; wide-char guards resolve to the
        // anchor cell.
        let mut app = App::new(test_doc(), None);
        app.cursor = (999, -5);
        app.clamp_cursor();
        assert_eq!(app.cursor, (999, -5));
        app.cursor = (-3, 99);
        app.clamp_cursor();
        assert_eq!(app.cursor, (-3, 99));

        let mut patch = Layer::new();
        patch.set(5, 5, Cell::new("漢", theme_name(1), None));
        assert!(app.history.commit(&mut app.doc, &patch));
        app.cursor = (6, 5);
        app.clamp_cursor();
        assert_eq!(app.cursor, (5, 5));

        assert_eq!(app.doc.cursor_step_x(4, 5, 1), 5);
        assert_eq!(app.doc.cursor_step_x(5, 5, 1), 7);
        assert_eq!(app.doc.cursor_step_x(7, 5, -1), 5);
    }
}
