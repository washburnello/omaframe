//! Timeline: frames, per-canvas cels and hold resolution.
//!
//! A canvas (a layer today, an object interior later) stores one [`Cel`] per
//! frame. `Hold` reuses the nearest earlier `Own` cel, so an authored frame
//! only carries the content that actually changes. Frame 0 is an `Own` cel in
//! every normal document; a document whose first cel holds resolves to an
//! empty canvas.

use std::sync::OnceLock;

use super::Layer;

/// Frames per second a document without an explicit rate plays at.
pub const DEFAULT_FPS: u32 = 12;

/// What happens when playback reaches the last frame.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum LoopMode {
    #[default]
    Once,
    Loop,
    PingPong,
}

impl LoopMode {
    /// Wire spelling (`once`, `loop`, `pingpong`).
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Once => "once",
            Self::Loop => "loop",
            Self::PingPong => "pingpong",
        }
    }

    /// Parse a wire spelling; `None` for anything else.
    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "once" => Some(Self::Once),
            "loop" => Some(Self::Loop),
            "pingpong" | "ping_pong" => Some(Self::PingPong),
            _ => None,
        }
    }
}

/// One frame's timing and optional name.
#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub struct Frame {
    /// Duration in milliseconds (`1000 / fps` when the file omits it).
    pub ms: u32,
    /// Optional author label; empty for the common case.
    pub name: String,
}

impl Frame {
    pub fn new(ms: u32) -> Self {
        Self {
            ms,
            name: String::new(),
        }
    }
}

/// The document timeline. Always holds at least one frame in a live document.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Frames {
    pub list: Vec<Frame>,
    pub fps: u32,
    pub loop_mode: LoopMode,
}

impl Default for Frames {
    fn default() -> Self {
        Self::new(DEFAULT_FPS)
    }
}

impl Frames {
    /// One frame at the nominal duration for `fps` (clamped to >= 1).
    pub fn new(fps: u32) -> Self {
        let fps = fps.max(1);
        Self {
            list: vec![Frame::new((1000 / fps).max(1))],
            fps,
            loop_mode: LoopMode::Once,
        }
    }

    pub fn len(&self) -> usize {
        self.list.len()
    }

    pub fn is_empty(&self) -> bool {
        self.list.is_empty()
    }

    /// Frame at `idx`, or `None` outside the list.
    pub fn frame(&self, idx: usize) -> Option<&Frame> {
        self.list.get(idx)
    }
}

/// One canvas's content on one frame: either its own cells or a hold of the
/// nearest earlier owning frame.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Cel {
    #[default]
    Hold,
    Own(Layer),
}

impl Cel {
    /// The owned layer, when this cel carries content.
    pub fn as_own(&self) -> Option<&Layer> {
        match self {
            Self::Own(layer) => Some(layer),
            Self::Hold => None,
        }
    }

    pub fn as_own_mut(&mut self) -> Option<&mut Layer> {
        match self {
            Self::Own(layer) => Some(layer),
            Self::Hold => None,
        }
    }
}

/// A shared empty canvas for holds that resolve to nothing and for
/// out-of-range frame reads.
fn empty_canvas() -> &'static Layer {
    static EMPTY: OnceLock<Layer> = OnceLock::new();
    EMPTY.get_or_init(Layer::new)
}

/// Resolve `cels[idx]` to the layer it shows: the cel itself when it owns
/// content, else the nearest earlier owning cel, else empty.
pub(super) fn resolve_cel(cels: &[Cel], idx: usize) -> &Layer {
    cels.iter()
        .take(idx.saturating_add(1))
        .rev()
        .find_map(Cel::as_own)
        .unwrap_or_else(|| empty_canvas())
}

/// Resolve like [`resolve_cel`], then materialize: a hold becomes an owned
/// copy of what it showed so the caller can edit that frame independently.
pub(super) fn resolve_cel_mut(cels: &mut Vec<Cel>, idx: usize) -> &mut Layer {
    if idx >= cels.len() {
        cels.resize_with(idx + 1, || Cel::Hold);
    }
    if matches!(cels[idx], Cel::Hold) {
        let resolved = resolve_cel(cels, idx).clone();
        cels[idx] = Cel::Own(resolved);
    }
    match &mut cels[idx] {
        Cel::Own(layer) => layer,
        Cel::Hold => unreachable!("hold was just materialized"),
    }
}

/// Index of the frame whose content `cels[idx]` shows, if any.
pub(super) fn source_frame(cels: &[Cel], idx: usize) -> Option<usize> {
    cels.iter()
        .take(idx.saturating_add(1))
        .enumerate()
        .rev()
        .find_map(|(i, cel)| cel.as_own().map(|_| i))
}
