//! Connection-layer tests: TLS server names, CAP/SASL negotiation,
//! CTCP replies, keepalive decisions, and live socket round-trips.

use super::ctcp::{ctcp_reply, utc_now_string, CtcpResponder, CTCP_VERSION};
use super::sasl::{
    authenticate_lines, base64_encode, cap_new_request, caps_to_request, sasl_plain_payload,
    sasl_step, SaslState,
};
use super::socket::{connect, hold_send, needs_registration, quit_line, sasl_login};
use super::tls::{server_name, tcp_connect};
use super::{
    keepalive_action, tls_fallback_warning, Event, KeepaliveAction, TlsMode, IDLE_PING_AFTER,
    REGISTRATION_TIMEOUT, STALL_TIMEOUT,
};
use crate::wake::Waker;
use irc_proto::IrcMessage;
use std::time::{Duration, Instant};

fn parse(line: &str) -> IrcMessage {
    IrcMessage::parse(line).unwrap()
}

/// A normal hostname becomes a DNS name for SNI and verification.
#[test]
fn hostnames_resolve_to_dns_server_names() {
    let name = server_name("irc.libera.chat").expect("a plain hostname is valid");
    assert!(
        matches!(name, rustls::pki_types::ServerName::DnsName(_)),
        "expected a DNS name, got {name:?}"
    );
}

/// rustls, unlike native-tls, rejects a bare IP where a hostname is
/// expected, so it must be classified explicitly or `/server 127.0.0.1
/// +6697` would stop connecting at all.
#[test]
fn bare_ip_addresses_resolve_to_ip_server_names() {
    for host in ["127.0.0.1", "192.0.2.1", "::1"] {
        let name = server_name(host).unwrap_or_else(|e| panic!("{host} should parse: {e}"));
        assert!(
            matches!(name, rustls::pki_types::ServerName::IpAddress(_)),
            "{host} should be an IP server name, got {name:?}"
        );
    }
}

/// `[2001:db8::1]:6697` is how an IPv6 literal reaches the handshake; the
/// brackets are address syntax, not part of the name.
#[test]
fn bracketed_ipv6_literals_resolve_to_ip_server_names() {
    for host in ["[2001:db8::1]", "[::1]"] {
        let name = server_name(host).unwrap_or_else(|e| panic!("{host} should parse: {e}"));
        assert!(
            matches!(name, rustls::pki_types::ServerName::IpAddress(_)),
            "{host} should be an IP server name, got {name:?}"
        );
    }
}

/// Something that is neither must be reported rather than panic.
#[test]
fn unusable_server_names_are_an_error() {
    assert!(
        server_name("").is_err(),
        "empty host should not be accepted"
    );
}

// `keepalive_action` is the whole policy for a silent link; synthetic
// `Instant`s are the only way to cover a five-minute timeout in a unit test.

/// A connection with recent traffic must be left alone — probing a busy
/// link would just add noise.
#[test]
fn recent_traffic_needs_no_keepalive() {
    let now = Instant::now();
    let last_rx = now - Duration::from_secs(5);
    assert_eq!(
        keepalive_action(last_rx, false, true, now),
        KeepaliveAction::Idle
    );
}

/// Quiet for longer than `IDLE_PING_AFTER`: probe it.
#[test]
fn a_quiet_link_gets_probed_once() {
    let now = Instant::now();
    let last_rx = now - (IDLE_PING_AFTER + Duration::from_secs(1));
    assert_eq!(
        keepalive_action(last_rx, false, true, now),
        KeepaliveAction::SendPing
    );
}

/// ...but only once. With a probe already in flight there is nothing to
/// do but wait for the answer, or for the stall timeout to expire.
#[test]
fn an_outstanding_probe_is_not_repeated() {
    let now = Instant::now();
    let last_rx = now - (IDLE_PING_AFTER + Duration::from_secs(1));
    assert_eq!(
        keepalive_action(last_rx, true, true, now),
        KeepaliveAction::Idle
    );
}

/// Silent past `STALL_TIMEOUT` (the half-open-socket case) must be declared
/// dead even with a probe outstanding: an unanswered probe is exactly the
/// evidence that the link is gone.
#[test]
fn a_stalled_link_is_declared_dead_even_with_a_probe_in_flight() {
    let now = Instant::now();
    let last_rx = now - (STALL_TIMEOUT + Duration::from_secs(1));
    assert_eq!(
        keepalive_action(last_rx, true, true, now),
        KeepaliveAction::Declare
    );
    assert_eq!(
        keepalive_action(last_rx, false, true, now),
        KeepaliveAction::Declare
    );
}

