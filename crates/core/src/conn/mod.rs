//! Background IRC connection handling.
//!
//! A single thread owns the socket and does BOTH reading and writing: each
//! loop iteration drains pending GUI commands (writes), then attempts a
//! non-blocking read. Keeps sending responsive without sharing the stream
//! across threads (a `rustls` stream cannot be cloned). Incoming lines are
//! parsed, PING is auto-answered with PONG (RFC 2812 §3.7.2/3.7.3), and
//! everything is forwarded to the GUI as `Event`s.
//!
//! Split by concern: [`ctcp`] answers CTCP queries, [`sasl`] handles CAP
//! negotiation and SASL PLAIN, [`tls`] builds the transport, `socket` is
//! the connection loop itself. This file holds the types crossing the
//! channel to the GUI, the transport enum, and shared timeouts/wire helpers.

mod ctcp;
mod sasl;
mod socket;
mod tls;

pub use sasl::{caps_to_request, WANTED_CAPS};
pub use socket::connect;

use std::io::{Read, Write};
use std::net::TcpStream;
use std::sync::mpsc::{Receiver, Sender};
use std::time::{Duration, Instant};

use rustls::{ClientConnection, StreamOwned};

use irc_proto::IrcMessage;

/// An event produced by the connection, consumed by the GUI each frame.
#[derive(Debug)]
pub enum Event {
    /// Socket connected and registration sent. Payload is the TLS-fallback
    /// warning when the verified handshake failed and the connection
    /// proceeded without certificate verification (mIRC-style), else `None`.
    Connected(Option<String>),
    /// One raw IRC line received. Already parsed by the socket worker for
    /// PING/CTCP/CAP handling, so passed along to avoid re-parsing on the
    /// GUI thread. Malformed input carries `None`; routing still records
    /// the original raw line.
    Line {
        raw: String,
        message: Option<IrcMessage>,
    },
    /// A connection-level failure (connect / TLS handshake).
    Error(String),
    Disconnected,
}

/// A command sent from the GUI to the connection thread.
#[derive(Debug)]
pub enum Command {
    /// Write a raw line (must already end with CRLF).
    Send(String),
    /// Send QUIT, with this reason or the default one, then close.
    Quit(Option<String>),
}

/// A live connection handle.
pub struct Connection {
    pub events: Receiver<Event>,
    pub cmd_tx: Sender<Command>,
    worker: Option<std::thread::JoinHandle<()>>,
}

impl Connection {
    /// Construct a connection driven by an embedding host or a test peer.
    pub fn from_channels(events: Receiver<Event>, cmd_tx: Sender<Command>) -> Self {
        Self {
            events,
            cmd_tx,
            worker: None,
        }
    }

    /// Shutdown barrier; drains events so terminal delivery cannot block exit.
    pub fn shutdown(&mut self, timeout: Duration) -> bool {
        self.disconnect();
        let deadline = Instant::now() + timeout;
        while self.worker.as_ref().is_some_and(|w| !w.is_finished()) {
            while self.events.try_recv().is_ok() {}
            if Instant::now() >= deadline {
                return false;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
        true
    }

    /// `QUIT` (RFC 2812 §3.1.7) then close; the connection thread emits
    /// `Event::Disconnected` when done. A no-op on a closed connection.
    pub fn disconnect(&self) {
        self.quit(None);
    }

    /// [`Self::disconnect`] with the user's own QUIT reason, if any.
    pub fn quit(&self, reason: Option<String>) {
        let _ = self.cmd_tx.send(Command::Quit(reason));
    }
}

/// A connection's transport: either a plain socket or a TLS-wrapped socket.
pub(super) enum Stream {
    Plain(TcpStream),
    Tls(Box<StreamOwned<ClientConnection, TcpStream>>),
}

impl Stream {
    /// The underlying socket, whatever the transport — for `set_read_timeout`.
    fn socket(&self) -> &TcpStream {
        match self {
            Stream::Plain(s) => s,
            Stream::Tls(t) => &t.sock,
        }
    }
}

impl Read for Stream {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        match self {
            Stream::Plain(s) => s.read(buf),
            Stream::Tls(s) => s.read(buf),
        }
    }
}

impl Write for Stream {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        match self {
            Stream::Plain(s) => s.write(buf),
            Stream::Tls(s) => s.write(buf),
        }
    }
    fn flush(&mut self) -> std::io::Result<()> {
        match self {
            Stream::Plain(s) => s.flush(),
            Stream::Tls(s) => s.flush(),
        }
    }
}

