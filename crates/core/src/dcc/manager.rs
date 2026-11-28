//! [`DccManager`]: the GUI-facing half of the subsystem. Owns the chats,
//! transfers and pending offers, builds the CTCP lines a session sends,
//! spawns the worker threads, and drains their events once a frame.

use std::net::Ipv4Addr;
use std::sync::mpsc::channel;
use std::time::Instant;

use super::threads::{
    bind_listener, spawn_chat_thread, spawn_listener_thread, spawn_receiver_thread,
    spawn_sender_thread, PartialDownload, ReceiveFrom,
};
use super::*;
use crate::ids::IdGen;
use crate::wake::Waker;

/// Unanswered DCC offers held before new ones are refused. A hostile or
/// broken peer can announce offers far faster than a user dismisses them.
const MAX_PENDING_OFFERS: usize = 256;

/// Unanswered offers held from any one nick. Without it a single peer
/// could fill all [`MAX_PENDING_OFFERS`] slots, refusing everyone else's.
pub(super) const MAX_PENDING_OFFERS_PER_PEER: usize = 8;

/// Finished transfers kept for the Transfers view until "Clear finished".
/// Past this, starting a transfer drops the oldest finished one, so a long
/// session of downloads doesn't grow the list without bound.
pub(super) const MAX_FINISHED_TRANSFERS: usize = 1_000;

/// Done, canceled or failed: nothing more will happen to it.
fn is_finished(t: &DccTransfer) -> bool {
    matches!(
        t.status,
        DccTransferStatus::Done | DccTransferStatus::Canceled | DccTransferStatus::Failed(_)
    )
}

/// An address as DCC offers carry it: one decimal number whose big-endian
/// bytes are the octets. mIRC and HexChat read it with `strtoul`, so a
/// dotted quad would reach them cut off at the first dot.
fn dcc_address(ip: Ipv4Addr) -> u32 {
    u32::from(ip)
}

/// The filename a `DCC RESUME` carries. Only the port names the offer, and
/// a name with spaces would shift the tokens other clients read it by, so
/// such names go as the usual `file.ext` placeholder.
fn resume_filename(filename: &str) -> &str {
    if filename.contains(char::is_whitespace) {
        "file.ext"
    } else {
        filename
    }
}

/// The filename our answer to a passive offer carries. Senders match the
/// answer by its token; the name is quoted when it has spaces, as HexChat
/// and mIRC send it, and anything that could break the CTCP line is
/// replaced by the usual placeholder.
fn passive_filename(filename: &str) -> String {
    if filename.chars().any(|c| c.is_control() || c == '"') {
        "file.ext".into()
    } else if filename.contains(char::is_whitespace) {
        format!("\"{filename}\"")
    } else {
        filename.into()
    }
}

/// Whether `args` is a passive `DCC CHAT chat <ip> 0 <token>`.
fn is_passive_chat(args: &str) -> bool {
    let toks: Vec<&str> = args.split_whitespace().collect();
    toks.len() >= 5 && toks[0].eq_ignore_ascii_case("CHAT") && toks[3] == "0"
}

impl DccManager {
    fn at_worker_limit(&self) -> bool {
        self.chats.len()
            + self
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
            >= 64
    }

    pub fn new(waker: Waker) -> Self {
        Self::with_local_ip(waker, resolve_local_ip())
    }

    /// Test/embedding hook: pin the advertised IP (loopback makes
    /// end-to-end tests deterministic).
    pub fn with_local_ip(waker: Waker, local_ip: Ipv4Addr) -> Self {
        let (event_tx, events) = EventSender::new(waker.clone());
        Self {
            chats: Vec::new(),
            transfers: Vec::new(),
            pending_offers: Vec::new(),
            download_dir: downloads_dir(),
            auto_accept: false,
            track_downloads: false,
            download_history: crate::download_history::DownloadHistoryStore::default(),
            address_setting: String::new(),
            port_setting: String::new(),
            local_ip,
            learned_ip: None,
            listen_timeout: LISTEN_TIMEOUT,
            resume_timeout: RESUME_TIMEOUT,
            events,
            event_tx,
            next_chat_id: IdGen::new(),
            next_transfer_id: IdGen::new(),
            next_offer_id: IdGen::new(),
            resume_points: Vec::new(),
            new_offer: false,
            waker,
        }
    }

    /// The address offers advertise, and where it came from: the "DCC
    /// address" setting when valid; else, behind a router, our address as
    /// a server sees it once learned; else this machine's own.
    pub fn advertised_ip(&self) -> (Ipv4Addr, AdvertisedFrom) {
        if let Ok(Some(ip)) = parse_dcc_address(&self.address_setting) {
            return (ip, AdvertisedFrom::Setting);
        }
        match self.learned_ip {
            Some(ip) if is_non_public(self.local_ip) => (ip, AdvertisedFrom::Server),
            _ => (self.local_ip, AdvertisedFrom::Local),
        }
    }

