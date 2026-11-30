//! Tools rail: the `Tool`/`Toggle`/`PickerRow`/`LayerHit` enums, paint pots,
//! outline styles and the tool-switching entry points on `App`.

use omaframe::draw;
use omaframe::theme;

use super::*;

/// Cycle light → heavy → double → rounded → ascii (`L` key).
pub fn box_style_next(s: draw::BoxStyle) -> draw::BoxStyle {
    match s {
        draw::BoxStyle::Light => draw::BoxStyle::Heavy,
        draw::BoxStyle::Heavy => draw::BoxStyle::Double,
        draw::BoxStyle::Double => draw::BoxStyle::Rounded,
        draw::BoxStyle::Rounded => draw::BoxStyle::Ascii,
        draw::BoxStyle::Ascii => draw::BoxStyle::Light,
    }
}

/// Short label for the status bar.
pub fn box_style_label(s: draw::BoxStyle) -> &'static str {
    match s {
        draw::BoxStyle::Light => "light",
        draw::BoxStyle::Heavy => "heavy",
        draw::BoxStyle::Double => "double",
        draw::BoxStyle::Rounded => "rounded",
        draw::BoxStyle::Ascii => "ascii",
    }
}

// ---------------------------------------------------------------------------
// Palette data
// ---------------------------------------------------------------------------

// ---------------------------------------------------------------------------
// Tools + App state
// ---------------------------------------------------------------------------

/// The tools on the left rail. Toggle options live in [`Toggle`]: they flip
/// paint options and never take gestures.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Tool {
    Pencil,
    Erase,
    Box,
    Line,
    Color,
    Fill,
    Dropper,
    Text,
    Select,
    Move,
    Pan,
}

impl Tool {
    pub fn label(self) -> &'static str {
        match self {
            Tool::Pencil => "pencil",
            Tool::Erase => "erase",
            Tool::Box => "box",
            Tool::Line => "line",
            Tool::Color => "color",
            Tool::Fill => "fill",
            Tool::Dropper => "dropper",
            Tool::Text => "text",
            Tool::Select => "select",
            Tool::Move => "move",
            Tool::Pan => "pan",
        }
    }

    /// Bare-key tool letter (also highlighted in the tools rail).
    pub fn shortcut(self) -> Option<char> {
        match self {
            Tool::Pencil => Some('p'),
            Tool::Erase => Some('e'),
            Tool::Box => Some('b'),
            Tool::Line => Some('l'),
            Tool::Color => Some('c'),
            Tool::Fill => Some('f'),
            Tool::Dropper => Some('i'),
            Tool::Text => Some('t'),
            Tool::Select => Some('s'),
            Tool::Move => Some('m'),
            Tool::Pan => Some('h'),
        }
    }

}

/// Toggleable rail options. Sharp / Round / Hollow are radio buttons over
/// the outline style: exactly one is live, and a cycled Heavy/Ascii style
/// leaves all radios off. Bold/Italic are independent toggles for Text.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Toggle {
    Sharp,
    Round,
    Hollow,
    Bold,
    Italic,
}