/// Whether and how a connection uses TLS.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TlsMode {
    /// Plain TCP.
    Plain,
    /// TLS with a certificate that verifies, or no connection.
    Verified,
    /// TLS, verified when possible; otherwise, like mIRC, connect without
    /// verification and report it (credentials are withheld on such a link).
    AllowUnverified,
}

/// The identity used for RFC 2812 §3.1 connection registration.
#[derive(Clone, Debug, Default)]
pub struct Identity {
    pub nick: String,
    pub username: String,
    pub realname: String,
    pub password: String,
    /// The SASL account to log in as; empty means the nick.
    pub account: String,
}

/// How long the read loop blocks on a read before looping round to check
/// queued GUI commands and keepalive deadlines.
///
/// Also the worst-case delay before a just-sent line reaches the socket:
/// one thread owns it (a rustls stream can't be cloned), so an outgoing
/// command waits for the current read to time out. At the previous 120ms
/// that added ~60ms average to every `/whois`, `/join` and sent message —
/// roughly doubling the perceived round trip. Shortening costs one `recv`
/// EAGAIN per interval per connection: at 20ms that's 50 syscalls/sec, a
/// microsecond each, well below the noise floor.
///
/// A fixed interval, not the DCC threads' adaptive backoff: backing off
/// while idle would restore the full delay for exactly the case that
/// matters most — the first line typed after a quiet spell.
const READ_POLL_TIMEOUT: Duration = Duration::from_millis(20);

/// Maximum total duration of one TLS handshake, further limited by the
/// remaining connection budget across mirrors.
const TLS_HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(10);

/// Per-address connect cap. A black-holed address (SYN dropped, never
/// refused) would otherwise stall the whole connect for the OS default
/// (~21s on Windows) before the next address is tried.
const ATTEMPT_TIMEOUT: Duration = Duration::from_secs(4);
/// Overall budget across all resolved addresses. DNS can return a dozen or
/// more (irc.pureirc.com returns 18); without a cap a fully black-holed
/// host would stall for `attempts × ATTEMPT_TIMEOUT`.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);

/// A private, link-local or carrier-grade NAT IPv4 address: one on the
/// local network rather than the internet.
pub(crate) fn is_lan_v4(ip: std::net::Ipv4Addr) -> bool {
    let [a, b, ..] = ip.octets();
    ip.is_private() || ip.is_link_local() || (a == 100 && (64..128).contains(&b))
}

/// On macOS, a connect to a LAN address the app hasn't been allowed to
/// reach fails as "No route to host" (`EHOSTUNREACH`), indistinguishable
/// from a real routing failure unless told where to look.
pub(crate) fn local_network_hint(
    a: &std::net::SocketAddr,
    e: &std::io::Error,
) -> Option<&'static str> {
    const EHOSTUNREACH: i32 = 65; // macOS
    let local = match a.ip() {
        std::net::IpAddr::V4(ip) => !ip.is_loopback() && is_lan_v4(ip),
        std::net::IpAddr::V6(ip) => {
            (ip.segments()[0] & 0xfe00) == 0xfc00 || (ip.segments()[0] & 0xffc0) == 0xfe80
        }
    };
    (cfg!(target_os = "macos") && local && e.raw_os_error() == Some(EHOSTUNREACH)).then_some(
        " — if this server is on your local network, allow 0xchat under \
         System Settings > Privacy & Security > Local Network",
    )
}

/// How long the link may be silent before we probe it with our own `PING`.
///
/// Servers send their own keepalives, so reaching this already means
/// something's unusual — but a well-behaved idle connection can go a
/// couple minutes without traffic, so this stays comfortably longer than a
/// typical server ping interval to avoid pointless chatter.
const IDLE_PING_AFTER: Duration = Duration::from_secs(120);

/// How long the link may be silent before we declare it dead.
///
/// A half-open TCP connection — the far side vanished without a FIN, as
/// with a dropped wifi link, a suspended laptop or an expired NAT mapping —
/// never returns an error from `read`, it just blocks forever. Without
/// this the session would sit on "Connected" indefinitely and
/// auto-reconnect would never fire.
const STALL_TIMEOUT: Duration = Duration::from_secs(300);

