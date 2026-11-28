//! The DCC worker threads: one listener per pending offer, one chat
//! thread per chat session, and a sender/receiver per active transfer.
//! Each reports back over the manager's mpsc channel and wakes the GUI
//! through its `Waker` clone.

use std::io::{Read, Seek, Write};
use std::net::{Ipv4Addr, TcpListener, TcpStream};
use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::time::{Duration, Instant};

use super::*;
use crate::linebuf::push_capped;
use crate::wake::Waker;

/// Chat lines held for a peer that is not reading. Past this the chat is
/// closed rather than letting the backlog grow without bound.
const MAX_CHAT_BACKLOG: usize = 256;

/// Bind a listener on an OS-assigned port and spawn a thread that waits for
/// exactly one connection, reporting it as `ChatPeerConnected` (chat) or
/// `SendPeerConnected` (transfer). Returns the bound port. The thread exits
/// early if `stop_rx` fires (the session was closed before anyone dialed in),
/// and reports the offer as expired once `timeout` passes. `None` when no
/// port (in `ports`, if given) is free.
pub(super) fn spawn_listener_thread(
    is_chat: bool,
    id: u64,
    event_tx: EventSender,
    stop_rx: Receiver<()>,
    waker: Waker,
    timeout: Duration,
    ports: Option<std::ops::RangeInclusive<u16>>,
) -> Option<u16> {
    let listener = bind_listener(ports)?;
    let port = listener.local_addr().ok()?.port();
    event_tx
        .clone()
        .spawn(move || {
            let _ = listener.set_nonblocking(true);
            // an offer nobody answers can sit here for the rest of the
            // session, so the wait backs off rather than polling at a
            // fixed rate; stop still takes effect immediately (waits on
            // its own channel)
            let mut poll = POLL_MIN;
            let expires = Instant::now() + timeout;
            loop {
                if event_tx.stopping() {
                    return;
                }
                if Instant::now() >= expires {
                    let ev = if is_chat {
                        DccEvent::ChatListenExpired { id }
                    } else {
                        DccEvent::TransferDone {
                            id,
                            ok: false,
                            detail: format!(
                                "the peer never connected (offer expired after {})",
                                expiry_text(timeout)
                            ),
                        }
                    };
                    let _ = event_tx.send(ev);
                    waker.wake();
                    return;
                }
                match listener.accept() {
                    Ok((stream, _)) => {
                        // Windows: an accepted socket inherits the
                        // listener's non-blocking mode — reset it so the
                        // sender/chat threads can use blocking reads with timeouts
                        let _ = stream.set_nonblocking(false);
                        let ev = if is_chat {
                            DccEvent::ChatPeerConnected { id, stream }
                        } else {
                            DccEvent::SendPeerConnected { id, stream }
                        };
                        let _ = event_tx.send(ev);
                        waker.wake();
                        return;
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {}
                    Err(_) => return,
                }
                poll = backoff(poll, false);
                match stop_rx.recv_timeout(poll) {
                    // stopped, or the manager dropped the sender: either
                    // way nothing is waiting for this connection any more
                    Ok(()) | Err(RecvTimeoutError::Disconnected) => return,
                    Err(RecvTimeoutError::Timeout) => {}
                }
            }
        })
        .ok()?;
    Some(port)
}

/// A listener for a peer to dial in to: within the forwarded range when
/// one is set (the first free port in it), else on any free port.
pub(super) fn bind_listener(ports: Option<std::ops::RangeInclusive<u16>>) -> Option<TcpListener> {
    match ports {
        Some(range) => range
            .into_iter()
            .find_map(|port| TcpListener::bind(("0.0.0.0", port)).ok()),
        None => TcpListener::bind("0.0.0.0:0").ok(),
    }
}

/// Where a receive gets its connection from.
pub(super) enum ReceiveFrom {
    /// An active offer: connect to the sender's listener.
    Connect(Ipv4Addr, u16),
    /// A passive offer: the sender dials in to this listener, which gives
    /// up after the duration. With an address, only a connection from it
    /// is taken: anyone else who finds the port is turned away.
    Listen(TcpListener, Duration, Option<Ipv4Addr>),
}

/// `timeout` as the expiry message shows it: whole minutes, or seconds
/// below one minute.
fn expiry_text(timeout: Duration) -> String {
    match timeout.as_secs() {
        s if s >= 60 && s % 60 == 0 => match s / 60 {
            1 => "1 minute".to_string(),
            m => format!("{m} minutes"),
        },
        s => format!("{s} seconds"),
    }
}

/// The chat session thread: drains GUI commands (attach sockets, queue
/// lines, connect out), flushes queued lines to the writable socket (the
/// connection we initiated, or the peer's as a full-duplex fallback), and
/// reads lines from both sockets. Exits when a socket EOFs/errors — unless
/// the user closed the chat (a `Close` command exits silently).
pub(super) fn spawn_chat_thread(
    id: u64,
    cmd_rx: Receiver<DccCommand>,
    event_tx: EventSender,
    waker: Waker,
) -> std::io::Result<()> {
    event_tx.clone().spawn(move || {
        let mut in_sock: Option<TcpStream> = None;
        let mut out_sock: Option<TcpStream> = None;
        let mut connect_target: Option<(Ipv4Addr, u16)> = None;
        let mut pending_out = std::collections::VecDeque::<Vec<u8>>::new();
        let mut sent_offset = 0;
        let mut line_buffers: [Vec<u8>; 2] = Default::default();
        let mut discarding_line = [false; 2];
        let mut tmp = [0u8; 2048];
        // the wait at the end of each pass; see POLL_MAX. Commands don't
        // wait on it, so typing stays instant however far it's backed
        // off — only the socket recheck interval grows, only while silent
        let mut poll = POLL_MIN;
        // a command taken by the end-of-pass recv_timeout, handled at the
        // top of the next pass with the rest
        let mut carried: Option<DccCommand> = None;
        loop {
            if event_tx.stopping() {
                return;
            }
            // 1. commands from the GUI
            let mut busy = false;
            loop {
                if event_tx.stopping() {
                    return;
                }
                let cmd = match carried.take() {
                    Some(c) => c,
                    None => match cmd_rx.try_recv() {
                        Ok(c) => c,
                        Err(_) => break,
                    },
                };
                busy = true;
                match cmd {
                    DccCommand::SendLine(l) => {
                        if pending_out.len() >= MAX_CHAT_BACKLOG {
                            let _ = event_tx.send(DccEvent::ChatOverflow { id });
                            return;
                        }
                        let mut bytes = l.into_bytes();
                        bytes.extend_from_slice(b"\r\n");
                        pending_out.push_back(bytes);
                    }
                    DccCommand::AttachIn(s) => {
                        let _ = s.set_nonblocking(true);
                        let _ = s.set_nodelay(true);
                        in_sock = Some(s);
                    }
                    DccCommand::ConnectOut { ip, port } => {
                        connect_target = Some((ip, port));
                    }
                    DccCommand::Resume { .. } => {}
                    DccCommand::Close => return,
                }
            }
            // 2. the outbound connect (accept/reverse path), done here so
            //    a slow connect never blocks the GUI thread
            if let Some((ip, port)) = connect_target.take() {
                let addr = std::net::SocketAddr::new(std::net::IpAddr::V4(ip), port);
                match TcpStream::connect_timeout(&addr, Duration::from_secs(4)) {
                    Ok(s) => {
                        let _ = s.set_nonblocking(true);
                        let _ = s.set_nodelay(true);
                        out_sock = Some(s);
                        let _ = event_tx.send(DccEvent::ChatConnectResult {
                            id,
                            ok: true,
                            detail: String::new(),
                        });
                        waker.wake();
                    }
                    Err(e) => {
                        let _ = event_tx.send(DccEvent::ChatConnectResult {
                            id,
                            ok: false,
                            detail: format!("{e}"),
                        });
                        waker.wake();
                    }
                }
            }
            // preserve offsets on WouldBlock; write_all on a nonblocking
            // socket can write a prefix and then lose the remainder
            if let Some(socket) = out_sock.as_mut().or(in_sock.as_mut()) {
                for _ in 0..64 {
                    let Some(bytes) = pending_out.front() else {
                        break;
                    };
                    match socket.write(&bytes[sent_offset..]) {
                        Ok(0) => {
                            let _ = event_tx.send(DccEvent::ChatClosed { id });
                            return;
                        }
                        Ok(n) => {
                            sent_offset += n;
                            if sent_offset == bytes.len() {
                                pending_out.pop_front();
                                sent_offset = 0;
                            }
                        }
                        Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => break,
                        Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                        Err(_) => {
                            let _ = event_tx.send(DccEvent::ChatClosed { id });
                            return;
                        }
                    }
                }
            }
            // 4. read lines from both sockets (non-blocking)
            let mut dead = false;
            for (slot, socket) in [&mut in_sock, &mut out_sock].into_iter().enumerate() {
                let Some(s) = socket else {
                    continue;
                };
                let line_buf = &mut line_buffers[slot];
                for _ in 0..64 {
                    if event_tx.stopping() {
                        return;
                    }
                    match s.read(&mut tmp) {
                        Ok(0) => {
                            dead = true;
                            break;
                        }
                        Ok(n) => {
                            busy = true;
                            push_capped(line_buf, &mut discarding_line[slot], &tmp[..n]);
                            while let Some(pos) = line_buf.iter().position(|&b| b == b'\n') {
                                let raw: Vec<u8> = line_buf.drain(..=pos).collect();
                                let line = String::from_utf8_lossy(&raw)
                                    .trim_end_matches(['\r', '\n'])
                                    .to_string();
                                if line.is_empty() {
                                    continue;
                                }
                                // the DCC handshake echo — some clients
                                // re-send the CTCP on the socket, not a
                                // real message. ACTION (`/me`) is kept
                                if crate::format::parse_ctcp(&line)
                                    .is_some_and(|(cmd, _)| !cmd.eq_ignore_ascii_case("ACTION"))
                                {
                                    continue;
                                }
                                if event_tx.try_chat(id, line).is_err() {
                                    let _ = event_tx.send(DccEvent::ChatOverflow { id });
                                    return;
                                }
                                waker.wake();
                            }
                        }
                        Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => break,
                        Err(_) => {
                            dead = true;
                            break;
                        }
                    }
                }
            }
            if dead {
                let _ = event_tx.send(DccEvent::ChatClosed { id });
                waker.wake();
                return;
            }
            // 5. wait for the next command or the socket recheck,
            //    whichever lands first — replaces a flat 10ms sleep that
            //    polled 100x/sec for the whole life of an open chat window
            poll = backoff(poll, busy);
            match cmd_rx.recv_timeout(poll) {
                Ok(cmd) => carried = Some(cmd),
                Err(RecvTimeoutError::Timeout) => {}
                // manager dropped this chat's command sender: keep
                // servicing sockets (an in-flight line may still arrive)
                // but stop asking a dead channel, which would spin
                Err(RecvTimeoutError::Disconnected) => return,
            }
        }
    })
}

/// Bytes the sender keeps on the wire ahead of the receiver's acks. Strict
/// stop-and-wait (one 1024-byte chunk, then wait for its ack) managed about
/// 20 KB/s at a 50 ms round trip; sending ahead keeps the link busy and
/// uses the acks only as flow control, as mIRC's send-ahead does.
const SEND_WINDOW: u64 = 256 * 1024;
/// How much of the file one write carries.
const SEND_BLOCK: usize = 8 * 1024;

/// The receiver's cumulative acks, reassembled from however the 4-byte
/// counters arrive and widened past their 32 bits.
#[derive(Default)]
pub(super) struct AckTracker {
    /// Bytes the receiver has confirmed.
    pub(super) acked: u64,
    partial: [u8; ACK_LEN],
    got: usize,
}

impl AckTracker {
    /// Take `bytes` from the socket, `sent` bytes having been written so
    /// far. An ack holds the low 32 bits of the receiver's total, so it is
    /// read as "this far behind `sent`"; one claiming more than was sent,
    /// or less than already confirmed, is ignored. Returns whether `acked`
    /// moved.
    pub(super) fn feed(&mut self, bytes: &[u8], sent: u64) -> bool {
        let mut advanced = false;
        for &b in bytes {
            self.partial[self.got] = b;
            self.got += 1;
            if self.got < ACK_LEN {
                continue;
            }
            self.got = 0;
            let ack = u32::from_be_bytes(self.partial);
            let behind = u64::from((sent as u32).wrapping_sub(ack));
            if behind <= sent - self.acked && sent - behind > self.acked {
                self.acked = sent - behind;
                advanced = true;
            }
        }
        advanced
    }
}

/// The outgoing-transfer thread: streams the file from `start` (0, or
/// where the receiver resumed) up to [`SEND_WINDOW`] bytes ahead of its
/// cumulative 4-byte acks, and finishes once every byte is acked.
#[allow(clippy::too_many_arguments)] // one transfer's own fields; a struct would just relocate them
pub(super) fn spawn_sender_thread(
    id: u64,
    stream: TcpStream,
    path: String,
    size: u64,
    start: u64,
    cmd_rx: Receiver<DccCommand>,
    event_tx: EventSender,
    waker: Waker,
) -> std::io::Result<()> {
    event_tx.clone().spawn(move || {
        let fail = |detail: String| {
            let _ = event_tx.send(DccEvent::TransferDone {
                id,
                ok: false,
                detail,
            });
            waker.wake();
        };
        // stopped by the app, or canceled by the user — either way no event
        let halted = || {
            event_tx.stopping()
                || matches!(
                    cmd_rx.try_recv(),
                    Ok(DccCommand::Close) | Err(std::sync::mpsc::TryRecvError::Disconnected)
                )
        };
        let mut s = stream;
        let _ = s.set_nodelay(true);
        // short timeouts: a blocked read or write wakes to notice a Cancel
        let _ = s.set_read_timeout(Some(Duration::from_millis(250)));
        let _ = s.set_write_timeout(Some(Duration::from_millis(250)));
        let mut f = match std::fs::File::open(&path) {
            Ok(f) => f,
            Err(e) => {
                fail(format!("cannot open file: {e}"));
                return;
            }
        };
        if let Err(e) = f.seek(std::io::SeekFrom::Start(start)) {
            fail(format!("read error: {e}"));
            return;
        }
        // positions and acks count from the start of the file, not of
        // this connection
        let mut sent = start;
        let mut acks = AckTracker {
            acked: start,
            ..Default::default()
        };
        let mut buf = vec![0u8; SEND_BLOCK];
        let mut ack_buf = [0u8; 256];
        let mut last_progress = Instant::now();
        let mut last_emit = Instant::now();
        loop {
            if halted() {
                return;
            }
            if acks.acked >= size {
                let _ = event_tx.send(DccEvent::TransferProgress { id, bytes: size });
                let _ = event_tx.send(DccEvent::TransferDone {
                    id,
                    ok: true,
                    detail: String::new(),
                });
                waker.wake();
                return;
            }
            if last_progress.elapsed() >= IO_TIMEOUT {
                fail("no ack from receiver".into());
                return;
            }
            // 1. fill the window
            let in_flight = sent - acks.acked;
            if sent < size && in_flight < SEND_WINDOW {
                let want = (size - sent)
                    .min(SEND_WINDOW - in_flight)
                    .min(SEND_BLOCK as u64);
                let n = match f.read(&mut buf[..want as usize]) {
                    Ok(0) => {
                        fail("file ended before all bytes were sent".into());
                        return;
                    }
                    Ok(n) => n,
                    Err(e) => {
                        fail(format!("read error: {e}"));
                        return;
                    }
                };
                let mut written = 0;
                while written < n {
                    match s.write(&buf[written..n]) {
                        Ok(0) => {
                            fail("connection lost".into());
                            return;
                        }
                        Ok(k) => {
                            written += k;
                            last_progress = Instant::now();
                        }
                        Err(e)
                            if e.kind() == std::io::ErrorKind::WouldBlock
                                || e.kind() == std::io::ErrorKind::TimedOut =>
                        {
                            if halted() {
                                return;
                            }
                            if last_progress.elapsed() >= IO_TIMEOUT {
                                fail("receiver stopped reading".into());
                                return;
                            }
                        }
                        Err(_) => {
                            fail("connection lost".into());
                            return;
                        }
                    }
                }
                sent += n as u64;
                continue;
            }
            // 2. window full, or everything sent: wait for acks
            match s.read(&mut ack_buf) {
                Ok(0) => {
                    fail("connection closed by receiver".into());
                    return;
                }
                Ok(n) => {
                    if acks.feed(&ack_buf[..n], sent) {
                        last_progress = Instant::now();
                    }
                }
                Err(e)
                    if e.kind() == std::io::ErrorKind::WouldBlock
                        || e.kind() == std::io::ErrorKind::TimedOut => {}
                Err(_) => {
                    fail("connection lost".into());
                    return;
                }
            }
            if last_emit.elapsed() >= Duration::from_millis(100) {
                let _ = event_tx.send(DccEvent::TransferProgress {
                    id,
                    bytes: acks.acked,
                });
                waker.wake();
                last_emit = Instant::now();
            }
        }
    })
}

/// The incoming-transfer thread: connects to the sender's listener (or, for
/// a passive offer, waits for the sender to dial in to ours), acks
/// readiness with the position it starts at, then reads chunks, writes
/// them to the reserved file, and acks after every read. With
/// `resume_wait`, a `DCC RESUME` was sent: it first waits that long for
/// the sender's answer (a `Resume` command) and downloads the file whole
/// if none comes. A `Close` command deletes the partial file and exits
/// silently; on a failure it is kept for a later resume.
#[allow(clippy::too_many_arguments)] // one DCC SEND offer's own fields; a struct would just relocate them
pub(super) fn spawn_receiver_thread(
    id: u64,
    from: ReceiveFrom,
    mut f: PartialDownload,
    size: u64,
    resume_wait: Option<Duration>,
    cmd_rx: Receiver<DccCommand>,
    event_tx: EventSender,
    waker: Waker,
) -> std::io::Result<()> {
    event_tx.clone().spawn(move || {
        let fail = |detail: String| {
            let _ = event_tx.send(DccEvent::TransferDone {
                id,
                ok: false,
                detail,
            });
            waker.wake();
        };
        let passive = matches!(from, ReceiveFrom::Listen(..));
        let mut received: u64 = 0;
        if let Some(wait) = resume_wait {
            let deadline = Instant::now() + wait;
            loop {
                let left = deadline.saturating_duration_since(Instant::now());
                if event_tx.stopping() {
                    return;
                }
                if left.is_zero() {
                    // no answer: this sender doesn't resume. A passive
                    // sender still waits for our answer to its offer,
                    // which the manager sends on this event
                    let ev = if passive {
                        DccEvent::ResumeUnanswered { id }
                    } else {
                        DccEvent::TransferProgress { id, bytes: 0 }
                    };
                    let _ = event_tx.send(ev);
                    break;
                }
                match cmd_rx.recv_timeout(left.min(POLL_MAX)) {
                    Ok(DccCommand::Resume { offset }) => {
                        received = offset;
                        break;
                    }
                    Ok(DccCommand::Close) => {
                        f.discard();
                        return;
                    }
                    Ok(_) | Err(RecvTimeoutError::Timeout) => {}
                    Err(RecvTimeoutError::Disconnected) => return,
                }
            }
        }
        let mut s = match from {
            ReceiveFrom::Connect(ip, port) => {
                let addr = std::net::SocketAddr::new(std::net::IpAddr::V4(ip), port);
                match TcpStream::connect_timeout(&addr, Duration::from_secs(4)) {
                    Ok(s) => s,
                    Err(e) => {
                        let hint = crate::conn::local_network_hint(&addr, &e).unwrap_or_default();
                        fail(format!("could not connect: {e}{hint}"));
                        return;
                    }
                }
            }
            ReceiveFrom::Listen(listener, timeout, from_ip) => {
                let _ = listener.set_nonblocking(true);
                let expires = Instant::now() + timeout;
                let mut poll = POLL_MIN;
                loop {
                    if event_tx.stopping() {
                        return;
                    }
                    if Instant::now() >= expires {
                        fail(format!(
                            "the sender never connected (gave up after {}); \
                             passive transfers need the DCC ports forwarded to this computer",
                            expiry_text(timeout)
                        ));
                        return;
                    }
                    match listener.accept() {
                        Ok((stream, addr)) => {
                            let expected = from_ip.is_none_or(|ip| addr.ip() == ip);
                            if expected {
                                // see spawn_listener_thread: Windows hands
                                // the listener's non-blocking mode on
                                let _ = stream.set_nonblocking(false);
                                break stream;
                            }
                            // not the sender: drop it, keep waiting
                        }
                        Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {}
                        Err(e) => {
                            fail(format!("listening failed: {e}"));
                            return;
                        }
                    }
                    poll = backoff(poll, false);
                    match cmd_rx.recv_timeout(poll) {
                        Ok(DccCommand::Close) => {
                            f.discard();
                            return;
                        }
                        // a `DCC ACCEPT` that crossed our giving up on it:
                        // the sender starts where it agreed
                        Ok(DccCommand::Resume { offset }) => received = offset,
                        Ok(_) | Err(RecvTimeoutError::Timeout) => {}
                        Err(RecvTimeoutError::Disconnected) => return,
                    }
                }
            }
        };
        // only once connected: a sender that is gone leaves the earlier
        // part as it was, for the next offer to resume
        if let Err(e) = f.start_at(received) {
            fail(format!("disk write failed: {e}"));
            return;
        }
        let _ = s.set_nodelay(true);
        // short per-read timeout: while idle the thread wakes and
        // re-checks for a Cancel; a paused sender just loops back to the read
        let _ = s.set_read_timeout(Some(Duration::from_millis(250)));
        let _ = s.set_write_timeout(Some(Duration::from_millis(250)));
        // signal readiness with an initial 4-byte ack of where we start
        if s.write_all(&(received as u32).to_be_bytes()).is_err() {
            fail("connection lost".into());
            return;
        }
        let mut last_data = Instant::now();
        let mut buf = vec![0u8; RECV_BLOCK];
        let mut last_emit = Instant::now();
        loop {
            if event_tx.stopping() {
                return;
            }
            match cmd_rx.try_recv() {
                Ok(DccCommand::Close) => {
                    f.discard();
                    return;
                }
                // the app is gone: keep what arrived for a resume
                Err(std::sync::mpsc::TryRecvError::Disconnected) => return,
                _ => {}
            }
            if received >= size {
                if let Err(e) = f.finish() {
                    fail(format!("could not save the file: {e}"));
                    return;
                }
                let _ = event_tx.send(DccEvent::TransferDone {
                    id,
                    ok: true,
                    detail: String::new(),
                });
                waker.wake();
                return;
            }
            match s.read(&mut buf) {
                Ok(0) => {
                    fail("connection closed before the file was complete".into());
                    return;
                }
                Ok(n) => {
                    last_data = Instant::now();
                    // the sender may push a whole block past the
                    // end of the file — write only what belongs to it
                    let take = (n as u64).min(size - received) as usize;
                    if f.file.as_mut().unwrap().write_all(&buf[..take]).is_err() {
                        fail("disk write failed".into());
                        return;
                    }
                    received += take as u64;
                    // ack every read, not every 1024 bytes: a sender using
                    // smaller blocks waits for each one's ack
                    // the low 32 bits of the position in the file
                    let ack = (received as u32).to_be_bytes();
                    if s.write_all(&ack).is_err() {
                        fail("connection lost".into());
                        return;
                    }
                    if last_emit.elapsed() >= Duration::from_millis(100) || received >= size {
                        let _ = event_tx.send(DccEvent::TransferProgress {
                            id,
                            bytes: received,
                        });
                        waker.wake();
                        last_emit = Instant::now();
                    }
                }
                Err(e)
                    if e.kind() == std::io::ErrorKind::WouldBlock
                        || e.kind() == std::io::ErrorKind::TimedOut =>
                {
                    if last_data.elapsed() >= IO_TIMEOUT {
                        fail("sender stalled".into());
                        return;
                    }
                }
                Err(e) => {
                    fail(format!("connection error: {e}"));
                    return;
                }
            }
        }
    })
}

/// A download in progress. It is written to `<path>.part` and renamed to
/// `path` once complete, so a failed or cancelled transfer never leaves a
/// file that looks complete. A failed transfer, or one cut off by quitting,
/// keeps the `.part` for a later offer of the same file to resume; a
/// Cancel, or a `.part` that never got a byte, removes it.
pub(super) struct PartialDownload {
    file: Option<std::fs::File>,
    pub(super) path: String,
    part: PathBuf,
    complete: bool,
}
impl PartialDownload {
    /// Create the download's file in `dir`, under the first free name from
    /// [`dest_candidate`]. Creating it reserves the name, so two offers of
    /// the same file accepted together get two files.
    pub(super) fn create_unique(dir: &std::path::Path, filename: &str) -> std::io::Result<Self> {
        for attempt in 0..10_000 {
            let path = dest_candidate(dir, filename, attempt);
            match Self::create(&path.to_string_lossy()) {
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
                result => return result,
            }
        }
        Err(std::io::Error::new(
            std::io::ErrorKind::AlreadyExists,
            "no free file name",
        ))
    }

    /// A new download to `path`: neither it nor its `.part` may exist.
    fn create(path: &str) -> std::io::Result<Self> {
        if std::path::Path::new(path).exists() {
            return Err(std::io::ErrorKind::AlreadyExists.into());
        }
        let part = part_path(std::path::Path::new(path));
        let file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&part)?;
        Ok(Self {
            file: Some(file),
            path: path.into(),
            part,
            complete: false,
        })
    }

    /// Continue the download to `path` in the `.part` an earlier one left.
    pub(super) fn resume(path: &str) -> std::io::Result<Self> {
        let part = part_path(std::path::Path::new(path));
        let file = std::fs::OpenOptions::new().write(true).open(&part)?;
        Ok(Self {
            file: Some(file),
            path: path.into(),
            part,
            complete: false,
        })
    }

    /// Write from `offset` on, dropping anything past it.
    fn start_at(&mut self, offset: u64) -> std::io::Result<()> {
        let file = self.file.as_mut().unwrap();
        file.set_len(offset)?;
        file.seek(std::io::SeekFrom::Start(offset))?;
        Ok(())
    }

    fn finish(&mut self) -> std::io::Result<()> {
        self.file.take().unwrap().sync_all()?;
        // the name was free when reserved; never replace what took it since
        if std::path::Path::new(&self.path).exists() {
            return Err(std::io::Error::new(
                std::io::ErrorKind::AlreadyExists,
                format!("{} appeared meanwhile", self.path),
            ));
        }
        std::fs::rename(&self.part, &self.path)?;
        self.complete = true;
        Ok(())
    }

    /// Remove the `.part` whatever it holds: the user canceled.
    fn discard(mut self) {
        drop(self.file.take());
        let _ = std::fs::remove_file(&self.part);
        self.complete = true;
    }
}
impl Drop for PartialDownload {
    fn drop(&mut self) {
        drop(self.file.take());
        let empty = std::fs::metadata(&self.part).is_ok_and(|m| m.len() == 0);
        if !self.complete && empty {
            let _ = std::fs::remove_file(&self.part);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::thread;

    #[test]
    fn interrupted_receive_keeps_what_arrived_for_a_resume() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let path =
            std::env::temp_dir().join(format!("0xchat-incomplete-{}.bin", std::process::id()));
        let peer = thread::spawn(move || {
            let (mut socket, _) = listener.accept().unwrap();
            // read every ack before closing: closing with unread data sends
            // a reset, and Windows then drops "partial" before it is read
            let mut ack = [0u8; ACK_LEN];
            socket.read_exact(&mut ack).unwrap();
            socket.write_all(b"partial").unwrap();
            while u32::from_be_bytes(ack) != 7 {
                socket.read_exact(&mut ack).unwrap();
            }
        });
        let (events, rx) = EventSender::new(Waker::noop());
        let (_commands, cmd_rx) = std::sync::mpsc::channel();
        spawn_receiver_thread(
            1,
            ReceiveFrom::Connect(Ipv4Addr::LOCALHOST, port),
            PartialDownload::create(&path.to_string_lossy()).unwrap(),
            1000,
            None,
            cmd_rx,
            events.clone(),
            Waker::noop(),
        )
        .unwrap();
        assert!(matches!(
            rx.recv_timeout(Duration::from_secs(3)).unwrap(),
            DccEvent::TransferDone { ok: false, .. }
        ));
        assert!(events.wait(Duration::from_secs(2)));
        assert!(!path.exists());
        let part = part_path(&path);
        assert_eq!(std::fs::read(&part).unwrap(), b"partial");
        std::fs::remove_file(part).unwrap();
        peer.join().unwrap();
    }

    #[test]
    fn a_sender_using_small_blocks_gets_an_ack_for_each() {
        const SIZE: usize = 2000;
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let path =
            std::env::temp_dir().join(format!("0xchat-small-blocks-{}.bin", std::process::id()));
        // a stop-and-wait sender with 512-byte blocks, as some clients use
        let peer = thread::spawn(move || {
            let (mut socket, _) = listener.accept().unwrap();
            socket
                .set_read_timeout(Some(Duration::from_secs(2)))
                .unwrap();
            let mut sent = 0;
            while sent < SIZE {
                let block = 512.min(SIZE - sent);
                socket.write_all(&vec![7u8; block]).unwrap();
                sent += block;
                loop {
                    let mut ack = [0u8; ACK_LEN];
                    socket.read_exact(&mut ack).expect("an ack for every block");
                    if u32::from_be_bytes(ack) as usize == sent {
                        break;
                    }
                }
            }
        });
        let (events, rx) = EventSender::new(Waker::noop());
        let (_commands, cmd_rx) = std::sync::mpsc::channel();
        spawn_receiver_thread(
            1,
            ReceiveFrom::Connect(Ipv4Addr::LOCALHOST, port),
            PartialDownload::create(&path.to_string_lossy()).unwrap(),
            SIZE as u64,
            None,
            cmd_rx,
            events.clone(),
            Waker::noop(),
        )
        .unwrap();
        let done = loop {
            match rx.recv_timeout(Duration::from_secs(5)).unwrap() {
                DccEvent::TransferDone { ok, .. } => break ok,
                _ => continue,
            }
        };
        assert!(done);
        peer.join().unwrap();
        assert_eq!(std::fs::read(&path).unwrap().len(), SIZE);
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn acks_are_reassembled_and_widened_past_32_bits() {
        let mut acks = AckTracker::default();
        // the receiver's initial 0 moves nothing
        assert!(!acks.feed(&0u32.to_be_bytes(), 3000));
        // an ack split across two reads
        let ack = 2048u32.to_be_bytes();
        assert!(!acks.feed(&ack[..3], 3000));
        assert!(acks.feed(&ack[3..], 3000));
        assert_eq!(acks.acked, 2048);
        // stale and impossible acks are ignored
        assert!(!acks.feed(&1024u32.to_be_bytes(), 3000));
        assert!(!acks.feed(&4000u32.to_be_bytes(), 3000));
        assert_eq!(acks.acked, 2048);

        // past 4 GiB the counter wraps; read relative to what was sent
        let four_gib = 1u64 << 32;
        let mut acks = AckTracker {
            acked: four_gib - 10,
            ..Default::default()
        };
        assert!(acks.feed(&50u32.to_be_bytes(), four_gib + 100));
        assert_eq!(acks.acked, four_gib + 50);
    }

    #[test]
    fn receive_never_overwrites_an_existing_file() {
        let path = std::env::temp_dir().join(format!("0xchat-existing-{}.bin", std::process::id()));
        std::fs::write(&path, b"original").unwrap();
        assert!(PartialDownload::create(path.to_str().unwrap()).is_err());
        assert_eq!(std::fs::read(&path).unwrap(), b"original");
        std::fs::remove_file(path).unwrap();
    }
}
