//! Library surface shared by the `omaframe` TUI and the headless
//! `omaframe-export` CLI: document model, rasterization, entity geometry,
//! theme resolution, clipboard, palette glyph tables and live widget objects.
//!
//! `app`, `keys` and `ui` stay binary-only because they own the crossterm
//! event loop and terminal lifetime, which is not a library concern.

pub mod model;
pub mod config;
pub mod draw;
pub mod render;
pub mod entity;
pub mod theme;
pub mod clipboard;
pub mod chars;
pub mod widgets;
