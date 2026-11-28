//! IRCv3 on the session side: capability tracking, away-notify,
//! account-notify, extended-join, chghost, invite-notify, netsplit and
//! netjoin batches, TAGMSG and standard replies.

use crate::app::IrcApp;

/// A session in `#test` with alice and bob, every capability acknowledged.
fn joined() -> IrcApp {
    let mut app = IrcApp::for_test();
    app.route_line(
        ":srv CAP tester ACK :server-time multi-prefix away-notify account-notify \
         extended-join chghost invite-notify batch\r\n",
    );
    app.route_line(":tester!t@host JOIN #test * :T\r\n");
    app.route_line(":server 353 tester = #test :@alice bob\r\n");
    app
}

fn log(app: &IrcApp) -> Vec<String> {
    app.sessions[0].log.iter_text().collect()
}

fn channel(app: &IrcApp) -> Vec<String> {
    app.sessions[0].channels[0].transcript.iter_text().collect()
}

#[test]
fn acknowledged_capabilities_are_tracked_and_logged_once() {
    let mut app = IrcApp::for_test();
    app.route_line(":srv CAP * LS :sasl server-time away-notify\r\n");
    assert!(log(&app).is_empty(), "LS is plumbing: {:?}", log(&app));
    app.route_line(":srv CAP tester ACK :server-time away-notify\r\n");
    assert!(app.sessions[0].has_cap("server-time"));
    assert!(app.sessions[0].has_cap("AWAY-NOTIFY"));
    assert!(!app.sessions[0].has_cap("sasl"));
    // an ACK repeating what is already on adds nothing
    app.route_line(":srv CAP tester ACK :away-notify\r\n");
    assert_eq!(app.sessions[0].caps, vec!["server-time", "away-notify"]);
    assert_eq!(
        log(&app),
        vec!["*** Capabilities enabled: server-time away-notify"]
    );
}

#[test]
fn a_refused_request_is_logged() {
    let mut app = IrcApp::for_test();
    app.route_line(":srv CAP tester NAK :chghost batch\r\n");
    assert!(app.sessions[0].caps.is_empty());
    assert_eq!(
        log(&app),
        vec!["*** The server refused capabilities: chghost batch"]
    );
}

#[test]
fn a_withdrawn_capability_takes_its_member_state_with_it() {
    let mut app = joined();
    app.route_line(":bob!b@h AWAY :lunch\r\n");
    app.route_line(":bob!b@h ACCOUNT bobacct\r\n");
    app.route_line(":srv CAP tester DEL :away-notify\r\n");
    assert!(!app.sessions[0].has_cap("away-notify"));
    let bob = app.sessions[0].channels[0].users.by_name("bob").unwrap();
    assert!(!bob.away, "no longer tracked, so no longer shown");
    assert_eq!(bob.account.as_deref(), Some("bobacct"));
    assert!(log(&app).contains(&"*** Capabilities withdrawn: away-notify".to_string()));
    // a DEL for something never enabled says nothing
    let before = log(&app).len();
    app.route_line(":srv CAP tester DEL :sasl\r\n");
    assert_eq!(log(&app).len(), before);
}

#[test]
fn an_ack_with_a_minus_turns_the_capability_off() {
    let mut app = joined();
    app.route_line(":srv CAP tester ACK :-chghost\r\n");
    assert!(!app.sessions[0].has_cap("chghost"));
    assert!(app.sessions[0].has_cap("batch"));
}

#[test]
fn away_notify_marks_the_member_and_tells_an_open_dm() {
    let mut app = joined();
    app.route_line(":bob!b@h PRIVMSG tester :hi\r\n");
    let generation = app.sessions[0].channels[0].users_generation;
    app.route_line(":bob!b@h AWAY :gone fishing\r\n");
    assert!(
        app.sessions[0].channels[0]
            .users
            .by_name("bob")
            .unwrap()
            .away
    );
    assert_ne!(
        app.sessions[0].channels[0].users_generation, generation,
        "the nick list must redraw"
    );
    // repeated: nothing new to say
    app.route_line(":bob!b@h AWAY :still fishing\r\n");
    app.route_line(":bob!b@h AWAY\r\n");
    assert!(
        !app.sessions[0].channels[0]
            .users
            .by_name("bob")
            .unwrap()
            .away
    );
    let dm: Vec<String> = app.sessions[0].dms[0].transcript.iter_text().collect();
    assert_eq!(
        &dm[1..],
        ["*** bob is away: gone fishing", "*** bob is back"]
    );
    // the channel itself stays quiet, and nothing reaches the server log raw
    assert!(!channel(&app).iter().any(|l| l.contains("AWAY")));
    assert!(!log(&app).iter().any(|l| l.contains("AWAY")));
}

