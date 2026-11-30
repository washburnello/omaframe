//! Skins and styles: glyph slots and colour roles.
//!
//! A [`Skin`] is the glyph set one kind draws with (frame corners per border
//! style, check marks, bar fills, tree branches, scrollbar parts, …) plus a
//! role map that can retheme individual roles. A [`Style`] names a skin per
//! kind and a style-wide role map. Resolution is: instance `roles` → skin
//! roles → style roles → kind default roles → `foreground`.
//!
//! The built-in `omarchy` style keeps the historic glyphs and colours them
//! like a real Omarchy-era TUI: muted borders, accent titles, accent
//! selection bars. W-C loads more styles from `~/.config/omaframe/styles/`
//! into the same shape.

use std::collections::BTreeMap;
use std::sync::OnceLock;

use serde::{Deserialize, Serialize};

/// One kind's glyph slots and role overrides. Missing glyphs fall back to
/// [`default_glyph`]; missing roles fall back to the style map.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Skin {
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub glyphs: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub roles: BTreeMap<String, String>,
}

impl Skin {
    /// Glyph for a slot, or the built-in fallback.
    pub fn glyph<'a>(&'a self, slot: &str) -> &'a str {
        self.glyphs
            .get(slot)
            .map(String::as_str)
            .unwrap_or_else(|| default_glyph(slot))
    }

    pub fn role(&self, role: &str) -> Option<&str> {
        self.roles.get(role).map(String::as_str)
    }

    fn from_pairs(pairs: &[(&str, &str)]) -> Self {
        Self {
            glyphs: pairs
                .iter()
                .map(|(k, v)| ((*k).to_string(), (*v).to_string()))
                .collect(),
            roles: BTreeMap::new(),
        }
    }
}

/// A named style: one skin per kind, style-wide roles, and the freeform
/// widgets the style owns.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Style {
    pub name: String,
    pub skins: BTreeMap<String, Skin>,
    pub roles: BTreeMap<String, String>,
    pub widgets: BTreeMap<String, super::freeform::FreeformDef>,
}

impl Style {
    pub fn skin(&self, kind: &str) -> Option<&Skin> {
        self.skins.get(kind)
    }

    pub fn role(&self, role: &str) -> Option<&str> {
        self.roles.get(role).map(String::as_str)
    }

    /// Freeform widget named by a `custom:<name>` kind.
    pub fn freeform(&self, kind: &str) -> Option<&super::freeform::FreeformDef> {
        let name = super::freeform::name_of(kind)?;
        self.widgets.get(name)
    }
}

/// The style the app and exporters use unless a caller passes another.
pub fn default_style() -> &'static Style {
    static STYLE: OnceLock<Style> = OnceLock::new();
    STYLE.get_or_init(builtin_omarchy)
}

/// Kinds a style carries a skin for. Unknown kinds fall back to glyph
/// defaults and the style-wide role map.
pub const STYLE_KINDS: &[&str] = &[
    "window",
    "dialog",
    "tabs",
    "group",
    "list",
    "table",
    "tree",
    "menu",
    "menubar",
    "statusbar",
    "keyhints",
    "breadcrumb",
    "input",
    "button",
    "checkbox",
    "radio",
    "toggle",
    "dropdown",
    "slider",
    "progress",
    "sparkline",
    "spinner",
    "scrollbar",
    "divider",
];

/// Built-in `omarchy` style.
pub fn builtin_omarchy() -> Style {
    let base = Skin::from_pairs(OMARCHY_GLYPHS);
    let mut skins = BTreeMap::new();
    for kind in STYLE_KINDS {
        skins.insert((*kind).to_string(), base.clone());
    }
    let mut roles = BTreeMap::new();
    for (role, theme) in OMARCHY_ROLES {
        roles.insert((*role).to_string(), (*theme).to_string());
    }
    Style {
        name: "omarchy".to_string(),
        skins,
        roles,
        widgets: BTreeMap::new(),
    }
}

