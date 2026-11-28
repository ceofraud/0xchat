//! Connecting and the state the first-run checklist reads: the identity,
//! network and chat steps, restoring last session's connections, the
//! connect/fail/reconnect lifecycle, and editing saved-server entries.

use crate::app::helpers::{parse_auto_join, session_row_state, tls_badge};
use crate::app::IrcApp;
use crate::conn::Identity;
use crate::ids::{ChannelId, SessionId};
use crate::model::Tab;
use crate::session::ServerSession;
use crate::wake::Waker;

use super::sample_server;

/// "Restore Connections" starts done — a fresh install has nothing
/// remembered from a prior close to offer restoring.
#[test]
fn first_run_checklist_starts_unchecked() {
    let mut app = IrcApp::for_test();
    app.sessions.clear();
    assert!(!app.identity_configured);
    assert!(!app.sessions.iter().any(|s| s.connected || s.registered));
    assert!(app.restore_connections.is_empty());
    assert!(!app
        .sessions
        .iter()
        .any(|s| !s.channels.is_empty() || !s.dms.is_empty()));
}

#[test]
fn restore_connections_step_reconnects_and_clears() {
    let mut app = IrcApp::for_test();
    app.sessions.clear();
    app.servers.push(sample_server("Net", "irc.test", "tester"));
    app.restore_connections = vec!["irc.test:6667".to_string()];

    app.restore_connections();

    assert!(app.restore_connections.is_empty());
    assert!(app
        .sessions
        .iter()
        .any(|s| s.host == "irc.test" && s.port == "6667"));
}

#[test]
fn restore_connections_skips_unmatched_keys() {
    let mut app = IrcApp::for_test();
    app.sessions.clear();
    app.restore_connections = vec!["gone.example:6667".to_string()];

    app.restore_connections();

    assert!(app.restore_connections.is_empty());
    assert!(app.sessions.is_empty());
}

/// A settings save landing before "Restore Connections" is clicked must
/// not wipe `last_connected_servers` back to empty.
#[test]
fn current_config_preserves_pending_restore_list_when_nothing_is_connected() {
    let mut app = IrcApp::for_test();
    app.sessions.clear();
    app.restore_connections = vec!["irc.test:6667".to_string()];

    let cfg = app.current_config();

    assert_eq!(
        cfg.last_connected_servers,
        vec!["irc.test:6667".to_string()]
    );
}

#[test]
fn current_config_prefers_live_sessions_over_pending_restore_list() {
    let mut app = IrcApp::for_test();
    let tls = app.sessions[0].tls;
    app.sessions[0].set_target("irc.live.test".into(), "6667".into(), tls);
    app.sessions[0].connected = true;
    app.restore_connections = vec!["irc.stale.test:6667".to_string()];

    let cfg = app.current_config();

    assert_eq!(
        cfg.last_connected_servers,
        vec!["irc.live.test:6667".to_string()]
    );
}

#[test]
fn mark_identity_configured_sets_only_the_identity_flag() {
    let mut app = IrcApp::for_test();
    assert!(!app.identity_configured);
    app.mark_identity_configured();
    assert!(app.identity_configured);
}

#[test]
fn network_and_chat_steps_follow_session_state() {
    let mut app = IrcApp::for_test();
    assert!(!app.sessions[0].registered);
    assert!(app.sessions[0].channels.is_empty());

    app.sessions[0].registered = true;
    assert!(app.sessions.iter().any(|s| s.connected || s.registered));
    assert!(!app
        .sessions
        .iter()
        .any(|s| !s.channels.is_empty() || !s.dms.is_empty()));

    app.route_line(":tester!t@host JOIN #test\r\n");
    assert!(app
        .sessions
        .iter()
        .any(|s| !s.channels.is_empty() || !s.dms.is_empty()));
}

#[test]
fn session_matches_and_saved_server_connected() {
    let mut app = IrcApp::for_test(); // session 0 = irc.test:6667, no TLS
    assert_eq!(app.session_matches("irc.test", "6667", false), Some(0));
    // Port and TLS are part of the server identity.
    assert_eq!(app.session_matches("irc.test", "6667", true), None);
    assert_eq!(app.session_matches("irc.test", "6697", false), None);
    assert_eq!(app.session_matches("other.test", "6667", false), None);
    // A saved server with a live session reports as connected.
    app.servers.push(sample_server("Net", "irc.test", "tester"));
    assert!(!app.saved_server_connected(0));
    app.sessions[0].connected = true;
    assert!(app.saved_server_connected(0));
}

