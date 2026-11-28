//! One `ServerSession` per connection: socket, identity, transcript,
//! channels, DMs and reconnect state.
//!
//! This module owns the type itself, its construction and the small
//! lookups everything else is built from. Behavior is split by direction/
//! concern across submodules, each adding its own `impl ServerSession`:
//!
//! - [`routing`] — a raw line arrives from the server.
//! - [`numerics`] — the grouped numeric-reply handlers it dispatches to.
//! - [`commands`] — the user types something; slash commands and sending.
//! - [`channels`] — channel/DM membership, modes and rejoin state.
//! - [`connection`] — connect, drain, disconnect, reconnect, close.
//! - [`lag`] — the periodic `PING` that measures round-trip lag.
//! - [`ircv3`] — enabled capabilities and the IRCv3 messages they bring.
//! - [`nickserv`] — identifying with NickServ and the joins that wait on it.

mod channels;
mod commands;
pub use commands::MESSAGE_LINE_MAX;
mod connection;
mod ircv3;
mod lag;
mod nickserv;
pub use nickserv::{
    classify_reply, classify_reply_ignoring, identify_line, setup_prompt, ReplyKind, SetupPrompt,
    IDENTIFY_HOLD,
};
mod numerics;
mod routing;
#[cfg(test)]
pub(crate) use numerics::MAX_WHO_ROWS;
#[cfg(test)]
pub(crate) use routing::userhost_host;

use std::collections::HashMap;

use crate::conn::{Connection, Identity};
use crate::format::fold_char;
use crate::ids::{ChannelId, DmId, IdGen, SessionId};
use crate::model::{
    prefix_for_mode_in, AlertKind, Channel, ConversationActivity, DmChannel, Invite, ListEntry,
    ListSort, SessionAlert, Tab, WhoEntry, WhoisInfo, DEFAULT_PREFIX_MODES,
};

