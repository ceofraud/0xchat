//! The right-click context menus: nick list, server and channel rows.

use crate::app::moderation::{moderation_item_enabled, moderation_powers, ModItem};
use crate::app::{IrcApp, UserCtxAction};
use crate::model::{MaskEntry, Tab, WhoEntry, WhoisInfo, DEFAULT_PREFIX_MODES};

use super::wire_conn;

#[test]
fn tab_context_channel_parts_and_closes() {
    let mut app = IrcApp::for_test();
    let cmd_rx = wire_conn(&mut app);
    app.ensure_channel("#a", "tester");
    app.ensure_channel("#b", "tester");
    app.apply_tab_context(app.channel_ctx(0, 0));
    assert_eq!(app.sessions[0].channels.len(), 1);
    assert_eq!(app.sessions[0].channels[0].name, "#b");
    let sent: Vec<_> = cmd_rx.try_iter().collect();
    assert!(
        sent.iter().any(|c| matches!(
            c,
            crate::conn::Command::Send(raw) if raw == "PART #a\r\n"
        )),
        "expected PART #a on the wire, got: {sent:?}"
    );
}

#[test]
fn tab_context_server_disconnects_and_removes_session() {
    let mut app = IrcApp::for_test();
    let cmd_rx = wire_conn(&mut app);
    app.ensure_channel("#a", "tester");
    app.ui.active = app.session_tab(0);
    app.apply_tab_context(app.server_ctx(0));
    assert!(app.sessions.is_empty());
    assert!(matches!(app.ui.active, Tab::Connect));
    let sent: Vec<_> = cmd_rx.try_iter().collect();
    assert!(
        sent.iter()
            .any(|c| matches!(c, crate::conn::Command::Quit(_))),
        "expected a QUIT for the closed server, got: {sent:?}"
    );
}

#[test]
fn tab_context_private_closes_dm() {
    let mut app = IrcApp::for_test();
    app.ensure_dm("alice");
    app.ensure_dm("bob");
    app.apply_tab_context(app.private_ctx(0, 0));
    assert_eq!(app.sessions[0].dms.len(), 1);
    assert_eq!(app.sessions[0].dms[0].nick, "bob");
}

#[test]
fn user_context_dm_opens_private_tab() {
    let mut app = IrcApp::for_test();
    app.apply_user_context(0, UserCtxAction::Dm("bob".into()));
    assert_eq!(app.sessions[0].dms.len(), 1);
    assert_eq!(app.sessions[0].dms[0].nick, "bob");
    assert!(app.ui.active == app.private_tab(0, 0));
}

#[test]
fn user_context_whois_sends_query_and_resets_previous() {
    let mut app = IrcApp::for_test();
    let cmd_rx = wire_conn(&mut app);
    // A previous WHOIS result exists — a fresh query must clear it.
    app.sessions[0].last_whois = Some(WhoisInfo {
        nick: "old".into(),
        user: "u".into(),
        host: "h".into(),
        realname: "r".into(),
        server: String::new(),
        server_info: String::new(),
        channels: String::new(),
        idle_secs: None,
        away: None,
        operator: false,
    });
    app.apply_user_context(0, UserCtxAction::Whois("bob".into()));
    assert!(app.sessions[0].last_whois.is_none());
    let sent: Vec<_> = cmd_rx.try_iter().collect();
    assert!(
        sent.iter().any(|c| matches!(
            c,
            crate::conn::Command::Send(raw) if raw == "WHOIS bob\r\n"
        )),
        "expected WHOIS bob on the wire, got: {sent:?}"
    );
}

#[test]
fn user_context_ctcp_sends_framed_privmsg() {
    let mut app = IrcApp::for_test();
    let cmd_rx = wire_conn(&mut app);
    app.apply_user_context(0, UserCtxAction::Ctcp("bob".into(), "TIME"));
    app.apply_user_context(0, UserCtxAction::Ctcp("bob".into(), "VERSION"));
    app.apply_user_context(0, UserCtxAction::Ctcp("bob".into(), "PING"));
    let sent: Vec<_> = cmd_rx.try_iter().collect();
    let raws: Vec<&str> = sent
        .iter()
        .filter_map(|c| match c {
            crate::conn::Command::Send(raw) => Some(raw.as_str()),
            _ => None,
        })
        .collect();
    assert!(
        raws.contains(&"PRIVMSG bob :\u{1}TIME\u{1}\r\n"),
        "missing TIME query, got: {raws:?}"
    );
    assert!(
        raws.contains(&"PRIVMSG bob :\u{1}VERSION\u{1}\r\n"),
        "missing VERSION query, got: {raws:?}"
    );
    // PING carries a timestamp argument (mIRC style).
    assert!(
        raws.iter()
            .any(|r| r.starts_with("PRIVMSG bob :\u{1}PING ") && r.ends_with("\u{1}\r\n")),
        "missing PING query, got: {raws:?}"
    );
}

