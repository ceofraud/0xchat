//! CTCP query replies (`VERSION`, `TIME`, `PING`, `CLIENTINFO`).
//!
//! Answered on the connection thread rather than surfaced to the GUI: a
//! CTCP query wants a reply within a round trip, and none of these need
//! any application state to produce.

use irc_proto::numerics::civil_from_days;
use irc_proto::IrcMessage;
use std::time::{Duration, Instant};

/// The version string reported in CTCP VERSION replies, sourced at compile
/// time from the workspace's version.json (see build.rs).
pub(super) const CTCP_VERSION: &str = concat!("0xchat ", env!("OXCHAT_VERSION"));

/// At most this many CTCP replies go out per [`CTCP_WINDOW`]; the rest are
/// dropped, so a CTCP flood can't get us disconnected for Excess Flood.
const CTCP_BURST: u32 = 3;
const CTCP_WINDOW: Duration = Duration::from_secs(2);

/// The connection thread's CTCP answering state: the nick we currently hold
/// (it changes on a 433 fallback or `/nick` after connecting) and the
/// reply rate limit.
pub(super) struct CtcpResponder {
    nick: String,
    window_start: Option<Instant>,
    sent_in_window: u32,
}

impl CtcpResponder {
    pub(super) fn new(nick: String) -> Self {
        Self {
            nick,
            window_start: None,
            sent_in_window: 0,
        }
    }

    /// Follow our own nick: 001 names it as the server registered it, and a
    /// `NICK` from our old nick renames us.
    pub(super) fn observe(&mut self, msg: &IrcMessage) {
        match msg.command.as_str() {
            "001" => {
                if let Some(n) = msg.params.first().filter(|n| !n.is_empty()) {
                    self.nick.clone_from(n);
                }
            }
            "NICK" => {
                let ours = msg
                    .prefix_nick()
                    .is_some_and(|p| p.eq_ignore_ascii_case(&self.nick));
                if let Some(n) = msg.params.first().filter(|n| !n.is_empty() && ours) {
                    self.nick.clone_from(n);
                }
            }
            _ => {}
        }
    }

    /// The reply to send for `msg`, if it is a CTCP query to us and the
    /// rate limit allows one right now.
    pub(super) fn reply(&mut self, msg: &IrcMessage, now: Instant) -> Option<String> {
        let reply = ctcp_reply(msg, &self.nick)?;
        match self.window_start {
            Some(start) if now.duration_since(start) < CTCP_WINDOW => {
                if self.sent_in_window >= CTCP_BURST {
                    return None;
                }
                self.sent_in_window += 1;
            }
            _ => {
                self.window_start = Some(now);
                self.sent_in_window = 1;
            }
        }
        Some(reply)
    }
}

/// If `msg` is a CTCP query (a `PRIVMSG` whose trailing text is framed with
/// SOH `\x01…\x01`) addressed to `our_nick`, return the NOTICE reply to send
/// back. `VERSION`, `TIME` and `PING` are answered; unknown commands are
/// ignored (returning `None`). A `NOTICE` is never answered: CTCP replies
/// travel as NOTICEs, so answering one would let two clients bounce
/// replies off each other forever.
pub(super) fn ctcp_reply(msg: &IrcMessage, our_nick: &str) -> Option<String> {
    if msg.command != "PRIVMSG" {
        return None;
    }
    let target = msg.params.first()?;
    // Only answer queries addressed to us — never to a channel.
    if !target.eq_ignore_ascii_case(our_nick) {
        return None;
    }
    let sender = msg.prefix_nick()?;
    if sender.is_empty() {
        return None;
    }
    let text = msg.params.last()?;
    let (cmd, args) = crate::format::parse_ctcp(text)?;
    let reply_payload = match cmd.to_uppercase().as_str() {
        "VERSION" => format!("\u{1}VERSION {CTCP_VERSION}\u{1}"),
        "TIME" => format!("\u{1}TIME {}\u{1}", utc_now_string()),
        "PING" => format!("\u{1}PING {args}\u{1}"),
        "CLIENTINFO" => "\u{1}CLIENTINFO VERSION TIME PING CLIENTINFO\u{1}".to_string(),
        _ => return None, // unknown CTCP — ignore silently
    };
    Some(format!("NOTICE {sender} :{reply_payload}\r\n"))
}

/// The current UTC time as an ISO-like string (`2026-08-26 12:34:56 UTC`),
/// used for CTCP TIME replies.
pub(super) fn utc_now_string() -> String {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default();
    let secs = now.as_secs() as i64;
    let days = secs.div_euclid(86400);
    let tod = secs.rem_euclid(86400);
    let (y, mo, d) = civil_from_days(days);
    format!(
        "{y:04}-{mo:02}-{d:02} {:02}:{:02}:{:02} UTC",
        tod / 3600,
        (tod % 3600) / 60,
        tod % 60
    )
}
