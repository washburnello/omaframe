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

use crate::app::{fs_glyphs, App, DialogPurpose, FileDialog};
use crate::ui::frame::{
    bar_cell, clear_modal_rect, disp_w, fit_to, modal_frame, tool_var, truncate_to,
};
use crate::ui::geometry::{contains, scrollbar_geom, BarHit, MIN_H, MIN_W};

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
/// Minimum outer width: chrome (45) + an 8-wide name column.
const DLG_MIN_W: u16 = 53;
/// Minimum outer height: 10 chrome rows + 3 data rows.
const DLG_MIN_H: u16 = 13;

/// Screen rects for the modal file dialog. There is no title row — the
/// confirm button label (`Open` vs `Save`) carries the purpose. `msg_row` is
/// zero-height unless a message is showing (it borrows one list row).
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

/// Centered modal `min(75, w-4)` × `min(28, h-2)`; `None` when the area is
/// below the 60×17 minimum or the dialog would shrink past 53×13.
///
/// `msg` must come from [`dialog_messaging`] for the live dialog: the message
/// row only exists while an error/alarm shows, so render and hit-testing must
/// agree on it — event code should call [`dialog_layout_for`] instead.
///
/// At 75×28 (`nm = dw-45` the name column): `path_row` at `y+1`; header at
/// `y+3`; rule at `y+4`; data rows `y+5..y+5+data` with `data = dh-10`
/// (`dh-11` while messaging); `sidebar` at `x+1`; `list` at `x+20`;
/// message row at `y+5+data`; bottom divider at `y+dh-5`; button boxes at
/// `y+dh-4` (`Cancel` at `x+2`, confirm right-aligned at `x+dw-2`,
/// `+Folder` in the 3-gap before it). Column dividers at `x+20`, `x+dw-24`
/// and `x+dw-15`; the list's last column is the scrollbar.
pub fn dialog_layout(area: Rect, msg: bool) -> Option<DialogLayout> {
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
    let data_h = dh - 10 - u16::from(msg);
    let save_x = x + dw - 2 - DLG_BTN_W;
    let btn_y = y + dh - 4;
    let msg_y = y + 5 + data_h;
    Some(DialogLayout {
        outer: Rect::new(x, y, dw, dh),
        cancel: Rect::new(x + 2, btn_y, DLG_BTN_W, 3),
        folder: Rect::new(save_x - DLG_BTN_W - 3, btn_y, DLG_BTN_W, 3),
        save: Rect::new(save_x, btn_y, DLG_BTN_W, 3),
        path_row: Rect::new(x, y + 1, dw, 1),
        msg_row: Rect::new(x, msg_y, dw, u16::from(msg)),
        sidebar: Rect::new(x + 1, y + 4, DLG_SIDEBAR_W, data_h + 1),
        list: Rect::new(x + 20, y + 5, dw.saturating_sub(21), data_h),
    })
}

/// Layout for the live dialog: derives the message-row flag from the dialog
/// state so render and hit-testing agree.
pub fn dialog_layout_for(app: &App, area: Rect) -> Option<DialogLayout> {
    let msg = app
        .file_dialog
        .as_ref()
        .map(|d| dialog_messaging(d, app.overwrite_armed().is_some()))
        .unwrap_or(false);
    dialog_layout(area, msg)
}

/// Whether the dialog shows its inline message row: failures and the
/// overwrite alarm only.
pub fn dialog_messaging(dlg: &FileDialog, armed: bool) -> bool {
    dlg.error.is_some() || armed
}

/// Which bottom-row button a click hit, if any.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum DialogButton {
    Cancel,
    Folder,
    Save,
}

/// Map a click to a bottom button box (full 11×3 boxes). Consult before the
/// list scrollbar, sidebar, and list: the boxes own their rows.
pub fn hit_dialog_button(layout: &DialogLayout, col: u16, row: u16) -> Option<DialogButton> {
    if contains(layout.cancel, col, row) {
        Some(DialogButton::Cancel)
    } else if contains(layout.folder, col, row) {
        Some(DialogButton::Folder)
    } else if contains(layout.save, col, row) {
        Some(DialogButton::Save)
    } else {
        None
    }
}

