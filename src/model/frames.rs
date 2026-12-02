//! Timeline: frames, per-canvas cels and hold resolution.
//!
//! A canvas (a layer today, an object interior later) stores one [`Cel`] per
//! frame. `Hold` reuses the nearest earlier `Own` cel, so an authored frame
//! only carries the content that actually changes. Frame 0 is an `Own` cel in
//! every normal document; a document whose first cel holds resolves to an
//! empty canvas.

use std::sync::OnceLock;

use super::Document;
use super::Layer;
use super::history::{Owner, TrackKeys};
use super::node::{Keyframe, Tracks};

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

    /// Elapsed document time at `idx`: the sum of every earlier frame's own
    /// `ms`, falling back to `1000 / fps` when a frame stores none.
    pub fn time_at(&self, idx: usize) -> u64 {
        self.list
            .iter()
            .take(idx)
            .map(|f| {
                if f.ms > 0 {
                    f.ms as u64
                } else {
                    (1000 / self.fps.max(1)).max(1) as u64
                }
            })
            .sum()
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

/// Insert a cel at `at`, padding a short list with holds so every canvas stays
/// one cel per frame.
pub(super) fn insert_cel(cels: &mut Vec<Cel>, at: usize, cel: Cel) {
    if at > cels.len() {
        cels.resize_with(at, || Cel::Hold);
    }
    cels.insert(at, cel);
}

/// Drop the cel at `at` (no-op past the end) and return it.
pub(super) fn remove_cel(cels: &mut Vec<Cel>, at: usize) -> Option<Cel> {
    (at < cels.len()).then(|| cels.remove(at))
}

/// Move the cel at `from` to `to`, padding with holds when either is past the
/// end; a frame-structure edit moves every canvas this way.
pub(super) fn move_cel(cels: &mut Vec<Cel>, from: usize, to: usize) {
    let end = from.max(to) + 1;
    if cels.len() < end {
        cels.resize_with(end, || Cel::Hold);
    }
    let cel = cels.remove(from);
    cels.insert(to.min(cels.len()), cel);
}

impl Document {
    /// Every canvas that keeps one cel per frame: layers, then object
    /// interiors, in z-order.
    pub fn canvas_owners(&self) -> Vec<Owner> {
        let mut out = Vec::with_capacity(self.layers.len() + self.nodes.len());
        out.extend((0..self.layers.len()).map(Owner::Layer));
        out.extend(self.nodes.iter().map(|n| Owner::Interior(n.id)));
        out
    }

    /// One canvas's cel list, by owner.
    fn cels_mut(&mut self, owner: Owner) -> Option<&mut Vec<Cel>> {
        match owner {
            Owner::Layer(idx) => self.layers.get_mut(idx).map(|nl| &mut nl.cels),
            Owner::Interior(id) => self
                .nodes
                .iter_mut()
                .find(|n| n.id == id)
                .map(|n| &mut n.cels),
        }
    }

    fn canvas_cels_mut(&mut self) -> Vec<(Owner, &mut Vec<Cel>)> {
        let mut out: Vec<(Owner, &mut Vec<Cel>)> =
            Vec::with_capacity(self.layers.len() + self.nodes.len());
        for (idx, nl) in self.layers.iter_mut().enumerate() {
            out.push((Owner::Layer(idx), &mut nl.cels));
        }
        for node in self.nodes.iter_mut() {
            out.push((Owner::Interior(node.id), &mut node.cels));
        }
        out
    }

    /// The cel state at `owner`/`at` (`Hold` for a missing entry).
    pub fn cel_at(&self, owner: Owner, at: usize) -> Cel {
        let cels = match owner {
            Owner::Layer(idx) => self.layers.get(idx).map(|nl| nl.cels.as_slice()),
            Owner::Interior(id) => self.node(id).map(|n| n.cels.as_slice()),
        };
        cels.and_then(|c| c.get(at)).cloned().unwrap_or(Cel::Hold)
    }

    /// Insert a frame and its per-canvas cels. Canvases the list omits get a
    /// hold, so every canvas stays one cel per frame.
    pub fn insert_frame(&mut self, at: usize, frame: Frame, cels: &[(Owner, Cel)]) {
        let at = at.min(self.frames.list.len());
        self.frames.list.insert(at, frame);
        for (owner, cel) in cels {
            if let Some(list) = self.cels_mut(*owner) {
                insert_cel(list, at, cel.clone());
            }
        }
        let missing: Vec<Owner> = self
            .canvas_owners()
            .into_iter()
            .filter(|owner| !cels.iter().any(|(o, _)| o == owner))
            .collect();
        for owner in missing {
            if let Some(list) = self.cels_mut(owner) {
                insert_cel(list, at, Cel::Hold);
            }
        }
    }

    /// Remove a frame and capture the cel every canvas dropped there.
    pub fn remove_frame(&mut self, at: usize) -> Option<(Frame, Vec<(Owner, Cel)>)> {
        if at >= self.frames.list.len() {
            return None;
        }
        let frame = self.frames.list.remove(at);
        let mut cels = Vec::with_capacity(self.layers.len() + self.nodes.len());
        for (owner, list) in self.canvas_cels_mut() {
            if let Some(cel) = remove_cel(list, at) {
                cels.push((owner, cel));
            }
        }
        Some((frame, cels))
    }

    /// Move a frame (and every canvas's cel) between two indices.
    pub fn move_frame(&mut self, from: usize, to: usize) -> bool {
        let len = self.frames.list.len();
        if from >= len || to >= len || from == to {
            return false;
        }
        let frame = self.frames.list.remove(from);
        self.frames.list.insert(to, frame);
        for (_, list) in self.canvas_cels_mut() {
            move_cel(list, from, to);
        }
        self.move_track_keys(from as u32, to as u32);
        true
    }

    /// Every widget's property tracks, wherever the widget sits in the tree.
    fn widget_tracks_mut(&mut self) -> impl Iterator<Item = &mut Tracks> {
        self.nodes
            .iter_mut()
            .filter_map(|node| node.widget_body_mut())
            .map(|body| &mut body.anim)
    }

    /// Shift every widget track's keys at or after `at` by `delta` frames, so
    /// keyframes stay on the content they belong to when a frame is inserted
    /// or deleted.
    pub fn shift_track_keys(&mut self, at: u32, delta: i32) {
        for tracks in self.widget_tracks_mut() {
            for track in tracks.props.values_mut() {
                track.shift_keys(at, delta);
            }
        }
    }

    /// Copy every widget track's key at `from` onto `to` (a duplicated frame).
    pub fn copy_track_keys(&mut self, from: u32, to: u32) {
        for tracks in self.widget_tracks_mut() {
            for track in tracks.props.values_mut() {
                track.copy_key(from, to);
            }
        }
    }

    /// Move every widget track's keys with a frame reorder.
    pub fn move_track_keys(&mut self, from: u32, to: u32) {
        for tracks in self.widget_tracks_mut() {
            for track in tracks.props.values_mut() {
                track.reorder_keys(from, to);
            }
        }
    }

    /// The keys every widget track holds at `at`, captured without removing
    /// them (the undo side of an insert).
    pub fn track_keys_at(&self, at: u32) -> Vec<TrackKeys> {
        let mut out = Vec::new();
        for node in &self.nodes {
            let Some(body) = node.widget_body() else {
                continue;
            };
            for (prop, track) in &body.anim.props {
                let keys: Vec<Keyframe> = track
                    .keys
                    .iter()
                    .filter(|key| key.frame == at)
                    .cloned()
                    .collect();
                if !keys.is_empty() {
                    out.push(TrackKeys {
                        id: node.id,
                        prop: prop.clone(),
                        interp: track.interp,
                        keys,
                    });
                }
            }
        }
        out
    }

    /// Remove the keys every widget track holds at `at`, returning them for
    /// undo (a deleted frame's keys).
    pub fn take_track_keys(&mut self, at: u32) -> Vec<TrackKeys> {
        let mut out = Vec::new();
        for node in &mut self.nodes {
            let id = node.id;
            let Some(body) = node.widget_body_mut() else {
                continue;
            };
            for (prop, track) in &mut body.anim.props {
                let keys = track.take_keys_at(at);
                if !keys.is_empty() {
                    out.push(TrackKeys {
                        id,
                        prop: prop.clone(),
                        interp: track.interp,
                        keys,
                    });
                }
            }
            body.anim.props.retain(|_, track| !track.keys.is_empty());
        }
        out
    }

    /// Put captured keys back on their tracks (undo of a frame delete).
    pub fn restore_track_keys(&mut self, keys: &[TrackKeys]) {
        for captured in keys {
            let Some(body) = self
                .node_mut(captured.id)
                .and_then(|node| node.widget_body_mut())
            else {
                continue;
            };
            for key in &captured.keys {
                body.anim
                    .set_key(&captured.prop, key.frame, key.value.clone());
            }
            if let Some(track) = body.anim.props.get_mut(&captured.prop) {
                track.interp = captured.interp;
            }
        }
    }

    /// Replace one canvas's cel, returning what was there.
    pub fn set_cel(&mut self, owner: Owner, at: usize, cel: Cel) -> Cel {
        let Some(list) = self.cels_mut(owner) else {
            return Cel::Hold;
        };
        if at > list.len() {
            list.resize_with(at, || Cel::Hold);
        }
        if at == list.len() {
            list.push(cel);
            return Cel::Hold;
        }
        std::mem::replace(&mut list[at], cel)
    }
}