    /// Whether finding out our public address is worth a query: nothing
    /// is set by hand and this machine's own address is a LAN one.
    pub fn wants_public_ip(&self) -> bool {
        self.address_setting.trim().is_empty() && is_non_public(self.local_ip)
    }

    /// Record `host`, our host as an IRC server sees it, as the public
    /// address offers advertise. A hostname is resolved on a worker
    /// thread; a cloak or anything else that doesn't resolve to a public
    /// IPv4 address is ignored.
    pub fn learn_public_host(&mut self, host: &str) {
        if let Ok(ip) = host.parse::<Ipv4Addr>() {
            if !is_non_public(ip) {
                self.learned_ip = Some(ip);
            }
            return;
        }
        // a cloak ("user/alice") or IPv6 address is no DNS name to resolve
        if !host.contains('.') || host.contains('/') || host.contains(':') {
            return;
        }
        let host = host.to_string();
        let event_tx = self.event_tx.clone();
        let _ = self.event_tx.spawn(move || {
            use std::net::ToSocketAddrs;
            let resolved = (host.as_str(), 0)
                .to_socket_addrs()
                .ok()
                .and_then(|mut addrs| {
                    addrs.find_map(|a| match a.ip() {
                        std::net::IpAddr::V4(ip) if !is_non_public(ip) => Some(ip),
                        _ => None,
                    })
                });
            if let Some(ip) = resolved {
                let _ = event_tx.send(DccEvent::PublicIp(ip));
            }
        });
    }

    /// The ports listeners bind in, from the "DCC ports" setting; `None`
    /// (any free port) when it's empty or invalid.
    fn listen_ports(&self) -> Option<std::ops::RangeInclusive<u16>> {
        parse_port_range(&self.port_setting).ok().flatten()
    }

    /// Offer a DCC chat to `peer`: open a listener, create the chat window
    /// and return the CTCP line to send on the IRC connection.
    pub fn offer_chat(&mut self, session: SessionId, peer: &str) -> Option<(DccChatId, DccCtc)> {
        if self.at_worker_limit() {
            return None;
        }

        let id = self.next_chat_id.alloc();
        let (tx, rx) = channel();
        let (stop_tx, stop_rx) = channel();
        let port = spawn_listener_thread(
            true,
            id.get(),
            self.event_tx.clone(),
            stop_rx,
            self.waker.clone(),
            self.listen_timeout,
            self.listen_ports(),
        )?;
        // initial status line already "read" — shouldn't count as unread
        // the moment the tab is created
        let lines = crate::transcript::Transcript::seeded(crate::transcript::Message {
            at: crate::transcript::now_secs(),
            kind: crate::transcript::MessageKind::Event,
            source: None,
            body: format!("DCC chat offer sent to {peer} — waiting for them to connect…").into(),
        });
        self.chats.push(DccChat {
            id,
            peer: peer.to_string(),
            session,
            transcript: lines,
            state: DccChatState::Waiting,
            we_offered: true,
            got_reverse: false,
            listener_stop: Some(stop_tx),
            tx,
        });
        if let Err(error) =
            spawn_chat_thread(id.get(), rx, self.event_tx.clone(), self.waker.clone())
        {
            self.chats.pop(); // drops the listener stop sender too
            crate::paths::log_crash(&format!("DCC worker could not start: {error}"));
            return None;
        }
        let raw = format!(
            "PRIVMSG {peer} :\u{1}DCC CHAT chat {} {port}\u{1}\r\n",
            dcc_address(self.advertised_ip().0)
        );
        Some((id, DccCtc { session, raw }))
    }

    /// Accept a pending chat offer: connect to the peer's listener (our
    /// write side), open our own listener and return the *reverse* CTCP
    /// line the caller sends back so the peer can connect its read side.
    pub fn accept_chat_offer(&mut self, id: DccOfferId) -> Option<(DccChatId, DccCtc)> {
        if self.at_worker_limit() {
            return None;
        }

        let idx = self.pending_offers.iter().position(|o| o.id == id)?;
        if !matches!(self.pending_offers[idx].kind, DccOfferKind::Chat) {
            return None;
        }
        let offer = self.pending_offers.remove(idx);
        let id = self.next_chat_id.alloc();
        let (tx, rx) = channel();
        let (stop_tx, stop_rx) = channel();
        let port = spawn_listener_thread(
            true,
            id.get(),
            self.event_tx.clone(),
            stop_rx,
            self.waker.clone(),
            self.listen_timeout,
            self.listen_ports(),
        )?;
        let peer = offer.peer.clone();
        let lines = crate::transcript::Transcript::seeded(crate::transcript::Message {
            at: crate::transcript::now_secs(),
            kind: crate::transcript::MessageKind::Event,
            source: None,
            body: format!("DCC chat accepted — connecting to {peer}…").into(),
        });
        self.chats.push(DccChat {
            id,
            peer: peer.clone(),
            session: offer.session,
            transcript: lines,
            state: DccChatState::Waiting,
            we_offered: false,
            got_reverse: false,
            listener_stop: Some(stop_tx),
            tx,
        });
        let chat_idx = self.chats.len() - 1;
        if let Err(error) =
            spawn_chat_thread(id.get(), rx, self.event_tx.clone(), self.waker.clone())
        {
            self.chats.pop(); // drops the listener stop sender too
            crate::paths::log_crash(&format!("DCC worker could not start: {error}"));
            return None;
        }
        let _ = self.chats[chat_idx].tx.send(DccCommand::ConnectOut {
            ip: offer.ip,
            port: offer.port,
        });
        let raw = format!(
            "PRIVMSG {peer} :\u{1}DCC CHAT chat {} {port}\u{1}\r\n",
            dcc_address(self.advertised_ip().0)
        );
        Some((
            id,
            DccCtc {
                session: offer.session,
                raw,
            },
        ))
    }

