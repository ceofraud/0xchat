//! Numeric replies (RFC 2812 §5) rendered as readable lines, plus the small
//! calendar/timestamp helpers they need. `None` means no mapping; caller
//! falls back to the raw line.

/// Days since 1970-01-01 to `(year, month, day)` (Howard Hinnant's
/// civil-from-days, public domain) — UTC date without a chrono dependency.
pub fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64; // [0, 146096]
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365; // [0, 399]
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100); // [0, 365]
    let mp = (5 * doy + 2) / 153; // [0, 11]
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32; // [1, 31]
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32; // [1, 12]
    (if m <= 2 { y + 1 } else { y }, m, d)
}

/// Format a unix timestamp as `YYYY-MM-DD HH:MM:SS UTC`.
pub fn unix_ts_string(ts: i64) -> String {
    let days = ts.div_euclid(86400);
    let tod = ts.rem_euclid(86400);
    let (y, mo, d) = civil_from_days(days);
    format!(
        "{y:04}-{mo:02}-{d:02} {:02}:{:02}:{:02} UTC",
        tod / 3600,
        (tod % 3600) / 60,
        tod % 60
    )
}

/// Map the common error/status numerics (RFC 2812 §5.1/§5.2) to
/// mIRC-style readable lines.
pub fn humanize_numeric(cmd: &str, params: &[String]) -> Option<String> {
    // params[0] is our nick
    let target = params.get(1).map_or("", String::as_str);
    numeric_common_reply(cmd, target, params)
        .or_else(|| numeric_banner(cmd, target, params))
        .or_else(|| numeric_sasl(cmd, params))
        .or_else(|| numeric_error_or_query(cmd, target, params))
}

/// UnrealIRCd's connect-delay explanation in a `421`'s trailing param:
/// `"You must be connected for at least <N> seconds before you can use this
/// command"` (its `restrict-commands` module reuses 421 for this rather than
/// a dedicated numeric). Returns the wait in seconds, or `None`.
pub fn parse_connect_delay_reason(text: &str) -> Option<u64> {
    const NEEDLE: &str = "must be connected for at least";
    let lower = text.to_ascii_lowercase();
    let after = &text[lower.find(NEEDLE)? + NEEDLE.len()..];
    let rest = after.trim_start();
    let digits_end = rest.find(|c: char| !c.is_ascii_digit())?;
    if digits_end == 0 {
        return None;
    }
    let secs: u64 = rest[..digits_end].parse().ok()?;
    // reject "...at least 3 of the checks" (phrase + unrelated number)
    if !rest[digits_end..]
        .trim_start()
        .to_ascii_lowercase()
        .starts_with("second")
    {
        return None;
    }
    Some(secs)
}

/// Common numeric replies: join/nick/permission errors and the
/// away/oper/rehash/time/userhost/invite/version confirmations.
fn numeric_common_reply(cmd: &str, target: &str, params: &[String]) -> Option<String> {
    Some(match cmd {
        "401" => format!("*** No such nick/channel: {target}"),
        "403" => format!("*** No such channel: {target}"),
        // ERR_UNKNOWNCOMMAND — keep UnrealIRCd's real reason if the server sent one
        "421" => {
            let reason = params.get(2).map_or("", String::as_str).trim();
            if reason.is_empty() || reason.eq_ignore_ascii_case("unknown command") {
                format!("*** Unknown command: {target}")
            } else {
                format!("*** {target}: {reason}")
            }
        }
        "432" => format!("*** Erroneous nickname: {target}"),
        "436" => format!("*** Nick collision: {target} (nickname already in use elsewhere)"),
        "437" => format!("*** {target} is temporarily unavailable"),
        "442" => format!("*** You are not on {target}"),
        "461" => format!("*** Not enough parameters for {target}"),
        "471" => format!("*** Cannot join {target} (channel is full)"),
        "472" => format!("*** Unknown mode flag {target}"),
        "473" => format!("*** Cannot join {target} (channel is invite-only)"),
        "474" => format!("*** Cannot join {target} (you are banned)"),
        "475" => format!("*** Cannot join {target} (wrong channel key)"),
        "477" => format!("*** Cannot join {target} (you need a registered nick)"),
        "482" => format!("*** You need channel operator privileges for {target}"),
        "381" => "*** You are now an IRC operator".to_string(),
        "382" => "*** Rehashing server configuration".to_string(),
        "391" => format!(
            "*** Time on {target}: {}",
            params.get(2).map_or("", String::as_str)
        ),
        "302" => format!("*** Userhost: {target}"),
        "303" => format!("*** Online: {target}"),
        "341" => format!(
            "*** {} invited to {}",
            target,
            params.get(2).map_or("", String::as_str)
        ),
        "351" => format!(
            "*** Server version: {} ({})",
            target,
            params.get(2).map_or("", String::as_str)
        ),
        _ => return None,
    })
}

