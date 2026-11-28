//! Inbound line routing, the registration banner and MOTD, and
//! server-view ping display.

use crate::app::tests::wire_conn;
use crate::app::IrcApp;
use crate::config::MotdDisplay;
#[cfg(feature = "dcc")]
use crate::dcc::{DccDirection, DccOfferKind, DccTransferStatus};
use crate::model::{ConversationActivity, Tab, DEFAULT_PREFIX_MODES};
use crate::transcript::MessageKind;

#[test]
fn connecting_does_not_switch_active_tab() {
    // The connection thread immediately emits Event::Connected in the
    // background, so draining it must NOT yank the view away.
    let mut app = IrcApp::for_test();
    app.ui.active = Tab::Connect;
    let (tx, rx) = std::sync::mpsc::channel();
    let (cmd_tx, _cmd_rx) = std::sync::mpsc::channel();
    app.sessions[0].conn = Some(crate::conn::Connection::from_channels(rx, cmd_tx));
    tx.send(crate::conn::Event::Connected(None)).unwrap();
    app.drain_events();
    assert!(app.sessions[0].connected);
    assert!(matches!(app.ui.active, Tab::Connect));
}

#[test]
fn transport_connect_is_not_yet_registered() {
    // Event::Connected fires as soon as NICK/USER are written — not
    // registration, so status must not claim "Connected" until 001 arrives.
    let mut app = IrcApp::for_test();
    let (tx, rx) = std::sync::mpsc::channel();
    let (cmd_tx, _cmd_rx) = std::sync::mpsc::channel();
    app.sessions[0].conn = Some(crate::conn::Connection::from_channels(rx, cmd_tx));
    tx.send(crate::conn::Event::Connected(None)).unwrap();
    app.drain_events();
    assert!(app.sessions[0].connected);
    assert!(!app.sessions[0].registered);
    assert_ne!(app.sessions[0].status, "Connected");
}

#[test]
fn welcome_001_marks_registered() {
    let mut app = IrcApp::for_test();
    app.sessions[0].connected = true;
    app.route_line(":server 001 tester :Welcome to the server\r\n");
    assert!(app.sessions[0].registered);
    assert_eq!(app.sessions[0].status, "Connected");
    assert_eq!(app.sessions[0].current_nick, "tester");
}

#[test]
fn nick_in_use_triggers_fallback_until_giving_up() {
    let mut app = IrcApp::for_test();
    app.sessions[0].original_nick = "mynick".into();
    let cmd_rx = crate::app::tests::wire_conn(&mut app);

    // First collision → try mynick_.
    app.route_line(":server 433 * mynick :Nickname is already in use\r\n");
    assert_eq!(app.sessions[0].nick_attempts, 1);
    assert_eq!(app.sessions[0].current_nick, "mynick_");
    match cmd_rx.try_recv().unwrap() {
        crate::conn::Command::Send(raw) => assert_eq!(raw, "NICK mynick_\r\n"),
        other => panic!("expected Send, got {other:?}"),
    }
    assert!(!app.sessions[0].registered);

    // Second collision → mynick1.
    app.route_line(":server 433 * mynick_ :Nickname is already in use\r\n");
    assert_eq!(app.sessions[0].nick_attempts, 2);
    assert_eq!(app.sessions[0].current_nick, "mynick1");
    match cmd_rx.try_recv().unwrap() {
        crate::conn::Command::Send(raw) => assert_eq!(raw, "NICK mynick1\r\n"),
        other => panic!("expected Send, got {other:?}"),
    }
}

#[test]
fn nick_in_use_gives_up_after_max_attempts() {
    let mut app = IrcApp::for_test();
    app.sessions[0].original_nick = "mynick".into();
    let cmd_rx = crate::app::tests::wire_conn(&mut app);
    // Exhaust all 6 fallback attempts, each sending a NICK.
    for _ in 0..6 {
        app.route_line(":server 433 * mynick :Nickname is already in use\r\n");
    }
    let sent: Vec<_> = cmd_rx.try_iter().collect();
    assert_eq!(sent.len(), 6);
    assert!(!app.sessions[0].registered);
    // The 7th collision reports a clear error instead of more NICKs.
    app.route_line(":server 433 * mynick :Nickname is already in use\r\n");
    assert!(cmd_rx.try_recv().is_err());
    assert!(app.sessions[0].status.contains("unavailable"));
}

#[test]
fn nick_fallback_leaves_the_configured_nick_for_the_next_reconnect() {
    let mut app = IrcApp::for_test();
    app.sessions[0].nick = "mynick".into();
    app.sessions[0].original_nick = "mynick".into();
    let _cmd_rx = crate::app::tests::wire_conn(&mut app);
    app.route_line(":server 433 * mynick :Nickname is already in use\r\n");
    assert_eq!(app.sessions[0].current_nick, "mynick_");
    assert_eq!(
        app.sessions[0].nick, "mynick",
        "a reconnect must try mynick again"
    );
}

#[test]
fn unavailable_or_erroneous_nick_during_registration_falls_back() {
    for numeric in ["437", "432"] {
        let mut app = IrcApp::for_test();
        app.sessions[0].original_nick = "mynick".into();
        let cmd_rx = crate::app::tests::wire_conn(&mut app);
        app.route_line(&format!(
            ":server {numeric} * mynick :Nick/channel is temporarily unavailable\r\n"
        ));
        match cmd_rx.try_recv().unwrap() {
            crate::conn::Command::Send(raw) => assert_eq!(raw, "NICK mynick_\r\n"),
            other => panic!("expected Send, got {other:?}"),
        }
    }
}

