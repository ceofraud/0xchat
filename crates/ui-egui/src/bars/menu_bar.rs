//! The in-window menu bar (File / Connection / Actions / View / Help), shown
//! on every platform except macOS, which uses the native menu instead.

use eframe::egui;
use oxchat_core::app::helpers::*;
use oxchat_core::app::*;
use oxchat_core::config::{NavStyle, ThemeMode};

/// Actions ▸ NickServ, shared with the native menu; `None` is a separator.
pub const NICKSERV_ITEMS: [Option<(&str, NickServAction)>; 7] = [
    Some(("Register Nick…", NickServAction::Register)),
    Some(("Identify…", NickServAction::Identify)),
    Some(("Enter Verification Code…", NickServAction::Verify)),
    None,
    Some(("Account Info", NickServAction::Info)),
    Some(("Log Out", NickServAction::Logout)),
    Some(("Help", NickServAction::Help)),
];

pub trait MenuBar {
    #[cfg_attr(target_os = "macos", allow(dead_code))]
    fn ui_menu_bar(&mut self, view: &mut crate::view::ViewState, ui: &mut egui::Ui);
}

impl MenuBar for IrcApp {
    /// The menu bar (File / Connection / Tools / Window / Help), mIRC-style.
    fn ui_menu_bar(&mut self, view: &mut crate::view::ViewState, ui: &mut egui::Ui) {
        let mut action: Option<MenuAction> = None;
        // Multi-server: "connected" is per session. The generic Connect
        // is disabled when the active selection already has a session;
        // Disconnect needs at least one connected session.
        let connecting = self.active_server_connected();
        let any_connected = self.sessions.iter().any(|s| s.connected);
        // a pending auto-reconnect or an attempt in flight is cancellable too
        let any_disconnectable = self
            .sessions
            .iter()
            .any(|s| s.connected || s.connecting || s.reconnect_pending);
        egui::MenuBar::new().ui(ui, |ui| {
            ui.menu_button("File", |ui| {
                if ui.button("Save settings").clicked() {
                    action = Some(MenuAction::SaveSettings);
                }
                if ui.button("Settings…").clicked() {
                    self.ui.prefs_open = true;
                }
                ui.separator();
                if ui.button("Exit").clicked() {
                    ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
                }
            });
            ui.menu_button("Connection", |ui| {
                if ui
                    .add_enabled(!connecting, egui::Button::new("Connect (active server)"))
                    .on_hover_text("Connect to the active server, or the first saved one")
                    .clicked()
                {
                    action = Some(MenuAction::Connect);
                }
                if ui
                    .add_enabled(any_disconnectable, egui::Button::new("Disconnect"))
                    .clicked()
                {
                    action = Some(MenuAction::Disconnect);
                }
                ui.separator();
                if self.servers.is_empty() {
                    ui.weak("No saved servers");
                } else {
                    // One entry per saved server: connect to it directly.
                    for (i, srv) in self.servers.iter().enumerate() {
                        let label = saved_server_label(srv);
                        if ui
                            .add_enabled(!self.saved_server_connected(i), egui::Button::new(label))
                            .clicked()
                        {
                            action = Some(MenuAction::ConnectServer(i));
                        }
                    }
                }
                ui.separator();
                if ui.button("Identity…").clicked() {
                    action = Some(MenuAction::ManageIdentity);
                }
                if ui.button("Networks…").clicked() {
                    action = Some(MenuAction::ManageServers);
                }
            });
            ui.menu_button("Actions", |ui| {
                if ui
                    .add_enabled(any_connected, egui::Button::new("Channel list"))
                    .clicked()
                {
                    action = Some(MenuAction::List);
                }
                ui.separator();
                if ui
                    .add_enabled(any_connected, egui::Button::new("Transfers"))
                    .on_hover_text("/dcc chat <nick> · /dcc send <nick> <file>")
                    .clicked()
                {
                    action = Some(MenuAction::Dcc);
                }
                if ui
                    .add_enabled(any_connected, egui::Button::new("XDCC Browser"))
                    .on_hover_text("Packs seen across every joined channel")
                    .clicked()
                {
                    action = Some(MenuAction::XdccBrowser);
                }
                ui.separator();
                let active_connected = self
                    .active_session_index()
                    .is_some_and(|si| self.sessions[si].registered);
                ui.add_enabled_ui(active_connected, |ui| {
                    ui.menu_button("NickServ", |ui| {
                        for item in NICKSERV_ITEMS {
                            match item {
                                None => {
                                    ui.separator();
                                }
                                Some((label, act)) => {
                                    if ui.button(label).clicked() {
                                        action = Some(MenuAction::NickServ(act));
                                    }
                                }
                            }
                        }
                    });
                });
                ui.separator();
                if ui
                    .button("Command Palette…")
                    .on_hover_text("⌘K / Ctrl+K — jump to a channel, run a command, more")
                    .clicked()
                {
                    view.palette.open = true;
                }
            });
            ui.menu_button("View", |ui| {
                ui.menu_button("Theme", |ui| {
                    for mode in ThemeMode::ALL {
                        if crate::theme::selectable(ui, self.ui.theme_mode == mode, mode.label())
                            .clicked()
                        {
                            self.ui.theme_mode = mode;
                            self.save_settings();
                        }
                    }
                });
                ui.menu_button("GUI", |ui| {
                    for style in NavStyle::ALL {
                        if crate::theme::selectable(ui, self.ui.nav_style == style, style.label())
                            .clicked()
                        {
                            self.ui.nav_style = style;
                            self.save_settings();
                        }
                    }
                });
            });
            ui.menu_button("Help", |ui| {
                if ui.button("About 0xchat").clicked() {
                    action = Some(MenuAction::About);
                }
            });
        });
        if let Some(action) = action {
            self.apply_menu_action(action);
        }
    }
}
