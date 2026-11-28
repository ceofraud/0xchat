//! Font registration and discovery: the startup pipeline that turns a
//! [`FontChoice`] (or its absence) into an installed `egui::FontDefinitions`,
//! and the lazily-loaded system font catalog the Settings dialog's pickers
//! browse.
//!
//! Four egui families are in play (see `theme::apply` for the sizes each
//! maps to):
//! - `Proportional` — app chrome. Set from [`UiState::ui_font`], falling
//!   back to [`Platform::ui_font_paths`].
//! - `Name("chat")` / [`chat_family`] — message transcript only. Set from
//!   [`UiState::chat_font`], falling back to the bundled Hack.
//! - `Name("chat-bold")` / [`chat_bold_family`] — the chat family's bold
//!   face, for mIRC `\x02` bold. Falls back to the bundled `hack-bold.ttf`.
//! - `Monospace` stays untouched (Hack, 12.0) — the `/LIST` and WHO tables
//!   depend on its glyph-width column math.
//!
//! [`UiState::ui_font`]: oxchat_core::app::UiState::ui_font
//! [`UiState::chat_font`]: oxchat_core::app::UiState::chat_font
//! [`Platform::ui_font_paths`]: crate::platform::Platform::ui_font_paths

use std::collections::HashSet;
use std::sync::{Mutex, OnceLock};

use eframe::egui;
use oxchat_core::config::FontChoice;

use crate::helpers::cached_id;

/// The two font preferences a frontend needs to install — a borrowed view
/// over `UiState`'s font fields, so `install` doesn't need the whole
/// `IrcApp`.
#[derive(Clone, Copy, Default)]
pub struct FontPrefs<'a> {
    pub ui_font: Option<&'a FontChoice>,
    pub chat_font: Option<&'a FontChoice>,
}

/// Rebuild the `egui::FontFamily` for the chat family name — always
/// `Name("chat")`, exposed as a function (matching [`bold_family`]) rather
/// than a constant so call sites don't depend on `egui::FontFamily` being
/// cheaply cloneable.
pub fn chat_family() -> egui::FontFamily {
    egui::FontFamily::Name("chat".into())
}

/// The name [`install`] registers the chat family's bold twin under (mIRC
/// `\x02`) — also what it returns for `fonts::set_bold_font` to park.
const CHAT_BOLD_NAME: &str = "chat-bold";

/// The chat family's bold twin (mIRC `\x02`).
fn chat_bold_family() -> egui::FontFamily {
    egui::FontFamily::Name(CHAT_BOLD_NAME.into())
}

/// The named `TextStyle` the chat size is installed under.
pub fn chat_text_style() -> egui::TextStyle {
    egui::TextStyle::Name("chat".into())
}

/// The chat transcript's font, at the configured size. Looks `style` up by
/// hand rather than calling `TextStyle::resolve` (which *panics* if the
/// style isn't registered), falling back to `TextStyle::Monospace` so
/// render tests that build a bare `egui::Context` without `theme::apply`
/// keep working.
pub fn chat_font(style: &egui::Style) -> egui::FontId {
    style
        .text_styles
        .get(&chat_text_style())
        .cloned()
        .unwrap_or_else(|| egui::TextStyle::Monospace.resolve(style))
}

/// Rebuild the `egui::FontFamily` for the bold font family name parked by
/// `fonts::set_bold_font` (read back through `fonts::resolved_bold_family`).
pub fn bold_family(name: &str) -> egui::FontFamily {
    egui::FontFamily::Name(name.into())
}