/// All state belonging to one server connection: socket thread, identity,
/// transcript, channels, DMs, user modes and reconnect state — nothing
/// shared between sessions.
pub struct ServerSession {
    /// Stable identity — see [`crate::ids`]. Never reused: a `Tab` naming
    /// this session either still resolves here or resolves to nothing,
    /// never to a different session in the same `Vec` slot.
    pub id: SessionId,
    next_channel_id: IdGen<ChannelId>,
    next_dm_id: IdGen<DmId>,
    // ---- identity (RFC 2812 §3.1) ----
    pub nick: String,
    pub username: String,
    pub realname: String,
    pub password: String,
    /// SASL account name; empty means log in as the nick.
    pub account: String,
    // ---- server ----
    pub host: String,
    /// With `tls`: refuse a certificate that doesn't verify, rather than
    /// connect without verification. Set per connect from the saved server.
    pub require_valid_cert: bool,
    /// Textual so the UI can hold a mid-edit value.
    pub port: String,
    pub tls: bool,
    /// The TLS link was established WITHOUT certificate verification: the
    /// verified handshake failed (cert/hostname mismatch, common on hosted
    /// networks) and it fell back like mIRC. Surfaced in the Server tab so
    /// an unauthenticated connection is never hidden.
    pub tls_unverified: bool,
    /// Display name for the Server tab: the saved server's name, else host.
    pub name: String,
    // ---- connection ----
    /// Transport up (registration sent, `001` not necessarily received).
    pub connected: bool,
    /// A connect attempt is in flight (or just failed): keeps the Server
    /// tab open — and showing connect errors — even before `connected`.
    /// Cleared once the transport is up or the connection is gone.
    pub connecting: bool,
    pub conn: Option<Connection>,
    pub status: String,
    /// The nick the server currently knows us as (updated on 001 / NICK).
    pub current_nick: String,
    /// True once the server sent `001` RPL_WELCOME.
    pub registered: bool,
    /// The nick originally asked for; base for 433 fallbacks.
    pub original_nick: String,
    pub nick_attempts: u32,
    /// RFC 2812 §3.1.5 user modes, e.g. `['i', 'w']`.
    pub usermodes: Vec<char>,
    pub away: bool,
    /// The latest error worth surfacing outside the transcript.
    pub alert: Option<SessionAlert>,
    // ---- lag (see `lag.rs`) ----
    /// Round trip of the last answered lag probe.
    pub lag: Option<std::time::Duration>,
    /// When the unanswered lag probe went out, if one is in flight.
    pub lag_probe_sent: Option<std::time::Instant>,
    /// When the next lag probe is due; `None` until registration.
    pub lag_next_probe: Option<std::time::Instant>,
    // ---- server capabilities (005 RPL_ISUPPORT, IRCv3 CAP) ----
    pub isupport: HashMap<String, String>,
    /// IRCv3 capabilities the server acknowledged (`CAP ACK`) on this
    /// connection, lowercase, in the order enabled. See [`Self::has_cap`].
    pub caps: Vec<String>,
    /// `BATCH`es opened and not yet closed, oldest first.
    pub(crate) batches: Vec<ircv3::OpenBatch>,
    /// Status-mode → prefix table in effect (server PREFIX or default).
    pub prefix_table: Vec<(char, char)>,
    // ---- chat ----
    pub log: crate::transcript::Transcript,
    /// Background text activity for the server view. Connection-lifecycle
    /// and IRC status lines stay in `log` but never create a sidebar
    /// chat indicator.
    pub activity: ConversationActivity,
    pub channels: Vec<Channel>,
    pub dms: Vec<DmChannel>,
    // ---- channel browser (RFC 2812 §3.2.6 LIST) ----
    /// `host:port`, port normalized — scopes remembered channels/history.
    /// Read via [`ServerSession::server_key`]; change via
    /// [`ServerSession::set_target`], which keeps the two in step.
    cached_server_key: String,
    /// The most recent LIST reply, one entry per channel.
    pub channel_list: Vec<ListEntry>,
    /// Bumped on every change to `channel_list` so a frontend can cache the
    /// filtered/sorted view instead of recomputing it every frame — a
    /// length check would almost work, but a clear+refill to the same
    /// length would alias.
    pub channel_list_revision: u64,
    pub channel_filter: String,
    pub list_sort: ListSort,
    pub list_asc: bool,
    /// The Channel list tab only appears once a listing was requested.
    pub channel_list_open: bool,
    /// The server ended the listing (`323`). While it is false, `322`
    /// replies may still be streaming in, tens of thousands on a large
    /// network, and a frontend can recompute its view less often.
    pub channel_list_complete: bool,
    /// Armed when the server refuses `LIST` with a connect-delay notice
    /// (seen on UnrealIRCd networks): the deadline at which `tick`
    /// (app/frame.rs) resends `LIST` on its own.
    pub list_retry_at: Option<std::time::Instant>,
    /// The dedicated MOTD tab (`MotdDisplay::Tab`) is open for this session.
    pub motd_open: bool,
    // ---- invites / WHOIS / WHO / WHOWAS / MOTD ----
    pub pending_invites: Vec<Invite>,
    /// The server tab has said that the incoming-DM cap was reached; reset
    /// once there's room again, so it's said once per time it's hit.
    pub dm_cap_hinted: bool,
    /// A `USERHOST` on ourselves is out, sent at registration to learn the
    /// public address DCC offers should advertise; its `302` reply is
    /// consumed rather than shown.
    pub userhost_probe: bool,
    /// The in-progress WHOIS block, reset by 318 RPL_ENDOFWHOIS.
    pub whois_buf: Option<WhoisInfo>,
    pub last_whois: Option<WhoisInfo>,
    /// `352` replies to the last WHO, at most `MAX_WHO_ROWS` of them.
    pub who_rows: Vec<WhoEntry>,
    /// Replies to the last WHO that arrived after `who_rows` was full.
    pub who_dropped: usize,
    /// The in-progress WHOWAS block, finalized by 369 RPL_ENDOFWHOWAS.
    pub whowas_buf: Option<WhoisInfo>,
    pub last_whowas: Option<WhoisInfo>,
    /// The tab a WHOIS/WHO/WHOWAS query was sent from — always this
    /// session's own `Server`/`Channel`/`Private` tab, so the result shows
    /// up where it was asked rather than always in the Server tab.
    pub who_target: Option<Tab>,
    /// Lines from `375`/`372`, rendered as a block on `376`.
    pub motd: Vec<String>,
    // ---- auto-reconnect ----
    pub auto_reconnect: bool,
    /// True while a reconnect attempt is armed (backoff timer running).
    pub reconnect_pending: bool,
    pub reconnect_at: Option<std::time::Instant>,
    pub reconnect_delay: std::time::Duration,
    pub reconnect_attempts: u32,
    pub reconnect_targets: Vec<String>,
    /// The user initiated the disconnect: suppresses auto-reconnect.
    pub manual_quit: bool,
    // ---- remembered-channels rejoin dialog (per server) ----
    pub show_rejoin_dialog: bool,
    /// Per-channel checkbox state for that dialog (all pre-checked).
    pub rejoin_choices: Vec<(String, bool)>,
    /// Channels the user picked; JOINed on the next `001`.
    pub startup_rejoins: Vec<String>,
    /// The saved server's auto-join channels; JOINed on every successful
    /// registration, merged with reconnect targets and dialog choices
    /// (deduped case-insensitively).
    pub auto_join: Vec<String>,
    /// Already armed for this session, so answering once (Skip) survives
    /// reconnects.
    pub rejoin_armed: bool,
    // ---- NickServ (see `nickserv.rs`) ----
    /// From the saved server at connect time; empty means don't identify.
    pub nickserv_password: String,
    /// The account to identify to; empty means the current nick.
    pub nickserv_account: String,
    /// Services said we're identified on this connection (`900`, or a
    /// NickServ notice saying so).
    pub nickserv_identified: bool,
    /// Channels to JOIN once identified: the joins held back at `001`,
    /// and any refused for want of a registered nick (`477`).
    pub nickserv_pending_joins: Vec<String>,
    /// While set, held joins wait for NickServ; at this instant they go
    /// ahead regardless.
    pub nickserv_hold_until: Option<std::time::Instant>,
    /// Recent NickServ notices, mIRC codes stripped, oldest first.
    pub nickserv_replies: Vec<String>,
    /// How many replies were ever added to `nickserv_replies`, which is
    /// capped — lets a reader ask for "everything since".
    pub nickserv_reply_count: u64,
    /// What NickServ invited on this connection (greeting or "this nick is
    /// registered"), once its alert went up — shown at most once each.
    pub nickserv_prompt: Option<SetupPrompt>,
    /// The setup assistant was opened on this connection: NickServ's
    /// greetings don't raise its alert again.
    pub nickserv_setup_seen: bool,
    /// Was the rejoin dialog visible last frame — positions its window
    /// over the app window the frame it first appears, without fighting a
    /// user drag on later frames.
    pub rejoin_was_visible: bool,
}

