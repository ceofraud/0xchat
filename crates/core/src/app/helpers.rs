//! Small free-standing helpers shared across the app module: server-row
//! status text and the session status color. UI-framework-specific helpers
//! live in each frontend crate instead.

use crate::config::ServerEntry;
use crate::session::ServerSession;
use irc_proto::color::Rgb;
use irc_proto::palette::{DANGER, SUCCESS, WARNING};

/// Split a server's auto-join field (a comma-separated channel list, e.g.
/// `"#general, #linux"`) into channel names: trimmed, empties dropped,
/// duplicates removed case-insensitively (channel names are
/// case-insensitive per RFC 2812 §1.3).
pub fn parse_auto_join(s: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for part in s.split(',') {
        let part = part.trim();
        if part.is_empty() || out.iter().any(|c| c.eq_ignore_ascii_case(part)) {
            continue;
        }
        out.push(part.to_string());
    }
    out
}

/// A saved server's display label: its name, or `host:port` when it has
/// none — plus the host in parentheses when named, so entries stay
/// distinguishable when several servers share a name. Shared by the
/// Connection menu and the command palette.
pub fn saved_server_label(srv: &ServerEntry) -> String {
    if srv.name.is_empty() {
        format!("{}:{}", srv.host, srv.port)
    } else {
        format!("{}  ({})", srv.name, srv.host)
    }
}

/// The status text for a row in the Servers tab's live-connections list: the
/// STATE, not the raw connection status. Raw errors (e.g. "connect failed:
/// …") live in the server tab's transcript and the status bar — they are not
/// repeated here, between the global identity and the server widgets.
pub fn session_row_state(s: &ServerSession) -> String {
    if s.registered {
        "connected".into()
    } else if s.connected {
        "registering…".into()
    } else if s.connecting {
        "connecting…".into()
    } else if s.reconnect_pending {
        "reconnecting…".into()
    } else {
        "not connected".into()
    }
}

/// The TLS badge shown in the Server tab's connection-info header.
pub fn tls_badge(tls: bool, unverified: bool) -> &'static str {
    match (tls, unverified) {
        (true, true) => "TLS (certificate not verified)",
        (true, false) => "TLS",
        (false, _) => "plain",
    }
}

/// Whether a session has anything worth showing in the sidebar — no
/// connection, no open channel browser/MOTD, no channels/DMs and no
/// transcript is pure bookkeeping (a saved-but-never-connected server),
/// and both frontends skip its row.
///
/// The transcript check matters on its own: a disconnect with no
/// auto-reconnect clears `connected`/`connecting` and empties
/// `channels`/`dms` — without it the row would vanish immediately, taking
/// the disconnect reason (an `[error]`/`ERROR` line) with it. Keeping the
/// row up while `log` has anything means closing it is always explicit
/// (the row's Close), never something that happens to you.
pub fn has_tabs(s: &ServerSession) -> bool {
    s.connected
        || s.connecting
        || s.channel_list_open
        || s.motd_open
        || !s.channels.is_empty()
        || !s.dms.is_empty()
        || !s.log.is_empty()
}

/// The status color for a session's connection state, shared by the status
/// bar and the Server tab's info header: red for a failed attempt, green once
/// registered, amber while the transport is up but unregistered, gray
/// otherwise.
pub fn session_status_color(s: &ServerSession) -> Rgb {
    if s.status.starts_with("Error:") {
        DANGER
    } else if s.registered {
        SUCCESS
    } else if s.connected {
        WARNING
    } else {
        Rgb::new(160, 160, 160) // egui::Color32::GRAY
    }
}
