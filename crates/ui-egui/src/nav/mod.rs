//! The navigation shells, one file per `NavStyle` (Settings dialog
//! "Navigation", or View ▸ GUI in the menu bar):
//!
//! - [`modern`]: the default network rail plus a channel column.
//! - [`classic`]: the original single sidebar tree.
//! - [`studio`]: server tabs and a conversation strip across the top.
//!
//! Every shell delegates state transitions to `IrcApp` through the
//! [`shared`] row helpers, so unread handling, tab closing, and DCC
//! lifetime behave the same whichever one is shown. Colors are not a
//! shell's concern; they come from [`crate::theme`].

use eframe::egui;
use oxchat_core::app::IrcApp;
use oxchat_core::config::NavStyle;
use oxchat_core::model::tab_is_app_level;

pub(crate) mod classic;
pub(crate) mod modern;
pub(crate) mod shared;
pub(crate) mod studio;

pub use classic::Classic;
pub use modern::Rail;
pub use studio::Studio;

/// Draw the active navigation shell's panels. Called after the bottom
/// panels and before the central panel, so each shell claims its edge of
/// what the input and status bars leave.
pub(crate) fn ui_navigation(
    app: &mut IrcApp,
    view: &mut crate::view::ViewState,
    ui: &mut egui::Ui,
) {
    match app.ui.nav_style {
        // Modern (default): the permanent network rail (always shown — it's
        // the informative "collapsed" state now, so there's no separate
        // thin-strip mode), then the channel column beside it when not
        // collapsed and the active tab actually belongs to a network.
        // App-level destinations (Transfers, XDCC Browser) span every
        // network at once, so the column has no network to scope itself to
        // and is dropped entirely for them — otherwise it would fall back
        // to some arbitrary network's channels, which reads as the rail
        // having silently jumped selection.
        NavStyle::Modern => {
            egui::Panel::left("network_rail")
                .exact_size(modern::RAIL_PANEL_WIDTH)
                .resizable(false)
                .show(ui, |ui| {
                    app.ui_network_rail(ui);
                });
            if app.ui.sidebar_open && !tab_is_app_level(&app.ui.active) {
                egui::Panel::left("channel_column")
                    .resizable(true)
                    .default_size(180.0)
                    .size_range(140.0..=280.0)
                    .show(ui, |ui| {
                        app.ui_channel_column(ui);
                    });
            }
        }
        // Classic: the original single sidebar tree (collapses to a thin
        // strip rather than sitting beside a permanent rail).
        NavStyle::Classic => {
            if app.ui.sidebar_open {
                egui::Panel::left("sidebar")
                    .resizable(true)
                    .default_size(150.0)
                    .size_range(110.0..=260.0)
                    .show(ui, |ui| {
                        app.ui_sidebar(ui);
                    });
            } else {
                // 26pt of strip plus the 1pt separator line, as for the
                // rail (`RAIL_PANEL_WIDTH`).
                egui::Panel::left("sidebar_closed")
                    .exact_size(27.0)
                    .show(ui, |ui| {
                        app.ui_sidebar_closed(ui);
                    });
            }
        }
        NavStyle::Studio => {
            app.ui_studio_chrome(&mut view.studio, ui);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::*;

    /// Drive one frame of `NavStyle::Classic`'s single sidebar tree
    /// (`Classic::ui_sidebar`) alone — the Classic counterpart to `rail_frame`,
    /// so a test can drive real clicks against both nav shells through the
    /// same harness shape.
    fn classic_sidebar_frame(
        app: &mut IrcApp,
        ctx: &eframe::egui::Context,
        events: Vec<eframe::egui::Event>,
    ) {
        let _ = ctx.test_frame(
            eframe::egui::RawInput {
                events,
                ..screen_input(800.0, 600.0)
            },
            |ui| {
                eframe::egui::Panel::left("classic_sidebar_test")
                    .exact_size(220.0)
                    .show(ui, |ui| {
                        app.ui_sidebar(ui);
                    });
            },
        );
    }

    /// The Classic sidebar's last footer row is the hamburger: clicking it
    /// opens the same app menu as the rail's tile, and Identity/Settings
    /// no longer have rows of their own beside it.
    #[test]
    fn classic_footer_menu_row_opens_the_app_menu() {
        let mut app = IrcApp::for_test();
        app.ui.nav_style = NavStyle::Classic;
        let ctx = test_ctx();
        classic_sidebar_frame(&mut app, &ctx, Vec::new());
        let mut opened = false;
        for step in 0..40 {
            let y = 599.0 - step as f32 * 3.0;
            classic_sidebar_frame(&mut app, &ctx, click_at(eframe::egui::pos2(30.0, y)));
            if eframe::egui::Popup::is_any_open(&ctx) {
                opened = true;
                break;
            }
            assert!(
                !app.ui.prefs_open && !app.ui.identity_open,
                "Identity/Settings should only be reachable through the menu"
            );
        }
        assert!(opened, "the bottom footer row should open the app menu");
    }

    /// Parity check for `nav_row`/`close_on_middle_or_menu` (shared between the
    /// rail and the Classic sidebar): right-clicking either destination in
    /// either shell and choosing "Close" must clear the matching `*_open` flag.
    #[test]
    fn both_nav_shells_close_transfers_and_xdcc_the_same_way() {
        for target in [Tab::Dcc, Tab::XdccBrowser] {
            let is_open = |app: &IrcApp| match target {
                Tab::Dcc => app.ui.dcc_open,
                Tab::XdccBrowser => app.ui.xdcc_open,
                _ => unreachable!(),
            };

            // Modern: the network rail's tiles, below the network list.
            {
                let mut app = IrcApp::for_test();
                app.ui.dcc_open = true;
                app.ui.xdcc_open = true;
                app.ui.active = Tab::Connect;
                let ctx = test_ctx();
                rail_frame(&mut app, &ctx, Vec::new());
                let mut row_y = None;
                for step in 0..60 {
                    let y = 10.0 + step as f32 * 6.0;
                    rail_frame(&mut app, &ctx, click_at(eframe::egui::pos2(28.0, y)));
                    if app.ui.active == target {
                        row_y = Some(y);
                        break;
                    }
                }
                let y = row_y.expect("a rail tile should activate its app-level tab");
                rail_frame(&mut app, &ctx, right_click_at(eframe::egui::pos2(28.0, y)));
                rail_frame(&mut app, &ctx, vec![]); // let the menu's sizing pass finish
                rail_frame(
                    &mut app,
                    &ctx,
                    click_at(eframe::egui::pos2(28.0 + 15.0, y + 15.0)),
                );
                assert!(
                    !is_open(&app),
                    "{target:?}: the rail tile's Close should have cleared its *_open flag"
                );
            }

            // Classic: the sidebar's pinned footer rows.
            {
                let mut app = IrcApp::for_test();
                app.ui.nav_style = NavStyle::Classic;
                app.ui.dcc_open = true;
                app.ui.xdcc_open = true;
                app.ui.active = Tab::Connect;
                let ctx = test_ctx();
                classic_sidebar_frame(&mut app, &ctx, Vec::new());
                let x = 30.0;
                let mut row_y = None;
                let mut y = 1.0;
                while y < 600.0 {
                    classic_sidebar_frame(&mut app, &ctx, click_at(eframe::egui::pos2(x, y)));
                    if app.ui.active == target {
                        row_y = Some(y);
                        break;
                    }
                    y += 2.0;
                }
                let y = row_y.expect("a sidebar footer row should activate its app-level tab");
                let click_y = y + 9.0; // ~row's vertical center (row height is 20px)
                classic_sidebar_frame(
                    &mut app,
                    &ctx,
                    right_click_at(eframe::egui::pos2(x, click_y)),
                );
                classic_sidebar_frame(&mut app, &ctx, vec![]); // let the menu's sizing pass finish
                classic_sidebar_frame(
                    &mut app,
                    &ctx,
                    click_at(eframe::egui::pos2(x + 15.0, click_y + 15.0)),
                );
                assert!(
                !is_open(&app),
                "{target:?}: the Classic sidebar row's Close should have cleared its *_open flag"
            );
            }
        }
    }
}
