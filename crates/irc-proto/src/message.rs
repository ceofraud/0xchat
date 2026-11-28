//! RFC 2812 §2.3.1 message grammar, extended with an optional IRCv3
//! `@key=value;…` tags block (see [`crate::tags`]):
//!
//! ```bnf
//! message  =  [ "@" tags SPACE ] [ ":" prefix SPACE ] command [ params ] crlf
//! prefix   =  servername / ( nickname [ [ "!" user ] "@" host ] )
//! command  =  1*letter / 3digit
//! params   =  *14( SPACE middle ) [ SPACE ":" trailing ]
//! ```

use crate::tags::Tags;

/// A parsed IRC message.
#[derive(Debug, Clone, Default)]
pub struct IrcMessage {
    /// The IRCv3 `@tags` block, empty when the message carried none.
    pub tags: Tags,
    /// The optional `:prefix` part (server name or `nick!user@host`).
    pub prefix: Option<String>,
    /// The command: either a name like `NICK` or a 3-digit numeric like `001`.
    pub command: String,
    /// The parameter list. The trailing `:...` parameter, if present, is the
    /// last element and may contain spaces.
    pub params: Vec<String>,
}

impl IrcMessage {
    /// Parse a single IRC message line (with or without a trailing CRLF).
    pub fn parse(line: &str) -> Option<IrcMessage> {
        let line = line.trim_end_matches(['\r', '\n']);
        let mut rest = line;

        // optional "@tags "
        let mut tags = Tags::default();
        if let Some(stripped) = rest.strip_prefix('@') {
            let idx = stripped.find(' ')?; // no message after tags: malformed
            tags = Tags::parse(&stripped[..idx]);
            rest = stripped[idx + 1..].trim_start_matches(' ');
        }

        // optional ":prefix "
        let mut prefix = None;
        if let Some(stripped) = rest.strip_prefix(':') {
            match stripped.find(' ') {
                Some(idx) => {
                    prefix = Some(stripped[..idx].to_string());
                    rest = stripped[idx + 1..].trim_start_matches(' ');
                }
                // prefix with no command
                None => {
                    return None;
                }
            }
        }

        let (command, param_rest) = match rest.find(' ') {
            Some(idx) => (&rest[..idx], &rest[idx + 1..]),
            None => (rest, ""),
        };
        if command.is_empty() {
            return None;
        }

        let mut params = Vec::new();
        let mut cur = param_rest;
        loop {
            // RFC 2812 separates parameters by one space, but a doubled
            // space must not produce an empty middle parameter: a kick
            // written with two spaces before the nick would kick ""
            cur = cur.trim_start_matches(' ');
            if cur.is_empty() {
                break;
            }
            if let Some(trailing) = cur.strip_prefix(':') {
                params.push(trailing.to_string());
                break;
            }
            match cur.find(' ') {
                Some(idx) => {
                    params.push(cur[..idx].to_string());
                    cur = &cur[idx + 1..];
                }
                None => {
                    params.push(cur.to_string());
                    break;
                }
            }
        }

        Some(IrcMessage {
            tags,
            prefix,
            command: command.to_string(),
            params,
        })
    }

    /// Serialize back to a wire-valid line (with trailing CRLF). Test-only:
    /// outbound lines are built directly as raw strings in production.
    #[cfg(test)]
    pub fn to_raw(&self) -> String {
        let mut s = String::new();
        if !self.tags.is_empty() {
            s.push('@');
            s.push_str(&self.tags.to_wire());
            s.push(' ');
        }
        if let Some(p) = &self.prefix {
            s.push(':');
            s.push_str(p);
            s.push(' ');
        }
        s.push_str(&self.command);
        let last = self.params.len().saturating_sub(1);
        for (i, p) in self.params.iter().enumerate() {
            if i == last && (p.contains(' ') || p.is_empty() || p.starts_with(':')) {
                s.push_str(" :");
                s.push_str(p);
            } else {
                s.push(' ');
                s.push_str(p);
            }
        }
        s.push_str("\r\n");
        s
    }

    /// The nickname from the prefix (`nick!user@host` → `nick`), if any.
    pub fn prefix_nick(&self) -> Option<&str> {
        let p = self.prefix.as_deref()?;
        let nick = p.split(['!', '@']).next().unwrap_or(p);
        if nick.is_empty() {
            None
        } else {
            Some(nick)
        }
    }