/// Muted borders, accent titles, accent selection bars.
const OMARCHY_ROLES: &[(&str, &str)] = &[
    ("border", "dark_foreground"),
    ("title", "accent"),
    ("text", "foreground"),
    ("dim", "dark_foreground"),
    ("accent", "accent"),
    ("selected_fg", "background"),
    ("selected_bg", "accent"),
    ("ok", "green"),
    ("warn", "yellow"),
    ("err", "red"),
    ("separator", "selection"),
    ("fill", "accent"),
    ("empty", "lighter_background"),
    ("thumb", "light_foreground"),
    ("track", "selection"),
    ("cursor", "accent"),
    ("placeholder", "dark_foreground"),
    ("hotkey", "red"),
    ("mode_fg", "background"),
    ("mode_bg", "accent"),
    ("bar_bg", "lighter_background"),
    ("close", "dark_foreground"),
    ("header", "light_foreground"),
];

const OMARCHY_GLYPHS: &[(&str, &str)] = &[
    // Borders, per style.
    ("border.rounded.tl", "╭"),
    ("border.rounded.tr", "╮"),
    ("border.rounded.bl", "╰"),
    ("border.rounded.br", "╯"),
    ("border.light.tl", "┌"),
    ("border.light.tr", "┐"),
    ("border.light.bl", "└"),
    ("border.light.br", "┘"),
    ("border.heavy.tl", "┏"),
    ("border.heavy.tr", "┓"),
    ("border.heavy.bl", "┗"),
    ("border.heavy.br", "┛"),
    ("border.double.tl", "╔"),
    ("border.double.tr", "╗"),
    ("border.double.bl", "╚"),
    ("border.double.br", "╝"),
    ("border.ascii.tl", "+"),
    ("border.ascii.tr", "+"),
    ("border.ascii.bl", "+"),
    ("border.ascii.br", "+"),
    ("border.rounded.h", "─"),
    ("border.rounded.v", "│"),
    ("border.rounded.tee_l", "├"),
    ("border.rounded.tee_r", "┤"),
    ("border.rounded.cross", "┼"),
    ("border.light.h", "─"),
    ("border.light.v", "│"),
    ("border.light.tee_l", "├"),
    ("border.light.tee_r", "┤"),
    ("border.light.cross", "┼"),
    ("border.heavy.h", "━"),
    ("border.heavy.v", "┃"),
    ("border.heavy.tee_l", "┣"),
    ("border.heavy.tee_r", "┫"),
    ("border.heavy.cross", "╋"),
    ("border.double.h", "═"),
    ("border.double.v", "║"),
    ("border.double.tee_l", "╠"),
    ("border.double.tee_r", "╣"),
    ("border.double.cross", "╬"),
    ("border.ascii.h", "-"),
    ("border.ascii.v", "|"),
    ("border.ascii.tee_l", "+"),
    ("border.ascii.tee_r", "+"),
    ("border.ascii.cross", "+"),
    // Window / dialog.
    ("close.box_l", "["),
    ("close.box_r", "]"),
    ("close.mark", "X"),
    ("close.glyph", "✕"),
    // Tabs.
    ("tabs.bracket_l", "["),
    ("tabs.bracket_r", "]"),
    ("tabs.focus_l", "[>"),
    ("tabs.focus_r", "<]"),
    ("tabs.pipe", "|"),
    ("tabs.plain_pipe", "│"),
    ("tabs.active", "▎"),
    // Group.
    ("group.open", "▾"),
    ("group.closed", "▸"),
    ("group.rule", "─"),
    // Lists / tables / trees.
    ("list.marker", "▸"),
    ("list.marker_off", " "),
    ("list.more", "…"),
    ("table.vsep", "│"),
    ("table.cross", "┼"),
    ("table.rule", "─"),
    ("table.more", "…"),
    ("tree.tee", "├─"),
    ("tree.elbow", "└─"),
    ("tree.vert", "│ "),
    ("tree.space", "  "),
    ("tree.open", "▾"),
    ("tree.closed", "▸"),
    // Menus.
    ("menu.rule_l", "├"),
    ("menu.rule_r", "┤"),
    ("menu.rule", "─"),
    // Bars.
    ("menubar.sep", "  "),
    ("status.sep", "│"),
    ("keyhints.sep", "  "),
    ("keyhints.gap", " "),
    ("crumb.sep", "›"),
    ("crumb.gap", " "),
    // Controls.
    ("input.box_l", "["),
    ("input.box_r", "]"),
    ("input.box_v", "│"),
    ("input.fill", "_"),
    ("input.cursor", "_"),
    ("button.bracket_l", "["),
    ("button.bracket_r", "]"),
    ("button.focus_l", "[>"),
    ("button.focus_r", "<]"),
    ("button.rounded_l", "("),
    ("button.rounded_r", ")"),
    ("button.block", "█"),
    ("check.box_l", "["),
    ("check.box_r", "]"),
    ("check.on", "x"),
    ("check.off", " "),
    ("radio.box_l", "("),
    ("radio.box_r", ")"),
    ("radio.on", "◉"),
    ("radio.off", "○"),
    ("radio.ascii_on", "*"),
    ("radio.ascii_off", " "),
    ("toggle.box_l", "["),
    ("toggle.box_r", "]"),
    ("toggle.on_l", "●"),
    ("toggle.on_r", "○"),
    ("toggle.off_l", "○"),
    ("toggle.off_r", "●"),
    ("toggle.ascii_on", "ON"),
    ("toggle.ascii_off", "--"),
    ("dropdown.box_l", "["),
    ("dropdown.box_r", "]"),
    ("dropdown.focus_l", "[>"),
    ("dropdown.focus_r", "<]"),
    ("dropdown.closed", "▼"),
    ("dropdown.open", "▲"),
    ("slider.end_l", "["),
    ("slider.end_r", "]"),
    ("slider.track", "─"),
    ("slider.fill", "━"),
    ("slider.thumb_block", "█"),
    ("slider.thumb_circle", "●"),
    ("slider.thumb_bar", "┃"),
    ("progress.box_l", "["),
    ("progress.box_r", "]"),
    ("progress.fill", "█"),
    ("progress.empty", "░"),
    ("progress.block_fill", "█"),
    ("progress.block_empty", "░"),
    ("progress.seg_fill", "▰"),
    ("progress.seg_empty", "▱"),
    ("spark.blocks", " ▁▂▃▄▅▆▇█"),
    ("spark.braille", "⣀⣄⣤⣦⣶⣷⣿"),
    ("spinner.braille", "⠋⠙⠹⠸⠼⠴⠦⠧⠇⠏"),
    ("spinner.dots", "⣾⣽⣻⢿⡿⣟⣯⣷"),
    ("spinner.line", "-\\|/"),
    ("spinner.arc", "◜◝◞◟"),
    ("scroll.up", "▲"),
    ("scroll.down", "▼"),
    ("scroll.left", "◄"),
    ("scroll.right", "►"),
    ("scroll.thumb", "█"),
    ("scroll.track", "░"),
    ("scroll.ascii_up", "^"),
    ("scroll.ascii_down", "v"),
    ("scroll.ascii_left", "<"),
    ("scroll.ascii_right", ">"),
    ("scroll.ascii_thumb", "#"),
    ("scroll.ascii_track", "-"),
    ("divider.light", "─"),
    ("divider.heavy", "━"),
    ("divider.double", "═"),
    ("divider.ascii", "-"),
];