/// Connect banner: 002/003/251/255 carry the whole message as the trailing
/// param; 004 is middle params.
fn numeric_banner(cmd: &str, target: &str, params: &[String]) -> Option<String> {
    Some(match cmd {
        "002" | "003" | "251" | "255" => format!("*** {target}"),
        "004" => format!(
            "*** Server info: {}",
            params.get(1..).unwrap_or(&[]).join(" ")
        ),
        "252" | "253" | "254" => format!(
            "*** {} {}",
            params.get(1).map_or("", String::as_str),
            params.get(2).map_or("", String::as_str)
        ),
        _ => return None,
    })
}

/// SASL result numerics (IRCv3).
fn numeric_sasl(cmd: &str, params: &[String]) -> Option<String> {
    Some(match cmd {
        // RPL_LOGGEDIN: <me> <nick!user@host> <account> :<text>
        "900" => format!(
            "*** SASL: logged in as {}",
            params.get(2).map_or("", String::as_str)
        ),
        "903" => "*** SASL authentication successful".to_string(),
        "902" => "*** SASL: nickname is locked".to_string(),
        "904" => "*** SASL authentication failed".to_string(),
        "905" => "*** SASL: too many logins".to_string(),
        "906" => "*** SASL: authentication aborted".to_string(),
        "907" => "*** SASL: already authenticated".to_string(),
        // RPL_SASLMECHS: <me> <mechanisms> :are available SASL mechanisms
        "908" => format!(
            "*** SASL: the server offers {}",
            params.get(1).map_or("", String::as_str)
        ),
        _ => return None,
    })
}

/// An IRCv3 standard reply — `FAIL`, `WARN` or `NOTE` — as a readable
/// line: `<command> <code> [<context>…] :<description>`, where a command
/// of `*` means the reply isn't about any one command. `None` for any
/// other command, or one too short to be a standard reply.
pub fn standard_reply(cmd: &str, params: &[String]) -> Option<String> {
    let tag = match cmd {
        "FAIL" => "fail",
        "WARN" => "warn",
        "NOTE" => "note",
        _ => return None,
    };
    let [command, code, context @ .., description] = params else {
        return None;
    };
    let mut about = String::new();
    if command != "*" {
        about.push_str(command);
        about.push(' ');
    }
    about.push_str(code);
    if !context.is_empty() {
        about.push_str(&format!(" ({})", context.join(" ")));
    }
    Some(format!("[{tag}] {about}: {description}"))
}

