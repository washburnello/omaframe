//! Modal file dialog and the unsaved-changes choice: their layouts,
//! hit-tests and renderers.

use ratatui::{
    layout::Rect,
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::Paragraph,
    Frame,
};

use omaframe::theme;

use crate::app::{fs_glyphs, App, DialogMode, DialogPurpose, FileDialog};
use crate::ui::frame::{
    disp_w, draw_scrollbar, fit_to, modal_frame, modal_top, tool_var, truncate_to, BarInk,
};
use crate::ui::geometry::{bar_column, contains, hit_bar, BarHit, MIN_H, MIN_W};

/// Modal cap sizes: the dialog is `min(75, w-4)` × `min(28, h-2)`.
pub const DLG_MAX_W: u16 = 75;
pub const DLG_MAX_H: u16 = 28;
/// Places-sidebar width (inner columns, icon + label).
pub const DLG_SIDEBAR_W: u16 = 19;
/// All three bottom button boxes are 11 wide × 3 tall rounded boxes.
pub const DLG_BTN_W: u16 = 11;
/// Size column content width (right-aligned, e.g. `"   14kb"`).
pub const DLG_SIZE_W: u16 = 7;
/// Modified column content width (`" "` + 10-char date).
pub const DLG_MOD_W: u16 = 11;
/// Name column width the narrow layout keeps before dropping Size/Modified.
const DLG_NAME_MIN_W: usize = 24;
/// Minimum outer width: chrome (45) + the name minimum.
const DLG_MIN_W: u16 = 53;
/// Minimum outer height: 10 chrome rows + 3 data rows.
const DLG_MIN_H: u16 = 13;

/// Screen rects for the modal file dialog. `msg_row` is always reserved (one
/// row, blank while clean) so the list never jumps; `list` covers every data
/// row, `folder_row` the inline new-folder name row inside it.
#[derive(Clone, Copy, Debug)]
pub struct DialogLayout {
    pub outer: Rect,
    pub cancel: Rect,
    pub folder: Rect,
    pub save: Rect,
    pub path_row: Rect,
    pub msg_row: Rect,
    pub sidebar: Rect,
    pub list: Rect,
}

impl DialogLayout {
    /// Size/Modified are dropped on narrow dialogs so names keep ≥24 cells.
    pub fn show_meta(&self) -> bool {
        (self.outer.width as usize).saturating_sub(45) >= DLG_NAME_MIN_W
    }

    /// Name column content width.
    pub fn name_w(&self) -> usize {
        if self.show_meta() {
            self.outer.width as usize - 45
        } else {
            self.list.width.saturating_sub(2) as usize
        }
    }
}

/// Centered modal `min(75, w-4)` × `min(28, h-2)`; `None` when the area is
/// below the 60×17 minimum or the dialog would shrink past 53×13.
///
/// At 75×28: `path_row` at `y+1`; header at `y+3`; rule at `y+4`; entries at
/// `y+5..y+5+data` with `data = dh-11`; message row at `y+dh-6`; bottom
/// divider at `y+dh-5`; button boxes at `y+dh-4` (`Cancel` at `x+2`, confirm
/// right-aligned at `x+dw-2`, `+Folder` in the 3-gap before it).
pub fn dialog_layout(area: Rect) -> Option<DialogLayout> {
    if area.width < MIN_W || area.height < MIN_H {
        return None;
    }
    let dw = DLG_MAX_W.min(area.width.saturating_sub(4));
    let dh = DLG_MAX_H.min(area.height.saturating_sub(2));
    if dw < DLG_MIN_W || dh < DLG_MIN_H {
        return None;
    }
    let x = area.x + (area.width - dw) / 2;
    let y = area.y + (area.height - dh) / 2;
    let data_h = dh - 11;
    let save_x = x + dw - 2 - DLG_BTN_W;
    let btn_y = y + dh - 4;
    Some(DialogLayout {
        outer: Rect::new(x, y, dw, dh),
        cancel: Rect::new(x + 2, btn_y, DLG_BTN_W, 3),
        folder: Rect::new(save_x - DLG_BTN_W - 3, btn_y, DLG_BTN_W, 3),
        save: Rect::new(save_x, btn_y, DLG_BTN_W, 3),
        path_row: Rect::new(x, y + 1, dw, 1),
        msg_row: Rect::new(x, y + 5 + data_h, dw, 1),
        sidebar: Rect::new(x + 1, y + 5, DLG_SIDEBAR_W, data_h),
        list: Rect::new(x + 20, y + 5, dw.saturating_sub(21), data_h),
    })
}

/// Layout for the live dialog (the message row is always reserved).
pub fn dialog_layout_for(app: &App, area: Rect) -> Option<DialogLayout> {
    app.file_dialog.as_ref()?;
    dialog_layout(area)
}

/// Which bottom-row button a click hit, if any.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum DialogButton {
    Cancel,
    Folder,
    Save,
}

/// Map a click to a bottom button box (full 11×3 boxes). `+Folder` only
/// exists in Save pickers.
pub fn hit_dialog_button(
    layout: &DialogLayout,
    mode: DialogMode,
    col: u16,
    row: u16,
) -> Option<DialogButton> {
    if contains(layout.cancel, col, row) {
        Some(DialogButton::Cancel)
    } else if mode == DialogMode::Save && contains(layout.folder, col, row) {
        Some(DialogButton::Folder)
    } else if contains(layout.save, col, row) {
        Some(DialogButton::Save)
    } else {
        None
    }
}

