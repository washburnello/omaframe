//! Freeform user widgets: drawn art with repeat rows/columns and named text
//! slots, owned by a style (never a global registry).
//!
//! A [`FreeformDef`] stores the drawn cells at their drawn size, the axis
//! lines that may repeat, and the text slots. An instance's kind is
//! `custom:<name>` and resolves inside the instance's own `style_set`, so the
//! same name in two styles is two different widgets.
//!
//! Stretch rules: a non-repeat row/column keeps its size. When an axis has
//! repeat lines they are tiled in order to fill extra space; shrinking drops
//! the repeat lines first. An axis with no repeat lines is fixed at the drawn
//! size (the instance's handles lock that axis). The minimum size is the
//! drawn size with every repeat line removed.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use crate::model::{self, Cell, PaintColor, PropValue};

/// Prefix that marks a freeform instance kind.
pub const KIND_PREFIX: &str = "custom:";

/// `custom:<name>` for a freeform widget.
pub fn kind_for(name: &str) -> String {
    format!("{KIND_PREFIX}{name}")
}

/// The widget name inside a `custom:<name>` kind.
pub fn name_of(kind: &str) -> Option<&str> {
    kind.strip_prefix(KIND_PREFIX).filter(|n| !n.is_empty())
}

pub fn is_custom(kind: &str) -> bool {
    name_of(kind).is_some()
}

/// One drawn cell. `ch` empty/space means transparent (no art there) unless
/// `bg` is set: a space with a background paints a coloured blank.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct FreeformCell {
    #[serde(default)]
    pub ch: String,
    #[serde(default = "default_fg", skip_serializing_if = "is_default_fg")]
    pub fg: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bg: Option<String>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub bold: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub italic: bool,
}

fn default_fg() -> String {
    "foreground".to_string()
}

fn is_default_fg(s: &String) -> bool {
    s == "foreground"
}

fn is_false(b: &bool) -> bool {
    !b
}

impl FreeformCell {
    pub fn from_cell(cell: &Cell) -> Self {
        Self {
            ch: cell.ch.clone(),
            fg: cell.fg.name().to_string(),
            bg: cell.bg.as_ref().map(|b| b.name().to_string()),
            bold: cell.bold,
            italic: cell.italic,
        }
    }

    /// Painted cell, or `None` for a transparent/blank entry. A space with a
    /// background is a coloured blank (cast recordings ship fills this way).
    /// Unknown theme names fall back to `foreground`, so a hand-edited style
    /// never renders an invisible widget.
    pub fn to_cell(&self) -> Option<Cell> {
        let fg = theme_name(&self.fg);
        let bg = self.bg.as_deref().map(theme_name);
        if self.ch == " " {
            return bg.map(|bg| Cell::styled(" ", fg, Some(bg), self.bold, self.italic));
        }
        if model::is_transparent_ch(&self.ch) || model::width_of(&self.ch) == 0 {
            return None;
        }
        Some(Cell::styled(self.ch.clone(), fg, bg, self.bold, self.italic))
    }
}

fn theme_name(name: &str) -> PaintColor {
    if model::is_theme_name(name) {
        PaintColor::theme(name)
    } else {
        PaintColor::theme("foreground")
    }
}

/// Slot text alignment inside its mapped rect.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SlotAlign {
    #[default]
    Left,
    Center,
    Right,
}

impl SlotAlign {
    pub fn next(self, dir: i32) -> Self {
        let order = [Self::Left, Self::Center, Self::Right];
        let i = order.iter().position(|a| *a == self).unwrap_or(0) as i32;
        order[(i + dir).rem_euclid(3) as usize]
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Left => "left",
            Self::Center => "center",
            Self::Right => "right",
        }
    }
}

/// A named text slot in drawn coordinates.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FreeformSlot {
    pub name: String,
    pub x: u32,
    pub y: u32,
    pub w: u32,
    pub h: u32,
    #[serde(default)]
    pub align: SlotAlign,
}

/// Drawn size in cells.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FreeformSize {
    pub w: u32,
    pub h: u32,
}

/// What an animated widget does when it reaches its last frame.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum FreeformLoop {
    Once,
    #[default]
    Loop,
    PingPong,
}

impl FreeformLoop {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Once => "once",
            Self::Loop => "loop",
            Self::PingPong => "pingpong",
        }
    }

    pub fn next(self) -> Self {
        match self {
            Self::Once => Self::Loop,
            Self::Loop => Self::PingPong,
            Self::PingPong => Self::Once,
        }
    }

    pub fn from_loop_mode(mode: crate::model::LoopMode) -> Self {
        match mode {
            crate::model::LoopMode::Once => Self::Once,
            crate::model::LoopMode::Loop => Self::Loop,
            crate::model::LoopMode::PingPong => Self::PingPong,
        }
    }

    pub fn to_loop_mode(self) -> crate::model::LoopMode {
        match self {
            Self::Once => crate::model::LoopMode::Once,
            Self::Loop => crate::model::LoopMode::Loop,
            Self::PingPong => crate::model::LoopMode::PingPong,
        }
    }
}

