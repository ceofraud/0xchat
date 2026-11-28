//! The connection thread: one thread owns the socket and does both the
//! reading and the writing, because a `rustls` stream cannot be cloned.
//! Each pass drains queued GUI commands, then attempts a short-timeout
//! read; complete lines are parsed, `PING` is answered inline, and
//! everything else is forwarded to the GUI as an [`Event`].

use std::sync::mpsc::{channel, sync_channel, TryRecvError, TrySendError};
use std::thread;
use std::time::Instant;

use crate::linebuf::push_capped;
use crate::wake::Waker;
use irc_proto::IrcMessage;

use super::ctcp::CtcpResponder;
use super::sasl::{cap_new_request, sasl_step, SaslState};
use super::tls::{
    apply_read_timeout, connect_address, resolve_addrs_v4_first, tcp_connect, tls_handshake,
};
use super::*;

/// Events queued from one connection before the reader gives up on the GUI
/// draining them. Sized to absorb a netsplit or a large NAMES burst.
const EVENT_QUEUE: usize = 4096;

/// Establish a connection and spawn the single read/write thread.
///
/// `addr` is `host:port`. Registration (`PASS`? + `NICK` + `USER`) is sent
/// immediately per RFC 2812 §3.1.1–3.1.3.
///
/// The whole transport setup (DNS, TCP handshake, TLS handshake) runs on
/// the worker thread, never the caller's (GUI) thread — those are blocking
/// calls with OS-level timeouts that froze the app for seconds on slow
/// networks (irc.pureirc.com). The caller gets a `Connection` handle
/// immediately; a failed setup arrives as `Event::Error`, a successful one
/// as `Event::Connected` (carrying the TLS-fallback warning, if any).
pub fn connect(
    addr: String,
    tls: TlsMode,
    identity: Identity,
    // wakes the GUI to repaint (and drain new events) the moment this
    // thread delivers anything
    repaint: Waker,
) -> Connection {
    let (event_tx, events) = sync_channel(EVENT_QUEUE);
    let (cmd_tx, cmd_rx) = channel();

    let nick = identity.nick.clone();
    let user = identity.username.clone();
    let real = identity.realname.clone();
    let pass = identity.password.clone();
    let identity_account = identity.account.clone();

    let worker = thread::spawn(move || {
        // TLS first tries a fully verified handshake. That fails on many
        // hosted networks whose cert is issued for a provider host, not
        // the address connected to (e.g. irc.pureirc.com) — so, like
        // mIRC, retry without verification rather than refusing to
        // connect, and report the fallback via the Connected event.
        let (mut stream, tls_warning) = match establish_transport(&addr, tls) {
            Ok(pair) => pair,
            Err(e) => {
                let _ = event_tx.send(Event::Error(e));
                repaint.wake();
                return;
            }
        };

        // tls_warning is Some exactly when verification was attempted and
        // failed (see establish_transport/tls.rs). A plain connection also
        // has None here — nothing was attempted, which has always been an
        // accepted way to reach non-TLS networks, so it's not
        // "unauthenticated" for this purpose. Only a failed verification
        // withholds credentials: sending PASS/SASL on that link hands the
        // password to anyone who MITM'd the handshake.
        let authenticated = tls_warning.is_none();
        let withhold_credentials = !authenticated && !pass.is_empty();
        let tls_warning = tls_warning.map(|w| {
            if withhold_credentials {
                format!("{w}; the server password and SASL login were withheld")
            } else {
                w
            }
        });

        // the user may have hit Disconnect while the transport was being
        // established — honor it without registering. Anything typed
        // meanwhile is held until the server welcomes us.
        let mut quit = false;
        let mut held: Vec<String> = Vec::new();
        loop {
            match cmd_rx.try_recv() {
                Ok(Command::Quit(_)) | Err(TryRecvError::Disconnected) => {
                    quit = true;
                    break;
                }
                Ok(Command::Send(line)) => hold_send(&mut held, line),
                Err(TryRecvError::Empty) => break,
            }
        }
        if quit {
            let _ = event_tx.send(Event::Disconnected);
            repaint.wake();
            return;
        }

        let reg_pass: &str = if withhold_credentials { "" } else { &pass };
        let reg = build_registration(reg_pass, &nick, &user, &real);
        if stream.write_all(reg.as_bytes()).is_err() || stream.flush().is_err() {
            let _ = event_tx.send(Event::Error("failed to send registration".into()));
            repaint.wake();
            return;
        }
        let _ = event_tx.send(Event::Connected(tls_warning));
        repaint.wake();

        // IRCv3 CAP/SASL handshake state. caps_acc accumulates a CAP LS
        // 302 reply across however many lines the server splits it into.
        let mut sasl = SaslState::WaitLs;
        let sasl_wanted = authenticated && !pass.is_empty();
        let sasl_user = sasl_login(&nick, &identity_account).to_string();
        let mut ctcp = CtcpResponder::new(nick.clone());
        let mut caps_acc = String::new();
        // armed while negotiation is outstanding; see CAP_NEGOTIATION_TIMEOUT
        let mut cap_deadline = Some(Instant::now() + CAP_NEGOTIATION_TIMEOUT);

        let mut line_buf: Vec<u8> = Vec::new();
        let mut discarding_line = false;
        let mut tmp = [0u8; 2048];
        // keepalive/stall state: when data last arrived, and whether our
        // own probe is still unanswered — see keepalive_action
        let mut last_rx = Instant::now();
        let mut ping_outstanding = false;
        // see REGISTRATION_TIMEOUT
        let mut heard_from_server = false;
        // set when the loop exits because the link went silent rather
        // than closing cleanly, so the GUI can say so instead of "dropped"
        let mut stall_error: Option<String> = None;
        // set when a write fails: the socket is gone even if reads still
        // block, and the loop must not keep spinning on it
        let mut write_failed = false;
        // until 001, sends that need registration keep being held
        let mut welcomed = false;
        loop {
            // 1. drain pending GUI commands (writes)
            loop {
                match cmd_rx.try_recv() {
                    Ok(Command::Send(line)) if !welcomed && needs_registration(&line) => {
                        hold_send(&mut held, line);
                    }
                    Ok(cmd) => {
                        let raw = match &cmd {
                            Command::Send(l) => l.clone(),
                            Command::Quit(reason) => quit_line(reason.as_deref()),
                        };
                        if !write_line(&mut stream, raw.as_bytes()) {
                            write_failed = true;
                            break;
                        }
                        if matches!(cmd, Command::Quit(_)) {
                            let _ = event_tx.send(Event::Disconnected);
                            repaint.wake();
                            return;
                        }
                    }
                    Err(TryRecvError::Empty) => break,
                    Err(TryRecvError::Disconnected) => return,
                }
            }

            // 2. attempt a short-timeout read
            match stream.read(&mut tmp) {
                Ok(0) => break,
                Ok(n) => {
                    // any byte proves the far side is still there, which
                    // also answers an outstanding keepalive probe
                    last_rx = Instant::now();
                    ping_outstanding = false;
                    heard_from_server = true;
                    push_capped(&mut line_buf, &mut discarding_line, &tmp[..n]);
                }
                Err(e)
                    if e.kind() == std::io::ErrorKind::WouldBlock
                        || e.kind() == std::io::ErrorKind::TimedOut => {}
                Err(_) => break,
            }

            // 3. emit complete lines. Advance a cursor through the burst,
            // compacting the buffer once after every line — draining one
            // line at a time shifted the remaining bytes and allocated a
            // temporary Vec per line in a NAMES/MOTD burst.
            let mut woke = false;
            let mut consumed = 0usize;
            while let Some(relative_end) = line_buf[consumed..].iter().position(|&b| b == b'\n') {
                let end = consumed + relative_end;
                let line = String::from_utf8_lossy(&line_buf[consumed..end])
                    .trim_end_matches(['\r', '\n'])
                    .to_string();
                consumed = end + 1;
                if line.is_empty() {
                    continue;
                }
                let message = IrcMessage::parse(&line);
                if let Some(msg) = message.as_ref() {
                    // RPL_WELCOME: registered, so the held lines can go out
                    if msg.command == "001" {
                        welcomed = true;
                        for held_line in held.drain(..) {
                            if !write_line(&mut stream, held_line.as_bytes()) {
                                write_failed = true;
                                break;
                            }
                        }
                        if write_failed {
                            break;
                        }
                    }
                    // RFC 2812 §3.7.3: reply to PING with PONG immediately
                    if msg.command == "PING" {
                        let target = msg.params.first().cloned().unwrap_or_default();
                        let pong = format!("PONG {target}\r\n");
                        if !write_line(&mut stream, pong.as_bytes()) {
                            write_failed = true;
                            break;
                        }
                    }
                    // our own keepalive coming back: swallow it so an idle
                    // connection doesn't slowly fill the server view with PONGs
                    if msg.command == "PONG" && msg.params.iter().any(|p| p == KEEPALIVE_TOKEN) {
                        continue;
                    }
                    // CTCP (beyond RFC 2812): auto-answer VERSION/TIME/PING
                    // so other clients don't think we're broken
                    ctcp.observe(msg);
                    if let Some(reply) = ctcp.reply(msg, Instant::now()) {
                        if !write_line(&mut stream, reply.as_bytes()) {
                            write_failed = true;
                            break;
                        }
                    }
                    // IRCv3 CAP/SASL negotiation: advance the handshake
                    // and send whatever the next step requires
                    let (next, to_send) = sasl_step(
                        sasl,
                        sasl_wanted,
                        &sasl_user,
                        &pass,
                        &msg.command,
                        &msg.params,
                        &mut caps_acc,
                    );
                    // a capability offered mid-session (cap-notify) is
                    // requested once negotiation is over; during it, the
                    // LS reply already decided what to ask for
                    let to_send = match to_send {
                        None if sasl == SaslState::Done && msg.command == "CAP" => {
                            cap_new_request(&msg.params)
                        }
                        other => other,
                    };
                    sasl = next;
                    if sasl == SaslState::Done {
                        cap_deadline = None;
                    }
                    if let Some(raw) = to_send {
                        if !write_line(&mut stream, raw.as_bytes()) {
                            write_failed = true;
                            break;
                        }
                    }
                    // AUTHENTICATE is plumbing that carries no state. CAP
                    // goes on: the session tracks which capabilities are
                    // enabled (and keeps the lines out of the transcript)
                    if msg.command == "AUTHENTICATE" {
                        continue;
                    }
                }
                match event_tx.try_send(Event::Line { raw: line, message }) {
                    Ok(()) => {}
                    Err(TrySendError::Disconnected(_)) => return,
                    Err(TrySendError::Full(_)) => {
                        let _ = stream.socket().shutdown(std::net::Shutdown::Both);
                        repaint.wake();
                        let _ = event_tx.send(Event::Error(
                            "incoming event queue overloaded; connection closed".into(),
                        ));
                        let _ = event_tx.send(Event::Disconnected);
                        repaint.wake();
                        return;
                    }
                }
                woke = true;
            }
            if consumed > 0 {
                line_buf.drain(..consumed);
            }
            // one wake per read, not per line — a single read can carry a
            // whole MOTD or NAMES burst
            if woke {
                repaint.wake();
            }
            if write_failed {
                break;
            }

            // 4. give up on a capability negotiation going nowhere and
            //    register without it, rather than sitting on a connection
            //    the server will never finish registering
            if let Some(deadline) = cap_deadline {
                if Instant::now() >= deadline {
                    cap_deadline = None;
                    sasl = SaslState::Done;
                    // a failed write here means the socket is already
                    // gone; this is the outer loop, so break ends the session
                    if !write_line(&mut stream, b"CAP END\r\n") {
                        break;
                    }
                }
            }

            // 5. probe, or give up on, a link that has gone quiet
            match keepalive_action(last_rx, ping_outstanding, heard_from_server, Instant::now()) {
                KeepaliveAction::Idle => {}
                KeepaliveAction::SendPing => {
                    let ping = format!("PING :{KEEPALIVE_TOKEN}\r\n");
                    if !write_line(&mut stream, ping.as_bytes()) {
                        break;
                    }
                    ping_outstanding = true;
                }
                KeepaliveAction::Declare => {
                    stall_error = Some(if heard_from_server {
                        format!(
                            "connection timed out (no data for {}s)",
                            STALL_TIMEOUT.as_secs()
                        )
                    } else {
                        format!(
                            "the server accepted the connection but sent nothing for {}s",
                            REGISTRATION_TIMEOUT.as_secs()
                        )
                    });
                    break;
                }
            }
        }
        // a stall is reported as an error *and* a disconnect: the error
        // gives the transcript a reason, the disconnect is what the
        // session's auto-reconnect backoff listens for
        if let Some(e) = stall_error {
            let _ = event_tx.send(Event::Error(e));
        }
        let _ = event_tx.send(Event::Disconnected);
        repaint.wake();
    });

    Connection {
        events,
        cmd_tx,
        worker: Some(worker),
    }
}

