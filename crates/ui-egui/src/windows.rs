//! Hosts the Identity/Networks/Settings/About/Rejoin dialogs as their own
//! native OS windows via egui viewports, rather than as `egui::Window`s
//! floating inside the single app viewport with a hand-painted dim backdrop.
//!
//! [`Context::show_viewport_immediate`] is used rather than
//! `show_viewport_deferred`: the deferred variant requires a
//! `Fn + Send + Sync + 'static` callback, which would force `IrcApp` behind
//! an `Arc<Mutex<_>>`. The immediate variant's callback has no such bound, so
//! it can borrow `&mut IrcApp` directly. On desktop this becomes a real
//! native window; wherever multi-viewport support is unavailable — every
//! headless test, and any future non-desktop target — egui draws it as an
//! `egui::Window` in the parent viewport instead and hands the callback
//! [`egui::ViewportClass::EmbeddedWindow`].
//!
//! These windows are deliberately non-modal: the main window stays fully
//! interactive while any number of them are open. There is no dim overlay
//! and no click-sink — an OS window makes those unnecessary (and, for a
//! window the user can freely move to another monitor, undesirable).

use std::sync::{Arc, OnceLock};

use eframe::egui;

/// Default/minimum size and resizability for one dialog window.
pub struct DialogSize {
    pub default: [f32; 2],
    pub min: [f32; 2],
    pub resizable: bool,
}

/// The 0xchat app icon, decoded once and shared by the root window (see
/// `main.rs`), every dialog window and the first-run checklist's texture
/// (`helpers::app_icon_texture`). `Arc`-wrapped because
/// [`egui::ViewportBuilder::with_icon`] takes `impl Into<Arc<IconData>>` and
/// every dialog window needs its own clone of it each frame.
pub fn app_icon() -> Arc<egui::IconData> {
    static ICON: OnceLock<Arc<egui::IconData>> = OnceLock::new();
    ICON.get_or_init(|| {
        Arc::new(
            eframe::icon_data::from_png_bytes(include_bytes!("../../../assets/icon.png"))
                .expect("assets/icon.png is a valid, bundled PNG"),
        )
    })
    .clone()
}

/// What a dialog's content last measured, and what that measurement was
/// taken against. Parked in egui memory under [`fit_id`], read back by
/// [`dialog_window`] on the next frame.
#[derive(Clone, Copy, PartialEq)]
struct Fit {
    /// Inner size, in points, that showed the content without clipping.
    size: egui::Vec2,
    /// The [`DialogSize::default`] and the body text's row height this was
    /// measured against. Either changing — a bigger UI font picked in
    /// Settings, or the Networks window turning into the taller Add Server
    /// form — makes the old measurement meaningless, so the next frame
    /// re-fits from scratch instead of only ever growing. Row height rather
    /// than the configured font *size* because it moves with the font
    /// family too: two 13px fonts can have very different line heights.
    basis: [f32; 3],
}

/// Where [`fit_to_content`] parks the inner size a dialog's content asked
/// for, per dialog window.
fn fit_id(viewport: egui::ViewportId) -> egui::Id {
    egui::Id::unique(("0xchat_dialog_fit", viewport))
}

/// Where a dialog body reports content its own scroll area had to clip —
/// see [`report_unfit`].
fn unfit_id(viewport: egui::ViewportId) -> egui::Id {
    egui::Id::unique(("0xchat_dialog_unfit", viewport))
}

/// Report, from inside a dialog body, how much content the body's own
/// scroll area could not show at the size it was given.
///
/// `ui.min_rect()` — what [`dialog_window`] measures — cannot see this by
/// itself: a `ScrollArea` with `auto_shrink([false, true])` stops growing
/// once it has eaten all the available height, so a body that overflows
/// measures exactly as tall as the window clipping it, and the window would
/// have no reason to grow. The scroll area does know the difference
/// (`ScrollAreaOutput::content_size` against its `inner_rect`), so it hands
/// that over here and the window grows by that much instead.
///
/// Reports accumulate as a component-wise max, so several scroll areas in
/// one body behave like the hungriest one rather than summing into a window
/// taller than anything actually needs.
pub fn report_unfit(ctx: &egui::Context, extra: egui::Vec2) {
    let id = unfit_id(ctx.viewport_id());
    ctx.data_mut(|d| {
        let prev = d.get_temp::<egui::Vec2>(id).unwrap_or_default();
        d.insert_temp(id, prev.max(extra));
    });
}

