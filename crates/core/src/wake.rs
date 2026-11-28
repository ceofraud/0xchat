//! A frontend-agnostic "please redraw / re-check state" signal.
//!
//! Background threads (the connection socket loop in [`crate::conn`], the
//! DCC listener/chat/transfer threads in [`crate::dcc`]) need to tell the
//! GUI "something changed, come drain the event channel and repaint" without
//! knowing which GUI framework is listening. egui answers this with
//! `egui::Context::request_repaint()`; a reactive framework like iced
//! answers it by pushing into a channel that a `Subscription` is polling.
//! [`Waker`] wraps either behind one call.

use std::sync::Arc;

/// Wakes a GUI so it drains the connection/DCC event channels and redraws.
/// Cheap to clone; cloned into every connection and DCC worker thread.
#[derive(Clone)]
pub struct Waker(Arc<dyn Fn() + Send + Sync>);

impl Waker {
    /// Wrap a wake callback. Called from background threads — must be
    /// `Send + Sync` and safe to call from any thread at any time.
    pub fn new(f: impl Fn() + Send + Sync + 'static) -> Self {
        Self(Arc::new(f))
    }

    /// A waker that does nothing — for headless tests and other contexts
    /// with no GUI to wake.
    pub fn noop() -> Self {
        Self::new(|| {})
    }

    /// Signal the GUI to wake up.
    pub fn wake(&self) {
        (self.0)()
    }
}

impl Default for Waker {
    fn default() -> Self {
        Self::noop()
    }
}

impl std::fmt::Debug for Waker {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Waker")
    }
}
