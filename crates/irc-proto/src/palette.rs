//! GUI-framework-agnostic color palette shared by every frontend (each
//! builds its own widget styling from this; see `ui-egui/src/theme/mod.rs`).
//! WCAG contrast is guaranteed here, defined once.

use crate::color::Rgb;

/// Which built-in theme is active. `Palette::dark` is the derived
/// two-valued view frontends' dark/light-only plumbing still needs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Variant {
    Light,
    Dark,
    Darcula,
}

impl Variant {
    pub const fn is_dark(self) -> bool {
        !matches!(self, Variant::Light)
    }
}

/// A fully-resolved set of colors for one theme mode.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Palette {
    pub variant: Variant,
    pub dark: bool,
    /// App and transcript backdrop.
    pub bg: Rgb,
    /// Side panels, modal windows, menus.
    pub surface: Rgb,
    /// Hover fill.
    pub raised: Rgb,
    /// Selected-row fill — neutral, not accent (accent is reserved for the
    /// marker bar and focus/selection outlines).
    pub sel: Rgb,
    /// TextEdit / progress-trough well.
    pub well: Rgb,
    /// Hairline dividers.
    pub border: Rgb,
    /// Window edges, focused-control outlines.
    pub border_strong: Rgb,
    pub text: Rgb,
    /// Secondary labels: counts, host:port, timestamps that must stay legible.
    pub text_muted: Rgb,
    /// Decorative only (e.g. very light hints) — not guaranteed to clear 4.5:1.
    pub text_faint: Rgb,
    pub accent: Rgb,
    /// Text/icon color to place on top of an `accent`-filled surface.
    pub on_accent: Rgb,
    pub success: Rgb,
    pub warning: Rgb,
    pub danger: Rgb,
}

/// Build the palette for a theme variant.
pub const fn palette(v: Variant) -> Palette {
    match v {
        Variant::Dark => Palette {
            variant: Variant::Dark,
            dark: true,
            bg: Rgb::new(0x0E, 0x0F, 0x11),
            surface: Rgb::new(0x14, 0x15, 0x18),
            raised: Rgb::new(0x1E, 0x20, 0x24),
            sel: Rgb::new(0x24, 0x27, 0x2C),
            well: Rgb::new(0x08, 0x09, 0x0A),
            border: Rgb::new(0x26, 0x28, 0x2D),
            border_strong: Rgb::new(0x38, 0x3B, 0x42),
            text: Rgb::new(0xE6, 0xE7, 0xE9),
            text_muted: Rgb::new(0xA0, 0xA3, 0xA9),
            text_faint: Rgb::new(0x79, 0x7D, 0x85),
            // brand copper, lightened for 4.5:1 on this backdrop (6.04:1)
            accent: Rgb::new(0xE2, 0x70, 0x3A),
            on_accent: Rgb::new(0x0B, 0x0C, 0x0E),
            success: SUCCESS,
            warning: WARNING,
            danger: DANGER,
        },
        Variant::Light => Palette {
            variant: Variant::Light,
            dark: false,
            bg: Rgb::new(0xF7, 0xF7, 0xF8),
            surface: Rgb::new(0xFF, 0xFF, 0xFF),
            raised: Rgb::new(0xED, 0xEE, 0xF0),
            sel: Rgb::new(0xE6, 0xE8, 0xEB),
            well: Rgb::new(0xFF, 0xFF, 0xFF),
            border: Rgb::new(0xE1, 0xE2, 0xE5),
            border_strong: Rgb::new(0xC9, 0xCB, 0xD0),
            text: Rgb::new(0x16, 0x17, 0x1A),
            text_muted: Rgb::new(0x5C, 0x60, 0x67),
            text_faint: Rgb::new(0x8A, 0x8E, 0x96),
            // brand copper, darkened for 4.5:1 on this backdrop (5.63:1)
            accent: Rgb::new(0xA8, 0x43, 0x1A),
            on_accent: Rgb::new(0xFF, 0xFF, 0xFF),
            success: SUCCESS_LIGHT,
            warning: WARNING_LIGHT,
            danger: DANGER_LIGHT,
        },
        // JetBrains' Darcula, nudged where stock hex falls short of the
        // floor: text #A9B7C6 6.93:1 (floor 7.0), muted #808080 3.58:1
        // (floor 4.5), shared DANGER 3.81:1 (floor 4.5, see DANGER_DARCULA).
        Variant::Darcula => Palette {
            variant: Variant::Darcula,
            dark: true,
            bg: Rgb::new(0x2B, 0x2B, 0x2B),
            surface: Rgb::new(0x3C, 0x3F, 0x41),
            raised: Rgb::new(0x4C, 0x50, 0x52),
            sel: Rgb::new(0x4E, 0x52, 0x54),
            well: Rgb::new(0x45, 0x49, 0x4A),
            border: Rgb::new(0x32, 0x32, 0x32),
            border_strong: Rgb::new(0x55, 0x55, 0x55),
            text: Rgb::new(0xB3, 0xC0, 0xCE),
            text_muted: Rgb::new(0x9B, 0xA3, 0xAD),
            text_faint: Rgb::new(0x6E, 0x76, 0x81),
            accent: Rgb::new(0x58, 0x9D, 0xF6),
            on_accent: Rgb::new(0x1E, 0x1F, 0x22),
            success: SUCCESS,
            warning: WARNING,
            danger: DANGER_DARCULA,
        },
    }
}

// Dark-mode RGB, pinned by `session_status_color_mirrors_status_bar`. WARNING
// is ~1.9:1 on white — illegible — so light-mode call sites must route
// through `for_mode`/`Palette::warning`, never the constant directly.