/// Register the app's fonts: the chat family (+ its bold twin) for the
/// transcript, and a best-effort per-OS proportional face for everything
/// else. Both go through one `FontDefinitions`/`set_fonts` call, since a
/// second independent call would stomp the first (each starts from a fresh
/// `default()`). Returns the chat-bold family *name* (not `egui::FontFamily`,
/// so the caller can park it with `fonts::set_bold_font` without
/// depending on egui's type); reconstruct with [`bold_family`] at the point
/// of use. Always `Some` (the bundled `hack-bold.ttf` is the ultimate
/// fallback).
pub fn install(ctx: &egui::Context, prefs: FontPrefs<'_>) -> Option<String> {
    let bold_family = chat_bold_family();
    let mut fonts = egui::FontDefinitions::default();

    // Chat family: the user's choice if it still resolves, else Hack.
    if let Some(choice) = prefs.chat_font {
        if let Some((bytes, index)) = resolve(choice) {
            register(&mut fonts, "chat-regular", bytes, index);
            let list = fonts.families.entry(chat_family()).or_default();
            list.insert(0, "chat-regular".into());
        }
    }
    fonts
        .families
        .entry(chat_family())
        .or_insert_with(|| vec!["Hack".to_string()]);

    // Chat-bold: the user's chosen family's bold face if resolved and
    // cached at pick time, else the bundled Hack Bold.
    let bold_resolved = prefs
        .chat_font
        .and_then(resolve_bold)
        .is_some_and(|(bytes, index)| {
            register(&mut fonts, "chat-bold-regular", bytes, index);
            true
        });
    let list = fonts.families.entry(bold_family.clone()).or_default();
    if bold_resolved {
        list.insert(0, "chat-bold-regular".into());
    } else {
        fonts.font_data.insert(
            "hack-bold".into(),
            std::sync::Arc::new(egui::FontData::from_static(include_bytes!(
                "../../../assets/hack-bold.ttf"
            ))),
        );
        list.insert(0, "hack-bold".into());
    }
    // Fallbacks for glyphs the bold font lacks (emoji, CJK, …).
    list.extend([
        "Hack".to_string(),
        "NotoEmoji-Regular".to_string(),
        "emoji-icon-font".to_string(),
    ]);

    // App chrome: the user's choice if it still resolves, else the per-OS
    // default, else egui's own bundled proportional font.
    let mut chose_ui_font = false;
    if let Some(choice) = prefs.ui_font {
        if let Some((bytes, index)) = resolve(choice) {
            register(&mut fonts, "ui-chosen", bytes, index);
            fonts
                .families
                .entry(egui::FontFamily::Proportional)
                .or_default()
                .insert(0, "ui-chosen".into());
            chose_ui_font = true;
        }
    }
    if !chose_ui_font {
        add_os_ui_font(&mut fonts);
    }

    ctx.set_fonts(fonts);
    // Parked so `theme::apply` can tell whether the `chat`/`chat-bold`
    // families actually have font data behind them yet — see `chat_ready`.
    ctx.data_mut(|d| d.insert_temp(chat_ready_id(), true));
    Some(CHAT_BOLD_NAME.to_string())
}

cached_id! {
    fn chat_ready_id() => "0xchat_chat_family_ready";
}

/// Whether [`install`] has registered the `chat`/`chat-bold` families on
/// this `Context` yet — checked through a marker in the `Context`'s data
/// map rather than `ctx.fonts()`, since `Fonts` isn't available before a
/// `Context`'s first `run()` (`egui::Context::fonts` panics if called
/// earlier), which render tests that call `theme::apply` without driving a
/// frame would hit.
///
/// `theme::apply` checks this before adding the chat named text style to
/// `Style::text_styles` — without the guard, an untouched `Context` would
/// get a `text_styles` entry pointing at a family with no font data, which
/// panics deep inside epaint (`Fonts::font`).
pub fn chat_ready(ctx: &egui::Context) -> bool {
    ctx.data(|d| d.get_temp::<bool>(chat_ready_id()))
        .unwrap_or(false)
}

/// Insert `bytes` as a rasterizable font under `name`, at `index` (which face
/// in the file — 0 for a plain `.ttf`/`.otf`, the collection member index for
/// a `.ttc`). No-op if `bytes` doesn't parse, so a corrupt cached file can
/// never reach `ctx.set_fonts` and panic `epaint`'s eager atlas build.
fn register(fonts: &mut egui::FontDefinitions, name: &str, bytes: Vec<u8>, index: u32) {
    if !is_rasterizable_font(&bytes, index) {
        return;
    }
    fonts.font_data.insert(
        name.into(),
        std::sync::Arc::new(egui::FontData::from_blob(std::sync::Arc::new(bytes), index)),
    );
}

