//! Outbound: the `/`-command interpreter and the wire-send helpers
//! everything else in the session writes through.

use crate::conn::Command;
use crate::format::{split_first_word, split_message_line, translate_slash};
use crate::model::{Global, Tab};

use super::ServerSession;

/// The longest `PRIVMSG`/`NOTICE` line [`ServerSession::send_line`] sends
/// in one piece: RFC 2812 §2.3's 512 bytes, less CRLF, less room for the
/// `:nick!user@host ` prefix the server adds when relaying it — without
/// that the receiving side sees the tail cut off. Longer ones are split.
pub const MESSAGE_LINE_MAX: usize = 512 - 2 - 100;

impl ServerSession {
    /// Send a wire line, appending CRLF. Anything from the first CR or LF on
    /// is dropped, so no caller can smuggle a second command onto the wire.
    /// A long `PRIVMSG`/`NOTICE` is split into several complete message
    /// lines, budgeted for the `:nick!user@host ` prefix the server adds when
    /// relaying it; any other line over RFC 2812 §2.3's 512-byte limit
    /// (510 content bytes + CRLF) is truncated. Either way a warning is
    /// logged so the user knows.
    ///
    /// Returns whether the line actually reached the connection thread.
    /// `false` means no connection or an already-exited thread —
    /// **nothing was transmitted** — so a caller that echoes the user's
    /// own text must not do so on `false`, or the message looks delivered
    /// when it wasn't. Deliberately not `#[must_use]`: most callers'
    /// failure is already visible as "not connected"; the one that matters
    /// is the echo (see `IrcApp::handle_input`). Mirrors
    /// `DccManager::send_chat_line`.
    pub fn send_line(&mut self, raw_no_crlf: String) -> bool {
        // room for CRLF
        const CONTENT_MAX: usize = 512 - 2;
        let raw = match raw_no_crlf.find(['\r', '\n']) {
            Some(i) => &raw_no_crlf[..i],
            None => raw_no_crlf.as_str(),
        };
        let (chunks, warning) = match split_message_line(raw, MESSAGE_LINE_MAX) {
            Some(chunks) if chunks.len() > 1 => {
                let note = format!(
                    "[warning] message was too long for one line — split into {}",
                    chunks.len()
                );
                (chunks, Some(note))
            }
            Some(chunks) => (chunks, None),
            None if raw.len() > CONTENT_MAX => {
                let mut cut = CONTENT_MAX;
                while !raw.is_char_boundary(cut) {
                    cut -= 1;
                }
                let note = "[warning] line was longer than 510 bytes — truncated".to_string();
                (vec![raw[..cut].to_string()], Some(note))
            }
            None => (vec![raw.to_string()], None),
        };
        for mut line in chunks {
            line.push_str("\r\n");
            // a send error means the thread exited even though conn is Some
            match &self.conn {
                Some(c) if c.cmd_tx.send(Command::Send(line)).is_ok() => {}
                _ => return false,
            }
        }
        if let Some(note) = warning {
            self.push_log(note);
        }
        true
    }

    /// Send an already-CRLF-terminated line unchanged (internal commands,
    /// replies, etc.). The caller is responsible for staying within the
    /// RFC 2812 §2.3 512-byte limit.
    pub fn send_raw(&self, raw: String) {
        if let Some(c) = &self.conn {
            let _ = c.cmd_tx.send(Command::Send(raw));
        }
    }

    /// Interpret a `/...` command.
    pub fn run_slash_command(&mut self, rest: &str, g: &mut Global) {
        let upper_cmd = rest.split(' ').next().unwrap_or("").to_uppercase();
        match upper_cmd.as_str() {
            // §3.1.7 — closes the connection (handled locally)
            "QUIT" => {
                let reason = rest.split_once(' ').map_or("", |x| x.1).trim();
                self.quit((!reason.is_empty()).then(|| reason.to_string()));
            }
            "CONNECT" | "SERVER" => {
                self.push_log("Use the Servers tab to connect.".into());
            }
            // §4.1 — sets/clears the away flag locally; 305/306 keep it
            // synced with the server. Bare /away = back.
            "AWAY" => {
                let arg = rest.split_once(' ').map_or("", |x| x.1).trim();
                if arg.is_empty() {
                    self.away = false;
                    self.send_line("AWAY".into());
                } else {
                    self.away = true;
                    self.send_line(format!("AWAY :{arg}"));
                }
            }
            // §3.2.1 — also opens a tab optimistically for each channel
            "JOIN" => {
                // `/join #a,#b key1,key2`: only the first word names channels
                let arg = rest.split_once(' ').map_or("", |x| x.1).trim();
                let chans = arg.split_whitespace().next().unwrap_or("");
                for chan in chans.split(',').filter(|s| !s.is_empty()) {
                    if chan.starts_with(['#', '&', '+', '!']) {
                        self.ensure_channel(chan, &self.current_nick.clone(), g, true);
                    }
                }
                if let Some(raw) = translate_slash(rest) {
                    self.send_line(raw);
                }
            }
            // §3.2.2 — also closes the tab(s) optimistically
            "PART" => self.handle_part_command(rest, g),
            // §3.2.6 — opens the channel browser (populated by 321/322/323)
            "LIST" => {
                self.channel_list.clear();
                self.channel_list_revision += 1;
                self.channel_list_complete = false;
                self.channel_filter.clear();
                self.channel_list_open = true;
                *g.active = Tab::ChannelList(self.id);
                if let Some(raw) = translate_slash(rest) {
                    self.send_line(raw);
                }
            }
            // §3.4.1/§3.4.2/§3.6.3 — resets previous results and remembers
            // the tab this was typed in, so the answer lands there
            "WHOIS" | "WHO" | "WHOWAS" => {
                self.whois_buf = None;
                self.last_whois = None;
                self.whowas_buf = None;
                self.last_whowas = None;
                self.who_rows.clear();
                self.who_dropped = 0;
                self.who_target = Some(self.normalize_who_target(*g.active));
                if let Some(raw) = translate_slash(rest) {
                    self.send_line(raw);
                }
            }
            // CTCP ACTION (beyond RFC 2812): `/me text` sends a framed
            // PRIVMSG to the active channel/DM and echoes it
            "ME" | "ACTION" => self.handle_me_command(rest, g),
            // DCC (beyond RFC 2812): /dcc chat <nick> offers a direct
            // chat; /dcc send <nick> <file> offers a file
            "DCC" => self.handle_dcc_command(rest, g),
            _ => {
                // everything else is a wire command
                match translate_slash(rest) {
                    // send result isn't interesting: a dead connection
                    // already shows as "disconnected"
                    Some(raw) => {
                        self.send_line(raw);
                    }
                    None => self.push_log("Usage: /msg <target> <message>".into()),
                }
            }
        }
    }