impl ServerSession {
    /// A fresh, not-yet-connected session. `id` is allocated by the caller
    /// (`IrcApp::next_session_id`).
    pub fn new(
        id: SessionId,
        name: String,
        host: String,
        port: String,
        tls: bool,
        ident: Identity,
        auto_reconnect: bool,
    ) -> Self {
        Self {
            id,
            next_channel_id: IdGen::new(),
            next_dm_id: IdGen::new(),
            nick: ident.nick,
            username: ident.username,
            realname: ident.realname,
            password: ident.password,
            account: ident.account,
            cached_server_key: server_key(&host, &port, tls),
            require_valid_cert: false,
            host,
            port,
            tls,
            tls_unverified: false,
            name,
            connected: false,
            connecting: false,
            conn: None,
            status: "Not connected".into(),
            current_nick: "guest".into(),
            registered: false,
            original_nick: String::new(),
            nick_attempts: 0,
            usermodes: Vec::new(),
            away: false,
            alert: None,
            lag: None,
            lag_probe_sent: None,
            lag_next_probe: None,
            isupport: HashMap::new(),
            caps: Vec::new(),
            batches: Vec::new(),
            prefix_table: DEFAULT_PREFIX_MODES.to_vec(),
            log: crate::transcript::Transcript::default(),
            activity: ConversationActivity::None,
            channels: Vec::new(),
            dms: Vec::new(),
            channel_list: Vec::new(),
            channel_list_revision: 0,
            channel_filter: String::new(),
            list_sort: ListSort::Users,
            list_asc: false,
            channel_list_open: false,
            channel_list_complete: false,
            list_retry_at: None,
            motd_open: false,
            pending_invites: Vec::new(),
            dm_cap_hinted: false,
            userhost_probe: false,
            whois_buf: None,
            last_whois: None,
            who_rows: Vec::new(),
            who_dropped: 0,
            whowas_buf: None,
            last_whowas: None,
            who_target: None,
            motd: Vec::new(),
            auto_reconnect,
            reconnect_pending: false,
            reconnect_at: None,
            reconnect_delay: std::time::Duration::from_secs(2),
            reconnect_attempts: 0,
            reconnect_targets: Vec::new(),
            manual_quit: false,
            show_rejoin_dialog: false,
            rejoin_choices: Vec::new(),
            startup_rejoins: Vec::new(),
            auto_join: Vec::new(),
            rejoin_armed: false,
            rejoin_was_visible: false,
            nickserv_password: String::new(),
            nickserv_account: String::new(),
            nickserv_identified: false,
            nickserv_pending_joins: Vec::new(),
            nickserv_hold_until: None,
            nickserv_replies: Vec::new(),
            nickserv_reply_count: 0,
            nickserv_prompt: None,
            nickserv_setup_seen: false,
        }
    }

