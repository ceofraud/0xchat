//! mIRC formatting codes: parsing `` bold / `` color / ``
//! italic / `` underline / `` reverse / `` reset into styled
//! runs, the 16-color and extended (16-98) palettes, stable per-nick colors,
//! and code-preserving clipping.
//!
//! Rendering-crate agnostic: a frontend maps [`StyledRun`]'s [`Rgb`] to its
//! own color type and lays the runs out however it draws rich text.

use crate::color::Rgb;

/// The mIRC-style per-nick color palette. Bright shades for dark themes,
/// deep shades for the light (mIRC classic) theme.
pub const NICK_COLORS_DARK: [(u8, u8, u8); 12] = [
    (225, 110, 110), // red
    (120, 200, 120), // green
    (110, 160, 230), // blue
    (190, 130, 230), // purple
    (230, 160, 90),  // orange
    (215, 205, 110), // yellow
    (110, 205, 215), // cyan
    (230, 130, 190), // pink
    (160, 215, 110), // lime
    (110, 190, 160), // teal
    (140, 160, 200), // steel
    (190, 140, 105), // brown
];

pub const NICK_COLORS_LIGHT: [(u8, u8, u8); 12] = [
    (178, 34, 34),  // red
    (34, 139, 34),  // green
    (30, 80, 180),  // blue
    (128, 40, 180), // purple
    (200, 100, 20), // orange
    (150, 130, 10), // yellow
    (20, 140, 150), // cyan
    (200, 60, 140), // pink
    (100, 160, 30), // lime
    (20, 130, 100), // teal
    (60, 90, 160),  // steel
    (150, 90, 50),  // brown
];

/// mIRC-style per-nick color: a stable hash of the nick picks one entry from
/// the palette (bright shades on dark themes, deep shades on light themes),
/// so a nick always renders in the same color across the transcript.
pub fn nick_color(nick: &str, dark: bool) -> Rgb {
    let mut h: u32 = 0;
    for b in nick.bytes() {
        h = h.wrapping_mul(31).wrapping_add(b as u32);
    }
    let palette = if dark {
        NICK_COLORS_DARK
    } else {
        NICK_COLORS_LIGHT
    };
    let (r, g, b) = palette[h as usize % palette.len()];
    Rgb::new(r, g, b)
}

/// One run of text with the mIRC formatting attributes active for it.
#[derive(Debug, Clone, PartialEq)]
pub struct MircSeg {
    pub text: String,
    pub bold: bool,
    pub italic: bool,
    pub underline: bool,
    /// mIRC color index (0–15) for the foreground, if set.
    pub color: Option<u8>,
    /// mIRC color index for the background, if set.
    pub bg: Option<u8>,
}

