//! Control kinds: input, button, checkbox, radio, toggle, dropdown, slider,
//! progress, sparkline, spinner, scrollbar, divider.

use crate::model::{width_of, PaintColor};

use crate::widgets::cellbuf::{fit_line, CellBuf};
use crate::widgets::RenderCtx;

fn line_text(buf: &mut CellBuf, ctx: &RenderCtx, line: &str, role: &str, bg_role: Option<&str>) {
    let line = fit_line(line, ctx.w);
    let (fg, bg) = match bg_role {
        Some(bg_role) => ctx.paint_on(role, bg_role),
        None => ctx.paint(role),
    };
    buf.text(0, 0, ctx.w, &line, fg, bg);
}

/// A real field: dim brackets and fill, the value (or placeholder) between
/// them, the caret after the text.
fn render_fill_input(ctx: &RenderCtx, buf: &mut CellBuf) {
    let value = ctx.text("value");
    let placeholder = ctx.text("placeholder");
    let focused = ctx.flag("focused");
    let caret = if ctx.flag("cursor") {
        ctx.glyph("input.cursor")
    } else {
        ""
    };
    if ctx.w < 4 {
        let text = if value.is_empty() { placeholder } else { value };
        let line = fit_line(
            &format!(
                "{}{text}{}",
                ctx.glyph("input.box_l"),
                ctx.glyph("input.box_r")
            ),
            ctx.w,
        );
        line_text(buf, ctx, &line, "text", None);
        return;
    }
    let (dfg, dbg) = ctx.paint("dim");
    let mut x = buf.text(0, 0, ctx.w, ctx.glyph("input.box_l"), dfg.clone(), dbg.clone());
    x += buf.text(x as i32, 0, ctx.w.saturating_sub(x), " ", dfg.clone(), dbg.clone());
    let interior = ctx.w - 4;
    let (text, role) = if value.is_empty() && !placeholder.is_empty() {
        (placeholder, "placeholder")
    } else {
        (value, if focused { "accent" } else { "text" })
    };
    let text = fit_line(&format!("{text}{caret}"), interior)
        .trim_end()
        .to_string();
    let (tfg, tbg) = ctx.paint(role);
    x += buf.text(x as i32, 0, ctx.w.saturating_sub(x), &text, tfg, tbg);
    let used = width_of(&text);
    if interior > used {
        let glyph = if value.is_empty() && placeholder.is_empty() {
            ctx.glyph("input.fill")
        } else {
            " "
        };
        let pad = glyph.repeat(interior - used);
        x += buf.text(x as i32, 0, ctx.w.saturating_sub(x), &pad, dfg.clone(), dbg.clone());
    }
    x += buf.text(x as i32, 0, ctx.w.saturating_sub(x), " ", dfg.clone(), dbg.clone());
    buf.text(
        x as i32,
        0,
        ctx.w.saturating_sub(x),
        ctx.glyph("input.box_r"),
        dfg,
        dbg,
    );
}

pub(crate) fn render_input(ctx: &RenderCtx, buf: &mut CellBuf) {
    let value = ctx.text("value");
    let placeholder = ctx.text("placeholder");
    let cursor = ctx.flag("cursor");
    let focused = ctx.flag("focused");
    let style = ctx.text("style");
    let caret = if cursor {
        ctx.glyph("input.cursor")
    } else {
        ""
    };
    if style == "fill" {
        render_fill_input(ctx, buf);
        return;
    }
    let line = match style {
        "plain" => {
            if value.is_empty() && !placeholder.is_empty() {
                placeholder.to_string()
            } else {
                format!("{value}{caret}")
            }
        }
        "box" => {
            let body = if value.is_empty() && !placeholder.is_empty() {
                placeholder.to_string()
            } else {
                format!("{value}{caret}")
            };
            format!(
                "{} {body} {}",
                ctx.glyph("input.box_v"),
                ctx.glyph("input.box_v")
            )
        }
        _ => {
            if value.is_empty() {
                if placeholder.is_empty() {
                    format!(
                        "{}{}{}",
                        ctx.glyph("input.box_l"),
                        ctx.glyph("input.fill").repeat(8),
                        ctx.glyph("input.box_r")
                    )
                } else {
                    format!(
                        "{} {placeholder} {}",
                        ctx.glyph("input.box_l"),
                        ctx.glyph("input.box_r")
                    )
                }
            } else {
                format!(
                    "{} {value}{caret} {}",
                    ctx.glyph("input.box_l"),
                    ctx.glyph("input.box_r")
                )
            }
        }
    };
    let role = if focused { "accent" } else { "text" };
    line_text(buf, ctx, &line, role, None);
}

