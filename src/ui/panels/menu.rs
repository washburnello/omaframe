//! Menu bar: the action row in the top border of the center column, plus the
//! Edit dropdown.

use ratatui::{
    layout::Rect,
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::{Clear, Paragraph},
    Frame,
};

use omaframe::theme;

use crate::app::{App, EditItem, FileTitle, TitleEditKind, EDIT_ITEMS};
use crate::ui::frame::{
    disp_w, draw_box, fit_to, tool_var, tools_bottom, truncate_ellipsis, truncate_to,
};
use crate::ui::geometry::{contains, edit_menu_rect, menu_layout, outer_of, LayoutAreas, MenuLayout};

/// Menu bar actions (top border of the center column).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum MenuAction {
    New,
    Save,
    SaveAs,
    Load,
    Edit,
    Settings,
    Quit,
}

/// Map a click in the menu top border to an action. Right-aligned tails never
/// overlap the left-anchored items.
pub fn hit_menu(areas: &LayoutAreas, col: u16, row: u16) -> Option<MenuAction> {
    if contains(areas.menu_quit, col, row) {
        Some(MenuAction::Quit)
    } else if contains(areas.menu_settings, col, row) {
        Some(MenuAction::Settings)
    } else if contains(areas.menu_edit, col, row) {
        Some(MenuAction::Edit)
    } else if contains(areas.menu_new, col, row) {
        Some(MenuAction::New)
    } else if contains(areas.menu_save, col, row) {
        Some(MenuAction::Save)
    } else if contains(areas.menu_saveas, col, row) {
        Some(MenuAction::SaveAs)
    } else if contains(areas.menu_load, col, row) {
        Some(MenuAction::Load)
    } else {
        None
    }
}

/// Build the menu top border from the resolved layout. Labels keep their
/// roles: write actions carry accent, navigate actions foreground.
fn menu_top_line(ml: &MenuLayout, t: &theme::Theme) -> Line<'static> {
    let edge = Style::default().fg(tool_var(t, "yellow"));
    let nav = Style::default()
        .fg(tool_var(t, "foreground"))
        .add_modifier(Modifier::BOLD);
    // The accent field directly, not the `accent` theme variable: the
    // variable falls back to the foreground on themes without the key.
    let write = Style::default().fg(t.accent).add_modifier(Modifier::BOLD);
    let sep = if ml.sep_full { "┌─┐" } else { "┌┐" };
    let mut spans = vec![Span::styled("╭─┐", edge)];
    for (i, x) in ml.item_x.iter().enumerate() {
        if x.is_none() {
            continue;
        }
        if i > 0 {
            spans.push(Span::styled(sep, edge));
        }
        match i {
            0 => spans.push(Span::styled("New", nav)),
            1 => spans.push(Span::styled("Save", write)),
            2 => {
                spans.push(Span::styled("Save", nav));
                spans.push(Span::styled("As", write));
            }
            3 => spans.push(Span::styled("Open", nav)),
            4 => spans.push(Span::styled("Edit", nav)),
            _ => {}
        }
    }
    spans.push(Span::styled("┌", edge));
    Line::from(spans)
}

pub(crate) fn render_menu(f: &mut Frame, areas: &LayoutAreas, app: &App, t: &theme::Theme) {
    let outer = outer_of(areas.menu_top);
    let w = outer.width as usize;
    let ml = menu_layout(w);
    let mut line = menu_top_line(&ml, t);
    let edge = Style::default().fg(tool_var(t, "yellow"));
    let quit_rest = Style::default()
        .fg(tool_var(t, "foreground"))
        .add_modifier(Modifier::BOLD);
    // The button reads active while its panel is open.
    let settings_ink = if app.options_open {
        t.accent
    } else {
        tool_var(t, "foreground")
    };
    if let Some(start) = ml.settings_start {
        let fill = start.saturating_sub(ml.group_len);
        if fill > 0 {
            line.spans.push(Span::styled("─".repeat(fill), edge));
        }
        line.spans.push(Span::styled("┐", edge));
        if ml.settings_gear {
            line.spans.push(Span::styled(
                "\u{2699}",
                Style::default().fg(settings_ink),
            ));
        } else {
            line.spans.push(Span::styled(
                "Settings",
                Style::default()
                    .fg(settings_ink)
                    .add_modifier(Modifier::BOLD),
            ));
        }
        line.spans.push(Span::styled("┌", edge));
    }
    if let Some(start) = ml.quit_start {
        let anchor = ml
            .settings_start
            .map(|s| s + 1 + if ml.settings_gear { 1 } else { 8 } + 1)
            .unwrap_or(ml.group_len);
        let fill = start.saturating_sub(anchor);
        if fill > 0 {
            line.spans.push(Span::styled("─".repeat(fill), edge));
        }
        line.spans.push(Span::styled("┐", edge));
        if ml.quit_glyph {
            line.spans.push(Span::styled("✕", quit_rest));
            line.spans.push(Span::styled("┌", edge));
            line.spans.push(Span::styled("╮", edge));
        } else {
            line.spans.push(Span::styled("Quit", quit_rest));
            line.spans.push(Span::styled("┌", edge));
            line.spans.push(Span::styled("─", edge));
            line.spans.push(Span::styled("╮", edge));
        }
    } else {
        line.spans.push(Span::styled("╮", edge));
    }
    debug_assert_eq!(
        w,
        line.spans.iter().map(|s| disp_w(&s.content)).sum::<usize>(),
        "menu spans drifted from compute_layout"
    );
    // File row: the editable title (label by document mode, dim folder,
    // name, red dirty star, right-aligned saved time).
    render_file_row(f, areas, app, t);
    draw_box(
        f,
        outer,
        line,
        Style::default().fg(tool_var(t, "yellow")),
        tools_bottom(w, t),
    );
}

