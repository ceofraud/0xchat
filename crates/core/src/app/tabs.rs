//! Tab lifecycle, context actions, unread state and navigation.

use super::*;

impl IrcApp {
    /// Close a tab. Closing a Server tab also disconnects and removes that
    /// whole session (every tab attached to the server).
    pub fn close_tab(&mut self, tab: Tab) {
        // app-level DCC tabs have no session — handle before the session-index lookup
        match tab {
            Tab::DccChat(id) => {
                self.dcc.remove_chat(id);
                // no index to fix up: DccChatId either still names a chat
                // or it doesn't; active_tab_valid's per-tick check lands
                // ui.active on the fallback tab the moment it stops resolving
                if self.ui.active == tab {
                    self.ui.active = self.fallback_tab();
                }
                return;
            }
            Tab::Dcc => {
                self.ui.dcc_open = false;
                if self.ui.active == tab {
                    self.ui.active = self.fallback_tab();
                }
                return;
            }
            Tab::XdccBrowser => {
                self.ui.xdcc_open = false;
                if self.ui.active == tab {
                    self.ui.active = self.fallback_tab();
                }
                return;
            }
            _ => {}
        }
        let Some(sid) = tab_session(&tab) else {
            return;
        };
        let Some(si) = self.session_index(sid) else {
            return;
        };
        let remove_session = matches!(tab, Tab::Server(_));
        let (sessions, mut g) = self.global_mut();
        if si < sessions.len() {
            sessions[si].close_tab(tab, &mut g);
            // no index fixup needed: g.active holds ids, so it either
            // still names a surviving session/tab or active_tab_valid catches it
            if remove_session {
                sessions.remove(si);
            }
        }
    }

    /// Apply a right-click (context-menu) action on a sidebar row: "Close"
    /// on a server disconnects + removes the session, on a channel parts
    /// the channel, on a DM/channel-list/MOTD/DCC row just closes that tab.
    pub fn apply_tab_context(&mut self, ctx: TabContext) {
        match ctx {
            TabContext::Server(sid) => self.close_tab(Tab::Server(sid)),
            TabContext::Channel(sid, cid) => self.leave_channel_id(sid, cid),
            TabContext::Private(sid, did) => self.close_tab(Tab::Private(sid, did)),
            TabContext::ChannelList(sid) => self.close_tab(Tab::ChannelList(sid)),
            TabContext::Motd(sid) => self.close_tab(Tab::Motd(sid)),
            TabContext::Dcc => self.close_tab(Tab::Dcc),
            TabContext::DccChat(id) => self.close_tab(Tab::DccChat(id)),
            TabContext::XdccBrowser => self.close_tab(Tab::XdccBrowser),
        }
    }

    /// Apply a [`MenuAction`] picked from any menu — the in-window menu bar
    /// and the native macOS menu both dispatch through this one method
    /// rather than each hand-writing its own copy, which had let the two
    /// menus' dispatch drift out of sync in practice.
    pub fn apply_menu_action(&mut self, action: MenuAction) {
        match action {
            MenuAction::Connect => self.connect_active_server(),
            MenuAction::ConnectServer(i) => self.connect_to_server(i),
            MenuAction::ManageIdentity => self.open_identity_modal(),
            MenuAction::ManageServers => self.open_networks_modal(),
            MenuAction::SaveSettings => self.save_settings(),
            MenuAction::List => self.open_channel_list(),
            MenuAction::Dcc => {
                self.ui.dcc_open = true;
                self.activate_tab(Tab::Dcc);
            }
            MenuAction::XdccBrowser => {
                self.ui.xdcc_open = true;
                self.activate_tab(Tab::XdccBrowser);
            }
            MenuAction::Disconnect => self.disconnect(),
            MenuAction::About => self.ui.show_about = true,
            MenuAction::NickServ(action) => self.nickserv_menu(action),
        }
    }

