//! Classic navigation: the original single sidebar tree — mixing networks,
//! channels/DMs, and dialog launchers in one column — kept as the
//! `NavStyle::Classic` alternative (Settings dialog) rather than dropped in
//! the rail rewrite. Collapses to a thin strip of status dots.

use eframe::egui;
use oxchat_core::app::helpers::*;
use oxchat_core::app::*;
use oxchat_core::ids::{ChannelId, SessionId};
use oxchat_core::model::*;

use super::shared::*;
use crate::theme;

pub trait Classic {
    /// The classic sidebar's collapsed state: a thin rail showing one status
    /// dot per session.
    fn ui_sidebar_closed(&mut self, ui: &mut egui::Ui);
    /// The classic single sidebar tree: networks, channels/DMs, and dialog
    /// launchers in one column.
    fn ui_sidebar(&mut self, ui: &mut egui::Ui);
}

impl Classic for IrcApp {
    /// The collapsed classic sidebar: a thin rail showing one status dot per
    /// session — colored by connection state, ringed when the session has
    /// unread activity and filled solid for a mention — plus an accent dot
    /// when a DCC transfer is active, so it stays informative rather than
    /// purely decorative. The whole strip is one click target that reopens
    /// the sidebar.
    ///
    /// Shares `session_activity` with the rail so the two shells agree on
    /// what "has unread activity" means.
    fn ui_sidebar_closed(&mut self, ui: &mut egui::Ui) {
        let pal = crate::theme::pal(ui);
        let resp = ui
            .allocate_response(ui.available_size(), egui::Sense::click())
            .on_hover_text("Show sidebar");
        if resp.clicked() {
            self.ui.sidebar_open = true;
        }
        let p = ui.painter_at(resp.rect);
        let mut y = resp.rect.top() + 14.0;
        for s in &self.sessions {
            let color = theme::connection_dot_color(pal, s.connected);
            let center = egui::pos2(resp.rect.center().x, y);
            p.circle_filled(center, 3.0, color);
            let (mentioned, unread) = session_activity(s);
            if mentioned {
                p.circle_filled(center, 5.0, pal.danger);
                p.circle_filled(center, 3.0, color);
            } else if unread {
                p.circle_stroke(center, 5.0, egui::Stroke::new(1.0_f32, pal.accent));
            }
            y += 14.0;
        }
        if self.active_transfer_count() > 0 {
            p.circle_filled(egui::pos2(resp.rect.center().x, y), 3.0, pal.accent);
        }
    }

