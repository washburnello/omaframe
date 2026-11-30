//! Extended palette glyph tables, one tab per toolbar section.
//!
//! Every entry must be exactly one terminal cell wide (`unicode-width == 1`,
//! enforced by test): a wide glyph would break the palette's two-column click
//! mapping. Font coverage is not checked — tofu is a font-installation matter.

use unicode_width::UnicodeWidthStr;

/// Display width in terminal cells.
pub fn width_of(s: &str) -> usize {
    s.width()
}

/// Seed-list length of [`symbols_tab`] (the unshifted ASCII punctuations).
pub const SYMBOLS_SEED: usize = 11;
/// Appended single-width extras in [`symbols_tab`].
pub const SYMBOLS_EXTRA: usize = 122;
/// Seed-list length of [`outlines_tab`].
pub const OUTLINES_SEED: usize = 27;
/// Appended single-width extras in [`outlines_tab`].
pub const OUTLINES_EXTRA: usize = 22;
/// Seed-list length of [`blocks_tab`].
pub const BLOCKS_SEED: usize = 21;
/// Appended single-width extras in [`blocks_tab`].
pub const BLOCKS_EXTRA: usize = 20;

/// Shift-key punctuations (US keyboard), shown on the Basic tab.
pub const BASIC_SHIFT_PUNCT: [char; 21] = [
    '~', '!', '@', '#', '$', '%', '^', '&', '*', '(', ')', '_', '+', '{',
    '}', '|', ':', '"', '<', '>', '?',
];

fn strings(list: &[impl ToString]) -> Vec<String> {
    list.iter().map(ToString::to_string).collect()
}

/// Basic tab: letters, numbers, then the shift-key punctuations.
pub fn basic_tab() -> Vec<String> {
    ('A'..='Z')
        .chain('a'..='z')
        .chain('0'..='9')
        .chain(BASIC_SHIFT_PUNCT)
        .map(|c| c.to_string())
        .collect()
}

/// Symbols tab: the 11 unshifted ASCII punctuations first, then arrows,
/// triangles, bullets, diamonds, stars, math, ellipses and other marks.
pub fn symbols_tab() -> Vec<String> {
    let mut out = strings(&['\'', ',', '-', '.', '/', ';', '=', '[', '\\', ']', '`']);
    out.extend(strings(&[
        // Arrows.
        "←", "↑", "→", "↓", "↔", "↕",
        // Triangles (up / right / down / left).
        "▲", "△", "▴", "▵", "▶", "▷", "▸", "►", "▼", "▽", "▾", "▿", "◀",
        "◁", "◂", "◄",
        // Bullets / dots.
        "·", "•", "◦", "‣", "⁕", "●", "○", "◉", "◎", "◌",
        // Diamonds / squares.
        "◆", "◇", "◈", "■", "□", "▪", "▫", "▬", "▭",
        // Stars / suits / checks.
        "★", "☆", "♠", "♥", "♦", "♣", "✓", "✗", "✕", "☐", "☑", "☒",
        // Math.
        "±", "×", "÷", "≠", "≈", "∞", "√", "∑", "π",
        // Misc.
        "⌂", "§", "¶", "©", "®", "°",
        // Ellipses (U+2026 + math ellipse runs for leaders/gaps).
        "…", "⋯", "⋮", "⋰", "⋱",
        // Double / diagonal / tailed arrows (flow direction).
        "⇒", "⇐", "⇑", "⇓", "↗", "↘", "↙", "↖", "↦", "↤", "⤴",
        "⤵",
        // Corner triangles.
        "◢", "◣", "◥", "◤",
        // Framed / checkered squares.
        "▣", "▤", "▥", "▦", "▧", "▨", "▩",
        // Circle segments (single-cell progress/pie).
        "◐", "◑", "◒", "◓", "◔", "◕",
        // Diamonds / hexagons.
        "⬥", "⬧", "⬨", "⬗", "⬘", "⬙", "⬚", "⬢", "⬣",
        // Quotes / reference marks.
        "«", "»", "‹", "›", "‰", "†", "‡", "№", "⌘", "⏎", "␣",
    ]));
    out
}

/// Outlines tab: line and box glyphs, then heavy corners, double junctions,
/// dashes, and mixed-weight junctions + half runs.
pub fn outlines_tab() -> Vec<String> {
    let mut out = strings(&[
        "─", "│", "┌", "┐", "└", "┘", "├", "┤", "┬", "┴", "┼", "╭", "╮",
        "╰", "╯", "━", "┃", "═", "║", "╔", "╗", "╱", "╲", "╳", "+", "-",
        "|",
    ]);
    out.extend(strings(&[
        // Heavy corners.
        "┏", "┓", "┗", "┛",
        // Double junctions.
        "╠", "╣", "╦", "╩", "╬",
        // Dashes (light double-dash / triple-dash / heavy variants).
        "┄", "┅", "┆", "┈", "┊",
        // Single/double junctions + half runs (mixed-weight frames).
        "╞", "╡", "╪", "╫", "╤", "╧", "╟", "╢",
    ]));
    out
}

/// Blocks tab: shades/quadrants/levels, partial blocks, and the braille
/// loader set (blank, ten spinner frames, full).
pub fn blocks_tab() -> Vec<String> {
    let mut out = strings(&[
        "█", "▓", "▒", "░", "▀", "▄", "▌", "▐", "▖", "▗", "▘", "▝", "▚",
        "▞", "▟", "▁", "▂", "▃", "▅", "▆", "▇",
    ]);
    out.extend(strings(&[
        "▔", "▕", "▏", "▎", "▍", "▊", "▋", "▉",
        "⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏",
        "⠀", "⣿",
    ]));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn assert_width_one(tab: &[String]) {
        for s in tab {
            assert_eq!(
                width_of(s),
                1,
                "palette glyph {s:?} (U+{:04X}) is not single-width",
                s.chars().next().unwrap_or('\0') as u32
            );
        }
    }

    #[test]
    fn every_entry_is_single_width() {
        assert_width_one(&basic_tab());
        assert_width_one(&symbols_tab());
        assert_width_one(&outlines_tab());
        assert_width_one(&blocks_tab());
    }

    #[test]
    fn tabs_partition_ascii_punctuation_once() {
        let basic = basic_tab();
        let letters: Vec<String> =
            ('A'..='Z').chain('a'..='z').map(|c| c.to_string()).collect();
        let numbers: Vec<String> = ('0'..='9').map(|c| c.to_string()).collect();
        let shift: Vec<String> = BASIC_SHIFT_PUNCT.iter().map(|c| c.to_string()).collect();
        assert_eq!(&basic[..52], &letters[..]);
        assert_eq!(&basic[52..62], &numbers[..]);
        assert_eq!(&basic[62..], &shift[..]);

        // Every ASCII punctuation lives on exactly one of Basic / Symbols.
        let sym = symbols_tab();
        for c in BASIC_SHIFT_PUNCT {
            assert!(!sym.contains(&c.to_string()), "{c:?} duplicated in Symbols");
        }
        for c in ['\'', ',', '-', '.', '/', ';', '=', '[', '\\', ']', '`'] {
            assert!(sym.contains(&c.to_string()), "{c:?} missing from Symbols");
        }
        assert_eq!(sym.len(), SYMBOLS_SEED + SYMBOLS_EXTRA);

        let outlines = outlines_tab();
        assert_eq!(outlines.len(), OUTLINES_SEED + OUTLINES_EXTRA);
        let blocks = blocks_tab();
        assert_eq!(blocks.len(), BLOCKS_SEED + BLOCKS_EXTRA);
    }
}