/// Where a dialog body reports its content's own height — see
/// [`report_content_height`].
fn content_height_id(viewport: egui::ViewportId) -> egui::Id {
    egui::Id::unique(("0xchat_dialog_content_height", viewport))
}

/// Report, from inside a dialog body, how tall its content is (measured by
/// the body itself, e.g. from where its cursor started to where it ended).
///
/// What [`dialog_window`] measures can't tell a shorter content apart: the
/// central panel's `min_rect` is never smaller than the panel, so a body
/// always measures at least as tall as the window it's in. A re-fit — a
/// different [`DialogSize`] for the next step of a dialog — therefore
/// drops to the new size's floor and grows back on the next frame; with a
/// reported height it goes to that height straight away instead (see
/// [`fit_to_content`]). Holds for the pass it's called in.
pub fn report_content_height(ctx: &egui::Context, height: f32) {
    // the id first: `viewport_id` locks the context `data_mut` holds
    let id = content_height_id(ctx.viewport_id());
    ctx.data_mut(|d| d.insert_temp(id, height));
}

/// Height of one row of body text in the current style — the metric the
/// [`Fit::basis`] guard watches, since every dialog here is a stack of
/// text rows and grows in proportion to it.
fn body_row_height(ctx: &egui::Context) -> f32 {
    let font = egui::TextStyle::Body.resolve(&ctx.global_style());
    ctx.fonts_mut(|f| f.row_height(&font))
}

