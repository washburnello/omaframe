//! Container kinds: window, dialog, tabs, group.

use crate::model::width_of;

use crate::widgets::cellbuf::{Border, CellBuf, Piece};
use crate::widgets::{record_bool, record_text, RenderCtx};

/// One title-row cell: glyph, role, and the skin slot it came from (absent
/// for the title text and the spacing that pads it).
struct TitleCell {
    ch: String,
    role: &'static str,
    slot: Option<String>,
}

fn text_cell(ch: &str, role: &'static str) -> TitleCell {
    TitleCell {
        ch: ch.to_string(),
        role,
        slot: None,
    }
}

fn slot_cell(ch: &str, slot: String, role: &'static str) -> TitleCell {
    TitleCell {
        ch: ch.to_string(),
        role,
        slot: Some(slot),
    }
}

fn push_rule(out: &mut Vec<TitleCell>, glyph: &str, n: usize, role: &'static str, slot: Option<&str>) {
    for _ in 0..n {
        out.push(match slot {
            Some(slot) => slot_cell(glyph, slot.to_string(), role),
            None => text_cell(glyph, role),
        });
    }
}

/// `╭─ Title ─────[X]─╮` with the same geometry the historic panel bake
/// used, so existing files keep their art.
fn title_row(ctx: &RenderCtx, b: &Border, with_close: bool) -> Vec<TitleCell> {
    let w = ctx.w;
    let label = ctx.text("label");
    let close = ctx.text("close");
    let pad = ctx.int("padding").clamp(0, 8) as usize + 1;
    let label_len = width_of(label);
    let h_slot = b.slot("h");
    let mut out = Vec::with_capacity(w);
    if w < 2 {
        out.push(slot_cell(b.tl, b.slot("tl"), "border"));
        return out;
    }
    if w < 6 {
        out.push(slot_cell(b.tl, b.slot("tl"), "border"));
        push_rule(&mut out, b.h, w - 2, "border", Some(&h_slot));
        out.push(slot_cell(b.tr, b.slot("tr"), "border"));
        return out;
    }
    let base = 2 + 2 * pad + label_len;
    let decoration = match close {
        "box" if with_close => 4,
        "glyph" if with_close => 2,
        _ => 0,
    };
    let closable = decoration > 0 && w > base + decoration;
    out.push(slot_cell(b.tl, b.slot("tl"), "border"));
    out.push(slot_cell(b.h, h_slot.clone(), "border"));
    push_rule(&mut out, " ", pad, "border", None);
    let budget = if closable {
        w - base - decoration
    } else {
        (w.saturating_sub(5 + 2 * pad)).min(label_len)
    };
    let mut taken = 0;
    for ch in label.chars() {
        let mut buf = [0u8; 4];
        let cw = crate::model::width_of(ch.encode_utf8(&mut buf));
        if taken + cw > budget {
            break;
        }
        out.push(text_cell(&ch.to_string(), "title"));
        taken += cw;
    }
    push_rule(&mut out, " ", pad, "border", None);
    if closable {
        let fill = w - out.len() - decoration;
        let post = usize::from(fill > 0 && decoration == 4);
        if decoration == 4 {
            push_rule(&mut out, b.h, fill - post, "border", Some(&h_slot));
            out.push(slot_cell(ctx.glyph("close.box_l"), "close.box_l".into(), "dim"));
            out.push(slot_cell(ctx.glyph("close.mark"), "close.mark".into(), "err"));
            out.push(slot_cell(ctx.glyph("close.box_r"), "close.box_r".into(), "dim"));
            push_rule(&mut out, b.h, post, "border", Some(&h_slot));
        } else {
            push_rule(&mut out, b.h, fill, "border", Some(&h_slot));
            out.push(slot_cell(ctx.glyph("close.glyph"), "close.glyph".into(), "close"));
        }
    } else {
        let fill = w.saturating_sub(out.len() + 1);
        push_rule(&mut out, b.h, fill, "border", Some(&h_slot));
    }
    out.push(slot_cell(b.tr, b.slot("tr"), "border"));
    out
}

fn draw_title(buf: &mut CellBuf, ctx: &RenderCtx, row: &[TitleCell]) {
    for (x, cell) in row.iter().enumerate() {
        match &cell.slot {
            Some(slot) => {
                buf.glyph(x as i32, 0, slot, ctx, cell.role);
            }
            None => {
                buf.say(x as i32, 0, 1, &cell.ch, ctx, cell.role);
            }
        }
    }
}

