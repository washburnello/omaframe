//! Cell buffer and display-width helpers shared by every kind renderer.
//!
//! All measuring goes through `unicode-width`; a wide glyph that does not
//! fit is skipped whole, never split. Spaces are not stored unless a
//! background is painted, so widget art stays transparent between glyphs
//! (paint underneath reads through).

use std::borrow::Cow;
use std::collections::BTreeMap;

use crate::model::{width_of, Cell, PaintColor};

use super::skin::Skin;
use super::RenderCtx;

/// Where one painted cell came from: the skin glyph slot that produced the
/// glyph (absent for text content) and the role names that picked its ink.
/// `token` is the exact text painted with that slot, `origin` the cell it
/// started at — a multi-cell slot glyph (`tree.tee` = `├─`) is read back as a
/// whole from its origin. `ramp` marks a slot painted one glyph per cell
/// (sparkline levels, spinner frames): such a slot's glyph is a sequence, so
/// the template lays the whole run out in its own row.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Prov {
    pub slot: Option<String>,
    pub token: String,
    pub origin: (i32, i32),
    pub fg_role: Option<String>,
    pub bg_role: Option<String>,
    /// The cell's glyph at paint time, so text edits can be told apart.
    pub was: String,
    pub ramp: bool,
}

/// Sparse cell output: `(x, y) -> cell`, the shape every renderer returns.
pub type Cells = Vec<((i32, i32), Cell)>;
/// Provenance per painted cell.
pub type ProvMap = BTreeMap<(i32, i32), Prov>;

/// One piece of a rendered line: a glyph resolved from a skin slot, literal
/// text, or a slot glyph repeated `n` times. `role` inks the foreground and
/// `bg` (when set) the background.
#[derive(Clone, Debug)]
pub struct Piece<'a> {
    src: PieceSrc<'a>,
    role: &'a str,
    bg: Option<&'a str>,
}

#[derive(Clone, Debug)]
enum PieceSrc<'a> {
    Slot(&'a str),
    Text(&'a str),
    Repeat(&'a str, usize),
}

impl<'a> Piece<'a> {
    pub fn slot(slot: &'a str, role: &'a str) -> Self {
        Self {
            src: PieceSrc::Slot(slot),
            role,
            bg: None,
        }
    }

    pub fn text(text: &'a str, role: &'a str) -> Self {
        Self {
            src: PieceSrc::Text(text),
            role,
            bg: None,
        }
    }

    pub fn repeat(slot: &'a str, n: usize, role: &'a str) -> Self {
        Self {
            src: PieceSrc::Repeat(slot, n),
            role,
            bg: None,
        }
    }

    /// Paint this piece on `bg` role instead of the instance background.
    pub fn on(mut self, bg: &'a str) -> Self {
        self.bg = Some(bg);
        self
    }

    fn rendered<'c>(&'c self, ctx: &'c RenderCtx<'_>) -> Cow<'c, str> {
        match self.src {
            PieceSrc::Slot(slot) => Cow::Borrowed(ctx.glyph(slot)),
            PieceSrc::Text(text) => Cow::Borrowed(text),
            PieceSrc::Repeat(slot, n) => Cow::Owned(ctx.glyph(slot).repeat(n)),
        }
    }

    fn slot_name(&self) -> Option<&'a str> {
        match self.src {
            PieceSrc::Slot(slot) | PieceSrc::Repeat(slot, _) => Some(slot),
            PieceSrc::Text(_) => None,
        }
    }
}

/// Sparse cell output of one widget render, clipped to its rect. Provenance
/// is recorded only when built through [`CellBuf::tracking`] (style-template
/// builds); normal rendering pays one `Option` check per cell.
pub struct CellBuf {
    w: usize,
    h: usize,
    cells: BTreeMap<(i32, i32), Cell>,
    prov: Option<BTreeMap<(i32, i32), Prov>>,
}

impl CellBuf {
    pub fn new(w: usize, h: usize) -> Self {
        Self {
            w,
            h,
            cells: BTreeMap::new(),
            prov: None,
        }
    }

    /// A buffer that records, for every cell it stores, the skin glyph slot
    /// and role names that produced it.
    pub fn tracking(w: usize, h: usize) -> Self {
        Self {
            prov: Some(BTreeMap::new()),
            ..Self::new(w, h)
        }
    }

