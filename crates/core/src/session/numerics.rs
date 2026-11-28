//! The grouped numeric-reply handlers [`super::ServerSession::route_line`]
//! dispatches to: the registration banner and MOTD, membership events,
//! WHOIS/WHO/WHOWAS, and the channel mask lists.

use crate::config::MotdDisplay;
use crate::format::parse_prefix_token;
use crate::model::{Global, MaskEntry, MaskListKind, Tab, WhoEntry, WhoisInfo};
use irc_proto::IrcMessage;

use super::ServerSession;

/// WHO replies kept for the result table. A `/who *` on a large network
/// answers with one `352` per visible user, tens of thousands of them;
/// the rest are counted in `who_dropped`, not stored.
pub(crate) const MAX_WHO_ROWS: usize = 5_000;

impl ServerSession {
    /// Registration banner + MOTD (`005` ISUPPORT, `375`/`372`/`376`/`422`
    /// MOTD, `001` welcome) — grouped because they're all one-time,
    /// connection-lifecycle events fired in this order at registration.
    pub(super) fn handle_banner_numeric(
        &mut self,
        cmd: &str,
        msg: &IrcMessage,
        line: &str,
        g: &mut Global,
    ) {
        match cmd {
            "005" => {
                // RPL_ISUPPORT (beyond RFC 2812): KEY=VALUE / bare-flag
                // tokens (CASEMAPPING, PREFIX, NICKLEN, CHANTYPES, MODES,
                // …). Last param is the "are supported" note — skip it.
                let tokens: Vec<String> = msg
                    .params
                    .iter()
                    .skip(1)
                    .take(msg.params.len().saturating_sub(2))
                    .cloned()
                    .collect();
                for tok in &tokens {
                    if let Some((k, v)) = tok.split_once('=') {
                        self.isupport.insert(k.to_uppercase(), v.to_string());
                    } else {
                        self.isupport.insert(tok.to_uppercase(), String::new());
                    }
                }
                let mode = self.casemapping_mode();
                for channel in &mut self.channels {
                    if channel.users.set_casemapping(mode) {
                        channel.users_generation = channel.users_generation.wrapping_add(1);
                    }
                }
                // server's PREFIX table replaces the hardcoded default
                if let Some(v) = self.isupport.get("PREFIX") {
                    if let Some(table) = parse_prefix_token(v) {
                        self.prefix_table = table;
                    }
                }
                if !tokens.is_empty() {
                    self.push_log(format!("*** Server supports: {}", tokens.join(" ")));
                }
            }
            "375" => {
                // RPL_MOTDSTART
                self.motd.clear();
            }
            "372" => {
                // RPL_MOTD — one line (trailing text)
                if let Some(t) = msg.params.last() {
                    self.motd.push(t.clone());
                    // "In the server text" mode writes each line as it arrives
                    if g.motd_display == MotdDisplay::Inline {
                        self.push_log(t.clone());
                    }
                }
            }
            "376" => {
                // RPL_ENDOFMOTD — block complete; server tab renders it as
                // a bordered panel until dismissed
                if self.motd.is_empty() {
                    self.push_log("*** No message of the day available".into());
                } else {
                    self.push_log(format!(
                        "*** Message of the day received ({} line(s))",
                        self.motd.len()
                    ));
                    if g.motd_display == MotdDisplay::Tab {
                        self.motd_open = true;
                    }
                }
            }
            "422" => {
                // RPL_NOMOTD
                self.motd.clear();
                self.push_log("*** No message of the day available".into());
            }
            "001" => {
                // RPL_WELCOME — param 0 is our nick on this server; this is
                // the moment registration actually completes
                if let Some(n) = msg.params.first() {
                    self.current_nick.clone_from(n);
                }
                self.registered = true;
                // a successful registration ends the backoff: the next drop
                // starts again from the shortest delay
                self.reconnect_attempts = 0;
                self.status = "Connected".into();
                // rejoin: channels open before a disconnect, or ones
                // picked in the startup rejoin dialog. User lists are
                // stale and get repopulated by fresh 353s.
                let mut targets = std::mem::take(&mut self.reconnect_targets);
                targets.extend(std::mem::take(&mut self.startup_rejoins));
                // auto-join channels JOIN on every registration; dedupe
                // against reconnect/dialog targets
                if !self.auto_join.is_empty() {
                    for c in &self.auto_join {
                        if !targets.iter().any(|t| self.ci_eq(t, c)) {
                            targets.push(c.clone());
                        }
                    }
                }
                // with a NickServ password, joins wait until identified —
                // a +R channel would refuse us otherwise
                let targets = self.identify_on_welcome(targets);
                if !targets.is_empty() {
                    self.rejoin_channels(&targets, g);
                }
                // behind a router our own address is a LAN one; the server
                // knows the public one DCC peers must connect to
                if g.dcc.wants_public_ip() {
                    self.send_raw(format!("USERHOST {}\r\n", self.current_nick));
                    self.userhost_probe = true;
                }
                self.push_log(line.to_string());
            }
            // unreachable via the dispatch above; not a panic since the
            // value comes off the wire — loud in debug, ignored in release
            other => debug_assert!(
                false,
                "unrouted command {other} reached handle_banner_numeric"
            ),
        }
    }

