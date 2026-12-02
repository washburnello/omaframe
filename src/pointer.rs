//! Mouse pointer shapes through OSC 22: support detection at startup, the
//! shape vocabulary, and the hover-region map built from the app's own
//! hit-tests. Terminals without OSC 22 keep the chrome's recolour language.

use std::io::{self, IsTerminal as _, Write};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use ratatui::layout::Rect;

use crate::app::{App, Handle, InspRow, Pick, Tool, TreeHit};
use crate::options::{Options, PointerMode, RowKind};
use crate::ui::{self, LayoutAreas};

/// Long enough for a terminal to answer a query on a busy pty, short enough
/// that a terminal which never answers costs one blink at startup.
const QUERY_TIMEOUT: Duration = Duration::from_millis(120);
const QUERY: &[u8] = b"\x1b]22;?__current__\x1b\\";

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Shape {
    Default,
    Pointer,
    Text,
    Crosshair,
    Move,
    Grabbing,
    EwResize,
    NsResize,
    NwseResize,
    NeswResize,
    NotAllowed,
}

impl Shape {
    fn name(self) -> &'static str {
        match self {
            Shape::Default => "default",
            Shape::Pointer => "pointer",
            Shape::Text => "text",
            Shape::Crosshair => "crosshair",
            Shape::Move => "move",
            Shape::Grabbing => "grabbing",
            Shape::EwResize => "ew-resize",
            Shape::NsResize => "ns-resize",
            Shape::NwseResize => "nwse-resize",
            Shape::NeswResize => "nesw-resize",
            Shape::NotAllowed => "not-allowed",
        }
    }
}

/// What startup learned, kept for the Settings readout.
#[derive(Clone, Debug)]
pub struct PointerSupport {
    pub supported: bool,
    pub reason: String,
}

static SUPPORT: OnceLock<PointerSupport> = OnceLock::new();
/// Last shape actually written to the terminal (`None` after a reset).
static CURRENT: Mutex<Option<Shape>> = Mutex::new(None);

/// Ask the terminal once, at startup, before the event loop reads stdin.
pub fn detect() -> PointerSupport {
    let support = match query_reply(QUERY_TIMEOUT) {
        Some(_) => PointerSupport {
            supported: true,
            reason: "query reply".to_string(),
        },
        None => fallback_support(),
    };
    let _ = SUPPORT.set(support);
    SUPPORT.get().cloned().unwrap_or_else(|| PointerSupport {
        supported: false,
        reason: "not detected".to_string(),
    })
}

pub fn support() -> Option<&'static PointerSupport> {
    SUPPORT.get()
}

/// On/off overrides detection; auto follows it.
pub fn effective(mode: PointerMode) -> bool {
    match mode {
        PointerMode::On => true,
        PointerMode::Off => false,
        PointerMode::Auto => support().is_some_and(|s| s.supported),
    }
}

/// Settings ▸ About value: detection plus the effective override.
pub fn status_text(mode: PointerMode) -> String {
    let (state, reason) = match support() {
        Some(s) if s.supported => ("supported", s.reason.as_str()),
        Some(s) => ("unsupported", s.reason.as_str()),
        None => ("unavailable", "not detected"),
    };
    match mode {
        PointerMode::Auto => format!("{state} ({reason})"),
        PointerMode::On => format!("on · {state} ({reason})"),
        PointerMode::Off => format!("off · {state} ({reason})"),
    }
}

/// Follow an options change: turning shapes off (or auto under a terminal
/// that cannot show them) must hand the pointer back immediately.
pub fn sync(options: &Options) {
    if !effective(options.pointer_shapes) {
        clear();
    }
}

/// Emit the shape for the cell the pointer is over. Called once per mouse
/// event, after the app has updated its hover state.
pub fn update(app: &App, areas: &LayoutAreas, col: u16, row: u16) {
    if !effective(app.options.pointer_shapes) {
        clear();
        return;
    }
    let shape = pointer_for(app, areas, col, row);
    let mut current = lock();
    if *current == Some(shape) {
        return;
    }
    *current = Some(shape);
    write_shape(shape.name());
}

