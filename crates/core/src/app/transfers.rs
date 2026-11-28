//! DCC offers and XDCC download requests.

use super::*;

impl IrcApp {
    /// Accept pending DCC offer `id` (chat or send): hand it to the DCC
    /// manager, send the resulting CTCP line on the peer's session, and
    /// switch to the new chat tab for chats.
    pub fn accept_dcc_offer(&mut self, id: DccOfferId) {
        let Some(offer) = self.dcc.pending_offers.iter().find(|o| o.id == id).cloned() else {
            return;
        };
        match offer.kind.clone() {
            DccOfferKind::Chat => {
                if let Some((chat_id, ctc)) = self.dcc.accept_chat_offer(id) {
                    if let Some(s) = self.session_mut(ctc.session) {
                        s.send_raw(ctc.raw);
                    }
                    self.activate_tab(Tab::DccChat(chat_id));
                }
            }
            DccOfferKind::Send { filename, size } => {
                // accept_send_offer returns None when the download folder
                // can't be created; saying so matters, or Accept would do
                // nothing at all — indistinguishable from a missed click
                let started = self.dcc.accept_send_offer(id);
                let dir = self.dcc.download_dir.clone();
                // a resume request moves the transfer's start past 0
                let resuming = started
                    .as_ref()
                    .is_some_and(|(tid, _)| self.dcc.is_resuming(*tid));
                // the row exists but could not start (no file, no free port)
                let failed = started.as_ref().and_then(|(tid, _)| self.dcc.failure(*tid));
                let passive = if offer.is_passive() {
                    " (passive: waiting for them to connect)"
                } else {
                    ""
                };
                if let Some(s) = self.session_mut(offer.session) {
                    if let Some(why) = failed {
                        s.push_log(format!("*** Cannot receive {filename}: {why}"));
                    } else if let Some((_, line)) = &started {
                        if let Some(line) = line {
                            s.send_raw(line.raw.clone());
                        }
                        let what = if resuming {
                            " — asking to resume the part downloaded before"
                        } else {
                            ""
                        };
                        s.push_log(format!(
                            "*** Receiving {filename} ({}) from {}{what}{passive}…",
                            crate::dcc::format_size(size),
                            offer.peer
                        ));
                    } else {
                        s.push_log(format!(
                            "*** Cannot receive {filename}: the download folder {} \
                             could not be created.",
                            dir.display()
                        ));
                    }
                }
            }
        }
    }

    /// Decline pending DCC offer `id` and log it to the peer's server view.
    pub fn decline_dcc_offer(&mut self, id: DccOfferId) {
        if let Some(offer) = self.dcc.decline_offer(id) {
            if let Some(s) = self.session_mut(offer.session) {
                s.push_log(format!("*** DCC offer from {} declined", offer.peer));
            }
        }
    }

    /// The session whose `server_key(host, port, tls)` matches `key` — used
    /// to route an XDCC download request to the pack's own connection,
    /// which may not be the tab the user currently has open.
    pub fn session_index_for_server_key(&self, key: &str) -> Option<usize> {
        self.sessions.iter().position(|s| s.server_key() == key)
    }

    /// Request an XDCC pack from its bot: `PRIVMSG <bot> :xdcc send #<pack>`
    /// on the pack's own server (its channel need not be the active tab).
    /// Opens (and switches to) a DM tab with the bot so the command and any
    /// further DCC back-and-forth (offer, transfer outcome) land in one
    /// place instead of scattering across the server log.
    ///
    /// When the pack's channel isn't joined — its server not connected, or
    /// (with a saved catalogue) a channel from an earlier session — nothing
    /// is sent: `ui.pending_xdcc_join` is set instead, the frontend asks
    /// whether to join it, and `confirm_xdcc_join` does so on a yes.
    ///
    /// When Settings > Files "Keep a record of downloaded files" is on and
    /// this filename is already in that record, the request is held back
    /// and `ui.pending_redownload` is set instead — the frontend shows a
    /// "Download again?" Yes/No prompt, and `confirm_redownload` resumes
    /// (or drops) the request once the user answers.
    pub fn request_xdcc_pack(&mut self, pack_index: usize) {
        let Some(pack) = self.xdcc.packs.get(pack_index).cloned() else {
            return;
        };
        if !self.in_xdcc_channel(&pack) {
            self.ui.pending_xdcc_join = Some(pack);
            return;
        }
        if self.dcc.download_history.contains(&pack.filename) {
            self.ui.pending_redownload = Some(pack);
            return;
        }
        self.send_xdcc_pack_request(&pack);
    }

