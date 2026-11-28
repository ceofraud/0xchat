//! The eframe entry point: wraps [`IrcApp`] (from `oxchat_core`) in a
//! local newtype so this crate can implement the foreign `eframe::App`
//! trait for it (the orphan rule blocks `impl eframe::App for IrcApp`
//! directly, since neither the trait nor the type are defined here).
//!
//! `logic_impl`/`ui_impl`/`on_exit_impl` are free functions taking
//! `&mut IrcApp` rather than methods on `EguiApp`, so they read exactly
//! like the old `impl eframe::App for IrcApp` body did (`self.` -> `app.`).
//! The per-frame connection/DCC-draining, read-marking, reconnect-timer and
//! window-save-flush logic lives in [`IrcApp::tick`], shared with any other
//! frontend, and runs from `logic_impl` so it continues while the window is
//! minimized.

use eframe::egui;
use oxchat_core::app::{IrcApp, RejoinDialogAction};
use oxchat_core::config::{DarkTheme, ThemeMode};
use oxchat_core::dcc::DccTransferStatus;
use oxchat_core::model::Tab;

#[cfg(not(target_os = "macos"))]
use crate::bars::MenuBar;
use crate::dialogs::{Dialogs, SettingsTab};
use crate::helpers::cached_id;
use crate::tabs::*;
use crate::theme;
use crate::windows::{self, DialogSize};

/// Sizes for the dialogs `ui_impl` hosts as their own OS windows — see
/// [`crate::windows::dialog_window`]. Each `min` is roughly two thirds of
/// the default so the OS can't shrink one into uselessness.
const IDENTITY_SIZE: DialogSize = DialogSize {
    // The four-field form needs about 160px before the viewport's margins;
    // this keeps the window snug while retaining a little breathing room.
    default: [420.0, 220.0],
    min: [320.0, 200.0],
    resizable: true,
};
/// Tuned to the Servers picker's own measured natural size at the default
/// UI font with one saved server — the Quick Access chip card and the Quick
/// Connect toggle row both add to this, same reasoning as
/// `SERVER_FORM_SIZE`'s measured (not round) default. Re-measure (the
/// render test `networks_window_shrinks_back_after_leaving_the_edit_form`
/// fails when it drifts) whenever the picker's layout changes.
const NETWORKS_SIZE: DialogSize = DialogSize {
    default: [400.0, 255.0],
    min: [320.0, 150.0],
    resizable: true,
};
/// The Add/Edit Server form has far more rows than the Servers picker, so it
/// gets a taller default, but remains content-sized. Returning to the
/// picker reapplies `NETWORKS_SIZE`, shrinking the same native window again.
///
/// `default` is the form's own measured natural size at the default UI
/// font (`settle_dialog`, run with a floor of `[_, 0.0]`, converges on
/// ~460x632 with the NickServ rows) plus a couple of points of slack, not
/// a round number picked by eye.
const SERVER_FORM_SIZE: DialogSize = DialogSize {
    default: [460.0, 634.0],
    min: [380.0, 360.0],
    resizable: true,
};
const SETTINGS_SIZE: DialogSize = DialogSize {
    // Keep the compact dialog, but leave enough room for the tab strip,
    // settings content, and Save/Cancel row to coexist without crowding.
    default: [482.0, 402.0],
    min: [360.0, 300.0],
    resizable: true,
};
/// About's content is short and fixed, so this is its final size at the
/// default UI font: `ui_about`'s measured natural size, just wide enough
/// for the one-line blurb (it wraps below 416px) plus a couple of points
/// of slack — see `about_window_fits_its_text`, which fails when the body
/// changes and this drifts. It stays resizable like the rest: a window
/// that fits itself to its text (see [`windows::dialog_window`]) has to be
/// free to change size, and a non-resizable one is pinned to its creation
/// size outright on Wayland. The height follows the OS's item spacing
/// (`Platform::spacing`), which separates the body's four stacked rows.
const ABOUT_SIZE: DialogSize = DialogSize {
    default: [
        418.0,
        191.0
            + 4.0
                * crate::platform::Platform::current()
                    .spacing()
                    .item_spacing
                    .y,
    ],
    min: [320.0, 200.0],
    resizable: true,
};
/// The About window's body: icon, name, version and build, blurb.
fn ui_about(ui: &mut egui::Ui) {
    ui.add_space(16.0);
    ui.vertical_centered(|ui| {
        let icon = crate::helpers::app_icon_texture(ui.ctx());
        ui.add(egui::Image::new(&icon).fit_to_exact_size(egui::vec2(64.0, 64.0)));
        ui.add_space(12.0);
        ui.label(egui::RichText::new("0xchat").size(28.0).strong());
        ui.label(oxchat_core::VERSION);
        ui.weak(format!("Build {}", oxchat_core::BUILD));
        ui.add_space(6.0);
        ui.label("A minimal Internet Relay Chat client written in Rust with egui/eframe.");
    });
}

/// Size the Rejoin dialog to the number of visible channel choices. The
/// common one-channel case stays close to its content; longer lists grow up
/// to the scrollable cap instead of leaving a large empty panel.
///
/// The constants are a headless measurement of the dialog's own body:
///
/// - label + checkbox list + Rejoin/Skip row, each 24px apart, under a
///   `CentralPanel` with fixed 8px top/bottom margins;
/// - a one-off test rendered this exact layout at `n` = 1..20 channels and
///   read back `ui.min_rect()`; and
/// - the result was 100px at one channel, +24px per channel after, capped at
///   282px once the list's own 200px scroll cap takes over (around 9
///   channels), plus 24px (12px each side) from
///   `theme::card_filling_width`.
///
/// Any residual mismatch self-corrects next frame anyway — see
/// `windows::fit_to_content` — so this is only a starting point.
fn rejoin_size(channel_count: usize) -> DialogSize {
    let visible_rows = channel_count.max(1) as f32;
    DialogSize {
        default: [384.0, (100.0 + visible_rows * 24.0).min(306.0)],
        min: [300.0, 100.0],
        resizable: true,
    }
}

/// The "Download again?" prompt's (`app.ui.pending_redownload`) starting
/// size — a headless measurement of `ui_redownload_prompt`'s own body (the
/// card-framed message, then the Yes/No row below it) at the default UI
/// font for a typical XDCC-length filename, not a guess: see
/// `redownload_window_fits_a_typical_and_a_long_filename` in
/// this file's tests, which pins this exact number and also proves the
/// window grows for a filename too long to fit it. Kept generous enough
/// that most filenames need no growth at all.
const REDOWNLOAD_SIZE: DialogSize = DialogSize {
    default: [360.0, 124.0],
    min: [300.0, 110.0],
    resizable: true,
};

/// The "Download again?" prompt's body: the message in the same rounded
/// card every other dialog frames its content in
/// (`theme::card_filling_width`), with the Yes/No row below the card —
/// matching the Rejoin dialog's card-then-buttons shape. Returns which
/// button was clicked, if any, this frame.
fn ui_redownload_prompt(ui: &mut egui::Ui, filename: &str) -> Option<bool> {
    theme::card_filling_width(ui, |ui| {
        ui.label(format!(
            "\"{filename}\" is already in your download history. Download it again?"
        ));
    });
    ui.add_space(8.0);
    let mut answer = None;
    ui.horizontal(|ui| {
        let pal = theme::pal(ui);
        if ui.add(theme::primary_button(pal, "Yes")).clicked() {
            answer = Some(true);
        }
        if ui.button("No").clicked() {
            answer = Some(false);
        }
    });
    answer
}