    /// The position of the chat identified by `id`, for the rare caller
    /// that genuinely needs a `Vec` position.
    pub fn chat_index(&self, id: DccChatId) -> Option<usize> {
        self.chats.iter().position(|c| c.id == id)
    }

    /// Queue a line for chat `id`. Returns false when the chat is gone or
    /// closed (the caller can tell the user instead of echoing).
    pub fn send_chat_line(&mut self, id: DccChatId, text: &str) -> bool {
        match self.chats.iter().find(|c| c.id == id) {
            Some(c) if !matches!(c.state, DccChatState::Closed) => {
                c.tx.send(DccCommand::SendLine(text.to_string())).is_ok()
            }
            _ => false,
        }
    }

    /// Close chat `id` (user closed the tab): stop the listener and the
    /// thread, then drop the session.
    pub fn remove_chat(&mut self, id: DccChatId) {
        let Some(idx) = self.chat_index(id) else {
            return;
        };
        let c = self.chats.remove(idx);
        let _ = c.tx.send(DccCommand::Close);
        if let Some(st) = c.listener_stop {
            let _ = st.send(());
        }
    }

    pub fn unread(&self, id: DccChatId) -> usize {
        self.chats
            .iter()
            .find(|c| c.id == id)
            .map_or(0, |c| c.transcript.unread())
    }

    pub fn mark_read(&mut self, id: DccChatId) {
        if let Some(c) = self.chats.iter_mut().find(|c| c.id == id) {
            c.transcript.mark_read();
        }
    }

    /// Offer a file to `peer`: open a listener, create the transfer row and
    /// return the CTCP line to send. `None` when the path is not a readable
    /// file or no listener could be bound.
    pub fn offer_send(
        &mut self,
        session: SessionId,
        peer: &str,
        path: &str,
    ) -> Option<(DccTransferId, DccCtc)> {
        if self.at_worker_limit() {
            return None;
        }

        let meta = std::fs::metadata(path).ok()?;
        if !meta.is_file() {
            return None;
        }
        let size = meta.len();
        let filename = path.rsplit(['/', '\\']).next().unwrap_or(path).to_string();
        let id = self.next_transfer_id.alloc();
        let (tx, rx) = channel();
        let (stop_tx, stop_rx) = channel();
        let port = spawn_listener_thread(
            false,
            id.get(),
            self.event_tx.clone(),
            stop_rx,
            self.waker.clone(),
            self.listen_timeout,
            self.listen_ports(),
        )?;
        self.prune_finished();
        self.transfers.push(DccTransfer {
            id,
            peer: peer.to_string(),
            session,
            filename: filename.clone(),
            path: path.to_string(),
            size,
            received: 0,
            status: DccTransferStatus::Waiting,
            direction: DccDirection::Send,
            cmd_tx: Some(tx),
            cmd_rx: Some(rx),
            listener_stop: Some(stop_tx),
            started_at: None,
            last_sample: None,
            rate: 0.0,
        });
        self.resume_points.push(ResumePoint {
            transfer: id,
            port,
            token: None,
            offset: 0,
            then_send: None,
        });
        let raw = format!(
            "PRIVMSG {peer} :\u{1}DCC SEND {filename} {} {port} {size}\u{1}\r\n",
            dcc_address(self.advertised_ip().0)
        );
        Some((id, DccCtc { session, raw }))
    }

