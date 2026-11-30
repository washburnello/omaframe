//! Character palette: tab ids, glyph and Nerd-font catalogs, widget kind list,
//! and the palette tab/category/search/scroll state on `App`.

use omaframe::chars;

use super::*;

/// Palette tab titles, in display order.
pub const PALETTE_TABS: [&str; 4] = ["Basic", "Blocks", "Symbols", "Glyphs"];
/// Index of the Glyphs tab, the only one with the category stepper row.
pub const GLYPH_TAB: usize = 3;

/// Stable lowercase tab ids (persisted in config / per-file `paletteTab`).
pub const PALETTE_TAB_IDS: [&str; 4] = ["basic", "blocks", "symbols", "nerds"];

/// Map a stored `paletteTab` id to a tab index. Older ids alias onto the four
/// current tabs. An unknown id displays as Basic but the stored string is
/// left alone (callers only overwrite it when the user picks a tab).
pub fn palette_tab_index(id: &str) -> usize {
    let lower = id.to_ascii_lowercase();
    if let Some(i) = PALETTE_TAB_IDS.iter().position(|t| *t == lower) {
        return i;
    }
    match lower.as_str() {
        "letters" | "numbers" | "widgets" => 0,
        "outlines" | "blocks" => 1,
        "symbols" => 2,
        "nerds" => 3,
        _ => {
            eprintln!("warning: unknown paletteTab '{id}', showing Basic");
            0
        }
    }
}

/// First column of `assets/nerd.txt`, parsed once.
fn nerd_glyphs() -> &'static Vec<String> {
    static CACHE: std::sync::OnceLock<Vec<String>> = std::sync::OnceLock::new();
    CACHE.get_or_init(|| {
        const NERD_SRC: &str = include_str!("../../assets/nerd.txt");
        let mut out = Vec::new();
        for line in NERD_SRC.lines() {
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            if let Some(first) = line.split_whitespace().next() {
                out.push(first.to_string());
            }
        }
        out
    })
}

// ---------------------------------------------------------------------------
// Glyph palette
// ---------------------------------------------------------------------------

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Glyph {
    pub ch: String,
    pub name: String,
    pub category: String,
}

/// Display name of a palette character: the catalog glyph's name with
/// `_`/`-` as spaces, or the character itself when it is not catalogued.
pub fn glyph_title(ch: &str) -> String {
    all_glyphs()
        .iter()
        .find(|g| g.ch == ch)
        .map(|g| g.name.replace(['_', '-'], " "))
        .unwrap_or_else(|| ch.to_string())
}

/// Glyph category stepper order (`All` first, then alphabetical).
pub const GLYPH_CATEGORIES: [&str; 21] = [
    "All",
    "Arrows",
    "Brands",
    "Commerce",
    "Communication",
    "Culture & Faith",
    "Development",
    "Devices",
    "Editing",
    "Files & Folders",
    "Food & Drink",
    "Home",
    "Interface",
    "Media",
    "Medical",
    "Misc",
    "Nature",
    "Octicons",
    "People",
    "Travel",
    "Weather & Time",
];

/// Full glyph list parsed once. Format per line:
/// `<glyph>  <name>  <U+CODE>  <Category…>` (category runs to EOL).
pub fn all_glyphs() -> &'static Vec<Glyph> {
    static CACHE: std::sync::OnceLock<Vec<Glyph>> = std::sync::OnceLock::new();
    CACHE.get_or_init(|| {
        const SRC: &str = include_str!("../../assets/glyphs.txt");
        let mut out = Vec::new();
        for line in SRC.lines() {
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let mut parts = line.split_whitespace();
            let (Some(ch), Some(name), Some(code)) =
                (parts.next(), parts.next(), parts.next())
            else {
                continue;
            };
            if !code.starts_with('U') {
                continue;
            }
            // Category runs to end of line (`Files & Folders` has spaces).
            let category: String = parts.collect::<Vec<_>>().join(" ");
            if category.is_empty() {
                continue;
            }
            out.push(Glyph {
                ch: ch.to_string(),
                name: name.to_string(),
                category: category.to_string(),
            });
        }
        out
    })
}

/// Widget kinds listed in the Widgets panel, in display order.
pub fn widget_kinds() -> Vec<String> {
    [
        "button",
        "button-focused",
        "input",
        "dropdown",
        "radio-on",
        "radio-off",
        "checkbox-on",
        "checkbox-off",
        "toggle",
        "close",
        "scrollbar",
        "progress",
        "divider",
        "panel",
        "tabs",
    ]
    .iter()
    .map(|s| s.to_string())
    .collect()
}