/// The "Join channel?" prompt's (`app.ui.pending_xdcc_join`) starting size:
/// the same card-then-buttons shape as `REDOWNLOAD_SIZE`, sized for its
/// longer two-line message — see `xdcc_join_window_fits_its_message`.
const XDCC_JOIN_SIZE: DialogSize = DialogSize {
    default: [360.0, 124.0],
    min: [300.0, 110.0],
    resizable: true,
};

/// The "Join channel?" prompt's body: why the pack can't be requested yet
/// and what Join will do, in a card, with the Join/Cancel row below it.
/// `connected` says whether the pack's server is already connected — if
/// not, Join connects to it first. Returns which button was clicked, if
/// any, this frame.
fn ui_xdcc_join_prompt(
    ui: &mut egui::Ui,
    channel: &str,
    network: &str,
    connected: bool,
) -> Option<bool> {
    theme::card_filling_width(ui, |ui| {
        ui.label(if connected {
            format!(
                "You're not in {channel} on {network}, so its bot won't take a request yet. \
                 Join {channel}?"
            )
        } else {
            format!(
                "{network} isn't connected, so the bot in {channel} can't be asked yet. \
                 Connect to {network} and join {channel}?"
            )
        });
    });
    ui.add_space(8.0);
    let mut answer = None;
    ui.horizontal(|ui| {
        let pal = theme::pal(ui);
        let join = if connected {
            "Join"
        } else {
            "Connect and Join"
        };
        if ui.add(theme::primary_button(pal, join)).clicked() {
            answer = Some(true);
        }
        if ui.button("Cancel").clicked() {
            answer = Some(false);
        }
    });
    answer
}

pub struct EguiApp {
    app: IrcApp,
    /// Presentation caches and ephemeral UI state the engine never reads —
    /// see `view::ViewState`'s own doc comment.
    view: crate::view::ViewState,
    /// Temporary selection in the Settings modal. This is frontend state, not
    /// a persisted application preference.
    settings_tab: SettingsTab,
    #[cfg(target_os = "macos")]
    native_menu: Option<crate::native_menu::NativeMenu>,
    #[cfg(target_os = "macos")]
    native_menu_tried: bool,
    /// Frame-to-frame bookkeeping for the dialog windows. This is pure egui
    /// immediate-mode plumbing — "was this window already open last frame"
    /// — so it belongs to the frontend hosting them, not to the shared
    /// engine state.
    latches: FrameLatches,
    /// Set once a frame panics. From then on `logic` and `ui` skip
    /// `logic_impl`/`ui_impl` entirely (the engine state that panicked may be inconsistent, and
    /// re-running it every frame would just panic again) and shows a
    /// crash screen instead — the window stays open and visible rather
    /// than vanishing with the panic, which is the whole point: a network
    /// event (a ban, a kill) is indistinguishable from a crash if the
    /// window disappears either way.
    crash: Option<String>,
}

impl EguiApp {
    pub fn new(app: IrcApp) -> Self {
        Self {
            app,
            view: crate::view::ViewState::default(),
            settings_tab: SettingsTab::default(),
            #[cfg(target_os = "macos")]
            native_menu: None,
            #[cfg(target_os = "macos")]
            native_menu_tried: false,
            latches: FrameLatches::default(),
            crash: None,
        }
    }
}

/// What the previous frame looked like, for deciding whether a dialog window
/// should be freshly positioned this frame.
#[derive(Default)]
struct FrameLatches {
    /// Which dialogs were open last frame, so each is positioned over the
    /// app window on the frame it opens rather than on every frame —
    /// positioning it every frame would fight the user dragging it
    /// elsewhere, or to another monitor entirely.
    was_open: DialogOpenState,
    /// How far the check of the restored window position against the
    /// monitor it landed on has got (see [`placement_step`]).
    placement: Placement,
    /// When the local UTC offset was last read (see [`crate::local_offset`]).
    offset_read_at: Option<std::time::Instant>,
    /// When the window was hidden for a close that a later frame carries
    /// out (see [`hide_when_closing`]).
    hidden_for_close: Option<std::time::Instant>,
    /// Until when the Networks window is re-centred over the app window
    /// while it resizes between the picker and the much taller server form.
    networks_recenter_until: Option<std::time::Instant>,
}

/// How long [`FrameLatches::networks_recenter_until`] keeps re-centring: a
/// view switch settles its fitted size within a few frames.
const NETWORKS_RECENTER: std::time::Duration = std::time::Duration::from_millis(400);

/// Open/closed latches for the four singleton dialog windows.
#[derive(Default)]
struct DialogOpenState {
    identity: bool,
    networks: bool,
    prefs: bool,
    about: bool,
    redownload: bool,
    xdcc_join: bool,
    nickserv: bool,
    /// The Networks window showed the Add/Edit Server form last frame.
    server_form: bool,
}

impl eframe::App for EguiApp {
    /// Everything that must keep running while the window is minimized or
    /// hidden, when eframe skips [`Self::ui`] and calls only this: draining
    /// connection/DCC events, timers, saves, and finishing a close that
    /// [`hide_when_closing`] started.
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        #[cfg(target_os = "macos")]
        if !self.native_menu_tried {
            // once: a menu that can't be built won't be on a retry either,
            // and retrying cost a failed build every frame
            self.native_menu_tried = true;
            match crate::native_menu::NativeMenu::new(ctx.clone()) {
                Ok(menu) => self.native_menu = Some(menu),
                Err(e) => oxchat_core::paths::log_crash(&format!(
                    "the macOS menu bar could not be created: {e}"
                )),
            }
        }
        if self.crash.is_none() {
            let app = &mut self.app;
            let latches = &mut self.latches;
            #[cfg(target_os = "macos")]
            let view = &mut self.view;
            #[cfg(target_os = "macos")]
            let native_menu = &mut self.native_menu;
            if let Err(payload) = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                // inside the guard: a menu action runs engine code too
                #[cfg(target_os = "macos")]
                if let Some(menu) = native_menu {
                    menu.sync_and_dispatch(app, view, ctx);
                }
                logic_impl(app, latches, ctx);
            })) {
                self.crash = Some(panic_payload_message(&payload));
            }
        }
        // after a crash the engine state may be inconsistent: the menu
        // bar only still offers Quit
        #[cfg(target_os = "macos")]
        if self.crash.is_some() {
            if let Some(menu) = &mut self.native_menu {
                menu.dispatch_quit_only(ctx);
            }
        }
        hide_when_closing(
            ctx,
            &mut self.latches.hidden_for_close,
            HIDE_BEFORE_CLOSE,
            std::time::Instant::now(),
        );
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        if self.crash.is_none() {
            let app = &mut self.app;
            let view = &mut self.view;
            let latches = &mut self.latches;
            let settings_tab = &mut self.settings_tab;
            if let Err(payload) = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                ui_impl(app, view, latches, settings_tab, ui);
            })) {
                self.crash = Some(panic_payload_message(&payload));
            }
        }
        if let Some(msg) = &self.crash {
            show_crash_screen(ui, msg);
        }
    }

    fn on_exit(&mut self) {
        let app = &mut self.app;
        // Best-effort even after a crash: still try to flush settings and
        // send QUIT rather than leaving the server to time us out.
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            on_exit_impl(app);
        }));
    }
}

