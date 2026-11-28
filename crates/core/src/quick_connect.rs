//! Parsing for the Networks dialog's Quick Connect panel: turn whatever a
//! user pastes (`ircs://irc.libera.chat:6697`, `irc.libera.chat`,
//! `libera.chat:6697/`, …) into a concrete host/port/TLS triple.
//!
//! Framework-agnostic so the egui frontend's live badge and Connect
//! button both read off the same parse pinned by the tests here.

/// A parsed Quick Connect address, ready to hand to
/// [`crate::app::IrcApp::quick_connect`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct QuickAddress {
    pub host: String,
    pub port: u16,
    pub tls: bool,
}

/// The default port for a TLS connection when none is given.
pub const DEFAULT_TLS_PORT: u16 = 6697;
/// The default port for a plaintext connection when none is given.
pub const DEFAULT_PLAIN_PORT: u16 = 6667;

/// Ports conventionally used for TLS IRC, consulted only when the input
/// gives a port but no `ircs://`/`irc://` scheme to settle it outright.
const COMMON_TLS_PORTS: [u16; 6] = [6697, 6698, 6699, 7000, 7070, 9999];

/// Parse a Quick Connect address typed by the user.
///
/// - An optional `ircs://` (TLS) or `irc://` (plaintext) scheme settles TLS
///   outright; without one, TLS is inferred from the port (a
///   [`COMMON_TLS_PORTS`] entry means TLS), and defaults to TLS when there's
///   no port either — the secure default.
/// - Anything from the first `/`, `?` or `#` onward is a trailing path and
///   is ignored.
/// - A missing port defaults to [`DEFAULT_TLS_PORT`] or
///   [`DEFAULT_PLAIN_PORT`] once TLS is settled.
///
/// Returns `None` for empty input or input with no host (`ircs://`, a bare
/// `:6697`, …) — the caller treats both the same way, a neutral "nothing
/// entered yet" rather than a distinct error state.
pub fn parse_address(input: &str) -> Option<QuickAddress> {
    let input = input.trim();
    if input.is_empty() {
        return None;
    }
    let (scheme_tls, rest) = if let Some(r) = input.strip_prefix("ircs://") {
        (Some(true), r)
    } else if let Some(r) = input.strip_prefix("irc://") {
        (Some(false), r)
    } else {
        (None, input)
    };
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("").trim();
    if authority.is_empty() {
        return None;
    }
    // a bare IPv6 literal is all colons and can't carry a port; one with a
    // port is written `[2001:db8::1]:6697`
    let bare_ipv6 = authority.matches(':').count() > 1 && !authority.starts_with('[');
    let port_split = if bare_ipv6 {
        None
    } else {
        authority.rsplit_once(':')
    };
    let (host, port_given) = match port_split {
        // A colon with nothing before it (":6697") has no host at all —
        // unlike a non-numeric suffix, there's no reasonable "whole string
        // as the host" fallback for that, so this rejects outright.
        Some(("", _)) => return None,
        Some((h, p)) if !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()) => {
            match p.parse::<u16>() {
                Ok(port) => (h.to_string(), Some(port)),
                // A colon-suffixed "port" too big for u16 isn't a port at
                // all — fall back to treating the whole thing as the host,
                // same as any other non-numeric suffix.
                Err(_) => (authority.to_string(), None),
            }
        }
        _ => (authority.to_string(), None),
    };
    if host.is_empty() {
        return None;
    }
    let tls = match (scheme_tls, port_given) {
        (Some(t), _) => t,
        (None, Some(p)) => COMMON_TLS_PORTS.contains(&p),
        (None, None) => true,
    };
    let port = port_given.unwrap_or(if tls {
        DEFAULT_TLS_PORT
    } else {
        DEFAULT_PLAIN_PORT
    });
    Some(QuickAddress { host, port, tls })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ipv6_literals_keep_their_colons() {
        let bare = parse_address("2001:db8::1").unwrap();
        assert_eq!(bare.host, "2001:db8::1");
        assert_eq!(bare.port, DEFAULT_TLS_PORT);
        let bracketed = parse_address("[2001:db8::1]:6667").unwrap();
        assert_eq!(bracketed.host, "[2001:db8::1]");
        assert_eq!(bracketed.port, 6667);
        assert!(!bracketed.tls);
    }

    #[test]
    fn empty_input_is_none() {
        assert_eq!(parse_address(""), None);
        assert_eq!(parse_address("   "), None);
    }

    #[test]
    fn bare_host_defaults_to_tls_6697() {
        assert_eq!(
            parse_address("irc.libera.chat"),
            Some(QuickAddress {
                host: "irc.libera.chat".into(),
                port: 6697,
                tls: true,
            })
        );
    }

    #[test]
    fn host_with_a_non_tls_port_infers_plaintext() {
        assert_eq!(
            parse_address("irc.libera.chat:6667"),
            Some(QuickAddress {
                host: "irc.libera.chat".into(),
                port: 6667,
                tls: false,
            })
        );
    }

    #[test]
    fn host_with_a_known_tls_port_infers_tls() {
        for port in [6697u16, 6698, 6699, 7000, 7070, 9999] {
            assert_eq!(
                parse_address(&format!("chat.example.org:{port}")),
                Some(QuickAddress {
                    host: "chat.example.org".into(),
                    port,
                    tls: true,
                })
            );
        }
    }

    #[test]
    fn ircs_scheme_forces_tls_regardless_of_port() {
        assert_eq!(
            parse_address("ircs://chat.example.org:6667"),
            Some(QuickAddress {
                host: "chat.example.org".into(),
                port: 6667,
                tls: true,
            })
        );
    }

    #[test]
    fn irc_scheme_forces_plaintext_regardless_of_port() {
        assert_eq!(
            parse_address("irc://chat.example.org:6697"),
            Some(QuickAddress {
                host: "chat.example.org".into(),
                port: 6697,
                tls: false,
            })
        );
    }

    #[test]
    fn irc_scheme_with_no_port_defaults_to_6667() {
        assert_eq!(
            parse_address("irc://chat.example.org"),
            Some(QuickAddress {
                host: "chat.example.org".into(),
                port: 6667,
                tls: false,
            })
        );
    }

    #[test]
    fn trailing_path_is_ignored() {
        assert_eq!(
            parse_address("ircs://chat.example.org:6697/some/path?x=1#frag"),
            Some(QuickAddress {
                host: "chat.example.org".into(),
                port: 6697,
                tls: true,
            })
        );
        assert_eq!(
            parse_address("chat.example.org/path"),
            Some(QuickAddress {
                host: "chat.example.org".into(),
                port: 6697,
                tls: true,
            })
        );
    }

    #[test]
    fn scheme_with_no_host_is_none() {
        assert_eq!(parse_address("ircs://"), None);
        assert_eq!(parse_address("irc://"), None);
        assert_eq!(parse_address(":6697"), None);
    }

    #[test]
    fn surrounding_whitespace_is_trimmed() {
        assert_eq!(
            parse_address("  ircs://chat.example.org:6697  "),
            Some(QuickAddress {
                host: "chat.example.org".into(),
                port: 6697,
                tls: true,
            })
        );
    }
}