#[test]
fn active_tab_valid_gates_on_session_connected() {
    let mut app = IrcApp::for_test();
    // The Servers tab is always valid.
    app.ui.active = Tab::Connect;
    assert!(app.active_tab_valid());
    // Server/channel/private tabs need their session connected.
    app.ui.active = app.session_tab(0);
    assert!(!app.active_tab_valid());
    app.sessions[0].connected = true;
    assert!(app.active_tab_valid());
    app.ui.active = Tab::Channel(app.sessions[0].id, ChannelId::new(0));
    assert!(app.active_tab_valid());
    // The channel browser additionally needs a listing in progress.
    app.ui.active = app.channel_list_tab(0);
    assert!(!app.active_tab_valid());
    app.sessions[0].channel_list_open = true;
    assert!(app.active_tab_valid());
    // A tab pointing at a removed (or never-existing) session is never
    // valid — an id that resolves to nothing, unlike a stale position,
    // can never silently "resolve" to some other session instead.
    app.ui.active = Tab::Server(SessionId::new(999));
    assert!(!app.active_tab_valid());
}

#[test]
fn active_tab_valid_holds_server_tab_while_connecting() {
    let mut app = IrcApp::for_test();
    // A connect attempt in flight keeps the Server tab open even before
    // the transport is up, so a connect error stays visible there.
    app.ui.active = app.session_tab(0);
    assert!(!app.active_tab_valid());
    app.sessions[0].connecting = true;
    assert!(app.active_tab_valid());
    // Channel/private tabs still need the connection to be up.
    app.ui.active = Tab::Channel(app.sessions[0].id, ChannelId::new(0));
    assert!(!app.active_tab_valid());
    // Once connected the Server tab is valid on its own.
    app.sessions[0].connecting = false;
    app.sessions[0].connected = true;
    app.ui.active = app.session_tab(0);
    assert!(app.active_tab_valid());
}

#[test]
fn session_row_state_shows_state_not_raw_error() {
    // A failed connect's raw error is NOT echoed in the live-connections
    // list between the global identity and the server widgets — it lives
    // in the server tab's transcript and the status bar instead.
    let mut app = IrcApp::for_test();
    app.sessions[0].status = "connect failed: could not resolve host".into();
    app.sessions[0].connecting = false;
    assert_eq!(session_row_state(&app.sessions[0]), "not connected");
    // While a connect attempt runs, the list says so neutrally.
    app.sessions[0].connecting = true;
    assert_eq!(session_row_state(&app.sessions[0]), "connecting…");
    // Transport up / registered keep their distinct states.
    app.sessions[0].connecting = false;
    app.sessions[0].connected = true;
    assert_eq!(session_row_state(&app.sessions[0]), "registering…");
    app.sessions[0].registered = true;
    assert_eq!(session_row_state(&app.sessions[0]), "connected");
}

#[test]
fn tls_badge_flags_unverified_connections() {
    assert_eq!(tls_badge(true, false), "TLS");
    assert_eq!(tls_badge(true, true), "TLS (certificate not verified)");
    assert_eq!(tls_badge(false, true), "plain");
    assert_eq!(tls_badge(false, false), "plain");
}

