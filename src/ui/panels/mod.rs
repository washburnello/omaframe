//! One module per panel: its render and the hit-tests that map clicks back
//! onto the same rects.

mod builder;
mod canvas;
mod colors;
mod inspector;
mod layers;
mod menu;
mod palette;
mod settings;
mod timeline;
mod tools;
mod widgets;

pub(crate) use builder::*;
pub(crate) use canvas::*;
pub(crate) use colors::*;
pub(crate) use inspector::*;
pub(crate) use layers::*;
pub(crate) use menu::*;
pub(crate) use palette::*;
pub(crate) use settings::*;
pub(crate) use timeline::*;
pub(crate) use tools::*;
pub(crate) use widgets::*;