    /// Apply an action picked from a user's right-click context menu (the
    /// nick list in a channel tab).
    pub fn apply_user_context(&mut self, si: usize, act: UserCtxAction) {
        match act {
            UserCtxAction::Notice(nick) => {
                // notices need free text — prefill /notice and focus it
                self.prefill_command(&format!("/notice {nick} "));
            }
            // the context menu only appears on the tab on screen, so
            // that's where the answer belongs too
            UserCtxAction::Who(nick) => {
                let origin = self.ui.active;
                self.query_who_or_whois(si, "WHO", &nick, origin);
            }
            UserCtxAction::Dm(nick) => {
                // open in this channel's own session, not necessarily the
                // app-wide active one
                let (sessions, mut g) = self.global_mut();
                if let Some(s) = sessions.get_mut(si) {
                    s.ensure_dm(&nick, &mut g, true);
                }
            }
            UserCtxAction::Whois(nick) => {
                let origin = self.ui.active;
                self.query_who_or_whois(si, "WHOIS", &nick, origin);
            }
            UserCtxAction::Ctcp(nick, kind) => {
                if let Some(s) = self.sessions.get_mut(si) {
                    // CTCP queries travel as \x01-framed PRIVMSGs; PING
                    // carries a timestamp argument
                    let payload = if kind.eq_ignore_ascii_case("PING") {
                        let ts = std::time::SystemTime::now()
                            .duration_since(std::time::UNIX_EPOCH)
                            .map_or(0, |d| d.as_secs());
                        format!("\u{1}PING {ts}\u{1}")
                    } else {
                        format!("\u{1}{kind}\u{1}")
                    };
                    s.send_line(format!("PRIVMSG {nick} :{payload}"));
                }
            }
            UserCtxAction::Op { channel, nick, add } => {
                if let Some(s) = self.sessions.get_mut(si) {
                    let sign = if add { '+' } else { '-' };
                    s.send_line(format!("MODE {channel} {sign}o {nick}"));
                }
            }
            UserCtxAction::Voice { channel, nick, add } => {
                if let Some(s) = self.sessions.get_mut(si) {
                    let sign = if add { '+' } else { '-' };
                    s.send_line(format!("MODE {channel} {sign}v {nick}"));
                }
            }
            UserCtxAction::Kick { channel, nick } => {
                if let Some(s) = self.sessions.get_mut(si) {
                    s.send_line(format!("KICK {channel} {nick}"));
                }
            }
            UserCtxAction::Ban { channel, nick } => {
                if let Some(s) = self.sessions.get_mut(si) {
                    // most servers expand the nick to its full host mask
                    s.send_line(format!("MODE {channel} +b {nick}!*@*"));
                }
            }
            UserCtxAction::Unban { channel, nick } => {
                if let Some(s) = self.sessions.get_mut(si) {
                    // remove every ban-list mask matching this nick, else
                    // fall back to the quick-ban form
                    let mut masks: Vec<String> = Vec::new();
                    if let Some(idx) = s.channels.iter().position(|c| s.ci_eq(&c.name, &channel)) {
                        for e in &s.channels[idx].bans {
                            if let Some(nick_part) = e.mask.split('!').next() {
                                if s.ci_eq(nick_part, &nick) {
                                    masks.push(e.mask.clone());
                                }
                            }
                        }
                    }
                    if masks.is_empty() {
                        masks.push(format!("{nick}!*@*"));
                    }
                    for m in masks {
                        s.send_line(format!("MODE {channel} -b {m}"));
                    }
                }
            }
        }
    }

    /// Send a fresh `WHO`/`WHOIS` query for `nick`, resetting whatever the
    /// previous query left behind, and remembering `origin` — the tab the
    /// context-menu click came from — as where to show the result.
    fn query_who_or_whois(&mut self, si: usize, verb: &str, nick: &str, origin: Tab) {
        if let Some(s) = self.sessions.get_mut(si) {
            s.whois_buf = None;
            s.last_whois = None;
            s.whowas_buf = None;
            s.last_whowas = None;
            s.who_rows.clear();
            s.who_dropped = 0;
            s.who_target = Some(s.normalize_who_target(origin));
            s.send_line(format!("{verb} {nick}"));
        }
    }

    /// The tab to land on after closing an app-level view tab: the first
    /// connected session's Server tab, else the Servers tab.
    pub fn fallback_tab(&self) -> Tab {
        self.sessions
            .iter()
            .find(|s| s.connected)
            .map_or(Tab::Connect, |s| Tab::Server(s.id))
    }

    /// Switch to `tab` and mark its transcript as read.
    pub fn activate_tab(&mut self, tab: Tab) {
        // Transfers/XDCC Browser are pinned in the sidebar footer but
        // gated on their own _open flag — activating must open them
        if tab == Tab::Dcc {
            self.ui.dcc_open = true;
        } else if tab == Tab::XdccBrowser {
            self.ui.xdcc_open = true;
        }
        self.ui.active = tab;
        // delegates to IrcApp::mark_read rather than reaching into the
        // session/DCC manager directly: that's also where the "New
        // messages" divider latches, and it must see this exact transition
        self.mark_read(&tab);
    }

