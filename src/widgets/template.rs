//! Style templates: one canvas sample per widget kind, and the extraction
//! that turns an edited template back into a style.
//!
//! A template lays every kind out at its default size, grouped by category
//! and labelled with its name, then flattens the render to plain paint on
//! one layer. Every sample keeps an in-memory provenance map
//! (`cell -> slot/role`) so a later save can read the edited glyphs and role
//! inks back out. Provenance is never written to a `.oframe` file.

use std::collections::{BTreeMap, BTreeSet};

use crate::model::{Cell, Layer, PaintColor};

use super::cellbuf::Prov;
use super::skin::{default_style, Style};
use super::{category, cells_with_prov, default_props, default_size, kinds, resolved_role, StyleDef};

/// Name of the template's paint layer and of its label layer.
pub const TEMPLATE_LAYER: &str = "Template";
pub const LABELS_LAYER: &str = "Labels";

/// Samples flow inside this many columns before wrapping.
const FLOW_W: i32 = 74;
/// Columns between samples, and blank rows between wrapped rows / groups.
const GAP: i32 = 3;
const ROW_GAP: i32 = 2;

/// One ramp slot laid out under its sample: one cell per glyph step.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RampRow {
    pub slot: String,
    /// First glyph cell (absolute template coords).
    pub x: i32,
    pub y: i32,
    pub len: u32,
}

/// One kind's sample: where its art starts and what every cell meant.
#[derive(Clone, Debug)]
pub struct Sample {
    pub kind: String,
    pub origin: (i32, i32),
    pub w: u32,
    pub h: u32,
    /// Provenance keyed by cell offset inside the sample's rect.
    pub prov: BTreeMap<(i32, i32), Prov>,
    /// Ramp slots (sparkline levels, spinner frames) laid out under the art,
    /// one row each: the label then the glyph run, one cell per step.
    pub ramps: Vec<RampRow>,
}

impl Sample {
    /// Rows the sample occupies: its art plus every ramp row under it.
    pub fn total_h(&self) -> i32 {
        self.h as i32 + self.ramps.len() as i32
    }

    /// Columns the sample occupies, ramp rows included (they can run past
    /// the art's width).
    pub fn total_w(&self) -> i32 {
        let ramps = self
            .ramps
            .iter()
            .map(|ramp| ramp.x + ramp.len as i32 - self.origin.0)
            .max()
            .unwrap_or(0);
        (self.w as i32).max(ramps)
    }
}

/// A style's live template: the samples and their provenance. Held in memory
/// by the app while template mode is open; never serialized.
#[derive(Clone, Debug)]
pub struct StyleTemplate {
    pub style: String,
    pub samples: Vec<Sample>,
    pub width: i32,
    pub height: i32,
}

/// A built template: the binding, the flattened art and the kind-name labels.
pub struct Built {
    pub template: StyleTemplate,
    pub art: Vec<((i32, i32), Cell)>,
    pub labels: Vec<((i32, i32), Cell)>,
}

/// Columns between a ramp row's label and its glyph run.
const RAMP_GAP: i32 = 2;

/// Ramp slots this sample actually paints, in reading order: `(slot, glyph,
/// ink role)`. A ramp is a slot painted one character per cell, so its whole
/// glyph sequence (spinner frames, sparkline levels) cannot be read back from
/// the art; the template lays the sequence out on its own row instead.
fn ramp_slots(
    kind: &str,
    prov: &crate::widgets::ProvMap,
    style: &Style,
) -> Vec<(String, String, Option<String>)> {
    let mut seen: BTreeSet<String> = BTreeSet::new();
    let mut out = Vec::new();
    for entry in prov.values() {
        let Some(slot) = &entry.slot else { continue };
        if !entry.ramp || !seen.insert(slot.clone()) {
            continue;
        }
        let glyph = style
            .skin(kind)
            .map(|skin| skin.glyph(slot).to_string())
            .unwrap_or_else(|| super::skin::default_glyph(slot).to_string());
        if glyph.chars().count() <= 1 {
            continue;
        }
        out.push((slot.clone(), glyph, entry.fg_role.clone()));
    }
    out
}