    /// Accept a pending send offer: create the transfer and spawn the
    /// receiver thread (it connects, acks, and writes the file). The
    /// download folder is created on demand. Returns the transfer and the
    /// line to send the peer, if any: the `DCC RESUME` when an earlier
    /// attempt left part of this file behind, so the sender continues from
    /// there; else, for a passive offer, our answer telling the sender
    /// where to connect (after a resume, that answer follows the sender's
    /// `DCC ACCEPT`).
    pub fn accept_send_offer(&mut self, id: DccOfferId) -> Option<(DccTransferId, Option<DccCtc>)> {
        if self.at_worker_limit() {
            return None;
        }

        let idx = self.pending_offers.iter().position(|o| o.id == id)?;
        let kind = self.pending_offers[idx].kind.clone();
        let (filename, size) = match kind {
            DccOfferKind::Send { filename, size } => (filename, size),
            _ => return None,
        };
        std::fs::create_dir_all(&self.download_dir).ok()?;
        let offer = self.pending_offers.remove(idx);
        let mut resume = self.resumable_part(&filename, size);
        // reserved now, on this thread, not when the worker gets to it:
        // two same-named offers accepted in one frame get two names
        let file = match resume
            .as_ref()
            .map(|(dest, _)| PartialDownload::resume(dest))
        {
            Some(Ok(file)) => Ok(file),
            // a `.part` that can't be reopened is left alone
            _ => {
                resume = None;
                PartialDownload::create_unique(&self.download_dir, &filename)
            }
        };
        let dest = match &file {
            Ok(f) => f.path.clone(),
            Err(_) => dest_candidate(&self.download_dir, &filename, 0)
                .to_string_lossy()
                .into_owned(),
        };
        let id = self.next_transfer_id.alloc();
        let (tx, rx) = channel();
        self.prune_finished();
        self.transfers.push(DccTransfer {
            id,
            peer: offer.peer.clone(),
            session: offer.session,
            filename: filename.clone(),
            path: dest.clone(),
            size,
            received: resume.as_ref().map_or(0, |(_, offset)| *offset),
            status: DccTransferStatus::Connecting,
            direction: DccDirection::Receive,
            cmd_tx: Some(tx),
            cmd_rx: Some(rx),
            listener_stop: None,
            started_at: None,
            last_sample: None,
            rate: 0.0,
        });
        let ti = self.transfers.len() - 1;
        let file = match file {
            Ok(file) => file,
            Err(error) => {
                self.transfers[ti].status =
                    DccTransferStatus::Failed(format!("cannot create file: {error}"));
                return Some((id, None));
            }
        };
        // a passive offer: the sender dials in to a listener of ours, once
        // told where by our answer, `DCC SEND <file> <ip> <port> <size>
        // <token>`
        let (from, answer) = match &offer.token {
            None => (ReceiveFrom::Connect(offer.ip, offer.port), None),
            Some(token) => {
                let Some(listener) = bind_listener(self.listen_ports()) else {
                    self.transfers[ti].status =
                        DccTransferStatus::Failed("no free port to listen on".into());
                    return Some((id, None));
                };
                let port = listener.local_addr().map_or(0, |a| a.port());
                let answer = format!(
                    "PRIVMSG {} :\u{1}DCC SEND {} {} {port} {size} {token}\u{1}\r\n",
                    offer.peer,
                    passive_filename(&filename),
                    dcc_address(self.advertised_ip().0),
                );
                // a sender advertising a public address dials in from it;
                // one behind NAT (a LAN or no address) could come from anywhere
                let from_ip = (!is_non_public(offer.ip)).then_some(offer.ip);
                (
                    ReceiveFrom::Listen(listener, self.listen_timeout, from_ip),
                    Some(answer),
                )
            }
        };
        let resuming = resume.is_some();
        let request = match resume {
            Some((_, offset)) => {
                // a passive resume names the offer by its token, port 0
                let (port, token) = match &offer.token {
                    Some(token) => (0, format!(" {token}")),
                    None => (offer.port, String::new()),
                };
                self.resume_points.push(ResumePoint {
                    transfer: id,
                    port,
                    token: offer.token.clone(),
                    offset,
                    then_send: answer,
                });
                Some(DccCtc {
                    session: offer.session,
                    raw: format!(
                        "PRIVMSG {} :\u{1}DCC RESUME {} {port} {offset}{token}\u{1}\r\n",
                        offer.peer,
                        resume_filename(&filename),
                    ),
                })
            }
            None => answer.map(|raw| DccCtc {
                session: offer.session,
                raw,
            }),
        };
        let cmd_rx = self.transfers[ti]
            .cmd_rx
            .take()
            .expect("fresh transfer has a receiver");
        if let Err(error) = spawn_receiver_thread(
            id.get(),
            from,
            file,
            size,
            resuming.then_some(self.resume_timeout),
            cmd_rx,
            self.event_tx.clone(),
            self.waker.clone(),
        ) {
            self.transfers[ti].status =
                DccTransferStatus::Failed(format!("could not start worker: {error}"));
        }
        Some((id, request))
    }

    /// Why transfer `id` failed, if it has.
    pub fn failure(&self, id: DccTransferId) -> Option<String> {
        self.transfers
            .iter()
            .find(|t| t.id == id)
            .and_then(|t| match &t.status {
                DccTransferStatus::Failed(why) => Some(why.clone()),
                _ => None,
            })
    }