/// A server that has not sent a single byte since the connect is given up
/// on much sooner than one that has spoken (which may be waiting on the
/// user, e.g. for a free nick or a bouncer password).
#[test]
fn a_server_that_never_spoke_is_given_up_on_early() {
    let now = Instant::now();
    let last_rx = now - (REGISTRATION_TIMEOUT + Duration::from_secs(1));
    assert_eq!(
        keepalive_action(last_rx, false, false, now),
        KeepaliveAction::Declare
    );
    assert_eq!(
        keepalive_action(last_rx, false, true, now),
        KeepaliveAction::Idle
    );
    assert!(REGISTRATION_TIMEOUT < STALL_TIMEOUT);
}

/// The thresholds must stay ordered, or a link would be declared dead
/// before it was ever probed.
#[test]
fn probing_happens_before_giving_up() {
    assert!(
        IDLE_PING_AFTER < STALL_TIMEOUT,
        "a link must be probed before it is declared dead"
    );
}

#[test]
fn version_query_gets_version_reply() {
    let msg = parse(":bob!b@h PRIVMSG tester :\u{1}VERSION\u{1}\r\n");
    let reply = ctcp_reply(&msg, "tester").expect("a reply");
    assert_eq!(
        reply,
        format!("NOTICE bob :\u{1}VERSION {CTCP_VERSION}\u{1}\r\n")
    );
}

#[test]
fn ping_echoes_payload() {
    let msg = parse(":bob!b@h PRIVMSG tester :\u{1}PING 12345\u{1}\r\n");
    let reply = ctcp_reply(&msg, "tester").expect("a reply");
    assert_eq!(reply, "NOTICE bob :\u{1}PING 12345\u{1}\r\n");
}

#[test]
fn time_reply_is_formatted_utc() {
    let msg = parse(":bob!b@h PRIVMSG tester :\u{1}TIME\u{1}\r\n");
    let reply = ctcp_reply(&msg, "tester").expect("a reply");
    assert!(reply.starts_with("NOTICE bob :\u{1}TIME "));
    assert!(reply.ends_with(" UTC\u{1}\r\n"));
    assert!(utc_now_string().contains(" UTC"));
}

#[test]
fn ctcp_reply_notice_is_never_answered() {
    // Answering a reply would let two clients bounce CTCPs forever.
    let msg = parse(":bob!b@h NOTICE tester :\u{1}PING 12345\u{1}\r\n");
    assert!(ctcp_reply(&msg, "tester").is_none());
    let msg = parse(":bob!b@h NOTICE tester :\u{1}VERSION\u{1}\r\n");
    assert!(ctcp_reply(&msg, "tester").is_none());
}

#[test]
fn ctcp_responder_follows_our_nick() {
    let mut ctcp = CtcpResponder::new("tester".into());
    let now = Instant::now();
    // 433 fallback: the server registers us as tester_
    ctcp.observe(&parse(":srv 001 tester_ :Welcome\r\n"));
    let query = parse(":bob!b@h PRIVMSG tester_ :\u{1}VERSION\u{1}\r\n");
    assert!(ctcp.reply(&query, now).is_some());
    // someone else's NICK doesn't rename us
    ctcp.observe(&parse(":bob!b@h NICK robert\r\n"));
    // our own /nick does
    ctcp.observe(&parse(":tester_!u@h NICK newname\r\n"));
    let query = parse(":bob!b@h PRIVMSG newname :\u{1}PING 1\u{1}\r\n");
    assert!(ctcp.reply(&query, now).is_some());
    let old = parse(":bob!b@h PRIVMSG tester_ :\u{1}PING 1\u{1}\r\n");
    assert!(ctcp.reply(&old, now).is_none());
}

#[test]
fn ctcp_responder_rate_limits_floods() {
    let mut ctcp = CtcpResponder::new("tester".into());
    let query = parse(":bob!b@h PRIVMSG tester :\u{1}PING 1\u{1}\r\n");
    let t0 = Instant::now();
    let answered = (0..10).filter(|_| ctcp.reply(&query, t0).is_some()).count();
    assert_eq!(answered, 3);
    // a fresh window answers again
    assert!(ctcp.reply(&query, t0 + Duration::from_secs(3)).is_some());
}

#[test]
fn channel_target_is_not_answered() {
    // A reply would otherwise go to the channel itself.
    let msg = parse(":bob!b@h PRIVMSG #chan :\u{1}VERSION\u{1}\r\n");
    assert!(ctcp_reply(&msg, "tester").is_none());
}

#[test]
fn non_ctcp_message_is_ignored() {
    let msg = parse(":bob!b@h PRIVMSG tester :hello\r\n");
    assert!(ctcp_reply(&msg, "tester").is_none());
}

#[test]
fn unknown_ctcp_is_ignored() {
    let msg = parse(":bob!b@h PRIVMSG tester :\u{1}DCC SEND x\u{1}\r\n");
    assert!(ctcp_reply(&msg, "tester").is_none());
}