/// One animation frame after frame 0. Frame 0 stays in [`FreeformDef::cells`];
/// the list is kept whole so `frames[0]` mirrors it and `frames[1..]` follow.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct FreeformFrame {
    /// Rows of cells, same shape as [`FreeformDef::cells`].
    #[serde(default)]
    pub cells: Vec<Vec<Option<FreeformCell>>>,
    /// Display time in ms; `0` means `1000 / fps`.
    #[serde(default, skip_serializing_if = "is_zero_u32")]
    pub ms: u32,
}

fn is_zero_u32(v: &u32) -> bool {
    *v == 0
}

fn default_fps() -> u32 {
    12
}

fn is_default_fps(v: &u32) -> bool {
    *v == default_fps()
}

fn is_loop(v: &FreeformLoop) -> bool {
    *v == FreeformLoop::default()
}

/// One freeform widget definition (a style's `widgets` entry).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FreeformDef {
    #[serde(default = "default_category")]
    pub category: String,
    pub size: FreeformSize,
    /// Rows of cells, top to bottom; `null` is a blank cell.
    #[serde(default)]
    pub cells: Vec<Vec<Option<FreeformCell>>>,
    #[serde(default)]
    pub repeat_rows: Vec<usize>,
    #[serde(default)]
    pub repeat_cols: Vec<usize>,
    #[serde(default)]
    pub slots: Vec<FreeformSlot>,
    /// Nominal rate for frames without their own `ms`.
    #[serde(default = "default_fps", skip_serializing_if = "is_default_fps")]
    pub fps: u32,
    /// What happens after the last frame.
    #[serde(default, rename = "loop", skip_serializing_if = "is_loop")]
    pub loop_mode: FreeformLoop,
    /// Frame 0 (a mirror of `cells`) then every later frame.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub frames: Vec<FreeformFrame>,
}

fn default_category() -> String {
    "Custom".to_string()
}

impl Default for FreeformDef {
    fn default() -> Self {
        Self {
            category: default_category(),
            size: FreeformSize { w: 1, h: 1 },
            cells: Vec::new(),
            repeat_rows: Vec::new(),
            repeat_cols: Vec::new(),
            slots: Vec::new(),
            fps: default_fps(),
            loop_mode: FreeformLoop::default(),
            frames: Vec::new(),
        }
    }
}

impl FreeformDef {
    fn cell(&self, x: usize, y: usize) -> Option<&FreeformCell> {
        self.cells.get(y)?.get(x)?.as_ref()
    }

    /// Number of drawn frames (at least one).
    pub fn frame_count(&self) -> usize {
        if self.frames.is_empty() {
            1
        } else {
            self.frames.len()
        }
    }

    pub fn is_animated(&self) -> bool {
        self.frame_count() > 1
    }

    /// Cells of frame `idx`; frame 0 always reads `cells`.
    pub fn frame_cells(&self, idx: usize) -> &[Vec<Option<FreeformCell>>] {
        if idx == 0 {
            &self.cells
        } else {
            self.frames
                .get(idx)
                .map(|f| f.cells.as_slice())
                .unwrap_or(&self.cells)
        }
    }

    /// Frame `idx`'s duration in ms (`1000 / fps` when it stores none).
    pub fn frame_ms(&self, idx: usize) -> u32 {
        let own = self.frames.get(idx).map_or(0, |f| f.ms);
        if own > 0 {
            own
        } else {
            (1000 / self.fps.max(1)).max(1)
        }
    }

    pub fn total_ms(&self) -> u64 {
        (0..self.frame_count())
            .map(|i| self.frame_ms(i) as u64)
            .sum()
    }

    /// Shortest frame duration: the live canvas advances at this cadence.
    pub fn min_frame_ms(&self) -> u64 {
        (0..self.frame_count())
            .map(|i| self.frame_ms(i) as u64)
            .min()
            .unwrap_or(1)
            .max(1)
    }