    /// Channel membership events (RFC 2812 §3.2/§3.5): `JOIN`, `PART`,
    /// `QUIT`, `NICK`, `KICK`, `KILL` all update a channel's user list and
    /// log a `***` transcript line.
    pub(super) fn handle_membership_event(
        &mut self,
        cmd: &str,
        msg: &IrcMessage,
        nick: &str,
        g: &mut Global,
    ) {
        match cmd {
            "JOIN" => {
                if let Some(chan) = msg.params.first() {
                    self.ensure_channel(chan, nick, g, true);
                    // IRCv3 extended-join: `JOIN <chan> <account> :<realname>`
                    if msg.params.len() >= 3 && self.has_cap("extended-join") {
                        self.set_member_account(nick, &msg.params[1]);
                    }
                    // our own JOIN echo is authoritative for the restart rejoin dialog
                    if self.ci_eq(nick, &self.current_nick) {
                        self.remember_channel(chan, g);
                    }
                    self.push_channel_event_nick(chan, nick, format!("*** {nick} joined"));
                }
            }
            "PART" => {
                if let Some(chan) = msg.params.first() {
                    // our own PART echo (or a forced part): close the tab
                    if self.ci_eq(nick, &self.current_nick) {
                        self.forget_channel(chan, g);
                        if let Some(id) = self.channel_index(chan).map(|idx| self.channels[idx].id)
                        {
                            self.close_tab(Tab::Channel(self.id, id), g);
                        }
                    } else {
                        self.remove_user_from_channel(chan, nick);
                        self.push_channel_event_nick(chan, nick, format!("*** {nick} left"));
                    }
                }
            }
            "QUIT" => {
                let reason = msg.params.first().cloned().unwrap_or_default();
                // network-wide: announce only in channels where the user
                // was actually a member (mirrors the NICK guard)
                for chan in self.channel_names() {
                    let mut was_present = false;
                    if let Some(ch) = self.channel_mut(&chan) {
                        was_present = ch.users.remove(nick);
                        ch.users_generation = ch.users_generation.wrapping_add(1);
                    }
                    if was_present {
                        self.push_channel_event_nick(
                            &chan,
                            nick,
                            format!("*** {nick} quit ({reason})"),
                        );
                    }
                }
            }
            "NICK" => {
                if let Some(newnick) = msg.params.first() {
                    for chan in self.channel_names() {
                        if let Some(ch) = self.channel_mut(&chan) {
                            if ch.users.rename(nick, newnick) {
                                ch.users_generation = ch.users_generation.wrapping_add(1);
                                // announce only where the user was a member (mirrors QUIT)
                                ch.push_line_with_nick(
                                    nick,
                                    format!("*** {nick} is now known as {newnick}"),
                                );
                            }
                        }
                    }
                    // rename any open DM with this user
                    if let Some(pos) = self.dm_index(nick) {
                        match self.dm_index(newnick).filter(|&other| other != pos) {
                            // a DM with the new nick is already open: fold
                            // this one into it rather than show two tabs
                            // for one person
                            Some(other) => self.merge_dm_into(pos, other, nick, newnick, g),
                            None => self.dms[pos].nick.clone_from(newnick),
                        }
                    }
                    if self.ci_eq(nick, &self.current_nick) {
                        self.current_nick.clone_from(newnick);
                    }
                }
            }
            "KICK" => {
                if msg.params.len() >= 2 {
                    let (chan, victim) = (msg.params[0].clone(), msg.params[1].clone());
                    if self.ci_eq(&victim, &self.current_nick) {
                        // we were kicked: record it and close the tab
                        self.push_log(format!("*** You were kicked from {chan} by {nick}"));
                        if let Some(id) = self.channel_index(&chan).map(|idx| self.channels[idx].id)
                        {
                            self.close_tab(Tab::Channel(self.id, id), g);
                        }
                    } else {
                        self.remove_user_from_channel(&chan, &victim);
                        self.push_channel_event_nick(
                            &chan,
                            &victim,
                            format!(
                                "*** {} was kicked by {} ({})",
                                victim,
                                nick,
                                msg.params.get(2).cloned().unwrap_or_default()
                            ),
                        );
                    }
                }
            }
            "KILL" => {
                // RFC 2812 §3.5.1 — being killed ourselves is prominent;
                // the server closes the connection right after, which
                // surfaces Disconnected
                if let Some(victim) = msg.params.first() {
                    let reason = msg.params.get(1).cloned().unwrap_or_default();
                    let killer = if nick.is_empty() {
                        "an operator".to_string()
                    } else {
                        nick.to_string()
                    };
                    if self.ci_eq(victim, &self.current_nick) {
                        self.push_log(format!("*** You were killed by {killer} ({reason})"));
                    } else {
                        // remove from every shared channel (like QUIT), log
                        // only where they were actually present
                        for chan in self.channel_names() {
                            let mut was_present = false;
                            if let Some(ch) = self.channel_mut(&chan) {
                                was_present = ch.users.remove(victim);
                                ch.users_generation = ch.users_generation.wrapping_add(1);
                            }
                            if was_present {
                                self.push_channel_event_nick(
                                    &chan,
                                    victim,
                                    format!("*** {victim} was killed by {killer} ({reason})"),
                                );
                            }
                        }
                    }
                }
            }
            other => debug_assert!(
                false,
                "unrouted command {other} reached handle_membership_event"
            ),
        }
    }