#[test]
fn base64_standard_vectors() {
    assert_eq!(base64_encode(b""), "");
    assert_eq!(base64_encode(b"f"), "Zg==");
    assert_eq!(base64_encode(b"fo"), "Zm8=");
    assert_eq!(base64_encode(b"foo"), "Zm9v");
    assert_eq!(base64_encode(b"foobar"), "Zm9vYmFy");
}

#[test]
fn sasl_payload_is_nul_joined_and_base64() {
    assert_eq!(
        sasl_plain_payload("tester", "pass"),
        base64_encode(b"\0tester\0pass")
    );
}

#[test]
fn sasl_requests_when_advertised() {
    let params = vec!["*".into(), "LS".into(), "sasl message-tags".into()];
    let mut acc = String::new();
    let (s, l) = sasl_step(
        SaslState::WaitLs,
        true,
        "tester",
        "pw",
        "CAP",
        &params,
        &mut acc,
    );
    assert_eq!(s, SaslState::WaitAck);
    // Everything wanted AND offered, in WANTED_CAPS order.
    assert_eq!(l.as_deref(), Some("CAP REQ :sasl message-tags\r\n"));
}

#[test]
fn sasl_ends_when_not_advertised_or_not_wanted() {
    // Advertised caps without sasl → no point requesting it.
    let params = vec!["*".into(), "LS".into(), "znc.in/self-message".into()];
    let mut acc = String::new();
    let (s, l) = sasl_step(
        SaslState::WaitLs,
        true,
        "tester",
        "pw",
        "CAP",
        &params,
        &mut acc,
    );
    assert_eq!(s, SaslState::Done);
    assert_eq!(l.as_deref(), Some("CAP END\r\n"));
    // sasl advertised but no password set → don't request, just end.
    let params = vec!["*".into(), "LS".into(), "sasl".into()];
    let mut acc = String::new();
    let (s, l) = sasl_step(
        SaslState::WaitLs,
        false,
        "tester",
        "",
        "CAP",
        &params,
        &mut acc,
    );
    assert_eq!(s, SaslState::Done);
    assert_eq!(l.as_deref(), Some("CAP END\r\n"));
}

#[test]
fn sasl_ls_waits_out_a_multiline_302_reply_before_deciding() {
    // `CAP LS 302` split across lines carries a `*` continuation marker
    // right after `LS` on all but the final line, which alone may decide;
    // "sasl" appears only in the middle chunk, so deciding early would
    // wrongly end negotiation without ever requesting SASL.
    let mut acc = String::new();
    let params = vec!["*".into(), "LS".into(), "*".into(), "multi-prefix".into()];
    let (s, l) = sasl_step(
        SaslState::WaitLs,
        true,
        "tester",
        "pw",
        "CAP",
        &params,
        &mut acc,
    );
    assert_eq!(s, SaslState::WaitLs, "must keep waiting mid-listing");
    assert_eq!(l, None, "must not speak mid-listing");

    let params = vec![
        "*".into(),
        "LS".into(),
        "*".into(),
        "sasl account-tag".into(),
    ];
    let (s, l) = sasl_step(
        SaslState::WaitLs,
        true,
        "tester",
        "pw",
        "CAP",
        &params,
        &mut acc,
    );
    assert_eq!(s, SaslState::WaitLs);
    assert_eq!(l, None);

    // Final line (no "*"): may now decide using everything accumulated.
    let params = vec!["*".into(), "LS".into(), "server-time".into()];
    let (s, l) = sasl_step(
        SaslState::WaitLs,
        true,
        "tester",
        "pw",
        "CAP",
        &params,
        &mut acc,
    );
    assert_eq!(s, SaslState::WaitAck);
    // Accumulated across all three lines.
    assert_eq!(
        l.as_deref(),
        Some("CAP REQ :sasl server-time multi-prefix\r\n")
    );
}

#[test]
fn sasl_full_flow_to_success() {
    // ACK → AUTHENTICATE PLAIN
    let params = vec!["*".into(), "ACK".into(), "sasl".into()];
    let mut acc = String::new();
    let (s, l) = sasl_step(
        SaslState::WaitAck,
        true,
        "tester",
        "pw",
        "CAP",
        &params,
        &mut acc,
    );
    assert_eq!(s, SaslState::WaitAuthPrompt);
    assert_eq!(l.as_deref(), Some("AUTHENTICATE PLAIN\r\n"));
    // AUTHENTICATE + → the base64 payload
    let params = vec!["+".into()];
    let (s, l) = sasl_step(
        SaslState::WaitAuthPrompt,
        true,
        "tester",
        "pw",
        "AUTHENTICATE",
        &params,
        &mut acc,
    );
    assert_eq!(s, SaslState::WaitAuthResult);
    assert_eq!(
        l.as_deref(),
        Some(format!(
            "AUTHENTICATE {}\r\n",
            sasl_plain_payload("tester", "pw")
        ))
        .as_deref()
    );
    // 903 success → CAP END
    let params = vec!["tester".into(), "tester".into()];
    let (s, l) = sasl_step(
        SaslState::WaitAuthResult,
        true,
        "tester",
        "pw",
        "903",
        &params,
        &mut acc,
    );
    assert_eq!(s, SaslState::Done);
    assert_eq!(l.as_deref(), Some("CAP END\r\n"));
}

