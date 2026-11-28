//! Multi-server sessions: auto-reconnect, the remembered-channel
//! rejoin dialog, and the saved-server (Networks) list.

use crate::app::helpers::has_tabs;
use crate::app::IrcApp;
use crate::config::ServerEntry;
use crate::conn::Identity;
use crate::model::Tab;
use crate::session::{server_key, ServerSession};

use super::{sample_server, wire_conn};

#[test]
fn disconnected_with_autoreconnect_keeps_tabs_and_schedules() {
    let mut app = IrcApp::for_test();
    app.sessions[0].auto_reconnect = true;
    app.sessions[0].connected = true;
    app.ensure_channel("#one", "tester");
    let (tx, rx) = std::sync::mpsc::channel();
    let (cmd_tx, _cmd_rx) = std::sync::mpsc::channel();
    app.sessions[0].conn = Some(crate::conn::Connection::from_channels(rx, cmd_tx));
    tx.send(crate::conn::Event::Disconnected).unwrap();
    app.drain_events();
    // Scrollback and tabs survive; a reconnect is armed.
    assert_eq!(app.sessions[0].channels.len(), 1);
    assert_eq!(app.sessions[0].channels[0].name, "#one");
    assert!(app.sessions[0].reconnect_pending);
    assert_eq!(app.sessions[0].reconnect_targets, vec!["#one".to_string()]);
    assert!(app.sessions[0].status.contains("reconnect"));
    assert!(!app.sessions[0].connected);
}

#[test]
fn manual_disconnect_does_not_schedule_reconnect() {
    let mut app = IrcApp::for_test();
    app.sessions[0].auto_reconnect = true;
    app.sessions[0].connected = true;
    app.ensure_channel("#one", "tester");
    app.sessions[0].manual_quit = true; // user pressed Disconnect / /quit
    let (tx, rx) = std::sync::mpsc::channel();
    let (cmd_tx, _cmd_rx) = std::sync::mpsc::channel();
    app.sessions[0].conn = Some(crate::conn::Connection::from_channels(rx, cmd_tx));
    tx.send(crate::conn::Event::Disconnected).unwrap();
    app.drain_events();
    assert!(!app.sessions[0].reconnect_pending);
    assert!(app.sessions[0].channels.is_empty());
    assert_eq!(app.sessions[0].status, "Disconnected");
}

/// Regression: a ban/K-line used to make the sidebar row vanish and the
/// Server tab go invalid the instant `channels`/`dms` cleared, taking the
/// disconnect reason with it. The row/tab must stay up while there's a transcript.
#[test]
fn disconnect_with_no_reconnect_keeps_server_row_and_tab_visible() {
    let mut app = IrcApp::for_test();
    app.sessions[0].connected = true;
    app.ui.active = app.session_tab(0);
    let (tx, rx) = std::sync::mpsc::channel();
    let (cmd_tx, _cmd_rx) = std::sync::mpsc::channel();
    app.sessions[0].conn = Some(crate::conn::Connection::from_channels(rx, cmd_tx));
    tx.send(crate::conn::Event::Line {
        raw: "ERROR :Closing Link: (K-lined)".into(),
        message: None,
    })
    .unwrap();
    tx.send(crate::conn::Event::Disconnected).unwrap();
    app.drain_events();

    assert!(!app.sessions[0].connected);
    assert!(!app.sessions[0].reconnect_pending);
    assert!(app.sessions[0]
        .log
        .iter_text()
        .any(|l| l.contains("K-lined")));
    assert!(has_tabs(&app.sessions[0]));
    assert!(app.active_tab_valid());
}

#[test]
fn reconnect_rejoins_channels_in_background() {
    // like reconnect_rejoins_channels_after_001, checking the automatic
    // rejoin doesn't yank the view onto the newly (re)opened channel tab
    let mut app = IrcApp::for_test();
    app.ui.active = Tab::Connect;
    let _cmd_rx = crate::app::tests::wire_conn(&mut app);
    app.sessions[0].reconnect_targets = vec!["#one".into(), "#two".into()];
    app.route_line(":server 001 tester :Welcome back\r\n");
    assert_eq!(app.sessions[0].channels.len(), 2);
    assert!(matches!(app.ui.active, Tab::Connect));
}

#[test]
fn reconnect_rejoins_channels_after_001() {
    let mut app = IrcApp::for_test();
    let cmd_rx = crate::app::tests::wire_conn(&mut app);
    app.sessions[0].reconnect_targets = vec!["#one".into(), "#two".into()];
    app.ensure_channel("#one", "tester"); // scrollback survived the drop
    app.route_line(":server 001 tester :Welcome back\r\n");
    assert!(app.sessions[0].reconnect_targets.is_empty());
    assert_eq!(app.sessions[0].channels.len(), 2);
    let sent: Vec<String> = cmd_rx
        .try_iter()
        .map(|c| match c {
            crate::conn::Command::Send(raw) => raw,
            other => panic!("expected Send, got {other:?}"),
        })
        .collect();
    assert_eq!(
        sent,
        vec!["JOIN #one\r\n".to_string(), "JOIN #two\r\n".to_string()]
    );
    assert!(app.sessions[0]
        .log
        .iter_text()
        .any(|l| l.contains("Rejoined")));
}