/// The name SASL logs in as: the account when one is set, since a nick
/// grouped under an account (or a fallback nick) is not the account
/// itself; the nick otherwise.
pub(super) fn sasl_login<'a>(nick: &'a str, account: &'a str) -> &'a str {
    match account.trim() {
        "" => nick,
        account => account,
    }
}

/// Lines held from before the server welcomed us. A user who types faster
/// than the server answers loses the excess rather than growing the queue.
const MAX_HELD_SENDS: usize = 32;

/// The QUIT line for `reason`: "Leaving" when there is none, cut at a
/// line break so it can't carry a second command, and short enough for
/// RFC 2812 §2.3's 512 bytes.
pub(super) fn quit_line(reason: Option<&str>) -> String {
    const PREFIX: &str = "QUIT :";
    let reason = reason.unwrap_or("");
    let reason = reason[..reason.find(['\r', '\n']).unwrap_or(reason.len())].trim();
    let reason = if reason.is_empty() { "Leaving" } else { reason };
    let mut cut = reason.len().min(510 - PREFIX.len());
    while !reason.is_char_boundary(cut) {
        cut -= 1;
    }
    format!("{PREFIX}{}\r\n", &reason[..cut])
}

/// Whether `line` has to wait for `001`. The commands of registration
/// itself go out at once: a nick fallback after 433 is sent before the
/// welcome, which never comes while it is held.
pub(super) fn needs_registration(line: &str) -> bool {
    let command = line.split([' ', '\r', '\n']).next().unwrap_or("");
    ![
        "NICK",
        "PASS",
        "USER",
        "CAP",
        "AUTHENTICATE",
        "PING",
        "PONG",
        "QUIT",
    ]
    .iter()
    .any(|c| command.eq_ignore_ascii_case(c))
}