#[test]
fn ban_or_bad_password_stops_auto_reconnect() {
    for line in [
        ":server 465 tester :You are banned from this server\r\n",
        ":server 464 tester :Password incorrect\r\n",
        "ERROR :Closing Link: tester[1.2.3.4] (K-Lined: spam)\r\n",
    ] {
        let mut app = IrcApp::for_test();
        app.sessions[0].auto_reconnect = true;
        app.sessions[0].connected = true;
        let (tx, rx) = std::sync::mpsc::channel();
        let (cmd_tx, _cmd_rx) = std::sync::mpsc::channel();
        app.sessions[0].conn = Some(crate::conn::Connection::from_channels(rx, cmd_tx));
        app.route_line(line);
        tx.send(crate::conn::Event::Disconnected).unwrap();
        app.drain_events();
        assert!(
            !app.sessions[0].reconnect_pending,
            "must not reconnect after {line:?}"
        );
    }
}

#[test]
fn an_ordinary_closing_link_still_auto_reconnects() {
    let mut app = IrcApp::for_test();
    app.sessions[0].auto_reconnect = true;
    app.sessions[0].connected = true;
    let (tx, rx) = std::sync::mpsc::channel();
    let (cmd_tx, _cmd_rx) = std::sync::mpsc::channel();
    app.sessions[0].conn = Some(crate::conn::Connection::from_channels(rx, cmd_tx));
    app.route_line("ERROR :Closing Link: tester[1.2.3.4] (Ping timeout: 240 seconds)\r\n");
    tx.send(crate::conn::Event::Disconnected).unwrap();
    app.drain_events();
    assert!(app.sessions[0].reconnect_pending);
}

#[test]
fn disconnect_cancels_a_pending_reconnect() {
    let mut app = IrcApp::for_test();
    app.sessions[0].auto_reconnect = true;
    app.schedule_reconnect();
    assert!(app.sessions[0].reconnect_pending);
    app.sessions[0].disconnect();
    assert!(!app.sessions[0].reconnect_pending);
    assert_eq!(app.sessions[0].status, "Disconnected");
}

#[test]
fn registration_resets_the_reconnect_backoff() {
    let mut app = IrcApp::for_test();
    app.sessions[0].auto_reconnect = true;
    for _ in 0..5 {
        app.schedule_reconnect();
    }
    app.sessions[0].connected = true;
    app.route_line(":server 001 tester :Welcome\r\n");
    app.schedule_reconnect();
    assert_eq!(app.sessions[0].reconnect_delay.as_secs(), 2);
}

#[test]
fn bad_password_shows_error_not_connected() {
    let mut app = IrcApp::for_test();
    app.sessions[0].connected = true;
    app.route_line(":server 464 tester :Password incorrect\r\n");
    assert!(!app.sessions[0].registered);
    assert!(app.sessions[0].status.starts_with("Error:"));
}

#[test]
fn join_creates_channel_tab_and_adds_user() {
    let mut app = IrcApp::for_test();
    app.route_line(":tester!t@host JOIN #test\r\n");
    assert_eq!(app.sessions[0].channels.len(), 1);
    assert_eq!(app.sessions[0].channels[0].name, "#test");
    assert!(app.sessions[0].channels[0]
        .users
        .iter()
        .any(|u| u.nick == "tester"));
    // Newly created channel becomes the active tab.
    assert!(app.ui.active == app.channel_tab(0, 0));
}

#[test]
fn names_reply_populates_user_list() {
    let mut app = IrcApp::for_test();
    app.route_line(":tester!t@host JOIN #test\r\n");
    app.route_line(":server 353 tester = #test :@alice bob +carol\r\n");
    let mut users: Vec<String> = app.sessions[0].channels[0]
        .users
        .iter()
        .map(|u| u.display_with(DEFAULT_PREFIX_MODES))
        .collect();
    // tester is also present: the NAMES reply merged rather than replaced.
    users.sort_by_key(|u| u.trim_start_matches(['@', '+']).to_lowercase());
    assert_eq!(users, vec!["@alice", "bob", "+carol", "tester"]);
}

#[test]
fn server_chanmodes_keep_mode_arguments_aligned() {
    let mut app = IrcApp::for_test();
    app.route_line(
        ":server 005 tester PREFIX=(ov)@+ CHANMODES=eIbq,k,flj,CFLMPQRSTcgimnprstuz :are supported\r\n",
    );
    app.route_line(":tester!t@host JOIN #test\r\n");
    app.route_line(":server 353 tester = #test :alice\r\n");
    // Libera's +j takes "3:10"; without CHANMODES +o would have taken it
    app.route_line(":op!o@h MODE #test +jo 3:10 alice\r\n");
    assert_eq!(
        app.sessions[0].channels[0]
            .users
            .by_name("alice")
            .unwrap()
            .display_with(DEFAULT_PREFIX_MODES),
        "@alice"
    );
}