/// How long the window gets to leave the screen before the close that
/// runs `on_exit`; see [`hide_when_closing`].
///
/// macOS animates hiding a window (about a third of a second here), and
/// the animation only runs while the main thread keeps turning its run
/// loop. `on_exit` blocks that thread, so a window hidden in the closing
/// frame stayed on screen, frozen, for the whole shutdown.
#[cfg(target_os = "macos")]
const HIDE_BEFORE_CLOSE: std::time::Duration = std::time::Duration::from_millis(500);
#[cfg(not(target_os = "macos"))]
const HIDE_BEFORE_CLOSE: std::time::Duration = std::time::Duration::ZERO;

/// Hide the window when it closes, rather than leave it on screen frozen:
/// eframe calls `on_exit` right after the frame that closes the window, and
/// `on_exit` can block for seconds (flushing saves, waiting for QUIT to
/// reach each server).
///
/// With no `settle` time the window hides in the closing frame, whose
/// viewport commands eframe applies before `on_exit`. Otherwise the first
/// close request is cancelled and the window hidden, frames keep running
/// for `settle`, and then the window closes for real. winit on macOS
/// delivers frames to a hidden window (it queues redraws itself), so the
/// closing frame comes.
pub(crate) fn hide_when_closing(
    ctx: &egui::Context,
    hidden_for_close: &mut Option<std::time::Instant>,
    settle: std::time::Duration,
    now: std::time::Instant,
) {
    let close_requested = ctx.input(|i| i.viewport().close_requested());
    if close_requested {
        ctx.send_viewport_cmd(egui::ViewportCommand::Visible(false));
    }
    if !close_requested && hidden_for_close.is_none() {
        return;
    }
    let hidden_at = *hidden_for_close.get_or_insert(now);
    let left = settle.saturating_sub(now.duration_since(hidden_at));
    if left.is_zero() {
        // a close requested now goes through; after the wait, ask for it
        if !close_requested {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            ctx.request_repaint();
        }
    } else {
        if close_requested {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
        }
        ctx.request_repaint_after(left);
    }
}

/// Pull a printable message out of a `catch_unwind` payload — panics
/// usually carry a `&str` or `String`, but the type is `dyn Any` so
/// anything else falls back to a generic label.
fn panic_payload_message(payload: &(dyn std::any::Any + Send)) -> String {
    if let Some(s) = payload.downcast_ref::<&str>() {
        (*s).to_string()
    } else if let Some(s) = payload.downcast_ref::<String>() {
        s.clone()
    } else {
        "unknown panic (no message)".to_string()
    }
}

/// A full-window error screen shown after a GUI-thread panic, in place of
/// the normal UI. The window itself is deliberately kept open — see the
/// `crash` field's doc comment.
fn show_crash_screen(ui: &mut egui::Ui, msg: &str) {
    egui::CentralPanel::default().show(ui, |ui| {
        ui.vertical_centered(|ui| {
            ui.add_space(40.0);
            ui.heading("0xchat hit an unexpected error");
            ui.add_space(8.0);
            ui.label(
                "The window stayed open so you can see what happened, instead of just closing.",
            );
            ui.add_space(12.0);
            egui::Frame::group(ui.style()).show(ui, |ui| {
                ui.set_max_width(560.0);
                ui.label(msg);
            });
            ui.add_space(12.0);
            ui.label("Full details were appended to crash.log in the data directory.");
            ui.label("Please restart 0xchat to reconnect.");
        });
    });
}

cached_id! {
    fn theme_preference_id() => "0xchat_theme_preference";
}

cached_id! {
    /// Where `ui_impl` parks a `u64` hash of the two font choices last
    /// registered, the same way `theme::StyleKey` parks its own guard. A
    /// hash rather than the two `Option<FontChoice>` values themselves
    /// (each up to three `String`s): comparing by hash costs one `u64`
    /// clone out of the data map per frame instead of cloning both
    /// `FontChoice`s out to compare against the freshly-built pair.
    fn font_key_id() => "0xchat_font_key";
}

cached_id! {
    /// Where `ui_impl` parks whether the background font-catalog scan
    /// had finished as of the last frame — see the retry this guards in
    /// `ui_impl`.
    fn font_catalog_ready_id() => "0xchat_font_catalog_ready";
}

/// Hash of the two font choices, for the [`font_key_id`] guard.
fn font_choice_hash(
    ui_font: Option<&oxchat_core::config::FontChoice>,
    chat_font: Option<&oxchat_core::config::FontChoice>,
) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    ui_font.hash(&mut h);
    chat_font.hash(&mut h);
    h.finish()
}

/// Re-register fonts whenever the chosen app/chat font changes. This is
/// rare and user-initiated (the Settings dialog), so paying for a
/// `set_fonts` call (and the atlas rebuild it forces) inline on that one
/// frame is fine; the hash comparison, parked the same way `theme::apply`
/// parks its own guard, means every other frame pays only one `u64` lookup
/// and compare.
///
/// A choice may also need the system font catalog, scanned on a background
/// thread (see `fonts::with_catalog`): a bold or italic face, or one with
/// no cached file. Such a choice falls back (OS/Hack font) until the scan
/// is done, and would stay on the fallback for the session, since nothing
/// changes the hash when a background thread finishes. So it's installed
/// once more, the frame the scan finishes. Only then: installing reads the
/// font files again and rebuilds the atlas, and whether the catalog is
/// ready is checked without starting the scan, which only the font picker
/// and such a choice should do.
pub(crate) fn sync_fonts(ctx: &egui::Context, prefs: crate::fonts::FontPrefs<'_>) {
    let catalog_ready_now = crate::fonts::catalog_ready();
    let catalog_became_ready = catalog_ready_now
        && ctx.data(|d| d.get_temp::<bool>(font_catalog_ready_id())) != Some(true);
    ctx.data_mut(|d| d.insert_temp(font_catalog_ready_id(), catalog_ready_now));

    let font_hash = font_choice_hash(prefs.ui_font, prefs.chat_font);
    let chosen_changed = ctx.data(|d| d.get_temp::<u64>(font_key_id())) != Some(font_hash);
    if chosen_changed || (catalog_became_ready && crate::fonts::needs_catalog(prefs)) {
        let bold_font = crate::fonts::install(ctx, prefs);
        crate::fonts::set_bold_font(ctx, bold_font);
        ctx.data_mut(|d| d.insert_temp(font_key_id(), font_hash));
    }
}

/// The geometry to save for a window in its normal (not maximized) state:
/// the outer position, which `ViewportBuilder::with_position` restores, and
/// the inner size, which `with_inner_size` restores. Saving the outer size
/// instead grew the window by its title bar on every launch.
pub(crate) fn normal_window_state(
    outer: egui::Rect,
    inner: Option<egui::Rect>,
    monitor: Option<[f32; 2]>,
) -> oxchat_core::config::WindowState {
    let size = inner.unwrap_or(outer).size();
    oxchat_core::config::WindowState {
        x: outer.min.x,
        y: outer.min.y,
        width: size.x,
        height: size.y,
        maximized: false,
        monitor,
    }
}