/// Split `text` on mIRC formatting codes — `\x02` bold, `\x1d` italic,
/// `\x1f` underline, `\x03` color (with optional `,bg`), `\x16` reverse
/// (swaps fg/bg), `\x0f` reset — into styled runs. Codes are toggles
/// (mIRC-style); a `\x03` with no digits resets the color. `\x04` hex
/// color, `\x11` monospace and `\x1e` strikethrough are removed unstyled.
pub fn parse_mirc_codes(s: &str) -> Vec<MircSeg> {
    fn push_seg(
        out: &mut Vec<MircSeg>,
        buf: &mut String,
        bold: bool,
        italic: bool,
        underline: bool,
        fg: Option<u8>,
        bg: Option<u8>,
    ) {
        if !buf.is_empty() {
            out.push(MircSeg {
                text: std::mem::take(buf),
                bold,
                italic,
                underline,
                color: fg,
                bg,
            });
        }
    }

    let mut out = Vec::new();
    let mut buf = String::new();
    let mut bold = false;
    let mut italic = false;
    let mut underline = false;
    let mut fg: Option<u8> = None;
    let mut bg: Option<u8> = None;

    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\u{2}' => {
                push_seg(&mut out, &mut buf, bold, italic, underline, fg, bg);
                bold = !bold;
            }
            // not rendered, but never shown as text: see take_hex_color
            '\u{4}' => {
                take_hex_color(&mut chars);
            }
            '\u{11}' | '\u{1e}' => {}
            '\u{1d}' => {
                push_seg(&mut out, &mut buf, bold, italic, underline, fg, bg);
                italic = !italic;
            }
            '\u{1f}' => {
                push_seg(&mut out, &mut buf, bold, italic, underline, fg, bg);
                underline = !underline;
            }
            '\u{16}' => {
                push_seg(&mut out, &mut buf, bold, italic, underline, fg, bg);
                std::mem::swap(&mut fg, &mut bg);
            }
            '\u{0f}' => {
                push_seg(&mut out, &mut buf, bold, italic, underline, fg, bg);
                bold = false;
                italic = false;
                underline = false;
                fg = None;
                bg = None;
            }
            '\u{3}' => {
                push_seg(&mut out, &mut buf, bold, italic, underline, fg, bg);
                // up to two digits: foreground color
                let mut digits = String::new();
                while digits.len() < 2 {
                    match chars.peek() {
                        Some(d) if d.is_ascii_digit() => {
                            digits.push(*d);
                            chars.next();
                        }
                        _ => break,
                    }
                }
                let fgv: Option<u8> = digits.parse().ok();
                // optional `,bg`: comma + up to two digits
                let mut bgv: Option<u8> = None;
                if continues_with_bg(&chars, !digits.is_empty()) {
                    chars.next();
                    let mut bdigits = String::new();
                    while bdigits.len() < 2 {
                        match chars.peek() {
                            Some(d) if d.is_ascii_digit() => {
                                bdigits.push(*d);
                                chars.next();
                            }
                            _ => break,
                        }
                    }
                    bgv = bdigits.parse().ok();
                }
                // color 99 = "default" (no color); no-bg code leaves bg in
                // place until explicit change or reset (bare \x03/\x0f)
                match fgv {
                    Some(v) => {
                        fg = if v == 99 { None } else { Some(v) };
                        if let Some(b) = bgv {
                            bg = if b == 99 { None } else { Some(b) };
                        }
                    }
                    None => {
                        fg = None;
                        bg = None;
                    }
                }
            }
            _ => buf.push(c),
        }
    }
    push_seg(&mut out, &mut buf, bold, italic, underline, fg, bg);
    out
}

/// Consume the arguments of a `\x04` hex color code (`RRGGBB[,RRGGBB]`)
/// and return them. A `\x04` without six hex digits is a bare reset and
/// consumes nothing. Hex colors aren't rendered, only kept out of the text.
fn take_hex_color(chars: &mut std::iter::Peekable<std::str::Chars<'_>>) -> String {
    fn hex6(chars: &std::iter::Peekable<std::str::Chars<'_>>, skip: usize) -> bool {
        let mut ahead = chars.clone().skip(skip);
        (0..6).all(|_| ahead.next().is_some_and(|c| c.is_ascii_hexdigit()))
    }
    let mut taken = String::new();
    if !hex6(chars, 0) {
        return taken;
    }
    taken.extend(chars.by_ref().take(6));
    let mut ahead = chars.clone();
    if ahead.next() == Some(',') && hex6(chars, 1) {
        taken.extend(chars.by_ref().take(7));
    }
    taken
}

/// Whether a `\x03` color code goes on to a `,<bg>` part: only after a
/// foreground, and only when a digit follows the comma. Otherwise the comma
/// is ordinary text — `"\x0304red\x03, blue"` keeps its comma.
fn continues_with_bg(chars: &std::iter::Peekable<std::str::Chars<'_>>, had_fg: bool) -> bool {
    let mut ahead = chars.clone();
    had_fg && ahead.next() == Some(',') && ahead.next().is_some_and(|d| d.is_ascii_digit())
}

/// Remove mIRC formatting codes, keeping only the visible text. For
/// plain-text widgets (topic bar, channel browser) where styled runs don't
/// apply.
pub fn strip_mirc_codes(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\u{2}' | '\u{1d}' | '\u{1f}' | '\u{16}' | '\u{0f}' | '\u{11}' | '\u{1e}' => {}
            '\u{4}' => {
                take_hex_color(&mut chars);
            }
            '\u{3}' => {
                let mut skip = 0;
                while skip < 2 {
                    match chars.peek() {
                        Some(d) if d.is_ascii_digit() => {
                            chars.next();
                            skip += 1;
                        }
                        _ => break,
                    }
                }
                if continues_with_bg(&chars, skip > 0) {
                    chars.next();
                    let mut skip = 0;
                    while skip < 2 {
                        match chars.peek() {
                            Some(d) if d.is_ascii_digit() => {
                                chars.next();
                                skip += 1;
                            }
                            _ => break,
                        }
                    }
                }
            }
            _ => out.push(c),
        }
    }
    out
}

