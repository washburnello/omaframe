//! Command-line path resolution and the document opened at startup.

use std::path::PathBuf;

use omaframe::model::{load_file, Document};

use crate::app::App;

fn doc_name_for(path: &std::path::Path) -> String {
    let file_name = path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("");
    let stripped = file_name
        .strip_suffix(".oframe")
        .unwrap_or(file_name);
    if stripped.is_empty() {
        "untitled".to_string()
    } else {
        stripped.to_string()
    }
}

/// Tilde-expand a CLI path without forcing UTF-8: `~/x` and `~` resolve
/// against `$HOME`, everything else passes through. UTF-8 paths defer to
/// [`App::expand_path`] so the `~` rule lives in one place.
fn expand_path_os(raw: &std::path::Path) -> PathBuf {
    if let Some(s) = raw.to_str() {
        return App::expand_path(s);
    }
    let bytes = raw.as_os_str().as_encoded_bytes();
    let is_tilde =
        bytes.first() == Some(&b'~') && (bytes.len() == 1 || bytes[1] == b'/');
    if !is_tilde {
        return raw.to_path_buf();
    }
    let Some(home) = std::env::var_os("HOME") else {
        return raw.to_path_buf();
    };
    let mut out = PathBuf::from(home);
    if bytes.len() > 2 {
        #[cfg(unix)]
        {
            use std::os::unix::ffi::OsStrExt;
            out.push(std::ffi::OsStr::from_bytes(&bytes[2..]));
        }
        #[cfg(not(unix))]
        {
            out.push(&raw.to_string_lossy()[2..]);
        }
    }
    out
}

pub(crate) fn open_or_create(path: Option<PathBuf>) -> (Document, Option<PathBuf>) {
    // Absolutize against the startup cwd so the bound path (and every
    // Save/SaveAs dialog seeded from it) survives later navigation.
    let path = path.map(|p| expand_path_os(&p)).map(|p| {
        if p.is_absolute() {
            p
        } else if let Ok(cwd) = std::env::current_dir() {
            cwd.join(p)
        } else {
            p
        }
    });
    match path {
        Some(p) => {
            if p.exists() {
                match load_file(&p) {
                    Ok(doc) => (doc, Some(p)),
                    Err(e) => {
                        eprintln!("omaframe: cannot load {}: {e}", p.display());
                        std::process::exit(1);
                    }
                }
            } else {
                let doc = Document::new(doc_name_for(&p), 80, 24);
                (doc, Some(p))
            }
        }
        None => (Document::new("untitled", 80, 24), None),
    }
}