#[test]
fn mode_voice_and_op_update_user_status() {
    let mut app = IrcApp::for_test();
    app.route_line(":tester!t@host JOIN #test\r\n");
    app.route_line(":server 353 tester = #test :miky2020\r\n");
    assert_eq!(
        app.sessions[0].channels[0]
            .users
            .by_name("miky2020")
            .unwrap()
            .display_with(DEFAULT_PREFIX_MODES),
        "miky2020"
    );
    // +v grants voice…
    app.route_line(":bob-slad-inky!b@h MODE #test +v miky2020\r\n");
    assert_eq!(
        app.sessions[0].channels[0]
            .users
            .by_name("miky2020")
            .unwrap()
            .display_with(DEFAULT_PREFIX_MODES),
        "+miky2020"
    );
    // …then +o upgrades to operator (highest prefix wins).
    app.route_line(":bob-slad-inky!b@h MODE #test +o miky2020\r\n");
    assert_eq!(
        app.sessions[0].channels[0]
            .users
            .by_name("miky2020")
            .unwrap()
            .display_with(DEFAULT_PREFIX_MODES),
        "@miky2020"
    );
    // Removing op but keeping voice falls back to +.
    app.route_line(":bob-slad-inky!b@h MODE #test -o miky2020\r\n");
    assert_eq!(
        app.sessions[0].channels[0]
            .users
            .by_name("miky2020")
            .unwrap()
            .display_with(DEFAULT_PREFIX_MODES),
        "+miky2020"
    );
    // The transcript logged each change.
    assert!(app.sessions[0].channels[0]
        .transcript
        .iter_text()
        .any(|l| l.contains("sets mode: +v miky2020")));
    assert!(app.sessions[0].channels[0]
        .transcript
        .iter_text()
        .any(|l| l.contains("sets mode: +o miky2020")));
}

#[test]
fn combined_mode_message_updates_both_users() {
    let mut app = IrcApp::for_test();
    app.route_line(":tester!t@host JOIN #test\r\n");
    app.route_line(":server 353 tester = #test :@alice +bob\r\n");
    app.route_line(":op!o@h MODE #test -o+v alice bob\r\n");
    // alice lost op (her only status); bob gained voice.
    assert_eq!(
        app.sessions[0].channels[0]
            .users
            .by_name("alice")
            .unwrap()
            .display_with(DEFAULT_PREFIX_MODES),
        "alice"
    );
    assert_eq!(
        app.sessions[0].channels[0]
            .users
            .by_name("bob")
            .unwrap()
            .display_with(DEFAULT_PREFIX_MODES),
        "+bob"
    );
    assert!(app.sessions[0].channels[0]
        .transcript
        .iter_text()
        .any(|l| l.contains("sets mode: -o+v alice bob")));
}

#[test]
fn join_part_and_quit_update_membership() {
    let mut app = IrcApp::for_test();
    app.route_line(":tester!t@host JOIN #test\r\n");
    app.route_line(":server 353 tester = #test :tester alice bob\r\n");
    // Another user joins.
    app.route_line(":carol!c@h JOIN #test\r\n");
    assert!(app.sessions[0].channels[0]
        .users
        .iter()
        .any(|u| u.matches("carol")));
    // carol parts.
    app.route_line(":carol!c@h PART #test\r\n");
    assert!(!app.sessions[0].channels[0]
        .users
        .iter()
        .any(|u| u.matches("carol")));
    // alice quits entirely.
    app.route_line(":alice!a@h QUIT :bye\r\n");
    assert!(!app.sessions[0].channels[0]
        .users
        .iter()
        .any(|u| u.matches("alice")));
}

/// A join/part/quit/nick-change line's leading nick is recorded as the
/// transcript message's structured `source`, not baked into the body text,
/// so a frontend can attach a right-click context menu to it.
#[test]
fn membership_events_record_their_nick_as_the_message_source() {
    let mut app = IrcApp::for_test();
    app.route_line(":tester!t@host JOIN #test\r\n");
    app.route_line(":server 353 tester = #test :tester alice bob\r\n");
    app.route_line(":alice!a@h JOIN #test\r\n");
    app.route_line(":alice!a@h NICK alicia\r\n");
    app.route_line(":bob!b@h PART #test\r\n");
    app.route_line(":alicia!a@h QUIT :bye\r\n");

    let events: Vec<_> = app.sessions[0].channels[0]
        .transcript
        .iter()
        .filter(|m| m.kind == MessageKind::Event)
        .map(|m| (m.source.as_deref(), &*m.body))
        .collect();

    assert!(events.contains(&(Some("alice"), "alice joined")));
    assert!(events.contains(&(Some("alice"), "alice is now known as alicia")));
    assert!(events.contains(&(Some("bob"), "bob left")));
    assert!(events.contains(&(Some("alicia"), "alicia quit (bye)")));
}

#[test]
fn quit_only_announced_in_channels_where_user_present() {
    let mut app = IrcApp::for_test();
    // Two channels; bob is only in #one.
    app.route_line(":tester!t@host JOIN #one\r\n");
    app.route_line(":tester!t@host JOIN #two\r\n");
    app.route_line(":server 353 tester = #one :tester bob\r\n");
    app.route_line(":server 353 tester = #two :tester\r\n");
    // bob quits.
    app.route_line(":bob!b@h QUIT :bye\r\n");
    // Removed and announced in #one…
    assert!(!app.sessions[0].channels[0]
        .users
        .iter()
        .any(|u| u.matches("bob")));
    assert!(app.sessions[0].channels[0]
        .transcript
        .iter_text()
        .any(|l| l.contains("bob quit") && l.contains("bye")));
    // …but NOT in #two, where bob was never present.
    assert!(!app.sessions[0].channels[1]
        .transcript
        .iter_text()
        .any(|l| l.contains("bob quit")));
}

#[test]
fn nick_change_renames_user_in_channels() {
    let mut app = IrcApp::for_test();
    app.route_line(":tester!t@host JOIN #test\r\n");
    app.route_line(":server 353 tester = #test :tester alice\r\n");
    app.route_line(":alice!a@h NICK :alicenew\r\n");
    let users = &app.sessions[0].channels[0].users;
    assert!(!users.iter().any(|u| u.matches("alice")));
    assert!(users.iter().any(|u| u.matches("alicenew")));
}

