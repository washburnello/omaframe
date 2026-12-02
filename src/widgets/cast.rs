//! asciinema v2 `.cast` import: replay the recording's output through a
//! virtual terminal, sample the screen at each event batch time, and turn the
//! frames into an animated [`FreeformDef`].
//!
//! The parser is tolerant of unknown event codes but loud about a broken
//! header or event line. The virtual terminal is `avt` (the asciinema
//! project's own emulator): it owns cursor, alternate screen, colours and
//! attributes, so the importer only has to read cells back.
//!
//! Colours become live theme names: the 16 ANSI slots map through
//! [`crate::theme::name_for_slot`]; 256-colour and truecolor cells are matched
//! to the nearest slot of the built-in palette. A space with no background is
//! transparent and cropped away; a space carrying one is kept as a coloured
//! blank, so a recording's filled panels survive.

use avt::{Color, Terminal};

use crate::theme;

use super::freeform::{FreeformCell, FreeformDef, FreeformFrame, FreeformLoop, FreeformSize};

/// Frames kept before sampling the recording evenly.
pub const MAX_FRAMES: usize = 120;
/// Largest terminal replayed, regardless of the header.
pub const MAX_COLS: usize = 200;
pub const MAX_ROWS: usize = 60;

/// One cell of the replayed screen, before theme mapping.
#[derive(Clone, Copy, PartialEq, Eq)]
struct RawCell {
    ch: char,
    fg: Option<Color>,
    bg: Option<Color>,
    bold: bool,
    italic: bool,
}

#[derive(Clone, PartialEq, Eq)]
struct Snapshot {
    rows: Vec<Vec<RawCell>>,
}

impl Snapshot {
    fn is_blank_cell(cell: &RawCell) -> bool {
        cell.ch == ' ' && cell.bg.is_none()
    }
}

/// Parse an asciicast v2 recording into a looping animated widget.
///
/// Errors are user-facing one-liners (bad JSON, not v2, no visible output).
pub fn import(text: &str) -> Result<FreeformDef, String> {
    let mut lines = text.lines().filter(|l| !l.trim().is_empty());
    let header_line = lines.next().ok_or_else(|| "cast is empty".to_string())?;
    let header: serde_json::Value =
        serde_json::from_str(header_line).map_err(|_| "not asciicast JSON".to_string())?;
    let version = header.get("version").and_then(|v| v.as_u64());
    if version != Some(2) {
        return Err(match version {
            Some(v) => format!("not asciicast v2 (header says version {v})"),
            None => "not asciicast v2 (no version)".to_string(),
        });
    }
    let width = header
        .get("width")
        .and_then(|v| v.as_u64())
        .unwrap_or(80) as usize;
    let height = header
        .get("height")
        .and_then(|v| v.as_u64())
        .unwrap_or(24) as usize;
    if width == 0 || height == 0 {
        return Err("cast header has a zero size".to_string());
    }
    let cols = width.clamp(1, MAX_COLS);
    let rows = height.clamp(1, MAX_ROWS);
    let mut term = Terminal::new(cols, rows).map_err(|e| e.to_string())?;

    let samples = replay(&mut term, lines.collect())?;
    if samples.is_empty() {
        return Err("cast has no visible output".to_string());
    }
    build(samples)
}

/// One sample per distinct event time, consecutive identical screens dropped.
fn replay(term: &mut Terminal, lines: Vec<&str>) -> Result<Vec<(f64, Snapshot)>, String> {
    let mut samples: Vec<(f64, Snapshot)> = Vec::new();
    let mut prev = snapshot(term);
    let mut batch_time: Option<f64> = None;
    let mut batch: Vec<(String, String)> = Vec::new();

    for (idx, line) in lines.into_iter().enumerate() {
        let event: serde_json::Value = serde_json::from_str(line)
            .map_err(|_| format!("cast event {} is not JSON", idx + 2))?;
        let Some(items) = event.as_array() else {
            return Err(format!("cast event {} is not an array", idx + 2));
        };
        let time = items
            .first()
            .and_then(|v| v.as_f64())
            .ok_or_else(|| format!("cast event {} has no time", idx + 2))?;
        let code = items
            .get(1)
            .and_then(|v| v.as_str())
            .ok_or_else(|| format!("cast event {} has no code", idx + 2))?;
        let data = items
            .get(2)
            .and_then(|v| v.as_str())
            .ok_or_else(|| format!("cast event {} has no data", idx + 2))?;

        if let Some(current) = batch_time {
            if time != current {
                apply(term, &batch);
                batch.clear();
                let now = snapshot(term);
                if now != prev {
                    samples.push((current, now.clone()));
                    prev = now;
                }
                batch_time = Some(time);
            }
        } else {
            batch_time = Some(time);
        }
        batch.push((code.to_string(), data.to_string()));
    }
    if let Some(current) = batch_time {
        apply(term, &batch);
        let now = snapshot(term);
        if now != prev {
            samples.push((current, now));
        }
    }
    Ok(samples)
}

