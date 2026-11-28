//! Connection lifecycle: connecting, draining the socket thread's
//! events, disconnecting, auto-reconnect backoff, and closing tabs.

use std::collections::HashMap;

use crate::wake::Waker;

use crate::conn::{Event, Identity, TlsMode};
use crate::model::{AlertKind, ConversationActivity, Global, Tab, DEFAULT_PREFIX_MODES};

use super::{default_port, ServerSession};

impl ServerSession {
    /// Drain pending events for this session (called by `IrcApp` for every
    /// session each frame). The connection is taken out so session state
    /// can be mutated freely; on `Disconnected` it's dropped for good.
    // not a `while let`: `conn` is moved into self.conn and taken back
    // every iteration, so the binding the condition reads is reassigned
    // mid-body rather than living for the whole loop
    #[allow(clippy::while_let_loop)]
    pub(crate) fn drain_budgeted(
        &mut self,
        g: &mut Global,
        limit: usize,
        deadline: std::time::Instant,
    ) -> bool {
        // taken out so we can mutate self while draining — but REINSTALLED
        // before routing each line: commands sent from route_line (the 001
        // rejoin JOIN, etc.) go via self.conn, and send_raw would silently
        // drop them while it's taken
        let Some(mut conn) = self.conn.take() else {
            return false;
        };
        let mut processed = 0;
        while processed < limit && std::time::Instant::now() < deadline {
            match conn.events.try_recv() {
                Ok(ev) => {
                    processed += 1;
                    self.conn = Some(conn);
                    let keep = match ev {
                        Event::Connected(tls_warning) => {
                            // transport up, registration sent, but the
                            // server hasn't welcomed us yet (001) —
                            // "connected", not yet "registered"
                            self.connected = true;
                            self.connecting = false;
                            self.status = "Connected — registering…".into();
                            self.push_log("[connected]".into());
                            if let Some(w) = tls_warning {
                                // verified handshake failed, connected
                                // without cert verification (mIRC-style)
                                self.tls_unverified = true;
                                self.push_log(w);
                            }
                            // comes up in the background — deliberately
                            // not switching the active tab here
                            true
                        }
                        Event::Line { raw, message } => {
                            if let Some(message) = message {
                                self.route_message(&raw, message, g);
                            } else {
                                self.route_line(&raw, g);
                            }
                            true
                        }
                        Event::Error(e) => {
                            self.status = format!("Error: {e}");
                            self.raise_alert(
                                AlertKind::Connection,
                                format!("Connection failed: {e}"),
                            );
                            self.push_log(format!("[error] {e}"));
                            // an error before Event::Connected is the socket
                            // thread's last word: it exits without a
                            // Disconnected. Later errors (a stall, an
                            // overloaded queue) are followed by one.
                            let setup_failed = self.connecting;
                            if setup_failed {
                                // a connect whose transport never came up
                                // keeps retrying when auto-reconnect is on —
                                // unless the user hit Disconnect meanwhile.
                                // The Server tab stays open on its
                                // transcript (has_tabs), not on this flag.
                                if self.auto_reconnect && !self.manual_quit {
                                    self.schedule_reconnect();
                                }
                                self.connecting = false;
                                self.manual_quit = false;
                            }
                            !setup_failed
                        }
                        Event::Disconnected => {
                            self.connected = false;
                            self.connecting = false;
                            self.registered = false;
                            self.channel_list_open = false;
                            self.channel_list_complete = false;
                            self.list_retry_at = None;
                            let will_reconnect = self.auto_reconnect && !self.manual_quit;
                            if will_reconnect {
                                // keep scrollback and tabs in place; remember
                                // open channels to rejoin
                                self.reconnect_targets = self.channel_names();
                                self.push_log("[disconnected — auto-reconnect enabled]".into());
                                self.schedule_reconnect();
                            } else {
                                self.capture_channel_history(g);
                                self.status = "Disconnected".into();
                                self.push_log("[disconnected]".into());
                                self.channels.clear();
                                self.dms.clear();
                            }
                            self.manual_quit = false;
                            self.pending_invites.clear();
                            self.reset_connection_state();
                            false
                        }
                    };
                    conn = match self.conn.take() {
                        Some(c) => c,
                        None => return false, // route_line dropped it; nothing to drain
                    };
                    if !keep {
                        self.conn = None;
                        return false;
                    }
                }
                Err(_) => break,
            }
        }
        self.conn = Some(conn);
        processed == limit || std::time::Instant::now() >= deadline
    }

