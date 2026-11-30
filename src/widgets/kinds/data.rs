//! Data kinds: list, table, tree, menu, menubar, statusbar, keyhints,
//! breadcrumb.

use crate::model::{width_of, PropValue};

use crate::widgets::cellbuf::{ellipsize, CellBuf};
use crate::widgets::{record_bool, record_int, record_text, RenderCtx};

const MAX_COLS: usize = 64;

/// A selected row reads in `selected_fg`/`selected_bg`, any other row in
/// `text`; cells painted over a selection bar take the same pair.
fn row_ink(selected: bool) -> (&'static str, Option<&'static str>) {
    if selected {
        ("selected_fg", Some("selected_bg"))
    } else {
        ("text", None)
    }
}

fn row_fill(buf: &mut CellBuf, ctx: &RenderCtx, y: usize, selected: bool) {
    if selected {
        buf.fill_block(0, y as i32, ctx.w, ctx, "selected_fg", "selected_bg");
    }
}

fn overflow(ctx: &RenderCtx, buf: &mut CellBuf, y: usize, slot: &str, role: &'static str) {
    buf.glyph(ctx.w.saturating_sub(1) as i32, y as i32, slot, ctx, role);
}

pub(crate) fn render_list(ctx: &RenderCtx, buf: &mut CellBuf) {
    let items = ctx.list("items");
    let selected = ctx.int("selected");
    let scroll = ctx.int("scroll").max(0) as usize;
    let marker = ctx.flag("marker");
    let numbered = ctx.flag("numbered");
    let digits = items.len().max(1).to_string().len();
    for row in 0..ctx.h {
        let idx = scroll + row;
        let Some(item) = items.get(idx) else { break };
        let sel = selected >= 0 && idx == selected as usize;
        let (role, bg) = row_ink(sel);
        row_fill(buf, ctx, row, sel);
        let mut x = 0usize;
        if marker {
            let mark = if sel {
                "list.marker"
            } else {
                "list.marker_off"
            };
            let mark_role = if sel { role } else { "dim" };
            match (sel, bg) {
                (true, Some(bg)) => {
                    x += buf.glyph_on(x as i32, row as i32, mark, ctx, mark_role, Some(bg));
                }
                _ => {
                    x += buf.glyph(x as i32, row as i32, mark, ctx, mark_role);
                }
            }
            x += match bg {
                Some(bg) => buf.say_on(x as i32, row as i32, ctx.w.saturating_sub(x), " ", ctx, role, bg),
                None => buf.say(x as i32, row as i32, ctx.w.saturating_sub(x), " ", ctx, role),
            };
        }
        if numbered {
            let n = format!("{:>digits$}. ", idx + 1);
            let max = ctx.w.saturating_sub(x);
            x += match (sel, bg) {
                (true, Some(bg)) => {
                    buf.say_on(x as i32, row as i32, max, &n, ctx, role, bg)
                }
                _ => buf.say(x as i32, row as i32, max, &n, ctx, "dim"),
            };
        }
        let text = item.as_str().unwrap_or("");
        let shown = ellipsize(text, ctx.w.saturating_sub(x));
        let max = ctx.w.saturating_sub(x);
        match bg {
            Some(bg) => {
                buf.say_on(x as i32, row as i32, max, &shown, ctx, role, bg);
            }
            None => {
                buf.say(x as i32, row as i32, max, &shown, ctx, role);
            }
        }
    }
    if ctx.h > 0 && scroll > 0 {
        overflow(ctx, buf, 0, "list.more", "dim");
    }
    if ctx.h > 0 && scroll + ctx.h < items.len() {
        overflow(ctx, buf, ctx.h - 1, "list.more", "dim");
    }
}

struct Column {
    title: String,
    w: usize,
    align: String,
}

fn table_cell_text(item: &PropValue, col: &Column, index: usize, sep: &str) -> String {
    match item {
        PropValue::Record(rec) => record_text(rec, &col.title).to_string(),
        PropValue::Text(text) => text
            .split(sep)
            .nth(index)
            .map(|s| s.trim().to_string())
            .unwrap_or_default(),
        _ => String::new(),
    }
}