pub(crate) fn render_button(ctx: &RenderCtx, buf: &mut CellBuf) {
    let label = ctx.text("label");
    let focused = ctx.flag("focused");
    let style = ctx.text("style");
    let (line, bg_role) = match style {
        "rounded" => (
            format!(
                "{} {label} {}",
                ctx.glyph("button.rounded_l"),
                ctx.glyph("button.rounded_r")
            ),
            None,
        ),
        "block" => (
            format!(
                "{} {label} {}",
                ctx.glyph("button.block"),
                ctx.glyph("button.block")
            ),
            Some("selected_bg"),
        ),
        "compact" => (
            format!(
                "{}{label}{}",
                ctx.glyph("button.bracket_l"),
                ctx.glyph("button.bracket_r")
            ),
            None,
        ),
        _ => {
            if focused {
                (
                    format!(
                        "{}{label}{}",
                        ctx.glyph("button.focus_l"),
                        ctx.glyph("button.focus_r")
                    ),
                    Some("selected_bg"),
                )
            } else {
                (
                    format!(
                        "{} {label} {}",
                        ctx.glyph("button.bracket_l"),
                        ctx.glyph("button.bracket_r")
                    ),
                    None,
                )
            }
        }
    };
    let role = if style == "block" || focused {
        "selected_fg"
    } else {
        "text"
    };
    line_text(buf, ctx, &line, role, bg_role);
}

pub(crate) fn render_checkbox(ctx: &RenderCtx, buf: &mut CellBuf) {
    let label = ctx.text("label");
    let checked = ctx.flag("checked");
    let mark = if checked {
        ctx.glyph("check.on")
    } else {
        ctx.glyph("check.off")
    };
    let line = format!(
        "{}{}{} {label}",
        ctx.glyph("check.box_l"),
        mark,
        ctx.glyph("check.box_r")
    );
    line_text(buf, ctx, &line, "text", None);
    if checked {
        let (fg, bg) = ctx.paint("ok");
        buf.put(1, 0, mark, fg, bg);
    }
}

pub(crate) fn render_radio(ctx: &RenderCtx, buf: &mut CellBuf) {
    let label = ctx.text("label");
    let selected = ctx.flag("selected");
    let ascii = ctx.text("style") == "ascii";
    let (mark, other) = if ascii {
        (ctx.glyph("radio.ascii_on"), ctx.glyph("radio.ascii_off"))
    } else {
        (ctx.glyph("radio.on"), ctx.glyph("radio.off"))
    };
    let mark = if selected { mark } else { other };
    let line = format!(
        "{}{}{} {label}",
        ctx.glyph("radio.box_l"),
        mark,
        ctx.glyph("radio.box_r")
    );
    line_text(buf, ctx, &line, "text", None);
    if selected {
        let (fg, bg) = ctx.paint("ok");
        buf.put(1, 0, mark, fg, bg);
    }
}

pub(crate) fn render_toggle(ctx: &RenderCtx, buf: &mut CellBuf) {
    let label = ctx.text("label");
    let on = ctx.flag("on");
    let ascii = ctx.text("style") == "ascii";
    let line = if ascii {
        if on {
            format!(
                "{}{}{}",
                ctx.glyph("toggle.box_l"),
                ctx.glyph("toggle.ascii_on"),
                ctx.glyph("toggle.box_r")
            )
        } else {
            format!(
                "{}{}{}",
                ctx.glyph("toggle.box_l"),
                ctx.glyph("toggle.ascii_off"),
                ctx.glyph("toggle.box_r")
            )
        }
    } else {
        let (l, r) = if on {
            (ctx.glyph("toggle.on_l"), ctx.glyph("toggle.on_r"))
        } else {
            (ctx.glyph("toggle.off_l"), ctx.glyph("toggle.off_r"))
        };
        format!(
            "{}{l}{r}{}",
            ctx.glyph("toggle.box_l"),
            ctx.glyph("toggle.box_r")
        )
    };
    let line = if label.is_empty() {
        line
    } else {
        format!("{line} {label}")
    };
    line_text(buf, ctx, &line, "text", None);
    if on && !ascii {
        let (fg, bg) = ctx.paint("ok");
        buf.put(1, 0, ctx.glyph("toggle.on_l"), fg, bg);
    }
}

