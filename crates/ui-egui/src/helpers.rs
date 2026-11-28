//! Small egui utilities shared across the frontend: stable cached ids, the
//! app icon texture, a popup "just opened" latch, and headless test frames.
//! The framework-agnostic helpers (`parse_auto_join`, `session_row_state`,
//! `tls_badge`, `session_status_color`) live in `oxchat_core::app::helpers`.

use std::sync::OnceLock;

use eframe::egui;

/// Defines a zero-argument function returning a stable `egui::Id`, hashed
/// once into a function-local `OnceLock` rather than re-hashed (`Id::unique`
/// SipHashes its argument) on every call — several of these run multiple
/// times per frame.
macro_rules! cached_id {
    ($(#[$doc:meta])* $vis:vis fn $name:ident() => $key:literal;) => {
        $(#[$doc])*
        $vis fn $name() -> eframe::egui::Id {
            static ID: std::sync::OnceLock<eframe::egui::Id> = std::sync::OnceLock::new();
            *ID.get_or_init(|| eframe::egui::Id::unique($key))
        }
    };
}
pub(crate) use cached_id;

/// The app icon (also embedded as the Windows executable's icon — see
/// `build.rs` — and set as the window icon in `main.rs`), uploaded once and
/// cached here so the first-run checklist (`Tabs::ui_empty_tab`) can display
/// it without re-uploading it every frame.
static APP_ICON_TEXTURE: OnceLock<egui::TextureHandle> = OnceLock::new();

/// Get (uploading on first call) the [`egui::TextureHandle`] for
/// `assets/icon.png`. Built from the pixels [`crate::windows::app_icon`]
/// already decoded for the window icons, rather than decoding the
/// 1024×1024 PNG a second time.
pub fn app_icon_texture(ctx: &egui::Context) -> egui::TextureHandle {
    APP_ICON_TEXTURE
        .get_or_init(|| {
            let icon = crate::windows::app_icon();
            let size = [icon.width as usize, icon.height as usize];
            let color_image = egui::ColorImage::from_rgba_unmultiplied(size, &icon.rgba);
            ctx.load_texture("app_icon", color_image, egui::TextureOptions::LINEAR)
        })
        .clone()
}

/// Tracks, across frames, whether a popup's body is running for the first
/// time since the popup opened — the frame on which a field inside it may
/// claim keyboard focus.
///
/// egui popups have no "just opened" event: a `ComboBox::show_ui` body
/// simply doesn't run while the popup is closed. So the signal is "the body
/// is running now and wasn't last frame", which needs one bool parked in
/// `egui` memory between frames. Requesting focus on *every* frame the body
/// runs is not a substitute — it would fight the user the moment they click
/// anything else inside the popup.
///
/// ```ignore
/// let mut latch = OpenLatch::begin(ui, my_id);
/// ComboBox::from_id_salt(my_id).show_ui(ui, |ui| {
///     let first = latch.entered();
///     let resp = ui.add(TextEdit::singleline(&mut filter));
///     if first {
///         resp.request_focus();
///     }
/// });
/// latch.end(ui);
/// ```
pub struct OpenLatch {
    id: egui::Id,
    was_open: bool,
    is_open: bool,
}

impl OpenLatch {
    /// Read last frame's state. Call before showing the popup.
    pub fn begin(ui: &egui::Ui, id: egui::Id) -> Self {
        let was_open = ui.data(|d| d.get_temp::<bool>(id).unwrap_or(false));
        Self {
            id,
            was_open,
            is_open: false,
        }
    }

    /// Call once from inside the popup's body: records that the popup is
    /// open this frame, and returns whether this is the frame it opened on.
    pub fn entered(&mut self) -> bool {
        self.is_open = true;
        !self.was_open
    }

    /// Park this frame's state for the next one. Call after showing the
    /// popup — including on frames where the body never ran, which is how
    /// the latch learns the popup closed.
    pub fn end(self, ui: &mut egui::Ui) {
        ui.data_mut(|d| d.insert_temp(self.id, self.is_open));
    }
}

/// Headless egui passes for tests.
#[cfg(test)]
pub(crate) trait TestFrame {
    /// [`egui::Context::run_ui`], dropping the pass's texture uploads: a
    /// headless test has no renderer to hand them to, and egui panics in
    /// debug builds when a `FullOutput` is dropped with them still pending.
    fn test_frame(
        &self,
        input: egui::RawInput,
        run_ui: impl FnMut(&mut egui::Ui),
    ) -> egui::FullOutput;
}

#[cfg(test)]
impl TestFrame for egui::Context {
    fn test_frame(
        &self,
        input: egui::RawInput,
        run_ui: impl FnMut(&mut egui::Ui),
    ) -> egui::FullOutput {
        let mut output = self.run_ui(input, run_ui);
        output.textures_delta.clear();
        output
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::test_ctx;

    /// The Settings font picker's filter field claims the keyboard on the frame
    /// its popup opens, and only that frame.
    ///
    /// Asserted against `OpenLatch` — the across-frame signal the picker uses —
    /// rather than by driving the real combo box, which would need the system
    /// font catalog to finish its background scan and depend on installed fonts.
    #[test]
    fn an_open_latch_fires_once_per_opening() {
        let ctx = test_ctx();
        let id = eframe::egui::Id::unique("latch_test");

        // `body_runs` stands in for the popup's `show_ui` closure: it runs only
        // while the popup is open, exactly as egui's does.
        let mut fired = Vec::new();
        let mut frame = |body_runs: bool| {
            let _ = ctx.test_frame(eframe::egui::RawInput::default(), |ui| {
                eframe::egui::CentralPanel::default().show(ui, |ui| {
                    let mut latch = crate::helpers::OpenLatch::begin(ui, id);
                    if body_runs {
                        fired.push(latch.entered());
                    }
                    latch.end(ui);
                });
            });
        };

        frame(false); // closed
        frame(true); // opens: the field may take focus
        frame(true); // still open: it must not take it back
        frame(true);
        frame(false); // closed again
        frame(true); // reopened: focus once more

        assert_eq!(
            fired,
            vec![true, false, false, true],
            "the latch should report `true` only on the frame the popup opens"
        );
    }
}