/// Map a click on the file-list scrollbar. The bar owns the list's last
/// column on every data row: `▲`/`▼` always step, middle rows jump once the
/// list overflows and fall through to the list while it fits. Consult after
/// [`hit_dialog_button`] and before [`hit_dialog_list`]; `start` is the
/// [`dialog_list_start`] window offset render and hit-testing share.
pub fn hit_dialog_bar(
    layout: &DialogLayout,
    total: usize,
    start: usize,
    col: u16,
    row: u16,
) -> Option<BarHit> {
    let gh = layout.list.height as usize;
    if gh == 0 || !contains(layout.list, col, row) {
        return None;
    }
    if col != layout.list.x + layout.list.width - 1 {
        return None;
    }
    let r = (row - layout.list.y) as usize;
    if r == 0 {
        return Some(BarHit::Up);
    }
    if r + 1 == gh {
        return Some(BarHit::Down);
    }
    let (tstart, tlen) = scrollbar_geom(total, start, gh)?;
    let tr = r - 1;
    if tr >= tstart && tr < tstart + tlen {
        return None;
    }
    Some(BarHit::Jump(tr))
}

/// True when the cell is inside the dialog list (data rows including the bar
/// column): wheel events there scroll the file list.
pub fn over_dialog_list(layout: &DialogLayout, col: u16, row: u16) -> bool {
    contains(layout.list, col, row)
}

/// True when the cell is on the path row: clicking it focuses the path field.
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

/// First visible file-list row. Derived from `(selected, height)` rather than
/// a stored offset so the window follows the highlight (last-row-pinned) and
/// render and hit-testing cannot disagree.
pub fn dialog_list_start(dlg: &FileDialog, height: u16) -> usize {
    let h = height as usize;
    if h == 0 {
        return 0;
    }
    let sel = dlg.selected.unwrap_or(0);
    let max_start = dlg.entries.len().saturating_sub(h);
    sel.saturating_sub(h.saturating_sub(1)).min(max_start)
}

/// Map a click in the file list to a `FileDialog::entries` index. The
/// scrollbar owns the last column when visible, so check the bar first.
pub fn hit_dialog_list(
    layout: &DialogLayout,
    dlg: &FileDialog,
    col: u16,
    row: u16,
) -> Option<usize> {
    if !contains(layout.list, col, row) {
        return None;
    }
    let start = dialog_list_start(dlg, layout.list.height);
    let gh = layout.list.height as usize;
    if scrollbar_geom(dlg.entries.len(), start, gh).is_some()
        && col >= layout.list.x + layout.list.width - 1
    {
        return None;
    }
    let idx = start + (row - layout.list.y) as usize;
    (idx < dlg.entries.len()).then_some(idx)
}

/// Fixed unsaved-changes modal: title, blank, one message line, blank, then
/// three 11-wide rounded button boxes with 2-cell margins and 1-cell gaps.
pub const UNSAVED_W: u16 = 41;
pub const UNSAVED_H: u16 = 8;

/// Screen rects for the unsaved-work modal.
#[derive(Clone, Copy, Debug)]
pub struct UnsavedLayout {
    pub outer: Rect,
    pub save: Rect,
    pub discard: Rect,
    pub cancel: Rect,
}

