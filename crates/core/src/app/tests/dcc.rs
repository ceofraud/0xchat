//! DCC chat/file transfer and the XDCC pack browser.

use crate::app::{IrcApp, TabContext};
use crate::conn::Identity;
#[cfg(feature = "dcc")]
use crate::dcc::{DccAppEvent, DccChatState, DccDirection, DccOfferKind, DccTransferStatus};
use crate::format::{
    clip_chars, clip_mirc_codes, parse_mirc_codes, strip_mirc_codes, translate_slash,
};
use crate::model::Tab;
use crate::session::{server_key, ServerSession};

use super::wire_conn;

/// Poll `f` until true or a timeout — DCC threads are asynchronous.
#[cfg(feature = "dcc")]
fn dcc_wait(mut f: impl FnMut() -> bool, secs: u64) -> bool {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(secs);
    while std::time::Instant::now() < deadline {
        if f() {
            return true;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    f()
}

#[cfg(feature = "dcc")]
#[test]
fn dcc_chat_ctcp_creates_offer_without_dm() {
    let mut app = IrcApp::for_test();
    app.route_line(":bob!b@h PRIVMSG tester :\u{1}DCC CHAT chat 127.0.0.1 54321\u{1}\r\n");
    assert_eq!(app.dcc.pending_offers.len(), 1);
    assert_eq!(app.dcc.pending_offers[0].peer, "bob");
    assert_eq!(app.dcc.pending_offers[0].port, 54321);
    assert!(matches!(app.dcc.pending_offers[0].kind, DccOfferKind::Chat));
    // A DCC offer is a CTCP query — it must never open a DM tab.
    assert!(app.sessions[0].dms.is_empty());
    assert!(app.sessions[0]
        .log
        .iter_text()
        .any(|l| l.contains("chat offer from bob")));
    // drain surfaces the OfferArrived event (opens the DCC tab in the UI).
    let events = app.dcc.drain();
    assert!(events
        .iter()
        .any(|e| matches!(e, DccAppEvent::OfferArrived)));
}

#[cfg(feature = "dcc")]
#[test]
fn dcc_send_ctcp_parses_offer_fields() {
    let mut app = IrcApp::for_test();
    app.route_line(
        ":bob!b@h PRIVMSG tester :\u{1}DCC SEND my file.bin 10.0.0.5 5000 1234\u{1}\r\n",
    );
    assert_eq!(app.dcc.pending_offers.len(), 1);
    assert!(matches!(
        app.dcc.pending_offers[0].kind,
        DccOfferKind::Send { ref filename, size: 1234 } if filename == "my file.bin"
    ));
    assert_eq!(
        app.dcc.pending_offers[0].ip,
        std::net::Ipv4Addr::new(10, 0, 0, 5)
    );
    assert!(app.sessions[0]
        .log
        .iter_text()
        .any(|l| l.contains("send offer from bob: my file.bin")));
}

#[cfg(feature = "dcc")]
#[test]
fn dcc_offers_not_privately_addressed_to_us_are_ignored() {
    let mut app = IrcApp::for_test();
    app.dcc.auto_accept = true;
    app.route_line(":tester!t@h JOIN #test\r\n");
    for line in [
        // one line would reach every member of the channel
        ":bob!b@h PRIVMSG #test :\u{1}DCC SEND f.bin 1.2.3.4 5000 1234\u{1}\r\n",
        // DCC never travels as a NOTICE
        ":bob!b@h NOTICE tester :\u{1}DCC SEND f.bin 1.2.3.4 5000 1234\u{1}\r\n",
    ] {
        app.route_line(line);
    }
    assert!(app.dcc.pending_offers.is_empty());
    assert!(app.dcc.transfers.is_empty());
    assert!(app.sessions[0]
        .log
        .iter_text()
        .any(|l| l.contains("Ignored a DCC offer from bob sent to #test")));
}

#[cfg(feature = "dcc")]
#[test]
fn auto_accept_takes_only_public_file_offers_of_sane_size() {
    let offer = |line: &str| {
        let mut app = IrcApp::for_test();
        app.route_line(line);
        app.dcc.pending_offers.pop().expect("an offer")
    };
    let public = offer(":b!b@h PRIVMSG tester :\u{1}DCC SEND f.bin 1.2.3.4 5000 1234\u{1}\r\n");
    assert!(public.auto_acceptable());
    for line in [
        // a chat connects out and reveals our address
        ":b!b@h PRIVMSG tester :\u{1}DCC CHAT chat 1.2.3.4 5000\u{1}\r\n",
        // loopback / LAN: would make us probe the user's own network
        ":b!b@h PRIVMSG tester :\u{1}DCC SEND f.bin 127.0.0.1 5000 1234\u{1}\r\n",
        ":b!b@h PRIVMSG tester :\u{1}DCC SEND f.bin 192.168.1.10 5000 1234\u{1}\r\n",
        ":b!b@h PRIVMSG tester :\u{1}DCC SEND f.bin 169.254.1.1 5000 1234\u{1}\r\n",
        // a disk-filling size
        ":b!b@h PRIVMSG tester :\u{1}DCC SEND f.bin 1.2.3.4 5000 18446744073709551615\u{1}\r\n",
    ] {
        assert!(!offer(line).auto_acceptable(), "{line:?}");
    }
}

#[cfg(feature = "dcc")]
#[test]
fn auto_accept_leaves_unsafe_offers_pending_for_the_user() {
    let mut app = IrcApp::for_test();
    app.dcc.auto_accept = true;
    app.route_line(":b!b@h PRIVMSG tester :\u{1}DCC CHAT chat 1.2.3.4 5000\u{1}\r\n");
    app.route_line(":b!b@h PRIVMSG tester :\u{1}DCC SEND f.bin 127.0.0.1 5000 12\u{1}\r\n");
    app.tick();
    assert_eq!(app.dcc.pending_offers.len(), 2);
    assert!(app.dcc.chats.is_empty(), "the chat must not auto-connect");
    assert!(app.ui.dcc_open, "pending offers are surfaced instead");
}

#[cfg(feature = "dcc")]
#[test]
fn slash_dcc_chat_sends_wire_line_and_opens_chat_tab() {
    let mut app = IrcApp::for_test();
    let cmd_rx = wire_conn(&mut app);
    app.run_slash_command("dcc chat bob");
    let sent = cmd_rx.try_recv().unwrap();
    match sent {
        crate::conn::Command::Send(raw) => {
            assert!(raw.contains("\u{1}DCC CHAT chat 2130706433 "), "raw: {raw}");
        }
        _ => panic!("expected a Send"),
    }
    assert_eq!(app.dcc.chats.len(), 1);
    assert_eq!(app.dcc.chats[0].peer, "bob");
    assert!(matches!(app.dcc.chats[0].state, DccChatState::Waiting));
    assert!(app.ui.active == app.dcc_chat_tab(0));
    assert!(app
        .tab_entries()
        .iter()
        .any(|(t, _)| *t == app.dcc_chat_tab(0)));
}

#[cfg(feature = "dcc")]
#[test]
fn slash_dcc_send_sends_wire_line_with_size() {
    let mut app = IrcApp::for_test();
    let cmd_rx = wire_conn(&mut app);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .subsec_nanos();
    let path = std::env::temp_dir().join(format!("0xchat_dcc_slash_{nanos}.bin"));
    std::fs::write(&path, b"hello dcc").unwrap();
    app.run_slash_command(&format!("dcc send bob {}", path.to_string_lossy()));
    let sent = cmd_rx.try_recv().unwrap();
    match sent {
        crate::conn::Command::Send(raw) => {
            assert!(
                raw.contains("\u{1}DCC SEND 0xchat_dcc_slash_")
                    && raw.contains(" 2130706433 ")
                    && raw.contains(" 9\u{1}\r\n"),
                "raw: {raw}"
            );
        }
        _ => panic!("expected a Send"),
    }
    assert_eq!(app.dcc.transfers.len(), 1);
    assert_eq!(app.dcc.transfers[0].size, 9);
    assert_eq!(app.dcc.transfers[0].direction, DccDirection::Send);
    assert!(matches!(
        app.dcc.transfers[0].status,
        DccTransferStatus::Waiting
    ));
    std::fs::remove_file(&path).unwrap();
}

#[cfg(feature = "dcc")]
#[test]
fn accepting_chat_offer_switches_to_chat_tab() {
    let mut app = IrcApp::for_test();
    let cmd_rx = wire_conn(&mut app);
    app.route_line(":bob!b@h PRIVMSG tester :\u{1}DCC CHAT chat 127.0.0.1 54321\u{1}\r\n");
    app.accept_dcc_offer(app.dcc.pending_offers[0].id);
    assert!(app.dcc.pending_offers.is_empty());
    assert_eq!(app.dcc.chats.len(), 1);
    assert!(app.ui.active == app.dcc_chat_tab(0));
    // The reverse offer went out (mIRC two-connection model: we connect to
    // their listener, they connect to ours).
    let sent = cmd_rx.try_recv().unwrap();
    match sent {
        crate::conn::Command::Send(raw) => {
            assert!(raw.contains("\u{1}DCC CHAT chat 2130706433 "), "raw: {raw}");
        }
        _ => panic!("expected a Send"),
    }
    app.close_tab(app.dcc_chat_tab(0));
    assert!(app.dcc.chats.is_empty());
    assert!(matches!(app.ui.active, Tab::Connect));
}

#[cfg(feature = "dcc")]
#[test]
fn declining_offer_logs_and_removes() {
    let mut app = IrcApp::for_test();
    app.route_line(":bob!b@h PRIVMSG tester :\u{1}DCC SEND file.bin 127.0.0.1 5000 100\u{1}\r\n");
    assert_eq!(app.dcc.pending_offers.len(), 1);
    app.decline_dcc_offer(app.dcc.pending_offers[0].id);
    assert!(app.dcc.pending_offers.is_empty());
    assert!(app.sessions[0]
        .log
        .iter_text()
        .any(|l| l.contains("offer from bob declined")));
}

#[cfg(feature = "dcc")]
#[test]
fn chat_tab_typing_sends_over_socket() {
    use std::io::Read;
    let mut app = IrcApp::for_test();
    let cmd_rx = wire_conn(&mut app);
    app.run_slash_command("dcc chat bob");
    let sent = cmd_rx.try_recv().unwrap();
    let raw = match sent {
        crate::conn::Command::Send(r) => r,
        _ => panic!("expected a Send"),
    };
    // Last token before the CTCP close; trim CRLF before the SOH frame,
    // which is only removable once whitespace is gone.
    let port: u16 = raw
        .split(' ')
        .nth(6)
        .unwrap()
        .trim()
        .trim_matches('\u{1}')
        .parse()
        .unwrap();
    // Dial the listener directly: the full-duplex fallback path, no reverse offer.
    let mut peer = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
    let opened = dcc_wait(
        || {
            app.dcc.drain();
            matches!(app.dcc.chats[0].state, DccChatState::Open)
        },
        10,
    );
    assert!(opened, "chat never opened: {:?}", app.dcc.chats[0].state);
    app.ui.active = app.dcc_chat_tab(0);
    app.ui.input = "hi bob".into();
    app.handle_input();
    assert_eq!(app.ui.input, "");
    peer.set_read_timeout(Some(std::time::Duration::from_secs(5)))
        .unwrap();
    let mut buf = [0u8; 64];
    let n = peer.read(&mut buf).unwrap();
    assert_eq!(
        String::from_utf8_lossy(&buf[..n]).trim_end_matches("\r\n"),
        "hi bob"
    );
    // Echoed as structured chat from us, so the assertion names the parts
    // rather than matching a pre-rendered string.
    let echoed = app.dcc.chats[0].transcript.last().expect("an echoed line");
    assert_eq!(echoed.kind, crate::transcript::MessageKind::Chat);
    assert_eq!(echoed.source.as_deref(), Some("tester"));
    assert_eq!(&*echoed.body, "hi bob");
    app.close_tab(app.dcc_chat_tab(0));
}

#[cfg(feature = "dcc")]
#[test]
fn dcc_chat_tab_unread_counts_lines() {
    let mut app = IrcApp::for_test();
    app.route_line(":bob!b@h PRIVMSG tester :\u{1}DCC CHAT chat 127.0.0.1 54321\u{1}\r\n");
    app.accept_dcc_offer(app.dcc.pending_offers[0].id);
    app.dcc.chats[0].transcript.chat(0, "bob", "hi");
    assert_eq!(app.unread_for(&app.dcc_chat_tab(0)), 1);
    app.activate_tab(app.dcc_chat_tab(0));
    assert_eq!(app.unread_for(&app.dcc_chat_tab(0)), 0);
}

#[test]
fn dcc_status_tab_opens_and_closes() {
    let mut app = IrcApp::for_test();
    app.ui.dcc_open = true;
    app.ui.active = Tab::Dcc;
    assert!(app.active_tab_valid());
    assert!(app.tab_entries().iter().any(|(t, _)| *t == Tab::Dcc));
    // No session connected in the test preset, so this lands on the fallback.
    app.close_tab(Tab::Dcc);
    assert!(!app.ui.dcc_open);
    assert!(matches!(app.ui.active, Tab::Connect));
}

/// The pinned "Transfers" sidebar row is always clickable, so activating
/// `Tab::Dcc` (as `ui_sidebar` does on click) must open the view itself, not
/// just flash for one frame and fall back to Connect.
#[test]
fn transfers_tab_opens_from_sidebar_activation() {
    let mut app = IrcApp::for_test();
    assert!(!app.ui.dcc_open);
    app.activate_tab(Tab::Dcc);
    assert!(app.ui.dcc_open);
    assert!(app.active_tab_valid());
    assert!(matches!(app.ui.active, Tab::Dcc));
}

#[test]
fn xdcc_browser_tab_opens_and_closes() {
    let mut app = IrcApp::for_test();
    app.ui.xdcc_open = true;
    app.ui.active = Tab::XdccBrowser;
    assert!(app.active_tab_valid());
    assert!(app
        .tab_entries()
        .iter()
        .any(|(t, _)| *t == Tab::XdccBrowser));
    // No session connected in the test preset, so this lands on the fallback.
    app.close_tab(Tab::XdccBrowser);
    assert!(!app.ui.xdcc_open);
    assert!(matches!(app.ui.active, Tab::Connect));
}

/// Same as `transfers_tab_opens_from_sidebar_activation`, for the XDCC browser.
#[test]
fn xdcc_browser_tab_opens_from_sidebar_activation() {
    let mut app = IrcApp::for_test();
    assert!(!app.ui.xdcc_open);
    app.activate_tab(Tab::XdccBrowser);
    assert!(app.ui.xdcc_open);
    assert!(app.active_tab_valid());
    assert!(matches!(app.ui.active, Tab::XdccBrowser));
}

#[test]
fn tab_context_xdcc_browser_closes_the_view() {
    let mut app = IrcApp::for_test();
    app.activate_tab(Tab::XdccBrowser);
    app.apply_tab_context(TabContext::XdccBrowser);
    assert!(!app.ui.xdcc_open);
}

/// A channel `PRIVMSG` shaped like a real XDCC pack announcement (mIRC bold
/// codes and all) reaches `app.xdcc` through `route_line`'s ingest hook, and
/// `PackStore`'s promote-then-upsert rule applies the same way as when
/// driven directly.
#[test]
fn xdcc_packs_are_scraped_from_channel_traffic() {
    let mut app = IrcApp::for_test();
    app.ensure_channel("#beast-xdcc", "tester");
    assert_eq!(app.xdcc.packs.len(), 0);

    // Below the promotion threshold: buffered, not yet in the table.
    app.route_line(":BEAST-X-GSTAR!~beast@h PRIVMSG #beast-xdcc :\u{2}#1\u{2} 0x [1.0G] a.mkv\r\n");
    app.route_line(":BEAST-X-GSTAR!~beast@h PRIVMSG #beast-xdcc :\u{2}#2\u{2} 0x [1.0G] b.mkv\r\n");
    assert_eq!(app.xdcc.packs.len(), 0);

    // Third match promotes the channel and flushes everything buffered.
    app.route_line(":BEAST-X-GSTAR!~beast@h PRIVMSG #beast-xdcc :\u{2}#3\u{2} 0x [1.0G] c.mkv\r\n");
    assert_eq!(app.xdcc.packs.len(), 3);

    // A re-announcement with a higher get count updates in place — no fourth row.
    app.route_line(":BEAST-X-GSTAR!~beast@h PRIVMSG #beast-xdcc :\u{2}#1\u{2} 5x [1.0G] a.mkv\r\n");
    assert_eq!(app.xdcc.packs.len(), 3);
    let a = app.xdcc.packs.iter().find(|p| p.pack == 1).unwrap();
    assert_eq!(a.gets, 5);
    assert_eq!(&*a.channel, "#beast-xdcc");

    // Ordinary chat is never mistaken for a pack, and never disturbs the store.
    app.route_line(":alice!a@h PRIVMSG #beast-xdcc :hey what's up\r\n");
    assert_eq!(app.xdcc.packs.len(), 3);

    // The transcript is untouched by the scrape.
    assert!(app.sessions[0].channels[0]
        .transcript
        .iter_text()
        .any(|l| l.contains("hey what's up")));
}

/// Put session `si` in `channel` on a registered connection — where a pack
/// request goes straight out rather than asking to join the channel first.
fn in_channel(app: &mut IrcApp, si: usize, channel: &str) {
    let (sessions, mut g) = app.global_mut();
    let s = &mut sessions[si];
    s.connected = true;
    s.registered = true;
    s.ensure_channel(channel, "tester", &mut g, false);
}

/// Double-clicking a row sends `PRIVMSG <bot> :xdcc send #<pack>` and opens
/// (and switches to) a DM tab with the bot, noting the command there instead
/// of the server log.
#[test]
fn request_xdcc_pack_sends_wire_line_and_opens_dm() {
    let mut app = IrcApp::for_test();
    let cmd_rx = wire_conn(&mut app);
    in_channel(&mut app, 0, "#beast-xdcc");
    app.xdcc.packs.push(crate::xdcc::Pack {
        server: server_key("irc.test", "6667", false).into(),
        network: "irc.test".into(),
        channel: "#beast-xdcc".into(),
        bot: "BEAST-X-GSTAR".into(),
        pack: 42,
        filename: "Some.Movie.mkv".into(),
        size: "4.2G".into(),
        size_bytes: 0,
        gets: 0,
        first_seen: 0,
        last_seen: 0,
    });
    app.request_xdcc_pack(0);
    let sent = cmd_rx.try_recv().unwrap();
    match sent {
        crate::conn::Command::Send(raw) => {
            assert!(
                raw.contains("PRIVMSG BEAST-X-GSTAR :xdcc send #42"),
                "raw: {raw}"
            );
        }
        _ => panic!("expected a Send"),
    }
    let dm = app.sessions[0]
        .dm_index("BEAST-X-GSTAR")
        .expect("a DM tab for the bot");
    assert!(app.sessions[0].dms[dm]
        .transcript
        .iter_text()
        .any(|l| l.contains("Requested pack #42") && l.contains("xdcc send #42")));
    assert!(app.ui.active == app.private_tab(0, dm));
}

/// A pack's request must go out on its *own* server's connection, not
/// whichever session/tab happens to be active.
#[test]
fn request_xdcc_pack_routes_to_the_right_server_not_the_active_tab() {
    let mut app = IrcApp::for_test();
    // The first, unrelated session stays active; the pack belongs to this new one.
    let id = app.alloc_session_id();
    app.sessions.push(ServerSession::new(
        id,
        String::new(),
        "irc.other".into(),
        "6667".into(),
        false,
        Identity {
            nick: "tester".into(),
            username: "tester".into(),
            realname: "T".into(),
            password: String::new(),
            account: String::new(),
        },
        false,
    ));
    let (_tx, rx) = std::sync::mpsc::channel();
    let (cmd_tx, other_cmd_rx) = std::sync::mpsc::channel();
    app.sessions[1].conn = Some(crate::conn::Connection::from_channels(rx, cmd_tx));
    in_channel(&mut app, 1, "#chan");

    app.xdcc.packs.push(crate::xdcc::Pack {
        server: server_key("irc.other", "6667", false).into(),
        network: "irc.other".into(),
        channel: "#chan".into(),
        bot: "bot".into(),
        pack: 1,
        filename: "f.mkv".into(),
        size: "1.0G".into(),
        size_bytes: 0,
        gets: 0,
        first_seen: 0,
        last_seen: 0,
    });
    // `app.ui.active` is still session 0 (irc.test) — must still land on session 1.
    app.request_xdcc_pack(0);
    let sent = other_cmd_rx.try_recv().unwrap();
    match sent {
        crate::conn::Command::Send(raw) => assert!(raw.contains("xdcc send #1"), "raw: {raw}"),
        _ => panic!("expected a Send"),
    }
}

/// An out-of-range index (a stale UI selection after the store changed
/// underneath it) is a no-op, not a panic.
#[test]
fn request_xdcc_pack_out_of_range_index_is_a_noop() {
    let mut app = IrcApp::for_test();
    let cmd_rx = wire_conn(&mut app);
    app.request_xdcc_pack(0);
    assert!(cmd_rx.try_recv().is_err());
}

/// When the filename is already in the download history, the request is
/// held back — `pending_redownload` records which pack is waiting on the
/// "Download again?" prompt instead of sending anything.
#[test]
fn request_xdcc_pack_holds_back_a_request_for_an_already_downloaded_filename() {
    let mut app = IrcApp::for_test();
    let cmd_rx = wire_conn(&mut app);
    in_channel(&mut app, 0, "#beast-xdcc");
    app.dcc.download_history.record(
        "Some.Movie.mkv".into(),
        123,
        "BEAST-X-GSTAR".into(),
        "/downloads/Some.Movie.mkv".into(),
    );
    app.xdcc.packs.push(crate::xdcc::Pack {
        server: server_key("irc.test", "6667", false).into(),
        network: "irc.test".into(),
        channel: "#beast-xdcc".into(),
        bot: "BEAST-X-GSTAR".into(),
        pack: 42,
        // Matching is case-insensitive.
        filename: "some.movie.mkv".into(),
        size: "4.2G".into(),
        size_bytes: 0,
        gets: 0,
        first_seen: 0,
        last_seen: 0,
    });
    app.request_xdcc_pack(0);
    assert!(cmd_rx.try_recv().is_err(), "nothing sent yet");
    assert_eq!(
        app.ui
            .pending_redownload
            .as_ref()
            .map(|p| p.filename.as_str()),
        Some("some.movie.mkv")
    );
    assert!(app.sessions[0].dm_index("BEAST-X-GSTAR").is_none());
}

/// Answering "Yes" to the "Download again?" prompt sends the request the
/// duplicate check held back.
#[test]
fn confirm_redownload_yes_sends_the_held_back_request() {
    let mut app = IrcApp::for_test();
    let cmd_rx = wire_conn(&mut app);
    in_channel(&mut app, 0, "#chan");
    app.dcc
        .download_history
        .record("f.mkv".into(), 1, "bot".into(), "/downloads/f.mkv".into());
    app.xdcc.packs.push(crate::xdcc::Pack {
        server: server_key("irc.test", "6667", false).into(),
        network: "irc.test".into(),
        channel: "#chan".into(),
        bot: "bot".into(),
        pack: 5,
        filename: "f.mkv".into(),
        size: "1.0G".into(),
        size_bytes: 0,
        gets: 0,
        first_seen: 0,
        last_seen: 0,
    });
    app.request_xdcc_pack(0);
    assert!(app.ui.pending_redownload.is_some());
    // the catalogue changes under the open prompt (eviction reorders it)
    app.xdcc.packs.clear();

    app.confirm_redownload(true);
    assert_eq!(app.ui.pending_redownload, None);
    let sent = cmd_rx.try_recv().unwrap();
    match sent {
        crate::conn::Command::Send(raw) => assert!(raw.contains("xdcc send #5"), "raw: {raw}"),
        _ => panic!("expected a Send"),
    }
}

/// Answering "No" just drops the held-back request — nothing is ever sent.
#[test]
fn confirm_redownload_no_drops_the_request() {
    let mut app = IrcApp::for_test();
    let cmd_rx = wire_conn(&mut app);
    in_channel(&mut app, 0, "#chan");
    app.dcc
        .download_history
        .record("f.mkv".into(), 1, "bot".into(), "/downloads/f.mkv".into());
    app.xdcc.packs.push(crate::xdcc::Pack {
        server: server_key("irc.test", "6667", false).into(),
        network: "irc.test".into(),
        channel: "#chan".into(),
        bot: "bot".into(),
        pack: 5,
        filename: "f.mkv".into(),
        size: "1.0G".into(),
        size_bytes: 0,
        gets: 0,
        first_seen: 0,
        last_seen: 0,
    });
    app.request_xdcc_pack(0);
    app.confirm_redownload(false);
    assert_eq!(app.ui.pending_redownload, None);
    assert!(cmd_rx.try_recv().is_err());
}

/// A pack from a channel we're not in — its server connected, the channel
/// not joined — is held back for the "Join channel?" prompt instead of
/// being asked for; its bot wouldn't serve someone outside the channel.
#[test]
fn request_xdcc_pack_outside_its_channel_asks_to_join_first() {
    let mut app = IrcApp::for_test();
    let cmd_rx = wire_conn(&mut app);
    in_channel(&mut app, 0, "#elsewhere");
    app.xdcc.packs.push(test_pack("Bot-A", 3, "a.mkv"));
    app.request_xdcc_pack(0);
    assert!(cmd_rx.try_recv().is_err(), "nothing sent");
    let pending = app
        .ui
        .pending_xdcc_join
        .clone()
        .expect("join prompt raised");
    assert_eq!(&*pending.channel, "#beast-xdcc");
    assert!(app.xdcc_server_connected(&pending));
    assert!(app.sessions[0].dm_index("Bot-A").is_none());
}

/// With a dead session for the same server ahead of the live one, the
/// request still goes out on the session that's in the channel.
#[test]
fn request_xdcc_pack_skips_a_dead_duplicate_of_its_server() {
    let mut app = IrcApp::for_test();
    let dead_rx = wire_conn(&mut app); // session 0: irc.test, never registered
    let id = app.alloc_session_id();
    app.sessions.push(ServerSession::new(
        id,
        String::new(),
        "irc.test".into(),
        "6667".into(),
        false,
        Identity {
            nick: "tester".into(),
            username: "tester".into(),
            realname: "T".into(),
            password: String::new(),
            account: String::new(),
        },
        false,
    ));
    let (_tx, rx) = std::sync::mpsc::channel();
    let (cmd_tx, live_rx) = std::sync::mpsc::channel();
    app.sessions[1].conn = Some(crate::conn::Connection::from_channels(rx, cmd_tx));
    in_channel(&mut app, 1, "#beast-xdcc");
    app.xdcc.packs.push(test_pack("Bot-A", 3, "a.mkv"));

    app.request_xdcc_pack(0);
    assert!(dead_rx.try_recv().is_err(), "nothing on the dead session");
    match live_rx.try_recv().unwrap() {
        crate::conn::Command::Send(raw) => assert!(raw.contains("xdcc send #3"), "raw: {raw}"),
        _ => panic!("expected a Send"),
    }
}

/// "Join" on the prompt joins the channel on the live connection; the pack
/// can then be requested.
#[test]
fn confirm_xdcc_join_joins_the_channel_on_its_server() {
    let mut app = IrcApp::for_test();
    let cmd_rx = wire_conn(&mut app);
    in_channel(&mut app, 0, "#elsewhere");
    app.xdcc.packs.push(test_pack("Bot-A", 3, "a.mkv"));
    app.request_xdcc_pack(0);
    app.confirm_xdcc_join(true);
    assert_eq!(app.ui.pending_xdcc_join, None);
    let sent: Vec<String> = cmd_rx
        .try_iter()
        .filter_map(|c| match c {
            crate::conn::Command::Send(raw) => Some(raw),
            _ => None,
        })
        .collect();
    assert!(
        sent.iter().any(|raw| raw.starts_with("JOIN #beast-xdcc")),
        "sent: {sent:?}"
    );
    assert!(app.sessions[0].channel_index("#beast-xdcc").is_some());

    app.request_xdcc_pack(0);
    match cmd_rx.try_recv().unwrap() {
        crate::conn::Command::Send(raw) => assert!(raw.contains("xdcc send #3"), "raw: {raw}"),
        _ => panic!("expected a Send"),
    }
}

/// "Cancel" drops the held-back pack without joining anything.
#[test]
fn confirm_xdcc_join_cancel_joins_nothing() {
    let mut app = IrcApp::for_test();
    let cmd_rx = wire_conn(&mut app);
    in_channel(&mut app, 0, "#elsewhere");
    app.xdcc.packs.push(test_pack("Bot-A", 3, "a.mkv"));
    app.request_xdcc_pack(0);
    app.confirm_xdcc_join(false);
    assert_eq!(app.ui.pending_xdcc_join, None);
    assert!(cmd_rx.try_recv().is_err());
    assert!(app.sessions[0].channel_index("#beast-xdcc").is_none());
}

/// A pack from a saved catalogue can name a server that isn't connected:
/// "Connect and Join" connects to the saved server it came from, and the
/// channel is joined once that connection registers.
#[test]
fn confirm_xdcc_join_connects_to_the_saved_server_first() {
    let mut app = IrcApp::for_test();
    app.servers
        .push(super::sample_server("XDCC Net", "xdcc.invalid", "tester"));
    let mut pack = test_pack("Bot-A", 3, "a.mkv");
    pack.server = server_key("xdcc.invalid", "6667", false).into();
    pack.network = "XDCC Net".into();
    app.xdcc.packs.push(pack);
    app.request_xdcc_pack(0);
    let pending = app
        .ui
        .pending_xdcc_join
        .clone()
        .expect("join prompt raised");
    assert!(!app.xdcc_server_connected(&pending));

    app.confirm_xdcc_join(true);
    let si = app
        .sessions
        .iter()
        .position(|s| s.host == "xdcc.invalid")
        .expect("a session for the saved server");
    let s = &app.sessions[si];
    assert_eq!(s.name, "XDCC Net");
    assert!(
        s.channel_index("#beast-xdcc").is_some(),
        "tab opened up front"
    );
    assert!(
        s.reconnect_targets.iter().any(|c| c == "#beast-xdcc"),
        "joined on registration"
    );
}

/// With no saved server for it, the pack's own address is connected to
/// as a Quick Connect would.
#[test]
fn confirm_xdcc_join_without_a_saved_server_connects_to_the_address() {
    let mut app = IrcApp::for_test();
    let mut pack = test_pack("Bot-A", 3, "a.mkv");
    pack.server = server_key("adhoc.invalid", "6697", true).into();
    app.xdcc.packs.push(pack);
    app.request_xdcc_pack(0);
    app.confirm_xdcc_join(true);
    let s = app
        .sessions
        .iter()
        .find(|s| s.host == "adhoc.invalid")
        .expect("a quick-connect session");
    assert_eq!(s.port, "6697");
    assert!(s.tls, "6697 is a TLS port");
    assert!(s.reconnect_targets.iter().any(|c| c == "#beast-xdcc"));
}

/// Once a pack request has opened a DM tab with the bot, the bot's DCC SEND
/// reply lands in that same tab instead of the server log — contrast with
/// `dcc_chat_ctcp_creates_offer_without_dm`, the unsolicited case where no
/// DM should open.
#[cfg(feature = "dcc")]
#[test]
fn dcc_send_offer_mirrors_into_dm_opened_by_xdcc_request() {
    let mut app = IrcApp::for_test();
    let _cmd_rx = wire_conn(&mut app);
    in_channel(&mut app, 0, "#beast-xdcc");
    app.xdcc.packs.push(crate::xdcc::Pack {
        server: server_key("irc.test", "6667", false).into(),
        network: "irc.test".into(),
        channel: "#beast-xdcc".into(),
        bot: "bob".into(),
        pack: 7,
        filename: "f.mkv".into(),
        size: "1.0G".into(),
        size_bytes: 0,
        gets: 0,
        first_seen: 0,
        last_seen: 0,
    });
    app.request_xdcc_pack(0);
    let dm = app.sessions[0]
        .dm_index("bob")
        .expect("dm opened by the request");
    let lines_before = app.sessions[0].dms[dm].transcript.len();

    app.route_line(":bob!b@h PRIVMSG tester :\u{1}DCC SEND f.mkv 10.0.0.5 5000 1234\u{1}\r\n");

    assert_eq!(app.sessions[0].dms[dm].transcript.len(), lines_before + 1);
    assert!(app.sessions[0].dms[dm]
        .transcript
        .last()
        .unwrap()
        .text()
        .contains("send offer from bob: f.mkv"));
    assert!(!app.sessions[0]
        .log
        .iter_text()
        .any(|l| l.contains("send offer from bob")));
}

/// `download_dir` round-trips through `current_config`/serde. It always
/// writes `Some`, since `dcc.download_dir` is never absent at runtime.
#[test]
fn download_dir_round_trips_through_config() {
    let mut app = IrcApp::for_test();
    app.dcc.download_dir = std::path::PathBuf::from("C:\\chosen\\folder");
    let cfg = app.current_config();
    assert_eq!(cfg.download_dir, Some("C:\\chosen\\folder".to_string()));

    let json = serde_json::to_string(&cfg).expect("serialize");
    let back: crate::config::Config = serde_json::from_str(&json).expect("deserialize");
    assert_eq!(back.download_dir, Some("C:\\chosen\\folder".to_string()));
}

#[test]
fn clip_chars_keeps_short_and_ellipsizes_long() {
    assert_eq!(clip_chars("#rust", 26), "#rust");
    assert_eq!(clip_chars("", 26), "");
    // Exactly max chars: no ellipsis.
    let exactly = "a".repeat(26);
    assert_eq!(clip_chars(&exactly, 26), exactly);
    // One over: max-1 chars + '…'.
    let over = "a".repeat(27);
    assert_eq!(clip_chars(&over, 26), format!("{}…", "a".repeat(25)));
    // Char-boundary safe (multi-byte input never splits mid-char).
    let wide = "å".repeat(20);
    assert_eq!(clip_chars(&wide, 5), "åååå…");
    // max == 0: just the ellipsis for non-empty input.
    assert_eq!(clip_chars("x", 0), "…");
}
#[test]
fn clip_mirc_codes_keeps_short_topics_with_codes_intact() {
    // Short topics return untouched, codes and all.
    let s = "\u{2}#168\u{2} \u{3}12,5x\u{0f}";
    assert_eq!(clip_mirc_codes(s, 120), s);
    assert_eq!(clip_mirc_codes("", 120), "");
    assert_eq!(clip_mirc_codes("plain", 120), "plain");
    // Exactly `max` visible chars: no ellipsis, codes intact.
    let exact = format!("\u{3}4{}", "a".repeat(28));
    assert_eq!(strip_mirc_codes(&exact).chars().count(), 28);
    assert_eq!(clip_mirc_codes(&exact, 28), exact);
}

#[test]
fn clip_mirc_codes_clips_long_topics_keeping_styling() {
    let long = format!("\u{2}#big\u{2} {}", "x".repeat(500));
    let out = clip_mirc_codes(&long, 120);
    // max-1 + ellipsis; the leading bold toggle survives, and the ellipsis
    // resets to the default style.
    assert_eq!(strip_mirc_codes(&out).chars().count(), 120);
    assert!(out.starts_with("\u{2}#big\u{2} "));
    assert!(out.ends_with("\u{0f}…"));
    assert!(parse_mirc_codes(&out).iter().any(|s| s.bold));
}

#[test]
fn clip_mirc_codes_cut_inside_colored_run_stays_parseable() {
    // The cut lands inside a long color-12 run: kept text stays colored.
    let out = clip_mirc_codes(&format!("\u{3}12{}", "y".repeat(300)), 50);
    assert!(out.starts_with("\u{3}12"));
    assert_eq!(strip_mirc_codes(&out).chars().count(), 50);
    assert!(out.ends_with("\u{0f}…"));
    let segs = parse_mirc_codes(&out);
    assert!(!segs.is_empty());
    assert!(segs.iter().any(|s| s.color == Some(12)));
}

#[test]
fn join_translates_to_rfc_join() {
    assert_eq!(
        translate_slash("join #channel"),
        Some("JOIN #channel".into())
    );
    assert_eq!(
        translate_slash("join #channel key"),
        Some("JOIN #channel key".into())
    );
}

#[test]
fn list_translates_to_rfc_list() {
    assert_eq!(translate_slash("list"), Some("LIST".into()));
    assert_eq!(
        translate_slash("list #chan1,#chan2"),
        Some("LIST #chan1,#chan2".into())
    );
}

#[test]
fn msg_is_privmsg_with_colon_trailing() {
    assert_eq!(
        translate_slash("msg bob hello there"),
        Some("PRIVMSG bob :hello there".into())
    );
    assert_eq!(translate_slash("msg"), None);
}

#[test]
fn notice_is_colon_trailing() {
    assert_eq!(
        translate_slash("notice #chan hi all"),
        Some("NOTICE #chan :hi all".into())
    );
}

#[test]
fn nick_and_whois_pass_through() {
    assert_eq!(translate_slash("nick newname"), Some("NICK newname".into()));
    assert_eq!(translate_slash("whois bob"), Some("WHOIS bob".into()));
}

#[test]
fn away_uses_colon() {
    assert_eq!(
        translate_slash("away gone to lunch"),
        Some("AWAY :gone to lunch".into())
    );
    assert_eq!(translate_slash("away"), Some("AWAY :".into()));
}

#[test]
fn translate_slash_is_case_insensitive_and_passes_unknown_through() {
    // Command words are case-insensitive.
    assert_eq!(
        translate_slash("MSG bob hi"),
        Some("PRIVMSG bob :hi".into())
    );
    assert_eq!(
        translate_slash("Notice #chan hi"),
        Some("NOTICE #chan :hi".into())
    );
    // Unknown commands pass their arguments through verbatim, uppercased.
    assert_eq!(translate_slash("op bob"), Some("OP bob".into()));
    assert_eq!(translate_slash("quit"), Some("QUIT".into()));
    assert_eq!(
        translate_slash("KICK #chan bob :spam"),
        Some("KICK #chan bob :spam".into())
    );
    // NOTICE with no target is rejected like MSG.
    assert_eq!(translate_slash("notice"), None);
}

/// A pack named `filename`, #`pack` from `bot` on the test server.
fn test_pack(bot: &str, pack: u32, filename: &str) -> crate::xdcc::Pack {
    crate::xdcc::Pack {
        server: server_key("irc.test", "6667", false).into(),
        network: "irc.test".into(),
        channel: "#beast-xdcc".into(),
        bot: bot.into(),
        pack,
        filename: filename.into(),
        size: "1G".into(),
        size_bytes: 0,
        gets: 0,
        first_seen: 0,
        last_seen: 0,
    }
}

/// A finished download of `filename` from `peer`, as the Transfers view
/// lists it.
#[cfg(feature = "dcc")]
fn finished_download(
    app: &IrcApp,
    id: u64,
    peer: &str,
    filename: &str,
    status: DccTransferStatus,
) -> crate::dcc::DccTransfer {
    crate::dcc::DccTransfer {
        id: crate::ids::DccTransferId::new(id),
        peer: peer.into(),
        session: app.sessions[0].id,
        filename: filename.into(),
        path: filename.into(),
        size: 1000,
        received: 200,
        status,
        direction: DccDirection::Receive,
        cmd_tx: None,
        cmd_rx: None,
        listener_stop: None,
        started_at: None,
        last_sample: None,
        rate: 0.0,
    }
}

/// "Retry" on a failed XDCC download asks the same bot for the same pack
/// again and drops the failed row, which the bot's new offer replaces.
#[cfg(feature = "dcc")]
#[test]
fn retry_transfer_requests_the_failed_pack_again() {
    let mut app = IrcApp::for_test();
    let cmd_rx = wire_conn(&mut app);
    in_channel(&mut app, 0, "#beast-xdcc");
    app.xdcc.packs.push(test_pack("Bot-A", 7, "Other.mkv"));
    app.xdcc
        .packs
        .push(test_pack("Bot-A", 42, "Some Movie.mkv"));
    app.request_xdcc_pack(0);
    app.request_xdcc_pack(1);
    while cmd_rx.try_recv().is_ok() {}
    // the bot swapped the space for an underscore; the nick's case differs
    let t = finished_download(
        &app,
        1,
        "bot-a",
        "Some_Movie.mkv",
        DccTransferStatus::Failed("connection reset".into()),
    );
    app.dcc.transfers.push(t);

    assert_eq!(
        app.retry_request(&app.dcc.transfers[0]).map(|p| p.pack),
        Some(42)
    );
    assert!(app.retry_transfer(crate::ids::DccTransferId::new(1)));
    match cmd_rx.try_recv().unwrap() {
        crate::conn::Command::Send(raw) => {
            assert!(raw.contains("PRIVMSG Bot-A :xdcc send #42"), "raw: {raw}")
        }
        _ => panic!("expected a Send"),
    }
    assert!(app.dcc.transfers.is_empty(), "the failed row is replaced");
    // asked twice, remembered once
    assert_eq!(app.xdcc_requests.len(), 2);
}

/// Only a download that failed or was canceled, and came from a pack this
/// session asked for, can be retried — and an unmatched filename never
/// guesses between several packs from the same bot.
#[cfg(feature = "dcc")]
#[test]
fn retry_request_only_matches_a_failed_download_it_can_ask_for() {
    let mut app = IrcApp::for_test();
    let _cmd_rx = wire_conn(&mut app);
    in_channel(&mut app, 0, "#beast-xdcc");
    app.xdcc.packs.push(test_pack("Bot-A", 1, "a.mkv"));
    app.request_xdcc_pack(0);
    let failed = || DccTransferStatus::Failed("nope".into());

    // one request to the bot: a renamed file still finds it
    let t = finished_download(&app, 1, "Bot-A", "renamed.mkv", failed());
    assert_eq!(app.retry_request(&t).map(|p| p.pack), Some(1));
    let t = finished_download(&app, 1, "Bot-A", "a.mkv", DccTransferStatus::Canceled);
    assert!(app.retry_request(&t).is_some());

    for status in [DccTransferStatus::Done, DccTransferStatus::Active] {
        let t = finished_download(&app, 1, "Bot-A", "a.mkv", status);
        assert!(app.retry_request(&t).is_none());
    }
    let mut send = finished_download(&app, 1, "Bot-A", "a.mkv", failed());
    send.direction = DccDirection::Send;
    assert!(app.retry_request(&send).is_none());
    // a plain DCC offer from someone nobody asked
    let t = finished_download(&app, 1, "carol", "a.mkv", failed());
    assert!(app.retry_request(&t).is_none());

    // two requests to the bot: an unmatched name is ambiguous
    app.xdcc.packs.push(test_pack("Bot-A", 2, "b.mkv"));
    app.request_xdcc_pack(1);
    let t = finished_download(&app, 1, "Bot-A", "renamed.mkv", failed());
    assert!(app.retry_request(&t).is_none());
    let t = finished_download(&app, 1, "Bot-A", "A.MKV", failed());
    assert_eq!(app.retry_request(&t).map(|p| p.pack), Some(1));
}