pub const SUCCESS: Rgb = Rgb::new(80, 200, 120);
pub const WARNING: Rgb = Rgb::new(240, 190, 80);
pub const DANGER: Rgb = Rgb::new(220, 90, 90);

const SUCCESS_LIGHT: Rgb = Rgb::new(0x1E, 0x7A, 0x45);
const WARNING_LIGHT: Rgb = Rgb::new(0x8A, 0x5A, 0x00);
const DANGER_LIGHT: Rgb = Rgb::new(0xB3, 0x26, 0x1E);

/// DANGER is 3.81:1 on Darcula's `#2B2B2B` (floor 4.5); JetBrains' own error
/// red clears it at 5.10:1. SUCCESS/WARNING need no Darcula twin.
const DANGER_DARCULA: Rgb = Rgb::new(0xFF, 0x6B, 0x68);

/// Brand copper brightened for 4.5:1 on Darcula's `#2B2B2B` (4.99:1) — the
/// `Dark` variant's copper falls short there (4.46:1). Pairs with Darcula's
/// `on_accent` (5.81:1 against it).
pub const DARCULA_COPPER: Rgb = Rgb::new(0xE8, 0x7C, 0x48);

/// Map a semantic constant to the twin legible on the current backdrop;
/// other colors pass through unchanged.
pub fn for_mode(v: Variant, c: Rgb) -> Rgb {
    match v {
        Variant::Dark => c,
        Variant::Light => {
            if c == SUCCESS {
                SUCCESS_LIGHT
            } else if c == WARNING {
                WARNING_LIGHT
            } else if c == DANGER {
                DANGER_LIGHT
            } else {
                c
            }
        }
        Variant::Darcula => {
            if c == DANGER {
                DANGER_DARCULA
            } else {
                c
            }
        }
    }
}

/// WCAG relative luminance of an sRGB color (0.0 = black, 1.0 = white).
fn relative_luminance(c: Rgb) -> f64 {
    fn chan(v: u8) -> f64 {
        let v = v as f64 / 255.0;
        if v <= 0.03928 {
            v / 12.92
        } else {
            ((v + 0.055) / 1.055).powf(2.4)
        }
    }
    0.2126 * chan(c.r) + 0.7152 * chan(c.g) + 0.0722 * chan(c.b)
}

/// WCAG contrast ratio between two colors, always >= 1.0.
pub fn contrast(a: Rgb, b: Rgb) -> f64 {
    let (la, lb) = (relative_luminance(a), relative_luminance(b));
    let (hi, lo) = if la > lb { (la, lb) } else { (lb, la) };
    (hi + 0.05) / (lo + 0.05)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn theme_palette_meets_contrast_floor() {
        for v in [Variant::Light, Variant::Dark, Variant::Darcula] {
            let p = palette(v);
            assert!(
                contrast(p.text, p.bg) >= 7.0,
                "{v:?}: text/bg contrast too low: {}",
                contrast(p.text, p.bg)
            );
            assert!(
                contrast(p.text_muted, p.bg) >= 4.5,
                "{v:?}: text_muted/bg contrast too low: {}",
                contrast(p.text_muted, p.bg)
            );
            assert!(
                contrast(p.accent, p.bg) >= 4.5,
                "{v:?}: accent/bg contrast too low: {}",
                contrast(p.accent, p.bg)
            );
            assert!(
                contrast(p.on_accent, p.accent) >= 4.5,
                "{v:?}: on_accent/accent contrast too low: {}",
                contrast(p.on_accent, p.accent)
            );
            for (name, c) in [
                ("success", p.success),
                ("warning", p.warning),
                ("danger", p.danger),
            ] {
                assert!(
                    contrast(c, p.bg) >= 4.5,
                    "{v:?}: {name}/bg contrast too low: {}",
                    contrast(c, p.bg)
                );
            }
        }
    }

    #[test]
    fn for_mode_maps_only_the_semantic_constants() {
        assert_eq!(for_mode(Variant::Dark, SUCCESS), SUCCESS);
        assert_eq!(for_mode(Variant::Dark, WARNING), WARNING);
        assert_eq!(for_mode(Variant::Dark, DANGER), DANGER);

        assert_eq!(for_mode(Variant::Light, SUCCESS), SUCCESS_LIGHT);
        assert_eq!(for_mode(Variant::Light, WARNING), WARNING_LIGHT);
        assert_eq!(for_mode(Variant::Light, DANGER), DANGER_LIGHT);

        assert_eq!(for_mode(Variant::Darcula, SUCCESS), SUCCESS);
        assert_eq!(for_mode(Variant::Darcula, WARNING), WARNING);
        assert_eq!(for_mode(Variant::Darcula, DANGER), DANGER_DARCULA);

        let other = Rgb::new(1, 2, 3);
        assert_eq!(for_mode(Variant::Light, other), other);
        assert_eq!(for_mode(Variant::Darcula, other), other);
    }

    #[test]
    fn darcula_copper_meets_contrast_floor() {
        let bg = palette(Variant::Darcula).bg;
        let on_accent = palette(Variant::Darcula).on_accent;
        assert!(
            contrast(DARCULA_COPPER, bg) >= 4.5,
            "DARCULA_COPPER/bg contrast too low: {}",
            contrast(DARCULA_COPPER, bg)
        );
        assert!(
            contrast(on_accent, DARCULA_COPPER) >= 4.5,
            "on_accent/DARCULA_COPPER contrast too low: {}",
            contrast(on_accent, DARCULA_COPPER)
        );
    }
}