    fn inside(&self, x: i32, y: i32) -> bool {
        x >= 0 && y >= 0 && (x as usize) < self.w && (y as usize) < self.h
    }

    /// Put one glyph at `(x, y)`. A space is only stored when it carries a
    /// background; a wide glyph needs its guard cell inside the rect.
    pub fn put(&mut self, x: i32, y: i32, ch: &str, fg: PaintColor, bg: Option<PaintColor>) {
        let prov = self.prov.is_some().then(|| Prov {
            slot: None,
            token: ch.to_string(),
            origin: (x, y),
            fg_role: None,
            bg_role: None,
            was: ch.to_string(),
            ramp: false,
        });
        self.write(x, y, ch, fg, bg, prov);
    }

    /// Store one cell plus its provenance (when tracking). Returns false when
    /// the cell was transparent or outside the rect.
    fn write(
        &mut self,
        x: i32,
        y: i32,
        ch: &str,
        fg: PaintColor,
        bg: Option<PaintColor>,
        prov: Option<Prov>,
    ) -> bool {
        if !self.inside(x, y) {
            return false;
        }
        let cw = width_of(ch);
        if cw == 0 {
            return false;
        }
        if cw == 2 && !self.inside(x + 1, y) {
            return false;
        }
        if ch == " " && bg.is_none() {
            return false;
        }
        self.cells.insert((x, y), Cell::new(ch.to_string(), fg, bg));
        if let (Some(map), Some(prov)) = (self.prov.as_mut(), prov) {
            map.insert((x, y), prov);
        }
        true
    }

    /// Write `s` at `(x, y)`, clipped to `max` display cells. Returns the
    /// number of cells consumed. Records no slot or role.
    pub fn text(
        &mut self,
        x: i32,
        y: i32,
        max: usize,
        s: &str,
        fg: PaintColor,
        bg: Option<PaintColor>,
    ) -> usize {
        self.run(x, y, max, s, fg, bg, None, None, None, false)
    }

    /// Fill `w` cells with one glyph. Returns the cells consumed.
    pub fn fill(
        &mut self,
        x: i32,
        y: i32,
        w: usize,
        ch: &str,
        fg: PaintColor,
        bg: Option<PaintColor>,
    ) -> usize {
        self.run(x, y, w, ch, fg, bg, None, None, None, false)
    }

    /// Core run painter: `s` clipped to `max` display cells, every stored
    /// cell carrying `slot`/`fg_role`/`bg_role` provenance. `ramp` marks a
    /// glyph painted one character per cell (a ramp slot).
    #[allow(clippy::too_many_arguments)]
    fn run(
        &mut self,
        x: i32,
        y: i32,
        max: usize,
        s: &str,
        fg: PaintColor,
        bg: Option<PaintColor>,
        slot: Option<&str>,
        fg_role: Option<&str>,
        bg_role: Option<&str>,
        ramp: bool,
    ) -> usize {
        let tracking = self.prov.is_some();
        let mut used = 0;
        for ch in s.chars() {
            let mut buf = [0u8; 4];
            let cw = width_of(ch.encode_utf8(&mut buf));
            if cw == 0 {
                continue;
            }
            if used + cw > max {
                break;
            }
            let prov = tracking.then(|| Prov {
                slot: slot.map(str::to_string),
                token: s.to_string(),
                origin: (x, y),
                fg_role: fg_role.map(str::to_string),
                bg_role: bg_role.map(str::to_string),
                was: ch.to_string(),
                ramp,
            });
            let one = ch.to_string();
            self.write(x + used as i32, y, &one, fg.clone(), bg.clone(), prov);
            used += cw;
        }
        used
    }

    /// Paint the glyph a skin slot resolves to, in `role`'s ink.
    pub fn glyph(&mut self, x: i32, y: i32, slot: &str, ctx: &RenderCtx, role: &str) -> usize {
        self.glyph_on(x, y, slot, ctx, role, None)
    }

    /// [`CellBuf::glyph`] with an explicit background role.
    pub fn glyph_on(
        &mut self,
        x: i32,
        y: i32,
        slot: &str,
        ctx: &RenderCtx,
        fg_role: &str,
        bg_role: Option<&str>,
    ) -> usize {
        let (fg, bg) = match bg_role {
            Some(bg) => ctx.paint_on(fg_role, bg),
            None => ctx.paint(fg_role),
        };
        let text = ctx.glyph(slot);
        let w = width_of(text).max(1);
        self.run(
            x,
            y,
            w,
            text,
            fg,
            bg,
            Some(slot),
            Some(fg_role),
            bg_role,
            false,
        )
    }