#[test]
fn server_key_normalizes_host_and_port() {
    assert_eq!(
        server_key(" irc.libera.chat ", "6697", true),
        "irc.libera.chat:6697"
    );
    assert_eq!(
        server_key("irc.libera.chat", "6697", false),
        "irc.libera.chat:6697"
    );
    // Unparsable/empty port falls back to the TLS/plain default.
    assert_eq!(server_key("irc.test", "", true), "irc.test:6697");
    assert_eq!(server_key("irc.test", "not-a-port", false), "irc.test:6667");
}

#[test]
fn own_join_echo_is_remembered_for_this_server() {
    let mut app = IrcApp::for_test(); // host "irc.test", port "6667", no TLS
    app.route_line(":tester!u@h JOIN #one\r\n");
    assert_eq!(
        app.remembered_channels.get("irc.test:6667"),
        Some(&vec!["#one".to_string()])
    );
    // The tab opened as usual.
    assert_eq!(app.sessions[0].channels.len(), 1);
    assert_eq!(app.sessions[0].channels[0].name, "#one");
}

#[test]
fn other_users_join_is_not_remembered() {
    let mut app = IrcApp::for_test();
    app.route_line(":bob!u@h JOIN #one\r\n");
    assert!(app.remembered_channels.is_empty());
}

#[test]
fn remembered_channels_are_scoped_per_server() {
    let mut app = IrcApp::for_test();
    app.route_line(":tester!u@h JOIN #one\r\n");
    // Switching server keeps each server's list separate.
    app.sessions[0].set_target("other.test".into(), "6667".into(), false);
    app.route_line(":tester!u@h JOIN #two\r\n");
    assert_eq!(
        app.remembered_channels.get("irc.test:6667"),
        Some(&vec!["#one".to_string()])
    );
    assert_eq!(
        app.remembered_channels.get("other.test:6667"),
        Some(&vec!["#two".to_string()])
    );
}

#[test]
fn own_part_echo_forgets_channel() {
    let mut app = IrcApp::for_test();
    app.route_line(":tester!u@h JOIN #one\r\n");
    assert_eq!(
        app.remembered_channels.get("irc.test:6667").unwrap().len(),
        1
    );
    // Our PART echo drops both the tab and the remembered entry.
    app.route_line(":tester!u@h PART #one\r\n");
    assert!(app.remembered_channels.is_empty());
    assert!(app.sessions[0].channels.is_empty());
}

#[test]
fn leave_channel_forgets_channel_and_sends_part() {
    let mut app = IrcApp::for_test();
    app.route_line(":tester!u@h JOIN #one\r\n");
    let (tx, rx) = std::sync::mpsc::channel();
    let (cmd_tx, cmd_rx) = std::sync::mpsc::channel();
    app.sessions[0].conn = Some(crate::conn::Connection::from_channels(rx, cmd_tx));
    drop(tx); // no events needed
    app.leave_channel(0);
    assert!(app.remembered_channels.is_empty());
    match cmd_rx.try_recv().unwrap() {
        crate::conn::Command::Send(raw) => assert_eq!(raw, "PART #one\r\n"),
        other => panic!("expected Send, got {other:?}"),
    }
}

#[test]
fn part_slash_command_forgets_channel() {
    let mut app = IrcApp::for_test();
    app.route_line(":tester!u@h JOIN #one\r\n");
    let (tx, rx) = std::sync::mpsc::channel();
    let (cmd_tx, cmd_rx) = std::sync::mpsc::channel();
    app.sessions[0].conn = Some(crate::conn::Connection::from_channels(rx, cmd_tx));
    drop(tx);
    app.run_slash_command("part #one");
    assert!(app.remembered_channels.is_empty());
    assert!(app.sessions[0].channels.is_empty());
    match cmd_rx.try_recv().unwrap() {
        crate::conn::Command::Send(raw) => assert_eq!(raw, "PART #one\r\n"),
        other => panic!("expected Send, got {other:?}"),
    }
}

#[test]
fn rejoin_dialog_picks_only_ticked_channels() {
    let mut app = IrcApp::for_test();
    app.sessions[0].rejoin_choices = vec![
        ("#one".to_string(), true),
        ("#two".to_string(), false),
        ("#three".to_string(), true),
    ];
    assert_eq!(
        app.chosen_rejoin_channels(),
        vec!["#one".to_string(), "#three".to_string()]
    );
    app.sessions[0].rejoin_choices[0].1 = false;
    assert_eq!(app.chosen_rejoin_channels(), vec!["#three".to_string()]);
}

#[test]
fn rejoin_dialog_only_shows_once_connected() {
    let mut app = IrcApp::for_test();
    app.sessions[0].rejoin_choices = vec![("#one".to_string(), true)];
    app.sessions[0].show_rejoin_dialog = true;
    assert!(!app.rejoin_dialog_visible());
    app.sessions[0].connected = true;
    assert!(app.rejoin_dialog_visible());
    app.sessions[0].connected = false;
    assert!(!app.rejoin_dialog_visible());
    app.sessions[0].connected = true;
    assert!(app.rejoin_dialog_visible());
    app.sessions[0].show_rejoin_dialog = false;
    assert!(!app.rejoin_dialog_visible());
}

