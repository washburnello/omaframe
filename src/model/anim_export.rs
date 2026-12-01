//! Timeline exports: an asciinema v2 cast and a self-playing shell script.
//!
//! Both write the same terminal payload per frame — cursor home, clear to
//! end, then the frame's ANSI rows with `\r\n` line ends — so a cast and a
//! script of one document play back identically. Timing comes from each
//! frame's `ms` (`0` means the file's `fps`), and the loop mode picks the
//! frame sequence: `once` and `loop` are one pass (players loop casts
//! themselves), `pingpong` is forward then back without repeating the ends.

use std::fmt::Write as _;

use crate::theme::Theme;

use super::{Document, LoopMode, Rect, export_ansi_in_rect, export_frame, sanitize_doc_name};

/// Display duration of `idx`: its own `ms`, else the nominal `1000/fps`.
pub fn frame_ms(doc: &Document, idx: usize) -> u32 {
    match doc.frames.frame(idx) {
        Some(f) if f.ms > 0 => f.ms,
        _ => (1000 / doc.frames.fps.max(1)).max(1),
    }
}

/// Smallest rect holding both, empty rects ignored.
fn union(a: Rect, b: Rect) -> Rect {
    if a.w == 0 || a.h == 0 {
        return b;
    }
    if b.w == 0 || b.h == 0 {
        return a;
    }
    let x0 = (a.x as i64).min(b.x as i64);
    let y0 = (a.y as i64).min(b.y as i64);
    let x1 = (a.x as i64 + a.w as i64).max(b.x as i64 + b.w as i64);
    let y1 = (a.y as i64 + a.h as i64).max(b.y as i64 + b.h as i64);
    Rect::new(
        x0.clamp(i32::MIN as i64, i32::MAX as i64) as i32,
        y0.clamp(i32::MIN as i64, i32::MAX as i64) as i32,
        (x1 - x0).clamp(1, u32::MAX as i64) as u32,
        (y1 - y0).clamp(1, u32::MAX as i64) as u32,
    )
}

/// Rect every animation export renders in: `selection` when given, else the
/// union of each frame's [`export_frame`], so the canvas never resizes
/// mid-playback.
pub fn union_rect(doc: &Document, selection: Option<Rect>) -> Rect {
    if let Some(rect) = selection {
        return rect;
    }
    let mut rect = Rect::default();
    for idx in 0..doc.frames.len() {
        let (x, y, w, h) = export_frame(doc, idx as u32);
        rect = union(rect, Rect::new(x, y, w, h));
    }
    rect
}

/// Frame indices one pass plays, in order.
pub fn frame_sequence(doc: &Document) -> Vec<usize> {
    let len = doc.frames.len();
    let mut seq: Vec<usize> = (0..len).collect();
    if doc.frames.loop_mode == LoopMode::PingPong && len > 2 {
        // Both turns are already in the forward pass: skip the ends on the
        // way back.
        seq.extend((1..len - 1).rev());
    }
    seq
}

/// One frame's escape payload: home, clear to end, ANSI rows.
pub fn frame_payload(doc: &Document, frame: u32, rect: Rect, theme: &Theme) -> String {
    let ansi = export_ansi_in_rect(doc, frame, &rect, theme);
    let body = ansi.strip_suffix('\n').unwrap_or(&ansi);
    let mut out = String::with_capacity(body.len() + 8);
    out.push_str("\x1b[H\x1b[J");
    for (i, line) in body.split('\n').enumerate() {
        if i > 0 {
            out.push_str("\r\n");
        }
        out.push_str(line);
    }
    out
}