/// File-row hit targets, shared by the renderer and the mouse router. An
/// empty rect never hits.
#[derive(Clone, Copy, Debug, Default)]
pub struct FileRowRects {
    pub row: Rect,
    /// The dim folder segment: click edits the whole path.
    pub dir: Rect,
    /// The name segment: click names the file (Save As); in the template and
    /// builder modes the whole row renames the style / widget.
    pub name: Rect,
    /// `create folder` while the folder editor names a missing folder.
    pub create: Rect,
}

/// Left-truncated text: the deepest part survives behind a leading ellipsis.
pub fn left_ellipsis(s: &str, w: usize) -> String {
    if disp_w(s) <= w {
        return s.to_string();
    }
    if w == 0 {
        return String::new();
    }
    if w == 1 {
        return "…".to_string();
    }
    let mut out: Vec<char> = Vec::new();
    let mut used = 0;
    for c in s.chars().rev() {
        let cw = disp_w(&c.to_string()).max(1);
        if used + cw > w - 1 {
            break;
        }
        out.push(c);
        used += cw;
    }
    format!("…{}", out.iter().rev().collect::<String>())
}

/// Cells the row prefix (`␣label:␣`) takes.
fn prefix_w(label: &str) -> usize {
    1 + disp_w(label) + 2
}

/// Where the dim folder, the name and the right note land in a `width`-wide
/// row. The name is never cut for the folder; the note only takes its cells
/// when the folder keeps at least eight of its own.
struct RowPlan {
    dir_w: usize,
    name_w: usize,
    note_w: usize,
}

fn plan_row(title: &FileTitle, width: usize) -> RowPlan {
    let name_natural =
        disp_w(&title.name) + usize::from(title.star) + disp_w(&title.suffix);
    let dir_natural = disp_w(&title.dir);
    let note_natural = disp_w(&title.note);
    if name_natural + 1 > width {
        return RowPlan {
            dir_w: 0,
            name_w: width,
            note_w: 0,
        };
    }
    if name_natural + dir_natural + 1 + note_natural <= width {
        return RowPlan {
            dir_w: dir_natural,
            name_w: name_natural,
            note_w: note_natural,
        };
    }
    let space = width - name_natural;
    if note_natural > 0 && space >= note_natural + 1 + 8 {
        return RowPlan {
            dir_w: (space - note_natural - 1).min(dir_natural),
            name_w: name_natural,
            note_w: note_natural,
        };
    }
    RowPlan {
        dir_w: space.min(dir_natural),
        name_w: name_natural,
        note_w: 0,
    }
}

/// `create folder` affordance width (with its leading space).
const CREATE_W: usize = 14;

