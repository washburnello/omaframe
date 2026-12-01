//! Control kinds: input, button, checkbox, radio, toggle, dropdown, slider,
//! progress, sparkline, spinner, scrollbar, divider.

use crate::model::width_of;

use crate::widgets::cellbuf::{CellBuf, Piece};
use crate::widgets::RenderCtx;

/// A real field: dim brackets and fill, the value (or placeholder) between
/// them, the caret after the text.
fn render_fill_input(ctx: &RenderCtx, buf: &mut CellBuf) {
    let value = ctx.text("value");
    let placeholder = ctx.text("placeholder");
    let caret = if ctx.flag("cursor") && ctx.caret_on(ctx.flag("focused")) {
        ctx.glyph("input.cursor")
    } else {
        ""
    };
    if ctx.w < 4 {
        let text = if value.is_empty() { placeholder } else { value };
        let line = format!("{}{}{}", ctx.glyph("input.box_l"), text, ctx.glyph("input.box_r"));
        let pieces = vec![Piece::text(&line, "text")];
        buf.line(0, 0, ctx.w, &pieces, ctx);
        return;
    }
    let mut x = buf.glyph(0, 0, "input.box_l", ctx, "dim");
    x += buf.say(x as i32, 0, ctx.w.saturating_sub(x), " ", ctx, "dim");
    let interior = ctx.w - 4;
    let (text, role) = if value.is_empty() && !placeholder.is_empty() {
        (placeholder, "placeholder")
    } else {
        (value, if ctx.flag("focused") { "accent" } else { "text" })
    };
    let text = {
        let fitted = crate::widgets::cellbuf::fit_line(&format!("{text}{caret}"), interior);
        fitted.trim_end().to_string()
    };
    x += buf.say(x as i32, 0, ctx.w.saturating_sub(x), &text, ctx, role);
    let used = width_of(&text);
    if interior > used {
        let pad = interior - used;
        if value.is_empty() && placeholder.is_empty() {
            x += buf.glyph_run(x as i32, 0, pad, "input.fill", ctx, "dim");
        } else {
            x += buf.say(
                x as i32,
                0,
                ctx.w.saturating_sub(x),
                &" ".repeat(pad),
                ctx,
                "dim",
            );
        }
    }
    x += buf.say(x as i32, 0, ctx.w.saturating_sub(x), " ", ctx, "dim");
    buf.glyph(x as i32, 0, "input.box_r", ctx, "dim");
}

pub(crate) fn render_input(ctx: &RenderCtx, buf: &mut CellBuf) {
    let value = ctx.text("value");
    let placeholder = ctx.text("placeholder");
    let focused = ctx.flag("focused");
    // A focused field's caret blinks on the canvas; static renders show it.
    let cursor = ctx.flag("cursor") && ctx.caret_on(focused);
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
    let role = if focused { "accent" } else { "text" };
    let body = if value.is_empty() && !placeholder.is_empty() {
        placeholder.to_string()
    } else {
        format!("{value}{caret}")
    };
    let spaced_body = format!(" {body} ");
    let spaced_placeholder = format!(" {placeholder} ");
    let value_lead = format!(" {value}");
    let value_padded = format!(" {value} ");
    let pieces: Vec<Piece> = match style {
        "plain" => vec![Piece::text(&body, role)],
        "box" => vec![
            Piece::slot("input.box_v", role),
            Piece::text(&spaced_body, role),
            Piece::slot("input.box_v", role),
        ],
        _ => {
            if value.is_empty() && placeholder.is_empty() {
                vec![
                    Piece::slot("input.box_l", role),
                    Piece::repeat("input.fill", 8, role),
                    Piece::slot("input.box_r", role),
                ]
            } else if value.is_empty() {
                vec![
                    Piece::slot("input.box_l", role),
                    Piece::text(&spaced_placeholder, role),
                    Piece::slot("input.box_r", role),
                ]
            } else if cursor && !caret.is_empty() {
                vec![
                    Piece::slot("input.box_l", role),
                    Piece::text(&value_lead, role),
                    Piece::slot("input.cursor", role),
                    Piece::text(" ", role),
                    Piece::slot("input.box_r", role),
                ]
            } else {
                vec![
                    Piece::slot("input.box_l", role),
                    Piece::text(&value_padded, role),
                    Piece::slot("input.box_r", role),
                ]
            }
        }
    };
    buf.line(0, 0, ctx.w, &pieces, ctx);
}