/// Lay every kind out for `style`, flattened and ready to become a document.
pub fn build(style: &Style) -> Built {
    let mut samples = Vec::new();
    let mut art = Vec::new();
    let mut labels = Vec::new();
    let mut x = 0i32;
    let mut y = 0i32;
    let mut row_h = 0i32;
    let mut max_x = 0i32;
    let mut current = "";
    for kind in kinds() {
        let group = category(kind.key);
        let (w, h) = default_size(kind.key);
        let (cells, mut prov) = cells_with_prov(
            kind.key,
            w,
            h,
            &default_props(kind.key),
            style,
        );
        let ramps = ramp_slots(kind.key, &prov, style);
        // A long kind name or a ramp row over a narrow sample still needs its
        // own column.
        let mut col = (w as i32).max(kind.key.chars().count() as i32);
        for (slot, glyph, _) in &ramps {
            let row =
                crate::model::width_of(slot) as i32 + RAMP_GAP + glyph.chars().count() as i32;
            col = col.max(row);
        }
        let wraps = x > 0 && x + col > FLOW_W;
        if !samples.is_empty() && (group != current || wraps) {
            y += row_h + ROW_GAP;
            x = 0;
            row_h = 0;
        }
        current = group;
        for (i, ch) in kind.key.chars().enumerate() {
            labels.push((
                (x + i as i32, y),
                Cell::new(ch.to_string(), PaintColor::theme("dark_foreground"), None),
            ));
        }
        for ((dx, dy), cell) in cells {
            art.push(((x + dx, y + 1 + dy), cell));
        }
        let mut rows = Vec::new();
        for (i, (slot, glyph, role)) in ramps.iter().enumerate() {
            let row = y + 1 + h as i32 + i as i32;
            let label = slot.clone();
            for (j, ch) in label.chars().enumerate() {
                labels.push((
                    (x + j as i32, row),
                    Cell::new(ch.to_string(), PaintColor::theme("dark_foreground"), None),
                ));
            }
            let gx = x + crate::model::width_of(&label) as i32 + RAMP_GAP;
            let ink = role.as_deref().map_or_else(
                || "foreground".to_string(),
                |role| resolved_role(kind.key, role, style),
            );
            for (j, ch) in glyph.chars().enumerate() {
                let rel = (gx - x + j as i32, h as i32 + i as i32);
                prov.insert(
                    rel,
                    Prov {
                        slot: Some(slot.clone()),
                        token: ch.to_string(),
                        origin: rel,
                        fg_role: role.clone(),
                        bg_role: None,
                        was: ch.to_string(),
                        ramp: true,
                    },
                );
                art.push((
                    (gx + j as i32, row),
                    Cell::new(ch.to_string(), PaintColor::theme(&ink), None),
                ));
            }
            rows.push(RampRow {
                slot: slot.clone(),
                x: gx,
                y: row,
                len: glyph.chars().count() as u32,
            });
        }
        samples.push(Sample {
            kind: kind.key.to_string(),
            origin: (x, y + 1),
            w,
            h,
            prov,
            ramps: rows,
        });
        x += col + GAP;
        row_h = row_h.max(h as i32 + ramps.len() as i32);
        max_x = max_x.max(x);
    }
    let width = (max_x + 1).max(FLOW_W + 2).max(80);
    let height = (y + row_h + 2).max(24);
    Built {
        template: StyleTemplate {
            style: style.name.clone(),
            samples,
            width,
            height,
        },
        art,
        labels,
    }
}

/// What one template save read back.
pub struct Extract {
    /// The style with the edited values applied (unsampled overrides kept).
    pub style: Style,
    pub warnings: Vec<String>,
    /// Cells whose text content was edited (ignored, reported once).
    pub text_edits: usize,
}

fn read_token(art: &Layer, origin: (i32, i32), token: &str) -> String {
    let mut out = String::new();
    for i in 0..token.chars().count() {
        match art.get(origin.0 + i as i32, origin.1) {
            Some(cell) => out.push_str(&cell.ch),
            None => out.push(' '),
        }
    }
    out
}

/// Most common value; ties go to `prefer` (the style's current value), then
/// to the lexicographically smallest so a save is deterministic.
fn majority(values: Vec<String>, prefer: &str) -> Option<(String, usize)> {
    let mut tally: BTreeMap<String, usize> = BTreeMap::new();
    for value in values {
        *tally.entry(value).or_insert(0) += 1;
    }
    let distinct = tally.len();
    let best = tally.into_iter().fold(None, |best, (value, count)| match best {
        None => Some((value, count)),
        Some((bv, bc)) => {
            let wins = count > bc || (count == bc && value == prefer && value != bv);
            if wins {
                Some((value, count))
            } else {
                Some((bv, bc))
            }
        }
    })?;
    Some((best.0, distinct))
}