/// Resolve a [`FontChoice`] to font bytes + face index: the cached `path`
/// first (one `fs::read`, no font-directory scan) when `bold`/`italic`
/// aren't set (that cache is only ever the plain regular-weight, upright
/// face), else a `fontdb` lookup by `family` at the requested weight/style.
/// `None` if nothing resolves — callers fall back to their own default.
fn resolve(choice: &FontChoice) -> Option<(Vec<u8>, u32)> {
    let weight = style_weight(choice.bold);
    let style = style_slant(choice.italic);
    if weight == fontdb::Weight::NORMAL && style == fontdb::Style::Normal {
        if let Some(hit) = resolve_cached(choice.path.as_deref(), choice.index) {
            return Some(hit);
        }
    }
    with_catalog(|_, db| resolve_in(db, &choice.family, weight, style))?
}

/// The bold twin of [`resolve`], used for the chat family's mIRC `\x02`
/// rendering regardless of the base face's own `bold`/`italic` toggles: the
/// cached `bold_path` first (upright bold only), else a `fontdb` lookup for
/// the same family at `Weight::BOLD`, matching `choice.italic` too so an
/// italic chat font's inline bold stays italic.
fn resolve_bold(choice: &FontChoice) -> Option<(Vec<u8>, u32)> {
    let style = style_slant(choice.italic);
    if style == fontdb::Style::Normal {
        if let Some(hit) = resolve_cached(choice.bold_path.as_deref(), choice.bold_index) {
            return Some(hit);
        }
    }
    with_catalog(|_, db| resolve_in(db, &choice.family, fontdb::Weight::BOLD, style))?
}

fn style_weight(bold: bool) -> fontdb::Weight {
    if bold {
        fontdb::Weight::BOLD
    } else {
        fontdb::Weight::NORMAL
    }
}

fn style_slant(italic: bool) -> fontdb::Style {
    if italic {
        fontdb::Style::Italic
    } else {
        fontdb::Style::Normal
    }
}

/// Read a cached resolved-font path back, skipping a non-font or corrupt file
/// rather than erroring.
fn resolve_cached(path: Option<&str>, index: u32) -> Option<(Vec<u8>, u32)> {
    let bytes = std::fs::read(path?).ok()?;
    is_rasterizable_font(&bytes, index).then_some((bytes, index))
}

fn resolve_in(
    db: &fontdb::Database,
    family: &str,
    weight: fontdb::Weight,
    style: fontdb::Style,
) -> Option<(Vec<u8>, u32)> {
    let query = fontdb::Query {
        families: &[fontdb::Family::Name(family)],
        weight,
        style,
        ..Default::default()
    };
    let id = db.query(&query)?;
    db.with_face_data(id, |data, index| (data.to_vec(), index))
}

/// Best-effort: try each of [`crate::platform::Platform::ui_font_paths`] in
/// turn, registering the first one that both exists and parses as a font
/// egui can rasterize. Silently leaves `fonts` untouched (egui's
/// own bundled default) if none do.
///
/// Only ever touches the `Proportional` family — the transcript and
/// chat-bold rendering must keep using their own families.
fn add_os_ui_font(fonts: &mut egui::FontDefinitions) {
    const NAME: &str = "os-ui";
    for path in crate::platform::Platform::current().ui_font_paths() {
        let Ok(bytes) = std::fs::read(path) else {
            continue;
        };
        if !is_rasterizable_font(&bytes, 0) {
            continue;
        }
        fonts.font_data.insert(
            NAME.into(),
            std::sync::Arc::new(egui::FontData::from_owned(bytes)),
        );
        fonts
            .families
            .entry(egui::FontFamily::Proportional)
            .or_default()
            .insert(0, NAME.into());
        return;
    }
}