    /// Paint a slot's glyph repeated across `w` display cells.
    pub fn glyph_run(
        &mut self,
        x: i32,
        y: i32,
        w: usize,
        slot: &str,
        ctx: &RenderCtx,
        role: &str,
    ) -> usize {
        let (fg, bg) = ctx.paint(role);
        let glyph = ctx.glyph(slot);
        let cw = width_of(glyph).max(1);
        let mut i = 0;
        while i < w {
            self.run(
                x + i as i32,
                y,
                cw,
                glyph,
                fg.clone(),
                bg.clone(),
                Some(slot),
                Some(role),
                None,
                false,
            );
            i += cw;
        }
        i.min(w)
    }

    /// Paint a literal token, attributed to `slot` (single characters taken
    /// from a ramp paint through here so they stay honest about their slot).
    pub fn glyph_token(
        &mut self,
        x: i32,
        y: i32,
        token: &str,
        slot: &str,
        ctx: &RenderCtx,
        role: &str,
    ) -> usize {
        let (fg, bg) = ctx.paint(role);
        let w = width_of(token).max(1);
        self.run(x, y, w, token, fg, bg, Some(slot), Some(role), None, true)
    }

    /// Paint text content (labels, items): no glyph slot, one role.
    pub fn say(&mut self, x: i32, y: i32, max: usize, s: &str, ctx: &RenderCtx, role: &str) -> usize {
        let (fg, bg) = ctx.paint(role);
        self.run(x, y, max, s, fg, bg, None, Some(role), None, false)
    }

    /// [`CellBuf::say`] with an explicit background role.
    #[allow(clippy::too_many_arguments)]
    pub fn say_on(
        &mut self,
        x: i32,
        y: i32,
        max: usize,
        s: &str,
        ctx: &RenderCtx,
        fg_role: &str,
        bg_role: &str,
    ) -> usize {
        let (fg, bg) = ctx.paint_on(fg_role, bg_role);
        self.run(x, y, max, s, fg, bg, None, Some(fg_role), Some(bg_role), false)
    }

    /// Paint a full-width background block (selection bars, status rows).
    pub fn fill_block(
        &mut self,
        x: i32,
        y: i32,
        w: usize,
        ctx: &RenderCtx,
        fg_role: &str,
        bg_role: &str,
    ) -> usize {
        let (fg, bg) = ctx.paint_on(fg_role, bg_role);
        let tracking = self.prov.is_some();
        for i in 0..w {
            let prov = tracking.then(|| Prov {
                slot: None,
                token: " ".to_string(),
                origin: (x + i as i32, y),
                fg_role: Some(fg_role.to_string()),
                bg_role: Some(bg_role.to_string()),
                was: " ".to_string(),
                ramp: false,
            });
            self.write(
                x + i as i32,
                y,
                " ",
                fg.clone(),
                bg.clone(),
                prov,
            );
        }
        w
    }

