//! Container kinds: window, dialog, tabs, group.

use crate::model::width_of;

use crate::widgets::cellbuf::{fit_line, Border, CellBuf};
use crate::widgets::{record_bool, record_text, RenderCtx};

/// One title-row cell: glyph plus role.
struct TitleCell {
    ch: String,
    role: &'static str,
}

fn push_rule(out: &mut Vec<TitleCell>, glyph: &str, n: usize, role: &'static str) {
    for _ in 0..n {
        out.push(TitleCell {
            ch: glyph.to_string(),
            role,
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
    let mut out = Vec::with_capacity(w);
    if w < 2 {
        out.push(TitleCell {
            ch: b.tl.to_string(),
            role: "border",
        });
        return out;
    }
    if w < 6 {
        out.push(TitleCell {
            ch: b.tl.to_string(),
            role: "border",
        });
        push_rule(&mut out, b.h, w - 2, "border");
        out.push(TitleCell {
            ch: b.tr.to_string(),
            role: "border",
        });
        return out;
    }
    let base = 2 + 2 * pad + label_len;
    let decoration = match close {
        "box" if with_close => 4,
        "glyph" if with_close => 2,
        _ => 0,
    };
    let closable = decoration > 0 && w > base + decoration;
    out.push(TitleCell {
        ch: b.tl.to_string(),
        role: "border",
    });
    out.push(TitleCell {
        ch: b.h.to_string(),
        role: "border",
    });
    push_rule(&mut out, " ", pad, "border");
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
        out.push(TitleCell {
            ch: ch.to_string(),
            role: "title",
        });
        taken += cw;
    }
    push_rule(&mut out, " ", pad, "border");
    if closable {
        let fill = w - out.len() - decoration;
        let post = usize::from(fill > 0 && decoration == 4);
        if decoration == 4 {
            push_rule(&mut out, b.h, fill - post, "border");
            out.push(TitleCell {
                ch: ctx.glyph("close.box_l").to_string(),
                role: "dim",
            });
            out.push(TitleCell {
                ch: ctx.glyph("close.mark").to_string(),
                role: "err",
            });
            out.push(TitleCell {
                ch: ctx.glyph("close.box_r").to_string(),
                role: "dim",
            });
            push_rule(&mut out, b.h, post, "border");
        } else {
            push_rule(&mut out, b.h, fill, "border");
            out.push(TitleCell {
                ch: ctx.glyph("close.glyph").to_string(),
                role: "close",
            });
        }
    } else {
        let fill = w.saturating_sub(out.len() + 1);
        push_rule(&mut out, b.h, fill, "border");
    }
    out.push(TitleCell {
        ch: b.tr.to_string(),
        role: "border",
    });
    out
}

fn draw_title(buf: &mut CellBuf, ctx: &RenderCtx, row: &[TitleCell]) {
    for (x, cell) in row.iter().enumerate() {
        let (fg, bg) = ctx.paint(cell.role);
        buf.put(x as i32, 0, &cell.ch, fg, bg);
    }
}

fn draw_sides(buf: &mut CellBuf, ctx: &RenderCtx, b: &Border) {
    let (fg, bg) = ctx.paint("border");
    for y in 1..ctx.h.saturating_sub(1) {
        buf.put(0, y as i32, b.v, fg.clone(), bg.clone());
        buf.put(ctx.w as i32 - 1, y as i32, b.v, fg.clone(), bg.clone());
    }
}

fn draw_bottom(buf: &mut CellBuf, ctx: &RenderCtx, b: &Border, footer: &str) {
    let y = ctx.h as i32 - 1;
    let (fg, bg) = ctx.paint("border");
    buf.put(0, y, b.bl, fg.clone(), bg.clone());
    buf.put(ctx.w as i32 - 1, y, b.br, fg.clone(), bg.clone());
    let inner = ctx.w.saturating_sub(2);
    let text = if footer.is_empty() {
        String::new()
    } else {
        format!(" {footer} ")
    };
    let tw = width_of(&text);
    if tw > 0 && tw <= inner {
        let start = 1 + (inner - tw) / 2;
        buf.fill(1, y, inner, b.h, fg.clone(), bg.clone());
        buf.blank(start as i32, y, tw);
        let (tfg, tbg) = ctx.paint("dim");
        buf.text(start as i32, y, inner, &text, tfg, tbg);
    } else {
        buf.fill(1, y, inner, b.h, fg, bg);
    }
}

pub(crate) fn render_window(ctx: &RenderCtx, buf: &mut CellBuf) {
    let b = ctx.border(ctx.text("border"));
    if ctx.w == 1 {
        let (fg, bg) = ctx.paint("border");
        for y in 0..ctx.h {
            buf.put(0, y as i32, b.v, fg.clone(), bg.clone());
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
        let (fg, bg) = ctx.paint("border");
        for y in 0..ctx.h {
            buf.put(0, y as i32, b.v, fg.clone(), bg.clone());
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
    let (tfg, tbg) = ctx.paint("text");
    for line in crate::widgets::cellbuf::wrap(ctx.text("message"), inner_w.saturating_sub(2)) {
        if y + 1 >= ctx.h {
            break;
        }
        buf.text(
            inner_x + 1,
            y as i32,
            inner_w.saturating_sub(1),
            &line,
            tfg.clone(),
            tbg.clone(),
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
    let mut parts: Vec<(String, bool, String, String)> = Vec::new();
    for item in buttons.iter().take(16) {
        let Some(rec) = item.as_record() else {
            continue;
        };
        let label = record_text(rec, "label");
        let focused = record_bool(rec, "focused");
        let (l, r) = if focused {
            (ctx.glyph("button.focus_l"), ctx.glyph("button.focus_r"))
        } else {
            (ctx.glyph("button.bracket_l"), ctx.glyph("button.bracket_r"))
        };
        parts.push((
            format!("{l} {label} {r}"),
            focused,
            l.to_string(),
            r.to_string(),
        ));
    }
    let gap = 2usize;
    let total: usize = parts.iter().map(|(s, _, _, _)| width_of(s)).sum::<usize>()
        + gap * parts.len().saturating_sub(1);
    let mut x = if total < inner_w {
        inner_x + ((inner_w - total) / 2) as i32
    } else {
        inner_x
    };
    let by = (ctx.h - 2) as i32;
    for (text, focused, _, _) in parts {
        if x >= (ctx.w - 1) as i32 {
            break;
        }
        let max = (ctx.w as i32 - 1 - x).max(0) as usize;
        let shown = fit_line(&text, width_of(&text).min(max));
        let (fg, bg) = if focused {
            ctx.paint_on("selected_fg", "selected_bg")
        } else {
            ctx.paint("text")
        };
        let used = buf.text(x, by, max, &shown, fg, bg);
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
        let mut line = format!("{} ", ctx.glyph("tabs.bracket_l"));
        for (i, item) in items.iter().take(32).enumerate() {
            if i > 0 {
                line.push(' ');
                line.push_str(sep);
                line.push(' ');
            }
            line.push_str(item.as_str().unwrap_or(""));
        }
        line.push_str(&format!(" {}", ctx.glyph("tabs.bracket_r")));
        let line = fit_line(&line, ctx.w);
        let (fg, bg) = ctx.paint("text");
        buf.text(0, y as i32, ctx.w, &line, fg, bg);
    } else {
        let mut x = 0usize;
        let pipe = ctx.glyph("tabs.plain_pipe");
        for (i, item) in items.iter().take(32).enumerate() {
            if i > 0 {
                let (sfg, sbg) = ctx.paint("dim");
                x += buf.text(x as i32, y as i32, ctx.w.saturating_sub(x), pipe, sfg, sbg);
            }
            let text = format!(" {} ", item.as_str().unwrap_or(""));
            let (fg, bg) = if i == active {
                ctx.paint_on("selected_fg", "selected_bg")
            } else {
                ctx.paint("text")
            };
            x += buf.text(x as i32, y as i32, ctx.w.saturating_sub(x), &text, fg, bg);
            if x >= ctx.w {
                break;
            }
        }
    }
    // A rule under top tabs / above bottom tabs when the rect is taller.
    if ctx.h > 1 {
        let by = if top { 1 } else { ctx.h.saturating_sub(2) };
        let (fg, bg) = ctx.paint("border");
        buf.fill(0, by as i32, ctx.w, ctx.border("light").h, fg, bg);
    }
}

pub(crate) fn render_group(ctx: &RenderCtx, buf: &mut CellBuf) {
    let label = ctx.text("label");
    let collapsed = ctx.flag("collapsed");
    let marker = if collapsed {
        ctx.glyph("group.closed")
    } else {
        ctx.glyph("group.open")
    };
    match ctx.text("border") {
        "none" => {
            let (mfg, mbg) = ctx.paint("dim");
            let used = buf.text(0, 0, ctx.w, marker, mfg, mbg);
            let (fg, bg) = ctx.paint("title");
            buf.text(
                used as i32 + 1,
                0,
                ctx.w.saturating_sub(used + 1),
                label,
                fg,
                bg,
            );
        }
        "box" => {
            let b = ctx.border("rounded");
            let (bfg, bbg) = ctx.paint("border");
            if ctx.w < 2 {
                for y in 0..ctx.h {
                    buf.put(0, y as i32, b.v, bfg.clone(), bbg.clone());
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
            let (mfg, mbg) = ctx.paint("dim");
            let used = buf.text(0, 0, ctx.w, marker, mfg, mbg);
            let (lfg, lbg) = ctx.paint("title");
            let mut x = used + 1;
            x += buf.text(x as i32, 0, ctx.w.saturating_sub(x), label, lfg, lbg);
            if x < ctx.w {
                let (rfg, rbg) = ctx.paint("border");
                buf.put(x as i32, 0, " ", rfg.clone(), rbg.clone());
                buf.fill(
                    (x + 1) as i32,
                    0,
                    ctx.w.saturating_sub(x + 1),
                    ctx.glyph("group.rule"),
                    rfg,
                    rbg,
                );
            }
        }
    }
}
