//! IRCv3 on the session side: which capabilities the server enabled, and
//! the messages they bring — `AWAY` (away-notify), `ACCOUNT`
//! (account-notify), the account on an extended `JOIN`, `CHGHOST`, and
//! netsplit/netjoin `BATCH`es summarised one line per channel.
//!
//! The socket thread negotiates (`conn::sasl`); this only observes the
//! outcome, so it never sends anything itself.

use irc_proto::IrcMessage;

use super::ServerSession;

/// Batches open at once; a server that opens more without closing them is
/// misbehaving, and the oldest are forgotten rather than kept forever.
const MAX_OPEN_BATCHES: usize = 16;
/// Nicks named in one channel's netsplit/netjoin summary; the rest are
/// counted.
const MAX_BATCH_NICKS_SHOWN: usize = 20;

/// What an open `BATCH` is, as far as this client acts on it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum BatchKind {
    /// `netsplit <server> <server>`: the QUITs inside are summarised.
    Netsplit,
    /// `netjoin <server> <server>`: the JOINs inside are summarised.
    Netjoin,
    /// Any other type: its messages route as if unbatched.
    Other,
}

/// A `BATCH +<ref>` not yet closed by its `BATCH -<ref>`.
#[derive(Debug, Clone)]
pub(crate) struct OpenBatch {
    reference: String,
    kind: BatchKind,
    /// The two servers a netsplit/netjoin is between, space-separated.
    servers: String,
    /// Per channel, in the order first affected: the first
    /// [`MAX_BATCH_NICKS_SHOWN`] nicks and how many there were in all.
    channels: Vec<(String, Vec<String>, usize)>,
}

impl OpenBatch {
    fn record(&mut self, channel: &str, nick: &str) {
        let entry = match self.channels.iter().position(|(c, ..)| c == channel) {
            Some(i) => &mut self.channels[i],
            None => {
                self.channels.push((channel.to_string(), Vec::new(), 0));
                self.channels.last_mut().expect("just pushed")
            }
        };
        if entry.1.len() < MAX_BATCH_NICKS_SHOWN {
            entry.1.push(nick.to_string());
        }
        entry.2 += 1;
    }
}

/// `alice, bob (+3 more)`.
fn nick_summary(shown: &[String], total: usize) -> String {
    let mut s = shown.join(", ");
    if total > shown.len() {
        s.push_str(&format!(" (+{} more)", total - shown.len()));
    }
    s
}

impl ServerSession {
    /// Whether the server acknowledged capability `cap` on this connection.
    pub fn has_cap(&self, cap: &str) -> bool {
        self.caps.iter().any(|c| c.eq_ignore_ascii_case(cap))
    }

    /// A `CAP` line: track what was enabled (`ACK`) or withdrawn (`DEL`),
    /// and say so in the server log. `LS`/`LIST`/`NEW` are the socket
    /// thread's business and stay out of the transcript.
    pub(super) fn handle_cap(&mut self, msg: &IrcMessage) {
        let sub = msg.params.get(1).map_or("", String::as_str);
        let list = msg.params.get(2..).and_then(<[String]>::last);
        let names = || {
            list.into_iter()
                .flat_map(|l| l.split_whitespace())
                .map(|c| c.split('=').next().unwrap_or(c).to_ascii_lowercase())
        };
        match sub {
            "ACK" => {
                let mut enabled = Vec::new();
                for name in names() {
                    // `-cap` in an ACK confirms that cap was turned off
                    if let Some(off) = name.strip_prefix('-') {
                        self.drop_cap(off);
                    } else if !self.has_cap(&name) {
                        enabled.push(name.clone());
                        self.caps.push(name);
                    }
                }
                if !enabled.is_empty() {
                    self.push_log(format!("*** Capabilities enabled: {}", enabled.join(" ")));
                }
            }
            "NAK" => {
                let refused: Vec<String> = names().collect();
                if !refused.is_empty() {
                    self.push_log(format!(
                        "*** The server refused capabilities: {}",
                        refused.join(" ")
                    ));
                }
            }
            "DEL" => {
                let withdrawn: Vec<String> = names().filter(|n| self.has_cap(n)).collect();
                for name in &withdrawn {
                    self.drop_cap(name);
                }
                if !withdrawn.is_empty() {
                    self.push_log(format!(
                        "*** Capabilities withdrawn: {}",
                        withdrawn.join(" ")
                    ));
                }
            }
            _ => {}
        }
    }

