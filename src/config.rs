//! Config-dir resolution shared by the app and the widget style library.

use std::path::PathBuf;

/// `~/.config/omaframe`, `XDG_CONFIG_HOME`-aware. `None` when neither
/// variable is set.
pub fn config_dir() -> Option<PathBuf> {
    std::env::var("XDG_CONFIG_HOME")
        .ok()
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var("HOME")
                .ok()
                .map(|h| PathBuf::from(h).join(".config"))
        })
        .map(|d| d.join("omaframe"))
}