/// The entries list rect: the whole list minus the inline new-folder row.
pub fn dialog_entries_rect(layout: &DialogLayout, dlg: &FileDialog) -> Rect {
    let skip = u16::from(dlg.new_folder.is_some()).min(layout.list.height);
    Rect::new(
        layout.list.x,
        layout.list.y + skip,
        layout.list.width,
        layout.list.height - skip,
    )
}

/// The inline new-folder name row, when it is up.
pub fn dialog_folder_row_rect(layout: &DialogLayout, dlg: &FileDialog) -> Option<Rect> {
    dlg.new_folder.as_ref()?;
    (layout.list.height > 0).then(|| Rect::new(layout.list.x, layout.list.y, layout.list.width, 1))
}

/// Map a click on the file-list scrollbar (the entries rows only).
pub fn hit_dialog_bar(
    layout: &DialogLayout,
    dlg: &FileDialog,
    col: u16,
    row: u16,
) -> Option<BarHit> {
    let rect = dialog_entries_rect(layout, dlg);
    let start = dialog_list_start(dlg, rect.height);
    hit_bar(rect, dlg.entries.len(), start, col, row)
}

/// True when the cell is inside the entries list (wheel scrolling).
pub fn over_dialog_list(layout: &DialogLayout, dlg: &FileDialog, col: u16, row: u16) -> bool {
    contains(dialog_entries_rect(layout, dlg), col, row)
}

/// True when the cell is on the path row: clicking it focuses the field.
pub fn hit_dialog_path(layout: &DialogLayout, col: u16, row: u16) -> bool {
    contains(layout.path_row, col, row)
}

/// Map a click in the Places sidebar to a `FileDialog::sidebar` index.
pub fn hit_dialog_sidebar(
    layout: &DialogLayout,
    dlg: &FileDialog,
    col: u16,
    row: u16,
) -> Option<usize> {
    if !contains(layout.sidebar, col, row) {
        return None;
    }
    let idx = (row - layout.sidebar.y) as usize;
    (idx < dlg.sidebar.len()).then_some(idx)
}

/// First visible entry row. Derived from `(selected, height)` so the window
/// follows the highlight and render and hit-testing cannot disagree.
pub fn dialog_list_start(dlg: &FileDialog, height: u16) -> usize {
    let h = height as usize;
    if h == 0 {
        return 0;
    }
    let sel = dlg.selected.unwrap_or(0);
    let max_start = dlg.entries.len().saturating_sub(h);
    sel.saturating_sub(h.saturating_sub(1)).min(max_start)
}

/// Map a click in the entries list to a `FileDialog::entries` index.
pub fn hit_dialog_list(
    layout: &DialogLayout,
    dlg: &FileDialog,
    col: u16,
    row: u16,
) -> Option<usize> {
    let rect = dialog_entries_rect(layout, dlg);
    if !contains(rect, col, row) || bar_column(rect, col) {
        return None;
    }
    let start = dialog_list_start(dlg, rect.height);
    let idx = start + (row - rect.y) as usize;
    (idx < dlg.entries.len()).then_some(idx)
}

/// Fixed unsaved-changes modal: title, blank, subject, action, blank, then
/// three 13-wide rounded button boxes with 2-cell margins and 1-cell gaps.
pub const UNSAVED_W: u16 = 47;
pub const UNSAVED_H: u16 = 10;
/// Button box width (11 inner + 2 border).
const UNSAVED_BTN_W: u16 = 13;

/// Screen rects for the unsaved-work modal. `discard` is zero-width for the
/// clean-doc quit confirmation, which offers only Quit and Cancel.
#[derive(Clone, Copy, Debug)]
pub struct UnsavedLayout {
    pub outer: Rect,
    pub save: Rect,
    pub discard: Rect,
    pub cancel: Rect,
}

pub fn unsaved_layout(area: Rect, dirty: bool) -> Option<UnsavedLayout> {
    if area.width < MIN_W || area.height < MIN_H {
        return None;
    }
    let (w, h) = (UNSAVED_W, UNSAVED_H);
    if area.width < w + 2 || area.height < h + 2 {
        return None;
    }
    let x = area.x + (area.width - w) / 2;
    let y = area.y + (area.height - h) / 2;
    let (save, discard, cancel) = if dirty {
        (
            Rect::new(x + 2, y + 5, UNSAVED_BTN_W, 3),
            Rect::new(x + 16, y + 5, UNSAVED_BTN_W, 3),
            Rect::new(x + 30, y + 5, UNSAVED_BTN_W, 3),
        )
    } else {
        (
            Rect::new(x + 10, y + 5, UNSAVED_BTN_W, 3),
            Rect::new(x + 10, y + 5, 0, 0),
            Rect::new(x + 24, y + 5, UNSAVED_BTN_W, 3),
        )
    };
    Some(UnsavedLayout {
        outer: Rect::new(x, y, w, h),
        save,
        discard,
        cancel,
    })
}

/// Which unsaved-modal button a click hit, if any.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum UnsavedButton {
    Save,
    Discard,
    Cancel,
}

/// Map a click to an unsaved-modal button. It owns the screen while open.
pub fn hit_unsaved_button(layout: &UnsavedLayout, col: u16, row: u16) -> Option<UnsavedButton> {
    if contains(layout.save, col, row) {
        Some(UnsavedButton::Save)
    } else if layout.discard.width > 0 && contains(layout.discard, col, row) {
        Some(UnsavedButton::Discard)
    } else if contains(layout.cancel, col, row) {
        Some(UnsavedButton::Cancel)
    } else {
        None
    }
}

