//! Session/tab plumbing: resolving the active session, routing
//! connection events, opening/closing tabs, and the connect/reconnect/
//! rejoin lifecycle.

use super::*;
use std::time::{Duration, Instant};

/// Wall-clock budget for draining connection events in one tick. Cooperative:
/// a single expensive event can overrun it, it only stops the *next* one.
const EVENT_SLICE: Duration = Duration::from_millis(3);

/// Events drained per tick across all sessions, before the per-session cap.
const EVENTS_PER_TICK: usize = 384;

/// Ceiling on one session's share, so a single server cannot claim the whole
/// tick budget just because few servers are connected.
const EVENTS_PER_SESSION: usize = 64;

impl IrcApp {
    /// For the rare caller that genuinely needs a `Vec` position rather
    /// than the session itself.
    pub fn session_index(&self, id: SessionId) -> Option<usize> {
        self.sessions.iter().position(|s| s.id == id)
    }

    pub fn session(&self, id: SessionId) -> Option<&ServerSession> {
        self.sessions.iter().find(|s| s.id == id)
    }

    pub fn session_mut(&mut self, id: SessionId) -> Option<&mut ServerSession> {
        self.sessions.iter_mut().find(|s| s.id == id)
    }

    /// `pub`, not `pub(crate)`: `ui-egui`'s own test suite constructs
    /// sessions too (same cross-crate reason as `IrcApp::for_test`).
    pub fn alloc_session_id(&mut self) -> SessionId {
        self.next_session_id.alloc()
    }

    // Tab/TabContext address sessions, channels, DMs and DCC chats by
    // stable id, not position. These convert a Vec position (what a test
    // fixture or a nav shell mid-loop has at hand) into the matching
    // id-carrying Tab/TabContext. Not test-only: #[cfg(test)] isn't visible
    // across crates, and ui-egui's tests need these too. Panics on an
    // out-of-range position, like indexing sessions/channels/dms directly.
    pub fn session_tab(&self, si: usize) -> Tab {
        Tab::Server(self.sessions[si].id)
    }

    pub fn channel_list_tab(&self, si: usize) -> Tab {
        Tab::ChannelList(self.sessions[si].id)
    }

    pub fn motd_tab(&self, si: usize) -> Tab {
        Tab::Motd(self.sessions[si].id)
    }

    pub fn channel_tab(&self, si: usize, ci: usize) -> Tab {
        let s = &self.sessions[si];
        Tab::Channel(s.id, s.channels[ci].id)
    }

    pub fn private_tab(&self, si: usize, di: usize) -> Tab {
        let s = &self.sessions[si];
        Tab::Private(s.id, s.dms[di].id)
    }

    pub fn dcc_chat_tab(&self, i: usize) -> Tab {
        Tab::DccChat(self.dcc.chats[i].id)
    }

    pub fn server_ctx(&self, si: usize) -> TabContext {
        TabContext::Server(self.sessions[si].id)
    }

    pub fn channel_list_ctx(&self, si: usize) -> TabContext {
        TabContext::ChannelList(self.sessions[si].id)
    }

    pub fn motd_ctx(&self, si: usize) -> TabContext {
        TabContext::Motd(self.sessions[si].id)
    }

    pub fn channel_ctx(&self, si: usize, ci: usize) -> TabContext {
        let s = &self.sessions[si];
        TabContext::Channel(s.id, s.channels[ci].id)
    }

    pub fn private_ctx(&self, si: usize, di: usize) -> TabContext {
        let s = &self.sessions[si];
        TabContext::Private(s.id, s.dms[di].id)
    }

    pub fn dcc_chat_ctx(&self, i: usize) -> TabContext {
        TabContext::DccChat(self.dcc.chats[i].id)
    }

    /// The session the user is currently looking at: the session of the
    /// active tab, or the first session while on the Servers tab (`None` when
    /// no session exists at all).
    pub fn active_session_index(&self) -> Option<usize> {
        match self.ui.active {
            Tab::Server(sid)
            | Tab::ChannelList(sid)
            | Tab::Motd(sid)
            | Tab::Channel(sid, _)
            | Tab::Private(sid, _) => self.session_index(sid),
            Tab::Connect | Tab::Dcc | Tab::DccChat(_) | Tab::XdccBrowser => {
                (!self.sessions.is_empty()).then_some(0)
            }
        }
    }