    /// Frame shown at `elapsed_ms` of this widget's own timeline, honouring
    /// the loop mode. `once` holds the last frame; `pingpong` plays forward
    /// then back without repeating the ends.
    pub fn frame_at(&self, elapsed_ms: u64) -> usize {
        let count = self.frame_count();
        if count <= 1 {
            return 0;
        }
        // The play order one cycle covers; pingpong turns without repeating
        // either end.
        let seq: Vec<usize> = match self.loop_mode {
            FreeformLoop::PingPong => (0..count)
                .chain((1..count.saturating_sub(1)).rev())
                .collect(),
            _ => (0..count).collect(),
        };
        let cycle: u64 = seq.iter().map(|i| self.frame_ms(*i) as u64).sum();
        let cycle = cycle.max(1);
        let mut t = match self.loop_mode {
            FreeformLoop::Once => elapsed_ms.min(cycle.saturating_sub(1)),
            _ => elapsed_ms % cycle,
        };
        for idx in seq {
            let dur = self.frame_ms(idx) as u64;
            if t < dur {
                return idx;
            }
            t -= dur;
        }
        count - 1
    }

    /// True when the axis can stretch (its repeat list is non-empty).
    pub fn stretches_x(&self) -> bool {
        self.repeat_cols
            .iter()
            .any(|c| (*c as u32) < self.size.w)
    }

    pub fn stretches_y(&self) -> bool {
        self.repeat_rows
            .iter()
            .any(|r| (*r as u32) < self.size.h)
    }

    /// Smallest renderable size: the drawn size with repeat lines removed.
    pub fn min_size(&self) -> (u32, u32) {
        (
            base_axis(self.size.w, &self.repeat_cols).max(1),
            base_axis(self.size.h, &self.repeat_rows).max(1),
        )
    }

    pub fn default_size(&self) -> (u32, u32) {
        (self.size.w.max(1), self.size.h.max(1))
    }

    /// Text drawn inside a slot's rect, used as the instance's default prop.
    pub fn slot_default(&self, slot: &FreeformSlot) -> String {
        let mut out = String::new();
        let x0 = slot.x as usize;
        let x1 = (slot.x + slot.w).min(self.size.w) as usize;
        for y in slot.y as usize..(slot.y + slot.h).min(self.size.h) as usize {
            let mut row = String::new();
            for x in x0..x1 {
                match self.cell(x, y) {
                    Some(c) if !c.ch.is_empty() => row.push_str(&c.ch),
                    _ => row.push(' '),
                }
            }
            let text = row.trim().to_string();
            if !text.is_empty() {
                out = text;
                break;
            }
        }
        out
    }

    /// Default props for a fresh instance: one Text field per slot.
    pub fn default_props(&self) -> BTreeMap<String, PropValue> {
        let mut props = BTreeMap::new();
        for slot in &self.slots {
            props.insert(
                slot.name.clone(),
                PropValue::Text(self.slot_default(slot)),
            );
        }
        props
    }
}

/// Non-repeat positions, clamped to the drawn size.
fn base_axis(size: u32, repeats: &[usize]) -> u32 {
    let repeat: BTreeSet<usize> = repeats
        .iter()
        .copied()
        .filter(|r| (*r as u32) < size)
        .collect();
    (0..size as usize)
        .filter(|i| !repeat.contains(i))
        .count() as u32
}

/// Target index -> source index for one axis. Repeat lines are expanded in
/// place (so content after them shifts), and shrinking drops repeat lines
/// first before the base lines are truncated.
fn expand(size: u32, repeats: &[usize], target: u32) -> Vec<usize> {
    let repeat: BTreeSet<usize> = repeats
        .iter()
        .copied()
        .filter(|r| (*r as u32) < size)
        .collect();
    if repeat.is_empty() {
        return (0..size as usize).collect();
    }
    let base: Vec<usize> = (0..size as usize).filter(|i| !repeat.contains(i)).collect();
    let len = target as usize;
    if len <= base.len() {
        return base.into_iter().take(len).collect();
    }
    let lines: Vec<usize> = repeat.iter().copied().collect();
    let copies = len - base.len();
    let each = copies / lines.len();
    let extra = copies % lines.len();
    let mut counts = BTreeMap::new();
    for (i, line) in lines.iter().enumerate() {
        counts.insert(*line, each + usize::from(i < extra));
    }
    let mut out = Vec::with_capacity(size as usize + copies);
    for i in 0..size as usize {
        if let Some(n) = counts.get(&i) {
            for _ in 0..*n {
                out.push(i);
            }
        } else {
            out.push(i);
        }
    }
    out
}

/// Rendered cells for a freeform instance at `w × h`, relative to its rect.
pub fn render(
    def: &FreeformDef,
    props: &BTreeMap<String, PropValue>,
    w: u32,
    h: u32,
) -> Vec<((i32, i32), Cell)> {
    render_at(def, props, w, h, 0)
}

