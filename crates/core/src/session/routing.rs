//! Inbound routing: one raw server line in, session state and
//! transcript entries out (RFC 2812 §3-§5).

use crate::format::{
    contains_nick, humanize_numeric, parse_connect_delay_reason, parse_ctcp, parse_names,
    parse_umodes, split_list_topic, standard_reply, strip_mirc_codes,
};
use crate::model::{AlertKind, Global, Invite, ListEntry, Tab};
use crate::transcript::Entry;
use irc_proto::IrcMessage;

use super::{eq_folded, ServerSession};

/// Pending invites kept; older ones are dropped first.
const MAX_PENDING_INVITES: usize = 20;
/// DM tabs opened by incoming messages. Past this, a message from someone
/// new goes to the server tab, so a PM flood from many nicks can't open a
/// tab per sender. DMs the user opens are not limited.
const MAX_AUTO_DMS: usize = 50;

/// Longest LIST connect-delay (seconds) an automatic retry will wait.
const MAX_LIST_RETRY_SECS: u64 = 600;

/// Whether an `ERROR :Closing Link …` reason says we were banned, in the
/// wording the common ircds use — auto-reconnecting into a ban is useless
/// and can get a K-line escalated to a network-wide one.
fn is_ban_reason(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    [
        "banned", "k-line", "g-line", "z-line", "d-line", "kline", "gline", "zline", "dline",
        "akill",
    ]
    .iter()
    .any(|w| lower.contains(w))
}

impl ServerSession {
    /// Parse one server line and route it to the right channel / the server
    /// log, updating channel membership as needed (RFC 2812 §3.2, §3.1.2).
    pub fn route_line(&mut self, line: &str, g: &mut Global) {
        let Some(message) = IrcMessage::parse(line) else {
            self.push_log(line.to_string());
            return;
        };
        self.route_message(line, message, g);
    }