#[test]
fn user_context_op_and_voice_send_mode_lines() {
    let mut app = IrcApp::for_test();
    let cmd_rx = wire_conn(&mut app);
    app.apply_user_context(
        0,
        UserCtxAction::Op {
            channel: "#chan".into(),
            nick: "bob".into(),
            add: true,
        },
    );
    app.apply_user_context(
        0,
        UserCtxAction::Op {
            channel: "#chan".into(),
            nick: "bob".into(),
            add: false,
        },
    );
    app.apply_user_context(
        0,
        UserCtxAction::Voice {
            channel: "#chan".into(),
            nick: "bob".into(),
            add: true,
        },
    );
    app.apply_user_context(
        0,
        UserCtxAction::Voice {
            channel: "#chan".into(),
            nick: "bob".into(),
            add: false,
        },
    );
    let sent: Vec<_> = cmd_rx.try_iter().collect();
    let raws: Vec<&str> = sent
        .iter()
        .filter_map(|c| match c {
            crate::conn::Command::Send(raw) => Some(raw.as_str()),
            _ => None,
        })
        .collect();
    for expected in [
        "MODE #chan +o bob\r\n",
        "MODE #chan -o bob\r\n",
        "MODE #chan +v bob\r\n",
        "MODE #chan -v bob\r\n",
    ] {
        assert!(
            raws.contains(&expected),
            "missing {expected:?}, got: {raws:?}"
        );
    }
}

#[test]
fn user_context_kick_sends_kick() {
    let mut app = IrcApp::for_test();
    let cmd_rx = wire_conn(&mut app);
    app.apply_user_context(
        0,
        UserCtxAction::Kick {
            channel: "#chan".into(),
            nick: "bob".into(),
        },
    );
    let sent: Vec<_> = cmd_rx.try_iter().collect();
    assert!(
        sent.iter().any(|c| matches!(
            c,
            crate::conn::Command::Send(raw) if raw == "KICK #chan bob\r\n"
        )),
        "expected KICK #chan bob on the wire, got: {sent:?}"
    );
}

#[test]
fn user_context_ban_sends_quick_ban() {
    let mut app = IrcApp::for_test();
    let cmd_rx = wire_conn(&mut app);
    app.apply_user_context(
        0,
        UserCtxAction::Ban {
            channel: "#chan".into(),
            nick: "bob".into(),
        },
    );
    let sent: Vec<_> = cmd_rx.try_iter().collect();
    assert!(
        sent.iter().any(|c| matches!(
            c,
            crate::conn::Command::Send(raw) if raw == "MODE #chan +b bob!*@*\r\n"
        )),
        "expected the quick-ban MODE on the wire, got: {sent:?}"
    );
}

#[test]
fn user_context_unban_matches_ban_list_masks() {
    let mut app = IrcApp::for_test();
    let cmd_rx = wire_conn(&mut app);
    app.ensure_channel("#chan", "tester");
    // A ban list with two masks matching bob, one matching someone else.
    app.sessions[0].channels[0].bans = vec![
        MaskEntry {
            mask: "bob!ident@host".into(),
            setter: "tester".into(),
            time: None,
        },
        MaskEntry {
            mask: "bob!*@*.evil".into(),
            setter: "tester".into(),
            time: None,
        },
        MaskEntry {
            mask: "*!*@spammer".into(),
            setter: "tester".into(),
            time: None,
        },
    ];
    app.apply_user_context(
        0,
        UserCtxAction::Unban {
            channel: "#chan".into(),
            nick: "BOB".into(),
        },
    );
    let sent: Vec<_> = cmd_rx.try_iter().collect();
    let raws: Vec<&str> = sent
        .iter()
        .filter_map(|c| match c {
            crate::conn::Command::Send(raw) => Some(raw.as_str()),
            _ => None,
        })
        .collect();
    // Both bob masks are removed; the host ban is not attributed.
    assert!(
        raws.contains(&"MODE #chan -b bob!ident@host\r\n"),
        "got: {raws:?}"
    );
    assert!(
        raws.contains(&"MODE #chan -b bob!*@*.evil\r\n"),
        "got: {raws:?}"
    );
    assert!(!raws.iter().any(|r| r.contains("spammer")), "got: {raws:?}");
}