/// Progress of moving a restored window back on screen.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Placement {
    /// The window hasn't reported its position yet.
    #[default]
    Unchecked,
    /// It was on no monitor and has been moved to the screen origin; it is
    /// centred once its monitor is known.
    Recenter,
    Done,
}

/// One frame of the placement check: the next state, and where to move the
/// window, if anywhere. A window on no monitor has no monitor size to
/// centre on, so it first goes to the origin, which is on the main monitor,
/// and is centred on a later frame.
pub(crate) fn placement_step(
    state: Placement,
    saved: Option<oxchat_core::config::WindowState>,
    monitor_size: Option<egui::Vec2>,
    window_size: egui::Vec2,
) -> (Placement, Option<egui::Pos2>) {
    let centre = |m: egui::Vec2| ((m - window_size) / 2.0).max(egui::Vec2::ZERO).to_pos2();
    match (state, monitor_size) {
        (Placement::Unchecked, m) => {
            if !restored_window_is_misplaced(saved, m.map(|m| [m.x, m.y])) {
                (Placement::Done, None)
            } else if let Some(m) = m {
                (Placement::Done, Some(centre(m)))
            } else {
                (Placement::Recenter, Some(egui::Pos2::ZERO))
            }
        }
        (Placement::Recenter, Some(m)) => (Placement::Done, Some(centre(m))),
        (state, _) => (state, None),
    }
}

/// Whether the window restored from `saved` has to be moved: it is on no
/// monitor at all (`monitor` is `None`, as macOS reports for an off-screen
/// window), or on one of a different size than it was saved on — the
/// display setup changed, e.g. an external monitor was unplugged, and the
/// saved position may point off-screen. Other platforms report the
/// nearest monitor, and eframe 0.29 gives no monitor positions to check
/// the rect against directly.
pub(crate) fn restored_window_is_misplaced(
    saved: Option<oxchat_core::config::WindowState>,
    monitor: Option<[f32; 2]>,
) -> bool {
    let Some(saved) = saved else {
        return false; // no saved geometry: eframe centered the window
    };
    match (saved.monitor, monitor) {
        (_, None) => true,
        (Some(before), Some(now)) => {
            (before[0] - now[0]).abs() > 1.0 || (before[1] - now[1]).abs() > 1.0
        }
        // saved by a build that didn't record the monitor
        (None, Some(_)) => false,
    }
}

/// The per-frame engine work, run whether or not the window is visible —
/// see [`eframe::App::logic`] on [`EguiApp`].
fn logic_impl(app: &mut IrcApp, latches: &mut FrameLatches, ctx: &egui::Context) {
    // Track the window's geometry (position/size/maximized) so it can be
    // restored on the next launch. Only the *normal* (non-maximized,
    // non-minimized, non-fullscreen) rect is recorded as the restorable
    // size; `maximized` is tracked separately so un-maximizing falls back
    // to a sane size rather than the maximized rect.
    let (outer_rect, inner_rect, maximized, minimized, fullscreen, monitor_size) = ctx.input(|i| {
        let v = i.viewport();
        (
            v.outer_rect,
            v.inner_rect,
            v.maximized.unwrap_or(false),
            v.minimized.unwrap_or(false),
            v.fullscreen.unwrap_or(false),
            v.monitor_size,
        )
    });
    let monitor = monitor_size.map(|m| [m.x, m.y]);
    // follow a daylight-saving change (or a moved laptop) in a long session
    let now = std::time::Instant::now();
    if latches
        .offset_read_at
        .is_none_or(|at| now.duration_since(at) >= crate::local_offset::RECHECK)
    {
        latches.offset_read_at = Some(now);
        if let Some(offset) = crate::local_offset::current() {
            app.ui.utc_offset_secs = offset;
        }
    }
    // eframe 0.29 lists no monitors before the window opens, so the saved
    // position is applied blindly; check it once the window is up
    if let Some(rect) = outer_rect {
        let (next, pos) =
            placement_step(latches.placement, app.ui.window, monitor_size, rect.size());
        latches.placement = next;
        if let Some(pos) = pos {
            // the tracking below records the corrected position once
            // the move lands
            ctx.send_viewport_cmd(egui::ViewportCommand::OuterPosition(pos));
        }
    }
    if let Some(rect) = outer_rect {
        if !minimized && !fullscreen {
            let candidate = if maximized {
                // Keep whatever normal-size rect is already stored; just
                // flip the flag so the next un-maximize restores it.
                app.ui.window.map(|w| oxchat_core::config::WindowState {
                    maximized: true,
                    ..w
                })
            } else {
                Some(normal_window_state(rect, inner_rect, monitor))
            };
            if let Some(candidate) = candidate {
                let changed = match app.ui.window {
                    Some(w) => {
                        (w.x - candidate.x).abs() > 1.0
                            || (w.y - candidate.y).abs() > 1.0
                            || (w.width - candidate.width).abs() > 1.0
                            || (w.height - candidate.height).abs() > 1.0
                            || w.maximized != candidate.maximized
                    }
                    None => true,
                };
                if changed {
                    app.ui.window = Some(candidate);
                    app.ui.window_save_due = Some(
                        std::time::Instant::now() + oxchat_core::app::frame::WINDOW_SAVE_DEBOUNCE,
                    );
                }
            }
        }
    }

    // Shared per-frame maintenance: flush a due window-geometry save,
    // drain connection/DCC events, mark the active tab read, fire elapsed
    // reconnect timers, and fall back to the Connect tab if needed.
    let hints = app.tick();
    if let Some(d) = hints.repaint_after {
        // egui is reactive: without this the flush frame never runs once
        // the user stops moving the mouse/keyboard.
        ctx.request_repaint_after(d);
    }
    if hints.request_user_attention && !ctx.input(|i| i.viewport().focused.unwrap_or(true)) {
        ctx.send_viewport_cmd(egui::ViewportCommand::RequestUserAttention(
            egui::UserAttentionType::Informational,
        ));
    }
}