#[test]
fn account_notify_and_extended_join_record_the_account() {
    let mut app = joined();
    app.route_line(":carol!c@h JOIN #test carolacct :Carol C\r\n");
    let users = &app.sessions[0].channels[0].users;
    assert_eq!(
        users.by_name("carol").unwrap().account.as_deref(),
        Some("carolacct")
    );
    app.route_line(":dave!d@h JOIN #test * :Dave\r\n");
    assert_eq!(
        app.sessions[0].channels[0]
            .users
            .by_name("dave")
            .unwrap()
            .account,
        None,
        "`*` is logged out"
    );
    app.route_line(":carol!c@h ACCOUNT *\r\n");
    app.route_line(":dave!d@h ACCOUNT daveacct\r\n");
    let users = &app.sessions[0].channels[0].users;
    assert_eq!(users.by_name("carol").unwrap().account, None);
    assert_eq!(
        users.by_name("dave").unwrap().account.as_deref(),
        Some("daveacct")
    );
    // the join line is still the plain one
    assert!(channel(&app).contains(&"*** carol joined".to_string()));
}

#[test]
fn a_plain_join_with_extra_params_is_not_read_as_extended() {
    let mut app = IrcApp::for_test();
    app.route_line(":tester!t@host JOIN #test\r\n");
    app.route_line(":carol!c@h JOIN #test carolacct :Carol\r\n");
    assert_eq!(
        app.sessions[0].channels[0]
            .users
            .by_name("carol")
            .unwrap()
            .account,
        None,
        "extended-join was never acknowledged"
    );
}

#[test]
fn chghost_is_one_line_in_each_shared_channel() {
    let mut app = joined();
    app.route_line(":tester!t@host JOIN #other\r\n");
    app.route_line(":bob!b@old CHGHOST bob new.host\r\n");
    assert!(channel(&app).contains(&"*** bob changed host to bob@new.host".to_string()));
    let other: Vec<String> = app.sessions[0].channels[1].transcript.iter_text().collect();
    assert!(
        !other.iter().any(|l| l.contains("changed host")),
        "bob isn't in #other: {other:?}"
    );
    assert!(app.sessions[0].channels[0].users.by_name("bob").is_some());
}

#[test]
fn invite_notify_shows_in_the_channel_without_inviting_us() {
    let mut app = joined();
    app.route_line(":alice!a@h INVITE carol #test\r\n");
    assert!(channel(&app).contains(&"*** alice invited carol to #test".to_string()));
    assert!(app.sessions[0].pending_invites.is_empty());
    // an invite for us is still the RFC one
    app.route_line(":alice!a@h INVITE tester #elsewhere\r\n");
    assert_eq!(app.sessions[0].pending_invites.len(), 1);
    assert_eq!(app.sessions[0].pending_invites[0].channel, "#elsewhere");
}

#[test]
fn a_netsplit_batch_is_summarised_in_one_line_per_channel() {
    let mut app = joined();
    app.route_line(":tester!t@host JOIN #other\r\n");
    app.route_line(":server 353 tester = #other :bob\r\n");
    app.route_line(":srv BATCH +s1 netsplit hub.net leaf.net\r\n");
    app.route_line("@batch=s1 :alice!a@h QUIT :hub.net leaf.net\r\n");
    app.route_line("@batch=s1 :bob!b@h QUIT :hub.net leaf.net\r\n");
    // nothing shows until the batch closes, but membership changes at once
    assert!(!channel(&app).iter().any(|l| l.contains("quit")));
    assert!(app.sessions[0].channels[0].users.by_name("alice").is_none());
    app.route_line(":srv BATCH -s1\r\n");
    assert!(
        channel(&app).contains(&"*** Netsplit (hub.net leaf.net): 2 quit — alice, bob".to_string())
    );
    let other: Vec<String> = app.sessions[0].channels[1].transcript.iter_text().collect();
    assert!(other.contains(&"*** Netsplit (hub.net leaf.net): 1 quit — bob".to_string()));
    assert!(app.sessions[0].batches.is_empty());
    assert!(!log(&app).iter().any(|l| l.contains("BATCH")));
}

