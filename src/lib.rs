//! omaframe — native terminal TUI wireframing app.
//!
//! Library surface (reusable, headless-friendly):
//!
//! - [`model`]: document model, `.oframe` load/save, text/ANSI export.
//! - [`draw`]: pure rasterization + junction logic (no terminal IO).
//! - [`theme`]: Omarchy `colors.toml` → Ratatui styles + Colors-panel groups.
//! - [`clipboard`]: `wl-copy` with an OSC52 (stderr) fallback.
//! - [`chars`]: single-width extended palette glyph tables.
//! - [`widgets`]: parametric ASCII widget stamps baked to cells.
//!
//! Binary-only (deliberately NOT in the lib): `src/app.rs` (TUI state +
//! tools) and `src/ui.rs` (Ratatui rendering + layout), wired by the
//! `omaframe` binary (`src/main.rs`); the `omaframe-export` CLI
//! (`src/bin/omaframe.rs`) reuses only the library surface above.
//! `app`/`ui` own the crossterm event loop and terminal lifetime, so they
//! are not reusable as a library — keeping them binary-only avoids baking
//! a terminal-ownership model into the public API.

pub mod model;
pub mod draw;
pub mod entity;
pub mod theme;
pub mod clipboard;
pub mod chars;
pub mod widgets;