/// Whether face `index` of `bytes` parses as a font `epaint::text::Fonts`
/// can rasterize without panicking. `epaint` parses every registered font
/// eagerly with `skrifa` when it (re)builds its fonts — `FontRef` for the
/// face, then its charmap, outlines and metrics — and panics on failure;
/// doing the same here, ahead of `ctx.set_fonts`, means a bad font can
/// never crash startup. `catch_unwind` is defense-in-depth against any
/// other panic path.
fn is_rasterizable_font(bytes: &[u8], index: u32) -> bool {
    use skrifa::MetadataProvider as _;
    std::panic::catch_unwind(|| {
        skrifa::FontRef::from_index(bytes, index).is_ok_and(|font| {
            let _ = (font.charmap(), font.outline_glyphs());
            font.metrics(
                skrifa::instance::Size::unscaled(),
                skrifa::instance::LocationRef::default(),
            )
            .units_per_em
                > 0
        })
    })
    .unwrap_or(false)
}

/// One entry in the font picker: enough to render a combo-box row and filter
/// it. Deliberately not the whole `fontdb::FaceInfo` — that ties the picker
/// UI to the `fontdb` type across the module boundary for no benefit.
#[derive(Clone, Debug, PartialEq)]
pub struct FontEntry {
    pub family: String,
    pub monospaced: bool,
}

struct Catalog {
    db: fontdb::Database,
    entries: Vec<FontEntry>,
}

/// Where the background scan stands. `Failed` is final: the scan thread
/// panicked, and polling for a catalog that will never arrive would repaint
/// the Settings dialog every frame.
enum CatalogState {
    Loading,
    Ready(Catalog),
    Failed,
}

static CATALOG: OnceLock<Mutex<CatalogState>> = OnceLock::new();

fn catalog_cell() -> &'static Mutex<CatalogState> {
    CATALOG.get_or_init(|| Mutex::new(CatalogState::Loading))
}
static LOAD_STARTED: OnceLock<()> = OnceLock::new();

/// Kick off the background system-font scan if it hasn't started yet
/// (idempotent — safe to call every frame the Appearance tab is shown).
/// `fontdb::Database::load_system_fonts` can take real wall-clock time on a
/// machine with a large font collection, so it runs on a background thread;
/// a user who never opens the font picker never pays for it.
fn ensure_catalog_loading() {
    if LOAD_STARTED.set(()).is_ok() {
        std::thread::spawn(|| {
            let scanned = std::panic::catch_unwind(scan_system_fonts);
            if let Ok(mut guard) = catalog_cell().lock() {
                *guard = match scanned {
                    Ok(catalog) => CatalogState::Ready(catalog),
                    // the panic hook has already written crash.log
                    Err(_) => CatalogState::Failed,
                };
            }
        });
    }
}

/// The system font scan behind [`ensure_catalog_loading`]: every family,
/// once, sorted by name.
fn scan_system_fonts() -> Catalog {
    let mut db = fontdb::Database::new();
    db.load_system_fonts();
    let mut seen = HashSet::new();
    let mut entries: Vec<FontEntry> = Vec::new();
    for face in db.faces() {
        let Some((name, _)) = face.families.first() else {
            continue;
        };
        if seen.insert(name.clone()) {
            entries.push(FontEntry {
                family: name.clone(),
                monospaced: face.monospaced,
            });
        }
    }
    entries.sort_by(|a, b| a.family.cmp(&b.family));
    Catalog { db, entries }
}

/// Run `f` against the loaded catalog (the deduplicated, sorted family list,
/// plus the `fontdb::Database` needed to resolve a pick to bytes). Starts
/// the background scan if it hasn't already, and returns `None` while still
/// running — callers show a "Scanning fonts…" placeholder and request a
/// repaint rather than blocking the UI thread.
pub fn with_catalog<R>(f: impl FnOnce(&[FontEntry], &fontdb::Database) -> R) -> Option<R> {
    ensure_catalog_loading();
    let guard = catalog_cell().lock().ok()?;
    match &*guard {
        CatalogState::Ready(catalog) => Some(f(&catalog.entries, &catalog.db)),
        CatalogState::Loading | CatalogState::Failed => None,
    }
}