    /// Surface `text` outside the transcript, replacing any earlier alert.
    pub(crate) fn raise_alert(&mut self, kind: AlertKind, text: String) {
        self.alert = Some(SessionAlert { kind, text });
    }

    /// Which CASEMAPPING the server advertised: `1` = rfc1459,
    /// `2` = strict-rfc1459, anything else (incl. absent) = ASCII.
    pub fn casemapping_mode(&self) -> u8 {
        match self.isupport.get("CASEMAPPING").map(String::as_str) {
            Some("rfc1459") => 1,
            Some("strict-rfc1459") => 2,
            _ => 0,
        }
    }

    /// The `host:port` key scoping this server's remembered channels and
    /// durable history.
    ///
    /// Cached rather than rebuilt: it was recomputed (parse + `format!`) in
    /// nine places, including once per channel message received. The debug
    /// assertion catches `host`/`port`/`tls` changed without
    /// [`ServerSession::set_target`].
    pub fn server_key(&self) -> &str {
        debug_assert_eq!(
            self.cached_server_key,
            server_key(&self.host, &self.port, self.tls),
            "cached server key is stale — use set_target to change the target"
        );
        &self.cached_server_key
    }

    /// Point this session at a different server, keeping the cached key in
    /// step. The only supported way to change these three fields.
    /// Adopt the identity (and auto-reconnect choice) the next connect
    /// should use. A reused session otherwise kept whatever it was created
    /// with, so fixing a wrong password in settings and reconnecting sent
    /// the old one again.
    pub fn refresh_identity(&mut self, ident: Identity, auto_reconnect: bool) {
        self.nick = ident.nick;
        self.username = ident.username;
        self.realname = ident.realname;
        self.password = ident.password;
        self.account = ident.account;
        self.auto_reconnect = auto_reconnect;
    }

    pub fn set_target(&mut self, host: String, port: String, tls: bool) {
        self.cached_server_key = server_key(&host, &port, tls);
        self.host = host;
        self.port = port;
        self.tls = tls;
    }

    /// Compare two nicks/channel names under the server's CASEMAPPING.
    pub fn ci_eq(&self, a: &str, b: &str) -> bool {
        eq_folded(a, b, self.casemapping_mode())
    }

    pub fn prefix_for_mode(&self, mode: char) -> Option<char> {
        prefix_for_mode_in(&self.prefix_table, mode)
    }

    // these run several times per inbound line naming a target; eq_folded
    // walks both sides a char at a time instead of fold_str-ing the needle
    // and every candidate (~20 allocations/call on a busy session)
    pub fn channel_index(&self, name: &str) -> Option<usize> {
        let mode = self.casemapping_mode();
        self.channels
            .iter()
            .position(|c| eq_folded(&c.name, name, mode))
    }

    pub fn channel_mut(&mut self, name: &str) -> Option<&mut Channel> {
        let mode = self.casemapping_mode();
        let channel = self
            .channels
            .iter_mut()
            .find(|c| eq_folded(&c.name, name, mode))?;
        if channel.users.set_casemapping(mode) {
            channel.users_generation = channel.users_generation.wrapping_add(1);
        }
        Some(channel)
    }

    pub fn dm_index(&self, nick: &str) -> Option<usize> {
        let mode = self.casemapping_mode();
        self.dms.iter().position(|d| eq_folded(&d.nick, nick, mode))
    }

    // id-based lookups: name-based lookups above resolve a wire name
    // (JOIN, PRIVMSG, …) to a channel/DM; these resolve a Tab's stable id
    // to the same — routing has a name, a Tab has an id, neither goes
    // through the other

    pub fn channel_by_id(&self, id: ChannelId) -> Option<&Channel> {
        self.channels.iter().find(|c| c.id == id)
    }

    pub fn channel_by_id_mut(&mut self, id: ChannelId) -> Option<&mut Channel> {
        self.channels.iter_mut().find(|c| c.id == id)
    }

    /// For the rare caller that genuinely needs a `Vec` position (removal).
    pub fn channel_position(&self, id: ChannelId) -> Option<usize> {
        self.channels.iter().position(|c| c.id == id)
    }

    pub fn dm_by_id(&self, id: DmId) -> Option<&DmChannel> {
        self.dms.iter().find(|d| d.id == id)
    }

    pub fn dm_by_id_mut(&mut self, id: DmId) -> Option<&mut DmChannel> {
        self.dms.iter_mut().find(|d| d.id == id)
    }