    /// Whether receive `id` asked to continue a part downloaded before
    /// (its start moved past 0).
    pub fn is_resuming(&self, id: DccTransferId) -> bool {
        self.transfers.iter().any(|t| {
            t.id == id
                && t.direction == DccDirection::Receive
                && t.status == DccTransferStatus::Connecting
                && t.received > 0
        })
    }

    /// The destination of a download of `filename` that an earlier attempt
    /// left unfinished, and how much of it arrived: the first `.part` among
    /// the names a download of it would take that holds some but not all
    /// of `size` bytes and that no running transfer is writing.
    fn resumable_part(&self, filename: &str, size: u64) -> Option<(String, u64)> {
        for attempt in 0..10_000 {
            let dest = dest_candidate(&self.download_dir, filename, attempt);
            let Ok(meta) = std::fs::metadata(part_path(&dest)) else {
                if dest.exists() {
                    continue;
                }
                // the first free name: a download never went past it
                return None;
            };
            let dest = dest.to_string_lossy().into_owned();
            let in_use = self
                .transfers
                .iter()
                .any(|t| t.direction == DccDirection::Receive && t.path == dest && !is_finished(t));
            if meta.is_file() && (1..size).contains(&meta.len()) && !in_use {
                return Some((dest, meta.len()));
            }
        }
        None
    }

    /// Cancel transfer `id` (user pressed Cancel): tell the thread to stop
    /// and mark the row Canceled. The partial file is removed by the
    /// receiver thread.
    pub fn cancel_transfer(&mut self, id: DccTransferId) {
        self.resume_points.retain(|r| r.transfer != id);
        if let Some(t) = self.transfers.iter_mut().find(|t| t.id == id) {
            if let Some(tx) = &t.cmd_tx {
                let _ = tx.send(DccCommand::Close);
            }
            if let Some(st) = t.listener_stop.take() {
                let _ = st.send(());
            }
            t.status = DccTransferStatus::Canceled;
        }
    }

    /// Drop transfer `id` entirely (the row's ✕ on a finished transfer).
    pub fn remove_transfer(&mut self, id: DccTransferId) {
        let Some(idx) = self.transfers.iter().position(|t| t.id == id) else {
            return;
        };
        let t = self.transfers.remove(idx);
        self.resume_points.retain(|r| r.transfer != id);
        if let Some(tx) = &t.cmd_tx {
            let _ = tx.send(DccCommand::Close);
        }
        if let Some(st) = t.listener_stop {
            let _ = st.send(());
        }
    }

    /// Remove every transfer that has finished (done, canceled, or failed)
    /// — the Transfers view's "Clear finished" button.
    pub fn clear_finished(&mut self) {
        let finished: Vec<DccTransferId> = self
            .transfers
            .iter()
            .filter(|t| is_finished(t))
            .map(|t| t.id)
            .collect();
        for id in finished {
            self.remove_transfer(id);
        }
    }

    /// Make room for one more finished transfer under
    /// [`MAX_FINISHED_TRANSFERS`], dropping the oldest finished ones.
    /// Called before a new transfer is added.
    pub(super) fn prune_finished(&mut self) {
        let finished = self.transfers.iter().filter(|t| is_finished(t)).count();
        let excess = (finished + 1).saturating_sub(MAX_FINISHED_TRANSFERS);
        // `transfers` is in start order, so the first finished are oldest
        let oldest: Vec<DccTransferId> = self
            .transfers
            .iter()
            .filter(|t| is_finished(t))
            .take(excess)
            .map(|t| t.id)
            .collect();
        for id in oldest {
            self.remove_transfer(id);
        }
    }

    /// Remove and return pending offer `id` (declined by the user).
    pub fn decline_offer(&mut self, id: DccOfferId) -> Option<DccOffer> {
        let idx = self.pending_offers.iter().position(|o| o.id == id)?;
        Some(self.pending_offers.remove(idx))
    }

    /// Why a new offer from `peer` can't be recorded, if it can't: the
    /// overall or the per-peer pending limit is reached.
    fn offer_refusal(&self, peer: &str) -> Option<String> {
        if self.pending_offers.len() >= MAX_PENDING_OFFERS {
            return Some("DCC offer rejected: pending offer limit reached".into());
        }
        let from_peer = self
            .pending_offers
            .iter()
            .filter(|o| o.peer.eq_ignore_ascii_case(peer))
            .count();
        (from_peer >= MAX_PENDING_OFFERS_PER_PEER).then(|| {
            format!("DCC offer from {peer} rejected: {from_peer} of theirs are still unanswered")
        })
    }

