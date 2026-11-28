//! Client-side slash commands: the table the input bar completes from, the
//! translation from `/msg nick hi` to the RFC 2812 line to send, and the
//! §2.3 512-byte line-length splitting that goes with it.

/// Split a string into its first word and the (trimmed) remainder.
pub fn split_first_word(s: &str) -> (&str, &str) {
    match s.find(' ') {
        Some(i) => (&s[..i], s[i + 1..].trim()),
        None => (s, ""),
    }
}

/// Split a wire line that exceeds `max_bytes` into chunks at word
/// boundaries; unbroken text falls back to a hard cut at `max_bytes`.
pub fn split_long_message(line: &str, max_bytes: usize) -> Vec<String> {
    if line.len() <= max_bytes {
        return vec![line.to_string()];
    }
    let mut chunks = Vec::new();
    let mut remaining = line;
    while !remaining.is_empty() {
        if remaining.len() <= max_bytes {
            chunks.push(remaining.to_string());
            break;
        }
        // last space at or before max_bytes
        let spaces: Vec<usize> = remaining
            .char_indices()
            .take_while(|(i, _)| *i <= max_bytes)
            .filter(|(_, c)| *c == ' ')
            .map(|(i, _)| i)
            .collect();
        let cut = spaces.last().copied();
        match cut {
            Some(i) if i > 0 => {
                chunks.push(remaining[..i].to_string());
                remaining = remaining[i + 1..].trim_start(); // drop the space
            }
            _ => {
                // No space in range (or at offset 0): hard cut.
                let mut i = max_bytes;
                while !remaining.is_char_boundary(i) {
                    i -= 1;
                }
                chunks.push(remaining[..i].to_string());
                remaining = remaining[i..].trim_start();
            }
        }
    }
    chunks
}

/// Split a `PRIVMSG`/`NOTICE` wire line into complete lines of at most
/// `max_bytes` each. Only the trailing text is split: every chunk repeats
/// the `<CMD> <target> :` header, and a CTCP `ACTION` is re-framed per
/// chunk, so no continuation can be read by the server as a command of its
/// own. Returns `None` for anything that isn't a message line (or whose
/// header leaves no room for text), so the caller decides what to do.
pub fn split_message_line(line: &str, max_bytes: usize) -> Option<Vec<String>> {
    let (cmd, rest) = line.split_once(' ')?;
    if !cmd.eq_ignore_ascii_case("PRIVMSG") && !cmd.eq_ignore_ascii_case("NOTICE") {
        return None;
    }
    let (target, text) = rest.split_once(" :")?;
    if target.is_empty() || target.contains(' ') {
        return None;
    }
    if line.len() <= max_bytes {
        return Some(vec![line.to_string()]);
    }
    let (open, inner, close) = match text
        .strip_prefix("\u{1}ACTION ")
        .and_then(|t| t.strip_suffix('\u{1}'))
    {
        Some(inner) => ("\u{1}ACTION ", inner, "\u{1}"),
        None => ("", text, ""),
    };
    let header = format!("{cmd} {target} :{open}");
    // Leave enough room that a chunk carries real text, not a byte or two.
    let budget = max_bytes.checked_sub(header.len() + close.len())?;
    if budget < 32 {
        return None;
    }
    Some(
        split_long_message(inner, budget)
            .into_iter()
            .map(|chunk| format!("{header}{chunk}{close}"))
            .collect(),
    )
}

