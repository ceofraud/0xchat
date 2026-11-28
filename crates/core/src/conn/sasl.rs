//! IRCv3 capability negotiation and SASL PLAIN authentication, plus the
//! hand-rolled base64 they need (RFC 4648 — a dependency for one encoder
//! would not pay for itself).

/// The capabilities this client asks for, when the server offers them.
///
/// Only capabilities whose messages are actually handled belong here —
/// requesting one the client ignores means the server sends traffic that
/// renders as raw noise:
///
/// - `sasl` — authenticate before registration completes. Requested only
///   when there are credentials to send and the server takes `PLAIN`.
/// - `server-time` — the `@time` tag; without it a bouncer's replayed
///   backlog and netsplit history all take the moment we read the socket.
/// - `multi-prefix` — a `353` NAMES reply lists *every* status a member
///   holds, not just the highest (see `irc_proto::modes::parse_names`).
/// - `message-tags` — tags on messages generally, not just ones a
///   specific capability implies (`TAGMSG` is consumed silently).
/// - `cap-notify` — capabilities may appear/disappear mid-session; a
///   `CAP NEW` offering one of these is requested on the spot.
/// - `away-notify` — `AWAY` broadcasts for members of shared channels,
///   so the nick list can show who is away.
/// - `account-notify` / `extended-join` — the services account of each
///   member, from `ACCOUNT` and the account field `JOIN` then carries.
/// - `chghost` — a host change arrives as one `CHGHOST` instead of a fake
///   QUIT and JOIN in every shared channel.
/// - `invite-notify` — invites to a channel we are in are shown there.
/// - `batch` — netsplits and netjoins arrive as one `BATCH`, summarised in
///   a single line per channel instead of one QUIT or JOIN per member.
///
/// Deliberately absent: `echo-message` (without `labeled-response` our own
/// lines would only appear after a round trip), `userhost-in-names`,
/// `setname` and `account-tag` — each delivers data this client has no
/// use for yet.
pub const WANTED_CAPS: &[&str] = &[
    "sasl",
    "server-time",
    "multi-prefix",
    "message-tags",
    "cap-notify",
    "away-notify",
    "account-notify",
    "extended-join",
    "chghost",
    "invite-notify",
    "batch",
];

/// The longest `AUTHENTICATE` payload one line may carry; longer payloads
/// are split into lines of this size (IRCv3 SASL 3.1).
const AUTHENTICATE_CHUNK: usize = 400;

/// Intersect the capabilities the server advertised with [`WANTED_CAPS`],
/// preserving our own order so the `CAP REQ` line is deterministic.
///
/// An advertised capability may carry a value (`sasl=PLAIN`, `draft/x=y`);
/// only the name before `=` is compared. `sasl` is dropped unless there
/// are credentials to authenticate with, and when its value lists the
/// mechanisms on offer without `PLAIN`, the only one this client speaks.
pub fn caps_to_request(advertised: &str, want_sasl: bool) -> Vec<&'static str> {
    let offered: Vec<(&str, Option<&str>)> = advertised
        .split_whitespace()
        .map(|c| match c.split_once('=') {
            Some((name, value)) => (name, Some(value)),
            None => (c, None),
        })
        .collect();
    let plain_offered = |value: Option<&str>| {
        value.is_none_or(|mechs| mechs.split(',').any(|m| m.eq_ignore_ascii_case("PLAIN")))
    };
    WANTED_CAPS
        .iter()
        .copied()
        .filter(|w| *w != "sasl" || want_sasl)
        .filter(|w| {
            offered.iter().any(|(name, value)| {
                name.eq_ignore_ascii_case(w) && (*w != "sasl" || plain_offered(*value))
            })
        })
        .collect()
}

/// The `CAP REQ` answering a `CAP NEW` (IRCv3 `cap-notify`): whichever of
/// the newly offered capabilities we want, or `None`. `sasl` is never
/// requested this way — authenticating happens before registration only.
pub(super) fn cap_new_request(params: &[String]) -> Option<String> {
    if params.get(1).map(String::as_str) != Some("NEW") {
        return None;
    }
    let wanted = caps_to_request(params.last()?, false);
    (!wanted.is_empty()).then(|| format!("CAP REQ :{}\r\n", wanted.join(" ")))
}

/// The IRCv3 CAP/SASL handshake state, advanced by [`sasl_step`] for each
/// incoming line.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) enum SaslState {
    /// `CAP LS 302` was sent; waiting for the server's `CAP * LS` reply.
    WaitLs,
    /// `CAP REQ` was sent; waiting for `ACK`/`NAK`.
    WaitAck,
    /// `AUTHENTICATE PLAIN` was sent; waiting for the server's
    /// `AUTHENTICATE +` prompt.
    WaitAuthPrompt,
    /// `AUTHENTICATE <base64>` was sent; waiting for the SASL result
    /// numeric (`900`/`903` success, `902`/`904`…`907` failure).
    WaitAuthResult,
    /// A `CAP REQ` with no `sasl` in it was sent; the ACK (or NAK) simply
    /// ends negotiation — no authentication exchange follows.
    WaitAckNoSasl,
    /// `CAP END` was sent (or is not needed); registration proceeds.
    Done,
}

/// The SASL PLAIN payload, base64-encoded: `\0<account>\0<password>`
/// (RFC 4422 §4). The account is the nick field.
pub(super) fn sasl_plain_payload(account: &str, password: &str) -> String {
    base64_encode(format!("\0{account}\0{password}").as_bytes())
}

