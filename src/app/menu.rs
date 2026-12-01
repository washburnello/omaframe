//! The Edit menu: selection and document actions as a mouse-only dropdown.

use super::App;

/// One row in the Edit dropdown. `Divider` renders a rule and is never
/// clickable.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum EditItem {
    Undo,
    Redo,
    Cut,
    Copy,
    Paste,
    Delete,
    SelectAll,
    Export,
    AddFrame,
    ShowTimeline,
    HideTimeline,
    Divider,
    Flatten,
    ConvertToCharacters,
    ConvertToShape,
    SaveSelectionAsWidget,
    CycleBoxStyle,
    ToggleArrow,
    SwapPots,
    TogglePreview,
    UpdateStyles,
    RenameFile,
}

/// Dropdown rows in display order. Render and hit-testing share it.
pub const EDIT_ITEMS: [EditItem; 22] = [
    EditItem::Undo,
    EditItem::Redo,
    EditItem::Cut,
    EditItem::Copy,
    EditItem::Paste,
    EditItem::Delete,
    EditItem::SelectAll,
    EditItem::Export,
    EditItem::AddFrame,
    EditItem::ShowTimeline,
    EditItem::HideTimeline,
    EditItem::Divider,
    EditItem::Flatten,
    EditItem::ConvertToCharacters,
    EditItem::ConvertToShape,
    EditItem::SaveSelectionAsWidget,
    EditItem::CycleBoxStyle,
    EditItem::ToggleArrow,
    EditItem::SwapPots,
    EditItem::TogglePreview,
    EditItem::UpdateStyles,
    EditItem::RenameFile,
];

impl EditItem {
    pub fn label(self) -> &'static str {
        match self {
            EditItem::Undo => "Undo",
            EditItem::Redo => "Redo",
            EditItem::Cut => "Cut",
            EditItem::Copy => "Copy",
            EditItem::Paste => "Paste",
            EditItem::Delete => "Delete",
            EditItem::SelectAll => "Select all",
            EditItem::Export => "Export to clipboard",
            EditItem::AddFrame => "Add frame",
            EditItem::ShowTimeline => "Show timeline",
            EditItem::HideTimeline => "Hide timeline",
            EditItem::Divider => "",
            EditItem::Flatten => "Flatten widget",
            EditItem::ConvertToCharacters => "Convert to characters",
            EditItem::ConvertToShape => "Convert to shape",
            EditItem::SaveSelectionAsWidget => "Save selection as widget",
            EditItem::CycleBoxStyle => "Cycle box style",
            EditItem::ToggleArrow => "Toggle arrowheads",
            EditItem::SwapPots => "Swap pots",
            EditItem::TogglePreview => "Toggle preview light/dark",
            EditItem::UpdateStyles => "Update styles from library",
            EditItem::RenameFile => "Rename file on disk…",
        }
    }

    /// Dim rows that cannot do anything right now.
    pub fn enabled(self, app: &App) -> bool {
        match self {
            EditItem::Undo => app.history.can_undo(),
            EditItem::Redo => app.history.can_redo(),
            EditItem::Cut | EditItem::Delete => !app.sel.is_empty(),
            EditItem::Copy => !app.sel.is_empty() || omaframe::model::content_bounds(&app.doc, app.frame).is_some(),
            EditItem::Paste => true,
            EditItem::AddFrame => true,
            EditItem::ShowTimeline => !app.timeline_visible(),
            EditItem::HideTimeline => app.timeline_visible(),
            EditItem::SelectAll => omaframe::model::content_bounds(&app.doc, app.frame).is_some(),
            EditItem::SaveSelectionAsWidget | EditItem::Flatten => !app.sel.is_empty(),
            EditItem::ConvertToCharacters => !app.sel.ids().is_empty(),
            EditItem::ConvertToShape => !app.sel.cells().is_empty(),
            EditItem::RenameFile => app.file_path.is_some(),
            EditItem::Divider => false,
            _ => true,
        }
    }
}

/// Open dropdown state: the hovered row index into [`EDIT_ITEMS`].
#[derive(Clone, Copy, Debug, Default)]
pub struct EditMenu {
    pub hover: Option<usize>,
}

impl App {
    pub fn open_edit_menu(&mut self) {
        self.edit_menu = Some(EditMenu::default());
    }

    pub fn close_edit_menu(&mut self) {
        self.edit_menu = None;
    }

    pub fn edit_menu_hover(&mut self, idx: Option<usize>) {
        if let Some(menu) = self.edit_menu.as_mut() {
            menu.hover = idx;
        }
    }

    /// Run the row under the press. Dividers and disabled rows are no-ops;
    /// the menu closes either way.
    pub fn edit_menu_activate(&mut self, idx: usize) {
        let item = EDIT_ITEMS.get(idx).copied();
        self.edit_menu = None;
        let Some(item) = item else { return };
        if item == EditItem::Divider || !item.enabled(self) {
            return;
        }
        self.commit_inspector_edit();
        match item {
            EditItem::Undo => self.undo(),
            EditItem::Redo => self.redo(),
            EditItem::Cut => self.cut_selection(),
            EditItem::Copy => self.copy_to_clipboard(),
            EditItem::Paste => self.paste_clipboard(),
            EditItem::Delete => {
                if !self.sel.is_empty() {
                    self.delete_at_cursor();
                }
            }
            EditItem::SelectAll => self.select_all(),
            EditItem::Export => self.export_clipboard_text(),
            EditItem::AddFrame => {
                self.add_frame_after_current();
                self.timeline_shown = Some(true);
            }
            EditItem::ShowTimeline => self.show_timeline(),
            EditItem::HideTimeline => self.hide_timeline(),
            EditItem::Flatten => self.flatten_selected_widgets(),
            EditItem::ConvertToCharacters => self.convert_to_characters(),
            EditItem::ConvertToShape => self.convert_to_shape(),
            EditItem::SaveSelectionAsWidget => self.selection_widget_request(),
            EditItem::CycleBoxStyle => self.cycle_box_style(),
            EditItem::ToggleArrow => self.toggle_arrow(),
            EditItem::SwapPots => self.swap_pots(),
            EditItem::TogglePreview => self.toggle_preview(),
            EditItem::UpdateStyles => self.update_styles_from_library(),
            EditItem::RenameFile => self.title_begin_rename(),
            EditItem::Divider => {}
        }
    }
}