/// More error numerics, plus STATS/LINKS/TRACE/ADMIN/INFO server-query replies.
fn numeric_error_or_query(cmd: &str, target: &str, params: &[String]) -> Option<String> {
    Some(match cmd {
        "404" => format!("*** Cannot send to {target} (channel is moderated)"),
        "405" => format!("*** Cannot join {target} (too many channels)"),
        "406" => format!("*** There was no such nick: {target}"),
        "407" => format!("*** Too many targets: {target}"),
        "411" => format!("*** No recipient given ({target})"),
        "412" => "*** No text to send".to_string(),
        "431" => "*** No nickname given".to_string(),
        // 441/443 carry <nick> <channel> after our own nick.
        "441" => format!(
            "*** {} is not on {}",
            target,
            params.get(2).map_or("", String::as_str)
        ),
        "443" => format!(
            "*** {} is already on {}",
            target,
            params.get(2).map_or("", String::as_str)
        ),
        "451" => "*** You have not registered".to_string(),
        "462" => "*** You may not reregister".to_string(),
        "465" => "*** You are banned from this server".to_string(),
        "467" => format!("*** Channel key already set: {target}"),
        "476" => format!("*** Invalid channel mask: {target}"),
        // ERR_SECUREONLYCHAN, and UnrealIRCd's ERR_OPERONLY
        "489" => format!("*** Cannot join {target} (channel needs a TLS connection)"),
        "520" => format!("*** Cannot join {target} (channel is for IRC operators only)"),
        "481" => "*** Permission denied — you are not an IRC operator".to_string(),
        "483" => "*** You cannot kill a server".to_string(),
        "491" => "*** No O-lines for your host".to_string(),
        "501" => "*** Unknown MODE flag".to_string(),
        "502" => "*** Cannot change mode for other users".to_string(),
        "263" => format!("*** {target}: please wait a while and try again"), // ERR_TRYAGAIN
        // STATS §3.4.4
        "211" | "212" | "213" | "214" | "215" | "216" | "241" | "243" | "244" | "249" => {
            format!(
                "*** Stats {}: {}",
                target,
                params.get(2..).unwrap_or(&[]).join(" ")
            )
        }
        "219" => format!("*** End of STATS ({target})"),
        "242" => format!("*** Server uptime: {target}"),
        // LINKS §3.4.5
        "364" => format!(
            "*** Link {target}: {}",
            params.get(2..).unwrap_or(&[]).join(" ")
        ),
        "365" => format!("*** End of LINKS ({target})"),
        // TRACE §3.4.8
        "200" | "201" | "202" | "203" | "204" | "205" | "206" => {
            format!("*** Trace: {}", params.get(1..).unwrap_or(&[]).join(" "))
        }
        "262" => "*** End of TRACE".to_string(),
        // ADMIN §3.4.9
        "256" => format!(
            "*** Admin info for {}",
            params.get(1..).unwrap_or(&[]).join(" ")
        ),
        "257" | "258" => format!("*** Admin location: {target}"),
        "259" => format!("*** Admin email: {target}"),
        // INFO §3.4.10
        "371" => format!("*** Info: {target}"),
        "374" => "*** End of INFO".to_string(),
        _ => return None,
    })
}