/// How long a server may stay completely silent after the connection
/// opens.
///
/// Every server says something within seconds of a connect (a notice
/// about its ident or reverse-DNS lookup, at the latest the welcome). A
/// server, proxy or port forward that accepts the connection and then
/// never sends a byte otherwise kept the session on "registering…" for
/// the full [`STALL_TIMEOUT`]. Only total silence counts: once the server
/// has spoken, it may be waiting on the user (every nick taken, a bouncer
/// asking for a password), and the usual timeout applies.
const REGISTRATION_TIMEOUT: Duration = Duration::from_secs(60);

/// How long capability negotiation may take before the client gives up and
/// registers anyway.
///
/// CAP is a handshake with no timeout of its own: the client sends `CAP
/// LS`, and until it sends `CAP END` the server holds registration. If a
/// reply never comes (an ircd ignoring an unknown `CAP REQ`, a middlebox
/// eating the line, a bouncer mid-reconnect), both sides wait forever
/// while the connection looks alive and does nothing. This bounds it:
/// negotiation is best-effort, and registering without capabilities beats
/// not registering at all.
const CAP_NEGOTIATION_TIMEOUT: Duration = Duration::from_secs(10);

/// The token on our keepalive `PING`. The matching `PONG` is filtered out
/// of the transcript (read loop) so an idle connection stays quiet — this
/// is our own plumbing, not something the user asked to see.
const KEEPALIVE_TOKEN: &str = "0xchat-keepalive";

/// What the read loop should do about a link that has been quiet.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum KeepaliveAction {
    /// Traffic is recent enough (or a probe is already in flight): do nothing.
    Idle,
    /// Quiet for [`IDLE_PING_AFTER`]: probe with `PING`.
    SendPing,
    /// Quiet for [`STALL_TIMEOUT`]: treat the connection as gone.
    Declare,
}

/// Decide what an idle connection warrants, given when data last arrived,
/// whether a probe is already outstanding, and whether the server has
/// sent anything at all since the connection opened.
///
/// A pure function so the policy is unit-testable against synthetic
/// clocks — the read loop it serves only runs against a real socket, and
/// waiting out a five-minute timeout in a test isn't an option.
fn keepalive_action(
    last_rx: Instant,
    ping_outstanding: bool,
    heard_from_server: bool,
    now: Instant,
) -> KeepaliveAction {
    let quiet = now.saturating_duration_since(last_rx);
    if quiet >= STALL_TIMEOUT || (!heard_from_server && quiet >= REGISTRATION_TIMEOUT) {
        KeepaliveAction::Declare
    } else if quiet >= IDLE_PING_AFTER && !ping_outstanding {
        KeepaliveAction::SendPing
    } else {
        KeepaliveAction::Idle
    }
}

/// Write `bytes` and flush, reporting whether both succeeded.
///
/// The read loop's replies (PONG, CTCP answers, SASL steps) used to
/// discard write errors, hiding a real failure mode: a socket can be dead
/// for writing while reads still return `WouldBlock`, so the loop would
/// keep spinning on a connection it could no longer speak on.
fn write_line(stream: &mut Stream, bytes: &[u8]) -> bool {
    stream.write_all(bytes).is_ok() && stream.flush().is_ok()
}

/// The transcript line logged when the verified TLS handshake failed and
/// we fell back to an unverified connection, so the user knows the
/// channel isn't authenticated.
fn tls_fallback_warning(err: &str) -> String {
    format!(
        "[tls] certificate verification failed ({err}) — connecting without it; the connection is not authenticated"
    )
}

/// Build the registration block (RFC 2812 §3.1): `CAP LS 302` first so the
/// server lists capabilities before registration completes (IRCv3), then
/// `PASS`?/`NICK`/`USER` as usual.
fn build_registration(pass: &str, nick: &str, user: &str, real: &str) -> String {
    let mut reg = String::new();
    reg.push_str("CAP LS 302\r\n");
    if !pass.is_empty() {
        reg.push_str(&format!("PASS {pass}\r\n"));
    }
    reg.push_str(&format!("NICK {nick}\r\n"));
    reg.push_str(&format!("USER {user} 0 * :{real}\r\n"));
    reg
}

#[cfg(test)]
#[path = "tests.rs"]
mod tests;

impl Drop for Connection {
    fn drop(&mut self) {
        self.disconnect();
    }
}
