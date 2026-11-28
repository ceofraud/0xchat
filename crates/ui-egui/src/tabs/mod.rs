//! Tab-body renderers: the empty state, MOTD, server, channel,
//! private-message, transfers, DCC chat and channel-list tabs.
//!
//! `IrcApp` comes from `oxchat-core`, so this crate cannot give it
//! inherent methods — each group of tab bodies is an extension trait
//! implemented for it, one per submodule, and re-exported here. A caller
//! that renders tabs wants all of them (a trait method is only callable
//! with its own trait in scope), so the dispatch sites import this module
//! with a glob.

mod channel;
mod empty;
mod panels;
mod server;
mod transfers;
mod xdcc;

pub use channel::ChannelTab;
pub use empty::EmptyTab;
pub use panels::{dismissible_section, dismissible_table, sort_header, table_column, TabPanels};
pub use server::ServerTab;
pub use transfers::TransfersTab;
pub use xdcc::XdccTab;

use eframe::egui;
use oxchat_core::app::*;
use oxchat_core::model::Tab;

/// The height of one `selectable_label` row, WITHOUT the spacing that
/// follows it.
///
/// `ScrollArea::show_rows` adds `ui.spacing().item_spacing.y` itself to get
/// the row-to-row pitch it indexes scroll offset against — passing a value
/// that already includes that spacing double-counts it, so the virtualized
/// content falls short of the viewport it was sized to fill. The formula
/// mirrors `Button::selectable`'s own sizing and reads the live `Style`, so
/// the theme can change spacing without silently breaking the list.
pub(crate) fn selectable_row_height(ui: &egui::Ui) -> f32 {
    let spacing = ui.spacing();
    let text_h = ui.text_style_height(&egui::TextStyle::Button);
    (text_h + 2.0 * spacing.button_padding.y).max(spacing.interact_size.y)
}

/// The simplified right-click menu for a `<nick>` clicked inline in a
/// transcript (Message / Notice / Whois / Who / CTCP) — shared by the
/// channel and DM tabs. The nick list's own context menu (also moderation)
/// is unaffected; this is the transcript's own convenience menu.
pub(super) fn nick_transcript_menu(
    ui: &mut egui::Ui,
    nick: &str,
    action: &mut Option<UserCtxAction>,
) {
    let nick = nick.to_string();
    if ui.button("Message").clicked() {
        *action = Some(UserCtxAction::Dm(nick.clone()));
    }
    if ui.button("Notice").clicked() {
        *action = Some(UserCtxAction::Notice(nick.clone()));
    }
    if ui.button("Whois").clicked() {
        *action = Some(UserCtxAction::Whois(nick.clone()));
    }
    if ui.button("Who").clicked() {
        *action = Some(UserCtxAction::Who(nick.clone()));
    }
    ui.menu_button("CTCP", |ui| {
        if ui.button("Ping").clicked() {
            *action = Some(UserCtxAction::Ctcp(nick.clone(), "PING"));
        }
        if ui.button("Time").clicked() {
            *action = Some(UserCtxAction::Ctcp(nick.clone(), "TIME"));
        }
        if ui.button("Version").clicked() {
            *action = Some(UserCtxAction::Ctcp(nick.clone(), "VERSION"));
        }
    });
}

/// The right-click menu for a `#`/`&`-channel mention found in a transcript
/// message's own text (see `oxchat_core::format::channel_mentions`) — a
/// single "Join Channel" item, deferred into `join` the same way
/// [`nick_transcript_menu`] defers its own actions, so callers apply it
/// after the transcript's own borrow of `self` ends.
pub(super) fn channel_transcript_menu(ui: &mut egui::Ui, channel: &str, join: &mut Option<String>) {
    if ui.button(format!("Join {channel}")).clicked() {
        *join = Some(channel.to_string());
    }
}

