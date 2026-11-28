//! Modern navigation (the default): a permanent network rail (one tile per
//! session, plus app-level destinations and the hamburger menu) and a
//! resizable channel column scoped to whichever network owns the active tab.
//!
//! The rail is always shown — it *is* the informative "collapsed" state,
//! richer than Classic's 26px dot strip — and `UiState::sidebar_open`
//! toggles only the channel column beside it. The column is also dropped,
//! regardless of `sidebar_open`, whenever the active tab is app-level
//! (`model::tab_is_app_level` — Transfers, XDCC Browser): those span every
//! network, so there is no network for the column to scope itself to (see
//! [`super::ui_navigation`]).

use eframe::egui;
use oxchat_core::app::helpers::*;
use oxchat_core::app::*;
use oxchat_core::format::{nick_color, NICK_COLORS_DARK, NICK_COLORS_LIGHT};
use oxchat_core::ids::{ChannelId, SessionId};
use oxchat_core::model::*;

use super::shared::*;
use crate::helpers::cached_id;
use crate::theme::{self, RailGlyph, SidebarBadge};

/// The network rail's panel width: a 56pt column for the tiles plus the 1pt
/// separator line, which egui reserves inside the panel since 0.36 (any
/// less and the tiles sit half a pixel off the grid, and the active marker
/// bar in the left gutter is clipped).
pub(crate) const RAIL_PANEL_WIDTH: f32 = 57.0;

/// The single uppercase character a network tile's monogram shows: the
/// first alphanumeric character of `label`, so a name like "irc.libera.chat"
/// or "#1 Network" still yields a letter/digit rather than punctuation.
///
/// One character, not two: the tile paints it large enough to read at a
/// glance from across the rail (see [`theme::rail_tile`], which sizes a
/// lone initial at more than half the tile), and two letters at that size
/// would not fit. Networks whose names share a first letter are told apart
/// by their tint instead — see [`session_tints`].
fn initials(label: &str) -> String {
    label
        .chars()
        .find(|c| c.is_alphanumeric())
        .or_else(|| label.chars().next())
        .map(|c| c.to_uppercase().to_string())
        .unwrap_or_default()
}

/// One tint per session, indexed by session index — every session the rail
/// actually draws a tile for gets a color, and no two of them get the same
/// one while the palette has slots to spare.
///
/// The starting point is the same stable per-name hash the transcript uses
/// for nicks (`nick_color`), so a given network keeps its color across
/// runs. Where two names happen to hash to the same slot, later sessions
/// probe forward to the next free one: the rail's whole job is telling
/// networks apart at a glance, and two identically-tinted tiles carrying
/// the same initial would be indistinguishable. Only once every slot is
/// taken (more than 12 networks at once) do collisions resume.
///
/// Sessions with no tabs get an entry — the result is indexed by session
/// index, so it has to stay aligned with `app.sessions` — but claim no
/// slot, since the rail skips them (`has_tabs`) and a hidden tile must not
/// push a visible one off its own color.
fn session_tints(app: &IrcApp, pal: theme::Palette) -> Vec<egui::Color32> {
    let palette = if pal.dark {
        NICK_COLORS_DARK
    } else {
        NICK_COLORS_LIGHT
    };
    let rgb = |i: usize| {
        let (r, g, b) = palette[i];
        egui::Color32::from_rgb(r, g, b)
    };
    let mut taken = vec![false; palette.len()];
    let mut out = Vec::with_capacity(app.sessions.len());
    for si in 0..app.sessions.len() {
        let wanted = theme::c32(nick_color(app.session_label(si), pal.dark));
        let start = (0..palette.len()).find(|&i| rgb(i) == wanted).unwrap_or(0);
        if !has_tabs(&app.sessions[si]) {
            out.push(rgb(start));
            continue;
        }
        let slot = (0..palette.len())
            .map(|step| (start + step) % palette.len())
            .find(|&i| !taken[i])
            .unwrap_or(start);
        taken[slot] = true;
        out.push(rgb(slot));
    }
    out
}

cached_id! {
    fn session_tints_id() => "0xchat_rail_session_tints";
}

/// A cheap fingerprint of everything [`session_tints`] depends on —
/// session identities (order and label) and light/dark — compared each
/// frame instead of recomputing to check. Hashes each label's bytes
/// directly rather than collecting them into an owned `Vec<String>` first,
/// so checking costs no allocation at all.
fn tints_fingerprint(app: &IrcApp, dark: bool) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    dark.hash(&mut h);
    for si in 0..app.sessions.len() {
        app.session_label(si).hash(&mut h);
    }
    h.finish()
}