#[test]
fn queued_rejoins_wait_for_001_and_then_join() {
    let mut app = IrcApp::for_test();
    let cmd_rx = crate::app::tests::wire_conn(&mut app);
    // not registered yet: the choice is held, nothing hits the wire
    app.queue_rejoin(vec!["#one".into(), "#two".into()]);
    assert_eq!(
        app.sessions[0].startup_rejoins,
        vec!["#one".to_string(), "#two".to_string()]
    );
    assert!(cmd_rx.try_recv().is_err());
    app.route_line(":server 001 tester :Welcome\r\n");
    assert!(app.sessions[0].startup_rejoins.is_empty());
    let sent: Vec<String> = cmd_rx
        .try_iter()
        .map(|c| match c {
            crate::conn::Command::Send(raw) => raw,
            other => panic!("expected Send, got {other:?}"),
        })
        .collect();
    assert_eq!(
        sent,
        vec!["JOIN #one\r\n".to_string(), "JOIN #two\r\n".to_string()]
    );
    assert_eq!(app.sessions[0].channels.len(), 2);
    assert!(app.sessions[0]
        .log
        .iter_text()
        .any(|l| l.contains("Rejoined")));
}

#[test]
fn rejoin_while_already_registered_joins_immediately() {
    let mut app = IrcApp::for_test();
    let cmd_rx = crate::app::tests::wire_conn(&mut app);
    app.sessions[0].registered = true;
    app.queue_rejoin(vec!["#one".into()]);
    assert!(app.sessions[0].startup_rejoins.is_empty());
    match cmd_rx.try_recv().unwrap() {
        crate::conn::Command::Send(raw) => assert_eq!(raw, "JOIN #one\r\n"),
        other => panic!("expected Send, got {other:?}"),
    }
}

#[test]
fn identity_modal_opens_from_the_menu_action() {
    let mut app = IrcApp::for_test();
    assert!(!app.ui.identity_open);
    app.open_identity_modal();
    assert!(app.ui.identity_open);
}

#[test]
fn networks_modal_opens_from_the_menu_action() {
    let mut app = IrcApp::for_test();
    assert!(!app.ui.networks_open);
    app.open_networks_modal();
    assert!(app.ui.networks_open);
}

#[test]
fn escape_closes_the_open_modals() {
    let mut app = IrcApp::for_test();
    app.ui.identity_open = true;
    app.ui.networks_open = true;
    app.ui.prefs_open = true;
    app.server_edit = Some(ServerEntry::default());
    app.editing_index = Some(0);
    app.close_modals();
    assert!(!app.ui.identity_open);
    assert!(!app.ui.networks_open);
    assert!(!app.ui.prefs_open);
    assert!(app.server_edit.is_none());
    assert!(app.editing_index.is_none());
}

#[test]
fn saving_the_form_returns_to_the_list_view() {
    let mut app = IrcApp::for_test();
    app.begin_server_edit(None);
    app.server_edit.as_mut().unwrap().host = "new.test".into();
    assert!(app.apply_server_edit());
    assert!(app.server_edit.is_none());
    assert!(app.editing_index.is_none());
    assert_eq!(app.active_server, Some(0));
}

#[test]
fn cancel_server_edit_returns_to_the_list_view() {
    let mut app = IrcApp::for_test();
    app.servers.push(sample_server("A", "a.test", "a"));
    app.begin_server_edit(Some(0));
    app.server_edit.as_mut().unwrap().host = "mutated.test".into();
    app.cancel_server_edit();
    assert!(app.server_edit.is_none());
    assert!(app.editing_index.is_none());
    assert_eq!(app.servers[0].host, "a.test");
}

#[test]
fn auto_join_channels_join_on_registration_and_dedupe() {
    let mut app = IrcApp::for_test();
    let cmd_rx = wire_conn(&mut app);
    app.sessions[0].auto_join = vec!["#general".into(), "#linux".into()];
    // #general is also a reconnect target — must be JOINed once
    app.sessions[0].reconnect_targets = vec!["#general".into()];
    app.route_line(":server 001 tester :Welcome\r\n");
    let sent: Vec<String> = cmd_rx
        .try_iter()
        .filter_map(|c| match c {
            crate::conn::Command::Send(raw) => Some(raw),
            _ => None,
        })
        .collect();
    assert_eq!(
        sent,
        vec![
            "JOIN #general\r\n".to_string(),
            "JOIN #linux\r\n".to_string()
        ]
    );
    assert_eq!(app.sessions[0].channels.len(), 2);
}

#[test]
fn active_server_index_falls_back_to_first() {
    let mut app = IrcApp::for_test();
    assert_eq!(app.active_server_index(), None);
    app.servers.push(sample_server("A", "a.test", "a"));
    app.servers.push(sample_server("B", "b.test", "b"));
    assert_eq!(app.active_server_index(), Some(0));
    app.active_server = Some(1);
    assert_eq!(app.active_server_index(), Some(1));
    // stale index (server deleted) falls back to the first
    app.active_server = Some(9);
    assert_eq!(app.active_server_index(), Some(0));
    app.servers.clear();
    assert_eq!(app.active_server_index(), None);
}

#[test]
fn prefill_command_sets_input_and_focus_flag() {
    let mut app = IrcApp::for_test();
    app.prefill_command("/join ");
    assert_eq!(app.ui.input, "/join ");
    assert!(app.ui.focus_input);
}