    /// Route a raw server line with an optional parse result from the
    /// transport. Keeping the raw line preserves malformed-line logging
    /// while letting the production socket path parse each well-formed
    /// line exactly once; direct callers/tests use `route_line` above.
    pub(crate) fn route_message(&mut self, line: &str, msg: IrcMessage, g: &mut Global) {
        // `line` is only ever shown, and its IRCv3 tags are already in `msg`
        let line = without_tags(line);
        let cmd = msg.command.as_str();
        let nick = msg.prefix_nick().unwrap_or("").to_string();

        // a QUIT or JOIN inside a netsplit/netjoin BATCH: membership only,
        // the batch's close writes one summary line instead
        if !self.batches.is_empty() && self.absorb_batched(&msg, &nick) {
            return;
        }

        match cmd {
            "005" | "375" | "372" | "376" | "422" | "001" => {
                self.handle_banner_numeric(cmd, &msg, line, g)
            }
            // ERR_NICKNAMEINUSE / ERR_ERRONEUSNICKNAME / ERR_UNAVAILRESOURCE
            // during registration — <yournick> <nick> :... — would otherwise
            // leave registration hanging until the server times it out
            "433" | "432" | "437" if !self.registered => {
                let rejected = msg
                    .params
                    .get(1)
                    .or_else(|| msg.params.first())
                    .cloned()
                    .unwrap_or_default();
                if self.try_fallback_nick(&rejected) {
                    // fallback NICK sent; attempt is logged inside
                } else {
                    self.status =
                        format!("Nick {rejected} is unavailable — no fallback nicks left");
                    self.raise_alert(
                        AlertKind::NickInUse,
                        format!("Nick {rejected} is unavailable — no fallback nicks left"),
                    );
                    self.push_log(format!(
                        "[error] nick {rejected} is unavailable; no more fallback nicks"
                    ));
                }
            }
            "433" => {
                let in_use = msg.params.get(1).cloned().unwrap_or_default();
                self.raise_alert(
                    AlertKind::NickInUse,
                    format!("Nick {in_use} is already in use"),
                );
                self.push_log(format!("[nick] {in_use} is already in use"));
            }
            // ERR_NICKLOCKED / ERR_SASLFAIL / ERR_SASLTOOLONG: the socket
            // thread already gave up on SASL and registers without it
            "902" | "904" | "905" => {
                self.raise_alert(
                    AlertKind::Auth,
                    "SASL login failed — connected without logging in".into(),
                );
                self.push_log(line.to_string());
            }
            "464" | "465" => {
                // ERR_PASSWDMISMATCH / ERR_YOUREBANNEDCREEP: reconnecting
                // would fail the same way — and hammering a server that
                // banned us can escalate the ban
                self.manual_quit = true;
                self.status = if cmd == "464" {
                    "Error: password incorrect".into()
                } else {
                    "Error: banned from this server".into()
                };
                let text = if cmd == "464" {
                    "Server password incorrect"
                } else {
                    "Banned from this server"
                };
                self.raise_alert(AlertKind::Auth, text.into());
                self.push_log(line.to_string());
            }
            "305" => {
                // RPL_UNAWAY
                self.away = false;
                self.push_log("*** You are no longer marked as being away".into());
            }
            "306" => {
                // RPL_NOWAWAY
                self.away = true;
                self.push_log("*** You have been marked as being away".into());
            }
            "332" => {
                // RPL_TOPIC: <nick> <channel> :<topic>
                if msg.params.len() >= 3 {
                    let chan = msg.params[1].clone();
                    let topic = msg.params[2].clone();
                    if let Some(ch) = self.channel_mut(&chan) {
                        ch.topic.clone_from(&topic);
                    }
                    self.push_channel_line(&chan, format!("*** Topic: {topic}"));
                }
            }
            "333" => {
                // RPL_TOPICWHOTIME: optional metadata; topic itself came in 332
            }
            "331" => {
                // RPL_NOTOPIC: <nick> <channel> :No topic is set
                if let Some(chan) = msg.params.get(1) {
                    if let Some(ch) = self.channel_mut(chan) {
                        ch.topic = String::new();
                    }
                    self.push_channel_line(chan, "*** No topic is set".into());
                }
            }
            "TOPIC" => {
                // RFC 2812 §3.2.4 — a topic change broadcast (or our own)
                if msg.params.len() >= 2 {
                    let chan = msg.params[0].clone();
                    let topic = msg.params[1].clone();
                    if let Some(ch) = self.channel_mut(&chan) {
                        ch.topic.clone_from(&topic);
                    }
                    let who = if nick.is_empty() { "someone" } else { &nick };
                    self.push_channel_line(&chan, format!("*** {who} sets the topic: {topic}"));
                }
            }
            "JOIN" | "PART" | "QUIT" | "NICK" | "KICK" | "KILL" => {
                self.handle_membership_event(cmd, &msg, &nick, g)
            }
            // IRCv3: capability bookkeeping and the messages capabilities
            // bring — see session/ircv3.rs
            "CAP" => self.handle_cap(&msg),
            "AWAY" => self.handle_away(&nick, &msg),
            "ACCOUNT" => self.handle_account(&nick, &msg),
            "CHGHOST" => self.handle_chghost(&nick, &msg),
            "BATCH" => self.handle_batch(&msg),
            // message-tags: a tags-only message (typing notifications,
            // reactions) has no text to show
            "TAGMSG" => {}
            "FAIL" | "WARN" | "NOTE" => match standard_reply(cmd, &msg.params) {
                Some(l) => self.push_log(l),
                None => self.push_log(line.to_string()),
            },
            "MODE" => {
                if msg.params.len() >= 2 {
                    let target = msg.params[0].clone();
                    let modestr = msg.params[1].clone();
                    // RFC 2812 §3.1.5 — MODE on our own nick is a *user*
                    // mode change (+i), not a channel
                    if self.channel_index(&target).is_none()
                        && self.ci_eq(&target, &self.current_nick)
                    {
                        self.apply_usermode_change(&modestr);
                    } else {
                        // RFC 2812 §3.2.3 — channel modes update the user
                        // list and log to the channel transcript
                        let args = msg.params[2..].to_vec();
                        self.handle_channel_mode(&target, &nick, &modestr, &args);
                    }
                }
            }
            "221" => {
                // RPL_UMODEIS: <me> :<modes>
                if let Some(m) = msg.params.last() {
                    self.usermodes = parse_umodes(m);
                }
            }
            "311" | "312" | "313" | "317" | "319" | "301" | "314" | "369" | "318" | "352"
            | "315" => self.handle_whois_numeric(cmd, &msg),
            "353" => {
                // RPL_NAMREPLY: <me> <symbol> <channel> :<names> — big
                // channels split over several 353 lines, so MERGE each
                // chunk rather than replace. Channels we're not joined to
                // are ignored (tab opens on our own JOIN echo).
                if msg.params.len() >= 4 {
                    let chan = msg.params[2].clone();
                    let names = msg.params[3].clone();
                    let parsed = parse_names(&names, &self.prefix_table);
                    if let Some(ch) = self.channel_mut(&chan) {
                        let mut changed = false;
                        for user in parsed {
                            changed |= ch.users.insert(user);
                        }
                        if changed {
                            ch.users_generation = ch.users_generation.wrapping_add(1);
                        }
                    }
                }
            }
            "366" => {
                // RPL_ENDOFNAMES — nothing to do
            }
            "367" | "346" | "348" | "368" | "347" | "349" => {
                self.handle_mask_list_numeric(cmd, &msg)
            }
            "324" => {
                // RPL_CHANNELMODEIS: <me> <chan> <modes> [args…]
                if msg.params.len() >= 3 {
                    let chan = msg.params[1].clone();
                    let mut modes = msg.params[2].clone();
                    // include mode arguments (e.g. a key) for the full picture
                    for a in &msg.params[3..] {
                        modes.push(' ');
                        modes.push_str(a);
                    }
                    if let Some(ch) = self.channel_mut(&chan) {
                        ch.modes.clone_from(&modes);
                    }
                    self.push_channel_line(&chan, format!("*** Channel modes: {modes}"));
                }
            }
            "329" => {
                // RPL_CREATIONTIME: <me> <chan> <unix-time>
                if msg.params.len() >= 3 {
                    let chan = msg.params[1].clone();
                    let ts = msg.params[2].parse().ok();
                    if let Some(ch) = self.channel_mut(&chan) {
                        ch.created = ts;
                    }
                }
            }
            "321" => {
                // RPL_LISTSTART
                self.channel_list.clear();
                self.channel_list_revision += 1;
                self.channel_list_complete = false;
                self.channel_filter.clear();
            }
            "322" => {
                // RPL_LIST: <me> <channel> <visible-users> :<topic> — some
                // ircds prepend modes to the topic (`[+nt] topic …`), split
                // into their own column
                if msg.params.len() >= 3 {
                    let name = msg.params[1].clone();
                    let users = msg.params[2].parse().unwrap_or(0);
                    let topic = msg.params.get(3).cloned().unwrap_or_default();
                    let (modes, topic) = split_list_topic(&topic);
                    self.channel_list.push(ListEntry {
                        name,
                        users,
                        modes: modes.unwrap_or_default(),
                        topic,
                    });
                    self.channel_list_revision += 1;
                }
            }
            "323" => {
                // RPL_LISTEND
                self.channel_list_complete = true;
                if self.channel_list_open && !self.channel_list.is_empty() {
                    *g.active = Tab::ChannelList(self.id);
                }
            }
            "PING" => {
                // RFC 2812 §3.7.3 — conn.rs already answers with PONG;
                // shown in the server view only when the user asked
                if g.show_pings {
                    let payload = msg.params.join(" ");
                    if nick.is_empty() {
                        self.push_log(format!("*** PING {payload}"));
                    } else if payload.is_empty() {
                        self.push_log(format!("*** PING from {nick}"));
                    } else {
                        self.push_log(format!("*** PING from {nick}: {payload}"));
                    }
                }
            }
            "PONG" => {
                let token = msg.params.last().map(String::as_str);
                if !self.take_lag_pong(token, std::time::Instant::now()) {
                    let text = msg.params.join(" ");
                    self.push_log(format!("*** PONG {text}"));
                }
            }
            "ERROR" => {
                // RFC 2812 §3.5.4 — fatal error, connection drops right after
                let text = msg.params.first().cloned().unwrap_or_default();
                // Already quitting: the user's own /quit or Disconnect (the
                // server answers it with ERROR :Closing Link), or a 464/465
                // whose Auth alert says more than this one would.
                let expected = self.manual_quit;
                if is_ban_reason(&text) {
                    // don't auto-reconnect into a K/G/Z-line
                    self.manual_quit = true;
                }
                self.status = format!("Error: {text}");
                if !expected {
                    self.raise_alert(
                        AlertKind::Connection,
                        format!("Server closed the link: {text}"),
                    );
                }
                self.push_log(format!("*** ERROR: {text}"));
            }
            "WALLOPS" => {
                // RFC 2812 §4.6 — operator message to every user
                let text = msg.params.first().cloned().unwrap_or_default();
                let from = if nick.is_empty() {
                    "an operator".to_string()
                } else {
                    nick
                };
                self.push_log(format!("*** Wallops from {from}: {text}"));
            }
            // IRCv3 invite-notify: someone else invited to a channel we're
            // in. Shown there; it is not an invite for us to answer
            "INVITE"
                if msg
                    .params
                    .first()
                    .is_some_and(|invitee| !self.ci_eq(invitee, &self.current_nick)) =>
            {
                if let [invitee, channel, ..] = msg.params.as_slice() {
                    let from = if nick.is_empty() { "someone" } else { &nick };
                    let line = format!("*** {from} invited {invitee} to {channel}");
                    self.push_channel_event_nick(channel, from, line);
                }
            }
            "INVITE" => {
                // RFC 2812 §3.2.7 — <me> <channel>
                if msg.params.len() >= 2 {
                    let channel = msg.params[1].clone();
                    let from = if nick.is_empty() {
                        "someone".to_string()
                    } else {
                        nick
                    };
                    // one pending invite per channel, and a bounded
                    // number overall — anyone can send INVITEs, and the
                    // server tab renders every pending one each frame
                    let mode = self.casemapping_mode();
                    self.pending_invites
                        .retain(|i| !eq_folded(&i.channel, &channel, mode));
                    self.pending_invites.push(Invite {
                        from: from.clone(),
                        channel: channel.clone(),
                    });
                    if self.pending_invites.len() > MAX_PENDING_INVITES {
                        let excess = self.pending_invites.len() - MAX_PENDING_INVITES;
                        self.pending_invites.drain(..excess);
                    }
                    self.push_log(format!("*** {from} invites you to {channel}"));
                }
            }
            "PRIVMSG" | "NOTICE" => {
                if let Some(target) = msg.params.first() {
                    let text = msg.params.get(1).cloned().unwrap_or_default();
                    // what NickServ says is also read for the setup
                    // assistant and the identify-then-join hold; it is
                    // still shown below like any notice
                    if cmd == "NOTICE" && nick.eq_ignore_ascii_case("NickServ") {
                        self.note_nickserv_reply(&text, g);
                    }
                    // stripped lazily, at most once: the XDCC scraper and
                    // the mention check below both want the mIRC-stripped
                    // body, so share one copy
                    let mut plain: Option<String> = None;
                    // DCC (beyond RFC 2812): `\x01DCC …\x01` is a direct
                    // chat/file offer, not a message — hand to the DCC
                    // manager and never open a DM tab; mirror into an
                    // already-open DM with this peer if one exists (e.g. an
                    // XDCC pack double-click — see IrcApp::request_xdcc_pack)
                    if let Some((ctcp_cmd, ctcp_args)) = parse_ctcp(&text) {
                        if ctcp_cmd.eq_ignore_ascii_case("DCC") {
                            // an offer is a PRIVMSG to us alone. One sent to
                            // a channel would reach every member at once —
                            // and be auto-accepted by each who has it on
                            if cmd != "PRIVMSG" || !self.ci_eq(target, &self.current_nick) {
                                self.push_log(format!(
                                    "*** Ignored a DCC offer from {nick} sent to {target}"
                                ));
                                return;
                            }
                            let handled = g.dcc.handle_dcc_ctcp(self.id, &nick, ctcp_args);
                            if let Some(reply) = handled.reply {
                                self.send_raw(reply);
                            }
                            let desc = handled.line;
                            if !desc.is_empty() {
                                let line = format!("*** {desc}");
                                if let Some(dm) = self.dm_index(&nick) {
                                    self.dms[dm].push_line(line);
                                } else {
                                    self.push_log(line);
                                }
                            }
                            return;
                        }
                    }
                    // XDCC pack-list scraping (beyond RFC 2812): iroffer
                    // bots re-announce their catalogue as channel PRIVMSGs
                    // shaped `#<pack> <gets>x [<size>] <filename>`. Offer
                    // every channel line (never DMs/notices) to the pack
                    // store; it recognises the shape itself and ignores
                    // everything else, so this never affects what renders below
                    if cmd == "PRIVMSG" && self.channel_index(target).is_some() {
                        // borrowed, not cloned: g and self are disjoint
                        let network = if self.name.trim().is_empty() {
                            &self.host
                        } else {
                            &self.name
                        };
                        g.xdcc.observe(
                            self.server_key(),
                            network,
                            target,
                            &nick,
                            plain.get_or_insert_with(|| strip_mirc_codes(&text)),
                        );
                    }
                    // CTCP (beyond RFC 2812): ACTION renders as `* nick …`;
                    // other CTCP payloads render with \x01 stripped so they
                    // never show as raw control characters
                    let channel_idx = self.channel_index(target);
                    // a private line we sent ourselves (a bouncer replaying
                    // our side of a conversation) belongs to the recipient's
                    // DM, not a DM named after us
                    let from_us = self.ci_eq(&nick, &self.current_nick);
                    let peer = if from_us && channel_idx.is_none() {
                        target.clone()
                    } else {
                        nick.clone()
                    };
                    let dm_idx = self.dm_index(&peer);
                    // what the line IS, decided here; where it goes, below
                    let entry = match parse_ctcp(&text) {
                        Some((ctcp_cmd, ctcp_args)) if ctcp_cmd.eq_ignore_ascii_case("ACTION") => {
                            Entry::Action {
                                nick: nick.clone(),
                                text: ctcp_args.to_string(),
                            }
                        }
                        Some((ctcp_cmd, ctcp_args)) => {
                            let inner = if ctcp_args.is_empty() {
                                ctcp_cmd.to_string()
                            } else {
                                format!("{ctcp_cmd} {ctcp_args}")
                            };
                            // the sender's text never opens the line: it
                            // would become the `[tag]`, so a CTCP named
                            // `error` would pass for one of our own errors
                            let tag = if cmd == "NOTICE" {
                                "CTCP reply"
                            } else {
                                "CTCP"
                            };
                            Entry::Line(format!("[{tag}] {nick}: {inner}"))
                        }
                        None if cmd == "NOTICE" => Entry::Line(format!("-{nick}: {text} -")),
                        None => Entry::Chat {
                            nick: nick.clone(),
                            text: text.clone(),
                        },
                    };
                    // the server's own IRCv3 server-time when sent, so
                    // replayed scrollback keeps its original times
                    let at = msg
                        .server_time()
                        .unwrap_or_else(crate::transcript::now_secs);
                    if let Some(i) = channel_idx {
                        self.channels[i].transcript.append(at, &entry);
                        let is_text = matches!(entry, Entry::Chat { .. } | Entry::Action { .. });
                        let is_background = *g.active != Tab::Channel(self.id, self.channels[i].id);
                        if is_text && is_background && !self.ci_eq(&nick, &self.current_nick) {
                            let mentioned = contains_nick(
                                plain.get_or_insert_with(|| strip_mirc_codes(&text)),
                                &self.current_nick,
                                self.casemapping_mode(),
                            );
                            if mentioned {
                                self.channels[i].activity.promote_mention();
                                *g.attention_pending = true;
                            } else {
                                self.channels[i].activity.promote_message();
                            }
                        }
                    } else if let Some(dm) = dm_idx {
                        // a private message from someone with an open DM tab
                        self.dms[dm].transcript.append(at, &entry);
                        if matches!(entry, Entry::Chat { .. } | Entry::Action { .. })
                            && *g.active != Tab::Private(self.id, self.dms[dm].id)
                            && !self.ci_eq(&nick, &self.current_nick)
                        {
                            self.dms[dm].activity.promote_message();
                        }
                    } else {
                        // a PM, notice or CTCP with no open tab yet: open
                        // one named after the sender. Notices from the
                        // server itself (no `nick!user@host` prefix) and
                        // NickServ's — which the setup assistant reads in
                        // the server log — stay there
                        let is_to_us = self.ci_eq(target, &self.current_nick);
                        let from_user = msg.prefix.as_deref().is_some_and(|p| p.contains('!'));
                        let wants_dm = (is_to_us || from_us)
                            && !peer.is_empty()
                            && (cmd == "PRIVMSG"
                                || (from_user && !peer.eq_ignore_ascii_case("NickServ")));
                        let room = self.dms.len() < MAX_AUTO_DMS;
                        if room {
                            self.dm_cap_hinted = false;
                        } else if wants_dm && !self.dm_cap_hinted {
                            self.dm_cap_hinted = true;
                            self.push_log(format!(
                                "*** {MAX_AUTO_DMS} private conversations are open, so new ones \
                                 show here until you close some"
                            ));
                        }
                        if wants_dm && room {
                            // open in the background — must not yank the
                            // user out of their current tab
                            let dm_id = self.ensure_dm(&peer, g, false);
                            let dm = self.dm_position(dm_id).expect("just ensured");
                            self.dms[dm].transcript.append(at, &entry);
                            if matches!(entry, Entry::Chat { .. } | Entry::Action { .. })
                                && *g.active != Tab::Private(self.id, dm_id)
                                && !from_us
                            {
                                self.dms[dm].activity.promote_message();
                            }
                        } else {
                            // server and NickServ notices, and messages to
                            // other targets, land in the server log
                            if matches!(entry, Entry::Chat { .. } | Entry::Action { .. })
                                && *g.active != Tab::Server(self.id)
                                && !self.ci_eq(&nick, &self.current_nick)
                            {
                                self.activity.promote_message();
                            }
                            let tag = if cmd == "NOTICE" { "-" } else { "*" };
                            let shown = match &entry {
                                Entry::Chat { text, .. } => text.clone(),
                                Entry::Action { nick, text } => format!("* {nick} {text}"),
                                Entry::Line(l) => l.clone(),
                            };
                            self.push_log(format!("[{tag}] {nick} {target}: {shown}"));
                        }
                    }
                }
            }
            // 421 ERR_UNKNOWNCOMMAND, but UnrealIRCd's restrict-commands
            // module reuses it for a command that's merely refused *for
            // now*, with the real reason in the trailing param
            // ("You must be connected for at least <N> seconds..."). When
            // that's a LIST we asked for, arm an automatic retry (fired by
            // IrcApp::tick) instead of making the user ask again
            // RPL_USERHOST answering our own registration-time probe
            "302" if self.userhost_probe => {
                self.userhost_probe = false;
                let reply = msg.params.last().map_or("", String::as_str);
                if let Some(host) =
                    userhost_host(reply, |nick| self.ci_eq(nick, &self.current_nick))
                {
                    g.dcc.learn_public_host(host);
                }
            }
            "421" if self.channel_list_open => {
                let blocked = msg.params.get(1).cloned().unwrap_or_default();
                let reason = msg.params.get(2).map_or("", String::as_str);
                match parse_connect_delay_reason(reason) {
                    Some(secs) if blocked.eq_ignore_ascii_case("LIST") => {
                        // the delay is the server's number: cap it, or a
                        // huge one would overflow `Instant` and panic
                        let secs = secs.min(MAX_LIST_RETRY_SECS);
                        self.list_retry_at =
                            Some(std::time::Instant::now() + std::time::Duration::from_secs(secs));
                        self.push_log(format!(
                            "*** LIST needs {secs}s connected first — retrying automatically once that's up."
                        ));
                    }
                    _ => match humanize_numeric(cmd, &msg.params) {
                        Some(l) => self.push_log(l),
                        None => self.push_log(line.to_string()),
                    },
                }
            }
            // a JOIN the server refused, for a channel whose tab was opened
            // optimistically: say why in that tab, not the server log, and
            // take our nick back out of its user list
            "403" | "405" | "437" | "471" | "473" | "474" | "475" | "476" | "477" | "489"
            | "520"
                if msg
                    .params
                    .get(1)
                    .is_some_and(|c| self.channel_index(c).is_some()) =>
            {
                let chan = msg.params[1].clone();
                let text = humanize_numeric(cmd, &msg.params).unwrap_or_else(|| line.to_string());
                let me = self.current_nick.clone();
                self.remove_user_from_channel(&chan, &me);
                let session = self.id;
                if let Some(ch) = self.channel_mut(&chan) {
                    ch.push_line(text);
                    if *g.active != Tab::Channel(session, ch.id) {
                        ch.activity.promote_message();
                    }
                }
                if cmd == "477" {
                    self.needs_registered_nick(&chan);
                }
            }
            // ERR_NEEDREGGEDNICK for a channel with no tab (a /join typed
            // before the tab opened, or one the server refused outright)
            "477" => {
                match humanize_numeric(cmd, &msg.params) {
                    Some(l) => self.push_log(l),
                    None => self.push_log(line.to_string()),
                }
                if let Some(chan) = msg.params.get(1) {
                    let chan = chan.clone();
                    self.needs_registered_nick(&chan);
                }
            }
            // RPL_LOGGEDIN: services logged us in — by SASL during
            // registration, or after a NickServ IDENTIFY/REGISTER
            "900" => {
                match humanize_numeric(cmd, &msg.params) {
                    Some(l) => self.push_log(l),
                    None => self.push_log(line.to_string()),
                }
                let text = msg.params.last().cloned().unwrap_or_default();
                self.note_nickserv_reply(&text, g);
            }
            _ if cmd.len() == 3 && cmd.bytes().all(|b| b.is_ascii_digit()) => {
                // any other numeric: render readably, fall back to raw line
                match humanize_numeric(cmd, &msg.params) {
                    Some(line) => self.push_log(line),
                    None => self.push_log(line.to_string()),
                }
            }
            _ => {
                self.push_log(line.to_string());
            }
        }
    }
}

/// `line` without its IRCv3 `@tags` block, for showing a raw line: the
/// tags are metadata (`time`, `msgid`, …), not part of what was said.
fn without_tags(line: &str) -> &str {
    match line.strip_prefix('@') {
        Some(tagged) => tagged
            .split_once(' ')
            .map_or(line, |(_, rest)| rest.trim_start()),
        None => line,
    }
}

/// The host in an RPL_USERHOST (`302`) reply for the nick `is_nick`
/// accepts. The reply lists `nick[*]=(+|-)user@host` entries, `*` marking
/// an operator and `+`/`-` here/away.
pub(crate) fn userhost_host(reply: &str, is_nick: impl Fn(&str) -> bool) -> Option<&str> {
    reply.split_whitespace().find_map(|entry| {
        let (nick, value) = entry.split_once('=')?;
        if !is_nick(nick.trim_end_matches('*')) {
            return None;
        }
        let (_, host) = value.split_once('@')?;
        (!host.is_empty()).then_some(host)
    })
}
