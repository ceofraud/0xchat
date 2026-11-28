//! Numeric replies: WHOWAS, NAMES merge, ISUPPORT, channel modes,
//! mask lists, error/status numerics and WALLOPS/KILL.

use crate::app::IrcApp;
use crate::format::unix_ts_string;
use crate::model::{WhoisInfo, DEFAULT_PREFIX_MODES};

#[test]
fn whowas_block_accumulates_and_completes() {
    let mut app = IrcApp::for_test();
    app.route_line(":server 314 tester bob bobby irc.example.net * :Bob Example\r\n");
    app.route_line(":server 312 tester bob irc.example.net :Example IRC\r\n");
    // Not finalized until 369 arrives.
    assert!(app.sessions[0].last_whowas.is_none());
    app.route_line(":server 369 tester bob :End of WHOWAS\r\n");
    let w = app.sessions[0]
        .last_whowas
        .as_ref()
        .expect("whowas finalized");
    assert_eq!(w.nick, "bob");
    assert_eq!(w.user, "bobby");
    assert_eq!(w.host, "irc.example.net");
    assert_eq!(w.realname, "Bob Example");
    assert_eq!(w.server, "irc.example.net");
    assert_eq!(w.server_info, "Example IRC");
}

#[test]
fn slash_whowas_resets_previous_result_and_sends() {
    let mut app = IrcApp::for_test();
    let cmd_rx = crate::app::tests::wire_conn(&mut app);
    app.sessions[0].last_whowas = Some(WhoisInfo {
        nick: "old".into(),
        ..Default::default()
    });
    app.ui.input = "/whowas bob".into();
    app.handle_input();
    assert!(app.sessions[0].last_whowas.is_none());
    assert!(app.sessions[0].whowas_buf.is_none());
    let sent = cmd_rx.try_recv().unwrap();
    match sent {
        crate::conn::Command::Send(raw) => assert_eq!(raw, "WHOWAS bob\r\n"),
        other => panic!("expected Send, got {other:?}"),
    }
}

#[test]
fn names_reply_merges_multiple_chunks() {
    let mut app = IrcApp::for_test();
    app.route_line(":tester!t@host JOIN #test\r\n");
    app.route_line(":server 353 tester = #test :@alice bob\r\n");
    app.route_line(":server 353 tester = #test :+carol %dave\r\n");
    // All chunks present, deduped against the JOIN-seeded user, sorted.
    let mut displays: Vec<String> = app.sessions[0].channels[0]
        .users
        .iter()
        .map(|u| u.display_with(DEFAULT_PREFIX_MODES))
        .collect();
    displays.sort_by_key(|u| u.trim_start_matches(['@', '+', '%']).to_lowercase());
    assert_eq!(displays, vec!["@alice", "bob", "+carol", "%dave", "tester"]);
}

#[test]
fn names_for_unjoined_channel_opens_no_tab() {
    let mut app = IrcApp::for_test();
    app.route_line(":server 353 tester = #elsewhere :@alice\r\n");
    assert!(app.sessions[0].channels.is_empty());
}

#[test]
fn isupport_005_parses_tokens_and_prefix() {
    let mut app = IrcApp::for_test();
    app.route_line(
        ":server 005 tester PREFIX=(ov)@+ CASEMAPPING=rfc1459 NICKLEN=30 :are supported by this server\r\n",
    );
    assert_eq!(
        app.sessions[0]
            .isupport
            .get("CASEMAPPING")
            .map(String::as_str),
        Some("rfc1459")
    );
    assert_eq!(
        app.sessions[0].isupport.get("NICKLEN").map(String::as_str),
        Some("30")
    );
    // The server's PREFIX table replaces the hardcoded default.
    assert_eq!(app.sessions[0].prefix_table, vec![('o', '@'), ('v', '+')]);
    // Names parse with the server's table ('~' is not a prefix anymore).
    app.route_line(":tester!t@host JOIN #test\r\n");
    app.route_line(":server 353 tester = #test :@alice +bob\r\n");
    let mut displays: Vec<String> = app.sessions[0].channels[0]
        .users
        .iter()
        .map(|u| u.display_with(&app.sessions[0].prefix_table))
        .collect();
    displays.sort_by_key(|u| u.trim_start_matches(['@', '+']).to_lowercase());
    assert_eq!(displays, vec!["@alice", "+bob", "tester"]);
    // MODE still grants op via the server's table.
    app.route_line(":op!o@h MODE #test +o alice\r\n");
    assert_eq!(
        app.sessions[0].channels[0]
            .users
            .by_name("alice")
            .unwrap()
            .display_with(&app.sessions[0].prefix_table),
        "@alice"
    );
}