/// Reset to the terminal's own pointer. Used on exit and in the panic path.
pub fn reset() {
    *lock() = None;
    write_shape("");
}

fn clear() {
    if lock().take().is_some() {
        write_shape("");
    }
}

fn lock() -> std::sync::MutexGuard<'static, Option<Shape>> {
    CURRENT.lock().unwrap_or_else(|e| e.into_inner())
}

fn write_shape(name: &str) {
    if !io::stdout().is_terminal() {
        return;
    }
    let mut out = io::stdout().lock();
    let _ = write!(out, "\x1b]22;{name}\x1b\\");
    let _ = out.flush();
}

// ---------------------------------------------------------------------------
// Detection
// ---------------------------------------------------------------------------

/// Bare libc read: crossterm parses an OSC 22 reply as ordinary keypresses,
/// so the reply must be consumed before the event loop sees it.
fn query_reply(timeout: Duration) -> Option<String> {
    if !io::stdin().is_terminal() || pending_input() {
        return None;
    }
    {
        let mut out = io::stdout().lock();
        out.write_all(QUERY).ok()?;
        out.flush().ok()?;
    }
    let deadline = Instant::now() + timeout;
    let mut buf: Vec<u8> = Vec::with_capacity(16);
    while Instant::now() < deadline {
        let remaining = deadline.saturating_duration_since(Instant::now());
        let wait_ms = (remaining.as_millis().min(i32::MAX as u128) as i32).max(1);
        let mut pfd = libc::pollfd {
            fd: libc::STDIN_FILENO,
            events: libc::POLLIN,
            revents: 0,
        };
        // SAFETY: poll only reads/writes the one `pollfd` passed by pointer.
        let ready = unsafe { libc::poll(&mut pfd, 1, wait_ms) };
        if ready == 0 {
            break;
        }
        if ready < 0 {
            if io::Error::last_os_error().kind() == io::ErrorKind::Interrupted {
                continue;
            }
            break;
        }
        let mut byte = [0u8; 1];
        // SAFETY: read writes exactly one byte into the stack buffer.
        let n = unsafe { libc::read(libc::STDIN_FILENO, byte.as_mut_ptr().cast(), 1) };
        if n <= 0 {
            break;
        }
        buf.push(byte[0]);
        if let Some(name) = parse_reply(&buf) {
            return Some(name);
        }
        if !could_be_reply(&buf) {
            break;
        }
    }
    None
}

/// Bytes queued before the query are user input, not a reply; leave them for
/// the event loop rather than eating a keystroke.
fn pending_input() -> bool {
    let mut pfd = libc::pollfd {
        fd: libc::STDIN_FILENO,
        events: libc::POLLIN,
        revents: 0,
    };
    // SAFETY: poll only reads/writes the one `pollfd` passed by pointer.
    (unsafe { libc::poll(&mut pfd, 1, 0) }) > 0
}

/// `ESC ] 22 ; <name> ESC \` (or BEL-terminated). The name may be empty: a
/// terminal answering `ESC ] 22 ; ESC \` still proves it speaks OSC 22.
fn parse_reply(buf: &[u8]) -> Option<String> {
    const PREFIX: &[u8] = b"\x1b]22;";
    let rest = buf.strip_prefix(PREFIX)?;
    let end = rest
        .iter()
        .position(|b| *b == 0x07)
        .or_else(|| rest.windows(2).position(|w| w == b"\x1b\\"))?;
    Some(String::from_utf8_lossy(&rest[..end]).trim().to_string())
}

fn could_be_reply(buf: &[u8]) -> bool {
    const PREFIX: &[u8] = b"\x1b]22;";
    if buf.len() <= PREFIX.len() {
        return PREFIX.starts_with(buf);
    }
    let Some(rest) = buf.strip_prefix(PREFIX) else {
        return false;
    };
    match rest.iter().position(|b| *b == 0x1b) {
        None => true,
        // A lone ESC may be the first half of the ST terminator.
        Some(i) => i + 1 == rest.len(),
    }
}