/// Read the edited template in `art` back into `current`: glyph slots from
/// the cells they painted, role values from the ink those cells carry.
/// Disagreements fall back to the majority and are reported.
pub fn extract(template: &StyleTemplate, art: &Layer, current: &Style) -> Extract {
    let base = default_style();
    let mut style = current.clone();
    let mut warnings = Vec::new();
    let mut text_edits = 0usize;
    for sample in &template.samples {
        let kind = sample.kind.as_str();
        // Glyph slots: distinct token starts, each read back as a whole.
        let mut slots: BTreeMap<String, BTreeMap<(i32, i32), String>> = BTreeMap::new();
        // Roles: per role name, the theme names painted on its cells.
        let mut roles: BTreeMap<String, Vec<String>> = BTreeMap::new();
        for (rel, prov) in &sample.prov {
            // Ramp rows are an editor for the glyph run, read below; they are
            // not samples of the art's ink or text.
            if prov.ramp {
                continue;
            }
            let abs = (sample.origin.0 + rel.0, sample.origin.1 + rel.1);
            let cell = art.get(abs.0, abs.1);
            if prov.slot.is_none() {
                if let Some(cell) = &cell {
                    if cell.ch != prov.was {
                        text_edits += 1;
                    }
                }
            }
            if let Some(slot) = &prov.slot {
                if prov.origin == *rel {
                    slots.entry(slot.clone()).or_default().insert(
                        (sample.origin.0 + rel.0, sample.origin.1 + rel.1),
                        prov.token.clone(),
                    );
                }
            }
            if let Some(role) = &prov.fg_role {
                if let Some(cell) = &cell {
                    roles.entry(role.clone()).or_default().push(cell.fg.name().to_string());
                }
            }
            if let Some(role) = &prov.bg_role {
                if let Some(bg) = cell.as_ref().and_then(|c| c.bg.as_ref()) {
                    roles.entry(role.clone()).or_default().push(bg.name().to_string());
                }
            }
        }
        for (slot, starts) in slots {
            let base_glyph = base
                .skin(kind)
                .map(|skin| skin.glyph(&slot).to_string())
                .unwrap_or_else(|| super::skin::default_glyph(&slot).to_string());
            let mut values = Vec::new();
            for (origin, token) in starts {
                values.push(read_token(art, origin, &token));
            }
            let Some((value, distinct)) = majority(values, &base_glyph) else {
                continue;
            };
            if value.trim().is_empty() {
                warnings.push(format!(
                    "{kind} · {slot}: sample erased, kept {}",
                    base_glyph
                ));
                continue;
            }
            if value.chars().count() != base_glyph.chars().count() {
                warnings.push(format!(
                    "{kind} · {slot}: {}-glyph ramp, edit the JSON",
                    base_glyph.chars().count()
                ));
                continue;
            }
            if let Some(skin) = style.skins.get_mut(kind) {
                if value == base_glyph {
                    skin.glyphs.remove(&slot);
                } else {
                    skin.glyphs.insert(slot.clone(), value.clone());
                }
            }
            if distinct > 1 {
                warnings.push(format!(
                    "{kind} · {slot}: {distinct} different glyphs, used {value}"
                ));
            }
        }
        // Ramp slots: the row under the sample holds one glyph per step.
        for ramp in &sample.ramps {
            let mut value = String::new();
            for i in 0..ramp.len {
                match art.get(ramp.x + i as i32, ramp.y) {
                    Some(cell) => value.push_str(&cell.ch),
                    None => value.push(' '),
                }
            }
            let value = value.trim_end().to_string();
            let base_glyph = base
                .skin(kind)
                .map(|skin| skin.glyph(&ramp.slot).to_string())
                .unwrap_or_else(|| super::skin::default_glyph(&ramp.slot).to_string());
            if value.is_empty() {
                warnings.push(format!(
                    "{kind} · {}: ramp erased, kept {}",
                    ramp.slot, base_glyph
                ));
                continue;
            }
            if let Some(skin) = style.skins.get_mut(kind) {
                if value == base_glyph {
                    skin.glyphs.remove(&ramp.slot);
                } else {
                    skin.glyphs.insert(ramp.slot.clone(), value.clone());
                }
            }
            if value.chars().count() != base_glyph.chars().count() {
                warnings.push(format!(
                    "{kind} · {}: {} steps, base has {}",
                    ramp.slot,
                    value.chars().count(),
                    base_glyph.chars().count()
                ));
            }
        }
        for (role, values) in roles {
            let base_role = resolved_role(kind, &role, base);
            let Some((value, distinct)) = majority(values, &base_role) else {
                continue;
            };
            if let Some(skin) = style.skins.get_mut(kind) {
                if value == base_role {
                    skin.roles.remove(&role);
                } else {
                    skin.roles.insert(role.clone(), value.clone());
                }
            }
            if distinct > 1 {
                warnings.push(format!(
                    "{kind} · {role}: {distinct} different colours, used {value}"
                ));
            }
        }
    }
    Extract {
        style,
        warnings,
        text_edits,
    }
}