#[test]
fn user_context_unban_falls_back_to_quick_ban() {
    let mut app = IrcApp::for_test();
    let cmd_rx = wire_conn(&mut app);
    app.ensure_channel("#chan", "tester");
    // No mask matches bob — falls back to quick-ban so the server can answer
    // with the real ban to remove.
    app.sessions[0].channels[0].bans = vec![MaskEntry {
        mask: "*!*@somehost".into(),
        setter: "tester".into(),
        time: None,
    }];
    app.apply_user_context(
        0,
        UserCtxAction::Unban {
            channel: "#chan".into(),
            nick: "bob".into(),
        },
    );
    let sent: Vec<_> = cmd_rx.try_iter().collect();
    assert!(
        sent.iter().any(|c| matches!(
            c,
            crate::conn::Command::Send(raw) if raw == "MODE #chan -b bob!*@*\r\n"
        )),
        "expected the fallback unban on the wire, got: {sent:?}"
    );
}

#[test]
fn user_context_who_sends_query_and_clears_table() {
    let mut app = IrcApp::for_test();
    let cmd_rx = wire_conn(&mut app);
    // A previous WHO table exists — a fresh query must clear it.
    app.sessions[0].who_rows.push(WhoEntry {
        channel: "#x".into(),
        user: "u".into(),
        host: "h".into(),
        server: "s".into(),
        nick: "old".into(),
        flags: "H".into(),
        realname: "r".into(),
    });
    app.sessions[0].who_dropped = 7;
    app.apply_user_context(0, UserCtxAction::Who("bob".into()));
    assert!(app.sessions[0].who_rows.is_empty());
    assert_eq!(app.sessions[0].who_dropped, 0);
    let sent: Vec<_> = cmd_rx.try_iter().collect();
    assert!(
        sent.iter().any(|c| matches!(
            c,
            crate::conn::Command::Send(raw) if raw == "WHO bob\r\n"
        )),
        "expected WHO bob on the wire, got: {sent:?}"
    );
}

#[test]
fn user_context_notice_prefills_input_bar() {
    let mut app = IrcApp::for_test();
    app.apply_user_context(0, UserCtxAction::Notice("bob".into()));
    assert_eq!(app.ui.input, "/notice bob ");
    assert!(app.ui.focus_input);
}

#[test]
fn moderation_powers_by_status() {
    // Tuple is (can_op, can_kick_or_voice): ops get both, half-ops only the second.
    let op_v: &[char] = &['o', 'v'];
    assert_eq!(moderation_powers(DEFAULT_PREFIX_MODES, &[]), (false, false));
    assert_eq!(
        moderation_powers(DEFAULT_PREFIX_MODES, &['v']),
        (false, false)
    );
    assert_eq!(
        moderation_powers(DEFAULT_PREFIX_MODES, &['h']),
        (false, true)
    );
    assert_eq!(moderation_powers(DEFAULT_PREFIX_MODES, op_v), (true, true));
    assert_eq!(
        moderation_powers(DEFAULT_PREFIX_MODES, &['o']),
        (true, true)
    );
    assert_eq!(
        moderation_powers(DEFAULT_PREFIX_MODES, &['a']),
        (true, true)
    );
    assert_eq!(
        moderation_powers(DEFAULT_PREFIX_MODES, &['q']),
        (true, true)
    );
}

#[test]
fn moderation_powers_without_halfop_network() {
    // A network whose PREFIX has no halfop: voice/kick requires op.
    let prefixes: &[(char, char)] = &[('o', '@'), ('v', '+')];
    assert_eq!(moderation_powers(prefixes, &['h']), (false, false));
    assert_eq!(moderation_powers(prefixes, &['v']), (false, false));
    assert_eq!(moderation_powers(prefixes, &['o']), (true, true));
}