/// Clip `s` to at most `max` characters, appending `…` when anything was
/// cut. Char-boundary safe (never splits a multi-byte char); used to keep
/// the channel-browser columns aligned (monospace, fixed width).
pub fn clip_chars(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        s.to_string()
    } else {
        let mut clipped: String = s.chars().take(max.saturating_sub(1)).collect();
        clipped.push('…');
        clipped
    }
}

/// Clip `s` to at most `max` *visible* characters, preserving mIRC codes
/// (they don't count toward the limit) so the result still styles via
/// [`parse_mirc_codes`]. On cut, emits a `\x0f` reset before `…` so the
/// ellipsis never inherits a half-open style. Char-boundary safe.
pub fn clip_mirc_codes(s: &str, max: usize) -> String {
    if strip_mirc_codes(s).chars().count() <= max {
        return s.to_string();
    }
    let mut out = String::with_capacity(s.len());
    let mut visible = 0usize;
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\u{2}' | '\u{1d}' | '\u{1f}' | '\u{16}' | '\u{0f}' | '\u{11}' | '\u{1e}' => {
                out.push(c)
            }
            '\u{4}' => {
                out.push(c);
                out.push_str(&take_hex_color(&mut chars));
            }
            '\u{3}' => {
                out.push(c);
                let mut skip = 0;
                while skip < 2 {
                    match chars.peek() {
                        Some(d) if d.is_ascii_digit() => {
                            out.push(*d);
                            chars.next();
                            skip += 1;
                        }
                        _ => break,
                    }
                }
                if continues_with_bg(&chars, skip > 0) {
                    out.push(',');
                    chars.next();
                    let mut skip = 0;
                    while skip < 2 {
                        match chars.peek() {
                            Some(d) if d.is_ascii_digit() => {
                                out.push(*d);
                                chars.next();
                                skip += 1;
                            }
                            _ => break,
                        }
                    }
                }
            }
            _ => {
                if visible >= max.saturating_sub(1) {
                    out.push('\u{0f}');
                    out.push('…');
                    return out;
                }
                out.push(c);
                visible += 1;
            }
        }
    }
    out
}

/// mIRC extended colors 16–98: fixed RGB, same for every user regardless of
/// theme (unlike 0–15, user-configurable). Nei's table from
/// modern.ircdocs.horse. Index 99 ("default") is handled by the parser.
const EXTENDED_MIRC_COLORS: [u32; 83] = [
    0x470000, 0x472100, 0x474700, 0x324700, 0x004700, 0x00472c, 0x004747, 0x002747, 0x000047,
    0x2e0047, 0x470047, 0x47002a, // 16-27
    0x740000, 0x743a00, 0x747400, 0x517400, 0x007400, 0x007449, 0x007474, 0x004074, 0x000074,
    0x4b0074, 0x740074, 0x740045, // 28-39
    0xb50000, 0xb56300, 0xb5b500, 0x7db500, 0x00b500, 0x00b571, 0x00b5b5, 0x0063b5, 0x0000b5,
    0x7500b5, 0xb500b5, 0xb5006b, // 40-51
    0xff0000, 0xff8c00, 0xffff00, 0xb2ff00, 0x00ff00, 0x00ffa0, 0x00ffff, 0x008cff, 0x0000ff,
    0xa500ff, 0xff00ff, 0xff0098, // 52-63
    0xff5959, 0xffb459, 0xffff71, 0xcfff60, 0x6fff6f, 0x65ffc9, 0x6dffff, 0x59b4ff, 0x5959ff,
    0xc459ff, 0xff66ff, 0xff59bc, // 64-75
    0xff9c9c, 0xffd39c, 0xffff9c, 0xe2ff9c, 0x9cff9c, 0x9cffdb, 0x9cffff, 0x9cd3ff, 0x9c9cff,
    0xdc9cff, 0xff9cff, 0xff94d3, // 76-87
    0x000000, 0x131313, 0x282828, 0x363636, 0x4d4d4d, 0x656565, 0x818181, 0x9f9f9f, 0xbcbcbc,
    0xe2e2e2, 0xffffff, // 88-98
];