/// Size cell for the dialog list: blank for dirs, then lowercase
/// `b`/`kb`/`mb`/`gb`, integer when exact and one decimal otherwise.
fn human_size(size: u64, is_dir: bool) -> String {
    if is_dir {
        return String::new();
    }
    const KB: u64 = 1024;
    const MB: u64 = 1024 * 1024;
    const GB: u64 = 1024 * 1024 * 1024;
    if size < KB {
        format!("{size} b")
    } else if size < MB {
        exact_or_1dp(size, KB, "kb")
    } else if size < GB {
        exact_or_1dp(size, MB, "mb")
    } else {
        exact_or_1dp(size, GB, "gb")
    }
}

/// Integer size when the bytes are an exact multiple of the unit,
/// else one decimal (`14336 → "14kb"`, `1536 → "1.5kb"`).
fn exact_or_1dp(size: u64, unit: u64, suffix: &str) -> String {
    if size.is_multiple_of(unit) {
        format!("{}{suffix}", size / unit)
    } else {
        format!("{:.1}{suffix}", size as f64 / unit as f64)
    }
}

/// Inline message for the dialog's reserved message row: failures first,
/// then the overwrite alarm. `None` leaves the row blank.
fn dialog_message(dlg: &FileDialog, armed: bool) -> Option<String> {
    if let Some(err) = dlg.error.as_deref() {
        return Some(err.to_string());
    }
    if armed {
        let name = dlg
            .target()
            .ok()
            .as_ref()
            .and_then(|p| p.file_name())
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        return Some(format!(
            "'{name}' exists · click Overwrite again to replace · Esc cancels"
        ));
    }
    None
}

/// Center `label` in a `w`-wide box interior (leading floor, e.g.
/// `"Cancel"` in 11 → `"  Cancel   "`).
fn center_label(label: &str, w: usize) -> String {
    let lw = disp_w(label);
    let lead = w.saturating_sub(lw) / 2;
    let mut out = " ".repeat(lead) + label;
    while disp_w(&out) < w {
        out.push(' ');
    }
    truncate_to(&out, w).to_string()
}

/// Dim backdrop: blank every cell behind a modal and reset it to the app
/// background, so the layout underneath recedes completely (symbols and
/// styles; `clear_modal_rect` alone keeps the glyphs).
fn clear_backdrop(f: &mut Frame, area: Rect, t: &theme::Theme) {
    let base = Style::default()
        .fg(t.fg)
        .bg(t.bg)
        .remove_modifier(Modifier::all());
    let buf = f.buffer_mut();
    let full = buf.area;
    // The status line is chrome, not layout: keep it readable under the dim.
    let h = area.height.saturating_sub(1);
    for y in area.y..area.y.saturating_add(h).min(full.height) {
        for x in area.x..area.x.saturating_add(area.width).min(full.width) {
            let cell = &mut buf[(x, y)];
            cell.set_symbol(" ").set_style(base);
        }
    }
}

