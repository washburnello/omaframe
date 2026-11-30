//! Declarative per-kind property schema: field types, defaults and the
//! normalizer that makes loaded props safe to render.
//!
//! A kind's fields are the editable surface (W-B2's inspector reads them).
//! `normalize_props` fills missing keys, replaces wrong types with the field
//! default, clamps integer ranges and applies the few legacy aliases
//! (`on` for radio, `ascii` for a style, `style` for a window border, …).
//! Unknown keys are kept and ignored.

use std::collections::BTreeMap;

use crate::model::PropValue;

/// Hard cap on one list prop. A hostile file cannot make a render walk a
/// million rows; normalizing truncates, renderers also cap by geometry.
pub const MAX_LIST: usize = 4096;

#[derive(Clone, Debug)]
pub struct Field {
    pub key: &'static str,
    pub label: &'static str,
    pub ty: FieldType,
    pub default: DefaultValue,
}

#[derive(Clone, Debug)]
pub enum FieldType {
    Text,
    Int { min: i64, max: i64 },
    Enum(&'static [&'static str]),
    Bool,
    List(ListItem),
}

#[derive(Clone, Debug)]
pub enum ListItem {
    Text,
    Int,
    Record(&'static [RecordCol]),
    /// Rows may be plain strings or named records (tables).
    TextOrRecord(&'static [RecordCol]),
}

#[derive(Clone, Debug)]
pub struct RecordCol {
    pub key: &'static str,
    pub label: &'static str,
    pub ty: ColType,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ColType {
    Text,
    Int,
    Bool,
}

#[derive(Clone, Debug)]
pub enum DefaultValue {
    Text(&'static str),
    Int(i64),
    Bool(bool),
    TextList(&'static [&'static str]),
    IntList(&'static [i64]),
    Records(&'static [&'static [(&'static str, Scalar)]]),
}

#[derive(Clone, Copy, Debug)]
pub enum Scalar {
    Text(&'static str),
    Int(i64),
    Bool(bool),
}

impl Scalar {
    fn to_prop(self) -> PropValue {
        match self {
            Self::Text(s) => PropValue::Text(s.to_string()),
            Self::Int(n) => PropValue::Int(n),
            Self::Bool(b) => PropValue::Bool(b),
        }
    }
}

impl DefaultValue {
    pub fn to_prop(&self) -> PropValue {
        match self {
            Self::Text(s) => PropValue::Text((*s).to_string()),
            Self::Int(n) => PropValue::Int(*n),
            Self::Bool(b) => PropValue::Bool(*b),
            Self::TextList(items) => PropValue::List(
                items
                    .iter()
                    .map(|s| PropValue::Text((*s).to_string()))
                    .collect(),
            ),
            Self::IntList(items) => {
                PropValue::List(items.iter().map(|n| PropValue::Int(*n)).collect())
            }
            Self::Records(rows) => PropValue::List(
                rows.iter()
                    .map(|row| {
                        let mut rec = BTreeMap::new();
                        for (key, value) in row.iter() {
                            rec.insert((*key).to_string(), value.to_prop());
                        }
                        PropValue::Record(rec)
                    })
                    .collect(),
            ),
        }
    }
}

impl FieldType {
    fn accepts(&self, value: &PropValue) -> bool {
        match self {
            Self::Text => matches!(value, PropValue::Text(_)),
            Self::Int { .. } => matches!(value, PropValue::Int(_)),
            Self::Enum(opts) => value.as_str().is_some_and(|s| opts.contains(&s)),
            Self::Bool => matches!(value, PropValue::Bool(_)),
            Self::List(item) => value
                .as_list()
                .is_some_and(|items| items.iter().all(|v| item.accepts(v))),
        }
    }
}

impl ListItem {
    fn accepts(&self, value: &PropValue) -> bool {
        match self {
            Self::Text => matches!(value, PropValue::Text(_)),
            Self::Int => matches!(value, PropValue::Int(_)),
            Self::Record(_) => matches!(value, PropValue::Record(_)),
            Self::TextOrRecord(_) => {
                matches!(value, PropValue::Text(_) | PropValue::Record(_))
            }
        }
    }
}

const fn field(
    key: &'static str,
    label: &'static str,
    ty: FieldType,
    default: DefaultValue,
) -> Field {
    Field {
        key,
        label,
        ty,
        default,
    }
}

const BORDER_STYLES: &[&str] = &["rounded", "light", "heavy", "double", "ascii"];

// ---------------------------------------------------------------------------
// Record columns
// ---------------------------------------------------------------------------

const DIALOG_BUTTON_COLS: &[RecordCol] = &[
    RecordCol {
        key: "label",
        label: "label",
        ty: ColType::Text,
    },
    RecordCol {
        key: "focused",
        label: "focused",
        ty: ColType::Bool,
    },
];

const TABLE_COL_COLS: &[RecordCol] = &[
    RecordCol {
        key: "title",
        label: "title",
        ty: ColType::Text,
    },
    RecordCol {
        key: "w",
        label: "width",
        ty: ColType::Int,
    },
    RecordCol {
        key: "align",
        label: "align",
        ty: ColType::Text,
    },
];

const TREE_ITEM_COLS: &[RecordCol] = &[
    RecordCol {
        key: "depth",
        label: "depth",
        ty: ColType::Int,
    },
    RecordCol {
        key: "label",
        label: "label",
        ty: ColType::Text,
    },
    RecordCol {
        key: "expanded",
        label: "expanded",
        ty: ColType::Bool,
    },
];

const MENU_ITEM_COLS: &[RecordCol] = &[
    RecordCol {
        key: "label",
        label: "label",
        ty: ColType::Text,
    },
    RecordCol {
        key: "hotkey",
        label: "hotkey",
        ty: ColType::Text,
    },
    RecordCol {
        key: "sep",
        label: "separator",
        ty: ColType::Bool,
    },
];

const SEGMENT_COLS: &[RecordCol] = &[
    RecordCol {
        key: "text",
        label: "text",
        ty: ColType::Text,
    },
    RecordCol {
        key: "role",
        label: "role",
        ty: ColType::Text,
    },
];

const HINT_COLS: &[RecordCol] = &[
    RecordCol {
        key: "key",
        label: "key",
        ty: ColType::Text,
    },
    RecordCol {
        key: "label",
        label: "label",
        ty: ColType::Text,
    },
];

// ---------------------------------------------------------------------------
// Defaults
// ---------------------------------------------------------------------------

const DIALOG_BUTTONS: &[&[(&str, Scalar)]] = &[
    &[
        ("label", Scalar::Text("OK")),
        ("focused", Scalar::Bool(true)),
    ],
    &[
        ("label", Scalar::Text("Cancel")),
        ("focused", Scalar::Bool(false)),
    ],
];

const TABLE_COLUMNS: &[&[(&str, Scalar)]] = &[
    &[
        ("title", Scalar::Text("Name")),
        ("w", Scalar::Int(0)),
        ("align", Scalar::Text("left")),
    ],
    &[
        ("title", Scalar::Text("Size")),
        ("w", Scalar::Int(6)),
        ("align", Scalar::Text("right")),
    ],
    &[
        ("title", Scalar::Text("Mode")),
        ("w", Scalar::Int(6)),
        ("align", Scalar::Text("left")),
    ],
];

const TABLE_ROWS: &[&[(&str, Scalar)]] = &[
    &[
        ("Name", Scalar::Text("main.rs")),
        ("Size", Scalar::Text("4.2k")),
        ("Mode", Scalar::Text("rw-")),
    ],
    &[
        ("Name", Scalar::Text("model.rs")),
        ("Size", Scalar::Text("12k")),
        ("Mode", Scalar::Text("rw-")),
    ],
    &[
        ("Name", Scalar::Text("widgets")),
        ("Size", Scalar::Text("dir")),
        ("Mode", Scalar::Text("rwx")),
    ],
    &[
        ("Name", Scalar::Text("theme.rs")),
        ("Size", Scalar::Text("6.1k")),
        ("Mode", Scalar::Text("rw-")),
    ],
];

const TREE_ITEMS: &[&[(&str, Scalar)]] = &[
    &[
        ("depth", Scalar::Int(0)),
        ("label", Scalar::Text("src")),
        ("expanded", Scalar::Bool(true)),
    ],
    &[
        ("depth", Scalar::Int(1)),
        ("label", Scalar::Text("main.rs")),
        ("expanded", Scalar::Bool(false)),
    ],
    &[
        ("depth", Scalar::Int(1)),
        ("label", Scalar::Text("widgets")),
        ("expanded", Scalar::Bool(true)),
    ],
    &[
        ("depth", Scalar::Int(2)),
        ("label", Scalar::Text("mod.rs")),
        ("expanded", Scalar::Bool(false)),
    ],
    &[
        ("depth", Scalar::Int(2)),
        ("label", Scalar::Text("skin.rs")),
        ("expanded", Scalar::Bool(false)),
    ],
];

const MENU_ITEMS: &[&[(&str, Scalar)]] = &[
    &[
        ("label", Scalar::Text("New")),
        ("hotkey", Scalar::Text("^N")),
        ("sep", Scalar::Bool(false)),
    ],
    &[
        ("label", Scalar::Text("Open")),
        ("hotkey", Scalar::Text("^O")),
        ("sep", Scalar::Bool(false)),
    ],
    &[
        ("label", Scalar::Text("Save")),
        ("hotkey", Scalar::Text("^S")),
        ("sep", Scalar::Bool(false)),
    ],
    &[
        ("label", Scalar::Text("")),
        ("hotkey", Scalar::Text("")),
        ("sep", Scalar::Bool(true)),
    ],
    &[
        ("label", Scalar::Text("Quit")),
        ("hotkey", Scalar::Text("^Q")),
        ("sep", Scalar::Bool(false)),
    ],
];

const STATUS_SEGMENTS: &[&[(&str, Scalar)]] = &[
    &[
        ("text", Scalar::Text("NORMAL")),
        ("role", Scalar::Text("mode")),
    ],
    &[
        ("text", Scalar::Text("src/model.rs")),
        ("role", Scalar::Text("text")),
    ],
    &[
        ("text", Scalar::Text("utf-8  ln 42:7")),
        ("role", Scalar::Text("dim")),
    ],
];

const KEY_HINTS: &[&[(&str, Scalar)]] = &[
    &[("key", Scalar::Text("^S")), ("label", Scalar::Text("save"))],
    &[("key", Scalar::Text("^Q")), ("label", Scalar::Text("quit"))],
    &[("key", Scalar::Text("?")), ("label", Scalar::Text("help"))],
];

// ---------------------------------------------------------------------------
// Field tables
// ---------------------------------------------------------------------------

const WINDOW_FIELDS: &[Field] = &[
    field(
        "label",
        "title",
        FieldType::Text,
        DefaultValue::Text("Title"),
    ),
    field(
        "border",
        "border",
        FieldType::Enum(BORDER_STYLES),
        DefaultValue::Text("rounded"),
    ),
    field(
        "close",
        "close",
        FieldType::Enum(&["box", "glyph", "none"]),
        DefaultValue::Text("box"),
    ),
    field("footer", "footer", FieldType::Text, DefaultValue::Text("")),
    field(
        "padding",
        "padding",
        FieldType::Int { min: 0, max: 8 },
        DefaultValue::Int(0),
    ),
];

const DIALOG_FIELDS: &[Field] = &[
    field(
        "label",
        "title",
        FieldType::Text,
        DefaultValue::Text("Dialog"),
    ),
    field(
        "message",
        "message",
        FieldType::Text,
        DefaultValue::Text("Are you sure?"),
    ),
    field(
        "border",
        "border",
        FieldType::Enum(BORDER_STYLES),
        DefaultValue::Text("rounded"),
    ),
    field(
        "buttons",
        "buttons",
        FieldType::List(ListItem::Record(DIALOG_BUTTON_COLS)),
        DefaultValue::Records(DIALOG_BUTTONS),
    ),
];

const TABS_FIELDS: &[Field] = &[
    field(
        "items",
        "tabs",
        FieldType::List(ListItem::Text),
        DefaultValue::TextList(&["Tab1", "Tab2"]),
    ),
    field(
        "active",
        "active",
        FieldType::Int { min: 0, max: 999 },
        DefaultValue::Int(0),
    ),
    field(
        "position",
        "position",
        FieldType::Enum(&["top", "bottom"]),
        DefaultValue::Text("top"),
    ),
    field(
        "separator",
        "separator",
        FieldType::Enum(&["pipe", "space", "none"]),
        DefaultValue::Text("pipe"),
    ),
    field(
        "style",
        "style",
        FieldType::Enum(&["bracket", "plain", "boxed"]),
        DefaultValue::Text("plain"),
    ),
];

const GROUP_FIELDS: &[Field] = &[
    field(
        "label",
        "label",
        FieldType::Text,
        DefaultValue::Text("Group"),
    ),
    field(
        "border",
        "border",
        FieldType::Enum(&["none", "rule", "box"]),
        DefaultValue::Text("rule"),
    ),
    field(
        "collapsed",
        "collapsed",
        FieldType::Bool,
        DefaultValue::Bool(false),
    ),
];

const LIST_FIELDS: &[Field] = &[
    field(
        "items",
        "items",
        FieldType::List(ListItem::Text),
        DefaultValue::TextList(&["main.rs", "model.rs", "widgets", "theme.rs", "README.md"]),
    ),
    field(
        "selected",
        "selected",
        FieldType::Int { min: -1, max: 999 },
        DefaultValue::Int(0),
    ),
    field(
        "scroll",
        "scroll",
        FieldType::Int { min: 0, max: 999 },
        DefaultValue::Int(0),
    ),
    field(
        "marker",
        "marker",
        FieldType::Bool,
        DefaultValue::Bool(true),
    ),
    field(
        "numbered",
        "numbered",
        FieldType::Bool,
        DefaultValue::Bool(false),
    ),
];

const TABLE_FIELDS: &[Field] = &[
    field(
        "columns",
        "columns",
        FieldType::List(ListItem::Record(TABLE_COL_COLS)),
        DefaultValue::Records(TABLE_COLUMNS),
    ),
    field(
        "rows",
        "rows",
        FieldType::List(ListItem::TextOrRecord(TABLE_COL_COLS)),
        DefaultValue::Records(TABLE_ROWS),
    ),
    field(
        "col_sep",
        "cell separator",
        FieldType::Text,
        DefaultValue::Text("|"),
    ),
    field(
        "header_rule",
        "header rule",
        FieldType::Bool,
        DefaultValue::Bool(true),
    ),
    field(
        "selected",
        "selected",
        FieldType::Int { min: -1, max: 999 },
        DefaultValue::Int(0),
    ),
];

const TREE_FIELDS: &[Field] = &[
    field(
        "items",
        "items",
        FieldType::List(ListItem::Record(TREE_ITEM_COLS)),
        DefaultValue::Records(TREE_ITEMS),
    ),
    field(
        "selected",
        "selected",
        FieldType::Int { min: -1, max: 999 },
        DefaultValue::Int(0),
    ),
    field("icons", "icons", FieldType::Bool, DefaultValue::Bool(true)),
];

const MENU_FIELDS: &[Field] = &[
    field(
        "items",
        "items",
        FieldType::List(ListItem::Record(MENU_ITEM_COLS)),
        DefaultValue::Records(MENU_ITEMS),
    ),
    field(
        "selected",
        "selected",
        FieldType::Int { min: -1, max: 999 },
        DefaultValue::Int(0),
    ),
    field(
        "border",
        "border",
        FieldType::Bool,
        DefaultValue::Bool(true),
    ),
];

const MENUBAR_FIELDS: &[Field] = &[
    field(
        "items",
        "items",
        FieldType::List(ListItem::Text),
        DefaultValue::TextList(&["File", "Edit", "View", "Help"]),
    ),
    field(
        "active",
        "active",
        FieldType::Int { min: -1, max: 999 },
        DefaultValue::Int(0),
    ),
];

const STATUS_FIELDS: &[Field] = &[
    field(
        "segments",
        "segments",
        FieldType::List(ListItem::Record(SEGMENT_COLS)),
        DefaultValue::Records(STATUS_SEGMENTS),
    ),
    field(
        "separator",
        "separator",
        FieldType::Text,
        DefaultValue::Text("│"),
    ),
    field(
        "mode",
        "mode block",
        FieldType::Bool,
        DefaultValue::Bool(true),
    ),
];

const KEYHINTS_FIELDS: &[Field] = &[
    field(
        "hints",
        "hints",
        FieldType::List(ListItem::Record(HINT_COLS)),
        DefaultValue::Records(KEY_HINTS),
    ),
    field(
        "separator",
        "separator",
        FieldType::Text,
        DefaultValue::Text("  "),
    ),
    field(
        "align",
        "align",
        FieldType::Enum(&["left", "center", "right"]),
        DefaultValue::Text("left"),
    ),
];

const BREADCRUMB_FIELDS: &[Field] = &[
    field(
        "segments",
        "segments",
        FieldType::List(ListItem::Text),
        DefaultValue::TextList(&["src", "widgets", "mod.rs"]),
    ),
    field(
        "active",
        "active",
        FieldType::Int { min: -1, max: 999 },
        DefaultValue::Int(2),
    ),
    field(
        "separator",
        "separator",
        FieldType::Text,
        DefaultValue::Text("›"),
    ),
];

const INPUT_FIELDS: &[Field] = &[
    field("value", "value", FieldType::Text, DefaultValue::Text("")),
    field(
        "placeholder",
        "placeholder",
        FieldType::Text,
        DefaultValue::Text(""),
    ),
    field(
        "cursor",
        "cursor",
        FieldType::Bool,
        DefaultValue::Bool(true),
    ),
    field(
        "focused",
        "focused",
        FieldType::Bool,
        DefaultValue::Bool(false),
    ),
    field(
        "style",
        "style",
        FieldType::Enum(&["bracket", "fill", "box", "plain"]),
        DefaultValue::Text("fill"),
    ),
];

const BUTTON_FIELDS: &[Field] = &[
    field("label", "label", FieldType::Text, DefaultValue::Text("OK")),
    field(
        "focused",
        "focused",
        FieldType::Bool,
        DefaultValue::Bool(false),
    ),
    field(
        "style",
        "style",
        FieldType::Enum(&["bracket", "rounded", "block", "compact"]),
        DefaultValue::Text("bracket"),
    ),
];

const CHECKBOX_FIELDS: &[Field] = &[
    field(
        "label",
        "label",
        FieldType::Text,
        DefaultValue::Text("enable"),
    ),
    field(
        "checked",
        "checked",
        FieldType::Bool,
        DefaultValue::Bool(true),
    ),
];

const RADIO_FIELDS: &[Field] = &[
    field(
        "label",
        "label",
        FieldType::Text,
        DefaultValue::Text("option"),
    ),
    field(
        "selected",
        "selected",
        FieldType::Bool,
        DefaultValue::Bool(true),
    ),
    field(
        "style",
        "style",
        FieldType::Enum(&["unicode", "ascii"]),
        DefaultValue::Text("unicode"),
    ),
];

const TOGGLE_FIELDS: &[Field] = &[
    field("label", "label", FieldType::Text, DefaultValue::Text("")),
    field("on", "on", FieldType::Bool, DefaultValue::Bool(true)),
    field(
        "style",
        "style",
        FieldType::Enum(&["unicode", "ascii"]),
        DefaultValue::Text("unicode"),
    ),
];

const DROPDOWN_FIELDS: &[Field] = &[
    field(
        "value",
        "value",
        FieldType::Text,
        DefaultValue::Text("option"),
    ),
    field("open", "open", FieldType::Bool, DefaultValue::Bool(false)),
    field(
        "focused",
        "focused",
        FieldType::Bool,
        DefaultValue::Bool(false),
    ),
];

const SLIDER_FIELDS: &[Field] = &[
    field(
        "value",
        "value",
        FieldType::Int { min: 0, max: 100 },
        DefaultValue::Int(50),
    ),
    field(
        "thumb",
        "thumb",
        FieldType::Enum(&["block", "circle", "bar"]),
        DefaultValue::Text("circle"),
    ),
    field("ends", "ends", FieldType::Bool, DefaultValue::Bool(true)),
];

const PROGRESS_FIELDS: &[Field] = &[
    field(
        "value",
        "value",
        FieldType::Int { min: 0, max: 100 },
        DefaultValue::Int(50),
    ),
    field(
        "label",
        "label",
        FieldType::Enum(&["none", "percent", "inline"]),
        DefaultValue::Text("inline"),
    ),
    field(
        "style",
        "style",
        FieldType::Enum(&["bar", "block", "segmented"]),
        DefaultValue::Text("bar"),
    ),
    field("text", "text", FieldType::Text, DefaultValue::Text("")),
];

const SPARKLINE_FIELDS: &[Field] = &[
    field(
        "values",
        "values",
        FieldType::List(ListItem::Int),
        DefaultValue::IntList(&[2, 5, 3, 7, 4, 8, 6, 9, 5, 7]),
    ),
    field(
        "style",
        "style",
        FieldType::Enum(&["blocks", "braille"]),
        DefaultValue::Text("blocks"),
    ),
];

const SPINNER_FIELDS: &[Field] = &[
    field(
        "preset",
        "preset",
        FieldType::Enum(&["braille", "dots", "line", "arc"]),
        DefaultValue::Text("braille"),
    ),
    field(
        "frame",
        "frame",
        FieldType::Int { min: 0, max: 999 },
        DefaultValue::Int(0),
    ),
    field("label", "label", FieldType::Text, DefaultValue::Text("")),
];

const SCROLLBAR_FIELDS: &[Field] = &[
    field(
        "axis",
        "axis",
        FieldType::Enum(&["vertical", "horizontal"]),
        DefaultValue::Text("vertical"),
    ),
    field(
        "thumb_pos",
        "thumb position",
        FieldType::Int { min: 0, max: 100 },
        DefaultValue::Int(0),
    ),
    field(
        "thumb_len",
        "thumb length",
        FieldType::Int { min: 1, max: 100 },
        DefaultValue::Int(20),
    ),
    field(
        "style",
        "style",
        FieldType::Enum(&["unicode", "ascii"]),
        DefaultValue::Text("unicode"),
    ),
];

const DIVIDER_FIELDS: &[Field] = &[
    field(
        "orientation",
        "orientation",
        FieldType::Enum(&["horizontal", "vertical"]),
        DefaultValue::Text("horizontal"),
    ),
    field(
        "style",
        "style",
        FieldType::Enum(&["light", "heavy", "double", "ascii"]),
        DefaultValue::Text("light"),
    ),
    field("label", "label", FieldType::Text, DefaultValue::Text("")),
];

/// Editable fields for one kind (empty for unknown kinds).
pub fn fields(kind: &str) -> &'static [Field] {
    match kind {
        "window" => WINDOW_FIELDS,
        "dialog" => DIALOG_FIELDS,
        "tabs" => TABS_FIELDS,
        "group" => GROUP_FIELDS,
        "list" => LIST_FIELDS,
        "table" => TABLE_FIELDS,
        "tree" => TREE_FIELDS,
        "menu" => MENU_FIELDS,
        "menubar" => MENUBAR_FIELDS,
        "statusbar" => STATUS_FIELDS,
        "keyhints" => KEYHINTS_FIELDS,
        "breadcrumb" => BREADCRUMB_FIELDS,
        "input" => INPUT_FIELDS,
        "button" => BUTTON_FIELDS,
        "checkbox" => CHECKBOX_FIELDS,
        "radio" => RADIO_FIELDS,
        "toggle" => TOGGLE_FIELDS,
        "dropdown" => DROPDOWN_FIELDS,
        "slider" => SLIDER_FIELDS,
        "progress" => PROGRESS_FIELDS,
        "sparkline" => SPARKLINE_FIELDS,
        "spinner" => SPINNER_FIELDS,
        "scrollbar" => SCROLLBAR_FIELDS,
        "divider" => DIVIDER_FIELDS,
        _ => &[],
    }
}

/// Field default as a concrete prop value.
pub fn default_for(kind: &str, key: &str) -> Option<PropValue> {
    fields(kind)
        .iter()
        .find(|f| f.key == key)
        .map(|f| f.default.to_prop())
}

/// Default props for a kind: every schema field at its default.
pub fn default_props(kind: &str) -> BTreeMap<String, PropValue> {
    fields(kind)
        .iter()
        .map(|f| (f.key.to_string(), f.default.to_prop()))
        .collect()
}

fn set_text(props: &mut BTreeMap<String, PropValue>, key: &str, value: &str) {
    props.insert(key.to_string(), PropValue::Text(value.to_string()));
}

fn text<'a>(props: &'a BTreeMap<String, PropValue>, key: &str) -> Option<&'a str> {
    props.get(key).and_then(PropValue::as_str)
}

fn flag(props: &BTreeMap<String, PropValue>, key: &str) -> Option<bool> {
    props.get(key).and_then(PropValue::as_bool)
}

/// Translate legacy state words into the current field names before the
/// type check runs. Values that do not apply are left alone (unknown props
/// are kept).
fn aliases(kind: &str, props: &mut BTreeMap<String, PropValue>) {
    match kind {
        "radio" => {
            if let Some(on) = flag(props, "on") {
                props.insert("selected".to_string(), PropValue::Bool(on));
            }
            if flag(props, "ascii") == Some(true) {
                set_text(props, "style", "ascii");
            }
        }
        "toggle" => {
            if flag(props, "ascii") == Some(true) {
                set_text(props, "style", "ascii");
            }
        }
        "input" => {
            if !props.contains_key("value") && text(props, "style") == Some("typing") {
                let label = text(props, "label").unwrap_or("").to_string();
                set_text(props, "value", &label);
            }
        }
        "dropdown" => {
            if !props.contains_key("value") {
                if let Some(label) = text(props, "label") {
                    let label = label.to_string();
                    set_text(props, "value", &label);
                }
            }
        }
        "progress" => {
            if !props.contains_key("value") {
                if let Some(label) = text(props, "label") {
                    let n = label.trim_end_matches('%').trim().parse::<i64>().ok();
                    if let Some(n) = n {
                        props.insert("value".to_string(), PropValue::Int(n));
                    }
                }
            }
        }
        "scrollbar" => {
            if let Some(style) = text(props, "style").map(str::to_string) {
                if style.contains("horizontal") {
                    set_text(props, "axis", "horizontal");
                }
                if style.contains("ascii") {
                    set_text(props, "style", "ascii");
                } else if style.contains("vertical") || style.contains("horizontal") {
                    set_text(props, "style", "unicode");
                }
            }
        }
        "window" => {
            if !props.contains_key("border") {
                if let Some(style) = text(props, "style").map(str::to_string) {
                    set_text(props, "border", &style);
                    props.remove("style");
                }
            }
        }
        "tabs" if !props.contains_key("items") => {
            if let Some(label) = text(props, "label").filter(|l| !l.is_empty()) {
                let label = label.to_string();
                props.insert(
                    "items".to_string(),
                    PropValue::List(vec![
                        PropValue::Text(label),
                        PropValue::Text("Tab2".to_string()),
                    ]),
                );
            }
        }
        _ => {}
    }
}

/// Validate and default one instance's props in place.
pub fn normalize_props(kind: &str, props: &mut BTreeMap<String, PropValue>) {
    aliases(kind, props);
    for f in fields(kind) {
        let ok = props.get(f.key).is_some_and(|v| f.ty.accepts(v));
        if !ok {
            props.insert(f.key.to_string(), f.default.to_prop());
            continue;
        }
        match f.ty {
            FieldType::Int { min, max } => {
                if let Some(PropValue::Int(n)) = props.get_mut(f.key) {
                    *n = (*n).clamp(min, max);
                }
            }
            FieldType::List(_) => {
                if let Some(PropValue::List(items)) = props.get_mut(f.key) {
                    items.truncate(MAX_LIST);
                }
            }
            _ => {}
        }
    }
    // Ink props are optional: absent `fg` means the kind's `text` role (and
    // then the style's) chooses the ink; absent `bg` means transparent.
    // Migrated v1/v2 widgets pin both explicitly and keep their old look.
    match props.get("fg") {
        Some(PropValue::Text(name)) if !name.is_empty() => {}
        _ => {
            props.remove("fg");
        }
    }
    match props.get("bg") {
        Some(PropValue::Text(name)) if !name.is_empty() => {}
        _ => {
            props.remove("bg");
        }
    }
}