    /// Whether we're in the channel that announced `pack`, on a registered
    /// connection to its server — where its bot will take a request from us.
    pub fn in_xdcc_channel(&self, pack: &crate::xdcc::Pack) -> bool {
        self.xdcc_channel_session(pack).is_some()
    }

    fn xdcc_channel_session(&self, pack: &crate::xdcc::Pack) -> Option<usize> {
        self.sessions.iter().position(|s| {
            s.registered
                && s.server_key() == &*pack.server
                && s.channel_index(&pack.channel).is_some()
        })
    }

    /// Whether `pack`'s server has a live (or connecting) session — what
    /// decides whether the "Join channel?" prompt offers to join, or to
    /// connect first.
    pub fn xdcc_server_connected(&self, pack: &crate::xdcc::Pack) -> bool {
        self.xdcc_session(pack).is_some()
    }

    fn xdcc_session(&self, pack: &crate::xdcc::Pack) -> Option<usize> {
        self.sessions
            .iter()
            .position(|s| (s.connected || s.connecting) && s.server_key() == &*pack.server)
    }

    /// Answer to the "Join channel?" prompt `request_xdcc_pack` raised.
    /// `join = true` joins the pack's channel, connecting to its server
    /// first when needed — the saved server it came from, else its address
    /// as a Quick Connect. The pack itself isn't requested: the user
    /// double-clicks it again once the channel is joined. A no-op if
    /// nothing is pending.
    pub fn confirm_xdcc_join(&mut self, join: bool) {
        let Some(pack) = self.ui.pending_xdcc_join.take() else {
            return;
        };
        if join {
            self.join_xdcc_channel(&pack);
        }
    }

    fn join_xdcc_channel(&mut self, pack: &crate::xdcc::Pack) {
        if self.xdcc_session(pack).is_none() {
            let saved = self
                .servers
                .iter()
                .position(|s| crate::session::server_key(&s.host, &s.port, s.tls) == *pack.server);
            if let Some(idx) = saved {
                self.connect_to_server(idx);
            } else if let Some(addr) = crate::quick_connect::parse_address(&pack.server) {
                self.quick_connect(&addr);
            }
        }
        // a connect can fail outright (no nickname set); it said why
        let Some(si) = self.xdcc_session(pack) else {
            return;
        };
        let (sessions, mut g) = self.global_mut();
        let s = &mut sessions[si];
        if s.registered {
            s.join_channel(&pack.channel, &mut g);
            return;
        }
        // not registered yet: open the tab now, and JOIN with the channels
        // registration rejoins — including after a drop and reconnect,
        // which re-collects the open tabs
        let nick = s.current_nick.clone();
        s.ensure_channel(&pack.channel, &nick, &mut g, false);
        if !s
            .reconnect_targets
            .iter()
            .any(|t| s.ci_eq(t, &pack.channel))
        {
            s.reconnect_targets.push(pack.channel.to_string());
        }
    }

    /// Settings > Files "Remove packs not seen for", in seconds; `None`
    /// when that cleanup is off.
    pub fn xdcc_retention_secs(&self) -> Option<u64> {
        crate::xdcc::retention_secs(
            self.ui.xdcc_cleanup,
            self.ui.xdcc_cleanup_after,
            self.ui.xdcc_cleanup_unit,
        )
    }

    /// Drop the XDCC packs no bot has announced within the cleanup window.
    pub fn expire_xdcc_packs(&mut self) {
        if let Some(age) = self.xdcc_retention_secs() {
            let cutoff = (crate::transcript::now_secs() as u64).saturating_sub(age);
            self.xdcc.expire_older_than(cutoff);
        }
    }