fn draw_sides(buf: &mut CellBuf, ctx: &RenderCtx, b: &Border) {
    let slot = b.slot("v");
    for y in 1..ctx.h.saturating_sub(1) {
        buf.glyph(0, y as i32, &slot, ctx, "border");
        buf.glyph(ctx.w as i32 - 1, y as i32, &slot, ctx, "border");
    }
}

fn draw_bottom(buf: &mut CellBuf, ctx: &RenderCtx, b: &Border, footer: &str) {
    let y = ctx.h as i32 - 1;
    buf.glyph(0, y, &b.slot("bl"), ctx, "border");
    buf.glyph(ctx.w as i32 - 1, y, &b.slot("br"), ctx, "border");
    let inner = ctx.w.saturating_sub(2);
    let text = if footer.is_empty() {
        String::new()
    } else {
        format!(" {footer} ")
    };
    let tw = width_of(&text);
    if tw > 0 && tw <= inner {
        let start = 1 + (inner - tw) / 2;
        buf.glyph_run(1, y, inner, &b.slot("h"), ctx, "border");
        buf.blank(start as i32, y, tw);
        buf.say(start as i32, y, inner, &text, ctx, "dim");
    } else {
        buf.glyph_run(1, y, inner, &b.slot("h"), ctx, "border");
    }
}

pub(crate) fn render_window(ctx: &RenderCtx, buf: &mut CellBuf) {
    let b = ctx.border(ctx.text("border"));
    if ctx.w == 1 {
        let slot = b.slot("v");
        for y in 0..ctx.h {
            buf.glyph(0, y as i32, &slot, ctx, "border");
        }
        return;
    }
    let close = ctx.text("close");
    let row = title_row(ctx, &b, close != "none");
    draw_title(buf, ctx, &row);
    draw_sides(buf, ctx, &b);
    if ctx.h > 1 {
        draw_bottom(buf, ctx, &b, ctx.text("footer"));
    }
}

pub(crate) fn render_dialog(ctx: &RenderCtx, buf: &mut CellBuf) {
    let b = ctx.border(ctx.text("border"));
    if ctx.w < 2 {
        let slot = b.slot("v");
        for y in 0..ctx.h {
            buf.glyph(0, y as i32, &slot, ctx, "border");
        }
        return;
    }
    // Title row without a close control.
    let mut row = title_row(ctx, &b, false);
    // title_row's no-close form still reserves the right corner; it is
    // already exact-width.
    row.truncate(ctx.w);
    draw_title(buf, ctx, &row);
    draw_sides(buf, ctx, &b);
    if ctx.h > 1 {
        draw_bottom(buf, ctx, &b, "");
    }
    let inner_x = 1i32;
    let inner_w = ctx.w.saturating_sub(2);
    let mut y = 1usize;
    // Message lines.
    for line in crate::widgets::cellbuf::wrap(ctx.text("message"), inner_w.saturating_sub(2)) {
        if y + 1 >= ctx.h {
            break;
        }
        buf.say(
            inner_x + 1,
            y as i32,
            inner_w.saturating_sub(1),
            &line,
            ctx,
            "text",
        );
        y += 1;
    }
    // Buttons on the last body row.
    if ctx.h < 4 || y + 1 >= ctx.h {
        return;
    }
    let buttons = ctx.list("buttons");
    if buttons.is_empty() {
        return;
    }
    let mut parts: Vec<(String, bool, &str, &str)> = Vec::new();
    for item in buttons.iter().take(16) {
        let Some(rec) = item.as_record() else {
            continue;
        };
        let label = record_text(rec, "label");
        let focused = record_bool(rec, "focused");
        let (l, r) = if focused {
            ("button.focus_l", "button.focus_r")
        } else {
            ("button.bracket_l", "button.bracket_r")
        };
        parts.push((label.to_string(), focused, l, r));
    }
    let gap = 2usize;
    let total: usize = parts
        .iter()
        .map(|(label, _, l, r)| {
            width_of(ctx.glyph(l)) + 1 + width_of(label) + 1 + width_of(ctx.glyph(r))
        })
        .sum::<usize>()
        + gap * parts.len().saturating_sub(1);
    let mut x = if total < inner_w {
        inner_x + ((inner_w - total) / 2) as i32
    } else {
        inner_x
    };
    let by = (ctx.h - 2) as i32;
    for (label, focused, l_slot, r_slot) in parts {
        if x >= (ctx.w - 1) as i32 {
            break;
        }
        let max = (ctx.w as i32 - 1 - x).max(0) as usize;
        let role = if focused { "selected_fg" } else { "text" };
        let bg = if focused { Some("selected_bg") } else { None };
        let mut pieces = vec![
            Piece::slot(l_slot, role),
            Piece::text(" ", role),
            Piece::text(&label, role),
            Piece::text(" ", role),
            Piece::slot(r_slot, role),
        ];
        if let Some(bg) = bg {
            pieces = pieces.into_iter().map(|p| p.on(bg)).collect();
        }
        // The fit clips exactly like the pre-provenance button line did.
        let natural = width_of(ctx.glyph(l_slot)) + 1 + width_of(&label) + 1 + width_of(ctx.glyph(r_slot));
        let used = buf.line(x, by, natural.min(max), &pieces, ctx);
        x += used as i32 + gap as i32;
    }
}