/// Translate a slash command (the text after the leading '/') into the raw
/// RFC 2812 line to send on the wire. Returns `None` for commands with a
/// missing required argument (e.g. `/msg` with no target).
///
/// The returned line has NO trailing CRLF — `send_line` adds it and enforces
/// the RFC 2812 §2.3 512-byte limit.
pub fn translate_slash(rest: &str) -> Option<String> {
    let (cmd, arg) = match rest.find(' ') {
        Some(i) => (rest[..i].to_string(), rest[i + 1..].trim().to_string()),
        None => (rest.to_string(), String::new()),
    };
    let upper = cmd.to_uppercase();
    match upper.as_str() {
        // §3.3.1 / §3.3.2 — PRIVMSG and NOTICE take a colon-prefixed trailing
        // message so it may contain spaces.
        "MSG" | "PRIVMSG" => {
            let (target, msg) = split_first_word(&arg);
            if target.is_empty() {
                None
            } else {
                Some(format!("PRIVMSG {target} :{msg}"))
            }
        }
        "NOTICE" => {
            let (target, msg) = split_first_word(&arg);
            if target.is_empty() {
                None
            } else {
                Some(format!("NOTICE {target} :{msg}"))
            }
        }
        // §4.1 — AWAY takes a colon-prefixed (possibly empty) message.
        "AWAY" => Some(format!("AWAY :{arg}")),
        // Everything else passes arguments through verbatim.
        _ => {
            if arg.is_empty() {
                Some(upper)
            } else {
                Some(format!("{upper} {arg}"))
            }
        }
    }
}

/// One user-facing slash command, for the input bar's completion popup.
pub struct SlashCommand {
    /// Lowercase name without the leading '/'.
    pub name: &'static str,
    /// Argument shape shown beside the name, e.g. "<#channel> [reason]".
    pub usage: &'static str,
    /// One-line description.
    pub help: &'static str,
}

/// Every command the client handles specially (`ServerSession::run_slash_command`,
/// src/session.rs) or documents (README's command table). Kept sorted by
/// `name` — a test pins the order, and `command_matches` relies on it being
/// stable (though not on it being sorted).
///
/// `usage` strings mirror the `Usage:` messages `run_slash_command` logs on a
/// bad invocation, so the popup and the error log never disagree.
pub const SLASH_COMMANDS: &[SlashCommand] = &[
    SlashCommand {
        name: "away",
        usage: "[message]",
        help: "Mark yourself away, or back with no message",
    },
    SlashCommand {
        name: "dcc",
        usage: "chat <nick> | send <nick> <file>",
        help: "Direct chat or file transfer with a nick",
    },
    SlashCommand {
        name: "join",
        usage: "<#channel>[,#channel2,...] [key]",
        help: "Join one or more channels",
    },
    SlashCommand {
        name: "list",
        usage: "[#channel1,#channel2,...]",
        help: "Browse (or query) channels on the server",
    },
    SlashCommand {
        name: "me",
        usage: "<text>",
        help: "Send an action to the current channel or DM",
    },
    SlashCommand {
        name: "mode",
        usage: "<#channel|nick> <modes> [args]",
        help: "View or change channel/user modes",
    },
    SlashCommand {
        name: "msg",
        usage: "<target> <message>",
        help: "Send a private message to a nick or channel",
    },
    SlashCommand {
        name: "names",
        usage: "<#channel>",
        help: "List the nicks in a channel",
    },
    SlashCommand {
        name: "nick",
        usage: "<newnick>",
        help: "Change your nickname",
    },
    SlashCommand {
        name: "notice",
        usage: "<target> <message>",
        help: "Send a notice to a nick or channel",
    },
    SlashCommand {
        name: "part",
        usage: "[#channel] [reason]",
        help: "Leave a channel (default: the active one)",
    },
    SlashCommand {
        name: "quit",
        usage: "[message]",
        help: "Disconnect from the server",
    },
    SlashCommand {
        name: "topic",
        usage: "<#channel> [text]",
        help: "View or set a channel's topic",
    },
    SlashCommand {
        name: "who",
        usage: "<#channel|mask>",
        help: "List users matching a channel or mask",
    },
    SlashCommand {
        name: "whois",
        usage: "<nick>",
        help: "Look up a user's connection info",
    },
    SlashCommand {
        name: "whowas",
        usage: "<nick>",
        help: "Look up a nick that has since disconnected",
    },
];

/// Commands whose name starts with `prefix` (case-insensitive). An empty
/// prefix returns them all, so typing a bare '/' lists everything.
pub fn command_matches(prefix: &str) -> Vec<&'static SlashCommand> {
    let lower = prefix.to_lowercase();
    SLASH_COMMANDS
        .iter()
        .filter(|c| c.name.starts_with(&lower))
        .collect()
}
