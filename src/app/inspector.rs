//! Widget inspector: the field/list/colour rows for the single selected
//! widget and the inline edit state behind them.
//!
//! Rows are derived from the kind's field schema on every call, so a prop
//! change (add/delete/reorder) cannot desync the list. Mutations snapshot the
//! widget list before the change and commit it as one undo entry; text edits
//! preview live against a snapshot taken when the edit started.

use std::collections::BTreeSet;

use omaframe::model::{PropValue, WidgetInstance};
use omaframe::theme;
use omaframe::widgets::{self, ColType, Field, FieldType, ListItem};

use super::*;

/// One inspector row. Field pointers come from the kind's static schema.
#[derive(Clone, Debug)]
pub enum InspRow {
    /// Kind + size header (`button · 8×1`).
    Kind,
    /// Instance style name (editable enum): the style this widget draws with.
    Style,
    Field(&'static Field),
    ListHeader(&'static Field),
    ListItem {
        field: &'static Field,
        item: usize,
    },
    ListAdd(&'static Field),
    /// Freeform widget text slot (its prop is a Text field named after it).
    Slot(String),
    RolesHeader,
    Role(String),
}

impl PartialEq for InspRow {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Kind, Self::Kind) | (Self::RolesHeader, Self::RolesHeader) => true,
            (Self::Style, Self::Style) => true,
            (Self::Field(a), Self::Field(b))
            | (Self::ListHeader(a), Self::ListHeader(b))
            | (Self::ListAdd(a), Self::ListAdd(b)) => a.key == b.key,
            (Self::ListItem { field: a, item: ai }, Self::ListItem { field: b, item: bi }) => {
                a.key == b.key && ai == bi
            }
            (Self::Role(a), Self::Role(b)) => a == b,
            (Self::Slot(a), Self::Slot(b)) => a == b,
            _ => false,
        }
    }
}

/// What an inline edit writes into.
#[derive(Clone, Debug)]
pub enum EditTarget {
    Field(&'static Field),
    Item {
        field: &'static Field,
        item: usize,
        col: Option<String>,
    },
    /// Freeform slot prop, keyed by the slot name.
    Slot(String),
}

/// Live inline edit: buffer + cursor, and the widget snapshot the whole edit
/// commits as one entry.
#[derive(Clone, Debug)]
pub struct Edit {
    pub target: EditTarget,
    pub buffer: String,
    /// Char offset into `buffer`.
    pub cursor: usize,
    /// Numeric edits select-all on open: the first typed digit replaces the
    /// current value instead of appending to it.
    replace_on_type: bool,
    base: Option<Vec<WidgetInstance>>,
    dirty_before: bool,
}

/// Inspector state, kept across renders; reset when the selection changes.
#[derive(Default)]
pub struct Inspector {
    /// Widget the state belongs to (stale ids render as no state).
    pub widget: Option<u32>,
    pub scroll: usize,
    pub focus: Option<InspRow>,
    pub edit: Option<Edit>,
    expanded: BTreeSet<String>,
}

/// Rows for one widget: kind header, schema fields in order (expanded lists
/// inline their items and an add row), freeform slots, then the Colours
/// section.
pub fn rows_for(
    widget: &WidgetInstance,
    expanded: &BTreeSet<String>,
    slots: Option<&[omaframe::widgets::FreeformSlot]>,
) -> Vec<InspRow> {
    let mut rows = vec![InspRow::Kind, InspRow::Style];
    for field in widgets::fields(&widget.kind) {
        if let FieldType::List(_) = field.ty {
            rows.push(InspRow::ListHeader(field));
            if expanded.contains(field.key) {
                let n = widget
                    .props
                    .get(field.key)
                    .and_then(PropValue::as_list)
                    .map_or(0, <[PropValue]>::len);
                for item in 0..n {
                    rows.push(InspRow::ListItem { field, item });
                }
                rows.push(InspRow::ListAdd(field));
            }
        } else {
            rows.push(InspRow::Field(field));
        }
    }
    for slot in slots.unwrap_or(&[]) {
        rows.push(InspRow::Slot(slot.name.clone()));
    }
    if !widgets::kind_roles(&widget.kind).is_empty() {
        rows.push(InspRow::RolesHeader);
        for role in roles_for(widget) {
            rows.push(InspRow::Role(role));
        }
    }
    rows
}

/// Roles the kind's renderer reads, in the order the Colours section shows
/// them.
pub fn roles_for(widget: &WidgetInstance) -> Vec<String> {
    widgets::kind_roles(&widget.kind)
        .into_iter()
        .map(str::to_string)
        .collect()
}

fn scalar_text(value: &PropValue) -> String {
    match value {
        PropValue::Text(s) => s.clone(),
        PropValue::Int(n) => n.to_string(),
        PropValue::Bool(b) => if *b { "on" } else { "off" }.to_string(),
        _ => String::new(),
    }
}

/// Field value shown on its row.
pub fn field_display(widget: &WidgetInstance, field: &Field) -> String {
    match &field.ty {
        FieldType::Bool => {
            if widget.flag(field.key).unwrap_or(false) {
                "[x]".to_string()
            } else {
                "[ ]".to_string()
            }
        }
        FieldType::Int { .. } => widget.int(field.key).unwrap_or(0).to_string(),
        FieldType::List(_) => {
            let n = widget
                .props
                .get(field.key)
                .and_then(PropValue::as_list)
                .map_or(0, <[PropValue]>::len);
            format!("({n})")
        }
        _ => {
            let s = widget.text(field.key).unwrap_or("");
            if s.is_empty() {
                "—".to_string()
            } else {
                s.to_string()
            }
        }
    }
}

fn list_slot<'a>(widget: &'a WidgetInstance, field: &Field, item: usize) -> Option<&'a PropValue> {
    widget
        .props
        .get(field.key)
        .and_then(PropValue::as_list)
        .and_then(|items| items.get(item))
}