/// The classic mIRC 16-color palette, darkened on light theme for
/// legibility. 16–98 map to the fixed extended colors ([`EXTENDED_MIRC_COLORS`]).
pub fn mirc_color(idx: u8, dark: bool) -> Rgb {
    if (16..=98).contains(&idx) {
        return Rgb::from_hex(EXTENDED_MIRC_COLORS[usize::from(idx) - 16]);
    }
    const DARK: [(u8, u8, u8); 16] = [
        (255, 255, 255), // 0 white
        (0, 0, 0),       // 1 black
        (0, 0, 127),     // 2 navy
        (0, 147, 0),     // 3 green
        (255, 0, 0),     // 4 red
        (127, 0, 0),     // 5 maroon
        (156, 0, 156),   // 6 purple
        (252, 127, 0),   // 7 orange
        (255, 255, 0),   // 8 yellow
        (0, 252, 0),     // 9 light green
        (0, 147, 147),   // 10 teal
        (0, 255, 255),   // 11 light cyan
        (0, 0, 252),     // 12 light blue
        (255, 0, 255),   // 13 pink
        (127, 127, 127), // 14 gray
        (210, 210, 210), // 15 light gray
    ];
    const LIGHT: [(u8, u8, u8); 16] = [
        (40, 40, 40),    // 0 white → dark gray
        (0, 0, 0),       // 1 black
        (0, 0, 160),     // 2 navy
        (0, 130, 0),     // 3 green
        (200, 0, 0),     // 4 red
        (140, 0, 0),     // 5 maroon
        (160, 0, 160),   // 6 purple
        (200, 110, 0),   // 7 orange
        (170, 140, 0),   // 8 yellow → darker
        (0, 160, 0),     // 9 light green → darker
        (0, 130, 130),   // 10 teal
        (0, 150, 150),   // 11 light cyan → darker
        (0, 0, 200),     // 12 light blue → darker
        (200, 0, 200),   // 13 pink → darker
        (110, 110, 110), // 14 gray
        (80, 80, 80),    // 15 light gray → mid gray
    ];
    let (r, g, b) = if dark { DARK } else { LIGHT }[usize::from(idx % 16)];
    Rgb::new(r, g, b)
}

/// One run of transcript text with fully-resolved styling: color, optional
/// highlight background, bold/italic/underline. Rendering-crate agnostic.
#[derive(Clone, Debug, PartialEq)]
pub struct StyledRun {
    pub text: String,
    pub color: Rgb,
    pub bg: Option<Rgb>,
    pub bold: bool,
    pub italic: bool,
    pub underline: bool,
}

/// The theme colors [`style_line`] falls back to when a line (or a run
/// within it) carries no explicit mIRC color code.
pub struct BaseColors {
    pub default: Rgb,
    pub weak: Rgb,
}

/// Expand mIRC formatting codes in `text` into styled runs, resetting to
/// `base` where no color is active, with `base_italic` as baseline (used for
/// italic `/me` lines). For rendering plain mIRC text outside `style_line`'s
/// line classification (e.g. a WHOIS realname or topic string).
pub fn runs_from_mirc(text: &str, base: Rgb, dark: bool, base_italic: bool) -> Vec<StyledRun> {
    parse_mirc_codes(text)
        .into_iter()
        .map(|seg| StyledRun {
            color: seg.color.map_or(base, |i| mirc_color(i, dark)),
            bg: seg.bg.map(|i| mirc_color(i, dark)),
            bold: seg.bold,
            italic: seg.italic || base_italic,
            underline: seg.underline,
            text: seg.text,
        })
        .collect()
}

/// One unformatted, non-italic, non-underlined run — the shape of a `<nick>`
/// or `[tag]` marker segment.
pub fn plain_run(text: impl Into<String>, color: Rgb, italic: bool) -> StyledRun {
    StyledRun {
        text: text.into(),
        color,
        bg: None,
        bold: false,
        italic,
        underline: false,
    }
}