    /// The classic sidebar: a single scrollable tree of networks — each
    /// with its channels/DMs indented beneath it — and a pinned footer for
    /// app-level destinations. The `NavStyle::Classic` alternative to
    /// [`super::modern`]'s network rail + channel column.
    fn ui_sidebar(&mut self, ui: &mut egui::Ui) {
        let pal = crate::theme::pal(ui);
        ui.label(egui::RichText::new("0xchat").small().color(pal.text_muted));
        ui.add_space(4.0);

        let mut activate: Option<Tab> = None;
        let mut ctx_action: Option<TabContext> = None;
        let mut rejoin: Option<(SessionId, ChannelId)> = None;
        let mut opens = DialogOpens::default();

        // Pinned footer: app-level destinations and the hamburger menu,
        // always reachable regardless of how long the network tree above
        // grows. Shown FIRST
        // so it reserves its strip at the bottom before the scroll area
        // claims the rest.
        egui::Panel::bottom("sidebar_footer")
            .frame(egui::Frame::new().inner_margin(egui::Margin::symmetric(0, 4)))
            .show_separator_line(false)
            .show(ui, |ui| {
                theme::hairline(ui, pal);
                if theme::sidebar_row_icon(
                    ui,
                    pal,
                    theme::FooterGlyph::Networks,
                    "Networks",
                    theme::SidebarBadge::None,
                    self.ui.networks_open,
                )
                .clicked()
                {
                    opens.networks = true;
                }
                let unread = self.unread_for(&Tab::Dcc);
                nav_row_icon(
                    ui,
                    pal,
                    theme::FooterGlyph::Transfers,
                    "Transfers",
                    theme::SidebarBadge::Count(unread),
                    self.ui.active == Tab::Dcc,
                    Tab::Dcc,
                    TabContext::Dcc,
                    &mut activate,
                    &mut ctx_action,
                );
                nav_row_icon(
                    ui,
                    pal,
                    theme::FooterGlyph::Xdcc,
                    "XDCC Browser",
                    theme::SidebarBadge::None,
                    self.ui.active == Tab::XdccBrowser,
                    Tab::XdccBrowser,
                    TabContext::XdccBrowser,
                    &mut activate,
                    &mut ctx_action,
                );
                // Last: the hamburger, opening the same menu as Modern's
                // rail tile — Identity and Settings; Networks keeps its
                // own row above.
                let menu = theme::sidebar_row_icon(
                    ui,
                    pal,
                    theme::FooterGlyph::Menu,
                    "Menu",
                    theme::SidebarBadge::None,
                    self.ui.identity_open || self.ui.prefs_open,
                )
                .on_hover_text("Menu");
                app_menu(
                    &menu,
                    ui.make_persistent_id("sidebar_app_menu"),
                    egui::RectAlign::TOP_START,
                    pal,
                    false,
                    &mut opens,
                );
            });

        egui::ScrollArea::vertical()
            .id_salt("sidebar_tree")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                for si in 0..self.sessions.len() {
                    let s = &self.sessions[si];
                    if !has_tabs(s) {
                        continue;
                    }
                    // The server row: connection dot + name. This is the
                    // same `Tab::Server` the rail's "Server log" row (in its
                    // channel column) activates — just painted as this
                    // shell's group header instead of a row under one.
                    let dot_color = theme::connection_dot_color(pal, s.connected);
                    let is_server = self.ui.active == Tab::Server(s.id);
                    nav_row(
                        ui,
                        pal,
                        0,
                        Some(dot_color),
                        self.session_label(si),
                        activity_badge(s.activity, pal),
                        is_server,
                        Tab::Server(s.id),
                        TabContext::Server(s.id),
                        &mut activate,
                        &mut ctx_action,
                    );
                    // Channel list / MOTD / channel / DM / DCC-chat rows,
                    // indented under the server row — shared with the rail's
                    // channel column, which draws the same five row kinds at
                    // depth 0 instead of 1. DCC chats are scoped to this
                    // session — see `dm_and_dcc_rows`'s own doc.
                    channel_list_and_motd_rows(
                        self,
                        si,
                        1,
                        pal,
                        ui,
                        &mut activate,
                        &mut ctx_action,
                    );
                    channel_rows(
                        self,
                        si,
                        1,
                        pal,
                        ui,
                        &mut activate,
                        &mut ctx_action,
                        &mut rejoin,
                    );
                    dm_and_dcc_rows(self, si, 1, pal, ui, &mut activate, &mut ctx_action);
                    ui.add_space(4.0);
                }
            });

        apply_nav_actions(self, activate, ctx_action);
        apply_rejoin_action(self, rejoin);
        apply_dialog_opens(self, opens);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::*;

    /// `NavStyle::Classic`'s sidebar tree (`Classic::ui_sidebar`, a Settings
    /// dialog alternative to the default rail) must lay out headlessly without
    /// panicking, both open and collapsed.
    #[test]
    fn classic_sidebar_renders_without_panic_open_and_closed() {
        let mut app = IrcApp::for_test();
        app.ui.nav_style = NavStyle::Classic;
        app.ensure_channel("#a", "tester");
        app.ensure_dm("alice");
        wire_conn(&mut app);
        app.run_slash_command("dcc chat bob");

        let app_cell = std::cell::RefCell::new(app);
        eframe::egui::__run_test_ui(|ui| {
            app_cell.borrow_mut().ui_sidebar(ui);
        });
        eframe::egui::__run_test_ui(|ui| {
            app_cell.borrow_mut().ui_sidebar_closed(ui);
        });
    }
}