    /// `/part [#channel[,#channel2,...]] [reason]` (RFC 2812 §3.2.2):
    /// leaves the given channels (or the active one), closing their tabs.
    pub(super) fn handle_part_command(&mut self, rest: &str, g: &mut Global) {
        let rest_args = rest.split_once(' ').map_or("", |x| x.1).trim();
        let (chan_part, reason) = match rest_args.find(' ') {
            Some(i) => (&rest_args[..i], Some(rest_args[i + 1..].trim())),
            None => (rest_args, None),
        };
        // target channels: the requested list, or the active one
        let targets: Vec<String> = if chan_part.is_empty() {
            match *g.active {
                Tab::Channel(as_, id) if as_ == self.id => self
                    .channel_by_id(id)
                    .map(|c| vec![c.name.clone()])
                    .unwrap_or_default(),
                _ => Vec::new(),
            }
        } else {
            chan_part
                .split(',')
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .collect()
        };
        if targets.is_empty() {
            self.push_log("Usage: /part <#channel> (or use it in a channel tab).".into());
        } else {
            for chan in &targets {
                self.forget_channel(chan, g);
                if let Some(id) = self.channel_index(chan).map(|idx| self.channels[idx].id) {
                    self.close_tab(Tab::Channel(self.id, id), g);
                }
            }
            let mut raw = format!("PART {}", targets.join(","));
            if let Some(r) = reason.filter(|r| !r.is_empty()) {
                raw.push_str(&format!(" :{r}"));
            }
            self.send_line(raw);
        }
    }

    /// `/me <text>` (CTCP ACTION, beyond RFC 2812): sends a framed ACTION
    /// to the active channel/DM and echoes it locally.
    pub(super) fn handle_me_command(&mut self, rest: &str, g: &mut Global) {
        let text = rest.split_once(' ').map_or("", |x| x.1).trim().to_string();
        let target = match *g.active {
            Tab::Channel(as_, id) if as_ == self.id => {
                self.channel_by_id(id).map(|c| c.name.clone())
            }
            Tab::Private(as_, id) if as_ == self.id => self.dm_by_id(id).map(|d| d.nick.clone()),
            _ => None,
        };
        match target {
            Some(target) if !text.is_empty() => {
                let me = self.current_nick.clone();
                self.send_line(format!("PRIVMSG {target} :\u{1}ACTION {text}\u{1}"));
                let echo = format!("* {me} {text}");
                if self.channel_index(&target).is_some() {
                    self.push_channel_line(&target, echo);
                } else if let Some(dm) = self.dm_index(&target) {
                    self.dms[dm].push_line(echo);
                }
            }
            _ => self.push_log("Usage: /me <text> — use it in a channel or DM tab.".into()),
        }
    }

    /// `/dcc chat <nick>` / `/dcc send <nick> <file>` (beyond RFC 2812):
    /// offers a direct chat or file transfer to `nick`.
    pub(super) fn handle_dcc_command(&mut self, rest: &str, g: &mut Global) {
        let arg = rest.split_once(' ').map_or("", |x| x.1).trim();
        let (sub, subarg) = match arg.find(' ') {
            Some(i) => (&arg[..i], arg[i + 1..].trim()),
            None => (arg, ""),
        };
        match sub.to_uppercase().as_str() {
            "CHAT" => {
                if subarg.is_empty() {
                    self.push_log("Usage: /dcc chat <nick>".into());
                } else {
                    match g.dcc.offer_chat(self.id, subarg) {
                        Some((chat_idx, ctc)) => {
                            self.send_raw(ctc.raw);
                            *g.active = Tab::DccChat(chat_idx); // land on the new chat window
                            self.push_log(format!("*** DCC chat offer sent to {subarg}"));
                        }
                        None => self.push_log(
                            "[dcc] could not start a chat — no local IP or listener available"
                                .into(),
                        ),
                    }
                }
            }
            "SEND" => {
                let (peer, path) = split_first_word(subarg);
                if peer.is_empty() || path.is_empty() {
                    self.push_log("Usage: /dcc send <nick> <file path>".into());
                } else {
                    match g.dcc.offer_send(self.id, peer, path) {
                        Some((_, ctc)) => {
                            self.send_raw(ctc.raw);
                            self.push_log(format!(
                                "*** DCC send of {path} offered to {peer} — waiting for them to accept…"
                            ));
                        }
                        None => self.push_log(format!(
                            "[dcc] cannot send {path}: not a readable file, or no listener available"
                        )),
                    }
                }
            }
            _ => self.push_log("Usage: /dcc chat <nick>  |  /dcc send <nick> <file>".into()),
        }
    }
}