fn col_type_of(value: &PropValue) -> ColType {
    match value {
        PropValue::Bool(_) => ColType::Bool,
        PropValue::Int(_) => ColType::Int,
        _ => ColType::Text,
    }
}

/// Editable columns for one list item: schema record columns for `Record`
/// lists, the row's own keys (ordered by the sibling `columns` titles) for
/// `TextOrRecord` rows.
pub fn item_cols(widget: &WidgetInstance, field: &Field, item: usize) -> Vec<(String, ColType)> {
    let FieldType::List(list_item) = &field.ty else {
        return Vec::new();
    };
    match list_item {
        ListItem::Text | ListItem::Int => Vec::new(),
        ListItem::Record(cols) => cols.iter().map(|c| (c.key.to_string(), c.ty)).collect(),
        ListItem::TextOrRecord(cols) => {
            let Some(PropValue::Record(rec)) = list_slot(widget, field, item) else {
                return Vec::new();
            };
            let mut keys: Vec<String> = Vec::new();
            if field.key == "rows" {
                if let Some(PropValue::List(columns)) = widget.props.get("columns") {
                    for column in columns {
                        if let PropValue::Record(c) = column {
                            if let Some(title) = c.get("title").and_then(PropValue::as_str) {
                                if rec.contains_key(title) && !keys.iter().any(|k| k == title) {
                                    keys.push(title.to_string());
                                }
                            }
                        }
                    }
                }
            }
            for key in rec.keys() {
                if !keys.iter().any(|k| k == key) {
                    keys.push(key.clone());
                }
            }
            let fallback = cols.first().map(|c| c.ty);
            keys.into_iter()
                .map(|key| {
                    let ty = rec
                        .get(&key)
                        .map_or(fallback.unwrap_or(ColType::Text), col_type_of);
                    (key, ty)
                })
                .collect()
        }
    }
}

/// Compact display for one list item (`label · ^N`).
pub fn item_display(widget: &WidgetInstance, field: &Field, item: usize) -> String {
    match list_slot(widget, field, item) {
        Some(PropValue::Text(s)) => s.clone(),
        Some(PropValue::Int(n)) => n.to_string(),
        Some(PropValue::Record(rec)) => {
            let mut parts = Vec::new();
            for (key, ty) in item_cols(widget, field, item) {
                let Some(value) = rec.get(&key) else { continue };
                match ty {
                    ColType::Bool => {
                        if value.as_bool() == Some(true) {
                            parts.push(key);
                        }
                    }
                    ColType::Int => parts.push(value.as_int().unwrap_or(0).to_string()),
                    ColType::Text => {
                        if let Some(s) = value.as_str().filter(|s| !s.is_empty()) {
                            parts.push(s.to_string());
                        }
                    }
                }
            }
            if parts.is_empty() {
                "—".to_string()
            } else {
                parts.join(" · ")
            }
        }
        _ => String::new(),
    }
}