#[test]
fn rfc1459_casemapping_folds_brackets() {
    // rfc1459: [] == {}, \\ == |, ~ == ^ (RFC 2812 §2.2).
    let mut app = IrcApp::for_test();
    app.route_line(":server 005 tester CASEMAPPING=rfc1459 :are supported by this server\r\n");
    assert!(app.sessions[0].ci_eq("Nick[", "nick{"));
    assert!(app.sessions[0].ci_eq("Foo\\", "foo|"));
    assert!(app.sessions[0].ci_eq("X^", "x~"));
    // DM routing uses the folding: a DM for Nick[ matches nick{.
    app.ensure_dm("Nick[");
    app.route_line(":nick{!u@h PRIVMSG tester :hi\r\n");
    assert_eq!(app.sessions[0].dms.len(), 1);
    assert!(app.sessions[0].dms[0]
        .transcript
        .iter_text()
        .any(|l| l.contains("hi")));
    // Default (no CASEMAPPING advertised) is ASCII-only folding.
    let plain = IrcApp::for_test();
    assert!(!plain.sessions[0].ci_eq("Nick[", "nick{"));
}

#[test]
fn history_restores_before_005_on_a_reconnect() {
    // captured while CASEMAPPING=rfc1459 was in effect; a reconnect clears
    // ISUPPORT and rejoins at 001, before 005 says rfc1459 again
    let mut app = IrcApp::for_test();
    app.route_line(":server 005 tester CASEMAPPING=rfc1459 :are supported\r\n");
    app.route_line(":tester!t@host JOIN #A[b]\r\n");
    app.route_line(":alice!a@h PRIVMSG #A[b] :remember me\r\n");
    {
        let (sessions, mut g) = app.global_mut();
        sessions[0].capture_channel_history(&mut g);
    }
    app.sessions[0].channels.clear();
    app.sessions[0].isupport.clear();

    app.route_line(":tester!t@host JOIN #A[b]\r\n");
    assert!(
        app.sessions[0].channels[0]
            .transcript
            .iter_text()
            .any(|l| l.contains("remember me")),
        "history not restored"
    );
}

#[test]
fn channel_modes_324_set_and_follow_modes() {
    let mut app = IrcApp::for_test();
    app.route_line(":tester!t@host JOIN #test\r\n");
    app.route_line(":server 324 tester #test +nt\r\n");
    assert_eq!(app.sessions[0].channels[0].modes, "+nt");
    assert!(app.sessions[0].channels[0]
        .transcript
        .iter_text()
        .any(|l| l.contains("Channel modes: +nt")));
    // Later MODE changes update the stored string.
    app.route_line(":op!o@h MODE #test +m\r\n");
    assert_eq!(app.sessions[0].channels[0].modes, "+ntm");
    app.route_line(":op!o@h MODE #test -t\r\n");
    assert_eq!(app.sessions[0].channels[0].modes, "+nm");
    // Per-user status modes do not pollute the channel mode string.
    app.route_line(":op!o@h MODE #test +o alice\r\n");
    assert_eq!(app.sessions[0].channels[0].modes, "+nm");
}