    /// The `server-time` tag parsed to unix seconds, if present and valid;
    /// `None` means the caller falls back to arrival time.
    pub fn server_time(&self) -> Option<i64> {
        parse_server_time(self.tags.get("time")?)
    }
}

/// Parse an IRCv3 `server-time` value (`2026-08-30T12:34:56.789Z`, fraction
/// ignored) into unix seconds.
pub fn parse_server_time(v: &str) -> Option<i64> {
    // "YYYY-MM-DDThh:mm:ss" — 19 chars before the optional fraction
    let b = v.as_bytes();
    if b.len() < 19
        || b[4] != b'-'
        || b[7] != b'-'
        || b[10] != b'T'
        || b[13] != b':'
        || b[16] != b':'
    {
        return None;
    }
    let num = |r: std::ops::Range<usize>| -> Option<i64> { v.get(r)?.parse().ok() };
    let (y, mo, d) = (num(0..4)?, num(5..7)?, num(8..10)?);
    let (h, mi, s) = (num(11..13)?, num(14..16)?, num(17..19)?);
    if !(1..=12).contains(&mo) || !(1..=31).contains(&d) || h > 23 || mi > 59 || s > 60 {
        return None;
    }
    Some(days_from_civil(y, mo as u32, d as u32) * 86_400 + h * 3600 + mi * 60 + s)
}