    /// Refresh `sessions[si].channels[ci]`'s `sorted_users_cache` if stale
    /// (`sorted_users_gen != users_generation`).
    ///
    /// Every frontend calls this before reading the cache, then reads it by
    /// reference. An inline staleness check at the read site would need
    /// `&mut self` right where the nick list also wants to *read* the
    /// channel, forcing either a clone of the index vector every frame or a
    /// `&IrcApp`-only frontend to go without the cache entirely.
    pub fn refresh_user_sort(&mut self, si: usize, ci: usize) {
        let Some(s) = self.sessions.get_mut(si) else {
            return;
        };
        // split-borrowed so the sort can read the prefix table while
        // holding the channel mutably, without cloning it
        let table = &s.prefix_table;
        let Some(ch) = s.channels.get_mut(ci) else {
            return;
        };
        if ch.sorted_users_gen != ch.users_generation {
            ch.sorted_users_cache = crate::format::mirc_sort_order(&ch.users, table);
            ch.sorted_users_gen = ch.users_generation;
        }
    }

    /// Our own status modes in `sessions[si].channels[ci]`, recomputed only
    /// when the member list changes.
    ///
    /// The moderation items in the nick-list context menu gate on these
    /// (ops may op/kick/ban, half-ops may voice/kick) every frame, but
    /// scanning thousands of members to find one nick every frame is work
    /// the generation counter lets us skip.
    pub fn own_channel_modes(&mut self, si: usize, ci: usize) -> Vec<char> {
        let Some(s) = self.sessions.get_mut(si) else {
            return Vec::new();
        };
        let ServerSession {
            current_nick,
            channels,
            ..
        } = s;
        let Some(ch) = channels.get_mut(ci) else {
            return Vec::new();
        };
        if ch.own_modes_gen != ch.users_generation {
            ch.own_modes_cache = ch
                .users
                .by_name(current_nick)
                .map(|u| u.modes.clone())
                .unwrap_or_default();
            ch.own_modes_gen = ch.users_generation;
        }
        ch.own_modes_cache.clone()
    }

    /// The first session with the given host/port/TLS combination.
    pub fn session_matches(&self, host: &str, port: &str, tls: bool) -> Option<usize> {
        self.sessions.iter().position(|s| {
            s.host.trim() == host.trim() && s.port.trim() == port.trim() && s.tls == tls
        })
    }

    /// The disconnected session (if any) that a connect to `host:port:tls`
    /// should re-use — its transcript is kept across reconnects. A session
    /// that is still connected is never re-used (that would stack a second
    /// socket on top of a live one).
    pub fn find_reusable_session(&self, host: &str, port: &str, tls: bool) -> Option<usize> {
        self.sessions.iter().position(|s| {
            !s.connected
                && s.host.trim() == host.trim()
                && s.port.trim() == port.trim()
                && s.tls == tls
        })
    }

    /// Whether saved server `i` already has a connected session.
    pub fn saved_server_connected(&self, i: usize) -> bool {
        self.servers.get(i).is_some_and(|srv| {
            self.session_matches(&srv.host, &srv.port, srv.tls)
                .is_some_and(|si| self.sessions[si].connected)
        })
    }

    /// Whether the active selection (flat fields) already has a connected
    /// session — used to disable the generic Connect buttons.
    pub fn active_server_connected(&self) -> bool {
        self.session_matches(&self.host, &self.port, self.tls)
            .is_some_and(|si| self.sessions[si].connected)
    }

    /// The display name for a session's Server tab: its own name (copied
    /// from the saved server at connect time), else host, else "Server".
    /// Borrows rather than allocating — the sidebar asks for one of these
    /// per server row every frame.
    pub fn session_label(&self, si: usize) -> &str {
        let Some(s) = self.sessions.get(si) else {
            return "Server";
        };
        let name = s.name.trim();
        if !name.is_empty() {
            return name;
        }
        let host = s.host.trim();
        if !host.is_empty() {
            host
        } else {
            "Server"
        }
    }