/// No reply: trust env hints only outside multiplexers, and only for
/// terminals known to implement OSC 22.
fn fallback_support() -> PointerSupport {
    let env = |key: &str| std::env::var(key).ok().filter(|v| !v.is_empty());
    let term = env("TERM").unwrap_or_default();
    let program = env("TERM_PROGRAM").unwrap_or_default();
    if env("TMUX").is_some() || env("ZELLIJ").is_some() || env("STY").is_some() {
        return unsupported("multiplexer, no reply");
    }
    if term.starts_with("alacritty")
        || program == "Alacritty"
        || std::env::vars_os().any(|(k, _)| k.to_string_lossy().starts_with("ALACRITTY_"))
    {
        return unsupported("alacritty");
    }
    let known_program = matches!(
        program.as_str(),
        "" | "ghostty" | "WezTerm" | "kitty" | "foot"
    );
    if !known_program {
        return unsupported(&format!("{program}, no reply"));
    }
    if term == "xterm-kitty" || env("KITTY_WINDOW_ID").is_some() {
        return supported("kitty");
    }
    if program == "ghostty" || env("GHOSTTY_RESOURCES_DIR").is_some() {
        return supported("ghostty");
    }
    if term.starts_with("foot") {
        return supported("foot");
    }
    if program == "WezTerm" {
        return supported("wezterm");
    }
    if env("XTERM_VERSION").is_some() {
        return supported("xterm");
    }
    unsupported("no reply")
}

fn supported(reason: &str) -> PointerSupport {
    PointerSupport {
        supported: true,
        reason: reason.to_string(),
    }
}

fn unsupported(reason: &str) -> PointerSupport {
    PointerSupport {
        supported: false,
        reason: reason.to_string(),
    }
}

// ---------------------------------------------------------------------------
// Region map
// ---------------------------------------------------------------------------

/// The pointer shape for a screen cell. Kept as one function so new regions
/// (the Move tool, P4 tools) only add a match arm.
pub fn pointer_for(app: &App, areas: &LayoutAreas, col: u16, row: u16) -> Shape {
    let term = terminal_rect(areas);
    if app.edit_menu.is_some() {
        return edit_menu_shape(areas, col, row);
    }
    if app.browser.is_some() {
        return browser_shape(app, term, col, row);
    }
    if app.file_dialog.is_some() || app.unsaved.is_some() {
        return modal_shape(app, term, col, row);
    }
    if app.options_open {
        return settings_shape(app, areas, col, row);
    }
    chrome_shape(app, areas, col, row)
}

fn terminal_rect(areas: &LayoutAreas) -> Rect {
    Rect::new(
        areas.body.x,
        0,
        areas.status.width,
        areas.status.y.saturating_add(areas.status.height),
    )
}

fn edit_menu_shape(areas: &LayoutAreas, col: u16, row: u16) -> Shape {
    if ui::hit_edit_menu(areas, col, row).is_some() {
        Shape::Pointer
    } else {
        Shape::Default
    }
}

fn browser_shape(app: &App, term: Rect, col: u16, row: u16) -> Shape {
    let Some(layout) = ui::browser_layout(term) else {
        return Shape::Default;
    };
    if ui::hit_browser_action(&layout, app, col, row).is_some()
        || ui::hit_browser_style(&layout, app, col, row).is_some()
        || ui::hit_browser_widget(&layout, app, col, row).is_some()
        || on_bar(layout.styles, col, row)
        || on_bar(layout.widgets, col, row)
    {
        return Shape::Pointer;
    }
    Shape::Default
}