pub(crate) fn render_dialog(f: &mut Frame, area: Rect, app: &App, t: &theme::Theme) {
    // The unsaved-work choice owns the screen while parked: it renders
    // instead of (never under) the file dialog.
    if app.unsaved.is_some() {
        render_unsaved(f, area, app, t);
        return;
    }
    let Some(dlg) = app.file_dialog.as_ref() else {
        return;
    };
    let armed = app.overwrite_armed().is_some();
    let Some(l) = dialog_layout(area) else {
        return;
    };
    // Dim backdrop: the layout behind the modal recedes entirely.
    clear_backdrop(f, area, t);

    let dark = Style::default().fg(tool_var(t, "dark_foreground"));
    let edge = dark;
    let faint = Style::default().fg(tool_var(t, "muted"));
    let text = Style::default().fg(tool_var(t, "foreground"));
    let light = Style::default().fg(tool_var(t, "light_foreground"));
    let place = Style::default().fg(tool_var(t, "accent"));
    let hl = Style::default()
        .bg(t.accent)
        .fg(t.bg)
        .add_modifier(Modifier::BOLD);
    let alarm = Style::default()
        .fg(tool_var(t, "red"))
        .add_modifier(Modifier::BOLD);
    let dim_text = Style::default().fg(tool_var(t, "dark_foreground"));

    let ox = l.outer.x as usize;
    let oy = l.outer.y as usize;
    let dw = l.outer.width as usize;
    let dh = l.outer.height as usize;
    let data_h = l.list.height as usize;
    let side_div = ox + 20;
    let size_div = ox + dw - 24;
    let mod_div = ox + dw - 15;
    let name_w = l.name_w();
    let meta = l.show_meta();
    let row_at = |dy: usize| Rect::new(ox as u16, (oy + dy) as u16, dw as u16, 1);

    // Top border carries the verb; the body is the lighter middle band.
    f.render_widget(
        Paragraph::new(modal_top(dw - 2, &app.dialog_title(), t)),
        row_at(0),
    );
    f.render_widget(
        Paragraph::new(Line::from(vec![
            Span::styled("╰", dark),
            Span::styled("─".repeat(dw - 2), dark),
            Span::styled("╯", dark),
        ])),
        row_at(dh - 1),
    );

    // --- path row: the single source of truth ---------------------------
    {
        let budget = dw.saturating_sub(4); // `│ ` + ` │`
        let ext = dlg.implied_extension().unwrap_or("");
        let ext_w = if ext.is_empty() { 0 } else { disp_w(ext) + 1 };
        let view = dlg.path_view(budget.saturating_sub(ext_w));
        let chars: Vec<char> = view.text.chars().collect();
        let caret_style = Style::default()
            .fg(tool_var(t, "background"))
            .bg(tool_var(t, "accent"));
        let sel = dlg.select.map(|(a, b)| {
            (
                a.saturating_sub(view.start).min(chars.len()),
                b.saturating_sub(view.start).min(chars.len()),
            )
        });
        let mut spans = vec![Span::styled("│ ", dark)];
        let mut used = 0usize;
        for (i, c) in chars.iter().enumerate() {
            let selected = sel.is_some_and(|(a, b)| i >= a && i < b);
            let style = if selected || (dlg.focused && i == view.caret_char) {
                caret_style
            } else {
                light
            };
            let s = c.to_string();
            used += disp_w(&s);
            spans.push(Span::styled(s, style));
        }
        if dlg.focused && view.caret_char >= chars.len() {
            spans.push(Span::styled("█", light));
            used += 1;
        }
        if !ext.is_empty() {
            let suffix = format!(" {}", ext);
            used += disp_w(ext);
            spans.push(Span::styled(suffix, dim_text));
        }
        spans.push(Span::styled(" ".repeat(budget.saturating_sub(used)), light));
        spans.push(Span::styled(" │", dark));
        f.render_widget(Paragraph::new(Line::from(spans)), l.path_row);
    }

    // --- full-width dividers (┬ up top, ┴ above the buttons) ------------
    for (dy, joint) in [(2usize, "┬"), (dh - 5, "┴")] {
        let j = Span::styled(joint, dark);
        let end = if dy == 2 { dark } else { edge };
        f.render_widget(
            Paragraph::new(Line::from(vec![
                Span::styled("├", dark),
                Span::styled("─".repeat(side_div - ox - 1), dark),
                j.clone(),
                Span::styled("─".repeat(size_div - side_div - 1), dark),
                j.clone(),
                Span::styled("─".repeat(mod_div - size_div - 1), dark),
                j,
                Span::styled("─".repeat(ox + dw - 1 - mod_div - 1), dark),
                Span::styled("┤", end),
            ])),
            row_at(dy),
        );
    }

    // --- column header --------------------------------------------------
    {
        let mut spans = vec![
            Span::styled("│", edge),
            Span::styled(fit_to(" Places", DLG_SIDEBAR_W as usize), faint),
            Span::styled("│", edge),
            Span::styled(fit_to("   Name", name_w.saturating_sub(2)) + "▼ ", faint),
        ];
        if meta {
            spans.push(Span::styled("│", edge));
            spans.push(Span::styled(
                fit_to(" Size", DLG_SIZE_W as usize - 1) + "▼ ",
                faint,
            ));
            spans.push(Span::styled("│", edge));
            spans.push(Span::styled(
                fit_to(" Modified", DLG_MOD_W as usize - 1) + "▼ ",
                faint,
            ));
            spans.push(Span::styled(" ", faint));
        }
        spans.push(Span::styled("│", edge));
        f.render_widget(Paragraph::new(Line::from(spans)), row_at(3));
    }

    // --- rule row under the header --------------------------------------
    {
        let mut spans = vec![
            Span::styled("│", edge),
            Span::styled("─".repeat(DLG_SIDEBAR_W as usize), edge),
            Span::styled("├", edge),
            Span::styled("─".repeat(name_w), edge),
        ];
        if meta {
            spans.push(Span::styled("┼", edge));
            spans.push(Span::styled("─".repeat(DLG_SIZE_W as usize + 1), edge));
            spans.push(Span::styled("┼", edge));
            spans.push(Span::styled("─".repeat(DLG_MOD_W as usize + 2), edge));
        } else {
            spans.push(Span::styled("─", edge));
        }
        spans.push(Span::styled("┤", edge));
        f.render_widget(Paragraph::new(Line::from(spans)), row_at(4));
    }

    let (folder_glyph, _) = fs_glyphs();

    // The new-folder row borrows the first list row while it is up. It is
    // painted full width (frame + Places column) so it replaces a real row.
    let entries = dialog_entries_rect(&l, dlg);
    if let Some(frow) = dialog_folder_row_rect(&l, dlg) {
        let Some(row) = dlg.new_folder.as_ref() else {
            return;
        };
        let buf = &row.buf;
        let at = row.cursor.min(buf.chars().count());
        let (head, tail): (String, String) = (
            buf.chars().take(at).collect(),
            buf.chars().skip(at).collect(),
        );
        let field_ink = Style::default()
            .fg(tool_var(t, "background"))
            .bg(tool_var(t, "accent"));
        let mut spans = vec![
            Span::styled("│", edge),
            Span::styled(fit_to("", DLG_SIDEBAR_W as usize), place),
            Span::styled("│", edge),
            Span::styled(
                format!("{folder_glyph}  "),
                Style::default().fg(tool_var(t, "accent")),
            ),
            Span::styled(head, field_ink),
            Span::styled(tail, field_ink),
        ];
        let shown: usize = spans.iter().map(|s| disp_w(&s.content)).sum();
        spans.push(Span::styled(" ".repeat(dw.saturating_sub(shown + 1)), text));
        spans.push(Span::styled("│", edge));
        f.render_widget(
            Paragraph::new(Line::from(spans)),
            Rect::new(ox as u16, frow.y, dw as u16, 1),
        );
    }

    let list_start = dialog_list_start(dlg, entries.height);
    let list_total = dlg.entries.len();
    let row_w = dw;
    for i in 0..entries.height as usize {
        let y = entries.y + i as u16;
        let list_idx = list_start + i;
        let selected = dlg.selected == Some(list_idx);
        let row_style = if selected { hl } else { text };
        match dlg.entries.get(list_idx) {
            Some(e) => {
                let name = if e.is_dir {
                    format!(
                        "{folder_glyph}  {}",
                        truncate_to(&e.name, name_w.saturating_sub(3))
                    )
                } else {
                    format!("   {}", truncate_to(&e.name, name_w.saturating_sub(3)))
                };
                let mut spans = vec![
                    Span::styled("│", edge),
                    Span::styled(fit_to("", DLG_SIDEBAR_W as usize), place),
                    Span::styled("│", edge),
                    Span::styled(fit_to(&name, name_w), row_style),
                ];
                if meta {
                    spans.push(Span::styled("│", edge));
                    spans.push(Span::styled(
                        format!(
                            "{:>width$}",
                            human_size(e.size, e.is_dir),
                            width = DLG_SIZE_W as usize
                        ),
                        row_style,
                    ));
                    spans.push(Span::styled(" ", row_style));
                    spans.push(Span::styled("│", edge));
                    spans.push(Span::styled(
                        fit_to(&format!(" {}", e.modified), DLG_MOD_W as usize),
                        row_style,
                    ));
                    spans.push(Span::styled(" ", row_style));
                }
                let shown: usize = spans.iter().map(|s| disp_w(&s.content)).sum();
                spans.push(Span::styled(" ".repeat(row_w.saturating_sub(shown + 1)), row_style));
                spans.push(Span::styled("│", edge));
                f.render_widget(
                    Paragraph::new(Line::from(spans)),
                    Rect::new(ox as u16, y, dw as u16, 1),
                );
            }
            None => {
                let mut spans = vec![
                    Span::styled("│", edge),
                    Span::styled(fit_to("", DLG_SIDEBAR_W as usize), place),
                    Span::styled("│", edge),
                    Span::styled(fit_to("", name_w), text),
                ];
                if meta {
                    spans.push(Span::styled("│", edge));
                    spans.push(Span::styled(" ".repeat(DLG_SIZE_W as usize + 1), text));
                    spans.push(Span::styled("│", edge));
                    spans.push(Span::styled(" ".repeat(DLG_MOD_W as usize + 1), text));
                }
                let shown: usize = spans.iter().map(|s| disp_w(&s.content)).sum();
                spans.push(Span::styled(" ".repeat(row_w.saturating_sub(shown + 1)), text));
                spans.push(Span::styled("│", edge));
                f.render_widget(
                    Paragraph::new(Line::from(spans)),
                    Rect::new(ox as u16, y, dw as u16, 1),
                );
            }
        }
    }
    // Places paint last: the entry rows own the full width, so the sidebar
    // text must land after them (it shares their rows).
    for i in 0..=data_h {
        let y = l.sidebar.y + i as u16;
        let (side_text, side_style) = match dlg.sidebar.get(i) {
            Some(place_row) if place_row.path.is_none() => (
                fit_to(&format!(" ~{}~", place_row.label), DLG_SIDEBAR_W as usize),
                dim_text,
            ),
            Some(place_row) => (
                fit_to(
                    &format!(" {}  {}", place_row.icon, place_row.label),
                    DLG_SIDEBAR_W as usize,
                ),
                place,
            ),
            None => (fit_to("", DLG_SIDEBAR_W as usize), place),
        };
        f.render_widget(
            Paragraph::new(Line::from(Span::styled(side_text, side_style))),
            Rect::new(l.sidebar.x, y, DLG_SIDEBAR_W, 1),
        );
    }

    draw_scrollbar(f, entries, list_total, list_start, &BarInk::modal(t));

    // --- reserved message row -------------------------------------------
    {
        let is_alarm = dlg.error.is_some() || armed;
        let style = if is_alarm { alarm } else { text };
        let line = match dialog_message(dlg, armed) {
            Some(message) => Line::from(vec![
                Span::styled("│", edge),
                Span::styled(" ", style),
                Span::styled(fit_to(&message, dw.saturating_sub(4)), style),
                Span::styled(" ", style),
                Span::styled("│", edge),
            ]),
            None => Line::from(vec![
                Span::styled("│", edge),
                Span::styled(" ".repeat(dw.saturating_sub(2)), text),
                Span::styled("│", edge),
            ]),
        };
        f.render_widget(Paragraph::new(line), l.msg_row);
    }

    // --- bottom button boxes --------------------------------------------
    {
        let confirm_exists = dlg.target_exists();
        let confirm_on = dlg.confirm_path().is_some();
        let (confirm_label, confirm_frame, confirm_text) = if matches!(
            dlg.purpose,
            DialogPurpose::Load | DialogPurpose::ImportCast
        ) {
            ("Open", Style::default().fg(tool_var(t, "accent")), text)
        } else if confirm_exists || armed {
            ("Overwrite", Style::default().fg(tool_var(t, "red")), alarm)
        } else {
            ("Save", Style::default().fg(tool_var(t, "accent")), text)
        };
        let (confirm_frame, confirm_text) = if confirm_on {
            (confirm_frame, confirm_text)
        } else {
            (dark, dim_text)
        };
        let quiet = Style::default().fg(tool_var(t, "light_foreground"));
        let folder_label = "+Folder";
        let folder_enabled = dlg.mode == DialogMode::Save;
        let (folder_frame, folder_text) = if folder_enabled {
            (dark, quiet)
        } else {
            (dark, dim_text)
        };
        let buttons: [(Rect, &str, Style, Style); 3] = [
            (l.cancel, "Cancel", dark, quiet),
            (l.folder, folder_label, folder_frame, folder_text),
            (l.save, confirm_label, confirm_frame, confirm_text),
        ];
        for dy in 0..3u16 {
            let mut spans: Vec<Span> = vec![Span::styled("│", dark)];
            let mut cx = ox + 1;
            for (rect, label, frame, txt_style) in &buttons {
                let bx = rect.x as usize;
                if bx > cx {
                    spans.push(Span::styled(" ".repeat(bx - cx), dark));
                    cx = bx;
                }
                let w = rect.width as usize;
                let inner = w - 2;
                if dy == 1 {
                    spans.push(Span::styled("│", *frame));
                    spans.push(Span::styled(center_label(label, inner), *txt_style));
                    spans.push(Span::styled("│", *frame));
                } else {
                    let (left, right) = if dy == 0 {
                        ("╭", "╮")
                    } else {
                        ("╰", "╯")
                    };
                    spans.push(Span::styled(left, *frame));
                    spans.push(Span::styled("─".repeat(inner), *frame));
                    spans.push(Span::styled(right, *frame));
                }
                cx += w;
            }
            let tail = ox + dw - 1 - cx;
            if tail > 0 {
                spans.push(Span::styled(" ".repeat(tail), dark));
            }
            spans.push(Span::styled("│", dark));
            f.render_widget(
                Paragraph::new(Line::from(spans)),
                Rect::new(ox as u16, l.cancel.y + dy, dw as u16, 1),
            );
        }
    }
}