/// The WHOIS/WHOWAS/WHO result panels — rendered only in the tab that sent
/// the query (`ServerSession::who_target`), so the answer shows where it
/// was asked instead of always in the Server tab. Shared by the Server,
/// Channel and Private tab bodies, which each call it with their own `tab`
/// identity; it renders nothing when that doesn't match `who_target`.
pub(super) fn who_whois_panels(app: &mut IrcApp, ui: &mut egui::Ui, si: usize, tab: Tab) {
    let Some(s) = app.sessions.get(si) else {
        return;
    };
    if s.who_target != Some(tab) {
        return;
    }

    if let Some(w) = &app.sessions[si].last_whois {
        let dismissed = crate::tabs::panels::whois_info_panel(
            ui,
            "Whois",
            w,
            crate::fonts::resolved_bold_family(ui).as_ref(),
        );
        if dismissed {
            app.sessions[si].last_whois = None;
        }
        ui.separator();
    }

    if let Some(w) = &app.sessions[si].last_whowas {
        let dismissed = crate::tabs::panels::whois_info_panel(
            ui,
            "Whowas",
            w,
            crate::fonts::resolved_bold_family(ui).as_ref(),
        );
        if dismissed {
            app.sessions[si].last_whowas = None;
        }
        ui.separator();
    }

    let s = &app.sessions[si];
    if !s.who_rows.is_empty() {
        let title = if s.who_dropped == 0 {
            format!("WHO ({} users)", s.who_rows.len())
        } else {
            format!(
                "WHO ({} users, first {} shown)",
                s.who_rows.len() + s.who_dropped,
                s.who_rows.len()
            )
        };
        let columns = [
            ("Nick", table_column(110.0, 50.0)),
            ("User@Host", table_column(220.0, 60.0)),
            ("Server", table_column(150.0, 50.0)),
            ("Flags", table_column(50.0, 30.0)),
            (
                "Real name",
                egui_extras::Column::remainder().at_least(60.0).clip(true),
            ),
        ];
        // All frame-constant, hoisted out of the row closure.
        let bold = crate::fonts::resolved_bold_family(ui);
        let font_id = egui::TextStyle::Body.resolve(ui.style());
        let dark = ui.visuals().dark_mode;
        let base = ui.visuals().text_color();
        let mono = |ui: &mut egui::Ui, text: &str| {
            ui.add(egui::Label::new(egui::RichText::new(text).monospace()).truncate());
        };
        let rows = &s.who_rows;
        let dismiss = dismissible_table(
            ui,
            title,
            "who_table",
            160.0,
            &columns,
            rows.len(),
            |i, row| {
                let e = &rows[i];
                row.col(|ui| mono(ui, &e.nick));
                row.col(|ui| mono(ui, &format!("{}@{}", e.user, e.host)));
                row.col(|ui| mono(ui, &e.server));
                row.col(|ui| mono(ui, &e.flags));
                row.col(|ui| {
                    let mut job = egui::text::LayoutJob::default();
                    crate::render::transcript::append_mirc_formatted(
                        &mut job,
                        &e.realname,
                        &font_id,
                        bold.as_ref(),
                        base,
                        dark,
                        false,
                    );
                    ui.add(egui::Label::new(job).truncate());
                });
            },
        );
        if dismiss {
            app.sessions[si].who_rows.clear();
            app.sessions[si].who_dropped = 0;
        }
    }
}

#[cfg(test)]
mod tests {

    #[test]
    fn selectable_row_height_matches_what_egui_actually_lays_out() {
        // `ScrollArea::show_rows` wants a row height WITHOUT trailing spacing and
        // adds `item_spacing.y` itself for the pitch it indexes scroll offset
        // against — double-counting that spacing would index a taller pitch than
        // the rows actually drawn, invisible in a short list, obvious in a long
        // one (exactly what virtualization exists for).
        use eframe::egui;
        let measured_pitch = std::cell::Cell::new(0.0_f32);
        let predicted_height = std::cell::Cell::new(0.0_f32);
        let item_spacing_y = std::cell::Cell::new(0.0_f32);
        egui::__run_test_ui(|ui| {
            crate::theme::apply(
                ui.ctx(),
                crate::theme::Variant::Dark,
                crate::theme::AccentMode::Brand,
                13.0,
                12.0,
            );
            // `__run_test_ui` builds its `Ui` before `apply` runs.
            ui.style_mut().spacing = ui.ctx().global_style().spacing.clone();
            predicted_height.set(crate::tabs::selectable_row_height(ui));
            item_spacing_y.set(ui.spacing().item_spacing.y);
            let a = crate::theme::selectable(ui, false, "nick_one");
            let b = crate::theme::selectable(ui, false, "nick_two");
            measured_pitch.set(b.rect.top() - a.rect.top());
        });
        let (pitch, height, spacing) = (
            measured_pitch.get(),
            predicted_height.get(),
            item_spacing_y.get(),
        );
        assert!(
            (pitch - (height + spacing)).abs() < 0.5,
            "row height {height} + item_spacing {spacing} disagrees with the \
         laid-out row pitch {pitch} — show_rows would drift"
        );
    }
}
