//! DCC — Direct Client-to-Client chat and file transfer.
//!
//! DCC (beyond RFC 2812) is a CTCP-framed protocol: the offering side sends
//! a `PRIVMSG <nick> :\x01DCC …\x01`, then the two clients talk over a plain
//! TCP connection outside the IRC server. This module owns the whole
//! subsystem:
//!
//! - **DCC CHAT** — a direct chat window. Offer: we listen, advertise
//!   `DCC CHAT chat <ip> <port>`. Accept: we connect to their listener AND
//!   send our own reverse offer (the classic two-connection mIRC model —
//!   each side writes on the connection it initiated, reads on the one it
//!   accepted). Clients without the reverse dance (single full-duplex
//!   connection) still work via the write fallback.
//! - **DCC SEND** — file transfer. Offer: `DCC SEND <file> <ip> <port>
//!   <size>`. The receiver connects and acks every read with a 4-byte
//!   big-endian counter of bytes received; the sender keeps up to 256 KiB
//!   on the wire ahead of those acks ("send-ahead").
//! - **Resume** — a download writes to `<file>.part`, which a failed
//!   transfer leaves behind. A later offer of the same file is accepted
//!   with `DCC RESUME <file> <port> <position>`; the sender answers
//!   `DCC ACCEPT …` and sends from there. We answer a peer's `RESUME` of
//!   our own offers the same way.
//!
//! Threads: one listener thread per pending offer, one chat thread per chat
//! session (drains GUI commands, reads both sockets), one sender/receiver
//! thread per active transfer. Every thread reports back through a single
//! mpsc channel drained by [`DccManager::drain`] each frame; threads hold a
//! [`crate::wake::Waker`] clone to wake the GUI the moment anything arrives.
//!
//! Split four ways: [`parse`] is pure CTCP parsing, `pure` the size/rate/ETA
//! and filename formatting (shared with the `--no-default-features` stand-in,
//! `stub.rs`), `manager` is the GUI-facing state machine, `threads` holds the
//! worker bodies. This file
//! keeps the vocabulary all three share — constants, chat/transfer/offer
//! types, and the command/event enums crossing the channel between them.

mod events;
mod manager;
use events::EventSender;
pub mod parse;
pub(crate) mod pure;
mod threads;

pub use parse::*;

use std::net::{Ipv4Addr, TcpStream};
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, Sender};
use std::time::{Duration, Instant};

use crate::ids::{DccChatId, DccOfferId, DccTransferId, IdGen, SessionId};
use crate::wake::Waker;

/// The most one receive read takes (and so one ack covers). Senders use
/// whatever block size they like; the receiver just reads what arrived.
const RECV_BLOCK: usize = 16 * 1024;
/// The receiver's flow-control ack is 4 bytes, big-endian, cumulative.
const ACK_LEN: usize = 4;
/// A stalled peer (no ack / no data) fails the transfer after this long.
const IO_TIMEOUT: Duration = Duration::from_secs(30);

/// How long a receiver that asked to resume waits for the sender's
/// `DCC ACCEPT`. A sender that doesn't resume never answers; the file is
/// then downloaded whole.
const RESUME_TIMEOUT: Duration = Duration::from_secs(20);

/// How often a socket-polling thread rechecks its sockets while something
/// is actively happening.
const POLL_MIN: Duration = Duration::from_millis(10);
/// The ceiling the poll interval backs off to once nothing has happened.
///
/// These threads can't block on a socket and a channel at once without a
/// select/poll dependency, so they poll. A fixed 10ms cost 100 wakeups/sec
/// per open chat and per unanswered offer for the app's whole life — idle
/// is the common case, so the interval doubles up to this bound whenever a
/// pass finds nothing to do, snapping back to [`POLL_MIN`] the moment it
/// does. GUI commands don't wait for the interval: threads block on their
/// command channel with `recv_timeout`, so a command wakes them at once.
const POLL_MAX: Duration = Duration::from_millis(250);

