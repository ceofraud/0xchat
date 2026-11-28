//! Parsing a `DCC` CTCP payload and the two IP encodings in the wild. No
//! sockets, no state, no threads.

use std::net::{Ipv4Addr, UdpSocket};
use std::ops::RangeInclusive;
use std::path::{Path, PathBuf};

use super::{DccOfferKind, ParsedDcc};

// filename/size/rate/ETA helpers live in `super::pure` so the
// --no-default-features stub shares the exact code instead of a drifting
// copy. Re-exported so every caller still reaches them at crate::dcc::…
pub use super::pure::{format_eta, format_rate, format_size, sanitize_filename};

/// Parse the argument string of a `DCC` CTCP (everything after the `DCC`).
/// Accepts both IP forms in use: the modern dotted quad and the legacy
/// 32-bit integer (big-endian octets). `DCC RESUME`/`DCC ACCEPT` are no
/// offers and parse to `None` here — see [`parse_dcc_resume`].
pub fn parse_dcc_args(args: &str) -> Option<ParsedDcc> {
    let toks: Vec<&str> = args.split_whitespace().collect();
    if toks.is_empty() {
        return None;
    }
    let parse_addr = |ip: &str, port: &str| -> Option<(Ipv4Addr, u16)> {
        let ip = parse_ip_token(ip)?;
        if ip.is_unspecified() {
            return None;
        }
        let port: u16 = port.parse().ok()?;
        if port == 0 {
            return None;
        }
        Some((ip, port))
    };
    match toks[0].to_uppercase().as_str() {
        // `DCC CHAT <token> <ip> <port>` — the token is usually "chat" but
        // some clients send arbitrary text; it carries no meaning here.
        "CHAT" if toks.len() >= 4 => {
            let (ip, port) = parse_addr(toks[2], toks[3])?;
            Some(ParsedDcc {
                kind: DccOfferKind::Chat,
                ip,
                port,
                token: None,
            })
        }
        // `DCC SEND <file…> <ip> <port> <size>` — the filename may contain
        // spaces, so the IP/port/size are the last three tokens.
        "SEND" if toks.len() >= 4 => {
            let n = toks.len();
            // the passive (reverse) form, `DCC SEND <file…> <ip> 0 <size>
            // <token>`, from a sender that can't take connections: the
            // receiver listens instead. An active offer never has "0"
            // where the passive port sits — that is its IP, and 0.0.0.0
            // is refused below anyway.
            if n >= 6 && toks[n - 3] == "0" {
                let ip = parse_ip_token(toks[n - 4]);
                let size = toks[n - 2].parse().ok();
                let token = toks[n - 1];
                if let (Some(ip), Some(size), true) = (ip, size, valid_token(token)) {
                    let filename = unquote(&toks[1..n - 4].join(" "));
                    if filename.is_empty() {
                        return None;
                    }
                    return Some(ParsedDcc {
                        kind: DccOfferKind::Send { filename, size },
                        ip,
                        port: 0,
                        token: Some(token.to_string()),
                    });
                }
            }
            let (ip, port) = parse_addr(toks[n - 3], toks[n - 2])?;
            let size = toks[n - 1].parse().ok()?;
            let filename = unquote(&toks[1..n - 3].join(" "));
            if filename.is_empty() {
                return None;
            }
            Some(ParsedDcc {
                kind: DccOfferKind::Send { filename, size },
                ip,
                port,
                token: None,
            })
        }
        _ => None,
    }
}

/// A filename without the double quotes some clients (HexChat, mIRC) put
/// around one with spaces.
fn unquote(name: &str) -> String {
    match name.strip_prefix('"').and_then(|n| n.strip_suffix('"')) {
        Some(inner) => inner.to_string(),
        None => name.to_string(),
    }
}