    /// Clear per-connection state that only makes sense while connected
    /// (user modes, WHOIS/WHO/WHOWAS buffers, MOTD, ISUPPORT, IRCv3
    /// capabilities and open batches). Shared by
    /// `Event::Disconnected` and `close_tab`'s Server arm, whose extra
    /// surrounding clears differ and stay at each call site.
    pub(super) fn reset_connection_state(&mut self) {
        self.usermodes.clear();
        self.userhost_probe = false;
        self.away = false;
        self.tls_unverified = false;
        self.whois_buf = None;
        self.last_whois = None;
        self.who_rows.clear();
        self.who_dropped = 0;
        self.whowas_buf = None;
        self.last_whowas = None;
        self.who_target = None;
        self.nickserv_identified = false;
        self.nickserv_hold_until = None;
        self.nickserv_pending_joins.clear();
        self.nickserv_prompt = None;
        self.nickserv_setup_seen = false;
        self.motd.clear();
        self.motd_open = false;
        self.reset_lag();
        self.isupport.clear();
        // channels outlive an auto-reconnect; what the old connection said
        // about who is away or logged in does not
        self.drop_cap("away-notify");
        self.drop_cap("account-notify");
        self.caps.clear();
        self.batches.clear();
        self.prefix_table = DEFAULT_PREFIX_MODES.to_vec();
    }

    /// Attempt a fallback nick after a `433` nick-collision during
    /// registration (RFC 2812 §5.2). Returns `false` when no fallbacks
    /// remain, in which case the caller reports the error.
    pub fn try_fallback_nick(&mut self, in_use: &str) -> bool {
        const MAX_ATTEMPTS: u32 = 6;
        self.nick_attempts += 1;
        if self.nick_attempts > MAX_ATTEMPTS {
            return false;
        }
        // suffix scheme: <nick>_, <nick>1, <nick>2, …
        let fallback = if self.nick_attempts == 1 {
            format!("{}_", self.original_nick)
        } else {
            format!("{}{}", self.original_nick, self.nick_attempts - 1)
        };
        self.push_log(format!(
            "[nick] {in_use} is unavailable — trying {fallback}"
        ));
        // `nick` stays the configured one, so a reconnect tries it first
        // again rather than growing `nick__…` across every flap
        self.current_nick.clone_from(&fallback);
        self.send_raw(format!("NICK {fallback}\r\n"));
        true
    }

    /// Disconnect the active connection, if any. Sends QUIT (RFC 2812
    /// §3.1.7) and lets the connection thread close the socket.
    pub fn disconnect(&mut self) {
        self.quit(None);
    }

    /// [`Self::disconnect`] with the user's own QUIT reason (`/quit <reason>`).
    pub fn quit(&mut self, reason: Option<String>) {
        // user-initiated: never auto-reconnect after this
        self.manual_quit = true;
        if self.reconnect_pending {
            self.reconnect_pending = false;
            self.reconnect_at = None;
            self.status = "Disconnected".into();
            self.push_log("[auto-reconnect cancelled]".into());
        }
        if let Some(c) = &self.conn {
            c.quit(reason);
            self.push_log("[disconnecting…]".into());
        }
    }

    /// Arm the reconnect backoff timer: 2s, 4s, 8s, 16s, capped at 30s.
    /// No-op unless auto-reconnect is enabled.
    pub fn schedule_reconnect(&mut self) {
        if !self.auto_reconnect {
            return;
        }
        let delay = 2u64
            .saturating_mul(1u64 << self.reconnect_attempts.min(4))
            .min(30);
        self.reconnect_attempts += 1;
        self.reconnect_delay = std::time::Duration::from_secs(delay);
        self.reconnect_at = Some(std::time::Instant::now());
        self.reconnect_pending = true;
        self.status = format!("Disconnected — reconnecting in {delay}s…");
    }

    /// Establish (or re-establish) this session's connection: send
    /// registration from the session's own identity and arm its rejoin
    /// dialog. Used by both the user-facing Connect and the auto-reconnect
    /// timer — a reconnect keeps the same session, transcript and tabs.
    pub fn do_connect(
        &mut self,
        waker: &Waker,
        remembered: &HashMap<String, Vec<String>>,
        auto_rejoin: bool,
    ) {
        // a manual connect cancels any pending reconnect timer
        self.reconnect_pending = false;
        self.manual_quit = false;
        self.startup_rejoins.clear();
        self.channel_list_open = false;
        self.channel_list_complete = false;
        self.motd_open = false; // any MOTD tab belonged to the previous connection
        self.tls_unverified = false;
        // a fresh attempt: whatever failed last time is history now
        self.alert = None;
        let host = self.host.trim().to_string();
        if host.is_empty() {
            self.status = "Enter a server host first.".into();
            return;
        }
        let port: u16 = self
            .port
            .trim()
            .parse()
            .unwrap_or_else(|_| default_port(self.tls));
        let addr = host_port(&host, port);
        let ident = Identity {
            nick: self.nick.trim().to_string(),
            username: self.username.trim().to_string(),
            realname: self.realname.trim().to_string(),
            password: self.password.clone(),
            account: self.account.clone(),
        };
        if ident.nick.is_empty() || ident.username.is_empty() {
            self.status = "Nickname and username are required.".into();
            return;
        }
        self.current_nick.clone_from(&ident.nick);
        self.original_nick.clone_from(&ident.nick);
        self.nick_attempts = 0;
        self.registered = false;
        self.nickserv_identified = false;
        self.nickserv_hold_until = None;
        self.nickserv_pending_joins.clear();
        self.nickserv_prompt = None;
        self.nickserv_setup_seen = false;
        self.usermodes.clear();
        // the Server tab stays open (and valid) while this attempt runs —
        // a failed connect posts its error to the transcript right here
        self.connecting = true;
        self.status = format!("Connecting to {addr}…");
        self.arm_rejoin_dialog(remembered, auto_rejoin);
        // DNS resolution, TCP handshake and any TLS handshake are blocking
        // calls with OS-level timeouts that froze the whole GUI on slow
        // networks (irc.pureirc.com), so run on a background thread.
        // A failure arrives as Event::Error while `connecting` is still set
        // (and ends the attempt); the TLS-fallback warning rides on
        // Event::Connected.
        let mode = match (self.tls, self.require_valid_cert) {
            (false, _) => TlsMode::Plain,
            (true, true) => TlsMode::Verified,
            (true, false) => TlsMode::AllowUnverified,
        };
        let c = crate::conn::connect(addr.clone(), mode, ident, waker.clone());
        self.conn = Some(c);
        self.push_log(format!("Connecting to {} (tls={})…", addr, self.tls));
    }