/// [`render`] of one frame. Stretching and slots apply identically.
pub fn render_at(
    def: &FreeformDef,
    props: &BTreeMap<String, PropValue>,
    w: u32,
    h: u32,
    frame: usize,
) -> Vec<((i32, i32), Cell)> {
    let w = w.clamp(1, crate::widgets::MAX_BAKE_DIM);
    let h = h.clamp(1, crate::widgets::MAX_BAKE_DIM);
    let cols = expand(def.size.w, &def.repeat_cols, w);
    let rows = expand(def.size.h, &def.repeat_rows, h);
    let cells = def.frame_cells(frame);
    let mut grid: Vec<Vec<Option<Cell>>> = Vec::with_capacity(rows.len());
    for sy in &rows {
        let mut line = Vec::with_capacity(cols.len());
        for sx in &cols {
            line.push(
                cells
                    .get(*sy)
                    .and_then(|row| row.get(*sx))
                    .and_then(|c| c.as_ref())
                    .and_then(FreeformCell::to_cell),
            );
        }
        grid.push(line);
    }
    for slot in &def.slots {
        draw_slot(slot, props, &cols, &rows, &mut grid);
    }
    let mut out = Vec::new();
    for (y, line) in grid.into_iter().enumerate() {
        for (x, cell) in line.into_iter().enumerate() {
            if let Some(cell) = cell {
                out.push(((x as i32, y as i32), cell));
            }
        }
    }
    out
}

/// Positions whose source index falls inside `start..start+len`.
fn span(indices: &[usize], start: u32, len: u32) -> Option<(usize, usize)> {
    let end = start.saturating_add(len.max(1));
    let mut first = None;
    let mut last = 0usize;
    for (i, src) in indices.iter().enumerate() {
        if (*src as u32) >= start && (*src as u32) < end {
            first.get_or_insert(i);
            last = i;
        }
    }
    first.map(|f| (f, last))
}

/// One slot's prop text as the lines it draws: a real newline or the literal
/// `\n` escape starts a new line, and every logical line word-wraps to `w`
/// display cells (long words hard-break). Blank lines survive as empty rows.
fn slot_lines(text: &str, w: usize) -> Vec<String> {
    let mut out = Vec::new();
    let mut logical = String::new();
    let mut chars = text.chars().peekable();
    while let Some(ch) = chars.next() {
        match ch {
            '\n' => {
                wrap_into(&mut out, &logical, w);
                logical.clear();
            }
            '\\' if chars.peek() == Some(&'n') => {
                chars.next();
                wrap_into(&mut out, &logical, w);
                logical.clear();
            }
            _ => logical.push(ch),
        }
    }
    wrap_into(&mut out, &logical, w);
    out
}

fn wrap_into(out: &mut Vec<String>, logical: &str, w: usize) {
    let mut lines = super::cellbuf::wrap(logical, w);
    if lines.is_empty() {
        lines.push(String::new());
    }
    out.extend(lines);
}

/// Paint one slot's prop text across its mapped rows, keeping the ink of the
/// cells it covers. Spaces in the text clear the covered art; lines that do
/// not fit the rect are clipped.
fn draw_slot(
    slot: &FreeformSlot,
    props: &BTreeMap<String, PropValue>,
    cols: &[usize],
    rows: &[usize],
    grid: &mut [Vec<Option<Cell>>],
) {
    let text = props
        .get(&slot.name)
        .and_then(PropValue::as_str)
        .unwrap_or("");
    let Some((x0, x1)) = span(cols, slot.x, slot.w) else {
        return;
    };
    let Some((y0, y1)) = span(rows, slot.y, slot.h) else {
        return;
    };
    let width = x1 - x0 + 1;
    for (row, text) in slot_lines(text, width).iter().take(y1 - y0 + 1).enumerate() {
        let pad = width.saturating_sub(model::width_of(text));
        let offset = match slot.align {
            SlotAlign::Left => 0,
            SlotAlign::Center => pad / 2,
            SlotAlign::Right => pad,
        };
        let mut cursor = x0 + offset;
        for ch in text.chars() {
            let cw = model::width_of(&ch.to_string()).max(1);
            if cursor + cw > x1 + 1 || cursor >= cols.len() {
                break;
            }
            let Some(line) = grid.get_mut(y0 + row) else { return };
            let Some(cell) = line.get_mut(cursor) else { break };
            if ch == ' ' {
                *cell = None;
            } else {
                let ch = ch.to_string();
                match cell {
                    Some(existing) => existing.ch = ch,
                    None => {
                        *cell = Some(Cell::new(
                            ch,
                            PaintColor::theme("foreground"),
                            None,
                        ))
                    }
                }
            }
            cursor += cw;
        }
    }
}