/// The File row split for the live state. Render and hit-testing share it, so
/// a click lands on the segment it looks like.
pub fn file_row_rects(areas: &LayoutAreas, app: &App) -> FileRowRects {
    let row = areas.menu_file;
    let mut out = FileRowRects {
        row,
        ..Default::default()
    };
    if row.width == 0 {
        return out;
    }
    let width = row.width as usize;
    if app.title_edit.is_some() {
        // The whole field after the prefix is one target; the folder editor
        // reserves its `create folder` affordance on the right.
        let used = prefix_w(app.file_title().label);
        let field_x = row.x.saturating_add(used as u16);
        let create_w = if app.title_folder_missing() { CREATE_W } else { 0 };
        out.dir = Rect::new(field_x, row.y, row.width.saturating_sub(used as u16 + create_w as u16), 1);
        out.name = out.dir;
        if create_w > 0 {
            out.create = Rect::new(
                row.x + row.width - create_w as u16,
                row.y,
                create_w as u16,
                1,
            );
        }
        return out;
    }
    if app.template.is_some() || app.builder.is_some() {
        out.name = Rect::new(row.x.saturating_add(prefix_w(app.file_title().label) as u16), row.y, row.width.saturating_sub(prefix_w(app.file_title().label) as u16), 1);
        return out;
    }
    let title = app.file_title();
    let plan = plan_row(&title, width.saturating_sub(prefix_w(title.label)));
    let x = row.x.saturating_add(prefix_w(title.label) as u16);
    out.dir = Rect::new(x, row.y, plan.dir_w as u16, 1);
    out.name = Rect::new(x + plan.dir_w as u16, row.y, plan.name_w as u16, 1);
    out
}

/// Render the File row: the label, the dim folder, the name, the red star
/// and the right-aligned note; or the inline editor while one is live.
fn render_file_row(f: &mut Frame, areas: &LayoutAreas, app: &App, t: &theme::Theme) {
    let row = areas.menu_file;
    if row.width == 0 {
        return;
    }
    let width = row.width as usize;
    let title = app.file_title();
    let label_style = Style::default()
        .fg(tool_var(t, "light_foreground"))
        .add_modifier(Modifier::BOLD);
    let colon = Style::default().fg(tool_var(t, "muted"));
    let dim = Style::default().fg(tool_var(t, "dark_foreground"));
    let name_style = Style::default().fg(tool_var(t, "foreground"));
    let star_style = Style::default()
        .fg(tool_var(t, "red"))
        .add_modifier(Modifier::BOLD);
    let field_style = Style::default()
        .fg(tool_var(t, "background"))
        .bg(tool_var(t, "accent"));
    let affordance = Style::default()
        .fg(tool_var(t, "accent"))
        .add_modifier(Modifier::BOLD);

    let mut spans = vec![
        Span::styled(" ", Style::default()),
        Span::styled(title.label.to_string(), label_style),
        Span::styled(":", colon),
        Span::styled(" ", Style::default()),
    ];
    let used = prefix_w(title.label);
    let rest = width.saturating_sub(used);

    // A style-template rename is edited here: the template's own panel shows
    // the slot readout, not the style picker.
    if app.template.is_some() {
        if let Some(edit) = app.style_edit.as_ref() {
            let buffer = edit.buffer.clone();
            spans.push(Span::styled(buffer.clone(), field_style));
            spans.push(Span::styled("█", field_style));
            let shown: usize = spans.iter().map(|s| disp_w(&s.content)).sum();
            if shown < width {
                spans.push(Span::styled(" ".repeat(width - shown), Style::default()));
            }
            f.render_widget(Paragraph::new(Line::from(spans)), row);
            return;
        }
    }
    if let Some(edit) = app.title_edit.as_ref() {
        let ext = match edit.kind {
            TitleEditKind::Name | TitleEditKind::Rename => ".oframe".to_string(),
            TitleEditKind::Folder => String::new(),
        };
        let create_w = if app.title_folder_missing() { CREATE_W } else { 0 };
        let budget = rest.saturating_sub(create_w);
        match edit.kind {
            TitleEditKind::Folder => {
                let view = caret_text(&edit.buf, edit.cursor, budget);
                spans.push(Span::styled(view.before, name_style));
                spans.push(Span::styled(view.caret, field_style));
                spans.push(Span::styled(view.after, name_style));
            }
            TitleEditKind::Name | TitleEditKind::Rename => {
                let ext_w = disp_w(&ext);
                let dir = format!("{}/", crate::app::App::short_path(&edit.dir));
                let dir_w = disp_w(&dir);
                let buf_w = disp_w(&edit.buf);
                let room = budget.saturating_sub(ext_w);
                if dir_w + buf_w + 1 > room {
                    // Keep the buffer readable: the folder gives way first.
                    let keep = room.saturating_sub(buf_w + 1);
                    spans.push(Span::styled(left_ellipsis(&dir, keep), dim));
                } else {
                    spans.push(Span::styled(dir, dim));
                }
                if edit.select_all {
                    let shown = left_ellipsis(&edit.buf, room.saturating_sub(1));
                    spans.push(Span::styled(shown, field_style));
                } else {
                    let view = caret_text(&edit.buf, edit.cursor, room.saturating_sub(1));
                    spans.push(Span::styled(view.before, name_style));
                    spans.push(Span::styled(view.caret, field_style));
                    spans.push(Span::styled(view.after, name_style));
                }
                spans.push(Span::styled(ext, dim));
            }
        }
        let shown: usize = spans.iter().map(|s| disp_w(&s.content)).sum();
        if create_w > 0 {
            if shown < width - create_w {
                spans.push(Span::styled(
                    " ".repeat(width - create_w - shown),
                    Style::default(),
                ));
            }
            spans.push(Span::styled(
                fit_to(" create folder", create_w),
                affordance,
            ));
        } else if shown < width {
            spans.push(Span::styled(" ".repeat(width - shown), Style::default()));
        }
        f.render_widget(Paragraph::new(Line::from(spans)), row);
        return;
    }

    let plan = plan_row(&title, rest);
    spans.push(Span::styled(left_ellipsis(&title.dir, plan.dir_w), dim));
    let tail_w = usize::from(title.star) + disp_w(&title.suffix);
    let name = truncate_ellipsis(&title.name, plan.name_w.saturating_sub(tail_w));
    let name_w = disp_w(&name);
    spans.push(Span::styled(name, name_style));
    let star = title.star && plan.name_w > 0;
    if star {
        spans.push(Span::styled("*", star_style));
    }
    if !title.suffix.is_empty() {
        spans.push(Span::styled(title.suffix.clone(), dim));
    }
    let mut shown = used + plan.dir_w + name_w + usize::from(star) + disp_w(&title.suffix);
    if plan.note_w > 0 {
        let pad = width.saturating_sub(shown + plan.note_w);
        spans.push(Span::styled(" ".repeat(pad), Style::default()));
        spans.push(Span::styled(title.note.clone(), dim));
    } else {
        shown = shown.min(width);
        spans.push(Span::styled(" ".repeat(width - shown), Style::default()));
    }
    f.render_widget(Paragraph::new(Line::from(spans)), row);
}