#[test]
fn sasl_nak_and_failure_fall_back() {
    // NAK → CAP END, no SASL.
    let params = vec!["*".into(), "NAK".into(), "sasl".into()];
    let mut acc = String::new();
    let (s, l) = sasl_step(
        SaslState::WaitAck,
        true,
        "tester",
        "pw",
        "CAP",
        &params,
        &mut acc,
    );
    assert_eq!(s, SaslState::Done);
    assert_eq!(l.as_deref(), Some("CAP END\r\n"));
    // 904 auth failure → CAP END (register without SASL).
    let params = vec!["tester".into(), "tester".into()];
    let (s, l) = sasl_step(
        SaslState::WaitAuthResult,
        true,
        "tester",
        "pw",
        "904",
        &params,
        &mut acc,
    );
    assert_eq!(s, SaslState::Done);
    assert_eq!(l.as_deref(), Some("CAP END\r\n"));
}

#[test]
fn tcp_connect_reaches_a_local_listener() {
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::thread;

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let server = thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        let _ = stream.write_all(b"hi\r\n");
        let _ = stream.flush();
    });

    let mut s = tcp_connect(&format!("127.0.0.1:{}", addr.port())).expect("connect");
    let mut buf = [0u8; 4];
    let n = s.read(&mut buf).unwrap();
    assert_eq!(&buf[..n], b"hi\r\n");
    let _ = server.join();
}

#[test]
fn tcp_connect_reports_connection_refused() {
    use std::net::TcpListener;

    // Bind then drop: the closed port refuses instantly, no network involved.
    let port = {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        l.local_addr().unwrap().port()
    };
    let err = tcp_connect(&format!("127.0.0.1:{port}")).unwrap_err();
    assert!(err.contains("connect failed"), "err: {err}");
}

#[test]
fn tcp_connect_reports_resolve_failures() {
    // RFC 2606 reserves .invalid: resolution is guaranteed to fail.
    let err = tcp_connect("nonexistent.invalid:6667").unwrap_err();
    assert!(err.contains("resolve failed"), "err: {err}");
}

#[test]
fn fallback_warning_mentions_the_original_error() {
    let w = tls_fallback_warning(
        "The certificate's CN name does not match the passed value. (os error -2146762481)",
    );
    assert!(w.starts_with("[tls] certificate verification failed ("));
    assert!(w.contains("CN name does not match"));
    assert!(w.contains("not authenticated"));
}

/// The server presents a self-signed certificate for a DIFFERENT hostname
/// (the hosted-IRC situation that broke irc.pureirc.com), so the verified
/// handshake must fail and `connect` has to fall back to an unverified
/// connection, report it, and still carry real traffic.
#[test]
fn tls_cert_mismatch_falls_back_to_unverified_connection() {
    use std::thread;
    use std::time::{Duration, Instant};

    // Two connections: the verified attempt aborts on the wrong cert, then
    // the fallback connects again.
    let (port, server) = crate::test_tls::spawn_wrong_host_server(
        b":srv 001 tst :Welcome to the wrong-host test server\r\n",
        2,
    );

    // Transport connects on a background thread, so the fallback warning
    // arrives on the Connected event rather than as a return value.
    let conn = connect(
        format!("127.0.0.1:{port}"),
        TlsMode::AllowUnverified,
        crate::conn::Identity {
            nick: "tst".into(),
            username: "tst".into(),
            realname: "tst".into(),
            password: String::new(),
            account: String::new(),
        },
        Waker::noop(),
    );

    let deadline = Instant::now() + Duration::from_secs(6);
    let mut saw_warning = false;
    let mut saw_welcome = false;
    while Instant::now() < deadline {
        match conn.events.try_recv() {
            Ok(Event::Connected(Some(w))) => {
                assert!(w.contains("certificate"), "warning: {w}");
                saw_warning = true;
            }
            Ok(Event::Connected(None)) => {}
            Ok(Event::Line { raw: l, .. }) if l.contains(" 001 ") => {
                saw_welcome = true;
                break;
            }
            Ok(_) | Err(_) => {}
        }
        thread::sleep(Duration::from_millis(20));
    }
    assert!(
        saw_warning,
        "the fallback must be reported to the GUI via the Connected event"
    );
    assert!(
        saw_welcome,
        "never received the 001 over the unverified TLS link"
    );
    let _ = server.join();
}