/// How long an offer's listener waits for the peer to dial in before the
/// port is closed and the offer expires. Without it an unanswered offer
/// kept a port open to anyone for the rest of the session.
const LISTEN_TIMEOUT: Duration = Duration::from_secs(300);

/// The next poll interval: [`POLL_MIN`] after a pass that did something,
/// otherwise twice the last one, capped at [`POLL_MAX`].
fn backoff(current: Duration, busy: bool) -> Duration {
    if busy {
        POLL_MIN
    } else {
        (current * 2).min(POLL_MAX)
    }
}

/// What an incoming `DCC` CTCP payload offers.
#[derive(Clone, Debug, PartialEq)]
pub enum DccOfferKind {
    /// `DCC CHAT <token> <ip> <port>` — a direct chat.
    Chat,
    /// `DCC SEND <file> <ip> <port> <size>` — an incoming file.
    Send { filename: String, size: u64 },
}

/// A parsed `DCC CHAT` / `DCC SEND` payload.
#[derive(Clone, Debug, PartialEq)]
pub struct ParsedDcc {
    pub kind: DccOfferKind,
    pub ip: Ipv4Addr,
    /// 0 for a passive offer (see `token`).
    pub port: u16,
    /// A passive (reverse) offer's token: the sender can't take
    /// connections, so the receiver listens and answers with its own
    /// address and this token.
    pub token: Option<String>,
}

/// A CTCP DCC line to send over the IRC connection. The manager never owns
/// an IRC socket — it builds the line and the caller (session or app) sends
/// it on the right session's connection.
#[derive(Debug)]
pub struct DccCtc {
    pub session: SessionId,
    /// A complete CRLF-terminated `PRIVMSG <peer> :\x01DCC …\x01` line.
    pub raw: String,
}

/// What handling an incoming `DCC` CTCP produced.
pub struct DccCtcpOutcome {
    /// A line for the server transcript (empty = nothing worth showing).
    pub line: String,
    /// A complete CRLF-terminated line to send back to the peer on the
    /// same connection: our `DCC ACCEPT` to their `DCC RESUME`.
    pub reply: Option<String>,
}

impl From<String> for DccCtcpOutcome {
    fn from(line: String) -> Self {
        Self { line, reply: None }
    }
}

/// One DCC chat session (a direct TCP chat with a peer).
pub struct DccChat {
    /// Stable identity — both threads (report events by this id, never by
    /// index, so a removed-then-recreated chat can't receive a stale
    /// event) and `Tab::DccChat` address a chat by this id.
    pub id: DccChatId,
    pub peer: String,
    /// The session the peer belongs to. Was `si: usize`, never fixed up
    /// when a session was removed — closing an earlier network could
    /// silently misfile a later network's chat under the wrong session. An
    /// id closes that: it either still resolves to the right session or
    /// doesn't resolve at all.
    pub session: SessionId,
    pub transcript: crate::transcript::Transcript,
    pub state: DccChatState,
    /// True when this chat was started by us offering (affects how an
    /// incoming `DCC CHAT` from the same peer is interpreted).
    pub we_offered: bool,
    /// A reverse offer from the peer was already consumed.
    pub got_reverse: bool,
    /// Stops the listener thread if the chat is closed before the peer
    /// ever connects (None once a connection arrived).
    pub listener_stop: Option<Sender<()>>,
    pub tx: Sender<DccCommand>,
}

impl DccChat {
    pub fn push_line(&mut self, line: String) {
        self.transcript.push_line(line);
    }

    pub fn chat(&mut self, at: i64, nick: &str, text: &str) {
        self.transcript.chat(at, nick, text);
    }

    /// One of the chat's connections came up. With the two-connection
    /// model both do, but "connected" is said once, when it opens.
    fn mark_connected(&mut self) {
        // a connect that lands after the chat closed doesn't reopen it
        if self.state == DccChatState::Closed {
            return;
        }
        if self.state == DccChatState::Waiting {
            self.push_line("*** DCC chat connected".into());
        }
        self.state = DccChatState::Open;
    }