fn modal_shape(app: &App, term: Rect, col: u16, row: u16) -> Shape {
    if let Some(dlg) = app.file_dialog.as_ref() {
        let Some(layout) = ui::dialog_layout(term) else {
            return Shape::Default;
        };
        if ui::hit_dialog_path(&layout, col, row) {
            return Shape::Text;
        }
        if ui::dialog_folder_row_rect(&layout, dlg).is_some_and(|r| ui::contains(r, col, row)) {
            return Shape::Text;
        }
        if ui::hit_dialog_button(&layout, dlg.mode, col, row).is_some()
            || ui::hit_dialog_sidebar(&layout, dlg, col, row).is_some()
            || ui::hit_dialog_list(&layout, dlg, col, row).is_some()
            || on_bar(ui::dialog_entries_rect(&layout, dlg), col, row)
        {
            return Shape::Pointer;
        }
        return Shape::Default;
    }
    if app.unsaved.is_some() {
        if let Some(layout) = ui::unsaved_layout(term, app.dirty) {
            if ui::hit_unsaved_button(&layout, col, row).is_some() {
                return Shape::Pointer;
            }
        }
    }
    Shape::Default
}

/// The Settings panel replaces the canvas box only; side panels keep working.
/// Outside the panel's outer rect the ordinary chrome map applies.
fn settings_shape(app: &App, areas: &LayoutAreas, col: u16, row: u16) -> Shape {
    if let Some(layout) = ui::settings_layout(areas) {
        if ui::contains(layout.outer, col, row) {
            if ui::hit_settings_close(&layout, col, row)
                || ui::hit_settings_section(&layout, col, row).is_some()
            {
                return Shape::Pointer;
            }
            if let Some(def) = ui::hit_settings_row(areas, app, col, row) {
                return match def.kind {
                    RowKind::Number { .. } => Shape::Text,
                    RowKind::Info => Shape::Default,
                    RowKind::Toggle | RowKind::Choice | RowKind::Action => Shape::Pointer,
                };
            }
            return if on_bar(layout.rows, col, row) {
                Shape::Pointer
            } else {
                Shape::Default
            };
        }
    }
    chrome_shape(app, areas, col, row)
}

fn chrome_shape(app: &App, areas: &LayoutAreas, col: u16, row: u16) -> Shape {
    // Title-bar buttons on a seam row own their cells before the seam does.
    if ui::hit_layer_onion(areas, col, row) || ui::hit_layer_reorder(areas, col, row).is_some() {
        return Shape::Pointer;
    }
    // The timeline's `▸ frames` affordance sits on the canvas bottom border
    // (a seam row), so it is claimed before the resize cursor.
    if ui::hit_canvas_frames(areas, app, col, row) {
        return Shape::Pointer;
    }
    if let Some(edge) = areas.resize_at(col, row) {
        return match edge {
            ui::ResizeEdge::LeftWidth | ui::ResizeEdge::RightWidth => Shape::EwResize,
            ui::ResizeEdge::Tools
            | ui::ResizeEdge::Palette
            | ui::ResizeEdge::Widgets
            | ui::ResizeEdge::Timeline => Shape::NsResize,
        };
    }
    if let Some(shape) = timeline_shape(app, areas, col, row) {
        return shape;
    }
    if ui::hit_menu(areas, col, row).is_some() {
        return Shape::Pointer;
    }
    if let Some(hit) = ui::hit_file_row(areas, app, col, row) {
        return match hit {
            ui::FileRowHit::CreateFolder => Shape::Pointer,
            ui::FileRowHit::Name | ui::FileRowHit::Dir => Shape::Text,
        };
    }
    if app.title_edit_active() && ui::contains(areas.menu_file, col, row) {
        return Shape::Text;
    }
    if ui::contains(areas.tools, col, row) && ui::bar_column(areas.tools, col) {
        return Shape::Pointer;
    }
    if ui::contains(areas.colors, col, row) && ui::bar_column(areas.colors, col) {
        return Shape::Pointer;
    }
    if ui::hit_palette_scroll(areas, app, col, row).is_some()
        || (ui::contains(areas.palette_grid, col, row) && ui::bar_column(areas.palette_grid, col))
    {
        return Shape::Pointer;
    }
    if ui::contains(areas.layer_rows, col, row) && ui::bar_column(areas.layer_rows, col) {
        return Shape::Pointer;
    }
    if widgets_bar(app, areas, col, row) {
        return Shape::Pointer;
    }
    if ui::hit_tool(areas, app.tool, app.tools_scroll, col, row).is_some()
        || ui::hit_colors(areas, app, col, row).is_some()
    {
        return Shape::Pointer;
    }
    if ui::hit_palette_tab(areas, col, row).is_some()
        || ui::hit_palette_groups(areas, col, row).is_some()
    {
        return Shape::Pointer;
    }
    if ui::hit_search_field(areas, col, row) {
        return Shape::Text;
    }
    if ui::hit_palette_grid(areas, app, col, row).is_some() {
        return Shape::Pointer;
    }
    if let Some(shape) = widgets_shape(app, areas, col, row) {
        return shape;
    }
    if let Some(hit) = layers_hit(app, areas, col, row) {
        return hit;
    }
    if let Some(pos) = ui::hit_canvas(areas, app, col, row) {
        return canvas_shape(app, pos);
    }
    Shape::Default
}