/// Apply one batch in order: output feeds the terminal, a well-formed resize
/// event resizes it; input and other events are ignored.
fn apply(term: &mut Terminal, batch: &[(String, String)]) {
    for (code, data) in batch {
        match code.as_str() {
            "o" => term.feed(data.as_str()),
            "r" => {
                if let Some((c, r)) = parse_size(data) {
                    term.resize(c, r);
                }
            }
            _ => {}
        }
    }
}

fn parse_size(data: &str) -> Option<(usize, usize)> {
    let (c, r) = data.split_once('x')?;
    let c = c.trim().parse::<usize>().ok()?.clamp(1, MAX_COLS);
    let r = r.trim().parse::<usize>().ok()?.clamp(1, MAX_ROWS);
    Some((c, r))
}

fn snapshot(term: &Terminal) -> Snapshot {
    let screen = term.screen();
    let rows = screen
        .visible_rows()
        .map(|row| {
            row.cells()
                .iter()
                .filter(|cell| cell.width() > 0)
                .map(|cell| {
                    let pen = cell.pen();
                    RawCell {
                        ch: cell.char(),
                        fg: pen.foreground(),
                        bg: pen.background(),
                        bold: pen.is_bold(),
                        italic: pen.is_italic(),
                    }
                })
                .collect()
        })
        .collect();
    Snapshot { rows }
}

/// Cap, crop and convert the samples into the widget definition.
fn build(mut samples: Vec<(f64, Snapshot)>) -> Result<FreeformDef, String> {
    if samples.len() > MAX_FRAMES {
        let keep: Vec<usize> = (0..MAX_FRAMES)
            .map(|k| k * (samples.len() - 1) / (MAX_FRAMES - 1))
            .collect();
        samples = keep
            .into_iter()
            .filter_map(|i| samples.get(i).cloned())
            .collect();
    }

    let mut x0 = usize::MAX;
    let mut y0 = usize::MAX;
    let mut x1 = 0usize;
    let mut y1 = 0usize;
    for (_, shot) in &samples {
        for (y, row) in shot.rows.iter().enumerate() {
            for (x, cell) in row.iter().enumerate() {
                if Snapshot::is_blank_cell(cell) || cell.ch == '\0' {
                    continue;
                }
                x0 = x0.min(x);
                y0 = y0.min(y);
                x1 = x1.max(x);
                y1 = y1.max(y);
            }
        }
    }
    if x0 > x1 || y0 > y1 {
        return Err("cast has no visible output".to_string());
    }
    let w = x1 - x0 + 1;
    let h = y1 - y0 + 1;

    let mut frames = Vec::with_capacity(samples.len());
    for (i, (_, shot)) in samples.iter().enumerate() {
        let mut cells = vec![vec![None; w]; h];
        for (y, row) in shot.rows.iter().enumerate().skip(y0).take(h) {
            for (x, cell) in row.iter().enumerate().skip(x0).take(w) {
                if Snapshot::is_blank_cell(cell) || cell.ch == '\0' {
                    continue;
                }
                cells[y - y0][x - x0] = Some(to_freeform(cell));
            }
        }
        frames.push(FreeformFrame {
            cells,
            ms: sample_ms(&samples, i),
        });
    }
    let first = frames[0].cells.clone();
    let fps = average_fps(&frames);
    if frames.len() == 1 {
        frames.clear();
    }

    Ok(FreeformDef {
        category: "Custom".to_string(),
        size: FreeformSize {
            w: w as u32,
            h: h as u32,
        },
        cells: first,
        repeat_rows: Vec::new(),
        repeat_cols: Vec::new(),
        slots: Vec::new(),
        fps,
        loop_mode: FreeformLoop::Loop,
        frames,
    })
}

