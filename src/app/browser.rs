//! Widget browser: cross-style widget previews, its pure grid layout (shared
//! by render and hit-testing), and the mouse actions behind it.

use omaframe::widgets;

use super::App;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum BrowserFocus {
    Styles,
    Widgets,
}

/// One browsable widget in the selected style: a built-in kind or a freeform
/// widget owned by that style.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BrowserItem {
    /// Kind key (`button`, `custom:card`).
    pub kind: String,
    /// Display label (the kind key or the freeform widget name).
    pub label: String,
    pub category: String,
    pub size: (u32, u32),
}

impl BrowserItem {
    pub fn is_freeform(&self) -> bool {
        widgets::freeform::is_custom(&self.kind)
    }

    pub fn widget_name(&self) -> Option<&str> {
        widgets::freeform::name_of(&self.kind)
    }
}

/// The widgets one style offers, in panel order.
pub fn style_items(app: &App, style: &str) -> Vec<BrowserItem> {
    let mut items: Vec<BrowserItem> = widgets::kinds()
        .iter()
        .map(|k| BrowserItem {
            kind: k.key.to_string(),
            label: k.key.to_string(),
            category: widgets::category(k.key).to_string(),
            size: (k.default_w, k.default_h),
        })
        .collect();
    let resolved = app.style_for_name(style);
    let mut custom: Vec<BrowserItem> = resolved
        .widgets
        .iter()
        .map(|(name, def)| BrowserItem {
            kind: widgets::freeform::kind_for(name),
            label: name.clone(),
            category: def.category.clone(),
            size: (def.size.w.max(1), def.size.h.max(1)),
        })
        .collect();
    custom.sort_by(|a, b| (&a.category, &a.label).cmp(&(&b.category, &b.label)));
    items.extend(custom);
    items
}

/// Which column of the browser owns selection.
#[derive(Clone, Debug)]
pub struct WidgetBrowser {
    /// Style names: built-in first, library A–Z.
    pub styles: Vec<String>,
    pub style_sel: usize,
    pub focus: BrowserFocus,
    /// Index into [`WidgetBrowser::items`].
    pub kind_sel: usize,
    /// Widgets of the selected style.
    pub items: Vec<BrowserItem>,
    /// Armed widget delete: `(style, widget)`.
    pub pending_delete: Option<(String, String)>,
}

/// One hit region on a browser content line: a card name row or one preview
/// row of a widget. `row` is the preview row inside the card (None = name).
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
    pub label: Option<String>,
}