/// The `AUTHENTICATE` line(s) carrying `payload`: 400 bytes per line, and
/// a closing `AUTHENTICATE +` when the last line was exactly full, so the
/// server can tell the payload ended (IRCv3 SASL 3.1). Base64 is ASCII, so
/// the split never lands inside a character.
pub(super) fn authenticate_lines(payload: &str) -> String {
    let mut out = String::new();
    let mut rest = payload;
    while rest.len() >= AUTHENTICATE_CHUNK {
        let (chunk, tail) = rest.split_at(AUTHENTICATE_CHUNK);
        out.push_str(&format!("AUTHENTICATE {chunk}\r\n"));
        rest = tail;
    }
    if rest.is_empty() {
        out.push_str("AUTHENTICATE +\r\n");
    } else {
        out.push_str(&format!("AUTHENTICATE {rest}\r\n"));
    }
    out
}

/// RFC 4648 base64, hand-rolled to avoid a dependency.
pub(super) fn base64_encode(data: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for chunk in data.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = *chunk.get(1).unwrap_or(&0) as u32;
        let b2 = *chunk.get(2).unwrap_or(&0) as u32;
        let n = (b0 << 16) | (b1 << 8) | b2;
        out.push(ALPHABET[(n >> 18) as usize & 63] as char);
        out.push(ALPHABET[(n >> 12) as usize & 63] as char);
        out.push(if chunk.len() > 1 {
            ALPHABET[(n >> 6) as usize & 63] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            ALPHABET[n as usize & 63] as char
        } else {
            '='
        });
    }
    out
}

/// Advance the CAP/SASL handshake for one incoming line. Returns the next
/// state and, when the client must speak, the raw line to send (CRLF
/// included). `sasl_wanted` is whether a password is set (only then do we
/// request SASL); `account`/`password` build the PLAIN payload. `caps_acc`
/// accumulates a `CAP LS 302` reply spanning multiple lines — callers own
/// it for one connection attempt and pass the same buffer every call.
pub(super) fn sasl_step(
    state: SaslState,
    sasl_wanted: bool,
    account: &str,
    password: &str,
    cmd: &str,
    params: &[String],
    caps_acc: &mut String,
) -> (SaslState, Option<String>) {
    // CAP lines are "CAP <target> <subcommand> [:<caps>]"; subcommand is
    // params[1] (params[0] is the target, usually "*")
    let sub = params.get(1).map_or("", String::as_str);
    match state {
        SaslState::Done => (SaslState::Done, None),
        SaslState::WaitLs => {
            if cmd == "CAP" && sub == "LS" {
                // a 302-style LS reply can span several lines: every line
                // but the last carries a literal '*' right after LS
                // ("CAP * LS * :<partial>"); the final line omits it. A
                // single-line decision reads only part of the offered caps
                // and can send CAP END mid-listing, which some IRCds
                // (UnrealIRCd included) treat as non-compliant. So:
                // accumulate until the continuation marker is gone.
                let more_lines_follow = params.get(2).map(String::as_str) == Some("*");
                let chunk = params.last().map_or("", String::as_str);
                if !caps_acc.is_empty() {
                    caps_acc.push(' ');
                }
                caps_acc.push_str(chunk);
                if more_lines_follow {
                    return (state, None);
                }
                let wanted = caps_to_request(caps_acc, sasl_wanted);
                if wanted.is_empty() {
                    return (SaslState::Done, Some("CAP END\r\n".into()));
                }
                let line = format!("CAP REQ :{}\r\n", wanted.join(" "));
                // only a SASL request has anything to wait for beyond ACK
                if wanted.contains(&"sasl") {
                    (SaslState::WaitAck, Some(line))
                } else {
                    (SaslState::WaitAckNoSasl, Some(line))
                }
            } else if cmd == "001" {
                // a non-CAP server that ignored our CAP LS: nothing to end
                (SaslState::Done, None)
            } else {
                (state, None)
            }
        }
        SaslState::WaitAckNoSasl => {
            // ACK or NAK makes no difference: nothing else was going to be
            // sent. 001 (welcomed without answering) also ends it.
            if (cmd == "CAP" && (sub == "ACK" || sub == "NAK")) || cmd == "001" {
                (SaslState::Done, Some("CAP END\r\n".into()))
            } else {
                (state, None)
            }
        }
        SaslState::WaitAck => {
            if cmd == "CAP" && sub == "ACK" {
                (
                    SaslState::WaitAuthPrompt,
                    Some("AUTHENTICATE PLAIN\r\n".into()),
                )
            } else if (cmd == "CAP" && sub == "NAK") || cmd == "001" {
                // NAK: server refused SASL. 001: welcomed without
                // answering. Either way, stop waiting and end negotiation.
                (SaslState::Done, Some("CAP END\r\n".into()))
            } else {
                (state, None)
            }
        }
        SaslState::WaitAuthPrompt => {
            if cmd == "AUTHENTICATE" && params.first().map(String::as_str) == Some("+") {
                let payload = sasl_plain_payload(account, password);
                (
                    SaslState::WaitAuthResult,
                    Some(authenticate_lines(&payload)),
                )
            } else if cmd == "001" {
                (SaslState::Done, Some("CAP END\r\n".into()))
            } else {
                (state, None)
            }
        }
        SaslState::WaitAuthResult => {
            if matches!(cmd, "900" | "903") {
                (SaslState::Done, Some("CAP END\r\n".into()))
            } else if matches!(cmd, "902" | "904" | "905" | "906" | "907") {
                // SASL failed — fall back to registering without it
                (SaslState::Done, Some("CAP END\r\n".into()))
            } else if cmd == "001" {
                (SaslState::Done, Some("CAP END\r\n".into()))
            } else {
                (state, None)
            }
        }
    }
}
