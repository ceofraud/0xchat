//! Open/close state transitions for the Identity/Networks/Settings modal
//! dialogs: pure flag-flipping, shared by every frontend and unit-tested
//! directly. Rendering the dialogs themselves is UI-framework-specific and
//! lives in each frontend (e.g. `ui-egui`'s `Dialogs` trait).

use super::IrcApp;

impl IrcApp {
    /// Open the Identity dialog (global nick/username/realname/password) —
    /// extracted so `MenuAction::ManageIdentity`, the sidebar row and tests
    /// share one path.
    pub fn open_identity_modal(&mut self) {
        self.ui.identity_open = true;
    }

    /// Open the Networks dialog (saved servers) — extracted so
    /// `MenuAction::ManageServers` and tests share one path.
    pub fn open_networks_modal(&mut self) {
        self.ui.networks_open = true;
    }

    /// Dismiss whichever of the Identity / Networks / Settings dialogs is
    /// open (used by tests, and by each dialog window's own Escape/backdrop
    /// handling — see `crate::windows::dialog_window` in the egui frontend).
    /// Also resets the Networks dialog back to its Servers picker view, so
    /// reopening it never lands on a stale editor.
    pub fn close_modals(&mut self) {
        self.ui.identity_open = false;
        self.ui.networks_open = false;
        self.ui.prefs_open = false;
        self.server_edit = None;
        self.editing_index = None;
        self.ui.confirm_remove_server = false;
        self.ui.confirm_xdcc_presets = false;
    }

    /// Resolves a dialog window's `*_open` flag from two signals that can
    /// each independently close it: `window_open` (its titlebar/Escape this
    /// frame) and `requested_open` (the live field read *after* the dialog
    /// body ran, which the body itself may have set false). ANDs both so
    /// either can close the dialog and neither can un-close it once the
    /// other already has.
    pub fn resolve_dialog_open(window_open: bool, requested_open: bool) -> bool {
        window_open && requested_open
    }
}