pub(crate) fn render_dropdown(ctx: &RenderCtx, buf: &mut CellBuf) {
    let value = ctx.text("value");
    let open = ctx.flag("open");
    let focused = ctx.flag("focused");
    let arrow = if open {
        ctx.glyph("dropdown.open")
    } else {
        ctx.glyph("dropdown.closed")
    };
    let (l, r) = if focused {
        (ctx.glyph("dropdown.focus_l"), ctx.glyph("dropdown.focus_r"))
    } else {
        (ctx.glyph("dropdown.box_l"), ctx.glyph("dropdown.box_r"))
    };
    let line = if focused {
        format!("{l}{value} {arrow}{r}")
    } else {
        format!("{l} {value} {arrow} {r}")
    };
    let role = if focused { "accent" } else { "text" };
    line_text(buf, ctx, &line, role, None);
}

pub(crate) fn render_slider(ctx: &RenderCtx, buf: &mut CellBuf) {
    let value = ctx.int("value").clamp(0, 100);
    let ends = ctx.flag("ends");
    let thumb = match ctx.text("thumb") {
        "block" => ctx.glyph("slider.thumb_block"),
        "bar" => ctx.glyph("slider.thumb_bar"),
        _ => ctx.glyph("slider.thumb_circle"),
    };
    let ends_w = usize::from(ends) * 2;
    let interior = ctx.w.saturating_sub(ends_w);
    if interior == 0 {
        return;
    }
    let mut x = 0usize;
    if ends {
        let (fg, bg) = ctx.paint("dim");
        x += buf.text(0, 0, ctx.w, ctx.glyph("slider.end_l"), fg, bg);
    }
    let pos = (((interior.saturating_sub(1)) as f64) * value as f64 / 100.0).round() as usize;
    let (tfg, tbg) = ctx.paint("accent");
    let (ffg, fbg) = ctx.paint("fill");
    let (efg, ebg) = ctx.paint("dim");
    for i in 0..interior {
        let (glyph, fg, bg) = if i == pos {
            (thumb, tfg.clone(), tbg.clone())
        } else if i < pos {
            (ctx.glyph("slider.fill"), ffg.clone(), fbg.clone())
        } else {
            (ctx.glyph("slider.track"), efg.clone(), ebg.clone())
        };
        x += buf.text(x as i32, 0, ctx.w.saturating_sub(x), glyph, fg, bg);
    }
    if ends {
        let (fg, bg) = ctx.paint("dim");
        buf.text(
            x as i32,
            0,
            ctx.w.saturating_sub(x),
            ctx.glyph("slider.end_r"),
            fg,
            bg,
        );
    }
}