/// Palette contents per tab. Tab 3 is the Nerd icon column; UI code must use
/// [`App::palette_visible`] for the category/search-filtered view.
pub fn palette_chars(tab: usize) -> Vec<String> {
    debug_assert!(
        tab < PALETTE_TABS.len(),
        "palette_chars: tab {tab} out of range, falling back to Basic"
    );
    match tab {
        0 => chars::basic_tab(),
        1 => {
            let mut out = chars::blocks_tab();
            out.extend(chars::outlines_tab());
            out
        }
        2 => chars::symbols_tab(),
        3 => nerd_glyphs().clone(),
        _ => chars::basic_tab(),
    }
}

impl App {
    pub fn cycle_palette_tab(&mut self, dir: i32) {
        let n = PALETTE_TABS.len() as i32;
        self.palette_tab = (self.palette_tab as i32 + dir).rem_euclid(n) as usize;
        self.clear_search();
        self.doc.palette_tab = PALETTE_TAB_IDS[self.palette_tab].to_string();
        self.set_status(format!("palette: {}", PALETTE_TABS[self.palette_tab]));
    }

    pub fn set_palette_tab(&mut self, idx: usize) {
        if idx < PALETTE_TABS.len() {
            self.palette_tab = idx;
            self.palette_scroll = 0;
            self.clear_search();
            self.doc.palette_tab = PALETTE_TAB_IDS[idx].to_string();
        }
    }

    /// Step the Glyphs-tab category: wraps, resets the scroll (the window
    /// would otherwise strand), and persists across tab switches since it
    /// only filters the Glyphs tab.
    pub fn step_glyph_category(&mut self, dir: i32) {
        let n = GLYPH_CATEGORIES.len() as i32;
        self.glyph_category = (self.glyph_category as i32 + dir).rem_euclid(n) as usize;
        self.palette_scroll = 0;
        self.set_status(format!("glyphs: {}", GLYPH_CATEGORIES[self.glyph_category]));
    }

    /// Category + search predicate for one glyph.
    fn glyph_matches(&self, g: &Glyph, query: &str) -> bool {
        if self.glyph_category > 0 {
            let want = GLYPH_CATEGORIES
                .get(self.glyph_category)
                .copied()
                .unwrap_or("All");
            if g.category != want {
                return false;
            }
        }
        query.is_empty()
            || g.name.to_lowercase().contains(query)
            || g.ch.to_lowercase().contains(query)
    }

    /// Glyphs passing the current category + search filters: the single
    /// source for rendering, hit-testing and scroll math.
    pub fn visible_glyphs(&self) -> Vec<Glyph> {
        let query = self.palette_search.to_lowercase();
        all_glyphs()
            .iter()
            .filter(|g| self.glyph_matches(g, &query))
            .cloned()
            .collect()
    }

    /// Items the palette grid shows for the active tab. The Glyphs tab uses
    /// the category + search filters; other tabs filter their display strings
    /// by the search query.
    pub fn palette_visible(&self) -> Vec<String> {
        if self.palette_tab == GLYPH_TAB {
            return self.visible_glyphs().into_iter().map(|g| g.ch).collect();
        }
        let items = palette_chars(self.palette_tab);
        let query = self.palette_search.to_lowercase();
        if query.is_empty() {
            return items;
        }
        items
            .into_iter()
            .filter(|s| s.to_lowercase().contains(query.as_str()))
            .collect()
    }

    /// Unfiltered item count for the active tab.
    pub fn palette_total(&self) -> usize {
        if self.palette_tab == GLYPH_TAB {
            all_glyphs().len()
        } else {
            palette_chars(self.palette_tab).len()
        }
    }

    /// `palette_visible().len()` without building the display vector.
    fn palette_visible_count(&self) -> usize {
        if self.palette_tab == GLYPH_TAB {
            let query = self.palette_search.to_lowercase();
            all_glyphs()
                .iter()
                .filter(|g| self.glyph_matches(g, &query))
                .count()
        } else {
            let query = self.palette_search.to_lowercase();
            if query.is_empty() {
                palette_chars(self.palette_tab).len()
            } else {
                palette_chars(self.palette_tab)
                    .iter()
                    .filter(|s| s.to_lowercase().contains(query.as_str()))
                    .count()
            }
        }
    }