/// Fallback glyph for a slot. Keeps renderers panic-free when a loaded
/// style omits a slot.
pub fn default_glyph(slot: &str) -> &'static str {
    match slot {
        "border.rounded.tl" => "╭",
        "border.rounded.tr" => "╮",
        "border.rounded.bl" => "╰",
        "border.rounded.br" => "╯",
        "border.light.tl" => "┌",
        "border.light.tr" => "┐",
        "border.light.bl" => "└",
        "border.light.br" => "┘",
        "border.heavy.tl" => "┏",
        "border.heavy.tr" => "┓",
        "border.heavy.bl" => "┗",
        "border.heavy.br" => "┛",
        "border.double.tl" => "╔",
        "border.double.tr" => "╗",
        "border.double.bl" => "╚",
        "border.double.br" => "╝",
        "border.ascii.tl" | "border.ascii.tr" | "border.ascii.bl" | "border.ascii.br" => "+",
        "border.rounded.h" | "border.light.h" => "─",
        "border.rounded.v" | "border.light.v" => "│",
        "border.rounded.tee_l" | "border.light.tee_l" => "├",
        "border.rounded.tee_r" | "border.light.tee_r" => "┤",
        "border.rounded.cross" | "border.light.cross" => "┼",
        "border.heavy.h" => "━",
        "border.heavy.v" => "┃",
        "border.heavy.tee_l" => "┣",
        "border.heavy.tee_r" => "┫",
        "border.heavy.cross" => "╋",
        "border.double.h" => "═",
        "border.double.v" => "║",
        "border.double.tee_l" => "╠",
        "border.double.tee_r" => "╣",
        "border.double.cross" => "╬",
        "border.ascii.h" => "-",
        "border.ascii.v" => "|",
        "border.ascii.tee_l" | "border.ascii.tee_r" | "border.ascii.cross" => "+",
        "close.box_l" | "input.box_l" | "button.bracket_l" | "check.box_l" | "toggle.box_l"
        | "dropdown.box_l" | "progress.box_l" => "[",
        "close.box_r" | "input.box_r" | "button.bracket_r" | "check.box_r" | "toggle.box_r"
        | "dropdown.box_r" | "progress.box_r" => "]",
        "close.mark" => "X",
        "close.glyph" => "✕",
        "tabs.bracket_l" => "[",
        "tabs.bracket_r" => "]",
        "tabs.focus_l" => "[>",
        "tabs.focus_r" => "<]",
        "tabs.pipe" => "|",
        "tabs.plain_pipe" => "│",
        "tabs.active" => "▎",
        "group.open" => "▾",
        "group.closed" => "▸",
        "group.rule" => "─",
        "list.marker" => "▸",
        "list.marker_off" => " ",
        "list.more" | "table.more" => "…",
        "table.vsep" => "│",
        "table.cross" => "┼",
        "table.rule" => "─",
        "tree.tee" => "├─",
        "tree.elbow" => "└─",
        "tree.vert" => "│ ",
        "tree.space" => "  ",
        "tree.open" => "▾",
        "tree.closed" => "▸",
        "menu.rule_l" => "├",
        "menu.rule_r" => "┤",
        "menu.rule" => "─",
        "menubar.sep" | "keyhints.sep" => "  ",
        "status.sep" => "│",
        "keyhints.gap" => " ",
        "crumb.sep" => "›",
        "crumb.gap" => " ",
        "input.box_v" => "│",
        "input.fill" | "input.cursor" => "_",
        "button.focus_l" => "[>",
        "button.focus_r" => "<]",
        "button.rounded_l" => "(",
        "button.rounded_r" => ")",
        "button.block" => "█",
        "check.on" => "x",
        "check.off" => " ",
        "radio.box_l" => "(",
        "radio.box_r" => ")",
        "radio.on" => "◉",
        "radio.off" => "○",
        "radio.ascii_on" => "*",
        "radio.ascii_off" => " ",
        "toggle.on_l" => "●",
        "toggle.on_r" => "○",
        "toggle.off_l" => "○",
        "toggle.off_r" => "●",
        "toggle.ascii_on" => "ON",
        "toggle.ascii_off" => "--",
        "dropdown.focus_l" => "[>",
        "dropdown.focus_r" => "<]",
        "dropdown.closed" => "▼",
        "dropdown.open" => "▲",
        "slider.end_l" => "[",
        "slider.end_r" => "]",
        "slider.track" => "─",
        "slider.fill" => "━",
        "slider.thumb_block" => "█",
        "slider.thumb_circle" => "●",
        "slider.thumb_bar" => "┃",
        "progress.fill" | "progress.block_fill" => "█",
        "progress.empty" | "progress.block_empty" => "░",
        "progress.seg_fill" => "▰",
        "progress.seg_empty" => "▱",
        "spark.blocks" => " ▁▂▃▄▅▆▇█",
        "spark.braille" => "⣀⣄⣤⣦⣶⣷⣿",
        "spinner.braille" => "⠋⠙⠹⠸⠼⠴⠦⠧⠇⠏",
        "spinner.dots" => "⣾⣽⣻⢿⡿⣟⣯⣷",
        "spinner.line" => "-\\|/",
        "spinner.arc" => "◜◝◞◟",
        "scroll.up" => "▲",
        "scroll.down" => "▼",
        "scroll.left" => "◄",
        "scroll.right" => "►",
        "scroll.thumb" => "█",
        "scroll.track" => "░",
        "scroll.ascii_up" => "^",
        "scroll.ascii_down" => "v",
        "scroll.ascii_left" => "<",
        "scroll.ascii_right" => ">",
        "scroll.ascii_thumb" => "#",
        "scroll.ascii_track" => "-",
        "divider.light" => "─",
        "divider.heavy" => "━",
        "divider.double" => "═",
        "divider.ascii" => "-",
        _ => " ",
    }
}