/// Full scrollable content: category headers, then card name rows and their
/// default-size preview rows. Cards are packed left-to-right at their real
/// default width (clipped only when the pane itself is narrower), so a
/// preview is never shrunk to a fixed column. Pure (no theme), so render and
/// hit-testing cannot disagree.
pub fn browser_lines(items: &[BrowserItem], width: usize) -> Vec<BrowserLine> {
    let width = width.max(1);
    let gap = 2;
    let mut lines = Vec::new();
    let mut i = 0;
    while i < items.len() {
        let category = items[i].category.as_str();
        lines.push(BrowserLine {
            cells: vec![BrowserCell {
                item: None,
                x: 0,
                w: width,
                row: None,
            }],
            header: true,
            label: Some(category.to_string()),
        });
        let mut end = i;
        while end < items.len() && items[end].category == category {
            end += 1;
        }
        let mut idx = i;
        while idx < end {
            let mut row: Vec<(usize, usize, usize)> = Vec::new();
            let mut x = 0;
            while idx < end {
                let w = (items[idx].size.0 as usize).min(width);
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
                .map(|(item, _, _)| items[*item].size.1 as usize)
                .max()
                .unwrap_or(1);
            for r in 0..max_h {
                let mut cells = Vec::with_capacity(row.len());
                for (item, x, w) in &row {
                    if r < items[*item].size.1 as usize {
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
pub fn browser_scroll(kind_sel: usize, lines: &[BrowserLine], height: usize) -> usize {
    if height == 0 {
        return 0;
    }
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
        if self.builder.is_some() {
            self.set_status("widget builder · use the panel buttons to add slots and save");
            return;
        }
        if self.template.is_some() {
            self.set_status("style template · Save writes the style");
            return;
        }
        self.commit_inspector_edit();
        self.reload_styles(true);
        let styles = self.style_names();
        let style_sel = styles
            .iter()
            .position(|s| s == &self.widget_style)
            .unwrap_or(0);
        let style = styles.get(style_sel).cloned().unwrap_or_default();
        let items = style_items(self, &style);
        self.browser = Some(WidgetBrowser {
            styles,
            style_sel,
            focus: BrowserFocus::Styles,
            kind_sel: 0,
            items,
            pending_delete: None,
        });
        if self.styles.errors.is_empty() {
            self.set_status(
                "browse widgets · click to select · double-click to stamp · Esc closes",
            );
        }
    }

    pub fn close_widget_browser(&mut self) {
        self.browser = None;
    }

    pub fn browser_style_name(&self) -> Option<&str> {
        let b = self.browser.as_ref()?;
        b.styles.get(b.style_sel).map(String::as_str)
    }

    pub fn browser_item(&self) -> Option<&BrowserItem> {
        let b = self.browser.as_ref()?;
        b.items.get(b.kind_sel)
    }

    fn rebuild_browser_items(&mut self) {
        let style = self.browser_style_name().unwrap_or("").to_string();
        let items = style_items(self, &style);
        if let Some(b) = self.browser.as_mut() {
            b.kind_sel = b.kind_sel.min(items.len().saturating_sub(1));
            b.items = items;
        }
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
        self.rebuild_browser_items();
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
        let len = self.browser.as_ref().map_or(0, |b| b.items.len());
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
                let len = b.items.len() as i32;
                let cur = b.kind_sel as i32;
                let step = if dy != 0 { dy.signum() } else { dx.signum() };
                let next = (cur + step).clamp(0, (len - 1).max(0));
                self.browser_select_kind(next as usize);
            }
        }
    }

    /// Enter: arm the selected widget in the selected style and close.
    pub fn browser_activate(&mut self) {
        if self.browser.is_none() {
            return;
        }
        let Some(item) = self.browser_item().cloned() else {
            return;
        };
        let style = self.browser_style_name().unwrap_or("").to_string();
        self.widget_style = style.clone();
        self.embed_style_for(&style);
        self.close_widget_browser();
        self.arm_widget(&item.kind);
        self.set_status(format!(
            "widget '{}' in style '{}' · drag on canvas to stamp",
            item.label, self.widget_style
        ));
    }

    /// Per-card double-click: select the widget and arm it.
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

    /// Import a `.cast` as an animated widget in the browser's style.
    pub fn browser_import_cast(&mut self) {
        let style = self.browser_style_name().unwrap_or("").to_string();
        if !style.is_empty() {
            self.widget_style = style;
        }
        self.close_widget_browser();
        self.import_cast_request();
    }

    /// New freeform widget in the browser's selected style.
    pub fn browser_new_widget(&mut self) {
        let style = self.browser_style_name().unwrap_or("").to_string();
        if !style.is_empty() {
            self.widget_style = style;
        }
        self.close_widget_browser();
        self.new_widget_request();
    }

    /// Edit the selected freeform widget, else open the style template.
    pub fn browser_edit(&mut self) {
        let Some(style) = self.browser_style_name().map(str::to_string) else {
            return;
        };
        let freeform = self
            .browser_item()
            .filter(|i| i.is_freeform())
            .and_then(|i| i.widget_name().map(str::to_string));
        self.close_widget_browser();
        match freeform {
            Some(name) => {
                self.widget_style = style.clone();
                self.edit_widget_request(&style, &name);
            }
            None => self.edit_style_request(&style),
        }
    }

    /// Delete on a freeform widget: two-step delete from its style. Built-in
    /// kinds leave `X` for the style list.
    pub fn browser_delete_widget(&mut self) {
        let Some(style) = self.browser_style_name().map(str::to_string) else {
            return;
        };
        let Some(name) = self
            .browser_item()
            .filter(|i| i.is_freeform())
            .and_then(|i| i.widget_name().map(str::to_string))
        else {
            self.browser_delete();
            return;
        };
        let armed = self.browser.as_ref().and_then(|b| b.pending_delete.as_ref()).is_some_and(
            |(s, n)| s == &style && n == &name,
        );
        if !armed {
            if let Some(b) = self.browser.as_mut() {
                b.pending_delete = Some((style.clone(), name.clone()));
            }
            self.set_status(format!("delete widget '{name}' from '{style}' · click delete again"));
            return;
        }
        match omaframe::widgets::style::remove_widget(&style, &name) {
            Ok(_) => {
                self.reload_styles(false);
                if let Some(b) = self.browser.as_mut() {
                    b.pending_delete = None;
                }
                self.rebuild_browser_items();
                self.set_status(format!("deleted widget '{name}' from '{style}'"));
            }
            Err(e) => self.set_error(format!("delete widget failed: {e}")),
        }
    }

    /// True while the browser has a widget delete armed (action-row hint).
    pub fn browser_delete_armed(&self) -> bool {
        self.browser
            .as_ref()
            .is_some_and(|b| b.pending_delete.is_some())
    }

    /// Mouse wheel paging inside the current pane.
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