/// Days since 1970-01-01 for a civil date (Howard Hinnant's
/// `days_from_civil`, public domain); inverse of [`crate::numerics::civil_from_days`].
fn days_from_civil(y: i64, m: u32, d: u32) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = (y - era * 400) as u64; // [0, 399]
    let mp = if m > 2 { m - 3 } else { m + 9 } as u64; // [0, 11]
    let doy = (153 * mp + 2) / 5 + d as u64 - 1; // [0, 365]
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy; // [0, 146096]
    era * 146_097 + doe as i64 - 719_468
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn repeated_spaces_make_no_empty_parameters() {
        let m = IrcMessage::parse(":op!o@h KICK #c  bob :bye\r\n").unwrap();
        assert_eq!(m.params, vec!["#c", "bob", "bye"]);
        let m = IrcMessage::parse("PRIVMSG  #c   :two  spaces kept\r\n").unwrap();
        assert_eq!(m.params, vec!["#c", "two  spaces kept"]);
        let m = IrcMessage::parse("PING x \r\n").unwrap();
        assert_eq!(m.params, vec!["x"]);
    }

    #[test]
    fn an_empty_trailing_parameter_is_kept() {
        let m = IrcMessage::parse("TOPIC #c :\r\n").unwrap();
        assert_eq!(m.params, vec!["#c", ""]);
    }

    #[test]
    fn parses_plain_command() {
        let m = IrcMessage::parse("NICK Wiz\r\n").unwrap();
        assert_eq!(m.command, "NICK");
        assert_eq!(m.params, vec!["Wiz"]);
        assert!(m.prefix.is_none());
        assert!(m.tags.is_empty());
    }

    #[test]
    fn parses_prefix_and_trailing() {
        let m = IrcMessage::parse(":WiZ!jto@tolsun.oulu.fi PRIVMSG #chan :Hello, world!").unwrap();
        assert_eq!(m.prefix.as_deref(), Some("WiZ!jto@tolsun.oulu.fi"));
        assert_eq!(m.prefix_nick(), Some("WiZ"));
        assert_eq!(m.command, "PRIVMSG");
        assert_eq!(m.params, vec!["#chan", "Hello, world!"]);
    }

    #[test]
    fn parses_numeric_reply() {
        let m = IrcMessage::parse(":server 001 nick :Welcome to the server").unwrap();
        assert_eq!(m.command, "001");
        assert_eq!(m.params, vec!["nick", "Welcome to the server"]);
    }

    #[test]
    fn parses_command_without_params() {
        let m = IrcMessage::parse("PING").unwrap();
        assert_eq!(m.command, "PING");
        assert!(m.params.is_empty());
        assert!(m.prefix.is_none());
    }

    #[test]
    fn parses_empty_trailing_and_middle_params() {
        let m = IrcMessage::parse(":srv 375 nick :-").unwrap();
        assert_eq!(m.params, vec!["nick", "-"]);
        let m = IrcMessage::parse(":a!b@c CMD x :").unwrap();
        assert_eq!(m.params, vec!["x", ""]);
    }

    #[test]
    fn malformed_or_empty_lines_return_none() {
        assert!(IrcMessage::parse("").is_none());
        assert!(IrcMessage::parse(":prefix-only").is_none());
        assert!(IrcMessage::parse("   ").is_none());
        assert!(IrcMessage::parse("@only=tags").is_none());
    }

    #[test]
    fn roundtrips_to_raw() {
        let m = IrcMessage {
            prefix: Some("a!b@c".into()),
            command: "PRIVMSG".into(),
            params: vec!["#chan".into(), "hi there".into()],
            ..Default::default()
        };
        assert_eq!(m.to_raw(), ":a!b@c PRIVMSG #chan :hi there\r\n");
    }

    #[test]
    fn to_raw_round_trips_edge_trailing_params() {
        let m = IrcMessage {
            command: "PRIVMSG".into(),
            params: vec!["#chan".into(), "".into()],
            ..Default::default()
        };
        assert_eq!(m.to_raw(), "PRIVMSG #chan :\r\n");
        let m = IrcMessage {
            prefix: Some("a!b@c".into()),
            command: "PRIVMSG".into(),
            params: vec!["#chan".into(), ":weird".into()],
            ..Default::default()
        };
        assert_eq!(m.to_raw(), ":a!b@c PRIVMSG #chan ::weird\r\n");
    }

    #[test]
    fn a_tagged_message_parses_its_prefix_and_command_not_the_tag_blob() {
        let m =
            IrcMessage::parse("@time=2026-08-30T12:34:56.789Z;msgid=x :nick!u@h PRIVMSG #chan :hi")
                .unwrap();
        assert_eq!(m.command, "PRIVMSG");
        assert_eq!(m.prefix_nick(), Some("nick"));
        assert_eq!(m.params, vec!["#chan", "hi"]);
        assert_eq!(m.tags.get("msgid"), Some("x"));
    }

    #[test]
    fn tags_without_a_prefix_are_fine() {
        let m = IrcMessage::parse("@aaa=bbb PING :token").unwrap();
        assert!(m.prefix.is_none());
        assert_eq!(m.command, "PING");
        assert_eq!(m.params, vec!["token"]);
        assert_eq!(m.tags.get("aaa"), Some("bbb"));
    }

    #[test]
    fn extra_spaces_after_the_tag_block_are_tolerated() {
        let m = IrcMessage::parse("@a=1   :nick PRIVMSG #c :x").unwrap();
        assert_eq!(m.command, "PRIVMSG");
        assert_eq!(m.prefix.as_deref(), Some("nick"));
    }

    #[test]
    fn to_raw_re_emits_the_tag_block() {
        let line = "@a=1;b=two PRIVMSG #chan :hi there\r\n";
        let m = IrcMessage::parse(line).unwrap();
        assert_eq!(m.to_raw(), line);
    }

    #[test]
    fn server_time_parses_the_ircv3_timestamp() {
        let m = IrcMessage::parse("@time=2026-08-30T12:34:56.789Z PING :x").unwrap();
        assert_eq!(m.server_time(), Some(1_788_093_296));
    }

    #[test]
    fn server_time_is_none_without_the_tag_or_on_garbage() {
        assert!(IrcMessage::parse("PING :x")
            .unwrap()
            .server_time()
            .is_none());
        assert!(parse_server_time("not-a-time").is_none());
        assert!(parse_server_time("2026-13-30T12:34:56Z").is_none());
        assert!(parse_server_time("2026-08-30 12:34:56").is_none());
    }

    #[test]
    fn server_time_accepts_a_timestamp_without_a_fraction() {
        assert_eq!(parse_server_time("1970-01-01T00:00:00Z"), Some(0));
        assert_eq!(parse_server_time("2000-03-01T00:00:00Z"), Some(951_868_800));
    }

    #[test]
    fn days_from_civil_inverts_civil_from_days() {
        for ts in [0i64, 951_868_800, 1_788_093_296, -86_400] {
            let days = ts.div_euclid(86_400);
            let (y, m, d) = crate::numerics::civil_from_days(days);
            assert_eq!(days_from_civil(y, m, d), days, "round-trip for {ts}");
        }
    }
}