fn item_value(widget: &WidgetInstance, field: &Field, item: usize, col: Option<&str>) -> String {
    match (list_slot(widget, field, item), col) {
        (Some(PropValue::Record(rec)), Some(col)) => {
            rec.get(col).map(scalar_text).unwrap_or_default()
        }
        (Some(value), None) => scalar_text(value),
        _ => String::new(),
    }
}

fn col_type(field: &Field, col: &str) -> Option<ColType> {
    let FieldType::List(list_item) = &field.ty else {
        return None;
    };
    let cols = match list_item {
        ListItem::Record(cols) | ListItem::TextOrRecord(cols) => cols,
        _ => return None,
    };
    cols.iter().find(|c| c.key == col).map(|c| c.ty)
}

fn write_target(widget: &mut WidgetInstance, target: &EditTarget, value: &str) {
    match target {
        EditTarget::Field(field) => match field.ty {
            FieldType::Int { .. } => {
                if let Ok(n) = value.trim().parse::<i64>() {
                    widget
                        .props
                        .insert(field.key.to_string(), PropValue::Int(n));
                }
            }
            FieldType::Text => {
                widget
                    .props
                    .insert(field.key.to_string(), PropValue::Text(value.to_string()));
            }
            _ => {}
        },
        EditTarget::Item { field, item, col } => {
            let Some(PropValue::List(items)) = widget.props.get_mut(field.key) else {
                return;
            };
            let Some(slot) = items.get_mut(*item) else {
                return;
            };
            match (slot, col.as_deref()) {
                (PropValue::Text(text), None) => *text = value.to_string(),
                (PropValue::Int(n), None) => {
                    if let Ok(v) = value.trim().parse::<i64>() {
                        *n = v;
                    }
                }
                (PropValue::Record(rec), Some(col)) => {
                    let next = match rec.get(col) {
                        Some(PropValue::Int(_)) => value
                            .trim()
                            .parse::<i64>()
                            .map(PropValue::Int)
                            .unwrap_or(PropValue::Int(0)),
                        Some(PropValue::Bool(_)) => PropValue::Bool(matches!(
                            value.trim().to_ascii_lowercase().as_str(),
                            "1" | "true" | "on" | "x" | "yes"
                        )),
                        _ => PropValue::Text(value.to_string()),
                    };
                    rec.insert(col.to_string(), next);
                }
                _ => {}
            }
        }
        EditTarget::Slot(name) => {
            widget
                .props
                .insert(name.clone(), PropValue::Text(value.to_string()));
        }
    }
}

fn toggle_target(widget: &mut WidgetInstance, target: &EditTarget) {
    match target {
        EditTarget::Field(field) => {
            let next = !widget.flag(field.key).unwrap_or(false);
            widget
                .props
                .insert(field.key.to_string(), PropValue::Bool(next));
        }
        EditTarget::Item { field, item, col } => {
            let Some(PropValue::List(items)) = widget.props.get_mut(field.key) else {
                return;
            };
            let Some(PropValue::Record(rec)) = items.get_mut(*item) else {
                return;
            };
            let Some(col) = col else { return };
            let next = rec.get(col).and_then(PropValue::as_bool).unwrap_or(false);
            rec.insert(col.to_string(), PropValue::Bool(!next));
        }
        EditTarget::Slot(_) => {}
    }
}

fn default_item(widget: &WidgetInstance, field: &Field) -> PropValue {
    let FieldType::List(list_item) = &field.ty else {
        return PropValue::Text(String::new());
    };
    match list_item {
        ListItem::Int => PropValue::Int(0),
        ListItem::Text => PropValue::Text("item".to_string()),
        ListItem::Record(cols) => {
            let mut rec = std::collections::BTreeMap::new();
            for col in *cols {
                let value = match col.ty {
                    ColType::Bool => PropValue::Bool(false),
                    ColType::Int => PropValue::Int(0),
                    ColType::Text => PropValue::Text(String::new()),
                };
                rec.insert(col.key.to_string(), value);
            }
            PropValue::Record(rec)
        }
        ListItem::TextOrRecord(cols) => {
            // Table rows key their records by column title, not by the
            // `columns` schema keys.
            let titles: Vec<String> = if field.key == "rows" {
                widget
                    .props
                    .get("columns")
                    .and_then(PropValue::as_list)
                    .map(|columns| {
                        columns
                            .iter()
                            .filter_map(|c| match c {
                                PropValue::Record(rec) => {
                                    rec.get("title").and_then(PropValue::as_str)
                                }
                                _ => None,
                            })
                            .map(str::to_string)
                            .collect()
                    })
                    .unwrap_or_default()
            } else {
                Vec::new()
            };
            if titles.is_empty() {
                let mut rec = std::collections::BTreeMap::new();
                for col in *cols {
                    rec.insert(col.key.to_string(), PropValue::Text(String::new()));
                }
                return PropValue::Record(rec);
            }
            let mut rec = std::collections::BTreeMap::new();
            for title in titles {
                rec.insert(title, PropValue::Text(String::new()));
            }
            PropValue::Record(rec)
        }
    }
}

