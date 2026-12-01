//! User options, toggled from the Settings overlay and persisted to the
//! config dir. Unknown file keys are ignored (forward-compatible).

/// User options, toggled from the Settings overlay and persisted to the
/// config dir.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Options {
    /// Ask before quitting even when the document is clean.
    pub confirm_quit: bool,
    /// Keep the palette search focused after picking a glyph.
    pub keep_search: bool,
    /// Widgets with live motion (spinner, focused input caret) animate on the
    /// canvas while editing. Off renders every widget statically.
    pub animate_widgets: bool,
    /// Panel proportions dragged by the user (permille; `0` = default): the
    /// two column widths and the box splits they share.
    pub panel_left_w: u16,
    pub panel_right_w: u16,
    pub panel_tools_h: u16,
    pub panel_palette_h: u16,
    pub panel_widgets_h: u16,
    pub panel_layers_h: u16,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            confirm_quit: false,
            keep_search: false,
            animate_widgets: true,
            panel_left_w: 0,
            panel_right_w: 0,
            panel_tools_h: 0,
            panel_palette_h: 0,
            panel_widgets_h: 0,
            panel_layers_h: 0,
        }
    }
}

/// One editable option row: stable id, label, current value string.
pub struct OptionRow {
    pub id: &'static str,
    pub label: &'static str,
    pub value: String,
}

impl Options {
    pub fn rows(&self) -> Vec<OptionRow> {
        vec![
            OptionRow { id: "confirm_quit", label: "confirm quit when clean", value: onoff(self.confirm_quit) },
            OptionRow { id: "keep_search", label: "keep search focused", value: onoff(self.keep_search) },
            OptionRow { id: "animate_widgets", label: "animate widgets", value: onoff(self.animate_widgets) },
        ]
    }

    /// Cycle the option with `id` in `dir` (+1/-1). Unknown ids are no-ops.
    pub fn cycle(&mut self, id: &str, _dir: i32) {
        match id {
            "confirm_quit" => self.confirm_quit = !self.confirm_quit,
            "keep_search" => self.keep_search = !self.keep_search,
            "animate_widgets" => self.animate_widgets = !self.animate_widgets,
            _ => {}
        }
    }

    fn to_text(&self) -> String {
        format!(
            "confirm_quit={}\nkeep_search={}\nanimate_widgets={}\npanel_left_w={}\npanel_right_w={}\npanel_tools_h={}\npanel_palette_h={}\npanel_widgets_h={}\npanel_layers_h={}\n",
            self.confirm_quit as u8,
            self.keep_search as u8,
            self.animate_widgets as u8,
            self.panel_left_w,
            self.panel_right_w,
            self.panel_tools_h,
            self.panel_palette_h,
            self.panel_widgets_h,
            self.panel_layers_h,
        )
    }

    fn from_text(s: &str) -> Self {
        let mut o = Options::default();
        for line in s.lines() {
            let Some((k, v)) = line.split_once('=') else { continue };
            let k = k.trim();
            let v = v.trim();
            let b = || matches!(v, "1" | "true" | "yes" | "on");
            let pct = || v.parse::<u16>().map(|n| n.min(1000)).unwrap_or(0);
            match k {
                "confirm_quit" => o.confirm_quit = b(),
                "keep_search" => o.keep_search = b(),
                "animate_widgets" => o.animate_widgets = b(),
                "panel_left_w" => o.panel_left_w = pct(),
                "panel_right_w" => o.panel_right_w = pct(),
                "panel_tools_h" => o.panel_tools_h = pct(),
                "panel_palette_h" => o.panel_palette_h = pct(),
                "panel_widgets_h" => o.panel_widgets_h = pct(),
                "panel_layers_h" => o.panel_layers_h = pct(),
                _ => {}
            }
        }
        o
    }

    /// The layout proportions as the pure layout takes them.
    pub fn panel_sizes(&self) -> crate::ui::PanelSizes {
        crate::ui::PanelSizes {
            left_w: self.panel_left_w,
            right_w: self.panel_right_w,
            tools: self.panel_tools_h,
            palette: self.panel_palette_h,
            widgets: self.panel_widgets_h,
            layers: self.panel_layers_h,
        }
    }

    /// Load from `~/.config/omaframe/options` (defaults when missing).
    pub fn load() -> Self {
        let Some(path) = crate::app::config_file("options") else {
            return Self::default();
        };
        match std::fs::read_to_string(path) {
            Ok(s) => Self::from_text(&s),
            Err(_) => Self::default(),
        }
    }

    /// Persist best-effort (never fails the app on IO errors).
    pub fn save(&self) {
        let Some(path) = crate::app::config_file("options") else {
            return;
        };
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let _ = std::fs::write(path, self.to_text());
    }
}

fn onoff(b: bool) -> String {
    if b { "on".to_string() } else { "off".to_string() }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn options_text_round_trips() {
        let o = Options {
            keep_search: true,
            panel_left_w: 213,
            panel_right_w: 0,
            panel_tools_h: 620,
            panel_palette_h: 410,
            panel_widgets_h: 340,
            panel_layers_h: 250,
            ..Options::default()
        };
        let t = o.to_text();
        assert_eq!(Options::from_text(&t), o);
        // Old files still load; unknown keys are ignored.
        assert_eq!(
            Options::from_text(&(t + "mouse_enabled=1\nwrap_cursor=1\nfuture_key=1\n")),
            o
        );
    }

    #[test]
    fn options_cycle_toggles() {
        let mut o = Options::default();
        o.cycle("confirm_quit", 1);
        assert!(o.confirm_quit);
        o.cycle("confirm_quit", 1);
        assert!(!o.confirm_quit);
    }
}
