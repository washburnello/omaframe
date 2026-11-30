//! Data kinds: list, table, tree, menu, menubar, statusbar, keyhints,
//! breadcrumb.

use crate::model::{width_of, PropValue};

use crate::widgets::cellbuf::{ellipsize, CellBuf};
use crate::widgets::{record_bool, record_int, record_text, RenderCtx};

const MAX_COLS: usize = 64;

fn row_bg(
    ctx: &RenderCtx,
    selected: bool,
) -> (crate::model::PaintColor, Option<crate::model::PaintColor>) {
    if selected {
        ctx.paint_on("selected_fg", "selected_bg")
    } else {
        ctx.paint("text")
    }
}

fn overflow(ctx: &RenderCtx, buf: &mut CellBuf, y: usize, slot: &str, role: &'static str) {
    let (fg, bg) = ctx.paint(role);
    buf.put(
        ctx.w.saturating_sub(1) as i32,
        y as i32,
        ctx.glyph(slot),
        fg,
        bg,
    );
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
        let (fg, bg) = row_bg(ctx, sel);
        if sel {
            buf.fill(0, row as i32, ctx.w, " ", fg.clone(), bg.clone());
        }
        let mut x = 0usize;
        if marker {
            let (mfg, mbg) = if sel {
                row_bg(ctx, true)
            } else {
                ctx.paint("dim")
            };
            let mark = if sel {
                ctx.glyph("list.marker")
            } else {
                ctx.glyph("list.marker_off")
            };
            x += buf.text(x as i32, row as i32, ctx.w, mark, mfg, mbg);
            x += buf.text(
                x as i32,
                row as i32,
                ctx.w.saturating_sub(x),
                " ",
                fg.clone(),
                bg.clone(),
            );
        }
        if numbered {
            let (nfg, nbg) = if sel {
                row_bg(ctx, true)
            } else {
                ctx.paint("dim")
            };
            let n = format!("{:>digits$}. ", idx + 1);
            x += buf.text(x as i32, row as i32, ctx.w.saturating_sub(x), &n, nfg, nbg);
        }
        let text = item.as_str().unwrap_or("");
        let shown = ellipsize(text, ctx.w.saturating_sub(x));
        buf.text(
            x as i32,
            row as i32,
            ctx.w.saturating_sub(x),
            &shown,
            fg,
            bg,
        );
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
    let (hfg, hbg) = ctx.paint("header");
    let (sfg, sbg) = ctx.paint("dim");
    let mut x = 0usize;
    for (i, col) in columns.iter().enumerate() {
        if i > 0 {
            x += buf.text(
                x as i32,
                0,
                ctx.w.saturating_sub(x),
                ctx.glyph("table.vsep"),
                sfg.clone(),
                sbg.clone(),
            );
            x += buf.text(
                x as i32,
                0,
                ctx.w.saturating_sub(x),
                " ",
                sfg.clone(),
                sbg.clone(),
            );
        }
        let cell = pad_cell(&col.title, col.w, &col.align);
        x += buf.text(
            x as i32,
            0,
            ctx.w.saturating_sub(x),
            &cell,
            hfg.clone(),
            hbg.clone(),
        );
        if i + 1 < columns.len() {
            x += buf.text(
                x as i32,
                0,
                ctx.w.saturating_sub(x),
                " ",
                sfg.clone(),
                sbg.clone(),
            );
        }
    }
    let mut y = 1usize;
    if header_rule && ctx.h > 1 {
        let (rfg, rbg) = ctx.paint("border");
        let mut rx = 0usize;
        for (i, col) in columns.iter().enumerate() {
            if i > 0 {
                rx += buf.text(
                    rx as i32,
                    y as i32,
                    ctx.w.saturating_sub(rx),
                    ctx.glyph("table.rule"),
                    rfg.clone(),
                    rbg.clone(),
                );
                rx += buf.text(
                    rx as i32,
                    y as i32,
                    ctx.w.saturating_sub(rx),
                    ctx.glyph("table.cross"),
                    rfg.clone(),
                    rbg.clone(),
                );
                rx += buf.text(
                    rx as i32,
                    y as i32,
                    ctx.w.saturating_sub(rx),
                    ctx.glyph("table.rule"),
                    rfg.clone(),
                    rbg.clone(),
                );
            }
            rx += buf.fill(
                rx as i32,
                y as i32,
                col.w,
                ctx.glyph("table.rule"),
                rfg.clone(),
                rbg.clone(),
            );
        }
        y += 1;
    }
    let selected = ctx.int("selected");
    let visible = ctx.h.saturating_sub(y);
    for row in 0..visible {
        let Some(item) = rows.get(row) else { break };
        let sel = selected >= 0 && row == selected as usize;
        let (fg, bg) = row_bg(ctx, sel);
        if sel {
            buf.fill(0, (y + row) as i32, ctx.w, " ", fg.clone(), bg.clone());
        }
        let mut rx = 0usize;
        for (ci, col) in columns.iter().enumerate() {
            if ci > 0 {
                let (vfg, vbg) = if sel {
                    row_bg(ctx, true)
                } else {
                    ctx.paint("dim")
                };
                rx += buf.text(
                    rx as i32,
                    (y + row) as i32,
                    ctx.w.saturating_sub(rx),
                    ctx.glyph("table.vsep"),
                    vfg.clone(),
                    vbg.clone(),
                );
                rx += buf.text(
                    rx as i32,
                    (y + row) as i32,
                    ctx.w.saturating_sub(rx),
                    " ",
                    fg.clone(),
                    bg.clone(),
                );
            }
            let text = table_cell_text(item, col, ci, sep);
            let cell = pad_cell(&text, col.w, &col.align);
            rx += buf.text(
                rx as i32,
                (y + row) as i32,
                ctx.w.saturating_sub(rx),
                &cell,
                fg.clone(),
                bg.clone(),
            );
            if ci + 1 < columns.len() {
                rx += buf.text(
                    rx as i32,
                    (y + row) as i32,
                    ctx.w.saturating_sub(rx),
                    " ",
                    fg.clone(),
                    bg.clone(),
                );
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
        let (fg, bg) = row_bg(ctx, sel);
        if sel {
            buf.fill(0, row as i32, ctx.w, " ", fg.clone(), bg.clone());
        }
        let mut x = 0usize;
        if icons {
            let next = visible.get(row + 1).and_then(|(_, v)| v.as_record());
            let has_children = items
                .get(idx + 1)
                .and_then(|v| v.as_record())
                .is_some_and(|r| record_int(r, "depth").max(0) as usize > depth);
            let next_same_or_shallower =
                next.is_some_and(|r| record_int(r, "depth").max(0) as usize <= depth);
            let (dfg, dbg) = if sel {
                row_bg(ctx, true)
            } else {
                ctx.paint("dim")
            };
            if depth > 0 {
                let indent = (depth - 1) * 2;
                x += buf.text(
                    x as i32,
                    row as i32,
                    ctx.w.saturating_sub(x),
                    &" ".repeat(indent.min(ctx.w)),
                    fg.clone(),
                    bg.clone(),
                );
                let branch = if next_same_or_shallower {
                    ctx.glyph("tree.elbow")
                } else {
                    ctx.glyph("tree.tee")
                };
                x += buf.text(
                    x as i32,
                    row as i32,
                    ctx.w.saturating_sub(x),
                    branch,
                    dfg.clone(),
                    dbg.clone(),
                );
            }
            let mark = if has_children {
                if expanded {
                    ctx.glyph("tree.open")
                } else {
                    ctx.glyph("tree.closed")
                }
            } else {
                " "
            };
            x += buf.text(
                x as i32,
                row as i32,
                ctx.w.saturating_sub(x),
                mark,
                dfg.clone(),
                dbg.clone(),
            );
            x += buf.text(
                x as i32,
                row as i32,
                ctx.w.saturating_sub(x),
                " ",
                fg.clone(),
                bg.clone(),
            );
        } else {
            let indent = depth * 2;
            x += buf.text(
                x as i32,
                row as i32,
                ctx.w.saturating_sub(x),
                &" ".repeat(indent.min(ctx.w)),
                fg.clone(),
                bg.clone(),
            );
        }
        let shown = ellipsize(label, ctx.w.saturating_sub(x));
        buf.text(
            x as i32,
            row as i32,
            ctx.w.saturating_sub(x),
            &shown,
            fg,
            bg,
        );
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
        let (bfg, bbg) = ctx.paint("border");
        if ctx.w < 2 {
            for y in 0..ctx.h {
                buf.put(0, y as i32, b.v, bfg.clone(), bbg.clone());
            }
            return;
        }
        for x in 1..ctx.w.saturating_sub(1) {
            buf.put(x as i32, 0, b.h, bfg.clone(), bbg.clone());
            buf.put(x as i32, ctx.h as i32 - 1, b.h, bfg.clone(), bbg.clone());
        }
        buf.put(0, 0, b.tl, bfg.clone(), bbg.clone());
        buf.put(ctx.w as i32 - 1, 0, b.tr, bfg.clone(), bbg.clone());
        buf.put(0, ctx.h as i32 - 1, b.bl, bfg.clone(), bbg.clone());
        buf.put(
            ctx.w as i32 - 1,
            ctx.h as i32 - 1,
            b.br,
            bfg.clone(),
            bbg.clone(),
        );
        for y in 1..ctx.h.saturating_sub(1) {
            buf.put(0, y as i32, b.v, bfg.clone(), bbg.clone());
            buf.put(ctx.w as i32 - 1, y as i32, b.v, bfg.clone(), bbg.clone());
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
            let (rfg, rbg) = ctx.paint("border");
            if bordered {
                buf.put(
                    0,
                    y as i32,
                    ctx.glyph("menu.rule_l"),
                    rfg.clone(),
                    rbg.clone(),
                );
                buf.put(
                    ctx.w as i32 - 1,
                    y as i32,
                    ctx.glyph("menu.rule_r"),
                    rfg.clone(),
                    rbg.clone(),
                );
            }
            buf.fill(x0 as i32, y as i32, iw, ctx.glyph("menu.rule"), rfg, rbg);
            continue;
        }
        let sel = selected >= 0 && row == selected as usize;
        let (fg, bg) = row_bg(ctx, sel);
        if sel {
            buf.fill(x0 as i32, y as i32, iw, " ", fg.clone(), bg.clone());
        }
        let label = record_text(rec, "label");
        let hotkey = record_text(rec, "hotkey");
        let hw = width_of(hotkey);
        let max_label = iw.saturating_sub(hw + 2);
        let shown = ellipsize(label, max_label);
        buf.text(
            x0 as i32 + 1,
            y as i32,
            iw.saturating_sub(1),
            &shown,
            fg.clone(),
            bg.clone(),
        );
        if hw > 0 && hw < iw {
            let (kfg, kbg) = if sel {
                row_bg(ctx, true)
            } else {
                ctx.paint("hotkey")
            };
            buf.text((x0 + iw - hw - 1) as i32, y as i32, hw, hotkey, kfg, kbg);
        }
    }
    if ih > 0 && items.len() > ih {
        let (fg, bg) = ctx.paint("dim");
        buf.put(
            (x0 + iw - 1) as i32,
            (y0 + ih - 1) as i32,
            ctx.glyph("list.more"),
            fg,
            bg,
        );
    }
}

pub(crate) fn render_menubar(ctx: &RenderCtx, buf: &mut CellBuf) {
    let items = ctx.list("items");
    let active = ctx.int("active");
    let mut x = 0usize;
    for (i, item) in items.iter().take(64).enumerate() {
        if i > 0 {
            let (sfg, sbg) = ctx.paint("dim");
            x += buf.text(
                x as i32,
                0,
                ctx.w.saturating_sub(x),
                ctx.glyph("menubar.sep"),
                sfg,
                sbg,
            );
        }
        let text = item.as_str().unwrap_or("");
        let (fg, bg) = if active >= 0 && i == active as usize {
            ctx.paint_on("selected_fg", "selected_bg")
        } else {
            ctx.paint("text")
        };
        let padded = if active >= 0 && i == active as usize {
            format!(" {text} ")
        } else {
            text.to_string()
        };
        x += buf.text(x as i32, 0, ctx.w.saturating_sub(x), &padded, fg, bg);
        if x >= ctx.w {
            break;
        }
    }
}

pub(crate) fn render_statusbar(ctx: &RenderCtx, buf: &mut CellBuf) {
    let segments = ctx.list("segments");
    let mode = ctx.flag("mode");
    let (bfg, bbg) = ctx.paint_on("text", "bar_bg");
    buf.fill(0, 0, ctx.w, " ", bfg, bbg);
    let mut x = 0usize;
    for (i, item) in segments.iter().take(64).enumerate() {
        if i > 0 {
            let (sfg, sbg) = ctx.paint("dim");
            let sep = format!(" {} ", ctx.text("separator"));
            x += buf.text(x as i32, 0, ctx.w.saturating_sub(x), &sep, sfg, sbg);
        }
        let Some(rec) = item.as_record() else {
            continue;
        };
        let text = record_text(rec, "text");
        let role = record_text(rec, "role");
        let is_mode = i == 0 && mode;
        let (fg, bg) = if is_mode {
            ctx.paint_on("mode_fg", "mode_bg")
        } else {
            ctx.paint_bar(role)
        };
        let shown = if is_mode {
            format!(" {text} ")
        } else {
            text.to_string()
        };
        x += buf.text(x as i32, 0, ctx.w.saturating_sub(x), &shown, fg, bg);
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
        let (fg, bg) = ctx.paint(role);
        x += buf.text(x as i32, 0, ctx.w.saturating_sub(x), &text, fg, bg);
    }
}

pub(crate) fn render_breadcrumb(ctx: &RenderCtx, buf: &mut CellBuf) {
    let segments = ctx.list("segments");
    let active = ctx.int("active");
    let sep = ctx.text("separator");
    let mut x = 0usize;
    for (i, item) in segments.iter().take(64).enumerate() {
        if i > 0 {
            let (sfg, sbg) = ctx.paint("dim");
            let gap = format!(" {sep} ");
            x += buf.text(x as i32, 0, ctx.w.saturating_sub(x), &gap, sfg, sbg);
        }
        let text = item.as_str().unwrap_or("");
        let (fg, bg) = if active >= 0 && i == active as usize {
            ctx.paint("title")
        } else {
            ctx.paint("text")
        };
        x += buf.text(x as i32, 0, ctx.w.saturating_sub(x), text, fg, bg);
        if x >= ctx.w {
            break;
        }
    }
}