    pub fn focus_search(&mut self) {
        self.search_focused = true;
    }

    pub fn unfocus_search(&mut self) {
        self.search_focused = false;
    }

    pub fn clear_search(&mut self) {
        self.palette_search.clear();
        self.search_focused = false;
        self.palette_scroll = 0;
    }

    pub fn push_search(&mut self, c: char) {
        if !c.is_control() {
            self.palette_search.push(c);
            self.palette_scroll = 0;
        }
    }

    pub fn pop_search(&mut self) {
        self.palette_search.pop();
        self.palette_scroll = 0;
    }

    /// Scroll the palette grid by `dir` rows. `cols`/`visible` describe the
    /// on-screen grid (row count = ceil(items / cols)); the scroll clamps so
    /// the last content row stays reachable without scrolling into the void.
    pub fn scroll_palette(&mut self, dir: i32, cols: usize, visible: usize) {
        let len = self.palette_visible_count();
        let total_rows = len.div_ceil(cols.max(1)).max(1);
        let max = total_rows.saturating_sub(visible.max(1));
        let next = self.palette_scroll as i32 + dir;
        self.palette_scroll = next.clamp(0, max as i32) as usize;
    }

    /// Palette click: load the char into the pencil (pots unchanged).
    pub fn pick_palette_char(&mut self, s: &str) {
        self.ch = s.to_string();
        if self.tool != Tool::Pencil {
            self.clear_selection_state();
            // Route through the tool switch so a live text session commits.
            self.set_tool(Tool::Pencil);
        }
        if !self.options.keep_search {
            self.unfocus_search();
        }
        self.set_status(format!(
            "ch '{s}' fg {} tab {}",
            self.fg_label(),
            PALETTE_TABS[self.palette_tab]
        ));
    }

    /// Step the pencil character through the current palette view.
    pub fn cycle_pencil_char(&mut self, dir: i32) {
        let items = self.palette_visible();
        if items.is_empty() {
            return;
        }
        let cur = items.iter().position(|s| s == &self.ch).unwrap_or(0) as i32;
        let n = items.len() as i32;
        let next = (cur + dir).rem_euclid(n) as usize;
        self.ch = items[next].clone();
        self.set_status(format!("ch '{}'", self.ch));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::test_support::*;

    #[test]
    fn move_cursor_multi_step_and_palette_scroll_count_agrees() {
        let mut app = App::new(test_doc(), None);
        app.cursor = (0, 0);
        app.move_cursor(5, 3);
        assert_eq!(app.cursor, (5, 3));
        app.move_cursor(-2, -1);
        assert_eq!(app.cursor, (3, 2));
        app.move_cursor(0, 10);
        assert_eq!(app.cursor, (3, 12));

        app.set_palette_tab(0);
        app.palette_search.clear();
        assert_eq!(app.palette_visible_count(), app.palette_visible().len());
        app.palette_search = "a".to_string();
        assert_eq!(app.palette_visible_count(), app.palette_visible().len());
        app.set_palette_tab(3);
        app.palette_search.clear();
        assert_eq!(app.palette_visible_count(), app.palette_visible().len());
        app.palette_search = "arrow".to_string();
        assert_eq!(app.palette_visible_count(), app.palette_visible().len());
        app.palette_search.clear();
        app.scroll_palette(9999, 8, 4);
        app.scroll_palette(-9999, 8, 4);
        assert_eq!(app.palette_scroll, 0);
    }

    #[test]
    fn palette_tabs_cycle_and_wrap() {
        let mut app = App::new(test_doc(), None);
        assert_eq!(app.palette_tab, 1);
        app.cycle_palette_tab(1);
        assert_eq!(app.palette_tab, 2);
        app.cycle_palette_tab(-1);
        assert_eq!(app.palette_tab, 1);
        app.set_palette_tab(3);
        app.cycle_palette_tab(1);
        assert_eq!(app.palette_tab, 0);
        app.cycle_palette_tab(-1);
        assert_eq!(app.palette_tab, 3);
        assert_eq!(palette_chars(0).len(), 52 + 10 + 21);
        assert_eq!(
            palette_chars(1),
            [chars::blocks_tab(), chars::outlines_tab()].concat()
        );
        assert_eq!(palette_chars(2), chars::symbols_tab());
        assert_eq!(palette_chars(3), nerd_glyphs().clone());
        assert!(!palette_chars(2).is_empty());
        assert!(!palette_chars(3).is_empty());
    }
}