/// Timeline: a live fps/duration field is text; toolbar buttons, frame
/// headers, canvas rows, cels and the scrollbar are pointer targets.
fn timeline_shape(app: &App, areas: &LayoutAreas, col: u16, row: u16) -> Option<Shape> {
    if !app.timeline_visible() {
        return None;
    }
    if app.timeline_edit_active() {
        if let Some(g) = ui::timeline_geom(areas, app) {
            if ui::contains(g.toolbar, col, row) {
                return Some(Shape::Text);
            }
        }
    }
    if let Some(g) = ui::timeline_geom(areas, app) {
        if ui::contains(g.rows, col, row) && ui::bar_column(g.rows, col) {
            return Some(Shape::Pointer);
        }
    }
    match ui::hit_timeline(areas, app, col, row)? {
        ui::TimelineHit::Button(button) if button.clickable() => Some(Shape::Pointer),
        ui::TimelineHit::Button(_) => Some(Shape::Default),
        ui::TimelineHit::Header(_)
        | ui::TimelineHit::RowLabel(_)
        | ui::TimelineHit::Cel(_, _)
        | ui::TimelineHit::Bar(_) => Some(Shape::Pointer),
    }
}

fn widgets_bar(app: &App, areas: &LayoutAreas, col: u16, row: u16) -> bool {
    let rect = if app.builder.is_some() {
        ui::builder_bar(areas, app).0
    } else if app.template.is_some() {
        ui::template_bar(areas, app).0
    } else if app.inspected_widget_id().is_some() {
        areas.widget_rows
    } else {
        ui::widgets_list_rect(areas)
    };
    ui::contains(rect, col, row) && ui::bar_column(rect, col)
}

fn widgets_shape(app: &App, areas: &LayoutAreas, col: u16, row: u16) -> Option<Shape> {
    if app.builder.is_some() {
        let hit = ui::hit_builder(areas, app, col, row)?;
        return Some(match hit {
            ui::BuilderHit::Name
            | ui::BuilderHit::Category
            | ui::BuilderHit::FrameMs
            | ui::BuilderHit::Fps => Shape::Text,
            _ => Shape::Pointer,
        });
    }
    if app.template.is_some() {
        // Read-only slot panel: only the bar is interactive.
        return None;
    }
    if app.inspected_widget_id().is_some() {
        let hit = ui::hit_inspector(areas, app, col, row)?;
        if hit.delete || hit.diamond || hit.interp {
            return Some(Shape::Pointer);
        }
        return Some(
            app.inspector_rows()
                .get(hit.row)
                .map_or(Shape::Default, inspector_shape),
        );
    }
    if app.style_edit_active() && row == areas.widget_rows.y {
        return Some(Shape::Text);
    }
    if ui::hit_style_picker(areas, col, row).is_some() {
        return Some(Shape::Pointer);
    }
    if ui::hit_widgets_search(areas, col, row) {
        return Some(Shape::Text);
    }
    if ui::hit_widgets(areas, app, col, row).is_some() {
        return Some(Shape::Pointer);
    }
    None
}