#[test]
fn ban_mode_changes_follow_the_stored_ban_list() {
    let mut app = IrcApp::for_test();
    app.route_line(":tester!t@host JOIN #test\r\n");
    app.route_line(":server 367 tester #test *!*@old op 1710000000\r\n");
    app.route_line(":server 368 tester #test :End of ban list\r\n");
    let before = app.sessions[0].channels[0].bans.clone();

    app.route_line(":op!o@h MODE #test +b bob!*@*\r\n");
    let bans = &app.sessions[0].channels[0].bans;
    assert_eq!(bans.len(), 2);
    assert_eq!(bans[1].mask, "bob!*@*");
    assert_eq!(bans[1].setter, "op");
    assert!(bans[1].time.is_some());

    // a repeat +b doesn't duplicate; -b matches case-insensitively
    app.route_line(":op!o@h MODE #test +b bob!*@*\r\n");
    assert_eq!(app.sessions[0].channels[0].bans.len(), 2);
    app.route_line(":op!o@h MODE #test -b BOB!*@*\r\n");
    assert_eq!(app.sessions[0].channels[0].bans, before);
}

#[test]
fn exception_and_invite_modes_follow_their_lists() {
    let mut app = IrcApp::for_test();
    app.route_line(":tester!t@host JOIN #test\r\n");
    app.route_line(":op!o@h MODE #test +eI-b friend!*@* *!*@corp *!*@nothere\r\n");
    let ch = &app.sessions[0].channels[0];
    assert_eq!(ch.exceptions.len(), 1);
    assert_eq!(ch.exceptions[0].mask, "friend!*@*");
    assert_eq!(ch.invite_masks.len(), 1);
    assert_eq!(ch.invite_masks[0].mask, "*!*@corp");
    assert!(ch.bans.is_empty());
    app.route_line(":op!o@h MODE #test -e friend!*@*\r\n");
    assert!(app.sessions[0].channels[0].exceptions.is_empty());
}

#[test]
fn unban_after_a_live_ban_removes_that_mask() {
    let mut app = IrcApp::for_test();
    let cmd_rx = super::wire_conn(&mut app);
    app.route_line(":tester!t@host JOIN #test\r\n");
    app.route_line(":op!o@h MODE #test +b bob!*@*.evil\r\n");
    app.apply_user_context(
        0,
        crate::app::UserCtxAction::Unban {
            channel: "#test".into(),
            nick: "bob".into(),
        },
    );
    let sent: Vec<String> = cmd_rx
        .try_iter()
        .filter_map(|c| match c {
            crate::conn::Command::Send(raw) => Some(raw),
            _ => None,
        })
        .collect();
    assert!(
        sent.contains(&"MODE #test -b bob!*@*.evil\r\n".to_string()),
        "got: {sent:?}"
    );
}

#[test]
fn creation_time_329_is_stored() {
    let mut app = IrcApp::for_test();
    app.route_line(":tester!t@host JOIN #test\r\n");
    app.route_line(":server 329 tester #test 1710000000\r\n");
    assert_eq!(app.sessions[0].channels[0].created, Some(1710000000));
}

#[test]
fn unix_ts_string_formats_utc() {
    assert_eq!(unix_ts_string(0), "1970-01-01 00:00:00 UTC");
    assert_eq!(unix_ts_string(1710000000), "2024-03-09 16:00:00 UTC");
}

#[test]
fn ban_list_367_368_populates_channel_masks() {
    let mut app = IrcApp::for_test();
    app.route_line(":tester!t@host JOIN #test\r\n");
    app.route_line(":server 367 tester #test *!*@bad.host op 1710000000\r\n");
    app.route_line(":server 367 tester #test *!*@worse.host\r\n");
    assert_eq!(app.sessions[0].channels[0].bans.len(), 2);
    assert_eq!(app.sessions[0].channels[0].bans[0].mask, "*!*@bad.host");
    assert_eq!(app.sessions[0].channels[0].bans[0].setter, "op");
    assert_eq!(app.sessions[0].channels[0].bans[0].time, Some(1710000000));
    // A mask line without setter/time leaves them empty.
    assert_eq!(app.sessions[0].channels[0].bans[1].setter, "");
    // Each entry is listed in the transcript (there is no panel for it).
    let has = |app: &IrcApp, text: &str| {
        app.sessions[0].channels[0]
            .transcript
            .iter_text()
            .any(|l| l.contains(text))
    };
    assert!(has(&app, "Ban: *!*@bad.host (set by op)"));
    assert!(has(&app, "Ban: *!*@worse.host"));
    app.route_line(":server 368 tester #test :End of channel ban list\r\n");
    assert!(has(&app, "End of ban list (2 entries)"));
}