    /// Handle an incoming `DCC` CTCP payload (`args` = everything after
    /// `DCC`) from `peer`: a line for the server transcript, and for a
    /// `DCC RESUME` of one of our offers the `DCC ACCEPT` to send back.
    /// Chat reverse-offers for chats we started and resume handshakes are
    /// consumed here; anything else becomes a pending offer.
    pub fn handle_dcc_ctcp(
        &mut self,
        session: SessionId,
        peer: &str,
        args: &str,
    ) -> DccCtcpOutcome {
        if let Some(mut resume) = parse_dcc_resume(args) {
            // a passive-looking line can be an active one whose filename
            // ends in a lone "0": read it that way when only that matches
            if resume.token.is_some() && self.find_resume_point(session, peer, &resume).is_none() {
                if let Some(active) = parse_dcc_resume_active(args) {
                    if self.find_resume_point(session, peer, &active).is_some() {
                        resume = active;
                    }
                }
            }
            return self.handle_resume(session, peer, resume);
        }
        self.handle_offer(session, peer, args).into()
    }

    fn handle_offer(&mut self, session: SessionId, peer: &str, args: &str) -> String {
        match parse_dcc_args(args) {
            None if is_passive_chat(args) => {
                format!("DCC from {peer}: passive DCC chat offers aren't supported")
            }
            None => format!("DCC from {peer}: malformed or unsupported offer"),
            Some(p) => match p.kind {
                DccOfferKind::Chat => {
                    // a reverse offer for a chat WE offered: connect back
                    // for a write socket (the mIRC two-connection model)
                    if let Some(ci) = self.chats.iter().position(|c| {
                        c.session == session
                            && c.we_offered
                            && !c.got_reverse
                            && c.peer.eq_ignore_ascii_case(peer)
                    }) {
                        self.chats[ci].got_reverse = true;
                        let _ = self.chats[ci].tx.send(DccCommand::ConnectOut {
                            ip: p.ip,
                            port: p.port,
                        });
                        format!("DCC chat with {peer} — reverse connection established")
                    } else {
                        if let Some(refusal) = self.offer_refusal(peer) {
                            return refusal;
                        }
                        self.pending_offers.push(DccOffer {
                            id: self.next_offer_id.alloc(),
                            session,
                            peer: peer.to_string(),
                            kind: DccOfferKind::Chat,
                            ip: p.ip,
                            port: p.port,
                            token: None,
                        });
                        self.new_offer = true;
                        format!("DCC chat offer from {peer} ({}:{})", p.ip, p.port)
                    }
                }
                DccOfferKind::Send { filename, size } => {
                    if let Some(refusal) = self.offer_refusal(peer) {
                        return refusal;
                    }
                    self.pending_offers.push(DccOffer {
                        id: self.next_offer_id.alloc(),
                        session,
                        peer: peer.to_string(),
                        kind: DccOfferKind::Send {
                            filename: filename.clone(),
                            size,
                        },
                        ip: p.ip,
                        port: p.port,
                        token: p.token.clone(),
                    });
                    self.new_offer = true;
                    format!(
                        "DCC send offer from {peer}: {filename} ({}){}",
                        format_size(size),
                        if p.token.is_some() { ", passive" } else { "" }
                    )
                }
            },
        }
    }

    /// The resume point `r` names: a transfer with `peer` on `session`, in
    /// the direction and state its verb applies to, offered on `r`'s port
    /// (or, passive, with `r`'s token).
    fn find_resume_point(&self, session: SessionId, peer: &str, r: &DccResume) -> Option<usize> {
        let (direction, status) = match r.verb {
            ResumeVerb::Resume => (DccDirection::Send, DccTransferStatus::Waiting),
            ResumeVerb::Accept => (DccDirection::Receive, DccTransferStatus::Connecting),
        };
        self.resume_points.iter().position(|p| {
            p.port == r.port
                && p.token == r.token
                && self.transfers.iter().any(|t| {
                    t.id == p.transfer
                        && t.session == session
                        && t.direction == direction
                        && t.status == status
                        && t.peer.eq_ignore_ascii_case(peer)
                })
        })
    }