#[test]
fn moderation_item_enabled_gates_by_our_status() {
    // As a plain user every moderation item is grayed out.
    for item in [
        ModItem::Op,
        ModItem::Deop,
        ModItem::Voice,
        ModItem::Devoice,
        ModItem::Kick,
        ModItem::Ban,
        ModItem::Unban,
    ] {
        assert!(
            !moderation_item_enabled(item, DEFAULT_PREFIX_MODES, &[], &[]),
            "{item:?}"
        );
    }
    // As an op against a plain user: everything except Deop/Devoice.
    assert!(moderation_item_enabled(
        ModItem::Op,
        DEFAULT_PREFIX_MODES,
        &['o'],
        &[]
    ));
    assert!(moderation_item_enabled(
        ModItem::Voice,
        DEFAULT_PREFIX_MODES,
        &['o'],
        &[]
    ));
    assert!(moderation_item_enabled(
        ModItem::Kick,
        DEFAULT_PREFIX_MODES,
        &['o'],
        &[]
    ));
    assert!(moderation_item_enabled(
        ModItem::Ban,
        DEFAULT_PREFIX_MODES,
        &['o'],
        &[]
    ));
    assert!(moderation_item_enabled(
        ModItem::Unban,
        DEFAULT_PREFIX_MODES,
        &['o'],
        &[]
    ));
    assert!(!moderation_item_enabled(
        ModItem::Deop,
        DEFAULT_PREFIX_MODES,
        &['o'],
        &[]
    ));
    assert!(!moderation_item_enabled(
        ModItem::Devoice,
        DEFAULT_PREFIX_MODES,
        &['o'],
        &[]
    ));
}

#[test]
fn moderation_item_enabled_follows_target_status() {
    // An op target can't be op'd again; a plain target can't be deop'd.
    let me = &['o'];
    assert!(!moderation_item_enabled(
        ModItem::Op,
        DEFAULT_PREFIX_MODES,
        me,
        &['o']
    ));
    assert!(moderation_item_enabled(
        ModItem::Deop,
        DEFAULT_PREFIX_MODES,
        me,
        &['o']
    ));
    // An admin/owner target also already outranks op.
    assert!(!moderation_item_enabled(
        ModItem::Op,
        DEFAULT_PREFIX_MODES,
        me,
        &['a']
    ));
    // A voiced target can't be voiced again, but can be devoiced.
    assert!(!moderation_item_enabled(
        ModItem::Voice,
        DEFAULT_PREFIX_MODES,
        me,
        &['v']
    ));
    assert!(moderation_item_enabled(
        ModItem::Devoice,
        DEFAULT_PREFIX_MODES,
        me,
        &['v']
    ));
}

#[test]
fn moderation_item_enabled_halfop_can_voice_and_kick_only() {
    let me = &['h'];
    assert!(moderation_item_enabled(
        ModItem::Voice,
        DEFAULT_PREFIX_MODES,
        me,
        &[]
    ));
    assert!(moderation_item_enabled(
        ModItem::Devoice,
        DEFAULT_PREFIX_MODES,
        me,
        &['v']
    ));
    assert!(moderation_item_enabled(
        ModItem::Kick,
        DEFAULT_PREFIX_MODES,
        me,
        &[]
    ));
    assert!(!moderation_item_enabled(
        ModItem::Op,
        DEFAULT_PREFIX_MODES,
        me,
        &[]
    ));
    assert!(!moderation_item_enabled(
        ModItem::Deop,
        DEFAULT_PREFIX_MODES,
        me,
        &['o']
    ));
    assert!(!moderation_item_enabled(
        ModItem::Ban,
        DEFAULT_PREFIX_MODES,
        me,
        &[]
    ));
    assert!(!moderation_item_enabled(
        ModItem::Unban,
        DEFAULT_PREFIX_MODES,
        me,
        &[]
    ));
}

#[test]
fn part_echo_of_self_closes_tab() {
    let mut app = IrcApp::for_test();
    app.route_line(":tester!t@host JOIN #test\r\n");
    assert_eq!(app.sessions[0].channels.len(), 1);
    // The server echoes our own PART (prefix = our nick).
    app.route_line(":tester!t@host PART #test\r\n");
    assert!(app.sessions[0].channels.is_empty());
    // Not on the active tab anymore (fell back to Server).
    assert!(app.ui.active == app.session_tab(0));
}

