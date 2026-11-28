//! Centralized visual design system for the immediate-mode UI.
//!
//! egui has no stylesheet layer — every screen in [`crate::app`] draws
//! itself imperatively, so "theming" means building one custom
//! [`egui::Style`] here and applying it once per frame. This module owns the
//! palette and that style; the reusable components every screen calls live
//! in [`widgets`], and the painted icons they draw in [`glyphs`].
//!
//! Deliberately minimal: flat neutral surfaces (no pills, no drop
//! shadows) except [`header_box`] (filled rounded strip framing a
//! transcript/nick-list header) and [`card`] (unfilled rounded outline
//! framing a modal section), one accent color for selection/focus/primary
//! actions, and a small type scale. The accent is **not** the same hex
//! across [`Variant`]s — one color can't clear 4.5:1 contrast against both
//! a near-black and near-white backdrop, so [`Palette`] carries a distinct,
//! checked value per variant (see `theme_palette_meets_contrast_floor`
//! below). `SUCCESS`/`WARNING`/`DANGER` keep the dark-mode RGB
//! `session_status_color` has always used and gain per-variant twins via
//! [`for_mode`] where the shared value doesn't clear the floor.

use eframe::egui;
use eframe::egui::emath::GuiRounding as _;
use irc_proto::color::Rgb;
use irc_proto::palette as core_palette;

use crate::helpers::cached_id;
use crate::platform::Platform;

mod glyphs;
mod widgets;

pub use glyphs::*;
pub use widgets::*;

/// Which of the built-in themes is active. This is the real theme identity;
/// [`Palette::dark`] is the derived two-valued view of it that egui's own
/// `Visuals::dark_mode` (and `format::nick_color` / `format::mirc_color`,
/// which only know light/dark) still need. Defined once in
/// [`irc_proto::palette`] — the single source of truth shared with every
/// other frontend — and re-exported here.
pub use irc_proto::palette::Variant;

/// The only corner radius in the app: buttons, text edits, menus, modal
/// windows. Nudged per OS by [`Platform::radius`].
fn radius() -> u8 {
    Platform::current().radius()
}

/// [`radius`] as an [`egui::CornerRadius`] — for a view that paints its own
/// rounded surface (a hand-laid-out list row, a file-type badge) rather
/// than going through [`header_box`]/[`card`] or a `Visuals`-styled
/// `egui::Button`, none of which it can reach that value through.
pub fn rounding() -> egui::CornerRadius {
    egui::CornerRadius::same(radius())
}

/// Map a core [`Rgb`] to egui's color type.
pub const fn c32(c: Rgb) -> egui::Color32 {
    egui::Color32::from_rgb(c.r, c.g, c.b)
}

/// The inverse of [`c32`], for the handful of places (`for_mode`, the
/// transcript renderer) that need to hand an egui color back to shared,
/// framework-agnostic logic in `oxchat_core`.
pub(crate) const fn rgb_of(c: egui::Color32) -> Rgb {
    Rgb::new(c.r(), c.g(), c.b())
}

