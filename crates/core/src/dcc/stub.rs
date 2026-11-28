//! Stand-in for [`crate::dcc`] when the `dcc` feature is disabled (mobile:
//! no reliable inbound TCP, and the process suspends in the background, so
//! DCC's threads have nowhere to live). Mirrors the real module's public
//! surface with inert bodies — `chats`/`transfers`/`pending_offers` stay
//! permanently empty, so every caller in `crate::app`/`crate::session`
//! degrades gracefully with no `#[cfg]` of its own. See `crate::dcc` for
//! what each type/method does when DCC is on.

use std::net::Ipv4Addr;
use std::path::PathBuf;

use crate::ids::{DccChatId, DccOfferId, DccTransferId, SessionId};
use crate::wake::Waker;

/// The default download folder — real even in the stub, so a settings
/// round-trip (`Config::download_dir`) shows the same value regardless of
/// whether DCC can use it. See [`crate::paths::default_downloads_dir`].
pub fn downloads_dir() -> PathBuf {
    crate::paths::default_downloads_dir()
}

// re-exported, not reimplemented: these are pure, so the stub can use the
// real ones (a stub copy had previously drifted, sanitising filenames less carefully)
pub(crate) mod pure;
pub use pure::{format_eta, format_rate, format_size, sanitize_filename};

#[derive(Clone, Debug, PartialEq)]
pub enum DccOfferKind {
    Chat,
    Send { filename: String, size: u64 },
}

// parse_dcc_args/parse_ip_token/local_ip/resolve_local_ip/ParsedDcc are NOT
// mirrored here: nothing outside crate::dcc calls them, so a stub copy
// would just be dead code pretending to keep the surfaces in sync

#[derive(Debug)]
pub struct DccCtc {
    pub session: SessionId,
    pub raw: String,
}

pub struct DccCtcpOutcome {
    pub line: String,
    pub reply: Option<String>,
}

/// Never constructed — `DccManager::chats` stays empty. Carries the same
/// fields (`id`/`peer`/`session`/`transcript`) and methods as the real
/// `dcc::DccChat` because `IrcApp::tab_entries`/`transcript_for`/
/// `handle_input` read and call them (dead code once `chats` is always
/// empty, but it must still type-check).
pub struct DccChat {
    pub id: DccChatId,
    pub peer: String,
    pub session: SessionId,
    pub transcript: crate::transcript::Transcript,
}

impl DccChat {
    pub fn push_line(&mut self, _line: String) {}

    pub fn chat(&mut self, _at: i64, _nick: &str, _text: &str) {}

    /// No transcript to have a boundary in — see the real
    /// `dcc::DccChat::read_abs` this mirrors.
    pub fn read_abs(&self) -> u64 {
        0
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum DccChatState {
    Waiting,
    Open,
    Closed,
}

/// Never constructed — `DccManager::transfers` stays empty. Carries a real
/// `status` field because `IrcApp::active_transfer_count` matches on it
/// (dead code once `transfers` is always empty, but it must still type-check).
pub struct DccTransfer {
    pub status: DccTransferStatus,
}

#[derive(Clone, Debug, PartialEq)]
pub enum DccTransferStatus {
    Waiting,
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

/// Never constructed — `DccManager::pending_offers` stays empty.
#[derive(Clone, Debug)]
pub struct DccOffer {
    pub id: DccOfferId,
    pub session: SessionId,
    pub peer: String,
    pub kind: DccOfferKind,
}

impl DccOffer {
    pub fn auto_acceptable(&self) -> bool {
        false
    }

    pub fn targets_local_network(&self) -> bool {
        false
    }

    pub fn address(&self) -> Option<(Ipv4Addr, u16)> {
        None
    }

    pub fn is_passive(&self) -> bool {
        false
    }
}

#[derive(Debug)]
pub enum DccAppEvent {
    ChatLine,
    ChatClosed,
    OfferArrived,
    TransferDone {
        session: SessionId,
        peer: String,
        text: String,
    },
    Send(DccCtc),
}

/// Always empty — nothing offers, accepts, or transfers anything.
pub struct DccManager {
    pub chats: Vec<DccChat>,
    pub transfers: Vec<DccTransfer>,
    pub pending_offers: Vec<DccOffer>,
    /// Kept settable (config round-trips through it) even though nothing
    /// is ever written there.
    pub download_dir: PathBuf,
    /// Kept settable (config round-trips through it) even though
    /// `pending_offers` never has anything in it to auto-accept.
    pub auto_accept: bool,
    /// Kept settable (config round-trips through it) even though nothing
    /// ever finishes a transfer to record.
    pub track_downloads: bool,
    /// Always empty in this build — nothing ever completes a download to
    /// record, but `IrcApp::request_xdcc_pack`'s duplicate check reads it
    /// unconditionally, so the field (and the real, feature-independent
    /// store type) must still exist here.
    pub download_history: crate::download_history::DownloadHistoryStore,
    /// Kept settable (config round-trips through it) even though nothing
    /// is ever offered with it.
    pub address_setting: String,
    /// Same as `address_setting`: round-tripped, never used.
    pub port_setting: String,
}

impl DccManager {
    pub fn new(_waker: Waker) -> Self {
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
        }
    }

    /// Never: there are no offers to advertise an address in.
    pub fn wants_public_ip(&self) -> bool {
        false
    }

    pub fn learn_public_host(&mut self, _host: &str) {}

    pub fn with_local_ip(waker: Waker, _local_ip: Ipv4Addr) -> Self {
        Self::new(waker)
    }

    pub fn shutdown(&mut self, _timeout: std::time::Duration) -> bool {
        true
    }

    pub fn drain(&mut self) -> Vec<DccAppEvent> {
        Vec::new()
    }

    /// Always `None` — `chats` stays empty.
    pub fn chat_index(&self, _id: DccChatId) -> Option<usize> {
        None
    }

    pub fn offer_chat(&mut self, _session: SessionId, _peer: &str) -> Option<(DccChatId, DccCtc)> {
        None
    }

    pub fn accept_chat_offer(&mut self, _id: DccOfferId) -> Option<(DccChatId, DccCtc)> {
        None
    }

    pub fn send_chat_line(&mut self, _id: DccChatId, _text: &str) -> bool {
        false
    }

    pub fn unread(&self, _id: DccChatId) -> usize {
        0
    }

    pub fn mark_read(&mut self, _id: DccChatId) {}

    pub fn remove_chat(&mut self, _id: DccChatId) {}

    pub fn offer_send(
        &mut self,
        _session: SessionId,
        _peer: &str,
        _path: &str,
    ) -> Option<(DccTransferId, DccCtc)> {
        None
    }

    pub fn accept_send_offer(
        &mut self,
        _id: DccOfferId,
    ) -> Option<(DccTransferId, Option<DccCtc>)> {
        None
    }

    pub fn is_resuming(&self, _id: DccTransferId) -> bool {
        false
    }

    pub fn failure(&self, _id: DccTransferId) -> Option<String> {
        None
    }

    pub fn cancel_transfer(&mut self, _id: DccTransferId) {}

    pub fn remove_transfer(&mut self, _id: DccTransferId) {}

    pub fn clear_finished(&mut self) {}

    pub fn decline_offer(&mut self, _id: DccOfferId) -> Option<DccOffer> {
        None
    }

    pub fn handle_dcc_ctcp(
        &mut self,
        _session: SessionId,
        _peer: &str,
        _args: &str,
    ) -> DccCtcpOutcome {
        DccCtcpOutcome {
            line: "[dcc] DCC is not available in this build".into(),
            reply: None,
        }
    }
}