/// Grow — or, when the font or the dialog's own default size changed,
/// re-fit — this dialog's OS window so `content` fits without clipping.
///
/// The fitted size is parked in egui memory rather than sent straight off
/// as a `ViewportCommand`: [`dialog_window`] feeds it to the
/// `ViewportBuilder` on the next frame, and eframe turns a *changed*
/// builder field into exactly one resize command (`ViewportBuilder::patch`,
/// egui-0.29.1 src/viewport.rs:663-668). A command pushed from here every
/// frame would instead fight the user's own drag-resizing, and re-fitting to
/// the measured content every frame invites the classic oscillation where a
/// wider window unwraps a paragraph, which shortens the content, which
/// shrinks the window, which wraps it again.
///
/// Growth is therefore one-way between re-fits, and never shrinks the
/// window below whatever size the user dragged it to themselves. A re-fit
/// (new font, or a different dialog in the same window) is the one moment
/// the measurement starts over in both directions — picking a *smaller*
/// font should hand the space back.
fn fit_to_content(
    ctx: &egui::Context,
    size: &DialogSize,
    content: egui::Vec2,
    content_height: Option<f32>,
) {
    let viewport = ctx.viewport_id();
    let basis = [size.default[0], size.default[1], body_row_height(ctx)];
    let parked = ctx.data(|d| d.get_temp::<Fit>(fit_id(viewport)));
    let refit = parked.is_none_or(|f| f.basis != basis);

    let floor: egui::Vec2 = size.default.into();
    // Never past the monitor: a dialog sized to its text but not to the
    // screen is worse than one that scrolls.
    let cap = ctx
        .input(|i| i.viewport().monitor_size)
        .map_or(egui::Vec2::splat(f32::INFINITY), |m| m * 0.9);

    let target = if refit {
        if parked.is_some() {
            // A live basis change — the Add/Edit Server form reverting to
            // the Servers picker, or a UI font-size change — while this
            // dialog stays open. `content` was just measured inside a
            // viewport still sized for the OLD basis: every dialog body is
            // wrapped in a `ScrollArea` with `auto_shrink([false, true])`
            // (see `fitting_scroll`), which fills whatever width it's
            // given rather than shrinking to what its content actually
            // needs, so `content.x` here can only ever report back that
            // stale, possibly-larger width — never a genuine shrink.
            // Dropping straight to `floor` and letting the ordinary
            // overflow-growth path below re-expand it next frame, if the
            // new content genuinely needs more, mirrors exactly how a
            // freshly opened dialog starts at `floor` and grows from
            // there.
            //
            // A body that reported its content's height (see
            // `report_content_height`, panel margins included by now) goes
            // to that height instead — if it was laid out at least
            // `floor`'s width: wrapping at `floor` can then only make it
            // taller, which the growth path handles, whereas laid out
            // narrower it wrapped more than it will and would leave the
            // window too tall for good.
            let laid_out_width = ctx
                .input(|i| i.viewport().inner_rect)
                .map_or(0.0, |r| r.width());
            match content_height {
                Some(h) if laid_out_width + 1.0 >= floor.x => {
                    egui::vec2(floor.x, h.max(floor.y)).min(cap)
                }
                _ => floor.min(cap),
            }
        } else {
            content.max(floor).min(cap)
        }
    } else {
        let current = ctx
            .input(|i| i.viewport().inner_rect)
            .map_or(floor, |r| r.size());
        // Nothing is actually being clipped this frame if `content` doesn't
        // exceed what was really on screen to lay it out in — it's just
        // mirroring `current` back, the way a width-filling `ScrollArea`
        // (`fitting_scroll`'s `auto_shrink([false, true])`) always does.
        // This is the common case for a frame or more right after this fit
        // parked a SMALLER target than what's still on screen: the OS
        // hasn't caught up to that resize command yet, so `current` (and
        // therefore `content`) is still the old, larger size. Comparing
        // `content` against the smaller `parked` target below would read
        // that lag as overflow and re-inflate the window right back before
        // the shrink ever visibly lands — see
        // `networks_window_shrinks_back_after_leaving_the_edit_form`.
        if content.x <= current.x + 1.0 && content.y <= current.y + 1.0 {
            return;
        }
        let parked = parked.map_or(floor, |f| f.size);
        // Within a basis, only an actual overflow moves the window past
        // what it was last asked to be. Without this early out, the user's
        // own resizes would be parked back as a new "required" size every
        // frame of the drag, and eframe would echo each one to the OS as a
        // resize command.
        if content.x <= parked.x + 1.0 && content.y <= parked.y + 1.0 {
            return;
        }
        content.max(parked).max(current).min(cap)
    };

    let next = Fit {
        size: target,
        basis,
    };
    if parked != Some(next) {
        ctx.data_mut(|d| d.insert_temp(fit_id(viewport), next));
        // The builder that acts on this runs on the next frame.
        ctx.request_repaint();
    }
}

/// Draw one dialog's body in its window's central panel, then fit the
/// window around what the body actually laid out.
///
/// `min_rect` is the union of everything the body allocated, and egui does
/// not clip it to the window — so a form whose rows run past the bottom edge
/// still *measures* past it. What `min_rect` cannot see is content a scroll
/// area inside the body swallowed, which is what [`report_unfit`] is for.
/// The panel's own margins sit outside `min_rect` and are added back here.
///
/// Split out of [`dialog_window`] so it can be driven directly by tests: the
/// surrounding viewport machinery only produces a real OS window on a
/// desktop backend, and headless tests get the `EmbeddedWindow` fallback instead.
pub(crate) fn show_and_fit(
    ui: &mut egui::Ui,
    size: &DialogSize,
    body: &mut impl FnMut(&mut egui::Ui),
) {
    let ctx = &ui.ctx().clone();
    let unfit = unfit_id(ctx.viewport_id());
    let reported = content_height_id(ctx.viewport_id());
    ctx.data_mut(|d| {
        d.remove::<egui::Vec2>(unfit);
        d.remove::<f32>(reported);
    });

    let mut content = egui::Vec2::ZERO;
    egui::CentralPanel::default().show(ui, |ui| {
        body(ui);
        content = ui.min_rect().size();
    });

    // A pass egui will discard isn't a layout to fit to: a new Grid's first
    // pass lays its cells out as narrow as possible, so wrapped text in it
    // measures far taller than it will be, and growth is one-way. egui runs
    // the pass again before the frame ends.
    if ctx.will_discard() {
        return;
    }
    let margin = egui::Frame::central_panel(&ctx.global_style()).inner_margin;
    content += margin.sum();
    content += ctx
        .data(|d| d.get_temp::<egui::Vec2>(unfit))
        .unwrap_or_default();
    let content_height = ctx
        .data(|d| d.get_temp::<f32>(reported))
        .map(|h| h + margin.sum().y);
    fit_to_content(ctx, size, content, content_height);
}