impl App {
    /// Id of the single selected widget, when the selection is exactly one.
    pub fn inspected_widget_id(&self) -> Option<u32> {
        match self.sel.single()? {
            Ent::Widget { id, .. } if self.doc.widget(*id).is_some() => Some(*id),
            _ => None,
        }
    }

    pub fn inspected_widget(&self) -> Option<&WidgetInstance> {
        self.doc.widget(self.inspected_widget_id()?)
    }

    pub fn inspector_rows(&self) -> Vec<InspRow> {
        let Some(widget) = self.inspected_widget() else {
            return Vec::new();
        };
        let slots = self
            .style_source()
            .for_widget(widget)
            .freeform(&widget.kind)
            .map(|def| def.slots.as_slice());
        rows_for(widget, &self.inspector.expanded, slots)
    }

    /// Drop inspector state when the inspected widget changed (or vanished).
    pub fn sync_inspector(&mut self) {
        let target = self.inspected_widget_id();
        if self.inspector.widget == target {
            return;
        }
        if self
            .inspector
            .widget
            .is_some_and(|id| self.doc.widget(id).is_some())
        {
            self.commit_inspector_edit();
        } else {
            self.inspector.edit = None;
        }
        self.inspector.widget = target;
        self.inspector.scroll = 0;
        self.inspector.focus = None;
        self.inspector.expanded.clear();
        if target.is_some() {
            self.widgets_search_focused = false;
        }
    }

    /// True while the inspector owns the keyboard (an edit or a focused row).
    pub fn inspector_owns_keys(&self) -> bool {
        self.inspected_widget_id().is_some()
            && (self.inspector.edit.is_some() || self.inspector.focus.is_some())
    }

    pub fn inspector_edit(&self) -> Option<&Edit> {
        self.inspector.edit.as_ref()
    }

    pub fn inspector_focus(&self) -> Option<&InspRow> {
        self.inspector.focus.as_ref()
    }

    /// True while a live edit is stepping an integer field (wheel steps it).
    pub fn inspector_edit_is_int(&self) -> bool {
        self.inspector
            .edit
            .as_ref()
            .is_some_and(|e| self.target_is_int(&e.target))
    }

    pub fn scroll_inspector(&mut self, dir: i32, total_rows: usize, visible: usize) {
        Self::scroll_rows(&mut self.inspector.scroll, dir, total_rows, visible);
    }

    pub fn inspector_expanded(&self, key: &str) -> bool {
        self.inspector.expanded.contains(key)
    }

    pub fn inspector_scroll(&self) -> usize {
        self.inspector.scroll
    }

    pub fn set_inspector_scroll(&mut self, scroll: usize) {
        self.inspector.scroll = scroll;
    }

    /// One widget-props mutation as a single undo entry. `false` when the
    /// closure changed nothing.
    pub(super) fn widget_edit<F: FnOnce(&mut WidgetInstance)>(&mut self, id: u32, f: F) -> bool {
        let before = self.doc.widgets.clone();
        let Some(widget) = self.doc.widget_mut(id) else {
            return false;
        };
        f(widget);
        let kind = widget.kind.clone();
        widgets::normalize_props(&kind, &mut widget.props);
        if before == self.doc.widgets {
            return false;
        }
        self.history
            .commit_multi(&mut self.doc, &[], self.sel.clone(), Some(before));
        self.dirty = true;
        true
    }

    /// Live preview mutation: no history entry, but derived overlays must
    /// re-render (generation bump).
    fn preview_widget<F: FnOnce(&mut WidgetInstance)>(&mut self, id: u32, f: F) {
        let Some(widget) = self.doc.widget_mut(id) else {
            return;
        };
        f(widget);
        let kind = widget.kind.clone();
        widgets::normalize_props(&kind, &mut widget.props);
        self.history.touch();
        self.dirty = true;
    }