    /// WHOIS / WHO / WHOWAS numerics (RFC 2812 §3.6/§3.4): the `311`-`319`,
    /// `301`, `314`, `369`, `352`, `315` replies that build up the WHOIS
    /// info block and the WHO results table.
    pub(super) fn handle_whois_numeric(&mut self, cmd: &str, msg: &IrcMessage) {
        match cmd {
            "311" => {
                // RPL_WHOISUSER: <me> <nick> <user> <host> * :<realname>
                if msg.params.len() >= 6 {
                    let mut info = WhoisInfo {
                        nick: msg.params[1].clone(),
                        user: msg.params[2].clone(),
                        host: msg.params[3].clone(),
                        realname: msg.params[5].clone(),
                        ..Default::default()
                    };
                    // merge into any already-accumulated block (e.g. from 301)
                    if let Some(buf) = self.whois_buf.take() {
                        if !buf.away.is_none() {
                            info.away = buf.away;
                        }
                    }
                    self.whois_buf = Some(info);
                }
            }
            "312" => {
                // RPL_WHOISSERVER: <me> <nick> <server> :<serverinfo>
                if msg.params.len() >= 3 {
                    if let Some(buf) = self.whois_buf.as_mut() {
                        buf.server.clone_from(&msg.params[2]);
                        buf.server_info = msg.params.get(3).cloned().unwrap_or_default();
                    } else if let Some(buf) = self.whowas_buf.as_mut() {
                        buf.server.clone_from(&msg.params[2]);
                        buf.server_info = msg.params.get(3).cloned().unwrap_or_default();
                    }
                }
            }
            "313" => {
                // RPL_WHOISOPERATOR
                if let Some(buf) = self.whois_buf.as_mut() {
                    buf.operator = true;
                }
            }
            "317" => {
                // RPL_WHOISIDLE: <me> <nick> <idle-seconds> <signon-time>
                if msg.params.len() >= 3 {
                    if let Some(buf) = self.whois_buf.as_mut() {
                        buf.idle_secs = msg.params[2].parse().ok();
                    } else if let Some(buf) = self.whowas_buf.as_mut() {
                        buf.idle_secs = msg.params[2].parse().ok();
                    }
                }
            }
            "319" => {
                // RPL_WHOISCHANNELS: <me> <nick> :<channels>
                if msg.params.len() >= 3 {
                    if let Some(buf) = self.whois_buf.as_mut() {
                        buf.channels.clone_from(&msg.params[2]);
                    }
                }
            }
            "301" => {
                // RPL_AWAY — attach to an in-progress WHOIS, else log plainly
                if msg.params.len() >= 3 {
                    let away = msg.params[2].clone();
                    match self.whois_buf.as_mut() {
                        Some(buf) => buf.away = Some(away.clone()),
                        None => {
                            let nick = msg.params[1].clone();
                            self.push_log(format!("*** {nick} is away: {away}"));
                        }
                    }
                }
            }
            "314" => {
                // RPL_WHOWASUSER — same shape as 311
                if msg.params.len() >= 6 {
                    self.whowas_buf = Some(WhoisInfo {
                        nick: msg.params[1].clone(),
                        user: msg.params[2].clone(),
                        host: msg.params[3].clone(),
                        realname: msg.params[5].clone(),
                        ..Default::default()
                    });
                }
            }
            "369" => {
                // RPL_ENDOFWHOWAS
                if let Some(buf) = self.whowas_buf.take() {
                    self.last_whowas = Some(buf);
                }
            }
            "318" => {
                // RPL_ENDOFWHOIS
                if let Some(buf) = self.whois_buf.take() {
                    self.last_whois = Some(buf);
                }
            }
            "352" => {
                // RPL_WHOREPLY: <me> <channel> <user> <host> <server> <nick>
                //                <flags> :<hops> <realname>
                if msg.params.len() >= 8 && self.who_rows.len() >= MAX_WHO_ROWS {
                    self.who_dropped += 1;
                } else if msg.params.len() >= 8 {
                    self.who_rows.push(WhoEntry {
                        channel: msg.params[1].clone(),
                        user: msg.params[2].clone(),
                        host: msg.params[3].clone(),
                        server: msg.params[4].clone(),
                        nick: msg.params[5].clone(),
                        flags: msg.params[6].clone(),
                        // trailing is "<hops> <realname>"; drop the hop count
                        realname: msg
                            .params
                            .get(7)
                            .cloned()
                            .unwrap_or_default()
                            .split(' ')
                            .skip(1)
                            .collect::<Vec<_>>()
                            .join(" "),
                    });
                }
            }
            "315" => {
                // RPL_ENDOFWHO
            }
            other => debug_assert!(
                false,
                "unrouted command {other} reached handle_whois_numeric"
            ),
        }
    }