/// The inner size a dialog's window should have this frame: whatever its
/// content last measured, or its configured default until it has measured
/// anything.
pub(crate) fn fitted_size(
    ctx: &egui::Context,
    viewport: egui::ViewportId,
    size: &DialogSize,
) -> egui::Vec2 {
    ctx.data(|d| d.get_temp::<Fit>(fit_id(viewport)))
        .map_or(size.default.into(), |f| f.size)
}

/// Forget a dialog window's fitted size, so it next opens measuring its
/// content fresh rather than reusing whatever this window last grew to.
///
/// [`dialog_window`] does this itself when its *own* OS window closes (the
/// titlebar button or Escape) — but a dialog a body closes itself (a
/// Save/Cancel button, or e.g. `connect_selected_server` closing Networks on
/// a successful Connect) never produces that OS-level close: the caller
/// just stops calling `dialog_window` on the next frame, so its internal
/// cleanup never runs. Callers that close a dialog this way should call
/// this to get the same reset — see `crate::app`'s `resolve_dialog_open`
/// call sites. Takes the same `id` passed to [`dialog_window`]; pass
/// `(literal, index)` for a dialog with more than one instance open.
pub fn forget_fit(ctx: &egui::Context, id: impl egui::AsIdSalt) {
    let viewport_id = egui::ViewportId::from_hash_of(id);
    ctx.data_mut(|d| {
        d.remove::<Fit>(fit_id(viewport_id));
        d.remove::<egui::Vec2>(unfit_id(viewport_id));
        d.remove::<f32>(content_height_id(viewport_id));
    });
}

