//! The window's bars: the menu bar along the top, and the bottom area —
//! the composer, with toasts floating above it while something is happening
//! (the event strip) (status chip, message input, byte counter, Send). The
//! navigation shells (Modern, Classic, Studio) live in [`crate::nav`];
//! nothing here depends on which one is showing.

use eframe::egui;
use oxchat_core::app::IrcApp;

use crate::theme::{self, Palette};
use crate::view::ViewState;

mod event_strip;
mod input_bar;
mod menu_bar;
mod status_chip;

pub use event_strip::EventStrip;
pub use input_bar::InputBar;
// Unused on macOS, which shows the native application menu instead
// (`crate::native_menu`), but still compiled there so it stays checked.
#[cfg_attr(target_os = "macos", allow(unused_imports))]
pub use menu_bar::MenuBar;
// the native menu's NickServ items; the in-window bar reads them in place
#[cfg(target_os = "macos")]
pub use menu_bar::NICKSERV_ITEMS;

/// The bottom area, one panel spanning the window: the composer row, with
/// the event strip's toasts floating above it. Returns the `ui`'s
/// available rect after it, which tests use to see the space it reserved.
pub(crate) fn ui_bottom_panels(
    app: &mut IrcApp,
    view: &mut ViewState,
    ui: &mut egui::Ui,
) -> egui::Rect {
    egui::Panel::bottom("composer")
        .frame(egui::Frame::side_top_panel(ui.style()).inner_margin(egui::Margin::symmetric(8, 4)))
        .show(ui, |ui| {
            app.ui_event_strip(view, ui);
            app.ui_input_bar(view, ui);
        });
    ui.available_rect_before_wrap()
}

/// The small icons the bottom area paints. Drawn rather than taken from a
/// font: the bundled fonts don't reliably cover ✓/⚠ (see [`theme::dot`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ComposerIcon {
    Check,
    Alert,
    Close,
    Chevron,
}

/// Paint `icon` centered in `rect`, in `color`.
pub(crate) fn paint_icon(
    p: &egui::Painter,
    icon: ComposerIcon,
    rect: egui::Rect,
    color: egui::Color32,
) {
    let c = rect.center();
    let stroke = egui::Stroke::new(1.6, color);
    let pt = |x: f32, y: f32| c + egui::vec2(x, y);
    match icon {
        ComposerIcon::Check => {
            p.line(vec![pt(-4.5, 0.5), pt(-1.5, 3.5), pt(4.5, -3.5)], stroke);
        }
        ComposerIcon::Alert => {
            p.circle_stroke(c, 6.5, egui::Stroke::new(1.4, color));
            p.line_segment([pt(0.0, -3.5), pt(0.0, 1.0)], stroke);
            p.circle_filled(pt(0.0, 3.4), 0.95, color);
        }
        ComposerIcon::Close => {
            let s = egui::Stroke::new(1.4, color);
            p.line_segment([pt(-3.5, -3.5), pt(3.5, 3.5)], s);
            p.line_segment([pt(-3.5, 3.5), pt(3.5, -3.5)], s);
        }
        ComposerIcon::Chevron => {
            let s = egui::Stroke::new(1.3, color);
            p.line(vec![pt(-3.0, -1.5), pt(0.0, 1.5), pt(3.0, -1.5)], s);
        }
    }
}

/// The keyboard-focus outline every hand-painted control in the bottom
/// area shares: these controls paint themselves, so they don't get egui's
/// own focus visuals.
pub(crate) fn focus_ring(ui: &egui::Ui, pal: Palette, resp: &egui::Response) {
    if resp.has_focus() {
        ui.painter().rect_stroke(
            resp.rect,
            theme::rounding(),
            egui::Stroke::new(1.5, pal.accent),
            egui::StrokeKind::Inside,
        );
    }
}