/// A field buffer split around its caret for a `budget`-wide row: the head
/// drops behind an ellipsis only as far as the caret needs it to, and the
/// caret is the char under it (or a trailing block at the end).
struct CaretText {
    before: String,
    caret: String,
    after: String,
}

fn caret_text(buf: &str, cursor: usize, budget: usize) -> CaretText {
    let chars: Vec<char> = buf.chars().collect();
    let at = cursor.min(chars.len());
    let head: String = chars[..at].iter().collect();
    let head_w = disp_w(&head);
    let total = disp_w(buf);
    let keep = budget.saturating_sub(1);
    let before = if total <= keep {
        head
    } else {
        let skip = (total - keep).min(head_w);
        let start: usize = {
            let mut used = 0;
            let mut idx = 0;
            for (i, c) in head.chars().enumerate() {
                used += disp_w(&c.to_string()).max(1);
                if used > skip {
                    idx = i;
                    break;
                }
                idx = i + 1;
            }
            idx
        };
        chars[start..at].iter().collect()
    };
    let before_w = disp_w(&before);
    let (caret, after) = match chars.get(at) {
        Some(c) => {
            let room = keep.saturating_sub(before_w);
            let tail: String = chars[at + 1..].iter().collect();
            (c.to_string(), truncate_to(&tail, room.saturating_sub(1)))
        }
        None => ("█".to_string(), String::new()),
    };
    CaretText {
        before,
        caret,
        after,
    }
}

/// Map a click in the File row to the segment it lands on.
pub fn hit_file_row(areas: &LayoutAreas, app: &App, col: u16, row: u16) -> Option<FileRowHit> {
    let r = file_row_rects(areas, app);
    if !contains(r.row, col, row) {
        return None;
    }
    if contains(r.create, col, row) {
        return Some(FileRowHit::CreateFolder);
    }
    if contains(r.dir, col, row) {
        return Some(FileRowHit::Dir);
    }
    Some(FileRowHit::Name)
}

/// Which part of the File row a click hit.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum FileRowHit {
    Name,
    Dir,
    CreateFolder,
}

/// Dropdown row under `(col, row)`, if any (dividers included; the caller
/// ignores divider presses).
pub fn hit_edit_menu(areas: &LayoutAreas, col: u16, row: u16) -> Option<usize> {
    let rect = edit_menu_rect(areas, EDIT_ITEMS.len() as u16);
    if !contains(rect, col, row) {
        return None;
    }
    let off = row - rect.y;
    if off == 0 || off as usize > EDIT_ITEMS.len() {
        return None;
    }
    Some(off as usize - 1)
}