#[test]
fn invite_and_exception_lists_346_348_populate() {
    let mut app = IrcApp::for_test();
    app.route_line(":tester!t@host JOIN #test\r\n");
    app.route_line(":server 346 tester #test *!*@friend.net op 1710000000\r\n");
    app.route_line(":server 348 tester #test *!*@trusted.net op 1710000001\r\n");
    app.route_line(":server 347 tester #test :End of channel invite list\r\n");
    app.route_line(":server 349 tester #test :End of channel exception list\r\n");
    assert_eq!(app.sessions[0].channels[0].invite_masks.len(), 1);
    assert_eq!(
        app.sessions[0].channels[0].invite_masks[0].mask,
        "*!*@friend.net"
    );
    assert_eq!(app.sessions[0].channels[0].exceptions.len(), 1);
    assert_eq!(
        app.sessions[0].channels[0].exceptions[0].mask,
        "*!*@trusted.net"
    );
    assert_eq!(
        app.sessions[0].channels[0].exceptions[0].time,
        Some(1710000001)
    );
}

#[test]
fn mask_list_for_unjoined_channel_is_ignored() {
    let mut app = IrcApp::for_test();
    // Must not create state or panic.
    app.route_line(":server 367 tester #other *!*@x\r\n");
    assert!(app.sessions[0].channels.is_empty());
}

#[test]
fn join_full_471_renders_friendly_line() {
    let mut app = IrcApp::for_test();
    app.route_line(":server 471 tester #full :Cannot join channel (+l)\r\n");
    assert!(app.sessions[0]
        .log
        .iter_text()
        .any(|l| l.contains("Cannot join #full (channel is full)")));
}

#[test]
fn refused_join_explains_in_the_channel_tab() {
    let mut app = IrcApp::for_test();
    app.ui.input = "/join #banned".into();
    app.handle_input();
    let log_len = app.sessions[0].log.len();
    app.route_line(":server 474 tester #banned :Cannot join channel (+b)\r\n");
    let ch = &app.sessions[0].channels[0];
    assert!(ch
        .transcript
        .iter_text()
        .any(|l| l.contains("Cannot join #banned (you are banned)")));
    assert!(!ch.users.iter().any(|u| u.nick == "tester"));
    assert_eq!(app.sessions[0].log.len(), log_len);
}

#[test]
fn away_state_tracks_305_and_306() {
    let mut app = IrcApp::for_test();
    assert!(!app.sessions[0].away);
    app.route_line(":server 306 tester :You have been marked as being away\r\n");
    assert!(app.sessions[0].away);
    app.route_line(":server 305 tester :You are no longer marked as being away\r\n");
    assert!(!app.sessions[0].away);
}

#[test]
fn unknown_command_421_renders_friendly_line() {
    let mut app = IrcApp::for_test();
    app.route_line(":server 421 tester FOO :Unknown command\r\n");
    assert!(app.sessions[0]
        .log
        .iter_text()
        .any(|l| l.contains("Unknown command: FOO")));
}

#[test]
fn received_pong_is_rendered() {
    let mut app = IrcApp::for_test();
    app.route_line(":irc.test PONG irc.test :token\r\n");
    assert!(app.sessions[0]
        .log
        .iter_text()
        .any(|l| l.contains("*** PONG")));
}

