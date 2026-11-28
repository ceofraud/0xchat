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

/// The OS light/dark preference where winit doesn't report one, for egui's
/// `fallback_theme`. winit's `Window::theme()` is always `None` on X11 and
/// usually on Wayland, so `ThemeMode::System` fell back to egui's default
/// (dark) on Linux whatever the desktop said: a dark app inside a light
/// GNOME title bar. This reads the XDG desktop portal's
/// `org.freedesktop.appearance color-scheme` (GNOME, KDE and others publish
/// it) on a helper thread, then follows its `SettingChanged` signal so a
/// live switch applies without a restart, repainting `ctx` when it changes.
///
/// `None` until the first answer arrives, when no portal is reachable, and
/// on other platforms (winit reports the theme there).
pub fn os_fallback_theme(ctx: &egui::Context) -> Option<egui::Theme> {
    #[cfg(target_os = "linux")]
    {
        linux_theme::current(ctx)
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = ctx;
        None
    }
}

/// Matches the current window's frame to the app's resolved light/dark
/// style (`visuals.dark_mode`, which `theme::apply` sets). On Wayland winit
/// draws the title bar itself, light unless told otherwise, so a dark app
/// sat in a light frame whatever the desktop's setting. Call once per pass
/// from every viewport (the root window and each dialog). Sends the command
/// only when the style changed or the window is new (wasn't drawn last
/// pass: just opened, or reopened), since each one redraws the frame.
/// Elsewhere the OS draws the frame and follows its own theme, so this does
/// nothing.
pub fn sync_window_theme(ctx: &egui::Context) {
    #[cfg(target_os = "linux")]
    {
        let dark = ctx.global_style().visuals.dark_mode;
        let pass = ctx.cumulative_pass_nr();
        let id = egui::Id::unique(("0xchat_window_theme", ctx.viewport_id()));
        let last = ctx.data(|d| d.get_temp::<(bool, u64)>(id));
        let stale = match last {
            // a gap, or a counter that restarted (a reopened dialog's
            // viewport starts over), means a new OS window
            Some((was_dark, seen)) => was_dark != dark || (pass != seen && pass != seen + 1),
            None => true,
        };
        if stale {
            ctx.send_viewport_cmd(egui::ViewportCommand::SetTheme(if dark {
                egui::SystemTheme::Dark
            } else {
                egui::SystemTheme::Light
            }));
        }
        ctx.data_mut(|d| d.insert_temp(id, (dark, pass)));
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = ctx;
    }
}

#[cfg(target_os = "linux")]
mod linux_theme {
    use std::sync::atomic::{AtomicU8, Ordering};
    use std::sync::OnceLock;

    use eframe::egui;
    use zbus::zvariant::{OwnedValue, Value};

    const UNKNOWN: u8 = 0;
    const DARK: u8 = 1;
    const LIGHT: u8 = 2;

    static SCHEME: AtomicU8 = AtomicU8::new(UNKNOWN);
    static STARTED: OnceLock<()> = OnceLock::new();

    const NAMESPACE: &str = "org.freedesktop.appearance";
    const KEY: &str = "color-scheme";

    pub(super) fn current(ctx: &egui::Context) -> Option<egui::Theme> {
        STARTED.get_or_init(|| {
            let ctx = ctx.clone();
            // Best-effort: no session bus or no portal just leaves the
            // preference unknown.
            let _ = std::thread::Builder::new()
                .name("os-theme".into())
                .spawn(move || {
                    let _ = watch(&ctx);
                });
        });
        match SCHEME.load(Ordering::Relaxed) {
            DARK => Some(egui::Theme::Dark),
            LIGHT => Some(egui::Theme::Light),
            _ => None,
        }
    }

    fn watch(ctx: &egui::Context) -> zbus::Result<()> {
        let conn = zbus::blocking::Connection::session()?;
        let proxy = zbus::blocking::Proxy::new(
            &conn,
            "org.freedesktop.portal.Desktop",
            "/org/freedesktop/portal/desktop",
            "org.freedesktop.portal.Settings",
        )?;
        // Subscribe first so a switch between the read and the
        // subscription isn't lost.
        let changes = proxy.receive_signal("SettingChanged")?;

        // `ReadOne` (portal v2) answers `v`; the older `Read` wraps that in
        // a second variant, which `scheme_of` unwraps.
        let initial: zbus::Result<OwnedValue> = proxy
            .call("ReadOne", &(NAMESPACE, KEY))
            .or_else(|_| proxy.call("Read", &(NAMESPACE, KEY)));
        if let Ok(value) = initial {
            store(ctx, scheme_of(&value));
        }

        for msg in changes {
            let Ok((namespace, key, value)) =
                msg.body().deserialize::<(String, String, OwnedValue)>()
            else {
                continue;
            };
            if namespace == NAMESPACE && key == KEY {
                store(ctx, scheme_of(&value));
            }
        }
        Ok(())
    }

    /// The portal's values: 1 prefer dark, 2 prefer light, 0 no
    /// preference. GNOME reports its default (light) style as 0, and
    /// desktops treat "no preference" as light, so only 1 means dark.
    fn scheme_of(value: &Value<'_>) -> Option<u8> {
        match value {
            Value::Value(inner) => scheme_of(inner),
            Value::U32(1) => Some(DARK),
            Value::U32(_) => Some(LIGHT),
            _ => None,
        }
    }

    fn store(ctx: &egui::Context, scheme: Option<u8>) {
        let Some(scheme) = scheme else { return };
        if SCHEME.swap(scheme, Ordering::Relaxed) != scheme {
            ctx.request_repaint();
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn portal_values_map_to_themes() {
            assert_eq!(scheme_of(&Value::U32(1)), Some(DARK));
            assert_eq!(scheme_of(&Value::U32(2)), Some(LIGHT));
            assert_eq!(
                scheme_of(&Value::U32(0)),
                Some(LIGHT),
                "no preference is light"
            );
            // the legacy `Read` double wrap
            let wrapped = Value::Value(Box::new(Value::U32(1)));
            assert_eq!(scheme_of(&wrapped), Some(DARK));
            assert_eq!(scheme_of(&Value::Str("dark".into())), None);
        }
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