/// Overrides-only definition of `style` relative to the built-in `omarchy`
/// style: exactly what a `<name>.json` file needs to say.
pub fn overrides(style: &Style) -> StyleDef {
    let base = default_style();
    let mut roles = BTreeMap::new();
    for (role, value) in &style.roles {
        if base.role(role) != Some(value.as_str()) {
            roles.insert(role.clone(), value.clone());
        }
    }
    let mut skins = BTreeMap::new();
    for (kind, skin) in &style.skins {
        let mut out = crate::widgets::skin::Skin::default();
        for (slot, value) in &skin.glyphs {
            let base_glyph = base
                .skin(kind)
                .map(|s| s.glyph(slot).to_string())
                .unwrap_or_else(|| super::skin::default_glyph(slot).to_string());
            if &base_glyph != value {
                out.glyphs.insert(slot.clone(), value.clone());
            }
        }
        for (role, value) in &skin.roles {
            if &resolved_role(kind, role, base) != value {
                out.roles.insert(role.clone(), value.clone());
            }
        }
        if !out.glyphs.is_empty() || !out.roles.is_empty() {
            skins.insert(kind.clone(), out);
        }
    }
    StyleDef {
        name: style.name.clone(),
        version: 1,
        roles,
        skins,
        widgets: style.widgets.clone(),
    }
}

/// Header the slot panel shows: `kind · slot · role` for one template cell.
pub struct SlotReadout {
    pub kind: String,
    pub slot: Option<String>,
    pub glyph: Option<String>,
    pub fg_role: Option<String>,
    pub bg_role: Option<String>,
}

/// Provenance of the sample cell at absolute `(x, y)`, if any.
pub fn slot_at(template: &StyleTemplate, x: i32, y: i32) -> Option<SlotReadout> {
    for sample in &template.samples {
        let rel = (x - sample.origin.0, y - sample.origin.1);
        if rel.0 < 0
            || rel.1 < 0
            || rel.0 >= sample.total_w()
            || rel.1 >= sample.total_h()
        {
            continue;
        }
        let prov = sample.prov.get(&rel)?;
        return Some(SlotReadout {
            kind: sample.kind.clone(),
            slot: prov.slot.clone(),
            glyph: prov.slot.as_ref().map(|_| prov.token.clone()),
            fg_role: prov.fg_role.clone(),
            bg_role: prov.bg_role.clone(),
        });
    }
    None
}

/// Distinct slots of one sample in reading order, with their glyph and role
/// (the slot panel's orientation list).
pub fn sample_slots(sample: &Sample, style: &Style) -> Vec<(String, String, Option<String>)> {
    let mut seen: BTreeSet<String> = BTreeSet::new();
    let mut out = Vec::new();
    for prov in sample.prov.values() {
        let Some(slot) = &prov.slot else { continue };
        if !seen.insert(slot.clone()) {
            continue;
        }
        let glyph = style
            .skin(&sample.kind)
            .map(|skin| skin.glyph(slot).to_string())
            .unwrap_or_else(|| prov.token.clone());
        out.push((slot.clone(), glyph, prov.fg_role.clone()));
    }
    out
}
