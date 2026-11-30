//! Named widget styles: on-disk style files, the library, and the resolver
//! that picks a definition for an instance.
//!
//! A style is a named group of skins: style-wide role overrides plus a skin
//! per kind. Files hold only overrides and resolve on top of the built-in
//! `omarchy` style, so a one-line file is a valid style.
//!
//! Resolution order is document-embedded definitions, then the user library,
//! then the built-in style. Documents embed every non-built-in style they
//! use, so they render the same on a machine without the library.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::skin::{Skin, Style};

/// Name of the read-only built-in style.
pub const BUILTIN_STYLE: &str = "omarchy";

/// On-disk style shape (`~/.config/omaframe/styles/<name>.json`, and the
/// document-embedded `styles` map). Missing glyphs, roles and skins fall back
/// to the built-in style.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct StyleDef {
    #[serde(default)]
    pub name: String,
    #[serde(default = "style_version")]
    pub version: u32,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub roles: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub skins: BTreeMap<String, Skin>,
}

fn style_version() -> u32 {
    1
}

impl StyleDef {
    /// Resolve these overrides into a full style on top of `base`.
    pub fn resolve_on(&self, base: &Style, name: &str) -> Style {
        let mut style = base.clone();
        style.name = name.to_string();
        for (role, theme) in &self.roles {
            style.roles.insert(role.clone(), theme.clone());
        }
        for (kind, skin) in &self.skins {
            match style.skins.get_mut(kind) {
                Some(existing) => {
                    existing.glyphs.extend(skin.glyphs.clone());
                    existing.roles.extend(skin.roles.clone());
                }
                None => {
                    style.skins.insert(kind.clone(), skin.clone());
                }
            }
        }
        style
    }

    pub fn resolve(&self) -> Style {
        let name = self.name.trim();
        let name = if name.is_empty() {
            BUILTIN_STYLE
        } else {
            name
        };
        self.resolve_on(super::skin::default_style(), name)
    }

    /// Full copy of a resolved style (what duplicate and save embed).
    pub fn from_style(style: &Style) -> Self {
        Self {
            name: style.name.clone(),
            version: style_version(),
            roles: style.roles.clone(),
            skins: style.skins.clone(),
        }
    }
}

/// Loaded user styles, plus the parse/name errors from the last scan.
#[derive(Clone, Debug, Default)]
pub struct StyleLibrary {
    styles: BTreeMap<String, Style>,
    generation: u64,
    /// Human-readable, one per skipped or misspelled file.
    pub errors: Vec<String>,
}

impl StyleLibrary {
    /// Scan `styles/*.json` (cheap; call on startup and when the picker
    /// opens). Bad files are skipped, never fatal.
    pub fn load() -> Self {
        let mut library = Self {
            generation: 1,
            ..Self::default()
        };
        let Some(dir) = styles_dir() else {
            return library;
        };
        let Ok(entries) = std::fs::read_dir(&dir) else {
            return library;
        };
        let mut paths: Vec<PathBuf> = entries
            .filter_map(|e| e.ok().map(|e| e.path()))
            .filter(|p| p.extension().and_then(|e| e.to_str()) == Some("json"))
            .collect();
        paths.sort();
        for path in paths {
            let label = path
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_else(|| path.display().to_string());
            let stem = path
                .file_stem()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_default();
            let text = match std::fs::read_to_string(&path) {
                Ok(text) => text,
                Err(e) => {
                    library.errors.push(format!("{label} ignored: {e}"));
                    continue;
                }
            };
            let def: StyleDef = match serde_json::from_str(&text) {
                Ok(def) => def,
                Err(e) => {
                    library.errors.push(format!("{label} ignored: {e}"));
                    continue;
                }
            };
            let name = def.name.trim();
            let name = if name.is_empty() { stem.as_str() } else { name };
            if name == BUILTIN_STYLE {
                library
                    .errors
                    .push(format!("{label} ignored: '{BUILTIN_STYLE}' is built in"));
                continue;
            }
            if !valid_style_name(name) {
                library.errors.push(format!(
                    "{label} ignored: name '{name}' (use letters, digits, - and _)"
                ));
                continue;
            }
            if library.styles.contains_key(name) {
                library
                    .errors
                    .push(format!("{label} ignored: duplicate style '{name}'"));
                continue;
            }
            library
                .styles
                .insert(name.to_string(), def.resolve_on(super::skin::default_style(), name));
        }
        library
    }

    /// Library styles in name order (built-in excluded).
    pub fn names(&self) -> impl Iterator<Item = &str> {
        self.styles.keys().map(String::as_str)
    }