    /// Mark the given tab's transcript as read (unread count resets to zero).
    pub fn mark_read(&mut self, tab: &Tab) {
        // latch the "New messages" divider boundary BEFORE marking
        // anything below: this is the only place that can still see tab's
        // true, pre-mark unread boundary. Every marking path (activate_tab,
        // tick's per-frame re-mark) goes through here. Skipped once already
        // latched for this tab, so tick's per-frame call doesn't overwrite
        // the boundary it just captured with "already read".
        if self.ui.unread_mark.as_ref().map(|(t, _)| t) != Some(tab) {
            self.ui.unread_mark = self.read_abs_for(tab).map(|abs| (*tab, abs));
        }
        if let Some(sid) = tab_session(tab) {
            if let Some(s) = self.session_mut(sid) {
                s.mark_read(tab);
            }
        }
        if let Tab::DccChat(id) = tab {
            self.dcc.mark_read(*id);
        }
    }

    /// The transcript a tab's own conversation holds, if any — `None` for
    /// a tab with no transcript (channel/pack browsers, Transfers, an id
    /// that no longer resolves). Shared by [`Self::unread_for`] and
    /// [`Self::read_abs_for`].
    pub fn transcript_for(&self, tab: &Tab) -> Option<&crate::transcript::Transcript> {
        match tab {
            Tab::Server(sid) => self.session(*sid).map(|s| &s.log),
            Tab::Channel(sid, cid) => self
                .session(*sid)
                .and_then(|s| s.channel_by_id(*cid))
                .map(|c| &c.transcript),
            Tab::Private(sid, did) => self
                .session(*sid)
                .and_then(|s| s.dm_by_id(*did))
                .map(|d| &d.transcript),
            Tab::DccChat(id) => self
                .dcc
                .chat_index(*id)
                .map(|idx| &self.dcc.chats[idx].transcript),
            Tab::Connect | Tab::ChannelList(_) | Tab::Motd(_) | Tab::Dcc | Tab::XdccBrowser => None,
        }
    }

    /// Unread transcript lines for a tab — drives the activity indicators.
    pub fn unread_for(&self, tab: &Tab) -> usize {
        match tab {
            // offers waiting plus transfers still moving
            Tab::Dcc => self.dcc.pending_offers.len() + self.active_transfer_count(),
            _ => self.transcript_for(tab).map_or(0, |t| t.unread()),
        }
    }

    /// The absolute read-cursor position (`Transcript::read_abs`) of
    /// `tab`'s own transcript, if any. Used to latch
    /// [`crate::app::UiState::unread_mark`] when the active tab changes.
    pub fn read_abs_for(&self, tab: &Tab) -> Option<u64> {
        self.transcript_for(tab).map(|t| t.read_abs())
    }

    /// How many DCC file transfers are still in flight — feeds the
    /// Transfers row's unread count.
    pub fn active_transfer_count(&self) -> usize {
        self.dcc
            .transfers
            .iter()
            .filter(|t| {
                matches!(
                    t.status,
                    DccTransferStatus::Waiting
                        | DccTransferStatus::Connecting
                        | DccTransferStatus::Active
                )
            })
            .count()
    }

    /// All open tabs in display order (sidebar + Window menu). With
    /// several sessions, channel/DM labels are prefixed with their
    /// server's name so two "#general" tabs stay distinguishable.
    pub fn tab_entries(&self) -> Vec<(Tab, String)> {
        let mut v = vec![(Tab::Connect, "Servers".to_string())];
        let multi = self.sessions.len() > 1;
        for si in 0..self.sessions.len() {
            let s = &self.sessions[si];
            let prefix = if multi {
                format!("{}: ", self.session_label(si))
            } else {
                String::new()
            };
            if s.connected || s.connecting {
                v.push((Tab::Server(s.id), self.session_label(si).to_string()));
            }
            if s.channel_list_open {
                v.push((Tab::ChannelList(s.id), format!("{prefix}Channel list")));
            }
            if s.motd_open {
                v.push((Tab::Motd(s.id), format!("{prefix}MOTD")));
            }
            for c in &s.channels {
                v.push((Tab::Channel(s.id, c.id), format!("{prefix}{}", c.name)));
            }
            for d in &s.dms {
                v.push((Tab::Private(s.id, d.id), format!("{prefix}@{}", d.nick)));
            }
        }
        if self.ui.dcc_open {
            v.push((Tab::Dcc, "DCC".to_string()));
        }
        if self.ui.xdcc_open {
            v.push((Tab::XdccBrowser, "XDCC Browser".to_string()));
        }
        for c in &self.dcc.chats {
            v.push((Tab::DccChat(c.id), format!("{} (Chat)", c.peer)));
        }
        v
    }
}