    /// Whether the current active tab can still be rendered. `update()`
    /// falls back to the Servers tab when the active tab's session is gone
    /// or its connection is down.
    pub fn active_tab_valid(&self) -> bool {
        match self.ui.active {
            Tab::Connect => true,
            // not gated on connected/connecting: the Server tab stays
            // viewable right after a failed attempt or a disconnect with no
            // reconnect scheduled (a ban/K-line) — the only place that
            // reason is visible. Mirrors has_tabs's sidebar-row visibility.
            Tab::Server(sid) => self.session(sid).is_some_and(helpers::has_tabs),
            Tab::Channel(sid, _) | Tab::Private(sid, _) => {
                self.session(sid).is_some_and(|s| s.connected)
            }
            Tab::ChannelList(sid) => self
                .session(sid)
                .is_some_and(|s| s.channel_list_open && s.connected),
            Tab::Motd(sid) => self
                .session(sid)
                .is_some_and(|s| s.motd_open && s.connected),
            // DCC windows are app-level, independent of the IRC connection
            Tab::Dcc => self.ui.dcc_open,
            Tab::DccChat(id) => self.dcc.chat_index(id).is_some(),
            Tab::XdccBrowser => self.ui.xdcc_open,
        }
    }

    /// Push a line into the active session's server log (a no-op when no
    /// session exists yet).
    pub fn push_server_line(&mut self, line: String) {
        if let Some(si) = self.active_session_index() {
            if let Some(s) = self.sessions.get_mut(si) {
                s.push_log(line);
            }
        }
    }
    /// Borrow the session list and a `Global` out of `self`'s disjoint
    /// fields in one place, so session-routing call sites don't each
    /// hand-roll the same destructure + `Global` construction.
    pub fn global_mut(&mut self) -> (&mut Vec<ServerSession>, Global<'_>) {
        let Self {
            sessions,
            remembered_channels,
            channel_history,
            attention_pending,
            settings_dirty,
            ui,
            dcc,
            xdcc,
            ..
        } = self;
        let g = Global {
            active: &mut ui.active,
            remembered_channels,
            show_pings: ui.show_pings,
            motd_display: ui.motd_display,
            time_display: ui.time_display,
            channel_history,
            save_channel_history: ui.save_channel_history,
            channel_history_lines: ui.channel_history_lines,
            attention_pending,
            settings_dirty,
            dcc,
            xdcc,
        };
        (sessions, g)
    }

    /// Pull queued events off every session's connection channel, routing
    /// each into its own session.
    pub fn drain_events(&mut self) -> bool {
        // round-robin start survives ticks; a hot first server can't starve later sessions
        let count = self.sessions.len();
        if count == 0 {
            return false;
        }
        let budget = (EVENTS_PER_TICK / count).clamp(1, EVENTS_PER_SESSION);
        let start = self.next_event_session % count;
        let deadline = Instant::now() + EVENT_SLICE;
        let (sessions, mut g) = self.global_mut();
        let mut visited = 0;
        let mut more = false;
        while visited < count && Instant::now() < deadline {
            let index = (start + visited) % count;
            more |= sessions[index].drain_budgeted(&mut g, budget, deadline);
            visited += 1;
        }
        self.next_event_session = (start + visited) % count;
        more || visited < count
    }

    /// Parse one server line and route it to the active session (the test
    /// entry point; `drain_events` passes the real session index).
    pub fn route_line(&mut self, line: &str) {
        let Some(si) = self.active_session_index() else {
            return;
        };
        let (sessions, mut g) = self.global_mut();
        if let Some(s) = sessions.get_mut(si) {
            s.route_line(line, &mut g);
        }
    }

    pub fn send_line(&mut self, raw_no_crlf: String) {
        let Some(si) = self.active_session_index() else {
            return;
        };
        if let Some(s) = self.sessions.get_mut(si) {
            s.send_line(raw_no_crlf);
        }
    }

    pub fn ensure_channel(&mut self, name: &str, nick: &str) {
        let Some(si) = self.active_session_index() else {
            return;
        };
        let (sessions, mut g) = self.global_mut();
        if let Some(s) = sessions.get_mut(si) {
            s.ensure_channel(name, nick, &mut g, true);
        }
    }

    pub fn ensure_dm(&mut self, nick: &str) -> DmId {
        let Some(si) = self.active_session_index() else {
            return DmId::new(0);
        };
        let (sessions, mut g) = self.global_mut();
        if let Some(s) = sessions.get_mut(si) {
            return s.ensure_dm(nick, &mut g, true);
        }
        DmId::new(0)
    }

