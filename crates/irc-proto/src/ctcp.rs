//! CTCP framing: `PRIVMSG`/`NOTICE` text wrapped in SOH () is a CTCP
//! query/reply (`ACTION`, `VERSION`, `TIME`, `PING`, `DCC`) not chat text.

/// If `text` is CTCP-framed (`\x01COMMAND args\x01`), return the command
/// and its (trimmed) arguments. The closing `\x01` is optional: some
/// clients leave it off, and the message is still CTCP, not chat text.
pub fn parse_ctcp(text: &str) -> Option<(&str, &str)> {
    let inner = text.trim().strip_prefix('\u{1}')?;
    let inner = inner.strip_suffix('\u{1}').unwrap_or(inner);
    let (command, args) = match inner.find(' ') {
        Some(i) => (&inner[..i], inner[i + 1..].trim()),
        None => (inner, ""),
    };
    (!command.is_empty()).then_some((command, args))
}