#[test]
fn a_replayed_pm_of_our_own_lands_in_the_recipients_dm() {
    let mut app = IrcApp::for_test();
    let log_before = app.sessions[0].log.len();
    app.route_line(":tester!t@h PRIVMSG bob :hello from me\r\n");
    let dms = &app.sessions[0].dms;
    assert_eq!(dms.len(), 1);
    assert_eq!(dms[0].nick, "bob");
    assert!(dms[0]
        .transcript
        .iter_text()
        .any(|l| l.contains("hello from me")));
    // our own words are not new activity
    assert_eq!(dms[0].activity, ConversationActivity::None);
    assert_eq!(app.sessions[0].log.len(), log_before);

    // and bob's reply joins the same tab
    app.route_line(":bob!b@h PRIVMSG tester :hi back\r\n");
    assert_eq!(app.sessions[0].dms.len(), 1);
    assert!(app.sessions[0].dms[0]
        .transcript
        .iter_text()
        .any(|l| l.contains("hi back")));
}

#[test]
fn a_pm_flood_from_many_nicks_opens_a_bounded_number_of_tabs() {
    let mut app = IrcApp::for_test();
    for i in 0..60 {
        app.route_line(&format!(":bot{i}!b@h PRIVMSG tester :spam\r\n"));
    }
    assert_eq!(app.sessions[0].dms.len(), 50);
    let log: Vec<String> = app.sessions[0].log.iter_text().collect();
    let hints = log
        .iter()
        .filter(|l| l.contains("private conversations are open"))
        .count();
    assert_eq!(hints, 1, "{log:?}");
    assert!(log
        .iter()
        .any(|l| l.contains("bot59") && l.contains("spam")));
    // a sender that already has a tab still reaches it
    app.route_line(":bot0!b@h PRIVMSG tester :again\r\n");
    assert!(app.sessions[0].dms[0]
        .transcript
        .iter_text()
        .any(|l| l.contains("again")));
}

#[test]
fn nick_change_into_an_open_dm_merges_the_two() {
    let mut app = IrcApp::for_test();
    app.route_line(":bob!b@h PRIVMSG tester :hi from bob\r\n");
    app.route_line(":robert!r@h PRIVMSG tester :hi from robert\r\n");
    assert_eq!(app.sessions[0].dms.len(), 2);
    let survivor = app.sessions[0].dms[1].id;
    app.ui.active = app.private_tab(0, 0);

    app.route_line(":bob!b@h NICK :Robert\r\n");

    let dms = &app.sessions[0].dms;
    assert_eq!(dms.len(), 1, "one tab per person");
    assert_eq!(dms[0].id, survivor);
    let lines: Vec<String> = dms[0].transcript.iter_text().collect();
    assert!(lines.iter().any(|l| l.contains("hi from bob")), "{lines:?}");
    assert!(
        lines.iter().any(|l| l.contains("hi from robert")),
        "{lines:?}"
    );
    assert!(lines
        .last()
        .is_some_and(|l| l.contains("bob is now known as Robert")));
    assert!(app.ui.active == Tab::Private(app.sessions[0].id, survivor));
}

#[test]
fn nick_case_change_keeps_its_dm() {
    let mut app = IrcApp::for_test();
    app.route_line(":bob!b@h PRIVMSG tester :hi\r\n");
    app.route_line(":bob!b@h NICK :Bob\r\n");
    assert_eq!(app.sessions[0].dms.len(), 1);
    assert_eq!(app.sessions[0].dms[0].nick, "Bob");
}

#[test]
fn rename_only_announced_in_channels_where_user_present() {
    let mut app = IrcApp::for_test();
    // Two channels; alice is only in #one.
    app.route_line(":tester!t@host JOIN #one\r\n");
    app.route_line(":tester!t@host JOIN #two\r\n");
    app.route_line(":server 353 tester = #one :tester alice\r\n");
    app.route_line(":server 353 tester = #two :tester\r\n");
    app.route_line(":alice!a@h NICK :alicenew\r\n");
    // Renamed and announced in #one…
    assert!(!app.sessions[0].channels[0]
        .users
        .iter()
        .any(|u| u.matches("alice")));
    assert!(app.sessions[0].channels[0]
        .users
        .iter()
        .any(|u| u.matches("alicenew")));
    assert!(app.sessions[0].channels[0]
        .transcript
        .iter_text()
        .any(|l| l.contains("alice is now known as alicenew")));
    // …but NOT in #two, where alice was never present.
    assert!(!app.sessions[0].channels[1]
        .users
        .iter()
        .any(|u| u.matches("alicenew")));
    assert!(!app.sessions[0].channels[1]
        .transcript
        .iter_text()
        .any(|l| l.contains("is now known as")));
}

#[test]
fn privmsg_to_channel_routes_to_channel_not_server_log() {
    let mut app = IrcApp::for_test();
    app.route_line(":tester!t@host JOIN #test\r\n");
    let log_len = app.sessions[0].log.len();
    app.route_line(":alice!a@host PRIVMSG #test :hello everyone\r\n");
    // Channel transcript got the message; server log untouched.
    assert!(app.sessions[0].channels[0]
        .transcript
        .iter_text()
        .any(|l| l.contains("hello everyone")));
    assert_eq!(app.sessions[0].log.len(), log_len);
}