    /// Disconnect the active session, if any. Sends QUIT (RFC 2812 §3.1.7)
    /// and lets the connection thread close the socket.
    pub fn disconnect(&mut self) {
        if let Some(si) = self.active_session_index() {
            if let Some(s) = self.sessions.get_mut(si) {
                s.disconnect();
            }
        }
    }

    /// Leave a channel from the UI (the × button): send `PART` (§3.2.2) and
    /// close the tab, in the given session.
    pub fn leave_channel_si(&mut self, si: usize, idx: usize) {
        let (sessions, mut g) = self.global_mut();
        if let Some(s) = sessions.get_mut(si) {
            s.leave_channel(idx, &mut g);
        }
    }

    /// Leave a channel from the UI by stable id (right-click on a nav row) —
    /// the id-based counterpart of [`Self::leave_channel_si`].
    pub fn leave_channel_id(&mut self, sid: SessionId, cid: ChannelId) {
        let Some(si) = self.session_index(sid) else {
            return;
        };
        let Some(idx) = self.session(sid).and_then(|s| s.channel_position(cid)) else {
            return;
        };
        self.leave_channel_si(si, idx);
    }

    /// Leave a channel in the active session (test-facing wrapper).
    pub fn leave_channel(&mut self, idx: usize) {
        if let Some(si) = self.active_session_index() {
            self.leave_channel_si(si, idx);
        }
    }

    /// Rejoin a channel by stable id (right-click a channel row → "Rejoin")
    /// — PART+JOIN without closing the tab.
    pub fn rejoin_channel_id(&mut self, sid: SessionId, cid: ChannelId) {
        let Some(si) = self.session_index(sid) else {
            return;
        };
        let Some(idx) = self.session(sid).and_then(|s| s.channel_position(cid)) else {
            return;
        };
        if let Some(s) = self.sessions.get_mut(si) {
            s.rejoin_channel(idx);
        }
    }

    /// Join a channel from the UI (e.g. clicking a row in the channel
    /// browser): open a tab optimistically and send `JOIN` (§3.2.1).
    pub fn join_channel(&mut self, chan: &str) {
        let Some(si) = self.active_session_index() else {
            return;
        };
        let (sessions, mut g) = self.global_mut();
        if let Some(s) = sessions.get_mut(si) {
            s.join_channel(chan, &mut g);
        }
    }

    /// [`Self::join_channel`] on a given session rather than the active one
    /// — e.g. accepting an invite that arrived on another network.
    pub fn join_channel_on(&mut self, sid: SessionId, chan: &str) {
        let Some(si) = self.session_index(sid) else {
            return;
        };
        let (sessions, mut g) = self.global_mut();
        sessions[si].join_channel(chan, &mut g);
    }

    /// Request a channel listing from the active session (RFC 2812 §3.2.6
    /// LIST) and open the channel-browser tab.
    pub fn open_channel_list(&mut self) {
        let Some(si) = self.active_session_index() else {
            return;
        };
        let (sessions, mut g) = self.global_mut();
        if let Some(s) = sessions.get_mut(si) {
            s.open_channel_list(&mut g);
        }
    }
    pub fn queue_rejoin(&mut self, chans: Vec<String>) {
        let Some(si) = self.active_session_index() else {
            return;
        };
        let (sessions, mut g) = self.global_mut();
        if let Some(s) = sessions.get_mut(si) {
            s.queue_rejoin(chans, &mut g);
        }
    }

    pub fn chosen_rejoin_channels(&self) -> Vec<String> {
        match self.active_session_index() {
            Some(si) => self.sessions[si].chosen_rejoin_channels(),
            None => Vec::new(),
        }
    }

    /// The rejoin dialog only appears once the connection to the server is
    /// established — until then it stays armed but hidden.
    pub fn rejoin_dialog_visible(&self) -> bool {
        self.active_session_index()
            .is_some_and(|si| self.sessions[si].rejoin_dialog_visible())
    }

    /// Arm the reconnect backoff timer of the active session (test-facing
    /// wrapper; the real timer lives in the session).
    pub fn schedule_reconnect(&mut self) {
        if let Some(si) = self.active_session_index() {
            if let Some(s) = self.sessions.get_mut(si) {
                s.schedule_reconnect();
            }
        }
    }
}