fn pad_cell(text: &str, w: usize, align: &str) -> String {
    let text = ellipsize(text, w);
    let tw = width_of(&text);
    let pad = w.saturating_sub(tw);
    match align {
        "right" => format!("{}{}", " ".repeat(pad), text),
        "center" => {
            let left = pad / 2;
            format!("{}{}{}", " ".repeat(left), text, " ".repeat(pad - left))
        }
        _ => format!("{}{}", text, " ".repeat(pad)),
    }
}

pub(crate) fn render_table(ctx: &RenderCtx, buf: &mut CellBuf) {
    let col_items = ctx.list("columns");
    let rows = ctx.list("rows");
    let sep_text = ctx.text("col_sep");
    let sep = if sep_text.is_empty() { "|" } else { sep_text };
    let mut columns: Vec<Column> = col_items
        .iter()
        .take(MAX_COLS)
        .map(|item| {
            let rec = item.as_record();
            Column {
                title: rec
                    .map(|r| record_text(r, "title").to_string())
                    .unwrap_or_default(),
                w: rec.map(|r| record_int(r, "w")).unwrap_or(0).max(0) as usize,
                align: rec
                    .map(|r| record_text(r, "align").to_string())
                    .unwrap_or_else(|| "left".to_string()),
            }
        })
        .collect();
    if columns.is_empty() {
        columns.push(Column {
            title: String::new(),
            w: ctx.w,
            align: "left".to_string(),
        });
    }
    // Auto width from header and visible rows.
    for (ci, col) in columns.iter_mut().enumerate() {
        if col.w > 0 {
            continue;
        }
        let mut auto = width_of(&col.title);
        for row in rows.iter().take(crate::widgets::schema::MAX_LIST) {
            auto = auto.max(width_of(&table_cell_text(row, col, ci, sep)));
        }
        col.w = auto.max(1).min(ctx.w);
    }
    // Shrink to the rect, dropping trailing columns when even 1 cell each
    // cannot fit.
    let gap = 3usize; // " │ "
    loop {
        let total: usize =
            columns.iter().map(|c| c.w).sum::<usize>() + gap * columns.len().saturating_sub(1);
        if total <= ctx.w {
            break;
        }
        if columns.len() > 1 && columns.last().is_some_and(|c| c.w <= 1) {
            columns.pop();
            continue;
        }
        if let Some(widest) = columns.iter_mut().filter(|c| c.w > 1).max_by_key(|c| c.w) {
            widest.w -= 1;
        } else {
            break;
        }
    }
    let header_rule = ctx.flag("header_rule");
    let mut x = 0usize;
    for (i, col) in columns.iter().enumerate() {
        if i > 0 {
            x += buf.glyph(x as i32, 0, "table.vsep", ctx, "dim");
            x += buf.say(x as i32, 0, ctx.w.saturating_sub(x), " ", ctx, "dim");
        }
        let cell = pad_cell(&col.title, col.w, &col.align);
        x += buf.say(x as i32, 0, ctx.w.saturating_sub(x), &cell, ctx, "header");
        if i + 1 < columns.len() {
            x += buf.say(x as i32, 0, ctx.w.saturating_sub(x), " ", ctx, "dim");
        }
    }
    let mut y = 1usize;
    if header_rule && ctx.h > 1 {
        let mut rx = 0usize;
        for (i, col) in columns.iter().enumerate() {
            if i > 0 {
                rx += buf.glyph(rx as i32, y as i32, "table.rule", ctx, "border");
                rx += buf.glyph(rx as i32, y as i32, "table.cross", ctx, "border");
                rx += buf.glyph(rx as i32, y as i32, "table.rule", ctx, "border");
            }
            rx += buf.glyph_run(rx as i32, y as i32, col.w, "table.rule", ctx, "border");
        }
        y += 1;
    }
    let selected = ctx.int("selected");
    let visible = ctx.h.saturating_sub(y);
    for row in 0..visible {
        let Some(item) = rows.get(row) else { break };
        let sel = selected >= 0 && row == selected as usize;
        let (role, bg) = row_ink(sel);
        if sel {
            buf.fill_block(0, (y + row) as i32, ctx.w, ctx, "selected_fg", "selected_bg");
        }
        let mut rx = 0usize;
        for (ci, col) in columns.iter().enumerate() {
            if ci > 0 {
                let max = ctx.w.saturating_sub(rx);
                rx += match bg {
                    Some(bg) => {
                        buf.glyph_on(rx as i32, (y + row) as i32, "table.vsep", ctx, role, Some(bg))
                    }
                    None => buf.glyph(rx as i32, (y + row) as i32, "table.vsep", ctx, "dim"),
                };
                rx += match bg {
                    Some(bg) => buf.say_on(rx as i32, (y + row) as i32, max, " ", ctx, role, bg),
                    None => buf.say(rx as i32, (y + row) as i32, max, " ", ctx, role),
                };
            }
            let text = table_cell_text(item, col, ci, sep);
            let cell = pad_cell(&text, col.w, &col.align);
            let max = ctx.w.saturating_sub(rx);
            rx += match bg {
                Some(bg) => buf.say_on(rx as i32, (y + row) as i32, max, &cell, ctx, role, bg),
                None => buf.say(rx as i32, (y + row) as i32, max, &cell, ctx, role),
            };
            if ci + 1 < columns.len() {
                let max = ctx.w.saturating_sub(rx);
                rx += match bg {
                    Some(bg) => buf.say_on(rx as i32, (y + row) as i32, max, " ", ctx, role, bg),
                    None => buf.say(rx as i32, (y + row) as i32, max, " ", ctx, role),
                };
            }
        }
    }
    if y < ctx.h && rows.len() > visible {
        overflow(ctx, buf, ctx.h - 1, "table.more", "dim");
    }
}