/// One sample's duration: time to the next sample, or the previous gap for
/// the last one. Always at least 1 ms.
fn sample_ms(samples: &[(f64, Snapshot)], idx: usize) -> u32 {
    let gap = |a: usize, b: usize| {
        let secs = samples[b].0 - samples[a].0;
        (secs * 1000.0).round().max(1.0) as u32
    };
    if idx + 1 < samples.len() {
        gap(idx, idx + 1)
    } else if idx > 0 {
        gap(idx - 1, idx)
    } else {
        100
    }
}

fn average_fps(frames: &[FreeformFrame]) -> u32 {
    let total: u64 = frames.iter().map(|f| f.ms.max(1) as u64).sum();
    let avg = (total / frames.len().max(1) as u64).max(1);
    (1000 / avg).clamp(1, 60) as u32
}

fn to_freeform(cell: &RawCell) -> FreeformCell {
    FreeformCell {
        ch: cell.ch.to_string(),
        fg: cell
            .fg
            .and_then(color_name)
            .unwrap_or_else(|| "foreground".to_string()),
        bg: cell.bg.and_then(color_name),
        bold: cell.bold,
        italic: cell.italic,
    }
}

/// ANSI slot 0–15 name; wider colour indexes and truecolor match the nearest
/// slot of the built-in palette (the style stores a theme name, not RGB).
fn color_name(color: Color) -> Option<String> {
    match color {
        Color::Indexed(i) if i < 16 => theme::name_for_slot(i).map(str::to_string),
        _ => {
            let (r, g, b) = color_rgb(color);
            let slot = nearest_slot(r, g, b);
            theme::name_for_slot(slot).map(str::to_string)
        }
    }
}

fn color_rgb(color: Color) -> (u8, u8, u8) {
    match color {
        Color::RGB(rgb) => (rgb.r, rgb.g, rgb.b),
        Color::Indexed(i) => indexed_rgb(i),
    }
}

/// xterm 256-colour palette entry.
fn indexed_rgb(i: u8) -> (u8, u8, u8) {
    const LEVELS: [u8; 6] = [0, 95, 135, 175, 215, 255];
    match i {
        0..=15 => {
            let (r, g, b) = base16_rgb(i);
            (r, g, b)
        }
        16..=231 => {
            let n = (i - 16) as usize;
            (
                LEVELS[n / 36],
                LEVELS[(n / 6) % 6],
                LEVELS[n % 6],
            )
        }
        _ => {
            let v = 8 + 10 * (i - 232);
            (v, v, v)
        }
    }
}

/// xterm's standard 16 colours (used only when a 256-colour entry names a
/// slot above the first 16).
fn base16_rgb(i: u8) -> (u8, u8, u8) {
    const BASE: [(u8, u8, u8); 16] = [
        (0, 0, 0),
        (205, 0, 0),
        (0, 205, 0),
        (205, 205, 0),
        (0, 0, 238),
        (205, 0, 205),
        (0, 205, 205),
        (229, 229, 229),
        (127, 127, 127),
        (255, 0, 0),
        (0, 255, 0),
        (255, 255, 0),
        (92, 92, 255),
        (255, 0, 255),
        (0, 255, 255),
        (255, 255, 255),
    ];
    BASE[i as usize % 16]
}

/// Nearest of the built-in theme's 16 ANSI slots.
fn nearest_slot(r: u8, g: u8, b: u8) -> u8 {
    let palette = theme::defaults();
    let mut best = 0u8;
    let mut best_dist = u32::MAX;
    for slot in 0..16u8 {
        let (pr, pg, pb) = match palette.ansi[slot as usize] {
            ratatui::style::Color::Rgb(r, g, b) => (r, g, b),
            _ => base16_rgb(slot),
        };
        let dist = (r as i32 - pr as i32).pow(2) as u32
            + (g as i32 - pg as i32).pow(2) as u32
            + (b as i32 - pb as i32).pow(2) as u32;
        if dist < best_dist {
            best_dist = dist;
            best = slot;
        }
    }
    best
}