    /// Close a tab belonging to this session. Closing the Server tab
    /// disconnects and clears everything this session holds; the caller
    /// (`IrcApp::close_tab`) removes the session itself from the list.
    pub fn close_tab(&mut self, tab: Tab, g: &mut Global) {
        match tab {
            Tab::Connect => {}
            Tab::Server(s) if s == self.id => {
                self.capture_channel_history(g);
                self.disconnect();
                self.connected = false;
                self.registered = false;
                self.channels.clear();
                self.dms.clear();
                self.pending_invites.clear();
                self.reset_connection_state();
                self.channel_list_open = false;
                self.channel_list_complete = false;
                self.list_retry_at = None;
                self.log = crate::transcript::Transcript::default();
                *g.active = Tab::Connect;
            }
            Tab::ChannelList(s) if s == self.id => {
                // a view, not a conversation: closing just leaves it; a new /list reopens it
                self.channel_list_open = false;
                if *g.active == Tab::ChannelList(self.id) {
                    *g.active = Tab::Server(self.id);
                }
            }
            Tab::Motd(s) if s == self.id => {
                // a view: closing just leaves it; a new MOTD reopens it in Tab mode
                self.motd_open = false;
                if *g.active == Tab::Motd(self.id) {
                    *g.active = Tab::Server(self.id);
                }
            }
            Tab::Channel(s, id) if s == self.id => {
                let Some(idx) = self.channel_position(id) else {
                    return;
                };
                if g.save_channel_history {
                    let server = self.server_key().to_string();
                    g.channel_history.capture_channel(
                        &server,
                        &self.channels[idx],
                        g.channel_history_lines,
                    );
                }
                self.channels.remove(idx);
                // land on the channel that took its place (stable id, so
                // this can't misfire onto some other channel), or Server
                // when it was the last one open
                if *g.active == Tab::Channel(self.id, id) {
                    *g.active = self
                        .channels
                        .get(idx)
                        .map_or(Tab::Server(self.id), |c| Tab::Channel(self.id, c.id));
                }
            }
            Tab::Private(s, id) if s == self.id => {
                let Some(idx) = self.dm_position(id) else {
                    return;
                };
                self.dms.remove(idx);
                if *g.active == Tab::Private(self.id, id) {
                    *g.active = self
                        .dms
                        .get(idx)
                        .map_or(Tab::Server(self.id), |d| Tab::Private(self.id, d.id));
                }
            }
            _ => {}
        }
    }

    /// Mark the given tab's transcript as read: its unread count resets to
    /// zero because the user has seen everything up to now.
    pub fn mark_read(&mut self, tab: &Tab) {
        match tab {
            Tab::Server(s) if *s == self.id => {
                self.log.mark_read();
                self.activity = ConversationActivity::None;
            }
            Tab::Channel(s, id) if *s == self.id => {
                if let Some(ch) = self.channel_by_id_mut(*id) {
                    ch.transcript.mark_read();
                    ch.activity = ConversationActivity::None;
                }
            }
            Tab::Private(s, id) if *s == self.id => {
                if let Some(dm) = self.dm_by_id_mut(*id) {
                    dm.transcript.mark_read();
                    dm.activity = ConversationActivity::None;
                }
            }
            _ => {}
        }
    }
}

/// `host:port` for connecting. A bare IPv6 literal gets the brackets
/// `ToSocketAddrs` needs to tell its colons from the port's.
fn host_port(host: &str, port: u16) -> String {
    if host.contains(':') && !host.starts_with('[') {
        format!("[{host}]:{port}")
    } else {
        format!("{host}:{port}")
    }
}

#[cfg(test)]
mod host_port_tests {
    use super::host_port;

    #[test]
    fn ipv6_literals_are_bracketed_once() {
        assert_eq!(host_port("irc.example.net", 6697), "irc.example.net:6697");
        assert_eq!(host_port("2001:db8::1", 6697), "[2001:db8::1]:6697");
        assert_eq!(host_port("[2001:db8::1]", 6697), "[2001:db8::1]:6697");
        assert_eq!(host_port("::1", 6667), "[::1]:6667");
    }
}