    /// A resume handshake from `peer`, matched to a transfer with them by
    /// the offer's port. Their `RESUME` of a file we offer moves where its
    /// sending starts, answered with our `ACCEPT`; their `ACCEPT` of our
    /// `RESUME` starts the waiting receiver at the position they agreed.
    fn handle_resume(&mut self, session: SessionId, peer: &str, r: DccResume) -> DccCtcpOutcome {
        let Some(pi) = self.find_resume_point(session, peer, &r) else {
            let verb = match r.verb {
                ResumeVerb::Resume => "RESUME",
                ResumeVerb::Accept => "ACCEPT",
            };
            return format!("DCC {verb} from {peer} matches no transfer with them").into();
        };
        let point = &mut self.resume_points[pi];
        let t = self
            .transfers
            .iter_mut()
            .find(|t| t.id == point.transfer)
            .expect("matched above");
        match r.verb {
            ResumeVerb::Resume => {
                if r.position >= t.size {
                    return format!(
                        "DCC resume of {} from {peer} refused: they ask to start at {}, past its end",
                        t.filename, r.position
                    )
                    .into();
                }
                point.offset = r.position;
                t.received = r.position;
                DccCtcpOutcome {
                    line: format!(
                        "DCC send to {peer}: {} resumes at {} of {}",
                        t.filename,
                        format_size(r.position),
                        format_size(t.size)
                    ),
                    reply: Some(format!(
                        "PRIVMSG {peer} :\u{1}DCC ACCEPT {} {} {}\u{1}\r\n",
                        r.filename, r.port, r.position
                    )),
                }
            }
            ResumeVerb::Accept => {
                // they may only go back from what we have, never ahead
                if r.position > point.offset {
                    return format!(
                        "DCC resume of {} from {peer} refused: they offer to start at {}, \
                         past the {} we have",
                        t.filename, r.position, point.offset
                    )
                    .into();
                }
                if let Some(tx) = &t.cmd_tx {
                    let _ = tx.send(DccCommand::Resume { offset: r.position });
                }
                t.received = r.position;
                let line = format!(
                    "DCC receive from {peer}: {} resumes at {} of {}",
                    t.filename,
                    format_size(r.position),
                    format_size(t.size)
                );
                // a passive sender now waits for where to connect
                let reply = self.resume_points.remove(pi).then_send;
                DccCtcpOutcome { line, reply }
            }
        }
    }