/// An icon-only ✕ button, 32px square so it is an easy target; `label` is
/// its accessible name and tooltip.
pub(crate) fn dismiss_button(
    ui: &mut egui::Ui,
    pal: Palette,
    view: &mut ViewState,
    label: &str,
) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(32.0, 32.0), egui::Sense::click());
    let resp = resp.on_hover_text(label);
    if resp.hovered() {
        ui.painter().rect_filled(
            rect.shrink(4.0),
            theme::rounding(),
            theme::lift(pal, pal.raised, 0.04),
        );
    }
    let fg = if resp.hovered() || resp.has_focus() {
        pal.text
    } else {
        pal.text_muted
    };
    paint_icon(ui.painter(), ComposerIcon::Close, rect, fg);
    focus_ring(ui, pal, &resp);
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, label));
    view.composer.frame_controls.push(resp.id);
    resp
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::helpers::TestFrame;
    use crate::test_support::{painted_text, screen_input, test_ctx, themed_ctx};
    use oxchat_core::model::NoticeKind;

    /// Run a few frames (a panel sizes itself from the frame before) and
    /// report the window bottom and the rect left above the bottom area.
    fn available_after(app: &mut IrcApp) -> (f32, egui::Rect) {
        let ctx = test_ctx();
        let mut view = ViewState::default();
        let (mut full, mut after) = (f32::NAN, egui::Rect::NOTHING);
        for _ in 0..3 {
            let _ = ctx.test_frame(screen_input(900.0, 600.0), |ui| {
                full = ui.available_rect_before_wrap().max.y;
                after = ui_bottom_panels(app, &mut view, ui);
            });
        }
        (full, after)
    }

    /// The composer is the lowest strip of the window — there is no status
    /// line below it any more — and it stays one row tall while idle.
    #[test]
    fn the_composer_is_the_bottom_strip_and_stays_calm_when_idle() {
        let mut app = IrcApp::for_test();
        let (full, after) = available_after(&mut app);
        let idle = full - after.max.y;
        assert!(
            idle > 0.0,
            "the composer must reserve a strip at the bottom"
        );
        assert!(
            (32.0..=44.0).contains(&idle),
            "idle bottom area should be one composer row, got {idle}px"
        );
    }

    /// "Settings saved" floats as a toast: the bottom area keeps its size.
    #[test]
    fn an_info_notice_does_not_move_the_layout() {
        let mut app = IrcApp::for_test();
        let (_, idle) = available_after(&mut app);
        app.notify(NoticeKind::Info, "Settings saved");
        let (_, with_toast) = available_after(&mut app);
        assert_eq!(idle, with_toast);
    }

    /// An unverified TLS connection is announced with a toast too, not a
    /// row: the bottom area keeps its size.
    #[test]
    fn an_unverified_tls_connection_does_not_move_the_layout() {
        let mut app = IrcApp::for_test();
        let (_, idle) = available_after(&mut app);
        app.sessions[0].connected = true;
        app.sessions[0].tls_unverified = true;
        let (_, with_toast) = available_after(&mut app);
        assert_eq!(idle, with_toast);
    }

    /// Errors and reconnects float as toasts too, like "Settings saved":
    /// the bottom area keeps its size.
    #[test]
    fn errors_and_reconnects_do_not_move_the_layout() {
        let mut app = IrcApp::for_test();
        let (_, idle) = available_after(&mut app);
        app.notify(NoticeKind::Error, "Couldn't save config");
        app.sessions[0].reconnect_pending = true;
        app.sessions[0].reconnect_attempts = 1;
        app.sessions[0].reconnect_at = Some(std::time::Instant::now());
        app.sessions[0].reconnect_delay = std::time::Duration::from_secs(8);
        let (_, busy) = available_after(&mut app);
        assert_eq!(idle, busy);
    }

    /// A reconnect toast has the "Settings saved" shape in its own warning
    /// tint, and its text lines up with its "Retry now" button.
    #[test]
    fn a_reconnect_toast_matches_settings_saved_and_centers_its_text() {
        let mut app = IrcApp::for_test();
        app.notify(NoticeKind::Info, "Settings saved");
        app.sessions[0].reconnect_pending = true;
        app.sessions[0].reconnect_attempts = 1;
        app.sessions[0].reconnect_at = Some(std::time::Instant::now());
        app.sessions[0].reconnect_delay = std::time::Duration::from_secs(8);
        let ctx = themed_ctx(13.0);
        let mut view = ViewState::default();
        let mut output = None;
        for _ in 0..3 {
            output = Some(ctx.test_frame(screen_input(900.0, 600.0), |ui| {
                ui_bottom_panels(&mut app, &mut view, ui);
            }));
        }
        let output = output.unwrap();
        let frame_of = |needle: &str| {
            let (text, _) = painted_text(&output, |t| t.starts_with(needle))
                .unwrap_or_else(|| panic!("{needle} not drawn"));
            output
                .shapes
                .iter()
                .filter_map(|s| match &s.shape {
                    egui::Shape::Rect(r) if r.rect.contains_rect(text) => Some(r.clone()),
                    _ => None,
                })
                .min_by(|a, b| a.rect.area().total_cmp(&b.rect.area()))
                .unwrap_or_else(|| panic!("{needle} has no frame"))
        };
        let saved = frame_of("Settings saved");
        let reconnect = frame_of("Reconnecting");
        assert_eq!(
            (reconnect.corner_radius, reconnect.stroke.width),
            (saved.corner_radius, saved.stroke.width)
        );
        assert_ne!(reconnect.fill, saved.fill, "a warning keeps its own tint");
        let (text, _) = painted_text(&output, |t| t.starts_with("Reconnecting")).unwrap();
        let (retry, _) = painted_text(&output, |t| t == "Retry now").expect("Retry now");
        assert!(
            (text.center().y - retry.center().y).abs() < 1.0,
            "text {text:?} should line up with the button {retry:?}"
        );
    }

    /// The composer stays one 32px row at normal text sizes but grows
    /// with large UI text, so the input stays centered inside its field
    /// and Send keeps the field's height.
    #[test]
    fn the_composer_grows_with_large_ui_text() {
        for size in [13.0, 24.0] {
            let mut app = IrcApp::for_test();
            let ctx = themed_ctx(size);
            let mut view = ViewState::default();
            let mut output = None;
            for _ in 0..3 {
                output = Some(ctx.test_frame(screen_input(900.0, 600.0), |ui| {
                    ui_bottom_panels(&mut app, &mut view, ui);
                }));
            }
            let output = output.unwrap();
            let rects: Vec<egui::Rect> = output
                .shapes
                .iter()
                .filter_map(|s| match &s.shape {
                    // a frameless TextEdit still paints an invisible rect
                    // around its text, which isn't the outlined well
                    egui::Shape::Rect(r) if r.fill.a() > 0 || !r.stroke.is_empty() => Some(r.rect),
                    _ => None,
                })
                .collect();
            let text = |needle: &str| {
                painted_text(&output, |text| text.starts_with(needle))
                    .unwrap_or_else(|| panic!("{needle} not drawn"))
                    .0
            };
            let hint = text("Connect first");
            let field = *rects
                .iter()
                // the outlined well, not the input's own rect or the panel
                .filter(|r| r.contains_rect(hint) && r.left() > 0.0 && r.height() > hint.height())
                .min_by(|a, b| a.area().total_cmp(&b.area()))
                .expect("the composer field");
            let send = *rects
                .iter()
                .filter(|r| r.contains_rect(text("Send")))
                .min_by(|a, b| a.area().total_cmp(&b.area()))
                .expect("the Send button");
            if size == 13.0 {
                assert_eq!(field.height(), 32.0, "normal text keeps the short row");
            }
            assert!(
                field.top() + 4.0 <= hint.top() && hint.bottom() <= field.bottom() - 4.0,
                "{size}pt: input {hint:?} spills over its field {field:?}"
            );
            assert!(
                (hint.center().y - field.center().y).abs() < 1.0,
                "{size}pt: input should be centered in its field"
            );
            assert_eq!(
                (send.top(), send.bottom()),
                (field.top(), field.bottom()),
                "{size}pt: Send should share the field's height"
            );
        }
    }
}