/// A server set to require a valid certificate refuses the same
/// wrong-host certificate outright: no unverified retry, no connection.
#[test]
fn tls_cert_mismatch_is_refused_when_a_valid_certificate_is_required() {
    use std::time::Duration;

    let (port, server) = crate::test_tls::spawn_wrong_host_server(b"", 1);
    let conn = connect(
        format!("127.0.0.1:{port}"),
        TlsMode::Verified,
        crate::conn::Identity::default(),
        Waker::noop(),
    );
    match conn.events.recv_timeout(Duration::from_secs(6)) {
        Ok(Event::Error(e)) => assert!(e.contains("requires a valid certificate"), "{e}"),
        other => panic!("expected a refusal, got {other:?}"),
    }
    let _ = server.join();
}

/// When the certificate doesn't verify and the client proceeds anyway,
/// neither `PASS` nor SASL PLAIN may reach the wire — either would hand a
/// real password to whoever presented that certificate. Checked on the
/// actual bytes the server received, not just what the GUI was told.
#[test]
fn tls_cert_mismatch_withholds_password_and_sasl() {
    use std::thread;
    use std::time::{Duration, Instant};

    let (port, server, captured) = crate::test_tls::spawn_wrong_host_server_capturing(
        b":srv 001 tst :Welcome to the wrong-host test server\r\n",
        2,
    );

    let conn = connect(
        format!("127.0.0.1:{port}"),
        TlsMode::AllowUnverified,
        crate::conn::Identity {
            nick: "tst".into(),
            username: "tst".into(),
            realname: "tst".into(),
            password: "s3cret".into(),
            account: String::new(),
        },
        Waker::noop(),
    );

    let deadline = Instant::now() + Duration::from_secs(6);
    let mut saw_warning = false;
    let mut saw_welcome = false;
    while Instant::now() < deadline {
        match conn.events.try_recv() {
            Ok(Event::Connected(Some(w))) => {
                assert!(w.contains("certificate"), "warning: {w}");
                assert!(
                    w.contains("withheld"),
                    "warning must say credentials were withheld: {w}"
                );
                saw_warning = true;
            }
            Ok(Event::Connected(None)) => {}
            Ok(Event::Line { raw: l, .. }) if l.contains(" 001 ") => {
                saw_welcome = true;
                break;
            }
            Ok(_) | Err(_) => {}
        }
        thread::sleep(Duration::from_millis(20));
    }
    assert!(
        saw_warning,
        "the fallback must be reported to the GUI via the Connected event"
    );
    assert!(
        saw_welcome,
        "never received the 001 over the unverified TLS link"
    );
    let _ = server.join();

    let sent = String::from_utf8_lossy(&captured.lock().unwrap()).into_owned();
    assert!(
        !sent.contains("PASS"),
        "PASS must never be sent on an unverified link: {sent:?}"
    );
    assert!(
        !sent.contains("AUTHENTICATE"),
        "SASL must never be attempted on an unverified link: {sent:?}"
    );
    assert!(
        !sent.contains("s3cret"),
        "the password must never appear on the wire: {sent:?}"
    );
}

#[test]
fn caps_are_requested_without_sasl_when_there_is_nothing_to_authenticate_with() {
    // No password: `sasl` drops out, but the rest is still worth having.
    let params = vec![
        "*".into(),
        "LS".into(),
        "sasl server-time multi-prefix".into(),
    ];
    let mut acc = String::new();
    let (s, l) = sasl_step(
        SaslState::WaitLs,
        false,
        "tester",
        "",
        "CAP",
        &params,
        &mut acc,
    );
    assert_eq!(s, SaslState::WaitAckNoSasl);
    assert_eq!(l.as_deref(), Some("CAP REQ :server-time multi-prefix\r\n"));

    // The ACK simply ends negotiation.
    let ack = vec!["*".into(), "ACK".into(), "server-time multi-prefix".into()];
    let (s, l) = sasl_step(s, false, "tester", "", "CAP", &ack, &mut acc);
    assert_eq!(s, SaslState::Done);
    assert_eq!(l.as_deref(), Some("CAP END\r\n"));
}

#[test]
fn a_nak_for_non_sasl_caps_still_ends_negotiation() {
    // A refused batch must not leave registration hanging with no CAP END.
    let mut acc = String::new();
    let nak = vec!["*".into(), "NAK".into(), "server-time".into()];
    let (s, l) = sasl_step(
        SaslState::WaitAckNoSasl,
        false,
        "tester",
        "",
        "CAP",
        &nak,
        &mut acc,
    );
    assert_eq!(s, SaslState::Done);
    assert_eq!(l.as_deref(), Some("CAP END\r\n"));
}