/// Whether `token` can name a passive offer: it is echoed back to the
/// sender in our answer, so only short, plain tokens are taken (clients
/// use small numbers).
fn valid_token(token: &str) -> bool {
    !token.is_empty()
        && token.len() <= 32
        && token
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

/// Which half of the resume handshake a [`DccResume`] is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ResumeVerb {
    /// `DCC RESUME`: the receiver asks to continue an offer from `position`.
    Resume,
    /// `DCC ACCEPT`: the sender agrees and will send from `position`.
    Accept,
}

/// A parsed `DCC RESUME <file> <port> <position>` or `DCC ACCEPT …`, or
/// their passive form `DCC RESUME <file> 0 <position> <token>`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DccResume {
    pub verb: ResumeVerb,
    /// As the peer wrote it. Clients send a placeholder (`file.ext`) for
    /// names with spaces, so the port, not this, names the offer.
    pub filename: String,
    /// 0 in the passive form, where `token` names the offer instead.
    pub port: u16,
    pub position: u64,
    /// The passive offer's token, or `None` for an active offer.
    pub token: Option<String>,
}

/// Parse the argument string of a `DCC RESUME`/`DCC ACCEPT` (everything
/// after the `DCC`). The port and position are the last two tokens, or,
/// in the passive form, port `0`, the position and the offer's token.
pub fn parse_dcc_resume(args: &str) -> Option<DccResume> {
    let toks: Vec<&str> = args.split_whitespace().collect();
    if toks.len() < 4 {
        return None;
    }
    let verb = match toks[0].to_uppercase().as_str() {
        "RESUME" => ResumeVerb::Resume,
        "ACCEPT" => ResumeVerb::Accept,
        _ => return None,
    };
    let n = toks.len();
    if n >= 5 && toks[n - 3] == "0" && valid_token(toks[n - 1]) {
        if let Ok(position) = toks[n - 2].parse() {
            return Some(DccResume {
                verb,
                filename: toks[1..n - 3].join(" "),
                port: 0,
                position,
                token: Some(toks[n - 1].to_string()),
            });
        }
    }
    parse_dcc_resume_active(args)
}

/// [`parse_dcc_resume`] for the active form only: port and position are
/// the last two tokens, and port 0 is refused.
pub fn parse_dcc_resume_active(args: &str) -> Option<DccResume> {
    let toks: Vec<&str> = args.split_whitespace().collect();
    if toks.len() < 4 {
        return None;
    }
    let verb = match toks[0].to_uppercase().as_str() {
        "RESUME" => ResumeVerb::Resume,
        "ACCEPT" => ResumeVerb::Accept,
        _ => return None,
    };
    let n = toks.len();
    let port: u16 = toks[n - 2].parse().ok()?;
    if port == 0 {
        return None;
    }
    Some(DccResume {
        verb,
        filename: toks[1..n - 2].join(" "),
        port,
        position: toks[n - 1].parse().ok()?,
        token: None,
    })
}

/// Parse one IP token: a dotted quad (`127.0.0.1`) or the legacy DCC form —
/// a single 32-bit integer whose big-endian bytes are the four octets
/// (`2130706433` → `127.0.0.1`).
pub fn parse_ip_token(tok: &str) -> Option<Ipv4Addr> {
    let parts: Vec<&str> = tok.split('.').collect();
    if parts.len() == 4 {
        let mut octets = [0u8; 4];
        for (i, p) in parts.iter().enumerate() {
            let v: u16 = p.parse().ok()?;
            if v > 255 {
                return None;
            }
            octets[i] = v as u8;
        }
        return Some(Ipv4Addr::new(octets[0], octets[1], octets[2], octets[3]));
    }
    let v: u32 = tok.parse().ok()?;
    Some(Ipv4Addr::new(
        (v >> 24) as u8,
        (v >> 16) as u8,
        (v >> 8) as u8,
        v as u8,
    ))
}