    /// Column type behind an edit target. Table rows key their records by
    /// column title, so the row's own columns win over the schema fallback.
    fn target_type(&self, target: &EditTarget) -> Option<ColType> {
        match target {
            EditTarget::Field(field) => match field.ty {
                FieldType::Bool => Some(ColType::Bool),
                FieldType::Int { .. } => Some(ColType::Int),
                FieldType::Text | FieldType::Enum(_) => Some(ColType::Text),
                FieldType::List(_) => None,
            },
            EditTarget::Slot(_) => Some(ColType::Text),
            EditTarget::Item { field, item, col } => {
                let col = col.as_deref()?;
                let row_type = self.inspected_widget().and_then(|widget| {
                    item_cols(widget, field, *item)
                        .into_iter()
                        .find(|(key, _)| key == col)
                        .map(|(_, ty)| ty)
                });
                row_type.or_else(|| col_type(field, col))
            }
        }
    }

    fn target_is_int(&self, target: &EditTarget) -> bool {
        self.target_type(target) == Some(ColType::Int)
    }

    fn target_is_bool(&self, target: &EditTarget) -> bool {
        self.target_type(target) == Some(ColType::Bool)
    }

    fn start_edit(&mut self, target: EditTarget) {
        let Some(widget) = self.inspected_widget() else {
            return;
        };
        let numeric = self.target_is_int(&target);
        let buffer = match &target {
            EditTarget::Field(field) => match field.ty {
                FieldType::Int { .. } => widget.int(field.key).unwrap_or(0).to_string(),
                FieldType::Bool => String::new(),
                _ => widget.text(field.key).unwrap_or("").to_string(),
            },
            EditTarget::Item { field, item, col } => {
                item_value(widget, field, *item, col.as_deref())
            }
            EditTarget::Slot(name) => widget.text(name).unwrap_or("").to_string(),
        };
        let cursor = buffer.chars().count();
        let dirty_before = self.dirty;
        self.inspector.edit = Some(Edit {
            target,
            buffer,
            cursor,
            replace_on_type: numeric,
            base: Some(self.doc.widgets.clone()),
            dirty_before,
        });
    }

    /// Write the edit buffer into the document (live preview). Bool columns
    /// are toggled by Tab, so their buffer never writes.
    fn apply_edit(&mut self) {
        let Some(edit) = self.inspector.edit.as_ref() else {
            return;
        };
        if self.target_is_bool(&edit.target) {
            return;
        }
        let Some(id) = self.inspected_widget_id() else {
            return;
        };
        let target = edit.target.clone();
        let buffer = edit.buffer.clone();
        self.preview_widget(id, |widget| write_target(widget, &target, &buffer));
    }

    /// Commit the live edit as one undo entry (Enter / blur / row switch).
    pub fn commit_inspector_edit(&mut self) {
        let Some(edit) = self.inspector.edit.take() else {
            return;
        };
        let Some(base) = edit.base else { return };
        if base != self.doc.widgets {
            self.history
                .commit_multi(&mut self.doc, &[], self.sel.clone(), Some(base));
            self.dirty = true;
        }
    }

    /// Esc: drop the live edit (restore the snapshot) and leave edit focus.
    pub fn cancel_inspector_edit(&mut self) {
        if let Some(edit) = self.inspector.edit.take() {
            if let Some(base) = edit.base {
                self.doc.widgets = base;
                self.history.touch();
            }
            self.dirty = edit.dirty_before;
        }
        self.inspector.focus = None;
    }

    pub fn inspector_push_char(&mut self, c: char) {
        if c.is_control() {
            return;
        }
        let Some(target) = self.inspector.edit.as_ref().map(|e| e.target.clone()) else {
            return;
        };
        if self.target_is_bool(&target) {
            return;
        }
        let numeric = self.target_is_int(&target);
        if numeric && !c.is_ascii_digit() {
            return;
        }
        let Some(edit) = self.inspector.edit.as_mut() else {
            return;
        };
        if numeric {
            if edit.replace_on_type {
                edit.buffer.clear();
                edit.replace_on_type = false;
            }
            edit.buffer.push(c);
            edit.cursor = edit.buffer.chars().count();
        } else {
            let at = edit.cursor.min(edit.buffer.chars().count());
            let byte = edit
                .buffer
                .char_indices()
                .nth(at)
                .map_or(edit.buffer.len(), |(i, _)| i);
            edit.buffer.insert(byte, c);
            edit.cursor = at + 1;
        }
        self.apply_edit();
    }