#[test]
fn caps_to_request_intersects_wanted_with_offered() {
    // Only what both sides know about, in our order, never the server's.
    assert_eq!(
        caps_to_request("multi-prefix sasl server-time", true),
        vec!["sasl", "server-time", "multi-prefix"]
    );
    // A capability we do not handle is never requested, however loudly offered.
    assert!(caps_to_request("znc.in/self-message draft/chathistory", true).is_empty());
    // A value after '=' is not part of the name.
    assert_eq!(
        caps_to_request("sasl=PLAIN,EXTERNAL server-time=x", true),
        vec!["sasl", "server-time"]
    );
    // Capability names are compared case-insensitively.
    assert_eq!(caps_to_request("SERVER-TIME", false), vec!["server-time"]);
    // Without credentials, sasl is dropped but the rest survives.
    assert_eq!(
        caps_to_request("sasl multi-prefix", false),
        vec!["multi-prefix"]
    );
}

#[test]
fn shutdown_sends_quit_and_joins_the_connection_worker() {
    use std::io::{BufRead, BufReader};
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let peer = std::thread::spawn(move || {
        let (socket, _) = listener.accept().unwrap();
        socket
            .set_read_timeout(Some(std::time::Duration::from_secs(3)))
            .unwrap();
        BufReader::new(socket)
            .lines()
            .any(|line| line.is_ok_and(|l| l.starts_with("QUIT")))
    });
    let mut connection = connect(
        addr.to_string(),
        TlsMode::Plain,
        super::Identity::default(),
        crate::wake::Waker::noop(),
    );
    assert!(matches!(
        connection
            .events
            .recv_timeout(std::time::Duration::from_secs(3))
            .unwrap(),
        Event::Connected(_)
    ));
    assert!(connection.shutdown(std::time::Duration::from_secs(2)));
    assert!(peer.join().unwrap());
}

#[test]
fn held_sends_are_capped() {
    let mut held = Vec::new();
    for i in 0..40 {
        hold_send(&mut held, format!("PRIVMSG #c :{i}\r\n"));
    }
    assert_eq!(held.len(), 32);
    assert_eq!(held[0], "PRIVMSG #c :0\r\n");
}

#[test]
fn a_send_queued_while_connecting_goes_out_after_welcome() {
    use std::io::{BufRead, BufReader, Write};
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let peer = std::thread::spawn(move || {
        let (socket, _) = listener.accept().unwrap();
        socket
            .set_read_timeout(Some(Duration::from_millis(300)))
            .unwrap();
        let mut writer = socket.try_clone().unwrap();
        let mut reader = BufReader::new(socket);
        let mut before_welcome = Vec::new();
        let mut line = String::new();
        // everything the client sends on its own, until it goes quiet
        while reader.read_line(&mut line).is_ok_and(|n| n > 0) {
            before_welcome.push(std::mem::take(&mut line));
        }
        line.clear();
        writer.write_all(b":srv 001 tester :Welcome\r\n").unwrap();
        reader
            .get_ref()
            .set_read_timeout(Some(Duration::from_secs(3)))
            .unwrap();
        let mut after_welcome = Vec::new();
        while reader.read_line(&mut line).is_ok_and(|n| n > 0) {
            let done = line.starts_with("JOIN");
            after_welcome.push(std::mem::take(&mut line));
            if done {
                break;
            }
        }
        (before_welcome, after_welcome)
    });
    let connection = connect(
        addr.to_string(),
        TlsMode::Plain,
        super::Identity {
            nick: "tester".into(),
            username: "t".into(),
            ..Default::default()
        },
        Waker::noop(),
    );
    // queued before the worker has even opened the socket
    connection
        .cmd_tx
        .send(super::Command::Send("JOIN #early\r\n".into()))
        .unwrap();
    let (before, after) = peer.join().unwrap();
    assert!(
        before.iter().any(|l| l.starts_with("USER")),
        "no registration: {before:?}"
    );
    assert!(
        !before.iter().any(|l| l.starts_with("JOIN")),
        "sent before 001: {before:?}"
    );
    assert!(
        after.iter().any(|l| l == "JOIN #early\r\n"),
        "never sent: {after:?}"
    );
}

