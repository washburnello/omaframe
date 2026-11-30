//! Fixtures shared by the event module tests.

use std::path::PathBuf;

use crossterm::event::{KeyModifiers, MouseEventKind};
use omaframe::model::Document;

use crate::app::App;
use crate::event::MouseInput;

pub(crate) fn isolated_root(tag: &str) -> PathBuf {
        let root = std::env::temp_dir().join(format!(
            "omaframe-routing-{tag}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        root
    }

pub(crate) fn mouse(kind: MouseEventKind, col: u16, row: u16) -> MouseInput {
        MouseInput {
            kind,
            col,
            row,
            mods: KeyModifiers::empty(),
        }
    }

pub(crate) fn dirty_app(path: Option<PathBuf>) -> App {
        let mut app = App::new(Document::new("t", 80, 24), path);
        app.start_stroke(2, 2, false);
        app.end_stroke();
        app
    }