#[test]
fn two_sessions_route_lines_independently() {
    let mut app = IrcApp::for_test();
    let id = app.alloc_session_id();
    app.sessions.push(ServerSession::new(
        id,
        "Net B".into(),
        "other.test".into(),
        "6667".into(),
        false,
        Identity {
            nick: "bob".into(),
            username: "b".into(),
            realname: "B".into(),
            password: String::new(),
            account: String::new(),
        },
        false,
    ));
    app.sessions[1].current_nick = "bob".into();
    // Join the same channel on both servers.
    app.route_line(":tester!u@h JOIN #dup\r\n"); // session 0 (active)
    app.ui.active = app.session_tab(1);
    app.route_line(":bob!u@h JOIN #dup\r\n"); // session 1
                                              // Each server keeps its own #dup tab.
    assert_eq!(app.sessions[0].channels.len(), 1);
    assert_eq!(app.sessions[1].channels.len(), 1);
    assert_eq!(app.sessions[0].channels[0].name, "#dup");
    assert_eq!(app.sessions[1].channels[0].name, "#dup");
    // A message to #dup on server B must not appear in server A's tab.
    app.route_line(":carol!c@h PRIVMSG #dup :hi from B\r\n");
    assert!(app.sessions[1].channels[0]
        .transcript
        .iter_text()
        .any(|l| l.contains("hi from B")));
    assert!(!app.sessions[0].channels[0]
        .transcript
        .iter_text()
        .any(|l| l.contains("hi from B")));
}

#[test]
fn drain_routes_events_to_their_own_session() {
    let mut app = IrcApp::for_test();
    let id = app.alloc_session_id();
    app.sessions.push(ServerSession::new(
        id,
        String::new(),
        "other.test".into(),
        "6667".into(),
        false,
        Identity {
            nick: "bob".into(),
            username: "b".into(),
            realname: "B".into(),
            password: String::new(),
            account: String::new(),
        },
        false,
    ));
    let (tx0, rx0) = std::sync::mpsc::channel();
    let (cmd_tx0, _) = std::sync::mpsc::channel();
    let (tx1, rx1) = std::sync::mpsc::channel();
    let (cmd_tx1, _) = std::sync::mpsc::channel();
    app.sessions[0].conn = Some(crate::conn::Connection::from_channels(rx0, cmd_tx0));
    app.sessions[1].conn = Some(crate::conn::Connection::from_channels(rx1, cmd_tx1));
    // A line for server A lands in A's state; a line for server B in B's.
    tx0.send(crate::conn::Event::Line {
        raw: ":alice!a@h PRIVMSG tester :hi from A\r\n".into(),
        message: None,
    })
    .unwrap();
    tx1.send(crate::conn::Event::Line {
        raw: ":bob!b@h PRIVMSG guest :hi from B\r\n".into(),
        message: None,
    })
    .unwrap();
    app.drain_events();
    assert!(app.sessions[0].dms[0]
        .transcript
        .iter_text()
        .any(|l| l.contains("hi from A")));
    assert!(app.sessions[1].dms[0]
        .transcript
        .iter_text()
        .any(|l| l.contains("hi from B")));
    assert!(!app.sessions[0].dms[0]
        .transcript
        .iter_text()
        .any(|l| l.contains("hi from B")));
    assert!(!app.sessions[1].dms[0]
        .transcript
        .iter_text()
        .any(|l| l.contains("hi from A")));
}

#[test]
fn disconnect_of_one_server_keeps_the_other() {
    let mut app = IrcApp::for_test();
    let id = app.alloc_session_id();
    app.sessions.push(ServerSession::new(
        id,
        String::new(),
        "other.test".into(),
        "6667".into(),
        false,
        Identity {
            nick: "bob".into(),
            username: "b".into(),
            realname: "B".into(),
            password: String::new(),
            account: String::new(),
        },
        false,
    ));
    app.sessions[1].current_nick = "bob".into();
    app.sessions[0].connected = true;
    app.sessions[1].connected = true;
    app.ensure_channel("#one", "tester"); // session 0 (active)
    app.ui.active = app.session_tab(1);
    app.ensure_channel("#two", "bob"); // session 1
                                       // Session 0's connection drops (unexpected, no auto-reconnect).
    let (tx, rx) = std::sync::mpsc::channel();
    let (cmd_tx, _) = std::sync::mpsc::channel();
    app.sessions[0].conn = Some(crate::conn::Connection::from_channels(rx, cmd_tx));
    tx.send(crate::conn::Event::Disconnected).unwrap();
    app.drain_events();
    // Session 0 is cleared (but kept for a manual reconnect); session 1
    // is untouched, and the active tab stays on session 1.
    assert!(!app.sessions[0].connected);
    assert!(app.sessions[0].channels.is_empty());
    assert!(app.sessions[1].connected);
    assert_eq!(app.sessions[1].channels.len(), 1);
    assert!(matches!(app.ui.active, Tab::Channel(si, _) if si == app.sessions[1].id));
}

#[test]
fn closing_a_server_tab_removes_only_that_session() {
    let mut app = IrcApp::for_test();
    let id = app.alloc_session_id();
    app.sessions.push(ServerSession::new(
        id,
        "Net B".into(),
        "other.test".into(),
        "6667".into(),
        false,
        Identity {
            nick: "bob".into(),
            username: "b".into(),
            realname: "B".into(),
            password: String::new(),
            account: String::new(),
        },
        false,
    ));
    app.sessions[1].current_nick = "bob".into();
    app.ensure_channel("#one", "tester"); // session 0 (active)
    app.ui.active = app.session_tab(1);
    app.ensure_channel("#two", "bob"); // session 1
    app.close_tab(app.session_tab(1));
    // Only session 1 is gone; session 0's channel survives untouched.
    assert_eq!(app.sessions.len(), 1);
    assert_eq!(app.sessions[0].channels.len(), 1);
    assert_eq!(app.sessions[0].channels[0].name, "#one");
    assert!(matches!(app.ui.active, Tab::Connect));
}