    pub fn inspector_pop_char(&mut self) {
        let Some(target) = self.inspector.edit.as_ref().map(|e| e.target.clone()) else {
            return;
        };
        if self.target_is_bool(&target) {
            return;
        }
        let numeric = self.target_is_int(&target);
        let Some(edit) = self.inspector.edit.as_mut() else {
            return;
        };
        if numeric {
            if edit.replace_on_type {
                edit.buffer.clear();
                edit.replace_on_type = false;
            } else {
                edit.buffer.pop();
            }
            edit.cursor = edit.buffer.chars().count();
        } else if edit.cursor > 0 {
            let at = edit.cursor - 1;
            let byte = edit
                .buffer
                .char_indices()
                .nth(at)
                .map_or(edit.buffer.len(), |(i, _)| i);
            edit.buffer.remove(byte);
            edit.cursor = at;
        }
        self.apply_edit();
    }

    /// Left/Right in an edit: move the text cursor, or step an integer
    /// within the field's range.
    pub fn inspector_cursor(&mut self, dir: i32) {
        let Some(target) = self.inspector.edit.as_ref().map(|e| e.target.clone()) else {
            return;
        };
        if !self.target_is_int(&target) {
            if let Some(edit) = self.inspector.edit.as_mut() {
                let len = edit.buffer.chars().count();
                let next = edit.cursor as i32 + dir;
                edit.cursor = next.clamp(0, len as i32) as usize;
            }
            return;
        }
        let Some(id) = self.inspected_widget_id() else {
            return;
        };
        let (min, max) = match &target {
            EditTarget::Field(Field {
                ty: FieldType::Int { min, max },
                ..
            }) => (*min, *max),
            _ => (i64::MIN, i64::MAX),
        };
        let Some(widget) = self.doc.widget(id) else {
            return;
        };
        let typed = self
            .inspector
            .edit
            .as_ref()
            .and_then(|e| e.buffer.trim().parse::<i64>().ok());
        let current = typed
            .or_else(|| match &target {
                EditTarget::Field(field) => widget.int(field.key),
                EditTarget::Item { field, item, col } => match col.as_deref() {
                    Some(col) => list_slot(widget, field, *item)
                        .and_then(|slot| match slot {
                            PropValue::Record(rec) => rec.get(col),
                            _ => None,
                        })
                        .and_then(PropValue::as_int),
                    None => list_slot(widget, field, *item).and_then(PropValue::as_int),
                },
                EditTarget::Slot(_) => None,
            })
            .unwrap_or(0);
        let next = current
            .saturating_add(i64::from(dir.signum()))
            .clamp(min, max);
        if let Some(edit) = self.inspector.edit.as_mut() {
            edit.buffer = next.to_string();
            edit.cursor = edit.buffer.chars().count();
            edit.replace_on_type = false;
        }
        self.apply_edit();
    }

    /// Up/Down row focus; keeps the focused row inside the visible window.
    pub fn inspector_move_focus(&mut self, dir: i32) {
        self.commit_inspector_edit();
        let rows = self.inspector_rows();
        if rows.is_empty() {
            return;
        }
        let cur = self
            .inspector
            .focus
            .as_ref()
            .and_then(|focus| rows.iter().position(|r| r == focus))
            .map_or(0, |i| i as i32);
        let next = (cur + dir).clamp(0, rows.len() as i32 - 1) as usize;
        self.inspector.focus = Some(rows[next].clone());
        let visible = self.inspector_visible.max(1);
        if next < self.inspector.scroll {
            self.inspector.scroll = next;
        } else if next >= self.inspector.scroll + visible {
            self.inspector.scroll = next + 1 - visible;
        }
    }