#[test]
fn a_send_after_connecting_but_before_welcome_waits_for_001() {
    use std::io::{BufRead, BufReader, Write};
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let (go_tx, go_rx) = std::sync::mpsc::channel::<()>();
    let peer = std::thread::spawn(move || {
        let (socket, _) = listener.accept().unwrap();
        socket
            .set_read_timeout(Some(Duration::from_millis(300)))
            .unwrap();
        let mut writer = socket.try_clone().unwrap();
        let mut reader = BufReader::new(socket);
        let mut before_welcome = Vec::new();
        let mut line = String::new();
        // the test queues its sends once the client reports Connected
        go_rx.recv().unwrap();
        while reader.read_line(&mut line).is_ok_and(|n| n > 0) {
            before_welcome.push(std::mem::take(&mut line));
        }
        line.clear();
        writer.write_all(b":srv 001 tester :Welcome\r\n").unwrap();
        reader
            .get_ref()
            .set_read_timeout(Some(Duration::from_secs(3)))
            .unwrap();
        let mut after_welcome = Vec::new();
        while reader.read_line(&mut line).is_ok_and(|n| n > 0) {
            let done = line.starts_with("JOIN");
            after_welcome.push(std::mem::take(&mut line));
            if done {
                break;
            }
        }
        (before_welcome, after_welcome)
    });
    let connection = connect(
        addr.to_string(),
        TlsMode::Plain,
        super::Identity {
            nick: "tester".into(),
            username: "t".into(),
            ..Default::default()
        },
        Waker::noop(),
    );
    assert!(matches!(
        connection
            .events
            .recv_timeout(Duration::from_secs(3))
            .unwrap(),
        Event::Connected(_)
    ));
    // registered with the server, not yet welcomed
    for line in ["JOIN #early\r\n", "NICK tester_\r\n"] {
        connection
            .cmd_tx
            .send(super::Command::Send(line.into()))
            .unwrap();
    }
    go_tx.send(()).unwrap();
    let (before, after) = peer.join().unwrap();
    assert!(
        !before.iter().any(|l| l.starts_with("JOIN")),
        "sent before 001: {before:?}"
    );
    // a nick fallback is part of registering, so it can't wait for 001
    assert!(
        before.iter().any(|l| l == "NICK tester_\r\n"),
        "nick held: {before:?}"
    );
    assert!(
        after.iter().any(|l| l == "JOIN #early\r\n"),
        "never sent: {after:?}"
    );
}

#[test]
fn only_commands_that_need_registration_are_held() {
    for line in [
        "JOIN #c\r\n",
        "PRIVMSG #c :hi\r\n",
        "MODE me +i\r\n",
        "join #c\r\n",
    ] {
        assert!(needs_registration(line), "{line:?}");
    }
    for line in [
        "NICK n\r\n",
        "PASS p\r\n",
        "USER u 0 * :r\r\n",
        "CAP END\r\n",
        "AUTHENTICATE +\r\n",
        "PONG :x\r\n",
        "PING :x\r\n",
        "QUIT :bye\r\n",
        "nick n\r\n",
    ] {
        assert!(!needs_registration(line), "{line:?}");
    }
}

#[test]
fn quit_line_carries_the_reason_within_one_line() {
    assert_eq!(quit_line(None), "QUIT :Leaving\r\n");
    assert_eq!(quit_line(Some("  ")), "QUIT :Leaving\r\n");
    assert_eq!(quit_line(Some("going home")), "QUIT :going home\r\n");
    // nothing after a line break reaches the wire
    assert_eq!(quit_line(Some("bye\r\nJOIN #x")), "QUIT :bye\r\n");
    // 512 bytes at most, never split inside a character
    let long = quit_line(Some(&"é".repeat(400)));
    assert!(long.len() <= 512, "{}", long.len());
    assert!(long.ends_with("é\r\n"));
}

#[test]
fn sasl_logs_in_as_the_account_when_one_is_set() {
    assert_eq!(sasl_login("kestrel", ""), "kestrel");
    assert_eq!(sasl_login("kestrel_", "kestrel"), "kestrel");
    assert_eq!(sasl_login("kestrel", "  "), "kestrel");
}

#[test]
fn sasl_is_only_requested_when_the_server_takes_plain() {
    assert_eq!(
        caps_to_request("sasl=EXTERNAL server-time", true),
        vec!["server-time"]
    );
    assert_eq!(caps_to_request("sasl=external,plain", true), vec!["sasl"]);
    // a 3.1 server lists no mechanisms; PLAIN is worth trying
    assert_eq!(caps_to_request("sasl", true), vec!["sasl"]);
}

#[test]
fn the_ircv3_extensions_are_requested_when_offered() {
    let offered = "account-notify away-notify batch chghost echo-message extended-join \
                   invite-notify labeled-response setname userhost-in-names";
    assert_eq!(
        caps_to_request(offered, false),
        vec![
            "away-notify",
            "account-notify",
            "extended-join",
            "chghost",
            "invite-notify",
            "batch"
        ]
    );
}

#[test]
fn authenticate_payloads_are_split_into_400_byte_lines() {
    assert_eq!(authenticate_lines("abc"), "AUTHENTICATE abc\r\n");
    assert_eq!(authenticate_lines(""), "AUTHENTICATE +\r\n");
    let full = "a".repeat(400);
    // exactly full: a closing `+` says nothing more follows
    assert_eq!(
        authenticate_lines(&full),
        format!("AUTHENTICATE {full}\r\nAUTHENTICATE +\r\n")
    );
    let long = format!("{full}{full}xy");
    assert_eq!(
        authenticate_lines(&long),
        format!("AUTHENTICATE {full}\r\nAUTHENTICATE {full}\r\nAUTHENTICATE xy\r\n")
    );
}