/// The local IP advertised in DCC offers: the outbound-route interface.
/// The classic no-packet trick — a UDP socket "connected" to a public
/// address only selects the route; nothing is ever sent.
pub fn local_ip() -> Option<Ipv4Addr> {
    let s = UdpSocket::bind("0.0.0.0:0").ok()?;
    s.connect("8.8.8.8:80").ok()?;
    match s.local_addr().ok()?.ip() {
        std::net::IpAddr::V4(ip) if !ip.is_unspecified() => Some(ip),
        _ => None,
    }
}

/// Whether `ip` can't be reached from the internet: a LAN, loopback,
/// link-local, carrier-grade NAT (100.64.0.0/10) or otherwise special
/// address.
pub fn is_non_public(ip: Ipv4Addr) -> bool {
    let [a, b, ..] = ip.octets();
    ip.is_unspecified()
        || ip.is_loopback()
        || ip.is_private()
        || ip.is_link_local()
        || ip.is_broadcast()
        || ip.is_multicast()
        || ip.is_documentation()
        || (a == 100 && (64..128).contains(&b))
}

/// A DCC setting that doesn't parse; offers then ignore it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct InvalidSetting;

/// The "DCC address" setting: empty means automatic (`Ok(None)`), else an
/// IPv4 address.
pub fn parse_dcc_address(setting: &str) -> Result<Option<Ipv4Addr>, InvalidSetting> {
    match setting.trim() {
        "" => Ok(None),
        s => s.parse().map(Some).map_err(|_| InvalidSetting),
    }
}

/// The "DCC ports" setting: empty means any free port (`Ok(None)`), else
/// one port (`5000`) or a range (`5000-5010`). Port 0 and a reversed
/// range are invalid.
pub fn parse_port_range(setting: &str) -> Result<Option<RangeInclusive<u16>>, InvalidSetting> {
    let setting = setting.trim();
    if setting.is_empty() {
        return Ok(None);
    }
    let (lo, hi) = setting.split_once('-').unwrap_or((setting, setting));
    let lo: u16 = lo.trim().parse().map_err(|_| InvalidSetting)?;
    let hi: u16 = hi.trim().parse().map_err(|_| InvalidSetting)?;
    if lo == 0 || hi < lo {
        return Err(InvalidSetting);
    }
    Ok(Some(lo..=hi))
}

/// The IP used for offers, with a loopback fallback (single-machine testing
/// and hosts without a default route still get working offers).
pub fn resolve_local_ip() -> Ipv4Addr {
    local_ip().unwrap_or(Ipv4Addr::LOCALHOST)
}

/// The default download folder — see [`crate::paths::default_downloads_dir`].
pub fn downloads_dir() -> PathBuf {
    crate::paths::default_downloads_dir()
}

/// The `attempt`th name tried in `dir` for an incoming `filename`:
/// `file.bin` first, then `file (1).bin`, `file (2).bin`, … Taken names are
/// skipped by creating the file's [`part_path`] (see
/// `PartialDownload::create_unique`), not by checking here, so two
/// downloads can't both pick the same free name.
pub(crate) fn dest_candidate(dir: &Path, filename: &str, attempt: usize) -> PathBuf {
    let base = sanitize_filename(filename);
    if attempt == 0 {
        return dir.join(base);
    }
    let p = Path::new(&base);
    let stem = p
        .file_stem()
        .map_or_else(|| base.clone(), |s| s.to_string_lossy().into_owned());
    match p.extension().map(|s| s.to_string_lossy()) {
        Some(e) if !e.is_empty() => dir.join(format!("{stem} ({attempt}).{e}")),
        _ => dir.join(format!("{stem} ({attempt})")),
    }
}

/// Where a download to `dest` is written until it is complete: `dest`
/// with `.part` appended. One left behind by a failed transfer holds what
/// arrived, for a later offer of the same file to resume.
pub(crate) fn part_path(dest: &Path) -> PathBuf {
    let mut part = dest.as_os_str().to_owned();
    part.push(".part");
    PathBuf::from(part)
}