    /// Tab: next column of a record row, else commit and move to the next row.
    pub fn inspector_tab(&mut self) {
        let target = self.inspector.edit.as_ref().map(|e| e.target.clone());
        if let Some(EditTarget::Item { field, item, col }) = target {
            let Some(widget) = self.inspected_widget() else {
                return;
            };
            let cols = item_cols(widget, field, item);
            if !cols.is_empty() {
                let cur = col
                    .as_deref()
                    .and_then(|c| cols.iter().position(|(k, _)| k == c))
                    .unwrap_or(0);
                let next = (cur + 1) % cols.len();
                let (key, ty) = cols[next].clone();
                if ty == ColType::Bool {
                    // Bools toggle as part of the same row edit.
                    let target = EditTarget::Item {
                        field,
                        item,
                        col: Some(key.clone()),
                    };
                    if let Some(id) = self.inspected_widget_id() {
                        self.preview_widget(id, |widget| toggle_target(widget, &target));
                    }
                    if let Some(edit) = self.inspector.edit.as_mut() {
                        edit.target = EditTarget::Item {
                            field,
                            item,
                            col: Some(key),
                        };
                        edit.buffer.clear();
                        edit.cursor = 0;
                        edit.replace_on_type = false;
                    }
                } else {
                    let value = self
                        .inspected_widget()
                        .map(|w| item_value(w, field, item, Some(&key)))
                        .unwrap_or_default();
                    if let Some(edit) = self.inspector.edit.as_mut() {
                        edit.target = EditTarget::Item {
                            field,
                            item,
                            col: Some(key),
                        };
                        edit.cursor = value.chars().count();
                        edit.buffer = value;
                        edit.replace_on_type = ty == ColType::Int;
                    }
                }
                return;
            }
        }
        self.commit_inspector_edit();
        self.inspector_move_focus(1);
    }

    /// Alt+Up/Down on a focused list item: swap with its neighbour.
    pub fn inspector_reorder(&mut self, dir: i32) {
        self.commit_inspector_edit();
        let Some(InspRow::ListItem { field, item }) = self.inspector.focus.clone() else {
            return;
        };
        let Some(id) = self.inspected_widget_id() else {
            return;
        };
        let Some(len) = self
            .doc
            .widget(id)
            .and_then(|w| w.props.get(field.key))
            .and_then(PropValue::as_list)
            .map(<[PropValue]>::len)
        else {
            return;
        };
        let next = item as i32 + dir;
        if next < 0 || next >= len as i32 {
            return;
        }
        let next = next as usize;
        let changed = self.widget_edit(id, |widget| {
            let Some(PropValue::List(items)) = widget.props.get_mut(field.key) else {
                return;
            };
            if next < items.len() {
                items.swap(item, next);
            }
        });
        if changed {
            self.inspector.focus = Some(InspRow::ListItem { field, item: next });
        }
    }

    fn inspector_activate_item(
        &mut self,
        field: &'static Field,
        item: usize,
        col: Option<String>,
        toggle: bool,
    ) {
        if toggle {
            let Some(id) = self.inspected_widget_id() else {
                return;
            };
            self.widget_edit(id, |widget| {
                toggle_target(
                    widget,
                    &EditTarget::Item {
                        field,
                        item,
                        col: col.clone(),
                    },
                );
            });
            return;
        }
        self.start_edit(EditTarget::Item { field, item, col });
    }

    fn inspector_toggle_field(&mut self, field: &'static Field) {
        self.commit_inspector_edit();
        let Some(id) = self.inspected_widget_id() else {
            return;
        };
        self.widget_edit(id, |widget| {
            toggle_target(widget, &EditTarget::Field(field));
        });
    }

    fn inspector_cycle_enum(&mut self, field: &'static Field, dir: i32) {
        self.commit_inspector_edit();
        let FieldType::Enum(options) = field.ty else {
            return;
        };
        if options.is_empty() {
            return;
        }
        let Some(id) = self.inspected_widget_id() else {
            return;
        };
        let current = self
            .doc
            .widget(id)
            .and_then(|w| w.text(field.key))
            .unwrap_or("");
        let idx = options
            .iter()
            .position(|o| *o == current)
            .map_or(0, |i| i as i32);
        let next = (idx + dir).rem_euclid(options.len() as i32) as usize;
        let value = options[next].to_string();
        self.widget_edit(id, |widget| {
            widget
                .props
                .insert(field.key.to_string(), PropValue::Text(value));
        });
    }

    fn inspector_list_add(&mut self, field: &'static Field) {
        self.commit_inspector_edit();
        let Some(id) = self.inspected_widget_id() else {
            return;
        };
        let item = self
            .doc
            .widget(id)
            .map(|widget| default_item(widget, field))
            .unwrap_or(PropValue::Text("item".to_string()));
        self.widget_edit(id, |widget| {
            let Some(PropValue::List(items)) = widget.props.get_mut(field.key) else {
                return;
            };
            items.push(item);
        });
    }