impl Toggle {
    pub fn label(self) -> &'static str {
        match self {
            Toggle::Sharp => "sharp",
            Toggle::Round => "round",
            Toggle::Hollow => "hollow",
            Toggle::Bold => "bold",
            Toggle::Italic => "italic",
        }
    }

    pub fn icon(self) -> &'static str {
        match self {
            Toggle::Sharp => "\u{F067}",
            Toggle::Round => "\u{F1DB}",
            Toggle::Hollow => "\u{F066}",
            Toggle::Bold => "\u{F49D}",
            Toggle::Italic => "\u{F49F}",
        }
    }

    /// Outline style this shape radio selects (`None` for the text
    /// toggles, which carry no style).
    pub fn box_style(self) -> Option<draw::BoxStyle> {
        match self {
            Toggle::Sharp => Some(draw::BoxStyle::Light),
            Toggle::Round => Some(draw::BoxStyle::Rounded),
            Toggle::Hollow => Some(draw::BoxStyle::Double),
            Toggle::Bold | Toggle::Italic => None,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum PickerRow {
    Tool(Tool),
    Toggle(Toggle),
    Sep,
}

impl PickerRow {
    /// Rail rows in display order.
    pub const ROWS: [PickerRow; 20] = [
        PickerRow::Tool(Tool::Pencil),
        PickerRow::Tool(Tool::Erase),
        PickerRow::Sep,
        PickerRow::Tool(Tool::Box),
        PickerRow::Tool(Tool::Line),
        PickerRow::Toggle(Toggle::Sharp),
        PickerRow::Toggle(Toggle::Round),
        PickerRow::Toggle(Toggle::Hollow),
        PickerRow::Sep,
        PickerRow::Tool(Tool::Color),
        PickerRow::Tool(Tool::Fill),
        PickerRow::Tool(Tool::Dropper),
        PickerRow::Sep,
        PickerRow::Tool(Tool::Text),
        PickerRow::Toggle(Toggle::Bold),
        PickerRow::Toggle(Toggle::Italic),
        PickerRow::Sep,
        PickerRow::Tool(Tool::Select),
        PickerRow::Tool(Tool::Move),
        PickerRow::Tool(Tool::Pan),
    ];
}

/// What a click in the Layers panel hit: the add row, a layer's eye
/// (visibility), its body (activate / rename), or the red x on the active
/// row (two-step delete).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum LayerHit {
    Add,
    Eye(usize),
    Body(usize),
    Delete(usize),
}

impl App {
    /// Live state of a rail option row (drives its radio/square indicator).
    pub fn toggle_on(&self, tg: Toggle) -> bool {
        match tg {
            Toggle::Sharp => self.box_style == draw::BoxStyle::Light,
            Toggle::Round => self.box_style == draw::BoxStyle::Rounded,
            Toggle::Hollow => self.box_style == draw::BoxStyle::Double,
            Toggle::Bold => self.bold,
            Toggle::Italic => self.italic,
        }
    }

    /// Flip a rail option row. Shape radios set the outline style and pull
    /// in Box unless Box/Line is already active; Bold/Italic flip their flags
    /// and pull in Text the same way.
    pub fn toggle_option(&mut self, tg: Toggle) {
        match tg {
            Toggle::Sharp | Toggle::Round | Toggle::Hollow => {
                if let Some(style) = tg.box_style() {
                    self.set_outline_style(style);
                }
                if !matches!(self.tool, Tool::Box | Tool::Line) {
                    self.set_tool(Tool::Box);
                }
            }
            Toggle::Bold => {
                self.toggle_bold();
                if self.tool != Tool::Text {
                    self.set_tool(Tool::Text);
                }
            }
            Toggle::Italic => {
                self.toggle_italic();
                if self.tool != Tool::Text {
                    self.set_tool(Tool::Text);
                }
            }
        }
    }

    /// Set the outline style for Box/Line; both the shape radios and the `L`
    /// style cycler route here.
    pub fn set_outline_style(&mut self, style: draw::BoxStyle) {
        self.box_style = style;
        self.set_status(format!("outline style: {}", box_style_label(style)));
    }

    pub fn toggle_bold(&mut self) {
        self.bold = !self.bold;
        self.set_status(if self.bold { "bold: on" } else { "bold: off" });
    }

    pub fn toggle_italic(&mut self) {
        self.italic = !self.italic;
        self.set_status(if self.italic {
            "italic: on"
        } else {
            "italic: off"
        });
    }

    /// Flip the Box square-lock (key `s` under the Box tool).
    pub fn toggle_square_lock(&mut self) {
        self.square_lock = !self.square_lock;
        self.set_status(if self.square_lock {
            "square lock: on"
        } else {
            "square lock: off"
        });
    }

    /// Flip the Line horizontal-first lock (key `h` under the Line tool).
    pub fn toggle_hfirst_lock(&mut self) {
        self.hfirst_lock = !self.hfirst_lock;
        self.set_status(if self.hfirst_lock {
            "h-first lock: on"
        } else {
            "h-first lock: off"
        });
    }

    pub fn cycle_box_style(&mut self) {
        self.box_style = box_style_next(self.box_style);
        self.set_status(format!("box style: {}", box_style_label(self.box_style)));
    }

    pub fn toggle_arrow(&mut self) {
        self.arrow = !self.arrow;
        self.set_status(if self.arrow {
            "arrowheads: on"
        } else {
            "arrowheads: off"
        });
    }

    pub fn toggle_preview(&mut self) {
        self.preview_dark = !self.preview_dark;
        self.doc.preview_dark = self.preview_dark;
        self.set_status(if self.preview_dark {
            "preview: dark"
        } else {
            "preview: light"
        });
    }

    /// Cycle the foreground pot through the Colors-panel theme variables (a
    /// pot holding an unlisted name resets the cycle at the first entry).
    pub fn cycle_fg(&mut self) {
        let names = theme::paint_names();
        let next = if self.fg_empty {
            0
        } else {
            names
                .iter()
                .position(|n| n == self.fg.name())
                .map(|i| (i + 1) % names.len())
                .unwrap_or(0)
        };
        self.fg_empty = false;
        self.fg = PaintColor::theme(names[next].clone());
        self.set_status(format!("fg: {}", self.fg_label()));
    }

    /// Cycle the background pot `None → each theme variable → None`.
    pub fn cycle_bg(&mut self) {
        let names = theme::paint_names();
        self.bg = match &self.bg {
            None => Some(PaintColor::theme(names[0].clone())),
            Some(cur) => names
                .iter()
                .position(|n| n == cur.name())
                .and_then(|i| names.get(i + 1))
                .map(|n| PaintColor::theme(n.clone())),
        };
        self.set_status(format!("bg: {}", self.bg_label()));
    }

    /// Set the foreground pot from a Colors-panel swatch.
    pub fn set_fg(&mut self, fg: PaintColor) {
        self.fg = fg;
        self.fg_empty = false;
        self.set_status(format!("fg: {}", self.fg_label()));
    }

    /// Left-click the colors-panel empty row: the fg pot is empty.
    pub fn set_fg_empty(&mut self) {
        self.fg_empty = true;
        self.set_status("fg: empty");
    }

    /// Set the background pot (right-click a swatch). `None` = transparent.
    pub fn set_bg(&mut self, bg: Option<PaintColor>) {
        self.bg = bg;
        self.set_status(format!("bg: {}", self.bg_label()));
    }

    /// Scroll the colors list; `total_rows` covers ANSI slots, group headers
    /// and bonus palettes (the caller computes it).
    pub fn scroll_colors(&mut self, dir: i32, total_rows: usize, visible: usize) {
        Self::scroll_rows(&mut self.colors_scroll, dir, total_rows, visible);
    }

    pub fn scroll_tools(&mut self, dir: i32, total_rows: usize, visible: usize) {
        Self::scroll_rows(&mut self.tools_scroll, dir, total_rows, visible);
    }

    /// Enter tool-picker focus (`Ctrl-T`): the next key selects a tool by its
    /// highlighted hotkey letter.
    pub fn focus_tools(&mut self) {
        // Only one focus flag is authoritative: the tool picker wins.
        self.unfocus_search();
        self.tools_focused = true;
        self.set_status("tools: press a tool letter (Esc cancels)");
    }

    pub fn unfocus_tools(&mut self) {
        self.tools_focused = false;
    }

    pub fn set_tool(&mut self, t: Tool) {
        // Any explicit selection leaves picker-focus mode and drops the
        // sticky gesture locks (they belong to their tool).
        self.tools_focused = false;
        self.square_lock = false;
        self.hfirst_lock = false;
        if self.tool == t {
            return;
        }
        // Switching away from text commits the live session.
        if self.tool == Tool::Text && self.text_start.is_some() {
            self.commit_text();
        } else if self.drawing {
            self.scratch.clear();
            self.anchor = None;
            self.drawing = false;
        }
        // Leaving the selection tools drops the selection and every entity
        // gesture; switching between Select and Move keeps it.
        let was_selection = matches!(self.tool, Tool::Select | Tool::Move);
        let is_selection = matches!(t, Tool::Select | Tool::Move);
        if was_selection && !is_selection {
            self.clear_selection_state();
        }
        // Any in-progress gesture never survives a tool switch.
        self.select_drag = None;
        self.sel_at_press = None;
        self.gesture_sel = None;
        self.pending_widget = None;
        self.tool = t;
        self.set_status(format!("tool: {}", t.label()));
    }

    /// Cycle the active tool through the rail's tool rows (`keys::NextTool`).
    pub fn cycle_tool(&mut self, dir: i32) {
        let tools: Vec<Tool> = PickerRow::ROWS
            .iter()
            .filter_map(|r| match r {
                PickerRow::Tool(t) => Some(*t),
                _ => None,
            })
            .collect();
        if tools.is_empty() {
            return;
        }
        let n = tools.len() as i32;
        let cur = tools.iter().position(|t| *t == self.tool).unwrap_or(0) as i32;
        let next = (cur + dir).rem_euclid(n) as usize;
        self.set_tool(tools[next]);
    }

    /// Swap the fg/bg pots. An empty pot stays empty on the other side
    /// (transparent bg becomes an empty fg, and the reverse).
    pub fn swap_pots(&mut self) {
        let fg = self.ink();
        let fg_empty = self.fg_empty;
        match self.bg.clone() {
            Some(bg) => {
                self.fg = bg;
                self.fg_empty = false;
            }
            None => self.fg_empty = true,
        }
        self.bg = if fg_empty { None } else { Some(fg) };
        self.set_status(format!(
            "swapped pots: fg {} bg {}",
            self.fg_label(),
            self.bg_label()
        ));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::test_support::*;

    #[test]
    fn theme_pots_cycle_set_and_label() {
        let mut app = App::new(test_doc(), None);
        let names = theme::paint_names();
        assert_eq!(app.fg, PaintColor::theme("foreground"));
        assert_eq!(app.fg_label(), "foreground");
        assert_eq!(app.bg, None);
        assert_eq!(app.bg_label(), "-");

        // fg steps to the next panel name and a full lap returns.
        let cur = names.iter().position(|n| n == "foreground").unwrap();
        app.cycle_fg();
        assert_eq!(app.fg, PaintColor::theme(names[(cur + 1) % names.len()].clone()));
        for _ in 1..names.len() {
            app.cycle_fg();
        }
        assert_eq!(app.fg, PaintColor::theme("foreground"));
        // An unlisted or empty pot restarts the cycle at the first name.
        app.set_fg(PaintColor::theme("nonsense"));
        app.cycle_fg();
        assert_eq!(app.fg, PaintColor::theme(names[0].clone()));
        app.set_fg_empty();
        app.cycle_fg();
        assert!(!app.fg_empty);
        assert_eq!(app.fg, PaintColor::theme(names[0].clone()));

        // bg walks the same list, then goes transparent again.
        app.cycle_bg();
        assert_eq!(app.bg, Some(PaintColor::theme(names[0].clone())));
        for name in &names[1..] {
            app.cycle_bg();
            assert_eq!(app.bg, Some(PaintColor::theme(name.clone())));
        }
        assert_ne!(app.bg_label(), "-");
        app.cycle_bg();
        assert_eq!(app.bg, None);
        assert_eq!(app.bg_label(), "-");

        // Pots hold theme names; labels are the bare names.
        app.set_fg(PaintColor::theme("red"));
        app.set_bg(Some(PaintColor::theme("blue")));
        assert_eq!(app.fg, PaintColor::theme("red"));
        assert_eq!(app.bg, Some(PaintColor::theme("blue")));
        assert_eq!(app.fg_label(), "red");
        assert_eq!(app.bg_label(), "blue");
    }
}