#[test]
fn a_netjoin_batch_restores_members_with_one_line() {
    let mut app = joined();
    app.route_line(":srv BATCH +j1 netjoin hub.net leaf.net\r\n");
    app.route_line("@batch=j1 :carol!c@h JOIN #test carolacct :Carol\r\n");
    app.route_line("@batch=j1 :dave!d@h JOIN #nowhere * :Dave\r\n");
    app.route_line(":srv BATCH -j1\r\n");
    let users = &app.sessions[0].channels[0].users;
    assert_eq!(
        users.by_name("carol").unwrap().account.as_deref(),
        Some("carolacct")
    );
    assert!(
        app.sessions[0].channel_index("#nowhere").is_none(),
        "a netjoin never opens a tab"
    );
    let lines = channel(&app);
    assert!(lines.contains(&"*** Netjoin (hub.net leaf.net): 1 rejoined — carol".to_string()));
    assert!(!lines.contains(&"*** carol joined".to_string()));
}

#[test]
fn a_long_netsplit_names_the_first_few_and_counts_the_rest() {
    let mut app = joined();
    let names: Vec<String> = (0..25).map(|i| format!("u{i}")).collect();
    app.route_line(&format!(
        ":server 353 tester = #test :{}\r\n",
        names.join(" ")
    ));
    app.route_line(":srv BATCH +big netsplit a b\r\n");
    for n in &names {
        app.route_line(&format!("@batch=big :{n}!x@h QUIT :a b\r\n"));
    }
    app.route_line(":srv BATCH -big\r\n");
    let summary = channel(&app)
        .into_iter()
        .find(|l| l.starts_with("*** Netsplit"))
        .unwrap();
    assert!(summary.starts_with("*** Netsplit (a b): 25 quit — u0, u1"));
    assert!(summary.ends_with("u19 (+5 more)"), "{summary}");
}

#[test]
fn messages_in_other_batches_route_as_usual() {
    let mut app = joined();
    app.route_line(":srv BATCH +h1 chathistory #test\r\n");
    app.route_line("@batch=h1;time=2026-01-01T00:00:00.000Z :alice!a@h PRIVMSG #test :old\r\n");
    app.route_line("@batch=h1 :carol!c@h QUIT :bye\r\n");
    app.route_line(":srv BATCH -h1\r\n");
    let lines = channel(&app);
    assert!(lines.contains(&"<alice> old".to_string()), "{lines:?}");
    assert!(app.sessions[0].batches.is_empty());
}

#[test]
fn open_batches_are_bounded() {
    let mut app = joined();
    for i in 0..40 {
        app.route_line(&format!(":srv BATCH +b{i} netsplit a b\r\n"));
    }
    assert!(app.sessions[0].batches.len() <= 16);
}

#[test]
fn tagmsg_is_silent_and_standard_replies_are_readable() {
    let mut app = joined();
    app.route_line("@+typing=active :bob!b@h TAGMSG #test\r\n");
    assert!(log(&app).iter().all(|l| !l.contains("TAGMSG")));
    assert!(channel(&app).iter().all(|l| !l.contains("TAGMSG")));
    app.route_line(":srv FAIL JOIN CHANNEL_RENAMED #test #new :Channel renamed\r\n");
    assert!(log(&app)
        .contains(&"[fail] JOIN CHANNEL_RENAMED (#test #new): Channel renamed".to_string()));
}

#[test]
fn disconnecting_forgets_capabilities_and_stale_member_state() {
    let mut app = joined();
    app.sessions[0].auto_reconnect = true;
    app.route_line(":bob!b@h AWAY :lunch\r\n");
    app.route_line(":srv BATCH +s1 netsplit a b\r\n");
    let (tx, rx) = std::sync::mpsc::channel();
    let (cmd_tx, _cmd_rx) = std::sync::mpsc::channel();
    app.sessions[0].conn = Some(crate::conn::Connection::from_channels(rx, cmd_tx));
    tx.send(crate::conn::Event::Disconnected).unwrap();
    app.drain_events();
    let s = &app.sessions[0];
    assert!(s.caps.is_empty());
    assert!(s.batches.is_empty());
    // the channel survives for the reconnect; bob's away flag doesn't
    assert!(!s.channels[0].users.by_name("bob").unwrap().away);
}

#[test]
fn a_raw_line_is_shown_without_its_tags() {
    // as the socket thread delivers them: CRLF already trimmed
    let mut app = IrcApp::for_test();
    app.route_line("@time=2026-10-29T23:21:21.166Z;msgid=x :srv 265 tester 1 3 :Local users");
    app.route_line("@msgid=y :srv FROB tester :unknown command");
    assert_eq!(
        log(&app),
        vec![
            ":srv 265 tester 1 3 :Local users",
            ":srv FROB tester :unknown command"
        ]
    );
}