#[test]
fn moderated_channel_404_renders_friendly_line() {
    let mut app = IrcApp::for_test();
    app.route_line(":server 404 tester #muted :Cannot send to channel\r\n");
    assert!(app.sessions[0]
        .log
        .iter_text()
        .any(|l| l.contains("Cannot send to #muted")));
}

#[test]
fn user_not_on_channel_441_renders_nick_and_channel() {
    let mut app = IrcApp::for_test();
    app.route_line(":server 441 tester bob #chan :They aren't on that channel\r\n");
    assert!(app.sessions[0]
        .log
        .iter_text()
        .any(|l| l.contains("bob is not on #chan")));
    // 443 (user already on channel) uses the same param shape.
    app.route_line(":server 443 tester bob #chan :is already on channel\r\n");
    assert!(app.sessions[0]
        .log
        .iter_text()
        .any(|l| l.contains("bob is already on #chan")));
}

#[test]
fn unregistered_and_banned_errors_render() {
    let mut app = IrcApp::for_test();
    app.route_line(":server 451 tester :You have not registered\r\n");
    assert!(app.sessions[0]
        .log
        .iter_text()
        .any(|l| l.contains("You have not registered")));
    app.route_line(":server 465 tester :You are banned from this server\r\n");
    assert!(app.sessions[0]
        .log
        .iter_text()
        .any(|l| l.contains("banned from this server")));
    app.route_line(":server 481 tester :Permission Denied- You're not an IRC operator\r\n");
    assert!(app.sessions[0]
        .log
        .iter_text()
        .any(|l| l.contains("not an IRC operator")));
}

#[test]
fn missing_params_411_412_and_bad_mode_501_render() {
    let mut app = IrcApp::for_test();
    app.route_line(":server 411 tester :No recipient given (PRIVMSG)\r\n");
    assert!(app.sessions[0]
        .log
        .iter_text()
        .any(|l| l.contains("No recipient given (PRIVMSG)")));
    app.route_line(":server 412 tester :No text to send\r\n");
    assert!(app.sessions[0]
        .log
        .iter_text()
        .any(|l| l.contains("No text to send")));
    app.route_line(":server 501 tester :Unknown MODE flag\r\n");
    assert!(app.sessions[0]
        .log
        .iter_text()
        .any(|l| l.contains("Unknown MODE flag")));
}

#[test]
fn try_again_263_renders_command() {
    let mut app = IrcApp::for_test();
    app.route_line(":server 263 tester LIST :Please wait a while and try again\r\n");
    assert!(app.sessions[0]
        .log
        .iter_text()
        .any(|l| l.contains("LIST: please wait a while and try again")));
}

#[test]
fn wallops_renders_readably() {
    let mut app = IrcApp::for_test();
    app.route_line(":oper!o@h WALLOPS :Server maintenance in 10 minutes\r\n");
    assert!(app.sessions[0]
        .log
        .iter_text()
        .any(|l| l.contains("Wallops from oper") && l.contains("Server maintenance")));
}

#[test]
fn kill_of_self_is_prominent() {
    let mut app = IrcApp::for_test();
    app.route_line(":op!o@h KILL tester :Take a break\r\n");
    assert!(app.sessions[0]
        .log
        .iter_text()
        .any(|l| l.contains("You were killed by op") && l.contains("Take a break")));
}

#[test]
fn kill_of_other_removes_user_from_channels() {
    let mut app = IrcApp::for_test();
    app.route_line(":tester!t@host JOIN #test\r\n");
    app.route_line(":server 353 tester = #test :tester bob\r\n");
    app.route_line(":op!o@h KILL bob :spam\r\n");
    assert!(!app.sessions[0].channels[0]
        .users
        .iter()
        .any(|u| u.matches("bob")));
    assert!(app.sessions[0].channels[0]
        .transcript
        .iter_text()
        .any(|l| l.contains("bob was killed by op") && l.contains("spam")));
}