    /// See [`crate::transcript::Transcript::read_abs`] — latches the
    /// grouped transcript's "New messages" divider for a DCC chat tab the
    /// same way a channel/DM/server tab's is.
    pub fn read_abs(&self) -> u64 {
        self.transcript.read_abs()
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum DccChatState {
    /// Offer sent / accepted — waiting for the connection(s) to come up.
    Waiting,
    /// At least one socket is up; the chat is usable.
    Open,
    Closed,
}

/// One file transfer (incoming or outgoing).
pub struct DccTransfer {
    pub id: DccTransferId,
    pub peer: String,
    pub session: SessionId,
    pub filename: String,
    /// Outgoing: the source file; incoming: the destination path.
    pub path: String,
    pub size: u64,
    pub received: u64,
    pub status: DccTransferStatus,
    pub direction: DccDirection,
    /// Command channel to the sender/receiver thread (None once its thread exited).
    pub cmd_tx: Option<Sender<DccCommand>>,
    /// The receiver half, moved into the thread when it spawns.
    pub cmd_rx: Option<Receiver<DccCommand>>,
    pub listener_stop: Option<Sender<()>>,
    /// When bytes first moved (set on the first progress sample).
    pub started_at: Option<Instant>,
    /// The previous progress sample, for the short-window rate calculation.
    pub last_sample: Option<(Instant, u64)>,
    /// Bytes/second, EMA-smoothed. `0.0` until two samples arrive, reset to
    /// `0.0` once finished (a done row shows no rate).
    pub rate: f64,
}

impl DccTransfer {
    /// Fold one progress sample into the transfer's rate estimate. `now`
    /// is a parameter, not `Instant::now()` internally, so tests can drive
    /// it deterministically without sleeping.
    ///
    /// The sender/receiver threads already throttle `TransferProgress` to at
    /// least 100ms apart, a reasonable sampling interval — so the rate is
    /// computed here in `DccManager::drain` rather than in the threads (no
    /// new event variant) or the UI (no natural place for per-transfer samples).
    pub fn note_progress(&mut self, now: Instant, bytes: u64) {
        if self.started_at.is_none() {
            self.started_at = Some(now);
        }
        if let Some((prev_t, prev_b)) = self.last_sample {
            let dt = now.duration_since(prev_t).as_secs_f64();
            // guards a burst producing division by ~0; dt is never this
            // small in practice since the threads throttle
            if dt > 0.02 && bytes >= prev_b {
                let instantaneous = (bytes - prev_b) as f64 / dt;
                self.rate = if self.rate == 0.0 {
                    instantaneous
                } else {
                    0.7 * self.rate + 0.3 * instantaneous
                };
            }
        }
        self.last_sample = Some((now, bytes));
        // a receiver is connected once data moves past where it started; a
        // sample at or below that (a resume left unanswered resets to 0)
        // leaves it connecting
        let receiving = self.status == DccTransferStatus::Connecting && bytes > self.received;
        self.received = bytes;
        if self.status == DccTransferStatus::Waiting || receiving {
            self.status = DccTransferStatus::Active;
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum DccTransferStatus {
    /// Outgoing offer — waiting for the peer to connect.
    Waiting,
    /// Connecting to the sender's listener (incoming, accepted).
    Connecting,
    Active,
    Done,
    Canceled,
    Failed(String),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum DccDirection {
    Send,
    Receive,
}

/// A received but not yet answered DCC offer (shown in the offers window).
#[derive(Clone, Debug)]
pub struct DccOffer {
    /// Stable identity — accepting/declining addresses an offer by this id,
    /// never by its position in `pending_offers`.
    pub id: DccOfferId,
    pub session: SessionId,
    pub peer: String,
    pub kind: DccOfferKind,
    pub ip: Ipv4Addr,
    /// 0 for a passive offer.
    pub port: u16,
    /// A passive offer's token (see [`ParsedDcc::token`]): accepting it
    /// listens here and tells the sender where, instead of connecting out.
    pub token: Option<String>,
}

/// The largest file auto-accept takes without asking (64 GiB). A receive
/// stops at the size the offer declares, so this bounds what a stranger's
/// offer can write to disk unattended.
pub const AUTO_ACCEPT_MAX_BYTES: u64 = 64 * 1024 * 1024 * 1024;

impl DccOffer {
    /// Whether auto-accept may take this offer without the user seeing it
    /// first: a file (accepting a chat connects out and hands the peer our
    /// address) of at most [`AUTO_ACCEPT_MAX_BYTES`], from a public
    /// address. Accepting means connecting to the peer's `ip:port`, so
    /// auto-accepting loopback or LAN offers would let anyone on IRC make
    /// the client probe the user's own network. Everything else stays
    /// pending for a manual decision.
    pub fn auto_acceptable(&self) -> bool {
        let DccOfferKind::Send { size, .. } = self.kind else {
            return false;
        };
        size <= AUTO_ACCEPT_MAX_BYTES && !self.targets_local_network()
    }

    /// Whether accepting would connect to this computer or the local
    /// network rather than to a peer on the internet — what a stranger
    /// would offer to make the client reach a service the user runs. A
    /// passive offer connects nowhere: the sender dials us.
    pub fn targets_local_network(&self) -> bool {
        !self.is_passive() && is_non_public(self.ip)
    }

    /// The `ip:port` accepting connects to; `None` for a passive offer.
    pub fn address(&self) -> Option<(Ipv4Addr, u16)> {
        (!self.is_passive()).then_some((self.ip, self.port))
    }

    /// A passive (reverse) offer: accepting listens for the sender.
    pub fn is_passive(&self) -> bool {
        self.token.is_some()
    }
}

/// Commands from the GUI to a chat / transfer thread.
#[derive(Debug)]
pub enum DccCommand {
    /// Append a text line to the chat send queue (flushed once a writable
    /// socket exists).
    SendLine(String),
    /// The peer connected to our listener — read their messages here.
    AttachIn(TcpStream),
    /// Connect to `ip:port` (the accept/reverse path), inside the thread so
    /// a slow connect never blocks the GUI.
    ConnectOut { ip: Ipv4Addr, port: u16 },
    /// The sender accepted our `DCC RESUME`: receive from `offset`.
    Resume { offset: u64 },
    /// User closed the session — exit without reporting.
    Close,
}

/// Events from the threads to the manager. All carry the stable `id`.
#[derive(Debug)]
enum DccEvent {
    ChatPeerConnected {
        id: u64,
        stream: TcpStream,
    },
    ChatConnectResult {
        id: u64,
        ok: bool,
        detail: String,
    },
    ChatLine {
        id: u64,
        line: String,
    },
    ChatClosed {
        id: u64,
    },
    ChatOverflow {
        id: u64,
    },
    /// Nobody dialed in to our chat listener within [`LISTEN_TIMEOUT`].
    ChatListenExpired {
        id: u64,
    },
    SendPeerConnected {
        id: u64,
        stream: TcpStream,
    },
    TransferProgress {
        id: u64,
        bytes: u64,
    },
    TransferDone {
        id: u64,
        ok: bool,
        detail: String,
    },
    /// A passive receive's `DCC RESUME` went unanswered: the manager now
    /// sends the offer's answer so the sender connects for the whole file.
    ResumeUnanswered {
        id: u64,
    },
    /// A hostname given to [`DccManager::learn_public_host`] resolved.
    PublicIp(Ipv4Addr),
}

/// Events surfaced to the app after a [`DccManager::drain`]. Carries final
/// indices (drain resolves ids) so the app can touch tabs directly.
#[derive(Debug)]
pub enum DccAppEvent {
    /// A new chat line arrived (unread is derived from the chat's
    /// transcript, so the index isn't needed).
    ChatLine,
    ChatClosed,
    /// A new incoming offer was recorded — the app should surface it.
    OfferArrived,
    /// A transfer finished; `text` is the log line for the server view,
    /// `peer` lets the app also mirror it into that peer's DM tab if open
    /// (see `IrcApp::request_xdcc_pack`).
    TransferDone {
        session: SessionId,
        peer: String,
        text: String,
    },
    /// A DCC CTCP line the app sends on its session: the answer to a
    /// passive offer whose resume request went unanswered.
    Send(DccCtc),
}

/// Where the address offers advertise came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AdvertisedFrom {
    /// The "DCC address" setting.
    Setting,
    /// An IRC server's view of us: this machine is behind a router.
    Server,
    /// This machine's own address.
    Local,
}

/// Where a transfer starts in its file, for the resume handshake, which
/// names a transfer by its offer's port. Kept for a send until the peer
/// connects (a `DCC RESUME` may move it), and for a receive while it
/// waits on the sender's `DCC ACCEPT`.
struct ResumePoint {
    transfer: DccTransferId,
    /// 0 for a passive offer, which `token` names instead.
    port: u16,
    token: Option<String>,
    offset: u64,
    /// A passive receive's answer to the offer (`DCC SEND … <token>`),
    /// sent once the resume is settled: the sender only connects after it.
    then_send: Option<String>,
}

/// Owns every DCC chat, transfer and pending offer, plus the event channel
/// every DCC thread reports into.
pub struct DccManager {
    pub chats: Vec<DccChat>,
    pub transfers: Vec<DccTransfer>,
    pub pending_offers: Vec<DccOffer>,
    /// Where incoming files are saved (tests point this at a temp dir).
    pub download_dir: PathBuf,
    /// Auto-accept every incoming DCC/XDCC offer without prompting. Off by default.
    pub auto_accept: bool,
    /// Durable record of completed downloads, so a repeat request can be
    /// recognized before it's downloaded again. Off by default, like
    /// `auto_accept` — an opt-in activity log.
    pub track_downloads: bool,
    /// Empty (and never written to disk) whenever `track_downloads` is
    /// false — see `download_history::DownloadHistoryStore::load`.
    pub download_history: crate::download_history::DownloadHistoryStore,
    /// The "DCC address" setting, as typed: empty means automatic, else
    /// the IPv4 address offers advertise (see [`parse_dcc_address`]).
    pub address_setting: String,
    /// The "DCC ports" setting, as typed: empty means any free port, else
    /// the port or range listeners bind in (see [`parse_port_range`]) —
    /// the ones to forward on a router.
    pub port_setting: String,
    /// This machine's address on its outbound route (resolved once at
    /// startup) — behind a router, a LAN address peers can't reach.
    local_ip: Ipv4Addr,
    /// Our address as an IRC server sees it (`USERHOST` on ourselves), if
    /// public: what a peer behind the internet can reach.
    learned_ip: Option<Ipv4Addr>,
    /// How long an offer's listener waits for the peer; [`LISTEN_TIMEOUT`]
    /// outside tests.
    listen_timeout: Duration,
    /// How long a resuming receiver waits for `DCC ACCEPT`;
    /// [`RESUME_TIMEOUT`] outside tests.
    resume_timeout: Duration,
    events: Receiver<DccEvent>,
    event_tx: EventSender,
    next_chat_id: IdGen<DccChatId>,
    next_transfer_id: IdGen<DccTransferId>,
    next_offer_id: IdGen<DccOfferId>,
    resume_points: Vec<ResumePoint>,
    /// Set when `handle_dcc_ctcp` recorded an offer; drained as
    /// [`DccAppEvent::OfferArrived`].
    new_offer: bool,
    waker: Waker,
}

#[cfg(test)]
#[path = "tests.rs"]
mod tests;