/// Hold `line`, sent before the server welcomed us, for
/// [`MAX_HELD_SENDS`] lines. They go out at `001`: sent any earlier, a JOIN
/// would only earn ERR_NOTREGISTERED.
pub(super) fn hold_send(held: &mut Vec<String>, line: String) {
    if held.len() < MAX_HELD_SENDS {
        held.push(line);
    }
}

/// Open the transport to `addr` (`host:port`): DNS resolution, TCP connect
/// and (when `tls`) the certificate handshake, then the short read
/// timeout. These are blocking calls with OS-level timeouts, so this must
/// run on a background thread, never the GUI thread.
///
/// TLS walks the resolved addresses one at a time, trying a full handshake
/// on each, so a mirror that accepts TCP but fails TLS (common on hosted
/// networks, flaky under schannel) is skipped in favor of the next rather
/// than failing the whole connect. On each mirror the verified handshake
/// is tried first, then — mIRC-style — an unverified retry, so a
/// certificate mismatch is still accepted rather than refused.
fn establish_transport(addr: &str, tls: TlsMode) -> Result<(Stream, Option<String>), String> {
    if tls == TlsMode::Plain {
        let stream = tcp_connect(addr)?;
        stream
            .set_nodelay(true)
            .map_err(|e| format!("set_nodelay failed: {e}"))?;
        let stream = Stream::Plain(stream);
        apply_read_timeout(&stream)?;
        return Ok((stream, None));
    }

    // SNI host is everything before the last ':'
    let host = addr
        .rsplit_once(':')
        .map_or_else(|| addr.to_string(), |(h, _)| h.to_string());
    let addrs = resolve_addrs_v4_first(addr)?;
    if addrs.is_empty() {
        return Err("connect failed: no addresses resolved".into());
    }

    let deadline = std::time::Instant::now() + CONNECT_TIMEOUT;
    let mut last_err = String::from("TLS handshake failed: no address responded");
    for a in addrs {
        // 1. a verified handshake on this mirror
        let stream = match connect_address(a, deadline) {
            Ok(s) => s,
            Err(e) => {
                last_err = e;
                continue;
            }
        };
        let verified_err = match tls_handshake(stream, &host, true, deadline) {
            Ok(stream) => {
                apply_read_timeout(&stream)?;
                return Ok((stream, None));
            }
            Err(e) => e,
        };
        if tls == TlsMode::Verified {
            // another mirror may still present a valid certificate
            last_err = format!(
                "{verified_err} — this server requires a valid certificate \
                 (turn that off in its settings to connect anyway)"
            );
            continue;
        }
        // 2. mIRC-style: cert didn't verify — retry THIS mirror without
        //    verification (fresh connection; the failed handshake
        //    consumed the first socket)
        let stream = match connect_address(a, deadline) {
            Ok(s) => s,
            Err(e) => {
                last_err = e;
                continue;
            }
        };
        match tls_handshake(stream, &host, false, deadline) {
            Ok(stream) => {
                apply_read_timeout(&stream)?;
                return Ok((stream, Some(tls_fallback_warning(&verified_err))));
            }
            // this mirror is broken for us (e.g. schannel rejects its TLS)
            Err(e) => last_err = e,
        }
    }
    Err(last_err)
}