    /// Forget capability `cap`, and the member state only it kept current:
    /// once the server stops reporting changes, what we know goes stale.
    pub(super) fn drop_cap(&mut self, cap: &str) {
        self.caps.retain(|c| !c.eq_ignore_ascii_case(cap));
        let clear_away = cap.eq_ignore_ascii_case("away-notify");
        let clear_account = cap.eq_ignore_ascii_case("account-notify");
        if !clear_away && !clear_account {
            return;
        }
        for ch in &mut self.channels {
            let nicks: Vec<String> = ch.users.iter().map(|u| u.nick.clone()).collect();
            let mut changed = false;
            for nick in nicks {
                if clear_away {
                    changed |= ch.users.set_away(&nick, false);
                }
                if clear_account {
                    changed |= ch.users.set_account(&nick, None);
                }
            }
            if changed {
                ch.users_generation = ch.users_generation.wrapping_add(1);
            }
        }
    }

    /// `AWAY [:<message>]` (away-notify): `nick` went away, or came back
    /// when there is no message. Marked in every shared channel's member
    /// list; an open DM with them says so, since that is where it matters.
    /// The server only reports members of channels we share, so a DM peer
    /// we share none with never gets the line.
    pub(super) fn handle_away(&mut self, nick: &str, msg: &IrcMessage) {
        let reason = msg.params.first().map_or("", String::as_str);
        let away = !reason.is_empty();
        let mut changed_anywhere = false;
        for ch in &mut self.channels {
            if ch.users.set_away(nick, away) {
                ch.users_generation = ch.users_generation.wrapping_add(1);
                changed_anywhere = true;
            }
        }
        // a repeat of what the member list already shows (a new away
        // message, or the burst some servers send on join) says nothing new
        if !changed_anywhere {
            return;
        }
        if let Some(dm) = self.dm_index(nick) {
            let line = if away {
                format!("*** {nick} is away: {reason}")
            } else {
                format!("*** {nick} is back")
            };
            self.dms[dm].transcript.push_line_with_nick(nick, line);
        }
    }

    /// `ACCOUNT <account>` (account-notify): `nick` logged in to
    /// `<account>`, or out when it is `*`.
    pub(super) fn handle_account(&mut self, nick: &str, msg: &IrcMessage) {
        let Some(account) = msg.params.first() else {
            return;
        };
        self.set_member_account(nick, account);
    }

    /// Record `nick`'s account (`*`: none) in every shared channel.
    pub(super) fn set_member_account(&mut self, nick: &str, account: &str) {
        let account = (account != "*" && !account.is_empty()).then_some(account);
        for ch in &mut self.channels {
            if ch.users.set_account(nick, account) {
                ch.users_generation = ch.users_generation.wrapping_add(1);
            }
        }
    }

    /// `CHGHOST <user> <host>`: `nick`'s user or host changed. Without the
    /// capability the server would have faked a QUIT and a JOIN in every
    /// shared channel; this is the one line that replaces them.
    pub(super) fn handle_chghost(&mut self, nick: &str, msg: &IrcMessage) {
        let [user, host, ..] = msg.params.as_slice() else {
            return;
        };
        let line = format!("*** {nick} changed host to {user}@{host}");
        for chan in self.channel_names() {
            let present = self
                .channel_mut(&chan)
                .is_some_and(|ch| ch.users.by_name(nick).is_some());
            if present {
                self.push_channel_event_nick(&chan, nick, line.clone());
            }
        }
        if let Some(dm) = self.dm_index(nick) {
            self.dms[dm].transcript.push_line_with_nick(nick, line);
        }
    }