pub(crate) fn render_tabs(ctx: &RenderCtx, buf: &mut CellBuf) {
    let items = ctx.list("items");
    let active = ctx.int("active").max(0) as usize;
    let style = ctx.text("style");
    let position = ctx.text("position");
    let sep = match ctx.text("separator") {
        "space" => " ",
        "none" => "",
        _ => "|",
    };
    let top = position != "bottom" || ctx.h == 1;
    let y = if top { 0 } else { ctx.h.saturating_sub(1) };
    if style == "bracket" {
        let mut pieces = vec![Piece::slot("tabs.bracket_l", "text"), Piece::text(" ", "text")];
        for (i, item) in items.iter().take(32).enumerate() {
            if i > 0 {
                pieces.push(Piece::text(" ", "text"));
                pieces.push(Piece::text(sep, "text"));
                pieces.push(Piece::text(" ", "text"));
            }
            pieces.push(Piece::text(item.as_str().unwrap_or(""), "text"));
        }
        pieces.push(Piece::text(" ", "text"));
        pieces.push(Piece::slot("tabs.bracket_r", "text"));
        buf.line(0, y as i32, ctx.w, &pieces, ctx);
    } else {
        let mut x = 0usize;
        for (i, item) in items.iter().take(32).enumerate() {
            if i > 0 {
                x += buf.glyph(x as i32, y as i32, "tabs.plain_pipe", ctx, "dim");
            }
            let text = format!(" {} ", item.as_str().unwrap_or(""));
            let max = ctx.w.saturating_sub(x);
            if i == active {
                x += buf.say_on(x as i32, y as i32, max, &text, ctx, "selected_fg", "selected_bg");
            } else {
                x += buf.say(x as i32, y as i32, max, &text, ctx, "text");
            }
            if x >= ctx.w {
                break;
            }
        }
    }
    // A rule under top tabs / above bottom tabs when the rect is taller.
    if ctx.h > 1 {
        let by = if top { 1 } else { ctx.h.saturating_sub(2) };
        buf.glyph_run(0, by as i32, ctx.w, "border.light.h", ctx, "border");
    }
}

pub(crate) fn render_group(ctx: &RenderCtx, buf: &mut CellBuf) {
    let label = ctx.text("label");
    let collapsed = ctx.flag("collapsed");
    let marker = if collapsed {
        "group.closed"
    } else {
        "group.open"
    };
    match ctx.text("border") {
        "none" => {
            let used = buf.glyph(0, 0, marker, ctx, "dim");
            buf.say(
                used as i32 + 1,
                0,
                ctx.w.saturating_sub(used + 1),
                label,
                ctx,
                "title",
            );
        }
        "box" => {
            let b = ctx.border("rounded");
            if ctx.w < 2 {
                let slot = b.slot("v");
                for y in 0..ctx.h {
                    buf.glyph(0, y as i32, &slot, ctx, "border");
                }
                return;
            }
            let mut row = title_row(ctx, &b, false);
            row.truncate(ctx.w);
            draw_title(buf, ctx, &row);
            if ctx.h > 1 && !collapsed {
                draw_sides(buf, ctx, &b);
                draw_bottom(buf, ctx, &b, "");
            }
        }
        _ => {
            let used = buf.glyph(0, 0, marker, ctx, "dim");
            let mut x = used + 1;
            x += buf.say(x as i32, 0, ctx.w.saturating_sub(x), label, ctx, "title");
            if x < ctx.w {
                buf.say(x as i32, 0, 1, " ", ctx, "border");
                buf.glyph_run(
                    (x + 1) as i32,
                    0,
                    ctx.w.saturating_sub(x + 1),
                    "group.rule",
                    ctx,
                    "border",
                );
            }
        }
    }
}
