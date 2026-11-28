//! The engine's [`Waker`] for this frontend. Every connection thread wakes
//! the GUI once per read, so six busy networks meant a full repaint (two
//! frames, as egui settles every immediate request) for nearly every line,
//! even with the window in the background. While the main window has
//! focus a wake still repaints at once; without it, wakes are coalesced
//! into at most one repaint per [`BACKGROUND_WAKE`].
//!
//! The delayed repaint is a plain `request_repaint` from a helper thread
//! rather than egui's own `request_repaint_after`: that one paints a single
//! frame, and a transcript stuck to its bottom only scrolls a new line into
//! view on the frame after the one that added it.

use std::sync::mpsc;
use std::time::Duration;

use eframe::egui;
use oxchat_core::wake::Waker;

/// The longest a wake waits while the main window is unfocused or
/// minimized: a new line or a transfer's progress shows up this much later
/// at most, at a fraction of the repaints.
pub const BACKGROUND_WAKE: Duration = Duration::from_millis(250);

/// A [`Waker`] that repaints `ctx` at once while its root window has focus,
/// and at most once per [`BACKGROUND_WAKE`] while it doesn't.
pub fn waker(ctx: egui::Context) -> Waker {
    waker_with(ctx, BACKGROUND_WAKE)
}

fn waker_with(ctx: egui::Context, window: Duration) -> Waker {
    let (tx, rx) = mpsc::channel();
    let delayed = ctx.clone();
    // ends once every clone of the Waker (and so the sender) is gone
    let coalescer = std::thread::Builder::new()
        .name("background-wake".into())
        .spawn(move || coalesce(&rx, window, || delayed.request_repaint()));
    // without the thread, every wake repaints at once, as before
    let tx = coalescer.is_ok().then_some(tx);
    Waker::new(move || {
        let deferred = !root_focused(&ctx) && tx.as_ref().is_some_and(|tx| tx.send(()).is_ok());
        if !deferred {
            ctx.request_repaint();
        }
    })
}

/// Whether the main window has keyboard focus. Unknown counts as focused,
/// so a platform that doesn't report focus keeps repainting at once.
/// A focused dialog window still leaves the main window throttled; the
/// dialogs show settings, not live traffic.
fn root_focused(ctx: &egui::Context) -> bool {
    ctx.input_for(egui::ViewportId::ROOT, |i| {
        i.viewport().focused.unwrap_or(true)
    })
}

/// Calls `wake` once for each burst of signals on `rx`, `window` after the
/// burst's first signal, until the sending side is gone.
fn coalesce(rx: &mpsc::Receiver<()>, window: Duration, wake: impl Fn()) {
    while rx.recv().is_ok() {
        std::thread::sleep(window);
        while rx.try_recv().is_ok() {}
        wake();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::Instant;

    const WINDOW: Duration = Duration::from_millis(20);

    /// A settled context whose last frame saw the root window with this
    /// focus: egui's first frames ask for more, so run until one doesn't.
    fn ctx_with_focus(focused: Option<bool>) -> egui::Context {
        let ctx = test_ctx();
        for _ in 0..10 {
            let mut input = screen_input(800.0, 600.0);
            input
                .viewports
                .entry(egui::ViewportId::ROOT)
                .or_default()
                .focused = focused;
            let _ = ctx.test_frame(input, |_| {});
            if !ctx.has_requested_repaint() {
                return ctx;
            }
        }
        panic!("an empty frame kept asking for a repaint");
    }

    #[test]
    fn a_burst_becomes_one_wake_after_the_window() {
        let (tx, rx) = mpsc::channel();
        for _ in 0..5 {
            tx.send(()).unwrap();
        }
        drop(tx);
        let wakes = AtomicUsize::new(0);
        let start = Instant::now();
        coalesce(&rx, WINDOW, || {
            wakes.fetch_add(1, Ordering::SeqCst);
        });
        assert_eq!(wakes.load(Ordering::SeqCst), 1);
        assert!(start.elapsed() >= WINDOW);
    }

    #[test]
    fn focused_window_repaints_at_once() {
        let ctx = ctx_with_focus(Some(true));
        waker_with(ctx.clone(), WINDOW).wake();
        assert!(ctx.has_requested_repaint());
    }

    #[test]
    fn unknown_focus_repaints_at_once() {
        let ctx = ctx_with_focus(None);
        waker_with(ctx.clone(), WINDOW).wake();
        assert!(ctx.has_requested_repaint());
    }

    #[test]
    fn unfocused_window_repaints_after_the_window() {
        let ctx = ctx_with_focus(Some(false));
        let waker = waker_with(ctx.clone(), Duration::from_millis(200));
        waker.wake();
        waker.wake();
        assert!(!ctx.has_requested_repaint(), "deferred, not immediate");
        let deadline = Instant::now() + Duration::from_secs(5);
        while !ctx.has_requested_repaint() {
            assert!(Instant::now() < deadline, "the deferred repaint never came");
            std::thread::sleep(Duration::from_millis(5));
        }
    }
}