pub(crate) fn render_progress(ctx: &RenderCtx, buf: &mut CellBuf) {
    let w = ctx.w;
    if w == 0 {
        return;
    }
    let value = ctx.int("value").clamp(0, 100) as usize;
    let style = ctx.text("style");
    let text = ctx.text("text");
    let suffix = match ctx.text("label") {
        "none" => String::new(),
        "percent" => format!(" {value}%"),
        _ => {
            if text.is_empty() {
                format!(" {value}%")
            } else {
                format!(" {text}")
            }
        }
    };
    let (lfg, lbg) = ctx.paint("dim");
    let (ffg, fbg) = ctx.paint("fill");
    let (efg, ebg) = ctx.paint("empty");
    if style == "block" || style == "segmented" {
        let (fill_g, empty_g) = if style == "segmented" {
            (
                ctx.glyph("progress.seg_fill"),
                ctx.glyph("progress.seg_empty"),
            )
        } else {
            (
                ctx.glyph("progress.block_fill"),
                ctx.glyph("progress.block_empty"),
            )
        };
        let bar_w = w.saturating_sub(width_of(&suffix));
        let fill = ((value as f64 / 100.0) * bar_w as f64).round() as usize;
        for i in 0..bar_w {
            let (g, fg, bg) = if i < fill {
                (fill_g, ffg.clone(), fbg.clone())
            } else {
                (empty_g, efg.clone(), ebg.clone())
            };
            buf.text(i as i32, 0, 1, g, fg, bg);
        }
        let (tfg, tbg) = ctx.paint("text");
        buf.text(bar_w as i32, 0, w.saturating_sub(bar_w), &suffix, tfg, tbg);
        return;
    }
    if w == 1 {
        let (g, fg, bg) = if value > 0 {
            (ctx.glyph("progress.fill"), ffg, fbg)
        } else {
            (ctx.glyph("progress.empty"), efg, ebg)
        };
        buf.put(0, 0, g, fg, bg);
        return;
    }
    let suffix_w = width_of(&suffix);
    let mut bar_w = w.saturating_sub(2 + suffix_w);
    if bar_w < 1 {
        bar_w = w.saturating_sub(2);
    }
    let suffix = if bar_w >= 1 && width_of(&suffix) + 2 + bar_w <= w {
        suffix
    } else {
        String::new()
    };
    let fill = ((value as f64 / 100.0) * bar_w as f64).round() as usize;
    let mut x = 0usize;
    x += buf.text(x as i32, 0, w, ctx.glyph("progress.box_l"), lfg, lbg);
    for i in 0..bar_w {
        let (g, fg, bg) = if i < fill {
            (ctx.glyph("progress.fill"), ffg.clone(), fbg.clone())
        } else {
            (ctx.glyph("progress.empty"), efg.clone(), ebg.clone())
        };
        x += buf.text(x as i32, 0, w.saturating_sub(x), g, fg, bg);
    }
    let (rfg, rbg) = ctx.paint("dim");
    x += buf.text(
        x as i32,
        0,
        w.saturating_sub(x),
        ctx.glyph("progress.box_r"),
        rfg,
        rbg,
    );
    let (tfg, tbg) = ctx.paint("text");
    buf.text(x as i32, 0, w.saturating_sub(x), &suffix, tfg, tbg);
}

pub(crate) fn render_sparkline(ctx: &RenderCtx, buf: &mut CellBuf) {
    let values = ctx.list("values");
    if values.is_empty() || ctx.w == 0 {
        return;
    }
    let mut min = i64::MAX;
    let mut max = i64::MIN;
    for v in values.iter().take(crate::widgets::schema::MAX_LIST) {
        if let Some(n) = v.as_int() {
            min = min.min(n);
            max = max.max(n);
        }
    }
    if min > max {
        return;
    }
    let set = if ctx.text("style") == "braille" {
        ctx.glyph("spark.braille")
    } else {
        ctx.glyph("spark.blocks")
    };
    let glyphs: Vec<char> = set.chars().collect();
    if glyphs.is_empty() {
        return;
    }
    let n = glyphs.len();
    let (fg, bg) = ctx.paint("fill");
    for (i, v) in values.iter().take(ctx.w).enumerate() {
        let Some(v) = v.as_int() else { continue };
        let level = if max == min {
            n / 2
        } else {
            (((v - min) as f64 / (max - min) as f64) * (n - 1) as f64).round() as usize
        }
        .min(n - 1);
        buf.put(
            i as i32,
            0,
            &glyphs[level].to_string(),
            fg.clone(),
            bg.clone(),
        );
    }
}

pub(crate) fn render_spinner(ctx: &RenderCtx, buf: &mut CellBuf) {
    let slot = match ctx.text("preset") {
        "dots" => "spinner.dots",
        "line" => "spinner.line",
        "arc" => "spinner.arc",
        _ => "spinner.braille",
    };
    let frames: Vec<char> = ctx.glyph(slot).chars().collect();
    if frames.is_empty() {
        return;
    }
    let frame = ctx.int("frame").max(0) as usize % frames.len();
    let (fg, bg) = ctx.paint("accent");
    let mut x = buf.text(0, 0, ctx.w, &frames[frame].to_string(), fg, bg);
    let label = ctx.text("label");
    if !label.is_empty() && x < ctx.w {
        x += buf.text(
            x as i32,
            0,
            ctx.w.saturating_sub(x),
            " ",
            PaintColor::theme("foreground"),
            None,
        );
        let (lfg, lbg) = ctx.paint("text");
        buf.text(x as i32, 0, ctx.w.saturating_sub(x), label, lfg, lbg);
    }
}