/// The root viewport's UI, run only while the window is visible.
fn ui_impl(
    app: &mut IrcApp,
    view: &mut crate::view::ViewState,
    latches: &mut FrameLatches,
    settings_tab: &mut SettingsTab,
    ui: &mut egui::Ui,
) {
    // A handle, not a borrow of `ui`: the panels below need `ui` mutably.
    let ctx = &ui.ctx().clone();
    // where a dialog opening this frame is centered
    let outer_rect = ctx.input(|i| i.viewport().outer_rect);

    // Theme: resolve System/Dark/Light/Darcula against the OS via
    // egui's own mechanism (System falls back to Dark when the OS
    // preference isn't reported, e.g. in headless tests), then build the
    // matching palette — see `theme::apply` for the full style. Darcula
    // asks egui for a dark `ThemePreference` (egui itself only knows
    // light/dark) and then overrides the resolved variant; `System`
    // deliberately never resolves to Darcula, since the OS has no notion
    // of it.
    let preference = match app.ui.theme_mode {
        ThemeMode::System => egui::ThemePreference::System,
        ThemeMode::Dark | ThemeMode::Darcula => egui::ThemePreference::Dark,
        ThemeMode::Light => egui::ThemePreference::Light,
    };
    // Where winit can't report the OS theme (Linux), egui resolves System
    // to `fallback_theme`; point that at what the desktop says instead of
    // egui's fixed dark default (see `platform::os_fallback_theme`).
    let os_theme = crate::platform::os_fallback_theme(ctx);
    if let Some(os_theme) = os_theme {
        if ctx.options(|o| o.fallback_theme) != os_theme {
            ctx.options_mut(|o| o.fallback_theme = os_theme);
        }
    }
    // Guarded like the font/style caches below: `set_theme` takes a lock on
    // shared Context state to write a value that only actually changes when
    // the user picks a different theme in Settings. `ctx.theme()` below
    // still resolves "System" against the OS's current preference fresh
    // every call regardless of when `set_theme` last ran, so skipping an
    // unchanged write here doesn't stop the app from following a live OS
    // theme switch.
    if ctx.data(|d| d.get_temp::<egui::ThemePreference>(theme_preference_id())) != Some(preference)
    {
        ctx.set_theme(preference);
        ctx.data_mut(|d| d.insert_temp(theme_preference_id(), preference));
    }
    // The desktop's own answer, when there is one, wins for System:
    // `sync_window_theme` sets the window's theme, which egui could
    // otherwise read back as the OS's.
    let resolved = match (app.ui.theme_mode, os_theme) {
        (ThemeMode::System, Some(os_theme)) => os_theme,
        _ => ctx.theme(),
    };
    let variant = if app.ui.theme_mode == ThemeMode::Darcula {
        theme::Variant::Darcula
    } else if resolved == egui::Theme::Light {
        theme::Variant::Light
    } else if app.ui.dark_theme == DarkTheme::Darcula {
        // Any other dark resolution (pinned `Dark`, or `System` against a
        // dark OS) follows the "Default dark theme" preference.
        theme::Variant::Darcula
    } else {
        theme::Variant::Dark
    };

    sync_fonts(
        ctx,
        crate::fonts::FontPrefs {
            ui_font: app.ui.ui_font.as_ref(),
            chat_font: app.ui.chat_font.as_ref(),
        },
    );

    theme::apply(
        ctx,
        variant,
        app.ui.accent_mode,
        app.ui.ui_font_size,
        app.ui.chat_font_size,
    );
    // The root `Ui` copied the global style when this pass began, so a
    // style `apply` just changed reaches the panels below only through it.
    ui.set_style(ctx.global_style());
    crate::platform::sync_window_theme(ctx);

    // macOS owns the application menu in the native menu bar; other
    // platforms retain the in-window mIRC-style menu.
    #[cfg(not(target_os = "macos"))]
    egui::Panel::top("menu_bar").show(ui, |ui| {
        app.ui_menu_bar(view, ui);
    });
    // Bottom: the mIRC-style status bar hugs the very bottom edge, and the
    // input bar (Send + chat/command line) sits directly above it.
    crate::bars::ui_bottom_panels(app, view, ui);

    // Left (or top, for Studio): the navigation shell.
    crate::nav::ui_navigation(app, view, ui);

    // The tab-body traits below (`ServerTab`, `ChannelTab`, …) still address
    // sessions/channels/DMs/DCC chats by `Vec` position — every render call
    // below this point is a single synchronous pass with no removal in the
    // middle, so a position is as safe there as it ever was. `Tab` itself
    // holds stable ids (see `oxchat_core::ids`), so this dispatch is the one
    // place that resolves an id back to "which position is that right now",
    // once per frame, before handing a plain position down.
    egui::CentralPanel::default().show(ui, |ui| match app.ui.active {
        Tab::Connect => app.ui_empty_tab(ui),
        Tab::Server(sid) => match app.session_index(sid) {
            Some(si) => app.ui_server_tab(ui, si),
            None => app.ui_empty_tab(ui),
        },
        Tab::ChannelList(sid) => match app.session_index(sid) {
            Some(si) => app.ui_channel_list_tab(ui, &mut view.channel_list, si),
            None => app.ui_empty_tab(ui),
        },
        Tab::Motd(sid) => match app.session_index(sid) {
            Some(si) => app.ui_motd_tab(ui, si),
            None => app.ui_empty_tab(ui),
        },
        Tab::Channel(sid, cid) => match app
            .session_index(sid)
            .zip(app.session(sid).and_then(|s| s.channel_position(cid)))
        {
            Some((si, idx)) => app.ui_channel_tab(ui, si, idx),
            None => app.ui_empty_tab(ui),
        },
        Tab::Private(sid, did) => match app
            .session_index(sid)
            .zip(app.session(sid).and_then(|s| s.dm_position(did)))
        {
            Some((si, idx)) => app.ui_private_tab(ui, si, idx),
            None => app.ui_empty_tab(ui),
        },
        Tab::Dcc => app.ui_transfers_view(ui),
        Tab::DccChat(id) => match app.dcc.chat_index(id) {
            Some(idx) => app.ui_dcc_chat_tab(ui, idx),
            None => app.ui_empty_tab(ui),
        },
        Tab::XdccBrowser => app.ui_xdcc_browser_view(ui, &mut view.xdcc),
    });

    // The About window (Help menu). From here down, every dialog is hosted
    // as its own real, non-modal OS window (`crate::windows::dialog_window`)
    // — the main window stays fully interactive while any of them is open,
    // so there is no dim backdrop and nothing to sink clicks. `spawn` is
    // `Some(outer_rect)` only on the frame a dialog freshly opens: passing
    // it every frame would drag the dialog back to center any time the app
    // window moved, since `dialog_window` re-patches its `ViewportBuilder`
    // every frame (see that function's doc comment).
    if app.ui.show_about {
        let spawn = (!latches.was_open.about).then_some(outer_rect).flatten();
        let open = windows::dialog_window(
            ctx,
            "about_window",
            "About 0xchat",
            &ABOUT_SIZE,
            spawn,
            ui_about,
        );
        app.ui.show_about = open;
    }
    latches.was_open.about = app.ui.show_about;

    if app.ui.identity_open {
        let spawn = (!latches.was_open.identity).then_some(outer_rect).flatten();
        let open = windows::dialog_window(
            ctx,
            "identity_window",
            "Identity",
            &IDENTITY_SIZE,
            spawn,
            |ui| app.ui_identity_modal(ui),
        );
        // `open` reflects only the window's own titlebar-close/Escape; the
        // body's Save/Cancel buttons close the dialog by clearing
        // `identity_open` directly during that same call, so
        // `resolve_dialog_open` ANDs both signals — see its doc comment —
        // rather than one silently overwriting the other.
        app.ui.identity_open = IrcApp::resolve_dialog_open(open, app.ui.identity_open);
        if open && !app.ui.identity_open {
            // Closed by Save/Cancel rather than the titlebar: `dialog_window`
            // never saw its own close, so its fitted-size cleanup didn't run.
            windows::forget_fit(ctx, "identity_window");
        }
    }
    latches.was_open.identity = app.ui.identity_open;
    if app.ui.networks_open {
        // The Add/Edit Server form (`ui_server_form`) replaces the Servers
        // picker inside the SAME window: a per-frame title and size, on one
        // stable `dialog_window` id, is what lets one "Networks" viewport
        // grow into "Add Server"/"Edit Server" and back rather than needing
        // two windows.
        let (title, size) = if app.server_edit.is_some() {
            let title = if app.editing_index.is_some() {
                "Edit Server"
            } else {
                "Add Server"
            };
            (title, &SERVER_FORM_SIZE)
        } else {
            ("Networks", &NETWORKS_SIZE)
        };
        // Growing into the server form from where the small picker was
        // centred pushed its Save row off the bottom of the screen, so a
        // view switch centres the window again while it resizes.
        let editing = app.server_edit.is_some();
        let now = std::time::Instant::now();
        if latches.was_open.networks && editing != latches.was_open.server_form {
            latches.networks_recenter_until = Some(now + NETWORKS_RECENTER);
        }
        let recenter = latches
            .networks_recenter_until
            .is_some_and(|until| now < until);
        if recenter {
            ctx.request_repaint();
        } else {
            latches.networks_recenter_until = None;
        }
        // what this frame laid out, not what its body switched to: the
        // switch is noticed (and centred for) on the next frame
        latches.was_open.server_form = editing;
        let spawn = (!latches.was_open.networks || recenter)
            .then_some(outer_rect)
            .flatten();
        let open = windows::dialog_window(ctx, "networks_window", title, size, spawn, |ui| {
            app.ui_networks_modal(ui)
        });
        if !open {
            // Closed via the titlebar X or Escape: reset to the Servers
            // picker view so reopening doesn't land on a stale editor or a
            // stale remove-confirmation prompt.
            app.server_edit = None;
            app.editing_index = None;
            app.ui.confirm_remove_server = false;
            app.ui.confirm_xdcc_presets = false;
        }
        app.ui.networks_open = IrcApp::resolve_dialog_open(open, app.ui.networks_open);
        if open && !app.ui.networks_open {
            // Closed by Cancel or a successful Connect rather than the
            // titlebar: `dialog_window` never saw its own close, so its
            // fitted-size cleanup didn't run — without this, the next open
            // would reuse whatever size was last measured, which can still
            // be the taller Add/Edit Server form's.
            windows::forget_fit(ctx, "networks_window");
        }
    }
    latches.was_open.networks = app.ui.networks_open;
    if app.ui.prefs_open {
        let spawn = (!latches.was_open.prefs).then_some(outer_rect).flatten();
        let open = windows::dialog_window(
            ctx,
            "settings_window",
            "Settings",
            &SETTINGS_SIZE,
            spawn,
            |ui| app.ui_prefs_modal(ui, settings_tab),
        );
        // Same pitfall as identity_open above.
        app.ui.prefs_open = IrcApp::resolve_dialog_open(open, app.ui.prefs_open);
        if open && !app.ui.prefs_open {
            windows::forget_fit(ctx, "settings_window");
        }
    }
    latches.was_open.prefs = app.ui.prefs_open;

    // The NickServ setup assistant, opened from a "needs a registered
    // nick" alert (see `oxchat_core::app::nickserv`).
    if app.ui.nickserv_setup.is_some() {
        let spawn = (!latches.was_open.nickserv).then_some(outer_rect).flatten();
        let mut inside_open = true;
        let open = windows::dialog_window(
            ctx,
            "nickserv_window",
            "Set up NickServ",
            crate::nickserv::nickserv_size(app, &view.nickserv),
            spawn,
            |ui| inside_open = crate::nickserv::ui_nickserv(app, &mut view.nickserv, ui),
        );
        if !open || !inside_open {
            if open {
                windows::forget_fit(ctx, "nickserv_window");
            }
            app.close_nickserv_setup();
        }
    }
    latches.was_open.nickserv = app.ui.nickserv_setup.is_some();
    if app.ui.nickserv_setup.is_none() {
        // a typed password doesn't outlive the window it was typed into
        view.nickserv = Default::default();
    }

    // The rejoin dialog: offers the channels remembered from the last
    // session (one window per server, all pre-checked), but only once that
    // server's connection is actually established. Each server that needs
    // one gets its own OS window, keyed by session index, so several can be
    // open — and moved around independently — at the same time.
    let mut rejoin_action: Option<(usize, RejoinDialogAction)> = None;
    for si in 0..app.sessions.len() {
        if !app.sessions[si].rejoin_dialog_visible() {
            // Not visible: reset the latch so it's freshly positioned again
            // the next time this session's dialog becomes visible (e.g.
            // after a reconnect), rather than only on its very first
            // appearance ever.
            app.sessions[si].rejoin_was_visible = false;
            continue;
        }
        let server_label = format!(
            "{}:{}",
            app.sessions[si].host.trim(),
            app.sessions[si].port.trim()
        );
        let title = format!("Rejoin channels on {server_label}");
        let spawn = (!app.sessions[si].rejoin_was_visible)
            .then_some(outer_rect)
            .flatten();
        app.sessions[si].rejoin_was_visible = true;
        let mut action = None;
        let size = rejoin_size(app.sessions[si].rejoin_choices.len());
        let choices = &mut app.sessions[si].rejoin_choices;
        let open = windows::dialog_window(ctx, ("rejoin_window", si), &title, &size, spawn, |ui| {
            theme::card_filling_width(ui, |ui| {
                ui.label("Select the channels to rejoin:");
                // The list's own cap, in rows rather than pixels: at a large
                // UI font 200px is three channels, at a small one it is
                // nine. The dialog window then fits itself around whatever
                // this comes to — see `windows::dialog_window`.
                let row = ui
                    .spacing()
                    .interact_size
                    .y
                    .max(ui.text_style_height(&egui::TextStyle::Body))
                    + ui.spacing().item_spacing.y;
                egui::ScrollArea::vertical()
                    .id_salt(format!("rejoin_scroll_{si}"))
                    .max_height(8.0 * row)
                    .auto_shrink([false, true])
                    .show(ui, |ui| {
                        for (chan, checked) in choices.iter_mut() {
                            ui.checkbox(checked, chan.as_str());
                        }
                    });
            });
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                let pal = theme::pal(ui);
                if ui.add(theme::primary_button(pal, "Rejoin")).clicked() {
                    action = Some(RejoinDialogAction::Rejoin);
                }
                if ui.button("Skip").clicked() {
                    action = Some(RejoinDialogAction::Skip);
                }
            });
        });
        // The titlebar X / Escape carries the same meaning as Skip: dismiss
        // without joining anything. This matches the dialog's pre-viewport
        // behavior, where closing it via the window's own close button just
        // cleared `show_rejoin_dialog` directly with no rejoin queued.
        if !open && action.is_none() {
            action = Some(RejoinDialogAction::Skip);
        }
        if let Some(act) = action {
            if open {
                // Closed by Rejoin/Skip rather than the titlebar:
                // `dialog_window` never saw its own close, so its
                // fitted-size cleanup didn't run — the channel list's size
                // is content-dependent, so the next rejoin should re-fit
                // fresh rather than reuse this one's size.
                windows::forget_fit(ctx, ("rejoin_window", si));
            }
            rejoin_action = Some((si, act));
        }
    }
    if let Some((si, act)) = rejoin_action {
        let (sessions, mut g) = app.global_mut();
        if let Some(s) = sessions.get_mut(si) {
            s.show_rejoin_dialog = false;
            if matches!(act, RejoinDialogAction::Rejoin) {
                let chosen = s.chosen_rejoin_channels();
                s.queue_rejoin(chosen, &mut g);
            }
        }
    }

    // The "Download again?" prompt: `IrcApp::request_xdcc_pack` held back a
    // pack request whose filename already appears in the download history
    // (Settings > Files "Keep a record of downloaded files") rather than
    // sending it straight away. `IrcApp::confirm_redownload` resumes or
    // drops it once the user answers.
    if let Some(pack) = &app.ui.pending_redownload {
        let filename = pack.filename.clone();
        let spawn = (!latches.was_open.redownload)
            .then_some(outer_rect)
            .flatten();
        let mut answer = None;
        let open = windows::dialog_window(
            ctx,
            "redownload_window",
            "Download again?",
            &REDOWNLOAD_SIZE,
            spawn,
            |ui| answer = ui_redownload_prompt(ui, &filename),
        );
        // The titlebar X / Escape carries the same meaning as No: don't
        // download it again.
        let answer = answer.or((!open).then_some(false));
        if let Some(redownload) = answer {
            if open {
                // Closed by Yes/No rather than the titlebar: `dialog_window`
                // never saw its own close, so its fitted-size cleanup didn't
                // run.
                windows::forget_fit(ctx, "redownload_window");
            }
            app.confirm_redownload(redownload);
        }
    }
    latches.was_open.redownload = app.ui.pending_redownload.is_some();

    // The "Join channel?" prompt: `IrcApp::request_xdcc_pack` held back a
    // pack whose channel isn't joined (its server perhaps not connected —
    // a pack from the saved catalogue). `IrcApp::confirm_xdcc_join` joins,
    // connecting first if needed, or drops it.
    if let Some(pack) = &app.ui.pending_xdcc_join {
        let (channel, network) = (pack.channel.to_string(), pack.network.to_string());
        let connected = app.xdcc_server_connected(pack);
        let spawn = (!latches.was_open.xdcc_join)
            .then_some(outer_rect)
            .flatten();
        let mut answer = None;
        let open = windows::dialog_window(
            ctx,
            "xdcc_join_window",
            "Join channel?",
            &XDCC_JOIN_SIZE,
            spawn,
            |ui| answer = ui_xdcc_join_prompt(ui, &channel, &network, connected),
        );
        // The titlebar X / Escape carries the same meaning as Cancel.
        let answer = answer.or((!open).then_some(false));
        if let Some(join) = answer {
            if open {
                windows::forget_fit(ctx, "xdcc_join_window");
            }
            app.confirm_xdcc_join(join);
        }
    }
    latches.was_open.xdcc_join = app.ui.pending_xdcc_join.is_some();

    // The command palette, last: it draws on top of everything else, and
    // its Escape/arrow/Enter handling should see the frame's input only
    // after the views below have had their turn at it. (Its search field no
    // longer depends on this ordering to hold focus — the input bar stands
    // down while the palette is open; see the `!command_palette_open` guard
    // in `InputBar::ui_input_bar`.)
    crate::command_palette::ui_command_palette(app, &mut view.palette, settings_tab, ctx);
}