#[test]
fn do_connect_with_empty_host_creates_no_session() {
    let mut app = IrcApp::for_test();
    app.host = String::new();
    app.do_connect();
    assert_eq!(app.sessions.len(), 1); // the for_test preset only
    assert!(app.status.contains("Enter a server host first"));
}

/// Asking to connect switches the view to that session's server log — the
/// live attempt in progress, not wherever the user happened to be.
#[test]
fn do_connect_switches_to_the_sessions_server_log() {
    let mut app = IrcApp::for_test(); // session 0 = irc.test:6667, disconnected
    app.ui.active = Tab::Dcc;
    app.do_connect();
    assert_eq!(app.sessions.len(), 1); // reused, not appended
    assert_eq!(app.ui.active, app.session_tab(0));
}

#[test]
fn rejected_do_connect_leaves_the_view_alone() {
    let mut app = IrcApp::for_test();
    app.host = String::new();
    app.ui.active = Tab::Dcc;
    app.do_connect();
    assert_eq!(app.ui.active, Tab::Dcc);
}

#[test]
fn quick_connect_creates_a_session_and_switches_to_its_log() {
    let mut app = IrcApp::for_test(); // session 0 = irc.test:6667, disconnected
    app.ui.networks_open = true;
    app.ui.quick_connect_open = true;
    app.ui.quick_connect_input = "ircs://irc.other.test:6697".into();
    app.quick_connect(&crate::quick_connect::QuickAddress {
        host: "irc.other.test".into(),
        port: 6697,
        tls: true,
    });
    assert_eq!(app.sessions.len(), 2);
    let new_session = &app.sessions[1];
    assert_eq!(new_session.host, "irc.other.test");
    assert_eq!(new_session.port, "6697");
    assert!(new_session.tls);
    assert_eq!(app.ui.active, app.session_tab(1));
    assert!(!app.ui.networks_open);
    assert!(!app.ui.quick_connect_open);
    assert!(app.ui.quick_connect_input.is_empty());
}

#[test]
fn quick_connect_reuses_a_disconnected_session_for_the_same_address() {
    let mut app = IrcApp::for_test(); // session 0 = irc.test:6667, disconnected
    app.quick_connect(&crate::quick_connect::QuickAddress {
        host: "irc.test".into(),
        port: 6667,
        tls: false,
    });
    assert_eq!(app.sessions.len(), 1);
}

#[test]
fn quick_connect_with_no_identity_creates_no_session() {
    let mut app = IrcApp::for_test();
    app.nick = String::new();
    app.ui.networks_open = true;
    app.quick_connect(&crate::quick_connect::QuickAddress {
        host: "irc.other.test".into(),
        port: 6697,
        tls: true,
    });
    assert_eq!(app.sessions.len(), 1);
    assert!(app.status.contains("Nickname and username are required"));
    assert!(app.ui.networks_open);
}

#[test]
fn find_reusable_session_picks_disconnected_same_server() {
    let mut app = IrcApp::for_test(); // session 0 = irc.test:6667, not connected
    assert_eq!(
        app.find_reusable_session("irc.test", "6667", false),
        Some(0)
    );
    app.sessions[0].connected = true; // never re-used while still connected
    assert_eq!(app.find_reusable_session("irc.test", "6667", false), None);
    app.sessions[0].connected = false;
    assert_eq!(app.find_reusable_session("irc.test", "6697", false), None);
    assert_eq!(app.find_reusable_session("irc.test", "6667", true), None);
    assert_eq!(app.find_reusable_session("other.test", "6667", false), None);
}

#[test]
fn auto_connect_servers_connects_only_flagged_entries() {
    let mut app = IrcApp::for_test();
    let starting_sessions = app.sessions.len();

    let mut auto = sample_server("Auto Net", "irc.auto.test", "autonick");
    auto.auto_connect = true;
    let mut manual = sample_server("Manual Net", "irc.manual.test", "manualnick");
    manual.auto_connect = false;
    app.servers.push(auto);
    app.servers.push(manual);

    app.auto_connect_servers();

    assert_eq!(app.sessions.len(), starting_sessions + 1);
    assert!(
        app.sessions.iter().any(|s| s.host == "irc.auto.test"),
        "the auto_connect-flagged server never got a session"
    );
    assert!(
        !app.sessions.iter().any(|s| s.host == "irc.manual.test"),
        "the non-flagged server should stay untouched until the user connects it"
    );
}

#[test]
fn auto_connect_servers_connects_every_flagged_entry() {
    let mut app = IrcApp::for_test();
    let starting_sessions = app.sessions.len();

    let mut a = sample_server("A", "irc.a.test", "nick");
    a.auto_connect = true;
    let mut b = sample_server("B", "irc.b.test", "nick");
    b.auto_connect = true;
    app.servers.push(a);
    app.servers.push(b);

    app.auto_connect_servers();

    assert_eq!(app.sessions.len(), starting_sessions + 2);
    assert!(app.sessions.iter().any(|s| s.host == "irc.a.test"));
    assert!(app.sessions.iter().any(|s| s.host == "irc.b.test"));
}