#[test]
fn background_channel_activity_distinguishes_messages_mentions_and_read_state() {
    let mut app = IrcApp::for_test();
    app.route_line(":tester!t@host JOIN #test\r\n");
    app.activate_tab(app.session_tab(0));

    app.route_line(":alice!a@host PRIVMSG #test :hello everyone\r\n");
    assert_eq!(
        app.sessions[0].channels[0].activity,
        ConversationActivity::Message
    );
    assert!(!app.attention_pending);

    app.route_line(":alice!a@host PRIVMSG #test :hey, TeStEr!\r\n");
    assert_eq!(
        app.sessions[0].channels[0].activity,
        ConversationActivity::Mention
    );
    assert!(app.attention_pending);

    app.activate_tab(app.channel_tab(0, 0));
    assert_eq!(
        app.sessions[0].channels[0].activity,
        ConversationActivity::None
    );
}

#[test]
fn background_server_activity_ignores_status_lines_and_clears_when_read() {
    let mut app = IrcApp::for_test();
    app.route_line(":tester!t@host JOIN #test\r\n");
    app.activate_tab(app.channel_tab(0, 0));

    // Server lifecycle/operator traffic must not create a chat bubble.
    app.route_line(":server WALLOPS :maintenance tonight\r\n");
    assert_eq!(app.sessions[0].activity, ConversationActivity::None);

    // A text message routed to the server view creates the same activity
    // state as a background channel/DM message.
    app.route_line(":alice!a@host PRIVMSG $*.example :hello operators\r\n");
    assert_eq!(app.sessions[0].activity, ConversationActivity::Message);

    app.activate_tab(app.session_tab(0));
    assert_eq!(app.sessions[0].activity, ConversationActivity::None);
}

/// The nick is stored beside the body rather than baked into it, so a
/// frontend aligns however it likes and no message's stored text is ever
/// affected by another nick's length (e.g. `[MG]-X265|EU|S|PixieBCake`).
#[test]
fn a_long_nick_does_not_touch_other_messages() {
    let mut app = IrcApp::for_test();
    app.route_line(
        ":tester!t@host JOIN #test
",
    );
    app.route_line(
        ":short!a@host PRIVMSG #test :first
",
    );
    app.route_line(
        ":[MG]-X265|EU|S|PixieBCake!b@host PRIVMSG #test :second
",
    );
    app.route_line(
        ":short!a@host PRIVMSG #test :third
",
    );
    let t = &app.sessions[0].channels[0].transcript;
    let msgs: Vec<_> = t.iter().filter(|m| m.kind == MessageKind::Chat).collect();
    assert_eq!(msgs.len(), 3);
    // Every body is exactly what was sent, no padding either side of the long nick.
    assert_eq!(&*msgs[0].body, "first");
    assert_eq!(&*msgs[1].body, "second");
    assert_eq!(&*msgs[2].body, "third");
    assert_eq!(msgs[1].source.as_deref(), Some("[MG]-X265|EU|S|PixieBCake"));
}

#[test]
fn ensure_dm_opens_a_private_tab() {
    let mut app = IrcApp::for_test();
    let idx = app.ensure_dm("bob");
    assert_eq!(idx, app.sessions[0].dms[0].id);
    assert_eq!(app.sessions[0].dms.len(), 1);
    assert_eq!(app.sessions[0].dms[0].nick, "bob");
    assert!(app.ui.active == app.private_tab(0, 0));
    // Re-opening an existing DM reuses the tab (no duplicate).
    let idx2 = app.ensure_dm("BOB");
    assert_eq!(idx2, idx);
    assert_eq!(app.sessions[0].dms.len(), 1);
}

#[test]
fn incoming_privmsg_routes_into_open_dm() {
    let mut app = IrcApp::for_test();
    app.ensure_dm("alice");
    let log_len = app.sessions[0].log.len();
    app.route_line(":alice!a@host PRIVMSG tester :hi there\r\n");
    assert!(app.sessions[0].dms[0]
        .transcript
        .iter_text()
        .any(|l| l.contains("hi there")));
    // Not duplicated into the server log.
    assert_eq!(app.sessions[0].log.len(), log_len);
}

#[test]
fn incoming_privmsg_to_self_opens_tab_in_background() {
    let mut app = IrcApp::for_test();
    app.route_line(":bob-slad-inky!b@h PRIVMSG tester :message\r\n");
    // A tab named after the sender opens, containing the message...
    assert_eq!(app.sessions[0].dms.len(), 1);
    assert_eq!(app.sessions[0].dms[0].nick, "bob-slad-inky");
    assert!(app.sessions[0].dms[0]
        .transcript
        .iter_text()
        .any(|l| l.contains("message")));
    // ...but the active tab is NOT yanked away from the current one.
    assert!(app.ui.active == app.session_tab(0));
    // The background tab carries an unread marker so it still shows up.
    assert_eq!(app.unread_for(&app.private_tab(0, 0)), 1);
    // Nothing was dumped into the server log.
    assert!(app.sessions[0].log.is_empty());
}

#[test]
fn incoming_dm_does_not_steal_focus_from_channel() {
    let mut app = IrcApp::for_test();
    app.route_line(":tester!t@host JOIN #test\r\n");
    app.activate_tab(app.channel_tab(0, 0));
    app.route_line(":alice!a@h PRIVMSG tester :first\r\n");
    // The DM tab opened in the background; focus stays on the channel.
    assert!(app.ui.active == app.channel_tab(0, 0));
    assert_eq!(app.unread_for(&app.private_tab(0, 0)), 1);
    // A second message bumps the unread marker.
    app.route_line(":alice!a@h PRIVMSG tester :second\r\n");
    assert_eq!(app.unread_for(&app.private_tab(0, 0)), 2);
    // Switching to the tab clears the marker.
    app.activate_tab(app.private_tab(0, 0));
    assert_eq!(app.unread_for(&app.private_tab(0, 0)), 0);
}