    /// Pull every queued thread event and apply it to the chat/transfer
    /// state, returning the events the app should react to.
    pub fn drain(&mut self) -> Vec<DccAppEvent> {
        let mut out = Vec::new();
        for (id, bytes) in self.event_tx.take_progress() {
            // bytes moving means a receiver's wait for `DCC ACCEPT` is over
            // (answered, or given up on): a late one must not match it
            self.resume_points.retain(|p| p.transfer.get() != id);
            if let Some(t) = self.transfers.iter_mut().find(|t| t.id.get() == id) {
                if matches!(
                    t.status,
                    DccTransferStatus::Connecting | DccTransferStatus::Active
                ) {
                    t.note_progress(Instant::now(), bytes);
                }
            }
        }
        if self.new_offer {
            self.new_offer = false;
            out.push(DccAppEvent::OfferArrived);
        }
        let deadline = Instant::now() + std::time::Duration::from_millis(1);
        let mut processed = 0;
        while processed < 128 && Instant::now() < deadline {
            processed += 1;
            match self.events.try_recv() {
                Err(_) => break,
                Ok(ev) => match ev {
                    DccEvent::ChatPeerConnected { id, stream } => {
                        let Some(ci) = self.chats.iter().position(|c| c.id.get() == id) else {
                            continue;
                        };
                        self.chats[ci].listener_stop = None; // the listener already exited
                        let _ = self.chats[ci].tx.send(DccCommand::AttachIn(stream));
                        self.chats[ci].mark_connected();
                    }
                    DccEvent::ChatConnectResult { id, ok, detail } => {
                        let Some(ci) = self.chats.iter().position(|c| c.id.get() == id) else {
                            continue;
                        };
                        if ok {
                            self.chats[ci].mark_connected();
                        } else {
                            let peer = self.chats[ci].peer.clone();
                            self.chats[ci]
                                .push_line(format!("*** could not connect to {peer} ({detail})"));
                        }
                    }
                    DccEvent::ChatLine { id, line } => {
                        let Some(c) = self.chats.iter_mut().find(|c| c.id.get() == id) else {
                            continue;
                        };
                        // always under the peer's nick: pushed as a bare
                        // line, a peer could write `*** DCC chat closed`
                        // or `<you> …` and have it pass for ours
                        let at = crate::transcript::now_secs();
                        match crate::format::parse_ctcp(&line) {
                            Some((_, action)) => c.transcript.action(at, &c.peer, action),
                            None => c.transcript.chat(at, &c.peer, &line),
                        }
                        out.push(DccAppEvent::ChatLine);
                    }
                    DccEvent::ChatOverflow { id } => {
                        if let Some(c) = self.chats.iter_mut().find(|c| c.id.get() == id) {
                            c.state = DccChatState::Closed;
                            c.push_line(
                                "*** DCC chat closed: incoming event queue overloaded".into(),
                            );
                            out.push(DccAppEvent::ChatClosed);
                        }
                    }
                    DccEvent::PublicIp(ip) => self.learned_ip = Some(ip),
                    DccEvent::ResumeUnanswered { id } => {
                        let Some(pi) = self
                            .resume_points
                            .iter()
                            .position(|p| p.transfer.get() == id)
                        else {
                            // the `DCC ACCEPT` got here first and answered
                            continue;
                        };
                        let point = self.resume_points.remove(pi);
                        let Some(t) = self.transfers.iter_mut().find(|t| {
                            t.id.get() == id && t.status == DccTransferStatus::Connecting
                        }) else {
                            continue;
                        };
                        t.received = 0;
                        if let Some(raw) = point.then_send {
                            out.push(DccAppEvent::Send(DccCtc {
                                session: t.session,
                                raw,
                            }));
                        }
                    }
                    DccEvent::ChatListenExpired { id } => {
                        // the listener has exited; a chat already open
                        // over our outbound connection is unaffected
                        if let Some(c) = self.chats.iter_mut().find(|c| c.id.get() == id) {
                            c.listener_stop = None;
                            if c.state == DccChatState::Waiting {
                                c.state = DccChatState::Closed;
                                c.push_line("*** DCC chat offer expired: no answer".into());
                                out.push(DccAppEvent::ChatClosed);
                            }
                        }
                    }
                    DccEvent::ChatClosed { id } => {
                        let Some(ci) = self.chats.iter().position(|c| c.id.get() == id) else {
                            continue;
                        };
                        self.chats[ci].state = DccChatState::Closed;
                        self.chats[ci].push_line("*** DCC chat closed".into());
                        out.push(DccAppEvent::ChatClosed);
                    }
                    DccEvent::SendPeerConnected { id, stream } => {
                        let Some(ti) = self.transfers.iter().position(|t| t.id.get() == id) else {
                            continue;
                        };
                        if self.transfers[ti].status != DccTransferStatus::Waiting {
                            continue;
                        }
                        let path = self.transfers[ti].path.clone();
                        let size = self.transfers[ti].size;
                        let start = self
                            .resume_points
                            .iter()
                            .position(|p| p.transfer.get() == id)
                            .map_or(0, |pi| self.resume_points.remove(pi).offset);
                        let cmd_rx = self.transfers[ti].cmd_rx.take();
                        self.transfers[ti].listener_stop = None;
                        let Some(cmd_rx) = cmd_rx else { continue };
                        self.transfers[ti].status = DccTransferStatus::Active;
                        if let Err(error) = spawn_sender_thread(
                            id,
                            stream,
                            path,
                            size,
                            start,
                            cmd_rx,
                            self.event_tx.clone(),
                            self.waker.clone(),
                        ) {
                            self.transfers[ti].status = DccTransferStatus::Failed(format!(
                                "could not start worker: {error}"
                            ));
                        }
                    }
                    DccEvent::TransferProgress { id, bytes } => {
                        if let Some(t) = self.transfers.iter_mut().find(|t| t.id.get() == id) {
                            t.note_progress(Instant::now(), bytes);
                        }
                    }
                    DccEvent::TransferDone { id, ok, detail } => {
                        let Some(ti) = self.transfers.iter().position(|t| t.id.get() == id) else {
                            continue;
                        };
                        if matches!(
                            self.transfers[ti].status,
                            DccTransferStatus::Canceled
                                | DccTransferStatus::Done
                                | DccTransferStatus::Failed(_)
                        ) {
                            continue;
                        }
                        self.resume_points.retain(|p| p.transfer.get() != id);
                        let (session, peer, filename, direction, path, size) = {
                            let t = &self.transfers[ti];
                            (
                                t.session,
                                t.peer.clone(),
                                t.filename.clone(),
                                t.direction,
                                t.path.clone(),
                                t.size,
                            )
                        };
                        if ok && self.track_downloads && direction == DccDirection::Receive {
                            self.download_history.record(
                                filename.clone(),
                                size,
                                peer.clone(),
                                path,
                            );
                        }
                        let t = &mut self.transfers[ti];
                        t.rate = 0.0; // a finished row shows no rate, regardless of outcome
                        if ok {
                            t.received = t.size;
                            t.status = DccTransferStatus::Done;
                        } else {
                            t.status = DccTransferStatus::Failed(detail.clone());
                        }
                        let text = match (direction, ok) {
                            (DccDirection::Send, true) => format!(
                                "*** DCC send to {peer}: {filename} complete ({})",
                                format_size(t.size)
                            ),
                            (DccDirection::Send, false) => format!(
                                "*** DCC send to {peer}: {filename} failed ({detail})"
                            ),
                            (DccDirection::Receive, true) => format!(
                                "*** DCC receive from {peer}: {filename} complete ({}) — saved to {}",
                                format_size(t.size),
                                t.path
                            ),
                            (DccDirection::Receive, false) => format!(
                                "*** DCC receive from {peer}: {filename} failed ({detail})"
                            ),
                        };
                        out.push(DccAppEvent::TransferDone {
                            session,
                            peer,
                            text,
                        });
                    }
                },
            }
        }
        if processed == 128 || Instant::now() >= deadline {
            self.waker.wake();
        }
        out
    }
}

impl DccManager {
    /// Cancel all owned workers and wait only up to the caller's deadline.
    pub fn shutdown(&mut self, timeout: std::time::Duration) -> bool {
        self.event_tx.stop();
        self.event_tx.wait(timeout)
    }
}
impl Drop for DccManager {
    fn drop(&mut self) {
        self.event_tx.stop();
    }
}