    /// `BATCH +<ref> <type> [params…]` opens a batch, `BATCH -<ref>`
    /// closes it. Netsplit and netjoin batches are summarised on close.
    pub(super) fn handle_batch(&mut self, msg: &IrcMessage) {
        let Some(tag) = msg.params.first() else {
            return;
        };
        if let Some(reference) = tag.strip_prefix('+') {
            let kind = match msg.params.get(1).map(String::as_str) {
                Some(t) if t.eq_ignore_ascii_case("netsplit") => BatchKind::Netsplit,
                Some(t) if t.eq_ignore_ascii_case("netjoin") => BatchKind::Netjoin,
                _ => BatchKind::Other,
            };
            if self.batches.len() >= MAX_OPEN_BATCHES {
                let oldest = self.batches.remove(0);
                self.finish_batch(oldest);
            }
            self.batches.push(OpenBatch {
                reference: reference.to_string(),
                kind,
                servers: msg.params.get(2..).unwrap_or_default().join(" "),
                channels: Vec::new(),
            });
        } else if let Some(reference) = tag.strip_prefix('-') {
            if let Some(i) = self.batches.iter().position(|b| b.reference == reference) {
                let batch = self.batches.remove(i);
                self.finish_batch(batch);
            }
        }
    }

    /// Absorb a message that belongs to an open netsplit/netjoin batch,
    /// applying its membership change without the per-member line. Returns
    /// `false` when the message isn't one to absorb and should route
    /// normally.
    pub(super) fn absorb_batched(&mut self, msg: &IrcMessage, nick: &str) -> bool {
        let Some(reference) = msg.tags.get("batch") else {
            return false;
        };
        let Some(bi) = self.batches.iter().position(|b| b.reference == reference) else {
            return false;
        };
        match (self.batches[bi].kind, msg.command.as_str()) {
            (BatchKind::Netsplit, "QUIT") => {
                for chan in self.channel_names() {
                    let removed = self.channel_mut(&chan).is_some_and(|ch| {
                        let removed = ch.users.remove(nick);
                        if removed {
                            ch.users_generation = ch.users_generation.wrapping_add(1);
                        }
                        removed
                    });
                    if removed {
                        self.batches[bi].record(&chan, nick);
                    }
                }
                true
            }
            (BatchKind::Netjoin, "JOIN") => {
                let Some(chan) = msg.params.first() else {
                    return true;
                };
                // a netjoin is others coming back to channels we're in;
                // one we aren't in has nothing to update
                if self.channel_index(chan).is_some() {
                    self.add_user_to_channel(chan, nick);
                    if msg.params.len() >= 3 && self.has_cap("extended-join") {
                        self.set_member_account(nick, &msg.params[1]);
                    }
                    self.batches[bi].record(chan, nick);
                }
                true
            }
            _ => false,
        }
    }

    /// Write the summary line a closed netsplit/netjoin batch leaves in each
    /// channel it touched.
    fn finish_batch(&mut self, batch: OpenBatch) {
        let verb = match batch.kind {
            BatchKind::Netsplit => "Netsplit",
            BatchKind::Netjoin => "Netjoin",
            BatchKind::Other => return,
        };
        let servers = if batch.servers.is_empty() {
            String::new()
        } else {
            format!(" ({})", batch.servers)
        };
        for (chan, shown, total) in batch.channels {
            let what = if batch.kind == BatchKind::Netsplit {
                "quit"
            } else {
                "rejoined"
            };
            let nicks = nick_summary(&shown, total);
            self.push_channel_line(
                &chan,
                format!("*** {verb}{servers}: {total} {what} — {nicks}"),
            );
        }
    }
}