#[test]
fn rejoin_queued_before_001_populates_user_list_via_353() {
    let mut app = IrcApp::for_test();
    let (cmd_tx, cmd_rx) = std::sync::mpsc::channel();
    let (_tx, rx) = std::sync::mpsc::channel();
    app.sessions[0].conn = Some(crate::conn::Connection::from_channels(rx, cmd_tx));
    // transport is up but 001 hasn't arrived: Rejoin's choice is queued, not sent
    app.sessions[0].connected = true;
    app.sessions[0].show_rejoin_dialog = true;
    app.sessions[0].rejoin_choices = vec![("#miky".into(), true)];
    app.queue_rejoin(vec!["#miky".into()]);
    assert_eq!(app.sessions[0].startup_rejoins, vec!["#miky".to_string()]);
    app.route_line(":server 001 tester :Welcome\r\n");
    assert_eq!(app.sessions[0].channels.len(), 1);
    let sent: Vec<String> = cmd_rx
        .try_iter()
        .map(|c| match c {
            crate::conn::Command::Send(raw) => raw,
            other => panic!("expected Send, got {other:?}"),
        })
        .collect();
    assert_eq!(sent, vec!["JOIN #miky\r\n".to_string()]);
    app.route_line(":tester!u@h JOIN #miky\r\n");
    app.route_line(":server 353 tester = #miky :@alice bob tester\r\n");
    assert_eq!(app.sessions[0].channels[0].users.len(), 3);
    assert!(app.sessions[0].channels[0]
        .users
        .iter()
        .any(|u| u.nick == "alice"));
}