/// Flush a debounced window-geometry save on shutdown, so quitting right
/// after a move/resize doesn't lose it to the in-flight debounce timer.
fn on_exit_impl(app: &mut IrcApp) {
    app.ui.window_save_due = None;
    app.flush_channel_history();
    app.flush_download_history();
    app.flush_xdcc_packs();
    // Unconditionally, not just when a window-geometry save was pending:
    // this is also the snapshot of which servers are still connected, so
    // the next launch's first-run checklist can offer to reconnect them
    // ("Restore Connections") — it must be taken before the disconnect loop
    // below tears the sessions down.
    app.save_settings_quiet();
    if !app.flush_persistence(std::time::Duration::from_secs(5)) {
        oxchat_core::paths::log_crash(
            "shutdown: persistence did not finish successfully within five seconds",
        );
    }
    // Every other exit path (Disconnect button, /quit, closing a Server
    // tab) sends QUIT and tears down DCC before it drops the connection —
    // closing the whole window skipped that and just let the server see a
    // dropped socket. Match the polite paths here too.
    for s in &mut app.sessions {
        s.disconnect();
    }
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    for session in &mut app.sessions {
        if let Some(connection) = &mut session.conn {
            if !connection.shutdown(deadline.saturating_duration_since(std::time::Instant::now())) {
                oxchat_core::paths::log_crash(
                    "shutdown: IRC worker did not finish before deadline",
                );
            }
        }
    }
    while let Some(id) = app.dcc.chats.first().map(|c| c.id) {
        app.dcc.remove_chat(id);
    }
    let running: Vec<_> = app
        .dcc
        .transfers
        .iter()
        .filter(|t| {
            matches!(
                t.status,
                DccTransferStatus::Waiting
                    | DccTransferStatus::Connecting
                    | DccTransferStatus::Active
            )
        })
        .map(|t| t.id)
        .collect();
    for id in running {
        app.dcc.cancel_transfer(id);
    }
    if !app.dcc.shutdown(std::time::Duration::from_secs(5)) {
        oxchat_core::paths::log_crash("shutdown: DCC workers did not finish within five seconds");
    }
}