    /// Paint a line of [`Piece`]s fitted to `max` cells. Padding added by
    /// the fit inherits the last piece's ink, and every painted cell records
    /// the slot and role its character came from.
    pub fn line(&mut self, x: i32, y: i32, max: usize, pieces: &[Piece<'_>], ctx: &RenderCtx) -> usize {
        let mut src = String::new();
        let mut owner: Vec<usize> = Vec::new();
        for (i, piece) in pieces.iter().enumerate() {
            let text = piece.rendered(ctx);
            owner.extend(std::iter::repeat_n(i, text.chars().count()));
            src.push_str(&text);
        }
        let fitted = fit_line_parts(&src, max);
        // A clipped slot glyph is attributed to the fragment actually painted.
        let mut token: Vec<String> = vec![String::new(); pieces.len()];
        for (ch, origin) in &fitted {
            if let Some(i) = origin {
                token[owner[*i]].push(*ch);
            }
        }
        let mut used = 0usize;
        // First cell a piece was painted at: a multi-cell slot glyph is read
        // back as a whole from there.
        let mut piece_origin: Vec<Option<(i32, i32)>> = vec![None; pieces.len()];
        for (ch, origin) in fitted {
            let mut buf = [0u8; 4];
            let cw = width_of(ch.encode_utf8(&mut buf));
            if cw == 0 {
                continue;
            }
            if used + cw > max {
                break;
            }
            let cell_x = x + used as i32;
            let piece_idx = match origin {
                Some(i) => owner[i],
                None => pieces.len().saturating_sub(1),
            };
            let Some(piece) = pieces.get(piece_idx) else {
                used += cw;
                continue;
            };
            let (fg, bg) = match piece.bg {
                Some(bg) => ctx.paint_on(piece.role, bg),
                None => ctx.paint(piece.role),
            };
            let start = *piece_origin[piece_idx].get_or_insert((cell_x, y));
            let (slot, token) = match origin {
                Some(_) => (
                    piece.slot_name().map(str::to_string),
                    token[piece_idx].clone(),
                ),
                // Padding the fit inserted: ink follows the last piece, but
                // it is not part of any slot's painted glyph.
                None => (None, String::new()),
            };
            let prov = self.prov.is_some().then(|| Prov {
                slot,
                token,
                origin: start,
                fg_role: Some(piece.role.to_string()),
                bg_role: piece.bg.map(str::to_string),
                was: ch.to_string(),
                ramp: false,
            });
            let one = ch.to_string();
            self.write(cell_x, y, &one, fg, bg, prov);
            used += cw;
        }
        used
    }

    /// Painted cells plus the provenance map (empty unless tracking).
    pub fn into_parts(self) -> (Cells, ProvMap) {
        (self.cells.into_iter().collect(), self.prov.unwrap_or_default())
    }

    pub fn into_cells(self) -> Vec<((i32, i32), Cell)> {
        self.cells.into_iter().collect()
    }

    /// Remove any cells in a span, leaving it transparent (used where a
    /// painted rule must be interrupted by a label's spaces).
    pub fn blank(&mut self, x: i32, y: i32, w: usize) {
        for i in 0..w {
            let key = (x + i as i32, y);
            self.cells.remove(&key);
            if let Some(prov) = self.prov.as_mut() {
                prov.remove(&key);
            }
        }
    }
}

/// Border glyphs for one style, resolved from a skin.
#[derive(Clone)]
pub struct Border<'a> {
    style: String,
    pub tl: &'a str,
    pub tr: &'a str,
    pub bl: &'a str,
    pub br: &'a str,
    pub h: &'a str,
    pub v: &'a str,
    pub tee_l: &'a str,
    pub tee_r: &'a str,
    pub cross: &'a str,
}

impl Border<'_> {
    /// Skin slot name for one border part (`tl`, `h`, `tee_l`, …), so a
    /// renderer can attribute the cells it paints to the slot it read.
    pub fn slot(&self, part: &str) -> String {
        format!("border.{}.{part}", self.style)
    }
}

/// Resolve a border style name (unknown names fall back to light).
pub fn border<'a>(skin: &'a Skin, style: &str) -> Border<'a> {
    let style = match style {
        "rounded" | "light" | "heavy" | "double" | "ascii" => style,
        _ => "light",
    };
    Border {
        style: style.to_string(),
        tl: skin.glyph(&format!("border.{style}.tl")),
        tr: skin.glyph(&format!("border.{style}.tr")),
        bl: skin.glyph(&format!("border.{style}.bl")),
        br: skin.glyph(&format!("border.{style}.br")),
        h: skin.glyph(&format!("border.{style}.h")),
        v: skin.glyph(&format!("border.{style}.v")),
        tee_l: skin.glyph(&format!("border.{style}.tee_l")),
        tee_r: skin.glyph(&format!("border.{style}.tee_r")),
        cross: skin.glyph(&format!("border.{style}.cross")),
    }
}

fn char_width(ch: char) -> usize {
    let mut buf = [0u8; 4];
    width_of(ch.encode_utf8(&mut buf))
}

fn is_rule(ch: char) -> bool {
    matches!(ch, '─' | '━' | '═' | '-')
}

/// Fit one line to display width `w`: extend the last rule run when short,
/// pad with spaces otherwise, truncate when long. Bracketed controls keep
/// both caps when they are clipped (`[`/`]` survive a narrow bake).
pub fn fit_line(line: &str, w: usize) -> String {
    fit_line_parts(line, w).into_iter().map(|(ch, _)| ch).collect()
}