    /// Mask-list numerics (beyond RFC 2812): ban (`367`/`368`), invite-mask
    /// (`346`/`347`) and exception (`348`/`349`) lists, each a stream of
    /// entries followed by an end-of-list marker.
    pub(super) fn handle_mask_list_numeric(&mut self, cmd: &str, msg: &IrcMessage) {
        match cmd {
            "367" | "346" | "348" => {
                // RPL_BANLIST/INVITELIST/EXCEPTLIST: <me> <chan> <mask>
                // [<setter> <time>] — one line per mask
                if msg.params.len() >= 3 {
                    let chan = msg.params[1].clone();
                    let (kind, label) = if cmd == "367" {
                        (MaskListKind::Ban, "Ban")
                    } else if cmd == "346" {
                        (MaskListKind::Invite, "Invite mask")
                    } else {
                        (MaskListKind::Exception, "Exception")
                    };
                    let mask = msg.params[2].clone();
                    let setter = msg.params.get(3).cloned().unwrap_or_default();
                    // listed in the transcript, not a panel; the stored list
                    // only backs Unban's mask matching
                    let line = if setter.is_empty() {
                        format!("*** {label}: {mask}")
                    } else {
                        format!("*** {label}: {mask} (set by {setter})")
                    };
                    if let Some(ch) = self.channel_mut(&chan) {
                        ch.receive_mask(
                            kind,
                            MaskEntry {
                                mask,
                                setter,
                                time: msg.params.get(4).and_then(|t| t.parse().ok()),
                            },
                        );
                        ch.push_line(line);
                    }
                }
            }
            "368" | "347" | "349" => {
                // RPL_ENDOFBANLIST/INVITELIST/EXCEPTLIST: block complete —
                // summarize in the transcript
                if let Some(chan) = msg.params.get(1) {
                    let (kind, label) = if cmd == "368" {
                        (MaskListKind::Ban, "ban list")
                    } else if cmd == "347" {
                        (MaskListKind::Invite, "invite list")
                    } else {
                        (MaskListKind::Exception, "exception list")
                    };
                    if let Some(ch) = self.channel_mut(chan) {
                        ch.end_mask_list(kind);
                        let n = ch.mask_list_mut(kind).len();
                        let plural = if n == 1 { "entry" } else { "entries" };
                        self.push_channel_line(chan, format!("*** End of {label} ({n} {plural})"));
                    }
                }
            }
            other => debug_assert!(
                false,
                "unrouted command {other} reached handle_mask_list_numeric"
            ),
        }
    }
}