#[cfg(test)]
mod tests {
    use crate::test_support::*;

    #[test]
    fn a_restored_window_moves_only_when_its_monitor_changed() {
        use crate::app::restored_window_is_misplaced;
        use oxchat_core::config::WindowState;
        let saved = |monitor| WindowState {
            x: 2500.0,
            y: 100.0,
            width: 1100.0,
            height: 695.0,
            maximized: false,
            monitor,
        };
        let big = Some([2560.0, 1440.0]);
        let laptop = Some([1512.0, 982.0]);
        // no saved geometry: eframe centered it
        assert!(!restored_window_is_misplaced(None, None));
        // same monitor as last time
        assert!(!restored_window_is_misplaced(Some(saved(big)), big));
        // the external monitor is gone; the laptop panel is nearest
        assert!(restored_window_is_misplaced(Some(saved(big)), laptop));
        // on no monitor at all
        assert!(restored_window_is_misplaced(Some(saved(big)), None));
        assert!(restored_window_is_misplaced(Some(saved(None)), None));
        // saved before the monitor was recorded: nothing to compare
        assert!(!restored_window_is_misplaced(Some(saved(None)), laptop));
    }

    #[test]
    fn a_window_on_no_monitor_is_centred_once_its_monitor_is_known() {
        use crate::app::{placement_step, Placement};
        use eframe::egui::{pos2, vec2};
        use oxchat_core::config::WindowState;
        let saved = Some(WindowState {
            x: 3000.0,
            y: 200.0,
            width: 1100.0,
            height: 695.0,
            maximized: false,
            monitor: Some([1512.0, 982.0]),
        });
        let window = vec2(1100.0, 727.0);
        let laptop = Some(vec2(1512.0, 982.0));
        // off-screen: to the origin first, since there is nothing to centre on
        let (state, pos) = placement_step(Placement::Unchecked, saved, None, window);
        assert_eq!((state, pos), (Placement::Recenter, Some(pos2(0.0, 0.0))));
        // the move hasn't landed yet: wait without sending anything
        assert_eq!(
            placement_step(state, saved, None, window),
            (Placement::Recenter, None)
        );
        // on a monitor now: centre on it
        let (state, pos) = placement_step(state, saved, laptop, window);
        assert_eq!((state, pos), (Placement::Done, Some(pos2(206.0, 127.5))));
        assert_eq!(
            placement_step(state, saved, laptop, window),
            (Placement::Done, None)
        );
        // on the monitor it was saved on: left alone
        let (state, pos) = placement_step(Placement::Unchecked, saved, laptop, window);
        assert_eq!((state, pos), (Placement::Done, None));
    }