#[test]
fn privmsg_to_unrelated_target_stays_in_server_log() {
    // No tab to route to, so it falls back to the server log.
    let mut app = IrcApp::for_test();
    app.route_line(":alice!a@host PRIVMSG #elsewhere :hello\r\n");
    assert!(app.sessions[0].dms.is_empty());
    assert!(app.sessions[0].log.iter_text().any(|l| l.contains("hello")));
}

#[test]
fn dm_tab_sends_privmsg_and_echoes() {
    let mut app = IrcApp::for_test();
    // Wired so the "sends" half of this test's name is actually verified.
    let cmd_rx = wire_conn(&mut app);
    app.ensure_dm("bob");
    app.ui.input = "how are you?".into();
    app.handle_input();
    match cmd_rx.try_recv().expect("a PRIVMSG should have been sent") {
        crate::conn::Command::Send(l) => assert_eq!(l, "PRIVMSG bob :how are you?\r\n"),
        other => panic!("expected Send, got {other:?}"),
    }
    assert!(app.sessions[0].dms[0]
        .transcript
        .iter_text()
        .any(|l| l.contains("how are you?")));
}

#[test]
fn close_channel_tab_removes_it_and_fixes_active_index() {
    let mut app = IrcApp::for_test();
    app.ensure_channel("#one", "a");
    app.ensure_channel("#two", "b");
    app.ensure_channel("#three", "c");
    // active is Channel(2) (the last created).
    app.close_tab(app.channel_tab(0, 1)); // close "#two"
    assert_eq!(app.sessions[0].channels.len(), 2);
    assert_eq!(app.sessions[0].channels[0].name, "#one");
    assert_eq!(app.sessions[0].channels[1].name, "#three");
    // The active tab was after the closed one, so its index shifted down.
    assert!(app.ui.active == app.channel_tab(0, 1));
}

#[test]
fn close_active_last_channel_tab_falls_back_to_server() {
    let mut app = IrcApp::for_test();
    app.ensure_channel("#one", "a");
    app.ensure_channel("#two", "b");
    // active is Channel(1). Closing it leaves no tab at that index.
    app.close_tab(app.channel_tab(0, 1));
    assert_eq!(app.sessions[0].channels.len(), 1);
    assert!(app.ui.active == app.session_tab(0));
}

#[test]
fn close_dm_tab_removes_it_and_fixes_active_index() {
    let mut app = IrcApp::for_test();
    app.ensure_dm("alice");
    app.ensure_dm("bob");
    // active is Private(1).
    app.close_tab(app.private_tab(0, 0)); // close "alice"
    assert_eq!(app.sessions[0].dms.len(), 1);
    assert_eq!(app.sessions[0].dms[0].nick, "bob");
    assert!(app.ui.active == app.private_tab(0, 0));
}

#[test]
fn close_server_tab_disconnects_and_clears_every_other_tab() {
    let mut app = IrcApp::for_test();
    app.ensure_channel("#one", "a");
    app.ensure_dm("alice");
    app.ui.active = app.session_tab(0);
    app.close_tab(app.session_tab(0));
    // Removes the whole session: channels, DMs, and the Server tab itself.
    assert!(app.sessions.is_empty());
    assert!(matches!(app.ui.active, Tab::Connect));
}

#[cfg(feature = "dcc")]
#[test]
fn unread_for_dcc_counts_offers_and_active_transfers() {
    let mut app = IrcApp::for_test();
    assert_eq!(app.unread_for(&Tab::Dcc), 0);

    let session = app.sessions[0].id;
    app.dcc.pending_offers.push(crate::dcc::DccOffer {
        id: crate::ids::DccOfferId::new(0),
        session,
        peer: "bob".into(),
        kind: DccOfferKind::Chat,
        ip: std::net::Ipv4Addr::LOCALHOST,
        port: 1234,
        token: None,
    });
    assert_eq!(app.unread_for(&Tab::Dcc), 1, "one pending offer");

    app.dcc.transfers.push(crate::dcc::DccTransfer {
        id: crate::ids::DccTransferId::new(1),
        peer: "bob".into(),
        session,
        filename: "a.bin".into(),
        path: "a.bin".into(),
        size: 100,
        received: 0,
        status: DccTransferStatus::Active,
        direction: DccDirection::Receive,
        cmd_tx: None,
        cmd_rx: None,
        listener_stop: None,
        started_at: None,
        last_sample: None,
        rate: 0.0,
    });
    assert_eq!(app.unread_for(&Tab::Dcc), 2, "offer + one active transfer");

    // Finished transfers don't count as "active".
    app.dcc.transfers[0].status = DccTransferStatus::Done;
    assert_eq!(app.unread_for(&Tab::Dcc), 1, "offer only, transfer is done");

    app.dcc.pending_offers.clear();
    assert_eq!(app.unread_for(&Tab::Dcc), 0);
}

#[test]
fn connect_banner_002_003_004_renders_labeled() {
    let mut app = IrcApp::for_test();
    app.route_line(
        ":server 002 tester :Your host is irc.example.net, running version example-1.0\r\n",
    );
    app.route_line(":server 003 tester :This server was created Tue Jan 1 2024\r\n");
    app.route_line(":server 004 tester irc.example.net example-1.0 iow nt\r\n");
    assert!(app.sessions[0]
        .log
        .iter_text()
        .any(|l| l.contains("Your host is irc.example.net")));
    assert!(app.sessions[0]
        .log
        .iter_text()
        .any(|l| l.contains("This server was created")));
    assert!(app.sessions[0]
        .log
        .iter_text()
        .any(|l| l.contains("Server info: irc.example.net example-1.0 iow nt")));
}