pub(crate) fn render_tree(ctx: &RenderCtx, buf: &mut CellBuf) {
    let items = ctx.list("items");
    let selected = ctx.int("selected");
    let icons = ctx.flag("icons");
    // Collapsed rows hide their descendants; indices stay the file's own so
    // `selected` keeps pointing at the same item.
    let mut visible: Vec<(usize, &crate::model::PropValue)> = Vec::new();
    let mut hide: Option<usize> = None;
    for (idx, item) in items
        .iter()
        .take(crate::widgets::schema::MAX_LIST)
        .enumerate()
    {
        let Some(rec) = item.as_record() else {
            continue;
        };
        let depth = record_int(rec, "depth").max(0) as usize;
        if let Some(hidden) = hide {
            if depth > hidden {
                continue;
            }
            hide = None;
        }
        visible.push((idx, item));
        if !record_bool(rec, "expanded") {
            hide = Some(depth);
        }
    }
    for (row, (idx, item)) in visible.iter().take(ctx.h).enumerate() {
        let Some(rec) = item.as_record() else {
            continue;
        };
        let depth = record_int(rec, "depth").max(0) as usize;
        let label = record_text(rec, "label");
        let expanded = record_bool(rec, "expanded");
        let sel = selected >= 0 && *idx == selected as usize;
        let (role, bg) = row_ink(sel);
        if sel {
            buf.fill_block(0, row as i32, ctx.w, ctx, "selected_fg", "selected_bg");
        }
        let mut x = 0usize;
        let say = |buf: &mut CellBuf, x: usize, text: &str, role: &str| -> usize {
            let max = ctx.w.saturating_sub(x);
            match bg {
                Some(bg) => buf.say_on(x as i32, row as i32, max, text, ctx, role, bg),
                None => buf.say(x as i32, row as i32, max, text, ctx, role),
            }
        };
        let glyph = |buf: &mut CellBuf, x: usize, slot: &str, role: &str| -> usize {
            match bg {
                Some(bg) => buf.glyph_on(x as i32, row as i32, slot, ctx, role, Some(bg)),
                None => buf.glyph(x as i32, row as i32, slot, ctx, role),
            }
        };
        if icons {
            let next = visible.get(row + 1).and_then(|(_, v)| v.as_record());
            let has_children = items
                .get(idx + 1)
                .and_then(|v| v.as_record())
                .is_some_and(|r| record_int(r, "depth").max(0) as usize > depth);
            let next_same_or_shallower =
                next.is_some_and(|r| record_int(r, "depth").max(0) as usize <= depth);
            let dim = if sel { role } else { "dim" };
            if depth > 0 {
                let indent = (depth - 1) * 2;
                x += say(buf, x, &" ".repeat(indent.min(ctx.w)), role);
                let branch = if next_same_or_shallower {
                    "tree.elbow"
                } else {
                    "tree.tee"
                };
                x += glyph(buf, x, branch, dim);
            }
            let mark = if has_children {
                if expanded {
                    "tree.open"
                } else {
                    "tree.closed"
                }
            } else {
                ""
            };
            if mark.is_empty() {
                x += say(buf, x, " ", dim);
            } else {
                x += glyph(buf, x, mark, dim);
            }
            x += say(buf, x, " ", role);
        } else {
            let indent = depth * 2;
            x += say(buf, x, &" ".repeat(indent.min(ctx.w)), role);
        }
        let shown = ellipsize(label, ctx.w.saturating_sub(x));
        say(buf, x, &shown, role);
    }
    if ctx.h > 0 && visible.len() > ctx.h {
        overflow(ctx, buf, ctx.h - 1, "list.more", "dim");
    }
}

