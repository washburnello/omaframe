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

/// One kind's sample: where its art starts and what every cell meant.
#[derive(Clone, Debug)]
pub struct Sample {
    pub kind: String,
    pub origin: (i32, i32),
    pub w: u32,
    pub h: u32,
    /// Provenance keyed by cell offset inside the sample's rect.
    pub prov: BTreeMap<(i32, i32), Prov>,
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

/// Lay every kind out for `style`, flattened and ready to become a document.
pub fn build(style: &Style) -> Built {
    let mut samples = Vec::new();
    let mut art = Vec::new();
    let mut labels = Vec::new();
    let mut x = 0i32;
    let mut y = 0i32;
    let mut row_h = 0u32;
    let mut max_x = 0i32;
    let mut current = "";
    for kind in kinds() {
        let group = category(kind.key);
        let (w, h) = default_size(kind.key);
        // A long kind name over a narrow sample still needs its own column.
        let col = (w as i32).max(kind.key.chars().count() as i32);
        let wraps = x > 0 && x + col > FLOW_W;
        if !samples.is_empty() && (group != current || wraps) {
            y += row_h as i32 + ROW_GAP;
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
        let (cells, prov) = cells_with_prov(
            kind.key,
            w,
            h,
            &default_props(kind.key),
            style,
        );
        for ((dx, dy), cell) in cells {
            art.push(((x + dx, y + 1 + dy), cell));
        }
        samples.push(Sample {
            kind: kind.key.to_string(),
            origin: (x, y + 1),
            w,
            h,
            prov,
        });
        x += col + GAP;
        row_h = row_h.max(h);
        max_x = max_x.max(x);
    }
    let width = (max_x + 1).max(FLOW_W + 2).max(80);
    let height = (y + row_h as i32 + 2).max(24);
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
            // Ramp slots (sparkline levels, spinner frames) paint one picked
            // character per cell; the cells cannot reconstruct the ramp. Stay
            // silent unless the user actually changed one of them.
            let ramp = starts
                .values()
                .any(|token| token.chars().count() != base_glyph.chars().count());
            if ramp {
                let changed = sample.prov.iter().any(|(rel, prov)| {
                    prov.slot.as_deref() == Some(slot.as_str())
                        && art
                            .get(sample.origin.0 + rel.0, sample.origin.1 + rel.1)
                            .is_none_or(|cell| cell.ch != prov.was)
                });
                if changed {
                    warnings.push(format!(
                        "{kind} · {slot}: {}-glyph ramp, edit the JSON",
                        base_glyph.chars().count()
                    ));
                }
                continue;
            }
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
            || rel.0 >= sample.w as i32
            || rel.1 >= sample.h as i32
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
