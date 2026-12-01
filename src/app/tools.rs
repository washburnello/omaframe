//! Tools rail: the `Tool`/`Toggle`/`PickerRow` enums, paint pots, outline
//! styles and the tool-switching entry points on `App`.

use omaframe::draw;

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

}

/// Toggleable rail options. Sharp / Round / Hollow are radio buttons over
/// the outline style: exactly one is live, and a cycled Heavy/Ascii style
/// leaves all radios off. The shape/characters pairs are radios over how the
/// Box and Line tools draw (`shape` creates an object, `characters` is the
/// raster path), `oval` makes the Box tool draw ovals, and Bold/Italic are
/// independent toggles for Text.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Toggle {
    BoxShape,
    BoxChars,
    Oval,
    LineShape,
    LineChars,
    Sharp,
    Round,
    Hollow,
    Bold,
    Italic,
}

impl Toggle {
    pub fn label(self) -> &'static str {
        match self {
            Toggle::BoxShape => "box shape",
            Toggle::BoxChars => "box chars",
            Toggle::Oval => "oval",
            Toggle::LineShape => "line shape",
            Toggle::LineChars => "line chars",
            Toggle::Sharp => "sharp",
            Toggle::Round => "round",
            Toggle::Hollow => "hollow",
            Toggle::Bold => "bold",
            Toggle::Italic => "italic",
        }
    }

    pub fn icon(self) -> &'static str {
        match self {
            Toggle::BoxShape => "\u{F096}",
            Toggle::BoxChars => "\u{F040}",
            Toggle::Oval => "O",
            Toggle::LineShape => "\u{EF0F}",
            Toggle::LineChars => "\u{F040}",
            Toggle::Sharp => "\u{F067}",
            Toggle::Round => "\u{F1DB}",
            Toggle::Hollow => "\u{F066}",
            Toggle::Bold => "\u{F49D}",
            Toggle::Italic => "\u{F49F}",
        }
    }

    /// Outline style this shape radio selects (`None` for the text and mode
    /// toggles, which carry no style).
    pub fn box_style(self) -> Option<draw::BoxStyle> {
        match self {
            Toggle::Sharp => Some(draw::BoxStyle::Light),
            Toggle::Round => Some(draw::BoxStyle::Rounded),
            Toggle::Hollow => Some(draw::BoxStyle::Double),
            _ => None,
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
    pub const ROWS: [PickerRow; 25] = [
        PickerRow::Tool(Tool::Pencil),
        PickerRow::Tool(Tool::Erase),
        PickerRow::Sep,
        PickerRow::Tool(Tool::Box),
        PickerRow::Toggle(Toggle::BoxShape),
        PickerRow::Toggle(Toggle::BoxChars),
        PickerRow::Toggle(Toggle::Oval),
        PickerRow::Tool(Tool::Line),
        PickerRow::Toggle(Toggle::LineShape),
        PickerRow::Toggle(Toggle::LineChars),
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

impl App {
    /// Live state of a rail option row (drives its radio/square indicator).
    pub fn toggle_on(&self, tg: Toggle) -> bool {
        match tg {
            Toggle::BoxShape => self.box_shapes,
            Toggle::BoxChars => !self.box_shapes,
            Toggle::Oval => self.oval,
            Toggle::LineShape => self.line_shapes,
            Toggle::LineChars => !self.line_shapes,
            Toggle::Sharp => self.box_style == draw::BoxStyle::Light,
            Toggle::Round => self.box_style == draw::BoxStyle::Rounded,
            Toggle::Hollow => self.box_style == draw::BoxStyle::Double,
            Toggle::Bold => self.bold,
            Toggle::Italic => self.italic,
        }
    }

    /// Flip a rail option row. Shape radios set the outline style and pull
    /// in Box unless Box/Line is already active; the mode pairs pick the
    /// drawing kind and pull their tool in; Bold/Italic flip their flags and
    /// pull in Text the same way.
    pub fn toggle_option(&mut self, tg: Toggle) {
        match tg {
            Toggle::BoxShape => {
                self.set_box_shapes(true);
                self.set_tool(Tool::Box);
            }
            Toggle::BoxChars => {
                self.set_box_shapes(false);
                self.set_tool(Tool::Box);
            }
            Toggle::Oval => {
                self.oval = !self.oval;
                self.set_box_shapes(true);
                self.set_tool(Tool::Box);
                self.set_status(if self.oval {
                    "box tool · ovals"
                } else {
                    "box tool · rectangles"
                });
            }
            Toggle::LineShape => {
                self.set_line_shapes(true);
                self.set_tool(Tool::Line);
            }
            Toggle::LineChars => {
                self.set_line_shapes(false);
                self.set_tool(Tool::Line);
            }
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

    /// Box tool mode: object shapes vs raster characters.
    pub fn set_box_shapes(&mut self, shapes: bool) {
        self.box_shapes = shapes;
        self.set_status(if shapes {
            "box tool · shape objects"
        } else {
            "box tool · characters"
        });
    }

    /// Line tool mode: object shapes vs raster characters.
    pub fn set_line_shapes(&mut self, shapes: bool) {
        self.line_shapes = shapes;
        self.set_status(if shapes {
            "line tool · shape objects"
        } else {
            "line tool · characters"
        });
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

    pub fn set_tool(&mut self, t: Tool) {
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
        // A cell selection and an object selection never share a tool.
        if matches!(
            (self.tool, t),
            (Tool::Select, Tool::Move) | (Tool::Move, Tool::Select)
        ) {
            self.clear_selection_state();
        }
        // The selection survives a tool switch; only an in-progress gesture
        // never does.
        self.select_drag = None;
        self.marquee = None;
        self.gesture_sel = Sel::None;
        self.pending_widget = None;
        self.tool = t;
        self.refresh_hover();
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
            "swapped pots · fg {} · bg {}",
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
    fn theme_pots_set_and_label() {
        let mut app = App::new(test_doc(), None);
        assert_eq!(app.fg, PaintColor::theme("foreground"));
        assert_eq!(app.fg_label(), "foreground");
        assert_eq!(app.bg, None);
        assert_eq!(app.bg_label(), "-");

        // Pots hold theme names; labels are the bare names.
        app.set_fg(PaintColor::theme("red"));
        app.set_bg(Some(PaintColor::theme("blue")));
        assert_eq!(app.fg, PaintColor::theme("red"));
        assert_eq!(app.bg, Some(PaintColor::theme("blue")));
        assert_eq!(app.fg_label(), "red");
        assert_eq!(app.bg_label(), "blue");

        app.set_fg_empty();
        assert_eq!(app.fg_label(), "empty");
        assert_eq!(app.ink(), PaintColor::theme("foreground"));
        app.set_bg(None);
        assert_eq!(app.bg_label(), "-");
    }

}