pub(crate) fn render_button(ctx: &RenderCtx, buf: &mut CellBuf) {
    let label = ctx.text("label");
    let focused = ctx.flag("focused");
    let style = ctx.text("style");
    let spaced = format!(" {label} ");
    let pieces: Vec<Piece> = match style {
        "rounded" => vec![
            Piece::slot("button.rounded_l", "text"),
            Piece::text(&spaced, "text"),
            Piece::slot("button.rounded_r", "text"),
        ],
        "block" => vec![
            Piece::slot("button.block", "selected_fg").on("selected_bg"),
            Piece::text(&spaced, "selected_fg").on("selected_bg"),
            Piece::slot("button.block", "selected_fg").on("selected_bg"),
        ],
        "compact" => vec![
            Piece::slot("button.bracket_l", "text"),
            Piece::text(label, "text"),
            Piece::slot("button.bracket_r", "text"),
        ],
        _ => {
            if focused {
                vec![
                    Piece::slot("button.focus_l", "selected_fg").on("selected_bg"),
                    Piece::text(label, "selected_fg").on("selected_bg"),
                    Piece::slot("button.focus_r", "selected_fg").on("selected_bg"),
                ]
            } else {
                vec![
                    Piece::slot("button.bracket_l", "text"),
                    Piece::text(&spaced, "text"),
                    Piece::slot("button.bracket_r", "text"),
                ]
            }
        }
    };
    buf.line(0, 0, ctx.w, &pieces, ctx);
}

pub(crate) fn render_checkbox(ctx: &RenderCtx, buf: &mut CellBuf) {
    let label = ctx.text("label");
    let checked = ctx.flag("checked");
    let mark = if checked { "check.on" } else { "check.off" };
    let spaced = format!(" {label}");
    let pieces = vec![
        Piece::slot("check.box_l", "text"),
        Piece::slot(mark, "text"),
        Piece::slot("check.box_r", "text"),
        Piece::text(&spaced, "text"),
    ];
    buf.line(0, 0, ctx.w, &pieces, ctx);
    if checked {
        buf.glyph(1, 0, mark, ctx, "ok");
    }
}

pub(crate) fn render_radio(ctx: &RenderCtx, buf: &mut CellBuf) {
    let label = ctx.text("label");
    let selected = ctx.flag("selected");
    let ascii = ctx.text("style") == "ascii";
    let (on, off) = if ascii {
        ("radio.ascii_on", "radio.ascii_off")
    } else {
        ("radio.on", "radio.off")
    };
    let mark = if selected { on } else { off };
    let spaced = format!(" {label}");
    let pieces = vec![
        Piece::slot("radio.box_l", "text"),
        Piece::slot(mark, "text"),
        Piece::slot("radio.box_r", "text"),
        Piece::text(&spaced, "text"),
    ];
    buf.line(0, 0, ctx.w, &pieces, ctx);
    if selected {
        buf.glyph(1, 0, mark, ctx, "ok");
    }
}

pub(crate) fn render_toggle(ctx: &RenderCtx, buf: &mut CellBuf) {
    let label = ctx.text("label");
    let on = ctx.flag("on");
    let ascii = ctx.text("style") == "ascii";
    let spaced = format!(" {label}");
    let mut pieces = if ascii {
        let mark = if on { "toggle.ascii_on" } else { "toggle.ascii_off" };
        vec![
            Piece::slot("toggle.box_l", "text"),
            Piece::slot(mark, "text"),
            Piece::slot("toggle.box_r", "text"),
        ]
    } else {
        let (l, r) = if on {
            ("toggle.on_l", "toggle.on_r")
        } else {
            ("toggle.off_l", "toggle.off_r")
        };
        vec![
            Piece::slot("toggle.box_l", "text"),
            Piece::slot(l, "text"),
            Piece::slot(r, "text"),
            Piece::slot("toggle.box_r", "text"),
        ]
    };
    if !label.is_empty() {
        pieces.push(Piece::text(&spaced, "text"));
    }
    buf.line(0, 0, ctx.w, &pieces, ctx);
    if on && !ascii {
        buf.glyph(1, 0, "toggle.on_l", ctx, "ok");
    }
}