    /// Answer to the "Download again?" prompt `request_xdcc_pack` raised.
    /// `redownload = true` sends the request it held back; `false` just
    /// drops it. A no-op if nothing is pending (e.g. the prompt's window
    /// was already closed once).
    pub fn confirm_redownload(&mut self, redownload: bool) {
        let Some(pack) = self.ui.pending_redownload.take() else {
            return;
        };
        if redownload {
            self.send_xdcc_pack_request(&pack);
        }
    }

    /// The actual `xdcc send #<pack>` request — see `request_xdcc_pack`,
    /// which this is split out of so `confirm_redownload` can re-enter here
    /// without repeating the duplicate check that held it back.
    fn send_xdcc_pack_request(&mut self, pack: &crate::xdcc::Pack) {
        // the session that's in the channel, not merely the first with this
        // address: a dead duplicate of it would swallow the request
        let Some(si) = self
            .xdcc_channel_session(pack)
            .or_else(|| self.session_index_for_server_key(&pack.server))
        else {
            return;
        };
        self.remember_xdcc_request(pack);
        let (sessions, mut g) = self.global_mut();
        if let Some(s) = sessions.get_mut(si) {
            s.send_line(format!("PRIVMSG {} :xdcc send #{}", pack.bot, pack.pack));
            let dm_id = s.ensure_dm(&pack.bot, &mut g, true);
            if let Some(dm) = s.dm_by_id_mut(dm_id) {
                dm.push_line(format!(
                    "*** Requested pack #{} ({}) — sent: xdcc send #{}",
                    pack.pack, pack.filename, pack.pack
                ));
            }
        }
    }

    /// Note `pack` in `xdcc_requests`, newest last. A repeat request moves
    /// the old entry to the end instead of adding a second one.
    fn remember_xdcc_request(&mut self, pack: &crate::xdcc::Pack) {
        self.xdcc_requests
            .retain(|r| !(r.server == pack.server && r.bot == pack.bot && r.pack == pack.pack));
        self.xdcc_requests.push(pack.clone());
        let excess = self.xdcc_requests.len().saturating_sub(MAX_XDCC_REQUESTS);
        self.xdcc_requests.drain(..excess);
    }

    /// The XDCC request a finished-but-not-received download came from,
    /// i.e. what its "Retry" would ask for again — `None` for anything else
    /// (a send, a download still running or done, a plain DCC offer nobody
    /// asked for). Matched on the transfer's server and bot, then on the
    /// filename (bots often swap spaces for underscores); a bot whose
    /// filename doesn't match falls back to its one request, never guesses
    /// between several.
    #[cfg(feature = "dcc")]
    pub fn retry_request(&self, t: &crate::dcc::DccTransfer) -> Option<&crate::xdcc::Pack> {
        if t.direction != crate::dcc::DccDirection::Receive
            || !matches!(
                t.status,
                DccTransferStatus::Failed(_) | DccTransferStatus::Canceled
            )
        {
            return None;
        }
        let server = self.session(t.session)?.server_key();
        let from_bot: Vec<&crate::xdcc::Pack> = self
            .xdcc_requests
            .iter()
            .rev()
            .filter(|r| &*r.server == server && r.bot.eq_ignore_ascii_case(&t.peer))
            .collect();
        let norm = |s: &str| s.replace(' ', "_").to_lowercase();
        let wanted = norm(&t.filename);
        from_bot
            .iter()
            .find(|r| norm(&r.filename) == wanted)
            .or(match from_bot.as_slice() {
                [only] => Some(only),
                _ => None,
            })
            .copied()
    }

    /// The Transfers view's "Retry" on a failed download: ask its bot for
    /// the pack again (see `retry_request`) and drop the failed row — the
    /// bot's new offer brings its own, resuming from the partial file
    /// where there is one. Skips the "Download again?" check: the user
    /// asked for this very file. Returns whether a request went out.
    #[cfg(feature = "dcc")]
    pub fn retry_transfer(&mut self, id: crate::ids::DccTransferId) -> bool {
        let Some(pack) = self
            .dcc
            .transfers
            .iter()
            .find(|t| t.id == id)
            .and_then(|t| self.retry_request(t))
            .cloned()
        else {
            return false;
        };
        if self.session_index_for_server_key(&pack.server).is_none() {
            return false;
        }
        self.dcc.remove_transfer(id);
        self.send_xdcc_pack_request(&pack);
        true
    }
}