#[test]
fn rejoin_through_real_connection_populates_users() {
    // a fake IRC server speaking enough Rizon-style protocol (CAP LS/END,
    // PING/PONG, 001/005/376, then JOIN echo + 353 + 366)
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let server = std::thread::spawn(move || {
        use std::io::{BufRead, BufReader, Write};
        let (mut sock, _) = listener.accept().unwrap();
        let reader = BufReader::new(sock.try_clone().unwrap());
        for line in reader.lines() {
            let line = line.unwrap();
            if line.starts_with("CAP LS") {
                let _ = writeln!(sock, ":fake CAP * LS :sasl multi-prefix server-time");
                let _ = sock.flush();
            } else if let Some(req) = line.strip_prefix("CAP REQ :") {
                let _ = writeln!(sock, ":fake CAP * ACK :{}", req.trim());
                let _ = sock.flush();
            } else if line.starts_with("CAP END") {
                let _ = writeln!(sock, ":fake 001 testnick :Welcome to fake");
                let _ = writeln!(sock, ":fake 005 testnick PREFIX=(ov)@+ :are supported");
                let _ = writeln!(sock, ":fake 376 testnick :End of /MOTD");
                let _ = sock.flush();
            } else if line.starts_with("JOIN #miky") {
                let _ = writeln!(sock, ":testnick!u@h JOIN :#miky");
                let _ = writeln!(sock, ":fake 353 testnick = #miky :@alice bob testnick");
                let _ = writeln!(sock, ":fake 366 testnick #miky :End of /NAMES list.");
                let _ = sock.flush();
            }
        }
    });

    let mut app = IrcApp::for_test();
    let tls = app.sessions[0].tls;
    app.sessions[0].set_target("127.0.0.1".into(), port.to_string(), tls);
    app.sessions[0].nick = "testnick".into();
    app.sessions[0].username = "hh".into();
    app.sessions[0].realname = "hh".into();
    app.sessions[0].current_nick = "testnick".into();
    let remembered = std::collections::HashMap::new();
    app.sessions[0].do_connect(&app.waker, &remembered, false);

    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while !app.sessions[0].registered && std::time::Instant::now() < deadline {
        app.drain_events();
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    assert!(
        app.sessions[0].registered,
        "never registered against fake server"
    );

    app.sessions[0].rejoin_choices = vec![("#miky".into(), true)];
    let chosen = app.sessions[0].chosen_rejoin_channels();
    let sessions = &mut app.sessions;
    let remembered_channels = &mut app.remembered_channels;
    let channel_history = &mut app.channel_history;
    let attention_pending = &mut app.attention_pending;
    let settings_dirty = &mut app.settings_dirty;
    let active = &mut app.ui.active;
    let dcc = &mut app.dcc;
    let xdcc = &mut app.xdcc;
    let mut g = crate::model::Global {
        active,
        remembered_channels,
        show_pings: app.ui.show_pings,
        motd_display: app.ui.motd_display,
        time_display: app.ui.time_display,
        channel_history,
        save_channel_history: app.ui.save_channel_history,
        channel_history_lines: app.ui.channel_history_lines,
        attention_pending,
        settings_dirty,
        dcc,
        xdcc,
    };
    sessions[0].queue_rejoin(chosen, &mut g);

    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while std::time::Instant::now() < deadline {
        app.drain_events();
        if !app.sessions[0].channels.is_empty() && app.sessions[0].channels[0].users.len() >= 3 {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    assert!(
        !app.sessions[0].channels.is_empty(),
        "channel tab never opened"
    );
    assert_eq!(app.sessions[0].channels[0].users.len(), 3);
    assert!(app.sessions[0].channels[0]
        .users
        .iter()
        .any(|u| u.nick == "alice"));
    drop(server); // would otherwise block forever on the still-open socket
}

#[test]
fn rejoin_queued_before_001_sends_join_through_drain() {
    // bug repro: Rejoin clicked before 001 fires from the 001 arm INSIDE
    // drain(), where the connection is temporarily taken out — send_raw
    // must not silently drop the JOIN
    let mut app = IrcApp::for_test();
    let (tx, rx) = std::sync::mpsc::channel();
    let (cmd_tx, cmd_rx) = std::sync::mpsc::channel();
    app.sessions[0].conn = Some(crate::conn::Connection::from_channels(rx, cmd_tx));
    app.sessions[0].connected = true;
    app.sessions[0].startup_rejoins = vec!["#miky".into()];
    tx.send(crate::conn::Event::Line {
        raw: ":server 001 tester :Welcome\r\n".into(),
        message: None,
    })
    .unwrap();
    app.drain_events();
    let sent: Vec<String> = cmd_rx
        .try_iter()
        .map(|c| match c {
            crate::conn::Command::Send(raw) => raw,
            other => panic!("expected Send, got {other:?}"),
        })
        .collect();
    assert_eq!(sent, vec!["JOIN #miky\r\n".to_string()]);
}

#[test]
fn rejoin_clicked_after_001_populates_user_list_via_353() {
    let mut app = IrcApp::for_test();
    let (cmd_tx, _cmd_rx) = std::sync::mpsc::channel();
    let (_tx, rx) = std::sync::mpsc::channel();
    app.sessions[0].conn = Some(crate::conn::Connection::from_channels(rx, cmd_tx));
    app.sessions[0].connected = true;
    app.sessions[0].registered = true;
    app.sessions[0].show_rejoin_dialog = true;
    app.sessions[0].rejoin_choices = vec![("#miky".into(), true)];
    app.queue_rejoin(vec!["#miky".into()]);
    assert!(app.sessions[0].startup_rejoins.is_empty());
    assert_eq!(app.sessions[0].channels.len(), 1);
    app.route_line(":tester!u@h JOIN #miky\r\n");
    app.route_line(":server 353 tester = #miky :@alice bob tester\r\n");
    assert_eq!(app.sessions[0].channels[0].users.len(), 3);
}

/// A server that never answers `CAP REQ` must not hold the client in
/// registration limbo forever — `CAP_NEGOTIATION_TIMEOUT` bounds it.
#[test]
fn cap_negotiation_timeout_registers_anyway_when_a_server_never_answers() {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let server = std::thread::spawn(move || {
        use std::io::{BufRead, BufReader, Write};
        let (mut sock, _) = listener.accept().unwrap();
        let reader = BufReader::new(sock.try_clone().unwrap());
        for line in reader.lines() {
            let Ok(line) = line else { break };
            if line.starts_with("CAP LS") {
                // offer, then go silent on the request — the deadlock this guards
                let _ = writeln!(sock, ":fake CAP * LS :multi-prefix server-time");
                let _ = sock.flush();
            } else if line.starts_with("CAP END") {
                // only reached because the client timed out; socket stays
                // open, or closing it would deliver 001+disconnect in the
                // same drain and clear registered again
                let _ = writeln!(sock, ":fake 001 testnick :Welcome to fake");
                let _ = sock.flush();
            }
        }
    });

    let mut app = IrcApp::for_test();
    let tls = app.sessions[0].tls;
    app.sessions[0].set_target("127.0.0.1".into(), port.to_string(), tls);
    app.sessions[0].nick = "testnick".into();
    app.sessions[0].current_nick = "testnick".into();
    let remembered = std::collections::HashMap::new();
    app.sessions[0].do_connect(&app.waker, &remembered, false);

    // margin over CAP_NEGOTIATION_TIMEOUT (10s): asserts it fired, not how fast
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(25);
    while !app.sessions[0].registered && std::time::Instant::now() < deadline {
        app.drain_events();
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    assert!(
        app.sessions[0].registered,
        "capability negotiation deadlocked registration"
    );
    app.sessions[0].disconnect();
    let _ = server.join();
}

/// Closing one DCC chat must not silently re-point an open tab at a
/// different peer (remove_chat shifts later chats down by one).
#[cfg(feature = "dcc")]
#[test]
fn closing_an_earlier_dcc_chat_keeps_the_active_one_pointing_at_its_own_peer() {
    let mut app = IrcApp::for_test();
    app.route_line(":alice!a@h PRIVMSG tester :\u{1}DCC CHAT chat 127.0.0.1 54321\u{1}\r\n");
    app.accept_dcc_offer(app.dcc.pending_offers[0].id);
    app.route_line(":bob!b@h PRIVMSG tester :\u{1}DCC CHAT chat 127.0.0.1 54322\u{1}\r\n");
    app.accept_dcc_offer(app.dcc.pending_offers[0].id);
    assert_eq!(app.dcc.chats.len(), 2);
    assert_eq!(app.dcc.chats[0].peer, "alice");
    assert_eq!(app.dcc.chats[1].peer, "bob");

    // looking at bob's chat, close alice's
    app.activate_tab(app.dcc_chat_tab(1));
    app.close_tab(app.dcc_chat_tab(0));

    assert_eq!(app.dcc.chats.len(), 1);
    let Tab::DccChat(active) = app.ui.active else {
        panic!("expected a DCC chat tab, got {:?}", app.ui.active);
    };
    let idx = app.dcc.chat_index(active).expect("the chat still exists");
    assert_eq!(
        app.dcc.chats[idx].peer, "bob",
        "the open tab must still be bob's conversation"
    );
}

#[cfg(feature = "dcc")]
#[test]
fn closing_the_active_dcc_chat_falls_back() {
    let mut app = IrcApp::for_test();
    app.route_line(":alice!a@h PRIVMSG tester :\u{1}DCC CHAT chat 127.0.0.1 54321\u{1}\r\n");
    app.accept_dcc_offer(app.dcc.pending_offers[0].id);
    let chat_tab = app.dcc_chat_tab(0);
    app.activate_tab(chat_tab);
    app.close_tab(chat_tab);
    assert!(app.dcc.chats.is_empty());
    assert_eq!(app.ui.active, Tab::Connect); // no session connected: falls back to Servers
}

#[test]
fn joining_channels_updates_the_list_without_writing_per_event() {
    let mut app = IrcApp::for_test();
    let key = crate::session::server_key(
        &app.sessions[0].host,
        &app.sessions[0].port,
        app.sessions[0].tls,
    );

    for chan in ["#one", "#two", "#three"] {
        app.route_line(&format!(":tester!t@h JOIN {chan}\r\n"));
    }
    assert_eq!(
        app.remembered_channels.get(&key).map(Vec::as_slice),
        Some(["#one".to_string(), "#two".to_string(), "#three".to_string()].as_slice()),
        "every join must be remembered"
    );
    assert!(
        app.settings_dirty || app.settings_save_due.is_some(),
        "the joins must have requested a save"
    );

    app.route_line(":tester!t@h PART #two\r\n");
    assert_eq!(
        app.remembered_channels.get(&key).map(Vec::as_slice),
        Some(["#one".to_string(), "#three".to_string()].as_slice()),
        "a part must be forgotten"
    );

    app.route_line(":tester!t@h PART #one\r\n");
    app.route_line(":tester!t@h PART #three\r\n");
    assert!(!app.remembered_channels.contains_key(&key));
}

#[test]
fn a_burst_of_joins_arms_a_single_deadline() {
    let mut app = IrcApp::for_test();
    for i in 0..20 {
        app.route_line(&format!(":tester!t@h JOIN #chan{i}\r\n"));
    }
    app.tick();
    let first = app.settings_save_due;
    assert!(first.is_some(), "a save should be pending");

    for i in 20..40 {
        app.route_line(&format!(":tester!t@h JOIN #chan{i}\r\n"));
    }
    app.tick();
    assert_eq!(
        app.settings_save_due, first,
        "further joins must not push the deadline out or add another"
    );
}

#[test]
fn a_saved_servers_certificate_setting_reaches_its_session() {
    let mut app = IrcApp::for_test();
    let mut strict = sample_server("Strict", "strict.invalid", "tester");
    strict.tls = true;
    strict.require_valid_cert = true;
    app.servers.push(strict);
    app.connect_to_server(0);
    let si = app
        .sessions
        .iter()
        .position(|s| s.host == "strict.invalid")
        .expect("a session for the saved server");
    assert!(app.sessions[si].require_valid_cert);

    // a quick connect to the same address has no such setting
    let addr = crate::quick_connect::parse_address("strict.invalid:6667").unwrap();
    app.quick_connect(&addr);
    let si = app
        .sessions
        .iter()
        .position(|s| s.host == "strict.invalid" && s.port == "6667" && !s.tls)
        .expect("a quick-connect session");
    assert!(!app.sessions[si].require_valid_cert);
}

/// A server answers the user's own QUIT with `ERROR :Closing Link` — that
/// is the disconnect they asked for, not an error to raise in the event
/// strip. A real drop still raises one.
#[test]
fn error_after_the_users_own_quit_raises_no_alert() {
    let mut app = IrcApp::for_test();
    app.sessions[0].connected = true;
    app.sessions[0].disconnect();
    app.route_line("ERROR :Closing Link: tester[host] (Quit: bye)");
    assert_eq!(app.sessions[0].alert, None);

    let mut app = IrcApp::for_test();
    app.sessions[0].connected = true;
    app.route_line("ERROR :Closing Link: tester[host] (Ping timeout)");
    assert_eq!(
        app.sessions[0].alert.as_ref().map(|a| a.kind),
        Some(crate::model::AlertKind::Connection)
    );
}

/// The `ERROR` that follows a `464` must not replace its Auth alert (and
/// with it the "Identity…" fix) with a generic connection one.
#[test]
fn error_after_a_password_mismatch_keeps_the_auth_alert() {
    let mut app = IrcApp::for_test();
    app.sessions[0].connected = true;
    app.route_line(":irc.test 464 * :Password incorrect");
    app.route_line("ERROR :Closing Link: tester[host] (Bad password)");
    assert_eq!(
        app.sessions[0].alert.as_ref().map(|a| a.kind),
        Some(crate::model::AlertKind::Auth)
    );
}

#[test]
fn xdcc_presets_add_each_network_once() {
    let mut app = IrcApp::for_test();
    app.servers = vec![sample_server("Mine", "IRC.Rizon.net", "me")];
    let added = app.add_xdcc_presets();
    assert_eq!(added, crate::app::XDCC_PRESETS.len() - 1);
    assert_eq!(
        app.servers
            .iter()
            .filter(|s| s.host.eq_ignore_ascii_case("irc.rizon.net"))
            .count(),
        1
    );
    let abjects = app
        .servers
        .iter()
        .find(|s| s.host == "irc.abjects.net")
        .expect("preset added");
    assert!(abjects.auto_join.contains("#moviegods"));
    assert!(!abjects.override_identity);
    assert_eq!(app.add_xdcc_presets(), 0);
}