    #[test]
    fn window_geometry_saves_the_inner_size_at_the_outer_position() {
        use eframe::egui::{pos2, Rect};
        // a 1100x695 window with a 32 pt title bar
        let outer = Rect::from_min_max(pos2(206.0, 144.0), pos2(1306.0, 871.0));
        let inner = Rect::from_min_max(pos2(206.0, 176.0), pos2(1306.0, 871.0));
        let w = crate::app::normal_window_state(outer, Some(inner), None);
        assert_eq!([w.x, w.y, w.width, w.height], [206.0, 144.0, 1100.0, 695.0]);
        // no inner rect reported: fall back to the outer one
        let w = crate::app::normal_window_state(outer, None, None);
        assert_eq!([w.width, w.height], [1100.0, 727.0]);
    }

    #[test]
    fn a_closing_window_is_hidden_before_shutdown_runs() {
        use eframe::egui::{RawInput, ViewportCommand, ViewportEvent, ViewportId};
        let ctx = eframe::egui::Context::default();
        use std::time::{Duration, Instant};
        // one `App::logic` tick (where `hide_when_closing` runs), with or
        // without a close request: the commands it sends
        let frame = |close: bool, hidden_for_close: &mut Option<Instant>, settle, now| {
            let mut input = RawInput::default();
            if close {
                input
                    .viewports
                    .entry(ViewportId::ROOT)
                    .or_default()
                    .events
                    .push(ViewportEvent::Close);
            }
            let output = ctx.run_logic(&input, |ctx| {
                crate::app::hide_when_closing(ctx, hidden_for_close, settle, now)
            });
            output
                .viewport_commands
                .get(&ViewportId::ROOT)
                .cloned()
                .unwrap_or_default()
        };

        let t0 = Instant::now();

        // no settle time: hidden in the closing frame itself
        let mut hidden = None;
        assert!(frame(false, &mut hidden, Duration::ZERO, t0).is_empty());
        let closing = frame(true, &mut hidden, Duration::ZERO, t0);
        assert!(closing.contains(&ViewportCommand::Visible(false)));
        assert!(!closing.contains(&ViewportCommand::CancelClose));

        // with settle time (macOS): hide and cancel, keep running until it
        // has passed, then close and let that close through
        let settle = Duration::from_millis(500);
        let mut hidden = None;
        let first = frame(true, &mut hidden, settle, t0);
        assert!(first.contains(&ViewportCommand::Visible(false)));
        assert!(first.contains(&ViewportCommand::CancelClose));
        let waiting = frame(false, &mut hidden, settle, t0 + Duration::from_millis(100));
        assert!(!waiting.contains(&ViewportCommand::Close));
        let done = frame(false, &mut hidden, settle, t0 + settle);
        assert!(done.contains(&ViewportCommand::Close));
        let last = frame(true, &mut hidden, settle, t0 + settle);
        assert!(!last.contains(&ViewportCommand::CancelClose));
    }

    /// `ABOUT_SIZE` is `ui_about`'s natural size: the blurb fits on one
    /// line (no growth from the default), and the window is no taller than
    /// the text needs (a zero-height floor settles on the same height).
    #[test]
    fn about_window_fits_its_text() {
        let size = crate::app::ABOUT_SIZE;
        let (fitted, _) = settle_dialog(&size, 13.0, crate::app::ui_about);
        assert_eq!(
            fitted,
            size.default.into(),
            "the About text outgrew ABOUT_SIZE"
        );

        let unfloored = crate::windows::DialogSize {
            default: [size.default[0], 0.0],
            ..size
        };
        let (natural, _) = settle_dialog(&unfloored, 13.0, crate::app::ui_about);
        assert_eq!(
            natural.y, size.default[1],
            "ABOUT_SIZE is taller than the About text needs"
        );
    }

    /// A typical XDCC filename fits inside `REDOWNLOAD_SIZE`'s default with no
    /// growth; a filename too long for it grows the window rather than clipping.
    #[test]
    fn redownload_window_fits_a_typical_and_a_long_filename() {
        let size = crate::windows::DialogSize {
            default: [360.0, 124.0],
            min: [300.0, 110.0],
            resizable: true,
        };
        let (typical, _) = settle_dialog(&size, 13.0, |ui| {
            crate::app::ui_redownload_prompt(
                ui,
                "Some.Documentary.2024.1080p.WEB-DL.x264-RELEASE.mkv",
            );
        });
        assert_eq!(
            typical,
            eframe::egui::vec2(360.0, 124.0),
            "a typical filename should already fit the tuned default, got {typical:?}"
        );

        let long_name = "A.Very.Long.Release.Name.That.Keeps.Going.Past.What.Any.Sane.Filename.\
                      Should.Be.2024.2160p.UHD.BluRay.REMUX.HEVC.DTS-HD.MA.7.1-SOMEGROUP.mkv";
        let (long, _) = settle_dialog(&size, 13.0, |ui| {
            crate::app::ui_redownload_prompt(ui, long_name);
        });
        assert!(
            long.y > typical.y,
            "a filename too long for one line should grow the window instead of \
         clipping it, got {long:?} vs the typical case's {typical:?}"
        );
    }

    /// `XDCC_JOIN_SIZE`'s default fits the prompt for a typical network and
    /// channel in both forms — joining, and connecting first — without
    /// growing.
    #[test]
    fn xdcc_join_window_fits_its_message() {
        for connected in [true, false] {
            let (natural, _) = settle_dialog(&crate::app::XDCC_JOIN_SIZE, 13.0, |ui| {
                crate::app::ui_xdcc_join_prompt(ui, "#beast-xdcc", "Abjects", connected);
            });
            assert_eq!(
                natural,
                eframe::egui::vec2(
                    crate::app::XDCC_JOIN_SIZE.default[0],
                    crate::app::XDCC_JOIN_SIZE.default[1]
                ),
                "connected: {connected}"
            );
        }
    }

    /// The redownload prompt through `dialog_window` itself (not just the
    /// `show_and_fit` sizing helper) must lay out without panicking and stay
    /// open until Yes/No/Escape closes it.
    #[test]
    fn redownload_dialog_window_renders_and_stays_open() {
        use eframe::egui;
        let ctx = test_ctx();
        let mut open = true;
        let mut answer = None;
        let _ = ctx.test_frame(egui::RawInput::default(), |ui| {
            open = crate::windows::dialog_window(
                ui,
                "redownload_window",
                "Download again?",
                &crate::windows::DialogSize {
                    default: [360.0, 124.0],
                    min: [300.0, 110.0],
                    resizable: true,
                },
                None,
                |ui| answer = crate::app::ui_redownload_prompt(ui, "Some.Movie.mkv"),
            );
        });
        assert!(
            open,
            "the redownload dialog must stay open when nothing clicked Yes/No"
        );
        assert_eq!(answer, None, "no button was clicked in this pass");
    }
}