#[test]
fn part_of_other_user_keeps_tab() {
    let mut app = IrcApp::for_test();
    app.route_line(":tester!t@host JOIN #test\r\n");
    app.route_line(":server 353 tester = #test :tester bob\r\n");
    // Another user parts — the tab must stay, only the user is removed.
    app.route_line(":bob!b@h PART #test\r\n");
    assert_eq!(app.sessions[0].channels.len(), 1);
    assert!(!app.sessions[0].channels[0]
        .users
        .iter()
        .any(|u| u.matches("bob")));
    assert!(app.sessions[0].channels[0]
        .transcript
        .iter_text()
        .any(|l| l.contains("bob left")));
}

#[test]
fn leave_channel_sends_part_and_closes_tab() {
    let mut app = IrcApp::for_test();
    app.ensure_channel("#test", "tester");
    let cmd_rx = crate::app::tests::wire_conn(&mut app);
    app.leave_channel(0);
    let sent = cmd_rx.try_recv().unwrap();
    match sent {
        crate::conn::Command::Send(raw) => assert_eq!(raw, "PART #test\r\n"),
        other => panic!("expected Send, got {other:?}"),
    }
    assert!(app.sessions[0].channels.is_empty());
}

#[test]
fn slash_part_closes_tab_and_sends_part() {
    let mut app = IrcApp::for_test();
    app.ensure_channel("#test", "tester");
    let cmd_rx = crate::app::tests::wire_conn(&mut app);
    app.ui.active = app.channel_tab(0, 0);
    app.ui.input = "/part".into();
    app.handle_input();
    let sent = cmd_rx.try_recv().unwrap();
    match sent {
        crate::conn::Command::Send(raw) => assert_eq!(raw, "PART #test\r\n"),
        other => panic!("expected Send, got {other:?}"),
    }
    assert!(app.sessions[0].channels.is_empty());
}

#[test]
fn kick_of_self_closes_tab() {
    let mut app = IrcApp::for_test();
    app.route_line(":tester!t@host JOIN #test\r\n");
    app.route_line(":op!o@h KICK #test tester :you are gone\r\n");
    assert!(app.sessions[0].channels.is_empty());
    assert!(app.sessions[0]
        .log
        .iter_text()
        .any(|l| l.contains("kicked from #test")));
}

#[test]
fn topic_reply_332_sets_channel_topic() {
    let mut app = IrcApp::for_test();
    app.route_line(":tester!t@host JOIN #test\r\n");
    app.route_line(":server 332 tester #test :Welcome to the channel\r\n");
    assert_eq!(app.sessions[0].channels[0].topic, "Welcome to the channel");
    assert!(app.sessions[0].channels[0]
        .transcript
        .iter_text()
        .any(|l| l.contains("Topic")));
}

/// Own channel modes are cached against the member-list generation (the
/// frontend asks every frame) — must still track a mode change or nick change.
#[test]
fn own_channel_modes_follow_membership_changes() {
    let mut app = IrcApp::for_test();
    app.route_line(":tester!t@h JOIN #test\r\n");
    app.route_line(":server 353 tester = #test :@alice tester\r\n");
    assert!(
        app.own_channel_modes(0, 0).is_empty(),
        "no status modes to start with"
    );

    // Opped: the cache must notice.
    app.route_line(":alice!a@h MODE #test +o tester\r\n");
    assert_eq!(app.own_channel_modes(0, 0), vec!['o']);
    // Asking again is the cache hit, and must agree.
    assert_eq!(app.own_channel_modes(0, 0), vec!['o']);

    // Voiced as well.
    app.route_line(":alice!a@h MODE #test +v tester\r\n");
    let mut modes = app.own_channel_modes(0, 0);
    modes.sort_unstable();
    assert_eq!(modes, vec!['o', 'v']);

    // Deopped.
    app.route_line(":alice!a@h MODE #test -o tester\r\n");
    assert_eq!(app.own_channel_modes(0, 0), vec!['v']);

    // A nick change rewrites our member entry; the modes follow us.
    app.route_line(":tester!t@h NICK newname\r\n");
    assert_eq!(app.sessions[0].current_nick, "newname");
    assert_eq!(
        app.own_channel_modes(0, 0),
        vec!['v'],
        "the cache must follow a nick change"
    );
}