pub(crate) fn render_menu(ctx: &RenderCtx, buf: &mut CellBuf) {
    let items = ctx.list("items");
    let selected = ctx.int("selected");
    let bordered = ctx.flag("border");
    let (x0, y0, iw, ih) = if bordered {
        let b = ctx.border("rounded");
        if ctx.w < 2 {
            let slot = b.slot("v");
            for y in 0..ctx.h {
                buf.glyph(0, y as i32, &slot, ctx, "border");
            }
            return;
        }
        for x in 1..ctx.w.saturating_sub(1) {
            buf.glyph(x as i32, 0, &b.slot("h"), ctx, "border");
            buf.glyph(x as i32, ctx.h as i32 - 1, &b.slot("h"), ctx, "border");
        }
        buf.glyph(0, 0, &b.slot("tl"), ctx, "border");
        buf.glyph(ctx.w as i32 - 1, 0, &b.slot("tr"), ctx, "border");
        buf.glyph(0, ctx.h as i32 - 1, &b.slot("bl"), ctx, "border");
        buf.glyph(ctx.w as i32 - 1, ctx.h as i32 - 1, &b.slot("br"), ctx, "border");
        for y in 1..ctx.h.saturating_sub(1) {
            buf.glyph(0, y as i32, &b.slot("v"), ctx, "border");
            buf.glyph(ctx.w as i32 - 1, y as i32, &b.slot("v"), ctx, "border");
        }
        (
            1usize,
            1usize,
            ctx.w.saturating_sub(2),
            ctx.h.saturating_sub(2),
        )
    } else {
        (0, 0, ctx.w, ctx.h)
    };
    if iw == 0 || ih == 0 {
        return;
    }
    for row in 0..ih {
        let Some(item) = items.get(row) else { break };
        let Some(rec) = item.as_record() else {
            continue;
        };
        let y = y0 + row;
        let sep = record_bool(rec, "sep");
        if sep {
            if bordered {
                buf.glyph(0, y as i32, "menu.rule_l", ctx, "border");
                buf.glyph(ctx.w as i32 - 1, y as i32, "menu.rule_r", ctx, "border");
            }
            buf.glyph_run(x0 as i32, y as i32, iw, "menu.rule", ctx, "border");
            continue;
        }
        let sel = selected >= 0 && row == selected as usize;
        let (role, bg) = row_ink(sel);
        if sel {
            buf.fill_block(x0 as i32, y as i32, iw, ctx, "selected_fg", "selected_bg");
        }
        let label = record_text(rec, "label");
        let hotkey = record_text(rec, "hotkey");
        let hw = width_of(hotkey);
        let max_label = iw.saturating_sub(hw + 2);
        let shown = ellipsize(label, max_label);
        let max = iw.saturating_sub(1);
        match bg {
            Some(bg) => {
                buf.say_on(x0 as i32 + 1, y as i32, max, &shown, ctx, role, bg);
            }
            None => {
                buf.say(x0 as i32 + 1, y as i32, max, &shown, ctx, role);
            }
        }
        if hw > 0 && hw < iw {
            let hx = (x0 + iw - hw - 1) as i32;
            match bg {
                Some(bg) => {
                    buf.say_on(hx, y as i32, hw, hotkey, ctx, role, bg);
                }
                None => {
                    buf.say(hx, y as i32, hw, hotkey, ctx, "hotkey");
                }
            }
        }
    }
    if ih > 0 && items.len() > ih {
        buf.glyph(
            (x0 + iw - 1) as i32,
            (y0 + ih - 1) as i32,
            "list.more",
            ctx,
            "dim",
        );
    }
}