/// Whether the background system-font scan failed, so there will never be a
/// catalog to wait for.
pub fn catalog_failed() -> bool {
    catalog_cell()
        .lock()
        .is_ok_and(|guard| matches!(*guard, CatalogState::Failed))
}

/// Whether the background system-font scan has finished, without starting
/// it. `resolve`/`resolve_bold` fall back to their caller's default
/// whenever they need the catalog and it isn't ready yet. Exposed so
/// `sync_fonts` can retry `install` once the scan completes, since the
/// `FontChoice` hash it guards on doesn't change just because a background
/// thread finished.
pub fn catalog_ready() -> bool {
    CATALOG.get().is_some_and(|cell| {
        cell.lock()
            .is_ok_and(|guard| matches!(*guard, CatalogState::Ready(_)))
    })
}

/// Whether installing `prefs` needs the system font catalog, which
/// [`resolve`]/[`resolve_bold`] fall back to when a face has no usable
/// cached file: a bold or italic choice (only the upright regular and
/// upright bold faces are cached), or a cached file that's missing or
/// gone. Only such a choice is worth installing again once the catalog is
/// ready.
pub fn needs_catalog(prefs: FontPrefs<'_>) -> bool {
    let uncached = |path: Option<&str>| !path.is_some_and(|p| std::path::Path::new(p).is_file());
    let regular = |c: &FontChoice| c.bold || c.italic || uncached(c.path.as_deref());
    prefs.ui_font.is_some_and(regular)
        || prefs
            .chat_font
            .is_some_and(|c| regular(c) || uncached(c.bold_path.as_deref()))
}

/// Build a [`FontChoice`] for `family`, resolving both its regular and bold
/// faces against `db` — called from the Settings dialog at the moment a
/// family is picked. A face with no path (raw in-memory `Source::Binary`,
/// not produced by `load_system_fonts`) yields a `FontChoice` with
/// `path: None`, which [`resolve`] then re-resolves through the catalog
/// every subsequent startup.
pub fn choice_for(db: &fontdb::Database, family: &str) -> FontChoice {
    let mut choice = FontChoice {
        family: family.to_string(),
        ..Default::default()
    };
    let regular = fontdb::Query {
        families: &[fontdb::Family::Name(family)],
        weight: fontdb::Weight::NORMAL,
        ..Default::default()
    };
    if let Some(id) = db.query(&regular) {
        if let Some(face) = db.face(id) {
            choice.path = face_path(face);
            choice.index = face.index;
        }
    }
    let bold = fontdb::Query {
        families: &[fontdb::Family::Name(family)],
        weight: fontdb::Weight::BOLD,
        ..Default::default()
    };
    if let Some(id) = db.query(&bold) {
        if let Some(face) = db.face(id) {
            choice.bold_path = face_path(face);
            choice.bold_index = face.index;
        }
    }
    choice
}

fn face_path(face: &fontdb::FaceInfo) -> Option<String> {
    match &face.source {
        fontdb::Source::File(path) => Some(path.to_string_lossy().into_owned()),
        // Only reachable via `Database::make_shared_face_data`, which this
        // module never calls — `load_system_fonts` always yields `File`.
        // Handled anyway so a future fontdb version enabling it doesn't
        // silently drop the path.
        fontdb::Source::SharedFile(path, _) => Some(path.to_string_lossy().into_owned()),
        fontdb::Source::Binary(_) => None,
    }
}