#[test]
fn a_long_sasl_login_is_sent_in_chunks() {
    let password = "p".repeat(400);
    let mut acc = String::new();
    let prompt = vec!["+".to_string()];
    let (s, l) = sasl_step(
        SaslState::WaitAuthPrompt,
        true,
        "tester",
        &password,
        "AUTHENTICATE",
        &prompt,
        &mut acc,
    );
    assert_eq!(s, SaslState::WaitAuthResult);
    let l = l.unwrap();
    let lines: Vec<&str> = l.split_terminator("\r\n").collect();
    assert_eq!(lines.len(), 2, "{lines:?}");
    assert!(lines.iter().all(|x| x.len() <= "AUTHENTICATE ".len() + 400));
    let joined: String = lines
        .iter()
        .map(|x| x.trim_start_matches("AUTHENTICATE "))
        .collect();
    assert_eq!(joined, sasl_plain_payload("tester", &password));
}

#[test]
fn cap_new_requests_only_what_we_want_and_never_sasl() {
    let p = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
    assert_eq!(
        cap_new_request(&p(&["tester", "NEW", "sasl away-notify draft/foo"])).as_deref(),
        Some("CAP REQ :away-notify\r\n")
    );
    assert_eq!(
        cap_new_request(&p(&["tester", "NEW", "sasl draft/foo"])),
        None
    );
    assert_eq!(cap_new_request(&p(&["tester", "DEL", "away-notify"])), None);
}

/// Against a live socket: negotiation ends with `CAP END`, a later `CAP
/// NEW` is answered with a `CAP REQ`, and `CAP` lines reach the session.
#[test]
fn capabilities_offered_mid_session_are_requested() {
    use std::io::{BufRead, BufReader, Write};
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let peer = std::thread::spawn(move || {
        let (socket, _) = listener.accept().unwrap();
        socket
            .set_read_timeout(Some(Duration::from_secs(3)))
            .unwrap();
        let mut writer = socket.try_clone().unwrap();
        let mut reader = BufReader::new(socket);
        let mut seen = Vec::new();
        let mut line = String::new();
        let mut expect = |reader: &mut BufReader<std::net::TcpStream>, prefix: &str| loop {
            line.clear();
            if reader.read_line(&mut line).unwrap_or(0) == 0 {
                return false;
            }
            seen.push(line.clone());
            if line.starts_with(prefix) {
                return true;
            }
        };
        assert!(expect(&mut reader, "USER"));
        writer
            .write_all(b":srv CAP * LS :server-time away-notify\r\n")
            .unwrap();
        assert!(expect(&mut reader, "CAP REQ"));
        writer
            .write_all(b":srv CAP tester ACK :server-time away-notify\r\n")
            .unwrap();
        assert!(expect(&mut reader, "CAP END"));
        writer
            .write_all(b":srv 001 tester :Welcome\r\n:srv CAP tester NEW :chghost sasl\r\n")
            .unwrap();
        let got_req = expect(&mut reader, "CAP REQ :chghost");
        writer
            .write_all(b":srv CAP tester ACK :chghost\r\n")
            .unwrap();
        (got_req, seen)
    });
    let connection = connect(
        addr.to_string(),
        TlsMode::Plain,
        super::Identity {
            nick: "tester".into(),
            username: "t".into(),
            ..Default::default()
        },
        Waker::noop(),
    );
    let (got_req, seen) = peer.join().unwrap();
    assert!(got_req, "no CAP REQ for the new capability: {seen:?}");
    assert!(
        seen.contains(&"CAP REQ :server-time away-notify\r\n".to_string()),
        "{seen:?}"
    );
    // every CAP line the server sent reaches the session, which tracks them
    let mut caps = Vec::new();
    while let Ok(ev) = connection.events.recv_timeout(Duration::from_secs(2)) {
        if let Event::Line {
            message: Some(m), ..
        } = ev
        {
            if m.command == "CAP" {
                caps.push(m.params[1].clone());
                if caps.len() == 4 {
                    break;
                }
            }
        }
    }
    assert_eq!(caps, vec!["LS", "ACK", "NEW", "ACK"]);
}

/// macOS reports a LAN connect the app may not make as "No route to host";
/// only that case, for a local address, gets the Local Network hint.
#[test]
fn a_blocked_lan_connect_points_at_the_local_network_setting() {
    use super::local_network_hint;
    let lan: std::net::SocketAddr = "192.168.1.10:6667".parse().unwrap();
    let public: std::net::SocketAddr = "1.1.1.1:6667".parse().unwrap();
    let unreachable = std::io::Error::from_raw_os_error(65);
    let refused = std::io::Error::from(std::io::ErrorKind::ConnectionRefused);
    assert_eq!(
        local_network_hint(&lan, &unreachable).is_some(),
        cfg!(target_os = "macos")
    );
    assert!(local_network_hint(&public, &unreachable).is_none());
    assert!(local_network_hint(&lan, &refused).is_none());
}