pub(crate) fn render_dropdown(ctx: &RenderCtx, buf: &mut CellBuf) {
    let value = ctx.text("value");
    let open = ctx.flag("open");
    let focused = ctx.flag("focused");
    let arrow = if open {
        "dropdown.open"
    } else {
        "dropdown.closed"
    };
    let (l, r, role) = if focused {
        ("dropdown.focus_l", "dropdown.focus_r", "accent")
    } else {
        ("dropdown.box_l", "dropdown.box_r", "text")
    };
    let spaced = format!(" {value} ");
    let pieces = if focused {
        vec![
            Piece::slot(l, role),
            Piece::text(value, role),
            Piece::text(" ", role),
            Piece::slot(arrow, role),
            Piece::slot(r, role),
        ]
    } else {
        vec![
            Piece::slot(l, role),
            Piece::text(&spaced, role),
            Piece::slot(arrow, role),
            Piece::text(" ", role),
            Piece::slot(r, role),
        ]
    };
    buf.line(0, 0, ctx.w, &pieces, ctx);
}

pub(crate) fn render_slider(ctx: &RenderCtx, buf: &mut CellBuf) {
    let value = ctx.int("value").clamp(0, 100);
    let ends = ctx.flag("ends");
    let thumb = match ctx.text("thumb") {
        "block" => "slider.thumb_block",
        "bar" => "slider.thumb_bar",
        _ => "slider.thumb_circle",
    };
    let ends_w = usize::from(ends) * 2;
    let interior = ctx.w.saturating_sub(ends_w);
    if interior == 0 {
        return;
    }
    let mut x = 0usize;
    if ends {
        x += buf.glyph(0, 0, "slider.end_l", ctx, "dim");
    }
    let pos = (((interior.saturating_sub(1)) as f64) * value as f64 / 100.0).round() as usize;
    for i in 0..interior {
        let (slot, role) = if i == pos {
            (thumb, "accent")
        } else if i < pos {
            ("slider.fill", "fill")
        } else {
            ("slider.track", "dim")
        };
        x += buf.glyph(x as i32, 0, slot, ctx, role);
    }
    if ends {
        buf.glyph(x as i32, 0, "slider.end_r", ctx, "dim");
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
    if style == "block" || style == "segmented" {
        let (fill_slot, empty_slot) = if style == "segmented" {
            ("progress.seg_fill", "progress.seg_empty")
        } else {
            ("progress.block_fill", "progress.block_empty")
        };
        let bar_w = w.saturating_sub(width_of(&suffix));
        let fill = ((value as f64 / 100.0) * bar_w as f64).round() as usize;
        for i in 0..bar_w {
            let (slot, role) = if i < fill {
                (fill_slot, "fill")
            } else {
                (empty_slot, "empty")
            };
            buf.glyph_run(i as i32, 0, 1, slot, ctx, role);
        }
        buf.say(bar_w as i32, 0, w.saturating_sub(bar_w), &suffix, ctx, "text");
        return;
    }
    if w == 1 {
        let (slot, role) = if value > 0 {
            ("progress.fill", "fill")
        } else {
            ("progress.empty", "empty")
        };
        buf.glyph_run(0, 0, 1, slot, ctx, role);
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
    x += buf.glyph(x as i32, 0, "progress.box_l", ctx, "dim");
    for i in 0..bar_w {
        let (slot, role) = if i < fill {
            ("progress.fill", "fill")
        } else {
            ("progress.empty", "empty")
        };
        x += buf.glyph(x as i32, 0, slot, ctx, role);
    }
    x += buf.glyph(x as i32, 0, "progress.box_r", ctx, "dim");
    buf.say(x as i32, 0, w.saturating_sub(x), &suffix, ctx, "text");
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
    let slot = if ctx.text("style") == "braille" {
        "spark.braille"
    } else {
        "spark.blocks"
    };
    let glyphs: Vec<char> = ctx.glyph(slot).chars().collect();
    if glyphs.is_empty() {
        return;
    }
    let n = glyphs.len();
    for (i, v) in values.iter().take(ctx.w).enumerate() {
        let Some(v) = v.as_int() else { continue };
        let level = if max == min {
            n / 2
        } else {
            (((v - min) as f64 / (max - min) as f64) * (n - 1) as f64).round() as usize
        }
        .min(n - 1);
        buf.glyph_token(i as i32, 0, &glyphs[level].to_string(), slot, ctx, "fill");
    }
}

pub(crate) fn render_spinner(ctx: &RenderCtx, buf: &mut CellBuf) {
    let preset = ctx.text("preset");
    let slot = match preset {
        "dots" => "spinner.dots",
        "line" => "spinner.line",
        "arc" => "spinner.arc",
        _ => "spinner.braille",
    };
    let frames: Vec<char> = ctx.glyph(slot).chars().collect();
    if frames.is_empty() {
        return;
    }
    let stored = ctx.int("frame").max(0) as usize % frames.len();
    // Live: the clock step; on a timeline: the playhead. Static: that frame.
    let step = ctx.anim_step(crate::widgets::spinner_interval_ms(preset)).unwrap_or(0);
    let frame = (stored + step as usize + ctx.timeline_frame() as usize) % frames.len();
    let mut x = buf.glyph_token(0, 0, &frames[frame].to_string(), slot, ctx, "accent");
    let label = ctx.text("label");
    if !label.is_empty() && x < ctx.w {
        x += buf.say(x as i32, 0, ctx.w.saturating_sub(x), " ", ctx, "text");
        buf.say(x as i32, 0, ctx.w.saturating_sub(x), label, ctx, "text");
    }
}

pub(crate) fn render_scrollbar(ctx: &RenderCtx, buf: &mut CellBuf) {
    let ascii = ctx.text("style") == "ascii";
    let horizontal = ctx.text("axis") == "horizontal";
    let pos = ctx.int("thumb_pos").clamp(0, 100) as usize;
    let len = ctx.int("thumb_len").clamp(1, 100) as usize;
    if horizontal {
        let (l, r, thumb, track) = if ascii {
            (
                "scroll.ascii_left",
                "scroll.ascii_right",
                "scroll.ascii_thumb",
                "scroll.ascii_track",
            )
        } else {
            ("scroll.left", "scroll.right", "scroll.thumb", "scroll.track")
        };
        if ctx.w == 1 {
            buf.glyph(0, 0, l, ctx, "thumb");
            return;
        }
        buf.glyph(0, 0, l, ctx, "track");
        buf.glyph(ctx.w as i32 - 1, 0, r, ctx, "track");
        let interior = ctx.w.saturating_sub(2);
        let thumb_n = ((interior * len + 50) / 100).max(1).min(interior);
        let start = if interior > thumb_n {
            ((interior - thumb_n) * pos + 50) / 100
        } else {
            0
        };
        for i in 0..interior {
            let (slot, role) = if i >= start && i < start + thumb_n {
                (thumb, "thumb")
            } else {
                (track, "track")
            };
            buf.glyph(1 + i as i32, 0, slot, ctx, role);
        }
        return;
    }
    let (up, down, thumb, track) = if ascii {
        (
            "scroll.ascii_up",
            "scroll.ascii_down",
            "scroll.ascii_thumb",
            "scroll.ascii_track",
        )
    } else {
        ("scroll.up", "scroll.down", "scroll.thumb", "scroll.track")
    };
    let x = (if ctx.w > 1 { ctx.w / 2 } else { 0 }) as i32;
    if ctx.h == 1 {
        buf.glyph(x, 0, up, ctx, "thumb");
        return;
    }
    buf.glyph(x, 0, up, ctx, "track");
    buf.glyph(x, ctx.h as i32 - 1, down, ctx, "track");
    let interior = ctx.h.saturating_sub(2);
    let thumb_n = ((interior * len + 50) / 100).max(1).min(interior);
    let start = if interior > thumb_n {
        ((interior - thumb_n) * pos + 50) / 100
    } else {
        0
    };
    for i in 0..interior {
        let (slot, role) = if i >= start && i < start + thumb_n {
            (thumb, "thumb")
        } else {
            (track, "track")
        };
        buf.glyph(x, 1 + i as i32, slot, ctx, role);
    }
}

pub(crate) fn render_divider(ctx: &RenderCtx, buf: &mut CellBuf) {
    let rule = match ctx.text("style") {
        "heavy" => "divider.heavy",
        "double" => "divider.double",
        "ascii" => "divider.ascii",
        _ => "divider.light",
    };
    let label = ctx.text("label");
    if ctx.text("orientation") == "vertical" {
        let x = (if ctx.w > 1 { ctx.w / 2 } else { 0 }) as i32;
        for y in 0..ctx.h {
            buf.glyph(x, y as i32, rule, ctx, "border");
        }
        return;
    }
    for y in 0..ctx.h {
        buf.glyph_run(0, y as i32, ctx.w, rule, ctx, "border");
    }
    if !label.is_empty() && ctx.h > 0 {
        let text = format!(" {label} ");
        let tw = width_of(&text);
        if tw + 2 <= ctx.w {
            let start = (ctx.w - tw) / 2;
            buf.say(start as i32, 0, tw, &text, ctx, "title");
        }
    }
}