#[test]
fn kill_only_announced_in_channels_where_victim_present() {
    let mut app = IrcApp::for_test();
    // Two channels; bob is only in #one.
    app.route_line(":tester!t@host JOIN #one\r\n");
    app.route_line(":tester!t@host JOIN #two\r\n");
    app.route_line(":server 353 tester = #one :tester bob\r\n");
    app.route_line(":server 353 tester = #two :tester\r\n");
    app.route_line(":op!o@h KILL bob :spam\r\n");
    // Removed and announced in #one…
    assert!(!app.sessions[0].channels[0]
        .users
        .iter()
        .any(|u| u.matches("bob")));
    assert!(app.sessions[0].channels[0]
        .transcript
        .iter_text()
        .any(|l| l.contains("bob was killed by op")));
    // …but NOT in #two, where bob was never present.
    assert!(!app.sessions[0].channels[1]
        .transcript
        .iter_text()
        .any(|l| l.contains("bob was killed")));
}

#[test]
fn admin_replies_256_259_render_readably() {
    let mut app = IrcApp::for_test();
    app.route_line(":server 256 tester irc.example.net :Administrative info\r\n");
    app.route_line(":server 257 tester :Somewhere, Earth\r\n");
    app.route_line(":server 259 tester :admin@example.net\r\n");
    assert!(app.sessions[0]
        .log
        .iter_text()
        .any(|l| l.contains("Admin info for irc.example.net")));
    assert!(app.sessions[0]
        .log
        .iter_text()
        .any(|l| l.contains("Admin location: Somewhere, Earth")));
    assert!(app.sessions[0]
        .log
        .iter_text()
        .any(|l| l.contains("Admin email: admin@example.net")));
}

#[test]
fn stats_and_links_replies_render() {
    let mut app = IrcApp::for_test();
    app.route_line(":server 211 tester link.example.net 0 10 5120 20 10240 3600\r\n");
    assert!(app.sessions[0]
        .log
        .iter_text()
        .any(|l| l.contains("Stats link.example.net")));
    app.route_line(":server 219 tester M :End of /STATS report\r\n");
    assert!(app.sessions[0]
        .log
        .iter_text()
        .any(|l| l.contains("End of STATS (M)")));
    app.route_line(":server 364 tester *.net irc2.example.net :2 Example IRC\r\n");
    assert!(app.sessions[0]
        .log
        .iter_text()
        .any(|l| l.contains("Link *.net") && l.contains("irc2.example.net")));
    app.route_line(":server 365 tester *.net :End of /LINKS list\r\n");
    assert!(app.sessions[0]
        .log
        .iter_text()
        .any(|l| l.contains("End of LINKS (*.net)")));
}

#[test]
fn trace_and_info_replies_render() {
    let mut app = IrcApp::for_test();
    app.route_line(":server 206 tester Class 0 irc.example.net oper 0\r\n");
    assert!(app.sessions[0]
        .log
        .iter_text()
        .any(|l| l.contains("Trace:") && l.contains("irc.example.net")));
    app.route_line(":server 262 tester irc.example.net :End of TRACE\r\n");
    assert!(app.sessions[0]
        .log
        .iter_text()
        .any(|l| l.contains("End of TRACE")));
    app.route_line(":server 371 tester :This is the info line\r\n");
    assert!(app.sessions[0]
        .log
        .iter_text()
        .any(|l| l.contains("Info: This is the info line")));
    app.route_line(":server 374 tester :End of /INFO list\r\n");
    assert!(app.sessions[0]
        .log
        .iter_text()
        .any(|l| l.contains("End of INFO")));
}