/// asciicast v2: header line, then `[t, "o", data]` events at cumulative
/// times. The cursor hides in the first event and shows in a final event at
/// the total duration.
pub fn cast(doc: &Document, rect: Rect, theme: &Theme, timestamp: u64) -> String {
    let title =
        serde_json::to_string(&doc.name).unwrap_or_else(|_| "\"\"".to_string());
    let mut out = String::new();
    let _ = writeln!(
        out,
        "{{\"version\":2,\"width\":{},\"height\":{},\"timestamp\":{timestamp},\
         \"title\":{title},\"env\":{{\"TERM\":\"xterm-256color\"}}}}",
        rect.w.max(1),
        rect.h.max(1)
    );
    let mut at_ms = 0u64;
    for (i, idx) in frame_sequence(doc).into_iter().enumerate() {
        let mut data = String::new();
        if i == 0 {
            data.push_str("\x1b[?25l");
        }
        data.push_str(&frame_payload(doc, idx as u32, rect, theme));
        let _ = writeln!(
            out,
            "{}",
            serde_json::json!([at_ms as f64 / 1000.0, "o", data])
        );
        at_ms += frame_ms(doc, idx) as u64;
    }
    let _ = writeln!(
        out,
        "{}",
        serde_json::json!([at_ms as f64 / 1000.0, "o", "\x1b[?25h"])
    );
    out
}

/// One payload as a single-quoted `printf %b` argument. Backslashes double
/// and control bytes become escapes, so cell text can never inject shell
/// syntax; `\0033` (POSIX octal) is ESC.
fn shell_arg(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 8);
    for ch in s.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '\'' => out.push_str("'\\''"),
            '\x1b' => out.push_str("\\0033"),
            '\r' => out.push_str("\\r"),
            '\n' => out.push_str("\\n"),
            _ => out.push(ch),
        }
    }
    out
}

/// Seconds as a shell argument plus a whole-second fallback for `sleep`
/// implementations without fractions.
fn sleep_args(ms: u32) -> (String, u32) {
    (
        format!("{}.{:03}", ms / 1000, ms % 1000),
        ms.div_ceil(1000).max(1),
    )
}

/// A self-playing POSIX `sh` script: alternate screen, one function per
/// frame, the sequence chosen by loop mode, fractional `sleep` with a
/// whole-second fallback, and a trap that restores the screen and cursor.
pub fn ansi_play(doc: &Document, rect: Rect, theme: &Theme) -> String {
    let seq = frame_sequence(doc);
    let mut out = String::new();
    let _ = writeln!(out, "#!/bin/sh");
    let _ = writeln!(
        out,
        "# omaframe: {} — self-playing animation, {} frame(s), loop {}.",
        sanitize_doc_name(&doc.name),
        doc.frames.len(),
        doc.frames.loop_mode.as_str()
    );
    let _ = writeln!(out, "# Generated by omaframe-export. Runs on sh, bash and zsh.");
    let _ = writeln!(out, "_omaframe_restore() {{");
    let _ = writeln!(out, "    printf '\\033[0m\\033[?25h\\033[?1049l'");
    let _ = writeln!(out, "}}");
    let _ = writeln!(out, "_omaframe_sleep() {{");
    let _ = writeln!(out, "    sleep \"$1\" 2>/dev/null || sleep \"$2\"");
    let _ = writeln!(out, "}}");
    let _ = writeln!(out, "trap _omaframe_restore EXIT");
    let _ = writeln!(out, "trap '_omaframe_restore; exit 130' INT HUP TERM");
    let _ = writeln!(out, "printf '\\033[?1049h\\033[?25l\\033[H\\033[J'");
    for idx in &seq {
        let _ = writeln!(out, "f{idx}() {{");
        let _ = writeln!(
            out,
            "    printf '%b' '{}'",
            shell_arg(&frame_payload(doc, *idx as u32, rect, theme))
        );
        let _ = writeln!(out, "}}");
    }
    let body = |out: &mut String| {
        for (i, idx) in seq.iter().enumerate() {
            let _ = writeln!(out, "f{idx}");
            // A one-shot script needs no trailing beat after its last frame.
            if doc.frames.loop_mode != LoopMode::Once || i + 1 < seq.len() {
                let (secs, whole) = sleep_args(frame_ms(doc, *idx));
                let _ = writeln!(out, "_omaframe_sleep {secs} {whole}");
            }
        }
    };
    if doc.frames.loop_mode == LoopMode::Once {
        body(&mut out);
    } else {
        let _ = writeln!(out, "while :; do");
        body(&mut out);
        let _ = writeln!(out, "done");
    }
    out
}