    fn inspector_list_delete(&mut self, field: &'static Field, item: usize) {
        self.commit_inspector_edit();
        let Some(id) = self.inspected_widget_id() else {
            return;
        };
        self.widget_edit(id, |widget| {
            let Some(PropValue::List(items)) = widget.props.get_mut(field.key) else {
                return;
            };
            if item < items.len() {
                items.remove(item);
            }
        });
        self.inspector.focus = None;
    }

    fn inspector_cycle_role(&mut self, role: &str, dir: i32) {
        self.commit_inspector_edit();
        let Some(id) = self.inspected_widget_id() else {
            return;
        };
        let names = theme::paint_names();
        if names.is_empty() {
            return;
        }
        let current = self
            .doc
            .widget(id)
            .map(|w| {
                let style = self.style_source().for_widget(w);
                widgets::role_name_in(w, style, role)
            })
            .unwrap_or_else(|| "foreground".to_string());
        let idx = names
            .iter()
            .position(|n| *n == current)
            .map_or(0, |i| i as i32);
        let next = (idx + dir).rem_euclid(names.len() as i32) as usize;
        let name = names[next].clone();
        self.widget_edit(id, |widget| {
            if role == "text" {
                // A legacy `fg` prop pins body text; migrate it into the
                // instance role so this edit takes effect.
                widget.props.remove("fg");
            }
            widget.roles.insert(role.to_string(), name);
        });
    }

    fn inspector_reset_role(&mut self, role: &str) {
        self.commit_inspector_edit();
        let Some(id) = self.inspected_widget_id() else {
            return;
        };
        self.widget_edit(id, |widget| {
            widget.roles.remove(role);
            if role == "text" {
                // Reset means "use the style again", legacy ink included.
                widget.props.remove("fg");
            }
        });
    }

    /// Enter (or a click) on the focused row.
    pub fn inspector_activate(&mut self) {
        let Some(row) = self.inspector.focus.clone() else {
            return;
        };
        self.inspector_activate_row(row, false, false);
    }

    fn inspector_activate_row(&mut self, row: InspRow, right: bool, delete: bool) {
        if delete {
            if let InspRow::ListItem { field, item } = row {
                self.inspector_list_delete(field, item);
            }
            return;
        }
        match &row {
            InspRow::Field(field) => match field.ty {
                FieldType::Bool => self.inspector_toggle_field(field),
                FieldType::Enum(_) => {
                    self.inspector_cycle_enum(field, if right { -1 } else { 1 });
                }
                FieldType::Text | FieldType::Int { .. } => {
                    if !right {
                        self.start_edit(EditTarget::Field(field));
                    }
                }
                FieldType::List(_) => {}
            },
            InspRow::ListHeader(field) => {
                if !right {
                    let key = field.key.to_string();
                    if !self.inspector.expanded.remove(&key) {
                        self.inspector.expanded.insert(key);
                    }
                }
            }
            InspRow::ListItem { field, item } => {
                if right {
                    return;
                }
                let Some(widget) = self.inspected_widget() else {
                    return;
                };
                let cols = item_cols(widget, field, *item);
                let (col, toggle) = match cols.first() {
                    Some((key, ty)) => (Some(key.clone()), *ty == ColType::Bool),
                    None => (None, false),
                };
                self.inspector_activate_item(field, *item, col, toggle);
            }
            InspRow::ListAdd(field) => {
                if !right {
                    self.inspector_list_add(field);
                }
            }
            InspRow::Role(role) => {
                if right {
                    self.inspector_reset_role(role);
                } else {
                    self.inspector_cycle_role(role, 1);
                }
            }
            InspRow::Slot(name) => {
                if !right {
                    self.start_edit(EditTarget::Slot(name.clone()));
                }
            }
            InspRow::Kind | InspRow::RolesHeader => {}
            InspRow::Style => {
                let Some(id) = self.inspected_widget_id() else {
                    return;
                };
                self.cycle_instance_style(id, if right { -1 } else { 1 });
            }
        }
    }

    /// Mouse click on an inspector row. `delete` is the per-row remove
    /// affordance; `right` cycles enums/colours backwards or resets a role.
    pub fn inspector_click(&mut self, row: InspRow, right: bool, delete: bool) {
        self.commit_inspector_edit();
        self.inspector.focus = Some(row.clone());
        self.inspector_activate_row(row, right, delete);
    }

    /// Commit a live edit when the pointer leaves the inspector panel.
    pub fn inspector_blur_outside(&mut self, inside: bool) {
        if !inside {
            self.commit_inspector_edit();
        }
    }
}