#[test]
fn slash_away_sets_and_unsets_away_state() {
    let mut app = IrcApp::for_test();
    let cmd_rx = crate::app::tests::wire_conn(&mut app);
    app.ui.input = "/away gone fishing".into();
    app.handle_input();
    assert!(app.sessions[0].away);
    match cmd_rx.try_recv().unwrap() {
        crate::conn::Command::Send(raw) => assert_eq!(raw, "AWAY :gone fishing\r\n"),
        other => panic!("expected Send, got {other:?}"),
    }
    // Bare /away = back.
    app.ui.input = "/away".into();
    app.handle_input();
    assert!(!app.sessions[0].away);
    match cmd_rx.try_recv().unwrap() {
        crate::conn::Command::Send(raw) => assert_eq!(raw, "AWAY\r\n"),
        other => panic!("expected Send, got {other:?}"),
    }
}

#[test]
fn asking_for_a_ban_list_again_replaces_it() {
    let mut app = IrcApp::for_test();
    app.route_line(":tester!t@host JOIN #test\r\n");
    app.route_line(":server 367 tester #test *!*@a op 1\r\n");
    app.route_line(":server 367 tester #test *!*@b op 1\r\n");
    app.route_line(":server 368 tester #test :End of Channel Ban List\r\n");
    assert_eq!(app.sessions[0].channels[0].bans.len(), 2);
    // *!*@a was lifted meanwhile; the second listing is the truth
    app.route_line(":server 367 tester #test *!*@b op 1\r\n");
    app.route_line(":server 368 tester #test :End of Channel Ban List\r\n");
    let masks: Vec<&str> = app.sessions[0].channels[0]
        .bans
        .iter()
        .map(|b| b.mask.as_str())
        .collect();
    assert_eq!(masks, vec!["*!*@b"]);
    // an empty listing clears it
    app.route_line(":server 368 tester #test :End of Channel Ban List\r\n");
    assert!(app.sessions[0].channels[0].bans.is_empty());
}

#[test]
fn repeated_invites_are_deduplicated_and_bounded() {
    let mut app = IrcApp::for_test();
    for _ in 0..3 {
        app.route_line(":bob!b@h INVITE tester #same\r\n");
    }
    assert_eq!(app.sessions[0].pending_invites.len(), 1);
    for i in 0..100 {
        app.route_line(&format!(":bob!b@h INVITE tester #c{i}\r\n"));
    }
    assert!(app.sessions[0].pending_invites.len() <= 20);
    assert_eq!(
        app.sessions[0].pending_invites.last().unwrap().channel,
        "#c99"
    );
}

#[cfg(feature = "dcc")]
#[test]
fn registration_asks_the_server_for_our_public_address() {
    let mut app = IrcApp::for_test();
    app.dcc.address_setting.clear(); // for_test pins one
    let cmd_rx = super::wire_conn(&mut app);
    app.route_line(":srv 001 tester :Welcome\r\n");
    let sent: Vec<String> = cmd_rx
        .try_iter()
        .filter_map(|c| match c {
            crate::conn::Command::Send(raw) => Some(raw),
            _ => None,
        })
        .collect();
    assert!(
        sent.contains(&"USERHOST tester\r\n".to_string()),
        "{sent:?}"
    );

    let log_len = app.sessions[0].log.len();
    app.route_line(":srv 302 tester :tester=+t@1.2.3.4\r\n");
    assert_eq!(
        app.dcc.advertised_ip(),
        (
            std::net::Ipv4Addr::new(1, 2, 3, 4),
            crate::dcc::AdvertisedFrom::Server
        )
    );
    assert_eq!(
        app.sessions[0].log.len(),
        log_len,
        "the probe's reply is not shown"
    );

    // a USERHOST the user typed is shown as usual
    app.route_line(":srv 302 tester :alice=+a@host.example\r\n");
    assert!(app.sessions[0].log.len() > log_len);
}

#[test]
fn userhost_replies_are_matched_to_the_nick() {
    use crate::session::userhost_host;
    let reply = "alice*=+a@op.example tester=-t@198.51.100.4";
    assert_eq!(
        userhost_host(reply, |n| n == "tester"),
        Some("198.51.100.4")
    );
    assert_eq!(userhost_host(reply, |n| n == "alice"), Some("op.example"));
    assert_eq!(userhost_host(reply, |n| n == "bob"), None);
}
