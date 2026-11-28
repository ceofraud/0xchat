//! Real end-to-end network tests against public IRC servers.
//!
//! These hit the live internet (irc.libera.chat / irc.pureirc.com) and are
//! `#[ignore]`d so plain `cargo test` stays fast and offline. Run them
//! explicitly with `cargo test -- --ignored`.

use std::time::{Duration, Instant};

use oxchat_core::conn::{connect, Event, Identity, TlsMode};
use oxchat_core::wake::Waker;

/// NICK/USER registration per RFC 2812 §3.1; `001` only arrives once it succeeds.
#[test]
#[ignore = "hits real IRC servers; run with --ignored"]
fn connects_and_registers() {
    let rand_suffix: u32 = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .subsec_nanos();
    let ident = Identity {
        nick: format!("rsTest{:05}", rand_suffix % 100000),
        username: "smoke".into(),
        realname: "0xchat Smoke Test".into(),
        password: String::new(),
        account: String::new(),
    };
    let conn = connect(
        "irc.libera.chat:6667".into(),
        TlsMode::Plain,
        ident,
        Waker::noop(),
    );
    let deadline = Instant::now() + Duration::from_secs(25);
    let mut saw_welcome = false;
    let mut saw_connected = false;
    while Instant::now() < deadline {
        match conn.events.try_recv() {
            Ok(Event::Line { raw: l, .. }) => {
                if l.contains(" 001 ") {
                    saw_welcome = true;
                    println!("WELCOME: {l}");
                    break;
                }
            }
            Ok(Event::Connected(_)) => {
                saw_connected = true;
            }
            Ok(Event::Error(e)) => {
                println!("conn error: {e}");
                break;
            }
            Ok(Event::Disconnected) => {
                println!("disconnected early");
                break;
            }
            Err(_) => {}
        }
        std::thread::sleep(Duration::from_millis(80));
    }
    assert!(saw_connected, "never got the Connected event");
    assert!(saw_welcome, "did not receive 001 welcome within timeout");
}

/// irc.pureirc.com presents a certificate that fails verification for its own
/// hostname, so `connect` must fall back to an unverified connection (like
/// mIRC) and still register.
#[test]
#[ignore = "hits real IRC servers; run with --ignored"]
fn connects_to_pureirc_via_unverified_tls_fallback() {
    let rand_suffix: u32 = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .subsec_nanos();
    let ident = Identity {
        nick: format!("miky{:05}", rand_suffix % 100000),
        username: "smoke".into(),
        realname: "0xchat PureIRC Test".into(),
        password: String::new(),
        account: String::new(),
    };
    // Transport connects on a background thread, so the fallback warning
    // arrives on the Connected event rather than as a return value.
    let conn = connect(
        "irc.pureirc.com:6697".into(),
        TlsMode::AllowUnverified,
        ident,
        Waker::noop(),
    );

    // irc.pureirc.com is slow to register (ident + reverse-DNS lookups before
    // 001 — measured up to ~36s), hence the generous budget.
    let deadline = Instant::now() + Duration::from_secs(60);
    let mut saw_fallback = false;
    let mut saw_server_traffic = false;
    let mut saw_welcome = false;
    // A policy refusal (K-line, DNSBL hit, full quota) says nothing about TLS
    // and depends on the IP tests happen to run from — must not count as a
    // fallback regression.
    let mut refused: Option<String> = None;
    while Instant::now() < deadline {
        match conn.events.try_recv() {
            Ok(Event::Connected(w)) => {
                let warning = w.expect("the TLS fallback must be reported");
                assert!(warning.contains("not authenticated"), "warning: {warning}");
                saw_fallback = true;
            }
            Ok(Event::Line { raw: l, .. }) => {
                saw_server_traffic = true;
                // 465 ERR_YOUREBANNEDCREEP, 464 ERR_PASSWDMISMATCH, and the
                // RFC 2812 §3.5.4 ERROR that precedes a forced close.
                if l.contains(" 465 ") || l.contains(" 464 ") || l.starts_with("ERROR :") {
                    refused = Some(l.clone());
                }
                if l.contains(" 001 ") {
                    saw_welcome = true;
                    println!("PUREIRC WELCOME: {l}");
                    break;
                }
            }
            Ok(Event::Error(e)) => {
                println!("pureirc conn error: {e}");
                break;
            }
            Ok(Event::Disconnected) => {
                println!("pureirc disconnected early");
                break;
            }
            Err(_) => {}
        }
        std::thread::sleep(Duration::from_millis(80));
    }

    // If the certificate ever starts verifying cleanly this fails loudly,
    // correctly: the test would no longer exercise the fallback.
    assert!(
        saw_fallback,
        "the unverified TLS fallback never fired for irc.pureirc.com"
    );
    assert!(
        saw_server_traffic,
        "the unverified TLS link carried no server traffic at all"
    );

    if let Some(line) = refused {
        println!("pureirc refused this client (not a TLS failure): {line}");
        return;
    }
    assert!(
        saw_welcome,
        "did not receive 001 from irc.pureirc.com via the unverified TLS fallback"
    );
}

#[test]
#[ignore = "hits real IRC servers; run with --ignored"]
fn connects_with_tls() {
    let rand_suffix: u32 = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .subsec_nanos();
    let ident = Identity {
        nick: format!("rsTls{:05}", rand_suffix % 100000),
        username: "smoke".into(),
        realname: "0xchat TLS Smoke Test".into(),
        password: String::new(),
        account: String::new(),
    };
    let conn = connect(
        "irc.libera.chat:6697".into(),
        TlsMode::AllowUnverified,
        ident,
        Waker::noop(),
    );
    let deadline = Instant::now() + Duration::from_secs(25);
    let mut saw_welcome = false;
    while Instant::now() < deadline {
        match conn.events.try_recv() {
            Ok(Event::Line { raw: l, .. }) => {
                if l.contains(" 001 ") {
                    saw_welcome = true;
                    println!("TLS WELCOME: {l}");
                    break;
                }
            }
            Ok(Event::Error(e)) => {
                println!("tls conn error: {e}");
                break;
            }
            Ok(_) => {}
            Err(_) => {}
        }
        std::thread::sleep(Duration::from_millis(80));
    }
    assert!(
        saw_welcome,
        "did not receive 001 welcome over TLS within timeout"
    );
}

#[test]
#[ignore = "hits real IRC servers; run with --ignored"]
fn disconnects_cleanly() {
    let ident = Identity {
        nick: "rsDisc".into(),
        username: "smoke".into(),
        realname: "0xchat Disconnect Test".into(),
        password: String::new(),
        account: String::new(),
    };
    let conn = connect(
        "irc.libera.chat:6667".into(),
        TlsMode::Plain,
        ident,
        Waker::noop(),
    );
    conn.disconnect();

    let deadline = Instant::now() + Duration::from_secs(20);
    let mut saw_disconnected = false;
    while Instant::now() < deadline {
        match conn.events.try_recv() {
            Ok(Event::Disconnected) => {
                saw_disconnected = true;
                break;
            }
            Ok(Event::Error(e)) => {
                println!("conn error: {e}");
                break;
            }
            Ok(_) => {}
            Err(_) => {}
        }
        std::thread::sleep(Duration::from_millis(80));
    }
    assert!(
        saw_disconnected,
        "did not receive Disconnected event after disconnect()"
    );
}
