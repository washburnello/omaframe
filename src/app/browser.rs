//! Widget browser: cross-style widget previews, its pure grid layout (shared
//! by render and hit-testing), and the keyboard/mouse actions behind it.

use omaframe::widgets;

use super::App;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum BrowserFocus {
    Styles,
    Widgets,
}

/// Which column of the browser owns the keyboard.
#[derive(Clone, Debug)]
pub struct WidgetBrowser {
    /// Style names: built-in first, library A–Z.
    pub styles: Vec<String>,
    pub style_sel: usize,
    pub focus: BrowserFocus,
    /// Index into [`widgets::kinds`].
    pub kind_sel: usize,
}

/// One hit region on a browser content line: a card name row or one preview
/// row of a kind. `row` is the preview row inside the card (None = name).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BrowserCell {
    pub item: Option<usize>,
    pub x: usize,
    pub w: usize,
    pub row: Option<usize>,
}

#[derive(Clone, Debug, Default)]
pub struct BrowserLine {
    pub cells: Vec<BrowserCell>,
    pub header: bool,
    /// Category title for a header line.
    pub label: Option<&'static str>,
}

/// Full scrollable content: category headers, then card name rows and their
/// default-size preview rows. Cards are packed left-to-right at their real
/// default width (clipped only when the pane itself is narrower), so a
/// preview is never shrunk to a fixed column. Pure (no theme), so render and
/// hit-testing cannot disagree.
pub fn browser_lines(width: usize) -> Vec<BrowserLine> {
    let kinds = widgets::kinds();
    let width = width.max(1);
    let gap = 2;
    let mut lines = Vec::new();
    let mut i = 0;
    while i < kinds.len() {
        let category = widgets::category(kinds[i].key);
        lines.push(BrowserLine {
            cells: vec![BrowserCell {
                item: None,
                x: 0,
                w: width,
                row: None,
            }],
            header: true,
            label: Some(category),
        });
        let mut end = i;
        while end < kinds.len() && widgets::category(kinds[end].key) == category {
            end += 1;
        }
        let mut idx = i;
        while idx < end {
            let mut row: Vec<(usize, usize, usize)> = Vec::new();
            let mut x = 0;
            while idx < end {
                let (dw, _) = widgets::default_size(kinds[idx].key);
                let w = (dw as usize).min(width);
                if !row.is_empty() && x + gap + w > width {
                    break;
                }
                row.push((idx, x, w));
                x += w + gap;
                idx += 1;
                if x >= width {
                    break;
                }
            }
            let name_cells: Vec<BrowserCell> = row
                .iter()
                .map(|(item, x, w)| BrowserCell {
                    item: Some(*item),
                    x: *x,
                    w: *w,
                    row: None,
                })
                .collect();
            lines.push(BrowserLine {
                cells: name_cells,
                header: false,
                label: None,
            });
            let max_h = row
                .iter()
                .map(|(item, _, _)| widgets::default_size(kinds[*item].key).1 as usize)
                .max()
                .unwrap_or(1);
            for r in 0..max_h {
                let mut cells = Vec::with_capacity(row.len());
                for (item, x, w) in &row {
                    let (_, dh) = widgets::default_size(kinds[*item].key);
                    if r < dh as usize {
                        cells.push(BrowserCell {
                            item: Some(*item),
                            x: *x,
                            w: *w,
                            row: Some(r),
                        });
                    }
                }
                lines.push(BrowserLine {
                    cells,
                    header: false,
                    label: None,
                });
            }
        }
        i = end;
    }
    lines
}

/// First visible style row (the highlight stays in view).
pub fn browser_style_start(sel: usize, height: usize) -> usize {
    sel.saturating_sub(height.saturating_sub(1))
}

/// First visible content line, kept around the selected card.
pub fn browser_scroll(kind_sel: usize, width: usize, height: usize) -> usize {
    if height == 0 {
        return 0;
    }
    let lines = browser_lines(width);
    let first = lines
        .iter()
        .position(|l| l.cells.iter().any(|c| c.item == Some(kind_sel)))
        .unwrap_or(0);
    first
        .saturating_sub(1)
        .min(lines.len().saturating_sub(height))
}

impl App {
    /// Open the browser: rescan the library, list built-in first then A–Z,
    /// start on the current picker style.
    pub fn open_widget_browser(&mut self) {
        if self.template.is_some() {
            self.set_status("style template · Ctrl-S saves the style · Ctrl-N leaves");
            return;
        }
        self.commit_inspector_edit();
        self.reload_styles(true);
        let styles = self.style_names();
        let style_sel = styles
            .iter()
            .position(|s| s == &self.widget_style)
            .unwrap_or(0);
        self.browser = Some(WidgetBrowser {
            styles,
            style_sel,
            focus: BrowserFocus::Styles,
            kind_sel: 0,
        });
        if self.styles.errors.is_empty() {
            self.set_status("browse widgets · Tab switches columns · Enter stamps · Esc closes");
        }
    }