    pub fn get(&self, name: &str) -> Option<&Style> {
        self.styles.get(name)
    }

    pub fn contains(&self, name: &str) -> bool {
        self.styles.contains_key(name)
    }

    /// Bumped by every reload; part of the overlay cache key.
    pub fn generation(&self) -> u64 {
        self.generation
    }
}

/// Style resolution for a document: embedded first, then the library, then
/// the built-in style. `omarchy` is always the built-in definition.
#[derive(Clone, Copy)]
pub struct StyleSource<'a> {
    pub embedded: &'a BTreeMap<String, Style>,
    pub library: Option<&'a StyleLibrary>,
}

impl<'a> StyleSource<'a> {
    pub fn resolve(&self, name: &str) -> &'a Style {
        let name = name.trim();
        if name.is_empty() || name == BUILTIN_STYLE {
            return super::skin::default_style();
        }
        if let Some(style) = self.embedded.get(name) {
            return style;
        }
        if let Some(style) = self.library.and_then(|l| l.get(name)) {
            return style;
        }
        super::skin::default_style()
    }

    /// Resolve the style an instance draws with.
    pub fn for_widget(&self, widget: &crate::model::WidgetInstance) -> &'a Style {
        self.resolve(&widget.style_set)
    }
}

/// `~/.config/omaframe/styles`.
pub fn styles_dir() -> Option<PathBuf> {
    crate::config::config_dir().map(|d| d.join("styles"))
}

/// Style names become file stems and picker labels: letters, digits, `-`,
/// `_`, so a style can never collide with a path or a flag.
pub fn valid_style_name(name: &str) -> bool {
    !name.is_empty()
        && name != BUILTIN_STYLE
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

/// Write a full style definition as `<name>.json`, refusing to overwrite.
pub fn write_style(style: &Style) -> Result<PathBuf, String> {
    let name = style.name.trim();
    if !valid_style_name(name) {
        return Err(format!(
            "'{name}' is not a valid style name (use letters, digits, - and _)"
        ));
    }
    let dir = styles_dir().ok_or_else(|| "no config dir".to_string())?;
    std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let path = dir.join(format!("{name}.json"));
    if path.exists() {
        return Err(format!("style '{name}' already exists"));
    }
    let text = serde_json::to_string_pretty(&StyleDef::from_style(style))
        .map_err(|e| e.to_string())?;
    std::fs::write(&path, text).map_err(|e| format!("{}: {e}", path.display()))?;
    Ok(path)
}

/// Write a style definition (overrides only) to `<name>.json`, replacing an
/// existing file. Style-template saves use this: the file is the style.
pub fn overwrite_style(def: &StyleDef) -> Result<PathBuf, String> {
    let name = def.name.trim();
    if !valid_style_name(name) {
        return Err(format!(
            "'{name}' is not a valid style name (use letters, digits, - and _)"
        ));
    }
    let dir = styles_dir().ok_or_else(|| "no config dir".to_string())?;
    std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let path = dir.join(format!("{name}.json"));
    let mut def = def.clone();
    def.name = name.to_string();
    let text = serde_json::to_string_pretty(&def).map_err(|e| e.to_string())?;
    std::fs::write(&path, text).map_err(|e| format!("{}: {e}", path.display()))?;
    Ok(path)
}

/// Remove a library style file. Missing files are an error, so delete can
/// report that there was nothing to remove.
pub fn remove_style_file(name: &str) -> Result<PathBuf, String> {
    let dir = styles_dir().ok_or_else(|| "no config dir".to_string())?;
    let path = dir.join(format!("{}.json", name.trim()));
    std::fs::remove_file(&path).map_err(|e| format!("{}: {e}", path.display()))?;
    Ok(path)
}

/// Rename a library style: write the new file from the in-memory definition,
/// then drop the old one.
pub fn rename_style(style: &Style, new_name: &str) -> Result<PathBuf, String> {
    let old = style.name.clone();
    let mut renamed = style.clone();
    renamed.name = new_name.trim().to_string();
    let path = write_style(&renamed)?;
    if old != renamed.name {
        let _ = remove_style_file(&old);
    }
    Ok(path)
}

/// Load one style definition from text (exports and agent tooling).
pub fn parse_style(text: &str) -> Result<StyleDef, serde_json::Error> {
    serde_json::from_str(text)
}

/// True when `path` lives in the style library directory.
pub fn is_library_path(path: &Path) -> bool {
    styles_dir().is_some_and(|dir| path.parent() == Some(dir.as_path()))
}