cached_id! {
    /// Where `ui_impl` parks the bold monospace font family name this
    /// frontend registered (if any) — see `fonts::install`. Read from nine
    /// tab-body call sites that don't otherwise touch `ViewState`, so it
    /// lives here rather than as a field threaded through every signature.
    fn bold_font_id() => "0xchat_bold_font";
}
/// Park the bold font family name `ui_impl` just installed (or
/// cleared), for [`resolved_bold_family`] to read back.
pub fn set_bold_font(ctx: &egui::Context, name: Option<String>) {
    ctx.data_mut(|d| d.insert_temp(bold_font_id(), name));
}
/// The registered bold monospace font family, rebuilt into an
/// `egui::FontFamily`, the way every tab body needs it to pass to a
/// transcript/MOTD/WHOIS render call.
pub fn resolved_bold_family(ui: &egui::Ui) -> Option<egui::FontFamily> {
    ui.data(|d| d.get_temp::<Option<String>>(bold_font_id()))
        .flatten()
        .map(|name| crate::fonts::bold_family(&name))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::helpers::TestFrame as _;

    #[test]
    fn only_a_choice_without_a_usable_cached_face_needs_the_catalog() {
        let file = std::env::current_exe()
            .unwrap()
            .to_string_lossy()
            .into_owned();
        let cached = FontChoice {
            family: "Some Mono".into(),
            path: Some(file.clone()),
            bold_path: Some(file),
            ..Default::default()
        };
        let chat = |c: &FontChoice| {
            needs_catalog(FontPrefs {
                ui_font: None,
                chat_font: Some(c),
            })
        };
        let ui = |c: &FontChoice| {
            needs_catalog(FontPrefs {
                ui_font: Some(c),
                chat_font: None,
            })
        };
        assert!(!needs_catalog(FontPrefs::default()), "the default fonts");
        assert!(!chat(&cached) && !ui(&cached), "both faces cached");

        let bold = FontChoice {
            bold: true,
            ..cached.clone()
        };
        let italic = FontChoice {
            italic: true,
            ..cached.clone()
        };
        assert!(chat(&bold) && ui(&bold));
        assert!(chat(&italic) && ui(&italic));

        let no_path = FontChoice {
            path: None,
            ..cached.clone()
        };
        assert!(chat(&no_path) && ui(&no_path));
        let gone = FontChoice {
            path: Some("/nonexistent/font.ttf".into()),
            ..cached.clone()
        };
        assert!(chat(&gone) && ui(&gone));
        // the chat font's bold face is resolved too; the app font's isn't
        let no_bold = FontChoice {
            bold_path: None,
            ..cached
        };
        assert!(chat(&no_bold));
        assert!(!ui(&no_bold));
    }

    /// Starting with the default fonts must not scan the system fonts: only
    /// the font picker needs that. `LOAD_STARTED` is process-wide and other
    /// tests start the scan, so this runs again in a child process of its
    /// own, which does the checking.
    #[test]
    fn a_default_font_startup_never_scans_system_fonts() {
        const CHILD: &str = "OXCHAT_FONT_SCAN_CHILD";
        const NAME: &str = "fonts::tests::a_default_font_startup_never_scans_system_fonts";
        if std::env::var_os(CHILD).is_none() {
            let out = std::process::Command::new(std::env::current_exe().unwrap())
                .args(["--exact", NAME, "--test-threads=1"])
                .env(CHILD, "1")
                .output()
                .unwrap();
            let stdout = String::from_utf8_lossy(&out.stdout);
            assert!(
                out.status.success() && stdout.contains("1 passed"),
                "{stdout}{}",
                String::from_utf8_lossy(&out.stderr)
            );
            return;
        }
        // what `build_app` and then every frame do
        let ctx = egui::Context::default();
        install(&ctx, FontPrefs::default());
        for _ in 0..3 {
            let _ = ctx.test_frame(egui::RawInput::default(), |ui| {
                crate::app::sync_fonts(ui, FontPrefs::default());
            });
        }
        assert!(LOAD_STARTED.get().is_none(), "the system font scan started");
    }

    /// `add_os_ui_font` must never leave `fonts` worse than the `default()`
    /// it started from. Covers both outcomes without asserting which one
    /// this machine hits, since only macOS/Windows CI has a matching system
    /// font on disk — bare Linux runners fall through to the untouched-
    /// default branch.
    #[test]
    fn add_os_ui_font_either_validates_or_leaves_default_untouched() {
        let default_list = egui::FontDefinitions::default()
            .families
            .get(&egui::FontFamily::Proportional)
            .cloned()
            .unwrap_or_default();

        let mut fonts = egui::FontDefinitions::default();
        add_os_ui_font(&mut fonts);
        let list = fonts
            .families
            .get(&egui::FontFamily::Proportional)
            .cloned()
            .unwrap_or_default();

        if list == default_list {
            assert!(
                !fonts.font_data.contains_key("os-ui"),
                "family list is untouched, so no os-ui font_data should have been inserted either"
            );
        } else {
            assert_eq!(
                list.first().map(String::as_str),
                Some("os-ui"),
                "a changed family list must be the os-ui font prepended, not something else"
            );
            let bytes = fonts
                .font_data
                .get("os-ui")
                .expect("os-ui was named first, so it must be registered")
                .bytes()
                .to_vec();
            assert!(
                is_rasterizable_font(&bytes, 0),
                "a font this function registered must re-validate"
            );
        }
    }

    /// Pins the `chat`/`chat-bold` family names `install` hardcodes — a
    /// typo would silently detach the transcript's bold rendering.
    #[test]
    fn chat_and_chat_bold_families_are_distinct_named_families() {
        assert_eq!(chat_family(), egui::FontFamily::Name("chat".into()));
        assert_eq!(
            chat_bold_family(),
            egui::FontFamily::Name("chat-bold".into())
        );
        assert_ne!(chat_family(), chat_bold_family());
    }

    /// `chat_font` must never panic — render tests that build a bare
    /// `egui::Context` without `theme::apply` depend on this fallback.
    #[test]
    fn chat_font_falls_back_to_monospace_when_unregistered() {
        let ctx = egui::Context::default();
        let style = ctx.global_style();
        assert_eq!(
            chat_font(&style),
            egui::TextStyle::Monospace.resolve(&style)
        );
    }

    #[test]
    fn is_rasterizable_font_rejects_garbage_bytes() {
        assert!(!is_rasterizable_font(b"not a font", 0));
        assert!(!is_rasterizable_font(&[], 0));
    }

    /// The face index is checked too: a plain `.ttf` holds only face 0, so
    /// a cached index pointing past it (a `.ttc` replaced by a `.ttf` at
    /// the same path) must be rejected rather than reach `epaint`.
    #[test]
    fn is_rasterizable_font_checks_the_face_index() {
        let bytes = include_bytes!("../../../assets/hack-bold.ttf");
        assert!(is_rasterizable_font(bytes, 0));
        assert!(!is_rasterizable_font(bytes, 1));
    }

    /// A `FontChoice` whose cached path is gone and whose family isn't
    /// installed anywhere must resolve to `None` rather than panicking or
    /// blocking. Machine-independent: asserts only that resolution fails for
    /// a name that cannot exist, not anything about what IS installed.
    #[test]
    fn resolve_falls_back_to_none_for_an_unresolvable_choice() {
        let choice = FontChoice {
            family: "0xchat-test-font-that-does-not-exist".into(),
            path: Some("/no/such/path/definitely-missing.ttf".into()),
            index: 0,
            bold_path: None,
            bold_index: 0,
            bold: false,
            italic: false,
        };
        assert_eq!(resolve(&choice), None);
    }

    use crate::test_support::*;

    #[test]
    fn bold_font_registers_on_this_machine() {
        let ctx = eframe::egui::Context::default();
        let family_name = crate::fonts::install(&ctx, crate::fonts::FontPrefs::default())
            .expect("the bundled Hack Bold should load");
        let family = crate::fonts::bold_family(&family_name);
        let font_id = eframe::egui::FontId::monospace(14.0);
        let mut job = eframe::egui::text::LayoutJob::default();
        append_mirc_formatted(
            &mut job,
            "\u{2}#168\u{2} plain",
            &font_id,
            Some(&family),
            eframe::egui::Color32::WHITE,
            true,
            false,
        );
        assert_eq!(job.sections.len(), 2, "sections: {:?}", job.sections);
        assert_eq!(job.sections[0].format.font_id.family, family);
        assert_eq!(
            job.sections[1].format.font_id.family,
            eframe::egui::FontFamily::Monospace
        );
    }
}