pub(crate) fn render_scrollbar(ctx: &RenderCtx, buf: &mut CellBuf) {
    let ascii = ctx.text("style") == "ascii";
    let horizontal = ctx.text("axis") == "horizontal";
    let pos = ctx.int("thumb_pos").clamp(0, 100) as usize;
    let len = ctx.int("thumb_len").clamp(1, 100) as usize;
    let (tfg, tbg) = ctx.paint("thumb");
    let (rfg, rbg) = ctx.paint("track");
    if horizontal {
        let (l, r, thumb, track) = if ascii {
            (
                ctx.glyph("scroll.ascii_left"),
                ctx.glyph("scroll.ascii_right"),
                ctx.glyph("scroll.ascii_thumb"),
                ctx.glyph("scroll.ascii_track"),
            )
        } else {
            (
                ctx.glyph("scroll.left"),
                ctx.glyph("scroll.right"),
                ctx.glyph("scroll.thumb"),
                ctx.glyph("scroll.track"),
            )
        };
        if ctx.w == 1 {
            buf.put(0, 0, l, tfg, tbg);
            return;
        }
        buf.put(0, 0, l, rfg.clone(), rbg.clone());
        buf.put(ctx.w as i32 - 1, 0, r, rfg.clone(), rbg.clone());
        let interior = ctx.w.saturating_sub(2);
        let thumb_n = ((interior * len + 50) / 100).max(1).min(interior);
        let start = if interior > thumb_n {
            ((interior - thumb_n) * pos + 50) / 100
        } else {
            0
        };
        for i in 0..interior {
            let (g, fg, bg) = if i >= start && i < start + thumb_n {
                (thumb, tfg.clone(), tbg.clone())
            } else {
                (track, rfg.clone(), rbg.clone())
            };
            buf.put(1 + i as i32, 0, g, fg, bg);
        }
        return;
    }
    let (up, down, thumb, track) = if ascii {
        (
            ctx.glyph("scroll.ascii_up"),
            ctx.glyph("scroll.ascii_down"),
            ctx.glyph("scroll.ascii_thumb"),
            ctx.glyph("scroll.ascii_track"),
        )
    } else {
        (
            ctx.glyph("scroll.up"),
            ctx.glyph("scroll.down"),
            ctx.glyph("scroll.thumb"),
            ctx.glyph("scroll.track"),
        )
    };
    let x = (if ctx.w > 1 { ctx.w / 2 } else { 0 }) as i32;
    if ctx.h == 1 {
        buf.put(x, 0, up, tfg, tbg);
        return;
    }
    buf.put(x, 0, up, rfg.clone(), rbg.clone());
    buf.put(x, ctx.h as i32 - 1, down, rfg.clone(), rbg.clone());
    let interior = ctx.h.saturating_sub(2);
    let thumb_n = ((interior * len + 50) / 100).max(1).min(interior);
    let start = if interior > thumb_n {
        ((interior - thumb_n) * pos + 50) / 100
    } else {
        0
    };
    for i in 0..interior {
        let (g, fg, bg) = if i >= start && i < start + thumb_n {
            (thumb, tfg.clone(), tbg.clone())
        } else {
            (track, rfg.clone(), rbg.clone())
        };
        buf.put(x, 1 + i as i32, g, fg, bg);
    }
}

pub(crate) fn render_divider(ctx: &RenderCtx, buf: &mut CellBuf) {
    let rule = match ctx.text("style") {
        "heavy" => ctx.glyph("divider.heavy"),
        "double" => ctx.glyph("divider.double"),
        "ascii" => ctx.glyph("divider.ascii"),
        _ => ctx.glyph("divider.light"),
    };
    let label = ctx.text("label");
    let (rfg, rbg) = ctx.paint("border");
    if ctx.text("orientation") == "vertical" {
        let x = (if ctx.w > 1 { ctx.w / 2 } else { 0 }) as i32;
        for y in 0..ctx.h {
            buf.put(x, y as i32, rule, rfg.clone(), rbg.clone());
        }
        return;
    }
    for y in 0..ctx.h {
        buf.fill(0, y as i32, ctx.w, rule, rfg.clone(), rbg.clone());
    }
    if !label.is_empty() && ctx.h > 0 {
        let text = format!(" {label} ");
        let tw = width_of(&text);
        if tw + 2 <= ctx.w {
            let start = (ctx.w - tw) / 2;
            let (lfg, lbg) = ctx.paint("title");
            buf.text(start as i32, 0, tw, &text, lfg, lbg);
        }
    }
}