/// [`fit_line`] with the source char index of every output char, so a line
/// painter can attribute each cell to the piece that produced it (`None` is
/// padding the fit inserted).
fn fit_line_parts(line: &str, w: usize) -> Vec<(char, Option<usize>)> {
    let dw = width_of(line);
    let chars: Vec<char> = line.chars().collect();
    if dw > w {
        let capped = w >= 2 && chars.first() == Some(&'[') && chars.last() == Some(&']');
        let (start, end) = if capped {
            (1, chars.len() - 1)
        } else {
            (0, chars.len())
        };
        let mut out: Vec<(char, Option<usize>)> = Vec::new();
        let mut acc = 0;
        if capped {
            out.push((chars[0], Some(0)));
            acc = 2;
        }
        for (i, ch) in chars.iter().enumerate().take(end).skip(start) {
            let ch = *ch;
            let cw = char_width(ch);
            if acc + cw > w {
                break;
            }
            out.push((ch, Some(i)));
            acc += cw;
        }
        if capped {
            out.push((chars[chars.len() - 1], Some(chars.len() - 1)));
        }
        return out;
    }
    if dw == w {
        return chars.into_iter().enumerate().map(|(i, ch)| (ch, Some(i))).collect();
    }
    let mut run_start: Option<usize> = None;
    let mut run_end = 0;
    let mut i = 0;
    while i < chars.len() {
        if is_rule(chars[i]) {
            let s = i;
            while i < chars.len() && chars[i] == chars[s] {
                i += 1;
            }
            run_start = Some(s);
            run_end = i;
        } else {
            i += 1;
        }
    }
    let mut out: Vec<(char, Option<usize>)> = match run_start {
        Some(_) => chars[..run_end]
            .iter()
            .enumerate()
            .map(|(i, ch)| (*ch, Some(i)))
            .collect(),
        None => chars
            .iter()
            .enumerate()
            .map(|(i, ch)| (*ch, Some(i)))
            .collect(),
    };
    if let Some(s) = run_start {
        let need = w - dw;
        let fill = chars[s];
        out.extend(std::iter::repeat_n((fill, Some(s)), need));
        out.extend(
            chars[run_end..]
                .iter()
                .enumerate()
                .map(|(i, ch)| (*ch, Some(run_end + i))),
        );
        out
    } else {
        out.extend(std::iter::repeat_n((' ', None), w - dw));
        out
    }
}

/// Truncate `s` to `w` display cells with a trailing `…` when it does not
/// fit. Wide glyphs are never split.
pub fn ellipsize(s: &str, w: usize) -> String {
    if w == 0 {
        return String::new();
    }
    if width_of(s) <= w {
        return s.to_string();
    }
    if w == 1 {
        return "…".to_string();
    }
    let mut out = String::new();
    let mut acc = 0;
    for ch in s.chars() {
        let cw = char_width(ch);
        if acc + cw > w - 1 {
            break;
        }
        out.push(ch);
        acc += cw;
    }
    out.push('…');
    out
}

/// Greedy word wrap by display width. Bounded so a hostile string cannot
/// allocate an unbounded line list.
pub fn wrap(s: &str, w: usize) -> Vec<String> {
    const MAX_LINES: usize = 64;
    if w == 0 {
        return Vec::new();
    }
    let mut lines = Vec::new();
    let mut line = String::new();
    for word in s.split_whitespace() {
        let sep = usize::from(!line.is_empty());
        if width_of(&line) + sep + width_of(word) <= w {
            if sep == 1 {
                line.push(' ');
            }
            line.push_str(word);
            continue;
        }
        if !line.is_empty() {
            lines.push(std::mem::take(&mut line));
            if lines.len() >= MAX_LINES {
                return lines;
            }
        }
        // Hard-break a word wider than the line.
        let mut chunk = String::new();
        let mut acc = 0;
        for ch in word.chars() {
            let cw = char_width(ch);
            if acc + cw > w {
                lines.push(std::mem::take(&mut chunk));
                if lines.len() >= MAX_LINES {
                    return lines;
                }
                acc = 0;
            }
            chunk.push(ch);
            acc += cw;
        }
        line = chunk;
    }
    if !line.is_empty() {
        lines.push(line);
    }
    lines
}