    pub fn close_widget_browser(&mut self) {
        self.browser = None;
    }

    pub fn browser_style_name(&self) -> Option<&str> {
        let b = self.browser.as_ref()?;
        b.styles.get(b.style_sel).map(String::as_str)
    }

    pub fn browser_kind(&self) -> Option<&'static str> {
        let b = self.browser.as_ref()?;
        widgets::kinds().get(b.kind_sel).map(|k| k.key)
    }

    pub fn browser_switch_focus(&mut self, dir: i32) {
        let Some(b) = self.browser.as_mut() else {
            return;
        };
        b.focus = if dir < 0 {
            BrowserFocus::Styles
        } else {
            BrowserFocus::Widgets
        };
        if b.focus == BrowserFocus::Widgets {
            let name = b.styles.get(b.style_sel).cloned().unwrap_or_default();
            self.widget_style = name;
        }
    }

    pub fn browser_select_style(&mut self, idx: usize) {
        let name = {
            let Some(b) = self.browser.as_mut() else {
                return;
            };
            let Some(name) = b.styles.get(idx).cloned() else {
                return;
            };
            b.style_sel = idx;
            b.focus = BrowserFocus::Styles;
            name
        };
        self.widget_style = name;
    }

    pub fn browser_move_style(&mut self, dir: i32) {
        let len = self.browser.as_ref().map_or(0, |b| b.styles.len());
        if len == 0 {
            return;
        }
        let cur = self.browser.as_ref().map_or(0, |b| b.style_sel) as i32;
        let next = (cur + dir).rem_euclid(len as i32) as usize;
        self.browser_select_style(next);
    }

    pub fn browser_select_kind(&mut self, idx: usize) {
        let len = widgets::kinds().len();
        if idx >= len {
            return;
        }
        if let Some(b) = self.browser.as_mut() {
            b.kind_sel = idx;
            b.focus = BrowserFocus::Widgets;
        }
        let name = self.browser_style_name().unwrap_or("").to_string();
        if !name.is_empty() {
            self.widget_style = name;
        }
    }

    /// Arrow movement in the focused pane. Each arrow moves one item; the
    /// layout is a flow, not a fixed-column grid.
    pub fn browser_move(&mut self, dx: i32, dy: i32) {
        let Some(b) = self.browser.as_ref() else {
            return;
        };
        match b.focus {
            BrowserFocus::Styles => {
                if dy != 0 {
                    self.browser_move_style(dy.signum());
                } else if dx > 0 {
                    self.browser_switch_focus(1);
                }
            }
            BrowserFocus::Widgets => {
                let len = widgets::kinds().len() as i32;
                let cur = b.kind_sel as i32;
                let step = if dy != 0 { dy.signum() } else { dx.signum() };
                let next = (cur + step).clamp(0, len - 1);
                self.browser_select_kind(next as usize);
            }
        }
    }

    /// Enter: arm the selected widget in the selected style and close.
    pub fn browser_activate(&mut self) {
        if self.browser.is_none() {
            return;
        }
        let Some(kind) = self.browser_kind() else {
            return;
        };
        let style = self.browser_style_name().unwrap_or("").to_string();
        self.widget_style = style.clone();
        self.embed_style_for(&style);
        self.close_widget_browser();
        self.arm_widget(kind);
        self.set_status(format!(
            "widget '{kind}' in style '{}' · drag on canvas to stamp",
            self.widget_style
        ));
    }

    /// Per-card double-click: select the kind and arm it.
    pub fn browser_double_click(&mut self, idx: usize) {
        self.browser_select_kind(idx);
        self.browser_activate();
    }

    pub fn browser_duplicate(&mut self) {
        self.close_widget_browser();
        self.duplicate_style_request();
    }

    pub fn browser_rename(&mut self) {
        self.close_widget_browser();
        self.rename_style_request();
    }

    pub fn browser_delete(&mut self) {
        let Some(name) = self.browser_style_name().map(str::to_string) else {
            return;
        };
        self.delete_style_request(&name);
    }

    /// `E` in the browser: close it and open the selected style's template.
    pub fn browser_edit(&mut self) {
        let Some(name) = self.browser_style_name().map(str::to_string) else {
            return;
        };
        self.close_widget_browser();
        self.edit_style_request(&name);
    }

    /// Mouse wheel / keyboard paging inside the current pane.
    pub fn browser_wheel(&mut self, dir: i32) {
        let Some(b) = self.browser.as_ref() else {
            return;
        };
        match b.focus {
            BrowserFocus::Styles => self.browser_move_style(dir),
            BrowserFocus::Widgets => self.browser_move(0, dir),
        }
    }
}