/// Unsaved-work choice modal: title `Save changes?`, the file and the pending
/// action, then Save / Don't save / Cancel (Quit / Cancel on a clean doc).
pub(crate) fn render_unsaved(f: &mut Frame, area: Rect, app: &App, t: &theme::Theme) {
    if app.unsaved.is_none() {
        return;
    }
    let dirty = app.dirty;
    let Some(u) = unsaved_layout(area, dirty) else {
        return;
    };
    clear_backdrop(f, area, t);
    let w = u.outer.width as usize;
    let edge = Style::default().fg(tool_var(t, "dark_foreground"));
    let text = Style::default().fg(tool_var(t, "foreground"));
    let dim = Style::default().fg(tool_var(t, "dark_foreground"));
    let accent = Style::default()
        .fg(tool_var(t, "accent"))
        .add_modifier(Modifier::BOLD);

    let iw = w.saturating_sub(2);
    let title = if dirty { "Save changes?" } else { "Quit omaframe?" };
    modal_frame(f, u.outer, title, t);

    // Blank, subject, action, blank: two short lines that name the file and
    // the action instead of one generic sentence.
    let subject = if dirty {
        format!("  {} has unsaved changes.", app.unsaved_subject())
    } else {
        "  nothing to save.".to_string()
    };
    let action = if dirty {
        format!("  {}", app.unsaved_action())
    } else {
        String::new()
    };
    for (dy, content, style) in [
        (1u16, String::new(), text),
        (2u16, subject, text),
        (3u16, action, if dirty { text } else { accent }),
        (4u16, String::new(), text),
    ] {
        f.render_widget(
            Paragraph::new(Line::from(vec![
                Span::styled("│", edge),
                Span::styled(
                    fit_to(&truncate_to(&content, iw), iw),
                    if (2..=3).contains(&dy) { style } else { dim },
                ),
                Span::styled("│", edge),
            ])),
            Rect::new(u.outer.x, u.outer.y + dy, u.outer.width, 1),
        );
    }

    // Button boxes share full-width rows: one Paragraph per row so narrow
    // rects never shear the boxes. The primary button carries the accent.
    let labels: Vec<(&str, Rect, Style, Style)> = if dirty {
        vec![
            ("Save", u.save, accent, accent),
            ("Don't save", u.discard, Style::default().fg(tool_var(t, "foreground")), text),
            ("Cancel", u.cancel, Style::default().fg(tool_var(t, "foreground")), text),
        ]
    } else {
        vec![
            ("Quit", u.save, accent, accent),
            ("Cancel", u.cancel, Style::default().fg(tool_var(t, "foreground")), text),
        ]
    };
    let mut tops = vec![Span::styled("│", edge)];
    let mut mids = vec![Span::styled("│", edge)];
    let mut bots = vec![Span::styled("│", edge)];
    let btn_outer = UNSAVED_BTN_W as usize;
    let inner = btn_outer - 2;
    let mut cx = u.outer.x as usize + 1;
    for (label, rect, frame, ink) in &labels {
        let bx = rect.x as usize;
        if bx > cx {
            tops.push(Span::styled(" ".repeat(bx - cx), text));
            mids.push(Span::styled(" ".repeat(bx - cx), text));
            bots.push(Span::styled(" ".repeat(bx - cx), text));
            cx = bx;
        }
        tops.push(Span::styled(format!("╭{}╮", "─".repeat(inner)), *frame));
        mids.push(Span::styled("│", *frame));
        mids.push(Span::styled(center_label(label, inner), *ink));
        mids.push(Span::styled("│", *frame));
        bots.push(Span::styled(format!("╰{}╯", "─".repeat(inner)), *frame));
        cx += btn_outer;
    }
    let tail = u.outer.x as usize + w - 1 - cx;
    if tail > 0 {
        for spans in [&mut tops, &mut mids, &mut bots] {
            spans.push(Span::styled(" ".repeat(tail), text));
        }
    }
    for spans in [&mut tops, &mut mids, &mut bots] {
        spans.push(Span::styled("│", edge));
    }
    for (dy, spans) in [(5u16, tops), (6u16, mids), (7u16, bots)] {
        f.render_widget(
            Paragraph::new(Line::from(spans)),
            Rect::new(u.outer.x, u.outer.y + dy, u.outer.width, 1),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use ratatui::layout::Rect;
    use std::path::PathBuf;

    use crate::app::{DialogMode, DirEntry, Tool};
    use crate::ui::geometry::{bar_track_target, BarHit};
    use crate::ui::test_support::{harness, render_to_buf, screen_text};

    fn fake_dialog(purpose: DialogPurpose) -> FileDialog {
        FileDialog {
            mode: match purpose {
                DialogPurpose::Load => DialogMode::Open,
                _ => DialogMode::Save,
            },
            purpose,
            cwd: PathBuf::from("/tmp/oma"),
            entries: vec![
                DirEntry {
                    name: "docs".to_string(),
                    is_dir: true,
                    size: 0,
                    modified: "2026-11-11".to_string(),
                },
                DirEntry {
                    name: "a.oframe".to_string(),
                    is_dir: false,
                    size: 2048,
                    modified: "2026-09-02".to_string(),
                },
            ],
            selected: Some(1),
            path: "/tmp/oma/new.oframe".to_string(),
            cursor: 10,
            select: None,
            focused: false,
            sidebar: vec![
                crate::app::Place {
                    label: "Home".to_string(),
                    icon: "D".to_string(),
                    path: Some(PathBuf::from("/home/u")),
                    is_dir: true,
                },
                crate::app::Place {
                    label: "Root".to_string(),
                    icon: "D".to_string(),
                    path: Some(PathBuf::from("/")),
                    is_dir: true,
                },
            ],
            recent: Vec::new(),
            error: None,
            new_folder: None,
            overwrite: None,
            epoch: 0,
            last_click: None,
        }
    }

    fn many_entry_dialog(n: usize, selected: Option<usize>) -> FileDialog {
        FileDialog {
            mode: DialogMode::Open,
            purpose: DialogPurpose::Load,
            cwd: PathBuf::from("/tmp/oma"),
            entries: (0..n)
                .map(|i| DirEntry {
                    name: format!("file{i:02}.oframe"),
                    is_dir: false,
                    size: 100,
                    modified: "2026-01-01".to_string(),
                })
                .collect(),
            selected,
            path: "/tmp/oma".to_string(),
            cursor: 0,
            select: None,
            focused: false,
            sidebar: vec![crate::app::Place {
                label: "Root".to_string(),
                icon: "D".to_string(),
                path: Some(PathBuf::from("/")),
                is_dir: true,
            }],
            recent: Vec::new(),
            error: None,
            new_folder: None,
            overwrite: None,
            epoch: 0,
            last_click: None,
        }
    }

    #[test]
    fn dialog_layout_geometry_and_hits() {
        let area = Rect::new(0, 0, 80, 24);
        let l = dialog_layout(area).expect("80x24 fits a dialog");
        // Centered 75×22 at (2,1).
        assert_eq!(
            (l.outer.x, l.outer.y, l.outer.width, l.outer.height),
            (2, 1, 75, 22)
        );
        assert_eq!(
            (l.list.x, l.list.y, l.list.width, l.list.height),
            (22, 6, 54, 11)
        );
        assert_eq!((l.sidebar.x, l.sidebar.y, l.sidebar.width), (3, 6, 19));
        assert_eq!((l.msg_row.y, l.msg_row.height), (17, 1));
        assert!(l.show_meta());
        assert_eq!(l.name_w(), 30);
        // Button boxes own all three of their rows.
        assert_eq!(
            hit_dialog_button(&l, DialogMode::Save, 4, 19),
            Some(DialogButton::Cancel)
        );
        assert_eq!(
            hit_dialog_button(&l, DialogMode::Save, 50, 20),
            Some(DialogButton::Folder)
        );
        assert_eq!(
            hit_dialog_button(&l, DialogMode::Save, 64, 21),
            Some(DialogButton::Save)
        );
        assert_eq!(hit_dialog_button(&l, DialogMode::Save, 30, 20), None);
        assert_eq!(hit_dialog_button(&l, DialogMode::Save, 4, 18), None);
        // +Folder is a Save-mode affordance only.
        assert_eq!(hit_dialog_button(&l, DialogMode::Open, 50, 20), None);
        let dlg = fake_dialog(DialogPurpose::SaveAs);
        assert_eq!(hit_dialog_sidebar(&l, &dlg, 3, 7), Some(1));
        assert_eq!(hit_dialog_list(&l, &dlg, 22, 6), Some(0));
        assert_eq!(hit_dialog_list(&l, &dlg, 22, 5), None, "rule row");
        // Narrow dialogs drop Size/Modified so names stay wide.
        let narrow = dialog_layout(Rect::new(0, 0, 60, 17)).expect("60x17 fits");
        assert!(!narrow.show_meta());
        assert!(narrow.name_w() >= 24);
        assert!(dialog_layout(Rect::new(0, 0, 56, 24)).is_none());
        assert!(dialog_layout(Rect::new(0, 0, 80, 12)).is_none());
    }

    #[test]
    fn dialog_buttons_render_on_their_hit_rects() {
        let (mut app, t) = harness();
        app.file_dialog = Some(fake_dialog(DialogPurpose::SaveAs));
        let area = Rect::new(0, 0, 80, 24);
        let l = dialog_layout(area).expect("layout");
        let buf = render_to_buf(&mut app, &t);
        let label_row: String = (l.outer.x..l.outer.x + l.outer.width)
            .map(|x| buf[(x, l.cancel.y + 1)].symbol().to_string())
            .collect();
        for needle in ["Cancel", "+Folder", "Save"] {
            assert!(
                label_row.contains(needle),
                "missing {needle:?}: {label_row}"
            );
        }
        for b in [&l.cancel, &l.folder, &l.save] {
            let expect = if b.x == l.cancel.x {
                Some(DialogButton::Cancel)
            } else if b.x == l.folder.x {
                Some(DialogButton::Folder)
            } else {
                Some(DialogButton::Save)
            };
            for dy in 0..b.height {
                for dx in 0..b.width {
                    assert_eq!(
                        hit_dialog_button(&l, DialogMode::Save, b.x + dx, b.y + dy),
                        expect
                    );
                }
            }
        }
        // Load titles itself and labels the confirm button Open.
        app.file_dialog = Some(fake_dialog(DialogPurpose::Load));
        let buf = render_to_buf(&mut app, &t);
        let screen = screen_text(&buf);
        assert!(screen.contains("Open"), "open title: {screen}");
        let label: String = (l.save.x..l.save.x + l.save.width)
            .map(|x| buf[(x, l.save.y + 1)].symbol().to_string())
            .collect();
        assert!(label.contains("Open"), "open label: {label}");
    }

    #[test]
    fn dialog_list_window_follows_selection() {
        let area = Rect::new(0, 0, 60, 17);
        let l = dialog_layout(area).expect("60x17 fits");
        assert_eq!(l.list.height, 4);
        let dlg = many_entry_dialog(20, Some(15));
        assert_eq!(dialog_list_start(&dlg, l.list.height), 12);
        assert_eq!(hit_dialog_list(&l, &dlg, l.list.x, l.list.y), Some(12));
        assert_eq!(hit_dialog_list(&l, &dlg, l.list.x, l.list.y + 3), Some(15));
        // Near the end the window clamps instead of running past the list.
        let dlg = many_entry_dialog(20, Some(19));
        assert_eq!(dialog_list_start(&dlg, l.list.height), 16);
        // The bar owns the last list column; list hits miss there.
        let dlg = many_entry_dialog(20, Some(15));
        let bar_x = l.list.x + l.list.width - 1;
        assert!(matches!(
            hit_dialog_bar(&l, &dlg, bar_x, l.list.y),
            Some(BarHit::Up)
        ));
        assert_eq!(hit_dialog_list(&l, &dlg, bar_x, l.list.y + 1), None);
        let gh = l.list.height as usize;
        assert_eq!(bar_track_target(20, gh, 0), 0);
        assert_eq!(bar_track_target(20, gh, gh - 3), 20 - gh);
        // The inline new-folder row borrows the first list row (Save only).
        let mut dlg = many_entry_dialog(20, Some(0));
        dlg.mode = DialogMode::Save;
        dlg.begin_new_folder();
        let entries = dialog_entries_rect(&l, &dlg);
        assert_eq!(entries.y, l.list.y + 1);
        assert_eq!(entries.height, l.list.height - 1);
        assert!(dialog_folder_row_rect(&l, &dlg).is_some());
    }

    #[test]
    fn unsaved_modal_geometry_and_hits() {
        let area = Rect::new(0, 0, 80, 24);
        let u = unsaved_layout(area, true).expect("80x24 fits unsaved modal");
        assert_eq!((u.outer.width, u.outer.height), (47, 10));
        assert_eq!((u.save.x, u.save.y), (u.outer.x + 2, u.outer.y + 5));
        assert_eq!(u.discard.x, u.outer.x + 16);
        assert_eq!(u.cancel.x, u.outer.x + 30);
        assert_eq!(
            hit_unsaved_button(&u, u.save.x + 5, u.save.y + 1),
            Some(UnsavedButton::Save)
        );
        assert_eq!(
            hit_unsaved_button(&u, u.discard.x + 5, u.discard.y + 2),
            Some(UnsavedButton::Discard)
        );
        assert_eq!(
            hit_unsaved_button(&u, u.cancel.x + 10, u.cancel.y),
            Some(UnsavedButton::Cancel)
        );
        assert_eq!(
            hit_unsaved_button(&u, u.outer.x + 15, u.save.y),
            None,
            "gap misses"
        );
        // A clean doc's quit confirmation offers only Quit and Cancel.
        let clean = unsaved_layout(area, false).expect("fits");
        assert_eq!(clean.discard.width, 0);
        assert_eq!(
            hit_unsaved_button(&clean, clean.save.x + 4, clean.save.y + 1),
            Some(UnsavedButton::Save)
        );
        assert!(unsaved_layout(Rect::new(0, 0, 48, 24), true).is_none());
        let (mut app, t) = harness();
        app.start_stroke(2, 2, false);
        app.end_stroke();
        app.unsaved = Some(crate::app::AfterSave::Load);
        let screen = screen_text(&render_to_buf(&mut app, &t));
        for needle in ["Save changes?", "untitled", "Open another file?"] {
            assert!(screen.contains(needle), "missing {needle:?}:\n{screen}");
        }
    }

    #[test]
    fn modals_cover_canvas_selection_without_bleed() {
        // Ratatui merges span styles into the cell, so an opaque backdrop is
        // what keeps a canvas selection's REVERSED out of the modal.
        let (mut app, t) = harness();
        app.set_tool(Tool::Select);
        app.start_stroke(0, 0, false);
        app.update_stroke(10, 10, false);
        app.end_stroke();
        assert!(!app.history.selection().is_empty(), "selection live");
        let area = Rect::new(0, 0, 80, 24);
        let clear_of = |buf: &ratatui::buffer::Buffer, outer: Rect| {
            for dy in 0..outer.height {
                for dx in 0..outer.width {
                    assert!(
                        !buf[(outer.x + dx, outer.y + dy)]
                            .modifier
                            .contains(Modifier::REVERSED),
                        "selection bleed at modal ({dx},{dy})"
                    );
                }
            }
        };
        app.file_dialog = Some(fake_dialog(DialogPurpose::SaveAs));
        let buf = render_to_buf(&mut app, &t);
        clear_of(&buf, dialog_layout_for(&app, area).expect("fits").outer);
        app.file_dialog = None;
        app.unsaved = Some(crate::app::AfterSave::Load);
        let buf = render_to_buf(&mut app, &t);
        clear_of(&buf, unsaved_layout(area, app.dirty).expect("fits").outer);
    }
}