pub(crate) fn render_menubar(ctx: &RenderCtx, buf: &mut CellBuf) {
    let items = ctx.list("items");
    let active = ctx.int("active");
    let mut x = 0usize;
    for (i, item) in items.iter().take(64).enumerate() {
        if i > 0 {
            x += buf.glyph(x as i32, 0, "menubar.sep", ctx, "dim");
        }
        let text = item.as_str().unwrap_or("");
        let is_active = active >= 0 && i == active as usize;
        let padded = if is_active {
            format!(" {text} ")
        } else {
            text.to_string()
        };
        let max = ctx.w.saturating_sub(x);
        x += if is_active {
            buf.say_on(x as i32, 0, max, &padded, ctx, "selected_fg", "selected_bg")
        } else {
            buf.say(x as i32, 0, max, &padded, ctx, "text")
        };
        if x >= ctx.w {
            break;
        }
    }
}

pub(crate) fn render_statusbar(ctx: &RenderCtx, buf: &mut CellBuf) {
    let segments = ctx.list("segments");
    let mode = ctx.flag("mode");
    buf.fill_block(0, 0, ctx.w, ctx, "text", "bar_bg");
    let mut x = 0usize;
    for (i, item) in segments.iter().take(64).enumerate() {
        if i > 0 {
            let sep = format!(" {} ", ctx.text("separator"));
            x += buf.say(x as i32, 0, ctx.w.saturating_sub(x), &sep, ctx, "dim");
        }
        let Some(rec) = item.as_record() else {
            continue;
        };
        let text = record_text(rec, "text");
        let role = record_text(rec, "role");
        let is_mode = i == 0 && mode;
        let shown = if is_mode {
            format!(" {text} ")
        } else {
            text.to_string()
        };
        let max = ctx.w.saturating_sub(x);
        x += if is_mode {
            buf.say_on(x as i32, 0, max, &shown, ctx, "mode_fg", "mode_bg")
        } else {
            buf.say_on(x as i32, 0, max, &shown, ctx, role, "bar_bg")
        };
        if x >= ctx.w {
            break;
        }
    }
}

pub(crate) fn render_keyhints(ctx: &RenderCtx, buf: &mut CellBuf) {
    let hints = ctx.list("hints");
    let sep = ctx.text("separator");
    let align = ctx.text("align");
    let mut spans: Vec<(String, &'static str)> = Vec::new();
    for (i, item) in hints.iter().take(64).enumerate() {
        let Some(rec) = item.as_record() else {
            continue;
        };
        if i > 0 && !sep.is_empty() {
            spans.push((sep.to_string(), "dim"));
        }
        spans.push((record_text(rec, "key").to_string(), "hotkey"));
        let label = record_text(rec, "label");
        if !label.is_empty() {
            spans.push((format!(" {label}"), "dim"));
        }
    }
    let total: usize = spans.iter().map(|(s, _)| width_of(s)).sum();
    let mut x = match align {
        "right" => ctx.w.saturating_sub(total),
        "center" => ctx.w.saturating_sub(total) / 2,
        _ => 0,
    };
    for (text, role) in spans {
        if x >= ctx.w {
            break;
        }
        x += buf.say(x as i32, 0, ctx.w.saturating_sub(x), &text, ctx, role);
    }
}

pub(crate) fn render_breadcrumb(ctx: &RenderCtx, buf: &mut CellBuf) {
    let segments = ctx.list("segments");
    let active = ctx.int("active");
    let sep = ctx.text("separator");
    let mut x = 0usize;
    for (i, item) in segments.iter().take(64).enumerate() {
        if i > 0 {
            let gap = format!(" {sep} ");
            x += buf.say(x as i32, 0, ctx.w.saturating_sub(x), &gap, ctx, "dim");
        }
        let text = item.as_str().unwrap_or("");
        let role = if active >= 0 && i == active as usize {
            "title"
        } else {
            "text"
        };
        x += buf.say(x as i32, 0, ctx.w.saturating_sub(x), text, ctx, role);
        if x >= ctx.w {
            break;
        }
    }
}