/// A fully-resolved set of colors for one theme mode, in egui's own color
/// type, converted once from [`irc_proto::palette`]. Call [`pal`] at the
/// top of a render function, then pass by value into helpers — returning
/// something that borrows `&Ui` would fight the `&mut Ui` that `ui.add(..)` needs.
// one field list generates both the struct and the c32'd conversion out of
// irc_proto::palette::Palette. accent/on_accent stay out: theme::palette
// resolves them separately per AccentMode
macro_rules! palette_colors {
    ($($(#[$doc:meta])* $field:ident),+ $(,)?) => {
        #[derive(Clone, Copy, Debug, PartialEq)]
        pub struct Palette {
            pub variant: Variant,
            pub dark: bool,
            $($(#[$doc])* pub $field: egui::Color32,)+
            pub accent: egui::Color32,
            /// Text/icon color to place on top of an `accent`-filled surface.
            pub on_accent: egui::Color32,
        }

        impl Palette {
            fn from_core(p: core_palette::Palette, accent: egui::Color32, on_accent: egui::Color32) -> Self {
                Self {
                    variant: p.variant,
                    dark: p.dark,
                    $($field: c32(p.$field),)+
                    accent,
                    on_accent,
                }
            }
        }
    };
}

palette_colors! {
    /// App and transcript backdrop.
    bg,
    /// Side panels, modal windows, menus.
    surface,
    /// Hover fill.
    raised,
    /// Selected-row fill — neutral, not accent; the accent is reserved for
    /// the thin marker bar and focus/selection outlines.
    sel,
    /// TextEdit / progress-trough well.
    well,
    /// Hairline dividers.
    border,
    /// Window edges, focused-control outlines.
    border_strong,
    text,
    /// Secondary labels: counts, host:port, timestamps that must stay legible.
    text_muted,
    /// Decorative only (e.g. very light hints) — not guaranteed to clear 4.5:1.
    text_faint,
    success,
    warning,
    danger,
}

/// Which accent to resolve: re-exported here so callers need only import
/// `theme`, not reach into `oxchat_core::config` directly.
pub use oxchat_core::config::AccentMode;

/// Build the palette for a theme variant and accent mode. Delegates to the
/// shared, framework-agnostic logic in `irc_proto::palette` — the single
/// source of truth shared with every other frontend — converting each field
/// to egui's color type once.
///
/// `AccentMode::Brand` uses the shared palette's copper accent — for
/// `Variant::Darcula`, [`core_palette::DARCULA_COPPER`] (the `Dark`
/// variant's own copper falls just short of the contrast floor on
/// Darcula's lighter backdrop). `AccentMode::System` uses the current OS's
/// accent blue; `Platform::accent` returns `None` for `Variant::Darcula`
/// (see its own doc comment — the JetBrains theme's blue is imported
/// as-is), so that mode falls back to the shared palette's own accent
/// there, same as everywhere else.
pub(crate) fn palette(v: Variant, mode: AccentMode) -> Palette {
    let p = core_palette::palette(v);
    let (accent, on_accent) = match mode {
        AccentMode::Brand if v == Variant::Darcula => {
            (c32(core_palette::DARCULA_COPPER), c32(p.on_accent))
        }
        AccentMode::Brand => (c32(p.accent), c32(p.on_accent)),
        AccentMode::System => Platform::current()
            .accent(v)
            .unwrap_or((c32(p.accent), c32(p.on_accent))),
    };
    Palette::from_core(p, accent, on_accent)
}

/// The palette matching the `Ui`'s currently active theme variant and accent
/// mode. Reads the [`Variant`]/[`AccentMode`] parked in the `Context`'s data
/// map by [`apply`]; falls back to [`Variant::Dark`]/[`Variant::Light`]
/// (from `dark_mode`) and [`AccentMode::Brand`] for a `Ui` built without
/// ever calling `apply` (e.g. in tests).
pub fn pal(ui: &egui::Ui) -> Palette {
    let v = ui
        .data(|d| d.get_temp::<Variant>(variant_id()))
        .unwrap_or(if ui.visuals().dark_mode {
            Variant::Dark
        } else {
            Variant::Light
        });
    let mode = ui
        .data(|d| d.get_temp::<AccentMode>(accent_mode_id()))
        .unwrap_or_default();
    palette(v, mode)
}

// These three constants keep their original dark-mode RGB values because
// `session_status_color` and its test (`session_status_color_mirrors_status_bar`)
// pin them exactly. `WARNING` in particular is ~1.9:1 on a white background —
// illegible — so light-mode call sites must route through `for_mode` (or use
// `Palette::warning` etc, which already do) rather than using the constant
// directly.

pub const SUCCESS: egui::Color32 = c32(core_palette::SUCCESS);
pub const WARNING: egui::Color32 = c32(core_palette::WARNING);
pub const DANGER: egui::Color32 = c32(core_palette::DANGER);

/// Map a semantic constant (`SUCCESS`/`WARNING`/`DANGER`) to the twin that
/// stays legible on the current backdrop — the same trick `format::mirc_color`
/// already uses for mIRC hues on a light background. Colors that aren't one
/// of the three semantic constants pass through unchanged. Delegates to the
/// shared, framework-agnostic logic in `irc_proto::palette::for_mode`.
pub fn for_mode(v: Variant, c: egui::Color32) -> egui::Color32 {
    c32(core_palette::for_mode(v, rgb_of(c)))
}

cached_id! {
    /// The `Id` under which [`apply`] parks the active [`Variant`] in the
    /// `Context`'s data map, for [`pal`] to read back — `egui::Visuals` has
    /// no room for a third theme identity, only a `dark_mode` bool.
    ///
    /// Hashed once. `pal` calls this on every one of its ~6-10 uses per
    /// frame, and `Id::new` is a SipHash of the string each time.
    fn variant_id() => "0xchat_theme_variant";
}

cached_id! {
    /// The `Id` under which [`apply`] parks the active [`AccentMode`], the
    /// same way [`variant_id`] parks the [`Variant`] — `pal` needs both to
    /// resolve the same [`Palette`] `apply` installed.
    fn accent_mode_id() => "0xchat_accent_mode";
}

/// Everything [`apply`] needs to decide whether the installed style is
/// already correct. Separate from [`variant_id`] — which [`pal`] reads back
/// and must keep meaning exactly "the active theme variant" — because a
/// font-size change doesn't change the variant, and must still trigger a
/// rebuild rather than being silently absorbed by the early return below.
#[derive(Clone, Copy, Debug, PartialEq)]
struct StyleKey {
    variant: Variant,
    accent_mode: AccentMode,
    ui_size: f32,
    chat_size: f32,
}

cached_id! {
    fn style_key_id() => "0xchat_style_key";
}

/// Build and install the app-wide style for the given theme variant, accent
/// mode and font sizes (see `app::ui_impl`, which resolves
/// `ThemeMode::System` via `ctx.theme()` before calling this). `ui_size`
/// scales the app-chrome type scale (Heading/Body/Button/Small); `chat_size`
/// sets the chat transcript's named text style (see
/// [`crate::fonts::chat_text_style`]).
pub fn apply(
    ctx: &egui::Context,
    v: Variant,
    accent_mode: AccentMode,
    ui_size: f32,
    chat_size: f32,
) {
    // The installed style survives between frames, and these inputs change
    // at most a handful of times in a session — so rebuilding it every frame
    // was pure overhead: a deep clone of egui's `Style` (which carries the
    // whole `Visuals`, `Spacing`, `Interaction` and a `text_styles` map), a
    // fresh `BTreeMap`, an `Arc` allocated and another dropped, and two
    // `Context` write locks. The stored key doubles as the check.
    let key = StyleKey {
        variant: v,
        accent_mode,
        ui_size,
        chat_size,
    };
    if ctx.data(|d| d.get_temp::<StyleKey>(style_key_id())) == Some(key) {
        return;
    }
    let p = palette(v, accent_mode);
    let r = radius();

    // Start from `Visuals::dark()/light()` — not just for their sane
    // defaults, but because `ui.visuals().dark_mode` (read by
    // `format::nick_color` and `format::mirc_color`) is derived from which
    // constructor built the `Visuals`, not from anything we set below.
    let mut visuals = if v.is_dark() {
        egui::Visuals::dark()
    } else {
        egui::Visuals::light()
    };

    visuals.panel_fill = p.bg;
    visuals.window_fill = p.surface;
    visuals.extreme_bg_color = p.well;
    visuals.faint_bg_color = p.raised;
    visuals.code_bg_color = p.well;
    visuals.hyperlink_color = p.accent;
    visuals.warn_fg_color = p.warning;
    visuals.error_fg_color = p.danger;
    visuals.window_stroke = egui::Stroke::new(1.0f32, p.border_strong);
    visuals.window_corner_radius = egui::CornerRadius::same(r);
    visuals.menu_corner_radius = egui::CornerRadius::same(r);
    visuals.window_shadow = egui::epaint::Shadow::NONE;
    visuals.popup_shadow = egui::epaint::Shadow::NONE;

    visuals.selection.bg_fill = translucent(p.accent, 40);
    visuals.selection.stroke = egui::Stroke::new(1.0f32, p.accent);

    // `noninteractive` backs `Frame::group` (no fill in egui 0.29 — only
    // stroke + rounding come from here) and `ui.separator()`. Zeroing the
    // rounding and keeping a hairline stroke is what de-cards the whole app.
    visuals.widgets.noninteractive.bg_fill = p.surface;
    visuals.widgets.noninteractive.weak_bg_fill = p.surface;
    visuals.widgets.noninteractive.bg_stroke = egui::Stroke::new(1.0f32, p.border);
    visuals.widgets.noninteractive.fg_stroke = egui::Stroke::new(1.0f32, p.text);
    visuals.widgets.noninteractive.corner_radius = egui::CornerRadius::ZERO;

    // Ghost buttons: no fill until hovered, a hairline outline, never
    // accent-filled — accent fill is reserved for `primary_button` alone.
    visuals.widgets.inactive.bg_fill = p.raised;
    visuals.widgets.inactive.weak_bg_fill = egui::Color32::TRANSPARENT;
    visuals.widgets.inactive.bg_stroke = egui::Stroke::new(1.0f32, p.border);
    visuals.widgets.inactive.fg_stroke = egui::Stroke::new(1.0f32, p.text);
    visuals.widgets.inactive.corner_radius = egui::CornerRadius::same(r);

    visuals.widgets.hovered.bg_fill = p.raised;
    visuals.widgets.hovered.weak_bg_fill = p.raised;
    visuals.widgets.hovered.bg_stroke = egui::Stroke::new(1.0f32, p.border_strong);
    visuals.widgets.hovered.fg_stroke = egui::Stroke::new(1.0f32, p.text);
    visuals.widgets.hovered.corner_radius = egui::CornerRadius::same(r);

    // Pressed used to be a full accent fill with white text — the loudest
    // thing in the old theme. Now it's a neutral fill with an accent
    // outline, so the accent still reads as "this is active" without a wash.
    visuals.widgets.active.bg_fill = p.sel;
    visuals.widgets.active.weak_bg_fill = p.sel;
    visuals.widgets.active.bg_stroke = egui::Stroke::new(1.0f32, p.accent);
    visuals.widgets.active.fg_stroke = egui::Stroke::new(1.0f32, p.text);
    visuals.widgets.active.corner_radius = egui::CornerRadius::same(r);

    visuals.widgets.open = visuals.widgets.hovered;

    // Since 0.32 egui derives the weak color by fading the text color's
    // alpha. Keep the opaque blend toward the surface it was before: the
    // transcript hands this color to `oxchat_core` as an alpha-less `Rgb`.
    visuals.weak_text_color = Some(egui::ecolor::tint_color_towards(p.text, p.surface));

    let mut style = (*ctx.global_style()).clone();
    style.visuals = visuals;

    use egui::FontFamily::Proportional;
    use egui::{FontId, TextStyle};
    let mut text_styles: Vec<(TextStyle, FontId)> = vec![
        (TextStyle::Heading, FontId::new(ui_size + 2.0, Proportional)),
        (TextStyle::Body, FontId::new(ui_size, Proportional)),
        (TextStyle::Button, FontId::new(ui_size, Proportional)),
        (
            TextStyle::Small,
            FontId::new((ui_size - 2.0).max(1.0), Proportional),
        ),
        // Pinned at 12.0 (egui's own default until 0.33 raised it to 13.0),
        // never `ui_size`/`chat_size`: the `/LIST` and WHO tables depend on
        // the Hack metrics lining up with it for their glyph-width column math.
        (
            TextStyle::Monospace,
            FontId::new(12.0, egui::FontFamily::Monospace),
        ),
    ];
    // The chat transcript's own named style — see
    // `crate::fonts::{chat_font, chat_family}` — added only once `install`
    // has actually bound the `chat` family to font data. Skipping it
    // otherwise (rather than registering a dangling family) is what keeps
    // `chat_font`'s Monospace fallback safe and avoids handing egui's own
    // glyph-preload pass (on this `Context`'s first `run()`) a `FontId` for
    // a family with nothing behind it — see `fonts::chat_ready`.
    if crate::fonts::chat_ready(ctx) {
        text_styles.push((
            crate::fonts::chat_text_style(),
            FontId::new(chat_size, crate::fonts::chat_family()),
        ));
    }
    style.text_styles = text_styles.into_iter().collect();

    let sp = Platform::current().spacing();
    style.spacing.item_spacing = sp.item_spacing;
    style.spacing.button_padding = sp.button_padding;
    style.spacing.window_margin = egui::Margin::same(sp.window_margin);
    style.spacing.menu_margin = egui::Margin::same(sp.menu_margin);
    style.spacing.indent = sp.indent;
    style.spacing.scroll = egui::style::ScrollStyle::thin();
    // No edge fade (egui's default since 0.34): the transcript's first and
    // last visible lines stay fully legible.
    style.spacing.scroll.fade.strength = 0.0;
    ctx.set_global_style(style);

    // The Variant/AccentMode can't ride along in Visuals (only a dark_mode
    // bool), so park them in the Context's data map for `pal` to read back,
    // alongside the `StyleKey` the early return above tests. All three are
    // written last: if anything before it panicked, the next frame should
    // retry rather than believe a half-built style was installed.
    ctx.data_mut(|d| {
        d.insert_temp(variant_id(), v);
        d.insert_temp(accent_mode_id(), accent_mode);
        d.insert_temp(style_key_id(), key);
    });
}

fn translucent(color: egui::Color32, alpha: u8) -> egui::Color32 {
    egui::Color32::from_rgba_unmultiplied(color.r(), color.g(), color.b(), alpha)
}

/// The connection-state indicator color: the shared palette's mode-mapped
/// `SUCCESS` when connected, muted text otherwise — the same
/// connected/not-connected color every session/server row across both nav
/// shells and the Networks dialog paints its dot and label from.
pub fn connection_dot_color(pal: Palette, connected: bool) -> egui::Color32 {
    if connected {
        for_mode(pal.variant, SUCCESS)
    } else {
        pal.text_faint
    }
}

/// Blend `a` toward `b` by `t` (0 = all `a`, 1 = all `b`), per channel in
/// sRGB space. Good enough for nudging a tile's identity tint toward the
/// theme's neutral on hover — this is a small perceptual step, not a
/// gradient ramp where sRGB's non-linearity would show.
fn mix(a: egui::Color32, b: egui::Color32, t: f32) -> egui::Color32 {
    let t = t.clamp(0.0, 1.0);
    let c = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * t).round() as u8;
    egui::Color32::from_rgb(c(a.r(), b.r()), c(a.g(), b.g()), c(a.b(), b.b()))
}

/// A readable foreground (near-black or near-white) for text or an icon
/// painted on top of an arbitrary `bg` — for a surface that isn't one of
/// the theme's own known roles (a per-identity hash color, e.g. a rail
/// tile's monogram tint), so a fixed `text`/`on_accent` constant can't be
/// trusted to contrast with it: `on_accent` in particular is meant for text
/// on an *accent-filled* surface specifically, and using it against an
/// arbitrary tint (as an early version of `rail_tile` did) silently
/// produces invisible white-on-white text the moment that tint happens to
/// be light.
///
/// A perceptual-luminance approximation (ITU-R BT.601), not the exact WCAG
/// formula `theme_palette_meets_contrast_floor` holds the fixed palette
/// itself to — this only has to pick the right side of the black/white
/// divide for an arbitrary color, not guarantee a specific ratio.
fn readable_on(bg: egui::Color32) -> egui::Color32 {
    let luma = 0.299 * bg.r() as f32 + 0.587 * bg.g() as f32 + 0.114 * bg.b() as f32;
    if luma > 150.0 {
        egui::Color32::from_rgb(0x16, 0x17, 0x1A)
    } else {
        egui::Color32::from_rgb(0xF7, 0xF7, 0xF8)
    }
}

/// A low-contrast wash of `color` over the app backdrop — the fill behind
/// every status chip, file-type badge and status pill, so "orange" is the
/// same strength of orange wherever it appears. A gentler blend on a light
/// theme, where the dark-theme ratio would swamp the label on top of it.
pub fn tint(pal: Palette, color: egui::Color32) -> egui::Color32 {
    mix(pal.bg, color, if pal.dark { 0.22 } else { 0.13 })
}

/// The direction a surface moves when it is hovered or pressed: toward
/// white on a dark theme, toward black on a light one. The same rule
/// [`rail_tile`] lifts its identity tint by, factored out so a tinted pill
/// (whose fill is likewise an arbitrary color, not a palette role) lifts
/// the same way rather than jumping to a flat `pal.raised` that would
/// discard its status color on hover.
pub fn lift(pal: Palette, c: egui::Color32, t: f32) -> egui::Color32 {
    mix(
        c,
        if pal.dark {
            egui::Color32::WHITE
        } else {
            egui::Color32::BLACK
        },
        t,
    )
}

// The WCAG contrast-floor test and the SUCCESS/WARNING/DANGER for_mode
// mapping test now live in `irc_proto::palette` — they test the shared
// color logic itself, not anything egui-specific, and running them once
// against the framework-agnostic Rgb values covers every frontend.

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn apply_sets_dark_mode_to_match_the_variant() {
        let ctx = egui::Context::default();
        apply(&ctx, Variant::Light, AccentMode::Brand, 13.0, 12.0);
        assert!(
            !ctx.global_style().visuals.dark_mode,
            "Light should give dark_mode=false"
        );
        apply(&ctx, Variant::Dark, AccentMode::Brand, 13.0, 12.0);
        assert!(
            ctx.global_style().visuals.dark_mode,
            "Dark should give dark_mode=true"
        );
        apply(&ctx, Variant::Darcula, AccentMode::Brand, 13.0, 12.0);
        assert!(
            ctx.global_style().visuals.dark_mode,
            "Darcula should give dark_mode=true"
        );
    }

    #[test]
    fn apply_parks_the_variant_for_pal_to_read_back() {
        let ctx = egui::Context::default();
        apply(&ctx, Variant::Darcula, AccentMode::Brand, 13.0, 12.0);
        let mut seen = None;
        let _ = ctx.test_frame(egui::RawInput::default(), |ui| {
            egui::CentralPanel::default().show(ui, |ui| {
                seen = Some(pal(ui));
            });
        });
        let p = seen.expect("CentralPanel closure should have run");
        assert_eq!(p.variant, Variant::Darcula);
        assert_eq!(p.bg, palette(Variant::Darcula, AccentMode::Brand).bg);
    }

    #[test]
    fn apply_rebuilds_when_only_a_size_changes() {
        let ctx = egui::Context::default();
        apply(&ctx, Variant::Dark, AccentMode::Brand, 13.0, 12.0);
        assert_eq!(
            ctx.global_style().text_styles[&egui::TextStyle::Body].size,
            13.0
        );
        apply(&ctx, Variant::Dark, AccentMode::Brand, 16.0, 12.0);
        assert_eq!(
            ctx.global_style().text_styles[&egui::TextStyle::Body].size,
            16.0,
            "a ui_size-only change (same variant) must still rebuild the style"
        );
    }

    #[test]
    fn apply_rebuilds_when_only_accent_mode_changes() {
        let ctx = egui::Context::default();
        apply(&ctx, Variant::Dark, AccentMode::Brand, 13.0, 12.0);
        let mut seen = None;
        let _ = ctx.test_frame(egui::RawInput::default(), |ui| {
            egui::CentralPanel::default().show(ui, |ui| seen = Some(pal(ui)));
        });
        let brand_accent = seen.unwrap().accent;

        apply(&ctx, Variant::Dark, AccentMode::System, 13.0, 12.0);
        let mut seen = None;
        let _ = ctx.test_frame(egui::RawInput::default(), |ui| {
            egui::CentralPanel::default().show(ui, |ui| seen = Some(pal(ui)));
        });
        let system_accent = seen.unwrap().accent;

        assert_ne!(
            brand_accent, system_accent,
            "an accent_mode-only change (same variant/sizes) must still rebuild the style"
        );
    }

    #[test]
    fn apply_installs_the_chat_text_style_without_touching_monospace() {
        let ctx = egui::Context::default();
        crate::fonts::install(&ctx, crate::fonts::FontPrefs::default());
        apply(&ctx, Variant::Dark, AccentMode::Brand, 13.0, 15.0);
        let style = ctx.global_style();
        let chat = &style.text_styles[&crate::fonts::chat_text_style()];
        assert_eq!(chat.size, 15.0);
        assert_eq!(chat.family, crate::fonts::chat_family());
        let mono = &style.text_styles[&egui::TextStyle::Monospace];
        assert_eq!(mono.size, 12.0);
        assert_eq!(mono.family, egui::FontFamily::Monospace);
    }

    #[test]
    fn apply_omits_the_chat_text_style_when_install_never_ran() {
        let ctx = egui::Context::default();
        apply(&ctx, Variant::Dark, AccentMode::Brand, 13.0, 15.0);
        assert!(!ctx
            .global_style()
            .text_styles
            .contains_key(&crate::fonts::chat_text_style()));
    }

    use crate::test_support::*;

    /// `session_status_color` keeps the dark-mode RGB the module doc pins.
    #[test]
    fn session_status_color_keeps_its_pinned_values() {
        use oxchat_core::app::helpers::session_status_color;
        let mut app = oxchat_core::app::IrcApp::for_test();
        let s = &mut app.sessions[0];
        s.status = "Error: connect failed".into();
        assert_eq!(c32(session_status_color(s)), DANGER);
        s.status = "Connected — registering…".into();
        s.connected = true;
        assert_eq!(c32(session_status_color(s)), WARNING);
        s.registered = true;
        assert_eq!(c32(session_status_color(s)), SUCCESS);
        s.connected = false;
        s.registered = false;
        assert_eq!(c32(session_status_color(s)), egui::Color32::GRAY);
    }

    /// `theme::apply` runs every frame but skips the work while the variant is
    /// unchanged, to avoid rebuilding egui's whole `Style` sixty times a second.
    /// The skip must not cost correctness: every variant switch must reinstall,
    /// and since egui 0.29 keeps separate dark/light `Style` slots, each variant
    /// must land in the right one.
    #[test]
    fn theme_apply_reinstalls_on_every_variant_change() {
        use crate::theme::{self, Variant};
        let ctx = eframe::egui::Context::default();

        let bg_after = |v: Variant, theme: eframe::egui::Theme| {
            ctx.set_theme(match theme {
                eframe::egui::Theme::Dark => eframe::egui::ThemePreference::Dark,
                eframe::egui::Theme::Light => eframe::egui::ThemePreference::Light,
            });
            theme::apply(&ctx, v, theme::AccentMode::Brand, 13.0, 12.0);
            ctx.global_style().visuals.panel_fill
        };

        let dark = bg_after(Variant::Dark, eframe::egui::Theme::Dark);
        let light = bg_after(Variant::Light, eframe::egui::Theme::Light);
        let darcula = bg_after(Variant::Darcula, eframe::egui::Theme::Dark);
        assert_ne!(dark, light, "light must not reuse the dark style");
        assert_ne!(dark, darcula, "Darcula and Dark share a slot but differ");

        let dark_again = bg_after(Variant::Dark, eframe::egui::Theme::Dark);
        assert_eq!(dark_again, dark, "switching back must restore the style");

        // Re-applying the same variant is the case that gets skipped.
        theme::apply(&ctx, Variant::Dark, theme::AccentMode::Brand, 13.0, 12.0);
        assert_eq!(ctx.global_style().visuals.panel_fill, dark);
    }
}