/// Split a bracketed channel-mode prefix off a `LIST` (322) topic: some
/// ircds send `[+nt] topic text` (bahamut adds a timestamp: `[+nt 123]`).
/// `(None, topic)` if it doesn't look like a mode block (e.g. `[OT] discussion`).
pub fn split_list_topic(topic: &str) -> (Option<String>, String) {
    let t = topic.trim_start();
    // strip_prefix guards the byte slicing below: a multi-byte first char
    // (e.g. "增字] …") can never reach the `rest[..end]` slice below.
    if let Some(rest) = t.strip_prefix('[') {
        if let Some(end) = rest.find(']') {
            let inner = &rest[..end];
            let looks_like_modes = (inner.starts_with('+') || inner.starts_with('-'))
                && inner
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == ' ' || c == '+' || c == '-');
            if looks_like_modes {
                return (
                    Some(inner.to_string()),
                    rest[end + 1..].trim_start().to_string(),
                );
            }
        }
    }
    (None, topic.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn civil_from_days_known_dates() {
        assert_eq!(civil_from_days(0), (1970, 1, 1));
        assert_eq!(civil_from_days(10_957), (2000, 1, 1));
        assert_eq!(civil_from_days(19_782), (2024, 2, 29)); // leap day
        assert_eq!(civil_from_days(-1), (1969, 12, 31)); // before epoch
    }

    #[test]
    fn unix_ts_string_formats_utc() {
        assert_eq!(unix_ts_string(0), "1970-01-01 00:00:00 UTC");
        assert_eq!(unix_ts_string(1_788_093_296), "2026-08-30 12:34:56 UTC");
    }

    #[test]
    fn unmapped_numerics_fall_through_to_none() {
        assert!(humanize_numeric("999", &["me".into()]).is_none());
        assert!(humanize_numeric("PRIVMSG", &["#chan".into()]).is_none());
    }

    #[test]
    fn error_numerics_name_their_target() {
        assert_eq!(
            humanize_numeric("403", &["me".into(), "#nope".into()]).as_deref(),
            Some("*** No such channel: #nope")
        );
        assert_eq!(
            humanize_numeric("474", &["me".into(), "#banned".into()]).as_deref(),
            Some("*** Cannot join #banned (you are banned)")
        );
    }

    #[test]
    fn unknown_command_421_keeps_a_server_supplied_reason() {
        let params = vec![
            "me".into(),
            "LIST".into(),
            "You must be connected for at least 60 seconds before you can use this command".into(),
        ];
        let out = humanize_numeric("421", &params).unwrap();
        assert!(out.contains("60 seconds"), "{out}");
        let params = vec!["me".into(), "FLOOP".into(), "Unknown command".into()];
        assert_eq!(
            humanize_numeric("421", &params).as_deref(),
            Some("*** Unknown command: FLOOP")
        );
    }

    #[test]
    fn parse_connect_delay_reason_reads_the_wait() {
        assert_eq!(
            parse_connect_delay_reason(
                "You must be connected for at least 60 seconds before you can use this command"
            ),
            Some(60)
        );
        assert_eq!(
            parse_connect_delay_reason("must be connected for at least 3 of the checks"),
            None
        );
        assert_eq!(parse_connect_delay_reason("Unknown command"), None);
    }

    #[test]
    fn split_list_topic_separates_a_real_mode_block() {
        assert_eq!(
            split_list_topic("[+nt] hello there"),
            (Some("+nt".to_string()), "hello there".to_string())
        );
        assert_eq!(
            split_list_topic("[+nt 1234567890] topic"),
            (Some("+nt 1234567890".to_string()), "topic".to_string())
        );
    }

    #[test]
    fn split_list_topic_leaves_a_bracketed_topic_alone() {
        assert_eq!(
            split_list_topic("[OT] discussion"),
            (None, "[OT] discussion".to_string())
        );
    }

    #[test]
    fn standard_replies_name_the_command_code_and_context() {
        let p = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(
            standard_reply(
                "FAIL",
                &p(&["JOIN", "CHANNEL_RENAMED", "#old", "#new", "Renamed"])
            )
            .as_deref(),
            Some("[fail] JOIN CHANNEL_RENAMED (#old #new): Renamed")
        );
        assert_eq!(
            standard_reply("WARN", &p(&["*", "ACCOUNT_REQUIRED", "Log in"])).as_deref(),
            Some("[warn] ACCOUNT_REQUIRED: Log in")
        );
        assert_eq!(
            standard_reply("NOTE", &p(&["CHATHISTORY", "SLOW", "Busy"])).as_deref(),
            Some("[note] CHATHISTORY SLOW: Busy")
        );
        assert_eq!(standard_reply("FAIL", &p(&["JOIN", "x"])), None);
        assert_eq!(standard_reply("PRIVMSG", &p(&["a", "b", "c"])), None);
    }

    #[test]
    fn sasl_login_names_the_account_not_the_mask() {
        let p = vec![
            "me".to_string(),
            "me!u@h".into(),
            "acct".into(),
            "You are now logged in as acct".into(),
        ];
        assert_eq!(
            humanize_numeric("900", &p).as_deref(),
            Some("*** SASL: logged in as acct")
        );
    }

    #[test]
    fn sasl_mechanism_list_is_readable() {
        let p = vec![
            "me".to_string(),
            "PLAIN,EXTERNAL".into(),
            "are available".into(),
        ];
        assert_eq!(
            humanize_numeric("908", &p).as_deref(),
            Some("*** SASL: the server offers PLAIN,EXTERNAL")
        );
    }

    #[test]
    fn split_list_topic_is_char_boundary_safe() {
        let topic = "增字] something";
        assert_eq!(split_list_topic(topic), (None, topic.to_string()));
    }
}
