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

/// One drawn cell. `ch` empty/space means transparent (no art there).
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

    /// Painted cell, or `None` for a transparent/blank entry. Unknown theme
    /// names fall back to `foreground`, so a hand-edited style never renders
    /// an invisible widget.
    pub fn to_cell(&self) -> Option<Cell> {
        if model::is_transparent_ch(&self.ch) || model::width_of(&self.ch) == 0 {
            return None;
        }
        let fg = theme_name(&self.fg);
        let bg = self.bg.as_deref().map(theme_name);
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
        }
    }
}

impl FreeformDef {
    fn cell(&self, x: usize, y: usize) -> Option<&FreeformCell> {
        self.cells.get(y)?.get(x)?.as_ref()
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
    let w = w.clamp(1, crate::widgets::MAX_BAKE_DIM);
    let h = h.clamp(1, crate::widgets::MAX_BAKE_DIM);
    let cols = expand(def.size.w, &def.repeat_cols, w);
    let rows = expand(def.size.h, &def.repeat_rows, h);
    let mut grid: Vec<Vec<Option<Cell>>> = Vec::with_capacity(rows.len());
    for sy in &rows {
        let mut line = Vec::with_capacity(cols.len());
        for sx in &cols {
            line.push(def.cell(*sx, *sy).and_then(FreeformCell::to_cell));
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

/// Paint one slot's prop text into its mapped rect, keeping the ink of the
/// cells it covers. Interior spaces clear the covered art.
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
    let text = text.lines().next().unwrap_or("").trim_end();
    if text.is_empty() {
        return;
    }
    let Some((x0, x1)) = span(cols, slot.x, slot.w) else {
        return;
    };
    let Some((y0, _)) = span(rows, slot.y, slot.h) else {
        return;
    };
    let width = x1 - x0 + 1;
    let used = model::width_of(text);
    let pad = width.saturating_sub(used);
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
        let Some(line) = grid.get_mut(y0) else { return };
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
