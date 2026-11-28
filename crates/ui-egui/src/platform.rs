//! Per-OS visual tuning: accent color, corner rounding, spacing/density,
//! and the default UI font, each nudged toward macOS/Windows/Linux
//! convention. egui draws every widget itself — this is *not* native
//! widgets, just the shared [`crate::theme`] pipeline tuned per platform.
//! [`Platform::current`] is resolved once at compile time via
//! `cfg(target_os)`, keeping OS-specific behavior in one place instead of
//! `cfg` blocks scattered through the theme.

use eframe::egui;

use crate::theme::Variant;

/// The desktop OS this build targets. Fixed at compile time, no runtime
/// detection. Each build only constructs its own `target_os` variant, so
/// the other two are dead code — `allow`'d rather than `cfg`-gated so the
/// downstream matches stay exhaustive over three plain variants.
#[allow(dead_code)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Platform {
    MacOs,
    Windows,
    Linux,
}

impl Platform {
    pub const fn current() -> Self {
        #[cfg(target_os = "macos")]
        {
            Platform::MacOs
        }
        #[cfg(target_os = "windows")]
        {
            Platform::Windows
        }
        #[cfg(all(unix, not(target_os = "macos")))]
        {
            Platform::Linux
        }
    }

    /// The app's one corner radius, nudged toward each OS's control shape:
    /// macOS's Big Sur+ rounding reads roundest, Windows 11's Fluent sits
    /// mid-range (~4-8px), Linux/Adwaita splits its ~6px/~8-12px range.
    pub const fn radius(self) -> u8 {
        match self {
            Platform::MacOs => 9,
            Platform::Windows => 6,
            Platform::Linux => 7,
        }
    }

    /// Layout density: macOS reads airier, Linux/Adwaita sits in between.
    pub const fn spacing(self) -> PlatformSpacing {
        match self {
            Platform::MacOs => PlatformSpacing {
                item_spacing: egui::vec2(8.0, 6.0),
                button_padding: egui::vec2(10.0, 4.0),
                window_margin: 14,
                menu_margin: 6,
                indent: 14.0,
            },
            Platform::Windows => PlatformSpacing {
                item_spacing: egui::vec2(6.0, 4.0),
                button_padding: egui::vec2(8.0, 3.0),
                window_margin: 10,
                menu_margin: 4,
                indent: 12.0,
            },
            Platform::Linux => PlatformSpacing {
                item_spacing: egui::vec2(7.0, 5.0),
                button_padding: egui::vec2(9.0, 4.0),
                window_margin: 12,
                menu_margin: 5,
                indent: 13.0,
            },
        }
    }

    /// The OS's own accent blue for `variant`, as an `(accent, on_accent)`
    /// pair checked to clear the same 4.5:1 contrast floor
    /// `irc_proto::palette` enforces (see `os_accent_meets_contrast_floor`
    /// below) — the textbook OS hex is too light against this app's
    /// light-mode background, so `Light` entries are darkened.
    ///
    /// Returns `None` for [`Variant::Darcula`]: that theme is "the JetBrains
    /// theme, imported as-is", so only its accent is exempt from retinting;
    /// radius/spacing/font tuning still apply.
    pub fn accent(self, variant: Variant) -> Option<(egui::Color32, egui::Color32)> {
        use egui::Color32;
        const fn c(r: u8, g: u8, b: u8) -> Color32 {
            Color32::from_rgb(r, g, b)
        }
        match (self, variant) {
            (Platform::MacOs, Variant::Light) => Some((c(0x00, 0x60, 0xDF), c(0xFF, 0xFF, 0xFF))),
            (Platform::MacOs, Variant::Dark) => Some((c(0x0A, 0x84, 0xFF), c(0x0B, 0x0C, 0x0E))),
            (Platform::Windows, Variant::Light) => Some((c(0x00, 0x67, 0xC0), c(0xFF, 0xFF, 0xFF))),
            (Platform::Windows, Variant::Dark) => Some((c(0x42, 0x9C, 0xE3), c(0x0B, 0x0C, 0x0E))),
            (Platform::Linux, Variant::Light) => Some((c(0x1A, 0x5F, 0xB4), c(0xFF, 0xFF, 0xFF))),
            (Platform::Linux, Variant::Dark) => Some((c(0x62, 0xA0, 0xEA), c(0x0B, 0x0C, 0x0E))),
            (_, Variant::Darcula) => None,
        }
    }