pub fn unsaved_layout(area: Rect) -> Option<UnsavedLayout> {
    if area.width < MIN_W || area.height < MIN_H {
        return None;
    }
    let (w, h) = (UNSAVED_W, UNSAVED_H);
    if area.width < w + 2 || area.height < h + 2 {
        return None;
    }
    let x = area.x + (area.width - w) / 2;
    let y = area.y + (area.height - h) / 2;
    Some(UnsavedLayout {
        outer: Rect::new(x, y, w, h),
        save: Rect::new(x + 3, y + 4, 11, 3),
        discard: Rect::new(x + 15, y + 4, 11, 3),
        cancel: Rect::new(x + 27, y + 4, 11, 3),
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
    } else if contains(layout.discard, col, row) {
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

/// Inline message for the dialog's conditional message row: failures first,
/// then the overwrite alarm. `None` = no row.
fn dialog_message(dlg: &FileDialog, armed_name: Option<&str>) -> Option<(String, bool)> {
    if let Some(err) = dlg.error.as_deref() {
        return Some((err.to_string(), true));
    }
    armed_name.map(|name| {
        (
            format!("'{name}' exists — Enter/[Save] again overwrites · Esc cancels"),
            true,
        )
    })
}

/// Center `label` in a `w`-wide box interior (leading floor, e.g.
/// `"Cancel"` in 9 → `" Cancel  "`, `"Save"` → `"  Save   "`).
fn center_label(label: &str, w: usize) -> String {
    let lw = disp_w(label);
    let lead = w.saturating_sub(lw) / 2;
    let mut out = " ".repeat(lead) + label;
    while disp_w(&out) < w {
        out.push(' ');
    }
    truncate_to(&out, w).to_string()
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
    let armed_name: Option<String> = app.overwrite_armed().as_ref().and_then(|p| {
        p.file_name()
            .and_then(|n| n.to_str())
            .map(|s| s.to_string())
    });
    let msg = dialog_message(dlg, armed_name.as_deref());
    let Some(l) = dialog_layout(area, msg.is_some()) else {
        return;
    };
    let ox = l.outer.x as usize;
    let oy = l.outer.y as usize;
    let dw = l.outer.width as usize;
    let dh = l.outer.height as usize;
    let nm = dw.saturating_sub(45); // name-column content width (30 at 75)
    let data_h = l.list.height as usize;
    // Column divider x positions (absolute): sidebar divider fixed,
    // size/modified right-anchored (x+20 / x+dw-24 / x+dw-15 at 75).
    let side_div = ox + 20;
    let size_div = ox + dw - 24;
    let mod_div = ox + dw - 15;
    debug_assert_eq!(l.list.y as usize, oy + 5);
    debug_assert_eq!(side_div, l.list.x as usize);
    debug_assert_eq!(l.sidebar.width as usize, DLG_SIDEBAR_W as usize);
    // Opaque base first: canvas selection/bold must not bleed through
    // the fg-only dialog spans (Ratatui merges styles into the cell).
    clear_modal_rect(f, l.outer, t);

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
    let row_at = |dy: usize| Rect::new(ox as u16, (oy + dy) as u16, dw as u16, 1);

    // Top border is plain: the confirm button label carries Open vs Save.
    f.render_widget(
        Paragraph::new(Line::from(vec![
            Span::styled("╭", dark),
            Span::styled("─".repeat(dw - 2), dark),
            Span::styled("╮", dark),
        ])),
        row_at(0),
    );
    // Bottom border.
    f.render_widget(
        Paragraph::new(Line::from(vec![
            Span::styled("╰", dark),
            Span::styled("─".repeat(dw - 2), dark),
            Span::styled("╯", dark),
        ])),
        row_at(dh - 1),
    );
    // Full-width dividers with column joints (┬ up top, ┴ above the
    // buttons), dark chrome.
    for (dy, joint) in [(2usize, "┬"), (dh - 5, "┴")] {
        let j = Span::styled(joint, dark);
        // The bottom divider's closing ┤ rides in the lighter middle band;
        // the top one stays dark.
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

    // Path row: `│ {cwd}/{filename or selected} │`, all light-foreground
    // (the `~/` included). Save mode gets a live caret: an accent block
    // behind the char under the cursor, or a trailing block at the end. Long
    // paths truncate from the left so the caret stays visible.
    let cwd = dlg.cwd.display().to_string();
    let budget = dw.saturating_sub(4); // `│ ` + ` │` borders
    let caret_style = Style::default()
        .fg(tool_var(t, "light_foreground"))
        .bg(tool_var(t, "accent"));
    // The field text plus an optional caret position (in chars): the
    // editable path buffer when focused, else the derived Save path, else
    // the read-only Open path (no caret).
    let (field_text, field_cursor): (String, Option<usize>) =
        if let Some((buf, cur)) = dlg.path_edit.as_ref() {
            (buf.clone(), Some(*cur))
        } else if matches!(dlg.purpose, DialogPurpose::Load) {
            let content = match dlg.selected.and_then(|s| dlg.entries.get(s)) {
                Some(e) if e.is_dir => format!("{cwd}/{}/", e.name),
                Some(e) => format!("{cwd}/{}", e.name),
                None => cwd.clone(),
            };
            (content, None)
        } else {
            let at = dlg.filename_cursor.min(dlg.filename.chars().count());
            (
                format!("{cwd}/{}", dlg.filename),
                Some(cwd.chars().count() + 1 + at),
            )
        };
    let ghost = dlg.path_ghost.clone().unwrap_or_default();
    let ghost_style = Style::default().fg(tool_var(t, "selection"));
    // Tab-complete caret: the last typed char sits on light-foreground and
    // the untyped remainder in `selection`.
    let complete_caret = Style::default()
        .fg(tool_var(t, "background"))
        .bg(tool_var(t, "light_foreground"));
    let path_line = if let Some(at) = field_cursor {
        let chars: Vec<char> = field_text.chars().collect();
        let at = at.min(chars.len());
        let completing = !ghost.is_empty();
        // With a ghost, the caret is the char just before the cursor;
        // otherwise it is the char under the cursor, or a trailing block.
        let (head, caret_span, post) = if completing {
            let caret_at = at.saturating_sub(1);
            let head: String = chars[..caret_at].iter().collect();
            let caret_span = chars
                .get(caret_at)
                .map(|c| Span::styled(c.to_string(), complete_caret));
            let post: String = chars[at..].iter().collect();
            (head, caret_span, post)
        } else {
            let head: String = chars[..at].iter().collect();
            let caret_span = Some(match chars.get(at) {
                Some(c) => Span::styled(c.to_string(), caret_style),
                None => Span::styled("█", light),
            });
            let post: String = chars.get(at + 1..).unwrap_or(&[]).iter().collect();
            (head, caret_span, post)
        };
        let caret_w = caret_span.as_ref().map(|s| disp_w(&s.content)).unwrap_or(0);
        let ghost_w = disp_w(&ghost);
        let post_w = disp_w(&post);
        let tail_w = caret_w + ghost_w + post_w;
        let head_budget = budget.saturating_sub(tail_w);
        let mut head = head;
        let mut head_w = disp_w(&head);
        while head_w > head_budget {
            match head.chars().next() {
                Some(c) => {
                    head_w -= disp_w(&c.to_string());
                    head = head[c.len_utf8()..].to_string();
                }
                None => break,
            }
        }
        let mut spans = vec![Span::styled("│ ", dark), Span::styled(head, light)];
        if let Some(caret_span) = caret_span {
            spans.push(caret_span);
        }
        if ghost_w > 0 {
            spans.push(Span::styled(ghost.clone(), ghost_style));
        }
        spans.push(Span::styled(post, light));
        // Pad to the full inner width: short rows would leave unpainted
        // cells (background bleed), long heads were already trimmed left.
        let used = head_w + tail_w;
        spans.push(Span::styled(" ".repeat(budget.saturating_sub(used)), light));
        spans.push(Span::styled(" │", dark));
        Line::from(spans)
    } else {
        Line::from(vec![
            Span::styled("│ ", dark),
            Span::styled(fit_to(&field_text, budget), light),
            Span::styled(" │", dark),
        ])
    };
    f.render_widget(Paragraph::new(path_line), l.path_row);

    // Column header: `│   Places │  Name ▼ │  Size ▼ │  Modified ▼ │`, muted
    // titles with lighter column joints. The middle band (header, rule, data)
    // carries lighter outer borders: dialogs recede, panels pop.
    f.render_widget(
        Paragraph::new(Line::from(vec![
            Span::styled("│", edge),
            Span::styled(fit_to(" Places", DLG_SIDEBAR_W as usize), faint),
            Span::styled("│", edge),
            Span::styled(fit_to("   Name", nm.saturating_sub(2)) + "▼ ", faint),
            Span::styled("│", edge),
            Span::styled(fit_to(" Size", DLG_SIZE_W as usize - 1) + "▼ ", faint),
            Span::styled("│", edge),
            Span::styled(fit_to(" Modified", DLG_MOD_W as usize - 1) + "▼ ", faint),
            Span::styled(" ", faint),
            Span::styled("│", edge),
        ])),
        row_at(3),
    );

    // Rule row: the first sidebar place plus a header underline (`├─┼─┼─┤`).
    let (folder_glyph, _) = fs_glyphs();
    let side0 = match dlg.sidebar.first() {
        Some((label, icon, _)) => fit_to(&format!(" {icon}  {label}"), DLG_SIDEBAR_W as usize),
        None => fit_to("", DLG_SIDEBAR_W as usize),
    };
    f.render_widget(
        Paragraph::new(Line::from(vec![
            Span::styled("│", edge),
            Span::styled(side0, place),
            Span::styled("├", edge),
            Span::styled("─".repeat(nm), edge),
            Span::styled("┼", edge),
            Span::styled("─".repeat(DLG_SIZE_W as usize + 1), edge),
            Span::styled("┼", edge),
            Span::styled("─".repeat(DLG_MOD_W as usize + 2), edge),
            Span::styled("┤", edge),
        ])),
        row_at(4),
    );

    // Data rows: accent sidebar places, then the entry grid: name (files
    // bare, dirs with a folder glyph), right-aligned size, `YYYY-MM-DD`
    // date. The scroll window follows the selection via `dialog_list_start`.
    // The bar owns the trailing gap column before the border on every row.
    let list_start = dialog_list_start(dlg, l.list.height);
    let list_total = dlg.entries.len();
    let bar_geom = scrollbar_geom(list_total, list_start, data_h);
    for i in 0..data_h {
        let y = l.list.y + i as u16;
        let side_text = match dlg.sidebar.get(1 + i) {
            Some((label, icon, _)) => fit_to(&format!(" {icon}  {label}"), DLG_SIDEBAR_W as usize),
            None => fit_to("", DLG_SIDEBAR_W as usize),
        };
        let list_idx = list_start + i;
        let (name_text, size_text, mod_text, selected) = match dlg.entries.get(list_idx) {
            Some(e) => {
                // Dirs: `glyph  name`; files: three leading spaces so names
                // line up under the dir names.
                let name = if e.is_dir {
                    format!(
                        "{folder_glyph}  {}",
                        truncate_to(&e.name, nm.saturating_sub(3))
                    )
                } else {
                    format!("   {}", truncate_to(&e.name, nm.saturating_sub(3)))
                };
                (
                    fit_to(&name, nm),
                    format!(
                        "{:>width$}",
                        human_size(e.size, e.is_dir),
                        width = DLG_SIZE_W as usize
                    ),
                    fit_to(&format!(" {}", e.modified), DLG_MOD_W as usize),
                    dlg.selected == Some(list_idx),
                )
            }
            None => (
                fit_to("", nm),
                " ".repeat(DLG_SIZE_W as usize),
                fit_to("", DLG_MOD_W as usize),
                false,
            ),
        };
        let row_style = if selected { hl } else { text };
        let mut spans = vec![
            Span::styled("│", edge),
            Span::styled(side_text, place),
            Span::styled("│", edge),
            Span::styled(name_text, row_style),
            Span::styled("│", edge),
            Span::styled(size_text, row_style),
            Span::styled(" ", row_style),
            Span::styled("│", edge),
            Span::styled(mod_text, row_style),
            Span::styled(" ", row_style),
        ];
        // Bar column: ends/thumb in the foreground ink, track in accent.
        let (cell, active) = bar_cell(i, data_h, bar_geom);
        spans.push(Span::styled(cell, if active { text } else { place }));
        spans.push(Span::styled("│", edge));
        f.render_widget(
            Paragraph::new(Line::from(spans)),
            Rect::new(ox as u16, y, dw as u16, 1),
        );
    }

    // Conditional message row (failures + overwrite alarm, red): it
    // borrows the last list row, so the clean dialog is one row taller.
    if let Some((message, _)) = msg {
        let line = Line::from(vec![
            Span::styled("│", edge),
            Span::styled(" ", alarm),
            Span::styled(fit_to(&message, dw.saturating_sub(4)), alarm),
            Span::styled(" ", alarm),
            Span::styled("│", edge),
        ]);
        f.render_widget(Paragraph::new(line), l.msg_row);
    }

    // Bottom button boxes: Cancel left, +Folder in the 3-gap left of
    // confirm, Open/Save right. The confirm box is accent while valid,
    // dark while there is nothing to confirm, red while the overwrite
    // guard is armed. Labels are centered (` Cancel  `, ` +Folder `,
    // `  Save   ` / `  Open   `).
    {
        let save_label = if matches!(dlg.purpose, DialogPurpose::Load) {
            "Open"
        } else {
            "Save"
        };
        let confirm_on = dlg.confirm_path().is_some();
        let (save_frame, save_text) = if armed {
            (
                Style::default().fg(tool_var(t, "red")),
                Style::default()
                    .fg(tool_var(t, "red"))
                    .add_modifier(Modifier::BOLD),
            )
        } else if confirm_on {
            (Style::default().fg(tool_var(t, "accent")), text)
        } else {
            (dark, Style::default().fg(tool_var(t, "dark_foreground")))
        };
        let quiet = Style::default().fg(tool_var(t, "light_foreground"));
        let buttons: [(Rect, &str, Style, Style); 3] = [
            (l.cancel, "Cancel", dark, quiet),
            (l.folder, "+Folder", dark, quiet),
            (l.save, save_label, save_frame, save_text),
        ];
        for dy in 0..3u16 {
            let mut spans: Vec<Span> = vec![Span::styled("│", dark)];
            let mut cx = ox + 1; // next unwritten interior cell
            for (rect, label, frame, txt_style) in &buttons {
                let bx = rect.x as usize;
                if bx > cx {
                    spans.push(Span::styled(" ".repeat(bx - cx), dark));
                    cx = bx;
                }
                let w = rect.width as usize; // 11
                let inner = w - 2; // 9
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

/// Unsaved-work choice modal: the parked Load / New / Quit intent behind one
/// message line plus Save / Discard / Cancel rounded button boxes (`S` / `D` /
/// `C` keys, Enter = Save, Esc = Cancel).
pub(crate) fn render_unsaved(f: &mut Frame, area: Rect, app: &App, t: &theme::Theme) {
    if app.unsaved.is_none() {
        return;
    }
    let Some(u) = unsaved_layout(area) else {
        return;
    };
    let w = u.outer.width as usize;
    let edge = Style::default().fg(tool_var(t, "dark_foreground"));
    let text = Style::default().fg(tool_var(t, "foreground"));

    let iw = w.saturating_sub(2);
    // Opaque base: same bleed-through guard as the file dialog.
    clear_modal_rect(f, u.outer, t);
    modal_frame(f, u.outer, "Unsaved Changes", t);

    // Blank, message, blank. Content spans the full inner width: short rows
    // would leave unpainted cells that read as seams.
    for (dy, content) in [
        (1u16, String::new()),
        (2u16, "  This file has unsaved changes.".to_string()),
        (3u16, String::new()),
    ] {
        f.render_widget(
            Paragraph::new(Line::from(vec![
                Span::styled("│", edge),
                Span::styled(fit_to(&content, iw), text),
                Span::styled("│", edge),
            ])),
            Rect::new(u.outer.x, u.outer.y + dy, u.outer.width, 1),
        );
    }

    // Button boxes share full-width rows (one Paragraph per row, never
    // narrower than the modal: narrow rects clip Ratatui lines and shear the
    // boxes). 2-space margins, 11-wide boxes, 1-space gaps. Cancel renders
    // bright (foreground frame) while Save/Discard recede (dark frame).
    let dark = Style::default().fg(tool_var(t, "dark_foreground"));
    let bright = Style::default().fg(tool_var(t, "foreground"));
    let labels = ["Save", "Discard", "Cancel"];
    let edges = [dark, dark, bright];
    // One span per visual run so box separators keep edge styling
    // (a single text-styled string would light the │ separators).
    let mut top_spans = vec![Span::styled("│", dark), Span::styled("  ", text)];
    let mut mid_spans = vec![Span::styled("│", dark), Span::styled("  ", text)];
    let mut bot_spans = vec![Span::styled("│", dark), Span::styled("  ", text)];
    for (i, name) in labels.iter().enumerate() {
        let edge = edges[i];
        let inner = format!(" {name}");
        let pad = " ".repeat(9usize.saturating_sub(disp_w(inner.as_str())));
        let inner = inner + &pad;
        top_spans.push(Span::styled(format!("╭{}╮", "─".repeat(9)), edge));
        mid_spans.push(Span::styled("│", edge));
        mid_spans.push(Span::styled(inner, text));
        mid_spans.push(Span::styled("│", edge));
        bot_spans.push(Span::styled(format!("╰{}╯", "─".repeat(9)), edge));
        if i < 2 {
            top_spans.push(Span::styled(" ", text));
            mid_spans.push(Span::styled(" ", text));
            bot_spans.push(Span::styled(" ", text));
        }
    }
    for span in [Span::styled("  ", text), Span::styled("│", dark)] {
        top_spans.push(span.clone());
        mid_spans.push(span.clone());
        bot_spans.push(span);
    }
    // Width sentinels (41 cells each — geometry bugs clip in Ratatui).
    debug_assert_eq!(
        top_spans.iter().map(|s| disp_w(&s.content)).sum::<usize>(),
        41
    );
    debug_assert_eq!(
        mid_spans.iter().map(|s| disp_w(&s.content)).sum::<usize>(),
        41
    );
    debug_assert_eq!(
        bot_spans.iter().map(|s| disp_w(&s.content)).sum::<usize>(),
        41
    );
    for (dy, spans) in [(4u16, top_spans), (5u16, mid_spans), (6u16, bot_spans)] {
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
    use crate::ui::test_support::{
        harness, render_to_buf, screen_text,
    };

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
            filename: "new.oframe".to_string(),
            filename_cursor: 10,
            sidebar: vec![
                (
                    "Home".to_string(),
                    "D".to_string(),
                    PathBuf::from("/home/u"),
                ),
                ("Root".to_string(), "D".to_string(), PathBuf::from("/")),
            ],
            error: None,
            path_edit: None,
            path_ghost: None,
            last_path_match: None,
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
            filename: String::new(),
            filename_cursor: 0,
            sidebar: vec![("Root".to_string(), "D".to_string(), PathBuf::from("/"))],
            error: None,
            path_edit: None,
            path_ghost: None,
            last_path_match: None,
        }
    }

    #[test]
    fn dialog_layout_geometry_and_hits() {
        let area = Rect::new(0, 0, 80, 24);
        let l = dialog_layout(area, false).expect("80x24 fits a dialog");
        // Centered 75×22 at (2,1); no message row while clean.
        assert_eq!(
            (l.outer.x, l.outer.y, l.outer.width, l.outer.height),
            (2, 1, 75, 22)
        );
        assert_eq!(
            (l.list.x, l.list.y, l.list.width, l.list.height),
            (22, 6, 54, 12)
        );
        assert_eq!((l.sidebar.x, l.sidebar.y, l.sidebar.width), (3, 5, 19));
        assert_eq!(l.msg_row.height, 0);
        // Button boxes own all three of their rows.
        assert_eq!(hit_dialog_button(&l, 4, 19), Some(DialogButton::Cancel));
        assert_eq!(hit_dialog_button(&l, 50, 20), Some(DialogButton::Folder));
        assert_eq!(hit_dialog_button(&l, 64, 21), Some(DialogButton::Save));
        assert_eq!(hit_dialog_button(&l, 30, 20), None);
        assert_eq!(hit_dialog_button(&l, 4, 18), None);
        // Sidebar covers the rule row + data; the list only data rows.
        let dlg = fake_dialog(DialogPurpose::SaveAs);
        assert_eq!(hit_dialog_sidebar(&l, &dlg, 3, 5), Some(0));
        assert_eq!(hit_dialog_sidebar(&l, &dlg, 3, 7), None);
        assert_eq!(hit_dialog_list(&l, &dlg, 22, 6), Some(0));
        assert_eq!(hit_dialog_list(&l, &dlg, 22, 5), None, "rule row");
        // Messaging borrows one list row and adds the message row.
        let m = dialog_layout(area, true).expect("fits while messaging");
        assert_eq!(m.list.height, 11);
        assert_eq!(
            (m.msg_row.x, m.msg_row.y, m.msg_row.width, m.msg_row.height),
            (2, 17, 75, 1)
        );
        assert!(dialog_layout(Rect::new(0, 0, 56, 24), false).is_none());
        assert!(dialog_layout(Rect::new(0, 0, 80, 12), false).is_none());
    }

    #[test]
    fn dialog_buttons_render_on_their_hit_rects() {
        let (mut app, t) = harness();
        app.file_dialog = Some(fake_dialog(DialogPurpose::SaveAs));
        let area = Rect::new(0, 0, 80, 24);
        let l = dialog_layout(area, false).expect("layout");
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
                    assert_eq!(hit_dialog_button(&l, b.x + dx, b.y + dy), expect);
                }
            }
        }
        // Load labels the confirm button Open.
        app.file_dialog = Some(fake_dialog(DialogPurpose::Load));
        let buf = render_to_buf(&mut app, &t);
        let label: String = (l.save.x..l.save.x + l.save.width)
            .map(|x| buf[(x, l.save.y + 1)].symbol().to_string())
            .collect();
        assert!(label.contains("Open"), "open label: {label}");
    }

    #[test]
    fn dialog_list_window_follows_selection() {
        let area = Rect::new(0, 0, 60, 17);
        let l = dialog_layout(area, false).expect("60x17 fits");
        assert_eq!(l.list.height, 5);
        let dlg = many_entry_dialog(20, Some(15));
        assert_eq!(dialog_list_start(&dlg, l.list.height), 11);
        assert_eq!(hit_dialog_list(&l, &dlg, l.list.x, l.list.y), Some(11));
        assert_eq!(hit_dialog_list(&l, &dlg, l.list.x, l.list.y + 4), Some(15));
        // Near the end the window clamps instead of running past the list.
        let dlg = many_entry_dialog(20, Some(19));
        assert_eq!(dialog_list_start(&dlg, l.list.height), 15);
        // The bar owns the last list column; list hits miss there.
        let dlg = many_entry_dialog(20, Some(15));
        let start = dialog_list_start(&dlg, l.list.height);
        let bar_x = l.list.x + l.list.width - 1;
        assert!(matches!(
            hit_dialog_bar(&l, 20, start, bar_x, l.list.y),
            Some(BarHit::Up)
        ));
        assert_eq!(hit_dialog_list(&l, &dlg, bar_x, l.list.y + 3), None);
        let gh = l.list.height as usize;
        assert_eq!(bar_track_target(20, gh, 0), 0);
        assert_eq!(bar_track_target(20, gh, gh - 3), 20 - gh);
    }

    #[test]
    fn unsaved_modal_geometry_and_hits() {
        let area = Rect::new(0, 0, 80, 24);
        let u = unsaved_layout(area).expect("80x24 fits unsaved modal");
        assert_eq!((u.outer.width, u.outer.height), (41, 8));
        assert_eq!((u.save.x, u.save.y), (u.outer.x + 3, u.outer.y + 4));
        assert_eq!(u.discard.x, u.outer.x + 15);
        assert_eq!(u.cancel.x, u.outer.x + 27);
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
            hit_unsaved_button(&u, u.outer.x + 14, u.save.y),
            None,
            "gap misses"
        );
        assert!(unsaved_layout(Rect::new(0, 0, 59, 24)).is_none());
        let (mut app, t) = harness();
        app.unsaved = Some(crate::app::AfterSave::Load);
        let screen = screen_text(&render_to_buf(&mut app, &t));
        for needle in ["Unsaved Changes", "Save", "Discard", "Cancel"] {
            assert!(screen.contains(needle), "missing {needle:?}:\n{screen}");
        }
    }

    #[test]
    fn modals_cover_canvas_selection_without_bleed() {
        // Ratatui merges span styles into the cell, so an opaque modal base
        // is what keeps a canvas selection's REVERSED out of the dialog.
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
        clear_of(&buf, unsaved_layout(area).expect("fits").outer);
    }
}