#[test]
fn lusers_251_252_render_readably() {
    let mut app = IrcApp::for_test();
    app.route_line(":server 251 tester :There are 42 users and 3 invisible on 2 servers\r\n");
    app.route_line(":server 252 tester 5 :operator(s) online\r\n");
    assert!(app.sessions[0]
        .log
        .iter_text()
        .any(|l| l.contains("There are 42 users")));
    assert!(app.sessions[0]
        .log
        .iter_text()
        .any(|l| l.contains("5 operator(s) online")));
}

#[test]
fn motd_accumulates_and_completes() {
    let mut app = IrcApp::for_test();
    app.route_line(":server 375 tester :- irc.example.net Message of the day -\r\n");
    app.route_line(":server 372 tester :- Welcome to ExampleNet!\r\n");
    app.route_line(":server 372 tester :- Please read the rules.\r\n");
    assert_eq!(app.sessions[0].motd.len(), 2);
    app.route_line(":server 376 tester :End of /MOTD command.\r\n");
    assert_eq!(app.sessions[0].motd.len(), 2);
    assert_eq!(app.sessions[0].motd[0], "- Welcome to ExampleNet!");
    assert!(app.sessions[0]
        .log
        .iter_text()
        .any(|l| l.contains("Message of the day received (2")));
}

#[test]
fn no_motd_422_logs_note() {
    let mut app = IrcApp::for_test();
    app.route_line(":server 422 tester :MOTD File is missing\r\n");
    assert!(app.sessions[0].motd.is_empty());
    assert!(app.sessions[0]
        .log
        .iter_text()
        .any(|l| l.contains("No message of the day")));
}

#[test]
fn ping_hidden_by_default_and_shown_when_enabled() {
    let mut app = IrcApp::for_test();
    app.route_line(":irc.test PING :keepalive42\r\n");
    assert!(
        !app.sessions[0].log.iter_text().any(|l| l.contains("PING")),
        "pings must stay out of the server log by default"
    );
    app.ui.show_pings = true;
    app.route_line(":irc.test PING :keepalive43\r\n");
    assert_eq!(
        app.sessions[0].log.last().map(|m| m.text()).as_deref(),
        Some("*** PING from irc.test: keepalive43")
    );
}

#[test]
fn ping_without_prefix_logs_payload_only() {
    let mut app = IrcApp::for_test();
    app.ui.show_pings = true;
    app.route_line("PING :token\r\n");
    assert_eq!(
        app.sessions[0].log.last().map(|m| m.text()).as_deref(),
        Some("*** PING token")
    );
}

#[test]
fn motd_tab_mode_opens_motd_tab() {
    let mut app = IrcApp::for_test();
    app.ui.motd_display = MotdDisplay::Tab;
    app.route_line(":server 375 tester :- irc.example.net Message of the day -\r\n");
    app.route_line(":server 372 tester :- Welcome to ExampleNet!\r\n");
    app.route_line(":server 376 tester :End of /MOTD command.\r\n");
    assert!(app.sessions[0].motd_open);
    assert_eq!(app.sessions[0].motd.len(), 1);
    // An empty MOTD does not open the tab.
    app.sessions[0].motd_open = false;
    app.sessions[0].motd.clear();
    app.route_line(":server 376 tester :End of /MOTD command.\r\n");
    assert!(!app.sessions[0].motd_open);
}

#[test]
fn motd_panel_mode_keeps_tab_closed() {
    let mut app = IrcApp::for_test();
    app.ui.motd_display = MotdDisplay::Panel;
    app.route_line(":server 375 tester :- irc.example.net Message of the day -\r\n");
    app.route_line(":server 372 tester :- Welcome to ExampleNet!\r\n");
    app.route_line(":server 376 tester :End of /MOTD command.\r\n");
    assert!(!app.sessions[0].motd_open);
    assert!(
        !app.sessions[0]
            .log
            .iter_text()
            .any(|l| l.contains("Welcome")),
        "panel mode must not write MOTD lines into the server text"
    );
}

#[test]
fn motd_inline_mode_writes_lines_into_server_text() {
    let mut app = IrcApp::for_test();
    app.ui.motd_display = MotdDisplay::Inline;
    app.route_line(":server 375 tester :- irc.example.net Message of the day -\r\n");
    app.route_line(":server 372 tester :- Welcome to ExampleNet!\r\n");
    app.route_line(":server 372 tester :- Please read the rules.\r\n");
    app.route_line(":server 376 tester :End of /MOTD command.\r\n");
    assert!(app.sessions[0]
        .log
        .iter_text()
        .any(|l| l == "- Welcome to ExampleNet!"));
    assert!(app.sessions[0]
        .log
        .iter_text()
        .any(|l| l == "- Please read the rules."));
    // Still accumulated separately, so the count/panel logic keeps working.
    assert_eq!(app.sessions[0].motd.len(), 2);
    assert!(!app.sessions[0].motd_open);
}

#[test]
fn closing_motd_tab_returns_to_server_tab() {
    let mut app = IrcApp::for_test();
    app.sessions[0].motd_open = true;
    app.sessions[0].motd = vec!["- Welcome".into()];
    app.ui.active = app.motd_tab(0);
    app.close_tab(app.motd_tab(0));
    assert!(!app.sessions[0].motd_open);
    assert!(app.ui.active == app.session_tab(0));
}