    pub fn dm_position(&self, id: DmId) -> Option<usize> {
        self.dms.iter().position(|d| d.id == id)
    }

    pub(crate) fn alloc_channel_id(&mut self) -> ChannelId {
        self.next_channel_id.alloc()
    }

    pub(crate) fn alloc_dm_id(&mut self) -> DmId {
        self.next_dm_id.alloc()
    }

    pub fn push_channel_line(&mut self, name: &str, line: String) {
        if let Some(ch) = self.channel_mut(name) {
            ch.push_line(line);
        }
    }

    /// [`Self::push_channel_line`], but `line`'s leading nick is recorded as
    /// the event's structured source; see [`Channel::push_line_with_nick`].
    pub fn push_channel_event_nick(&mut self, name: &str, nick: &str, line: String) {
        if let Some(ch) = self.channel_mut(name) {
            ch.push_line_with_nick(nick, line);
        }
    }

    pub fn push_log(&mut self, line: String) {
        self.log.push_line(line);
    }

    /// The tab a WHOIS/WHO/WHOWAS result should render in: `tab` itself
    /// when it's one of this session's own tabs, else this session's
    /// Server tab (a query from the channel list or another session still
    /// needs somewhere sane to land).
    pub(crate) fn normalize_who_target(&self, tab: Tab) -> Tab {
        match tab {
            Tab::Server(sid) | Tab::Channel(sid, _) | Tab::Private(sid, _) if sid == self.id => tab,
            _ => Tab::Server(self.id),
        }
    }
}

/// Case-insensitive comparison under IRC CASEMAPPING `mode`, without
/// allocating either side.
///
/// Measured against the fold_str + String comparison this replaced:
/// decoding chars on both sides is *slower* than allocating, since the
/// allocation buys a byte-wise compare — so the char path is the fallback,
/// reached only by the two non-default casemappings.
pub(super) fn eq_folded(a: &str, b: &str, mode: u8) -> bool {
    // every mode maps ASCII to ASCII and leaves the rest alone, so folding
    // never changes byte length — a mismatch is an immediate no
    if a.len() != b.len() {
        return false;
    }
    if mode == 0 {
        return a.eq_ignore_ascii_case(b);
    }
    a.chars()
        .map(|c| fold_char(c, mode))
        .eq(b.chars().map(|c| fold_char(c, mode)))
}

fn default_port(tls: bool) -> u16 {
    if tls {
        6697
    } else {
        6667
    }
}

/// The canonical `host:port` key that scopes remembered channels per
/// server. Port normalization mirrors `do_connect`: an unparsable port
/// falls back to the TLS/plain default.
pub fn server_key(host: &str, port: &str, tls: bool) -> String {
    let port: u16 = port.trim().parse().unwrap_or_else(|_| default_port(tls));
    format!("{}:{port}", host.trim())
}

#[cfg(test)]
mod fold_tests {
    use super::eq_folded;
    use crate::format::fold_str;

    /// `eq_folded` is a hand-rolled fast path, checked against the
    /// obvious-but-slow definition it replaced (fold both sides, compare)
    /// over every mode and a corpus of ASCII case, rfc1459 bracket pairs,
    /// non-ASCII and length mismatches.
    #[test]
    fn eq_folded_agrees_with_folding_both_sides() {
        let corpus = [
            "#rust",
            "#RUST",
            "#Rust",
            "#rus",
            "#rustt",
            "",
            "nick[",
            "nick{",
            "NICK]",
            "nick}",
            "a\\b",
            "a|b",
            "x~y",
            "x^y",
            "café",
            "CAFÉ",
            "曲",
            "#ünïcode",
            "#ÜNÏCODE",
            "sameLen1",
            "SAMELEN1",
            "different",
        ];
        for mode in [0u8, 1, 2] {
            for a in corpus {
                for b in corpus {
                    let expected = fold_str(a, mode) == fold_str(b, mode);
                    assert_eq!(
                        eq_folded(a, b, mode),
                        expected,
                        "mode {mode}: {a:?} vs {b:?}"
                    );
                }
            }
        }
    }

    /// The length shortcut is only sound because folding never changes byte
    /// length — every mode maps ASCII to ASCII and leaves the rest alone.
    #[test]
    fn folding_preserves_byte_length() {
        for mode in [0u8, 1, 2] {
            for s in ["#rust", "NICK[]\\~", "café", "曲がる", "{}|^", ""] {
                assert_eq!(
                    fold_str(s, mode).len(),
                    s.len(),
                    "mode {mode} changed the byte length of {s:?}"
                );
            }
        }
    }
}