#[test]
fn tls_cert_mismatch_surfaces_warning_in_server_log() {
    use std::time::Duration;

    // two connections: verified attempt aborts on the wrong cert, then the fallback connects
    let (port, server) =
        crate::test_tls::spawn_wrong_host_server(b":srv 001 tester :Welcome\r\n", 2);

    let mut app = IrcApp::for_test();
    app.sessions[0].set_target("127.0.0.1".into(), port.to_string(), true);
    app.sessions[0].do_connect(&Waker::noop(), &std::collections::HashMap::new(), false);

    let deadline = std::time::Instant::now() + Duration::from_secs(6);
    while std::time::Instant::now() < deadline && !app.sessions[0].tls_unverified {
        app.drain_events();
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(app.sessions[0].tls_unverified);
    assert!(
        app.sessions[0]
            .log
            .iter_text()
            .any(|l| l.starts_with("[tls]") && l.contains("not authenticated")),
        "log: {:?}",
        app.sessions[0].log
    );
    let _ = server.join();
}

#[test]
fn connecting_cleared_when_transport_comes_up_or_drops() {
    let mut app = IrcApp::for_test();
    app.sessions[0].connecting = true;
    let (tx, rx) = std::sync::mpsc::channel();
    let (cmd_tx, _cmd_rx) = std::sync::mpsc::channel();
    app.sessions[0].conn = Some(crate::conn::Connection::from_channels(rx, cmd_tx));
    tx.send(crate::conn::Event::Connected(None)).unwrap();
    app.drain_events();
    assert!(app.sessions[0].connected);
    assert!(!app.sessions[0].connecting);
    // A drop clears it again.
    app.sessions[0].connecting = true;
    tx.send(crate::conn::Event::Disconnected).unwrap();
    app.drain_events();
    assert!(!app.sessions[0].connected);
    assert!(!app.sessions[0].connecting);
}

#[test]
fn failed_connect_ends_the_attempt_and_keeps_the_server_tab_open() {
    // 127.0.0.1:1 is a closed loopback port — fails instantly (connection
    // refused). The socket thread exits without a Disconnected, so the
    // Error itself must end the attempt; the transcript keeps the tab open.
    let mut app = IrcApp::for_test();
    app.sessions[0].set_target("127.0.0.1".into(), "1".into(), false);
    app.sessions[0].auto_reconnect = false;
    app.sessions[0].do_connect(&Waker::noop(), &std::collections::HashMap::new(), false);
    assert!(app.sessions[0].connecting);
    assert_eq!(session_row_state(&app.sessions[0]), "connecting…");
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while std::time::Instant::now() < deadline
        && !app.sessions[0]
            .log
            .iter_text()
            .any(|l| l.starts_with("[error]"))
    {
        app.drain_events();
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    assert!(app.sessions[0]
        .log
        .iter_text()
        .any(|l| l.starts_with("[error]")));
    assert!(!app.sessions[0].connecting);
    assert!(
        app.sessions[0].conn.is_none(),
        "the dead connection is dropped"
    );
    assert!(app.sessions[0].status.contains("failed"));
    assert_eq!(session_row_state(&app.sessions[0]), "not connected");
    app.ui.active = app.session_tab(0);
    assert!(app.active_tab_valid(), "the Server tab stays open");
}

#[test]
fn failed_connect_with_auto_reconnect_shows_reconnecting() {
    let mut app = IrcApp::for_test();
    app.sessions[0].set_target("127.0.0.1".into(), "1".into(), false);
    app.sessions[0].auto_reconnect = true;
    app.sessions[0].do_connect(&Waker::noop(), &std::collections::HashMap::new(), false);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while std::time::Instant::now() < deadline && !app.sessions[0].reconnect_pending {
        app.drain_events();
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    assert!(app.sessions[0].reconnect_pending);
    assert!(!app.sessions[0].connecting);
    assert_eq!(session_row_state(&app.sessions[0]), "reconnecting…");
}

#[test]
fn stalled_transport_does_not_block_do_connect() {
    // do_connect must return immediately even when the server stalls mid-handshake
    use std::net::TcpListener;
    use std::thread;
    use std::time::{Duration, Instant};

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let server = thread::spawn(move || {
        // accept but never answer the TLS handshake
        let _ = listener.accept();
        thread::sleep(Duration::from_secs(2));
    });

    let mut app = IrcApp::for_test();
    app.sessions[0].set_target("127.0.0.1".into(), addr.port().to_string(), true);
    let start = Instant::now();
    app.sessions[0].do_connect(&Waker::noop(), &std::collections::HashMap::new(), false);
    assert!(
        start.elapsed() < Duration::from_millis(1000),
        "do_connect blocked for {:?} — the transport is running on the GUI thread",
        start.elapsed()
    );

    let deadline = Instant::now() + Duration::from_secs(6);
    while Instant::now() < deadline
        && !app.sessions[0]
            .log
            .iter_text()
            .any(|l| l.starts_with("[error]"))
    {
        app.drain_events();
        thread::sleep(Duration::from_millis(20));
    }
    // the failed handshake ended the attempt
    assert!(!app.sessions[0].connecting);
    assert!(app.sessions[0]
        .log
        .iter_text()
        .any(|l| l.starts_with("[error]")));
    let _ = server.join();
}

#[test]
fn session_label_uses_name_then_host_then_server() {
    let mut app = IrcApp::for_test();
    // No name: falls back to the session's host.
    assert_eq!(app.session_label(0), "irc.test");
    let (port, tls) = (app.sessions[0].port.clone(), app.sessions[0].tls);
    app.sessions[0].set_target(String::new(), port, tls);
    assert_eq!(app.session_label(0), "Server");
    // A name (copied from the saved server at connect time) wins.
    app.sessions[0].name = "Libera Chat".into();
    let (port, tls) = (app.sessions[0].port.clone(), app.sessions[0].tls);
    app.sessions[0].set_target("irc.libera.chat".into(), port, tls);
    assert_eq!(app.session_label(0), "Libera Chat");
    app.sessions[0].name = String::new();
    assert_eq!(app.session_label(0), "irc.libera.chat");
}

#[test]
fn load_server_into_active_copies_connection_not_identity() {
    let mut app = IrcApp::for_test();
    app.nick = "global".into();
    app.servers
        .push(sample_server("Lib", "irc.libera.chat", "libnick"));
    app.servers[0].port = "6697".into();
    app.servers[0].tls = true;
    app.servers[0].auto_reconnect = true;
    app.load_server_into_active(0);
    // The connection fields are copied into the active selection…
    assert_eq!(app.host, "irc.libera.chat");
    assert_eq!(app.port, "6697");
    assert!(app.tls);
    assert!(app.auto_reconnect);
    assert_eq!(app.active_server, Some(0));
    // …but the GLOBAL identity is untouched — whether a server uses its
    // own identity (its override flag) is resolved at connect time.
    assert_eq!(app.nick, "global");
}

#[test]
fn override_identity_for_active_uses_server_when_flag_set() {
    let mut app = IrcApp::for_test();
    app.servers.push(sample_server("A", "a.test", "srvnick"));
    app.servers[0].override_identity = true;
    app.active_server = Some(0);
    let ident = app.override_identity_for_active().expect("override on");
    assert_eq!(ident.nick, "srvnick");
    assert_eq!(ident.username, "u");
    assert_eq!(ident.realname, "R");
}

#[test]
fn override_identity_for_active_none_when_flag_clear() {
    let mut app = IrcApp::for_test();
    app.servers.push(sample_server("A", "a.test", "srvnick"));
    app.servers[0].override_identity = false;
    app.active_server = Some(0);
    assert!(app.override_identity_for_active().is_none());
}

#[test]
fn effective_identity_uses_server_override_else_global() {
    let mut app = IrcApp::for_test(); // global nick = "tester"
                                      // No servers: the global identity applies.
    assert_eq!(app.effective_identity().nick, "tester");
    // A server without the override flag: still the global identity.
    app.servers.push(sample_server("A", "a.test", "srvnick"));
    app.servers[0].override_identity = false;
    app.active_server = Some(0);
    assert_eq!(app.effective_identity().nick, "tester");
    // Flipping the override flag switches to the server's own identity.
    app.servers[0].override_identity = true;
    assert_eq!(app.effective_identity().nick, "srvnick");
}

#[test]
fn begin_server_edit_new_prefills_global_identity() {
    let mut app = IrcApp::for_test();
    app.nick = "globnick".into();
    app.username = "globuser".into();
    app.realname = "Global User".into();
    app.password = "s3cret".into();
    app.begin_server_edit(None);
    let edit = app.server_edit.as_ref().unwrap();
    // A new server follows the global identity until "override" is set.
    assert!(!edit.override_identity);
    assert_eq!(edit.nick, "globnick");
    assert_eq!(edit.username, "globuser");
    assert_eq!(edit.realname, "Global User");
    assert_eq!(edit.password, "s3cret");
    // Editing an existing server keeps its stored identity + flag.
    app.servers.push(sample_server("A", "a.test", "a"));
    app.begin_server_edit(Some(0));
    let edit = app.server_edit.as_ref().unwrap();
    assert!(edit.override_identity);
    assert_eq!(edit.nick, "a");
}

#[test]
fn apply_server_edit_requires_nick_only_when_overriding() {
    let mut app = IrcApp::for_test();
    // Override off: host alone is enough (the global nick applies).
    app.begin_server_edit(None);
    let edit = app.server_edit.as_mut().unwrap();
    edit.host = "irc.test".into();
    edit.nick.clear();
    assert!(app.apply_server_edit());
    assert_eq!(app.servers.len(), 1);
    // Override on: an empty nick is rejected and the editor stays open.
    app.begin_server_edit(None);
    let edit = app.server_edit.as_mut().unwrap();
    edit.host = "irc.test".into();
    edit.override_identity = true;
    edit.nick.clear();
    assert!(!app.apply_server_edit());
    assert!(app.server_edit.is_some());
}

#[test]
fn begin_and_apply_server_edit_adds_new_server() {
    let mut app = IrcApp::for_test();
    app.begin_server_edit(None);
    assert!(app.server_edit.is_some());
    assert_eq!(app.editing_index, None);
    let edit = app.server_edit.as_mut().unwrap();
    edit.host = "irc.test".into();
    edit.nick = "tester".into();
    assert!(app.apply_server_edit());
    assert_eq!(app.servers.len(), 1);
    assert_eq!(app.servers[0].host, "irc.test");
    assert_eq!(app.servers[0].nick, "tester");
    assert!(app.server_edit.is_none());
}

#[test]
fn apply_server_edit_updates_existing_in_place() {
    let mut app = IrcApp::for_test();
    app.servers.push(sample_server("A", "a.test", "a"));
    app.begin_server_edit(Some(0));
    app.server_edit.as_mut().unwrap().port = "7000".into();
    assert!(app.apply_server_edit());
    assert_eq!(app.servers.len(), 1); // updated, not duplicated
    assert_eq!(app.servers[0].port, "7000");
}

#[test]
fn apply_server_edit_rejects_missing_host_or_nick() {
    let mut app = IrcApp::for_test();
    app.begin_server_edit(None);
    app.server_edit.as_mut().unwrap().nick = "tester".into();
    // Host empty → rejected, editor stays open, nothing saved.
    assert!(!app.apply_server_edit());
    assert!(app.servers.is_empty());
    assert!(app.server_edit.is_some());
}

#[test]
fn parse_auto_join_splits_trims_and_dedupes() {
    assert!(parse_auto_join("").is_empty());
    assert_eq!(
        parse_auto_join("#general, #linux ,,#rust"),
        vec![
            "#general".to_string(),
            "#linux".to_string(),
            "#rust".to_string(),
        ]
    );
    // Case-insensitive duplicates are joined once.
    assert_eq!(
        parse_auto_join("#A, #b, #a"),
        vec!["#A".to_string(), "#b".to_string()]
    );
}

#[test]
fn apply_server_edit_marks_the_saved_entry_active() {
    let mut app = IrcApp::for_test();
    app.begin_server_edit(None);
    let edit = app.server_edit.as_mut().unwrap();
    edit.name = "New Net".into();
    edit.host = "irc.new.test".into();
    edit.nick = "tester".into();
    assert!(app.apply_server_edit());
    // The new entry became the active selection — the details pane and
    // the Connection menu follow it.
    assert_eq!(app.active_server, Some(0));
    assert_eq!(app.servers[0].name, "New Net");
    // Updating an existing entry keeps its index active.
    app.begin_server_edit(Some(0));
    app.server_edit.as_mut().unwrap().port = "7000".into();
    assert!(app.apply_server_edit());
    assert_eq!(app.active_server, Some(0));
    assert_eq!(app.servers[0].port, "7000");
}

#[test]
fn connect_selected_server_rejects_invalid_edits_without_connecting() {
    let mut app = IrcApp::for_test();
    app.servers.push(sample_server("A", "a.test", "a"));
    app.begin_server_edit(Some(0));
    let sessions_before = app.sessions.len();
    app.server_edit.as_mut().unwrap().host.clear();
    app.connect_selected_server();
    assert_eq!(app.servers[0].host, "a.test");
    assert_eq!(app.sessions.len(), sessions_before);
    assert!(app.status.contains("needs at least a host"));
    assert!(app.server_edit.is_some());
}

/// Either signal going false must close the dialog (see `resolve_dialog_open`).
#[test]
fn resolve_dialog_open_closes_on_either_signal() {
    assert!(IrcApp::resolve_dialog_open(true, true));
    assert!(!IrcApp::resolve_dialog_open(false, true));
    assert!(!IrcApp::resolve_dialog_open(true, false));
    assert!(!IrcApp::resolve_dialog_open(false, false));
}

#[test]
fn connect_selected_server_closes_the_networks_dialog() {
    let mut app = IrcApp::for_test();
    app.servers.push(sample_server("A", "a.test", "a"));
    app.active_server = Some(0);
    app.ui.networks_open = true;
    app.connect_selected_server();
    assert!(!app.ui.networks_open);
}

#[test]
fn connect_selected_server_leaves_dialog_open_on_invalid_edit() {
    let mut app = IrcApp::for_test();
    app.servers.push(sample_server("A", "a.test", "a"));
    app.begin_server_edit(Some(0));
    app.server_edit.as_mut().unwrap().host.clear();
    app.ui.networks_open = true;
    app.connect_selected_server();
    assert!(app.ui.networks_open);
}

#[test]
fn delete_server_removes_and_fixes_active_and_editor() {
    let mut app = IrcApp::for_test();
    app.servers = vec![
        sample_server("A", "a.test", "a"),
        sample_server("B", "b.test", "b"),
        sample_server("C", "c.test", "c"),
    ];
    app.active_server = Some(1);
    app.delete_server(1);
    assert_eq!(app.servers.len(), 2);
    assert_eq!(app.servers[1].name, "C");
    assert_eq!(app.active_server, Some(1)); // now points at C
                                            // Deleting the active server moves the selection to its successor
                                            // (clamped to the last entry).
    app.delete_server(1);
    assert_eq!(app.servers.len(), 1);
    assert_eq!(app.servers[0].name, "A");
    assert_eq!(app.active_server, Some(0));
    // Deleting the last server clears the selection.
    app.delete_server(0);
    assert!(app.servers.is_empty());
    assert_eq!(app.active_server, None);
    // Deleting the server being edited cancels the editor.
    app.servers.push(sample_server("A", "a.test", "a"));
    app.begin_server_edit(Some(0));
    assert!(app.server_edit.is_some());
    app.delete_server(0);
    assert!(app.servers.is_empty());
    assert!(app.server_edit.is_none());
}

#[test]
fn arm_rejoin_dialog_once_per_server_per_session() {
    let mut app = IrcApp::for_test();
    app.remembered_channels
        .insert("irc.test:6667".into(), vec!["#one".into(), "#two".into()]);
    // Session 0 is irc.test:6667 (the for_test preset). Arming fills its
    // choices from the remembered list.
    app.sessions[0].arm_rejoin_dialog(&app.remembered_channels, false);
    assert!(app.sessions[0].show_rejoin_dialog);
    assert_eq!(
        app.sessions[0].rejoin_choices,
        vec![("#one".to_string(), true), ("#two".to_string(), true)]
    );
    // User skips; reconnecting the same session must not re-arm.
    app.sessions[0].show_rejoin_dialog = false;
    app.sessions[0].rejoin_choices.clear();
    app.sessions[0].arm_rejoin_dialog(&app.remembered_channels, false);
    assert!(!app.sessions[0].show_rejoin_dialog);
    // A second server (a second session) arms its own dialog.
    let id = app.alloc_session_id();
    app.sessions.push(ServerSession::new(
        id,
        String::new(),
        "other.test".into(),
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
    app.remembered_channels
        .insert("other.test:6667".into(), vec!["#x".into()]);
    app.sessions[1].arm_rejoin_dialog(&app.remembered_channels, false);
    assert!(app.sessions[1].show_rejoin_dialog);
    assert_eq!(
        app.sessions[1].rejoin_choices,
        vec![("#x".to_string(), true)]
    );
    // A server with no remembered channels arms no dialog.
    let id = app.alloc_session_id();
    app.sessions.push(ServerSession::new(
        id,
        String::new(),
        "empty.test".into(),
        "6667".into(),
        false,
        Identity::default(),
        false,
    ));
    app.sessions[2].arm_rejoin_dialog(&app.remembered_channels, false);
    assert!(!app.sessions[2].show_rejoin_dialog);
}

#[test]
fn auto_rejoin_skips_dialog_and_queues_remembered_channels() {
    let mut app = IrcApp::for_test();
    app.remembered_channels
        .insert("irc.test:6667".into(), vec!["#one".into(), "#two".into()]);
    app.sessions[0].arm_rejoin_dialog(&app.remembered_channels, true);
    assert!(!app.sessions[0].show_rejoin_dialog);
    assert!(app.sessions[0].rejoin_choices.is_empty());
    assert_eq!(
        app.sessions[0].startup_rejoins,
        vec!["#one".to_string(), "#two".to_string()]
    );
    // armed once: a later reconnect doesn't queue them a second time
    app.sessions[0].startup_rejoins.clear();
    app.sessions[0].arm_rejoin_dialog(&app.remembered_channels, true);
    assert!(app.sessions[0].startup_rejoins.is_empty());
}

#[test]
fn connect_active_server_with_no_servers_guides_to_servers_tab() {
    let mut app = IrcApp::for_test();
    app.ui.active = app.session_tab(0);
    app.connect_active_server(); // no servers saved — no network attempted
    assert!(matches!(app.ui.active, Tab::Connect));
    // The guidance message goes to the app-level status (no session).
    assert!(app.status.contains("Add a server first"));
}