/// [`session_tints`], recomputed only when [`tints_fingerprint`] changes —
/// not on every frame the rail draws. The O(sessions × palette size)
/// hash-and-probe underneath only actually needs to run when a session is
/// added/removed/renamed or the theme's light/dark flips.
fn cached_session_tints(ui: &egui::Ui, app: &IrcApp, pal: theme::Palette) -> Vec<egui::Color32> {
    let fp = tints_fingerprint(app, pal.dark);
    let mut cached = ui
        .data(|d| d.get_temp::<(u64, Vec<egui::Color32>)>(session_tints_id()))
        .filter(|(cached_fp, _)| *cached_fp == fp);
    if cached.is_none() {
        let fresh = (fp, session_tints(app, pal));
        ui.data_mut(|d| d.insert_temp(session_tints_id(), fresh.clone()));
        cached = Some(fresh);
    }
    cached.expect("just populated above on a miss").1
}

pub trait Rail {
    fn ui_network_rail(&mut self, ui: &mut egui::Ui);
    fn ui_channel_column(&mut self, ui: &mut egui::Ui);
}

impl Rail for IrcApp {
    /// The permanent 56px network rail: one tile per session, a "+" to add
    /// a network, app-level Transfers/XDCC destinations, and the hamburger
    /// menu tile (Identity/Networks/Settings).
    fn ui_network_rail(&mut self, ui: &mut egui::Ui) {
        let pal = theme::pal(ui);
        let mut activate: Option<Tab> = None;
        let mut ctx_action: Option<TabContext> = None;
        let mut opens = DialogOpens::default();
        let tints = cached_session_tints(ui, self, pal);

        // Pinned footer: the hamburger menu tile, always at the very bottom
        // regardless of how long the network list below grows. Shown
        // FIRST, before the scroll area — a `Panel::show`
        // reserves its strip out of whatever `ui` still has available at
        // the point it's called, so it must claim the bottom before the
        // scroll area below claims everything that's left.
        egui::Panel::bottom("rail_account")
            .frame(egui::Frame::new().inner_margin(egui::Margin::symmetric(0, 8)))
            .show_separator_line(false)
            .show(ui, |ui| {
                theme::hairline(ui, pal);
                ui.add_space(6.0);
                ui.vertical_centered(|ui| {
                    let resp = theme::rail_tile(
                        ui,
                        pal,
                        RailGlyph::Menu,
                        pal.raised,
                        None,
                        SidebarBadge::None,
                        self.ui.identity_open || self.ui.networks_open || self.ui.prefs_open,
                    )
                    .on_hover_text("Menu");
                    app_menu(
                        &resp,
                        ui.make_persistent_id("rail_account_menu"),
                        egui::RectAlign::TOP_START,
                        pal,
                        true,
                        &mut opens,
                    );
                });
            });

        ui.add_space(6.0);
        egui::ScrollArea::vertical()
            .id_salt("network_rail_scroll")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.vertical_centered(|ui| {
                    // Indexed rather than iterated: the body also calls
                    // `self.session_label`/`self.unread_for`, which borrow
                    // all of `self`, so an iterator over `self.sessions`
                    // would still be live across them.
                    #[allow(clippy::needless_range_loop)]
                    for si in 0..self.sessions.len() {
                        let s = &self.sessions[si];
                        if !has_tabs(s) {
                            continue;
                        }
                        let tint = tints[si];
                        let ring = s.connected.then(|| theme::connection_dot_color(pal, true));
                        let (mentioned, unread) = session_activity(s);
                        let badge = if mentioned {
                            SidebarBadge::Dot(pal.danger)
                        } else if unread {
                            SidebarBadge::Any
                        } else {
                            SidebarBadge::None
                        };
                        let active = tab_session(&self.ui.active) == Some(s.id);
                        let resp = theme::rail_tile(
                            ui,
                            pal,
                            RailGlyph::Initials(&initials(self.session_label(si))),
                            tint,
                            ring,
                            badge,
                            active,
                        )
                        .on_hover_text(self.session_label(si));
                        if resp.clicked() {
                            activate = Some(Tab::Server(s.id));
                        }
                        // Middle-click/"Close" — the same affordance the
                        // Classic sidebar's server row has.
                        close_on_middle_or_menu(&resp, TabContext::Server(s.id), &mut ctx_action);
                        ui.add_space(6.0);
                    }

                    let add_resp = theme::rail_tile(
                        ui,
                        pal,
                        RailGlyph::AddServer,
                        pal.surface,
                        None,
                        SidebarBadge::None,
                        false,
                    )
                    .on_hover_text("Networks");
                    if add_resp.clicked() {
                        opens.networks = true;
                    }
                    ui.add_space(10.0);
                    theme::hairline(ui, pal);
                    ui.add_space(10.0);

                    let dcc_unread = self.unread_for(&Tab::Dcc);
                    let transfers_resp = theme::rail_tile(
                        ui,
                        pal,
                        RailGlyph::Download,
                        pal.surface,
                        None,
                        SidebarBadge::Count(dcc_unread),
                        self.ui.active == Tab::Dcc,
                    )
                    .on_hover_text("Transfers");
                    if transfers_resp.clicked() {
                        activate = Some(Tab::Dcc);
                    }
                    // Middle-click/"Close" — the same affordance the
                    // Classic sidebar's equivalent row has.
                    close_on_middle_or_menu(&transfers_resp, TabContext::Dcc, &mut ctx_action);
                    ui.add_space(6.0);

                    let xdcc_resp = theme::rail_tile(
                        ui,
                        pal,
                        RailGlyph::Xdcc,
                        pal.surface,
                        None,
                        SidebarBadge::None,
                        self.ui.active == Tab::XdccBrowser,
                    )
                    .on_hover_text("XDCC Browser");
                    if xdcc_resp.clicked() {
                        activate = Some(Tab::XdccBrowser);
                    }
                    close_on_middle_or_menu(&xdcc_resp, TabContext::XdccBrowser, &mut ctx_action);
                });
            });

        apply_nav_actions(self, activate, ctx_action);
        apply_dialog_opens(self, opens);
    }

    /// The resizable channel column: whichever network owns the active tab
    /// (falling back to the first session with anything to show), in
    /// SERVER / CHANNELS / DIRECT groups — the network's own views (server
    /// log, channel list, MOTD) lead, since they're what a freshly
    /// connected network has before any channel is joined. Same
    /// `activate_tab`/`apply_tab_context` click/right-click semantics the
    /// old sidebar tree used, just scoped to one network at a time instead
    /// of listing every network's channels in one flat list. Filtering
    /// lives in the command palette, not in a field of its own here.
    fn ui_channel_column(&mut self, ui: &mut egui::Ui) {
        let pal = theme::pal(ui);
        // A DCC chat carries its own session index (it isn't one of the
        // session's own tabs, but it *is* listed under that session's
        // DIRECT group), so resolve it rather than letting it fall through
        // to the first-session fallback — which would scroll the column
        // away from the very row that was just clicked.
        let dcc_sid = match self.ui.active {
            Tab::DccChat(id) => self
                .dcc
                .chat_index(id)
                .map(|idx| self.dcc.chats[idx].session),
            _ => None,
        };
        let sid = tab_session(&self.ui.active).or(dcc_sid);
        let Some(si) = sid
            .and_then(|sid| self.session_index(sid))
            .or_else(|| (0..self.sessions.len()).find(|&i| has_tabs(&self.sessions[i])))
        else {
            ui.vertical_centered(|ui| {
                ui.add_space(24.0);
                ui.weak("No network selected");
            });
            return;
        };

        let mut activate: Option<Tab> = None;
        let mut ctx_action: Option<TabContext> = None;
        let mut rejoin: Option<(SessionId, ChannelId)> = None;

        ui.add_space(8.0);
        ui.horizontal(|ui| {
            ui.add_space(4.0);
            let dot_color = theme::connection_dot_color(pal, self.sessions[si].connected);
            theme::dot(ui, dot_color);
            ui.strong(self.session_label(si));
        });
        ui.add_space(4.0);
        theme::hairline(ui, pal);

        let s = &self.sessions[si];
        let sid = s.id;
        let has_channels = !s.channels.is_empty();
        let has_dms = !s.dms.is_empty() || self.dcc.chats.iter().any(|c| c.session == sid);

        egui::ScrollArea::vertical()
            .id_salt("channel_column_scroll")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                // The network's own views first: on a network with nothing
                // joined yet, the server log *is* the column's content, and
                // the channel list is how you get from there to a channel.
                theme::caption(ui, pal, "Server");
                let tab = Tab::Server(sid);
                // A coloured dot, not `self.unread_for(&tab)`'s raw count —
                // same badge the Classic sidebar's server row paints
                // (`activity_badge(s.activity, pal)`), so the two shells
                // agree on what the indicator means: text activity, not
                // joins/parts, which a plain unread count doesn't
                // distinguish.
                nav_row(
                    ui,
                    pal,
                    0,
                    None,
                    "Server log",
                    activity_badge(s.activity, pal),
                    self.ui.active == tab,
                    tab,
                    TabContext::Server(sid),
                    &mut activate,
                    &mut ctx_action,
                );
                // Channel list / MOTD rows share the depth-0 group with
                // "Server log" above; channels and DMs/DCC-chats get their
                // own captions, so they're called separately per group.
                channel_list_and_motd_rows(self, si, 0, pal, ui, &mut activate, &mut ctx_action);
                ui.add_space(6.0);

                if has_channels {
                    theme::caption(ui, pal, "Channels");
                    channel_rows(
                        self,
                        si,
                        0,
                        pal,
                        ui,
                        &mut activate,
                        &mut ctx_action,
                        &mut rejoin,
                    );
                    ui.add_space(6.0);
                }

                if has_dms {
                    theme::caption(ui, pal, "Direct");
                    dm_and_dcc_rows(self, si, 0, pal, ui, &mut activate, &mut ctx_action);
                    ui.add_space(6.0);
                }
            });

        apply_nav_actions(self, activate, ctx_action);
        apply_rejoin_action(self, rejoin);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::{AccentMode, Variant};
    use oxchat_core::conn::Identity;
    use oxchat_core::session::ServerSession;

    /// Push a session the rail will actually draw a tile for — `connected`
    /// is what makes `has_tabs` true, and only sessions with tiles claim a
    /// tint slot.
    fn session(app: &mut IrcApp, name: &str, host: &str) {
        let id = app.alloc_session_id();
        app.sessions.push(ServerSession::new(
            id,
            name.into(),
            host.into(),
            "6667".into(),
            false,
            Identity {
                nick: "tester".into(),
                username: "tester".into(),
                realname: "T".into(),
                password: String::new(),
                account: String::new(),
            },
            false,
        ));
        app.sessions.last_mut().expect("just pushed").connected = true;
    }

    /// A network tile shows exactly one character, so `rail_tile` can paint
    /// it at better than half the tile's height. Punctuation at the front of
    /// a name (a bare `irc.example.org` is the default label when a saved
    /// server has no name) must not be what gets picked.
    #[test]
    fn a_tile_monogram_is_one_alphanumeric_character() {
        assert_eq!(initials("Libera.Chat"), "L");
        assert_eq!(initials("irc.example.org"), "I");
        assert_eq!(initials("efnet"), "E");
        // Leading punctuation/whitespace is skipped rather than shown.
        assert_eq!(initials("  ~quakenet"), "Q");
        assert_eq!(initials("2600net"), "2");
        // Nothing alphanumeric at all: fall back to the first character
        // rather than painting an empty tile.
        assert_eq!(initials("!!!"), "!");
        assert_eq!(initials(""), "");
    }

    /// Every network gets its own tint while the palette has slots left —
    /// including networks whose names happen to hash to the same slot,
    /// which is the case the plain `nick_color` hash cannot handle. Two
    /// same-colored tiles carrying the same initial would be two
    /// indistinguishable tiles.
    #[test]
    fn every_session_gets_a_distinct_tint() {
        let pal = crate::theme::palette(Variant::Dark, AccentMode::Brand);
        let mut app = IrcApp::for_test();
        for i in 0..8 {
            session(&mut app, &format!("net{i}"), &format!("irc{i}.test"));
        }
        let tints = session_tints(&app, pal);
        assert_eq!(tints.len(), app.sessions.len());
        let mut seen = tints.clone();
        seen.sort_by_key(|c| c.to_array());
        seen.dedup();
        assert_eq!(
            seen.len(),
            tints.len(),
            "two networks share a tint with palette slots still free"
        );
    }

    /// The tint is still derived from the name, not the position, so a
    /// network keeps its color as long as the set of networks around it
    /// doesn't force a probe.
    #[test]
    fn a_lone_sessions_tint_matches_its_name_hash() {
        let pal = crate::theme::palette(Variant::Dark, AccentMode::Brand);
        let mut app = IrcApp::for_test();
        app.sessions.clear();
        session(&mut app, "Libera.Chat", "irc.libera.chat");
        let tints = session_tints(&app, pal);
        assert_eq!(
            tints[0],
            theme::c32(nick_color(app.session_label(0), pal.dark))
        );
    }

    /// A session the rail doesn't draw (nothing connected, nothing joined,
    /// not even a log line) must not consume the color a visible network
    /// would otherwise have had.
    #[test]
    fn an_untabbed_session_claims_no_tint_slot() {
        let pal = crate::theme::palette(Variant::Dark, AccentMode::Brand);
        let mut app = IrcApp::for_test();
        app.sessions.clear();
        // Two names that hash to the same palette slot, the first of them
        // on a session with nothing to show.
        let mut pair = None;
        'outer: for a in 0..60 {
            for b in (a + 1)..60 {
                let (na, nb) = (format!("net{a}"), format!("net{b}"));
                if nick_color(&na, pal.dark) == nick_color(&nb, pal.dark) {
                    pair = Some((na, nb));
                    break 'outer;
                }
            }
        }
        let (hidden, shown) = pair.expect("two names sharing a palette slot");
        session(&mut app, &hidden, "irc.a.test");
        app.sessions[0].connected = false; // no tabs: no tile, no slot
        session(&mut app, &shown, "irc.b.test");
        assert!(!has_tabs(&app.sessions[0]));

        let tints = session_tints(&app, pal);
        assert_eq!(
            tints[1],
            theme::c32(nick_color(app.session_label(1), pal.dark)),
            "a tile-less session pushed a visible network off its own color"
        );
    }

    /// More networks than the palette has slots must still produce one tint
    /// per session rather than running out and panicking.
    #[test]
    fn more_sessions_than_palette_slots_still_all_get_a_tint() {
        let pal = crate::theme::palette(Variant::Light, AccentMode::Brand);
        let mut app = IrcApp::for_test();
        for i in 0..40 {
            session(&mut app, &format!("net{i}"), &format!("irc{i}.test"));
        }
        assert_eq!(session_tints(&app, pal).len(), app.sessions.len());
    }

    use crate::test_support::*;

    /// A headless sidebar with real default fonts — empty fonts give rows
    /// zero-size rects that a click can never land on.
    fn sidebar_ctx(app: &mut IrcApp) -> (eframe::egui::Context, eframe::egui::Rect) {
        let ctx = test_ctx();
        let mut bar = eframe::egui::Rect::NOTHING;
        let _ = ctx.test_frame(screen_input(800.0, 600.0), |ui| {
            eframe::egui::Panel::left("sidebar_test")
                .exact_size(220.0)
                .show(ui, |ui| {
                    let inner = ui.scope(|ui| {
                        app.ui_channel_column(ui);
                    });
                    bar = inner.response.rect;
                });
        });
        (ctx, bar)
    }

    /// Sweep top-to-bottom with a (non-destructive) left click at each `y` until
    /// `found(app)` is true. Locates a row before right-clicking it, so a test
    /// never risks closing the wrong row first.
    fn find_row_y(
        app: &mut IrcApp,
        ctx: &eframe::egui::Context,
        bar: eframe::egui::Rect,
        x: f32,
        found: impl Fn(&IrcApp) -> bool,
    ) -> f32 {
        let mut y = bar.min.y + 1.0;
        while y < bar.max.y {
            sidebar_frame(app, ctx, click_at(eframe::egui::pos2(x, y)));
            if found(app) {
                return y;
            }
            y += 2.0;
        }
        panic!("target row was never clicked while sweeping the sidebar");
    }

    #[test]
    fn closing_server_row_from_sidebar_removes_session() {
        let mut app = IrcApp::for_test();
        app.sessions[0].connected = true;
        // `for_test()` defaults `active` to session_tab(0) already — start
        // elsewhere so `find_row_y` requires a real click, not a trivial match.
        app.ui.active = Tab::Connect;
        let (ctx, bar) = sidebar_ctx(&mut app);
        let x = bar.min.x + 30.0;
        let y = find_row_y(&mut app, &ctx, bar, x, |app| {
            app.ui.active == app.session_tab(0)
        });
        let closed =
            close_row_via_context_menu(&mut app, &ctx, x, y, |app| app.sessions.is_empty());
        assert!(closed, "the Server row's Close menu item was never clicked");
        assert!(app.sessions.is_empty());
        assert!(matches!(app.ui.active, Tab::Connect));
    }

    #[test]
    fn closing_first_of_two_channel_rows_parts_and_keeps_the_other() {
        let mut app = IrcApp::for_test();
        let (_tx, rx) = std::sync::mpsc::channel();
        let (cmd_tx, cmd_rx) = std::sync::mpsc::channel();
        app.sessions[0].conn = Some(oxchat_core::conn::Connection::from_channels(rx, cmd_tx));
        app.ensure_channel("#a", "tester");
        app.ensure_channel("#b", "tester");
        let (ctx, bar) = sidebar_ctx(&mut app);
        let x = bar.min.x + 30.0;
        let y = find_row_y(&mut app, &ctx, bar, x, |app| {
            app.ui.active == app.channel_tab(0, 0)
        });
        let closed = close_row_via_context_menu(&mut app, &ctx, x, y, |app| {
            app.sessions[0].channels.len() == 1
        });
        assert!(
            closed,
            "the #a channel row's Close menu item was never clicked"
        );
        assert_eq!(app.sessions[0].channels.len(), 1);
        assert_eq!(app.sessions[0].channels[0].name, "#b");
        let sent: Vec<_> = cmd_rx.try_iter().collect();
        assert!(
            sent.iter().any(|c| matches!(
                c,
                oxchat_core::conn::Command::Send(raw) if raw == "PART #a\r\n"
            )),
            "expected PART #a on the wire, got: {sent:?}"
        );
    }

    #[test]
    fn closing_first_of_two_dm_rows_keeps_the_other() {
        let mut app = IrcApp::for_test();
        app.ensure_dm("alice");
        app.ensure_dm("bob");
        let (ctx, bar) = sidebar_ctx(&mut app);
        let x = bar.min.x + 30.0;
        let y = find_row_y(&mut app, &ctx, bar, x, |app| {
            app.ui.active == app.private_tab(0, 0)
        });
        let closed =
            close_row_via_context_menu(&mut app, &ctx, x, y, |app| app.sessions[0].dms.len() == 1);
        assert!(closed, "alice's DM row Close menu item was never clicked");
        assert_eq!(app.sessions[0].dms.len(), 1);
        assert_eq!(app.sessions[0].dms[0].nick, "bob");
        assert!(app.ui.active == app.private_tab(0, 0));
    }

    #[test]
    fn sidebar_lists_every_open_window_in_tree_order() {
        let mut app = IrcApp::for_test();
        app.ensure_channel("#a", "tester");
        app.ensure_channel("#b", "tester");
        app.ensure_dm("alice");
        wire_conn(&mut app);
        app.run_slash_command("dcc chat bob");

        // __run_test_ui requires `Fn`, not `FnMut`, hence the RefCell.
        let app_cell = std::cell::RefCell::new(app);
        eframe::egui::__run_test_ui(|ui| {
            app_cell.borrow_mut().ui_channel_column(ui);
        });
        let app = app_cell.into_inner();

        // tab_entries() is layout-independent and drives both the sidebar and
        // the Window menu, so it's a reliable proxy for tree order without
        // depending on pixel rects. `Tab` has no `Debug` impl, hence no assert_eq!.
        let tabs: Vec<Tab> = app.tab_entries().into_iter().map(|(t, _)| t).collect();
        let expected = vec![
            Tab::Connect,
            app.channel_tab(0, 0),
            app.channel_tab(0, 1),
            app.private_tab(0, 0),
            app.dcc_chat_tab(0),
        ];
        assert!(
            tabs == expected,
            "unexpected tab order: {} entries",
            tabs.len()
        );
    }

    #[test]
    fn sidebar_row_click_activates_the_tab() {
        let mut app = IrcApp::for_test();
        app.ensure_channel("#a", "tester");
        app.ensure_channel("#b", "tester");
        // `ensure_channel` leaves `active` on the last-created channel.
        app.ui.active = Tab::Connect;
        let (ctx, bar) = sidebar_ctx(&mut app);
        let x = bar.min.x + 30.0;
        find_row_y(&mut app, &ctx, bar, x, |app| {
            app.ui.active == app.channel_tab(0, 1)
        });
        assert!(app.ui.active == app.channel_tab(0, 1));
    }

    #[test]
    fn right_click_channel_row_menu_parts_channel() {
        let mut app = IrcApp::for_test();
        let cmd_rx = wire_conn(&mut app);
        app.ensure_channel("#a", "tester");
        // `ensure_channel` switches `active` to the new channel — start
        // elsewhere so `find_row_y` requires a real click, not a trivial match.
        app.ui.active = Tab::Connect;
        let (ctx, bar) = sidebar_ctx(&mut app);
        let x = bar.min.x + 30.0;
        let y = find_row_y(&mut app, &ctx, bar, x, |app| {
            app.ui.active == app.channel_tab(0, 0)
        });
        let parted = close_row_via_context_menu(&mut app, &ctx, x, y, |app| {
            app.sessions[0].channels.is_empty()
        });
        assert!(
            parted,
            "the channel row context menu never closed the channel"
        );
        let sent: Vec<_> = cmd_rx.try_iter().collect();
        assert!(
            sent.iter().any(|c| matches!(
                c,
                oxchat_core::conn::Command::Send(raw) if raw == "PART #a\r\n"
            )),
            "expected PART #a on the wire, got: {sent:?}"
        );
    }

    /// Choosing "Rejoin" (below "Close" and a separator) re-sends PART then JOIN
    /// without closing the tab, unlike "Close" which parts and removes it. The
    /// sweep for its click offset starts clearly past "Close"'s own known one
    /// (`+15`, a single button tall), so it can never land on "Close" by mistake.
    #[test]
    fn rejoin_channel_row_menu_resyncs_without_closing_the_tab() {
        let mut app = IrcApp::for_test();
        let cmd_rx = wire_conn(&mut app);
        app.ensure_channel("#a", "tester");
        // `ensure_channel` switches `active` to the new channel — start
        // elsewhere so `find_row_y` requires a real click, not a trivial match.
        app.ui.active = Tab::Connect;
        let (ctx, bar) = sidebar_ctx(&mut app);
        let x = bar.min.x + 30.0;
        let y = find_row_y(&mut app, &ctx, bar, x, |app| {
            app.ui.active == app.channel_tab(0, 0)
        });

        let click_y = y + 9.0; // ~row's vertical center (row height is 20px)
        sidebar_frame(
            &mut app,
            &ctx,
            right_click_at(eframe::egui::pos2(x, click_y)),
        );
        sidebar_frame(&mut app, &ctx, Vec::new()); // let the menu's sizing pass finish
        let mut rejoin_sent: Vec<oxchat_core::conn::Command> = Vec::new();
        for step in 0..20 {
            let attempt_y = click_y + 40.0 + step as f32 * 4.0;
            sidebar_frame(
                &mut app,
                &ctx,
                click_at(eframe::egui::pos2(x + 15.0, attempt_y)),
            );
            let sent: Vec<_> = cmd_rx.try_iter().collect();
            if sent.iter().any(|c| {
                matches!(
                    c,
                    oxchat_core::conn::Command::Send(raw) if raw == "JOIN #a\r\n"
                )
            }) {
                rejoin_sent = sent;
                break;
            }
        }
        assert!(
            !rejoin_sent.is_empty(),
            "right-clicking the channel row and choosing Rejoin never re-sent JOIN #a"
        );
        assert!(
            rejoin_sent.iter().any(|c| matches!(
                c,
                oxchat_core::conn::Command::Send(raw) if raw == "PART #a\r\n"
            )),
            "expected PART #a alongside the rejoin's JOIN #a, got: {rejoin_sent:?}"
        );
        assert_eq!(
            app.sessions[0].channels.len(),
            1,
            "the channel row's Rejoin item must not close the tab"
        );
        assert_eq!(app.sessions[0].channels[0].name, "#a");
    }

    /// Everything a rail tile paints has to survive its own clip rect: the
    /// unread badge (a small dot, centered 2px inside the tile's bottom-right
    /// corner) and the active marker bar out in the rail's left gutter both need
    /// a clip wide enough to actually show them.
    ///
    /// Asserted against the shapes egui actually emits, not against the
    /// constants, so any future change to either the badge or the clip has to
    /// keep them consistent.
    #[test]
    fn everything_a_rail_tile_paints_stays_inside_its_clip() {
        use crate::theme::{self, RailGlyph, SidebarBadge};
        let ctx = test_ctx();
        let pal = theme::palette(theme::Variant::Dark, theme::AccentMode::Brand);
        let mut tile_rect = eframe::egui::Rect::NOTHING;
        let output = ctx.test_frame(screen_input(800.0, 600.0), |ui| {
            eframe::egui::Panel::left("clip_test")
                .exact_size(crate::nav::modern::RAIL_PANEL_WIDTH)
                .show(ui, |ui| {
                    ui.vertical_centered(|ui| {
                        // Worst case for the badge: active (marker bar painted
                        // too) and carrying a high count.
                        tile_rect = theme::rail_tile(
                            ui,
                            pal,
                            RailGlyph::Initials("L"),
                            pal.accent,
                            Some(pal.success),
                            SidebarBadge::Count(42),
                            true,
                        )
                        .rect;
                    });
                });
        });

        // `rail_tile` paints through its own clip (`ui.painter_at`); everything
        // else in the frame is clipped to the whole panel instead, so anything
        // clipped to a box around the tile is the tile's.
        let tile_shapes: Vec<_> = output
            .shapes
            .iter()
            .filter(|c| c.clip_rect.contains_rect(tile_rect) && c.clip_rect.height() < 200.0)
            .collect();
        assert!(
            !tile_shapes.is_empty(),
            "found no shapes drawn through the tile's own clip rect"
        );

        let mut badges = 0;
        for clipped in &tile_shapes {
            if let eframe::egui::Shape::Circle(circle) = &clipped.shape {
                if circle.fill == pal.danger {
                    badges += 1;
                    assert!(
                        circle.radius <= 6.0,
                        "the unread badge is {}px across — too big for a tile corner",
                        circle.radius * 2.0
                    );
                }
            }
            let bounds = clipped.shape.visual_bounding_rect();
            if !bounds.is_finite() || bounds.is_negative() {
                continue; // nothing painted (e.g. an empty shape)
            }
            assert!(
                clipped.clip_rect.contains_rect(bounds),
                "a tile shape at {bounds:?} is cut off by its clip {:?}",
                clipped.clip_rect
            );
        }
        assert_eq!(badges, 1, "the unread badge was not painted");

        // The active marker bar lives outside the tile square entirely, in the
        // rail's left gutter.
        assert!(
            tile_shapes.iter().any(|c| {
                let b = c.shape.visual_bounding_rect();
                b.is_finite() && b.max.x <= tile_rect.left()
            }),
            "the active tile's left marker bar was clipped away"
        );

        let glyphs: usize = tile_shapes
            .iter()
            .filter_map(|c| match &c.shape {
                eframe::egui::Shape::Text(t) => Some(t.galley.job.text.chars().count()),
                _ => None,
            })
            .sum();
        assert_eq!(
            glyphs, 1,
            "a rail tile should paint only its monogram, not a badge count"
        );
    }

    #[test]
    fn clicking_a_session_tile_activates_its_server_tab() {
        let mut app = IrcApp::for_test();
        app.sessions[0].connected = true;
        app.ui.active = Tab::Connect;
        let ctx = test_ctx();
        rail_frame(&mut app, &ctx, Vec::new());
        // Sweep the tile column top to bottom rather than pinning one coordinate,
        // so a padding change can't quietly turn this into a test that clicks
        // empty space.
        let mut activated = false;
        for step in 0..60 {
            let y = 10.0 + step as f32 * 6.0;
            rail_frame(&mut app, &ctx, click_at(eframe::egui::pos2(28.0, y)));
            if app.ui.active == app.session_tab(0) {
                activated = true;
                break;
            }
        }
        assert!(
            activated,
            "clicking a session tile should activate its Server tab"
        );
    }

    #[test]
    fn clicking_the_add_network_tile_opens_the_networks_dialog() {
        let mut app = IrcApp::for_test();
        assert!(!app.ui.networks_open);
        let ctx = test_ctx();
        rail_frame(&mut app, &ctx, Vec::new());
        let mut opened = false;
        for step in 0..60 {
            let y = 10.0 + step as f32 * 6.0;
            rail_frame(&mut app, &ctx, click_at(eframe::egui::pos2(28.0, y)));
            if app.ui.networks_open {
                opened = true;
                break;
            }
        }
        assert!(
            opened,
            "clicking the \"+\" tile should open the Networks dialog"
        );
    }

    /// The hamburger tile is pinned to the bottom of the rail via its own
    /// `TopBottomPanel::bottom("rail_account")`, which must be shown BEFORE the
    /// scroll area above it — reversing that order leaves it with no reserved
    /// space at all: it still "renders" without panicking, but nothing there is
    /// actually clickable. A headless click-sweep is what catches that.
    #[test]
    fn clicking_the_account_tile_opens_its_menu() {
        let mut app = IrcApp::for_test();
        let ctx = test_ctx();
        rail_frame(&mut app, &ctx, Vec::new());
        let mut opened = false;
        for step in 0..40 {
            let y = 599.0 - step as f32 * 6.0;
            rail_frame(&mut app, &ctx, click_at(eframe::egui::pos2(28.0, y)));
            if eframe::egui::Popup::is_any_open(&ctx) {
                opened = true;
                break;
            }
        }
        assert!(
            opened,
            "clicking the hamburger tile (pinned to the rail's bottom edge) should open its menu"
        );
    }

    /// The column leads with the SERVER group (server log, channel list, MOTD)
    /// and only then lists channels — a freshly connected network with nothing
    /// joined has nothing else to show. The first row a top-down sweep can
    /// activate must be the server log, not a channel.
    #[test]
    fn channel_column_lists_the_server_group_above_channels() {
        let mut app = IrcApp::for_test();
        app.ensure_channel("#a", "tester");
        app.ensure_channel("#b", "tester");
        app.ui.active = Tab::Connect;
        let (ctx, bar) = sidebar_ctx(&mut app);
        let x = bar.min.x + 30.0;
        let mut y = bar.min.y + 1.0;
        while y < bar.max.y {
            sidebar_frame(&mut app, &ctx, click_at(eframe::egui::pos2(x, y)));
            if app.ui.active != Tab::Connect {
                break;
            }
            y += 2.0;
        }
        assert!(
            app.ui.active == app.session_tab(0),
            "the topmost clickable row should be the server log, not a channel"
        );
    }

    /// Transfers and the XDCC Browser draw painted icons, not "DL"/"XD"
    /// monograms — the tiles still have to be the same clickable destinations.
    #[test]
    fn clicking_the_transfers_and_xdcc_tiles_activates_their_tabs() {
        for target in [Tab::Dcc, Tab::XdccBrowser] {
            let mut app = IrcApp::for_test();
            app.ui.active = Tab::Connect;
            let ctx = test_ctx();
            rail_frame(&mut app, &ctx, Vec::new());
            let mut activated = false;
            for step in 0..60 {
                let y = 10.0 + step as f32 * 6.0;
                rail_frame(&mut app, &ctx, click_at(eframe::egui::pos2(28.0, y)));
                if app.ui.active == target {
                    activated = true;
                    break;
                }
            }
            assert!(
                activated,
                "a rail tile below the network list should activate its app-level tab"
            );
        }
    }
}
