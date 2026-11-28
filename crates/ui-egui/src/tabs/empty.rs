//! The empty central panel: the first-run checklist shown when no window
//! is selected.

use eframe::egui;
use oxchat_core::app::*;

use crate::theme::{self};

pub trait EmptyTab {
    fn ui_empty_tab(&mut self, ui: &mut egui::Ui);
}

impl EmptyTab for IrcApp {
    /// `Tab::Connect`'s central-panel body once the Servers tab it used to
    /// mean is gone: with no window selected (nothing in the sidebar tree
    /// active, nothing pinned in the footer), this is a first-run checklist
    /// pointing a new user at what to do next.
    fn ui_empty_tab(&mut self, ui: &mut egui::Ui) {
        let pal = theme::pal(ui);

        // Deferred like the sidebar footer's Identity/Networks rows
        // (ui_sidebar, nav/classic.rs): the click handlers live outside the
        // layout closures and are applied once the block is done rendering.
        let mut open_identity = false;
        let mut open_networks = false;
        let mut do_restore_connections = false;

        ui.add_space((ui.available_height() * 0.3).max(0.0));
        ui.vertical_centered(|ui| {
            let icon = crate::helpers::app_icon_texture(ui.ctx());
            ui.add(egui::Image::new(&icon).fit_to_exact_size(egui::vec2(64.0, 64.0)));
            ui.add_space(10.0);
            ui.label(
                egui::RichText::new("0xchat")
                    .size(28.0)
                    .strong()
                    .color(pal.text),
            );
            ui.add_space(8.0);

            // `egui::Grid` ignores `vertical_centered`'s Align::Center and
            // hugs the panel's left edge. Wrapping it (and the divider) in
            // one fixed-width `allocate_ui_with_layout` block gives egui a
            // concrete width to center as a block, while the rows inside
            // stay left-aligned so "1."/"2."/"3." line up.
            let block_w = ui.available_width().clamp(0.0, 320.0);
            ui.allocate_ui_with_layout(
                egui::vec2(block_w, 0.0),
                egui::Layout::top_down(egui::Align::Min),
                |ui| {
                    ui.label(egui::RichText::new("Quickstart").strong().color(pal.text));
                    ui.add_space(4.0);
                    theme::hairline(ui, pal);
                    ui.add_space(12.0);

                    // Every step and button looks the same: one text color,
                    // one button size, wide enough for the longest label.
                    let btn_size = egui::vec2(160.0, 24.0);
                    let step = |ui: &mut egui::Ui, text: &str, button: Option<&str>| {
                        ui.label(egui::RichText::new(text).color(pal.text));
                        let clicked = button.is_some_and(|b| {
                            ui.add_sized(
                                btn_size,
                                egui::Button::new(egui::RichText::new(b).color(pal.text)),
                            )
                            .clicked()
                        });
                        ui.end_row();
                        clicked
                    };

                    egui::Grid::new("first_run_checklist")
                        .num_columns(2)
                        .spacing([12.0, 10.0])
                        .show(ui, |ui| {
                            open_identity |= step(ui, "1. Setup an Identity", Some("Identity"));
                            open_networks |= step(ui, "2. Connect to a Server", Some("Networks"));
                            do_restore_connections |=
                                step(ui, "3. Restore Connections", Some("Restore Connections"));
                            step(ui, "4. Chat!", None);
                        });
                },
            );
        });

        if open_identity {
            self.open_identity_modal();
        }
        if open_networks {
            self.open_networks_modal();
        }
        if do_restore_connections {
            self.restore_connections();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::*;

    /// `ui_empty_tab`'s `egui::Grid` checklist layout must not panic headlessly
    /// in either the "nothing done" or "everything done" state.
    #[test]
    fn empty_tab_renders_without_panicking_in_every_checklist_state() {
        for all_done in [false, true] {
            let mut app = IrcApp::for_test();
            if all_done {
                app.mark_identity_configured();
                app.sessions[0].registered = true;
                app.route_line(":tester!t@host JOIN #test\r\n");
            } else {
                app.sessions.clear();
                // Exercises "Restore Connections"'s pending branch, not just done.
                app.restore_connections = vec!["irc.test:6667".to_string()];
            }
            let ctx = test_ctx();
            let _ = ctx.test_frame(eframe::egui::RawInput::default(), |ui| {
                eframe::egui::CentralPanel::default().show(ui, |ui| {
                    app.ui_empty_tab(ui);
                });
            });
        }
    }
}
