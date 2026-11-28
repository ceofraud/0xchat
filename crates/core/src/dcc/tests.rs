//! DCC unit tests: the pure parsers/formatters, plus real-socket
//! rendezvous tests that drive the manager and its worker threads.

use super::{
    dest_candidate, parse_dcc_args, parse_dcc_resume, parse_ip_token, part_path, DccChat,
    DccChatState, DccDirection, DccManager, DccOfferKind, DccResume, DccTransfer,
    DccTransferStatus, ResumeVerb,
};
use crate::ids::{DccChatId, DccTransferId, SessionId};
use crate::wake::Waker;
use std::net::Ipv4Addr;
use std::time::{Duration, Instant};

/// Resolve a stable chat id back to its `Vec` position, the way `Tab::DccChat`
/// addresses chats — the one place tests translate that into `chats[..]`.
fn chat(mgr: &DccManager, id: DccChatId) -> &DccChat {
    &mgr.chats[mgr.chat_index(id).expect("chat still exists")]
}

/// Same as [`chat`], for transfers.
fn transfer(mgr: &DccManager, id: DccTransferId) -> &DccTransfer {
    mgr.transfers
        .iter()
        .find(|t| t.id == id)
        .expect("transfer still exists")
}

/// Poll `f` until it returns true or `timeout` elapses (threads work
/// asynchronously — every test below is a real-socket rendezvous).
fn wait_until(mut f: impl FnMut() -> bool, timeout: Duration) -> bool {
    let deadline = Instant::now() + timeout;
    while Instant::now() < deadline {
        if f() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    f()
}

/// Pull the `DCC …` args out of a raw CTCP offer line.
fn args_from_raw(raw: &str) -> String {
    let inner = raw
        .split(':')
        .next_back()
        .unwrap_or("")
        .trim()
        .trim_matches('\u{1}')
        .to_string();
    inner
        .strip_prefix("DCC ")
        .map(str::to_string)
        .unwrap_or(inner)
}

fn dcc_managers() -> (DccManager, DccManager) {
    (
        DccManager::with_local_ip(Waker::noop(), Ipv4Addr::LOCALHOST),
        DccManager::with_local_ip(Waker::noop(), Ipv4Addr::LOCALHOST),
    )
}

#[test]
fn parses_chat_with_dotted_quad() {
    let p = parse_dcc_args("CHAT chat 127.0.0.1 54321").unwrap();
    assert_eq!(p.kind, DccOfferKind::Chat);
    assert_eq!(p.ip, Ipv4Addr::LOCALHOST);
    assert_eq!(p.port, 54321);
}

#[test]
fn parses_chat_with_legacy_integer_ip() {
    // 2130706433 = 0x7F000001 = 127.0.0.1, big-endian octets.
    let p = parse_dcc_args("CHAT chat 2130706433 9999").unwrap();
    assert_eq!(p.ip, Ipv4Addr::LOCALHOST);
    assert_eq!(p.port, 9999);
}

#[test]
fn parses_send_with_spaces_in_filename() {
    let p = parse_dcc_args("SEND my great file.bin 10.0.0.5 5000 1234").unwrap();
    assert_eq!(
        p.kind,
        DccOfferKind::Send {
            filename: "my great file.bin".into(),
            size: 1234
        }
    );
    assert_eq!(p.ip, Ipv4Addr::new(10, 0, 0, 5));
    assert_eq!(p.port, 5000);
}

#[test]
fn parses_send_with_legacy_ip_and_big_size() {
    let p = parse_dcc_args("SEND file.bin 3232235777 7000 104857600").unwrap();
    assert_eq!(p.ip, Ipv4Addr::new(192, 168, 1, 1));
    assert_eq!(
        p.kind,
        DccOfferKind::Send {
            filename: "file.bin".into(),
            size: 104857600
        }
    );
}

#[test]
fn malformed_offers_return_none() {
    // Missing port.
    assert!(parse_dcc_args("CHAT chat 127.0.0.1").is_none());
    // Port zero.
    assert!(parse_dcc_args("CHAT chat 127.0.0.1 0").is_none());
    // Unspecified (0.0.0.0) IP.
    assert!(parse_dcc_args("CHAT chat 0.0.0.0 5000").is_none());
    // Non-numeric IP token.
    assert!(parse_dcc_args("CHAT chat notanip 5000").is_none());
    // SEND without a filename.
    assert!(parse_dcc_args("SEND 127.0.0.1 5000 100").is_none());
    // SEND with an unparsable size.
    assert!(parse_dcc_args("SEND f 127.0.0.1 5000 big").is_none());
    // Unknown subcommand.
    assert!(parse_dcc_args("SOMETHING chat 127.0.0.1 5000").is_none());
    // Empty.
    assert!(parse_dcc_args("").is_none());
}

#[test]
fn resume_and_accept_are_not_offers() {
    assert!(parse_dcc_args("RESUME file.bin 5000 1234").is_none());
    assert!(parse_dcc_args("ACCEPT file.bin 5000 1234").is_none());
}

#[test]
fn resume_and_accept_parse_port_and_position_from_the_end() {
    assert_eq!(
        parse_dcc_resume("RESUME my file.bin 5000 1234"),
        Some(DccResume {
            verb: ResumeVerb::Resume,
            filename: "my file.bin".into(),
            port: 5000,
            position: 1234,
            token: None,
        })
    );
    let accept = parse_dcc_resume("accept file.ext 5000 6000000000").unwrap();
    assert_eq!(accept.verb, ResumeVerb::Accept);
    assert_eq!(accept.position, 6_000_000_000);
    // port 0 without a token, missing fields, other verbs
    assert!(parse_dcc_resume("RESUME file.bin 0 1234").is_none());
    assert!(parse_dcc_resume("RESUME 5000 1234").is_none());
    assert!(parse_dcc_resume("SEND file.bin 5000 1234").is_none());
}

#[test]
fn ip_tokens_roundtrip() {
    for ip in [
        Ipv4Addr::new(127, 0, 0, 1),
        Ipv4Addr::new(192, 168, 1, 1),
        Ipv4Addr::new(10, 255, 0, 9),
        Ipv4Addr::new(1, 2, 3, 4),
    ] {
        assert_eq!(parse_ip_token(&ip.to_string()), Some(ip));
        let v = u32::from(ip);
        assert_eq!(parse_ip_token(&v.to_string()), Some(ip));
    }
    assert_eq!(parse_ip_token("999.1.1.1"), None);
    assert_eq!(parse_ip_token("abc"), None);
}

/// Builds a fresh `DccTransfer` with no thread/socket state, for tests
/// that only exercise `note_progress`'s pure bookkeeping.
fn sample_transfer() -> DccTransfer {
    let (tx, rx) = std::sync::mpsc::channel();
    DccTransfer {
        id: DccTransferId::new(1),
        peer: "bob".into(),
        session: SessionId::new(0),
        filename: "a.bin".into(),
        path: "a.bin".into(),
        size: 1000,
        received: 0,
        status: DccTransferStatus::Waiting,
        direction: DccDirection::Receive,
        cmd_tx: Some(tx),
        cmd_rx: Some(rx),
        listener_stop: None,
        started_at: None,
        last_sample: None,
        rate: 0.0,
    }
}

#[test]
fn note_progress_computes_a_smoothed_rate() {
    let mut t = sample_transfer();
    let t0 = Instant::now();

    // First sample establishes the baseline (no rate yet) but does promote
    // Waiting -> Active and record the start time.
    t.note_progress(t0, 100);
    assert_eq!(t.rate, 0.0);
    assert_eq!(t.received, 100);
    assert_eq!(t.status, DccTransferStatus::Active);
    assert_eq!(t.started_at, Some(t0));

    // Second sample, 0.5s later, +100 bytes -> 200 B/s.
    let t1 = t0 + Duration::from_millis(500);
    t.note_progress(t1, 200);
    assert!((t.rate - 200.0).abs() < 1.0, "rate was {}", t.rate);

    // A burst within 20ms is ignored (guards a near-zero dt).
    let t2 = t1 + Duration::from_millis(5);
    t.note_progress(t2, 900);
    assert!(
        (t.rate - 200.0).abs() < 1.0,
        "a sub-20ms burst should not move the rate, got {}",
        t.rate
    );
    // ...but the byte count itself still updates.
    assert_eq!(t.received, 900);
}

#[test]
fn note_progress_promotes_a_connecting_receive_once_bytes_arrive() {
    let mut t = sample_transfer();
    t.status = DccTransferStatus::Connecting;
    t.received = 400; // resuming from here
    let t0 = Instant::now();

    // an unanswered resume restarts from 0: still connecting
    t.note_progress(t0, 0);
    assert_eq!(t.status, DccTransferStatus::Connecting);

    t.note_progress(t0 + Duration::from_millis(100), 300);
    assert_eq!(t.status, DccTransferStatus::Active);
}

#[test]
fn clear_finished_removes_only_finished_transfers() {
    let mut mgr = DccManager::with_local_ip(Waker::noop(), Ipv4Addr::LOCALHOST);
    for (i, status) in [
        DccTransferStatus::Waiting,
        DccTransferStatus::Active,
        DccTransferStatus::Done,
        DccTransferStatus::Canceled,
        DccTransferStatus::Failed("x".into()),
    ]
    .into_iter()
    .enumerate()
    {
        // clear_finished removes by id, so rows must be distinguishable
        // (sample_transfer's fixed id won't do here).
        let mut t = sample_transfer();
        t.id = DccTransferId::new(i as u64);
        t.status = status;
        mgr.transfers.push(t);
    }

    mgr.clear_finished();

    assert_eq!(
        mgr.transfers.len(),
        2,
        "only Waiting and Active should remain"
    );
    assert!(mgr.transfers.iter().all(|t| matches!(
        t.status,
        DccTransferStatus::Waiting | DccTransferStatus::Active
    )));
}

#[test]
fn a_new_transfer_drops_the_oldest_finished_past_the_cap() {
    use super::manager::MAX_FINISHED_TRANSFERS;
    let mut mgr = DccManager::with_local_ip(Waker::noop(), Ipv4Addr::LOCALHOST);
    // one still running, at the very start, then a full list of finished
    let mut running = sample_transfer();
    running.id = DccTransferId::new(0);
    running.status = DccTransferStatus::Active;
    mgr.transfers.push(running);
    for i in 1..=MAX_FINISHED_TRANSFERS as u64 {
        let mut t = sample_transfer();
        t.id = DccTransferId::new(i);
        t.status = if i % 2 == 0 {
            DccTransferStatus::Done
        } else {
            DccTransferStatus::Failed("x".into())
        };
        mgr.transfers.push(t);
    }

    mgr.prune_finished();

    let ids: Vec<u64> = mgr.transfers.iter().map(|t| t.id.get()).collect();
    assert_eq!(ids.len(), MAX_FINISHED_TRANSFERS);
    assert_eq!(ids[0], 0, "a running transfer is never dropped");
    assert_eq!(ids[1], 2, "the oldest finished one goes first");

    // below the cap, nothing is dropped
    mgr.prune_finished();
    assert_eq!(mgr.transfers.len(), MAX_FINISHED_TRANSFERS);
}

#[test]
fn dest_candidates_number_the_stem() {
    let dir = std::path::Path::new("/dl");
    assert_eq!(dest_candidate(dir, "file.bin", 0), dir.join("file.bin"));
    assert_eq!(dest_candidate(dir, "file.bin", 1), dir.join("file (1).bin"));
    assert_eq!(dest_candidate(dir, "README", 2), dir.join("README (2)"));
}

#[test]
fn same_named_offers_accepted_together_get_distinct_files() {
    let dir = std::env::temp_dir().join(format!(
        "0xchat_dcc_uniq_{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .subsec_nanos()
    ));
    let mut b = DccManager::with_local_ip(Waker::noop(), Ipv4Addr::LOCALHOST);
    b.download_dir = dir.clone();
    // A sender that holds both connections until both names are taken. A
    // refused port instead let the first worker fail and free "file.bin"
    // before the second offer was accepted.
    let sender = std::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    sender.set_nonblocking(true).unwrap();
    let port = sender.local_addr().unwrap().port();
    for _ in 0..2 {
        b.handle_dcc_ctcp(
            SessionId::new(0),
            "bot",
            &format!("SEND file.bin 2130706433 {port} 100"),
        );
    }
    let first = b.pending_offers[0].id;
    let second = b.pending_offers[1].id;
    let t1 = b.accept_send_offer(first).unwrap().0;
    let t2 = b.accept_send_offer(second).unwrap().0;
    assert_eq!(
        transfer(&b, t1).path,
        dir.join("file.bin").to_string_lossy()
    );
    assert_eq!(
        transfer(&b, t2).path,
        dir.join("file (1).bin").to_string_lossy()
    );
    // the sender hangs up on both (EOF, or a reset over their unread acks):
    // they fail on that, not on creating the file, and leave nothing behind
    let mut peers = Vec::new();
    assert!(
        wait_until(
            || {
                if let Ok((peer, _)) = sender.accept() {
                    peers.push(peer);
                }
                peers.len() == 2
            },
            Duration::from_secs(10),
        ),
        "both workers should connect"
    );
    drop(peers);
    let failed = wait_until(
        || {
            b.drain();
            [t1, t2].iter().all(|&t| {
                matches!(&transfer(&b, t).status,
                    DccTransferStatus::Failed(d) if !d.contains("cannot create file"))
            })
        },
        Duration::from_secs(10),
    );
    assert!(
        failed,
        "{:?} / {:?}",
        transfer(&b, t1).status,
        transfer(&b, t2).status
    );
    assert!(wait_until(
        || std::fs::read_dir(&dir).unwrap().next().is_none(),
        Duration::from_secs(5)
    ));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn chat_end_to_end_both_directions() {
    let (mut a, mut b) = dcc_managers();
    // A offers a chat to bob.
    let (a_chat, ctc) = a.offer_chat(SessionId::new(0), "bob").expect("offer chat");
    assert_eq!(chat(&a, a_chat).state, DccChatState::Waiting);

    // B receives the offer over IRC and accepts.
    let desc = b
        .handle_dcc_ctcp(SessionId::new(0), "alice", &args_from_raw(&ctc.raw))
        .line;
    assert!(desc.contains("chat offer"), "desc: {desc}");
    assert_eq!(b.pending_offers.len(), 1);
    let offer_id = b.pending_offers[0].id;
    let (b_chat, rev_ctc) = b.accept_chat_offer(offer_id).expect("accept chat");
    assert!(rev_ctc.raw.contains("DCC CHAT chat 2130706433 "));

    // A receives B's reverse offer and connects back.
    let desc = a
        .handle_dcc_ctcp(SessionId::new(0), "bob", &args_from_raw(&rev_ctc.raw))
        .line;
    assert!(desc.contains("reverse"), "desc: {desc}");

    // Two connections: each side reads what the other initiated, writes its own.
    let open = wait_until(
        || {
            a.drain();
            b.drain();
            chat(&a, a_chat).state == DccChatState::Open
                && chat(&b, b_chat).state == DccChatState::Open
        },
        Duration::from_secs(10),
    );
    assert!(
        open,
        "chats never opened: a={:?} b={:?}",
        chat(&a, a_chat).state,
        chat(&b, b_chat).state
    );

    // A → B.
    assert!(a.send_chat_line(a_chat, "hello from alice"));
    let got = wait_until(
        || {
            a.drain();
            b.drain();
            chat(&b, b_chat)
                .transcript
                .iter_text()
                .any(|l| l.contains("hello from alice"))
        },
        Duration::from_secs(10),
    );
    assert!(
        got,
        "b never received A's line: {:?}",
        chat(&b, b_chat).transcript
    );

    // B → A.
    assert!(b.send_chat_line(b_chat, "hi alice"));
    let got = wait_until(
        || {
            a.drain();
            b.drain();
            chat(&a, a_chat)
                .transcript
                .iter_text()
                .any(|l| l.contains("hi alice"))
        },
        Duration::from_secs(10),
    );
    assert!(
        got,
        "a never received B's line: {:?}",
        chat(&a, a_chat).transcript
    );
    // both connections came up, but each side says "connected" once
    for c in [chat(&a, a_chat), chat(&b, b_chat)] {
        let connected = c
            .transcript
            .iter_text()
            .filter(|l| l.contains("DCC chat connected"))
            .count();
        assert_eq!(connected, 1, "{:?}", c.transcript);
    }
}

#[test]
fn chat_closes_when_peer_disconnects() {
    use std::io::{Read, Write};
    let (mut a, _b) = dcc_managers();
    let (a_chat, ctc) = a.offer_chat(SessionId::new(0), "bob").unwrap();
    // Dial the advertised listener directly: the single full-duplex fallback
    // path, no reverse offer.
    let ip = parse_ip_token(args_from_raw(&ctc.raw).split(' ').nth(2).unwrap()).unwrap();
    let port: u16 = args_from_raw(&ctc.raw)
        .split(' ')
        .nth(3)
        .unwrap()
        .parse()
        .unwrap();
    let mut peer = std::net::TcpStream::connect((ip, port)).unwrap();
    let open = wait_until(
        || {
            a.drain();
            chat(&a, a_chat).state == DccChatState::Open
        },
        Duration::from_secs(10),
    );
    assert!(open, "chat never opened");

    // Full-duplex fallback: lines from the peer-initiated connection reach us.
    peer.write_all(b"ping over the fallback\r\n").unwrap();
    let got = wait_until(
        || {
            a.drain();
            chat(&a, a_chat)
                .transcript
                .iter_text()
                .any(|l| l.contains("ping over the fallback"))
        },
        Duration::from_secs(10),
    );
    assert!(
        got,
        "fallback read failed: {:?}",
        chat(&a, a_chat).transcript
    );

    // And our lines go out on that same connection.
    assert!(a.send_chat_line(a_chat, "outbound fallback"));
    peer.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    let mut buf = [0u8; 256];
    let n = peer.read(&mut buf).unwrap_or(0);
    assert!(String::from_utf8_lossy(&buf[..n]).contains("outbound fallback"));

    // Peer hangs up → chat closes.
    drop(peer);
    let closed = wait_until(
        || {
            a.drain();
            chat(&a, a_chat).state == DccChatState::Closed
        },
        Duration::from_secs(10),
    );
    assert!(closed, "chat never closed");
    assert!(
        chat(&a, a_chat)
            .transcript
            .iter_text()
            .any(|l| l.contains("DCC chat closed")),
        "no close line: {:?}",
        chat(&a, a_chat).transcript
    );
}

#[test]
fn send_end_to_end_receives_file() {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .subsec_nanos();
    let src = std::env::temp_dir().join(format!("0xchat_dcc_src_{nanos}.bin"));
    let content: Vec<u8> = (0..2500u32).map(|i| (i % 251) as u8).collect();
    std::fs::write(&src, &content).unwrap();

    let (mut a, mut b) = dcc_managers();
    let dst_dir = std::env::temp_dir().join(format!("0xchat_dcc_dst_{nanos}"));
    b.download_dir = dst_dir.clone();
    // Exercises "Keep a record of downloaded files" so this transfer also
    // proves completion lands in the download-history store, not just the log.
    b.track_downloads = true;

    // A offers the file.
    let (a_tf, ctc) = a
        .offer_send(SessionId::new(0), "bob", src.to_str().unwrap())
        .expect("offer send");
    assert_eq!(transfer(&a, a_tf).status, DccTransferStatus::Waiting);
    assert_eq!(transfer(&a, a_tf).direction, DccDirection::Send);

    // B receives the offer and accepts.
    let desc = b
        .handle_dcc_ctcp(SessionId::new(0), "alice", &args_from_raw(&ctc.raw))
        .line;
    assert!(desc.contains("send offer"), "desc: {desc}");
    assert_eq!(b.pending_offers.len(), 1);
    let offer_id = b.pending_offers[0].id;
    let b_tf = b.accept_send_offer(offer_id).expect("accept send").0;
    assert_eq!(transfer(&b, b_tf).direction, DccDirection::Receive);

    // Sender finishes when the last ack is in, receiver when fully written;
    // capture drain events as they come so the completion line can be checked.
    let mut seen: Vec<super::DccAppEvent> = Vec::new();
    let done = wait_until(
        || {
            seen.extend(a.drain());
            seen.extend(b.drain());
            transfer(&a, a_tf).status == DccTransferStatus::Done
                && transfer(&b, b_tf).status == DccTransferStatus::Done
        },
        Duration::from_secs(30),
    );
    assert!(
        done,
        "transfer never finished: a={:?} b={:?}",
        transfer(&a, a_tf).status,
        transfer(&b, b_tf).status
    );
    assert_eq!(transfer(&a, a_tf).received, content.len() as u64);
    assert_eq!(transfer(&b, b_tf).received, content.len() as u64);

    // The received file matches byte-for-byte.
    let saved = dst_dir.join("0xchat_dcc_src_".to_string() + &nanos.to_string() + ".bin");
    assert_eq!(std::fs::read(&saved).unwrap(), content);

    // The receiver's completion line names the file it saved.
    let log_line = seen
        .iter()
        .find_map(|ev| match ev {
            super::DccAppEvent::TransferDone { text, .. } if text.contains("receive from") => {
                Some(text.clone())
            }
            _ => None,
        })
        .expect("a TransferDone event");
    assert!(log_line.contains("complete"), "line: {log_line}");
    assert!(log_line.contains("saved to"), "line: {log_line}");

    // A later request for the same pack should be recognized as a duplicate.
    let filename = saved.file_name().unwrap().to_str().unwrap();
    assert!(b.download_history.contains(filename));
    // The sender never received anything — its own store stays empty.
    assert!(!a.download_history.contains(filename));

    let _ = std::fs::remove_file(&src);
    let _ = std::fs::remove_dir_all(&dst_dir);
}

#[test]
fn canceling_receive_removes_partial_file() {
    use std::io::Write;
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .subsec_nanos();
    // a sender that delivers a little and then stalls, so the transfer is
    // certainly still running when Cancel lands
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let (hang_up, hung_up) = std::sync::mpsc::channel::<()>();
    let sender = std::thread::spawn(move || {
        let (mut socket, _) = listener.accept().unwrap();
        // two writes past the receiver's 100 ms progress throttle, so the
        // second one is reported
        socket.write_all(&[0xab; 4096]).unwrap();
        std::thread::sleep(Duration::from_millis(150));
        socket.write_all(&[0xab; 4096]).unwrap();
        let _ = hung_up.recv_timeout(Duration::from_secs(10));
    });

    let mut b = DccManager::with_local_ip(Waker::noop(), Ipv4Addr::LOCALHOST);
    let dst_dir = std::env::temp_dir().join(format!("0xchat_dcc_cancel_dst_{nanos}"));
    b.download_dir = dst_dir.clone();
    b.handle_dcc_ctcp(
        SessionId::new(0),
        "alice",
        &format!("SEND big.bin 127.0.0.1 {port} 5242880"),
    );
    let offer_id = b.pending_offers[0].id;
    let b_tf = b.accept_send_offer(offer_id).unwrap().0;
    let dest = part_path(std::path::Path::new(&transfer(&b, b_tf).path));

    assert!(wait_until(
        || {
            b.drain();
            transfer(&b, b_tf).received > 0
        },
        Duration::from_secs(10),
    ));
    b.cancel_transfer(b_tf);
    assert_eq!(transfer(&b, b_tf).status, DccTransferStatus::Canceled);
    let removed = wait_until(
        || {
            b.drain();
            !dest.exists()
        },
        Duration::from_secs(10),
    );
    assert!(removed, "partial file was not removed: {dest:?}");

    let _ = hang_up.send(());
    sender.join().unwrap();
    let _ = std::fs::remove_dir_all(&dst_dir);
}

/// A manager whose offer listeners expire after 100 ms instead of 5 minutes.
fn short_timeout_manager() -> DccManager {
    let mut m = DccManager::with_local_ip(Waker::noop(), Ipv4Addr::LOCALHOST);
    m.listen_timeout = Duration::from_millis(100);
    m
}

/// Offers carry the address as one decimal number, the classic DCC form.
/// mIRC and HexChat read it with `strtoul`, so a dotted quad would reach
/// them as 0.0.0.192 for 192.168.1.10.
#[test]
fn offers_advertise_the_address_as_one_number() {
    let lan = Ipv4Addr::new(192, 168, 1, 10);
    let mut m = DccManager::with_local_ip(Waker::noop(), lan);
    let (_, ctc) = m.offer_chat(SessionId::new(0), "bob").unwrap();
    assert!(ctc.raw.contains("DCC CHAT chat 3232235786 "), "{}", ctc.raw);

    let src = std::env::temp_dir().join(format!("0xchat_dcc_addr_{}.bin", std::process::id()));
    std::fs::write(&src, b"twelve bytes").unwrap();
    let (_, ctc) = m
        .offer_send(SessionId::new(0), "bob", src.to_str().unwrap())
        .unwrap();
    let _ = std::fs::remove_file(&src);
    assert!(
        ctc.raw.contains("DCC SEND 0xchat_dcc_addr_") && ctc.raw.contains(" 3232235786 "),
        "{}",
        ctc.raw
    );
    assert!(!ctc.raw.contains("192.168"), "{}", ctc.raw);
}

#[test]
fn unanswered_send_offer_expires() {
    let src = std::env::temp_dir().join(format!("0xchat_dcc_expire_{}.bin", std::process::id()));
    std::fs::write(&src, b"never sent").unwrap();
    let mut a = short_timeout_manager();
    let (tf, _ctc) = a
        .offer_send(SessionId::new(0), "bob", src.to_str().unwrap())
        .unwrap();

    let failed = wait_until(
        || {
            a.drain();
            matches!(&transfer(&a, tf).status,
                DccTransferStatus::Failed(d) if d.contains("offer expired"))
        },
        Duration::from_secs(10),
    );
    assert!(failed, "offer never expired: {:?}", transfer(&a, tf).status);
    let _ = std::fs::remove_file(&src);
}

#[test]
fn unanswered_chat_offer_expires() {
    let mut a = short_timeout_manager();
    let (id, _ctc) = a.offer_chat(SessionId::new(0), "bob").unwrap();

    let closed = wait_until(
        || {
            a.drain();
            chat(&a, id).state == DccChatState::Closed
        },
        Duration::from_secs(10),
    );
    assert!(closed, "chat never expired: {:?}", chat(&a, id).state);
    assert!(chat(&a, id)
        .transcript
        .iter_text()
        .any(|l| l.contains("offer expired")));
}

#[test]
fn listener_expiry_leaves_an_open_chat_open() {
    // B accepts A's offer and connects out, so B's chat opens over its own
    // outbound connection. A never dials B's reverse listener, which then
    // expires; that must not close the chat.
    let mut a = DccManager::with_local_ip(Waker::noop(), Ipv4Addr::LOCALHOST);
    let mut b = DccManager::with_local_ip(Waker::noop(), Ipv4Addr::LOCALHOST);
    // short, but long enough that the loopback connect always wins the race
    b.listen_timeout = Duration::from_secs(1);
    let (_a_chat, ctc) = a.offer_chat(SessionId::new(0), "bob").unwrap();
    b.handle_dcc_ctcp(SessionId::new(0), "alice", &args_from_raw(&ctc.raw));
    let offer_id = b.pending_offers[0].id;
    let (b_chat, _rev_ctc) = b.accept_chat_offer(offer_id).unwrap();

    let open = wait_until(
        || {
            a.drain();
            b.drain();
            chat(&b, b_chat).state == DccChatState::Open
        },
        Duration::from_secs(10),
    );
    assert!(open, "B never connected out");
    let expired = wait_until(
        || {
            a.drain();
            b.drain();
            chat(&b, b_chat).listener_stop.is_none()
        },
        Duration::from_secs(10),
    );
    assert!(expired, "B's reverse listener never expired");
    assert_eq!(chat(&b, b_chat).state, DccChatState::Open);

    // Still usable after the expiry.
    assert!(b.send_chat_line(b_chat, "still here"));
}

#[test]
fn offer_capacity_does_not_block_existing_chat_handshake_or_cross_sessions() {
    let mut manager = DccManager::with_local_ip(Waker::noop(), std::net::Ipv4Addr::LOCALHOST);
    manager.offer_chat(SessionId::new(1), "peer").unwrap();
    for i in 0..256 {
        manager.handle_dcc_ctcp(
            SessionId::new(1),
            &format!("bot{i}"),
            "SEND file.bin 2130706433 1 100",
        );
    }
    assert_eq!(manager.pending_offers.len(), 256);
    let wrong_session = manager
        .handle_dcc_ctcp(SessionId::new(2), "peer", "CHAT chat 2130706433 1")
        .line;
    assert!(wrong_session.contains("limit"));
    assert!(!manager.chats[0].got_reverse);
    let reply = manager
        .handle_dcc_ctcp(SessionId::new(1), "peer", "CHAT chat 2130706433 1")
        .line;
    assert!(reply.contains("reverse connection"));
    assert!(manager.chats[0].got_reverse);
    assert_eq!(manager.pending_offers.len(), 256);
}

#[test]
#[ignore = "simultaneous loopback transfer workload; run in release mode"]
fn performance_simultaneous_transfers() {
    let dir = std::env::temp_dir().join(format!("0xchat-transfer-perf-{}", std::process::id()));
    std::fs::create_dir(&dir).unwrap();
    let content: Vec<u8> = (0..8 * 1024 * 1024).map(|i| (i % 251) as u8).collect();
    let (mut a, mut b) = dcc_managers();
    b.download_dir = dir.join("received");
    let mut ids = Vec::new();
    for i in 0..8 {
        let src = dir.join(format!("file{i}.bin"));
        std::fs::write(&src, &content).unwrap();
    }
    let start = Instant::now();
    for i in 0..8 {
        let src = dir.join(format!("file{i}.bin"));
        let (sender, ctc) = a
            .offer_send(SessionId::new(0), "bob", src.to_str().unwrap())
            .unwrap();
        b.handle_dcc_ctcp(SessionId::new(0), "alice", &args_from_raw(&ctc.raw));
        let receiver = b
            .accept_send_offer(b.pending_offers.last().unwrap().id)
            .unwrap()
            .0;
        ids.push((sender, receiver));
    }
    assert!(
        wait_until(
            || {
                a.drain();
                b.drain();
                ids.iter().all(|&(sender, receiver)| {
                    transfer(&a, sender).status == DccTransferStatus::Done
                        && transfer(&b, receiver).status == DccTransferStatus::Done
                })
            },
            Duration::from_secs(60)
        ),
        "simultaneous transfers failed: {:?} {:?}",
        a.transfers.iter().map(|t| &t.status).collect::<Vec<_>>(),
        b.transfers.iter().map(|t| &t.status).collect::<Vec<_>>()
    );
    let elapsed = start.elapsed();
    for i in 0..8 {
        assert_eq!(
            std::fs::read(b.download_dir.join(format!("file{i}.bin"))).unwrap(),
            content
        );
    }
    eprintln!(
        "8 x 8 MiB loopback transfers: {:?}, {:.1} MiB/s aggregate",
        elapsed,
        64.0 / elapsed.as_secs_f64()
    );
    drop((a, b));
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn dcc_address_and_port_settings_parse() {
    use super::{is_non_public, parse_dcc_address, parse_port_range, InvalidSetting};
    assert!(is_non_public(Ipv4Addr::new(192, 168, 1, 5)));
    assert!(
        is_non_public(Ipv4Addr::new(100, 64, 0, 1)),
        "carrier-grade NAT"
    );
    assert!(!is_non_public(Ipv4Addr::new(100, 128, 0, 1)));
    assert!(!is_non_public(Ipv4Addr::new(1, 2, 3, 4)));

    assert_eq!(parse_dcc_address(" "), Ok(None));
    assert_eq!(
        parse_dcc_address("1.2.3.4"),
        Ok(Some(Ipv4Addr::new(1, 2, 3, 4)))
    );
    assert_eq!(parse_dcc_address("home.example.net"), Err(InvalidSetting));

    assert_eq!(parse_port_range(""), Ok(None));
    assert_eq!(parse_port_range("5000"), Ok(Some(5000..=5000)));
    assert_eq!(parse_port_range("5000 - 5010"), Ok(Some(5000..=5010)));
    assert_eq!(parse_port_range("5010-5000"), Err(InvalidSetting));
    assert_eq!(parse_port_range("0"), Err(InvalidSetting));
    assert_eq!(parse_port_range("many"), Err(InvalidSetting));
}

#[test]
fn offers_advertise_the_setting_then_the_servers_view_then_the_local_address() {
    use super::AdvertisedFrom;
    let lan = Ipv4Addr::new(192, 168, 1, 5);
    let mut m = DccManager::with_local_ip(Waker::noop(), lan);
    assert_eq!(m.advertised_ip(), (lan, AdvertisedFrom::Local));
    assert!(m.wants_public_ip());

    // a cloak or a LAN address from the server teaches nothing
    m.learn_public_host("user/alice");
    m.learn_public_host("10.0.0.7");
    assert_eq!(m.advertised_ip(), (lan, AdvertisedFrom::Local));

    let public = Ipv4Addr::new(1, 2, 3, 4);
    m.learn_public_host("1.2.3.4");
    assert_eq!(m.advertised_ip(), (public, AdvertisedFrom::Server));
    let (_, ctc) = m.offer_chat(SessionId::new(0), "bob").unwrap();
    assert!(ctc.raw.contains("DCC CHAT chat 16909060 "), "{}", ctc.raw);

    m.address_setting = "5.6.7.8".into();
    assert_eq!(
        m.advertised_ip(),
        (Ipv4Addr::new(5, 6, 7, 8), AdvertisedFrom::Setting)
    );
    assert!(!m.wants_public_ip());

    // a machine with a public address of its own needs none of this
    let mut direct = DccManager::with_local_ip(Waker::noop(), public);
    direct.learn_public_host("9.9.9.9");
    assert_eq!(direct.advertised_ip(), (public, AdvertisedFrom::Local));
    assert!(!direct.wants_public_ip());
}

#[test]
fn listeners_bind_inside_the_port_setting() {
    // a port that was free a moment ago
    let port = std::net::TcpListener::bind("0.0.0.0:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let mut m = DccManager::with_local_ip(Waker::noop(), Ipv4Addr::LOCALHOST);
    m.port_setting = format!("{port}-{port}");
    let (_, ctc) = m.offer_chat(SessionId::new(0), "bob").unwrap();
    assert!(
        ctc.raw.ends_with(&format!(" {port}\u{1}\r\n")),
        "{}",
        ctc.raw
    );
    // the only port in the range is taken now: no second listener
    assert!(m.offer_chat(SessionId::new(0), "carol").is_none());
}

#[test]
fn a_peer_cannot_take_every_pending_offer_slot() {
    let mut mgr = DccManager::with_local_ip(Waker::noop(), Ipv4Addr::LOCALHOST);
    let session = SessionId::new(0);
    for i in 0..50 {
        mgr.handle_dcc_ctcp(session, "flood", &format!("SEND f{i}.bin 1.2.3.4 5000 10"));
    }
    assert_eq!(
        mgr.pending_offers.len(),
        super::manager::MAX_PENDING_OFFERS_PER_PEER
    );
    // nick case doesn't get around it
    let refused = mgr
        .handle_dcc_ctcp(session, "FLOOD", "CHAT chat 1.2.3.4 5000")
        .line;
    assert!(refused.contains("rejected"), "{refused}");
    // and everyone else still gets through
    mgr.handle_dcc_ctcp(session, "alice", "SEND a.bin 1.2.3.4 5000 10");
    assert!(mgr.pending_offers.iter().any(|o| o.peer == "alice"));
}

#[test]
fn a_dcc_chat_peer_cannot_write_lines_that_pass_for_ours() {
    use crate::transcript::MessageKind;
    use std::io::Write;
    let (mut a, _b) = dcc_managers();
    let (a_chat, ctc) = a.offer_chat(SessionId::new(0), "bob").unwrap();
    let ip = parse_ip_token(args_from_raw(&ctc.raw).split(' ').nth(2).unwrap()).unwrap();
    let port: u16 = args_from_raw(&ctc.raw)
        .split(' ')
        .nth(3)
        .unwrap()
        .parse()
        .unwrap();
    let mut peer = std::net::TcpStream::connect((ip, port)).unwrap();
    peer.write_all(b"*** DCC chat closed\r\n\x01ACTION waves\x01\r\n")
        .unwrap();
    let got = wait_until(
        || {
            a.drain();
            chat(&a, a_chat).transcript.iter().count() >= 4
        },
        Duration::from_secs(10),
    );
    assert!(
        got,
        "lines never arrived: {:?}",
        chat(&a, a_chat).transcript
    );
    let lines: Vec<_> = chat(&a, a_chat).transcript.iter().collect();
    let spoof = lines[lines.len() - 2];
    assert_eq!(spoof.kind, MessageKind::Chat);
    assert_eq!(spoof.source.as_deref(), Some("bob"));
    assert_eq!(&*spoof.body, "*** DCC chat closed");
    let action = lines[lines.len() - 1];
    assert_eq!(action.kind, MessageKind::Action);
    assert_eq!(&*action.body, "waves");
}

/// A download directory of its own for one test.
fn temp_dir(name: &str) -> std::path::PathBuf {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .subsec_nanos();
    let dir = std::env::temp_dir().join(format!("0xchat_dcc_{name}_{nanos}"));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn an_unfinished_download_resumes_where_it_stopped() {
    let dir = temp_dir("resume");
    let src = dir.join("src").join("pack.bin");
    std::fs::create_dir_all(src.parent().unwrap()).unwrap();
    let content: Vec<u8> = (0..300_000u32).map(|i| (i % 251) as u8).collect();
    std::fs::write(&src, &content).unwrap();
    let (mut a, mut b) = dcc_managers();
    b.download_dir = dir.join("dst");
    std::fs::create_dir_all(&b.download_dir).unwrap();
    // what an earlier attempt left: marked so the result shows it was kept
    // rather than downloaded again
    let part = part_path(&b.download_dir.join("pack.bin"));
    std::fs::write(&part, vec![0xee; 1000]).unwrap();

    let (a_tf, offer) = a
        .offer_send(SessionId::new(0), "bob", src.to_str().unwrap())
        .unwrap();
    b.handle_dcc_ctcp(SessionId::new(0), "alice", &args_from_raw(&offer.raw));
    let (b_tf, request) = b.accept_send_offer(b.pending_offers[0].id).unwrap();
    let request = request.expect("a resume request");
    let port = offer.raw.split(' ').nth_back(1).unwrap();
    assert_eq!(
        request.raw,
        format!("PRIVMSG alice :\u{1}DCC RESUME pack.bin {port} 1000\u{1}\r\n")
    );
    assert_eq!(transfer(&b, b_tf).received, 1000);

    let answer = a.handle_dcc_ctcp(SessionId::new(0), "bob", &args_from_raw(&request.raw));
    assert!(answer.line.contains("resumes at"), "{}", answer.line);
    let accept = answer.reply.expect("an ACCEPT");
    assert_eq!(
        accept,
        format!("PRIVMSG bob :\u{1}DCC ACCEPT pack.bin {port} 1000\u{1}\r\n")
    );
    let resumed = b.handle_dcc_ctcp(SessionId::new(0), "alice", &args_from_raw(&accept));
    assert!(resumed.line.contains("resumes at"), "{}", resumed.line);

    let done = wait_until(
        || {
            a.drain();
            b.drain();
            transfer(&a, a_tf).status == DccTransferStatus::Done
                && transfer(&b, b_tf).status == DccTransferStatus::Done
        },
        Duration::from_secs(30),
    );
    assert!(
        done,
        "a={:?} b={:?}",
        transfer(&a, a_tf).status,
        transfer(&b, b_tf).status
    );
    let mut expected = vec![0xee; 1000];
    expected.extend_from_slice(&content[1000..]);
    assert_eq!(std::fs::read(&transfer(&b, b_tf).path).unwrap(), expected);
    assert!(!part.exists());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_sender_that_never_accepts_gets_the_file_downloaded_whole() {
    use std::io::{Read, Write};
    let dir = temp_dir("resume_ignored");
    let content: Vec<u8> = (0..5000u32).map(|i| (i % 7) as u8).collect();
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let sent = content.clone();
    let sender = std::thread::spawn(move || {
        let (mut socket, _) = listener.accept().unwrap();
        let mut ack = [0u8; 4];
        socket.read_exact(&mut ack).unwrap();
        // a client without resume: always the whole file
        socket.write_all(&sent).unwrap();
        let mut rest = Vec::new();
        let _ = socket.read_to_end(&mut rest);
    });
    let mut b = DccManager::with_local_ip(Waker::noop(), Ipv4Addr::LOCALHOST);
    b.download_dir = dir.clone();
    b.resume_timeout = Duration::from_millis(200);
    std::fs::write(part_path(&dir.join("f.bin")), [0xee; 100]).unwrap();
    b.handle_dcc_ctcp(
        SessionId::new(0),
        "bot",
        &format!("SEND f.bin 127.0.0.1 {port} {}", content.len()),
    );
    let (b_tf, request) = b.accept_send_offer(b.pending_offers[0].id).unwrap();
    assert!(request.is_some());
    assert!(wait_until(
        || {
            b.drain();
            transfer(&b, b_tf).status == DccTransferStatus::Done
        },
        Duration::from_secs(10),
    ));
    assert_eq!(std::fs::read(dir.join("f.bin")).unwrap(), content);
    sender.join().unwrap();
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn resume_handshakes_only_match_the_peer_and_port_of_a_transfer() {
    let dir = temp_dir("resume_match");
    let src = dir.join("f.bin");
    std::fs::write(&src, [1u8; 100]).unwrap();
    let mut a = DccManager::with_local_ip(Waker::noop(), Ipv4Addr::LOCALHOST);
    let (a_tf, offer) = a
        .offer_send(SessionId::new(0), "bob", src.to_str().unwrap())
        .unwrap();
    let port: u16 = offer.raw.split(' ').nth_back(1).unwrap().parse().unwrap();
    let session = SessionId::new(0);
    for (peer, args) in [
        ("mallory", format!("RESUME f.bin {port} 50")),
        (
            "bob",
            format!("RESUME f.bin {} 50", port.wrapping_add(1).max(1)),
        ),
        // no transfer of ours waits on this
        ("bob", format!("ACCEPT f.bin {port} 50")),
    ] {
        let out = a.handle_dcc_ctcp(session, peer, &args);
        assert!(out.reply.is_none(), "{peer} {args}");
        assert!(out.line.contains("matches no transfer"), "{}", out.line);
    }
    // a start at or past the end is refused
    let out = a.handle_dcc_ctcp(session, "BOB", &format!("RESUME f.bin {port} 100"));
    assert!(out.reply.is_none());
    assert!(out.line.contains("refused"), "{}", out.line);
    assert_eq!(transfer(&a, a_tf).received, 0);
    // a filename with spaces is answered as sent
    let out = a.handle_dcc_ctcp(session, "BOB", &format!("RESUME file.ext {port} 40"));
    assert!(out
        .reply
        .unwrap()
        .contains(&format!("DCC ACCEPT file.ext {port} 40")));
    assert_eq!(transfer(&a, a_tf).received, 40);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_download_in_progress_is_not_resumed_by_a_second_offer() {
    let dir = temp_dir("resume_busy");
    // a sender that accepts and stays silent, so the first download runs
    let sender = std::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let port = sender.local_addr().unwrap().port();
    let mut b = DccManager::with_local_ip(Waker::noop(), Ipv4Addr::LOCALHOST);
    b.download_dir = dir.clone();
    std::fs::write(part_path(&dir.join("f.bin")), [0xee; 10]).unwrap();
    for _ in 0..2 {
        b.handle_dcc_ctcp(
            SessionId::new(0),
            "bot",
            &format!("SEND f.bin 127.0.0.1 {port} 100"),
        );
    }
    let (first, first_request) = b.accept_send_offer(b.pending_offers[0].id).unwrap();
    let (second, second_request) = b.accept_send_offer(b.pending_offers[0].id).unwrap();
    assert!(first_request.is_some());
    assert!(second_request.is_none());
    assert_eq!(
        transfer(&b, first).path,
        dir.join("f.bin").to_string_lossy()
    );
    assert_eq!(
        transfer(&b, second).path,
        dir.join("f (1).bin").to_string_lossy()
    );
    b.cancel_transfer(first);
    b.cancel_transfer(second);
    drop(sender);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn an_unreachable_sender_leaves_the_earlier_part_as_it_was() {
    let dir = temp_dir("resume_unreachable");
    // a port nobody listens on
    let port = std::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let mut b = DccManager::with_local_ip(Waker::noop(), Ipv4Addr::LOCALHOST);
    b.download_dir = dir.clone();
    b.resume_timeout = Duration::from_millis(100);
    let part = part_path(&dir.join("f.bin"));
    std::fs::write(&part, [0xee; 10]).unwrap();
    b.handle_dcc_ctcp(
        SessionId::new(0),
        "bot",
        &format!("SEND f.bin 127.0.0.1 {port} 100"),
    );
    let (b_tf, _) = b.accept_send_offer(b.pending_offers[0].id).unwrap();
    assert!(wait_until(
        || {
            b.drain();
            matches!(transfer(&b, b_tf).status, DccTransferStatus::Failed(_))
        },
        Duration::from_secs(10),
    ));
    assert_eq!(std::fs::read(&part).unwrap(), [0xee; 10]);
    let _ = std::fs::remove_dir_all(&dir);
}

// ---- passive (reverse) DCC SEND ----

#[test]
fn passive_send_offers_parse_with_their_token() {
    let p = parse_dcc_args("SEND pack.bin 3232235777 0 5000 77").unwrap();
    assert_eq!(p.port, 0);
    assert_eq!(p.token.as_deref(), Some("77"));
    assert_eq!(p.ip, Ipv4Addr::new(192, 168, 1, 1));
    assert_eq!(
        p.kind,
        DccOfferKind::Send {
            filename: "pack.bin".into(),
            size: 5000
        }
    );
    // a quoted name with spaces, as HexChat sends it
    let p = parse_dcc_args("SEND \"my show 01.mkv\" 0 0 123 9").unwrap();
    assert_eq!(p.token.as_deref(), Some("9"));
    assert!(
        matches!(p.kind, DccOfferKind::Send { ref filename, .. } if filename == "my show 01.mkv")
    );
    // active offers carry no token, quoted names lose their quotes too
    let p = parse_dcc_args("SEND \"a b.bin\" 127.0.0.1 5000 10").unwrap();
    assert_eq!(p.token, None);
    assert!(matches!(p.kind, DccOfferKind::Send { ref filename, .. } if filename == "a b.bin"));
    // port 0 without a usable token is still refused
    assert!(parse_dcc_args("SEND pack.bin 3232235777 0 5000").is_none());
    assert!(parse_dcc_args("SEND pack.bin 3232235777 0 5000 a\u{1}b").is_none());
}

#[test]
fn passive_resume_and_accept_parse_their_token() {
    let r = parse_dcc_resume("ACCEPT file.ext 0 1000 42").unwrap();
    assert_eq!(r.verb, ResumeVerb::Accept);
    assert_eq!(r.port, 0);
    assert_eq!(r.position, 1000);
    assert_eq!(r.token.as_deref(), Some("42"));
}

#[test]
fn a_passive_offer_is_auto_acceptable_from_any_address() {
    let mut m = DccManager::with_local_ip(Waker::noop(), Ipv4Addr::LOCALHOST);
    // a sender behind NAT advertises its LAN address; we never dial it
    m.handle_dcc_ctcp(
        SessionId::new(0),
        "bot",
        "SEND pack.bin 3232235777 0 5000 7",
    );
    let o = &m.pending_offers[0];
    assert!(o.is_passive());
    assert_eq!(o.address(), None);
    assert!(!o.targets_local_network());
    assert!(o.auto_acceptable());
}

/// The passive answer's port, from `DCC SEND <file> <ip> <port> <size> <token>`.
fn answer_port(raw: &str) -> u16 {
    args_from_raw(raw)
        .split(' ')
        .nth_back(2)
        .unwrap()
        .parse()
        .unwrap()
}

/// What a passive sender (HexChat, iroffer behind NAT) does once answered:
/// dial the receiver, send `content` from `start`, and read the acks
/// until every byte is confirmed.
fn passive_sender(port: u16, content: Vec<u8>, start: usize) -> std::thread::JoinHandle<()> {
    use std::io::{Read, Write};
    std::thread::spawn(move || {
        let mut s = std::net::TcpStream::connect((Ipv4Addr::LOCALHOST, port)).unwrap();
        s.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
        s.write_all(&content[start..]).unwrap();
        let mut ack = [0u8; 4];
        loop {
            s.read_exact(&mut ack).unwrap();
            if u32::from_be_bytes(ack) as usize == content.len() {
                break;
            }
        }
    })
}

#[test]
fn a_passive_offer_is_received_over_our_own_listener() {
    let dir = temp_dir("passive");
    let content: Vec<u8> = (0..200_000u32).map(|i| (i % 253) as u8).collect();
    let mut b = DccManager::with_local_ip(Waker::noop(), Ipv4Addr::LOCALHOST);
    b.download_dir = dir.clone();
    let out = b.handle_dcc_ctcp(
        SessionId::new(0),
        "bot",
        &format!("SEND \"pack one.bin\" 3232235777 0 {} 42", content.len()),
    );
    assert!(out.line.contains("passive"), "{}", out.line);
    let (b_tf, answer) = b.accept_send_offer(b.pending_offers[0].id).unwrap();
    let answer = answer.expect("an answer telling the sender where to connect");
    let port = answer_port(&answer.raw);
    assert_eq!(
        answer.raw,
        format!(
            "PRIVMSG bot :\u{1}DCC SEND \"pack one.bin\" 2130706433 {port} {} 42\u{1}\r\n",
            content.len()
        )
    );
    assert_eq!(transfer(&b, b_tf).status, DccTransferStatus::Connecting);
    let sender = passive_sender(port, content.clone(), 0);
    assert!(wait_until(
        || {
            b.drain();
            transfer(&b, b_tf).status == DccTransferStatus::Done
        },
        Duration::from_secs(20),
    ));
    sender.join().unwrap();
    assert_eq!(std::fs::read(dir.join("pack one.bin")).unwrap(), content);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_passive_download_resumes_and_answers_after_the_accept() {
    let dir = temp_dir("passive_resume");
    let content: Vec<u8> = (0..50_000u32).map(|i| (i % 249) as u8).collect();
    let mut b = DccManager::with_local_ip(Waker::noop(), Ipv4Addr::LOCALHOST);
    b.download_dir = dir.clone();
    std::fs::write(part_path(&dir.join("pack.bin")), &content[..1000]).unwrap();
    b.handle_dcc_ctcp(
        SessionId::new(0),
        "bot",
        &format!("SEND pack.bin 0 0 {} 5", content.len()),
    );
    let (b_tf, request) = b.accept_send_offer(b.pending_offers[0].id).unwrap();
    assert_eq!(
        request.unwrap().raw,
        "PRIVMSG bot :\u{1}DCC RESUME pack.bin 0 1000 5\u{1}\r\n"
    );
    // a stranger's ACCEPT with another token matches nothing
    let wrong = b.handle_dcc_ctcp(SessionId::new(0), "bot", "ACCEPT pack.bin 0 1000 6");
    assert!(wrong.reply.is_none());
    let accepted = b.handle_dcc_ctcp(SessionId::new(0), "bot", "ACCEPT pack.bin 0 1000 5");
    assert!(accepted.line.contains("resumes at"), "{}", accepted.line);
    let answer = accepted
        .reply
        .expect("the passive answer follows the ACCEPT");
    assert!(answer.contains("DCC SEND pack.bin 2130706433 "), "{answer}");
    let sender = passive_sender(answer_port(&answer), content.clone(), 1000);
    assert!(wait_until(
        || {
            b.drain();
            transfer(&b, b_tf).status == DccTransferStatus::Done
        },
        Duration::from_secs(20),
    ));
    sender.join().unwrap();
    assert_eq!(std::fs::read(dir.join("pack.bin")).unwrap(), content);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn an_unanswered_passive_resume_still_answers_the_offer() {
    let dir = temp_dir("passive_resume_unanswered");
    let content: Vec<u8> = (0..20_000u32).map(|i| (i % 241) as u8).collect();
    let mut b = DccManager::with_local_ip(Waker::noop(), Ipv4Addr::LOCALHOST);
    b.download_dir = dir.clone();
    b.resume_timeout = Duration::from_millis(100);
    std::fs::write(part_path(&dir.join("pack.bin")), [0xee; 500]).unwrap();
    b.handle_dcc_ctcp(
        SessionId::new(0),
        "bot",
        &format!("SEND pack.bin 0 0 {} 5", content.len()),
    );
    let (b_tf, _) = b.accept_send_offer(b.pending_offers[0].id).unwrap();
    let mut answer = None;
    assert!(wait_until(
        || {
            for ev in b.drain() {
                if let super::DccAppEvent::Send(ctc) = ev {
                    answer = Some(ctc.raw);
                }
            }
            answer.is_some()
        },
        Duration::from_secs(10),
    ));
    let answer = answer.unwrap();
    assert!(answer.contains("DCC SEND pack.bin"), "{answer}");
    // the whole file then comes, overwriting the stale part
    let sender = passive_sender(answer_port(&answer), content.clone(), 0);
    assert!(wait_until(
        || {
            b.drain();
            transfer(&b, b_tf).status == DccTransferStatus::Done
        },
        Duration::from_secs(20),
    ));
    sender.join().unwrap();
    assert_eq!(std::fs::read(dir.join("pack.bin")).unwrap(), content);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_passive_sender_that_never_connects_fails_the_transfer() {
    let dir = temp_dir("passive_expired");
    let mut b = DccManager::with_local_ip(Waker::noop(), Ipv4Addr::LOCALHOST);
    b.download_dir = dir.clone();
    b.listen_timeout = Duration::from_millis(200);
    b.handle_dcc_ctcp(SessionId::new(0), "bot", "SEND pack.bin 0 0 100 5");
    let (b_tf, _) = b.accept_send_offer(b.pending_offers[0].id).unwrap();
    assert!(wait_until(
        || {
            b.drain();
            matches!(&transfer(&b, b_tf).status, DccTransferStatus::Failed(d) if d.contains("never connected"))
        },
        Duration::from_secs(10),
    ));
    assert!(!part_path(&dir.join("pack.bin")).exists());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_passive_listener_turns_away_anyone_but_a_public_sender() {
    use std::io::Write;
    let dir = temp_dir("passive_stranger");
    let mut b = DccManager::with_local_ip(Waker::noop(), Ipv4Addr::LOCALHOST);
    b.download_dir = dir.clone();
    b.listen_timeout = Duration::from_millis(800);
    // the sender says it is at 1.2.3.4; the test connects from loopback
    b.handle_dcc_ctcp(SessionId::new(0), "bot", "SEND pack.bin 16909060 0 5 7");
    let (b_tf, answer) = b.accept_send_offer(b.pending_offers[0].id).unwrap();
    let port = answer_port(&answer.unwrap().raw);
    let mut stranger = std::net::TcpStream::connect((Ipv4Addr::LOCALHOST, port)).unwrap();
    let _ = stranger.write_all(b"junk!");
    assert!(wait_until(
        || {
            b.drain();
            matches!(transfer(&b, b_tf).status, DccTransferStatus::Failed(_))
        },
        Duration::from_secs(10),
    ));
    assert!(!dir.join("pack.bin").exists());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn an_active_resume_with_a_trailing_zero_in_its_name_still_matches() {
    let dir = temp_dir("resume_zero");
    let src = dir.join("f.bin");
    std::fs::write(&src, vec![1u8; 4000]).unwrap();
    let mut a = DccManager::with_local_ip(Waker::noop(), Ipv4Addr::LOCALHOST);
    let (_, offer) = a
        .offer_send(SessionId::new(0), "bob", src.to_str().unwrap())
        .unwrap();
    let port = offer.raw.split(' ').nth_back(1).unwrap();
    // reads as passive (`0`, position, token) first; only the active
    // reading names a transfer
    let out = a.handle_dcc_ctcp(
        SessionId::new(0),
        "bob",
        &format!("RESUME my file 0 {port} 1000"),
    );
    assert!(out.line.contains("resumes at"), "{}", out.line);
    let _ = std::fs::remove_dir_all(&dir);
}