pub(crate) fn render_edit_menu(f: &mut Frame, areas: &LayoutAreas, app: &App, t: &theme::Theme) {
    let Some(menu) = app.edit_menu.as_ref() else {
        return;
    };
    let rect = edit_menu_rect(areas, EDIT_ITEMS.len() as u16);
    if rect.width < 4 || rect.height < 4 {
        return;
    }
    f.render_widget(Clear, rect);
    let edge = Style::default().fg(tool_var(t, "yellow"));
    let title = Style::default()
        .fg(tool_var(t, "light_foreground"))
        .add_modifier(Modifier::BOLD);
    let inner_w = rect.width.saturating_sub(2) as usize;
    let spans = vec![
        Span::styled("╭─┐", edge),
        Span::styled("Edit", title),
        Span::styled("┌", edge),
        Span::styled("─".repeat(rect.width.saturating_sub(9) as usize), edge),
        Span::styled("╮", edge),
    ];
    let mut lines = vec![Line::from(spans)];
    let hover = menu.hover;
    for (i, item) in EDIT_ITEMS.iter().enumerate() {
        if *item == EditItem::Divider {
            lines.push(Line::from(vec![
                Span::styled("├", edge),
                Span::styled(
                    "─".repeat(inner_w),
                    Style::default().fg(tool_var(t, "selection")),
                ),
                Span::styled("┤", edge),
            ]));
            continue;
        }
        let enabled = item.enabled(app);
        let text = fit_to(&format!(" {} ", item.label()), inner_w);
        let style = if !enabled {
            Style::default().fg(tool_var(t, "dark_foreground"))
        } else if hover == Some(i) {
            Style::default().fg(tool_var(t, "background")).bg(t.accent)
        } else {
            Style::default().fg(tool_var(t, "foreground"))
        };
        lines.push(Line::from(vec![
            Span::styled("│", edge),
            Span::styled(text, style),
            Span::styled("│", edge),
        ]));
    }
    lines.push(Line::from(vec![
        Span::styled("╰", edge),
        Span::styled(
            "─".repeat(inner_w),
            Style::default().fg(tool_var(t, "yellow")),
        ),
        Span::styled("╯", edge),
    ]));
    f.render_widget(Paragraph::new(lines), rect);
}

/// Edit-menu hover: the row index under the pointer (dividers included).
pub fn edit_menu_hover(areas: &LayoutAreas, col: u16, row: u16) -> Option<Option<usize>> {
    let rect = edit_menu_rect(areas, EDIT_ITEMS.len() as u16);
    if contains(rect, col, row) {
        Some(hit_edit_menu(areas, col, row))
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::ui::geometry::compute_layout_mode;
    use crate::ui::test_support::{harness, render_to_buf_sized};

    #[test]
    fn narrow_layout_clips_menu_and_still_renders() {
        let a = compute_layout_mode(Rect::new(0, 0, 60, 24), 3, 3, false);
        assert!(!a.too_small);
        let end = a.menu_top.x + a.menu_top.width;
        for r in [a.menu_new, a.menu_save, a.menu_saveas, a.menu_load, a.menu_edit] {
            assert!(r.x >= a.menu_top.x, "menu rect left of menu_top: {r:?}");
            assert!(r.x + r.width <= end, "menu rect overflows: {r:?}");
        }
        assert!(a.menu_top.width < 33, "test needs a narrow menu");
        assert_eq!(a.menu_edit.width, 0, "Edit clips away");
        assert_eq!(
            hit_menu(&a, a.menu_new.x, a.menu_new.y),
            Some(MenuAction::New)
        );
        let (mut app, t) = harness();
        let _ = render_to_buf_sized(&mut app, &t, 60, 24);
        // Wide bar: every label rect hit-maps back to its action.
        let wide = compute_layout_mode(Rect::new(0, 0, 80, 24), 3, 3, false);
        let at = |r: Rect| hit_menu(&wide, r.x, r.y);
        assert_eq!(wide.menu_quit.width, 1, "Quit falls back to its glyph");
        assert_eq!(wide.menu_settings.width, 1, "Settings falls back to a gear");
        assert_eq!(at(wide.menu_new), Some(MenuAction::New));
        assert_eq!(at(wide.menu_save), Some(MenuAction::Save));
        assert_eq!(at(wide.menu_saveas), Some(MenuAction::SaveAs));
        assert_eq!(at(wide.menu_load), Some(MenuAction::Load));
        assert_eq!(at(wide.menu_edit), Some(MenuAction::Edit));
        assert_eq!(at(wide.menu_settings), Some(MenuAction::Settings));
        assert_eq!(at(wide.menu_quit), Some(MenuAction::Quit));
        assert_eq!(hit_menu(&wide, 0, 0), None);
    }

}