/// Text-shaped inspector rows are the inline edits; bools/enums and the
/// colour roles are click-to-cycle chrome.
fn inspector_shape(row: &InspRow) -> Shape {
    match row {
        InspRow::Field(f) => match f.ty {
            omaframe::widgets::FieldType::Text | omaframe::widgets::FieldType::Int { .. } => {
                Shape::Text
            }
            _ => Shape::Pointer,
        },
        InspRow::ListItem { .. } | InspRow::Slot(_) => Shape::Text,
        InspRow::ListHeader(_) | InspRow::ListAdd(_) | InspRow::Style | InspRow::Role(_) => {
            Shape::Pointer
        }
        InspRow::Kind | InspRow::RolesHeader => Shape::Default,
    }
}

fn layers_hit(app: &App, areas: &LayoutAreas, col: u16, row: u16) -> Option<Shape> {
    let n = app.doc.layers.len();
    let content_w = ui::layers_content_w(areas, n);
    let hit = ui::hit_layer_panel(areas, app, content_w, col, row)?;
    let renaming_layer = app.renaming_layer.as_ref().map(|(idx, _)| *idx);
    let renaming_node = app.renaming_node.as_ref().map(|(id, _)| *id);
    Some(match hit {
        TreeHit::NameLayer(idx) | TreeHit::BodyLayer(idx) if renaming_layer == Some(idx) => {
            Shape::Text
        }
        TreeHit::NameNode(id) | TreeHit::BodyNode(id) if renaming_node == Some(id) => Shape::Text,
        _ => Shape::Pointer,
    })
}

fn canvas_shape(app: &App, pos: (i32, i32)) -> Shape {
    match app.tool {
        Tool::Select => select_shape(app, pos),
        Tool::Move => move_shape(app, pos),
        Tool::Erase => {
            if app.object_at(pos).is_some() {
                Shape::NotAllowed
            } else {
                Shape::Crosshair
            }
        }
        Tool::Text => Shape::Text,
        Tool::Pan => Shape::Default,
        Tool::Pencil | Tool::Box | Tool::Line | Tool::Color | Tool::Fill | Tool::Dropper => {
            Shape::Crosshair
        }
    }
}

/// Select works on cells: a run or the live cell selection drags, empty
/// space bands.
fn select_shape(app: &App, pos: (i32, i32)) -> Shape {
    let Some(hover) = app.hover.as_ref() else {
        return Shape::Default;
    };
    if hover.cell != pos {
        return Shape::Default;
    }
    match hover.pick {
        Pick::Handle(h) => handle_shape(h),
        Pick::CellRun(_) | Pick::InsideSelection => {
            if app.is_drawing() {
                Shape::Grabbing
            } else {
                Shape::Move
            }
        }
        Pick::Object(_) | Pick::Empty => Shape::Default,
    }
}

/// Move works on objects: an object or the selection drags, handles resize or
/// drag a line end.
fn move_shape(app: &App, pos: (i32, i32)) -> Shape {
    let Some(hover) = app.hover.as_ref() else {
        return Shape::Default;
    };
    if hover.cell != pos {
        return Shape::Default;
    }
    match hover.pick {
        Pick::Handle(h) => handle_shape(h),
        Pick::Object(_) | Pick::InsideSelection => {
            if app.is_drawing() {
                Shape::Grabbing
            } else {
                Shape::Move
            }
        }
        Pick::CellRun(_) | Pick::Empty => Shape::Default,
    }
}

fn handle_shape(h: Handle) -> Shape {
    match h {
        Handle::NW | Handle::SE | Handle::EndA | Handle::EndB => Shape::NwseResize,
        Handle::NE | Handle::SW => Shape::NeswResize,
        Handle::N | Handle::S => Shape::NsResize,
        Handle::E | Handle::W => Shape::EwResize,
    }
}

fn on_bar(rect: Rect, col: u16, row: u16) -> bool {
    ui::contains(rect, col, row) && ui::bar_column(rect, col)
}