/// A message typed with no connection must not appear as though delivered:
/// the echo is conditional on `send_line` reporting the line actually reached
/// the connection thread.
#[test]
fn a_channel_message_is_not_echoed_when_nothing_was_sent() {
    let mut app = IrcApp::for_test();
    app.ensure_channel("#rust", "tester");
    app.ui.active = app.channel_tab(0, 0);
    // No `wire_conn`: `sessions[0].conn` is None, as after a drop.
    let before = app.sessions[0].channels[0].transcript.len();

    app.ui.input = "did this send?".into();
    app.handle_input();

    let t = &app.sessions[0].channels[0].transcript;
    assert_eq!(
        t.len(),
        before + 1,
        "exactly one line should have been added"
    );
    let last = t.last().unwrap().text();
    assert!(
        last.contains("not sent"),
        "expected a failure notice, got {last:?}"
    );
    assert!(
        !t.iter().any(|m| m.text().contains("did this send?")),
        "the unsent message must not appear as delivered"
    );
}

/// The same message with a live connection is sent and echoed as before.
#[test]
fn a_channel_message_is_echoed_when_it_was_sent() {
    let mut app = IrcApp::for_test();
    let cmd_rx = wire_conn(&mut app);
    app.ensure_channel("#rust", "tester");
    app.ui.active = app.channel_tab(0, 0);

    app.ui.input = "hello there".into();
    app.handle_input();

    match cmd_rx.try_recv().expect("a line should have been sent") {
        crate::conn::Command::Send(l) => {
            assert_eq!(l, "PRIVMSG #rust :hello there\r\n");
        }
        other => panic!("expected Send, got {other:?}"),
    }
    let t = &app.sessions[0].channels[0].transcript;
    assert_eq!(t.last().unwrap().text(), "<tester> hello there");
}

/// A DM behaves the same way.
#[test]
fn a_dm_is_not_echoed_when_nothing_was_sent() {
    let mut app = IrcApp::for_test();
    // A DM tab opens when a message arrives from someone.
    app.route_line(":bob!b@h PRIVMSG tester :hi\r\n");
    let dm = app.sessions[0].dm_index("bob").expect("a dm tab");
    app.ui.active = app.private_tab(0, dm);

    app.ui.input = "are you there?".into();
    app.handle_input();

    let t = &app.sessions[0].dms[dm].transcript;
    assert!(
        !t.iter().any(|m| m.text().contains("are you there?")),
        "the unsent DM must not appear as delivered"
    );
    assert!(t.last().unwrap().text().contains("not sent"));
}

#[test]
fn flood_yields_to_other_sessions_and_requests_another_tick() {
    use crate::conn::{Connection, Event, Identity};
    use crate::session::ServerSession;
    use std::sync::mpsc::channel;
    let mut app = IrcApp::for_test();
    app.ui.save_channel_history = false;
    let id = app.next_session_id.alloc();
    app.sessions.push(ServerSession::new(
        id,
        "second".into(),
        "second".into(),
        "6667".into(),
        false,
        Identity::default(),
        false,
    ));
    let mut producers = Vec::new();
    for session in &mut app.sessions {
        let (tx, rx) = channel();
        let (cmd_tx, _) = channel();
        session.conn = Some(Connection::from_channels(rx, cmd_tx));
        producers.push(tx);
    }
    for _ in 0..2000 {
        producers[0]
            .send(Event::Line {
                raw: "flood".into(),
                message: None,
            })
            .unwrap();
    }
    producers[1]
        .send(Event::Line {
            raw: "secondary".into(),
            message: None,
        })
        .unwrap();
    let hints = app.tick();
    assert_eq!(hints.repaint_after, Some(std::time::Duration::ZERO));
    assert!(app.sessions[0].log.len() < 2000);
    // Round-robin guarantees the second server starts the next tick's slice.
    app.tick();
    assert!(app.sessions[1]
        .log
        .iter_text()
        .any(|l| l.contains("secondary")));
    for _ in 0..100 {
        if !app.drain_events() {
            break;
        }
    }
    assert_eq!(app.sessions[0].log.len(), 2000);
}

#[test]
fn join_with_a_key_opens_only_the_channel_tab() {
    let mut app = IrcApp::for_test();
    let cmd_rx = crate::app::tests::wire_conn(&mut app);
    app.run_slash_command("join #secret hunter2");
    let names: Vec<&str> = app.sessions[0]
        .channels
        .iter()
        .map(|c| c.name.as_str())
        .collect();
    assert_eq!(names, vec!["#secret"]);
    match cmd_rx.try_recv().unwrap() {
        crate::conn::Command::Send(raw) => assert_eq!(raw, "JOIN #secret hunter2\r\n"),
        other => panic!("expected Send, got {other:?}"),
    }
}

#[test]
fn reconnecting_a_reused_session_picks_up_the_edited_password() {
    let mut app = IrcApp::for_test();
    app.host = "127.0.0.1".into();
    app.port = "1".into();
    app.tls = false;
    app.password = "old".into();
    app.do_connect();
    let si = app.sessions.len() - 1;
    assert_eq!(app.sessions[si].password, "old");
    app.sessions[si].conn = None;
    app.sessions[si].connecting = false;
    app.password = "new".into();
    app.do_connect();
    assert_eq!(app.sessions.len() - 1, si, "the session is reused");
    assert_eq!(app.sessions[si].password, "new");
}