/// Host one dialog in its own OS window.
///
/// `id` must be stable across frames for a given dialog — it derives the
/// window's [`egui::ViewportId`] — but otherwise carries no meaning: pass a
/// short literal, or `(literal, index)` for a dialog that can have more than
/// one instance open at once (the per-session Rejoin prompt).
///
/// `center_over`, when `Some`, positions the window's center over that rect.
/// Pass the app window's outer rect on the frame a dialog opens, and `None`
/// on every later frame: eframe patches the underlying `ViewportBuilder`
/// every frame, and a position only turns into a move command when it
/// actually changes, so passing `Some` continuously would drag the dialog
/// back to center any time the app window moved. Passing `None` after the
/// opening frame leaves the user free to drag the dialog wherever they like.
///
/// Returns whether the window should stay open, as requested by its own
/// titlebar close button or by Escape. A body that closes itself
/// (Save/Cancel) does so by clearing its own `*_open` flag in the caller —
/// combine the two with [`oxchat_core::app::IrcApp::resolve_dialog_open`],
/// the same as the old in-window dialogs did.
///
/// A panic inside `body` is caught and re-raised only after this function's
/// own bookkeeping with egui is done — see the comment where that happens —
/// so it still reaches `EguiApp`'s top-level `catch_unwind` and shows the
/// crash screen, just without corrupting egui's internal viewport stack on
/// the way there.
pub fn dialog_window(
    ctx: &egui::Context,
    id: impl egui::AsIdSalt,
    title: &str,
    size: &DialogSize,
    center_over: Option<egui::Rect>,
    mut body: impl FnMut(&mut egui::Ui),
) -> bool {
    let viewport_id = egui::ViewportId::from_hash_of(id);
    // `size.default` is only the starting point: whatever the body measured
    // last frame wins, so a bigger UI font (or a longer list) widens and
    // heightens the window instead of overflowing it. See `fit_to_content`.
    let fitted = fitted_size(ctx, viewport_id, size);
    let mut builder = egui::ViewportBuilder::default()
        .with_title(title)
        .with_inner_size(fitted)
        .with_min_inner_size(size.min)
        .with_resizable(size.resizable)
        // Filling the screen has no use for a dialog, so don't offer it.
        .with_maximize_button(false)
        .with_app_id(crate::desktop::APP_ID)
        .with_icon(app_icon());
    if let Some(parent) = center_over {
        builder = builder.with_position(parent.center() - fitted / 2.0);
    }

    let mut keep_open = true;
    let mut panic_payload: Option<Box<dyn std::any::Any + Send>> = None;
    ctx.show_viewport_immediate(viewport_id, builder, |ui, class| {
        // A panic must not unwind past this closure. It runs inside a
        // *nested* egui pass for this child viewport (eframe's
        // `render_immediate_viewport` runs it on the same shared `Context`
        // as the root pass), which pairs `begin_pass`/`end_pass` with no
        // panic guard between them. Skipping `end_pass` via an unwind
        // leaves this child's id stuck on `viewport_stack`, which gates
        // whether queued `ViewportCommand`s (Close, Title, …) reach the
        // backend — so the root window would silently lose the ability to
        // send its own Close command, and File → Exit / Cmd+Q would stop
        // working for the rest of the session after a single crash in any
        // dialog body. Catching here lets this pass finish normally;
        // resuming the unwind after `show_viewport_immediate` returns sends
        // the panic on to `EguiApp::ui`'s own `catch_unwind`, which shows
        // the crash screen as it would for a panic anywhere else.
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            if class == egui::ViewportClass::EmbeddedWindow {
                // No multi-viewport support (headless tests, or a future
                // non-desktop target): egui has already put the dialog in
                // an `egui::Window` inside the parent viewport, so there is
                // no OS window to fit.
                body(ui);
            } else {
                show_and_fit(ui, size, &mut body);
                // its own frame, light or dark like the app (Wayland)
                crate::platform::sync_window_theme(ui.ctx());
            }

            // Both reads are scoped to this dialog's own viewport — inside
            // this closure, `ui.input` reads the child's input, not the
            // root's. `Popup::is_any_open` is global egui memory, but the only
            // popups a dialog can have open are its own (e.g. the Networks
            // server-picker ComboBox), so Escape closes that first and only
            // closes the window itself once none is open — the same order
            // the old dimmed-backdrop code used.
            let close_requested = ui.input(|i| i.viewport().close_requested())
                || (ui.input(|i| i.key_pressed(egui::Key::Escape))
                    && !egui::Popup::is_any_open(ui));
            !close_requested
        }));
        match result {
            Ok(open) => keep_open = open,
            Err(payload) => panic_payload = Some(payload),
        }
    });
    if let Some(payload) = panic_payload {
        std::panic::resume_unwind(payload);
    }
    if !keep_open {
        // The server list may have grown or shrunk since this window last
        // fit itself — see `forget_fit`, which callers use for the other
        // way a dialog closes (its body clearing its own `*_open` flag).
        ctx.data_mut(|d| {
            d.remove::<Fit>(fit_id(viewport_id));
            d.remove::<egui::Vec2>(unfit_id(viewport_id));
        });
    }
    keep_open
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::helpers::TestFrame as _;
    use crate::test_support::test_ctx;

    /// `dialog_window`'s `EmbeddedWindow` fallback (a bare `egui::Context`, as
    /// every headless test gets — see `egui::Context::embed_viewports`) must
    /// lay out the body without panicking, and must report the window
    /// staying open when nothing inside closes it.
    #[test]
    fn embedded_fallback_renders_body_and_stays_open() {
        let ctx = test_ctx();
        let mut body_ran = false;
        let mut open = true;
        let _ = ctx.test_frame(egui::RawInput::default(), |ui| {
            open = dialog_window(
                ui,
                "test_dialog",
                "Test Dialog",
                &DialogSize {
                    default: [300.0, 200.0],
                    min: [300.0, 200.0],
                    resizable: false,
                },
                None,
                |ui| {
                    ui.label("hello");
                    body_ran = true;
                },
            );
        });
        assert!(
            body_ran,
            "the dialog body must run under the EmbeddedWindow fallback"
        );
        assert!(
            open,
            "the dialog must stay open when nothing requested a close"
        );
    }
}