    /// Candidate paths for the OS's own default UI font, richest-to-safest.
    /// Read at runtime from the already-installed OS, never bundled.
    /// `crate::fonts::add_os_ui_font` tries each in turn and silently falls
    /// back to egui's bundled default if none exist or parse.
    pub const fn ui_font_paths(self) -> &'static [&'static str] {
        match self {
            Platform::MacOs => &[
                "/System/Library/Fonts/SFNS.ttf",
                "/System/Library/Fonts/Helvetica.ttc",
            ],
            // Windows 11's shell font. A variable font, but egui can't set
            // its axes; the default instance (wght 400, opsz 10.5) is
            // "Segoe UI Variable Text" Regular, the face Explorer and the
            // rest of the shell use for body text. Same vertical metrics as
            // `segoeui.ttf`, the Windows 10 fallback.
            Platform::Windows => &[
                r"C:\Windows\Fonts\SegUIVar.ttf",
                r"C:\Windows\Fonts\segoeui.ttf",
                r"C:\Windows\Fonts\arial.ttf",
            ],
            Platform::Linux => &[
                "/usr/share/fonts/truetype/ubuntu/Ubuntu-R.ttf",
                "/usr/share/fonts/abattis-cantarell/Cantarell-Regular.otf",
                "/usr/share/fonts/cantarell/Cantarell-Regular.otf",
                "/usr/share/fonts/truetype/cantarell/Cantarell-Regular.ttf",
                "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf",
                "/usr/share/fonts/truetype/liberation/LiberationSans-Regular.ttf",
            ],
        }
    }
}

/// Whether the OS asks apps to minimize motion (macOS's Accessibility ›
/// Display › "Reduce motion"): the composer's pulsing status dot holds
/// still and its notices vanish without fading. Re-read at most every few
/// seconds, so flipping the setting applies without a restart but the
/// per-frame callers don't each cross into AppKit. Always `false` on other
/// platforms, which have no setting wired up yet.
pub fn reduce_motion() -> bool {
    #[cfg(target_os = "macos")]
    {
        use std::sync::Mutex;
        use std::time::{Duration, Instant};
        static CACHE: Mutex<Option<(Instant, bool)>> = Mutex::new(None);
        let mut cache = CACHE.lock().unwrap_or_else(|e| e.into_inner());
        match *cache {
            Some((at, value)) if at.elapsed() < Duration::from_secs(5) => value,
            _ => {
                let value = objc2_app_kit::NSWorkspace::sharedWorkspace()
                    .accessibilityDisplayShouldReduceMotion();
                *cache = Some((Instant::now(), value));
                value
            }
        }
    }
    #[cfg(not(target_os = "macos"))]
    {
        false
    }
}

/// Per-OS layout density, applied in [`crate::theme::apply`].
#[derive(Clone, Copy, Debug)]
pub struct PlatformSpacing {
    pub item_spacing: egui::Vec2,
    pub button_padding: egui::Vec2,
    pub window_margin: i8,
    pub menu_margin: i8,
    pub indent: f32,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::rgb_of;
    use irc_proto::palette::{contrast, palette};

    #[test]
    fn os_accent_meets_contrast_floor() {
        // Read straight from the shared palette rather than a duplicated
        // set of bg values, so a palette background change can't silently
        // stop this floor from being checked against the real backdrop.
        let bg = |v: Variant| -> egui::Color32 { crate::theme::c32(palette(v).bg) };
        for platform in [Platform::MacOs, Platform::Windows, Platform::Linux] {
            for variant in [Variant::Light, Variant::Dark] {
                let (accent, on_accent) = platform
                    .accent(variant)
                    .unwrap_or_else(|| panic!("{platform:?}/{variant:?} should have an accent"));
                let accent_bg_contrast = contrast(rgb_of(accent), rgb_of(bg(variant)));
                assert!(
                    accent_bg_contrast >= 4.5,
                    "{platform:?}/{variant:?}: accent/bg contrast too low: {accent_bg_contrast}"
                );
                let on_accent_contrast = contrast(rgb_of(on_accent), rgb_of(accent));
                assert!(
                    on_accent_contrast >= 4.5,
                    "{platform:?}/{variant:?}: on_accent/accent contrast too low: {on_accent_contrast}"
                );
            }
            assert_eq!(
                platform.accent(Variant::Darcula),
                None,
                "{platform:?}: Darcula should keep the shared, unretinted accent"
            );
        }
    }
}
